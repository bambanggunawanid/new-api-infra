//! What a form or an address carries.

use std::fmt;

use blance_common::Ms;

/// The fields of a form, or the query of an address, in their order.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Fields(Vec<(String, String)>);

/// Only the names: a form may hold a password or the key of a provider.
impl fmt::Debug for Fields {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.0.iter().map(|(name, _)| name)).finish()
    }
}

impl Fields {
    pub fn parse(text: &[u8]) -> Self {
        Self(url::form_urlencoded::parse(text).into_owned().collect())
    }

    /// The first value with this name; empty when there is none.
    pub fn get(&self, name: &str) -> &str {
        self.0.iter().find(|(n, _)| n == name).map_or("", |(_, value)| value.trim())
    }

    /// As it was typed, with its spaces: for passwords.
    pub fn exact(&self, name: &str) -> &str {
        self.0.iter().find(|(n, _)| n == name).map_or("", |(_, value)| value.as_str())
    }

    /// The value, or `None` when it is empty.
    pub fn some(&self, name: &str) -> Option<String> {
        Some(self.get(name)).filter(|value| !value.is_empty()).map(str::to_owned)
    }

    pub fn all(&self, name: &str) -> Vec<&str> {
        self.0.iter().filter(|(n, _)| n == name).map(|(_, value)| value.as_str()).collect()
    }

    pub fn has(&self, name: &str) -> bool {
        self.0.iter().any(|(n, _)| n == name)
    }

    pub fn is(&self, name: &str) -> bool {
        self.get(name) == "yes"
    }

    #[cfg(test)]
    pub fn of(list: &[(&str, &str)]) -> Self {
        Self(list.iter().map(|(n, v)| ((*n).to_owned(), (*v).to_owned())).collect())
    }
}

/// An address with this query. Empty values are left out.
pub(crate) fn address(path: &str, query: &[(&str, &str)]) -> String {
    let mut out = url::form_urlencoded::Serializer::new(String::new());
    for (name, value) in query.iter().filter(|(_, value)| !value.is_empty()) {
        out.append_pair(name, value);
    }
    let query = out.finish();
    if query.is_empty() { path.to_owned() } else { format!("{path}?{query}") }
}

/// A piece of a path, for example the name of a model with a slash in it.
pub(crate) fn piece(text: &str) -> String {
    url::form_urlencoded::byte_serialize(text.as_bytes()).collect::<String>().replace('+', "%20")
}

/// `2026-12-23T16:54` as a clock in Jakarta shows it. An empty text is `Ok(None)`.
pub(crate) fn moment(text: &str) -> Result<Option<Ms>, ()> {
    if text.is_empty() {
        return Ok(None);
    }
    let full = match text.len() {
        10 => format!("{text}T00:00:00+07:00"),
        16 => format!("{text}:00+07:00"),
        19 => format!("{text}+07:00"),
        _ => return Err(()),
    };
    Ms::parse(&full).map(Some).ok_or(())
}

/// The same the other way round, for a field of a form.
pub(crate) fn moment_text(at: Option<Ms>) -> String {
    let shift = std::time::Duration::from_secs(7 * 3_600);
    at.map(|at| at.plus(shift).rfc3339().chars().take(16).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_are_read_as_a_browser_sends_them() {
        let fields = Fields::parse(b"name=Budi+Santoso&note=%26+x&on=a&on=b&pw=+x+");
        assert_eq!((fields.get("name"), fields.get("note"), fields.get("none")), ("Budi Santoso", "& x", ""));
        assert_eq!((fields.all("on"), fields.exact("pw"), fields.get("pw")), (vec!["a", "b"], " x ", "x"));
        assert!(!format!("{fields:?}").contains("Budi"), "a log shows no value");
        assert!(fields.has("on") && !fields.is("on") && fields.some("none").is_none());
    }

    #[test]
    fn addresses_leave_out_what_is_empty() {
        assert_eq!(address("/log", &[("q", ""), ("model", "a/b c")]), "/log?model=a%2Fb+c");
        assert_eq!(address("/log", &[("q", "")]), "/log");
        assert_eq!(piece("a/b c"), "a%2Fb%20c");
    }

    #[test]
    fn a_time_is_that_of_jakarta() {
        let at = moment("2026-12-23T16:54").unwrap();
        assert_eq!(at.unwrap().rfc3339(), "2026-12-23T09:54:00.000Z");
        assert_eq!(moment_text(at), "2026-12-23T16:54");
        assert_eq!(moment("2026-12-24").unwrap().unwrap().rfc3339(), "2026-12-23T17:00:00.000Z");
        assert_eq!((moment(""), moment("tomorrow"), moment_text(None)), (Ok(None), Err(()), String::new()));
    }
}
