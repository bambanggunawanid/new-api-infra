//! PAR-347 to PAR-360: how everything is said. One test reads every template, page of the docs, mail, sentence of the bot,
//! of the command line, of the desktop app and of the errors, and names each place that breaks a rule.

use std::path::{Path, PathBuf};

use blance_shapes::codes::{ALL, Door};
use blance_site::{Around, Trouble};

use crate::common::Plan;

/// One text that somebody reads.
struct Said {
    file: String,
    words: String,
    /// A heading or the words on a button.
    is_label: bool,
    is_button: bool,
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn files(folder: &Path, end: &str, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    let mut entries: Vec<PathBuf> = entries.map(|entry| entry.unwrap().path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            files(&path, end, out);
        } else if path.to_str().unwrap().ends_with(end) {
            out.push(path);
        }
    }
}

/// Takes `open … close` out and gives what stood inside.
fn take(text: &str, open: &str, close: &str) -> (String, Vec<String>) {
    let (mut left, mut inside) = (String::new(), Vec::new());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once(open) {
        let (within, after) = after.split_once(close).unwrap_or((after, ""));
        left += before;
        left.push('\u{1}');
        inside.push(within.to_owned());
        rest = after;
    }
    (left + rest, inside)
}

/// What stands in quotes in a piece of code.
fn quoted(code: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut letters = code.chars().peekable();
    while let Some(letter) = letters.next() {
        // A quote as a letter of its own: '"'
        if letter == '\'' && letters.peek() == Some(&'"') {
            letters.next();
            continue;
        }
        if letter != '"' {
            continue;
        }
        let mut words = String::new();
        while let Some(letter) = letters.next() {
            match letter {
                '"' => break,
                '\\' => match letters.next() {
                    // A sentence that goes on in the next line of the code.
                    Some('\n') => while letters.next_if(|c| c.is_whitespace()).is_some() {},
                    Some('n') => words.push('\n'),
                    Some(other) => words.push(other),
                    None => break,
                },
                other => words.push(other),
            }
        }
        out.push(words);
    }
    out
}

/// A name in the code is no text: it has no space and no capital letter.
fn is_said(words: &str) -> bool {
    let first = words.trim().chars().next();
    words.contains(|c: char| c.is_lowercase())
        && first.is_some_and(|c| c.is_uppercase() || (words.contains(' ') && !words.contains("is-")))
}

fn of_template(file: &str, text: &str, out: &mut Vec<Said>) {
    let (text, _) = take(text, "{#", "#}");
    // The buttons and headings, with the words that an expression in them can give.
    for (open, close, is_button) in [
        ("<button", "</button>", true),
        ("<a class=\"button", "</a>", true),
        ("<a class=\"{{ classes(\"button", "</a>", true),
        ("<h1", "</h1>", false),
        ("<h2", "</h2>", false),
        ("<h3", "</h3>", false),
    ] {
        for inside in take(&text, open, close).1 {
            let (plain, code) = take(&inside, "{{", "}}");
            let (plain, more) = take(&plain, "{%", "%}");
            let texts = plain.split(['<', '>', '\u{1}']).map(str::to_owned).filter(|t| !t.contains("=\""));
            let all = texts.chain(code.iter().chain(&more).flat_map(|code| quoted(code)));
            let label = |words: String| Said { file: file.to_owned(), words, is_label: true, is_button };
            out.extend(all.filter(|words| is_said(words) && !words.contains("class")).map(label));
        }
    }
    let plain = |words: String| Said { file: file.to_owned(), words, is_label: false, is_button: false };
    let (text, code) = take(&text, "{{", "}}");
    let (text, more) = take(&text, "{%", "%}");
    out.extend(code.iter().chain(&more).flat_map(|code| quoted(code)).filter(|words| is_said(words)).map(plain));
    for name in ["aria-label=\"", "placeholder=\"", "title=\"", "alt=\""] {
        out.extend(take(&text, name, "\"").1.into_iter().filter(|words| is_said(words)).map(plain));
    }
    let (text, _) = take(&text, "<", ">");
    out.extend(text.split('\u{1}').filter(|words| is_said(words)).map(|words| plain(words.to_owned())));
}

fn of_markdown(file: &str, text: &str, out: &mut Vec<Said>) {
    let (text, _) = take(text, "{#", "#}");
    let (text, _) = take(&text, "```", "```");
    let (text, code) = take(&text, "{%", "%}");
    let (text, _) = take(&text, "{{", "}}");
    assert!(code.iter().all(|code| !code.contains("```")), "{file}");
    for line in text.lines().filter(|line| !line.starts_with("group = ")) {
        // What stands in code is written as programs want it.
        let (words, _) = take(line, "`", "`");
        let is_label = words.starts_with('#') || words.starts_with("title = ");
        let words = words.trim_start_matches(['#', ' ']).trim_start_matches("title = ").trim_matches('"').to_owned();
        out.push(Said { file: file.to_owned(), words, is_label, is_button: false });
    }
}

fn of_code(file: &str, text: &str, out: &mut Vec<Said>) {
    let text = text.split("#[cfg(test)]").next().unwrap();
    let is_remark =
        |line: &&str| line.trim_start().starts_with("//") || line.contains("reason = \"") || line.contains("tracing::");
    let code: String = text.lines().filter(|line| !is_remark(line)).map(|line| format!("{line}\n")).collect();
    let is_sql = |words: &String| {
        ["SELECT ", "INSERT ", "UPDATE ", "DELETE ", "WITH ", "CREATE "].iter().any(|sql| words.starts_with(sql))
    };
    let all = quoted(&code).into_iter().filter(|words| is_said(words) && words.contains(' ') && !is_sql(words));
    out.extend(all.map(|words| Said { file: file.to_owned(), words, is_label: false, is_button: false }));
}

/// Every `"message": "…"` of an answer that stands in the settings of nginx.
fn of_nginx(file: &str, text: &str, out: &mut Vec<Said>) {
    let all = ["\"message\":\"", "\"error_description\":\""].into_iter().flat_map(|open| take(text, open, "\"").1);
    out.extend(all.map(|words| Said { file: file.to_owned(), words, is_label: false, is_button: false }));
}

/// Everything that customers and operators read.
fn everything() -> Vec<Said> {
    let root = root();
    let mut out = Vec::new();
    let mut add = |folder: &str, end: &str, of: fn(&str, &str, &mut Vec<Said>)| {
        let mut all = Vec::new();
        files(&root.join(folder), end, &mut all);
        assert!(!all.is_empty(), "{folder} has no {end}");
        for path in all {
            let name = path.strip_prefix(&root).unwrap().to_str().unwrap().to_owned();
            of(&name, &std::fs::read_to_string(&path).unwrap(), &mut out);
        }
    };
    for templates in ["web", "ops", "ui", "site"] {
        add(&format!("crates/{templates}/templates"), ".html", of_template);
    }
    add("crates/site/content", ".md", of_markdown);
    for ending in [".en.txt", ".ops.txt"] {
        add("crates/accounts/templates/mail", ending, of_template);
    }
    add("crates/ui/templates", ".txt", of_template);
    add("deploy/compose/edge/pages", ".html", of_template);
    for code in [
        "bot/src",
        "cli/src",
        "desktop/src",
        "client/src",
        "accounts/src",
        "pay/src",
        "relay/src",
        "shapes/src",
        "web/src",
        "ops/src",
        "api/src",
        "common/src",
        "ctl/src",
        "money/src",
        "server/src",
        "site/src",
        "store/src",
        "tiles/src",
        "ui/src",
        "vault/src",
        "views/src",
        "wire/src",
    ] {
        add(&format!("crates/{code}"), ".rs", of_code);
    }
    // What the scripts of the pages say.
    for scripts in ["ui/static/js", "web/static", "site/static"] {
        add(&format!("crates/{scripts}"), ".js", of_code);
    }
    // What nginx answers when the server does not.
    for door in ["edge", "ops"] {
        add(&format!("deploy/compose/{door}"), ".conf", of_nginx);
    }
    let landing: toml::Value = toml::from_str(include_str!("../../content/landing.toml")).unwrap();
    each_text(&landing, "", &mut |place, words| {
        let is_button = place.contains("/buttons/") || place.ends_with("/primary") || place.ends_with("/action");
        let is_label = is_button || place.ends_with("/title");
        // A sample of code, and what a model answers in the example.
        if !place.ends_with("/diff") && !place.ends_with("/code") && !place.contains("/answer/says") {
            let file = format!("crates/site/content/landing.toml {place}");
            out.push(Said { file, words: words.to_owned(), is_label, is_button });
        }
    });
    out
}

fn each_text(value: &toml::Value, place: &str, act: &mut impl FnMut(&str, &str)) {
    match value {
        toml::Value::String(words) => act(place, words),
        toml::Value::Array(all) => all.iter().for_each(|one| each_text(one, place, act)),
        toml::Value::Table(all) => all.iter().for_each(|(name, one)| each_text(one, &format!("{place}/{name}"), act)),
        _ => {}
    }
}

/// Whether these words stand in the text as words of their own.
fn has(text: &str, words: &str) -> bool {
    let is_edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric() && c != '_' && c != '-' && c != '/');
    text.match_indices(words)
        .any(|(at, _)| is_edge(text[..at].chars().next_back()) && is_edge(text[at + words.len()..].chars().next()))
}

/// What only operators read: the prices of model makers are in dollars, and the way from the old gateway.
const OPERATORS: [&str; 8] = [
    "crates/bot/src/ops/",
    "crates/ops/",
    "crates/ctl/",
    "crates/server/",
    "crates/store/src/settings.rs",
    "crates/accounts/src/house/catalogue/",
    "crates/accounts/src/house/import/",
    "crates/relay/src/presets.rs",
];

/// Names that keep their capital letter in the middle of a sentence: pages, companies, days, and what is a name itself.
const NAMES: &str = include_str!("names.txt");

#[test]
fn par_347_to_360_everything_is_said_as_the_rules_want_it() {
    let all = everything();
    assert!(all.len() > 3_000 && all.iter().filter(|said| said.is_button).count() > 120, "{}", all.len());
    let names: Vec<&str> = NAMES.split_whitespace().collect();
    let mut wrong = Vec::new();
    for said in &all {
        let words = said.words.replace('\u{a0}', " ").replace("&amp;", "&");
        let small = words.to_lowercase();
        let ours = OPERATORS.iter().any(|place| said.file.starts_with(place));
        let mut says = |rule: &str, what: &str| {
            wrong.push(format!("{rule}: {what} in {}: {}", said.file, words.trim().replace('\n', " ")));
        };

        // PAR-347: plain and calm.
        for loud in [
            "simply",
            "seamless",
            "seamlessly",
            "powerful",
            "effortless",
            "effortlessly",
            "blazing",
            "amazing",
            "awesome",
            "world-class",
            "cutting-edge",
            "revolutionary",
            "leverage",
            "supercharge",
            "oops",
            "whoops",
        ] {
            if has(&small, loud) {
                says("PAR-347", loud);
            }
        }
        let loud = words.match_indices('!').any(|(at, _)| {
            let (before, after) = (words[..at].chars().next_back(), words[at + 1..].chars().next());
            before.is_some_and(char::is_alphanumeric) && after.is_none_or(char::is_whitespace)
        });
        if loud {
            says("PAR-347", "an exclamation mark");
        }

        // PAR-349: a button names what it does.
        let label = words.trim();
        for empty in
            ["Submit", "OK", "Ok", "Okay", "Get started", "Learn more", "Click here", "Read more", "Here", "Yes", "Go"]
        {
            if said.is_button && label == empty {
                says("PAR-349", empty);
            }
        }

        // PAR-350: capital letters begin a sentence and a name, nothing else.
        if said.is_label {
            let mut begins = true;
            for word in label.split(' ') {
                let bare = word.trim_matches(|c: char| !c.is_alphanumeric());
                let is_capital = bare.chars().next().is_some_and(char::is_uppercase);
                let is_name = names.contains(&bare) || bare.chars().all(|c| !c.is_lowercase());
                if is_capital && !begins && !is_name {
                    says("PAR-350", bare);
                }
                begins = word.ends_with(['.', '?', ':', ',', '\u{1}']) || word.is_empty();
            }
        }
        for (never, instead) in [
            ("email", "e-mail"),
            ("emails", "e-mails"),
            ("E-Mail", "E-mail"),
            ("Email", "E-mail"),
            ("log in to", "sign in to"),
            ("please log in", "sign in"),
            ("Log in", "Sign in"),
            ("log out", "sign out"),
            ("Log out", "Sign out"),
            ("Models & pricing", "Models and pricing"),
        ] {
            if has(&words, never) && !(ours && never.contains("log")) {
                says("PAR-350", &format!("{never}, not {instead}"));
            }
        }

        // PAR-351: one word for one thing.
        for (never, unless) in [
            ("quota", ""),
            ("voucher", ""),
            ("budget", "thinking budget"),
            ("api token", ""),
            ("usd credit", ""),
            ("spending limit", ""),
            ("spend limit", "our spend limit"),
            ("credit limit", ""),
            ("limit of the key", ""),
        ] {
            // Words that somebody may type into a search are no text.
            let is_typed = ["ops/src/find.rs", "views/src/find.rs", "docs/search.rs"];
            if !is_typed.iter().any(|end| said.file.ends_with(end))
                && has(&small, never)
                && (unless.is_empty() || !small.contains(unless))
                // What we may spend at a provider is a limit, and no cap of a key.
                && !(ours && never.contains("limit"))
            {
                says("PAR-351", never);
            }
        }

        // PAR-352: "Add credit" is what buying is called.
        for never in ["buy credits", "add credits", "add funds", "recharge", "top up now", "top up your", "purchase"] {
            if has(&small, never) {
                says("PAR-352", never);
            }
        }

        // PAR-356: rupiah only. The operators' prices of model makers are the one place for dollars.
        let dollars = words.match_indices('$').any(|(at, _)| words[at + 1..].starts_with(|c: char| c.is_ascii_digit()));
        if !ours && (dollars || ["US$", "USD", "dollar", "dollars"].iter().any(|word| has(&words, word))) {
            says("PAR-356", "dollars");
        }

        // PAR-193: nothing ever passes a cap or a balance, so no text says that something could.
        for sentence in small.split(['.', '\n']) {
            let speaks_of_it = ["cap", "caps", "balance"].iter().any(|word| has(sentence, word));
            let goes_past = [
                "exceed",
                "exceeds",
                "go over",
                "goes over",
                "went over",
                "a little over",
                "slightly over",
                "overshoot",
                "overspend",
                "pass its",
                "pass the",
                "passes its",
                "passes the",
                "past its",
                "past the",
                "negative",
                "below zero",
            ];
            let past = goes_past.iter().find(|word| has(sentence, word));
            let denies = ["never", "no", "cannot", "not", "nobody", "nothing", "neither", "without"];
            // The list of changes tells how it was before.
            let is_told = speaks_of_it && !said.file.ends_with("changelog.md");
            // The second line of a picture: "No key can spend / past its cap."
            let is_told = is_told && !(said.file.ends_with("site/src/machine.rs") && small == "past its cap.");
            if let (true, Some(past), false) = (is_told, past, denies.iter().any(|word| has(sentence, word))) {
                says("PAR-193", past);
            }
        }

        // PAR-357: customers read our words, and never what the service is made of.
        for name in ["new-api", "newapi", "one-api", "nginx", "sqlite", "axum", "hyper", "upstream"] {
            // `server-timing` is a header for programs.
            if !ours && has(&small, name) && !small.contains(";dur=") {
                says("PAR-357", name);
            }
        }

        // PAR-358, PAR-359: nothing that nobody can prove, and nothing that the service does not do.
        for claim in [
            "uptime",
            "trusted by",
            "testimonial",
            "customers love",
            "99.9%",
            "99,9%",
            "key rotation",
            "rotates your keys",
            "response time",
            "pay as you go",
            "pay-as-you-go",
            "never see it again",
            "never see this key again",
        ] {
            if has(&small, claim) {
                says("PAR-358", claim);
            }
        }
    }
    assert!(wrong.is_empty(), "{} places\n{}", wrong.len(), wrong.join("\n"));
}

/// PAR-348: what happened, what happened to the money, what to do now.
#[tokio::test]
async fn par_348_an_error_says_what_became_of_the_money_and_what_to_do() {
    let service = Plan::default().open().await;
    // A text that is not published yet has nothing to do with anybody's money.
    for what in Trouble::ALL.into_iter().filter(|what| !matches!(what, Trouble::NotYet)) {
        let response = service.site.trouble(what, Around::default());
        let body = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let says = blance_ui::check::reading(std::str::from_utf8(&body).unwrap());
        let says = says.split("\n# ").nth(1).unwrap();
        let money = ["charged", "balance", "adding credit"].iter().any(|word| says.contains(word));
        assert!(money && says.matches('.').count() >= 2, "{what:?}: {says}");
    }
    for code in ALL {
        let info = code.info();
        for words in [info.says, info.fix] {
            let first = words.chars().next().unwrap();
            assert!(first.is_uppercase() && words.ends_with('.') && words.contains(' '), "{}: {words}", info.code);
        }
        assert_ne!(info.says, info.fix, "{}", info.code);
        // Whoever pays and is refused hears that nothing was taken, or that there is nothing to pay.
        assert!(info.http != 502 && info.http != 504, "{}", info.code);
        assert!(info.door == Door::Pages || !info.says.contains("internal"), "{}", info.code);
    }
}

/// PAR-360: English is the language of the pages, and says so. Mails and the bot have both (their crates prove it).
#[test]
fn par_360_every_page_says_that_it_is_in_english() {
    let mut all = Vec::new();
    for folder in [
        "crates/ui/templates",
        "crates/web/templates",
        "crates/ops/templates",
        "crates/site/templates",
        "deploy/compose",
    ] {
        files(&root().join(folder), ".html", &mut all);
    }
    let whole: Vec<_> = all.iter().filter(|p| std::fs::read_to_string(p).unwrap().contains("<html")).collect();
    assert!(whole.len() >= 4, "{whole:?}");
    for path in whole {
        let text = std::fs::read_to_string(path).unwrap();
        assert!(text.contains("<html lang=\"en\"") || text.contains("language|default(\"en\")"), "{}", path.display());
    }
}
