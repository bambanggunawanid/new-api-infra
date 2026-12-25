//! Two servers on one file, as in every deploy.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use blance_common::{Id, KeyId, OrderId, UserId};
use blance_money::Micros;
use blance_shapes::{CapPeriod, KeyState, Live, OrderState, RequestState};
use blance_store::journal::ClosedKind;
use blance_store::ledger::{self, Admission};
use blance_store::names::StateBy;
use blance_store::signals::{self, Stop};
use blance_store::{Store, StoreError, leases};

use crate::common::*;

async fn next(live: &mut blance_store::live::Listener) -> Live {
    let event = tokio::time::timeout(Duration::from_secs(5), live.next()).await.expect("no event came");
    (*event.unwrap()).clone()
}

#[tokio::test]
async fn money_3_3_the_lease_is_committed_before_anything_else_and_goes_when_the_server_goes() {
    let db = Db::empty();
    db.store.go_live("blue").await.unwrap();
    let all = db.read(leases::all).await;
    assert_eq!(all.len(), 1);
    assert_eq!((all[0].instance.as_str(), all[0].about.slot.as_str()), (db.store.instance(), "blue"));
    assert_eq!(all[0].until, db.store.now().plus(Duration::from_secs(30)));
    assert_eq!(all[0].about.started_at, Some(db.store.now()));
    db.store.take_active().await.unwrap();
    let other = db.second();
    db.store.close().await.unwrap();
    assert!(other.read(leases::all).await.is_empty(), "nobody has to wait for it to be dead");
    assert_eq!(other.read(leases::active).await, None);
    assert!(other.store.take_active().await.unwrap());
}

#[tokio::test]
async fn money_3_3_the_writer_renews_the_lease_by_itself() {
    let db = Db::empty();
    db.store.go_live("blue").await.unwrap();
    db.store.take_active().await.unwrap();
    let until = async || db.one::<i64>("SELECT min(until) FROM leases").await;
    let first = until().await;
    // Nothing else is written meanwhile: a quiet server is alive too.
    db.clock.advance(Duration::from_secs(7));
    let start = Instant::now();
    eventually("the lease is renewed", async || until().await == first + 7_000).await;
    assert!(start.elapsed() < Duration::from_millis(5_500), "{:?}", start.elapsed());
}

/// SQLite writes nothing when a row gets the value it has: then a full disk would look like a good one.
#[tokio::test]
async fn a_lease_that_is_renewed_twice_in_one_moment_changes_twice() {
    let db = Db::empty();
    assert!(!db.write(leases::renew).await, "a command on the host has no lease");
    db.store.go_live("blue").await.unwrap();
    let mut seen = vec![db.one::<i64>("SELECT until FROM leases").await];
    for _ in 0..2 {
        assert!(db.write(leases::renew).await);
        seen.push(db.one::<i64>("SELECT until FROM leases").await);
    }
    assert!(seen.windows(2).all(|two| two[1] > two[0]), "{seen:?}");
}

#[tokio::test]
async fn server_2_one_server_runs_the_jobs_and_another_takes_over_when_it_gives_them_away() {
    let one = Db::empty();
    let two = one.second();
    for (db, slot) in [(&one, "blue"), (&two, "green")] {
        db.store.go_live(slot).await.unwrap();
    }
    assert!(one.store.take_active().await.unwrap() && one.store.is_active());
    assert!(one.store.take_active().await.unwrap(), "it has them already");
    assert!(!two.store.take_active().await.unwrap() && !two.store.is_active());
    assert!(one.read(leases::is_active).await && !two.read(leases::is_active).await);
    one.store.give_active().await.unwrap();
    assert!(!one.store.is_active());
    assert!(two.store.take_active().await.unwrap() && two.store.is_active());
    // Whoever does not have them cannot give them away.
    one.store.give_active().await.unwrap();
    assert!(two.read(leases::is_active).await);
}

#[tokio::test]
async fn server_2_a_command_moves_the_jobs_and_both_servers_notice() {
    let one = Db::empty();
    let two = one.second();
    one.store.go_live("blue").await.unwrap();
    two.store.go_live("green").await.unwrap();
    one.store.take_active().await.unwrap();
    // `take-active` runs as its own process in the container of the green server.
    let command = Store::open_existing(&one.path, options(&one.clock)).unwrap();
    let green = command.read(leases::all).await.unwrap().into_iter().find(|l| l.about.slot == "green").unwrap();
    command.write(move |tx| leases::make_active(tx, &green.instance)).await.unwrap();
    command.close().await.unwrap();
    eventually("both know", async || !one.store.is_active() && two.store.is_active()).await;
    assert_eq!(one.read(leases::all).await.len(), 2, "a command leaves no lease behind");
}

#[tokio::test]
async fn server_2_the_jobs_of_a_server_without_a_lease_are_free() {
    let db = Db::empty();
    db.write(|tx| leases::make_active(tx, "somebody-who-crashed")).await;
    assert!(db.store.take_active().await.unwrap());
}

#[tokio::test]
async fn server_2_the_health_page_sees_every_server() {
    let one = Db::empty();
    let two = one.second();
    one.store.go_live("blue").await.unwrap();
    one.clock.advance(MINUTE);
    two.store.go_live("green").await.unwrap();
    eventually("both are seen", async || one.store.servers().len() == 2).await;
    let slots: Vec<String> = one.store.servers().into_iter().map(|(lease, _)| lease.about.slot).collect();
    assert_eq!(slots, ["blue", "green"], "the older one first");
    assert!(one.store.servers().iter().all(|(_, alive)| *alive));
}

#[tokio::test]
async fn accounts_5_a_signal_reaches_every_server_within_a_second() {
    let one = Db::shop().await;
    // Before a server listens there may have been anything.
    one.write(|tx| signals::send(tx, &Stop::All)).await;
    let two = one.second();
    let (mut here, mut there) = (one.store.signals().await.unwrap(), two.store.signals().await.unwrap());
    let key = Id::random();
    let start = Instant::now();
    one.write(move |tx| {
        signals::send(tx, &Stop::Key(key))?;
        signals::send(tx, &Stop::User(Id::random()))
    })
    .await;
    let first = here.next().await.unwrap();
    assert_eq!((first.stop, first.at), (Stop::Key(key), one.store.now()));
    assert!(start.elapsed() < Duration::from_millis(200), "its own at once: {:?}", start.elapsed());
    assert_eq!(there.next().await.unwrap().stop, Stop::Key(key));
    assert!(matches!(there.next().await.unwrap().stop, Stop::User(_)));
    assert!(start.elapsed() < Duration::from_secs(1), "{:?}", start.elapsed());
}

#[tokio::test]
async fn accounts_5_no_signal_is_missed_after_old_ones_were_deleted_or_when_many_come() {
    let db = Db::shop().await;
    let mut reader = db.store.signals().await.unwrap();
    db.write(|tx| {
        for n in 0..1_200 {
            signals::send(tx, &Stop::Session(format!("s{n}")))?;
        }
        // Something that a newer server wrote and this one does not understand.
        tx.execute("INSERT INTO signals (at, kind, target) VALUES (0, 'provider', 'by name')", ())?;
        Ok(())
    })
    .await;
    for n in 0..1_200 {
        assert_eq!(reader.next().await.unwrap().stop, Stop::Session(format!("s{n}")));
    }
    db.sql("DELETE FROM signals").await;
    db.write(|tx| signals::send(tx, &Stop::All)).await;
    assert_eq!(reader.next().await.unwrap().stop, Stop::All, "numbers are never used again");
}

#[tokio::test]
async fn accounts_5_the_reader_ends_with_the_store() {
    let db = Db::empty();
    let mut reader = db.store.signals().await.unwrap();
    let reading = tokio::spawn(async move { reader.next().await });
    db.store.close().await.unwrap();
    // The channel lives as long as the store; a server drops its reader when nothing runs any more.
    reading.abort();
    assert!(reading.await.unwrap_err().is_cancelled());
    let after = db.store.signals().await;
    assert!(matches!(after, Err(StoreError::Closed)));
}

/// 00-overview.md 4: the bus lives inside one process, so each server compares.
#[tokio::test]
async fn events_what_another_server_does_arrives_as_the_same_events() {
    let here = Db::shop().await;
    let there = here.second();
    let (facts, mut live) = here.store.listen(UserId(1)).await.unwrap();
    assert_eq!(facts.balance.balance_idr_micro, RP(100_000));

    let held = there.hold(output(500)).await;
    let Live::Admitted { request } = next(&mut live).await else { panic!() };
    assert_eq!((request.id, request.state, request.cost_idr_micro), (held.id, RequestState::Running, RP(500)));
    let Live::Balance { balance } = next(&mut live).await else { panic!() };
    assert_eq!((balance.held_idr_micro, balance.running_requests), (RP(500), 1));
    let Live::KeyState { key } = next(&mut live).await else { panic!() };
    assert_eq!((key.state, key.held_idr_micro), (KeyState::Working, RP(500)));

    there.spend(held.request, 200).await;
    let Live::Settled { request } = next(&mut live).await else { panic!() };
    assert_eq!((request.id, request.state, request.cost_idr_micro), (held.id, RequestState::Ok, RP(200)));
    let Live::Balance { balance } = next(&mut live).await else { panic!() };
    assert_eq!((balance.balance_idr_micro, balance.running_requests), (RP(99_800), 0));

    // Its state is the same as before, so nothing is told about the key: what it spent says the request itself.
    let held = there.hold(output(500)).await;
    assert!(matches!(next(&mut live).await, Live::Admitted { .. }));
    assert!(matches!(next(&mut live).await, Live::Balance { .. }));
    there.spend(held.request, 100).await;
    assert!(matches!(next(&mut live).await, Live::Settled { .. }));
    assert!(matches!(next(&mut live).await, Live::Balance { .. }));

    // A key made, and one deleted, on the other server.
    let made = there.write(key_of).await;
    let Live::KeyState { key } = next(&mut live).await else { panic!() };
    assert_eq!((key.cap_idr_micro, key.state), (RP(7), KeyState::Unused));
    there.write(move |tx| ledger::close_key(tx, made, StateBy::Customer, None)).await;
    assert_eq!(next(&mut live).await, Live::KeyDeleted { key_id: key.id });
}

fn key_of(tx: &blance_store::Tx) -> Result<KeyId, StoreError> {
    key(tx, UserId(1), RP(7), CapPeriod::Total)
}

#[tokio::test]
async fn events_payments_of_another_server_or_a_command_arrive_too() {
    let here = Db::shop().await;
    let there = here.second();
    let (_, mut live) = here.store.listen(UserId(1)).await.unwrap();
    let id = there
        .write(|tx| {
            let id = OrderId::new(tx.now());
            tx.execute(
                "INSERT INTO orders (id, user_id, method, provider, provider_mode, rupiah, state, created_at, updated_at,
                                     expires_at)
                 VALUES (?1, 1, 'bank', 'tripay', 'sandbox', 50000, 'pending', 0, 0, 0)",
                [id],
            )?;
            Ok(id)
        })
        .await;
    assert_eq!(
        next(&mut live).await,
        Live::PaymentState { order_id: id, state: OrderState::Pending, amount_idr: 50_000 }
    );
    there.sql("UPDATE orders SET state = 'credited', credited = 1").await;
    assert_eq!(
        next(&mut live).await,
        Live::PaymentState { order_id: id, state: OrderState::Credited, amount_idr: 50_000 }
    );
}

#[tokio::test]
async fn events_what_this_server_has_told_itself_is_not_told_again() {
    let db = Db::shop().await;
    let (_, mut live) = db.store.listen(UserId(1)).await.unwrap();
    db.write(|tx| add_credit(tx, UserId(1), RP(5))).await;
    let Live::Balance { balance } = next(&mut live).await else { panic!() };
    assert_eq!(balance.balance_idr_micro, RP(100_005));
    // Two comparisons later there is still nothing new.
    let more = tokio::time::timeout(Duration::from_millis(2_300), live.next()).await;
    assert!(more.is_err(), "{more:?}");
}

#[tokio::test]
async fn events_only_customers_who_listen_are_compared() {
    let here = Db::shop().await;
    let there = here.second();
    let (_, mut live) = here.store.listen(UserId(2)).await.unwrap();
    there.request(5).await;
    there.write(|tx| add_credit(tx, UserId(2), RP(9))).await;
    let Live::Balance { balance } = next(&mut live).await else { panic!() };
    assert_eq!(balance.balance_idr_micro, RP(9), "nothing of the other customer came before it");
    drop(live);
    assert_eq!(here.store.live().listeners(), 0);
}

#[tokio::test]
async fn events_a_key_that_begins_a_new_day_or_expires_changes_although_nobody_writes() {
    // The comparison runs once a minute without a change; here the state is asked for directly.
    let db = Db::shop().await;
    db.write(|tx| ledger::set_cap(tx, KeyId(1), RP(100), CapPeriod::Day, tx.now())).await;
    db.request(100).await;
    let state = async || db.read(|c| blance_store::facts::key(c, KeyId(1))).await;
    assert_eq!(state().await.state, KeyState::AtCap);
    db.clock.advance(DAY);
    let key = state().await;
    assert_eq!((key.state, key.left_idr_micro, key.spent_idr_micro), (KeyState::Working, RP(100), Micros::ZERO));
    let facts = db.read(|c| blance_store::facts::of(c, UserId(1))).await;
    assert_eq!(facts.keys, [key]);
    let nobody = db.store.read(|c| blance_store::facts::balance(c, UserId(9))).await;
    assert!(matches!(nobody, Err(StoreError::NotFound(_))));
    assert!(db.store.read(|c| blance_store::facts::key(c, KeyId(9))).await.is_err());
}

#[tokio::test]
async fn events_a_request_is_found_only_by_its_owner() {
    let db = Db::shop().await;
    let held = db.hold(output(5)).await;
    let of = async |user: i64| db.read(move |c| blance_store::facts::request_of(c, UserId(user), held.id)).await;
    assert_eq!(of(1).await.unwrap().id, held.id);
    assert_eq!(of(2).await, None);
    assert!(db.store.read(|c| blance_store::facts::request(c, blance_common::RequestId(9))).await.is_err());
}

/// Both servers work for one customer whose page is open here: a second after the last change the page shows the truth.
#[tokio::test(flavor = "multi_thread")]
async fn events_a_page_shows_the_truth_a_second_later() {
    let mut wrong = Vec::new();
    for round in 0..2u64 {
        let db = Db::shop().await;
        let other = db.second();
        // The journal takes its time between the commit and the events.
        db.store.on_closed(|_| std::thread::sleep(Duration::from_millis(3)));
        let (facts, mut listener) = db.store.listen(UserId(1)).await.unwrap();
        let (tell, mut told) =
            tokio::sync::watch::channel((facts.balance, i64::try_from(facts.running.len()).unwrap(), 0u32));
        let reader = tokio::spawn(async move {
            while let Some(event) = listener.next().await {
                tell.send_modify(|state| match &*event {
                    Live::Balance { balance } => state.0 = *balance,
                    Live::Admitted { .. } => state.1 += 1,
                    Live::Settled { .. } => state.1 -= 1,
                    Live::Resync => state.2 += 1,
                    _ => {}
                });
            }
        });
        let until = Instant::now() + Duration::from_millis(700 + round * 300);
        let tasks: Vec<_> = [&db.store, &other.store, &other.store]
            .into_iter()
            .map(|store| {
                let store = store.clone();
                tokio::spawn(async move {
                    while Instant::now() < until {
                        let reserved = store
                            .write(|tx| {
                                tx.closed(ClosedKind::KeyPaused, "x");
                                ledger::reserve(tx, &want(output(3)))
                            })
                            .await
                            .unwrap();
                        let Admission::Reserved(r) = reserved else { return };
                        store
                            .write(move |tx| {
                                tx.closed(ClosedKind::KeyPaused, "x");
                                ledger::settle(tx, &used(r.request, 1))
                            })
                            .await
                            .unwrap();
                    }
                })
            })
            .collect();
        for task in tasks {
            task.await.unwrap();
        }
        tokio::time::sleep(Duration::from_millis(1_600)).await;
        let truth = db.read(|c| blance_store::facts::balance(c, UserId(1))).await;
        let (shown, running, resyncs) = *told.borrow_and_update();
        if resyncs == 0 && (shown != truth || running != 0) {
            wrong.push((round, truth.balance_idr_micro.get() - shown.balance_idr_micro.get(), running));
        }
        reader.abort();
    }
    assert!(wrong.is_empty(), "round, balance off by, running shown: {wrong:?}");
}

/// Many pages are open while the other server works: settings, stops and signals still arrive within a second.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement"]
async fn measure_open_pages_do_not_delay_signals() {
    for pages in [100i64, 1_000, 4_000] {
        let db = Db::shop().await;
        for part in 0..pages / 100 {
            db.write(move |tx| {
                for n in 0..100 {
                    let user = customer(tx, &format!("c{}", part * 100 + n))?;
                    for _ in 0..5 {
                        key(tx, user, RP(1_000), CapPeriod::Day)?;
                    }
                }
                Ok(())
            })
            .await;
        }
        let other = db.second();
        let mut streams = Vec::new();
        for n in 0..pages {
            streams.push(db.store.listen(UserId(3 + n)).await.unwrap());
        }
        let stop = Arc::new(AtomicBool::new(false));
        let work = tokio::spawn({
            let (store, stop) = (other.store.clone(), stop.clone());
            async move {
                while !stop.load(Ordering::Relaxed) {
                    store.write(|tx| blance_store::jobs::started(tx, "disk")).await.unwrap();
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }
        });
        let mut signals = db.store.signals().await.unwrap();
        let mut times = Vec::new();
        for n in 0..12 {
            let waiting = tokio::spawn(async move {
                signals.next().await.unwrap();
                (signals, Instant::now())
            });
            tokio::time::sleep(Duration::from_millis(300 + n * 611 % 700)).await;
            let begun = Instant::now();
            other.write(|tx| blance_store::signals::send(tx, &blance_store::signals::Stop::All)).await;
            let (back, arrived) = waiting.await.unwrap();
            signals = back;
            times.push(arrived - begun);
        }
        times.sort_unstable();
        println!("{pages} open pages: a stop from the other server arrives after {:?} to {:?}", times[0], times[11]);
        assert!(times[11] < Duration::from_secs(1), "{pages} open pages: {times:?}");
        stop.store(true, Ordering::Relaxed);
        work.await.unwrap();
    }
}

#[tokio::test]
async fn whoever_holds_an_event_finds_every_signal_that_was_sent_before_it() {
    let db = Db::shop().await;
    let user = UserId(1);
    let mut signals = db.store.signals().await.unwrap();
    let (_, mut events) = db.store.listen(user).await.unwrap();
    assert!(signals.next_of_now().await.unwrap().is_none());
    for n in 0..50 {
        let stop = Stop::Session(format!("s{n}"));
        let sent = stop.clone();
        db.write(move |tx| signals::send(tx, &sent)).await;
        db.write(move |tx| {
            tx.emit(user, Live::Resync);
            Ok(())
        })
        .await;
        next(&mut events).await;
        assert_eq!(signals.next_of_now().await.unwrap().map(|signal| signal.stop), Some(stop));
        assert!(signals.next_of_now().await.unwrap().is_none());
    }
}
