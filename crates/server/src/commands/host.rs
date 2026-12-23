use std::sync::Arc;

use anyhow::{Context as _, bail};
use blance_accounts::{Accounts, OpsError, operators::By};
use blance_common::{Ms, SharedClock, Zone};
use blance_store::{Options, Store, new_instance};

use crate::journal;
use crate::settings::{self, Folders, Settings};

/// The database, opened by a command beside the running server.
pub(super) struct Host {
    pub settings: Settings,
    pub store: Store,
    pub accounts: Arc<Accounts>,
}

impl Host {
    pub async fn open(folders: &Folders) -> anyhow::Result<Self> {
        Self::open_with(folders, false).await
    }

    /// `may_upgrade`: only for commands that run while no server does.
    pub async fn open_with(folders: &Folders, may_upgrade: bool) -> anyhow::Result<Self> {
        let env = settings::load(folders)?;
        let settings = Settings::read(&env)?;
        let clock = clock(&env)?;
        let options = Options { masters: settings.masters.clone(), clock, instance: new_instance() };
        let path = folders.database();
        if !path.exists() {
            bail!("There is no database at {}. The server makes it when it starts.", path.display());
        }
        let open = move || if may_upgrade { Store::open(path, options) } else { Store::open_existing(path, options) };
        let store = tokio::task::spawn_blocking(open).await??;
        if let Err(error) = journal::keep(&store, &folders.closed()) {
            // Then the running server writes the lines, or the next one that starts.
            tracing::warn!(%error, "the journal cannot be written by this command");
        }
        let accounts = Accounts::new(store.clone(), settings.accounts.clone());
        Ok(Self { settings, store, accounts })
    }

    /// Everything that was changed is on the disk when this returns.
    pub async fn close(self) -> anyhow::Result<()> {
        self.store.close().await.context("The database did not close")
    }
}

#[cfg(not(feature = "testing"))]
fn clock(_: &blance_common::Env) -> anyhow::Result<SharedClock> {
    Ok(Arc::new(blance_common::SystemClock))
}

#[cfg(feature = "testing")]
fn clock(env: &blance_common::Env) -> anyhow::Result<SharedClock> {
    Ok(Arc::new(crate::testing::MovedClock::from_env(env)?))
}

/// Who acts, for the audit log.
pub(super) fn by() -> By {
    By::host("host")
}

/// Every wrong field of a form as one sentence.
pub(super) fn plain(error: OpsError) -> anyhow::Error {
    match error {
        OpsError::Wrong(fields) => {
            anyhow::anyhow!("{}", fields.iter().map(|field| field.says.as_str()).collect::<Vec<_>>().join(" "))
        }
        other => other.into(),
    }
}

/// `2026-12-23 16:54` in Jakarta, the time of the service.
pub(super) fn when(at: Ms) -> String {
    let civil = Zone::jakarta().civil(at);
    format!("{:04}-{:02}-{:02} {:02}:{:02}", civil.year, civil.month, civil.day, civil.hour, civil.minute)
}

/// Rows with columns of equal width.
pub(super) fn table(head: &[&str], rows: &[Vec<String>]) -> String {
    let wide = |at: usize| {
        let cells = rows.iter().filter_map(|row| row.get(at)).map(|cell| cell.chars().count());
        cells.chain(head.get(at).map(|cell| cell.chars().count())).max().unwrap_or(0)
    };
    let widths: Vec<usize> = (0..head.len()).map(wide).collect();
    let line = |cells: Vec<&str>| {
        let cells = cells.iter().zip(&widths).map(|(cell, wide)| format!("{cell:<wide$}"));
        cells.collect::<Vec<_>>().join("  ").trim_end().to_owned()
    };
    let lines = rows.iter().map(|row| line(row.iter().map(String::as_str).collect()));
    std::iter::once(line(head.to_vec())).chain(lines).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_has_columns_of_equal_width_and_times_are_those_of_jakarta() {
        let text =
            table(&["NAME", "ROLE"], &[vec!["sari".into(), "owner".into()], vec!["budianto".into(), "staff".into()]]);
        assert_eq!(text, "NAME      ROLE\nsari      owner\nbudianto  staff");
        assert_eq!(when(Ms::parse("2026-12-23T09:54:30Z").unwrap()), "2026-12-23 16:54");
    }
}
