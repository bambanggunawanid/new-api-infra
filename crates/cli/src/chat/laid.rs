//! Messages as lines of a width. Lines that cannot change any more are kept, so a long conversation costs no more than a
//! short one while an answer arrives.

use blance_markdown::{Block, parse};
use blance_tiles::colour::{Rgb, Theme};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use super::state::{Message, Who};
use crate::screen::markdown::look;
use crate::screen::paint::{Ink, colours};
use crate::screen::text::wrap;

/// The lines of one message, as far as they are laid.
#[derive(Default)]
pub struct Laid {
    width: usize,
    /// Blocks of the answer in `lines` that will not change.
    blocks: usize,
    whole: bool,
    lines: Vec<Line<'static>>,
}

pub const fn colour(rgb: Rgb) -> Color {
    Color::Rgb(rgb.0, rgb.1, rgb.2)
}

pub fn ink(ink: Ink, theme: Theme) -> Style {
    let (fore, back) = colours(ink, theme);
    let mut style = Style::new();
    style.fg = fore.map(colour);
    style.bg = back.map(colour);
    match ink {
        Ink::Strong | Ink::Gold | Ink::Stop => style.add_modifier(Modifier::BOLD),
        Ink::Quiet => style.add_modifier(Modifier::DIM),
        Ink::Link => style.add_modifier(Modifier::UNDERLINED),
        Ink::Usual | Ink::Near | Ink::Copy | Ink::Added => style,
    }
}

fn line(from: &blance_markdown::Line, theme: Theme) -> Line<'static> {
    let spans = from.spans.iter().map(|span| {
        let look = look(&span.style, theme);
        let mut style = Style::new();
        style.fg = look.fore.map(colour);
        for (on, modifier) in [
            (look.bold, Modifier::BOLD),
            (look.dim, Modifier::DIM),
            (look.italic, Modifier::ITALIC),
            (look.underline, Modifier::UNDERLINED),
            (look.strike, Modifier::CROSSED_OUT),
        ] {
            if on {
                style = style.add_modifier(modifier);
            }
        }
        Span::styled(span.text.clone(), style)
    });
    Line::from(spans.collect::<Vec<_>>())
}

fn lay(blocks: &[Block], from: usize, width: usize, theme: Theme, out: &mut Vec<Line<'static>>) {
    for (at, block) in blocks.iter().enumerate() {
        if from + at > 0 {
            out.push(Line::default());
        }
        out.extend(blance_markdown::lines(std::slice::from_ref(block), width).iter().map(|l| line(l, theme)));
    }
}

/// All lines of a message, the empty one after it included.
pub fn lines(message: &mut Message, width: usize, theme: Theme) -> Vec<Line<'static>> {
    if message.laid.width != width {
        message.laid = Laid { width, ..Laid::default() };
    }
    if message.laid.whole {
        return message.laid.lines.clone();
    }
    if message.who == Who::You {
        let laid = yours(message, width, theme);
        message.laid.lines.clone_from(&laid);
        message.laid.whole = true;
        return laid;
    }
    let laid = &mut message.laid;
    let mut out = match &mut message.stream {
        Some(stream) => {
            let finished = stream.finished();
            let blocks = stream.blocks();
            if finished > laid.blocks {
                lay(&blocks[laid.blocks..finished], laid.blocks, width, theme, &mut laid.lines);
                laid.blocks = finished;
            }
            let mut out = laid.lines.clone();
            lay(&blocks[laid.blocks..], laid.blocks, width, theme, &mut out);
            out
        }
        None => {
            let mut out = Vec::new();
            lay(&parse(&message.text).blocks, 0, width, theme, &mut out);
            out
        }
    };
    if !message.end.is_empty() && !out.is_empty() {
        out.push(Line::default());
    }
    for (kind, text) in &message.end {
        out.extend(wrap(text, width).into_iter().map(|text| Line::styled(text, ink(*kind, theme))));
    }
    out.push(Line::default());
    if message.stream.is_none() {
        message.laid.lines.clone_from(&out);
        message.laid.whole = true;
    }
    out
}

/// A question: a bar at its side, so that it is found again when scrolling.
fn yours(message: &Message, width: usize, theme: Theme) -> Vec<Line<'static>> {
    let bar = || Span::styled("▌ ", ink(Ink::Copy, theme));
    let mut out = Vec::new();
    for text in wrap(&message.text.replace('\t', "    "), width.saturating_sub(2)) {
        out.push(Line::from(vec![bar(), Span::styled(text, Style::new().add_modifier(Modifier::BOLD))]));
    }
    for file in &message.files {
        out.push(Line::from(vec![bar(), Span::styled(format!("[{file}]"), ink(Ink::Quiet, theme))]));
    }
    out.push(Line::default());
    out
}
