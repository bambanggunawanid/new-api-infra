use blance_money::{Micros, text::rupiah};
use blance_shapes::{CapPeriod, KeyState};
use blance_tiles::Lang;

use super::{Answer, Blocked, End, Failure, FileTrouble, Notice, Refusal, Session};

/// The sentences of the app in the customer's language. Short words stand where they are used, as a pair for
/// [`Words::t`]; sentences with numbers are made here, where they can be tested.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Words(pub Lang);

impl Words {
    /// The English or the Indonesian text.
    pub const fn t(self, en: &'static str, id: &'static str) -> &'static str {
        match self.0 {
            Lang::En => en,
            Lang::Id => id,
        }
    }

    pub(crate) fn say(self, en: String, id: String) -> String {
        if self.0 == Lang::En { en } else { id }
    }

    /// Why an answer was not started.
    pub fn refusal(self, why: &Refusal) -> String {
        match why {
            Refusal::Balance { balance, most } => {
                let (balance, most) = (rupiah(*balance), rupiah(*most));
                self.say(
                    format!("Your balance is {balance}. This answer could cost up to {most}, so it was not started."),
                    format!("Saldo Anda {balance}. Jawaban ini bisa berbiaya sampai {most}, jadi tidak dimulai."),
                )
            }
            Refusal::Cap { cap } => self.cap_reached(*cap),
            Refusal::KeyStopped => self
                .t(
                    "The key this app uses is paused or has ended, so nothing was started.",
                    "Kunci yang dipakai aplikasi ini dijeda atau sudah berakhir, jadi tidak ada yang dimulai.",
                )
                .to_owned(),
            Refusal::TooLong => self
                .t(
                    "This conversation is longer than the model can read. Start a new one, or choose a model that reads more.",
                    "Percakapan ini lebih panjang daripada yang bisa dibaca model. Mulai yang baru, atau pilih model lain.",
                )
                .to_owned(),
            Refusal::ModelAway => self
                .t(
                    "This model is not available at the moment. Choose another one, or try again later.",
                    "Model ini sedang tidak tersedia. Pilih model lain, atau coba lagi nanti.",
                )
                .to_owned(),
            Refusal::TooFast => self
                .t(
                    "Too many questions in a short time. Wait a minute, then try again.",
                    "Terlalu banyak pertanyaan dalam waktu singkat. Tunggu satu menit, lalu coba lagi.",
                )
                .to_owned(),
            Refusal::Other(text) => text.clone(),
        }
    }

    /// The key that the app spends with is at its cap.
    pub fn cap_reached(self, cap: Micros) -> String {
        let cap = rupiah(cap);
        self.say(
            format!("This key has reached its cap of {cap}."),
            format!("Kunci ini sudah mencapai batasnya, {cap}."),
        )
    }

    /// What to say under an answer that did not end normally. `None` when there is nothing to say.
    pub fn ending(self, answer: &Answer) -> Option<String> {
        let cost = answer.cost().map(rupiah);
        let with_cost = |first: &str| match &cost {
            Some(cost) => format!("{first} {}", self.say(format!("It cost {cost}."), format!("Biayanya {cost}."))),
            None if answer.cost_is_elsewhere() => format!(
                "{first} {}",
                self.t(
                    "What it cost is on the website under Requests.",
                    "Biayanya ada di situs web di halaman Permintaan.",
                )
            ),
            None => format!("{first} {}", self.t("Checking what it cost\u{2026}", "Memeriksa biayanya\u{2026}")),
        };
        match answer.end()? {
            End::Finished | End::Stopped => None,
            End::Length => Some(
                self.t("The answer reached its longest length.", "Jawaban mencapai panjang maksimumnya.").to_owned(),
            ),
            End::Broken => Some(with_cost(
                self.t("The connection broke. The part above is saved.", "Koneksi terputus. Bagian di atas tersimpan."),
            )),
            End::CutOff => Some(with_cost(
                self.t("This answer was cut off when the app closed.", "Jawaban ini terpotong saat aplikasi ditutup."),
            )),
            End::Refused(why) => Some(self.refusal(why)),
            End::Failed(what) => Some(self.failure(what)),
        }
    }

    fn failure(self, what: &Failure) -> String {
        match what {
            Failure::Busy => self
                .t(
                    "The model's maker is busy. Nothing was charged. Try again in a moment.",
                    "Pembuat model sedang sibuk. Tidak ada biaya. Coba lagi sebentar lagi.",
                )
                .to_owned(),
            Failure::Ours => self
                .t(
                    "Something went wrong on our side. Nothing was charged.",
                    "Ada gangguan di pihak kami. Tidak ada biaya.",
                )
                .to_owned(),
            Failure::Other(text) => {
                format!("{text} {}", self.t("Nothing was charged.", "Tidak ada biaya."))
            }
        }
    }

    /// Why nothing can be sent, and the words of the button that helps, if one does.
    pub fn blocked(self, why: Blocked, session: &Session) -> (&'static str, Option<&'static str>) {
        match why {
            Blocked::NoEngine => (self.engine_gone(), Some(self.t("Start it again", "Mulai lagi"))),
            Blocked::Offline => (
                self.t(
                    "You are offline. You can read and search; sending waits until you are back.",
                    "Anda sedang luring. Anda bisa membaca dan mencari; pengiriman menunggu sampai Anda kembali daring.",
                ),
                None,
            ),
            Blocked::SignedOut if *session == Session::Ended => (
                self.t(
                    "This computer was signed out. Your conversations are still here.",
                    "Komputer ini sudah dikeluarkan. Percakapan Anda masih ada di sini.",
                ),
                Some(self.t("Sign in", "Masuk")),
            ),
            Blocked::SignedOut => {
                (self.t("Sign in to ask something.", "Masuk untuk bertanya."), Some(self.t("Sign in", "Masuk")))
            }
            Blocked::TooOld => (
                self.t(
                    "This version is too old to send. You can still read everything.",
                    "Versi ini terlalu lama untuk mengirim. Semuanya masih bisa dibaca.",
                ),
                Some(self.t("Get the new version", "Ambil versi baru")),
            ),
        }
    }

    /// The part of the app that talks to the server has ended.
    pub const fn engine_gone(self) -> &'static str {
        self.t(
            "Something in the app has stopped. You can read everything; start it again to go on.",
            "Ada bagian aplikasi yang berhenti. Semuanya masih bisa dibaca; mulai lagi untuk melanjutkan.",
        )
    }

    /// The state of a key as one word or two. Never colour alone says this.
    pub const fn key_state(self, state: KeyState) -> &'static str {
        match state {
            KeyState::Blocked => self.t("Stopped by us", "Dihentikan oleh kami"),
            KeyState::Paused => self.t("Paused", "Dijeda"),
            KeyState::Expired => self.t("Expired", "Kedaluwarsa"),
            KeyState::AtCap => self.t("Stopped at its cap", "Berhenti di batasnya"),
            KeyState::NearCap => self.t("Near its cap", "Mendekati batas"),
            KeyState::Unused => self.t("Not used yet", "Belum dipakai"),
            KeyState::Working => self.t("Working", "Aktif"),
        }
    }

    /// `Rp 50.000 a month`
    pub fn cap(self, cap: Micros, period: CapPeriod) -> String {
        let cap = rupiah(cap);
        match period {
            CapPeriod::Total => self.say(format!("{cap} in all"), format!("{cap} seluruhnya")),
            CapPeriod::Day => self.say(format!("{cap} a day"), format!("{cap} per hari")),
            CapPeriod::Week => self.say(format!("{cap} a week"), format!("{cap} per minggu")),
            CapPeriod::Month => self.say(format!("{cap} a month"), format!("{cap} per bulan")),
        }
    }

    /// How often a cap starts again.
    pub const fn period(self, period: CapPeriod) -> &'static str {
        match period {
            CapPeriod::Total => self.t("In all", "Seluruhnya"),
            CapPeriod::Day => self.t("A day", "Per hari"),
            CapPeriod::Week => self.t("A week", "Per minggu"),
            CapPeriod::Month => self.t("A month", "Per bulan"),
        }
    }

    /// The sentence of a notice.
    pub fn notice(self, notice: &Notice) -> String {
        match notice {
            Notice::NoKeychain => self
                .t(
                    "No system keychain here. The sign-in is stored in a file only you can read.",
                    "Tidak ada penyimpan kata sandi sistem di sini. Data masuk disimpan di file yang hanya bisa Anda baca.",
                )
                .to_owned(),
            Notice::Crashed { .. } => {
                self.t("The app closed unexpectedly last time.", "Terakhir kali, aplikasi tertutup tiba-tiba.").to_owned()
            }
            Notice::LowBalance { left } => {
                let left = rupiah(*left);
                self.say(format!("{left} is left in your account."), format!("Sisa saldo Anda {left}."))
            }
            Notice::CapReached { cap } => self.cap_reached(*cap),
            Notice::Deleted { title, .. } => {
                self.say(format!("\u{201c}{title}\u{201d} is deleted."), format!("\u{201c}{title}\u{201d} dihapus."))
            }
            Notice::File(trouble) => self.file(trouble),
            Notice::Saved { path } => self.say(format!("Saved as {path}."), format!("Disimpan sebagai {path}.")),
            Notice::Copied => self.t("Copied.", "Disalin.").to_owned(),
            Notice::NoShortcut => self
                .t(
                    "Another program already uses this shortcut, so the quick window has none.",
                    "Pintasan ini sudah dipakai program lain, jadi jendela cepat tidak punya pintasan.",
                )
                .to_owned(),
            Notice::KeySecret { name, .. } => self.say(
                format!("{name} is ready. Copy it now: it is shown only this once."),
                format!("{name} siap. Salin sekarang: hanya ditampilkan sekali ini."),
            ),
            Notice::InBrowser { .. } => self
                .t(
                    "This change needs your confirmation on the website.",
                    "Perubahan ini perlu Anda konfirmasi di situs web.",
                )
                .to_owned(),
            Notice::Trouble(text) => text.clone(),
        }
    }

    fn file(self, trouble: &FileTrouble) -> String {
        match trouble {
            FileTrouble::Kind(name) => self.say(
                format!("{name} cannot be attached. Images, PDF, text and code can."),
                format!("{name} tidak bisa dilampirkan. Gambar, PDF, teks, dan kode bisa."),
            ),
            FileTrouble::TooLarge(name) => {
                self.say(format!("{name} is larger than 20 MB."), format!("{name} lebih besar dari 20 MB."))
            }
            FileTrouble::TooMuch => {
                self.t("These files are too large together.", "Semua file ini bersama-sama terlalu besar.").to_owned()
            }
            FileTrouble::Unreadable(name) => {
                self.say(format!("{name} could not be read."), format!("{name} tidak bisa dibaca."))
            }
        }
    }

    /// `3,4 MB`
    pub fn size(self, bytes: u64) -> String {
        match bytes {
            0..1_000 => format!("{bytes} B"),
            1_000..1_000_000 => format!("{} KB", bytes.div_ceil(1_000)),
            _ => {
                let tenths = bytes / 100_000;
                format!("{},{} MB", tenths / 10, tenths % 10)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Receipt;

    const EN: Words = Words(Lang::En);

    #[test]
    fn the_hard_moments_have_their_exact_words() {
        let r = Micros::rupiah;
        assert_eq!(
            EN.refusal(&Refusal::Balance { balance: r(1_200), most: r(1_900) }),
            "Your balance is Rp 1.200. This answer could cost up to Rp 1.900, so it was not started."
        );
        assert_eq!(EN.refusal(&Refusal::Cap { cap: r(50_000) }), "This key has reached its cap of Rp 50.000.");
        let ended = |end: End, cost: Option<Micros>| {
            let receipt = Receipt { request: "req_1".into(), cost, input: 1, output: 1, millis: 1 };
            EN.ending(&Answer::from_history("m", "x", end, Some(receipt))).unwrap()
        };
        assert_eq!(
            ended(End::Broken, None),
            "The connection broke. The part above is saved. Checking what it cost\u{2026}"
        );
        let unknown = Receipt { request: String::new(), cost: None, input: 0, output: 0, millis: 0 };
        assert_eq!(
            EN.ending(&Answer::from_history("m", "x", End::CutOff, Some(unknown))).unwrap(),
            "This answer was cut off when the app closed. What it cost is on the website under Requests."
        );
        assert_eq!(ended(End::Broken, Some(r(212))), "The connection broke. The part above is saved. It cost Rp 212.");
        assert_eq!(ended(End::CutOff, Some(r(212))), "This answer was cut off when the app closed. It cost Rp 212.");
        assert_eq!(
            EN.notice(&Notice::NoKeychain),
            "No system keychain here. The sign-in is stored in a file only you can read."
        );
    }

    #[test]
    fn no_sentence_shouts() {
        for lang in [Lang::En, Lang::Id] {
            let w = Words(lang);
            let all = [
                w.refusal(&Refusal::KeyStopped),
                w.refusal(&Refusal::TooLong),
                w.refusal(&Refusal::ModelAway),
                w.refusal(&Refusal::TooFast),
                w.failure(&Failure::Busy),
                w.failure(&Failure::Ours),
                w.notice(&Notice::NoShortcut),
                w.notice(&Notice::File(FileTrouble::Kind("a.exe".into()))),
            ];
            assert!(all.iter().all(|s| !s.contains('!') && s.ends_with('.')), "{all:?}");
        }
    }

    #[test]
    fn sizes_are_short() {
        assert_eq!(EN.size(312), "312 B");
        assert_eq!(EN.size(20_480), "21 KB");
        assert_eq!(EN.size(3_460_000), "3,4 MB");
    }
}
