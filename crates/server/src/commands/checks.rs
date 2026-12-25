use std::io::{self, Write as _};
use std::sync::Arc;

use anyhow::{Context as _, bail};
use blance_accounts::verify_audit;
use blance_common::{Clock as _, FromEnv, Ms, SystemClock};
use blance_store::{Options, Store, StoreError, inspect, new_instance};
use blance_vault::Masters;
use serde_json::json;

use super::{say, sentence};
use crate::settings::{self, Folders, Settings};

/// `check-config`: silent when everything is right.
pub(super) fn config(folders: &Folders) -> anyhow::Result<()> {
    let settings = Settings::read(&settings::load(folders)?)?;
    for remark in settings.all_remarks() {
        writeln!(io::stderr(), "Remark: {remark}")?;
    }
    Ok(())
}

pub(super) fn selftest() -> anyhow::Result<()> {
    let count = blance_pay::selftest().map_err(|what| anyhow::anyhow!("The signature \"{what}\" is wrong."))?;
    say(format!("{count} signatures are right."))
}

/// `migrate --dry-run` is asked by every deploy and rollback, before anything is stopped.
pub(super) async fn migrate(folders: &Folders, dry_run: bool) -> anyhow::Result<()> {
    let masters = Settings::read(&settings::load(folders)?)?.masters;
    let path = folders.database();
    let waiting = match Store::preview(&path, &masters) {
        Err(StoreError::Missing(_)) if !dry_run => vec![1],
        result => result?,
    };
    if dry_run {
        return waiting.iter().try_for_each(|version| say(format!("Change {version} of the database is waiting.")));
    }
    if waiting.is_empty() {
        return say("The database is up to date.");
    }
    let options = Options { masters, clock: Arc::new(SystemClock), instance: new_instance() };
    let store = tokio::task::spawn_blocking(move || Store::open(path, options)).await??;
    store.close().await?;
    say("The database is up to date now.")
}

/// What `doctor` found.
#[derive(Default)]
struct Findings {
    /// The file can be read to its end and the master key opens it, whatever else is wrong. Such a copy is worth keeping.
    whole: bool,
    problems: Vec<String>,
    /// What is good to know and nobody's fault.
    remarks: Vec<String>,
    newest: Option<Ms>,
    /// The end of the audit log: kept outside with a backup, it shows whether lines were cut off later.
    audit_head: Option<String>,
}

pub(super) async fn doctor(folders: &Folders, as_json: bool) -> anyhow::Result<()> {
    let found = look(folders).await;
    let is_good = found.problems.is_empty();
    if as_json {
        let body = json!({
            "ok": is_good,
            "whole": found.whole,
            "problems": found.problems,
            "remarks": found.remarks,
            "newest_ledger_at": found.newest,
            "audit_head": found.audit_head,
        });
        say(body)?;
    } else {
        for problem in &found.problems {
            say(format!("Wrong:  {problem}"))?;
        }
        for remark in &found.remarks {
            say(format!("Remark: {remark}"))?;
        }
        if is_good {
            say("Settings, master key, database, ledger and audit log are good.")?;
        }
    }
    match found.problems.len() {
        0 => Ok(()),
        1 => bail!("One thing is wrong."),
        count => bail!("{count} things are wrong."),
    }
}

async fn look(folders: &Folders) -> Findings {
    let mut found = Findings::default();
    let env = match settings::load(folders) {
        Ok(env) => env,
        Err(error) => return Findings { problems: vec![error.to_string()], ..found },
    };
    match Settings::read(&env) {
        Ok(settings) => found.remarks = settings.all_remarks(),
        Err(settings::SettingsError::Wrong(problems)) => {
            found.problems.extend(problems.iter().map(ToString::to_string));
        }
        Err(error) => found.problems.push(error.to_string()),
    }
    if let Err(what) = blance_pay::selftest() {
        found.problems.push(format!("The signature \"{what}\" is wrong."));
    }
    let path = folders.database();
    let now = SystemClock.now();
    let is_undamaged;
    let inspected = tokio::task::spawn_blocking({
        let path = path.clone();
        move || inspect(path, now)
    });
    match inspected.await.map_err(anyhow::Error::from).and_then(|result| Ok(result?)) {
        Ok(inspection) => {
            found.newest = inspection.newest;
            is_undamaged = inspection.damage.is_empty();
            found.problems.extend(inspection.damage.iter().map(|what| format!("The file is damaged: {what}")));
            found.problems.extend(inspection.violations.iter().map(|what| format!("The ledger is wrong: {what}")));
        }
        Err(error) => {
            found.problems.push(format!("The database cannot be read: {}", sentence::of(&error)));
            return found;
        }
    }
    // The master key alone is enough to look at the rest, whatever else is wrong in the settings.
    let Some(masters) = env.reader().need::<Masters>("CORE_MASTER_KEYS") else { return found };
    match Store::preview(&path, &masters) {
        Ok(waiting) if waiting.is_empty() => found.whole = is_undamaged,
        Ok(waiting) => {
            found.whole = is_undamaged;
            found.remarks.push(format!("{} changes of the database are waiting.", waiting.len()));
            return found;
        }
        Err(error) => {
            found.problems.push(sentence::of(&error.into()));
            return found;
        }
    }
    let options = Options { masters, clock: Arc::new(SystemClock), instance: new_instance() };
    match audit_log(path, options).await {
        Ok((problem, head)) => {
            found.audit_head = head;
            found.problems.extend(problem);
        }
        Err(error) => found.problems.push(format!("The audit log cannot be read: {}", sentence::of(&error))),
    }
    found
}

async fn audit_log(path: std::path::PathBuf, options: Options) -> anyhow::Result<(Option<String>, Option<String>)> {
    let store = tokio::task::spawn_blocking(move || Store::open_existing(path, options)).await??;
    let (problem, head) = store.read(|c| verify_audit(c, None)).await?;
    store.close().await?;
    Ok((problem.map(|problem| format!("The audit log is wrong: {problem}")), head.map(|head| head.to_string())))
}

/// Reads a master key as it is written in the settings or on paper, and returns its fingerprint.
pub(super) fn fingerprint_of(typed: &str) -> Option<String> {
    Masters::from_env(typed.trim()).ok().map(|masters| masters.active().fingerprint())
}

/// Parses what a person typed as JSON.
pub(super) fn object(text: &str) -> anyhow::Result<serde_json::Value> {
    let value: serde_json::Value = serde_json::from_str(text).context("--data is not JSON")?;
    if value.is_object() { Ok(value) } else { bail!("--data must be one JSON object") }
}
