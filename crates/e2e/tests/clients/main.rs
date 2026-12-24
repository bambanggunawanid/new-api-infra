//! The programs of others against our server: the four SDKs, Claude Code, Codex and other coding tools, with a stand-in for the makers of the
//! models. Whatever needs those programs is marked with [`common::REAL`]: `crates/e2e/clients/run.sh` installs them and runs
//! everything here. The rest needs nothing but our own programs and runs with `cargo xtask e2e`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test ends with the reason")]

mod claude;
mod codex;
mod common;
mod docs;
mod errors;
mod honest;
mod screen;
mod sdks;
mod setup;
mod tools;
mod wire;

/// `crates/e2e/clients/run.sh --serve`: the server and the stand-in for a person who wants to try another tool.
#[tokio::test]
#[ignore = "waits for a person: crates/e2e/clients/run.sh --serve"]
async fn the_server_stays_until_the_file_is_gone() {
    let Some(file) = std::env::var_os("BLANCE_SERVE_UNTIL") else { return };
    let shop = common::Shop::open().await;
    let said = format!(
        "ANTHROPIC_BASE_URL={0}\nOPENAI_BASE_URL={0}/v1\nKEY={1}\nSITE={2}\n",
        shop.front.url(),
        shop.key.secret.expose(),
        shop.stack.site
    );
    std::fs::write(&file, said).unwrap();
    // The runner ends every test after five minutes, and then nobody would see the list.
    let end = std::time::Instant::now() + std::time::Duration::from_secs(240);
    while std::path::Path::new(&file).exists() && std::time::Instant::now() < end {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    for one in shop.front.seen() {
        println!("{} {} -> {:?}\n  {}", one.method, one.path, one.status, String::from_utf8_lossy(&one.body));
    }
}
