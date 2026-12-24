//! When something is wrong: the first line says what customers feel, one fault is one task, its button is the repair, and
//! the page of the thing says the same as Today.

use blance_accounts::Role;
use blance_testkit::{MockModel, TestDb, TestModel};

use crate::console::{Console, Person, Setup};

/// Three models, two of them only at Anthropic.
async fn shop() -> (Console, [TestModel; 3]) {
    let db = TestDb::new();
    let (one, two) = (
        db.provider("Anthropic", "https://api.example.com", "sk-1").await,
        db.provider("OpenAI", "https://api.example.org", "sk-2").await,
    );
    let models = [db.model("haiku", one).await, db.model("sonnet", one).await, db.model("mini", two).await];
    (Console::on(db, Setup::default()).await, models)
}

async fn line(who: &Person<'_>) -> String {
    who.page("/").await.words(".service-line > :first-child")
}

#[tokio::test]
async fn the_first_line_says_whether_customers_can_use_what_is_on_sale() {
    let (console, _) = shop().await;
    let ayu = console.owner().await;
    assert_eq!(line(&ayu).await, "Working.");
    for (sql, says, repair) in [
        ("UPDATE providers SET approval_ref = NULL", "No model can be answered.", "Record the approval"),
        (
            "UPDATE providers SET approval_ref = 'letter' WHERE id = 2",
            "2 of 3 models cannot be answered.",
            "Record the approval",
        ),
        (
            "UPDATE providers SET approval_ref = 'letter', state = 'off' WHERE id = 1",
            "2 of 3 models cannot be answered.",
            "Switch Anthropic on",
        ),
        ("UPDATE models SET state = 'off'", "No model is on sale, so every request is refused.", "Open the models"),
        ("DELETE FROM routes", "No model is on sale, so every request is refused.", "Open the models"),
        ("UPDATE providers SET state = 'off'", "No provider is on, so no request can be answered.", "Set Anthropic up"),
    ] {
        console.db.sql(sql).await;
        let page = ayu.page("/").await;
        assert_eq!(page.words(".service-line > :first-child"), says, "{sql}");
        assert!(page.words(".tasks").contains(repair), "{sql}: {}", page.words(".tasks"));
        assert!(!page.words("main").contains("Nothing needs you"));
    }
    ayu.act("/service/switches/new?scope=all", &[("reason", "a test")]).await;
    assert_eq!(line(&ayu).await, "All model requests are stopped by you.");
    let staff = console.person("citra", Role::Staff).await;
    assert_eq!(line(&staff).await, "All model requests are stopped by ayu.");
}

#[tokio::test]
async fn a_stop_stands_on_every_page_of_what_it_stops() {
    let (console, _) = shop().await;
    let (ayu, citra) = (console.owner().await, console.person("citra", Role::Staff).await);
    ayu.act("/service/switches/new?scope=provider", &[("target", "1"), ("reason", "Prices look wrong")]).await;
    let page = citra.page("/service/providers/1").await;
    assert!(page.words("h1").contains("Anthropic is stopped by ayu."), "{}", page.words("h1"));
    assert!(page.words("main").contains("“Prices look wrong”") && !page.words("main").contains("Served"));
    assert!(!page.has("a[href*='switches/lift']"), "staff lift only their own stops");
    assert!(ayu.page("/service/providers/1").await.has("a[href='/service/switches/lift?scope=provider&target=1']"));
    let list = ayu.page("/service/providers").await;
    assert!(
        list.words("h1").contains("1 of 2 providers answers.") || list.words("h1").contains("1 of 2 providers answer.")
    );
    assert!(list.words("main").contains("Stopped by us"));
    let models = ayu.page("/service/models").await;
    assert!(models.words("h1").contains("1 of 3 models are served."), "{}", models.words("h1"));
    assert_eq!(models.words("tbody").matches("Stopped by us").count(), 2);
    assert!(
        ayu.page("/service/models/sonnet")
            .await
            .words("main")
            .contains("Anthropic is stopped, and nobody else has it.")
    );
    let tasks = ayu.page("/").await.words(".tasks");
    assert!(tasks.contains("You stopped Anthropic “Prices look wrong”. 2 models cannot be answered: haiku, sonnet."));
    assert!(!tasks.contains("Nobody can answer"), "one stop is one task: {tasks}");

    ayu.act("/service/switches/new?scope=model", &[("target", "3"), ("reason", "It answers nonsense")]).await;
    assert!(ayu.page("/service/models/mini").await.words("h1").contains("mini is stopped by you."));
    ayu.act("/service/switches/new?scope=all", &[("reason", "a test")]).await;
    for path in ["/service/providers/2", "/service/models/mini"] {
        assert!(ayu.page(path).await.words("h1").contains("All model requests are stopped by you."), "{path}");
    }
}

/// A dead key: one task, and one form that repairs it.
#[tokio::test]
async fn a_dead_key_is_one_task_and_one_form() {
    let console = Console::open().await;
    let maker = MockModel::start().await;
    let provider = console
        .db
        .provider_with("Anthropic", |new| {
            new.base_url = maker.url();
            new.secret = "sk-an-old-key-0001".to_owned();
        })
        .await;
    console.db.model("haiku", provider).await;
    console.db.model("sonnet", provider).await;
    let ayu = console.owner().await;
    let calm = ayu.page("/").await.count(".tasks > li");
    console.db.sql("UPDATE provider_keys SET state = 'failed', last_error = '401: no'").await;
    console.db.sql("UPDATE providers SET state = 'tripped', state_reason = 'its key was refused', state_at = 1").await;
    let page = ayu.page("/").await;
    assert_eq!(page.count(".tasks > li"), calm + 1, "{}", page.words(".tasks"));
    let words = page.words(".tasks > li:first-child");
    assert!(
        words.contains("Anthropic is off: its key was refused 2 models cannot be answered: haiku, sonnet."),
        "{words}"
    );
    let repair = page.attribute(".tasks > li:first-child a.button", "href").unwrap();
    assert_eq!(repair, "/service/providers/1/keys/new");
    let one = ayu.page("/service/providers/1").await;
    assert!(
        one.words(".act-main").contains("Give Anthropic a new key")
            && !one.words("main").contains("Switch Anthropic on")
    );

    let wrong = ayu.act(&repair, &[("label", "new"), ("key", "sk-a-wrong-key-0002")]).await;
    assert!(wrong.contains("its test failed") && wrong.contains("Anthropic stays off"), "{wrong}");
    let said = ayu.act(&repair, &[("label", "newer"), ("key", maker.key())]).await;
    assert!(said.contains("The key works, and Anthropic is on."), "{said}");
    assert_eq!(ayu.page("/").await.count(".tasks > li"), calm);
    let old = console.count("SELECT count(*) FROM provider_keys WHERE state = 'failed'").await;
    assert_eq!(old, 2, "keys that were refused stay refused beside one that works");
}

/// Half or more of its requests failed: that is red, stands above what somebody has decided, and its own page says it.
#[tokio::test]
async fn a_provider_that_fails_is_named_first_and_on_its_own_page() {
    let (console, models) = shop().await;
    let ayu = console.owner().await;
    let budi = console.db.customer_with("budi", |new| new.credit = blance_money::Micros::rupiah(500_000)).await;
    let key = console.db.key_with(&budi, |key| key.cap = blance_money::Micros::rupiah(400_000)).await;
    for _ in 0..6 {
        let held = console.db.hold(&key, &models[0], 10).await;
        let ending = blance_store::ledger::Ending::Failed;
        let mut settle = blance_store::ledger::Settle::new(held.request, ending);
        settle.error_code = Some("provider_timeout".into());
        console.db.write(move |tx| blance_store::ledger::settle(tx, &settle)).await;
    }
    ayu.act("/service/switches/new?scope=customer", &[("target", "budi"), ("reason", "too many wrong keys")]).await;
    let page = ayu.page("/").await;
    assert_eq!(line(&ayu).await, "Anthropic is failing: 6 of 6 requests in 15 minutes.");
    let tasks = page.words(".tasks");
    let (broken, own) = (tasks.find("Anthropic is failing").unwrap(), tasks.find("You stopped budi").unwrap());
    assert!(broken < own, "{tasks}");
    assert!(tasks.contains("Most of them: the model did not answer in time."), "{tasks}");
    let one = ayu.page("/service/providers/1").await;
    assert!(one.words("h1").contains("Anthropic is failing: 6 of 6 requests"), "{}", one.words("h1"));
    assert!(one.has("a[href='/log?provider=1&state=failed']") && one.words("main").contains("Stop Anthropic"));
}

/// Money that was confirmed has arrived, also when its message is not kept.
#[tokio::test]
async fn a_credited_order_never_says_that_nothing_arrived() {
    let db = TestDb::new();
    let sample = db.sample().await;
    let console = Console::on(db, Setup::default()).await;
    let ayu = console.person("bima", Role::Owner).await;
    let words = ayu.page(&format!("/money/{}", sample.credited)).await.words("main");
    assert!(words.contains("All of it arrived.") && !words.contains("Nothing arrived"), "{words}");
    assert!(!words.contains("No payment is recorded"), "{words}");
}

/// An alert is what the page is about, with its repair as the button.
#[tokio::test]
async fn an_alert_leads_the_page_of_its_payment() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let budi = console.db.customer("budi").await;
    let late = console.db.order_with(&budi, |new| new.state = "expired").await;
    let paid = console.db.order_with(&budi, |new| new.rupiah = 100_000).await;
    console.db.paid(paid).await;
    console.db.sql("UPDATE orders SET alert = 'The provider gave this payment back to the customer.'").await;
    let page = ayu.page(&format!("/money/{late}")).await;
    let title = page.words("h1");
    assert_eq!(title, "The provider gave this payment back to the customer. No credit was added, so nothing is owed.");
    assert_eq!(page.words(".act-main"), "Clear the alert");
    assert!(page.has("details.fold:not([open]) #note"), "credit after all is there, but folded");
    let page = ayu.page(&format!("/money/{paid}")).await;
    assert!(page.words("h1").contains("The credit of Rp 100.000 is still on the account."));
    assert_eq!(page.words(".act-main a:first-child"), "Take back Rp 100.000");
    let staff = console.person("citra", Role::Staff).await;
    assert!(!staff.page(&format!("/money/{paid}")).await.has("a[href$='/take-back']"));
}

/// Headline, legend and Today say the same when a payment was taken back.
#[tokio::test]
async fn what_is_kept_is_one_amount_on_every_page() {
    let db = TestDb::new();
    db.large(3_000).await;
    let console = Console::on(db, Setup::default()).await;
    let ayu = console.person("wati", Role::Owner).await;
    let margin = ayu.page("/money/margin").await;
    let head = margin.words("h1");
    let word = if head.contains(" lost in ") { "Lost" } else { "Kept" };
    let kept = head.split(" lost in ").next().unwrap().split(" kept in ").next().unwrap().to_owned();
    assert!(console.count("SELECT count(*) FROM ledger WHERE kind = 'reversal'").await > 0, "the sample has a refund");
    assert!(
        margin.words(".month-parts").contains(&format!("{word} {kept}")),
        "{head}: {}",
        margin.words(".month-parts")
    );
    let today = ayu.page("/").await.words(".month-parts");
    assert!(today.contains(&format!("{word} {kept}")) && today.contains("Taken back"), "{today}");
}

/// An empty console says what comes first, one step at a time, and no list blames a filter that nobody has set.
#[tokio::test]
async fn an_empty_console_leads_to_the_first_step() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let page = ayu.page("/").await;
    assert_eq!(page.attribute(".tasks li:first-child a", "href").as_deref(), Some("/service/providers/new"));
    assert!(!page.has(".month") && !page.has(".providers") && !page.has(".takings"));
    for path in ["/customers", "/log", "/service/models", "/money/codes", "/money"] {
        let words = ayu.page(path).await.words("main");
        assert!(!words.contains("filter") && !words.contains("fits this"), "{path}: {words}");
    }
}

/// Staff read whom to ask, and never a button that is refused.
#[tokio::test]
async fn staff_read_who_can_do_what_they_cannot() {
    let (console, _) = shop().await;
    let (_ayu, citra) = (console.owner().await, console.person("citra", Role::Staff).await);
    let tasks = citra.page("/").await;
    assert!(tasks.words(".tasks").contains("Nobody can sign up yet"));
    assert!(tasks.words(".tasks").contains("An owner has to do this: ayu."), "{}", tasks.words(".tasks"));
    assert!(!tasks.has(".tasks a[href*='confirm-copy']"));
    let budi = format!("/customers/{}", console.db.customer("budi").await.id);
    for path in ["/service/settings", "/service/providers/1", "/service/models/haiku", budi.as_str()] {
        let page = citra.page(path).await;
        assert!(page.words("main").contains("Only an owner can"), "{path}");
        // Every link of a page that staff can see leads to a page that they get.
        let doc = scraper::Html::parse_document(&page.html);
        for link in doc.select(&scraper::Selector::parse("main a[href^='/']").unwrap()) {
            let href = link.attr("href").unwrap();
            assert_ne!(citra.get(href).await.status, 403, "{path} -> {href}");
        }
    }
}
