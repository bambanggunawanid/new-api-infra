//! Changes single entries in the settings of other programs, which are JSON with comments. Every byte that is not ours
//! stays: comments, order, indentation, line ends.

mod read;

use std::ops::Range;

use serde_json::Value;

use self::read::{Member, Node, Reader};
use super::SetupError;

/// The text of a settings file that is being changed.
pub(super) struct Jsonc {
    text: String,
}

impl Jsonc {
    /// # Errors
    /// The text is not an object, or has a mistake. It is then left alone.
    pub fn parse(text: &str) -> Result<Self, SetupError> {
        let text = if text.trim_start_matches('\u{feff}').trim().is_empty() { "{}\n" } else { text };
        let all = Self { text: text.to_owned() };
        all.root()?;
        Ok(all)
    }

    pub fn into_text(self) -> String {
        self.text
    }

    fn root(&self) -> Result<Node, SetupError> {
        let mut reader = Reader { text: &self.text, at: 0 };
        if self.text.starts_with('\u{feff}') {
            reader.at = 3;
        }
        reader.space()?;
        let root = reader.value(0)?;
        reader.space()?;
        if reader.at != self.text.len() {
            return Err(reader.wrong("there is something after the end"));
        }
        if root.members.is_none() {
            return Err(SetupError::Syntax { line: 1, why: "the file must be one object in { }" });
        }
        Ok(root)
    }

    /// The text of an entry, or `None` when there is none.
    pub fn get(&self, path: &[String]) -> Result<Option<String>, SetupError> {
        let root = self.root()?;
        Ok(find(&root, path)?.map(|node| self.text[node.span.clone()].to_owned()))
    }

    /// The names inside an object. None, when there is no such object.
    pub fn names(&self, path: &[String]) -> Result<Vec<String>, SetupError> {
        let root = self.root()?;
        let members = find(&root, path)?.and_then(|node| node.members.as_ref());
        Ok(members.into_iter().flatten().map(|member| member.key.clone()).collect())
    }

    /// Sets an entry and makes the objects above it. Gives the path of the outermost object that was made.
    pub fn set(&mut self, path: &[String], value: &Value) -> Result<Option<Vec<String>>, SetupError> {
        let root = self.root()?;
        let mut node = &root;
        for (depth, name) in path.iter().enumerate() {
            let Some(members) = &node.members else { return Err(not_an_object(&path[..depth])) };
            if let Some(member) = one(members, name)? {
                node = &member.value;
                continue;
            }
            // From here on nothing exists: put all of it in at once.
            let rest = &path[depth + 1..];
            let value = rest
                .iter()
                .rev()
                .fold(value.clone(), |inner, name| Value::Object([(name.clone(), inner)].into_iter().collect()));
            let span = node.span.clone();
            let place = self.place_for_new(&span, members);
            self.insert(name, &value, &place);
            return Ok((!rest.is_empty()).then(|| path[..=depth].to_vec()));
        }
        let (span, indent) = (node.span.clone(), self.indent_at(node.span.start));
        let new = self.pretty(value, &indent);
        self.text.replace_range(span, &new);
        Ok(None)
    }

    /// Puts back the exact text that an entry had.
    pub fn restore(&mut self, path: &[String], raw: &str) -> Result<(), SetupError> {
        let root = self.root()?;
        if let Some(span) = find(&root, path)?.map(|node| node.span.clone()) {
            self.text.replace_range(span, raw);
        }
        Ok(())
    }

    /// Takes an entry out, with its comma and its line.
    pub fn remove(&mut self, path: &[String]) -> Result<(), SetupError> {
        let root = self.root()?;
        let Some((name, above)) = path.split_last() else { return Ok(()) };
        let Some(parent) = find(&root, above)? else { return Ok(()) };
        let Some(members) = &parent.members else { return Ok(()) };
        let Some(at) = members.iter().position(|m| m.key == *name) else { return Ok(()) };
        let member = &members[at];
        let own_comma = self.comma_after(member.value.span.end);
        let mut cuts: Vec<Range<usize>> = Vec::with_capacity(2);
        let begin = self.line_start(member.start);
        if at + 1 < members.len() {
            let after = own_comma.map_or(member.value.span.end, |comma| comma + 1);
            let end = self.rest_of_line(after);
            match (begin, end) {
                (Some(begin), Some(end)) => cuts.push(begin..end),
                // Another entry or a comment stands on the same line and stays.
                _ => {
                    let white = self.text[after..].len() - self.text[after..].trim_start_matches([' ', '\t']).len();
                    cuts.push(member.start..after + white);
                }
            }
        } else {
            let end = own_comma.map_or(member.value.span.end, |comma| comma + 1);
            let before = if at > 0 { members[at - 1].value.span.end } else { parent.span.start + 1 };
            // The line end in front of our line goes with it, so that the closing bracket stays where it was.
            let begin = begin.map(|b| self.before_line_end(b)).filter(|b| *b >= before);
            if at > 0 && own_comma.is_none() {
                if let Some(comma) = self.comma_after(before) {
                    if let Some(begin) = begin.filter(|b| *b > comma) {
                        cuts.push(comma..comma + 1);
                        cuts.push(begin..end);
                    } else {
                        cuts.push(comma..end);
                    }
                }
            } else {
                cuts.push(begin.unwrap_or(member.start)..end);
            }
            if at == 0 {
                self.tidy_empty(parent, &mut cuts);
            }
        }
        for cut in cuts.into_iter().rev() {
            self.text.replace_range(cut, "");
        }
        Ok(())
    }

    /// An object that becomes empty is written as `{}`, unless a comment is in it.
    fn tidy_empty(&self, parent: &Node, cuts: &mut Vec<Range<usize>>) {
        let inside = parent.span.start + 1..parent.span.end - 1;
        let mut left = String::new();
        let mut from = inside.start;
        for cut in cuts.iter() {
            left.push_str(&self.text[from..cut.start]);
            from = cut.end;
        }
        left.push_str(&self.text[from..inside.end]);
        if left.trim().is_empty() {
            cuts.clear();
            cuts.push(inside);
        }
    }

    /// Whether an object has no members.
    pub fn is_empty_object(&self, path: &[String]) -> Result<bool, SetupError> {
        let root = self.root()?;
        Ok(find(&root, path)?.and_then(|n| n.members.as_ref()).is_some_and(Vec::is_empty))
    }

    fn place_for_new(&self, object: &Range<usize>, members: &[Member]) -> Place {
        let inner = |own: &str| format!("{own}{}", self.unit());
        let Some(last) = members.last() else {
            let indent = self.indent_at(object.start);
            let rest = &self.text[object.start + 1..object.end - 1];
            // Behind a comment that stands alone in the object, or directly in it.
            let at = object.start + 1 + rest.trim_end().len();
            return Place { comma: None, at, indent: Some(inner(&indent)), close: Some(indent), trailing: false };
        };
        let end = last.value.span.end;
        let comma = self.comma_after(end);
        let own_line = self.line_start(last.start);
        let indent = own_line.map(|start| self.text[start..last.start].to_owned());
        // A comment behind the last value stays on its line.
        let after = comma.map_or(end, |c| c + 1);
        let at = if indent.is_some() { self.after_comment(after) } else { after };
        Place { comma: comma.is_none().then_some(end), at, indent, close: None, trailing: comma.is_some() }
    }

    fn insert(&mut self, name: &str, value: &Value, place: &Place) {
        let eol = if self.text.contains("\r\n") { "\r\n" } else { "\n" };
        let key = Value::from(name);
        let mut new = match &place.indent {
            Some(indent) => format!("{eol}{indent}{key}: {}", self.pretty(value, indent)),
            None => format!(" {key}: {value}"),
        };
        if place.trailing {
            new.push(',');
        }
        if let Some(close) = &place.close {
            // `{}` becomes three lines; an object that had a line end keeps it.
            if !self.text[place.at..].trim_start_matches([' ', '\t']).starts_with(['\r', '\n']) {
                new.push_str(eol);
                new.push_str(close);
            }
        }
        self.text.insert_str(place.at, &new);
        if let Some(comma) = place.comma {
            self.text.insert(comma, ',');
        }
    }

    fn pretty(&self, value: &Value, indent: &str) -> String {
        let unit = self.unit();
        let mut raw = Vec::new();
        let formatter = serde_json::ser::PrettyFormatter::with_indent(unit.as_bytes());
        let mut serializer = serde_json::Serializer::with_formatter(&mut raw, formatter);
        if serde::Serialize::serialize(value, &mut serializer).is_err() {
            return value.to_string();
        }
        let eol = if self.text.contains("\r\n") { "\r\n" } else { "\n" };
        String::from_utf8_lossy(&raw).replace('\n', &format!("{eol}{indent}"))
    }

    /// One step of indentation, as the file has it.
    fn unit(&self) -> String {
        let first = self.root().ok().and_then(|root| {
            let first = root.members?.first()?.start;
            Some(self.text[self.line_start(first)?..first].to_owned())
        });
        first.filter(|unit| !unit.is_empty()).unwrap_or_else(|| "  ".to_owned())
    }

    /// The white space at the beginning of the line that holds this place.
    fn indent_at(&self, at: usize) -> String {
        let line = self.text[..at].rfind('\n').map_or(0, |n| n + 1);
        self.text[line..at].chars().take_while(|c| matches!(c, ' ' | '\t')).collect()
    }

    /// Where the line begins, when only white space stands before this place.
    fn line_start(&self, at: usize) -> Option<usize> {
        let line = self.text[..at].rfind('\n').map(|n| n + 1)?;
        self.text[line..at].trim().is_empty().then_some(line)
    }

    fn before_line_end(&self, line: usize) -> usize {
        let before = &self.text[..line];
        before.strip_suffix("\r\n").or_else(|| before.strip_suffix('\n')).map_or(line, str::len)
    }

    /// The beginning of the next line, when nothing but a comment follows here.
    fn rest_of_line(&self, at: usize) -> Option<usize> {
        let end = self.after_comment(at);
        let rest = &self.text[end..];
        let white = rest.len() - rest.trim_start_matches([' ', '\t']).len();
        let rest = &rest[white..];
        let eol = if rest.starts_with("\r\n") { 2 } else { usize::from(rest.starts_with('\n')) };
        (eol > 0).then_some(end + white + eol)
    }

    /// Behind the comments that end on the same line, or the same place.
    fn after_comment(&self, at: usize) -> usize {
        let line = self.text[at..].split('\n').next().unwrap_or_default().trim_end();
        let mut after = 0;
        loop {
            let rest = line[after..].trim_start_matches([' ', '\t']);
            if rest.starts_with("//") {
                return at + line.len();
            }
            // Whatever stands behind a comment is not part of it, for example another entry.
            match rest.strip_prefix("/*").and_then(|inside| inside.find("*/")) {
                Some(end) => after = line.len() - rest.len() + end + 4,
                None => return at + after,
            }
        }
    }

    /// The comma that belongs to a value which ends here. Comments may stand between.
    fn comma_after(&self, end: usize) -> Option<usize> {
        let mut reader = Reader { text: &self.text, at: end };
        reader.space().ok()?;
        (reader.peek() == Some(b',')).then_some(reader.at)
    }
}

struct Place {
    /// Where a comma has to come first.
    comma: Option<usize>,
    at: usize,
    /// `None`: the object stands in one line.
    indent: Option<String>,
    /// The object was empty: what stands before its closing bracket.
    close: Option<String>,
    /// The file writes a comma behind the last entry.
    trailing: bool,
}

fn not_an_object(path: &[String]) -> SetupError {
    SetupError::OtherForm(path.join("."))
}

/// The member with this name. Two of them: nobody can say which one counts.
fn one<'a>(members: &'a [Member], name: &str) -> Result<Option<&'a Member>, SetupError> {
    let mut found = members.iter().filter(|m| m.key == name);
    let first = found.next();
    if found.next().is_some() { Err(SetupError::Twice(name.to_owned())) } else { Ok(first) }
}

fn find<'a>(root: &'a Node, path: &[String]) -> Result<Option<&'a Node>, SetupError> {
    let mut node = root;
    for name in path {
        let Some(members) = &node.members else { return Ok(None) };
        match one(members, name)? {
            Some(member) => node = &member.value,
            None => return Ok(None),
        }
    }
    Ok(Some(node))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use serde_json::json;

    use super::*;

    fn path(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| (*n).to_owned()).collect()
    }

    fn set(text: &str, at: &[&str], value: &Value) -> String {
        let mut all = Jsonc::parse(text).unwrap();
        all.set(&path(at), value).unwrap();
        all.into_text()
    }

    #[test]
    fn a_new_entry_follows_the_style_of_the_file() {
        assert_eq!(set("", &["a"], &json!(1)), "{\n  \"a\": 1\n}\n");
        assert_eq!(set("{}", &["a", "b"], &json!(1)), "{\n  \"a\": {\n    \"b\": 1\n  }\n}");
        assert_eq!(
            set("{\n\t\"x\": 1\n}\n", &["a", "b"], &json!(1)),
            "{\n\t\"x\": 1,\n\t\"a\": {\n\t\t\"b\": 1\n\t}\n}\n"
        );
        assert_eq!(set("{\"x\": 1}", &["a"], &json!([1, 2])), "{\"x\": 1, \"a\": [1,2]}");
        assert_eq!(set("{\r\n  \"x\": 1\r\n}", &["a"], &json!(1)), "{\r\n  \"x\": 1,\r\n  \"a\": 1\r\n}");
    }

    #[test]
    fn comments_stay_with_their_lines() {
        let text = "{\n  // first\n  \"x\": 1 // about x\n  // last word\n}\n";
        let wanted = "{\n  // first\n  \"x\": 1, // about x\n  \"a\": 2\n  // last word\n}\n";
        assert_eq!(set(text, &["a"], &json!(2)), wanted);
        let trailing = "{\n  \"x\": 1, /* y */\n}\n";
        assert_eq!(set(trailing, &["a"], &json!(2)), "{\n  \"x\": 1, /* y */\n  \"a\": 2,\n}\n");
        assert_eq!(set("{\n  // nothing yet\n}\n", &["a"], &json!(2)), "{\n  // nothing yet\n  \"a\": 2\n}\n");
    }

    #[test]
    fn a_value_that_is_there_is_replaced_and_can_be_put_back() {
        let text = "{ \"env\": { \"A\": /* old */ \"1\" , \"B\": [ 1, 2 ] } }";
        let mut all = Jsonc::parse(text).unwrap();
        let old = all.get(&path(&["env", "B"])).unwrap().unwrap();
        assert_eq!(old, "[ 1, 2 ]");
        assert_eq!(all.set(&path(&["env", "B"]), &json!("x")).unwrap(), None);
        all.restore(&path(&["env", "B"]), &old).unwrap();
        assert_eq!(all.into_text(), text);
    }

    #[test]
    fn what_cannot_be_understood_is_left_alone() {
        let cases = [
            ("{\"a\": 1", "a comma"),
            ("{\n\"a\" 1}", "a colon"),
            ("[1]", "one object"),
            ("{\"a\": tru}", "not well formed"),
            ("{} x", "after the end"),
            ("{/* }", "no end"),
            ("{'a': 1}", "name in quotes"),
            ("{\"a\": \"x\n\"}", "no end"),
        ];
        for (text, why) in cases {
            let error = Jsonc::parse(text).err().map(|e| e.to_string()).unwrap_or_default();
            assert!(error.contains(why), "{text}: {error}");
        }
        let deep = format!("{}{}", "{\"a\":".repeat(100), "1");
        assert!(Jsonc::parse(&deep).is_err());
        let mut twice = Jsonc::parse("{\"a\": 1, \"a\": 2}").unwrap();
        assert!(matches!(twice.set(&path(&["a"]), &json!(3)), Err(SetupError::Twice(_))));
        let mut other = Jsonc::parse("{\"env\": null}").unwrap();
        assert!(matches!(other.set(&path(&["env", "A"]), &json!(3)), Err(SetupError::OtherForm(_))));
    }

    #[test]
    fn removing_a_middle_entry_takes_its_line_only() {
        let text = "{\n  \"a\": 1,\n  \"b\": 2, // two\n  // three\n  \"c\": 3\n}\n";
        let mut all = Jsonc::parse(text).unwrap();
        all.remove(&path(&["b"])).unwrap();
        assert_eq!(all.into_text(), "{\n  \"a\": 1,\n  // three\n  \"c\": 3\n}\n");
        let mut all = Jsonc::parse("{\"a\": 1, \"b\": 2, \"c\": 3}").unwrap();
        all.remove(&path(&["a"])).unwrap();
        all.remove(&path(&["c"])).unwrap();
        all.remove(&path(&["no", "such"])).unwrap();
        assert_eq!(all.into_text(), "{\"b\": 2}");
    }

    fn file() -> impl Strategy<Value = String> {
        let comment = prop_oneof![Just(""), Just(" // note"), Just(" /* n */")];
        let value = prop_oneof![
            Just("1"),
            Just("\"t\""),
            Just("[1, {\"z\": 2}]"),
            Just("{\n    \"in\": true\n  }"),
            Just("{}")
        ];
        let lines = proptest::collection::vec((value, comment), 0..5);
        (lines, any::<bool>(), any::<bool>(), any::<bool>()).prop_map(|(lines, trailing, windows, last_comment)| {
            let count = lines.len();
            let mut text = "{\n".to_owned();
            for (at, (value, comment)) in lines.into_iter().enumerate() {
                let comma = if at + 1 < count || trailing { "," } else { "" };
                text.push_str(&format!("  \"k{at}\": {value}{comma}{comment}\n"));
            }
            if last_comment {
                text.push_str("  // the end\n");
            }
            text.push_str("}\n");
            if windows { text.replace('\n', "\r\n") } else { text }
        })
    }

    proptest! {
        #[test]
        fn setting_and_removing_gives_every_byte_back(text in file(), deep: bool) {
            let place = if deep { path(&["new", "inner"]) } else { path(&["new"]) };
            let mut all = Jsonc::parse(&text).unwrap();
            let made = all.set(&place, &json!({"x": [1, 2]})).unwrap();
            prop_assert_eq!(all.get(&place).unwrap().is_some(), true);
            all.remove(&made.unwrap_or(place)).unwrap();
            let empty = text.replace(['\r', '\n'], "") == "{}";
            if !empty {
                prop_assert_eq!(all.into_text(), text);
            }
        }

        #[test]
        fn any_text_can_be_tried(text in "[{}\\[\\]\",:a1/* \n\\\\]{0,40}") {
            if let Ok(mut all) = Jsonc::parse(&text) {
                let _ = all.set(&path(&["a", "b"]), &json!(1));
                prop_assert!(Jsonc::parse(&all.into_text()).is_ok());
            }
        }
    }
}
