use blance_money::{Micros, text};
use blance_shapes::{Balance, Key, KeyState, TelegramUser, UsageReport};

use super::{Lang, say, used, write_to};
use crate::telegram::Text;

/// The sentence under the picture, so that a screen reader can say the numbers.
pub fn balance(lang: Lang, balance: &Balance, user: &TelegramUser) -> String {
    let (all, held) = (text::rupiah(balance.balance_idr_micro), text::rupiah(balance.held_idr_micro));
    let mut out = say!(
        lang,
        "Balance: {all}. Held for running requests: {held}.",
        "Saldo: {all}. Ditahan untuk permintaan yang berjalan: {held}."
    );
    let bot = if user.key_id.is_some() {
        let used = used(lang, user.spent_idr_micro, user.cap_idr_micro, user.cap_period);
        say!(lang, " This bot: {used}.", " Bot ini: {used}.")
    } else {
        say!(lang, " The key of this bot was deleted.", " Kunci bot ini sudah dihapus.")
    };
    out.push_str(&bot);
    out
}

pub fn refresh(lang: Lang) -> String {
    say!(lang, "Refresh", "Perbarui")
}

pub fn up_to_date(lang: Lang) -> String {
    say!(lang, "Up to date", "Sudah terbaru")
}

/// Today, seven days, this month, and the three dearest models of the month.
pub fn usage(lang: Lang, today: &UsageReport, week: &UsageReport, month: &UsageReport) -> Text {
    let mut out = Text::default();
    out.bold(&say!(lang, "Usage", "Pemakaian"));
    let rows = [
        (say!(lang, "Today", "Hari ini"), today),
        (say!(lang, "Last 7 days", "7 hari terakhir"), week),
        (say!(lang, "This month", "Bulan ini"), month),
    ];
    for (name, report) in rows {
        let (cost, requests) = (text::rupiah(report.total.cost_idr_micro), requests(lang, report.total.requests));
        out.add(&format!("\n{name}: {cost}, {requests}"));
    }
    let top: Vec<_> = month.groups.iter().filter(|group| group.usage.cost_idr_micro.is_positive()).take(3).collect();
    if !top.is_empty() {
        out.add("\n\n").bold(&say!(lang, "Most this month", "Terbanyak bulan ini"));
        for group in top {
            let cost = group.usage.cost_idr_micro;
            let (shown, share) = (text::rupiah(cost), text::percent(cost, month.total.cost_idr_micro));
            out.add(&format!("\n{}: {shown} ({share})", group.name));
        }
    }
    out
}

fn requests(lang: Lang, number: u64) -> String {
    match lang {
        Lang::En => text::plural(number, "request", "requests"),
        Lang::Id => format!("{} permintaan", text::count(number)),
    }
}

/// One word for one state, as on the website.
pub fn state(lang: Lang, state: KeyState) -> &'static str {
    match (lang, state) {
        (Lang::En, KeyState::Blocked) => "Stopped by us",
        (Lang::En, KeyState::Paused) => "Paused",
        (Lang::En, KeyState::Expired) => "Expired",
        (Lang::En, KeyState::AtCap) => "At its cap",
        (Lang::En, KeyState::NearCap) => "Near its cap",
        (Lang::En, KeyState::Unused) => "Not used yet",
        (Lang::En, KeyState::Working) => "Working",
        (Lang::Id, KeyState::Blocked) => "Dihentikan oleh kami",
        (Lang::Id, KeyState::Paused) => "Dijeda",
        (Lang::Id, KeyState::Expired) => "Kedaluwarsa",
        (Lang::Id, KeyState::AtCap) => "Mencapai batas",
        (Lang::Id, KeyState::NearCap) => "Hampir mencapai batas",
        (Lang::Id, KeyState::Unused) => "Belum dipakai",
        (Lang::Id, KeyState::Working) => "Berfungsi",
    }
}

/// One page of keys. `news` stands above them, for example that one was paused.
pub fn keys(lang: Lang, keys: &[Key], page: (usize, usize), news: Option<&str>, support: &str) -> Text {
    let mut out = Text::default();
    if let Some(news) = news {
        out.add(news).add("\n\n");
    }
    out.bold(&say!(lang, "Your keys", "Kunci-kuncimu"));
    let (at, pages) = page;
    if pages > 1 {
        out.add(&say!(lang, ", page {at} of {pages}", ", halaman {at} dari {pages}"));
    }
    for key in keys {
        let used = used(lang, key.spent_idr_micro, key.cap_idr_micro, key.cap_period);
        out.add("\n\n").bold(&key.name).add(&format!("\n{}. {used}.", state(lang, key.state)));
        if key.state == KeyState::Blocked {
            let write = write_to(lang, support);
            out.add(&say!(lang, " To learn why, {write}.", " Untuk tahu alasannya, {write}."));
        }
    }
    out
}

pub fn no_keys(lang: Lang) -> String {
    say!(
        lang,
        "You have no keys yet. Make one on our website, under Keys.",
        "Kamu belum punya kunci. Buat di situs web kami, di halaman Keys."
    )
}

pub fn pause(lang: Lang, name: &str) -> String {
    say!(lang, "Pause {name}", "Jeda {name}")
}

pub fn undo(lang: Lang, name: &str) -> String {
    say!(lang, "Undo: resume {name}", "Urungkan: lanjutkan {name}")
}

pub fn previous(lang: Lang) -> String {
    say!(lang, "Previous", "Sebelumnya")
}

pub fn next(lang: Lang) -> String {
    say!(lang, "Next", "Berikutnya")
}

pub fn paused(lang: Lang, name: &str) -> String {
    say!(
        lang,
        "The key \"{name}\" is paused. Requests with it are refused. You can undo this here for 10 minutes.",
        "Kunci \"{name}\" dijeda. Permintaan dengan kunci ini ditolak. Kamu bisa mengurungkannya di sini selama 10 menit."
    )
}

/// Somebody else had paused it, so the bot may not take that back.
pub fn already_paused(lang: Lang, name: &str) -> String {
    say!(
        lang,
        "The key \"{name}\" was paused already. You can resume it on our website, under Keys.",
        "Kunci \"{name}\" sudah dijeda sebelumnya. Kamu bisa melanjutkannya di situs web kami, di halaman Keys."
    )
}

/// Expired, or stopped by us.
pub fn did_not_work(lang: Lang, name: &str) -> String {
    say!(
        lang,
        "The key \"{name}\" did not work before either. Nothing was changed.",
        "Kunci \"{name}\" memang sudah tidak berfungsi. Tidak ada yang diubah."
    )
}

pub fn resumed(lang: Lang, name: &str) -> String {
    say!(lang, "The key \"{name}\" works again.", "Kunci \"{name}\" berfungsi lagi.")
}

pub fn only_on_the_website(lang: Lang) -> String {
    say!(
        lang,
        "This key can no longer be resumed here. Open it on our website, under Keys.",
        "Kunci ini tidak bisa lagi dilanjutkan di sini. Buka kunci ini di situs web kami, di halaman Keys."
    )
}

pub fn key_is_gone(lang: Lang) -> String {
    say!(lang, "This key does not exist any more.", "Kunci ini sudah tidak ada.")
}

/// An amount as small as one answer costs.
pub fn cost(amount: Micros) -> String {
    if amount < Micros::rupiah(1_000) { text::rupiah_exact(amount) } else { text::rupiah(amount) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_costs_keep_their_decimals() {
        assert_eq!(cost(Micros::new(12_350_000)), "Rp 12,35");
        assert_eq!(cost(Micros::rupiah(1_900)), "Rp 1.900");
    }

    #[test]
    fn every_state_has_a_word_in_both_languages() {
        let all = [
            KeyState::Blocked,
            KeyState::Paused,
            KeyState::Expired,
            KeyState::AtCap,
            KeyState::NearCap,
            KeyState::Unused,
            KeyState::Working,
        ];
        let words: std::collections::HashSet<_> =
            all.iter().flat_map(|s| [state(Lang::En, *s), state(Lang::Id, *s)]).collect();
        assert_eq!(words.len(), 14);
    }
}
