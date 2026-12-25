//! What the command line, the desktop app and the bot share: finding the server, signing in, the account API, model
//! requests, live events, conversations on this computer, settings, updates and the set-up of coding tools.
//!
//! Three rules hold everywhere. A sign-in belongs to one server address and is never sent to another one. A request that
//! may have been charged is never sent twice; its receipt is asked for instead. Every text that comes from outside is
//! free of escape sequences and hidden characters before a caller sees it.
//!
//! Nothing here sends usage statistics. The user agent carries the program's version, the system and the processor.

mod account;
pub mod ask;
pub mod attach;
pub mod config;
pub mod credentials;
mod error;
pub mod files;
pub mod floor;
pub mod history;
mod http;
mod inside;
mod live;
mod pause;
pub mod places;
mod program;
pub mod setup;
pub mod signin;
mod site;
mod text;
pub mod update;

pub use account::{Account, By, KeysPage, RequestQuery, UsageQuery};
pub use error::{Error, Kind, Refused};
pub use http::{Base, Http, HttpBuilder, Limits};
pub use inside::Inside;
pub use live::{LiveItem, LiveStream};
pub use pause::{Pause, RealPause};
pub use program::Program;
pub use site::{Fit, Site};
pub use text::one_line;
