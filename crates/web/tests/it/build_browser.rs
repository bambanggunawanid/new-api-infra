//! Try and Connect in a real browser: answers of every shape, refusals with their repair, two tabs.

use blance_testkit::{Answer, Browser, Look, Page};

use crate::stage::Stage;
use crate::trying::shop;

async fn opened(stage: &Stage, page: &Page) {
    page.goto(&format!("{}/app/build/try", stage.url)).await;
    page.wait_for("#try:not([hidden])").await;
}

async fn say(page: &Page, text: &str) {
    page.fill("#ask", text).await;
    page.press("Enter").await;
}

/// Sends a message and waits until its answer has its line with the cost.
async fn ask(page: &Page, text: &str) {
    say(page, text).await;
    page.wait_for("#talk > li:last-child .talk-cost a").await;
}

/// What most models send: headings, lists, steps, a table, lines of a poem.
#[tokio::test]
async fn an_answer_keeps_its_lines_lists_and_tables() {
    let Some(browser) = Browser::start().await else { return };
    let (stage, maker, _) = shop().await;
    let page = stage.page(&browser, Look::desktop(), Some("budi")).await;
    opened(&stage, &page).await;
    maker.next(Answer::text(
        "Halo.\nSecond line.\n\n# Heading\nFirst:\n- one\n- **two**\n  - deep\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n3. first\n   more\n4. second",
    ));
    ask(&page, "x").await;
    let html = page.run("document.querySelector('#talk .is-model .talk-text').innerHTML").await;
    assert_eq!(
        html.as_str().unwrap(),
        "<p>Halo.\nSecond line.</p><p class=\"talk-head\"><b>Heading</b></p><p>First:</p><ul><li>one</li><li><b>two</b></li>\
         <li class=\"is-deep\">deep</li></ul><pre>| a | b |\n|---|---|\n| 1 | 2 |</pre>\
         <ol start=\"3\"><li>first\nmore</li><li>second</li></ol>"
    );
    let lines = page.run("document.querySelector('#talk .is-model .talk-text p').innerText.split('\\n').length").await;
    assert_eq!(lines, 2, "a line that the model ended stays a line");
    stage.picture(&page, "try-answer").await;
    page.assert_clean().await;
}

#[tokio::test]
async fn hostile_answers_stay_text_and_never_break_the_page() {
    let Some(browser) = Browser::start().await else { return };
    let (stage, maker, _) = shop().await;
    let page = stage.page(&browser, Look::desktop(), Some("budi")).await;
    opened(&stage, &page).await;
    for text in [
        "<img src=x onerror=alert(1)><script>document.title='owned'</script>",
        "```html\n<b>x</b>\n``` after ``` broken\n```\nopen fence\n\n```",
        "`<i>`**<u>**\u{202e}reversed\u{0000} \u{2028}line [link](javascript:alert(1))\n- <b>x</b>\n| <i>y</i> |",
        &"word".repeat(4_000),
        &format!("- {}", "word".repeat(400)),
        &"\n".repeat(3_000),
        &"**".repeat(10_000),
        &"- a\n".repeat(2_000),
        "   ",
    ] {
        maker.next(Answer::text(text));
        ask(&page, "x").await;
        assert!(!page.scrolls_sideways().await, "{:?}", text.chars().take(30).collect::<String>());
    }
    assert_eq!(page.count("#talk img, #talk script, #talk a[href^=javascript], #talk i, #talk u").await, 0);
    assert_ne!(page.title().await, "owned");
    page.assert_clean().await;
}

/// Every refusal has its own repair before "Send it again", and the card at the side is loaded again.
#[tokio::test]
async fn a_refusal_on_try_names_and_links_its_repair() {
    let Some(browser) = Browser::start().await else { return };
    let (stage, maker, _) = shop().await;
    maker.always(Answer::text("Hello."));
    let page = stage.page(&browser, Look::desktop(), Some("budi")).await;
    opened(&stage, &page).await;
    ask(&page, "x").await;
    let last = "#talk > li:last-child .talk-cost";
    let key = page.attribute("#payer", "data-key").await.unwrap();
    for (sql, says, words, href) in [
        ("UPDATE api_keys SET cap = 1000000", "The key Playground has", "Raise its cap", format!("{key}/raise")),
        ("UPDATE api_keys SET cap = 50000000000, state = 'paused'", "", "Open the key", key.clone()),
        (
            "UPDATE api_keys SET state = 'active'; UPDATE wallets SET balance = 0",
            "This account has",
            "Add credit",
            "/app/money".into(),
        ),
    ] {
        for one in sql.split(';') {
            stage.db.sql(one.to_owned()).await;
        }
        say(&page, "x").await;
        page.wait_for(&format!("{last} [data-again]")).await;
        assert!(page.text(last).await.starts_with(says), "{}", page.text(last).await);
        assert_eq!(page.text(&format!("{last} a")).await, words);
        assert_eq!(page.attribute(&format!("{last} a"), "href").await.as_deref(), Some(href.as_str()));
        if words == "Raise its cap" {
            page.wait_for_text("#payer", "Stopped at its cap").await;
        }
        // The console repeats a status that is no 200 as an error.
        page.take_problems().await;
    }
}

/// The conversation of each tab is its own, whatever happens elsewhere, and both are paid by one key.
#[tokio::test]
async fn two_tabs_and_live_events_keep_their_conversations() {
    let Some(browser) = Browser::start().await else { return };
    let (stage, maker, _) = shop().await;
    let one = stage.page(&browser, Look::desktop(), Some("budi")).await;
    let two = one.another(Look::desktop()).await;
    maker.always(Answer::text("An answer."));
    for page in [&one, &two] {
        opened(&stage, page).await;
    }
    for page in [&one, &two] {
        say(page, "x").await;
    }
    for page in [&one, &two] {
        page.wait_for_text("#talk .is-model .talk-cost", "See the request").await;
    }
    assert_eq!(stage.db.one::<i64>("SELECT count(*) FROM api_keys WHERE kind = 'playground'").await, 1);
    let user = blance_common::UserId(stage.db.one("SELECT id FROM users WHERE username = 'budi'").await);
    stage.db.credit(user, blance_money::Micros::rupiah(1_000_000)).await;
    stage
        .db
        .write(move |tx| {
            tx.emit(user, blance_shapes::Live::Resync);
            Ok(())
        })
        .await;
    for page in [&one, &two] {
        page.wait_for_text("#balance", "1.499.").await;
        assert_eq!(page.count("#talk .is-model").await, 1);
        page.assert_clean().await;
    }
}

/// The session ends while a conversation is open: the next message leads to the sign-in page.
#[tokio::test]
async fn a_message_after_the_session_ended_leads_to_the_sign_in_page() {
    let Some(browser) = Browser::start().await else { return };
    let (stage, _maker, _) = shop().await;
    let page = stage.page(&browser, Look::desktop(), Some("budi")).await;
    opened(&stage, &page).await;
    stage.db.sql("UPDATE sessions SET ended_at = created_at + 1, end_reason = 'signed_out'").await;
    say(&page, "x").await;
    page.wait_for_url("/login").await;
}

/// The whole key in the code after one button, also after the page was loaded again.
#[tokio::test]
async fn the_key_is_revealed_where_the_code_is_copied() {
    let Some(browser) = Browser::start().await else { return };
    let (stage, _maker, _) = shop().await;
    // The key is no new one any more, which would stand there by itself.
    stage.db.later(std::time::Duration::from_secs(16 * 60));
    let page = stage.page(&browser, Look::desktop(), Some("budi")).await;
    page.goto(&format!("{}/app/build", stage.url)).await;
    assert!(page.text("#sample").await.contains("api_key=\"YOUR_KEY\""));
    page.click(".code-acts form .button").await;
    page.wait_for_text("#sample", "sk-blc-").await;
    page.reload().await;
    assert!(page.text("#env").await.contains("OPENAI_API_KEY=sk-blc-"), "ten minutes long");
    page.assert_clean().await;
}
