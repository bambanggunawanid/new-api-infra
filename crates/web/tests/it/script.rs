//! What the script adds to these pages, in a real browser: amounts, the find window, pages that stay open, double clicks.

use std::time::Duration;

use blance_money::Micros;
use blance_shapes::Live;
use blance_testkit::{Browser, Look, Page, eventually};
use serde_json::json;

use crate::stage::{Stage, press};

const SOON: Duration = Duration::from_secs(8);

/// Waits until this expression is true on the page.
async fn until(page: &Page, holds: &str) {
    eventually(SOON, || async { page.run(holds).await == true }).await;
}

/// The ids that stand on the page more than once.
const TWINS: &str = "(() => { const all = [...document.querySelectorAll('[id]')].map(e => e.id); \
                     return [...new Set(all.filter((id, n) => all.indexOf(id) !== n))].join(' '); })()";
/// Drawings that refer to a pattern or a figure which is not there.
const MISSING: &str = "[...document.querySelectorAll('use[href], [fill^=\"url(#\"]')].map(e => \
                       (e.getAttribute('href') || e.getAttribute('fill').slice(4, -1)).slice(1)) \
                       .filter(id => !document.getElementById(id)).join(' ')";

#[tokio::test]
async fn par_052_an_amount_is_never_changed_into_another_one() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::open().await;
    stage.customer("budi").await;
    let page = stage.page(&browser, Look::desktop(), Some("budi")).await;
    page.goto(&format!("{}/app/keys/new", stage.url)).await;
    press(&page, ".pick-5").await;
    let value = async || page.run("document.querySelector('#own').value").await;
    // Pasted: `None` is what stands there afterwards when it is not what was pasted.
    for (pasted, stands) in [
        ("150000", "150.000"),
        ("Rp 100.000,00", "100.000,00"),
        ("100000.00", "100.000.00"),
        ("IDR 1,500,000", "1.500.000"),
        ("75k", "75k"),
        ("2 jt", "2 jt"),
        ("150 ribu", "150 ribu"),
        ("1,5 juta", "1,5 juta"),
        ("-5000", "-5000"),
    ] {
        let paste = json!(pasted);
        page.run(&format!(
            "(() => {{ const f = document.querySelector('#own'); f.focus(); f.value = {paste}; \
             f.dispatchEvent(new InputEvent('input', {{ bubbles: true, inputType: 'insertFromPaste' }})); }})()"
        ))
        .await;
        assert_eq!(value().await, stands, "{pasted}");
    }
    // Typed, and one digit taken away again.
    for (typed, stands) in [("1500000", "1.500.000"), ("100.000,00", "100.000,00"), ("1,5 juta", "1,5juta")] {
        page.fill("#own", "").await;
        page.type_text("#own", typed).await;
        assert_eq!(value().await, stands, "{typed}");
    }
    page.fill("#own", "").await;
    page.type_text("#own", "1500").await;
    page.press("Backspace").await;
    assert_eq!(value().await, "150");

    // The server asks what somebody means by words, and makes no key.
    page.fill("#name", "staging").await;
    page.fill("#own", "150 ribu").await;
    press(&page, ".new-key .actions button").await;
    page.wait_for("#own-error").await;
    assert_eq!(stage.db.one::<i64>("SELECT count(*) FROM api_keys").await, 0);
    page.fill("#own", "Rp 100.000,00").await;
    press(&page, ".new-key .actions button").await;
    page.wait_for_text(".flash", "It may spend Rp\u{a0}100.000.").await;
}

#[tokio::test]
async fn par_051_the_sentence_about_a_new_key_follows_the_form() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::open().await;
    stage.customer("budi").await;
    let provider = stage.db.provider("Example", "https://ai.example.com", "secret").await;
    stage.db.model("example-large", provider).await;
    let page = stage.page(&browser, Look::desktop(), Some("budi")).await;
    page.goto(&format!("{}/app/keys/new", stage.url)).await;
    let says = async || {
        let text = page.run("document.querySelector('.new-promise').innerText").await;
        text.as_str().unwrap().replace('\u{a0}', " ").split_whitespace().collect::<Vec<_>>().join(" ")
    };
    assert_eq!(says().await, "It may spend Rp 100.000, then it stops.");
    page.choose("#period", "day").await;
    assert_eq!(says().await, "It may spend Rp 100.000 a day. It starts again at 00:00 WIB.");
    press(&page, ".new-key .pick-5").await;
    page.fill("#own", "75000").await;
    page.wait_for("#own-picture svg").await;
    page.wait_for_text("#own-picture", "Rp\u{a0}75.000").await;
    assert_eq!(page.run(MISSING).await, "");
    press(&page, "details.more summary").await;
    press(&page, "[name=models_are][value=some]").await;
    press(&page, "[name=models][value=example-large]").await;
    page.run("(() => { const f = document.querySelector('#expires'); f.value = '2027-01-31'; f.dispatchEvent(new InputEvent('input', { bubbles: true })); })()").await;
    assert_eq!(
        says().await,
        "It may spend Rp 75.000 a day. It starts again at 00:00 WIB. It answers only for the models that are ticked. It ends with the last day that is set."
    );
    stage.picture(&page, "key-new-own").await;
    page.assert_clean().await;
}

#[tokio::test]
async fn the_find_window_brings_the_tiles_of_its_keys_and_works_with_the_keyboard() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::with_sample().await;
    let page = stage.page(&browser, Look::desktop(), Some("rina")).await;
    page.goto(&format!("{}/app", stage.url)).await;
    page.press("/").await;
    page.wait_for("dialog[open] .find-form").await;
    page.type_text("dialog .find-form [name=q]", "a").await;
    until(&page, "document.querySelectorAll('dialog #found svg').length > 5").await;
    assert_eq!((page.run(MISSING).await, page.run(TWINS).await), (json!(""), json!("")));
    stage.picture(&page, "find-window").await;
    page.look(&Look::desktop()).await;
    page.fill("dialog .find-form [name=q]", "pause staging").await;
    page.wait_for_text("#found .is-first", "Pause staging").await;
    page.press("Enter").await;
    page.wait_for_url("/pause").await;
    page.wait_for_text("h1", "Pause staging?").await;
    assert_eq!(stage.db.one::<String>("SELECT state FROM api_keys WHERE name = 'staging'").await, "active");
}

#[tokio::test]
async fn a_page_that_stays_open_does_not_grow() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::with_sample().await;
    let user = stage.sample.as_ref().unwrap().rina.user;
    let first = stage.page(&browser, Look::desktop(), Some("rina")).await;
    let listeners = || stage.db.store.live().listeners();
    for path in ["/app", "/app/keys", "/app/requests?days=30"] {
        // A tab for each, so that the stream that is open is the one of this page.
        eventually(SOON, || async { listeners() == 0 }).await;
        let page = first.another(Look::desktop()).await;
        page.goto(&format!("{}{path}", stage.url)).await;
        eventually(SOON, || async { listeners() == 1 }).await;
        let size = "document.querySelectorAll('*').length";
        let before = page.run(size).await.as_i64().unwrap();
        for _ in 0..5 {
            page.run("document.querySelector('main').firstElementChild.dataset.old = 'yes'").await;
            stage.db.store.live().emit(user, Live::Resync);
            until(&page, "!document.querySelector('[data-old]')").await;
        }
        assert_eq!((page.run(TWINS).await, page.run(MISSING).await), (json!(""), json!("")), "{path}");
        let after = page.run(size).await.as_i64().unwrap();
        assert!((after - before).abs() < 20, "{path}: {before} elements, then {after}");
        page.close().await;
    }
}

#[tokio::test]
async fn the_open_page_of_a_key_that_is_deleted_elsewhere_goes_to_the_list() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::open().await;
    let budi = stage.customer("budi").await;
    stage.db.credit(budi.user, Micros::rupiah(50_000)).await;
    let key = stage.db.key(&budi).await;
    let page = stage.page(&browser, Look::desktop(), Some("budi")).await;
    let address = format!("/app/keys/{}", key.id);
    page.goto(&format!("{}{address}", stage.url)).await;
    eventually(SOON, || async { stage.db.store.live().listeners() >= 1 }).await;
    let mut other = stage.agent_of("budi").await;
    other.get(&format!("{address}/delete")).await;
    assert_eq!(other.send(&format!("{address}/delete"), &[]).await.status, 303);
    page.wait_for_text(".flash", "my-app is deleted.").await;
    assert!(page.url().await.ends_with("/app/keys"), "{}", page.url().await);
    page.assert_clean().await;
}

#[tokio::test]
async fn a_double_click_shows_the_answer_of_the_first_click() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::open().await;
    let budi = stage.customer("budi").await;
    let page = stage.page(&browser, Look::desktop(), Some("budi")).await;
    for pause in [5, 30, 60] {
        let key = stage.db.key(&budi).await;
        let address = format!("{}/app/keys/{}", stage.url, key.id);
        let twice = |button: &str| {
            format!(
                "(() => {{ const b = document.querySelector('{button}'); b.click(); setTimeout(() => b.click(), {pause}); }})()"
            )
        };
        page.goto(&format!("{address}/edit")).await;
        page.fill("#name", &format!("renamed-{pause}")).await;
        page.run(&twice(".new-key .actions button")).await;
        page.wait_for_text("h1", &format!("renamed-{pause}")).await;
        assert_eq!(page.text(".flash").await, "The changes are saved.", "{pause} ms");
        page.goto(&format!("{address}/delete")).await;
        page.run(&twice(".question .is-danger")).await;
        page.wait_for_text(".flash", "is deleted.").await;
    }
}

#[tokio::test]
async fn names_of_fifty_letters_without_a_break_fit_every_size() {
    let Some(browser) = Browser::start().await else { return };
    let stage = Stage::with_sample().await;
    stage.rich().await;
    let page = stage.page(&browser, Look::desktop(), Some("rich")).await;
    let key: String = stage.db.one("SELECT public_id FROM api_keys WHERE name LIKE 'WWW%'").await;
    for path in [
        "/app/requests?state=failed".to_owned(),
        "/app/keys".to_owned(),
        format!("/app/keys/{key}"),
        format!("/app/keys/{key}/raise"),
        format!("/app/requests?key={key}&days=30"),
        "/app/find?q=W".to_owned(),
    ] {
        stage.glance(&page, &path, 200).await;
    }
}
