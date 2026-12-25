//! E37: `blance setup` on the settings of the real tools, with the finished command line and the finished server.

use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use blance_e2e::{PASSWORD, Program};
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::common::{GPT_MINI, Ran, Shop, run, run_with};

/// The computer of a customer: an empty home, and our command line in the path.
pub struct Home {
    pub folder: TempDir,
    site: String,
}

impl Home {
    pub fn new(shop: &Shop) -> Self {
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(folder.path().join("bin")).unwrap();
        std::os::unix::fs::symlink(Program::Cli.path(), folder.path().join("bin/blance")).unwrap();
        Self { folder, site: shop.stack.site.clone() }
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    pub fn write(&self, name: &str, text: &str) {
        let path = self.path(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    pub fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(name)).unwrap_or_else(|error| panic!("{name}: {error}"))
    }

    /// The environment of this computer for any program. The address of the test server is the only thing that a customer
    /// does not have there.
    pub fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut command = crate::common::alone(program, self.folder.path());
        let path = std::env::var("PATH").unwrap_or_default();
        command.env("PATH", format!("{}:{path}", self.path("bin").display()));
        command.env("BLANCE_BASE_URL", &self.site).env("BLANCE_NO_UPDATE_CHECK", "1").env("LC_ALL", "C.UTF-8");
        command
    }

    /// `blance …`
    pub async fn blance(&self, args: &str) -> Ran {
        let mut command = self.command(self.path("bin/blance"));
        command.args(args.split_whitespace());
        run(command).await
    }

    /// Signs in with a key alone, as on a server.
    pub async fn with_key(shop: &Shop) -> Self {
        let home = Self::new(shop);
        let mut command = home.command(home.path("bin/blance"));
        command.args(["login", "--with-key"]);
        run_with(command, &format!("{}\n", shop.key.secret.expose())).await.good();
        home
    }

    /// `blance login --device`, and the customer who types the code into a browser and allows this much a month.
    pub async fn signed_in(shop: &Shop, rupiah: u32) -> Self {
        let home = Self::new(shop);
        let mut command = home.command(home.path("bin/blance"));
        command.args(["login", "--device"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
        let mut child = command.spawn().unwrap();
        let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
        let read = tokio::task::spawn_blocking(move || {
            let code = lines.by_ref().map_while(Result::ok).find_map(|line| {
                let is_code = |word: &&str| {
                    word.len() == 9
                        && word.as_bytes()[4] == b'-'
                        && word.replace('-', "").chars().all(|c| c.is_ascii_uppercase())
                };
                line.split_whitespace().find(is_code).map(str::to_owned)
            });
            (code, lines)
        });
        let (code, lines) = read.await.unwrap();
        let code = code.expect("the command line shows a code");
        let mut visitor = shop.stack.visitor();
        visitor.sign_in(&shop.buyer).await;
        visitor.get("/device").await;
        let page = visitor.send("/device/check", &[("code", &code)]).await;
        assert_eq!(page.status, 200, "{}", page.words());
        let own = rupiah.to_string();
        let answers = [
            ("answer", "allow"),
            ("cap", "own"),
            ("own", &own),
            ("period", "month"),
            ("keys_write", "on"),
            ("_proof", PASSWORD),
        ];
        let done = visitor.send("/device/done", &answers).await;
        assert_eq!(done.leads_to(), "/device/done", "{}", done.words());
        let ended = tokio::task::spawn_blocking(move || {
            let rest: Vec<String> = lines.map_while(Result::ok).collect();
            (child.wait().unwrap(), rest)
        });
        let (status, rest) = ended.await.unwrap();
        assert!(status.success(), "{rest:?}");
        home
    }
}

/// Some tools leave a server of their own behind, which would live on without its home.
impl Drop for Home {
    fn drop(&mut self) {
        for process in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
            let is_from_here = std::fs::read_link(process.path().join("exe"))
                .is_ok_and(|program| program.starts_with(self.folder.path()))
                || std::fs::read(process.path().join("environ")).is_ok_and(|all| {
                    let home = format!("HOME={}", self.folder.path().display());
                    all.split(|byte| *byte == 0).any(|one| one == home.as_bytes())
                });
            if let (true, Some(id)) = (is_from_here, process.file_name().to_str()) {
                let _ = Command::new("kill").args(["-9", id]).stderr(Stdio::null()).status();
            }
        }
    }
}

/// Settings as people really have them: with comments, other entries, odd spaces, and no line end at the end.
const CLAUDE_CODE: &str = "{\n  // my own settings\n  \"permissions\": { \"allow\": [\"Bash(ls:*)\"] },\n\n  \"env\": {\n    \"EDITOR\" : \"vim\", // mine\n  },\n  \"theme\": \"dark\"\n}";
const CODEX: &str = "# mine\nmodel_reasoning_effort = \"low\"   # quick\n\n[tui]\nnotifications = false\n\n[projects.\"/work/a b\"]\ntrust_level = \"trusted\"\n";
const OPEN_CODE: &str = "{\r\n  \"$schema\": \"https://opencode.ai/config.json\",\r\n  \"theme\": \"system\"\r\n}\r\n";
const ZED: &str = "// Zed settings\n{\n  \"buffer_font_size\": 15,\n  \"language_models\": { \"ollama\": { \"api_url\": \"http://localhost:11434\" } },\n}\n";
const CONTINUE: &str = "name: Mine\nversion: 1.0.0\nmodels:\n  # the small one\n  - name: Local\n    provider: ollama\n    model: qwen\ncontext:\n  - provider: file\n";

const TOOLS: [(&str, &str, &str); 5] = [
    ("claude-code", ".claude/settings.json", CLAUDE_CODE),
    ("codex", ".codex/config.toml", CODEX),
    ("opencode", ".config/opencode/opencode.json", OPEN_CODE),
    ("zed", ".config/zed/settings.json", ZED),
    ("continue", ".continue/config.yaml", CONTINUE),
];

/// Every file below a folder, but not our own notes about them.
fn files(folder: &Path) -> Vec<String> {
    let mut list = Vec::new();
    for (_, file, _) in TOOLS {
        let folder = folder.join(file).parent().unwrap().to_owned();
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            list.push(entry.path().display().to_string());
        }
    }
    list.sort();
    list
}

#[tokio::test]
async fn e37_each_tool_is_set_up_once_and_taken_back_to_the_same_bytes() {
    let shop = Shop::open().await;
    let home = Home::signed_in(&shop, 500_000).await;
    let secret = home.blance("token codex").await.good().trim().to_owned();
    for (tool, file, text) in TOOLS {
        home.write(file, text);
        let print = home.blance(&format!("setup {tool} --print")).await.good();
        assert!(print.contains(&shop.front.url()) && !print.contains(&secret), "{print}");
        assert_eq!(home.read(file), text, "{tool}: --print writes nothing");
        let no = home.blance(&format!("setup {tool}")).await;
        assert_eq!((no.code, home.read(file).as_str()), (2, text), "{tool}: a script has to say yes: {no:?}");
        home.blance(&format!("setup {tool} --yes")).await.good();
        let new = home.read(file);
        assert!(new.contains(&shop.front.url()), "{new}");
        assert_eq!(new.contains(&secret), tool == "continue", "{tool}: only Continue has no other place for the key");
        let again = home.blance(&format!("setup {tool} --yes")).await;
        assert!(again.err.contains("is set up already"), "{again:?}");
        assert_eq!(home.read(file), new, "{tool}: twice changes nothing");
        home.blance(&format!("setup {tool} --undo")).await.good();
        assert_eq!(home.read(file), text, "{tool}: the same bytes");
        let nothing = home.blance(&format!("setup {tool} --undo")).await;
        assert_eq!(nothing.code, 1, "{nothing:?}");
    }
    // What the customer wrote after us stays; what was ours goes.
    home.blance("setup claude-code --yes").await.good();
    let later = home.read(TOOLS[0].1).replace("\"dark\"", "\"light\"");
    home.write(TOOLS[0].1, &later);
    home.blance("setup claude-code --undo").await.good();
    assert_eq!(home.read(TOOLS[0].1), CLAUDE_CODE.replace("\"dark\"", "\"light\""));
}

#[tokio::test]
async fn e37_without_settings_the_files_are_made_and_taken_away_again() {
    let shop = Shop::open().await;
    let home = Home::with_key(&shop).await;
    for (tool, file, _) in TOOLS {
        home.blance(&format!("setup {tool} --yes")).await.good();
        assert!(home.path(file).is_file(), "{tool}");
        home.blance(&format!("setup {tool} --undo")).await.good();
        assert!(!home.path(file).exists(), "{tool}");
    }
    assert_eq!(files(home.folder.path()), Vec::<String>::new());
    for tool in ["llm", "aider", "vscode", "cline", "openai", "anthropic"] {
        let steps = home.blance(&format!("setup {tool}")).await.good();
        assert!(steps.contains(&shop.front.url()) && !steps.contains(shop.key.secret.expose().as_str()), "{steps}");
    }
    assert_eq!(home.blance("token claude-code").await.good(), format!("{}\n", shop.key.secret.expose()));
}

#[tokio::test]
async fn e37_a_tool_with_a_cap_gets_a_key_of_its_own_within_the_allowance() {
    let shop = Shop::open().await;
    let home = Home::signed_in(&shop, 100_000).await;
    // At first the key of this computer has all that was allowed. It gives a part of its cap in the same step.
    let done = home.blance("setup codex --cap 40000 --yes").await;
    assert!(done.code == 0 && done.err.contains("now has a cap of Rp 60.000 per month."), "{done:?}");
    let caps = async || {
        let sql = "SELECT group_concat(cap / 1000000, ' ') FROM (SELECT cap FROM api_keys WHERE state <> 'deleted' ORDER BY id DESC LIMIT 2)";
        shop.stack.db.one::<String>(sql).await
    };
    assert_eq!(caps().await, "40000 60000", "together what the customer allowed");
    let row = "SELECT name || '|' || cap || '|' || cap_period FROM api_keys ORDER BY id DESC LIMIT 1";
    let name = shop.stack.db.one::<String>(row).await;
    assert!(name.starts_with("codex on ") && name.ends_with("|40000000000|month"), "{name}");
    let (own, shared) = (home.blance("token codex").await.good(), home.blance("token claude-code").await.good());
    assert!(own != shared && own.starts_with("sk-blc-") && shared.starts_with("sk-blc-"));
    // Another cap changes the same key.
    home.blance("setup codex --cap 60000 --yes").await.good();
    assert!(shop.stack.db.one::<String>(row).await.ends_with("|60000000000|month"));
    assert_eq!(caps().await, "60000 40000", "the difference came from the key of this computer");
    // More than the customer allowed has to be allowed on the website, and nothing changes here.
    let before = home.read(".codex/config.toml");
    let much = home.blance("setup codex --cap 900000 --yes").await;
    assert!(much.code != 0 && much.err.contains(&shop.stack.site), "{much:?}");
    assert_eq!(home.read(".codex/config.toml"), before);
    let undone = home.blance("setup codex --undo").await;
    let line =
        undone.err.lines().find_map(|line| line.split_once("blance keys delete ")).expect("how to delete the key");
    assert!(!home.path(".codex/config.toml").exists());
    home.blance(&format!("keys delete {} --yes", line.1.trim())).await.good();
    assert_eq!(home.blance("token codex").await.good(), shared);
}

/// The blocks of the page "Coding tools" say what `blance setup` really writes.
#[tokio::test]
async fn e37_the_documentation_shows_what_is_written() {
    let shop = Shop::open().await;
    let home = Home::with_key(&shop).await;
    let page = crate::docs::Page::read(&shop, "coding-tools").await;
    home.blance("setup claude-code --yes").await.good();
    let mut written: Value = serde_json::from_str(&home.read(".claude/settings.json")).unwrap();
    let mut shown: Value = serde_json::from_str(&page.under("Set up Claude Code with blance").text).unwrap();
    for one in [&mut written, &mut shown] {
        for name in ["OPUS", "SONNET", "HAIKU"] {
            one["env"][format!("ANTHROPIC_DEFAULT_{name}_MODEL")] = json!("MODEL");
        }
        let helper = one["apiKeyHelper"].as_str().unwrap().rsplit('/').next().unwrap().to_owned();
        one["apiKeyHelper"] = helper.into();
    }
    assert_eq!(written, shown);
    home.blance(&format!("setup codex -m {GPT_MINI} --yes")).await.good();
    let read = |text: &str| -> toml::Table { text.parse().unwrap() };
    let mut written = read(&home.read(".codex/config.toml"));
    let mut shown = read(&page.under("Set up Codex with blance").text);
    for one in [&mut written, &mut shown] {
        one["model"] = "MODEL".into();
        let auth = one["model_providers"]["blance"]["auth"].as_table_mut().unwrap();
        let program = auth["command"].as_str().unwrap().rsplit('/').next().unwrap().to_owned();
        auth["command"] = program.into();
    }
    assert_eq!(written, shown);
    home.blance("setup opencode --yes").await.good();
    let mut written: Value = serde_json::from_str(&home.read(".config/opencode/opencode.json")).unwrap();
    let mut shown: Value = serde_json::from_str(&page.fences("json", "opencode.json")[0].text).unwrap();
    for one in [&mut written, &mut shown] {
        let models = one["providers"]["blance"]["models"].as_object_mut().unwrap();
        assert!(!models.is_empty() && models.values().all(|model| *model == json!({})), "{models:?}");
        models.clear();
    }
    assert_eq!(written, shown);
    // Zed takes numbers of its own from the list of models; the names of the fields are what counts.
    home.blance("setup zed --yes").await.good();
    let mut written: Value = serde_json::from_str(&home.read(".config/zed/settings.json")).unwrap();
    let mut shown: Value = serde_json::from_str(&page.under("Zed").text).unwrap();
    let brand = shown["language_models"]["anthropic_compatible"].as_object().unwrap().keys().next().unwrap().clone();
    for one in [&mut written, &mut shown] {
        let models = &mut one["language_models"]["anthropic_compatible"][&brand]["available_models"];
        assert!(!models.as_array().unwrap().is_empty());
        for model in models.as_array_mut().unwrap() {
            for value in model.as_object_mut().unwrap().values_mut().filter(|value| !value.is_object()) {
                *value = std::mem::take(value).as_str().map_or(json!(1), |_| json!("MODEL"));
            }
            model["capabilities"] = model["capabilities"].as_object().unwrap().keys().cloned().collect();
        }
        models.as_array_mut().unwrap().dedup();
    }
    assert_eq!(written, shown);
    home.blance("setup continue --yes").await.good();
    let written = home.read(".continue/config.yaml");
    // The same lines, but for the model and the key.
    let general = |text: &str| -> Vec<String> {
        let lines = text.lines().skip_while(|line| !line.starts_with("models:")).map(str::trim);
        let blank = |name: &str| ["- name", "model", "apiKey"].contains(&name);
        let line = |line: &str| match line.split_once(": ") {
            Some((name, _)) if blank(name) => name.to_owned(),
            Some((name, value)) => format!("{name}: {}", value.trim_matches('"')),
            None => line.to_owned(),
        };
        lines.map(line).collect()
    };
    assert_eq!(general(&written), general(&page.fences("yaml", "config.yaml")[0].text));
    // And the steps for VS Code print the same entry.
    let told = home.blance("setup vscode").await.good();
    let entry = &told[told.find("  {").unwrap()..=told.rfind('}').unwrap()];
    let written: Value = serde_json::from_str(entry).unwrap();
    let shown: Value = serde_json::from_str(&page.fences("json", "chatLanguageModels.json")[0].text).unwrap();
    crate::docs::is_shown(&shown, &written, "chatLanguageModels.json");
    crate::docs::is_shown(&written, &shown, "blance setup vscode");
}
