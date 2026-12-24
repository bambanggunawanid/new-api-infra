//! What staff may do (30-accounts.md 12), as one table: every action, by an owner, by staff, by staff with a code.

use std::time::Duration;

use blance_accounts::Role;
use blance_accounts::operators::By;
use blance_money::Micros;
use blance_store::switches::{NewSwitch, Target};
use blance_testkit::{Buyer, MockModel, TestKey, TestModel};

use crate::console::Console;

/// Who may do it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum May {
    Everybody,
    /// Staff too, but only with a fresh code.
    WithCode,
    Owners,
}
use May::{Everybody, Owners, WithCode};

struct Shop {
    console: Console,
    budi: Buyer,
    key: TestKey,
    model: TestModel,
    order: String,
    _maker: MockModel,
}

/// Everything that an action can be about. Stops in it were set by an owner.
async fn shop() -> Shop {
    let console = Console::open().await;
    let maker = MockModel::start().await;
    let provider = console
        .db
        .provider_with("maker", |new| {
            new.base_url = maker.url();
            new.secret = maker.key().to_owned();
        })
        .await;
    let model = console.db.model("sonnet", provider).await;
    let budi = console.db.customer_with("budi", |new| new.credit = Micros::rupiah(5_000_000)).await;
    let key = console.db.key(&budi).await;
    // The operators whom an action is about.
    console.person("ayu", Role::Owner).await;
    console.person("citra", Role::Staff).await;
    let order = console.db.order_with(&budi, |new| new.rupiah = 50_000).await;
    console.db.paid(order).await;
    Shop { console, budi, key, model, order: order.to_string(), _maker: maker }
}

/// Address, fields, who may, and what must have happened before.
type Row = (&'static str, &'static [(&'static str, &'static str)], May, &'static str);

const NONE: &str = "";
/// An owner has put the account on hold, stopped the key, or set a stop.
const HELD: &str = "held";
const KEY: &str = "key";
const STOP: &str = "stop";
const CLOSED: &str = "closed";
const FACTOR: &str = "factor";
const FRESH: &str = "fresh";
const ASKED: &str = "asked";
const PROVIDER_OFF: &str = "provider off";

const TABLE: &[Row] = &[
    ("C/add", &[("amount", "5.000"), ("note", "why")], Everybody, NONE),
    ("C/take", &[("part", "some"), ("amount", "1.000"), ("reason", "why not"), ("note", "why")], Owners, NONE),
    ("C/edit", &[("remark", "likes tea"), ("language", "id"), ("note", "why")], Everybody, NONE),
    ("C/limits", &[("per_minute", "100"), ("note", "why")], Owners, NONE),
    ("C/internal", &[("note", "why")], Owners, NONE),
    ("C/freeze", &[("reason", "write to us"), ("note", "why")], WithCode, NONE),
    ("C/unfreeze", &[("note", "why")], Owners, HELD),
    ("C/close", &[("gives_up", "yes"), ("note", "why")], Owners, NONE),
    ("C/reopen", &[("note", "why")], Owners, CLOSED),
    ("C/erase", &[("typed", "budi"), ("note", "why")], Owners, NONE),
    ("C/bar", &[("note", "why")], Owners, NONE),
    ("C/password-link", &[("note", "why")], Everybody, FRESH),
    ("C/second-factor", &[("note", "why")], WithCode, FACTOR),
    ("C/keys/K/stop", &[("reason", "write to us"), ("note", "why")], Everybody, NONE),
    ("C/keys/K/allow", &[("note", "why")], Owners, KEY),
    ("C/privacy", &[("kind", "export"), ("note", "why")], Everybody, NONE),
    ("C/export", &[("note", "why")], Owners, NONE),
    (
        "/customers/new",
        &[("username", "friend"), ("country", "ID"), ("kind", "person"), ("restricted", "no"), ("note", "why")],
        Everybody,
        NONE,
    ),
    ("/log/privacy/1", &[("state", "done"), ("answer", "Here it is.")], Owners, ASKED),
    ("O/take-back", &[("amount", "1.000"), ("note", "why")], Owners, NONE),
    ("/money/codes/new", &[("name", "x"), ("count", "1"), ("amount", "1.000"), ("last_day", "")], Owners, NONE),
    ("/money/compare", &[("from", "2026-12-20")], Everybody, NONE),
    ("/money/compare/skip", &[("note", "why")], Owners, NONE),
    ("P/edit", &[("remark", "x"), ("options", "")], Owners, NONE),
    ("P/move", &[("base_url", "https://other.example.com"), ("label", "x"), ("key", "sk-another-1234")], Owners, NONE),
    ("P/approval", &[("approval", "contract"), ("note", "why")], Owners, NONE),
    ("P/off", &[("note", "why")], Everybody, NONE),
    ("P/on", &[], Owners, PROVIDER_OFF),
    ("P/delete", &[("typed", "maker")], Owners, NONE),
    ("P/keys/new", &[("label", "x"), ("key", "sk-another-1234")], Owners, NONE),
    ("M/edit", &[("name", "x")], Owners, NONE),
    ("M/state", &[("state", "off")], Everybody, NONE),
    ("M/state", &[("state", "hidden")], Owners, NONE),
    ("M/price?by=rupiah", &[("input", "1.100.000"), ("output", "1.100.000")], Owners, NONE),
    ("/service/switches/new?scope=signup", &[("reason", "why")], Everybody, NONE),
    ("/service/switches/lift?scope=signup&target=", &[("note", "why")], Owners, STOP),
    ("/service/settings/pay.minutes", &[("value", "30")], Owners, NONE),
    ("/service/health/confirm-copy", &[("fingerprint", "00000000")], Owners, NONE),
    ("/operators/invite", &[("name", "eve"), ("role", "owner")], Owners, NONE),
    ("/operators/citra/role", &[], Owners, NONE),
    ("/operators/citra/login", &[("login", "")], Owners, NONE),
    ("/operators/citra/reset-2fa", &[], Owners, NONE),
    ("/operators/ayu/off", &[], Owners, NONE),
];

impl Shop {
    fn path(&self, short: &str) -> String {
        let model = format!("/service/models/{}", self.model.slug);
        let provider = format!("/service/providers/{}", self.model.provider.0);
        let customer = format!("/customers/{}", self.budi.id);
        let (first, rest) = short.split_at(1);
        let rest = rest.replace("/keys/K/", &format!("/keys/{}/", self.key.id));
        match first {
            "C" => customer + &rest,
            "O" => format!("/money/{}{rest}", self.order),
            "P" => provider + &rest,
            "M" => model + &rest,
            _ => short.to_owned(),
        }
    }

    async fn before(&self, what: &str) {
        let (a, by, why) = (&self.console.accounts, || By::host("root"), || "why not".to_owned());
        let id = self.budi.id;
        match what {
            HELD => a.freeze_customer(by(), id, why(), why()).await.unwrap(),
            KEY => a.block_key(by(), id, self.key.id, why(), why()).await.unwrap(),
            CLOSED => drop(a.close_customer(by(), id, None, why()).await.unwrap()),
            STOP => {
                let target = Target::Signup;
                let stop = NewSwitch { target, reason: why(), public_text: None, stop_running: false, until: None };
                a.set_switch(by(), stop).await.unwrap();
            }
            PROVIDER_OFF => a.switch_provider_off(by(), self.model.provider, why()).await.unwrap(),
            FACTOR => {
                let sql = "INSERT INTO totp (subject, subject_id, secret_enc, confirmed_at, created_at)
                           SELECT 'user', id, x'00', 1, 1 FROM users";
                self.console.db.sql(sql).await;
            }
            FRESH => drop(self.console.db.sql("UPDATE users SET password_enc = NULL, last_sign_in_at = NULL").await),
            ASKED => {
                let kind = blance_store::names::PrivacyKind::Export;
                a.note_privacy(by(), id, kind, why()).await.unwrap();
            }
            _ => {}
        }
    }
}

/// One action: staff without a code, staff with one, an owner. A refusal changes nothing, so the next one meets the same
/// things.
async fn try_all((short, fields, may, before): &Row) {
    let mut shops = Vec::new();
    for (role, code) in [(Role::Staff, false), (Role::Staff, true), (Role::Owner, true)] {
        let is_done = matches!((may, role, code), (Everybody, Role::Staff, true));
        if is_done {
            continue;
        }
        let is_first = shops.is_empty() || (role == Role::Owner && *may != Owners);
        if is_first {
            let shop = shop().await;
            shop.before(before).await;
            shops.push(shop);
        }
        let shop = shops.last().unwrap();
        let name = format!("{}{}", if role == Role::Owner { "wati" } else { "dewi" }, u8::from(code));
        let who = shop.console.person(&name, role).await;
        let path = shop.path(short);
        let page = who.get(&path).await;
        let is_barred = (*may, role) == (Owners, Role::Staff);
        let answer =
            if is_barred { who.straight(&path, fields, code).await } else { who.through(&path, fields, code).await };
        let says = format!("{short} {role:?} code {code}: {} {}", answer.status, answer.problems());
        match (may, role, code) {
            (Owners, Role::Staff, _) => {
                // Closing something off for staff begins with the page: nobody fills in a form in vain. The state of a
                // model is there for staff too, because they may switch it off.
                assert!(page.status == 403 || *short == "M/state", "{says} page {}", page.status);
                assert_eq!(answer.status, 403, "{says}");
            }
            (WithCode, Role::Staff, false) => {
                assert_eq!((answer.status, answer.has("#code-error")), (422, true), "{says}");
            }
            _ => {
                assert_eq!(page.status, 200, "{says}");
                // A refusal that has nothing to do with rights: the fingerprint is made up.
                let is_refused = *short == "/service/health/confirm-copy" && answer.status == 422;
                assert!(answer.status == 303 || answer.status == 200 || is_refused, "{says}");
            }
        }
    }
}

/// The table in three parts, so that they run beside each other.
async fn third(n: usize) {
    for row in TABLE.iter().skip(n).step_by(3) {
        try_all(row).await;
    }
}

#[tokio::test]
async fn staff_do_exactly_what_the_contract_lists_1() {
    third(0).await;
}

#[tokio::test]
async fn staff_do_exactly_what_the_contract_lists_2() {
    third(1).await;
}

#[tokio::test]
async fn staff_do_exactly_what_the_contract_lists_3() {
    third(2).await;
}

/// Country and owner decide which models an account may use. Staff do not see the fields, and a form with them is refused.
#[tokio::test]
async fn staff_cannot_move_an_account_to_another_country() {
    let shop = shop().await;
    let citra = shop.console.person("dewi", Role::Staff).await;
    let path = shop.path("C/edit");
    let page = citra.page(&path).await;
    assert!(!page.has("#country") && !page.has("[name=restricted]"));
    for field in [("country", "SG"), ("kind", "company"), ("restricted", "yes")] {
        assert_eq!(citra.straight(&path, &[field, ("note", "why")], true).await.status, 403, "{field:?}");
    }
}

/// Taking credit is for owners. Neither closing nor erasing is a way around it.
#[tokio::test]
async fn staff_cannot_make_the_credit_of_a_customer_disappear() {
    let shop = shop().await;
    let console = &shop.console;
    let citra = console.person("dewi", Role::Staff).await;
    for (short, fields) in [
        ("C/take", &[("part", "all"), ("reason", "why not"), ("note", "why")][..]),
        ("C/close", &[("gives_up", "yes"), ("note", "why")]),
        ("C/erase", &[("typed", "budi"), ("note", "why")]),
    ] {
        assert_eq!(citra.straight(&shop.path(short), fields, true).await.status, 403, "{short}");
    }
    console.db.later(Duration::from_secs(8 * 86_400));
    console.accounts.erase_due().await.unwrap();
    assert_eq!(console.count("SELECT balance / 1000000 FROM wallets").await, 5_050_000);
}

/// The log says how much was given up, because the job that takes it has nobody behind it.
#[tokio::test]
async fn credit_that_ends_with_an_account_stands_in_the_log() {
    let shop = shop().await;
    let ayu = shop.console.person("wati", Role::Owner).await;
    ayu.act(&shop.path("C/close"), &[("gives_up", "yes"), ("note", "asked by mail")]).await;
    let words = ayu.page("/log/audit").await.words(".audit");
    assert!(words.contains("Closed the account of budi") && words.contains("− Rp 5.050.000"), "{words}");
}

/// Twelve at the same moment, then in parts, then through a payment that nobody has made.
#[tokio::test]
async fn staff_never_give_more_than_a_million_a_day_however_they_try() {
    let console = Console::open().await;
    let citra = console.person("citra", Role::Staff).await;
    let (budi, dewi) = (console.db.customer("budi").await, console.db.customer("dewi").await);
    let given = "SELECT coalesce(sum(amount), 0) / 1000000 FROM ledger WHERE actor = 'operator:citra'";
    let forms = [budi.id, dewi.id].map(|id| format!("/customers/{id}/add"));
    let pages = [citra.page(&forms[0]).await, citra.page(&forms[1]).await];
    let fields = [("amount", "300.000"), ("note", "a gift")];
    let filled = [pages[0].form(&fields), pages[1].form(&fields)];
    let send = |n: usize| citra.send_form(&forms[n % 2], &filled[n % 2], "do");
    let all = tokio::join!(send(0), send(1), send(2), send(3), send(4), send(5), send(6), send(7));
    let done = [&all.0, &all.1, &all.2, &all.3, &all.4, &all.5, &all.6, &all.7];
    assert_eq!(done.iter().filter(|answer| answer.status == 303).count(), 3);
    assert_eq!(console.count(given).await, 900_000);
    assert_eq!(citra.straight(&forms[0], &[("amount", "100.001"), ("note", "rest")], true).await.status, 422);
    let order = console.db.order_with(&budi, |new| new.state = "expired").await;
    let decide = format!("/money/{order}/decide");
    citra.straight(&forms[0], &[("amount", "100.000"), ("note", "rest")], false).await;
    let code = citra.code();
    let whole = [("decision", "whole"), ("note", "they said so"), ("go", "do"), ("_once", "x"), ("code", &code)];
    assert_eq!(citra.post(&decide, &whole).await.status, 422);
    for odd in ["-5.000", "0", "0,99", "1e9", "99999999999999999999", "Rp 1.000.000.000"] {
        let answer = citra.straight(&forms[1], &[("amount", odd), ("note", "odd")], true).await;
        assert_eq!(answer.status, 422, "{odd}");
    }
    assert_eq!(console.count(given).await, 1_000_000);
    console.db.is_sound().await;
}

/// PAR-118
#[tokio::test]
async fn the_code_of_somebody_else_and_a_used_code_open_nothing() {
    let shop = shop().await;
    let ayu = shop.console.person("wati", Role::Owner).await;
    let citra = shop.console.person("dewi", Role::Staff).await;
    let path = shop.path("C/freeze");
    let form = [("reason", "write to us"), ("note", "odd")];
    let foreign = ayu.code();
    let answer = citra.straight(&path, &[&form[..], &[("code", &foreign)]].concat(), false).await;
    assert_eq!((answer.status, answer.has("#code-error")), (422, true));
    let code = citra.code();
    let with_code = [&form[..], &[("code", code.as_str())]].concat();
    let page = citra.page(&path).await.form(&with_code);
    assert_eq!(citra.send_form(&path, &page, "do").await.status, 303);
    let path = shop.path("C/unfreeze");
    let page = citra.page(&path).await.form(&[("note", "fine"), ("code", &code)]);
    let again = citra.send_form(&path, &page, "do").await;
    assert_eq!((again.status, again.has("#code-error")), (422, true));
}

/// One's own login of the private network: a typing error there would lock its author out.
#[tokio::test]
async fn nobody_locks_themself_out() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let path = "/operators/ayu/login";
    let wrong = ayu.straight(path, &[("login", "someone@exmaple.com")], true).await;
    assert_eq!((wrong.status, wrong.has("#login-error")), (422, true), "{}", wrong.problems());
    assert!(ayu.act(path, &[("login", "someone@example.com")]).await.contains("saved"));
    ayu.page("/operators").await;
}
