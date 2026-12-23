//! Tables in a fixed width.

use crate::lines::{Role, Span, Style, styled};
use crate::tree::{Alignment, Block, Cell, Item, Run, Table};
use crate::wrap::{append, width};

/// Wider tables are hard to read, whatever the screen.
const MAX_WIDTH: usize = 200;
const GAP: usize = 2;
/// The name of a column is repeated in every entry, so a long one is shortened.
const MAX_LABEL: usize = 40;

struct Laid {
    spans: Vec<(String, Style)>,
    width: usize,
}

/// The lines of a table with every row on one line, or nothing if that does not fit.
pub(crate) fn fit(table: &Table, room: usize) -> Option<Vec<Vec<Span>>> {
    let room = room.min(MAX_WIDTH);
    let columns = table.alignments.len();
    let mut widths = vec![0; columns];
    let mut lay = |cells: &[Cell], base: &Style| -> Option<Vec<Laid>> {
        let mut out = Vec::with_capacity(cells.len());
        for (cell, widest) in cells.iter().zip(&mut widths) {
            let spans = styled(cell, base);
            let width: usize = spans.iter().map(|(text, _)| width(text)).sum();
            if width > room {
                return None;
            }
            *widest = width.max(*widest);
            out.push(Laid { spans, width });
        }
        Some(out)
    };
    let head = Style { strong: true, ..Style::of(Role::TableHead) };
    let header = lay(&table.header, &head)?;
    let rows = table.rows.iter().map(|r| lay(r, &Style::default())).collect::<Option<Vec<_>>>()?;
    if widths.iter().sum::<usize>() + GAP * columns.saturating_sub(1) > room {
        return None;
    }

    let mut lines = Vec::with_capacity(rows.len() + 2);
    lines.push(line(header, &widths, &table.alignments));
    let mut rule = Vec::new();
    for (i, w) in widths.iter().enumerate() {
        append(&mut rule, &" ".repeat(if i > 0 { GAP } else { 0 }), &Style::default());
        append(&mut rule, &"─".repeat(*w), &Style::of(Role::Rule));
    }
    lines.push(rule);
    lines.extend(rows.into_iter().map(|r| line(r, &widths, &table.alignments)));
    Some(lines)
}

fn line(cells: Vec<Laid>, widths: &[usize], alignments: &[Alignment]) -> Vec<Span> {
    let mut out = Vec::new();
    // Spaces are written only when something follows them.
    let mut pending = 0;
    for (i, cell) in cells.into_iter().enumerate() {
        let spare = widths[i] - cell.width;
        let before = match alignments[i] {
            Alignment::Right => spare,
            Alignment::Center => spare / 2,
            _ => 0,
        };
        pending += before + if i > 0 { GAP } else { 0 };
        if cell.width > 0 {
            append(&mut out, &" ".repeat(pending), &Style::default());
            pending = 0;
        }
        for (text, style) in cell.spans {
            append(&mut out, &text, &style);
        }
        pending += spare - before;
    }
    out
}

/// A table as a list: one item per row, with the name of the column before each value.
pub(crate) fn entries(table: &Table) -> Vec<Item> {
    let labels: Vec<Option<Run>> = table.header.iter().map(label).collect();
    let entry = |cells: &Vec<Cell>| {
        let values = cells.iter().zip(&labels).filter(|(cell, _)| !cell.is_empty());
        let blocks =
            values.map(|(cell, label)| Block::Paragraph(label.iter().chain(cell).cloned().collect())).collect();
        Item { task: None, blocks }
    };
    if table.rows.is_empty() {
        let names = table.header.iter().filter(|c| !c.is_empty()).cloned().map(Block::Paragraph).collect();
        return vec![Item { task: None, blocks: names }];
    }
    table.rows.iter().filter(|r| !r.is_empty()).map(entry).collect()
}

fn label(cell: &Cell) -> Option<Run> {
    let mut text = String::new();
    let mut chars = cell.iter().flat_map(|r| r.text.chars());
    text.extend(chars.by_ref().take(MAX_LABEL));
    if chars.next().is_some() {
        text.push('…');
    }
    (!text.is_empty()).then(|| Run { text: format!("{text}: "), strong: true, ..Run::default() })
}
