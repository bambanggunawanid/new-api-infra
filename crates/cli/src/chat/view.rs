//! The chat screen, drawn from its state alone.

use blance_tiles::cells::{self, Look};
use blance_tiles::{Floor, Lang, Place};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Margin, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};

use super::laid::{colour, ink, lines};
use super::state::Chat;
use crate::screen::floor::FIGURES;
use crate::screen::paint::Ink;
use crate::screen::text::{cap, cut, rp, rp_exact, seconds, width, wrap};

/// The widest text: longer lines are hard to read.
const WIDEST: u16 = 100;
/// The most lines of the place to write.
const MOST_INPUT: u16 = 8;

pub fn draw(frame: &mut Frame, chat: &mut Chat) {
    let area = frame.area();
    let written = u16::try_from(chat.input.lines().len()).unwrap_or(MOST_INPUT);
    let input =
        wrapped(chat, area.width.saturating_sub(2)).max(written).clamp(1, MOST_INPUT.min(area.height / 3).max(1));
    let files = u16::from(!chat.files.is_empty());
    let strip = u16::from(chat.pictures && chat.drawn.is_some() && area.height >= 12);
    let [top, tiles, body, composer, hint] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(strip + u16::from(area.height >= 20)),
        Constraint::Min(1),
        Constraint::Length(input + files + 1),
        Constraint::Length(1),
    ])
    .areas(area);
    head(frame, top, chat);
    if strip > 0 {
        thin_floor(frame, Rect { height: 1, ..tiles }, chat);
    }
    if chat.messages.is_empty() {
        welcome(frame, body.inner(Margin::new(1, 1)), chat);
    } else {
        conversation(frame, body.inner(Margin::new(1, 0)), chat);
    }
    write_here(frame, composer, chat);
    foot(frame, hint, chat);
    if let Some(overlay) = &chat.overlay {
        overlay.draw(frame, area, chat.theme);
    }
}

/// Lines that the input takes when long ones are broken.
fn wrapped(chat: &Chat, room: u16) -> u16 {
    let room = usize::from(room).max(1);
    let all: usize = chat.input.lines().iter().map(|line| width(line) / room + 1).sum();
    u16::try_from(all).unwrap_or(MOST_INPUT)
}

/// The model at the left, the money at the right. A narrow terminal loses the key first, then the cost of this chat, then
/// the model, and never the balance.
fn head(frame: &mut Frame, area: Rect, chat: &Chat) {
    let model = format!(" {}", chat.choice.card.name);
    let key = chat
        .key
        .as_ref()
        .map(|key| format!("   {} of {} left", rp(key.left_idr_micro), cap(key.cap_idr_micro, key.cap_period)));
    let key = key.unwrap_or_default();
    let cost = format!("this chat {}   ", rp_exact(chat.spent));
    let balance = chat.balance.map_or_else(String::new, |balance| format!(" {} ", rp(balance)));
    let room = usize::from(area.width);
    let fits = |parts: &[&String]| parts.iter().map(|part| width(part)).sum::<usize>() + 2 <= room;
    let (with_key, with_cost, with_model) = if fits(&[&model, &key, &cost, &balance]) {
        (true, true, true)
    } else if fits(&[&model, &cost, &balance]) {
        (false, true, true)
    } else {
        (false, false, fits(&[&model, &balance]))
    };
    let mut left = vec![Span::styled(if with_model { model } else { String::new() }, ink(Ink::Strong, chat.theme))];
    if with_key {
        left.push(Span::styled(key, ink(Ink::Quiet, chat.theme)));
    }
    let mut right = Vec::new();
    if with_cost {
        right.push(Span::styled(cost, ink(Ink::Quiet, chat.theme)));
    }
    if !balance.is_empty() {
        right.push(Span::styled(balance, ink(Ink::Gold, chat.theme)));
    }
    frame.render_widget(Line::from(left), area);
    frame.render_widget(Line::from(right).right_aligned(), area);
}

/// The floor of the account as a line, as on every page of the website.
fn thin_floor(frame: &mut Frame, area: Rect, chat: &Chat) {
    let Some(drawn) = &chat.drawn else { return };
    let floor = Floor::lay(&drawn.account, &Place::terminal(u32::from(area.width), 1));
    let grid = cells::floor(&floor, Look::Half, chat.theme);
    paint(frame, area, &grid);
}

fn paint(frame: &mut Frame, area: Rect, grid: &cells::Grid) {
    let buffer = frame.buffer_mut();
    for (row, cells) in grid.cells.chunks(grid.width.max(1)).enumerate().take(usize::from(area.height)) {
        for (column, cell) in cells.iter().enumerate().take(usize::from(area.width)) {
            let (Ok(x), Ok(y)) = (u16::try_from(column), u16::try_from(row)) else { continue };
            let mut style = Style::new();
            style.fg = cell.fore.map(colour);
            style.bg = cell.back.map(colour);
            if let Some(place) = buffer.cell_mut((area.x + x, area.y + y)) {
                place.set_char(cell.glyph).set_style(style);
            }
        }
    }
}

/// Before the first question: what is left, how long it lasts, and how to begin.
fn welcome(frame: &mut Frame, area: Rect, chat: &Chat) {
    let wide = usize::from(area.width.min(WIDEST));
    let mut text: Vec<Line> = Vec::new();
    if let Some(drawn) = &chat.drawn {
        let forecast = drawn.account.forecast().sentence(Lang::En).replace('\u{a0}', " ");
        let says = format!("{} left. {forecast}", rp(chat.balance.unwrap_or(drawn.account.balance)));
        text.extend(wrap(&says, wide).into_iter().map(|line| Line::styled(line, ink(Ink::Strong, chat.theme))));
        text.push(Line::default());
    }
    for line in [
        "Write a question and press Enter. Below each answer you see what it cost.",
        "/model another model   /file send a file   /history earlier conversations",
    ] {
        text.extend(wrap(line, wide).into_iter().map(|line| Line::styled(line, ink(Ink::Quiet, chat.theme))));
    }
    let used = u16::try_from(text.len()).unwrap_or(area.height).min(area.height);
    let [words, picture] = Layout::vertical([Constraint::Length(used + 1), Constraint::Min(0)]).areas(area);
    frame.render_widget(Paragraph::new(text), words);
    let Some(drawn) = &chat.drawn else { return };
    let rows = picture.height.saturating_sub(1).min(8);
    if !chat.pictures || rows < 4 || area.width < 40 {
        return;
    }
    let tiles = u32::from(area.width.min(WIDEST)) / 2;
    let floor = Floor::lay(&drawn.account, &Place { labels: FIGURES, ..Place::terminal(tiles, u32::from(rows)) });
    let grid = cells::floor(&floor, Look::Figures, chat.theme);
    let days = cells::day_line_over(&floor, grid.width);
    let [line, below] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(picture);
    frame.render_widget(Line::styled(days, ink(Ink::Quiet, chat.theme)), line);
    paint(frame, below, &grid);
}

fn conversation(frame: &mut Frame, area: Rect, chat: &mut Chat) {
    let wide = usize::from(area.width.min(WIDEST));
    let theme = chat.theme;
    let mut all: Vec<Line> = Vec::new();
    for message in &mut chat.messages {
        all.extend(lines(message, wide, theme));
    }
    let room = usize::from(area.height);
    chat.seen = (all.len(), room);
    let last = all.len().saturating_sub(room);
    let top = chat.top.map_or(last, |top| top.min(last));
    let shown: Vec<Line> = all.into_iter().skip(top).take(room).collect();
    frame.render_widget(Paragraph::new(shown), area);
}

/// The place to write, under one line that says what the next question may cost.
fn write_here(frame: &mut Frame, area: Rect, chat: &mut Chat) {
    let theme = chat.theme;
    let mut block = Block::new().borders(Borders::TOP).border_style(ink(Ink::Quiet, theme));
    let title = match &chat.running {
        Some(running) => {
            let time = i64::try_from(chat.when.now.since(running.since).as_millis()).unwrap_or(0);
            let does = if running.thinking { "Thinking" } else { "Answering" };
            Some(Line::styled(format!(" {does}, {} ", seconds(time)), ink(Ink::Near, theme)))
        }
        None => None,
    };
    if let Some(title) = title {
        block = block.title(title);
    } else if let Some(most) = chat.estimate {
        let text = format!(" costs {} at most ", rp(most));
        block = block.title(Line::styled(text, ink(Ink::Quiet, theme)).right_aligned());
    }
    if chat.top.is_some() {
        block = block.title(Line::styled(" There is more below. Esc goes there ", ink(Ink::Near, theme)).centered());
    }
    let inside = block.inner(area).inner(Margin::new(1, 0));
    frame.render_widget(block, area);
    let [files, input] =
        Layout::vertical([Constraint::Length(u16::from(!chat.files.is_empty())), Constraint::Min(1)]).areas(inside);
    if !chat.files.is_empty() {
        let names: Vec<String> = chat.files.iter().map(|file| format!("[{}]", file.name)).collect();
        let text = cut(&names.join(" "), usize::from(files.width));
        frame.render_widget(Line::styled(text, ink(Ink::Copy, theme)), files);
    }
    frame.render_widget(&chat.input, input);
}

fn foot(frame: &mut Frame, area: Rect, chat: &Chat) {
    let wide = usize::from(area.width).saturating_sub(2);
    if let Some((kind, note)) = &chat.note {
        frame.render_widget(Line::styled(format!(" {}", cut(note, wide)), ink(*kind, chat.theme)), area);
        return;
    }
    // Whole hints only. The number says which one goes first on a narrow terminal.
    let hints: &[(u8, &str)] = if chat.running.is_some() {
        &[(0, "Esc stop"), (1, "Page up scroll")]
    } else {
        &[
            (0, "Enter send"),
            (3, "Alt+Enter new line"),
            (4, "Ctrl+O model"),
            (5, "Ctrl+N new"),
            (6, "Ctrl+R earlier"),
            (1, "F1 help"),
            (2, "Ctrl+C quit"),
        ]
    };
    let fits = |last: u8| {
        let shown = hints.iter().filter(|(order, _)| *order <= last);
        shown.map(|(_, hint)| width(hint) + 3).sum::<usize>() <= wide + 3
    };
    let last = (0..=6).rev().find(|last| fits(*last)).unwrap_or(0);
    let shown: Vec<&str> = hints.iter().filter(|(order, _)| *order <= last).map(|(_, hint)| *hint).collect();
    frame.render_widget(Line::styled(format!(" {}", shown.join("   ")), ink(Ink::Quiet, chat.theme)), area);
}
