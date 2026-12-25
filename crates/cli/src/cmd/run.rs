use std::process::Command;

use blance_client::setup::{Launch, Tool, launch, program_to_start};

use super::setup::{facts, key_for, tool};
use crate::app::App;
use crate::args::Run;
use crate::fail::{Done, Failure};

/// Starts a tool in our place. Its exit code is ours.
pub async fn run(app: &mut App, args: Run) -> Done {
    let able = || Tool::ALL.into_iter().filter(|tool| tool.can_start());
    let tool = tool(&args.tool, &able().collect::<Vec<_>>())?;
    // Before anything else: a sign-in does not help when the tool is not there.
    program_to_start(tool, &app.vars).map_err(|error| {
        let failure = Failure::from(error);
        if tool.can_start() {
            return failure;
        }
        let names: Vec<&str> = able().map(Tool::id).collect();
        failure.todo(format!("These can: {}\nTo set it up: blance setup {}", names.join(", "), tool.id()))
    })?;
    let payer = app.payer().await?;
    let site = app.site().await?;
    app.same_address(&site).await?;
    let key = key_for(app, tool.id()).await?.ok_or(blance_client::Error::NotSignedIn)?;
    let facts = facts(app, &payer, &site, args.model, key).await?;
    let start = launch(tool, &facts, &app.vars, &app.places)?;
    let mut command = Command::new(&start.program);
    command.args(&start.args).args(&args.args);
    for (name, value) in &start.variables {
        command.env(name, value.expose());
    }
    let error = become_it(command)?;
    Err(Failure::failed("not_started", format!("{} cannot be started: {}.", tool.name(), describe(&start, &error))))
}

fn describe(start: &Launch, error: &std::io::Error) -> String {
    format!("{} ({})", start.program.display(), blance_client::one_line(&error.to_string()))
}

/// The tool takes our place, with our terminal and our process id. It comes back only when that did not work.
#[cfg(unix)]
fn become_it(mut command: Command) -> Done<std::io::Error> {
    Ok(std::os::unix::process::CommandExt::exec(&mut command))
}

/// Windows cannot do that, so we wait and hand on the exit code.
#[cfg(not(unix))]
fn become_it(mut command: Command) -> Done<std::io::Error> {
    match command.status() {
        Ok(status) => Err(Failure::silent(status.code().and_then(|code| u8::try_from(code).ok()).unwrap_or(1))),
        Err(error) => Ok(error),
    }
}

/// `blance token claude-code`: one line and nothing else, without asking any server. Other programs call this.
pub async fn token(app: &mut App, name: &str) -> Done {
    let known = Tool::parse(name).map(|tool| tool.id().to_owned());
    let own = known.is_none();
    let name = known.unwrap_or_else(|| name.to_owned());
    if own {
        let site = app.origin()?;
        let names = app.stored(move |c| c.tools(&site)).await?;
        if !names.contains(&name) {
            return Err(Failure::usage(format!("There is no tool \"{}\".", blance_client::one_line(&name)))
                .todo("See them all: blance setup"));
        }
    }
    let key = key_for(app, &name).await?.ok_or(blance_client::Error::NotSignedIn)?;
    if app.out.json {
        return app.out.as_json(&serde_json::json!({"tool": name, "key": key.expose()}));
    }
    app.out.line(key.expose())
}
