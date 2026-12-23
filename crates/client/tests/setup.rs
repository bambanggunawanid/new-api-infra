//! Setting up coding tools, against golden files with comments. `BLANCE_GOLDEN=write` writes the wanted files again; read
//! the difference before keeping it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test ends where something is wrong")]

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use blance_client::Site;
use blance_client::places::{Places, System, Vars};
use blance_client::setup::{Facts, Picks, Plan, SetupError, Side, Steps, Tool, Undone, find, launch, plan, undo};
use blance_common::TestClock;
use blance_shapes::Endpoint::{Chat, Messages, Responses};
use blance_shapes::ModelCard;
use common::facts::{KEY, card};
use common::{Stand, http, secret};

fn cards() -> Vec<ModelCard> {
    vec![
        card("claude-opus-5-6", &[Messages, Chat], "x"),
        card("claude-sonnet-5-6", &[Messages, Chat], "x"),
        card("claude-haiku-4-5", &[Messages, Chat], "x"),
        card("gpt-6", &[Responses, Messages, Chat], "x"),
    ]
}

async fn site() -> Site {
    let (stand, (http, ..)) = (Stand::new().await, http());
    let mut site = stand.site(&http).await;
    site.api = blance_common::Origin::parse("https://api.example.com").unwrap();
    site
}

struct Bench {
    dir: tempfile::TempDir,
    vars: Vars,
    places: Places,
    facts: Facts,
    clock: TestClock,
}

impl Bench {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        // The real path, because the library shows the file behind every link.
        let home = fs::canonicalize(dir.path()).unwrap();
        let vars = Vars::from_pairs([("HOME", home.to_str().unwrap()), ("PATH", home.join("bin").to_str().unwrap())]);
        let places = Places::find(&vars, System::Linux).unwrap();
        let picks = Picks { models: cards(), wished: None };
        let facts = Facts::new(&site().await, "/opt/blance/blance".into(), picks, secret(KEY));
        Self { dir, vars, places, facts, clock: TestClock::default() }
    }

    fn settings(&self, tool: Tool) -> PathBuf {
        find(tool, &self.vars, &self.places).settings.unwrap()
    }

    fn write(&self, tool: Tool, text: &str) -> PathBuf {
        let path = self.settings(tool);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    fn plan(&self, tool: Tool) -> Result<Plan, SetupError> {
        plan(tool, &self.facts, &self.vars, &self.places)
    }

    fn set_up(&self, tool: Tool) -> Option<PathBuf> {
        match self.plan(tool).unwrap() {
            Plan::Edit(edit) => edit.apply(&self.clock).unwrap().copy,
            other => panic!("{other:?}"),
        }
    }
}

/// Tool, golden file, and its ending.
const FILES: [(Tool, &str, &str); 5] = [
    (Tool::ClaudeCode, "claude-code", "json"),
    (Tool::Codex, "codex", "toml"),
    (Tool::OpenCode, "opencode", "jsonc"),
    (Tool::Zed, "zed", "json"),
    (Tool::Continue, "continue", "yaml"),
];

fn golden(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden").join(name)
}

fn check(name: &str, text: &str) {
    let path = golden(name);
    if std::env::var("BLANCE_GOLDEN").is_ok_and(|v| v == "write") {
        fs::write(&path, text).unwrap();
    }
    assert_eq!(text, fs::read_to_string(&path).unwrap(), "{name}");
}

fn before(bench: &Bench, tool: Tool, name: &str, ending: &str) -> (PathBuf, String) {
    let text = fs::read_to_string(golden(&format!("{name}.before.{ending}"))).unwrap();
    if tool == Tool::OpenCode {
        // Found only when it is there: the plain name comes first.
        let folder = bench.places.home.join(".config/opencode");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("opencode.jsonc"), &text).unwrap();
    }
    (bench.write(tool, &text), text)
}

#[tokio::test]
async fn each_tool_is_set_up_as_the_golden_file_says_and_taken_back_byte_for_byte() {
    for (tool, name, ending) in FILES {
        let bench = Bench::new().await;
        let (path, old) = before(&bench, tool, name, ending);
        let copy = bench.set_up(tool).unwrap();
        let new = fs::read_to_string(&path).unwrap();
        check(&format!("{name}.after.{ending}"), &new);
        assert_eq!(fs::read_to_string(&copy).unwrap(), old);
        assert!(copy.to_str().unwrap().ends_with(".before-blance-20261223-140000"), "{copy:?}");
        assert!(find(tool, &bench.vars, &bench.places).set_up);
        assert!(matches!(bench.plan(tool).unwrap(), Plan::Nothing(same) if same == path), "{name}: a second run");

        assert_eq!(undo(tool, &bench.places).unwrap(), Undone::Exactly);
        assert_eq!(fs::read_to_string(&path).unwrap(), old, "{name}");
        assert!(matches!(undo(tool, &bench.places), Err(SetupError::NotSetUp(_))));
    }
}

#[tokio::test]
async fn without_a_file_one_is_made_and_taken_away_again() {
    for (tool, name, ending) in FILES {
        let bench = Bench::new().await;
        assert_eq!(bench.set_up(tool), None);
        let path = bench.settings(tool);
        check(&format!("{name}.new.{ending}"), &fs::read_to_string(&path).unwrap());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert_eq!(undo(tool, &bench.places).unwrap(), Undone::Deleted);
        assert!(!path.exists());
    }
}

#[tokio::test]
async fn when_somebody_changed_the_file_since_only_our_entries_go() {
    for (tool, name, ending) in FILES {
        let bench = Bench::new().await;
        let (path, old) = before(&bench, tool, name, ending);
        bench.set_up(tool);
        // A comment at the very beginning is legal in none of the lines that we made.
        let mark = if matches!(ending, "toml" | "yaml") { "# later\n" } else { "// later\n" };
        let later = format!("{mark}{}", fs::read_to_string(&path).unwrap());
        fs::write(&path, &later).unwrap();
        assert_eq!(undo(tool, &bench.places).unwrap(), Undone::OurEntries { left: vec![] });
        let wanted = format!("{mark}{old}");
        assert_eq!(fs::read_to_string(&path).unwrap(), wanted, "{name}");
    }
}

#[tokio::test]
async fn an_entry_that_the_customer_changed_stays_and_is_named() {
    let bench = Bench::new().await;
    let path = bench.write(Tool::ClaudeCode, "{\n  \"a\": 1\n}\n");
    bench.set_up(Tool::ClaudeCode);
    let text = fs::read_to_string(&path).unwrap().replace("https://api.example.com", "https://other.example");
    fs::write(&path, text).unwrap();
    let undone = undo(Tool::ClaudeCode, &bench.places).unwrap();
    assert_eq!(undone, Undone::OurEntries { left: vec!["env.ANTHROPIC_BASE_URL".into()] });
    let left = fs::read_to_string(&path).unwrap();
    assert_eq!(left, "{\n  \"a\": 1,\n  \"env\": {\n    \"ANTHROPIC_BASE_URL\": \"https://other.example\"\n  }\n}\n");
}

#[tokio::test]
async fn a_second_setup_with_other_models_still_goes_back_to_the_beginning() {
    for (tool, name, ending) in FILES {
        let mut bench = Bench::new().await;
        let (path, old) = before(&bench, tool, name, ending);
        bench.set_up(tool);
        bench.facts.picks.wished = Some(if tool == Tool::Codex { "gpt-6" } else { "claude-haiku-4-5" }.into());
        bench.facts.small_balance = true;
        bench.facts.api = "https://api2.example.com".into();
        bench.set_up(tool);
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("api2.example.com") && !text.contains("api.example.com"), "{name}");
        assert_eq!(undo(tool, &bench.places).unwrap(), Undone::Exactly, "{name}");
        assert_eq!(fs::read_to_string(&path).unwrap(), old, "{name}");
    }
}

#[tokio::test]
async fn without_the_copy_or_the_file_taking_back_still_works() {
    let bench = Bench::new().await;
    let (path, old) = before(&bench, Tool::Codex, "codex", "toml");
    let copy = bench.set_up(Tool::Codex).unwrap();
    fs::write(&copy, "changed").unwrap();
    assert_eq!(undo(Tool::Codex, &bench.places).unwrap(), Undone::OurEntries { left: vec![] });
    assert_eq!(fs::read_to_string(&path).unwrap(), old, "a changed copy is not put in place");
    let second = bench.set_up(Tool::Codex).unwrap();
    assert!(second != copy, "a copy is never written over: {second:?}");
    fs::remove_file(&path).unwrap();
    assert_eq!(undo(Tool::Codex, &bench.places).unwrap(), Undone::Deleted);
    assert!(!path.exists());
}

#[tokio::test]
async fn a_file_that_cannot_be_understood_is_never_written() {
    for (tool, text) in [
        (Tool::ClaudeCode, "{ \"a\": 1,, }"),
        (Tool::ClaudeCode, "{ \"env\": [] }"),
        (Tool::Codex, "model = = 1"),
        (Tool::Codex, "model_providers = 5"),
        (Tool::Continue, "models: [{name: a}]\n"),
        (Tool::Zed, "[]"),
    ] {
        let bench = Bench::new().await;
        let path = bench.write(tool, text);
        let error = bench.plan(tool).unwrap_err().to_string();
        assert!(error.contains("Nothing was changed"), "{error}");
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }
    let bench = Bench::new().await;
    let path = bench.write(Tool::Codex, "");
    fs::write(&path, [0xff, 0xfe, 0]).unwrap();
    assert!(matches!(bench.plan(Tool::Codex), Err(SetupError::NotReadable(_))));
}

#[tokio::test]
async fn a_change_between_looking_and_writing_is_noticed() {
    let bench = Bench::new().await;
    let path = bench.write(Tool::Codex, "a = 1\n");
    let Plan::Edit(edit) = bench.plan(Tool::Codex).unwrap() else { panic!() };
    fs::write(&path, "a = 2\n").unwrap();
    assert!(matches!(edit.apply(&bench.clock), Err(SetupError::ChangedMeanwhile(_))));
    assert_eq!(fs::read_to_string(&path).unwrap(), "a = 2\n");
    assert!(!find(Tool::Codex, &bench.vars, &bench.places).set_up);
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_stays_a_link_and_rights_stay_as_they_are() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let bench = Bench::new().await;
    let real = bench.places.home.join("dotfiles.json");
    fs::write(&real, "{}\n").unwrap();
    fs::set_permissions(&real, fs::Permissions::from_mode(0o640)).unwrap();
    let link = bench.settings(Tool::ClaudeCode);
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    symlink(&real, &link).unwrap();
    bench.set_up(Tool::ClaudeCode);
    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    assert!(fs::read_to_string(&real).unwrap().contains("apiKeyHelper"));
    assert_eq!(fs::metadata(&real).unwrap().permissions().mode() & 0o777, 0o640);
    assert_eq!(undo(Tool::ClaudeCode, &bench.places).unwrap(), Undone::Exactly);
    assert_eq!(fs::read_to_string(&link).unwrap(), "{}\n");
}

#[tokio::test]
async fn the_change_is_shown_without_the_key_and_other_keys_are_warned_about() {
    let mut bench = Bench::new().await;
    bench.write(Tool::Continue, "models:\n");
    let Plan::Edit(edit) = bench.plan(Tool::Continue).unwrap() else { panic!() };
    let shown: Vec<String> = edit.diff().into_iter().filter(|l| l.side == Side::Added).map(|l| l.text).collect();
    assert!(shown.contains(&"    apiKey: sk-blc-0123…".to_owned()), "{shown:?}");
    assert!(!shown.join("").contains(KEY) && !format!("{edit:?}").contains(KEY));

    bench.write(Tool::ClaudeCode, "{\"env\": {\"ANTHROPIC_AUTH_TOKEN\": \"x\"}}");
    bench.vars = Vars::from_pairs([("HOME", bench.places.home.to_str().unwrap()), ("ANTHROPIC_API_KEY", "sk-ant")]);
    let Plan::Edit(edit) = bench.plan(Tool::ClaudeCode).unwrap() else { panic!() };
    assert_eq!(edit.warnings.len(), 2);
    assert!(edit.warnings[0].contains("ANTHROPIC_API_KEY is set in your shell"));
    assert!(edit.warnings[1].contains("ANTHROPIC_AUTH_TOKEN stands in this file"));
}

#[tokio::test]
async fn a_tool_gets_only_models_that_work_there() {
    let mut bench = Bench::new().await;
    bench.facts.picks.models = vec![card("claude-haiku-4-5", &[Messages], "x")];
    assert!(matches!(bench.plan(Tool::Codex), Err(SetupError::NoModel("Codex"))));
    bench.facts.picks.wished = Some("no-such-model".into());
    for tool in [Tool::ClaudeCode, Tool::Zed, Tool::Cline, Tool::VsCode] {
        assert!(matches!(bench.plan(tool), Err(SetupError::NoModel(_))), "{tool:?}");
    }
}

#[tokio::test]
async fn other_tools_get_steps_without_the_key() {
    let bench = Bench::new().await;
    let mut all = String::new();
    for tool in Tool::ALL.into_iter().filter(|t| !t.has_file()) {
        let Plan::Steps(Steps { steps, lines, key, .. }) = bench.plan(tool).unwrap() else { panic!("{tool:?}") };
        assert_eq!(key.expose(), KEY);
        all.push_str(&format!("# {}\n\n", tool.name()));
        steps.iter().for_each(|step| all.push_str(&format!("- {step}\n")));
        lines.iter().for_each(|line| all.push_str(&format!("    {line}\n")));
        all.push('\n');
    }
    assert!(!all.contains(KEY));
    if !cfg!(windows) {
        check("steps.md", &all);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_tool_can_be_started_with_our_settings_and_no_file_of_the_customer_changes() {
    use std::os::unix::fs::PermissionsExt;
    let bench = Bench::new().await;
    let bin = bench.places.home.join("bin");
    fs::create_dir_all(&bin).unwrap();
    for name in ["claude", "codex", "aider", "zed"] {
        fs::write(bin.join(name), "").unwrap();
        fs::set_permissions(bin.join(name), fs::Permissions::from_mode(0o755)).unwrap();
    }
    let (own, old) = before(&bench, Tool::ClaudeCode, "claude-code", "json");
    let start = |tool| launch(tool, &bench.facts, &bench.vars, &bench.places);
    let claude = start(Tool::ClaudeCode).unwrap();
    assert_eq!((claude.program, claude.args[0].as_str()), (bin.join("claude"), "--settings"));
    let settings: serde_json::Value = serde_json::from_str(&fs::read_to_string(&claude.args[1]).unwrap()).unwrap();
    assert_eq!(settings["env"]["ANTHROPIC_BASE_URL"], "https://api.example.com");
    assert_eq!(settings["apiKeyHelper"], "blance token claude-code");
    assert_eq!(fs::read_to_string(own).unwrap(), old);
    let codex = start(Tool::Codex).unwrap();
    assert_eq!(codex.args, ["--profile", "blance"]);
    let profile = bench.places.home.join(".codex/blance.config.toml");
    check("codex.new.toml", &fs::read_to_string(profile).unwrap());
    assert!(!bench.settings(Tool::Codex).exists());
    let aider = start(Tool::Aider).unwrap();
    assert_eq!((aider.args[1].as_str(), aider.variables[1].1.expose().as_str()), ("openai/claude-opus-5-6", KEY));
    for tool in [Tool::Zed, Tool::OpenCode, Tool::Cline] {
        assert!(matches!(start(tool), Err(SetupError::CannotStart(..))));
    }
    drop(bench.dir);
}
