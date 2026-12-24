//! "Needs you": every cause as one row, with what it is, since when, and one thing to do.

use blance_accounts::people::MailState;
use blance_common::Ms;
use blance_money::Micros;
use blance_store::jobs;
use blance_store::names::{PayMode, PayProvider};
use blance_views::ops::{self, Task};
use serde::Serialize;

use super::rows::{house, job, model, money, provider, switch};
use crate::desk::Desk;
use crate::fault::Fault;
use crate::service::health::trouble;
use crate::{Ops, words};

/// The part of the console where a task is done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    House,
    Money,
    Service,
}

/// What comes first: the first steps of a new service, what broke by itself, money to decide, things with a date, what
/// operators have stopped themselves, and what the settings file says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Rank {
    First,
    Broken,
    Money,
    Due,
    Own,
    Settings,
}

/// A row of the list.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Need {
    #[serde(skip)]
    pub(super) place: Place,
    #[serde(skip)]
    pub(super) rank: Rank,
    pub(super) level: &'static str,
    pub head: String,
    pub(super) detail: String,
    /// The code of an error, for its words in the template.
    pub(super) code: Option<String>,
    #[serde(rename = "amount_idr_micro")]
    pub(super) amount: Option<Micros>,
    #[serde(rename = "at")]
    pub(super) since: Option<Ms>,
    /// What stands before the time: `since`, `last`, `due`, `on`.
    pub(super) before: &'static str,
    /// Where the repair is. `None`: only an owner can do it.
    pub href: Option<String>,
    /// The button does it at once, so it is a form.
    pub(super) is_post: bool,
    pub action: String,
    #[serde(skip)]
    pub(super) is_owners: bool,
}

impl Need {
    pub(super) fn new(
        (place, rank): (Place, Rank),
        head: impl Into<String>,
        detail: impl Into<String>,
        href: impl Into<String>,
        action: impl Into<String>,
    ) -> Self {
        Self {
            place,
            rank,
            level: "near",
            head: head.into(),
            detail: detail.into(),
            code: None,
            amount: None,
            since: None,
            before: "since",
            href: Some(href.into()),
            is_post: false,
            action: action.into(),
            is_owners: false,
        }
    }

    pub(super) fn stopped(self) -> Self {
        Self { level: "stopped", ..self }
    }

    /// The repair is for owners. Staff read whom to ask.
    pub(super) fn owners(self) -> Self {
        Self { is_owners: true, ..self }
    }

    pub(super) fn amount(self, amount: Micros) -> Self {
        Self { amount: Some(amount), ..self }
    }

    pub(super) fn time(self, before: &'static str, at: Option<Ms>) -> Self {
        Self { before, since: at, ..self }
    }

    pub(super) fn is_urgent(&self) -> bool {
        self.level == "stopped"
    }
}

/// Whether a job is told about by a task of its own already.
fn has_task(job: &str, tasks: &[Task], is_mail_off: bool) -> bool {
    match job {
        "backup" => tasks.iter().any(|t| matches!(t, Task::BackupOld { .. })),
        "drill" => tasks.iter().any(|t| matches!(t, Task::DrillOld { .. })),
        "payments" => tasks.iter().any(|t| matches!(t, Task::PaymentsSilent { .. })),
        "ledger_check" => tasks.iter().any(|t| matches!(t, Task::LedgerFailed { .. })),
        "mail" => is_mail_off || tasks.iter().any(|t| matches!(t, Task::MailFailing { .. })),
        _ => false,
    }
}

/// Everything that needs somebody, the most urgent first.
pub(super) async fn needs(desk: &Desk, tasks: &[Task]) -> Result<Vec<Need>, Fault> {
    let is_mail_off = desk.ops.accounts.mail_state().await? == MailState::Off;
    let has_address = desk.ops.accounts.has_ops_email();
    let is_failing = is_mail_off || tasks.iter().any(|task| matches!(task, Task::MailFailing { .. }));
    let (runs, now) = (desk.ask(|c, _| jobs::all(c)).await?, desk.now());
    let mut needs: Vec<Need> = tasks
        .iter()
        // While mail is off nothing can go out: the warning of the settings file says that once.
        .filter(|task| !(is_mail_off && matches!(task, Task::MailFailing { .. })))
        // With an address for operators their messages leave as mails, and wait when mails do.
        .filter(|task| !(has_address && is_failing && matches!(task, Task::MessagesWait { .. })))
        .filter_map(|task| match task {
            Task::SwitchSet { switch: s, models } => Some(switch(desk, s, models)),
            task => provider(task).or_else(|| model(task)).or_else(|| money(task)).or_else(|| house(task, now)),
        })
        .collect();
    let troubles = runs.iter().filter_map(|run| trouble(run, now));
    needs.extend(troubles.filter(|t| !has_task(&t.job, tasks, is_mail_off)).map(|t| job(&t)));
    let file = "Set in the settings file on the machine.";
    needs.extend(warnings(&desk.ops).await?.iter().map(|text| {
        let kind = (Place::House, Rank::Settings);
        Need::new(kind, text.trim_end_matches('.'), file, "/service/settings#checks", "See the settings")
    }));
    if is_mail_off {
        let need = Need::new((Place::House, Rank::Broken), OFF, file, "/service/settings#mail", "Switch mail on");
        needs.push(need.stopped());
    }
    needs.sort_by_key(|need| (need.rank, !need.is_urgent()));
    if !desk.is_owner() && needs.iter().any(|need| need.is_owners) {
        let ask = format!("An owner has to do this: {}.", desk.owners().await?);
        for need in needs.iter_mut().filter(|need| need.is_owners) {
            (need.href, need.is_post) = (None, false);
            need.action.clone_from(&ask);
        }
    }
    Ok(needs)
}

/// What a switched-off mail means.
const OFF: &str = "Mail is switched off, so nobody can sign up or reset a password";

/// What only the settings file knows, not the database: sandbox modes and odd combinations.
pub(crate) async fn warnings(ops: &Ops) -> Result<Vec<String>, Fault> {
    let config = ops.pay.config();
    let mut out: Vec<String> = [PayProvider::Tripay, PayProvider::Duitku, PayProvider::Oxapay]
        .into_iter()
        .filter(|p| config.mode(*p) == Some(PayMode::Sandbox))
        .map(|p| format!("{} runs in sandbox mode, so payments there are not real money", words::pay_provider(p)))
        .collect();
    out.extend(config.warnings().iter().chain(&ops.config.warnings).cloned());
    Ok(out)
}

/// The tasks of the database, without the sums of Today.
pub(super) async fn tasks(desk: &Desk) -> Result<Vec<Task>, Fault> {
    desk.ask(ops::waiting).await
}
