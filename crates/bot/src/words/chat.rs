use std::time::Duration;

use blance_money::{Micros, text};
use blance_shapes::TelegramUser;

use super::{Lang, cost, now_in, say};

/// The model is told where its answer is read. The customer pays for these words, so they are few.
pub const SYSTEM: &str =
    "You answer in a Telegram chat. Be brief unless asked for more. Answer in the language of the question.";

pub fn chat_is_off(lang: Lang) -> String {
    say!(
        lang,
        "This bot does not answer questions. Send /balance, /usage or /keys. /help shows all commands.",
        "Bot ini tidak menjawab pertanyaan. Kirim /balance, /usage, atau /keys. /help menunjukkan semua perintah."
    )
}

pub fn thinking(lang: Lang, time: Duration) -> String {
    let seconds = time.as_secs();
    match (lang, seconds / 60, seconds % 60) {
        (Lang::En, 0, 0..10) => "Thinking".to_owned(),
        (Lang::Id, 0, 0..10) => "Sedang berpikir".to_owned(),
        (Lang::En, ..) => {
            format!("Thinking, {}", text::duration(i64::try_from(seconds * 1_000).unwrap_or(i64::MAX)))
        }
        (Lang::Id, 0, s) => format!("Sedang berpikir, {s} detik"),
        (Lang::Id, min, 0) => format!("Sedang berpikir, {min} menit"),
        (Lang::Id, min, s) => format!("Sedang berpikir, {min} menit {s} detik"),
    }
}

/// What a question cost, in one sentence. Only what the server says; `None`: it does not know yet. Reading the question
/// is charged too, so it is never left out, also when not one word came back.
fn charge(lang: Lang, paid: Option<Micros>, has_text: bool) -> String {
    match paid {
        Some(paid) if paid.is_positive() => {
            let paid = cost(paid);
            if has_text {
                say!(
                    lang,
                    "You paid {paid} for your message and the part above.",
                    "Kamu membayar {paid} untuk pesanmu dan bagian di atas."
                )
            } else {
                say!(lang, "Your message cost {paid}.", "Pesanmu berbiaya {paid}.")
            }
        }
        Some(_) => say!(lang, "You were not charged.", "Saldomu tidak terpotong."),
        None => say!(
            lang,
            "What it cost is on our website, under Requests.",
            "Biayanya ada di situs web kami, di halaman Requests."
        ),
    }
}

pub fn stopped(lang: Lang, paid: Option<Micros>, has_text: bool) -> String {
    let charge = charge(lang, paid, has_text);
    say!(lang, "Stopped. {charge}", "Dihentikan. {charge}")
}

pub fn restarting(lang: Lang, paid: Option<Micros>, has_text: bool) -> String {
    let charge = charge(lang, paid, has_text);
    say!(
        lang,
        "The bot is being updated, so the answer ends here. {charge} Ask again in a minute.",
        "Bot sedang diperbarui, jadi jawabannya berakhir di sini. {charge} Tanya lagi sebentar lagi."
    )
}

/// The same for a message that comes while the bot stops.
pub fn not_now(lang: Lang) -> String {
    say!(
        lang,
        "The bot is being updated. Your message was not sent to a model. Send it again in a minute.",
        "Bot sedang diperbarui. Pesanmu tidak dikirim ke model. Kirim lagi sebentar lagi."
    )
}

/// Telegram did not confirm a part of an answer that is paid.
pub fn may_be_missing(lang: Lang) -> String {
    say!(
        lang,
        "Telegram did not confirm the whole answer, so a part of it may be missing here. Sending it again costs nothing.",
        "Telegram tidak mengonfirmasi seluruh jawaban, jadi sebagian mungkin tidak sampai di sini. Mengirimnya lagi tidak berbiaya."
    )
}

pub fn send_again(lang: Lang) -> String {
    say!(lang, "Send the answer again", "Kirim jawabannya lagi")
}

/// Stands in the place of the button, above the answer that follows.
pub fn is_sent_again(lang: Lang) -> String {
    say!(lang, "The answer is sent again below.", "Jawabannya dikirim lagi di bawah.")
}

/// Only the last answer can be sent again, and only while the bot remembers it.
pub fn answer_is_forgotten(lang: Lang) -> String {
    say!(
        lang,
        "The bot no longer has this answer. It keeps only the last one, and only for a while.",
        "Bot sudah tidak menyimpan jawaban ini. Bot hanya menyimpan jawaban terakhir, dan hanya untuk sementara."
    )
}

pub fn still_answering(lang: Lang) -> String {
    say!(
        lang,
        "I am still answering your last message. Press Stop first, or wait.",
        "Saya masih menjawab pesan terakhirmu. Tekan Stop dulu, atau tunggu."
    )
}

pub fn busy(lang: Lang) -> String {
    say!(
        lang,
        "Too many people are asking right now. Your message was not sent to a model. Try again in a minute.",
        "Terlalu banyak orang bertanya saat ini. Pesanmu tidak dikirim ke model. Coba lagi sebentar lagi."
    )
}

pub fn enough_for_today(lang: Lang) -> String {
    say!(
        lang,
        "This bot answers at most 300 messages a day. You can go on tomorrow.",
        "Bot ini menjawab paling banyak 300 pesan sehari. Kamu bisa lanjut besok."
    )
}

pub fn new_conversation(lang: Lang) -> String {
    say!(lang, "A new conversation. The old one is forgotten.", "Percakapan baru. Yang lama sudah dilupakan.")
}

pub fn choose_model(lang: Lang) -> String {
    say!(
        lang,
        "Choose the model that answers, then send your message.",
        "Pilih model yang menjawab, lalu kirim pesanmu."
    )
}

pub fn current_model(lang: Lang, name: &str) -> String {
    say!(
        lang,
        "{name} answers now. You can choose another one.",
        "Sekarang {name} yang menjawab. Kamu bisa memilih yang lain."
    )
}

pub fn model_chosen(lang: Lang, name: &str) -> String {
    say!(lang, "{name} answers from now on. Send a message.", "Mulai sekarang {name} yang menjawab. Kirim pesan.")
}

pub fn no_models(lang: Lang) -> String {
    say!(lang, "No model can answer here at the moment.", "Saat ini tidak ada model yang bisa menjawab di sini.")
}

pub fn model_is_gone(lang: Lang) -> String {
    say!(
        lang,
        "This model is not offered any more. Choose another with /model.",
        "Model ini tidak ditawarkan lagi. Pilih yang lain dengan /model."
    )
}

pub fn model_not_allowed(lang: Lang) -> String {
    say!(
        lang,
        "The key of this bot may not use this model. Choose another with /model.",
        "Kunci bot ini tidak boleh memakai model ini. Pilih yang lain dengan /model."
    )
}

// ── Why there is no answer, or only a part ──

pub fn balance_too_low(lang: Lang, left: Option<Micros>, needed: Option<Micros>) -> String {
    let (Some(left), Some(needed)) = (left, needed) else {
        return say!(
            lang,
            "Your balance does not cover this answer, so it was not started.",
            "Saldomu tidak cukup untuk jawaban ini, jadi tidak dimulai."
        );
    };
    let (left, needed) = (cost(left), cost(needed));
    say!(
        lang,
        "Your balance is {left}. This answer could cost up to {needed}, so it was not started.",
        "Saldomu {left}. Jawaban ini bisa memakan biaya sampai {needed}, jadi tidak dimulai."
    )
}

pub fn cap_reached(lang: Lang, user: &TelegramUser) -> String {
    let (cap, when) = (
        text::rupiah(user.cap_idr_micro),
        match now_in(lang, user.cap_period) {
            "" => String::new(),
            when if lang == Lang::Id => format!(" untuk{when}"),
            when => format!(" for{when}"),
        },
    );
    say!(
        lang,
        "This bot has reached its cap of {cap}{when}. You can change the cap on our website, under Keys.",
        "Bot ini sudah mencapai batas {cap}{when}. Batasnya bisa diubah di situs web kami, di halaman Keys."
    )
}

pub fn held_by_others(lang: Lang) -> String {
    say!(
        lang,
        "Your balance is held by requests that are still running. Try again when they have ended.",
        "Saldomu ditahan oleh permintaan yang masih berjalan. Coba lagi setelah selesai."
    )
}

pub fn too_many_requests(lang: Lang) -> String {
    say!(
        lang,
        "Too many requests at once. You were not charged. Try again in a minute.",
        "Terlalu banyak permintaan sekaligus. Saldomu tidak terpotong. Coba lagi sebentar lagi."
    )
}

pub fn key_is_off(lang: Lang) -> String {
    say!(
        lang,
        "The key of this bot is paused or stopped, so it cannot answer. Open it on our website, under Keys.",
        "Kunci bot ini dijeda atau dihentikan, jadi bot tidak bisa menjawab. Buka kuncinya di situs web kami, di halaman Keys."
    )
}

pub fn key_was_deleted(lang: Lang) -> String {
    say!(
        lang,
        "The key of this bot was deleted, so it cannot answer. Send /unlink, then connect again on our website.",
        "Kunci bot ini sudah dihapus, jadi bot tidak bisa menjawab. Kirim /unlink, lalu hubungkan lagi di situs web kami."
    )
}

pub fn not_in_your_country(lang: Lang) -> String {
    say!(
        lang,
        "This model is not offered in your country, or the country you connected from is no longer known. Choose another with /model, or connect again on our website.",
        "Model ini tidak ditawarkan di negaramu, atau negara tempat kamu menghubungkan bot ini sudah tidak diketahui. Pilih yang lain dengan /model, atau hubungkan lagi di situs web kami."
    )
}

pub fn too_long(lang: Lang) -> String {
    say!(
        lang,
        "This is too long for the model. Nothing was sent to it. Start again with /new, or send less at once.",
        "Ini terlalu panjang untuk modelnya. Tidak ada yang dikirim. Mulai lagi dengan /new, atau kirim lebih sedikit."
    )
}

pub fn model_is_down(lang: Lang) -> String {
    say!(
        lang,
        "This model is not answering right now. You were not charged. Try again, or pick another with /model.",
        "Model ini sedang tidak menjawab. Saldomu tidak terpotong. Coba lagi, atau pilih yang lain dengan /model."
    )
}

/// `number` belongs to a request. With it support finds the reason.
pub fn refused(lang: Lang, code: &str, number: Option<String>) -> String {
    let number = number.map_or_else(String::new, |number| format!(", {number}"));
    say!(
        lang,
        "This message was refused. You were not charged. Code for our support: {code}{number}",
        "Pesan ini ditolak. Saldomu tidak terpotong. Kode untuk dukungan kami: {code}{number}"
    )
}

pub fn cut_off(lang: Lang, paid: Option<Micros>) -> String {
    let charge = charge(lang, paid, true);
    say!(lang, "The answer was cut off. {charge}", "Jawaban terputus. {charge}")
}

/// The same when not one word had arrived.
pub fn no_answer(lang: Lang, paid: Option<Micros>) -> String {
    let charge = charge(lang, paid, false);
    say!(lang, "The model gave no answer. {charge}", "Model tidak memberi jawaban. {charge}")
}

pub fn longest_reached(lang: Lang) -> String {
    say!(
        lang,
        "This is the longest answer the bot gives. Write \"go on\" for the rest.",
        "Ini jawaban terpanjang yang diberikan bot. Tulis \"lanjutkan\" untuk sisanya."
    )
}

pub fn declined(lang: Lang, paid: Option<Micros>, has_text: bool) -> String {
    let charge = charge(lang, paid, has_text);
    say!(lang, "The model does not want to answer this. {charge}", "Model tidak mau menjawab ini. {charge}")
}

pub fn nothing_said(lang: Lang, paid: Option<Micros>) -> String {
    let charge = charge(lang, paid, false);
    say!(
        lang,
        "The model said nothing that can be shown. {charge} Try to ask in another way.",
        "Model tidak mengatakan apa pun yang bisa ditampilkan. {charge} Coba tanyakan dengan cara lain."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waiting_times_are_written_as_everywhere() {
        let after = |lang, seconds| thinking(lang, Duration::from_secs(seconds));
        assert_eq!((after(Lang::En, 9), after(Lang::Id, 9)), ("Thinking".to_owned(), "Sedang berpikir".to_owned()));
        assert_eq!((after(Lang::En, 59), after(Lang::En, 60)), ("Thinking, 59 s".into(), "Thinking, 1 min".into()));
        assert_eq!(after(Lang::En, 75), "Thinking, 1 min 15 s");
        assert_eq!(after(Lang::Id, 45), "Sedang berpikir, 45 detik");
        assert_eq!(after(Lang::Id, 75), "Sedang berpikir, 1 menit 15 detik");
        assert_eq!(after(Lang::Id, 120), "Sedang berpikir, 2 menit");
    }

    #[test]
    fn an_answer_that_ended_early_says_what_was_paid_and_for_what() {
        let paid = Some(Micros::rupiah(26));
        assert_eq!(stopped(Lang::En, paid, false), "Stopped. Your message cost Rp 26,00.");
        assert_eq!(
            stopped(Lang::Id, paid, true),
            "Dihentikan. Kamu membayar Rp 26,00 untuk pesanmu dan bagian di atas."
        );
        assert_eq!(stopped(Lang::En, Some(Micros::ZERO), true), "Stopped. You were not charged.");
        assert_eq!(cut_off(Lang::En, None), "The answer was cut off. What it cost is on our website, under Requests.");
    }
}
