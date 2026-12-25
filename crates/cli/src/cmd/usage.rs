use blance_client::floor::parse_day;
use blance_client::{By as Group, UsageQuery};
use blance_tiles::cells::{Cell as Point, Grid};
use blance_tiles::{Colour, Lang};

use crate::app::App;
use crate::args::{By, Usage};
use crate::fail::Done;
use crate::screen::paint::{Ink, Paint};
use crate::screen::table::{Cell, Column, Table};
use crate::screen::text::{count, plural, rp};

/// Characters of the longest bar.
const BAR: usize = 24;

pub async fn usage(app: &mut App, args: &Usage) -> Done {
    let account = app.account().await?;
    let when = app.when(&account).await?;
    let by = match args.by {
        By::Day => Group::Day,
        By::Model => Group::Model,
        By::Key => Group::Key,
    };
    let query = if args.month {
        UsageQuery::this_month(by, &when.zone, when.now)
    } else {
        UsageQuery::last_days(args.days, by, &when.zone, when.now)
    };
    let report = account.usage(&query).await?;
    if app.out.json {
        return app.out.as_json(&report);
    }
    let period = match (args.month, args.days) {
        (true, _) => "This month".to_owned(),
        (false, 1) => "Today".to_owned(),
        (false, days) => format!("The last {days} days"),
    };
    let total = report.total;
    let mut rest = format!(" for {}", plural(total.requests, "request", "requests"));
    if total.failed > 0 {
        rest.push_str(&format!(", and {} failed", count(total.failed)));
    }
    let (period, spent) = (format!("{period}: "), rp(total.cost_idr_micro));
    app.out.rich(&[(Ink::Usual, &period), (Ink::Strong, &spent), (Ink::Usual, &rest)])?;
    if report.groups.is_empty() {
        return Ok(());
    }
    app.out.line("")?;
    let name = match args.by {
        By::Day => "DAY",
        By::Model => "MODEL",
        By::Key => "KEY",
    };
    let mut table = Table::new(vec![
        Column::new(name).flexible(),
        Column::new("COST").right(),
        Column::new("").leave_out(4),
        Column::new("REQUESTS").right().leave_out(1),
        Column::new("INPUT").right().leave_out(3),
        Column::new("OUTPUT").right().leave_out(2),
    ]);
    let most = report.groups.iter().map(|g| g.usage.cost_idr_micro.get()).max().unwrap_or(0);
    let bars = app.out.term.output && app.out.term.signs;
    for group in &report.groups {
        let name = match (args.by, parse_day(&group.id)) {
            (By::Day, Some(day)) => day.short(Lang::En),
            _ if group.name.is_empty() => group.id.clone(),
            _ => group.name.clone(),
        };
        let cost = group.usage.cost_idr_micro;
        let bar = if bars { bar(cost.get(), most, app.out.paint) } else { Cell::default() };
        let tokens = |n: u64| Cell::new(count(n)).ink(Ink::Quiet);
        table.row(vec![
            Cell::new(name),
            Cell::new(rp(cost)),
            bar,
            Cell::new(count(group.usage.requests)),
            tokens(group.usage.input_tokens),
            tokens(group.usage.output_tokens),
        ]);
    }
    app.out.table(&table)
}

/// A bar of half height, so that there is air between the rows. A cost that is not zero shows.
fn bar(part: i64, most: i64, paint: Paint) -> Cell {
    let whole = i128::from(part.max(0)) * BAR as i128 / i128::from(most.max(1));
    let width = usize::try_from(whole).unwrap_or(0).clamp(usize::from(part > 0), BAR);
    let fore = Some(Colour::Blue.swatch(paint.theme).body);
    let line = Grid { width, cells: vec![Point { glyph: '▄', fore, back: None }; width] }.lines(paint.depth).concat();
    Cell::painted(line, width)
}
