//! Every sentence of the customers' bot, in English and Indonesian.
//!
//! None of them sells anything, names an amount to pay in, or leads to a page: Telegram's rules allow a bot like this one
//! only while nothing in it leads to a payment (60-clients.md 11.1). A test at the end of this file reads all of them.
//!
//! The website is in English only. So the names of its pages and buttons stay English in both languages.

mod account;
mod chat;
mod files;
mod link;
mod notices;
mod settings;

use blance_common::{Ms, Zone, month_name};
use blance_money::{Micros, text};
use blance_shapes::CapPeriod;

pub use account::*;
pub use chat::*;
pub use files::*;
pub use link::*;
pub use notices::notice;
pub use settings::*;

/// The language of a reader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    En,
    Id,
}

/// One sentence in both languages.
macro_rules! say {
    ($lang:expr, $en:literal, $id:literal) => {
        match $lang {
            $crate::words::Lang::En => format!($en),
            $crate::words::Lang::Id => format!($id),
        }
    };
}
use say;

impl Lang {
    /// The language of the person's Telegram: Indonesian when it is that, English for everybody else.
    pub fn of_app(code: &str) -> Self {
        let first = code.split('-').next().unwrap_or_default();
        if first.eq_ignore_ascii_case("id") { Self::Id } else { Self::En }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Id => "id",
        }
    }

    pub const fn of_tiles(self) -> blance_tiles::Lang {
        match self {
            Self::En => blance_tiles::Lang::En,
            Self::Id => blance_tiles::Lang::Id,
        }
    }
}

/// `per month`; nothing for a cap that never starts again.
fn per(lang: Lang, period: CapPeriod) -> &'static str {
    match (lang, period) {
        (Lang::En, CapPeriod::Total) => "in total",
        (Lang::En, CapPeriod::Day) => "per day",
        (Lang::En, CapPeriod::Week) => "per week",
        (Lang::En, CapPeriod::Month) => "per month",
        (Lang::Id, CapPeriod::Total) => "seluruhnya",
        (Lang::Id, CapPeriod::Day) => "per hari",
        (Lang::Id, CapPeriod::Week) => "per minggu",
        (Lang::Id, CapPeriod::Month) => "per bulan",
    }
}

/// ` this month`, with the space before it.
fn now_in(lang: Lang, period: CapPeriod) -> &'static str {
    match (lang, period) {
        (_, CapPeriod::Total) => "",
        (Lang::En, CapPeriod::Day) => " today",
        (Lang::En, CapPeriod::Week) => " this week",
        (Lang::En, CapPeriod::Month) => " this month",
        (Lang::Id, CapPeriod::Day) => " hari ini",
        (Lang::Id, CapPeriod::Week) => " minggu ini",
        (Lang::Id, CapPeriod::Month) => " bulan ini",
    }
}

/// `Rp 4.210 of Rp 25.000 used this month`
fn used(lang: Lang, spent: Micros, cap: Micros, period: CapPeriod) -> String {
    let (spent, cap, when) = (text::rupiah(spent), text::rupiah(cap), now_in(lang, period));
    say!(lang, "{spent} of {cap} used{when}", "{spent} dari {cap} terpakai{when}")
}

/// `23 Dec 2026, 14:32 WIB`
fn moment(lang: Lang, at: Ms, zone: &Zone) -> String {
    let day = zone.civil(at);
    let long = month_name(day.month);
    let month = match (lang, day.month) {
        (Lang::Id, 5) => "Mei",
        (Lang::Id, 8) => "Agu",
        (Lang::Id, 10) => "Okt",
        (Lang::Id, 12) => "Des",
        _ => long.get(..3).unwrap_or(long),
    };
    format!("{} {month} {}, {:02}:{:02} {}", day.day, day.year, day.hour, day.minute, zone.label(at))
}

/// Where to write. Without an address of support the website has one.
fn write_to(lang: Lang, support: &str) -> String {
    if support.is_empty() {
        say!(
            lang,
            "write to our support; the address is on our website",
            "tulis ke dukungan kami; alamatnya ada di situs web kami"
        )
    } else {
        say!(lang, "write to {support}", "tulis ke {support}")
    }
}

/// The menu of commands.
pub fn commands(lang: Lang, chat: bool) -> Vec<(&'static str, String)> {
    let mut all = vec![
        ("balance", say!(lang, "Your balance as a picture", "Saldomu dalam gambar")),
        ("usage", say!(lang, "Today, 7 days and this month", "Hari ini, 7 hari, dan bulan ini")),
        ("keys", say!(lang, "Your keys, and a button to pause them", "Kunci-kuncimu, dan tombol untuk menjedanya")),
        ("settings", say!(lang, "Notices and language", "Pemberitahuan dan bahasa")),
        ("unlink", say!(lang, "Disconnect this Telegram", "Putuskan Telegram ini")),
        ("privacy", say!(lang, "What happens with your data", "Apa yang terjadi dengan datamu")),
        ("help", say!(lang, "All commands", "Semua perintah")),
    ];
    if chat {
        all.insert(0, ("new", say!(lang, "Start a new conversation", "Mulai percakapan baru")));
        all.insert(1, ("model", say!(lang, "Choose the model that answers", "Pilih model yang menjawab")));
    }
    all
}

/// Shown on the bot's page before anybody writes to it.
pub fn description(lang: Lang, brand: &str) -> String {
    say!(
        lang,
        "See the balance, usage and keys of your {brand} account, and get notices.",
        "Lihat saldo, pemakaian, dan kunci akun {brand} milikmu, dan terima pemberitahuan."
    )
}

pub fn help(lang: Lang, chat: bool) -> String {
    let title = say!(lang, "Commands", "Perintah");
    let mut all = commands(lang, chat);
    // Not in the menu, where it would look like something to do.
    all.push(("paysupport", say!(lang, "Where to ask about a payment", "Tempat bertanya soal pembayaran")));
    let lines: Vec<String> = all.into_iter().map(|(name, about)| format!("/{name}: {about}")).collect();
    let end = say!(
        lang,
        "Everything here is also on our website. Never send a key or a password to this bot.",
        "Semua yang ada di sini juga ada di situs web kami. Jangan pernah mengirim kunci atau kata sandi ke bot ini."
    );
    format!("{title}\n{}\n\n{end}", lines.join("\n"))
}

pub fn unknown_command(lang: Lang) -> String {
    say!(
        lang,
        "This bot does not know that command. /help shows all of them.",
        "Bot ini tidak mengenal perintah itu. /help menunjukkan semuanya."
    )
}

/// Only what is true: without chat the bot has no conversation to forget.
pub fn privacy(lang: Lang, chat: bool, support: &str) -> String {
    let write = write_to(lang, support);
    let talk = match (lang, chat) {
        (_, false) => "",
        (Lang::En, true) => {
            "\n\nWhat you ask goes to the maker of the model you chose. The bot has a conversation only in its memory. It is gone after 24 hours without a message, with /new, with /unlink, or when the bot restarts."
        }
        (Lang::Id, true) => {
            "\n\nApa yang kamu tanyakan dikirim ke pembuat model yang kamu pilih. Percakapan hanya ada di memori bot. Percakapan hilang setelah 24 jam tanpa pesan, dengan /new, dengan /unlink, atau saat bot dimulai ulang."
        }
    };
    match lang {
        Lang::En => format!(
            "What this bot keeps\n\
             Your Telegram user id, your language, the country you connected from, the model you chose, and which notices you want. They are deleted 90 days after you disconnect. Your name is shown once on our website when you connect, then it is deleted.\n\n\
             What it does not keep\n\
             Your phone number, what you write, and your files.{talk}\n\n\
             Chats with bots are not end-to-end encrypted in Telegram. Do not send keys or passwords.\n\n\
             The whole privacy policy is on our website. For questions, {write}."
        ),
        Lang::Id => format!(
            "Yang disimpan bot ini\n\
             ID pengguna Telegram-mu, bahasamu, negara tempat kamu menghubungkan bot, model yang kamu pilih, dan pemberitahuan yang kamu mau. Semuanya dihapus 90 hari setelah kamu memutuskan hubungan. Namamu ditampilkan sekali di situs web kami saat kamu menghubungkan bot, lalu dihapus.\n\n\
             Yang tidak disimpan\n\
             Nomor teleponmu, apa yang kamu tulis, dan berkasmu.{talk}\n\n\
             Percakapan dengan bot tidak dienkripsi ujung ke ujung di Telegram. Jangan mengirim kunci atau kata sandi.\n\n\
             Kebijakan privasi lengkap ada di situs web kami. Untuk pertanyaan, {write}."
        ),
    }
}

pub fn paysupport(lang: Lang, support: &str) -> String {
    let write = write_to(lang, support);
    say!(
        lang,
        "We do not take payments in Telegram. For questions about a payment, {write}.",
        "Kami tidak menerima pembayaran di Telegram. Untuk pertanyaan soal pembayaran, {write}."
    )
}

// ── What can go wrong anywhere ──

pub fn unreachable(lang: Lang, brand: &str) -> String {
    if brand.is_empty() {
        return say!(
            lang,
            "Our service is not reachable right now. Please try again in a few minutes.",
            "Layanan kami sedang tidak bisa dihubungi. Coba lagi beberapa menit lagi."
        );
    }
    say!(
        lang,
        "{brand} is not reachable right now. Please try again in a few minutes.",
        "{brand} sedang tidak bisa dihubungi. Coba lagi beberapa menit lagi."
    )
}

pub fn on_hold(lang: Lang, support: &str) -> String {
    let write = write_to(lang, support);
    say!(
        lang,
        "Your account is on hold. Until that is settled, this bot does nothing. For questions, {write}.",
        "Akunmu sedang ditahan. Sampai itu selesai, bot ini tidak melakukan apa-apa. Untuk pertanyaan, {write}."
    )
}

pub fn too_fast(lang: Lang) -> String {
    say!(lang, "Too many messages. Please wait a minute.", "Terlalu banyak pesan. Tunggu satu menit.")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whole words that sell, name a way to pay, or lead somewhere.
    const FORBIDDEN: &[&str] = &[
        "add credit",
        "top up",
        "top-up",
        "topup",
        "buy",
        "purchase",
        "order now",
        "checkout",
        "price",
        "prices",
        "pricing",
        "qris",
        "bank",
        "e-wallet",
        "crypto",
        "usdt",
        "voucher",
        "promo",
        "discount",
        "package",
        "pack",
        "packs",
        "stars",
        "money page",
        "isi saldo",
        "isi ulang",
        "tambah kredit",
        "tambah saldo",
        "beli",
        "membeli",
        "harga",
        "rekening",
        "transfer",
        "diskon",
        "paket",
        "bayar sekarang",
        "billing",
        "money",
    ];

    /// The words of a source file that a person can see: what stands between quotes, without the tests.
    fn texts(source: &str) -> String {
        let source = source.split("#[cfg(test)]").next().unwrap_or_default();
        let lines = source.lines().map(str::trim_start).filter(|line| !line.starts_with("//"));
        lines.collect::<Vec<_>>().join("\n").to_lowercase()
    }

    #[test]
    fn e39_no_text_of_the_customers_bot_leads_to_a_payment() {
        let files = [
            ("mod", include_str!("mod.rs")),
            ("account", include_str!("account.rs")),
            ("chat", include_str!("chat.rs")),
            ("files", include_str!("files.rs")),
            ("link", include_str!("link.rs")),
            ("notices", include_str!("notices.rs")),
            ("settings", include_str!("settings.rs")),
        ];
        // The list is complete: a new file with texts must be added here.
        let there = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src/words")).unwrap().count();
        assert_eq!(there, files.len());
        for (name, source) in files {
            let text = texts(source);
            for address in ["http", "www.", "t.me", "/app", "://"] {
                assert!(!text.contains(address), "{name} leads somewhere: {address}");
            }
            for forbidden in FORBIDDEN {
                let found = text.match_indices(forbidden).find(|(at, _)| {
                    let letter = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
                    !letter(text[..*at].chars().next_back()) && !letter(text[at + forbidden.len()..].chars().next())
                });
                let around = found.map(|(at, _)| text[at.saturating_sub(40)..].chars().take(90).collect::<String>());
                // The crate for amounts has this name.
                let around = around.filter(|around| !around.contains("blance_money"));
                assert_eq!(around, None, "{name} says {forbidden:?}");
            }
        }
    }

    #[test]
    fn the_language_follows_the_app() {
        assert_eq!((Lang::of_app("id"), Lang::of_app("id-ID")), (Lang::Id, Lang::Id));
        assert_eq!((Lang::of_app("en"), Lang::of_app(""), Lang::of_app("idx")), (Lang::En, Lang::En, Lang::En));
    }

    #[test]
    fn times_and_periods_are_written_as_the_reader_knows_them() {
        let (at, zone) = (Ms::parse("2026-12-23T07:32:00Z").unwrap(), Zone::jakarta());
        assert_eq!(moment(Lang::En, at, &zone), "23 Dec 2026, 14:32 WIB");
        assert_eq!(moment(Lang::Id, at, &zone), "23 Des 2026, 14:32 WIB");
        let rp = Micros::rupiah;
        assert_eq!(used(Lang::En, rp(4_210), rp(25_000), CapPeriod::Month), "Rp 4.210 of Rp 25.000 used this month");
        assert_eq!(used(Lang::Id, rp(4_210), rp(25_000), CapPeriod::Total), "Rp 4.210 dari Rp 25.000 terpakai");
    }

    #[test]
    fn a_missing_support_address_leaves_whole_sentences() {
        assert_eq!(
            paysupport(Lang::En, "s@x.id"),
            "We do not take payments in Telegram. For questions about a payment, write to s@x.id."
        );
        assert!(paysupport(Lang::Id, "").ends_with("alamatnya ada di situs web kami."));
        assert!(unreachable(Lang::En, "").starts_with("Our service is not reachable"));
    }
}
