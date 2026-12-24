//! What the service writes down about requests: one line each, numbers without names, and nothing a customer would mind
//! (80-server.md 6).

use std::collections::BTreeSet;
use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use blance_shapes::Live;
use blance_store::live::Listener;
use blance_testkit::{Answer, ApiError, Gate};
use metrics::{Counter, Gauge, Histogram, Key, KeyName, Metadata, SharedString, Unit};
use serde_json::{Value, json};

use crate::world::{PATIENCE, RP, Shop, Told, chat, message, read_until, streamed};

#[derive(Clone, Default)]
struct Page(Arc<Mutex<Vec<u8>>>);

impl Write for Page {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Page {
    /// Everything that is logged from now on, on this thread.
    fn begin(&self) -> tracing::subscriber::DefaultGuard {
        let page = self.clone();
        let log =
            tracing_subscriber::fmt().json().with_max_level(tracing::Level::TRACE).with_writer(move || page.clone());
        tracing::subscriber::set_default(log.finish())
    }

    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }

    fn requests(&self) -> Vec<Value> {
        let lines = self.text();
        let lines = lines.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
        lines.filter(|line| line["target"] == "request").map(|line| line["fields"].clone()).collect()
    }
}

// PAR-301
#[tokio::test]
async fn server_6_one_line_for_every_request_and_no_secret_in_the_log() {
    let shop = Shop::open().await;
    let page = Page::default();
    let _log = page.begin();
    let prompt = "rahasia-saya-0815";
    shop.maker.next(Answer::text("jawaban-rahasia dua tiga"));
    let good = shop.ask("/v1/messages", &streamed(message("m-1", prompt))).await;
    shop.world.row(good.id).await;
    // Everything that can go wrong, at every level of detail.
    let mut told = vec![shop.ask("/v1/messages", &message("m-1-unknown-0815", prompt)).await];
    for error in
        [ApiError::invalid("rahasia-provider"), ApiError::bad_key(), ApiError::with_owner_ids(), ApiError::internal()]
    {
        shop.maker.next(Answer::error(error));
        told.push(shop.ask("/v1/messages", &message("m-1", prompt)).await);
    }
    let foreign = shop.world.http.post(shop.world.url("/v1/messages")).bearer_auth("sk-ant-api03-foreign-key");
    foreign.json(&message("m-1", prompt)).send().await.unwrap();
    shop.world.is_clean().await;
    // The line is the last thing of a request, a moment after its answer has ended.
    blance_testkit::eventually(Duration::from_secs(5), async || page.requests().len() == 1 + told.len() + 1).await;

    let text = page.text();
    for secret in [
        prompt,
        "jawaban-rahasia",
        "m-1-unknown-0815",
        "sk-ant-api03",
        shop.key.secret.expose(),
        shop.maker.key(),
        &shop.buyer.email,
        "203.0.113.7",
    ] {
        assert!(!text.contains(secret), "{secret} is in the log: {text}");
    }
    let lines = page.requests();
    assert_eq!(lines.len(), 1 + told.len() + 1, "one for each");
    let line = &lines[0];
    assert_eq!((line["request_id"].as_str(), line["state"].as_str()), (Some(good.id.to_string().as_str()), Some("ok")));
    for (name, value) in [
        ("user", json!(shop.buyer.id.to_string())),
        ("key", json!(shop.key.id.to_string())),
        ("provider", json!("Maker One")),
        ("model", json!("m-1")),
        ("status", json!(200)),
        ("stream", json!(true)),
        ("input_tokens", json!(25)),
        ("output_tokens", json!(3)),
        ("cache_read_tokens", json!(0)),
        ("cost_micro", json!(28_000_000)),
        ("connect_us", json!(0)),
        ("bytes_out", json!(good.text.len())),
    ] {
        assert_eq!(line[name], value, "{name} in {line}");
    }
    for name in ["auth_us", "body_us", "reserve_us", "upstream_first_byte_us", "first_byte_us", "total_us"] {
        assert!(line[name].is_u64(), "{name} in {line}");
    }
    assert!(lines[1..].iter().all(|line| line["code"].is_string() && line["status"].as_u64() >= Some(400)));
}

/// Notes the names and labels of all numbers.
#[derive(Default)]
struct Names(Mutex<BTreeSet<String>>);

impl Names {
    fn note(&self, key: &Key) {
        let labels: Vec<String> = key.labels().map(|label| format!("{}={}", label.key(), label.value())).collect();
        self.0.lock().unwrap().insert(format!("{}{{{}}}", key.name(), labels.join(",")));
    }
}

impl metrics::Recorder for Names {
    fn describe_counter(&self, _: KeyName, _: Option<Unit>, _: SharedString) {}
    fn describe_gauge(&self, _: KeyName, _: Option<Unit>, _: SharedString) {}
    fn describe_histogram(&self, _: KeyName, _: Option<Unit>, _: SharedString) {}

    fn register_counter(&self, key: &Key, _: &Metadata<'_>) -> Counter {
        self.note(key);
        Counter::noop()
    }

    fn register_gauge(&self, key: &Key, _: &Metadata<'_>) -> Gauge {
        self.note(key);
        Gauge::noop()
    }

    fn register_histogram(&self, key: &Key, _: &Metadata<'_>) -> Histogram {
        self.note(key);
        Histogram::noop()
    }
}

#[tokio::test]
async fn server_6_the_numbers_have_their_names_and_name_nobody() {
    let shop = Shop::open().await;
    let names = Names::default();
    let recording = metrics::set_default_local_recorder(&names);
    let told = shop.ask("/v1/messages", &message("m-1", "halo")).await;
    shop.world.row(told.id).await;
    shop.ask("/v1/messages", &message("m-9", "halo")).await;
    shop.world.is_clean().await;
    for job in ["provider_lines", "forgotten_holds"] {
        shop.world.job(job).await.unwrap();
    }
    drop(recording);
    let names = names.0.into_inner().unwrap();
    for name in [
        "stage_seconds{stage=auth}",
        "stage_seconds{stage=body}",
        "stage_seconds{stage=reserve}",
        "stage_seconds{stage=connect}",
        "stage_seconds{stage=first_byte}",
        "stage_seconds{stage=total}",
        "overhead_seconds{}",
        "in_flight{}",
        "requests_total{provider=Maker One,model=m-1,state=ok}",
        "requests_refused_total{code=model_not_found}",
        "absorbed_total{}",
        "holds_open{}",
        "holds_oldest_seconds{}",
        "upstream_connections{provider=Maker One}",
        "upstream_dials_total{provider=Maker One}",
    ] {
        assert!(names.contains(name), "{name} is missing in {names:?}");
    }
    let all = format!("{names:?}");
    assert!(
        !all.contains(&shop.buyer.id.to_string()) && !all.contains(&shop.key.id.to_string()) && !all.contains("m-9")
    );
}

#[tokio::test]
async fn relay_5_1_an_unknown_field_passes_and_the_operators_hear_of_it_once_a_day() {
    let shop = Shop::open().await;
    // The stand-in knows only the official fields, so its refusal shows that the field arrived.
    for name in ["reasoning_hint", "another_one"] {
        let mut body = message("m-1", "halo");
        body[name] = json!({"a": 1});
        let told = shop.ask("/v1/messages", &body).await;
        assert_eq!(told.status, 400);
        assert_eq!(shop.maker.last().json()[name], json!({"a": 1}));
    }
    shop.world.told_operators("field:", 1).await;
}

/// Listens until an event of this name has come, and gives the names of all until then.
async fn hear(live: &mut Listener, last: &str, heard: &mut Vec<&'static str>) -> Arc<Live> {
    loop {
        let event = tokio::time::timeout(PATIENCE, live.next()).await.unwrap().unwrap();
        // The balance and the key have events of their own.
        if !["balance", "key_state"].contains(&event.name()) {
            heard.push(event.name());
        }
        if event.name() == last {
            return event;
        }
    }
}

#[tokio::test]
async fn server_4_a_page_that_watches_hears_of_every_step_of_a_request() {
    let claude = (Shop::open().await, "/v1/messages", message("m-1", "halo"), Some(25));
    // This format says only at the end how much input it was.
    let gpt = (Shop::openai().await, "/v1/chat/completions", chat("m-1", "halo"), None);
    for (shop, path, body, input) in [claude, gpt] {
        let (mut live, mut heard) = (shop.world.db.store.live().of(shop.buyer.user), Vec::new());
        let gate = Gate::new();
        shop.maker.next(Answer::text("satu dua tiga empat").gate_after(4, &gate));
        let mut answer = shop.post(path, &streamed(body)).send().await.unwrap();
        read_until(&mut answer, &mut String::new(), "satu").await;
        let first = hear(&mut live, "first_byte", &mut heard).await;
        let Live::FirstByte { input_tokens, held_idr_micro, .. } = &*first else { panic!("{first:?}") };
        assert!(*input_tokens == input && *held_idr_micro >= RP(100), "{first:?}");
        // How far it is, they hear once a second.
        shop.world.db.later(Duration::from_secs(2));
        gate.open();
        assert!(Told::read(answer).await.text.contains("empat"));
        let progress = hear(&mut live, "progress", &mut heard).await;
        let Live::Progress { output_tokens, cost_idr_micro, .. } = &*progress else { panic!("{progress:?}") };
        // This model may have thought for the two seconds, at 30 tokens a second.
        assert!((1..=60).contains(output_tokens) && *cost_idr_micro > RP(0), "{progress:?}");
        hear(&mut live, "settled", &mut heard).await;
        assert_eq!(heard, ["admitted", "first_byte", "progress", "settled"], "{path}");
    }
}

#[tokio::test]
async fn a_server_without_its_database_answers_in_plain_words() {
    let shop = Shop::open().await;
    shop.world.db.store.close().await.unwrap();
    let told = shop.ask("/v1/messages", &message("m-1", "halo")).await;
    assert_eq!((told.status, told.code().as_str()), (500, "internal_error"), "{}", told.text);
    assert_eq!(told.message(), blance_shapes::Code::Internal.info().says, "nothing about the reason");
}
