//! What the server and Docker say.

use std::time::Duration;

use super::{Facts, Look, Verdict};
use crate::accesslog::{Rate, count};
use crate::backup::{self, continuous};
use crate::deploy::{route, smoke};
use crate::layout::Slot;
use crate::release::is_digest;
use crate::time::long;

pub fn ready(look: &Look<'_>) -> Verdict {
    let Some((slot, release)) = look.state.live.zip(look.state.live_release()) else {
        return Verdict::fail("Nothing runs here yet.", "blancectl deploy <digest>");
    };
    match smoke::get(look.ctl, slot, "ops", "/readyz", None) {
        Ok(page) if page.status == 200 => Verdict::pass(format!("{}, slot {}", release.short(), slot.name())),
        Ok(page) => Verdict::fail(
            format!("not ready ({}): {}", page.status, smoke::first_line(&page.body)),
            format!("blancectl logs {}", slot.service()),
        ),
        Err(error) => Verdict::trouble(&error, "blancectl logs"),
    }
}

pub fn containers(look: &Look<'_>) -> Verdict {
    let mut wanted = vec!["edge-proxy", "ops-proxy", "cloudflared"];
    wanted.extend(look.state.live.map(Slot::service));
    let waits = continuous::waits(look.ctl, look.settings).unwrap_or_else(Some);
    let elsewhere = continuous::elsewhere(look.ctl, look.settings).unwrap_or_else(Some);
    if look.settings.host.replica && waits.is_none() {
        wanted.push("litestream");
    }
    if look.settings.host.bot {
        wanted.push("bot");
    }
    let mut problems = Vec::new();
    for name in &wanted {
        match look.container(name) {
            None => problems.push(format!("{name} is missing")),
            Some(c) if !c.healthy() => problems.push(format!("{name} is {} {}", c.status, c.health).trim().to_owned()),
            Some(c) => {
                let up = c.started.map_or(Duration::MAX, |at| look.ctl.time.now().since(at));
                if c.restarts > 0 && up < Duration::from_mins(5) {
                    problems.push(format!("{name} started again {} times, last {} ago", c.restarts, long(up)));
                }
            }
        }
    }
    if let Some(why) = waits.or(elsewhere).filter(|_| problems.is_empty()) {
        return Verdict::warn(why.what, why.next.unwrap_or_default());
    }
    Verdict::of(&problems, format!("{} are healthy", wanted.join(", ")), "blancectl up, then blancectl logs <name>")
}

/// PAR-327, PAR-340
pub fn pins(look: &Look<'_>) -> Verdict {
    let floating: Vec<String> = look
        .containers
        .iter()
        .filter(|c| !c.image.split_once('@').is_some_and(|(_, digest)| is_digest(digest)))
        .map(|c| format!("{} runs {}", c.service, c.image))
        .collect();
    if !floating.is_empty() {
        return Verdict::fail(floating.join("; "), "blancectl deploy --infra");
    }
    let live = look.state.live.and_then(|slot| look.container(slot.service()));
    if let (Some(container), Some(release)) = (live, look.state.live_release())
        && !container.image.ends_with(&release.digest)
    {
        return Verdict::fail("The live container is not the release in state.json.", "blancectl deploy --same");
    }
    Verdict::pass("every container runs from a digest")
}

/// Runs a check on the facts, or says why there are none.
fn with(look: &Look<'_>, check: impl FnOnce(&Facts) -> Option<Verdict>) -> Verdict {
    match &look.facts {
        Ok(facts) => check(facts).unwrap_or_else(|| {
            Verdict::warn("this server version does not report it", "Check it in the operator console, Service, Health")
        }),
        Err(error) => Verdict::trouble(error, "blancectl logs"),
    }
}

pub fn payments(look: &Look<'_>) -> Verdict {
    with(look, |facts| {
        let pay = facts.payments.as_ref()?;
        if pay.provider == "none" && !pay.crypto {
            return Some(Verdict::warn("switched off", "Set PAY_PROVIDER in .env, then blancectl deploy --same"));
        }
        let name = if pay.crypto { format!("{} and crypto", pay.provider) } else { pay.provider.clone() };
        if !pay.ok {
            let why = pay.problem.clone().unwrap_or_else(|| "the self-check failed".to_owned());
            return Some(Verdict::fail(
                format!("{name}: {why}"),
                "blancectl env check, then the operator console, Money",
            ));
        }
        let age = pay.last_poll.map(|at| look.ctl.time.now().since(at));
        Some(match age {
            Some(age) if age > Duration::from_mins(10) => Verdict::fail(
                format!("{name}: open orders were last looked at {} ago", long(age)),
                "blancectl logs; the active server asks every minute",
            ),
            Some(age) => Verdict::pass(format!("{name}, last looked at {} ago", long(age))),
            None => Verdict::warn(format!("{name}: no order was looked at yet"), "Run this again in two minutes"),
        })
    })
}

/// PAR-342
pub fn caps(look: &Look<'_>) -> Verdict {
    with(look, |facts| {
        Some(if facts.cap_required? {
            Verdict::pass("page, account API and database refuse a key without a cap")
        } else {
            Verdict::fail("A key without a cap would be accepted.", "blancectl rollback")
        })
    })
}

pub fn database(look: &Look<'_>) -> Verdict {
    with(look, |facts| {
        let mut problems = Vec::new();
        let live = look.state.live.map(Slot::name);
        if facts.active_slot.as_deref() != live {
            problems.push(format!(
                "the background jobs run in {}, customers are in {}",
                facts.active_slot.as_deref().unwrap_or("no server"),
                live.unwrap_or("no server")
            ));
        }
        if route::current(look.ctl).ok().flatten().map(Slot::name) != live {
            problems.push("nginx sends customers to another server than state.json says".to_owned());
        }
        if facts.pending_migrations? > 0 {
            problems.push(format!("{} changes of the database are waiting", facts.pending_migrations?));
        }
        if facts.ledger_problems? > 0 {
            problems.push(format!("the ledger check found {} problems", facts.ledger_problems?));
        }
        let draining = look.state.draining.is_some() || look.state.run.is_some();
        if facts.live_servers? > 1 && !draining {
            problems.push(format!("{} servers are alive", facts.live_servers?));
        }
        Some(Verdict::of(
            &problems,
            "one active server, no waiting change, all sums agree",
            "blancectl up; for the ledger: the operator console, Today",
        ))
    })
}

/// The end of the log is kept outside of the database. Cut lines show nowhere else.
pub fn audit(look: &Look<'_>) -> Verdict {
    match backup::audit::compare(look.ctl, look.state) {
        Ok(()) => Verdict::pass("whole since the last good copy"),
        Err(error) => Verdict::trouble(&error, "Runbook, data got out"),
    }
}

/// What customers got in the last minutes. A server can be ready and fail everybody.
pub fn answers(look: &Look<'_>) -> Verdict {
    let now = look.ctl.time.now();
    // Not longer than the server runs: what went wrong before a repair is over.
    let begun = look.state.live.and_then(|slot| look.container(slot.service())?.started);
    let from = begun.unwrap_or(now).max(now.minus(Duration::from_mins(5)));
    // Only the live server: the errors of a release that has just gone back are over, and going back again helps nobody.
    let live = look.state.live.map(|slot| look.ctl.layout.app_address(slot));
    let Ok(rate) = count(&*look.ctl.files, &look.ctl.layout, from, now, live.as_deref()) else {
        return Verdict::warn("the access log cannot be read", "ls -l /opt/blance/logs/edge");
    };
    let (Rate { errors, busy, left, .. }, requests) = (rate, rate.asked());
    if rate.is_bad() {
        let what = format!("{errors} of {requests} requests of the last 5 minutes ended in an error of ours");
        return Verdict::fail(what, "blancectl logs core; blancectl rollback when it began with the last deploy");
    }
    if rate.is_closed() {
        return Verdict::warn(
            format!("{busy} of {requests} requests of the last 5 minutes were turned away with 503"),
            "blancectl server switch list; the operator console, Service, Health",
        );
    }
    if rate.is_silent() {
        return Verdict::warn(
            format!("{left} of {requests} requests of the last 5 minutes got no answer, and the customers gave up"),
            "blancectl logs core; perhaps a model maker is slow",
        );
    }
    Verdict::pass(format!("{requests} requests in 5 minutes, {errors} errors, {busy} turned away"))
}

pub fn mail(look: &Look<'_>) -> Verdict {
    with(look, |facts| {
        Some(match facts.mail.as_deref()? {
            "ok" => Verdict::pass("the last mail was accepted"),
            "off" => {
                Verdict::warn("switched off: nobody can sign up", "Set MAIL_MODE in .env, then blancectl deploy --same")
            }
            other => Verdict::fail(other, "Operator console, Service, Settings, \"Send a test mail\""),
        })
    })
}

pub fn master_key(look: &Look<'_>) -> Verdict {
    with(look, |facts| {
        Some(if facts.master_key_confirmed? {
            Verdict::pass("confirmed")
        } else {
            Verdict::open(
                "Without it a restore on a new machine is impossible.",
                "Write CORE_MASTER_KEYS on paper, then blancectl env confirm-master-key",
            )
        })
    })
}

pub fn backup_key(look: &Look<'_>) -> Verdict {
    if look.state.paper_backup_key.as_deref() == Some(look.settings.host.backup_key.as_str()) {
        Verdict::pass("confirmed for the key in .env")
    } else {
        Verdict::open("Without the private key no copy can be opened.", "blancectl env confirm-backup-key")
    }
}

pub fn approval(look: &Look<'_>) -> Verdict {
    with(look, |facts| {
        let missing = facts.unapproved_providers.as_ref()?;
        Some(if !missing.is_empty() {
            Verdict::open(
                format!("{} may serve customers only with a written approval.", missing.join(", ")),
                "Operator console, Service, Providers, Approval",
            )
        } else if facts.approved_providers? == 0 {
            Verdict::open(
                "No provider has a written approval, so customers are not served.",
                "Runbook, resale approval",
            )
        } else {
            Verdict::pass(format!("{} recorded", facts.approved_providers?))
        })
    })
}

pub fn terms(look: &Look<'_>) -> Verdict {
    with(look, |facts| {
        let mut open = Vec::new();
        if !facts.terms_published? {
            open.push("The terms have no version yet.");
        }
        if !facts.usd_rate_set? {
            open.push("The helper has no rate for the US dollar.");
        }
        Some(if open.is_empty() {
            Verdict::pass("both are set")
        } else {
            Verdict::open(open.join(" "), "Operator console, Service, Settings")
        })
    })
}
