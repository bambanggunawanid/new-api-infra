//! The ways through the console that the runbook describes, pressed word by word: what stands in bold must be visible on the
//! very page to which the words before it have led. Without this a word could stand anywhere in the console and still look right.

use blance_e2e::{Stack, Visitor};
use blance_testkit::pay::PayState;
use scraper::{ElementRef, Html, Selector};

use crate::words::runbook;

/// Where a way begins, and what is pressed on it.
#[derive(Debug, Default)]
struct Way {
    before: String,
    steps: Vec<String>,
}

/// Things between two words in bold that are pressed too, but have a name of their own.
const THINGS: [&str; 3] = ["the model", "the payment", "the maker"];

/// The ways of the runbook: words in bold with nothing but a comma between them, or that follow a thing.
fn ways(text: &str) -> Vec<Way> {
    let mut found = Vec::new();
    for part in text.replace("\n   ", " ").replace("\n> ", " ").lines().flat_map(|line| line.split('|')) {
        let pieces: Vec<&str> = part.split("**").collect();
        let mut way = Way::default();
        for (n, piece) in pieces.iter().enumerate() {
            if n % 2 == 1 {
                way.steps.push((*piece).to_owned());
                continue;
            }
            let between = piece.trim_start_matches(',').trim_end_matches(", ").trim();
            let goes_on = piece.starts_with(',') && piece.ends_with(", ") || *piece == ", ";
            if n > 0 && goes_on && (between.is_empty() || THINGS.contains(&between)) {
                way.steps.extend((!between.is_empty()).then(|| between.to_owned()));
                continue;
            }
            found.push(std::mem::replace(&mut way, Way { before: (*piece).to_owned(), steps: Vec::new() }));
        }
        found.push(way);
    }
    let begins = |way: &Way| START.iter().any(|(words, _)| way.before.to_lowercase().ends_with(words));
    found.retain(|way| way.steps.len() > 1 || (way.steps.len() == 1 && begins(way)));
    found
}

/// Words in front of a way that say on which page it begins; else it begins at Today.
const START: [(&str, &str); 7] = [
    ("your name, ", "/me"),
    ("the model, ", "MODEL"),
    ("for the model, ", "MODEL"),
    ("the maker, ", "MAKER"),
    ("page of the maker, ", "MAKER"),
    ("page of the customer, ", "CUSTOMER"),
    ("your own customer: ", "WEBSITE"),
];

/// What a person sees: neither what is only for phones nor what is only for screen readers.
fn is_visible(element: ElementRef<'_>) -> bool {
    let hides = |e: &scraper::node::Element| {
        let is_away = |class| ["phone-only", "for-readers", "print-only"].contains(&class);
        e.classes().any(is_away) || e.attr("hidden").is_some()
    };
    !hides(element.value()) && !element.ancestors().filter_map(|n| n.value().as_element()).any(hides)
}

fn text_of(element: ElementRef<'_>) -> String {
    element.text().collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `Switch … off` fits "Switch Maker off", and "Today" fits "Today 3 to do".
fn fits(there: &str, words: &str) -> bool {
    let mut left = there;
    words.trim_end_matches('.').split('…').map(str::trim).enumerate().all(|(n, part)| match left.find(part) {
        Some(at) if n > 0 || at == 0 => {
            left = &left[at + part.len()..];
            n > 0 || !left.starts_with(char::is_alphanumeric)
        }
        _ => false,
    })
}

enum Seen {
    Link(String),
    /// A button, a heading or a field: it is there, and the next word stands on the same page.
    Here,
}

/// Looks for a word on a page: first what can be pressed, then headings and names of fields.
fn look(page: &str, words: &str) -> Option<Seen> {
    let page = Html::parse_document(page);
    let all = |selector: &str| {
        let found: Vec<_> = page.select(&Selector::parse(selector).unwrap()).filter(|e| is_visible(*e)).collect();
        found
    };
    // The name of a line in a list may stand between a sign and a remark.
    let names = Selector::parse("b").unwrap();
    let is_link = |e: &ElementRef<'_>| fits(&text_of(*e), words) || e.select(&names).any(|b| fits(&text_of(b), words));
    let link = all("a[href]").into_iter().find(is_link);
    if let Some(link) = link {
        return Some(Seen::Link(link.attr("href").unwrap().to_owned()));
    }
    let rest = all("button, h1, h2, h3, label, legend, summary, option, dt, th, b");
    rest.into_iter().any(|e| fits(&text_of(e), words)).then_some(Seen::Here)
}

struct Walker {
    owner: Visitor,
    customer: Visitor,
    /// What stands behind MODEL, MAKER, CUSTOMER and "the payment".
    model: String,
    maker: String,
    person: String,
    payment: String,
}

impl Walker {
    async fn walk(&mut self, way: &Way) -> Result<(), String> {
        let before = way.before.to_lowercase();
        let start = START.iter().find(|(words, _)| before.ends_with(words)).map_or("/", |(_, page)| *page);
        let first = &way.steps[0];
        let (visitor, mut path) = match start {
            "MODEL" => (&mut self.owner, self.model.clone()),
            "MAKER" => (&mut self.owner, self.maker.clone()),
            "CUSTOMER" => (&mut self.owner, self.person.clone()),
            "WEBSITE" => (&mut self.customer, "/app".to_owned()),
            page => (&mut self.owner, page.to_owned()),
        };
        let mut page = open(visitor, &path).await?;
        // The book says: every page has its name in "Find or do".
        if start == "/" && look(&page, first).is_none() {
            path = format!("/find?q={}", first.replace(' ', "+"));
            page = open(visitor, &path).await?;
        }
        for step in &way.steps {
            if step.starts_with("Give it to") {
                // The word stands on the page that comes after a name was typed.
                visitor.page.clone_from(&page);
                let to = path.split('?').next().unwrap();
                page = visitor
                    .send(to, &[("customer", "rina"), ("note", "They wrote to us"), ("go", "review")])
                    .await
                    .body;
            }
            let known = match step.as_str() {
                "the model" => Some(&self.model),
                "the payment" => Some(&self.payment),
                "the maker" => Some(&self.maker),
                _ => None,
            };
            let to = if let Some(known) = known {
                let is_there = page.contains(&format!("href=\"{known}\""));
                is_there.then(|| known.clone()).ok_or_else(|| format!("{step} has no link on {path}"))?
            } else {
                match look(&page, step) {
                    Some(Seen::Link(to)) => to,
                    Some(Seen::Here) => continue,
                    None => return Err(format!("**{step}** is not on {path}")),
                }
            };
            if to.starts_with('#') {
                continue;
            }
            page = open(visitor, &to).await?;
            path = to;
        }
        Ok(())
    }
}

async fn open(visitor: &mut Visitor, path: &str) -> Result<String, String> {
    let got = visitor.get(path).await;
    let got = visitor.follow(got).await;
    if got.status == 200 { Ok(got.body) } else { Err(format!("{path} answers {}", got.status)) }
}

#[tokio::test]
async fn e29_every_way_through_the_console_that_the_runbook_describes_can_be_walked() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let key = stack.db.key(&rina.buyer).await;
    assert!(key.row.0 > 0);
    // Rina has a second factor, one payment that waits and one question about her data; and somebody paid for an order that nobody knows.
    let sql =
        "INSERT INTO totp (subject, subject_id, secret_enc, confirmed_at, created_at) VALUES ('user', #, x'00', 1, 1)";
    stack.db.sql(sql.replace('#', &rina.buyer.user.0.to_string())).await;
    let sql = "INSERT INTO privacy_requests (user_id, kind, received_at, verified_at, due_at, state)
               VALUES (#, 'correct', 1, 1, 2, 'open')";
    stack.db.sql(sql.replace('#', &rina.buyer.user.0.to_string())).await;
    let order = stack.db.order(&rina.buyer).await;
    stack.outside.tripay.add("TU-20261201-ABCDEF", 50_000, PayState::Paid);
    let door = format!("{}/api/pay/webhook/tripay", stack.site);
    stack.outside.tripay.callback("TU-20261201-ABCDEF").to(&door).send().await;

    // The one with the second factor cannot sign in without it, so somebody else looks at the website.
    let sari = stack.customer("sari").await;
    let mut customer = stack.visitor();
    customer.sign_in(&sari).await;
    // Two, because nobody can take the own second factor away.
    stack.owner("tono").await;
    let owner = stack.owner("dian").await;
    let (provider, model) = stack.model.as_ref().expect("a model on sale");
    let mut walker = Walker {
        owner,
        customer,
        model: format!("/service/models/{}", model.slug),
        maker: format!("/service/providers/{}", provider.id.0),
        person: format!("/customers/{}", rina.buyer.id),
        payment: format!("/money/{order}"),
    };

    let ways = ways(&runbook());
    let mut lost = Vec::new();
    for way in &ways {
        if let Err(says) = walker.walk(way).await {
            lost.push(format!("{}: {says}", way.steps.join(", ")));
        }
    }
    assert!(ways.len() > 25, "only {} ways were found", ways.len());
    assert!(lost.is_empty(), "{} of {} ways end too early:\n{}", lost.len(), ways.len(), lost.join("\n"));
}
