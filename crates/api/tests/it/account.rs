//! What a program reads, with the client library that the command line and the desktop app use.

use blance_client::{By, RequestQuery, UsageQuery};
use blance_money::Micros;
use blance_shapes::{Code, RequestState, Scope};
use blance_testkit::{Sample, TestDb};
use reqwest::Method;

use crate::world::{RP, World};

async fn sample() -> (World, Sample, String) {
    let db = TestDb::new();
    let sample = db.sample().await;
    let world = World::on(db).await;
    let token = world.token(&sample.rina, &Scope::ALL, 100_000).await;
    (world, sample, token)
}

/// PAR-259: programs have an API of their own, with a version in its address.
#[tokio::test]
async fn clients_7_a_program_reads_the_same_numbers_as_the_dashboard() {
    let (world, sample, token) = sample().await;
    let account = world.account(&token);
    let me = account.me().await.unwrap();
    assert_eq!((me.id, me.email.as_deref()), (sample.rina.id, Some(sample.rina.email.as_str())));
    assert_eq!((me.time_zone.as_str(), me.scopes, me.device), ("Asia/Jakarta", Scope::ALL.to_vec(), None));

    let balance = account.balance().await.unwrap();
    assert_eq!(balance.balance_idr_micro, world.db.one::<Micros>("SELECT balance FROM wallets").await);
    assert_eq!((balance.held_idr_micro, balance.running_requests), (RP(2_880), 3));
    assert_eq!(balance.free_idr_micro, balance.balance_idr_micro - balance.held_idr_micro);

    let floor = account.floor(None).await.unwrap();
    assert_eq!((floor.free_idr_micro, floor.difference()), (balance.free_idr_micro, Micros::ZERO));
    let one = account.floor(Some(sample.staging.id)).await.unwrap();
    assert_eq!(one.keys.iter().map(|key| key.id).collect::<Vec<_>>(), [sample.staging.id]);

    let models = account.models().await.unwrap();
    assert_eq!(models.len(), 6);
    assert!(models.iter().any(|m| m.id == "claude-sonnet-5-6" && m.price.input_idr_per_mtok == 48_900 && m.available));
}

#[tokio::test]
async fn clients_7_5_the_day_to_is_not_included_and_all_groups_add_up_to_the_same() {
    let (world, _, token) = sample().await;
    let account = world.account(&token);
    let query = |by| UsageQuery { from: "2026-12-22".to_owned(), to: "2026-12-23".to_owned(), by };
    // 22 December in Jakarta.
    let day = "started_at >= 1797872400000 AND started_at < 1797958800000";
    let cost: Micros = world.db.one(format!("SELECT coalesce(sum(cost), 0) FROM requests WHERE {day}")).await;
    assert!(cost > Micros::ZERO);
    for (by, groups) in [(By::Day, 1), (By::Model, 0), (By::Key, 0)] {
        let report = account.usage(&query(by)).await.unwrap();
        assert_eq!((report.from.get(), report.to.get()), (1_797_872_400_000, 1_797_958_800_000));
        assert_eq!(report.total.cost_idr_micro, cost, "{by:?}");
        assert_eq!(report.groups.iter().map(|g| g.usage.cost_idr_micro).sum::<Micros>(), cost, "{by:?}");
        assert!(groups == 0 || report.groups.len() == groups, "{:?}", report.groups);
    }
    // Nothing named: the last seven days.
    let report = world.ask(&token, Method::GET, "/api/v1/usage").await.json();
    assert_eq!(report["groups"].as_array().unwrap().len(), 7, "{report}");
}

#[tokio::test]
async fn the_list_of_requests_goes_on_where_it_ended_and_every_request_has_its_receipt() {
    let (world, sample, token) = sample().await;
    let account = world.account(&token);
    let part = |cursor| RequestQuery { limit: Some(7), cursor, only_failed: false };
    let first = account.requests(&part(None)).await.unwrap();
    let second = account.requests(&part(first.next_cursor.clone())).await.unwrap();
    let rows: Vec<_> = first.data.iter().chain(&second.data).collect();
    assert_eq!(rows.len(), 14);
    assert!(rows.is_sorted_by(|a, b| (a.at, a.id) != (b.at, b.id) && a.at >= b.at), "newest first, none twice");
    assert_eq!(rows.iter().filter(|row| row.state == RequestState::Running).count(), 3);

    let done = rows.iter().find(|row| row.state == RequestState::Ok).unwrap();
    let receipt = account.receipt(done.id).await.unwrap();
    assert_eq!(receipt.request, **done);
    assert_eq!(receipt.lines.iter().map(|line| line.cost_idr_micro).sum::<Micros>(), done.cost_idr_micro);
    let running = rows.iter().find(|row| row.key_id == sample.staging.id).unwrap();
    assert_eq!(account.receipt(running.id).await.unwrap().request.held_idr_micro, RP(400));

    let failed = account.requests(&RequestQuery { only_failed: true, ..RequestQuery::default() }).await.unwrap();
    assert!(!failed.data.is_empty() && failed.data.iter().all(|row| row.error_code.is_some()), "{failed:?}");
}

#[tokio::test]
async fn a_question_that_makes_no_sense_names_the_field() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let token = world.token(&budi, &Scope::ALL, 100_000).await;
    for (path, field, says) in [
        ("usage?from=2026-12-32&to=2026-12-23", "from", "from is a day such as 2026-12-23."),
        ("usage?from=2026-12-22&to=x", "to", "to is a day such as 2026-12-23."),
        ("usage?from=2026-12-22&to=2026-12-22", "to", "to has to be later than from. The day in to is not included."),
        ("usage?to=2026-12-22", "from", "Send from together with to."),
        ("usage?group_by=year", "group_by", "group_by is day, model or key."),
        ("usage?group=day", "group", "This address takes from, to, group_by behind the question mark."),
        ("requests?limit=0", "limit", "limit is a whole number from 1 to 200."),
        ("requests?limit=201", "limit", "limit is a whole number from 1 to 200."),
        ("requests?cursor=abc", "cursor", "Send next_cursor of the answer before as it is."),
        ("requests?failed=yes", "failed", "failed is 1 or 0."),
        ("requests?failed=1&failed=0", "failed", "failed is there twice."),
    ] {
        let reply = world.ask(&token, Method::GET, &format!("/api/v1/{path}")).await;
        reply.is(Code::InvalidRequest);
        assert_eq!((reply.param().as_str(), reply.message().as_str()), (field, says), "{path}");
    }
}

#[tokio::test]
async fn a_device_knows_its_own_name_and_key_until_that_key_is_deleted() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let signed_in = world.device(&budi, 50_000).await;
    let device = world.account(&signed_in.access_token).me().await.unwrap().device.unwrap();
    let key = world.keys(&signed_in.access_token).await.remove(0);
    assert_eq!((device.name.as_str(), device.key_id), ("budi-laptop", Some(key.id)));
    world.accounts.delete_key(&world.visit(&budi), key.id).await.unwrap();
    assert_eq!(world.account(&signed_in.access_token).me().await.unwrap().device.unwrap().key_id, None);
}

#[tokio::test]
async fn a_model_that_may_not_be_sold_in_a_country_is_not_shown_there() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let provider = world.db.provider_with("maker", |new| new.countries = vec!["ID".to_owned()]).await;
    world.db.model("sample-1", provider).await;
    let token = world.token(&budi, &[Scope::AccountRead], 0).await;
    for (country, count) in [("ID", 1), ("SG", 0)] {
        let call = world.call(Method::GET, "/api/v1/models").bearer_auth(&token).header("cf-ipcountry", country);
        let list = crate::world::Reply::of(call).await.json();
        assert_eq!(list["data"].as_array().unwrap().len(), count, "{country}: {list}");
        assert!(list["next_cursor"].is_null() && list.as_object().unwrap().contains_key("next_cursor"));
    }
}
