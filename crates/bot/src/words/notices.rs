use blance_common::Zone;
use blance_money::{Micros, text};
use blance_shapes::Notice;

use super::{Lang, moment, now_in, per, say};

/// The words of a notice. `None`: this kind does not go to Telegram. Facts only, no advice to pay.
pub fn notice(lang: Lang, notice: &Notice, zone: &Zone) -> Option<String> {
    Some(match notice {
        Notice::LowBalance { balance_idr_micro } => {
            let balance = text::rupiah(*balance_idr_micro);
            say!(
                lang,
                "Your balance is {balance}. Requests stop when it can no longer cover them.",
                "Saldomu {balance}. Permintaan berhenti saat saldo tidak cukup lagi."
            )
        }
        Notice::KeyNearCap { key_name, spent_idr_micro, cap_idr_micro, cap_period, .. } => {
            let (spent, cap, when) =
                (text::rupiah(*spent_idr_micro), text::rupiah(*cap_idr_micro), now_in(lang, *cap_period));
            say!(
                lang,
                "The key \"{key_name}\" has used {spent} of its {cap} cap{when}. /keys shows all of them.",
                "Kunci \"{key_name}\" sudah memakai {spent} dari batas {cap}{when}. /keys menunjukkan semuanya."
            )
        }
        Notice::KeyAtCap { key_name, cap_idr_micro, cap_period, .. } => {
            let (cap, when) = (text::rupiah(*cap_idr_micro), now_in(lang, *cap_period));
            say!(
                lang,
                "The key \"{key_name}\" has reached its {cap} cap{when} and stopped. Your other keys keep working.",
                "Kunci \"{key_name}\" sudah mencapai batas {cap}{when} dan berhenti. Kunci lain tetap berfungsi."
            )
        }
        Notice::PaymentCredited { amount_idr, balance_idr_micro, .. } => {
            let (amount, balance) = (text::rupiah(Micros::rupiah(*amount_idr)), text::rupiah(*balance_idr_micro));
            say!(
                lang,
                "{amount} was added to your balance. New balance: {balance}.",
                "{amount} sudah masuk ke saldomu. Saldo sekarang: {balance}."
            )
        }
        Notice::NewSignIn { at, place, browser } => {
            let at = moment(lang, *at, zone);
            say!(
                lang,
                "Somebody signed in to your account with a browser we did not know.\n\nWhen: {at}\nWhere: {place}\nBrowser: {browser}\n\nIf this was not you, choose a new password on our website, then end the session under Account. You can pause your keys here with /keys.",
                "Seseorang masuk ke akunmu dengan browser yang belum kami kenal.\n\nKapan: {at}\nDi mana: {place}\nBrowser: {browser}\n\nJika ini bukan kamu, buat kata sandi baru di situs web kami, lalu akhiri sesinya di halaman Account. Kamu bisa menjeda kunci-kuncimu di sini dengan /keys."
            )
        }
        Notice::NewDevice { at, name, place, allowance_idr_micro, allowance_period } => {
            let (at, cap, per) =
                (moment(lang, *at, zone), text::rupiah(*allowance_idr_micro), per(lang, *allowance_period));
            say!(
                lang,
                "A program was connected to your account.\n\nName: {name}\nWhen: {at}\nWhere: {place}\nIts cap: {cap} {per}\n\nIf this was not you, remove it on our website under Account, then choose a new password.",
                "Sebuah program dihubungkan ke akunmu.\n\nNama: {name}\nKapan: {at}\nDi mana: {place}\nBatasnya: {cap} {per}\n\nJika ini bukan kamu, hapus program itu di situs web kami di halaman Account, lalu buat kata sandi baru."
            )
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use blance_common::{Ms, OrderId};
    use blance_shapes::{CapPeriod, NoticeKind, Sender};

    use super::*;

    #[test]
    fn every_notice_for_telegram_has_words_in_both_languages() {
        let (rp, at, key) = (Micros::rupiah, Ms::new(1_798_009_200_000), "key_7Kq2mZ0aBcDeFgHi".parse().unwrap());
        let all = [
            Notice::NewSignIn { at, place: "Jakarta, Indonesia".into(), browser: "Firefox".into() },
            Notice::NewDevice {
                at,
                name: "laptop".into(),
                place: "Bandung".into(),
                allowance_idr_micro: rp(50_000),
                allowance_period: CapPeriod::Month,
            },
            Notice::LowBalance { balance_idr_micro: rp(18_400) },
            Notice::KeyNearCap {
                key_id: key,
                key_name: "Production".into(),
                spent_idr_micro: rp(81_000),
                cap_idr_micro: rp(100_000),
                cap_period: CapPeriod::Total,
            },
            Notice::KeyAtCap {
                key_id: key,
                key_name: "Production".into(),
                cap_idr_micro: rp(100_000),
                cap_period: CapPeriod::Total,
            },
            Notice::PaymentCredited { order_id: OrderId::new(at), amount_idr: 100_000, balance_idr_micro: rp(118_400) },
        ];
        let wanted =
            NoticeKind::ALL.iter().filter(|k| matches!(k.sender(), Sender::CustomerAlways | Sender::CustomerChoice));
        assert_eq!(wanted.copied().collect::<Vec<_>>(), all.iter().map(Notice::kind).collect::<Vec<_>>());
        for one in &all {
            let texts = [Lang::En, Lang::Id].map(|lang| notice(lang, one, &Zone::jakarta()).unwrap());
            assert_ne!(texts[0], texts[1]);
        }
        let en = |n: &Notice| notice(Lang::En, n, &Zone::jakarta()).unwrap();
        assert_eq!(en(&all[2]), "Your balance is Rp 18.400. Requests stop when it can no longer cover them.");
        assert_eq!(en(&all[5]), "Rp 100.000 was added to your balance. New balance: Rp 118.400.");
        assert_eq!(notice(Lang::En, &Notice::SignupHaveAccount {}, &Zone::jakarta()), None);
    }
}
