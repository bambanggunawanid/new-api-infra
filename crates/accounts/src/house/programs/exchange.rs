//! `POST /oauth/token`: the program fetches its token, once (60-clients.md 7.3).

use std::time::Duration;

use blance_common::{Country, Dev, Id, Ms, Secret, UserId};
use blance_money::Micros;
use blance_shapes::{CapPeriod, KeyKind, Notice, OAuthCode, TokenAnswer};
use blance_store::names::{AccountState, ClientProgram, DeviceRequestState, Flow, Word};
use blance_store::outbox::{self, To};
use blance_store::{Conn, StoreError, Tx};
use blance_vault::{Domain, same};
use data_encoding::BASE64URL_NOPAD;
use rusqlite::OptionalExtension as _;
use serde_json::json;
use sha2::{Digest as _, Sha256};

use super::device::{count, end_of_life};
use super::end::{end, holders};
use super::{MOST, OAuthRefusal, client_program, read_scopes};
use crate::house::KeyError;
use crate::house::events::{event, kind};
use crate::house::keys::{Recipe, make};
use crate::house::standing::account_state;
use crate::people::events::place;
use crate::{Accounts, TokenKind, new_token, token_kind};

/// What a program sends. Fields that its grant does not need are empty.
#[derive(Clone, Default, serde::Deserialize)]
#[serde(default)]
pub struct TokenForm {
    pub grant_type: String,
    pub client_id: String,
    pub code: String,
    pub code_verifier: String,
    pub redirect_uri: String,
    pub device_code: String,
}

impl std::fmt::Debug for TokenForm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenForm").field("grant_type", &self.grant_type).finish_non_exhaustive()
    }
}

const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
/// A program that waits exactly as long as it was told may arrive a little early.
const TOLERANCE: Duration = Duration::from_secs(1);

type Answer = Result<TokenAnswer, OAuthRefusal>;

fn refused(error: OAuthCode, says: &str) -> Answer {
    Err(OAuthRefusal::new(error, says))
}

impl Accounts {
    /// Gives a token for an approved sign-in, or says how it stands. The first call makes device, token and key in one
    /// transaction; a second one with the same code ends all three, because somebody else has the code too.
    pub async fn exchange(&self, form: TokenForm) -> Answer {
        let client = client_program(&form.client_id)?;
        let api_base = self.config.api.at("/");
        // A refusal can have a consequence, so it is an answer of the closure and not its failure.
        let answer = self.store().write(move |tx| {
            let answer = match form.grant_type.as_str() {
                "authorization_code" => with_code(tx, client, &form),
                DEVICE_GRANT => with_device_code(tx, client, &form),
                _ => Ok(refused(OAuthCode::UnsupportedGrantType, "Use authorization_code or the device code grant.")),
            }?;
            Ok::<_, StoreError>(answer)
        });
        let mut answer = answer.await??;
        answer.api_base = api_base.trim_end_matches('/').to_owned();
        Ok(answer)
    }
}

/// A row of `device_requests`.
struct Asked {
    id: String,
    flow: Flow,
    client: ClientProgram,
    state: DeviceRequestState,
    challenge: Option<String>,
    redirect: Option<String>,
    scopes: String,
    device_name: String,
    ip: String,
    country: Option<Country>,
    interval_s: u32,
    last_poll_at: Option<Ms>,
    user: Option<UserId>,
    cap: Option<Micros>,
    period: Option<CapPeriod>,
    device: Option<i64>,
    expires_at: Ms,
}

impl Asked {
    fn find(c: &Conn, column: &str, domain: Domain, code: &str) -> Result<Option<Self>, StoreError> {
        let sql = format!(
            "SELECT id, flow, client, state, code_challenge, redirect_uri, scopes, device_name, ip, country, interval_s,
                    last_poll_at, user_id, cap, cap_period, device_id, expires_at
             FROM device_requests WHERE {column} = ?1"
        );
        for hash in c.vault().macs(domain, code.as_bytes()) {
            let read = |r: &rusqlite::Row<'_>| {
                Ok(Self {
                    id: r.get(0)?,
                    flow: r.get(1)?,
                    client: r.get(2)?,
                    state: r.get(3)?,
                    challenge: r.get(4)?,
                    redirect: r.get(5)?,
                    scopes: r.get(6)?,
                    device_name: r.get(7)?,
                    ip: r.get(8)?,
                    country: r.get(9)?,
                    interval_s: r.get(10)?,
                    last_poll_at: r.get(11)?,
                    user: r.get(12)?,
                    cap: r.get(13)?,
                    period: r.get::<_, Option<Word<_>>>(14)?.map(|w| w.0),
                    device: r.get(15)?,
                    expires_at: r.get(16)?,
                })
            };
            let found = c.prepare_cached(&sql)?.query_row([hash], read).optional()?;
            if found.is_some() {
                return Ok(found);
            }
        }
        Ok(None)
    }

    fn set(&self, tx: &Tx, state: DeviceRequestState) -> Result<(), StoreError> {
        tx.prepare_cached("UPDATE device_requests SET state = ?2 WHERE id = ?1")?.execute((&self.id, state))?;
        Ok(())
    }
}

const SPOILED: &str = "This code is not valid any more. Sign in again.";

fn with_code(tx: &Tx, client: ClientProgram, form: &TokenForm) -> Result<Answer, StoreError> {
    let Some(asked) = Asked::find(tx, "code_hash", Domain::OneTimeCode, &form.code)? else {
        return Ok(refused(OAuthCode::InvalidGrant, SPOILED));
    };
    if asked.state == DeviceRequestState::Used {
        return used_again(tx, &asked);
    }
    let hash = BASE64URL_NOPAD.encode(&Sha256::digest(form.code_verifier.as_bytes()));
    let is_right = asked.client == client
        && asked.redirect.as_deref() == Some(form.redirect_uri.as_str())
        && asked.challenge.as_ref().is_some_and(|challenge| same(challenge.as_bytes(), hash.as_bytes()));
    if asked.state != DeviceRequestState::Approved || asked.expires_at <= tx.now() || !is_right {
        // Whoever has the code but not the secret behind it has caught it on its way. It is worth nothing from now on.
        asked.set(tx, DeviceRequestState::Expired)?;
        return Ok(refused(OAuthCode::InvalidGrant, SPOILED));
    }
    sign_in(tx, &asked)
}

fn with_device_code(tx: &Tx, client: ClientProgram, form: &TokenForm) -> Result<Answer, StoreError> {
    if token_kind(&form.device_code) != Some(TokenKind::DeviceCode) {
        return Ok(refused(OAuthCode::InvalidGrant, SPOILED));
    }
    let found = Asked::find(tx, "device_hash", Domain::Token, &form.device_code)?;
    let Some(asked) = found.filter(|asked| asked.client == client) else {
        return Ok(refused(OAuthCode::InvalidGrant, SPOILED));
    };
    match asked.state {
        DeviceRequestState::Used => used_again(tx, &asked),
        DeviceRequestState::Denied => Ok(refused(OAuthCode::AccessDenied, "The sign-in was refused on the website.")),
        _ if asked.expires_at <= tx.now() => {
            asked.set(tx, DeviceRequestState::Expired)?;
            Ok(refused(OAuthCode::ExpiredToken, "The code is too old. Start again."))
        }
        DeviceRequestState::Expired => Ok(refused(OAuthCode::ExpiredToken, "The code is too old. Start again.")),
        DeviceRequestState::Approved => sign_in(tx, &asked),
        DeviceRequestState::Pending => {
            let pause = Duration::from_secs(asked.interval_s.into()).saturating_sub(TOLERANCE);
            let is_early = asked.last_poll_at.is_some_and(|last| tx.now().since(last) < pause);
            let slower = if is_early { 5 } else { 0 };
            tx.prepare_cached(
                "UPDATE device_requests SET last_poll_at = ?2, interval_s = min(interval_s + ?3, 60) WHERE id = ?1",
            )?
            .execute((&asked.id, tx.now(), slower))?;
            Ok(if is_early {
                refused(OAuthCode::SlowDown, "Ask less often: 5 seconds more between two questions.")
            } else {
                refused(OAuthCode::AuthorizationPending, "Nobody has approved this on the website yet.")
            })
        }
    }
}

/// The same code twice: two programs have it, or an answer of ours was lost. Neither may keep the access.
fn used_again(tx: &Tx, asked: &Asked) -> Result<Answer, StoreError> {
    for (user, device) in holders(tx, TokenKind::Device, "ended_at IS NULL AND id = ?1", [asked.device])? {
        end(tx, user, &device, "code_used_twice", None)?;
    }
    Ok(refused(OAuthCode::InvalidGrant, SPOILED))
}

/// Makes the device, its token and its key.
fn sign_in(tx: &Tx, asked: &Asked) -> Result<Answer, StoreError> {
    let (Some(user), Some(cap), Some(period)) = (asked.user, asked.cap, asked.period) else {
        return Err(StoreError::Unreadable("device_requests".to_owned()));
    };
    let is_active = matches!(account_state(tx, user), Ok(AccountState::Active));
    let is_full = !count(tx, user).is_ok_and(|devices| devices < MOST);
    if !is_active || is_full {
        asked.set(tx, DeviceRequestState::Denied)?;
        return Ok(refused(
            OAuthCode::AccessDenied,
            "This account cannot sign in more devices now. Look at the website.",
        ));
    }
    // A key that cannot be made, because the account has too many, takes the device back too.
    let made = tx.attempt(|tx| make_device(tx, asked, user, cap, period))?;
    match made {
        Ok(answer) => Ok(Ok(answer)),
        Err(KeyError::Store(error)) => Err(error),
        Err(error) => {
            asked.set(tx, DeviceRequestState::Denied)?;
            Ok(refused(OAuthCode::AccessDenied, &error.to_string()))
        }
    }
}

fn make_device(tx: &Tx, asked: &Asked, user: UserId, cap: Micros, period: CapPeriod) -> Result<TokenAnswer, KeyError> {
    let (id, token) = (Id::<Dev>::random(), new_token(TokenKind::Device));
    let ends = end_of_life(tx.now());
    tx.prepare_cached(
        "INSERT INTO devices (public_id, user_id, client, flow, name, scopes, allowance, allowance_period, token_hash,
                              created_at, created_ip, last_seen_at, last_ip, expires_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?10, ?11, ?12)",
    )?
    .execute(rusqlite::params![
        id,
        user,
        asked.client,
        asked.flow,
        asked.device_name,
        asked.scopes,
        cap,
        Word(period),
        tx.vault().mac(Domain::Token, token.expose().as_bytes()),
        tx.now(),
        asked.ip,
        ends,
    ])?;
    let device = tx.last_insert_rowid();
    let name: String = asked.device_name.chars().take(50).collect();
    let recipe = Recipe::new(user, KeyKind::Device, name.trim().to_owned(), cap, period);
    let (_, secret) = make(tx, Recipe { device: Some(device), ..recipe }, Id::random())?;
    tx.prepare_cached("UPDATE device_requests SET state = 'used', device_id = ?2 WHERE id = ?1")?
        .execute((&asked.id, device))?;
    event(tx, user, kind::DEVICE_ADDED, None, &json!({"id": id, "name": asked.device_name}))?;
    let notice = Notice::NewDevice {
        at: tx.now(),
        name: asked.device_name.clone(),
        place: place(&asked.ip, asked.country),
        allowance_idr_micro: cap,
        allowance_period: period,
    };
    outbox::push(tx, To::Customer(user), &notice, &format!("device:{id}"))?;
    Ok(answer(&token, &secret, asked, ends.since(tx.now())))
}

fn answer(token: &Secret<String>, key: &Secret<String>, asked: &Asked, life: Duration) -> TokenAnswer {
    let scopes = read_scopes(&asked.scopes);
    TokenAnswer {
        access_token: token.expose().clone(),
        token_type: "Bearer".to_owned(),
        expires_in: life.as_secs(),
        scope: scopes.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" "),
        api_key: key.expose().clone(),
        api_base: String::new(),
    }
}
