//! The pages of the finished server in a real browser (50-web.md): E33 looks at every address in every size, theme and
//! amount of data; E34 loses the connection, the session and the server under an open page; E02 walks without a script.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test ends with the reason")]

mod answers;
mod console;
mod errors;
mod live;
mod matrix;
mod operators;
mod person;
mod signing_in;
mod website;
mod weight;
mod without;

use blance_testkit::Browser;

pub async fn browser() -> Browser {
    Browser::start().await.expect("these tests need Chromium: set CHROMIUM to its path")
}
