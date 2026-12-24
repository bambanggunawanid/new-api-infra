//! Small cases: new accounts, other people's things, payments, models.

use std::time::Duration;

use blance_common::{Id, Ms, random_base62};
use blance_money::Ask;
use blance_shapes::OrderState;
use blance_store::ledger::{self, Admission, Credit, CreditFrom, Refusal};
use blance_store::names::StateBy;
use blance_store::switches::Target;
use blance_store::{StoreError, settings};
use blance_testkit::{Played, TestDb};
use blance_views::{Entry, Low, Period, Problem, RequestFilter, RequestPage, StatusWord};
use serde_json::json;

use crate::shop::{Shop, shop, shop_with};
use crate::{RP, shown};

const HOUR: u64 = 3_600;

#[tokio::test]
async fn par_034_a_new_account_sees_three_steps() {
    let db = TestDb::new();
    let budi = db.customer_with("budi", |new| new.verified = false).await;
    let who = budi.customer.clone();
    let home = db.read(move |c| blance_views::home(c, &who)).await;
    let steps = home.steps.unwrap();
    assert_eq!((steps.credit, steps.key, home.status.is), (false, false, StatusWord::Ready));
    assert_eq!((home.floor.days.len(), home.floor.too_early, home.low), (1, true, Some(Low::Empty)));
    assert_eq!(home.problems, [Problem::NoEmail]);
    let who = budi.customer.clone();
    assert_eq!(db.read(move |c| blance_views::frame(c, &who)).await.low, None, "the steps say it already");

    let shop = shop().await;
    let steps = shop.home().await.steps.unwrap();
    assert!(steps.credit && steps.key);
    shop.db.request(&shop.key, &shop.model, 10).await;
    assert_eq!(shop.home().await.steps, None);
}

#[tokio::test]
async fn the_status_says_why_nothing_works() {
    let shop = shop().await;
    shop.db.request(&shop.key, &shop.model, 10).await;
    assert_eq!(shop.home().await.status.is, StatusWord::Working);
    shop.switch(Target::Model(shop.model.id)).await;
    let problems = shop.home().await.problems;
    assert!(matches!(&problems[..], [Problem::ModelDown { model, says: Some(_), .. }] if model == "claude-sonnet-5-6"));
    shop.switch(Target::All).await;
    let paused = shop.home().await.status;
    assert_eq!((paused.is, paused.says.as_deref()), (StatusWord::Paused, Some("We are working on it.")));
    let who = shop.rina.customer.clone();
    assert!(shop.db.read(move |c| blance_views::frame(c, &who)).await.paused_since.is_some());
    shop.db.sql("UPDATE users SET state = 'frozen'").await;
    assert_eq!(shop.home().await.status.is, StatusWord::OnHold);
}

#[tokio::test]
async fn par_006_and_007_the_banner_comes_below_three_days_and_when_nothing_is_left() {
    let shop = shop().await;
    shop.db.request(&shop.key, &shop.model, 49_000).await;
    shop.db.later(Duration::from_secs(3 * 86_400));
    assert_eq!(shop.home().await.low, None, "seven days at Rp 7.000 a day");
    let more = shop.db.key(&shop.rina).await;
    for (cost, low) in [(20_000, None), (5_000, Some(2)), (5_000, Some(1))] {
        shop.db.request(&more, &shop.model, cost).await;
        assert_eq!(shop.home().await.low, low.map(|days| Low::Days { days }), "three days are enough, two are not");
    }
    shop.db.request(&more, &shop.model, 20_000).await;
    let low = shop.home().await;
    assert_eq!((low.low, shown(low.balance.balance_idr_micro)), (Some(Low::Days { days: 0 }), "Rp 1.000".to_owned()));
    let last = shop.db.key(&shop.rina).await;
    shop.db.request(&last, &shop.model, 1_000).await;
    let empty = shop.home().await;
    assert_eq!((empty.low, empty.status.is), (Some(Low::Empty), StatusWord::Refusing));
}

#[tokio::test]
async fn nobody_sees_what_belongs_to_somebody_else() {
    let shop = shop().await;
    let db = &shop.db;
    db.request(&shop.key, &shop.model, 500).await;
    let order = db.order(&shop.rina).await;
    let request = db.one::<Id<blance_common::Req>>("SELECT public_id FROM requests").await;
    let budi = db.customer("budi").await.customer;
    fn is_hidden<T>(result: &Result<T, StoreError>) -> bool {
        matches!(result, Err(StoreError::NotFound(_)))
    }
    let (me, key) = (budi.clone(), shop.key.id);
    assert!(is_hidden(&db.store.read(move |c| blance_views::key(c, &me, key, 7)).await));
    let me = budi.clone();
    assert!(is_hidden(&db.store.read(move |c| blance_views::key_floor(c, &me, key)).await));
    let me = budi.clone();
    assert!(is_hidden(&db.store.read(move |c| blance_views::request(c, &me, request)).await));
    let me = budi.clone();
    assert!(is_hidden(&db.store.read(move |c| blance_views::receipt(c, &me, request)).await));
    let me = budi.clone();
    assert!(is_hidden(&db.store.read(move |c| blance_views::payment(c, &me, order)).await));
    let me = budi.clone();
    let filter = RequestFilter { key: Some(key), ..RequestFilter::default() };
    let list = db.read(move |c| blance_views::requests(c, &me, &filter, None, 50)).await;
    assert_eq!((list.totals.sent(), list.groups.len()), (0, 0));
    let me = budi.clone();
    assert!(db.read(move |c| blance_views::find(c, &me, &request.to_string())).await.is_empty());
}

#[tokio::test]
async fn a_deleted_key_stays_in_the_sums() {
    let shop = shop().await;
    let (db, key) = (&shop.db, shop.key.clone());
    db.request(&key, &shop.model, 700).await;
    db.write(move |tx| ledger::close_key(tx, key.row, StateBy::Customer, None)).await;
    let home = shop.home().await;
    assert_eq!((home.floor.keys[0].id, home.counts.all), (shop.key.id, 0));
    let list = shop.requests(RequestFilter { key: Some(shop.key.id), ..RequestFilter::default() }).await;
    assert_eq!(shown(list.totals.usage.cost_idr_micro), "Rp 700");
    let request = db.one("SELECT public_id FROM requests").await;
    let who = shop.rina.customer.clone();
    let RequestPage::Request(page) = db.read(move |c| blance_views::request(c, &who, request)).await else {
        panic!("it ran")
    };
    assert_eq!((page.key, page.receipt.request.key_name.as_str()), (None, "my-app"));
}

#[tokio::test]
async fn requests_that_were_purged_stay_in_usage_and_statement() {
    let shop = shop().await;
    let db = &shop.db;
    db.request(&shop.key, &shop.model, 4_000).await;
    db.later(Duration::from_secs(401 * 86_400));
    blance_store::purge::run(&db.store).await.unwrap();
    db.request(&shop.key, &shop.model, 50).await;
    assert_eq!(db.one::<i64>("SELECT count(*) FROM requests").await, 1);
    let list = shop.requests(RequestFilter { period: Period::All, ..RequestFilter::default() }).await;
    assert_eq!(shown(list.totals.usage.cost_idr_micro), "Rp 50", "the totals are those of the list");
    assert!(!list.bars_are_hours);
    let who = shop.rina.customer.clone();
    let usage =
        db.read(move |c| blance_views::usage(c, &who, Period::All, blance_views::GroupBy::Model, None, None)).await;
    assert_eq!(shown(usage.total.cost_idr_micro), "Rp 4.050");
    let who = shop.rina.customer.clone();
    let statement = db.read(move |c| blance_views::statement(c, &who, Period::All)).await;
    assert_eq!((statement.lines.len(), shown(statement.closing_idr_micro)), (3, "Rp 95.950".to_owned()));
    let who = shop.rina.customer.clone();
    let floor = db.read(move |c| blance_views::floor(c, &who)).await;
    assert_eq!((floor.difference(), shown(floor.before_idr_micro)), (RP(0), "Rp 4.000".to_owned()));
    let settings = db.store.settings();
    assert!(settings.requests_from > Ms::new(0));
    assert!(settings::KEYS.len() > 20);
}

#[tokio::test]
async fn payments_need_the_customer_while_something_can_happen() {
    let shop = shop().await;
    let db = &shop.db;
    let made = async |state: &'static str| {
        db.later(Duration::from_secs(1));
        db.order_with(&shop.rina, |new| new.state = state).await
    };
    let failed = made("failed").await;
    let problems = shop.home().await.problems;
    assert!(matches!(&problems[..], [Problem::PaymentFailed { order }] if order.id == failed && order.started));
    let review = made("needs_review").await;
    let waiting = made("pending").await;
    let problems = shop.home().await.problems;
    let [Problem::PaymentWaiting { order }, Problem::PaymentChecked { order: checked }] = &problems[..] else {
        panic!("{problems:#?}")
    };
    assert_eq!((order.id, checked.id), (waiting, review));
    db.later(Duration::from_secs(3_600));
    assert_eq!(shop.home().await.problems.len(), 1, "nobody can pay any more");
    db.paid(waiting).await;
    db.sql(format!("UPDATE orders SET state = 'reversed', taken_back = 10000000000 WHERE id = '{waiting}'")).await;
    let who = shop.rina.customer.clone();
    let payment = db.read(move |c| blance_views::payment(c, &who, waiting)).await;
    assert_eq!((payment.state, payment.partly), (OrderState::Reversed, true));
}

#[tokio::test]
async fn par_097_only_models_this_customer_may_use_are_listed() {
    let shop = shop().await;
    let db = &shop.db;
    let models = async || {
        let who = db.customer_now(shop.rina.user).await;
        db.read(move |c| blance_views::models(c, &who, who.country)).await
    };
    assert!(models().await[0].available);
    let new = db.provider_with("New", |new| new.approved = false).await;
    db.model("not-approved", new).await;
    let far = db.provider_with("Far", |new| new.countries = vec!["SG".to_owned()]).await;
    db.model("not-here", far).await;
    let near = db.provider_with("Near", |new| new.countries = vec!["ID".to_owned()]).await;
    db.model("here", near).await;
    let off = db.provider_with("Off", |new| new.state = "off").await;
    db.model("switched-off", off).await;
    let ids = |cards: Vec<blance_shapes::ModelCard>| cards.into_iter().map(|c| c.id).collect::<Vec<_>>();
    assert_eq!(ids(models().await), ["claude-sonnet-5-6", "here"]);
    db.sql("UPDATE users SET restricted_owner = NULL").await;
    assert_eq!(ids(models().await), ["claude-sonnet-5-6"], "not asked yet is not a yes");
    db.sql("UPDATE users SET internal = 1, restricted_owner = 0").await;
    assert_eq!(ids(models().await), ["claude-sonnet-5-6", "here", "not-approved"]);
    shop.switch(Target::Provider(shop.model.provider)).await;
    assert!(!models().await[0].available);
    assert!(matches!(
        db.store.read(|c| blance_views::estimate(c, "nothing", 1, 1, 1)).await,
        Err(StoreError::NotFound(_))
    ));
}

#[tokio::test]
async fn a_page_reads_as_json_the_way_templates_expect_it() {
    let shop = shop().await;
    let db = &shop.db;
    let usage = blance_money::Usage { output: 12, ..Default::default() };
    let played = Played::ok(db.store.now(), &shop.key, &shop.model, usage, RP(12));
    db.play(vec![played]).await;
    let list = json!(shop.requests(RequestFilter::default()).await);
    let row = &list["groups"][0]["rows"][0];
    assert_eq!((row["cost_idr_micro"].as_i64(), row["tile"].as_i64()), (Some(12_000_000), Some(0)));
    assert_eq!(
        (&list["totals"]["requests"], &list["totals"]["refused"], &list["next"]),
        (&json!(1), &json!(0), &json!(null))
    );
    let home = json!(shop.home().await);
    assert_eq!((&home["status"]["is"], &home["keys"][0]["name"]), (&json!("working"), &json!("my-app")));
    let Entry::Request(line) = &shop.home().await.finished[0] else { panic!("it ran") };
    assert_eq!((line.request.first_token_ms, line.request.total_ms), (Some(400), Some(2_000)));
}

#[tokio::test]
async fn an_account_whose_key_is_refused_for_eight_hours_is_not_a_new_one() {
    let shop = shop().await;
    for _ in 0..3 {
        shop.db.request(&shop.key, &shop.model, 10_000).await;
    }
    assert_eq!(shop.home().await.status.is, StatusWord::Working);
    for _ in 0..8 {
        shop.db.later(Duration::from_secs(HOUR));
        shop.refuse(&shop.key, vec![shop.db.store.now()]).await;
    }
    let home = shop.home().await;
    assert_eq!(home.steps, None);
    assert_eq!(home.status.is, StatusWord::Working, "three answers were paid");
    let ended = Ms::new(shop.db.store.now().get() - 8 * 3_600_000);
    assert_eq!(home.status.last_answer_at, Some(ended));
}

#[tokio::test]
async fn an_empty_account_that_keeps_asking_is_refusing_and_not_ready() {
    let shop = shop_with(5_000).await;
    shop.db.request(&shop.key, &shop.model, 5_000).await;
    assert_eq!(shop.home().await.status.is, StatusWord::Refusing);
    for _ in 0..8 {
        shop.db.later(Duration::from_secs(HOUR));
        shop.refuse(&shop.key, vec![shop.db.store.now()]).await;
    }
    assert_eq!(shop.home().await.status.is, StatusWord::Refusing);
}

#[tokio::test]
async fn par_097_somebody_with_only_the_gift_does_not_see_models_the_gift_cannot_pay() {
    let db = TestDb::new();
    let rina = db.customer("rina").await;
    let provider = db.provider_with("Anthropic", |_| ()).await;
    db.model_with("small", provider, |new| new.features.push("gift".to_owned())).await;
    let model = db.model("large", provider).await;
    let user = rina.user;
    db.write(move |tx| {
        ledger::credit(tx, &Credit { user, from: CreditFrom::Welcome, amount: RP(10_000), actor: "system".to_owned() })
            .map_err(|error| StoreError::Unreadable(error.to_string()))
    })
    .await;
    let key = db.key(&rina).await;
    let shop = Shop { db, rina, key, model };
    let ask = Ask { input: RP(1), output_rate: 1, asked: 10, floor: 10 };
    assert_eq!(shop.ask(&shop.key, ask).await, Admission::Refused(Refusal::GiftOnly));
    let who = shop.rina.customer.clone();
    let models = shop.db.read(move |c| blance_views::models(c, &who, who.country)).await;
    let usable: Vec<_> = models.iter().filter(|card| card.available).map(|card| card.id.as_str()).collect();
    assert_eq!(usable, ["small"], "every request to 'large' is refused with model_not_allowed");
}

#[tokio::test]
async fn a_model_that_its_maker_switched_off_is_announced_as_gone() {
    let shop = shop().await;
    shop.db.request(&shop.key, &shop.model, 10).await;
    let days = |n: i64| shop.db.store.now().get() + n * 86_400_000;
    let says = async |at: i64, state: &str| {
        shop.db.sql(format!("UPDATE models SET retires_at = {at}, state = '{state}'")).await;
        let problems = shop.home().await.problems;
        problems.iter().map(|p| json!(p)["is"].as_str().unwrap().to_owned()).collect::<Vec<_>>()
    };
    assert_eq!(says(days(10), "on").await, ["model_retires"]);
    assert_eq!(says(days(-2), "off").await, ["model_retired"]);
    assert!(says(days(-2), "on").await.is_empty(), "it still works");
    assert!(says(days(40), "on").await.is_empty(), "there is time");
}

#[tokio::test]
async fn no_forecast_of_the_account_before_two_whole_days() {
    let shop = shop().await;
    shop.db.later(Duration::from_secs(59 * 60));
    shop.db.request(&shop.key, &shop.model, 1_000).await;
    shop.db.later(Duration::from_secs(47 * HOUR + 60));
    assert!(shop.key_floor(&shop.key).await.too_early);
    assert!(shop.floor().await.too_early, "the only spending is 47 hours and one minute old");
    shop.db.later(Duration::from_secs(59 * 60));
    assert!(!shop.key_floor(&shop.key).await.too_early);
    assert!(!shop.floor().await.too_early);
}

#[tokio::test]
async fn a_statement_of_all_time_knows_gifts_imports_and_what_was_taken() {
    let shop = shop().await;
    let user = shop.rina.user;
    shop.db.request(&shop.key, &shop.model, 700).await;
    shop.db
        .write(move |tx| {
            for (from, amount) in [(CreditFrom::Welcome, 5_000), (CreditFrom::Import { old_id: 7 }, 1_234)] {
                ledger::credit(tx, &Credit { user, from, amount: RP(amount), actor: "system".to_owned() })
                    .map_err(|error| StoreError::Unreadable(error.to_string()))?;
            }
            let why = ledger::DebitFor::Take { form: random_base62(22), note: 1 };
            ledger::debit(tx, &ledger::Debit { user, why, amount: RP(34), actor: "operator:x".to_owned() })
                .map_err(|error| StoreError::Unreadable(error.to_string()))?;
            Ok(())
        })
        .await;
    let who = shop.rina.customer.clone();
    let statement = shop.db.read(move |c| blance_views::statement(c, &who, Period::All)).await;
    assert_eq!(
        (
            statement.opening_idr_micro,
            statement.came_in_idr_micro,
            statement.taken_idr_micro,
            statement.spent_idr_micro
        ),
        (RP(0), RP(106_234), RP(34), RP(700))
    );
    assert_eq!(statement.closing_idr_micro, RP(105_500));
}

#[tokio::test]
async fn a_model_is_listed_with_the_endpoints_that_answer_and_with_every_price_it_charges() {
    use blance_shapes::Endpoint::{Chat, Messages, Responses};
    let shop = shop().await;
    let db = &shop.db;
    for (slug, preset, options) in [
        ("only-chat", "gemini", json!({})),
        ("everywhere", "openai", json!({})),
        ("nowhere", "openai", json!({"endpoints": ["embeddings"]})),
    ] {
        let provider = db
            .provider_with(slug, |new| (new.wire, new.preset, new.options) = ("openai", preset.into(), options.clone()))
            .await;
        db.model(slug, provider).await;
    }
    db.sql(
        "INSERT INTO prices (model_id, starts_at, input, output, write_5m, write_1h, read, long_over, long_input, long_output,
                             long_write_5m, long_write_1h, long_read, created_at, created_by)
         SELECT id, 1, 2, 9, 3, 4, 1, 100000, 6, 18, 8, 9, 5, 0, 'operator:test' FROM models WHERE slug = 'only-chat'",
    )
    .await;
    let who = shop.rina.customer.clone();
    let cards = db.read(move |c| blance_views::models(c, &who, who.country)).await;
    let endpoints = |id: &str| cards.iter().find(|c| c.id == id).map(|c| c.endpoints.clone());
    assert_eq!(endpoints("only-chat"), Some(vec![Chat]));
    assert_eq!(endpoints("everywhere"), Some(vec![Messages, Chat, Responses]));
    assert_eq!(endpoints("nowhere"), None, "a model that answers nowhere is not for sale");
    let price = &cards.iter().find(|c| c.id == "only-chat").unwrap().price;
    let long = [
        price.long_cache_write_5m_idr_per_mtok,
        price.long_cache_write_1h_idr_per_mtok,
        price.long_cache_read_idr_per_mtok,
    ];
    assert_eq!(long, [Some(8), Some(9), Some(5)]);
}
