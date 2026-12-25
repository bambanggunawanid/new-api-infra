use blance_client::attach::Attachment;
use blance_client::floor::Drawn;
use blance_client::history::{Conversation, Said, stop};
use blance_common::Ms;
use blance_markdown::Stream;
use blance_money::Micros;
use blance_shapes::Key;
use blance_tiles::colour::Theme;
use ratatui_textarea::{TextArea, WrapMode};

use super::laid::Laid;
use super::overlay::Overlay;
use crate::app::Cards;
use crate::screen::paint::Ink;
use crate::screen::text::{count, duration, rp_exact};
use crate::screen::when::When;
use crate::talk::{Choice, Told};

/// Everything the screen shows. It is changed by keys and by what the network brings, and drawn by [`super::view`]; it
/// reads and writes nothing itself.
pub struct Chat {
    pub choice: Choice,
    pub cards: Cards,
    pub when: When,
    pub theme: Theme,
    pub messages: Vec<Message>,
    pub input: TextArea<'static>,
    /// They go with the next question.
    pub files: Vec<Attachment>,
    pub running: Option<Running>,
    pub overlay: Option<Overlay>,
    /// The first line of the text on the screen. `None`: the end is followed.
    pub top: Option<usize>,
    /// Lines of text and lines of room at the last drawing.
    pub seen: (usize, usize),
    pub note: Option<(Ink, String)>,
    pub balance: Option<Micros>,
    /// The floor is drawn. Without colours it would say nothing.
    pub pictures: bool,
    pub key: Option<Key>,
    pub drawn: Option<Drawn>,
    /// The most the next question can cost.
    pub estimate: Option<Micros>,
    /// What this conversation has cost.
    pub spent: Micros,
}

/// An answer that is being written.
pub struct Running {
    pub since: Ms,
    pub thinking: bool,
}

/// One message on the screen.
pub struct Message {
    pub who: Who,
    pub text: String,
    pub files: Vec<String>,
    /// The line below an answer: what it cost, or what went wrong.
    pub end: Vec<(Ink, String)>,
    /// `Some` while the answer arrives.
    pub stream: Option<Stream>,
    pub laid: Laid,
    /// What is known to be paid for it.
    pub cost: Option<Micros>,
}

/// Who said it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Who {
    You,
    Model(String),
}

impl Message {
    pub fn yours(text: String, files: Vec<String>) -> Self {
        Self { who: Who::You, text, files, end: Vec::new(), stream: None, laid: Laid::default(), cost: None }
    }

    pub fn answer(model: String) -> Self {
        Self {
            who: Who::Model(model),
            text: String::new(),
            files: Vec::new(),
            end: Vec::new(),
            stream: Some(Stream::new()),
            laid: Laid::default(),
            cost: None,
        }
    }

    pub fn push(&mut self, piece: &str) {
        self.text.push_str(piece);
        if let Some(stream) = &mut self.stream {
            stream.push(piece);
        }
    }

    /// The end of an answer: its last form and the line below it.
    pub fn finish(&mut self, told: &Told) {
        self.stream = None;
        self.laid = Laid::default();
        self.end = end_of(told);
        self.cost = told.cost;
    }
}

/// What stands below an answer.
fn end_of(told: &Told) -> Vec<(Ink, String)> {
    let mut lines = Vec::new();
    if let Some(failure) = told.failure.as_ref().filter(|failure| !failure.is_silent()) {
        lines.push((Ink::Stop, failure.what.clone()));
        lines.extend(failure.todo.iter().flat_map(|todo| todo.lines()).map(|line| (Ink::Usual, line.to_owned())));
    }
    match told.stop.as_str() {
        stop::REFUSED => return lines,
        "max_tokens" => {
            let why = match told.lowered_to {
                Some(_) => "It stops here because the credit or the cap does not cover more.",
                None => "It has reached the longest length that was allowed. Write \"continue\" to go on.",
            };
            lines.push((Ink::Near, why.to_owned()));
        }
        "refusal" => lines.push((Ink::Near, "The model declined to go on.".to_owned())),
        _ => {}
    }
    let mut line = match told.cost {
        Some(cost) => rp_exact(cost),
        None => told.unknown(),
    };
    if told.stop == stop::STOPPED {
        line = format!("Stopped. {line}");
    }
    if told.output_tokens > 0 {
        line.push_str(&format!("  {} in, {} out", count(told.input_tokens), count(told.output_tokens)));
    }
    if let Some(millis) = told.millis {
        line.push_str(&format!("  {}", duration(millis)));
    }
    lines.push((Ink::Quiet, line));
    lines
}

impl Chat {
    pub fn new(choice: Choice, cards: Cards, when: When, theme: Theme) -> Self {
        Self {
            choice,
            cards,
            when,
            theme,
            messages: Vec::new(),
            input: composer(""),
            files: Vec::new(),
            running: None,
            overlay: None,
            top: None,
            seen: (0, 0),
            note: None,
            balance: None,
            pictures: false,
            key: None,
            drawn: None,
            estimate: None,
            spent: Micros::ZERO,
        }
    }

    /// Shows a conversation from the disk.
    pub fn show(&mut self, conversation: &Conversation) {
        self.messages = conversation.branch(None).into_iter().map(shown).collect();
        self.spent = conversation.cost();
        self.top = None;
        self.running = None;
    }

    pub fn clear(&mut self) {
        self.messages.clear();
        self.spent = Micros::ZERO;
        self.top = None;
        self.running = None;
    }

    pub fn typed(&self) -> String {
        self.input.lines().join("\n")
    }

    pub fn set_input(&mut self, text: &str) {
        self.input = composer(text);
    }

    /// The last block of code of the last answer that has one.
    pub fn last_code(&self) -> Option<String> {
        let answers = self.messages.iter().rev().filter(|m| m.who != Who::You);
        answers.into_iter().find_map(|message| {
            blance_markdown::parse(&message.text).blocks.iter().rev().find_map(|block| match block {
                blance_markdown::Block::Code { text, .. } => Some(text.clone()),
                _ => None,
            })
        })
    }

    /// The last question, to be changed and sent again.
    pub fn last_question(&self) -> Option<&str> {
        self.messages.iter().rev().find(|m| m.who == Who::You).map(|m| m.text.as_str())
    }

    /// Writes down the end of the newest answer.
    pub fn finish(&mut self, told: &Told) {
        self.running = None;
        if let Some(message) = self.messages.last_mut() {
            message.finish(told);
        }
        self.spent += told.cost.unwrap_or(Micros::ZERO);
        if let Some(receipt) = &told.receipt {
            self.balance = receipt.balance_idr_micro.or(self.balance);
            if let Some(key) = &mut self.key {
                key.left_idr_micro = receipt.key_left_idr_micro;
            }
        }
    }
}

fn shown(message: &blance_client::history::Message) -> Message {
    match &message.said {
        Said::Question { files } => {
            Message::yours(message.text.clone(), files.iter().map(|file| file.name.clone()).collect())
        }
        Said::Answer { model, request, end } => {
            let end = end.as_ref();
            let told = Told {
                stop: end.map_or_else(|| stop::CUT_OFF.to_owned(), |end| end.stop.clone()),
                input_tokens: end.map_or(0, |end| end.input_tokens),
                output_tokens: end.map_or(0, |end| end.output_tokens),
                cost: end.and_then(|end| end.cost),
                millis: end.and_then(|end| end.millis),
                request: *request,
                ..Told::default()
            };
            let mut shown = Message::answer(model.clone());
            shown.text.clone_from(&message.text);
            shown.finish(&told);
            shown
        }
    }
}

fn composer(text: &str) -> TextArea<'static> {
    let mut input = TextArea::new(text.split('\n').map(str::to_owned).collect());
    input.set_wrap_mode(WrapMode::WordOrGlyph);
    input.set_cursor_line_style(ratatui::style::Style::default());
    input.set_placeholder_text("Write a question");
    input.set_placeholder_style(ratatui::style::Style::default().add_modifier(ratatui::style::Modifier::DIM));
    input.move_cursor(ratatui_textarea::CursorMove::Bottom);
    input.move_cursor(ratatui_textarea::CursorMove::End);
    input
}
