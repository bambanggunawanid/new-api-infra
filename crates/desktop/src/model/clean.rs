//! Text from outside, made safe before it can reach the window. The words of an answer are cleaned where they are added;
//! everything else that comes with an event is cleaned here, in one place, so that no view has to think of it.

use blance_markdown::clean;
use blance_shapes::{Key, RequestRow};

use super::{End, Failure, FileTrouble, Message, Refusal, Said, Session, SignIn};
use crate::engine::Event;

/// A name as one line, without control and direction signs: a title, a key, a file.
pub fn one_line(text: &str) -> String {
    // Nearly every name is clean already, and lists of thousands of them are read at the start.
    if !text.is_empty()
        && text.bytes().all(|b| (b' '..0x7F).contains(&b))
        && !text.contains("  ")
        && text.trim() == text
    {
        return text.to_owned();
    }
    clean(text).split_whitespace().collect::<Vec<_>>().join(" ")
}

fn line(text: &mut String) {
    *text = one_line(text);
}

fn key(key: &mut Key) {
    line(&mut key.name);
}

fn request(row: &mut RequestRow) {
    line(&mut row.key_name);
    line(&mut row.model);
}

fn end(end: &mut End) {
    if let End::Refused(Refusal::Other(text)) | End::Failed(Failure::Other(text)) = end {
        *text = clean(text);
    }
}

fn message(message: &mut Message) {
    match &mut message.said {
        Said::Question { files, .. } => files.iter_mut().for_each(|f| line(&mut f.name)),
        Said::Answer(answer) => {
            line(&mut answer.model);
            if let super::Phase::Ended(how) = &mut answer.phase {
                end(how);
            }
        }
    }
}

/// The same event with every word in it safe to show.
pub(super) fn tidy(mut event: Event) -> Event {
    match &mut event {
        // The words of an answer have a cleaner of their own, which knows what came before.
        Event::Text { .. } => {}
        Event::Session(Session::SignedIn { name }) => line(name),
        Event::SigningIn(Some(SignIn::Failed(text))) | Event::Trouble(text) => *text = clean(text),
        Event::SigningIn(Some(SignIn::Code { code, page, .. })) => {
            line(code);
            line(page);
        }
        Event::Models(models) => {
            for model in models {
                line(&mut model.name);
                line(&mut model.description);
            }
        }
        Event::Keys { keys, .. } => keys.iter_mut().for_each(key),
        Event::Key(one) | Event::KeyMade { key: one, .. } => key(one),
        Event::KeyRefused { message, .. } => *message = clean(message),
        Event::Floor(floor) => floor.keys.iter_mut().for_each(|k| line(&mut k.name)),
        Event::Requests(rows) => rows.iter_mut().for_each(request),
        Event::Request(row) => request(row),
        Event::Update(Some(update)) => line(&mut update.latest),
        Event::Loaded { messages, .. } => messages.iter_mut().for_each(message),
        Event::Ended { end: how, .. } => end(how),
        Event::Found { hits, .. } => hits.iter_mut().for_each(|h| line(&mut h.snippet)),
        Event::Attached { file, .. } => line(&mut file.name),
        Event::NotAttached { trouble, .. } => match trouble {
            FileTrouble::Kind(name) | FileTrouble::TooLarge(name) | FileTrouble::Unreadable(name) => line(name),
            FileTrouble::TooMuch => {}
        },
        Event::Exported { path } | Event::Folder(path, _) => line(path),
        Event::Heads { heads, .. } => {
            for head in heads {
                line(&mut head.title);
                line(&mut head.model);
            }
        }
        _ => {}
    }
    event
}

#[cfg(test)]
mod tests {
    use super::one_line;

    #[test]
    fn a_name_is_one_clean_line() {
        assert_eq!(one_line("batch-import"), "batch-import");
        assert_eq!(one_line("Invoice\u{202e}fdp\u{1b}[31m\nsecond  line "), "Invoicefdp second line");
        assert_eq!(one_line("Kontrak sewa \u{2014} \u{1f642}"), "Kontrak sewa \u{2014} \u{1f642}");
        assert_eq!(one_line(""), "");
    }
}
