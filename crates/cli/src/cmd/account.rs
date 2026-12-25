use blance_client::floor::Drawn;
use blance_common::Zone;
use blance_shapes::{Floor, Scope};
use blance_tiles::{Forecast, Lang};
use serde::Serialize;

use crate::app::App;
use crate::fail::Done;
use crate::screen::floor::Picture;
use crate::screen::paint::Ink;
use crate::screen::table::{Cell, Column, Table};
use crate::screen::text::{cap, plural, rp};

pub async fn whoami(app: &mut App) -> Done {
    let account = app.account().await?;
    let me = account.me().await?;
    if app.out.json {
        return app.out.as_json(&me);
    }
    let origin = app.origin()?;
    let name = if me.display_name.is_empty() { &me.username } else { &me.display_name };
    let mail = me.email.as_deref().unwrap_or("no e-mail address");
    app.out.line(&format!("{}  {mail}", app.out.paint.ink(Ink::Strong, name)))?;
    let mut table = facts();
    table.row(vec![quiet("Site"), Cell::new(origin.authority())]);
    if let Some(device) = &me.device {
        table.row(vec![quiet("This computer"), Cell::new(&device.name)]);
        // The names of keys need their own right.
        if let Some(id) = device.key_id
            && let Ok(key) = account.key(id).await
        {
            let cap = cap(key.cap_idr_micro, key.cap_period);
            table.row(vec![quiet("It may spend"), Cell::new(format!("{cap}, {} left", rp(key.left_idr_micro)))]);
        }
    }
    let rights: Vec<&str> = me.scopes.iter().map(|scope| right(*scope)).collect();
    table.row(vec![quiet("It may"), Cell::new(rights.join(", "))]);
    app.out.table(&table)
}

/// Two columns: a name and what belongs to it.
pub fn facts() -> Table {
    Table::new(vec![Column::new(""), Column::new("").wraps()])
}

pub fn quiet(text: &str) -> Cell {
    Cell::new(text).ink(Ink::Quiet)
}

const fn right(scope: Scope) -> &'static str {
    match scope {
        Scope::AccountRead => "read the account",
        Scope::KeysRead => "see keys",
        Scope::KeysWrite => "change keys",
    }
}

/// The balance for programs.
#[derive(Serialize)]
struct Told<'a> {
    balance_idr_micro: blance_money::Micros,
    free_idr_micro: blance_money::Micros,
    held_idr_micro: blance_money::Micros,
    running_requests: u32,
    pace_idr_micro: blance_money::Micros,
    lasts_until: Option<String>,
    floor: &'a Floor,
}

pub async fn balance(app: &mut App) -> Done {
    let account = app.account().await?;
    let floor = account.floor(None).await?;
    let zone = Zone::parse(&floor.time_zone).unwrap_or_else(|_| Zone::jakarta());
    let drawn = Drawn::new(&floor, &zone);
    let balance = drawn.account.balance;
    if app.out.json {
        return app.out.as_json(&Told {
            balance_idr_micro: balance,
            free_idr_micro: floor.free_idr_micro,
            held_idr_micro: floor.held_idr_micro,
            running_requests: floor.running_requests,
            pace_idr_micro: floor.pace_idr_micro,
            lasts_until: floor.lasts_until.map(|at| at.rfc3339()),
            floor: &floor,
        });
    }
    let forecast = drawn.account.forecast();
    let Some(picture) = Picture::new(&drawn, &app.out.term, app.out.paint) else {
        return numbers(app, &floor, &drawn, forecast);
    };
    let paint = app.out.paint;
    let number = if paint.has_colours() { format!(" {} ", rp(balance)) } else { rp(balance) };
    app.out.line(&format!("{} left", paint.ink(Ink::Gold, &number)))?;
    app.out.sentence(Ink::Usual, &forecast.sentence(Lang::En).replace('\u{a0}', " "))?;
    if floor.held_idr_micro.is_positive() {
        app.out.sentence(Ink::Usual, &held(&floor))?;
    }
    app.out.line("")?;
    app.out.lines(picture.lines())?;
    let unit = format!("One tile is {}.", rp(picture.floor.unit));
    app.out.sentence(Ink::Quiet, &unit)?;
    app.out.line("")?;
    let legend = picture.legend(&drawn, floor.running_requests, paint);
    app.out.table(&legend)?;
    low(app, &floor)
}

fn held(floor: &Floor) -> String {
    let running = plural(u64::from(floor.running_requests), "running request", "running requests");
    let (free, held) = (rp(floor.free_idr_micro), rp(floor.held_idr_micro));
    format!("{free} is free. {held} is held by {running}.")
}

/// Without a picture: the same facts under each other.
fn numbers(app: &mut App, floor: &Floor, drawn: &Drawn, forecast: Forecast) -> Done {
    let mut table = Table::new(vec![Column::new(""), Column::new("").right(), Column::new("")]);
    let line = |name: &str, amount, more: String| vec![Cell::new(name), Cell::new(rp(amount)), Cell::new(more)];
    table.row(line("Balance", drawn.account.balance, String::new()));
    table.row(line("Free", floor.free_idr_micro, String::new()));
    let running = u64::from(floor.running_requests);
    let more = if running == 0 { String::new() } else { plural(running, "running request", "running requests") };
    table.row(line("Held", floor.held_idr_micro, more));
    app.out.table(&table)?;
    app.out.line(&forecast.sentence(Lang::En).replace('\u{a0}', " "))?;
    low(app, floor)
}

/// Nothing is left: say where credit comes from.
fn low(app: &mut App, floor: &Floor) -> Done {
    if floor.free_idr_micro.is_positive() || floor.held_idr_micro.is_positive() {
        return Ok(());
    }
    let page = app.origin()?.at("/app/money");
    app.out.say(&format!("Add credit: {page}"))
}
