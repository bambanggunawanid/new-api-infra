use blance_client::ask::{Preview, Turn, longest_for};
use blance_money::Micros;
use serde::Serialize;

use crate::app::{App, Payer};
use crate::args::Ask;
use crate::fail::{Done, Failure};
use crate::record::{Record, settle_earlier};
use crate::screen::paint::Ink;
use crate::screen::text::{count, rp, rp_exact};
use crate::talk::{self, Choice, Show, Told};

/// What standard input may hold. The server takes 32 MB with everything around it.
const LARGEST: u64 = 24 * 1024 * 1024;

#[derive(Serialize)]
struct Answered<'a> {
    text: &'a str,
    model: &'a str,
    stop_reason: &'a str,
    usage: Tokens,
    cost_idr_micro: Option<Micros>,
    request_id: Option<String>,
    conversation: Option<&'a str>,
}

#[derive(Serialize)]
struct Tokens {
    input_tokens: u64,
    output_tokens: u64,
}

pub async fn ask(app: &mut App, args: Ask) -> Done {
    let text = question_text(app, &args.prompt).await?;
    if text.is_empty() && args.talk.files.is_empty() {
        return Err(Failure::usage("There is no question.")
            .todo("For example: blance ask \"What does this error mean?\" < build.log"));
    }
    let (mut record, before) = Record::open(app, &args.talk)?;
    let payer = app.payer().await?;
    let choice = talk::choose(app, &payer, args.talk.model.as_deref(), before.model.as_deref()).await?;
    let files = talk::files(&args.talk.files, &choice)?;
    for name in &before.gone {
        app.out.warn(&format!("{name} is not on this computer any more, so the model does not see it again."))?;
    }
    if let Some(conversation) = &before.conversation
        && record.keep
        && !conversation.open_answers().is_empty()
    {
        let id = conversation.id.clone();
        record.close();
        settle_earlier(&payer, &record.history, conversation).await;
        record.resume(&id)?;
    }
    let mut turns = before.turns;
    turns.push(Turn::user(text.clone()).with(files.clone()));
    let mut question = talk::question(&choice, args.talk.system.as_deref(), turns, args.max_tokens);
    if let Some(most) = args.max_cost {
        question.longest = affordable(app, &payer, &choice, &question, most).await?;
    }
    record.ask(&text, &files, &choice.card.id)?;
    let show = match () {
        () if app.out.json => Show::Later,
        () if args.raw => Show::Raw,
        () => Show::on_terminal(app),
    };
    let told = talk::answer(app, &payer, &mut record, &question, show).await?;
    end(app, &record, &choice, &told)
}

/// The words of the command line, then what comes on standard input.
async fn question_text(app: &mut App, words: &[String]) -> Done<String> {
    let mut text = words.join(" ").trim().to_owned();
    if !app.out.term.input {
        let raw = app.piped(LARGEST).await?;
        let piped = String::from_utf8(raw)
            .map_err(|_| Failure::usage("Standard input is not text.").todo("Send a picture or a PDF with --file."))?;
        let piped = piped.trim_end();
        if !piped.is_empty() {
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str(piped);
        }
    }
    Ok(text)
}

/// `--max-cost`: how long the answer may be, so that everything together costs no more.
async fn affordable(
    app: &mut App,
    payer: &Payer,
    choice: &Choice,
    question: &blance_client::ask::Question,
    most: Micros,
) -> Done<u64> {
    if !choice.priced {
        return Err(Failure::usage("--max-cost needs the prices, and they need a sign-in.").todo("Run: blance login"));
    }
    let preview: Preview = payer.models.preview(question, &choice.card).await?;
    let Some(longest) = longest_for(&preview, &choice.card, most) else {
        let what = format!("The question alone costs up to {}, more than {}.", rp_exact(preview.input), rp(most));
        return Err(Failure::new(blance_client::Kind::Money, "over_max_cost", what)
            .todo("Nothing was sent. Allow more, or ask something shorter."));
    };
    if longest < question.longest {
        let line = format!(
            "The answer may have {} tokens at most, so that it costs no more than {}.",
            count(longest),
            rp(most)
        );
        app.out.say_in(Ink::Quiet, &line)?;
    }
    Ok(longest)
}

fn end(app: &mut App, record: &Record, choice: &Choice, told: &Told) -> Done {
    if app.out.json && (told.failure.is_none() || !told.text.is_empty()) {
        app.out.as_json(&Answered {
            text: &told.text,
            model: &told.model,
            stop_reason: &told.stop,
            usage: Tokens { input_tokens: told.input_tokens, output_tokens: told.output_tokens },
            cost_idr_micro: told.cost,
            request_id: told.request.map(|id| id.to_string()),
            conversation: record.id(),
        })?;
    }
    if let Some(failure) = &told.failure {
        return Err(broken(app, record, told, failure));
    }
    notes(app, record, told)?;
    if app.out.term.error {
        let mut line = String::new();
        if choice.by_itself {
            line.push_str(&format!("{}, ", told.model));
        }
        line.push_str(&format!("{} in, {} out", count(told.input_tokens), count(told.output_tokens)));
        match told.cost {
            Some(cost) => line.push_str(&format!(", {}", rp_exact(cost))),
            None if app.verbose => line.push_str(", cost not known yet"),
            None => {}
        }
        if app.verbose
            && let Some(request) = told.request
        {
            line.push_str(&format!(", {request}"));
        }
        app.out.say_in(Ink::Quiet, &format!("\n{line}"))?;
    }
    Ok(())
}

/// Why an answer is shorter than expected.
fn notes(app: &mut App, record: &Record, told: &Told) -> Done {
    match told.stop.as_str() {
        "max_tokens" => {
            let why = match told.lowered_to {
                Some(most) => format!(
                    "The answer stops at {} tokens, because the credit or the cap does not cover more.",
                    count(most)
                ),
                None => "The answer has reached the longest length that was allowed.".to_owned(),
            };
            app.out.warn(&why)?;
            if record.id().is_some() {
                app.out.say("Go on: blance ask -c \"continue\"")?;
            }
            Ok(())
        }
        "refusal" => app.out.warn("The model declined to go on."),
        _ => Ok(()),
    }
}

/// An answer that did not come to its end: what happened, what it cost, how to go on.
fn broken(app: &mut App, record: &Record, told: &Told, failure: &Failure) -> Failure {
    let mut failure = failure.clone();
    if failure.is_silent() {
        // Ctrl+C. The person knows what happened, but not what it cost.
        let _ = app.out.warn(&format!("Stopped {}. {}", told.after(), told.paid()));
        return failure;
    }
    if told.cost != Some(Micros::ZERO) || !told.text.is_empty() {
        // The reason stays between the two.
        let begun = format!("The answer was cut off {}.", told.after());
        failure.what = format!("{} {}", failure.what.replacen("The answer was cut off.", &begun, 1), told.paid());
        if record.id().is_some() && !told.text.is_empty() {
            failure.todo = Some("Go on: blance ask -c \"continue\"".to_owned());
        }
    }
    failure
}
