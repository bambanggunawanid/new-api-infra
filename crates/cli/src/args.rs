//! The tree of commands. Its words are also the manual pages and what the shell shows.

use std::ffi::OsString;
use std::path::PathBuf;

use blance_common::{Id, Req};
use blance_money::Micros;
use blance_money::text::parse_rupiah;
use blance_shapes::CapPeriod;
use clap::{Args as Group, CommandFactory, Parser, Subcommand, ValueEnum};
use clap_complete::engine::ArgValueCompleter;

use crate::complete;

/// What the environment can say.
pub const VARIABLES: [(&str, &str); 7] = [
    ("BLANCE_API_KEY", "a key that pays for questions, for servers and CI"),
    ("BLANCE_TOKEN", "a personal token that reads the account, for servers and CI"),
    ("BLANCE_MODEL", "the model when none is named"),
    ("BLANCE_BASE_URL", "another site"),
    ("BLANCE_CONFIG_DIR", "another folder for settings"),
    ("BLANCE_NO_UPDATE_CHECK", "do not look for a new version"),
    ("NO_COLOR", "no colours"),
];

/// What the exit code says to a script.
pub const EXIT_CODES: [(&str, &str); 7] = [
    ("0", "done"),
    ("1", "failed"),
    ("2", "wrong usage"),
    ("3", "the credit or a cap does not allow it"),
    ("4", "a sign-in is needed"),
    ("5", "the network, or the model's maker is away"),
    ("130", "stopped with Ctrl+C"),
];

/// For the manual: what is not an option.
fn after() -> String {
    let list = |rows: &[(&str, &str)], wide: usize| {
        rows.iter().map(|(name, says)| format!("\n  {name:wide$}  {says}")).collect::<String>()
    };
    format!("Variables:{}\n\nExit codes:{}", list(&VARIABLES, 22), list(&EXIT_CODES, 3))
}

/// The whole command line.
#[derive(Debug, Parser)]
#[command(
    name = "blance",
    version,
    about = "Ask AI models, and see what your account and your keys spend.",
    max_term_width = 100,
    after_help = after(),
    propagate_version = false
)]
pub struct Args {
    #[command(flatten)]
    pub all: Global,
    #[command(subcommand)]
    pub what: Option<What>,
}

/// Options that every command takes.
#[derive(Debug, Group)]
#[command(next_help_heading = "Options for every command")]
pub struct Global {
    /// Print one JSON object for programs, and ask nothing
    #[arg(long, global = true)]
    pub json: bool,
    /// Print only the result
    #[arg(short, long, global = true)]
    pub quiet: bool,
    /// Print without colours
    #[arg(long, global = true)]
    pub no_color: bool,
    /// Use another site, for example https://example.com
    #[arg(long, global = true, value_name = "URL")]
    pub base_url: Option<String>,
    /// Answer every question with yes
    #[arg(short, long, global = true)]
    pub yes: bool,
    /// Also print the numbers that support asks for
    #[arg(short, long, global = true)]
    pub verbose: bool,
}

#[derive(Debug, Subcommand)]
pub enum What {
    /// Sign in with the browser, or with a code from another device
    Login(Login),
    /// Sign out, and stop the key of this computer
    Logout,
    /// Show who is signed in
    #[command(alias = "status")]
    Whoami,
    /// Show the balance and how long it lasts
    Balance,
    /// Show what was spent by day, model or key
    Usage(Usage),
    /// List the latest requests
    Requests(Requests),
    /// Show one request with its arithmetic
    Request {
        /// The number of the request, req_…
        id: Id<Req>,
    },
    /// List the models with their prices
    Models(Models),
    /// Show the prices of one model
    Prices {
        /// The model ID. Without it: all models
        #[arg(add = ArgValueCompleter::new(complete::models))]
        model: Option<String>,
    },
    /// List, create, change and delete keys
    Keys {
        #[command(subcommand)]
        what: Option<Keys>,
    },
    /// Ask one question and print the answer
    Ask(Ask),
    /// Talk with a model
    Chat(Chat),
    /// Show, search, export and delete conversations on this computer
    #[command(args_conflicts_with_subcommands = true)]
    History {
        /// How many of the newest
        #[arg(long, short = 'n', default_value_t = 20)]
        limit: usize,
        #[command(subcommand)]
        what: Option<History>,
    },
    /// Set up a coding tool to use your credit
    Setup(Setup),
    /// Start a coding tool with your credit, without changing its settings
    Run(Run),
    /// Print the key of a coding tool, for the tool itself
    Token {
        /// The tool, for example claude-code
        #[arg(add = ArgValueCompleter::new(complete::tools))]
        name: String,
    },
    /// Show or change the settings of this program
    Config {
        #[command(subcommand)]
        what: Option<Settings>,
    },
    /// Install the newest version
    Update {
        /// Only say whether there is one
        #[arg(long)]
        check: bool,
    },
    /// Check the connection, the sign-in and the coding tools
    Doctor,
    /// Print what a shell needs to complete commands, models and keys
    Completions {
        #[arg(value_enum)]
        shell: Shell,
    },
    /// Print the manual, or write all its pages into a folder
    Man {
        /// Write one page for each command there
        #[arg(long, value_name = "FOLDER")]
        folder: Option<PathBuf>,
    },
}

#[derive(Debug, Group)]
pub struct Login {
    /// Show a code to type on another device
    #[arg(long, conflicts_with = "with_key")]
    pub device: bool,
    /// Read an API key from standard input instead. It can ask models, but not read the account
    #[arg(long)]
    pub with_key: bool,
    /// How this computer is called on the website
    #[arg(long, value_name = "NAME", conflicts_with = "with_key")]
    pub name: Option<String>,
    /// Ask only for the right to read, not to change keys
    #[arg(long, conflicts_with = "with_key")]
    pub read_only: bool,
}

#[derive(Debug, Group)]
pub struct Usage {
    /// The last days, today included
    #[arg(long, default_value_t = 7, value_parser = clap::value_parser!(u16).range(1..=366))]
    pub days: u16,
    /// This month instead
    #[arg(long, conflicts_with = "days")]
    pub month: bool,
    /// What to add up
    #[arg(long, value_enum, default_value_t = By::Day)]
    pub by: By,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum By {
    Day,
    Model,
    Key,
}

#[derive(Debug, Group)]
pub struct Requests {
    /// How many
    #[arg(long, short = 'n', default_value_t = 20, value_parser = clap::value_parser!(u16).range(1..=200))]
    pub limit: u16,
    /// Only those that failed
    #[arg(long)]
    pub failed: bool,
}

#[derive(Debug, Group)]
pub struct Models {
    /// Only models with these words in their name
    #[arg(long, short, value_name = "WORDS")]
    pub search: Option<String>,
    /// Only models that take this as input: text, image or pdf
    #[arg(long, value_name = "KIND")]
    pub input: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum Keys {
    /// List all keys
    List,
    /// Create a key with a cap
    Create {
        name: String,
        /// The most it may spend, for example 50.000
        #[arg(long, value_name = "Rp", value_parser = amount)]
        cap: Option<Micros>,
        /// When spending starts again at zero
        #[arg(long, value_enum, default_value_t = Period::Total)]
        period: Period,
        /// Only these models, with commas between them
        #[arg(long, value_name = "MODEL", value_delimiter = ',', add = ArgValueCompleter::new(complete::models))]
        models: Vec<String>,
    },
    /// Show one key
    Show {
        #[arg(add = ArgValueCompleter::new(complete::keys))]
        name: String,
    },
    /// Change the cap of a key
    Cap {
        #[arg(add = ArgValueCompleter::new(complete::keys))]
        name: String,
        /// The most it may spend, for example 100.000
        #[arg(value_name = "Rp", value_parser = amount)]
        cap: Micros,
        /// When spending starts again at zero. Without it: as before
        #[arg(long, value_enum)]
        period: Option<Period>,
    },
    /// Pause a key. Programs that use it are refused
    Pause {
        #[arg(add = ArgValueCompleter::new(complete::keys))]
        name: String,
    },
    /// Let a paused key run again
    Resume {
        #[arg(add = ArgValueCompleter::new(complete::keys))]
        name: String,
    },
    /// Delete a key for good
    Delete {
        #[arg(add = ArgValueCompleter::new(complete::keys))]
        name: String,
    },
    /// Open the page that shows the whole key
    Reveal {
        #[arg(add = ArgValueCompleter::new(complete::keys))]
        name: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Period {
    Total,
    Day,
    Week,
    Month,
}

impl From<Period> for CapPeriod {
    fn from(period: Period) -> Self {
        match period {
            Period::Total => Self::Total,
            Period::Day => Self::Day,
            Period::Week => Self::Week,
            Period::Month => Self::Month,
        }
    }
}

#[derive(Debug, Group)]
pub struct Ask {
    /// The question. Text on standard input follows it after an empty line
    pub prompt: Vec<String>,
    #[command(flatten)]
    pub talk: Talk,
    /// The longest answer, in tokens
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..))]
    pub max_tokens: Option<u64>,
    /// The most this question may cost. The answer is kept short enough
    #[arg(long, value_name = "Rp", value_parser = amount)]
    pub max_cost: Option<Micros>,
    /// Print the answer as the model writes it, without laying out Markdown
    #[arg(long)]
    pub raw: bool,
}

#[derive(Debug, Group)]
pub struct Chat {
    #[command(flatten)]
    pub talk: Talk,
    /// Write line by line instead of filling the screen, for screen readers and slow connections
    #[arg(long)]
    pub plain: bool,
}

/// What a question and a chat have in common.
#[derive(Debug, Group)]
pub struct Talk {
    /// The model ID. See them all with: blance models
    #[arg(short, long, add = ArgValueCompleter::new(complete::models))]
    pub model: Option<String>,
    /// What the model is told before the first question
    #[arg(short, long, value_name = "TEXT")]
    pub system: Option<String>,
    /// Send a picture, a PDF or a text file along. Can be repeated
    #[arg(short, long = "file", value_name = "FILE", value_hint = clap::ValueHint::FilePath)]
    pub files: Vec<PathBuf>,
    /// Go on with the newest conversation
    #[arg(short = 'c', long = "continue", conflicts_with = "resume")]
    pub go_on: bool,
    /// Go on with this conversation
    #[arg(long, value_name = "ID", add = ArgValueCompleter::new(complete::conversations))]
    pub resume: Option<String>,
    /// Keep nothing on this computer
    #[arg(long)]
    pub no_save: bool,
}

#[derive(Debug, Subcommand)]
pub enum History {
    /// List the conversations, the newest first
    List {
        #[arg(long, short = 'n', default_value_t = 20)]
        limit: usize,
    },
    /// Print a conversation
    Show {
        #[arg(add = ArgValueCompleter::new(complete::conversations))]
        id: String,
    },
    /// Look for words in all conversations
    Search { words: Vec<String> },
    /// Write a conversation as Markdown or JSON, or all of them as a ZIP file
    Export {
        /// Without it: all of them
        #[arg(add = ArgValueCompleter::new(complete::conversations))]
        id: Option<String>,
        /// The file. Its ending decides: .md, .json or .zip
        #[arg(long, short, value_name = "FILE", value_hint = clap::ValueHint::FilePath)]
        output: Option<PathBuf>,
    },
    /// Delete a conversation for good
    Delete {
        #[arg(add = ArgValueCompleter::new(complete::conversations))]
        id: String,
    },
    /// Delete all conversations for good
    Clear,
}

#[derive(Debug, Group)]
pub struct Setup {
    /// The tool, for example claude-code. Without it: all tools and their state
    #[arg(add = ArgValueCompleter::new(complete::tools))]
    pub tool: Option<String>,
    /// Give the tool a key of its own with this cap per month, or change that cap
    #[arg(long, value_name = "Rp", value_parser = amount)]
    pub cap: Option<Micros>,
    /// The model that the tool starts with
    #[arg(short, long, add = ArgValueCompleter::new(complete::models))]
    pub model: Option<String>,
    /// Show the change and write nothing
    #[arg(long, conflicts_with = "undo")]
    pub print: bool,
    /// Take the change back
    #[arg(long, conflicts_with_all = ["cap", "model"])]
    pub undo: bool,
}

#[derive(Debug, Group)]
pub struct Run {
    /// claude-code, codex or aider
    #[arg(add = ArgValueCompleter::new(complete::tools))]
    pub tool: String,
    /// The model that the tool starts with
    #[arg(short, long, add = ArgValueCompleter::new(complete::models))]
    pub model: Option<String>,
    /// What the tool itself is told
    #[arg(last = true)]
    pub args: Vec<OsString>,
}

#[derive(Debug, Subcommand)]
pub enum Settings {
    /// Print one setting
    Get {
        #[arg(value_parser = blance_client::config::NAMES)]
        name: String,
    },
    /// Change one setting. An empty value takes it away
    Set {
        #[arg(value_parser = blance_client::config::NAMES)]
        name: String,
        value: String,
    },
    /// Print where the file is
    Path,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Shell {
    Bash,
    Zsh,
    Fish,
    Powershell,
    Elvish,
}

impl Shell {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::Zsh => "zsh",
            Self::Fish => "fish",
            Self::Powershell => "powershell",
            Self::Elvish => "elvish",
        }
    }
}

fn amount(text: &str) -> Result<Micros, String> {
    match parse_rupiah(text) {
        Ok(amount) if amount.is_positive() => Ok(amount),
        Ok(_) => Err("the amount must be more than zero".to_owned()),
        Err(_) => Err("write rupiah in digits, for example 50.000".to_owned()),
    }
}

impl Args {
    pub fn read(args: Vec<OsString>) -> Result<Self, clap::Error> {
        Self::try_parse_from(args)
    }
}

/// The tree of commands, for manual pages and for the shell.
pub fn command() -> clap::Command {
    Args::command()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tree_is_sound() {
        command().debug_assert();
    }

    #[test]
    fn amounts_as_people_write_them() {
        assert_eq!(amount("50.000"), Ok(Micros::rupiah(50_000)));
        assert_eq!(amount("Rp 50.000"), Ok(Micros::rupiah(50_000)));
        assert_eq!(amount("50000"), Ok(Micros::rupiah(50_000)));
        for wrong in ["50k", "0", "-5", "", "five"] {
            assert!(amount(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_tool_gets_its_own_arguments() {
        let words = ["blance", "run", "claude", "--", "-p", "--json"].map(OsString::from).to_vec();
        let args = Args::read(words).unwrap();
        assert!(!args.all.json);
        assert!(matches!(args.what, Some(What::Run(run)) if run.args == ["-p", "--json"]));
    }
}
