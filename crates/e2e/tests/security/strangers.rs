//! Another customer (accounts.md 16, threat 11): somebody with an account, every kind of token and the numbers of somebody
//! else's things.

use http::Method;

use crate::cast::{Owner, bot, call, everything_of, owner_of_everything};
use blance_e2e::Stack;

/// The address with the number of a thing that this customer owns.
pub fn with_things_of(owner: &Owner, path: &str) -> String {
    let below = |start: &str| path.starts_with(start);
    let id = match path {
        _ if below("/app/keys/") || below("/api/v1/keys/") => &owner.key,
        _ if below("/app/requests/") || below("/api/v1/requests/") => &owner.request,
        _ if below("/app/account/devices/") => &owner.device,
        _ if below("/app/account/tokens/") => &owner.token,
        _ if below("/app/account/telegram/") => &owner.telegram,
        _ if below("/app/account/sessions/") => &owner.session,
        _ => &owner.order,
    };
    let path = path.replace("{id}", id).replace("{order}", &owner.order);
    assert!(!path.contains('{'), "{path}: this test does not know what stands there");
    path
}

#[tokio::test]
async fn e30_a_customer_can_neither_see_nor_touch_what_another_one_has() {
    let stack = Stack::start().await;
    let mut rina = owner_of_everything(&stack, "rina", 77).await;
    let mut eve = owner_of_everything(&stack, "eve", 88).await;
    let pages = blance_web::pages();
    let numbered = |method: Method| {
        let of = move |(own, path): &(Method, &'static str)| (*own == method && path.contains('{')).then_some(*path);
        pages.list().iter().filter_map(of).collect::<Vec<_>>()
    };
    // The way in is right: whoever owns the things finds them at these addresses.
    let mut found = 0;
    for path in numbered(Method::GET) {
        let got = rina.visitor.get(&with_things_of(&rina, path)).await;
        found += usize::from(rina.visitor.follow(got).await.status == 200);
    }
    assert!(found >= 8, "only {found} pages of the owner answer");

    let before = everything_of(&stack, &rina.person).await;
    let is_clean = |place: &str, text: &str| {
        for secret in ["rina-only", "rina-laptop", "rina-report", &rina.key_secret, &rina.token_secret] {
            assert!(!text.contains(secret), "{place} tells {secret}");
        }
    };
    for path in numbered(Method::GET) {
        let address = with_things_of(&rina, path);
        let got = eve.visitor.get(&address).await;
        let got = eve.visitor.follow(got).await;
        assert_eq!(got.status, 404, "GET {address}: {}", got.words());
        is_clean(&address, &got.body);
    }
    eve.visitor.get("/app/account").await;
    let body =
        format!("_csrf={}&_once=1234567890123456789012&version=1&cap=own&own=90000000&name=x", eve.visitor.token());
    for path in numbered(Method::POST) {
        let address = with_things_of(&rina, path);
        let got = eve.visitor.clone().post(&address, &body).await;
        assert_eq!(got.status, 404, "POST {address}: {}", got.words());
        is_clean(&address, &got.body);
    }
    // Where a thing is not part of the address but of a filter or a field.
    for address in [
        format!("/app/requests?key={}", rina.key),
        format!("/app/find?q={}", rina.request),
        format!("/app/find?q={}", rina.order),
        format!("/app/find?q={}", rina.key_secret),
        format!("/app/keys?find={}", rina.key),
        format!("/app/build?key={}", rina.key),
        format!("/app/money?order={}", rina.order),
    ] {
        let got = eve.visitor.get(&address).await;
        let got = eve.visitor.follow(got).await;
        assert!(got.status < 500, "{address}");
        // What was asked for may be repeated, except a whole key; nothing else is said about it.
        assert!(!got.body.contains("rina-only") && !got.body.contains(&rina.key_secret), "{address}: {}", got.words());
        assert!(!got.body.contains(&format!("href=\"/app/keys/{}", rina.key)), "{address}");
    }
    // The search says the same about a thing of somebody else as about one that does not exist.
    for id in [&rina.request, &rina.order, &rina.key] {
        let mut seen = Vec::new();
        let last = if id.ends_with('A') { "B" } else { "A" };
        let nobody = format!("{}{last}", &id[..id.len() - 1]);
        for id in [id, &nobody] {
            let got = eve.visitor.get(&format!("/app/find?q={id}")).await;
            let links = got.body.matches("href=").count();
            seen.push((got.status, got.words().replace(id.as_str(), "ID"), links));
        }
        assert_eq!(seen[0], seen[1], "{id}");
    }
    let reveal = format!("{body}&key={}", rina.key);
    let got = eve.visitor.clone().post("/app/build/reveal", &reveal).await;
    is_clean("/app/build/reveal", &got.body);

    // The account API with a token that may do everything.
    for route in blance_api::account::routes() {
        let mut address = format!("{}{}", stack.site, with_things_of(&rina, route.path));
        if route.path == "/api/v1/live" {
            continue;
        }
        let is_numbered = route.path.contains('{');
        if !is_numbered && route.method == Method::GET {
            address.push_str(&format!("?key={}", rina.key));
        }
        let change = serde_json::json!({"version": 1, "switch": "paused", "name": "taken"});
        let body = (route.method == Method::PATCH).then_some(&change);
        for token in [&eve.token_secret, &eve.device_token] {
            let told = call(route.method.clone(), &address, token, body).await;
            is_clean(&address, &told.text);
            assert!(told.status < 500, "{address}: {}", told.text);
            if is_numbered {
                assert_eq!(told.status, 404, "{} {address}: {}", route.method, told.text);
            }
        }
    }
    // And the bot, who asks for the person that writes to it.
    let of_eve = format!("/internal/telegram/users/{}", eve.telegram_user);
    for (method, path) in [
        (Method::POST, format!("{of_eve}/keys/{}/pause", rina.key)),
        (Method::POST, format!("{of_eve}/keys/{}/resume", rina.key)),
        (Method::GET, format!("{of_eve}/requests/{}", rina.request)),
    ] {
        let told = bot(&stack, method, &path, None).await;
        assert_eq!(told.status, 404, "{path}: {}", told.text);
    }
    assert!(bot(&stack, Method::GET, &format!("{of_eve}/keys"), None).await.text.contains("eve-only"));
    crate::cast::is_unchanged(&before, &crate::cast::everything_of(&stack, &rina.person).await);
}

#[tokio::test]
async fn e30_the_things_of_an_account_are_gone_with_its_session_and_its_tokens() {
    let stack = Stack::start().await;
    let mut rina = owner_of_everything(&stack, "rina", 77).await;
    let old = rina.visitor.clone();
    // Another browser that somebody signed in with the old password.
    let mut elsewhere = stack.visitor();
    elsewhere.sign_in(&rina.person).await;
    assert_eq!(elsewhere.get("/app/keys").await.status, 200);
    // A password that somebody else has seen: the owner changes it, and every door that was open is closed.
    rina.visitor.get("/app/account/password").await;
    let new = "teh manis tanpa susu 9";
    let fields = [("current", blance_e2e::PASSWORD), ("password", new)];
    let got = rina.visitor.send("/app/account/password", &fields).await;
    assert_eq!(got.status, 303, "{}", got.words());
    let mut thief = old;
    let there = thief.get("/app/keys").await;
    assert_ne!(there.status, 200, "the copy of the old cookie is still let in");
    assert_eq!(elsewhere.get("/app/keys").await.status, 303, "the other browser is still signed in");
    assert_eq!(rina.visitor.get("/app/keys").await.status, 200);
}
