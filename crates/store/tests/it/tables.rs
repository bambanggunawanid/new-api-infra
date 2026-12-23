//! The tables that the crates above share: notices, once, throttles, refusals, jobs, and what is deleted when.

use std::time::Duration;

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

/// Every table of 80-server.md 2 and 35-security.md 9, one row just old enough and one a moment too young.
#[tokio::test]
async fn security_9_every_kind_of_row_goes_at_its_time() {
    let day = 86_400_000i64;
    let now = Ms::new(1_798_009_200_000);
    for (table, days, sql) in [
        (
            "signups",
            7,
            "INSERT INTO signups (id, username, email_enc, email_key, password_enc, country, account_kind, restricted_owner, terms_version, privacy_version, email_taken, code_hash, code_sent_at, ip, created_at, expires_at) VALUES (?1, 'u', x'', x'', x'', 'ID', 'person', 0, '1', '1', 0, x'', 0, '', 0, ?1)",
        ),
        (
            "email_proofs",
            7,
            "INSERT INTO email_proofs (id, user_id, purpose, email_enc, email_key, secret_hash, created_at, expires_at) VALUES (?1, 1, 'change', x'', x'', cast(?1 AS BLOB), 0, ?1)",
        ),
        (
            "password_resets",
            7,
            "INSERT INTO password_resets (secret_hash, user_id, ip, created_at, expires_at) VALUES (cast(?1 AS BLOB), 1, '', 0, ?1)",
        ),
        (
            "sign_in_challenges",
            7,
            "INSERT INTO sign_in_challenges (secret_hash, subject, subject_id, created_at, expires_at) VALUES (cast(?1 AS BLOB), 'user', 1, 0, ?1)",
        ),
        ("throttles", 2, "INSERT INTO throttles (bucket, fails, window_at) VALUES (?1, 1, ?1)"),
        (
            "device_requests",
            90,
            "INSERT INTO device_requests (id, flow, client, scopes, device_name, ip, state, created_at, expires_at) VALUES (?1, 'code', 'blance-cli', '[]', 'd', '', 'expired', 0, ?1)",
        ),
        (
            "sessions",
            90,
            "INSERT INTO sessions (id, user_id, cur_hash, created_at, rotated_at, last_seen_at, expires_at, auth_at, method, ended_at) VALUES (?1, 1, randomblob(32), 0, 0, 0, 9e15, 0, 'password', ?1)",
        ),
        (
            "operator_sessions",
            90,
            "INSERT INTO operator_sessions (id, operator_id, cur_hash, created_at, rotated_at, last_seen_at, expires_at, auth_at, tailnet_ip) VALUES (?1, 1, randomblob(32), 0, 0, 0, ?1, 0, '')",
        ),
        ("security_events", 90, "INSERT INTO security_events (user_id, at, kind) VALUES (1, ?1, 'x')"),
        (
            "telegram_links",
            90,
            "INSERT INTO telegram_links (public_id, user_id, state, created_at, ended_at) VALUES (?1, 1, 'ended', 0, ?1)",
        ),
        (
            "devices",
            90,
            "INSERT INTO devices (public_id, user_id, client, flow, name, scopes, created_at, last_seen_at, expires_at, ended_at) VALUES (?1, 1, 'blance-cli', 'code', 'd', '[]', 0, 0, 0, ?1)",
        ),
        (
            "refusals",
            90,
            "INSERT INTO refusals (user_id, hour, key_id, code, first_at, last_at, http_status, last_request) VALUES (1, ?1, 1, 'x', 0, 0, 402, 'r')",
        ),
        (
            "order_payloads",
            400,
            "INSERT INTO order_payloads (order_id, provider, at, kind, body) VALUES ('x', 'tripay', ?1, 'callback', '')",
        ),
        (
            "outbox",
            30,
            "INSERT INTO outbox (public_id, channel, kind, dedupe_key, state, next_at, not_after, created_at) VALUES (?1, 'email', 'x', ?1, 'sent', 0, 0, ?1)",
        ),
        (
            "once",
            1,
            "INSERT INTO once (scope, actor, token, body_hash, answer, at) VALUES ('s', 'a', randomblob(32), randomblob(32), 'x', ?1)",
        ),
        ("signals", 1, "INSERT INTO signals (at, kind, target) VALUES (?1, 'all', '')"),
        ("minutes", 30, "INSERT INTO minutes (at, name, value) VALUES (?1, 'x', 1)"),
        (
            "barred",
            0,
            "INSERT INTO barred (value_hash, kind, reason, created_at, delete_after) VALUES (cast(?1 AS BLOB), 'email', 'x', 0, ?1)",
        ),
    ] {
        let db = Db::shop().await;
        db.write(move |tx| {
            tx.execute(
                "INSERT INTO operators (id, name, role, state, created_at) VALUES (1, 'rina', 'owner', 'active', 0)",
                (),
            )?;
            let edge = now.get() - days * day;
            for time in [edge, edge - 1] {
                tx.execute(sql, [time])?;
            }
            Ok(())
        })
        .await;
        let purged = purge::run(&db.store).await.unwrap();
        assert_eq!(purged, [(table, 1)]);
        let left: i64 =
            db.read(move |c| Ok(c.query_row(&format!("SELECT count(*) FROM {table}"), (), |r| r.get(0))?)).await;
        assert_eq!(left, 1, "{table}");
        assert!(purge::run(&db.store).await.unwrap().is_empty());
        db.is_sound().await;
    }
}

#[tokio::test]
async fn security_9_addresses_of_requests_go_after_90_days_and_devices_that_made_keys_stay() {
    let db = Db::shop().await;
    for _ in 0..3 {
        db.request(1).await;
        db.clock.advance(DAY);
    }
    db.sql("INSERT INTO devices (id, public_id, user_id, client, flow, name, scopes, created_at, last_seen_at, expires_at, ended_at, created_ip, last_ip) VALUES (1, 'dev_x', 1, 'blance-cli', 'code', 'laptop', '[]', 0, 0, 0, 5, '203.0.113.7', '203.0.113.7')").await;
    db.sql("UPDATE api_keys SET device_id = 1 WHERE id = 1").await;
    let with_address = async || db.one::<i64>("SELECT count(*) FROM requests WHERE ip IS NOT NULL").await;
    let purged = purge::run(&db.store).await.unwrap();
    assert_eq!(purged, [("device_addresses", 1)]);
    db.clock.advance(DAY * 88 + Duration::from_secs(1));
    assert_eq!(purge::run(&db.store).await.unwrap(), [("request_addresses", 2)]);
    assert_eq!(with_address().await, 1);
    db.clock.advance(DAY);
    assert_eq!(purge::run(&db.store).await.unwrap(), [("request_addresses", 1)]);
    assert_eq!((with_address().await, db.one::<i64>("SELECT count(*) FROM requests").await), (0, 3));
    db.is_sound().await;
}

#[tokio::test]
async fn a_blocked_bucket_outlives_its_window() {
    let db = Db::empty();
    db.write(|tx| {
        let long = Rule { most: 1, window: Duration::from_secs(60), block: DAY * 5 };
        throttles::fail(tx, "a", long)
    })
    .await;
    db.clock.advance(DAY * 4);
    assert!(purge::run(&db.store).await.unwrap().is_empty());
    db.clock.advance(DAY * 4);
    assert_eq!(purge::run(&db.store).await.unwrap(), [("throttles", 1)]);
}
