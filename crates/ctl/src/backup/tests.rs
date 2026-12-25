use std::collections::BTreeMap;
use std::time::Duration;

use super::restore::{Wish, restore};
use super::{drill, here, now};
use crate::deploy::perform_tests::{after, at_rest};
use crate::layout::Slot;
use crate::machine::{confirm_backup_key, up};
use crate::process::{Call, Output, Runner, System};
use crate::say::Kept;
use crate::sim::{Fuse, Sim};

pub fn wish(sim: &Sim, file: &str) -> Wish {
    let key = sim.path("key-from-paper");
    std::fs::write(&key, sim.backup_key.expose()).unwrap();
    Wish {
        file: file.to_owned(),
        at: None,
        operator: "budi".to_owned(),
        key_file: Some(key),
        yes: true,
        accept_faults: false,
    }
}

/// A machine with one copy of "monday", whose database now says "tuesday".
fn with_a_copy() -> (Sim, String) {
    let sim = after(&[1]);
    std::fs::write(sim.path("data/blance.db"), "monday").unwrap();
    std::fs::write(sim.path("journal/closed.jsonl"), "{}\n").unwrap();
    now(&sim.ctl()).unwrap();
    let copy = here(&sim.ctl()).unwrap().remove(0).path.display().to_string();
    std::fs::write(sim.path("data/blance.db"), "tuesday").unwrap();
    std::fs::write(sim.path("data/blance.db-wal"), "tuesday evening").unwrap();
    (sim, copy)
}

/// PAR-329
#[test]
fn a_copy_is_encrypted_checked_and_sent_away() {
    let sim = after(&[1]);
    let far = sim.path("usb");
    std::fs::create_dir(&far).unwrap();
    sim.settings(&[("BACKUP_RCLONE_REMOTE", far.to_str().unwrap()), ("BACKUP_KEEP_DAYS", "2")]);
    std::fs::write(sim.path("data/blance.db"), "monday").unwrap();
    std::fs::write(sim.path("journal/closed.jsonl"), "{}\n").unwrap();
    for _ in 0..6 {
        now(&sim.ctl()).unwrap();
        sim.clock.advance(Duration::from_hours(24));
    }
    let days = |path: &std::path::Path| std::fs::read_dir(path).unwrap().count();
    assert_eq!((days(&sim.path("backup")), days(&far)), (3, 6), "here two days and never fewer than three copies");
    let copies = here(&sim.ctl()).unwrap();
    assert!(!String::from_utf8_lossy(&std::fs::read(&copies[0].path).unwrap()).contains("monday"));
    assert!(!sim.path("data/snapshot").exists(), "no readable copy stays");
    let folder = copies[0].path.parent().unwrap();
    assert_eq!(days(folder), 4, "database, journal, what was found, checksums");
    let there = far.join(folder.file_name().unwrap());
    assert_eq!(days(&there), 4, "the same in the second place");
    assert!(sim.read("notes.json").contains("\"offsite\": true"));

    std::fs::write(sim.path("data/blance.db"), "broken").unwrap();
    let error = now(&sim.ctl()).unwrap_err();
    assert!(error.what.contains("the sums differ"), "{error}");
    assert!(sim.read("notes.json").contains("the sums differ"));
    assert!(!sim.path("data/snapshot").exists());

    std::fs::remove_dir_all(&far).unwrap();
    std::fs::write(sim.path("data/blance.db"), "monday").unwrap();
    assert!(now(&sim.ctl()).unwrap_err().what.contains("not in the second place"));
}

/// PAR-330
#[test]
fn a_restore_puts_the_copy_in_place_and_keeps_the_old_files() {
    let (sim, copy) = with_a_copy();
    restore(&sim.ctl(), &wish(&sim, &copy)).unwrap();
    assert_eq!(sim.read("data/blance.db"), "monday cleaned for budi");
    assert!(!sim.path("data/blance.db-wal").exists());
    let aside = std::fs::read_dir(sim.path("data"))
        .unwrap()
        .flatten()
        .find(|e| e.file_name().to_string_lossy().starts_with("before-"))
        .unwrap();
    // The server stopped in order and took its second file away itself.
    assert_eq!(std::fs::read_to_string(aside.path().join("blance.db")).unwrap(), "tuesday, tuesday evening");
    assert_eq!(sim.world.borrow().active, Some(Slot::Blue), "the jobs have a server at once");
    assert!(!sim.path("data/restore").exists());
    assert_eq!(at_rest(&sim), Slot::Blue);
}

/// Without it, a key that was deleted after the copy would work again on a new machine.
#[test]
fn a_restore_brings_every_line_of_every_journal() {
    let line = |second: u32, id: &str| format!("{{\"at\":\"2026-12-24T01:00:0{second}.000Z\",\"id\":\"{id}\"}}\n");
    let (sim, copy) = with_a_copy();
    let journal = sim.path("journal/closed.jsonl");
    let old = [line(1, "key_1"), line(3, "key_3")].concat();
    std::fs::write(&journal, &old).unwrap();
    sim.clock.advance(Duration::from_hours(24));
    now(&sim.ctl()).unwrap();
    // The new machine has closed something itself, and has even made a copy since.
    let new = [&line(2, "switch"), "\n\n\n", &line(3, "key_3")].concat();
    std::fs::write(&journal, &new).unwrap();
    sim.clock.advance(Duration::from_hours(1));
    now(&sim.ctl()).unwrap();
    restore(&sim.ctl(), &wish(&sim, &copy)).unwrap();
    let all = [line(1, "key_1"), line(2, "switch"), line(3, "key_3")].concat();
    assert_eq!(sim.read("journal/closed.jsonl"), format!("{{}}\n{all}"));

    std::fs::remove_file(&journal).unwrap();
    restore(&sim.ctl(), &wish(&sim, &copy)).unwrap();
    assert_eq!(sim.read("journal/closed.jsonl"), format!("{{}}\n{all}"));
    // Everything is there already: the file stays as it is.
    let before = std::fs::metadata(&journal).unwrap().modified().unwrap();
    restore(&sim.ctl(), &wish(&sim, &copy)).unwrap();
    assert_eq!(std::fs::metadata(&journal).unwrap().modified().unwrap(), before);
}

/// The machine is lost: only the second place, the key on paper and the name of a copy are left.
#[test]
fn a_new_machine_fetches_copy_and_journal_from_the_second_place() {
    let (sim, _) = with_a_copy();
    let far = tempfile::tempdir().unwrap();
    sim.settings(&[("BACKUP_RCLONE_REMOTE", far.path().to_str().unwrap())]);
    std::fs::write(sim.path("data/blance.db"), "monday").unwrap();
    now(&sim.ctl()).unwrap();
    let copy = here(&sim.ctl()).unwrap().remove(0).name;
    sim.clock.advance(Duration::from_hours(1));
    std::fs::write(sim.path("journal/closed.jsonl"), "{}\nkey_deleted\n").unwrap();
    now(&sim.ctl()).unwrap();
    drill::drill(&sim.ctl(), None).unwrap();
    assert!(sim.say.text().contains("The newest copy in the second place arrives here whole."));

    std::fs::remove_dir_all(sim.path("backup")).unwrap();
    std::fs::remove_file(sim.path("journal/closed.jsonl")).unwrap();
    std::fs::write(sim.path("data/blance.db"), "empty").unwrap();
    restore(&sim.ctl(), &wish(&sim, &copy)).unwrap();
    assert_eq!(sim.read("data/blance.db"), "monday cleaned for budi");
    assert_eq!(sim.read("journal/closed.jsonl"), "{}\nkey_deleted\n");
}

#[test]
fn a_damaged_journal_is_found_here_and_in_the_second_place() {
    let sim = after(&[1]);
    let far = tempfile::tempdir().unwrap();
    sim.settings(&[("BACKUP_RCLONE_REMOTE", far.path().to_str().unwrap())]);
    std::fs::write(sim.path("journal/closed.jsonl"), "{\"at\":\"x\"}\n").unwrap();
    now(&sim.ctl()).unwrap();
    let copy = here(&sim.ctl()).unwrap().remove(0);
    let stamp = super::keep::stamp_of(&copy.name).unwrap();
    let (day, name) = (super::keep::folder(stamp), super::keep::journal_name(stamp));
    let key = wish(&sim, "").key_file;
    let ctl = sim.ctl();
    drill::drill(&ctl, key.as_deref()).unwrap();
    assert!(sim.say.text().contains("The journal of what was closed opens too: 1 lines."));
    for (path, words) in
        [(far.path().join(&day).join(&name), "In the second place"), (copy.path.with_file_name(&name), "journal-")]
    {
        let good = std::fs::read(&path).unwrap();
        std::fs::write(&path, [7; 100]).unwrap();
        let error = drill::drill(&ctl, None).unwrap_err();
        assert!(error.what.contains(words) && error.what.contains("damaged"), "{error}");
        std::fs::remove_file(&path).unwrap();
        assert!(drill::drill(&ctl, None).unwrap_err().what.contains("is missing"));
        std::fs::write(&path, good).unwrap();
    }
    drill::drill(&ctl, None).unwrap();
}

#[test]
fn a_fault_in_the_database_is_told_and_the_copy_is_kept() {
    let sim = after(&[1]);
    std::fs::write(sim.path("data/blance.db"), "a fault in the log").unwrap();
    let error = now(&sim.ctl()).unwrap_err();
    assert!(error.what.starts_with("The copy is kept, but") && error.what.contains("the sums differ"), "{error}");
    let copy = here(&sim.ctl()).unwrap().remove(0);
    assert_eq!(super::slip(&sim.ctl(), &copy).unwrap().problems, ["the sums differ"]);
    assert!(sim.read("notes.json").contains("the sums differ"));
    super::list(&sim.ctl()).unwrap();
    assert!(sim.say.text().contains("something was wrong in the database"));

    // It is fresh, but a deploy asks a person first.
    let state = sim.ctl().state().unwrap();
    let error = super::before_deploy(&sim.ctl(), &state, false).unwrap_err();
    assert!(error.next.unwrap().contains("--accept-faults"));
    super::before_deploy(&sim.ctl(), &state, true).unwrap();
    let path = copy.path.display().to_string();
    assert!(restore(&sim.ctl(), &wish(&sim, &path)).unwrap_err().what.contains("This copy has a fault"));
    restore(&sim.ctl(), &Wish { accept_faults: true, ..wish(&sim, &path) }).unwrap();
}

/// Whoever cuts lines off and hides it inside the database does not know what stands outside.
#[test]
fn a_cut_audit_log_is_noticed_until_a_restore() {
    let sim = after(&[1]);
    let far = tempfile::tempdir().unwrap();
    sim.settings(&[("BACKUP_RCLONE_REMOTE", far.path().to_str().unwrap())]);
    now(&sim.ctl()).unwrap();
    let good = here(&sim.ctl()).unwrap().remove(0).path.display().to_string();
    sim.world.borrow_mut().audit.push("2:bb".to_owned());
    sim.clock.advance(Duration::from_hours(1));
    now(&sim.ctl()).unwrap();
    sim.world.borrow_mut().audit = vec!["1:aa".to_owned(), "2:cc".to_owned()];
    sim.clock.advance(Duration::from_hours(1));
    let ctl = sim.ctl();
    let state = ctl.state().unwrap();
    assert!(super::audit::compare(&ctl, &state).is_err());
    for error in [now(&ctl).unwrap_err(), drill::drill(&ctl, None).unwrap_err()] {
        assert!(error.what.contains("The audit log does not fit what was noted"), "{error}");
    }
    // Whoever also changes the note here does not reach the second place.
    super::audit::note(&ctl, Some("1:aa")).unwrap();
    assert!(drill::drill(&ctl, None).is_err());
    let good = Wish { operator: "budi".to_owned(), ..wish(&sim, &good) };
    sim.clock.advance(Duration::from_hours(1));
    restore(&ctl, &good).unwrap();
    super::audit::compare(&ctl, &state).unwrap();
    now(&ctl).unwrap();
    drill::drill(&ctl, None).unwrap();
}

#[test]
fn a_restore_that_cannot_work_changes_nothing() {
    let (sim, copy) = with_a_copy();
    let untouched = |sim: &Sim| {
        assert_eq!(sim.read("data/blance.db"), "tuesday");
        assert!(!sim.path("data/restore").exists());
        at_rest(sim);
    };
    let (other, _) = super::key::new_pair();
    let wrong = wish(&sim, &copy);
    std::fs::write(wrong.key_file.as_ref().unwrap(), other.expose()).unwrap();
    assert!(restore(&sim.ctl(), &wrong).unwrap_err().what.contains("does not open the copy"));
    untouched(&sim);

    let nobody = Wish { operator: String::new(), ..wish(&sim, &copy) };
    assert!(restore(&sim.ctl(), &nobody).unwrap_err().what.contains("No operator was named"));
    // The server says who could be named, and it is asked while customers are still served.
    let stops = |sim: &Sim| sim.world.borrow().log.iter().filter(|l| l.starts_with("stop")).count();
    let nobody = Wish { operator: "nobody".to_owned(), ..wish(&sim, &copy) };
    assert!(restore(&sim.ctl(), &nobody).unwrap_err().what.contains("In this copy that is budi."));
    assert_eq!(stops(&sim), 0);
    let unsure = Wish { yes: false, ..wish(&sim, &copy) };
    assert!(restore(&sim.ctl(), &unsure).unwrap_err().what.contains("Nothing was changed"));
    untouched(&sim);

    let mut bytes = std::fs::read(&copy).unwrap();
    let last = bytes.len() - 5;
    bytes[last] ^= 1;
    std::fs::write(&copy, bytes).unwrap();
    assert!(restore(&sim.ctl(), &wish(&sim, &copy)).unwrap_err().what.contains("checksum differs"));
    assert!(restore(&sim.ctl(), &wish(&sim, "nothing")).unwrap_err().what.contains("does not exist"));
    untouched(&sim);
}

/// The program was killed while it packed a copy. What it had written so far is of no use to anybody.
#[test]
fn half_a_copy_goes_with_the_next_one() {
    let (sim, copy) = with_a_copy();
    let half = std::path::PathBuf::from(&copy).with_file_name("blance-20261223T020000.db.zst.part");
    std::fs::write(&half, "half").unwrap();
    now(&sim.ctl()).unwrap();
    assert!(!half.exists() && std::path::Path::new(&copy).exists());
}

/// Killed or failing at any operation: afterwards the whole old database or the whole new one, never a mixture.
#[test]
fn a_restore_ends_with_one_database_whatever_happens() {
    for fuse in [Fuse::KillAt as fn(u64) -> Fuse, Fuse::FailAt] {
        let mut n = 1;
        loop {
            let (sim, copy) = with_a_copy();
            let wish = wish(&sim, &copy);
            sim.with(fuse(n), |ctl| restore(ctl, &wish));
            if sim.count.get() < n {
                assert!(n > 25, "a restore has more than {n} operations");
                break;
            }
            up(&sim.ctl()).unwrap_or_else(|error| panic!("operation {n}: {error}"));
            at_rest(&sim);
            let (main, wal) = (sim.read("data/blance.db"), sim.read("data/blance.db-wal"));
            let old = (main == "tuesday" && wal == "tuesday evening")
                || (main == "tuesday, tuesday evening" && wal.is_empty());
            let new = main == "monday cleaned for budi" && wal.is_empty();
            assert!(old || new, "operation {n}: {main:?} with {wal:?}");
            n += 1;
        }
    }
}

/// A new machine was set up with a mistyped master key, and the right one stands in `.env` now.
#[test]
fn a_restore_brings_the_master_key_of_the_copy_into_force_with_it_or_not_at_all() {
    let key = |byte: u8| data_encoding::BASE64.encode(&[byte; 32]);
    let (sim, copy) = with_a_copy();
    let typed = sim.read("secrets/core.env");
    sim.world.borrow_mut().seal = Some(("monday".to_owned(), key(42)));
    let mistyped = restore(&sim.ctl(), &wish(&sim, &copy)).unwrap_err();
    assert!(mistyped.what.contains("Nothing was changed") && mistyped.what.contains("master key"), "{mistyped}");
    assert_eq!((sim.read("data/blance.db").as_str(), sim.read("secrets/core.env")), ("tuesday", typed.clone()));

    for fuse in [Fuse::KillAt as fn(u64) -> Fuse, Fuse::FailAt] {
        let mut n = 1;
        loop {
            let (sim, copy) = with_a_copy();
            sim.world.borrow_mut().seal = Some(("monday".to_owned(), key(42)));
            sim.settings(&[("CORE_MASTER_KEYS", &format!("1:{}", key(42)))]);
            let wish = wish(&sim, &copy);
            sim.with(fuse(n), |ctl| restore(ctl, &wish));
            let done = sim.count.get() < n;
            up(&sim.ctl()).unwrap_or_else(|error| panic!("operation {n}: {error}"));
            at_rest(&sim);
            let (database, settings) = (sim.read("data/blance.db"), sim.read("secrets/core.env"));
            let new = database == "monday cleaned for budi";
            assert!(new || database.starts_with("tuesday"), "operation {n}: {database}");
            assert_eq!(settings.contains(&key(42)), new, "operation {n}: {database} with the other key");
            assert!(new || settings == typed, "operation {n}: the settings of before are not back");
            assert!(
                !sim.path("secrets/core.env.before").exists() && !sim.path("data/restore").exists(),
                "operation {n}"
            );
            if done {
                assert!(new && n > 25, "a restore has more than {n} operations");
                break;
            }
            n += 1;
        }
    }
}

#[test]
fn maintenance_that_was_on_stays_on() {
    let (sim, copy) = with_a_copy();
    crate::machine::maintenance(&sim.ctl(), true).unwrap();
    restore(&sim.ctl(), &wish(&sim, &copy)).unwrap();
    assert!(sim.path("compose/edge/live/maintenance").exists());
}

#[test]
fn a_drill_says_whether_a_copy_was_really_opened() {
    let (sim, copy) = with_a_copy();
    drill::drill(&sim.ctl(), None).unwrap();
    assert!(sim.say.text().contains("no copy was opened"));
    assert!(sim.read("notes.json").contains("\"opened\": false"));
    let key = wish(&sim, &copy).key_file;
    drill::drill(&sim.ctl(), key.as_deref()).unwrap();
    assert!(sim.say.text().ends_with("The drill passed."));
    assert!(sim.read("notes.json").contains("\"opened\": true"));
    assert!(!sim.path("drill").exists());

    let mut bytes = std::fs::read(&copy).unwrap();
    bytes.push(0);
    std::fs::write(&copy, bytes).unwrap();
    assert!(drill::drill(&sim.ctl(), None).unwrap_err().what.contains("is damaged"));
    assert!(sim.read("notes.json").contains("is damaged"));
}

#[test]
fn the_paper_copy_of_the_backup_key_is_compared_and_not_stored() {
    let sim = after(&[1]);
    let answering = |text: &str| {
        let mut ctl = sim.ctl();
        ctl.say = Box::new(Kept::answering(text));
        confirm_backup_key(&ctl)
    };
    let other = super::key::new_pair().0;
    assert!(answering(other.expose()).unwrap_err().what.contains("does not belong"));
    assert!(answering("hunter2").is_err());
    answering(&sim.backup_key.expose().to_lowercase()).unwrap();
    assert!(sim.ctl().state().unwrap().paper_backup_key.is_some());
    for file in ["state.json", "notes.json", "watch.json"] {
        assert!(!sim.read(file).to_uppercase().contains("AGE-SECRET"), "{file}");
    }
}

/// With the real rclone and a remote that is a folder, so that its answers are read as they really are.
#[test]
fn copies_go_through_rclone() {
    if std::process::Command::new("rclone").arg("version").output().is_err() {
        assert!(std::env::var("CI").is_err(), "this test must run in CI: rclone is missing");
        eprintln!("SKIPPED: rclone is not installed");
        return;
    }
    let sim = after(&[1]);
    let far = sim.path("far");
    std::fs::create_dir(&far).unwrap();
    std::fs::create_dir(sim.path("rclone")).unwrap();
    let config = format!("[far]\ntype = alias\nremote = {}\n", far.display());
    std::fs::write(sim.path("rclone/rclone.conf"), config).unwrap();
    sim.settings(&[("BACKUP_RCLONE_REMOTE", "far:copies")]);
    let ctl = || crate::ctl::Ctl { run: Box::new(crate::process::System), ..sim.ctl() };

    now(&ctl()).unwrap();
    let copy = here(&ctl()).unwrap().remove(0);
    let day = super::keep::folder(super::keep::stamp_of(&copy.name).unwrap());
    assert!(far.join("copies").join(&day).join(&copy.name).exists());
    super::list(&ctl()).unwrap();
    assert_eq!(sim.say.text().matches(&copy.name).count(), 3, "made, here and far: {}", sim.say.text());
    drill::drill(&ctl(), None).unwrap();

    // A new machine has nothing but the name of the copy.
    std::fs::remove_dir_all(sim.path("backup")).unwrap();
    std::fs::write(sim.path("data/blance.db"), "empty").unwrap();
    restore(&ctl(), &wish(&sim, &copy.name)).unwrap();
    assert_eq!(sim.read("data/blance.db"), "the database cleaned for budi");
    let place = super::offsite::Place::parse("far:copies");
    assert!(place.list(&ctl(), "2020-01-01").unwrap().is_empty());
}

/// Names and contents.
type Files = std::sync::Arc<std::sync::Mutex<BTreeMap<String, Vec<u8>>>>;

/// A bucket whose token may read and write files in it, and nothing else. Gives its address, and the names of the files that came.
fn bucket() -> (String, Files) {
    use axum::http::{Method, StatusCode, Uri, header};
    use axum::response::IntoResponse as _;

    let files = Files::default();
    let kept = std::sync::Arc::clone(&files);
    let answer = move |method: Method, uri: Uri, body: axum::body::Bytes| {
        let mut kept = kept.lock().unwrap();
        let path = uri.path().trim_matches('/').to_owned();
        let denied = (StatusCode::FORBIDDEN, "<Error><Code>AccessDenied</Code></Error>").into_response();
        let answer = match (method, path.split_once('/')) {
            (Method::PUT, Some(_)) => {
                kept.insert(path, body.to_vec());
                StatusCode::OK.into_response()
            }
            (Method::HEAD, Some(_)) => match kept.get(&path) {
                Some(file) => {
                    ([(header::LAST_MODIFIED, "Thu, 01 Jan 2026 00:00:00 GMT")], file.clone()).into_response()
                }
                None => StatusCode::NOT_FOUND.into_response(),
            },
            (Method::GET, None) => {
                let query: BTreeMap<_, _> =
                    url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes()).into_owned().collect();
                let begin = query.get("prefix").cloned().unwrap_or_default();
                let names = kept.iter().filter_map(|(path, file)| Some((path.split_once('/')?.1, file.len())));
                let names = names.filter(|(name, _)| name.starts_with(&begin)).map(|(name, size)| {
                    format!("<Contents><Key>{name}</Key><LastModified>2026-01-01T00:00:00.000Z</LastModified><Size>{size}</Size></Contents>")
                });
                let list = names.collect::<String>();
                format!("<ListBucketResult><IsTruncated>false</IsTruncated>{list}</ListBucketResult>").into_response()
            }
            // Making the bucket, asking whether it is there, and deleting.
            _ => denied,
        };
        std::future::ready(answer)
    };
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            axum::serve(listener, axum::Router::new().fallback(answer)).await.unwrap();
        });
    });
    (address, files)
}

/// Programs as they are on a server: without the certificates that a developer's machine may name for all of them.
struct AsOnAServer;

impl Runner for AsOnAServer {
    fn run(&self, call: &Call) -> crate::trouble::Result<Output> {
        let mut call = call.clone();
        call.args.splice(..0, ["-u", "AWS_CA_BUNDLE", &call.program].map(str::to_owned));
        call.program = "env".to_owned();
        System.run(&call)
    }

    fn attach(&self, call: &Call) -> crate::trouble::Result<i32> {
        System.attach(call)
    }
}

/// The runbook asks for a token that opens this one bucket. Such a token may not make a bucket, not even one that is there.
#[test]
fn a_token_for_one_bucket_is_enough_for_the_second_place() {
    if std::process::Command::new("rclone").arg("version").output().is_err() {
        assert!(std::env::var("CI").is_err(), "this test must run in CI: rclone is missing");
        eprintln!("SKIPPED: rclone is not installed");
        return;
    }
    let sim = after(&[1]);
    let (address, files) = bucket();
    std::fs::create_dir(sim.path("rclone")).unwrap();
    let config = format!(
        "[second]\ntype = s3\nprovider = Cloudflare\naccess_key_id = a\nsecret_access_key = b\nregion = auto\nendpoint = {address}\n"
    );
    std::fs::write(sim.path("rclone/rclone.conf"), config).unwrap();
    sim.settings(&[("BACKUP_RCLONE_REMOTE", "second:copies")]);
    now(&crate::ctl::Ctl { run: Box::new(AsOnAServer), ..sim.ctl() }).unwrap();
    let files = files.lock().unwrap();
    assert!(files.keys().all(|name| name.starts_with("copies/2")), "{:?}", files.keys());
    assert!(files.keys().any(|name| name.ends_with(".age")), "{:?}", files.keys());
}
