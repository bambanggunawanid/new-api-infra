//! A walk through the console as a file says it, with pictures: for looking at one scene again and again while it changes.
//!
//! ```text
//! WALK=<file> LOOK=<folder> SCENE=busy|sample|empty|large cargo nextest run -p blance-ops walk::
//!
//! look 390 dark        a new window: width, dark, noscript
//! as budi              staff instead of the owner
//! sql UPDATE …         changes the database
//! let id SELECT …      keeps a value for ${id}
//! act /path a=b&c=d    does an action as the owner
//! goto /path           shot name   view name   fill css = text   code   click css   press key   wait css   text css
//! ```

use blance_accounts::Role;
use blance_testkit::{Browser, Look, TestDb};

use crate::console::{Console, Setup};
use crate::look::{busy, sign_in};

fn size(words: &[&str]) -> Look {
    let width: u32 = words[0].parse().unwrap();
    let look = if width < 500 { Look { width, ..Look::phone() } } else { Look::size(width, 900) };
    let look = if words.contains(&"dark") { look.dark() } else { look };
    let look = if words.contains(&"noscript") { look.without_script() } else { look };
    look.less_motion()
}

async fn scene() -> Console {
    let db = TestDb::new();
    match std::env::var("SCENE").as_deref() {
        Ok("empty") => {}
        Ok("sample") => drop(db.sample().await),
        Ok("large") => drop(db.large(6_000).await),
        _ => return busy().await.0,
    }
    Console::on(db, Setup::default()).await
}

#[tokio::test]
async fn a_walk_as_a_file_says_it() {
    let Ok(file) = std::env::var("WALK") else { return };
    let folder = std::path::PathBuf::from(std::env::var("LOOK").unwrap());
    std::fs::create_dir_all(&folder).unwrap();
    let console = scene().await;
    let ayu = console.person("ayu", Role::Owner).await;
    let budi = console.person("budi", Role::Staff).await;
    let browser = Browser::start().await.unwrap();
    let (mut shape, mut who) = (size(&["390"]), &ayu);
    let mut page = browser.page(shape.clone()).await;
    sign_in(&page, who).await;
    let mut values: Vec<(String, String)> = Vec::new();
    for line in std::fs::read_to_string(file).unwrap().lines().map(str::trim).filter(|l| !l.is_empty()) {
        let line = values.iter().fold(line.to_owned(), |line, (k, v)| line.replace(&format!("${{{k}}}"), v));
        let (verb, rest) = line.split_once(' ').unwrap_or((&line, ""));
        match verb {
            "look" | "as" => {
                if verb == "look" {
                    shape = size(&rest.split(' ').collect::<Vec<_>>());
                } else {
                    who = if rest == "budi" { &budi } else { &ayu };
                }
                page.close().await;
                page = browser.page(shape.clone()).await;
                sign_in(&page, who).await;
            }
            "sql" => drop(console.db.sql(rest.to_owned()).await),
            "let" => {
                let (name, sql) = rest.split_once(' ').unwrap();
                values.push((name.to_owned(), console.db.one(sql.to_owned()).await));
            }
            "act" => {
                let (path, fields) = rest.split_once(' ').unwrap_or((rest, ""));
                let fields: Vec<_> = fields.split('&').filter_map(|field| field.split_once('=')).collect();
                println!("act {path}: {}", ayu.act(path, &fields).await);
            }
            "goto" => {
                page.look(&shape).await;
                let status = page.goto(&format!("{}{rest}", console.url)).await;
                let size = "[innerWidth, document.documentElement.scrollHeight].join(' ')";
                println!("goto {rest} {status} {}", page.run(size).await);
                page.take_problems().await;
            }
            "shot" => {
                std::fs::write(folder.join(format!("{rest}.png")), page.screenshot_whole().await).unwrap();
                page.look(&shape).await;
            }
            "view" => std::fs::write(folder.join(format!("{rest}.png")), page.screenshot().await).unwrap(),
            "fill" => {
                let (css, text) = rest.split_once(" = ").unwrap();
                page.fill(css, text).await;
            }
            "code" => page.fill("#code", &who.code()).await,
            "click" => page.click(rest).await,
            "press" => page.press(rest).await,
            "wait" => page.wait_for(rest).await,
            "text" => println!("{rest}: {}", page.text(rest).await),
            "run" => println!("{}", page.run(rest).await),
            other => panic!("{other}"),
        }
    }
}
