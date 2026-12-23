//! `/oauth/…`: how a program gets its token and gives it back (RFC 6749, 7009, 8628). The pages where a person agrees are
//! those of the website.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse as _, Response};
use blance_accounts::programs::{OAuthRefusal, TokenForm};
use blance_common::{Network, Secret};

use crate::Api;
use crate::answer::{Answer, Refusal, json};
use crate::door::{REVOKE, START, TOKEN};
use crate::read::{self, Fields};
use crate::table::{Need, Route};

/// Every address of `/oauth`.
pub fn routes() -> Vec<Route> {
    vec![
        Route::new(Method::POST, "/oauth/token", Need::Nothing, Some(TOKEN), token),
        Route::new(Method::POST, "/oauth/device/code", Need::Nothing, Some(START), device_code),
        Route::new(Method::POST, "/oauth/revoke", Need::Nothing, Some(REVOKE), revoke),
    ]
}

/// Both flows end here: `authorization_code` with PKCE, and the device grant.
async fn token(State(api): State<Arc<Api>>, request: Request) -> Answer {
    let mut fields = form(request).await?;
    let form = TokenForm {
        grant_type: needed(&mut fields, "grant_type")?,
        client_id: needed(&mut fields, "client_id")?,
        code: fields.take("code"),
        code_verifier: fields.take("code_verifier"),
        redirect_uri: fields.take("redirect_uri"),
        device_code: fields.take("device_code"),
    };
    let missing: &[(&str, &String)] = match form.grant_type.as_str() {
        "authorization_code" => {
            &[("code", &form.code), ("code_verifier", &form.code_verifier), ("redirect_uri", &form.redirect_uri)]
        }
        "urn:ietf:params:oauth:grant-type:device_code" => &[("device_code", &form.device_code)],
        _ => &[],
    };
    if let Some((name, _)) = missing.iter().find(|(_, value)| value.is_empty()) {
        return Err(is_missing(name));
    }
    match api.accounts.exchange(form).await {
        Ok(answer) => json(&answer),
        Err(refusal) => refuse(&refusal),
    }
}

async fn device_code(State(api): State<Arc<Api>>, request: Request) -> Answer {
    let network = request.extensions().get::<Network>().cloned().unwrap_or_else(Network::local);
    let mut fields = form(request).await?;
    let client = needed(&mut fields, "client_id")?;
    let (scope, name) = (fields.take("scope"), fields.take("device_name"));
    match api.accounts.start_code_sign_in(&client, &scope, &name, &network).await {
        Ok(start) => json(&start),
        Err(refusal) => refuse(&refusal),
    }
}

/// Always 200, also for a token that nobody knows: the program only wants it gone (RFC 7009 2.2).
async fn revoke(State(api): State<Arc<Api>>, request: Request) -> Answer {
    let token = needed(&mut form(request).await?, "token")?;
    api.accounts.revoke_token(Secret::new(token)).await?;
    Ok(StatusCode::OK.into_response())
}

async fn form(request: Request) -> Result<Fields, Refusal> {
    Fields::of_form(&read::body(request, read::FORM).await?)
}

fn needed(fields: &mut Fields, name: &str) -> Result<String, Refusal> {
    let value = fields.take(name);
    if value.is_empty() { Err(is_missing(name)) } else { Ok(value) }
}

fn is_missing(name: &str) -> Refusal {
    Refusal::field(name, format!("{name} is missing. Send the fields as a form."))
}

/// The accounts have the names of the RFCs already.
fn refuse(refusal: &OAuthRefusal) -> Answer {
    let body = serde_json::to_vec(&refusal.body).map_err(|error| Refusal::broken(&error))?;
    let mut answer = Response::new(Body::from(body));
    *answer.status_mut() = StatusCode::from_u16(refusal.status).unwrap_or(StatusCode::BAD_REQUEST);
    let headers = answer.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    if matches!(refusal.status, 429 | 503) {
        headers.insert(header::RETRY_AFTER, HeaderValue::from_static("5"));
    }
    Ok(answer)
}
