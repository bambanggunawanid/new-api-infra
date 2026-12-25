//! One file for each group of commands.

mod account;
mod ask;
mod config;
mod doctor;
mod history;
mod keys;
mod login;
mod models;
mod requests;
mod room;
mod run;
mod setup;
mod shell;
mod tool_key;
mod update;
mod usage;

use crate::app::App;
use crate::args::{History, What};
use crate::fail::Done;

pub async fn run(app: &mut App, what: What) -> Done {
    // `token` is called by other programs, which wait for one line and nothing else.
    let quiet = matches!(
        what,
        What::Token { .. } | What::Completions { .. } | What::Man { .. } | What::Update { .. } | What::Run(_)
    );
    let done = match what {
        What::Login(args) => login::login(app, args).await,
        What::Logout => login::logout(app).await,
        What::Whoami => account::whoami(app).await,
        What::Balance => account::balance(app).await,
        What::Usage(args) => usage::usage(app, &args).await,
        What::Requests(args) => requests::list(app, &args).await,
        What::Request { id } => requests::one(app, id).await,
        What::Models(args) => models::list(app, &args).await,
        What::Prices { model } => models::prices(app, model.as_deref()).await,
        What::Keys { what } => keys::run(app, what).await,
        What::Ask(args) => ask::ask(app, args).await,
        What::Chat(args) => crate::chat::chat(app, args).await,
        What::History { limit, what } => history::run(app, what.unwrap_or(History::List { limit })),
        What::Setup(args) => setup::setup(app, args).await,
        What::Run(args) => run::run(app, args).await,
        What::Token { name } => run::token(app, &name).await,
        What::Config { what } => config::run(app, what),
        What::Update { check } => update::update(app, check).await,
        What::Doctor => doctor::doctor(app).await,
        What::Completions { shell } => shell::completions(app, shell),
        What::Man { folder } => shell::manual(app, folder.as_deref()),
    };
    // After a failure its own words stand last, and nobody waits for them.
    if !quiet && done.is_ok() {
        app.look_for_update().await;
    }
    done
}
