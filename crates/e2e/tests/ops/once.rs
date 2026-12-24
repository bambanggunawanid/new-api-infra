//! 30-accounts.md 16, "Once": every form of the console carries `_once`, and a finger that presses twice does a thing once.

use blance_common::random_base62;
use blance_e2e::{ACTIONS, Desk, Got, Stack};

use crate::sending::{changes, fill, is_done, with};

/// Everything that money and rights hang on, with the ids that were given out: a second row is a second change.
const HOUSE: &str = "SELECT (SELECT coalesce(max(id), 0) || ' ' || coalesce(sum(amount), 0) FROM ledger) || ' '
    || (SELECT count(*) FROM users) || ' ' || (SELECT count(*) FROM topup_codes) || ' ' || (SELECT count(*) FROM operators) || ' '
    || (SELECT count(*) FROM providers) || ' ' || (SELECT count(*) FROM provider_keys) || ' ' || (SELECT count(*) FROM models) || ' '
    || (SELECT count(*) FROM prices) || ' ' || (SELECT count(*) FROM routes) || ' ' || (SELECT count(*) FROM switches) || ' '
    || (SELECT count(*) FROM privacy_requests)";

async fn part(number: usize) {
    let stack = Stack::start().await;
    let mut ayu = stack.desk("ayu").await;
    let mut wrong = Vec::new();
    for action in ACTIONS.iter().skip(number).step_by(4) {
        let scene = stack.scene(action).await;
        let form = fill(&mut ayu, &scene).await.unwrap_or_else(|got| panic!("{}: {}", action.path, got.words()));
        let code = if action.needs_code { ayu.code().await } else { String::new() };
        let body = with(&form, &random_base62(22), &code);
        let before = changes(&stack).await;
        let send = |desk: &Desk<'_>| {
            let (mut visitor, body, to) = (desk.visitor.clone(), body.clone(), scene.to().to_owned());
            async move { visitor.post(&to, &body).await }
        };
        // Two at the same moment, and one more when both have their answer.
        let (first, second) = tokio::join!(send(&ayu), send(&ayu));
        let (between, house) = (changes(&stack).await, stack.db.one::<String>(HOUSE).await);
        let third = send(&ayu).await;
        let all: [&Got; 3] = [&first, &second, &third];
        let said: Vec<u16> = all.iter().map(|got| got.status).collect();
        // Two comparisons at once get in each other's way, and say so.
        let is_done_once = all[..2].iter().any(|got| is_done(got)) || action.path == "/money/compare";
        if !is_done_once || said.iter().any(|status| *status >= 500) {
            wrong.push(format!("{} answers {said:?}: {}", action.path, first.text("main")));
        }
        let alone = lines_of(action.path);
        let at_the_end = changes(&stack).await;
        if at_the_end - before > alone || (alone < 3 && at_the_end != between) {
            wrong.push(format!("{} was done more than once: {} lines, {said:?}", action.path, between - before));
        }
        if stack.db.one::<String>(HOUSE).await != house {
            wrong.push(format!("{} was done again by the third press, {said:?}", action.path));
        }
    }
    stack.db.is_sound().await;
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// How many lines the presses may write into the log at most.
fn lines_of(path: &str) -> i64 {
    match path {
        // A model and its way.
        "/service/providers/{provider}/offers" => 2,
        // Says how something has to be, and it is so after every press: the comparison reads only, the stop is one row, and
        // the paper was compared.
        "/money/compare" | "/service/switches/new?scope=customer_provider" | "/service/health/confirm-copy" => 3,
        _ => 1,
    }
}

#[tokio::test]
async fn accounts_16_a_form_that_is_pressed_twice_does_a_thing_once_1() {
    part(0).await;
}

#[tokio::test]
async fn accounts_16_a_form_that_is_pressed_twice_does_a_thing_once_2() {
    part(1).await;
}

#[tokio::test]
async fn accounts_16_a_form_that_is_pressed_twice_does_a_thing_once_3() {
    part(2).await;
}

#[tokio::test]
async fn accounts_16_a_form_that_is_pressed_twice_does_a_thing_once_4() {
    part(3).await;
}
