//! E39: the finished bots with the finished server: a customer connects, hears of what happens, pauses a key, asks a model,
//! and disconnects. The operators hear of what goes wrong.

use std::time::Duration;

use blance_common::Ms;
use blance_e2e::{Bot, Door, OPERATORS, PATIENCE, Person, Slot, Stack, Visitor};
use blance_money::Micros;
use blance_testkit::{Answer, TelegramBot, TestKey, eventually};
use http::Method;
use serde_json::{Value, json};

/// Rina's Telegram, and that of somebody else.
const RINA: i64 = 7_001;
const OTHER: i64 = 7_002;

struct World {
    bot: Bot,
    stack: Stack,
    rina: Person,
    key: TestKey,
    visitor: Visitor,
}

impl World {
    async fn open(chat: bool) -> Self {
        let stack = Stack::start().await;
        let rina = stack.customer("rina").await;
        let key = stack.db.key_with(&rina.buyer, |new| new.name = "Production".to_owned()).await;
        let mut visitor = stack.visitor();
        visitor.sign_in(&rina).await;
        let bot = stack.bot(chat);
        // The website offers Telegram as soon as the bot has said its name.
        let named = "SELECT count(*) FROM settings WHERE key = 'telegram.bot_name'";
        eventually(PATIENCE, || async { stack.db.one::<i64>(named).await == 1 }).await;
        Self { bot, stack, rina, key, visitor }
    }

    fn telegram(&self) -> &TelegramBot {
        &self.stack.outside.telegram
    }

    fn says(&self, who: i64, text: &str) {
        self.telegram().user_says_in(who, "en", text);
    }

    async fn asks(&self, who: i64, text: &str, answer: &str) -> Value {
        self.says(who, text);
        hears(self.telegram(), who, answer).await
    }

    /// Presses a button of a message.
    fn presses(&self, who: i64, message: &Value, words: &str) {
        let rows =
            message["reply_markup"]["inline_keyboard"].as_array().unwrap_or_else(|| panic!("no buttons: {message}"));
        let all = rows.iter().filter_map(Value::as_array).flatten();
        let button = all.clone().find(|button| button["text"].as_str().unwrap().starts_with(words));
        let data = button.unwrap_or_else(|| panic!("no {words:?}: {message}"))["callback_data"].as_str().unwrap();
        self.telegram().user_presses(who, message["message_id"].as_i64().unwrap(), data);
    }

    /// The website makes a link. Returns its code.
    async fn offer(&mut self) -> String {
        self.visitor.get("/app/account/telegram").await;
        let page = self.visitor.send("/app/account/telegram", &[("cap", "25000")]).await;
        page.attr(".steps a", "href").unwrap().rsplit('=').next().unwrap().to_owned()
    }

    /// Everything on both sides.
    async fn link(&mut self) {
        let code = self.offer().await;
        let question = self.asks(RINA, &format!("/start {code}"), "Connect this Telegram to the account").await;
        self.presses(RINA, &question, "Connect");
        self.allow().await;
        self.is_connected().await;
    }

    /// The stand-in for Telegram presses buttons with an app in Indonesian, and the bot answers in the language it was
    /// connected in. From here on this person reads English.
    async fn is_connected(&self) {
        hears(self.telegram(), RINA, "Terhubung. Pemberitahuan akan masuk ke sini.").await;
        self.stack.db.sql("UPDATE telegram_links SET language = 'en' WHERE state = 'linked'").await;
    }

    /// Waits until the website asks, and presses Allow there.
    async fn allow(&mut self) {
        let allow = eventually(PATIENCE, || {
            let mut visitor = self.visitor.clone();
            async move { visitor.get("/app/account/telegram").await.attr("form[action$='/allow']", "action") }
        });
        let allow = allow.await;
        self.visitor.get("/app/account/telegram").await;
        self.visitor.send(&allow, &[]).await.leads_to();
    }

    /// The status of a small question. When it is over, nothing of it is held any more.
    async fn pays(&self) -> u16 {
        let body = json!({"model": "small-1", "max_tokens": 50, "messages": [{"role": "user", "content": "Halo"}]});
        let url = format!("{}/v1/messages", self.stack.api);
        let status = Door::ask(Method::POST, &url, self.key.secret.expose(), Some(&body)).await.status;
        self.stack.at_rest().await;
        status
    }

    /// Nothing that the customers' bot has ever said is a way to pay or leads to one, and its log names nobody.
    async fn end(self) {
        for call in self.telegram().all_calls().into_iter().filter(|call| call.method != "getUpdates") {
            let said = call.body.to_string().to_lowercase();
            for word in
                ["http", "t.me/", "/app/", "add credit", "top up", "isi saldo", "tambah kredit", "qris", "web_app"]
            {
                assert!(!said.contains(word), "{} says {word}: {said}", call.method);
            }
        }
        let log = self.bot.log();
        assert!(!log.is_empty());
        let secrets = [
            self.telegram().token(),
            self.stack.outside.telegram.ops().token(),
            "Rina",
            "rina",
            "a-password-for-the-bot",
        ];
        for secret in secrets {
            assert!(!log.contains(secret), "the log of the bot has {secret}:\n{log}");
        }
        assert!(self.bot.stop().await, "it ends in order");
        self.stack.db.is_sound().await;
    }
}

fn texts(bot: &TelegramBot, chat: i64) -> Vec<String> {
    let text =
        |message: &Value| message["text"].as_str().or(message["caption"].as_str()).unwrap_or_default().to_owned();
    bot.chat(chat).iter().map(text).collect()
}

/// Waits for a message with these words and returns the newest one.
async fn hears(bot: &TelegramBot, chat: i64, words: &str) -> Value {
    let begin = std::time::Instant::now();
    loop {
        let has = |message: &Value| {
            ["text", "caption"].iter().any(|part| message[*part].as_str().is_some_and(|t| t.contains(words)))
        };
        if let Some(found) = bot.chat(chat).into_iter().rev().find(has) {
            return found;
        }
        assert!(begin.elapsed() < PATIENCE, "nobody said {words:?}, but {:#?}", texts(bot, chat));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn count(bot: &TelegramBot, chat: i64, words: &str) -> usize {
    texts(bot, chat).iter().filter(|text| text.contains(words)).count()
}

#[tokio::test]
async fn e39_a_telegram_is_connected_only_when_both_sides_have_said_yes() {
    let mut world = World::open(false).await;
    let code = world.offer().await;
    // Whoever gets the link forwarded sees whose account it is about, and has nothing by looking.
    world.asks(OTHER, &format!("/start {code}"), "Only do this if").await;
    world.asks(OTHER, "/balance", "This bot works with your").await;
    let question =
        world.asks(RINA, &format!("/start {code}"), "Connect this Telegram to the account r***a@example.com?").await;
    world.presses(RINA, &question, "Connect");
    hears(world.telegram(), RINA, "Allow").await;
    let links = "SELECT group_concat(state) FROM telegram_links";
    assert_eq!(world.stack.db.one::<String>(links).await, "claimed", "nothing works before the website has said yes");
    world.says(RINA, "/balance");
    eventually(PATIENCE, || async { count(world.telegram(), RINA, "Allow") >= 2 }).await;
    assert!(!texts(world.telegram(), RINA).iter().any(|text| text.contains("100.000")));
    // The link is taken. A second person cannot have it any more.
    world.asks(OTHER, &format!("/start {code}"), "has expired or was already used").await;
    world.allow().await;
    world.is_connected().await;

    // The balance is a picture with the same numbers under it.
    let told = world.asks(RINA, "/balance", "100.000").await;
    assert!(told["photo"].is_array() && told["caption"].is_string(), "{told}");
    assert_eq!(count(world.telegram(), OTHER, "100.000"), 0);

    // Disconnected here, nothing is told there any more.
    let question = world.asks(RINA, "/unlink", "Disconnect this Telegram?").await;
    world.presses(RINA, &question, "Yes, disconnect");
    let ended = "SELECT (SELECT group_concat(state) FROM telegram_links) || (SELECT state FROM api_keys WHERE kind = 'telegram')";
    eventually(PATIENCE, || async { world.stack.db.one::<String>(ended).await == "endeddeleted" }).await;
    world.asks(RINA, "/balance", "This bot works with your").await;
    // And the other way round, on the website.
    world.link().await;
    let page = world.visitor.get("/app/account/telegram").await;
    let remove = page.attr("a[href$='/remove']", "href").unwrap();
    world.visitor.get(&remove).await;
    world.visitor.send(&remove, &[]).await.leads_to();
    let before = texts(world.telegram(), RINA).len();
    world.says(RINA, "/keys");
    eventually(PATIENCE, || async { texts(world.telegram(), RINA).len() > before }).await;
    assert!(!texts(world.telegram(), RINA).last().unwrap().contains("Production"));
    world.end().await;
}

#[tokio::test]
async fn e39_a_key_is_paused_from_telegram_and_every_notice_comes_once() {
    let mut world = World::open(false).await;
    world.link().await;
    assert_eq!(world.pays().await, 200);
    let list = world.asks(RINA, "/keys", "Your keys").await;
    world.presses(RINA, &list, "Pause Production");
    let paused = hears(world.telegram(), RINA, "is paused. Requests with it are refused.").await;
    assert_eq!(world.pays().await, 403);
    world.presses(RINA, &paused, "Undo: resume Production");
    hears(world.telegram(), RINA, "works again.").await;
    assert_eq!(world.pays().await, 200);

    // A key reaches its cap: one message, also after the bot has died and another one goes on, and two minutes later, when
    // everything that nobody has confirmed is given out again.
    let waiting = "SELECT count(*) FROM outbox WHERE channel = 'telegram' AND state IN ('queued', 'sending')";
    world.stack.db.sql(format!("UPDATE api_keys SET cap = spent + 1000000 WHERE id = {}", world.key.row.0)).await;
    assert_eq!(world.pays().await, 402);
    hears(world.telegram(), RINA, "has reached its").await;
    eventually(PATIENCE, || async { world.stack.db.one::<i64>(waiting).await == 0 }).await;
    let old = std::mem::replace(&mut world.bot, world.stack.bot(false));
    old.kill9().await;
    world.stack.advance(Duration::from_secs(120)).await;
    assert_eq!(world.pays().await, 402);
    world.asks(RINA, "/usage", "Last 7 days").await;
    assert_eq!(count(world.telegram(), RINA, "has reached its"), 1);

    // Somebody signs in at night: it is told, without a sound.
    let now = world.stack.now();
    let day = now.to_string()[..10].to_owned();
    let mut night = Ms::parse(&format!("{day}T23:30:00+07:00")).unwrap();
    if night < now {
        night = night.plus(Duration::from_secs(86_400));
    }
    world.stack.advance(night.since(now)).await;
    let mut other = world.stack.visitor();
    other.headers.retain(|(name, _)| *name != "user-agent");
    other.headers.push(("user-agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:146.0) Firefox/146.0".to_owned()));
    other.sign_in(&world.rina).await;
    hears(world.telegram(), RINA, "Somebody signed in to your account").await;
    let calls = world.telegram().calls("sendMessage");
    let night = calls.iter().rfind(|call| call.body.to_string().contains("Somebody signed in")).unwrap();
    assert_eq!(night.body["disable_notification"], true, "{:?}", night.body);
    world.end().await;
}

#[tokio::test]
async fn e39_questions_reach_a_model_only_when_chat_is_on() {
    let mut world = World::open(false).await;
    world.link().await;
    world.asks(RINA, "Apa itu Rust?", "This bot does not answer questions.").await;
    assert_eq!(world.stack.outside.model.paid_calls(), 0);
    let old = std::mem::replace(&mut world.bot, world.stack.bot(true));
    // Telegram allows one that listens at a time.
    old.kill9().await;
    let models = world.asks(RINA, "/model", "model").await;
    world.presses(RINA, &models, "small-1");
    eventually(PATIENCE, || async {
        world.stack.db.one::<i64>("SELECT count(*) FROM telegram_links WHERE model = 'small-1'").await == 1
    })
    .await;
    world.stack.outside.model.next(Answer::text("Bahasa pemrograman."));
    world.asks(RINA, "Apa itu Rust?", "Bahasa pemrograman.").await;
    // The key of the link has paid, with the cap that was chosen on the website.
    let paid = "SELECT cap || ' ' || (spent > 0) FROM api_keys WHERE kind = 'telegram' AND state = 'active'";
    let wanted = format!("{} 1", Micros::rupiah(25_000).get());
    eventually(PATIENCE, || async { world.stack.db.one::<String>(paid).await == wanted }).await;
    world.end().await;
}

#[tokio::test]
async fn e39_the_operators_hear_of_trouble_in_their_own_group_also_after_a_deploy() {
    let mut world = World::open(false).await;
    let ops = world.stack.outside.telegram.ops();
    let mut ayu = world.stack.desk("ayu").await;
    ayu.act("/service/switches/new?scope=signup", &[("reason", "a test of the group")]).await;
    let told = hears(ops, OPERATORS, "a test of the group").await;
    let buttons = told["reply_markup"].to_string();
    assert!(!buttons.contains("credit") && !buttons.contains("decide"), "no decision is made there: {buttons}");
    // Customers' bot and operators' bot are two: nothing of this is in the other one.
    assert!(texts(world.telegram(), OPERATORS).is_empty());

    // Another server has the work now. The bot knows both addresses and finds it.
    let green = world.stack.second_instance().await;
    let old = std::mem::replace(&mut world.bot, world.stack.bot(false));
    assert!(old.stop().await);
    world.stack.switch_to(green).await;
    assert!(world.stack.stop(Slot::Blue).await.success());
    let mut bima = world.stack.desk_on(green, "bima", world.stack.folder()).await;
    bima.act("/service/switches/new?scope=device_flow", &[("reason", "a second test")]).await;
    hears(ops, OPERATORS, "a second test").await;
    assert_eq!(texts(ops, OPERATORS).iter().filter(|text| text.contains("a test of the group")).count(), 1);
    world.end().await;
}
