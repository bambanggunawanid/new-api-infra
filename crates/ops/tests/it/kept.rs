//! What operators could do before the console was rebuilt and no other test names.

use std::collections::BTreeSet;
use std::time::Duration;

use blance_accounts::Role;
use blance_money::Micros;
use scraper::{Html, Selector};

use crate::console::{Answer, Console, PASSWORD};
use crate::door::addresses;

/// The addresses a page leads to, without what follows `?` or `#`.
fn ways(page: &Answer) -> BTreeSet<String> {
    let links = Selector::parse("a[href^='/']").unwrap();
    let html = Html::parse_document(&page.html);
    html.select(&links).map(|a| a.attr("href").unwrap().split(['?', '#']).next().unwrap().to_owned()).collect()
}

/// PAR-113: every page says at once that this is not the website of the customers.
#[tokio::test]
async fn par_113_every_page_is_marked_as_the_operators_own() {
    let console = Console::open().await;
    let (ayu, stranger) = (console.owner().await, console.stranger());
    let pages = [stranger.page("/login").await, ayu.page("/").await, ayu.page("/money").await, ayu.page("/me").await];
    for (n, page) in pages.iter().enumerate() {
        assert_eq!(page.attribute("body", "class").as_deref(), Some("ops"), "{n}");
        assert_eq!(page.words(".side-name"), "Operator", "{n}");
        assert_eq!(page.attribute("meta[name=robots]", "content").as_deref(), Some("noindex"), "{n}");
        assert!(n == 0 || page.words(".side-host").starts_with("Private network"), "{n}");
        assert!(!page.has("a[href='/signup'], a[href='/app']"), "{n}: nothing leads to the customers' pages");
    }
}

/// PAR-114: operators are other people than customers. Neither a password nor a session of a customer opens this door.
#[tokio::test]
async fn par_114_a_customer_does_not_get_in() {
    let console = Console::open().await;
    let budi = console.db.customer("budi").await;
    let hash = {
        use argon2::PasswordHasher as _;
        let params = argon2::Params::new(8, 1, 1, None).unwrap();
        let hasher = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
        hasher.hash_password_with_salt(PASSWORD.as_bytes(), b"a salt for tests").unwrap().to_string()
    };
    let user = budi.user;
    console
        .db
        .write(move |tx| {
            let place = blance_store::places::user_password(user);
            let sealed = tx.seal(blance_vault::Purpose::Customer, &place, hash.as_bytes())?;
            Ok(tx.execute("UPDATE users SET password_enc = ?2 WHERE id = ?1", (user, sealed))?)
        })
        .await;
    let form = blance_accounts::people::SignIn {
        name: "budi".to_owned(),
        password: blance_common::Secret::new(PASSWORD.to_owned()),
        ..Default::default()
    };
    let headers = axum::http::HeaderMap::new();
    let network = blance_common::Network::local();
    let stranger = blance_accounts::people::Stranger::read(&headers);
    let signed_in = console.accounts.sign_in(form, &stranger, &headers, &network).await.expect("a good customer");
    let session = signed_in.set_cookies.iter().find(|c| c.value().starts_with("__Host-session=")).unwrap();
    let secret = session.value().split(['=', ';']).nth(1).unwrap().to_owned();
    for name in ["__Host-session", "__Host-ops"] {
        let request = blance_testkit::plain_client().get(format!("{}/", console.url));
        let answer = request.header("cookie", format!("{name}={secret}")).send().await.unwrap();
        assert_eq!(answer.status(), 303, "{name}");
        assert_eq!(answer.headers()["location"], "/login", "{name}");
    }
    let person = console.stranger();
    person.page("/login").await;
    let answer = person.post_bare("/login", &[("name", "budi"), ("password", PASSWORD)]).await;
    let nobody = person.post_bare("/login", &[("name", "nobody"), ("password", PASSWORD)]).await;
    assert_eq!((answer.status, answer.problems()), (422, nobody.problems()), "not even that the account exists");
}

/// PAR-115: password, then a code, within five minutes.
#[tokio::test]
async fn par_115_the_code_has_to_come_within_five_minutes() {
    let console = Console::open().await;
    let known = console.owner().await;
    for (wait, opens) in [(200, true), (301, false)] {
        let ayu = console.stranger();
        let answer = ayu.post_bare("/login", &[("name", "ayu"), ("password", PASSWORD)]).await;
        assert!(answer.to.as_deref().unwrap().starts_with("/login/code"));
        console.db.later(Duration::from_secs(wait));
        let done = ayu.post_bare("/login/code", &[("code", &known.code())]).await;
        assert_eq!(done.to.as_deref(), Some(if opens { "/" } else { "/login" }), "after {wait} s");
        assert_eq!(ayu.cookie("__Host-ops").is_some(), opens);
    }
}

/// PAR-117: five places, and every page of the console within two steps of Today.
#[tokio::test]
async fn par_117_every_page_is_two_steps_from_today() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let today = ayu.page("/").await;
    let places = [("/", "Today"), ("/money", "Money"), ("/customers", "Customers"), ("/service/providers", "Service")];
    for (path, name) in places.into_iter().chain([("/log", "Log")]) {
        assert!(today.words(&format!(".places a[href='{path}']")).starts_with(name), "{name}");
    }
    assert_eq!(today.count(".places a"), 5);
    let first = ways(&today);
    let mut reached = first.clone();
    for path in &first {
        reached.extend(ways(&ayu.get(path).await));
    }
    // What has no link: files, and pages for people who are not in yet.
    let outside = ["/login", "/login/code", "/invite", "/setup-2fa", "/favicon.svg", "/apple-touch-icon.png"];
    let mut missing = Vec::new();
    for (path, _) in addresses() {
        let is_page = !path.contains('{') && !outside.contains(&path.as_str());
        if is_page && !reached.contains(&path) && ayu.get(&path).await.status == 200 {
            missing.push(path);
        }
    }
    // Actions: the way there stands beside the thing they are about, and some only while there is something to do.
    let acts = ["/me/sign-out-others", "/service/switches/lift", "/money/compare", "/money/compare/skip"];
    missing.retain(|path| !acts.contains(&path.as_str()));
    assert_eq!(missing, Vec::<String>::new());
}

/// PAR-151: no field for searching gives a pasted key back.
#[tokio::test]
async fn par_151_a_key_pasted_into_any_search_is_not_repeated() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let budi = console.db.customer_with("budi", |new| new.credit = Micros::rupiah(40_000)).await;
    let key = console.db.key(&budi).await;
    let provider = console.db.provider("maker", "https://api.example.com", "sk-1").await;
    console.db.model("sonnet", provider).await;
    let maker = "sk-ant-api03-R2D2c3poBB8aaaabbbbccccddddeeeeffff1234567890";
    for secret in [key.secret.expose().as_str(), maker] {
        for path in ["/find", "/customers", "/log", "/money", "/service/models"] {
            let page = ayu.get(&format!("{path}?q={secret}")).await;
            assert!(matches!(page.status, 200 | 303), "{path} {}", page.status);
            let says = match &page.to {
                Some(to) => ayu.page(to).await.words(".flash"),
                None => page.words("#found"),
            };
            assert!(says.contains("looks like a key"), "{path}: {says}");
            assert!(!page.html.contains(secret), "{path} repeats what was pasted");
            assert!(!page.to.unwrap_or_default().contains(secret), "{path} leads on with it");
        }
    }
}

/// PAR-152: whatever deletes, ends or asks a provider for its balance names the one thing it is about.
#[tokio::test]
async fn par_152_nothing_can_be_done_to_all_things_at_once() {
    let alone = ["/me/sign-out-others", "/service/switches/lift", "/service/switches/new"];
    let mut seen = 0;
    for (path, _) in addresses().iter().filter(|(path, takes_post)| *takes_post && !alone.contains(&path.as_str())) {
        let act = path.rsplit('/').next().unwrap();
        if ["delete", "remove", "off", "balance", "erase", "close", "stop", "freeze"].contains(&act) {
            seen += 1;
            assert!(path.contains('{'), "{path} is about everything");
        }
        assert!(!path.contains("all"), "{path}");
    }
    assert!(seen >= 8, "{seen}");
}

/// PAR-155: a row says what a model costs, and the views and the search find it.
#[tokio::test]
async fn par_155_the_table_of_models_has_prices_views_and_a_search() {
    let console = Console::open().await;
    let ayu = console.person("ayu", Role::Owner).await;
    let provider = console.db.provider("maker", "https://api.example.com", "sk-1").await;
    let rates = blance_money::Rates { input: 48_900, output: 244_500, write_5m: 61_125, write_1h: 97_800, read: 4_890 };
    console.db.model_with("sonnet", provider, |new| new.rates = rates).await;
    console.db.model_with("haiku", provider, |new| new.state = "off").await;
    console.db.model("each", provider).await;
    let each =
        "INSERT INTO prices (model_id, starts_at, unit, per_request, write_5m, write_1h, read, created_at, created_by)
                SELECT id, 1, 'request', 500000000, 0, 0, 0, 1, 'operator:test' FROM models WHERE slug = 'each'";
    console.db.sql(each).await;
    let page = ayu.page("/service/models").await;
    let words = page.words("tbody");
    for part in ["sonnet", "Rp 48.900", "Rp 244.500", "Rp 4.890", "Rp 500 a request"] {
        assert!(words.contains(part), "{part}: {words}");
    }
    assert!(!words.contains("haiku"), "it is not served: {words}");
    assert!(ayu.page("/service/models?view=all").await.words("tbody").contains("haiku"));
    assert_eq!(ayu.page("/service/models?view=all&q=hai").await.count("tbody tr"), 1);
}
