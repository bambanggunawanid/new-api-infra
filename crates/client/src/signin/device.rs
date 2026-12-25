//! Sign-in on a machine without a browser: a code is shown here and typed by hand on the website.

use std::time::Duration;

use blance_common::Ms;
use blance_shapes::{Code, DeviceStart, OAuthCode};
use tokio::time::Instant;

use super::{SignInError, Wish, caller, complete, form, oauth_code};
use crate::credentials::Credential;
use crate::http::{Again, Caller, decode};
use crate::{Error, Http, Site};

const GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
/// What RFC 8628 adds after `slow_down`.
const SLOWER: Duration = Duration::from_secs(5);
/// The server offers a code for ten minutes. A longer time is not believed.
const LONGEST: Duration = Duration::from_secs(30 * 60);

/// A sign-in that waits for the code to be typed.
pub struct Pending {
    /// `WDJB-MJHT`
    pub code: String,
    /// The page where it is typed.
    pub page: String,
    pub until: Ms,
    device_code: blance_common::Secret<String>,
    interval: Duration,
    caller: Caller,
    http: Http,
    site: Site,
}

/// Asks for a code. Show [`Pending::code`] and [`Pending::page`], then call [`Pending::finish`].
///
/// # Errors
/// The site cannot be reached, or does not offer this way.
pub async fn begin(http: &Http, site: &Site, wish: &Wish) -> Result<Pending, SignInError> {
    let scope = wish.scope_text();
    let fields = [("client_id", http.program().client_id()), ("scope", &*scope), ("device_name", &*wish.device_name)];
    let caller = caller(http, site);
    // A code that nobody types does nothing, so asking twice is harmless.
    let body = caller.send(&form(&site.oauth.device_code, &fields, Again::Yes)).await?;
    let start: DeviceStart = decode(&body, &caller.base)?;
    let strange = |what| Error::Unexpected { host: site.origin.authority(), what };
    let good_code = (4..=20).contains(&start.user_code.len())
        && start.user_code.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-');
    if !good_code {
        return Err(strange("the code has another form").into());
    }
    // The page asks for the customer's password, so it must be on the site.
    let page = caller.base.own_page(&start.verification_uri).ok_or_else(|| strange("the page is on another site"))?;
    let life = Duration::from_secs(start.expires_in.into()).min(LONGEST);
    Ok(Pending {
        code: start.user_code,
        page,
        until: http.now().plus(life),
        device_code: blance_common::Secret::new(start.device_code),
        interval: Duration::from_secs(u64::from(start.interval).clamp(1, 60)),
        caller,
        http: http.clone(),
        site: site.clone(),
    })
}

impl Pending {
    /// Asks the server again and again until the customer has decided. Drop the future to give up.
    ///
    /// # Errors
    /// [`SignInError`]
    pub async fn finish(self) -> Result<Credential, SignInError> {
        let fields = [
            ("grant_type", GRANT),
            ("device_code", self.device_code.expose()),
            ("client_id", self.http.program().client_id()),
        ];
        let call = form(&self.site.oauth.token, &fields, Again::OnlyIfNotSent);
        let mut interval = self.interval;
        // Counted from the waits and the questions, so that it ends also when the clock of this computer is changed.
        let mut left = self.until.since(self.http.now());
        while !left.is_zero() {
            let wait = interval.min(left);
            self.http.pause(wait).await;
            left -= wait;
            let began = Instant::now();
            let error = match self.caller.send(&call).await {
                Ok(body) => return complete(&self.http, &self.site, &body).await,
                Err(error) => error,
            };
            match oauth_code(&error) {
                Some(OAuthCode::AuthorizationPending) => {}
                Some(OAuthCode::SlowDown) => interval += SLOWER,
                Some(OAuthCode::AccessDenied) => return Err(SignInError::Denied),
                Some(OAuthCode::ExpiredToken) => return Err(SignInError::Expired),
                // The code was used: an answer of ours was lost, or somebody else has it.
                Some(OAuthCode::InvalidGrant) => return Err(SignInError::Spoiled),
                Some(_) => return Err(error.into()),
                // The door in front of the server answers in its own way (60-clients 7.3).
                None if error.refused().is_some_and(|r| r.status == 429) || error.is(Code::RateLimited) => {
                    interval += SLOWER;
                }
                None => match &error {
                    Error::Unreachable(_) | Error::Timeout(_) | Error::Broken(_) => interval += SLOWER,
                    Error::Refused(refused) if refused.can_retry() => interval += SLOWER,
                    _ => return Err(error.into()),
                },
            }
            left = left.saturating_sub(began.elapsed());
        }
        Err(SignInError::Expired)
    }
}
