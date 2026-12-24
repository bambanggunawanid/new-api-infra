//! 30-accounts.md 12: every form does exactly what stood on its page, or answers "changed meanwhile". Two owners open the
//! same form; one is faster.

use blance_e2e::{ACTIONS, Stack};

use crate::sending::{changes, fill, is_done, press};

/// What two people may well do one after the other: the page names everything it does, and the second time does exactly that
/// again. An amount is the one that stands on the button, a new thing is another one.
const AGAIN: &[&str] = &[
    "/customers/{customer}/add",
    "/customers/{customer}/take",
    "/customers/{customer}/export",
    "/money/compare",
    "/money/codes/new",
    "/service/providers/{provider}/keys/new",
    "/service/switches/new?scope=customer_provider",
    "/service/health/confirm-copy",
    "/operators/invite",
];

async fn part(number: usize) {
    let stack = Stack::start().await;
    let (mut ayu, mut bima) = (stack.desk("ayu").await, stack.desk("bima").await);
    let mut wrong = Vec::new();
    for action in ACTIONS.iter().skip(number).step_by(4) {
        let scene = stack.scene(action).await;
        let slow = fill(&mut ayu, &scene).await.unwrap_or_else(|got| panic!("{}: {}", action.path, got.words()));
        let (before, had) = (changes(&stack).await, stack.db.one::<i64>("SELECT sum(balance) FROM wallets").await);

        // A form that does not say what it was made from does nothing.
        let bare: Vec<(String, String)> =
            url::form_urlencoded::parse(slow.as_bytes()).into_owned().filter(|(name, _)| name != "shown").collect();
        let bare = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(bare).finish();
        let got = press(&mut ayu, &scene, &bare, true).await;
        if got.status != 409 || changes(&stack).await != before {
            wrong.push(format!("{} without its origin: {} {}", action.path, got.status, got.text(".error, .flash")));
        }

        let fast = fill(&mut bima, &scene).await.unwrap_or_else(|got| panic!("{}: {}", action.path, got.words()));
        let got = press(&mut bima, &scene, &fast, action.needs_code).await;
        assert!(is_done(&got), "{}: {} {}", action.path, got.status, got.words());
        stack.settled().await;
        let (between, money) = (changes(&stack).await, stack.db.one::<i64>("SELECT sum(balance) FROM wallets").await);

        let got = press(&mut ayu, &scene, &slow, true).await;
        let (after, left) = (changes(&stack).await, stack.db.one::<i64>("SELECT sum(balance) FROM wallets").await);
        let is_stopped = (400..500).contains(&got.status) && after == between && left == money;
        if AGAIN.contains(&action.path) {
            // Exactly what stood on the page, no more: as many lines and as much money as the first time.
            let (first, second) = ((between - before, money - had), (after - between, left - money));
            if !is_done(&got) || first != second {
                wrong.push(format!("{} again: {first:?} and then {second:?}, {}", action.path, got.status));
            }
        } else if !is_stopped {
            wrong.push(format!("{} a second time: {} {}", action.path, got.status, got.header("location")));
        }
    }
    stack.db.is_sound().await;
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[tokio::test]
async fn accounts_12_a_form_does_what_it_showed_or_says_that_something_has_changed_1() {
    part(0).await;
}

#[tokio::test]
async fn accounts_12_a_form_does_what_it_showed_or_says_that_something_has_changed_2() {
    part(1).await;
}

#[tokio::test]
async fn accounts_12_a_form_does_what_it_showed_or_says_that_something_has_changed_3() {
    part(2).await;
}

#[tokio::test]
async fn accounts_12_a_form_does_what_it_showed_or_says_that_something_has_changed_4() {
    part(3).await;
}
