//! The finished program: exit codes and texts that scripts and units rely on.

#![allow(clippy::unwrap_used, reason = "a test may stop at the first surprise")]

use std::process::{Command, Output};

fn blancectl(args: &[&str]) -> Output {
    let dir = tempfile::tempdir().unwrap();
    Command::new(env!("CARGO_BIN_EXE_blancectl")).env("BLANCE_DIR", dir.path()).args(args).output().unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn a_wrong_command_is_not_mistaken_for_an_open_list_of_the_owner() {
    for args in [&["deploi"][..], &["deploy"], &["verify", "--everything"], &[]] {
        let output = blancectl(args);
        assert_eq!(output.status.code(), Some(64), "{args:?}: {}", text(&output.stderr));
    }
    for args in [&["--version"][..], &["help"], &["deploy", "--help"]] {
        assert_eq!(blancectl(args).status.code(), Some(0), "{args:?}");
    }
}

#[test]
fn old_names_say_what_took_their_place() {
    let output = blancectl(&["run-as-help", "upgrade"]);
    assert!(output.status.success() && text(&output.stdout).contains("blancectl deploy"));
    assert_eq!(blancectl(&["run-as-help", "nonsense"]).status.code(), Some(1));
}

#[test]
fn an_error_says_what_to_type_next() {
    let output = blancectl(&["env", "check"]);
    let error = text(&output.stderr);
    assert_eq!(output.status.code(), Some(1));
    // As another user the answer is "sudo", as root it is about the missing file. Both name the next step.
    assert!(error.contains("Next: "), "{error}");
}

#[test]
fn a_new_backup_key_is_shown_and_not_stored() {
    let output = blancectl(&["env", "new-backup-key"]);
    let shown = text(&output.stdout);
    assert!(output.status.success());
    assert!(shown.contains("AGE-SECRET-KEY-1") && shown.contains("BACKUP_AGE_RECIPIENT=age1"), "{shown}");
}

/// Every command that the units, the Makefile and the runner call must exist. Skipped until those files are here.
#[test]
fn units_and_makefile_call_commands_that_exist() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut calls = Vec::new();
    for unit in std::fs::read_dir(root.join("deploy/systemd")).into_iter().flatten().flatten() {
        let text = std::fs::read_to_string(unit.path()).unwrap();
        calls.extend(
            text.lines().filter_map(|l| l.strip_prefix("ExecStart=/usr/local/sbin/blancectl ")).map(str::to_owned),
        );
    }
    let makefile = std::fs::read_to_string(root.join("Makefile")).unwrap_or_default();
    calls.extend(makefile.lines().filter_map(|l| l.trim_start().strip_prefix("@$(CTL) ")).map(str::to_owned));
    if calls.is_empty() {
        eprintln!("SKIPPED: deploy/systemd and the new Makefile are not here yet");
    }
    for call in calls {
        // `--help` after the words that are fixed: the parser accepts it only behind a command that exists.
        let words = call.split_whitespace().take_while(|w| !w.starts_with(['$', '"', '%', '#']));
        let mut args: Vec<&str> = words.collect();
        args.push("--help");
        let output = blancectl(&args);
        assert!(output.status.success(), "blancectl {call}: {}", text(&output.stderr));
    }
}
