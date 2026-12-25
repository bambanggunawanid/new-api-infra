//! E33: every address of the operators' console, with a day of work in it.

use blance_e2e::{ACTIONS, Before, Stack, addresses_of};
use blance_testkit::Look;
use serde_json::json;

use crate::browser;
use crate::matrix::{Chooser, look_at, nothing_in};

/// No pages: files, and addresses that only lead on or take a form.
const NO_PAGE: &[&str] = &["/apple-touch-icon.png", "/assets/{file}", "/favicon.svg", "/service"];
/// Before an operator is signed in.
const BEFORE: &[&str] = &["/invite", "/login", "/login/code", "/setup-2fa"];

/// Whether an address of the router is the one of this page.
pub fn fits(route: &str, path: &str) -> bool {
    let (route, path) = (route.split('/'), path.split(['?', '#']).next().unwrap().split('/'));
    route.clone().count() == path.clone().count() && route.zip(path).all(|(a, b)| a == b || a.starts_with('{'))
}

#[tokio::test(flavor = "multi_thread")]
async fn e33_every_page_of_the_operators_keeps_the_rules_in_every_size_and_theme() {
    let stack = Stack::start().await;
    let mut ayu = stack.desk("ayu").await;
    stack.staff("dewi").await;
    // Every form, each about something of its own that stands as it must for this form.
    let mut paths = Vec::new();
    for action in ACTIONS {
        let scene = stack.scene(action).await;
        paths.push((action.path, scene.path.clone()));
    }
    let decide = blance_e2e::Action { path: "/money/{order}", before: Before::ToDecide, ..ACTIONS[0] };
    paths.push((decide.path, stack.scene(&decide).await.path));
    let of = |start: &str| {
        let (route, path) = paths.iter().find(|(route, _)| route.starts_with(start)).unwrap();
        let depth = start.trim_end_matches('/').split('/').count();
        let cut = |text: &str| text.split('/').take(depth).collect::<Vec<_>>().join("/");
        assert_eq!(cut(route), start.trim_end_matches('/'));
        cut(path)
    };
    let (customer, provider, model) =
        (of("/customers/{customer}"), of("/service/providers/{provider}"), of("/service/models/{model}"));
    let paid = of("/money/{order}");
    // Rina has 40 keys and has asked something, so that every list has rows.
    let rina = stack.customer_with_credit("rina-with-a-long-name-of-40-letters-here", 999_999_999).await;
    for n in 0..40 {
        let key = stack.db.key_with(&rina.buyer, |new| new.name = format!("worker-{n}")).await;
        if n % 8 == 0 {
            stack.db.request(&key, &stack.model.as_ref().unwrap().1, 1_000 + n).await;
        }
    }
    let request = stack.db.one::<String>("SELECT public_id FROM requests LIMIT 1").await;
    stack.set("brand.support_email", json!("help@example.com")).await;
    let more = [
        customer,
        format!("/customers/{}", rina.buyer.id),
        format!("/customers/{}?tab=keys", rina.buyer.id),
        provider,
        model.clone(),
        paid,
        format!("{model}/price?by=dollars"),
        format!("/log/{request}"),
        "/customers?q=c-".to_owned(),
        "/find?q=rina".to_owned(),
        "/log?days=30".to_owned(),
        "/log/audit?check=yes".to_owned(),
        "/service/providers/new".to_owned(),
        "/service/models/new".to_owned(),
        "/service/switches/new?scope=all".to_owned(),
        "/nothing-here".to_owned(),
    ];
    let mut todo: Vec<String> = paths.into_iter().map(|(_, path)| path).chain(more).collect();
    for route in addresses_of("ops") {
        let is_known = NO_PAGE.contains(&route.path.as_str()) || BEFORE.contains(&route.path.as_str());
        if is_known || todo.iter().any(|path| fits(&route.path, path)) {
            continue;
        }
        if !route.is_page {
            assert!(route.takes_forms, "{}", route.path);
            continue;
        }
        assert!(!route.path.contains('{'), "{} is not looked at", route.path);
        todo.push(route.path);
    }
    assert!(todo.len() > 85, "{todo:#?}");
    ayu.page("/service/providers").await;
    let browser = browser().await;
    let mut chooser = Chooser::default();
    let todo: Vec<_> = todo.into_iter().map(|path| (path, chooser.next(false))).collect();
    let looks = (0..4).map(|window| {
        let (browser, stack, todo, cookies) = (&browser, &stack, &todo, &ayu.visitor.cookies);
        async move {
            let page = browser.page(Look::desktop()).await;
            page.take_cookies(&stack.ops, cookies.iter().map(|(name, value)| (name.as_str(), value.as_str()))).await;
            let mut wrong = Vec::new();
            for (path, ways) in todo.iter().skip(window).step_by(4) {
                let status = if path == "/nothing-here" { 404 } else { 200 };
                for way in ways {
                    look_at(&page, &format!("{}{path}", stack.ops), status, *way, &mut wrong).await;
                }
            }
            page.close().await;
            wrong
        }
    });
    let wrong = futures_util::future::join_all(looks).await.concat();
    println!("{} pages", todo.len());
    nothing_in(&wrong);
}

#[tokio::test(flavor = "multi_thread")]
async fn e33_the_way_in_for_operators_keeps_the_rules_in_every_size_and_theme() {
    let stack = Stack::start().await;
    let invite = async |name: &str| {
        let said = stack.command(blance_e2e::Slot::Blue, &["operator", "invite", name]).await.good();
        let link = said.lines().find(|line| line.starts_with("http")).unwrap().to_owned();
        let mut invited = stack.ops_visitor();
        let got = invited.get(&link).await;
        invited.follow(got).await;
        invited
    };
    let (invited, mut choosing) = (invite("ayu").await, invite("citra").await);
    let mut states = vec![("/login", stack.ops_visitor()), ("/invite", invited)];
    choosing.send("/invite", &[("password", blance_e2e::OPERATOR_PASSWORD)]).await;
    states.push(("/setup-2fa", choosing));
    stack.desk("bima").await;
    let mut half = stack.ops_visitor();
    half.get("/login").await;
    half.send("/login", &[("name", "bima"), ("password", blance_e2e::OPERATOR_PASSWORD)]).await;
    states.push(("/login/code", half));
    assert!(BEFORE.iter().all(|path| states.iter().any(|(state, _)| state == path)));
    let browser = browser().await;
    let (mut wrong, mut chooser) = (Vec::new(), Chooser::default());
    for (path, visitor) in &states {
        let page = browser.page(Look::desktop()).await;
        page.take_cookies(&stack.ops, visitor.cookies.iter().map(|(name, value)| (name.as_str(), value.as_str())))
            .await;
        for way in chooser.next(false) {
            look_at(&page, &format!("{}{path}", stack.ops), 200, way, &mut wrong).await;
            assert!(page.url().await.ends_with(path), "{path} leads to {}", page.url().await);
        }
        page.close().await;
    }
    nothing_in(&wrong);
}
