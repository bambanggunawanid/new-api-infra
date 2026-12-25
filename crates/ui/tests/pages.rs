//! The templates of this crate, and what the pages may weigh.

use blance_ui::{Assets, Source, TEMPLATES, check};

#[test]
fn every_template_is_listed_and_used() {
    assert_eq!(check::folder(&TEMPLATES), Vec::<String>::new());
}

#[test]
fn the_message_pages_keep_the_rules() {
    assert!(check::samples(&TEMPLATES).len() >= 3);
    assert_eq!(check::all(&TEMPLATES), Vec::<String>::new());
    assert_eq!(check::hostile(&TEMPLATES), Vec::<String>::new());
}

#[test]
fn script_and_fonts_stay_small() {
    let assets = Assets::new(&[], Source::Embedded);
    let all = assets.all();
    let script = all.iter().find(|a| a.name == "app.js").unwrap();
    let weight = check::weight([script.body.as_ref()]);
    assert!(weight < 5_000, "the script weighs {weight} bytes");
    // Fonts are compressed already.
    let fonts: usize = all.iter().filter(|a| a.name.ends_with(".woff2")).map(|a| a.body.len()).sum();
    assert!(fonts < 60_000, "the fonts weigh {fonts} bytes");
}

/// Styles name only what is there: no colour, size or distance that the tokens do not have.
#[test]
fn styles_use_the_tokens() {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("static/css");
    let tokens = std::fs::read_to_string(folder.join("tokens.css")).unwrap() + &blance_tiles::svg::stylesheet();
    let known: Vec<&str> = tokens.split("--").skip(1).filter_map(|t| t.split([':', ')', ' ']).next()).collect();
    let mut wrong = Vec::new();
    for file in ["base.css", "shell.css", "parts.css", "work.css"]
        .map(|f| folder.join(f))
        .into_iter()
        .chain(std::fs::read_dir(folder.join("pages")).unwrap().map(|entry| entry.unwrap().path()))
    {
        let css = std::fs::read_to_string(&file).unwrap();
        // Names that a page defines for itself, such as `--em` of a large amount.
        let own: Vec<&str> = css.split("--").skip(1).filter_map(|t| t.split_once(':')).map(|t| t.0).collect();
        for name in css.split("var(--").skip(1).filter_map(|t| t.split([')', ',']).next()) {
            if !known.contains(&name) && !own.contains(&name) && name != "em" {
                wrong.push(format!("{}: --{name} is not a token", file.display()));
            }
        }
    }
    assert_eq!(wrong, Vec::<String>::new());
}

/// Every cause of the list has a repair that was chosen for it, and only a cause that can go away by itself says that a
/// second try is safe.
#[test]
fn every_cause_has_its_own_repair() {
    let html = check::html(&TEMPLATES, "ui-guide-sheet").unwrap();
    let table = html.split("id=\"causes-table\"").nth(1).and_then(|t| t.split("</table>").next()).unwrap();
    let rows: Vec<&str> = table.split("<tr>").skip(1).collect();
    assert!(rows.len() >= 24, "{}", rows.len());
    for row in rows {
        assert!(!row.contains("See the list of errors"), "no repair was chosen: {row}");
        let safe = [
            "provider_timeout",
            "provider_busy",
            "provider_unreachable",
            "model_unavailable",
            "internal_error",
            "request_timeout",
            "busy",
        ];
        let can_pass = safe.iter().any(|code| row.contains(&format!("<code>{code}</code>")));
        assert_eq!(row.contains("Sending it again is safe"), can_pass, "{row}");
    }
}

/// PAR-110: with the colours of the system a choice, the open place and a switch are still seen by more than their colour.
#[test]
fn par_110_nothing_is_only_a_colour_when_the_system_has_its_own() {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("static/css");
    let css = std::fs::read_to_string(folder.join("parts.css")).unwrap();
    let own = css.split("@media (forced-colors: active) {").nth(1).unwrap().split("\n}").next().unwrap();
    for (what, how) in [
        ("input[type=\"radio\"]", "appearance: auto"),
        (".choice:has(:checked)", "outline"),
        (".places a[aria-current]", "underline"),
        (".switch span", "border"),
    ] {
        let line = own.lines().find(|line| line.contains(what)).unwrap_or_default();
        assert!(line.contains(how), "{what}: {line}");
    }
}
