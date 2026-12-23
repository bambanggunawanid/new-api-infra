//! What a token can do (35-security.md 5): it never widens spending.

use blance_accounts::house::KeyError;
use blance_accounts::house::programs::NewToken;
use blance_common::{Ms, Network, wib};
use blance_money::{Micros, Usage};
use blance_shapes::{CapPeriod, KeyChange, KeyState, KeySwitch, Notice, Scope};
use blance_store::facts;
use blance_store::ledger::{self, Ending, Settle};
use blance_testkit::TestKey;

use super::common::{Shop, hours, minutes};
use super::market::{as_test_key, charged, go_to, grant, made, market, new_token, wish};

fn cap(version: i64, rupiah: i64) -> KeyChange {
    KeyChange { version, cap_idr_micro: Some(Micros::rupiah(rupiah)), ..KeyChange::default() }
}

fn to_the_browser<T: std::fmt::Debug>(result: Result<T, KeyError>) {
    let error = result.unwrap_err();
    assert!(matches!(error, KeyError::ConfirmInBrowser(_)), "{error:?}");
}

#[tokio::test]
async fn a_token_makes_keys_only_within_its_allowance() {
    let shop = Shop::new();
    let (_, visit) = shop.buyer("budi").await;
    let token = grant(&shop, &visit, new_token(100_000)).await;
    let month = CapPeriod::Month;
    let first = shop.accounts.create_key(&token, wish("a", 60_000, month), Some("one".to_owned())).await.unwrap();
    to_the_browser(shop.accounts.create_key(&token, wish("b", 40_001, month), None).await);
    to_the_browser(shop.accounts.create_key(&token, wish("b", 1_291, CapPeriod::Day), None).await);
    let daily = shop.accounts.create_key(&token, wish("b", 1_290, CapPeriod::Day), None).await.unwrap();
    to_the_browser(shop.accounts.update_key(&token, first.key.id, cap(first.key.version, 60_011)).await);
    shop.accounts.update_key(&token, first.key.id, cap(first.key.version, 60_010)).await.unwrap();
    // Another program with the same Idempotency-Key is another wish.
    let other = grant(&shop, &visit, new_token(100_000)).await;
    let twin = shop.accounts.create_key(&other, wish("a", 60_000, month), Some("one".to_owned())).await.unwrap();
    assert!(twin.is_new && twin.key.id != first.key.id);
    let again = shop.accounts.create_key(&token, wish("a", 60_000, month), Some("one".to_owned())).await.unwrap();
    assert_eq!((again.is_new, again.key.id), (false, first.key.id));
    shop.db.later(minutes(10));
    let late = shop.accounts.create_key(&token, wish("a", 60_000, month), Some("one".to_owned())).await;
    assert!(matches!(late, Err(KeyError::AlreadyCreated(_))));
    // A key that is deleted unused makes room again.
    shop.accounts.delete_key(&token, daily.key.id).await.unwrap();
    assert!(shop.accounts.create_key(&token, wish("c", 39_000, CapPeriod::Total), None).await.is_ok());
    let Some(Notice::KeysChanged { events }) = shop.mails().await.pop() else { panic!() };
    assert_eq!(events[0].by.as_deref(), Some("deploy"), "the mail says which program it was");
}

#[tokio::test]
async fn on_other_keys_a_token_can_only_make_less_possible() {
    let shop = Shop::new();
    let (budi, visit) = shop.buyer("budi").await;
    let token = grant(&shop, &visit, new_token(1_000_000)).await;
    let key = shop.db.key(&budi).await;
    let now = || {
        let id = key.row;
        shop.db.read(move |c| facts::key(c, id))
    };
    to_the_browser(shop.accounts.update_key(&token, key.id, cap(1, 50_001)).await);
    let limits = KeyChange { addresses: Some(Some(vec!["203.0.113.7".to_owned()])), ..cap(1, 40_000) };
    let less = shop.accounts.update_key(&token, key.id, limits).await.unwrap();
    assert_eq!(less.cap_idr_micro, Micros::rupiah(40_000));
    let free = KeyChange { addresses: Some(None), version: less.version, ..KeyChange::default() };
    to_the_browser(shop.accounts.update_key(&token, key.id, free).await);
    shop.accounts.pause_key(&token, key.id, false).await.unwrap();
    let resume = KeyChange { version: now().await.version, switch: Some(KeySwitch::Working), ..KeyChange::default() };
    to_the_browser(shop.accounts.update_key(&token, key.id, resume).await);
    assert_eq!(now().await.state, KeyState::Paused);
    shop.accounts.delete_key(&token, key.id).await.unwrap();
}

#[tokio::test]
async fn spending_and_then_lowering_or_deleting_does_not_make_room() {
    let (shop, budi, visit, model) = market().await;
    let token = grant(&shop, &visit, new_token(100)).await;
    let made = shop.accounts.create_key(&token, wish("a", 100, CapPeriod::Month), None).await.unwrap();
    let key = as_test_key(&shop, &budi, made.secret, made.key.id).await;
    shop.db.request(&key, &model, 70).await;
    let lower = shop.accounts.update_key(&token, key.id, cap(made.key.version, 1)).await.unwrap();
    assert_eq!(lower.state, KeyState::AtCap);
    to_the_browser(shop.accounts.create_key(&token, wish("b", 31, CapPeriod::Month), None).await);
    shop.accounts.delete_key(&token, key.id).await.unwrap();
    to_the_browser(shop.accounts.create_key(&token, wish("b", 31, CapPeriod::Month), None).await);
    assert!(shop.accounts.create_key(&token, wish("b", 30, CapPeriod::Month), None).await.is_ok());
    // Next month everything is free again, except what a key without a period may still spend.
    shop.db.later(hours(24 * 31));
    assert!(shop.accounts.create_key(&token, wish("c", 70, CapPeriod::Month), None).await.is_ok());
}

/// The same by somebody who tries hard: large caps, every period, and everything is spent at once, for every period an
/// allowance can have.
#[tokio::test]
async fn security_5_whatever_a_token_does_it_never_spends_more_than_its_allowance() {
    for allowance in CapPeriod::ALL {
        let seeds = [0x9e37_79b9_7f4a_7c15, 0xbf58_476d_1ce4_e5b9, 0x94d0_49bb_1331_11eb, 0x2545_f491_4f6c_dd1d];
        let [a, b, c, d] = seeds.map(|seed| greedy(allowance, seed));
        let spent: i64 = <[i64; 4]>::from(tokio::join!(a, b, c, d)).iter().sum();
        assert!(spent >= 3 * MOST, "{allowance:?}: only {spent} was spent");
    }
}

const MOST: i64 = 512;

/// Makes, changes, deletes and uses keys for some months. Returns what was spent in all.
async fn greedy(allowance: CapPeriod, seed: u64) -> i64 {
    let (shop, budi, visit, model) = market().await;
    let token = grant(&shop, &visit, NewToken { allowance_period: allowance, days: 365, ..new_token(MOST) }).await;
    let mut dice = seed;
    let mut roll = move |sides: usize| {
        dice ^= dice << 13;
        dice ^= dice >> 7;
        dice ^= dice << 17;
        usize::try_from(dice % u64::try_from(sides).unwrap()).unwrap()
    };
    let mut keys: Vec<TestKey> = Vec::new();
    for step in 0..90 {
        match roll(4) {
            0 => {
                let pause = [5, 24, 50, 200][roll(4)];
                shop.db.later(hours(pause));
            }
            1 if !keys.is_empty() && roll(3) == 0 => {
                let key = keys.swap_remove(roll(keys.len()));
                shop.accounts.delete_key(&token, key.id).await.unwrap();
            }
            _ => {
                // A new key, or another cap and period for an old one: as large as it is accepted.
                let (period, of) = (CapPeriod::ALL[roll(4)], roll(keys.len() + 1));
                let mut rupiah = [MOST, 128, 32, 8][roll(4)];
                while rupiah > 0 {
                    let result = if let Some(key) = keys.get(of).cloned() {
                        let version = shop.db.read(move |c| facts::key(c, key.row)).await.version;
                        let change = KeyChange { cap_period: Some(period), ..cap(version, rupiah) };
                        shop.accounts.update_key(&token, key.id, change).await.map(|_| None)
                    } else {
                        shop.accounts.create_key(&token, wish("k", rupiah, period), None).await.map(Some)
                    };
                    match result {
                        Ok(made) => {
                            if let Some(made) = made {
                                keys.push(as_test_key(&shop, &budi, made.secret, made.key.id).await);
                            }
                            break;
                        }
                        Err(KeyError::ConfirmInBrowser(_)) => rupiah /= 2,
                        Err(other) => panic!("{allowance:?}, step {step}: {other:?}"),
                    }
                }
            }
        }
        for key in keys.clone() {
            let left = shop.db.read(move |c| ledger::key_money(c, key.row, c.now())).await.left.whole_rupiah();
            if left > 0 {
                shop.db.request(&key, &model, u64::try_from(left).unwrap()).await;
            }
        }
        let now = shop.db.store.now();
        let since = match allowance {
            CapPeriod::Day => wib::day_start(now),
            CapPeriod::Week => wib::week_start(now),
            CapPeriod::Month => wib::month_start(now),
            CapPeriod::Total => Ms::new(0),
        };
        let sum = charged(&shop, since).await;
        assert!(sum <= MOST, "{allowance:?}, step {step}: {sum}");
    }
    shop.db.is_sound().await;
    charged(&shop, Ms::new(0)).await
}

#[tokio::test]
async fn security_5_another_period_after_spending_everything_does_not_make_room() {
    let (shop, budi, _, model) = market().await;
    go_to(&shop, "2027-01-01T03:00:00Z");
    let token = grant(&shop, &shop.visit(&budi), new_token(1_000)).await;
    let key = made(&shop, &budi, &token, wish("a", 1_000, CapPeriod::Month)).await;
    shop.db.request(&key, &model, 1_000).await;
    // 31 days with Rp 32 would fit, but the month has 30 left and nothing to spend.
    let daily = KeyChange { cap_period: Some(CapPeriod::Day), ..cap(1, 32) };
    to_the_browser(shop.accounts.update_key(&token, key.id, daily.clone()).await);
    shop.db.later(hours(24 * 31));
    let changed = shop.accounts.update_key(&token, key.id, daily).await.unwrap();
    assert_eq!(changed.cap_idr_micro, Micros::rupiah(32), "next month it fits");
}

#[tokio::test]
async fn security_5_a_week_can_touch_two_months() {
    let (shop, budi, _, model) = market().await;
    go_to(&shop, "2026-12-31T03:00:00Z");
    let weekly = NewToken { allowance_period: CapPeriod::Week, ..new_token(1_000) };
    let token = grant(&shop, &shop.visit(&budi), weekly).await;
    to_the_browser(shop.accounts.create_key(&token, wish("a", 501, CapPeriod::Month), None).await);
    let key = made(&shop, &budi, &token, wish("a", 500, CapPeriod::Month)).await;
    shop.db.request(&key, &model, 500).await;
    shop.db.later(hours(24));
    shop.db.request(&key, &model, 500).await;
    assert_eq!(charged(&shop, Ms::parse("2026-12-27T17:00:00Z").unwrap()).await, 1_000, "Thursday and Friday");
}

#[tokio::test]
async fn security_5_what_still_runs_on_a_deleted_key_counts_up_to_its_cap() {
    let (shop, budi, visit, model) = market().await;
    let token = grant(&shop, &visit, new_token(1_000)).await;
    let key = made(&shop, &budi, &token, wish("a", 1_000, CapPeriod::Month)).await;
    let held = shop.db.hold(&key, &model, 50).await;
    shop.accounts.delete_key(&token, key.id).await.unwrap();
    to_the_browser(shop.accounts.create_key(&token, wish("b", 950, CapPeriod::Month), None).await);
    // The request costs more than it held; afterwards the rest is known.
    let settle = Settle { usage: Usage { output: 60, ..Usage::default() }, ..Settle::new(held.request, Ending::Ok) };
    shop.db.write(move |tx| ledger::settle(tx, &settle)).await;
    let spent = charged(&shop, Ms::new(0)).await;
    assert!((50..=60).contains(&spent), "{spent}");
    to_the_browser(shop.accounts.create_key(&token, wish("b", 1_001 - spent, CapPeriod::Month), None).await);
    assert!(shop.accounts.create_key(&token, wish("b", 1_000 - spent, CapPeriod::Month), None).await.is_ok());
}

#[tokio::test]
async fn a_personal_token_is_shown_once_lasts_as_long_as_chosen_and_pauses_its_keys_when_it_goes() {
    let shop = Shop::new();
    let (budi, visit) = shop.buyer("budi").await;
    let once = || Some("form".to_owned());
    let made = shop.accounts.create_token(&visit, new_token(10_000), once()).await.unwrap();
    assert!(matches!(
        shop.accounts.create_token(&visit, new_token(10_000), once()).await,
        Err(KeyError::AlreadyCreated(None))
    ));
    assert!(matches!(
        shop.accounts.create_token(&visit, new_token(1), once()).await,
        Err(KeyError::IdempotencyConflict)
    ));
    let bad = NewToken { name: " ".to_owned(), scopes: Vec::new(), days: 366, ..new_token(-1) };
    let Err(KeyError::Wrong(fields)) = shop.accounts.create_token(&visit, bad, None).await else { panic!() };
    assert_eq!(fields.len(), 4);
    assert_eq!(NewToken::default().scopes, [Scope::AccountRead, Scope::KeysRead], "keys:write is a box to tick");

    let views = shop.accounts.tokens(&visit.customer).await.unwrap();
    assert_eq!((views.len(), views[0].last4.as_str()), (1, &made.secret.expose()[41..]));
    let from = Network::local();
    let token = shop.accounts.token(made.secret.expose(), Scope::KeysWrite, &from).await.unwrap();
    let key = shop.accounts.create_key(&token, wish("ci", 10_000, CapPeriod::Month), None).await.unwrap().key;
    shop.accounts.remove_token(&visit, made.id).await.unwrap();
    assert!(shop.accounts.token(made.secret.expose(), Scope::AccountRead, &from).await.is_err());
    assert!(!shop.accounts.token_lives(&token).await.unwrap());
    let user = budi.user;
    let left = shop.db.read(move |c| facts::keys(c, user)).await;
    assert_eq!((left[0].id, left[0].state), (key.id, KeyState::Paused), "the customer can let it go on");
    let resume = KeyChange { version: left[0].version, switch: Some(KeySwitch::Working), ..KeyChange::default() };
    assert!(shop.accounts.update_key(&visit, key.id, resume).await.is_ok());

    let short = shop.accounts.create_token(&visit, NewToken { days: 1, ..new_token(0) }, None).await.unwrap();
    shop.db.later(hours(24));
    assert!(shop.accounts.token(short.secret.expose(), Scope::AccountRead, &from).await.is_err());
    assert!(matches!(shop.accounts.create_token(&visit, new_token(0), None).await, Err(KeyError::ConfirmFirst)));
}
