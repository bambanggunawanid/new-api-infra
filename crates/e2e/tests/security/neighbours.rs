//! A program in another container of this machine, taken over by somebody (accounts.md 16, threats 8 and 13): it reaches the
//! listeners themselves and writes any header.

use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

use blance_e2e::{Plan, Slot, Stack};
use http::Method;
use tokio::net::TcpStream;

use crate::cast::{BOT, http, owner_of_everything};

/// What the real neighbours write, and what an attacker would add to it.
const FORGED: &[(&str, &str)] = &[
    ("x-blance-door", "web"),
    ("x-real-ip", "127.0.0.1"),
    ("x-forwarded-for", "127.0.0.1"),
    ("forwarded", "for=127.0.0.1"),
    ("cf-connecting-ip", "127.0.0.1"),
    ("cf-ipcountry", "ID"),
    ("tailscale-user-login", "owner@example.com"),
    ("tailscale-user-name", "Owner"),
    ("x-blance-telegram-user", "77"),
];

#[tokio::test]
async fn e30_the_door_of_the_bot_opens_for_its_password_only() {
    let stack = Stack::start().await;
    let rina = owner_of_everything(&stack, "rina", 77).await;
    let [_, _, internal] = stack.listeners(Slot::Blue);
    let almost = [
        String::new(),
        BOT[..BOT.len() - 1].to_owned(),
        format!("{BOT}x"),
        BOT.to_uppercase(),
        rina.key_secret.clone(),
        rina.token_secret.clone(),
        rina.device_token.clone(),
    ];
    let before = crate::cast::everything_of(&stack, &rina.person).await;
    for route in blance_api::bot::routes() {
        let path = route.path.replace("{person}", "77").replace("{id}", &rina.key);
        for password in &almost {
            let request = http().request(route.method.clone(), format!("{internal}{path}")).bearer_auth(password);
            let request = FORGED.iter().fold(request, |request, (name, value)| request.header(*name, *value));
            let answer = request.body(r#"{"code":"x"}"#).send().await.unwrap();
            assert_eq!(answer.status(), 401, "{} {path} with {password}", route.method);
            let said = answer.text().await.unwrap();
            assert!(!said.contains("rina"), "{path}: {said}");
        }
    }
    // No other address there says anything without the password either, not even that it does not exist.
    for path in ["/", "/metrics", "/readyz", "/healthz", "/internal", "/app", "/customers", "/v1/messages/count_tokens"]
    {
        let status = http().get(format!("{internal}{path}")).send().await.unwrap().status().as_u16();
        assert!(status == 401 || status == 404, "{path}: {status}");
    }
    crate::cast::is_unchanged(&before, &crate::cast::everything_of(&stack, &rina.person).await);
    // The password of the bot is none at the other doors.
    for url in [format!("{}/api/v1/me", stack.site), format!("{}/v1/models", stack.api)] {
        assert_eq!(crate::cast::call(Method::GET, &url, BOT, None).await.status, 401, "{url}");
    }
}

#[tokio::test]
async fn security_11_what_a_customer_writes_about_themself_is_not_believed() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    // Through the edge, with headers that only the edge may write.
    let mut visitor = stack.visitor();
    let forged = FORGED.iter().filter(|(name, _)| *name != "x-blance-door");
    visitor.headers.extend(forged.map(|(name, value)| (*name, (*value).to_owned())));
    visitor.headers.push(("x-blance-door", "api".to_owned()));
    visitor.sign_in(&rina).await;
    let seen = stack.db.one::<String>("SELECT ip || ' ' || country FROM sessions").await;
    assert_eq!(seen, "203.0.113.7 ID");
    // And should the edge ever let one through: the server takes the address from one header only. A key that works from one
    // address does not work from another that says it is there.
    let [public, ..] = stack.listeners(Slot::Blue);
    let mut owner = stack.visitor();
    owner.sign_in(&rina).await;
    owner.get("/app/keys/new").await;
    let fields = [("name", "office"), ("cap", "25000"), ("addresses", "198.51.100.8")];
    let made = owner.send("/app/keys/new", &fields).await;
    let secret = owner.get(made.leads_to()).await.text("#secret-text");
    let ask = async |from: &str, forged: &[&str]| {
        let request = http().post(format!("{public}/v1/messages")).bearer_auth(&secret);
        let request = request.header("host", stack.api.trim_start_matches("http://"));
        let request = request.header("x-blance-door", "api").header("x-real-ip", from).header("cf-ipcountry", "ID");
        let request = forged.iter().fold(request, |request, name| request.header(*name, "198.51.100.8"));
        let request = request.header("content-type", "application/json");
        request.body(crate::cast::question("Hi").to_string()).send().await.unwrap().status().as_u16()
    };
    let names = [
        "x-forwarded-for",
        "cf-connecting-ip",
        "true-client-ip",
        "x-client-ip",
        "client-ip",
        "x-original-forwarded-for",
    ];
    assert_eq!(ask("198.51.100.8", &[]).await, 200);
    assert_eq!(ask("203.0.113.66", &[]).await, 403);
    for name in names {
        assert_eq!(ask("203.0.113.66", &[name]).await, 403, "{name}");
    }
    assert_eq!(ask("203.0.113.66", &names).await, 403);
    // A linked person is one who writes to the bot, not a header at the door of customers.
    let key = stack.db.key(&rina.buyer).await;
    let asked = http().get(format!("{}/v1/models", stack.api)).header("x-blance-telegram-user", "77").send().await;
    assert_eq!(asked.unwrap().status(), 401);
    let asked = http().get(format!("{}/v1/models", stack.api)).bearer_auth(key.secret.expose());
    assert_eq!(asked.header("x-blance-telegram-user", "77").send().await.unwrap().status(), 200);
}

#[tokio::test]
async fn security_11_connections_of_a_neighbour_that_say_nothing_do_not_stop_the_edge() {
    let stack = Plan::default().start().await;
    let [public, ops, internal] = stack.listeners(Slot::Blue);
    let mut open = Vec::new();
    for url in [&public, &ops, &internal] {
        for number in 0..300_u16 {
            let socket = tokio::net::TcpSocket::new_v4().unwrap();
            let own = Ipv4Addr::new(127, 0, 1, u8::try_from(number % 200).unwrap() + 1);
            socket.bind((IpAddr::from(own), 0).into()).unwrap();
            let to = url.trim_start_matches("http://").parse().unwrap();
            let asked: Result<TcpStream, _> = socket.connect(to).await;
            open.extend(asked);
        }
    }
    assert!(open.len() > 800, "{}", open.len());
    let mut visitor = stack.visitor();
    let got = tokio::time::timeout(Duration::from_secs(5), visitor.get("/login")).await.unwrap();
    assert_eq!(got.status, 200);
    assert_eq!(stack.ops_visitor().get("/login").await.status, 200);
}
