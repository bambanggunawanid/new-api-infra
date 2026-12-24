//! The log: requests, credit, what operators did, privacy requests, and the search over everything.

use blance_money::Micros;

use crate::console::Console;

/// PAR-162
#[tokio::test]
async fn requests_are_filtered_and_every_link_keeps_the_other_filters() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let provider = console.db.provider("maker", "https://api.example.com", "sk-1").await;
    let (one, two) = (console.db.model("one", provider).await, console.db.model("two", provider).await);
    for name in ["budi", "citra"] {
        let buyer = console.db.customer_with(name, |new| new.credit = Micros::rupiah(40_000)).await;
        let key = console.db.key(&buyer).await;
        console.db.request(&key, &one, 10).await;
        console.db.request(&key, &two, 10).await;
    }
    assert!(ayu.page("/log").await.words("h1").contains("4 requests."));
    let page = ayu.page("/log?q=budi&model=one&state=ok").await;
    assert_eq!(page.count("tbody tr"), 1);
    let week = page.attribute("nav.segments a:nth-child(2)", "href").unwrap();
    for part in ["days=7", "q=budi", "model=one", "state=ok"] {
        assert!(week.contains(part), "{week}");
    }
    let page = ayu.page("/log?q=budi&provider=1&cause=provider_timeout&day=2026-12-23&days=30").await;
    let link = page.attribute("nav.segments a:nth-child(2)", "href").unwrap();
    for part in ["days=7", "q=budi", "provider=1", "cause=provider_timeout"] {
        assert!(link.contains(part), "{part} in {link}");
    }
    assert!(!link.contains("day="), "a period ends the choice of one day: {link}");
    assert!(ayu.page("/log?q=nobody").await.words("main").contains("No request fits this filter."));
    assert!(ayu.page("/log?day=2026-12-23&cause=provider_timeout").await.words(".chips").contains("provider timeout"));
    let id: String = console.db.one("SELECT public_id FROM requests LIMIT 1").await;
    let words = ayu.page(&format!("/log/{id}")).await.words("main");
    assert!(words.contains("The provider charges you") && words.contains("tokens out"), "{words}");
}

/// E31: the chain breaks when a row is changed, and the page says which.
#[tokio::test]
async fn the_check_of_the_log_finds_a_line_that_was_changed() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let budi = console.db.customer("budi").await;
    ayu.act(&format!("/customers/{}/add", budi.id), &[("amount", "5.000"), ("note", "<b>a gift</b>")]).await;
    let page = ayu.page("/log/audit?check=yes").await;
    assert!(page.words("main").contains("Every line is what was written"));
    assert!(
        page.words(".audit").contains("Added Rp 5.000 to budi . The balance became Rp 5.000.")
            && page.words(".audit").contains("<b>a gift</b>")
    );
    let only = ayu.page(&format!("/log/audit?target=customer:{}", budi.id)).await;
    assert!(only.words(".audit").contains("Opened the page of budi") && !only.words(".audit").contains("Invited"));
    assert!(ayu.page("/log/credit").await.words("tbody").contains("+ Rp 5.000"));
    // Somebody with the file in hand takes the guard away and changes a line.
    let file = rusqlite::Connection::open(console.db.path()).unwrap();
    let guards: Vec<String> = file
        .prepare("SELECT name FROM sqlite_schema WHERE type = 'trigger' AND tbl_name = 'audit_log'")
        .unwrap()
        .query_map((), |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    for guard in guards {
        file.execute_batch(&format!("DROP TRIGGER {guard}")).unwrap();
    }
    file.execute_batch("UPDATE audit_log SET actor_name = 'nobody' WHERE action = 'credit.added'").unwrap();
    let words = ayu.page("/log/audit?check=yes").await.words("[role=status]");
    assert!(words.contains("is not what was written"), "{words}");
}

#[tokio::test]
async fn a_privacy_request_has_its_clock_and_its_answer() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let budi = console.db.customer("budi").await;
    let missing = ayu.post(&format!("/customers/{}/privacy", budi.id), &[("note", "a mail"), ("go", "review")]).await;
    assert_eq!((missing.status, missing.has("#kind-error")), (422, true));
    for (n, kind) in ["export", "erase", "correct", "restrict"].into_iter().enumerate() {
        ayu.act(&format!("/customers/{}/privacy", budi.id), &[("kind", kind), ("note", "a mail")]).await;
        let path = format!("/log/privacy/{}", n + 1);
        assert!(ayu.page("/log/privacy").await.words("main").contains("left"));
        let empty = ayu.post(&path, &[("go", "review")]).await;
        assert_eq!((empty.status, empty.count(".error")), (422, 2));
        let state = if kind == "erase" { "refused" } else { "done" };
        let said = ayu.act(&path, &[("state", state), ("answer", "Here is what we did.")]).await;
        assert!(said.contains("on its way"), "{said}");
        assert_eq!(ayu.get(&path).await.status, 404, "answered once");
    }
    assert!(ayu.page("/log/privacy").await.words("h1").contains("No privacy request is open."));
}

/// PAR-151
#[tokio::test]
async fn the_search_finds_things_and_forgets_a_pasted_key() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let budi = console.db.customer_with("budi", |new| new.credit = Micros::rupiah(40_000)).await;
    let order = console.db.order(&budi).await;
    let provider = console.db.provider("maker", "https://api.example.com", "sk-1").await;
    let model = console.db.model("sonnet", provider).await;
    let key = console.db.key(&budi).await;
    console.db.request(&key, &model, 10).await;
    let request: String = console.db.one("SELECT public_id FROM requests").await;
    for (q, href) in [
        ("budi", format!("/customers/{}", budi.id)),
        (&*order.to_string().to_lowercase(), format!("/money/{order}")),
        (&request, format!("/log/{request}")),
        ("sonn", "/service/models/sonnet".to_owned()),
        ("voucher", "/money/codes".to_owned()),
    ] {
        assert!(ayu.page(&format!("/find?q={q}")).await.has(&format!("#found a[href='{href}']")), "{q}");
    }
    assert!(ayu.page("/find").await.count("#found a") > 20);
    assert!(ayu.page("/find?q=zzz").await.words("#found").contains("Nothing matches “zzz”"));
    let secret = key.secret.expose();
    let page = ayu.page(&format!("/find?q={secret}")).await;
    assert!(!page.html.contains(secret.as_str()) && page.words("#found").contains("looks like a key"));
}

/// Parity 2.9: who, what, before, after, note, for every change.
#[tokio::test]
async fn every_change_says_in_the_log_what_has_changed() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let maker = blance_testkit::MockModel::start().await;
    let provider = console
        .db
        .provider_with("maker", |new| {
            new.base_url = maker.url();
            new.secret = maker.key().to_owned();
        })
        .await;
    console.db.model("sonnet", provider).await;
    let last = async || -> String {
        let sql = "SELECT action || ' ' || coalesce(before_json, '-') || ' ' || coalesce(after_json, '-') || ' '
                          || coalesce((SELECT text FROM notes WHERE id = note_id), '-') FROM audit_log ORDER BY id DESC LIMIT 1";
        console.db.one(sql).await
    };
    let says = |line: String, parts: &[&str]| {
        for part in parts {
            assert!(line.contains(part), "{part} is missing: {line}");
        }
    };
    let facts = [("maker", "Somebody Else"), ("min_tokens_per_s", "9.999"), ("sort", "7"), ("description", "The best")];
    let path = "/service/models/sonnet/edit";
    let review = ayu.post(path, &[&facts[..], &[("name", "Sonnet"), ("go", "review")]].concat()).await;
    if review.status == 200 {
        says(review.words("main"), &["Somebody Else", "9.999", "The best"]);
    }
    ayu.act(path, &facts).await;
    says(last().await, &["model.changed", "Somebody Else", "9999", "\"sort\":7", "The best", "min_tokens_per_s"]);
    // A test that finds a key refused changes what is served.
    maker.set_keys(&["another"]);
    ayu.post(&format!("/service/providers/{}/test", provider.id.0), &[("model", "sonnet")]).await;
    says(last().await, &["provider_key.tested", "\"state\":\"failed\""]);
    maker.set_keys(&[maker.key()]);
    ayu.post(&format!("/service/providers/{}/test", provider.id.0), &[("model", "sonnet")]).await;
    let route = console.count("SELECT id FROM routes").await;
    ayu.act(&format!("/service/models/sonnet/routes/{route}"), &[("priority", "5"), ("weight", "3")]).await;
    says(last().await, &["route.changed", "\"priority\":1", "\"priority\":5", "\"weight\":3"]);
    ayu.act(&format!("/service/providers/{}/edit", provider.id.0), &[("remark", "new remark")]).await;
    says(last().await, &["provider.changed", "new remark"]);
    ayu.act("/money/compare", &[("from", "2026-12-20")]).await;
    says(last().await, &["payments.compared"]);
    ayu.act(
        "/service/models/sonnet/price?by=rupiah",
        &[("input", "900.000"), ("output", "900.000"), ("note", "cheaper now")],
    )
    .await;
    says(last().await, &["price.set", "cheaper now"]);
    let page = ayu.page("/log/audit").await.words(".audit");
    says(page, &["Set a new price for sonnet", "Compared the payments with the providers.", "Tested a key of maker"]);
}

/// Today and the log name the same number of requests; what was refused stands apart.
#[tokio::test]
async fn today_and_the_log_count_the_same_requests() {
    let console = Console::on(blance_testkit::TestDb::new(), crate::console::Setup::default()).await;
    console.db.sample().await;
    let ayu = console.person("bima", blance_accounts::Role::Owner).await;
    let numbers = ayu.page("/").await.words(".numbers-table");
    let week = numbers.split("Requests ").nth(1).unwrap().split(' ').nth(1).unwrap().to_owned();
    let log = ayu.page("/log?days=7").await;
    assert!(log.words("h1").starts_with(&format!("{week} requests.")), "{week}: {}", log.words("h1"));
    let refused = numbers.split("Refused before they began ").nth(1).unwrap().split(' ').nth(1).unwrap().to_owned();
    assert!(log.words("#causes").contains(&format!("{refused} more were refused")), "{}", log.words("#causes"));
}
