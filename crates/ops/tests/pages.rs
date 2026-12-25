//! Every template of the operator with every sample. The pages with real data are looked at in `tests/it`.

use blance_ops::TEMPLATES;
use blance_ui::check;

#[test]
fn every_template_is_listed_and_used() {
    // A page without a sample is one that `tests/it` opens with real data.
    let wrong: Vec<String> =
        check::folder(&TEMPLATES).into_iter().filter(|w| !w.ends_with("has no sample and nothing uses it")).collect();
    assert_eq!(wrong, Vec::<String>::new());
}

#[test]
fn every_page_keeps_the_rules_in_every_state() {
    assert!(check::samples(&TEMPLATES).len() >= 8);
    assert_eq!(check::all(&TEMPLATES), Vec::<String>::new());
    assert_eq!(check::hostile(&TEMPLATES), Vec::<String>::new());
}

#[test]
fn main_pages_read_as_before() {
    for slug in ["ops-today-busy", "ops-money-order-decide", "ops-money-order-review-with-proof"] {
        insta::assert_snapshot!(slug, check::reading(&check::html(&TEMPLATES, slug).unwrap()));
    }
}
