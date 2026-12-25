//! Files that go along with a question: pictures, PDF files, and text of any kind.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use bytes::Bytes;
use data_encoding::{BASE64, HEXLOWER};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::text::short_line;

/// The maker takes pictures up to 10 MB in base64, which is three quarters of that in the file.
pub const LARGEST_IMAGE: u64 = 7_500_000;
/// With base64 this leaves room for a question in the 32 MB that one request may have.
pub const LARGEST_PDF: u64 = 22_000_000;
/// Half a million tokens at least. More does not fit into most models.
pub const LARGEST_TEXT: u64 = 2_000_000;
/// Files for one question.
pub const MOST_FILES: usize = 20;

/// What a file is, by its first bytes and never by its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Image,
    Pdf,
    Text,
}

/// A file that was read and can be sent.
#[derive(Clone, PartialEq, Eq)]
pub struct Attachment {
    /// The name without folders, safe to show.
    pub name: String,
    pub kind: FileKind,
    /// `image/png`, `application/pdf`, `text/plain` …
    pub mime: &'static str,
    pub bytes: Bytes,
    pub sha256: String,
}

impl std::fmt::Debug for Attachment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Attachment")
            .field("name", &self.name)
            .field("mime", &self.mime)
            .field("size", &self.bytes.len())
            .finish_non_exhaustive()
    }
}

/// Why a file cannot be sent.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AttachError {
    #[error("There is no file {0}.")]
    Missing(String),
    #[error("{0} is not a file.")]
    NotAFile(String),
    #[error("{0} may not be read.")]
    Forbidden(String),
    #[error("{0} could not be read.")]
    Unreadable(String),
    #[error("{0} is empty.")]
    Empty(String),
    #[error("{name} is too large. {what} may have {most} MB at most.")]
    TooLarge { name: String, what: &'static str, most: &'static str },
    #[error("{0} is not text, a PDF or a picture (PNG, JPEG, WebP, GIF).")]
    NotSupported(String),
    #[error("{0} files at most fit into one question.")]
    TooMany(usize),
}

impl Attachment {
    /// Reads a file. It never waits for a pipe and never reads more than the limit.
    ///
    /// # Errors
    /// [`AttachError`] names the file and what is wrong with it.
    pub fn read(path: &Path) -> Result<Self, AttachError> {
        let name = name_of(path);
        let trouble = |error: &std::io::Error| match error.kind() {
            std::io::ErrorKind::NotFound => AttachError::Missing(name.clone()),
            std::io::ErrorKind::PermissionDenied => AttachError::Forbidden(name.clone()),
            _ => AttachError::Unreadable(name.clone()),
        };
        // Asked before opening: opening a pipe would wait for its other end.
        if !std::fs::metadata(path).map_err(|e| trouble(&e))?.is_file() {
            return Err(AttachError::NotAFile(name));
        }
        let file = File::open(path).map_err(|e| trouble(&e))?;
        let mut bytes = Vec::new();
        file.take(LARGEST_PDF + 1).read_to_end(&mut bytes).map_err(|e| trouble(&e))?;
        Self::from_bytes(&name, bytes)
    }

    /// Takes bytes that are already here, for example a picture from the clipboard.
    ///
    /// # Errors
    /// As [`Attachment::read`].
    pub fn from_bytes(name: &str, bytes: Vec<u8>) -> Result<Self, AttachError> {
        let name = name_of(Path::new(name));
        if bytes.is_empty() {
            return Err(AttachError::Empty(name));
        }
        let (kind, mime) = kind_of(&bytes).ok_or_else(|| {
            // A long text is cut before it is looked at, so its size is the likelier problem.
            if bytes.len() as u64 > LARGEST_PDF {
                AttachError::TooLarge { name: name.clone(), what: "A file", most: "22" }
            } else {
                AttachError::NotSupported(name.clone())
            }
        })?;
        let (what, most) = match kind {
            FileKind::Image => ("A picture", (LARGEST_IMAGE, "7,5")),
            FileKind::Pdf => ("A PDF", (LARGEST_PDF, "22")),
            FileKind::Text => ("A text", (LARGEST_TEXT, "2")),
        };
        if bytes.len() as u64 > most.0 {
            return Err(AttachError::TooLarge { name, what, most: most.1 });
        }
        let sha256 = HEXLOWER.encode(&Sha256::digest(&bytes));
        Ok(Self { name, kind, mime, bytes: bytes.into(), sha256 })
    }

    /// The block of a message in Anthropic's format. Text goes as text, so that every model can read it.
    pub(crate) fn block(&self) -> Value {
        let source = || json!({"type": "base64", "media_type": self.mime, "data": BASE64.encode(&self.bytes)});
        match self.kind {
            FileKind::Image => json!({"type": "image", "source": source()}),
            FileKind::Pdf => json!({"type": "document", "title": self.name, "source": source()}),
            FileKind::Text => {
                let text = String::from_utf8_lossy(&self.bytes);
                let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
                json!({"type": "text", "text": format!("File {}:\n\n{text}", self.name)})
            }
        }
    }
}

/// Reads several files.
///
/// # Errors
/// The first problem.
pub fn read_all<P: AsRef<Path>>(paths: &[P]) -> Result<Vec<Attachment>, AttachError> {
    if paths.len() > MOST_FILES {
        return Err(AttachError::TooMany(MOST_FILES));
    }
    paths.iter().map(|path| Attachment::read(path.as_ref())).collect()
}

fn name_of(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
    let name = short_line(&name, 120);
    if name.is_empty() { "file".to_owned() } else { name }
}

fn kind_of(bytes: &[u8]) -> Option<(FileKind, &'static str)> {
    let begins = |mark: &[u8]| bytes.starts_with(mark);
    if begins(b"\x89PNG\r\n\x1a\n") {
        Some((FileKind::Image, "image/png"))
    } else if begins(b"\xff\xd8\xff") {
        Some((FileKind::Image, "image/jpeg"))
    } else if begins(b"GIF87a") || begins(b"GIF89a") {
        Some((FileKind::Image, "image/gif"))
    } else if begins(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some((FileKind::Image, "image/webp"))
    } else if begins(b"%PDF-") {
        Some((FileKind::Pdf, "application/pdf"))
    } else {
        // A zero byte is the usual sign of a binary file that happens to be valid UTF-8.
        let text = std::str::from_utf8(bytes).is_ok_and(|text| !text.contains('\0'));
        text.then_some((FileKind::Text, "text/plain"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_content_decides_and_not_the_name() {
        let cases: [(&[u8], &str); 7] = [
            (b"\x89PNG\r\n\x1a\nrest", "image/png"),
            (b"\xff\xd8\xff\xe0", "image/jpeg"),
            (b"GIF89a..", "image/gif"),
            (b"RIFF\x01\x02\x03\x04WEBPVP8 ", "image/webp"),
            (b"%PDF-1.7\n", "application/pdf"),
            (b"fn main() {}", "text/plain"),
            ("é🙂".as_bytes(), "text/plain"),
        ];
        for (bytes, mime) in cases {
            assert_eq!(Attachment::from_bytes("x.exe", bytes.to_vec()).unwrap().mime, mime);
        }
        for bad in [&b"MZ\x90\x00\x03\x00\xff"[..], b"a\0b", b"RIFF\x01\x02\x03\x04WAVE\xff"] {
            assert_eq!(Attachment::from_bytes("x.png", bad.to_vec()), Err(AttachError::NotSupported("x.png".into())));
        }
        assert_eq!(Attachment::from_bytes("x", vec![]), Err(AttachError::Empty("x".into())));
    }

    #[test]
    fn a_name_cannot_steer_a_terminal_or_name_a_folder() {
        let file = Attachment::from_bytes("../a/\u{1b}]0;x\u{7}b\u{202e}\nc.txt", b"x".to_vec()).unwrap();
        assert_eq!(file.name, "b c.txt");
        let hash = "2d711642b726b04401627ca9fbac32f5c8530fb1903cc4db02258717921a4881";
        assert_eq!(file.sha256, hash);
    }

    #[test]
    fn each_kind_has_its_limit_and_the_sentence_names_it() {
        let mut picture = b"\x89PNG\r\n\x1a\n".to_vec();
        picture.resize(7_500_001, 0);
        let error = Attachment::from_bytes("a.png", picture).unwrap_err();
        assert_eq!(error.to_string(), "a.png is too large. A picture may have 7,5 MB at most.");
        let error = Attachment::from_bytes("a.log", vec![b'x'; 2_000_001]).unwrap_err();
        assert_eq!(error.to_string(), "a.log is too large. A text may have 2 MB at most.");
    }

    #[test]
    fn files_are_read_and_folders_are_not() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, "\u{feff}halo").unwrap();
        let file = Attachment::read(&path).unwrap();
        assert_eq!(file.block(), json!({"type": "text", "text": "File a.txt:\n\nhalo"}));
        assert!(matches!(Attachment::read(dir.path()), Err(AttachError::NotAFile(_))));
        assert_eq!(Attachment::read(&dir.path().join("no")), Err(AttachError::Missing("no".into())));
        let many = vec![path; 21];
        assert_eq!(read_all(&many), Err(AttachError::TooMany(20)));
        assert_eq!(read_all(&many[..2]).unwrap().len(), 2);
    }
}
