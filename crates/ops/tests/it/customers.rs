//! E31: what an operator does for and against accounts.

use std::time::Duration;

use blance_accounts::Role;
use blance_money::Micros;
use blance_store::names::KeyStatus;

use crate::console::Console;

const DAY: Duration = Duration::from_secs(86_400);

async fn balance(console: &Console) -> i64 {
    console.count("SELECT balance / 1000000 FROM wallets").await
}

/// PAR-119, PAR-135
#[tokio::test]
async fn credit_is_added_after_a_review_that_shows_before_and_after() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let budi = console.db.customer_with("budi", |new| new.credit = Micros::rupiah(10_000)).await;
    let path = format!("/customers/{}/add", budi.id);
    ayu.page(&path).await;
    let empty = ayu.post(&path, &[("amount", ""), ("note", ""), ("go", "review")]).await;
    assert_eq!((empty.status, empty.has("#amount-error"), empty.has("#note-error")), (422, true, true));
    let review = ayu.post(&path, &[("amount", "50.000"), ("note", "a gift"), ("go", "review")]).await;
    let words = review.words("main");
    for part in ["Add Rp 50.000 to budi?", "Rp 10.000", "Rp 60.000", "a gift"] {
        assert!(words.contains(part), "{part}: {words}");
    }
    assert!(!review.has("#code"), "no code below Rp 1.000.000");
    assert_eq!(balance(&console).await, 10_000, "a review changes nothing");
    let back = ayu.post(&path, &[("amount", "50.000"), ("note", "a gift"), ("go", "back")]).await;
    assert_eq!(back.attribute("#amount", "value").as_deref(), Some("50.000"));

    let once = blance_common::random_base62(22);
    let form = [("amount", "50.000"), ("note", "a gift"), ("go", "do"), ("_once", once.as_str())];
    for said in ["added to budi. The balance is Rp 60.000 now", "Nothing was added twice"] {
        let done = ayu.post(&path, &form).await;
        assert!(ayu.page(&done.to.unwrap()).await.words(".flash").contains(said));
    }
    assert_eq!(balance(&console).await, 60_000);
    // The same form with another amount is not the same wish.
    let other = [("amount", "70.000"), ("note", "a gift"), ("go", "do"), ("_once", once.as_str())];
    assert_eq!(ayu.post(&path, &other).await.status, 422);

    let large = ayu.post(&path, &[("amount", "1.000.001"), ("note", "a gift"), ("go", "review")]).await;
    assert!(large.has("#code"), "above Rp 1.000.000 a code is asked");
    let without = ayu.post(&path, &[("amount", "1.000.001"), ("note", "a gift"), ("go", "do"), ("_once", &once)]).await;
    assert_eq!((without.status, without.has("#code-error")), (422, true));
    let again = without.attribute("main input[name=_once]", "value");
    assert_eq!(
        again.as_deref(),
        Some(once.as_str()),
        "the same form goes out again, so a double click cannot count twice"
    );
    assert_eq!(balance(&console).await, 60_000);
    assert!(console.log().await.contains(&"credit.added".to_owned()));
}

/// PAR-120, PAR-135: at most what is free is taken, and all of it with one choice.
#[tokio::test]
async fn a_code_works_once_and_a_missing_note_changes_nothing() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let budi = console.db.customer_with("budi", |new| new.credit = Micros::rupiah(10_000)).await;
    let path = format!("/customers/{}/take", budi.id);
    let once = [0; 3].map(|_| blance_common::random_base62(22));
    let code = ayu.code();
    let form = |note: &'static str, once: &'static str| {
        [
            ("part", "some"),
            ("amount", "4.000"),
            ("reason", "A mistake of ours"),
            ("note", note),
            ("go", "do"),
            ("_once", once),
        ]
    };
    let once: [&'static str; 3] = once.map(|text| &*Box::leak(text.into_boxed_str()));
    let send = async |note, once, code: &str| {
        let mut form = form(note, once).to_vec();
        form.push(("code", code));
        ayu.post(&path, &form).await
    };
    for short in ["", " a ", "ab"] {
        let answer = send(short, once[0], &code).await;
        assert_eq!((answer.status, answer.has("#note-error")), (422, true), "{short:?}");
    }
    assert_eq!(balance(&console).await, 10_000);
    assert_eq!(send("a mistake", once[1], &code).await.status, 303, "the code was not used up by a form with mistakes");
    let again = send("a mistake", once[2], &code).await;
    assert_eq!((again.status, again.has("#code-error")), (422, true));
    assert_eq!(balance(&console).await, 6_000);
    let too_much =
        ayu.post(&path, &[("amount", "7.000"), ("reason", "why not"), ("note", "all"), ("go", "review")]).await;
    assert!(too_much.problems().contains("Only Rp 6.000 is free"), "{}", too_much.problems());
    let said = ayu.act(&path, &[("part", "all"), ("reason", "The account is closed"), ("note", "all of it")]).await;
    assert!(said.contains("Rp 6.000 taken from budi"), "{said}");
    assert_eq!(balance(&console).await, 0);
}

/// PAR-137
#[tokio::test]
async fn an_account_on_hold_answers_nothing_and_comes_back_as_it_was() {
    let console = Console::open().await;
    let budi = console.db.customer("budi").await;
    console.db.key(&budi).await;
    let (ayu, staff) = (console.owner().await, console.person("citra", Role::Staff).await);
    let path = format!("/customers/{}", budi.id);
    let said =
        staff.act(&format!("{path}/freeze"), &[("reason", "Please write to us"), ("note", "odd payments")]).await;
    assert!(said.contains("budi is on hold"), "{said}");
    let page = ayu.page(&path).await;
    assert!(page.words("main").contains("The customer reads: “Please write to us”"));
    assert!(page.has(&format!("a[href='{path}/unfreeze']")) && !page.has(&format!("a[href='{path}/freeze']")));
    assert_eq!(console.count("SELECT count(*) FROM signals WHERE kind = 'user'").await, 1, "running requests are told");
    assert!(ayu.page("/customers?view=hold").await.words("tbody").contains("budi"));
    let twice = ayu
        .post(&format!("{path}/freeze"), &[("reason", "again"), ("note", "again"), ("go", "do"), ("code", &ayu.code())])
        .await;
    assert_eq!(twice.status, 422);
    assert!(staff.act(&format!("{path}/unfreeze"), &[("note", "all is well")]).await.contains("has ended"));
    assert!(ayu.page(&path).await.words("main").contains("Active"));
}

#[tokio::test]
async fn one_key_is_stopped_and_allowed_and_never_shown() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let budi = console.db.customer("budi").await;
    let key = console.db.key(&budi).await;
    let page = ayu.page(&format!("/customers/{}", budi.id)).await;
    assert!(!page.html.contains(key.secret.expose().as_str()), "the key itself is nowhere");
    let path = format!("/customers/{}/keys/{}", budi.id, key.id);
    let missing = ayu.post(&format!("{path}/stop"), &[("reason", ""), ("note", ""), ("go", "review")]).await;
    assert_eq!((missing.status, missing.count(".error")), (422, 2));
    assert!(
        ayu.act(&format!("{path}/stop"), &[("reason", "It was seen in public"), ("note", "a hint")])
            .await
            .contains("is stopped")
    );
    let state: KeyStatus = console.db.one("SELECT state FROM api_keys").await;
    assert_eq!(state, KeyStatus::Blocked);
    assert!(
        ayu.act(&format!("{path}/allow"), &[("note", "it was a false alarm")])
            .await
            .contains("may send requests again")
    );
    let other = console.db.customer("citra").await;
    assert_eq!(
        ayu.get(&format!("/customers/{}/keys/{}/stop", other.id, key.id)).await.status,
        404,
        "of another customer"
    );
}

/// PAR-139, PAR-140: nothing is deleted at a click, and the money stays in the books.
#[tokio::test]
async fn an_account_is_closed_opened_again_and_erased_by_its_typed_name() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let budi = console.db.customer_with("budi", |new| new.credit = Micros::rupiah(5_000)).await;
    let path = format!("/customers/{}", budi.id);
    assert!(
        ayu.act(&format!("{path}/close"), &[("gives_up", "no"), ("note", "a mail")]).await.contains("erased in 7 days")
    );
    assert!(ayu.act(&format!("{path}/reopen"), &[("note", "they changed their mind")]).await.contains("is open again"));
    ayu.act(&format!("{path}/close"), &[("gives_up", "no"), ("note", "a mail")]).await;
    console.db.later(8 * DAY);
    let ayu = console.person("dewi", Role::Owner).await;
    assert_eq!(console.accounts.erase_due().await.unwrap(), 0, "credit is left and nobody has decided");
    assert!(ayu.page(&path).await.words("main").contains("It waits for you: Rp 5.000 is left"));

    let wrong = [("note", "a mail"), ("typed", "Budi"), ("go", "do"), ("code", &ayu.code())];
    let answer = ayu.post(&format!("{path}/erase"), &wrong).await;
    assert_eq!((answer.status, answer.has("#typed-error")), (422, true));
    let said = ayu.act(&format!("{path}/erase"), &[("note", "a mail"), ("typed", "budi")]).await;
    assert!(said.contains("will be erased"), "{said}");
    assert_eq!(console.accounts.erase_due().await.unwrap(), 1);
    let page = ayu.page(&path).await;
    assert!(page.words("h1").contains("erased-") && !page.html.contains("budi@example.com"));
    assert_eq!(page.count(".act-main a"), 0, "nothing can be done with an erased account");
    console.db.is_sound().await;
}

#[tokio::test]
async fn a_customer_made_by_hand_gets_a_link_that_is_shown_once() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let form = [
        ("username", "toko-baru"),
        ("display_name", "Toko Baru"),
        ("email", "toko@example.com"),
        ("country", "ID"),
        ("kind", "company"),
        ("restricted", "no"),
        ("note", "by phone"),
    ];
    let review = ayu.post("/customers/new", &[&form[..], &[("go", "review")]].concat()).await;
    assert!(review.words("main").contains("Make the customer toko-baru?"));
    let made = ayu.post("/customers/new", &[&form[..], &[("go", "do")]].concat()).await;
    assert_eq!(made.status, 200, "{}", made.problems());
    assert!(made.words("#secret").starts_with("https://example.com/reset?t="));
    let doubled = ayu.post("/customers/new", &[&form[..], &[("go", "do")]].concat()).await;
    assert_eq!((doubled.status, doubled.has("#username-error") || !doubled.problems().is_empty()), (422, true));
    let id: String = console.db.one("SELECT public_id FROM users").await;
    let link = ayu.post(&format!("/customers/{id}/password-link"), &[("note", "it got lost")]).await;
    assert!(link.words("#secret").contains("/reset?t="));
    console.db.sql("UPDATE users SET last_sign_in_at = 1").await;
    let refused = ayu.post(&format!("/customers/{id}/password-link"), &[("note", "it got lost")]).await;
    assert_eq!(refused.status, 422, "whoever has signed in once resets it alone");
    assert!(!ayu.page(&format!("/customers/{id}")).await.has("a[href$='/password-link']"));
}

/// PAR-136
#[tokio::test]
async fn facts_limits_and_the_mark_internal_are_changed_with_a_note() {
    let console = Console::open().await;
    let (ayu, staff) = (console.owner().await, console.person("citra", Role::Staff).await);
    let budi = console.db.customer("budi").await;
    let path = format!("/customers/{}", budi.id);
    let facts = [
        ("username", "budi-baru"),
        ("display_name", ""),
        ("country", "SG"),
        ("time_zone", "Asia/Singapore"),
        ("kind", ""),
        ("restricted", "yes"),
        ("remark", "Calls on Mondays"),
        ("note", "they moved"),
    ];
    assert!(ayu.act(&format!("{path}/edit"), &facts).await.contains("saved"));
    let words = ayu.page(&path).await.words("main");
    for part in ["budi-baru", "Singapore", "owned from a restricted country", "Calls on Mondays"] {
        assert!(words.contains(part), "{part}: {words}");
    }
    let wrong = ayu
        .post(
            &format!("{path}/edit"),
            &[
                ("username", "no spaces here"),
                ("country", "SG"),
                ("time_zone", "Asia/Singapore"),
                ("note", "why"),
                ("go", "do"),
            ],
        )
        .await;
    assert_eq!((wrong.status, wrong.has("#username-error")), (422, true), "{}", wrong.problems());

    console.db.sql("UPDATE wallets SET strict_bound = 1").await;
    let limits = [("per_minute", "1.000"), ("running", ""), ("strict", ""), ("note", "a large shop")];
    assert!(ayu.act(&format!("{path}/limits"), &limits).await.contains("saved"));
    assert_eq!(console.count("SELECT max_per_minute FROM users").await, 1_000);
    assert_eq!(console.count("SELECT strict_bound FROM wallets").await, 0, "the box was not ticked any more");
    assert!(!ayu.page(&format!("{path}/limits")).await.has("[name=strict]"), "an operator can only end it");
    let refused = staff.post(&format!("{path}/internal"), &[("note", "why"), ("code", &staff.code())]).await;
    assert_eq!(refused.status, 403);
    assert!(ayu.act(&format!("{path}/internal"), &[("note", "our own tests")]).await.contains("internal account now"));
    assert!(ayu.act(&format!("{path}/internal"), &[("note", "the tests are over")]).await.contains("like any other"));
}

#[tokio::test]
async fn a_lost_second_factor_goes_after_72_hours_unless_it_is_stopped() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let budi = console.db.customer("budi").await;
    let path = format!("/customers/{}/second-factor", budi.id);
    let none = ayu.post(&path, &[("note", "they called"), ("code", &ayu.code())]).await;
    assert!(none.problems().contains("no second factor"), "{}", none.problems());
    console.db.sql(format!(
        "INSERT INTO totp (subject, subject_id, secret_enc, created_at, confirmed_at) VALUES ('user', {}, x'00', 1, 1)", budi.user.0
    )).await;
    assert!(ayu.act(&path, &[("note", "they called")]).await.contains("has started"));
    assert!(ayu.page(&format!("/customers/{}", budi.id)).await.words("main").contains("goes on"));
    assert!(ayu.act(&path, &[("note", "it was not them")]).await.contains("stays"));
}

#[tokio::test]
async fn personal_data_leaves_only_with_a_code_and_a_barred_address_stays_out() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let budi = console.db.customer("budi").await;
    let path = format!("/customers/{}", budi.id);
    let without = ayu.post(&format!("{path}/export"), &[("note", "their request")]).await;
    assert_eq!((without.status, without.has("#code-error")), (422, true));
    let file = ayu.post(&format!("{path}/export"), &[("note", "their request"), ("code", &ayu.code())]).await;
    assert_eq!((file.status, &file.headers["content-type"]), (200, &"application/zip".parse().unwrap()));
    assert!(file.headers["content-disposition"].to_str().unwrap().contains(&budi.id.to_string()));
    assert!(ayu.act(&format!("{path}/bar"), &[("note", "banned by a maker")]).await.contains("three years"));
    assert_eq!(console.count("SELECT count(*) FROM barred").await, 1);
}

/// 35-security.md 8, E30: what staff may not do.
#[tokio::test]
async fn staff_give_at_most_a_million_a_day_and_take_nothing() {
    let console = Console::open().await;
    let staff = console.person("citra", Role::Staff).await;
    let budi = console.db.customer_with("budi", |new| new.credit = Micros::rupiah(10_000)).await;
    let path = format!("/customers/{}", budi.id);
    assert!(!staff.page(&path).await.has(&format!("a[href='{path}/take']")));
    staff.act(&format!("{path}/add"), &[("amount", "900.000"), ("note", "a large mistake")]).await;
    assert!(staff.page(&format!("{path}/add")).await.words("main").contains("Rp 100.000"));
    let more = staff.post(&format!("{path}/add"), &[("amount", "100.001"), ("note", "more"), ("go", "review")]).await;
    assert!(more.problems().contains("Ask an owner"), "{}", more.problems());
    let form = [
        ("amount", "1.000"),
        ("part", "some"),
        ("reason", "why"),
        ("note", "why"),
        ("go", "do"),
        ("code", &staff.code()),
    ];
    assert_eq!(staff.post(&format!("{path}/take"), &form).await.status, 403);
}

#[tokio::test]
async fn customers_are_found_by_name_address_and_id_and_opening_one_is_logged() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let budi = console.db.customer("budi").await;
    console.db.customer("citra").await;
    for q in ["budi", "bu", "budi@example.com", &budi.id.to_string()] {
        let page = ayu.page(&format!("/customers?q={q}&sort=balance")).await;
        assert_eq!(page.words("tbody th"), "budi", "{q}");
    }
    assert!(ayu.page("/customers?q=nobody").await.words("main").contains("No customer matches nobody."));
    ayu.page(&format!("/customers/{}", budi.id)).await;
    assert_eq!(console.log().await[0], "customer.viewed");
}
