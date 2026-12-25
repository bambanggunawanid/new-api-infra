//! What an action asks, and what its review says.

use blance_common::{Id, Usr};
use blance_ui::Section;
use data_encoding::HEXLOWER;
use sha2::{Digest as _, Sha256};

use super::input::Input;
use super::show::{Fact, Show};
use crate::fields::Fields;

/// The form of an action.
pub(crate) struct Sheet {
    pub(super) section: Section,
    /// The page the action belongs to, and its name.
    pub(super) back: (String, String),
    pub(super) head: String,
    pub(super) rest: String,
    pub(super) facts: Vec<Fact>,
    pub(super) says: Vec<String>,
    pub(super) inputs: Vec<Input>,
    /// Values that travel with the form, such as the version of the row.
    pub(super) kept: Vec<(&'static str, String)>,
    /// More of what the form is made from, when no field and no headline says it.
    pub(super) made_from: Vec<String>,
    /// A customer, and the newest line of the log about them.
    pub(super) untouched: Option<(Id<Usr>, i64)>,
    pub(super) at_once: bool,
    pub(super) is_wide: bool,
    /// The button of the form, when a review follows.
    pub(super) next: String,
    pub(super) is_for_owners: bool,
    /// Other ways to do the same: address, name, and whether it is this one.
    pub(super) tabs: Vec<(String, &'static str, bool)>,
}

impl Sheet {
    pub fn new(section: Section, back: (&str, &str), head: impl Into<String>, rest: impl Into<String>) -> Self {
        Self {
            section,
            back: (back.0.to_owned(), back.1.to_owned()),
            head: head.into(),
            rest: rest.into(),
            facts: Vec::new(),
            says: Vec::new(),
            inputs: Vec::new(),
            kept: Vec::new(),
            made_from: Vec::new(),
            untouched: None,
            at_once: false,
            is_wide: false,
            next: "Review it".to_owned(),
            is_for_owners: false,
            tabs: Vec::new(),
        }
    }

    pub fn tab(mut self, href: String, name: &'static str, is_this: bool) -> Self {
        self.tabs.push((href, name, is_this));
        self
    }

    pub fn fact(mut self, name: &str, value: impl Into<Show>) -> Self {
        self.facts.push(Fact::new(name, value));
        self
    }

    /// A sentence beside the form: what the action means.
    pub fn says(mut self, text: impl Into<String>) -> Self {
        self.says.push(text.into());
        self
    }

    pub fn ask(mut self, input: Input) -> Self {
        self.inputs.push(input);
        self
    }

    /// The note that only operators see. Everything that moves money or changes a state needs one.
    pub fn note(self, hint: &str) -> Self {
        self.ask(Input::area("note", "Why").hint(hint))
    }

    pub fn keep(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.kept.push((name, value.into()));
        self
    }

    /// Something that must still be so at the click, and that neither a field nor the headline says.
    pub fn made_from(mut self, state: impl Into<String>) -> Self {
        self.made_from.push(state.into());
        self
    }

    /// Only while nobody has done anything to this customer: looked at here, and once more inside the transaction.
    pub fn while_untouched(self, customer: Id<Usr>, line: i64) -> Self {
        Self { untouched: Some((customer, line)), ..self }.made_from(line.to_string())
    }

    /// Form and review are one page, because nothing but a note, a code or a secret is asked for.
    pub const fn at_once(mut self) -> Self {
        self.at_once = true;
        self
    }

    /// Short fields stand beside each other.
    pub const fn wide(mut self) -> Self {
        self.is_wide = true;
        self
    }

    /// What the button of the form says: which review comes next.
    pub fn next(mut self, words: impl Into<String>) -> Self {
        self.next = words.into();
        self
    }

    /// Staff get neither the form nor the action. `accounts` and `pay` check it again.
    pub const fn for_owners(mut self) -> Self {
        self.is_for_owners = true;
        self
    }

    /// The values of a form that was sent, or of the address, go into the fields.
    pub(super) fn fill(&mut self, fields: &Fields) {
        self.inputs.iter_mut().for_each(|input| input.fill(fields));
    }

    /// What this form is made from. Called before anything that was typed goes into it.
    pub(super) fn stamp(&self) -> String {
        let mut hash = Sha256::new();
        let inputs = self.inputs.iter().map(|input| (input.name, input.state()));
        let kept = self.kept.iter().map(|(name, value)| (*name, value.clone()));
        let more = self.made_from.iter().map(|state| ("", state.clone()));
        for (name, value) in std::iter::once(("", self.head.clone())).chain(kept).chain(inputs).chain(more) {
            for part in [name, &value] {
                hash.update(part.len().to_le_bytes());
                hash.update(part);
            }
        }
        HEXLOWER.encode(&hash.finalize()[..10])
    }

    pub(super) fn has(&self, name: &str) -> bool {
        self.inputs.iter().any(|input| input.name == name)
    }
}

/// What will happen, before it does.
#[derive(Default)]
pub(crate) struct Review {
    pub(super) head: String,
    /// The amount, when money moves.
    pub(super) sum: Option<Fact>,
    pub(super) facts: Vec<Fact>,
    pub(super) warn: Vec<String>,
    pub(super) says: Vec<String>,
    /// Asked for only here: secrets, and a name typed as a confirmation.
    pub(super) asks: Vec<Input>,
    pub(super) code: Option<&'static str>,
    pub(super) button: String,
    pub(super) is_danger: bool,
    /// What exactly was reviewed, for example an amount to the millionth. It comes back with the click.
    pub(super) kept: Vec<(&'static str, String)>,
}

impl Review {
    pub fn new(head: impl Into<String>, button: impl Into<String>) -> Self {
        Self { head: head.into(), button: button.into(), ..Self::default() }
    }

    pub fn sum(mut self, name: &str, value: impl Into<Show>) -> Self {
        self.sum = Some(Fact::new(name, value));
        self
    }

    pub fn fact(mut self, name: &str, value: impl Into<Show>) -> Self {
        self.facts.push(Fact::new(name, value));
        self
    }

    /// Something that is different afterwards. Shown also when it stays the same.
    pub fn change(mut self, name: &str, before: impl Into<Show>, after: impl Into<Show>) -> Self {
        self.facts.push(Fact::change(name, before, after));
        self
    }

    pub fn warn(mut self, text: impl Into<String>) -> Self {
        self.warn.push(text.into());
        self
    }

    pub fn warn_if(self, warns: bool, text: impl Into<String>) -> Self {
        if warns { self.warn(text) } else { self }
    }

    pub fn says(mut self, text: impl Into<String>) -> Self {
        self.says.push(text.into());
        self
    }

    pub fn ask(mut self, input: Input) -> Self {
        self.asks.push(input);
        self
    }

    /// Asks for a fresh code and says why.
    pub const fn code(mut self, why: &'static str) -> Self {
        self.code = Some(why);
        self
    }

    pub fn code_if(self, asks: bool, why: &'static str) -> Self {
        if asks { self.code(why) } else { self }
    }

    /// What the review has promised comes back with the click, and the action does exactly that.
    pub fn keep(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.kept.push((name, value.into()));
        self
    }

    pub const fn danger(mut self) -> Self {
        self.is_danger = true;
        self
    }
}
