use super::paint::{Ink, Paint, Said};
use super::text::{cut, fill, width, wrap};

/// A list with a head. On a narrow terminal long names are cut first, then the less important columns are left out; when
/// nobody looks, everything stands there whole.
#[derive(Clone, Debug, Default)]
pub struct Table {
    columns: Vec<Column>,
    rows: Vec<Vec<Cell>>,
}

/// One column.
#[derive(Clone, Copy, Debug)]
pub struct Column {
    head: &'static str,
    right: bool,
    /// May be cut.
    flexible: bool,
    /// Is broken into several lines when it is too long.
    wraps: bool,
    /// Says less before it is left out.
    shortens: bool,
    /// The highest one is left out first. 0: never.
    leave_out: u8,
}

/// One cell: a text with an ink, or something that was painted before.
#[derive(Clone, Debug, Default)]
pub struct Cell {
    text: String,
    ink: Ink,
    painted: Option<String>,
    /// For a column that shortens.
    short: String,
}

/// How a column is shown.
#[derive(Clone, Copy)]
struct Fit {
    /// `None`: it is left out.
    wide: Option<usize>,
    short: bool,
}

/// Columns between two columns.
const GAP: usize = 2;
/// Names are cut to this before a column is left out …
const SHORT: usize = 18;
/// … and to this when nothing more can be left out.
const SHORTEST: usize = 8;

impl Column {
    pub const fn new(head: &'static str) -> Self {
        Self { head, right: false, flexible: false, wraps: false, shortens: false, leave_out: 0 }
    }

    /// For numbers.
    pub const fn right(mut self) -> Self {
        self.right = true;
        self
    }

    pub const fn flexible(mut self) -> Self {
        self.flexible = true;
        self
    }

    /// For sentences in the last column.
    pub const fn wraps(mut self) -> Self {
        self.wraps = true;
        self
    }

    pub const fn shortens(mut self) -> Self {
        self.shortens = true;
        self
    }

    pub const fn leave_out(mut self, order: u8) -> Self {
        self.leave_out = order;
        self
    }
}

impl Cell {
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into(), ink: Ink::Usual, painted: None, short: String::new() }
    }

    pub fn ink(mut self, ink: Ink) -> Self {
        self.ink = ink;
        self
    }

    /// What a column that shortens says then.
    pub fn short(mut self, text: impl Into<String>) -> Self {
        self.short = text.into();
        self
    }

    /// `width` columns that have their colours already.
    pub fn painted(painted: String, width: usize) -> Self {
        Self { text: " ".repeat(width), ink: Ink::Usual, painted: Some(painted), short: String::new() }
    }

    /// A state with its shape and its word.
    pub fn state(said: Said, signs: bool) -> Self {
        let text = if signs { format!("{} {}", said.shape, said.word) } else { said.word.to_owned() };
        // Without signs only what went wrong is worth a letter.
        let short = match (signs, said.ink) {
            (true, _) => said.shape.to_string(),
            (false, Ink::Stop) => "x".to_owned(),
            (false, _) => String::new(),
        };
        Self::new(text).ink(said.ink).short(short)
    }
}

impl Table {
    pub fn new(columns: Vec<Column>) -> Self {
        Self { columns, rows: Vec::new() }
    }

    pub fn row(&mut self, cells: Vec<Cell>) {
        self.rows.push(cells);
    }

    /// The lines to print, `most` columns wide.
    pub fn lines(&self, paint: Paint, most: Option<usize>) -> Vec<String> {
        let fits = self.fits(most.unwrap_or(usize::MAX));
        let mut out = Vec::with_capacity(self.rows.len() + 1);
        if self.columns.iter().any(|c| !c.head.is_empty()) {
            let heads = self.columns.iter().map(|c| Cell::new(c.head).ink(Ink::Quiet)).collect::<Vec<_>>();
            out.push(self.one(&heads, &fits, paint));
        }
        for row in &self.rows {
            let long = self.columns.iter().position(|column| column.wraps);
            let parts = long.and_then(|at| Some((at, wrap(&row.get(at)?.text, fits.get(at)?.wide?))));
            let Some((at, parts)) = parts else {
                out.push(self.one(row, &fits, paint));
                continue;
            };
            for (line, part) in parts.into_iter().enumerate() {
                let mut cells = if line == 0 { row.clone() } else { vec![Cell::default(); row.len()] };
                cells[at] = Cell::new(part).ink(row[at].ink);
                out.push(self.one(&cells, &fits, paint));
            }
        }
        out
    }

    fn one(&self, row: &[Cell], fits: &[Fit], paint: Paint) -> String {
        let mut line = String::new();
        let last = fits.iter().rposition(|fit| fit.wide.is_some());
        for (at, ((cell, column), fit)) in row.iter().zip(&self.columns).zip(fits).enumerate() {
            let Some(wide) = fit.wide else { continue };
            if at > 0 && fits[..at].iter().any(|fit| fit.wide.is_some()) {
                line.push_str(&" ".repeat(GAP));
            }
            if let Some(painted) = &cell.painted {
                line.push_str(painted);
                line.push_str(&" ".repeat(wide.saturating_sub(width(&cell.text))));
                continue;
            }
            let text = if fit.short { &cell.short } else { &cell.text };
            // A word that is too long for a sentence is an address or a number. It stays whole.
            let text = if column.wraps { text.clone() } else { cut(text, wide) };
            // No spaces at the end of a line: people copy it.
            let missing = if Some(at) == last && !column.right {
                String::new()
            } else {
                fill("", wide.saturating_sub(width(&text)), false)
            };
            let text = paint.ink(cell.ink, &text);
            line.push_str(&if column.right { missing + &text } else { text + &missing });
        }
        line.truncate(line.trim_end().len());
        line
    }

    fn natural(&self, at: usize, short: bool) -> usize {
        if short {
            return self.rows.iter().filter_map(|row| row.get(at)).map(|cell| width(&cell.short)).max().unwrap_or(0);
        }
        let cells = self.rows.iter().filter_map(|row| row.get(at)).map(|cell| width(&cell.text));
        cells.chain([width(self.columns[at].head)]).max().unwrap_or(0)
    }

    fn fits(&self, most: usize) -> Vec<Fit> {
        // A column without any content says nothing.
        let empty = |at: usize| {
            !self.rows.is_empty() && self.rows.iter().all(|row| row.get(at).is_none_or(|cell| cell.text.is_empty()))
        };
        let all = 0..self.columns.len();
        let mut fits: Vec<Fit> =
            all.clone().map(|at| Fit { wide: (!empty(at)).then(|| self.natural(at, false)), short: false }).collect();
        loop {
            let used: usize = fits.iter().filter_map(|fit| fit.wide).map(|w| w + GAP).sum();
            let over = used.saturating_sub(GAP).saturating_sub(most);
            if over == 0 {
                return fits;
            }
            let long = all.clone().find(|&at| self.columns[at].wraps && fits[at].wide.is_some_and(|w| w > SHORT));
            if let Some(at) = long {
                fits[at].wide = fits[at].wide.map(|w| w.saturating_sub(over).max(SHORT));
                continue;
            }
            let shrink = |fits: &mut Vec<Fit>, least: usize| {
                let widest = all
                    .clone()
                    .filter(|&at| self.columns[at].flexible && fits[at].wide.is_some_and(|w| w > least))
                    .max_by_key(|&at| fits[at].wide);
                if let Some(at) = widest {
                    fits[at].wide = fits[at].wide.map(|w| w.saturating_sub(over).max(least));
                }
                widest.is_some()
            };
            let last = |fits: &[Fit], short: bool| {
                all.clone()
                    .filter(|&at| fits[at].wide.is_some() && self.columns[at].leave_out > 0)
                    .filter(|&at| self.columns[at].shortens == short)
                    .max_by_key(|&at| self.columns[at].leave_out)
            };
            let shorten =
                all.clone().find(|&at| self.columns[at].shortens && !fits[at].short && fits[at].wide.is_some());
            // Long names are cut a little, less important columns go, states say less, names are cut more, states go.
            let unimportant = last(&fits, false);
            if (unimportant.is_some() || shorten.is_some()) && shrink(&mut fits, SHORT) {
                continue;
            }
            if let Some(at) = unimportant {
                fits[at].wide = None;
            } else if let Some(at) = shorten {
                fits[at] = Fit { wide: Some(self.natural(at, true)).filter(|wide| *wide > 0), short: true };
            } else if shrink(&mut fits, SHORTEST) {
                continue;
            } else if let Some(at) = last(&fits, true) {
                fits[at].wide = None;
            } else {
                return fits;
            }
            // There is room again for the names.
            for (at, fit) in fits.iter_mut().enumerate() {
                if self.columns[at].flexible && fit.wide.is_some() {
                    fit.wide = Some(self.natural(at, false));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use blance_tiles::cells::Depth;
    use blance_tiles::colour::Theme;

    use super::*;

    const PLAIN: Paint = Paint { depth: Depth::Plain, theme: Theme::Dark };

    fn table() -> Table {
        let mut table = Table::new(vec![
            Column::new("NAME").flexible(),
            Column::new("SPENT").right(),
            Column::new("CAP").leave_out(1),
            Column::new("LAST USED").leave_out(2),
        ]);
        for (name, spent) in [("production-backend-in-jakarta", "Rp 81.000"), ("ci", "Rp 5")] {
            table.row([name, spent, "Rp 100.000 per month", "today 16:54"].map(Cell::new).to_vec());
        }
        table
    }

    #[test]
    fn columns_stand_under_each_other() {
        let lines = table().lines(PLAIN, None);
        assert_eq!(
            lines,
            [
                "NAME                               SPENT  CAP                   LAST USED",
                "production-backend-in-jakarta  Rp 81.000  Rp 100.000 per month  today 16:54",
                "ci                                  Rp 5  Rp 100.000 per month  today 16:54",
            ]
        );
    }

    #[test]
    fn a_narrow_terminal_loses_the_less_important_columns() {
        for most in 21..90 {
            let lines = table().lines(PLAIN, Some(most));
            assert!(lines.iter().all(|line| width(line) <= most), "{most}: {lines:#?}");
            assert!(lines[2].contains("ci") && lines[2].contains("Rp 5"), "{lines:#?}");
        }
        assert_eq!(table().lines(PLAIN, Some(40))[1], "production-backend-in-jakarta  Rp 81.000");
    }

    #[test]
    fn a_state_becomes_its_shape_before_it_is_left_out() {
        let mut table = Table::new(vec![
            Column::new("WHEN"),
            Column::new("STATE").shortens().leave_out(1),
            Column::new("NUMBER").leave_out(2),
        ]);
        let failed = Said { shape: '▼', word: "The model did not answer", ink: Ink::Stop };
        table.row(vec![Cell::new("today 16:47"), Cell::state(failed, true), Cell::new("req_1")]);
        assert_eq!(table.lines(PLAIN, Some(40))[1], "today 16:47  ▼ The model did not answer");
        assert_eq!(table.lines(PLAIN, Some(30)), ["WHEN", "today 16:47  ▼"]);
        assert_eq!(table.lines(PLAIN, Some(11))[1], "today 16:47");
    }

    #[test]
    fn a_sentence_goes_on_below_itself() {
        let mut table = Table::new(vec![Column::new(""), Column::new("").wraps()]);
        table.row(vec![Cell::new("It may"), Cell::new("read the account, see keys, change keys")]);
        table.row(vec![Cell::new("Id"), Cell::new("key_with_a_long_number")]);
        assert_eq!(
            table.lines(PLAIN, Some(30)),
            ["It may  read the account, see", "        keys, change keys", "Id      key_with_a_long_number"]
        );
    }

    #[test]
    fn a_column_without_content_is_left_out() {
        let mut table = Table::new(vec![Column::new("A"), Column::new("B"), Column::new("C")]);
        table.row(vec![Cell::new("1"), Cell::new(""), Cell::new("3")]);
        assert_eq!(table.lines(PLAIN, None), ["A  C", "1  3"]);
    }
}
