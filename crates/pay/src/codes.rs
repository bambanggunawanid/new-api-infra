//! Top-up codes: `BLC-XXXX-XXXX-XXXX-XXXX`, made by an owner, used once (40-payments.md 14). Only their hashes are kept.

use std::time::Duration;

use blance_accounts::{Customer, Entry, OpsVisit, StepUp, audit, note as keep_note};
use blance_common::{Id, Ms, Network, Secret, Usr, random_base62, random_bytes};
use blance_money::text::rupiah;
use blance_money::{MAX_AMOUNT, Micros};
use blance_shapes::Code;
use blance_store::journal::ClosedKind;
use blance_store::ledger::{self, Credit, CreditFrom};
use blance_store::names::CodeState;
use blance_store::once::{self, Once, Wish};
use blance_store::throttles::{self, Rule};
use blance_store::{StoreError, Tx};
use blance_vault::Domain;
use data_encoding::HEXLOWER;
use rusqlite::OptionalExtension as _;
use serde_json::json;

use crate::decide::{entry, is_first};
use crate::{Pay, PayError};

/// The letters of order numbers: none that look like another one. 16 of 32 are 80 bits.
const LETTERS: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
const LENGTH: usize = 16;
const MOST_CODES: u32 = 100;
const HOUR: Duration = Duration::from_secs(3_600);

/// Codes to be made.
#[derive(Clone, Debug)]
pub struct NewCodes {
    /// 1 to 40 characters, for the operators: `Meetup December`.
    pub name: String,
    pub count: u32,
    /// Whole rupiah of each.
    pub rupiah: i64,
    /// The moment they end; `None`: never.
    pub expires_at: Option<Ms>,
}

/// New codes. This is the only time that they can be read.
#[derive(Clone, Debug)]
pub struct CodeBatch {
    pub batch: String,
    pub name: String,
    pub rupiah: i64,
    pub expires_at: Option<Ms>,
    pub codes: Vec<Secret<String>>,
}

/// A code in the operators' list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopupCode {
    pub id: i64,
    pub batch: String,
    pub name: String,
    pub last4: String,
    pub amount: Micros,
    pub state: CodeState,
    /// Unused, but its time is over.
    pub is_expired: bool,
    pub expires_at: Option<Ms>,
    pub created_at: Ms,
    pub created_by: String,
    pub used_at: Option<Ms>,
    /// Id and user name of who used it.
    pub used_by: Option<(Id<Usr>, String)>,
}

/// Which codes to list, newest first, 50 at a time.
#[derive(Clone, Debug, Default)]
pub struct CodeFilter {
    pub state: Option<CodeState>,
    pub batch: Option<String>,
    /// Only codes with a smaller id: the last one of the page before.
    pub before: Option<i64>,
}

/// Credit from a code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Redeemed {
    pub amount: Micros,
    pub balance: Micros,
    /// `false`: the same form had done it before.
    pub is_new: bool,
}

impl CodeBatch {
    /// The codes as a table for a spreadsheet. No cell can be read as a formula.
    pub fn csv(&self) -> String {
        let until = self.expires_at.map_or_else(String::new, Ms::rfc3339);
        let mut text = String::from("code,name,rupiah,valid until\r\n");
        for code in &self.codes {
            let cells = [code.expose(), &self.name, &self.rupiah.to_string(), &until].map(|text| cell(text));
            text.push_str(&cells.join(","));
            text.push_str("\r\n");
        }
        text
    }
}

/// In quotes, and with a `'` in front of what a spreadsheet would calculate.
fn cell(text: &str) -> String {
    let guard = if text.starts_with(['=', '+', '-', '@', '\t', '\r']) { "'" } else { "" };
    format!("\"{guard}{}\"", text.replace('"', "\"\""))
}

impl Pay {
    /// Makes codes. Owners only, always with a fresh code of the second factor. Sending the same form again makes no second
    /// set and cannot show the first one again.
    pub async fn create_codes(
        &self,
        new: NewCodes,
        by: &OpsVisit,
        step_up: StepUp,
        once: &str,
    ) -> Result<CodeBatch, PayError> {
        if !by.operator.is_owner() {
            return Err(Code::OwnerRequired.into());
        }
        if step_up.operator != by.operator.row {
            return Err(Code::StepUpRequired.into());
        }
        let name = new.name.trim().to_owned();
        let is_valid = (1..=40).contains(&name.chars().count())
            && (1..=MOST_CODES).contains(&new.count)
            && new.expires_at.is_none_or(|at| at > self.store.now());
        if !is_valid {
            return Err(Code::InvalidRequest.into());
        }
        let amount = Micros::from_rupiah(new.rupiah).ok().filter(|a| a.is_positive() && *a <= MAX_AMOUNT);
        let amount = amount.ok_or(Code::AmountInvalid)?;
        let (by, once, batch) = (by.clone(), once.to_owned(), random_base62(12));
        let (count, rupiah_each, expires_at) = (new.count, new.rupiah, new.expires_at);
        self.store
            .write(move |tx| {
                let body = format!("{name}|{count}|{rupiah_each}|{expires_at:?}");
                if !is_first(tx, &by, "ops:codes", &once, &body, &batch)? {
                    return Err(PayError::CodesShown);
                }
                let mut codes = Vec::new();
                for _ in 0..count {
                    let code: String = random_bytes::<LENGTH>()
                        .iter()
                        .map(|byte| char::from(LETTERS[usize::from(byte % 32)]))
                        .collect();
                    tx.prepare_cached(
                        "INSERT INTO topup_codes (batch, name, code_hash, shown_last4, amount, expires_at, created_at, created_by)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    )?
                    .execute((
                        &batch,
                        &name,
                        tx.vault().mac(Domain::TopupCode, code.as_bytes()),
                        &code[LENGTH - 4..],
                        amount,
                        expires_at,
                        tx.now(),
                        by.operator.actor(),
                    ))?;
                    codes.push(Secret::new(written(&code)));
                }
                let note = keep_note(tx, None, &format!("{count} codes of {} each: {name}", rupiah(amount)))?;
                let total = Micros::new(amount.get().saturating_mul(i64::from(count)));
                let entry = Entry {
                    after: Some(json!({"count": count, "each": amount, "expires_at": expires_at})),
                    amount: Some(total),
                    note: Some(note),
                    ..entry(&by, "codes.created", ("codes", &batch))
                };
                audit(tx, &entry)?;
                Ok(CodeBatch { batch, name, rupiah: rupiah_each, expires_at, codes })
            })
            .await
    }

    /// The operators' list: never a whole code, only its last four letters.
    pub async fn list_codes(&self, filter: CodeFilter, _by: &OpsVisit) -> Result<Vec<TopupCode>, PayError> {
        self.store
            .read(move |c| {
                let sql = "SELECT t.id, t.batch, t.name, t.shown_last4, t.amount, t.state, t.expires_at, t.created_at,
                                  t.created_by, t.used_at, u.public_id, u.username
                           FROM topup_codes t LEFT JOIN users u ON u.id = t.used_by
                           WHERE (?1 IS NULL OR t.state = ?1) AND (?2 IS NULL OR t.batch = ?2) AND (?3 IS NULL OR t.id < ?3)
                           ORDER BY t.id DESC LIMIT 50";
                let now = c.now();
                let mut statement = c.prepare_cached(sql)?;
                let rows = statement.query_map((filter.state, filter.batch, filter.before), |r| {
                    let (state, expires_at): (CodeState, Option<Ms>) = (r.get(5)?, r.get(6)?);
                    let used_by: (Option<Id<Usr>>, Option<String>) = (r.get(10)?, r.get(11)?);
                    Ok(TopupCode {
                        id: r.get(0)?,
                        batch: r.get(1)?,
                        name: r.get(2)?,
                        last4: r.get(3)?,
                        amount: r.get(4)?,
                        state,
                        is_expired: state == CodeState::Unused && expires_at.is_some_and(|at| at <= now),
                        expires_at,
                        created_at: r.get(7)?,
                        created_by: r.get(8)?,
                        used_at: r.get(9)?,
                        used_by: used_by.0.zip(used_by.1),
                    })
                })?;
                Ok(rows.collect::<Result<_, _>>()?)
            })
            .await
    }

    /// Switches a code off, or on again. Owners only, as everything about codes (30-accounts.md 12).
    pub async fn switch_code(&self, id: i64, on: bool, by: &OpsVisit) -> Result<(), PayError> {
        if !by.operator.is_owner() {
            return Err(Code::OwnerRequired.into());
        }
        let (from, to) = if on { (CodeState::Off, CodeState::Unused) } else { (CodeState::Unused, CodeState::Off) };
        let by = by.clone();
        self.store
            .write(move |tx| {
                let sql = "UPDATE topup_codes SET state = ?3 WHERE id = ?1 AND state = ?2 RETURNING code_hash, amount";
                let changed =
                    tx.prepare_cached(sql)?.query_row((id, from, to), |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
                code_changed(tx, changed, &by, if on { "code.on" } else { "code.off" }, on)
            })
            .await
    }

    /// Deletes a code that nobody has used. Owners only.
    pub async fn delete_code(&self, id: i64, by: &OpsVisit) -> Result<(), PayError> {
        if !by.operator.is_owner() {
            return Err(Code::OwnerRequired.into());
        }
        let by = by.clone();
        self.store
            .write(move |tx| {
                let sql = "DELETE FROM topup_codes WHERE id = ?1 AND state <> 'used' RETURNING code_hash, amount";
                let changed = tx.prepare_cached(sql)?.query_row([id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
                code_changed(tx, changed, &by, "code.deleted", false)
            })
            .await
    }

    /// Adds the credit of a code. Wrong, used, switched off and expired codes all get the same answer. After ten wrong ones
    /// in an hour the account waits, after thirty the network.
    pub async fn redeem(&self, who: &Customer, typed: &str, from: &Network, once: &str) -> Result<Redeemed, PayError> {
        let (user, id) = (who.user, who.id.to_string());
        let buckets = [(format!("topup:user:{id}"), 10), (format!("topup:net:{}", from.net()), 30)];
        let (code, once) = (read(typed), once.to_owned());
        let result = self
            .store
            .write(move |tx| {
                for (bucket, _) in &buckets {
                    if let Some(wait) = throttles::get(tx, bucket)?.and_then(|t| t.wait(tx.now())) {
                        return Ok(Err(PayError::TooManyCodes(wait)));
                    }
                }
                // A part of its own: when it fails, only the count of wrong tries stays.
                let used = match &code {
                    Some(code) => tx.attempt(|tx| spend(tx, user, &id, code, &once))?,
                    None => Err(Code::TopupCodeInvalid.into()),
                };
                if used.as_ref().is_err_and(|error| error.code() == Code::TopupCodeInvalid) {
                    for (bucket, most) in &buckets {
                        throttles::fail(tx, bucket, Rule { most: *most, window: HOUR, block: HOUR })?;
                    }
                }
                Ok::<_, PayError>(used)
            })
            .await??;
        tracing::info!(customer = %who.id, amount = result.amount.get(), is_new = result.is_new, "a top-up code was used");
        Ok(result)
    }
}

fn code_changed(
    tx: &Tx,
    changed: Option<([u8; 32], Micros)>,
    by: &OpsVisit,
    action: &str,
    is_open: bool,
) -> Result<(), PayError> {
    let Some((hash, amount)) = changed else { return Err(PayError::CodeChanged) };
    let name = HEXLOWER.encode(&hash[..16]);
    if !is_open {
        // After a restore it must stay closed.
        tx.closed(ClosedKind::CodeOff, name.clone());
    }
    let after = Some(json!({"amount": amount}));
    Ok(audit(tx, &Entry { after, ..entry(by, action, ("code", &name)) })?)
}

/// One use of a code: its state and the credit in one transaction.
fn spend(tx: &Tx, user: blance_common::UserId, actor: &str, code: &str, once: &str) -> Result<Redeemed, PayError> {
    let vault = tx.vault();
    // Codes made before a change of the hash key are found with the old one.
    let mut found = None;
    for hash in vault.macs(Domain::TopupCode, code.as_bytes()) {
        let sql = "SELECT amount FROM topup_codes WHERE code_hash = ?1";
        let amount: Option<Micros> = tx.prepare_cached(sql)?.query_row([hash], |r| r.get(0)).optional()?;
        found = found.or(amount.map(|amount| (hash, amount)));
    }
    // The form comes first: one that was used with another code gets the same answer whether this code exists or not.
    if !once.is_empty() {
        let wish = Wish {
            scope: "form:code",
            actor,
            token: &vault.mac(Domain::FormToken, once.as_bytes()),
            body_hash: &vault.mac(Domain::FormToken, code.as_bytes()),
        };
        let amount = found.map_or(Micros::ZERO, |(_, amount)| amount);
        match once::first(tx, &wish, &amount.get().to_string())? {
            Once::First => {}
            Once::Again { .. } => {
                return Ok(Redeemed { amount, balance: ledger::wallet(tx, user)?.balance, is_new: false });
            }
            Once::Conflict => return Err(PayError::FormUsed),
        }
    }
    let Some((hash, amount)) = found else { return Err(Code::TopupCodeInvalid.into()) };
    let used = tx
        .prepare_cached(
            "UPDATE topup_codes SET state = 'used', used_at = ?2, used_by = ?3
             WHERE code_hash = ?1 AND state = 'unused' AND (expires_at IS NULL OR expires_at > ?2)",
        )?
        .execute((hash, tx.now(), user))?;
    if used != 1 {
        return Err(Code::TopupCodeInvalid.into());
    }
    let credit = Credit { user, from: CreditFrom::Code { hash }, amount, actor: "customer".to_owned() };
    let posted = ledger::credit(tx, &credit)?;
    Ok(Redeemed { amount, balance: posted.balance_after, is_new: true })
}

/// `BLC-XXXX-XXXX-XXXX-XXXX`
fn written(code: &str) -> String {
    let groups: Vec<&str> = (0..LENGTH / 4).map(|n| &code[n * 4..n * 4 + 4]).collect();
    format!("BLC-{}", groups.join("-"))
}

/// The 16 letters of what somebody typed; spaces, hyphens and case do not matter. `None`: this cannot be a code.
fn read(typed: &str) -> Option<String> {
    let letters: String =
        typed.chars().take(100).filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_uppercase()).collect();
    let letters = if letters.len() == LENGTH + 3 { letters.strip_prefix("BLC")? } else { &letters };
    let is_code = letters.len() == LENGTH && letters.bytes().all(|b| LETTERS.contains(&b));
    is_code.then(|| letters.to_owned())
}

/// Closes a code again after a restore, by the name in the journal.
pub fn close_code_again(tx: &Tx, name: &str) -> Result<bool, StoreError> {
    let sql =
        "UPDATE topup_codes SET state = 'off' WHERE state = 'unused' AND lower(hex(substr(code_hash, 1, 16))) = ?1";
    Ok(tx.prepare_cached(sql)?.execute([name])? > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn par_093_spaces_hyphens_and_case_do_not_matter() {
        let code = "7KQ2MZ9VT4BRNW8A";
        for typed in [
            "BLC-7KQ2-MZ9V-T4BR-NW8A",
            " blc 7kq2 mz9v t4br nw8a ",
            "7KQ2MZ9VT4BRNW8A",
            "BLC\u{2013}7KQ2\u{2013}MZ9V\u{2013}T4BR\u{2013}NW8A",
        ] {
            assert_eq!(read(typed).as_deref(), Some(code), "{typed}");
        }
        assert_eq!(written(code), "BLC-7KQ2-MZ9V-T4BR-NW8A");
        assert_eq!(read("BLC-2345-6789-ABC-DEFG"), None, "15 letters");
        assert_eq!(
            read("BLCA-3456-789A-BCDE").as_deref(),
            Some("BLCA3456789ABCDE"),
            "a code may begin like the prefix"
        );
        for wrong in ["", "BLC-", "BLC-7KQ2-MZ9V-T4BR-NW8", "XYZ-7KQ2-MZ9V-T4BR-NW8A", "BLC-0KQ2-MZ9V-T4BR-NW8A"] {
            assert_eq!(read(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn par_141_no_cell_of_the_table_is_a_formula() {
        let batch = CodeBatch {
            batch: "b".to_owned(),
            name: "=HYPERLINK(\"http://x\")".to_owned(),
            rupiah: 50_000,
            expires_at: Some(Ms::new(1_798_009_200_000)),
            codes: vec![Secret::new("BLC-7KQ2-MZ9V-T4BR-NW8A".to_owned())],
        };
        let table = batch.csv();
        let row = table.lines().nth(1).unwrap();
        assert!(
            row.starts_with("\"BLC-7KQ2-MZ9V-T4BR-NW8A\",\"'=HYPERLINK(\"\"http://x\"\")\",\"50000\",\"2026-"),
            "{row}"
        );
        assert!(!format!("{batch:?}").contains("7KQ2"));
        for start in ["+", "-", "@", "\t"] {
            assert!(cell(&format!("{start}1")).starts_with("\"'"));
        }
    }
}
