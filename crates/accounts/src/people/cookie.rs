//! Our cookies. All of them are `__Host-` cookies: only this host can set them, only over https, and the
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
/// The session of an operator.
pub const OPERATOR: &str = "__Host-ops";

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

/// Sets a cookie of the operators' door. `Strict`: nothing leads there from another website. Without `max_age` it ends with
/// the browser; the limits of the server count.
pub fn set_strict(name: &str, value: &str, max_age: Option<Duration>) -> SetCookie {
    let life = max_age.map(|life| format!(" Max-Age={};", life.as_secs())).unwrap_or_default();
    SetCookie(Secret::new(format!("{name}={value};{life} Path=/; Secure; HttpOnly; SameSite=Strict")))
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
        headers.append(header::COOKIE, "my__Host-ops=x".parse().unwrap());
        assert_eq!(read(&headers, OPERATOR), None);
        assert_eq!(read(&HeaderMap::new(), SESSION), None);
    }

    /// PAR-294
    #[test]
    fn a_cookie_is_only_for_this_host_https_and_the_server() {
        let cookie = set(SESSION, "abc", Duration::from_secs(60));
        assert_eq!(cookie.value(), "__Host-session=abc; Max-Age=60; Path=/; Secure; HttpOnly; SameSite=Lax");
        assert!(clear(KNOWN).value().starts_with("__Host-known=; Max-Age=0;"));
        let strict = "; Path=/; Secure; HttpOnly; SameSite=Strict";
        assert_eq!(set_strict(OPERATOR, "abc", None).value(), format!("__Host-ops=abc{strict}"));
        let ticket = set_strict(STRANGER, "abc", Some(Duration::from_secs(60)));
        assert_eq!(ticket.value(), format!("__Host-pre=abc; Max-Age=60{strict}"));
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
