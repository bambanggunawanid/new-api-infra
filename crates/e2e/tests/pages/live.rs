//! E34: an open page while the connection, the session or the server goes away.

use std::time::Duration;

use blance_e2e::{Slot, Stack};
use blance_money::Micros;
use blance_testkit::{Look, eventually};

use crate::browser;

/// The page keeps the time of the last word that it heard, and looks every five seconds.
const WITHOUT_A_WORD: Duration = Duration::from_secs(20);

/// Waits until the server has this many customers with a page that listens.
async fn listening(stack: &Stack, slot: Slot, customers: usize) {
    let [_, ops, _] = stack.listeners(slot);
    let client = reqwest::Client::builder().tls_certs_only([]).no_proxy().build().unwrap();
    let wanted = format!("live_streams {customers}");
    let numbers = async || client.get(format!("{ops}/metrics")).send().await.unwrap().text().await.unwrap();
    eventually(Duration::from_secs(20), || async { numbers().await.lines().any(|line| line == wanted) }).await;
}

/// An amount as pages write it: the space in it never breaks.
fn rupiah(amount: i64) -> String {
    blance_money::text::rupiah(Micros::rupiah(amount)).replace(' ', "\u{a0}")
}

async fn add_credit(stack: &Stack, user: blance_common::UserId, amount: i64) {
    stack.db.clock.set(stack.now());
    stack.db.credit(user, Micros::rupiah(amount)).await;
}

#[tokio::test]
async fn e34_a_page_says_that_it_is_paused_and_shows_what_it_missed_when_the_server_is_back() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let page = stack.window(&browser().await, Look::desktop(), &rina).await;
    listening(&stack, Slot::Blue, 1).await;
    // While everything is well the page hears of credit without being loaded again.
    page.run("window.isStillThisPage = true; 0").await;
    add_credit(&stack, rina.buyer.user, 5_000).await;
    page.wait_for_text(".credit", &rupiah(105_000)).await;

    // The server is gone. The clock of the browser goes on by half a minute.
    stack.cut_off();
    stack.kill9(Slot::Blue).await;
    page.run("(() => { const real = Date.now; Date.now = () => real() + 31000; })()").await;
    let paused = || async { page.text("#live-state").await.starts_with("Live updates paused at ") };
    eventually(WITHOUT_A_WORD, paused).await;
    add_credit(&stack, rina.buyer.user, 7_000).await;

    // It comes back by itself: nobody loads the page again, and what happened in between stands there.
    stack.start_again(Slot::Blue).await;
    let whole = rupiah(112_000);
    let is_back = || async { page.text("#live-state").await.is_empty() && page.text(".credit").await.contains(&whole) };
    eventually(Duration::from_secs(60), is_back).await;
    assert_eq!(page.run("window.isStillThisPage").await, true, "the page was never left");
    // And from now on it hears again.
    add_credit(&stack, rina.buyer.user, 1_000).await;
    page.wait_for_text(".credit", &rupiah(113_000)).await;
}

#[tokio::test]
async fn e34_signing_out_in_one_tab_ends_what_stands_in_the_other() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let page = stack.window(&browser().await, Look::desktop(), &rina).await;
    listening(&stack, Slot::Blue, 1).await;
    let other = page.another(Look::desktop()).await;
    other.goto(&format!("{}/app/keys", stack.site)).await;
    other.click("form[action='/logout'] button").await;
    other.wait_for_url("/login").await;
    page.wait_for_url("/login").await;
    // The button Back shows nothing of the account either.
    page.run("window.isLeft = true; setTimeout(() => history.back(), 0); 0").await;
    let is_back = || async { page.run("!window.isLeft && document.readyState === 'complete'").await == true };
    eventually(Duration::from_secs(20), is_back).await;
    page.wait_for_url("/login").await;
    assert!(!page.text("body").await.contains("100.000"));
}

#[tokio::test]
async fn e34_an_open_page_moves_to_the_new_server_in_a_deploy() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let page = stack.window(&browser().await, Look::desktop(), &rina).await;
    listening(&stack, Slot::Blue, 1).await;
    page.run("window.isStillThisPage = true; 0").await;
    let green = stack.second_instance().await;
    stack.switch_to(green).await;
    assert!(stack.stop(Slot::Blue).await.success());
    add_credit(&stack, rina.buyer.user, 9_000).await;
    page.wait_for_text(".credit", &rupiah(109_000)).await;
    assert_eq!(page.text("#live-state").await, "", "nobody was told that anything had stopped");
    assert_eq!(page.run("window.isStillThisPage").await, true);
}
