//! Numbers for people. Everything goes through `blance_money::text`, with spaces that never break.
#![expect(clippy::needless_pass_by_value, reason = "the template engine hands over values")]

use blance_money::{Micros, text};
use minijinja::value::{Kwargs, Value};
use minijinja::{Environment, Error, State};

use blance_tiles::svg::escape;

use crate::error::wrong;

pub(crate) fn register(env: &mut Environment<'static>) {
    env.add_filter("rupiah", |amount: i64| nb(&text::rupiah(Micros::new(amount))));
    env.add_filter("rupiah_signed", |amount: i64| nb(&text::rupiah_signed(Micros::new(amount))));
    env.add_filter("rupiah_exact", |amount: i64| nb(&text::rupiah_exact(Micros::new(amount))));
    env.add_filter("price", |amount: i64| nb(&text::price(Micros::new(amount))));
    env.add_filter("rate", |rupiah: i64| nb(&text::rate(rupiah)));
    env.add_filter("idr", |rupiah: i64| nb(&text::rupiah(whole(rupiah))));
    env.add_filter("idr_signed", |rupiah: i64| nb(&text::rupiah_signed(whole(rupiah))));
    env.add_filter("digits", |amount: i64| digits(Micros::new(amount)));
    env.add_filter("idr_digits", |rupiah: i64| digits(whole(rupiah)));
    env.add_filter("brief", |amount: i64| {
        let amount = Micros::new(amount);
        if rounded(amount) < 1_000_000 {
            digits(amount)
        } else {
            nb(&text::axis(whole(rounded(amount).try_into().unwrap_or(i64::MAX))))
        }
    });
    env.add_filter("axis", |amount: i64| nb(&text::axis(Micros::new(amount))));
    env.add_filter("count", |number: i64| text::count(u64::try_from(number).unwrap_or(0)));
    env.add_filter("plural", |number: i64, one: &str, many: &str| {
        text::plural(u64::try_from(number).unwrap_or(0), one, many)
    });
    env.add_filter("percent", |part: i64, of: i64| nb(&text::percent(Micros::new(part), Micros::new(of))));
    env.add_filter("duration", |millis: i64| nb(&text::duration(millis)));
    env.add_filter("seconds", |millis: i64| nb(&text::seconds(millis)));
    env.add_filter("nobreak", |words: &str| nb(words));
    env.add_filter("tie", tie);
    env.add_filter("whole", |words: &str, word: &str| {
        let (words, word) = (escape(words), escape(word));
        Value::from_safe_string(words.replace(&word, &format!("<span class=\"no-wrap\">{word}</span>")))
    });
    env.add_filter("lower_first", |words: &str| {
        let mut chars = words.chars();
        chars.next().map_or_else(String::new, |first| first.to_lowercase().chain(chars).collect::<String>())
    });
    env.add_filter("lit", |line: &str| Value::from_safe_string(lit(line)));
    env.add_function("form_token", form_token);
    env.add_function("classes", classes);
    env.add_function("with_query", with_query);
}

pub(crate) fn nb(words: &str) -> String {
    text::no_break(words)
}

/// Text for HTML and for attributes in quotes. The usual escaping also writes every slash as `&#x2f;`, which protects
/// nothing here and makes addresses unreadable and pages heavier. An amount inside a sentence never breaks, wherever the
/// sentence comes from: `The smallest amount is Rp 20.000.`
pub(crate) fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for (at, c) in text.char_indices() {
        match c {
            ' ' if is_in_amount(text, at) => out.push('\u{a0}'),
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Whether the space at this place stands between "Rp" and its digits.
fn is_in_amount(text: &str, at: usize) -> bool {
    text[..at].ends_with("Rp") && text[at + 1..].starts_with(|c: char| c.is_ascii_digit())
}

/// Text for a mail without HTML: line breaks and other control characters become spaces.
pub(crate) fn one_line(text: &str) -> String {
    text.chars().map(|c| if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') { ' ' } else { c }).collect()
}

fn whole(rupiah: i64) -> Micros {
    Micros::new(rupiah.saturating_mul(blance_money::MICROS_PER_RUPIAH))
}

/// `98.900`, for a field and for `+ 50.000`: the same number that [`text::rupiah`] writes behind its "Rp".
fn digits(amount: Micros) -> String {
    text::count(rounded(amount))
}

/// Whole rupiah without the sign, half of one upwards.
fn rounded(amount: Micros) -> u64 {
    let one = blance_money::MICROS_PER_RUPIAH.unsigned_abs();
    (amount.get().unsigned_abs() + one / 2) / one
}

/// Keeps a number and the word after it on one line, for headlines: `31 failed`.
fn tie(words: &str) -> String {
    let mut out = String::with_capacity(words.len() + 4);
    let mut digit = false;
    for c in words.chars() {
        out.push(if digit && c == ' ' { '\u{a0}' } else { c });
        digit = c.is_ascii_digit();
    }
    out
}

/// A line of code with its strings and comments marked, safe for a page. It knows just enough for our own examples.
fn lit(line: &str) -> String {
    let mut out = String::with_capacity(line.len() + 32);
    let mut plain = String::new();
    let mut rest = line;
    while let Some(c) = rest.chars().next() {
        let comment = rest.starts_with("# ") || (rest.starts_with("// ") && !plain.ends_with(':'));
        if comment {
            out.push_str(&escape(&std::mem::take(&mut plain)));
            out.push_str(&format!("<em>{}</em>", escape(rest)));
            return out;
        }
        let end = matches!(c, '"' | '\'').then(|| rest[1..].find(c)).flatten();
        if let Some(end) = end {
            out.push_str(&escape(&std::mem::take(&mut plain)));
            let (string, after) = rest.split_at(end + 2);
            out.push_str(&format!("<i>{}</i>", escape(string)));
            rest = after;
        } else {
            plain.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out.push_str(&escape(&plain));
    out
}

/// How many forms of this page have their token.
#[derive(Default)]
struct Forms(u32);

/// A different `_once` for every form of a page: the random characters of the page with the number of the form in the
/// last two places.
fn form_token(state: &mut State) -> Result<String, Error> {
    const LETTERS: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
    let page = state.lookup("page").ok_or_else(|| wrong("form_token() needs `page`"))?;
    let once = page.get_attr("once")?;
    let once =
        once.as_str().filter(|o| o.len() == 22 && o.is_ascii()).ok_or_else(|| wrong("page.once has 22 letters"))?;
    let forms = state.get_or_insert_extension_with(Forms::default);
    let number = forms.0;
    forms.0 += 1;
    let letter = |n: u32| usize::try_from(n % 32).ok().and_then(|i| LETTERS.get(i)).copied().map_or('2', char::from);
    Ok(format!("{}{}{}", &once[..20], letter(number / 32), letter(number)))
}

/// `classes("row", "is-open" if open)`: the names that are there, with one space between them.
fn classes(names: minijinja::value::Rest<Value>) -> String {
    let names: Vec<&str> = names.iter().filter_map(Value::as_str).filter(|n| !n.is_empty()).collect();
    names.join(" ")
}

/// `with_query("/app/requests", key="key_…", state="failed")`: an address with the parameters that have a value.
fn with_query(path: &str, query: Kwargs) -> Result<String, Error> {
    let mut out = path.to_owned();
    for name in query.args() {
        let value: Value = query.get(name)?;
        if value.is_undefined() || value.is_none() || value.as_str() == Some("") {
            continue;
        }
        out.push(if out.contains('?') { '&' } else { '?' });
        out.push_str(name);
        out.push('=');
        for byte in value.to_string().bytes() {
            match byte {
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(char::from(byte)),
                _ => out.push_str(&format!("%{byte:02X}")),
            }
        }
    }
    query.assert_all_used()?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use minijinja::context;

    use super::*;

    #[test]
    fn a_whole_word_is_never_broken_and_nothing_else_becomes_html() {
        let mut env = Environment::new();
        super::register(&mut env);
        env.set_auto_escape_callback(|_| minijinja::AutoEscape::Html);
        let made = env.render_str("{{ words|whole('e-wallet') }}", minijinja::context! { words => "<b> an e-wallet" });
        assert_eq!(made.unwrap(), "&lt;b&gt; an <span class=\"no-wrap\">e-wallet</span>");
    }

    #[test]
    fn a_page_about_caps_draws_the_line_of_every_cap() {
        let mut env = Environment::new();
        crate::draw::register(&mut env);
        let draw = |options: &str| {
            let text = format!(
                "{{% set s = cap_scale([160000000000, 24000000000], 4{options}) %}}{{{{ s.cap(0, 24000000000, 23000000000, 0).svg }}}}"
            );
            env.render_str(&text, ()).unwrap()
        };
        assert!(draw(", lines=true").contains("class=\"cap-line\"") && !draw("").contains("cap-line"));
    }

    #[test]
    fn an_amount_in_a_sentence_never_breaks() {
        assert_eq!(escape_html("From Rp 20.000 to Rp x & on"), "From Rp\u{a0}20.000 to Rp x &amp; on");
    }

    #[test]
    fn code_is_escaped_and_marked() {
        assert_eq!(lit(r#"key="a<b", # why"#), r#"key=<i>&quot;a&lt;b&quot;</i>, <em># why</em>"#);
        assert_eq!(lit("curl https://x.test/v1"), "curl https://x.test/v1");
        assert_eq!(lit("say \"never closed"), "say &quot;never closed");
    }

    #[test]
    fn addresses_leave_out_what_is_empty() {
        let mut env = Environment::new();
        register(&mut env);
        let show = |template: &str| env.render_str(template, context! { none => Value::from(()) }).unwrap();
        assert_eq!(show(r#"{{ with_query("/a", key="k 1&", state="", day=none) }}"#), "/a?key=k%201%26");
        assert_eq!(show(r#"{{ with_query("/a?q=1", day="2") }}"#), "/a?q=1&day=2");
        assert_eq!(show(r#"{{ classes("a", "", "b") }}"#), "a b");
    }

    #[test]
    fn every_form_has_its_own_token() {
        let mut env = Environment::new();
        register(&mut env);
        let page = context! { once => "ABCDEFGHJKLMNPQRSTUVWX" };
        let shown = env.render_str("{{ form_token() }} {{ form_token() }}", context! { page }).unwrap();
        assert_eq!(shown, "ABCDEFGHJKLMNPQRSTUV22 ABCDEFGHJKLMNPQRSTUV23");
    }

    #[test]
    fn amounts_never_break() {
        let mut env = Environment::new();
        register(&mut env);
        let show = |template: &str| env.render_str(template, context! {}).unwrap();
        assert_eq!(show("{{ 202268000000|rupiah }}"), "Rp\u{a0}202.268");
        assert_eq!(
            show("{{ 50000|idr }} {{ 50000|idr_digits }} {{ 1240000000|digits }}"),
            "Rp\u{a0}50.000 50.000 1.240"
        );
        assert_eq!(show("{{ 453303000|rupiah_exact }}"), "Rp\u{a0}453,30");
        // Above a column and in the row of the same day stands the same number.
        assert_eq!(show("{{ 3999600000|digits }} {{ 3999600000|rupiah }}"), "4.000 Rp\u{a0}4.000");
        assert_eq!(show("{{ 999999500000|brief }} {{ 3999400000|digits }}"), "1\u{a0}jt 3.999");
        assert_eq!(show("{{ 13000|duration }} {{ 400|seconds }}"), "13\u{a0}s 0,4\u{a0}s");
        assert_eq!(show("{{ 3|plural('request', 'requests') }}"), "3 requests");
    }
}
