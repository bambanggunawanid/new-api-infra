//! Claude Code itself, as a customer starts it.

use std::time::Duration;

use blance_testkit::{Answer, ApiError, Ask, End, Gate};
use serde_json::{Value, json};

use crate::common::{CLAUDE, Ran, Shop, calls_once, others, run};
use crate::setup::Home;

/// `claude -p <prompt>` on this computer.
async fn claude(home: &Home, more: &[(&str, &str)], prompt: &str, args: &[&str]) -> Ran {
    let mut command = home.command(others().join("node/node_modules/.bin/claude"));
    // Nothing but the model goes anywhere: there is no internet in a test.
    command
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
        .env("DISABLE_AUTOUPDATER", "1")
        .env("DISABLE_TELEMETRY", "1")
        .envs(more.iter().copied())
        .args(["-p", prompt, "--output-format", "json"])
        .args(args);
    std::fs::create_dir_all(home.path("work")).unwrap();
    command.current_dir(home.path("work"));
    run(command).await
}

fn result(ran: &Ran) -> Value {
    let last = ran.out.lines().rev().find(|line| line.starts_with('{') || line.starts_with('['));
    let value: Value = serde_json::from_str(last.unwrap_or_else(|| panic!("{ran:?}"))).unwrap();
    // Newer releases print the whole list of what happened.
    value.as_array().map_or(value.clone(), |list| list.last().unwrap().clone())
}

/// The real work, not the small question about a title.
fn is_work(ask: &Ask) -> bool {
    ask.body["tools"].as_array().is_some_and(|tools| tools.len() > 3)
}

#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn e37_claude_code_works_after_one_command_with_tools_and_a_second_question() {
    let shop = Shop::open().await;
    let home = Home::signed_in(&shop, 5_000_000).await;
    home.write(".claude/settings.json", "{\n  \"theme\": \"dark\" // mine\n}\n".replace(" // mine", "").as_str());
    let before = home.read(".claude/settings.json");
    home.blance("setup claude-code --yes").await.good();
    let command = r#"{"command":"echo halo-$((6*7)) > made.txt && cat made.txt","description":"Makes a file"}"#;
    shop.model().when(calls_once("Bash", command, "The file says halo-42."));
    let first = claude(&home, &[], "Make the file.", &["--allowedTools", "Bash", "--model", "sonnet"]).await;
    let told = result(&first);
    assert_eq!(
        (told["result"].as_str(), &told["is_error"]),
        (Some("The file says halo-42."), &json!(false)),
        "{first:?}"
    );
    assert_eq!(home.read("work/made.txt"), "halo-42\n", "the tool really ran");
    let asked = shop.paid();
    assert!(asked.iter().any(|one| one.json()["model"] == CLAUDE), "the model that setup has chosen");
    let session = told["session_id"].as_str().unwrap().to_owned();
    let second = claude(&home, &[], "And now?", &["--resume", &session, "--model", "sonnet"]).await;
    assert_eq!(result(&second)["is_error"], false, "{second:?}");
    let last =
        shop.paid().iter().rfind(|one| one.json()["tools"].as_array().is_some_and(|t| t.len() > 3)).unwrap().json();
    let turns = last["messages"].to_string();
    assert!(turns.contains("halo-42") && turns.contains("\"signature\":\"") && turns.contains("And now?"), "{turns}");
    assert!(shop.is_honest() >= 3);
    // Taken back: the same bytes, and Claude Code has no address of ours any more.
    home.blance("setup claude-code --undo").await.good();
    assert_eq!(home.read(".claude/settings.json"), before);
    shop.is_clean().await;
}

#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn e37_claude_code_set_up_by_hand_streams_long_answers_and_shorter_ones_when_told() {
    let shop = Shop::open().await;
    let home = Home::new(&shop);
    let page = crate::docs::Page::read(&shop, "coding-tools").await;
    // The block for people without our command line, as it stands on the page.
    let block = page.under("Set up Claude Code by hand").text.replace("YOUR_API_KEY", shop.key.secret.expose());
    home.write(".claude/settings.json", &block);
    shop.model().when(|ask| is_work(ask).then(|| Answer::long(20_000)));
    let ran = claude(&home, &[], "Tell me a long story.", &["--model", "claude-opus-5-6"]).await;
    assert_eq!(result(&ran)["result"].as_str().map(|text| text.trim().len()), Some(20_000 * 5 - 1), "{:?}", ran.err);
    let asked = shop.paid().into_iter().map(|one| one.json()).find(|ask| ask["model"] == "claude-opus-5-6").unwrap();
    assert_eq!(asked["max_tokens"], 128_000, "the page says how much Claude Code asks for");
    // The line of the page for people with a small balance.
    let line = &page.block("Long answers and your balance", "bash").text;
    let (name, value) = line.trim().strip_prefix("export ").unwrap().split_once('=').unwrap();
    shop.maker.forget();
    shop.front.forget();
    shop.model().when(|ask| is_work(ask).then(|| Answer::text("Short.")));
    claude(&home, &[(name, value)], "Tell me a short story.", &["--model", "claude-opus-5-6"]).await.good();
    let asked = shop.paid().into_iter().map(|one| one.json()).find(|ask| ask["model"] == "claude-opus-5-6").unwrap();
    assert_eq!(asked["max_tokens"], 16_000);
    assert!(shop.is_honest() >= 1);
    shop.is_clean().await;
}

#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn e12_claude_code_in_auto_mode_and_with_an_openai_model_is_served() {
    let shop = Shop::open().await;
    let home = Home::with_key(&shop).await;
    home.blance("setup claude-code --yes").await.good();
    shop.model().when(calls_once("Bash", r#"{"command":"echo halo","description":"Says hello"}"#, "Done."));
    let auto = claude(&home, &[], "Say hello.", &["--permission-mode", "auto", "--model", "claude-sonnet-5-6"]).await;
    assert_eq!(result(&auto)["result"], "Done.", "{auto:?}");
    assert!(shop.is_honest() >= 2);
    let other = claude(&home, &[], "Say hello.", &["--allowedTools", "Bash", "--model", "gpt-6.2-sol"]).await;
    assert_eq!(result(&other)["result"], "Done.", "{other:?}");
    assert!(shop.paid().iter().any(|one| one.path == "/v1/responses"), "converted to the format of that maker");
    shop.is_clean().await;
}

#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn e08_claude_code_shows_our_sentence_after_one_request() {
    let shop = Shop::open().await;
    let asked = || shop.front.seen_at("/v1/messages").len();
    // Too little credit.
    let poor = shop.customer("poor", 500, 9_000).await;
    let home = Home::new(&shop);
    let hand = |key: &str| {
        let url = shop.front.url();
        json!({"env": {"ANTHROPIC_BASE_URL": url, "ANTHROPIC_AUTH_TOKEN": key}}).to_string()
    };
    home.write(".claude/settings.json", &hand(poor.secret.expose()));
    let ran = claude(&home, &[], "Halo", &["--model", CLAUDE]).await;
    let text = result(&ran)["result"].as_str().unwrap_or_default().to_owned();
    assert!(
        text.contains("This account does not have enough credit for this request. It could cost up to Rp "),
        "{ran:?}"
    );
    assert_eq!(asked(), 1, "one request, no more");
    // An answer that was cut because the money was short, then one refusal and not three more answers.
    let short = shop.customer("short", 80_000, 70_000).await;
    home.write(".claude/settings.json", &hand(short.secret.expose()));
    shop.front.forget();
    shop.model().when(|ask| is_work(ask).then(|| Answer::long(128_000)));
    let ran = claude(&home, &[], "Write a book.", &["--model", CLAUDE]).await;
    let statuses: Vec<u16> =
        shop.front.seen_at("/v1/messages").iter().filter_map(|one| Some(one.status?.as_u16())).collect();
    assert_eq!(statuses, [200, 402], "{ran:?}");
    assert!(ran.out.contains("Your last answer was cut at"), "{ran:?}");
    // A paused key with the helper that `blance setup` writes: the reason stands there within seconds, not minutes.
    let home = Home::with_key(&shop).await;
    home.blance("setup claude-code --yes").await.good();
    shop.stack.db.sql(format!("UPDATE api_keys SET state = 'paused' WHERE id = {}", shop.key.row.0)).await;
    shop.front.forget();
    let ran = claude(&home, &[], "Halo", &["--model", CLAUDE]).await;
    assert!(ran.out.contains("This key is paused"), "{ran:?}");
    assert!(asked() <= 3 && ran.took < Duration::from_secs(45), "{} requests in {:?}", asked(), ran.took);
    shop.is_clean().await;
}

#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn relay_5_8_claude_code_gets_over_a_busy_maker_and_a_refused_tool() {
    let shop = Shop::open().await;
    let home = Home::with_key(&shop).await;
    home.blance("setup claude-code --yes").await.good();
    // Core tries twice, then Claude Code itself.
    for _ in 0..3 {
        shop.model().next(Answer::error(ApiError::overloaded()));
    }
    let ran = claude(&home, &[], "Halo", &["--model", CLAUDE]).await;
    assert_eq!(result(&ran)["result"], "Hello from the mock model.", "{ran:?}");
    // The search of the maker is not offered. The refusal goes to the model, and the conversation goes on.
    shop.model().when(calls_once("WebSearch", r#"{"query":"weather in Jakarta"}"#, "I could not search."));
    let ran = claude(&home, &[], "Search.", &["--allowedTools", "WebSearch", "--model", CLAUDE]).await;
    assert_eq!(result(&ran)["result"], "I could not search.", "{ran:?}");
    shop.is_clean().await;
}

#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn e37_with_a_small_balance_claude_code_asks_for_shorter_answers() {
    let shop = Shop::open().await;
    let poor = shop.stack.customer_with_credit("poor", 90_000).await;
    let shop = Shop { buyer: poor, ..shop };
    let home = Home::signed_in(&shop, 90_000).await;
    home.blance("setup claude-code --yes").await.good();
    let ran = claude(&home, &[], "Halo", &["--model", "opus"]).await;
    assert_eq!(result(&ran)["result"], "Hello from the mock model.", "{ran:?}");
    let work = shop.paid().into_iter().map(|one| one.json()).find(|ask| ask["model"] == "claude-opus-5-6").unwrap();
    assert_eq!(work["max_tokens"], 16_000);
    shop.is_clean().await;
}

#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn relay_5_6_claude_code_and_codex_are_stopped_and_so_is_the_maker() {
    let shop = Shop::open().await;
    let home = Home::with_key(&shop).await;
    for tool in ["claude-code", "codex"] {
        home.blance(&format!("setup {tool} --yes")).await.good();
        let gate = Gate::new();
        shop.model().always(Answer::long(5_000).gate_after(9, &gate));
        std::fs::create_dir_all(home.path("work")).unwrap();
        let program = if tool == "codex" { "codex" } else { "claude" };
        let mut command = home.command(others().join("node/node_modules/.bin").join(program));
        let args: &[&str] = if tool == "codex" { &["exec", "--skip-git-repo-check", "Halo"] } else { &["-p", "Halo"] };
        command.args(args).env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1").current_dir(home.path("work"));
        // Its own group, so that the signal reaches the program behind the starter too.
        use std::os::unix::process::CommandExt as _;
        let null = std::process::Stdio::null;
        let mut child = command.process_group(0).stdin(null()).stdout(null()).stderr(null()).spawn().unwrap();
        gate.reached().await;
        let call = shop.model().last();
        let group = format!("-{}", child.id());
        assert!(std::process::Command::new("kill").args(["-INT", "--", &group]).status().unwrap().success());
        tokio::task::spawn_blocking(move || child.wait().unwrap()).await.unwrap();
        if tool == "claude-code" {
            assert_eq!(call.ended_within(Duration::from_secs(5)).await, End::ClientLeft);
        }
        gate.open();
        shop.is_clean().await;
        let state = "SELECT state || ' ' || (cost > 0) FROM requests ORDER BY id DESC LIMIT 1";
        assert_eq!(shop.stack.db.one::<String>(state).await, "left 1", "{tool}");
    }
}
