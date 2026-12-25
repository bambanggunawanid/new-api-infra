//! A service with six models, two ways to pay and an operator who has filled in everything, behind the real router.

use std::sync::Arc;

use axum::Router;
use axum::http::HeaderMap;
use blance_accounts::{Accounts, Visit};
use blance_common::{Country, Env, Network, Origin, Stop};
use blance_money::Rates;
use blance_pay::Pay;
use blance_site::{Config, Deps, Door, STATIC, Seen, Site, asset_routes, routes, with_error_pages};
use blance_store::settings;
use blance_testkit::{TestDb, serve};
use blance_ui::{Assets, Source};
use futures_util::future::BoxFuture;
use serde_json::{Value, json};

pub const MODELS: [(&str, &str, usize, i64, i64, i64); 7] = [
    ("claude-sonnet-5-6", "Anthropic", 0, 48_900, 244_500, 4_890),
    ("claude-haiku-5-5", "Anthropic", 0, 16_300, 81_500, 1_630),
    ("claude-opus-5-6", "Anthropic", 0, 81_500, 407_500, 8_150),
    ("gpt-5-mini", "OpenAI", 1, 2_445, 9_780, 245),
    ("text-embedding-4", "OpenAI", 1, 326, 0, 0),
    ("gemini-2.5-flash", "Google", 2, 4_890, 40_750, 489),
    ("deepseek-chat", "DeepSeek", 3, 4_401, 17_930, 440),
];

/// Somebody with any session cookie is this visitor.
#[derive(Clone, Default)]
pub struct TestDoor {
    pub visit: Option<Visit>,
    pub closed: bool,
}

impl Door for TestDoor {
    fn visit<'a>(&'a self, _: &'a HeaderMap, _: &'a Network) -> BoxFuture<'a, Seen> {
        Box::pin(async { Seen { visit: self.visit.clone(), set_cookies: Vec::new() } })
    }

    fn takes_new_accounts(&self) -> BoxFuture<'_, bool> {
        Box::pin(async { !self.closed })
    }
}

/// How a test wants its service.
#[derive(Clone)]
pub struct Plan {
    pub models: bool,
    pub bank: bool,
    pub crypto: bool,
    /// The country of every visitor.
    pub country: Option<&'static str>,
    pub signed_in: bool,
    pub closed: bool,
    pub operator: bool,
    /// The Telegram bot answers questions with a model.
    pub bot_chat: bool,
    pub site: &'static str,
    /// The account of the designs with all its days, and its models. It takes two seconds.
    pub sample: bool,
    /// The real accounts at the door, without mail.
    pub accounts: bool,
    /// Where the downloads lie, and the key that signed them.
    pub downloads: Option<(String, String)>,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            models: true,
            bank: true,
            crypto: false,
            country: Some("ID"),
            signed_in: false,
            closed: false,
            operator: true,
            bot_chat: false,
            site: "http://localhost:4000",
            sample: false,
            accounts: false,
            downloads: None,
        }
    }
}

pub struct Service {
    pub db: TestDb,
    pub site: Arc<Site>,
    pub router: Router,
}

impl Plan {
    fn accounts(&self, db: &TestDb) -> Arc<dyn Door> {
        let site = Origin::parse(self.site).unwrap();
        Accounts::new(db.store.clone(), blance_accounts::Config::new(site.clone(), site.clone(), site))
    }

    pub async fn open(self) -> Service {
        self.open_on(TestDb::new()).await
    }

    /// The same on a database that another server has used.
    pub async fn open_on(self, db: TestDb) -> Service {
        let mut words =
            vec![("brand.support_email", json!("support@blance.example")), ("telegram.cap_idr", json!(25_000))];
        if self.operator {
            words.extend([
                ("operator.company", json!("PT Contoh Blance")),
                ("operator.address", json!("Jalan Contoh 1, Jakarta")),
                ("operator.registration", json!("NIB 0000000000000")),
                ("operator.privacy_contact", json!("privacy@blance.example")),
            ]);
        }
        for (key, value) in words {
            set(&db, key, value).await;
        }
        if self.sample {
            db.sample().await;
        } else if self.models {
            models(&db).await;
        }
        let visit = if self.signed_in {
            let user = if self.sample {
                db.one("SELECT id FROM users WHERE username = 'rina'").await
            } else {
                db.customer("rina").await.user
            };
            let customer = db.customer_now(user).await;
            Some(blance_accounts::test_support::visit(customer, db.store.now(), Network::local()))
        } else {
            None
        };
        let mut env = vec![("SITE_URL", self.site)];
        if self.bank {
            env.extend([
                ("PAY_PROVIDER", "tripay"),
                ("TRIPAY_MODE", "sandbox"),
                ("TRIPAY_MERCHANT_CODE", "T1"),
                ("TRIPAY_API_KEY", "a"),
                ("TRIPAY_PRIVATE_KEY", "p"),
            ]);
        }
        if self.crypto {
            env.extend([("CRYPTO_ENABLED", "true"), ("OXAPAY_MODE", "sandbox"), ("OXAPAY_MERCHANT_KEY", "sandbox")]);
        }
        let door: Arc<dyn Door> = Arc::new(TestDoor { visit, closed: self.closed });
        let door = if self.accounts { self.accounts(&db) } else { door };
        let config = blance_pay::Config::from_env(&Env::from_pairs(env)).unwrap_or_else(|p| panic!("{p:?}"));
        let pay = Pay::new(blance_pay::Deps { store: db.store.clone(), config, stop: Stop::new() }).unwrap();
        let mut config = Config::new(
            Origin::parse(self.site).unwrap(),
            Origin::parse(&self.site.replace("://", "://api.")).unwrap(),
        );
        config.bot_chat = self.bot_chat;
        config.release_key = None;
        if let Some((folder, key)) = self.downloads {
            config.downloads = Some(folder.parse().unwrap());
            config.release_key = Some(key);
        }
        let assets = Arc::new(Assets::new(STATIC, Source::Disk));
        let site = Site::new(Deps { store: db.store.clone(), pay, door, assets: Arc::clone(&assets), config });
        let network = Network { country: self.country.and_then(Country::parse), ..Network::local() };
        let router = with_error_pages(routes(Arc::clone(&site)).merge(asset_routes(assets)), Arc::clone(&site));
        let router = router.layer(axum::Extension(network));
        Service { db, site, router }
    }
}

pub async fn set(db: &TestDb, key: &'static str, value: Value) {
    db.write(move |tx| {
        settings::set(tx, key, &value, "operator:test").map_err(|e| blance_store::StoreError::Unreadable(e.to_string()))
    })
    .await;
}

async fn models(db: &TestDb) {
    let mut providers = Vec::new();
    for (name, wire) in
        [("Anthropic", "anthropic"), ("OpenAI", "openai"), ("Google", "openai"), ("DeepSeek", "anthropic")]
    {
        providers.push(db.provider_with(name, |new| (new.wire, new.preset) = (wire, name.to_lowercase())).await);
    }
    for (slug, maker, from, input, output, read) in MODELS {
        db.model_with(slug, providers[from], |new| {
            new.maker = maker.to_owned();
            new.embedding = output == 0;
            new.rates = Rates { input, output, write_5m: input * 5 / 4 + 1, write_1h: input * 2, read };
        })
        .await;
    }
}

/// An answer, read to its end.
pub struct Answer {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Answer {
    pub fn text(&self) -> String {
        String::from_utf8(self.body.clone()).unwrap()
    }

    pub fn header(&self, name: &str) -> &str {
        self.headers.get(name).map_or("", |value| value.to_str().unwrap())
    }
}

impl Service {
    pub async fn get(&self, path: &str) -> Answer {
        self.ask("GET", path, &[]).await
    }

    pub async fn ask(&self, method: &str, path: &str, headers: &[(&str, &str)]) -> Answer {
        use http_body_util::BodyExt as _;
        use tower::ServiceExt as _;
        let mut request = axum::http::Request::builder().method(method).uri(path);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let request = request.body(axum::body::Body::empty()).unwrap();
        let response = self.router.clone().oneshot(request).await.unwrap();
        let (parts, body) = response.into_parts();
        let body = body.collect().await.unwrap().to_bytes().to_vec();
        Answer { status: parts.status.as_u16(), headers: parts.headers, body }
    }

    /// The same on a port, for a browser.
    pub async fn on_a_port(&self) -> blance_testkit::Server {
        serve(self.router.clone()).await
    }
}

/// A folder with a release of version 1.4.0, signed with a new key: its server, its address and the key.
pub async fn downloads(version: &str) -> (blance_testkit::Server, String, String) {
    downloads_signed_by(version, &minisign::KeyPair::generate_unencrypted_keypair().unwrap()).await
}

pub async fn downloads_signed_by(version: &str, pair: &minisign::KeyPair) -> (blance_testkit::Server, String, String) {
    let (list, signature) = signed(version, pair);
    let router = Router::new()
        .route("/files/stable.json", axum::routing::get(move || async move { list }))
        .route("/files/stable.json.minisig", axum::routing::get(move || async move { signature }));
    let server = serve(router).await;
    let folder = format!("{}/files", server.url());
    (server, folder, pair.pk.to_base64())
}

/// The list of a release and its signature.
pub fn signed(version: &str, pair: &minisign::KeyPair) -> (String, String) {
    let file = |program: &str, system: &str, processor: &str, kind: &str, size: u64, signed: bool| {
        let brand = if program == "cli" { "blance" } else { "blance-desktop" };
        json!({"name": format!("{brand}-{version}-{system}-{processor}.{kind}"), "program": program, "system": system,
               "processor": processor, "kind": kind, "sha256": format!("{size:064x}"), "size": size, "signed": signed})
    };
    let files = [
        file("cli", "linux", "x86_64", "tar.gz", 6_812_004, true),
        file("cli", "linux", "aarch64", "tar.gz", 6_403_118, true),
        file("cli", "linux", "x86_64", "deb", 6_901_220, true),
        file("cli", "macos", "universal", "tar.gz", 12_340_771, true),
        file("cli", "windows", "x86_64", "zip", 6_120_334, false),
        file("desktop", "linux", "x86_64", "deb", 21_840_110, true),
        file("desktop", "macos", "universal", "dmg", 38_410_226, true),
        file("desktop", "windows", "x86_64", "exe", 22_006_781, false),
    ];
    let list = json!({"version": version, "at": "2026-12-20T04:00:00Z", "base": format!("https://dl.blance.example/v{version}"), "files": files});
    let list = list.to_string();
    let signature = minisign::sign(None, &pair.sk, list.as_bytes(), None, None).unwrap();
    (list, signature.into_string())
}
