//! Writes what the old gateway had into the new tables, in one transaction.

use std::collections::{BTreeMap, HashMap};

use blance_common::{Id, Ms, ProviderId, Secret, UserId, Usr};
use blance_money::text::{plural, rupiah};
use blance_money::{MAX_AMOUNT, Micros};
use blance_shapes::{CapPeriod, KeyKind};
use blance_store::ledger::{self, AddKey, Credit, CreditFrom, LedgerError};
use blance_store::names::{AccountState, StateBy, Wire};
use blance_store::{StoreError, Tx, places};
use blance_tiles::Slot;
use blance_vault::{Domain, Purpose};
use serde_json::json;

use super::old::{Old, OldChannel, OldKey, OldUser};
use super::{ImportError, Report, Sum};
use crate::house::catalogue::take_over;
use crate::house::keys::{network, pause};
use crate::house::text::one_line;
use crate::{Actor, Entry, audit, is_old_key, shown_parts};

/// `import_runs.source`: always the same, so that a newer copy of the same gateway is refused too.
const SOURCE: &str = "old gateway";

/// The end of a key without an end, there.
const NEVER: i64 = -1;

pub(super) fn all(tx: &Tx, old: &Old, unit: i64, loopback: bool) -> Result<Report, ImportError> {
    let sql = "SELECT EXISTS (SELECT 1 FROM import_runs WHERE source = ?1)";
    if tx.prepare_cached(sql)?.query_row([SOURCE], |r| r.get(0))? {
        return Err(ImportError::Again);
    }
    let names = names(tx, &old.users)?;
    no_same_keys(old)?;
    let mut run = Run { tx, unit, remarks: Vec::new(), users: HashMap::new(), used: HashMap::new() };
    let staff = old.others.iter().filter(|other| other.is_staff).count();
    if staff > 0 {
        let staff = plural(u64::try_from(staff).unwrap_or(u64::MAX), "administrator", "administrators");
        run.say(format!("Not imported: {staff}. Invite operators anew."));
    }
    // An administrator is named only when something of value is left behind.
    for other in old.others.iter().filter(|other| !other.is_staff || other.quota > 0 || other.keys > 0) {
        let (balance, keys) = (Micros::new(run.amount(other.quota)), plural(other.keys.unsigned_abs(), "key", "keys"));
        run.say(format!(
            "Not imported, because this is not the account of a customer: {} (number {}), with {} and {keys}.",
            other.name,
            other.id,
            rupiah(balance)
        ));
    }
    for (user, name) in old.users.iter().zip(names) {
        run.user(user, &name)?;
    }
    let mut left_out = 0;
    for key in &old.keys {
        left_out += i64::from(!run.key(key)?);
    }
    let mut providers = 0;
    for channel in &old.channels {
        providers += u32::from(run.channel(channel, loopback)?);
    }
    if !old.open_payments.is_empty() {
        run.say(format!(
            "The old payment service has unfinished payments. Finish them there, or add the credit by hand: {}.",
            old.open_payments.join(", ")
        ));
    }
    let remarks = run.remarks;
    let count = |sql: &str| -> Result<i64, StoreError> { Ok(tx.query_row(sql, (), |r| r.get(0))?) };
    let positive: i128 = old.users.iter().map(|user| i128::from(user.quota.max(0)) * i128::from(unit)).sum();
    Ok(Report {
        committed: false,
        accounts: Sum {
            old: i64::try_from(old.users.len()).unwrap_or(i64::MAX),
            new: count("SELECT count(*) FROM users WHERE old_gateway_id IS NOT NULL")?,
        },
        keys: Sum {
            old: i64::try_from(old.keys.len()).unwrap_or(i64::MAX) - left_out,
            new: count(
                "SELECT count(*) FROM api_keys k JOIN users u ON u.id = k.user_id
                 WHERE u.old_gateway_id IS NOT NULL AND k.state <> 'deleted'",
            )?,
        },
        balance: Sum {
            old: i64::try_from(positive).unwrap_or(i64::MAX),
            new: count(
                "SELECT coalesce(sum(w.balance), 0) FROM wallets w JOIN users u ON u.id = w.user_id
                 WHERE u.old_gateway_id IS NOT NULL",
            )?,
        },
        providers,
        remarks,
    })
}

/// Refuses a second import from now on.
pub(super) fn remember(tx: &Tx, report: &Report) -> Result<(), StoreError> {
    let text = json!(report).to_string();
    tx.execute("INSERT INTO import_runs (source, at, report) VALUES (?1, ?2, ?3)", (SOURCE, tx.now(), text))?;
    let mut entry = Entry::new(Actor::Host("import"), "import.done", ("import", SOURCE));
    entry.after =
        Some(json!({"accounts": report.accounts.new, "keys": report.keys.new, "providers": report.providers}));
    audit(tx, &entry)
}

/// The new user names, in the order of `users`. Two that become the same by small letters stop everything: nobody can say
/// whose name it is.
fn names(tx: &Tx, users: &[OldUser]) -> Result<Vec<String>, ImportError> {
    let mut by_name: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut names = Vec::with_capacity(users.len());
    for user in users {
        let mut name = one_line(&user.name.to_lowercase(), 40);
        if name.is_empty() {
            name = format!("customer-{}", user.id);
        }
        by_name.entry(name.clone()).or_default().push(format!("{} (number {})", user.name, user.id));
        names.push(name);
    }
    let sql = "SELECT username FROM users WHERE username = ?1";
    for name in &names {
        if tx.prepare_cached(sql)?.exists([name])? {
            by_name.entry(name.clone()).or_default().push("an account that is here already".to_owned());
        }
    }
    let same: Vec<String> = by_name.into_values().filter(|who| who.len() > 1).map(|who| who.join(" and ")).collect();
    if same.is_empty() { Ok(names) } else { Err(ImportError::SameNames(same.join("; "))) }
}

/// A key as customers use it. The old gateway kept it without `sk-`.
fn whole(old: &OldKey) -> Secret<String> {
    let text = old.key.expose();
    Secret::new(if text.starts_with("sk-") { text.clone() } else { format!("sk-{text}") })
}

/// Refuses two keys with the same text: nobody can say who pays for its requests.
fn no_same_keys(old: &Old) -> Result<(), ImportError> {
    let owners: HashMap<i64, &str> = old.users.iter().map(|user| (user.id, user.name.as_str())).collect();
    let mut first: HashMap<String, &OldKey> = HashMap::new();
    let mut same = Vec::new();
    let named = |key: &OldKey| {
        let owner = owners.get(&key.user).copied().unwrap_or_default();
        format!("{} of {owner} (number {})", key.name, key.id)
    };
    for key in &old.keys {
        if let Some(other) = first.insert(whole(key).expose().clone(), key) {
            same.push(format!("{} and {}", named(other), named(key)));
        }
    }
    if same.is_empty() { Ok(()) } else { Err(ImportError::SameKeys(same.join("; "))) }
}

struct Run<'t> {
    tx: &'t Tx,
    /// Micro-rupiah for one old unit.
    unit: i64,
    remarks: Vec<String>,
    /// Old number to new row and name.
    users: HashMap<i64, (UserId, String)>,
    /// Keys each customer has so far: the number of the next tile.
    used: HashMap<UserId, Vec<Slot>>,
}

impl Run<'_> {
    fn say(&mut self, remark: String) {
        self.remarks.push(remark);
    }

    fn amount(&self, units: i64) -> i64 {
        units.saturating_mul(self.unit)
    }

    fn user(&mut self, old: &OldUser, name: &str) -> Result<(), ImportError> {
        let tx = self.tx;
        let user: UserId = tx.query_row("SELECT coalesce(max(id), 0) + 1 FROM users", (), |r| r.get(0))?;
        let id = Id::<Usr>::random();
        if name != old.name {
            self.say(format!("The user name {} is written {name} here.", old.name));
        }
        let password = old.password.expose();
        let is_known = ["$argon2id$", "$2a$", "$2b$", "$2y$"].iter().any(|kind| password.starts_with(kind));
        if !is_known {
            self.say(format!("{name} has no password that works here. Make a link for the first password."));
        }
        let password = is_known
            .then(|| tx.seal(Purpose::Customer, &places::user_password(user), password.as_bytes()))
            .transpose()?;
        let email = Some(old.email.trim().to_lowercase()).filter(|text| text.contains('@'));
        let hash = email.as_ref().map(|email| tx.vault().mac(Domain::Email, email.as_bytes()));
        let is_taken = match hash {
            Some(hash) => tx.prepare_cached("SELECT 1 FROM users WHERE email_key = ?1")?.exists([hash])?,
            None => false,
        };
        if is_taken {
            self.say(format!("The address of {name} belongs to another account already and was left out."));
        }
        let (email, hash) = (email.filter(|_| !is_taken), hash.filter(|_| !is_taken));
        let sealed =
            email.map(|email| tx.seal(Purpose::Customer, &places::user_email(user), email.as_bytes())).transpose()?;
        let state = if old.is_disabled { AccountState::Frozen } else { AccountState::Active };
        if old.is_disabled {
            self.say(format!("{name} was disabled and is on hold here."));
        }
        let at = |seconds: i64| (seconds > 0).then(|| Ms::new(seconds.saturating_mul(1_000)));
        let shown = one_line(&old.display_name, 60);
        tx.prepare_cached(
            "INSERT INTO users (id, public_id, username, display_name, email_enc, email_key, password_enc, state, state_at,
                                state_reason, remark, old_gateway_id, created_at, last_sign_in_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        )?
        .execute(rusqlite::params![
            user,
            id,
            name,
            shown,
            sealed,
            hash,
            password,
            state,
            old.is_disabled.then(|| tx.now()),
            old.is_disabled.then_some("disabled in the old gateway"),
            old.remark,
            old.id,
            at(old.created_at).unwrap_or(tx.now()),
            // An account without a password must still be able to get a first one.
            at(old.last_login_at).filter(|_| is_known),
        ])?;
        ledger::open_wallet(tx, user)?;
        self.balance(old, name, user)?;
        self.users.insert(old.id, (user, name.to_owned()));
        Ok(())
    }

    fn balance(&mut self, old: &OldUser, name: &str, user: UserId) -> Result<(), ImportError> {
        if old.quota < 0 {
            self.say(format!("{name} was {} units below zero. The balance here is Rp 0.", old.quota.unsigned_abs()));
        }
        if old.quota <= 0 {
            return Ok(());
        }
        let credit = Credit {
            user,
            from: CreditFrom::Import { old_id: old.id },
            amount: Micros::new(self.amount(old.quota)),
            actor: "system".to_owned(),
        };
        ledger::credit(self.tx, &credit).map(|_| ()).map_err(|error| match error {
            LedgerError::Store(error) => error.into(),
            other => ImportError::Sums(format!("the balance of {name}: {other}")),
        })
    }

    /// `false`: this key cannot be used here at all and was left out.
    fn key(&mut self, old: &OldKey) -> Result<bool, ImportError> {
        let Some((user, owner)) = self.users.get(&old.user).cloned() else { return Ok(false) };
        let secret = whole(old);
        let mut name = one_line(&old.name, 50);
        if name.is_empty() {
            name = format!("Key {}", old.id);
        }
        let who = format!("The key {name} of {owner}");
        if !is_old_key(secret.expose()) {
            self.say(format!("{who} does not have the usual form and was left out."));
            return Ok(false);
        }
        let limits = self.limits(old, &who);
        if old.expires_at < 1 && old.expires_at != NEVER {
            self.say(format!("{who} had ended in the old gateway, without a date. It has expired here."));
        }
        let expires_at = (old.expires_at != NEVER).then(|| Ms::new(old.expires_at.max(1).saturating_mul(1_000)));
        let (shown_prefix, shown_last4) = shown_parts(secret.expose());
        let tiles = self.used.entry(user).or_default();
        let tile = Slot::free(tiles);
        tiles.push(tile);
        let add = AddKey {
            id: Id::random(),
            user,
            kind: KeyKind::Normal,
            name,
            tile: tile.0,
            secret,
            shown_prefix,
            shown_last4,
            cap: limits.cap,
            period: CapPeriod::Total,
            expires_at,
            models: limits.models,
            addresses: limits.addresses,
            device: None,
            token: None,
            spent: limits.spent,
        };
        let row = ledger::add_key(self.tx, &add)?;
        if let Some(why) = limits.paused {
            pause(self.tx, row, add.id, StateBy::System, Some(why))?;
        }
        Ok(true)
    }

    /// Cap, models and addresses. What cannot be read never makes a key wider: it is paused then.
    fn limits(&mut self, old: &OldKey, who: &str) -> Limits {
        let (cap, spent) = (self.amount(old.remain.saturating_add(old.used)), self.amount(old.used.max(0)));
        let mut limits = Limits {
            cap: Micros::new(cap.max(spent)).max(Micros::rupiah(1)).min(MAX_AMOUNT),
            spent: Micros::new(spent),
            models: None,
            addresses: None,
            paused: (old.status == 2).then_some("paused in the old gateway"),
        };
        if old.is_unlimited {
            self.say(format!("{who} had no limit. It is paused until its owner sets a cap."));
            (limits.cap, limits.paused) = (Micros::rupiah(1).max(limits.spent), Some("it had no cap"));
        } else if cap <= 0 {
            self.say(format!("{who} had nothing left and nothing spent. It is paused with a cap of Rp 1."));
            limits.paused = Some("its cap was 0");
        } else if old.remain < 0 {
            self.say(format!("{who} has spent more than its limit. It is at its cap here."));
        }
        if let Some(models) = &old.models {
            let mut list: Vec<String> =
                models.split(',').map(|m| m.trim().to_owned()).filter(|m| !m.is_empty()).collect();
            list.sort_unstable();
            list.dedup();
            if list.is_empty() || list.len() > 200 {
                self.say(format!("{who} has a list of models that cannot be used here. It is paused."));
                limits.paused = Some("its list of models could not be read");
                list.truncate(200);
            }
            limits.models = (!list.is_empty()).then_some(list);
        }
        let lines: Vec<&str> = old.addresses.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
        if !lines.is_empty() {
            let mut nets: Vec<String> = lines.iter().filter_map(|l| network(l).ok()).map(|n| n.to_string()).collect();
            nets.sort_unstable();
            nets.dedup();
            if nets.len() < lines.len() && lines.iter().any(|line| network(line).is_err()) || nets.len() > 50 {
                self.say(format!("{who} has an address that cannot be read. It is paused."));
                limits.paused = Some("one of its addresses could not be read");
                nets.truncate(50);
            }
            limits.addresses = (!nets.is_empty()).then_some(nets);
        }
        if !["", "default"].contains(&old.group.as_str()) {
            self.say(format!("{who} was in the group {}. There is one price for everybody here.", old.group));
        }
        limits
    }

    fn channel(&mut self, old: &OldChannel, loopback: bool) -> Result<bool, ImportError> {
        // The numbers of the old gateway: 14 speaks Anthropic's format, 1 is OpenAI itself.
        let (wire, usual) = match old.kind {
            14 => (Wire::Anthropic, "https://api.anthropic.com"),
            1 => (Wire::OpenAi, "https://api.openai.com"),
            _ => (Wire::OpenAi, ""),
        };
        let address = if old.base_url.trim().is_empty() { usual } else { old.base_url.trim() };
        let name = if old.name.trim().is_empty() { "Imported provider" } else { old.name.trim() };
        let keys: Vec<Secret<String>> = old
            .key
            .expose()
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(|line| Secret::new(line.to_owned()))
            .collect();
        let taken: Result<Result<ProviderId, String>, StoreError> =
            self.tx.attempt(|tx| take_over(tx, name, wire, address, &keys, loopback));
        match taken? {
            Ok(_) => {
                self.say(format!(
                    "The provider {name} is here, switched off. Its keys stood in clear text: replace them."
                ));
                Ok(true)
            }
            Err(why) => {
                self.say(format!("The provider {name} was left out: {why}"));
                Ok(false)
            }
        }
    }
}

struct Limits {
    cap: Micros,
    spent: Micros,
    models: Option<Vec<String>>,
    addresses: Option<Vec<String>>,
    /// Why the key does not work until somebody has looked at it.
    paused: Option<&'static str>,
}
