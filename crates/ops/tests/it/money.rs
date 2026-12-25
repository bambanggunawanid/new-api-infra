//! Payments: decisions, taking back, alerts, payments without an order, codes, margin.

use blance_accounts::Role;
use blance_common::{Country, Network, OrderId};
use blance_money::Micros;
use blance_pay::NewOrder;
use blance_store::names::PayMethod;
use blance_testkit::pay::PayState;
use blance_testkit::{Buyer, serve};

use crate::console::Console;

const LOST: &str = "TU-20261220-ABCDEF";

impl Console {
    /// The provider sends its message about a payment to our website.
    async fn told_by(&self, provider: &str, order: &str) {
        let web = serve(blance_pay::routes(self.pay.clone())).await;
        let callback = if provider == "tripay" { self.tripay.callback(order) } else { self.oxapay.callback(order) };
        callback.to(&format!("{}/api/pay/webhook/{provider}", web.url())).send().await;
    }

    /// A crypto order of Rp 100.000 of which nine tenths arrived.
    async fn short(&self, buyer: &Buyer) -> OrderId {
        let new = NewOrder {
            method: PayMethod::Crypto,
            rupiah: 100_000,
            channel: None,
            email: None,
            phone: None,
            accepts_notice: true,
            form: blance_common::random_base62(22),
        };
        let from = Network { country: Country::parse("SG"), ..Network::local() };
        let id = self.pay.start(&buyer.customer, new, &from).await.unwrap().id;
        self.oxapay.receives(id.as_str(), 9_000);
        self.oxapay.pay(id.as_str());
        self.told_by("oxapay", id.as_str()).await;
        id
    }

    async fn balance_of(&self, buyer: &Buyer) -> i64 {
        self.count(&format!("SELECT balance / 1000000 FROM wallets WHERE user_id = {}", buyer.user.0)).await
    }
}

#[tokio::test]
async fn an_underpaid_order_is_credited_with_what_arrived_or_whole_with_a_code() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let budi = console.db.customer("budi").await;
    let order = console.short(&budi).await;
    let path = format!("/money/{order}");
    let page = ayu.page(&path).await;
    assert!(page.words("h1").contains("arrived for a Rp 100.000 order"), "{}", page.words("h1"));
    assert_eq!(page.attribute("input[name=decision][checked]", "value").as_deref(), Some("arrived"));
    let decide = format!("{path}/decide");
    let nothing = ayu.post(&decide, &[("decision", "arrived"), ("note", ""), ("go", "review")]).await;
    assert_eq!((nothing.status, nothing.has("#note-error")), (422, true));
    let review = ayu.post(&decide, &[("decision", "arrived"), ("note", "the fee"), ("go", "review")]).await;
    review.is_right(&decide);
    assert!(!review.has("#code"), "the provider confirmed this much");
    let arrived = review.attribute("input[name=arrived]", "value").unwrap();
    let back = ayu.post(&decide, &[("decision", "arrived"), ("note", "the fee"), ("go", "back")]).await;
    assert_eq!(back.words("#note"), "the fee");
    // More has arrived since the page was drawn: nothing happens.
    let old = [("decision", "arrived"), ("arrived", "1"), ("note", "the fee"), ("go", "do"), ("_once", "a")];
    assert_eq!(ayu.post(&decide, &old).await.status, 409);
    let form =
        [("decision", "arrived"), ("arrived", arrived.as_str()), ("note", "the fee"), ("go", "do"), ("_once", "b")];
    let done = ayu.post(&decide, &form).await;
    assert_eq!(done.status, 303);
    assert!(ayu.page(&path).await.words(".flash").contains("was added to budi"));
    ayu.post(&decide, &form).await;
    assert_eq!(console.balance_of(&budi).await.to_string(), arrived);

    let second = console.short(&budi).await;
    let decide = format!("/money/{second}/decide");
    let form = [("decision", "whole"), ("note", "a gift"), ("go", "do"), ("_once", "c")];
    let without = ayu.post(&decide, &form).await;
    assert_eq!((without.status, without.has("#code-error")), (422, true));
    assert_eq!(without.attribute("main .decision input[name=_once]", "value").as_deref(), Some("c"));
    let code = ayu.code();
    assert_eq!(ayu.post(&decide, &[&form[..], &[("code", &code)]].concat()).await.status, 303);
    assert_eq!(console.balance_of(&budi).await, 100_000 + arrived.parse::<i64>().unwrap());
    console.db.is_sound().await;
}

#[tokio::test]
async fn an_order_is_closed_with_the_credit_that_was_already_added_by_hand() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let budi = console.db.customer("budi").await;
    let order = console.short(&budi).await;
    ayu.act(&format!("/customers/{}/add", budi.id), &[("amount", "90.000"), ("note", "it did not come by itself")])
        .await;
    let page = ayu.page(&format!("/money/{order}")).await;
    let entry = page.attribute("#linked option:nth-child(2)", "value").expect("the credit by hand is offered");
    let decide = format!("/money/{order}/decide");
    let review =
        ayu.post(&decide, &[("decision", "close"), ("linked", &entry), ("note", "done"), ("go", "review")]).await;
    assert!(review.words(".decision").contains("Rp 90.000 added by ayu"), "{}", review.words(".decision"));
    let done = ayu
        .post(&decide, &[("decision", "close"), ("linked", &entry), ("note", "done"), ("go", "do"), ("_once", "a")])
        .await;
    assert_eq!(done.status, 303);
    let page = ayu.page(&format!("/money/{order}")).await;
    assert!(page.words("main").contains("Closed"));
    assert!(!page.has("input[value=close]"), "closed once is enough");
    let odd = ayu.post(&decide, &[("decision", "everything"), ("note", "why"), ("go", "review")]).await;
    assert_eq!(odd.status, 422);
}

#[tokio::test]
async fn credit_of_a_payment_is_taken_back_as_far_as_it_is_there() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let budi = console.db.customer("budi").await;
    let order = console.db.order(&budi).await;
    assert_eq!(ayu.get(&format!("/money/{order}/take-back")).await.status, 422, "nothing was credited yet");
    console.db.paid(order).await;
    let path = format!("/money/{order}/take-back");
    let page = ayu.page(&path).await;
    assert_eq!(page.attribute("#amount", "value").as_deref(), Some("50.000"));
    let too_much = ayu.post(&path, &[("amount", "50.001"), ("note", "all"), ("go", "review")]).await;
    assert!(too_much.problems().contains("Only Rp 50.000"), "{}", too_much.problems());
    let said = ayu.act(&path, &[("amount", "20.000"), ("note", "a part went back")]).await;
    assert!(said.contains("Rp 20.000 was taken back from budi"), "{said}");
    let stale = page.form(&[("amount", "10.000"), ("note", "again"), ("code", &ayu.code())]);
    assert_eq!(ayu.send_form(&path, &stale, "do").await.status, 409, "another operator was faster");
    assert_eq!(console.balance_of(&budi).await, 30_000);
    // Something is held now, so less is free than is left.
    let key = console.db.key(&budi).await;
    let provider = console.db.provider("maker", "https://api.example.com", "sk-1").await;
    let model = console.db.model("sonnet", provider).await;
    console.db.hold(&key, &model, 25_000).await;
    let review = ayu.post(&path, &[("amount", "30.000"), ("note", "the rest"), ("go", "review")]).await;
    assert!(review.words("main").contains("so no more than that is taken"));
    let said = ayu.act(&path, &[("amount", "30.000"), ("note", "the rest")]).await;
    assert!(said.contains("Rp 5.000 was taken back. More was not free any more."), "{said}");
    assert!(ayu.page(&format!("/money/{order}")).await.words("main").contains("Partly reversed"));
    console.db.is_sound().await;
}

#[tokio::test]
async fn the_provider_is_asked_again_and_an_alert_is_cleared() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let budi = console.db.customer("budi").await;
    let order = console.short(&budi).await;
    let path = format!("/money/{order}");
    assert_eq!(ayu.post(&format!("{path}/ask"), &[]).await.status, 303);
    assert!(!ayu.page(&path).await.words(".flash").is_empty());
    let unknown = console.db.order(&budi).await;
    ayu.post(&format!("/money/{unknown}/ask"), &[]).await;
    let page = ayu.page(&format!("/money/{unknown}")).await;
    assert!(page.words(".flash").contains("gave no useful answer"), "{}", page.words(".flash"));
    assert_eq!(ayu.get(&format!("{path}/clear-alert")).await.status, 404, "there is none");
    console.db.sql(format!("UPDATE orders SET alert = 'The provider gave it back.' WHERE id = '{order}'")).await;
    assert!(ayu.page("/money?state=alert").await.words("tbody").contains(order.as_str()));
    let without = ayu.post(&format!("{path}/clear-alert"), &[("note", "")]).await;
    assert_eq!((without.status, without.has("#note-error")), (422, true));
    assert!(ayu.act(&format!("{path}/clear-alert"), &[("note", "settled with them")]).await.contains("cleared"));
    assert!(ayu.page("/money?state=alert").await.words("main").contains("No payment fits this filter."));
}

#[tokio::test]
async fn a_payment_without_an_order_finds_its_customer_or_leaves_the_list() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let budi = console.db.customer("budi").await;
    console.tripay.add(LOST, 250_000, PayState::Paid);
    console.tripay.add("INV-77", 80_000, PayState::Paid);
    console.told_by("tripay", LOST).await;
    console.told_by("tripay", "INV-77").await;
    let page = ayu.page("/money/unknown").await;
    assert!(page.words("h1").contains("2 payments without an order"));
    let assign = page.attribute("a[href^='/money/unknown/assign']", "href").unwrap();
    let nobody = ayu
        .post(
            "/money/unknown/assign",
            &[&ids(&assign)[..], &[("customer", "bud"), ("note", "a receipt"), ("go", "review")]].concat(),
        )
        .await;
    assert_eq!((nobody.status, nobody.has("#customer-error")), (422, true), "half a name is nobody");
    let fields = [&ids(&assign)[..], &[("customer", "budi"), ("note", "a receipt")]].concat();
    let said = ayu.act(&assign, &fields).await;
    assert!(said.contains("belongs to budi now"), "{said}");
    assert_eq!(console.balance_of(&budi).await, 250_000);
    let page = ayu.page("/money/unknown").await;
    assert!(!page.has("a[href^='/money/unknown/assign']"), "a number of another shop cannot be given away");
    let settle = page.attribute("a[href^='/money/unknown/settle']", "href").unwrap();
    ayu.act(&settle, &[&ids(&settle)[..], &[("note", "the other shop")]].concat()).await;
    assert!(ayu.page("/money/unknown").await.words("h1").contains("Every payment has its order."));
}

/// The field `id` that stands in an address, as the hidden field of the form has it.
fn ids(address: &str) -> [(&'static str, &'static str); 1] {
    let id = address.split_once("id=").unwrap().1;
    let id = url::form_urlencoded::parse(format!("id={id}").as_bytes()).next().unwrap().1.into_owned();
    [("id", Box::leak(id.into_boxed_str()))]
}

#[tokio::test]
async fn the_providers_lists_are_compared_from_a_day_on() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let now = console.db.store.now();
    console.db.write(move |tx| blance_pay::ask_for_reconcile(tx, now)).await;
    assert!(ayu.page("/money/unknown").await.words("main").contains("New payments wait"));
    console.tripay.add(LOST, 250_000, PayState::Paid);
    let wrong = ayu.post("/money/compare", &[("from", "2030-01-01")]).await;
    assert_eq!((wrong.status, wrong.has("#from-error")), (422, true));
    let said = ayu.act("/money/compare", &[("from", "2026-12-20")]).await;
    assert!(said.contains("1 unknown"), "{said}");
    assert!(!ayu.page("/money/unknown").await.words("main").contains("New payments wait"));
    let skipped = ayu.post("/money/compare/skip", &[("note", "compared by hand")]).await;
    assert!(matches!(skipped.status, 303 | 422));
}

/// PAR-141, PAR-142.
#[tokio::test]
async fn codes_are_shown_once_and_switched_by_their_last_characters() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let wrong = [("name", ""), ("count", "101"), ("amount", "x"), ("last_day", "2020-01-01"), ("go", "review")];
    let answer = ayu.post("/money/codes/new", &wrong).await;
    assert_eq!((answer.status, answer.count(".error")), (422, 4), "{}", answer.problems());
    let form = [("name", "=Meetup"), ("count", "3"), ("amount", "50.000"), ("last_day", "2026-12-31")];
    let review = ayu.post("/money/codes/new", &[&form[..], &[("go", "review")]].concat()).await;
    assert!(review.words("main").contains("Rp 150.000") && review.has("#code"));
    let code = ayu.code();
    let made =
        ayu.post("/money/codes/new", &[&form[..], &[("go", "do"), ("_once", "a"), ("code", &code)]].concat()).await;
    assert_eq!(made.status, 200, "{}", made.problems());
    made.is_right("codes made");
    let shown = made.words("#codes");
    assert_eq!(shown.split(' ').count(), 3);
    let codes: Vec<&str> = shown.split(' ').collect();
    let fields: Vec<(&str, &str)> =
        codes.iter().map(|code| ("codes", *code)).chain([("name", "=Meetup"), ("each", "50000")]).collect();
    let file = ayu.post("/money/codes/file", &fields).await;
    assert!(file.html.contains(codes[0]) && !file.html.contains("\n=Meetup"), "no cell is a formula: {}", file.html);

    let page = ayu.page("/money/codes").await;
    assert!(page.words("h1").contains("3 codes can still be redeemed") && !page.html.contains(codes[0]));
    let id = console.count("SELECT max(id) FROM topup_codes").await;
    for (change, said) in [("off", "is off"), ("on", "works again"), ("off", "is off"), ("delete", "is deleted")] {
        assert!(ayu.act(&format!("/money/codes/{id}/{change}"), &[]).await.contains(said), "{change}");
    }
    assert_eq!(ayu.get(&format!("/money/codes/{id}/on")).await.status, 404);
    assert!(ayu.page("/money/codes?state=used").await.words("main").contains("No code fits this."));
    let staff = console.person("citra", Role::Staff).await;
    assert_eq!(staff.get("/money/codes/new").await.status, 403, "only owners make credit out of nothing");
}

#[tokio::test]
async fn the_margin_of_a_month_says_when_a_cost_is_not_known() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let provider = console.db.provider("maker", "https://api.example.com", "sk-1").await;
    let known = console.db.model("known", provider).await;
    let free = console.db.model_with("unknown-cost", provider, |new| new.cost = serde_json::json!({})).await;
    let budi = console.db.customer_with("budi", |new| new.credit = Micros::rupiah(40_000)).await;
    let key = console.db.key(&budi).await;
    console.db.request(&key, &known, 10_000).await;
    console.db.request(&key, &free, 1_000).await;
    let page = ayu.page("/money/margin").await;
    assert!(page.words("h1").contains("kept in December 2026"), "{}", page.words("h1"));
    let words = page.words("main");
    assert!(words.contains("not known") && words.contains("less is kept than it says"), "{words}");
    let before = ayu.page("/money/margin?month=2026-11").await;
    assert!(before.words("main").contains("Nothing was spent in November 2026."));
    assert!(before.words("h1").contains("November 2026"));
    assert!(
        ayu.page("/money/margin?month=2031-01").await.words("h1").contains("December 2026"),
        "no month of the future"
    );
}
