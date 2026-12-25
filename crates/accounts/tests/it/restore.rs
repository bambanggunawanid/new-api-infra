//! 35-security.md 10: what was closed stays closed, also when an older copy of the database comes back.

use std::sync::{Arc, Mutex};

use blance_accounts::keys::find_key;
use blance_accounts::operators::By;
use blance_accounts::{AccountState, Accounts, Restored, Role};
use blance_common::{Ms, Secret};
use blance_shapes::{Code, KeyState};
use blance_store::journal::{Closed, ClosedKind};
use blance_store::switches::{self, NewSwitch, Target};
use blance_store::{Options, Store, facts, new_instance};
use blance_testkit::{Buyer, TestDb, TestKey};

use super::house::common::{Boss, Shop, config, hours, minutes, sent_back};

type Lines = Arc<Mutex<Vec<String>>>;

/// A shop that keeps a journal, as the server does.
fn shop() -> (Shop, Lines) {
    let (shop, lines) = (Shop::new(), Lines::default());
    let journal = lines.clone();
    shop.db.store.on_closed(move |closed| journal.lock().unwrap().extend(closed.iter().map(Closed::line)));
    (shop, lines)
}

/// Opens a copy that was made before, and does what `blance-server after-restore` does.
struct Copy {
    store: Store,
    accounts: Arc<Accounts>,
}

async fn copy(shop: &Shop) -> (std::path::PathBuf, Ms) {
    let path = shop.db.folder().join(format!("copy-{}.db", blance_common::random_base62(6)));
    shop.db.store.backup_into(&path).await.unwrap();
    (path, shop.db.store.now())
}

impl Copy {
    fn open(shop: &Shop, path: &std::path::Path) -> Self {
        let clock = Arc::new(shop.db.clock.clone());
        let options = Options { masters: TestDb::masters(), clock, instance: new_instance() };
        let store = Store::open(path, options).unwrap();
        Self { accounts: Accounts::new(store.clone(), config()), store }
    }

    async fn restore(&self, at: Ms, lines: &Lines) -> Restored {
        let lines = lines.lock().unwrap().clone();
        self.accounts.after_restore("ayu".to_owned(), at, lines, |_, _| Ok(())).await.unwrap()
    }

    async fn one<T: rusqlite::types::FromSql + Send + 'static>(&self, sql: &'static str) -> T {
        self.store.read(move |c| Ok::<_, blance_store::StoreError>(c.query_row(sql, (), |r| r.get(0))?)).await.unwrap()
    }

    /// Whether the key is found. `false` is what a request answers with 401 `invalid_api_key`.
    async fn knows(&self, key: &Secret<String>) -> bool {
        let key = key.clone();
        self.store.read(move |c| find_key(c, &key)).await.unwrap().is_some()
    }

    async fn state(&self, key: &TestKey) -> KeyState {
        let row = key.row;
        self.store.read(move |c| facts::key(c, row)).await.unwrap().state
    }

    async fn customer(&self, buyer: &Buyer) -> String {
        let user = buyer.user;
        let sql = "SELECT state FROM users WHERE id = ?1";
        let read =
            move |c: &blance_store::Conn| Ok::<_, blance_store::StoreError>(c.query_row(sql, [user], |r| r.get(0))?);
        self.store.read(read).await.unwrap()
    }
}

fn note() -> String {
    "asked by mail".to_owned()
}

#[tokio::test]
async fn security_10_a_deleted_key_answers_401_after_an_older_copy_was_restored() {
    let (shop, lines) = shop();
    shop.boss("ayu", Role::Owner).await;
    let (budi, visit) = shop.buyer("budi").await;
    let (gone, stays) = (shop.db.key(&budi).await, shop.db.key(&budi).await);
    let (path, at) = copy(&shop).await;
    shop.db.later(hours(3));
    shop.accounts.delete_key(&visit, gone.id).await.unwrap();

    let copy = Copy::open(&shop, &path);
    assert!(copy.knows(&gone.secret).await, "the older copy still has it");
    let done = copy.restore(at, &lines).await;
    assert_eq!((done.closed_again, done.unreadable, done.operator_was_off), (1, 0, false));
    assert!(!copy.knows(&gone.secret).await && copy.knows(&stays.secret).await);
    assert_eq!(Code::InvalidApiKey.info().http, 401);
    // And until an owner has looked, nothing is served at all.
    let all = copy.store.read(|c| switches::get(c, &Target::All)).await.unwrap().unwrap();
    assert_eq!((all.reason, all.until), (format!("restored from {}", at.rfc3339()), None));
}

#[tokio::test]
async fn payments_15_the_first_server_after_a_restore_does_not_wait_for_the_one_that_is_gone() {
    let (shop, lines) = shop();
    shop.boss("ayu", Role::Owner).await;
    let budi = shop.buyer("budi").await.0;
    shop.db.credit(budi.user, blance_money::Micros::rupiah(50_000)).await;
    let provider = shop.db.provider("maker", "https://maker.example.com", "secret-key-1").await;
    let model = shop.db.model("m-1", provider).await;
    shop.db.hold(&shop.db.key(&budi).await, &model, 5_000).await;
    let own = shop.db.store.instance().to_owned();
    let row = |name: &str| format!("('{name}', '{own}', {})", shop.db.store.now().get() + 30_000);
    let rows = format!(
        "INSERT INTO leases (name, holder, until) VALUES {}, {}",
        row(&format!("instance:{own}")),
        row("active")
    );
    shop.db.sql(rows).await;
    let (path, at) = copy(&shop).await;

    let copy = Copy::open(&shop, &path);
    copy.restore(at, &lines).await;
    assert_eq!(copy.one::<i64>("SELECT count(*) FROM leases").await, 0);
    assert_eq!(copy.store.release_lost().await.unwrap(), 1, "what it had reserved comes back at once");
    assert_eq!(copy.one::<String>("SELECT state FROM requests").await, "lost");
}

/// One line of every kind, each for something that the copy knows as open.
#[tokio::test]
async fn every_line_of_the_journal_closes_its_thing_again_and_a_second_time_changes_nothing() {
    let (shop, lines) = shop();
    let ayu = shop.boss("ayu", Role::Owner).await;
    let rina = shop.boss("rina", Role::Owner).await;
    shop.boss("dewi", Role::Staff).await;
    let (budi, visit) = shop.buyer("budi").await;
    let (frozen, _) = shop.buyer("toko").await;
    let (closing, _) = shop.buyer("warung").await;
    let (erased, _) = shop.buyer("citra").await;
    shop.db.credit(erased.user, blance_money::Micros::rupiah(5_000)).await;
    let (paused, blocked, stopped) = (shop.db.key(&budi).await, shop.db.key(&budi).await, shop.db.key(&budi).await);
    let of_erased = shop.db.key(&erased).await;
    let provider = shop.db.provider("maker", "https://maker.example.com", "secret-key-1").await;
    let old = shop.accounts.pause_key(&visit, stopped.id, false).await.unwrap();
    let resume = blance_shapes::KeyChange {
        version: old.version,
        switch: Some(blance_shapes::KeySwitch::Working),
        ..Default::default()
    };
    shop.accounts.update_key(&visit, stopped.id, resume).await.unwrap();
    shop.db.later(hours(2));
    let token = shop.accounts.create_token(&shop.visit(&budi), Default::default(), None).await;
    assert!(token.is_err(), "a token needs a name");
    let (path, at) = copy(&shop).await;

    shop.db.later(minutes(30));
    let accounts = &shop.accounts;
    let visit = shop.visit(&budi);
    let by = |boss: &Boss| shop.with_code(boss);
    let reason = || "We are looking into a payment.".to_owned();
    accounts.pause_key(&visit, paused.id, false).await.unwrap();
    accounts.block_key(By::operator(&ayu.visit), budi.id, blocked.id, reason(), note()).await.unwrap();
    accounts.freeze_customer(by(&ayu), frozen.id, reason(), note()).await.unwrap();
    accounts.close_customer(by(&ayu), closing.id, Some(blance_money::MAX_AMOUNT), note()).await.unwrap();
    accounts.close_customer(by(&ayu), erased.id, Some(blance_money::MAX_AMOUNT), note()).await.unwrap();
    accounts.switch_operator_off(by(&ayu), "dewi".to_owned()).await.unwrap();
    let switch = |target| NewSwitch {
        target,
        reason: "it answers nonsense".to_owned(),
        public_text: None,
        stop_running: false,
        until: Some(shop.db.store.now().plus(hours(1))),
    };
    accounts.set_switch(By::operator(&rina.visit), switch(Target::Provider(provider.id))).await.unwrap();
    accounts.set_switch(By::operator(&rina.visit), switch(Target::Signup)).await.unwrap();
    shop.db.later(hours(24 * 7));
    accounts.erase_due().await.unwrap();
    assert_eq!(shop.db.customer_now(erased.user).await.state, AccountState::Erased);
    {
        let mut lines = lines.lock().unwrap();
        let line = |kind, id: &str| Closed { at: shop.db.store.now(), kind, id: id.to_owned() }.line();
        lines.push(line(ClosedKind::CodeOff, "0a1b2c"));
        // Things that the copy cannot know, and a line that was cut off.
        lines.push(line(ClosedKind::KeyDeleted, &blance_common::Id::<blance_common::Key>::random().to_string()));
        lines.push(line(ClosedKind::SwitchSet, "provider|99"));
        lines.push(line(ClosedKind::SwitchSet, "moon|1"));
        lines.push("{\"at\":\"2026-12".to_owned());
        lines.push(String::new());
    }

    let copy = Copy::open(&shop, &path);
    let before: i64 = copy.one("SELECT max(id) FROM audit_log").await;
    let codes: Lines = Arc::default();
    let told = codes.clone();
    let journal = lines.lock().unwrap().clone();
    let done = copy
        .accounts
        .after_restore("ayu".to_owned(), at, journal.clone(), move |tx, codes| {
            assert!(!tx.is_autocommit(), "in the same transaction");
            told.lock().unwrap().extend(codes.iter().cloned());
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(*codes.lock().unwrap(), ["0a1b2c"]);
    assert_eq!((done.unreadable, done.operator_was_off), (1, false));
    assert_eq!(done.operators_off, ["dewi", "rina"]);
    assert_eq!(copy.state(&paused).await, KeyState::Paused);
    assert_eq!(copy.state(&blocked).await, KeyState::Blocked);
    assert_eq!(copy.state(&stopped).await, KeyState::Unused, "resumed before the copy was made");
    assert_eq!((copy.customer(&frozen).await, copy.customer(&erased).await), ("frozen".into(), "erased".into()));
    assert!(!copy.knows(&of_erased.secret).await);
    let left: i64 = copy.one("SELECT count(*) FROM users WHERE state = 'erased' AND username LIKE 'citra%'").await;
    assert_eq!((left, copy.one::<i64>("SELECT min(balance) FROM wallets").await), (0, 0));
    assert_eq!(copy.one::<String>("SELECT group_concat(scope || '|' || target, ' ') FROM switches").await, {
        format!("all| provider|{} signup|", provider.id.0)
    });
    assert_eq!(copy.one::<i64>("SELECT count(*) FROM switches WHERE until IS NOT NULL").await, 0);
    assert_eq!(copy.one::<i64>("SELECT max(id) FROM audit_log").await, before + 1);
    copy.store
        .read(|c| {
            assert_eq!(blance_accounts::verify_audit(c, None)?.0, None);
            assert_eq!(blance_store::ledger::check(c)?, []);
            Ok::<_, blance_store::StoreError>(())
        })
        .await
        .unwrap();

    // The person at the console is not sure whether it went through.
    let again = copy.accounts.after_restore("ayu".to_owned(), at, journal, |_, _| Ok(())).await.unwrap();
    assert_eq!(again, Restored { unreadable: 1, ..Restored::default() });
}

#[tokio::test]
async fn nobody_stays_signed_in_and_only_one_owner_can_sign_in() {
    let (shop, lines) = shop();
    let ayu = shop.boss("ayu", Role::Owner).await;
    shop.boss("rina", Role::Staff).await;
    let (budi, visit) = shop.buyer("budi").await;
    shop.db.credit(budi.user, blance_money::Micros::rupiah(50_000)).await;
    let new = blance_accounts::programs::NewToken {
        scopes: blance_shapes::Scope::ALL.to_vec(),
        name: "deploy".to_owned(),
        allowance: blance_money::Micros::rupiah(10_000),
        ..Default::default()
    };
    let token = shop.accounts.create_token(&visit, new, None).await.unwrap();
    let scope = blance_shapes::Scope::KeysWrite;
    let grant = shop.accounts.token(token.secret.expose(), scope, &visit.network).await.unwrap();
    let wish = super::house::market::wish("ci", 5_000, blance_shapes::CapPeriod::Month);
    let made = shop.accounts.create_key(&grant, wish, None).await.unwrap();
    shop.accounts.remember_bot("sample_bot".to_owned()).await.unwrap();
    let cap = blance_money::Micros::rupiah(1_000);
    shop.accounts.offer_telegram(&visit, cap, blance_shapes::CapPeriod::Month).await.unwrap();
    let (path, at) = copy(&shop).await;

    let copy = Copy::open(&shop, &path);
    for wrong in ["rina", "nobody", ""] {
        let refused = copy.accounts.after_restore(wrong.to_owned(), at, Vec::new(), |_, _| Ok(())).await;
        assert_eq!(refused.unwrap_err().to_string(), "Name an owner who can sign in. In this copy that is ayu.");
    }
    assert!(copy.accounts.token(token.secret.expose(), scope, &visit.network).await.is_ok(), "nothing has happened");
    // Somebody has switched this owner off since. The person at the console decides, but hears of it.
    let off = Closed { at: at.plus(hours(1)), kind: ClosedKind::OperatorOff, id: "ayu".to_owned() };
    lines.lock().unwrap().push(off.line());
    let done = copy.restore(at, &lines).await;
    assert!(done.operator_was_off);
    assert_eq!((done.sessions, done.programs), (2, 2));
    assert!(copy.accounts.token(token.secret.expose(), scope, &visit.network).await.is_err());
    assert!(copy.knows(&made.secret).await, "a key that was made for something else goes on");
    let peer = super::house::common::peer("ayu");
    assert!(copy.accounts.ops_visit(&sent_back(&ayu.cookie), &peer).await.unwrap().is_none());
    let password = || super::house::common::secret(super::house::common::PASSWORD);
    let signs_in = copy.accounts.ops_sign_in("ayu", password(), &peer).await.unwrap();
    assert!(matches!(signs_in, blance_accounts::operators::OpsSignIn::Code(_)));
    let refused = copy.accounts.ops_sign_in("rina", password(), &peer).await.unwrap();
    assert!(matches!(refused, blance_accounts::operators::OpsSignIn::Wrong));
}

/// The customer of the copy has a request under way. Nobody gets in any more, and the erasure is done when it is over.
#[tokio::test]
async fn an_erased_customer_does_not_come_back_with_an_open_request() {
    let (shop, lines) = shop();
    shop.boss("ayu", Role::Owner).await;
    let provider = shop.db.provider("maker", "https://maker.example.com", "secret-key-1").await;
    let model = shop.db.model("sample-1", provider).await;
    let (budi, _) = shop.buyer("budi").await;
    shop.db.credit(budi.user, blance_money::Micros::rupiah(50_000)).await;
    let key = shop.db.key(&budi).await;
    let held = shop.db.hold(&key, &model, 100).await;
    let (path, at) = copy(&shop).await;
    let gone = Closed { at: at.plus(hours(5)), kind: ClosedKind::AccountErased, id: budi.id.to_string() };
    lines.lock().unwrap().push(gone.line());

    let copy = Copy::open(&shop, &path);
    copy.restore(at, &lines).await;
    assert_eq!(copy.customer(&budi).await, "closing");
    let open =
        "SELECT count(*) FROM users WHERE email_enc IS NOT NULL OR email_key IS NOT NULL OR password_enc IS NOT NULL";
    assert_eq!(copy.one::<i64>(open).await, 0);
    copy.store
        .write(move |tx| {
            let lost = blance_store::ledger::Settle::new(held.request, blance_store::ledger::Ending::Failed);
            blance_store::ledger::settle(tx, &lost)
        })
        .await
        .unwrap();
    assert_eq!(copy.accounts.erase_due().await.unwrap(), 1);
    assert_eq!(copy.customer(&budi).await, "erased");
}
