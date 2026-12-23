//! The cookies of customers. All of them are `__Host-` cookies: only this host can set them, only over https, and the
//! address for models never sees them.

use std::fmt;
use std::time::Duration;

use blance_common::Secret;
use http::{HeaderMap, HeaderValue, header};

/// The signed-in browser.
pub const SESSION: &str = "__Host-session";
/// A visitor who is not signed in: protects forms and carries a half-finished sign-up, sign-in or reset.
pub const STRANGER: &str = "__Host-pre";
/// "This browser has signed in to this account before". Opens nothing.
pub const KNOWN: &str = "__Host-known";

/// The value of a cookie in a request.
pub fn read<'h>(headers: &'h HeaderMap, name: &str) -> Option<&'h str> {
    let all = headers.get_all(header::COOKIE).iter().filter_map(|value| value.to_str().ok());
    let mut pairs = all.flat_map(|line| line.split(';')).filter_map(|pair| pair.trim().split_once('='));
    pairs.find(|(own, _)| *own == name).map(|(_, value)| value)
}

/// A `Set-Cookie` value. It may hold a session, so its `Debug` shows only the name of the cookie.
#[derive(Clone)]
pub struct SetCookie(Secret<String>);

impl SetCookie {
    /// One that was written out elsewhere: the operators' cookie has stricter rules.
    pub(crate) fn written(text: String) -> Self {
        Self(Secret::new(text))
    }

    /// The value of the header.
    pub fn value(&self) -> &str {
        self.0.expose()
    }

    /// Adds the cookies to an answer, marked so that no log of headers shows them.
    pub fn put(cookies: &[Self], headers: &mut HeaderMap) {
        for cookie in cookies {
            // Always possible: names and values here are plain letters.
            if let Ok(mut value) = HeaderValue::from_str(cookie.value()) {
                value.set_sensitive(true);
                headers.append(header::SET_COOKIE, value);
            }
        }
    }
}

impl fmt::Debug for SetCookie {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = self.value().split('=').next().unwrap_or_default();
        write!(f, "SetCookie({name})")
    }
}

/// Sets a cookie. `Lax`: whoever comes back from the payment page must still be signed in.
pub fn set(name: &str, value: &str, max_age: Duration) -> SetCookie {
    let text = format!("{name}={value}; Max-Age={}; Path=/; Secure; HttpOnly; SameSite=Lax", max_age.as_secs());
    SetCookie(Secret::new(text))
}

/// Removes a cookie.
pub fn clear(name: &str) -> SetCookie {
    set(name, "", Duration::ZERO)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookies_are_found_among_others() {
        let mut headers = HeaderMap::new();
        headers.append(header::COOKIE, "theme=dark; __Host-session=abc; x".parse().unwrap());
        headers.append(header::COOKIE, "__Host-pre=p1".parse().unwrap());
        assert_eq!(read(&headers, SESSION), Some("abc"));
        assert_eq!(read(&headers, STRANGER), Some("p1"));
        assert_eq!(read(&headers, "session"), None);
        assert_eq!(read(&HeaderMap::new(), SESSION), None);
    }

    #[test]
    fn a_cookie_is_only_for_this_host_https_and_the_server() {
        let cookie = set(SESSION, "abc", Duration::from_secs(60));
        assert_eq!(cookie.value(), "__Host-session=abc; Max-Age=60; Path=/; Secure; HttpOnly; SameSite=Lax");
        assert!(clear(KNOWN).value().starts_with("__Host-known=; Max-Age=0;"));
    }

    #[test]
    fn a_cookie_reaches_the_answer_and_no_log() {
        let cookies = [set(SESSION, "abc", Duration::from_secs(60)), clear(STRANGER)];
        let mut headers = HeaderMap::new();
        SetCookie::put(&cookies, &mut headers);
        assert_eq!(headers.get_all(header::SET_COOKIE).iter().next().unwrap(), cookies[0].value());
        assert_eq!(headers.get_all(header::SET_COOKIE).iter().count(), 2);
        let said = format!("{cookies:?} {headers:?}");
        assert!(said.contains("SetCookie(__Host-session)") && !said.contains("abc"), "{said}");
    }
}
