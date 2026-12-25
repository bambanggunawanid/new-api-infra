use std::collections::HashMap;
use std::io::{Seek, Write};

use blance_common::{Ms, Zone};
use blance_money::Micros;
use blance_money::text::price;
use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;

use super::line::Line;
use super::{Conversation, End, FileRef, History, HistoryError, Message, Meta, Said, is_id, stop};

/// The JSON form of a conversation: every message with the one it follows, so nothing of a retry is lost.
#[derive(Serialize, Deserialize)]
struct Exported {
    format: String,
    title: String,
    model: String,
    at: Ms,
    messages: Vec<ExportedMessage>,
}

#[derive(Serialize, Deserialize)]
struct ExportedMessage {
    id: String,
    parent: Option<String>,
    role: String,
    at: Ms,
    text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    files: Vec<FileRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stop: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cost_idr_micro: Option<Micros>,
}

const FORMAT: &str = "blance-conversation-1";
/// As many messages as an import takes.
const MOST_MESSAGES: usize = 100_000;

/// A conversation as Markdown: the newest branch, with what each answer cost.
pub fn to_markdown(conversation: &Conversation, zone: &Zone) -> String {
    let mut out = format!("# {}\n", conversation.meta.title);
    for message in conversation.branch(None) {
        let when = when(message.at, zone);
        match &message.said {
            Said::Question { files } => {
                out.push_str(&format!("\n## You, {when}\n\n{}\n", message.text.trim_end()));
                for file in files {
                    out.push_str(&format!("\n- File: {}\n", file.name));
                }
            }
            Said::Answer { model, end, .. } => {
                out.push_str(&format!("\n## {model}, {when}\n\n{}\n", message.text.trim_end()));
                if let Some(note) = end.as_ref().map(receipt_line) {
                    out.push_str(&format!("\n_{note}_\n"));
                }
            }
        }
    }
    out
}

/// `23 December 2026, 14:00 WIB`
fn when(at: Ms, zone: &Zone) -> String {
    let c = zone.civil(at);
    let month = blance_common::month_name(c.month);
    format!("{} {month} {}, {:02}:{:02} {}", c.day, c.year, c.hour, c.minute, zone.label(at))
}

fn receipt_line(end: &End) -> String {
    let count = blance_money::text::count;
    let cost = end.cost.map_or_else(|| "cost not known".to_owned(), price);
    let mut line = format!("{cost}, {} in, {} out", count(end.input_tokens), count(end.output_tokens));
    if matches!(end.stop.as_str(), stop::STOPPED | stop::BROKEN | stop::CUT_OFF | stop::FAILED) {
        line.push_str(", not complete");
    }
    line
}

/// A conversation as JSON. [`from_json`] reads it on another computer. Files are named, not contained.
pub fn to_json(conversation: &Conversation) -> String {
    let message = |m: &Message| {
        let (role, files, model) = match &m.said {
            Said::Question { files } => ("user", files.clone(), None),
            Said::Answer { model, .. } => ("assistant", Vec::new(), Some(model.clone())),
        };
        let end = m.end();
        ExportedMessage {
            id: m.id.clone(),
            parent: m.parent.clone(),
            role: role.to_owned(),
            at: m.at,
            text: m.text.clone(),
            files,
            model,
            stop: end.map(|e| e.stop.clone()),
            input_tokens: end.map(|e| e.input_tokens),
            output_tokens: end.map(|e| e.output_tokens),
            cost_idr_micro: end.and_then(|e| e.cost),
        }
    };
    let all = Exported {
        format: FORMAT.to_owned(),
        title: conversation.meta.title.clone(),
        model: conversation.meta.model.clone(),
        at: conversation.at,
        messages: conversation.messages.iter().map(message).collect(),
    };
    // Texts, numbers and lists always have a JSON form.
    serde_json::to_string_pretty(&all).unwrap_or_default()
}

/// Takes in a conversation that was exported as JSON and gives its new id. A file that is not taken in leaves nothing
/// behind.
///
/// # Errors
/// [`HistoryError::NotAnExport`], [`HistoryError::TooLarge`], or the folder cannot be written.
pub fn from_json(history: &History, text: &str) -> Result<String, HistoryError> {
    let all: Exported = serde_json::from_str(text).map_err(|_| HistoryError::NotAnExport)?;
    if all.format != FORMAT || all.messages.is_empty() || all.messages.len() > MOST_MESSAGES {
        return Err(HistoryError::NotAnExport);
    }
    let mut roles = HashMap::with_capacity(all.messages.len());
    let mut lines = Vec::with_capacity(all.messages.len() * 2);
    for message in all.messages {
        let role = Role::of(&message).ok_or(HistoryError::NotAnExport)?;
        let answers_a_question = || roles.get(message.parent.as_deref().unwrap_or_default()) == Some(&Role::Question);
        let good = is_id(&message.id)
            && message.parent.as_deref().is_none_or(is_id)
            && (role == Role::Question || answers_a_question());
        if !good || roles.insert(message.id.clone(), role).is_some() {
            return Err(HistoryError::NotAnExport);
        }
        message.write_to(role, &mut lines);
    }
    history.add(all.at, Meta { title: all.title, model: all.model, ..Meta::default() }, &lines)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Question,
    Answer,
}

impl Role {
    fn of(message: &ExportedMessage) -> Option<Self> {
        match message.role.as_str() {
            "user" => Some(Self::Question),
            "assistant" => Some(Self::Answer),
            _ => None,
        }
    }
}

impl ExportedMessage {
    fn write_to(self, role: Role, lines: &mut Vec<Line>) {
        let (id, at, parent) = (self.id, self.at, self.parent.unwrap_or_default());
        if role == Role::Question {
            lines.push(Line::User { id, at, text: self.text, files: self.files, parent: Some(parent) });
            return;
        }
        lines.push(Line::Started { id: id.clone(), parent, model: self.model.unwrap_or_default(), at });
        lines.push(Line::Part { id: id.clone(), text: self.text });
        lines.push(Line::Done {
            id,
            stop: self.stop.unwrap_or_else(|| stop::CUT_OFF.to_owned()),
            input: self.input_tokens.unwrap_or(0),
            output: self.output_tokens.unwrap_or(0),
            cost_idr_micro: self.cost_idr_micro,
            request: None,
            millis: None,
        });
    }
}

/// Every conversation as Markdown and JSON in one ZIP file, with the files that went along. Gives their number.
///
/// # Errors
/// The folder cannot be read or the file cannot be written.
pub fn export_all<W: Write + Seek>(history: &History, zone: &Zone, to: W) -> Result<usize, HistoryError> {
    let trouble = |error: zip::result::ZipError| HistoryError::Files(crate::one_line(&error.to_string()));
    let mut zip = zip::ZipWriter::new(to);
    let options = SimpleFileOptions::default().unix_permissions(0o600);
    let mut files = std::collections::BTreeMap::new();
    let mut count = 0;
    for head in history.list()? {
        // Deleted while we were reading, for example.
        let Ok(all) = history.read(&head.id) else { continue };
        for (kind, text) in [("md", to_markdown(&all, zone)), ("json", to_json(&all))] {
            zip.start_file(format!("{}.{kind}", head.id), options).map_err(trouble)?;
            zip.write_all(text.as_bytes())?;
        }
        for message in &all.messages {
            if let Said::Question { files: own } = &message.said {
                files.extend(own.iter().map(|f| (f.sha256.clone(), f.clone())));
            }
        }
        count += 1;
    }
    for (sha256, file) in files {
        if let Some(content) = history.load_file(&file) {
            zip.start_file(format!("files/{sha256}-{}", safe_name(&file.name)), options).map_err(trouble)?;
            zip.write_all(&content.bytes)?;
        }
    }
    zip.finish().map_err(trouble)?;
    Ok(count)
}

/// A name that is only a name on every system.
fn safe_name(name: &str) -> String {
    name.chars().map(|c| if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' }).collect()
}
