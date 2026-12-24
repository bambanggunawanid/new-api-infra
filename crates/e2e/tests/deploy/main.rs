//! E40 to E43 and E27: the real image, nginx, Docker and `blancectl` on machines that behave like the owner's.
//!
//! A machine is a container with Ubuntu, systemd and a Docker of its own (`crates/ctl/tests/live/machine.rs`), so nothing of
//! it touches this computer. Around it this process plays the customers, their browser, the mail service, Telegram and the
//! payment provider. `cargo xtask live` builds what is needed and runs them; `LIVE_KEEP=1` leaves a machine for a look around.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test may stop at the first surprise")]

use std::sync::LazyLock;

use tokio::runtime::{EnterGuard, Runtime};

#[path = "../../../ctl/tests/live/images.rs"]
#[expect(dead_code, reason = "the tests of blancectl use the rest")]
mod images;
#[path = "../../../ctl/tests/live/machine.rs"]
#[expect(dead_code, reason = "the tests of blancectl use the rest")]
mod machine;

mod bad;
mod burnt;
mod doors;
mod life;
mod seed;
mod switch;
mod town;

/// What everybody around the machines runs on.
static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| Runtime::new().unwrap());

/// `None`, with a message, where no machine can be started. In CI that ends the test.
fn ready() -> Option<EnterGuard<'static>> {
    let why = images::missing()
        .or_else(|| images::finished().is_none().then(|| "the programs are missing: run cargo xtask live".to_owned()));
    if let Some(why) = why {
        assert!(std::env::var("CI").is_err(), "this test must run in CI: {why}");
        eprintln!("SKIPPED: {why}");
        return None;
    }
    Some(RUNTIME.enter())
}
