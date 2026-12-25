//! Linking a Telegram user needs both sides (30-accounts.md 17, E39).

use blance_accounts::KeyError;
use blance_accounts::Visit;
use blance_accounts::telegram::{GuestChange, LinkError};
use blance_common::{Id, Tgl};
use blance_money::Micros;
use blance_shapes::{CapPeriod, KeyKind, KeyState, LinkClaim, TelegramSettings};
use blance_store::facts;
use blance_store::names::LinkState;
use blance_vault::Domain;

use super::common::{Shop, hours, minutes};
use super::market::{grant, made, market, new_token, wish};

async fn shop() -> Shop {
    let shop = Shop::new();
    shop.accounts.remember_bot("sample_bot".to_owned()).await.unwrap();
    shop
}

async fn offer(shop: &Shop, visit: &Visit) -> (Id<Tgl>, String) {
    let offer = shop.accounts.offer_telegram(visit, Micros::rupiah(25_000), CapPeriod::Month).await.unwrap();
    let code = offer.address.0.strip_prefix("https://t.me/sample_bot?start=").unwrap().to_owned();
    assert_eq!(code.len(), 22);
    (offer.id, code)
}

fn claim(code: &str, person: i64) -> LinkClaim {
    LinkClaim {
        code: code.to_owned(),
        telegram_user_id: person,
        name: "Budi S.".to_owned(),
        username: Some("budi_s".to_owned()),
        language: "id".to_owned(),
    }
}

/// Goes through all three steps.
async fn linked(shop: &Shop, visit: &Visit, person: i64) -> Id<Tgl> {
    let (id, code) = offer(shop, visit).await;
    shop.accounts.claim_telegram(claim(&code, person)).await.unwrap();
    shop.accounts.allow_telegram(visit, id).await.unwrap();
    id
}

#[tokio::test]
async fn nothing_works_before_both_sides_have_agreed() {
    let shop = shop().await;
    let (budi, visit) = shop.buyer("budi").await;
    let (id, code) = offer(&shop, &visit).await;
    let seen = shop.accounts.check_telegram(&code, 77).await.unwrap();
    assert_eq!((seen.email_masked.as_str(), seen.cap_idr_micro), ("b***i@example.com", Micros::rupiah(25_000)));
    assert!(shop.accounts.check_telegram(&code, 77).await.is_ok(), "looking does not use it up");
    assert!(matches!(shop.accounts.telegram_guest(77).await, Err(KeyError::NotFound)));
    assert!(matches!(shop.accounts.allow_telegram(&visit, id).await, Err(KeyError::NotFound)), "nobody has claimed it");

    shop.accounts.claim_telegram(claim(&code, 77)).await.unwrap();
    assert!(matches!(shop.accounts.claim_telegram(claim(&code, 78)).await, Err(LinkError::Unknown)), "once");
    shop.accounts.claim_telegram(claim(&code, 77)).await.unwrap();
    assert!(shop.accounts.check_telegram(&code, 77).await.is_ok(), "77 may ask again, and nothing changes");
    assert!(matches!(shop.accounts.check_telegram(&code, 78).await, Err(LinkError::Unknown)));
    let user = shop.accounts.telegram_user(77).await.unwrap().unwrap();
    assert!(!user.linked && user.key_id.is_none());
    assert!(matches!(shop.accounts.telegram_guest(77).await, Err(KeyError::NotFound)));
    assert_eq!(shop.db.one::<i64>("SELECT count(*) FROM api_keys").await, 0, "no key before Allow");
    let views = shop.accounts.telegram_links(&visit.customer).await.unwrap();
    assert_eq!((views[0].state, views[0].name.as_deref()), (LinkState::Claimed, Some("Budi S.")));
    assert_eq!(views[0].username.as_deref(), Some("budi_s"));
    let (_, dewi) = shop.buyer("dewi").await;
    assert!(matches!(shop.accounts.allow_telegram(&dewi, id).await, Err(KeyError::NotFound)));

    shop.accounts.allow_telegram(&visit, id).await.unwrap();
    let guest = shop.accounts.telegram_guest(77).await.unwrap();
    assert_eq!((guest.customer.user, guest.link, guest.country), (budi.user, id, visit.network.country));
    let key = shop.db.read(move |c| facts::key(c, guest.key.unwrap().0)).await;
    assert_eq!(
        (key.kind, key.cap_idr_micro, key.cap_period),
        (KeyKind::Telegram, Micros::rupiah(25_000), CapPeriod::Month)
    );
    let views = shop.accounts.telegram_links(&visit.customer).await.unwrap();
    assert_eq!((views[0].state, views[0].name.as_deref()), (LinkState::Linked, None), "the name is forgotten");
    assert_eq!(views[0].username, None);
    assert!(shop.notices().await.contains(&"telegram_linked".to_owned()));

    shop.accounts.end_telegram(&visit, id).await.unwrap();
    assert!(shop.accounts.telegram_guest(77).await.is_err());
    assert_eq!(shop.db.one::<String>("SELECT state FROM api_keys").await, "deleted");
}

#[tokio::test]
async fn an_offer_waits_ten_minutes_and_a_new_one_replaces_it() {
    let shop = shop().await;
    let (budi, visit) = shop.buyer("budi").await;
    let (_, old) = offer(&shop, &visit).await;
    let (id, code) = offer(&shop, &visit).await;
    assert!(matches!(shop.accounts.check_telegram(&old, 77).await, Err(LinkError::Unknown)));
    shop.db.later(minutes(9));
    shop.accounts.claim_telegram(claim(&code, 77)).await.unwrap();
    shop.db.later(minutes(10));
    assert!(
        matches!(shop.accounts.allow_telegram(&visit, id).await, Err(KeyError::NotFound)),
        "nobody answered in time"
    );
    let job = shop.accounts.jobs().into_iter().find(|job| job.name == "telegram_links").unwrap();
    (job.run)(shop.db.store.now()).await.unwrap();
    let left: i64 = shop
        .db
        .one(
            "SELECT count(*) FROM telegram_links WHERE state <> 'ended' OR claimed_name IS NOT NULL
                     OR claimed_username IS NOT NULL",
        )
        .await;
    assert_eq!(left, 0);
    assert!(matches!(
        shop.accounts.offer_telegram(&visit, Micros::rupiah(1), CapPeriod::Month).await,
        Err(KeyError::ConfirmFirst)
    ));
    let visit = shop.visit(&budi);
    let (id, _) = offer(&shop, &visit).await;
    shop.accounts.end_telegram(&visit, id).await.unwrap();
    assert!(shop.accounts.telegram_links(&visit.customer).await.unwrap().is_empty());
    let quiet = Shop::new();
    let (_, visit) = quiet.buyer("budi").await;
    let off = quiet.accounts.offer_telegram(&visit, Micros::rupiah(1), CapPeriod::Month).await;
    assert!(matches!(off, Err(KeyError::NotOffered(_))), "the bot has never said its name");
}

/// Blank letters push the real user name out of sight, or a first name claims to be somebody else's user name.
#[tokio::test]
async fn a_claim_shows_name_and_user_name_apart_and_without_blank_letters() {
    let shop = shop().await;
    let (_, visit) = shop.buyer("budi").await;
    let (_, other) = shop.buyer("dewi").await;
    let (id, code) = offer(&shop, &visit).await;
    let name = format!("Budi (@budi_k){}", "\u{2800}\u{3164}".repeat(20));
    let mallory = LinkClaim { name, username: Some("mallory".to_owned()), ..claim(&code, 66) };
    shop.accounts.claim_telegram(mallory).await.unwrap();
    let link = shop.accounts.telegram_links(&visit.customer).await.unwrap().remove(0);
    assert_eq!((link.name.as_deref(), link.username.as_deref()), (Some("Budi (@budi_k)"), Some("mallory")));
    assert!(shop.accounts.had_telegram(&visit.customer, id).await.unwrap());
    assert!(!shop.accounts.had_telegram(&other.customer, id).await.unwrap());
}

/// The Telegram name is forgotten after Allow, so the keys have to tell the links apart.
#[tokio::test]
async fn the_key_of_a_second_telegram_account_has_a_name_of_its_own() {
    let shop = shop().await;
    let (_, visit) = shop.buyer("budi").await;
    let first = linked(&shop, &visit, 77).await;
    linked(&shop, &visit, 78).await;
    let names = "SELECT group_concat(name, ', ') FROM (SELECT name FROM api_keys WHERE state <> 'deleted' ORDER BY id)";
    assert_eq!(shop.db.one::<String>(names).await, "Telegram, Telegram 2");
    shop.accounts.end_telegram(&visit, first).await.unwrap();
    linked(&shop, &visit, 79).await;
    assert_eq!(shop.db.one::<String>(names).await, "Telegram 2, Telegram");
}

#[tokio::test]
async fn one_person_has_one_account_and_one_account_has_three_people() {
    let shop = shop().await;
    let (_, budi) = shop.buyer("budi").await;
    let (_, dewi) = shop.buyer("dewi").await;
    linked(&shop, &budi, 77).await;
    let (id, code) = offer(&shop, &dewi).await;
    let claimed = shop.accounts.claim_telegram(claim(&code, 77)).await.unwrap();
    assert!(claimed.link_id == id && !claimed.linked, "the answer is about the new link, not the old one");
    let user = shop.accounts.telegram_user(77).await.unwrap().unwrap();
    assert!(
        user.linked && user.waiting == [id],
        "until Allow the old account counts, and the new link is seen beside it"
    );
    shop.accounts.allow_telegram(&dewi, id).await.unwrap();
    assert_eq!(shop.accounts.telegram_guest(77).await.unwrap().customer.id, dewi.customer.id);
    assert!(shop.accounts.telegram_links(&budi.customer).await.unwrap().is_empty());
    for person in 1..=3 {
        linked(&shop, &budi, person).await;
    }
    let full = shop.accounts.offer_telegram(&budi, Micros::rupiah(1), CapPeriod::Month).await;
    assert!(matches!(full, Err(KeyError::TooMany(_))));
    shop.db
        .write(|tx| {
            let hash = tx.vault().mac(Domain::Barred, b"telegram|99");
            let row = (hash, tx.now(), tx.now().plus(hours(1)));
            tx.execute(
                "INSERT INTO barred (value_hash, kind, reason, created_at, delete_after) VALUES (?1, 'telegram', 'abuse', ?2, ?3)",
                row,
            )?;
            Ok(())
        })
        .await;
    let (_, code) = offer(&shop, &dewi).await;
    assert!(matches!(shop.accounts.claim_telegram(claim(&code, 99)).await, Err(LinkError::Barred)));
}

#[tokio::test]
async fn the_bot_can_pause_any_key_and_take_back_only_its_own_pause() {
    let shop = shop().await;
    let (budi, visit) = shop.buyer("budi").await;
    linked(&shop, &visit, 77).await;
    let guest = shop.accounts.telegram_guest(77).await.unwrap();
    let key = shop.db.key(&budi).await;
    let undo = || shop.accounts.undo_pause(&guest, key.id);
    let paused = shop.accounts.pause_from_telegram(&guest, key.id).await.unwrap();
    assert!(paused.key.state == KeyState::Paused && paused.can_undo);
    assert_eq!(undo().await.unwrap().state, KeyState::Unused);
    assert_eq!(undo().await.unwrap().state, KeyState::Unused, "a second press finds it done");
    shop.accounts.pause_from_telegram(&guest, key.id).await.unwrap();
    shop.db.later(minutes(10));
    assert!(matches!(undo().await, Err(KeyError::ConfirmInBrowser(_))), "too late");
    let row = key.row.0;
    shop.db.sql(format!("UPDATE api_keys SET state = 'active' WHERE id = {row}")).await;
    shop.accounts.pause_key(&visit, key.id, false).await.unwrap();
    assert!(!shop.accounts.pause_from_telegram(&guest, key.id).await.unwrap().can_undo, "it was paused already");
    assert!(matches!(undo().await, Err(KeyError::ConfirmInBrowser(_))), "paused on the website");
    linked(&shop, &visit, 78).await;
    let other = shop.accounts.telegram_guest(78).await.unwrap();
    shop.db.sql(format!("UPDATE api_keys SET state = 'active' WHERE id = {row}")).await;
    assert!(shop.accounts.pause_from_telegram(&other, key.id).await.unwrap().can_undo);
    assert!(!shop.accounts.pause_from_telegram(&guest, key.id).await.unwrap().can_undo, "another person was first");
    assert!(undo().await.is_err(), "paused by another person");
    let (dewi, _) = shop.buyer("dewi").await;
    let foreign = shop.db.key(&dewi).await;
    assert!(matches!(shop.accounts.pause_from_telegram(&guest, foreign.id).await, Err(KeyError::NotFound)));
}

#[tokio::test]
async fn accounts_17_the_bot_does_not_undo_a_pause_that_somebody_else_wanted_too() {
    let (shop, budi, visit, _) = market().await;
    shop.accounts.remember_bot("sample_bot".to_owned()).await.unwrap();
    linked(&shop, &visit, 77).await;
    linked(&shop, &visit, 78).await;
    let guest = shop.accounts.telegram_guest(77).await.unwrap();
    let other = shop.accounts.telegram_guest(78).await.unwrap();
    let refused = async |id, why: &str| {
        for guest in [&guest, &other] {
            let undone = shop.accounts.undo_pause(guest, id).await;
            assert!(matches!(undone, Err(KeyError::ConfirmInBrowser(_))), "{why}: {undone:?}");
        }
    };
    let key = shop.db.key(&budi).await;
    shop.accounts.pause_from_telegram(&guest, key.id).await.unwrap();
    // The owner presses Pause on the website and reads "Paused".
    assert_eq!(shop.accounts.pause_key(&visit, key.id, true).await.unwrap().state, KeyState::Paused);
    refused(key.id, "the owner paused it too").await;

    let key = shop.db.key_with(&budi, |k| k.tile = 1).await;
    shop.accounts.pause_from_telegram(&guest, key.id).await.unwrap();
    shop.accounts.pause_from_telegram(&other, key.id).await.unwrap();
    refused(key.id, "two people in the bot").await;

    let token = grant(&shop, &visit, new_token(100_000)).await;
    let key = made(&shop, &budi, &token, wish("a", 100_000, CapPeriod::Month)).await;
    shop.accounts.pause_from_telegram(&guest, key.id).await.unwrap();
    let id = shop.accounts.tokens(&visit.customer).await.unwrap()[0].id;
    shop.accounts.remove_token(&visit, id).await.unwrap();
    refused(key.id, "its token was removed").await;
}

#[tokio::test]
async fn a_guest_who_was_disconnected_or_whose_account_is_on_hold_does_nothing() {
    let shop = shop().await;
    let (budi, visit) = shop.buyer("budi").await;
    let id = linked(&shop, &visit, 77).await;
    let guest = shop.accounts.telegram_guest(77).await.unwrap();
    let (one, two) = (shop.db.key(&budi).await, shop.db.key_with(&budi, |k| k.tile = 1).await);
    shop.accounts.pause_from_telegram(&guest, one.id).await.unwrap();
    shop.db.sql("UPDATE users SET state = 'frozen'").await;
    assert!(matches!(shop.accounts.undo_pause(&guest, one.id).await, Err(KeyError::OnHold)));
    shop.db.sql("UPDATE users SET state = 'active'").await;
    shop.accounts.end_telegram(&visit, id).await.unwrap();
    let change = GuestChange { language: Some("en".to_owned()), ..GuestChange::default() };
    for refused in [
        shop.accounts.undo_pause(&guest, one.id).await.map(drop),
        shop.accounts.pause_from_telegram(&guest, two.id).await.map(drop),
        shop.accounts.change_guest(&guest, change).await,
    ] {
        assert!(matches!(refused, Err(KeyError::NotFound)), "{refused:?}");
    }
    let events = "SELECT count(*) FROM security_events WHERE kind = 'telegram_removed'";
    shop.accounts.leave_telegram(&guest).await.unwrap();
    assert_eq!(shop.db.one::<i64>(events).await, 1, "it ends once");
}

#[tokio::test]
async fn a_telegram_name_cannot_turn_the_question_on_the_website_around() {
    let shop = shop().await;
    let (_, visit) = shop.buyer("budi").await;
    let (_, code) = offer(&shop, &visit).await;
    let name = "\u{202e}(idub@) .S iduB\u{2066}\u{200b}".to_owned();
    shop.accounts.claim_telegram(LinkClaim { name, ..claim(&code, 77) }).await.unwrap();
    let links = shop.accounts.telegram_links(&visit.customer).await.unwrap();
    assert_eq!(links[0].name.as_deref(), Some("(idub@) .S iduB"));
}

#[tokio::test]
async fn a_guest_sets_language_model_and_notices_and_can_leave() {
    let shop = shop().await;
    let provider = shop.db.provider("maker", "https://maker.example.com", "secret-key-1").await;
    shop.db.model("sample-1", provider).await;
    let (budi, visit) = shop.buyer("budi").await;
    linked(&shop, &visit, 77).await;
    let guest = shop.accounts.telegram_guest(77).await.unwrap();
    let quiet = TelegramSettings { low_balance: false, ..TelegramSettings::default() };
    let change =
        GuestChange { language: Some("en".to_owned()), model: Some("sample-1".to_owned()), notices: Some(quiet) };
    shop.accounts.change_guest(&guest, change).await.unwrap();
    let user = shop.accounts.telegram_user(77).await.unwrap().unwrap();
    assert_eq!((user.language.as_str(), user.model.as_deref(), user.notices), ("en", Some("sample-1"), quiet));
    assert_eq!(user.cap_idr_micro, Micros::rupiah(25_000));
    for wrong in [
        GuestChange { language: Some("fr".to_owned()), ..GuestChange::default() },
        GuestChange { model: Some("nothing".to_owned()), ..GuestChange::default() },
    ] {
        assert!(matches!(shop.accounts.change_guest(&guest, wrong).await, Err(KeyError::Wrong(_))));
    }
    // The country of the browser counts for 90 days.
    shop.db.later(hours(24 * 90));
    assert_eq!(shop.accounts.telegram_guest(77).await.unwrap().country, None);
    shop.db.sql(format!("UPDATE users SET state = 'frozen' WHERE id = {}", budi.user.0)).await;
    assert!(matches!(shop.accounts.telegram_guest(77).await, Err(KeyError::OnHold)));
    shop.accounts.leave_telegram(&guest).await.unwrap();
    assert!(shop.accounts.telegram_user(77).await.unwrap().is_none());
}

#[tokio::test]
async fn whoever_blocks_the_bot_for_30_days_is_disconnected() {
    let shop = shop().await;
    let (_, visit) = shop.buyer("budi").await;
    linked(&shop, &visit, 77).await;
    linked(&shop, &visit, 78).await;
    let now = shop.db.store.now().get();
    shop.db.sql(format!("UPDATE telegram_links SET blocked_at = {now}")).await;
    assert!(shop.accounts.telegram_links(&visit.customer).await.unwrap().iter().all(|link| link.is_blocked));
    shop.accounts.telegram_is_back(78).await.unwrap();
    shop.db.later(hours(24 * 30 + 1));
    let job = shop.accounts.jobs().into_iter().find(|job| job.name == "telegram_links").unwrap();
    (job.run)(shop.db.store.now()).await.unwrap();
    assert!(shop.accounts.telegram_guest(77).await.is_err() && shop.accounts.telegram_guest(78).await.is_ok());
}
