//! What every page has to keep. Each finding is a sentence that names the element.

use std::collections::{BTreeMap, BTreeSet};

use scraper::{ElementRef, Html, Selector};

/// Everything in a page that breaks a rule.
pub fn page(html: &str) -> Vec<String> {
    let doc = Html::parse_document(html);
    let mut check = Check { doc: &doc, wrong: Vec::new() };
    check.errors();
    check.frame();
    check.elements();
    check.addresses();
    check.forms();
    check.ids(true);
    check.names();
    check.headings();
    check.words();
    check.wrong
}

/// The same for a live message: the parts of a page without the page around them.
pub fn fragment(html: &str) -> Vec<String> {
    let doc = Html::parse_fragment(html);
    let mut check = Check { doc: &doc, wrong: Vec::new() };
    check.elements();
    check.addresses();
    check.forms();
    check.ids(false);
    check.names();
    check.words();
    let loose =
        check.all(":root > *").iter().filter(|e| e.attr("id").is_none() && e.attr("data-once").is_none()).count();
    check.expect(loose == 0, || format!("{loose} parts have no id, so the script cannot place them"));
    check.wrong
}

/// The rules for a mail: nothing from elsewhere, no code, and links that do nothing by themselves.
pub(super) fn mail(html: &str, site: &str) -> Vec<String> {
    let doc = Html::parse_document(html);
    let mut check = Check { doc: &doc, wrong: Vec::new() };
    check.errors();
    check.headings();
    check.words();
    for bad in check.all("script, img, link, form, input, button, iframe") {
        check.expect(false, || format!("{} does not belong into a mail", sign(bad)));
    }
    for link in check.all("a") {
        let href = link.attr("href").unwrap_or_default();
        let plain = href.strip_prefix(site).is_some_and(|path| path.starts_with('/') && !path.contains(['?', '#']));
        check.expect(plain, || format!("a mail links to {href:?}"));
    }
    check.wrong
}

/// The rules for a mail as text.
pub(super) fn text(text: &str) -> Vec<String> {
    let mut wrong: Vec<String> =
        broken_amount(text).map(|at| format!("an amount can break at {at:?}")).into_iter().collect();
    if !text.trim_start().starts_with("Subject: ") {
        wrong.push("the first line is no subject".to_owned());
    }
    if text.contains("&amp;") || text.contains("&#39;") {
        wrong.push("the text is escaped like HTML".to_owned());
    }
    wrong
}

struct Check<'a> {
    doc: &'a Html,
    wrong: Vec<String>,
}

impl<'a> Check<'a> {
    fn all(&self, css: &str) -> Vec<ElementRef<'a>> {
        let selector = Selector::parse(css).unwrap_or_else(|error| panic!("{css}: {error}"));
        self.doc.select(&selector).collect()
    }

    fn one(&self, css: &str) -> Option<ElementRef<'a>> {
        self.all(css).into_iter().next()
    }

    fn expect(&mut self, holds: bool, words: impl FnOnce() -> String) {
        if !holds {
            self.wrong.push(words());
        }
    }

    fn errors(&mut self) {
        let errors: BTreeSet<String> = self.doc.errors.iter().map(|e| format!("HTML: {e}")).collect();
        self.wrong.extend(errors);
    }

    /// Language, title, width of phones, one main part, the link that skips to it.
    fn frame(&mut self) {
        for css in ["html[lang]", "head > meta[charset]", "meta[name=viewport]", "main#main", "a.skip[href='#main']"] {
            let count = self.all(css).len();
            self.expect(count == 1, || format!("{css} is there {count} times"));
        }
        let title = self.one("head > title").map(|t| words_of(t)).unwrap_or_default();
        self.expect(title.contains(" · "), || format!("the title {title:?} is not \"Page · Brand\""));
    }

    /// Nothing that the security policy forbids: no code and no style inside the page.
    fn elements(&mut self) {
        for element in self.all("*") {
            for (name, value) in element.value().attrs() {
                let bad = name == "style"
                    || name.starts_with("on")
                    || name == "srcdoc"
                    || value.trim_start().starts_with("javascript:");
                self.expect(!bad, || format!("{} has {name}=\"{value}\"", sign(element)));
            }
            let inline = match element.value().name() {
                "style" | "base" | "iframe" | "object" | "embed" => true,
                "script" => element.attr("src").is_none() || element.text().any(|t| !t.trim().is_empty()),
                _ => false,
            };
            self.expect(!inline, || format!("{} is not allowed", sign(element)));
        }
    }

    fn addresses(&mut self) {
        // The bot check is the one script from another house. The security headers allow it only on the pages that ask for it.
        const BOT_CHECK: &str = "https://challenges.cloudflare.com/turnstile/v0/api.js";
        let has_box = !self.all(".cf-turnstile[data-sitekey]").is_empty();
        let local = |address: &str| {
            (address.starts_with('/') && !address.starts_with("//")) || (has_box && address == BOT_CHECK)
        };
        for element in self.all("link[href]:not([rel=canonical]), script[src], img[src], source[src]") {
            let address = element.attr("href").or(element.attr("src")).unwrap_or_default();
            self.expect(local(address), || format!("{} comes from elsewhere", sign(element)));
        }
        for link in self.all("a[href]") {
            let href = link.attr("href").unwrap_or_default();
            let good =
                local(href) || href.starts_with('#') || href.starts_with("mailto:") || href.starts_with("https://");
            self.expect(good, || format!("{} leads to {href:?}", sign(link)));
            self.expect(!href.contains(' '), || format!("{href:?} has a space"));
        }
        for image in self.all("img:not([alt])") {
            self.expect(false, || format!("{} has no alt", sign(image)));
        }
    }

    /// A form that changes something is a POST with the token of the session; one that only asks is a GET without it.
    fn forms(&mut self) {
        let mut once = BTreeSet::new();
        for form in self.all("form") {
            let method = form.attr("method").unwrap_or_default().to_ascii_lowercase();
            let action = form.attr("action").unwrap_or_default().to_owned();
            self.expect(matches!(method.as_str(), "get" | "post"), || {
                format!("the form to {action:?} names no method")
            });
            self.expect(action.starts_with('/'), || format!("a form goes to {action:?}"));
            let value =
                |name: &str| inside(form, &format!("input[name='{name}']")).first().and_then(|i| i.attr("value"));
            let token = value("_csrf").is_some_and(|v| !v.is_empty());
            if method == "post" {
                self.expect(token, || format!("the form to {action} has no _csrf"));
                if let Some(value) = value("_once") {
                    self.expect(value.len() == 22, || format!("the form to {action} has a short _once"));
                    self.expect(once.insert(value.to_owned()), || {
                        format!("the form to {action} has the _once of another form")
                    });
                }
            } else {
                self.expect(!token, || format!("the form to {action} puts _csrf into the address"));
                let secret = !inside(form, "input[type=password]").is_empty();
                self.expect(!secret, || format!("the form to {action} puts a password into the address"));
            }
            let nested = !inside(form, "form").is_empty();
            self.expect(!nested, || format!("the form to {action} holds another form"));
        }
        for button in self.all("button:not([type=button])") {
            let form = button.ancestors().filter_map(ElementRef::wrap).any(|a| a.value().name() == "form");
            self.expect(form || button.attr("form").is_some(), || format!("{} sends nothing", sign(button)));
        }
    }

    fn ids(&mut self, whole: bool) {
        let mut seen: BTreeMap<&str, u32> = BTreeMap::new();
        for element in self.all("[id]") {
            *seen.entry(element.attr("id").unwrap_or_default()).or_default() += 1;
        }
        for (id, count) in &seen {
            self.expect(*count == 1 && !id.is_empty(), || format!("the id {id:?} is there {count} times"));
        }
        if !whole {
            return;
        }
        for name in ["for", "aria-labelledby", "aria-describedby", "form"] {
            for element in self.all(&format!("[{name}]")) {
                for id in element.attr(name).unwrap_or_default().split_whitespace() {
                    self.expect(seen.contains_key(id), || {
                        format!("{} refers to {id:?}, which is not there", sign(element))
                    });
                }
            }
        }
        for link in self.all("a[href^='#'], use[href^='#']") {
            let id = &link.attr("href").unwrap_or_default()[1..];
            self.expect(seen.contains_key(id), || format!("{} points to {id:?}, which is not there", sign(link)));
        }
    }

    /// Everything that is pressed or filled in has a name for people who do not see it.
    fn names(&mut self) {
        for element in self.all("a[href], button, summary") {
            let hidden = element.attr("aria-hidden") == Some("true") && element.attr("tabindex") == Some("-1");
            let named = element.attr("aria-label").is_some_and(|l| !l.is_empty()) || !words_of(element).is_empty();
            self.expect(named || hidden, || format!("{} has no name", sign(element)));
        }
        let labels: BTreeSet<&str> = self.all("label[for]").iter().filter_map(|l| l.attr("for")).collect();
        for field in self.all("input:not([type=hidden]), select, textarea") {
            let in_label = field.ancestors().filter_map(ElementRef::wrap).any(|a| a.value().name() == "label");
            let by_id = field.attr("id").is_some_and(|id| labels.contains(id));
            self.expect(in_label || by_id || field.attr("aria-label").is_some(), || {
                format!("{} has no label", sign(field))
            });
            self.expect(field.attr("name").is_some(), || format!("{} has no name", sign(field)));
        }
    }

    fn headings(&mut self) {
        let mut before = 0;
        let mut first = 0;
        for heading in self.all("h1, h2, h3, h4") {
            let level = heading.value().name().as_bytes().get(1).map_or(0, |b| b - b'0');
            first += u32::from(level == 1);
            let words = words_of(heading);
            self.expect(level <= before + 1, || format!("the heading {words:?} jumps from level {before} to {level}"));
            before = level;
        }
        self.expect(first == 1, || format!("the page has {first} main headings"));
    }

    /// Amounts never break, and a long name is cut only where its whole text is in the title.
    fn words(&mut self) {
        for node in self.doc.tree.nodes() {
            let Some(text) = node.value().as_text() else { continue };
            let Some(parent) = node.parent().and_then(ElementRef::wrap) else { continue };
            if matches!(parent.value().name(), "script" | "style" | "title") {
                continue;
            }
            if let Some(at) = broken_amount(text) {
                self.wrong.push(format!("an amount can break at {at:?} in {}", sign(parent)));
            }
        }
        for name in self.all(".key-name b, .request-name b, .legend-keys b, .key-row h2") {
            let words = words_of(name);
            let whole = name.attr("title").is_none_or(|title| title == words);
            let own = words.contains(' ') || name.attr("title").is_some();
            self.expect(whole && own, || format!("the name {words:?} is not whole in the title of {}", sign(name)));
        }
    }
}

/// An amount or a number with its unit that has an ordinary space: `Rp 5`, `13 s`.
fn broken_amount(text: &str) -> Option<&str> {
    let bytes = text.as_bytes();
    let digit = |at: usize| bytes.get(at).is_some_and(u8::is_ascii_digit);
    for (at, _) in text.match_indices(' ') {
        let after = &text[at + 1..];
        let amount = text[..at].ends_with("Rp") && digit(at + 1);
        let unit = at > 0
            && digit(at - 1)
            && ["s", "min", "h", "rb", "jt"].iter().any(|unit| {
                after
                    .strip_prefix(unit)
                    .is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphanumeric() || c == '-'))
            });
        if amount || unit {
            let from = text[..at].char_indices().rev().nth(12).map_or(0, |(i, _)| i);
            let to = after.char_indices().nth(12).map_or(text.len(), |(i, _)| at + 1 + i);
            return text.get(from..to);
        }
    }
    None
}

fn inside<'a>(element: ElementRef<'a>, css: &str) -> Vec<ElementRef<'a>> {
    Selector::parse(css).map(|selector| element.select(&selector).collect()).unwrap_or_default()
}

/// The visible words of an element with single spaces.
pub(super) fn words_of(element: ElementRef) -> String {
    let mut out = String::new();
    for text in element.text() {
        out.push_str(text);
        out.push(' ');
    }
    out.split([' ', '\n']).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

/// `<a class="button">Add credit`: enough to find it.
fn sign(element: ElementRef) -> String {
    let value = element.value();
    let mut out = format!("<{}", value.name());
    for name in ["id", "class", "name", "href", "src"] {
        if let Some(attr) = value.attr(name) {
            out.push_str(&format!(" {name}=\"{attr}\""));
        }
    }
    out.push('>');
    out.extend(words_of(element).chars().take(30));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn good(body: &str) -> String {
        format!(
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"w\"><title>Keys · Brand</title></head>\
             <body><a class=\"skip\" href=\"#main\">Skip</a><main id=\"main\"><h1>Keys</h1>{body}</main></body></html>"
        )
    }

    #[test]
    fn a_good_page_has_no_findings() {
        let body = "<p>Rp\u{a0}5 for 13\u{a0}s, 3 states</p><form method=\"post\" action=\"/a\"><input type=\"hidden\" name=\"_csrf\" value=\"t\"><button>Go</button></form>";
        assert_eq!(page(&good(body)), Vec::<String>::new());
    }

    #[test]
    fn every_rule_finds_its_fault() {
        for (body, words) in [
            ("<p style=\"color:red\">x</p>", "has style"),
            ("<p onclick=\"a()\">x</p>", "has onclick"),
            ("<script>a()</script>", "is not allowed"),
            ("<style>a{}</style>", "is not allowed"),
            ("<a href=\"javascript:a()\">x</a>", "has href"),
            ("<img src=\"https://elsewhere.example/a.png\" alt=\"\">", "comes from elsewhere"),
            ("<a href=\"//elsewhere.example\">x</a>", "leads to"),
            ("<form method=\"post\" action=\"/a\"><button>Go</button></form>", "has no _csrf"),
            ("<form action=\"/a\"><button>Go</button></form>", "names no method"),
            (
                "<form method=\"get\" action=\"/a\"><input type=\"password\" name=\"p\" aria-label=\"P\"></form>",
                "puts a password",
            ),
            ("<button>Go</button>", "sends nothing"),
            ("<i id=\"a\"></i><i id=\"a\"></i>", "is there 2 times"),
            ("<a href=\"#there\">x</a>", "is not there"),
            ("<a href=\"/a\"></a>", "has no name"),
            ("<input name=\"a\">", "has no label"),
            ("<h3>Deep</h3>", "jumps from level 1 to 3"),
            ("<h1>Two</h1>", "2 main headings"),
            ("<p>Rp 5</p>", "can break"),
            ("<p>after 13 s.</p>", "can break"),
            ("<span class=\"key-name\"><b>staging</b></span>", "is not whole in the title"),
            ("<p>a<div>b</p>", "HTML:"),
        ] {
            let found = page(&good(body));
            assert!(found.iter().any(|w| w.contains(words)), "{body}: {found:?}");
        }
    }

    #[test]
    fn numbers_and_words_may_break() {
        for fine in ["3 states", "2 hours", "14 requests", "Rp\u{a0}5 left", "5 min-widths"] {
            assert_eq!(broken_amount(fine), None, "{fine}");
        }
        assert_eq!(broken_amount("it took 4 min 10\u{a0}s"), Some("it took 4 min 10\u{a0}s"));
    }
}
