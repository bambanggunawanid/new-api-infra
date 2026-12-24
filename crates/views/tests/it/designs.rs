//! The account of the designs gives the numbers of the designs.

use blance_shapes::{KeyState, LineKind, OrderState, RequestState};
use blance_testkit::{Sample, TestDb};
use blance_views::{
    Change, Entry, GroupBy, KeyFilter, Period, Problem, RequestFilter, RequestPage, StateFilter, StatusWord, date,
};

use crate::{RP, exact, shown};

async fn sample() -> (TestDb, Sample) {
    let db = TestDb::new();
    let sample = db.sample().await;
    (db, sample)
}

#[tokio::test]
async fn every_page_of_the_designs() {
    let (db, sample) = sample().await;
    home(&db, &sample).await;
    keys(&db, &sample).await;
    one_key(&db, &sample).await;
    requests(&db, &sample).await;
    receipts(&db, &sample).await;
    money(&db, &sample).await;
    build_and_find(&db, &sample).await;
    colours(&db, &sample).await;
    news(&db, &sample).await;
}

async fn home(db: &TestDb, sample: &Sample) {
    let who = sample.rina.customer.clone();
    let zone = who.zone.clone();
    let home = db.read(move |c| blance_views::home(c, &who)).await;
    let floor = &home.floor;
    assert_eq!(floor.difference(), RP(0));
    assert_eq!((floor.start.rfc3339().as_str(), floor.days.len()), ("2026-12-16T17:00:00.000Z", 7));
    assert_eq!(shown(floor.opening_idr_micro), "Rp 140.472");
    assert_eq!((floor.credits.len(), shown(floor.credits[0].amount_idr_micro)), (1, "Rp 250.000".to_owned()));
    assert_eq!((shown(floor.held_idr_micro), floor.running_requests), ("Rp 2.880".to_owned(), 3));
    assert_eq!((shown(floor.free_idr_micro), shown(floor.pace_idr_micro)), ("Rp 199.388".into(), "Rp 26.886".into()));
    assert_eq!(floor.lasts_until.map(|at| date(&zone, at)), Some("2026-12-30".to_owned()));
    let days: Vec<_> = floor.days.iter().map(|d| shown(d.spent.iter().map(|s| s.amount_idr_micro).sum())).collect();
    assert_eq!(days, ["Rp 19.241", "Rp 31.103", "Rp 6.900", "Rp 4.120", "Rp 56.549", "Rp 49.600", "Rp 20.691"]);
    let names: Vec<_> = floor.keys.iter().map(|k| k.name.as_str()).collect();
    assert_eq!(names, ["production-backend", "batch-import", "staging", "mobile-app-test"]);

    assert_eq!((home.status.is, home.status.running), (StatusWord::Working, 3));
    assert_eq!(home.status.last_answer_at.map(|at| at.rfc3339()).as_deref(), Some("2026-12-23T09:54:26.000Z"));
    assert!(home.steps.is_none() && home.low.is_none());
    let [Problem::KeyAtCap { key, raise }, Problem::KeyNearCap { key: near, .. }, Problem::PaymentWaiting { order }] =
        &home.problems[..]
    else {
        panic!("{:#?}", home.problems);
    };
    assert_eq!((key.key.name.as_str(), key.refused), ("batch-import", 14));
    let caps: Vec<_> = raise.iter().map(|r| (r.cap_idr, r.days, r.chosen)).collect();
    assert_eq!(caps[..3], [(73_900, Some(1), false), (98_900, Some(2), true), (148_900, Some(4), false)]);
    assert_eq!(near.reaches_on.map(|at| date(&zone, at)), Some("2026-12-24".to_owned()));
    assert_eq!((order.id, order.state), (sample.waiting, OrderState::Pending));
    assert_eq!(home.running.len(), 3);
    let models: Vec<_> = home.models.iter().map(|m| (m.name.as_str(), shown(m.amount_idr_micro))).collect();
    assert_eq!(models.len(), 6);
    assert_eq!(models[0], ("claude-sonnet-5-6", "Rp 79.878".to_owned()));
    assert_eq!(models[1], ("gpt-5-mini", "Rp 57.402".to_owned()));
    let Entry::Request(newest) = &home.finished[0] else { panic!("{:?}", home.finished[0]) };
    assert_eq!(newest.request.id.to_string(), "req_H1zUJ6rMj0G25m8q");
    assert_eq!(exact(newest.request.cost_idr_micro), "Rp 453,30");
    assert!(home.finished.iter().any(|e| matches!(e, Entry::Refused(group) if group.times == 2)));

    let who = sample.rina.customer.clone();
    let frame = db.read(move |c| blance_views::frame(c, &who)).await;
    assert_eq!((frame.keys_stopped, frame.low), (1, None));
    let strip: Vec<_> = frame.strip.iter().map(|p| (p.tile, shown(p.amount_idr_micro))).collect();
    assert_eq!(strip[0], (0, "Rp 119.920".to_owned()));
    assert_eq!(strip.len(), 4);
}

async fn keys(db: &TestDb, sample: &Sample) {
    let who = sample.rina.customer.clone();
    let keys = db.read(move |c| blance_views::keys(c, &who, &KeyFilter::default())).await;
    let order: Vec<_> = keys.rows.iter().map(|row| (row.key.name.as_str(), row.key.state)).collect();
    assert_eq!(
        order,
        [
            ("batch-import", KeyState::AtCap),
            ("staging", KeyState::NearCap),
            ("production-backend", KeyState::Working),
            ("analytics-worker", KeyState::Unused),
            ("my-app", KeyState::Working),
            ("mobile-app-test", KeyState::Paused),
        ]
    );
    // The picture says Rp 292.846, because it counts the Rp 391 of the paused key, which cannot spend them.
    assert_eq!(shown(keys.may_spend_idr_micro), "Rp 292.455");
    assert_eq!((keys.counts.stopped(), keys.counts.near_cap, keys.found, keys.pages), (1, 1, 6, 1));
    let production = &keys.rows[2];
    assert_eq!((shown(production.pace_idr_micro), production.running), ("Rp 17.131".to_owned(), 2));
    assert_eq!(production.reaches_on.map(|at| at.rfc3339()).as_deref(), Some("2026-12-28T17:00:00.000Z"));
    assert_eq!(keys.rows[5].stopped_at.map(|at| at.rfc3339()).as_deref(), Some("2026-12-18T08:20:00.000Z"));
    assert_eq!((keys.rows[0].pace_idr_micro, keys.rows[0].reaches_on), (RP(0), None));
}

async fn one_key(db: &TestDb, sample: &Sample) {
    let (who, id) = (sample.rina.customer.clone(), sample.batch.id);
    let page = db.read(move |c| blance_views::key(c, &who, id, 7)).await;
    let days: Vec<_> = page.days.iter().map(|d| shown(d.usage.cost_idr_micro)).collect();
    assert_eq!(days, ["Rp 0", "Rp 0", "Rp 0", "Rp 0", "Rp 26.049", "Rp 22.851", "Rp 0"]);
    assert_eq!(shown(page.period_spent_idr_micro), "Rp 48.900");
    assert_eq!((page.failures.len(), page.failures[0].code.as_str()), (1, "api_key_spend_limit_exceeded"));
    assert_eq!(page.failures[0].times, 14);
    let story = page.story.unwrap();
    assert_eq!((story.refused_count, story.model.as_deref(), story.model_percent), (14, Some("gpt-5-mini"), 100));
    assert_eq!(shown(story.steps.last().unwrap().spent_idr_micro), "Rp 48.900");
    assert_eq!(story.steps[0].spent_idr_micro, RP(0));
    assert!(story.steps.is_sorted_by_key(|step| (step.at, step.spent_idr_micro)));
    let whole = page.days.iter().map(|d| d.usage.requests).sum::<u64>();
    assert_eq!(story.requests, whole);
    assert!(
        matches!(&page.latest[0], Entry::Refused(group) if group.times == 2 && group.left_idr_micro == Some(RP(0)))
    );
    assert!(page.raise[1].chosen);

    let (who, id) = (sample.rina.customer.clone(), sample.production.id);
    let floor = db.read(move |c| blance_views::key_floor(c, &who, id)).await;
    assert_eq!(floor.difference(), RP(0));
    assert_eq!(
        (shown(floor.opening_idr_micro), shown(floor.free_idr_micro)),
        ("Rp 407.500".into(), "Rp 109.536".into())
    );
    assert_eq!((floor.days.len(), floor.running_requests), (31, 2));
}

async fn requests(db: &TestDb, sample: &Sample) {
    let who = sample.rina.customer.clone();
    let list = db.read(move |c| blance_views::requests(c, &who, &RequestFilter::default(), None, 25)).await;
    assert_eq!((list.totals.sent(), list.totals.brought_nothing(), list.totals.running), (4_405, 31, 3));
    assert_eq!(shown(list.totals.usage.cost_idr_micro), "Rp 188.204");
    assert_eq!((list.bars.len(), list.bars_are_hours), (7 * 24, true));
    let days: Vec<_> = list.days.iter().map(|d| d.usage.requests + d.refused).collect();
    assert_eq!(days, [372, 641, 118, 96, 1_322, 1_207, 646]);
    assert_eq!((list.running.len(), shown(list.held_idr_micro)), (3, "Rp 2.880".to_owned()));
    assert_eq!((list.groups.len(), list.groups[0].rows.len()), (1, 25));
    assert_eq!(shown(list.groups[0].day.usage.cost_idr_micro), "Rp 20.691");
    let causes: Vec<_> = list.causes.iter().map(|c| (c.code.as_str(), c.key_name.as_str(), c.times)).collect();
    assert_eq!(
        causes,
        [
            ("api_key_spend_limit_exceeded", "batch-import", 14),
            ("provider_timeout", "production-backend", 9),
            ("model_not_allowed", "staging", 5),
            ("api_key_spend_limit_exceeded", "staging", 3),
        ]
    );
    assert!(list.causes.iter().all(|cause| !cause.says.is_empty() && !cause.fix.is_empty()));

    let who = sample.rina.customer.clone();
    let filter = RequestFilter { state: Some(StateFilter::Failed), ..RequestFilter::default() };
    let failed = db.read(move |c| blance_views::requests(c, &who, &filter, None, 50)).await;
    assert_eq!((failed.totals.usage.requests, failed.totals.refused, failed.totals.running), (9, 22, 0));
    assert_eq!(failed.totals.usage.cost_idr_micro, RP(0));
    let sums = |list: &blance_views::Requests| {
        list.bars.iter().fold((0, 0), |sum, bar| (sum.0 + bar.requests, sum.1 + bar.failed))
    };
    assert_eq!(
        (sums(&list), sums(&failed)),
        ((4_402, 31), (31, 31)),
        "PAR-064: the drawing is about the same requests"
    );
    assert_eq!(failed.around, list.around);
    assert_eq!((list.around.sent, list.around.failed), (4_405, 31));
    let rows: u64 = failed
        .groups
        .iter()
        .flat_map(|group| &group.rows)
        .map(|row| if let Entry::Refused(group) = row { group.times } else { 1 })
        .sum();
    assert_eq!((rows, failed.next), (31, None));
}

async fn receipts(db: &TestDb, sample: &Sample) {
    let open = async |id: &str| {
        let (who, id) = (sample.rina.customer.clone(), id.parse().unwrap());
        db.read(move |c| blance_views::request(c, &who, id)).await
    };
    let RequestPage::Request(found) = open("req_H1zUJ6rMj0G25m8q").await else { panic!("it ran") };
    let lines: Vec<_> = found.receipt.lines.iter().map(|l| (l.kind, l.tokens, exact(l.cost_idr_micro))).collect();
    assert_eq!(
        lines,
        [(LineKind::Input, 2_705, "Rp 132,27".to_owned()), (LineKind::Output, 1_313, "Rp 321,03".to_owned())]
    );
    let sum = found.receipt.lines.iter().map(|l| l.cost_idr_micro).sum();
    assert_eq!(
        (found.receipt.request.cost_idr_micro, shown(found.receipt.held_first_idr_micro)),
        (sum, "Rp 1.240".into())
    );
    let held = found.receipt.held_first_idr_micro.max(found.receipt.held_last_idr_micro);
    assert_eq!(found.receipt.returned_idr_micro + sum, held, "held, cost and returned add up for a reader");
    assert_eq!((found.path, found.per_second, found.lowered), ("/v1/chat/completions", Some(104), None));
    assert_eq!(found.key.as_ref().map(|key| key.name.as_str()), Some("production-backend"));

    let RequestPage::Request(runs) = open("req_wRBL3VyVWyQLpk9R").await else { panic!("it runs") };
    assert_eq!((runs.receipt.request.state, runs.receipt.lines.len()), (RequestState::Running, 0));
    assert_eq!(runs.receipt.returned_idr_micro, RP(0));

    let newest = db
        .one::<String>("SELECT last_request FROM refusals WHERE code = 'api_key_spend_limit_exceeded' ORDER BY last_at DESC LIMIT 1")
        .await;
    let RequestPage::Refused(refused) = open(&newest).await else { panic!("it was refused") };
    assert_eq!((refused.group.times, refused.group.key_name.as_str()), (2, "batch-import"));
    assert!(refused.story.is_some() && refused.raise.len() == 4);
    // Rp 3.749 were left, 64.000 tokens of an answer needed Rp 15.795.
    let near = db.one::<String>("SELECT last_request FROM refusals WHERE last_needed = 15795000000 LIMIT 1").await;
    let RequestPage::Refused(near) = open(&near).await else { panic!("it was refused") };
    assert_eq!((near.fits, near.story.is_none()), (Some(64_000 - 49_268), true));
}

async fn money(db: &TestDb, sample: &Sample) {
    let who = sample.rina.customer.clone();
    let statement = db.read(move |c| blance_views::statement(c, &who, Period::WEEK)).await;
    assert_eq!(
        (shown(statement.opening_idr_micro), shown(statement.closing_idr_micro)),
        ("Rp 140.472".into(), "Rp 202.268".into())
    );
    let lines: Vec<_> =
        statement.lines.iter().map(|l| (l.date.as_str(), l.what, shown(l.balance_idr_micro), l.requests)).collect();
    assert_eq!(lines.len(), 8);
    assert_eq!(lines[0], ("2026-12-17", Change::Topup, "Rp 390.472".to_owned(), 0));
    assert_eq!(lines[1], ("2026-12-17", Change::Spent, "Rp 371.231".to_owned(), 372));
    assert_eq!(lines[7], ("2026-12-23", Change::Spent, "Rp 202.268".to_owned(), 633));
    assert_eq!(statement.lines[0].order_id, Some(sample.credited));
    assert_eq!(statement.lines[1].parts.len(), 3);
    assert_eq!(shown(statement.largest_idr_micro), "Rp 56.549");

    let who = sample.rina.customer.clone();
    let payments = db.read(move |c| blance_views::payments(c, &who, None, 3)).await;
    let states: Vec<_> = payments.rows.iter().map(|p| (p.id.to_string(), p.state)).collect();
    assert_eq!(states[0], ("TU-20261223-8QK4MZ".to_owned(), OrderState::Pending));
    assert_eq!(states[1], ("TU-20261217-R7XW2C".to_owned(), OrderState::Credited));
    let (who, next) = (sample.rina.customer.clone(), payments.next);
    let last = db.read(move |c| blance_views::payments(c, &who, next.as_ref(), 3)).await;
    assert_eq!((last.rows.len(), last.rows[0].state, last.next), (1, OrderState::Expired, None));

    let who = sample.rina.customer.clone();
    let report = db.read(move |c| blance_views::usage(c, &who, Period::WEEK, GroupBy::Key, None, None)).await;
    assert_eq!(shown(report.total.cost_idr_micro), "Rp 188.204");
    let keys: Vec<_> = report.groups.iter().map(|g| (g.name.as_str(), shown(g.usage.cost_idr_micro))).collect();
    assert_eq!(keys[0], ("production-backend", "Rp 119.920".to_owned()));
    assert_eq!(report.groups[0].id, sample.production.id.to_string());
}

async fn build_and_find(db: &TestDb, sample: &Sample) {
    let who = sample.rina.customer.clone();
    let cards = db.read(move |c| blance_views::models(c, &who, who.country)).await;
    assert_eq!((cards.len(), cards.iter().all(|card| card.available)), (6, true));
    let sonnet = cards.iter().find(|card| card.id == "claude-sonnet-5-6").unwrap();
    assert_eq!((sonnet.price.input_idr_per_mtok, sonnet.input.len()), (48_900, 3));
    let answers = db.read(|c| blance_views::answers(c, "claude-sonnet-5-6", RP(100_000), 2_705, 1_313)).await;
    assert_eq!(answers, 220);
    let estimate = db.read(|c| blance_views::estimate(c, "claude-sonnet-5-6", 100, 2_000, 600)).await;
    assert_eq!(estimate.cap_idr, 740_000);

    let find = async |text: &str| {
        let (who, text) = (sample.rina.customer.clone(), text.to_owned());
        db.read(move |c| blance_views::find(c, &who, &text)).await
    };
    let found = find("pro").await;
    assert_eq!((found.keys.len(), found.keys[0].key.name.as_str()), (1, "production-backend"));
    let found = find("claude").await;
    assert_eq!(found.models.len(), 3);
    assert_eq!(find("billing").await.pages[0].name, "Money");
    assert!(matches!(find("req_H1zUJ6rMj0G25m8q").await.request, Some(RequestPage::Request(_))));
    assert_eq!(find("tu-20261217-r7xw2c").await.payment.map(|p| p.id), Some(sample.credited));
    assert_eq!(find(&sample.staging.id.to_string()).await.keys.len(), 1);
    assert_eq!(find(sample.staging.secret.expose()).await.keys[0].key.name, "staging");
    assert!(find("  ").await.is_empty() && find("nothing like this").await.is_empty());
    assert!(find("req_AAAAAAAAAAAAAAAA").await.is_empty());

    let who = sample.rina.customer.clone();
    let account = db.read(move |c| blance_views::account(c, &who)).await;
    assert_eq!((account.email.as_deref(), account.email_confirmed), (Some("rina@example.com"), true));
    assert_eq!((account.two_steps, account.sessions, account.has_password), (false, 0, false));
}

/// Bars and sums in the colours of the keys say the same as the sums without them.
async fn colours(db: &TestDb, sample: &Sample) {
    let who = sample.rina.customer.clone();
    let filter = RequestFilter::default();
    let (list, used, models) = db
        .read(move |c| {
            let list = blance_views::requests(c, &who, &filter, None, 25)?;
            let used = blance_views::keys_used(c, &who, &filter, &list.bars, 4)?;
            Ok((list, used, blance_views::models_used(c, &who, &filter)?))
        })
        .await;
    let keys: Vec<_> = used.keys.iter().map(|key| (key.name.as_str(), key.tile)).collect();
    assert_eq!(keys, [("production-backend", 0), ("batch-import", 1), ("staging", 2), ("mobile-app-test", 3)]);
    assert_eq!(used.keys.iter().map(|key| key.requests).sum::<u64>(), list.totals.usage.requests + list.totals.refused);
    assert_eq!(used.bars.len(), list.bars.len());
    for (bar, by) in list.bars.iter().zip(&used.bars) {
        assert_eq!((bar.requests, by.len()), (by.iter().sum(), 4), "{:?}", bar.at);
    }
    assert_eq!((models[0].name.as_str(), shown(models[0].amount_idr_micro)), ("claude-sonnet-5-6", "Rp 79.878".into()));
    let mini = models.iter().find(|model| model.name == "gpt-5-mini").unwrap();
    assert_eq!(mini.by.iter().map(|part| part.tile).collect::<Vec<_>>(), [1, 0, 3], "batch-import paid most");
    for model in &models {
        assert_eq!(model.requests, model.by.iter().map(|part| part.requests).sum::<u64>());
        assert_eq!(model.amount_idr_micro, model.by.iter().map(|part| part.amount_idr_micro).sum());
    }
    assert_eq!(models.iter().map(|model| model.requests).sum::<u64>(), list.totals.usage.requests);
}

/// What a page that opens its live stream asks: has anything happened since it was made?
async fn news(db: &TestDb, sample: &Sample) {
    let (who, now) = (sample.rina.customer.clone(), db.store.now());
    let changed = async |at| {
        let who = who.clone();
        db.read(move |c| blance_views::changed_since(c, &who, at)).await
    };
    assert!(changed(now).await, "a request began at this moment");
    let later = blance_common::Ms::new(now.get() + 1);
    assert!(!changed(later).await);
    db.clock.advance(std::time::Duration::from_secs(60));
    let (me, at) = (who.clone(), db.store.now());
    let groups = db.read(move |c| blance_views::refused_since(c, &me, at)).await;
    assert_eq!(groups, []);
    let refused = blance_testkit::NewRefusals {
        key: Some(sample.batch.row),
        code: blance_shapes::Code::KeyCap,
        model: "gpt-5-mini".to_owned(),
        at: vec![at, at],
        tokens: None,
        limit: None,
        needed: None,
        left: None,
    };
    db.refusals(sample.rina.user, refused).await;
    assert!(changed(later).await);
    let me = who.clone();
    let groups = db.read(move |c| blance_views::refused_since(c, &me, at)).await;
    assert_eq!(
        groups.iter().map(|group| (group.key_name.as_str(), group.times)).collect::<Vec<_>>(),
        [("batch-import", 4)]
    );
    let status = db.read(move |c| blance_views::status(c, &who)).await;
    assert_eq!((status.is, status.running), (StatusWord::Working, 3));
}
