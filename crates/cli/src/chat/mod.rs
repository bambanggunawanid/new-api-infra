//! Talking with a model: a full screen, or line by line.

mod keys;
mod laid;
mod overlay;
mod plain;
mod run;
mod state;
#[cfg(test)]
mod tests;
mod view;

use crate::app::App;
use crate::args::Chat as Args;
use crate::fail::{Done, Failure};
use crate::record::{Before, Record, settle_earlier};
use crate::talk;

pub async fn chat(app: &mut App, args: Args) -> Done {
    if app.out.json {
        return Err(Failure::usage("A chat has no JSON form.").todo("For programs: blance ask --json"));
    }
    let (mut record, mut before) = Record::open(app, &args.talk)?;
    let payer = app.payer().await?;
    let choice = talk::choose(app, &payer, args.talk.model.as_deref(), before.model.as_deref()).await?;
    let files = talk::files(&args.talk.files, &choice)?;
    if let Some(conversation) = &before.conversation
        && record.keep
        && !conversation.open_answers().is_empty()
    {
        let id = conversation.id.clone();
        record.close();
        settle_earlier(&payer, &record.history, conversation).await;
        before = record.resume(&id)?;
    }
    // Between two answers other windows may use the conversation, too.
    record.rest();
    let start = Start { payer, choice, files, record, before, system: args.talk.system };
    let term = &app.out.term;
    if args.plain || term.dumb || !term.input || !term.output || !term.signs {
        plain::run(app, start).await
    } else {
        run::run(app, start).await
    }
}

/// Everything a chat begins with.
struct Start {
    payer: crate::app::Payer,
    choice: talk::Choice,
    files: Vec<blance_client::attach::Attachment>,
    record: Record,
    before: Before,
    system: Option<String>,
}
