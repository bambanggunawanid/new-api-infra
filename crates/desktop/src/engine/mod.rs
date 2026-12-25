//! The door between the window and everything outside: network, files, keychain.
//!
//! The window sends [`Command`]s and never waits; the engine answers with [`Event`]s whenever it has something. Both
//! channels are bounded. An engine is anything that owns an [`Inside`]: the demo in [`demo`], or the real one on top of
//! the shared client in [`real`].

mod command;
pub mod demo;
mod event;
mod pace;
pub mod real;

pub use command::{Ask, Command, Meta, NewQuestion};
pub use event::{Event, Start};
pub use pace::{HIDDEN_PAUSE, Joiner, VISIBLE_PAUSE};

use async_channel::{Receiver, Sender, bounded};

/// Commands that may wait. A person cannot fill this; a hanging engine can, and then the window says so.
const COMMANDS: usize = 256;
/// Events that may wait. When it is full the engine waits, and joins more text into the next piece meanwhile.
const EVENTS: usize = 512;

/// The window's side.
#[derive(Clone, Debug)]
pub struct Door {
    pub commands: Sender<Command>,
    pub events: Receiver<Event>,
}

/// The engine's side. When [`Inside::commands`] closes, the window is gone and the engine must finish.
#[derive(Clone, Debug)]
pub struct Inside {
    pub commands: Receiver<Command>,
    pub events: Sender<Event>,
}

/// Both sides of a new door.
pub fn door() -> (Door, Inside) {
    let (commands, inside_commands) = bounded(COMMANDS);
    let (inside_events, events) = bounded(EVENTS);
    (Door { commands, events }, Inside { commands: inside_commands, events: inside_events })
}
