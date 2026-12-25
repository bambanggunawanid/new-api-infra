//! `/opt/blance/.env`: only this tool reads it. The server and the bot get their own files with what they need.

mod check;
pub mod names;
mod split;

#[cfg(test)]
pub use check::tests;
pub use check::{Contacts, Host, Report, check};
pub use split::{accept, accept_for, give_back, has_other_master_keys, split, write};

use blance_common::{Env, Problem};

use crate::files::Files;
use crate::layout::Layout;
use crate::trouble::{Result, Trouble};

/// Reads the settings file. A line that cannot be read is among the problems of [`check`] and hides nothing else.
pub fn read(files: &dyn Files, layout: &Layout) -> Result<Env> {
    let path = layout.env();
    let Some(text) = files.text(&path)? else {
        return Err(Trouble::new(format!("{} does not exist.", path.display()))
            .next("sudo bash /opt/blance/host/bootstrap.sh makes it from .env.example"));
    };
    Ok(Env::parse(&text))
}

/// The settings of the last deploy that worked, for going back and for work that must not stop because of a typing error.
pub fn good(files: &dyn Files, layout: &Layout) -> Option<(Env, Host)> {
    let env = Env::parse(&files.text(&layout.good_env()).ok()??);
    let host = check(&env).host?;
    Some((env, host))
}

/// Reads and checks. Used by every command that is about to change something.
pub fn load(files: &dyn Files, layout: &Layout) -> Result<(Env, Host)> {
    let env = read(files, layout)?;
    let report = check(&env);
    match report.host {
        Some(host) if report.problems.is_empty() => Ok((env, host)),
        _ => Err(wrong(&report.problems)),
    }
}

fn wrong(problems: &[Problem]) -> Trouble {
    let list: Vec<String> = problems.iter().map(|p| format!("\n    {p}")).collect();
    let count =
        if problems.len() == 1 { "1 setting is".to_owned() } else { format!("{} settings are", problems.len()) };
    Trouble::new(format!("{count} wrong in .env. Nothing was changed.{}", list.concat()))
        .next("sudoedit /opt/blance/.env, then blancectl env check")
}
