use std::ops::Range;

use serde_json::Value;

use crate::setup::SetupError;

const DEEPEST: usize = 64;

/// A value and its place in the text.
#[derive(Debug)]
pub(super) struct Node {
    pub span: Range<usize>,
    /// Members, when it is an object.
    pub members: Option<Vec<Member>>,
}

#[derive(Debug)]
pub(super) struct Member {
    pub key: String,
    /// Where the key begins, with its quote.
    pub start: usize,
    pub value: Node,
}

/// Reads JSON with comments and with commas behind the last entry.
pub(super) struct Reader<'a> {
    pub text: &'a str,
    pub at: usize,
}

impl Reader<'_> {
    pub fn wrong(&self, why: &'static str) -> SetupError {
        let before = self.text.as_bytes().get(..self.at).unwrap_or_default();
        SetupError::Syntax { line: before.iter().filter(|b| **b == b'\n').count() + 1, why }
    }

    pub fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    /// Passes white space and comments.
    pub fn space(&mut self) -> Result<(), SetupError> {
        loop {
            let rest = &self.text[self.at..];
            if let Some(b' ' | b'\t' | b'\r' | b'\n') = self.peek() {
                self.at += 1;
            } else if rest.starts_with("//") {
                self.at += rest.find('\n').unwrap_or(rest.len());
            } else if rest.starts_with("/*") {
                self.at += rest.find("*/").ok_or_else(|| self.wrong("a comment has no end"))? + 2;
            } else {
                return Ok(());
            }
        }
    }

    pub fn value(&mut self, depth: usize) -> Result<Node, SetupError> {
        if depth > DEEPEST {
            return Err(self.wrong("it is nested too deeply"));
        }
        let start = self.at;
        let members = match self.peek() {
            Some(b'{') => Some(self.object(depth)?),
            Some(b'[') => {
                self.array(depth)?;
                None
            }
            Some(b'"') => {
                self.string()?;
                None
            }
            Some(_) => {
                self.word()?;
                None
            }
            None => return Err(self.wrong("a value is missing")),
        };
        Ok(Node { span: start..self.at, members })
    }

    fn object(&mut self, depth: usize) -> Result<Vec<Member>, SetupError> {
        self.at += 1;
        let mut members = Vec::new();
        loop {
            self.space()?;
            match self.peek() {
                Some(b'}') => {
                    self.at += 1;
                    return Ok(members);
                }
                Some(b'"') => {}
                _ => return Err(self.wrong("a name in quotes is expected")),
            }
            let start = self.at;
            let key = self.string()?;
            self.space()?;
            if self.peek() != Some(b':') {
                return Err(self.wrong("a colon is missing"));
            }
            self.at += 1;
            self.space()?;
            let value = self.value(depth + 1)?;
            members.push(Member { key, start, value });
            self.separator(b'}')?;
        }
    }

    fn array(&mut self, depth: usize) -> Result<(), SetupError> {
        self.at += 1;
        loop {
            self.space()?;
            if self.peek() == Some(b']') {
                self.at += 1;
                return Ok(());
            }
            self.value(depth + 1)?;
            self.separator(b']')?;
        }
    }

    /// A comma, or the closing bracket without passing it.
    fn separator(&mut self, close: u8) -> Result<(), SetupError> {
        self.space()?;
        match self.peek() {
            Some(b',') => {
                self.at += 1;
                Ok(())
            }
            Some(byte) if byte == close => Ok(()),
            _ => Err(self.wrong("a comma is missing")),
        }
    }

    fn string(&mut self) -> Result<String, SetupError> {
        let start = self.at;
        self.at += 1;
        loop {
            match self.peek() {
                Some(b'"') => {
                    self.at += 1;
                    let raw = &self.text[start..self.at];
                    return serde_json::from_str(raw).map_err(|_| self.wrong("a text is not well formed"));
                }
                Some(b'\\') => self.at += 2,
                Some(b'\n') | None => return Err(self.wrong("a text has no end")),
                Some(_) => self.at += 1,
            }
        }
    }

    fn word(&mut self) -> Result<(), SetupError> {
        let rest = &self.text[self.at..];
        let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || "+-.".contains(c))).unwrap_or(rest.len());
        if serde_json::from_str::<Value>(&rest[..end]).is_err() {
            return Err(self.wrong("a value is not well formed"));
        }
        self.at += end;
        Ok(())
    }
}
