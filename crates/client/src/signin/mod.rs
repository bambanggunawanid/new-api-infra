//! Signing in. Normally the browser on this machine opens and comes back to a small listener here ([`browser`]); on a
//! machine without a browser a code is typed on another one ([`device`]). Both end with a [`Credential`].

pub mod browser;
pub mod device;
mod neighbour;

use blance_common::Secret;
use blance_shapes::{Code, OAuthCode, Scope, TokenAnswer};
use bytes::Bytes;
use reqwest::Method;

use crate::credentials::Credential;
use crate::http::{Again, Base, Body, Call, Caller, decode};
use crate::site::trusted_api;
use crate::text::{is_plain_token, short_line};
use crate::{Account, Error, Http, Kind, Site};

/// What the customer is asked to allow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wish {
    pub scopes: Vec<Scope>,
    /// The name of this computer. The customer has seen it: [`crate::places::device_name`].
    pub device_name: String,
}

impl Wish {
    /// Everything the command line and the desktop app can use.
    pub fn everything(device_name: &str) -> Self {
        Self { scopes: Scope::ALL.to_vec(), device_name: short_line(device_name, 60) }
    }

    fn scope_text(&self) -> String {
        self.scopes.iter().map(|scope| scope.as_str()).collect::<Vec<_>>().join(" ")
    }
}

/// Why signing in did not work.
#[derive(Debug, thiserror::Error)]
pub enum SignInError {
    #[error(transparent)]
    Client(#[from] Error),
    /// "This was not me", or Deny.
    #[error("The sign-in was refused on the website.")]
    Denied,
    #[error("The sign-in took too long.")]
    Expired,
    /// The answer with the sign-in was lost, or somebody else used the code. It was sent again then, because a code that comes
    /// twice ends the device it gave.
    #[error("The sign-in could not be completed.")]
    Spoiled,
    #[error("This computer cannot listen for the browser: {0}.")]
    NoListener(String),
}

impl SignInError {
    pub fn kind(&self) -> Kind {
        match self {
            Self::Client(error) => error.kind(),
            Self::NoListener(_) => Kind::Failed,
            Self::Denied | Self::Expired | Self::Spoiled => Kind::SignIn,
        }
    }

    pub fn hint(&self) -> Option<String> {
        match self {
            Self::Client(error) => error.hint(),
            Self::Denied | Self::Expired | Self::Spoiled => Some("Start again with `blance login`.".to_owned()),
            Self::NoListener(_) => Some("Use a code instead: blance login --device".to_owned()),
        }
    }
}

/// Reads a credential out of a stored API key, for `blance login --with-key`: no account data, only model requests.
///
/// # Errors
/// [`Error::Wrong`] when it cannot be a key.
pub fn with_key(http: &Http, site: &Site, key: &str) -> Result<Credential, Error> {
    let key = key.trim();
    if !key.starts_with("sk-") || !is_plain_token(key) {
        return Err(Error::Wrong("This is not an API key. A key begins with sk-.".to_owned()));
    }
    Ok(Credential {
        site: site.origin.clone(),
        api: site.api.clone(),
        token: None,
        key: Secret::new(key.to_owned()),
        device: None,
        key_id: None,
        since: http.now(),
    })
}

/// Ends the sign-in on the server: the device is gone and its keys stop. Then forget it here with
/// [`crate::credentials::Credentials::forget`], also when this fails, for example without a connection.
///
/// # Errors
/// The server could not be told. The customer can still remove the device on the website.
pub async fn sign_out(http: &Http, site: &Site, credential: &Credential) -> Result<(), Error> {
    let Some(token) = &credential.token else { return Ok(()) };
    if credential.site != site.origin {
        return Err(Error::NotSignedIn);
    }
    let call = form(&site.oauth.revoke, &[("token", token.expose())], Again::Yes);
    match caller(http, site).send(&call).await {
        // It was already ended.
        Err(error) if error.is(Code::TokenInvalid) => Ok(()),
        answer => answer.map(|_| ()),
    }
}

fn caller(http: &Http, site: &Site) -> Caller {
    Caller::new(http, Base::door(&site.origin, &site.origin), None)
}

fn form(path: &str, fields: &[(&str, &str)], again: Again) -> Call {
    let body = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(fields).finish();
    Call {
        method: Method::POST,
        path: path.to_owned(),
        headers: Vec::new(),
        body: Body::Form(Bytes::from(body)),
        again,
    }
}

/// The name of an OAuth error, when the answer has one.
fn oauth_code(error: &Error) -> Option<OAuthCode> {
    let refused = error.refused()?;
    serde_json::from_value(serde_json::Value::from(refused.code.as_str())).ok()
}

/// Turns the answer of `/oauth/token` into a credential and looks up which device it is.
async fn complete(http: &Http, site: &Site, body: &[u8]) -> Result<Credential, SignInError> {
    let base = Base::door(&site.origin, &site.origin);
    let answer: TokenAnswer = decode(body, &base)?;
    let strange = |what| Error::Unexpected { host: site.origin.authority(), what };
    let good = answer.access_token.starts_with("blc_at_")
        && answer.api_key.starts_with("sk-")
        && is_plain_token(&answer.access_token)
        && is_plain_token(&answer.api_key);
    if !good {
        return Err(strange("the sign-in has another form").into());
    }
    let api = trusted_api(&site.origin, &answer.api_base)?;
    if api != site.api {
        return Err(Error::ForeignApi { site: site.origin.authority(), api: api.authority() }.into());
    }
    let mut credential = Credential {
        site: site.origin.clone(),
        api,
        token: Some(Secret::new(answer.access_token)),
        key: Secret::new(answer.api_key),
        device: None,
        key_id: None,
        since: http.now(),
    };
    // The names of the device and its key are a comfort. Without them the sign-in is still good.
    if let Some(token) = credential.token.clone()
        && let Ok(me) = Account::new(http, &site.origin, token).me().await
        && let Some(device) = me.device
    {
        credential.device = Some(device.id);
        credential.key_id = device.key_id;
    }
    Ok(credential)
}
