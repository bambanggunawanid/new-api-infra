//! The chat in Telegram: a question to a model, paid by the key of the link.

use blance_shapes::{Code, Page, Receipt, StreamReceipt};
use blance_testkit::{Answer, Buyer, MockModel, TestDb};
use reqwest::Method;
use serde_json::{Value, json};

use crate::bot::linked;
use crate::world::{BOT, RP, Reply, World, typed};

async fn shop() -> (World, Buyer, MockModel) {
    let (db, maker) = (TestDb::new(), MockModel::start().await);
    let (url, secret) = (maker.url(), maker.key().to_owned());
    let provider = db
        .provider_with("maker", |new| {
            (new.base_url, new.secret, new.preset) = (url, secret, "custom".to_owned());
            new.countries = vec!["ID".to_owned()];
        })
        .await;
    db.model("m-1", provider).await;
    let world = World::on(db).await;
    let budi = world.buyer("budi").await;
    linked(&world, &budi, 77).await;
    (world, budi, maker)
}

fn question(text: &str) -> Value {
    json!({"model": "m-1", "max_tokens": 100, "stream": true, "messages": [{"role": "user", "content": text}]})
}

async fn ask(world: &World, person: &str, body: &Value) -> Reply {
    let call = world.knock(Method::POST, "/v1/messages").bearer_auth(BOT);
    Reply::of(call.header("x-blance-telegram-user", person).json(body)).await
}

#[tokio::test]
async fn e39_a_question_in_telegram_is_paid_by_the_key_of_the_link() {
    let (world, budi, maker) = shop().await;
    let other = world.db.key(&budi).await;
    let answer = ask(&world, "77", &question("halo")).await;
    assert_eq!(answer.status, 200, "{answer:?}");
    assert_eq!(answer.header("request-id"), answer.header("x-request-id"), "the number of the request, and no other");
    let receipt = answer.text.split("event: blance_receipt\ndata: ").nth(1).unwrap().lines().next().unwrap();
    let receipt: StreamReceipt = serde_json::from_str(receipt).unwrap();
    assert!(receipt.balance_idr_micro.is_some(), "a key of this kind may see the balance");
    let link = "SELECT public_id FROM api_keys WHERE kind = 'telegram'";
    let paid: String = world.db.one("SELECT k.public_id FROM requests r JOIN api_keys k ON k.id = r.key_id").await;
    assert_eq!(paid, world.db.one::<String>(link).await);
    assert_ne!(paid, other.id.to_string());
    // An answer that was cut off: the bot asks what became of it.
    let path = format!("/internal/telegram/users/77/requests/{}", receipt.request_id);
    let told: Receipt = typed(&world.bot(Method::GET, &path, None).await);
    assert_eq!(told.request.cost_idr_micro, receipt.cost_idr_micro);
    assert_eq!(maker.paid_calls(), 1);

    let list = world.knock(Method::GET, "/v1/models").bearer_auth(BOT).header("x-blance-telegram-user", "77");
    let list = Reply::of(list).await.json();
    assert_eq!((list["data"][0]["id"].as_str(), list["has_more"].as_bool()), (Some("m-1"), Some(false)), "{list}");
}

#[tokio::test]
async fn nobody_but_a_linked_person_can_ask_and_errors_are_those_of_the_model_api() {
    let (world, budi, maker) = shop().await;
    for person in ["78", "0", "x", ""] {
        let refused = ask(&world, person, &question("halo")).await;
        assert_eq!((refused.status, refused.json()["type"].as_str()), (404, Some("error")), "{person}: {refused:?}");
        assert_eq!(refused.json()["error"]["type"], "not_found_error", "{person}");
    }
    let tools = json!({"model": "m-1", "max_tokens": 9, "tools": [{"name": "a", "input_schema": {}}],
                       "messages": [{"role": "user", "content": "x"}]});
    assert_eq!(ask(&world, "77", &tools).await.status, 400);
    // The country is the one of the browser that pressed Allow.
    world.db.sql("UPDATE telegram_links SET country = 'SG'").await;
    let refused = ask(&world, "77", &question("halo")).await;
    assert_eq!(refused.status, Code::CountryNotSupported.info().http, "{refused:?}");
    world.db.sql("UPDATE telegram_links SET country = 'ID'").await;
    // The customer deletes the key on the website: the chat says what to do.
    let key = world.accounts.telegram_links(&budi.customer).await.unwrap()[0].key.unwrap();
    world.accounts.delete_key(&world.visit(&budi), key).await.unwrap();
    let refused = ask(&world, "77", &question("halo")).await;
    assert_eq!(refused.status, 404);
    assert!(refused.message().contains("connect it again"), "{refused:?}");
    assert_eq!(maker.paid_calls(), 0);
}

#[tokio::test]
async fn a_person_has_a_limit_of_their_own_and_the_cap_of_the_link_holds() {
    let (world, budi, maker) = shop().await;
    let dewi = world.buyer("dewi").await;
    linked(&world, &dewi, 88).await;
    maker.always(Answer::text("ya"));
    world.db.sql("UPDATE api_keys SET cap = 1000000 WHERE kind = 'telegram'").await;
    let refused = ask(&world, "77", &question("halo")).await;
    assert_eq!(refused.status, 402, "{refused:?}");
    for _ in 0..19 {
        assert_eq!(ask(&world, "77", &question("halo")).await.status, 402);
    }
    let full = ask(&world, "77", &question("halo")).await;
    assert_eq!((full.status, full.json()["error"]["type"].as_str()), (429, Some("rate_limit_error")), "{full:?}");
    assert_eq!(ask(&world, "88", &question("halo")).await.status, 402);
    let keys = world.bot(Method::GET, "/internal/telegram/users/77/keys", None).await;
    assert_eq!(typed::<Page<blance_shapes::Key>>(&keys).data[0].cap_idr_micro, RP(1));
    let balance = format!("SELECT balance FROM wallets WHERE user_id = {}", budi.user.0);
    assert_eq!(world.db.one::<blance_money::Micros>(balance).await, RP(1_000_000));
}
