//! After an older copy of the database was put back (35-security.md 10). The copy knows sessions, tokens and keys that
//! were ended since, so everything that was open is closed, what was closed since is closed again, and nothing is served
//! until an owner has looked.

use std::time::Duration;

use blance_common::{Id, Key, KeyId, Ms, UserId, Usr};
use blance_store::journal::{Closed, ClosedKind};
use blance_store::names::{AccountState, KeyStatus, Scope, StateBy};
use blance_store::switches::{self, NewSwitch, Target};
use blance_store::{StoreError, Tx, leases};
use rusqlite::OptionalExtension as _;
use serde_json::json;

use crate::house::{OpsError, customers, keys, operators, programs, switching, telegram};
use crate::people::{self, session};
use crate::{Accounts, Actor, Entry, audit};

/// A line may be a little older than a copy that does not have it: its transaction ended while the copy was made.
const OVERLAP: Duration = Duration::from_secs(10 * 60);
/// `sessions.end_reason` and the like.
const WHY: &str = "restored";
/// `switches.set_by`
const BY: &str = "host:after-restore";

/// What was done to the older copy.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Restored {
    /// Sessions of customers and of operators that were ended.
    pub sessions: usize,
    /// Devices, personal tokens and Telegram links that were ended.
    pub programs: usize,
    /// Operators who were switched off, the named one never. An invitation brings them back.
    pub operators_off: Vec<String>,
    /// The journal says that the named operator was switched off after the copy was made. Make sure it is the right person.
    pub operator_was_off: bool,
    /// Lines of the journal that closed something again.
    pub closed_again: usize,
    /// Lines that could not be read. One is normal: the last one, when the machine stopped while it was written.
    pub unreadable: usize,
}

impl Accounts {
    /// Makes an older copy safe, in one transaction and before any listener opens: `blance-server after-restore <operator>`.
    /// Everybody is signed out, every operator but `operator`, who must be an owner, is switched off, and all model requests
    /// are stopped until an owner lifts that. Then the lines of `/journal/closed.jsonl` are done again.
    ///
    /// `payments` runs in the same transaction, with the names of the top-up codes to close: call
    /// `blance_pay::ask_for_reconcile` and `blance_pay::close_code_again` there. The same call again changes nothing more.
    pub async fn after_restore(
        &self,
        operator: String,
        backup_at: Ms,
        journal: Vec<String>,
        payments: impl FnOnce(&Tx, &[String]) -> Result<(), StoreError> + Send + 'static,
    ) -> Result<Restored, OpsError> {
        self.store
            .write(move |tx| {
                let mut done = Restored {
                    operators_off: operators::keep_only(tx, &operator)?,
                    sessions: session::end_for_everybody(tx, WHY)? + operators::end_for_everybody(tx, WHY)?,
                    programs: programs::end_for_everybody(tx, WHY)? + telegram::end_for_everybody(tx, WHY)?,
                    ..Restored::default()
                };
                let mut codes = Vec::new();
                for line in journal.iter().filter(|line| !line.trim().is_empty()) {
                    let Some(closed) = Closed::parse(line) else {
                        done.unreadable += 1;
                        continue;
                    };
                    let is_newer = closed.at >= backup_at.minus(OVERLAP);
                    match closed.kind {
                        ClosedKind::OperatorOff => done.operator_was_off |= is_newer && closed.id == operator,
                        ClosedKind::CodeOff if is_newer => codes.push(closed.id),
                        _ => done.closed_again += usize::from(again(tx, &closed, is_newer)?),
                    }
                }
                payments(tx, &codes)?;
                leases::forget_others(tx)?;
                let reason = format!("restored from {}", backup_at.rfc3339());
                stop(tx, Target::All, reason)?;
                let mut entry = Entry::new(Actor::Host("after-restore"), "service.restored", ("service", "database"));
                entry.after = Some(json!({
                    "backup_at": backup_at,
                    "operator": operator,
                    "operators_off": done.operators_off,
                    "closed_again": done.closed_again,
                }));
                audit(tx, &entry)?;
                Ok(done)
            })
            .await
    }
}

/// Does one line again. `false`: this copy does not know the thing, or it is closed already.
///
/// What can be opened again counts only when the line is newer than the copy: before that the copy knows better. What is
/// final is final whatever the line says about the time.
fn again(tx: &Tx, line: &Closed, is_newer: bool) -> Result<bool, OpsError> {
    match line.kind {
        ClosedKind::AccountErased => {
            let Some((user, state)) = account(tx, &line.id)? else { return Ok(false) };
            Ok(state != AccountState::Erased && people::erase_again(tx, user)?)
        }
        ClosedKind::KeyDeleted => {
            let Some((row, id, _)) = key(tx, &line.id)? else { return Ok(false) };
            keys::close(tx, row, id, StateBy::System, Some("deleted before the restore"))?;
            Ok(true)
        }
        _ if !is_newer => Ok(false),
        ClosedKind::KeyPaused => {
            let Some((row, id, _)) = key(tx, &line.id)? else { return Ok(false) };
            Ok(keys::pause(tx, row, id, StateBy::System, Some("paused before the restore"))?)
        }
        ClosedKind::KeyBlocked => match key(tx, &line.id)? {
            Some((row, id, state)) if state != KeyStatus::Blocked => {
                let why = "it was stopped before a restore, perhaps because it was found in public";
                customers::block(tx, row, id, StateBy::Operator, why)?;
                Ok(true)
            }
            _ => Ok(false),
        },
        ClosedKind::AccountFrozen => {
            let Some((user, _)) = account(tx, &line.id)? else { return Ok(false) };
            let why = "This account was on hold before. Ask support for the reason.";
            let sql = "UPDATE users SET state_reason = iif(state = 'active', ?2, state_reason),
                              on_hold = iif(state = 'closing', ?2, on_hold), state_at = ?3,
                              state = iif(state = 'active', 'frozen', state)
                       WHERE id = ?1 AND (state = 'active' OR (state = 'closing' AND on_hold IS NULL))";
            Ok(tx.prepare_cached(sql)?.execute((user, why, tx.now()))? == 1)
        }
        ClosedKind::SwitchSet => {
            let (scope, text) = line.id.split_once('|').unwrap_or((&line.id, ""));
            let Some(target) = Scope::parse(scope).and_then(|scope| Target::parse(scope, text)) else {
                return Ok(false);
            };
            // Row numbers of models and providers are given again: a stop for one that this copy does not have would hit
            // the next one.
            let is_set = switches::get(tx, &target)?.is_some_and(|switch| switch.until.is_none());
            if is_set || !switching::exists(tx, &target)? {
                return Ok(false);
            }
            stop(tx, target, format!("set again after a restore, first set {}", line.at.rfc3339()))?;
            Ok(true)
        }
        // Handled by the caller.
        ClosedKind::OperatorOff | ClosedKind::CodeOff => Ok(false),
    }
}

fn stop(tx: &Tx, target: Target, reason: String) -> Result<(), StoreError> {
    switches::set(tx, &NewSwitch { target, reason, public_text: None, stop_running: false, until: None }, BY)
}

fn account(tx: &Tx, id: &str) -> Result<Option<(UserId, AccountState)>, OpsError> {
    let Ok(id) = id.parse::<Id<Usr>>() else { return Ok(None) };
    let sql = "SELECT id, state FROM users WHERE public_id = ?1";
    Ok(tx.prepare_cached(sql)?.query_row([id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?)
}

/// A key that is not deleted.
fn key(tx: &Tx, id: &str) -> Result<Option<(KeyId, Id<Key>, KeyStatus)>, OpsError> {
    let Ok(id) = id.parse::<Id<Key>>() else { return Ok(None) };
    let sql = "SELECT id, state FROM api_keys WHERE public_id = ?1 AND state <> 'deleted'";
    Ok(tx.prepare_cached(sql)?.query_row([id], |r| Ok((r.get(0)?, id, r.get(1)?))).optional()?)
}
