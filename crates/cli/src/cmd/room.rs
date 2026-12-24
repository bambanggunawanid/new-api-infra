//! Room for another key. A sign-in lets only as much be spent as the customer has allowed, and at first the key of this
//! computer has all of that. Another key then needs a part of its cap. That allows nobody more than before.

use blance_client::{Account, Error};
use blance_common::Id;
use blance_money::Micros;
use blance_shapes::{CapPeriod, Code, Key, KeyChange};

use super::keys::shell_word;
use crate::app::App;
use crate::fail::{Done, Failure};
use crate::screen::text::{cap, rp};

/// A part of the cap of this computer's key that has gone to another key.
#[derive(Clone, Debug)]
pub struct Moved {
    own: Id<blance_common::Key>,
    name: String,
    version: i64,
    before: Micros,
    now: Micros,
    period: CapPeriod,
}

/// What a key needs.
pub struct Need<'a> {
    /// The key that gets it. `None`: it does not exist yet.
    pub key: Option<&'a Key>,
    pub name: &'a str,
    pub part: Micros,
    pub period: CapPeriod,
    /// Whether it would do as well to confirm it on the website.
    pub on_the_website: bool,
}

/// Makes a key or raises its cap. When only the key of this computer is in the way, the customer is asked for a part of
/// its cap, and it is tried once more.
pub async fn with<T>(
    app: &mut App,
    account: &Account,
    need: Need<'_>,
    attempt: impl AsyncFn() -> Result<T, Error>,
) -> Done<(T, Option<Moved>)> {
    let refused = match attempt().await {
        Err(error) if error.is(Code::ConfirmInBrowser) => Failure::from(error),
        made => return Ok((made?, None)),
    };
    let Some(own) = own_key(app, account).await.filter(|own| need.key.is_none_or(|key| are_of_one_maker(own, key)))
    else {
        return Err(refused);
    };
    let most = cap(own.cap_idr_micro, own.cap_period);
    let by_hand = format!(
        "The key of this computer counts with its whole cap of {most}.\nLower it first: blance keys cap {} AMOUNT",
        shell_word(&own.name)
    );
    let there = refused.todo.as_ref().filter(|_| need.on_the_website);
    let todo = there.map_or_else(|| by_hand.clone(), |there| format!("{there}\nOr stay here. {by_hand}"));
    let can_ask = app.yes || (app.out.term.input && !app.out.json);
    let Some(stays) = without(&own, &need).filter(|_| can_ask) else { return Err(refused.todo(todo)) };
    let question = format!(
        "The key of this computer may spend {most}, and that is all you allowed here.\nTake {} of it for \"{}\"? {} \
         stay with this computer.",
        rp(need.part),
        need.name,
        rp(stays)
    );
    if !app.confirm(&question)? {
        return Err(refused.todo(todo));
    }
    let less = KeyChange { version: own.version, cap_idr_micro: Some(stays), ..KeyChange::default() };
    let version = account.change_key(own.id, &less).await?.version;
    let moved =
        Moved { own: own.id, name: own.name, version, before: own.cap_idr_micro, now: stays, period: own.cap_period };
    match attempt().await {
        Ok(done) => {
            app.out.say(&format!("The key of this computer now has a cap of {}.", cap(stays, moved.period)))?;
            Ok((done, Some(moved)))
        }
        Err(error) => Err(moved.back(account, error.into()).await),
    }
}

impl<'a> Need<'a> {
    /// Another cap for a key that is there. Of a cap for the same period only the difference is missing.
    pub fn of_cap(key: &'a Key, most: Micros, period: CapPeriod) -> Self {
        let old = if key.cap_period == period { key.cap_idr_micro } else { Micros::ZERO };
        Self { key: Some(key), name: &key.name, part: most.minus_or_zero(old), period, on_the_website: true }
    }
}

/// Whether room is what a key lacks: a sign-in can raise only keys that it made itself, and its first one has it all.
fn are_of_one_maker(own: &Key, key: &Key) -> bool {
    let maker = |key: &Key| key.made_by.as_ref().map(|made| made.id.clone());
    own.id != key.id && maker(own).is_some() && maker(own) == maker(key)
}

async fn own_key(app: &App, account: &Account) -> Option<Key> {
    let own = app.credential().await.ok().flatten()?.key_id?;
    account.key(own).await.ok()
}

/// The cap that stays with the key of this computer. `None`: the two begin again at other times, or it would be at its cap
/// at once.
fn without(own: &Key, need: &Need<'_>) -> Option<Micros> {
    let (used, stays) = (own.spent_idr_micro + own.held_idr_micro, own.cap_idr_micro.minus_or_zero(need.part));
    (own.cap_period == need.period && need.part.is_positive() && stays > used).then_some(stays)
}

impl Moved {
    /// It was for nothing: the key of this computer gets its cap again. Gives the failure, with what is left to do.
    pub async fn back(self, account: &Account, why: Failure) -> Failure {
        let change = KeyChange { version: self.version, cap_idr_micro: Some(self.before), ..KeyChange::default() };
        if account.change_key(self.own, &change).await.is_ok() {
            return why;
        }
        let left = format!(
            "The key of this computer still has the lower cap of {}. Set it back: blance keys cap {} {}",
            cap(self.now, self.period),
            shell_word(&self.name),
            self.before.whole_rupiah()
        );
        let todo = why.todo.as_ref().map_or_else(|| left.clone(), |todo| format!("{todo}\n{left}"));
        why.todo(todo)
    }
}

#[cfg(test)]
mod tests {
    use blance_shapes::MadeBy;

    use super::*;

    fn own(cap: i64, spent: i64, held: i64, period: CapPeriod) -> Key {
        let at = "2026-12-23T07:00:00.000Z";
        let key = serde_json::json!({
            "id": "key_7Kq2mZ0aBcDeFgHi", "name": "here", "kind": "device", "tile": 1, "prefix": "sk-blc-7Kq2", "last4": "9fWx",
            "state": "working", "cap_idr_micro": Micros::rupiah(cap), "cap_period": period, "version": 1,
            "spent_idr_micro": Micros::rupiah(spent), "held_idr_micro": Micros::rupiah(held), "left_idr_micro": 0,
            "period_started_at": at, "period_ends_at": null, "models": null, "addresses": null, "expires_at": null,
            "last_used_at": null, "created_at": at, "made_by": null
        });
        serde_json::from_value(key).unwrap()
    }

    #[test]
    fn a_part_is_offered_only_when_this_computer_can_go_on() {
        let (month, total) = (CapPeriod::Month, CapPeriod::Total);
        let stays = |own: Key, part, period| {
            let need = Need { key: None, name: "ci", part: Micros::rupiah(part), period, on_the_website: true };
            without(&own, &need).map(Micros::whole_rupiah)
        };
        assert_eq!(stays(own(50_000, 0, 0, month), 30_000, month), Some(20_000));
        assert_eq!(stays(own(50_000, 19_000, 999, month), 30_000, month), Some(20_000));
        assert_eq!(stays(own(50_000, 19_000, 1_000, month), 30_000, month), None, "it would be at its cap");
        assert_eq!(stays(own(50_000, 0, 0, month), 50_000, month), None, "nothing would stay");
        assert_eq!(stays(own(50_000, 0, 0, month), 900_000, month), None);
        assert_eq!(stays(own(50_000, 0, 0, month), 0, month), None, "room is not what is missing");
        assert_eq!(stays(own(50_000, 0, 0, month), 10_000, total), None, "the two begin again at other times");
    }

    #[test]
    fn room_helps_only_keys_of_the_same_sign_in() {
        let made = |id: &str, by: Option<&str>| {
            let mut key = own(50_000, 0, 0, CapPeriod::Month);
            key.id = format!("key_{}", id.repeat(16)).parse().unwrap();
            key.made_by = by.map(|by| MadeBy { id: format!("dev_{by}"), name: None });
            key
        };
        let own = made("1", Some("a"));
        assert!(are_of_one_maker(&own, &made("2", Some("a"))));
        assert!(!are_of_one_maker(&own, &made("2", Some("b"))), "another computer made it");
        assert!(!are_of_one_maker(&own, &made("2", None)), "it was made on the website");
        assert!(!are_of_one_maker(&own, &own), "a key cannot lend to itself");
        assert!(!are_of_one_maker(&made("1", None), &made("2", None)));
    }
}
