//! The tables that the crates above share: notices, once, throttles, refusals, jobs, and what is deleted when.

use std::time::{Duration, Instant};

use blance_common::{Id, Key, KeyId, Ms, Req, UserId};
use blance_shapes::{CapPeriod, Code, Live, Notice, Private};
use blance_store::jobs;
use blance_store::names::{Channel, OutboxState};
use blance_store::once::{self, Once, Wish};
use blance_store::outbox::{self, Message, To};
use blance_store::refusals::{self, Refused};
use blance_store::throttles::{self, Rule};
use blance_store::{StoreError, Tx, purge};
use serde_json::json;

use crate::common::*;

const USER: UserId = UserId(1);

fn low() -> Notice {
    Notice::LowBalance { balance_idr_micro: RP(5) }
}

async fn push(db: &Db, notice: Notice, dedupe: &'static str) -> u32 {
    db.write(move |tx| outbox::push(tx, To::Customer(USER), &notice, dedupe)).await
}

async fn take(db: &Db, channel: Channel) -> Vec<Message> {
    db.write(move |tx| outbox::take(tx, channel, 50)).await
}

fn link(tx: &Tx, person: i64) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO telegram_links (public_id, user_id, telegram_user_id, state, created_at) VALUES (?1, 1, ?2, 'linked', 0)",
        (Id::<blance_common::Tgl>::random(), person),
    )?;
    Ok(())
}

#[tokio::test]
async fn a_notice_is_sealed_until_it_is_sent_and_then_wiped() {
    let db = Db::shop().await;
    let code = Notice::SignupCode { code: Private("834127".to_owned()), minutes: 15 };
    let to = To::Address { user: None, email: "someone@example.com" };
    db.write(move |tx| {
        assert_eq!(outbox::push(tx, to, &code, "signup:1")?, 1);
        assert_eq!(outbox::push(tx, to, &code, "signup:1")?, 0, "the same thing never twice");
        Ok(())
    })
    .await;
    let raw: (Vec<u8>, Vec<u8>, String) = db
        .read(|c| {
            let sql = "SELECT target_enc, facts_enc, kind FROM outbox";
            Ok(c.query_row(sql, (), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?)
        })
        .await;
    assert_eq!(raw.2, "signup_code");
    for bytes in [&raw.0, &raw.1] {
        assert!(!bytes.windows(6).any(|w| w == b"834127" || w == b"someon"));
    }
    let messages = take(&db, Channel::Email).await;
    let [message] = &messages[..] else { panic!("{messages:?}") };
    assert_eq!(message.target.as_ref().unwrap().expose(), "someone@example.com");
    assert!(matches!(&message.notice, Notice::SignupCode { code, minutes: 15 } if code.0 == "834127"));
    assert!(!format!("{message:?}").contains("834127") && !format!("{message:?}").contains("someone"));
    let id = message.id;
    db.write(move |tx| outbox::done(tx, id)).await;
    let left: i64 = db
        .one("SELECT count(*) FROM outbox WHERE target_enc IS NOT NULL OR facts_enc IS NOT NULL OR sent_at IS NULL")
        .await;
    assert_eq!(left, 0);
    assert!(take(&db, Channel::Email).await.is_empty());
}

#[tokio::test]
async fn a_customer_hears_on_the_ways_they_chose() {
    let db = Db::shop().await;
    db.write(|tx| {
        link(tx, 77)?;
        link(tx, 78)
    })
    .await;
    // Nothing chosen: mail and every linked Telegram.
    assert_eq!(push(&db, low(), "a").await, 3);
    assert_eq!(push(&db, low(), "a").await, 0);
    db.sql(r#"UPDATE users SET notices = '{"low_balance":{"mail":false},"key_at_cap":{"mail":true,"telegram":false}}' WHERE id = 1"#).await;
    assert_eq!(push(&db, low(), "b").await, 2);
    let at_cap = Notice::KeyAtCap {
        key_id: Id::random(),
        key_name: "k".to_owned(),
        cap_idr_micro: RP(1),
        cap_period: CapPeriod::Day,
    };
    assert_eq!(push(&db, at_cap, "c").await, 1);
    // What concerns the security of the account cannot be switched off, and mail-only notices stay mail.
    let signed_in = Notice::NewSignIn { at: Ms::new(0), place: "Jakarta".to_owned(), browser: "Firefox".to_owned() };
    assert_eq!(push(&db, signed_in, "d").await, 3);
    assert_eq!(push(&db, Notice::TotpOn { at: Ms::new(0) }, "e").await, 1);
    let mut people: Vec<String> =
        take(&db, Channel::Telegram).await.iter().map(|m| m.target.as_ref().unwrap().expose().clone()).collect();
    people.sort();
    assert_eq!(people, ["77", "77", "77", "78", "78", "78"]);
    // Without a confirmed address there is no mail.
    db.sql("UPDATE users SET email_verified_at = NULL, notices = '{}' WHERE id = 1").await;
    assert_eq!(push(&db, low(), "f").await, 2);
    let wrong =
        db.store.write(|tx| outbox::push(tx, To::Customer(USER), &Notice::TestMail { by: "x".to_owned() }, "g")).await;
    assert!(wrong.is_err(), "that is a notice for operators");
    let nobody = db.store.write(|tx| outbox::push(tx, To::Customer(UserId(9)), &low(), "h")).await;
    assert!(matches!(nobody, Err(StoreError::NotFound(_))));
}

#[tokio::test]
async fn a_message_is_leased_for_a_minute() {
    let db = Db::shop().await;
    push(&db, low(), "a").await;
    let (one, two) = (take(&db, Channel::Email).await, take(&db, Channel::Email).await);
    assert_eq!((one.len(), one[0].tries, two.len()), (1, 1, 0));
    // The sender died. Somebody else takes it.
    db.clock.advance(outbox::LEASE);
    let again = take(&db, Channel::Email).await;
    assert_eq!((again[0].id, again[0].tries), (one[0].id, 2));
    assert_eq!(
        db.read(|c| outbox::state_of(c, USER, blance_shapes::NoticeKind::LowBalance)).await,
        Some(OutboxState::Sending)
    );
}

#[tokio::test]
async fn failed_messages_come_back_after_growing_pauses_until_they_are_too_old() {
    let db = Db::shop().await;
    db.write(|tx| outbox::push(tx, To::Customer(USER), &Notice::TotpOn { at: tx.now() }, "a")).await;
    let id = take(&db, Channel::Email).await[0].id;
    for pause in [30, 120, 600, 3_600, 21_600, 21_600] {
        db.write(move |tx| outbox::retry(tx, id, "451 <rina@example.com> try later")).await;
        let waiting = db.read(|c| outbox::waiting(c, Channel::Email)).await;
        assert_eq!((waiting.messages, waiting.reply.as_deref()), (1, Some("451 [address] try later")));
        db.clock.advance(Duration::from_secs(pause - 1));
        assert!(take(&db, Channel::Email).await.is_empty(), "{pause}");
        db.clock.advance(Duration::from_secs(1));
        assert_eq!(take(&db, Channel::Email).await.len(), 1, "{pause}");
    }
    // 72 hours are the end of this kind of notice. Old news is not sent.
    db.clock.advance(DAY * 3);
    assert!(take(&db, Channel::Email).await.is_empty());
    let (state, facts): (String, Option<Vec<u8>>) =
        db.read(|c| Ok(c.query_row("SELECT state, facts_enc FROM outbox", (), |r| Ok((r.get(0)?, r.get(1)?)))?)).await;
    assert_eq!((state.as_str(), facts), ("expired", None));
    // Late answers change nothing any more.
    db.write(move |tx| outbox::retry(tx, id, "x")).await;
    db.write(move |tx| outbox::gone(tx, id, "x")).await;
    assert_eq!(db.one::<String>("SELECT state FROM outbox").await, "expired");
}

#[tokio::test]
async fn after_an_outage_of_telegram_its_messages_come_within_five_minutes() {
    let db = Db::shop().await;
    db.write(|tx| outbox::push(tx, To::Operators, &Notice::TestMail { by: "ana".to_owned() }, "a")).await;
    let id = take(&db, Channel::TelegramOps).await[0].id;
    for pause in [30, 120, 300, 300, 300, 300, 300] {
        db.write(move |tx| outbox::retry(tx, id, "Telegram did not take it")).await;
        db.clock.advance(Duration::from_secs(pause - 1));
        assert!(take(&db, Channel::TelegramOps).await.is_empty(), "{pause}");
        db.clock.advance(Duration::from_secs(1));
        assert_eq!(take(&db, Channel::TelegramOps).await.len(), 1, "{pause}");
    }
}

#[tokio::test]
async fn a_message_is_silent_when_it_goes_out_at_night_whenever_it_was_written() {
    let db = Db::shop().await;
    db.write(|tx| link(tx, 77)).await;
    let at = |text: &str| Ms::parse(text).unwrap();
    db.clock.set(at("2026-12-23T21:59:50+07:00"));
    push(&db, low(), "a").await;
    assert!(!take(&db, Channel::Telegram).await[0].silent);
    db.clock.set(at("2026-12-24T03:00:00+07:00"));
    assert!(take(&db, Channel::Telegram).await[0].silent);
    db.clock.set(at("2026-12-24T07:00:00+07:00"));
    assert!(!take(&db, Channel::Telegram).await[0].silent);
}

#[tokio::test]
async fn whoever_blocked_the_bot_gets_nothing_more_there() {
    let db = Db::shop().await;
    db.write(|tx| link(tx, 77)).await;
    push(&db, low(), "a").await;
    let id = take(&db, Channel::Telegram).await[0].id;
    db.write(move |tx| outbox::gone(tx, id, "Forbidden: bot was blocked by the user")).await;
    assert_eq!(db.one::<String>("SELECT state FROM outbox WHERE channel = 'telegram'").await, "failed");
    assert_eq!(push(&db, low(), "b").await, 1, "only the mail is left");
    // An address that does not exist ends only this one message.
    let id = take(&db, Channel::Email).await[0].id;
    db.write(move |tx| outbox::gone(tx, id, "550 no such user")).await;
    assert_eq!(push(&db, low(), "c").await, 1);
}

#[tokio::test]
async fn a_notice_that_cannot_be_read_here_waits_for_the_server_that_can() {
    let db = Db::shop().await;
    push(&db, low(), "a").await;
    db.write(|tx| {
        let id: Id<blance_common::Out> = tx.query_row("SELECT public_id FROM outbox", (), |r| r.get(0))?;
        let newer = tx.seal(
            blance_vault::Purpose::Customer,
            &blance_store::places::outbox_facts(id),
            br#"{"kind":"new_in_2028","x":1}"#,
        )?;
        tx.execute("UPDATE outbox SET facts_enc = ?1", [newer])?;
        Ok(())
    })
    .await;
    assert!(take(&db, Channel::Email).await.is_empty());
    assert_eq!(db.read(|c| outbox::waiting(c, Channel::Email)).await.messages, 1);
}

#[tokio::test]
async fn accounts_16_the_same_wish_gives_the_same_answer() {
    let db = Db::empty();
    let ask = async |actor: &'static str, token: u8, body: u8, answer: &'static str| {
        db.write(move |tx| {
            let (token, body_hash) = ([token; 32], [body; 32]);
            once::first(tx, &Wish { scope: "api:key", actor, token: &token, body_hash: &body_hash }, answer)
        })
        .await
    };
    let at = db.store.now();
    assert_eq!(ask("dev_a", 1, 1, "key_1").await, Once::First);
    db.clock.advance(MINUTE);
    assert_eq!(ask("dev_a", 1, 1, "key_2").await, Once::Again { answer: "key_1".to_owned(), at });
    assert_eq!(ask("dev_a", 1, 2, "key_3").await, Once::Conflict);
    assert_eq!(ask("dev_b", 1, 1, "key_4").await, Once::First, "another token never sees it");
    // What was not committed was never wished.
    let failed: Result<(), StoreError> = db
        .store
        .write(|tx| {
            let wish = Wish { scope: "s", actor: "a", token: &[9; 32], body_hash: &[9; 32] };
            assert_eq!(once::first(tx, &wish, "x")?, Once::First);
            Err(StoreError::Refused("no"))
        })
        .await;
    assert!(failed.is_err());
    db.clock.advance(DAY + Duration::from_millis(1));
    let purged = purge::run(&db.store).await.unwrap();
    assert_eq!(purged, [("once", 2)]);
    assert_eq!(ask("dev_a", 1, 2, "key_5").await, Once::First, "a day later it is a new wish");
}

#[tokio::test]
async fn throttles_count_in_windows_and_block() {
    let db = Db::empty();
    let rule = Rule { most: 3, window: Duration::from_secs(900), block: Duration::from_secs(600) };
    let fail = async || db.write(move |tx| throttles::fail(tx, "login:usr_1", rule)).await;
    assert_eq!(fail().await.wait(db.store.now()), None);
    db.clock.advance(Duration::from_secs(899));
    assert_eq!(fail().await.fails, 2);
    db.clock.advance(Duration::from_secs(1));
    assert_eq!(fail().await.fails, 1, "a new window");
    fail().await;
    let blocked = fail().await;
    assert_eq!(blocked.wait(db.store.now()), Some(Duration::from_secs(600)));
    db.clock.advance(Duration::from_secs(600));
    assert_eq!(blocked.wait(db.store.now()), None);
    let kept = db.read(|c| throttles::get(c, "login:usr_1")).await.unwrap();
    assert_eq!(kept, blocked);
    // A clock that is set back does not keep a window open for longer.
    db.clock.set(db.store.now().minus(DAY));
    assert_eq!(fail().await.fails, 1);

    db.write(move |tx| {
        throttles::save(tx, "code:usr_1", &blocked)?;
        throttles::save(tx, "login:usr_2", &blocked)?;
        throttles::clear(tx, "login:usr_1")
    })
    .await;
    assert_eq!(db.one::<i64>("SELECT count(*) FROM throttles").await, 2);
    assert!(db.read(|c| throttles::get(c, "login:usr_1")).await.is_none());
}

#[tokio::test]
async fn jobs_leave_their_last_run_and_small_facts() {
    let db = Db::empty();
    let start = db.store.now();
    db.write(|tx| jobs::started(tx, "purge")).await;
    db.clock.advance(MINUTE);
    db.write(|tx| jobs::finished(tx, "purge", None, Some(&json!({"rows": 5})))).await;
    let good = db.read(|c| jobs::last(c, "purge")).await.unwrap();
    assert_eq!(
        (good.started_at, good.finished_at, good.ok_at),
        (Some(start), Some(start.plus(MINUTE)), Some(start.plus(MINUTE)))
    );
    db.clock.advance(MINUTE);
    db.write(|tx| jobs::finished(tx, "purge", Some("the disk is full"), None)).await;
    let bad = db.read(|c| jobs::last(c, "purge")).await.unwrap();
    assert_eq!((bad.ok_at, bad.error.as_deref()), (Some(start.plus(MINUTE)), Some("the disk is full")));
    assert_eq!(bad.data, json!({"rows": 5}), "the last facts stay");
    // A host tool reports without having started anything here.
    db.write(|tx| jobs::finished(tx, "disk", None, Some(&json!({"used_percent": 41})))).await;
    let names: Vec<String> = db.read(jobs::all).await.into_iter().map(|run| run.name).collect();
    assert_eq!(names, ["disk", "purge"]);
    assert_eq!(db.read(|c| jobs::last(c, "never")).await, None);

    db.write(|tx| {
        jobs::minute(tx, tx.now(), &[("rss_bytes", 5), ("core_p95_us", 740)])?;
        jobs::minute(tx, tx.now().plus(Duration::from_secs(59)), &[("rss_bytes", 7)])?;
        jobs::minute(tx, tx.now().plus(MINUTE), &[("rss_bytes", 9)])
    })
    .await;
    let now = db.store.now();
    let series = db.read(move |c| jobs::minutes(c, "rss_bytes", now, now.plus(MINUTE * 2))).await;
    assert_eq!(series, [(now, 7), (now.plus(MINUTE), 9)]);
}

fn refused<'a>(key: i64, code: Code, model: &'a str, request: Id<Req>) -> Refused<'a> {
    Refused {
        user: USER,
        key: KeyId(key),
        key_id: "key_7Kq2mZ0aBcDeFgHi".parse::<Id<Key>>().unwrap(),
        code,
        http_status: 402,
        model,
        request,
        tokens: Some(10_000),
        limit: Some(8_000),
        needed: Some(RP(17)),
        left: Some(RP(0)),
    }
}

#[tokio::test]
async fn money_3_2_refusals_are_counted_in_memory_and_written_once_a_second() {
    let db = Db::shop().await;
    let mut live = db.store.live().of(USER);
    let last = Id::random();
    for n in 0..14 {
        let request = if n == 13 { last } else { Id::random() };
        refusals::count(&db.store, &refused(1, Code::KeyCap, "plain", request));
        db.clock.advance(Duration::from_secs(1));
    }
    let Live::Refused { code, model, .. } = &*live.next().await.unwrap() else { panic!() };
    assert_eq!((code.as_str(), model.as_str()), ("api_key_spend_limit_exceeded", "plain"));
    eventually("they are written", async || db.one::<i64>("SELECT coalesce(sum(count), 0) FROM refusals").await == 14)
        .await;
    let row: (i64, Ms, Ms, String, i64, i64) = db
        .read(|c| {
            let sql =
                "SELECT count(*), min(first_at), max(last_at), max(last_request), max(last_tokens), max(last_needed)
                       FROM refusals";
            Ok(c.query_row(sql, (), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?)
        })
        .await;
    let start = at("2026-12-23T07:00:00Z");
    assert_eq!(row, (1, start, start.plus(Duration::from_secs(13)), last.to_string(), 10_000, 17_000_000));
}

#[tokio::test]
async fn money_3_2_refusals_name_only_models_we_know_and_at_most_50_causes_an_hour() {
    let db = Db::shop().await;
    for n in 0..200 {
        refusals::count(&db.store, &refused(1, Code::ModelNotFound, &format!("made-up-{n}"), Id::random()));
    }
    for key in 0..80 {
        refusals::count(&db.store, &refused(key, Code::KeyPaused, "dear", Id::random()));
    }
    let store = db.store.clone();
    let second = db.second();
    db.store.close().await.unwrap();
    let rows: (i64, i64, i64) = second
        .read(|c| {
            let sql = "SELECT count(*), sum(count), sum(code = 'other') FROM refusals";
            Ok(c.query_row(sql, (), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?)
        })
        .await;
    assert_eq!(rows, (51, 280, 1), "closing writes the last ones");
    assert_eq!(second.one::<i64>("SELECT count(*) FROM refusals WHERE model LIKE 'made-up%'").await, 0);
    // The next hour has room again, and the row for the rest is found again.
    for key in 200..260 {
        refusals::count(&second.store, &refused(key, Code::KeyPaused, "dear", Id::random()));
    }
    second.clock.advance(Duration::from_secs(3_600));
    refusals::count(&second.store, &refused(1, Code::KeyPaused, "dear", Id::random()));
    second.store.close().await.unwrap();
    let third = second.second();
    let sums: (i64, i64, i64) = third
        .read(|c| {
            let sql = "SELECT count(*), sum(count), sum(code = 'other') FROM refusals";
            Ok(c.query_row(sql, (), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?)
        })
        .await;
    assert_eq!(sums, (52, 280 + 60 + 1, 1));
    refusals::count(&store, &refused(1, Code::KeyPaused, "dear", Id::random()));
}

/// Two servers take messages at the same time: each goes out once.
#[tokio::test(flavor = "multi_thread")]
async fn two_takers_never_get_the_same_message() {
    let db = Db::shop().await;
    let other = db.second();
    db.write(|tx| {
        for n in 0..1_500 {
            outbox::push(tx, outbox::To::Operators, &Notice::Oddity { what: n.to_string() }, &n.to_string())?;
        }
        Ok(())
    })
    .await;
    let tasks: Vec<_> = (0..8)
        .map(|n| {
            let store = if n % 2 == 0 { db.store.clone() } else { other.store.clone() };
            tokio::spawn(async move {
                let mut sent = Vec::new();
                loop {
                    let some = store.write(|tx| outbox::take(tx, Channel::TelegramOps, 7)).await.unwrap();
                    if some.is_empty() {
                        return sent;
                    }
                    for message in some {
                        let id = message.id;
                        sent.push(id.to_string());
                        store.write(move |tx| outbox::done(tx, id)).await.unwrap();
                    }
                }
            })
        })
        .collect();
    let mut sent = Vec::new();
    for task in tasks {
        sent.extend(task.await.unwrap());
    }
    let all = sent.len();
    sent.sort();
    sent.dedup();
    assert_eq!((all, sent.len()), (1_500, 1_500));
}

/// The first sender was slow, its message was given to a second one. What the first says then must not give it to a third
/// while the second one still has its minute.
#[tokio::test]
async fn a_late_sender_does_not_end_the_lease_of_the_next() {
    let db = Db::shop().await;
    db.write(|tx| outbox::push(tx, outbox::To::Operators, &Notice::Oddity { what: "x".to_owned() }, "a")).await;
    let take = async || db.write(|tx| outbox::take(tx, Channel::TelegramOps, 5)).await;
    let id = take().await[0].id;
    db.clock.advance(Duration::from_millis(61_000));
    assert_eq!(take().await.len(), 1, "the second sender has it now, for a minute");
    db.clock.advance(Duration::from_millis(1_000));
    db.write(move |tx| outbox::retry(tx, id, "timed out")).await;
    db.clock.advance(Duration::from_millis(58_000));
    assert!(take().await.is_empty(), "a third sender got it although the second still had it");
    db.write(move |tx| outbox::done(tx, id)).await;
    db.clock.advance(DAY);
    assert!(take().await.is_empty());
}

/// One model with a long name must not end the counting of refusals for everybody, and neither may a row that the table
/// does not take for any other reason.
#[tokio::test]
async fn money_3_2_refusals_of_a_model_with_a_long_name_stop_nobody() {
    let db = Db::shop().await;
    let slug = format!("maker/{}", "x".repeat(100));
    let name = slug.clone();
    db.write(move |tx| Ok(tx.execute("UPDATE models SET slug = ?1 WHERE id = 1", [name])?)).await;
    db.sql(
        "CREATE TRIGGER picky BEFORE INSERT ON refusals WHEN NEW.model = 'long'
         BEGIN SELECT RAISE (ABORT, 'not this one'); END",
    )
    .await;
    refusals::count(&db.store, &refused(1, Code::KeyCap, &slug, Id::random()));
    refusals::count(&db.store, &refused(1, Code::KeyCap, "long", Id::random()));
    for _ in 0..5 {
        refusals::count(&db.store, &refused(1, Code::KeyCap, "dear", Id::random()));
    }
    let counted = "SELECT coalesce(sum(count), 0) FROM refusals";
    eventually("all but one are counted", async || db.one::<i64>(counted).await == 6).await;
    let closing = Instant::now();
    db.store.close().await.unwrap();
    assert!(closing.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn a_message_to_somebody_who_was_disconnected_is_dropped_without_a_word_about_them() {
    let db = Db::shop().await;
    db.write(|tx| link(tx, 77)).await;
    push(&db, low(), "a").await;
    let id = take(&db, Channel::Telegram).await[0].id;
    db.write(move |tx| outbox::withdraw(tx, id, "no longer connected")).await;
    let row =
        "SELECT state || '|' || (facts_enc IS NULL AND target_enc IS NULL) FROM outbox WHERE channel = 'telegram'";
    assert_eq!(db.one::<String>(row).await, "failed|1");
    assert_eq!(push(&db, low(), "b").await, 2, "mail and Telegram: the person is not counted as gone");
}
