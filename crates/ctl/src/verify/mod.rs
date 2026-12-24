//! `blancectl verify`: one line for every promise the service makes, and what to do about a broken one. It changes nothing.

pub mod doors;
mod host;
mod inside;
mod public;
mod table;
#[cfg(test)]
mod tests;

use blance_common::Ms;
use serde::Deserialize;

pub use table::{Class, Mark, Verdict};

use crate::ctl::{Ctl, Settings};
use crate::docker::Container;
use crate::notes::Notes;
use crate::state::State;
use crate::trouble::{Result, Trouble};

/// What `blance-server probe facts` knows about itself. A value it does not send is `None`, and its check says so.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Facts {
    /// The slot whose server runs the background jobs.
    pub active_slot: Option<String>,
    /// How many servers hold a live lease.
    pub live_servers: Option<u32>,
    pub pending_migrations: Option<u32>,
    /// `off`, `ok` or `failing`
    pub mail: Option<String>,
    pub payments: Option<Payments>,
    pub master_key_confirmed: Option<bool>,
    /// Providers that are switched on without a written approval to resell.
    pub unapproved_providers: Option<Vec<String>>,
    pub approved_providers: Option<u32>,
    pub terms_published: Option<bool>,
    pub usd_rate_set: Option<bool>,
    /// The database refuses a key without a cap.
    pub cap_required: Option<bool>,
    pub ledger_problems: Option<u32>,
    pub newest_ledger_at: Option<Ms>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Payments {
    /// `none`, `tripay`, `duitku`
    pub provider: String,
    pub crypto: bool,
    /// Signatures can be made and checked with the settings.
    pub ok: bool,
    pub problem: Option<String>,
    pub last_poll: Option<Ms>,
}

/// Which checks to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    All,
    /// Only what needs no tunnel, no tailnet and no key.
    Local,
    /// Only what the owner has to do once.
    Owner,
}

/// Everything the checks look at. It is collected once.
pub struct Look<'a> {
    pub ctl: &'a Ctl,
    pub settings: &'a Settings,
    pub state: &'a State,
    pub containers: Vec<Container>,
    pub facts: Result<Facts>,
    pub notes: Notes,
    pub scope: Scope,
}

impl Look<'_> {
    pub fn container(&self, service: &str) -> Option<&Container> {
        self.containers.iter().find(|c| c.service == service)
    }
}

pub fn facts(ctl: &Ctl, state: &State) -> Result<Facts> {
    let slot = state.live.ok_or_else(|| Trouble::new("Nothing runs here yet.").next("blancectl deploy <digest>"))?;
    let output = ctl.server(slot, &["probe", "facts"], std::time::Duration::from_secs(30))?;
    if !output.ok() {
        return Err(Trouble::new(format!("The server does not say how it is: {}", output.tail())));
    }
    serde_json::from_slice(&output.out).map_err(|error| Trouble::new(format!("`probe facts` cannot be read: {error}")))
}

/// Runs the checks and prints them. The exit code: 0 all good, 1 the service has a fault, 2 only the owner's list is open.
pub fn run(ctl: &Ctl, scope: Scope) -> Result<i32> {
    let settings = ctl.settings_or_good()?;
    let state = ctl.state()?;
    if state.live.is_none() {
        return Err(Trouble::new("Nothing was deployed here yet.").next("blancectl deploy sha256:…"));
    }
    let look = Look {
        containers: ctl.docker.containers()?,
        facts: facts(ctl, &state),
        notes: crate::notes::load(&*ctl.files, &ctl.layout),
        ctl,
        settings: &settings,
        state: &state,
        scope,
    };
    let mut verdicts = Vec::new();
    for check in table::CHECKS {
        let wanted = match scope {
            Scope::All => true,
            Scope::Local => check.local,
            Scope::Owner => check.class == Class::Owner,
        };
        if wanted {
            let verdict = (check.run)(&look);
            table::print(ctl, check, &verdict);
            verdicts.push(verdict);
        }
    }
    Ok(table::sum(ctl, &verdicts))
}
