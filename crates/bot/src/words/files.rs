//! Pictures and files that go along with a question.

use blance_shapes::ModelCard;

use super::{Lang, say};

/// What a file is, for sentences about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileWord {
    Picture,
    Pdf,
    Text,
}

pub fn cannot_read(lang: Lang, card: &ModelCard, what: FileWord) -> String {
    let (model, what) = (
        &card.name,
        match (lang, what) {
            (Lang::En, FileWord::Picture) => "pictures",
            (Lang::En, FileWord::Pdf) => "PDF files",
            (Lang::Id, FileWord::Picture) => "gambar",
            (Lang::Id, FileWord::Pdf) => "berkas PDF",
            (_, FileWord::Text) => "text",
        },
    );
    say!(
        lang,
        "{model} cannot read {what}. Nothing was sent. Choose another with /model.",
        "{model} tidak bisa membaca {what}. Tidak ada yang dikirim. Pilih yang lain dengan /model."
    )
}

pub fn too_large(lang: Lang, what: FileWord) -> String {
    match what {
        FileWord::Picture => say!(
            lang,
            "This picture is larger than 5 MB. Please send a smaller one.",
            "Gambar ini lebih dari 5 MB. Kirim yang lebih kecil."
        ),
        FileWord::Pdf => say!(
            lang,
            "This file is larger than 10 MB. Please send a smaller one.",
            "Berkas ini lebih dari 10 MB. Kirim yang lebih kecil."
        ),
        FileWord::Text => say!(
            lang,
            "This text is larger than 1 MB. Please send a smaller one.",
            "Teks ini lebih dari 1 MB. Kirim yang lebih kecil."
        ),
    }
}

pub fn unreadable(lang: Lang) -> String {
    say!(
        lang,
        "I can read text, pictures (PNG, JPEG, GIF, WebP), PDF files and text files. Nothing was sent.",
        "Saya bisa membaca teks, gambar (PNG, JPEG, GIF, WebP), berkas PDF, dan berkas teks. Tidak ada yang dikirim."
    )
}

pub fn file_not_loaded(lang: Lang) -> String {
    say!(
        lang,
        "The file could not be fetched from Telegram. Please send it again.",
        "Berkas tidak bisa diambil dari Telegram. Kirim sekali lagi."
    )
}

pub fn one_file(lang: Lang) -> String {
    say!(
        lang,
        "I read one file for each message. Only the first one was used.",
        "Saya membaca satu berkas untuk setiap pesan. Hanya yang pertama yang dipakai."
    )
}

/// Stands in the conversation where a file was, because files are not kept.
pub fn file_was_here(name: &str) -> String {
    format!("[The file \"{name}\" was sent with this message. It is no longer available.]")
}
