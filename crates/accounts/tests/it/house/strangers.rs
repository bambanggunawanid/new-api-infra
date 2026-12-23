//! Things of somebody else, rights of somebody else, and many calls at once.

use std::sync::Arc;

use blance_accounts::Role;
use blance_accounts::catalogue::NewProviderKey;
use blance_accounts::operators::By;
use blance_accounts::programs::{Allow, Authorize, TokenForm};
use blance_accounts::{KeyError, OpsError};
use blance_common::{Id, Tgl, random_base62};
use blance_money::Micros;
use blance_shapes::{CapPeriod, KeyChange, LinkClaim};
use blance_store::names::ModelState;
use blance_store::switches::Target;
use data_encoding::BASE64URL_NOPAD;
use sha2::{Digest as _, Sha256};

use super::common::{Shop, secret};
use super::market::{grant, market, new_token, wish};

async fn linked(shop: &Shop, visit: &blance_accounts::Visit, person: i64) -> Id<Tgl> {
    let offer = shop.accounts.offer_telegram(visit, Micros::rupiah(25_000), CapPeriod::Month).await.unwrap();
    let code = offer.address.0.split_once("start=").unwrap().1.to_owned();
    let claim = LinkClaim { code, telegram_user_id: person, name: "x".to_owned(), language: "en".to_owned() };
    shop.accounts.claim_telegram(claim).await.unwrap();
    shop.accounts.allow_telegram(visit, offer.id).await.unwrap();
    offer.id
}

#[tokio::test]
async fn accounts_8_a_thing_of_somebody_else_is_not_there() {
    let (shop, budi, visit, model) = market().await;
    let a = &shop.accounts;
    a.remember_bot("sample_bot".to_owned()).await.unwrap();
    let (_, eve) = shop.buyer("eve").await;
    let eve_token = grant(&shop, &eve, new_token(100_000)).await;
    linked(&shop, &eve, 78).await;
    let eve_guest = a.telegram_guest(78).await.unwrap();

    let key = shop.db.key(&budi).await;
    let link = linked(&shop, &visit, 77).await;
    grant(&shop, &visit, new_token(100_000)).await;
    let token = a.tokens(&visit.customer).await.unwrap()[0].id;
    let held = shop.db.hold(&key, &model, 5).await;
    let nothing = || KeyChange { version: 1, ..KeyChange::default() };
    for (what, result) in [
        ("update", a.update_key(&eve, key.id, nothing()).await.map(drop)),
        ("pause", a.pause_key(&eve, key.id, true).await.map(drop)),
        ("pause with a token", a.pause_key(&eve_token, key.id, true).await.map(drop)),
        ("delete", a.delete_key(&eve, key.id).await),
        ("delete with a token", a.delete_key(&eve_token, key.id).await),
        ("stop requests", a.stop_key_requests(&eve_token, key.id).await),
        ("stop a request", a.stop_request(&eve, held.id).await.map(drop)),
        ("reveal", a.reveal_key(&eve, key.id).await.map(drop)),
        ("show again", a.fresh_key(&eve, key.id).await.map(drop)),
        ("remove a token", a.remove_token(&eve, token).await),
        ("end a link", a.end_telegram(&eve, link).await),
        ("allow a link", a.allow_telegram(&eve, link).await),
        ("pause in the bot", a.pause_from_telegram(&eve_guest, key.id).await.map(drop)),
        ("undo in the bot", a.undo_pause(&eve_guest, key.id).await.map(drop)),
    ] {
        assert!(matches!(result, Err(KeyError::NotFound)), "{what}: {result:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn many_calls_at_once_get_no_more_than_one_after_the_other() {
    let (shop, budi, visit, _) = market().await;
    let shop = Arc::new(shop);
    let token = grant(&shop, &visit, new_token(100_000)).await;
    let calls: Vec<_> = (0..20)
        .map(|n| {
            let (shop, token) = (shop.clone(), token.clone());
            let new = wish(&format!("k{n}"), 30_000, CapPeriod::Month);
            tokio::spawn(async move { shop.accounts.create_key(&token, new, None).await.is_ok() })
        })
        .collect();
    assert_eq!(count(calls).await, 3, "keys within the allowance");

    let boss = shop.boss("ayu", Role::Owner).await;
    let second = Arc::new(Shop::on(shop.db.second()));
    let code = shop.code(&boss);
    let posts: Vec<_> = (0..10)
        .map(|n| {
            let shop = if n % 2 == 0 { shop.clone() } else { second.clone() };
            let (by, why) = (By::with_code(&boss.visit, code.clone()), || "a mistake".to_owned());
            let (id, reason, note) = (budi.id, why(), why());
            tokio::spawn(async move {
                let amount = Micros::rupiah(1_000);
                shop.accounts.take_credit(by, id, amount, reason, note, random_base62(22)).await.is_ok()
            })
        })
        .collect();
    assert_eq!(count(posts).await, 1, "actions with one code, on two servers");

    let (verifier, redirect) = (random_base62(43), "http://127.0.0.1:49152/callback");
    let ask = Authorize {
        client_id: "blance-cli".to_owned(),
        redirect_uri: redirect.to_owned(),
        code_challenge: BASE64URL_NOPAD.encode(&Sha256::digest(verifier.as_bytes())),
        code_challenge_method: "S256".to_owned(),
        state: "s".to_owned(),
        ..Authorize::default()
    };
    let allow = Allow { cap: Micros::rupiah(1_000), period: CapPeriod::Month, keys_write: false, same_person: false };
    let address = shop.accounts.approve_program(&shop.visit(&budi), ask, allow).await.unwrap();
    let code = address.expose().split_once("code=").unwrap().1.split_once('&').unwrap().0.to_owned();
    let form = TokenForm {
        grant_type: "authorization_code".to_owned(),
        client_id: "blance-cli".to_owned(),
        code,
        code_verifier: verifier,
        redirect_uri: redirect.to_owned(),
        ..TokenForm::default()
    };
    let posts: Vec<_> = (0..10)
        .map(|_| {
            let (shop, form) = (shop.clone(), form.clone());
            tokio::spawn(async move { shop.accounts.exchange(form).await.is_ok() })
        })
        .collect();
    assert_eq!(count(posts).await, 1, "tokens for one code");
    let devices = shop.accounts.devices(&visit.customer).await.unwrap();
    assert!(devices.iter().all(|device| device.ended.is_some()), "and the second post ended that one");
}

async fn count(calls: Vec<tokio::task::JoinHandle<bool>>) -> usize {
    let mut done = 0;
    for call in calls {
        done += usize::from(call.await.unwrap());
    }
    done
}

#[tokio::test]
async fn accounts_7_1_the_staff_can_do_nothing_that_is_for_owners_even_with_a_code() {
    let (shop, budi, _, model) = market().await;
    let rina = shop.boss("rina", Role::Staff).await;
    let a = &shop.accounts;
    let seen = a.provider_detail(model.provider).await.unwrap().updated_at;
    let (by, text) = (|| shop.with_code(&rina), |text: &str| text.to_owned());
    let key = || NewProviderKey { label: String::new(), secret: secret("stolen-key-0001") };
    let (amount, form) = (Micros::rupiah(5), random_base62(22));
    let (address, letter) = (text("https://eve.example.net"), Some(text("letter")));
    for (what, result) in [
        ("invite", a.invite_operator(by(), text("eve"), Role::Owner).await.map(drop)),
        ("role", a.set_operator_role(by(), text("rina"), Role::Owner).await),
        ("off", a.switch_operator_off(by(), text("rina")).await),
        ("login", a.set_operator_login(by(), text("rina"), None).await),
        ("second factor", a.reset_operator_second_factor(by(), text("rina")).await),
        ("internal", a.set_internal(by(), budi.id, true, text("mine")).await),
        ("take", a.take_credit(by(), budi.id, amount, text("mine"), text("mine"), form).await.map(drop)),
        ("lift", a.lift_switch(by(), Target::All, text("mine")).await.map(drop)),
        ("setting", a.change_setting(by(), text("keys.max"), None, None).await),
        ("move", a.move_provider(by(), model.provider, seen, address, key()).await.map(drop)),
        ("approve", a.approve_provider(by(), model.provider, seen, letter, text("mine")).await),
        ("provider on", a.switch_provider_on(by(), model.provider).await),
        ("provider key", a.add_provider_key(by(), model.provider, key()).await.map(drop)),
        ("model on", a.switch_model(by(), model.id, ModelState::On).await),
        ("new data key", a.rotate_data_key(by(), blance_vault::Purpose::Audit).await),
    ] {
        assert!(matches!(result, Err(OpsError::OwnerOnly)), "{what}: {result:?}");
    }
}
