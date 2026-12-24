//! Codex itself, as a customer starts it.

use blance_testkit::{Answer, ApiError};

use crate::common::{GPT_MINI, Ran, Shop, calls_once, others, run};
use crate::setup::Home;

/// `codex exec <prompt>` on this computer.
async fn codex(home: &Home, more: &[(&str, &str)], before: &[&str], args: &[&str]) -> Ran {
    let mut command = home.command(others().join("node/node_modules/.bin/codex"));
    std::fs::create_dir_all(home.path("work")).unwrap();
    command.envs(more.iter().copied()).args(before).args(["exec", "--skip-git-repo-check"]).args(args);
    command.current_dir(home.path("work"));
    run(command).await
}

const FREE: [&str; 1] = ["--dangerously-bypass-approvals-and-sandbox"];

#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn e37_codex_works_after_one_command_with_tools_and_a_second_question() {
    let shop = Shop::open().await;
    let home = Home::signed_in(&shop, 5_000_000).await;
    let before = "# mine\nmodel_reasoning_effort = \"low\"\n";
    home.write(".codex/config.toml", before);
    home.blance(&format!("setup codex -m {GPT_MINI} --yes")).await.good();
    shop.model().when(calls_once("exec_command", r#"{"cmd":"echo halo-$((6*7)) > made.txt"}"#, "The file is made."));
    let first = codex(&home, &[], &[], &[FREE[0], "Make the file."]).await;
    assert!(first.out.contains("The file is made."), "{first:?}");
    assert_eq!(home.read("work/made.txt"), "halo-42\n", "the tool really ran");
    let second = codex(&home, &[], &[], &["resume", "--last", FREE[0], "And now?"]).await;
    assert_eq!(second.code, 0, "{second:?}");
    let last = shop.paid().last().unwrap().json()["input"].to_string();
    assert!(last.contains("exec_command") && last.contains("And now?") && last.contains("encrypted_content"), "{last}");
    assert!(shop.is_honest() >= 3);
    // Codex writes into its own settings: which folders it trusts. Only what is ours goes.
    home.blance("setup codex --undo").await.good();
    let after = home.read(".codex/config.toml");
    assert!(after.starts_with(before) && !after.contains("blance") && !after.contains(GPT_MINI), "{after}");
    shop.is_clean().await;
}

#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn e37_codex_set_up_by_hand_works_as_the_page_says_also_as_a_profile() {
    let shop = Shop::open().await;
    let page = crate::docs::Page::read(&shop, "coding-tools").await;
    let block = |model: &str| page.under("Set up Codex by hand").text.replace("YOUR_OPENAI_MODEL", model);
    let key = [("BLANCE_API_KEY", shop.key.secret.expose().as_str())];
    // Models with and without the newer form of tools.
    for model in [GPT_MINI, "gpt-6.2-sol", "gpt-6-luna"] {
        let home = Home::new(&shop);
        home.write(".codex/config.toml", &block(model));
        let ran = codex(&home, &key, &[], &["Halo"]).await;
        assert!(ran.code == 0 && ran.out.contains("Hello from the mock model."), "{model}: {ran:?}");
    }
    let home = Home::new(&shop);
    home.write(".codex/config.toml", "model_reasoning_effort = \"low\"\n");
    home.write(".codex/blance.config.toml", &block(GPT_MINI));
    let ran = codex(&home, &key, &["--profile", "blance"], &["Halo"]).await;
    assert!(ran.code == 0 && ran.out.contains("Hello from the mock model."), "{ran:?}");
    assert!(shop.is_honest() >= 4);
    // And with the command line, without any change to a file of the customer.
    let home = Home::with_key(&shop).await;
    std::os::unix::fs::symlink(others().join("node/node_modules/.bin/codex"), home.path("bin/codex")).unwrap();
    let mut command = home.command(home.path("bin/blance"));
    command.args(["run", "codex", "--", "exec", "--skip-git-repo-check", "Halo"]);
    let ran = run(command).await;
    assert!(ran.code == 0 && ran.out.contains("Hello from the mock model."), "{ran:?}");
    assert!(!home.path(".codex/config.toml").exists());
    shop.is_clean().await;
}

/// The newest models of OpenAI get one tool in free text from Codex instead of many with JSON.
#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn e12_codex_works_with_the_tools_that_it_gives_to_the_newest_models() {
    let shop = Shop::open().await;
    let home = Home::with_key(&shop).await;
    let script = r#"const r = await tools.exec_command({cmd: "echo halo-$((6*7)) > made.txt && cat made.txt"}); text(r.output);"#;
    shop.model().when(calls_once("exec", script, "The file is made."));
    for model in ["gpt-6.2-sol", "gpt-6-luna"] {
        home.blance(&format!("setup codex -m {model} --yes")).await.good();
        let _ = std::fs::remove_file(home.path("work/made.txt"));
        let ran = codex(&home, &[], &[], &[FREE[0], "Make the file."]).await;
        assert!(ran.code == 0 && ran.out.contains("The file is made."), "{model}: {ran:?}");
        assert_eq!(home.read("work/made.txt"), "halo-42\n", "{model}: the tool really ran");
        let last = shop.paid().last().unwrap().json();
        let kinds: Vec<&str> = last["input"].as_array().unwrap().iter().filter_map(|i| i["type"].as_str()).collect();
        assert!(kinds.contains(&"custom_tool_call") && kinds.contains(&"custom_tool_call_output"), "{kinds:?}");
    }
    assert!(shop.is_honest() >= 4);
    shop.is_clean().await;
}

#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn e08_codex_shows_our_sentence_after_at_most_six_requests() {
    let shop = Shop::open().await;
    let home = Home::new(&shop);
    let page = crate::docs::Page::read(&shop, "coding-tools").await;
    home.write(".codex/config.toml", &page.under("Set up Codex by hand").text.replace("YOUR_OPENAI_MODEL", GPT_MINI));
    let poor = shop.customer("poor", 500, 9_000).await;
    let asked = || shop.front.seen_at("/v1/responses").len();
    let ran = codex(&home, &[("BLANCE_API_KEY", poor.secret.expose())], &[], &["Halo"]).await;
    assert!(
        ran.code != 0
            && ran.all().contains("This account does not have enough credit for this request. It could cost up to Rp "),
        "{ran:?}"
    );
    assert!((1..=6).contains(&asked()), "{}", asked());
    println!("402: {} requests in {:?}", asked(), ran.took);
    // The maker fails in the middle of an answer, every time: the reason is shown.
    shop.front.forget();
    shop.model().always(Answer::text("satu dua tiga").error_after(6, ApiError::server_overloaded()));
    let ran = codex(&home, &[("BLANCE_API_KEY", shop.key.secret.expose())], &[], &["Halo"]).await;
    assert_ne!(ran.code, 0, "{ran:?}");
    assert!(ran.all().contains("The model's maker became overloaded."), "{ran:?}");
    assert!((1..=6).contains(&asked()), "{}", asked());
    println!("broken: {} requests in {:?}: {}", asked(), ran.took, ran.err.lines().last().unwrap_or_default());
    shop.is_clean().await;
}
