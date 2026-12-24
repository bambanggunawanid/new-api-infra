//! The desktop app: a native window for talking to models, with cost and balance always in sight.
//!
//! Four parts, and each knows only what it must:
//!
//! * [`model`]: what the app knows, as plain data, and the one function that changes it.
//! * [`engine`]: the door to network, files and keychain, and a demo that stands in for them.
//! * [`ui`]: the windows. The only part that knows GPUI.
//! * [`shell`]: tray, global shortcut, one app at a time, start at login, the note after a crash.

pub mod engine;
pub mod model;
pub mod shell;
pub mod ui;
