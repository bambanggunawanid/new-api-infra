use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;

use zeroize::Zeroize;

use crate::{Origin, Secret};

/// The settings from a file such as `core.env`, read once at start.
///
/// Every wrong or missing setting is collected and reported together, so nobody has to fix them one restart at a time.
///
/// A line that cannot be read hides nothing else: every [`Reader`] begins with the problems of the file, so no
/// configuration is built from such a file, and whatever else is wrong is found too.
#[derive(Default)]
pub struct Env {
    values: BTreeMap<String, Secret<String>>,
    used: RefCell<Vec<&'static str>>,
    /// Lines that could not be read.
    problems: Vec<Problem>,
    /// The names that were probably meant in these lines. They are wrong, but not missing.
    meant: Vec<String>,
}

/// One thing that is wrong with the settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub name: String,
    pub text: String,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.name, self.text)
    }
}

/// A value that can be written in a settings file.
pub trait FromEnv: Sized {
    /// The error says what a right value looks like. It never repeats the value: it may be a secret.
    fn from_env(text: &str) -> Result<Self, String>;
}

impl Env {
    pub fn from_pairs<K: Into<String>, V: Into<String>>(pairs: impl IntoIterator<Item = (K, V)>) -> Self {
        let values = pairs.into_iter().map(|(name, value)| (name.into(), Secret::new(value.into()))).collect();
        Self { values, ..Self::default() }
    }

    /// Reads the text of a settings file: `NAME=value` lines, `#` comments, values in single or double quotes.
    ///
    /// The same file is read by Docker Compose, which replaces `$NAME` inside unquoted values. So a `$` is accepted
    /// only in single quotes, where both programs read the same.
    pub fn parse(text: &str) -> Self {
        let mut env = Self::default();
        // Some editors begin a file with a mark that nobody sees.
        for (index, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
            let line = line.trim();
            if !line.is_empty() && !line.starts_with('#') {
                env.read_line(index + 1, line);
            }
        }
        env
    }

    fn read_line(&mut self, number: usize, line: &str) {
        let (name, rest) = line.split_once('=').map_or((line, None), |(name, rest)| (name, Some(rest)));
        let name = name.trim().strip_prefix("export ").unwrap_or(name.trim()).trim();
        let is_name = |name: &str| {
            !name.is_empty() && name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        };
        let (place, text) = match rest.map(|rest| unquote(rest.trim())) {
            None => (format!("line {number}"), "write NAME=value"),
            Some(_) if !is_name(name) => (format!("line {number}"), "a name has only A-Z, 0-9 and _"),
            Some(Err(text)) => (name.to_owned(), text),
            Some(Ok(value)) => {
                if self.values.insert(name.to_owned(), Secret::new(value)).is_none() {
                    return;
                }
                (name.to_owned(), "is set twice")
            }
        };
        self.problems.push(Problem { name: place, text: text.to_owned() });
        let meant = name.split([' ', ':']).next().unwrap_or_default();
        self.meant.push(meant.to_ascii_uppercase().replace('-', "_"));
    }

    /// What is wrong with the lines of the file.
    pub fn problems(&self) -> &[Problem] {
        &self.problems
    }

    /// Adds settings from somewhere else, such as the variables that Compose sets. They win over those of the file.
    #[must_use]
    pub fn and<K: Into<String>, V: Into<String>>(mut self, more: impl IntoIterator<Item = (K, V)>) -> Self {
        self.values.extend(more.into_iter().map(|(name, value)| (name.into(), Secret::new(value.into()))));
        self
    }

    pub fn reader(&self) -> Reader<'_> {
        Reader { env: self, problems: self.problems.clone() }
    }

    /// Whether a setting has a value that is not empty.
    pub fn has(&self, name: &str) -> bool {
        self.value(name).is_some()
    }

    /// Names in the file that no part of the program has asked for: usually typing errors.
    pub fn unused(&self) -> Vec<&str> {
        let used = self.used.borrow();
        self.values.keys().map(String::as_str).filter(|name| !used.contains(name)).collect()
    }

    fn value(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(|v| v.expose().trim()).filter(|v| !v.is_empty())
    }
}

impl fmt::Debug for Env {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.values.iter()).finish()
    }
}

/// Reads settings and remembers everything that is wrong.
///
/// ```
/// # use blance_common::{Env, Origin};
/// # let env = Env::from_pairs([("SITE_URL", "https://example.com")]);
/// let mut read = env.reader();
/// let site = read.need::<Origin>("SITE_URL");
/// let port = read.or("PORT", 8080u16);
/// let config = read.build(|| Some((site?, port)));
/// assert_eq!(config.unwrap().1, 8080);
/// ```
pub struct Reader<'e> {
    env: &'e Env,
    problems: Vec<Problem>,
}

impl Reader<'_> {
    /// A setting that must be there.
    pub fn need<T: FromEnv>(&mut self, name: &'static str) -> Option<T> {
        let value = self.maybe(name);
        if value.is_none() && !self.env.has(name) && !self.env.meant.iter().any(|meant| meant == name) {
            self.problem(name, "is missing");
        }
        value
    }

    /// A setting with a default.
    pub fn or<T: FromEnv>(&mut self, name: &'static str, default: T) -> T {
        self.maybe(name).unwrap_or(default)
    }

    /// A setting that may be left out.
    pub fn maybe<T: FromEnv>(&mut self, name: &'static str) -> Option<T> {
        self.env.used.borrow_mut().push(name);
        match T::from_env(self.env.value(name)?) {
            Ok(value) => Some(value),
            Err(text) => {
                self.problem(name, &text);
                None
            }
        }
    }

    /// Reports something that only shows when several settings are looked at together.
    pub fn problem(&mut self, name: &str, text: &str) {
        self.problems.push(Problem { name: name.to_owned(), text: text.to_owned() });
    }

    /// Builds the configuration, or returns every problem found on the way.
    pub fn build<T>(self, make: impl FnOnce() -> Option<T>) -> Result<T, Vec<Problem>> {
        if !self.problems.is_empty() {
            return Err(self.problems);
        }
        make()
            .ok_or_else(|| vec![Problem { name: "settings".to_owned(), text: "a needed value is missing".to_owned() }])
    }
}

fn unquote(text: &str) -> Result<String, &'static str> {
    if let Some(rest) = text.strip_prefix('\'') {
        let end = rest.find('\'').ok_or("the closing ' is missing")?;
        return only_a_comment(&rest[end + 1..]).map(|()| rest[..end].to_owned());
    }
    if let Some(rest) = text.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = rest.char_indices();
        while let Some((at, c)) = chars.next() {
            match c {
                '"' => return only_a_comment(&rest[at + 1..]).map(|()| out),
                '$' => return Err("a value with $ needs single quotes"),
                '\\' => match chars.next() {
                    Some((_, 'n')) => out.push('\n'),
                    Some((_, c @ ('"' | '\\'))) => out.push(c),
                    _ => return Err("after \\ only \", \\ and n are known"),
                },
                c => out.push(c),
            }
        }
        return Err("the closing \" is missing");
    }
    let value = text.split(" #").next().unwrap_or_default().trim_end();
    if value.contains('$') { Err("a value with $ needs single quotes") } else { Ok(value.to_owned()) }
}

fn only_a_comment(rest: &str) -> Result<(), &'static str> {
    let rest = rest.trim();
    if rest.is_empty() || rest.starts_with('#') { Ok(()) } else { Err("there is text after the closing quote") }
}

impl FromEnv for String {
    fn from_env(text: &str) -> Result<Self, String> {
        Ok(text.to_owned())
    }
}

impl<T: FromEnv + Zeroize> FromEnv for Secret<T> {
    fn from_env(text: &str) -> Result<Self, String> {
        T::from_env(text).map(Self::new)
    }
}

impl FromEnv for bool {
    fn from_env(text: &str) -> Result<Self, String> {
        match text.to_ascii_lowercase().as_str() {
            "true" | "yes" | "on" | "1" => Ok(true),
            "false" | "no" | "off" | "0" => Ok(false),
            _ => Err("write true or false".to_owned()),
        }
    }
}

macro_rules! numbers {
    ($($number:ty),*) => {$(
        impl FromEnv for $number {
            fn from_env(text: &str) -> Result<Self, String> {
                text.parse().map_err(|_| format!("write a whole number from {} to {}", <$number>::MIN, <$number>::MAX))
            }
        }
    )*};
}
numbers!(u16, u32, u64, i64, usize);

impl FromEnv for Origin {
    fn from_env(text: &str) -> Result<Self, String> {
        Self::parse(text).map_err(|e| e.to_string())
    }
}

impl FromEnv for IpAddr {
    fn from_env(text: &str) -> Result<Self, String> {
        text.parse().map_err(|_| "write an IP address".to_owned())
    }
}

impl FromEnv for SocketAddr {
    fn from_env(text: &str) -> Result<Self, String> {
        text.parse().map_err(|_| "write an address with a port, such as 172.30.2.11:8080".to_owned())
    }
}

impl FromEnv for PathBuf {
    fn from_env(text: &str) -> Result<Self, String> {
        Ok(Self::from(text))
    }
}

/// A list separated by commas.
impl<T: FromEnv> FromEnv for Vec<T> {
    fn from_env(text: &str) -> Result<Self, String> {
        text.split(',').map(str::trim).filter(|part| !part.is_empty()).map(T::from_env).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_compose_sets_wins_over_the_file() {
        let env = Env::parse("TZ=UTC\nSITE_URL=https://example.com").and([("TZ", "Asia/Jakarta")]);
        let mut read = env.reader();
        assert_eq!(read.need::<String>("TZ").as_deref(), Some("Asia/Jakarta"));
        assert!(env.has("SITE_URL"));
    }

    #[test]
    fn a_settings_file_is_read_like_compose_reads_it() {
        let env = Env::parse("# comment\n\nSITE_URL=https://example.com   # the site\nA = 'it''s # not a comment'\n");
        assert_eq!(env.problems().len(), 1, "text after a closing quote is refused");
        let env = Env::parse(
            "SITE_URL=https://example.com   # the site\nEMPTY=\nPLAIN=a#b\nSINGLE='p$ss # word' # note\nDOUBLE=\"line\\nnext \\\"x\\\"\"\nexport OLD=1\n",
        );
        let mut read = env.reader();
        assert_eq!(read.need::<String>("SITE_URL").unwrap(), "https://example.com");
        assert_eq!(read.need::<String>("PLAIN").unwrap(), "a#b");
        assert_eq!(read.need::<String>("SINGLE").unwrap(), "p$ss # word");
        assert_eq!(read.need::<String>("DOUBLE").unwrap(), "line\nnext \"x\"");
        assert_eq!(read.or("OLD", 5u32), 1);
        assert_eq!(read.maybe::<String>("EMPTY"), None);
        assert!(read.build(|| Some(())).is_ok());
        assert!(env.unused().is_empty());
    }

    #[test]
    fn every_problem_is_reported_at_once_and_no_value_is_repeated() {
        let env = Env::from_pairs([("PORT", "hunter2"), ("SITE_URL", "http://example.com"), ("SMPT_HOST", "x")]);
        let mut read = env.reader();
        let site = read.need::<Origin>("SITE_URL");
        let port = read.or("PORT", 1u16);
        let key = read.need::<Secret<String>>("MASTER_KEY");
        let problems = read.build(|| Some((site?, port, key?))).unwrap_err();
        let shown: Vec<String> = problems.iter().map(ToString::to_string).collect();
        assert_eq!(
            shown,
            ["SITE_URL: use https", "PORT: write a whole number from 0 to 65535", "MASTER_KEY: is missing"]
        );
        assert!(!shown.join(" ").contains("hunter2"));
        assert_eq!(env.unused(), ["SMPT_HOST"]);
    }

    #[test]
    fn mistakes_in_the_file_name_their_line() {
        let env = Env::parse("GOOD=1\nnonsense\nlower=1\nTWICE=1\nTWICE=2\nPRICE=5$x\nOPEN='abc\n");
        let shown: Vec<String> = env.problems().iter().map(ToString::to_string).collect();
        assert_eq!(
            shown,
            [
                "line 2: write NAME=value",
                "line 3: a name has only A-Z, 0-9 and _",
                "TWICE: is set twice",
                "PRICE: a value with $ needs single quotes",
                "OPEN: the closing ' is missing",
            ]
        );
    }

    #[test]
    fn a_line_written_wrong_hides_nothing_else_and_its_name_is_not_called_missing() {
        let env = Env::parse("\u{feff}SITE_URL=nonsense\nMASTER_KEY hunter2\nport=1\nOPEN='abc");
        let mut read = env.reader();
        read.need::<Origin>("SITE_URL");
        for name in ["MASTER_KEY", "PORT", "OPEN", "OTHER"] {
            assert_eq!(read.need::<String>(name), None);
        }
        let problems = read.build(|| Some(())).unwrap_err();
        let names: Vec<&str> = problems.iter().map(|problem| problem.name.as_str()).collect();
        assert_eq!(names, ["line 2", "line 3", "OPEN", "SITE_URL", "OTHER"]);
        assert!(!format!("{problems:?}").contains("hunter2"), "a value may be a secret");
    }

    #[test]
    fn secrets_do_not_show_in_debug_output() {
        let env = Env::from_pairs([("MASTER_KEY", "hunter2")]);
        assert_eq!(format!("{env:?}"), "{\"MASTER_KEY\": [secret]}");
    }

    #[test]
    fn lists_and_switches() {
        let env = Env::from_pairs([("CHANNELS", "QRIS, BCA,,OVO"), ("ON", "Yes"), ("BAD", "maybe")]);
        let mut read = env.reader();
        assert_eq!(read.need::<Vec<String>>("CHANNELS").unwrap(), ["QRIS", "BCA", "OVO"]);
        assert!(read.or("ON", false));
        assert!(!read.or("BAD", false));
        assert_eq!(read.build(|| Some(())).unwrap_err()[0].text, "write true or false");
    }
}
