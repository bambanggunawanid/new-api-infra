use blance_shapes::{ClientVersions, Versions};

/// Which of our programs is speaking.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Program {
    Cli,
    Desktop,
    Bot,
}

impl Program {
    /// `client_id` at sign-in. The bot does not sign in.
    pub const fn client_id(self) -> &'static str {
        match self {
            Self::Cli => "blance-cli",
            Self::Desktop => "blance-desktop",
            Self::Bot => "blance-bot",
        }
    }

    /// The name of the binary, also in the user agent.
    pub const fn binary(self) -> &'static str {
        match self {
            Self::Cli => "blance",
            Self::Desktop => "blance-desktop",
            Self::Bot => "blance-bot",
        }
    }

    /// The first part of the name of its entry in the keychain. Each program is a device of its own.
    pub const fn short(self) -> &'static str {
        match self {
            Self::Cli => "cli",
            Self::Desktop => "desktop",
            Self::Bot => "bot",
        }
    }

    /// `blance/1.2.0 (linux; x86_64)`: everything we say about the machine.
    pub fn user_agent(self, version: &str) -> String {
        format!("{}/{version} ({}; {})", self.binary(), std::env::consts::OS, std::env::consts::ARCH)
    }

    pub(crate) const fn versions(self, all: &ClientVersions) -> Option<&Versions> {
        match self {
            Self::Cli => all.cli.as_ref(),
            Self::Desktop => all.desktop.as_ref(),
            Self::Bot => None,
        }
    }
}
