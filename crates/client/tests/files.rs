//! Sign-ins and settings on the customer's computer, and two programs at once.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test ends where something is wrong")]

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use blance_client::Program;
use blance_client::config::Config;
use blance_client::credentials::{Credential, Credentials, Kept, Keychain, KeychainError, StoreError, ToolKey};
use blance_client::history::{Ask, HistoryError, NewQuestion};
use blance_common::{Ms, Origin, Secret};
use common::facts::{KEY, TOKEN, key_id};
use common::secret;
use common::talk::{history, meta, places, talk};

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
    let names = fs::read_to_string(places.config.join("credentials.json")).unwrap();
    assert!(names.contains("cli@example.com") && !names.contains(KEY) && !names.contains(TOKEN));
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
    let keychain = Memory::default();
    let store = Credentials::new(&places, Program::Cli, Box::new(keychain.clone()));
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
    // The desktop app has the same file and keychain. Its keys are its own.
    let app = Credentials::new(&places, Program::Desktop, Box::new(keychain));
    app.save_tool(&other, "codex", &ToolKey { key: secret("sk-app"), key_id: None }).unwrap();
    store.forget(&other).unwrap();
    assert_eq!(app.tool(&other, "codex").unwrap().unwrap().key.expose(), "sk-app");
    assert_eq!((app.tools(&other).unwrap(), store.tools(&other).unwrap()), (vec!["codex".to_owned()], vec![]));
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

#[cfg(unix)]
#[test]
fn our_own_settings_file_stays_a_link_and_keeps_its_line_ends() {
    let dir = tempfile::tempdir().unwrap();
    let (places, vars) = places(dir.path());
    let real = dir.path().join("dotfiles.toml");
    fs::write(&real, "model = \"a\" # mine\r\n").unwrap();
    fs::create_dir_all(&places.config).unwrap();
    let link = places.config.join("config.toml");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    Config::open(&places, &vars).unwrap().set("theme", "dark").unwrap();
    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(fs::read_to_string(&real).unwrap(), "model = \"a\" # mine\r\ntheme = \"dark\"\r\n");
}

#[test]
fn a_locked_keychain_is_neither_empty_nor_forgotten() {
    let dir = tempfile::tempdir().unwrap();
    let (places, _) = places(dir.path());
    let memory = Memory::default();
    let store = Credentials::new(&places, Program::Cli, Box::new(memory.clone()));
    let site = Origin::parse("https://example.com").unwrap();
    let lock = |locked| *memory.broken.lock().unwrap() = locked;
    lock(true);
    assert!(store.load(&site).unwrap().is_none(), "there is no keychain, and nothing was ever stored");
    store.forget(&site).unwrap();
    lock(false);
    store.save(&credential("https://example.com", KEY)).unwrap();
    lock(true);
    assert!(matches!(store.load(&site), Err(StoreError::Locked)));
    assert!(matches!(store.forget(&site), Err(StoreError::Locked)), "it must not say that the sign-in is gone");
    lock(false);
    assert!(store.load(&site).unwrap().is_some());
    store.forget(&site).unwrap();
    lock(true);
    assert!(store.load(&site).unwrap().is_none());
}
