//! API keys on the website (accounts.md 5, 35-security.md 6).

use std::sync::{Arc, Mutex};

use blance_accounts::KeyError;
use blance_accounts::keys::find_key;
use blance_common::{Ms, Secret};
use blance_money::Micros;
use blance_shapes::{CapPeriod, KeyChange, KeyKind, KeyState, KeySwitch, Live, NewKey, Notice};
use blance_store::settings;
use serde_json::json;

use super::common::{Shop, hours, minutes};

fn wish(name: &str, rupiah: i64) -> NewKey {
    NewKey {
        name: name.to_owned(),
        cap_idr_micro: Some(Micros::rupiah(rupiah)),
        cap_period: CapPeriod::Total,
        models: None,
        addresses: None,
        expires_at: None,
    }
}

fn change(version: i64) -> KeyChange {
    KeyChange { version, ..KeyChange::default() }
}

fn cap(version: i64, rupiah: i64) -> KeyChange {
    KeyChange { cap_idr_micro: Some(Micros::rupiah(rupiah)), ..change(version) }
}

#[tokio::test]
async fn a_new_key_works_at_once_and_everything_that_is_wrong_is_said_at_once() {
    let shop = Shop::new();
    let provider = shop.db.provider("maker", "https://maker.example.com", "secret-key-1").await;
    shop.db.model("sample-1", provider).await;
    let (_, visit) = shop.buyer("budi").await;
    let made = shop.accounts.create_key(&visit, wish(" my-app ", 100_000), None).await.unwrap();
    assert!(made.secret.expose().starts_with("sk-blc-") && made.is_new);
    assert_eq!((made.key.name.as_str(), made.key.tile, made.key.state), ("my-app", 0, KeyState::Unused));
    let text = made.secret.expose();
    assert_eq!((made.key.prefix.as_str(), made.key.last4.as_str()), (&text[..11], &text[41..]));
    let secret = made.secret.clone();
    assert!(shop.db.read(move |c| find_key(c, &secret)).await.is_some());
    assert!(shop.db.read(|c| find_key(c, &Secret::new("sk-blc-x".to_owned()))).await.is_none());
    // The next keys look different, and a number that is free again is used again.
    let second = shop.accounts.create_key(&visit, wish("b", 1), None).await.unwrap();
    assert_eq!(second.key.tile, 1);
    shop.accounts.delete_key(&visit, made.key.id).await.unwrap();
    assert_eq!(shop.accounts.create_key(&visit, wish("c", 1), None).await.unwrap().key.tile, 0);

    let bad = NewKey {
        models: Some(vec!["no-such-model".to_owned()]),
        addresses: Some(vec!["203.0.113.7.1".to_owned()]),
        expires_at: Some(shop.db.store.now()),
        ..wish("", 0)
    };
    let Err(KeyError::Wrong(fields)) = shop.accounts.create_key(&visit, bad, None).await else { panic!() };
    let names: Vec<&str> = fields.iter().map(|f| f.name).collect();
    assert_eq!(names, ["name", "cap", "models", "addresses", "expires_at"]);
    let without = NewKey { cap_idr_micro: None, ..wish("a", 1) };
    assert!(matches!(shop.accounts.create_key(&visit, without, None).await, Err(KeyError::CapRequired)));
    let good = NewKey {
        models: Some(vec!["sample-1".to_owned(), "sample-1".to_owned()]),
        addresses: Some(vec!["203.0.113.9/24".to_owned()]),
        expires_at: Some(shop.db.store.now().plus(hours(1))),
        ..wish("limited", 5)
    };
    let key = shop.accounts.create_key(&visit, good, None).await.unwrap().key;
    assert_eq!(key.models, Some(vec!["sample-1".to_owned()]));
    assert_eq!(key.addresses, Some(vec!["203.0.113.0/24".to_owned()]));
}

#[tokio::test]
async fn accounts_16_the_same_form_makes_one_key_and_shows_it_for_ten_minutes() {
    let shop = Shop::new();
    let (budi, visit) = shop.buyer("budi").await;
    let once = || Some("form-1".to_owned());
    let calls = (0..8).map(|_| shop.accounts.create_key(&visit, wish("a", 5), once()));
    let mut secrets = Vec::new();
    let mut new = 0;
    for call in calls {
        let made = call.await.unwrap();
        new += u32::from(made.is_new);
        secrets.push(made.secret.expose().clone());
    }
    secrets.dedup();
    assert_eq!((secrets.len(), new), (1, 1));
    let conflict = shop.accounts.create_key(&visit, wish("other", 5), once()).await;
    assert!(matches!(conflict, Err(KeyError::IdempotencyConflict)));
    let (_, other) = shop.buyer("dewi").await;
    assert!(shop.accounts.create_key(&other, wish("a", 5), once()).await.unwrap().is_new, "another customer's form");

    let id = shop.accounts.create_key(&visit, wish("a", 5), once()).await.unwrap().key.id;
    assert_eq!(shop.accounts.fresh_key(&visit, id).await.unwrap().unwrap().expose(), &secrets[0]);
    shop.db.later(minutes(10));
    assert!(shop.accounts.fresh_key(&visit, id).await.unwrap().is_none());
    let late = shop.accounts.create_key(&visit, wish("a", 5), once()).await;
    assert!(matches!(late, Err(KeyError::AlreadyCreated(Some(known))) if known == id));
    // A form that was refused can be sent again.
    let visit = shop.visit(&budi);
    let refused = shop.accounts.create_key(&visit, wish("", 5), Some("form-2".to_owned())).await;
    assert!(matches!(refused, Err(KeyError::Wrong(_))));
    assert!(shop.accounts.create_key(&visit, wish("ok", 5), Some("form-2".to_owned())).await.is_ok());
}

#[tokio::test]
async fn security_6_an_old_sign_in_can_make_less_possible_but_not_more() {
    let shop = Shop::new();
    let (budi, visit) = shop.buyer("budi").await;
    let limited = NewKey {
        addresses: Some(vec!["10.0.0.0/8".to_owned()]),
        expires_at: Some(shop.db.store.now().plus(hours(100))),
        ..wish("a", 50_000)
    };
    let key = shop.accounts.create_key(&visit, limited, None).await.unwrap().key;
    let paused = shop.accounts.create_key(&visit, wish("b", 50_000), None).await.unwrap().key;
    let paused = shop.accounts.pause_key(&visit, paused.id, false).await.unwrap();
    shop.db.later(hours(12));

    let v = key.version;
    let later = Some(Some(shop.db.store.now().plus(hours(500))));
    for (what, id, more) in [
        ("raise", key.id, cap(v, 50_001)),
        ("shorter period", key.id, KeyChange { cap_period: Some(CapPeriod::Month), ..change(v) }),
        ("no addresses", key.id, KeyChange { addresses: Some(None), ..change(v) }),
        ("more addresses", key.id, KeyChange { addresses: Some(Some(vec!["11.0.0.0/8".to_owned()])), ..change(v) }),
        ("no end", key.id, KeyChange { expires_at: Some(None), ..change(v) }),
        ("later end", key.id, KeyChange { expires_at: later, ..change(v) }),
        ("resume", paused.id, KeyChange { switch: Some(KeySwitch::Working), ..change(paused.version) }),
        ("raise and rename", key.id, KeyChange { name: Some("x".to_owned()), ..cap(v, 60_000) }),
    ] {
        let refused = shop.accounts.update_key(&visit, id, more.clone()).await;
        assert!(matches!(refused, Err(KeyError::ConfirmFirst)), "{what}: {refused:?}");
        assert_eq!(shop.db.one::<i64>("SELECT max(version) FROM api_keys WHERE name = 'a'").await, v, "{what}");
    }
    assert!(matches!(shop.accounts.create_key(&visit, wish("c", 1), None).await, Err(KeyError::ConfirmFirst)));
    // Less is always possible.
    let less = KeyChange {
        name: Some("smaller".to_owned()),
        addresses: Some(Some(vec!["10.1.0.0/16".to_owned()])),
        expires_at: Some(Some(shop.db.store.now().plus(hours(1)))),
        ..cap(v, 40_000)
    };
    let less = shop.accounts.update_key(&visit, key.id, less).await.unwrap();
    assert_eq!((less.cap_idr_micro, less.name.as_str()), (Micros::rupiah(40_000), "smaller"));
    shop.accounts.pause_key(&visit, key.id, true).await.unwrap();
    // After the confirmation the same wishes come true.
    let fresh = shop.visit(&budi);
    let raised = shop.accounts.update_key(&fresh, paused.id, cap(paused.version, 90_000)).await.unwrap();
    let more = KeyChange { switch: Some(KeySwitch::Working), ..change(raised.version) };
    assert_eq!(shop.accounts.update_key(&fresh, paused.id, more).await.unwrap().state, KeyState::Unused);
}

#[tokio::test]
async fn one_change_is_one_step_of_the_version_whatever_it_touches() {
    let shop = Shop::new();
    let (budi, visit) = shop.buyer("budi").await;
    let mut key = shop.accounts.create_key(&visit, wish("a", 50_000), None).await.unwrap().key;
    let mut heard = shop.db.store.listen(budi.user).await.unwrap().1;
    let all = |v| KeyChange { name: Some("b".to_owned()), switch: Some(KeySwitch::Paused), ..cap(v, 40_000) };
    let back = |v| KeyChange { name: Some("c".to_owned()), switch: Some(KeySwitch::Working), ..cap(v, 30_000) };
    let changes: [&dyn Fn(i64) -> KeyChange; 2] = [&all, &back];
    for change in changes {
        let changed = shop.accounts.update_key(&visit, key.id, change(key.version)).await.unwrap();
        assert_eq!(changed.version, key.version + 1);
        key = changed;
        // No event may name a version that never came to be: whoever sent it back would be refused.
        loop {
            let event = heard.next().await.unwrap();
            let Live::KeyState { key: told } = &*event else { continue };
            assert!(told.version <= key.version, "{told:?}");
            if *told == key {
                break;
            }
        }
    }
    let same = KeyChange { name: Some("c".to_owned()), ..cap(key.version, 30_000) };
    assert_eq!(shop.accounts.update_key(&visit, key.id, same).await.unwrap().version, key.version, "nothing is new");
}

#[tokio::test]
async fn two_people_cannot_overwrite_each_other_but_a_pause_always_counts() {
    let shop = Shop::new();
    let (_, visit) = shop.buyer("budi").await;
    let key = shop.accounts.create_key(&visit, wish("a", 50_000), None).await.unwrap().key;
    shop.accounts.update_key(&visit, key.id, cap(key.version, 60_000)).await.unwrap();
    let late = shop.accounts.update_key(&visit, key.id, cap(key.version, 10_000)).await;
    assert!(matches!(late, Err(KeyError::VersionConflict)));
    let sneaky = KeyChange { switch: Some(KeySwitch::Paused), ..cap(key.version, 10_000) };
    assert!(matches!(shop.accounts.update_key(&visit, key.id, sneaky).await, Err(KeyError::VersionConflict)));
    let closed = Arc::new(Mutex::new(Vec::new()));
    let journal = closed.clone();
    shop.db.store.on_closed(move |lines| journal.lock().unwrap().extend(lines.iter().map(|l| l.id.clone())));
    let paused = shop.accounts.pause_key(&visit, key.id, true).await.unwrap();
    assert_eq!(paused.state, KeyState::Paused);
    assert_eq!(shop.signals().await, [("key".to_owned(), key.id.to_string())]);
    assert_eq!(*closed.lock().unwrap(), [key.id.to_string()], "a restore must not wake it");
    shop.accounts.stop_key_requests(&visit, key.id).await.unwrap();
    shop.accounts.delete_key(&visit, key.id).await.unwrap();
    assert_eq!(shop.signals().await.len(), 3);
    assert!(matches!(shop.accounts.pause_key(&visit, key.id, false).await, Err(KeyError::NotFound)));
}

#[tokio::test]
async fn e30_a_key_of_somebody_else_does_not_exist() {
    let shop = Shop::new();
    let (_, budi) = shop.buyer("budi").await;
    let (_, dewi) = shop.buyer("dewi").await;
    let key = shop.accounts.create_key(&budi, wish("a", 50_000), None).await.unwrap().key;
    let not_found = |result: Result<(), KeyError>| assert!(matches!(result, Err(KeyError::NotFound)), "{result:?}");
    not_found(shop.accounts.pause_key(&dewi, key.id, true).await.map(drop));
    not_found(shop.accounts.update_key(&dewi, key.id, cap(key.version, 1)).await.map(drop));
    not_found(shop.accounts.delete_key(&dewi, key.id).await);
    not_found(shop.accounts.reveal_key(&dewi, key.id).await.map(drop));
    not_found(shop.accounts.fresh_key(&dewi, key.id).await.map(drop));
    not_found(shop.accounts.stop_key_requests(&dewi, key.id).await);
    assert!(shop.signals().await.is_empty());
}

#[tokio::test]
async fn only_the_owner_stops_a_running_request() {
    let shop = Shop::new();
    let provider = shop.db.provider("maker", "https://maker.example.com", "secret-key-1").await;
    let model = shop.db.model("sample-1", provider).await;
    let (budi, visit) = shop.buyer("budi").await;
    let (_, dewi) = shop.buyer("dewi").await;
    shop.db.credit(budi.user, Micros::rupiah(1_000)).await;
    let key = shop.db.key(&budi).await;
    shop.db.hold(&key, &model, 100).await;
    let id: String = shop.db.one("SELECT public_id FROM requests").await;
    let id = id.parse().unwrap();
    assert!(matches!(shop.accounts.stop_request(&dewi, id).await, Err(KeyError::NotFound)));
    assert!(shop.accounts.stop_request(&visit, id).await.unwrap());
    assert_eq!(shop.signals().await, [("request".to_owned(), id.to_string())]);
}

#[tokio::test]
async fn par_055_revealing_asks_again_is_remembered_and_has_a_limit() {
    let shop = Shop::new();
    let (budi, visit) = shop.buyer("budi").await;
    let made = shop.accounts.create_key(&visit, wish("a", 50_000), None).await.unwrap();
    shop.db.later(minutes(15));
    assert!(matches!(shop.accounts.reveal_key(&visit, made.key.id).await, Err(KeyError::ConfirmFirst)));
    let visit = shop.visit(&budi);
    for _ in 0..20 {
        assert_eq!(shop.accounts.reveal_key(&visit, made.key.id).await.unwrap().expose(), made.secret.expose());
    }
    let refused = shop.accounts.reveal_key(&visit, made.key.id).await.unwrap_err();
    assert_eq!(refused.to_string(), "Too many attempts. Try again in 60 minutes.");
    let events: i64 = shop.db.one("SELECT count(*) FROM security_events WHERE kind = 'key_revealed'").await;
    assert_eq!(events, 20);
    assert!(shop.db.one::<Option<Ms>>("SELECT revealed_at FROM api_keys").await.is_some());
    shop.db.later(hours(1));
    assert!(shop.accounts.reveal_key(&shop.visit(&budi), made.key.id).await.is_ok());
}

#[tokio::test]
async fn an_account_has_a_largest_number_of_keys_and_one_playground_key() {
    let shop = Shop::new();
    let (budi, visit) = shop.buyer("budi").await;
    shop.db.write(|tx| settings::set(tx, "keys.max", &json!(3), "test").map_err(|_| panic!())).await;
    let (a, b) = tokio::join!(shop.accounts.playground_key(&visit), shop.accounts.playground_key(&visit));
    let first = a.unwrap();
    assert_eq!(first, b.unwrap());
    let keys = shop.db.read(move |c| blance_store::facts::keys(c, budi.user)).await;
    assert_eq!((keys.len(), keys[0].kind, keys[0].cap_period), (1, KeyKind::Playground, CapPeriod::Month));
    assert_eq!(keys[0].cap_idr_micro, Micros::rupiah(25_000));
    shop.accounts.delete_key(&visit, first.id).await.unwrap();
    assert_ne!(shop.accounts.playground_key(&visit).await.unwrap(), first);
    shop.accounts.create_key(&visit, wish("a", 1), None).await.unwrap();
    shop.accounts.create_key(&visit, wish("b", 1), None).await.unwrap();
    let full = shop.accounts.create_key(&visit, wish("c", 1), None).await;
    assert!(matches!(full, Err(KeyError::TooManyKeys { most: 3 })), "{full:?}");
}

#[tokio::test]
async fn security_6_one_mail_an_hour_lists_every_key_that_was_made_or_raised() {
    let shop = Shop::new();
    let (budi, visit) = shop.buyer("budi").await;
    let a = shop.accounts.create_key(&visit, wish("a", 1), None).await.unwrap().key;
    shop.accounts.create_key(&visit, wish("b", 1), None).await.unwrap();
    shop.accounts.update_key(&visit, a.id, cap(a.version, 2)).await.unwrap();
    shop.accounts.pause_key(&visit, a.id, false).await.unwrap();
    let told = |notices: Vec<Notice>| -> Vec<Vec<(String, String)>> {
        let events = |notice| match notice {
            Notice::KeysChanged { events } => events.into_iter().map(|e| (e.key_name, e.what)).collect(),
            other => panic!("{other:?}"),
        };
        notices.into_iter().map(events).collect()
    };
    let line = |name: &str, what: &str| (name.to_owned(), what.to_owned());
    assert_eq!(told(shop.mails().await), [vec![line("a", "made")]]);
    let job = shop.accounts.jobs().into_iter().find(|job| job.name == "key_mails").unwrap();
    (job.run)(shop.db.store.now()).await.unwrap();
    assert!(shop.mails().await.is_empty(), "the hour is not over");
    shop.db.later(hours(1));
    (job.run)(shop.db.store.now()).await.unwrap();
    assert_eq!(told(shop.mails().await), [vec![line("b", "made"), line("a", "cap raised")]]);
    shop.db.later(hours(2));
    (job.run)(shop.db.store.now()).await.unwrap();
    assert!(shop.mails().await.is_empty(), "nothing is told twice");
    shop.accounts.create_key(&shop.visit(&budi), wish("c", 1), None).await.unwrap();
    assert_eq!(told(shop.mails().await), [vec![line("c", "made")]], "after a quiet hour it goes out at once");
}

#[tokio::test]
async fn an_account_on_hold_can_pause_and_delete_but_nothing_more() {
    let shop = Shop::new();
    let (budi, visit) = shop.buyer("budi").await;
    let key = shop.accounts.create_key(&visit, wish("a", 50_000), None).await.unwrap().key;
    shop.db.sql(format!("UPDATE users SET state = 'frozen' WHERE id = {}", budi.user.0)).await;
    for refused in [
        shop.accounts.create_key(&visit, wish("b", 1), None).await.map(drop),
        shop.accounts.update_key(&visit, key.id, cap(key.version, 60_000)).await.map(drop),
        shop.accounts.playground_key(&visit).await.map(drop),
    ] {
        assert!(matches!(refused, Err(KeyError::OnHold)), "{refused:?}");
    }
    shop.accounts.update_key(&visit, key.id, cap(key.version, 1_000)).await.unwrap();
    shop.accounts.pause_key(&visit, key.id, false).await.unwrap();
    shop.accounts.delete_key(&visit, key.id).await.unwrap();
}
