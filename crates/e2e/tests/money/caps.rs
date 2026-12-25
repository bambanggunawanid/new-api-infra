//! Caps that begin again at 00:00 in Jakarta, and changes of a key while a request runs (E10).

use std::time::Duration;

use blance_common::Ms;
use blance_e2e::{PATIENCE, Stack, Told, messages, streamed, with};
use blance_money::{Micros, Usage};
use blance_shapes::{CapPeriod, Scope};
use blance_store::ledger;
use blance_testkit::{Answer, End, Gate, TestKey, eventually, plain_client};
use serde_json::{Value, json};

use crate::{MESSAGES, RP};

/// Moves the time of the service to this moment.
async fn at(stack: &Stack, time: &str) {
    let wait = Ms::parse(time).unwrap().since(stack.now());
    assert!(wait > Duration::ZERO, "{time} is over");
    stack.advance(wait).await;
}

/// Cap, spent, held of a key now.
async fn money(stack: &Stack, key: &TestKey) -> (Micros, Micros, Micros) {
    let (row, now) = (key.row, stack.now());
    let money = stack.db.read(move |c| ledger::key_money(c, row, now)).await;
    (money.cap, money.spent, money.held)
}

/// How many mails told this customer that a key is near its cap, and how many that it has stopped there.
fn mails(stack: &Stack, key: &str) -> (usize, usize) {
    let mails = stack.outside.mail.mails_to("rina@example.com");
    let count = |subject: &str| mails.iter().filter(|mail| mail.subject() == format!("{subject}: {key}")).count();
    (count("Near its cap"), count("Stopped at its cap"))
}

#[tokio::test]
async fn e10_day_week_and_month_begin_again_at_midnight_in_jakarta_while_a_request_runs() {
    let stack = Stack::start().await;
    let rina = stack.customer_with_credit("rina", 1_000_000).await;
    // The service begins at 14:00 on Wednesday, 23 December 2026. Midnight in Jakarta is 17:00 UTC.
    let periods = [
        ("harian", CapPeriod::Day, "2026-12-23T16:59:00Z"),
        ("mingguan", CapPeriod::Week, "2026-12-27T16:59:00Z"),
        ("bulanan", CapPeriod::Month, "2026-12-31T16:59:00Z"),
    ];
    let mut keys = Vec::new();
    for (name, period, _) in periods {
        let new =
            stack.db.key_with(&rina.buyer, |key| (key.name, key.cap, key.period) = (name.into(), RP(18_000), period));
        keys.push(new.await);
    }
    let model = &stack.outside.model;
    let big = with(messages("halo"), "max_tokens", 8_000);
    for ((name, _, before), key) in periods.iter().zip(&keys) {
        at(&stack, before).await;
        let caller = stack.caller(key);
        let ask_big = async || {
            model.next(Answer::long(8_000).usage(Usage { input: 100, output: 8_000, ..Usage::default() }));
            let told = caller.ask(MESSAGES, &big).await;
            assert_eq!(told.status, 200, "{name}: {}", told.text);
            assert_eq!(stack.row(told.id()).await.sums(), ("ok", 100, 8_000, 8_100), "{name}");
        };
        ask_big().await;
        ask_big().await;
        eventually(PATIENCE, || async { mails(&stack, name) == (1, 0) }).await;

        // One runs over midnight. It belongs to the period in which it was reserved.
        let gate = Gate::new();
        model.next(Answer::text("satu").status_at(&gate));
        let late = tokio::spawn(caller.post(MESSAGES, &messages("halo")).send());
        gate.reached().await;
        // The cap is reached, and it is told once however often somebody tries.
        for _ in 0..3 {
            let told = caller.ask(MESSAGES, &big).await;
            assert_eq!(told.refusal(), (402, "api_key_spend_limit_exceeded".to_owned()), "{name}");
        }
        eventually(PATIENCE, || async { mails(&stack, name) == (1, 1) }).await;

        stack.advance(Duration::from_secs(90)).await;
        assert_eq!(money(&stack, key).await.1, RP(0), "{name}: a new period, a new cap");
        ask_big().await;
        gate.open();
        let told = Told::read(late.await.unwrap().unwrap()).await;
        assert_eq!(stack.row(told.id()).await.sums(), ("ok", 25, 1, 26), "{name}");
        assert_eq!(money(&stack, key).await.1, RP(8_100), "{name}: the late one counts for yesterday");
        ask_big().await;
        assert_eq!(caller.ask(MESSAGES, &big).await.status, 402, "{name}");
        // The same two mails for the new period, and no third one ever.
        eventually(PATIENCE, || async { mails(&stack, name) == (2, 2) }).await;
        stack.is_clean().await;
    }
    // A day later nothing more has been sent.
    stack.advance(Duration::from_secs(24 * 3_600)).await;
    for (name, ..) in periods {
        assert_eq!(mails(&stack, name), (2, 2), "{name}");
    }
    let spent = async |key| money(&stack, key).await.1;
    // Saturday, 2 January: the day is new, but the week since Monday and the month go on.
    assert_eq!([spent(&keys[0]).await, spent(&keys[1]).await, spent(&keys[2]).await], [RP(0), RP(16_200), RP(16_200)]);
    let ever = "SELECT count(*) FROM api_keys WHERE spent_ever = 32426000000";
    assert_eq!(stack.db.one::<i64>(ever).await, 3, "nothing was forgotten");
}

#[tokio::test]
async fn e10_raise_lower_and_pause_count_from_the_next_request_on_and_only_a_stop_ends_what_runs() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let key = stack.db.key_with(&rina.buyer, |key| key.cap = RP(1_000)).await;
    let (page, caller) = (format!("/app/keys/{}", key.id), stack.caller(&key));
    let mut visitor = stack.visitor();
    visitor.sign_in(&rina).await;
    let ask = async || caller.ask(MESSAGES, &messages("halo")).await;
    assert_eq!(ask().await.refusal(), (402, "api_key_spend_limit_exceeded".to_owned()));

    // Raised: the next request passes.
    visitor.get(&format!("{page}/raise")).await;
    visitor.send(&format!("{page}/raise"), &[("cap", "own"), ("own", "20000")]).await.leads_to();
    assert_eq!(ask().await.status, 200);

    // Lowered while a request runs: that one ends well, and the next one finds less than it could cost.
    let gate = Gate::new();
    let model = &stack.outside.model;
    let begin = async |gate: &Gate| {
        model.next(Answer::text("satu dua tiga empat").gate_after(4, gate));
        let answer = caller.post(MESSAGES, &streamed(messages("halo"))).send().await.unwrap();
        assert_eq!(answer.status(), 200);
        gate.reached().await;
        answer
    };
    let answer = begin(&gate).await;
    // The maker has counted the question, and the hold follows a moment later.
    let held = "SELECT max(amount) FROM holds";
    eventually(PATIENCE, || async { stack.db.one::<i64>(held).await < RP(170).get() }).await;
    visitor.get(&format!("{page}/edit")).await;
    visitor.send(&format!("{page}/edit"), &[("cap", "200")]).await.leads_to();
    assert_eq!(ask().await.status, 402, "at once");
    gate.open();
    let told = Told::read(answer).await;
    assert!(told.text.contains("message_stop"), "{}", told.text);
    let told = stack.row(told.id()).await;
    assert_eq!((told.sums(), told.absorbed), (("ok", 25, 4, 29), RP(0)));
    assert_eq!(money(&stack, &key).await, (RP(200), RP(30 + 29), RP(0)));
    visitor.get(&format!("{page}/raise")).await;
    visitor.send(&format!("{page}/raise"), &[("cap", "own"), ("own", "20000")]).await.leads_to();

    // Paused: nothing new, and what runs goes on.
    let gate = Gate::new();
    let answer = begin(&gate).await;
    visitor.get(&format!("{page}/pause")).await;
    visitor.send(&format!("{page}/pause"), &[]).await.leads_to();
    assert_eq!(ask().await.refusal(), (403, "key_paused".to_owned()));
    gate.open();
    assert!(Told::read(answer).await.text.contains("message_stop"));
    // The form on the website takes a cap below what is spent for a typing error, and says how to stop a key now.
    visitor.get(&format!("{page}/edit")).await;
    let refused = visitor.send(&format!("{page}/edit"), &[("cap", "10")]).await;
    assert!(
        refused.status == 422 && refused.words().contains("or pause the key"),
        "{} {}",
        refused.status,
        refused.words()
    );
    let resume = format!("{page}/resume");
    visitor.get(&page).await;
    visitor.send(&resume, &[]).await.leads_to();

    // Paused with a stop: what runs ends within a second or two, and only what was delivered is charged.
    let gate = Gate::new();
    let answer = begin(&gate).await;
    visitor.get(&format!("{page}/pause")).await;
    visitor.send(&format!("{page}/pause"), &[("stop", "yes")]).await.leads_to();
    let told = tokio::time::timeout(Duration::from_secs(10), Told::read(answer)).await.expect("it is stopped");
    assert!(told.text.contains("event: error") && !told.broken, "{}", told.text);
    let row = stack.row(told.id()).await;
    assert_eq!((row.state.as_str(), row.input), ("stopped", 25), "{row:?}");
    assert!(row.cost > RP(25) && row.cost < RP(60), "{row:?}");
    assert_eq!(model.last().ended_within(PATIENCE).await, End::ClientLeft, "the provider is not kept busy");
    // The account API accepts it: the key is at its cap at once, and nothing is below zero.
    visitor.get(&page).await;
    visitor.send(&resume, &[]).await.leads_to();
    let token = stack.token_that_may(&rina, vec![Scope::KeysRead, Scope::KeysWrite]).await;
    let (client, url) = (plain_client(), format!("{}/api/v1/keys/{}", stack.site, key.id));
    let now: Value = client.get(&url).bearer_auth(&token).send().await.unwrap().json().await.unwrap();
    let change = json!({"version": now["version"], "cap_idr_micro": 10_000_000});
    let answer = client.patch(&url).bearer_auth(&token).json(&change).send().await.unwrap();
    assert_eq!(answer.status(), 200, "{now} {}", answer.text().await.unwrap());
    assert_eq!(ask().await.refusal(), (402, "api_key_spend_limit_exceeded".to_owned()));
    let (cap, spent, held) = money(&stack, &key).await;
    assert!(cap == RP(10) && spent > RP(80) && held == RP(0), "{cap:?} {spent:?} {held:?}");
    stack.is_clean().await;
}
