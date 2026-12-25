//! The whole host side on machines that behave like the owner's: Ubuntu with systemd and Docker of its own, the unchanged
//! program, kit, names and addresses, signed releases in a registry, and customers who ask all the time.
//!
//! Only four things are played (`program/`, `tailscale.sh`): the server, the bot, the tunnel with Cloudflare behind it, and
//! Tailscale. `LIVE_KEEP=1` leaves the machine for a look around. Skipped with a message where Docker is missing.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test may stop at the first surprise")]

mod bucket;
mod copy;
mod deploys;
mod images;
mod machine;
mod real;
mod seed;
mod troubles;

use images::Server;
use machine::Machine;

/// A machine, or `None` with a message where none can be made.
fn machine(name: &str, number: u8, server: Server) -> Option<Machine> {
    if let Some(why) = images::missing() {
        assert!(std::env::var("CI").is_err(), "this test must run in CI: {why}");
        eprintln!("SKIPPED: {why}");
        return None;
    }
    if server != Server::Stand && images::finished().is_none() {
        assert!(std::env::var("CI").is_err(), "this test must run in CI: BLANCE_LIVE_PROGRAMS is missing");
        eprintln!("SKIPPED: BLANCE_LIVE_PROGRAMS must name a folder with the finished blance-server and blance-bot");
        return None;
    }
    Some(Machine::new(name, number, server))
}
