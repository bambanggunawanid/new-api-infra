//! What no program of ours sends: addresses, bodies and sets of scopes that somebody has made by hand.

use std::time::Duration;

use blance_api::{Need, account};
use blance_shapes::Scope;
use reqwest::Method;
use serde_json::Value;

use crate::world::{BOT, Reply, World, raw};

const KEYS: &str = "/api/v1/keys";

#[tokio::test]
async fn a_strange_address_is_refused_in_our_own_form() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let token = world.token(&budi, &Scope::ALL, 100_000).await;
    let mut wrong = Vec::new();
    for (method, path) in [
        ("GET", "/api/v1/keys/%FF"),
        ("PATCH", "/api/v1/keys/%FF"),
        ("DELETE", "/api/v1/keys/%C0%AF"),
        ("GET", "/api/v1/requests/%FF"),
        ("GET", "/api/v1/requests/%00"),
        ("GET", "/api/v1/keys/%2e%2e"),
        ("GET", "/api/v1/keys/a%2Fb"),
        ("GET", "/api/v1/%FF"),
        ("GET", "/api/v1/usage?from=%FF"),
        ("GET", "/api/v1/usage?%FF=1"),
        ("GET", "/api/v1/requests?cursor=9007199254740991~req"),
        ("GET", "/api/v1/requests?cursor=9007199254740993~req"),
        ("GET", "/api/v1/requests?limit=99999999999999999999"),
        ("GET", "/api/v1/requests?limit=+5"),
        ("GET", "/api/v1/usage?from=0001-01-01&to=9999-12-31"),
        ("GET", "/api/v1/usage?from=-999-01-01"),
        ("GET", "/api/v1/usage?from=2026-12-01&to=9999-12-31"),
        ("GET", "/api/v1/floor?key="),
        ("HEAD", "/api/v1/live"),
        ("HEAD", "/api/v1/me"),
        ("TRACE", "/api/v1/me"),
        ("BREW", "/api/v1/me"),
    ] {
        let call = format!(
            "{method} {path} HTTP/1.1\r\nhost: x\r\nauthorization: Bearer {token}\r\nconnection: close\r\n\r\n"
        );
        let answer = raw(world.outside.addr(), &call).await;
        let (head, body) = answer.split_once("\r\n\r\n").unwrap_or((&answer, ""));
        let status: u16 = head.split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
        let json: Value = serde_json::from_str(body).unwrap_or_default();
        let is_ours = json["error"]["code"].is_string() && json["request_id"].is_string();
        if status == 0 || status >= 500 || !(status < 400 || is_ours || method == "HEAD") {
            wrong.push(format!("{method} {path} -> {status} {body}"));
        }
    }
    for (method, path) in [
        ("GET", "/internal/telegram/users/%FF"),
        ("GET", "/internal/telegram/users/%FF/balance"),
        ("POST", "/internal/telegram/users/1/keys/%FF/pause"),
    ] {
        let call =
            format!("{method} {path} HTTP/1.1\r\nhost: x\r\nauthorization: Bearer {BOT}\r\nconnection: close\r\n\r\n");
        let answer = raw(world.inside.addr(), &call).await;
        if !(answer.starts_with("HTTP/1.1 404") && answer.contains("\"code\":\"not_found\"")) {
            wrong.push(format!("{path} -> {answer}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[tokio::test]
async fn a_body_that_two_programs_could_read_in_two_ways_makes_no_key() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let token = world.token(&budi, &Scope::ALL, 100_000).await;
    let send = async |body: Vec<u8>| {
        world.db.later(Duration::from_secs(5));
        Reply::of(world.call(Method::POST, KEYS).bearer_auth(&token).body(body)).await
    };
    let with = |field: &str| format!(r#"{{"name":"a","cap_idr_micro":1000000,{field}}}"#);
    let cap = |number: &str| format!(r#"{{"name":"a","cap_idr_micro":{number}}}"#);
    for body in [
        cap("9223372036854775807"),
        cap("9223372036854775808"),
        cap("18446744073709551617"),
        cap("1e9"),
        cap("1e400"),
        cap("-1"),
        cap("true"),
        cap(r#"{"$serde_json::private::Number":"5000000"}"#),
        with(r#""cap_idr_micro":2000000"#),
        with(r#""cap_period":null"#),
        with(r#""models":[]"#),
        with(r#""addresses":[]"#),
        with(r#""addresses":["0.0.0.0/0"]"#),
        with(r#""expires_at":4102444800"#),
        with(r#""kind":"device""#),
        with(r#""__proto__":{}"#),
        with(&format!(r#""{}":1"#, "x".repeat(50_000))),
        with(r#""\u001b]0;x\u0007<script>\u202e":1"#),
        r#"{"name":"\ud800","cap_idr_micro":1000000}"#.to_owned(),
        r#"{"name":"a\u0000b","cap_idr_micro":1000000}"#.to_owned(),
        r#"{"name":"\u202e\u200b","cap_idr_micro":1000000}"#.to_owned(),
        format!(r#"{{"name":"{}","cap_idr_micro":1000000}}"#, "x".repeat(60_000)),
        format!(r#"{{"name":{}1{}}}"#, "[".repeat(30_000), "]".repeat(30_000)),
        r#"["a",1000000]"#.to_owned(),
        r#"{"name":"a","cap_idr_micro":1000000} {}"#.to_owned(),
        "\u{feff}{}".to_owned(),
        "null".to_owned(),
        String::new(),
    ] {
        let shown: String = body.chars().take(80).collect();
        let reply = send(body.into_bytes()).await;
        assert_eq!(reply.status, 400, "{shown}: {reply:?}");
        assert!(reply.text.len() < 1_200, "{shown}: {}", reply.text.len());
    }
    assert_eq!(send(b"{\"name\":\"\xff\",\"cap_idr_micro\":1000000}".to_vec()).await.status, 400);
    let twice = send(with(r#""cap_idr_micro":2000000"#).into_bytes()).await;
    assert_eq!((twice.param().as_str(), twice.message().as_str()), ("cap_idr_micro", "cap_idr_micro is there twice."));
    assert!(world.keys(&token).await.is_empty());
}

#[tokio::test]
async fn every_set_of_scopes_opens_exactly_its_own_doors() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let key = world.db.key(&budi).await;
    let routes = || account::routes().into_iter().filter(|route| !route.path.ends_with("/live"));
    for set in 1..8_u8 {
        let scopes = Scope::ALL.into_iter().enumerate().filter(|(n, _)| set & (1 << n) != 0);
        let scopes: Vec<Scope> = scopes.map(|(_, scope)| scope).collect();
        let token = world.token(&budi, &scopes, 100_000).await;
        for route in routes().filter(|route| route.method != Method::DELETE) {
            let path = route.path.replace("{id}", &key.id.to_string());
            let reply = world.ask(&token, route.method.clone(), &path).await;
            let Need::Token(scope) = route.need else { panic!("{path} is open") };
            assert_ne!(reply.status, 401, "{path}");
            assert_eq!(reply.code() == "scope_missing", !scopes.contains(&scope), "{path} with {scopes:?}: {reply:?}");
        }
        world.db.later(Duration::from_secs(61));
    }
    let token = world.token(&budi, &Scope::ALL, 100_000).await;
    world.db.sql("UPDATE users SET state = 'closing'").await;
    assert_eq!(world.ask(&token, Method::GET, KEYS).await.status, 200, "it can still be read");
    let new = serde_json::json!({"name": "more", "cap_idr_micro": 1_000_000});
    let raise = serde_json::json!({"version": 1, "cap_idr_micro": 100_000_000_000_000_i64});
    for (method, path, body) in
        [(Method::POST, KEYS.to_owned(), new), (Method::PATCH, format!("{KEYS}/{}", key.id), raise)]
    {
        let reply = world.send(&token, method, &path, &body).await;
        assert_eq!(reply.status, 403, "{path}: {reply:?}");
    }
    for state in ["frozen", "erased"] {
        world.db.sql(format!("UPDATE users SET state = '{state}'")).await;
        for route in routes() {
            let path = route.path.replace("{id}", &key.id.to_string());
            let reply = world.ask(&token, route.method.clone(), &path).await;
            assert!([401, 403].contains(&reply.status), "{state}: {} {path}: {reply:?}", route.method);
        }
        world.db.later(Duration::from_secs(61));
    }
}
