use std::net::SocketAddr;
use std::time::Duration;

use axum::Router;
use axum::extract::ConnectInfo;
use axum::routing::{get, post};
use blance_testkit::{
    Answer, End, Gate, MockBreachList, MockModel, MockTurnstile, TestCa, eventually, plain_client, serve,
};
use http::Version;

use crate::SOON;

#[tokio::test]
async fn a_router_is_served_on_a_free_port_and_the_port_closes() {
    let app = Router::new()
        .route("/", get(|ConnectInfo(peer): ConnectInfo<SocketAddr>| async move { peer.ip().to_string() }))
        .route("/echo", post(|body: String| async move { body }));
    let (one, two) = (serve(app.clone()).await, serve(app).await);
    assert_ne!(one.port(), two.port());
    let client = plain_client();
    assert_eq!(client.get(one.url()).send().await.unwrap().text().await.unwrap(), "127.0.0.1");
    let echo = client.post(format!("{}/echo", two.url())).body("halo").send().await.unwrap();
    assert_eq!(echo.text().await.unwrap(), "halo");

    one.shut_down().await;
    assert!(std::net::TcpStream::connect(one.addr()).is_err());
    let addr = two.addr();
    drop(two);
    eventually(SOON, async || std::net::TcpStream::connect(addr).is_err()).await;
}

#[tokio::test]
async fn it_remembers_every_byte_that_arrived() {
    let breach = MockBreachList::start().await;
    let url = format!("{}/range/5BAA6?a=1&b=%20x", breach.url());
    let sent = plain_client().get(&url).header("Add-Padding", "true").header("x-two", "1").header("x-two", "2");
    sent.send().await.unwrap();
    let call = breach.last();
    assert_eq!((call.number, call.connection, call.method.as_str()), (0, 0, "GET"));
    assert_eq!((call.path.as_str(), call.query.as_str()), ("/range/5BAA6", "a=1&b=%20x"));
    assert_eq!(call.query_value("b").as_deref(), Some(" x"));
    assert_eq!(call.header("x-two").as_deref(), Some("1, 2"));
    assert_eq!((call.header("nothing"), call.status()), (None, Some(200)));
    assert_eq!(call.ended().await, End::Complete);
    assert!(call.bytes_sent() > 20_000 && call.ended_at().unwrap() >= call.at);
    assert!(!format!("{call:?}").contains("x-two"), "headers are not printed");

    let turnstile = MockTurnstile::start().await;
    let form = [("secret", "a&b"), ("response", "ü")];
    let check = format!("{}/turnstile/v0/siteverify", turnstile.url());
    plain_client().post(check).form(&form).send().await.unwrap();
    let call = turnstile.wait_for(1).await;
    assert_eq!(call.body.as_ref(), b"secret=a%26b&response=%C3%BC");
    assert_eq!(call.form(), form.map(|(key, value)| (key.to_owned(), value.to_owned())));
    turnstile.forget();
    assert!(turnstile.seen().is_empty());
}

#[tokio::test]
async fn tls_offers_http2_and_only_a_client_that_knows_the_test_authority_gets_in() {
    let model = MockModel::builder().tls().start().await;
    let hello = format!("{}/api/hello", model.url());
    let answer = plain_client().head(&hello).send().await.unwrap();
    assert_eq!((answer.version(), answer.status().as_u16()), (Version::HTTP_2, 200));
    assert_eq!(model.last().version, Version::HTTP_2);
    assert_eq!(model.last().ended().await, End::Complete);
    // A client with the public root certificates refuses.
    let stranger = reqwest::Client::builder().no_proxy().tls_certs_only([]).build().unwrap();
    assert!(stranger.head(&hello).send().await.unwrap_err().is_connect());
    assert_eq!(model.seen().len(), 1);
    assert!(TestCa::shared().pem().starts_with("-----BEGIN CERTIFICATE-----"));

    let old = MockModel::builder().tls_http1().start().await;
    let answer = plain_client().head(format!("{}/api/hello", old.url())).send().await.unwrap();
    assert_eq!(answer.version(), Version::HTTP_11);
}

#[tokio::test]
async fn plain_http2_works_for_clients_that_start_with_it() {
    let model = MockModel::start().await;
    let client = reqwest::Client::builder().no_proxy().http2_prior_knowledge().build().unwrap();
    let hello = format!("{}/api/hello", model.url());
    for _ in 0..3 {
        client.get(&hello).send().await.unwrap();
    }
    assert_eq!(model.last().version, Version::HTTP_2);
    assert_eq!(model.connections_opened(), 1);
}

#[tokio::test]
async fn connections_are_counted_closed_when_idle_and_cut_on_demand() {
    for tls in [false, true] {
        let builder = if tls { MockModel::builder().tls() } else { MockModel::builder() };
        let model = builder.start().await;
        let (client, hello) = (plain_client(), format!("{}/api/hello", model.url()));
        client.head(&hello).send().await.unwrap();
        client.head(&hello).send().await.unwrap();
        assert_eq!((model.connections_opened(), model.connections_open()), (1, 1));
        model.close_idle();
        model.wait_for_connections(0).await;
        client.head(&hello).send().await.unwrap();
        assert_eq!(model.connections_opened(), 2);
        model.cut_connections();
        model.wait_for_connections(0).await;
        model.refuse_connections(true);
        assert!(client.head(&hello).send().await.is_err());
        model.refuse_connections(false);
        assert!(client.head(&hello).send().await.is_ok());
    }
}

#[tokio::test]
async fn an_idle_connection_is_closed_after_its_time_but_never_a_busy_one() {
    let model = MockModel::builder().idle_close(Duration::from_millis(60)).start().await;
    let (gate, client) = (Gate::new(), plain_client());
    model.next(Answer::text("slow").status_at(&gate));
    let ask = client
        .post(format!("{}/v1/embeddings", model.url()))
        .bearer_auth(model.key())
        .json(&serde_json::json!({"model": "m", "input": "x"}))
        .send();
    let ask = tokio::spawn(ask);
    gate.reached().await;
    // Longer than the idle time, with a request running.
    assert!(tokio::time::timeout(Duration::from_millis(200), model.wait_for_connections(0)).await.is_err());
    gate.open();
    assert_eq!(ask.await.unwrap().unwrap().status(), 200);
    model.wait_for_connections(0).await;
}

#[tokio::test]
async fn it_sees_when_the_client_leaves() {
    for tls in [false, true] {
        let builder = if tls { MockModel::builder().tls() } else { MockModel::builder() };
        let model = builder.start().await;
        let body = serde_json::json!({"model": "m", "max_tokens": 9, "stream": true, "messages": [{"role": "user", "content": "x"}]});
        let ask = || {
            let client = plain_client();
            let post = client.post(format!("{}/v1/messages", model.url())).bearer_auth(model.key());
            post.header("anthropic-version", "2023-06-01").json(&body).send()
        };
        // Before the status.
        model.next(Answer::hang());
        let waiting = tokio::spawn(ask());
        let call = model.wait_for(1).await;
        assert_eq!(call.end(), End::Running);
        waiting.abort();
        assert_eq!(call.ended().await, End::ClientLeft);
        assert_eq!(call.status(), None);
        // In the middle of the answer.
        model.next(Answer::text("one two three").hang_after(3));
        let mut answer = ask().await.unwrap();
        answer.chunk().await.unwrap().unwrap();
        let call = model.wait_for(2).await;
        drop(answer);
        assert_eq!(call.ended().await, End::ClientLeft);
        assert_eq!(call.status(), Some(200));
    }
}
