//! What the app does outside its windows: tray, global shortcut, start at login, one app at a time, the note after a
//! crash. Behind the small trait [`Shell`], so that the windows can be tested without any of it.

mod crash;
mod login;
mod one;
mod shortcut;
mod tray;

pub use crash::{Crash, install as watch_for_crashes, last as last_crash};
pub use one::{First, first_or_wake};

use crate::model::Lang;

/// The fixed name of the app: bundle identifier, window class, `.desktop` file, keychain service. It never changes,
/// because a system takes another name for another program.
pub const APP_ID: &str = "com.blanceai.desktop";

/// The global shortcut that is offered. The usual ones are taken by other programs and by the keyboard language.
pub const QUICK_KEYS: &str = if cfg!(target_os = "macos") { "Alt+Shift+Space" } else { "Ctrl+Shift+Space" };

/// Something the system asks the app for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    /// Bring the main window to the front.
    Show,
    /// Open or close the quick window.
    Quick,
    /// A new conversation in the main window.
    New,
    Quit,
}

/// What the tray shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrayFacts {
    pub lang: Lang,
    /// `Rp 202.268 left`; `None` while nobody is signed in.
    pub balance: Option<String>,
    pub running: usize,
}

/// The parts of the system outside the windows. Nothing here may be the only way to something, because every part can be
/// missing: a desktop without a tray, a shortcut that another program has.
pub trait Shell {
    /// Switches the global shortcut on or off. `false`: another program has it, or the system offers none.
    fn set_shortcut(&mut self, on: bool) -> bool;
    /// Starts the app at login, or no longer. `false`: it could not be set.
    fn set_start_at_login(&mut self, on: bool) -> bool;
    /// Shows new facts in the tray, if there is one.
    fn set_tray(&mut self, facts: &TrayFacts);
    /// A tray answers, so closing the window may leave the app running.
    fn has_tray(&self) -> bool;
}

/// No system at all: for tests and pictures.
#[derive(Clone, Copy, Debug, Default)]
pub struct Nothing;

impl Shell for Nothing {
    fn set_shortcut(&mut self, _: bool) -> bool {
        true
    }
    fn set_start_at_login(&mut self, _: bool) -> bool {
        true
    }
    fn set_tray(&mut self, _: &TrayFacts) {}
    fn has_tray(&self) -> bool {
        false
    }
}

/// The real system. Must be made on the main thread, after the window system has started.
pub struct System {
    tray: Option<tray::Tray>,
    shortcut: shortcut::Shortcut,
}

impl System {
    /// Asks the system for a tray and prepares the shortcut. `signals` gets what the customer does there.
    pub fn new(signals: &async_channel::Sender<Signal>) -> Self {
        Self { tray: tray::Tray::new(signals.clone()), shortcut: shortcut::Shortcut::new(signals.clone()) }
    }
}

impl Shell for System {
    fn set_shortcut(&mut self, on: bool) -> bool {
        self.shortcut.set(on)
    }

    fn set_start_at_login(&mut self, on: bool) -> bool {
        login::set(on).is_ok()
    }

    fn set_tray(&mut self, facts: &TrayFacts) {
        if let Some(tray) = &mut self.tray {
            tray.show(facts);
        }
    }

    fn has_tray(&self) -> bool {
        self.tray.is_some()
    }
}
