//! E36: money, questions, keys and receipts with the finished command line, behind pipes and in a terminal.

use blance_e2e::Stack;
use blance_money::Micros;
use blance_testkit::{Answer, ApiError, Gate};
use http::Method;

use crate::computer::Computer;
use crate::signing_in::browser;

/// What the model was asked last, as text.
fn last_question(stack: &Stack) -> String {
    let seen = stack.outside.model.seen();
    let call = seen.iter().rfind(|call| call.path.ends_with("/messages")).expect("a question");
    String::from_utf8_lossy(&call.body).into_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn e36_questions_go_through_pipes_and_every_end_has_its_number() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let computer = Computer::new(&stack);
    assert_eq!(computer.blance(&["ask", "hi"]).await.code, 4, "nobody is signed in");
    let browser = browser().await;
    let page = computer.sign_in(&stack, &browser, &rina, 60_000).await;

    // The balance: numbers for programs, words for people.
    let balance = computer.blance(&["balance", "--json"]).await.json();
    assert_eq!(balance["balance_idr_micro"], Micros::rupiah(100_000).get(), "{balance}");
    assert!(computer.blance(&["balance"]).await.good().contains("100.000"));

    // A question with a file on standard input. The answer alone goes to standard output, the cost beside it.
    stack.outside.model.next(Answer::text("Baris 3 salah."));
    let said = computer.blance_with(&["ask", "What is wrong here?", "-m", "small-1"], "line one\nline two\n").await;
    assert_eq!((said.code, said.out.as_str()), (0, "Baris 3 salah.\n"), "{}", said.err);
    let asked = last_question(&stack);
    assert!(asked.contains("What is wrong here?") && asked.contains("line two"), "{asked}");
    stack.at_rest().await;
    let (id, cost): (String, Micros) = stack
        .db
        .read(|c| {
            Ok(c.query_row("SELECT public_id, cost FROM requests ORDER BY id DESC LIMIT 1", (), |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?)
        })
        .await;
    assert!(cost.is_positive());

    // The receipt says the same as the database, and so does the balance.
    let receipt = computer.blance(&["request", &id, "--json"]).await.json();
    assert_eq!(receipt["request"]["cost_idr_micro"], cost.get(), "{receipt}");
    let after = computer.blance(&["balance", "--json"]).await.json();
    assert_eq!(after["balance_idr_micro"], (Micros::rupiah(100_000).get() - cost.get()), "{after}");
    assert!(computer.blance(&["request", &id]).await.good().contains(&id));
    assert!(computer.blance(&["requests"]).await.good().contains("small-1"));

    // Wrong words 2, a cap 3, a provider that is away 5, Ctrl+C 130.
    assert_eq!(computer.blance(&["ask", "hi", "--no-such-option"]).await.code, 2);
    assert_eq!(computer.blance(&["ask"]).await.code, 2, "no question");
    let long = computer.blance(&["ask", "hi", "-m", "small-1", "--max-cost", "1"]).await;
    assert_ne!(long.code, 0, "{long:?}");
    stack.outside.model.always(Answer::error(ApiError::overloaded()));
    let away = computer.blance(&["ask", "hi", "-m", "small-1"]).await;
    assert_eq!(away.code, 5, "{away:?}");
    stack.outside.model.reset();
    let gate = Gate::new();
    stack.outside.model.next(Answer::text("One two three four five six seven").gate_after(4, &gate));
    let mut ask = computer.terminal(&["ask", "count", "-m", "small-1"]);
    gate.reached().await;
    ask.sees("One").await;
    ask.keys("\u{3}");
    assert_eq!(ask.ended().await, 130, "{}", ask.text());
    ask.sees("You paid Rp").await;
    gate.open();
    stack.at_rest().await;
    let key = "UPDATE api_keys SET cap = 1000000 WHERE kind = 'device'";
    stack.db.sql(key).await;
    let capped = computer.blance(&["ask", "hi", "-m", "small-1"]).await;
    assert_eq!(capped.code, 3, "{capped:?}");

    // Removed on the website: the next command says so.
    let device = stack.db.one::<String>("SELECT public_id FROM devices").await;
    page.goto(&format!("{}/app/account/devices/{device}/remove", stack.site)).await;
    page.click("main form button.button").await;
    page.wait_for_url("/app/account/devices").await;
    let gone = computer.blance(&["balance"]).await;
    assert_eq!(gone.code, 4, "{gone:?}");
    assert_eq!(computer.blance(&["ask", "hi", "-m", "small-1"]).await.code, 4);
    // And without a server the network is to blame.
    stack.cut_off();
    assert_eq!(computer.blance(&["doctor"]).await.code, 1);
    stack.db.is_sound().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn e36_keys_are_made_and_changed_within_what_was_allowed() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let computer = Computer::new(&stack);
    computer.sign_in(&stack, &browser().await, &rina, 60_000).await;
    // The key of the computer takes the whole amount. Whoever wants another one gives it a part.
    let own = stack.db.one::<String>("SELECT name FROM api_keys WHERE kind = 'device'").await;
    computer.blance(&["keys", "cap", &own, "20000", "--yes"]).await.good();
    let made = computer.blance(&["keys", "create", "ci", "--cap", "30.000", "--period", "month"]).await;
    let secret = made.good().trim().to_owned();
    assert!(secret.starts_with("sk-blc-") && !secret.contains(char::is_whitespace), "the key alone: {secret}");
    let ask = async || {
        let body = serde_json::json!({"model": "small-1", "max_tokens": 50, "messages": [{"role": "user", "content": "Halo"}]});
        blance_e2e::Door::ask(Method::POST, &format!("{}/v1/messages", stack.api), &secret, Some(&body)).await.status
    };
    assert_eq!(ask().await, 200);
    let more = computer.blance(&["keys", "create", "too-much", "--cap", "40.000", "--period", "month"]).await;
    assert_eq!(more.code, 1, "{more:?}");
    assert!(more.err.contains("Confirm it here: http"), "{more:?}");
    assert!(computer.blance(&["keys"]).await.good().contains("ci"));
    computer.blance(&["keys", "pause", "ci"]).await.good();
    assert_eq!(ask().await, 403);
    computer.blance(&["keys", "resume", "ci"]).await.good();
    assert_eq!(ask().await, 200);
    assert_eq!(computer.blance(&["keys", "delete", "ci"]).await.code, 2, "a script has to say yes");
    computer.blance(&["keys", "delete", "ci", "--yes"]).await.good();
    assert_eq!(ask().await, 401);
    // The whole key is never fetched: the website shows it.
    computer.blance(&["keys", "reveal", &own]).await;
    assert!(computer.opened(1).await.contains("/app/keys/"));
}

#[tokio::test(flavor = "multi_thread")]
async fn e36_a_chat_in_a_terminal_shows_answers_costs_and_goes_on_later() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let computer = Computer::new(&stack);
    computer.sign_in(&stack, &browser().await, &rina, 60_000).await;
    let mut chat = computer.terminal(&["chat", "-m", "small-1"]);
    chat.sees("Rp 100.000").await;
    stack.outside.model.next(Answer::text("Kucing itu bernama Mochi."));
    chat.keys("Siapa nama kucing itu?");
    chat.sees("Siapa nama kucing itu?").await;
    chat.keys("\r");
    chat.sees("Kucing itu bernama Mochi.").await;
    // The answer is over when its cost stands under it. "Rp 0" for the whole chat was there from the start.
    chat.sees("25 in, 4 out").await;
    chat.sees("this chat Rp 29").await;

    // Escape stops an answer; what was written is kept and paid.
    let gate = Gate::new();
    stack.outside.model.next(Answer::text("Satu dua tiga empat lima enam").gate_after(4, &gate));
    chat.keys("Hitung\r");
    chat.sees("Satu").await;
    gate.reached().await;
    chat.keys("\u{1b}");
    let ended = || async { stack.db.one::<i64>("SELECT count(*) FROM requests WHERE state = 'left'").await == 1 };
    blance_testkit::eventually(blance_e2e::PATIENCE, ended).await;
    gate.open();
    chat.keys("\u{3}");
    chat.until("the way back", |text| text.contains("blance chat --resume").then_some(())).await;
    assert_eq!(chat.ended().await, 0, "{}", chat.text());

    // The conversation goes on, with everything that was said.
    stack.outside.model.next(Answer::text("Mochi."));
    let said = computer.blance(&["ask", "-c", "Sekali lagi?", "-m", "small-1"]).await;
    assert_eq!((said.code, said.out.as_str()), (0, "Mochi.\n"), "{}", said.err);
    let asked = last_question(&stack);
    assert!(asked.contains("Kucing itu bernama Mochi.") && asked.contains("Sekali lagi?"), "{asked}");
    assert!(computer.blance(&["history"]).await.good().contains("Siapa nama kucing itu?"));
    stack.db.is_sound().await;
}

/// Prices with odd ends, so that every amount has all its six decimals.
#[tokio::test]
async fn e01_receipts_usage_statement_and_balance_agree_to_the_last_micro_rupiah() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let (provider, _) = stack.model.clone().unwrap();
    let odd = blance_money::Rates { input: 16_301, output: 81_503, write_5m: 20_377, write_1h: 32_603, read: 1_631 };
    stack.db.model_with("odd-1", provider, |new| new.rates = odd).await;
    stack.settled().await;
    let caller = stack.caller(&stack.db.key(&rina.buyer).await);
    let usages = [(1_203, 17, 0, 0), (7, 401, 900, 33), (333, 1, 0, 4_097)];
    for (input, output, read, write_5m) in usages {
        let usage = blance_money::Usage { input, output, read, write_5m, ..blance_money::Usage::default() };
        stack.outside.model.next(Answer::text("Halo").usage(usage));
        let mut body = blance_e2e::messages(&"kata ".repeat(6_000));
        body["model"] = "odd-1".into();
        assert_eq!(caller.ask("/v1/messages", &body).await.status, 200);
    }
    let token = stack.personal_token(&rina).await;
    let ask = async |path: &str| {
        blance_e2e::Door::ask(Method::GET, &format!("{}/api/v1/{path}", stack.site), &token, None).await.json()
    };
    let settled = "SELECT count(*) FROM requests WHERE state = 'ok'";
    blance_testkit::eventually(blance_e2e::PATIENCE, || async { stack.db.one::<i64>(settled).await == 3 }).await;
    let ids = stack.db.one::<String>("SELECT group_concat(public_id) FROM requests").await;
    let mut all = 0;
    for id in ids.split(',') {
        let receipt = ask(&format!("requests/{id}")).await;
        let cost = receipt["request"]["cost_idr_micro"].as_i64().unwrap();
        let lines: i64 =
            receipt["lines"].as_array().unwrap().iter().map(|line| line["cost_idr_micro"].as_i64().unwrap()).sum();
        assert_eq!(lines, cost, "{receipt}");
        assert_ne!(cost % 1_000_000, 0, "an odd amount: {cost}");
        let held = receipt["held_first_idr_micro"].as_i64().max(receipt["held_last_idr_micro"].as_i64()).unwrap();
        assert_eq!(receipt["returned_idr_micro"].as_i64(), Some(held - cost), "{receipt}");
        all += cost;
    }
    let usage = ask("usage").await;
    assert_eq!(usage["total"]["cost_idr_micro"].as_i64(), Some(all), "{usage}");
    let left = Micros::rupiah(100_000).get() - all;
    assert_eq!(ask("balance").await["balance_idr_micro"].as_i64(), Some(left));
    let ledger = "SELECT (SELECT sum(amount) FROM ledger) - (SELECT sum(cost) FROM requests)";
    assert_eq!(stack.db.one::<i64>(ledger).await, left);
    // The pages round the same numbers for people.
    let mut visitor = stack.visitor();
    visitor.sign_in(&rina).await;
    let plain = |text: String| text.replace('\u{a0}', " ");
    assert!(
        plain(visitor.get("/app/money").await.words()).contains(&plain(blance_money::text::rupiah(Micros::new(left))))
    );
    let first = ids.split(',').next().unwrap();
    let cost = stack.db.one::<Micros>(format!("SELECT cost FROM requests WHERE public_id = '{first}'")).await;
    let page = plain(visitor.get(&format!("/app/requests/{first}")).await.words());
    assert!(page.contains(&plain(blance_money::text::rupiah_exact(cost))), "{page}");
    stack.db.is_sound().await;
}
