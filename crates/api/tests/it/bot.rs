//! The bot's door: linking, and what a linked person sees and presses (30-accounts.md 17, E39).

use std::time::Duration;

use blance_common::{Id, Tgl};
use blance_money::Micros;
use blance_shapes::{
    Balance, BotFacts, CapPeriod, Code, Floor, Key, KeyState, LinkOffer, ModelCard, Page, Scope, TelegramUser,
    UsageReport,
};
use blance_testkit::Buyer;
use reqwest::Method;
use serde_json::json;

use crate::world::{BOT, RP, Reply, World, typed};

const USERS: &str = "/internal/telegram/users";

/// An offer of the website: its id and the code in the link.
pub async fn offer(world: &World, buyer: &Buyer) -> (Id<Tgl>, String) {
    world.accounts.remember_bot("sample_bot".to_owned()).await.unwrap();
    let offer = world.accounts.offer_telegram(&world.visit(buyer), RP(25_000), CapPeriod::Month).await.unwrap();
    let code = offer.address.0.split_once("start=").unwrap().1.to_owned();
    (offer.id, code)
}

/// Goes through all three steps.
pub async fn linked(world: &World, buyer: &Buyer, person: i64) {
    let (id, code) = offer(world, buyer).await;
    let claim = json!({"code": code, "telegram_user_id": person, "name": "Budi", "language": "id"});
    assert_eq!(world.bot(Method::POST, "/internal/telegram/links", Some(&claim)).await.status, 200);
    world.accounts.allow_telegram(&world.visit(buyer), id).await.unwrap();
}

#[tokio::test]
async fn the_bot_says_its_name_and_hears_what_its_texts_need() {
    let world = World::new().await;
    world.set("brand.support_email", json!("help@example.com")).await;
    let hello = async |bot: &str, name: &str| {
        let here = json!({"bot": bot, "username": name});
        world.bot(Method::POST, "/internal/telegram/bot", Some(&here)).await
    };
    let facts: BotFacts = typed(&hello("ops", "house_bot").await);
    assert_eq!(facts.support_email, "help@example.com");
    assert_eq!(facts.ops_url, "https://ops.example.ts.net:8443");
    assert_eq!(facts.brand, world.db.store.settings().brand.name);
    let budi = world.buyer("budi").await;
    let visit = world.visit(&budi);
    let off = world.accounts.offer_telegram(&visit, RP(1), CapPeriod::Month).await;
    assert!(off.is_err(), "the bot of the operators is not the one for customers");
    assert_eq!(hello("customer", "sample_bot").await.status, 200);
    let offer = world.accounts.offer_telegram(&visit, RP(1), CapPeriod::Month).await.unwrap();
    assert!(offer.address.0.starts_with("https://t.me/sample_bot?start="));
    for (bot, name, field) in [("customer", "a b", "username"), ("other", "sample_bot", "bot")] {
        let refused = hello(bot, name).await;
        refused.is(Code::InvalidRequest);
        assert_eq!(refused.param(), field);
    }
}

#[tokio::test]
async fn e39_nothing_works_before_both_sides_have_agreed() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let (id, code) = offer(&world, &budi).await;
    let check = json!({"code": code, "telegram_user_id": 77});
    let seen: LinkOffer = typed(&world.bot(Method::POST, "/internal/telegram/links/check", Some(&check)).await);
    assert_eq!((seen.email_masked.as_str(), seen.cap_idr_micro), ("b***i@example.com", RP(25_000)));
    let claim = json!({"code": code, "telegram_user_id": 77, "name": "Budi", "language": "id"});
    let user: TelegramUser = typed(&world.bot(Method::POST, "/internal/telegram/links", Some(&claim)).await);
    assert!(!user.linked && user.key_id.is_none() && user.link_id == id);
    // For everybody else the code is used up, and nobody has pressed Allow yet.
    let other = json!({"code": code, "telegram_user_id": 78, "name": "Dewi", "language": "id"});
    world.bot(Method::POST, "/internal/telegram/links", Some(&other)).await.is(Code::NotFound);
    let user: TelegramUser = typed(&world.bot(Method::GET, &format!("{USERS}/77"), None).await);
    assert!(!user.linked);
    for path in ["balance", "floor", "usage", "keys"] {
        world.bot(Method::GET, &format!("{USERS}/77/{path}"), None).await.is(Code::NotFound);
    }
    world.accounts.allow_telegram(&world.visit(&budi), id).await.unwrap();
    let user: TelegramUser = typed(&world.bot(Method::GET, &format!("{USERS}/77"), None).await);
    assert!(user.linked && user.active && user.key_id.is_some());
}

#[tokio::test]
async fn somebody_who_guesses_link_codes_is_silenced_for_an_hour() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let (_, code) = offer(&world, &budi).await;
    let check = async |code: &str, person: i64| {
        let body = json!({"code": code, "telegram_user_id": person});
        world.bot(Method::POST, "/internal/telegram/links/check", Some(&body)).await
    };
    for _ in 0..5 {
        check("wrong", 77).await.is(Code::NotFound);
    }
    let silenced = check(&code, 77).await;
    silenced.is(Code::TooManyAttempts);
    assert_eq!(silenced.header("retry-after"), "3600");
    assert_eq!(check(&code, 78).await.status, 200, "somebody else has their own count");
    world.db.later(Duration::from_secs(3_600));
    check("wrong", 77).await.is(Code::NotFound);
}

#[tokio::test]
async fn a_linked_person_sees_the_account_and_sets_what_the_bot_does() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let provider = world.db.provider("maker", "https://maker.example.com", "secret-1").await;
    let model = world.db.model("sample-1", provider).await;
    let key = world.db.key_with(&budi, |key| key.cap = RP(100_000)).await;
    world.db.request(&key, &model, 700).await;
    linked(&world, &budi, 77).await;
    let read = async |path: &str| world.bot(Method::GET, &format!("{USERS}/77/{path}"), None).await;
    assert_eq!(typed::<Balance>(&read("balance").await).balance_idr_micro, RP(999_300));
    assert_eq!(typed::<Floor>(&read("floor").await).difference(), Micros::ZERO);
    let usage: UsageReport = typed(&read("usage?group_by=model").await);
    assert_eq!((usage.total.cost_idr_micro, usage.groups[0].id.as_str()), (RP(700), "sample-1"));
    read("usage?group_by=x").await.is(Code::InvalidRequest);
    assert_eq!(typed::<Page<Key>>(&read("keys").await).data.len(), 2);
    let cards = async || typed::<Page<ModelCard>>(&read("models").await).data;
    assert_eq!(cards().await.iter().map(|card| card.id.as_str()).collect::<Vec<_>>(), ["sample-1"]);
    world.db.sql("UPDATE api_keys SET models = '[\"another\"]' WHERE kind = 'telegram'").await;
    assert!(cards().await.is_empty(), "the key of the link may not use it");
    world.db.sql("UPDATE api_keys SET models = NULL WHERE kind = 'telegram'").await;
    // A request of another key is none of the chat's business.
    let request: String = world.db.one("SELECT public_id FROM requests").await;
    read(&format!("requests/{request}")).await.is(Code::NotFound);

    let change = json!({"language": "en", "model": "sample-1", "notices": {"low_balance": false}});
    let user: TelegramUser = typed(&world.bot(Method::PATCH, &format!("{USERS}/77"), Some(&change)).await);
    assert_eq!((user.language.as_str(), user.model.as_deref()), ("en", Some("sample-1")));
    assert!(!user.notices.low_balance && user.notices.key_at_cap);
    let wrong = world.bot(Method::PATCH, &format!("{USERS}/77"), Some(&json!({"language": "fr"}))).await;
    wrong.is(Code::InvalidRequest);
    assert_eq!(world.bot(Method::DELETE, &format!("{USERS}/77"), None).await.status, 204);
    world.bot(Method::GET, &format!("{USERS}/77"), None).await.is(Code::NotFound);
    world.bot(Method::GET, &format!("{USERS}/x"), None).await.is(Code::NotFound);
}

#[tokio::test]
async fn accounts_17_the_bot_pauses_every_key_and_takes_back_only_its_own_pause() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let key = world.db.key(&budi).await;
    linked(&world, &budi, 77).await;
    let press =
        async |action: &str| world.bot(Method::POST, &format!("{USERS}/77/keys/{}/{action}", key.id), None).await;
    assert_eq!(typed::<Key>(&press("pause").await).state, KeyState::Paused);
    assert_ne!(typed::<Key>(&press("resume").await).state, KeyState::Paused);
    press("pause").await;
    world.db.later(Duration::from_secs(601));
    let late = press("resume").await;
    late.is(Code::ConfirmInBrowser);
    assert_eq!(late.json()["error"]["details"]["url"], format!("{}/app/keys/{}", world.site, key.id).as_str());
    // A key of somebody else.
    let dewi = world.buyer("dewi").await;
    let theirs = world.db.key(&dewi).await;
    for action in ["pause", "resume"] {
        let reply = world.bot(Method::POST, &format!("{USERS}/77/keys/{}/{action}", theirs.id), None).await;
        reply.is(Code::NotFound);
    }
}

#[tokio::test]
async fn an_account_on_hold_can_still_be_told_so() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    linked(&world, &budi, 77).await;
    world.db.sql("UPDATE users SET state = 'frozen'").await;
    world.bot(Method::GET, &format!("{USERS}/77/balance"), None).await.is(Code::AccountOnHold);
    let user: TelegramUser = typed(&world.bot(Method::GET, &format!("{USERS}/77"), None).await);
    assert!(user.linked && !user.active);
}

#[tokio::test]
async fn the_door_opens_only_for_the_whole_token_of_the_bot() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let token = world.token(&budi, &Scope::ALL, 0).await;
    for shown in ["x", &token, &BOT[..BOT.len() - 1], &format!("{BOT}x"), &format!("{BOT} {BOT}")] {
        Reply::of(world.knock(Method::GET, "/internal/ready").bearer_auth(shown)).await.is(Code::TokenInvalid);
    }
}

#[tokio::test]
async fn one_person_has_one_counter_however_the_number_is_written() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    linked(&world, &budi, 4242).await;
    let ask = async |person: &str| world.bot(Method::GET, &format!("{USERS}/{person}"), None).await;
    assert_eq!(ask("4242").await.status, 200);
    let mut let_in = 1;
    for n in 0..150 {
        let odd = format!("{}{}4242", if n % 2 == 0 { "" } else { "%2B" }, "0".repeat(n % 15 + (n + 1) % 2));
        let reply = ask(&odd).await;
        if reply.status != 429 {
            reply.is(Code::NotFound);
            let_in += 1;
        }
    }
    assert_eq!(let_in, 120);
}

#[tokio::test]
async fn accounts_17_somebody_who_presses_connect_twice_hears_the_same_and_it_is_no_wrong_code() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let (id, code) = offer(&world, &budi).await;
    let press = async |path: &str, person: i64| {
        let body = json!({"code": code, "telegram_user_id": person, "name": "Budi", "language": "id"});
        world.bot(Method::POST, &format!("/internal/telegram/links{path}"), Some(&body)).await
    };
    let first: TelegramUser = typed(&press("", 77).await);
    for _ in 0..6 {
        assert_eq!(press("/check", 77).await.status, 200);
        assert_eq!(typed::<TelegramUser>(&press("", 77).await), first);
    }
    press("/check", 78).await.is(Code::NotFound);
    press("", 78).await.is(Code::NotFound);
    world.accounts.allow_telegram(&world.visit(&budi), id).await.unwrap();
    press("", 77).await.is(Code::NotFound);
}
