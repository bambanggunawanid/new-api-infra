//! Pictures of any page in any state, for looking at it: `BLANCE_SCENES` names a file with a list of scenes, `BLANCE_LOOK`
//! the folder for the pictures. Without them this does nothing.
//!
//! ```json
//! [{"name": "dana", "world": "shop", "path": "/app/money", "w": 390, "dark": true, "do": [["click", ".pay-sum .button"]]}]
//! ```

use std::time::Duration;

use blance_money::Micros;
use blance_shapes::LinkClaim;
use blance_testkit::{Answer, ApiError, Browser, Look, MockModel, authenticator_code};
use serde_json::Value;

use crate::auth::programs::{signed_in, start};
use crate::stage::{Plan, Stage};

const RP: fn(i64) -> Micros = Micros::rupiah;
const LONG: &str = "customer-support-assistant-production-jakarta-west";

async fn world(kind: &str) -> (Stage, &'static str, Option<MockModel>) {
    match kind {
        "sample" => (Stage::with_sample().await, "rina", None),
        "nopay" => (Plan { sample: true, payments: false, ..Plan::default() }.open().await, "rina", None),
        "furnished" => {
            let stage = Stage::with_sample().await;
            let mut agent = stage.agent_of("rina").await;
            signed_in(&stage, &mut agent, "rina-laptop").await;
            signed_in(&stage, &mut agent, LONG).await;
            start(&stage, "ID").await;
            agent.get("/app/account/tokens").await;
            agent.send("/app/account/tokens", &[("name", "monthly report")]).await;
            stage.accounts.remember_bot("example_bot".to_owned()).await.unwrap();
            (stage, "rina", None)
        }
        "large" => {
            let stage = Stage::open().await;
            let large = stage.db.large(20_000).await;
            stage.give_password(large.buyers[0].user).await;
            stage.accept_terms(large.buyers[0].user).await;
            (stage, "niaga", None)
        }
        _ => {
            // new: nothing yet. shop: Rp 500.000 and a key. zero: all spent. nine: the largest numbers and names.
            let stage = Stage::open().await;
            let maker = MockModel::start().await;
            let provider = stage.db.provider("Anthropic", &maker.url(), maker.key()).await;
            stage
                .db
                .model_with("claude-sonnet-5-6", provider, |new| {
                    new.rates = blance_money::Rates {
                        input: 48_900,
                        output: 244_500,
                        write_5m: 61_125,
                        write_1h: 97_800,
                        read: 4_890,
                    };
                })
                .await;
            let name: &'static str = if kind == "nine" { "customer-support-jakarta-west-01" } else { "budi" };
            let budi = stage.customer(name).await;
            if kind == "shop" {
                stage.db.credit(budi.user, RP(500_000)).await;
                stage.db.key(&budi).await;
            }
            if kind == "zero" {
                stage.db.credit(budi.user, RP(20_000)).await;
                stage.db.key(&budi).await;
                stage.db.sql("UPDATE wallets SET balance = 0").await;
            }
            if kind == "nine" {
                stage.db.credit(budi.user, RP(999_999_999)).await;
                for n in 0..3 {
                    stage
                        .db
                        .key_with(&budi, |key| {
                            key.name = format!("{}{n}", &LONG[..49]);
                            key.cap = RP(999_999_999);
                            key.tile = n;
                        })
                        .await;
                }
            }
            (stage, name, Some(maker))
        }
    }
}

#[tokio::test]
async fn shots() {
    let Ok(file) = std::env::var("BLANCE_SCENES") else { return };
    let out = std::env::var("BLANCE_LOOK").unwrap();
    std::fs::create_dir_all(&out).unwrap();
    let scenes: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    let browser = Browser::start().await.expect("a browser");
    let mut now = String::new();
    let mut open: Option<(Stage, &'static str, Option<MockModel>)> = None;
    for scene in scenes {
        let s = |k: &str| scene[k].as_str().unwrap_or_default().to_owned();
        let world_name = s("world");
        if world_name != now || scene["fresh"] == true {
            // The old world goes before the new one comes.
            drop(open.take());
            open = Some(world(&world_name).await);
            now = world_name;
        }
        let (stage, who, maker) = open.as_ref().unwrap();
        let width = u32::try_from(scene["w"].as_u64().unwrap_or(1360)).unwrap();
        let look = Look {
            dark: scene["dark"] == true,
            scripts: scene["js"] != false,
            phone: width < 700,
            ..Look::size(width, if width < 700 { 844 } else { 860 })
        };
        let page = stage.page(&browser, look, Some(who)).await;
        let status = page.goto(&format!("{}{}", stage.url, s("path"))).await;
        for step in scene["do"].as_array().unwrap_or(&Vec::new()) {
            let a = |n: usize| step[n].as_str().unwrap_or_default().to_owned();
            match a(0).as_str() {
                "click" => page.click(&a(1)).await,
                "fill" => page.fill(&a(1), &a(2)).await,
                "choose" => page.choose(&a(1), &a(2)).await,
                "press" => page.press(&a(1)).await,
                "wait" => page.wait_for(&a(1)).await,
                "goto" => {
                    page.goto(&format!("{}{}", stage.url, a(1))).await;
                }
                "run" => println!("{} RUN {}", s("name"), page.run(&a(1)).await),
                "sql" => {
                    stage.db.sql(a(1)).await;
                }
                "credit" => {
                    let row: i64 = stage.db.one(format!("SELECT id FROM users WHERE username = '{who}'")).await;
                    stage.db.credit(blance_common::UserId(row), RP(step[1].as_i64().unwrap())).await;
                }
                "later" => {
                    stage.db.later(Duration::from_secs(step[1].as_u64().unwrap()));
                }
                "sleep" => tokio::time::sleep(Duration::from_millis(step[1].as_u64().unwrap())).await,
                "answer" => {
                    let maker = maker.as_ref().unwrap();
                    match a(1).as_str() {
                        "hang" => maker.always(Answer::hang()),
                        "error" => maker.always(Answer::error(ApiError::new(500, "api_error", "secret words"))),
                        "slow" => maker.always(Answer::long(400).gap(Duration::from_millis(40))),
                        text => maker.always(Answer::text(text)),
                    };
                }
                "paid" => {
                    let url = page.url().await;
                    let id = url.rsplit('/').next().unwrap().to_owned();
                    stage.tripay.pay(&id);
                    stage.tripay.callback(&id).send().await;
                }
                "code" => {
                    let secret = page.text("#secret").await;
                    page.fill("#code", &authenticator_code(&secret, stage.db.store.now())).await;
                }
                "claim" => {
                    let code = page.attribute(".steps a", "href").await.unwrap();
                    let code = code.rsplit('=').next().unwrap().to_owned();
                    let claim = LinkClaim {
                        code,
                        telegram_user_id: 77,
                        name: "Rina".into(),
                        username: Some("rina_k".into()),
                        language: "en".into(),
                    };
                    stage.accounts.claim_telegram(claim).await.unwrap();
                }
                "shot" => {
                    let file = format!("{out}/{}-{}.png", s("name"), a(1));
                    std::fs::write(file, page.screenshot().await).unwrap();
                }
                other => panic!("{other}"),
            }
        }
        page.run("document.fonts.ready.then(() => 1)").await;
        let shot = if scene["view"] == true { page.screenshot().await } else { page.screenshot_whole().await };
        std::fs::write(format!("{out}/{}.png", s("name")), shot).unwrap();
        let url = page.url().await;
        let html = page.html().await;
        std::fs::write(format!("{out}/{}.html", s("name")), html).unwrap();
        let problems: Vec<String> = page.take_problems().await.iter().map(ToString::to_string).collect();
        println!(
            "{} {status} {} sideways={} {problems:?}",
            s("name"),
            url.trim_start_matches(&stage.url),
            page.scrolls_sideways().await
        );
        page.close().await;
    }
}
