//! What operators see.

use std::time::Duration;

use blance_accounts::{Actor, Entry, Role, audit, note};
use blance_common::Ms;
use blance_shapes::OrderState;
use blance_store::switches::{self, NewSwitch, Target};
use blance_store::{StoreError, jobs, settings};
use blance_testkit::{Sample, Staff, TestDb};
use blance_views::ops::{self, CodeStatus, CustomerFilter, CustomerOrder, CustomerView, Month, OrderFilter, Task};
use serde_json::json;

use crate::{RP, shown};

struct House {
    db: TestDb,
    sample: Sample,
    ayu: Staff,
}

async fn house() -> House {
    let db = TestDb::new();
    let sample = db.sample().await;
    let ayu = db.operator("ayu", Role::Owner).await;
    House { db, sample, ayu }
}

impl House {
    async fn today(&self) -> ops::Today {
        let ayu = self.ayu.operator.clone();
        self.db.read(move |c| ops::today(c, &ayu)).await
    }

    async fn tasks(&self) -> Vec<String> {
        self.today().await.tasks.iter().map(|task| json!(task)["is"].as_str().unwrap().to_owned()).collect()
    }

    async fn customers(&self, filter: CustomerFilter) -> ops::Customers {
        let ayu = self.ayu.operator.clone();
        self.db.read(move |c| ops::customers(c, &ayu, &filter)).await
    }

    async fn orders(&self, filter: OrderFilter) -> Vec<ops::OrderRow> {
        let ayu = self.ayu.operator.clone();
        self.db.read(move |c| ops::orders(c, &ayu, &filter, None, 50)).await.rows
    }
}

#[tokio::test]
async fn par_121_today_lists_what_needs_somebody_and_nothing_else() {
    let house = house().await;
    let db = &house.db;
    let start = house.tasks().await;
    assert_eq!(
        start,
        // The mail about the stopped key waits since yesterday.
        ["payments_silent", "mail_failing", "backup_old", "drill_old", "copy_not_confirmed", "operator_unknown"]
    );
    db.sql("UPDATE outbox SET state = 'sent'").await;
    db.write(|tx| {
        for job in ["payments", "backup", "drill", "mail"] {
            jobs::finished(tx, job, None, None)?;
        }
        jobs::finished(tx, "disk", None, Some(&json!({"total": 1_000, "free": 500})))?;
        settings::remember(tx, "vault.copy_confirmed", &json!(true)).unwrap();
        for key in ["company", "address", "registration", "privacy_contact"] {
            settings::set(tx, &format!("operator.{key}"), &json!("known"), "operator:ayu").unwrap();
        }
        Ok(())
    })
    .await;
    assert!(house.tasks().await.is_empty(), "{:?}", house.tasks().await);

    let (provider, rina) = (house.sample.providers[2].id, house.sample.rina.clone());
    db.sql(
        "UPDATE providers SET state = 'tripped', state_reason = 'its key is dead', state_at = 5 WHERE name = 'OpenAI'",
    )
    .await;
    db.sql("UPDATE providers SET options = '{\"month_idr\": 100000}' WHERE name = 'Anthropic'").await;
    db.sql(format!("UPDATE models SET retires_at = {} WHERE slug = 'deepseek-chat'", db.store.now().get() + 5)).await;
    db.sql(format!(
        "UPDATE routes SET cost = '{{\"input\": 99999999, \"output\": 1}}' WHERE provider_id = {}",
        provider.0
    ))
    .await;
    let review = db.order_with(&rina, |new| new.state = "needs_review").await;
    let paid = db.order(&rina).await;
    db.paid(paid).await;
    db.sql(format!("UPDATE orders SET alert = 'It was paid twice.' WHERE id = '{paid}'")).await;
    db.sql(format!("UPDATE orders SET received = '{{\"rupiah\": 45000}}' WHERE id = '{review}'")).await;
    db.write(move |tx| {
        let message = json!({"money": true, "amount": 75_000, "reference": "T1", "status": "PAID", "contact": "+62…88"});
        tx.execute(
            "INSERT INTO order_payloads (order_id, provider, at, kind, body)
             VALUES ('TU-20261219-7QX2WD', 'tripay', ?1, 'unknown', ?2)",
            (tx.now(), message.to_string()),
        )?;
        tx.execute(
            "INSERT INTO privacy_requests (user_id, kind, received_at, due_at, state) VALUES (?1, 'export', 1, 2, 'open')",
            [rina.user],
        )?;
        jobs::finished(tx, "disk", None, Some(&json!({"total": 1_000, "free": 90})))?;
        jobs::finished(tx, "mail", Some("the mail server does not answer"), None)?;
        jobs::finished(tx, "ledger_check", Some("INV-1"), None)?;
        let stop = NewSwitch {
            target: Target::Customer(rina.id),
            reason: "too many wrong keys".to_owned(),
            public_text: None,
            stop_running: false,
            until: None,
        };
        switches::set(tx, &stop, "operator:ayu")
    })
    .await;
    assert_eq!(
        house.tasks().await,
        [
            "switch_set",
            "ledger_failed",
            "order_review",
            "order_alert",
            "unknown_payments",
            "provider_tripped",
            "price_below_cost",
            "model_retires",
            "provider_spend",
            "mail_failing",
            "disk_full",
            "privacy_due",
        ]
    );
    for task in house.today().await.tasks {
        match task {
            Task::SwitchSet { switch, .. } => assert_eq!((switch.name.as_str(), switch.in_force), ("rina", true)),
            Task::OrderReview { order } => assert_eq!((order.payment.id, order.received_idr), (review, Some(45_000))),
            // One fault is one task: what the provider has caused stands in its own row.
            Task::ProviderTripped { models, .. } => assert_eq!(models, ["gpt-5-mini"]),
            Task::PriceBelowCost { model, what, .. } => {
                assert_eq!((model.as_str(), what), ("gemini-2.5-flash", "input"));
            }
            Task::DiskFull { percent } => assert_eq!(percent, 91),
            Task::UnknownPayments { amount_idr, .. } => assert_eq!(amount_idr, 75_000),
            _ => {}
        }
    }
    let ayu = house.ayu.operator.clone();
    let unknown = db.read(move |c| ops::unknown(c, &ayu)).await;
    assert_eq!((unknown[0].is_ours, unknown[0].reference.as_str()), (true, "T1"));
    db.sql("INSERT INTO order_payloads (order_id, provider, at, kind, body) VALUES ('TU-20261219-7QX2WD', 'tripay', 9, 'settled', '{}')")
        .await;
    let ayu = house.ayu.operator.clone();
    assert!(db.read(move |c| ops::unknown(c, &ayu)).await.is_empty(), "somebody has dealt with it");
}

/// PAR-123, PAR-124, PAR-125
#[tokio::test]
async fn par_122_to_125_the_numbers_of_today() {
    let house = house().await;
    let db = &house.db;
    let order = db.order_with(&house.sample.rina, |new| new.rupiah = 250_000).await;
    db.paid(order).await;
    let today = house.today().await;
    assert_eq!((shown(today.came_in.sum_idr_micro), today.came_in.payments), ("Rp 250.000".to_owned(), 1));
    assert_eq!((today.came_in.hours.len(), today.came_in.hours[16]), (17, RP(250_000)));
    assert_eq!((today.work.running, shown(today.work.held_idr_micro)), (3, "Rp 2.880".to_owned()));
    assert_eq!(shown(today.today.spent_idr_micro), "Rp 20.691");
    assert_eq!(shown(today.week.spent_idr_micro), "Rp 188.204");
    assert!(today.today.cost_idr_micro < today.today.spent_idr_micro);
    let from = blance_common::wib::day_start(db.store.now()).get();
    for (what, shown) in [
        ("requests", today.today.requests),
        ("tokens_in", today.today.input_tokens),
        ("tokens_out", today.today.output_tokens),
    ] {
        let counted: i64 = db.one(format!("SELECT sum({what}) FROM usage_hours WHERE hour >= {from}")).await;
        assert!(counted > 0 && shown == counted.unsigned_abs(), "{what}: {shown}, not {counted}");
    }
    assert_eq!((today.customers, today.new_today, today.providers.len()), (1, 0, 4));
    assert!(today.providers.iter().all(|provider| provider.state == blance_store::names::ProviderState::On));
    db.sql("UPDATE providers SET state = 'tripped', state_reason = 'its key was refused' WHERE name = 'Anthropic'")
        .await;
    db.customer("budi").await;
    let later = house.today().await;
    assert_eq!((later.customers, later.new_today, later.new_this_week), (2, 1, 1));
    let off = &later.providers[0];
    assert_eq!((off.name.as_str(), off.state), ("Anthropic", blance_store::names::ProviderState::Tripped));
    assert_eq!(off.state_reason.as_deref(), Some("its key was refused"));
    db.sql("UPDATE providers SET state = 'on', state_reason = NULL").await;
    assert_eq!(today.providers[0].name, "Anthropic");
    assert_eq!(today.month.text(), "2026-12");
    let ayu = house.ayu.operator.clone();
    let money = db.read(move |c| ops::money(c, &ayu)).await;
    assert_eq!((money[0].credited, shown(money[1].came_in_idr_micro)), (1, "Rp 500.000".to_owned()));
    let ayu = house.ayu.operator.clone();
    let before = db.read(move |c| ops::margin(c, &ayu, Month::parse("2026-11").unwrap())).await;
    assert!(before.models.is_empty() && before.kept_idr_micro.is_zero());
}

/// The one judgement behind Today and the pages of providers and models.
#[tokio::test]
async fn a_model_nobody_can_use_names_what_would_have_to_be_repaired_first() {
    let db = TestDb::new();
    let one = db.provider("one", "https://api.example.com", "sk-1").await;
    let two = db.provider("two", "https://api.example.org", "sk-2").await;
    db.model("m", one).await;
    db.sql(format!(
        "INSERT INTO routes (model_id, provider_id, upstream_model) SELECT id, {}, 'm' FROM models",
        two.id.0
    ))
    .await;
    let why = async || {
        let serving = db.read(|c| Ok(ops::serving(&c.catalogue(), c.now()))).await;
        assert_eq!(serving.on_sale, 1);
        serving.silent.into_iter().next().map(|silent| silent.why)
    };
    let because = |provider: &str, why| {
        let id = if provider == "one" { one.id.0 } else { two.id.0 };
        Some(ops::Silence::Provider { id, name: provider.to_owned(), why })
    };
    assert_eq!(why().await, None);
    for (sql, expected) in [
        ("UPDATE providers SET state = 'off' WHERE name = 'one'", None),
        ("UPDATE providers SET approval_ref = NULL WHERE name = 'two'", because("one", ops::Obstacle::Off)),
        ("UPDATE providers SET state = 'tripped' WHERE name = 'two'", because("two", ops::Obstacle::Tripped)),
        ("UPDATE routes SET enabled = 0 WHERE provider_id = 2", because("one", ops::Obstacle::Off)),
        ("DELETE FROM provider_keys", because("one", ops::Obstacle::NoKey)),
        ("DELETE FROM routes", Some(ops::Silence::NoWay)),
    ] {
        db.sql(sql).await;
        assert_eq!(why().await, expected, "{sql}");
    }
}

#[tokio::test]
async fn a_provider_that_fails_half_the_time_is_named() {
    let house = house().await;
    let db = &house.db;
    db.later(Duration::from_secs(3_600));
    let model = &house.sample.models[0];
    for _ in 0..3 {
        db.request(&house.sample.production, model, 1).await;
        let held = db.hold(&house.sample.production, model, 1).await;
        let settle = blance_store::ledger::Settle::new(held.request, blance_store::ledger::Ending::Failed);
        db.write(move |tx| blance_store::ledger::settle(tx, &settle)).await;
    }
    let today = house.today().await;
    let failing = today.tasks.iter().find_map(|task| match task {
        Task::ProviderFailing { name, failed, requests, .. } => Some((name.as_str(), *failed, *requests)),
        _ => None,
    });
    assert_eq!(failing, Some(("Anthropic", 3, 6)));
}

#[tokio::test]
async fn par_133_customers_are_found_by_name_id_or_the_whole_address() {
    let house = house().await;
    let db = &house.db;
    let budi = db.customer_with("budi", |new| new.credit = RP(5)).await;
    db.customer("bunga").await;
    db.sql("UPDATE users SET state = 'frozen' WHERE username = 'bunga'").await;
    let find = async |text: &str| {
        let list = house.customers(CustomerFilter { text: text.to_owned(), ..CustomerFilter::default() }).await;
        list.rows.into_iter().map(|row| row.who.name).collect::<Vec<_>>()
    };
    assert_eq!(find("BU").await, ["bunga", "budi"]);
    assert_eq!(find("Budi@Example.com ").await, ["budi"]);
    assert_eq!(find(&budi.id.to_string()).await, ["budi"]);
    assert!(find("example.com").await.is_empty(), "a part of an address finds nothing");
    assert!(find("usr_AAAAAAAAAAAAAAAA").await.is_empty());
    let view = async |view: CustomerView, order: CustomerOrder| {
        let list = house.customers(CustomerFilter { view, order, ..CustomerFilter::default() }).await;
        list.rows.into_iter().map(|row| row.who.name).collect::<Vec<_>>()
    };
    assert_eq!(view(CustomerView::All, CustomerOrder::Balance).await, ["rina", "budi", "bunga"]);
    assert_eq!(view(CustomerView::All, CustomerOrder::Spent).await[0], "rina");
    assert_eq!(view(CustomerView::Active, CustomerOrder::Newest).await, ["rina"]);
    assert_eq!(view(CustomerView::Empty, CustomerOrder::LastSignIn).await, ["bunga"]);
    assert_eq!(view(CustomerView::OnHold, CustomerOrder::Newest).await, ["bunga"]);
    let all = house.customers(CustomerFilter { per_page: 2, page: 2, ..CustomerFilter::default() }).await;
    assert_eq!((all.all, all.active, all.empty, all.on_hold, all.pages, all.rows.len()), (3, 1, 1, 1, 2, 1));
    let rina = &all.rows[0];
    assert_eq!((rina.keys, rina.keys_stopped, rina.requests > 6_000), (6, 1, true));
}

#[tokio::test]
async fn par_134_one_customer_with_everything_but_the_keys_themselves() {
    let house = house().await;
    let (db, rina) = (&house.db, house.sample.rina.clone());
    db.sql(format!(
        "INSERT INTO security_events (user_id, at, kind, detail) VALUES ({}, 7, 'password_changed', '{{}}')",
        rina.user.0
    ))
    .await;
    let ayu = house.ayu.operator.clone();
    let page = db.read(move |c| ops::customer(c, &ayu, rina.id)).await;
    assert_eq!((page.who.name.as_str(), page.email.as_deref()), ("rina", Some("rina@example.com")));
    assert_eq!((page.keys.len(), page.payments.len(), page.events.len(), page.latest.len()), (6, 4, 1, 10));
    let ledger: Vec<_> = page.ledger.iter().map(|row| (row.actor.as_str(), row.order_id.is_some())).collect();
    assert_eq!(ledger, [("payment:tripay", true), ("payment:tripay", true), ("operator:test", false)]);
    assert_eq!(page.ledger[2].note.as_deref(), Some("for a test"));
    assert_eq!(page.causes[0].times, 14);
    let text = json!(page).to_string();
    for key in [&house.sample.production, &house.sample.batch] {
        assert!(!text.contains(key.secret.expose()), "an operator never sees a key");
    }
    let ayu = house.ayu.operator.clone();
    let nobody = db.store.read(move |c| ops::customer(c, &ayu, blance_common::Id::random())).await;
    assert!(matches!(nobody, Err(StoreError::NotFound(_))));

    let request = db.one("SELECT public_id FROM requests WHERE state = 'ok' ORDER BY id DESC LIMIT 1").await;
    let ayu = house.ayu.operator.clone();
    let page = db.read(move |c| ops::request(c, &ayu, request)).await;
    assert_eq!((page.customer.name.as_str(), page.core_us), ("rina", Some(700)));
    assert!(page.provider_cost_idr_micro.is_positive());
}

#[tokio::test]
async fn par_126_and_127_payments_are_found_by_everything_that_names_them() {
    let house = house().await;
    let (db, waiting) = (&house.db, house.sample.waiting);
    let budi = db.customer("budi").await;
    let other = db.order_with(&budi, |new| new.provider_ref = Some("T998877".to_owned())).await;
    let find = async |filter: OrderFilter| {
        house.orders(filter).await.into_iter().map(|row| row.payment.id).collect::<Vec<_>>()
    };
    let text = |text: &str| OrderFilter { text: text.to_owned(), ..OrderFilter::default() };
    assert_eq!(find(OrderFilter::default()).await.len(), 5);
    assert_eq!(find(text(&waiting.to_string())).await, [waiting]);
    assert_eq!(find(text("T998877")).await, [other]);
    assert_eq!(find(text("budi@example.com")).await, [other]);
    assert_eq!(find(text("rina")).await.len(), 4);
    assert_eq!(find(OrderFilter { state: Some(OrderState::Pending), ..Default::default() }).await, [other, waiting]);
    assert_eq!(find(OrderFilter { state: Some(OrderState::Credited), ..Default::default() }).await.len(), 2);
    assert!(find(OrderFilter { alert: true, ..Default::default() }).await.is_empty());

    db.sql(format!(
        "INSERT INTO order_events (order_id, at, from_state, to_state, actor, note)
         VALUES ('{waiting}', 5, 'created', 'pending', 'system', '')"
    ))
    .await;
    db.credit(house.sample.rina.user, RP(50_000)).await;
    let ayu = house.ayu.operator.clone();
    let page = db.read(move |c| ops::order(c, &ayu, waiting)).await;
    assert_eq!((page.trail.len(), page.facts.sandbox, page.ledger.len()), (1, true, 0));
    assert_eq!(page.by_hand.len(), 1, "somebody may have added this credit already");
    assert_eq!(shown(page.balance_idr_micro - page.free_idr_micro), "Rp 2.880");
    let ayu = house.ayu.operator.clone();
    let missing = "TU-20261219-7QX2WD".parse().unwrap();
    assert!(matches!(db.store.read(move |c| ops::order(c, &ayu, missing)).await, Err(StoreError::NotFound(_))));
}

#[tokio::test]
async fn par_142_a_code_is_unused_used_off_or_expired() {
    let house = house().await;
    let db = &house.db;
    db.write(|tx| {
        for (n, state, expires) in
            [(1, "unused", None), (2, "unused", Some(5)), (3, "off", None), (4, "used", None), (5, "unused", None)]
        {
            tx.execute(
                "INSERT INTO topup_codes (batch, name, code_hash, shown_last4, amount, state, expires_at, created_at,
                                          created_by, used_by)
                 VALUES ('b1', 'December', ?1, 'AB2C', 50000000000, ?2, ?3, ?4, 'operator:ayu', ?5)",
                (vec![n; 32], state, expires, tx.now(), (state == "used").then_some(1)),
            )?;
        }
        Ok(())
    })
    .await;
    let ask = async |status: Option<CodeStatus>| {
        let ayu = house.ayu.operator.clone();
        db.read(move |c| ops::codes(c, &ayu, status, Some("b1"), None, 2)).await
    };
    let all = ask(None).await;
    assert_eq!((all.rows.len(), all.next.is_some(), all.sums.open, all.sums.used), (2, true, 2, 1));
    assert_eq!(shown(all.sums.open_idr_micro), "Rp 100.000");
    assert_eq!(ask(Some(CodeStatus::Expired)).await.rows.len(), 1);
    assert_eq!(ask(Some(CodeStatus::Unused)).await.rows.len(), 2);
    assert_eq!(ask(Some(CodeStatus::Off)).await.rows.len(), 1);
    let used = ask(Some(CodeStatus::Used)).await.rows;
    assert_eq!(used[0].used_by.as_ref().map(|who| who.name.as_str()), Some("rina"));
}

#[tokio::test]
async fn the_logs_come_in_pages_and_by_what_they_are_about() {
    let house = house().await;
    let db = &house.db;
    let visit = house.ayu.visit.clone();
    db.write(move |tx| {
        for n in 0..7 {
            let target = if n % 2 == 0 { "TU-20261219-7QX2WD" } else { "TU-20261219-AAAAAA" };
            let why = note(tx, None, "as agreed")?;
            let entry = Entry {
                note: Some(why),
                amount: Some(RP(n)),
                after: Some(json!({"state": "credited"})),
                ..Entry::new(Actor::Operator(&visit), "order.credited", ("order", target))
            };
            audit(tx, &entry)?;
        }
        Ok(())
    })
    .await;
    let mut seen = Vec::new();
    let mut next = None;
    loop {
        let (ayu, after) = (house.ayu.operator.clone(), next.take());
        let page = db.read(move |c| ops::audit(c, &ayu, &ops::AuditFilter::default(), after.as_ref(), 3)).await;
        seen.extend(page.rows.iter().map(|row| row.amount_idr_micro.unwrap()));
        next = page.next;
        if next.is_none() {
            break;
        }
    }
    assert_eq!(seen, [6, 5, 4, 3, 2, 1, 0].map(RP));
    let ayu = house.ayu.operator.clone();
    let filter = ops::AuditFilter { target: Some(("order".to_owned(), "TU-20261219-AAAAAA".to_owned())) };
    let one = db.read(move |c| ops::audit(c, &ayu, &filter, None, 50)).await;
    assert_eq!((one.rows.len(), one.rows[0].note.as_deref()), (3, Some("as agreed")));
    assert_eq!(one.rows[0].after.as_ref().unwrap()["state"], "credited");

    let ayu = house.ayu.operator.clone();
    let first = db.read(move |c| ops::ledger(c, &ayu, None, 2)).await;
    let (ayu, id) = (house.ayu.operator.clone(), house.sample.rina.id);
    let rest = db.read(move |c| ops::ledger_of(c, &ayu, id, first.next.as_ref(), 2)).await;
    assert_eq!((first.rows.len(), rest.rows.len(), rest.next), (2, 1, None));
}

#[tokio::test]
async fn par_163_health_says_who_runs_and_what_waits() {
    let house = house().await;
    let db = &house.db;
    db.store.go_live("blue").await.unwrap();
    db.write(|tx| {
        let now = tx.now();
        for ago in 0..40 {
            jobs::minute(
                tx,
                Ms::new(now.get() - ago * 60_000),
                &[("core_p95_us", 500 + ago), ("first_byte_p95_ms:1", 300)],
            )?;
        }
        jobs::finished(tx, "purge", Some("no room"), None)
    })
    .await;
    let ayu = house.ayu.operator.clone();
    let health = db.read(move |c| ops::health(c, &ayu)).await;
    let server = &health.servers[0];
    assert_eq!((server.slot.as_str(), server.is_this), ("blue", true));
    assert_eq!((health.holds, health.schema), (3, 1));
    assert_eq!(health.jobs.iter().find(|job| job.name == "purge").unwrap().error.as_deref(), Some("no room"));
    assert_eq!(health.speed.own_p95_us, Some(500));
    assert!((3..=4).contains(&health.speed.own_day.len()) && health.database_bytes > 1_000_000);
    assert_eq!(
        health.outbox.waiting,
        db.one::<i64>("SELECT count(*) FROM outbox WHERE state = 'queued'").await.unsigned_abs()
    );
    let today = house.today().await;
    let anthropic = today.providers.iter().find(|p| p.name == "Anthropic").unwrap();
    assert_eq!(anthropic.first_token_ms, Some(300));
}
