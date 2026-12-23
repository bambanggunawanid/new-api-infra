//! What the finished server does not have yet. Every crate that brings its routes makes one line here fail: then the line
//! goes, and the tests of that door take its place.
#![allow(clippy::unwrap_used, clippy::expect_used, reason = "a test ends with the reason")]

use blance_e2e::Stack;

#[tokio::test]
async fn the_two_consoles_are_still_missing() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let mut visitor = stack.visitor();
    visitor.sign_in(&rina).await;
    let then = "remove this line and the #[ignore] of the tests that needed it";
    assert_eq!(visitor.get("/app").await.status, 404, "the console of the customers has arrived: {then}");
    let console = stack.ops_visitor().get("/login").await.status;
    assert_eq!(console, 404, "the operators' console is served by House::console now: {then}");
}
