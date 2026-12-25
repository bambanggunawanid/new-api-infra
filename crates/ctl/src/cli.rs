use std::path::PathBuf;

use clap::{Parser, Subcommand};

use crate::backup;
use crate::backup::restore::Wish;
use crate::ctl::Ctl;
use crate::deploy::drive;
use crate::deploy::machine::{Kind, Order};
use crate::layout::Layout;
use crate::machine;
use crate::release::Release;
use crate::trouble::{Result, Trouble};
use crate::verify::{self, Scope};
use crate::watch;

/// Exit code for a command that was written wrong. 2 already means "only the owner's list is open".
pub const MISUSE: i32 = 64;

/// Runs the service on this machine: deploy, go back, back up, restore, check, watch.
#[derive(Debug, Parser)]
#[command(name = "blancectl", version, disable_help_subcommand = false, max_term_width = 110)]
pub struct Cli {
    /// The folder of the service.
    #[arg(long, global = true, env = "BLANCE_DIR", default_value = "/opt/blance", hide = true)]
    dir: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Checks folders, settings, disk and images before the first deploy
    Init,
    /// Starts whatever does not run, and ends a deploy or restore that was interrupted
    Up,
    /// Stops everything; data, copies and logs stay
    Down,
    /// Restarts one of: edge-proxy, ops-proxy, cloudflared, litestream, bot
    Restart {
        service: String,
        /// Only for litestream: the continuous copy begins anew with this database, whatever the bucket holds
        #[arg(long)]
        new_copy: bool,
    },
    /// What is live, containers, newest copy, disk
    Status,
    /// The containers
    Ps,
    /// Follows what a container writes: core, edge-proxy, ops-proxy, cloudflared, litestream, bot; without a name all
    Logs {
        service: Option<String>,
        /// Shows the last lines and ends
        #[arg(long)]
        no_follow: bool,
        /// It follows anyway; some people type it out of habit
        #[arg(short, long, hide = true, conflicts_with = "no_follow")]
        follow: bool,
        #[arg(short = 'n', long, default_value_t = 200)]
        lines: u32,
    },
    /// Brings a signed release live without a failed request
    Deploy {
        /// sha256:… as the image workflow prints it
        #[arg(required_unless_present_any = ["same", "infra"])]
        digest: Option<String>,
        /// The live release again, so that it reads changed settings
        #[arg(long, conflicts_with = "digest")]
        same: bool,
        /// nginx, cloudflared and Litestream may start again too; about 10 seconds without answers
        #[arg(long)]
        infra: bool,
        /// Goes on although something is wrong in the database, for a release that repairs it
        #[arg(long)]
        accept_faults: bool,
        /// How long the new server is watched before the old one stops
        #[arg(long, value_name = "SECONDS", default_value_t = drive::WATCH_SECONDS, hide = true)]
        watch: u64,
    },
    /// Goes back to the release before, or to one that `pins` lists
    Rollback {
        digest: Option<String>,
        #[arg(long, value_name = "SECONDS", default_value_t = drive::WATCH_SECONDS, hide = true)]
        watch: u64,
    },
    /// Releases that were live here, and the images of the other containers
    Pins,
    /// Makes an encrypted copy of the database and sends it away
    Backup,
    /// Puts a copy in the place of the database; without a file it lists the copies
    Restore {
        /// A path on this machine, the name of a copy in the second place, or the word continuous
        file: Option<String>,
        /// The state of a moment, only from the continuous copy: --at 2026-12-23T14:05
        #[arg(long, value_name = "TIME", requires = "file")]
        at: Option<String>,
        /// The only operator who can sign in afterwards; without it you are asked
        #[arg(long)]
        operator: Option<String>,
        /// File with the private key; without it the key is typed in
        #[arg(long)]
        key_file: Option<PathBuf>,
        /// Does not ask
        #[arg(long)]
        yes: bool,
        /// Goes on although something was wrong in the database that the copy comes from
        #[arg(long)]
        accept_faults: bool,
    },
    /// Restores the newest copy into a scratch folder and checks it
    Drill {
        /// Also opens the nightly copy, with the private key in this file
        #[arg(long)]
        key_file: Option<PathBuf>,
    },
    /// Checks every promise of the service. Exit code 0: good, 1: a fault, 2: only the owner's list is open
    Verify {
        /// Only what needs no tunnel, no tailnet and no key
        #[arg(long, conflicts_with = "owner")]
        local: bool,
        /// Only what the owner has to do once
        #[arg(long)]
        owner: bool,
    },
    /// One look at everything, with a message to the operators when something is wrong (a timer calls it)
    Watch,
    /// Deploys the newest signed release, if there is one (blance-agent.service calls it)
    Agent {
        #[arg(long, value_name = "SECONDS", default_value_t = drive::WATCH_SECONDS, hide = true)]
        watch: u64,
    },
    /// The settings file
    Env {
        #[command(subcommand)]
        command: EnvCommand,
    },
    /// Answers customers with "back soon": on or off
    Maintenance {
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
    /// Runs a command of the server itself, such as: operator invite sari
    Server {
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// The address of the operator console
    OpsUrl,
    /// What took the place of an old make target
    RunAsHelp { name: String },
}

#[derive(Debug, Subcommand)]
enum EnvCommand {
    /// Lists everything that is wrong or missing in .env
    Check,
    /// Makes a pair of keys for copies and shows it once
    NewBackupKey,
    /// Compares your paper with the backup key in .env
    ConfirmBackupKey,
    /// Compares your paper with the master key of the server
    ConfirmMasterKey,
}

impl Cli {
    pub fn run(self) -> Result<i32> {
        let ctl = Ctl::real(Layout::at(&self.dir))?;
        self.command.run(&ctl)
    }
}

/// Everything but these needs root: they read `.env` or talk to Docker.
fn needs_root(command: &Command) -> bool {
    !matches!(command, Command::RunAsHelp { .. } | Command::OpsUrl | Command::Env { command: EnvCommand::NewBackupKey })
}

impl Command {
    fn run(self, ctl: &Ctl) -> Result<i32> {
        if needs_root(&self) && !rustix::process::geteuid().is_root() {
            return Err(Trouble::new("Only root may do this.").next("The same command with sudo in front"));
        }
        let done = |result: Result<()>| result.map(|()| 0);
        match self {
            Self::Init => done(machine::init(ctl)),
            Self::Up => done(machine::up(ctl)),
            Self::Down => done(machine::down(ctl)),
            Self::Restart { service, new_copy } => done(machine::restart(ctl, &service, new_copy)),
            Self::Status => done(machine::status(ctl)),
            Self::Ps => done(machine::ps(ctl)),
            Self::Logs { service, no_follow, lines, .. } => machine::logs(ctl, service.as_deref(), !no_follow, lines),
            Self::Deploy { digest, infra, accept_faults, watch, .. } => {
                done(deploy(ctl, digest.as_deref(), infra, accept_faults, watch))
            }
            Self::Rollback { digest, watch } => done(drive::rollback(ctl, digest.as_deref(), watch)),
            Self::Pins => done(machine::pins(ctl)),
            Self::Backup => done(backup::now(ctl)),
            Self::Restore { file: None, .. } => done(backup::list(ctl)),
            Self::Restore { file: Some(file), at, operator, key_file, yes, accept_faults } => {
                let wish = Wish { file, at, operator: operator.unwrap_or_default(), key_file, yes, accept_faults };
                done(backup::restore::restore(ctl, &wish))
            }
            Self::Drill { key_file } => done(backup::drill::drill(ctl, key_file.as_deref())),
            Self::Verify { local, owner } => verify::run(
                ctl,
                if local {
                    Scope::Local
                } else if owner {
                    Scope::Owner
                } else {
                    Scope::All
                },
            ),
            Self::Watch => done(watch::once(ctl)),
            Self::Agent { watch } => done(watch::agent(ctl, watch)),
            Self::Env { command } => match command {
                EnvCommand::Check => machine::env_check(ctl).map(|good| i32::from(!good)),
                EnvCommand::NewBackupKey => {
                    machine::new_backup_key(ctl);
                    Ok(0)
                }
                EnvCommand::ConfirmBackupKey => done(machine::confirm_backup_key(ctl)),
                EnvCommand::ConfirmMasterKey => machine::confirm_master_key(ctl),
            },
            Self::Maintenance { state } => done(machine::maintenance(ctl, state == "on")),
            Self::Server { args } => machine::server(ctl, &args),
            Self::OpsUrl => done(machine::ops_url(ctl)),
            Self::RunAsHelp { name } => done(machine::old_name(ctl, &name)),
        }
    }
}

/// `deploy <digest>`, `deploy --same`, `deploy --infra`. Without a digest it is the live release.
fn deploy(ctl: &Ctl, digest: Option<&str>, infra: bool, accept_faults: bool, watch_seconds: u64) -> Result<()> {
    let order = match digest {
        Some(digest) => {
            Order { kind: Kind::Deploy, release: Release::asked(digest)?, infra, accept_faults, watch_seconds }
        }
        None => {
            let state = ctl.state()?;
            let live = state
                .live_release()
                .cloned()
                .ok_or_else(|| Trouble::new("Nothing was deployed here yet.").next("blancectl deploy sha256:…"))?;
            Order { kind: Kind::Same, release: live, infra, accept_faults, watch_seconds }
        }
    };
    machine::folders(ctl)?;
    drive::deploy(ctl, order)
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory as _;

    use super::*;

    #[test]
    fn the_commands_are_well_formed() {
        Cli::command().debug_assert();
    }

    #[test]
    fn a_deploy_needs_to_know_what() {
        let parse = |args: &[&str]| Cli::try_parse_from([&["blancectl"], args].concat());
        assert!(parse(&["deploy"]).is_err());
        assert!(parse(&["deploy", "--same", "sha256:1"]).is_err());
        assert!(parse(&["deploy", "--same"]).is_ok());
        assert!(parse(&["deploy", "--infra"]).is_ok());
        assert!(parse(&["deploy", "sha256:1", "--infra"]).is_ok());
        assert!(parse(&["logs", "--follow", "core"]).is_ok());
        assert!(parse(&["server", "payments", "reconcile", "--since", "2026-12-01"]).is_ok());
        assert!(parse(&["verify", "--local", "--owner"]).is_err());
        assert!(parse(&["maintenance", "maybe"]).is_err());
    }
}
