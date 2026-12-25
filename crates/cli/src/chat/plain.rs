//! Line by line: for screen readers, slow connections, logs, and terminals that can do no more.

use blance_client::ask::Turn;
use blance_money::Micros;

use super::Start;
use super::keys::{Command, command};
use crate::app::App;
use crate::fail::{Done, STOPPED};
use crate::screen::paint::Ink;
use crate::screen::text::{count, rp, rp_exact};
use crate::talk::{self, Show};

const HELP: &str = "/model ID, /file PATH, /new, /cost, /quit
Pasted lines are one question. When you type several lines, end each but the last with \\";

pub async fn run(app: &mut App, start: Start) -> Done {
    let Start { payer, mut choice, mut files, mut record, mut before, system } = start;
    let mut turns = std::mem::take(&mut before.turns);
    let mut spent = before.conversation.as_ref().map_or(Micros::ZERO, blance_client::history::Conversation::cost);
    app.out.say(&format!(
        "{}. Write a question and press Enter. /help shows the commands, /quit ends.",
        choice.card.name
    ))?;
    loop {
        if app.out.term.input {
            app.out.prompt("\nYou: ")?;
        }
        let line = match typed(app).await {
            Ok(line) => line,
            // Ctrl+C. The terminal has shown nothing of it.
            Err(failure) => {
                app.out.prompt("\n")?;
                farewell(app, record.id(), spent)?;
                return Err(failure);
            }
        };
        let Some(line) = line else { break };
        let text = line.trim().to_owned();
        if text.is_empty() {
            continue;
        }
        if let Some(command) = command(&text) {
            match command {
                Command::Quit => break,
                Command::Help => app.out.say(HELP)?,
                Command::Cost => app.out.say(&format!("This chat has cost {} so far.", rp_exact(spent)))?,
                Command::New => {
                    record.close();
                    (turns, spent) = (Vec::new(), Micros::ZERO);
                    app.out.say("A new conversation.")?;
                }
                Command::Model(Some(id)) => {
                    match talk::choose(app, &payer, Some(&id), None).await {
                        Ok(new) => {
                            choice = new;
                            app.out.say(&format!("The next answer comes from {}.", choice.card.id))?;
                        }
                        Err(failure) => {
                            failure.tell(&mut app.out, false);
                        }
                    };
                }
                Command::Model(None) => app.out.say(&format!("{}. Another one: /model ID", choice.card.id))?,
                Command::File(None) => app.out.say("Name a file: /file PATH")?,
                Command::File(Some(path)) => match talk::files(&[&path], &choice) {
                    Ok(new) => {
                        files.extend(new);
                        app.out.say(&format!("{} goes with the next question.", path.display()))?;
                    }
                    Err(failure) => {
                        failure.tell(&mut app.out, false);
                    }
                },
                Command::History | Command::Again | Command::Edit | Command::Save(_) => {
                    app.out.say("This works only in the full screen.")?;
                }
                Command::Unknown(name) => app.out.say(&format!("There is no command {name}. See them all: /help"))?,
            }
            continue;
        }
        let sent = std::mem::take(&mut files);
        turns.push(Turn::user(text.clone()).with(sent.clone()));
        let question = talk::question(&choice, system.as_deref(), turns.clone(), None);
        record.ask(&text, &sent, &choice.card.id)?;
        app.out.say(&format!("{}:", choice.card.name))?;
        let told = talk::answer(app, &payer, &mut record, &question, Show::Raw).await?;
        spent += told.cost.unwrap_or(Micros::ZERO);
        match &told.failure {
            Some(failure) if failure.exit == STOPPED => {
                app.out.say(&format!("Stopped {}. {}", told.after(), told.paid()))?;
            }
            Some(failure) => {
                failure.tell(&mut app.out, false);
                if told.cost != Some(Micros::ZERO) {
                    app.out.say(&told.paid())?;
                }
            }
            None => {
                let mut line = format!("{} in, {} out", count(told.input_tokens), count(told.output_tokens));
                if let Some(cost) = told.cost {
                    line.push_str(&format!(", {}", rp_exact(cost)));
                }
                if let Some(balance) = told.receipt.as_ref().and_then(|r| r.balance_idr_micro) {
                    line.push_str(&format!(". {} left", rp(balance)));
                }
                app.out.say_in(Ink::Quiet, &line)?;
            }
        }
        if told.text.is_empty() {
            turns.pop();
            record.back();
        } else {
            turns.push(Turn::assistant(told.text));
        }
    }
    farewell(app, record.id(), spent)
}

/// One question. A line that ends with `\\` goes on in the next one.
async fn typed(app: &mut App) -> Done<Option<String>> {
    let Some(mut text) = app.typed().await? else { return Ok(None) };
    while let Some(so_far) = text.strip_suffix('\\') {
        let so_far = so_far.to_owned();
        if app.out.term.input {
            app.out.prompt("  … ")?;
        }
        let next = app.typed().await?.unwrap_or_default();
        text = format!("{so_far}\n{next}");
    }
    Ok(Some(text))
}

/// What it cost, and how to go on.
pub fn farewell(app: &mut App, id: Option<&str>, spent: Micros) -> Done {
    let Some(id) = id else { return Ok(()) };
    app.out.say(&format!("This chat has cost {}. Go on with it:", rp_exact(spent)))?;
    app.out.copy(&format!("blance chat --resume {id}"))
}
