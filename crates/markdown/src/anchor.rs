//! Names of headings.

use std::collections::HashMap;

use crate::tree::{Block, Run};

const MAX_CHARS: usize = 80;

/// Hands out names that are unique in one document.
#[derive(Debug, Default)]
pub(crate) struct Names {
    // Every name given so far, with the number to try next when it is wanted again.
    used: HashMap<String, u32>,
}

impl Names {
    /// Names every heading in these blocks. `before` holds the names given to earlier blocks.
    pub fn assign(&mut self, blocks: &mut [Block], before: Option<&Self>) {
        for block in blocks {
            match block {
                Block::Heading(h) => h.anchor = self.next(slug(&h.text), before),
                Block::Quote(inner) => self.assign(inner, before),
                Block::List { items, .. } => {
                    for item in items {
                        self.assign(&mut item.blocks, before);
                    }
                }
                _ => {}
            }
        }
    }

    fn count(&self, name: &str, before: Option<&Self>) -> Option<u32> {
        self.used.get(name).or_else(|| before.and_then(|b| b.used.get(name))).copied()
    }

    fn next(&mut self, base: String, before: Option<&Self>) -> String {
        let Some(mut n) = self.count(&base, before) else {
            self.used.insert(base.clone(), 1);
            return base;
        };
        loop {
            let name = format!("{base}-{n}");
            n = n.saturating_add(1);
            if self.count(&name, before).is_none() {
                self.used.insert(base, n);
                self.used.insert(name.clone(), 1);
                return name;
            }
        }
    }
}

/// `How it works` becomes `how-it-works`. An underscore stays, so that an error code is its own name.
fn slug(runs: &[Run]) -> String {
    let mut out = String::new();
    let mut length = 0;
    let mut gap = false;
    for c in runs.iter().flat_map(|r| r.text.chars()) {
        if length >= MAX_CHARS {
            break;
        }
        if c.is_alphanumeric() || c == '_' {
            if gap && !out.is_empty() {
                out.push('-');
                length += 1;
            }
            gap = false;
            out.extend(c.to_lowercase());
            length += 1;
        } else if c.is_whitespace() || c == '-' || c == '/' || c == '.' {
            gap = true;
        }
    }
    if out.is_empty() { "section".to_owned() } else { out }
}

#[cfg(test)]
mod tests {
    use crate::parse;

    fn anchors(text: &str) -> Vec<String> {
        parse(text).headings().iter().map(|h| h.anchor.clone()).collect()
    }

    #[test]
    fn names_are_readable_and_unique() {
        assert_eq!(
            anchors(
                "# How it works\n\n## `rate_limited`\n\n## /v1/messages\n\n# How it works\n\n# How it works 1\n\n# How it works\n\n# ???\n\n> # In a quote"
            ),
            [
                "how-it-works",
                "rate_limited",
                "v1-messages",
                "how-it-works-1",
                "how-it-works-1-1",
                "how-it-works-2",
                "section",
                "in-a-quote"
            ]
        );
    }
}
