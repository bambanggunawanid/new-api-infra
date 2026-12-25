use blance_accounts::Role;
use clap::{Subcommand, ValueEnum};

use super::host::{Host, by, plain, table, when};
use super::say;
use crate::settings::Folders;

#[derive(Subcommand)]
pub(super) enum Operator {
    /// Makes a link with which a new operator chooses a password
    Invite {
        name: String,
        #[arg(long, value_enum, default_value = "owner")]
        role: WantedRole,
    },
    /// Takes the second factor away; at the next sign-in a new one is set up
    #[command(name = "reset-2fa")]
    ResetSecondFactor { name: String },
    /// Ends all sessions and lets nobody in with this name any more
    Off { name: String },
    /// Everybody who has a name here
    List,
}

/// An owner can do everything; staff cannot touch the catalogue, settings, codes or other operators.
#[derive(Clone, Copy, ValueEnum)]
pub(super) enum WantedRole {
    Owner,
    Staff,
}

pub(super) async fn run(folders: &Folders, what: Operator) -> anyhow::Result<()> {
    let host = Host::open(folders).await?;
    let accounts = &host.accounts;
    match what {
        Operator::Invite { name, role } => {
            let role = match role {
                WantedRole::Owner => Role::Owner,
                WantedRole::Staff => Role::Staff,
            };
            let made = accounts.invite_operator(by(), name, role).await.map_err(plain)?;
            say(format!("Open this address on a device in the private network, until {}:", when(made.expires_at)))?;
            say(made.link.expose())?;
        }
        Operator::ResetSecondFactor { name } => {
            accounts.reset_operator_second_factor(by(), name.clone()).await.map_err(plain)?;
            say(format!("{name} sets up a new second factor at the next sign-in."))?;
        }
        Operator::Off { name } => {
            accounts.switch_operator_off(by(), name.clone()).await.map_err(plain)?;
            say(format!("{name} is switched off."))?;
        }
        Operator::List => {
            let all = accounts.operators().await.map_err(plain)?;
            let rows: Vec<Vec<String>> = all
                .iter()
                .map(|one| {
                    vec![
                        one.name.clone(),
                        blance_store::names::Listed::text(one.role).to_owned(),
                        blance_store::names::Listed::text(one.state).to_owned(),
                        if one.has_second_factor { "yes" } else { "no" }.to_owned(),
                        one.last_sign_in_at.map_or_else(|| "never".to_owned(), when),
                    ]
                })
                .collect();
            say(table(&["NAME", "ROLE", "STATE", "SECOND FACTOR", "LAST SIGN-IN"], &rows))?;
        }
    }
    host.close().await
}
