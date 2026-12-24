//! OpenCode, Aider, Continue and Cline themselves, set up as the page "Coding tools" says and as `blance setup` says.
//! Continue and Cline are their programs for the terminal: the extensions for editors have the same settings.

use std::process::Command;

use blance_testkit::eventually;
use serde_json::json;

use crate::common::{CLAUDE, GPT_MINI, PATIENCE, Ran, Shop, calls_once, others, run};
use crate::docs::Page;
use crate::setup::Home;

const COMMAND: &str = "echo halo-$((6*7)) > made.txt && cat made.txt";
const HELLO: &str = "Hello from the mock model.";

fn program(name: &str) -> std::path::PathBuf {
    others().join(match name {
        "aider" => "aider/bin/aider".to_owned(),
        // npm makes no link for it.
        "cline" => "node/node_modules/cline/bin/cline".to_owned(),
        _ => format!("node/node_modules/.bin/{name}"),
    })
}

impl Home {
    /// Runs lines as they stand on a page. `name` in them starts that program with `more` behind the arguments.
    async fn lines(&self, lines: &str, name: &str, more: &str) -> Ran {
        let mut command = self.command("bash");
        let own = format!("{name}() {{ '{}' \"$@\" {more}; }}\n", program(name).display());
        self.inside(command.arg("-ec").arg(format!("{own}{lines}")));
        run(command).await
    }

    /// In a folder for work, and quiet: nobody is told of it, and nothing is fetched.
    fn inside(&self, command: &mut Command) {
        std::fs::create_dir_all(self.path("work")).unwrap();
        command.current_dir(self.path("work"));
        // Aider looks up prices of all models when it has no list of them.
        self.write(".aider/caches/model_prices_and_context_window.json", "{}");
        for (name, value) in [
            ("OPENCODE_DISABLE_AUTOUPDATE", "1"),
            ("OPENCODE_DISABLE_MODELS_FETCH", "1"),
            ("CONTINUE_TELEMETRY_ENABLED", "0"),
            ("CLINE_TRUST_WORKSPACE", "1"),
            ("LITELLM_LOCAL_MODEL_COST_MAP", "True"),
        ] {
            command.env(name, value);
        }
    }
}

/// What a block says with this model and this key.
fn filled(text: &str, model: &str, key: &str) -> String {
    let model =
        ["YOUR_MODEL", "YOUR_OPENAI_MODEL"].iter().fold(text.to_owned(), |text, name| text.replace(name, model));
    model.replace("YOUR_API_KEY", key)
}

#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn e35_opencode_lists_our_models_and_uses_its_tools() {
    let shop = Shop::open().await;
    let page = Page::read(&shop, "coding-tools").await;
    let (key, home) = (shop.key.secret.expose(), Home::with_key(&shop).await);
    // One model stands in the file, the others come from the list of the server a moment after the start.
    home.write(".config/opencode/opencode.json", &filled(&page.fences("json", "opencode.json")[0].text, CLAUDE, key));
    let export = filled(&page.block("OpenCode", "bash").text, "", key);
    let models = format!("{export}opencode models");
    eventually(PATIENCE, async || {
        let list = home.lines(&models, "opencode", "--standalone").await.good();
        let ours: Vec<&str> = list.lines().filter_map(|line| line.trim().strip_prefix("blance/")).collect();
        assert!(ours.contains(&CLAUDE), "{list}");
        ours.contains(&GPT_MINI)
    })
    .await;
    // The same after one command, started with the line that the command prints.
    std::fs::remove_file(home.path(".config/opencode/opencode.json")).unwrap();
    let told = home.blance("setup opencode --yes").await;
    let start = told.err.lines().chain(told.out.lines()).map(str::trim).find(|line| line.ends_with(" opencode"));
    let start = start.unwrap_or_else(|| panic!("{told:?}")).to_owned();
    let input = json!({"command": COMMAND, "description": "Makes a file"}).to_string();
    shop.model().when(calls_once("shell", String::leak(input), "The file is made."));
    for model in [CLAUDE, GPT_MINI] {
        let _ = std::fs::remove_file(home.path("work/made.txt"));
        let line = format!("{start} run --auto -m blance/{model} 'Make the file.'");
        let ran = home.lines(&line, "opencode", "--standalone").await;
        assert!(ran.code == 0 && ran.all().contains("The file is made."), "{model}: {ran:?}");
        assert_eq!(home.read("work/made.txt"), "halo-42\n", "{model}: the tool really ran");
    }
    shop.is_honest();
    shop.is_clean().await;
}

#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn e35_aider_works_with_the_lines_of_the_page_and_with_ours() {
    let shop = Shop::open().await;
    let page = Page::read(&shop, "coding-tools").await;
    let key = shop.key.secret.expose();
    let quiet = "--no-git --yes-always --no-check-update --no-show-release-notes --no-show-model-warnings \
                 --analytics-disable --message Halo";
    for model in [CLAUDE, GPT_MINI] {
        let home = Home::new(&shop);
        let lines = filled(&page.block("Aider", "bash").text, model, key);
        if model == CLAUDE {
            let ran = home.lines(&lines, "aider", quiet).await;
            assert!(ran.all().contains("This model has a fixed temperature."), "what the page says about it: {ran:?}");
        }
        home.write(".aider.model.settings.yml", &filled(&page.block("Aider", "yaml").text, model, key));
        let ran = home.lines(&lines, "aider", quiet).await;
        assert!(ran.code == 0 && ran.out.contains(HELLO), "{model}: {ran:?}");
    }
    // What `blance setup aider` prints, and `blance run aider`, which needs no file of the customer.
    let home = Home::with_key(&shop).await;
    let told = home.blance("setup aider").await.good();
    let line = told.lines().find_map(|line| line.split_once("home folder: ")).unwrap_or_else(|| panic!("{told}")).1;
    home.write(".aider.model.settings.yml", &format!("{line}\n"));
    let lines: String = told.lines().filter_map(|line| Some(line.strip_prefix("  ")?.to_owned() + "\n")).collect();
    let ran = home.lines(&filled(&lines, "", key), "aider", quiet).await;
    assert!(ran.code == 0 && ran.out.contains(HELLO), "{lines}: {ran:?}");
    let home = Home::with_key(&shop).await;
    std::os::unix::fs::symlink(program("aider"), home.path("bin/aider")).unwrap();
    let mut command = home.command(home.path("bin/blance"));
    home.inside(command.args(["run", "aider", "--"]).args(quiet.split_whitespace()));
    let ran = run(command).await;
    assert!(ran.code == 0 && ran.out.contains(HELLO), "{ran:?}");
    shop.is_honest();
    shop.is_clean().await;
}

#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn e35_continue_reads_the_block_of_the_page_and_ours() {
    let shop = Shop::open().await;
    let page = Page::read(&shop, "coding-tools").await;
    let input = json!({"command": COMMAND}).to_string();
    shop.model().when(calls_once("Bash", String::leak(input), "The file is made."));
    let block = &page.fences("yaml", "config.yaml")[0].text;
    let head = "name: Mine\nversion: 1.0.0\nschema: v1\n";
    for by_hand in [true, false] {
        let home = Home::with_key(&shop).await;
        home.write(".continue/config.yaml", head);
        if by_hand {
            let block = filled(block, CLAUDE, shop.key.secret.expose());
            home.write(".continue/config.yaml", &format!("{head}{block}"));
        } else {
            home.blance("setup continue --yes").await.good();
        }
        let config = home.path(".continue/config.yaml").display().to_string();
        let ran = home.lines("cn", "cn", &format!("--config '{config}' --auto -p 'Make the file.'")).await;
        assert!(ran.code == 0 && ran.out.contains("The file is made."), "{ran:?}");
        assert_eq!(home.read("work/made.txt"), "halo-42\n", "the tool really ran");
    }
    assert!(shop.paid().len() >= 4);
    shop.is_clean().await;
}

#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn e35_cline_works_with_the_values_of_the_page() {
    let shop = Shop::open().await;
    let page = Page::read(&shop, "coding-tools").await;
    // The page has a list for the window of the extension. Its program for the terminal takes the same four values.
    let part = page.text.split("\n## Cline\n").nth(1).unwrap().split("\n## ").next().unwrap();
    let value = |name: &str| {
        let line = part.lines().find_map(|line| line.split_once(&format!("**{name}:** ")));
        line.unwrap_or_else(|| panic!("no {name} in {part}")).1.trim_matches('`').to_owned()
    };
    let provider = value("API Provider").to_lowercase().replace(' ', "-");
    let home = Home::new(&shop);
    let auth = format!("cline auth -p {provider} -b {} -k {} -m {CLAUDE}", value("Base URL"), shop.key.secret.expose());
    home.lines(&auth, "cline", "").await.good();
    let done = json!({"summary": "The file is made and has the right words.", "verified": true}).to_string();
    shop.model().when(move |ask| {
        let messages = ask.body["messages"].to_string();
        // It is done only when the model says so with a tool.
        Some(if messages.contains("halo-42") {
            blance_testkit::Answer::tool("submit_and_exit", &done)
        } else {
            blance_testkit::Answer::tool("run_commands", &json!({"commands": [COMMAND]}).to_string())
        })
    });
    let ran = home.lines("cline 'Make the file.'", "cline", "").await;
    assert!(ran.code == 0 && ran.out.contains("The file is made"), "{ran:?}");
    assert_eq!(home.read("work/made.txt"), "halo-42\n", "the tool really ran");
    shop.is_clean().await;
}
