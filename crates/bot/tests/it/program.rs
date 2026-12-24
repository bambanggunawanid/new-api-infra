//! The finished program: settings from its file, one line of log for each problem, and an orderly end.

use std::process::Stdio;

use tokio::process::Command;

use crate::world::World;

fn program() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_blance-bot"));
    command.env_clear().stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    command
}

#[tokio::test]
async fn it_says_its_version_without_settings_and_knows_no_other_word() {
    let ended = program().arg("--version").output().await.unwrap();
    let said = String::from_utf8(ended.stdout).unwrap();
    assert_eq!((ended.status.code(), said), (Some(0), format!("blance-bot {}\n", env!("CARGO_PKG_VERSION"))));
    let ended = program().arg("serve").output().await.unwrap();
    assert_eq!(ended.status.code(), Some(64));
}

#[tokio::test]
async fn wrong_settings_are_listed_without_their_values() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("bot.env");
    std::fs::write(&file, "BOT_SERVICE_TOKEN=hunter2\nTG_BOT_TOKEN=hunter2\n").unwrap();
    let ended = program().env("BLANCE_SETTINGS", &file).output().await.unwrap();
    let said = String::from_utf8(ended.stdout).unwrap();
    assert_eq!(ended.status.code(), Some(2));
    for name in ["BOT_SERVICE_TOKEN", "TG_BOT_TOKEN", "BOT_CORE_URLS"] {
        assert!(said.contains(name), "{said}");
    }
    assert!(!said.contains("hunter2"));
    let ended = program().env("BLANCE_SETTINGS", folder.path().join("none")).output().await.unwrap();
    assert!(ended.status.code() == Some(2) && String::from_utf8(ended.stdout).unwrap().contains("cannot be read"));
}

#[tokio::test]
async fn the_program_answers_and_ends_when_it_is_told_to() {
    let world = World::open().await;
    world.link().await;
    // The bots of this process make room: Telegram allows one poller.
    world.stop.now();
    assert!(world.stop.wait(crate::world::SOON).await);
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("bot.env");
    let clock = folder.path().join("clock");
    std::fs::write(&clock, "0").unwrap();
    let mut settings: String = world.settings(false).iter().map(|(name, value)| format!("{name}={value}\n")).collect();
    settings.push_str(&format!(
        "TEST_BASE_URLS='{{\"telegram\":\"{}\"}}'\nTEST_CLOCK_FILE={}\n",
        world.telegram.url(),
        clock.display()
    ));
    std::fs::write(&file, settings).unwrap();
    let mut child = program().env("BLANCE_SETTINGS", &file).env("BOT_CORE_URLS", world.addresses()).spawn().unwrap();
    world.ask("/usage", "Last 7 days").await;
    let id = child.id().unwrap().to_string();
    assert!(Command::new("kill").args(["-TERM", &id]).status().await.unwrap().success());
    let ended = tokio::time::timeout(crate::world::SOON, child.wait()).await.expect("it ends by itself").unwrap();
    assert!(ended.success());
    let mut said = String::new();
    tokio::io::AsyncReadExt::read_to_string(&mut child.stdout.take().unwrap(), &mut said).await.unwrap();
    assert!(said.contains("\"message\":\"running\""), "{said}");
    for secret in [world.telegram.token(), crate::listener::TOKEN, "Rina"] {
        assert!(!said.contains(secret), "{said}");
    }
    world.end().await;
}
