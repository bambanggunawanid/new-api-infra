//! The same form again. Some answers show something that exists once: a token, recovery codes, a link. After a double click
//! the browser shows only the second answer, and after a lost connection people send the form once more. So for ten minutes
//! the same form, byte by byte and from the same browser, gets the first answer (30-accounts.md 16).
//!
//! The answers are in memory and nowhere else: what is shown once is not written down. After a restart the second form is
//! an ordinary one, and is told that the thing exists already.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::body::{Body, to_bytes};
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse as _, Response};
use blance_common::{Ms, Secret};
use blance_vault::Domain;

use super::answer::Answer;
use super::form::MOST as MOST_FORM;
use super::front::Front;

/// How long an answer is kept.
const KEPT: Duration = Duration::from_secs(10 * 60);
/// Answers at once. The oldest goes first.
const MOST: usize = 256;
/// The largest answer that is kept. Pages of ours are far smaller.
const LARGEST: usize = 256 * 1024;
const SESSION: &str = "__Host-session";

type Hash = [u8; 32];

/// The answers that may be asked for again.
#[derive(Default)]
pub(super) struct Again(Mutex<HashMap<Hash, (Ms, Slot)>>);

/// Whoever comes second waits for the first.
type Slot = Arc<tokio::sync::Mutex<Option<Kept>>>;

/// An answer, and which session cookies the same browser can have: the one it came with, and the one it got.
struct Kept {
    headers: HeaderMap,
    body: Secret<Vec<u8>>,
    cookies: Vec<HeaderValue>,
    holders: Vec<Option<Hash>>,
}

impl Again {
    fn slot(&self, form: Hash, now: Ms) -> Slot {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.retain(|_, (at, _)| now.since(*at) < KEPT);
        if all.len() >= MOST
            && !all.contains_key(&form)
            && let Some(oldest) = all.iter().min_by_key(|(_, (at, _))| *at).map(|(form, _)| *form)
        {
            all.remove(&oldest);
        }
        Arc::clone(&all.entry(form).or_insert_with(|| (now, Slot::default())).1)
    }
}

/// Stands around the handlers whose answers exist once.
pub(super) async fn the_first_answer(request: Request, next: Next) -> Response {
    let Some(front) = request.extensions().get::<Front>().cloned() else {
        return Answer::broken(&"a form outside of `Pages`").into_response();
    };
    let (parts, body) = request.into_parts();
    let Ok(body) = to_bytes(body, MOST_FORM).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let vault = front.web().store.vault();
    let hash = |text: &[u8]| vault.mac(Domain::FormToken, text);
    let form = hash(&[b"again|", parts.uri.path().as_bytes(), b"|", &body].concat());
    let is_once = body.windows(6).any(|part| part == b"_once=");
    let request = Request::from_parts(parts, Body::from(body));
    if !is_once {
        return next.run(request).await;
    }
    let holder = front.cookie(SESSION).map(|cookie| hash(cookie.as_bytes()));
    let slot = front.web().again.slot(form, front.web().store.now());
    let web = Arc::clone(front.web());
    // The browser gives the first request up when the second one leaves. What it began still has to be told.
    let work = async move {
        let mut kept = slot.lock().await;
        if let Some(kept) = kept.as_ref().filter(|kept| kept.holders.contains(&holder)) {
            kept.cookies.iter().for_each(|cookie| front.add_cookie(cookie.clone()));
            return (StatusCode::OK, kept.headers.clone(), kept.body.expose().clone()).into_response();
        }
        let answer = next.run(request).await;
        if answer.status() != StatusCode::OK {
            return answer;
        }
        let (parts, body) = answer.into_parts();
        let Ok(body) = to_bytes(body, LARGEST).await else {
            return Answer::broken(&"an answer that cannot be kept").into_response();
        };
        let cookies = front.cookies_so_far();
        let mut holders = vec![holder];
        for cookie in cookies.iter().filter_map(|cookie| cookie.to_str().ok()) {
            if let Some(value) = cookie.strip_prefix(SESSION).and_then(|rest| rest.strip_prefix('=')) {
                let value = value.split(';').next().unwrap_or_default();
                let vault = front.web().store.vault();
                holders.push((!value.is_empty()).then(|| vault.mac(Domain::FormToken, value.as_bytes())));
            }
        }
        *kept = Some(Kept { headers: parts.headers.clone(), body: Secret::new(body.to_vec()), cookies, holders });
        Response::from_parts(parts, Body::from(body))
    };
    let answer = web.accounts.to_the_end(work).await;
    answer.unwrap_or_else(|| Answer::broken(&"a form ended without an answer").into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_forgotten_after_ten_minutes_and_never_pile_up() {
        let (again, start) = (Again::default(), Ms::new(1_000_000));
        let form = |n: usize| {
            let mut form = [0; 32];
            form[..8].copy_from_slice(&n.to_be_bytes());
            form
        };
        let first = again.slot(form(0), start);
        assert!(Arc::ptr_eq(&first, &again.slot(form(0), start.plus(KEPT - Duration::from_secs(1)))));
        assert!(!Arc::ptr_eq(&first, &again.slot(form(0), start.plus(KEPT))));
        for n in 0..2 * MOST {
            again.slot(form(n), start.plus(KEPT + Duration::from_millis(n as u64)));
        }
        assert_eq!(again.0.lock().unwrap().len(), MOST);
        assert!(!again.0.lock().unwrap().contains_key(&form(1)), "the oldest went first");
    }
}
