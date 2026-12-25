use super::{Look, doors, host, inside, public};
use crate::ctl::Ctl;
use crate::trouble::Trouble;

/// Who has to act.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Something does not work.
    Service,
    /// Something that only the owner can do is open. A deploy goes on.
    Owner,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Pass,
    Warn,
    Fail,
}

/// The result of one check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub mark: Mark,
    pub class: Class,
    pub what: String,
    pub todo: Option<String>,
}

impl Verdict {
    pub fn pass(what: impl Into<String>) -> Self {
        Self { mark: Mark::Pass, class: Class::Service, what: what.into(), todo: None }
    }

    pub fn warn(what: impl Into<String>, todo: impl Into<String>) -> Self {
        Self { mark: Mark::Warn, class: Class::Service, what: what.into(), todo: Some(todo.into()) }
    }

    pub fn fail(what: impl Into<String>, todo: impl Into<String>) -> Self {
        Self { mark: Mark::Fail, class: Class::Service, what: what.into(), todo: Some(todo.into()) }
    }

    /// Something only the owner can do.
    pub fn open(what: impl Into<String>, todo: impl Into<String>) -> Self {
        Self { class: Class::Owner, ..Self::fail(what, todo) }
    }

    /// Passes when the list of problems is empty.
    pub fn of(problems: &[String], good: impl Into<String>, todo: impl Into<String>) -> Self {
        // Several questions can meet the same obstacle.
        let mut once: Vec<&str> = Vec::new();
        for problem in problems {
            if !once.contains(&problem.as_str()) {
                once.push(problem);
            }
        }
        if once.is_empty() { Self::pass(good) } else { Self::fail(once.join("; "), todo) }
    }

    pub fn trouble(error: &Trouble, todo: &str) -> Self {
        Self::fail(error.what.clone(), error.next.clone().unwrap_or_else(|| todo.to_owned()))
    }
}

/// One line of the table.
pub struct Check {
    /// The number of the runbook.
    pub id: &'static str,
    pub name: &'static str,
    pub class: Class,
    /// Works without tunnel, tailnet and key.
    pub local: bool,
    pub run: fn(&Look<'_>) -> Verdict,
}

const fn check(id: &'static str, name: &'static str, local: bool, run: fn(&Look<'_>) -> Verdict) -> Check {
    Check { id, name, class: Class::Service, local, run }
}

const fn owner(id: &'static str, name: &'static str, run: fn(&Look<'_>) -> Verdict) -> Check {
    Check { id, name, class: Class::Owner, local: false, run }
}

/// Numbers 1 to 17 are those of the old list (PAR-325); 18, the rate in three places, is gone.
pub const CHECKS: &[Check] = &[
    check("01", "server ready", true, inside::ready),
    check("02", "model API door, from inside", true, doors::api),
    check("03", "public list of models", false, public::models),
    check("04", "public streaming, both formats", false, public::streaming),
    check("05", "public call without a key", false, public::without_key),
    check("06", "tailnet, no funnel", false, host::tailnet),
    check("07", "containers", true, inside::containers),
    check("08", "backup", false, host::backup),
    check("09", "no open ports", true, host::ports),
    check("10", "reserved address", false, public::address),
    check("11", "images pinned", true, inside::pins),
    check("12", "website door, from inside", true, doors::web),
    check("13", "public website", false, public::website),
    check("14", "payments", true, inside::payments),
    check("15", "forged callbacks", true, doors::forged),
    check("16", "keys need a cap", true, inside::caps),
    check("17", "operator door", true, doors::operator),
    check("19", "database and active server", true, inside::database),
    check("20", "mail", true, inside::mail),
    check("21", "restore drill", false, host::drill),
    check("22", "disk, reboot, units", true, host::machine),
    check("23", "runner", false, host::runner),
    check("24", "audit log", true, inside::audit),
    check("25", "answers to customers", true, inside::answers),
    check("26", "firewall", false, host::firewall),
    check("27", "files with secrets", true, host::secrets),
    owner("30", "paper copy of the master key", inside::master_key),
    owner("31", "paper copy of the backup key", inside::backup_key),
    owner("32", "approval to resell", inside::approval),
    owner("33", "terms and exchange rate", inside::terms),
];

pub fn print(ctl: &Ctl, check: &Check, verdict: &Verdict) {
    let mark = match verdict.mark {
        Mark::Pass => "PASS",
        Mark::Warn => "WARN",
        Mark::Fail => "FAIL",
    };
    ctl.line(format!("{mark}  {} {:<31} {}", check.id, check.name, verdict.what.replace('\n', " ")));
    if let Some(todo) = &verdict.todo {
        ctl.line(format!("      {:<34} do: {todo}", ""));
    }
}

/// The last line and the exit code.
pub fn sum(ctl: &Ctl, verdicts: &[Verdict]) -> i32 {
    let count = |mark, class| verdicts.iter().filter(|v| v.mark == mark && v.class == class).count();
    let (faults, open) = (count(Mark::Fail, Class::Service), count(Mark::Fail, Class::Owner));
    let warnings = verdicts.iter().filter(|v| v.mark == Mark::Warn).count();
    let passed = verdicts.iter().filter(|v| v.mark == Mark::Pass).count();
    ctl.line(format!("{passed} passed, {warnings} warnings, {faults} faults, {open} open for the owner"));
    match (faults, open) {
        (0, 0) => 0,
        (0, _) => 2,
        _ => 1,
    }
}
