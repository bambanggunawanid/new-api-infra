//! Top-up codes (E28).

use std::time::Duration;

use blance_e2e::{Desk, PATIENCE, Slot, Stack, Visitor};
use blance_testkit::eventually;

const WRONG: &str = "This code is not valid or was already used.";

/// Makes codes in the console and returns them with the page that shows them.
async fn make(desk: &mut Desk<'_>, name: &str, count: &str, last_day: &str) -> Vec<String> {
    let path = "/money/codes/new";
    desk.page(path).await;
    let fields = [("name", name), ("count", count), ("amount", "50.000"), ("last_day", last_day)];
    let once = [("_once", "12345678901234567890ab")];
    let review = desk.visitor.send(path, &[&fields[..], &once, &[("go", "review")]].concat()).await;
    assert_eq!((review.status, review.count("#code")), (200, 1), "{}", review.words());
    // Without a fresh code of the second factor nothing is made.
    let without = desk.visitor.send(path, &[&fields[..], &[("go", "do")]].concat()).await;
    assert_eq!((without.status, without.count("#codes")), (422, 0), "{}", without.words());
    let code = desk.code().await;
    let made = desk.visitor.send(path, &[&fields[..], &[("go", "do"), ("code", code.as_str())]].concat()).await;
    assert_eq!(made.status, 200, "{}", made.words());
    made.text("#codes").split(' ').map(str::to_owned).collect()
}

async fn redeem(visitor: &mut Visitor, code: &str) -> String {
    visitor.get("/app/money").await;
    let got = visitor.send("/app/money/redeem", &[("code", code)]).await;
    visitor.follow(got).await.words()
}

#[tokio::test]
async fn e28_codes_need_a_fresh_code_are_shown_once_and_64_redemptions_at_once_credit_once() {
    let stack = Stack::start().await;
    let mut desk = stack.desk("dian").await;
    let codes = make(&mut desk, "=Meetup", "3", "2026-12-31").await;
    assert_eq!(codes.len(), 3);
    // The table for a spreadsheet: no cell is a formula.
    let file = desk.visitor.send("/money/codes/file", &[]).await;
    assert_eq!(file.status, 200, "{}", file.body);
    assert!(codes.iter().all(|code| file.body.contains(code.as_str())), "{}", file.body);
    assert_eq!(file.body.matches("'=Meetup").count(), 3, "the name stands behind every code: {}", file.body);
    let is_formula = |cell: &str| cell.trim_start_matches('"').starts_with(['=', '+', '-', '@']);
    assert!(!file.body.lines().flat_map(|line| line.split(',')).any(is_formula), "{}", file.body);
    // Never again, and nowhere in the database or the log.
    let list = desk.page("/money/codes").await;
    let bytes = std::fs::read(stack.db.path()).unwrap();
    for code in &codes {
        let plain = code.trim_start_matches("BLC-").replace('-', "");
        for text in [code.as_str(), plain.as_str()] {
            assert!(!list.body.contains(text) && !stack.log_text().contains(text));
            assert!(!bytes.windows(text.len()).any(|part| part == text.as_bytes()));
        }
    }

    // Four customers and 64 forms for one code.
    let mut sent = Vec::new();
    for name in ["ayu", "budi", "citra", "eko"] {
        let person = stack.customer_with_credit(name, 0).await;
        let mut visitor = stack.visitor();
        visitor.headers.push(("x-test-ip", format!("198.51.100.{}", name.len() + sent.len())));
        visitor.sign_in(&person).await;
        // Ten tries an hour are the limit of an account, so half of them are the same form again.
        for _ in 0..8 {
            visitor.get("/app/money").await;
            let body = visitor.form("/app/money/redeem", &[("code", &codes[0])]);
            for _ in 0..2 {
                let (mut visitor, body) = (visitor.clone(), body.clone());
                sent.push(tokio::spawn(async move { visitor.post("/app/money/redeem", &body).await.status }));
            }
        }
    }
    assert_eq!(sent.len(), 64);
    for one in sent {
        let status = one.await.unwrap();
        assert!([303, 422, 429].contains(&status), "{status}");
    }
    assert_eq!(stack.db.one::<i64>("SELECT sum(balance) / 1000000 FROM wallets").await, 50_000);
    assert_eq!(stack.db.one::<i64>("SELECT count(*) FROM ledger WHERE kind = 'code'").await, 1);
    stack.db.is_sound().await;
}

#[tokio::test]
async fn e28_wrong_used_switched_off_and_expired_codes_get_the_same_answer() {
    let stack = Stack::start().await;
    let mut desk = stack.desk("dian").await;
    let codes = make(&mut desk, "Meetup", "2", "2026-12-31").await;
    let soon = make(&mut desk, "Today", "1", "2026-12-23").await;
    let budi = stack.customer_with_credit("budi", 0).await;
    let mut visitor = stack.visitor();
    visitor.sign_in(&budi).await;
    let first = redeem(&mut visitor, &codes[0].to_lowercase().replace('-', " ")).await;
    assert!(!first.contains(WRONG), "{first}");
    let id = stack.db.one::<i64>("SELECT id FROM topup_codes WHERE state = 'unused' ORDER BY id LIMIT 1").await;
    desk.act(&format!("/money/codes/{id}/off"), &[]).await;
    stack.advance(Duration::from_secs(10 * 3_600 + 60)).await;
    let off_is_first = stack.db.one::<i64>("SELECT count(*) FROM topup_codes WHERE state = 'off'").await;
    assert_eq!(off_is_first, 1);
    for code in ["BLC-2222-2222-2222-2222", "hello", codes[0].as_str(), codes[1].as_str(), soon[0].as_str()] {
        let words = redeem(&mut visitor, code).await;
        assert!(words.contains(WRONG), "{code}: {words}");
    }
    assert_eq!(stack.db.one::<i64>("SELECT sum(balance) / 1000000 FROM wallets").await, 50_000);
    stack.db.is_sound().await;
}

#[tokio::test]
async fn e28_a_code_that_was_switched_off_stays_off_after_an_older_copy_came_back() {
    let stack = Stack::start().await;
    let budi = stack.customer_with_credit("budi", 0).await;
    let mut desk = stack.desk("dian").await;
    let codes = make(&mut desk, "Meetup", "2", "2026-12-31").await;
    let folder = stack.folder().join("copy");
    stack.say(Slot::Blue, &["backup-into", folder.join("blance.db").to_str().unwrap()]).await;
    stack.advance(Duration::from_secs(600)).await;
    // Which row is the first code, the table does not say: the last four characters do.
    let last = codes[0].rsplit('-').next().unwrap();
    let id = stack.db.one::<i64>(format!("SELECT id FROM topup_codes WHERE shown_last4 = '{last}'")).await;
    desk.act(&format!("/money/codes/{id}/off"), &[]).await;
    let journal = stack.folder().join("journal/closed.jsonl");
    eventually(PATIENCE, || async { std::fs::read_to_string(&journal).is_ok_and(|text| !text.is_empty()) }).await;
    stack.stop(Slot::Blue).await;

    stack.command_aside(&folder, &["after-restore", "dian"]).await.good();
    stack.start_on(Slot::Green, &folder).await;
    let mut visitor = stack.visitor();
    visitor.sign_in(&budi).await;
    let words = redeem(&mut visitor, &codes[0]).await;
    assert!(words.contains(WRONG), "{words}");
    let words = redeem(&mut visitor, &codes[1]).await;
    assert!(!words.contains(WRONG) && words.replace('\u{a0}', " ").contains("Rp 50.000"), "{words}");
}
