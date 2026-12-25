//! The usual way to sign in: a browser on the same machine, PKCE and a loopback address (accounts.md 8.1).

use std::time::Duration;

use blance_common::{Secret, random_base62};
use blance_shapes::{OAuthCode, Scope};
use blance_store::names::ClientProgram;
use blance_vault::Domain;
use url::{Host, Url};

use super::device::{Allow, may_approve};
use super::{client_program, device_name, wanted_scopes, write_scopes};
use crate::house::KeyError;
use crate::{Accounts, Visit};

/// The code in the loopback address works once and this long. The program fetches its token at once.
const CODE_LIFE: Duration = Duration::from_secs(60);

/// The query of `GET /authorize`, and the hidden fields of its form.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Authorize {
    pub client_id: String,
    pub redirect_uri: String,
    pub response_type: String,
    pub code_challenge: String,
    pub code_challenge_method: String,
    pub state: String,
    pub scope: String,
    pub device_name: String,
}

/// What the approval page shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthorizeAsk {
    pub client: ClientProgram,
    pub device_name: String,
    pub scopes: Vec<Scope>,
}

/// Why nobody is asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthorizeProblem {
    /// Somebody else's program or address: say it on our page and send the browser nowhere.
    Stranger(&'static str),
    /// The program made a mistake: send the browser to this address, which tells the program.
    Back(String),
}

impl Authorize {
    /// Checks the query. Nothing is stored: a page that is only opened changes nothing.
    pub fn check(&self) -> Result<AuthorizeAsk, AuthorizeProblem> {
        let client = client_program(&self.client_id)
            .map_err(|_| AuthorizeProblem::Stranger("Only our own command line and desktop app can sign in here."))?;
        if !is_loopback(&self.redirect_uri) || self.state.is_empty() || self.state.len() > 500 {
            return Err(AuthorizeProblem::Stranger(
                "This sign-in was not started by our command line or desktop app. Start it again there.",
            ));
        }
        // RFC 7636: the hash in base64url has 43 characters. The plain method would tell the secret in the address.
        let is_hash = self.code_challenge.len() == 43
            && self.code_challenge.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        let is_code = self.response_type.is_empty() || self.response_type == "code";
        if self.code_challenge_method != "S256" || !is_hash || !is_code {
            return Err(AuthorizeProblem::Back(self.back("error", "invalid_request")));
        }
        let scopes = wanted_scopes(&self.scope)
            .map_err(|refusal| AuthorizeProblem::Back(self.back("error", name(refusal.body.error))))?;
        Ok(AuthorizeAsk { client, device_name: device_name(&self.device_name, client), scopes })
    }

    /// Where the browser goes when the customer presses "This was not me".
    pub fn denied(&self) -> String {
        self.back("error", "access_denied")
    }

    /// The address of the program with an answer in it. Only for an address that [`is_loopback`] has passed.
    fn back(&self, key: &str, value: &str) -> String {
        let Ok(mut url) = Url::parse(&self.redirect_uri) else { return String::new() };
        url.query_pairs_mut().append_pair(key, value).append_pair("state", &self.state);
        url.to_string()
    }
}

const fn name(code: OAuthCode) -> &'static str {
    match code {
        OAuthCode::InvalidScope => "invalid_scope",
        _ => "invalid_request",
    }
}

/// Exactly `http://127.0.0.1:<port>/callback` or `http://[::1]:<port>/callback`. A name such as `localhost` can be made to
/// lead elsewhere.
fn is_loopback(address: &str) -> bool {
    let Ok(url) = Url::parse(address) else { return false };
    let is_here = match url.host() {
        Some(Host::Ipv4(ip)) => ip.octets() == [127, 0, 0, 1],
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    };
    let host = if address.starts_with("http://[") { "[::1]" } else { "127.0.0.1" };
    is_here && url.port().is_some_and(|port| address == format!("http://{host}:{port}/callback"))
}

impl Accounts {
    /// The customer pressed Allow on `/authorize`. Returns the address for the 303: the program waits there for the code.
    /// Needs a confirmation younger than 15 minutes. The amount in `allow` becomes the cap of the device's own key and its
    /// allowance.
    pub async fn approve_program(
        &self,
        visit: &Visit,
        ask: Authorize,
        allow: Allow,
    ) -> Result<Secret<String>, KeyError> {
        let checked = ask.check().map_err(|_| KeyError::NotOffered("This sign-in is not complete. Start it again."))?;
        let visit = visit.clone();
        self.store()
            .write(move |tx| {
                may_approve(tx, &visit, &allow)?;
                let code = Secret::new(random_base62(43));
                let hash = tx.vault().mac(Domain::OneTimeCode, code.expose().as_bytes());
                tx.prepare_cached(
                    "INSERT INTO device_requests (id, flow, client, code_hash, code_challenge, redirect_uri, state_param,
                                                  scopes, device_name, ip, country, state, user_id, cap, cap_period,
                                                  created_at, expires_at)
                     VALUES (?1, 'browser', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'approved', ?11, ?12, ?13, ?14, ?15)",
                )?
                .execute(rusqlite::params![
                    random_base62(22),
                    checked.client,
                    hash,
                    ask.code_challenge,
                    ask.redirect_uri,
                    ask.state,
                    write_scopes(&checked.scopes),
                    checked.device_name,
                    visit.network.ip.to_string(),
                    visit.network.country,
                    visit.customer.user,
                    allow.cap,
                    blance_store::names::Word(allow.period),
                    tx.now(),
                    tx.now().plus(CODE_LIFE),
                ])?;
                Ok(Secret::new(ask.back("code", code.expose())))
            })
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask() -> Authorize {
        Authorize {
            client_id: "blance-cli".to_owned(),
            redirect_uri: "http://127.0.0.1:49152/callback".to_owned(),
            response_type: String::new(),
            code_challenge: "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM".to_owned(),
            code_challenge_method: "S256".to_owned(),
            state: "a b&c".to_owned(),
            scope: "account:read keys:write".to_owned(),
            device_name: " budi-laptop\n".to_owned(),
        }
    }

    #[test]
    fn only_a_loopback_address_with_a_port_gets_an_answer() {
        for good in ["http://127.0.0.1:49152/callback", "http://[::1]:8080/callback"] {
            assert!(is_loopback(good), "{good}");
        }
        for bad in [
            "",
            "http://localhost:8080/callback",
            "https://127.0.0.1:8080/callback",
            "http://127.0.0.1/callback",
            "http://127.0.0.1:80/callback",
            "http://127.0.0.2:8080/callback",
            "http://127.1:8080/callback",
            "http://127.0.0.1:8080/callback?x=1",
            "http://127.0.0.1:8080/callback#x",
            "http://127.0.0.1:8080/other",
            "http://user@127.0.0.1:8080/callback",
            "http://127.0.0.1:8080@evil.example/callback",
            "http://evil.example:8080/callback",
            "http://[::ffff:127.0.0.1]:8080/callback",
        ] {
            assert!(!is_loopback(bad), "{bad}");
        }
    }

    #[test]
    fn a_stranger_is_sent_nowhere_and_a_mistake_goes_back_to_the_program() {
        let good = ask().check().unwrap();
        assert_eq!((good.device_name.as_str(), good.scopes.len()), ("budi-laptop", 2));
        let stranger = |change: fn(&mut Authorize)| {
            let mut ask = ask();
            change(&mut ask);
            matches!(ask.check(), Err(AuthorizeProblem::Stranger(_)))
        };
        assert!(stranger(|a| a.client_id = "other".to_owned()));
        assert!(stranger(|a| a.redirect_uri = "http://localhost:1234/callback".to_owned()));
        assert!(stranger(|a| a.state = String::new()));
        let back = |change: fn(&mut Authorize)| {
            let mut ask = ask();
            change(&mut ask);
            match ask.check() {
                Err(AuthorizeProblem::Back(url)) => url,
                other => panic!("{other:?}"),
            }
        };
        let invalid = "http://127.0.0.1:49152/callback?error=invalid_request&state=a+b%26c";
        assert_eq!(back(|a| a.code_challenge_method = "plain".to_owned()), invalid);
        assert_eq!(back(|a| a.code_challenge = "short".to_owned()), invalid);
        assert_eq!(back(|a| a.response_type = "token".to_owned()), invalid);
        assert!(back(|a| a.scope = "keys:everything".to_owned()).contains("error=invalid_scope"));
        assert_eq!(ask().denied(), invalid.replace("invalid_request", "access_denied"));
    }
}
