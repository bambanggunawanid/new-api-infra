//! Everything `blance-server` can be asked at the machine (80-server.md 2 and 7). A command ends with 0 when it is good, and
//! otherwise says one plain sentence on the standard error output.
//!
//! Commands open the database themselves, beside the running server: what they change is known there within a second.

mod checks;
mod facts;
mod host;
mod import;
mod keys;
mod lists;
mod operator;
mod restore;
mod sentence;
mod switch;
mod turn;

use std::io::{self, Write as _};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::Context as _;
use clap::{Parser, Subcommand, ValueEnum};

use crate::probe::{Asker, Door};
use crate::settings::{self, Folders};
use crate::{log, memory, serve};

#[derive(Parser)]
#[command(
    name = "blance-server",
    version,
    about = "The server of the shop for AI models: website, model API, operators' console."
)]
struct Line {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Runs the server until it is told to stop
    Serve {
        /// Writes the ports into this file when every door answers
        #[cfg(feature = "testing")]
        #[arg(long)]
        ready_file: Option<PathBuf>,
    },
    /// Whether the server in this container answers
    Health,
    /// Asks the server in this container, as the proxies do
    Probe {
        #[command(subcommand)]
        what: Probe,
    },
    /// Reads the settings and names everything that is wrong with them
    CheckConfig,
    /// Shows the settings, secrets only as "(set)"
    ShowConfig,
    /// Checks settings, master key, database, ledger and audit log
    Doctor {
        /// One JSON object for programs
        #[arg(long)]
        json: bool,
    },
    /// Checks our signatures against the examples of the payment providers
    Selftest,
    /// Gives the regular work to the server in this container
    TakeActive,
    /// Copies the database into a new file while the server goes on
    BackupInto { file: PathBuf },
    /// Notes for the console what was looked at on the machine
    Record {
        name: Fact,
        /// A small JSON object
        #[arg(long)]
        data: String,
        /// Why it failed
        #[arg(long)]
        error: Option<String>,
    },
    /// Makes an older copy of the database safe before a server starts with it
    AfterRestore {
        /// The owner who can still sign in
        operator: String,
    },
    /// Brings the database up to date
    Migrate {
        /// Only says what would be done
        #[arg(long)]
        dry_run: bool,
    },
    /// The people who run the service
    Operator {
        #[command(subcommand)]
        what: operator::Operator,
    },
    /// The keys that seal everything in the database
    Keys {
        #[command(subcommand)]
        what: keys::Keys,
    },
    /// The log of everything operators did
    Audit {
        #[command(subcommand)]
        what: lists::Audit,
    },
    /// Payments
    Orders {
        #[command(subcommand)]
        what: lists::Orders,
    },
    /// The payment providers
    Payments {
        #[command(subcommand)]
        what: lists::Payments,
    },
    /// Emergency stops
    Switch {
        #[command(subcommand)]
        what: switch::Switch,
    },
    /// Takes customers, keys and credit over from the old gateway
    Import(import::Import),
}

#[derive(Subcommand)]
enum Probe {
    /// One page or answer as JSON
    Get { door: Door, path: String },
    /// One short streamed answer; the key is in VERIFY_API_KEY, the model in VERIFY_MODEL
    Stream,
    /// What the server knows about itself
    Facts,
}

/// What only the machine knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum Fact {
    Backup,
    Drill,
    Disk,
    Replica,
}

/// The whole program.
pub fn main() -> ExitCode {
    let line = Line::parse();
    let is_server = matches!(line.command, Command::Serve { .. });
    if is_server {
        log::start();
        memory::tidy_in_the_background();
    } else {
        log::start_for_a_command();
    }
    let mut runtime = if is_server {
        tokio::runtime::Builder::new_multi_thread()
    } else {
        tokio::runtime::Builder::new_current_thread()
    };
    // Eight readers of the database, one password at a time, large bodies: few threads are ever needed.
    let runtime = runtime.enable_all().max_blocking_threads(64).build();
    let result = runtime.context("The program cannot start").and_then(|runtime| {
        let result = runtime.block_on(run(line.command));
        runtime.shutdown_timeout(Duration::from_secs(1));
        result
    });
    log::finish(Duration::from_secs(1));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(io::stderr(), "{}", sentence::of(&error));
            ExitCode::FAILURE
        }
    }
}

/// One line for the person or program that called.
fn say(text: impl std::fmt::Display) -> anyhow::Result<()> {
    Ok(writeln!(io::stdout(), "{text}")?)
}

async fn run(command: Command) -> anyhow::Result<()> {
    let folders = Folders::from_environment();
    match command {
        #[cfg(not(feature = "testing"))]
        Command::Serve {} => Box::pin(serve::serve(folders.clone(), settings::load(&folders)?, None)).await,
        #[cfg(feature = "testing")]
        Command::Serve { ready_file } => {
            Box::pin(serve::serve(folders.clone(), settings::load(&folders)?, ready_file)).await
        }
        Command::Health => {
            let env = blance_common::Env::from_pairs(settings::environment());
            Asker::outside(&env)?.health().await
        }
        Command::Probe { what } => match what {
            Probe::Get { door, path } => say(Asker::new(&settings::load(&folders)?)?.get(door, &path).await?),
            Probe::Stream => {
                let given = |name| std::env::var(name).with_context(|| format!("{name} is missing"));
                let (key, model) = (given("VERIFY_API_KEY")?, given("VERIFY_MODEL")?);
                let streamed = Asker::new(&settings::load(&folders)?)?.stream(&key, &model).await?;
                say(serde_json::to_string(&streamed)?)
            }
            Probe::Facts => facts::facts(&folders).await,
        },
        Command::CheckConfig => checks::config(&folders),
        Command::ShowConfig => Ok(write!(io::stdout(), "{}", settings::show(&settings::load(&folders)?))?),
        Command::Doctor { json } => checks::doctor(&folders, json).await,
        Command::Selftest => checks::selftest(),
        Command::TakeActive => turn::take(&folders).await,
        Command::BackupInto { file } => turn::backup(&folders, file).await,
        Command::Record { name, data, error } => turn::record(&folders, name, &data, error).await,
        Command::AfterRestore { operator } => restore::after(&folders, operator).await,
        Command::Migrate { dry_run } => checks::migrate(&folders, dry_run).await,
        Command::Operator { what } => operator::run(&folders, what).await,
        Command::Keys { what } => keys::run(&folders, what).await,
        Command::Audit { what } => lists::audit(&folders, what).await,
        Command::Orders { what } => lists::orders(&folders, what).await,
        Command::Payments { what } => lists::payments(&folders, what).await,
        Command::Switch { what } => switch::run(&folders, what).await,
        Command::Import(wish) => import::run(&folders, wish).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_of_the_host_tool_is_understood_as_it_writes_it() {
        for line in [
            "serve",
            "health",
            "probe get ops /readyz",
            "probe get web /login",
            "probe get api /v1/models",
            "probe stream",
            "probe facts",
            "check-config",
            "show-config",
            "doctor --json",
            "selftest",
            "take-active",
            "backup-into /data/snapshot/x/blance.db",
            "record disk --data {} --error full",
            "after-restore owner",
            "migrate --dry-run",
            "operator invite sari --role staff",
            "operator reset-2fa sari",
            "operator off sari",
            "operator list",
            "keys status",
            "keys confirm-copy",
            "keys rewrap",
            "keys rotate customer",
            "audit verify",
            "orders list",
            "payments reconcile --since 2026-12-23",
            "switch set all --reason broken",
            "switch lift all --reason repaired",
            "import --from old.db --rate 16500 --commit",
        ] {
            let words = std::iter::once("blance-server").chain(line.split(' '));
            Line::try_parse_from(words).unwrap_or_else(|error| panic!("{line}: {error}"));
        }
        assert!(Line::try_parse_from(["blance-server", "record", "weather", "--data", "{}"]).is_err());
    }
}
