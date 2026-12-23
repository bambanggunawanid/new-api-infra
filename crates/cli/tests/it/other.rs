//! History, settings, doctor, help, completions, manual, and the start of the finished program.

use std::process::{Command, Stdio};

use insta::assert_snapshot;

use crate::house::{House, Person, files_below};

async fn with_talks(house: &House) -> Person {
    let person = Person::signed_in(house);
    person.run("ask Cara hemat?").await.good();
    person.clock.advance(std::time::Duration::from_secs(60));
    person.run("ask Apa itu cache?").await.good();
    person
}

#[tokio::test]
async fn conversations_are_listed_shown_found_exported_and_deleted() {
    let house = House::new().await;
    let mut person = with_talks(&house).await;
    let list = person.run("history").await.good();
    let lines: Vec<&str> = list.lines().collect();
    assert!(lines[1].contains("today 16:55  Apa itu cache?  claude-haiku-5-5  Rp 6"), "{list}");
    let id = lines[2].split_whitespace().next().unwrap().to_owned();
    let shown = person.run(&format!("history show {id}")).await.good();
    assert!(shown.starts_with("# Cara hemat?\n") && shown.contains("Rp 16.300"), "{shown}");
    let found = person.run("history search PROMPT caching").await.good();
    assert_eq!(found.lines().count(), 3, "{found}");
    let none = person.run("history search nothing-like-it").await;
    assert_eq!((none.code, none.err.as_str()), (0, "No conversation has the words \"nothing-like-it\".\n"));
    assert_eq!(person.run("history -n 1").await.good().lines().count(), 2);
    let file = person.home("talk.json");
    let export = person.run_words(&["history", "export", &id, "-o", file.to_str().unwrap()]).await;
    export.good();
    assert!(std::fs::read_to_string(&file).unwrap().contains("blance-conversation-1"));
    let again = person.run_words(&["history", "export", &id, "-o", file.to_str().unwrap()]).await;
    assert_eq!(again.code, 2, "a file is not replaced without asking");
    let all = person.home("all.zip");
    person.run_words(&["history", "export", "-o", all.to_str().unwrap()]).await.good();
    assert!(std::fs::metadata(&all).unwrap().len() > 200);
    assert_eq!(person.run(&format!("history delete {id}")).await.code, 2, "asks first");
    person.run(&format!("history delete {id} -y")).await.good();
    assert_eq!(person.run("history").await.good().lines().count(), 2);
    person.term.input = true;
    person.typed = "yes\n".into();
    assert!(person.run("history clear").await.err.ends_with("Deleted 1 conversation.\n"));
    assert_eq!(person.run("history").await.err, "There is no conversation yet. Start one: blance chat\n");
}

#[tokio::test]
async fn a_conversation_on_a_terminal_is_laid_out() {
    let house = House::new().await;
    let person = with_talks(&house).await.at_terminal(60).plain();
    let id = person.run("history --json").await.json()["data"][1]["id"].as_str().unwrap().to_owned();
    assert_snapshot!(person.run(&format!("history show {id}")).await.good());
}

#[tokio::test]
async fn settings_are_shown_changed_and_checked() {
    let house = House::new().await;
    let person = Person::new(&house);
    assert_eq!(person.run("config set model claude-opus-5-6").await.err, "model is now claude-opus-5-6.\n");
    assert_eq!(person.run("config get model").await.good(), "claude-opus-5-6\n");
    assert_eq!(person.run("config set theme pink").await.code, 2);
    assert_eq!(person.run("config set colour blue").await.code, 2);
    assert_snapshot!(person.run("config").await.good());
    assert!(person.run("config path").await.good().ends_with(".config/blance/config.toml\n"));
    std::fs::write(person.home(".config/blance/config.toml"), "model = \n").unwrap();
    let ran = person.run("balance").await;
    assert_eq!(ran.code, 1);
    assert!(ran.err.starts_with("Error: ~/.config/blance/config.toml has a mistake in line 1"), "{ran:?}");
}

#[tokio::test]
async fn doctor_says_what_is_wrong_and_what_helps() {
    let house = House::new().await;
    let person = Person::signed_in(&house);
    let ran = person.run("doctor").await;
    let out = ran.out.replace(&house.stand.port.to_string(), "PORT");
    assert_snapshot!(out);
    assert_eq!((ran.code, ran.err.as_str()), (0, "Everything works.\n"));
    person.clock.advance(std::time::Duration::from_secs(3600));
    let late = person.run("doctor").await;
    assert_eq!(late.code, 1);
    assert!(late.out.contains("problem  Clock: 60 minutes away from the time of the server"), "{late:?}");
    let stranger = Person::new(&house).run("doctor --json").await;
    let told: serde_json::Value = serde_json::from_str(&stranger.out).unwrap();
    assert_eq!((stranger.code, told["ok"].as_bool()), (1, Some(false)));
    house.stand.on("GET /.well-known/blance.json", |_| crate::common::text(200, "text/html", "<title>Hotel</title>"));
    assert!(person.run("doctor").await.out.contains("problem  Site: "));
}

#[tokio::test]
async fn no_color_holds_for_help_and_wrong_words_too() {
    let house = House::new().await;
    for words in ["--help", "", "ask --help", "balanse", "balance"] {
        let ran = Person::new(&house).at_terminal(80).plain().run(words).await;
        assert!(!ran.out.contains('\u{1b}') && !ran.err.contains('\u{1b}'), "{words:?}: {ran:?}");
    }
}

#[tokio::test]
async fn help_and_wrong_words() {
    let house = House::new().await;
    let person = Person::new(&house);
    let help = person.run("--help").await.good();
    assert_eq!(help, person.run("help").await.good());
    assert_snapshot!("help", help);
    let short = person.run("").await.good();
    assert!(
        short.contains("  ask  ") && !short.contains("NO_COLOR"),
        "without a command: the commands, and where more is"
    );
    assert!(short.ends_with("Options, variables and exit codes: blance --help\n"), "{short}");
    let ask = person.run("ask --help").await.good();
    assert!(ask.contains("--max-cost <Rp>") && !ask.contains("Ask AI models, and see"), "{ask}");
    let wrong = person.run("balanse").await;
    assert_eq!(wrong.code, 2);
    assert!(
        wrong.err.starts_with("Error: unrecognized subcommand 'balanse'") && wrong.err.contains("balance"),
        "{wrong:?}"
    );
    let told: serde_json::Value = serde_json::from_str(&person.run("--json balanse").await.err).unwrap();
    assert_eq!(told["error"]["exit_code"], 2);
    assert_eq!(person.run("--version").await.good(), format!("blance {}\n", env!("CARGO_PKG_VERSION")));
}

#[tokio::test]
async fn no_text_breaks_the_rules_for_words() {
    let house = House::new().await;
    let person = Person::new(&house);
    person.run("man --folder pages-of-this-test").await;
    let folder = std::path::Path::new("pages-of-this-test");
    let pages = files_below(folder);
    let mut all = String::new();
    for page in &pages {
        all.push_str(&std::fs::read_to_string(folder.join(page)).unwrap());
    }
    std::fs::remove_dir_all(folder).unwrap();
    assert!(
        all.contains(".SH VARIABLES AND EXIT CODES\n.nf\n") && all.contains("\n.fi\n.SH VERSION"),
        "lists stay lists"
    );
    assert!(pages.len() > 35 && pages.contains(&"blance-keys-create.1".to_owned()), "{pages:?}");
    // PAR-347 and PAR-351: no loud words, and one word for one thing.
    for word in ["simply", "seamless", "powerful", "budget", "quota", "wallet", "!\n"] {
        assert!(!all.contains(word), "{word}");
    }
}

/// The finished program with its own streams.
fn finished(person: &Person) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_blance"));
    command.env_clear().envs(person.vars.iter().map(|(k, v)| (k, v))).env("NO_PROXY", "*");
    if let Ok(file) = std::env::var("LLVM_PROFILE_FILE") {
        command.env("LLVM_PROFILE_FILE", file);
    }
    command
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_closed_pipe_ends_quietly() {
    let house = House::new().await;
    let person = crate::terminal::person(&house);
    let mut child = finished(&person)
        .args(["ask", "hi"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let end = tokio::task::spawn_blocking(move || child.wait_with_output().unwrap()).await.unwrap();
    assert_eq!((end.status.code(), String::from_utf8(end.stderr).unwrap()), (Some(0), String::new()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_shell_completes_commands_models_and_keys_without_a_server() {
    let house = House::new().await;
    let person = crate::terminal::person(&house);
    let folder = person.places().state;
    std::fs::create_dir_all(&folder).unwrap();
    let run = |words: &[&str]| {
        let out = finished(&person).args(words).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let (person_words, words) = (["models", "keys"], ["completions", "bash"]);
    for word in person_words {
        run(&[word]);
    }
    assert!(run(&words).contains("COMPLETE"));
    let asked = house.stand.seen("GET /api/v1/models").len();
    let next = |words: &[&str]| {
        let index = (words.len() - 1).to_string();
        let out = finished(&person)
            .envs([
                ("COMPLETE", "bash"),
                ("_CLAP_COMPLETE_INDEX", &index),
                ("_CLAP_IFS", "\n"),
                ("_CLAP_COMPLETE_COMP_TYPE", "9"),
                ("_CLAP_COMPLETE_SPACE", "false"),
            ])
            .arg("--")
            .args(words)
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    assert!(next(&["blance", "bal"]).contains("balance"));
    assert!(next(&["blance", "ask", "-m", "claude-o"]).contains("claude-opus-5-6"));
    assert!(next(&["blance", "keys", "pause", "bat"]).contains("batch-import"));
    assert!(next(&["blance", "setup", "cla"]).contains("claude-code"));
    assert_eq!(house.stand.seen("GET /api/v1/models").len(), asked);
}
