use std::time::Duration;

use blance_common::Ms;
use blance_store::{Conn, StoreError, leases};

use super::host::{Host, plain, when};
use super::say;
use crate::journal;
use crate::settings::Folders;

/// `after-restore`: an older copy of the database must not open doors that were closed since (35-security.md 10). Runs before
/// any server does.
pub(super) async fn after(folders: &Folders, operator: String) -> anyhow::Result<()> {
    let lines = journal::read(&folders.closed())?;
    let host = Host::open_with(folders, true).await?;
    let made_at = host.store.read(time_of_copy).await?;
    let payments = move |tx: &blance_store::Tx, codes: &[String]| {
        blance_pay::ask_for_reconcile(tx, made_at)?;
        for code in codes {
            blance_pay::close_code_again(tx, code)?;
        }
        Ok(())
    };
    let done = host.accounts.after_restore(operator.clone(), made_at, lines, payments).await.map_err(plain)?;
    host.close().await?;

    say(format!("The copy was made on {} (Jakarta).", when(made_at)))?;
    say(format!("Ended: {} sessions, {} programs, devices and Telegram links.", done.sessions, done.programs))?;
    say(format!("Closed again from the journal: {}.", done.closed_again))?;
    if done.unreadable > 0 {
        say(format!("{} lines of the journal could not be read.", done.unreadable))?;
    }
    if !done.operators_off.is_empty() {
        say(format!("Switched off: {}. Invite them again.", done.operators_off.join(", ")))?;
    }
    if done.operator_was_off {
        say(format!(
            "ATTENTION: {operator} had been switched off after this copy was made, and can sign in again now."
        ))?;
    }
    say("All requests are stopped until an owner lifts the switch \"all\".")?;
    say(format!("Next: sign in as {operator}, compare the payments, then lift the switch."))
}

/// When the copy was made. A running server renews its lease every few seconds, so the newest lease tells it best. A clock that
/// was ahead then must not put it into the future.
fn time_of_copy(c: &Conn) -> Result<Ms, StoreError> {
    let sql = "SELECT max(at) FROM (SELECT max(until) - ?1 AS at FROM leases
               UNION ALL SELECT max(finished_at) FROM job_runs
               UNION ALL SELECT max(at) FROM ledger
               UNION ALL SELECT max(started_at) FROM requests)";
    let ahead = i64::try_from(leases::VALID.as_millis()).unwrap_or(0);
    let newest: Option<Ms> = c.query_row(sql, [ahead], |r| r.get(0))?;
    let now = c.now();
    // Nothing was ever written: then nothing can be missing either, but the last year of the journal is read all the same.
    Ok(newest.map_or_else(|| now.minus(Duration::from_secs(365 * 86_400)), |at| at.min(now)))
}
