//! The server program itself: starting, stopping, two of them at once, and what the host tool asks it (80-server.md).

#![allow(clippy::unwrap_used, clippy::expect_used, reason = "a test ends with the reason")]

use std::time::Duration;

use blance_e2e::{Plan, Slot, Stack};
use blance_money::Micros;
use blance_testkit::{Answer, Gate, eventually};
use serde_json::{Value, json};

const SOON: Duration = Duration::from_secs(20);

fn client() -> reqwest::Client {
    reqwest::Client::builder().tls_certs_only([]).no_proxy().build().unwrap()
}

fn ask(stream: bool) -> Value {
    json!({"model": "small-1", "max_tokens": 200, "stream": stream, "messages": [{"role": "user", "content": "Halo"}]})
}

#[tokio::test]
async fn rule_80_7_everything_that_the_host_tool_asks_is_answered_in_its_words() {
    let stack = Stack::start().await;
    let said = async |args: &'static [&'static str]| stack.command(Slot::Blue, args).await;
    said(&["health"]).await.good();
    let ready = said(&["probe", "get", "ops", "/readyz"]).await.json();
    assert_eq!(ready["status"], 200, "{ready}");
    let page = said(&["probe", "get", "web", "/login"]).await.json();
    assert_eq!(page["status"], 200);
    assert!(page["body"].as_str().unwrap().contains("<form"));
    assert!(page["headers"]["content-security-policy"].as_str().unwrap().contains("default-src 'none'"));
    assert_eq!(said(&["probe", "get", "api", "/v1/models"]).await.json()["status"], 401);
    let facts = said(&["probe", "facts"]).await.json();
    let same = |name: &str, value: Value| assert_eq!(facts[name], value, "{name} in {facts}");
    same("active_slot", json!("blue"));
    same("live_servers", json!(1));
    same("pending_migrations", json!(0));
    same("mail", json!("ok"));
    same("cap_required", json!(true));
    same("ledger_problems", json!(0));
    same("master_key_confirmed", json!(false));
    same("unapproved_providers", json!([]));
    same("approved_providers", json!(1));
    assert_eq!((&facts["payments"]["provider"], &facts["payments"]["ok"]), (&json!("tripay"), &json!(true)));
    said(&["take-active"]).await.good();
    said(&["selftest"]).await.good();
    said(&["check-config"]).await.good();
    assert_eq!(said(&["migrate", "--dry-run"]).await.good(), "");
    said(&["record", "disk", "--data", r#"{"total":100,"free":10}"#]).await.good();
    assert_ne!(said(&["record", "disk", "--data", "[]"]).await.code, 0);

    let shown = said(&["show-config"]).await.good();
    assert!(shown.contains("CORE_MASTER_KEYS=(set)") && shown.contains("PAY_PROVIDER=tripay"));
    assert!(!shown.contains(stack.outside.tripay.private_key()));
}

#[tokio::test]
async fn rule_80_7_the_streamed_test_answer_of_a_deploy_goes_through_the_real_door() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let key = stack.db.key(&rina.buyer).await;
    // The command reads the key from its environment, so that it never stands in the list of processes.
    let given = [("VERIFY_API_KEY", key.secret.expose().as_str()), ("VERIFY_MODEL", "small-1")];
    let seen = stack.command_with(Slot::Blue, &["probe", "stream"], &given, "").await.json();
    assert_eq!((&seen["status"], &seen["ended"]), (&json!(200), &json!(true)), "{seen}");
    assert!(seen["events"].as_u64().unwrap() > 2, "{seen}");
}

/// The runbook puts a key of the owner's own account into the settings, and most makers have a list of countries. The question
/// comes from inside the container, where no edge names a country.
#[tokio::test]
async fn rule_80_7_the_test_answer_of_a_deploy_comes_from_a_maker_with_a_list_of_countries_too() {
    let stack = Stack::start().await;
    stack.db.sql(r#"UPDATE providers SET countries = '["ID","SG"]'"#).await;
    let asked_by = async |name: &str, is_internal: bool| {
        let new =
            stack.db.customer_with(name, |new| (new.credit, new.internal) = (Micros::rupiah(20_000), is_internal));
        let key = stack.db.key(&new.await).await;
        let given = [("VERIFY_API_KEY", key.secret.expose().as_str()), ("VERIFY_MODEL", "small-1")];
        stack.command_with(Slot::Blue, &["probe", "stream"], &given, "").await.json()
    };
    // Nobody else gets anything for a country that is not known. The server reads the list anew within a second.
    let count = std::cell::Cell::new(0);
    eventually(SOON, || async {
        count.set(count.get() + 1);
        asked_by(&format!("rina{}", count.get()), false).await["status"] == 403
    })
    .await;
    let seen = asked_by("house", true).await;
    assert_eq!((&seen["status"], &seen["ended"]), (&json!(200), &json!(true)), "{seen}");
}

#[tokio::test]
async fn the_image_starts_from_an_empty_folder_and_says_what_is_missing() {
    let plan = Plan { bank: "none", crypto: false, mail: false, is_ready_for_customers: false, ..Plan::default() };
    let stack = plan.start().await;
    let remarks: Vec<String> =
        stack.logs().iter().filter_map(|line| line["remark"].as_str().map(str::to_owned)).collect();
    assert!(remarks.iter().any(|remark| remark.contains("MAIL_MODE")), "{remarks:?}");
    assert!(remarks.iter().any(|remark| remark.contains("PAY_PROVIDER")), "{remarks:?}");
    let mut visitor = stack.visitor();
    for path in ["/", "/login", "/signup", "/docs/", "/apps", "/robots.txt", "/llms.txt"] {
        assert_eq!(visitor.get(path).await.status, 200, "{path}");
    }
    let link = stack.command(Slot::Blue, &["operator", "invite", "dian"]).await.good();
    assert!(link.contains(&format!("{}/invite?t=", stack.ops)), "{link}");
    assert_eq!(stack.stop(Slot::Blue).await.code(), Some(0));
}

#[tokio::test]
async fn an_empty_server_tells_its_first_owner_on_today_what_is_missing() {
    let plan = Plan { bank: "none", crypto: false, mail: false, is_ready_for_customers: false, ..Plan::default() };
    let stack = plan.start().await;
    let mut dian = stack.owner("dian").await;
    let today = dian.get("/").await;
    assert_eq!(today.status, 200, "{}", today.words());
    let words = today.words();
    for part in [
        "No provider is there",
        "There was never a backup",
        "Mail is switched off",
        "The paper copy of the master key was never compared",
        "Nobody can sign up yet",
        "Set PAY_PROVIDER",
    ] {
        assert!(words.contains(part), "{part} in {words}");
    }
}

#[tokio::test]
async fn rule_80_1_wrong_settings_are_named_all_at_once_and_nothing_is_made() {
    let settings = vec![("SITE_URL", "example".to_owned()), ("MAIL_MODE", "pigeon".to_owned())];
    let stack = Plan { settings, ..Plan::default() }.prepare().await;
    let empty = stack.folder().join("empty");
    let output = stack.command_aside(&empty, &["serve"]).await;
    assert_eq!(output.code, 1);
    for name in ["SITE_URL", "MAIL_MODE", "BLANCE_SLOT", "BLANCE_PUBLIC_BIND"] {
        assert!(output.err.contains(name), "{name} in {}", output.err);
    }
    assert!(!empty.exists());
}

/// As on a full disk: the answer has gone out, and what it used cannot be stored. Docker would end the process after 930
/// seconds, so it has to end before that and write the numbers down.
#[tokio::test]
async fn money_3_3_a_server_that_cannot_store_a_settlement_stops_soon_and_writes_its_numbers_down() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let key = stack.db.key(&rina.buyer).await;
    let broken = "CREATE TRIGGER broken BEFORE DELETE ON holds BEGIN SELECT RAISE(ABORT, 'full'); END";
    stack.db.sql(broken).await;
    let request = client().post(format!("{}/v1/messages", stack.api)).bearer_auth(key.secret.expose()).json(&ask(true));
    let answer = request.send().await.unwrap().text().await.unwrap();
    assert!(answer.contains("message_stop"), "{answer}");
    let begin = std::time::Instant::now();
    assert_eq!(stack.stop(Slot::Blue).await.code(), Some(1));
    assert!(begin.elapsed() < Duration::from_secs(45), "{:?}", begin.elapsed());
    let log = stack.log_text();
    assert!(
        log.contains("settlement of request row 1, Ok") && log.contains("1 settlements could not be stored"),
        "{log}"
    );
}

#[tokio::test]
async fn money_3_3_a_server_that_is_asked_to_stop_finishes_its_answers_and_leaves_no_hold() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let key = stack.db.key(&rina.buyer).await;
    let gate = Gate::new();
    stack.outside.model.next(Answer::text("Halo dunia, apa kabar").gate_after(3, &gate));
    let request = client().post(format!("{}/v1/messages", stack.api)).bearer_auth(key.secret.expose()).json(&ask(true));
    let answer = request.send().await.unwrap();
    assert_eq!(answer.status(), 200);
    gate.reached().await;
    stack.ask_to_stop(Slot::Blue);
    // It takes no new customers and says so inside.
    let refused =
        || async { client().get(format!("{}/healthz", stack.listeners(Slot::Blue)[0])).send().await.is_err() };
    eventually(SOON, refused).await;
    let ready = stack.command(Slot::Blue, &["probe", "get", "ops", "/readyz"]).await.json();
    assert_eq!(ready["status"], 503, "{ready}");
    gate.open();
    let text = answer.text().await.unwrap();
    assert!(text.contains("message_stop"), "{text}");
    assert_eq!(stack.wait_for_the_end(Slot::Blue).await.code(), Some(0));
    assert_eq!(stack.db.one::<i64>("SELECT count(*) FROM holds").await, 0);
    assert_eq!(stack.db.one::<String>("SELECT state FROM requests").await, "ok");
    assert_eq!(stack.db.one::<i64>("SELECT count(*) FROM leases").await, 0, "nobody has to wait for this server");
    stack.db.is_sound().await;
}

#[tokio::test]
async fn money_3_3_whoever_asks_twice_does_not_wait_for_long_answers_and_what_came_is_charged() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let key = stack.db.key(&rina.buyer).await;
    let gate = Gate::new();
    stack.outside.model.next(Answer::text("Halo dunia, apa kabar").gate_after(4, &gate));
    let request = client().post(format!("{}/v1/messages", stack.api)).bearer_auth(key.secret.expose()).json(&ask(true));
    let answer = request.send().await.unwrap();
    gate.reached().await;
    stack.ask_to_stop(Slot::Blue);
    // The machine merges two signals into one when the first was not taken yet.
    let has_heard = || async { stack.log_text().contains("stopping") };
    eventually(SOON, has_heard).await;
    stack.ask_to_stop(Slot::Blue);
    let text = tokio::spawn(async move { answer.text().await.unwrap() });
    // The ten seconds are measured with the clock of the service.
    let begin = std::time::Instant::now();
    assert_eq!(stack.wait_for_the_end(Slot::Blue).await.code(), Some(0));
    assert!(begin.elapsed() < Duration::from_secs(25), "{:?}", begin.elapsed());
    let text = text.await.unwrap();
    assert!(text.contains("event: error"), "the customer is told: {text}");
    assert_eq!(stack.db.one::<String>("SELECT state FROM requests").await, "stopped");
    assert_eq!(stack.db.one::<i64>("SELECT count(*) FROM holds").await, 0);
    stack.db.is_sound().await;
}

#[tokio::test]
async fn rule_80_4_the_jobs_move_to_the_second_server_and_no_request_fails() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let key = stack.db.key(&rina.buyer).await;
    stack.outside.model.always(Answer::text("ya"));
    let (api, secret) = (stack.api.clone(), key.secret.expose().clone());
    let load = tokio::spawn(async move {
        let client = client();
        let mut failed = Vec::new();
        for _ in 0..40 {
            let request = client.post(format!("{api}/v1/messages")).bearer_auth(&secret).json(&ask(false));
            let answer = request.send().await.unwrap();
            if answer.status() != 200 {
                failed.push(format!("{} {}", answer.status(), answer.text().await.unwrap()));
            }
        }
        failed
    });
    let green = stack.second_instance().await;
    assert_eq!(stack.command(green, &["probe", "facts"]).await.json()["active_slot"], "blue");
    stack.switch_to(green).await;
    assert_eq!(stack.command(green, &["probe", "facts"]).await.json()["active_slot"], "green");
    assert_eq!(stack.stop(Slot::Blue).await.code(), Some(0));
    assert_eq!(load.await.unwrap(), Vec::<String>::new());
    assert_eq!(stack.db.one::<i64>("SELECT count(*) FROM requests WHERE state = 'ok'").await, 40);
    stack.db.is_sound().await;
}

#[tokio::test]
async fn security_10_a_key_that_was_deleted_stays_deleted_after_an_older_copy_came_back() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let (key, other) = (stack.db.key(&rina.buyer).await, stack.db.key(&rina.buyer).await);
    let mut visitor = stack.visitor();
    visitor.sign_in(&rina).await;
    assert_eq!(visitor.get("/device").await.status, 200);
    stack.db.operator("dian", blance_store::names::Role::Owner).await;
    let folder = stack.folder().join("copy");
    let copy = folder.join("blance.db");
    stack.command(Slot::Blue, &["backup-into", copy.to_str().unwrap()]).await.good();
    let doctor = stack.command_aside(&folder, &["doctor", "--json"]).await;
    assert_eq!((doctor.code, &doctor.json()["ok"]), (0, &json!(true)), "{doctor:?}");

    stack.advance(Duration::from_secs(3600)).await;
    let id = key.id;
    let delete = move |tx: &blance_store::Tx| {
        tx.execute(
            "UPDATE api_keys SET state = 'deleted', lookup_hash = NULL, secret_enc = NULL WHERE public_id = ?1",
            [id],
        )?;
        tx.closed(blance_store::journal::ClosedKind::KeyDeleted, id.to_string());
        Ok(())
    };
    stack.db.write(delete).await;
    let journal = stack.folder().join("journal/closed.jsonl");
    eventually(SOON, || {
        let written = std::fs::read_to_string(&journal).is_ok_and(|text| text.contains(&id.to_string()));
        async move { written }
    })
    .await;
    stack.stop(Slot::Blue).await;

    let said = stack.command_aside(&folder, &["after-restore", "dian"]).await.good();
    assert!(said.contains("Closed again from the journal: 1."), "{said}");
    assert!(said.contains("until an owner lifts"), "{said}");
    let nobody = stack.command_aside(&folder, &["after-restore", "nobody"]).await;
    assert_ne!(nobody.code, 0);

    // The server on the old copy: the key is unknown, nobody is signed in, and nothing is sold until an owner says so.
    stack.start_on(Slot::Green, &folder).await;
    let status = async |key: &blance_testkit::TestKey| {
        let request = client().post(format!("{}/v1/messages", stack.api)).bearer_auth(key.secret.expose());
        request.json(&ask(false)).send().await.unwrap().status().as_u16()
    };
    assert_eq!((status(&key).await, status(&other).await), (401, 503));
    assert_eq!(visitor.get("/device").await.status, 303);
    stack
        .command_with(
            Slot::Green,
            &["switch", "lift", "all", "--reason", "all is compared"],
            &[("BLANCE_DATA", folder.to_str().unwrap())],
            "",
        )
        .await
        .good();
    eventually(SOON, || async { status(&other).await == 200 }).await;
}

#[tokio::test]
async fn rule_80_6_the_numbers_are_there_for_this_machine_and_the_log_names_nobody() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let key = stack.db.key(&rina.buyer).await;
    stack.outside.model.next(Answer::text("the secret answer"));
    let body = json!({"model": "small-1", "max_tokens": 100, "messages": [{"role": "user", "content": "the secret question"}]});
    let answer = client().post(format!("{}/v1/messages", stack.api)).bearer_auth(key.secret.expose()).json(&body);
    assert_eq!(answer.send().await.unwrap().status(), 200);
    let line = eventually(SOON, || {
        let line = stack.logs().into_iter().find(|line| line["request_id"].is_string());
        async move { line }
    })
    .await;
    assert_eq!(
        (&line["state"], &line["status"], &line["model"]),
        (&json!("ok"), &json!(200), &json!("small-1")),
        "{line}"
    );
    let log = stack.log_text();
    for word in ["secret question", "secret answer", key.secret.expose(), "rina", "203.0.113.7"] {
        assert!(!log.contains(word), "the log holds {word}");
    }
    let numbers =
        client().get(format!("{}/metrics", stack.listeners(Slot::Blue)[1])).send().await.unwrap().text().await.unwrap();
    for name in [
        "stage_seconds",
        "requests_total",
        "db_commit_seconds",
        "heap_live_bytes",
        "process_resident_bytes",
        "tokio_alive_tasks",
        "in_flight",
    ] {
        assert!(numbers.contains(name), "{name} is missing");
    }
    assert!(!numbers.contains("rina") && !numbers.contains("key_"));
    let through_the_proxy = client().get(format!("{}/metrics", stack.site)).send().await.unwrap();
    assert_eq!(through_the_proxy.status(), 404);
}

#[tokio::test]
async fn rule_80_4_a_page_of_the_other_release_keeps_its_styles_and_only_files_travel_compressed() {
    let stack = Stack::start().await;
    let mut visitor = stack.visitor();
    let page = visitor.get("/login").await;
    let style = page.attr("link[rel=stylesheet]", "href").unwrap();
    let zipped = [("accept-encoding", "gzip".to_owned())];
    let own = visitor.ask(http::Method::GET, &style, &zipped, None).await;
    assert_eq!((own.status, own.header("cache-control")), (200, "public, max-age=31536000, immutable"));
    assert_eq!(own.header("content-encoding"), "gzip");
    // The hash of another release: today's file of that name, which nobody may keep.
    let name = style.rsplit('/').next().unwrap().split('.').next().unwrap();
    let other = visitor.get(&format!("/assets/{name}.0123456789.css")).await;
    assert_eq!((other.status, other.header("cache-control")), (200, "no-store"));
    assert_eq!(visitor.get("/assets/nothing.0123456789.css").await.status, 404);
    // A page holds a secret token beside what somebody typed: its length must tell nothing.
    let page = visitor.ask(http::Method::GET, "/login", &zipped, None).await;
    assert_eq!(page.header("content-encoding"), "");
}

/// Opens the live stream of a customer and returns it with what has come so far.
async fn live(stack: &Stack, token: &str) -> reqwest::Response {
    let request = client().get(format!("{}/api/v1/live", stack.site)).bearer_auth(token);
    let answer = request.header("accept", "text/event-stream").send().await.unwrap();
    assert_eq!(answer.status(), 200);
    answer
}

#[tokio::test]
async fn rule_80_4_live_streams_go_where_the_jobs_are() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let token = stack.personal_token(&rina).await;
    // The jobs move: the streams of the old server end with the word that tells programs to connect again.
    let stream = live(&stack, &token).await;
    let green = stack.second_instance().await;
    let begin = std::time::Instant::now();
    stack.switch_to(green).await;
    let text = tokio::time::timeout(SOON, stream.text()).await.expect("the stream ends").unwrap();
    assert!(begin.elapsed() < Duration::from_secs(4), "{:?}", begin.elapsed());
    assert!(text.contains("resync"), "{text}");
    // They find the new server, and there they end only when it stops.
    let stream = live(&stack, &token).await;
    assert_eq!(stack.stop(Slot::Blue).await.code(), Some(0));
    stack.ask_to_stop(green);
    let text = tokio::time::timeout(Duration::from_secs(3), stream.text()).await.expect("it ends at once").unwrap();
    assert!(text.contains("resync"), "{text}");
    assert_eq!(stack.wait_for_the_end(green).await.code(), Some(0));
}
