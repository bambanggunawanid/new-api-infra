//! What holds for every address of this door.

use std::path::Path;

use blance_accounts::Role;
use blance_testkit::plain_client;

use crate::console::Console;

/// Every address of the console, read from its source: `(path, takes a POST)`.
pub fn addresses() -> Vec<(String, bool)> {
    fn files(folder: &Path, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(folder).unwrap().flatten() {
            if entry.path().is_dir() {
                files(&entry.path(), out);
            } else {
                out.push(std::fs::read_to_string(entry.path()).unwrap());
            }
        }
    }
    let mut texts = Vec::new();
    files(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut texts);
    let mut out = Vec::new();
    for text in texts {
        for part in text.split(".route(\"").skip(1) {
            let (path, rest) = part.split_once('"').unwrap();
            let line = rest.lines().next().unwrap();
            out.push((path.to_owned(), line.contains("post(")));
        }
    }
    out.sort();
    out
}

/// The address with something in the place of every `{name}`.
fn filled(path: &str) -> String {
    path.split('/').map(|part| if part.starts_with('{') { "1" } else { part }).collect::<Vec<_>>().join("/")
}

#[tokio::test]
async fn only_our_proxy_and_our_host_get_an_answer() {
    let console = Console::open().await;
    let bare = plain_client().get(format!("{}/login", console.url)).header("x-test-bare", "1").send().await.unwrap();
    assert_eq!(bare.status(), 403);
    for host in ["example.com", "127.0.0.1", "evil.test:80"] {
        let answer = plain_client().get(format!("{}/login", console.url)).header("host", host).send().await.unwrap();
        assert_eq!(answer.status(), 421, "{host}");
    }
}

#[tokio::test]
async fn without_a_session_every_page_leads_to_the_sign_in() {
    let console = Console::open().await;
    let stranger = console.stranger();
    let all = addresses();
    assert!(all.len() > 80, "{}", all.len());
    let open =
        ["/login", "/login/code", "/invite", "/setup-2fa", "/favicon.svg", "/apple-touch-icon.png", "/assets/{file}"];
    for (path, takes_post) in all.iter().filter(|(path, _)| !open.contains(&path.as_str())) {
        let path = filled(path);
        let answer = stranger.get(&path).await;
        assert_eq!(answer.status, 303, "{path}");
        assert!(answer.to.unwrap().starts_with("/login"), "{path}");
        if *takes_post {
            let answer = stranger.post_bare(&path, &[("go", "do")]).await;
            assert_eq!((answer.status, answer.to.as_deref()), (303, Some("/login")), "{path}");
        }
    }
    assert_eq!(stranger.get("/log?days=7&q=budi").await.to.unwrap(), "/login?next=%2Flog%3Fdays%3D7%26q%3Dbudi");
}

/// 35-security.md 6: every POST needs our own page as its source and the token of this session.
#[tokio::test]
async fn no_form_passes_without_its_token_or_from_another_website() {
    let console = Console::open().await;
    let (ayu, budi) = (console.owner().await, console.person("budi", Role::Staff).await);
    let other = budi.page("/me").await.attribute("input[name=_csrf]", "value").unwrap();
    let mine = ayu.page("/me").await.attribute("input[name=_csrf]", "value").unwrap();
    let before = console.log().await.len();
    for (path, _) in addresses().iter().filter(|(_, takes_post)| *takes_post) {
        let path = filled(path);
        for token in ["", "none", other.as_str()] {
            let answer = ayu.post_bare(&path, &[("_csrf", token), ("go", "do")]).await;
            assert_eq!(answer.status, 403, "{path} {token}");
            assert!(answer.words("h1").contains("out of date"), "{path}");
        }
        for origin in ["https://evil.test", "null", "https://example.com"] {
            let request = plain_client().post(format!("{}{path}", console.url)).header("origin", origin);
            let answer = ayu.send(request.form(&[("_csrf", mine.as_str()), ("go", "do")])).await;
            assert_eq!(answer.status, 403, "{path} {origin}");
        }
    }
    let bare = plain_client().post(format!("{}/me/theme", console.url));
    assert_eq!(ayu.send(bare.form(&[("_csrf", mine.as_str())])).await.status, 403, "a program that names no source");
    let json = plain_client().post(format!("{}/me/theme", console.url)).header("origin", &console.url);
    assert_eq!(ayu.send(json.json(&[1])).await.status, 415);
    let long = "x".repeat(300 * 1024);
    assert_eq!(ayu.post("/me/theme", &[("theme", &long)]).await.status, 413);
    assert_eq!(console.log().await.len(), before, "nothing was done");
}

#[tokio::test]
async fn every_answer_carries_the_headers_and_nothing_is_stored() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    for path in ["/", "/customers", "/no/such/page", "/log/req_1", "/login"] {
        let answer = ayu.get(path).await;
        let header = |name: &str| answer.headers.get(name).unwrap_or_else(|| panic!("{path} {name}")).to_str().unwrap();
        assert!(header("content-security-policy").contains("trusted-types blance"), "{path}");
        assert_eq!((header("cache-control"), header("x-frame-options")), ("no-store", "DENY"), "{path}");
        assert_eq!(header("x-robots-tag"), "noindex", "{path}");
    }
    let invite = console.stranger().get("/invite?t=abc").await;
    assert_eq!(invite.headers["referrer-policy"], "same-origin", "its own form must still name its source");
}

#[tokio::test]
async fn what_does_not_exist_is_a_page_that_says_so() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let foreign = [
        "/nothing",
        "/money/TU-20261223-AAAAAA",
        "/money/x",
        "/customers/usr_AAAAAAAAAAAAAAAA",
        "/customers/1/add",
        "/service/providers/99",
        "/service/models/none",
        "/service/switches/new?scope=moon",
        "/log/req_AAAAAAAAAAAAAAAA",
        "/log/privacy/7",
        "/operators/nobody/off",
        "/money/codes/5/off",
        "/service/settings/none",
        "/me/theme",
    ];
    for path in foreign {
        let answer = ayu.get(path).await;
        assert!(matches!(answer.status, 404 | 405), "{path} {}", answer.status);
        answer.is_right(path);
        assert!(answer.words("main").contains("Nothing was changed"), "{path}");
    }
}

/// PAR-320
#[tokio::test]
async fn files_are_kept_for_good_only_under_their_own_name() {
    let console = Console::open().await;
    let stranger = console.stranger();
    let page = stranger.page("/login").await;
    let css = page.attribute("link[href*='/assets/ops.']", "href").unwrap();
    let file = stranger.get(&css).await;
    assert_eq!((file.status, &file.headers["content-type"]), (200, &"text/css; charset=utf-8".parse().unwrap()));
    assert!(file.headers["cache-control"].to_str().unwrap().contains("immutable"));
    let old = stranger.get("/assets/ops.0000000000.css").await;
    assert_eq!((old.status, &old.headers["cache-control"]), (200, &"no-store".parse().unwrap()));
    assert_eq!(stranger.get("/assets/none.css").await.status, 404);
    assert_eq!(stranger.get("/favicon.svg").await.headers["content-type"], "image/svg+xml");
    assert_eq!(stranger.get("/apple-touch-icon.png").await.headers["content-type"], "image/png");
}
