//! The rules every page has to pass, and the reader of sample data. Used by the tests of the crates that own templates and
//! by the preview.
//!
//! Sample data lies beside the templates: `fixtures/home/page/busy.json` is a state of `templates/home/page.html`. To keep
//! it readable, a text such as `"Rp 1.240"` stands for an amount in micro-rupiah, and an entry `"$from": "../shared.json"`
//! takes over everything from another file first.
#![expect(clippy::panic, reason = "only tests and the preview use this module, and a wrong sample has to stop them")]

mod reading;
mod rules;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use blance_money::MICROS_PER_RUPIAH;
use serde_json::Value;

pub use reading::reading;
pub use rules::{fragment, page};

use crate::{Assets, Engine, Page, RenderError, Site, Source, StaticFile, TemplateSet};

/// One state of one page.
#[derive(Clone, Debug)]
pub struct Sample {
    /// `web/home/page.html`
    pub template: String,
    /// `busy`
    pub state: String,
    pub page: Page,
    pub data: Value,
}

impl Sample {
    /// The sample as the server sends it: a page, or a live message when the template lies in a folder `live`.
    pub fn render(&self, engine: &Engine) -> Result<String, RenderError> {
        if self.is_fragment() {
            engine.fragment(&self.template, &self.page, &self.data)
        } else {
            engine.page(&self.template, &self.page, &self.data)
        }
    }

    /// Whether this is a part of a page that arrives while the page is open.
    pub fn is_fragment(&self) -> bool {
        self.template.contains("/live/")
    }

    /// `web-home-page-busy`, for file names.
    pub fn slug(&self) -> String {
        let (name, kind) = self.template.rsplit_once('.').unwrap_or((&self.template, "html"));
        let text = if kind == "txt" { "-text" } else { "" };
        format!("{}-{}{text}", name.replace('/', "-"), self.state)
    }
}

/// The installation of the samples.
pub fn site() -> Site {
    Site {
        name: "BlanceAI".to_owned(),
        url: "https://blance.example".to_owned(),
        api: "https://api.blance.example".to_owned(),
        support_email: "support@blance.example".to_owned(),
        sales_url: Some("https://blance.example/contact".to_owned()),
        status_url: None,
    }
}

/// An engine that reads the templates from disk, with the sample installation.
pub fn engine(sets: &[&'static TemplateSet]) -> Result<(Engine, Arc<Assets>), RenderError> {
    let own: Vec<StaticFile> = sets.iter().flat_map(|set| scripts(set)).collect();
    let assets = Arc::new(Assets::new(&own, Source::Disk));
    Ok((Engine::new(sets, Arc::clone(&assets), &site(), Source::Disk)?, assets))
}

/// The scripts of a crate lie in `static`, beside `templates`. Tests are the only ones that read them this way.
fn scripts(set: &TemplateSet) -> Vec<StaticFile> {
    let files = files_below(&Path::new(set.folder).with_file_name("static"));
    let file = |path: &PathBuf| {
        let name = path.file_name()?.to_str().filter(|name| name.ends_with(".js"))?.to_owned();
        Some(StaticFile { name: name.leak(), bytes: std::fs::read(path).ok()?.leak() })
    };
    files.iter().filter_map(file).collect()
}

/// Every sample of a set, sorted by name. The folder `fixtures` lies beside `templates`.
///
/// # Panics
/// When a file cannot be read or is not what a page needs: samples are part of the tests.
pub fn samples(set: &TemplateSet) -> Vec<Sample> {
    let root = Path::new(set.folder).with_file_name("fixtures");
    let mut out = Vec::new();
    for path in files_below(&root) {
        let inside = path.strip_prefix(&root).unwrap_or(&path);
        let (Some(folder), Some(state)) = (inside.parent(), inside.file_stem()) else { continue };
        let folder = folder.to_string_lossy().replace('\\', "/");
        if folder.is_empty() || folder.split('/').any(|part| part.starts_with('_')) {
            continue;
        }
        let prefix = if set.prefix == "ui" { String::new() } else { format!("{}/", set.prefix) };
        let kinds: &[&str] = if format!("/{folder}").contains("/mail/") { &["html", "txt"] } else { &["html"] };
        let mut data = read(&path);
        let page = data.as_object_mut().and_then(|map| map.remove("page"));
        let page = page.unwrap_or_else(|| panic!("{} has no page", path.display()));
        let page: Page =
            serde_json::from_value(page).unwrap_or_else(|error| panic!("{}: page: {error}", path.display()));
        for kind in kinds {
            out.push(Sample {
                template: format!("{prefix}{folder}.{kind}"),
                state: state.to_string_lossy().into_owned(),
                page: page.clone(),
                data: data.clone(),
            });
        }
    }
    out.sort_by(|a, b| (&a.template, &a.state).cmp(&(&b.template, &b.state)));
    out
}

fn files_below(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(files_below(&path));
        } else {
            out.push(path);
        }
    }
    out.sort();
    out
}

/// Reads one file with its `$from` and its amounts.
fn read(path: &Path) -> Value {
    let text = std::fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let own: Value = serde_json::from_str(&text).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    resolve(own, path)
}

fn resolve(value: Value, path: &Path) -> Value {
    match value {
        Value::Object(mut map) => {
            let from = map.remove("$from");
            let mut out = match from.as_ref().and_then(Value::as_str) {
                Some(address) => {
                    // `file.json#part` takes one part of a file.
                    let (file, part) = address.split_once('#').unwrap_or((address, ""));
                    let whole = read(&path.with_file_name("").join(file));
                    if part.is_empty() {
                        whole
                    } else {
                        whole.pointer(&format!("/{part}")).cloned().unwrap_or_default()
                    }
                }
                None => Value::Object(serde_json::Map::new()),
            };
            if map.is_empty() && from.is_some() {
                return out;
            }
            for (name, value) in map {
                let value = resolve(value, path);
                merge(&mut out, name, value);
            }
            out
        }
        Value::Array(list) => Value::Array(list.into_iter().map(|v| resolve(v, path)).collect()),
        Value::String(text) if text.starts_with("Rp ") || text.starts_with("- Rp ") => {
            let minus = text.starts_with('-');
            let micros = amount(text.trim_start_matches("- "));
            micros.map_or(Value::String(text), |m| Value::from(if minus { -m } else { m }))
        }
        other => other,
    }
}

/// `Rp 1.240` or `Rp 453,30`; anything else, such as a sentence that begins with an amount, stays text.
fn amount(text: &str) -> Option<i64> {
    let digits = text.strip_prefix("Rp ")?;
    let (whole, sen) = match digits.rsplit_once(',') {
        Some((whole, sen)) if sen.len() == 2 => (whole, sen.parse::<i64>().ok()?),
        _ => (digits, 0),
    };
    let whole: i64 = whole.replace('.', "").parse().ok()?;
    Some(whole * MICROS_PER_RUPIAH + sen * MICROS_PER_RUPIAH / 100)
}

fn merge(into: &mut Value, name: String, value: Value) {
    let Value::Object(map) = into else { return };
    match (map.get_mut(&name), value) {
        (Some(old @ Value::Object(_)), Value::Object(new)) => {
            for (name, value) in new {
                merge(old, name, value);
            }
        }
        (_, value) => {
            map.insert(name, value);
        }
    }
}

/// The page of one sample by the name of its file: `web-home-page-busy`.
pub fn html(set: &'static TemplateSet, slug: &str) -> Result<String, String> {
    let (engine, _) = engine(&[set]).map_err(|error| error.to_string())?;
    let sample =
        samples(set).into_iter().find(|s| s.slug() == slug).ok_or_else(|| format!("there is no sample {slug}"))?;
    sample.render(&engine).map_err(|error| format!("{slug}: {error}"))
}

/// The files of a template folder that are not in its list, the names in the list without a file, and the templates that
/// neither a sample nor another template uses.
pub fn folder(set: &TemplateSet) -> Vec<String> {
    let root = Path::new(set.folder);
    let name_of = |path: &Path| path.strip_prefix(root).unwrap_or(path).to_string_lossy().replace('\\', "/");
    let found: Vec<(String, PathBuf)> = files_below(root).into_iter().map(|p| (name_of(&p), p)).collect();
    let mut wrong = Vec::new();
    for (name, _) in &found {
        if !set.files.iter().any(|f| f.0 == name) {
            wrong.push(format!("{name} is not in the list of templates"));
        }
    }
    for (name, _) in set.files {
        if !found.iter().any(|f| f.0 == *name) {
            wrong.push(format!("{name} is in the list, but there is no such file"));
        }
    }
    let samples = samples(set);
    let texts: String = found.iter().filter_map(|(_, path)| std::fs::read_to_string(path).ok()).collect();
    for (name, _) in &found {
        let full = if set.prefix == "ui" { name.clone() } else { format!("{}/{name}", set.prefix) };
        let used = texts.contains(&format!("\"{full}\"")) || samples.iter().any(|s| s.template == full);
        // The layouts and parts of this crate are used by the crates above it.
        if !used && !name.starts_with("ui/layouts/") && !name.starts_with("ui/parts/") {
            wrong.push(format!("{full} has no sample and nothing uses it"));
        }
    }
    wrong
}

/// Renders every sample of a set and collects what is wrong with each page.
pub fn all(set: &'static TemplateSet) -> Vec<String> {
    let (engine, _) = match engine(&[set]) {
        Ok(engine) => engine,
        Err(error) => return vec![error.to_string()],
    };
    let mut wrong = Vec::new();
    for sample in samples(set) {
        let found = match sample.render(&engine) {
            Ok(html) if sample.template.ends_with(".txt") => rules::text(&html),
            Ok(html) if sample.template.contains("/mail/") => rules::mail(&html, &site().url),
            Ok(html) if sample.is_fragment() => fragment(&html),
            Ok(html) => page(&html),
            Err(error) => vec![error.to_string()],
        };
        wrong.extend(found.into_iter().map(|w| format!("{}: {w}", sample.slug())));
    }
    wrong
}

/// Renders every page once more with names that try to break out of the page, and collects those that managed it. In a
/// mail as text a tag is only letters; there a name breaks out when it starts a line of its own.
pub fn hostile(set: &'static TemplateSet) -> Vec<String> {
    const NAME: &str = "</title></b><form action=/logout>\"'&<img src=x>\r\nSubject: another";
    fn poison(value: &mut Value, inside: &str) {
        match value {
            Value::Object(map) => map.iter_mut().for_each(|(name, value)| poison(value, name)),
            Value::Array(list) => list.iter_mut().for_each(|value| poison(value, inside)),
            Value::String(text)
                if matches!(inside, "name" | "key_name" | "q" | "model" | "detail" | "note" | "subject") =>
            {
                *text = NAME.to_owned();
            }
            _ => {}
        }
    }
    let Ok((engine, _)) = engine(&[set]) else { return vec!["the engine does not start".to_owned()] };
    let mut wrong = Vec::new();
    for mut sample in samples(set) {
        poison(&mut sample.data, "");
        sample.page.title = NAME.to_owned();
        if let Some(person) = &mut sample.page.person {
            person.name = NAME.to_owned();
        }
        match sample.render(&engine) {
            Ok(text) if sample.template.ends_with(".txt") => {
                if text.lines().filter(|line| line.starts_with("Subject:")).count() != 1 {
                    wrong.push(format!("{}: a name starts a line of its own", sample.slug()));
                }
            }
            Ok(html) if html.contains("<form action=/logout") || html.contains("<img src=x") => {
                wrong.push(format!("{}: a name becomes part of the page", sample.slug()));
            }
            Ok(_) => {}
            Err(error) => wrong.push(format!("{}: {error}", sample.slug())),
        }
    }
    wrong
}

/// The size of files as they are sent, each compressed by itself.
pub fn weight<'a>(files: impl IntoIterator<Item = &'a [u8]>) -> usize {
    use std::io::Write as _;
    let one = |bytes: &[u8]| {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::new(6));
        encoder.write_all(bytes).and_then(|()| encoder.finish()).map_or(usize::MAX / 1_000, |out| out.len())
    };
    files.into_iter().map(one).sum()
}
