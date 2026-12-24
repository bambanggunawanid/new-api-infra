//! The desktop app `blance-desktop`.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use blance_common::{Ms, SharedClock, SystemClock, random_base62};
use blance_desktop::engine::demo::{Demo, sample, spawn};
use blance_desktop::engine::{door, real};
use blance_desktop::model::Mint;
use blance_desktop::shell::{self, First, Shell, System};
use blance_desktop::ui;

const HELP: &str = "\
blance-desktop [--hidden | --demo | --demo-first-start]

  --demo              Try the app with sample data. Nothing is sent anywhere and nothing is stored.
                      Ask \"demo balance\", \"demo cap\", \"demo busy\" or \"demo broken\" to see what happens then.
  --demo-first-start  The same, before anybody has signed in.
  --hidden            Show only the tray at first. The start at login uses it.
  --version           Print the version.";

/// What the first argument asks for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Start {
    Demo,
    SignedOut,
    Real,
}

fn main() -> std::process::ExitCode {
    let (mut start, mut hidden) = (Start::Real, false);
    for argument in std::env::args().skip(1) {
        match argument.as_str() {
            "--demo" => start = Start::Demo,
            "--demo-first-start" => start = Start::SignedOut,
            "--version" | "-V" => {
                println!("blance-desktop {}", env!("CARGO_PKG_VERSION"));
                return std::process::ExitCode::SUCCESS;
            }
            "--hidden" => hidden = true,
            _ => {
                println!("{HELP}");
                return std::process::ExitCode::from(u8::from(argument != "--help" && argument != "-h") * 2);
            }
        }
    }
    if start == Start::Real
        && let Err(why) = real::Setup::of_this_computer()
    {
        eprintln!("The app cannot start. {why}");
        return std::process::ExitCode::FAILURE;
    }
    let (signals, incoming) = async_channel::bounded(16);
    // The sample data must not bring the real app to the front, or the other way round.
    let name = if start == Start::Real { shell::APP_ID.to_owned() } else { format!("{}.demo", shell::APP_ID) };
    let _guard = match shell::first_or_wake(&format!("{name}-{}", user()), &signals) {
        First::Woken => return std::process::ExitCode::SUCCESS,
        First::Yes(guard) => Some(guard),
        First::Unknown => None,
    };
    let crash = Rc::new(Cell::new(shell::last_crash(&state_folder())));
    shell::watch_for_crashes(state_folder());
    // Called again when the engine has ended and the customer starts it again.
    let engines: ui::Engines = Rc::new(move |_| {
        let (outer, inside) = door();
        let started = match start {
            Start::Demo => spawn(Demo::new(sample::moment()), inside),
            Start::SignedOut => spawn(Demo::first_start(sample::moment()), inside),
            Start::Real => {
                let crash = crash.take().map(|crash| crash.file.display().to_string());
                real::Setup::of_this_computer()
                    .map_err(std::io::Error::other)
                    .and_then(|setup| real::spawn(real::Setup { crash, ..setup }, inside))
            }
        };
        started.map(|_| outer).map_err(|error| eprintln!("The app could not start its engine: {error}")).ok()
    });
    let clock: SharedClock = if start == Start::Real { Arc::new(SystemClock) } else { Arc::new(DemoClock::new()) };
    let shell = move || Box::new(System::new(&signals)) as Box<dyn Shell>;
    ui::run(engines, clock, Mint::new(random_base62(12)), incoming, hidden, shell);
    std::process::ExitCode::SUCCESS
}

/// The sample data belongs to one afternoon. This clock starts there and then goes on like any other.
struct DemoClock {
    started: Ms,
}

impl DemoClock {
    fn new() -> Self {
        Self { started: blance_common::Clock::now(&SystemClock) }
    }
}

impl blance_common::Clock for DemoClock {
    fn now(&self) -> Ms {
        sample::moment().plus(blance_common::Clock::now(&SystemClock).since(self.started))
    }
}

/// Where the note of a crash goes.
fn state_folder() -> PathBuf {
    let home = std::env::home_dir().unwrap_or_else(std::env::temp_dir);
    if cfg!(target_os = "macos") {
        home.join("Library/Logs").join(shell::APP_ID)
    } else if cfg!(target_os = "windows") {
        home.join(".blance").join("logs")
    } else {
        let given = std::env::var_os("XDG_STATE_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
        given.unwrap_or_else(|| home.join(".local/state")).join("blance")
    }
}

/// Two people on one computer each have their own copy of the app.
fn user() -> String {
    let name = std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_default();
    name.chars().filter(char::is_ascii_alphanumeric).collect()
}
