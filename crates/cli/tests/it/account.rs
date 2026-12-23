//! What the account says: balance, usage, requests, models.

use blance_money::Micros;
use blance_shapes::{ApiError, Code, Floor, Page, Receipt, RequestRow, RequestState};
use insta::assert_snapshot;

use crate::common::{EVIL, error, facts, json};
use crate::house::{House, Person, sample};

#[tokio::test]
async fn the_balance_into_a_pipe_is_only_numbers() {
    let house = House::new().await;
    let ran = Person::signed_in(&house).run("balance").await;
    assert_snapshot!(ran.good(), @r"
    Balance  Rp 202.268
    Free     Rp 199.388
    Held       Rp 2.880  3 running requests
    At this week’s pace it lasts to Wednesday 30 December.
    ");
}

#[tokio::test]
async fn the_balance_on_a_terminal_without_colours_has_letters_and_every_number() {
    let house = House::new().await;
    let ran = Person::signed_in(&house).at_terminal(80).plain().run("balance").await;
    assert_snapshot!(ran.good());
}

#[tokio::test]
async fn the_picture_never_replaces_the_numbers() {
    let house = House::new().await;
    for width in [24, 40, 80, 200] {
        let ran = Person::signed_in(&house).at_terminal(width).run("balance").await;
        let out = ran.good();
        assert!(out.contains('▀'), "a floor in half blocks at {width}");
        for number in ["Rp 202.268", "Rp 199.388", "Rp 2.880", "Rp 119.920", "Rp 48.900"] {
            assert!(out.contains(number), "{number} at {width}\n{out}");
        }
        assert!(!out.contains('\u{a0}'), "ordinary spaces can be searched for");
    }
    let mut dumb = Person::signed_in(&house).at_terminal(80);
    dumb.term.dumb = true;
    assert!(dumb.run("balance").await.good().starts_with("Balance  Rp 202.268"), "no picture without a cursor");
    let mut old = Person::signed_in(&house).at_terminal(80);
    old.term.signs = false;
    let out = old.run("balance").await.good();
    let floor = out.lines().nth(6).unwrap();
    assert!(floor.contains("AA") && floor.contains(".."), "{out}");
}

#[tokio::test]
async fn an_empty_account_says_where_credit_comes_from() {
    let house = House::new().await;
    house.stand.on("GET /api/v1/floor", |_| {
        let mut floor: Floor = sample("floor");
        (floor.held_idr_micro, floor.free_idr_micro, floor.running_requests) = (Micros::ZERO, Micros::ZERO, 0);
        json(200, &floor)
    });
    let ran = Person::signed_in(&house).run("balance").await;
    assert!(ran.err.contains("Add credit: http://localhost:") && ran.err.contains("/app/money"), "{ran:?}");
    assert!(ran.good().contains("Balance  Rp 0"));
}

#[tokio::test]
async fn json_is_one_object_with_whole_numbers() {
    let house = House::new().await;
    let person = Person::signed_in(&house);
    let balance = person.run("balance --json").await.json();
    assert_eq!(balance["balance_idr_micro"], 202_268_103_513_i64, "{balance}");
    assert_eq!(balance["running_requests"], 3);
    assert_eq!(person.run("--json usage --by model").await.json()["total"]["requests"], 4380);
    assert_eq!(person.run("requests --json").await.json()["data"][0]["state"], "running");
    assert_eq!(person.run("models --json").await.json()["data"][0]["id"], "claude-haiku-5-5");
    assert_eq!(person.run("whoami --json").await.json()["email"], "rina@example.com");
}

#[tokio::test]
async fn whoami_says_what_this_computer_may_do() {
    let house = House::new().await;
    let out = Person::signed_in(&house).run("whoami").await.good().replace(&house.stand.port.to_string(), "PORT");
    assert_snapshot!(out, @r"
    Rina Wijaya  rina@example.com
    Site           localhost:PORT
    This computer  rina-laptop
    It may spend   Rp 50.000 per month, Rp 49.919 left
    It may         read the account, see keys, change keys
    ");
}

#[tokio::test]
async fn usage_adds_up_by_day_model_and_key() {
    let house = House::new().await;
    let person = Person::signed_in(&house).at_terminal(100).plain();
    assert_snapshot!("usage_by_day", person.run("usage").await.good());
    assert_snapshot!("usage_by_model", person.run("usage --by model").await.good());
    let asked = house.stand.seen("GET /api/v1/usage");
    assert_eq!(asked[0].query, "from=2026-12-17&to=2026-12-24&group_by=day", "today is in, tomorrow is not");
    person.run("usage --month --by key").await.good();
    let asked = house.stand.seen("GET /api/v1/usage");
    assert_eq!(asked[2].query, "from=2026-12-01&to=2026-12-24&group_by=key");
}

#[tokio::test]
async fn requests_say_their_state_in_words() {
    let house = House::new().await;
    let person = Person::signed_in(&house).at_terminal(140).plain();
    let ran = person.run("requests").await.good();
    let lines: Vec<&str> = ran.lines().take(18).collect();
    assert_snapshot!(lines.join("\n"));
    house.stand.on("GET /api/v1/requests", |_| json(200, &Page::<RequestRow>::whole(vec![])));
    let none = person.run("requests --failed").await;
    assert_eq!((none.out.as_str(), none.err.as_str()), ("", "No request has failed.\n"));
    assert_eq!(house.stand.seen("GET /api/v1/requests")[1].query, "limit=20&failed=1");
}

#[tokio::test]
async fn a_request_shows_its_arithmetic() {
    let house = House::new().await;
    let receipts: Vec<Receipt> = sample("receipts");
    let done = receipts.iter().find(|r| r.request.state == RequestState::Ok).unwrap().request.id;
    let failed = receipts.iter().find(|r| r.request.state == RequestState::Failed).unwrap().request.id;
    let person = Person::signed_in(&house);
    let out = person.run(&format!("request {done}")).await.good();
    assert_snapshot!("a_finished_request", out.replace(&done.to_string(), "req_done"));
    let out = person.run(&format!("request {failed}")).await.good();
    assert!(out.starts_with("Not charged  Failed\nThe model did not answer in time (provider_timeout)."), "{out}");
    let missing = person.run("request req_0a1B2c3D4e5F6g7H").await;
    assert_eq!(missing.code, 1);
    let wrong = person.run("request 7").await;
    assert_eq!(wrong.code, 2, "{wrong:?}");
}

#[tokio::test]
async fn models_come_with_their_prices() {
    let house = House::new().await;
    let person = Person::signed_in(&house).at_terminal(100).plain();
    assert_snapshot!("models", person.run("models").await.good());
    assert_snapshot!("one_model", person.run("prices claude-sonnet-5-6").await.good());
    let few = person.run("models -s claude").await.good();
    assert_eq!(few.lines().filter(|line| line.contains("claude")).count(), 3, "{few}");
    let none = person.run("models --search nothing-like-it").await;
    assert_eq!((none.code, none.err.as_str()), (0, "No model fits. See them all: blance models\n"));
    let wrong = person.run("prices claude-sonet-5-6").await;
    assert_eq!(wrong.code, 1);
    assert_eq!(wrong.err, "Error: There is no model \"claude-sonet-5-6\".\nDid you mean claude-sonnet-5-6?\n");
}

#[tokio::test]
async fn failures_have_two_lines_and_a_number_for_scripts() {
    let house = House::new().await;
    let out = Person::new(&house).run("balance").await;
    assert_eq!((out.code, out.err.as_str()), (4, "Error: You are not signed in.\nRun: blance login\n"));
    let person = Person::signed_in(&house);
    house.stand.once("GET /api/v1/floor", |_| error(&ApiError::new(Code::TokenInvalid)));
    let ended = person.run("balance").await;
    assert_eq!((ended.code, ended.err.as_str()), (4, "Error: You are signed out.\nRun: blance login\n"));
    house.stand.on("GET /api/v1/floor", |_| error(&ApiError::new(Code::Busy).after(1)));
    let busy = person.run("balance --json").await;
    assert_eq!(busy.code, 5, "{busy:?}");
    let told: serde_json::Value = serde_json::from_str(&busy.err).unwrap();
    assert_eq!((told["error"]["code"].as_str(), told["error"]["exit_code"].as_u64()), (Some("busy"), Some(5)));
    assert!(busy.out.is_empty(), "nothing half on standard output");
}

#[tokio::test]
async fn a_server_that_is_away_is_code_5() {
    let house = House::new().await;
    let mut person = Person::signed_in(&house);
    let origin = house.stand.origin().to_string();
    // The port is free again when the listener is dropped.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    person.set("BLANCE_TOKEN", facts::TOKEN);
    let away = person.run(&format!("balance --base-url http://localhost:{port}")).await;
    assert_eq!(away.code, 5, "{away:?}");
    assert!(away.err.contains("cannot be reached"), "{away:?}");
    assert_eq!(person.run(&format!("balance --base-url {origin}")).await.code, 0);
}

#[tokio::test]
async fn a_token_of_the_environment_needs_no_sign_in() {
    let house = House::new().await;
    let mut person = Person::new(&house);
    person.set("BLANCE_TOKEN", "blc_pt_0123456789ABCDEFGHIJKLMNOPQRSTUV000000");
    assert_eq!(person.run("balance").await.code, 0);
    assert!(house.stand.seen("GET /api/v1/floor")[0].header("authorization").starts_with("Bearer blc_pt_"));
    let mut wrong = Person::new(&house);
    wrong.set("BLANCE_TOKEN", "sk-blc-1");
    assert_eq!(wrong.run("balance").await.code, 2);
}

#[tokio::test]
async fn nothing_from_the_server_can_steer_the_terminal() {
    let house = House::new().await;
    house.stand.on("GET /api/v1/me", |_| json(200, &facts::me(EVIL)));
    house.stand.on("GET /api/v1/keys", |_| json(200, &Page::whole(vec![facts::key(EVIL)])));
    house.stand.on("GET /api/v1/requests", |_| {
        json(200, &Page::whole(vec![facts::row(facts::REQUEST, RequestState::Failed, EVIL)]))
    });
    let person = Person::signed_in(&house).at_terminal(200).plain();
    for words in ["whoami", "keys", "requests"] {
        let out = person.run(words).await.good();
        assert!(out.contains("bad"), "{out:?}");
        for sign in ['\u{1b}', '\r', '\u{202e}', '\u{200b}', '\u{9b}', '\u{7}', '\0'] {
            assert!(!out.contains(sign), "{sign:?} in {out:?}");
        }
    }
}

#[tokio::test]
async fn a_new_version_is_told_once_a_day_and_only_to_people() {
    let house = House::new().await;
    let person = Person::signed_in(&house).at_terminal(100).plain();
    let first = person.run("whoami").await;
    assert!(first.err.contains("Version 1.2.0 is out, you have 1.0.0."), "{first:?}");
    assert!(!person.run("whoami").await.err.contains("is out"), "once a day");
    person.clock.advance(std::time::Duration::from_secs(25 * 3600));
    assert!(!person.run("whoami --json").await.err.contains("is out"), "never to a program");
    assert!(!person.run("whoami -q").await.err.contains("is out"));
    assert!(person.run("whoami").await.err.contains("is out"));
}
