//! Many strangers at once, at the finished program.

use std::process::Stdio;
use std::time::Duration;

use blance_testkit::eventually;
use tokio::process::Command;

use crate::world::{SOON, World};

const STRANGERS: i64 = 5_000;

/// Memory of a process in MB.
fn memory(id: u32) -> u64 {
    let status = std::fs::read_to_string(format!("/proc/{id}/status")).unwrap();
    let line = status.lines().find(|line| line.starts_with("VmRSS")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse::<u64>().unwrap() / 1_024
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn thousands_of_strangers_leave_the_memory_small_and_customers_served() {
    let world = World::chatting().await;
    world.link().await;
    // The bots of this process make room: Telegram allows one poller.
    world.stop.now();
    assert!(world.stop.wait(SOON).await);
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("bot.env");
    let mut settings: String = world.settings(true).iter().map(|(name, value)| format!("{name}={value}\n")).collect();
    settings.push_str(&format!("TEST_BASE_URLS='{{\"telegram\":\"{}\"}}'\n", world.telegram.url()));
    std::fs::write(&file, settings).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_blance-bot"))
        .env_clear()
        .env("BLANCE_SETTINGS", &file)
        .env("BOT_CORE_URLS", world.addresses())
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    world.ask("/help", "Commands").await;
    let before = memory(child.id().unwrap());
    for person in 0..STRANGERS {
        world.telegram.user_says_in(100_000 + person, "en", &"x".repeat(4_000));
    }
    let last = 100_000 + STRANGERS - 1;
    eventually(Duration::from_secs(60), async || !world.telegram.chat(last).is_empty()).await;
    world.ask("/usage", "Last 7 days").await;
    let after = memory(child.id().unwrap());
    child.kill().await.unwrap();
    assert!(after < before + 100, "{before} MB became {after} MB");
}
