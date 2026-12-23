//! A person who uses every command all day, badly: what is said, what is done, and whether both agree.

use blance_shapes::{ApiError, Code, KeyCreated};

use crate::common::{error, facts, json};
use crate::house::{House, Person, answer};

fn keys_can_be_made(house: &House) {
    house.stand.on("POST /api/v1/keys", |seen| {
        let mut key = facts::key("new");
        key.name = seen.json()["name"].as_str().unwrap_or_default().to_owned();
        json(200, &KeyCreated { key, secret: facts::KEY.replace('0', "9") })
    });
}

fn only_a_key(house: &House) -> Person {
    house.stand.on("GET /v1/models", |_| {
        json(200, &serde_json::json!({"object": "list", "data": [{"id": "claude-haiku-5-5", "type": "model", "display_name": "Haiku"}]}))
    });
    let mut person = Person::new(house).at_terminal(80).plain();
    person.set("BLANCE_NO_UPDATE_CHECK", "1");
    person.set("BLANCE_API_KEY", facts::KEY);
    person
}

#[tokio::test]
async fn no_key_is_made_for_a_tool_before_the_customer_said_yes() {
    let house = House::new().await;
    keys_can_be_made(&house);
    let mut person = Person::signed_in(&house).at_terminal(100).plain();
    person.typed = "n\n".into();
    let ran = person.run("setup claude-code --cap 50.000").await;
    assert!(ran.err.contains("Nothing was written."), "{ran:?}");
    assert_eq!(house.stand.seen("POST /api/v1/keys").len(), 0, "the answer was no: {}", ran.err);
}

#[tokio::test]
async fn no_key_is_made_when_the_settings_of_the_tool_cannot_be_read() {
    let house = House::new().await;
    keys_can_be_made(&house);
    let person = Person::signed_in(&house);
    std::fs::create_dir_all(person.home(".claude")).unwrap();
    std::fs::write(person.home(".claude/settings.json"), "{ \"broken\": ").unwrap();
    let ran = person.run("setup claude-code --cap 50.000 --yes").await;
    assert_eq!(ran.code, 1, "{ran:?}");
    assert_eq!(house.stand.seen("POST /api/v1/keys").len(), 0, "{}", ran.err);
}

#[tokio::test]
async fn another_cap_for_a_tool_does_not_leave_a_forgotten_key_behind() {
    let house = House::new().await;
    keys_can_be_made(&house);
    let person = Person::signed_in(&house);
    person.run("setup claude-code --cap 50.000 --yes").await.good();
    let ran = person.run("setup claude-code --cap 90.000 --yes").await;
    let made = house.stand.seen("POST /api/v1/keys").len();
    assert!(
        made == 1 || ran.err.contains("keys delete"),
        "{made} keys, and nobody is told about the first: {}",
        ran.err
    );
}

#[tokio::test]
async fn codex_starts_with_a_model_of_openai() {
    let house = House::new().await;
    let ran = Person::signed_in(&house).run("setup codex --print").await;
    assert!(ran.out.contains("model = \"gpt-5-mini\""), "{}", ran.out);
}

#[tokio::test]
async fn a_tool_that_still_needs_the_key_is_not_called_ready() {
    let house = House::new().await;
    let person = Person::signed_in(&house);
    let mut silent = Vec::new();
    for tool in ["opencode", "zed"] {
        let ran = person.run(&format!("setup {tool} --yes")).await;
        let after = ran.err.rsplit("  + }").next().unwrap().to_owned();
        if !after.contains("key") && !after.contains("KEY") {
            silent.push(format!("{tool}: {after}"));
        }
    }
    assert!(silent.is_empty(), "{silent:#?}");
}

#[cfg(unix)]
#[tokio::test]
async fn a_key_is_not_written_into_a_file_that_everybody_can_read() {
    use std::os::unix::fs::PermissionsExt;
    let house = House::new().await;
    let person = Person::signed_in(&house);
    std::fs::create_dir_all(person.home(".continue")).unwrap();
    let file = person.home(".continue/config.yaml");
    std::fs::write(
        &file,
        "name: My\nversion: 1.0.0\nschema: v1\nmodels:\n  - name: GPT\n    provider: openai\n    model: gpt-5\n",
    )
    .unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    let ran = person.run("setup continue --yes").await;
    assert!(std::fs::read_to_string(&file).unwrap().contains(facts::KEY), "{ran:?}");
    let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    assert!(mode & 0o077 == 0 || ran.err.to_lowercase().contains("read"), "mode {mode:o}, and no warning: {}", ran.err);
}

#[tokio::test]
async fn setup_list_setup_and_undo_agree_about_a_file_from_another_computer() {
    let house = House::new().await;
    let person = Person::signed_in(&house);
    person.run("setup claude-code --yes").await.good();
    // Settings are often copied from computer to computer; our own notes are not.
    std::fs::remove_dir_all(person.home(".config/blance/setup")).unwrap();
    let again = person.run("setup claude-code --yes").await;
    let undo = person.run("setup claude-code --undo").await;
    assert!(
        !(again.err.contains("is set up already") && undo.err.contains("was not set up here")),
        "{}{}",
        again.err,
        undo.err
    );
}

#[tokio::test]
async fn doctor_looks_into_the_file_of_the_tool() {
    let house = House::new().await;
    let person = Person::signed_in(&house);
    person.run("setup claude-code --yes").await.good();
    std::fs::write(person.home(".claude/settings.json"), "{}\n").unwrap();
    let ran = person.run("doctor").await;
    assert!(!ran.out.contains("Claude Code is set up"), "nothing of ours is in the file: {}", ran.out);
}

#[tokio::test]
async fn signing_out_names_the_tools_that_stop_working() {
    let house = House::new().await;
    let person = Person::signed_in(&house);
    person.run("setup claude-code --yes").await.good();
    let ran = person.run("logout").await;
    assert_eq!(person.run("token claude-code").await.code, 4);
    let wanted = "Claude Code is still set up to use your credit and will stop working. Take it back:\n  blance setup claude-code --undo\n";
    assert!(ran.err.ends_with(wanted), "{}", ran.err);
}

#[tokio::test]
async fn json_gives_one_object_after_every_change() {
    let house = House::new().await;
    let person = Person::signed_in(&house);
    person.run("ask hi").await.good();
    let mut empty = Vec::new();
    let export = format!("history export --yes -o {}", person.home("talks.zip").display());
    for words in [
        "setup claude-code --print",
        "setup claude-code --yes",
        "setup claude-code --yes",
        "setup claude-code --undo",
        "config set theme dark",
        "config path",
        "token claude-code",
        export.as_str(),
        "history clear --yes",
    ] {
        let ran = person.run(&format!("{words} --json")).await;
        assert_eq!(ran.code, 0, "{ran:?}");
        if serde_json::from_str::<serde_json::Value>(&ran.out).is_err() {
            empty.push(format!("{words}: {:?}", ran.out));
        }
    }
    assert!(empty.is_empty(), "{empty:#?}");
    // A program is never asked, even when somebody sits at the terminal.
    let person = person.at_terminal(80);
    let asked = person.run("setup claude-code --json").await;
    assert_eq!((asked.code, asked.out.as_str()), (2, ""), "{asked:?}");
    assert!(asked.err.contains("Add --yes if you are sure."), "{asked:?}");
}

#[tokio::test]
async fn a_script_gets_the_same_exit_code_with_and_without_json() {
    let house = House::new().await;
    let person = Person::signed_in(&house);
    let mut differ = Vec::new();
    for words in ["models --search zzz", "history search zzz"] {
        let (plain, json) = (person.run(words).await.code, person.run(&format!("{words} --json")).await.code);
        if plain != json {
            differ.push(format!("{words}: {plain}, with --json {json}"));
        }
    }
    assert!(differ.is_empty(), "{differ:#?}");
}

#[tokio::test]
async fn what_to_do_is_said_for_a_person_and_not_for_a_programmer() {
    let house = House::new().await;
    let person = Person::signed_in(&house);
    let mut wrong = Vec::new();
    for code in [Code::RateLimited, Code::CreditReserved, Code::ProviderBusy] {
        house.stand.on("POST /v1/messages", move |_| error(&ApiError { retry_after: Some(12), ..ApiError::new(code) }));
        let ran = person.run("ask hi").await;
        if ran.err.contains("retry-after") {
            wrong.push(ran.err);
        }
    }
    let missing = person.run("request req_0a1B2c3D4e5F6g7Z").await;
    if !missing.err.contains("There is no request req_0a1B2c3D4e5F6g7Z.\nSee them all: blance requests") {
        wrong.push(missing.err);
    }
    house.stand.on("POST /v1/messages", |_| error(&ApiError::new(Code::KeyCap)));
    let cap = person.run("ask hi").await;
    if !cap.err.contains(&format!("Raise it: blance keys cap {} AMOUNT", facts::key_id())) {
        wrong.push(cap.err);
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[tokio::test]
async fn a_key_that_pays_is_enough_for_a_healthy_server() {
    let house = House::new().await;
    let person = only_a_key(&house);
    house.stand.on("POST /v1/messages", |_| crate::common::text(200, "text/event-stream", answer("Yes.")));
    person.run("ask hi").await.good();
    let ran = person.run("doctor").await;
    assert_eq!(ran.code, 0, "ask works, doctor says:\n{}", ran.out);
}

#[tokio::test]
async fn a_model_seen_with_a_key_only_has_no_invented_endpoints() {
    let house = House::new().await;
    let ran = only_a_key(&house).run("prices claude-haiku-5-5").await;
    assert!(!ran.out.contains("/v1/embeddings"), "{}", ran.out);
}

#[tokio::test]
async fn a_personal_token_reads_models_and_prices() {
    let house = House::new().await;
    let mut person = Person::new(&house);
    person.set("BLANCE_TOKEN", facts::TOKEN);
    person.run("usage").await.good();
    let ran = person.run("models").await;
    assert_eq!(ran.code, 0, "{}", ran.err);
}

#[tokio::test]
async fn a_server_without_a_home_folder_can_ask_with_its_key() {
    let house = House::new().await;
    let mut person = only_a_key(&house);
    person.vars.retain(|(name, _)| name != "HOME");
    for words in ["ask --no-save hi", "ask hi", "doctor", "models"] {
        let ran = person.run(words).await;
        assert_eq!(ran.code, 0, "{words}: {}{}", ran.out, ran.err);
    }
    assert!(person.run("ask -c hi").await.err.contains("There is no conversation yet."));
    person.vars.retain(|(name, _)| name != "BLANCE_API_KEY");
    let ran = person.run("ask hi").await;
    assert!(ran.err.starts_with("Error: There is no home folder.\nSet HOME"), "{ran:?}");
}

#[tokio::test]
async fn a_program_that_is_missing_is_called_missing() {
    let house = House::new().await;
    let person = Person::signed_in(&house);
    let ran = person.run("run claude").await;
    assert_eq!(ran.err, "Error: Claude Code was not found on this computer.\nInstall it first.\n");
    let zed = person.run("run zed").await;
    let says = "Error: Zed cannot be started from here.\nThese can: claude-code, codex, aider\nTo set it up: blance setup zed\n";
    assert_eq!(zed.err, says);
    let foo = person.run("run foo").await;
    assert!(foo.err.ends_with("The tools are: claude-code, codex, aider\n"), "{foo:?}");
}

#[tokio::test]
async fn help_names_the_options_the_variables_and_the_exit_codes() {
    let house = House::new().await;
    let ran = Person::new(&house).run("--help").await;
    let missing: Vec<&str> =
        ["--json", "BLANCE_API_KEY", "130"].into_iter().filter(|word| !ran.out.contains(word)).collect();
    assert!(missing.is_empty(), "{missing:?} stand nowhere in the help");
}

#[tokio::test]
async fn the_manual_can_be_read_at_a_terminal() {
    let house = House::new().await;
    let out = Person::new(&house).at_terminal(80).run("man").await.good();
    assert!(!out.contains(".SH ") && !out.contains("\\-"), "{}", &out[..300]);
}

#[tokio::test]
async fn what_goes_wrong_stands_last() {
    let house = House::new().await;
    let ran = Person::new(&house).at_terminal(80).plain().run("balance").await;
    assert!(ran.err.trim_end().ends_with("Run: blance login") && ran.err.starts_with("Error:"), "{:?}", ran.err);
}

#[tokio::test]
async fn failed_requests_can_be_told_apart_on_a_narrow_terminal() {
    let house = House::new().await;
    let out = Person::signed_in(&house).at_terminal(44).plain().run("requests").await.good();
    let line = out.lines().find(|line| line.contains("16:47") && line.contains("gemini")).unwrap();
    assert!(line.contains("did not") || line.contains('\u{25bc}'), "{line:?}");
}

#[tokio::test]
async fn no_line_of_a_list_is_wider_than_the_terminal() {
    let house = House::new().await;
    let mut wide = Vec::new();
    for width in [40, 44, 60, 77, 80, 100] {
        let person = Person::signed_in(&house).at_terminal(width).plain();
        for words in ["keys", "usage", "requests", "models", "setup", "config", "history", "whoami", "balance"] {
            let ran = person.run(words).await;
            if let Some(line) = ran.out.lines().find(|line| line.chars().count() > width) {
                wide.push(format!("{words} at {width}: {line}"));
            }
        }
    }
    assert!(wide.is_empty(), "{wide:#?}");
}

#[tokio::test]
async fn the_changes_of_a_tool_can_be_piped() {
    let house = House::new().await;
    let ran = Person::signed_in(&house).run("setup claude-code --print").await;
    assert!(ran.out.contains("apiKeyHelper"), "standard output is {:?}", ran.out);
}
