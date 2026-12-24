//! Getting in and out, and what an operator does with their own sign-in.

use blance_accounts::Role;
use blance_accounts::operators::By;
use blance_testkit::authenticator_code;

use crate::console::{Console, PASSWORD};

/// PAR-167: the first owner is made on the host, and the second factor is set up here.
/// E29, first part: the link from the host, the second factor before anything else, then Today.
#[tokio::test]
async fn an_invited_operator_sets_everything_up_and_nothing_works_before() {
    let console = Console::open().await;
    let invitation = console.accounts.invite_operator(By::host("root"), "ayu".to_owned(), Role::Owner).await.unwrap();
    let link = invitation.link.expose().clone();
    let path = link.strip_prefix(&console.url).unwrap();
    let ayu = console.stranger();
    assert_eq!(ayu.get(path).await.to.as_deref(), Some("/invite"), "the secret leaves the address");
    let page = ayu.page("/invite").await;
    assert!(page.words("h1").contains("Welcome, ayu"));
    let short = ayu.post_bare("/invite", &[("password", "short")]).await;
    assert_eq!(short.status, 422);
    assert!(short.has("[aria-invalid=true]"), "{}", short.problems());
    let answer = ayu.post_bare("/invite", &[("password", PASSWORD), ("keep_login", "yes")]).await;
    assert_eq!(answer.to.as_deref(), Some("/setup-2fa"));
    assert_eq!(ayu.get("/").await.status, 303, "no page before the second factor");
    let page = ayu.page("/setup-2fa").await;
    assert!(page.has("svg.qr"));
    let secret = page.words("#secret");
    let wrong = ayu.post_bare("/setup-2fa", &[("code", "000000")]).await;
    assert_eq!(wrong.status, 422);
    let code = authenticator_code(&secret, console.db.store.now());
    let done = ayu.post_bare("/setup-2fa", &[("code", &code)]).await;
    assert_eq!((done.status, done.words("#codes").split(' ').count()), (200, 10), "{}", done.problems());
    ayu.page("/").await;
    ayu.get(path).await;
    assert_eq!(ayu.get("/invite").await.status, 404, "the link works once");
}

#[tokio::test]
async fn a_sign_in_asks_for_the_code_and_goes_where_it_was_wanted() {
    let console = Console::open().await;
    let known = console.owner().await;
    let ayu = console.stranger();
    let to = ayu.get("/customers?view=hold").await.to.unwrap();
    ayu.page(&to).await;
    let wrong = ayu.post_bare("/login", &[("name", "ayu"), ("password", "wrong"), ("next", "/customers")]).await;
    let nobody = ayu.post_bare("/login", &[("name", "nobody"), ("password", "wrong")]).await;
    assert_eq!((wrong.status, wrong.problems()), (422, nobody.problems()), "nobody learns which names exist");
    assert_eq!(wrong.attribute("#name", "value").as_deref(), Some("ayu"), "the form stays filled");
    let next = "/customers?view=hold";
    let answer = ayu.post_bare("/login", &[("name", "ayu"), ("password", PASSWORD), ("next", next)]).await;
    let code_page = answer.to.unwrap();
    assert!(code_page.starts_with("/login/code"), "{code_page}");
    assert_eq!(ayu.get("/").await.status, 303, "the password alone opens nothing");
    let next = ayu.page(&code_page).await.attribute("input[name=next]", "value").unwrap();
    let wrong = ayu.post_bare("/login/code", &[("code", "123456"), ("next", &next)]).await;
    assert_eq!((wrong.status, wrong.has("#code-error")), (422, true));
    let done = ayu.post_bare("/login/code", &[("code", &known.code()), ("next", &next)]).await;
    assert_eq!(done.to.as_deref(), Some("/customers?view=hold"));
    assert_eq!(ayu.get("/login").await.to.as_deref(), Some("/"), "who is in does not sign in again");

    let out = ayu.post("/logout", &[]).await;
    assert_eq!(out.to.as_deref(), Some("/login"));
    assert_eq!(ayu.cookie("__Host-ops"), None);
    assert!(ayu.page("/login").await.words(".flash").contains("signed out"));
    assert_eq!(ayu.get("/").await.status, 303);
}

#[tokio::test]
async fn a_sign_in_that_took_too_long_begins_again() {
    let console = Console::open().await;
    let stranger = console.stranger();
    assert_eq!(stranger.get("/login/code").await.to.as_deref(), Some("/login"));
    assert!(stranger.page("/login").await.words(".flash").contains("took too long"));
    assert_eq!(stranger.page("/login").await.words(".flash"), "", "a message is shown once");
    assert_eq!(stranger.post_bare("/login/code", &[("code", "123456")]).await.to.as_deref(), Some("/login"));
    assert_eq!(stranger.get("/setup-2fa").await.to.as_deref(), Some("/login"));
    assert_eq!(stranger.post_bare("/setup-2fa", &[]).await.to.as_deref(), Some("/login"));
}

/// PAR-165
#[tokio::test]
async fn an_operator_changes_password_and_codes_and_ends_other_sessions() {
    let console = Console::open().await;
    let ayu = console.owner().await;
    let new = "sepeda biru di pasar pagi";
    let differs = ayu.post("/me/password", &[("password", new), ("again", "other"), ("code", &ayu.code())]).await;
    assert_eq!((differs.status, differs.has("#again-error")), (422, true));
    let without = ayu.post("/me/password", &[("password", new), ("again", new)]).await;
    assert_eq!((without.status, without.has("#code-error")), (422, true));
    let said = ayu.act("/me/password", &[("password", new), ("again", new)]).await;
    assert!(said.contains("password is changed"), "{said}");
    let codes = ayu.post("/me/codes", &[("code", &ayu.code())]).await;
    assert_eq!((codes.status, codes.words("#codes").split(' ').count()), (200, 10));

    let second = console.stranger();
    second.post_bare("/login", &[("name", "ayu"), ("password", new)]).await;
    assert_eq!(second.post_bare("/login/code", &[("code", &ayu.code())]).await.to.as_deref(), Some("/"));
    let me = ayu.page("/me").await;
    assert!(me.words("h1").contains("2 open sessions"));
    assert!(
        me.words("main").contains("10 recovery codes left") && me.count("section[aria-labelledby=sessions] li") == 2
    );
    assert!(ayu.act("/me/sign-out-others", &[]).await.contains("1 other session has ended"));
    assert_eq!(second.get("/").await.status, 303);

    let dark = ayu.post("/me/theme", &[("theme", "dark")]).await;
    assert_eq!(dark.status, 303);
    assert_eq!(ayu.page("/").await.attribute("html", "data-theme").as_deref(), Some("dark"));
    ayu.post("/me/theme", &[("theme", "system")]).await;
    assert_eq!(ayu.page("/").await.attribute("html", "data-theme"), None);
}

/// E30: what only owners may do.
#[tokio::test]
async fn owners_run_the_list_of_operators_and_staff_only_read_it() {
    let console = Console::open().await;
    let (ayu, budi) = (console.owner().await, console.person("budi", Role::Staff).await);
    assert!(!budi.page("/operators").await.has("a[href='/operators/invite']"));
    assert_eq!(budi.get("/operators/invite").await.status, 403);
    for (path, fields) in
        [("/operators/ayu/off", &[][..]), ("/operators/budi/role", &[]), ("/operators/ayu/login", &[("login", "x@y")])]
    {
        let code = budi.code();
        let mut fields = fields.to_vec();
        fields.push(("code", &code));
        let answer = budi.post(path, &fields).await;
        assert_eq!((answer.status, answer.words("h1").as_str()), (403, "Only an owner can do this."), "{path}");
    }
    let page = ayu
        .post("/operators/invite", &[("name", "citra"), ("role", "staff"), ("go", "do"), ("code", &ayu.code())])
        .await;
    assert_eq!(page.status, 200, "{}", page.problems());
    assert!(page.words("#secret").contains("/invite?t="), "{}", page.words("main"));
    assert!(ayu.page("/operators").await.words("main").contains("Invited"));
    assert!(ayu.act("/operators/budi/role", &[]).await.contains("budi is an owner now"));
    assert!(ayu.act("/operators/budi/login", &[("login", "budi@example.com")]).await.contains("saved"));
    assert!(ayu.act("/operators/budi/reset-2fa", &[]).await.contains("removed"));
    assert!(ayu.act("/operators/budi/off", &[]).await.contains("budi is off"));
    let last = ayu.post("/operators/ayu/role", &[("code", &ayu.code())]).await;
    assert!(last.problems().contains("last owner"), "{}", last.problems());
    assert_eq!(last.status, 422);
}
