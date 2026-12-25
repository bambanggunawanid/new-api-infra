//! E33: every address of the customer's console and of the way into it, for accounts with 0, 1, 6, 50 and 1.000 keys and
//! with Rp 0 and Rp 999.999.999.

use std::collections::BTreeMap;
use std::time::Duration;

use blance_common::{Dev, Id, Key, Tgl, Tok};
use blance_e2e::{Stack, Visitor};
use blance_money::Micros;
use blance_shapes::CapPeriod;
use blance_testkit::{Browser, Look};
use http::Method;

use crate::answers::LEAD_BACK;
use crate::browser;
use crate::matrix::{CREDIT, Chooser, KEYS, Way, look_at, nothing_in};

/// Answers with events or a file, not with a page.
const NO_PAGE: &[&str] = &["/app/live", "/app/account/export.zip"];
/// Pages for somebody without a session: `signing_in.rs`.
const BEFORE: &[&str] = &[
    "/login",
    "/login/code",
    "/login/keep-codes",
    "/signup",
    "/signup/verify",
    "/forgot",
    "/reset",
    "/email/undo",
    "/app/email",
];
/// The same pages asked for something.
const MORE: &[&str] = &[
    "/app/keys?q=worker",
    "/app/keys?page=2",
    "/app/keys/new?name=a-name-from-an-address&cap=75000&period=month",
    "/app/requests?days=30&state=ok",
    "/app/find?q=worker",
    "/app/money?amount=123456",
    "/app/build/prices?tokens_in=2000&tokens_out=500",
    "/confirm?next=/app/account/2fa",
    "/nothing-here",
];
/// As long as a name may be, once without a place to break it.
const NAMES: [&str; 3] = [
    "worker",
    "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW",
    "a worker with a rather long name for its work",
];

/// An account with a number of keys and an amount of credit, and one of everything else that has a page.
struct Resident {
    keys: usize,
    credit: i64,
    visitor: Visitor,
    ids: BTreeMap<&'static str, String>,
}

async fn move_in(stack: &Stack, keys: usize, credit: i64) -> Resident {
    let name = format!("r{keys}-{credit}");
    let person = stack.customer_with(&name, |new| new.credit = Micros::rupiah(1_000)).await;
    let buyer = &person.buyer;
    let mut visitor = stack.visitor();
    visitor.sign_in(&person).await;
    // The first key has spent Rp 1.000, so that exactly the wanted credit is left.
    let first = stack.db.key(buyer).await;
    stack.db.request(&first, &stack.model.as_ref().unwrap().1, 1_000).await;
    if credit > 0 {
        stack.db.credit(buyer.user, Micros::rupiah(credit)).await;
    }
    let user = buyer.user.0;
    let request = stack.db.one::<String>(format!("SELECT public_id FROM requests WHERE user_id = {user}")).await;
    visitor.get("/app/money").await;
    let sent = visitor.send("/app/money", &[("amount", "100000"), ("method", "QRIS")]).await;
    let order = sent.leads_to().rsplit('/').next().unwrap().to_owned();
    let (token, _) = visitor.make_token("report", "75.000").await;
    let mut ids =
        BTreeMap::from([("keys", first.id.to_string()), ("requests", request), ("money", order), ("tokens", token)]);
    let mut made = 1;
    if keys >= 6 {
        ids.insert("devices", stack.let_a_program_in(&mut visitor, "laptop").await.0);
        ids.insert("telegram", stack.link_telegram(&mut visitor, 70_000_000 + user, "Rina").await);
        made += 2;
    }
    for start in (made..keys).step_by(64) {
        let some = (start..keys.min(start + 64)).map(|n| {
            stack.db.key_with(buyer, move |new| {
                let name = NAMES[if n % 9 == 4 { 1 + n % 2 } else { 0 }];
                new.name = format!("{name}-{n}").chars().rev().take(50).collect::<String>().chars().rev().collect();
                new.tile = u32::try_from(n).unwrap();
                new.cap = Micros::rupiah([5_000, 50_000, 999_999_999][n % 3]);
                new.period = [CapPeriod::Total, CapPeriod::Day, CapPeriod::Month][n / 3 % 3];
            })
        });
        futures_util::future::join_all(some).await;
    }
    if keys == 0 {
        let path = format!("/app/keys/{}/delete", first.id);
        visitor.get(&path).await;
        visitor.send(&path, &[]).await.leads_to();
    }
    let counted = format!("SELECT count(*) FROM api_keys WHERE user_id = {user} AND state <> 'deleted'");
    assert_eq!(stack.db.one::<i64>(counted).await, i64::try_from(keys).unwrap());
    let left = format!("SELECT balance FROM wallets WHERE user_id = {user}");
    assert_eq!(stack.db.one::<Micros>(left).await, Micros::rupiah(credit));
    Resident { keys, credit, visitor, ids }
}

impl Resident {
    /// The address with a thing of this account, and the status it has. What the account does not have answers 404.
    fn fill(&self, path: &str) -> (String, u16) {
        let Some((before, after)) = path.split_once('{') else {
            let is_there = path != "/nothing-here";
            return (path.to_owned(), if is_there { 200 } else { 404 });
        };
        let kind = before.trim_end_matches('/').rsplit('/').next().unwrap();
        let rest = after.split_once('}').unwrap().1;
        let nobody = || match kind {
            "devices" => Id::<Dev>::random().to_string(),
            "telegram" => Id::<Tgl>::random().to_string(),
            "tokens" => Id::<Tok>::random().to_string(),
            _ => Id::<Key>::random().to_string(),
        };
        let is_there = self.ids.contains_key(kind) && !(kind == "keys" && self.keys == 0);
        let id = self.ids.get(kind).filter(|_| is_there).cloned().unwrap_or_else(nobody);
        (format!("{before}{id}{rest}"), if is_there { 200 } else { 404 })
    }

    async fn look(&self, browser: &Browser, site: &str, todo: &[(String, Way)]) -> Vec<String> {
        let page = browser.page(Look::desktop()).await;
        page.take_cookies(site, self.visitor.cookies.iter().map(|(name, value)| (name.as_str(), value.as_str()))).await;
        let mut wrong = Vec::new();
        for (path, way) in todo.iter().filter(|(_, way)| (way.keys, way.credit) == (self.keys, self.credit)) {
            let (path, status) = self.fill(path);
            look_at(&page, &format!("{site}{path}"), status, *way, &mut wrong).await;
        }
        page.close().await;
        wrong
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn e33_every_page_of_the_console_keeps_the_rules_in_every_size_theme_and_amount() {
    let stack = Stack::start().await;
    let mut residents = Vec::new();
    for keys in KEYS {
        for credit in CREDIT {
            residents.push(move_in(&stack, keys, credit).await);
        }
    }
    // A sign-in counts as a confirmation for a quarter of an hour. Then `/confirm` is a page.
    stack.advance(Duration::from_secs(16 * 60)).await;
    let pages = blance_web::pages();
    let leads_back = |path: &str| LEAD_BACK.iter().any(|(from, _)| *from == path);
    let of_the_console =
        |path: &&str| !NO_PAGE.contains(path) && !BEFORE.contains(path) && *path != "/authorize" && !leads_back(path);
    let own = pages.list().iter().filter(|(method, _)| method == Method::GET).map(|(_, path)| *path);
    let mut paths: Vec<String> = own.filter(of_the_console).chain(MORE.iter().copied()).map(str::to_owned).collect();
    paths.push(Visitor::page_for_a_program("a-laptop"));
    assert!(paths.len() > 42, "{paths:?}");
    let mut chooser = Chooser::default();
    let todo: Vec<(String, Way)> =
        paths.iter().flat_map(|path| chooser.next(true).into_iter().map(|way| (path.clone(), way))).collect();
    chooser.has_met_every_pair();
    let browser = browser().await;
    let looks = residents.iter().map(|resident| resident.look(&browser, &stack.site, &todo));
    let wrong = futures_util::future::join_all(looks).await.concat();
    println!("{} pages, {} looks", paths.len(), todo.len());
    nothing_in(&wrong);
}
