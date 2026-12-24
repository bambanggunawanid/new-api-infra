//! Customers from the operator's side (PAR-133 to PAR-140, 35-security.md 2, 6 and 8, E31).

use blance_accounts::OpsError;
use blance_accounts::customers::{Change, Limits, NewAccount};
use blance_accounts::keys::find_key;
use blance_accounts::operators::{By, newest_change};
use blance_accounts::{AccountState, Role};
use blance_common::{Country, random_base62};
use blance_money::Micros;
use blance_shapes::{KeyState, Notice, Scope};
use blance_store::names::AccountKind;
use blance_store::{facts, ledger};
use blance_vault::Domain;

use super::common::{Shop, hours, says};

const NOTE: &str = "asked by mail on 23 December";

fn note() -> String {
    NOTE.to_owned()
}

fn new(name: &str, email: Option<&str>) -> NewAccount {
    NewAccount {
        username: name.to_owned(),
        display_name: "Budi S.".to_owned(),
        email: email.map(str::to_owned),
        country: Country::parse("ID").unwrap(),
        kind: AccountKind::Person,
        restricted_owner: false,
    }
}

#[tokio::test]
async fn accounts_9_a_customer_made_by_hand_gets_a_link_that_works_only_until_the_account_is_used() {
    let shop = Shop::new();
    let rina = shop.boss("rina", Role::Owner).await;
    let by = || By::operator(&rina.visit);
    let accounts = &shop.accounts;
    let (id, link) = accounts.create_customer(by(), new("Budi", Some("Budi@Example.com")), note()).await.unwrap();
    let token = link.link.expose().strip_prefix("https://example.com/reset?t=").unwrap().to_owned();
    let hash = shop.db.store.vault().mac(Domain::OneTimeCode, format!("reset|{token}").as_bytes());
    let known = shop.db.read(move |c| {
        let sql = "SELECT count(*) FROM password_resets WHERE secret_hash = ?1 AND purpose = 'set' AND used_at IS NULL";
        Ok(c.query_row(sql, [hash], |r| r.get::<_, i64>(0))?)
    });
    assert_eq!(known.await, 1);
    let again = accounts.new_password_link(by(), id, note()).await.unwrap();
    assert_ne!(again.link.expose(), link.link.expose());
    assert_eq!(
        shop.db.one::<i64>("SELECT count(*) FROM password_resets WHERE used_at IS NULL").await,
        1,
        "the old one died"
    );
    for (account, field) in [(new("budi", None), "username"), (new("budi2", Some("budi@example.com")), "email")] {
        let Err(OpsError::Wrong(fields)) = accounts.create_customer(by(), account, note()).await else { panic!() };
        assert_eq!(fields[0].name, field);
    }
    let Err(OpsError::Wrong(fields)) = accounts.create_customer(by(), new("b", Some("x")), note()).await else {
        panic!()
    };
    assert_eq!(fields.len(), 2);
    let quiet = accounts.create_customer(by(), new("dewi", None), " x ".to_owned()).await;
    assert!(matches!(quiet, Err(OpsError::NoteNeeded)));
    assert_eq!(shop.db.one::<i64>("SELECT count(*) FROM users").await, 1, "a missing note changes nothing");
    shop.db.sql("UPDATE users SET last_sign_in_at = 1").await;
    assert!(
        says(accounts.new_password_link(by(), id, note()).await).starts_with("This account has a password already.")
    );
}

/// Two people, or two presses, at the same moment: both pages were right when they looked, and one link stays good.
#[tokio::test]
async fn accounts_12_what_is_done_to_a_customer_from_two_pages_at_once_is_done_from_one() {
    let shop = Shop::new();
    let rina = shop.boss("rina", Role::Owner).await;
    let accounts = &shop.accounts;
    let by = || By::operator(&rina.visit);
    let (id, _) = accounts.create_customer(by(), new("budi", None), note()).await.unwrap();
    let line = shop.db.read(move |c| newest_change(c, &id.to_string())).await;
    let press = || accounts.new_password_link(by().while_untouched(id, line), id, note());
    let (one, other) = tokio::join!(press(), press());
    let (good, late) = if one.is_ok() { (one, other) } else { (other, one) };
    assert!(good.is_ok() && matches!(late, Err(OpsError::Changed)), "{good:?} {late:?}");
    let links = "SELECT count(*) FROM audit_log WHERE action = 'customer.password_link'";
    assert_eq!(shop.db.one::<i64>(links).await, 1);
    // From the page as it is now it works again.
    let line = shop.db.read(move |c| newest_change(c, &id.to_string())).await;
    assert!(accounts.new_password_link(by().while_untouched(id, line), id, note()).await.is_ok());
}

#[tokio::test]
async fn e31_a_hold_ends_sessions_and_running_requests_and_can_be_taken_back() {
    let shop = Shop::new();
    let rina = shop.boss("rina", Role::Staff).await;
    let (budi, _) = shop.buyer("budi").await;
    let user = budi.user.0;
    shop.db
        .sql(format!(
            "INSERT INTO sessions (id, user_id, cur_hash, created_at, rotated_at, last_seen_at, expires_at, auth_at, method)
             VALUES ('s1', {user}, zeroblob(32), 1, 1, 1, 1, 1, 'password')"
        ))
        .await;
    let accounts = &shop.accounts;
    let reason = || "We saw payments that were taken back.".to_owned();
    let without = accounts.freeze_customer(By::operator(&rina.visit), budi.id, reason(), note()).await;
    assert!(matches!(without, Err(OpsError::CodeNeeded)));
    let without = accounts.freeze_customer(shop.with_code(&rina), budi.id, reason(), String::new()).await;
    assert!(matches!(without, Err(OpsError::NoteNeeded)));
    assert!(shop.signals().await.is_empty());
    accounts.freeze_customer(shop.with_code(&rina), budi.id, reason(), note()).await.unwrap();
    assert_eq!(shop.db.customer_now(budi.user).await.state, AccountState::Frozen);
    let signals = [("session".to_owned(), "s1".to_owned()), ("user".to_owned(), budi.id.to_string())];
    assert_eq!(shop.signals().await, signals);
    assert_eq!(shop.db.one::<String>("SELECT end_reason FROM sessions").await, "frozen");
    let Some(Notice::AccountFrozen { reason: told }) = shop.mails().await.pop() else { panic!() };
    assert_eq!(told, reason());
    assert!(
        says(accounts.freeze_customer(shop.with_code(&rina), budi.id, reason(), note()).await)
            .starts_with("Only an active")
    );
    accounts.unfreeze_customer(shop.with_code(&rina), budi.id, note()).await.unwrap();
    assert_eq!(shop.db.customer_now(budi.user).await.state, AccountState::Active);
    assert_eq!(shop.log().await[2..], ["customer.frozen", "customer.unfrozen"]);
}

#[tokio::test]
async fn security_8_staff_give_a_million_a_day_and_the_same_form_gives_once() {
    let shop = Shop::new();
    let (ayu, rina) = (shop.boss("ayu", Role::Owner).await, shop.boss("rina", Role::Staff).await);
    let (budi, _) = shop.buyer("budi").await;
    let accounts = &shop.accounts;
    let add = |by: By, rupiah: i64, form: &str| {
        accounts.add_credit(by, budi.id, Micros::rupiah(rupiah), note(), form.to_owned())
    };
    let form = random_base62(22);
    let staff = || By::operator(&rina.visit);
    let given = add(staff(), 600_000, &form).await.unwrap();
    assert_eq!((given.balance_after, given.is_new), (Micros::rupiah(600_000), true));
    assert!(!add(staff(), 600_000, &form).await.unwrap().is_new, "a double click");
    assert_eq!(says(add(staff(), 600_001, &form).await), "This form was already used for another account or amount.");
    assert!(says(add(staff(), 400_001, &random_base62(22)).await).contains("Rp 1.000.000 a day"));
    add(staff(), 400_000, &random_base62(22)).await.unwrap();
    assert!(says(add(staff(), 1, &random_base62(22)).await).contains("Ask an owner"));
    assert!(matches!(add(By::operator(&ayu.visit), 1_000_001, &random_base62(22)).await, Err(OpsError::CodeNeeded)));
    add(shop.with_code(&ayu), 1_000_001, &random_base62(22)).await.unwrap();
    shop.db.later(hours(24));
    let (ayu, rina) = (shop.boss_again(&ayu).await, shop.boss_again(&rina).await);
    let staff = || By::operator(&rina.visit);
    add(staff(), 1_000_000, &random_base62(22)).await.unwrap();
    assert!(says(add(staff(), 0, &random_base62(22)).await).contains("above zero"));
    assert!(says(add(staff(), 1, "short").await).contains("out of date"));

    let take = |by: By, rupiah: i64, form: String| {
        accounts.take_credit(by, budi.id, Micros::rupiah(rupiah), "Added twice by mistake.".to_owned(), note(), form)
    };
    assert!(matches!(take(shop.with_code(&rina), 1, random_base62(22)).await, Err(OpsError::OwnerOnly)));
    assert!(matches!(take(By::operator(&ayu.visit), 1, random_base62(22)).await, Err(OpsError::CodeNeeded)));
    let form = random_base62(22);
    let left = take(shop.with_code(&ayu), 1_000_001, form.clone()).await.unwrap();
    assert_eq!(left.balance_after, Micros::rupiah(2_000_000));
    assert!(!take(shop.with_code(&ayu), 1_000_001, form).await.unwrap().is_new);
    assert!(says(take(shop.with_code(&ayu), 2_000_001, random_base62(22)).await).starts_with("Only Rp 2.000.000"));
    assert_eq!(shop.mails().await.len(), 1, "one mail about the credit that was taken back");
    shop.db.is_sound().await;
}

#[tokio::test]
async fn security_2_internal_accounts_are_for_owners_and_at_most_five() {
    let shop = Shop::new();
    let (ayu, rina) = (shop.boss("ayu", Role::Owner).await, shop.boss("rina", Role::Staff).await);
    let mut last = None;
    for name in ["a1", "a2", "a3", "a4", "a5", "a6"] {
        let (buyer, _) = shop.buyer(name).await;
        last = Some(shop.accounts.set_internal(shop.with_code(&ayu), buyer.id, true, note()).await);
        let staff = shop.accounts.set_internal(shop.with_code(&rina), buyer.id, false, note()).await;
        assert!(matches!(staff, Err(OpsError::OwnerOnly)));
    }
    assert!(says(last.unwrap()).starts_with("There are 5 internal accounts already"));
    assert_eq!(shop.db.one::<i64>("SELECT sum(internal) FROM users").await, 5);
}

#[tokio::test]
async fn facts_and_limits_change_with_a_note_and_the_log_names_no_person() {
    let shop = Shop::new();
    let (rina, eko) = (shop.boss("rina", Role::Owner).await, shop.boss("eko", Role::Staff).await);
    let by = || By::operator(&rina.visit);
    let (budi, _) = shop.buyer("budi").await;
    shop.buyer("dewi").await;
    let seen = async || shop.accounts.customer_version(budi.id).await.unwrap();
    let old = seen().await;
    let change = Change {
        username: Some("budi2".to_owned()),
        display_name: Some("Budi Santoso".to_owned()),
        country: Country::parse("SG"),
        time_zone: Some("Asia/Singapore".to_owned()),
        remark: Some("met at a fair".to_owned()),
        ..Change::default()
    };
    shop.accounts.change_customer(by(), budi.id, old.clone(), change, note()).await.unwrap();
    let late = Change { remark: Some("mine".to_owned()), ..Change::default() };
    let refused = shop.accounts.change_customer(by(), budi.id, old.clone(), late.clone(), note()).await;
    assert!(matches!(refused, Err(OpsError::Changed)), "somebody else was faster");
    let refused = shop.accounts.limit_customer(by(), budi.id, old, Limits::default(), note()).await;
    assert!(matches!(refused, Err(OpsError::Changed)));
    let now = shop.db.customer_now(budi.user).await;
    assert_eq!(
        (now.username.as_str(), now.zone.name(), now.country),
        ("budi2", "Asia/Singapore", Country::parse("SG"))
    );
    let logged: String = shop.db.one("SELECT before_json || after_json FROM audit_log ORDER BY id DESC LIMIT 1").await;
    assert!(logged.contains("Asia/Jakarta") && !logged.contains("Santoso") && !logged.contains("fair"), "{logged}");
    // The remark is everybody's.
    shop.accounts.change_customer(By::operator(&eko.visit), budi.id, seen().await, late, note()).await.unwrap();
    let taken = Change { username: Some("dewi".to_owned()), ..Change::default() };
    assert_eq!(
        says(shop.accounts.change_customer(by(), budi.id, seen().await, taken, note()).await),
        "That username is taken."
    );
    let wrong = Change { time_zone: Some("Asia/Kolkata".to_owned()), ..Change::default() };
    assert!(matches!(
        shop.accounts.change_customer(by(), budi.id, seen().await, wrong, note()).await,
        Err(OpsError::Wrong(_))
    ));

    // The strict bound comes from a cost we had to carry. An operator can lift it, and nobody can set it by hand (10-money 3.3).
    let user = budi.user;
    let is_strict = async || shop.db.read(move |c| ledger::wallet(c, user)).await.strict_bound;
    let limits = |strict_bound| Limits { per_minute: Some(600), running: None, strict_bound };
    shop.accounts.limit_customer(by(), budi.id, seen().await, limits(true), note()).await.unwrap();
    assert!(!is_strict().await);
    shop.db.sql("UPDATE wallets SET strict_bound = 1 WHERE user_id = 1").await;
    shop.accounts.limit_customer(by(), budi.id, seen().await, limits(true), note()).await.unwrap();
    assert!(is_strict().await);
    shop.accounts.limit_customer(by(), budi.id, seen().await, limits(false), note()).await.unwrap();
    assert!(!is_strict().await);
    assert_eq!(shop.db.one::<i64>("SELECT max_per_minute FROM users WHERE id = 1").await, 600);
    let zero = Limits { running: Some(0), ..Limits::default() };
    assert!(matches!(
        shop.accounts.limit_customer(by(), budi.id, seen().await, zero, note()).await,
        Err(OpsError::Wrong(_))
    ));
    shop.accounts.customer_was_viewed(by(), budi.id).await.unwrap();
    shop.db.sql("UPDATE users SET state = 'erased' WHERE id = 1").await;
    let gone = shop.accounts.limit_customer(by(), budi.id, seen().await, Limits::default(), note()).await;
    assert_eq!(says(gone), "This account was erased.");
}

#[tokio::test]
async fn par_138_an_operator_stops_a_key_and_only_an_operator_lets_it_go_on() {
    let shop = Shop::new();
    let rina = shop.boss("rina", Role::Staff).await;
    let by = || By::operator(&rina.visit);
    let (budi, visit) = shop.buyer("budi").await;
    let (dewi, _) = shop.buyer("dewi").await;
    let key = shop.db.key(&budi).await;
    let reason = || "It was used from many countries.".to_owned();
    let foreign = shop.accounts.block_key(by(), dewi.id, key.id, reason(), note()).await;
    assert_eq!(says(foreign), "The key was not found.");
    shop.accounts.block_key(by(), budi.id, key.id, reason(), note()).await.unwrap();
    let row = key.row;
    let now = shop.db.read(move |c| facts::key(c, row)).await;
    assert_eq!(now.state, KeyState::Blocked);
    let resume = blance_shapes::KeyChange {
        version: now.version,
        switch: Some(blance_shapes::KeySwitch::Working),
        ..blance_shapes::KeyChange::default()
    };
    let refused = shop.accounts.update_key(&visit, key.id, resume).await.unwrap_err();
    assert_eq!(refused.to_string(), "This key was stopped by our team. Contact support.");
    // A pause does not turn a stop into something the customer can take back.
    shop.accounts.pause_key(&visit, key.id, false).await.unwrap();
    assert_eq!(shop.db.one::<String>("SELECT state FROM api_keys").await, "blocked");
    let without = shop.accounts.allow_key(by(), budi.id, key.id, note()).await;
    assert!(matches!(without, Err(OpsError::CodeNeeded)));
    shop.accounts.allow_key(shop.with_code(&rina), budi.id, key.id, note()).await.unwrap();
    assert_eq!(shop.db.one::<String>("SELECT state FROM api_keys").await, "active");
    shop.accounts.block_key(by(), budi.id, key.id, reason(), note()).await.unwrap();

    assert!(shop.accounts.key_is_public(key.secret.clone(), "a public page".to_owned()).await.unwrap());
    assert!(!shop.accounts.key_is_public(key.secret.clone(), "a public page".to_owned()).await.unwrap());
    assert!(!shop.accounts.key_is_public(blance_common::Secret::new("sk-x".to_owned()), String::new()).await.unwrap());
    let kinds: Vec<&str> = shop.mails().await.iter().map(|n| n.kind().as_str()).collect();
    assert_eq!(kinds, ["key_blocked", "key_blocked", "key_leaked"], "also when we had stopped it for something else");
    let boss = shop.boss("ayu", Role::Owner).await;
    for who in [&rina, &boss] {
        let refused = shop.accounts.allow_key(shop.with_code(who), budi.id, key.id, note()).await;
        assert!(says(refused).starts_with("This key was found in public"), "whoever copied it still has it");
    }
    let secret = key.secret;
    assert!(shop.db.read(move |c| find_key(c, &secret)).await.is_some(), "it is stopped, not gone");
    let log = shop.log().await;
    assert_eq!(log[2..6], ["key.blocked", "key.allowed", "key.blocked", "key.blocked"]);
}

#[tokio::test]
async fn security_6_a_lost_second_factor_goes_after_three_days_and_the_owner_is_warned() {
    let shop = Shop::new();
    let rina = shop.boss("rina", Role::Owner).await;
    let (budi, _) = shop.buyer("budi").await;
    let start = || shop.accounts.start_totp_removal(shop.with_code(&rina), budi.id, note());
    assert_eq!(says(start().await), "This account has no second factor.");
    let user = budi.user.0;
    shop.db
        .sql(format!(
            "INSERT INTO totp (subject, subject_id, secret_enc, confirmed_at, created_at) VALUES ('user', {user}, x'00', 1, 1)"
        ))
        .await;
    let on = start().await.unwrap();
    assert_eq!(on, shop.db.store.now().plus(hours(72)));
    let Some(Notice::TotpRemoval { on: told, stop_link }) = shop.mails().await.pop() else { panic!() };
    assert!(told == on && stop_link.0.starts_with("https://example.com/login/keep-codes?t="));
    assert_eq!(says(start().await), "The removal has started already.");
    shop.accounts.cancel_totp_removal(By::operator(&rina.visit), budi.id, note()).await.unwrap();
    assert_eq!(shop.db.one::<Option<i64>>("SELECT reset_after FROM totp WHERE subject = 'user'").await, None);
    assert!(shop.accounts.cancel_totp_removal(By::operator(&rina.visit), budi.id, note()).await.is_err());
    shop.db.sql("UPDATE users SET email_verified_at = NULL").await;
    assert!(says(start().await).starts_with("This account has no confirmed address"));
}

/// Taking credit is for owners, and closing with the credit given up takes all of it.
#[tokio::test]
async fn credit_is_given_up_only_as_far_as_the_page_had_shown_it() {
    let shop = Shop::new();
    let ayu = shop.boss("ayu", Role::Owner).await;
    let budi = shop.db.customer_with("budi", |new| new.credit = Micros::rupiah(5_000)).await;
    let close =
        |known: i64| shop.accounts.close_customer(shop.with_code(&ayu), budi.id, Some(Micros::rupiah(known)), note());
    assert!(matches!(close(4_999).await, Err(OpsError::Changed)), "more has come in since");
    close(5_000).await.unwrap();
    let amount = "SELECT amount / 1000000 FROM audit_log WHERE action = 'customer.closed'";
    assert_eq!(shop.db.one::<i64>(amount).await, -5_000, "the log says how much is given up");
}

#[tokio::test]
async fn an_internal_account_is_switched_only_from_what_the_page_said() {
    let shop = Shop::new();
    let ayu = shop.boss("ayu", Role::Owner).await;
    let (budi, _) = shop.buyer("budi").await;
    let set = |on| shop.accounts.set_internal(shop.with_code(&ayu), budi.id, on, note());
    assert!(matches!(set(false).await, Err(OpsError::Changed)));
    set(true).await.unwrap();
    assert!(matches!(set(true).await, Err(OpsError::Changed)));
}

#[tokio::test]
async fn devices_are_refused_during_a_hold() {
    let shop = Shop::new();
    let rina = shop.boss("rina", Role::Staff).await;
    let (budi, visit) = shop.buyer("budi").await;
    let new = blance_accounts::programs::NewToken { name: "x".to_owned(), ..Default::default() };
    let token = shop.accounts.create_token(&visit, new, None).await.unwrap();
    let ask = || shop.accounts.token(token.secret.expose(), Scope::AccountRead, &visit.network);
    assert!(ask().await.is_ok());
    let reason = "We are looking into a payment.".to_owned();
    shop.accounts.freeze_customer(shop.with_code(&rina), budi.id, reason, note()).await.unwrap();
    assert!(ask().await.is_err());
}

/// `users.on_hold`: closing and opening again is no way out of a hold.
#[tokio::test]
async fn an_account_on_hold_that_was_closed_goes_back_to_its_hold_when_an_operator_opens_it() {
    let shop = Shop::new();
    let rina = shop.boss("rina", Role::Owner).await;
    let accounts = &shop.accounts;
    let (budi, _) = shop.buyer("budi").await;
    let (dewi, _) = shop.buyer("dewi").await;
    let reason = "We saw payments that were taken back.";
    accounts.freeze_customer(shop.with_code(&rina), budi.id, reason.to_owned(), note()).await.unwrap();
    let state = async |buyer: &blance_testkit::Buyer| shop.db.customer_now(buyer.user).await.state;
    for buyer in [&budi, &dewi] {
        let without = accounts.close_customer(By::operator(&rina.visit), buyer.id, None, note()).await;
        assert!(matches!(without, Err(OpsError::CodeNeeded)));
        let on = accounts.close_customer(shop.with_code(&rina), buyer.id, None, note()).await.unwrap();
        // Only the answer about the credit changes, not the day.
        let again = accounts.close_customer(shop.with_code(&rina), buyer.id, Some(Micros::ZERO), note()).await.unwrap();
        assert_eq!((again, state(buyer).await), (on, AccountState::Closing));
        let sql = format!("SELECT state_reason FROM users WHERE id = {}", buyer.user.0);
        assert_eq!(shop.db.one::<String>(sql).await, "balance given up");
    }
    let open = async |id| accounts.reopen_customer(shop.with_code(&rina), id, note()).await;
    assert_eq!(open(budi.id).await.unwrap(), AccountState::Frozen);
    assert_eq!(open(dewi.id).await.unwrap(), AccountState::Active);
    assert_eq!(says(open(dewi.id).await), "This account is not closing.");
    let kept = "SELECT count(*) FROM users WHERE on_hold IS NOT NULL OR close_after IS NOT NULL";
    assert_eq!(shop.db.one::<i64>(kept).await, 0);
    let sql = format!("SELECT state_reason FROM users WHERE id = {}", budi.user.0);
    assert_eq!(shop.db.one::<String>(sql).await, reason);
    accounts.unfreeze_customer(shop.with_code(&rina), budi.id, note()).await.unwrap();
    assert_eq!(state(&budi).await, AccountState::Active);
    let log = shop.log().await;
    assert_eq!(log.iter().filter(|action| *action == "customer.reopened").count(), 2);
}
