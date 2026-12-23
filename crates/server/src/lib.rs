//! The server program: one process with everything in it, and the commands that work on its database.
//!
//! ```text
//! settings   core.env and the variables of Compose, every problem at once
//! house      one handle of every crate, made from the settings and the open database
//! doors      three listeners: customers (website and API), operators, the bot; who may knock, and on which host
//! jobs       regular work; most of it only on the server that holds the lease `active`
//! serve      from the first line of the settings to the last settlement
//! probe      what the container's own checks ask the running server
//! commands   everything a person or `blancectl` does on the machine (80-server.md 2 and 7)
//! log, metrics, memory, panics   how the program is watched
//! ```
//!
//! No crate below knows another one's routes. Here they meet, and only here a port is opened.

pub mod commands;
pub mod doors;
mod house;
mod jobs;
mod journal;
mod log;
mod memory;
mod numbers;
pub mod probe;
mod serve;
pub mod settings;
#[cfg(feature = "testing")]
mod testing;

pub use house::House;
pub use jobs::Runner;
pub use serve::{Running, serve};
