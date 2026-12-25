//! A shop with the makers' own model names, a key, and somebody who writes down every byte at both of its doors.

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use blance_e2e::{Exchange, Output, Person, Plan, Slot, Stack, Tap};
use blance_money::Micros;
use blance_relay::presets;
use blance_testkit::{Answer, Ask, TestKey, eventually};
use serde_json::{Value, json};
use tempfile::TempDir;

pub const CLAUDE: &str = "claude-sonnet-5-6";
pub const HAIKU: &str = "claude-haiku-5-5";
pub const GPT: &str = "gpt-6.1-terra";
pub const GPT_MINI: &str = "gpt-5.4-mini";
pub const EMBEDDING: &str = "text-embedding-3-small";
/// On a busy machine these programs need a while to start.
pub const PATIENCE: Duration = Duration::from_secs(60);

const HOW: &str = "This test needs the programs of others. Run it with: crates/e2e/clients/run.sh";

pub struct Shop {
    pub stack: Stack,
    /// Between the customer and us.
    pub front: Tap,
    /// Between us and the maker.
    pub maker: Tap,
    pub buyer: Person,
    /// Rp 1 for every token, and a cap that never matters.
    pub key: TestKey,
}

impl Shop {
    /// Models of both makers with their real limits and features.
    pub async fn open() -> Self {
        let (front, maker) = (Tap::start().await, Tap::start().await);
        let plan = Plan { settings: vec![("API_URL", front.url())], ..Plan::default() };
        let stack = plan.prepare().await;
        front.point_to(&stack.api);
        maker.point_to(&stack.outside.model.url());
        let secret = stack.outside.model.key().to_owned();
        let provider = async |name: &str, wire: &'static str| {
            stack
                .db
                .provider_with(name, |new| {
                    (new.wire, new.preset, new.base_url) = (wire, wire.to_owned(), maker.url());
                    new.secret.clone_from(&secret);
                    new.countries = ["ID", "SG"].map(str::to_owned).to_vec();
                })
                .await
        };
        let (anthropic, openai) = (provider("Anthropic", "anthropic").await, provider("OpenAI", "openai").await);
        for preset in presets::models().iter().filter(|preset| preset.slug != "claude-haiku-4-5") {
            let provider = if preset.provider == "anthropic" { anthropic } else { openai };
            let change = |new: &mut blance_testkit::NewModel| {
                new.maker.clone_from(&preset.maker);
                new.embedding = preset.kind == "embedding";
                (new.context_tokens, new.max_output) = (preset.context_tokens, preset.max_output);
                new.default_output = preset.default_output;
                new.features.clone_from(&preset.features);
            };
            stack.db.model_with(&preset.slug, provider, change).await;
        }
        // The limits have tests of their own.
        for name in [
            "limits.per_minute",
            "limits.running",
            "limits.new_per_minute",
            "limits.new_running",
            "limits.count_per_minute",
        ] {
            stack.set(name, json!(10_000)).await;
        }
        stack.start_in(Slot::Blue).await;
        stack.switch_to(Slot::Blue).await;
        let buyer = stack.customer_with_credit("rina", 100_000_000).await;
        let key = stack.db.key_with(&buyer.buyer, |key| key.cap = Micros::rupiah(90_000_000)).await;
        Self { stack, front, maker, buyer, key }
    }

    pub fn model(&self) -> &blance_testkit::MockModel {
        &self.stack.outside.model
    }

    /// Another customer with this much credit and a key with this cap, in rupiah.
    pub async fn customer(&self, name: &str, credit: i64, cap: i64) -> TestKey {
        let person = self.stack.customer_with_credit(name, credit).await;
        self.stack.db.key_with(&person.buyer, |key| key.cap = Micros::rupiah(cap)).await
    }

    /// Nothing is held any more, and nothing is below zero.
    pub async fn is_clean(&self) {
        let open = "SELECT (SELECT count(*) FROM requests WHERE state = 'running')
                         + (SELECT count(*) FROM wallets WHERE held <> 0 OR balance < 0)";
        let settled = async || self.stack.db.one::<i64>(open).await == 0;
        eventually(PATIENCE, settled).await;
        let wrong = self.stack.db.read(blance_store::ledger::check).await;
        assert!(wrong.is_empty(), "{wrong:?}");
        assert_eq!(self.model().refused(), Vec::<String>::new(), "the maker would have refused these");
    }

    /// The requests that made a model work, as the maker saw them.
    pub fn paid(&self) -> Vec<Exchange> {
        let works =
            |one: &Exchange| !one.path.contains("tokens") && !one.path.contains("/models") && !one.body.is_empty();
        self.maker.seen().into_iter().filter(works).collect()
    }
}

/// Whether the result of a tool has come since the model spoke last. Some programs put a word of their own behind it.
pub fn has_result(ask: &Ask) -> bool {
    let turns = ask.body["messages"].as_array().or_else(|| ask.body["input"].as_array());
    let since = turns.into_iter().flatten().rev().take_while(|turn| {
        let is_call = turn["type"].as_str().is_some_and(|kind| kind.ends_with("_call") || kind == "reasoning");
        turn["role"] != "assistant" && !is_call
    });
    since.into_iter().any(|turn| {
        let turn = turn.to_string();
        ["\"tool_result\"", "\"role\":\"tool\"", "_call_output\""].iter().any(|sign| turn.contains(sign))
    })
}

/// What a maker's model does with a question about a tool: it calls the tool once, and speaks when the result is there.
pub fn calls_once(tool: &'static str, input: &'static str, then: &'static str) -> impl Fn(&Ask) -> Option<Answer> {
    move |ask| {
        let has_tools = ask.body["tools"].as_array().is_some_and(|tools| !tools.is_empty())
            || ask.body["input"].to_string().contains("additional_tools");
        if !has_tools {
            return None;
        }
        Some(if has_result(ask) { Answer::text(then).think(40) } else { Answer::tool(tool, input).think(80) })
    }
}

/// The folder in which `run.sh` has put the programs of others.
pub fn others() -> PathBuf {
    let folder = PathBuf::from(std::env::var_os("BLANCE_CLIENTS_DIR").expect(HOW));
    assert!(folder.join("node/node_modules").is_dir() && folder.join("py/bin/python").is_file(), "{HOW}");
    folder
}

/// Our side of the drivers.
fn drivers() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("clients/drivers")
}

/// A folder in which scripts for Node.js find the SDKs.
pub fn node_folder() -> TempDir {
    let folder = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(others().join("node/node_modules"), folder.path().join("node_modules")).unwrap();
    folder
}

/// A command that knows nothing of our environment, least of all a proxy or a key.
pub fn alone(program: impl AsRef<std::ffi::OsStr>, home: &Path) -> Command {
    let mut command = Command::new(program);
    command.env_clear().env("HOME", home).env("TERM", "dumb").env("NO_COLOR", "1");
    command.env("PATH", std::env::var_os("PATH").unwrap_or_default()).current_dir(home);
    command
}

/// What a program said, and how long it took.
#[derive(Debug)]
pub struct Ran {
    pub code: i32,
    pub out: String,
    pub err: String,
    pub took: Duration,
}

/// Runs a program to its end without blocking the stand-ins. After three minutes it is stopped: its code is -1 then.
pub async fn run(command: Command) -> Ran {
    run_with(command, "").await
}

pub async fn run_with(mut command: Command, input: &str) -> Ran {
    let input = input.to_owned();
    let work = move || {
        let begin = Instant::now();
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        let id = child.id().to_string();
        let done = Arc::new(Mutex::new(false));
        let watch = done.clone();
        std::thread::spawn(move || {
            let end = Instant::now() + Duration::from_secs(180);
            while Instant::now() < end {
                if *watch.lock().unwrap() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            let _ = Command::new("kill").arg("-9").arg(id).status();
        });
        let output = child.wait_with_output().unwrap();
        *done.lock().unwrap() = true;
        let text = |bytes: Vec<u8>| String::from_utf8_lossy(&bytes).into_owned();
        Ran {
            code: output.status.code().unwrap_or(-1),
            out: text(output.stdout),
            err: text(output.stderr),
            took: begin.elapsed(),
        }
    };
    tokio::task::spawn_blocking(work).await.unwrap()
}

impl Ran {
    /// Ends the test when it failed; otherwise what it printed.
    #[track_caller]
    pub fn good(self) -> String {
        assert_eq!(self.code, 0, "{}{}", self.out, self.err);
        self.out
    }

    pub fn all(&self) -> String {
        format!("{}{}", self.out, self.err)
    }
}

impl From<Output> for Ran {
    fn from(output: Output) -> Self {
        Self { code: output.code, out: output.out, err: output.err, took: Duration::ZERO }
    }
}

/// The four official SDKs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sdk {
    AnthropicPython,
    AnthropicNode,
    OpenAiPython,
    OpenAiNode,
}

impl Sdk {
    pub const ANTHROPIC: [Self; 2] = [Self::AnthropicPython, Self::AnthropicNode];
    pub const ALL: [Self; 4] = [Self::AnthropicPython, Self::AnthropicNode, Self::OpenAiPython, Self::OpenAiNode];

    pub fn is_anthropic(self) -> bool {
        Self::ANTHROPIC.contains(&self)
    }

    /// Starts a program with this SDK that does what it is told.
    pub fn start(self, base: &str, key: &str) -> Client {
        let home = node_folder();
        let (program, ending) = match self {
            Self::AnthropicPython | Self::OpenAiPython => (others().join("py/bin/python"), "py"),
            Self::AnthropicNode | Self::OpenAiNode => (PathBuf::from("node"), "mjs"),
        };
        let name = if self.is_anthropic() { "anthropic_sdk" } else { "openai_sdk" };
        for file in [name, "loop"].map(|name| format!("{name}.{ending}")) {
            std::fs::copy(drivers().join(&file), home.path().join(&file)).unwrap();
        }
        let mut command = alone(program, home.path());
        command.arg(home.path().join(format!("{name}.{ending}"))).env("CLIENT_BASE", base).env("CLIENT_KEY", key);
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let pipes = (child.stdin.take().unwrap(), BufReader::new(child.stdout.take().unwrap()));
        Client { sdk: self, child, pipes: Arc::new(Mutex::new(pipes)), _home: home }
    }
}

/// A running program with an SDK. It does one thing after the other; for two at once start two.
pub struct Client {
    pub sdk: Sdk,
    child: Child,
    pipes: Arc<Mutex<(ChildStdin, BufReader<ChildStdout>)>>,
    _home: TempDir,
}

impl Client {
    /// One call of the SDK. The answer has `ok`, and `class`, `status`, `code`, `message` when the SDK raised an error.
    pub async fn ask(&self, what: &str, mut ask: Value) -> Value {
        ask["do"] = what.into();
        let pipes = self.pipes.clone();
        let line = tokio::task::spawn_blocking(move || {
            let mut pipes = pipes.lock().unwrap();
            writeln!(pipes.0, "{ask}").unwrap();
            pipes.0.flush().unwrap();
            let mut line = String::new();
            pipes.1.read_line(&mut line).unwrap();
            line
        });
        let line = line.await.unwrap();
        serde_json::from_str(&line).unwrap_or_else(|_| panic!("{:?} ended while it did {what}: {line}", self.sdk))
    }

    /// The same, when it has to work.
    #[track_caller]
    pub fn good(&self, what: &'static str, ask: Value) -> impl Future<Output = Value> {
        let place = std::panic::Location::caller();
        async move {
            let answer = self.ask(what, ask).await;
            assert_eq!(answer["ok"], true, "{place}: {:?} {what}: {answer}", self.sdk);
            answer
        }
    }

    /// One plain question, in the first format of this family.
    pub async fn question(&self, more: Value) -> Value {
        let mut ask =
            if self.sdk.is_anthropic() { json!({"params": hi(CLAUDE)}) } else { json!({"params": chat(GPT)}) };
        merge(&mut ask, &more);
        self.ask(if self.sdk.is_anthropic() { "create" } else { "chat" }, ask).await
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A small question to `/v1/messages`.
pub fn hi(model: &str) -> Value {
    json!({"model": model, "max_tokens": 1000, "messages": [{"role": "user", "content": "Halo"}]})
}

/// The same to `/v1/chat/completions`.
pub fn chat(model: &str) -> Value {
    json!({"model": model, "max_completion_tokens": 1000, "messages": [{"role": "user", "content": "Halo"}]})
}

/// Puts `more` into `into`, field by field.
pub fn merge(into: &mut Value, more: &Value) {
    match (into, more) {
        (Value::Object(into), Value::Object(more)) => {
            for (name, value) in more {
                merge(into.entry(name.clone()).or_insert(Value::Null), value);
            }
        }
        (into, more) => *into = more.clone(),
    }
}
