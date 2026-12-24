use std::sync::OnceLock;

use argon2::password_hash::{PasswordHasher as _, phc::PasswordHash};
use argon2::{Algorithm, Argon2, Params, Version};
use blance_accounts::programs::NewToken;
use blance_common::{Env, Stop, random_base62};
use blance_money::Micros;
use blance_pay::{NewCodes, Pay};
use blance_shapes::Scope;
use blance_store::names::Role;
use blance_testkit::{Browser, Buyer, Look, NewCustomer, Page, TestDb, authenticator_code};
use blance_vault::Purpose;

use crate::visitor::Visitor;
use crate::{Slot, Stack};

/// The password of every customer that [`Stack::customer`] makes.
pub const PASSWORD: &str = "kopi susu gula aren";

/// The password of every operator that [`Stack::owner`] invites.
pub const OPERATOR_PASSWORD: &str = "tiga gelas teh tawar tanpa gula";

/// A customer who can sign in.
#[derive(Clone, Debug)]
pub struct Person {
    pub name: String,
    pub buyer: Buyer,
}

/// A customer who can sign in, in a database without a service around it.
pub async fn customer_in(db: &TestDb, name: &str, rupiah: i64) -> Person {
    signs_in(db, name, |new| new.credit = Micros::rupiah(rupiah)).await
}

async fn signs_in(db: &TestDb, name: &str, change: impl FnOnce(&mut NewCustomer)) -> Person {
    let buyer = db.customer_with(name, change).await;
    let user = buyer.user;
    db.write(move |tx| {
        let place = blance_store::places::user_password(user);
        let sealed = tx.seal(Purpose::Customer, &place, cheap_hash().as_bytes())?;
        let sql = "UPDATE users SET password_enc = ?2, terms_version = '1', terms_at = created_at,
                   privacy_version = '1' WHERE id = ?1";
        tx.execute(sql, (user, sealed))?;
        Ok(())
    })
    .await;
    Person { name: name.to_owned(), buyer }
}

impl Stack {
    /// A customer with a password, Rp 100.000 and nothing left to answer.
    pub async fn customer(&self, name: &str) -> Person {
        self.customer_with_credit(name, 100_000).await
    }

    pub async fn customer_with_credit(&self, name: &str, rupiah: i64) -> Person {
        self.customer_with(name, |new| new.credit = Micros::rupiah(rupiah)).await
    }

    /// Anybody else who can sign in with [`PASSWORD`].
    pub async fn customer_with(&self, name: &str, change: impl FnOnce(&mut NewCustomer)) -> Person {
        self.db.clock.set(self.now());
        signs_in(&self.db, name, change).await
    }

    /// A personal token that may read the account, as the page for it makes one.
    pub async fn personal_token(&self, person: &Person) -> String {
        self.token_that_may(person, vec![Scope::AccountRead]).await
    }

    /// A personal token with these rights. The keys that it makes may spend nothing.
    pub async fn token_that_may(&self, person: &Person, scopes: Vec<Scope>) -> String {
        self.token_with(person, scopes, 0).await
    }

    /// A personal token with these rights, whose keys may spend this much in a month.
    pub async fn token_with(&self, person: &Person, scopes: Vec<Scope>, allowance: i64) -> String {
        self.db.clock.set(self.now());
        let accounts = self.accounts();
        let allowance = Micros::rupiah(allowance);
        let new = NewToken { name: "laptop".to_owned(), scopes, allowance, days: 30, ..NewToken::default() };
        let made = accounts.create_token(&self.db.visit(&person.buyer), new, None).await.unwrap();
        made.secret.expose().clone()
    }

    /// A top-up code as the operators' console makes it.
    pub async fn top_up_code(&self, rupiah: i64) -> String {
        self.db.clock.set(self.now());
        let staff = self.db.operator(&format!("codes-{}", random_base62(8).to_lowercase()), Role::Owner).await;
        let config = blance_pay::Config::from_env(&Env::from_pairs([("SITE_URL", self.site.clone())])).unwrap();
        let deps = blance_pay::Deps { store: self.db.store.clone(), config, stop: Stop::new() };
        let new = NewCodes { name: "for a test".to_owned(), count: 1, rupiah, expires_at: None };
        let made = Pay::new(deps).unwrap().create_codes(new, &staff.visit, staff.step_up(), &random_base62(22)).await;
        made.unwrap().codes.remove(0).expose().clone()
    }

    /// Somebody without a browser who has never been here.
    pub fn visitor(&self) -> Visitor {
        Visitor::at(&self.site)
    }

    /// The same at the operators' door.
    pub fn ops_visitor(&self) -> Visitor {
        Visitor::at(&self.ops)
    }

    /// An owner who has come with an invitation from the machine: chooses a password, sets up the second factor and is signed
    /// in. The visitor is at Today then.
    pub async fn owner(&self, name: &str) -> Visitor {
        let said = self.command(Slot::Blue, &["operator", "invite", name]).await.good();
        let link = said.lines().find(|line| line.starts_with("http")).expect("the address of the invitation");
        let mut visitor = self.ops_visitor();
        let got = visitor.get(link).await;
        visitor.follow(got).await;
        let got = visitor.send("/invite", &[("password", OPERATOR_PASSWORD)]).await;
        let page = visitor.follow(got).await;
        let code = authenticator_code(&page.text("#secret"), self.now());
        let page = visitor.send("/setup-2fa", &[("code", &code)]).await;
        assert!(page.status < 400, "{name} sets up the second factor: {}", page.words());
        visitor.get("/").await;
        visitor
    }

    /// A browser window in which this customer has just signed in with the page for it.
    pub async fn window(&self, browser: &Browser, look: Look, person: &Person) -> Page {
        let page = browser.page(look).await;
        page.goto(&format!("{}/login", self.site)).await;
        page.fill("input[name=login]", &person.name).await;
        page.fill("input[name=password]", PASSWORD).await;
        page.click("form[action='/login'] button:not([type=button])").await;
        page.wait_for_url("/app").await;
        page
    }
}

/// Hashing as strongly as for real people would take most of the time of a test.
fn cheap_hash() -> &'static str {
    static HASH: OnceLock<String> = OnceLock::new();
    HASH.get_or_init(|| {
        let hasher = Argon2::new(Algorithm::Argon2id, Version::V0x13, Params::new(8, 1, 1, None).unwrap());
        let hash: PasswordHash = hasher.hash_password_with_salt(PASSWORD.as_bytes(), b"a salt for tests").unwrap();
        hash.to_string()
    })
}
