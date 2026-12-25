//! The operators' settings (80-server.md 1 B): every change by an owner, with a line in the log.

use blance_store::settings::Settings;
use blance_store::{StoreError, settings};
use serde_json::{Value, json};

use super::OpsError;
use super::operators::{By, Told};
use crate::Accounts;

/// Credit for new accounts gives money away, so these need a fresh code.
const WITH_CODE: [&str; 2] = ["signup.welcome_idr", "signup.welcome_daily_idr"];

impl Accounts {
    /// Changes a setting, or goes back to its default (`None`). In force everywhere within a second.
    ///
    /// `seen` is the value on the page when it was opened: when somebody has changed it since, nothing happens.
    pub async fn change_setting(
        &self,
        by: By,
        key: String,
        seen: Option<Value>,
        value: Option<Value>,
    ) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            acting.owner()?;
            let default = Settings::default().value(&key).ok_or(OpsError::NotFound("The setting"))?;
            // Read from the table: the snapshot may be a second old.
            let before = settings::recall(tx, &key)?.unwrap_or(default);
            if seen.is_some_and(|seen| seen != before) {
                return Err(OpsError::Changed);
            }
            let is_off = value.as_ref().is_none_or(|value| value.as_i64() == Some(0));
            match &value {
                Some(value) => settings::set(tx, &key, value, &acting.name())?,
                None => settings::reset(tx, &key)?,
            }
            if WITH_CODE.contains(&key.as_str()) && !is_off {
                acting.stepped()?;
            }
            let after = value.unwrap_or_else(|| json!("default"));
            acting.log(tx, "setting.changed", ("setting", &key), Told::change(before, after))
        })
        .await
    }

    /// Keeps the facts that only the program itself needs; see [`settings::remember`].
    pub(crate) fn remember(tx: &blance_store::Tx, key: &str, value: &Value) -> Result<(), StoreError> {
        settings::remember(tx, key, value).map_err(|error| match error {
            settings::SettingError::Store(error) => error,
            other => StoreError::Io(other.to_string()),
        })
    }
}
