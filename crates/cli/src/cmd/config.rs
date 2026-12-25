use blance_client::config::NAMES;

use super::account::quiet;
use crate::app::App;
use crate::args::Settings;
use crate::fail::Done;
use crate::screen::paint::Ink;
use crate::screen::table::{Cell, Column, Table};

pub fn run(app: &mut App, what: Option<Settings>) -> Done {
    match what {
        None => all(app),
        Some(Settings::Get { name }) => {
            let value = app.config.get(&name)?;
            if app.out.json { app.out.as_json(&serde_json::json!({ name: value })) } else { app.out.line(&value) }
        }
        Some(Settings::Set { name, value }) => {
            app.config.set(&name, &value)?;
            let now = app.config.get(&name)?;
            if app.out.json {
                return app.out.as_json(&serde_json::json!({ name: now }));
            }
            app.out.say(&if value.trim().is_empty() {
                format!("{name} has its usual value again.")
            } else {
                format!("{name} is now {now}.")
            })
        }
        Some(Settings::Path) => {
            let path = app.config.path().display().to_string();
            if app.out.json { app.out.as_json(&serde_json::json!({ "path": path })) } else { app.out.line(&path) }
        }
    }
}

const fn meaning(name: &str) -> &'static str {
    match name.as_bytes() {
        b"model" => "The model when none is named",
        b"theme" => "auto, light, dark or none",
        b"save_history" => "Keep conversations on this computer",
        b"update_check" => "Look for a new version once a day",
        _ => "Another folder for conversations",
    }
}

fn all(app: &mut App) -> Done {
    if app.out.json {
        let values: Result<serde_json::Map<_, _>, _> = NAMES
            .iter()
            .map(|name| Ok::<_, crate::fail::Failure>(((*name).to_owned(), app.config.get(name)?.into())))
            .collect();
        return app.out.as_json(&values?);
    }
    let mut table = Table::new(vec![Column::new("SETTING"), Column::new("VALUE"), Column::new("MEANING").leave_out(1)]);
    for name in NAMES {
        table.row(vec![Cell::new(name), Cell::new(app.config.get(name)?).ink(Ink::Strong), quiet(meaning(name))]);
    }
    app.out.table(&table)?;
    app.out.say_in(
        Ink::Quiet,
        &format!("In {}. Change one: blance config set model MODEL", app.places.short(app.config.path())),
    )
}
