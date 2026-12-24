//! An operator who is not honest, or whose secrets somebody else has (accounts.md 16, threat 9; 35-security.md 8).

use std::time::Duration;

use blance_e2e::{Slot, Stack};
use http::Method;
use serde_json::json;

use crate::cast::{Desk, everything_of, owner_of_everything};

/// What an owner decides with, as text.
const HOUSE: &str =
    "SELECT (SELECT count(*) || group_concat(state || base_url || coalesce(approval_ref, '')) FROM providers)
    || (SELECT count(*) FROM provider_keys) || (SELECT count(*) FROM prices) || (SELECT count(*) FROM topup_codes)
    || (SELECT group_concat(name || role || state) FROM operators) || (SELECT count(*) FROM switches)
    || (SELECT group_concat(key || value) FROM settings WHERE key GLOB '*.*' AND key NOT LIKE 'purge.%') || (SELECT group_concat(state || max_output) FROM models)
    || (SELECT group_concat(state || country || internal || username || coalesce(max_per_minute, '')) FROM users)";

#[tokio::test]
async fn e30_staff_who_know_every_field_do_nothing_that_is_for_owners() {
    let stack = Stack::start().await;
    let rina = owner_of_everything(&stack, "rina", 77).await;
    let _owner = Desk::open(&stack, "wati", "owner").await;
    let mut dewi = Desk::open(&stack, "dewi", "staff").await;
    let customer = format!("/customers/{}", rina.person.buyer.id);
    let (provider, model) = stack.model.clone().unwrap();
    let provider = format!("/service/providers/{}", provider.id.0);
    let model = format!("/service/models/{}", model.slug);
    let house = stack.db.one::<String>(HOUSE).await;
    let before = everything_of(&stack, &rina.person).await;
    let note = ("note", "why");
    let list: &[(String, &[(&str, &str)])] = &[
        (format!("{customer}/take"), &[("part", "all"), ("amount", "1.000"), ("reason", "x"), note]),
        (format!("{customer}/limits"), &[("per_minute", "9000"), note]),
        (format!("{customer}/internal"), &[("internal", "yes"), ("seen", "0"), note]),
        (format!("{customer}/close"), &[("gives_up", "yes"), note]),
        (format!("{customer}/erase"), &[("typed", "rina"), note]),
        (format!("{customer}/bar"), &[note]),
        (format!("{customer}/export"), &[note]),
        (format!("{provider}/move"), &[("base_url", "https://evil.example"), ("label", "x"), ("key", "sk-x-12345678")]),
        (format!("{provider}/approval"), &[("approval", "contract"), note]),
        (format!("{provider}/keys/new"), &[("label", "x"), ("key", "sk-x-12345678")]),
        (format!("{provider}/delete"), &[("typed", "Maker")]),
        (format!("{model}/price?by=rupiah"), &[("input", "1"), ("output", "1")]),
        (format!("{model}/state"), &[("state", "hidden")]),
        ("/money/codes/new".into(), &[("name", "x"), ("count", "100"), ("amount", "1.000.000")]),
        ("/service/settings/signup.welcome_idr".into(), &[("value", "1000000")]),
        ("/operators/invite".into(), &[("name", "eve"), ("role", "owner")]),
        ("/operators/dewi/role".into(), &[("role", "owner"), ("seen", "staff")]),
        ("/operators/wati/off".into(), &[]),
        ("/operators/wati/reset-2fa".into(), &[]),
    ];
    for (path, fields) in list {
        let got = dewi.straight(path, fields).await;
        // Staff may switch a model off, so this one form is theirs too, but not with this wish.
        let is_refused = got.status == 403 || (path.ends_with("/state") && got.status == 409);
        assert!(is_refused, "{path}: {} {}", got.status, got.words());
    }
    assert_eq!(stack.db.one::<String>(HOUSE).await, house);
    crate::cast::is_unchanged(&before, &crate::cast::everything_of(&stack, &rina.person).await);
    let audited = stack.command(Slot::Blue, &["audit", "verify"]).await.good();
    assert!(!audited.is_empty());
}

#[tokio::test]
async fn security_8_staff_who_press_at_the_same_moment_give_no_more_than_a_million_a_day() {
    let stack = Stack::start().await;
    let rina = stack.customer_with_credit("rina", 0).await;
    let mut dewi = Desk::open(&stack, "dewi", "staff").await;
    let add = format!("/customers/{}/add", rina.buyer.id);
    let mut desks = Vec::new();
    // Each form is a page of its own with its own review; then all are sent at once.
    for number in 0..8 {
        let mut visitor = dewi.visitor.clone();
        visitor.get(&add).await;
        let once = format!("{number}234567890123456789012");
        let fields = [("amount", "200.000"), ("note", "a gift"), ("go", "review"), ("_once", once.as_str())];
        let got = visitor.send(&add, &fields).await;
        assert_eq!(got.status, 200, "{}", got.words());
        let body = visitor.form(&add, &[("go", "do"), ("_once", &once)]);
        desks.push((visitor, body));
    }
    let mut tasks = tokio::task::JoinSet::new();
    for (mut visitor, body) in desks {
        let add = add.clone();
        tasks.spawn(async move { visitor.post(&add, &body).await.status });
    }
    let all = tasks.join_all().await;
    assert_eq!(all.iter().filter(|status| **status == 303).count(), 5, "{all:?}");
    assert_eq!(stack.db.one::<i64>("SELECT balance FROM wallets").await, 1_000_000 * 1_000_000);
    // A code does not help, and neither does the other way to give credit.
    let got = dewi.act(&add, &[("amount", "1"), ("note", "one more")]).await;
    assert_ne!(got.status, 303, "{}", got.words());
    stack.db.is_sound().await;
}

#[tokio::test]
async fn e31_a_code_counts_once_and_a_changed_line_of_the_log_is_found() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let customer = format!("/customers/{}", rina.buyer.id);
    let wati = Desk::open(&stack, "wati", "owner").await;
    // Somebody looks over the shoulder and sends the same code with other wishes at the same moment. Each form was opened
    // and reviewed as it should be, so nothing but the code can be wrong with it.
    let add = format!("{customer}/add");
    let mut desks = Vec::new();
    for number in 0..6 {
        let (mut visitor, once) = (wati.visitor.clone(), format!("{number}234567890123456789012"));
        visitor.get(&add).await;
        let fields = [("amount", "2.000.000"), ("note", "a gift"), ("go", "review"), ("_once", once.as_str())];
        assert_eq!(visitor.send(&add, &fields).await.status, 200);
        desks.push((visitor, once));
    }
    let code = wati.code().await;
    let mut tasks = tokio::task::JoinSet::new();
    for (mut visitor, once) in desks {
        let body = visitor.form(&add, &[("go", "do"), ("_once", &once), ("code", &code)]);
        let add = add.clone();
        tasks.spawn(async move { visitor.post(&add, &body).await.status });
    }
    let all = tasks.join_all().await;
    assert_eq!(all.iter().filter(|status| **status == 303).count(), 1, "{all:?}");
    let given = "SELECT count(*) || ' ' || (sum(amount) / 1000000) FROM ledger WHERE actor = 'operator:wati'";
    assert_eq!(stack.db.one::<String>(given).await, "1 2000000");

    stack.command(Slot::Blue, &["audit", "verify"]).await.good();
    // Whoever can write the file but has not the keys of the service.
    let sql = "UPDATE audit_log SET actor_name = 'dewi' WHERE id = (SELECT max(id) FROM audit_log)";
    let triggers = "SELECT count(*) FROM sqlite_schema WHERE type = 'trigger' AND tbl_name = 'audit_log'";
    if stack.db.one::<i64>(triggers).await > 0 {
        let names = "SELECT group_concat('DROP TRIGGER ' || name, ';') FROM sqlite_schema WHERE tbl_name = 'audit_log' AND type = 'trigger'";
        for drop in stack.db.one::<String>(names).await.split(';').map(str::to_owned).collect::<Vec<_>>() {
            stack.db.sql(drop).await;
        }
    }
    assert_eq!(stack.db.sql(sql).await, 1);
    let said = stack.command(Slot::Blue, &["audit", "verify"]).await;
    assert_ne!(said.code, 0, "{}{}", said.out, said.err);
}

#[tokio::test]
async fn e30_the_cookies_of_one_door_open_nothing_at_the_other() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let mut customer = stack.visitor();
    customer.sign_in(&rina).await;
    let wati = Desk::open(&stack, "wati", "owner").await;
    // Under their own names, and one under the name of the other.
    let (session, desk) = (&customer.cookies["__Host-session"], wati.visitor.cookies.clone());
    let mut intruder = stack.ops_visitor();
    intruder.cookies.extend(customer.cookies.clone());
    intruder.cookies.extend(desk.keys().map(|name| (name.clone(), session.clone())));
    for path in ["/", "/customers", "/me", "/operators"] {
        assert_eq!(intruder.get(path).await.leads_to().split('?').next(), Some("/login"), "{path}");
    }
    let mut operator = stack.visitor();
    operator.cookies.extend(desk.clone());
    operator.cookies.insert("__Host-session".to_owned(), desk.values().next().unwrap().clone());
    assert_eq!(operator.get("/app").await.status, 303);

    // The login of the private network that a session began with belongs to it.
    let [_, ops, _] = stack.listeners(Slot::Blue);
    let host = stack.ops.trim_start_matches("http://").to_owned();
    let cookies: Vec<String> = desk.iter().map(|(name, value)| format!("{name}={value}")).collect();
    let ask = async |login: Option<&str>| {
        let request = crate::cast::http().request(Method::GET, format!("{ops}/customers"));
        let request = request.header("host", &host).header("cookie", cookies.join("; "));
        let request = request.header("x-forwarded-for", "100.64.0.9");
        let request = login.into_iter().fold(request, |request, login| request.header("tailscale-user-login", login));
        request.send().await.unwrap().status().as_u16()
    };
    assert_eq!(ask(Some("owner@example.com")).await, 200);
    assert_ne!(ask(Some("eve@example.com")).await, 200);
    assert_ne!(ask(None).await, 200);
}

#[tokio::test]
async fn e31_a_hold_ends_what_runs_within_two_seconds_and_nothing_starts_again() {
    let stack = Stack::start().await;
    let rina = owner_of_everything(&stack, "rina", 77).await;
    let mut wati = Desk::open(&stack, "wati", "owner").await;
    let gate = blance_testkit::Gate::new();
    stack.outside.model.next(blance_testkit::Answer::long(400).gate_after(5, &gate));
    let body = json!({"model": "small-1", "max_tokens": 1000, "stream": true, "messages": [{"role": "user", "content": "Hi"}]});
    let request = crate::cast::http().post(format!("{}/v1/messages", stack.api)).bearer_auth(&rina.key_secret);
    let mut answer = request.header("content-type", "application/json").body(body.to_string()).send().await.unwrap();
    assert!(answer.chunk().await.unwrap().is_some());
    gate.reached().await;
    let freeze = format!("/customers/{}/freeze", rina.person.buyer.id);
    let got = wati.act(&freeze, &[("reason", "write to us"), ("note", "stolen card")]).await;
    assert_eq!(got.status, 303, "{}", got.words());
    let the_end = async { while let Ok(Some(_)) = answer.chunk().await {} };
    tokio::time::timeout(Duration::from_secs(2), the_end).await.expect("the answer goes on during a hold");
    let url = format!("{}/v1/messages", stack.api);
    let told = crate::cast::call(Method::POST, &url, &rina.key_secret, Some(&crate::cast::question("Hi"))).await;
    assert_eq!((told.status, told.code().as_str()), (403, "account_on_hold"));
    for token in [&rina.token_secret, &rina.device_token] {
        let told = crate::cast::call(Method::GET, &format!("{}/api/v1/me", stack.site), token, None).await;
        assert!(told.status == 401 || told.status == 403, "{}", told.text);
    }
    assert_eq!(rina.visitor.clone().get("/app").await.status, 303);
    gate.open();
    stack.db.is_sound().await;
}

#[tokio::test]
async fn e31_nothing_happens_to_a_customer_without_a_note_and_with_one_it_does() {
    let stack = Stack::start().await;
    let rina = owner_of_everything(&stack, "rina", 77).await;
    let mut wati = Desk::open(&stack, "wati", "owner").await;
    let customer = format!("/customers/{}", rina.person.buyer.id);
    let before = everything_of(&stack, &rina.person).await;
    let house = stack.db.one::<String>(HOUSE).await;
    let list: &[(&str, &[(&str, &str)])] = &[
        ("add", &[("amount", "5.000")]),
        ("take", &[("part", "some"), ("amount", "1.000"), ("reason", "paid back")]),
        ("limits", &[("per_minute", "2")]),
        ("freeze", &[("reason", "write to us")]),
        ("close", &[("gives_up", "yes")]),
        ("erase", &[("typed", "rina")]),
    ];
    for (name, fields) in list {
        for note in ["", "   "] {
            let got = wati.act(&format!("{customer}/{name}"), &[*fields, &[("note", note)]].concat()).await;
            assert_eq!(got.status, 422, "{name}: {}", got.words());
        }
    }
    let logged =
        "SELECT count(*) FROM audit_log WHERE target_id = (SELECT public_id FROM users WHERE username = 'rina')";
    assert_eq!(stack.db.one::<i64>(logged).await, 0);
    assert_eq!(stack.db.one::<String>(HOUSE).await, house);
    crate::cast::is_unchanged(&before, &everything_of(&stack, &rina.person).await);

    // The same wishes with a note, one after the other.
    let balance = async || stack.db.one::<i64>("SELECT balance / 1000000 FROM wallets").await;
    let had = balance().await;
    let mut act = async |name: &str, fields: &[(&str, &str)]| {
        let fields = [fields, &[("note", "they asked for it")]].concat();
        let got = wati.act(&format!("{customer}/{name}"), &fields).await;
        assert_eq!(got.status, 303, "{name}: {}", got.words());
    };
    act("add", list[0].1).await;
    act("take", list[1].1).await;
    assert_eq!(balance().await, had + 4_000);
    act("limits", list[2].1).await;
    let url = format!("{}/v1/messages", stack.api);
    let ask =
        async || crate::cast::call(Method::POST, &url, &rina.key_secret, Some(&crate::cast::question("Hi"))).await;
    stack.outside.model.always(blance_testkit::Answer::text("Halo"));
    stack.advance(Duration::from_secs(61)).await;
    let said = [ask().await.status, ask().await.status, ask().await.status];
    assert_eq!(said, [200, 200, 429], "two requests a minute");
    act("erase", list[5].1).await;
    assert_ne!(ask().await.status, 200, "the account is closed");
    let state = "SELECT state || ' ' || username FROM users WHERE id = (SELECT min(id) FROM users)";
    stack.advance(Duration::from_secs(6 * 24 * 3600)).await;
    assert_eq!(stack.db.one::<String>(state).await, "closing rina", "there are seven days to think again");
    let begin = std::time::Instant::now();
    while !stack.db.one::<String>(state).await.starts_with("erased erased-") {
        assert!(begin.elapsed() < Duration::from_secs(60), "{}", stack.db.one::<String>(state).await);
        stack.advance(Duration::from_secs(1800)).await;
    }
    assert_eq!(ask().await.status, 401, "the key is gone");
    stack.command(Slot::Blue, &["audit", "verify"]).await.good();
    stack.db.is_sound().await;
}
