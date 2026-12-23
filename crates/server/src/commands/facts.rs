use blance_accounts::people::MailState;
use blance_common::{Ms, wib};
use blance_store::names::ProviderState;
use blance_store::{Conn, Store, StoreError, jobs, leases, ledger, settings};
use rusqlite::OptionalExtension as _;
use serde_json::{Value, json};

use super::host::Host;
use super::say;
use crate::house::House;
use crate::settings::{self as config, Folders, Settings};

/// `probe facts`: what `blancectl verify` asks (80-server.md 7). Every field may be missing.
pub(super) async fn facts(folders: &Folders) -> anyhow::Result<()> {
    let settings = Settings::read(&config::load(folders)?)?;
    let waiting = Store::preview(folders.database(), &settings.masters)?;
    if !waiting.is_empty() {
        return say(json!({"pending_migrations": waiting.len()}));
    }
    let host = Host::open(folders).await?;
    let mut facts = host.store.read(from_the_database).await?;
    facts["pending_migrations"] = json!(0);
    facts["mail"] = json!(match host.accounts.mail_state().await? {
        MailState::Off => "off".to_owned(),
        MailState::Working => "ok".to_owned(),
        MailState::Failing(why) => why,
    });
    let signatures = blance_pay::selftest().err();
    facts["payments"] = json!({
        "provider": host.settings.pay.bank().map_or("none", |bank| bank.as_str()),
        "crypto": host.settings.pay.is_crypto_on(),
        "ok": signatures.is_none(),
        "problem": signatures.map(|what| format!("the signature \"{what}\" is wrong")),
        "last_poll": facts["last_poll"].take(),
    });
    // The site knows best whether its texts can be shown.
    let house = House::new(&host.settings, host.store.clone())?;
    let open = |what: &String| {
        what.starts_with("Terms") || what.starts_with("Privacy") || what.contains("terms and the privacy")
    };
    facts["terms_published"] = json!(!house.site.unfinished().iter().any(open));
    host.close().await?;
    say(facts)
}

fn from_the_database(c: &Conn) -> Result<Value, StoreError> {
    let now = c.now();
    let active = leases::active(c)?;
    let servers = leases::all(c)?;
    let alive = servers.iter().filter(|server| server.until > now).count();
    let slot = servers.iter().find(|server| Some(&server.instance) == active.as_ref()).map(|s| s.about.slot.clone());
    let catalogue = c.catalogue();
    let served: Vec<_> = catalogue.providers.iter().filter(|p| p.state == ProviderState::On).collect();
    let unapproved: Vec<&str> =
        served.iter().filter(|p| p.approval_ref.is_none()).map(|provider| provider.name.as_str()).collect();
    let newest: Option<Ms> = c.query_row("SELECT max(at) FROM ledger", (), |r| r.get(0))?;
    Ok(json!({
        "active_slot": slot,
        "live_servers": alive,
        "last_poll": jobs::last(c, "payments")?.and_then(|run| run.ok_at),
        "master_key_confirmed": settings::recall(c, "vault.copy_confirmed")?.is_some(),
        "unapproved_providers": unapproved,
        "approved_providers": served.len() - unapproved.len(),
        "usd_rate_set": c.settings().helper.usd_rate > 0,
        "cap_required": is_cap_required(c)?,
        "ledger_problems": ledger_problems(c, now)?,
        "newest_ledger_at": newest,
    }))
}

/// The nightly check, when there was one; otherwise all sums are made now.
fn ledger_problems(c: &Conn, now: Ms) -> Result<usize, StoreError> {
    match jobs::last(c, "ledger_check")? {
        Some(run) if run.error.is_none() && run.ok_at.is_some_and(|at| at >= wib::day_start(now)) => Ok(0),
        _ => Ok(ledger::check(c)?.len()),
    }
}

/// Whether the database itself refuses a key without a cap.
fn is_cap_required(c: &Conn) -> Result<bool, StoreError> {
    let sql = "SELECT sql FROM sqlite_schema WHERE type = 'table' AND name = 'api_keys'";
    let text: Option<String> = c.query_row(sql, (), |r| r.get(0)).optional()?;
    let is_rule =
        |line: &str| line.trim_start().starts_with("cap ") && line.contains("NOT NULL") && line.contains("(cap > 0)");
    Ok(text.is_some_and(|text| text.lines().any(is_rule)))
}
