//! A machine and the world around it.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::routing::post;
use axum::{Json, Router};
use blance_e2e::{PASSWORD, Visitor};
use blance_testkit::{Browser, Look, MockTelegram, MockTripay, Page, Server as StandIn, serve};
use reqwest::{Certificate, Client};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};

use crate::RUNTIME;
use crate::images::Server;
use crate::machine::{Machine, sh};
use crate::seed::{self, Customer};

pub const SITE: &str = "https://shop.test";
pub const API: &str = "https://api.shop.test";
/// The private half of the backup key, where a person puts the USB stick.
pub const KEY: &str = "/opt/key";
/// A second place for backups that is a folder of the machine.
pub const FAR: &str = "[far]\ntype = alias\nremote = /opt/far\n";

type Letters = Arc<Mutex<Vec<String>>>;

pub struct Town {
    // Fields end in this order: the machine first, while everything around it still answers.
    pub machine: Machine,
    pub budi: Customer,
    pub telegram: MockTelegram,
    pub till: MockTripay,
    mail: StandIn,
    /// To whom the mail service was asked to write, each time it was asked.
    pub letters: Letters,
    /// Where the machine is for everybody outside.
    pub at: Ipv4Addr,
}

impl Town {
    /// The machine after `bootstrap.sh`, with the database of a shop that is open. Nothing was deployed yet.
    pub fn new(name: &str, number: u8) -> Self {
        let machine = Machine::new(name, number, Server::Open);
        let letters = Letters::default();
        let (telegram, till, mail) = RUNTIME.block_on(async {
            let kept = letters.clone();
            let take = move |Json(letter): Json<Value>| async move {
                kept.lock().unwrap().push(letter["to"][0].as_str().unwrap_or_default().to_owned());
                "{\"id\":\"1\"}"
            };
            let service = serve(Router::new().route("/emails", post(take))).await;
            (MockTelegram::start().await, MockTripay::start().await, service)
        });
        let (seeded, budi) = RUNTIME.block_on(seed::shop());
        let at = address(&machine);
        let mut town = Self { machine, budi, telegram, till, mail, letters, at };
        town.furnish();
        town.machine.furnish_model(seeded);
        town
    }

    /// Another machine in the same world: the same people and services, its own empty folder and its own signer.
    pub fn beside(old: Self, name: &str, number: u8) -> Self {
        let Self { machine: burnt, budi, telegram, till, mail, letters, .. } = old;
        let machine = Machine::new(name, number, Server::Open);
        let at = address(&machine);
        let mut town = Self { machine, budi, telegram, till, mail, letters, at };
        town.furnish();
        // The second place is somebody else's computer. The paper is in a drawer.
        let (from, to) = (&burnt.name, &town.machine.name);
        let copy = format!("docker exec {from} tar -C /opt -c far key | docker exec -i {to} tar -C /opt -x");
        sh("sh", &["-c", &copy]);
        let public = burnt.run("sed -n 's/^BACKUP_AGE_RECIPIENT=//p' /opt/blance/.env").good().text;
        town.machine.set("BACKUP_AGE_RECIPIENT", &public);
        town.machine.model_maker();
        town.machine.key.clone_from(&burnt.key);
        town
    }

    fn furnish(&mut self) {
        let (telegram, mail) = (self.offer(self.telegram.server().port()), self.offer(self.mail.port()));
        let till = self.till.base_url();
        let (_, path) = till.split_once("://").unwrap().1.split_once('/').unwrap_or_default();
        let port = till.split(':').nth(2).unwrap().split('/').next().unwrap().parse().unwrap();
        let till = format!("{}/{path}", self.offer(port));
        let text = |text: &str| text.to_owned();
        self.machine.hidden = vec![
            ("MAIL_MODE", text("http")),
            ("MAIL_FROM", text("Shop <no-reply@shop.test>")),
            ("MAIL_HTTP_URL", format!("{mail}/emails")),
            ("MAIL_HTTP_TOKEN", text("a-token-for-the-mail-service")),
            ("TEST_BASE_URLS", json!({ "telegram": telegram }).to_string()),
            ("PAY_PROVIDER", text("tripay")),
            ("TRIPAY_MODE", text("sandbox")),
            ("TRIPAY_MERCHANT_CODE", self.till.merchant_code().to_owned()),
            ("TRIPAY_API_KEY", self.till.api_key().to_owned()),
            ("TRIPAY_PRIVATE_KEY", self.till.private_key().to_owned()),
            ("PAY_TEST_BASE_URLS", json!({ "tripay": till.trim_end_matches('/') }).to_string()),
        ];
        self.machine.set("TG_BOT_TOKEN", self.telegram.token());
        self.machine.set("BOT_SERVICE_TOKEN", "a-password-for-the-bot-of-these-tests");
        // Backups go to a second place, too, and somebody has the paper with the key.
        self.machine.set("BACKUP_RCLONE_REMOTE", "far:blance");
        self.machine.write("/opt/blance/rclone/rclone.conf", FAR.as_bytes());
        self.machine.run("mkdir -p /opt/far").good();
        self.machine.write(KEY, self.machine.private.as_bytes());
    }

    /// Makes a stand-in of this process reachable from the machine, and from nowhere else. Returns its address there.
    fn offer(&self, port: u16) -> String {
        let [a, b, c, _] = self.at.octets();
        let gate = Ipv4Addr::new(a, b, c, 1);
        let listener = RUNTIME.block_on(TcpListener::bind((gate, 0))).unwrap();
        let at = listener.local_addr().unwrap();
        RUNTIME.spawn(async move {
            loop {
                let Ok((mut outside, _)) = listener.accept().await else { continue };
                tokio::spawn(async move {
                    if let Ok(mut inside) = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await {
                        let _ = tokio::io::copy_bidirectional(&mut outside, &mut inside).await;
                    }
                });
            }
        });
        format!("http://{at}")
    }

    /// After a first deploy: the public end of the tunnel is at port 443 of the machine. Cloudflare has it elsewhere.
    pub fn open_the_street(&self) {
        let find = "docker inspect --format '{{.NetworkSettings.Networks.blance_tunnel_egress.IPAddress}}' blance-cloudflared-1";
        let tunnel = self.machine.run(find).good().text;
        self.machine.run("systemctl stop street 2>/dev/null; systemctl reset-failed street 2>/dev/null");
        let unit = "systemd-run --unit=street --property=Restart=always /usr/local/sbin/model-maker";
        self.machine.run(&format!("{unit} pass 0.0.0.0:443 {tunnel}:443")).good();
        self.machine.until("the street", 60, || self.wait(TcpStream::connect((self.at, 443))).is_ok());
    }

    /// Closes it again: nothing of ours listens there, and `verify` would say so.
    pub fn close_the_street(&self) {
        self.machine.run("systemctl stop street").good();
    }

    #[expect(clippy::unused_self, reason = "short to call")]
    pub fn wait<F: Future>(&self, what: F) -> F::Output {
        RUNTIME.block_on(what)
    }

    /// A client that finds the website and the API at the machine, and believes its certificate.
    pub fn client(&self) -> Client {
        let authority = std::fs::read(self.machine.images.certificates.join("ca.pem")).unwrap();
        let at = SocketAddr::from((self.at, 443));
        Client::builder()
            .no_proxy()
            .tls_certs_only([Certificate::from_pem(&authority).unwrap()])
            .resolve("shop.test", at)
            .resolve("api.shop.test", at)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(60))
            .build()
            .unwrap()
    }

    /// Somebody at this address, as Cloudflare tells it.
    pub fn visitor(&self, ip: &str) -> Visitor {
        let mut visitor = Visitor::with(self.client(), SITE);
        visitor.headers.extend([("cf-connecting-ip", ip.to_owned()), ("cf-ipcountry", "ID".to_owned())]);
        visitor
    }

    /// A browser that finds the website at the machine.
    pub fn browser(&self) -> Browser {
        let rules = format!(
            "--host-resolver-rules=MAP *.shop.test {0} , MAP shop.test {0} , MAP * ~NOTFOUND , EXCLUDE {0}",
            self.at
        );
        self.wait(Browser::start_with(&[&rules, "--ignore-certificate-errors"])).expect("a browser")
    }

    /// Budi has just signed in with the page for it, and Home is open. He has asked something before.
    pub async fn window(&self, browser: &Browser) -> Page {
        let page = browser.page(Look::desktop()).await;
        page.goto(&format!("{SITE}/login")).await;
        page.fill("input[name=login]", &self.budi.person.name).await;
        page.fill("input[name=password]", PASSWORD).await;
        page.click("form[action='/login'] button:not([type=button])").await;
        page.wait_for_url("/app").await;
        assert_eq!(page.goto(&format!("{SITE}/app")).await, 200);
        page.wait_for("#finished li").await;
        page
    }

    /// Something that listens outside of the machine: the address of the mail service.
    pub fn outside(&self) -> String {
        let url = &self.machine.hidden.iter().find(|(name, _)| *name == "MAIL_HTTP_URL").unwrap().1;
        url.trim_start_matches("http://").trim_end_matches("/emails").to_owned()
    }

    /// The database of the machine, read only.
    pub fn one(&self, sql: &str) -> String {
        self.machine.run(&format!("sqlite3 'file:/opt/blance/data/blance.db?mode=ro' \"{sql}\"")).good().text
    }
}

fn address(machine: &Machine) -> Ipv4Addr {
    let at = "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}";
    sh("docker", &["inspect", "--format", at, &machine.name]).parse().unwrap()
}

/// One question of Budi to the model.
pub fn question() -> Value {
    json!({ "model": "small-1", "max_tokens": 1000, "messages": [{ "role": "user", "content": "1" }] })
}

/// Asks it. The number of the request, or what went wrong.
pub async fn ask(client: &Client, key: &str) -> Result<String, String> {
    let asked = client
        .post(format!("{API}/v1/messages"))
        .header("x-api-key", key)
        .header("anthropic-version", "2023-06-01")
        .header("cf-connecting-ip", "198.51.100.30")
        .header("cf-ipcountry", "ID")
        .json(&question());
    let answer = asked.send().await.map_err(|error| format!("{error:?}"))?;
    let status = answer.status();
    let id = answer.headers().get("request-id").and_then(|id| id.to_str().ok()).unwrap_or_default().to_owned();
    let text = answer.text().await.map_err(|error| format!("{error:?}"))?;
    if status.is_success() && text.contains("a word") { Ok(id) } else { Err(format!("{status} {text}")) }
}
