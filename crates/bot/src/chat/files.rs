//! Pictures and files. They are only in memory, only until the answer ends, and what does not fit is refused before a byte
//! of it is fetched.

use blance_client::attach::{AttachError, Attachment, FileKind};
use tokio::sync::OwnedSemaphorePermit;

use super::Ask;
use crate::telegram::{Incoming, Trouble};
use crate::words::{self, FileWord};

const PICTURE: usize = 5 << 20;
const PDF: usize = 10 << 20;
const TEXT: usize = 1 << 20;

const fn most(what: FileWord) -> usize {
    match what {
        FileWord::Picture => PICTURE,
        FileWord::Pdf => PDF,
        FileWord::Text => TEXT,
    }
}

const fn word(kind: FileKind) -> FileWord {
    match kind {
        FileKind::Image => FileWord::Picture,
        FileKind::Pdf => FileWord::Pdf,
        FileKind::Text => FileWord::Text,
    }
}

/// A file with its place in memory.
pub(super) struct Loaded {
    pub file: Attachment,
    _place: OwnedSemaphorePermit,
}

/// What Telegram says about the file of a message: number, name, size, and what it probably is.
struct Announced {
    id: String,
    name: String,
    size: usize,
    what: FileWord,
}

fn announced(message: &Incoming) -> Option<Announced> {
    let bytes = |size: u64| usize::try_from(size).unwrap_or(usize::MAX);
    if let Some(document) = &message.document {
        let name = if document.file_name.is_empty() { "file".to_owned() } else { document.file_name.clone() };
        // What it really is shows only in its bytes. Until then the largest size counts that this name allows.
        let ending = name.rsplit_once('.').map(|(_, ending)| ending.to_ascii_lowercase()).unwrap_or_default();
        let what = match ending.as_str() {
            "png" | "jpg" | "jpeg" | "gif" | "webp" => FileWord::Picture,
            "txt" | "md" | "csv" | "tsv" | "json" | "xml" | "yaml" | "yml" | "toml" | "ini" | "log" | "html"
            | "css" | "js" | "ts" | "py" | "rs" | "go" | "java" | "php" | "rb" | "sh" | "sql" => FileWord::Text,
            _ => FileWord::Pdf,
        };
        return Some(Announced { id: document.file_id.clone(), name, size: bytes(document.file_size), what });
    }
    // Telegram offers every picture in several sizes. The largest that fits is the best.
    let fits = message.photo.iter().filter(|size| bytes(size.file_size) <= PICTURE);
    let photo = fits.max_by_key(|size| size.width * size.height).or_else(|| message.photo.first())?;
    let (id, size) = (photo.file_id.clone(), bytes(photo.file_size));
    Some(Announced { id, name: "photo.jpg".to_owned(), size, what: FileWord::Picture })
}

impl Ask {
    /// Fetches the file of a message, if it has one. The error is what the person hears.
    pub(super) async fn load(&self, message: &Incoming) -> Result<Option<Loaded>, String> {
        let lang = self.lang;
        let Some(file) = announced(message) else { return Ok(None) };
        if file.size > most(file.what) {
            return Err(words::too_large(lang, file.what));
        }
        // The place is for the largest it may become, should the announced size be wrong.
        let size = if file.size == 0 { most(file.what) } else { file.size };
        let places = u32::try_from(size.div_ceil(1 << 10)).unwrap_or(u32::MAX);
        let place = self.chat.files.clone().try_acquire_many_owned(places).map_err(|_| words::busy(lang))?;
        let bytes = self.chat.telegram.file(&file.id, size).await.map_err(|trouble| match trouble {
            Trouble::TooLarge => words::too_large(lang, file.what),
            trouble => {
                tracing::warn!(error = %trouble, "a file was not fetched");
                words::file_not_loaded(lang)
            }
        })?;
        let file = Attachment::from_bytes(&file.name, bytes).map_err(|error| match error {
            AttachError::TooLarge { what, .. } => match what {
                "A picture" => words::too_large(lang, FileWord::Picture),
                "A text" => words::too_large(lang, FileWord::Text),
                _ => words::too_large(lang, FileWord::Pdf),
            },
            _ => words::unreadable(lang),
        })?;
        if file.bytes.len() > most(word(file.kind)) {
            return Err(words::too_large(lang, word(file.kind)));
        }
        self.can_be_read(&file).await?;
        Ok(Some(Loaded { file, _place: place }))
    }

    /// A model that cannot read a file is not asked, so that nobody pays for that answer. When the server does not say it
    /// now, the question goes out and the server decides.
    async fn can_be_read(&self, file: &Attachment) -> Result<(), String> {
        let input = match file.kind {
            FileKind::Image => "image",
            FileKind::Pdf => "pdf",
            FileKind::Text => return Ok(()),
        };
        let person = self.person;
        let cards = self.chat.home.server.ask(|server| async move { server.cards(person).await }).await;
        let cards = cards.unwrap_or_default();
        match cards.iter().find(|card| Some(&card.id) == self.user.model.as_ref()) {
            Some(card) if !card.input.iter().any(|kind| kind == input) => {
                Err(words::cannot_read(self.lang, card, word(file.kind)))
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::telegram::{Document, PhotoSize};

    use super::*;

    #[test]
    fn the_largest_picture_that_fits_is_taken() {
        let photo = |id: &str, side: u64, file_size: u64| PhotoSize {
            file_id: id.into(),
            file_size,
            width: side,
            height: side,
        };
        let photos = vec![photo("s", 90, 1_000), photo("m", 800, 4 << 20), photo("l", 2_560, 6 << 20)];
        let message = Incoming { photo: photos, ..Incoming::default() };
        assert_eq!(announced(&message).unwrap().id, "m");
        let message = Incoming { photo: vec![photo("l", 2_560, 6 << 20)], ..Incoming::default() };
        assert!(announced(&message).unwrap().size > PICTURE, "refused with a sentence, not left out");
    }

    #[test]
    fn a_name_only_decides_how_much_is_fetched() {
        let named = |name: &str| {
            let document = Document { file_id: "f".into(), file_name: name.into(), file_size: 5 };
            announced(&Incoming { document: Some(document), ..Incoming::default() }).unwrap()
        };
        assert_eq!(named("a.PNG").what, FileWord::Picture);
        assert_eq!((named("notes.TXT").what, named("a.pdf").what), (FileWord::Text, FileWord::Pdf));
        assert_eq!((named("notes").what, named("").name.as_str()), (FileWord::Pdf, "file"));
        assert!(announced(&Incoming::default()).is_none());
    }
}
