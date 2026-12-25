//! Somebody without an account, from the internet (35-security.md 4, 6, 11; accounts.md 16, threats 5 and 13).

use blance_e2e::{Slot, Stack};
use http::Method;

use crate::cast::{raw, statuses};

/// Pages of the website that everybody can open.
const OPEN: &[&str] = &[
    "/",
    "/id/",
    "/login",
    "/signup",
    "/forgot",
    "/reset",
    "/email/undo",
    "/docs/",
    "/docs/quickstart/",
    "/privacy",
    "/terms",
    "/install.sh",
    "/install.ps1",
    "/robots.txt",
    "/sitemap.xml",
    "/llms.txt",
    "/.well-known/blance.json",
    "/nothing/here",
    "/app",
    "/assets/nothing.css",
    "/api/v1/me",
    "/api/v1/nothing",
    "/oauth/token",
    "/v1/messages",
];

/// Text that would become a form if any page forgot to escape it.
const FORM: &str = "</title><form action=/logout><img src=x onerror=alert(1)>";

#[tokio::test]
async fn security_6_every_open_address_protects_its_reader_and_tells_nothing_about_itself() {
    let stack = Stack::start().await;
    let mut visitor = stack.visitor();
    for path in OPEN {
        let got = visitor.get(path).await;
        assert!(got.status < 500, "{path}: {}", got.status);
        assert_eq!(got.header("x-content-type-options"), "nosniff", "{path}");
        assert!(got.header("strict-transport-security").starts_with("max-age="), "{path}");
        for name in ["server", "x-powered-by", "via"] {
            assert!(got.headers.get(name).is_none(), "{path} says {name}: {}", got.header(name));
        }
        if got.header("content-type").starts_with("text/html") && !got.body.is_empty() {
            let policy = got.header("content-security-policy");
            for part in [
                "default-src 'none'",
                "frame-ancestors 'none'",
                "base-uri 'none'",
                "require-trusted-types-for 'script'",
            ] {
                assert!(policy.contains(part), "{path}: {part} is not in {policy}");
            }
            assert!(
                !policy.contains("unsafe-") && !policy.contains(" *") && !policy.contains("http:"),
                "{path}: {policy}"
            );
            assert_eq!(
                got.count("script:not([src])") - got.count("script[type='application/ld+json']:not([src])"),
                0,
                "{path}"
            );
            assert_eq!(got.count("[style],[onclick],[onload],[onerror],style"), 0, "{path}");
        }
        for cookie in got.headers.get_all("set-cookie") {
            let cookie = cookie.to_str().unwrap();
            assert!(cookie.starts_with("__Host-"), "{path}: {cookie}");
            for part in ["Secure", "HttpOnly", "SameSite=", "Path=/"] {
                assert!(cookie.contains(part), "{path}: {cookie}");
            }
            assert!(!cookie.contains("Domain"), "{path}: {cookie}");
        }
    }
}

#[tokio::test]
async fn security_6_words_of_a_stranger_never_become_a_part_of_a_page() {
    let stack = Stack::start().await;
    let mut visitor = stack.visitor();
    visitor.headers.retain(|(name, _)| *name != "user-agent");
    visitor.headers.push(("user-agent", FORM.to_owned()));
    let mut said = Vec::new();
    let typed: String = url::form_urlencoded::byte_serialize(FORM.as_bytes()).collect();
    for path in [
        format!("/login?return_to={typed}"),
        format!("/login?login={typed}"),
        format!("/signup?name={typed}&email={typed}"),
        format!("/reset?t={typed}"),
        format!("/{typed}"),
        format!("/docs/{typed}"),
        format!("/docs/search?q={typed}"),
        format!("/docs/?q={typed}"),
        format!("/authorize?client_id={typed}&redirect_uri={typed}&state={typed}&device_name={typed}"),
        format!("/device?code={typed}"), // names-ok: an address that somebody could try
        format!("/api/v1/{typed}"),
        format!("/v1/{typed}"),
        format!("/assets/{typed}"),
    ] {
        let got = visitor.get(&path).await;
        assert!(got.status < 500, "{path}");
        assert!(!got.header("location").contains('<'), "{path}");
        said.push((path, got));
    }
    for (path, fields) in [
        ("/login", vec![("login", FORM), ("password", FORM)]),
        ("/signup", vec![("username", FORM), ("email", FORM), ("password", "x"), ("kind", FORM)]),
        ("/forgot", vec![("email", FORM)]),
    ] {
        visitor.get(path).await;
        said.push((path.to_owned(), visitor.send(path, &fields).await));
    }
    for (path, got) in &said {
        assert!(!got.body.contains("<form action=/logout>"), "{path}");
        if got.header("content-type").starts_with("text/html") {
            assert_eq!(got.count("form[action='/logout']") + got.count("img[onerror]"), 0, "{path}");
        } else if !got.body.is_empty() {
            assert_ne!(got.header("content-type"), "", "{path}: a browser would guess what this is");
        }
    }
}

#[tokio::test]
async fn accounts_17_nobody_is_sent_to_another_website() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    for to in [
        "//evil.example",
        "/\\evil.example",
        "https://evil.example",
        "https:evil.example",
        "/%2f%2fevil.example",
        "\\\\evil.example",
        "/\t/evil.example",
        "/%09/evil.example",
        "javascript:alert(1)",
        "/app\r\nset-cookie: a=b",
        "http://localhost@evil.example/",
        " //evil.example",
        "/app/../..//evil.example",
    ] {
        let typed: String = url::form_urlencoded::byte_serialize(to.as_bytes()).collect();
        let mut visitor = stack.visitor();
        visitor.get(&format!("/login?return_to={typed}")).await;
        let got = visitor.send("/login", &[("login", "rina"), ("password", blance_e2e::PASSWORD)]).await;
        let first = got.leads_to().to_owned();
        let base = url::Url::parse(&stack.site).unwrap();
        // As a browser reads it.
        assert_eq!(base.join(&first).unwrap().origin(), base.origin(), "{to} leads to {first}");
        assert!(got.headers.get("a").is_none());
        // The page that asks "is it you" leads on too.
        let got = visitor.get(&format!("/confirm?next={typed}")).await;
        let next = if got.status == 303 {
            got.header("location").to_owned()
        } else {
            let got = visitor.send("/confirm", &[("_proof", blance_e2e::PASSWORD)]).await;
            got.leads_to().to_owned()
        };
        assert_eq!(base.join(&next).unwrap().origin(), base.origin(), "{to} leads to {next} after confirming");
    }
    drop(rina);
}

#[tokio::test]
async fn security_11_a_request_that_two_programs_could_read_differently_gets_one_answer_and_no_page() {
    let stack = Stack::start().await;
    let [public, ops, internal] = stack.listeners(Slot::Blue);
    let site = stack.site.trim_start_matches("http://");
    let api = stack.api.trim_start_matches("http://");
    let edge = "X-Blance-Door: web\r\nX-Real-IP: 203.0.113.7\r\nCF-IPCountry: ID\r\n";
    // As it should be: this is what the cases below differ from.
    let good = raw(&public, format!("GET /login HTTP/1.1\r\nHost: {site}\r\n{edge}Connection: close\r\n\r\n")).await;
    assert_eq!(statuses(&good), [200], "{good}");

    let hidden = format!("GET /login HTTP/1.1\r\nHost: {site}\r\n{edge}\r\n");
    let length = hidden.len();
    // A second request inside the first one must never be answered.
    for (name, request) in [
        (
            "both lengths",
            format!(
                "POST /login HTTP/1.1\r\nHost: {site}\r\n{edge}Content-Length: {length}\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n{hidden}"
            ),
        ),
        (
            "two lengths",
            format!(
                "POST /login HTTP/1.1\r\nHost: {site}\r\n{edge}Content-Length: 0\r\nContent-Length: {length}\r\n\r\n{hidden}"
            ),
        ),
        ("an odd length", format!("POST /login HTTP/1.1\r\nHost: {site}\r\n{edge}Content-Length: +0\r\n\r\n{hidden}")),
        (
            "an unknown encoding",
            format!("POST /login HTTP/1.1\r\nHost: {site}\r\n{edge}Transfer-Encoding: xchunked\r\n\r\n{hidden}"),
        ),
        (
            "a space before the colon",
            format!("POST /login HTTP/1.1\r\nHost: {site}\r\n{edge}Transfer-Encoding : chunked\r\n\r\n{hidden}"),
        ),
    ] {
        let said = raw(&public, request).await;
        let all = statuses(&said);
        assert!(all.len() <= 1 || all[0] == 403 && !all[1..].contains(&200), "{name}: {all:?}\n{said}");
        assert!(!all.contains(&200), "{name}: the hidden request got a page\n{said}");
    }

    // Two hosts, a host in the first line, no host.
    for (name, request) in [
        (
            "two hosts",
            format!("GET /login HTTP/1.1\r\nHost: evil.example\r\nHost: {site}\r\n{edge}Connection: close\r\n\r\n"),
        ),
        (
            "two hosts, ours first",
            format!("GET /login HTTP/1.1\r\nHost: {site}\r\nHost: evil.example\r\n{edge}Connection: close\r\n\r\n"),
        ),
        ("no host", format!("GET /login HTTP/1.1\r\n{edge}Connection: close\r\n\r\n")),
        ("host of the other door", format!("GET /login HTTP/1.1\r\nHost: {api}\r\n{edge}Connection: close\r\n\r\n")),
        ("a user in the host", format!("GET /login HTTP/1.1\r\nHost: evil@{site}\r\n{edge}Connection: close\r\n\r\n")),
        (
            "two addresses",
            format!(
                "GET /login HTTP/1.1\r\nHost: {site}\r\nX-Blance-Door: web\r\nX-Real-IP: 1.1.1.1, 2.2.2.2\r\nConnection: close\r\n\r\n"
            ),
        ),
        (
            "no address",
            format!("GET /login HTTP/1.1\r\nHost: {site}\r\nX-Blance-Door: web\r\nConnection: close\r\n\r\n"),
        ),
    ] {
        let said = raw(&public, request).await;
        assert!(!statuses(&said).contains(&200), "{name}: {said}");
        assert!(!said.contains("evil"), "{name}: {said}");
    }
    let absolute = format!("GET http://evil.example/login HTTP/1.1\r\nHost: {site}\r\n{edge}Connection: close\r\n\r\n");
    assert!(!raw(&public, absolute).await.contains("evil.example"), "no link is made of what the request says");

    // The other two doors with bytes that are no request.
    for url in [&public, &ops, &internal] {
        for odd in [
            b"\0\0\0\0\r\n\r\n".to_vec(),
            b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".to_vec(),
            b"\x16\x03\x01\x02\x00\x01\x00\x01\xfc\x03\x03".to_vec(),
            [b"GET /".to_vec(), vec![b'a'; 70_000], b" HTTP/1.1\r\n\r\n".to_vec()].concat(),
            [b"GET / HTTP/1.1\r\n".to_vec(), b"a: b\r\n".repeat(5_000), b"\r\n".to_vec()].concat(),
        ] {
            let said = raw(url, &odd).await;
            assert!(!statuses(&said).contains(&200), "{url}: {said}");
        }
    }
    let good = raw(&public, format!("GET /login HTTP/1.1\r\nHost: {site}\r\n{edge}Connection: close\r\n\r\n")).await;
    assert_eq!(statuses(&good), [200], "the server is still there");
}

#[tokio::test]
async fn security_6_no_address_leads_out_of_the_files_that_are_meant() {
    let stack = Stack::start().await;
    let [public, ..] = stack.listeners(Slot::Blue);
    let site = stack.site.trim_start_matches("http://");
    let key = std::fs::read_to_string(stack.folder().join("core.env")).unwrap();
    let key = key.lines().find(|line| line.starts_with("CORE_MASTER_KEYS")).unwrap()[18..40].to_owned();
    for path in [
        "/assets/../core.env",
        "/assets/..%2fcore.env",
        "/assets/%2e%2e/%2e%2e/core.env",
        "/assets//etc/passwd",
        "/assets/%00",
        "/docs/../../../../etc/passwd",
        "/docs/..%5c..%5ccore.env",
        "/install.sh/../core.env",
        "/downloads/..%2f..%2fcore.env",
        "//etc/passwd",
        "/.env",
        "/.git/config",
        "/%",
        "/%ff%fe",
        "/app/keys/%2e%2e%2f%2e%2e",
    ] {
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: {site}\r\nX-Blance-Door: web\r\nX-Real-IP: 203.0.113.7\r\nConnection: close\r\n\r\n"
        );
        let said = raw(&public, request).await;
        let status = statuses(&said);
        assert!(matches!(status[..], [301 | 303 | 308 | 400 | 404]), "{path}: {status:?}");
        assert!(!said.contains(&key) && !said.contains("root:"), "{path}");
    }
}

#[tokio::test]
async fn security_4_a_callback_that_nobody_signed_changes_nothing_and_is_never_a_5xx() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let mut visitor = stack.visitor();
    visitor.sign_in(&rina).await;
    visitor.get("/app/money").await;
    let sent = visitor.send("/app/money", &[("amount", "100000"), ("method", "QRIS")]).await;
    let order = sent.leads_to().rsplit('/').next().unwrap().to_owned();
    let kept = stack.db.one::<i64>("SELECT count(*) FROM order_payloads").await;
    let deep = format!("{}{}", "[".repeat(8_000), "]".repeat(8_000));
    let paid = format!(
        r#"{{"reference":"DEV-1","merchant_ref":"{order}","total_amount":100000,"status":"PAID","is_closed_payment":1}}"#
    );
    let bodies = ["", "{}", "null", "\u{0}", &deep, &paid, "a=b&c=d", "{\"merchant_ref\":", "\"\\ud800\""];
    for provider in ["tripay", "duitku", "oxapay", "other", ""] {
        for body in bodies {
            for signature in ["", "0", &"0".repeat(64), &"f".repeat(128), "not hex"] {
                let mut stranger = stack.visitor();
                let headers = [
                    ("content-type", "application/json".to_owned()),
                    ("x-callback-event", "payment_status".to_owned()),
                    ("x-callback-signature", signature.to_owned()),
                    ("hmac", signature.to_owned()),
                ];
                let path = format!("/api/pay/webhook/{provider}");
                let got = stranger.ask(Method::POST, &path, &headers, Some(body)).await;
                // Tripay reads what is said and not the status.
                let is_no = (400..500).contains(&got.status) || got.body.contains("\"success\":false");
                assert!(is_no, "{provider} {signature}: {} {}", got.status, got.body);
                assert!(!got.body.contains('<') || got.status == 404, "{provider}");
            }
        }
    }
    assert_eq!(stack.db.one::<i64>("SELECT count(*) FROM ledger WHERE kind = 'topup' AND ref LIKE 'TU-%'").await, 0);
    assert_eq!(stack.db.one::<String>("SELECT state FROM orders").await, "pending");
    assert_eq!(stack.db.one::<i64>("SELECT count(*) FROM order_payloads").await, kept, "a stranger fills no table");
}

#[tokio::test]
async fn standards_15_1_whoever_is_refused_before_the_end_of_a_long_form_hears_why() {
    let stack = Stack::start().await;
    let long = "a=".to_owned() + &"x".repeat(1_900_000);
    for (path, wanted) in [
        ("/api/pay/webhook/other", 404),
        ("/app/build/try/stream", 413),
        ("/app/keys/new", 413),
        ("/api/v1/keys", 401),
        ("/nothing/here", 404),
        ("/login", 413),
    ] {
        for _ in 0..12 {
            let got = stack.visitor().post(path, &long).await;
            assert_ne!(got.header("x-from"), "edge", "{path}: the answer of the server was lost");
            assert_eq!(got.status, wanted, "{path}: {}", got.words());
        }
    }
}
