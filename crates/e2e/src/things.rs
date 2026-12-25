//! What a customer makes with the pages of the website: keys, tokens, programs that are signed in, a link with Telegram.

use blance_common::{Ms, random_base62};
use blance_testkit::{Mail, authenticator_code, eventually};
use http::Method;
use reqwest::{Client, redirect};
use serde_json::{Value, json};

use crate::caller::PATIENCE;
use crate::stack::BOT_TOKEN;
use crate::visitor::{Got, Visitor};
use crate::{Slot, Stack};

/// The pair of the example in RFC 7636.
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
/// Where the command line would listen. Nobody follows this address.
const BACK: &str = "http://127.0.0.1:49152/callback";

/// An answer of one of the interfaces for programs.
#[derive(Clone, Debug)]
pub struct Door {
    pub status: u16,
    pub text: String,
}

impl Door {
    #[track_caller]
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap_or_else(|error| panic!("{error}: {}", self.text))
    }

    /// Asks with a token or a key.
    pub async fn ask(method: Method, url: &str, bearer: &str, body: Option<&Value>) -> Self {
        let client = Client::builder().tls_certs_only([]).no_proxy().redirect(redirect::Policy::none());
        let mut request = client.build().unwrap().request(method, url).bearer_auth(bearer);
        if let Some(body) = body {
            request = request.header("content-type", "application/json").body(body.to_string());
        }
        let answer = request.send().await.unwrap();
        Self { status: answer.status().as_u16(), text: answer.text().await.unwrap() }
    }
}

/// The id in the address of a thing: `/app/account/devices/<id>/remove`.
fn id_behind(page: &Got, selector: &str) -> String {
    let address = page.attr(selector, "href").unwrap_or_else(|| panic!("{selector} on {}", page.words()));
    address.rsplit('/').nth(1).unwrap().to_owned()
}

impl Visitor {
    /// Fills in the page for a new account. The code comes by mail, and the page for it is next.
    pub async fn ask_for_an_account(&mut self, name: &str, email: &str, password: &str) -> Got {
        self.get("/signup").await;
        let who = [("username", name), ("email", email), ("password", password)];
        let about = [("country", "ID"), ("account_kind", "person"), ("terms", "yes")];
        self.send("/signup", &[&who[..], &about].concat()).await
    }

    /// The id and the secret of a new key.
    pub async fn make_key(&mut self, name: &str, cap: &str) -> (String, String) {
        self.get("/app/keys/new").await;
        let made = self.send("/app/keys/new", &[("name", name), ("cap", cap)]).await;
        let page = made.leads_to().split('?').next().unwrap().to_owned();
        let secret = self.get(&page).await.text("#secret-text");
        assert!(secret.starts_with("sk-blc-"));
        (page.rsplit('/').next().unwrap().to_owned(), secret)
    }

    /// The id and the secret of a personal token with every box ticked and this allowance a month.
    pub async fn make_token(&mut self, name: &str, allowance: &str) -> (String, String) {
        self.get("/app/account/tokens").await;
        let body = self.form("/app/account/tokens", &[("name", name), ("cap", "own"), ("own", allowance)]);
        let token = self.post("/app/account/tokens", &(body + "&scopes=keys%3Awrite")).await.text("#token");
        assert!(token.starts_with("blc_pt_"), "{token}");
        (id_behind(&self.get("/app/account/tokens").await, "a[href$='/remove']"), token)
    }

    /// Sets up the second factor. Returns its secret and the first recovery code.
    pub async fn add_second_factor(&mut self, now: Ms) -> (String, String) {
        self.get("/app/account/2fa").await;
        let got = self.send("/app/account/2fa/start", &[]).await;
        let secret = self.follow(got).await.text("#secret");
        let done = self.send("/app/account/2fa/finish", &[("code", &authenticator_code(&secret, now))]).await;
        (secret, done.text(".recovery li"))
    }

    /// The page that asks whether a program on this computer may come in.
    pub fn page_for_a_program(name: &str) -> String {
        let back: String = url::form_urlencoded::byte_serialize(BACK.as_bytes()).collect();
        format!(
            "/authorize?client_id=blance-cli&redirect_uri={back}&code_challenge={CHALLENGE}&code_challenge_method=S256\
             &state={}&scope=account%3Aread+keys%3Aread+keys%3Awrite&device_name={name}",
            random_base62(16)
        )
    }
}

impl Stack {
    /// What the command line does with a browser on the same machine. Returns the id and the token of the device.
    pub async fn let_a_program_in(&self, visitor: &mut Visitor, name: &str) -> (String, String) {
        assert_eq!(visitor.get(&Visitor::page_for_a_program(name)).await.status, 200);
        let got = visitor.send("/authorize", &[("answer", "allow")]).await;
        let back = url::Url::parse(got.leads_to()).unwrap();
        let code = back.query_pairs().find(|(name, _)| name == "code").unwrap().1.into_owned();
        let form = [("grant_type", "authorization_code"), ("client_id", "blance-cli"), ("code", &code)];
        let form = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(form)
            .extend_pairs([("redirect_uri", BACK), ("code_verifier", VERIFIER)])
            .finish();
        let kind = [("content-type", "application/x-www-form-urlencoded".to_owned())];
        let answer = self.visitor().ask(Method::POST, "/oauth/token", &kind, Some(&form)).await;
        let told: Value = serde_json::from_str(&answer.body).unwrap();
        let token = told["access_token"].as_str().unwrap_or_else(|| panic!("{told}")).to_owned();
        (id_behind(&visitor.get("/app/account/devices").await, "a[href$='/remove']"), token)
    }

    /// The three steps of 30-accounts.md 17, with the test in the place of the bot. Returns the id of the link.
    pub async fn link_telegram(&self, visitor: &mut Visitor, person: i64, name: &str) -> String {
        let hello = json!({"bot": "customer", "username": "sample_bot"});
        assert!(self.as_the_bot(Method::POST, "/internal/telegram/bot", Some(&hello)).await.status < 300);
        visitor.get("/app/account/telegram").await;
        let page = visitor.send("/app/account/telegram", &[("cap", "25000")]).await;
        let code = page.attr(".steps a", "href").unwrap().rsplit('=').next().unwrap().to_owned();
        let claim = json!({"code": code, "telegram_user_id": person, "name": name, "language": "id"});
        let claimed = self.as_the_bot(Method::POST, "/internal/telegram/links", Some(&claim)).await;
        assert_eq!(claimed.status, 200, "{}", claimed.text);
        let allow = visitor.get("/app/account/telegram").await.attr("form[action$='/allow']", "action").unwrap();
        let got = visitor.send(&allow, &[]).await;
        id_behind(&visitor.follow(got).await, "a[href$='/remove']")
    }

    /// Waits until every request has been charged: an answer may be there a moment before its cost is written down.
    pub async fn at_rest(&self) {
        let open = "SELECT (SELECT count(*) FROM requests WHERE state = 'running') + (SELECT coalesce(sum(held), 0) FROM wallets)";
        eventually(PATIENCE, || async { self.db.one::<i64>(open).await == 0 }).await;
    }

    /// The newest link to this page of ours in the mails to an address. Waits until there are this many of them.
    pub async fn link_in_mail(&self, address: &str, page: &str, count: usize) -> String {
        let links = || async {
            let mails = self.outside.mail.mails_to(address);
            let all: Vec<String> = mails.iter().flat_map(Mail::links).filter(|link| link.contains(page)).collect();
            (all.len() >= count).then(|| all.last().unwrap().clone())
        };
        eventually(PATIENCE, links).await
    }

    /// Asks at the bot's door with the bot's password.
    pub async fn as_the_bot(&self, method: Method, path: &str, body: Option<&Value>) -> Door {
        let [_, _, internal] = self.listeners(Slot::Blue);
        Door::ask(method, &format!("{internal}{path}"), BOT_TOKEN, body).await
    }
}
