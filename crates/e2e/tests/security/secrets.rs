//! E44: what people type and what opens doors is in no log, no page of anybody else, no journal and not readable in the
//! database file.

use std::path::Path;
use std::time::Duration;

use blance_e2e::{OPERATOR_PASSWORD, PASSWORD, Slot, Stack};
use blance_testkit::{Answer, ApiError, authenticator_code, eventually};
use http::Method;
use serde_json::json;

use crate::cast::{BOT, Desk, bytes_of, call, http, make_key, nobody, owner_of_everything};

/// Words that can be nothing else.
const PROMPT: &str = "zq-prompt-7f3a kucing saya bernama Mochi";
const SYSTEM: &str = "zq-system-91bd";
const REPLY: &str = "zq-reply-55ce meong";
const WRONG: &str = "zq-wrong-password-2d";
const NEW: &str = "zq new password 88 kopi";
const PHONE: &str = "081234509876";

/// A thing that must not be found, with a name for the message.
struct Canary {
    name: &'static str,
    text: String,
}

struct Search {
    all: Vec<Canary>,
}

impl Search {
    fn hide(&mut self, name: &'static str, text: impl Into<String>) {
        let text = text.into();
        assert!(text.len() > 5, "{name} is too short to be found: {text}");
        self.all.push(Canary { name, text });
    }

    fn look(&self, place: &str, bytes: &[u8]) {
        if let Some(found) = self.find(bytes) {
            panic!("{found}, in {place}");
        }
    }

    /// The first thing that stands there, as it is or as a form, an address, a page, JSON or a header writes it.
    fn find(&self, bytes: &[u8]) -> Option<String> {
        self.all.iter().flat_map(|canary| ways_to_write(&canary.text).map(move |text| (canary.name, text))).find_map(
            |(name, text)| {
                let at = bytes.windows(text.len()).position(|window| window == text.as_bytes())?;
                let around = &bytes[at.saturating_sub(80)..(at + text.len() + 40).min(bytes.len())];
                Some(format!("{name} stands there: {}", String::from_utf8_lossy(around)))
            },
        )
    }
}

fn ways_to_write(text: &str) -> impl Iterator<Item = String> {
    let form: String = url::form_urlencoded::byte_serialize(text.as_bytes()).collect();
    let json = serde_json::to_string(text).unwrap();
    let hex: String = text.bytes().map(|byte| format!("{byte:02x}")).collect();
    let page = text.replace('&', "&amp;").replace('@', "&#64;");
    // In base64 the end changes with what follows, and the whole with what stands before: this finds it at the start.
    let mut base64 = data_encoding::BASE64.encode(text.as_bytes());
    base64.truncate(text.len() / 3 * 4);
    let all = [form.replace('+', "%20"), form, json.trim_matches('"').to_owned(), hex, page, base64, text.to_owned()];
    let all: std::collections::BTreeSet<String> = all.into_iter().filter(|way| way.len() > 5).collect();
    all.into_iter()
}

/// The search itself: whatever way a secret is written, it is found, and a page without one is clean.
#[test]
fn e44_a_secret_is_found_in_every_way_to_write_it() {
    let mut search = Search { all: Vec::new() };
    search.hide("a password", "kopi & \"gula\" @ rumah");
    for place in [
        r#"{"password":"kopi & \"gula\" @ rumah"}"#,
        "login=rina&password=kopi+%26+%22gula%22+%40+rumah&go=1",
        "/login?password=kopi%20%26%20%22gula%22%20%40%20rumah",
        "6b6f706920262022",
        "Basic a29waSAmICJndWxhIiBAIHJ1bWFo",
    ] {
        let is_whole = !place.starts_with("6b");
        assert_eq!(search.find(place.as_bytes()).is_some(), is_whole, "{place}");
    }
    assert_eq!(search.find(b"kopi & gula"), None);
}

/// Every file in a folder and below it, with its size.
fn files_below(folder: &Path) -> Vec<(String, u64)> {
    let (mut found, mut open) = (Vec::new(), vec![folder.to_owned()]);
    while let Some(next) = open.pop() {
        for entry in std::fs::read_dir(next).unwrap().map(Result::unwrap) {
            let (path, about) = (entry.path(), entry.metadata().unwrap());
            if about.is_dir() {
                open.push(path);
            } else {
                found.push((path.strip_prefix(folder).unwrap().to_str().unwrap().to_owned(), about.len()));
            }
        }
    }
    found
}

#[tokio::test]
async fn e44_no_secret_and_no_word_of_a_customer_is_in_a_log_a_page_or_the_file() {
    let stack = Stack::start().await;
    let mut search = Search { all: Vec::new() };
    let mut rina = owner_of_everything(&stack, "rina", 77_123_456).await;
    search.hide("the password", PASSWORD);
    search.hide("a key", &rina.key_secret);
    search.hide("a personal token", &rina.token_secret);
    search.hide("the token of a device", &rina.device_token);
    search.hide("the address", &rina.person.buyer.email);
    for (name, value) in &rina.visitor.cookies {
        if name.contains("session") {
            search.hide("the session", value);
        }
    }

    // Questions that end well, badly and not at all.
    let ask = json!({"model": "small-1", "max_tokens": 200, "stream": true, "system": SYSTEM,
        "metadata": {"user_id": "zq-metadata-of-a-program"}, "messages": [{"role": "user", "content": PROMPT}]});
    search.hide("a prompt", PROMPT);
    search.hide("a system prompt", SYSTEM);
    search.hide("metadata", "zq-metadata-of-a-program");
    search.hide("an answer", REPLY);
    let messages = format!("{}/v1/messages", stack.api);
    stack.outside.model.next(Answer::text(REPLY));
    assert!(call(Method::POST, &messages, &rina.key_secret, Some(&ask)).await.text.contains("zq-reply"));
    let repeats = format!("zq-error-of-a-maker: messages.0 has {PROMPT}");
    stack.outside.model.next(Answer::error(ApiError::invalid(&repeats)));
    assert_eq!(call(Method::POST, &messages, &rina.key_secret, Some(&ask)).await.status, 400);
    stack.outside.model.next(Answer::error(ApiError::bad_key()));
    call(Method::POST, &messages, &rina.key_secret, Some(&ask)).await;
    stack.outside.model.next(Answer::text(REPLY).cut_after(4));
    call(Method::POST, &messages, &rina.key_secret, Some(&ask)).await;
    let mut odd = ask.clone();
    odd["zq-field-of-a-program"] = json!("zq-value-of-a-field");
    odd["max_tokens"] = json!("zq-limit-as-text");
    call(Method::POST, &messages, &rina.key_secret, Some(&odd)).await;
    search.hide("the value of an unknown field", "zq-value-of-a-field");
    search.hide("a wrong limit", "zq-limit-as-text");
    for (header, value) in [
        ("x-api-key", "sk-blc-zqwrongkey00000000000000000000000000000"),
        ("authorization", "Bearer zq-bearer-that-is-wrong"),
    ] {
        http().post(&messages).header(header, value).body(ask.to_string()).send().await.unwrap();
        search.hide("a wrong key", value.trim_start_matches("Bearer "));
    }

    // A wrong password, the right one in the field of the name, a reset, another password, a second factor.
    let mut other = stack.visitor();
    for (login, password) in [("rina", WRONG), ("zq-name-that-nobody-has", WRONG), (NEW, WRONG)] {
        other.get("/login").await;
        other.send("/login", &[("login", login), ("password", password)]).await;
    }
    search.hide("a wrong password", WRONG);
    search.hide("a new password", NEW);
    search.hide("a name that nobody has", "zq-name-that-nobody-has");
    other.get("/forgot").await;
    other.send("/forgot", &[("email", &rina.person.buyer.email)]).await;
    let mails = || stack.outside.mail.mails_to(&rina.person.buyer.email);
    let link = eventually(Duration::from_secs(20), || async {
        mails().iter().flat_map(blance_testkit::Mail::links).find(|link| link.contains("/reset?t="))
    });
    let link = link.await;
    search.hide("the link of a reset", link.split("t=").nth(1).unwrap());
    let got = other.get(&link).await;
    other.follow(got).await;
    assert_eq!(other.send("/reset", &[("password", NEW)]).await.status, 303);
    rina.visitor = stack.visitor();
    rina.visitor.get("/login").await;
    assert_eq!(rina.visitor.send("/login", &[("login", "rina"), ("password", NEW)]).await.status, 303);
    rina.visitor.get("/app/account/2fa").await;
    let got = rina.visitor.send("/app/account/2fa/start", &[]).await;
    let secret = rina.visitor.follow(got).await.text("#secret");
    let code = authenticator_code(&secret, stack.now());
    let page = rina.visitor.send("/app/account/2fa/finish", &[("code", &code)]).await;
    search.hide("the second factor", secret.replace(' ', ""));
    let recovery = page.text(".recovery li");
    search.hide("a recovery code", &recovery);

    // Money: a phone number for a wallet, a code for credit, and what the providers know us by.
    rina.visitor.get("/app/money").await;
    let fields = [("amount", "50000"), ("method", "OVO"), ("phone", PHONE)];
    let paid = rina.visitor.send("/app/money", &fields).await;
    assert_eq!(paid.status, 303, "{}", paid.words());
    search.hide("a phone number", PHONE);
    search.hide("a phone number in another form", &PHONE[1..]);
    let top_up = stack.top_up_code(25_000).await;
    rina.visitor.get("/app/money").await;
    assert_eq!(rina.visitor.send("/app/money/redeem", &[("code", &top_up)]).await.status, 303);
    search.hide("a top-up code", &top_up);
    search.hide("a top-up code without hyphens", top_up.replace('-', "").trim_start_matches("BLC"));

    // Secrets of the service.
    let settings = std::fs::read_to_string(stack.folder().join("core.env")).unwrap();
    let setting = |name: &str| {
        let line = settings.lines().find(|line| line.starts_with(name)).unwrap_or_else(|| panic!("{name}"));
        line.split_once('=').unwrap().1.trim_matches('\'').to_owned()
    };
    search.hide("the master key", setting("CORE_MASTER_KEYS").rsplit(':').next().unwrap());
    search.hide("the key of a payment provider", setting("TRIPAY_API_KEY"));
    search.hide("the signing key of a payment provider", setting("TRIPAY_PRIVATE_KEY"));
    search.hide("the key of the crypto provider", setting("OXAPAY_MERCHANT_KEY"));
    search.hide("the password of the bot", BOT);
    search.hide("the key of a model provider", stack.outside.model.key());
    let mut wati = Desk::open(&stack, "wati", "owner").await;
    let provider = format!("/service/providers/{}", stack.model.clone().unwrap().0.id.0);
    let added = [("label", "second"), ("key", "sk-ant-zq-second-key-0123456789")];
    assert_eq!(wati.act(&format!("{provider}/keys/new"), &added).await.status, 303);
    search.hide("a new key of a model provider", added[1].1);
    search.hide("the password of an operator", OPERATOR_PASSWORD);
    search.hide("the second factor of an operator", wati.secret.replace(' ', ""));
    for value in wati.visitor.cookies.values().filter(|value| value.len() > 20) {
        search.hide("the session of an operator", value);
    }
    let _ = make_key(&mut rina.visitor, "another", "25000").await;

    // What the pages of the operators show: everything about the customer but the secrets. The address stands masked.
    let customer = format!("/customers/{}", rina.person.buyer.id);
    let order = stack.db.one::<String>("SELECT id FROM orders WHERE channel = 'OVO' OR method = 'OVO' LIMIT 1").await;
    let keys = format!("{customer}?tab=keys");
    let requests: Vec<String> = {
        let all = stack.db.one::<String>("SELECT group_concat(public_id) FROM requests").await;
        all.split(',').map(|id| format!("/log/{id}")).collect()
    };
    let mut pages: Vec<String> = [
        "/",
        "/customers",
        "/log",
        "/log/audit",
        "/log/credit",
        "/log/privacy",
        "/money",
        "/money/codes",
        "/money/unknown",
        "/service/providers",
        "/service/models",
        "/service/switches",
        "/service/settings",
        "/service/health",
        "/operators",
        "/me",
    ]
    .map(str::to_owned)
    .to_vec();
    pages.extend([customer, keys, provider, format!("/money/{order}")]);
    pages.extend(requests);
    let is_a_file = |path: &str| path.starts_with("/assets/") || path.contains('.');
    for address in blance_e2e::addresses_of("ops").into_iter().filter(|a| a.is_page && !a.path.contains('{')) {
        let is_the_way_in = ["/invite", "/login", "/login/code", "/setup-2fa", "/service"].contains(&&*address.path);
        if !is_a_file(&address.path) && !is_the_way_in && !pages.contains(&address.path) {
            pages.push(address.path);
        }
    }
    for path in pages {
        let got = wati.visitor.get(&path).await;
        // These are about a payment or a stop that their address names.
        let needs_more =
            ["/money/unknown/assign", "/money/unknown/settle", "/service/switches/new", "/service/switches/lift"];
        assert!(got.status == 200 || needs_more.contains(&path.as_str()), "{path}: {}", got.status);
        // Whoever opens the page of a customer sees the address there, and the log says who has looked.
        let shows_contact = path.starts_with("/customers/") || path == format!("/money/{order}");
        let without = |word: &str, body: String| if shows_contact { body.replace(word, "") } else { body };
        let body = without(&PHONE[1..], without(PHONE, without(&rina.person.buyer.email, got.body)));
        search.look(&format!("the operators' page {path}"), body.as_bytes());
    }
    // Pages of the customer show their own address and nothing that opens a door.
    let own = &rina.person.buyer.email;
    let mut read = 0;
    for (_, route) in blance_web::pages().list().iter().filter(|(method, _)| method == Method::GET) {
        if ["/app/live", "/app/account/export.zip"].contains(route) {
            continue;
        }
        let path = crate::strangers::with_things_of(&rina, route);
        let got = rina.visitor.get(&path).await;
        assert!(got.status < 500, "{path}: {}", got.words());
        read += usize::from(got.status == 200);
        let without = got.body.replace(own, "").replace(PHONE, "").replace(&PHONE[1..], "");
        // The page of a key that was made a moment ago shows it, to its owner: that is what it is for.
        search.look(&format!("the page {path}"), without.replace(&rina.key_secret, "").as_bytes());
    }
    assert!(read >= 30, "{read} pages were read");
    let [_, ops, _] = stack.listeners(Slot::Blue);
    let numbers = http().get(format!("{ops}/metrics")).send().await.unwrap().text().await.unwrap();
    search.look("the measurements", numbers.as_bytes());
    assert!(!numbers.contains("rina") && !numbers.contains("usr_") && !numbers.contains("key_"));

    let copy = stack.folder().join("copy/blance.db");
    stack.command(Slot::Blue, &["backup-into", copy.to_str().unwrap()]).await.good();

    // Everything that a stopped server leaves behind.
    call(Method::GET, &format!("{}/api/v1/requests/{}", stack.site, nobody()), &rina.token_secret, None).await;
    stack.stop(Slot::Blue).await;
    let log = stack.log_text();
    assert!(log.lines().count() > 5, "the server writes a log");
    search.look("the log", log.as_bytes());
    for word in ["203.0.113.7", "rina", "Mozilla"] {
        assert!(!log.contains(word), "{word} stands in the log");
    }
    // Every file it has made: the database, the copy for the backup, the journal. Mails that have been sent keep nothing
    // readable; an address and a phone number are sealed. Only the settings hold secrets, and nobody but the server reads
    // them.
    let files = files_below(stack.folder());
    let size =
        |start: &str| files.iter().filter(|(name, _)| name.starts_with(start)).map(|(_, size)| size).sum::<u64>();
    assert!(size("blance.db") > 100_000 && size("copy/blance.db") > 100_000, "{files:?}");
    for (name, _) in files.iter().filter(|(name, _)| name != "core.env") {
        search.look(name, &bytes_of(stack.folder(), name));
    }
}

#[tokio::test]
async fn e04_seven_days_after_closing_nothing_in_the_file_says_who_it_was() {
    const NAME: &str = "zulkarnaen7731";
    const TELEGRAM: i64 = 7_731_773_177;
    let stack = Stack::start().await;
    let mut gone = owner_of_everything(&stack, NAME, TELEGRAM).await;
    // Another browser of theirs, somewhere else.
    gone.visitor = stack.visitor();
    let other = owner_of_everything(&stack, "rina", 88_123_456).await;
    let own = "Mozilla/5.0 (warungkopi) Firefox/146.0";
    gone.visitor.headers.push(("x-test-ip", "192.0.2.77".to_owned()));
    gone.visitor.headers.retain(|(name, _)| *name != "user-agent");
    gone.visitor.headers.push(("user-agent", own.to_owned()));
    gone.visitor.sign_in(&gone.person).await;
    gone.visitor.get("/app/money").await;
    let fields = [("amount", "50000"), ("method", "OVO"), ("phone", PHONE)];
    assert_eq!(gone.visitor.send("/app/money", &fields).await.status, 303);
    let ask = format!("{}/v1/messages", stack.api);
    let request = http().post(&ask).bearer_auth(&gone.key_secret).header("x-test-ip", "192.0.2.78");
    let request = request.header("content-type", "application/json").header("user-agent", "warungkopi-app/1");
    assert_eq!(request.body(crate::cast::question("Hi").to_string()).send().await.unwrap().status(), 200);

    // The export holds what belongs to one of them.
    let file = {
        let cookies: Vec<String> = gone.visitor.cookies.iter().map(|(name, value)| format!("{name}={value}")).collect();
        let request = http().get(format!("{}/app/account/export.zip", stack.site)).header("cookie", cookies.join("; "));
        request.send().await.unwrap().bytes().await.unwrap()
    };
    assert!(file.starts_with(b"PK"), "{}", String::from_utf8_lossy(&file));
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(file)).unwrap();
    let mut text = String::new();
    for number in 0..archive.len() {
        std::io::Read::read_to_string(&mut archive.by_index(number).unwrap(), &mut text).unwrap();
    }
    for mine in [NAME, &gone.key, &gone.order, &gone.request, &gone.device, &gone.token] {
        assert!(text.contains(mine), "{mine} is missing in the export");
    }
    for theirs in ["rina", &other.key, &other.order, &other.request, &other.device, &other.token, &other.session] {
        assert!(!text.contains(theirs), "{theirs} stands in the export of somebody else");
    }
    for secret in [&gone.key_secret, &gone.token_secret, &gone.device_token] {
        assert!(!text.contains(secret.as_str()), "a secret stands in the export");
    }

    gone.visitor.get("/app/account/close").await;
    let page = gone.visitor.send("/app/account/close", &[("credit", "give")]).await;
    assert_eq!((page.status, page.text("h1").as_str()), (200, "Your account is closed"), "{}", page.words());
    let told = call(Method::POST, &ask, &gone.key_secret, Some(&crate::cast::question("Hi"))).await;
    assert_ne!(told.status, 200, "a key of a closed account");
    // What the search at the end looks for can be found while it is there.
    let number = &TELEGRAM.to_be_bytes()[3..];
    let there = |name: &str| bytes_of(stack.folder(), name).windows(number.len()).any(|part| part == number);
    assert!(there("blance.db") || there("blance.db-wal"));
    let user = gone.person.buyer.user.0;
    let state = format!("SELECT state FROM users WHERE id = {user}");
    assert_eq!(stack.db.one::<String>(&state).await, "closing");
    stack.advance(Duration::from_secs(8 * 24 * 3600)).await;
    // The payments that were open are over first, then the job that comes every hour finds the account.
    let begin = std::time::Instant::now();
    while stack.db.one::<String>(&state).await != "erased" {
        stack.advance(Duration::from_secs(1800)).await;
        if begin.elapsed() > Duration::from_secs(60) {
            let orders = "SELECT group_concat(state || ' ' || coalesce(last_error, '')) || (SELECT state_reason || close_after FROM users WHERE state = 'closing') FROM orders";
            panic!("still here at {}: {}", stack.now().get(), stack.db.one::<String>(orders).await);
        }
    }
    // The last mail still has to go.
    let waiting = "SELECT count(*) FROM outbox WHERE facts_enc IS NOT NULL AND channel = 'email'";
    eventually(Duration::from_secs(40), || async { stack.db.one::<i64>(waiting).await == 0 }).await;
    stack.db.is_sound().await;
    stack.stop(Slot::Blue).await;
    stack.db.store.checkpoint().await.unwrap();
    let names = files_below(stack.folder()).into_iter().map(|(name, _)| name).filter(|name| name != "core.env");
    let names: Vec<String> = names.collect();
    assert!(names.iter().any(|name| name == "journal/closed.jsonl") && names.len() >= 4, "{names:?}");
    for name in &names {
        let raw = bytes_of(stack.folder(), name);
        let file = raw.to_ascii_lowercase();
        for personal in [NAME, "warungkopi", "192.0.2.77", "192.0.2.78", PHONE, &PHONE[1..], "7731773177"] {
            let found = file.windows(personal.len()).position(|part| part == personal.as_bytes());
            let around = found.map(|at| String::from_utf8_lossy(&file[at.saturating_sub(60)..at + 60]).into_owned());
            assert_eq!(around, None, "{personal} is still in {name}");
        }
        // The file keeps a whole number as its last bytes, not as digits.
        let number = &TELEGRAM.to_be_bytes()[3..];
        assert!(!raw.windows(number.len()).any(|part| part == number), "the number in Telegram is still in {name}");
    }
    assert!(!stack.log_text().contains(NAME));
    let doctor = stack.command_aside(stack.folder(), &["doctor", "--json"]).await;
    assert_eq!(doctor.json()["ok"], true, "{}", doctor.out);
    stack.command_aside(stack.folder(), &["audit", "verify"]).await.good();
}
