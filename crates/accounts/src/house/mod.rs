//! API keys, devices, tokens, Telegram links; operators, audit log, switches, the catalogue's writing side, import.

/// Settings of this half: the operators' address and network, rules for programs.
#[derive(Clone, Debug, Default)]
pub struct Config {}

/// What this half keeps in memory: permits for hashing operators' passwords.
pub(crate) struct House {}

impl House {
    pub(crate) fn new(_config: Config) -> Self {
        Self {}
    }
}
