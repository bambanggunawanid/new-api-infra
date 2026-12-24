//! Settings, catalogue and switches: at once new here, within a second everywhere.

use std::sync::Arc;
use std::time::{Duration, Instant};

use blance_common::{Country, Id, Key, KeyId, ModelId, Ms, PriceId, ProviderId, UserId, Usr};
use blance_money::{Micros, Price};
use blance_shapes::Code;
use blance_store::catalogue::Countries;
use blance_store::ledger::{self, Admission, Refusal, Reserve};
use blance_store::names::{ModelState, ProviderKeyState, ProviderState, Wire};
use blance_store::settings::{self, SettingError};
use blance_store::signals::Stop;
use blance_store::switches::{self, Asking, NewSwitch, Target};
use blance_store::{StoreError, places};
use blance_vault::Purpose;
use serde_json::json;

use crate::common::*;

#[tokio::test]
async fn server_1b_a_setting_is_in_force_here_at_once_and_elsewhere_within_a_second() {
    let (here, there) = {
        let db = Db::empty();
        let second = db.second();
        (db, second)
    };
    assert!(here.store.settings().signup.open);
    here.store.write(|tx| settings::set(tx, "signup.open", &json!(false), "operator:rina")).await.unwrap();
    assert!(!here.store.settings().signup.open, "as soon as the change has answered");
    let start = Instant::now();
    eventually("the other server knows", async || !there.store.settings().signup.open).await;
    assert!(start.elapsed() < Duration::from_secs(1), "{:?}", start.elapsed());
    let by: String = here.one("SELECT updated_by FROM settings").await;
    assert_eq!(by, "operator:rina");
    here.store.write(|tx| settings::reset(tx, "signup.open")).await.unwrap();
    assert!(here.store.settings().signup.open);
}

#[tokio::test]
async fn a_change_with_plain_sql_of_another_crate_is_noticed_too() {
    let db = Db::shop().await;
    assert_eq!(db.store.catalogue().model("plain").unwrap().state, ModelState::On);
    db.sql("UPDATE models SET state = 'hidden', name = 'New' WHERE slug = 'plain'").await;
    let catalogue = db.store.catalogue();
    assert_eq!(
        (catalogue.model("plain").unwrap().state, catalogue.model("plain").unwrap().name.as_str()),
        (ModelState::Hidden, "New")
    );
    // A table without row numbers, and deleting everything at once.
    db.sql("INSERT INTO switches (scope, target, reason, stop_running, set_by, set_at) VALUES ('all', '', 'test', 0, 'x', 0)").await;
    assert_eq!(db.store.catalogue().switches.len(), 1);
    db.sql("DELETE FROM switches").await;
    assert!(db.store.catalogue().switches.is_empty());
}

#[tokio::test]
async fn a_snapshot_stays_the_same_while_nothing_behind_it_changes() {
    let db = Db::shop().await;
    let (catalogue, settings, vault) = (db.store.catalogue(), db.store.settings(), db.store.vault());
    for _ in 0..5 {
        db.request(1).await;
    }
    // Long enough for the watcher to have looked.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(Arc::ptr_eq(&catalogue, &db.store.catalogue()));
    assert!(Arc::ptr_eq(&settings, &db.store.settings()));
    assert!(Arc::ptr_eq(&vault, &db.store.vault()));
}

#[tokio::test]
async fn a_change_that_is_taken_back_changes_no_snapshot() {
    let db = Db::shop().await;
    let result = db
        .store
        .write(|tx| {
            settings::set(tx, "home.low_days", &json!(9), "x")?;
            Err::<(), _>(SettingError::Unknown("something else".to_owned()))
        })
        .await;
    assert!(result.is_err());
    assert_eq!(db.store.settings().home.low_days, 3);
}

#[tokio::test]
async fn settings_refuse_what_they_cannot_be_and_survive_what_is_there() {
    let db = Db::empty();
    let refused = db.store.write(|tx| settings::set(tx, "pay.min_idr", &json!(0), "x")).await.unwrap_err();
    assert_eq!(refused.to_string(), "pay.min_idr: write whole rupiah from 1 to 1.000.000.000.");
    assert!(db.store.write(|tx| settings::reset(tx, "pay.nothing")).await.is_err());
    // Written by hand, or by another version.
    db.sql("INSERT INTO settings VALUES ('pay.min_idr', '\"much\"', 0, 'x'), ('new.thing', '1', 0, 'x'), ('pay.minutes', '30', 0, 'x')").await;
    let now = db.store.settings();
    assert_eq!((now.pay.min_idr, now.pay.minutes), (20_000, 30), "the default for the bad one, the others as they are");

    // Facts of the program itself.
    db.store.write(|tx| settings::remember(tx, "master.copy_confirmed", &json!(5))).await.unwrap();
    assert_eq!(db.read(|c| settings::recall(c, "master.copy_confirmed")).await, Some(json!(5)));
    assert_eq!(db.read(|c| settings::recall(c, "never.told")).await, None);
    assert!(db.store.write(|tx| settings::remember(tx, "signup.open", &json!(5))).await.is_err());
}

/// Rows of `prices` never change, so a typing error in a price of tomorrow is corrected by a row right behind it.
#[tokio::test]
async fn a_planned_price_that_was_replaced_before_it_began_never_counts() {
    let db = Db::shop().await;
    let start = db.store.now();
    let add = async |id: i64, starts_at: Ms, created_at: Ms| {
        db.write(move |tx| {
            let sql = "INSERT INTO prices (id, model_id, starts_at, input, output, write_5m, write_1h, read, created_at, created_by)
                       VALUES (?1, 1, ?2, 5, 5, 5, 5, 0, ?3, 'x')";
            Ok(tx.execute(sql, (id, starts_at, created_at))?)
        })
        .await;
    };
    let ids = || {
        let catalogue = db.store.catalogue();
        catalogue.model("plain").unwrap().prices.iter().map(|p| p.id.0).filter(|id| *id >= 20).collect::<Vec<_>>()
    };
    let begins = start.plus(DAY);
    add(20, begins, start).await;
    add(21, Ms::new(begins.get() + 1), start).await;
    assert_eq!(ids(), [21]);
    // One that was in force stays in the history, however fast the next one came.
    add(22, begins.plus(MINUTE), begins.plus(MINUTE)).await;
    add(23, Ms::new(begins.plus(MINUTE).get() + 500), Ms::new(begins.plus(MINUTE).get() + 500)).await;
    assert_eq!(ids(), [21, 22, 23]);
}

#[tokio::test]
async fn the_catalogue_has_models_with_their_routes_and_the_price_in_force() {
    let db = Db::shop().await;
    db.sql("UPDATE routes SET priority = 5 WHERE id = 1").await;
    let start = db.store.now();
    db.write(move |tx| {
        let sql = "INSERT INTO prices (id, model_id, starts_at, input, output, write_5m, write_1h, read, created_at, created_by)
                   VALUES (20, 1, ?1, 2000000, 2000000, 2000000, 2000000, 0, 0, 'x')";
        tx.execute(sql, [start.plus(MINUTE)])?;
        tx.execute(
            "INSERT INTO models (id, slug, name, maker, context_tokens, max_output, default_output, created_at, updated_at)
             VALUES (9, 'next', 'Next', 'm', 1, 1, 1, ?1, 0)",
            [start],
        )?;
        tx.execute(
            "INSERT INTO prices (model_id, starts_at, input, output, write_5m, write_1h, read, created_at, created_by)
             VALUES (9, ?1, 5, 5, 5, 5, 5, 0, 'x')",
            [start.plus(DAY)],
        )?;
        Ok(())
    })
    .await;
    let catalogue = db.store.catalogue();
    let plain = catalogue.model("plain").unwrap();
    assert_eq!(plain.price_at(start).unwrap().id, PriceId(1));
    // A planned price starts by itself: nothing changes in the database at that moment.
    assert_eq!(plain.price_at(start.plus(MINUTE)).unwrap().id, PriceId(20));
    assert!(catalogue.model("next").unwrap().price_at(start).is_none(), "its first price has not started");
    assert_eq!(catalogue.model("next").unwrap().created_at, start, "the list of models tells it");
    assert!(plain.price_at(start).unwrap().cost.is_some());
    assert_eq!(plain.routes.iter().map(|r| r.provider).collect::<Vec<_>>(), [ProviderId(2), ProviderId(1)]);
    assert!(plain.has("tools") && !plain.has("vision"));
    assert!(
        matches!(catalogue.model_by_id(FLAT).unwrap().price_at(start).unwrap().price, Price::Request { each } if each == RP(652))
    );
    assert!(matches!(
        catalogue.model_by_id(LONG).unwrap().price_at(start).unwrap().price,
        Price::Tokens { long: Some(long), .. } if long.over == 1_000 && long.rates.output == 20_000
    ));
    assert!(catalogue.model("nothing").is_none() && catalogue.model_by_id(ModelId(99)).is_none());
    let provider = catalogue.provider(ProviderId(1)).unwrap();
    assert_eq!(
        (provider.wire, provider.state, &provider.countries),
        (Wire::Anthropic, ProviderState::On, &Countries::Everywhere)
    );
}

#[tokio::test]
async fn security_7_provider_keys_are_opened_and_belong_to_the_address() {
    let db = Db::shop().await;
    db.write(|tx| {
        for (id, provider) in [(1, 1), (2, 1), (3, 2)] {
            let place = places::provider_key(id, "https://api.example.com")?;
            let sealed = tx.seal(Purpose::Provider, &place, format!("sk-secret-{id}").as_bytes())?;
            tx.execute(
                "INSERT INTO provider_keys (id, provider_id, secret_enc, shown_last4, created_at) VALUES (?1, ?2, ?3, 'abcd', 0)",
                (id, provider, sealed),
            )?;
        }
        Ok(())
    })
    .await;
    let catalogue = db.store.catalogue();
    let keys = &catalogue.provider(ProviderId(1)).unwrap().keys;
    assert_eq!(
        keys.iter().map(|k| k.secret.as_ref().unwrap().expose().as_str()).collect::<Vec<_>>(),
        ["sk-secret-1", "sk-secret-2"]
    );
    assert_eq!((keys[0].state, keys[0].last4.as_str()), (ProviderKeyState::On, "abcd"));
    assert!(!format!("{catalogue:?}").contains("sk-secret"));
    // Another path on the same host changes nothing; another host does.
    db.sql("UPDATE providers SET base_url = 'https://api.example.com/v2' WHERE id = 1").await;
    assert!(db.store.catalogue().provider(ProviderId(1)).unwrap().keys[0].secret.is_some());
    db.sql("UPDATE providers SET base_url = 'https://evil.example' WHERE id = 1").await;
    let catalogue = db.store.catalogue();
    assert!(catalogue.provider(ProviderId(1)).unwrap().keys.iter().all(|k| k.secret.is_none()));
    assert!(catalogue.provider(ProviderId(2)).unwrap().keys[0].secret.is_some(), "the others go on working");
    db.sql("UPDATE providers SET state = 'deleted' WHERE id = 2").await;
    assert!(db.store.catalogue().provider(ProviderId(2)).unwrap().keys.is_empty());
}

fn stop(target: Target) -> NewSwitch {
    NewSwitch { target, reason: "a test".to_owned(), public_text: None, stop_running: false, until: None }
}

#[tokio::test]
async fn security_2_every_kind_of_stop_holds_in_the_reserve_itself() {
    let db = Db::shop().await;
    let (user, key): (Id<Usr>, Id<Key>) = db
        .read(|c| {
            let sql = "SELECT u.public_id, k.public_id FROM users u JOIN api_keys k ON k.user_id = u.id";
            Ok(c.query_row(sql, (), |r| Ok((r.get(0)?, r.get(1)?)))?)
        })
        .await;
    let country = Country::parse("ID").unwrap();
    for (target, code) in [
        (Target::All, Code::ServicePaused),
        (Target::Customer(user), Code::AccountOnHold),
        (Target::Key(key), Code::KeyBlocked),
        (Target::Model(MODEL), Code::ModelPaused),
        (Target::Provider(ProviderId(1)), Code::ModelUnavailable),
        (Target::CustomerProvider(user, ProviderId(1)), Code::ModelUnavailable),
        (Target::Country(country), Code::CountryNotSupported),
    ] {
        let reserve = Reserve { country: Some(country), ..want(output(1)) };
        db.write(move |tx| switches::set(tx, &stop(target), "operator:rina")).await;
        let refused = db.write(move |tx| ledger::reserve(tx, &reserve)).await;
        let Admission::Refused(refusal) = refused else { panic!("{target:?}") };
        assert_eq!(refusal.code(), code);
        assert!(matches!(&refusal, Refusal::Switched(s) if s.target == target && s.set_by == "operator:rina"));
        assert!(db.write(move |tx| switches::lift(tx, &target)).await);
        assert!(!db.write(move |tx| switches::lift(tx, &target)).await);
    }
    // Stops for others are in nobody's way.
    db.write(|tx| {
        for target in [
            Target::Customer(Id::random()),
            Target::Key(Id::random()),
            Target::Model(DEAR),
            Target::Provider(ProviderId(2)),
            Target::Signup,
            Target::DeviceFlow,
            Target::Country(Country::parse("SG").unwrap()),
        ] {
            switches::set(tx, &stop(target), "x")?;
        }
        Ok(())
    })
    .await;
    db.hold(output(1)).await;
    // Another provider for the same request is asked about again.
    let asking = Asking { user, key, model: MODEL, provider: Some(ProviderId(2)), country: None };
    let standing = db.read(move |c| switches::standing(c, &asking)).await;
    assert_eq!(standing.unwrap().target, Target::Provider(ProviderId(2)));
}

#[tokio::test]
async fn a_stop_can_lift_itself_and_can_be_replaced() {
    let db = Db::shop().await;
    let until = db.store.now().plus(MINUTE);
    let switch = NewSwitch { until: Some(until), public_text: Some("Back at 15:00.".to_owned()), ..stop(Target::All) };
    db.write(move |tx| switches::set(tx, &switch, "host")).await;
    let Refusal::Switched(standing) = db.refusal(output(1)).await else { panic!() };
    assert_eq!((standing.until, standing.public_text.as_deref()), (Some(until), Some("Back at 15:00.")));
    assert!(db.store.catalogue().switch(&Target::All, db.store.now()).is_some());
    db.clock.advance(MINUTE);
    db.hold(output(1)).await;
    assert!(db.store.catalogue().switch(&Target::All, db.store.now()).is_none());
    db.write(|tx| switches::set(tx, &stop(Target::All), "host")).await;
    assert!(matches!(db.refusal(output(1)).await, Refusal::Switched(s) if s.until.is_none()));
    let two_letters = NewSwitch { reason: "ab".to_owned(), ..stop(Target::Signup) };
    assert!(
        db.store.write(move |tx| switches::set(tx, &two_letters, "x")).await.is_err(),
        "a reason has three characters"
    );
}

#[tokio::test]
async fn a_stop_for_running_requests_sends_its_signal_and_writes_the_journal() {
    let db = Db::shop().await;
    let lines = Arc::new(std::sync::Mutex::new(Vec::new()));
    let written = lines.clone();
    db.store.on_closed(move |closed| written.lock().unwrap().extend(closed.iter().map(|c| c.line())));
    db.store.on_closed(|lines| assert!(lines.is_empty(), "only the first one counts"));
    let mut signals = db.store.signals().await.unwrap();
    db.write(|tx| {
        switches::set(tx, &NewSwitch { stop_running: true, ..stop(Target::Provider(ProviderId(1))) }, "x")?;
        // Nothing of these runs, so there is nothing to stop.
        switches::set(tx, &NewSwitch { stop_running: true, ..stop(Target::Signup) }, "x")?;
        switches::set(tx, &stop(Target::All), "x")?;
        Ok(())
    })
    .await;
    assert_eq!(signals.next().await.unwrap().stop, Stop::Provider(ProviderId(1)));
    let none = tokio::time::timeout(Duration::from_millis(300), signals.next()).await;
    assert!(none.is_err());
    let lines = lines.lock().unwrap();
    assert_eq!(lines.len(), 3);
    assert!(lines[0].contains(r#""kind":"switch_set","id":"provider|1""#), "{lines:?}");
}

#[tokio::test]
async fn who_does_not_exist_has_no_money() {
    let db = Db::shop().await;
    assert_eq!(db.wallet().await.balance, RP(100_000));
    assert_eq!(db.read(|c| ledger::wallet(c, UserId(2))).await.balance, Micros::ZERO);
    let nobody = db.store.read(|c| ledger::wallet(c, UserId(9))).await;
    assert!(matches!(nobody, Err(StoreError::NotFound(_))));
    assert!(matches!(db.store.read(|c| ledger::key_money(c, KeyId(9), c.now())).await, Err(StoreError::NotFound(_))));
    assert!(db.store.write(|tx| ledger::set_low_level(tx, UserId(9), RP(1))).await.is_err());
}
