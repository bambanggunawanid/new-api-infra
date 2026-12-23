use std::collections::BTreeSet;

use proptest::prelude::*;

use super::*;
use crate::floor::{Account, Place, sample};
use crate::strip::{Cap, Month, Scale, request, runner};
use crate::{Slot, mark};
use blance_money::Micros;

const STATES: [Fill; 9] =
    [Fill::Other, Fill::Gold, Fill::Held, Fill::Stopped, Fill::Empty, Fill::Loose, Fill::Cost, Fill::Fee, Fill::Refund];

fn all_fills() -> Vec<Fill> {
    (0..60).map(|n| Fill::Key(Slot(n))).chain(STATES).collect()
}

/// Parses the text, checks that every reference has its target and that nothing needs inline styles.
fn check(svg: &str, defs: &str) {
    let whole = format!("<html>{defs}{svg}</html>");
    let doc = roxmltree::Document::parse(&whole).unwrap_or_else(|e| panic!("{e}\n{whole}"));
    let mut ids = BTreeSet::new();
    for node in doc.descendants().filter(roxmltree::Node::is_element) {
        assert!(node.attribute("style").is_none());
        // Text in a drawing with a view box would shrink with it.
        let scaled = node.ancestors().any(|a| a.attribute("viewBox").is_some());
        assert!(node.tag_name().name() != "text" || !scaled, "text belongs into HTML");
        if let Some(id) = node.attribute("id") {
            assert!(ids.insert(id.to_owned()), "id {id} is used twice");
        }
    }
    for node in doc.descendants().filter(roxmltree::Node::is_element) {
        let fill = node.attribute("fill").and_then(|f| f.strip_prefix("url(#")).and_then(|f| f.strip_suffix(')'));
        for target in [fill, node.attribute("href").and_then(|h| h.strip_prefix('#'))].into_iter().flatten() {
            assert!(ids.contains(target), "{target} is not defined");
        }
    }
}

fn fills_of(floor: &Floor) -> Vec<Fill> {
    floor.runs.iter().map(|r| r.fill).chain([Fill::Held, Fill::Gold, Fill::Empty]).collect()
}

#[test]
fn everything_is_well_formed() {
    for paint in [Paint::Classes, Paint::Fixed(Theme::Light), Paint::Fixed(Theme::Dark)] {
        let defs = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\"><defs>{}</defs></svg>",
            defs(&all_fills(), &all_fills(), paint)
        );
        check("", &defs);
        let icons = |px| all_fills().into_iter().map(|fill| icon(fill, px, paint)).collect::<String>();
        check(&[14, 26, 40, 160].map(icons).concat(), &defs);
        let account = sample();
        let laid = Floor::lay(&account, &Place::desktop(&account));
        check(&day_strip(&laid.labels, laid.way), "");
        check(&floor(&laid, "Rp 188.204 spent, \"Rp 202.268\" left <&>", true, paint), &defs);
        let rp = Micros::rupiah;
        let scale = Scale::new(&[rp(8_150), rp(202_268), rp(50_000_000)], 4, 48);
        let cap = Cap { cap: rp(50_000_000), spent: rp(100_000), held: rp(10_000) };
        check(&strip(&scale.cap(&cap, Fill::Key(Slot(0))), "", true, paint), &defs);
        check(&strip(&runner(&cap, Fill::Key(Slot(3)), 16, 400), "", true, paint), &defs);
        check(&strip(&request(rp(1_240), rp(300), false, Fill::Key(Slot(1)), rp(1_240)), "", true, paint), &defs);
        let month = Month { spent: rp(900), provider_cost: rp(500), fees: rp(50), refunds: rp(1) };
        check(&strip(&month.lay(8, 240), "", false, paint), &defs);
        let more = Adding::lay(&account, rp(100_000), &Place::money(10)).unwrap();
        check(&super::adding(&more, "", paint), &defs);
        check(&line(&Line::new(&account), "Rp 202.268 left"), &defs);
    }
    for svg in [
        mark::favicon(),
        mark::touch_icon(),
        mark::mark(32, mark::MarkPaint::Classes),
        mark::mark(32, mark::MarkPaint::Fixed(Theme::Dark)),
    ] {
        check(&svg, "");
    }
}

/// Every class and custom property that a drawing uses is in the style sheet, and the other way round.
#[test]
fn the_style_sheet_matches_the_drawings() {
    let css = stylesheet();
    let page = page_defs(&all_fills(), &all_fills());
    for class in page.split("class=\"").skip(1).filter_map(|s| s.split('"').next()) {
        assert!(css.contains(&format!(".{class}{{")), "{class}");
    }
    for class in [".is-today", ".is-future", ".tile-days", ".tile-live", ".t-front", ".t-edge"] {
        assert!(css.contains(class), "{class}");
    }
    for used in css.split("var(--").skip(1).filter_map(|s| s.split(')').next()) {
        assert!(css.contains(&format!("--{used}:")), "{used}");
    }
    assert_eq!(css.matches('{').count(), css.matches('}').count());
}

#[test]
fn the_sample_page_stays_small() {
    let account = sample();
    let wide = Floor::lay(&account, &Place::desktop(&account));
    let tall = Floor::lay(&account, &Place::phone());
    let page = [
        page_defs(&fills_of(&wide), &[]),
        floor(&wide, "", true, Paint::Classes),
        floor(&tall, "", true, Paint::Classes),
    ];
    assert!(page.iter().map(String::len).sum::<usize>() < 14_000, "{:?}", page.each_ref().map(String::len));
}

#[test]
fn escaping() {
    assert_eq!(escape("a<b>&\"c\"\u{0}"), "a&lt;b&gt;&amp;&quot;c&quot; ");
}

proptest! {
    #[test]
    fn any_title_and_any_money_give_valid_svg(title in "\\PC{0,30}", balance in 0i64..=999_999_999, held in 0i64..=99_999) {
        let mut account: Account = sample();
        account.balance = Micros::rupiah(balance);
        account.held = Micros::rupiah(held);
        let laid = Floor::lay(&account, &Place::phone());
        check(&floor(&laid, &title, true, Paint::Classes), &page_defs(&fills_of(&laid), &[]));
    }
}
