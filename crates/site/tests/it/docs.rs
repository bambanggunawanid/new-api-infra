//! The documentation.

use blance_shapes::codes::{ALL, Door};
use blance_ui::check;

use crate::common::{MODELS, Plan};

/// PAR-187
#[tokio::test]
async fn e35_every_code_has_a_row_with_its_own_address() {
    let service = Plan::default().open().await;
    let html = service.get("/docs/errors").await.text();
    for code in ALL {
        let has = html.contains(&format!("<div id=\"{}\">", code.info().code));
        assert_eq!(has, code.info().door != Door::Pages, "{code:?}");
    }
}

#[tokio::test]
async fn par_186_the_search_answers_without_a_script() {
    let service = Plan::default().open().await;
    let exact = service.get("/docs/search?q=rate_limited").await;
    assert_eq!((exact.status, exact.header("location")), (303, "/docs/errors#rate_limited"));
    let list = service.get("/docs/search?list=1&q=rate_limited").await;
    assert_eq!(list.status, 200, "the script gets a list");
    let found = service.get("/docs/search?q=lowered+limit").await;
    assert!(found.text().contains("/docs/limits#lowered-answer-limit") && found.header("x-robots-tag") == "noindex");
    let hostile = service.get("/docs/search?q=%3C%2Ftitle%3E%3Cscript%3E").await.text();
    assert!(!hostile.contains("</title><script") && hostile.contains("&lt;script&gt;"));
    assert_eq!(service.get("/docs/search").await.status, 200);
    let key = format!("sk-blc-{}", "7Kq2".repeat(10));
    let pasted = service.get(&format!("/docs/search?q={key}")).await;
    assert_eq!((pasted.status, pasted.header("location")), (303, "/docs/search"), "a key leaves the address");
    assert!(!service.get(&format!("/docs/search?list=1&q={key}")).await.text().contains(&key));
}

#[tokio::test]
async fn par_185_the_language_is_remembered_without_a_script() {
    let service = Plan::default().open().await;
    let chosen = service.get("/docs/quickstart?lang=javascript-anthropic").await;
    assert_eq!(chosen.header("set-cookie"), "docs_lang=javascript-anthropic; Path=/; Max-Age=31536000; SameSite=Lax");
    let open = |html: &str| {
        html.split("aria-current=\"true\">")
            .skip(1)
            .map(|t| t.split('<').next().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert!(open(&chosen.text()).iter().filter(|name| *name == "Anthropic Node.js").count() >= 3);
    let later = service.ask("GET", "/docs/embeddings", &[("cookie", "docs_lang=javascript-anthropic")]).await.text();
    assert!(open(&later).contains(&"Node.js".to_owned()), "{:?}", open(&later));
    let odd = service.get("/docs/quickstart?lang=%0d%0aset-cookie:x").await;
    assert_eq!((odd.status, odd.header("set-cookie")), (200, ""));
}

#[tokio::test]
async fn par_188_prices_and_limits_come_from_the_server() {
    let service = Plan::default().open().await;
    let page = check::reading(&service.get("/docs/models").await.text()).replace('\u{a0}', " ");
    for (id, _, _, input, _, _) in MODELS {
        assert!(page.contains(id) && page.contains(&blance_money::text::rate(input)), "{id}");
    }
    crate::common::set(&service.db, "limits.per_minute", serde_json::json!(1234)).await;
    assert!(service.get("/docs/limits").await.text().contains("1.234"), "a changed setting is on the page at once");
}

#[tokio::test]
async fn the_estimate_is_worked_out_here() {
    let service = Plan::default().open().await;
    let ask = async |query: &str| {
        check::reading(&service.get(&format!("/docs/models?{query}")).await.text()).replace('\u{a0}', " ")
    };
    // 2.000 × 48.900 + 600 × 244.500 = Rp 244,50 for one request.
    let page = ask("model=claude-sonnet-5-6&requests=100&tokens_in=2.000&tokens_out=600").await;
    assert!(page.contains("Rp 733.500 in 30 days") && page.contains("Rp 24.450 a day, Rp 244,50"), "{page}");
    let odd = ask("model=%3Cb%3E&requests=-5&tokens_in=99999999999999999999&tokens_out=x").await;
    assert!(odd.contains("in 30 days"));
}

#[tokio::test]
async fn every_page_has_a_markdown_version() {
    let service = Plan::default().open().await;
    let list = service.get("/docs/llms.txt").await.text();
    let pages: Vec<&str> = list.split('(').filter_map(|t| t.split_once(".md)")).map(|t| t.0).collect();
    assert_eq!(pages.len(), 20);
    for page in pages {
        let path = page.strip_prefix("http://localhost:4000").unwrap();
        let answer = service.get(&format!("{path}.md")).await;
        assert_eq!((answer.status, answer.header("content-type")), (200, "text/markdown; charset=utf-8"), "{path}");
        let text = answer.text();
        assert!(
            text.starts_with("# ") && !text.contains("{{") && !text.contains("@@") && !text.contains("](/"),
            "{path}"
        );
    }
    let errors = service.get("/docs/errors.md").await.text();
    assert!(errors.contains("| `rate_limited` | 429 |"));
    assert!(service.get("/docs/models.md").await.text().contains("| `gpt-5-mini` | Rp 2.445 |"));
    assert_eq!(service.get("/docs/nothing.md").await.status, 404);
}

#[tokio::test]
async fn the_change_log_tells_new_models_and_new_prices() {
    let service = Plan::default().open().await;
    let empty = service.get("/docs/changelog").await.text();
    assert!(empty.contains("There are no changes yet."), "prices that were there from the beginning have no day");
    let day = blance_common::Ms::parse("2026-12-20T03:00:00Z").unwrap().get();
    service
        .db
        .sql(format!(
            "INSERT INTO prices (model_id, starts_at, input, output, write_5m, write_1h, read, created_at, created_by)
             SELECT id, {day}, 3000, 11000, 3000, 3000, 300, {day}, 'operator:test' FROM models WHERE slug = 'gpt-5-mini'"
        ))
        .await;
    let page = check::reading(&service.get("/docs/changelog").await.text()).replace('\u{a0}', " ");
    assert!(
        page.contains("20 Dec 2026")
            && page.contains("Input Rp 3.000, output Rp 11.000 per 1M tokens. Before: Input Rp 2.445"),
        "{page}"
    );
}

#[tokio::test]
async fn a_question_finds_the_place_that_answers_it() {
    let service = Plan::default().open().await;
    let ask = async |q: &str| {
        let html =
            service.get(&format!("/docs/search?list=1&q={}", q.replace(' ', "+").replace('?', "%3F"))).await.text();
        let list = html.split("<ol class=\"slabs found-list\">").nth(1).unwrap_or_default().to_owned();
        let places: Vec<String> =
            list.split("<a href=\"").skip(1).map(|p| p.split('"').next().unwrap().to_owned()).collect();
        places
    };
    for (question, first) in [
        ("money back", "/docs/billing#refunds"),
        ("402", "/docs/errors#"),
        ("error 402", "/docs/errors#"),
        ("claude-sonnet-5-6", "/docs/models#price-claude-sonnet-5-6"),
        ("topup", "/docs/billing#"),
        ("how do I pay?", "/docs/billing#add-credit"),
        ("what is held?", "/docs/billing#what-is-held"),
    ] {
        let places = ask(question).await;
        assert!(places.first().is_some_and(|place| place.starts_with(first)), "{question}: {places:?}");
    }
    assert!(!ask("email").await.is_empty() && ask("email").await == ask("e-mail").await);
    for (id, ..) in MODELS {
        assert!(ask(id).await.contains(&format!("/docs/models#price-{id}")), "{id}");
    }
    let html = service.get("/docs/search?q=how+do+i+pay").await.text();
    assert!(!html.contains("cred<mark>i</mark>t"), "a letter inside a word is not that word");
}

#[tokio::test]
async fn nothing_inside_shows_in_the_search() {
    let service = Plan::default().open().await;
    for q in ["price", "table", "log", "models", "list", "estimate", "@@"] {
        assert!(!service.get(&format!("/docs/search?q={q}")).await.text().replace("“@@”", "").contains("@@p"), "{q}");
        assert!(!service.get(&format!("/docs/search?list=1&q={q}")).await.text().contains("_table"), "{q}");
    }
}

/// The example of `GET /v1/models` is the model card of the same page.
#[tokio::test]
async fn the_example_answer_is_the_model_on_the_list() {
    let service = Plan::default().open().await;
    service.db.sql("UPDATE models SET context_tokens = 123456, max_output = 7890, default_output = 7000 WHERE slug = 'claude-haiku-5-5'").await;
    let md = service.get("/docs/models.md").await.text();
    let row = md.lines().find(|l| l.contains("`claude-haiku-5-5`")).unwrap();
    assert!(row.contains("123.456") && row.contains("7.890"), "{row}");
    let json = md.split("```json").nth(1).unwrap().split_once('\n').unwrap().1.split("\n```").next().unwrap();
    let model = &serde_json::from_str::<serde_json::Value>(json).unwrap()["data"][0];
    assert_eq!(model["id"], "claude-haiku-5-5");
    assert_eq!((&model["max_input_tokens"], &model["max_tokens"]), (&123_456.into(), &7_890.into()));
    assert_eq!(model["owned_by"], "anthropic");
}

#[tokio::test]
async fn what_can_be_installed_comes_first() {
    let of = async |downloads| {
        let service = Plan { downloads, ..Plan::default() }.open().await;
        let _ = service.site.read_downloads().await;
        service.get("/docs/coding-tools.md").await.text()
    };
    let (_server, folder, key) = crate::common::downloads("1.4.0").await;
    let at = |text: &str, words: &str| text.find(words).unwrap_or_else(|| panic!("{words}"));
    let (command, hand) = ("### Set up Claude Code with blance", "### Set up Claude Code by hand");
    let without = of(None).await;
    assert!(without.contains("The command line is not released yet."));
    assert!(
        at(&without, hand) < at(&without, command) && at(&without, "## Aider") < at(&without, "## Set up with one")
    );
    let with = of(Some((folder, key))).await;
    assert!(!with.contains("not released yet"));
    assert!(at(&with, command) < at(&with, hand) && at(&with, "## Set up with one") < at(&with, "## Claude Code"));
}

#[tokio::test]
async fn every_table_has_a_name_of_its_own() {
    let service = Plan::default().open().await;
    for path in ["/docs/billing", "/docs/errors", "/docs/coding-tools", "/docs/limits", "/privacy"] {
        let html = service.get(path).await.text();
        let mut names: Vec<&str> =
            html.split("role=\"region\" aria-label=\"").skip(1).map(|t| t.split('"').next().unwrap()).collect();
        let all = names.len();
        names.sort_unstable();
        names.dedup();
        assert!(all > 1 && names.len() == all && !names.iter().any(|n| n.starts_with(',')), "{path}: {names:?}");
    }
}
