//! Customers who leave, and servers that stop: the provider is not kept longer than needed, and the charge follows the
//! rule (E15).

use std::time::Duration;

use blance_store::signals;
use blance_store::switches::{self, NewSwitch, Target};
use blance_testkit::{Answer, End, Gate, eventually};
use serde_json::Value;

use crate::world::{RP, Shop, Told, chat, id_of, message, responses, streamed};

/// The provider's side is closed this quickly when nothing more is needed.
const AT_ONCE: Duration = Duration::from_secs(1);

async fn first_word(answer: &mut reqwest::Response) -> String {
    let mut text = String::new();
    while !text.contains("satu") {
        text.push_str(std::str::from_utf8(&answer.chunk().await.unwrap().unwrap()).unwrap());
    }
    text
}

#[tokio::test]
async fn e15_an_anthropic_stream_is_dropped_at_once_and_charged_by_what_arrived() {
    let shop = Shop::open().await;
    let gate = Gate::new();
    // While it writes.
    shop.maker.next(Answer::text("satu dua tiga empat lima").gate_after(5, &gate));
    let mut answer = shop.post("/v1/messages", &streamed(message("m-1", "halo"))).send().await.unwrap();
    first_word(&mut answer).await;
    let id = id_of(&answer);
    drop(answer);
    assert_eq!(shop.maker.last().ended_within(AT_ONCE).await, End::ClientLeft);
    let row = shop.world.row(id).await;
    assert_eq!((row.state.as_str(), row.input, row.estimated), ("left", 25, true), "{row:?}");
    assert!(row.output >= 1 && row.cost < RP(60), "{row:?}");

    // While it thinks: nothing readable is there yet, but thinking is billed to us.
    let gate = Gate::new();
    shop.maker.next(Answer::text("satu").think(400).gate_after(3, &gate));
    let mut answer = shop.post("/v1/messages", &streamed(message("m-1", "halo"))).send().await.unwrap();
    let id = id_of(&answer);
    gate.reached().await;
    answer.chunk().await.unwrap();
    drop(answer);
    assert_eq!(shop.maker.last().ended_within(AT_ONCE).await, End::ClientLeft);
    let row = shop.world.row(id).await;
    assert_eq!((row.state.as_str(), row.input), ("left", 25), "{row:?}");
    shop.world.is_clean().await;
}

/// How a customer asks who gets no usage at the start.
fn blind() -> Vec<(&'static str, Value)> {
    vec![
        ("/v1/messages", message("m-1", "halo")),
        ("/v1/chat/completions", chat("m-1", "halo")),
        ("/v1/chat/completions", streamed(chat("m-1", "halo"))),
        ("/v1/responses", responses("m-1", "halo")),
        ("/v1/responses", streamed(responses("m-1", "halo"))),
    ]
}

#[tokio::test]
async fn e15_where_the_numbers_come_last_they_are_waited_for() {
    for (path, body) in blind() {
        let shop = if path == "/v1/messages" { Shop::open().await } else { Shop::openai().await };
        let gate = Gate::new();
        shop.maker.next(Answer::text("satu dua tiga empat lima").status_at(&gate));
        let sent = tokio::spawn(shop.post(path, &body).send());
        gate.reached().await;
        sent.abort();
        let _ = sent.await;
        // The provider goes on writing, and is not disturbed.
        assert_eq!(shop.maker.last().end(), End::Running);
        gate.open();
        assert_eq!(shop.maker.last().ended_within(Duration::from_secs(5)).await, End::Complete, "{path}");
        let id = shop.world.db.one::<String>("SELECT public_id FROM requests").await.parse().unwrap();
        let row = shop.world.row(id).await;
        assert_eq!((row.sums(), row.estimated), (("left", 25, 5, 30), false), "{path}: {row:?}");
        shop.world.is_clean().await;
    }
}

#[tokio::test]
async fn e15_after_60_s_nobody_waits_any_longer() {
    for (path, body) in blind() {
        let shop = if path == "/v1/messages" { Shop::open().await } else { Shop::openai().await };
        let gate = Gate::new();
        shop.maker.next(Answer::text("satu dua").status_at(&gate));
        let sent = tokio::spawn(shop.post(path, &body).send());
        gate.reached().await;
        sent.abort();
        let _ = sent.await;
        // The 60 seconds begin when the request notices that nobody is there any more.
        eventually(Duration::from_secs(10), async || {
            shop.world.db.later(Duration::from_secs(5));
            shop.maker.last().end() == End::ClientLeft
        })
        .await;
        let id = shop.world.db.one::<String>("SELECT public_id FROM requests").await.parse().unwrap();
        let row = shop.world.row(id).await;
        assert_eq!((row.state.as_str(), row.estimated), ("left", true), "{path}");
        assert!(row.input >= 1 && row.cost >= RP(1), "the provider has worked on it: {row:?}");
        shop.world.is_clean().await;
    }
}

#[tokio::test]
async fn e15_a_customer_who_stops_reading_is_treated_as_gone() {
    let shop = Shop::open().await;
    let limits = blance_relay::listen::Limits { stalled: Duration::from_millis(300), ..Default::default() };
    let door = crate::world::door(&shop.world.relay, limits).await;
    shop.maker.next(Answer::long(600_000).ignoring_the_limit());
    let url = format!("http://{}/v1/messages", door.addr());
    let request = shop.world.http.post(url).header("authorization", shop.key.bearer());
    let mut answer = request.json(&streamed(message("m-1", "halo"))).send().await.unwrap();
    let id = id_of(&answer);
    answer.chunk().await.unwrap().unwrap();
    // From here on nothing is read, and the connection stays open.
    let row = shop.world.row(id).await;
    assert_eq!(row.state, "left", "{row:?}");
    assert_eq!(shop.maker.last().ended_within(AT_ONCE).await, End::ClientLeft);
    drop(answer);
}

#[tokio::test]
async fn relay_5_6_a_customer_can_stop_one_request_and_an_operator_all_of_a_model() {
    let shop = Shop::open().await;
    let begin = async || {
        let gate = Gate::new();
        shop.maker.next(Answer::text("satu dua tiga").gate_after(4, &gate));
        let mut answer = shop.post("/v1/messages", &streamed(message("m-1", "halo"))).send().await.unwrap();
        let before = first_word(&mut answer).await;
        (gate, answer, before)
    };
    // One request.
    let (_gate, answer, _) = begin().await;
    let id = id_of(&answer);
    shop.world.db.write(move |tx| signals::send(tx, &signals::Stop::Request(id))).await;
    let told = Told::read(answer).await;
    assert!(told.text.contains("This request was stopped. What had arrived until then is charged."), "{}", told.text);
    let row = shop.world.row(id).await;
    assert_eq!((row.state.as_str(), row.input), ("stopped", 25));

    // All of a key that the customer pauses "at once". The answer says why.
    let (_gate, answer, _) = begin().await;
    let (row, key) = (shop.key.row, shop.key.id);
    let pause = async |state: &'static str| {
        let sql = "UPDATE api_keys SET state = ?1 WHERE id = ?2";
        shop.world.db.write(move |tx| tx.execute(sql, (state, row)).map(|_| ()).map_err(Into::into)).await;
    };
    pause("paused").await;
    shop.world.db.write(move |tx| signals::send(tx, &signals::Stop::Key(key))).await;
    let told = Told::read(answer).await;
    assert!(told.text.contains("\"error_code\":\"key_paused\""), "{}", told.text);
    assert_eq!(shop.world.row(told.id).await.state, "stopped");
    pause("active").await;

    // Every request for a model, on a switch of the operators.
    let (_gate, answer, _) = begin().await;
    let switch = NewSwitch {
        target: Target::Model(shop.model.id),
        reason: "test".to_owned(),
        public_text: Some("m-1 is back at 15:00.".to_owned()),
        stop_running: true,
        until: None,
    };
    shop.world.db.write(move |tx| switches::set(tx, &switch, "operator:test")).await;
    let id = id_of(&answer);
    let told = Told::read(answer).await;
    assert!(told.text.contains("\"error_code\":\"model_paused\""), "{}", told.text);
    assert_eq!(shop.world.row(id).await.state, "stopped");
    let told = shop.ask("/v1/messages", &message("m-1", "halo")).await;
    assert_eq!((told.status, told.code().as_str()), (503, "model_paused"));
    assert_eq!((told.message().as_str(), told.header("x-should-retry")), ("m-1 is back at 15:00.", Some("false")));
    shop.world.is_clean().await;
}

#[tokio::test]
async fn relay_5_6_a_server_that_stops_lets_answers_end_and_settles_the_rest() {
    let shop = Shop::open().await;
    let (soon, never) = (Gate::new(), Gate::new());
    let mut answers = Vec::new();
    for gate in [&soon, &never] {
        shop.maker.next(Answer::text("satu dua tiga").gate_after(4, gate));
        let mut answer = shop.post("/v1/messages", &streamed(message("m-1", "halo"))).send().await.unwrap();
        first_word(&mut answer).await;
        answers.push(answer);
    }
    let ids: Vec<_> = answers.iter().map(id_of).collect();
    let mut answers = answers.into_iter();
    let (good, bad) = (answers.next().unwrap(), answers.next().unwrap());
    let relay = shop.world.relay.clone();
    let draining = tokio::spawn(async move { relay.drain(Duration::from_secs(200)).await });
    // The first one ends by itself while the server waits.
    soon.open();
    assert!(Told::read(good).await.text.contains("message_stop"));
    assert_eq!(shop.world.row(ids[0]).await.state, "ok");
    assert!(!draining.is_finished());
    // The second one gets its time, and then an orderly end.
    let ended = tokio::spawn(Told::read(bad));
    eventually(Duration::from_secs(10), async || {
        shop.world.db.later(Duration::from_secs(10));
        draining.is_finished()
    })
    .await;
    assert!(!draining.await.unwrap(), "not everything ended by itself");
    let told = ended.await.unwrap();
    assert!(told.text.contains("The server had to restart before this answer was complete."), "{}", told.text);
    let row = shop.world.row(ids[1]).await;
    assert_eq!((row.state.as_str(), row.input, row.error_code.as_deref()), ("stopped", 25, Some("service_paused")));
    shop.world.is_clean().await;
}

#[tokio::test]
async fn server_2_a_second_word_to_stop_shortens_the_wait() {
    let shop = Shop::open().await;
    let door = crate::world::door(&shop.world.relay, blance_relay::listen::Limits::default()).await;
    let gate = Gate::new();
    shop.maker.next(Answer::text("satu dua tiga").gate_after(4, &gate));
    let request = shop.world.http.post(format!("http://{}/v1/messages", door.addr()));
    let request = request.bearer_auth(shop.key.secret.expose()).json(&streamed(message("m-1", "halo")));
    let mut answer = request.send().await.unwrap();
    first_word(&mut answer).await;
    let relay = shop.world.relay.clone();
    let patient = tokio::spawn(async move {
        // How the server does it: the door closes while the answers end.
        tokio::join!(door.finish(Duration::from_secs(930)), relay.drain(Duration::from_secs(900)))
    });
    tokio::task::yield_now().await;
    assert!(!shop.world.relay.drain(Duration::ZERO).await);
    let told = Told::read(answer).await;
    assert!(!told.broken && told.text.contains("The server had to restart"), "{}", told.text);
    let (is_door_clean, _) = patient.await.unwrap();
    assert!(is_door_clean, "nobody was cut off: everybody has heard how it ended");
    shop.world.is_clean().await;
}
