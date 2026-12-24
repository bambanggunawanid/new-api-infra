use super::{Lang, say};

pub fn settings(lang: Lang) -> String {
    say!(
        lang,
        "Choose which notices come to Telegram. Press one to switch it on or off.\n\nMessages about a new sign-in and a newly connected program always come. Between 22:00 and 07:00 notices come without a sound.\n\nNotices by e-mail are set on our website.",
        "Pilih pemberitahuan yang masuk ke Telegram. Tekan salah satu untuk menyalakan atau mematikannya.\n\nPesan tentang login baru dan program yang baru terhubung selalu dikirim. Antara pukul 22:00 dan 07:00 pemberitahuan masuk tanpa suara.\n\nPemberitahuan lewat e-mail diatur di situs web kami."
    )
}

/// The four notices that can be switched off, by their name in the button.
pub fn notice_name(lang: Lang, kind: &str) -> String {
    match kind {
        "low_balance" => say!(lang, "Low balance", "Saldo rendah"),
        "key_near_cap" => say!(lang, "Key near its cap", "Kunci hampir mencapai batas"),
        "key_at_cap" => say!(lang, "Key at its cap", "Kunci mencapai batas"),
        _ => say!(lang, "Payment credited", "Pembayaran masuk"),
    }
}

pub fn on_or_off(lang: Lang, is_on: bool) -> String {
    if is_on { say!(lang, "on", "nyala") } else { say!(lang, "off", "mati") }
}

/// The name of a language in that language.
pub const fn own_name(lang: Lang) -> &'static str {
    match lang {
        Lang::En => "English",
        Lang::Id => "Bahasa Indonesia",
    }
}

pub fn saved(lang: Lang) -> String {
    say!(lang, "Saved", "Tersimpan")
}
