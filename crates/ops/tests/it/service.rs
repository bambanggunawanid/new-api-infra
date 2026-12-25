//! E29: from an empty console to a model that customers can use, and everything that can be changed on the way.

use blance_accounts::Role;
use blance_money::Micros;
use blance_testkit::{Answer, MockModel, MockSmtp, TestDb};
use serde_json::json;

use crate::console::{Console, Person, Setup};

async fn add_provider(ayu: &Person<'_>, maker: &MockModel, name: &str, countries: &str) -> String {
    let form = [
        ("preset", "custom"),
        ("name", name),
        ("wire", "anthropic"),
        ("base_url", &maker.url()),
        ("countries", countries),
        ("policy_date", "2026-12-01"),
        ("endpoints", "messages"),
        ("options", ""),
        ("remark", ""),
        ("label", "main"),
        ("key", maker.key()),
    ];
    let said = ayu.act("/service/providers/new?preset=custom", &form).await;
    assert!(said.contains("switched off"), "{said}");
    let id = ayu.console.count("SELECT max(id) FROM providers").await;
    format!("/service/providers/{id}")
}

/// PAR-144
#[tokio::test]
async fn a_model_goes_on_sale_step_by_step() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let maker = MockModel::start().await;
    assert!(ayu.page("/service/providers").await.words("main").contains("No provider yet."));
    let presets = ayu.page("/service/providers/new").await;
    for name in ["Anthropic", "OpenAI", "Google Gemini", "OpenRouter", "DeepSeek", "xAI", "Mistral AI", "Moonshot AI"] {
        assert!(presets.words(".presets b").contains(name), "{name}: {}", presets.words(".presets b"));
    }
    assert!(presets.has(".presets a[href$='preset=custom']"), "every other maker by its address");
    let provider = add_provider(&ayu, &maker, "Maker", "ID sg").await;
    let page = ayu.page(&provider).await;
    assert!(!page.html.contains(maker.key()), "the key is never shown");
    assert!(page.words(".to-do").contains("Switch Maker on") && page.words(".to-do").contains("allows resale"));

    // Its models, one from a preset and one that nobody knows.
    let offers = ayu.page(&format!("{provider}/offers")).await;
    let ids: Vec<String> =
        (1..=40).filter_map(|n| offers.attribute(&format!(".ticks label:nth-child({n}) input"), "value")).collect();
    let first = ids.first().expect("the provider offers something").clone();
    let none = ayu.post(&format!("{provider}/offers"), &[("go", "review")]).await;
    assert!(none.problems().contains("Tick at least one"));
    let said = ayu.act(&format!("{provider}/offers"), &[("models", &first)]).await;
    assert!(said.contains("1 model is served from Maker too"), "{said}");

    ayu.post(&format!("{provider}/test"), &[("model", &first)]).await;
    let page = ayu.page(&provider).await;
    assert!(page.words(".flash").contains("Maker answered for"), "{}", page.words(".flash"));
    assert!(page.words("main").contains("Accepted today"));
    maker.next(Answer::text("late"));
    maker.set_keys(&["another"]);
    ayu.post(&format!("{provider}/test"), &[("model", &first)]).await;
    let page = ayu.page(&provider).await;
    assert!(page.words(".flash").contains("It answered 401"), "{}", page.words(".flash"));
    assert!(page.words("main").contains("Refused by the provider"));
    maker.set_keys(&[maker.key()]);

    let model = format!("/service/models/{first}");
    let refused = ayu.post(&format!("{model}/state"), &[("state", "on"), ("go", "do")]).await;
    assert!(refused.problems().contains("Set a price first"), "{}", refused.problems());
    let price = [
        ("by", "dollars"),
        ("usd_input", "3"),
        ("usd_output", "15"),
        ("usd_write_5m", "3.75"),
        ("usd_write_1h", "6"),
        ("usd_read", "0.30"),
        ("long_over", ""),
        ("rate", "16.300"),
        ("markup", "50"),
        ("starts_at", ""),
        ("note", "first"),
    ];
    let review = ayu.post(&format!("{model}/price"), &[&price[..], &[("go", "review")]].concat()).await;
    let words = review.words("main");
    assert!(words.contains("Rp 73.350") && words.contains("and cost you"), "{words}");
    let said = ayu.act(&format!("{model}/price"), &price).await;
    assert!(said.contains("Customers pay it from their next request"), "{said}");
    assert!(ayu.act(&format!("{model}/state"), &[("state", "on")]).await.contains("is served now"));
    assert!(ayu.page(&model).await.words("main").contains("Maker has no key that works, and nobody else has it."));

    assert!(ayu.act(&format!("{provider}/on"), &[]).await.contains("Maker is on"));
    assert!(ayu.page(&provider).await.words("main").contains("only for internal accounts"));
    let without =
        ayu.post(&format!("{provider}/approval"), &[("approval", "contract 7"), ("note", ""), ("go", "review")]).await;
    assert_eq!((without.status, without.has("#note-error")), (422, true));
    let said = ayu.act(&format!("{provider}/approval"), &[("approval", "contract 7"), ("note", "signed today")]).await;
    assert!(said.contains("The approval is recorded"), "{said}");
    let page = ayu.page(&model).await;
    assert!(page.words("h1").contains("is served."), "{}", page.words("h1"));
    assert!(!ayu.page("/").await.words(".tasks").contains("cannot be answered"));

    // A new address asks for the key again, and another host loses the approval.
    let other = MockModel::start().await;
    let said = ayu
        .act(&format!("{provider}/move"), &[("base_url", &other.url()), ("label", "new"), ("key", other.key())])
        .await;
    assert!(said.contains("another host") && said.contains("off"), "{said}");
    assert!(ayu.page(&provider).await.words("main").contains("not recorded"));
    let old = ayu.page(&format!("{provider}/move")).await;
    ayu.act(&format!("{provider}/edit"), &[("remark", "a colleague was here")]).await;
    let code = ayu.code();
    let late = old.form(&[("base_url", &other.url()), ("label", "x"), ("key", other.key()), ("code", &code)]);
    let late = ayu.send_form(&format!("{provider}/move"), &late, "do").await;
    assert_eq!(late.status, 409, "somebody else has changed it: {}", late.problems());
}

/// PAR-145, PAR-150
#[tokio::test]
async fn a_provider_is_changed_and_its_keys_are_never_written_back() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let maker = MockModel::start().await;
    let provider = add_provider(&ayu, &maker, "Maker", "ID").await;
    let short = ayu
        .post(&format!("{provider}/keys/new"), &[("label", "second"), ("key", "short"), ("code", &ayu.code())])
        .await;
    assert_eq!((short.status, short.has("#key-error"), short.html.contains("short\"")), (422, true, false));
    assert!(
        ayu.act(&format!("{provider}/keys/new"), &[("label", "second"), ("key", "sk-second-key-1234")])
            .await
            .contains("The key is added")
    );
    let page = ayu.page(&provider).await;
    assert!(page.words("main").contains("…1234") && !page.html.contains("sk-second-key"));
    let key = console.count("SELECT max(id) FROM provider_keys").await;
    assert!(ayu.act(&format!("{provider}/keys/{key}/off"), &[]).await.contains("left out"));
    assert!(ayu.act(&format!("{provider}/keys/{key}/on"), &[]).await.contains("used again"));
    assert!(ayu.act(&format!("{provider}/keys/{key}/remove"), &[]).await.contains("is removed"));

    let form = [
        ("name", "Maker One"),
        ("countries", "ID"),
        ("policy_date", "2026-12-01"),
        ("input_per_min", "2.000.000"),
        ("month_idr", "5.000.000"),
        ("options", ""),
        ("remark", "Ask for Ana"),
    ];
    let same = ayu.post(&format!("{provider}/edit"), &[&form[..], &[("go", "review")]].concat()).await;
    assert!(!same.has("#code"), "the countries stay");
    assert!(ayu.act(&format!("{provider}/edit"), &form).await.contains("saved"));
    let words = ayu.page(&provider).await.words("main");
    assert!(words.contains("Rp 5.000.000") && words.contains("2.000.000") && words.contains("Ask for Ana"), "{words}");
    let mut wider = form;
    wider[1] = ("countries", "ID SG");
    let review = ayu.post(&format!("{provider}/edit"), &[&wider[..], &[("go", "review")]].concat()).await;
    assert!(review.has("#code") && review.words("main").contains("2 countries"));
    wider[1] = ("countries", "Indonesia");
    let wrong = ayu.post(&format!("{provider}/edit"), &[&wider[..], &[("go", "review")]].concat()).await;
    assert_eq!((wrong.status, wrong.has("#countries-error")), (422, true));
    ayu.post(&format!("{provider}/balance"), &[]).await;
    assert!(!ayu.page(&provider).await.words(".flash").is_empty());

    ayu.act(&format!("{provider}/on"), &[]).await;
    let staff = console.person("citra", Role::Staff).await;
    assert!(staff.act(&format!("{provider}/off"), &[("note", "their service is down")]).await.contains("is off"));
    assert!(staff.page(&provider).await.has("a[href$='/on']"), "their own stop");
    assert!(staff.act(&format!("{provider}/on"), &[]).await.contains("is on"));
    ayu.act(&format!("{provider}/off"), &[("note", "the contract has ended")]).await;
    assert!(!staff.page(&provider).await.has("a[href$='/on']"));
    assert_eq!(staff.post(&format!("{provider}/on"), &[]).await.status, 403);
    let wrong = ayu.post(&format!("{provider}/delete"), &[("typed", "maker"), ("code", &ayu.code())]).await;
    assert_eq!((wrong.status, wrong.has("#typed-error")), (422, true));
    assert!(ayu.act(&format!("{provider}/delete"), &[("typed", "Maker One")]).await.contains("is deleted"));
    assert_eq!(ayu.get(&provider).await.status, 404);
}

/// PAR-156 to PAR-161.
#[tokio::test]
async fn a_price_is_compared_checked_and_never_overwritten() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let maker = console.db.provider("maker", "https://api.example.com", "sk-1").await;
    console.db.model("maker/sonnet", maker).await;
    let path = "/service/models/maker%2Fsonnet/price";
    let words = ayu.page("/service/models/maker%2Fsonnet").await.words("main");
    assert!(words.contains("Rp 1.000.000"), "{words}");
    let page = ayu.page(&format!("{path}?by=rupiah")).await;
    assert_eq!(page.attribute("#input", "value").as_deref(), Some("1.000.000"));
    let price = |input: &'static str| {
        [
            ("by", "rupiah"),
            ("input", input),
            ("output", "1.200.000"),
            ("cost_input", "2.000.000"),
            ("cost_output", "500.000"),
        ]
    };
    let review = ayu.post(path, &[&price("1.100.000")[..], &[("go", "review")]].concat()).await;
    assert!(review.words("main").contains("below what the provider charges you"));
    assert!(!review.has("#code"));
    let typing = ayu
        .post(path, &[&price("110.000")[..], &[("go", "review"), ("read", "1"), ("write_5m", "10.000.000")]].concat())
        .await;
    assert!(typing.has("#code") && typing.words("main").contains("ten times"), "{}", typing.words("main"));
    let past = ayu
        .post(path, &[&price("1.100.000")[..], &[("starts_at", "2020-01-01T10:00"), ("go", "review")]].concat())
        .await;
    assert_eq!((past.status, past.has("#starts_at-error")), (422, true));

    let later = [&price("1.100.000")[..], &[("starts_at", "2026-12-25T00:00")]].concat();
    assert!(ayu.act(&format!("{path}?by=rupiah"), &later).await.contains("begins at its time"));
    assert!(ayu.page("/service/models/maker%2Fsonnet").await.words("main").contains("begins 25 Dec 00:00"));
    let old = ayu.send_form(path, &page.form(&price("1.300.000")), "do").await;
    assert_eq!(old.status, 409, "a price of somebody else is not overwritten");
    assert!(old.words("main").contains("changed since you opened it"));

    let each = [("by", "request"), ("per_request", "500"), ("cost_request", "300"), ("note", "simple")];
    assert!(ayu.act(&format!("{path}?by=request"), &each).await.contains("has a new price"));
    assert!(ayu.page("/service/models/maker%2Fsonnet").await.words("main").contains("Rp 500 for each request"));
}

/// PAR-146: the name there, priority and weight.
#[tokio::test]
async fn a_model_is_added_from_a_preset_changed_and_given_another_way() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    // A number that nobody means, typed into the address, is a page without lines.
    assert_eq!(ayu.get("/service/models?page=18446744073709551615").await.status, 200);
    let page = ayu.page("/service/models/new").await;
    let href = page.attribute(".presets a[href*='preset=']", "href").unwrap();
    let page = ayu.page(&href).await;
    let value = |name: &str| page.attribute(&format!("#{name}"), "value").unwrap_or_default();
    let (slug, preset) = (value("slug"), page.attribute("main input[name=preset]", "value").unwrap());
    let names = [
        "name",
        "maker",
        "context_tokens",
        "max_output",
        "default_output",
        "tool_overhead",
        "image_tokens",
        "min_tokens_per_s",
        "sort",
    ];
    let values = names.map(value);
    let mut form: Vec<(&str, &str)> = names.iter().copied().zip(values.iter().map(String::as_str)).collect();
    form.extend([("slug", slug.as_str()), ("kind", "chat"), ("preset", preset.as_str())]);
    let said = ayu.act(&href, &form).await;
    assert!(said.contains("Set its price next"), "{said}");
    let model = format!("/service/models/{slug}");
    assert!(ayu.page(&model).await.words(".to-do").contains("Set its price"));
    assert!(ayu.page("/service/models?view=no-price").await.words("tbody").contains(&slug));

    let facts = [
        ("name", "Better"),
        ("maker", "Maker"),
        ("context_tokens", "1.000"),
        ("max_output", "2.000"),
        ("default_output", "100"),
        ("tool_overhead", "0"),
        ("image_tokens", "0"),
        ("min_tokens_per_s", "1"),
        ("sort", "1"),
    ];
    let wrong = ayu.post(&format!("{model}/edit"), &[&facts[..], &[("go", "do")]].concat()).await;
    assert_eq!(wrong.status, 422, "an answer is never longer than what fits");
    let mut facts = facts;
    facts[3] = ("max_output", "500");
    let fields = [&facts[..], &[("features", "vision"), ("retires_at", "2027-01-10T00:00")]].concat();
    assert!(ayu.act(&format!("{model}/edit"), &fields).await.contains("saved"));
    let words = ayu.page(&model).await.words("main");
    assert!(words.contains("Reads pictures") && words.contains("Ends"), "{words}");

    for name in ["one", "two"] {
        console.db.provider(name, "https://api.example.com", "sk-1").await;
    }
    for (id, name) in [("1", "one"), ("2", "two")] {
        let form = [("provider", id), ("upstream_model", ""), ("priority", "1"), ("weight", "1"), ("enabled", "yes")];
        ayu.act(&format!("{model}/routes/new"), &form).await;
        assert!(ayu.page(&model).await.words("main").contains(name));
    }
    let way = console.count("SELECT max(id) FROM routes").await;
    let form = [("upstream_model", "other-name"), ("priority", "5"), ("weight", "2"), ("enabled", "")];
    assert!(ayu.act(&format!("{model}/routes/{way}"), &form).await.contains("changed"));
    let words = ayu.page(&model).await.words("main");
    assert!(words.contains("as other-name , priority 5, weight 2, not used now"), "{words}");
    let odd = ayu.post(&format!("{model}/routes/{way}"), &[("priority", "5.000"), ("weight", "0"), ("go", "do")]).await;
    assert_eq!((odd.status, odd.count(".error")), (422, 2));
    assert!(ayu.act(&format!("{model}/routes/{way}/remove"), &[]).await.contains("does not answer"));
}

#[tokio::test]
async fn stops_are_set_fast_and_lifted_with_a_code() {
    let console = Console::open().await;
    let (ayu, staff) = (console.owner().await, console.person("citra", Role::Staff).await);
    let budi = console.db.customer("budi").await;
    let key = console.db.key(&budi).await;
    let provider = console.db.provider("maker", "https://api.example.com", "sk-1").await;
    let model = console.db.model("sonnet", provider).await;
    let (key, provider, model) = (key.id.to_string(), provider.id.0.to_string(), model.id.0.to_string());
    /// Fields of the form.
    type Fields<'a> = &'a [(&'a str, &'a str)];
    let all: [(&str, Fields, &str); 9] = [
        ("all", &[], "All model requests"),
        ("signup", &[], "New accounts"),
        ("device_flow", &[], "typed code"),
        ("provider", &[("target", &provider)], "maker"),
        ("model", &[("target", &model)], "sonnet"),
        ("customer", &[("target", "budi@example.com")], "budi"),
        ("key", &[("target", &key)], "key"),
        ("country", &[("target", "sg")], "Singapore"),
        ("customer_provider", &[("target", "budi"), ("provider", &provider)], "budi at maker"),
    ];
    for (scope, target, words) in all {
        let form =
            [&[("scope", scope), ("reason", "a test"), ("until", ""), ("stop_running", "yes")][..], target].concat();
        let review = staff.post("/service/switches/new", &[&form[..], &[("go", "review")]].concat()).await;
        assert!(review.words("main").contains(words) && !review.has("#code"), "{scope}: {}", review.words("main"));
        let said = staff.act(&format!("/service/switches/new?scope={scope}"), &form).await;
        assert!(said.contains("The stop is set"), "{said}");
    }
    let page = ayu.page("/service/switches").await;
    assert!(page.words("h1").contains("9 stops are set."));
    assert!(ayu.page(&format!("/customers/{}", budi.id)).await.words("main").contains("is stopped by citra"));
    for (scope, target) in [("customer", "nobody"), ("key", "x"), ("country", "Singapore"), ("provider", "")] {
        let form = [("scope", scope), ("target", target), ("reason", "a test"), ("go", "review")];
        let answer = ayu.post("/service/switches/new", &form).await;
        assert_eq!((answer.status, answer.has("#target-error")), (422, true), "{scope}");
    }
    let lift = page.attribute("a[href*='lift?scope=country']", "href").unwrap();
    let staff = console.person("dewi", Role::Staff).await;
    assert_eq!(
        staff
            .post(
                "/service/switches/lift",
                &[("scope", "country"), ("target", "SG"), ("note", "why"), ("code", &staff.code())]
            )
            .await
            .status,
        403
    );
    let said = ayu.act(&lift, &[("scope", "country"), ("target", "SG"), ("note", "it is over")]).await;
    assert!(said.contains("The stop is lifted"), "{said}");
    assert!(ayu.page("/service/switches").await.words("h1").contains("8 stops"));
}

/// PAR-164
#[tokio::test]
async fn a_setting_is_checked_reviewed_and_not_overwritten() {
    let console = Console::open().await;
    let (ayu, staff) = (console.owner().await, console.person("citra", Role::Staff).await);
    let path = "/service/settings/pay.packs_idr";
    let page = ayu.page(path).await;
    assert_eq!(page.attribute("#value", "value").as_deref(), Some("50.000, 100.000, 250.000, 500.000"));
    let wrong = ayu.post(path, &[("value", "lots"), ("go", "review")]).await;
    assert_eq!((wrong.status, wrong.has("#value-error")), (422, true));
    let order = ayu.post(path, &[("value", "100.000, 50.000"), ("go", "do")]).await;
    assert!(order.problems().contains("smallest first"), "{}", order.problems());
    assert!(ayu.act(path, &[("value", "20.000, 50.000")]).await.contains("is saved"));
    let old = ayu.send_form(path, &page.form(&[("value", "30.000")]), "do").await;
    assert_eq!(old.status, 409);
    assert!(ayu.page("/service/settings").await.words("main").contains("Rp 20.000, Rp 50.000"));
    assert_eq!(staff.post(path, &[("value", "30.000"), ("go", "do")]).await.status, 403);

    let gift = "/service/settings/signup.welcome_idr";
    let review = ayu.post(gift, &[("value", "10.000"), ("go", "review")]).await;
    assert!(review.has("#code"), "it gives credit away");
    assert!(ayu.act(gift, &[("value", "10.000")]).await.contains("saved"));
    assert!(ayu.page("/service/settings").await.words("main").contains("MAIL_MODE=smtp"), "the state of mail");
    let closed = ayu.post("/service/settings/signup.open", &[("value", "no"), ("go", "review")]).await;
    assert!(closed.words("main").contains("Nobody can make an account"));
    ayu.act("/service/settings/signup.open", &[("value", "no")]).await;
    assert!(ayu.page("/service/settings").await.words("h1").contains("Sign-up is closed in the settings"));

    ayu.act("/service/settings/brand.name", &[("value", "Toko AI")]).await;
    assert!(ayu.page("/").await.words("title").contains("Toko AI"), "a new name is on the next page");
}

#[tokio::test]
async fn a_test_mail_goes_to_the_operators() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    ayu.post("/service/settings/test-mail", &[]).await;
    assert!(ayu.page("/service/settings").await.words(".flash").contains("Mail is off"));

    let smtp = MockSmtp::start().await;
    let server = blance_accounts::config::SmtpServer {
        host: smtp.host().to_owned(),
        port: smtp.port(),
        tls: blance_accounts::config::SmtpTls::Off,
        login: None,
    };
    let from = blance_accounts::config::From { from: "shop@example.com".parse().unwrap(), reply_to: None };
    let setup = Setup { mail: Some(blance_accounts::config::MailWay::Smtp { from, server }), ..Setup::default() };
    let console = Console::on(TestDb::new(), setup).await;
    let ayu = console.owner().await;
    ayu.post("/service/settings/test-mail", &[]).await;
    assert!(ayu.page("/service/settings").await.words(".flash").contains("on its way"));
    console.accounts.send_mail().await.unwrap();
    assert!(smtp.mails_to("ops@example.com").iter().any(|mail| mail.subject().contains("Test mail")));
}

#[tokio::test]
async fn health_shows_servers_jobs_and_the_paper_copy() {
    let db = TestDb::new();
    db.store.go_live("blue").await.unwrap();
    db.write(|tx| {
        blance_store::jobs::started(tx, "backup")?;
        blance_store::jobs::finished(tx, "backup", Some("no space"), Some(&json!({"bytes": 1_500})))?;
        blance_store::jobs::minute(tx, tx.now(), &[("core_p95_us", 4_200)])
    })
    .await;
    let console = Console::on(db, Setup::default()).await;
    let ayu = console.owner().await;
    let words = ayu.page("/service/health").await.words("main");
    for part in [
        "blue",
        "answers this page",
        "No space. Free space on the machine if there is none",
        "paper copy never compared",
    ] {
        assert!(words.contains(part), "{part}: {words}");
    }
    let wrong = ayu.post("/service/health/confirm-copy", &[("fingerprint", "00000000")]).await;
    assert_eq!((wrong.status, wrong.has("#fingerprint-error")), (422, true));
    let fingerprint = console.accounts.vault_status().await.unwrap().fingerprint;
    assert!(!ayu.page("/service/health").await.html.contains(&fingerprint), "read it from the paper, not from here");
    assert!(ayu.act("/service/health/confirm-copy", &[("fingerprint", &fingerprint)]).await.contains("fits"));
    assert!(ayu.page("/service/health").await.words("main").contains("paper copy compared"));
}

#[tokio::test]
async fn money_of_a_provider_is_never_hidden_behind_its_state() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let provider = console.db.provider("maker", "https://api.example.com", "sk-1").await;
    let model = console.db.model("sonnet", provider).await;
    let budi = console.db.customer_with("budi", |new| new.credit = Micros::rupiah(40_000)).await;
    let key = console.db.key(&budi).await;
    console.db.request(&key, &model, 10_000).await;
    let page = ayu.page("/service/providers").await;
    assert!(page.words("main").contains("this month"), "{}", page.words("main"));
    assert!(ayu.page("/service/models?q=SON").await.words("tbody").contains("sonnet"));
    assert!(ayu.page("/service/models?q=none&view=all").await.words("main").contains("No model fits this."));
}

/// Today and the settings judge the same mails the same way, and the button on Today sends the test itself.
#[tokio::test]
async fn failing_mail_reads_the_same_on_today_and_in_the_settings() {
    let smtp = MockSmtp::start().await;
    let server = blance_accounts::config::SmtpServer {
        host: smtp.host().to_owned(),
        port: smtp.port(),
        tls: blance_accounts::config::SmtpTls::Off,
        login: None,
    };
    let from = blance_accounts::config::From { from: "shop@example.com".parse().unwrap(), reply_to: None };
    let setup = Setup { mail: Some(blance_accounts::config::MailWay::Smtp { from, server }), ..Setup::default() };
    let console = Console::on(TestDb::new(), setup).await;
    let ayu = console.owner().await;
    console
        .db
        .write(|tx| {
            blance_store::jobs::started(tx, "mail")?;
            blance_store::jobs::finished(tx, "mail", Some("554 5.7.1 relay access denied"), None)
        })
        .await;
    let today = ayu.page("/").await;
    assert!(today.words(".tasks").contains("Mails do not go out: 554 5.7.1 relay access denied"));
    let settings = ayu.page("/service/settings").await.words("main");
    assert!(settings.contains("Not going out") && settings.contains("554 5.7.1 relay access denied"), "{settings}");
    let form = ".tasks form[action='/service/settings/test-mail']";
    assert!(today.has(&format!("{form} button")), "{}", today.words(".tasks"));
    // While mail is off there is one row, and nothing to test.
    let off = Console::on(TestDb::new(), Setup::default()).await;
    let ayu = off.owner().await;
    let words = ayu.page("/").await.words(".tasks");
    assert!(words.contains("Mail is switched off") && !words.contains("Mails do not go out"), "{words}");
    assert!(ayu.page("/service/settings").await.words("main").contains("MAIL_MODE=smtp"));
}
