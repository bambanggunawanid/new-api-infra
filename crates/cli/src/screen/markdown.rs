//! Markdown in a terminal: how each part looks, and an answer that is printed while it arrives.

use blance_markdown::{Colour, Line, Role, Stream, Style, lines};
use blance_tiles::cells::Depth;
use blance_tiles::colour::{Rgb, Theme, nearest_256};

use super::paint::{Ink, Paint, colours};

/// How a piece of an answer looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look {
    pub fore: Option<Rgb>,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
}

/// The look of a style of `blance-markdown`. The chat and the printed answer use the same one.
pub fn look(style: &Style, theme: Theme) -> Look {
    let dark = theme == Theme::Dark;
    let pick = |light: u32, night: u32| Some(Rgb::hex(if dark { night } else { light }));
    let mut look = Look { bold: style.strong, italic: style.emphasis, strike: style.strike, ..Look::default() };
    match style.role {
        Role::Text => look.underline = style.link.is_some(),
        Role::Heading(level) => {
            look.bold = true;
            look.underline = level == 1;
        }
        Role::TableHead => look.bold = true,
        Role::InlineCode => look.fore = pick(0x8F_2E7A, 0xF0_A6DD),
        Role::Code(colour) => {
            look.fore = match colour {
                Colour::Keyword => pick(0x24_47C8, 0x8F_B0FF),
                Colour::String => pick(0x0B_7A54, 0x7F_DDB6),
                Colour::Number => pick(0xA8_4A00, 0xFF_B070),
                Colour::Comment => pick(0x5F_6673, 0x8C_96A8),
                Colour::Plain => None,
            }
        }
        Role::Marker | Role::QuoteBar | Role::Rule => look.dim = true,
        Role::Address => look.fore = colours(Ink::Link, theme).0,
    }
    look
}

/// A laid-out line with the codes of the terminal.
pub fn paint_line(line: &Line, paint: Paint) -> String {
    let mut out = String::new();
    for span in &line.spans {
        let look = look(&span.style, paint.theme);
        if !paint.has_colours() || look == Look::default() {
            out.push_str(&span.text);
            continue;
        }
        let mut codes: Vec<String> = Vec::new();
        let marks = [(look.bold, 1), (look.dim, 2), (look.italic, 3), (look.underline, 4), (look.strike, 9)];
        codes.extend(marks.iter().filter(|(on, _)| *on).map(|(_, code)| code.to_string()));
        codes.extend(look.fore.map(|c| match paint.depth {
            Depth::True => format!("38;2;{};{};{}", c.0, c.1, c.2),
            _ => format!("38;5;{}", nearest_256(c)),
        }));
        out.push_str(&format!("\u{1b}[{}m{}\u{1b}[0m", codes.join(";"), span.text));
    }
    out
}

/// Lays an answer out while it arrives. Blocks that are finished stay as they are; the last one is written again when more
/// of it comes. What has left the screen at the top cannot be changed any more, so it counts as finished.
pub struct Printer {
    stream: Stream,
    paint: Paint,
    width: usize,
    /// Lines of the unfinished end that may be on the screen at once.
    room: usize,
    /// Blocks that are printed for good.
    finished: usize,
    /// Lines of the block after them that are printed for good.
    fixed: usize,
    /// Lines on the screen that will be written again.
    loose: usize,
    begun: bool,
}

/// Longer lines are hard to read.
const WIDEST: usize = 100;

impl Printer {
    pub fn new(paint: Paint, width: usize, height: usize) -> Self {
        Self {
            stream: Stream::new(),
            paint,
            width: width.min(WIDEST),
            room: height.saturating_sub(2).max(1),
            finished: 0,
            fixed: 0,
            loose: 0,
            begun: false,
        }
    }

    pub fn push(&mut self, piece: &str) {
        self.stream.push(piece);
    }

    /// What to write now, so that everything pushed so far is on the screen.
    pub fn draw(&mut self) -> String {
        let finished = self.stream.finished();
        let blocks = self.stream.blocks().to_vec();
        self.write(&blocks, finished)
    }

    /// What to write at the end.
    pub fn finish(mut self) -> String {
        let stream = std::mem::take(&mut self.stream);
        let blocks = stream.finish().document.blocks;
        let all = blocks.len();
        self.write(&blocks, all)
    }

    fn write(&mut self, blocks: &[blance_markdown::Block], finished: usize) -> String {
        let mut out = String::new();
        if self.loose > 0 {
            // To the beginning of the lines that change, and away with them.
            out.push_str(&format!("\u{1b}[{}A\r\u{1b}[J", self.loose));
            self.loose = 0;
        }
        while self.finished < blocks.len() {
            let block = &blocks[self.finished..=self.finished];
            let mut laid: Vec<String> = Vec::new();
            if self.begun {
                laid.push(String::new());
            }
            laid.extend(lines(block, self.width).iter().map(|line| paint_line(line, self.paint)));
            let done = self.finished < finished;
            // Of a long block only the end can still be changed.
            let keep = if done { laid.len() } else { laid.len().saturating_sub(self.room).max(self.fixed) };
            for line in laid.iter().skip(self.fixed) {
                out.push_str(line);
                out.push('\n');
            }
            if !done {
                self.loose = laid.len().saturating_sub(keep);
                self.fixed = keep.min(laid.len());
                break;
            }
            self.finished += 1;
            self.fixed = 0;
            self.begun = true;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use blance_markdown::{parse, to_plain};
    use proptest::prelude::*;

    use super::*;

    const PLAIN: Paint = Paint { depth: Depth::Plain, theme: Theme::Dark };
    const TEXT: &str = "# Cara hemat\n\nTiga cara, dari **termurah**:\n\n1. Pakai *prompt caching*\n2. Pendekkan jawaban\n\n\
        | Model | Masuk |\n|---|---|\n| Haiku | Rp 1.600 |\n\n```rust\nfn main() {\n    println!(\"halo\");\n}\n```\n\nSelesai.";

    fn on_screen(pieces: &[&str], height: u16) -> String {
        let mut printer = Printer::new(PLAIN, 60, usize::from(height));
        let mut screen = vt100::Parser::new(height.try_into().unwrap(), 60.try_into().unwrap(), 1000);
        let mut feed = |text: String| screen.process(text.replace('\n', "\r\n").as_bytes());
        for piece in pieces {
            printer.push(piece);
            feed(printer.draw());
        }
        feed(printer.finish());
        screen.screen().contents()
    }

    #[test]
    fn colours_name_the_parts() {
        let paint = Paint { depth: Depth::True, theme: Theme::Dark };
        let laid = lines(&parse("**a** `b`").blocks, 40);
        assert_eq!(paint_line(&laid[0], paint), "\u{1b}[1ma\u{1b}[0m \u{1b}[38;2;240;166;221mb\u{1b}[0m");
        assert_eq!(paint_line(&laid[0], PLAIN), "a b");
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(40))]
        #[test]
        fn an_answer_in_pieces_looks_like_the_whole(cuts in prop::collection::vec(1_usize..30, 1..60)) {
            let mut rest = TEXT;
            let mut pieces = Vec::new();
            for cut in cuts {
                let at = rest.floor_char_boundary(cut.min(rest.len()));
                let (piece, after) = rest.split_at(at);
                pieces.push(piece);
                rest = after;
            }
            pieces.push(rest);
            let whole = to_plain(&parse(TEXT), 60);
            let shown = on_screen(&pieces, 40);
            prop_assert_eq!(shown.trim_end(), whole.trim_end());
        }
    }

    #[test]
    fn a_block_higher_than_the_screen_is_not_written_twice() {
        let code: String = (0..50).map(|n| format!("line {n}\n")).collect();
        let text = format!("```\n{code}```\n\nEnd.");
        let pieces: Vec<&str> = text.split_inclusive('\n').collect();
        let mut printer = Printer::new(PLAIN, 60, 10);
        let mut all = String::new();
        for piece in pieces {
            printer.push(piece);
            all.push_str(&printer.draw());
        }
        all.push_str(&printer.finish());
        let mut screen = vt100::Parser::new(200.try_into().unwrap(), 60.try_into().unwrap(), 0);
        screen.process(all.replace('\n', "\r\n").as_bytes());
        let shown = screen.screen().contents();
        for n in 0..50 {
            let wanted = format!("line {n}");
            assert_eq!(shown.lines().filter(|line| line.trim() == wanted).count(), 1, "{wanted} in {shown}");
        }
        assert!(shown.trim_end().ends_with("End."));
    }
}
