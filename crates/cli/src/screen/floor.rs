//! The floor of tiles in a terminal.

use blance_client::floor::Drawn;
use blance_tiles::cells::{self, Depth, Look};
use blance_tiles::{Fill, Floor, LabelRule, Place, Share};

use super::paint::{Ink, Paint};
use super::table::{Cell, Column, Table};
use super::term::Term;
use super::text::{plural, rp};

/// The widest floor. On a wider screen it would only become flat.
const WIDEST: usize = 100;
/// Below this a floor is no picture any more.
const NARROWEST: usize = 24;
const ROWS: u32 = 8;
/// Room for the names of days when a tile is two characters wide.
pub const FIGURES: LabelRule = LabelRule::Beside { letter: 0.5, air: 0.5 };

/// The floor for this terminal: laid, and as lines. `None` where a picture makes no sense.
pub struct Picture {
    pub floor: Floor,
    look: Look,
    lines: Vec<String>,
}

impl Picture {
    pub fn new(drawn: &Drawn, term: &Term, paint: Paint) -> Option<Self> {
        if !term.output || term.dumb || term.width < NARROWEST {
            return None;
        }
        let width = u32::try_from(term.width.min(WIDEST)).unwrap_or(80);
        let rows = if term.height < 20 { ROWS / 2 } else { ROWS };
        // A tile with colours is two characters wide, so that it is square.
        let (look, place) = match (paint.depth, term.signs) {
            (Depth::Plain, true) => (Look::Letters, Place::terminal(width, rows)),
            (_, false) => (Look::Ascii, Place::terminal(width, rows)),
            _ => (Look::Figures, Place { labels: FIGURES, ..Place::terminal(width / 2, rows) }),
        };
        let floor = Floor::lay(&drawn.account, &place);
        let grid = cells::floor(&floor, look, paint.theme);
        let days = cells::day_line_over(&floor, grid.width);
        let mut lines = vec![paint.ink(Ink::Quiet, &days)];
        lines.extend(grid.lines(paint.depth));
        Some(Self { floor, look, lines })
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// What each pattern means, with its amount.
    pub fn legend(&self, drawn: &Drawn, running: u32, paint: Paint) -> Table {
        let mut table = Table::new(vec![
            Column::new(""),
            Column::new("").flexible(),
            Column::new("").right(),
            Column::new("").leave_out(1),
        ]);
        for share in self.floor.legend.iter().filter(|share| share.fill != Fill::Empty) {
            let (name, more) = words(share, drawn, running);
            let sign = self.sign(share.fill, paint);
            table.row(vec![sign, Cell::new(name), Cell::new(rp(share.amount)), Cell::new(more).ink(Ink::Quiet)]);
        }
        table
    }

    fn sign(&self, fill: Fill, paint: Paint) -> Cell {
        let grid = match self.look {
            Look::Figures => cells::swatch(fill, 4, paint.theme),
            look => cells::Grid { width: 1, cells: vec![cells::sign(fill, look, paint.theme)] },
        };
        Cell::painted(grid.lines(paint.depth).concat(), grid.width)
    }
}

fn words(share: &Share, drawn: &Drawn, running: u32) -> (String, String) {
    match share.fill {
        Fill::Gold => ("Free".to_owned(), String::new()),
        Fill::Held => {
            let by = format!("by {}", plural(u64::from(running), "running request", "running requests"));
            ("Held for now".to_owned(), if running == 0 { String::new() } else { by })
        }
        Fill::Key(_) => {
            let name = share.key.and_then(|key| drawn.name(key));
            (name.unwrap_or("A deleted key").to_owned(), String::new())
        }
        _ if share.keys == 0 => ("Earlier spending".to_owned(), String::new()),
        _ => ("Other keys".to_owned(), plural(u64::from(share.keys), "key", "keys")),
    }
}
