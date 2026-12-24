//! 30-accounts.md 12, "What staff may do": every change of the console, by staff without and with a code, and by an owner.

use blance_e2e::{ACTIONS, Action, Desk, May, Stack, addresses_of};

use crate::sending::{changes, is_done, straight, through};

/// Everything else that takes a form, and where it is proven.
const OTHERS: &[(&str, &str)] = &[
    ("/invite", "the way in: ops enter.rs and every test with a desk"),
    ("/login", "the way in"),
    ("/login/code", "the way in"),
    ("/logout", "the way out"),
    ("/setup-2fa", "the way in"),
    ("/me/codes", "one's own sign-in: ops enter.rs"),
    ("/me/password", "one's own sign-in: ops enter.rs"),
    ("/me/sign-out-others", "one's own sign-in: ops enter.rs"),
    ("/me/theme", "a cookie of this browser"),
    ("/money/codes/file", "gives back what the page has sent"),
    ("/money/{order}/decide", "below, and E23 in tests/pay/decide.rs"),
    ("/money/{order}/ask", "below"),
    ("/service/providers/{id}/test", "below"),
    ("/service/providers/{id}/balance", "below"),
    ("/service/settings/test-mail", "below"),
];

fn fits(route: &str, path: &str) -> bool {
    // A name in braces may hold a space, never a slash.
    let (route, path) = (route.split('/'), path.split('?').next().unwrap().split('/'));
    route.clone().count() == path.clone().count() && route.zip(path).all(|(a, b)| a == b || a.starts_with('{'))
}

#[test]
fn e30_every_form_of_the_console_stands_in_the_table_of_rights() {
    let missing: Vec<String> = addresses_of("ops")
        .into_iter()
        .filter(|address| address.takes_forms)
        .map(|address| address.path)
        .filter(|route| !OTHERS.iter().any(|(other, _)| other == route) && !ACTIONS.iter().any(|a| fits(route, a.path)))
        .collect();
    assert_eq!(missing, Vec::<String>::new());
}

/// Refused without a word about codes, and nothing has happened.
async fn is_refused(stack: &Stack, staff: &mut Desk<'_>, action: &Action, scene: &blance_e2e::Scene, code: bool) {
    let before = changes(stack).await;
    let page = staff.visitor.get(&scene.path).await;
    // The form for the state of a model is there for staff, because they may switch it off.
    assert!(page.status == 403 || scene.to().ends_with("/state"), "{} opens for staff: {}", action.path, page.status);
    let got = straight(staff, scene, code).await;
    // Staff may set the settings of nothing: a form without what it was made from is refused as well.
    let is_no = got.status == 403 || (scene.to().ends_with("/state") && got.status == 409);
    assert!(is_no, "{} by staff, code {code}: {} {}", action.path, got.status, got.words());
    assert_eq!(changes(stack).await, before, "{} by staff changed something", action.path);
}

async fn is_done_by(stack: &Stack, desk: &mut Desk<'_>, action: &Action, scene: &blance_e2e::Scene) {
    let who = if action.may == May::Owners { "an owner" } else { "staff or an owner" };
    if action.needs_code {
        let before = changes(stack).await;
        let got = through(desk, scene, false).await;
        let asks = (got.status, got.count("#code-error"));
        assert_eq!(asks, (422, 1), "{} by {who} without a code: {}", action.path, got.words());
        assert_eq!(changes(stack).await, before, "{} without a code changed something", action.path);
    }
    let before = changes(stack).await;
    let got = through(desk, scene, action.needs_code).await;
    assert!(is_done(&got), "{} by {who}: {} {}", action.path, got.status, got.words());
    // The comparison with the providers reads only, and after it, or after the one that a server makes by itself, nothing
    // waits any more that could be skipped.
    let is_written = changes(stack).await > before || action.path.starts_with("/money/compare");
    assert!(is_written, "{} by {who} left no line in the log", action.path);
}

/// A part of the table, so that the parts run beside each other.
async fn part(number: usize) {
    let stack = Stack::start().await;
    let (mut ayu, mut dewi) = (stack.desk("ayu").await, stack.staff("dewi").await);
    for action in ACTIONS.iter().skip(number).step_by(4) {
        let scene = stack.scene(action).await;
        if action.may == May::Owners {
            is_refused(&stack, &mut dewi, action, &scene, false).await;
            is_refused(&stack, &mut dewi, action, &scene, true).await;
            is_done_by(&stack, &mut ayu, action, &scene).await;
        } else {
            is_done_by(&stack, &mut dewi, action, &scene).await;
            let another = stack.scene(action).await;
            is_done_by(&stack, &mut ayu, action, &another).await;
        }
    }
    stack.command(blance_e2e::Slot::Blue, &["audit", "verify"]).await.good();
    stack.db.is_sound().await;
}

#[tokio::test]
async fn accounts_12_staff_do_what_the_contract_lists_and_nothing_else_1() {
    part(0).await;
}

#[tokio::test]
async fn accounts_12_staff_do_what_the_contract_lists_and_nothing_else_2() {
    part(1).await;
}

#[tokio::test]
async fn accounts_12_staff_do_what_the_contract_lists_and_nothing_else_3() {
    part(2).await;
}

#[tokio::test]
async fn accounts_12_staff_do_what_the_contract_lists_and_nothing_else_4() {
    part(3).await;
}

/// Buttons without a form of their own. Whoever may read a page may ask the provider again; a test asks with the key of a
/// provider and switches that off when it is refused, so it is for owners.
#[tokio::test]
async fn accounts_12_staff_ask_again_and_owners_test() {
    let stack = Stack::start().await;
    let (mut ayu, mut dewi) = (stack.desk("ayu").await, stack.staff("dewi").await);
    let budi = stack.customer("budi").await;
    let order = stack.db.order(&budi.buyer).await;
    let (provider, model) = stack.model.clone().unwrap();
    let provider = format!("/service/providers/{}", provider.id.0);
    for desk in [&mut dewi, &mut ayu] {
        for path in
            [format!("/money/{order}/ask"), format!("{provider}/balance"), "/service/settings/test-mail".to_owned()]
        {
            desk.page("/me").await;
            let body = format!("_csrf={}", desk.visitor.token());
            let got = desk.visitor.post(&path, &body).await;
            assert_eq!(got.status, 303, "{path}: {}", got.words());
        }
    }
    for (desk, wanted) in [(&mut dewi, 403), (&mut ayu, 303)] {
        desk.page("/me").await;
        let body = format!("_csrf={}&model={}", desk.visitor.token(), model.slug);
        assert_eq!(desk.visitor.post(&format!("{provider}/test"), &body).await.status, wanted);
    }
}

/// "Read every page except secrets": staff open what an owner opens, but for the forms that are for owners.
#[tokio::test]
async fn accounts_12_staff_read_every_page_and_no_secret() {
    let stack = Stack::start().await;
    let (mut ayu, mut dewi) = (stack.desk("ayu").await, stack.staff("dewi").await);
    let rina = stack.customer("rina").await;
    let key = stack.db.key(&rina.buyer).await;
    let (provider, model) = stack.model.clone().unwrap();
    stack.db.request(&key, &model, 1_000).await;
    let order = stack.db.order(&rina.buyer).await.to_string();
    let request = stack.db.one::<String>("SELECT public_id FROM requests").await;
    let is_a_file = |path: &str| ["/apple-touch-icon.png", "/assets/{file}", "/favicon.svg"].contains(&path);
    let is_the_way_in = |path: &str| ["/invite", "/login", "/login/code", "/setup-2fa"].contains(&path);
    let mut read = 0;
    for address in addresses_of("ops").into_iter().filter(|address| address.is_page) {
        let route = address.path.as_str();
        if is_a_file(route) || is_the_way_in(route) || ACTIONS.iter().any(|action| fits(route, action.path)) {
            continue;
        }
        let parts: Vec<&str> = route.split('/').collect();
        let id = match parts[1..] {
            ["customers", ..] => rina.buyer.id.to_string(),
            ["money", ..] => order.clone(),
            ["log", ..] => request.clone(),
            ["service", "providers", ..] => provider.id.0.to_string(),
            ["service", "models", ..] => model.slug.clone(),
            _ => String::new(),
        };
        let path = route.split('/').map(|part| if part.starts_with('{') { id.as_str() } else { part });
        let path = path.collect::<Vec<_>>().join("/");
        let (theirs, own) = (dewi.visitor.get(&path).await, ayu.visitor.get(&path).await);
        assert_eq!(theirs.status, own.status, "{path} by staff: {}", theirs.words());
        assert!(own.status < 400, "{path}: {}", own.words());
        for secret in [key.secret.expose().as_str(), stack.outside.model.key(), stack.outside.tripay.api_key()] {
            assert!(!theirs.body.contains(secret), "{path} shows a secret");
        }
        read += usize::from(theirs.status == 200);
    }
    println!("{read} pages");
    assert!(read > 20, "{read}");
}

/// "Decide payments (what the provider confirmed; the rest within the daily amount)".
#[tokio::test]
async fn accounts_12_staff_credit_what_has_arrived_and_the_rest_within_their_day() {
    let stack = Stack::start().await;
    let mut dewi = stack.staff("dewi").await;
    let budi = stack.customer_with_credit("budi", 0).await;
    let mut visitor = stack.visitor();
    visitor.sign_in(&budi).await;
    let mut has = 0;
    // What was ordered, what has arrived, what staff want to do, and whether they may.
    for (ordered, arrived, decision, is_done) in [
        // More than a day's gifts, but all of it is confirmed.
        (2_000_000, 1_800_000, "arrived", true),
        (900_000, 500_000, "whole", true),
        // Another Rp 700.000 that nobody has paid would be Rp 1.100.000 on one day.
        (800_000, 100_000, "whole", false),
        (800_000, 100_000, "arrived", true),
    ] {
        visitor.get("/app/money").await;
        let fields = [("amount", "own"), ("own", &ordered.to_string()), ("method", "QRIS")];
        let sent = visitor.send("/app/money", &fields).await;
        let order = sent.leads_to().rsplit('/').next().unwrap().to_owned();
        let till = &stack.outside.tripay;
        till.reads_as(&order, move |body| body["amount"] = arrived.into());
        till.pay(&order);
        till.callback(&order).send().await;
        let state = format!("SELECT state FROM orders WHERE id = '{order}'");
        assert_eq!(stack.db.one::<String>(&state).await, "needs_review");
        dewi.page(&format!("/money/{order}")).await;
        let to = format!("/money/{order}/decide");
        let code = dewi.code().await;
        let once = blance_common::random_base62(22);
        let sure = [("go", "do"), ("_once", once.as_str()), ("code", code.as_str())];
        let fields = [&[("decision", decision), ("note", "seen in the portal")][..], &sure].concat();
        let got = dewi.visitor.send(&to, &fields).await;
        let case = format!("{decision} of {ordered} with {arrived}: {} {}", got.status, got.words());
        if is_done {
            has += if decision == "whole" { ordered } else { arrived };
            assert_eq!(got.status, 303, "{case}");
        } else {
            assert!((400..500).contains(&got.status), "{case}");
        }
        let wanted = if is_done { "credited" } else { "needs_review" };
        assert_eq!(stack.db.one::<String>(&state).await, wanted, "{case}");
        assert_eq!(stack.db.one::<i64>("SELECT balance / 1000000 FROM wallets").await, has, "{case}");
    }
    stack.db.is_sound().await;
}

type Fields<'a> = Vec<(&'a str, &'a str)>;

/// What staff have stopped themselves they may let go again, and nothing that somebody else has stopped.
#[tokio::test]
async fn accounts_12_staff_end_their_own_stops_and_no_others() {
    let stack = Stack::start().await;
    let (mut ayu, mut dewi) = (stack.desk("ayu").await, stack.staff("dewi").await);
    let budi = stack.customer("budi").await;
    let key = stack.db.key(&budi.buyer).await;
    let (provider, model) = stack.model.clone().unwrap();
    let customer = format!("/customers/{}", budi.buyer.id);
    let (provider, model) =
        (format!("/service/providers/{}", provider.id.0), format!("/service/models/{}", model.slug));
    let (why, note) = (("reason", "Please write to us."), ("note", "a reason for it"));
    let stops: [(String, Fields, String, Fields); 5] = [
        (format!("{customer}/freeze"), vec![why, note], format!("{customer}/unfreeze"), vec![note]),
        (
            format!("{customer}/keys/{}/stop", key.id),
            vec![why, note],
            format!("{customer}/keys/{}/allow", key.id),
            vec![note],
        ),
        (
            "/service/switches/new?scope=signup".into(),
            vec![why],
            "/service/switches/lift?scope=signup&target=".into(),
            vec![note],
        ),
        (format!("{provider}/off"), vec![note], format!("{provider}/on"), vec![]),
        (format!("{model}/state"), vec![("state", "off")], format!("{model}/state"), vec![("state", "on")]),
    ];
    let scene = |path: &str, fields: &[(&str, &str)]| blance_e2e::Scene {
        path: path.to_owned(),
        fields: fields.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())).collect(),
    };
    for (stop, with, lift, by) in &stops {
        // Pages know the catalogue as it was a second ago at most: ask until they do.
        let set = async |desk: &mut Desk<'_>| {
            let got = through(desk, &scene(stop, with), true).await;
            assert!(is_done(&got), "{stop}: {} {}", got.status, got.words());
        };
        set(&mut ayu).await;
        stack.settled().await;
        let got = through(&mut dewi, &scene(lift, by), true).await;
        assert!(
            matches!(got.status, 403 | 409 | 422),
            "{lift} by staff, after an owner has stopped it: {}",
            got.status
        );
        let got = through(&mut ayu, &scene(lift, by), true).await;
        assert!(is_done(&got), "{lift} by an owner: {} {}", got.status, got.words());
        stack.settled().await;
        set(&mut dewi).await;
        stack.settled().await;
        let got = through(&mut dewi, &scene(lift, by), true).await;
        assert!(is_done(&got), "{lift} by the one who has stopped it: {} {}", got.status, got.words());
        stack.settled().await;
    }
}
