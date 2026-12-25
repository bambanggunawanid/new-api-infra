//! Providers, models, prices and routes from the operator's side (PAR-144 to PAR-161, E29).

use blance_accounts::OpsError;
use blance_accounts::Role;
use blance_accounts::catalogue::{
    DollarPrice, ModelChange, NewModel, NewPrice, NewProvider, NewProviderKey, NewRoute, PriceDoubt, ProviderChange,
    RouteChange, from_dollars, price_doubts,
};
use blance_accounts::operators::By;
use blance_common::{ModelId, Ms, PriceId, ProviderId};
use blance_money::{Micros, Price, Rates};
use blance_store::names::{ModelKind, ModelState, ProviderKeyState, ProviderState, Wire};
use serde_json::json;

use super::common::{Boss, Shop, hours, minutes, says, secret};

fn provider(name: &str) -> NewProvider {
    NewProvider {
        name: name.to_owned(),
        wire: Wire::Anthropic,
        preset: "custom".to_owned(),
        base_url: "https://maker.example.com/".to_owned(),
        countries: vec!["ID".to_owned(), "SG".to_owned()],
        policy_date: Some("2026-12-01".to_owned()),
        options: json!({}),
        remark: String::new(),
    }
}

fn key(text: &str) -> NewProviderKey {
    NewProviderKey { label: "main".to_owned(), secret: secret(text) }
}

fn price(input: i64) -> NewPrice {
    let base = Rates { input, output: input * 5, write_5m: input * 2, write_1h: input * 2, read: input / 10 };
    NewPrice {
        price: Price::Tokens { base, long: None },
        cost: None,
        source: json!({}),
        starts_at: None,
        note: String::new(),
        list: None,
        seen: None,
    }
}

fn opened(shop: &Shop, id: ProviderId) -> Vec<(String, ProviderKeyState, bool)> {
    let catalogue = shop.db.store.catalogue();
    let keys = &catalogue.provider(id).unwrap().keys;
    keys.iter().map(|k| (k.last4.clone(), k.state, k.secret.is_some())).collect()
}

async fn version(shop: &Shop, id: ProviderId) -> Ms {
    shop.accounts.provider_detail(id).await.unwrap().updated_at
}

/// A provider that is on, a model that is served.
async fn market(shop: &Shop, boss: &Boss) -> (ProviderId, ModelId, PriceId) {
    let by = || By::operator(&boss.visit);
    let accounts = &shop.accounts;
    let maker =
        accounts.add_provider(shop.with_code(boss), provider("maker"), vec![key("maker-key-0001")]).await.unwrap();
    accounts.switch_provider_on(by(), maker).await.unwrap();
    let facts = ModelChange { name: "Sample".to_owned(), maker: "Maker".to_owned(), ..ModelChange::default() };
    let new = NewModel { slug: "sample-1".to_owned(), kind: ModelKind::Chat, facts };
    let model = accounts.add_model(by(), new).await.unwrap();
    let first = accounts.set_price(by(), model, price(1_000)).await.unwrap();
    let route = NewRoute { model, provider: maker, rules: RouteChange::default() };
    accounts.add_route(by(), route).await.unwrap();
    accounts.switch_model(by(), model, ModelState::On).await.unwrap();
    (maker, model, first)
}

#[tokio::test]
async fn e29_a_model_is_served_only_when_provider_price_and_route_are_there() {
    let shop = Shop::new();
    let boss = shop.boss("ayu", Role::Owner).await;
    let by = || By::operator(&boss.visit);
    let accounts = &shop.accounts;
    let code_needed = accounts.add_provider(by(), provider("maker"), vec![key("maker-key-0001")]).await;
    assert!(matches!(code_needed, Err(OpsError::CodeNeeded)));
    let empty = NewProvider { countries: Vec::new(), policy_date: None, ..provider("maker") };
    let maker = accounts.add_provider(by(), empty, Vec::new()).await.unwrap();
    let on = || accounts.switch_provider_on(by(), maker);
    assert!(says(on().await).starts_with("Say which countries"));
    let seen = version(&shop, maker).await;
    let countries = ProviderChange { countries: Some(vec!["ID".to_owned()]), ..ProviderChange::default() };
    accounts.change_provider(shop.with_code(&boss), maker, seen, countries).await.unwrap();
    assert!(says(on().await).starts_with("Write the date"));
    let late = accounts.change_provider(by(), maker, seen, ProviderChange::default()).await;
    assert!(matches!(late, Err(OpsError::Changed)));
    let date = ProviderChange { policy_date: Some("2026-12-01".to_owned()), ..ProviderChange::default() };
    accounts.change_provider(by(), maker, version(&shop, maker).await, date).await.unwrap();
    assert_eq!(says(on().await), "Add a key first.");
    accounts.add_provider_key(shop.with_code(&boss), maker, key("maker-key-0001")).await.unwrap();
    on().await.unwrap();
    assert_eq!(shop.db.store.catalogue().provider(maker).unwrap().state, ProviderState::On);

    let facts = ModelChange { name: "Sample".to_owned(), maker: "Maker".to_owned(), ..ModelChange::default() };
    let new = NewModel { slug: "sample-1".to_owned(), kind: ModelKind::Chat, facts };
    let model = accounts.add_model(by(), new.clone()).await.unwrap();
    assert_eq!(says(accounts.add_model(by(), new).await), "There is a model with this id already.");
    let serve = || accounts.switch_model(by(), model, ModelState::On);
    assert!(says(serve().await).starts_with("Set a price first."));
    let later = NewPrice { starts_at: Some(shop.db.store.now().plus(hours(1))), ..price(1_000) };
    let future = accounts.set_price(by(), model, later).await.unwrap();
    assert!(says(serve().await).starts_with("Set a price first."), "it has not begun");
    let now = NewPrice { seen: Some(future), ..price(1_000) };
    accounts.set_price(by(), model, now).await.unwrap();
    assert!(says(serve().await).starts_with("Say which provider"));
    let route = NewRoute { model, provider: maker, rules: RouteChange::default() };
    let route_id = accounts.add_route(by(), route.clone()).await.unwrap();
    assert!(says(accounts.add_route(by(), route).await).contains("under this name already"));
    serve().await.unwrap();

    let catalogue = shop.db.store.catalogue();
    let served = catalogue.model("sample-1").unwrap();
    assert_eq!((served.state, served.routes[0].upstream_model.as_str()), (ModelState::On, "sample-1"));
    // What is served cannot lose its last way or its provider's last key.
    assert!(says(accounts.remove_route(by(), route_id).await).starts_with("This is the last way"));
    let seen = accounts.model_version(model).await.unwrap();
    let off = RouteChange { enabled: false, ..RouteChange::default() };
    assert!(says(accounts.change_route(by(), route_id, seen, off).await).starts_with("This is the last way"));
    accounts.switch_model(by(), model, ModelState::Off).await.unwrap();
    accounts.remove_route(by(), route_id).await.unwrap();
}

#[tokio::test]
async fn accounts_9_2_a_key_is_never_shown_and_does_not_follow_to_another_address() {
    let shop = Shop::new();
    let boss = shop.boss("ayu", Role::Owner).await;
    let by = || By::operator(&boss.visit);
    let accounts = &shop.accounts;
    let (maker, _, _) = market(&shop, &boss).await;
    assert_eq!(opened(&shop, maker), [("0001".to_owned(), ProviderKeyState::On, true)]);
    let second = accounts.add_provider_key(shop.with_code(&boss), maker, key("maker-key-0002")).await.unwrap();
    accounts.switch_provider_key(by(), second, false).await.unwrap();
    let first: i64 = shop.db.one("SELECT min(id) FROM provider_keys").await;
    assert!(says(accounts.remove_provider_key(shop.with_code(&boss), first).await).starts_with("This is the last key"));
    accounts.switch_provider_key(by(), second, true).await.unwrap();
    accounts.remove_provider_key(shop.with_code(&boss), first).await.unwrap();

    let seen = version(&shop, maker).await;
    let elsewhere = || "https://other.example.com".to_owned();
    let without = accounts.move_provider(by(), maker, seen, elsewhere(), key("other-key-0003")).await;
    assert!(matches!(without, Err(OpsError::CodeNeeded)));
    let inside =
        accounts.move_provider(shop.with_code(&boss), maker, seen, "https://10.0.0.1".to_owned(), key("x")).await;
    assert_eq!(says(inside), "This address is not public.");
    let bad = accounts.move_provider(shop.with_code(&boss), maker, seen, elsewhere(), key("two words")).await;
    assert!(says(bad).starts_with("This does not look like a key."));
    assert_eq!(opened(&shop, maker)[0].0, "0002", "nothing has happened yet");
    accounts.move_provider(shop.with_code(&boss), maker, seen, elsewhere(), key("other-key-0003")).await.unwrap();
    assert_eq!(opened(&shop, maker), [("0003".to_owned(), ProviderKeyState::On, true)]);
    // Somebody who changes only the address in the file gets no key either.
    shop.db.sql("UPDATE providers SET base_url = 'https://evil.example.com'").await;
    assert!(!opened(&shop, maker)[0].2);
    let log: String =
        shop.db.one("SELECT group_concat(coalesce(before_json, '') || coalesce(after_json, '')) FROM audit_log").await;
    assert!(log.contains("ends in 0002") && !log.contains("-key-"), "{log}");
}

#[tokio::test]
async fn security_2_an_approval_does_not_move_along_to_another_host() {
    let shop = Shop::new();
    let boss = shop.boss("ayu", Role::Owner).await;
    let maker = shop.db.provider("maker", "https://maker.example.com", "maker-key-0001").await.id;
    let detail = async || shop.accounts.provider_detail(maker).await.unwrap();
    let state = || shop.db.store.catalogue().provider(maker).unwrap().state;
    let before = detail().await;
    assert!(before.approval_ref.is_some() && state() == ProviderState::On);
    let mut seen = before.updated_at;
    for (address, is_other) in [("https://maker.example.com/v2", false), ("https://other.example.net", true)] {
        let moved =
            shop.accounts.move_provider(shop.with_code(&boss), maker, seen, address.to_owned(), key("maker-key-0002"));
        assert_eq!(moved.await.unwrap(), is_other, "{address}");
        let now = detail().await;
        assert_eq!((now.approval_ref.is_none(), state() == ProviderState::Off), (is_other, is_other), "{address}");
        seen = now.updated_at;
    }
    let on = shop.accounts.switch_provider_on(By::operator(&boss.visit), maker).await;
    assert!(says(on).starts_with("Say which countries"), "that there is no rule was true of the old company");
}

#[tokio::test]
async fn a_provider_is_approved_with_a_reference_and_deleted_by_its_name() {
    let shop = Shop::new();
    let (boss, rina) = (shop.boss("ayu", Role::Owner).await, shop.boss("rina", Role::Staff).await);
    let accounts = &shop.accounts;
    let (maker, model, _) = market(&shop, &boss).await;
    let seen = version(&shop, maker).await;
    let reference = || Some("letter of 1 December 2026".to_owned());
    let approve = |by: By, seen: Ms, text: Option<String>| {
        accounts.approve_provider(by, maker, seen, text, "from the maker".to_owned())
    };
    assert!(matches!(approve(shop.with_code(&rina), seen, reference()).await, Err(OpsError::OwnerOnly)));
    assert!(matches!(approve(By::operator(&boss.visit), seen, reference()).await, Err(OpsError::CodeNeeded)));
    assert!(matches!(approve(shop.with_code(&boss), seen, Some("x".to_owned())).await, Err(OpsError::Wrong(_))));
    approve(shop.with_code(&boss), seen, reference()).await.unwrap();
    let detail = accounts.provider_detail(maker).await.unwrap();
    assert_eq!((detail.approval_ref, detail.approval_by.as_deref()), (reference(), Some("operator:ayu")));
    approve(shop.with_code(&boss), detail.updated_at, None).await.unwrap();
    assert!(shop.db.store.catalogue().provider(maker).unwrap().approval_ref.is_none());

    // Staff may stop things and end only their own stops, as it was before and while nobody has changed anything since.
    let (staff, owner) = (|| By::operator(&rina.visit), || By::operator(&boss.visit));
    let off = |by: By| accounts.switch_provider_off(by, maker, "many errors".to_owned());
    let refused = |said: Result<(), OpsError>| matches!(said, Err(OpsError::OwnerOnly));
    off(staff()).await.unwrap();
    accounts.switch_provider_on(staff(), maker).await.unwrap();
    assert!(refused(accounts.switch_provider_on(staff(), maker).await), "this was no stop of theirs");
    off(owner()).await.unwrap();
    assert!(refused(accounts.switch_provider_on(staff(), maker).await));
    accounts.switch_provider_on(owner(), maker).await.unwrap();
    off(staff()).await.unwrap();
    approve(shop.with_code(&boss), version(&shop, maker).await, reference()).await.unwrap();
    assert!(refused(accounts.switch_provider_on(staff(), maker).await), "an owner has changed it since");
    let state = |by: By, state| accounts.switch_model(by, model, state);
    let was = shop.db.store.catalogue().models[0].state;
    let other = if was == ModelState::On { ModelState::Hidden } else { ModelState::On };
    state(staff(), ModelState::Off).await.unwrap();
    assert!(refused(state(staff(), other).await), "only as it was before");
    state(staff(), was).await.unwrap();
    state(owner(), ModelState::Off).await.unwrap();
    assert!(refused(state(staff(), was).await));

    // Two presses at the same moment, or two people: what is so already is not done and logged again.
    let logged = "SELECT count(*) FROM audit_log WHERE action IN ('model.switched', 'provider.on', 'provider.off')";
    let lines = shop.db.one::<i64>(logged).await;
    let late = |said: Result<(), OpsError>| matches!(said, Err(OpsError::Changed));
    assert!(late(state(owner(), ModelState::Off).await));
    accounts.switch_provider_on(owner(), maker).await.unwrap_or(());
    let lines = lines.max(shop.db.one::<i64>(logged).await);
    assert!(late(accounts.switch_provider_on(owner(), maker).await));
    off(owner()).await.unwrap();
    assert!(late(off(owner()).await));
    accounts.switch_provider_on(owner(), maker).await.unwrap();
    assert_eq!(shop.db.one::<i64>(logged).await, lines + 2);

    // A refused key is tried again when the provider is switched on.
    let row: i64 = shop.db.one("SELECT id FROM provider_keys").await;
    accounts.provider_key_answered(By::operator(&boss.visit), row, Some("401: no".to_owned())).await.unwrap();
    assert_eq!(accounts.provider_detail(maker).await.unwrap().keys[0].2.as_deref(), Some("401: no"));
    accounts.switch_provider_on(By::operator(&boss.visit), maker).await.unwrap();
    let lines = "SELECT count(*) FROM audit_log WHERE action = 'provider_key.tested'";
    assert_eq!(shop.db.one::<i64>(lines).await, 1);
    accounts.provider_key_answered(By::operator(&boss.visit), row, None).await.unwrap();
    assert_eq!(shop.db.one::<i64>(lines).await, 1, "nothing has changed this time");
    assert_eq!(accounts.provider_detail(maker).await.unwrap().keys[0].1, Some(shop.db.store.now()));

    let wrong = accounts.delete_provider(shop.with_code(&boss), maker, "Maker".to_owned()).await;
    assert_eq!(says(wrong), "Type the name of the provider exactly.");
    accounts.delete_provider(shop.with_code(&boss), maker, "maker".to_owned()).await.unwrap();
    assert_eq!(
        shop.db.one::<i64>("SELECT (SELECT count(*) FROM provider_keys) + (SELECT count(*) FROM routes)").await,
        0
    );
    assert_eq!(says(accounts.provider_detail(maker).await), "The provider was not found.");
    assert!(
        accounts.add_provider(By::operator(&boss.visit), provider("maker"), Vec::new()).await.is_ok(),
        "the name is free"
    );
    let twice = accounts.add_provider(By::operator(&boss.visit), provider("maker"), Vec::new()).await;
    assert_eq!(says(twice), "Another provider has this name.");
    let Err(OpsError::Wrong(fields)) = accounts
        .add_provider(
            By::operator(&boss.visit),
            NewProvider {
                name: String::new(),
                base_url: "ftp://x".to_owned(),
                countries: vec!["Mars".to_owned()],
                policy_date: Some("soon".to_owned()),
                options: json!([]),
                ..provider("")
            },
            Vec::new(),
        )
        .await
    else {
        panic!()
    };
    assert_eq!(fields.len(), 5);
}

#[tokio::test]
async fn par_158_a_price_is_checked_compared_and_never_overwritten() {
    let shop = Shop::new();
    let boss = shop.boss("ayu", Role::Owner).await;
    let by = || By::operator(&boss.visit);
    let accounts = &shop.accounts;
    let (_, model, first) = market(&shop, &boss).await;
    assert_eq!(accounts.newest_price(model).await.unwrap(), Some(first));
    shop.db.later(hours(1));
    assert!(matches!(accounts.set_price(by(), model, price(1_100)).await, Err(OpsError::Changed)));
    let seen = |new: NewPrice, seen: PriceId| NewPrice { seen: Some(seen), ..new };
    let second = accounts.set_price(by(), model, seen(price(1_100), first)).await.unwrap();
    let far = accounts.set_price(by(), model, seen(price(11_000), second)).await;
    assert!(matches!(far, Err(OpsError::CodeNeeded)), "ten times as much");
    shop.db.later(hours(1));
    // The session of a real operator would have ended by now; the rights are what this test is about.
    let third = accounts.set_price(shop.with_code(&boss), model, seen(price(11_000), second)).await.unwrap();
    let past = NewPrice { starts_at: Some(Ms::new(1)), ..seen(price(11_000), third) };
    assert_eq!(says(accounts.set_price(by(), model, past).await), "A price cannot begin in the past.");
    let same_time = NewPrice { starts_at: Some(shop.db.store.now()), ..seen(price(10_000), third) };
    assert!(says(accounts.set_price(by(), model, same_time).await).starts_with("Another price begins"));
    let catalogue = shop.db.store.catalogue();
    assert_eq!(catalogue.model_by_id(model).unwrap().prices.len(), 3);

    let list = DollarPrice { input: "3".to_owned(), output: "15".to_owned(), ..DollarPrice::default() };
    let helped = from_dollars(&list, 16_000, 20).unwrap();
    let new = NewPrice {
        price: helped.price,
        cost: Some(helped.cost),
        source: helped.source,
        starts_at: Some(shop.db.store.now().plus(hours(24))),
        ..seen(price(1), third)
    };
    accounts.set_price(shop.with_code(&boss), model, new).await.unwrap();
    let catalogue = shop.db.store.catalogue();
    let row = catalogue.model_by_id(model).unwrap().prices.last().unwrap();
    assert_eq!((row.price, row.cost), (helped.price, Some(helped.cost)));
    assert_eq!(shop.db.one::<i64>("SELECT source ->> 'rate' FROM prices ORDER BY id DESC LIMIT 1").await, 16_000);
}

/// A typing error in a price of tomorrow never comes into force.
#[tokio::test]
async fn a_price_that_has_not_begun_can_be_corrected_and_withdrawn() {
    let shop = Shop::new();
    let boss = shop.boss("ayu", Role::Owner).await;
    let by = || By::operator(&boss.visit);
    let accounts = &shop.accounts;
    let (_, model, first) = market(&shop, &boss).await;
    let begins = shop.db.store.now().plus(hours(24));
    let at = |input, seen| NewPrice { starts_at: Some(begins), seen: Some(seen), ..price(input) };
    let wrong = accounts.set_price(by(), model, at(150, first)).await.unwrap();
    let right = accounts.set_price(by(), model, at(1_500, wrong)).await.unwrap();
    let planned = || {
        let catalogue = shop.db.store.catalogue();
        catalogue.model_by_id(model).unwrap().prices.iter().map(|p| p.id).collect::<Vec<_>>()
    };
    assert_eq!(planned(), [first, right], "the wrong one is gone before it began");
    let note = || "typed too early".to_owned();
    assert!(matches!(accounts.withdraw_price(by(), model, wrong, note()).await, Err(OpsError::Changed)));
    accounts.withdraw_price(by(), model, right, note()).await.unwrap();
    let catalogue = shop.db.store.catalogue();
    let prices = &catalogue.model_by_id(model).unwrap().prices;
    assert_eq!((prices.len(), prices[1].price), (2, price(1_000).price), "the old price goes on");
    let begun = accounts.withdraw_price(by(), model, first, note()).await;
    assert!(says(begun).starts_with("This price is in force already."));
}

/// PAR-156: ten times off is noticed on every way to it.
#[tokio::test]
async fn a_price_that_looks_like_a_typing_error_needs_a_code() {
    let shop = Shop::new();
    let boss = shop.boss("ayu", Role::Owner).await;
    let by = || By::operator(&boss.visit);
    let accounts = &shop.accounts;
    let (_, model, first) = market(&shop, &boss).await;
    shop.db.later(minutes(1));
    let each = |seen| NewPrice { price: Price::Request { each: Micros::rupiah(1) }, seen: Some(seen), ..price(1) };
    let refused = accounts.set_price(by(), model, each(first)).await;
    assert!(matches!(refused, Err(OpsError::CodeNeeded)), "another unit cannot be compared");
    shop.db.later(hours(1));
    let second = accounts.set_price(shop.with_code(&boss), model, each(first)).await.unwrap();
    shop.db.later(minutes(1));
    let back = NewPrice { seen: Some(second), ..price(100) };
    assert!(matches!(accounts.set_price(by(), model, back).await, Err(OpsError::CodeNeeded)));
    let catalogue = shop.db.store.catalogue();
    let row = catalogue.model_by_id(model).unwrap();
    let doubts = |new: i64, cost: i64, list: i64| {
        price_doubts(row, shop.db.store.now(), &price(new).price, Some(&price(cost).price), Some(&price(list).price))
    };
    assert_eq!(doubts(900, 800, 700), [PriceDoubt::OtherUnit]);
    let earlier = doubts(100, 800, 1_000);
    assert!(earlier.contains(&PriceDoubt::TenTimesEarlier("input")), "{earlier:?}");
    assert!(
        earlier.contains(&PriceDoubt::FarBelowList("input")) && !earlier.contains(&PriceDoubt::FarBelowCost("input"))
    );
    assert!(doubts(100, 1_000, 10).contains(&PriceDoubt::FarBelowCost("input")));
}

#[tokio::test]
async fn a_model_and_a_route_change_only_from_the_newest_page() {
    let shop = Shop::new();
    let (boss, rina) = (shop.boss("ayu", Role::Owner).await, shop.boss("rina", Role::Staff).await);
    let by = || By::operator(&boss.visit);
    let accounts = &shop.accounts;
    let (_, model, _) = market(&shop, &boss).await;
    let facts = ModelChange {
        name: "Sample 1.1".to_owned(),
        maker: "Maker".to_owned(),
        features: vec!["vision".to_owned(), "tools".to_owned(), "vision".to_owned()],
        ..ModelChange::default()
    };
    let seen = accounts.model_version(model).await.unwrap();
    accounts.change_model(by(), model, seen, facts.clone()).await.unwrap();
    assert!(matches!(accounts.change_model(by(), model, seen, facts.clone()).await, Err(OpsError::Changed)));
    let staff = accounts.change_model(By::operator(&rina.visit), model, seen, facts).await;
    assert!(matches!(staff, Err(OpsError::OwnerOnly)));
    let catalogue = shop.db.store.catalogue();
    let changed = catalogue.model("sample-1").unwrap();
    assert_eq!((changed.name.as_str(), changed.features.len()), ("Sample 1.1", 2));

    let route = changed.routes[0].id;
    let cost = Price::Tokens { base: Rates { input: 700, output: 3_500, ..Rates::default() }, long: None };
    let change = RouteChange {
        upstream_model: "sample-1-eu".to_owned(),
        priority: 2,
        weight: 3,
        enabled: true,
        cost: Some(cost),
    };
    let old = accounts.change_route(by(), route, seen, change.clone()).await;
    assert!(matches!(old, Err(OpsError::Changed)));
    let seen = accounts.model_version(model).await.unwrap();
    accounts.change_route(by(), route, seen, change).await.unwrap();
    let logged: String = shop.db.one("SELECT before_json || after_json FROM audit_log ORDER BY id DESC LIMIT 1").await;
    assert!(logged.contains(r#""priority":1"#) && logged.contains(r#""priority":2"#) && !logged.contains("enabled"));
    let catalogue = shop.db.store.catalogue();
    let route_now = &catalogue.model("sample-1").unwrap().routes[0];
    assert_eq!(
        (route_now.upstream_model.as_str(), route_now.weight, route_now.cost.is_some()),
        ("sample-1-eu", 3, true)
    );
    let wrong = RouteChange { upstream_model: "a b".to_owned(), priority: -1, weight: 0, ..RouteChange::default() };
    let seen = accounts.model_version(model).await.unwrap();
    let Err(OpsError::Wrong(fields)) = accounts.change_route(by(), route, seen, wrong).await else { panic!() };
    assert_eq!(fields.len(), 3);
    assert_eq!(says(accounts.remove_route(by(), 99).await), "The route was not found.");
    assert_eq!(says(accounts.switch_model(by(), ModelId(99), ModelState::Off).await), "The model was not found.");
}
