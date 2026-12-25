use std::time::Duration;

use anyhow::{Context as _, bail};
use blance_accounts::Operator;
use blance_common::{Country, Id, Key, ModelId, ProviderId, Usr};
use blance_store::names::Listed as _;
use blance_store::switches::{NewSwitch, Target};
use blance_store::{Conn, StoreError};
use blance_views::ops::switches;
use clap::{Args, Subcommand};
use rusqlite::OptionalExtension as _;

use super::host::{Host, by, plain, table, when};
use super::say;
use crate::settings::Folders;

#[derive(Subcommand)]
pub(super) enum Switch {
    /// Stops requests, from the next one on
    Set {
        #[command(flatten)]
        what: What,
        /// For the operators
        #[arg(long)]
        reason: String,
        /// What customers read; without it they get the usual sentence
        #[arg(long)]
        public: Option<String>,
        /// Also ends what is running now
        #[arg(long)]
        stop_running: bool,
        /// It lifts itself after so many minutes
        #[arg(long)]
        minutes: Option<u64>,
    },
    /// Lets requests through again
    Lift {
        #[command(flatten)]
        what: What,
        #[arg(long)]
        reason: String,
    },
    /// What is stopped now
    List,
}

/// What a stop is about.
#[derive(Args)]
pub(super) struct What {
    /// all, signup, device_flow, customer, key, model, provider or country
    scope: String,
    /// The name of the customer, model or provider, the number of the key, or the letters of the country
    target: Option<String>,
}

pub(super) async fn run(folders: &Folders, what: Switch) -> anyhow::Result<()> {
    let host = Host::open(folders).await?;
    match what {
        Switch::Set { what, reason, public, stop_running, minutes } => {
            let target = host.store.read(move |c| Ok::<_, StoreError>(find(c, &what))).await??;
            let until = minutes.map(|minutes| host.store.now().plus(Duration::from_secs(minutes.saturating_mul(60))));
            let new = NewSwitch { target, reason, public_text: public, stop_running, until };
            host.accounts.set_switch(by(), new).await.map_err(plain)?;
            say("Stopped. It holds from the next request on.")?;
        }
        Switch::Lift { what, reason } => {
            let target = host.store.read(move |c| Ok::<_, StoreError>(find(c, &what))).await??;
            let was_set = host.accounts.lift_switch(by(), target, reason).await.map_err(plain)?;
            say(if was_set { "Lifted." } else { "It was not set." })?;
        }
        Switch::List => {
            let all = host.store.read(|c| switches(c, &Operator::at_the_machine())).await?;
            let rows: Vec<Vec<String>> = all
                .iter()
                .map(|one| {
                    let name = if one.name.is_empty() { one.target.clone() } else { one.name.clone() };
                    let until = one.until.map_or_else(|| "lifted".to_owned(), when);
                    vec![one.scope.text().to_owned(), name, one.reason.clone(), when(one.set_at), until]
                })
                .collect();
            let text = table(&["SCOPE", "WHAT", "REASON", "SINCE", "UNTIL"], &rows);
            say(if rows.is_empty() { "Nothing is stopped.".to_owned() } else { text })?;
        }
    }
    host.close().await
}

/// People write names; the table holds numbers.
fn find(c: &Conn, what: &What) -> anyhow::Result<Target> {
    let name = || {
        what.target.as_deref().with_context(|| format!("Write which {}: switch … {} <name>", what.scope, what.scope))
    };
    let row = |sql: &str, name: &str| -> Result<Option<i64>, rusqlite::Error> {
        c.prepare_cached(sql)?.query_row([name], |r| r.get(0)).optional()
    };
    let missing = |name: &str| format!("There is no {} \"{name}\".", what.scope);
    Ok(match what.scope.as_str() {
        "all" => Target::All,
        "signup" => Target::Signup,
        "device_flow" => Target::DeviceFlow,
        "customer" => {
            let name = name()?;
            let sql = "SELECT public_id FROM users WHERE public_id = ?1 OR username = ?1 COLLATE NOCASE";
            let id: Option<Id<Usr>> = c.prepare_cached(sql)?.query_row([name], |r| r.get(0)).optional()?;
            Target::parse(blance_store::names::Scope::Customer, &id.with_context(|| missing(name))?.to_string())
                .with_context(|| missing(name))?
        }
        "key" => {
            let name = name()?;
            let id: Id<Key> = name.parse().ok().with_context(|| missing(name))?;
            Target::parse(blance_store::names::Scope::Key, &id.to_string()).with_context(|| missing(name))?
        }
        "model" => {
            let name = name()?;
            Target::Model(ModelId(row("SELECT id FROM models WHERE slug = ?1", name)?.with_context(|| missing(name))?))
        }
        "provider" => {
            let name = name()?;
            let id = row("SELECT id FROM providers WHERE name = ?1 COLLATE NOCASE", name)?;
            Target::Provider(ProviderId(id.with_context(|| missing(name))?))
        }
        "country" => {
            let name = name()?;
            Target::Country(Country::parse(&name.to_uppercase()).with_context(|| missing(name))?)
        }
        other => {
            bail!("There is no \"{other}\": write all, signup, device_flow, customer, key, model, provider or country.")
        }
    })
}
