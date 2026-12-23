//! What lies on the customer's computer: conversations, sign-ins and settings, also with two programs at once.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test ends where something is wrong")]

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use blance_client::Program;
use blance_client::attach::Attachment;
use blance_client::config::Config;
use blance_client::credentials::{Credential, Credentials, Kept, Keychain, KeychainError, ToolKey};
use blance_client::history::{
    self, Ask, End, FileRef, History, HistoryError, Meta, NewQuestion, ReadOnly, Said, Writer, stop,
};
use blance_client::places::{Places, System, Vars};
use blance_common::{Ms, Origin, Secret, TestClock, Zone};
use blance_money::Micros;
use common::facts::{KEY, TOKEN, key_id, request_id};
use common::secret;

fn places(home: &Path) -> (Places, Vars) {
    let vars = Vars::from_pairs([("HOME", home.to_str().unwrap())]);
    (Places::find(&vars, System::Linux).unwrap(), vars)
}

fn history(home: &Path) -> (History, TestClock) {
    let clock = TestClock::default();
    (History::new(&places(home).0, None, Arc::new(clock.clone())), clock)
}

fn meta(title: &str) -> Meta {
    Meta { title: title.into(), model: "m".into(), ..Meta::default() }
}

fn end(cost: i64) -> End {
    End { stop: "end_turn".into(), input_tokens: 5, output_tokens: 7, cost: Some(Micros::rupiah(cost)), millis: None }
}

/// One question with its whole answer.
fn talk(writer: &mut Writer, parent: Option<&str>, question: &str, answer: &str) -> (String, String) {
    let new = NewQuestion { parent: parent.map(Into::into), text: question.into(), ..NewQuestion::default() };
    let ids = writer.begin(Ask::Question(new), None, "m").unwrap();
    writer.done(&ids.1, answer, &end(3)).unwrap();
    ids
}

fn file_of(history: &History, id: &str) -> PathBuf {
    history.folder().join("conversations").join(format!("{id}.jsonl"))
}

#[test]
fn a_conversation_is_written_read_listed_and_gone_on_with() {
    let dir = tempfile::tempdir().unwrap();
    let (history, clock) = history(dir.path());
    assert!(history.list().unwrap().is_empty());
    let mut writer = history.create(None, &meta("Hemat")).unwrap();
    let id = writer.conversation().id.clone();
    assert!(id.starts_with("20261223-") && id == id.to_lowercase());
    let (_, first) = talk(&mut writer, None, "Cara hemat?", "Pakai cache.");
    clock.advance(Duration::from_secs(60));
    talk(&mut writer, Some(&first), "Lagi?", "Pendekkan.");
    writer.set_meta(&Meta { pinned: true, ..meta("Cara hemat") }).unwrap();
    let written = writer.conversation().clone();
    drop(writer);

    let read = history.read(&id).unwrap();
    assert_eq!(read, written);
    let texts: Vec<&str> = read.branch(None).iter().map(|m| m.text.as_str()).collect();
    assert_eq!(texts, ["Cara hemat?", "Pakai cache.", "Lagi?", "Pendekkan."]);
    let (turns, gone) = history.turns(&read, None);
    assert_eq!((turns.len(), turns[3].text.as_str(), gone.len()), (4, "Pendekkan.", 0));

    drop(history.create(None, &meta("empty")).unwrap());
    let mut other = history.create(Some("cAbc0001"), &meta("Newer")).unwrap();
    clock.advance(Duration::from_secs(60));
    talk(&mut other, None, "x", "y");
    drop(other);
    let list = history.list().unwrap();
    assert_eq!(list.iter().map(|h| h.meta.title.as_str()).collect::<Vec<_>>(), ["Cara hemat", "Newer"]);
    assert_eq!((list[0].cost, list[0].questions), (Micros::rupiah(6), 2));
    assert_eq!(history.find("").unwrap(), "cAbc0001", "the newest, pinned or not");
    assert_eq!(history.find("2026").unwrap(), id);
    assert!(matches!(history.find("zz"), Err(HistoryError::Missing(_))));
    assert!(matches!(history.read("../../etc/passwd"), Err(HistoryError::Missing(_))));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&file_of(&history, &id)), mode(history.folder())), (0o600, 0o700));
    }
}

#[test]
fn a_retry_and_an_edit_of_the_first_question_keep_everything() {
    let dir = tempfile::tempdir().unwrap();
    let (history, _) = history(dir.path());
    let mut writer = history.create(None, &meta("t")).unwrap();
    let (question, first) = talk(&mut writer, None, "one", "a");
    let (_, again) = writer.begin(Ask::Again(question.clone()), Some("mine"), "m2").unwrap();
    assert_eq!(again, "mine");
    writer.done(&again, "b", &end(1)).unwrap();
    assert!(writer.begin(Ask::Again(first), None, "m").is_err(), "an answer is not a question");
    assert!(writer.begin(Ask::Again(question), Some("mine"), "m").is_err(), "an id is used once");
    talk(&mut writer, None, "one, better", "c");
    let id = writer.conversation().id.clone();
    drop(writer);
    let read = history.read(&id).unwrap();
    let texts: Vec<&str> = read.branch(None).iter().map(|m| m.text.as_str()).collect();
    assert_eq!(texts, ["one, better", "c"], "the new first question follows nothing");
    assert_eq!(read.branch(Some("mine")).len(), 2);
    assert_eq!(read.cost(), Micros::rupiah(7));
}

#[test]
fn a_file_cut_at_any_byte_is_repaired_and_gone_on_with() {
    let dir = tempfile::tempdir().unwrap();
    let (history, _) = history(dir.path());
    let mut writer = history.create(Some("c1"), &meta("t")).unwrap();
    talk(&mut writer, None, "Halo 🙂", "Ya");
    drop(writer);
    let path = file_of(&history, "c1");
    let whole = fs::read(&path).unwrap();
    let first = whole.iter().position(|b| *b == b'\n').unwrap() + 1;
    for cut in first..whole.len() {
        fs::write(&path, &whole[..cut]).unwrap();
        assert!(history.read("c1").is_ok(), "{cut}");
        let mut writer = history.write("c1").unwrap();
        let before = writer.conversation().messages.len();
        talk(&mut writer, None, "next", "ok");
        drop(writer);
        let read = history.read("c1").unwrap();
        assert_eq!((read.messages.len(), read.read_only), (before + 2, None), "{cut}");
    }
    // Reading alone never changes a file, because another program may be writing its last line.
    fs::write(&path, &whole[..whole.len() - 3]).unwrap();
    history.read("c1").unwrap();
    history.list().unwrap();
    assert_eq!(fs::read(&path).unwrap().len(), whole.len() - 3);
}

#[test]
fn a_damaged_or_newer_file_is_read_and_never_written() {
    let dir = tempfile::tempdir().unwrap();
    let (history, _) = history(dir.path());
    let mut writer = history.create(Some("c1"), &meta("t")).unwrap();
    talk(&mut writer, None, "q", "a");
    drop(writer);
    let path = file_of(&history, "c1");
    let good = fs::read_to_string(&path).unwrap();
    fs::write(&path, good.replacen("{\"t\":\"user\"", "{\"t\":\"user", 1)).unwrap();
    let before = fs::read(&path).unwrap();
    assert_eq!(history.read("c1").unwrap().read_only, Some(ReadOnly::Damaged { line: 3 }));
    let error = history.write("c1").unwrap_err();
    assert_eq!(error.to_string(), "Line 3 of this conversation is damaged. It can be read, not continued.");
    fs::write(&path, good.replacen("\"v\":1", "\"v\":2", 1)).unwrap();
    assert!(matches!(history.write("c1"), Err(HistoryError::ReadOnly(ReadOnly::Newer))));
    assert_ne!(fs::read(&path).unwrap(), before);
    assert_eq!(history.list().unwrap()[0].read_only, Some(ReadOnly::Newer));
}

#[test]
fn repeated_parts_are_taken_out_and_foreign_lines_stay() {
    let dir = tempfile::tempdir().unwrap();
    let (history, clock) = history(dir.path());
    let mut writer = history.create(Some("c1"), &meta("t")).unwrap();
    talk(&mut writer, None, "q", "a");
    drop(writer);
    let path = file_of(&history, "c1");
    fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(b"{\"t\":\"mood\",\"x\":  1}\n").unwrap();
    let mut writer = history.write("c1").unwrap();
    let (_, answer) = writer.begin(Ask::Question(NewQuestion::default()), None, "m").unwrap();
    let mut text = String::new();
    let mut written = 0;
    for _ in 0..200 {
        text.push_str(&"word ".repeat(20));
        written += u32::from(writer.part(&answer, &text).unwrap());
        assert!(!writer.part(&answer, &text).unwrap(), "once a second at most");
        clock.advance(Duration::from_secs(1));
    }
    assert_eq!(written, 200);
    writer.request(&answer, request_id()).unwrap();
    assert!(fs::metadata(&path).unwrap().len() > 1_000_000);
    writer.done(&answer, &text, &end(1)).unwrap();
    assert!(fs::metadata(&path).unwrap().len() < 2 * text.len() as u64 + 2_000);
    // The file was replaced: what is written now must land in the new one.
    talk(&mut writer, Some(&answer), "after", "ok");
    let all = writer.conversation().clone();
    drop(writer);
    assert_eq!(history.read("c1").unwrap(), all);
    assert!(fs::read_to_string(&path).unwrap().contains("{\"t\":\"mood\",\"x\":  1}\n"));
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn a_crash_leaves_an_answer_that_can_be_asked_about() {
    let dir = tempfile::tempdir().unwrap();
    let (history, _) = history(dir.path());
    let mut writer = history.create(Some("c1"), &meta("t")).unwrap();
    let (_, answer) = writer.begin(Ask::Question(NewQuestion::default()), None, "m").unwrap();
    writer.request(&answer, request_id()).unwrap();
    writer.part(&answer, "so far").unwrap();
    assert!(history.is_busy("c1"));
    drop(writer);
    assert!(!history.is_busy("c1"));
    let read = history.read("c1").unwrap();
    let open = &read.open_answers()[0];
    assert_eq!((open.unfinished, open.request), (true, Some(request_id())));
    let mut writer = history.write("c1").unwrap();
    let found = End { stop: stop::CUT_OFF.into(), ..end(212) };
    writer.settle(&answer, &found).unwrap();
    assert!(writer.conversation().open_answers().is_empty());
    assert_eq!(writer.conversation().messages[1].text, "so far");
}

fn png(byte: u8) -> Attachment {
    Attachment::from_bytes("a.png", [b"\x89PNG\r\n\x1a\n".as_slice(), &[byte; 40]].concat()).unwrap()
}

fn ask_with(writer: &mut Writer, files: Vec<FileRef>) {
    let new = NewQuestion { text: "look".into(), files, ..NewQuestion::default() };
    writer.begin(Ask::Question(new), None, "m").unwrap();
}

#[test]
fn files_are_kept_once_and_go_with_their_last_conversation() {
    let dir = tempfile::tempdir().unwrap();
    let (history, clock) = history(dir.path());
    let files = history.folder().join("files");
    let shared = history.keep_file(&png(1)).unwrap();
    assert_eq!(history.keep_file(&png(1)).unwrap(), shared);
    let own = history.keep_file(&png(2)).unwrap();
    let draft = history.keep_file(&png(3)).unwrap();
    let mut first = history.create(Some("c1"), &meta("1")).unwrap();
    ask_with(&mut first, vec![shared.clone(), own.clone()]);
    let mut second = history.create(Some("c2"), &meta("2")).unwrap();
    ask_with(&mut second, vec![shared.clone()]);
    assert!(matches!(history.delete("c1"), Err(HistoryError::Busy)));
    drop((first, second));
    assert_eq!(history.load_file(&own).unwrap(), png(2));

    history.delete("c1").unwrap();
    assert!(history.load_file(&own).is_none() && history.load_file(&shared).is_some());
    assert!(history.load_file(&draft).is_some(), "somebody may just be typing the question for it");
    let read = history.read("c2").unwrap();
    assert_eq!(history.turns(&read, None).0[0].files, [png(1)]);
    clock.set(Ms::new(i64::MAX / 4));
    fs::write(files.join(&shared.sha256), "changed").unwrap();
    assert_eq!(history.turns(&read, None).1, ["a.png"], "a changed file is not sent");
    assert_eq!(history.delete_all().unwrap(), 0);
    assert_eq!(fs::read_dir(&files).unwrap().count(), 0);
    assert!(matches!(history.delete("c2"), Err(HistoryError::Missing(_))));
    let odd = FileRef { sha256: "../../secret".into(), ..shared };
    assert!(history.load_file(&odd).is_none());
}

#[test]
fn words_are_found_in_every_place_and_case() {
    let dir = tempfile::tempdir().unwrap();
    let (history, _) = history(dir.path());
    for (id, title, question, answer) in [
        ("c1", "Retry", "say \"HALO Dunia\"\nnow", "baik"),
        ("c2", "Lain", "apa", "ÉCOLE halo"),
        ("c3", "x", "path C:\\new", "y"),
    ] {
        let mut writer = history.create(Some(id), &meta(title)).unwrap();
        talk(&mut writer, None, question, answer);
    }
    let found = |words: &str| {
        let mut ids: Vec<String> = history.search(words, 9).unwrap().into_iter().map(|h| h.conversation).collect();
        ids.sort();
        ids
    };
    assert_eq!(found("halo"), ["c1", "c2"]);
    assert_eq!(found("\"halo dunia\""), ["c1"]);
    assert_eq!(found("école"), ["c2"]);
    assert_eq!(found("c:\\NEW"), ["c3"]);
    assert_eq!(found("retry"), ["c1"]);
    assert!(found("t\":\"user").is_empty() && found(" ").is_empty() && found(".*").is_empty());
    let hit = &history.search("dunia", 9).unwrap()[0];
    assert_eq!((hit.around.as_str(), hit.title.as_str()), ("say \"HALO Dunia\" now", "Retry"));
    assert_eq!(history.search("a", 2).unwrap().len(), 2);
}

#[test]
fn a_conversation_travels_as_markdown_json_and_zip() {
    let dir = tempfile::tempdir().unwrap();
    let (history, _) = history(dir.path());
    let picture = history.keep_file(&png(1)).unwrap();
    let mut writer = history.create(Some("c1"), &meta("Hemat")).unwrap();
    let (question, first) = talk(&mut writer, None, "Cara hemat?", "Pakai **cache**.");
    let (_, again) = writer.begin(Ask::Again(question), None, "m2").unwrap();
    writer.done(&again, "", &End { stop: stop::BROKEN.into(), cost: None, ..end(0) }).unwrap();
    let new = NewQuestion { parent: Some(first), text: "Ini?".into(), files: vec![picture], ..NewQuestion::default() };
    let (_, last) = writer.begin(Ask::Question(new), None, "m").unwrap();
    writer.done(&last, "Tidak.", &end(41)).unwrap();
    drop(writer);
    let read = history.read("c1").unwrap();
    let markdown = history::to_markdown(&read, &Zone::jakarta());
    let wanted = "# Hemat\n\n## You, 23 December 2026, 14:00 WIB\n\nCara hemat?\n\n## m, 23 December 2026, 14:00 WIB\n\n\
                  Pakai **cache**.\n\n_Rp 3,00, 5 in, 7 out_\n\n## You, 23 December 2026, 14:00 WIB\n\nIni?\n\n- File: a.png\n\n\
                  ## m, 23 December 2026, 14:00 WIB\n\nTidak.\n\n_Rp 41,00, 5 in, 7 out_\n";
    assert_eq!(markdown, wanted);

    let copy = history::from_json(&history, &history::to_json(&read)).unwrap();
    let copied = history.read(&copy).unwrap();
    let shape = |c: &history::Conversation| {
        c.messages
            .iter()
            .map(|m| (m.id.clone(), m.parent.clone(), m.text.clone(), m.end().map(|e| e.cost)))
            .collect::<Vec<_>>()
    };
    assert_eq!((shape(&copied), copied.meta.title.as_str()), (shape(&read), "Hemat"));
    assert!(matches!(&copied.messages[3].said, Said::Question { files } if files.len() == 1));
    for bad in ["", "{}", "[]", &history::to_json(&read).replace("conversation-1", "conversation-2")] {
        assert!(matches!(history::from_json(&history, bad), Err(HistoryError::NotAnExport)));
    }

    let mut raw = std::io::Cursor::new(Vec::new());
    assert_eq!(history::export_all(&history, &Zone::jakarta(), &mut raw).unwrap(), 2);
    let mut zip = zip::ZipArchive::new(raw).unwrap();
    assert_eq!(zip.len(), 5);
    let mut text = String::new();
    std::io::Read::read_to_string(&mut zip.by_name("c1.md").unwrap(), &mut text).unwrap();
    assert_eq!(text, wanted);
}

/// A keychain in memory. `works` can be switched off, as when it is locked.
#[derive(Clone, Default)]
struct Memory {
    entries: Arc<Mutex<BTreeMap<String, String>>>,
    broken: Arc<Mutex<bool>>,
}

impl Keychain for Memory {
    fn get(&self, account: &str) -> Result<Option<Secret<String>>, KeychainError> {
        if *self.broken.lock().unwrap() {
            return Err(KeychainError);
        }
        Ok(self.entries.lock().unwrap().get(account).map(|e| secret(e)))
    }
    fn set(&self, account: &str, value: &Secret<String>) -> Result<(), KeychainError> {
        if *self.broken.lock().unwrap() {
            return Err(KeychainError);
        }
        self.entries.lock().unwrap().insert(account.into(), value.expose().clone());
        Ok(())
    }
    fn delete(&self, account: &str) -> Result<(), KeychainError> {
        if *self.broken.lock().unwrap() {
            return Err(KeychainError);
        }
        self.entries.lock().unwrap().remove(account);
        Ok(())
    }
}

fn credential(site: &str, key: &str) -> Credential {
    let origin = Origin::parse(site).unwrap();
    Credential {
        api: Origin::parse(&site.replace("https://", "https://api.")).unwrap(),
        site: origin,
        token: Some(secret(TOKEN)),
        key: secret(key),
        device: Some("dev_4Tz9QwErTyUiOp12".parse().unwrap()),
        key_id: Some(key_id()),
        since: Ms::new(5),
    }
}

#[test]
fn a_sign_in_belongs_to_one_site_and_one_program() {
    let dir = tempfile::tempdir().unwrap();
    let (places, _) = places(dir.path());
    let memory = Memory::default();
    let open = |program| Credentials::new(&places, program, Box::new(memory.clone()));
    let cli = open(Program::Cli);
    let kept = cli.save(&credential("https://example.com", KEY)).unwrap();
    assert_eq!((kept.sentence().as_str(), &kept), ("Stored in the system keychain.", &Kept::Keychain));
    assert!(!places.config.join("credentials.json").exists());
    let site = |text: &str| Origin::parse(text).unwrap();
    let loaded = cli.load(&site("https://example.com")).unwrap().unwrap();
    assert_eq!((loaded.key.expose().as_str(), loaded.key_id, loaded.since), (KEY, Some(key_id()), Ms::new(5)));
    for other in ["https://www.example.com", "https://example.com:8443", "https://example.org"] {
        assert!(cli.load(&site(other)).unwrap().is_none(), "{other}");
    }
    assert!(open(Program::Desktop).load(&site("https://example.com")).unwrap().is_none());
    // Somebody moves the entry to another name: the site inside decides.
    let stolen = memory.entries.lock().unwrap()["cli@example.com"].clone();
    memory.entries.lock().unwrap().insert("cli@evil.net".into(), stolen.clone());
    assert!(cli.load(&site("https://evil.net")).is_err());
    // An API address that does not belong to the site is not used, however it got there.
    let changed = stolen.replace("https://api.example.com", "https://api.evil.net");
    memory.entries.lock().unwrap().insert("cli@example.com".into(), changed);
    assert!(cli.load(&site("https://example.com")).is_err());
}

#[test]
fn without_a_keychain_a_private_file_is_used_and_said() {
    let dir = tempfile::tempdir().unwrap();
    let (places, _) = places(dir.path());
    let memory = Memory::default();
    let store = Credentials::new(&places, Program::Cli, Box::new(memory.clone()));
    let site = Origin::parse("https://example.com").unwrap();
    store.save(&credential("https://example.com", "sk-old")).unwrap();
    *memory.broken.lock().unwrap() = true;
    let kept = store.save(&credential("https://example.com", "sk-new")).unwrap();
    assert_eq!(
        kept.sentence(),
        "No system keychain here. Stored in ~/.config/blance/credentials.json, readable only by you."
    );
    let path = places.config.join("credentials.json");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        store.load(&site).unwrap();
        assert_eq!(mode(&path), 0o600, "rights for others are taken back");
    }
    *memory.broken.lock().unwrap() = false;
    assert_eq!(store.load(&site).unwrap().unwrap().key.expose(), "sk-new", "the keychain still has the old one");
    store.save(&credential("https://example.com", "sk-newest")).unwrap();
    assert!(!fs::read_to_string(&path).unwrap().contains("sk-"));
    assert_eq!(store.load(&site).unwrap().unwrap().key.expose(), "sk-newest");
    fs::write(&path, "nonsense").unwrap();
    assert!(store.load(&site).unwrap_err().to_string().contains("credentials.json cannot be used"));
}

#[test]
fn keys_of_tools_are_kept_by_name_and_go_with_the_sign_in() {
    let dir = tempfile::tempdir().unwrap();
    let (places, _) = places(dir.path());
    let store = Credentials::new(&places, Program::Cli, Box::new(Memory::default()));
    let (site, other) = (Origin::parse("https://example.com").unwrap(), Origin::parse("https://b.example").unwrap());
    store.save(&credential("https://example.com", KEY)).unwrap();
    for name in ["codex", "claude-code"] {
        store.save_tool(&site, name, &ToolKey { key: secret("sk-tool"), key_id: Some(key_id()) }).unwrap();
    }
    store.save_tool(&other, "codex", &ToolKey { key: secret("sk-other"), key_id: None }).unwrap();
    assert_eq!(store.tool(&site, "codex").unwrap().unwrap().key.expose(), "sk-tool");
    assert_eq!(store.tools(&site).unwrap(), ["codex", "claude-code"]);
    assert!(store.tool(&site, "zed").unwrap().is_none());
    for bad in ["", "a b", "../x", "a@b"] {
        assert!(store.tool(&site, bad).is_err(), "{bad}");
    }
    store.forget(&site).unwrap();
    assert!(store.load(&site).unwrap().is_none() && store.tool(&site, "codex").unwrap().is_none());
    assert_eq!(store.tools(&other).unwrap(), ["codex"]);
}

/// Without a D-Bus session there is no keychain, and that is known quickly.
#[cfg(target_os = "linux")]
#[test]
fn the_real_keychain_answers_quickly_when_there_is_none() {
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some() {
        return;
    }
    let began = Instant::now();
    let keychain = blance_client::credentials::SystemKeychain;
    assert!(keychain.get("cli@example.invalid").is_err());
    assert!(began.elapsed() < Duration::from_secs(5));
}

// Two programs at once. The test starts itself again as other processes; without the variable they do nothing.

const ROLE: &str = "BLANCE_TEST_ROLE";

fn other_program(role: &str, home: &Path) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "another_program", "--nocapture"])
        .env(ROLE, role)
        .env("BLANCE_TEST_HOME", home)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap()
}

#[test]
fn another_program() {
    let Ok(role) = std::env::var(ROLE) else { return };
    let home = PathBuf::from(std::env::var_os("BLANCE_TEST_HOME").unwrap());
    let (places, vars) = places(&home);
    let (kind, number) = role.split_once(' ').unwrap();
    match kind {
        "talk" => {
            let (history, _) = history(&home);
            let mut done = 0;
            let until = Instant::now() + Duration::from_secs(50);
            while done < 20 && Instant::now() < until {
                match history.write("shared") {
                    Ok(mut writer) => {
                        let text = format!("{number}-{done}");
                        let (_, answer) = talk(&mut writer, None, &text, &format!("answer {text}"));
                        assert!(!answer.is_empty());
                        done += 1;
                    }
                    Err(HistoryError::Busy) => std::thread::yield_now(),
                    Err(error) => panic!("{error}"),
                }
            }
            assert_eq!(done, 20);
        }
        "sign-in" => {
            let memory = Memory::default();
            *memory.broken.lock().unwrap() = true;
            let store = Credentials::new(&places, Program::Cli, Box::new(memory));
            for turn in 0..10 {
                let site = format!("https://s{number}x{turn}.example");
                store.save(&credential(&site, &format!("sk-{number}-{turn}"))).unwrap();
            }
        }
        "settings" => {
            for turn in 0..10 {
                let mut config = Config::open(&places, &vars).unwrap();
                let (name, value) =
                    if number == "0" { ("model", format!("m{turn}")) } else { ("theme", "dark".into()) };
                config.set(name, &value).unwrap();
            }
        }
        // Holds the conversation until it is killed.
        "hold" => {
            let (history, _) = history(&home);
            let mut writer = history.write("shared").unwrap();
            writer.begin(Ask::Question(NewQuestion::default()), Some("held"), "m").unwrap();
            fs::write(home.join("holding"), "").unwrap();
            loop {
                std::thread::park();
            }
        }
        other => panic!("{other}"),
    }
}

fn all_good(children: Vec<Child>) {
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
}

#[test]
fn two_programs_talk_in_one_conversation_and_no_line_is_lost() {
    let dir = tempfile::tempdir().unwrap();
    let (history, _) = history(dir.path());
    let mut writer = history.create(Some("shared"), &meta("t")).unwrap();
    talk(&mut writer, None, "first", "a");
    drop(writer);
    all_good((0..2).map(|n| other_program(&format!("talk {n}"), dir.path())).collect());
    let all = history.read("shared").unwrap();
    assert_eq!((all.messages.len(), all.read_only), (2 + 2 * 20 * 2, None));
    for n in 0..2 {
        for turn in 0..20 {
            assert!(all.messages.iter().any(|m| m.text == format!("answer {n}-{turn}")), "{n}-{turn}");
        }
    }
}

#[test]
fn two_programs_store_sign_ins_and_settings_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let roles = ["sign-in 0", "sign-in 1", "settings 0", "settings 1"];
    all_good(roles.iter().map(|role| other_program(role, dir.path())).collect());
    let (places, vars) = places(dir.path());
    let store = Credentials::new(&places, Program::Cli, Box::new(Memory::default()));
    for number in 0..2 {
        for turn in 0..10 {
            let site = Origin::parse(&format!("https://s{number}x{turn}.example")).unwrap();
            assert_eq!(store.load(&site).unwrap().unwrap().key.expose(), &format!("sk-{number}-{turn}"));
        }
    }
    let config = Config::open(&places, &vars).unwrap();
    assert_eq!((config.get("model").unwrap(), config.get("theme").unwrap()), ("m9".into(), "dark".into()));
}

#[test]
fn a_killed_program_gives_its_lock_back() {
    let dir = tempfile::tempdir().unwrap();
    let (history, _) = history(dir.path());
    let mut writer = history.create(Some("shared"), &meta("t")).unwrap();
    talk(&mut writer, None, "first", "a");
    drop(writer);
    let mut child = other_program("hold now", dir.path());
    let until = Instant::now() + Duration::from_secs(30);
    while !dir.path().join("holding").exists() {
        assert!(Instant::now() < until, "the other program must begin");
        std::thread::yield_now();
    }
    assert!(history.is_busy("shared"));
    assert!(matches!(history.write("shared"), Err(HistoryError::Busy)));
    assert_eq!(history.read("shared").unwrap().messages.len(), 4, "reading needs no lock");
    child.kill().unwrap();
    child.wait().unwrap();
    let writer = history.write("shared").unwrap();
    assert!(writer.conversation().open_answers()[0].unfinished);
}
