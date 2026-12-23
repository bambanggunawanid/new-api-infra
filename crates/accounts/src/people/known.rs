//! "This browser has signed in to this account before." Opens nothing: it only gives the customer's own browser a counter
//! of its own, so that strangers who try passwords cannot lock the customer out.

use std::time::Duration;

use blance_common::{Id, Usr, random_base62};
use blance_vault::{Domain, Vault, same};
use data_encoding::BASE64URL_NOPAD;
use http::HeaderMap;

use super::cookie::{self, SetCookie};

const AGE: Duration = Duration::from_secs(180 * 24 * 60 * 60);

/// What the cookie proves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Known {
    pub customer: Id<Usr>,
    /// Which browser: random, made with its first sign-in.
    pub browser: String,
}

impl Known {
    pub(crate) fn new(customer: Id<Usr>) -> Self {
        Self { customer, browser: random_base62(22) }
    }

    pub(crate) fn read(headers: &HeaderMap, vault: &Vault) -> Option<Self> {
        let (text, given) = cookie::read(headers, cookie::KNOWN)?.rsplit_once('.')?;
        let is_ours = vault
            .macs(Domain::KnownBrowser, text.as_bytes())
            .any(|mac| same(BASE64URL_NOPAD.encode(&mac).as_bytes(), given.as_bytes()));
        let (customer, browser) = text.strip_prefix("v1.")?.split_once('.')?;
        is_ours.then_some(Self { customer: customer.parse().ok()?, browser: browser.to_owned() })
    }

    pub(crate) fn set_cookie(&self, vault: &Vault) -> SetCookie {
        let text = format!("v1.{}.{}", self.customer, self.browser);
        let mac = BASE64URL_NOPAD.encode(&vault.mac(Domain::KnownBrowser, text.as_bytes()));
        cookie::set(cookie::KNOWN, &format!("{text}.{mac}"), AGE)
    }

    pub(crate) fn bucket(&self) -> String {
        format!("known:{}:{}", self.customer, self.browser)
    }
}

#[cfg(test)]
mod tests {
    use blance_vault::{DataKey, Master, Masters};
    use http::header;

    use super::*;

    #[test]
    fn only_our_own_cookie_counts_and_only_for_its_account() {
        let masters = Masters::new(Master::new(1, [1; 32]), Vec::new());
        let vault = Vault::open(&DataKey::first_set(&masters), &masters).unwrap();
        let known = Known::new(Id::random());
        let read = |value: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::COOKIE, value.parse().unwrap());
            Known::read(&headers, &vault)
        };
        let set = known.set_cookie(&vault);
        let good = set.value().split(';').next().unwrap();
        assert_eq!(read(good), Some(known.clone()));
        let other = good.replace(&known.customer.to_string(), &Id::<Usr>::random().to_string());
        assert_eq!((read(&other), read(&good[..good.len() - 1]), read("__Host-known=x")), (None, None, None));
    }
}
