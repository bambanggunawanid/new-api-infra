use blance_common::{Country, Id, Ms, UserId, Usr, Zone};
use blance_money::Micros;
use blance_store::journal::ClosedKind;
use blance_store::names::{AccountKind, AccountState, Language};
use blance_store::outbox::{self, To};
use blance_store::signals::{self, Stop};
use blance_store::{Conn, StoreError, Tx, ledger, places};
use blance_vault::{Domain, Purpose};
use data_encoding::BASE64URL_NOPAD;
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};

use super::Subject;
use crate::Accounts;
use crate::house::operators::{By, Told, needed_note};
use crate::house::programs::withdraw;
use crate::house::{Field, OpsError};
use crate::people::session::{self, EndReason};
use crate::people::{NameProblem, PasswordLink, begin_closing, first_password_link, reopen, rules};

/// The owner's own accounts, at most: they are served before a provider has allowed resale.
const MOST_INTERNAL: u32 = 5;

/// A customer that an operator makes by hand, for example while no mail can be sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewAccount {
    pub username: String,
    pub display_name: String,
    /// Not confirmed yet: the customer does that after the first sign-in. `None`: they add it then.
    pub email: Option<String>,
    pub country: Country,
    pub kind: AccountKind,
    /// The answer to "is it owned by people or companies of a restricted country".
    pub restricted_owner: bool,
}

/// What an operator can edit (PAR-136). `None` stays as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Change {
    pub username: Option<String>,
    pub display_name: Option<String>,
    /// Only support can change it, never the customer (35-security.md 2).
    pub country: Option<Country>,
    pub kind: Option<AccountKind>,
    pub restricted_owner: Option<bool>,
    pub time_zone: Option<String>,
    /// Of mails and messages.
    pub language: Option<Language>,
    /// For the operators only.
    pub remark: Option<String>,
}

/// The account's own limits. `None`: the general setting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Limits {
    pub per_minute: Option<u32>,
    pub running: Option<u32>,
    /// The provider counts every request first, because an estimate was once too low (10-money.md 3.3).
    pub strict_bound: bool,
}

fn display_name(text: &str) -> Result<String, Field> {
    rules::display_name(text).ok_or_else(|| Field::new("display_name", "Use at most 60 characters."))
}

fn email(text: &str) -> Result<String, Field> {
    rules::email(text).ok_or_else(|| Field::new("email", "Enter a full e-mail address, such as name@example.com."))
}

/// Says which field a UNIQUE rule of the table has refused.
fn taken(error: StoreError) -> OpsError {
    if error.is_duplicate("users.username") {
        OpsError::Wrong(vec![NameProblem::Taken.into()])
    } else if error.is_duplicate("users.email_key") {
        OpsError::wrong("email", "Another account has this address.")
    } else {
        OpsError::Store(error)
    }
}

impl Accounts {
    /// Makes a customer by hand. The link sets the first password; show it once, nobody can read it again.
    pub async fn create_customer(
        &self,
        by: By,
        new: NewAccount,
        note: String,
    ) -> Result<(Id<Usr>, PasswordLink), OpsError> {
        let site = self.config.site.clone();
        self.act(by, move |tx, acting| {
            let mut wrong = Vec::new();
            let mut say = |field: Field| wrong.push(field);
            let brand = &tx.settings().brand.name;
            let name = rules::username(&new.username, brand).map_err(|p| say(p.into())).unwrap_or_default();
            let shown = display_name(&new.display_name).map_err(&mut say).unwrap_or_default();
            let address = new.email.as_deref().map(str::trim).filter(|text| !text.is_empty());
            let address = address.map(email).transpose().map_err(&mut say).unwrap_or_default();
            if !wrong.is_empty() {
                return Err(OpsError::Wrong(wrong));
            }
            let sql = "SELECT coalesce(max(id), 0) + 1 FROM users";
            let user: UserId = tx.prepare_cached(sql)?.query_row((), |r| r.get(0))?;
            let id = Id::<Usr>::random();
            let sealed = address
                .as_ref()
                .map(|text| tx.seal(Purpose::Customer, &places::user_email(user), text.as_bytes()))
                .transpose()?;
            let key = address.as_ref().map(|text| tx.vault().mac(Domain::Email, text.as_bytes()));
            tx.prepare_cached(
                "INSERT INTO users (id, public_id, username, display_name, email_enc, email_key, country, account_kind,
                                    restricted_owner, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            )?
            .execute(rusqlite::params![
                user,
                id,
                name,
                shown,
                sealed,
                key,
                new.country,
                new.kind,
                new.restricted_owner,
                tx.now()
            ])
            .map_err(|error| taken(error.into()))?;
            ledger::open_wallet(tx, user)?;
            let link = first_password_link(tx, &site, user)?.ok_or(StoreError::NotFound("the new customer"))?;
            let note = needed_note(tx, Some(user), &note)?;
            let told = Told::new(json!({"username": name, "country": new.country})).noted(note);
            acting.log(tx, "customer.created", ("customer", &id.to_string()), told)?;
            Ok((id, link))
        })
        .await
    }

    /// The version of what operators can change about a customer. Read it before the page is made, and send it back with
    /// the change.
    pub async fn customer_version(&self, id: Id<Usr>) -> Result<String, OpsError> {
        self.store().read(move |c| version(c, Subject::find(c, id)?.user)).await
    }

    /// Changes facts about a customer, with a note (PAR-136). Who they are and where decides what an account may use, so
    /// those facts are for owners. `seen` is [`Accounts::customer_version`] of the page.
    pub async fn change_customer(
        &self,
        by: By,
        id: Id<Usr>,
        seen: String,
        change: Change,
        note: String,
    ) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            if change.country.is_some() || change.kind.is_some() || change.restricted_owner.is_some() {
                acting.owner()?;
            }
            let subject = Subject::find(tx, id)?.alive()?;
            if version(tx, subject.user)? != seen {
                return Err(OpsError::Changed);
            }
            let (before, after) = apply(tx, subject.user, &change)?;
            let note = needed_note(tx, Some(subject.user), &note)?;
            subject.log(tx, acting, "customer.changed", Told::change(before, after).noted(note))
        })
        .await
    }

    /// Writes down that an operator has opened a customer's page (accounts.md 7.3).
    pub async fn customer_was_viewed(&self, by: By, id: Id<Usr>) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            let subject = Subject::find(tx, id)?;
            subject.log(tx, acting, "customer.viewed", Told::default())
        })
        .await
    }

    /// Puts an account on hold (PAR-137): signed out everywhere, no key works, running requests stop. The balance stays.
    /// The customer reads `reason` in a mail. Needs a fresh code.
    pub async fn freeze_customer(&self, by: By, id: Id<Usr>, reason: String, note: String) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            let subject = Subject::find(tx, id)?;
            if subject.state != AccountState::Active {
                return Err(OpsError::refused("Only an active account can be put on hold."));
            }
            let reason = sentence(&reason, "reason")?;
            let note = needed_note(tx, Some(subject.user), &note)?;
            acting.stepped()?;
            set_state(tx, subject.user, AccountState::Frozen, Some(&reason))?;
            session::end_all(tx, subject.user, None, EndReason::Frozen)?;
            // A program that was allowed a moment ago must not come in when the hold is over.
            withdraw(tx, subject.user)?;
            // Also ends its live streams on every server.
            signals::send(tx, &Stop::User(id))?;
            tx.closed(ClosedKind::AccountFrozen, id.to_string());
            let notice = blance_shapes::Notice::AccountFrozen { reason };
            outbox::push(tx, To::Customer(subject.user), &notice, &format!("frozen:{id}:{}", tx.now().get()))?;
            let told = Told::change(json!({"state": "active"}), json!({"state": "frozen"})).noted(note);
            subject.log(tx, acting, "customer.frozen", told)
        })
        .await
    }

    /// Ends a hold. The keys work again as they were. Needs a fresh code; staff can only end their own.
    pub async fn unfreeze_customer(&self, by: By, id: Id<Usr>, note: String) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            let subject = Subject::find(tx, id)?;
            if subject.state != AccountState::Frozen {
                return Err(OpsError::refused("This account is not on hold."));
            }
            acting.may_lift(tx, "customer.frozen", ("customer", &subject.id))?;
            let note = needed_note(tx, Some(subject.user), &note)?;
            acting.stepped()?;
            set_state(tx, subject.user, AccountState::Active, None)?;
            let told = Told::change(json!({"state": "frozen"}), json!({"state": "active"})).noted(note);
            subject.log(tx, acting, "customer.unfrozen", told)
        })
        .await
    }

    /// Closes an account whose customer has asked for it outside the website: everything of it stops now, and it is erased
    /// after seven days. `gives_up` is their answer about the credit that is left: the amount they know of, so credit that
    /// came in since is never lost. For an account that is closing already only this answer changes: without it nobody
    /// erases an account with credit. Owners only, because taking credit is theirs; needs a fresh code.
    pub async fn close_customer(
        &self,
        by: By,
        id: Id<Usr>,
        gives_up: Option<Micros>,
        note: String,
    ) -> Result<Ms, OpsError> {
        self.act(by, move |tx, acting| {
            acting.owner()?;
            let subject = Subject::find(tx, id)?.alive()?;
            let balance = ledger::wallet(tx, subject.user)?.balance;
            if gives_up.is_some_and(|known| balance > known) {
                return Err(OpsError::Changed);
            }
            let note = needed_note(tx, Some(subject.user), &note)?;
            acting.stepped()?;
            let on = begin_closing(tx, subject.user, gives_up.is_some(), None)?;
            let after = json!({"state": "closing", "on": on, "gives_up": gives_up.is_some()});
            let told = Told::change(json!({"state": subject.state}), after).noted(note);
            // What is given up is named here: the job that takes it runs days later, and nobody stands behind it.
            let amount = gives_up.is_some().then_some(-balance).filter(|amount| !amount.is_zero());
            subject.log(tx, acting, "customer.closed", Told { amount, ..told })?;
            Ok(on)
        })
        .await
    }

    /// Opens an account again that waits for its erasure. One that was on hold before goes back to that: the hold is ended
    /// apart, with [`Accounts::unfreeze_customer`]. Owners only, with a fresh code. Returns the state it has now.
    pub async fn reopen_customer(&self, by: By, id: Id<Usr>, note: String) -> Result<AccountState, OpsError> {
        self.act(by, move |tx, acting| {
            acting.owner()?;
            let subject = Subject::find(tx, id)?;
            let note = needed_note(tx, Some(subject.user), &note)?;
            acting.stepped()?;
            let state =
                reopen(tx, subject.user, None)?.ok_or_else(|| OpsError::refused("This account is not closing."))?;
            let told = Told::change(json!({"state": subject.state}), json!({"state": state})).noted(note);
            subject.log(tx, acting, "customer.reopened", told)?;
            Ok(state)
        })
        .await
    }

    /// Gives an account limits of its own, or the general ones back. Owners only. `seen` as in
    /// [`Accounts::change_customer`].
    pub async fn limit_customer(
        &self,
        by: By,
        id: Id<Usr>,
        seen: String,
        limits: Limits,
        note: String,
    ) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            acting.owner()?;
            let subject = Subject::find(tx, id)?.alive()?;
            if version(tx, subject.user)? != seen {
                return Err(OpsError::Changed);
            }
            for (name, value) in [("per_minute", limits.per_minute), ("running", limits.running)] {
                if value.is_some_and(|value| !(1..=100_000).contains(&value)) {
                    return Err(OpsError::wrong(name, "Write a whole number from 1 to 100.000, or nothing."));
                }
            }
            let sql = "SELECT u.max_per_minute, u.max_running, w.strict_bound FROM users u
                       JOIN wallets w ON w.user_id = u.id WHERE u.id = ?1";
            let old = tx.prepare_cached(sql)?.query_row([subject.user], |r| {
                Ok(Limits { per_minute: r.get(0)?, running: r.get(1)?, strict_bound: r.get(2)? })
            })?;
            tx.prepare_cached("UPDATE users SET max_per_minute = ?2, max_running = ?3 WHERE id = ?1")?.execute((
                subject.user,
                limits.per_minute,
                limits.running,
            ))?;
            ledger::set_strict(tx, subject.user, limits.strict_bound)?;
            let note = needed_note(tx, Some(subject.user), &note)?;
            let show = |l: Limits| json!({"per_minute": l.per_minute, "running": l.running, "strict": l.strict_bound});
            subject.log(tx, acting, "customer.limited", Told::change(show(old), show(limits)).noted(note))
        })
        .await
    }

    /// Marks one of the owner's own accounts: it is served before a provider has allowed resale (35-security.md 2). Owners
    /// only, with a fresh code; at most five.
    pub async fn set_internal(&self, by: By, id: Id<Usr>, internal: bool, note: String) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            acting.owner()?;
            let subject = Subject::find(tx, id)?.alive()?;
            let sql = "SELECT internal FROM users WHERE id = ?1";
            let old: bool = tx.prepare_cached(sql)?.query_row([subject.user], |r| r.get(0))?;
            if old == internal {
                // The page said the opposite, so somebody was faster.
                return Err(OpsError::Changed);
            }
            let sql = "SELECT count(*) FROM users WHERE internal = 1 AND state <> 'erased' AND id <> ?1";
            let others: u32 = tx.prepare_cached(sql)?.query_row([subject.user], |r| r.get(0))?;
            if internal && others >= MOST_INTERNAL {
                return Err(OpsError::refused("There are 5 internal accounts already, the largest number."));
            }
            let note = needed_note(tx, Some(subject.user), &note)?;
            acting.stepped()?;
            tx.prepare_cached("UPDATE users SET internal = ?2 WHERE id = ?1")?.execute((subject.user, internal))?;
            let told = Told::change(json!({"internal": old}), json!({"internal": internal})).noted(note);
            subject.log(tx, acting, "customer.internal", told)
        })
        .await
    }
}

/// A short word that changes with every fact an operator can edit. The database has no version for a customer, because the
/// customer edits the same row.
fn version(c: &Conn, user: UserId) -> Result<String, OpsError> {
    let sql =
        "SELECT json_array(u.username, u.display_name, u.country, u.account_kind, u.restricted_owner, u.time_zone,
                                 u.language, u.remark, u.max_per_minute, u.max_running, w.strict_bound)
               FROM users u JOIN wallets w ON w.user_id = u.id WHERE u.id = ?1";
    let facts: String = c.prepare_cached(sql)?.query_row([user], |r| r.get(0))?;
    // Only a hash travels with the page: a remark is not for its source text.
    Ok(BASE64URL_NOPAD.encode(&Sha256::digest(facts.as_bytes())[..12]))
}

fn set_state(tx: &Tx, user: UserId, state: AccountState, reason: Option<&str>) -> Result<(), StoreError> {
    tx.prepare_cached("UPDATE users SET state = ?2, state_reason = ?3, state_at = ?4 WHERE id = ?1")?.execute((
        user,
        state,
        reason,
        tx.now(),
    ))?;
    Ok(())
}

/// A sentence that the customer will read.
pub(super) fn sentence(text: &str, field: &'static str) -> Result<String, OpsError> {
    let text = text.trim();
    if text.chars().count() < 3 || text.chars().count() > 500 || text.chars().any(|c| c.is_control() && c != '\n') {
        return Err(OpsError::wrong(field, "Write 3 to 500 characters. The customer reads this."));
    }
    Ok(text.to_owned())
}

/// Writes what is there and returns it before and after. A name of a person is only said to have changed.
fn apply(tx: &Tx, user: UserId, change: &Change) -> Result<(Value, Value), OpsError> {
    let mut wrong = Vec::new();
    let mut say = |field: Field| wrong.push(field);
    let brand = &tx.settings().brand.name;
    let name = change.username.as_deref().map(|text| rules::username(text, brand));
    let name = name.transpose().map_err(|problem| say(problem.into())).unwrap_or_default();
    let shown = change.display_name.as_deref().map(display_name).transpose().map_err(&mut say).unwrap_or_default();
    let zone = change.time_zone.as_deref().map(|text| {
        Zone::parse(text)
            .map(|zone| zone.name().to_owned())
            .map_err(|_| Field::new("time_zone", "Choose a time zone from the list."))
    });
    let zone = zone.transpose().map_err(&mut say).unwrap_or_default();
    if change.remark.as_ref().is_some_and(|text| text.chars().count() > 2_000) {
        say(Field::new("remark", "Use at most 2.000 characters."));
    }
    if !wrong.is_empty() {
        return Err(OpsError::Wrong(wrong));
    }
    let facts = |tx: &Tx| -> Result<Map<String, Value>, OpsError> {
        let sql =
            "SELECT username, country, account_kind, restricted_owner, time_zone, language FROM users WHERE id = ?1";
        let row = tx.prepare_cached(sql)?.query_row([user], |r| {
            Ok(json!({
                "username": r.get::<_, String>(0)?,
                "country": r.get::<_, Option<String>>(1)?,
                "account_kind": r.get::<_, Option<String>>(2)?,
                "restricted_owner": r.get::<_, Option<bool>>(3)?,
                "time_zone": r.get::<_, String>(4)?,
                "language": r.get::<_, String>(5)?,
            }))
        })?;
        Ok(row.as_object().cloned().unwrap_or_default())
    };
    let mut before = facts(tx)?;
    tx.prepare_cached(
        "UPDATE users SET username = coalesce(?2, username), display_name = coalesce(?3, display_name),
                country = coalesce(?4, country), account_kind = coalesce(?5, account_kind),
                restricted_owner = coalesce(?6, restricted_owner), time_zone = coalesce(?7, time_zone),
                remark = coalesce(?8, remark), language = coalesce(?9, language) WHERE id = ?1",
    )?
    .execute(rusqlite::params![
        user,
        name,
        shown,
        change.country,
        change.kind,
        change.restricted_owner,
        zone,
        &change.remark,
        change.language.map(Language::as_str)
    ])
    .map_err(|error| taken(error.into()))?;
    let mut after = facts(tx)?;
    before.retain(|key, value| after.get(key) != Some(value));
    after.retain(|key, _| before.contains_key(key));
    for (field, is_new) in [("display_name", change.display_name.is_some()), ("remark", change.remark.is_some())] {
        if is_new {
            after.insert(field.to_owned(), json!("changed"));
        }
    }
    Ok((before.into(), after.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reason_is_a_sentence() {
        assert!(sentence(" ok ", "reason").is_err() && sentence("Because.", "reason").is_ok());
    }
}
