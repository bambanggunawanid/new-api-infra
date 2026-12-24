//! The budgets of 51-design.md: what a browser loads for Home, as it travels.

use std::io::Write as _;

use blance_e2e::Stack;
use scraper::{Html, Selector};

fn packed(bytes: &[u8]) -> usize {
    let mut packer = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    packer.write_all(bytes).unwrap();
    packer.finish().unwrap().len()
}

/// The addresses in an attribute of everything that matches.
fn links(page: &str, selector: &str, name: &str) -> Vec<String> {
    let page = Html::parse_document(page);
    page.select(&Selector::parse(selector).unwrap()).filter_map(|e| e.attr(name)).map(str::to_owned).collect()
}

async fn file(path: &str) -> Vec<u8> {
    let client = reqwest::Client::builder().tls_certs_only([]).no_proxy().build().unwrap();
    client.get(path).send().await.unwrap().error_for_status().unwrap().bytes().await.unwrap().to_vec()
}

#[tokio::test]
async fn e33_home_stays_within_its_budgets() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let model = &stack.model.as_ref().unwrap().1;
    for name in ["production", "staging", "batch", "mobile", "my-app", "analytics"] {
        let key = stack.db.key_with(&rina.buyer, |new| new.name = name.to_owned()).await;
        stack.db.request(&key, model, 3_000).await;
    }
    let mut visitor = stack.visitor();
    visitor.sign_in(&rina).await;
    let home = visitor.get("/app").await;
    assert_eq!((home.status, home.count(".tile-floor") > 0), (200, true));
    let mut styles = String::new();
    let mut weight = packed(home.body.as_bytes());
    for link in links(&home.body, "link[rel=stylesheet]", "href") {
        let bytes = file(&format!("{}{link}", stack.site)).await;
        weight += packed(&bytes);
        styles += std::str::from_utf8(&bytes).unwrap();
    }
    assert!(!styles.is_empty());
    let mut scripts = 0;
    for link in links(&home.body, "script[src]", "src") {
        scripts += packed(&file(&format!("{}{link}", stack.site)).await);
    }
    let mut fonts = 0;
    for part in styles.split("url(").skip(1) {
        let link = part.split(')').next().unwrap().trim_matches(['"', '\'']);
        if link.ends_with(".woff2") {
            fonts += file(&format!("{}{link}", stack.site)).await.len();
        }
    }
    println!("page and styles {weight}, scripts {scripts}, fonts {fonts} bytes");
    assert!(weight < 15_000, "page and styles are {weight} bytes");
    assert!((1..5_000).contains(&scripts), "scripts are {scripts} bytes");
    assert!((1..60_000).contains(&fonts), "fonts are {fonts} bytes");
}
