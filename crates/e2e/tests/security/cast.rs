//! Who plays along: a customer who owns one of everything, an operator with the second factor at hand, and a plain
//! connection that sends any bytes.

use std::path::Path;
use std::time::Duration;

use blance_common::{Id, Key, Tok, random_base62};
use blance_e2e::{Got, OPERATOR_PASSWORD, Person, Slot, Stack, Visitor};
use blance_testkit::{Answer, authenticator_code};
use http::Method;
use reqwest::Client;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

/// The password between the bot and the server, as the harness writes it into the settings.
pub const BOT: &str = "a-password-for-the-bot-of-these-tests";
/// The pair of the example in RFC 7636.
pub const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";

pub fn http() -> Client {
    Client::builder().tls_certs_only([]).no_proxy().redirect(reqwest::redirect::Policy::none()).build().unwrap()
}

/// An answer of one of the APIs.
#[derive(Clone, Debug)]
pub struct Told {
    pub status: u16,
    pub text: String,
}

impl Told {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap_or_else(|error| panic!("{error}: {}", self.text))
    }

    pub fn code(&self) -> String {
        let body = self.json();
        let code = body.pointer("/error/details/error_code").or_else(|| body.pointer("/error/code"));
        code.and_then(Value::as_str).unwrap_or_default().to_owned()
    }
}

/// Asks with a token or a key.
pub async fn call(method: Method, url: &str, bearer: &str, body: Option<&Value>) -> Told {
    let mut request = http().request(method, url).bearer_auth(bearer);
    if let Some(body) = body {
        request = request.header("content-type", "application/json").body(body.to_string());
    }
    let answer = request.send().await.unwrap();
    Told { status: answer.status().as_u16(), text: answer.text().await.unwrap() }
}

pub fn question(text: &str) -> Value {
    json!({"model": "small-1", "max_tokens": 50, "messages": [{"role": "user", "content": text}]})
}

/// A customer with one of everything, and what a program or a thief would hold in hand.
pub struct Owner {
    pub person: Person,
    pub visitor: Visitor,
    /// `key_…`, its name begins with the name of the customer.
    pub key: String,
    pub key_secret: String,
    pub request: String,
    pub order: String,
    /// Pages behind the lists of the account: `/app/account/…/{id}/remove` and so on.
    pub device: String,
    pub device_token: String,
    pub token: String,
    pub token_secret: String,
    pub telegram: String,
    pub telegram_user: i64,
    pub session: String,
}

/// Goes through the pages that make each of these things.
pub async fn owner_of_everything(stack: &Stack, name: &str, telegram_user: i64) -> Owner {
    let person = stack.customer(name).await;
    let mut visitor = stack.visitor();
    visitor.sign_in(&person).await;
    let (key, key_secret) = make_key(&mut visitor, &format!("{name}-only"), "25000").await;
    stack.outside.model.next(Answer::text("Halo"));
    let url = format!("{}/v1/messages", stack.api);
    assert_eq!(call(Method::POST, &url, &key_secret, Some(&question("Halo"))).await.status, 200);
    let user = person.buyer.user.0;
    let request = stack.db.one::<String>(format!("SELECT public_id FROM requests WHERE user_id = {user}")).await;
    visitor.get("/app/money").await;
    let sent = visitor.send("/app/money", &[("amount", "100000"), ("method", "QRIS")]).await;
    let order = sent.leads_to().rsplit('/').next().unwrap().to_owned();
    let device_token = sign_a_program_in(stack, &mut visitor, &format!("{name}-laptop")).await;
    let device = id_behind(&visitor.get("/app/account/devices").await, "a[href$='/remove']", "href");
    let token_secret = make_token(&mut visitor, &format!("{name}-report"), "75.000").await;
    let token = id_behind(&visitor.get("/app/account/tokens").await, "a[href$='/remove']", "href");
    let telegram = link_telegram(stack, &mut visitor, telegram_user, &format!("{name}-in-telegram")).await;
    let session = stack.db.one::<String>(format!("SELECT id FROM sessions WHERE user_id = {user}")).await;
    let held = [&key, &request, &order, &device, &token, &telegram, &session];
    assert!(held.iter().all(|id| id.len() > 8), "{held:?}");
    Owner {
        person,
        visitor,
        key,
        key_secret,
        request,
        order,
        device,
        device_token,
        token,
        token_secret,
        telegram,
        telegram_user,
        session,
    }
}

fn id_behind(page: &Got, selector: &str, attribute: &str) -> String {
    let address = page.attr(selector, attribute).unwrap_or_else(|| panic!("{selector} on {}", page.words()));
    address.rsplit('/').nth(1).unwrap().to_owned()
}

/// Returns the id and the secret of a new key.
pub async fn make_key(visitor: &mut Visitor, name: &str, cap: &str) -> (String, String) {
    visitor.get("/app/keys/new").await;
    let made = visitor.send("/app/keys/new", &[("name", name), ("cap", cap)]).await;
    let page = made.leads_to().split('?').next().unwrap().to_owned();
    let secret = visitor.get(&page).await.text("#secret-text");
    let id = page.rsplit('/').next().unwrap().to_owned();
    assert!(id.parse::<Id<Key>>().is_ok() && secret.starts_with("sk-blc-"));
    (id, secret)
}

/// A personal token with every box ticked and this allowance a month.
pub async fn make_token(visitor: &mut Visitor, name: &str, allowance: &str) -> String {
    visitor.get("/app/account/tokens").await;
    let body = visitor.form("/app/account/tokens", &[("name", name), ("cap", "own"), ("own", allowance)]);
    let token = visitor.post("/app/account/tokens", &(body + "&scopes=keys%3Awrite")).await.text("#token");
    assert!(token.starts_with("blc_pt_"));
    token
}

/// What the command line does with a browser on the same machine. Returns the token of the device.
pub async fn sign_a_program_in(stack: &Stack, visitor: &mut Visitor, name: &str) -> String {
    let code = code_for_a_program(visitor, name).await;
    let told = fetch_token(stack, &code, VERIFIER).await;
    told.json()["access_token"].as_str().unwrap_or_else(|| panic!("{}", told.text)).to_owned()
}

/// The customer presses Allow, and the browser carries the code back to the program.
pub async fn code_for_a_program(visitor: &mut Visitor, name: &str) -> String {
    let address = format!(
        "/authorize?client_id=blance-cli&redirect_uri=http%3A%2F%2F127.0.0.1%3A49152%2Fcallback&code_challenge={CHALLENGE}\
         &code_challenge_method=S256&state=abc&scope=account%3Aread+keys%3Aread+keys%3Awrite&device_name={name}"
    );
    assert_eq!(visitor.get(&address).await.status, 200);
    let got = visitor.send("/authorize", &[("answer", "allow")]).await;
    let back = url::Url::parse(got.leads_to()).unwrap();
    back.query_pairs().find(|(name, _)| name == "code").unwrap().1.into_owned()
}

/// The program exchanges the code for its token. The verifier is what only the right program knows.
pub async fn fetch_token(stack: &Stack, code: &str, verifier: &str) -> Told {
    let form = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs([("grant_type", "authorization_code"), ("client_id", "blance-cli"), ("code", code)])
        .extend_pairs([("redirect_uri", "http://127.0.0.1:49152/callback"), ("code_verifier", verifier)])
        .finish();
    let request = http().post(format!("{}/oauth/token", stack.site));
    let answer = request.header("content-type", "application/x-www-form-urlencoded").body(form).send().await.unwrap();
    Told { status: answer.status().as_u16(), text: answer.text().await.unwrap() }
}

/// The three steps of 30-accounts.md 17. Returns the id of the link.
async fn link_telegram(stack: &Stack, visitor: &mut Visitor, person: i64, name: &str) -> String {
    let hello = json!({"bot": "customer", "username": "sample_bot"});
    assert!(bot(stack, Method::POST, "/internal/telegram/bot", Some(&hello)).await.status < 300);
    visitor.get("/app/account/telegram").await;
    let page = visitor.send("/app/account/telegram", &[("cap", "25000")]).await;
    let code = page.attr(".steps a", "href").unwrap().rsplit('=').next().unwrap().to_owned();
    let claim = json!({"code": code, "telegram_user_id": person, "name": name, "language": "id"});
    let claimed = bot(stack, Method::POST, "/internal/telegram/links", Some(&claim)).await;
    assert_eq!(claimed.status, 200, "{}", claimed.text);
    let allow = visitor.get("/app/account/telegram").await.attr("form[action$='/allow']", "action").unwrap();
    let got = visitor.send(&allow, &[]).await;
    let page = visitor.follow(got).await;
    id_behind(&page, "a[href$='/remove']", "href")
}

/// Asks at the bot's door with the bot's password.
pub async fn bot(stack: &Stack, method: Method, path: &str, body: Option<&Value>) -> Told {
    let [_, _, internal] = stack.listeners(Slot::Blue);
    call(method, &format!("{internal}{path}"), BOT, body).await
}

/// Somebody who runs the service, signed in, with the second factor at hand.
pub struct Desk<'a> {
    pub visitor: Visitor,
    stack: &'a Stack,
    pub secret: String,
}

impl<'a> Desk<'a> {
    pub async fn open(stack: &'a Stack, name: &str, role: &str) -> Self {
        let said = stack.command(Slot::Blue, &["operator", "invite", name, "--role", role]).await.good();
        let link = said.lines().find(|line| line.starts_with("http")).expect("the address of the invitation");
        let mut visitor = stack.ops_visitor();
        let got = visitor.get(link).await;
        visitor.follow(got).await;
        let got = visitor.send("/invite", &[("password", OPERATOR_PASSWORD)]).await;
        let secret = visitor.follow(got).await.text("#secret");
        let page = visitor.send("/setup-2fa", &[("code", &authenticator_code(&secret, stack.now()))]).await;
        assert!(page.status < 400, "{name} sets up the second factor: {}", page.words());
        visitor.get("/").await;
        Self { visitor, stack, secret }
    }

    /// A code that was never used: each works once, so half a minute passes.
    pub async fn code(&self) -> String {
        self.stack.advance(Duration::from_secs(30)).await;
        authenticator_code(&self.secret, self.stack.now())
    }

    /// The form of a page, its review, and the change with a code.
    pub async fn act(&mut self, path: &str, fields: &[(&str, &str)]) -> Got {
        assert_eq!(self.visitor.get(path).await.status, 200, "{path}");
        let action = path.split('?').next().unwrap();
        let once = random_base62(22);
        let review = [fields, &[("go", "review"), ("_once", once.as_str())]].concat();
        let got = self.visitor.send(action, &review).await;
        if got.status == 303 {
            return got;
        }
        let code = self.code().await;
        let sure = [fields, &[("go", "do"), ("_once", once.as_str()), ("code", code.as_str())]].concat();
        self.visitor.send(action, &sure).await
    }

    /// Posts what the form of an owner would send, without asking for the page: as somebody does who knows the names of the
    /// fields.
    pub async fn straight(&mut self, path: &str, fields: &[(&str, &str)]) -> Got {
        let (code, once) = (self.code().await, random_base62(22));
        self.visitor.get("/me").await;
        let token = self.visitor.token();
        let own = [("_csrf", token.as_str()), ("_once", &once), ("go", "do"), ("code", &code)];
        let all = own.into_iter().chain(fields.iter().copied());
        let body = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(all).finish();
        self.visitor.post(path, &body).await
    }
}

/// Every row that belongs to a customer, as text: whoever changes anything changes this.
pub async fn everything_of(stack: &Stack, person: &Person) -> String {
    const TABLES: &[&str] = &[
        "wallets",
        "ledger",
        "api_keys",
        "orders",
        "requests",
        "devices",
        "personal_tokens",
        "telegram_links",
        "sessions",
        "security_events",
    ];
    let user = person.buyer.user;
    let read = move |c: &blance_store::Conn| {
        let mut out = String::new();
        for table in TABLES {
            let mut statement = c.prepare(&format!("SELECT * FROM {table} WHERE user_id = ?1 ORDER BY rowid"))?;
            // When the service last looked at something is no change of it.
            let is_a_look = |name: &str| {
                ["checked_at", "checks", "provider_state", "updated_at", "last_seen_at", "last_used_at"].contains(&name)
            };
            let columns: Vec<usize> =
                statement.column_names().enumerate().filter(|(_, name)| !is_a_look(name)).map(|(at, _)| at).collect();
            let names: Vec<String> = statement.column_names().map(str::to_owned).collect();
            let mut rows = statement.query((user,))?;
            while let Some(row) = rows.next()? {
                for column in &columns {
                    out.push_str(&format!("{}={:?} ", names[*column], row.get_ref(*column)?));
                }
                out.push_str(table);
                out.push('\n');
            }
        }
        Ok(out)
    };
    stack.db.read(read).await
}

/// Sends these bytes to a listener of the server, as the edge or a neighbour could, and reads what comes back until the
/// connection ends or nothing more comes.
pub async fn raw(url: &str, bytes: impl AsRef<[u8]>) -> String {
    let mut stream = TcpStream::connect(url.trim_start_matches("http://")).await.unwrap();
    // A server that has refused already may have closed.
    let _ = stream.write_all(bytes.as_ref()).await;
    let (mut out, mut piece) = (Vec::new(), [0; 4096]);
    while let Ok(Ok(count @ 1..)) = tokio::time::timeout(Duration::from_secs(3), stream.read(&mut piece)).await {
        out.extend_from_slice(&piece[..count]);
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The statuses of all answers in what [`raw`] has read.
pub fn statuses(said: &str) -> Vec<u16> {
    let after = said.split("HTTP/1.1 ").skip(1);
    after.filter_map(|rest| rest.get(..3)?.parse().ok()).collect()
}

/// Reads a file of the folder in which the whole service lives.
pub fn bytes_of(folder: &Path, name: &str) -> Vec<u8> {
    std::fs::read(folder.join(name)).unwrap_or_default()
}

/// An id of the right form that is not needed anywhere.
pub fn nobody() -> String {
    Id::<Tok>::random().to_string()
}

/// The first line in which two of these texts differ, only what differs in it.
#[track_caller]
pub fn is_unchanged(before: &str, after: &str) {
    let lines = before.lines().zip(after.lines()).find(|(before, after)| before != after);
    if let Some((before, after)) = lines {
        let old: Vec<&str> = before.split(' ').collect();
        let new: Vec<&str> = after.split(' ').filter(|word| !old.contains(word)).collect();
        panic!("a row has changed: {new:?} in {after}");
    }
    assert_eq!(before.lines().count(), after.lines().count(), "rows came or went");
}
