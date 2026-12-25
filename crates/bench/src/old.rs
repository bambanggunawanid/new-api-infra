//! The old gateway: its program, taken out of its image and started here, so that both run under the same conditions.
//!
//! It is set up as it was sold. Every key has a cap, which the billing service in front of it demanded when a key was made;
//! that service is not in the way of model requests. Credit stays below the ten dollars from which on this gateway trusts a
//! customer and holds nothing.

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use blance_testkit::TestCa;
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::customers::Door;
use crate::process::Process;

const PASSWORD: &str = "Bench-Only-Pw-2026";
/// A model that it knows, with a price.
const MODEL: &str = "claude-3-haiku-20240307";
/// Eight dollars, in its unit.
const CREDIT: u64 = 4_000_000;

/// A database with everything in it, from which every run gets a fresh copy.
pub struct Prepared {
    folder: TempDir,
    keys: Vec<String>,
}

pub struct Old {
    child: Child,
    folder: TempDir,
    pub door: Door,
    /// From the start of the program to the first good answer.
    pub start: Duration,
    http: reqwest::Client,
}

impl Drop for Old {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn client() -> reqwest::Client {
    reqwest::Client::builder().tls_certs_only([]).no_proxy().timeout(Duration::from_secs(30)).build().unwrap()
}

/// Somebody who is signed in.
struct Signed<'a> {
    old: &'a Old,
    token: String,
    user: u64,
}

impl Old {
    /// Starts it on this folder and waits until it answers.
    async fn start(folder: TempDir, keys: Vec<String>) -> anyhow::Result<Self> {
        let program = std::env::var("OLD_GATEWAY").context("OLD_GATEWAY does not say where the old gateway is")?;
        let port = std::net::TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port();
        let began = Instant::now();
        let mut command = Command::new(program);
        command.arg("--log-dir").arg("./logs").current_dir(folder.path());
        command.env_clear().env("PATH", std::env::var_os("PATH").unwrap_or_default());
        // As in the compose file; its limits per address are off, because here everybody has the same one.
        for (name, value) in [
            ("PORT", port.to_string().as_str()),
            ("SESSION_SECRET", "only-for-this-measurement-0123456789"),
            ("TZ", "Asia/Jakarta"),
            ("ERROR_LOG_ENABLED", "true"),
            ("GLOBAL_API_RATE_LIMIT_ENABLE", "false"),
            ("GLOBAL_WEB_RATE_LIMIT_ENABLE", "false"),
            ("CRITICAL_RATE_LIMIT_ENABLE", "false"),
        ] {
            command.env(name, value);
        }
        // A model maker with TLS shows a certificate of this measurement.
        std::fs::write(folder.path().join("ca.pem"), TestCa::shared().pem())?;
        command.env("SSL_CERT_FILE", folder.path().join("ca.pem"));
        let log = std::fs::File::create(folder.path().join("out.log"))?;
        let child = command.stdout(log.try_clone()?).stderr(log).stdin(Stdio::null()).spawn()?;
        let process = Process(child.id());
        let api = format!("http://127.0.0.1:{port}");
        let door = Door { name: "old", api, model: MODEL.to_owned(), keys, process };
        let mut old = Self { child, folder, door, start: Duration::ZERO, http: client() };
        let is_new = old.door.keys.is_empty();
        let path = if is_new { "/api/setup" } else { "/v1/models" };
        let key = old.door.keys.first().cloned().unwrap_or_default();
        loop {
            let answer = old.http.get(format!("{}{path}", old.door.api)).bearer_auth(&key).send().await;
            if answer.is_ok_and(|answer| answer.status() == 200) {
                old.start = began.elapsed();
                return Ok(old);
            }
            if began.elapsed() > Duration::from_secs(60) || old.child.try_wait()?.is_some() {
                let log = std::fs::read_to_string(old.folder.path().join("out.log")).unwrap_or_default();
                bail!("the old gateway did not start:\n{log}");
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }

    async fn sign_in(&self, name: &str) -> anyhow::Result<Signed<'_>> {
        let mut signed = Signed { old: self, token: String::new(), user: 0 };
        let body = json!({"username": name, "password": PASSWORD});
        let said = signed.call("POST", "/api/user/login", &body).await?;
        said["access_token"].as_str().context("no token")?.clone_into(&mut signed.token);
        signed.user = said["user"]["id"].as_u64().or(said["id"].as_u64()).unwrap_or(1);
        Ok(signed)
    }

    /// How many answers it has charged.
    pub async fn charged(&self) -> anyhow::Result<usize> {
        let said = self.sign_in("root").await?.call("GET", "/api/log/?type=2&p=1&page_size=1", &Value::Null).await?;
        Ok(usize::try_from(said["total"].as_u64().context("no number of rows")?)?)
    }
}

impl Signed<'_> {
    async fn call(&self, method: &str, path: &str, body: &Value) -> anyhow::Result<Value> {
        let method = reqwest::Method::from_bytes(method.as_bytes())?;
        let mut request = self.old.http.request(method, format!("{}{path}", self.old.door.api));
        if !self.token.is_empty() {
            request = request.bearer_auth(&self.token).header("new-api-user", self.user);
        }
        if !body.is_null() {
            request = request.json(body);
        }
        let mut said: Value = request.send().await?.json().await.with_context(|| path.to_owned())?;
        if said["success"] != true {
            bail!("the old gateway refused {path}: {said}");
        }
        Ok(said["data"].take())
    }
}

impl Prepared {
    /// Makes the operator, the model maker and the customers, through its own API.
    pub async fn new(maker: &str, customers: usize) -> anyhow::Result<Self> {
        let mut old = Old::start(tempfile::tempdir()?, Vec::new()).await?;
        let nobody = Signed { old: &old, token: String::new(), user: 0 };
        let setup = json!({"username": "root", "password": PASSWORD, "confirmPassword": PASSWORD});
        nobody.call("POST", "/api/setup", &setup).await?;
        let root = old.sign_in("root").await?;
        let channel = json!({"mode": "single", "channel": {"type": 14, "name": "maker", "key": "sk-maker", "base_url": maker,
            "models": MODEL, "group": "default", "groups": ["default"], "priority": 0, "weight": 0, "auto_ban": 0}});
        root.call("POST", "/api/channel/", &channel).await?;
        // It would refuse requests while the processor of the whole machine is busy, and here others work as well.
        let option = json!({"key": "performance_setting.monitor_enabled", "value": "false"});
        root.call("PUT", "/api/option/", &option).await?;
        for number in 0..customers {
            let name = format!("c{number}");
            let new = json!({"username": name, "display_name": name, "password": PASSWORD, "role": 1});
            // It gives everybody a random word for inviting others, and refuses when somebody has that word already.
            if root.call("POST", "/api/user/", &new).await.is_err() {
                root.call("POST", "/api/user/", &new).await?;
            }
        }
        let mut users = Vec::new();
        for page in 1..=customers / 100 + 1 {
            let said = root.call("GET", &format!("/api/user/?p={page}&page_size=100"), &Value::Null).await?;
            users.extend(said["items"].as_array().context("no customers")?.clone());
        }
        let mut keys = Vec::new();
        for number in 0..customers {
            let name = format!("c{number}");
            let user = users.iter().find(|user| user["username"] == name.as_str()).context("a customer is missing")?;
            let user = user["id"].as_u64().context("no number")?;
            let credit = json!({"id": user, "action": "add_quota", "mode": "add", "value": CREDIT});
            root.call("POST", "/api/user/manage", &credit).await?;
            let own = Signed { user, ..old.sign_in(&name).await? };
            let key =
                json!({"name": "k", "remain_quota": CREDIT, "unlimited_quota": false, "expired_time": -1, "group": ""});
            own.call("POST", "/api/token/", &key).await?;
            let list = own.call("GET", "/api/token/?p=1&size=10", &Value::Null).await?;
            let id = list["items"][0]["id"].as_u64().context("no key")?;
            let shown = own.call("POST", &format!("/api/token/{id}/key"), &Value::Null).await?;
            keys.push(format!("sk-{}", shown["key"].as_str().context("no key")?.trim_start_matches("sk-")));
        }
        // What it keeps in memory it writes every few seconds.
        tokio::time::sleep(Duration::from_secs(1)).await;
        let _ = Command::new("kill").arg(old.child.id().to_string()).status();
        old.child.wait()?;
        let folder = std::mem::replace(&mut old.folder, tempfile::tempdir()?);
        Ok(Self { folder, keys })
    }

    pub async fn start(&self) -> anyhow::Result<Old> {
        let folder = tempfile::tempdir()?;
        for file in std::fs::read_dir(self.folder.path())?.flatten() {
            if file.path().is_file() && file.path().file_name() != Some("out.log".as_ref()) {
                std::fs::copy(file.path(), folder.path().join(file.file_name()))?;
            }
        }
        Old::start(folder, self.keys.clone()).await
    }
}
