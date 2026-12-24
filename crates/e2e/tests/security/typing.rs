//! Every field of every form and every parameter of every address, filled with what nobody expects: no page breaks, no
//! number runs over, nothing typed becomes a part of a page.

use std::time::Duration;

use blance_e2e::{Slot, Stack, Visitor};
use blance_testkit::Answer;
use http::Method;
use scraper::{Html, Selector};
use serde_json::{Value, json};

use crate::cast::{Desk, call, owner_of_everything};

/// What people and programs type to break something.
const ODD: &[&str] = &[
    "9223372036854775807",
    "-9223372036854775808",
    "18446744073709551616",
    "9.223.372.036.854.775.807",
    "-1",
    "0",
    "1e308",
    "NaN",
    "0x10",
    "٣٤٥",
    "9999-12-31",
    "0000-00-00",
    "-262144-01-01",
    "2026-02-30T25:61:61Z",
    "%00",
    "\0",
    "\u{202e}\u{200d}\u{feff}",
    "';DROP TABLE users;--",
    "</title><form action=/logout>",
    "{{7*7}}${7*7}",
    "../../../../etc/passwd",
    "\r\nSet-Cookie: a=b",
    "𝕏😀\u{0301}",
];

/// Names of parameters that some page reads.
const NAMES: &[&str] = &[
    "after",
    "amount",
    "before",
    "by",
    "cap",
    "code",
    "cursor",
    "day",
    "days",
    "find",
    "from",
    "key",
    "kind",
    "language",
    "last",
    "limit",
    "model",
    "month",
    "name",
    "next",
    "page",
    "period",
    "q",
    "scope",
    "size",
    "sort",
    "state",
    "tab",
    "target",
    "to",
    "tokens_in",
    "tokens_out",
    "user",
    "with",
];

/// Each place gets every so-manieth text, and all places together get all of them. With `FUZZ_CASES` in the environment each
/// place gets every text.
fn some_of(place: usize, step: usize) -> impl Iterator<Item = &'static &'static str> {
    let step = if std::env::var_os("FUZZ_CASES").is_some() { 1 } else { step };
    ODD.iter().skip(place % step).step_by(step)
}

fn typed(text: &str) -> String {
    url::form_urlencoded::byte_serialize(text.as_bytes()).collect()
}

/// Something went wrong on our side, or what was typed has become a part of the page.
fn is_broken(status: u16, body: &str) -> bool {
    status >= 500 || body.contains("<form action=/logout>") || body.contains("49$49") || body.contains("{{7*7}}$49")
}

/// The forms of a page: where each goes, and its fields with their values. A field of a choice has the first value.
fn forms(page: &str) -> Vec<(String, Vec<(String, String)>)> {
    let page = Html::parse_document(page);
    let (form, field) =
        (Selector::parse("form[method=post]").unwrap(), Selector::parse("input,select,textarea,button").unwrap());
    let read = |form: scraper::ElementRef<'_>| {
        let mut fields: Vec<(String, String)> = Vec::new();
        for field in form.select(&field) {
            let Some(name) = field.attr("name") else { continue };
            if !fields.iter().any(|(own, _)| own == name) {
                fields.push((name.to_owned(), field.attr("value").unwrap_or_default().to_owned()));
            }
        }
        (form.attr("action").unwrap_or_default().to_owned(), fields)
    };
    page.select(&form).map(read).collect()
}

/// Sends every form of this page with one field after the other changed. Returns what broke, and how many were sent.
async fn type_into(stack: &Stack, visitor: &Visitor, path: &str, sent: &mut usize, broken: &mut Vec<String>) {
    // These would end the walk.
    const LEAVE: &[&str] = &["/logout", "/app/account/close", "/me/sign-out-others"];
    let mut visitor = visitor.clone();
    let got = visitor.get(path).await;
    if is_broken(got.status, &got.body) {
        broken.push(format!("GET {path}: {}", got.status));
    }
    for (action, fields) in forms(&got.body).into_iter().filter(|(action, _)| !LEAVE.contains(&action.as_str())) {
        for (at, (name, _)) in fields.iter().enumerate().filter(|(_, (name, _))| name != "_csrf") {
            for odd in some_of(at, 5) {
                let with = |(own, value): &(String, String)| {
                    let value = if own == name { *odd } else { value.as_str() };
                    format!("{}={}", typed(own), typed(value))
                };
                let body = fields.iter().map(with).collect::<Vec<_>>().join("&");
                let got = visitor.clone().post(&action, &body).await;
                *sent += 1;
                // A counter that is full would hide everything behind it. Payments, codes and new accounts have
                // limits of their own.
                assert!(
                    got.status != 429 || ["/app/money", "/app/money/redeem", "/signup"].contains(&action.as_str()),
                    "{action}: {}",
                    got.words()
                );
                // Forms in masses have to wait; here time passes.
                if sent.is_multiple_of(55) {
                    stack.advance(Duration::from_secs(61)).await;
                }
                if is_broken(got.status, &got.body) {
                    broken.push(format!("POST {action} {name}={odd:?}: {}", got.status));
                }
            }
        }
    }
}

/// Opens an address with parameters that some page reads, four at a time.
async fn ask_oddly(visitor: &Visitor, path: &str, broken: &mut Vec<String>) {
    let mut visitor = visitor.clone();
    let mark = if path.contains('?') { '&' } else { '?' };
    for (at, names) in NAMES.chunks(4).enumerate() {
        for odd in some_of(at, 5) {
            let query: Vec<String> = names.iter().map(|name| format!("{name}={}", typed(odd))).collect();
            let got = visitor.get(&format!("{path}{mark}{}", query.join("&"))).await;
            if is_broken(got.status, &got.body) {
                broken.push(format!("GET {path} {names:?}={odd:?}: {}", got.status));
            }
        }
    }
}

fn no_mistake_is_in_the_log(stack: &Stack) {
    let logs = stack.logs();
    let of_ours =
        |line: &&Value| line["level"] == "ERROR" || line["message"] == "the program found a mistake in itself";
    let found: Vec<&Value> = logs.iter().filter(of_ours).collect();
    assert!(found.is_empty(), "{found:#?}");
}

#[tokio::test]
async fn standards_15_1_whatever_a_customer_types_no_page_breaks() {
    let stack = Stack::start().await;
    stack.outside.model.always(Answer::text("Halo"));
    let rina = owner_of_everything(&stack, "rina", 77).await;
    let mut broken = Vec::new();
    let mut sent = 0;
    let own = [
        format!("/app/keys/{}", rina.key),
        format!("/app/keys/{}/edit", rina.key),
        format!("/app/keys/{}/raise", rina.key),
        format!("/app/requests/{}", rina.request),
        format!("/app/money/{}", rina.order),
        format!("/app/account/devices/{}/remove", rina.device),
        format!("/app/account/tokens/{}/remove", rina.token),
        format!("/app/account/telegram/{}/remove", rina.telegram),
        "/authorize?client_id=blance-cli&redirect_uri=http%3A%2F%2F127.0.0.1%3A49152%2Fcallback&code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM&code_challenge_method=S256&state=abc&scope=account%3Aread&device_name=x".to_owned(),
        "/confirm?next=/app/keys".to_owned(),
    ];
    let pages = blance_web::pages();
    let plain = pages.list().iter().filter(|(method, path)| *method == Method::GET && !path.contains('{'));
    let plain = plain
        .map(|(_, path)| (*path).to_owned())
        .filter(|path| !["/app/live", "/app/account/export.zip"].contains(&path.as_str()));
    for path in plain.chain(own) {
        ask_oddly(&rina.visitor, &path, &mut broken).await;
        type_into(&stack, &rina.visitor, &path, &mut sent, &mut broken).await;
    }
    // The same pages for somebody who is not signed in.
    for path in ["/login", "/signup", "/forgot", "/reset", "/email/undo", "/login/code", "/signup/verify", "/docs/"] {
        let stranger = stack.visitor();
        ask_oddly(&stranger, path, &mut broken).await;
        type_into(&stack, &stranger, path, &mut sent, &mut broken).await;
    }
    assert!(broken.is_empty(), "{} of {sent}:\n{}", broken.len(), broken.join("\n"));
    assert!(sent > 200, "only {sent} forms were sent");
    no_mistake_is_in_the_log(&stack);
    stack.db.is_sound().await;
}

#[tokio::test]
async fn standards_15_1_whatever_an_operator_types_no_page_breaks() {
    let stack = Stack::start().await;
    let rina = owner_of_everything(&stack, "rina", 77).await;
    let wati = Desk::open(&stack, "wati", "owner").await;
    let (provider, model) = stack.model.clone().unwrap();
    let customer = format!("/customers/{}", rina.person.buyer.id);
    let (provider, model) =
        (format!("/service/providers/{}", provider.id.0), format!("/service/models/{}", model.slug));
    let below = |path: &str, parts: &[&str]| parts.iter().map(|part| format!("{path}{part}")).collect::<Vec<_>>();
    let pages = [
        below(
            "",
            &[
                "/",
                "/find",
                "/customers",
                "/customers/new",
                "/log",
                "/log/audit",
                "/log/credit",
                "/log/privacy",
                "/me",
                "/me/password",
                "/me/codes",
                "/money",
                "/money/codes",
                "/money/codes/new",
                "/money/compare",
                "/money/margin",
                "/money/unknown",
                "/operators",
                "/operators/invite",
                "/service/health",
                "/service/models",
                "/service/models/new",
                "/service/providers",
                "/service/providers/new",
                "/service/settings",
                "/service/switches",
                "/service/switches/new",
                "/service/switches/lift",
                "/service/health/confirm-copy",
                "/service/settings/pay.packs_idr",
                "/service/settings/keys.default_cap_idr",
                "/service/settings/helper.markup",
                "/service/settings/limits.body_budget_mb",
            ],
        ),
        below(
            &customer,
            &[
                "",
                "/edit",
                "/limits",
                "/internal",
                "/add",
                "/take",
                "/freeze",
                "/close",
                "/erase",
                "/bar",
                "/second-factor",
                "/privacy",
                "/export",
            ],
        ),
        below(&provider, &["", "/edit", "/move", "/approval", "/off", "/delete", "/offers", "/keys/new"]),
        below(&model, &["", "/edit", "/state", "/price", "/price?by=rupiah", "/routes/new"]),
        below(&format!("/money/{}", rina.order), &["", "/take-back", "/clear-alert"]),
        below(&format!("/log/{}", rina.request), &[""]),
        below(&format!("{customer}/keys/{}", rina.key), &["/stop"]),
    ];
    let (mut broken, mut sent) = (Vec::new(), 0);
    for path in pages.concat() {
        ask_oddly(&wati.visitor, &path, &mut broken).await;
        type_into(&stack, &wati.visitor, &path, &mut sent, &mut broken).await;
    }
    assert!(broken.is_empty(), "{} of {sent}:\n{}", broken.len(), broken.join("\n"));
    assert!(sent > 200, "only {sent} forms were sent");
    no_mistake_is_in_the_log(&stack);
    stack.db.is_sound().await;
}

#[tokio::test]
async fn standards_15_1_whatever_a_program_sends_the_account_api_answers_in_its_form() {
    let stack = Stack::start().await;
    let rina = owner_of_everything(&stack, "rina", 77).await;
    let numbers = [
        json!(i64::MAX),
        json!(i64::MIN),
        json!(u64::MAX),
        json!(-1),
        json!(0),
        json!(1.5),
        json!(1e300),
        json!("1"),
        json!([]),
        json!(null),
    ];
    let times =
        ["9999-12-31T23:59:59Z", "1970-01-01T00:00:00Z", "0000-01-01T00:00:00Z", "+262143-12-31T00:00:00Z", "x"];
    let (mut bodies, good) =
        (Vec::new(), json!({"name": "x", "cap_idr_micro": 1_000_000, "cap_period": "day", "version": 1}));
    for (field, values) in [
        ("cap_idr_micro", numbers.to_vec()),
        ("version", numbers.to_vec()),
        ("cap_period", vec![json!("year"), json!(1)]),
        ("expires_at", times.iter().map(|time| json!(time)).chain(numbers.iter().cloned()).collect()),
        ("name", ODD.iter().map(|odd| json!(odd)).chain([json!("x".repeat(100_000))]).collect()),
        ("models", vec![json!([ODD[17]]), json!(vec!["small-1"; 5_000]), json!({"a": 1})]),
        ("addresses", vec![json!(["0.0.0.0/0"]), json!(["::/0"]), json!(["1.2.3.4/33"]), json!(vec!["x"; 3_000])]),
    ] {
        for value in values {
            let mut body = good.clone();
            body[field] = value;
            bodies.push(body.to_string());
        }
    }
    let deep = format!("{}{}", "[".repeat(50_000), "]".repeat(50_000));
    bodies.extend([
        String::new(),
        "null".into(),
        "\u{0}".into(),
        deep,
        r#"{"name":"a","name":"b"}"#.into(),
        "\"\\ud800\"".into(),
    ]);
    let client = crate::cast::http();
    let one = format!("{}/api/v1/keys/{}", stack.site, rina.key);
    for (number, body) in bodies.iter().enumerate() {
        // Limits a minute are for programs that go too fast; time passes here.
        if number % 15 == 0 {
            stack.advance(Duration::from_secs(61)).await;
        }
        for (method, url) in [(Method::POST, format!("{}/api/v1/keys", stack.site)), (Method::PATCH, one.clone())] {
            let request = client.request(method.clone(), &url).bearer_auth(&rina.token_secret);
            let answer = request.header("content-type", "application/json").body(body.clone()).send().await.unwrap();
            let (status, text) = (answer.status().as_u16(), answer.text().await.unwrap());
            let shown: String = body.chars().take(200).collect();
            assert!(status < 500, "{method} {shown}: {status} {text}");
            let is_ours = serde_json::from_str::<Value>(&text)
                .is_ok_and(|said| status < 300 || said["error"]["code"].is_string());
            assert!(is_ours, "{method} {shown}: {status} {text}");
        }
    }
    for route in
        blance_api::account::routes().iter().filter(|route| route.method == Method::GET && route.path != "/api/v1/live")
    {
        for (at, name) in NAMES.iter().enumerate() {
            let path = route.path.replace("{id}", &typed(ODD[at % ODD.len()]));
            let url = format!("{}{path}?{name}={}", stack.site, typed(ODD[(at * 7) % ODD.len()]));
            let told = call(Method::GET, &url, &rina.token_secret, None).await;
            assert!(told.status < 500, "{url}: {}", told.text);
        }
        stack.advance(Duration::from_secs(61)).await;
    }
    // What no key may have is in the books of nobody.
    assert_eq!(
        stack.db.one::<i64>("SELECT count(*) FROM api_keys WHERE cap <= 0 OR cap > 9000000000000000000").await,
        0
    );
    assert!(stack.command(Slot::Blue, &["audit", "verify"]).await.code == 0);
    no_mistake_is_in_the_log(&stack);
    stack.db.is_sound().await;
}
