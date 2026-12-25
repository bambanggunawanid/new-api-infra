//! One program that plays the others on a test machine, chosen by the name it was started with: `blance-server` with a real
//! SQLite file, `blance-bot`, `model-maker` behind the real server, and `cloudflared`, which also plays Cloudflare and the
//! customers behind it. In front of a test build of the real server it is `wrap.rs`.
//!
//! What a release does wrong is written into its image as `LIVE_MOOD`.

mod commands;
mod front;
mod load;
mod maker;
mod serve;
mod store;
mod wrap;

use std::path::Path;

pub type Failure = Box<dyn std::error::Error + Send + Sync>;

#[tokio::main]
async fn main() -> Result<(), Failure> {
    let mut args = std::env::args();
    let name = args.next().unwrap_or_default();
    let name = Path::new(&name).file_name().unwrap_or_default().to_string_lossy().into_owned();
    let args: Vec<String> = args.collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if let Some(real) = wrap::real(&name) {
        return wrap::run(&name, &real, &args).await;
    }
    match (name.as_str(), args.as_slice()) {
        (_, ["pass", at, to]) => front::pass(at, to).await?,
        (_, ["--version"]) => println!("{name} 0.0.0-live"),
        ("cloudflared", ["tunnel", "--no-autoupdate", "run"]) => front::run().await?,
        ("cloudflared", ["tunnel", "--metrics", _, "ready"]) => front::ready().await?,
        ("cloudflared", ["load", workers, streams, seconds]) => {
            load::run(workers.parse()?, streams.parse()?, seconds.parse()?).await?;
        }
        ("model-maker", [at]) => maker::run(at).await?,
        ("blance-bot", _) => serve::until_told().await?,
        ("blance-server", ["serve"]) => serve::run().await?,
        ("blance-server", args) => commands::run(args).await?,
        _ => return Err(format!("{name} does not know {args:?}").into()),
    }
    Ok(())
}

/// A variable that Compose sets.
pub fn var(name: &str) -> Result<String, Failure> {
    std::env::var(name).map_err(|_| format!("{name} is missing").into())
}

/// What is wrong with this release: empty, or one of the words in `serve.rs` and `commands.rs`.
pub fn mood() -> String {
    std::env::var("LIVE_MOOD").unwrap_or_default()
}
