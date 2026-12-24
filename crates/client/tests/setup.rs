//! Setting up coding tools, against golden files with comments. `BLANCE_GOLDEN=write` writes the wanted files again; read
//! the difference before keeping it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test ends where something is wrong")]

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use blance_client::places::Vars;
use blance_client::setup::{
    Facts, Missing, Picks, Plan, SetupError, Side, Steps, Tool, Undone, key_to_come, launch, missing,
};
use blance_shapes::Endpoint::{Messages, Responses};
use common::bench::Bench;
use common::facts::{KEY, card};
use common::{Stand, http, secret};

#[tokio::test]
async fn the_facts_come_from_the_site() {
    let (stand, (http, ..)) = (Stand::new().await, http());
    let site = stand.site(&http).await;
    let facts = Facts::new(&site, "/opt/blance/blance".into(), Picks::default(), secret(KEY));
    assert_eq!((facts.api, facts.service), (site.api.to_string(), site.name));
    assert!(facts.program_on_path && !facts.small_balance);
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

#[test]
fn each_tool_is_set_up_as_the_golden_file_says_and_taken_back_byte_for_byte() {
    for (tool, name, ending) in FILES {
        let bench = Bench::new();
        let (path, old) = before(&bench, tool, name, ending);
        let copy = bench.set_up(tool).unwrap();
        let new = fs::read_to_string(&path).unwrap();
        check(&format!("{name}.after.{ending}"), &new);
        assert_eq!(fs::read_to_string(&copy).unwrap(), old);
        assert!(copy.to_str().unwrap().ends_with(".before-blance-20261223-140000"), "{copy:?}");
        assert!(bench.find(tool, true).set_up);
        assert!(matches!(bench.plan(tool).unwrap(), Plan::Nothing(same) if same == path), "{name}: a second run");

        assert_eq!(bench.undo(tool), Undone::Exactly);
        assert_eq!(fs::read_to_string(&path).unwrap(), old, "{name}");
        assert!(matches!(bench.undo_all(tool), Err(SetupError::NotSetUp(_))));
    }
}

#[test]
fn without_a_file_one_is_made_and_taken_away_again() {
    for (tool, name, ending) in FILES {
        let bench = Bench::new();
        assert_eq!(bench.set_up(tool), None);
        let path = bench.settings(tool);
        check(&format!("{name}.new.{ending}"), &fs::read_to_string(&path).unwrap());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert_eq!(bench.undo(tool), Undone::Deleted);
        assert!(!path.exists());
    }
}

#[test]
fn when_somebody_changed_the_file_since_only_our_entries_go() {
    for (tool, name, ending) in FILES {
        let bench = Bench::new();
        let (path, old) = before(&bench, tool, name, ending);
        bench.set_up(tool);
        // A comment at the very beginning is legal in none of the lines that we made.
        let mark = if matches!(ending, "toml" | "yaml") { "# later\n" } else { "// later\n" };
        let later = format!("{mark}{}", fs::read_to_string(&path).unwrap());
        fs::write(&path, &later).unwrap();
        assert_eq!(bench.undo(tool), Undone::OurEntries { left: vec![] });
        let wanted = format!("{mark}{old}");
        assert_eq!(fs::read_to_string(&path).unwrap(), wanted, "{name}");
    }
}

#[test]
fn an_entry_that_the_customer_changed_stays_and_is_named() {
    let bench = Bench::new();
    let path = bench.write(Tool::ClaudeCode, "{\n  \"a\": 1\n}\n");
    bench.set_up(Tool::ClaudeCode);
    let text = fs::read_to_string(&path).unwrap().replace("https://api.example.com", "https://other.example");
    fs::write(&path, text).unwrap();
    let undone = bench.undo(Tool::ClaudeCode);
    assert_eq!(undone, Undone::OurEntries { left: vec!["env.ANTHROPIC_BASE_URL".into()] });
    let left = fs::read_to_string(&path).unwrap();
    assert_eq!(left, "{\n  \"a\": 1,\n  \"env\": {\n    \"ANTHROPIC_BASE_URL\": \"https://other.example\"\n  }\n}\n");
}

#[test]
fn a_second_setup_with_other_models_still_goes_back_to_the_beginning() {
    for (tool, name, ending) in FILES {
        let mut bench = Bench::new();
        let (path, old) = before(&bench, tool, name, ending);
        bench.set_up(tool);
        bench.facts.picks.wished = Some(if tool == Tool::Codex { "gpt-6" } else { "claude-haiku-4-5" }.into());
        bench.facts.small_balance = true;
        bench.facts.api = "https://api2.example.com".into();
        bench.set_up(tool);
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("api2.example.com") && !text.contains("api.example.com"), "{name}");
        assert_eq!(bench.undo(tool), Undone::Exactly, "{name}");
        assert_eq!(fs::read_to_string(&path).unwrap(), old, "{name}");
    }
}

#[test]
fn without_the_copy_or_the_file_taking_back_still_works() {
    let bench = Bench::new();
    let (path, old) = before(&bench, Tool::Codex, "codex", "toml");
    let copy = bench.set_up(Tool::Codex).unwrap();
    fs::write(&copy, "changed").unwrap();
    assert_eq!(bench.undo(Tool::Codex), Undone::OurEntries { left: vec![] });
    assert_eq!(fs::read_to_string(&path).unwrap(), old, "a changed copy is not put in place");
    let second = bench.set_up(Tool::Codex).unwrap();
    assert!(second != copy, "a copy is never written over: {second:?}");
    fs::remove_file(&path).unwrap();
    assert_eq!(bench.undo(Tool::Codex), Undone::Deleted);
    assert!(!path.exists());
}

#[test]
fn a_file_that_cannot_be_understood_is_never_written() {
    for (tool, text) in [
        (Tool::ClaudeCode, "{ \"a\": 1,, }"),
        (Tool::ClaudeCode, "{ \"env\": [] }"),
        (Tool::Codex, "model = = 1"),
        (Tool::Codex, "model_providers = 5"),
        (Tool::Continue, "models: [{name: a}]\n"),
        (Tool::Zed, "[]"),
    ] {
        let bench = Bench::new();
        let path = bench.write(tool, text);
        let error = bench.plan(tool).unwrap_err().to_string();
        assert!(error.contains("Nothing was changed"), "{error}");
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }
    let bench = Bench::new();
    let path = bench.write(Tool::Codex, "");
    fs::write(&path, [0xff, 0xfe, 0]).unwrap();
    assert!(matches!(bench.plan(Tool::Codex), Err(SetupError::NotReadable(_))));
}

#[test]
fn a_change_between_looking_and_writing_is_noticed() {
    let bench = Bench::new();
    let path = bench.write(Tool::Codex, "a = 1\n");
    let Plan::Edit(edit) = bench.plan(Tool::Codex).unwrap() else { panic!() };
    fs::write(&path, "a = 2\n").unwrap();
    assert!(matches!(edit.apply(&bench.clock), Err(SetupError::ChangedMeanwhile(_))));
    assert_eq!(fs::read_to_string(&path).unwrap(), "a = 2\n");
    assert!(!bench.find(Tool::Codex, true).set_up);
}

#[cfg(unix)]
#[test]
fn a_link_stays_a_link_and_rights_stay_as_they_are() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let bench = Bench::new();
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
    assert_eq!(bench.undo(Tool::ClaudeCode), Undone::Exactly);
    assert_eq!(fs::read_to_string(&link).unwrap(), "{}\n");
}

#[test]
fn the_change_is_shown_without_the_key_and_other_keys_are_warned_about() {
    let mut bench = Bench::new();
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

#[test]
fn settings_from_another_computer_are_recognised_set_up_once_and_taken_back() {
    for (tool, name, ending) in FILES {
        let bench = Bench::new();
        let (path, old) = before(&bench, tool, name, ending);
        bench.set_up(tool);
        bench.forget_the_notes();
        let ours = fs::read_to_string(&path).unwrap();
        assert!(bench.find(tool, true).set_up, "{name}");
        assert!(matches!(bench.plan(tool).unwrap(), Plan::Nothing(_)), "{name}: it says all that is needed");
        let Undone::Recognised { copy } = bench.undo(tool) else { panic!("{name}") };
        let kept = fs::read_to_string(copy).unwrap();
        assert_eq!(kept, ours.replace(KEY, "YOUR_API_KEY"), "{name}: no key of ours stays behind");
        let left = fs::read_to_string(&path).unwrap();
        assert!(!left.contains("api.example.com") && !left.contains("blance"), "{name}: {left}");
        assert!(!bench.find(tool, true).set_up);
        assert!(matches!(bench.undo_all(tool), Err(SetupError::NotSetUp(_))));
        if !matches!(tool, Tool::Codex | Tool::ClaudeCode) {
            assert_eq!(left, old, "{name}: nothing else was touched");
        }
    }
}

#[test]
fn new_settings_over_those_of_another_computer_can_be_taken_back() {
    for (tool, name, ending) in FILES {
        let mut bench = Bench::new();
        let (path, _) = before(&bench, tool, name, ending);
        bench.set_up(tool);
        bench.forget_the_notes();
        bench.facts.picks.wished = Some(if tool == Tool::Codex { "gpt-6" } else { "claude-haiku-4-5" }.into());
        bench.facts.program = "/usr/bin/blance".into();
        bench.facts.small_balance = true;
        match bench.plan(tool).unwrap() {
            Plan::Edit(edit) => _ = edit.apply(&bench.clock).unwrap(),
            // Its settings name neither a model nor our program.
            other => assert!(matches!(other, Plan::Nothing(_)) && tool == Tool::OpenCode, "{name}: {other:?}"),
        }
        bench.undo(tool);
        let left = fs::read_to_string(&path).unwrap();
        assert!(!left.contains("api.example.com") && !left.contains("blance"), "{name}: {left}");
    }
}

#[test]
fn a_tool_that_wrote_its_file_anew_is_not_set_up_any_more() {
    for (tool, _, ending) in FILES {
        let bench = Bench::new();
        bench.set_up(tool);
        assert!(bench.find(tool, false).set_up, "{ending}: our note helps without an address");
        fs::write(bench.settings(tool), if ending.starts_with("json") { "{}\n" } else { "" }).unwrap();
        assert!(!bench.find(tool, true).set_up);
        assert!(!bench.find(tool, false).set_up);
    }
}

#[test]
fn the_address_of_somebody_else_is_not_ours() {
    let bench = Bench::new();
    for (tool, text) in [
        (
            Tool::ClaudeCode,
            "{\"apiKeyHelper\": \"other token\", \"env\": {\"ANTHROPIC_BASE_URL\": \"https://x.example\"}}",
        ),
        (Tool::Zed, "{\"language_models\": {\"anthropic_compatible\": {\"X\": {\"api_url\": \"https://x.example\"}}}}"),
        (Tool::Codex, "model_provider = \"x\"\n[model_providers.x]\nname = \"X\"\n"),
        (
            Tool::Continue,
            "models:\n  - name: a\n    provider: openai\n    model: b\n    apiBase: https://x.example/v1\n    apiKey: c\n",
        ),
    ] {
        let path = bench.write(tool, text);
        assert!(!bench.find(tool, true).set_up, "{tool:?}");
        assert!(matches!(bench.undo_all(tool), Err(SetupError::NotSetUp(_))));
        assert_eq!(fs::read_to_string(path).unwrap(), text);
    }
}

#[test]
fn a_key_that_is_made_after_the_yes_takes_the_place_that_was_shown() {
    let mut bench = Bench::new();
    bench.facts.key = key_to_come();
    let Plan::Edit(mut edit) = bench.plan(Tool::Continue).unwrap() else { panic!() };
    assert!(edit.diff().iter().any(|line| line.text == "    apiKey: (the new key)"), "{:?}", edit.diff());
    assert!(edit.holds_key && edit.warnings[0].contains("reads the key only from this file"));
    edit.use_key(secret(KEY));
    edit.apply(&bench.clock).unwrap();
    check("continue.new.yaml", &fs::read_to_string(bench.settings(Tool::Continue)).unwrap());
    assert_eq!(bench.undo(Tool::Continue), Undone::Deleted, "the note knows the real text");
}

#[test]
fn a_tool_that_takes_the_key_elsewhere_says_so() {
    let Missing { says, line } = missing(Tool::Zed, "Example").unwrap();
    assert!(says.contains("open Example") && line == "blance token zed", "{says}");
    assert!(missing(Tool::OpenCode, "Example").unwrap().line.contains("blance token opencode"));
    for tool in [Tool::ClaudeCode, Tool::Codex, Tool::Continue] {
        assert_eq!(missing(tool, "Example"), None);
    }
}

#[test]
fn codex_gets_a_model_of_openai_unless_another_one_is_named() {
    let mut bench = Bench::new();
    bench.facts.picks.models.insert(0, card("gemini-3", &[Responses], "Google"));
    let model = |bench: &Bench| match bench.plan(Tool::Codex) {
        Ok(Plan::Edit(edit)) => edit.model,
        other => panic!("{other:?}"),
    };
    assert_eq!(model(&bench).as_deref(), Some("gpt-6"));
    bench.facts.picks.wished = Some("gemini-3".into());
    assert_eq!(model(&bench).as_deref(), Some("gemini-3"));
    bench.facts.picks = Picks { models: vec![card("gemini-3", &[Responses], "Google")], wished: None };
    assert!(matches!(bench.plan(Tool::Codex), Err(SetupError::NoModel("Codex"))));
}

/// The price list is sorted by name, so an older model often stands before the newer one of its family.
#[test]
fn claude_code_gets_the_newest_model_of_each_family() {
    let mut bench = Bench::new();
    for (ids, newest) in [
        (["claude-opus-5-5", "claude-opus-5-6"], "claude-opus-5-6"),
        (["claude-opus-5-6", "claude-opus-5-5"], "claude-opus-5-6"),
        (["claude-opus-4-20250514", "claude-opus-4-1-20250805"], "claude-opus-4-1-20250805"),
        (["claude-3-opus-20240229", "claude-opus-4-20250514"], "claude-opus-4-20250514"),
    ] {
        bench.facts.picks.models = ids.map(|id| card(id, &[Messages], "x")).to_vec();
        let text: String = bench.edit(Tool::ClaudeCode).diff().into_iter().map(|line| line.text).collect();
        assert!(text.contains(&format!("\"ANTHROPIC_DEFAULT_OPUS_MODEL\": \"{newest}\"")), "{ids:?}: {text}");
    }
}

/// The first in the list was the smallest one of an old generation, about which Codex even warns.
#[test]
fn codex_gets_the_newest_model_for_daily_work() {
    let mut bench = Bench::new();
    for (ids, newest) in [
        (["gpt-5.4-mini", "gpt-5.6-sol", "gpt-6.2-sol", "gpt-6.3-astra"], "gpt-6.2-sol"),
        (["gpt-5.4-mini", "gpt-6-luna", "gpt-6.1-terra", "claude-opus-9"], "gpt-6.1-terra"),
    ] {
        bench.facts.picks.models = ids.map(|id| card(id, &[Responses], "x")).to_vec();
        let text: String = bench.edit(Tool::Codex).diff().into_iter().map(|line| line.text + "\n").collect();
        assert!(text.contains(&format!("model = \"{newest}\"\n")), "{ids:?}: {text}");
    }
}

#[test]
fn a_tool_gets_only_models_that_work_there() {
    let mut bench = Bench::new();
    bench.facts.picks.models = vec![card("claude-haiku-4-5", &[Messages], "x")];
    assert!(matches!(bench.plan(Tool::Codex), Err(SetupError::NoModel("Codex"))));
    bench.facts.picks.wished = Some("no-such-model".into());
    for tool in [Tool::ClaudeCode, Tool::Zed, Tool::Cline, Tool::VsCode] {
        assert!(matches!(bench.plan(tool), Err(SetupError::NoModel(_))), "{tool:?}");
    }
}

#[test]
fn other_tools_get_steps_without_the_key() {
    let bench = Bench::new();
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
#[test]
fn a_tool_can_be_started_with_our_settings_and_no_file_of_the_customer_changes() {
    use std::os::unix::fs::PermissionsExt;
    let bench = Bench::new();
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
    // Without this file Aider sends a temperature, and the request is refused.
    let list = "- {\"name\":\"openai/claude-opus-5-6\",\"use_temperature\":false}\n";
    assert_eq!(
        (aider.args[2].as_str(), fs::read_to_string(&aider.args[3]).unwrap()),
        ("--model-settings-file", list.to_owned())
    );
    for tool in [Tool::Zed, Tool::OpenCode, Tool::Cline] {
        assert!(matches!(start(tool), Err(SetupError::CannotStart(..))));
    }
    fs::remove_file(bin.join("aider")).unwrap();
    assert!(matches!(start(Tool::Aider), Err(SetupError::NotInstalled("Aider"))));
    drop(bench.dir);
}
