//! Numbers and prices typed wrong: a typing error never becomes a price without a question.

use std::time::Duration;

use blance_money::Micros;

use crate::console::{Answer, Console, Person};

/// A model that sells for Rp 1.000.000 in and out, and the address of its price.
async fn shop(console: &Console) -> &'static str {
    let maker = console.db.provider("maker", "https://api.example.com", "sk-1").await;
    console.db.model("sonnet", maker).await;
    "/service/models/sonnet/price"
}

async fn review(who: &Person<'_>, path: &str, fields: &[(&str, &str)]) -> Answer {
    who.post(path, &[fields, &[("go", "review")]].concat()).await
}

/// `2.5` percent is not 25 percent, and a dollar for 16300.5 is not one for 163.005.
#[tokio::test]
async fn a_decimal_point_is_never_read_as_a_group_of_digits() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let path = shop(&console).await;
    for (rate, markup, field) in
        [("16300", "2.5", "#markup-error"), ("16300", "12.50", "#markup-error"), ("16300.5", "50", "#rate-error")]
    {
        let form = [("by", "dollars"), ("usd_input", "3"), ("usd_output", "15"), ("rate", rate), ("markup", markup)];
        let answer = review(&ayu, path, &form).await;
        assert_eq!((answer.status, answer.has(field)), (422, true), "{rate} {markup}");
    }
    let good = [("by", "dollars"), ("usd_input", "3"), ("usd_output", "15"), ("rate", "16.300"), ("markup", "50")];
    let words = review(&ayu, path, &good).await.words("main");
    assert!(words.contains("One dollar Rp 16.300") && words.contains("Markup 50%"), "{words}");
    let setting = review(&ayu, "/service/settings/helper.markup", &[("value", "2.5")]).await;
    assert_eq!((setting.status, setting.has("#value-error")), (422, true));
    let rupiah = review(&ayu, path, &[("by", "rupiah"), ("input", "7.5"), ("output", "48.900,00")]).await;
    assert_eq!((rupiah.status, rupiah.has("#input-error"), rupiah.has("#output-error")), (422, true, true));
}

/// PAR-156. A price for each request in between does not hide that the price of a token fell to a thousandth.
#[tokio::test]
async fn a_price_a_thousand_times_lower_needs_a_code_on_every_way() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let path = shop(&console).await;
    let low = [("by", "rupiah"), ("input", "1.000"), ("output", "1.000")];
    let direct = ayu.straight(&format!("{path}?by=rupiah"), &low, false).await;
    assert_eq!((direct.status, direct.has("#code-error")), (422, true));
    let each = [("by", "request"), ("per_request", "1")];
    let other = review(&ayu, path, &each).await;
    assert!(other.has("#code") && other.words("main").contains("cannot be compared"), "{}", other.words("main"));
    assert_eq!(ayu.straight(&format!("{path}?by=request"), &each, false).await.status, 422);
    ayu.act(&format!("{path}?by=request"), &each).await;
    console.db.later(Duration::from_secs(60));
    let back = review(&ayu, path, &low).await;
    assert!(back.words("main").contains("ten times more or less than in the last price of this kind"));
    assert_eq!(ayu.straight(&format!("{path}?by=rupiah"), &low, false).await.status, 422);
    assert_eq!(console.count("SELECT count(*) FROM prices").await, 2, "only the one with a code was set");
}

/// The first price has nothing before it, but the list of the maker is known.
#[tokio::test]
async fn a_first_price_far_below_the_list_of_the_maker_is_noticed() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    ayu.act("/service/settings/helper.usd_rate", &[("value", "16.300")]).await;
    let preset = blance_relay::presets::models().iter().find(|m| m.kind == "chat").unwrap();
    ayu.act(&format!("/service/models/new?preset={}", preset.slug), &[]).await;
    let path = format!("/service/models/{}/price", preset.slug);
    let low = [("by", "rupiah"), ("input", "75"), ("output", "375"), ("cost_input", ""), ("cost_output", "")];
    let answer = review(&ayu, &path, &low).await;
    let words = answer.words("main");
    assert!(words.contains("a tenth or less of the maker’s own list price") && answer.has("#code"), "{words}");
    assert_eq!(ayu.straight(&format!("{path}?by=rupiah"), &low, false).await.status, 422);
    // Nobody knows the list of an own model. A price that is nearly nothing is still odd.
    let maker = console.db.provider("maker", "https://api.example.com", "sk-1").await;
    console.db.model_with("own", maker, |new| new.cost = serde_json::json!({})).await;
    let own = review(&ayu, "/service/models/own/price", &low).await;
    assert!(own.words("main").contains("would cost less than Rp 1"), "{}", own.words("main"));
    assert!(ayu.page("/").await.words(".tasks").contains("Nobody knows what own costs you"));
}

/// A typing error that begins tomorrow is corrected, or taken away, before it begins.
#[tokio::test]
async fn a_price_that_has_not_begun_is_replaced_or_taken_back() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let path = shop(&console).await;
    let (page, at) = ("/service/models/sonnet", ("starts_at", "2026-12-31T00:00"));
    let price = |rupiah| [("by", "rupiah"), ("input", rupiah), ("output", rupiah), at];
    ayu.act(&format!("{path}?by=rupiah"), &price("150.000")).await;
    let right = review(&ayu, path, &price("1.500.000")).await;
    assert!(right.words("main").contains("It replaces the price that was planned"), "{}", right.words("main"));
    ayu.act(&format!("{path}?by=rupiah"), &price("1.500.000")).await;
    let words = ayu.page(page).await.words("main");
    assert!(words.contains("Rp 1.500.000 in") && !words.contains("Rp 150.000"), "{words}");
    let take = ayu.page(page).await.attribute("a[href*='/prices/']", "href").expect("a way to take it back");
    let said = ayu.act(&take, &[("note", "too early")]).await;
    assert!(said.contains("is taken back"), "{said}");
    assert!(!ayu.page(page).await.words("main").contains("Rp 1.500.000"));
    console.db.later(Duration::from_secs(9 * 86_400));
    assert_eq!(console.db.store.catalogue().models[0].price_at(console.db.store.now()).map(|p| p.price), {
        let first = console.db.store.catalogue();
        first.models[0].prices.first().map(|p| p.price)
    });
}

/// What the price page shows first is the price there is.
#[tokio::test]
async fn a_new_price_begins_with_the_present_one() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let path = shop(&console).await;
    let page = ayu.page(path).await;
    assert!(page.words(".act-facts").contains("Now Rp 1.000.000 in, Rp 1.000.000 out"), "{}", page.words(".act-facts"));
    assert_eq!(page.attribute("#input", "value").as_deref(), Some("1.000.000"));
    assert!(page.words("main").contains("on it covers the cost"));
    assert!(page.has("details.fold:not([open])"), "cache prices stand behind their name");
}

/// The policy date goes when the review says so.
#[tokio::test]
async fn a_date_that_the_review_takes_away_is_gone() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let maker = console.db.provider("maker", "https://api.example.com", "sk-1").await;
    console.db.sql("UPDATE providers SET policy_date = '2026-01-01', state = 'off'").await;
    let path = format!("/service/providers/{}/edit", maker.id.0);
    ayu.act(&path, &[("policy_date", "")]).await;
    assert_eq!(console.db.one::<Option<String>>("SELECT policy_date FROM providers").await, None);
}

/// An id is a whole one, a name is a whole one, and nobody can choose a name that looks like an id.
#[tokio::test]
async fn a_whole_name_finds_its_customer_and_half_a_one_nobody() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let budi = console.db.customer_with("budi", |new| new.credit = Micros::rupiah(1)).await;
    for n in 0..51 {
        console.db.customer(&format!("budi{n}")).await;
    }
    console.db.customer("usr_budiman").await;
    let stop = |target: &str| {
        [("scope", "customer"), ("target", target.to_owned().leak() as &str), ("reason", "a stolen key")]
    };
    for (typed, status) in [("budi", 200), (&*budi.id.to_string(), 200), ("usr_b", 422), ("bud", 422)] {
        let answer = review(&ayu, "/service/switches/new", &stop(typed)).await;
        assert_eq!(answer.status, status, "{typed} {}", answer.words("h1"));
    }
    let named = [("username", "usr_eve"), ("country", "ID"), ("kind", "person"), ("restricted", "no"), ("note", "why")];
    assert!(ayu.straight("/customers/new", &named, false).await.has("#username-error"));
}
