use std::fs::File;
use std::path::{Path, PathBuf};

use blance_client::files::write_private;
use blance_client::history::{Conversation, Said, export_all, to_json, to_markdown};
use blance_markdown::parse;
use serde::Serialize;

use crate::app::App;
use crate::args::History as What;
use crate::fail::{Done, Failure};
use crate::screen::markdown::paint_line;
use crate::screen::paint::Ink;
use crate::screen::table::{Cell, Column, Table};
use crate::screen::text::{plural, rp, rp_exact};

/// Hits of a search that are shown.
const MOST_HITS: usize = 50;

#[derive(Serialize)]
struct Listed {
    id: String,
    title: String,
    model: String,
    changed_at: String,
    cost_idr_micro: blance_money::Micros,
    questions: usize,
}

pub fn run(app: &mut App, what: What) -> Done {
    match what {
        What::List { limit } => list(app, limit),
        What::Show { id } => show(app, &id),
        What::Search { words } => search(app, &words.join(" ")),
        What::Export { id, output } => export(app, id.as_deref(), output),
        What::Delete { id } => delete(app, &id),
        What::Clear => clear(app),
    }
}

fn list(app: &mut App, limit: usize) -> Done {
    let heads = app.history().list()?;
    if app.out.json {
        let data: Vec<Listed> = heads
            .into_iter()
            .take(limit)
            .map(|head| Listed {
                id: head.id,
                title: head.meta.title,
                model: head.meta.model,
                changed_at: head.changed_at.rfc3339(),
                cost_idr_micro: head.cost,
                questions: head.questions,
            })
            .collect();
        return app.out.as_json(&serde_json::json!({ "data": data }));
    }
    if heads.is_empty() {
        return app.out.say("There is no conversation yet. Start one: blance chat");
    }
    let when = app.local_when();
    let mut table = Table::new(vec![
        Column::new("ID"),
        Column::new("CHANGED").leave_out(1),
        Column::new("TITLE").flexible(),
        Column::new("MODEL").leave_out(3),
        Column::new("COST").right().leave_out(2),
    ]);
    let all = heads.len();
    for head in heads.into_iter().take(limit) {
        table.row(vec![
            Cell::new(head.id),
            Cell::new(when.moment(head.changed_at)),
            Cell::new(head.meta.title),
            Cell::new(head.meta.model).ink(Ink::Quiet),
            Cell::new(rp(head.cost)),
        ]);
    }
    app.out.table(&table)?;
    if all > limit {
        app.out.say_in(
            Ink::Quiet,
            &format!("{} in all. More: blance history -n {all}", plural(all as u64, "conversation", "conversations")),
        )?;
    }
    Ok(())
}

fn read(app: &App, start: &str) -> Done<Conversation> {
    if start.is_empty() {
        return Err(Failure::usage("Name a conversation by its id.").todo("See them all: blance history"));
    }
    let history = app.history();
    Ok(history.read(&history.find(start)?)?)
}

fn show(app: &mut App, start: &str) -> Done {
    let conversation = read(app, start)?;
    if app.out.json {
        return app.out.raw(&(to_json(&conversation).trim_end().to_owned() + "\n"));
    }
    let when = app.local_when();
    let Some(width) = app.out.width() else {
        // Into a file or a program: the text as it was written.
        return app.out.raw(&to_markdown(&conversation, &when.zone));
    };
    let paint = app.out.paint;
    app.out.line(&paint.ink(Ink::Strong, &conversation.meta.title))?;
    for message in conversation.branch(None) {
        app.out.line("")?;
        let time = when.moment(message.at);
        let head = match &message.said {
            Said::Question { .. } => format!("{}  {}", paint.ink(Ink::Copy, "You"), paint.ink(Ink::Quiet, &time)),
            Said::Answer { model, end, .. } => {
                let cost = end.as_ref().and_then(|end| end.cost).map(|cost| format!("  {}", rp_exact(cost)));
                format!(
                    "{}  {}",
                    paint.ink(Ink::Strong, model),
                    paint.ink(Ink::Quiet, &format!("{time}{}", cost.unwrap_or_default()))
                )
            }
        };
        app.out.line(&head)?;
        if let Said::Question { files } = &message.said {
            for file in files {
                app.out.line(&paint.ink(Ink::Quiet, &format!("[{}]", file.name)))?;
            }
        }
        let laid = blance_markdown::lines(&parse(&message.text).blocks, width.min(100));
        let lines: Vec<String> = laid.iter().map(|line| paint_line(line, paint)).collect();
        app.out.lines(&lines)?;
    }
    Ok(())
}

fn search(app: &mut App, words: &str) -> Done {
    if words.trim().is_empty() {
        return Err(Failure::usage("Which words?").todo("For example: blance history search \"cache\""));
    }
    let hits = app.history().search(words, MOST_HITS)?;
    if app.out.json {
        let data: Vec<_> = hits
            .iter()
            .map(|hit| serde_json::json!({"conversation": hit.conversation, "title": hit.title, "message": hit.message, "around": hit.around}))
            .collect();
        return app.out.as_json(&serde_json::json!({ "data": data }));
    }
    if hits.is_empty() {
        return app.out.say(&format!("No conversation has the words \"{}\".", blance_client::one_line(words)));
    }
    let mut table = Table::new(vec![
        Column::new("ID"),
        Column::new("TITLE").flexible().leave_out(1),
        Column::new("TEXT").flexible(),
    ]);
    for hit in hits {
        table.row(vec![Cell::new(hit.conversation), Cell::new(hit.title).ink(Ink::Quiet), Cell::new(hit.around)]);
    }
    app.out.table(&table)
}

fn export(app: &mut App, start: Option<&str>, output: Option<PathBuf>) -> Done {
    let zone = app.local_when().zone;
    let ending = |path: &Path| path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let trouble = |path: &Path, error: &std::io::Error| {
        Failure::failed(
            "file",
            format!("{} cannot be written: {}.", path.display(), blance_client::one_line(&error.to_string())),
        )
    };
    let Some(start) = start else {
        let path = output.unwrap_or_else(|| PathBuf::from("blance-conversations.zip"));
        if ending(&path) != "zip" {
            return Err(Failure::usage("All conversations go into a ZIP file.")
                .todo("For example: blance history export -o conversations.zip"));
        }
        if path.exists() && !app.confirm(&format!("{} is there already. Replace it?", path.display()))? {
            return app.out.say("Nothing was written.");
        }
        let file = File::create(&path).map_err(|e| trouble(&path, &e))?;
        let number = export_all(&app.history(), &zone, file)?;
        if app.out.json {
            let file = path.display().to_string();
            return app.out.as_json(&serde_json::json!({"file": file, "conversations": number}));
        }
        let words = plural(number as u64, "conversation", "conversations");
        return app.out.say(&format!("Wrote {words} to {}.", path.display()));
    };
    let conversation = read(app, start)?;
    let json = app.out.json || output.as_deref().is_some_and(|path| ending(path) == "json");
    let text = if json { to_json(&conversation) } else { to_markdown(&conversation, &zone) };
    let Some(path) = output else { return app.out.raw(&(text.trim_end().to_owned() + "\n")) };
    if path.exists() && !app.confirm(&format!("{} is there already. Replace it?", path.display()))? {
        return app.out.say("Nothing was written.");
    }
    write_private(&path, text.as_bytes()).map_err(|e| trouble(&path, &e))?;
    if app.out.json {
        let file = path.display().to_string();
        return app.out.as_json(&serde_json::json!({"file": file, "conversations": 1}));
    }
    app.out.say(&format!("Wrote {}.", path.display()))
}

fn delete(app: &mut App, start: &str) -> Done {
    let conversation = read(app, start)?;
    if !app.confirm(&format!("Delete \"{}\"? It cannot be brought back.", conversation.meta.title))? {
        return app.out.say("Nothing was deleted.");
    }
    app.history().delete(&conversation.id)?;
    if app.out.json {
        return app.out.as_json(&serde_json::json!({"deleted": conversation.id}));
    }
    app.out.say(&format!("Deleted {}.", conversation.id))
}

fn clear(app: &mut App) -> Done {
    let number = app.history().list()?.len() as u64;
    if number == 0 && !app.out.json {
        return app.out.say("There is no conversation.");
    }
    let all = plural(number, "conversation", "conversations");
    if !app.confirm(&format!("Delete {all}, those of the desktop app too? They cannot be brought back."))? {
        return app.out.say("Nothing was deleted.");
    }
    let stayed = app.history().delete_all()?;
    if app.out.json {
        return app
            .out
            .as_json(&serde_json::json!({"deleted": number.saturating_sub(stayed as u64), "stayed": stayed}));
    }
    match stayed {
        0 => app.out.say(&format!("Deleted {all}.")),
        stayed => app.out.warn(&format!(
            "{} still open in another program and stayed.",
            if stayed == 1 { "1 conversation is".to_owned() } else { format!("{stayed} conversations are") }
        )),
    }
}
