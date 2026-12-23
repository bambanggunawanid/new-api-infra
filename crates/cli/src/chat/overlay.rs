//! Windows over the conversation: the models, the earlier conversations, the keys.

use blance_client::history::Head;
use blance_shapes::ModelCard;
use blance_tiles::colour::Theme;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Flex, Layout, Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Padding, Paragraph};

use super::laid::ink;
use crate::screen::paint::Ink;
use crate::screen::text::{cut, fill, rate, rp, width, wrap};
use crate::screen::when::When;
use crate::talk::talks;

pub enum Overlay {
    Help,
    Models(List),
    Conversations(List),
}

/// Rows that are looked through by typing.
pub struct List {
    rows: Vec<Row>,
    typed: String,
    at: usize,
}

struct Row {
    id: String,
    /// The main words, then what stands at the right.
    left: String,
    right: String,
    /// For a narrow window.
    short: String,
}

/// How a window was closed.
#[derive(Debug, PartialEq, Eq)]
pub enum Chosen {
    Nothing,
    Model(String),
    Conversation(String),
}

/// The widest list.
const WIDTH: u16 = 84;

const KEYS: [(&str, &str); 15] = [
    ("Enter", "send"),
    ("Alt+Enter, Ctrl+J", "new line"),
    ("Ctrl+U, Ctrl+Z", "clear the line, take a change back"),
    ("Esc", "stop the answer"),
    ("Page up, Page down", "scroll; Esc goes back to the end"),
    ("Ctrl+O, /model", "another model"),
    ("Ctrl+N, /new", "a new conversation"),
    ("Ctrl+R, /history", "an earlier conversation"),
    ("Ctrl+Y", "copy the last code"),
    ("/file PATH", "send a picture, a PDF or a text along"),
    ("/again", "another answer to the last question"),
    ("/edit", "change the last question"),
    ("/save PATH", "write the conversation into a file"),
    ("/cost", "what this chat has cost"),
    ("Ctrl+C, /quit", "end"),
];

impl Overlay {
    pub fn models(cards: &[ModelCard], priced: bool, now: &str) -> Self {
        let talks = cards.iter().filter(|card| talks(card));
        let rows: Vec<Row> = talks
            .map(|card| {
                let price = &card.price;
                let right = match (priced, card.available) {
                    (_, false) => "paused".to_owned(),
                    (true, _) => {
                        format!("{} in, {} out", rate(price.input_idr_per_mtok), rate(price.output_idr_per_mtok))
                    }
                    _ => String::new(),
                };
                let short = if priced && card.available { rate(price.input_idr_per_mtok) } else { right.clone() };
                Row { id: card.id.clone(), left: card.id.clone(), right, short }
            })
            .collect();
        let at = rows.iter().position(|row| row.id == now).unwrap_or(0);
        Self::Models(List { rows, typed: String::new(), at })
    }

    pub fn conversations(heads: Vec<Head>, when: &When) -> Self {
        let rows = heads.into_iter().filter(|head| head.questions > 0).map(|head| Row {
            right: format!("{}  {}", when.moment(head.changed_at), rp(head.cost)),
            short: when.moment(head.changed_at),
            id: head.id,
            left: head.meta.title,
        });
        Self::Conversations(List { rows: rows.collect(), typed: String::new(), at: 0 })
    }

    /// `None`: the window stays open.
    pub fn press(&mut self, key: KeyEvent) -> Option<Chosen> {
        let (list, choose): (&mut List, fn(String) -> Chosen) = match self {
            Self::Help => return Some(Chosen::Nothing),
            Self::Models(list) => (list, Chosen::Model),
            Self::Conversations(list) => (list, Chosen::Conversation),
        };
        match key.code {
            KeyCode::Esc => return Some(Chosen::Nothing),
            KeyCode::Enter => {
                let chosen = list.fitting().nth(list.at).map(|row| row.id.clone());
                return Some(chosen.map_or(Chosen::Nothing, choose));
            }
            KeyCode::Up => list.at = list.at.saturating_sub(1),
            KeyCode::Down => list.at += 1,
            KeyCode::PageUp => list.at = list.at.saturating_sub(10),
            KeyCode::PageDown => list.at += 10,
            KeyCode::Backspace => {
                list.typed.pop();
                list.at = 0;
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                list.typed.push(c);
                list.at = 0;
            }
            _ => {}
        }
        list.at = list.at.min(list.fitting().count().saturating_sub(1));
        None
    }

    pub fn draw(&self, frame: &mut Frame, area: Rect, theme: Theme) {
        match self {
            Self::Help => {
                let wide = KEYS.iter().map(|(keys, _)| width(keys)).max().unwrap_or(0) + 3;
                let room = usize::from(area.width.min(72)).saturating_sub(wide + 4).max(10);
                let mut lines: Vec<Line> = Vec::new();
                for (keys, does) in KEYS {
                    for (at, part) in wrap(does, room).into_iter().enumerate() {
                        let keys = fill(if at == 0 { keys } else { "" }, wide, false);
                        lines.push(Line::from(vec![Span::styled(keys, ink(Ink::Copy, theme)), Span::raw(part)]));
                    }
                }
                let area = window(frame, area, 72, lines.len(), "Keys and commands", "Any key closes this", theme);
                frame.render_widget(Paragraph::new(lines), area);
            }
            Self::Models(list) => {
                let titles = ["Models, prices for 1.000.000 tokens", "Models, 1.000.000 tokens of input"];
                list.draw(frame, area, titles, theme);
            }
            Self::Conversations(list) => list.draw(frame, area, ["Earlier conversations"; 2], theme),
        }
    }
}

impl List {
    fn fitting(&self) -> impl Iterator<Item = &Row> {
        let words = self.typed.to_lowercase();
        self.rows.iter().filter(move |row| {
            let text = format!("{} {}", row.id, row.left).to_lowercase();
            words.split_whitespace().all(|word| text.contains(word))
        })
    }

    /// The second title is for a narrow window, where each row says less.
    fn draw(&self, frame: &mut Frame, area: Rect, titles: [&str; 2], theme: Theme) {
        let rows: Vec<&Row> = self.fitting().collect();
        let room = usize::from(area.width.min(WIDTH)).saturating_sub(4);
        let whole = self.rows.iter().all(|row| width(&row.right) + 2 + width(&row.left).min(24) <= room);
        let title = if whole { titles[0] } else { titles[1] };
        let high = self.rows.len().clamp(1, 16) + 2;
        let inside = window(frame, area, WIDTH, high, title, "Type to search, Enter opens, Esc closes", theme);
        let [top, body] = Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).areas(inside);
        let typed = cut(&self.typed, usize::from(top.width).saturating_sub(4));
        let search = Line::from(vec![Span::styled("> ", ink(Ink::Copy, theme)), Span::raw(typed.clone())]);
        frame.render_widget(Paragraph::new(search), top);
        let cursor = u16::try_from(width(&typed) + 2).unwrap_or(0);
        frame.set_cursor_position(Position::new(top.x + cursor.min(top.width.saturating_sub(1)), top.y));
        if rows.is_empty() {
            frame.render_widget(Paragraph::new("Nothing fits.").style(ink(Ink::Quiet, theme)), body);
            return;
        }
        let room = usize::from(body.height).max(1);
        let from = (self.at + 1).saturating_sub(room);
        let wide = usize::from(body.width);
        let lines: Vec<Line> = rows
            .iter()
            .enumerate()
            .skip(from)
            .take(room)
            .map(|(at, row)| {
                let right = if whole { row.right.clone() } else { cut(&row.short, wide / 2) };
                let left = cut(&row.left, wide.saturating_sub(width(&right) + 2));
                let gap = " ".repeat(wide.saturating_sub(width(&left) + width(&right)));
                let chosen = at == self.at;
                let line = Line::from(vec![
                    Span::raw(left),
                    Span::raw(gap),
                    Span::styled(right, if chosen { Style::new() } else { ink(Ink::Quiet, theme) }),
                ]);
                if chosen { line.style(Style::new().add_modifier(Modifier::REVERSED | Modifier::BOLD)) } else { line }
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
    }
}

/// An empty window in the middle. Gives its inside.
fn window(frame: &mut Frame, area: Rect, wide: u16, lines: usize, title: &str, foot: &str, theme: Theme) -> Rect {
    let high = u16::try_from(lines).unwrap_or(u16::MAX).saturating_add(2).min(area.height);
    let [area] = Layout::horizontal([Constraint::Length(wide.min(area.width))]).flex(Flex::Center).areas(area);
    let [area] = Layout::vertical([Constraint::Length(high)]).flex(Flex::Center).areas(area);
    let block = Block::bordered()
        .border_style(ink(Ink::Copy, theme))
        .title(Line::styled(format!(" {title} "), ink(Ink::Strong, theme)))
        .title_bottom(Line::styled(format!(" {foot} "), ink(Ink::Quiet, theme)))
        .padding(Padding::horizontal(1));
    let inside = block.inner(area);
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);
    inside
}
