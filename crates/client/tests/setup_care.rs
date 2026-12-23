//! Setting up coding tools with care for what is not ours: keys on the disk and on the screen, shells, links, set-ups that
//! were cut off, and settings written by many hands.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test ends where something is wrong")]
#![cfg(unix)]

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use blance_client::places::Vars;
use blance_client::setup::{Plan, Tool, Undone, undo};
use blance_shapes::Endpoint::{Chat, Messages};
use common::bench::Bench;
use common::facts::{KEY, card};
use common::secret;

const SECOND_KEY: &str = "sk-blc-ZZZZ456789ABCDEFGHIJKLMNOPQRSTUV000000";

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

/// Every file below a folder that holds this text, with its mode.
fn holding(folder: &Path, text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(holding(&path, text));
        } else if String::from_utf8_lossy(&fs::read(&path).unwrap_or_default()).contains(text) {
            found.push(format!("{} {:o}", path.file_name().unwrap().to_string_lossy(), mode(&path)));
        }
    }
    found.sort();
    found
}

#[test]
fn a_key_is_not_written_into_a_file_that_everybody_can_read() {
    let bench = Bench::new();
    let path = bench.write(Tool::Continue, "name: x\nmodels:\n  - name: a\n");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    let edit = bench.edit(Tool::Continue);
    let warnings = edit.warnings.clone();
    edit.apply(&bench.clock).unwrap();
    assert_eq!(mode(&path), 0o600, "the key stands in it");
    let wanted = "Other users of this computer can read ~/.continue/config.yaml now. The key will stand in it, so it will be closed to them.";
    assert_eq!(warnings, [wanted]);
    assert_eq!((bench.undo(Tool::Continue), mode(&path)), (Undone::Exactly, 0o644), "the rights are given back");
}

#[test]
fn after_taking_back_no_key_of_ours_is_left() {
    let mut bench = Bench::new();
    let path = bench.write(Tool::Continue, "name: x\nmodels:\n  - name: a\n");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    bench.set_up(Tool::Continue);
    bench.facts.key = secret(SECOND_KEY);
    bench.set_up(Tool::Continue);
    undo(Tool::Continue, &bench.places).unwrap();
    let left = holding(bench.dir.path(), "sk-blc-");
    assert!(left.is_empty(), "keys are still in {left:?}");
}

#[test]
fn a_file_of_windows_keeps_its_line_ends() {
    let bench = Bench::new();
    let text = "# mine\r\napproval_policy = \"never\" # why\r\n\r\n[mcp_servers.x]\r\ncommand = \"a\"\r\n";
    let path = bench.write(Tool::Codex, text);
    bench.set_up(Tool::Codex);
    let new = fs::read_to_string(&path).unwrap();
    let kept = new.matches("\r\n").count();
    let bare = new.matches('\n').count() - kept;
    assert_eq!((kept >= 5, bare), (true, 0), "{kept} CRLF, {bare} LF: {new:?}");
}

/// The lines are made to be copied into a shell. The names of models come from the server.
#[test]
fn a_name_from_the_server_runs_nothing_in_the_shell() {
    let mut ran = Vec::new();
    for tool in [Tool::Aider, Tool::Llm] {
        let mut bench = Bench::new();
        let mark = bench.dir.path().join("ran");
        bench.facts.picks.models = vec![card(&format!("gpt-6;touch {};#", mark.display()), &[Messages, Chat], "x")];
        let Plan::Steps(steps) = bench.plan(tool).unwrap() else { panic!() };
        let script = steps.lines.join("\n");
        let _ = std::process::Command::new("sh").env("PATH", "/usr/bin:/bin").arg("-c").arg(&script).output();
        if mark.exists() {
            ran.push(steps.lines.last().unwrap().clone());
        }
    }
    assert!(ran.is_empty(), "a command in a model's name was run by: {ran:#?}");
}

/// Claude Code gives `apiKeyHelper` to a shell.
#[test]
fn the_path_of_our_program_runs_nothing_in_the_shell() {
    let mut bench = Bench::new();
    let mark = bench.dir.path().join("ran");
    bench.facts.program_on_path = false;
    bench.facts.program = format!("/opt/$(touch {})/blance", mark.display()).into();
    let path = bench.write(Tool::ClaudeCode, "{}");
    bench.set_up(Tool::ClaudeCode);
    let all: serde_json::Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    let helper = all["apiKeyHelper"].as_str().unwrap();
    let _ = std::process::Command::new("sh").arg("-c").arg(helper).output();
    assert!(!mark.exists(), "{helper}");
}

#[test]
fn yaml_in_another_form_is_left_alone_and_not_made_wrong() {
    let mut wrong = Vec::new();
    for text in [
        "\"models\":\n  - name: mine\n    provider: ollama\n",
        "'models':\n  - name: mine\n",
        "{\"name\": \"x\", \"version\": \"1.0.0\", \"models\": [{\"name\": \"mine\"}]}\n",
        "name: x\n...\n",
    ] {
        let bench = Bench::new();
        let path = bench.write(Tool::Continue, text);
        if let Ok(Plan::Edit(edit)) = bench.plan(Tool::Continue) {
            edit.apply(&bench.clock).unwrap();
            wrong.push(fs::read_to_string(&path).unwrap().replace(KEY, "KEY"));
        }
    }
    assert!(wrong.is_empty(), "written although not understood: {wrong:#?}");
}

#[test]
fn a_second_folder_of_a_tool_does_not_make_us_forget_the_first() {
    let mut bench = Bench::new();
    let first = bench.write(Tool::ClaudeCode, "{\n  \"theme\": \"dark\"\n}\n");
    bench.set_up(Tool::ClaudeCode);
    let home = bench.places.home.clone();
    let work = home.join("work");
    bench.vars = Vars::from_pairs([("HOME", home.to_str().unwrap()), ("CLAUDE_CONFIG_DIR", work.to_str().unwrap())]);
    bench.set_up(Tool::ClaudeCode);
    let mut said = Vec::new();
    while let Ok(how) = undo(Tool::ClaudeCode, &bench.places) {
        said.push(how);
    }
    let left = fs::read_to_string(&first).unwrap();
    assert!(!left.contains("ANTHROPIC_BASE_URL"), "undo said {said:?}, but the first file still has:\n{left}");
}

/// `apply` writes the note, then the file. The computer goes off between the two of a second set-up.
#[test]
fn a_second_setup_that_was_cut_off_can_still_be_taken_back() {
    let mut left = Vec::new();
    for (tool, text) in
        [(Tool::ClaudeCode, "{\n  \"theme\": \"dark\"\n}\n"), (Tool::Continue, "name: x\nmodels:\n  - name: a\n")]
    {
        let mut bench = Bench::new();
        let path = bench.settings(tool);
        fs::write(&path, text).unwrap();
        bench.set_up(tool);
        let first = fs::read(&path).unwrap();
        bench.facts.api = "https://api2.example.com".into();
        bench.set_up(tool);
        fs::write(&path, &first).unwrap();
        let said = undo(tool, &bench.places);
        let now = fs::read_to_string(&path).unwrap();
        if now.contains("api.example.com") || now.contains(KEY) {
            let again = undo(tool, &bench.places).map_err(|e| e.to_string());
            left.push(format!("{said:?}, then {again:?}:\n{}", now.replace(KEY, "THE-KEY")));
        }
    }
    assert!(left.is_empty(), "{}", left.join("\n"));
}

#[test]
fn an_entry_of_the_customer_on_our_line_is_not_taken_away() {
    let bench = Bench::new();
    let path = bench.settings(Tool::ClaudeCode);
    fs::write(&path, "{\n  \"theme\": \"dark\"\n}\n").unwrap();
    bench.set_up(Tool::ClaudeCode);
    let ours = "\"apiKeyHelper\": \"blance token claude-code\",";
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains(ours));
    fs::write(&path, text.replace(ours, &format!("{ours} /* mine */ \"hooks\": {{}}, /* keep */"))).unwrap();
    let said = undo(Tool::ClaudeCode, &bench.places).unwrap();
    let back = fs::read_to_string(&path).unwrap();
    assert!(back.contains("\"hooks\""), "{said:?}, and \"hooks\" is gone:\n{back}");
}

#[test]
fn our_entries_stand_inside_env_and_not_beside_it() {
    let bench = Bench::new();
    let path = bench.settings(Tool::ClaudeCode);
    let old = "{\n  \"env\": {\n    \"EDITOR\": \"vim\" /* a */ }, /* b */\n}\n";
    fs::write(&path, old).unwrap();
    bench.set_up(Tool::ClaudeCode);
    let new = fs::read_to_string(&path).unwrap();
    let env = new.split_once("\"env\"").unwrap().1.split_once('}').unwrap().0;
    assert!(env.contains("ANTHROPIC_BASE_URL"), "{new}");
}

#[test]
fn a_link_whose_file_is_not_there_yet_stays_a_link() {
    let bench = Bench::new();
    let path = bench.settings(Tool::ClaudeCode);
    let real = bench.dir.path().join("dotfiles-settings.json");
    std::os::unix::fs::symlink(&real, &path).unwrap();
    bench.set_up(Tool::ClaudeCode);
    assert!(fs::symlink_metadata(&path).unwrap().is_symlink() && real.exists(), "the link was replaced by a file");
}

#[test]
fn a_change_of_keys_shows_neither_key() {
    let mut bench = Bench::new();
    let path = bench.settings(Tool::Continue);
    fs::write(&path, "name: x\nmodels:\n  - name: a\n").unwrap();
    bench.set_up(Tool::Continue);
    bench.facts.key = secret("sk-blc-ZZZZ456789ABCDEFGHIJKLMNOPQRSTUV000000");
    let shown: Vec<String> = bench.edit(Tool::Continue).diff().into_iter().map(|l| l.text).collect();
    assert!(!shown.iter().any(|l| l.contains(KEY)), "{shown:#?}");
}

#[test]
fn a_first_setup_that_was_cut_off_changes_nothing_when_taken_back() {
    for (tool, text) in [(Tool::ClaudeCode, "{\n  \"model\": \"x\"\n}\n"), (Tool::Codex, "model = \"x\"\n")] {
        let mut bench = Bench::new();
        let path = bench.write(tool, text);
        bench.facts.picks.wished = Some("gpt-6".into());
        bench.set_up(tool);
        fs::write(&path, text).unwrap();
        assert_eq!(bench.undo(tool), Undone::Exactly);
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
        // The customer has gone on since: what was there before us is not taken for a change of ours.
        bench.set_up(tool);
        let later = format!("{text}\n");
        fs::write(&path, &later).unwrap();
        assert_eq!(bench.undo(tool), Undone::OurEntries { left: vec![] });
        assert_eq!(fs::read_to_string(&path).unwrap(), later);
    }
}

#[test]
fn a_file_stays_closed_while_a_key_of_ours_is_still_in_it() {
    let bench = Bench::new();
    let path = bench.write(Tool::Continue, "name: x\n");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    bench.set_up(Tool::Continue);
    let changed = fs::read_to_string(&path).unwrap().replace("provider: openai", "provider: other");
    fs::write(&path, &changed).unwrap();
    assert_eq!(bench.undo(Tool::Continue), Undone::OurEntries { left: vec!["models".into()] });
    assert_eq!((fs::read_to_string(&path).unwrap(), mode(&path)), (changed, 0o600));
}

#[test]
fn a_value_of_codex_that_the_customer_changed_stays() {
    let bench = Bench::new();
    let path = bench.write(Tool::Codex, "");
    bench.set_up(Tool::Codex);
    let changed = fs::read_to_string(&path).unwrap().replace("model = \"gpt-6\"", "model = \"mine\"");
    fs::write(&path, changed).unwrap();
    assert_eq!(bench.undo(Tool::Codex), Undone::OurEntries { left: vec!["model".into()] });
    assert_eq!(fs::read_to_string(&path).unwrap().trim(), "model = \"mine\"");
}

// JSON with comments, written by many hands.

struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % sides as u64).unwrap()
    }
}

/// White space, sometimes with a comment that has a number of its own.
fn gap(dice: &mut Dice, count: &mut usize) -> String {
    *count += 1;
    match dice.roll(12) {
        0 => format!(" /* c{count}. \"model\": 1, }} */ "),
        1 => format!(" // c{count}. {{\n    "),
        2 => format!("\n    /* c{count}.\n       two lines */\n    "),
        3 => format!(" /* c{count}. */"),
        4 | 5 => "\n    ".to_owned(),
        6 => " ".to_owned(),
        _ => String::new(),
    }
}

fn object(dice: &mut Dice, count: &mut usize, names: &[&str], deep: bool) -> String {
    let mut out = "{".to_owned();
    let mut left: Vec<&str> = names.to_vec();
    let many = dice.roll(names.len() + 1);
    for at in 0..many {
        let name = left.remove(dice.roll(left.len()));
        out.push_str(if dice.roll(3) > 0 { "\n  " } else { "" });
        out.push_str(&gap(dice, count));
        let value = if name == "env" && deep {
            object(dice, count, &["ANTHROPIC_BASE_URL", "EDITOR", "Z"], false)
        } else {
            ["\"old\"", "\"x // y\"", "\"\\u0022}\""][dice.roll(3)].to_owned()
        };
        out.push_str(&format!("\"{name}\"{}:{}{value}{}", gap(dice, count), gap(dice, count), gap(dice, count)));
        if at + 1 < many || dice.roll(3) == 0 {
            out.push(',');
            out.push_str(&gap(dice, count));
        }
    }
    out.push_str(if dice.roll(3) > 0 { "\n" } else { "" });
    out.push('}');
    out
}

/// The value without comments and last commas, read independently of the library.
fn read(text: &str) -> Result<serde_json::Value, String> {
    let bytes = text.as_bytes();
    let (mut out, mut at) = (Vec::new(), 0);
    while at < bytes.len() {
        if bytes[at] == b'"' {
            let begin = at;
            at += 1;
            while bytes[at] != b'"' {
                at += if bytes[at] == b'\\' { 2 } else { 1 };
            }
            at += 1;
            out.extend_from_slice(&bytes[begin..at]);
        } else if bytes[at..].starts_with(b"//") {
            while at < bytes.len() && bytes[at] != b'\n' {
                at += 1;
            }
        } else if bytes[at..].starts_with(b"/*") {
            at += 2 + text[at + 2..].find("*/").ok_or("no end")? + 2;
        } else {
            if matches!(bytes[at], b'}' | b']') {
                while out.last().is_some_and(u8::is_ascii_whitespace) {
                    out.pop();
                }
                if out.last() == Some(&b',') {
                    out.pop();
                }
            }
            out.push(bytes[at]);
            at += 1;
        }
    }
    serde_json::from_slice(&out).map_err(|e| e.to_string())
}

/// Numbers of the comments in a text.
fn comments(text: &str) -> Vec<usize> {
    let marks = text.match_indices(" c").filter_map(|(at, _)| text[at + 2..].split_once('.')?.0.parse().ok());
    marks.collect()
}

#[test]
fn settings_with_comments_anywhere_survive_a_setup_and_taking_back_after_a_change() {
    let (mut refused, mut done) = (0, 0);
    let mut faults: BTreeMap<&str, (usize, String)> = BTreeMap::new();
    let mut fault = |what: &'static str, text: String| {
        let entry = faults.entry(what).or_insert((0, text.clone()));
        entry.0 += 1;
        if text.len() < entry.1.len() {
            entry.1 = text;
        }
    };
    for seed in 1..=300_u64 {
        let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut count = 0;
        let old = object(&mut dice, &mut count, &["env", "model", "apiKeyHelper", "theme", "hooks"], true) + "\n";
        let Ok(before) = read(&old) else { panic!("the test made nonsense: {old}") };
        let mut bench = Bench::new();
        bench.facts.picks.wished = Some("claude-opus-5-6".into());
        let path = bench.write(Tool::ClaudeCode, &old);
        let edit = match bench.plan(Tool::ClaudeCode) {
            Ok(Plan::Edit(edit)) => edit,
            Ok(other) => panic!("{other:?}"),
            Err(_) => {
                refused += 1;
                if refused == 1 {
                    fault("0 refused although it is good JSON with comments", old.clone());
                }
                continue;
            }
        };
        edit.apply(&bench.clock).unwrap();
        done += 1;
        let new = fs::read_to_string(&path).unwrap();
        let both = || format!("BEFORE\n{old}AFTER\n{new}");
        let Ok(after) = read(&new) else {
            fault("1 not JSON after the setup", both());
            continue;
        };
        if after["env"]["ANTHROPIC_BASE_URL"] != "https://api.example.com" || after["model"] != "claude-opus-5-6" {
            fault("2 our entry is at another place", both());
        }
        for (name, value) in before.as_object().unwrap() {
            if ["theme", "hooks"].contains(&name.as_str()) && after[name] != *value {
                fault("3 an entry of the customer is gone after the setup", both());
            }
        }
        for name in ["EDITOR", "Z"] {
            if before["env"][name] != after["env"][name] {
                fault("3 an entry of the customer is gone after the setup", both());
            }
        }
        if comments(&old).iter().any(|c| !comments(&new).contains(c)) {
            fault("4 a comment of the customer is gone after the setup", both());
        }
        // The customer adds one entry at the top, as people do.
        let changed = new.replacen('{', "{ \"added\": true, ", 1);
        fs::write(&path, &changed).unwrap();
        let how = undo(Tool::ClaudeCode, &bench.places);
        let back = fs::read_to_string(&path).unwrap();
        let all = || format!("BEFORE\n{old}CHANGED\n{changed}BACK ({how:?})\n{back}");
        let mut wanted = before.clone();
        wanted["added"] = true.into();
        match read(&back) {
            Err(_) => fault("5 not JSON after taking back", all()),
            Ok(found) if found != wanted => fault("6 other values after taking back", all()),
            Ok(_) => {}
        }
        if comments(&old).iter().any(|c| !comments(&back).contains(c)) {
            fault("7 a comment of the customer is gone after taking back", all());
        }
    }
    let shown: Vec<String> = faults.iter().map(|(what, (n, text))| format!("== {what}: {n} times\n{text}")).collect();
    assert!(shown.is_empty(), "{done} written, {refused} refused\n{}", shown.join("\n"));
}
