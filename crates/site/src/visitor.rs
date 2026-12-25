//! Who looks at a public page. Most visitors have no account; for those who are signed in a few words and links change.

use axum::http::{HeaderMap, HeaderValue, header};
use blance_accounts::people::SignUpDoor;
use blance_accounts::{Accounts, Visit};
use blance_common::Network;
use blance_ui::ThemeChoice;
use futures_util::future::BoxFuture;

/// What the public pages ask about people. [`Accounts`] answers it; a test answers what it needs.
pub trait Door: Send + Sync + 'static {
    /// The signed-in customer of a request. A session that has ended counts as nobody: these pages need none.
    fn visit<'a>(&'a self, headers: &'a HeaderMap, network: &'a Network) -> BoxFuture<'a, Seen>;

    /// Whether somebody can make an account by themselves now.
    fn takes_new_accounts(&self) -> BoxFuture<'_, bool>;
}

/// The answer of [`Door::visit`].
#[derive(Clone, Debug, Default)]
pub struct Seen {
    pub visit: Option<Visit>,
    /// `Set-Cookie` values that the answer must carry.
    pub set_cookies: Vec<HeaderValue>,
}

impl Door for Accounts {
    fn visit<'a>(&'a self, headers: &'a HeaderMap, network: &'a Network) -> BoxFuture<'a, Seen> {
        Box::pin(async move {
            match Self::visit(self, headers, network).await {
                Ok(Some(visit)) => {
                    let cookies = visit.set_cookies.iter().filter_map(|c| HeaderValue::from_str(c.value()).ok());
                    Seen { set_cookies: cookies.collect(), visit: Some(visit) }
                }
                // Why a session ended is said by the console, so its cookie stays until somebody goes there.
                Ok(None) => Seen::default(),
                Err(error) => {
                    tracing::debug!(%error, "a visitor of the public pages has no session");
                    Seen::default()
                }
            }
        })
    }

    fn takes_new_accounts(&self) -> BoxFuture<'_, bool> {
        Box::pin(async move {
            let door = self.sign_up_door().await;
            // Without an answer the button leads to the page for sign-up, which knows more.
            door.map_or(true, |door| door == SignUpDoor::Open)
        })
    }
}

/// One cookie of a request.
pub(crate) fn cookie<'h>(headers: &'h HeaderMap, name: &str) -> Option<&'h str> {
    let lines = headers.get_all(header::COOKIE).iter().filter_map(|line| line.to_str().ok());
    lines.flat_map(|line| line.split(';')).find_map(|pair| pair.trim().strip_prefix(name)?.strip_prefix('='))
}

/// The theme this browser asked for.
pub(crate) fn theme(headers: &HeaderMap) -> Option<ThemeChoice> {
    cookie(headers, "theme").and_then(ThemeChoice::parse)
}

/// Whether the browser has the cookie of a session. Good enough to choose a link; it opens nothing.
pub(crate) fn has_session_cookie(headers: &HeaderMap) -> bool {
    cookie(headers, "__Host-session").is_some_and(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookies_are_found_by_their_whole_name() {
        let mut headers = HeaderMap::new();
        headers.append(header::COOKIE, HeaderValue::from_static("a=1; my_theme=light;theme=dark"));
        headers.append(header::COOKIE, HeaderValue::from_static("__Host-session=x=y"));
        assert_eq!(theme(&headers), Some(ThemeChoice::Dark));
        assert_eq!((cookie(&headers, "__Host-session"), cookie(&headers, "b")), (Some("x=y"), None));
        assert!(has_session_cookie(&headers) && !has_session_cookie(&HeaderMap::new()));
    }
}
