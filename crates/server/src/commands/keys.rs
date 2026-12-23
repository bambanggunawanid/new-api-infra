use std::io::{self, BufRead as _, Write as _};

use anyhow::bail;
use blance_vault::Purpose;
use clap::Subcommand;

use super::host::{Host, by, plain, table, when};
use super::{checks, say};
use crate::settings::Folders;

#[derive(Subcommand)]
pub(super) enum Keys {
    /// Versions, purposes and what still waits
    Status,
    /// Compares the paper copy of the master key with the key in use
    ConfirmCopy,
    /// Wraps every data key with the first key of CORE_MASTER_KEYS; afterwards the older one is not needed
    Rewrap,
    /// Makes a new data key; the server seals or hashes everything again by itself
    Rotate {
        /// customer, provider, lookup or audit
        purpose: String,
    },
}

pub(super) async fn run(folders: &Folders, what: Keys) -> anyhow::Result<()> {
    let host = Host::open(folders).await?;
    let accounts = &host.accounts;
    match what {
        Keys::Status => {
            let status = accounts.vault_status().await?;
            say(format!("Master key: version {}, fingerprint {}", status.master_version, status.fingerprint))?;
            match status.copy_confirmed_at {
                Some(at) => say(format!("Paper copy: compared on {}", when(at)))?,
                None => say("Paper copy: never compared. Next: blance-server keys confirm-copy")?,
            }
            let rows: Vec<Vec<String>> = status
                .keys
                .iter()
                .map(|key| {
                    let state = if key.active { "in use" } else { "old" };
                    vec![
                        key.id.to_string(),
                        key.purpose.as_str().to_owned(),
                        state.to_owned(),
                        key.master_version.to_string(),
                    ]
                })
                .collect();
            say(table(&["KEY", "PURPOSE", "STATE", "MASTER"], &rows))?;
            say(format!("Waiting to be sealed again: {}", status.waiting))?;
            if status.closed > 0 {
                say(format!("Values that do not open: {}. Look at them in the log of the server.", status.closed))?;
            }
        }
        Keys::ConfirmCopy => {
            say(
                "Take the paper with the master key. Type the key from the paper, or its fingerprint of 8 characters:",
            )?;
            io::stdout().flush()?;
            let mut typed = String::new();
            io::stdin().lock().read_line(&mut typed)?;
            let typed = checks::fingerprint_of(&typed).unwrap_or_else(|| typed.trim().to_owned());
            accounts.confirm_master_copy(by(), typed).await.map_err(plain)?;
            say("The paper copy is right. This is noted.")?;
        }
        Keys::Rewrap => {
            let count = accounts.rewrap_data_keys(by()).await.map_err(plain)?;
            say(format!(
                "{count} data keys were wrapped again. Only the first key of CORE_MASTER_KEYS is needed now."
            ))?;
        }
        Keys::Rotate { purpose } => {
            let Some(purpose) = Purpose::parse(&purpose) else {
                bail!("There is no purpose \"{purpose}\": write customer, provider, lookup or audit.");
            };
            accounts.rotate_data_key(by(), purpose).await.map_err(plain)?;
            say(format!(
                "There is a new key for {}. The server works through the old values by itself.",
                purpose.as_str()
            ))?;
        }
    }
    host.close().await
}
