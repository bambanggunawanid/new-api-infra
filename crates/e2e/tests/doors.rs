//! E30: who may knock where. The three listeners, the two hosts of the public one, and the tokens of every form.
#![allow(clippy::unwrap_used, clippy::expect_used, reason = "a test ends with the reason")]

use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;

use blance_common::{Dev, Id, Key, Req, Tgl, Tok};
use blance_e2e::{Plan, Slot, Stack};
use http::Method;

/// Every address of the operators' console, as its crate gives them out, and two that only this machine may ask. What the
/// website has too, such as the sign-in, is left out.
fn operators() -> Vec<String> {
    fn read(folder: &Path, out: &mut String) {
        for entry in std::fs::read_dir(folder).unwrap().flatten() {
            if entry.path().is_dir() {
                read(&entry.path(), out);
            } else {
                *out += &std::fs::read_to_string(entry.path()).unwrap();
            }
        }
    }
    let mut code = String::new();
    read(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../ops/src"), &mut code);
    let named = |part: &str| if part.starts_with('{') { "1".to_owned() } else { part.to_owned() };
    let both = ["/", "/login", "/login/code", "/logout", "/favicon.svg", "/apple-touch-icon.png", "/assets/1"];
    let paths = code.split(".route(\"").skip(1).map(|part| part.split('"').next().unwrap());
    let paths = paths.map(|path| path.split('/').map(named).collect::<Vec<_>>().join("/"));
    let mut paths: Vec<String> = paths.filter(|path| !both.contains(&path.as_str())).collect();
    paths.extend(["/metrics".to_owned(), "/readyz".to_owned()]);
    assert!(paths.len() > 80, "{paths:?}");
    paths
}

fn client_from(last: u8) -> reqwest::Client {
    let builder = reqwest::Client::builder().tls_certs_only([]).no_proxy().redirect(reqwest::redirect::Policy::none());
    builder.local_address(IpAddr::from(Ipv4Addr::new(127, 0, 0, last))).build().unwrap()
}

/// The address with a number that has the right form and belongs to nobody.
fn of_somebody_else(path: &str) -> String {
    let is_below = |start: &str| path.starts_with(start);
    let id = match path {
        _ if is_below("/app/keys/") => Id::<Key>::random().to_string(),
        _ if is_below("/app/requests/") => Id::<Req>::random().to_string(),
        _ if is_below("/app/account/devices/") => Id::<Dev>::random().to_string(),
        _ if is_below("/app/account/tokens/") => Id::<Tok>::random().to_string(),
        _ if is_below("/app/account/telegram/") => Id::<Tgl>::random().to_string(),
        _ => "4f0c2a91b3".to_owned(),
    };
    path.replace("{id}", &id).replace("{order}", "TU-20261223-ABCDEF")
}

/// Who the request says it is for, as a proxy writes it.
async fn knock(client: &reqwest::Client, url: &str, host: &str, door: Option<&str>) -> (u16, String) {
    let request = client.get(url).header("host", host).header("x-real-ip", "198.51.100.9");
    // What the proxy of the private network writes. Whoever is inside the machine can write it too.
    let request = request.header("x-forwarded-for", "100.64.0.9").header("tailscale-user-login", "owner@example.com");
    let request = door.into_iter().fold(request, |request, door| request.header("x-blance-door", door));
    let answer = request.send().await.unwrap();
    (answer.status().as_u16(), answer.text().await.unwrap())
}

/// PAR-309, PAR-310
#[tokio::test]
async fn e30_no_address_of_the_operators_exists_at_another_door() {
    let stack = Stack::start().await;
    let mut visitor = stack.visitor();
    visitor.sign_in(&stack.customer("rina").await).await;
    let client = client_from(1);
    let [_, _, internal] = stack.listeners(Slot::Blue);
    for path in &operators() {
        assert_eq!(visitor.get(path).await.status, 404, "{path} on the website");
        assert_eq!(client.get(format!("{}{path}", stack.api)).send().await.unwrap().status(), 404, "{path} on the API");
        assert_eq!(
            client.get(format!("{internal}{path}")).send().await.unwrap().status(),
            404,
            "{path} at the bot's door"
        );
    }
    // And the other way round: nothing of the customers stands at the operators' door, nor through its proxy what only this
    // machine may ask.
    let mut operator = stack.ops_visitor();
    for path in ["/v1/models", "/app", "/signup", "/api/v1/me", "/docs/", "/api/pay/webhook/tripay"] {
        // Whoever is not signed in there is sent to the sign-in for every address, and learns nothing.
        let got = operator.get(path).await;
        let to = got.header("location");
        assert!(got.status == 404 || (got.status == 303 && to.starts_with("/login")), "{path}: {} {to}", got.status);
    }
}

/// PAR-311, PAR-316
#[tokio::test]
async fn security_11_only_the_fixed_neighbours_are_heard_and_what_strangers_say_counts_nothing() {
    // The proxies of this server are at other addresses than the test.
    let stack = Plan::default().prepare().await;
    let proxies = [("BLANCE_TRUSTED_PROXY", "127.0.0.20"), ("BLANCE_OPS_PROXY", "127.0.0.60")];
    stack.start_behind(Slot::Blue, &proxies).await;
    let [public, ops, _] = stack.listeners(Slot::Blue);
    let host = |url: &str| url.trim_start_matches("http://").to_owned();
    let (web, api, console) = (host(&stack.site), host(&stack.api), host(&stack.ops));
    let (edge, ops_proxy, stranger) = (client_from(20), client_from(60), client_from(99));

    let login = format!("{public}/login");
    assert_eq!(knock(&edge, &login, &web, Some("web")).await.0, 200);
    assert_eq!(knock(&edge, &format!("{public}/v1/models"), &api, Some("api")).await.0, 401);
    for (who, client) in [("a stranger", &stranger), ("the other proxy", &ops_proxy)] {
        assert_eq!(knock(client, &login, &web, Some("web")).await.0, 421, "{who}");
    }
    // The host must be the one of the door that the edge names.
    for (host, door) in
        [("evil.example", Some("web")), (api.as_str(), Some("web")), (web.as_str(), Some("api")), ("", Some("web"))]
    {
        assert_eq!(knock(&edge, &login, host, door).await.0, 421, "{host} {door:?}");
    }
    // Whoever asks from outside whether somebody is there learns only that.
    assert_eq!(knock(&stranger, &format!("{public}/healthz"), "x", None).await, (200, "ok".to_owned()));

    // The operators' door: only its own proxy, and what is meant for this machine does not exist there.
    // The very same request, from its proxy and from others: only where it comes from makes the difference.
    assert_eq!(knock(&ops_proxy, &format!("{ops}/"), &console, None).await.0, 303, "to the sign-in");
    assert_eq!(knock(&stranger, &format!("{ops}/"), &console, None).await.0, 403);
    assert_eq!(knock(&edge, &format!("{ops}/"), &console, None).await.0, 403);
    assert_eq!(knock(&ops_proxy, &format!("{ops}/"), "evil.example", None).await.0, 421);
    for path in ["/readyz", "/metrics", "/healthz"] {
        assert_eq!(knock(&ops_proxy, &format!("{ops}{path}"), &console, None).await.0, 404, "{path}");
        assert_eq!(knock(&stranger, &format!("{ops}{path}"), &console, None).await.0, 403, "{path}");
    }
    let from_inside = client_from(1);
    assert_eq!(knock(&from_inside, &format!("{ops}/readyz"), "x", None).await.0, 200);
    assert_eq!(knock(&from_inside, &format!("{ops}/metrics"), "x", None).await.0, 200);
}

#[tokio::test]
async fn e30_no_form_is_taken_without_its_token_or_from_another_website() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let mut visitor = stack.visitor();
    visitor.sign_in(&rina).await;
    assert_eq!(visitor.get("/device").await.status, 200);
    let token = visitor.token();
    let pages = blance_web::pages();
    let posts: Vec<&str> =
        pages.list().iter().filter(|(method, _)| method == Method::POST).map(|(_, path)| *path).collect();
    assert!(posts.len() > 10);
    for path in posts {
        let address = of_somebody_else(path);
        let mut without = visitor.clone().post(&address, "_once=12345678901").await;
        if without.status == 303 {
            // Pages for people without an account send this one away before they look at anything.
            without = stack.visitor().post(&address, "_once=12345678901").await;
        }
        assert_eq!(without.status, 403, "{path} without a token: {}", without.words());
        let kind = ("content-type", "application/x-www-form-urlencoded".to_owned());
        let foreign =
            [("origin", "https://evil.example".to_owned()), ("sec-fetch-site", "cross-site".to_owned()), kind];
        let body = format!("_csrf={token}&_once=12345678901");
        let mut from_elsewhere = visitor.clone().ask(Method::POST, &address, &foreign, Some(&body)).await;
        if from_elsewhere.status == 303 {
            from_elsewhere = stack.visitor().ask(Method::POST, &address, &foreign, Some(&body)).await;
        }
        assert_eq!(from_elsewhere.status, 403, "{path} from another website");
    }
}

#[tokio::test]
async fn e30_no_token_opens_a_door_that_is_not_its_own() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let key = stack.db.key(&rina.buyer).await;
    let mut visitor = stack.visitor();
    visitor.sign_in(&rina).await;
    let client = client_from(1);
    let [_, _, internal] = stack.listeners(Slot::Blue);
    let bearer =
        async |url: String, token: &str| client.get(url).bearer_auth(token).send().await.unwrap().status().as_u16();
    let models = format!("{}/v1/models", stack.api);
    assert_eq!(bearer(models.clone(), key.secret.expose()).await, 200);
    // Tokens of programs and the password of the bot are no keys for models, and a key is no password.
    for wrong in ["blc_at_7Kq2mZx9PbLw4NsT", "blc_pt_7Kq2mZx9PbLw4NsT", "a-password-for-the-bot-of-these-tests"] {
        assert_eq!(bearer(models.clone(), wrong).await, 401, "{wrong}");
    }
    assert_eq!(bearer(format!("{internal}/internal/ready"), key.secret.expose()).await, 401);
    // And the other way round: the account API takes only tokens of programs, the bot's door only its password.
    let me = format!("{}/api/v1/me", stack.site);
    let token = stack.personal_token(&rina).await;
    assert_eq!(bearer(me.clone(), &token).await, 200);
    assert_eq!(bearer(me.clone(), key.secret.expose()).await, 401);
    assert_eq!(bearer(models.clone(), &token).await, 401);
    assert_eq!(bearer(format!("{internal}/internal/ready"), &token).await, 401);
    assert_eq!(bearer(format!("{internal}/internal/ready"), "a-password-for-the-bot-of-these-tests").await, 200);
    assert_eq!(visitor.get("/api/v1/me").await.status, 401, "a cookie is no token");
    // The cookie of the website is not even looked at by the API.
    let cookies: Vec<String> = visitor.cookies.iter().map(|(name, value)| format!("{name}={value}")).collect();
    let answer = client.get(&models).header("cookie", cookies.join("; ")).send().await.unwrap();
    assert_eq!(answer.status(), 401);
    // A key in the website's address book opens nothing there.
    let page = client.get(format!("{}/device", stack.site)).bearer_auth(key.secret.expose()).send().await.unwrap();
    assert_eq!(page.status(), 303);
}

#[tokio::test]
async fn e30_nothing_of_somebody_else_is_there_for_a_customer() {
    let stack = Stack::start().await;
    let mut visitor = stack.visitor();
    visitor.sign_in(&stack.customer("rina").await).await;
    let pages = blance_web::pages();
    let with_a_number = pages.list().iter().filter(|(method, path)| method == Method::GET && path.contains('{'));
    for (_, path) in with_a_number {
        let got = visitor.get(&of_somebody_else(path)).await;
        // Some addresses only take forms and lead back to the page that has one.
        let got = visitor.follow(got).await;
        assert_eq!(got.status, 404, "{path}: {}", got.words());
    }
}
