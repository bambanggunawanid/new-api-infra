use blance_accounts::Operator;
use blance_common::{Id, Ms, UserId, Usr, Zone};
use blance_shapes::{Balance, Usage};
use blance_store::names::{AccountKind, AccountState};
use blance_store::{Conn, StoreError, facts, places};
use blance_vault::Purpose;
use rusqlite::OptionalExtension as _;
use serde::Serialize;
use serde_json::Value;

use super::health::{SwitchRow, all_switches};
use super::journal::{LedgerRow, ledger_part};
use super::log::{LogRow, newest_of};
use super::{find_customer, last_days};
use crate::Who;
use crate::keys::{KeyRow, ModelShare, by_model, load};
use crate::log::{self, Cause, Query};
use crate::payments::{self, Payment};

/// Everything about one customer (PAR-134). It never holds the secret of a key.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CustomerPage {
    #[serde(flatten)]
    pub who: Who,
    pub display_name: String,
    /// The whole address: an operator may need it to write to them.
    pub email: Option<String>,
    pub email_confirmed: bool,
    pub state: AccountState,
    pub state_reason: Option<String>,
    pub state_at: Option<Ms>,
    pub closes_at: Option<Ms>,
    pub internal: bool,
    pub country: Option<String>,
    pub kind: Option<AccountKind>,
    /// The answer to "is the owner in a restricted country". `None`: not asked yet.
    pub restricted_owner: Option<bool>,
    pub time_zone: String,
    pub language: String,
    pub terms_version: Option<String>,
    /// Limits of their own. `None`: the general ones.
    pub max_per_minute: Option<u32>,
    pub max_running: Option<u32>,
    pub risk_flags: Value,
    /// Never shown to the customer.
    pub remark: String,
    pub joined_at: Ms,
    pub last_sign_in_at: Option<Ms>,
    pub two_steps: bool,
    /// A lost second factor goes at this moment, because an operator has started its removal.
    pub two_steps_end_at: Option<Ms>,
    /// Nobody has ever signed in and there is no password: an operator can make the link for the first one.
    pub needs_first_password: bool,
    pub sessions: u32,
    pub balance: Balance,
    /// There is credit other than the welcome gift, so every model may be used.
    pub paid: bool,
    /// The provider counts every request first, because a cost was once larger than held.
    pub strict: bool,
    /// Requests and spending of the last 30 days.
    pub month: Usage,
    pub models: Vec<ModelShare>,
    pub causes: Vec<Cause>,
    pub keys: Vec<KeyRow>,
    pub latest: Vec<LogRow>,
    pub ledger: Vec<LedgerRow>,
    pub payments: Vec<Payment>,
    pub events: Vec<SecurityEvent>,
    /// Stops that are about this customer.
    pub switches: Vec<SwitchRow>,
}

/// Something that happened to the security of an account.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SecurityEvent {
    pub at: Ms,
    pub kind: String,
    pub ip: Option<String>,
    pub country: Option<String>,
    pub user_agent: Option<String>,
    pub detail: Value,
}

/// One customer.
pub fn customer(c: &Conn, _: &Operator, id: Id<Usr>) -> Result<CustomerPage, StoreError> {
    let user = find_customer(c, &id.to_string())?.ok_or(StoreError::NotFound("the customer"))?;
    let base = base(c, user)?;
    let zone = Zone::parse(&base.time_zone).unwrap_or_else(|_| super::jakarta());
    let span = last_days(c.now(), 30);
    let query = Query::new(Some(user), span);
    let mut month = Usage::default();
    for hour in log::finished(c, &query)?.values() {
        log::sum_up(&mut month, &hour.usage);
    }
    Ok(CustomerPage {
        balance: facts::balance(c, user)?,
        month,
        models: by_model(c, user, None, span)?,
        causes: log::causes(c, &query, 10)?,
        keys: load(c, user, &zone)?,
        latest: newest_of(c, user, 10)?,
        ledger: ledger_part(c, Some(user), None, 20)?.rows,
        payments: payments::of_user(c, user, None, 10)?.rows,
        events: events(c, user)?,
        switches: all_switches(c)?.into_iter().filter(|s| s.target.starts_with(&id.to_string())).collect(),
        ..base
    })
}

/// What stands in the row of the customer. The lists are filled in afterwards.
fn base(c: &Conn, user: UserId) -> Result<CustomerPage, StoreError> {
    let sql = "SELECT u.public_id, u.username, u.display_name, u.email_enc, u.email_verified_at IS NOT NULL, u.state,
                      u.state_reason, u.state_at, u.close_after, u.internal, u.country, u.account_kind,
                      u.restricted_owner, u.time_zone, u.language, u.terms_version, u.max_per_minute, u.max_running,
                      u.risk_flags, u.remark, u.created_at, u.last_sign_in_at, w.paid, w.strict_bound,
                      EXISTS (SELECT 1 FROM totp WHERE subject = 'user' AND subject_id = u.id AND confirmed_at IS NOT NULL),
                      (SELECT count(*) FROM sessions WHERE user_id = u.id AND ended_at IS NULL AND expires_at > ?2),
                      (SELECT reset_after FROM totp WHERE subject = 'user' AND subject_id = u.id),
                      u.password_enc IS NULL AND u.last_sign_in_at IS NULL
               FROM users u JOIN wallets w ON w.user_id = u.id WHERE u.id = ?1";
    let found = c
        .prepare_cached(sql)?
        .query_row((user, c.now()), |r| {
            let sealed: Option<Vec<u8>> = r.get(3)?;
            let flags: String = r.get(18)?;
            let state: AccountState = r.get(5)?;
            let page = CustomerPage {
                who: Who { id: r.get(0)?, name: r.get(1)? },
                display_name: r.get(2)?,
                email: None,
                email_confirmed: r.get(4)?,
                state,
                state_reason: r.get(6)?,
                state_at: r.get(7)?,
                closes_at: r.get::<_, Option<Ms>>(8)?.filter(|_| state == AccountState::Closing),
                internal: r.get(9)?,
                country: r.get(10)?,
                kind: r.get(11)?,
                restricted_owner: r.get(12)?,
                time_zone: r.get(13)?,
                language: r.get(14)?,
                terms_version: r.get(15)?,
                max_per_minute: r.get(16)?,
                max_running: r.get(17)?,
                risk_flags: serde_json::from_str(&flags).unwrap_or_default(),
                remark: r.get(19)?,
                joined_at: r.get(20)?,
                last_sign_in_at: r.get(21)?,
                paid: r.get(22)?,
                strict: r.get(23)?,
                two_steps: r.get(24)?,
                sessions: r.get(25)?,
                two_steps_end_at: r.get(26)?,
                needs_first_password: r.get(27)?,
                balance: Balance::default(),
                month: Usage::default(),
                models: Vec::new(),
                causes: Vec::new(),
                keys: Vec::new(),
                latest: Vec::new(),
                ledger: Vec::new(),
                payments: Vec::new(),
                events: Vec::new(),
                switches: Vec::new(),
            };
            Ok((sealed, page))
        })
        .optional()?;
    let (sealed, mut page) = found.ok_or(StoreError::NotFound("the customer"))?;
    if let Some(sealed) = sealed {
        let email = c.open_sealed_text(Purpose::Customer, &places::user_email(user), &sealed)?;
        page.email = Some(email.expose().clone());
    }
    Ok(page)
}

fn events(c: &Conn, user: UserId) -> Result<Vec<SecurityEvent>, StoreError> {
    let sql = "SELECT at, kind, ip, country, user_agent, detail FROM security_events
               WHERE user_id = ?1 ORDER BY at DESC, id DESC LIMIT 20";
    let mut statement = c.prepare_cached(sql)?;
    let events = statement
        .query_map([user], |r| {
            let detail: String = r.get(5)?;
            Ok(SecurityEvent {
                at: r.get(0)?,
                kind: r.get(1)?,
                ip: r.get(2)?,
                country: r.get(3)?,
                user_agent: r.get(4)?,
                detail: serde_json::from_str(&detail).unwrap_or_default(),
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(events)
}
