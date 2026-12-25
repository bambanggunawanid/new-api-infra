//! Customers who leave, and servers that stop: the provider is not kept longer than needed, and the charge follows the
//! rule (E15).

use std::time::{Duration, Instant};

use blance_store::signals;
use blance_store::switches::{self, NewSwitch, Target};
use blance_testkit::{Answer, End, Gate, MockModel, eventually};
use rusqlite::OptionalExtension as _;
use serde_json::Value;
use tokio::io::AsyncWriteExt as _;
use tokio::net::{TcpListener, TcpSocket};

use crate::world::{PATIENCE, RP, Shop, Told, chat, id_of, message, read_until, responses, shop_for, streamed};

/// The provider's side is closed half a second after the customer has gone when nothing more is needed. A busy machine may
/// take a little longer.
const SOON: Duration = Duration::from_secs(3);

async fn first_word(answer: &mut reqwest::Response) {
    read_until(answer, &mut String::new(), "satu").await;
}

// PAR-275
#[tokio::test]
async fn e15_an_anthropic_stream_is_dropped_soon_and_charged_by_what_arrived() {
    let shop = Shop::open().await;
    let gate = Gate::new();
    // While it writes.
    shop.maker.next(Answer::text("satu dua tiga empat lima").gate_after(5, &gate));
    let mut answer = shop.post("/v1/messages", &streamed(message("m-1", "halo"))).send().await.unwrap();
    first_word(&mut answer).await;
    let id = id_of(&answer);
    drop(answer);
    assert_eq!(shop.maker.last().ended_within(SOON).await, End::ClientLeft);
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
    assert_eq!(shop.maker.last().ended_within(SOON).await, End::ClientLeft);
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
        let shop = shop_for(path).await;
        let gate = Gate::new();
        shop.maker.next(Answer::text("satu dua tiga empat lima").status_at(&gate));
        let sent = tokio::spawn(shop.post(path, &body).send());
        gate.reached().await;
        sent.abort();
        let _ = sent.await;
        // The provider goes on writing, and is not disturbed.
        assert_eq!(shop.maker.last().end(), End::Running);
        gate.open();
        assert_eq!(shop.maker.last().ended_within(PATIENCE).await, End::Complete, "{path}");
        let id = shop.world.db.one::<String>("SELECT public_id FROM requests").await.parse().unwrap();
        let row = shop.world.row(id).await;
        assert_eq!((row.sums(), row.estimated), (("left", 25, 5, 30), false), "{path}: {row:?}");
        shop.world.is_clean().await;
    }
}

#[tokio::test]
async fn e15_after_60_s_nobody_waits_any_longer() {
    for (path, body) in blind() {
        let shop = shop_for(path).await;
        let gate = Gate::new();
        shop.maker.next(Answer::text("satu dua").status_at(&gate));
        let sent = tokio::spawn(shop.post(path, &body).send());
        gate.reached().await;
        sent.abort();
        let _ = sent.await;
        // The 60 seconds begin when the request notices that nobody is there any more.
        eventually(PATIENCE, async || {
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
async fn money_3_3_whoever_leaves_before_anything_was_sent_pays_nothing() {
    let shop = Shop::with(MockModel::builder().tls().start().await, "anthropic", "custom").await;
    // Somebody takes the connection there and never says a word, so the request cannot leave.
    let silent = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    shop.provider_moves_to(format!("https://{}", silent.local_addr().unwrap())).await;
    let sent = tokio::spawn(shop.post("/v1/messages", &message("m-1", "halo")).send());
    let running = "SELECT count(*) FROM requests WHERE state = 'running'";
    eventually(PATIENCE, async || shop.world.db.one::<i64>(running).await == 1).await;
    sent.abort();
    let _ = sent.await;
    let id = shop.world.db.one::<String>("SELECT public_id FROM requests").await.parse().unwrap();
    let row = shop.world.row(id).await;
    assert_eq!((row.sums(), row.estimated), (("left", 0, 0, 0), false), "{row:?}");
    shop.world.is_clean().await;
}

/// Requests whose provider says the numbers last, and one that hears them at the start.
fn every_way_to_ask() -> Vec<(&'static str, Value)> {
    let mut all = blind();
    all.push(("/v1/messages", streamed(message("m-1", "halo"))));
    for (_, body) in &mut all {
        for name in ["max_completion_tokens", "max_output_tokens", "max_tokens"] {
            if body.get(name).is_some() {
                body[name] = 20_000.into();
            }
        }
    }
    all
}

#[tokio::test]
async fn money_3_3_whoever_leaves_or_stops_at_the_last_word_pays_what_the_answer_has_cost() {
    for (path, body) in every_way_to_ask() {
        let shop = shop_for(path).await;
        // Much thinking that nobody sees, and short words: our own count would be far too low.
        let answer = || Answer::text(&"7 ".repeat(200)).think(6_000);
        shop.maker.next(answer());
        let told = shop.ask(path, &body).await;
        let wanted = shop.world.row(told.id).await;
        assert!(wanted.cost > RP(6_000) && wanted.state == "ok", "{path}: {wanted:?}");
        let is_stream = body["stream"] == true;
        for (way, state) in [("leave", "left"), ("stop", "stopped")] {
            // The numbers are waited for half a second. A round in which this machine needed longer says nothing.
            for round in 1.. {
                let gate = Gate::new();
                // Every word is there. Only the numbers are still on their way.
                shop.maker.next(if is_stream {
                    let last =
                        told.events().iter().rposition(|(_, event)| event.to_string().contains("\"7 \"")).unwrap();
                    answer().gate_after(last + 1, &gate)
                } else {
                    answer().status_at(&gate)
                });
                let sent = tokio::spawn(shop.post(path, &body).send());
                gate.reached().await;
                let id = "SELECT public_id FROM requests ORDER BY id DESC LIMIT 1";
                let id = shop.world.db.one::<String>(id).await.parse().unwrap();
                let begun = Instant::now();
                match way {
                    "leave" if is_stream => drop(sent.await.unwrap().unwrap()),
                    "leave" => sent.abort(),
                    _ => {
                        shop.world.db.write(move |tx| signals::send(tx, &signals::Stop::Request(id))).await;
                        // The customer does not wait for the numbers.
                        let told = Told::read(sent.await.unwrap().unwrap()).await;
                        assert!(told.text.contains("This request was stopped."), "{path}: {}", told.text);
                        assert_eq!(told.status == 200, is_stream);
                    }
                }
                // The numbers come a moment after the last word, as they always do.
                tokio::time::sleep(Duration::from_millis(20)).await;
                gate.open();
                let row = shop.world.row(id).await;
                if (row.state.as_str(), row.estimated, row.cost) == (state, false, wanted.cost) {
                    break;
                }
                let was_slow = begun.elapsed() >= Duration::from_millis(500);
                assert!(was_slow && round < 20, "{path} {way}: {row:?}, wanted {:?}", wanted.cost);
            }
        }
        shop.world.is_clean().await;
    }
}

#[tokio::test]
async fn relay_5_6_a_server_that_ends_does_not_wait_a_minute_for_the_numbers() {
    let shop = Shop::open().await;
    let gate = Gate::new();
    shop.maker.next(Answer::text("satu dua").status_at(&gate));
    let sent = tokio::spawn(shop.post("/v1/messages", &message("m-1", "halo")).send());
    gate.reached().await;
    sent.abort();
    let _ = sent.await;
    // The customer is gone and his request is read on. The server has 30 seconds until it is killed, and no hold may be
    // open then.
    let relay = shop.world.relay.clone();
    let draining = tokio::spawn(async move { relay.drain(Duration::ZERO).await });
    let mut seconds = 0;
    eventually(PATIENCE, || {
        shop.world.db.later(Duration::from_secs(1));
        seconds += 1;
        std::future::ready(draining.is_finished())
    })
    .await;
    assert!(seconds <= 25, "{seconds} s");
    let row = shop.world.db.one::<String>("SELECT state || '|' || estimated FROM requests").await;
    assert_eq!(row, "left|1", "nobody could wait any longer, so our own count was charged");
    shop.world.is_clean().await;
}

#[tokio::test]
async fn e15_a_customer_who_stops_reading_is_treated_as_gone() {
    let shop = Shop::open().await;
    let limits = blance_relay::listen::Limits { stalled: Duration::from_millis(300), ..Default::default() };
    let door = crate::world::door(&shop.world.relay, limits).await;
    shop.maker.next(Answer::long(100_000).ignoring_the_limit());
    // Room for a few events only. By itself the system would take megabytes for somebody who does not read.
    let socket = TcpSocket::new_v4().unwrap();
    socket.set_recv_buffer_size(4 << 10).unwrap();
    let mut line = socket.connect(door.addr()).await.unwrap();
    let (key, body) = (shop.key.bearer(), streamed(message("m-1", "halo")).to_string());
    let head = "POST /v1/messages HTTP/1.1\r\nhost: x";
    let request = format!("{head}\r\nauthorization: {key}\r\ncontent-length: {}\r\n\r\n{body}", body.len());
    line.write_all(request.as_bytes()).await.unwrap();
    // From here on nothing is read, and the connection stays open.
    let state = "SELECT state FROM requests WHERE state <> 'running'";
    let ended = async || shop.world.db.read(move |c| Ok(c.query_row(state, (), |r| r.get(0)).optional()?)).await;
    let state: String = eventually(PATIENCE, ended).await;
    assert_eq!(state, "left");
    assert_eq!(shop.maker.last().ended_within(SOON).await, End::ClientLeft);
    drop(line);
}

#[tokio::test]
async fn relay_5_6_a_customer_can_stop_one_request_and_an_operator_all_of_a_model() {
    let shop = Shop::open().await;
    let begin = async || {
        let gate = Gate::new();
        shop.maker.next(Answer::text("satu dua tiga").gate_after(4, &gate));
        let mut answer = shop.post("/v1/messages", &streamed(message("m-1", "halo"))).send().await.unwrap();
        first_word(&mut answer).await;
        (gate, answer)
    };
    // One request.
    let (_gate, answer) = begin().await;
    let id = id_of(&answer);
    shop.world.db.write(move |tx| signals::send(tx, &signals::Stop::Request(id))).await;
    let told = Told::read(answer).await;
    assert!(told.text.contains("This request was stopped. What had arrived until then is charged."), "{}", told.text);
    let row = shop.world.row(id).await;
    assert_eq!((row.state.as_str(), row.input), ("stopped", 25));

    // All of a key that the customer pauses "at once". The answer says why.
    let (_gate, answer) = begin().await;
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
    let (_gate, answer) = begin().await;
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

// PAR-306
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
    eventually(PATIENCE, async || {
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

/// A full disk, for example: every answer has ended, and only the ledger cannot write.
#[tokio::test]
async fn server_2_a_settlement_that_cannot_be_stored_is_no_running_answer() {
    let shop = Shop::open().await;
    let db = &shop.world.db;
    let run = async |sql: &'static str| {
        let ran = db.store.write(move |tx| Ok::<_, blance_store::StoreError>(tx.execute_batch(sql)?));
        ran.await.unwrap();
    };
    run("CREATE TRIGGER broken BEFORE DELETE ON holds BEGIN SELECT RAISE(ABORT, 'the disk is full'); END").await;
    // Somebody who waits for a receipt gets the answer without it.
    let ask = shop.post("/v1/messages", &streamed(message("m-1", "halo"))).header("x-blance-receipt", "1");
    let asked = tokio::spawn(async move { Told::read(ask.send().await.unwrap()).await });
    eventually(Duration::from_secs(20), async || {
        if db.store.unsettled() == 1 {
            db.later(Duration::from_secs(5));
        }
        asked.is_finished()
    })
    .await;
    let told = asked.await.unwrap();
    assert!(told.text.contains("message_stop") && !told.text.contains("blance_receipt"), "{}", told.text);

    let draining = shop.world.relay.drain(Duration::from_secs(900));
    let is_clean = tokio::time::timeout(Duration::from_secs(20), draining).await.expect("it waits for the ledger");
    assert!(is_clean && db.store.unsettled() == 1);
    run("DROP TRIGGER broken").await;
    eventually(Duration::from_secs(20), async || db.store.unsettled() == 0).await;
    assert_eq!(shop.world.row(told.id).await.state, "ok");
    shop.world.is_clean().await;
}
