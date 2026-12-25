use blance_common::{Id, Key as KeyRef, Req, Secret};
use blance_shapes::{
    Ack, Balance, BotFacts, BotHere, Floor, GuestChange, Key, LinkCheck, LinkClaim, LinkOffer, ModelCard, Outgoing,
    Page, PausedKey, Ready, Receipt, TelegramUser, UsageReport,
};
use reqwest::Method;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::ask::Models;
use crate::http::{Again, Base, Call, Caller};
use crate::{Error, Http, UsageQuery};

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

    /// Tells the bot's name, and hears what its texts need.
    pub async fn hello(&self, here: &BotHere) -> Result<BotFacts, Error> {
        self.caller.typed(&Call::json(Method::POST, "/internal/telegram/bot", here, Again::Yes)?).await
    }

    /// Looks at a link code without using it up.
    pub async fn check_link(&self, check: &LinkCheck) -> Result<LinkOffer, Error> {
        let call = Call::json(Method::POST, "/internal/telegram/links/check", check, Again::Yes)?;
        self.caller.typed(&call).await
    }

    /// Uses a link code. The customer still has to allow it on the website. Until then the same person may send it again and
    /// gets the same answer.
    pub async fn claim_link(&self, claim: &LinkClaim) -> Result<TelegramUser, Error> {
        self.caller.typed(&Call::json(Method::POST, "/internal/telegram/links", claim, Again::Yes)?).await
    }

    pub async fn user(&self, telegram_user: i64) -> Result<TelegramUser, Error> {
        self.get(&format!("/internal/telegram/users/{telegram_user}")).await
    }

    /// Changes language, model or notices, and gives the user as they stand then.
    pub async fn change_user(&self, telegram_user: i64, change: &GuestChange) -> Result<TelegramUser, Error> {
        let path = format!("/internal/telegram/users/{telegram_user}");
        self.caller.typed(&Call::json(Method::PATCH, path, change, Again::Yes)?).await
    }

    /// Forgets a Telegram user.
    pub async fn unlink(&self, telegram_user: i64) -> Result<(), Error> {
        let mut call = Call::get(format!("/internal/telegram/users/{telegram_user}"));
        call.method = Method::DELETE;
        self.caller.send(&call).await.map(|_| ())
    }

    /// The person has let the bot write again after blocking it.
    pub async fn came_back(&self, telegram_user: i64) -> Result<(), Error> {
        let path = format!("/internal/telegram/users/{telegram_user}/back");
        let call = Call::json(Method::POST, path, &serde_json::json!({}), Again::Yes)?;
        self.caller.send(&call).await.map(|_| ())
    }

    pub async fn balance(&self, telegram_user: i64) -> Result<Balance, Error> {
        self.get(&format!("/internal/telegram/users/{telegram_user}/balance")).await
    }

    /// The facts behind the picture of the account.
    pub async fn floor(&self, telegram_user: i64) -> Result<Floor, Error> {
        self.get(&format!("/internal/telegram/users/{telegram_user}/floor")).await
    }

    pub async fn usage(&self, telegram_user: i64, query: &UsageQuery) -> Result<UsageReport, Error> {
        self.get(&query.path(&format!("/internal/telegram/users/{telegram_user}/usage"))).await
    }

    /// One request of the bot's own key, with what it cost.
    pub async fn receipt(&self, telegram_user: i64, request: Id<Req>) -> Result<Receipt, Error> {
        self.get(&format!("/internal/telegram/users/{telegram_user}/requests/{request}")).await
    }

    pub async fn keys(&self, telegram_user: i64) -> Result<Vec<Key>, Error> {
        let page: Page<Key> = self.get(&format!("/internal/telegram/users/{telegram_user}/keys")).await?;
        Ok(page.data)
    }

    /// Pauses a key, and says whether this person can take that back in the bot.
    pub async fn pause_key(&self, telegram_user: i64, key: Id<KeyRef>) -> Result<PausedKey, Error> {
        self.key_action(telegram_user, key, "pause").await
    }

    /// Only the bot's own pause of the last 10 minutes can be taken back.
    pub async fn resume_key(&self, telegram_user: i64, key: Id<KeyRef>) -> Result<Key, Error> {
        self.key_action(telegram_user, key, "resume").await
    }

    /// The models this person may use, in the order of the catalogue.
    pub async fn cards(&self, telegram_user: i64) -> Result<Vec<ModelCard>, Error> {
        let page: Page<ModelCard> = self.get(&format!("/internal/telegram/users/{telegram_user}/models")).await?;
        Ok(page.data)
    }

    async fn key_action<T: DeserializeOwned>(
        &self,
        telegram_user: i64,
        key: Id<KeyRef>,
        action: &str,
    ) -> Result<T, Error> {
        let path = format!("/internal/telegram/users/{telegram_user}/keys/{key}/{action}");
        // Both say how it should be, so a second one does no harm.
        let call = Call::json(Method::POST, path, &serde_json::json!({}), Again::Yes)?;
        self.caller.typed(&call).await
    }

    /// Notices to send, leased for 60 seconds. `bot` is `customer` or `ops`. The server may wait up to `wait` seconds. One of
    /// a kind that this program does not know is left out: it must not hold up the others.
    pub async fn outbox(&self, bot: &str, wait: u8, limit: u8) -> Result<Vec<Outgoing>, Error> {
        let path = format!("/internal/telegram/outbox?bot={bot}&wait={}&limit={limit}", wait.min(25));
        let page: Page<Value> = self.get(&path).await?;
        Ok(page.data.into_iter().filter_map(|notice| serde_json::from_value(notice).ok()).collect())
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
