//! What ends, ends at once: a removed token, a session, a program that was allowed by mistake (35-security.md 5 and 6).

use std::sync::Arc;
use std::time::Duration;

use blance_accounts::house::KeyError;
use blance_accounts::house::programs::{Allow, NewToken, TokenForm};
use blance_common::{Id, KeyId, Network};
use blance_money::Micros;
use blance_shapes::{CapPeriod, KeyChange, KeyState, KeySwitch, Notice, Scope};
use blance_store::facts;

use super::common::{Shop, hours, minutes, network};
use super::market::{grant, made, market, new_token, wish};

async fn run(shop: &Shop, name: &str) {
    let job = shop.accounts.house_jobs().into_iter().find(|job| job.name == name).unwrap();
    (job.run)(shop.db.store.now()).await.unwrap();
}

async fn state(shop: &Shop, key: KeyId) -> KeyState {
    shop.db.read(move |c| facts::key(c, key)).await.state
}

fn working(version: i64) -> KeyChange {
    KeyChange { version, switch: Some(KeySwitch::Working), ..KeyChange::default() }
}

#[tokio::test]
async fn a_removed_token_makes_and_resumes_nothing() {
    let (shop, budi, visit, _) = market().await;
    let token = grant(&shop, &visit, new_token(100_000)).await;
    let old = made(&shop, &budi, &token, wish("old", 40_000, CapPeriod::Month)).await;
    let id = shop.accounts.tokens(&visit.customer).await.unwrap()[0].id;
    shop.accounts.remove_token(&visit, id).await.unwrap();
    // These calls had passed `token` a moment before the customer pressed Remove.
    let late = shop.accounts.create_key(&token, wish("late", 60_000, CapPeriod::Month), None).await;
    let version = shop.db.read(move |c| facts::key(c, old.row)).await.version;
    let resumed = shop.accounts.update_key(&token, old.id, working(version)).await;
    let paused = shop.accounts.pause_key(&token, old.id, false).await;
    assert!(matches!(late, Err(KeyError::SignedOut)), "{late:?}");
    assert!(matches!(resumed, Err(KeyError::SignedOut)) && matches!(paused, Err(KeyError::SignedOut)));
    assert_eq!(state(&shop, old.row).await, KeyState::Paused);
}

#[tokio::test]
async fn a_token_has_the_scopes_and_the_allowance_of_its_row() {
    let (shop, budi, visit, _) = market().await;
    let token = grant(&shop, &visit, new_token(100_000)).await;
    let key = made(&shop, &budi, &token, wish("a", 1, CapPeriod::Month)).await;
    shop.db.sql("UPDATE personal_tokens SET allowance = 5000000").await;
    let more = shop.accounts.create_key(&token, wish("b", 5, CapPeriod::Month), None).await;
    assert!(matches!(more, Err(KeyError::ConfirmInBrowser(_))));
    shop.db.sql("UPDATE personal_tokens SET scopes = '[]'").await;
    let refused = shop.accounts.pause_key(&token, key.id, false).await;
    assert!(matches!(refused, Err(KeyError::ScopeMissing(Scope::KeysWrite))));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_that_races_with_the_removal_leaves_no_key() {
    let (shop, _, visit, _) = market().await;
    let shop = Arc::new(shop);
    for round in 0..60 {
        let made = shop.accounts.create_token(&visit, new_token(1_000), None).await.unwrap();
        let calls: Vec<_> = (0..4)
            .map(|n| {
                let (shop, bearer) = (shop.clone(), made.secret.expose().clone());
                tokio::spawn(async move {
                    let from = Network::local();
                    let Ok(grant) = shop.accounts.token(&bearer, Scope::KeysWrite, &from).await else { return };
                    let new = wish(&format!("k{n}"), 250, CapPeriod::Month);
                    let _ = shop.accounts.create_key(&grant, new, None).await;
                })
            })
            .collect();
        if round % 2 == 0 {
            tokio::task::yield_now().await;
        }
        shop.accounts.remove_token(&visit, made.id).await.unwrap();
        for call in calls {
            call.await.unwrap();
        }
        let left: i64 = shop.db.one("SELECT count(*) FROM api_keys WHERE state = 'active'").await;
        assert_eq!(left, 0, "round {round}");
        shop.db.sql("UPDATE api_keys SET state = 'deleted', secret_enc = NULL, lookup_hash = NULL").await;
    }
}

#[tokio::test]
async fn a_page_whose_session_has_ended_opens_nothing() {
    let (shop, budi, visit, _) = market().await;
    let key = shop.db.key(&budi).await;
    let (user, session) = (budi.user, visit.session.as_str().to_owned());
    shop.db
        .write(move |tx| {
            tx.execute(
                "INSERT INTO sessions (id, user_id, cur_hash, created_at, rotated_at, last_seen_at, expires_at, auth_at,
                                       method, ended_at)
                 VALUES (?1, ?2, randomblob(32), 1, 1, 1, ?3, 1, 'password', ?3)",
                (session, user, tx.now()),
            )?;
            Ok(())
        })
        .await;
    let accounts = &shop.accounts;
    accounts.remember_bot("sample_bot".to_owned()).await.unwrap();
    let month = CapPeriod::Month;
    for (what, refused) in [
        ("create", accounts.create_key(&visit, wish("a", 1, month), None).await.map(drop)),
        (
            "update",
            accounts.update_key(&visit, key.id, KeyChange { version: 1, ..KeyChange::default() }).await.map(drop),
        ),
        ("reveal", accounts.reveal_key(&visit, key.id).await.map(drop)),
        ("token", accounts.create_token(&visit, new_token(1), None).await.map(drop)),
        ("telegram", accounts.offer_telegram(&visit, Micros::rupiah(1), month).await.map(drop)),
    ] {
        assert!(matches!(refused, Err(KeyError::SignedOut)), "{what}: {refused:?}");
    }
}

/// Keys go with the token that made them also when its time is over; otherwise one would go on for ever, and nobody could
/// see where it comes from.
#[tokio::test]
async fn security_5_keys_stop_when_the_time_of_their_token_is_over_and_the_customer_is_told_before() {
    let (shop, budi, visit, _) = market().await;
    let token = grant(&shop, &visit, new_token(100_000)).await;
    let key = made(&shop, &budi, &token, wish("ci", 50_000, CapPeriod::Month)).await;
    let short = grant(&shop, &visit, NewToken { name: "short".to_owned(), days: 7, ..new_token(1_000) }).await;
    made(&shop, &budi, &short, wish("for a week", 1_000, CapPeriod::Month)).await;
    let told = |notice: Option<Notice>| match notice {
        Some(Notice::KeysChanged { events }) => {
            events.into_iter().map(|e| (e.key_name, e.what, e.by.unwrap())).collect()
        }
        other => panic!("{other:?}"),
    };
    let line = |key: &str, what: &str, by: &str| (key.to_owned(), what.to_owned(), by.to_owned());
    let quiet = async || {
        run(&shop, "programs_end").await;
        run(&shop, "key_mails").await;
        shop.mails().await
    };
    quiet().await;
    shop.db.later(hours(24 * 7));
    let events: Vec<_> = told(quiet().await.pop());
    assert_eq!(events, [line("for a week", "stopped", "short")], "nobody warns of a week that was chosen");
    shop.db.later(hours(24 * 76));
    let events: Vec<_> = told(quiet().await.pop());
    assert_eq!(events, [line("ci", "stops within 7 days", "deploy")]);
    shop.db.later(hours(24));
    assert!(quiet().await.is_empty(), "once");
    assert_eq!(state(&shop, key.row).await, KeyState::Unused);
    shop.db.later(hours(24 * 6));
    let events: Vec<_> = told(quiet().await.pop());
    assert_eq!(events, [line("ci", "stopped", "deploy")]);
    assert_eq!(state(&shop, key.row).await, KeyState::Paused);
    // The customer can let it go on, and then it does.
    let version = shop.db.read(move |c| facts::key(c, key.row)).await.version;
    shop.accounts.update_key(&shop.visit(&budi), key.id, working(version)).await.unwrap();
    assert!(quiet().await.iter().all(|notice| matches!(notice, Notice::KeysChanged { .. })));
    assert_eq!(state(&shop, key.row).await, KeyState::Unused);
}

fn allow(rupiah: i64) -> Allow {
    Allow { cap: Micros::rupiah(rupiah), period: CapPeriod::Month, keys_write: true, same_person: true }
}

/// A program that asked with a code, and the form with which it fetches its token.
async fn asked(shop: &Shop) -> (String, TokenForm) {
    let from = network("198.51.100.1", "ID");
    let start = shop.accounts.start_code_sign_in("blance-cli", "", "stranger", &from).await.unwrap();
    let form = TokenForm {
        grant_type: "urn:ietf:params:oauth:grant-type:device_code".to_owned(),
        client_id: "blance-cli".to_owned(),
        device_code: start.device_code,
        ..TokenForm::default()
    };
    (start.user_code, form)
}

#[tokio::test]
async fn an_allowed_program_can_be_sent_away_before_and_after_it_has_come() {
    let (shop, budi, _, _) = market().await;
    for has_come in [false, true] {
        let (code, form) = asked(&shop).await;
        let visit = shop.visit(&budi);
        let ask = shop.accounts.look_up_code(&visit, &code).await.unwrap();
        shop.accounts.approve_code(&visit, ask.id.clone(), allow(100_000)).await.unwrap();
        let waiting = shop.accounts.waiting_programs(&visit.customer).await.unwrap();
        assert_eq!((waiting.len(), &waiting[0].id, waiting[0].name.as_str()), (1, &ask.id, "stranger"));
        assert_eq!(waiting[0].allowance, Micros::rupiah(100_000));
        let answer = if has_come { Some(shop.accounts.exchange(form.clone()).await.unwrap()) } else { None };
        // "Oh no": the same button in both cases.
        shop.accounts.deny_code(&visit, ask.id.clone()).await.unwrap();
        assert!(shop.accounts.waiting_programs(&visit.customer).await.unwrap().is_empty());
        shop.db.later(Duration::from_secs(5));
        assert!(shop.accounts.exchange(form).await.is_err());
        assert!(shop.accounts.devices(&visit.customer).await.unwrap().is_empty());
        if let Some(answer) = answer {
            let from = Network::local();
            assert!(shop.accounts.token(&answer.access_token, Scope::AccountRead, &from).await.is_err());
        }
        assert!(shop.accounts.deny_code(&visit, ask.id).await.is_err(), "there is nothing left to send away");
    }
    let user = budi.user;
    assert!(shop.db.read(move |c| facts::keys(c, user)).await.is_empty(), "no key was left");
}

#[tokio::test]
async fn a_program_that_was_allowed_before_a_hold_does_not_come_in_after_it() {
    let (shop, budi, visit, _) = market().await;
    let (code, form) = asked(&shop).await;
    let ask = shop.accounts.look_up_code(&visit, &code).await.unwrap();
    shop.accounts.approve_code(&visit, ask.id, allow(100_000)).await.unwrap();
    let boss = shop.boss("ayu", blance_accounts::Role::Owner).await;
    let (reason, note) = ("We are looking into a payment.".to_owned(), "asked by mail".to_owned());
    shop.accounts.freeze_customer(shop.with_code(&boss), budi.id, reason, note.clone()).await.unwrap();
    shop.accounts.unfreeze_customer(shop.with_code(&boss), budi.id, note).await.unwrap();
    assert!(shop.accounts.exchange(form).await.is_err());
}

#[tokio::test]
async fn clients_7_3_a_device_whose_own_key_is_used_is_not_idle() {
    let (shop, budi, visit, model) = market().await;
    let (code, form) = asked(&shop).await;
    let ask = shop.accounts.look_up_code(&visit, &code).await.unwrap();
    shop.accounts.approve_code(&visit, ask.id, allow(100_000)).await.unwrap();
    let answer = shop.accounts.exchange(form).await.unwrap();
    let id = shop.db.one::<String>("SELECT public_id FROM api_keys").await.parse::<Id<_>>().unwrap();
    let key = super::market::as_test_key(&shop, &budi, blance_common::Secret::new(answer.api_key), id).await;
    let from = Network::local();
    shop.db.later(hours(24 * 80));
    // An editor uses the key; nobody calls the command line.
    shop.db.request(&key, &model, 1).await;
    shop.db.later(hours(24 * 80));
    run(&shop, "programs_end").await;
    assert_eq!(shop.accounts.devices(&visit.customer).await.unwrap().len(), 1);
    assert!(shop.accounts.token(&answer.access_token, Scope::AccountRead, &from).await.is_ok());
    shop.accounts.write_last_used().await.unwrap();
    shop.db.later(hours(24 * 90) - minutes(1));
    run(&shop, "programs_end").await;
    assert_eq!(shop.accounts.devices(&visit.customer).await.unwrap().len(), 1, "the token counts as well");
    shop.db.later(hours(24 * 90));
    run(&shop, "programs_end").await;
    assert_eq!(shop.db.one::<String>("SELECT state FROM api_keys").await, "deleted");
    let ended = shop.db.one::<String>("SELECT end_reason FROM devices").await;
    assert_eq!(ended, "expired");
}
