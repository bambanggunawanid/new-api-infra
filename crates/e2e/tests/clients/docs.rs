//! E35: every block of code on the documentation pages, against the finished server. A block that no test knows is an error.

use std::collections::BTreeSet;
use std::process::Command;

use blance_shapes::Scope;
use blance_shapes::codes::{ALL, Door};
use blance_testkit::{Answer, Ask, plain_client};
use futures_util::stream::{self, StreamExt as _};
use serde_json::{Value, json};

use crate::common::{Ran, Shop, alone, has_result, node_folder, others, run};
use crate::setup::Home;

/// A block of code on a page.
#[derive(Clone, Debug)]
pub struct Fence {
    pub page: String,
    /// The heading above it.
    pub heading: String,
    pub language: String,
    pub title: String,
    pub text: String,
}

impl Fence {
    fn name(&self) -> String {
        format!("{}#{} ({} {})", self.page, self.heading, self.language, self.title)
    }
}

/// A page as text, as the server gives it: with real addresses and models.
pub struct Page {
    pub text: String,
    fences: Vec<Fence>,
}

impl Page {
    pub async fn read(shop: &Shop, name: &str) -> Self {
        let answer = plain_client().get(format!("{}/docs/{name}.md", shop.stack.site)).send().await.unwrap();
        assert_eq!(answer.status(), 200, "{name}");
        let text = answer.text().await.unwrap();
        let (mut fences, mut heading, mut open) = (Vec::new(), String::new(), None::<Fence>);
        for line in text.lines() {
            match &mut open {
                Some(fence) if line == "```" => {
                    fences.push(fence.clone());
                    open = None;
                }
                Some(fence) => fence.text += &format!("{line}\n"),
                None => {
                    if let Some(info) = line.strip_prefix("```") {
                        let (language, title) = info.split_once(' ').unwrap_or((info, ""));
                        let (language, title) = (language.to_owned(), title.to_owned());
                        let (page, heading) = (name.to_owned(), heading.clone());
                        open = Some(Fence { page, heading, language, title, text: String::new() });
                    } else if line.starts_with('#') {
                        line.trim_start_matches(['#', ' ']).clone_into(&mut heading);
                    }
                }
            }
        }
        Self { text, fences }
    }

    /// The first block under this heading. The order of the parts depends on what can be downloaded today.
    pub fn under(&self, heading: &str) -> &Fence {
        let found = self.fences.iter().find(|f| f.heading == heading && !matches!(f.language.as_str(), "bash"));
        found.unwrap_or_else(|| panic!("no block under {heading}"))
    }

    /// The first block under this heading in this language.
    pub fn block(&self, heading: &str, language: &str) -> &Fence {
        let found = self.fences.iter().find(|f| f.heading == heading && f.language == language);
        found.unwrap_or_else(|| panic!("no block {language} under {heading}"))
    }

    /// The blocks with this language and title.
    pub fn fences(&self, language: &str, title: &str) -> Vec<&Fence> {
        let found: Vec<&Fence> = self.fences.iter().filter(|f| f.language == language && f.title == title).collect();
        assert!(!found.is_empty(), "no block {language} {title}");
        found
    }
}

async fn all_fences(shop: &Shop) -> Vec<Fence> {
    let list =
        plain_client().get(format!("{}/docs/llms.txt", shop.stack.site)).send().await.unwrap().text().await.unwrap();
    let names: BTreeSet<String> = list
        .split("/docs/")
        .skip(1)
        .filter_map(|rest| rest.split_once(".md)").map(|(name, _)| name.to_owned()))
        .filter(|name| !name.contains([' ', '\n']))
        .collect();
    assert!(names.len() >= 18, "{names:?}");
    let mut all = Vec::new();
    for name in &names {
        all.extend(Page::read(shop, name).await.fences);
    }
    all
}

/// Who runs a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Runner {
    /// In a shell, here.
    Curl,
    /// Needs an SDK or Node.js.
    Python,
    Node,
    /// The variables that the SDKs read by themselves.
    Variables,
    /// Compared with a real answer.
    Json,
    /// Lines of our own command line: [`e35_the_lines_for_the_command_line_run`].
    Blance,
    /// In `setup.rs`, `claude.rs`, `codex.rs`, `screen.rs` and `tools.rs`.
    ToolSettings,
    /// Checked by reading.
    Read,
}

fn runner(fence: &Fence) -> Runner {
    let is_ours = |text: &str| text.lines().any(|line| line.starts_with("blance ") || line.contains("| blance "));
    match (fence.language.as_str(), fence.title.as_str(), fence.page.as_str()) {
        ("bash", "curl", _) => Runner::Curl,
        ("python", "openai" | "anthropic" | "requests", _) => Runner::Python,
        ("javascript", "openai" | "anthropic" | "fetch", _) => Runner::Node,
        ("bash", "openai" | "anthropic", "sdks") => Runner::Variables,
        ("json", title, _) if title.ends_with(".json") => Runner::ToolSettings,
        ("json", _, _) => Runner::Json,
        ("toml" | "yaml", _, "coding-tools") => Runner::ToolSettings,
        ("bash", "", "coding-tools" | "command-line") if is_ours(&fence.text) => Runner::Blance,
        ("bash", "", "coding-tools")
            if ["claude\n", "codex\n", "codex --profile", "aider --model", "llm -m", "CLAUDE_CODE_MAX_OUTPUT"]
                .iter()
                .any(|t| fence.text.contains(t))
                || fence.heading == "OpenCode" =>
        {
            Runner::ToolSettings
        }
        ("diff" | "text", _, _)
        | ("bash", _, "quickstart" | "desktop")
        | ("powershell", _, _)
        | ("toml", _, "command-line") => Runner::Read,
        _ => panic!("no test runs the block {}: say here who does", fence.name()),
    }
}

/// A maker's model that answers what the samples ask.
fn answers(ask: &Ask) -> Option<Answer> {
    let body = ask.body.to_string();
    if body.contains("get_weather") {
        return Some(match has_result(ask) {
            true => Answer::text("It is 31 degrees and sunny in Jakarta.").think(20),
            false => Answer::tool("get_weather", r#"{"city":"Jakarta"}"#).think(20),
        });
    }
    if body.contains("Borobudur") {
        return Some(Answer::text(r#"{"city":"Magelang","province":"Central Java"}"#));
    }
    body.contains("How high").then(|| Answer::text("2.968 metres."))
}

/// What a sample must print, when it says more than any answer.
fn expected(fence: &Fence) -> &'static str {
    match (fence.page.as_str(), fence.heading.as_str()) {
        (_, "Tools") => "31 degrees",
        ("chat-completions", "JSON answers") => "Magelang",
        ("messages", "Prompt cache") => "Written:",
        ("messages", "Count tokens") => "25",
        ("models", "List models") => "claude-",
        ("sdks", "Headers you get back") => "Answer limit:",
        ("errors", "Request ID") => "req_",
        ("responses", "Conversations") => "2.968",
        ("account-api", "Balance") => "rupiah are free",
        ("embeddings", _) => "1 8",
        _ => "",
    }
}

struct Library {
    shop: Shop,
    token: String,
    key_id: String,
}

impl Library {
    async fn open() -> Self {
        let shop = Shop::open().await;
        shop.model().when(answers);
        let scopes = vec![Scope::AccountRead, Scope::KeysRead, Scope::KeysWrite];
        let token = shop.stack.token_with(&shop.buyer, scopes, 1_000_000).await;
        // One sample pauses the key of the page.
        let key_id = shop.stack.db.key(&shop.buyer.buyer).await.id.to_string();
        Self { shop, token, key_id }
    }

    fn variables(&self, command: &mut Command) {
        command.env("BLANCE_API_KEY", self.shop.key.secret.expose()).env("BLANCE_TOKEN", &self.token);
    }

    /// Runs a block as it stands on the page.
    async fn run(&self, fence: &Fence) -> Ran {
        match runner(fence) {
            Runner::Python => {
                let home = tempfile::tempdir().unwrap();
                let file = home.path().join("sample.py");
                std::fs::write(&file, &fence.text).unwrap();
                let mut command = alone(others().join("py/bin/python"), home.path());
                self.variables(command.arg(file));
                run(command).await
            }
            Runner::Node => {
                let home = node_folder();
                let file = home.path().join("sample.mjs");
                std::fs::write(&file, &fence.text).unwrap();
                let mut command = alone("node", home.path());
                self.variables(command.arg(file));
                run(command).await
            }
            _ => {
                let home = tempfile::tempdir().unwrap();
                // The status stands behind the answer. A stream of the account never ends by itself.
                let own = "curl() { command curl -sS --max-time 20 -w '\\n[%{http_code}]' \"$@\"; }\n";
                // The page shows how the token gets there, with dots for it, and the example key of the page.
                let text = fence.text.replace("export BLANCE_TOKEN=\"blc_pt_...\"", "");
                let text =
                    text.replace("key_7Kq2mZ0aBcDeFgHi", &self.key_id).replace("\"version\": 4", "\"version\": 1");
                let mut command = alone("bash", home.path());
                let text = if text.contains("/api/v1/live") { text.replace("curl -N", "curl -N -m 3") } else { text };
                self.variables(command.arg("-c").arg(format!("{own}{text}")));
                run(command).await
            }
        }
    }
}

/// Runs these blocks, four at a time, and looks at what they print. Returns their names with the output.
async fn run_all(library: &Library, fences: Vec<Fence>) -> Vec<(Fence, Ran)> {
    let runs = fences.into_iter().map(|fence| async move {
        let ran = library.run(&fence).await;
        (fence, ran)
    });
    stream::iter(runs).buffer_unordered(4).collect().await
}

#[tokio::test]
async fn e35_every_curl_sample_works_as_it_stands_on_the_page() {
    let library = Library::open().await;
    let fences: Vec<Fence> =
        all_fences(&library.shop).await.into_iter().filter(|f| runner(f) == Runner::Curl).collect();
    assert!(fences.len() >= 15, "{}", fences.len());
    for (fence, ran) in run_all(&library, fences).await {
        let name = fence.name();
        let is_live = fence.text.contains("/api/v1/live");
        let status = ran.out.rsplit('[').next().unwrap_or_default().trim_end_matches([']', '\n']).to_owned();
        assert!(["200", "201"].contains(&status.as_str()), "{name}: {ran:?}");
        assert_eq!(ran.code, if is_live { 28 } else { 0 }, "{name}: {ran:?}");
        if fence.text.contains("\"stream\": true") {
            let end = if fence.text.contains("/v1/messages") {
                "event: message_stop"
            } else if fence.text.contains("/v1/responses") {
                "event: response.completed"
            } else {
                "data: [DONE]"
            };
            assert!(ran.out.contains(end), "{name}: {ran:?}");
        } else if !is_live && !fence.text.contains("curl -i") {
            let body = ran.out.rsplit_once("\n[").unwrap().0;
            assert!(serde_json::from_str::<Value>(body).is_ok(), "{name}: {ran:?}");
        }
    }
    library.shop.is_clean().await;
}

#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn e35_every_python_and_javascript_sample_works_as_it_stands_on_the_page() {
    let library = Library::open().await;
    let is_mine = |fence: &Fence| matches!(runner(fence), Runner::Python | Runner::Node);
    let fences: Vec<Fence> = all_fences(&library.shop).await.into_iter().filter(is_mine).collect();
    assert!(fences.len() >= 55, "{}", fences.len());
    println!("{} samples", fences.len());
    for (fence, ran) in run_all(&library, fences).await {
        let name = fence.name();
        assert_eq!((ran.code, ran.err.as_str()), (0, ""), "{name}: {ran:?}");
        for sign in ["The stream broke", "not complete", "undefined", "No connection"] {
            assert!(!ran.out.contains(sign), "{name} says {sign}: {ran:?}");
        }
        // One only sets up the client, others only keep the new key.
        let is_silent = fence.heading == "Set up a client"
            || !(fence.text.contains("print(") || fence.text.contains("console.log") || fence.text.contains("stdout"));
        assert!(is_silent || !ran.out.trim().is_empty(), "{name} prints nothing");
        if !is_silent {
            assert!(ran.out.contains(expected(&fence)), "{name}: {ran:?}");
        }
    }
    library.shop.is_clean().await;
}

/// The samples for errors, each with the errors that it handles.
#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn e35_the_samples_for_errors_say_what_is_wrong() {
    let mut library = Library::open().await;
    let page = Page::read(&library.shop, "errors").await;
    let fences: Vec<Fence> = page.fences.iter().filter(|f| f.heading == "Handle errors in code").cloned().collect();
    assert_eq!(fences.len(), 4);
    let small = library.shop.customer("cap", 90_000, 500).await;
    let poor = library.shop.customer("poor", 500, 9_000).await;
    let paused = library.shop.customer("paused", 9_000, 9_000).await;
    library.shop.stack.db.sql(format!("UPDATE api_keys SET state = 'paused' WHERE id = {}", paused.row.0)).await;
    for (key, says) in [(small, "Raise the cap of this key."), (poor, "Add credit."), (paused, "403 key_paused req_")] {
        library.shop.key = key;
        for (fence, ran) in run_all(&library, fences.clone()).await {
            assert!(ran.code == 0 && ran.out.contains(says), "{}: {ran:?}", fence.name());
        }
    }
    // Nobody is at that address.
    let nowhere = blance_testkit::free_port();
    for fence in &fences {
        let mut fence = fence.clone();
        fence.text = fence.text.replace(&library.shop.front.url(), &format!("http://{}", nowhere.addr()));
        let ran = library.run(&fence).await;
        assert!(ran.code == 0 && ran.out.contains("No connection:"), "{}: {ran:?}", fence.name());
    }
}

#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn e35_the_sdks_read_the_variables_that_the_page_names() {
    let library = Library::open().await;
    let page = Page::read(&library.shop, "sdks").await;
    let node = node_folder();
    let python = others().join("py/bin/python").display().to_string();
    let programs = [
        ("openai", format!("{python} -c \"from openai import OpenAI; print(len(list(OpenAI().models.list())))\"")),
        ("openai", "node -e \"import('openai').then(async (m) => { let n = 0; for await (const _ of new m.default().models.list()) n++; console.log(n); })\"".to_owned()),
        ("anthropic", format!("{python} -c \"from anthropic import Anthropic; print(len(list(Anthropic().models.list())))\"")),
        ("anthropic", "node -e \"import('@anthropic-ai/sdk').then(async (m) => { let n = 0; for await (const _ of new m.default().models.list()) n++; console.log(n); })\"".to_owned()),
    ];
    for (title, program) in programs {
        let exports = page.fences("bash", title)[0].text.replace("YOUR_API_KEY", library.shop.key.secret.expose());
        let mut command = alone("bash", node.path());
        command.arg("-c").arg(format!("{exports}{program}"));
        assert_eq!(run(command).await.good(), "15\n", "{program}");
    }
}

/// The lines for `llm`. It asks for the key at the terminal; a test has none, so it gets it another way.
#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn e35_the_lines_for_llm_work() {
    let library = Library::open().await;
    let page = Page::read(&library.shop, "coding-tools").await;
    let block = page.fences.iter().find(|fence| fence.heading == "llm").unwrap();
    let secret = library.shop.key.secret.expose();
    let text = block.text.replace("keys set blance", &format!("keys set blance --value {secret}"));
    let text = text.replace("YOUR_MODEL", crate::common::HAIKU);
    let home = tempfile::tempdir().unwrap();
    let mut command = alone("bash", home.path());
    let path = format!("{}:{}", others().join("py/bin").display(), std::env::var("PATH").unwrap());
    command.arg("-ec").arg(text).env("PATH", path).stdin(std::process::Stdio::null());
    assert!(run(command).await.good().contains("Hello from the mock model."));
    library.shop.is_clean().await;
}

/// Every name in `shown` is in `real`, with the same kind of value. Lists are compared by their first item.
pub fn is_shown(shown: &Value, real: &Value, place: &str) {
    match (shown, real) {
        (Value::Object(shown), Value::Object(real)) => {
            for (name, value) in shown {
                let there =
                    real.get(name).unwrap_or_else(|| panic!("{place}.{name} is only in the documentation: {real:?}"));
                is_shown(value, there, &format!("{place}.{name}"));
            }
        }
        (Value::Array(shown), Value::Array(real)) => {
            if let (Some(shown), Some(real)) = (shown.first(), real.first()) {
                is_shown(shown, real, &format!("{place}[0]"));
            }
        }
        (Value::Null, _) | (_, Value::Null) => {}
        (shown, real) => {
            let kind = std::mem::discriminant::<Value>;
            assert_eq!(kind(shown), kind(real), "{place}: {shown} in the documentation, really {real}");
        }
    }
}

#[tokio::test]
async fn e35_the_example_answers_have_the_shape_of_real_ones() {
    let library = Library::open().await;
    let shop = &library.shop;
    for name in ["chat-completions", "messages", "embeddings", "models"] {
        let page = Page::read(shop, name).await;
        let example = page.fences("json", "Example answer")[0];
        let curl = page.fences("bash", "curl")[0];
        let ran = library.run(curl).await;
        let real: Value = serde_json::from_str(ran.out.rsplit_once("\n[").unwrap().0).unwrap();
        is_shown(&serde_json::from_str(&example.text).unwrap(), &real, name);
    }
    // The example of a key over its cap, in both shapes.
    let small = shop.customer("cap", 90_000, 500).await;
    let errors = Page::read(shop, "errors").await;
    let messages = Page::read(shop, "messages").await;
    for (path, shown) in [
        ("/v1/messages", errors.fences("json", "Anthropic shape")[0]),
        ("/v1/messages", messages.fences("json", "Example error")[0]),
        ("/v1/chat/completions", errors.fences("json", "OpenAI shape")[0]),
    ] {
        let body =
            json!({"model": crate::common::HAIKU, "max_tokens": 2048, "messages": [{"role": "user", "content": "x"}]});
        let answer = plain_client()
            .post(format!("{}{path}", shop.front.url()))
            .header("authorization", small.bearer())
            .body(body.to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), 402);
        let real: Value = serde_json::from_str(&answer.text().await.unwrap()).unwrap();
        let shown: Value = serde_json::from_str(&shown.text).unwrap();
        is_shown(&shown, &real, path);
        assert_eq!(
            (&shown["error"]["type"], &shown["error"]["code"]),
            (&real["error"]["type"], &real["error"]["code"])
        );
    }
    // The picture of a stream names what really comes, in the same order.
    let streaming = Page::read(shop, "streaming").await;
    for (at, curl) in [(0, 0), (1, 1)] {
        let shown = &streaming.fences("text", "Example stream")[at].text;
        let real = library.run(streaming.fences("bash", "curl")[curl]).await.out;
        let steps = |text: &str| {
            let mut steps: Vec<String> = Vec::new();
            for line in text.lines().filter_map(|line| line.strip_prefix("data: ")) {
                let value: Value = serde_json::from_str(line).unwrap_or(json!({"type": line}));
                let step = value["type"].as_str().map_or_else(
                    || {
                        let choice = &value["choices"][0];
                        let parts = [&choice["delta"]["role"], &choice["finish_reason"]].map(Value::is_string);
                        let text = choice["delta"]["content"].as_str().is_some_and(|text| !text.is_empty());
                        format!("role {} end {} text {text} usage {}", parts[0], parts[1], value["usage"].is_object())
                    },
                    str::to_owned,
                );
                if step != "ping" && steps.last() != Some(&step) {
                    steps.push(step);
                }
            }
            steps
        };
        assert_eq!(steps(shown), steps(&real), "{real}");
    }
}

#[tokio::test]
async fn e35_the_lines_for_the_command_line_run() {
    let library = Library::open().await;
    let shop = &library.shop;
    let home = Home::signed_in(shop, 5_000_000).await;
    home.write("build.log", "error: it does not build\n");
    home.write("key.txt", &format!("{}\n", shop.key.secret.expose()));
    let fences: Vec<Fence> = all_fences(shop).await.into_iter().filter(|f| runner(f) == Runner::Blance).collect();
    assert!(fences.len() >= 12, "{}", fences.len());
    let shell = async |line: &str| {
        let mut command = home.command("bash");
        command.arg("-c").arg(format!("set -o pipefail; {line}"));
        run(command).await
    };
    let git =
        "git init -q work; cd work; git config user.email a@example.com; git config user.name A; echo a > a; git add a";
    shell(git).await.good();
    let name = shop.stack.db.one::<String>("SELECT name FROM api_keys WHERE kind = 'device'").await;
    let mut ran = 0;
    for line in fences.iter().flat_map(|fence| fence.text.lines()) {
        let line = line.trim();
        // These wait for a person, change the program itself, or sign in once more: E36 and `Home` do that.
        let is_for_people =
            ["blance login", "blance login --device", "blance chat", "blance run claude", "blance update"]
                .contains(&line);
        if line.is_empty() || line.starts_with(['#', 'e']) || is_for_people {
            continue;
        }
        let mut own = line.replace("budi-laptop", &format!("'{name}'"));
        if line.contains(" ID") {
            let list = shell("blance history list --json").await.good();
            let list: Value = serde_json::from_str(&list).unwrap();
            own = own.replace("ID", list["data"][0]["id"].as_str().unwrap_or_else(|| panic!("{list}")));
        }
        if line.starts_with("git diff") {
            own = format!("cd work; {}", own.replace("git diff", "git diff --cached"));
        }
        if ["setup", "delete", "clear", "create", "keys cap"].iter().any(|word| line.contains(word)) {
            own += " --yes";
        }
        if line.contains("--with-key") {
            own = format!("BLANCE_CONFIG_DIR={} {own}", home.path("another").display());
        }
        let done = shell(&own).await;
        assert_eq!(done.code, 0, "{line}: {done:?}");
        ran += 1;
    }
    assert!(ran >= 18, "{ran}");
    shop.is_clean().await;
}

#[tokio::test]
async fn e35_what_is_only_read_is_right_too() {
    let library = Library::open().await;
    let shop = &library.shop;
    for fence in all_fences(shop).await {
        let name = fence.name();
        match (runner(&fence), fence.language.as_str(), fence.title.as_str()) {
            (Runner::Json, _, _) => {
                assert!(serde_json::from_str::<Value>(&fence.text).is_ok(), "{name}");
            }
            (Runner::ToolSettings, "toml", _) => assert!(fence.text.parse::<toml::Table>().is_ok(), "{name}"),
            (Runner::ToolSettings, "json", _) => {
                assert!(serde_json::from_str::<Value>(&fence.text).is_ok(), "{name}");
            }
            (Runner::Read, "diff", _) => {
                // The old lines and the new ones differ in the address and the key, nothing else.
                let part = |sign: char| {
                    let lines = fence.text.lines().filter(move |line| line.starts_with(sign));
                    lines.map(|line| line[1..].trim().to_owned()).collect::<Vec<_>>()
                };
                assert_eq!((part('-').len(), part('+').len()), (1, 2), "{name}");
                assert!(part('+')[0].contains(&shop.front.url()) && part('+')[1].contains("BLANCE_API_KEY"), "{name}");
                let anthropic = fence.title.contains("anthropic");
                assert_eq!(part('+')[0].contains("/v1"), !anthropic, "{name}");
            }
            (Runner::Read, "text", "Regular expression") => {
                let secret = shop.key.secret.expose();
                assert!(fence.text.contains(r"\bsk-blc-[0-9A-Za-z]{38}\b"), "{name}");
                let rest = secret.strip_prefix("sk-blc-").unwrap();
                assert!(rest.len() == 38 && rest.chars().all(|c| c.is_ascii_alphanumeric()), "{}", secret.len());
            }
            (Runner::Read, "bash", _) if fence.page == "desktop" => {
                // The names are those that `deploy/dist/release.sh` allows for the files on the page Apps.
                let home = tempfile::tempdir().unwrap();
                for file in ["linux-x86_64.deb", "macos-universal.dmg"] {
                    std::fs::write(home.path().join(format!("blance-desktop-1.2.3-{file}")), "abc").unwrap();
                }
                let mut command = alone("bash", home.path());
                let said = run({
                    command.arg("-ec").arg(&fence.text);
                    command
                })
                .await
                .good();
                let sum = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  blance-desktop-1.2.3-";
                assert!(said.lines().count() == 1 && said.starts_with(sum), "{name}: {said}");
            }
            (Runner::Read, "bash", title) if title != "macOS and Linux" => {
                let known =
                    [include_str!("../../clients/requirements.txt"), include_str!("../../clients/package.json")];
                let package = fence.text.trim().rsplit(' ').next().unwrap();
                assert!(known.iter().any(|list| list.contains(package)), "{name}: {package}");
            }
            _ => {}
        }
    }
    // The table of versions is the list that `clients/run.sh` installs.
    let sdks = Page::read(shop, "sdks").await.text;
    let packages: Value = serde_json::from_str(include_str!("../../clients/package.json")).unwrap();
    let python = |name: &str| {
        let lines = include_str!("../../clients/requirements.txt").lines();
        lines.filter_map(|line| line.split_once("==")).find(|(package, _)| *package == name).unwrap().1.to_owned()
    };
    let node = |name: &str| packages["dependencies"][name].as_str().unwrap().to_owned();
    for (row, version) in [
        ("| `openai` for Python |", python("openai")),
        ("| `openai` for Node.js |", node("openai")),
        ("| `anthropic` for Python |", python("anthropic")),
        ("| `@anthropic-ai/sdk` for Node.js |", node("@anthropic-ai/sdk")),
    ] {
        assert!(sdks.contains(&format!("{row} {version} |")), "{row} {version}");
    }
}

#[tokio::test]
async fn e35_links_anchors_the_table_of_errors_and_the_files_for_machines_are_right() {
    let shop = Shop::open().await;
    let get = async |path: &str| {
        let answer = plain_client().get(format!("{}{path}", shop.stack.site)).send().await.unwrap();
        (answer.status().as_u16(), answer.text().await.unwrap())
    };
    let (status, map) = get("/sitemap.xml").await;
    assert_eq!(status, 200);
    let addresses: Vec<String> =
        map.split("<loc>").skip(1).map(|rest| rest.split('<').next().unwrap().to_owned()).collect();
    assert!(addresses.iter().filter(|address| address.contains("/docs")).count() >= 18, "{addresses:?}");
    let (mut pages, mut links) = (std::collections::BTreeMap::new(), BTreeSet::new());
    for address in &addresses {
        let path = address.strip_prefix(&shop.stack.site).unwrap().to_owned();
        let path = if path.is_empty() { "/".to_owned() } else { path };
        let (status, html) = get(&path).await;
        assert_eq!(status, 200, "{path}");
        for link in html.split("href=\"").skip(1).map(|rest| rest.split('"').next().unwrap().replace("&amp;", "&")) {
            let link = link.strip_prefix(&shop.stack.site).unwrap_or(&link).to_owned();
            if link.starts_with('/') || link.starts_with('#') {
                links.insert(if link.starts_with('#') { format!("{path}{link}") } else { link });
            }
        }
        pages.insert(path, html);
    }
    for link in &links {
        let (path, anchor) = link.split_once('#').unwrap_or((link, ""));
        if !pages.contains_key(path) {
            let (status, html) = get(path).await;
            // Pages of the account lead to the sign-in first.
            assert!(status < 400, "{link}: {status}");
            pages.insert(path.to_owned(), html);
        }
        if !anchor.is_empty() && !path.starts_with("/app") {
            assert!(pages[path].contains(&format!("id=\"{anchor}\"")), "{link} leads nowhere on its page");
        }
    }
    println!("{} pages, {} links", addresses.len(), links.len());
    let errors = &pages["/docs/errors"];
    for code in ALL {
        let has = errors.contains(&format!("id=\"{}\"", code.info().code));
        assert_eq!(has, code.info().door != Door::Pages, "{code:?}");
    }
    let (status, robots) = get("/robots.txt").await;
    assert!(status == 200 && robots.contains("/sitemap.xml"), "{robots}");
    assert!(get("/llms.txt").await.1.contains("/docs/quickstart"));
    assert!(get("/docs/search?list=1&q=rate_limited").await.1.contains("/docs/errors#rate_limited"));
}
