//! A server with the example account, and a person at a terminal in front of it.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use blance_cli::{Input, Term, World};
use blance_client::credentials::{Credential, Credentials, Keychain, KeychainError};
use blance_client::places::{Places, System, Vars};
use blance_client::signin::browser::Opener;
use blance_client::{Limits, Program};
use blance_common::{Ms, Secret, TestClock};
use blance_shapes::{Key, ModelCard, Page, Receipt, RequestRow, StreamReceipt};
use blance_tiles::cells::Depth;
use blance_tiles::colour::Theme;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::common::{self, NoPause, Stand, facts, json};

/// 16:54:30 in Jakarta on Wednesday, 23 December 2026: the present of the example account.
pub fn now() -> Ms {
    Ms::parse("2026-12-23T09:54:30Z").unwrap()
}

/// The answers of the finished queries for the example account.
pub fn sample<T: DeserializeOwned>(name: &str) -> T {
    let all: Value = serde_json::from_str(include_str!("../data/sample.json")).unwrap();
    let value = name.split('/').fold(all, |value, part| value[part].clone());
    serde_json::from_value(value).unwrap()
}

/// The server, with the example account behind it.
pub struct House {
    pub stand: Stand,
}

impl House {
    pub async fn new() -> Self {
        let stand = Stand::new().await;
        stand.on("GET /api/v1/me", |_| {
            let mut me = facts::me("Rina Wijaya");
            me.email = Some("rina@example.com".into());
            me.username = "rina".into();
            me.device.as_mut().unwrap().name = "rina-laptop".into();
            json(200, &me)
        });
        stand.on("GET /api/v1/floor", |_| json(200, &sample::<blance_shapes::Floor>("floor")));
        stand.on("GET /api/v1/balance", |_| {
            let floor: blance_shapes::Floor = sample("floor");
            json(
                200,
                &blance_shapes::Balance {
                    balance_idr_micro: floor.held_idr_micro + floor.free_idr_micro,
                    held_idr_micro: floor.held_idr_micro,
                    free_idr_micro: floor.free_idr_micro,
                    running_requests: floor.running_requests,
                },
            )
        });
        stand.on("GET /api/v1/models", |_| json(200, &Page::whole(sample::<Vec<ModelCard>>("models"))));
        stand.on("GET /api/v1/keys", |_| json(200, &Page::whole(sample::<Vec<Key>>("keys"))));
        stand.on(&format!("GET /api/v1/keys/{}", facts::key_id()), |_| json(200, &facts::key("rina-laptop")));
        stand.on("GET /api/v1/requests", |_| json(200, &Page::whole(sample::<Vec<RequestRow>>("requests"))));
        stand.on("GET /api/v1/usage", |seen| {
            let by = seen.query.rsplit("group_by=").next().unwrap().to_owned();
            json(200, &sample::<Value>(&format!("usage/{by}")))
        });
        for receipt in sample::<Vec<Receipt>>("receipts") {
            stand.on(&format!("GET /api/v1/requests/{}", receipt.request.id), move |_| json(200, &receipt));
        }
        stand.on("POST /v1/messages", |_| common::text(200, "text/event-stream", answer(ANSWER)));
        stand.on("POST /oauth/revoke", |_| common::text(200, "application/json", ""));
        Self { stand }
    }
}

pub const ANSWER: &str = "Tiga cara, dari **termurah**:\n\n1. Pakai *prompt caching*\n2. Pendekkan jawaban\n3. Pilih `claude-haiku-5-5`\n\n\
    | Model | Masuk |\n|---|---:|\n| Haiku | Rp 16.300 |\n| Sonnet | Rp 48.900 |\n\n```rust\nfn main() {\n    println!(\"halo\"); // hemat\n}\n```\n\nSelesai.";

/// A model's answer as our server sends it, with this text in small pieces and then the receipt.
pub fn answer(text: &str) -> String {
    let mut out = String::from(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"model\":\"claude-haiku-5-5\",\"usage\":{\"input_tokens\":1204,\"output_tokens\":1}}}\n\n",
    );
    out.push_str(&pieces(text));
    let receipt =
        StreamReceipt { balance_idr_micro: Some(blance_money::Micros::rupiah(202_227)), ..facts::stream_receipt() };
    let receipt = serde_json::to_string(&receipt).unwrap();
    out.push_str("event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":312}}\n\n");
    out.push_str("event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n");
    out.push_str(&format!("event: blance_receipt\ndata: {receipt}\n\n"));
    out
}

/// Only the words of an answer, without an end.
pub fn pieces(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let events = chars.chunks(7).map(|piece| {
        let delta = serde_json::json!({
            "type": "content_block_delta", "index": 0,
            "delta": {"type": "text_delta", "text": piece.iter().collect::<String>()},
        });
        format!("event: content_block_delta\ndata: {delta}\n\n")
    });
    events.collect()
}

/// A keychain in memory, shared by all calls of one person.
#[derive(Clone, Default)]
pub struct Memory(pub Arc<Mutex<BTreeMap<String, String>>>, bool, Arc<AtomicBool>);

impl Memory {
    /// A system without a keychain.
    pub fn broken() -> Self {
        Self(Arc::default(), true, Arc::default())
    }

    /// The person locks it, or opens it again.
    pub fn lock(&self, locked: bool) {
        self.2.store(locked, Ordering::Relaxed);
    }

    fn answers(&self) -> Result<(), KeychainError> {
        if self.2.load(Ordering::Relaxed) { Err(KeychainError) } else { Ok(()) }
    }
}

impl Keychain for Memory {
    fn get(&self, account: &str) -> Result<Option<Secret<String>>, KeychainError> {
        self.answers()?;
        Ok(self.0.lock().unwrap().get(account).cloned().map(Secret::new))
    }

    fn set(&self, account: &str, secret: &Secret<String>) -> Result<(), KeychainError> {
        self.answers()?;
        if self.1 {
            return Err(KeychainError);
        }
        self.0.lock().unwrap().insert(account.to_owned(), secret.expose().clone());
        Ok(())
    }

    fn delete(&self, account: &str) -> Result<(), KeychainError> {
        self.answers()?;
        self.0.lock().unwrap().remove(account);
        Ok(())
    }
}

/// Remembers the pages that a browser would have opened.
#[derive(Default)]
pub struct Pages {
    pub opened: Mutex<Vec<String>>,
}

impl Opener for Pages {
    fn open(&self, address: &str) -> bool {
        self.opened.lock().unwrap().push(address.to_owned());
        true
    }
}

/// What a call wrote and how it ended.
#[derive(Debug, PartialEq, Eq)]
pub struct Ran {
    pub code: u8,
    pub out: String,
    pub err: String,
}

impl Ran {
    /// It worked. Gives what stands on standard output.
    #[track_caller]
    pub fn good(self) -> String {
        assert_eq!(self.code, 0, "{}\n{}", self.out, self.err);
        self.out
    }

    #[track_caller]
    pub fn json(self) -> Value {
        assert_eq!(self.code, 0, "{}\n{}", self.out, self.err);
        serde_json::from_str(&self.out).unwrap()
    }
}

/// A person with a computer.
pub struct Person {
    pub folder: tempfile::TempDir,
    pub vars: Vec<(String, String)>,
    pub term: Term,
    pub typed: String,
    pub clock: TestClock,
    pub keychain: Memory,
    pub pages: Arc<Pages>,
    pub pause: NoPause,
    pub release_key: Option<String>,
    pub program: PathBuf,
}

/// A stream that a test can read afterwards.
#[derive(Clone, Default)]
struct Paper(Arc<Mutex<Vec<u8>>>);

impl Write for Paper {
    fn write(&mut self, text: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(text);
        Ok(text.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Paper {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

struct Typed(io::Cursor<Vec<u8>>);

impl Input for Typed {
    fn line(&mut self) -> io::Result<Option<String>> {
        let mut line = String::new();
        let count = io::BufRead::read_line(&mut self.0, &mut line)?;
        Ok((count > 0).then(|| line.trim_end_matches('\n').to_owned()))
    }

    fn secret(&mut self) -> io::Result<Option<String>> {
        self.line()
    }

    fn all(&mut self, _: u64) -> io::Result<Vec<u8>> {
        let mut raw = Vec::new();
        io::Read::read_to_end(&mut self.0, &mut raw)?;
        Ok(raw)
    }
}

impl Person {
    /// At a computer without a sign-in, behind a pipe: no terminal, no colours.
    pub fn new(house: &House) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let home = folder.path().display().to_string();
        let vars =
            [("HOME", home.as_str()), ("PATH", "/nowhere"), ("BLANCE_BASE_URL", &house.stand.origin().to_string())];
        let clock = TestClock::default();
        clock.set(now());
        Self {
            vars: vars.map(|(k, v)| (k.to_owned(), v.to_owned())).to_vec(),
            term: Term {
                input: false,
                output: false,
                error: false,
                width: 100,
                height: 40,
                depth: Depth::True,
                theme: Theme::Dark,
                signs: true,
                dumb: false,
            },
            typed: String::new(),
            clock,
            keychain: Memory::default(),
            pages: Arc::default(),
            pause: NoPause::default(),
            release_key: None,
            program: folder.path().join("bin/blance"),
            folder,
        }
    }

    /// The same with a sign-in.
    pub fn signed_in(house: &House) -> Self {
        let person = Self::new(house);
        person.sign_in(house, now());
        person
    }

    pub fn sign_in(&self, house: &House, since: Ms) {
        self.sign_in_with(house, since, Box::new(self.keychain.clone()));
    }

    pub fn sign_in_with(&self, house: &House, since: Ms, keychain: Box<dyn Keychain>) {
        let credential = Credential {
            site: house.stand.origin(),
            api: house.stand.api(),
            token: Some(common::secret(facts::TOKEN)),
            key: common::secret(facts::KEY),
            device: Some("dev_4Tz9QwErTyUiOp12".parse().unwrap()),
            key_id: Some(facts::key_id()),
            since,
        };
        Credentials::new(&self.places(), Program::Cli, keychain).save(&credential).unwrap();
    }

    pub fn places(&self) -> Places {
        Places::find(&self.environment(), System::Linux).unwrap()
    }

    fn environment(&self) -> Vars {
        Vars::from_pairs(self.vars.iter().cloned())
    }

    pub fn home(&self, path: &str) -> PathBuf {
        self.folder.path().join(path)
    }

    pub fn set(&mut self, name: &str, value: &str) {
        self.vars.push((name.to_owned(), value.to_owned()));
    }

    /// Puts a program on the path.
    #[cfg(unix)]
    pub fn install(&mut self, name: &str, script: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(self.home("bin")).unwrap();
        let program = self.home("bin").join(name);
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        self.set("PATH", &format!("{}:/usr/bin:/bin", self.home("bin").display()));
    }

    /// Sits down at a terminal.
    pub fn at_terminal(mut self, width: usize) -> Self {
        (self.term.input, self.term.output, self.term.error, self.term.width) = (true, true, true, width);
        self
    }

    /// Without colours, so that a test reads only words.
    pub fn plain(mut self) -> Self {
        self.set("NO_COLOR", "1");
        self
    }

    /// Runs a command; the words are split at spaces.
    pub async fn run(&self, words: &str) -> Ran {
        self.run_words(&words.split_whitespace().collect::<Vec<_>>()).await
    }

    pub async fn run_words(&self, words: &[&str]) -> Ran {
        let (out, err) = (Paper::default(), Paper::default());
        let world = World {
            vars: self.environment(),
            system: System::Linux,
            program: self.program.clone(),
            version: "1.0.0".to_owned(),
            clock: Arc::new(self.clock.clone()),
            pause: Arc::new(self.pause.clone()),
            limits: Limits { receipt: std::time::Duration::from_millis(300), ..Limits::default() },
            keychain: Box::new(self.keychain.clone()),
            opener: self.pages.clone(),
            release_key: self.release_key.clone(),
            term: self.term.clone(),
            input: Box::new(Typed(io::Cursor::new(self.typed.clone().into_bytes()))),
            stdout: Box::new(out.clone()),
            stderr: Box::new(err.clone()),
        };
        let args = std::iter::once("blance").chain(words.iter().copied()).map(Into::into).collect();
        let code = blance_cli::run(args, world).await;
        Ran { code, out: out.text(), err: err.text() }
    }
}

/// Everything below a folder, for tests that say that nothing was written.
pub fn files_below(folder: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut waiting = vec![folder.to_owned()];
    while let Some(next) = waiting.pop() {
        for entry in std::fs::read_dir(next).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                waiting.push(path);
            } else {
                found.push(path.strip_prefix(folder).unwrap().display().to_string());
            }
        }
    }
    found.sort();
    found
}
