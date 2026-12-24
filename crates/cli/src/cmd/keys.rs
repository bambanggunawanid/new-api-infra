use blance_client::Account;
use blance_common::{Id, Key as KeyRef};
use blance_shapes::{CapPeriod, Code, Key, KeyChange, KeyKind, KeyState, KeySwitch, NewKey, Page};
use blance_tiles::cells::{self, Cell as Point, Look};
use blance_tiles::{Fill, Slot};

use super::account::{facts, quiet};
use super::room::{self, Need};
use crate::app::App;
use crate::args::Keys;
use crate::fail::{Done, Failure};
use crate::screen::paint::{Ink, Paint, Said, key_state};
use crate::screen::table::{Cell, Column, Table};
use crate::screen::text::{cap, meant, plural, rp};
use crate::screen::when::When;

pub async fn run(app: &mut App, what: Option<Keys>) -> Done {
    let account = app.account().await?;
    match what.unwrap_or(Keys::List) {
        Keys::List => list(app, &account).await,
        Keys::Create { name, cap, period, models } => {
            let new = NewKey {
                name,
                cap_idr_micro: cap,
                cap_period: period.into(),
                models: (!models.is_empty()).then_some(models),
                addresses: None,
                expires_at: None,
            };
            create(app, &account, new).await
        }
        Keys::Show { name } => {
            let key = find(app, &account, &name).await?;
            show(app, &account, &key).await
        }
        Keys::Cap { name, cap, period } => {
            let key = find(app, &account, &name).await?;
            let period = period.map(CapPeriod::from);
            set_cap(
                app,
                &account,
                &key,
                KeyChange { cap_idr_micro: Some(cap), cap_period: period, ..KeyChange::default() },
            )
            .await
        }
        Keys::Pause { name } => {
            let key = find(app, &account, &name).await?;
            let key = account.switch_key(key.id, KeySwitch::Paused).await?;
            tell(app, &key, &format!("Paused \"{}\". Programs that use it are refused.", key.name))
        }
        Keys::Resume { name } => {
            let key = find(app, &account, &name).await?;
            let key = account.switch_key(key.id, KeySwitch::Working).await?;
            tell(app, &key, &format!("\"{}\" works again, with {} left.", key.name, rp(key.left_idr_micro)))
        }
        Keys::Delete { name } => delete(app, &account, &name).await,
        Keys::Reveal { name } => {
            let key = find(app, &account, &name).await?;
            reveal(app, &key)
        }
    }
}

/// After a change: the key for programs, a sentence for people.
fn tell(app: &mut App, key: &Key, words: &str) -> Done {
    if app.out.json { app.out.as_json(key) } else { app.out.say(words) }
}

/// Finds a key by its name or its id. A name that two keys have is not guessed.
async fn find(app: &mut App, account: &Account, name: &str) -> Done<Key> {
    if let Ok(id) = name.parse::<Id<KeyRef>>() {
        return account.key(id).await.map_err(|error| {
            if error.is(Code::NotFound) {
                return Failure::failed("not_found", format!("There is no key {id}."))
                    .todo("See them all: blance keys");
            }
            error.into()
        });
    }
    let keys = account.keys().await?.keys;
    app.remember(|known| known.set_keys(&keys)).await;
    let exactly: Vec<&Key> = keys.iter().filter(|key| key.name == name).collect();
    let nearly: Vec<&Key> = keys.iter().filter(|key| key.name.to_lowercase() == name.to_lowercase()).collect();
    match (exactly.as_slice(), nearly.as_slice()) {
        ([key], _) | ([], [key]) => Ok((*key).clone()),
        ([], []) => {
            let near = meant(name, keys.iter().map(|key| key.name.as_str()));
            let todo =
                near.map_or_else(|| "See them all: blance keys".to_owned(), |near| format!("Did you mean \"{near}\"?"));
            Err(Failure::failed("not_found", format!("There is no key \"{}\".", blance_client::one_line(name)))
                .todo(todo))
        }
        (many, others) => {
            let many = if many.is_empty() { others } else { many };
            let ids: Vec<String> =
                many.iter().map(|key| format!("{} ({})", key.id, cap(key.cap_idr_micro, key.cap_period))).collect();
            let what = format!("{} keys have the name \"{name}\".", many.len());
            Err(Failure::usage(what).todo(format!("Use the id instead of the name: {}", ids.join(", "))))
        }
    }
}

/// Below this width names, states and amounts do not fit beside each other.
const NARROW: usize = 78;

/// What needs somebody comes first.
const fn need(state: KeyState) -> u8 {
    match state {
        KeyState::Blocked => 0,
        KeyState::AtCap => 1,
        KeyState::Expired => 2,
        KeyState::NearCap => 3,
        KeyState::Working | KeyState::Unused => 4,
        KeyState::Paused => 5,
    }
}

async fn list(app: &mut App, account: &Account) -> Done {
    let page = account.keys().await?;
    let mut keys = page.keys;
    app.remember(|known| known.set_keys(&keys)).await;
    if app.out.json {
        return app.out.as_json(&Page::whole(keys));
    }
    if keys.is_empty() {
        return app.out.say("There is no key yet. Create one: blance keys create my-app --cap 50.000");
    }
    let when = app.when(account).await?;
    keys.sort_by_key(|key| need(key.state));
    let stopped = keys.iter().filter(|key| need(key.state) <= 2).count() as u64;
    let near = keys.iter().filter(|key| key.state == KeyState::NearCap).count() as u64;
    let all = plural(keys.len() as u64, "key", "keys");
    let mut rest = String::new();
    for (number, words) in [(stopped, "stopped"), (near, "near its cap")] {
        if number > 0 {
            rest.push_str(&format!(", {number} {words}"));
        }
    }
    app.out.rich(&[(Ink::Strong, &all), (Ink::Usual, &rest)])?;
    app.out.line("")?;
    if app.out.width().is_some_and(|width| width < NARROW) {
        let table = narrow(&keys, app.out.paint, app.out.term.signs);
        app.out.table(&table)?;
        return more(app, page.complete);
    }
    let bars = app.out.term.output && app.out.term.signs && app.out.paint.has_colours();
    let mut table = Table::new(vec![
        Column::new(""),
        Column::new("NAME").flexible(),
        Column::new("STATE"),
        Column::new("SPENT").right().leave_out(2),
        Column::new("").leave_out(4),
        Column::new("CAP").leave_out(3),
        Column::new("LAST USED").leave_out(5),
    ]);
    for key in &keys {
        let paint = app.out.paint;
        table.row(vec![
            Cell::painted(paint.sign(Slot(key.tile)), if paint.has_colours() { 3 } else { 1 }),
            Cell::new(&key.name),
            Cell::state(key_state(key.state), app.out.term.signs),
            Cell::new(rp(key.spent_idr_micro)),
            if bars { bar(key, paint) } else { Cell::default() },
            Cell::new(cap(key.cap_idr_micro, key.cap_period)),
            Cell::new(last_used(key, &when)).ink(Ink::Quiet),
        ]);
    }
    app.out.table(&table)?;
    more(app, page.complete)
}

fn more(app: &mut App, complete: bool) -> Done {
    if complete {
        Ok(())
    } else {
        app.out.warn("There are more keys than this list shows. See them all on the website.")
    }
}

/// Where the wide list would lose the amounts: what is left of each key, and its state in one word.
fn narrow(keys: &[Key], paint: Paint, signs: bool) -> Table {
    let mut table = Table::new(vec![
        Column::new(""),
        Column::new("NAME").flexible(),
        Column::new("LEFT").right(),
        Column::new("STATE"),
    ]);
    for key in keys {
        let said = Said { word: one_word(key.state), ..key_state(key.state) };
        table.row(vec![
            Cell::painted(paint.sign(Slot(key.tile)), if paint.has_colours() { 3 } else { 1 }),
            Cell::new(&key.name),
            Cell::new(rp(key.left_idr_micro)),
            Cell::state(said, signs),
        ]);
    }
    table
}

const fn one_word(state: KeyState) -> &'static str {
    match state {
        KeyState::Blocked => "Stopped",
        KeyState::AtCap => "At cap",
        KeyState::Expired => "Expired",
        KeyState::NearCap => "Near cap",
        KeyState::Working => "Working",
        KeyState::Unused => "Unused",
        KeyState::Paused => "Paused",
    }
}

fn last_used(key: &Key, when: &When) -> String {
    key.last_used_at.map(|at| when.moment(at)).unwrap_or_default()
}

/// How much of the cap is spent: the key's colour, then held money, then gold for what is left.
fn bar(key: &Key, paint: Paint) -> Cell {
    const WIDTH: u32 = 16;
    let fill = if need(key.state) <= 2 { Fill::Stopped } else { Fill::Key(Slot(key.tile)) };
    let mut grid =
        cells::bar(key.spent_idr_micro, key.held_idr_micro, key.cap_idr_micro, fill, WIDTH, Look::Half, paint.theme);
    for cell in &mut grid.cells {
        *cell = Point { glyph: '▄', fore: cell.back, back: None };
    }
    Cell::painted(grid.lines(paint.depth).concat(), grid.width)
}

async fn create(app: &mut App, account: &Account, mut new: NewKey) -> Done {
    if new.cap_idr_micro.is_none() && app.out.term.input {
        new.cap_idr_micro =
            app.ask_amount(&format!("The most \"{}\" may spend {}, in rupiah:", new.name, period(new.cap_period)))?;
    }
    if new.cap_idr_micro.is_none() {
        return Err(Failure::usage("Every key needs a cap.")
            .todo(format!("For example: blance keys create {} --cap 50.000", shell_word(&new.name))));
    }
    let part = new.cap_idr_micro.unwrap_or_default();
    let need = Need { key: None, name: &new.name, part, period: new.cap_period, on_the_website: true };
    let (created, _) = room::with(app, account, need, async || account.create_key(&new).await).await?;
    if app.out.json {
        return app.out.as_json(&created);
    }
    let key = &created.key;
    app.out.say(&format!(
        "Created the key \"{}\" with a cap of {}.",
        key.name,
        cap(key.cap_idr_micro, key.cap_period)
    ))?;
    // Only this line goes to standard output, so that a script can take it.
    app.out.line(&blance_client::one_line(&created.secret))?;
    app.out.say(&format!("See it again: blance keys reveal {}", shell_word(&key.name)))
}

const fn period(period: CapPeriod) -> &'static str {
    crate::screen::text::period_words(period)
}

/// A name as it must be typed in a shell.
pub(super) fn shell_word(name: &str) -> String {
    let plain = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    if plain { name.to_owned() } else { format!("\"{}\"", name.replace(['"', '\\', '$', '`'], "")) }
}

async fn show(app: &mut App, account: &Account, key: &Key) -> Done {
    if app.out.json {
        return app.out.as_json(key);
    }
    let when = app.when(account).await?;
    let paint = app.out.paint;
    let said = key_state(key.state);
    let word = if app.out.term.signs { format!("{} {}", said.shape, said.word) } else { said.word.to_owned() };
    let name = paint.ink(Ink::Strong, &key.name);
    app.out.line(&format!("{} {name}  {}", paint.sign(Slot(key.tile)), paint.ink(said.ink, &word)))?;
    let left = format!("{} left of {}.", rp(key.left_idr_micro), cap(key.cap_idr_micro, key.cap_period));
    app.out.sentence(Ink::Usual, &left)?;
    app.out.line("")?;
    let mut table = facts();
    let mut fact = |name: &str, text: String| table.row(vec![quiet(name), Cell::new(text)]);
    fact("Spent", rp(key.spent_idr_micro));
    if key.held_idr_micro.is_positive() {
        fact("Held", rp(key.held_idr_micro));
    }
    if let Some(at) = key.period_ends_at {
        fact("Starts again", when.moment(at));
    }
    fact("Begins with", format!("{}…{}", key.prefix, key.last4));
    let made = match key.kind {
        KeyKind::Normal => None,
        KeyKind::Playground => Some("Try on the website"),
        KeyKind::Device => Some("A program of ours on a computer"),
        KeyKind::Telegram => Some("Telegram"),
    };
    if let Some(made) = made {
        fact("Used by", made.to_owned());
    }
    if let Some(models) = &key.models {
        fact("Only these models", models.join(", "));
    }
    if let Some(addresses) = &key.addresses {
        fact("Only from", addresses.join(", "));
    }
    if let Some(at) = key.expires_at {
        fact("Expires", when.date(at));
    }
    if key.last_used_at.is_some() {
        fact("Last used", last_used(key, &when));
    }
    fact("Id", key.id.to_string());
    app.out.table(&table)?;
    let name = shell_word(&key.name);
    match key.state {
        KeyState::AtCap | KeyState::NearCap => app.out.say(&format!("\nRaise the cap: blance keys cap {name} AMOUNT")),
        KeyState::Paused => app.out.say(&format!("\nLet it run again: blance keys resume {name}")),
        KeyState::Blocked => app.out.say("\nIt was stopped by us. Contact support."),
        _ => Ok(()),
    }
}

async fn set_cap(app: &mut App, account: &Account, key: &Key, change: KeyChange) -> Done {
    let change = KeyChange { version: key.version, ..change };
    let period = change.cap_period.unwrap_or(key.cap_period);
    let need = Need::of_cap(key, change.cap_idr_micro.unwrap_or(key.cap_idr_micro), period);
    let (new, _) = room::with(app, account, need, async || account.change_key(key.id, &change).await).await?;
    let was = cap(key.cap_idr_micro, key.cap_period);
    let words = format!("The cap of \"{}\" is now {}. It was {was}.", new.name, cap(new.cap_idr_micro, new.cap_period));
    tell(app, &new, &words)?;
    if new.state == KeyState::AtCap {
        app.out.say("The key has spent more than that already, so it stays stopped.")?;
    }
    Ok(())
}

async fn delete(app: &mut App, account: &Account, name: &str) -> Done {
    let key = find(app, account, name).await?;
    let question =
        format!("Delete the key \"{}\"? Programs that use it stop working, and it cannot be brought back.", key.name);
    if !app.confirm(&question)? {
        return app.out.say("Nothing was deleted.");
    }
    account.delete_key(key.id).await?;
    if app.out.json {
        return app.out.as_json(&serde_json::json!({"deleted": key.id}));
    }
    app.out.say(&format!("Deleted \"{}\".", key.name))
}

/// No program can read a key again: its page asks for the password first (35-security.md 5).
fn reveal(app: &mut App, key: &Key) -> Done {
    let page = app.origin()?.at(&format!("/app/keys/{}", key.id));
    if app.out.json {
        return app.out.as_json(&serde_json::json!({"page": page}));
    }
    if app.open(&page)? {
        app.out.say("The browser opens the page of this key. Choose Reveal there.")?;
    } else {
        app.out.say("Open this page and choose Reveal:")?;
    }
    app.out.line(&page)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_written_so_that_a_shell_takes_it() {
        assert_eq!(shell_word("my-app"), "my-app");
        assert_eq!(shell_word("codex on budi"), "\"codex on budi\"");
        assert_eq!(shell_word("$(rm -rf /)"), "\"(rm -rf /)\"");
    }
}
