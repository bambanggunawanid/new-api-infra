//! Model requests that do not come through the API door: from the page "Try" and from the bot. Whoever calls these
//! functions has checked the customer already, so no key is asked for; the key only pays. Everything else is the same as
//! at the door: limits, caps, countries, switches.

use std::sync::Arc;

use axum::body::Body;
use blance_accounts::{TokenKind, Visit as PageVisit, new_token, shown_parts};
use blance_common::{Country, Id, KeyId, Ms, Network, Tgl, UserId};
use blance_money::Micros;
use blance_shapes::{CapPeriod, Code, KeyKind};
use blance_store::ledger::{self, AddKey};
use blance_store::{StoreError, Tx};
use blance_wire::error::ApiError;
use blance_wire::scan::scan;
use blance_wire::{Dialect, Endpoint};
use bytes::Bytes;
use http::{HeaderMap, Response};
use rusqlite::OptionalExtension as _;

use crate::admit::Known;
use crate::door::answers;
use crate::flow::{Login, Visit};
use crate::headers;
use crate::relay::Relay;
use crate::words::Deny;

/// The page sends text. More than this is not a conversation.
const LARGEST: usize = 256 << 10;
/// The bot sends pictures and a PDF too: 10 MB are 14 MB in base64.
const LARGEST_WITH_FILES: usize = 20 << 20;
/// How long the country of the browser that linked a Telegram account counts.
const COUNTRY_COUNTS: i64 = 90 * 86_400_000;

/// What may come from inside.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Content {
    Text,
    /// Pictures and files that are sent along. Never an address that the provider would have to fetch.
    WithFiles,
}

impl Relay {
    /// Asks a model for the page "Try". `body` is a request in OpenAI's Chat Completions format, the one that every model
    /// for conversations answers, whoever makes it; text only. The answer has the event `blance_receipt` at the end. It is paid by the customer's key of kind `playground`, which is made at the first
    /// use and has a cap a month (PAR-099).
    pub async fn playground(self: &Arc<Self>, visit: &PageVisit, body: Bytes) -> Response<Body> {
        let (user, network) = (visit.customer.user, visit.network.clone());
        let cap = self.store.settings().playground.cap_idr;
        let key = self.store.write(move |tx| playground_key(tx, user, Micros::rupiah(cap))).await;
        self.ask_inside(key, network, Endpoint::Chat, body, Content::Text).await
    }

    /// Asks a model for a linked Telegram user, with pictures and a PDF where the model reads them. The key and its cap were
    /// chosen when the account was linked, and the country is the one of the browser that allowed it.
    pub async fn for_telegram(self: &Arc<Self>, link: Id<Tgl>, body: Bytes) -> Response<Body> {
        let found = self.store.read(move |c| {
            let sql = "SELECT api_key_id, country, coalesce(linked_at, created_at) FROM telegram_links
                       WHERE public_id = ?1 AND state = 'linked' AND api_key_id IS NOT NULL";
            let row: Option<(KeyId, Option<Country>, Ms)> =
                c.prepare_cached(sql)?.query_row([link], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?;
            let (key, country, since) = row.ok_or(StoreError::NotFound("the link"))?;
            Ok::<_, StoreError>((key, country.filter(|_| c.now().get() - since.get() < COUNTRY_COUNTS)))
        });
        let (key, country) = match found.await {
            Ok((key, country)) => (Ok(key), country),
            Err(error) => (Err(error), None),
        };
        let network = Network { country, user_agent: "blance-bot".to_owned(), ..Network::local() };
        self.ask_inside(key, network, Endpoint::Messages, body, Content::WithFiles).await
    }

    async fn ask_inside(
        self: &Arc<Self>,
        key: Result<KeyId, StoreError>,
        network: Network,
        endpoint: Endpoint,
        body: Bytes,
        content: Content,
    ) -> Response<Body> {
        let dialect = if endpoint == Endpoint::Chat { Dialect::Chat } else { Dialect::Messages };
        let id = Id::random();
        let allowed = match key {
            Ok(key) => is_conversation(endpoint, &body, content).map(|()| key),
            Err(StoreError::NotFound(_)) => Err(Deny::plain(Code::NotFound)),
            Err(error) => Err(Deny::internal(&error)),
        };
        let mut answer = match allowed {
            Ok(key) => {
                let visit = Visit {
                    id,
                    endpoint,
                    dialect,
                    began: self.timer.now(),
                    login: Login::Known(Known::Row(key)),
                    wants_receipt: true,
                    query: None,
                    headers: HeaderMap::new(),
                    network,
                };
                Box::pin(self.clone().generate(visit, Body::from(body))).await
            }
            Err(deny) => answers::error(&deny.error, dialect, id),
        };
        headers::name(answer.headers_mut(), id);
        answer
    }
}

/// Tools are for programs.
fn is_conversation(endpoint: Endpoint, body: &[u8], content: Content) -> Result<(), Deny> {
    let with_files = content == Content::WithFiles;
    if body.len() > if with_files { LARGEST_WITH_FILES } else { LARGEST } {
        let says = if with_files { "The conversation is too long." } else { "The conversation is longer than 256 KB." };
        return Err(Deny::with(Code::RequestTooLarge, format!("{says} Start a new one.")));
    }
    let scan = scan(endpoint, body)?;
    let has_files = scan.media.images > 0 || scan.media.files > 0;
    if scan.tools > 0 || scan.media.images_by_address > 0 || (has_files && !with_files) {
        let what = if with_files { "text, and pictures and files that are sent along," } else { "text" };
        let says = format!("Only {what} can be used here.");
        return Err(ApiError::new(Code::FeatureNotOffered, says).at("messages").into());
    }
    Ok(())
}

/// The customer's key for the page "Try". Two pages that open it at once find the same one.
fn playground_key(tx: &Tx, user: UserId, cap: Micros) -> Result<KeyId, StoreError> {
    let sql = "SELECT id FROM api_keys WHERE user_id = ?1 AND kind = 'playground' AND state <> 'deleted'";
    if let Some(key) = tx.prepare_cached(sql)?.query_row([user], |r| r.get(0)).optional()? {
        return Ok(key);
    }
    let sql = "SELECT coalesce(max(tile), -1) + 1 FROM api_keys WHERE user_id = ?1";
    let tile = tx.prepare_cached(sql)?.query_row([user], |r| r.get(0))?;
    // Nobody ever sees this secret, but every key has one.
    let secret = new_token(TokenKind::ApiKey);
    let (shown_prefix, shown_last4) = shown_parts(secret.expose());
    let key = AddKey {
        id: Id::random(),
        user,
        kind: KeyKind::Playground,
        name: "Playground".to_owned(),
        tile,
        secret,
        shown_prefix,
        shown_last4,
        cap,
        period: CapPeriod::Month,
        expires_at: None,
        models: None,
        addresses: None,
        device: None,
        token: None,
        spent: Micros::ZERO,
    };
    ledger::add_key(tx, &key)
}
