//! The operators' log notices every change (30-accounts.md 12, 35-security.md 7 and 9).

use blance_accounts::{Actor, AuditHead, AuditProblem, Entry, Role, audit, note, verify_audit};
use blance_money::Micros;
use blance_store::ledger::{self, Credit, CreditFrom};
use blance_store::{StoreError, ring};
use blance_testkit::{Staff, TestDb};
use blance_vault::Purpose;
use serde_json::json;

/// Three lines: an operator pauses a key, gives credit with a note, and the machine's console does something.
async fn log(db: &TestDb, ayu: &Staff) {
    let ayu = ayu.clone();
    db.write(move |tx| {
        let mut pause = Entry::new(Actor::Operator(&ayu.visit), "key.paused", ("key", "key_1"));
        (pause.before, pause.after) = (Some(json!({"state": "active"})), Some(json!({"state": "paused"})));
        audit(tx, &pause)?;
        let mut gift = Entry::new(Actor::Operator(&ayu.visit), "credit.added", ("customer", "usr_1"));
        (gift.amount, gift.note) = (Some(Micros::rupiah(10_000)), Some(note(tx, None, "Budi waited for an hour")?));
        audit(tx, &gift)?;
        audit(tx, &Entry::new(Actor::Host("root"), "operator.invited", ("operator", "dewi")))
    })
    .await;
}

async fn check(db: &TestDb, kept: Option<AuditHead>) -> (Option<AuditProblem>, Option<AuditHead>) {
    db.read(move |c| verify_audit(c, kept.as_ref())).await
}

#[tokio::test]
async fn an_untouched_log_is_right_and_every_change_is_found() {
    let db = TestDb::new();
    let ayu = db.operator("ayu", Role::Owner).await;
    log(&db, &ayu).await;
    let (problem, head) = check(&db, None).await;
    assert_eq!(problem, None);
    let text = head.unwrap().to_string();
    assert!(text.starts_with("3:") && text.parse::<AuditHead>().unwrap().to_string() == text);
    assert!("3:zz".parse::<AuditHead>().is_err() && "".parse::<AuditHead>().is_err());
    let first: (String, String, String) = db
        .read(|c| {
            let sql = "SELECT actor_kind, actor_name, tailnet_ip FROM audit_log WHERE id = 1";
            Ok(c.query_row(sql, (), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?)
        })
        .await;
    assert_eq!(first, ("operator".to_owned(), "ayu".to_owned(), "100.64.0.9".to_owned()));

    // Whoever can write the file can switch the protection off, but cannot make the hashes.
    let triggers: Vec<String> = db
        .read(|c| {
            let mut statement =
                c.prepare("SELECT name FROM sqlite_master WHERE type = 'trigger' AND tbl_name = 'audit_log'")?;
            let names = statement.query_map((), |r| r.get(0))?;
            Ok(names.collect::<Result<_, _>>()?)
        })
        .await;
    assert!(!triggers.is_empty(), "the table is protected");
    for trigger in triggers {
        db.sql(format!("DROP TRIGGER {trigger}")).await;
    }
    for (change, found) in [
        ("UPDATE audit_log SET actor_name = 'dewi' WHERE id = 2", Some(2)),
        ("UPDATE audit_log SET actor_name = 'ayu' WHERE id = 2", None),
        ("UPDATE audit_log SET amount = 1 WHERE id = 2", Some(2)),
        ("UPDATE audit_log SET amount = 10000000000 WHERE id = 2", None),
        ("UPDATE audit_log SET at = at + 1 WHERE id = 1", Some(1)),
        ("UPDATE audit_log SET at = at - 1 WHERE id = 1", None),
        ("UPDATE audit_log SET id = 9 WHERE id = 3", Some(9)),
        ("UPDATE audit_log SET id = 3 WHERE id = 9", None),
        ("DELETE FROM audit_log WHERE id = 2", Some(3)),
    ] {
        db.sql(change).await;
        assert_eq!(check(&db, None).await.0, found.map(AuditProblem::Wrong), "{change}");
    }
}

#[tokio::test]
async fn a_log_stays_right_when_its_key_is_renewed_and_a_note_is_emptied() {
    let db = TestDb::new();
    let ayu = db.operator("ayu", Role::Staff).await;
    log(&db, &ayu).await;
    db.write(|tx| ring::rotate(tx, Purpose::Audit)).await;
    log(&db, &ayu).await;
    db.sql("UPDATE notes SET text = ''").await;
    assert_eq!(check(&db, None).await.0, None);
}

#[tokio::test]
async fn a_line_that_cannot_be_written_takes_the_change_with_it() {
    let db = TestDb::new();
    let ayu = db.operator("ayu", Role::Owner).await;
    let result = db
        .store
        .write(move |tx| {
            tx.execute("UPDATE operators SET role = 'staff'", ())?;
            // Money without a reason.
            let mut entry = Entry::new(Actor::Operator(&ayu.visit), "credit.added", ("customer", "usr_1"));
            entry.amount = Some(Micros::rupiah(1));
            audit(tx, &entry)
        })
        .await;
    assert!(result.is_err());
    assert_eq!(db.one::<String>("SELECT role FROM operators").await, "owner");
    let short = db.store.write(|tx| note(tx, None, " a ")).await;
    assert!(matches!(short, Err(StoreError::Refused(_))));
}

/// Somebody who can write the file, but has no key, takes the newest lines away.
#[tokio::test]
async fn a_log_that_was_cut_is_noticed_at_once_with_the_next_line_and_against_the_backup() {
    let db = TestDb::new();
    let (ayu, budi) = (db.operator("ayu", Role::Owner).await, db.customer("budi").await);
    log(&db, &ayu).await;
    let (_, kept) = check(&db, None).await;
    let trigger: String = db
        .one("SELECT group_concat(name) FROM sqlite_schema WHERE type = 'trigger' AND name LIKE 'audit%delete%'")
        .await;
    db.sql(format!("DROP TRIGGER {trigger}")).await;
    db.sql("DELETE FROM audit_log WHERE id > 1").await;
    assert_eq!(check(&db, None).await.0, Some(AuditProblem::Cut));
    log(&db, &ayu).await;
    assert_eq!(check(&db, None).await.0, Some(AuditProblem::Wrong(4)), "numbers do not come back");

    // The same by somebody who also sets the counter back: only the backup knows.
    db.sql("DELETE FROM audit_log WHERE id > 1").await;
    db.sql("UPDATE sqlite_sequence SET seq = 1 WHERE name = 'audit_log'").await;
    db.later(std::time::Duration::from_secs(1));
    log(&db, &ayu).await;
    let (problem, head) = check(&db, None).await;
    assert_eq!((problem, check(&db, kept).await.0), (None, Some(AuditProblem::Cut)));
    log(&db, &ayu).await;
    assert_eq!(check(&db, head).await.0, None, "a head stays good while the log grows");

    // Credit that an operator gave needs its line.
    db.write(move |tx| {
        let note = note(tx, Some(budi.user), "a gift")?;
        let from = CreditFrom::Add { form: "f".repeat(22), note };
        let credit = Credit { user: budi.user, from, amount: Micros::rupiah(1), actor: "operator:ayu".to_owned() };
        ledger::credit(tx, &credit).map(drop).map_err(|_| StoreError::Refused("the credit"))
    })
    .await;
    assert_eq!(check(&db, None).await.0, Some(AuditProblem::Unlogged(1)));
}
