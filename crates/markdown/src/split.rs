//! Cuts a long text with entities into messages.

use unicode_segmentation::UnicodeSegmentation;

use crate::telegram::{Entity, EntityKind, MAX_ENTITIES, MAX_MESSAGE, Message};

/// A place in the text, counted both ways.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Place {
    byte: usize,
    unit: usize,
}

impl Place {
    fn after(self, text: &str) -> Self {
        Self { byte: self.byte + text.len(), unit: self.unit + text.encode_utf16().count() }
    }
}

/// `entities` are sorted by offset, and outer ones come before inner ones.
pub(crate) fn split(text: &str, entities: &[Entity]) -> Vec<Message> {
    let mut messages = Vec::new();
    let mut start = Place::default();
    // Entities that began before `start` and are not over, and the first one that begins later.
    let mut lasting: Vec<&Entity> = Vec::new();
    let mut next = 0;
    while start.byte < text.len() {
        while let Some(entity) = entities.get(next).filter(|e| e.offset < start.unit) {
            lasting.push(entity);
            next += 1;
        }
        lasting.retain(|e| end(e) > start.unit);
        let coming = entities[next..].iter().take_while(|e| e.offset < start.unit + MAX_MESSAGE);
        let open: Vec<&Entity> = lasting.iter().copied().chain(coming).take(MAX_ENTITIES + 1).collect();
        let limit = open.get(MAX_ENTITIES).map_or(usize::MAX, |e| e.offset).min(start.unit + MAX_MESSAGE);
        let stop = cut(text, start, limit, &open);
        let message = message(&text[start.byte..stop.byte], start.unit, stop.unit, &open);
        // Telegram refuses a message without words.
        if !message.text.trim().is_empty() {
            messages.push(message);
        }
        start = skip(text, stop, &open);
    }
    messages
}

fn end(entity: &Entity) -> usize {
    entity.offset + entity.length
}

/// The best place to end the message that begins at `start`: outside every entity if possible, and there at the end of a
/// block, a line or a word, in this order, unless that would leave the message half empty.
fn cut(text: &str, start: Place, limit: usize, open: &[&Entity]) -> Place {
    let rest = &text[start.byte..];
    // One unit has at most three bytes.
    let mut window = rest.len().min(3 * (limit - start.unit) + 4);
    while !rest.is_char_boundary(window) {
        window -= 1;
    }
    let rest = &rest[..window];

    // How many entities a cut at each unit would break.
    let mut change = vec![0i32; limit - start.unit + 2];
    let last = change.len() - 1;
    for entity in open {
        // An entity that began earlier, or begins here, is broken only if it does not end in time.
        let from = (entity.offset + 1).max(start.unit + 1) - start.unit;
        let to = end(entity) - start.unit;
        if from < to {
            change[from.min(last)] += 1;
            change[to.min(last)] -= 1;
        }
    }

    let half = start.unit + (limit - start.unit) / 2;
    let mut best: Option<((i32, u8), Place)> = None;
    let mut consider = |place: Place, broken: i32, kind: u8| {
        let rank = (broken, if place.unit < half { kind + 4 } else { kind });
        if best.is_none_or(|(old, _)| rank <= old) {
            best = Some((rank, place));
        }
    };
    let mut place = start;
    let mut broken = 0;
    let mut counted = 0;
    let mut previous = "";
    let mut last_char = start;
    for unit in rest.graphemes(true) {
        if place.unit > start.unit {
            let kind = match (previous, unit) {
                (_, "\n") if rest[place.byte - start.byte..].starts_with("\n\n") => 0,
                (_, "\n") => 1,
                (_, " ") | (" ", _) => 2,
                _ => 3,
            };
            while counted < place.unit - start.unit {
                counted += 1;
                broken += change[counted.min(last)];
            }
            consider(place, broken, kind);
        }
        let next = place.after(unit);
        if next.unit > limit {
            // Only a cluster longer than a message is cut inside.
            for c in unit.chars() {
                let after = last_char.after(c.encode_utf8(&mut [0; 4]));
                if after.unit > limit {
                    break;
                }
                last_char = after;
            }
            return best.map_or(last_char, |(_, place)| place);
        }
        place = next;
        last_char = next;
        previous = unit;
    }
    if place.byte < text.len() { best.map_or(place, |(_, p)| p) } else { place }
}

fn message(text: &str, from: usize, to: usize, open: &[&Entity]) -> Message {
    let clipped = open.iter().filter(|e| e.offset < to).map(|e| {
        let offset = e.offset.max(from);
        Entity { kind: e.kind.clone(), offset: offset - from, length: end(e).min(to) - offset }
    });
    Message { text: text.to_owned(), entities: clipped.collect() }
}

/// The next message does not begin with the space at the cut. Inside code only the line break itself goes.
fn skip(text: &str, stop: Place, open: &[&Entity]) -> Place {
    let code = open.iter().any(|e| matches!(e.kind, EntityKind::Pre(_)) && e.offset < stop.unit && end(e) > stop.unit);
    let rest = &text[stop.byte..];
    let blank = if code {
        usize::from(rest.starts_with('\n'))
    } else {
        rest.len() - rest.trim_start_matches(['\n', ' ']).len()
    };
    // Spaces that belong to an entity, such as the indentation of a code block, stay.
    let limit = open.iter().filter(|e| e.offset >= stop.unit).map(|e| e.offset - stop.unit).min().unwrap_or(usize::MAX);
    let blank = blank.min(limit);
    Place { byte: stop.byte + blank, unit: stop.unit + blank }
}
