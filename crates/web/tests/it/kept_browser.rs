//! What a browser has to do with these pages, whoever sits in front of it: with a thumb, a keyboard, a screen reader.

use std::time::Duration;

use blance_testkit::{Answer, Browser, Look, Page, eventually};
use serde_json::json;

use crate::stage::{Stage, press};

/// The clock of a test stands still, so the last requests of the sample are news for a page that opens: it would load itself
/// again and take the focus away.
fn quiet(stage: &Stage) {
    stage.db.later(Duration::from_secs(5));
}

/// PAR-009: on a phone the five places lie at the foot, each as wide as a thumb, and nothing hides behind a menu.
#[tokio::test]
async fn par_009_a_phone_has_its_five_places_at_the_foot_of_the_screen() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::with_sample().await;
    let page = stage.page(&browser, Look::phone(), Some("rina")).await;
    let foot = "[...document.querySelectorAll('.top .places a')].map(a => { const b = a.getBoundingClientRect(); \
                return [a.firstChild.textContent.trim(), b.height >= 44 && b.width >= 60, innerHeight - b.bottom < 1]; })";
    let all = json!(["Home", "Keys", "Requests", "Money", "Build"].map(|name| (name, true, true)));
    for path in ["/app", "/app/keys", "/app/account"] {
        page.goto(&format!("{}{path}", stage.url)).await;
        // The end of the page too: the bar stays where it is.
        assert_eq!(page.run(foot).await, all, "{path}");
        page.run("scrollTo(0, 1e6)").await;
        assert_eq!(page.run(foot).await, all, "{path}");
        let shown = "[...document.querySelectorAll('.foot a, .foot button')].filter(a => a.checkVisibility()).length";
        assert!(page.run(shown).await.as_i64().unwrap() >= 4, "Docs, Support, Account and Sign out");
        assert_eq!(page.count("[aria-haspopup], [role=menu]").await, 0, "no menu (PAR-108)");
    }
    page.look(&Look::desktop()).await;
    page.goto(&format!("{}/app", stage.url)).await;
    assert!(page.run("document.querySelector('.places').getBoundingClientRect().top < 5").await == true);
}

/// PAR-010: the first press of Tab is the way past the menu.
#[tokio::test]
async fn par_010_the_first_stop_of_the_keyboard_skips_to_the_content() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::with_sample().await;
    let page = stage.page(&browser, Look::desktop(), Some("rina")).await;
    page.goto(&format!("{}/app/keys", stage.url)).await;
    assert_eq!(page.title().await, "Keys · BlanceAI");
    page.press("Tab").await;
    assert_eq!(page.run("document.activeElement.innerText").await, "Skip to content");
    assert!(page.run("document.activeElement.getBoundingClientRect().height > 30").await == true, "it is seen");
    // PAR-110: what has the focus has a ring.
    let ring = "(s => s.outlineStyle + ' ' + s.outlineWidth)(getComputedStyle(document.activeElement))";
    page.press("Enter").await;
    assert_eq!(page.run("document.activeElement.id").await, "main");
    page.press("Tab").await;
    assert!(page.run("document.activeElement.closest('main') !== null").await == true, "the menu is behind");
    assert_eq!(page.run(ring).await, "solid 3px");
}

/// PAR-020
#[tokio::test]
async fn par_020_a_password_can_be_looked_at_while_it_is_typed() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::open().await;
    let page = stage.page(&browser, Look::phone(), None).await;
    for (path, complete) in [("/login", "current-password"), ("/signup", "new-password")] {
        page.goto(&format!("{}{path}", stage.url)).await;
        assert_eq!(page.attribute("#password", "autocomplete").await.as_deref(), Some(complete));
        page.fill("#password", "kopi susu").await;
        for (type_, word) in [("password", "Show"), ("text", "Hide"), ("password", "Show")] {
            assert_eq!(page.attribute("#password", "type").await.as_deref(), Some(type_), "{path}");
            assert_eq!(page.text("[data-show=password]").await, word);
            press(&page, "[data-show=password]").await;
        }
        assert_eq!(page.run("document.getElementById('password').value").await, "kopi susu");
    }
}

/// PAR-039: the floor of Home is one stop, and the arrows go from day to day. The table says the same.
#[tokio::test]
async fn par_039_the_floor_answers_the_arrow_keys_with_what_a_day_spent() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::with_sample().await;
    quiet(&stage);
    let page = stage.page(&browser, Look::desktop(), Some("rina")).await;
    page.goto(&format!("{}/app", stage.url)).await;
    let before = page.text("#floor-says").await;
    page.run("document.querySelector('.hero-floor[data-floor]').focus()").await;
    page.press("ArrowLeft").await;
    page.wait_for_text("#floor-says", "Wed\u{a0}23: ").await;
    let today = page.text("#floor-says").await.replace('\u{a0}', " ");
    assert!(today.contains("production-backend Rp "), "{today}");
    page.press("ArrowLeft").await;
    page.wait_for_text("#floor-says", "Tue\u{a0}22: ").await;
    assert_eq!(page.attribute("#floor-says", "aria-live").await.as_deref(), Some("polite"));
    page.press("Tab").await;
    page.wait_for_text("#floor-says", &before[..20]).await;
    page.click("[data-table]").await;
    page.wait_for("#table:not([hidden]) tbody tr").await;
    assert_eq!(page.text("[data-table]").await, "Hide the table");
    page.assert_clean().await;
}

/// PAR-100: what was written until somebody stopped stays, with its cost and the way to its receipt.
#[tokio::test]
async fn par_100_an_answer_that_is_stopped_half_way_keeps_its_text_and_says_what_it_cost() {
    let Some(browser) = Browser::start().await else { return };
    let (stage, maker, _) = crate::trying::shop().await;
    let page = stage.page(&browser, Look::desktop(), Some("budi")).await;
    page.goto(&format!("{}/app/build/try", stage.url)).await;
    page.wait_for("#try:not([hidden])").await;
    maker.always(Answer::long(4_000).gap(Duration::from_millis(30)));
    page.fill("#ask", "Write a story").await;
    page.press("Enter").await;
    eventually(Duration::from_secs(8), || async {
        page.count("#talk .is-model").await == 1 && page.text("#talk .is-model .talk-text").await.len() > 20
    })
    .await;
    page.click("#send").await;
    page.wait_for("#talk .is-model .talk-cost a").await;
    let cost = page.text("#talk .is-model .talk-cost").await;
    assert!(cost.contains("Stopped"), "{cost}");
    let link = page.attribute("#talk .is-model .talk-cost a", "href").await.unwrap();
    assert!(link.starts_with("/app/requests/req_"), "{link}");
    let id = link.rsplit('/').next().unwrap();
    let paid = format!("SELECT count(*) FROM requests WHERE public_id = '{id}' AND cost > 0 AND state <> 'running'");
    eventually(Duration::from_secs(8), || async { stage.db.one::<i64>(paid.clone()).await == 1 }).await;
    assert!(page.text("#talk .is-model .talk-text").await.len() > 20);
}

/// PAR-107: a question opens in a window over the page. The way back has the focus, Esc closes it, and the focus returns.
#[tokio::test]
async fn par_107_a_question_holds_the_focus_and_gives_it_back() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::with_sample().await;
    quiet(&stage);
    let page = stage.page(&browser, Look::desktop(), Some("rina")).await;
    let batch = stage.sample.as_ref().unwrap().batch.id;
    let at = "document.activeElement.innerText.trim()";
    for look in [Look::desktop(), Look::phone()] {
        page.look(&look).await;
        page.goto(&format!("{}/app/keys/{batch}", stage.url)).await;
        page.run("document.querySelector('.key-delete a').focus()").await;
        page.press("Enter").await;
        page.wait_for("dialog[open] .question").await;
        assert_eq!(page.run(at).await, "Keep it");
        // The page behind cannot be reached.
        for _ in 0..4 {
            page.press("Tab").await;
            let inside = "document.activeElement === document.body || !!document.activeElement.closest('dialog')";
            assert!(page.run(inside).await == true, "the focus left the question");
        }
        page.press("Escape").await;
        page.wait_until_gone("dialog[open]").await;
        assert_eq!(page.run(at).await, "Delete this key");
        page.click(".key-delete a").await;
        page.wait_for("dialog[open] .question").await;
        page.click("dialog [data-close]").await;
        page.wait_until_gone("dialog[open]").await;
    }
    assert_eq!(stage.db.one::<i64>("SELECT count(*) FROM api_keys WHERE state = 'deleted'").await, 0);
}

/// What is too small for a thumb, or makes a phone enlarge the page. Links inside a sentence are as high as their line.
const SMALL: &str = "(() => { const out = []; \
    for (const e of document.querySelectorAll('button, summary, .button, .places a, select, textarea, .foot a, .actions > a, \
         input:not([type=hidden]):not([type=radio]):not([type=checkbox])')) { \
      if (!e.checkVisibility() || e.closest('.for-readers')) continue; \
      const box = (e.matches('input') && e.closest('.input-group, .amount') || e).getBoundingClientRect(); \
      if (box.height < 43.5) out.push(e.tagName + '.' + e.className + ' ' + (e.innerText || e.name) + ': ' + Math.round(box.height)); \
      if (e.matches('input, select, textarea') && parseFloat(getComputedStyle(e).fontSize) < 16) out.push(e.name + ' has small letters'); \
    } return out; })()";

/// PAR-109
#[tokio::test]
async fn par_109_everything_that_is_pressed_on_a_phone_is_as_high_as_a_thumb() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::with_sample().await;
    let batch = stage.sample.as_ref().unwrap().batch.id;
    let page = stage.page(&browser, Look::phone(), Some("rina")).await;
    let mut small = Vec::new();
    for path in [
        "/app".to_owned(),
        "/app/keys".to_owned(),
        "/app/keys/new".to_owned(),
        format!("/app/keys/{batch}"),
        format!("/app/keys/{batch}/raise"),
        "/app/requests".to_owned(),
        "/app/requests?state=failed".to_owned(),
        "/app/money".to_owned(),
        "/app/build".to_owned(),
        "/app/build/prices".to_owned(),
        "/app/build/try".to_owned(),
        "/app/account".to_owned(),
    ] {
        page.goto(&format!("{}{path}", stage.url)).await;
        let found = page.run(SMALL).await;
        small.extend(found.as_array().unwrap().iter().map(|one| format!("{path}: {}", one.as_str().unwrap())));
        for width in [320, 920, 1_600] {
            page.look(&Look { phone: width < 700, ..Look::size(width, 860) }).await;
            if page.scrolls_sideways().await {
                small.push(format!("{path} scrolls sideways at {width}"));
            }
        }
        page.look(&Look::phone()).await;
    }
    let outside = stage.page(&browser, Look::phone(), None).await;
    for path in ["/login", "/signup"] {
        outside.goto(&format!("{}{path}", stage.url)).await;
        let found = outside.run(SMALL).await;
        small.extend(found.as_array().unwrap().iter().map(|one| format!("{path}: {}", one.as_str().unwrap())));
    }
    assert_eq!(small, Vec::<String>::new());
}

/// PAR-110: nothing moves for somebody who asked for that, and no state is only a colour.
#[tokio::test]
async fn par_110_less_motion_is_no_motion_and_every_state_has_a_shape_and_a_word() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::with_sample().await;
    let page = stage.page(&browser, Look::desktop(), Some("rina")).await;
    let moves = "document.getAnimations().filter(a => a.playState === 'running').length";
    page.goto(&format!("{}/app", stage.url)).await;
    eventually(Duration::from_secs(5), || async { page.run(moves).await.as_i64().unwrap() > 0 }).await;
    page.look(&Look::desktop().less_motion()).await;
    page.goto(&format!("{}/app", stage.url)).await;
    page.run("document.fonts.ready.then(() => 1)").await;
    assert_eq!(page.run(moves).await, 0);
    // In the table of hours a failed request stands in brackets, which the line below it explains.
    let bare = "[...document.querySelectorAll('.state')].filter(s => !/^\\(/.test(s.textContent) && \
                (!s.querySelector('svg') || !s.parentElement.textContent.trim())).map(s => s.outerHTML)";
    let mut seen = 0;
    for path in ["/app", "/app/keys?key=", "/app/requests?state=failed", "/app/money", "/app/build"] {
        page.goto(&format!("{}{path}", stage.url)).await;
        assert_eq!(page.run(bare).await, json!([]), "{path}");
        seen += page.count(".state").await;
    }
    assert!(seen > 20, "{seen}");
}

/// Amounts of which a part is not to be seen.
const CUT: &str = "(() => { const out = []; const texts = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT); \
    while (texts.nextNode()) { const text = texts.currentNode, own = text.parentElement; \
      if (!/Rp|\\d\\.\\d{3}/.test(text.textContent) || !own.checkVisibility() || own.closest('.for-readers, svg, script, option, [hidden]')) continue; \
      const range = document.createRange(); range.selectNodeContents(text); const box = range.getBoundingClientRect(); \
      if (!box.width) continue; \
      for (let e = own; e && e !== document.body; e = e.parentElement) { const s = getComputedStyle(e); if (s.overflowX === 'visible') continue; \
        if (s.overflowX === 'auto' || s.overflowX === 'scroll') break; const b = e.getBoundingClientRect(); \
        if (box.right > b.right + 1 || box.left < b.left - 1) { out.push(e.className + ': ' + text.textContent.trim()); break; } } \
      if (box.right > innerWidth + 1) out.push('beside the page: ' + text.textContent.trim()); \
    } return out; })()";

/// PAR-111: a long name goes on in the next line or is whole in its title; an amount is never cut.
#[tokio::test]
async fn par_111_the_largest_amounts_are_whole_beside_the_longest_names() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::with_sample().await;
    stage.rich().await;
    let page = stage.page(&browser, Look::desktop(), Some("rich")).await;
    let key: String = stage.db.one("SELECT public_id FROM api_keys WHERE name LIKE 'WWW%'").await;
    let mut cut = Vec::new();
    for path in [
        "/app".to_owned(),
        "/app/keys?key=".to_owned(),
        format!("/app/keys/{key}"),
        "/app/requests".to_owned(),
        "/app/money".to_owned(),
    ] {
        for look in
            [Look { phone: true, ..Look::size(320, 700) }, Look::phone(), Look::size(768, 1_024), Look::desktop()]
        {
            page.look(&look).await;
            page.goto(&format!("{}{path}", stage.url)).await;
            let found = page.run(CUT).await;
            cut.extend(
                found.as_array().unwrap().iter().map(|one| format!("{path} {}: {}", look.width, one.as_str().unwrap())),
            );
        }
    }
    assert_eq!(cut, Vec::<String>::new());
    page.goto(&format!("{}/app/keys/{key}", stage.url)).await;
    let name = "(h => h.scrollWidth <= h.clientWidth + 1 && h.textContent.trim().length)(document.querySelector('h1'))";
    assert_eq!(page.run(name).await, 50, "the name is whole on its own page");
}

/// PAR-112
#[tokio::test]
async fn par_112_a_copy_button_says_whether_it_copied() {
    async fn try_it(page: &Page, says: &str) {
        press(page, "[data-copy]").await;
        page.wait_for_text("[data-copy]", says).await;
        assert_eq!(page.run("document.getElementById('said').textContent").await, says, "read aloud too");
        assert_eq!(page.attribute("#said", "role").await.as_deref(), Some("status"));
        page.wait_for_text("[data-copy]", "Copy the ID").await;
    }
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::with_sample().await;
    let page = stage.page(&browser, Look::desktop(), Some("rina")).await;
    page.goto(&format!("{}/app/build/prices", stage.url)).await;
    let clipboard = |act: &str| {
        format!(
            "Object.defineProperty(navigator, 'clipboard', {{ configurable: true, value: {{ writeText: {act} }} }}); 0"
        )
    };
    page.run(&clipboard("async text => { window.copied = text; }")).await;
    try_it(&page, "Copied").await;
    let first = page.attribute("[data-copy]", "data-copy").await.unwrap();
    assert_eq!(page.run("window.copied").await.as_str(), Some(first.as_str()));
    page.run(&clipboard("async () => { throw new Error('not allowed'); }")).await;
    try_it(&page, "Copy failed").await;
}

/// PAR-010, PAR-107: when the page loads itself again, because something changed elsewhere, the keyboard stays where it was.
#[tokio::test]
async fn par_107_the_focus_stays_when_the_page_loads_itself_again() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::with_sample().await;
    quiet(&stage);
    let page = stage.page(&browser, Look::desktop(), Some("rina")).await;
    let sample = stage.sample.as_ref().unwrap();
    // A key that is paused somewhere else is news for every open page.
    let act = async |key: blance_common::Id<blance_common::Key>, what: &str| {
        let mut other = stage.agent_of("rina").await;
        let address = format!("/app/keys/{key}");
        other.get(&address).await;
        assert_eq!(other.send(&format!("{address}/{what}"), &[]).await.status, 303);
    };
    let mark = "document.querySelector('main').firstElementChild.dataset.old = 'yes'; 0";
    let is_new = "!document.querySelector('main [data-old]')";

    page.goto(&format!("{}/app", stage.url)).await;
    page.run("document.getElementById('floor').focus()").await;
    page.press("ArrowLeft").await;
    page.run(mark).await;
    act(sample.staging.id, "pause").await;
    eventually(Duration::from_secs(8), || async { page.run(is_new).await == true }).await;
    eventually(Duration::from_secs(4), || async { page.run("document.activeElement.id").await == "floor" }).await;

    // Behind an open question the page may come again too. Its link takes the focus back.
    page.goto(&format!("{}/app/keys/{}", stage.url, sample.batch.id)).await;
    page.run("document.querySelector('.key-delete a').focus()").await;
    page.press("Enter").await;
    page.wait_for("dialog[open] .question").await;
    page.run(mark).await;
    act(sample.staging.id, "resume").await;
    eventually(Duration::from_secs(8), || async { page.run(is_new).await == true }).await;
    page.press("Escape").await;
    page.wait_until_gone("dialog[open]").await;
    let at = "document.activeElement.innerText.trim()";
    eventually(Duration::from_secs(4), || async { page.run(at).await == "Delete this key" }).await;
}
