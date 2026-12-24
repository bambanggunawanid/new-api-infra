//! Coding tools: set up, taken back, started; and the one line that they ask for.

use blance_shapes::{Key, KeyCreated, NewKey};
use insta::assert_snapshot;

use crate::common::{facts, json};
use crate::house::{House, Person, files_below};

const SETTINGS: &str = ".claude/settings.json";

fn with_settings(house: &House, text: &str) -> Person {
    let person = Person::signed_in(house);
    std::fs::create_dir_all(person.home(".claude")).unwrap();
    std::fs::write(person.home(SETTINGS), text).unwrap();
    person
}

const OLD: &str = "{\n  // mine\n  \"theme\": \"dark\",\n  \"env\": { \"A\": \"1\" }\n}\n";

#[tokio::test]
async fn the_list_says_what_is_here() {
    let house = House::new().await;
    let person = with_settings(&house, OLD);
    assert_snapshot!(person.run("setup").await.good());
}

#[tokio::test]
async fn setting_up_shows_the_change_asks_and_gives_the_same_bytes_back() {
    let house = House::new().await;
    let mut person = with_settings(&house, OLD);
    person.term.error = true;
    person.set("NO_COLOR", "1");
    let port = house.stand.port.to_string();
    let read = |person: &Person| std::fs::read_to_string(person.home(SETTINGS)).unwrap();
    let print = person.run("setup claude --print").await;
    assert_eq!(read(&person), OLD, "--print writes nothing");
    let program = person.program.display().to_string();
    assert_snapshot!(print.out.replace(&port, "PORT").replace(&program, "/bin/blance"));
    let script = person.run("setup claude").await;
    assert_eq!((script.code, read(&person).as_str()), (2, OLD), "a script must say yes: {script:?}");
    let done = person.run("setup claude --yes").await;
    assert!(
        done.err.contains("Claude Code now uses your credit.")
            && done.err.contains("Take it back: blance setup claude-code --undo"),
        "{done:?}"
    );
    let new = read(&person);
    assert!(new.contains("// mine") && new.contains("ANTHROPIC_BASE_URL") && !new.contains(facts::KEY), "{new}");
    let twice = person.run("setup claude --yes").await;
    assert!(twice.err.contains("is set up already"), "{twice:?}");
    assert!(person.run("setup").await.good().contains("Set up"));
    let back = person.run("setup claude --undo").await;
    assert_eq!(back.err, "The settings of Claude Code in ~/.claude/settings.json are as before.\n");
    assert_eq!(read(&person), OLD);
    assert_eq!(person.run("setup claude --undo").await.code, 1, "there is nothing to take back");
}

#[tokio::test]
async fn a_tool_can_have_a_key_and_a_cap_of_its_own() {
    let house = House::new().await;
    house.stand.on("POST /api/v1/keys", |seen| {
        let new: NewKey = serde_json::from_slice(&seen.body).unwrap();
        assert!(new.name.starts_with("codex on "), "{}", new.name);
        json(201, &KeyCreated { key: Key { name: new.name, ..facts::key("x") }, secret: "sk-blc-codex".into() })
    });
    let person = Person::signed_in(&house);
    let ran = person.run("setup codex --cap 25.000 --yes").await;
    assert!(ran.err.contains("with a cap of Rp 25.000 per month."), "{ran:?}");
    ran.good();
    assert!(std::fs::read_to_string(person.home(".codex/config.toml")).unwrap().contains("[model_providers.blance]"));
    assert_eq!(person.run("token codex").await.good(), "sk-blc-codex\n");
    assert_eq!(
        person.run("token claude").await.good(),
        format!("{}\n", facts::KEY),
        "the others use the key of this computer"
    );
    let back = person.run("setup codex --undo").await;
    assert!(
        back.err.contains(&format!("Its key still exists. Delete it: blance keys delete {}", facts::key_id())),
        "{back:?}"
    );
    assert!(!person.home(".codex/config.toml").exists());
}

#[tokio::test]
async fn a_key_of_its_own_that_has_no_room_says_how_to_make_some() {
    let house = House::new().await;
    house.stand.on("POST /api/v1/keys", |_| {
        crate::common::error(&blance_shapes::ApiError::new(blance_shapes::Code::ConfirmInBrowser))
    });
    let person = Person::signed_in(&house);
    // More than the key of this computer has.
    let ran = person.run("setup codex --cap 90.000 --yes").await;
    // A key made on the website would never reach the tool, so nobody is sent there.
    assert!(ran.code == 1 && ran.err.contains("Lower it first: blance keys cap rina-laptop AMOUNT"), "{ran:?}");
    assert!(!ran.err.contains("website\n") && !person.home(".codex/config.toml").exists(), "{ran:?}");
}

/// A server that remembers one key.
fn one_key(house: &House, cap: i64) {
    let key = std::sync::Arc::new(std::sync::Mutex::new(Key {
        cap_idr_micro: blance_money::Micros::rupiah(cap),
        cap_period: blance_shapes::CapPeriod::Month,
        ..facts::key("codex on here")
    }));
    let id = facts::key_id();
    let known = key.clone();
    house.stand.on(&format!("GET /api/v1/keys/{id}"), move |_| json(200, &*known.lock().unwrap()));
    house.stand.on(&format!("PATCH /api/v1/keys/{id}"), move |seen| {
        let mut key = key.lock().unwrap();
        key.cap_idr_micro = serde_json::from_value(seen.json()["cap_idr_micro"].clone()).unwrap();
        key.version += 1;
        json(200, &*key)
    });
    house.stand.on("POST /api/v1/keys", |seen| {
        let new: NewKey = serde_json::from_slice(&seen.body).unwrap();
        json(201, &KeyCreated { key: Key { name: new.name, ..facts::key("x") }, secret: "sk-blc-own".into() })
    });
    house.stand.on(&format!("DELETE /api/v1/keys/{id}"), |_| crate::common::text(204, "application/json", ""));
}

#[tokio::test]
async fn another_cap_changes_the_key_that_the_tool_has() {
    let house = House::new().await;
    one_key(&house, 50_000);
    let person = Person::signed_in(&house);
    let first = person.run("setup codex --cap 50.000 --yes").await;
    assert!(first.err.contains("It uses gpt-5-mini. Another one: blance setup codex -m MODEL"), "{first:?}");
    let same = person.run("setup codex --cap 50.000 --yes").await;
    assert!(same.err.starts_with("Codex is set up already"), "{same:?}");
    let more = person.run("setup codex --cap 90.000 --yes").await;
    let says = "changes from Rp 50.000 per month to Rp 90.000 per month.\nThe cap of \"codex on here\" is now Rp 90.000 per month.";
    assert!(more.err.contains(says), "{more:?}");
    assert_eq!(house.stand.seen("POST /api/v1/keys").len(), 1);
    assert_eq!(person.run("setup codex --cap 70.000").await.code, 2, "a script must say yes");
    assert_eq!(house.stand.seen(&format!("PATCH /api/v1/keys/{}", facts::key_id())).len(), 1);
}

#[tokio::test]
async fn a_key_gets_a_free_name_when_an_old_one_lives_on() {
    let house = House::new().await;
    one_key(&house, 50_000);
    let person = Person::signed_in(&house);
    person.run("setup codex --cap 50.000 --yes").await.good();
    let name = |at: usize| house.stand.seen("POST /api/v1/keys")[at].json()["name"].as_str().unwrap().to_owned();
    let first = name(0);
    person.run("setup codex --undo").await.good();
    let old = Key { name: first.clone(), ..facts::key("x") };
    house.stand.on("GET /api/v1/keys", move |_| json(200, &blance_shapes::Page::whole(vec![old.clone()])));
    person.run("setup codex --cap 50.000 --yes").await.good();
    assert_eq!(name(1), format!("{first} 2"));
}

#[cfg(unix)]
#[tokio::test]
async fn a_key_does_not_stay_when_the_settings_cannot_be_written() {
    let house = House::new().await;
    one_key(&house, 50_000);
    let person = Person::signed_in(&house);
    // A file where the folder of the tool should be.
    std::fs::write(person.home(".codex"), "").unwrap();
    let ran = person.run("setup codex --cap 50.000 --yes").await;
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(ran.err.contains("The new key was deleted again."), "{ran:?}");
    assert_eq!(house.stand.seen(&format!("DELETE /api/v1/keys/{}", facts::key_id())).len(), 1);
    assert_eq!(person.run("token codex").await.good(), format!("{}\n", facts::KEY), "the key of this computer again");
    house.stand.on(&format!("DELETE /api/v1/keys/{}", facts::key_id()), |_| crate::common::text(500, "text/plain", ""));
    let ran = person.run("setup codex --cap 50.000 --yes").await;
    let left = format!("was made and still exists.\nDelete it: blance keys delete {}", facts::key_id());
    assert!(ran.err.contains(&left), "{ran:?}");
}

#[tokio::test]
async fn a_tool_that_reads_the_key_elsewhere_says_what_is_missing_last() {
    let house = House::new().await;
    let person = Person::signed_in(&house);
    let code = person.run("setup opencode --yes").await;
    assert!(code.err.ends_with("  BLANCE_API_KEY=\"$(blance token opencode)\" opencode\n"), "{code:?}");
    assert!(!code.err.contains("now uses your credit"), "{code:?}");
    let zed = person.run("setup zed --yes").await;
    assert!(zed.err.contains("Zed still needs the key.") && zed.err.ends_with("  blance token zed\n"), "{zed:?}");
}

#[tokio::test]
async fn token_prints_one_line_and_asks_no_server() {
    let house = House::new().await;
    let person = Person::signed_in(&house).at_terminal(80);
    let ran = person.run("token claude-code").await;
    assert_eq!((ran.out, ran.err.as_str()), (format!("{}\n", facts::KEY), ""), "a tool refuses anything else");
    assert!(house.stand.seen("GET /.well-known/blance.json").is_empty(), "not even for a new version");
    assert_eq!(person.run("token nothing").await.code, 2);
    assert_eq!(Person::new(&house).run("token codex").await.code, 4);
}

#[tokio::test]
async fn tools_without_a_file_get_steps_and_never_the_key() {
    let house = House::new().await;
    let person = Person::signed_in(&house);
    let port = house.stand.port.to_string();
    assert_snapshot!("steps_for_aider", person.run("setup aider").await.good().replace(&port, "PORT"));
    for tool in ["vscode", "cline", "llm", "openai", "anthropic"] {
        let out = person.run(&format!("setup {tool}")).await.good();
        assert!(!out.contains(facts::KEY) && out.contains(&format!("Print the key: blance token {tool}")), "{out}");
    }
    assert_eq!(person.run("setup aider --json").await.json()["tool"], "aider");
    let wrong = person.run("setup cloude-code").await;
    assert_eq!((wrong.code, wrong.err.lines().last()), (2, Some("Did you mean claude-code?")));
}

#[tokio::test]
async fn settings_that_cannot_be_understood_stay_as_they_are() {
    let house = House::new().await;
    let person = with_settings(&house, "{ \"env\": \n");
    let before = files_below(person.folder.path());
    let ran = person.run("setup claude --yes").await;
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(ran.err.contains("Nothing was changed."), "{ran:?}");
    let after: Vec<String> = files_below(person.folder.path()).into_iter().filter(|f| !f.contains("state")).collect();
    assert_eq!(after, before);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn run_starts_the_tool_in_our_place_with_its_exit_code() {
    let house = House::new().await;
    let mut person = crate::terminal::person(&house);
    person.install("claude", "#!/bin/sh\nread line\necho \"$line|$1|$3|$4\"\nexit 7\n");
    let mut tool = crate::terminal::Terminal::start(&person, &["run", "claude", "--", "-p", "hello there"], 200, 20);
    tool.keys("typed\r");
    assert_eq!(tool.ended().await, 7);
    tool.sees("typed|--settings|-p|hello there").await;
    assert!(!person.home(SETTINGS).exists(), "its settings are not touched");
    let ran = Person::signed_in(&house).run("run codex").await;
    assert_eq!(ran.code, 1, "it is not installed here: {ran:?}");
}

#[tokio::test]
async fn taking_back_says_what_became_of_each_settings_file() {
    let house = House::new().await;
    let mut person = with_settings(&house, OLD);
    person.run("setup claude --yes").await.good();
    person.set("CLAUDE_CONFIG_DIR", person.home("work").to_str().unwrap());
    person.run("setup claude --yes").await.good();
    let back = person.run("setup claude --undo").await;
    let mut lines: Vec<&str> = back.err.lines().collect();
    lines.sort_unstable();
    assert_eq!(
        lines,
        [
            "Claude Code had no file ~/work/settings.json before, so it was removed.",
            "The settings of Claude Code in ~/.claude/settings.json are as before.",
        ]
    );
    person.run("setup claude --yes").await.good();
    let told = person.run("setup claude --undo --json").await.json();
    assert_eq!(
        told["files"][0],
        serde_json::json!({"file": "~/work/settings.json", "undone": "deleted", "left": [], "copy": null})
    );
}
