use blance_common::{Id, Key as KeyRef, Secret};
use blance_shapes::{
    Ack, Balance, Key, LinkCheck, LinkClaim, LinkOffer, Outgoing, Page, Ready, TelegramUser, UsageReport,
};
use reqwest::Method;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::ask::Models;
use crate::http::{Again, Base, Call, Caller};
use crate::{Error, Http};

/// The internal listener of the server, for the bot. It takes the bot's service token and says for which Telegram user
/// something is done.
#[derive(Clone)]
pub struct Inside {
    caller: Caller,
}

impl Inside {
    pub fn new(http: &Http, base: Base, service_token: Secret<String>) -> Self {
        Self { caller: Caller::new(http, base, Some(service_token)) }
    }

    /// Of two servers during a deploy, the one that is active (80-server.md 4). `None`: neither says so.
    pub async fn active(servers: &[Self]) -> Option<&Self> {
        for server in servers {
            if server.ready().await.is_ok_and(|ready| ready.active) {
                return Some(server);
            }
        }
        None
    }

    pub async fn ready(&self) -> Result<Ready, Error> {
        self.get("/internal/ready").await
    }

    /// A typed `GET` below `/internal/`.
    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, Error> {
        self.caller.typed(&Call::get(path)).await
    }

    /// A typed call that changes something. It is sent again only when the first one certainly did nothing.
    pub async fn change<B: Serialize, T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: &B,
    ) -> Result<T, Error> {
        self.caller.typed(&Call::json(method, path, body, Again::OnlyIfNotDone)?).await
    }

    /// Looks at a link code without using it up.
    pub async fn check_link(&self, check: &LinkCheck) -> Result<LinkOffer, Error> {
        let call = Call::json(Method::POST, "/internal/telegram/links/check", check, Again::Yes)?;
        self.caller.typed(&call).await
    }

    /// Uses a link code. The customer still has to allow it on the website.
    pub async fn claim_link(&self, claim: &LinkClaim) -> Result<TelegramUser, Error> {
        self.change(Method::POST, "/internal/telegram/links", claim).await
    }

    pub async fn user(&self, telegram_user: i64) -> Result<TelegramUser, Error> {
        self.get(&format!("/internal/telegram/users/{telegram_user}")).await
    }

    /// Forgets a Telegram user.
    pub async fn unlink(&self, telegram_user: i64) -> Result<(), Error> {
        let mut call = Call::get(format!("/internal/telegram/users/{telegram_user}"));
        call.method = Method::DELETE;
        self.caller.send(&call).await.map(|_| ())
    }

    pub async fn balance(&self, telegram_user: i64) -> Result<Balance, Error> {
        self.get(&format!("/internal/telegram/users/{telegram_user}/balance")).await
    }

    pub async fn usage(&self, telegram_user: i64) -> Result<UsageReport, Error> {
        self.get(&format!("/internal/telegram/users/{telegram_user}/usage")).await
    }

    pub async fn keys(&self, telegram_user: i64) -> Result<Vec<Key>, Error> {
        let page: Page<Key> = self.get(&format!("/internal/telegram/users/{telegram_user}/keys")).await?;
        Ok(page.data)
    }

    pub async fn pause_key(&self, telegram_user: i64, key: Id<KeyRef>) -> Result<Key, Error> {
        self.key_action(telegram_user, key, "pause").await
    }

    /// Only the bot's own pause of the last 10 minutes can be taken back.
    pub async fn resume_key(&self, telegram_user: i64, key: Id<KeyRef>) -> Result<Key, Error> {
        self.key_action(telegram_user, key, "resume").await
    }

    async fn key_action(&self, telegram_user: i64, key: Id<KeyRef>, action: &str) -> Result<Key, Error> {
        let path = format!("/internal/telegram/users/{telegram_user}/keys/{key}/{action}");
        // Both say how it should be, so a second one does no harm.
        let call = Call::json(Method::POST, path, &serde_json::json!({}), Again::Yes)?;
        self.caller.typed(&call).await
    }

    /// Notices to send, leased for 60 seconds. `bot` is `customer` or `ops`. The server may wait up to `wait` seconds.
    pub async fn outbox(&self, bot: &str, wait: u8, limit: u8) -> Result<Vec<Outgoing>, Error> {
        let path = format!("/internal/telegram/outbox?bot={bot}&wait={}&limit={limit}", wait.min(25));
        let page: Page<Outgoing> = self.get(&path).await?;
        Ok(page.data)
    }

    /// Tells which notices were sent and which people have blocked the bot.
    pub async fn ack(&self, ack: &Ack) -> Result<(), Error> {
        let call = Call::json(Method::POST, "/internal/telegram/outbox/ack", ack, Again::Yes)?;
        self.caller.send(&call).await.map(|_| ())
    }

    /// Model requests on the bot key of a Telegram user.
    pub fn models(&self, telegram_user: i64) -> Models {
        Models::for_telegram(&self.caller, telegram_user)
    }
}
