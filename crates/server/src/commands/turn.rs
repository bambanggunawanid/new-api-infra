use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context as _, bail};
use blance_store::{StoreError, jobs, leases};
use tokio::time::{Instant, sleep};

use super::host::Host;
use super::{Fact, checks, say};
use crate::doors::Readiness;
use crate::probe::{Asker, Door};
use crate::settings::{self, Folders};

/// `take-active`: the server of this container gets the regular work, and the one that had it stops with it. Returns when
/// this one has noticed.
pub(super) async fn take(folders: &Folders) -> anyhow::Result<()> {
    let asker = Asker::new(&settings::load(folders)?)?;
    // Whether it has the work already does not matter: that can be over in the next moment, and giving it twice is once.
    let instance = ask(&asker).await?.instance;
    let host = Host::open(folders).await?;
    host.store.write(move |tx| leases::make_active(tx, &instance)).await.map_err(|error: StoreError| error)?;
    host.close().await?;
    let end = Instant::now() + Duration::from_secs(15);
    while !ask(&asker).await?.active {
        if Instant::now() > end {
            bail!("This server was given the regular work, but it has not noticed.");
        }
        sleep(Duration::from_millis(100)).await;
    }
    Ok(())
}

async fn ask(asker: &Asker) -> anyhow::Result<Readiness> {
    let answer = asker.get(Door::Ops, "/readyz").await?;
    let state: Readiness = serde_json::from_str(answer["body"].as_str().unwrap_or_default())
        .context("The server of this container did not say who it is")?;
    match state.problem {
        Some(problem) => bail!("The server of this container is not ready: {problem}."),
        None => Ok(state),
    }
}

pub(super) async fn backup(folders: &Folders, file: PathBuf) -> anyhow::Result<()> {
    let host = Host::open(folders).await?;
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder).with_context(|| format!("The folder {} cannot be made", folder.display()))?;
    }
    host.store.backup_into(file).await?;
    host.close().await
}

/// What `blancectl` looked at on the machine: the page Today warns when it is old or bad.
pub(super) async fn record(folders: &Folders, name: Fact, data: &str, error: Option<String>) -> anyhow::Result<()> {
    let data = checks::object(data)?;
    if data.to_string().len() > 10_000 {
        bail!("--data is longer than 10.000 characters.");
    }
    let name = match name {
        Fact::Backup => "backup",
        Fact::Drill => "drill",
        Fact::Disk => "disk",
        Fact::Replica => "replica",
    };
    let host = Host::open(folders).await?;
    let written = host.store.write(move |tx| jobs::finished(tx, name, error.as_deref(), Some(&data)));
    written.await?;
    host.close().await?;
    say(format!("Noted: {name}."))
}
