use std::path::PathBuf;

use blance_accounts::import::{ImportWish, Sum};
use blance_money::Micros;
use blance_money::text::rupiah_exact;
use clap::Args;

use super::host::{Host, table};
use super::say;
use crate::settings::Folders;

#[derive(Args)]
pub(super) struct Import {
    /// The database file of the old gateway
    #[arg(long)]
    from: PathBuf,
    /// The database of its payment service, to warn about payments that wait
    #[arg(long)]
    billing: Option<PathBuf>,
    /// Whole rupiah for one dollar, as the old gateway counted
    #[arg(long)]
    rate: i64,
    /// Really takes everything over; without it only the numbers are shown
    #[arg(long)]
    commit: bool,
}

pub(super) async fn run(folders: &Folders, wish: Import) -> anyhow::Result<()> {
    let host = Host::open(folders).await?;
    let Import { from, billing, rate, commit } = wish;
    let report = host.accounts.import_old(ImportWish { from, billing, rate, commit }).await?;
    host.close().await?;
    let row = |name: &str, sum: Sum, text: fn(i64) -> String| {
        let fits = if sum.fits() { "same" } else { "DIFFERENT" };
        vec![name.to_owned(), text(sum.old), text(sum.new), fits.to_owned()]
    };
    let rows = [
        row("Customers", report.accounts, |n| n.to_string()),
        row("Keys", report.keys, |n| n.to_string()),
        row("Credit", report.balance, |n| rupiah_exact(Micros::new(n))),
    ];
    say(table(&["", "OLD", "NEW", ""], &rows))?;
    say(format!("Providers, all switched off: {}", report.providers))?;
    for remark in &report.remarks {
        say(format!("- {remark}"))?;
    }
    say(if report.committed {
        "Everything was taken over."
    } else {
        "Nothing was changed. Add --commit to take it over."
    })
}
