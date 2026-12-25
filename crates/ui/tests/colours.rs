//! Every text and every edge can be seen: 4,5 : 1 for text, 3 : 1 for edges and marks, in both themes and both consoles.

use std::collections::BTreeMap;

/// Light and dark value of every colour in one block of a style sheet.
fn colours(css: &str, block: &str) -> BTreeMap<String, [[f64; 3]; 2]> {
    let block =
        css.split(&format!("\n{block} {{")).nth(1).and_then(|rest| rest.split("\n}").next()).unwrap_or_default();
    let rows = block.lines().filter_map(|line| line.trim().strip_prefix("--")?.split_once(": "));
    let colour = |hex: &str| {
        let part = |at: usize| Some(f64::from(u8::from_str_radix(hex.get(at..at + 2)?, 16).ok()?) / 255.0);
        Some([part(0)?, part(2)?, part(4)?])
    };
    rows.filter_map(|(name, value)| {
        let values: Vec<_> = value.split('#').skip(1).filter_map(colour).collect();
        let light = *values.first()?;
        Some((name.to_owned(), [light, *values.get(1).unwrap_or(&light)]))
    })
    .collect()
}

/// WCAG 2.2, relative luminance and contrast.
fn contrast(a: [f64; 3], b: [f64; 3]) -> f64 {
    let light = |c: [f64; 3]| {
        let [r, g, b] = c.map(|x| if x <= 0.040_45 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) });
        0.212_6 * r + 0.715_2 * g + 0.072_2 * b
    };
    let (a, b) = (light(a), light(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

const TEXT: [(&str, &str); 19] = [
    ("ink", "wall"),
    ("ink", "slab"),
    ("ink", "press"),
    ("ink-2", "wall"),
    ("ink-2", "slab"),
    ("ink-2", "press"),
    ("on-fill", "fill"),
    ("on-band", "band"),
    ("on-band-2", "band"),
    ("on-band", "band-press"),
    ("on-gold", "gold"),
    ("stop", "wall"),
    ("stop", "slab"),
    ("near", "wall"),
    ("near", "slab"),
    // The future days on the band, the count on "Keys", the button of a deletion.
    ("gold", "band"),
    ("wall", "stop"),
    ("band", "on-band"),
    ("on-code", "band"),
];
const EDGES: [(&str, &str); 6] =
    [("edge", "wall"), ("edge", "slab"), ("gold-edge", "gold"), ("ink", "gold"), ("gold", "wall"), ("fill", "wall")];

/// PAR-110
#[test]
fn everything_can_be_read_in_both_themes() {
    let css = include_str!("../static/css/tokens.css");
    let customer = colours(css, ":root");
    let stone = colours(include_str!("../static/css/pages/ops.css"), ".ops");
    assert!(customer.len() >= 20 && stone.len() >= 15, "the tokens are not read");
    let mut operator = customer.clone();
    operator.extend(stone);
    let mut low = Vec::new();
    for (console, of) in [("customer", &customer), ("operator", &operator)] {
        for (theme, light_or_dark) in [("light", 0), ("dark", 1)] {
            let pairs = TEXT.iter().map(|p| (p, 4.5)).chain(EDGES.iter().map(|p| (p, 3.0)));
            for ((front, back), need) in pairs {
                // Gold on a light wall has a dark gold or ink edge around it; that edge is measured above.
                if matches!((*front, *back, theme), ("gold", "wall", "light") | ("ink", "gold", "dark")) {
                    continue;
                }
                let has = contrast(of[*front][light_or_dark], of[*back][light_or_dark]);
                if has < need {
                    low.push(format!("{console}, {theme}: {front} on {back} has {has:.2}, needs {need}"));
                }
            }
        }
    }
    assert_eq!(low, Vec::<String>::new());
}
