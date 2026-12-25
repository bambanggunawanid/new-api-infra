//! E45: the way from the old gateway: a try, the real thing, a second time, and a key that works on.

use std::path::{Path, PathBuf};

use argon2::password_hash::{PasswordHasher as _, phc::PasswordHash};
use argon2::{Algorithm, Argon2, Params, Version};
use blance_e2e::{Door, Slot, Stack};
use blance_money::Micros;
use blance_testkit::Answer;
use http::Method;
use rusqlite::Connection;
use serde_json::json;

/// The tables of the old gateway, as far as they matter. `E45_COPY` names a real file instead.
const TABLES: &str = "
CREATE TABLE users (id integer PRIMARY KEY AUTOINCREMENT, username text, password text NOT NULL, display_name text,
  role integer DEFAULT 1, status integer DEFAULT 1, email text, quota integer DEFAULT 0, `group` varchar(64) DEFAULT 'default',
  deleted_at datetime, remark varchar(255), created_at integer, last_login_at integer DEFAULT 0);
CREATE TABLE tokens (id integer PRIMARY KEY AUTOINCREMENT, user_id integer, `key` varchar(128), status integer DEFAULT 1,
  name text, expired_time integer DEFAULT -1, remain_quota integer DEFAULT 0, unlimited_quota numeric,
  model_limits_enabled numeric, model_limits text, allow_ips text DEFAULT '', used_quota integer DEFAULT 0,
  `group` text DEFAULT '', deleted_at datetime);
CREATE TABLE channels (id integer PRIMARY KEY AUTOINCREMENT, type integer DEFAULT 0, `key` text NOT NULL, name text,
  base_url text DEFAULT '');";

const KEY: &str = "kQ3vXw8ZrT5yLm2NpB7cDf4GhJ6sKa9EuR1iOoPqWeVtYxAb";
const PASSWORD: &str = "kata sandi dari dulu";

fn old_gateway(folder: &Path) -> PathBuf {
    let path = folder.join("one-api.db");
    let hasher = Argon2::new(Algorithm::Argon2id, Version::V0x13, Params::new(8, 1, 1, None).unwrap());
    let hash: PasswordHash = hasher.hash_password_with_salt(PASSWORD.as_bytes(), b"a salt for tests").unwrap();
    let db = Connection::open(&path).unwrap();
    db.execute_batch(TABLES).unwrap();
    db.execute_batch(&format!(
        "INSERT INTO users (id, username, password, role, quota, status, email, created_at) VALUES
           (1, 'root', '{hash}', 100, 5, 1, '', 1), (2, 'budi', '{hash}', 1, 2500000, 1, '', 1700000000),
           (3, 'dewi', '{hash}', 1, 0, 1, 'dewi@example.com', 1700000000);
         INSERT INTO tokens (user_id, `key`, name, remain_quota, used_quota) VALUES
           (2, '{KEY}', 'my-app', 1000000, 500000), (3, '{}', 'other', 100, 0);
         INSERT INTO channels (type, `key`, name) VALUES (14, 'maker-key-0001', 'maker');",
        "z".repeat(48)
    ))
    .unwrap();
    path
}

#[tokio::test]
async fn e45_customers_move_with_their_credit_and_their_keys_work_on() {
    let stack = Stack::start().await;
    let from = std::env::var_os("E45_COPY").map(PathBuf::from);
    let is_real = from.is_some();
    let from = from.unwrap_or_else(|| old_gateway(stack.folder()));
    let from = from.to_str().unwrap();
    let sums = "SELECT (SELECT count(*) FROM users) || ' ' || (SELECT count(*) FROM api_keys) || ' '
                || (SELECT coalesce(sum(balance), 0) FROM wallets)";

    // A try shows the three sums and changes nothing.
    let tried = stack.command(Slot::Blue, &["import", "--from", from, "--rate", "16000"]).await.good();
    println!("{tried}");
    assert!(tried.contains("Nothing was changed.") && !tried.contains("DIFFERENT"), "{tried}");
    for sum in ["Customers", "Keys", "Credit"] {
        let line = tried.lines().find(|line| line.starts_with(sum)).unwrap_or_else(|| panic!("{sum} in {tried}"));
        assert!(line.trim_end().ends_with("same"), "{line}");
    }
    assert_eq!(stack.db.one::<String>(sums).await, "0 0 0");

    // The same, and now it counts.
    let done = stack.command(Slot::Blue, &["import", "--from", from, "--rate", "16000", "--commit"]).await.good();
    assert!(done.contains("Everything was taken over."));
    let table = |text: &str| {
        text.lines()
            .take_while(|line| !line.starts_with("Nothing") && !line.starts_with("Everything"))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(table(&tried), table(&done), "the try had said exactly this");
    let after = stack.db.one::<String>(sums).await;
    stack.db.is_sound().await;
    let again = stack.command(Slot::Blue, &["import", "--from", from, "--rate", "16000", "--commit"]).await;
    let says = again.out.clone() + &again.err;
    assert!(again.code != 0 && says.contains("was imported before"), "{says}");
    assert_eq!(stack.db.one::<String>(sums).await, after, "a second time changes nothing");
    if is_real {
        return;
    }
    assert_eq!(after, format!("2 2 {}", Micros::rupiah(80_000).get()), "2.500.000 units are 5 dollars");

    // The key that stands in the customer's program works on, without anybody touching anything.
    stack.outside.model.next(Answer::text("Halo"));
    let body = json!({"model": "small-1", "max_tokens": 100, "messages": [{"role": "user", "content": "Halo"}]});
    let told = Door::ask(Method::POST, &format!("{}/v1/messages", stack.api), &format!("sk-{KEY}"), Some(&body)).await;
    // The old gateway never knew who owns a company and where it is: the customer is asked at the next sign-in, and until
    // then a provider with a list of countries does not serve. This provider has none.
    assert_eq!(told.status, 200, "{}", told.text);
    stack.at_rest().await;
    let spent = stack.db.one::<Micros>("SELECT sum(cost) FROM requests").await;
    assert!(spent.is_positive());

    // The old password counts too. The first page asks for what we do not know yet.
    let mut visitor = stack.visitor();
    visitor.get("/login").await;
    let got = visitor.send("/login", &[("login", "budi"), ("password", PASSWORD)]).await;
    assert_eq!(got.status, 303, "{}", got.words());
    let page = visitor.follow(got).await;
    assert_eq!((page.status, page.path.as_str()), (200, "/app/email"), "{}", page.words());
    stack.db.is_sound().await;
}
