use std::fmt;

use blance_client::ask::Lost;
use blance_client::attach::AttachError;
use blance_client::config::ConfigError;
use blance_client::credentials::StoreError;
use blance_client::history::HistoryError;
use blance_client::setup::SetupError;
use blance_client::signin::SignInError;
use blance_client::update::UpdateError;
use blance_client::{Error, Kind, Refused};
use blance_common::{Id, Key};
use blance_shapes::Code;
use serde::Serialize;

use crate::screen::out::Out;
use crate::screen::text::count;
use crate::todo::{KEY_NAME, todo};

pub type Done<T = ()> = Result<T, Failure>;

/// Why a command did not do what was asked, in the form in which it is told: what happened, what to do, and a number for
/// scripts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub what: String,
    pub todo: Option<String>,
    /// A stable name for programs.
    pub code: String,
    pub exit: u8,
    /// For support.
    pub request: Option<String>,
}

/// Stopped with Ctrl+C.
pub const STOPPED: u8 = 130;

#[derive(Serialize)]
struct Told<'a> {
    error: ToldError<'a>,
}

#[derive(Serialize)]
struct ToldError<'a> {
    message: &'a str,
    code: &'a str,
    exit_code: u8,
    hint: Option<&'a str>,
    request_id: Option<&'a str>,
}

impl Failure {
    pub fn new(kind: Kind, code: &str, what: impl Into<String>) -> Self {
        Self { what: what.into(), todo: None, code: code.to_owned(), exit: kind.exit_code(), request: None }
    }

    /// The command was not written as it must be.
    pub fn usage(what: impl Into<String>) -> Self {
        Self::new(Kind::Usage, "wrong_usage", what)
    }

    pub fn failed(code: &str, what: impl Into<String>) -> Self {
        Self::new(Kind::Failed, code, what)
    }

    /// Ends the program without a word: whoever read our output has gone, or everything was said.
    pub fn silent(exit: u8) -> Self {
        Self { what: String::new(), todo: None, code: String::new(), exit, request: None }
    }

    #[must_use]
    pub fn todo(mut self, todo: impl Into<String>) -> Self {
        self.todo = Some(todo.into());
        self
    }

    pub const fn is_silent(&self) -> bool {
        self.what.is_empty()
    }

    /// Puts the key that pays where its name is wanted.
    #[must_use]
    pub fn about_key(mut self, key: Option<Id<Key>>) -> Self {
        if let (Some(key), Some(todo)) = (key, &mut self.todo) {
            *todo = todo.replace(KEY_NAME, &key.to_string());
        }
        self
    }

    /// Writes it and gives the exit code.
    pub fn tell(&self, out: &mut Out, verbose: bool) -> u8 {
        if self.is_silent() {
            return self.exit;
        }
        // When this cannot be written either, the exit code still says it.
        let _ = if out.json {
            let error = ToldError {
                message: &self.what,
                code: &self.code,
                exit_code: self.exit,
                hint: self.todo.as_deref(),
                request_id: self.request.as_deref(),
            };
            out.error_json(&Told { error })
        } else {
            let request =
                self.request.as_deref().filter(|_| verbose || self.exit == 1 || self.code == Code::Internal.as_str());
            out.error(&self.what, self.todo.as_deref(), request)
        };
        self.exit
    }

    fn of_refused(kind: Kind, what: String, refused: &Refused) -> Self {
        let todo = todo(refused);
        // A shorter answer is a way out only for the balance: the cap of a key should be raised instead.
        let todo = match (todo, refused.detail.fitting_max_tokens) {
            (Some(todo), Some(most)) if most > 0 => {
                Some(format!("{todo}\nOr ask with --max-tokens {}", count(most).replace('.', "")))
            }
            (todo, _) => todo,
        };
        Self {
            what,
            todo,
            code: refused.code.clone(),
            exit: kind.exit_code(),
            request: refused.request_id.map(|id| id.to_string()),
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.what)
    }
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        if let Some(refused) = error.refused() {
            return Self::of_refused(error.kind(), error.to_string(), refused);
        }
        Self {
            what: error.to_string(),
            todo: error.hint(),
            code: error.code().to_owned(),
            exit: error.kind().exit_code(),
            request: error.request_id().map(|id| id.to_string()),
        }
    }
}

impl From<&Lost> for Failure {
    fn from(lost: &Lost) -> Self {
        if let Some(refused) = lost.refused() {
            let mut failure = Self::of_refused(lost.kind(), lost.to_string(), refused);
            failure.request = lost.request_id().map(|id| id.to_string());
            return failure;
        }
        Self {
            what: lost.to_string(),
            todo: lost.hint(),
            code: lost.code().to_owned(),
            exit: lost.kind().exit_code(),
            request: lost.request_id().map(|id| id.to_string()),
        }
    }
}

impl From<SignInError> for Failure {
    fn from(error: SignInError) -> Self {
        let code = match error {
            SignInError::Client(error) => return error.into(),
            SignInError::Denied => "denied",
            SignInError::Expired => "expired",
            SignInError::Spoiled => "sign_in_spoiled",
            SignInError::NoListener(_) => "no_listener",
        };
        let failure = Self::new(error.kind(), code, error.to_string());
        match error.hint() {
            Some(hint) => failure.todo(hint),
            None => failure,
        }
    }
}

impl From<UpdateError> for Failure {
    fn from(error: UpdateError) -> Self {
        match error {
            UpdateError::Client(error) => error.into(),
            other => Self::failed("update_failed", other.to_string()),
        }
    }
}

impl From<ConfigError> for Failure {
    fn from(error: ConfigError) -> Self {
        let failure = match &error {
            ConfigError::NoSuchName(_) | ConfigError::WrongValue { .. } | ConfigError::WrongSite { .. } => {
                Self::usage(error.to_string())
            }
            _ => Self::failed("settings", error.to_string()),
        };
        match error {
            ConfigError::NoSite => failure.todo("Name it: --base-url https://…, or set BLANCE_BASE_URL."),
            ConfigError::Mistake { .. } => failure.todo("Correct the file, or delete it to have the usual settings."),
            _ => failure,
        }
    }
}

impl From<HistoryError> for Failure {
    fn from(error: HistoryError) -> Self {
        let what = error.to_string();
        match error {
            HistoryError::Missing(name) if name == "yet" => {
                Self::failed("no_conversation", "There is no conversation yet.").todo("Start one: blance chat")
            }
            HistoryError::Missing(_) => Self::failed("no_conversation", what).todo("See them all: blance history"),
            HistoryError::Ambiguous(_) => Self::usage(what).todo("Type more of the id."),
            HistoryError::Busy => {
                Self::failed("conversation_busy", what).todo("Close it there, or wait until its answer is finished.")
            }
            HistoryError::ReadOnly(_) => {
                Self::failed("conversation_read_only", what).todo("Start a new one: blance chat")
            }
            HistoryError::TooLarge | HistoryError::NotAnExport | HistoryError::Files(_) => {
                Self::failed("conversation_files", what)
            }
        }
    }
}

/// The code of a failure because the keychain does not answer. It never means "not signed in".
pub const LOCKED: &str = "keychain_locked";

impl From<StoreError> for Failure {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::Damaged => Self::new(Kind::SignIn, "sign_in_damaged", "The stored sign-in is damaged.")
                .todo("Sign in again: blance login"),
            StoreError::Locked => Self::new(Kind::SignIn, LOCKED, error.to_string()),
            StoreError::WrongName => Self::usage(error.to_string()),
            StoreError::File { .. } => Self::failed("credentials", error.to_string()),
        }
    }
}

impl From<SetupError> for Failure {
    fn from(error: SetupError) -> Self {
        let failure = Self::failed("setup", error.to_string());
        match error {
            SetupError::NoModel(_) => failure.todo("Name one yourself with -m MODEL. See them all: blance models"),
            SetupError::NotInstalled(_) => failure.todo("Install it first."),
            _ => failure,
        }
    }
}

impl From<AttachError> for Failure {
    fn from(error: AttachError) -> Self {
        Self::new(Kind::Usage, "file", error.to_string())
    }
}

/// Standard output or standard input does not work. A reader that has gone, for example `head`, is not a failure.
impl From<std::io::Error> for Failure {
    fn from(error: std::io::Error) -> Self {
        match error.kind() {
            std::io::ErrorKind::BrokenPipe => Self::silent(0),
            // Ctrl+C while a hidden line was typed.
            std::io::ErrorKind::Interrupted => Self::silent(STOPPED),
            std::io::ErrorKind::FileTooLarge => Self::usage("The text on standard input is too large."),
            _ => Self::failed(
                "streams",
                format!("The program cannot read or write: {}.", blance_client::one_line(&error.to_string())),
            ),
        }
    }
}

/// Large, and rare.
impl From<Box<Lost>> for Failure {
    fn from(lost: Box<Lost>) -> Self {
        Self::from(&*lost)
    }
}
