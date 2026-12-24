//! 30-accounts.md 12: a form does what stood on its page, or nothing. Every test opens a page, lets somebody else be
//! faster, and sends the old page.

use blance_accounts::Role;
use blance_money::Micros;

use crate::console::{Answer, Console, Person};

/// From the opened form to its review.
async fn review(who: &Person<'_>, path: &str, own: &[(&str, &str)]) -> Answer {
    let form = who.page(path).await.form(own);
    let answer = who.send_form(path, &form, "review").await;
    assert_eq!(answer.status, 200, "{path} {}", answer.problems());
    answer
}

#[tokio::test]
async fn a_page_that_says_make_staff_never_makes_an_owner() {
    let console = Console::open().await;
    let (ayu, bima) = (console.owner().await, console.person("bima", Role::Owner).await);
    console.person("citra", Role::Owner).await;
    let path = "/operators/citra/role";
    let page = ayu.page(path).await;
    assert!(page.words("h1").contains("Make citra staff"));
    bima.act(path, &[]).await;
    let late = ayu.send_form(path, &page.form(&[("code", &ayu.code())]), "do").await;
    assert_eq!(late.status, 409);
    assert!(late.words("h1").contains("Make citra an owner"), "the page as it is now: {}", late.words("h1"));
    assert!(late.problems().contains("has changed since you opened it"));
    assert_eq!(console.count("SELECT role = 'owner' FROM operators WHERE name = 'citra'").await, 0);
}

#[tokio::test]
async fn a_page_that_ends_an_internal_account_never_makes_one() {
    let console = Console::open().await;
    let (ayu, bima) = (console.owner().await, console.person("bima", Role::Owner).await);
    let budi = console.db.customer_with("budi", |new| new.internal = true).await;
    let path = format!("/customers/{}/internal", budi.id);
    let page = ayu.page(&path).await;
    bima.act(&path, &[("note", "it is over")]).await;
    let form = page.form(&[("note", "it is over"), ("code", &ayu.code())]);
    let late = ayu.send_form(&path, &form, "do").await;
    assert_eq!(late.status, 409);
    assert_eq!(late.words("#note"), "it is over", "what was typed need not be typed again");
    assert_eq!(console.count("SELECT internal FROM users").await, 0);
}

#[tokio::test]
async fn a_page_that_starts_a_removal_never_stops_one() {
    let console = Console::open().await;
    let (ayu, bima) = (console.owner().await, console.person("bima", Role::Owner).await);
    let budi = console.db.customer("budi").await;
    let sql =
        "INSERT INTO totp (subject, subject_id, secret_enc, confirmed_at, created_at) VALUES ('user', #, x'00', 1, 1)";
    console.db.sql(sql.replace('#', &budi.user.0.to_string())).await;
    let path = format!("/customers/{}/second-factor", budi.id);
    let page = ayu.page(&path).await;
    bima.act(&path, &[("note", "seen on video")]).await;
    let form = page.form(&[("note", "seen on video"), ("code", &ayu.code())]);
    assert_eq!(ayu.send_form(&path, &form, "do").await.status, 409);
    assert_eq!(console.count("SELECT count(*) FROM totp WHERE reset_after IS NOT NULL").await, 1);
}

#[tokio::test]
async fn an_older_form_never_takes_back_what_somebody_else_has_changed() {
    let console = Console::open().await;
    let (ayu, bima) = (console.owner().await, console.person("bima", Role::Owner).await);
    let budi = console.db.customer_with("budi", |new| new.restricted_owner = Some(false)).await;
    let path = format!("/customers/{}/edit", budi.id);
    let form = ayu.page(&path).await;
    let mine = review(&ayu, &path, &[("remark", "likes tea"), ("note", "a remark")]).await;
    bima.act(&path, &[("country", "CN"), ("restricted", "yes"), ("note", "their papers say so")]).await;
    for (old, go) in [(&form, "review"), (&mine, "do")] {
        let late = ayu.send_form(&path, &old.form(&[("remark", "likes tea"), ("note", "a remark")]), go).await;
        assert_eq!(late.status, 409, "{go}");
        assert_eq!(late.attribute("#country option[selected]", "value").as_deref(), Some("CN"), "shown as it is now");
        assert_eq!((late.words("#remark"), late.words("#note")), ("likes tea".to_owned(), "a remark".to_owned()));
    }
    let facts: String = console.db.one("SELECT country || restricted_owner || remark FROM users").await;
    assert_eq!(facts, "CN1");

    let path = format!("/customers/{}/limits", budi.id);
    let mine = review(&ayu, &path, &[("per_minute", "600"), ("note", "a large customer")]).await;
    bima.act(&path, &[("running", "1"), ("note", "abuse")]).await;
    assert_eq!(ayu.send_form(&path, &mine.form(&[]), "do").await.status, 409);
    assert_eq!(console.count("SELECT max_running FROM users").await, 1, "the limit of bima stays");
}

#[tokio::test]
async fn exactly_the_reviewed_credit_is_taken() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let budi = console.db.customer_with("budi", |new| new.credit = Micros::rupiah(5_000)).await;
    let path = format!("/customers/{}/take", budi.id);
    let fields = [("part", "all"), ("reason", "A test account"), ("note", "the rest of a test")];
    let mine = review(&ayu, &path, &fields).await;
    assert!(mine.words("h1").contains("Take Rp 5.000 from budi?"));
    console.db.credit(budi.user, Micros::rupiah(2_000_000)).await;
    let done = ayu.send_form(&path, &mine.form(&[("code", &ayu.code())]), "do").await;
    assert_eq!(done.status, 303, "{}", done.problems());
    assert!(ayu.page(&done.to.unwrap()).await.words(".flash").contains("Rp 5.000 taken from budi"));
    assert_eq!(console.count("SELECT balance / 1000000 FROM wallets").await, 2_000_000, "what came in since stays");
}

#[tokio::test]
async fn nobody_gives_up_credit_that_came_in_after_the_review() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let budi = console.db.customer("budi").await;
    for (action, shown, then) in
        [("erase", "none left", "Rp 2.000.000"), ("close", "Rp 2.000.000, given up", "Rp 4.000.000")]
    {
        let path = format!("/customers/{}/{action}", budi.id);
        let mine = review(&ayu, &path, &[("gives_up", "yes"), ("note", "asked by mail")]).await;
        assert!(mine.words("main").contains(shown), "{}", mine.words("main"));
        console.db.credit(budi.user, Micros::rupiah(2_000_000)).await;
        let code = ayu.code();
        let form = mine.form(&[("typed", "budi"), ("code", &code)]);
        let late = ayu.send_form(&path, &form, "do").await;
        assert_eq!(late.status, 409, "{action}");
        assert!(late.words("main").contains(then), "the new amount is shown: {}", late.words("main"));
        let closed = console.count("SELECT count(*) FROM audit_log WHERE action = 'customer.closed'").await;
        assert_eq!(closed, 0, "{action}");
    }
}

#[tokio::test]
async fn a_way_of_a_model_that_somebody_has_changed_is_not_overwritten() {
    let console = Console::open().await;
    let (ayu, bima) = (console.owner().await, console.person("bima", Role::Owner).await);
    let maker = console.db.provider("maker", "https://api.example.com", "sk-1").await;
    console.db.model("sonnet", maker).await;
    let route = console.count("SELECT id FROM routes").await;
    let path = format!("/service/models/sonnet/routes/{route}");
    let mine = review(&ayu, &path, &[("weight", "3")]).await;
    bima.act(&path, &[("priority", "5")]).await;
    assert_eq!(ayu.send_form(&path, &mine.form(&[]), "do").await.status, 409);
    assert_eq!(console.count("SELECT priority * 10 + weight FROM routes").await, 51);
}

#[tokio::test]
async fn a_form_that_does_not_say_what_it_was_made_from_does_nothing() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let budi = console.db.customer("budi").await;
    let path = format!("/customers/{}/add", budi.id);
    let once = blance_common::random_base62(22);
    let form = [("shown", ""), ("amount", "5.000"), ("note", "a gift"), ("go", "do"), ("_once", &once)];
    assert_eq!(ayu.post(&path, &form).await.status, 409);
    assert_eq!(console.count("SELECT balance FROM wallets").await, 0);
}

/// Two people have the same page open. What the first one has done is not done again under the second one: a closed account
/// is not closed anew with new seven days, a link that was handed out is not replaced, a new second factor is not removed.
#[tokio::test]
async fn what_somebody_else_has_done_already_is_not_done_a_second_time() {
    let console = Console::open().await;
    let (ayu, bima) = (console.owner().await, console.person("bima", Role::Owner).await);
    console.person("citra", Role::Staff).await;
    let maker = console.db.provider("maker", "https://api.example.com", "sk-1").await;
    let note = ("note", "a reason for it");
    let mut wrong = Vec::new();
    for (number, (path, fields)) in [
        ("C/close", &[("gives_up", "yes"), note][..]),
        ("C/erase", &[("typed", "budi-1"), note]),
        ("C/bar", &[note]),
        ("C/password-link", &[note]),
        ("C/privacy", &[("kind", "export"), note]),
        ("P/off", &[note]),
        ("P/on", &[]),
        ("/operators/citra/reset-2fa", &[]),
        ("/operators/citra/off", &[]),
    ]
    .into_iter()
    .enumerate()
    {
        let budi = console.db.customer(&format!("budi-{number}")).await;
        let path = match path.split_at(2) {
            ("C/", rest) => format!("/customers/{}/{rest}", budi.id),
            ("P/", rest) => format!("/service/providers/{}/{rest}", maker.id.0),
            _ => path.to_owned(),
        };
        // Up to the last page of the form, which is the only one where nothing but a note is asked for.
        let filled = async |who: &Person<'_>| {
            let page = who.page(&path).await;
            let form = page.form(fields);
            if page.has("button[value=review]") {
                who.send_form(&path, &form, "review").await.form(fields)
            } else {
                form
            }
        };
        let (slow, fast) = (filled(&ayu).await, filled(&bima).await);
        let with_code = |form: Vec<(String, String)>, code: String| {
            form.into_iter().filter(|(name, _)| name != "code").chain([("code".to_owned(), code)]).collect::<Vec<_>>()
        };
        let done = bima.send_form(&path, &with_code(fast, bima.code()), "do").await;
        assert!(matches!(done.status, 200 | 303), "{path}: {} {}", done.status, done.problems());
        let lines = console.count("SELECT count(*) FROM audit_log WHERE action <> 'customer.viewed'").await;
        let late = ayu.send_form(&path, &with_code(slow, ayu.code()), "do").await;
        let after = console.count("SELECT count(*) FROM audit_log WHERE action <> 'customer.viewed'").await;
        if (late.status, after) != (409, lines) {
            wrong.push(format!("{path}: {}, {} more lines in the log", late.status, after - lines));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
