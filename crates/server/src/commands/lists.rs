use anyhow::{Context as _, bail};
use blance_accounts::{AuditHead, Operator, verify_audit};
use blance_common::{Stop, Zone};
use blance_pay::Pay;
use blance_shapes::OrderState;
use blance_store::names::Listed as _;
use blance_views::ops::{OrderFilter, orders as list_orders};
use clap::Subcommand;

use super::host::{Host, table, when};
use super::say;
use crate::settings::Folders;

#[derive(Subcommand)]
pub(super) enum Audit {
    /// Follows the chain of the log from its first line to its last
    Verify {
        /// The end of the log as it was noted earlier: shows whether lines were cut off since
        #[arg(long)]
        head: Option<AuditHead>,
    },
}

#[derive(Subcommand)]
pub(super) enum Orders {
    /// The newest payments
    List {
        /// Only this state, for example pending or needs_review
        #[arg(long)]
        state: Option<String>,
        /// A payment number, the provider's number, or a customer's name
        #[arg(long, default_value = "")]
        find: String,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
}

#[derive(Subcommand)]
pub(super) enum Payments {
    /// Compares our payments with the lists of the providers, as after a restore
    Reconcile {
        /// The first day, for example 2026-12-23
        #[arg(long)]
        since: String,
    },
}

pub(super) async fn audit(folders: &Folders, what: Audit) -> anyhow::Result<()> {
    let Audit::Verify { head } = what;
    let host = Host::open(folders).await?;
    let (problem, end) = host.store.read(move |c| verify_audit(c, head.as_ref())).await?;
    host.close().await?;
    if let Some(problem) = problem {
        bail!("{problem}");
    }
    match end {
        Some(end) => say(format!("The log is whole. Its end: {end}")),
        None => say("The log is empty."),
    }
}

pub(super) async fn orders(folders: &Folders, what: Orders) -> anyhow::Result<()> {
    let Orders::List { state, find, limit } = what;
    let state = state.map(|text| OrderState::read(&text).with_context(|| format!("There is no state \"{text}\".")));
    let filter = OrderFilter { state: state.transpose()?, text: find, ..OrderFilter::default() };
    let host = Host::open(folders).await?;
    let part = host.store.read(move |c| list_orders(c, &Operator::at_the_machine(), &filter, None, limit)).await?;
    host.close().await?;
    let rows: Vec<Vec<String>> = part
        .rows
        .iter()
        .map(|row| {
            let payment = &row.payment;
            vec![
                payment.id.to_string(),
                when(payment.started_at),
                payment.state.as_str().to_owned(),
                payment.provider.as_str().to_owned(),
                payment.amount_idr.to_string(),
                row.customer.name.clone(),
                row.review_reason.clone().or_else(|| row.alert.clone()).unwrap_or_default(),
            ]
        })
        .collect();
    if rows.is_empty() {
        return say("There is no payment like this.");
    }
    say(table(&["PAYMENT", "TIME", "STATE", "PROVIDER", "RUPIAH", "CUSTOMER", "TO DO"], &rows))
}

pub(super) async fn payments(folders: &Folders, what: Payments) -> anyhow::Result<()> {
    let Payments::Reconcile { since } = what;
    let from = blance_views::day(&Zone::jakarta(), &since).context("--since is a day such as 2026-12-23")?;
    let host = Host::open(folders).await?;
    let stop = Stop::new();
    let deps = blance_pay::Deps { store: host.store.clone(), config: host.settings.pay.clone(), stop: stop.clone() };
    let report = Pay::new(deps)?.reconcile(from).await?;
    stop.now();
    stop.wait(std::time::Duration::from_secs(30)).await;
    host.close().await?;

    let ours = &report.orders;
    say(format!(
        "Our open and late payments: {} asked, {} credited, {} put aside to decide, {} expired, {} failed, {} without an answer.",
        ours.asked, ours.credited, ours.review, ours.expired, ours.failed, ours.unanswered
    ))?;
    say(format!("In the lists of the providers: {} payments, {} of them were new here.", report.listed, report.found))?;
    for unknown in &report.unknown {
        say(format!("Not in our database: {unknown}. Decide it in the console under Money, Unknown payments."))?;
    }
    for provider in &report.without_list {
        say(format!("{} has no list: compare its portal by hand.", provider.as_str()))?;
    }
    match report.problems.first() {
        None => Ok(()),
        Some(_) => bail!("The comparison is not complete: {}", report.problems.join("; ")),
    }
}
