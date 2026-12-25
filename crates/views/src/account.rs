//! The account page: who somebody is here, and how it is protected (PAR-104).

use blance_accounts::{AccountState, Customer};
use blance_common::{Country, Id, Ms, Usr};
use blance_money::Micros;
use blance_store::{Conn, StoreError, places};
use blance_vault::Purpose;
use serde::Serialize;
use serde_json::Value;

/// Everything about an account that is not money.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AccountPage {
    pub id: Id<Usr>,
    pub username: String,
    pub display_name: String,
    pub email: Option<String>,
    pub email_confirmed: bool,
    pub country: Option<Country>,
    pub time_zone: String,
    pub language: &'static str,
    pub theme: &'static str,
    pub state: &'static str,
    pub joined_at: Ms,
    /// When it will be erased, while it is closing.
    pub closes_at: Option<Ms>,
    pub password_changed_at: Option<Ms>,
    /// `false`: it was made by an operator or imported, and nobody has set one yet.
    pub has_password: bool,
    pub two_steps: bool,
    pub recovery_codes_left: u32,
    pub sessions: u32,
    pub devices: u32,
    pub tokens: u32,
    /// Linked Telegram users.
    pub telegram: u32,
    /// Which notices go out by mail and Telegram: `{"low_balance":{"mail":true,"telegram":true}, …}`
    pub notices: Value,
    /// "Tell me when the balance is below".
    pub low_below_idr_micro: Micros,
    pub terms_version: Option<String>,
}

/// The account of a customer.
pub fn account(c: &Conn, who: &Customer) -> Result<AccountPage, StoreError> {
    let now = c.now();
    let count =
        |sql: &str| -> Result<u32, StoreError> { Ok(c.prepare_cached(sql)?.query_row((who.user, now), |r| r.get(0))?) };
    let mut statement = c.prepare_cached(
        "SELECT u.email_enc, u.email_verified_at IS NOT NULL, u.created_at, u.close_after, u.password_changed_at,
                u.password_enc IS NOT NULL, u.notices, u.terms_version, w.low_below
         FROM users u JOIN wallets w ON w.user_id = u.id WHERE u.id = ?1",
    )?;
    let (sealed, page) = statement.query_row([who.user], |r| {
        let sealed: Option<Vec<u8>> = r.get(0)?;
        let notices: String = r.get(6)?;
        let page = AccountPage {
            id: who.id,
            username: who.username.clone(),
            display_name: who.display_name.clone(),
            email: None,
            email_confirmed: r.get(1)?,
            country: who.country,
            time_zone: who.zone.name().to_owned(),
            language: who.language.as_str(),
            theme: who.theme.as_str(),
            state: who.state.as_str(),
            joined_at: r.get(2)?,
            closes_at: r.get::<_, Option<Ms>>(3)?.filter(|_| who.state == AccountState::Closing),
            password_changed_at: r.get(4)?,
            has_password: r.get(5)?,
            two_steps: false,
            recovery_codes_left: 0,
            sessions: 0,
            devices: 0,
            tokens: 0,
            telegram: 0,
            notices: serde_json::from_str(&notices).unwrap_or_default(),
            low_below_idr_micro: r.get(8)?,
            terms_version: r.get(7)?,
        };
        Ok((sealed, page))
    })?;
    let email = match sealed {
        Some(sealed) => {
            Some(c.open_sealed_text(Purpose::Customer, &places::user_email(who.user), &sealed)?.expose().clone())
        }
        None => None,
    };
    Ok(AccountPage {
        email,
        two_steps: count(
            "SELECT count(*) FROM totp WHERE subject = 'user' AND subject_id = ?1 AND confirmed_at <= ?2",
        )? > 0,
        recovery_codes_left: count(
            "SELECT count(*) FROM recovery_codes
             WHERE subject = 'user' AND subject_id = ?1 AND used_at IS NULL AND created_at <= ?2",
        )?,
        sessions: count("SELECT count(*) FROM sessions WHERE user_id = ?1 AND ended_at IS NULL AND expires_at > ?2")?,
        devices: count("SELECT count(*) FROM devices WHERE user_id = ?1 AND ended_at IS NULL AND expires_at > ?2")?,
        tokens: count(
            "SELECT count(*) FROM personal_tokens WHERE user_id = ?1 AND ended_at IS NULL AND expires_at > ?2",
        )?,
        telegram: count(
            "SELECT count(*) FROM telegram_links WHERE user_id = ?1 AND state = 'linked' AND created_at <= ?2",
        )?,
        ..page
    })
}
