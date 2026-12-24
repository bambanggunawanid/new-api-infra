//! Addresses and forms that nobody of ours has made: ids of other people, forms from elsewhere, odd queries.

use std::time::Duration;

use axum::http::Method;
use blance_money::Micros;

use crate::stage::{Agent, PASSWORD, Stage};

const FORM: (&str, &str) = ("content-type", "application/x-www-form-urlencoded");

/// Everything about keys that a stranger's form could change.
const STATE: &str = "SELECT (SELECT group_concat(name || state || version || cap) FROM api_keys) || ':'
    || (SELECT count(*) FROM signals) || ':' || (SELECT count(*) FROM security_events)";

async fn token(agent: &mut Agent) -> String {
    agent.get("/app").await.attr("[name=_csrf]", "value").unwrap()
}

#[tokio::test]
async fn nothing_of_somebody_else_is_shown_or_changed_by_its_id() {
    let stage = Stage::with_sample().await;
    let sample = stage.sample.as_ref().unwrap();
    let budi = stage.customer("budi").await;
    stage.db.credit(budi.user, Micros::rupiah(50_000)).await;
    let own = stage.db.key(&budi).await;
    let mut agent = stage.agent_of("budi").await;
    let running = "req_wRBL3VyVWyQLpk9R".to_owned();
    let refused: String = stage.db.one("SELECT last_request FROM refusals ORDER BY last_at DESC LIMIT 1").await;
    let mut paths = vec![format!("/app/find?q={}", sample.waiting)];
    for key in [&sample.batch, &sample.production] {
        let (id, secret) = (key.id, key.secret.expose());
        paths.extend(
            ["?days=30", "/edit", "/raise", "/pause", "/delete", "/resume", "/reveal"]
                .map(|page| format!("/app/keys/{id}{page}")),
        );
        paths.extend([format!("/app/keys?key={id}"), format!("/app/requests?key={id}&days=all")]);
        paths.extend([
            format!("/app/find?q=pause+{id}"),
            format!("/app/find?q={secret}"),
            format!("/app/keys?q={secret}"),
        ]);
    }
    for id in [&running, &refused] {
        paths.extend([format!("/app/requests/{id}"), format!("/app/requests?open={id}"), format!("/app/find?q={id}")]);
        paths.push(format!("/app/requests?days=all&cursor=1798020000000~{id}"));
    }
    for path in &paths {
        let got = agent.get(path).await;
        assert!(matches!(got.status, 200 | 303 | 404), "{path}: {}", got.status);
        let words = got.body.replace('\u{a0}', " ");
        for theirs in ["batch-import", "staging", "production-backend", "Rp 202.268"] {
            assert!(!words.contains(theirs), "{path} shows {theirs}");
        }
    }
    let token = token(&mut agent).await;
    let before: String = stage.db.one(STATE).await;
    let fields = "cap=own&own=900000&version=1&name=x&period=total&models_are=all";
    for act in ["edit", "raise", "pause", "resume", "reveal", "stop", "delete"] {
        let path = format!("/app/keys/{}/{act}", sample.batch.id);
        assert_eq!(agent.post(&path, &format!("_csrf={token}&{fields}")).await.status, 404, "{act}");
    }
    let got = agent.post(&format!("/app/requests/{running}/stop"), &format!("_csrf={token}")).await;
    assert_eq!((got.status, stage.db.one::<String>(STATE).await), (404, before));
    // Ids inside a form of one's own are not looked at.
    let body = format!("_csrf={token}&{fields}&id={0}&key={0}&user_id=1", sample.batch.id);
    agent.post(&format!("/app/keys/{}/raise", own.id), &body).await;
    let sql = format!("SELECT cap / 1000000 FROM api_keys WHERE id = {}", sample.batch.row.0);
    assert_eq!(stage.db.one::<i64>(sql).await, 48_900);
}

#[tokio::test]
async fn a_form_counts_only_from_our_own_page_and_with_its_own_token() {
    let stage = Stage::open().await;
    let budi = stage.customer("budi").await;
    stage.customer("evil").await;
    let key = stage.db.key(&budi).await;
    let (mut agent, mut evil) = (stage.agent_of("budi").await, stage.agent_of("evil").await);
    let (own, foreign) = (token(&mut agent).await, token(&mut evil).await);
    let acts = ["edit", "raise", "pause", "resume", "reveal", "stop", "delete"];
    let mut paths: Vec<String> = acts.iter().map(|act| format!("/app/keys/{}/{act}", key.id)).collect();
    paths.push("/app/keys/new".to_owned());
    let before: String = stage.db.one(STATE).await;
    let body = |token: &str| format!("_csrf={token}&name=x&cap=own&own=90000&version=1&period=total&models_are=all");
    let (ours, same) = (("origin", stage.url.as_str()), ("sec-fetch-site", "same-origin"));
    for path in &paths {
        let cases = [
            ("no token", vec![FORM, ours, same], body("")),
            ("a foreign token", vec![FORM, ours, same], body(&foreign)),
            ("two tokens", vec![FORM, ours, same], format!("_csrf={own}&{}", body(&foreign))),
            ("another origin", vec![FORM, ("origin", "https://evil.test")], body(&own)),
            ("no origin", vec![FORM, ("origin", "null"), same], body(&own)),
            ("another site", vec![FORM, ours, ("sec-fetch-site", "cross-site")], body(&own)),
            ("a neighbour", vec![FORM, ("sec-fetch-site", "same-site")], body(&own)),
            ("nothing about its source", vec![FORM], body(&own)),
            ("plain text", vec![("content-type", "text/plain"), ours, same], body(&own)),
        ];
        for (name, headers, body) in cases {
            let headers: Vec<_> = headers.into_iter().map(|(name, value)| (name, value.to_owned())).collect();
            assert_eq!(agent.ask(Method::POST, path, &headers, Some(&body)).await.status, 403, "{path}: {name}");
        }
    }
    assert_eq!(stage.db.one::<String>(STATE).await, before);
}

#[tokio::test]
async fn a_form_leads_back_only_to_a_page_of_the_console() {
    let stage = Stage::open().await;
    let budi = stage.customer("budi").await;
    let key = stage.db.key(&budi).await;
    let mut agent = stage.agent_of("budi").await;
    let (token, own, site) = (token(&mut agent).await, format!("/app/keys/{}", key.id), &stage.url);
    for (from, to) in [
        (format!("{site}/app/keys?key="), "/app/keys?key="),
        (format!("{site}.evil.test/app/x"), own.as_str()),
        (format!("{site}//evil.test/app/"), &own),
        (format!("{site}/app/\\evil"), &own),
        ("https://evil.test/app/keys".to_owned(), &own),
        (format!("{site}/application"), &own),
        (format!("{site}@evil.test/app/"), &own),
    ] {
        let headers = [(FORM.0, FORM.1.to_owned()), ("origin", site.clone()), ("referer", from.clone())];
        let headers: Vec<_> = headers.into_iter().chain([("sec-fetch-site", "same-origin".to_owned())]).collect();
        let got = agent.ask(Method::POST, &format!("{own}/pause"), &headers, Some(&format!("_csrf={token}"))).await;
        assert_eq!(got.leads_to(), to, "{from}");
    }
}

#[tokio::test]
async fn an_old_or_odd_address_still_shows_its_page() {
    let stage = Stage::with_sample().await;
    let mut agent = stage.agent_of("rina").await;
    let long = "x".repeat(5_000);
    let most = i64::MAX;
    for path in [
        "/app?table=1&table=1".to_owned(),
        "/app/keys?q=a&q=b".to_owned(),
        "/app/requests?days=30&days=7".to_owned(),
        "/app/find?q=a&q=b".to_owned(),
        "/app/keys?q=%FF%FE&cursor=-3&state=burnt&key=%00".to_owned(),
        format!("/app/keys?q={long}&cursor={most}"),
        "/app/requests?from=0001-01-01&to=9999-12-31".to_owned(),
        "/app/requests?day=9999-12-31".to_owned(),
        "/app/requests?day=-001-01-01".to_owned(),
        "/app/requests?from=2026-12-25&to=2026-12-01".to_owned(),
        format!("/app/requests?cursor={most}~a"),
        "/app/requests?cursor=0~&open=req_&key=key_&model=%3Cb%3E&cause=%27%22".to_owned(),
        format!("/app/find?q={long}"),
        "/app/keys/new?name=%00&cap=-5&period=year".to_owned(),
        // The live updates take only a time that has been.
        "/app/live?from=1&from=2".to_owned(),
        format!("/app/live?from={}", i64::MIN),
        format!("/app/live?view=whole&from={most}"),
    ] {
        assert_eq!(agent.get(&path).await.status, 200, "{}", &path[..path.len().min(80)]);
    }
    for number in [i64::MIN, -1, most] {
        let mut agent = stage.agent_of("rina").await;
        agent.headers.push(("last-event-id", number.to_string()));
        assert_eq!(agent.get("/app/live").await.status, 200, "{number}");
    }
}

#[tokio::test]
async fn security_6_every_wider_limit_asks_who_it_is_and_no_narrower_one_does() {
    let stage = Stage::open().await;
    let budi = stage.customer("budi").await;
    let provider = stage.db.provider("Example", "https://ai.example.com", "secret").await;
    stage.db.model("example-large", provider).await;
    stage.db.model("example-small", provider).await;
    let key = stage.db.key(&budi).await;
    let mut agent = stage.agent_of("budi").await;
    let edit = format!("/app/keys/{}/edit", key.id);
    agent.get(&edit).await;
    let limits = [
        ("models_are", "some"),
        ("models", "example-large"),
        ("addresses", "203.0.113.7\n10.0.0.0/8"),
        ("expires", "2027-01-31"),
    ];
    assert_eq!(agent.send(&edit, &limits).await.status, 303);
    stage.db.later(Duration::from_secs(13 * 3_600));
    for (name, value, asks) in [
        ("cap", "9.000.000", true),
        ("cap", "Rp 9.000.000,00", true),
        ("period", "day", true),
        ("models_are", "all", true),
        ("models", "example-small", true),
        ("addresses", "", true),
        ("addresses", "203.0.113.0/24\n10.0.0.0/8", true),
        ("expires", "2027-02-28", true),
        ("expires", "", true),
        ("name", "b", false),
        ("cap", "10.000", false),
        ("addresses", "10.0.0.0/16", false),
        ("expires", "2027-01-30", false),
    ] {
        agent.get(&edit).await;
        let before: i64 = stage.db.one("SELECT version FROM api_keys").await;
        let got = agent.send(&edit, &[(name, value)]).await;
        let is_changed = stage.db.one::<i64>("SELECT version FROM api_keys").await != before;
        let expected = if asks { (422, 1, false) } else { (303, 0, true) };
        assert_eq!((got.status, got.count("#_proof"), is_changed), expected, "{name}: {value:?}");
    }
    // What was typed waits for the password.
    agent.get(&edit).await;
    agent.send(&edit, &[("cap", "77.000")]).await;
    let page = agent.send(&edit, &[("_proof", "wrong")]).await;
    assert_eq!((page.status, page.attr("#cap", "value").as_deref()), (422, Some("77.000")));
    assert_eq!(agent.send(&edit, &[("_proof", PASSWORD)]).await.status, 303);
    assert_eq!(stage.db.one::<i64>("SELECT cap / 1000000 FROM api_keys").await, 77_000);
}

#[tokio::test]
async fn an_account_that_is_put_on_hold_is_signed_out_and_no_open_form_of_it_counts() {
    let stage = Stage::open().await;
    let budi = stage.customer("budi").await;
    let key = stage.db.key(&budi).await;
    let mut agent = stage.agent_of("budi").await;
    let token = token(&mut agent).await;
    let before: String = stage.db.one("SELECT state || version || cap FROM api_keys").await;
    stage.db.sql("UPDATE users SET state = 'frozen', on_hold = 'x'").await;
    let fields = "cap=own&own=450000&version=1&name=x&period=total&models_are=all";
    for act in ["raise", "edit", "pause", "resume", "reveal", "stop", "delete"] {
        let got = agent.clone().post(&format!("/app/keys/{}/{act}", key.id), &format!("_csrf={token}&{fields}")).await;
        assert!(matches!(got.status, 303 | 403) && !got.header("location").starts_with("/app/keys"), "{act}");
    }
    assert!(agent.get("/app").await.leads_to().starts_with("/login"));
    assert_eq!(stage.db.one::<String>("SELECT state || version || cap FROM api_keys").await, before);
}
