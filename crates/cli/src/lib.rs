//! The command line program `blance`: the account, one question, conversations, and the set-up of coding tools.
//!
//! Three rules hold for every command. What a program could want to read goes to standard output, everything said to a
//! person goes to standard error. Every amount and state stands there as text; pictures and colours only add to it. A
//! failure has two lines, what happened and what to do, and an exit code that a script can use.

mod app;
mod args;
mod chat;
mod cmd;
mod complete;
mod fail;
mod help;
mod known;
mod record;
mod screen;
mod talk;
mod todo;
mod typing;
mod world;

pub use args::command;
pub use complete::answer_the_shell;
pub use screen::term::{Term, look_at_terminal};
pub use world::{Input, World};

use std::ffi::OsString;

use clap::error::ErrorKind;

use app::App;
use args::Args;
use fail::Failure;

/// Runs the program with these arguments, the first one being its name. Gives the exit code.
pub async fn run(args: Vec<OsString>, mut world: World) -> u8 {
    // Decided here, because help and wrong arguments are told before any setting is read.
    if args.iter().any(|arg| arg == "--no-color") || world.vars.get("NO_COLOR").is_some() {
        world.term.depth = blance_tiles::cells::Depth::Plain;
    }
    let json = args.iter().any(|arg| arg == "--json");
    let parsed = match Args::read(args) {
        Ok(parsed) => parsed,
        Err(error) => return before_start(world, &error, json),
    };
    let mut app = match App::new(world, &parsed.all) {
        Ok(app) => app,
        Err(boxed) => {
            let (failure, mut out) = *boxed;
            return failure.tell(&mut out, false);
        }
    };
    let result = match parsed.what {
        Some(what) => cmd::run(&mut app, what).await,
        None => app.out.raw(&help::overview(app.out.colours(), app.out.term.width, false)),
    };
    match result {
        Ok(()) => 0,
        Err(failure) => failure.tell(&mut app.out, app.verbose),
    }
}

/// Help, the version and wrong arguments. The parser has written the text already.
fn before_start(world: World, error: &clap::Error, json: bool) -> u8 {
    let mut out = screen::out::Out::new(world.stdout, world.stderr, &world.term, json, false);
    let wrong = error.use_stderr();
    let written = match error.kind() {
        ErrorKind::DisplayHelp if help::is_overview(error) => {
            out.raw(&help::overview(out.colours(), out.term.width, true))
        }
        _ if wrong && json => {
            let text = error.to_string();
            let line = text.lines().next().unwrap_or_default().trim_start_matches("error: ").to_owned();
            return Failure::usage(line).tell(&mut out, false);
        }
        _ if wrong => out.wrong_arguments(&error.render().to_string()),
        _ => out.raw(&error.render().to_string()),
    };
    match written {
        Ok(()) if wrong => 2,
        Ok(()) => 0,
        Err(failure) => failure.exit,
    }
}
