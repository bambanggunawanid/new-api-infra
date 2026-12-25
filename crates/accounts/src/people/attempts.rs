//! Attempts to sign in: how many there may be, for whom they count, and what follows.
//!
//! Every attempt takes its places in the counters before its password is looked at, so many at once get no more guesses
//! than one after the other. The counters of a typed name are saved under its hash, whether anybody has the name or not:
//! after a restart, too, nobody can see from them who has an account.

use blance_common::{Ms, Network, UserId};
use blance_shapes::Notice;
use blance_store::outbox::{self, To};
use blance_store::throttles::{self, Rule, Throttle};
use blance_store::{Conn, StoreError, Tx};
use blance_vault::Domain;
use data_encoding::HEXLOWER;
use serde_json::json;

use super::events::{self, kind};
use super::known::Known;
use super::password::email_of;
use super::person::Person;
use super::seats::Seat;
use super::sign_in::SignInError;
use super::throttle::{self, Place, Throttles};
use super::turnstile::{Action, Check};
use crate::Accounts;

/// The three counters of a typed name for browsers that are not known.
const NAME_RULES: [(&str, Rule); 3] =
    [("short", throttle::NAME_SHORT), ("hour", throttle::NAME_HOUR), ("row", throttle::NAME_ROW)];
/// All of them in the table, for a search along its key.
const SAVED: (&str, &str) = ("sign_in:", "sign_in;");
/// Three counters each for 100,000 names. Beyond that the oldest go.
const MOST_SAVED: u32 = 300_000;

/// The name of the counters of a typed name. User name and address have separate ones: a stranger who sees that wrong
/// passwords for a name also count for an address has learned that both belong together.
pub(super) fn name_key(c: &Conn, name: &str) -> String {
    HEXLOWER.encode(&c.vault().mac(Domain::TypedName, name.as_bytes()))
}

fn bucket(key: &str, which: &str) -> String {
    format!("sign_in:{key}:{which}")
}

/// What is written down about a typed name.
pub(super) type Saved = [Option<Throttle>; 3];

/// Counters that another server, or this one before a restart, has written down.
pub(super) fn saved(c: &Conn, key: &str) -> Result<Saved, StoreError> {
    let mut saved = [None; 3];
    for (slot, (which, _)) in saved.iter_mut().zip(NAME_RULES) {
        *slot = throttles::get(c, &bucket(key, which))?;
    }
    Ok(saved)
}

/// One attempt, while it is at work.
pub(super) struct Attempt<'a> {
    /// The browser, when it has signed in to this account before. It has a counter of its own.
    pub known: Option<Known>,
    places: Vec<Place>,
    _seat: Seat<'a>,
}

impl Accounts {
    /// Lets an attempt begin, or says why not. `known` has been compared with the account already.
    pub(super) async fn begin_attempt(
        &self,
        key: &str,
        saved: &Saved,
        known: Option<Known>,
        check: &str,
        net: &Network,
    ) -> Result<Attempt<'_>, SignInError> {
        let (throttles, seats) = (&self.people.throttles, &self.people.seats);
        if let Some(known) = known {
            let seat = seats.take(&known.bucket()).ok_or(SignInError::Busy)?;
            // A known browser that guesses becomes a stranger for a while.
            if let Ok(place) = throttles.take(&known.bucket(), throttle::KNOWN_BROWSER, self.store.now()) {
                return Ok(Attempt { known: Some(known), places: vec![place], _seat: seat });
            }
        }
        let mut is_checked = false;
        loop {
            let seat = seats.take(key).ok_or(SignInError::Busy)?;
            if let Some(places) = places(throttles, key, &net.net(), saved, is_checked, self.store.now())? {
                return Ok(Attempt { known: None, places, _seat: seat });
            }
            drop(seat);
            self.check_person(check, net).await?;
            is_checked = true;
        }
    }

    async fn check_person(&self, token: &str, net: &Network) -> Result<(), SignInError> {
        let Some(turnstile) = &self.people.turnstile else { return Ok(()) };
        if token.is_empty() {
            return Err(SignInError::CheckNeeded);
        }
        match turnstile.check(token, Action::SignIn, net).await {
            Check::Refused => Err(SignInError::CheckFailed),
            // When Cloudflare is away, the counters alone guard the door. Nobody is locked out by a fault there.
            Check::Passed | Check::NoAnswer => Ok(()),
        }
    }

    /// The password was right, or nobody could look at it: the attempt does not count.
    pub(super) fn uncount(&self, attempt: &mut Attempt<'_>) {
        self.people.throttles.give_back(attempt.places.drain(..));
    }

    /// The password was wrong. What has to be written is written after the answer, and it is the same work for a name that
    /// nobody has.
    pub(super) async fn note_wrong(&self, name: String, key: String, attempt: &Attempt<'_>) {
        if attempt.known.is_some() {
            return;
        }
        let everywhere = self.people.throttles.count("everywhere", throttle::EVERYWHERE, self.store.now());
        let is_flood = everywhere.fails == throttle::EVERYWHERE.most;
        let store = self.store.clone();
        let work = async move {
            if let Err(error) = store.write(move |tx| write_down(tx, &name, &key, is_flood)).await {
                tracing::warn!(%error, "a wrong password was counted only in memory");
            }
        };
        self.people.after(work).await;
    }

    /// Forgets the wrong attempts for these names here. The database has forgotten them already: see [`forget`].
    pub(super) fn forget_attempts(&self, keys: &[String]) {
        for (which, _) in NAME_RULES {
            keys.iter().for_each(|key| self.people.throttles.clear(&bucket(key, which)));
        }
    }

    /// Throws the oldest counters of typed names away when there are too many. A job does it once an hour.
    pub(crate) async fn trim_attempts(&self) -> Result<(), StoreError> {
        let (from, to) = SAVED;
        let sql = "SELECT window_at FROM throttles WHERE bucket >= ?1 AND bucket < ?2
                   ORDER BY window_at DESC LIMIT 1 OFFSET ?3";
        let oldest: Option<Ms> = self
            .store
            .read(move |c| {
                let mut statement = c.prepare_cached(sql)?;
                let mut rows = statement.query((from, to, MOST_SAVED))?;
                Ok::<_, StoreError>(rows.next()?.map(|r| r.get(0)).transpose()?)
            })
            .await?;
        let Some(oldest) = oldest else { return Ok(()) };
        let sql = "DELETE FROM throttles WHERE bucket IN
                   (SELECT bucket FROM throttles WHERE bucket >= ?1 AND bucket < ?2 AND window_at <= ?3 LIMIT 500)";
        while self
            .store
            .write(move |tx| Ok::<_, StoreError>(tx.prepare_cached(sql)?.execute((from, to, oldest))?))
            .await?
            > 0
        {}
        Ok(())
    }
}

/// Takes the places of a browser that is not known. `None`: a check that a person is there comes first.
fn places(
    throttles: &Throttles,
    key: &str,
    net: &str,
    saved: &Saved,
    is_checked: bool,
    now: Ms,
) -> Result<Option<Vec<Place>>, SignInError> {
    let names = NAME_RULES.map(|(which, rule)| (bucket(key, which), rule));
    let nets = [("short", throttle::NET_SHORT), ("hour", throttle::NET_HOUR)];
    let nets = nets.map(|(which, rule)| (format!("net:{which}:{net}"), rule));
    let mut open = throttles.open();
    for ((bucket, rule), saved) in names.iter().zip(saved) {
        if let Some(saved) = saved {
            open.learn(bucket, *saved, *rule, now);
        }
    }
    let [short, hour, row] = names.each_ref().map(|(bucket, rule)| open.look(bucket, *rule, now));
    let [net_short, net_hour] = nets.each_ref().map(|(bucket, rule)| open.look(bucket, *rule, now));
    if row.wait(now).is_some() {
        return Err(SignInError::UntilReset);
    }
    if let Some(wait) = hour.wait(now).max(net_hour.wait(now)) {
        return Err(SignInError::Wait(wait));
    }
    let everywhere = open.look("everywhere", throttle::EVERYWHERE, now);
    let is_suspect = short.fails >= throttle::NAME_SHORT.most
        || net_short.fails >= throttle::NET_SHORT.most
        || everywhere.fails >= throttle::EVERYWHERE.most;
    if is_suspect && !is_checked {
        return Ok(None);
    }
    Ok(Some(names.into_iter().chain(nets).map(|(bucket, rule)| open.take(bucket, rule, now)).collect()))
}

/// Counts a wrong password in the database, and tells the owner or the operators when it becomes an attack.
fn write_down(tx: &Tx, name: &str, key: &str, is_flood: bool) -> Result<(), StoreError> {
    let now = tx.now();
    if is_flood {
        let what = "More than 300 wrong passwords within one minute. Sign-in asks new browsers for the bot check.";
        let notice = Notice::Oddity { what: what.to_owned() };
        outbox::push(tx, To::Operators, &notice, &format!("sign_in_flood:{}", now.get().div_euclid(3_600_000)))?;
    }
    throttles::fail(tx, &bucket(key, "short"), throttle::NAME_SHORT)?;
    throttle::fail_in_a_row(tx, &bucket(key, "row"), throttle::NAME_ROW)?;
    let tries = throttles::fail(tx, &bucket(key, "hour"), throttle::NAME_HOUR)?.fails;
    let person = Person::named(tx, name)?;
    if let Some(person) = person.filter(|_| tries >= throttle::NAME_HOUR.most) {
        let dedupe = once_a_day(tx, "sign_in_attack", person.user);
        if outbox::push(tx, To::Customer(person.user), &Notice::SignInAttack { tries }, &dedupe)? > 0 {
            events::event(tx, person.user, kind::SIGN_IN_ATTACK, None, &json!({ "tries": tries }))?;
        }
    }
    Ok(())
}

/// The `dedupe` text of a warning that comes once a day at most.
pub(super) fn once_a_day(tx: &Tx, what: &str, user: UserId) -> String {
    format!("{what}:{}:{}", user.0, blance_common::wib::day_start(tx.now()).get())
}

/// Forgets the wrong attempts for the name and the address of a customer: the right password, or a new one, ends the
/// count. Returns the names of the counters for [`Accounts::forget_attempts`], once the transaction is over.
pub(super) fn forget(tx: &Tx, user: UserId) -> Result<Vec<String>, StoreError> {
    let username: String =
        tx.prepare_cached("SELECT username FROM users WHERE id = ?1")?.query_row([user], |r| r.get(0))?;
    let mut keys = vec![name_key(tx, &username)];
    keys.extend(email_of(tx, user)?.map(|email| name_key(tx, email.expose())));
    for key in &keys {
        throttles::clear(tx, &bucket(key, ""))?;
    }
    Ok(keys)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const NOW: Ms = Ms::new(1_798_009_200_000);

    /// Whether an attempt was let in, `false` when the bot check comes first.
    fn attempt(throttles: &Throttles, name: &str, net: &str, now: Ms) -> Result<bool, SignInError> {
        let first = places(throttles, name, net, &[None; 3], false, now)?;
        if first.is_none() {
            places(throttles, name, net, &[None; 3], true, now)?;
        }
        Ok(first.is_some())
    }

    /// PAR-297: networks and names are counted apart.
    #[test]
    fn a_network_that_tries_many_names_first_shows_a_person_and_then_waits() {
        let throttles = Throttles::new();
        for number in 0..200 {
            let is_let_in = attempt(&throttles, &format!("name{number}"), "203.0.113.5", NOW).unwrap();
            assert_eq!(is_let_in, number < 30, "attempt {number}");
        }
        assert!(matches!(attempt(&throttles, "budi", "203.0.113.5", NOW), Err(SignInError::Wait(_))));
        assert!(attempt(&throttles, "budi", "203.0.113.6", NOW).unwrap());
        assert!(attempt(&throttles, "budi", "203.0.113.5", NOW.plus(Duration::from_secs(3_600))).unwrap());
    }

    #[test]
    fn a_flood_over_the_whole_site_asks_everybody_for_a_minute() {
        let throttles = Throttles::new();
        for _ in 0..300 {
            throttles.count("everywhere", throttle::EVERYWHERE, NOW);
        }
        assert!(!attempt(&throttles, "ayu", "198.51.100.2", NOW).unwrap());
        assert!(attempt(&throttles, "citra", "198.51.100.3", NOW.plus(Duration::from_secs(60))).unwrap());
    }

    #[test]
    fn what_was_written_down_stops_the_first_attempt_after_a_restart() {
        let blocked = Throttle { fails: 20, window_at: NOW, blocked_until: Some(NOW.plus(Duration::from_secs(60))) };
        let result = places(&Throttles::new(), "budi", "198.51.100.1", &[None, Some(blocked), None], true, NOW);
        assert!(matches!(result, Err(SignInError::Wait(wait)) if wait == Duration::from_secs(60)));
    }

    #[test]
    fn waiting_times_are_whole_minutes() {
        let text = |seconds| SignInError::Wait(Duration::from_secs(seconds)).to_string();
        assert_eq!(text(700), "Too many attempts. Try again in 12 minutes, or reset your password.");
        assert_eq!(text(5), "Too many attempts. Try again in 1 minute, or reset your password.");
        assert_eq!(SignInError::Busy.status(), 503);
    }
}
