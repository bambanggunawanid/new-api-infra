//! Connecting and disconnecting.

use blance_money::{Micros, text};
use blance_shapes::{CapPeriod, LinkOffer};

use super::{Lang, per, say, write_to};

pub fn stranger(lang: Lang, brand: &str) -> String {
    say!(
        lang,
        "This bot works with your {brand} account. To connect it, sign in on our website, open Account, then Telegram, and press Connect.",
        "Bot ini untuk akun {brand} kamu. Untuk menghubungkannya, masuk di situs web kami, buka Account, lalu Telegram, dan tekan Connect."
    )
}

/// `is_other`: this Telegram is connected already, and that connection would end.
pub fn connect_question(lang: Lang, offer: &LinkOffer, is_other: bool) -> String {
    let (address, cap, per) = (&offer.email_masked, text::rupiah(offer.cap_idr_micro), per(lang, offer.cap_period));
    let question = say!(
        lang,
        "Connect this Telegram to the account {address}? Only do this if you just pressed Connect on our website yourself.\n\nThe bot gets a key of its own with a cap of {cap} {per}.",
        "Hubungkan Telegram ini ke akun {address}? Lakukan hanya jika kamu sendiri baru saja menekan Connect di situs web kami.\n\nBot ini mendapat kunci sendiri dengan batas {cap} {per}."
    );
    if !is_other {
        return question;
    }
    let ends = say!(
        lang,
        "This Telegram is already connected. The old connection ends when you press Allow on the website.",
        "Telegram ini sudah terhubung. Hubungan yang lama berakhir saat kamu menekan Allow di situs web."
    );
    format!("{question}\n\n{ends}")
}

pub fn connect(lang: Lang) -> String {
    say!(lang, "Connect", "Hubungkan")
}

pub fn cancel(lang: Lang) -> String {
    say!(lang, "Cancel", "Batal")
}

pub fn not_connected(lang: Lang) -> String {
    say!(lang, "Not connected.", "Tidak dihubungkan.")
}

/// The second confirmation is on the website.
pub fn now_allow(lang: Lang) -> String {
    say!(
        lang,
        "One step is left. Go back to our website, open Account, then Telegram, and press Allow. The page waits 10 minutes.",
        "Tinggal satu langkah. Kembali ke situs web kami, buka Account, lalu Telegram, dan tekan Allow. Halaman itu menunggu 10 menit."
    )
}

pub fn allow_is_over(lang: Lang) -> String {
    say!(
        lang,
        "This Telegram was not connected: Allow was not pressed on the website. To try again, press Connect there.",
        "Telegram ini tidak terhubung: Allow tidak ditekan di situs web. Untuk mencoba lagi, tekan Connect di sana."
    )
}

/// The same for somebody who had been connected before.
pub fn old_one_stays(lang: Lang) -> String {
    say!(
        lang,
        "Nothing was changed: Allow was not pressed on the website. The old connection stays.",
        "Tidak ada yang diubah: Allow tidak ditekan di situs web. Hubungan yang lama tetap ada."
    )
}

pub fn code_expired(lang: Lang) -> String {
    say!(
        lang,
        "This link has expired or was already used. Press Connect on the website again to get a new one.",
        "Tautan ini sudah kedaluwarsa atau sudah dipakai. Tekan Connect lagi di situs web untuk mendapat yang baru."
    )
}

pub fn too_many_codes(lang: Lang) -> String {
    say!(
        lang,
        "Too many links that do not work. Wait an hour, then press Connect on the website again.",
        "Terlalu banyak tautan yang tidak berfungsi. Tunggu satu jam, lalu tekan Connect lagi di situs web."
    )
}

pub fn barred(lang: Lang, support: &str) -> String {
    let write = write_to(lang, support);
    say!(
        lang,
        "This Telegram account cannot be connected. For questions, {write}.",
        "Akun Telegram ini tidak bisa dihubungkan. Untuk pertanyaan, {write}."
    )
}

pub fn connected(lang: Lang, chat: bool, cap: Micros, period: CapPeriod) -> String {
    let (cap, per) = (text::rupiah(cap), per(lang, period));
    if chat {
        say!(
            lang,
            "Connected. This bot can use up to {cap} {per} from your balance. Send a message to start.",
            "Terhubung. Bot ini bisa memakai paling banyak {cap} {per} dari saldomu. Kirim pesan untuk mulai."
        )
    } else {
        say!(
            lang,
            "Connected. You will get notices here. Send /balance, /usage or /keys at any time.",
            "Terhubung. Pemberitahuan akan masuk ke sini. Kirim /balance, /usage, atau /keys kapan saja."
        )
    }
}

pub fn unlink_question(lang: Lang, chat: bool) -> String {
    if chat {
        say!(
            lang,
            "Disconnect this Telegram? The bot forgets the conversation, its key stops working, and no more notices come here.",
            "Putuskan Telegram ini? Bot melupakan percakapan, kuncinya berhenti bekerja, dan tidak ada lagi pemberitahuan ke sini."
        )
    } else {
        say!(
            lang,
            "Disconnect this Telegram? The bot's key stops working, and no more notices come here.",
            "Putuskan Telegram ini? Kunci bot berhenti bekerja, dan tidak ada lagi pemberitahuan ke sini."
        )
    }
}

pub fn yes_disconnect(lang: Lang) -> String {
    say!(lang, "Yes, disconnect", "Ya, putuskan")
}

pub fn no(lang: Lang) -> String {
    say!(lang, "No", "Tidak")
}

pub fn still_connected(lang: Lang) -> String {
    say!(lang, "Nothing was changed.", "Tidak ada yang diubah.")
}

pub fn disconnected(lang: Lang) -> String {
    say!(lang, "Disconnected.", "Sudah diputus.")
}
