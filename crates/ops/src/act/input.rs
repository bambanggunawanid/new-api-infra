//! The fields of the forms.

use blance_accounts::Field;
use blance_money::{Micros, text};
use serde::Serialize;

use crate::fields::Fields;

/// One thing to choose from.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Choice {
    pub value: String,
    pub name: String,
    pub note: String,
    pub chosen: bool,
}

impl Choice {
    pub fn new(value: impl Into<String>, name: impl Into<String>) -> Self {
        Self { value: value.into(), name: name.into(), note: String::new(), chosen: false }
    }

    pub fn note(self, note: impl Into<String>) -> Self {
        Self { note: note.into(), ..self }
    }
}

/// A field of a form.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Input {
    pub name: &'static str,
    /// `text`, `area`, `amount`, `number`, `when`, `date`, `secret`, `select`, `choices`, `check`, `ticks`
    kind: &'static str,
    label: String,
    hint: String,
    value: String,
    error: Option<String>,
    options: Vec<Choice>,
    is_required: bool,
    /// Short fields stand beside each other in a wide form.
    is_short: bool,
    /// Behind this word, open when something stands in it.
    pub(super) fold: &'static str,
    /// What the field held when the form was made. When somebody has changed it since, the form is out of date.
    #[serde(skip)]
    made_with: Option<String>,
}

impl Input {
    fn new(kind: &'static str, name: &'static str, label: &str) -> Self {
        Self {
            name,
            kind,
            label: label.to_owned(),
            hint: String::new(),
            value: String::new(),
            error: None,
            options: Vec::new(),
            is_required: true,
            is_short: false,
            fold: "",
            made_with: None,
        }
    }

    pub fn text(name: &'static str, label: &str) -> Self {
        Self::new("text", name, label)
    }

    pub fn area(name: &'static str, label: &str) -> Self {
        Self::new("area", name, label)
    }

    /// Whole rupiah.
    pub fn amount(name: &'static str, label: &str) -> Self {
        Self::new("amount", name, label)
    }

    pub fn number(name: &'static str, label: &str) -> Self {
        Self { is_short: true, ..Self::new("number", name, label) }
    }

    /// A day and a time in Jakarta.
    pub fn when(name: &'static str, label: &str) -> Self {
        Self::new("when", name, label).optional()
    }

    pub fn date(name: &'static str, label: &str) -> Self {
        Self { is_short: true, ..Self::new("date", name, label) }
    }

    /// Never written back into a page.
    pub fn secret(name: &'static str, label: &str) -> Self {
        Self::new("secret", name, label)
    }

    pub fn select(name: &'static str, label: &str, options: Vec<Choice>) -> Self {
        Self { options, ..Self::new("select", name, label) }
    }

    pub fn choices(name: &'static str, label: &str, options: Vec<Choice>) -> Self {
        Self { options, ..Self::new("choices", name, label) }
    }

    pub fn check(name: &'static str, words: &str) -> Self {
        Self::new("check", name, words).optional()
    }

    /// Several of these.
    pub fn ticks(name: &'static str, label: &str, options: Vec<Choice>) -> Self {
        Self { options, ..Self::new("ticks", name, label) }.optional()
    }

    pub fn hint(self, hint: impl Into<String>) -> Self {
        Self { hint: hint.into(), ..self }
    }

    pub fn value(self, value: impl Into<String>) -> Self {
        Self { value: value.into(), ..self }.choose()
    }

    pub const fn optional(mut self) -> Self {
        self.is_required = false;
        self
    }

    pub const fn short(mut self) -> Self {
        self.is_short = true;
        self
    }

    /// A field that most people leave alone stands behind this word.
    pub fn fold(self, word: &'static str) -> Self {
        Self { fold: word, ..self }
    }

    pub(super) fn is_open(&self) -> bool {
        self.error.is_some() || !self.value.is_empty()
    }

    fn choose(mut self) -> Self {
        if matches!(self.kind, "select" | "choices") {
            for option in &mut self.options {
                option.chosen = option.value == self.value;
            }
        }
        self
    }

    /// What was typed. A box without a tick sends nothing, so a form that was sent decides that alone.
    pub(super) fn fill(&mut self, fields: &Fields) {
        match self.kind {
            "secret" => self.value.clear(),
            "ticks" => {
                let chosen = fields.all(self.name);
                if fields.has("_csrf") {
                    self.options.iter_mut().for_each(|o| o.chosen = chosen.contains(&o.value.as_str()));
                }
            }
            "check" if fields.has("_csrf") || fields.has(self.name) => {
                fields.get(self.name).clone_into(&mut self.value);
            }
            "check" => {}
            _ if fields.has(self.name) => {
                let filled = self.clone().value(fields.get(self.name));
                *self = filled;
            }
            _ => {}
        }
    }

    /// The value is only a proposal that moves by itself, such as what is free now.
    pub fn proposal(self) -> Self {
        Self { made_with: Some(String::new()), ..self }
    }

    /// What the form was made with, for the check whether it is still so.
    pub(super) fn state(&self) -> String {
        self.made_with.clone().unwrap_or_else(|| {
            let ticks = self.options.iter().filter(|o| o.chosen).map(|o| o.value.as_str());
            if self.kind == "ticks" { ticks.collect::<Vec<_>>().join(",") } else { self.value.clone() }
        })
    }

    /// Whether there was nothing yet that somebody else could have changed.
    pub(super) fn is_blank(&self) -> bool {
        self.state().is_empty()
    }

    pub(super) fn wrong(&mut self, says: &str) {
        self.error = Some(says.to_owned());
    }
}

/// Reads whole rupiah as people write them.
pub(crate) fn amount(form: &Fields, name: &'static str, wrong: &mut Vec<Field>) -> Micros {
    text::parse_rupiah(form.get(name)).unwrap_or_else(|error| {
        let says = error.to_string();
        let says = says.split_at_checked(1).map(|(first, rest)| first.to_uppercase() + rest + ".");
        wrong.push(Field::new(name, says.unwrap_or_default()));
        Micros::ZERO
    })
}

/// `1.000` or `1000`. A dot counts only between groups of three digits: whoever writes `2.5` means two and a half, and gets
/// a question instead of 25.
pub(crate) fn whole<T: std::str::FromStr>(text: &str) -> Option<T> {
    let text = text.trim();
    let (sign, digits) = text.strip_prefix('-').map_or(("", text), |rest| ("-", rest));
    let mut groups = digits.split('.');
    let first = groups.next().unwrap_or_default();
    let is_number = |part: &str| part.bytes().all(|b| b.is_ascii_digit());
    let is_grouped = digits.contains('.');
    if first.is_empty() || !is_number(first) || (is_grouped && first.len() > 3) {
        return None;
    }
    if !groups.all(|group| group.len() == 3 && is_number(group)) {
        return None;
    }
    format!("{sign}{}", digits.replace('.', "")).parse().ok()
}

/// Reads a whole number with or without dots; empty is `None`.
pub(crate) fn number<T: std::str::FromStr>(form: &Fields, name: &'static str, wrong: &mut Vec<Field>) -> Option<T> {
    let text = form.get(name);
    if text.is_empty() {
        return None;
    }
    let read = whole(text);
    if read.is_none() {
        wrong.push(Field::new(name, "Write a whole number, such as 25 or 16.300."));
    }
    read
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_is_never_written_back() {
        let mut key = Input::secret("key", "Key");
        key.fill(&Fields::of(&[("key", "sk-1234")]));
        assert_eq!(key.value, "");
    }

    #[test]
    fn a_box_without_a_tick_stays_empty_after_sending() {
        let mut check = Input::check("on", "On").value("yes");
        check.fill(&Fields::default());
        assert_eq!(check.value, "yes");
        check.fill(&Fields::of(&[("_csrf", "x")]));
        assert_eq!(check.value, "");
        let mut ticks = Input::ticks("m", "Models", vec![Choice::new("a", "A"), Choice::new("b", "B")]);
        ticks.fill(&Fields::of(&[("_csrf", "x"), ("m", "b")]));
        assert_eq!(ticks.options.iter().map(|o| o.chosen).collect::<Vec<_>>(), [false, true]);
    }

    #[test]
    fn numbers_are_read_with_their_dots() {
        let (form, mut wrong) = (Fields::of(&[("a", "1.000"), ("b", ""), ("c", "ten")]), Vec::new());
        assert_eq!(number::<u32>(&form, "a", &mut wrong), Some(1_000));
        assert_eq!(number::<u32>(&form, "b", &mut wrong), None);
        assert!(wrong.is_empty());
        assert_eq!(number::<u32>(&form, "c", &mut wrong), None);
        assert_eq!(wrong[0].name, "c");
        for (text, read) in [("0", Some(0)), ("16.300", Some(16_300)), ("1.000.000", Some(1_000_000)), ("-7", Some(-7))]
        {
            assert_eq!(whole::<i64>(text), read, "{text}");
        }
        for text in ["2.5", "12.50", "16300.5", "16300.500", "1..000", ".5", "1.000,00", "1 000", "-", ""] {
            assert_eq!(whole::<i64>(text), None, "{text}");
        }
    }
}
