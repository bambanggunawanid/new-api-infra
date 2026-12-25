//! Sign-in for machines without a browser: a code typed by hand (accounts.md 8.2).
//!
//! Somebody could start this and send the code to a victim. So no address contains the code, the page tells where the
//! program runs and asks for the password, another country needs a tick of its own, and wrong codes are counted.

use std::time::Duration;

use blance_common::{Country, Ms, Network, Secret, random_base62, random_bytes};
use blance_shapes::{DeviceStart, OAuthCode, Scope};
use blance_store::names::{AccountState, ClientProgram, Word};
use blance_store::switches::{self, Target};
use blance_store::throttles::{self, Rule};
use blance_store::{Conn, StoreError, Tx};
use blance_vault::Domain;
use rusqlite::OptionalExtension as _;

use super::device::{Allow, may_approve};
use super::end::{end, holders};
use super::{OAuthRefusal, client_program, device_name, read_scopes, wanted_scopes, write_scopes};
use crate::house::KeyError;
use crate::house::standing::account_state;
use crate::{Accounts, Customer, TokenKind, Visit, new_token};

/// RFC 8628 6.1: no vowels, so no words; nothing that looks like something else.
const LETTERS: &[u8; 20] = b"BCDFGHJKLMNPQRSTVWXZ";
const LIFE: Duration = Duration::from_secs(600);
pub(super) const INTERVAL_S: u32 = 5;
/// Codes of one network that wait at once.
const MOST_OPEN: u32 = 20;
const QUARTER: Duration = Duration::from_secs(15 * 60);
const WRONG_PER_ACCOUNT: Rule = Rule { most: 5, window: QUARTER, block: QUARTER };
const WRONG_PER_NETWORK: Rule = Rule { most: 20, window: QUARTER, block: QUARTER };

/// What the approval page shows about the program that waits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeAsk {
    /// Goes into the form of the approval. Only the customer who typed the code can use it.
    pub id: String,
    pub client: ClientProgram,
    /// The name the program *claims* to have.
    pub device_name: String,
    /// The network it asked from, and its country.
    pub network: String,
    pub country: Option<Country>,
    /// It is in another country than this browser: the page asks for a tick.
    pub is_elsewhere: bool,
    pub started_at: Ms,
    pub scopes: Vec<Scope>,
}

/// Why a typed code leads nowhere.
#[derive(Clone, Debug, thiserror::Error)]
pub enum CodeProblem {
    #[error("This code is not right, or it is too old. Look at the program and type its code again.")]
    Unknown,
    #[error("The program is in another country. Tick the box if that machine is yours.")]
    Elsewhere,
    #[error(transparent)]
    Key(#[from] KeyError),
}

impl From<StoreError> for CodeProblem {
    fn from(error: StoreError) -> Self {
        Self::Key(error.into())
    }
}

impl From<rusqlite::Error> for CodeProblem {
    fn from(error: rusqlite::Error) -> Self {
        Self::Key(error.into())
    }
}

impl Accounts {
    /// `POST /oauth/device/code`
    pub async fn start_code_sign_in(
        &self,
        client_id: &str,
        scope: &str,
        name: &str,
        network: &Network,
    ) -> Result<DeviceStart, OAuthRefusal> {
        let client = client_program(client_id)?;
        let (scopes, name, network) = (wanted_scopes(scope)?, device_name(name, client), network.clone());
        let page = self.config.site.at("/device");
        self.store()
            .write(move |tx| {
                if switches::get(tx, &Target::DeviceFlow)?.is_some_and(|s| s.is_in_force(tx.now())) {
                    let says = "Signing in with a code is switched off at the moment. Use a machine with a browser.";
                    return Err(OAuthRefusal::new(OAuthCode::AccessDenied, says));
                }
                let net = network.net();
                let sql = "SELECT count(*) FROM device_requests
                           WHERE state = 'pending' AND flow = 'code' AND expires_at > ?1 AND ip = ?2";
                let open: u32 = tx.prepare_cached(sql)?.query_row((tx.now(), &net), |r| r.get(0))?;
                if open >= MOST_OPEN {
                    let says = "Too many sign-ins from this network are waiting. Try again in a few minutes.";
                    return Err(OAuthRefusal { status: 429, ..OAuthRefusal::new(OAuthCode::SlowDown, says) });
                }
                let device_code = new_token(TokenKind::DeviceCode);
                let user_code = free_code(tx)?;
                tx.prepare_cached(
                    "INSERT INTO device_requests (id, flow, client, device_hash, user_code_hash, scopes, device_name, ip,
                                                  country, interval_s, state, created_at, expires_at)
                     VALUES (?1, 'code', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'pending', ?10, ?11)",
                )?
                .execute(rusqlite::params![
                    random_base62(22),
                    client,
                    tx.vault().mac(Domain::Token, device_code.expose().as_bytes()),
                    tx.vault().mac(Domain::OneTimeCode, hashed(&user_code).as_bytes()),
                    write_scopes(&scopes),
                    name,
                    net,
                    network.country,
                    INTERVAL_S,
                    tx.now(),
                    tx.now().plus(LIFE),
                ])?;
                Ok(DeviceStart {
                    device_code: device_code.expose().clone(),
                    user_code: format!("{}-{}", &user_code[..4], &user_code[4..]),
                    verification_uri: page,
                    expires_in: u32::try_from(LIFE.as_secs()).unwrap_or(u32::MAX),
                    interval: INTERVAL_S,
                })
            })
            .await
    }

    /// Looks up the code that a customer typed on `/device`. Wrong ones are counted: 5 per account and 20 per network in 15
    /// minutes, then 15 minutes of waiting, whoever signs in again.
    pub async fn look_up_code(&self, visit: &Visit, typed: &str) -> Result<CodeAsk, CodeProblem> {
        let (visit, code) = (visit.clone(), Secret::new(read_code(typed)));
        self.store()
            .write(move |tx| {
                let buckets = [
                    (format!("device-code:{}", visit.customer.id), WRONG_PER_ACCOUNT),
                    (format!("device-code-net:{}", visit.network.net()), WRONG_PER_NETWORK),
                ];
                for (bucket, _) in &buckets {
                    if let Some(wait) = throttles::get(tx, bucket)?.and_then(|t| t.wait(tx.now())) {
                        return Ok(Err(CodeProblem::Key(KeyError::Wait(wait))));
                    }
                }
                let Some(ask) = claim(tx, &visit, code.expose())? else {
                    for (bucket, rule) in &buckets {
                        throttles::fail(tx, bucket, *rule)?;
                    }
                    // Not an error of the closure: the count must stay.
                    return Ok(Err(CodeProblem::Unknown));
                };
                Ok(Ok(ask))
            })
            .await
            .unwrap_or_else(|error: StoreError| Err(error.into()))
    }

    /// The customer pressed Allow. Their password or code must have been given after the program asked, so that nobody
    /// approves a stranger's program with one click in a session that was open already.
    pub async fn approve_code(&self, visit: &Visit, id: String, allow: Allow) -> Result<(), CodeProblem> {
        let visit = visit.clone();
        self.store()
            .write(move |tx| {
                let user = visit.customer.user;
                let sql = "SELECT country, created_at, scopes FROM device_requests WHERE id = ?1 AND user_id = ?2
                           AND flow = 'code' AND state = 'pending' AND expires_at > ?3";
                let row: Option<(Option<Country>, Ms, String)> = tx
                    .prepare_cached(sql)?
                    .query_row((&id, user, tx.now()), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .optional()?;
                let (country, asked_at, scopes) = row.ok_or(CodeProblem::Unknown)?;
                if country != visit.network.country && !allow.same_person {
                    return Err(CodeProblem::Elsewhere);
                }
                may_approve(tx, &visit, &allow)?;
                if visit.auth_at < asked_at {
                    return Err(CodeProblem::Key(KeyError::ConfirmFirst));
                }
                let mut scopes = read_scopes(&scopes);
                scopes.retain(|scope| *scope != Scope::KeysWrite || allow.keys_write);
                tx.prepare_cached(
                    "UPDATE device_requests SET state = 'approved', cap = ?2, cap_period = ?3, scopes = ?4 WHERE id = ?1",
                )?
                .execute((&id, allow.cap, Word(allow.period), write_scopes(&scopes)))?;
                Ok(())
            })
            .await
    }

    /// Whether this program was ever tied to this account. A page tells "it is not waiting any more" only then.
    pub async fn had_program(&self, who: &Customer, id: String) -> Result<bool, StoreError> {
        let user = who.user;
        self.store()
            .read(move |c| {
                let sql = "SELECT EXISTS (SELECT 1 FROM device_requests WHERE id = ?1 AND user_id = ?2)";
                Ok(c.prepare_cached(sql)?.query_row((id, user), |r| r.get(0))?)
            })
            .await
    }

    /// The customer pressed "This was not me", at once or after they had allowed it. The program is told so. When it has
    /// fetched its token already, the device is signed out.
    pub async fn deny_code(&self, visit: &Visit, id: String) -> Result<(), CodeProblem> {
        let visit = visit.clone();
        self.store()
            .write(move |tx| {
                let user = visit.customer.user;
                let sql = "UPDATE device_requests SET state = 'denied'
                           WHERE id = ?1 AND user_id = ?2 AND state IN ('pending', 'approved')";
                if tx.prepare_cached(sql)?.execute((&id, user))? == 1 {
                    return Ok(());
                }
                let filter =
                    "ended_at IS NULL AND id = (SELECT device_id FROM device_requests WHERE id = ?1 AND user_id = ?2)";
                let found = holders(tx, TokenKind::Device, filter, (id, user))?;
                let (user, device) = found.first().ok_or(CodeProblem::Unknown)?;
                Ok(end(tx, *user, device, "removed", Some(&visit.network))?)
            })
            .await
    }
}

/// Finds the waiting program and ties it to the customer who typed its code: from now on nobody else can approve it.
fn claim(tx: &Tx, visit: &Visit, code: &str) -> Result<Option<CodeAsk>, StoreError> {
    let user = visit.customer.user;
    if !matches!(account_state(tx, user), Ok(AccountState::Active)) {
        return Ok(None);
    }
    for hash in tx.vault().macs(Domain::OneTimeCode, hashed(code).as_bytes()) {
        let sql = "UPDATE device_requests SET user_id = ?2 WHERE user_code_hash = ?1 AND state = 'pending'
                   AND expires_at > ?3 AND (user_id IS NULL OR user_id = ?2)
                   RETURNING id, client, device_name, ip, country, created_at, scopes";
        let found = tx
            .prepare_cached(sql)?
            .query_row((hash, user, tx.now()), |r| {
                let (country, scopes): (Option<Country>, String) = (r.get(4)?, r.get(6)?);
                Ok(CodeAsk {
                    id: r.get(0)?,
                    client: r.get(1)?,
                    device_name: r.get(2)?,
                    network: r.get(3)?,
                    country,
                    is_elsewhere: country != visit.network.country,
                    started_at: r.get(5)?,
                    scopes: read_scopes(&scopes),
                })
            })
            .optional()?;
        if found.is_some() {
            return Ok(found);
        }
    }
    Ok(None)
}

/// What is hashed: apart from the codes of the browser flow and of mails.
fn hashed(code: &str) -> String {
    format!("device|{code}")
}

/// Eight letters that no waiting program has.
fn free_code(c: &Conn) -> Result<String, StoreError> {
    loop {
        let code = new_code();
        let hash = c.vault().mac(Domain::OneTimeCode, hashed(&code).as_bytes());
        let sql = "SELECT EXISTS (SELECT 1 FROM device_requests WHERE user_code_hash = ?1)";
        if !c.prepare_cached(sql)?.query_row([hash], |r| r.get::<_, bool>(0))? {
            return Ok(code);
        }
    }
}

fn new_code() -> String {
    let mut code = String::with_capacity(8);
    while code.len() < 8 {
        // 240 = 12 × 20: larger values are thrown away, otherwise some letters would come more often.
        for byte in random_bytes::<16>().into_iter().filter(|b| *b < 240).take(8 - code.len()) {
            code.push(char::from(LETTERS[usize::from(byte % 20)]));
        }
    }
    code
}

/// What somebody typed: letters of any case, with or without the hyphen and spaces.
fn read_code(typed: &str) -> String {
    typed.chars().filter(|c| c.is_ascii_alphanumeric()).take(20).map(|c| c.to_ascii_uppercase()).collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn a_code_has_eight_clear_letters_and_can_be_typed_in_any_way() {
        let codes: HashSet<String> = (0..2_000).map(|_| new_code()).collect();
        assert!(codes.len() > 1_990);
        assert!(codes.iter().all(|c| c.len() == 8 && c.bytes().all(|b| LETTERS.contains(&b))));
        for typed in ["WDJB-MJHT", "wdjbmjht", " wdjb mjht ", "WDJB–MJHT"] {
            assert_eq!(read_code(typed), "WDJBMJHT", "{typed}");
        }
        assert_eq!(read_code(&"x".repeat(1_000)).len(), 20);
    }
}
