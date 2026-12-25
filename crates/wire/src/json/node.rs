use std::borrow::Cow;

use super::{Broken, Cursor, Kind, Span, Text, unescape};

/// One value inside a text that is known to be JSON. Copying it copies two numbers, never the text.
#[derive(Clone, Copy)]
pub(crate) struct Node<'a> {
    text: &'a [u8],
    span: Span,
}

impl<'a> Node<'a> {
    /// Checks the whole text and gives its value.
    pub fn parse(text: &'a [u8]) -> Result<Self, Broken> {
        if let Err(e) = std::str::from_utf8(text) {
            return Err(Broken { at: e.valid_up_to(), deep: false });
        }
        let mut cursor = Cursor::new(text);
        let span = cursor.skip()?;
        cursor.end()?;
        Ok(Self { text, span })
    }

    /// The value in this range of a text that was checked before.
    pub const fn within(text: &'a [u8], span: Span) -> Self {
        Self { text, span }
    }

    pub const fn span(self) -> Span {
        self.span
    }

    /// The value exactly as it was written.
    pub fn raw(self) -> &'a [u8] {
        self.text.get(self.span.start..self.span.end).unwrap_or_default()
    }

    pub fn kind(self) -> Kind {
        Cursor::at(self.text, self.span.start).kind().unwrap_or_default()
    }

    /// `null`, `[]` or `{}`: clients send these for things they do not use.
    pub fn is_empty(self) -> bool {
        // Only the byte after the bracket is looked at: the first item may be the whole body.
        let ends = |close| enter(self, self.kind()).is_some_and(|mut cursor| cursor.closes(close));
        match self.kind() {
            Kind::Null => true,
            Kind::Array => ends(b']'),
            Kind::Object => ends(b'}'),
            _ => false,
        }
    }

    pub fn members(self) -> Members<'a> {
        Members { cursor: enter(self, Kind::Object), text: self.text, first: true }
    }

    pub fn items(self) -> Items<'a> {
        Items { cursor: enter(self, Kind::Array), text: self.text, first: true }
    }

    /// The value under this key, unless it is `null`.
    pub fn get(self, key: &str) -> Option<Self> {
        self.members().find(|(name, _)| name == key).map(|(_, value)| value).filter(|v| v.kind() != Kind::Null)
    }

    /// The values under these keys, `null` left out, in one pass over the object. `other` is told about every member
    /// under another key.
    ///
    /// Each [`Node::get`] steps over everything that stands before its key. Use this one where a customer decides how
    /// large the values are.
    pub fn pick<const N: usize>(self, keys: [&str; N], mut other: impl FnMut(&str, Self)) -> [Option<Self>; N] {
        let mut found = [None; N];
        for (name, value) in self.members() {
            match keys.iter().zip(&mut found).find(|(key, _)| **key == name) {
                Some((_, place)) if place.is_none() && value.kind() != Kind::Null => *place = Some(value),
                Some(_) => {}
                None => other(&name, value),
            }
        }
        found
    }

    fn quoted(self) -> Option<Text> {
        (self.kind() == Kind::Text).then(|| Cursor::at(self.text, self.span.start).text().ok()).flatten()
    }

    /// The range between the quotes of a string.
    pub fn inside(self) -> Option<Span> {
        self.quoted().map(|t| t.span)
    }

    /// The bytes between the quotes of a string, escapes included. They may stand between other quotes as they are.
    pub fn inner(self) -> Option<&'a [u8]> {
        self.inside().map(|s| s.of(self.text))
    }

    pub fn str(self) -> Option<Cow<'a, str>> {
        self.inner().map(unescape)
    }

    /// Whether it is a string with at least one character.
    pub fn has_text(self) -> bool {
        self.inner().is_some_and(|text| !text.is_empty())
    }

    /// The text under this key, or an empty one.
    pub fn text(self, key: &str) -> Cow<'a, str> {
        self.get(key).and_then(Self::str).unwrap_or_default()
    }

    pub fn f64(self) -> Option<f64> {
        (self.kind() == Kind::Number).then(|| std::str::from_utf8(self.raw()).ok()?.parse().ok()).flatten()
    }

    pub fn is_true(self) -> bool {
        self.kind() == Kind::True
    }
}

fn enter(node: Node<'_>, wanted: Kind) -> Option<Cursor<'_>> {
    if node.kind() != wanted {
        return None;
    }
    let mut cursor = Cursor::at(node.text, node.span.start);
    cursor.enter().ok()?;
    Some(cursor)
}

/// The members of an object, in the order they were written.
pub(crate) struct Members<'a> {
    cursor: Option<Cursor<'a>>,
    text: &'a [u8],
    first: bool,
}

impl<'a> Iterator for Members<'a> {
    type Item = (Cow<'a, str>, Node<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        let cursor = self.cursor.as_mut()?;
        let key = cursor.key(&mut self.first).ok().flatten()?;
        let span = cursor.pass().ok()?;
        let name = self.text.get(key.span.start..key.span.end).unwrap_or_default();
        Some((unescape(name), Node { text: self.text, span }))
    }
}

/// The items of an array.
pub(crate) struct Items<'a> {
    cursor: Option<Cursor<'a>>,
    text: &'a [u8],
    first: bool,
}

impl<'a> Iterator for Items<'a> {
    type Item = Node<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let cursor = self.cursor.as_mut()?;
        if !cursor.item(&mut self.first).ok()? {
            self.cursor = None;
            return None;
        }
        let span = cursor.pass().ok()?;
        Some(Node { text: self.text, span })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walks_without_copying() {
        let text = br#" {"a":[1,"x\n",null],"b":{"c":true,"\u0064":2.5},"e":[],"f":null} "#;
        let node = Node::parse(text).unwrap();
        assert_eq!(node.members().map(|m| m.0.into_owned()).collect::<Vec<_>>(), ["a", "b", "e", "f"]);
        let list: Vec<_> = node.get("a").unwrap().items().collect();
        assert_eq!(list[0].f64(), Some(1.0));
        assert_eq!(list[1].str().unwrap(), "x\n");
        assert_eq!(list[1].inner().unwrap(), br"x\n");
        assert!(list[2].is_empty());
        let b = node.get("b").unwrap();
        assert!(b.get("c").unwrap().is_true());
        assert_eq!(b.get("d").unwrap().f64(), Some(2.5));
        assert!(node.get("e").unwrap().is_empty() && node.get("f").is_none() && !b.is_empty());
        assert_eq!(node.text("b"), "");
        assert_eq!(b.items().count() + list[0].members().count(), 0);
        let mut others = Vec::new();
        let picked = node.pick(["f", "b", "z"], |name, value| others.push((name.to_owned(), value.is_empty())));
        assert!(
            picked[0].is_none() && picked[1].is_some_and(|b| b.raw().starts_with(b"{\"c\"")) && picked[2].is_none()
        );
        assert_eq!(others, [("a".to_owned(), false), ("e".to_owned(), true)]);
        assert!(list[1].has_text() && !list[0].has_text());
        assert!(Node::parse(b"{} x").is_err() && Node::parse(b"\"\xff\"").is_err());
    }
}
