//! E36: both ways to sign in with the finished command line and a real browser, and the ways that do not lead in.

use std::time::Duration;

use blance_e2e::Stack;
use blance_testkit::{Browser, Look};

use crate::computer::{Computer, answer, type_code};

pub async fn browser() -> Browser {
    Browser::start().await.expect("these tests need Chromium: set CHROMIUM to its path")
}

const NOBODY: &str = "SELECT count(*) FROM devices";

#[tokio::test(flavor = "multi_thread")]
async fn e36_the_browser_on_the_same_computer_signs_in_with_one_press() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let page = stack.window(&browser().await, Look::desktop(), &rina).await;
    let computer = Computer::new(&stack);
    let mut login = computer.terminal(&["login"]);
    page.goto(&computer.opened(1).await).await;
    assert!(page.text("h1").await.contains("use your account?"));
    page.click("label:has([name=cap][value='50000'])").await;
    answer(&page, "allow").await;
    // The page of the program itself says that it is done.
    page.wait_for_url("http://127.0.0.1").await;
    assert_eq!(login.ended().await, 0, "{}", login.text());
    login.sees("Signed in as rina@example.com.").await;
    login.sees("up to Rp 50.000 per month").await;
    let who = computer.blance(&["whoami", "--json"]).await;
    assert!(who.out.contains("rina"), "{who:?}");
    assert_eq!(stack.db.one::<i64>(NOBODY).await, 1);
    // The sign-in is one file that only its owner reads, or lies in the keychain of the system.
    for entry in walk(&computer.path("")) {
        let text = String::from_utf8_lossy(&std::fs::read(&entry).unwrap()).into_owned();
        if text.contains("blc_at_") || text.contains("sk-blc-") {
            let mode = std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&entry).unwrap().permissions());
            assert_eq!(mode & 0o777, 0o600, "{}", entry.display());
        }
    }

    // Signing out ends the device, and its key pays for nothing any more.
    computer.blance(&["logout", "--yes"]).await.good();
    assert_eq!(computer.blance(&["balance"]).await.code, 4);
    let left = "SELECT count(*) FROM api_keys WHERE kind = 'device' AND state = 'active'";
    assert_eq!(stack.db.one::<i64>(left).await, 0);
}

fn walk(folder: &std::path::Path) -> Vec<std::path::PathBuf> {
    let (mut found, mut open) = (Vec::new(), vec![folder.to_owned()]);
    while let Some(next) = open.pop() {
        for path in std::fs::read_dir(next).unwrap().map(|entry| entry.unwrap().path()) {
            if path.is_dir() { open.push(path) } else { found.push(path) }
        }
    }
    found
}

#[tokio::test(flavor = "multi_thread")]
async fn e36_a_code_leads_in_only_when_it_is_right_allowed_and_fresh() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let page = stack.window(&browser().await, Look::desktop(), &rina).await;
    let computer = Computer::new(&stack);

    // Pressed away in the browser.
    let mut login = computer.terminal(&["login"]);
    page.goto(&computer.opened(1).await).await;
    answer(&page, "deny").await;
    assert_eq!(login.ended().await, 4, "{}", login.text());
    login.sees("refused on the website").await;

    // A wrong code, then the right one, denied.
    let mut login = computer.terminal(&["login", "--device"]);
    let code = login.code().await;
    type_code(&stack, &page, "BCDF-GHJK").await;
    page.wait_for("#code-error").await;
    type_code(&stack, &page, &code).await;
    answer(&page, "deny").await;
    assert_eq!(login.ended().await, 4, "{}", login.text());
    login.sees("refused on the website").await;

    // A code that nobody typed in time.
    let mut login = computer.terminal(&["login", "--device"]);
    let code = login.code().await;
    stack.advance(Duration::from_secs(11 * 60)).await;
    assert_eq!(login.ended().await, 4, "{}", login.text());
    login.sees("took too long").await;
    type_code(&stack, &page, &code).await;
    page.wait_for("#code-error").await;
    assert_eq!(stack.db.one::<i64>(NOBODY).await, 0, "nothing was stored");
    assert_eq!(computer.blance(&["balance"]).await.code, 4);

    // Five wrong ones, and even the right one has to wait.
    let mut login = computer.terminal(&["login", "--device"]);
    let code = login.code().await;
    for wrong in ["BCDF-GHJK", "BCDF-GHJL", "BCDF-GHJM", "BCDF-GHJN", "BCDF-GHJP"] {
        type_code(&stack, &page, wrong).await;
        page.wait_for("#code-error").await;
    }
    type_code(&stack, &page, &code).await;
    page.wait_for_text("main", "Too many attempts. Try again in 15 minutes.").await;
    assert_eq!(page.count(".allow").await, 0);
    login.keys("\u{3}");
    assert_eq!(login.ended().await, 130);
}
