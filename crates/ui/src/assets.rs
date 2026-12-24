//! Styles, fonts and the script, under addresses that change with their content: `/assets/ui.4f0c2a91b3.css`.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;

use crate::Source;

/// A file that another crate adds.
#[derive(Clone, Copy, Debug)]
pub struct StaticFile {
    /// `try.js`
    pub name: &'static str,
    pub bytes: &'static [u8],
}

/// A file as it is sent.
#[derive(Clone, Debug)]
pub struct Asset {
    pub name: String,
    /// `/assets/ui.4f0c2a91b3.css`
    pub address: String,
    pub content_type: &'static str,
    pub body: Cow<'static, [u8]>,
}

/// All files the pages refer to. Make one at start, before the [`Engine`](crate::Engine).
#[derive(Debug)]
pub struct Assets {
    source: Source,
    more: Vec<StaticFile>,
    built: BTreeMap<String, Arc<Asset>>,
}

macro_rules! files {
    ($($name:literal),+ $(,)?) => {
        &[$(($name, include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/static/", $name)).as_slice())),+]
    };
}

/// Every file of `static/` that is part of something sent. Fonts come first, because styles name their addresses.
const FILES: &[(&str, &[u8])] = files!(
    "fonts/familjen-grotesk.woff2",
    "fonts/atkinson-hyperlegible-mono.woff2",
    "css/tokens.css",
    "css/base.css",
    "css/shell.css",
    "css/parts.css",
    "css/work.css",
    "css/pages/account.css",
    "css/pages/auth.css",
    "css/pages/build.css",
    "css/pages/docs.css",
    "css/pages/find.css",
    "css/pages/guide.css",
    "css/pages/home.css",
    "css/pages/key.css",
    "css/pages/keys.css",
    "css/pages/landing.css",
    "css/pages/message.css",
    "css/pages/money.css",
    "css/pages/ops.css",
    "css/pages/requests.css",
    "js/app.js",
);

/// What one style sheet is made of. `tiles` is the style sheet of the tile engine.
const SHEETS: &[(&str, &[&str])] = &[
    ("ui.css", &["css/tokens.css", "tiles", "css/base.css", "css/shell.css", "css/parts.css"]),
    ("work.css", &["css/work.css"]),
    ("account.css", &["css/pages/account.css"]),
    ("auth.css", &["css/pages/auth.css"]),
    ("build.css", &["css/pages/build.css"]),
    ("docs.css", &["css/pages/docs.css"]),
    ("find.css", &["css/pages/find.css"]),
    ("guide.css", &["css/pages/guide.css"]),
    ("home.css", &["css/pages/home.css"]),
    ("key.css", &["css/pages/key.css"]),
    ("keys.css", &["css/pages/keys.css"]),
    ("landing.css", &["css/pages/landing.css"]),
    ("message.css", &["css/pages/message.css"]),
    ("money.css", &["css/pages/money.css"]),
    ("ops.css", &["css/pages/ops.css"]),
    ("requests.css", &["css/pages/requests.css"]),
];

impl Assets {
    /// `more` are the files of the calling crates, for example `try.js`.
    pub fn new(more: &[StaticFile], source: Source) -> Self {
        let mut assets = Self { source, more: more.to_vec(), built: BTreeMap::new() };
        assets.built = assets.build();
        assets
    }

    /// The address of a file by its plain name: `ui.css`.
    pub fn address(&self, name: &str) -> Option<String> {
        self.by_name(name).map(|asset| asset.address.clone())
    }

    /// The file for a path such as `/assets/ui.4f0c2a91b3.css`. The second value is `false` when the hash is not ours:
    /// then the answer is our current file and must not be stored, because two releases may run at once.
    pub fn find(&self, path: &str) -> Option<(Arc<Asset>, bool)> {
        let file = path.strip_prefix("/assets/")?;
        let (stem, kind) = file.rsplit_once('.')?;
        let (name, _hash) = stem.rsplit_once('.')?;
        let asset = self.by_name(&format!("{name}.{kind}"))?;
        let ours = asset.address == path;
        Some((asset, ours))
    }

    /// Every file, for a static copy of the pages.
    pub fn all(&self) -> Vec<Arc<Asset>> {
        if self.source == Source::Disk { self.build() } else { self.built.clone() }.into_values().collect()
    }

    fn by_name(&self, name: &str) -> Option<Arc<Asset>> {
        match self.source {
            Source::Embedded => self.built.get(name).cloned(),
            // While styles are being written, every page shows the newest ones.
            Source::Disk => self.build().get(name).cloned(),
        }
    }

    fn build(&self) -> BTreeMap<String, Arc<Asset>> {
        let mut out: BTreeMap<String, Arc<Asset>> = BTreeMap::new();
        let mut add = |name: &str, content_type: &'static str, body: Cow<'static, [u8]>| {
            let (stem, kind) = name.rsplit_once('.').unwrap_or((name, "bin"));
            let address = format!("/assets/{stem}.{}.{kind}", hash(&body));
            out.insert(name.to_owned(), Arc::new(Asset { name: name.to_owned(), address, content_type, body }));
        };
        let mut fonts = Vec::new();
        for (path, _) in FILES.iter().filter(|(path, _)| path.starts_with("fonts/")) {
            let name = path.trim_start_matches("fonts/");
            let body = self.read(path);
            fonts.push((name, format!("/assets/{}.{}.woff2", name.trim_end_matches(".woff2"), hash(&body))));
            add(name, "font/woff2", body);
        }
        for (name, parts) in SHEETS {
            let mut css = String::new();
            for part in *parts {
                match *part {
                    "tiles" => css.push_str(&blance_tiles::svg::stylesheet()),
                    path => css.push_str(&minify_css(&String::from_utf8_lossy(&self.read(path)))),
                }
            }
            for (font, address) in &fonts {
                css = css.replace(&format!("asset:{font}"), address);
            }
            add(name, "text/css; charset=utf-8", Cow::Owned(css.into_bytes()));
        }
        let script = minify_js(&String::from_utf8_lossy(&self.read("js/app.js")));
        add("app.js", "text/javascript; charset=utf-8", Cow::Owned(script.into_bytes()));
        for file in &self.more {
            add(file.name, content_type(file.name), Cow::Borrowed(file.bytes));
        }
        out
    }

    fn read(&self, path: &str) -> Cow<'static, [u8]> {
        if self.source == Source::Disk
            && let Ok(bytes) = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("static").join(path))
        {
            return Cow::Owned(bytes);
        }
        FILES.iter().find(|(name, _)| *name == path).map_or(Cow::Borrowed(&[]), |(_, bytes)| Cow::Borrowed(*bytes))
    }
}

fn content_type(name: &str) -> &'static str {
    match name.rsplit_once('.').map(|(_, kind)| kind) {
        Some("css") => "text/css; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("woff2") => "font/woff2",
        _ => "application/octet-stream",
    }
}

/// FNV-1a over the content. It only has to change when the file does; nothing trusts it.
fn hash(bytes: &[u8]) -> String {
    let value = bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3));
    let mut out = String::with_capacity(10);
    let _ = write!(out, "{:010x}", value >> 24);
    out
}

/// Removes comments and white space that has no meaning. For our own style sheets only: it does not know strings.
pub fn minify_css(css: &str) -> String {
    let mut text = String::with_capacity(css.len());
    let mut rest = css;
    while let Some((before, after)) = rest.split_once("/*") {
        text.push_str(before);
        rest = after.split_once("*/").map_or("", |(_, after)| after);
    }
    text.push_str(rest);
    let mut out = String::with_capacity(text.len());
    for word in text.split_whitespace() {
        // A blank matters between two words, but never next to these.
        let open = out.is_empty() || out.ends_with(['{', '}', ';', ',', '>']) || out.ends_with(':');
        if !open && !word.starts_with(['{', '}', ';', '>']) {
            out.push(' ');
        }
        out.push_str(word);
    }
    out.replace(";}", "}")
}

/// Removes indentation, lines that are only a comment, and spaces that part nothing. Lines stay, so a missing semicolon means
/// what it meant before. Texts and patterns stay as they are; the script has no template text over several lines.
pub fn minify_js(js: &str) -> String {
    let lines = js.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with("//"));
    lines.fold(String::with_capacity(js.len()), |mut out, line| {
        squeeze(line, &mut out);
        out.push('\n');
        out
    })
}

/// Writes one line of a script without the spaces that no reader needs.
fn squeeze(line: &str, out: &mut String) {
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    // Inside of a text or a pattern: the character that ends it.
    let mut ends: Option<char> = None;
    let (mut is_escaped, mut in_brackets) = (false, false);
    let mut before = '\n';
    let mut rest = line.chars().peekable();
    while let Some(c) = rest.next() {
        match ends {
            Some(end) => {
                let is_over = c == end && !is_escaped && !in_brackets;
                if end == '/' && !is_escaped {
                    in_brackets = if in_brackets { c != ']' } else { c == '[' };
                }
                is_escaped = c == '\\' && !is_escaped;
                if is_over {
                    ends = None;
                }
            }
            None if matches!(c, '"' | '\'' | '`') => ends = Some(c),
            // A slash after a value divides; after anything else it begins a pattern.
            None if c == '/' && "(,=:[!&|?{};\n".contains(before) => ends = Some('/'),
            None if c == ' ' => {
                let next = rest.peek().copied().unwrap_or('\n');
                let parts = (is_word(before) && is_word(next)) || (matches!(before, '+' | '-') && next == before);
                if !parts {
                    continue;
                }
            }
            None => {}
        }
        out.push(c);
        before = c;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_follow_the_content() {
        let assets = Assets::new(&[StaticFile { name: "try.js", bytes: b"let a" }], Source::Embedded);
        let address = assets.address("ui.css").unwrap();
        let (found, ours) = assets.find(&address).unwrap();
        assert!(ours && found.name == "ui.css" && found.content_type.starts_with("text/css"));
        let (old, ours) = assets.find("/assets/ui.0000000000.css").unwrap();
        assert!(!ours && old.address == address);
        assert_eq!(assets.find("/assets/try.1.js").unwrap().0.body.as_ref(), b"let a");
        for wrong in ["/assets/none.1.css", "/assets/ui.css", "/other/ui.1.css", "/assets/../ui.1.css"] {
            assert!(assets.find(wrong).is_none(), "{wrong}");
        }
        assert_ne!(hash(b"a"), hash(b"b"));
    }

    #[test]
    fn styles_name_the_fonts_by_address() {
        let assets = Assets::new(&[], Source::Embedded);
        let css = String::from_utf8(assets.find(&assets.address("ui.css").unwrap()).unwrap().0.body.to_vec()).unwrap();
        assert!(css.contains(&assets.address("familjen-grotesk.woff2").unwrap()));
        assert!(!css.contains("asset:") && !css.contains("/*"));
    }

    #[test]
    fn small_styles_mean_the_same() {
        let css = "/* a */\na :hover, b > c {\n  margin: 0 auto;\n  width: calc(1px + 2px);\n}\n";
        assert_eq!(minify_css(css), "a :hover,b>c{margin:0 auto;width:calc(1px + 2px)}");
        assert_eq!(minify_js("  // a\n  let a = 1;\n\n  a()\n"), "let a=1;\na()\n");
        for (long, short) in [
            (r#"say("a  b", ' c ');"#, r#"say("a  b",' c ');"#),
            (r"const x = a / b + +c, y = `1 ${ z }`;", r"const x=a/b+ +c,y=`1 ${ z }`;"),
            (r#"t.replace(/[ /"] \/ x/g, "").split( " " )"#, r#"t.replace(/[ /"] \/ x/g,"").split(" ")"#),
            (r#"if (a in b) return "x"; else return !c"#, r#"if(a in b)return"x";else return!c"#),
            (r#""a \" b" + c"#, r#""a \" b"+c"#),
        ] {
            assert_eq!(minify_js(long).trim_end(), short);
        }
    }
}
