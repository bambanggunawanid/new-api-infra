use crate::json::{Broken, Cursor, Kind, Node, Text, unescape};

/// A step into a body.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Step {
    Key(String),
    Item(usize),
}

/// Where a byte of a body stands, as steps from the top.
///
/// The scanner remembers no path while it reads, because that would slow every request down. The few that are refused
/// are walked a second time up to the byte that was wrong.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Path(Vec<Step>);

/// Longer keys are cut in a path.
const LONGEST_KEY: usize = 64;
/// Longer paths are cut: a body can be 128 levels deep.
const LONGEST: usize = 400;

fn cut(mut path: String) -> String {
    path.truncate(path.floor_char_boundary(LONGEST));
    path
}

impl Path {
    pub fn to(body: &[u8], at: usize) -> Self {
        let mut levels = Vec::new();
        // Stops at the byte, or at the first thing that is not JSON.
        let _ = walk(body, at, &mut levels);
        Self(levels.into_iter().filter_map(|level| level.step(body)).collect())
    }

    /// `input[0].tools[2].type`
    pub fn brackets(&self) -> String {
        let mut out = String::new();
        for step in &self.0 {
            match step {
                Step::Key(key) => {
                    if !out.is_empty() {
                        out.push('.');
                    }
                    out.push_str(key);
                }
                Step::Item(index) => out.push_str(&format!("[{index}]")),
            }
        }
        cut(out)
    }

    /// `input.0.tools.2.type`, the way Anthropic's API writes it.
    pub fn dots(&self) -> String {
        let steps = self.0.iter().map(|step| match step {
            Step::Key(key) => key.clone(),
            Step::Item(index) => index.to_string(),
        });
        cut(steps.collect::<Vec<_>>().join("."))
    }

    /// The object or array around the value.
    pub fn parent(mut self) -> Self {
        self.0.pop();
        self
    }
}

/// An open object or array on the way.
struct Level {
    object: bool,
    first: bool,
    /// Items begun so far.
    items: usize,
    key: Option<Text>,
}

impl Level {
    fn step(self, body: &[u8]) -> Option<Step> {
        if self.object {
            Some(Step::Key(unescape(self.key?.span.of(body)).chars().take(LONGEST_KEY).collect()))
        } else {
            self.items.checked_sub(1).map(Step::Item)
        }
    }
}

/// Reads the body once from the front until it reaches `at`. `levels` is then the way there. One pass and no more,
/// because a body can be large and deep at the same time.
fn walk(body: &[u8], at: usize, levels: &mut Vec<Level>) -> Result<(), Broken> {
    let mut cursor = Cursor::new(body);
    loop {
        let kind = cursor.kind()?;
        if cursor.pos() >= at {
            return Ok(());
        }
        if matches!(kind, Kind::Object | Kind::Array) {
            cursor.enter()?;
            levels.push(Level { object: kind == Kind::Object, first: true, items: 0, key: None });
        } else {
            cursor.skip()?;
        }
        while let Some(level) = levels.last_mut() {
            if cursor.pos() > at {
                return Ok(());
            }
            let more = if level.object {
                let key = cursor.key(&mut level.first)?;
                level.key = key.or(level.key);
                if key.is_some_and(|key| key.span.end >= at) {
                    return Ok(());
                }
                key.is_some()
            } else {
                cursor.item(&mut level.first)?
            };
            if more {
                level.items += 1;
                break;
            }
            levels.pop();
        }
        if levels.is_empty() {
            return Ok(());
        }
    }
}

/// The value at a place found by the scanner, for the texts of errors.
pub(super) fn value_at(body: &[u8], at: usize) -> Option<Node<'_>> {
    let span = Cursor::at(body, at).skip().ok()?;
    Node::parse(span.of(body)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_way_to_a_byte() {
        let body = r#" {"a":1, "input":[{"x":[]},{"tools":[{},{"type":"web"}],"\u0062":2}]}"#;
        for (needle, brackets, dots) in [
            ("\"web\"", "input[1].tools[1].type", "input.1.tools.1.type"),
            ("\"type\"", "input[1].tools[1].type", "input.1.tools.1.type"),
            ("2}", "input[1].b", "input.1.b"),
            ("1, ", "a", "a"),
            ("[{\"x\"", "input", "input"),
            ("{\"type\"", "input[1].tools[1]", "input.1.tools.1"),
            ("{\"x\"", "input[0]", "input.0"),
        ] {
            let path = Path::to(body.as_bytes(), body.find(needle).unwrap());
            assert_eq!((path.brackets().as_str(), path.dots().as_str()), (brackets, dots), "{needle}");
        }
        assert_eq!(Path::to(body.as_bytes(), 0).brackets(), "");
        assert_eq!(Path::to(body.as_bytes(), 9999).brackets(), "");
        assert_eq!(Path::to(b"{\"a\":[1,", 7).brackets(), "a[1]");
        assert_eq!(Path::to(b"{\"a\":[1]}", 6).parent().brackets(), "a");
    }
}
