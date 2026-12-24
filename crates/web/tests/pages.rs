//! Every page of the customer with every sample: it renders, keeps the rules, and reads as before.

use blance_ui::{Assets, Source, check};
use blance_web::TEMPLATES;

#[test]
fn every_template_is_listed_and_used() {
    assert_eq!(check::folder(&TEMPLATES), Vec::<String>::new());
}

/// PAR-010: among the rules are the way to skip to the content and the title "Page · Brand".
#[test]
fn every_page_keeps_the_rules_in_every_state() {
    assert!(check::samples(&TEMPLATES).len() >= 75);
    assert_eq!(check::all(&TEMPLATES), Vec::<String>::new());
}

#[test]
fn a_name_never_becomes_part_of_the_page() {
    assert_eq!(check::hostile(&TEMPLATES), Vec::<String>::new());
}

/// The first page a customer sees weighs under 15 KB with its styles, in every state.
#[test]
fn home_is_light() {
    let assets = Assets::new(&[], Source::Embedded).all();
    let styles = |html: &str| -> Vec<_> {
        assets.iter().filter(|a| a.name.ends_with(".css") && html.contains(&a.address)).cloned().collect()
    };
    for state in ["busy", "calm", "first-day", "large", "low", "zero", "month", "all-held", "many-running"] {
        let html = check::html(&TEMPLATES, &format!("web-home-page-{state}")).unwrap();
        let styles = styles(&html);
        assert_eq!(styles.len(), 2, "{state}: Home needs its own styles and those of every page");
        let weight = check::weight(styles.iter().map(|s| s.body.as_ref()).chain([html.as_bytes()]));
        assert!(weight < 15_000, "{state}: {weight} bytes");
    }
}

#[test]
fn a_name_of_50_characters_is_whole_in_its_title() {
    let (hyphens, none) =
        ("customer-support-assistant-production-jakarta-west", "layananpelanggantokodaringnusantaraserverutama2026");
    for (slug, name) in [
        ("web-home-page-large", none),
        ("web-keys-list-large", none),
        ("web-keys-list-fifty", hyphens),
        ("web-keys-key-long-name", hyphens),
    ] {
        let html = check::html(&TEMPLATES, slug).unwrap();
        assert!(html.contains(&format!("title=\"{name}")) || html.contains(&format!(">{name}</h1>")), "{slug}");
    }
}

/// What people hear and read on the main pages. `cargo insta review` shows a change.
#[test]
fn main_pages_read_as_before() {
    for slug in [
        "web-home-page-busy",
        "web-home-page-zero",
        "web-home-new-nothing",
        "web-keys-list-six",
        "web-keys-key-stopped",
        "web-requests-list-failed",
        "web-requests-request-finished",
        "web-money-page-form",
        "web-money-payment-waiting-number",
        "web-build-connect-waiting",
        "web-auth-signup-errors",
    ] {
        insta::assert_snapshot!(slug, check::reading(&check::html(&TEMPLATES, slug).unwrap()));
    }
}
