//! Sign-up, sign-in, second factor, sessions, addresses, mail, export and erasure.

/// Settings of this half: the site's address, mail, checks of new passwords and visitors.
#[derive(Clone, Debug, Default)]
pub struct Config {}

/// What this half keeps in memory: permits for hashing, clients for mail and checks.
pub(crate) struct People {}

impl People {
    pub(crate) fn new(_config: Config) -> Self {
        Self {}
    }
}
