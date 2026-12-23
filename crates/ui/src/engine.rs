use std::path::Path;
use std::sync::Arc;

use blance_common::Ms;
use minijinja::value::{Serde, Value};
use minijinja::{
    AutoEscape, Environment, TemplateSource, UndefinedBehavior, context, path_loader, syntax::SyntaxConfig,
};
use serde::Serialize;

use crate::assets::Assets;
use crate::draw::{self, Used};
use crate::page::{Page, Site};
use crate::{RenderError, capped, charts, dates, filters, side};

/// The templates of one crate, compiled into it. Made with [`templates!`](crate::templates).
#[derive(Debug)]
pub struct TemplateSet {
    /// First part of every template name: `web` for `web/keys/list.html`.
    pub prefix: &'static str,
    /// Where the files were when the program was built.
    pub folder: &'static str,
    pub files: &'static [(&'static str, &'static str)],
}

/// Lists the files of a crate's `templates` folder. A test ([`check::folder`](crate::check::folder)) finds a file that is missing here.
///
/// ```ignore
/// pub static TEMPLATES: TemplateSet = blance_ui::templates!("web": "home/page.html", "keys/list.html");
/// ```
#[macro_export]
macro_rules! templates {
    ($prefix:literal: $($file:literal),+ $(,)?) => {
        $crate::TemplateSet {
            prefix: $prefix,
            folder: concat!(env!("CARGO_MANIFEST_DIR"), "/templates"),
            files: &[$(($file, include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/templates/", $file)))),+],
        }
    };
}

/// Where the engine reads templates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// From the program itself.
    Embedded,
    /// From the source folders, read again whenever a file changes. Falls back to the program when a folder is gone.
    Disk,
}

impl Default for Source {
    /// Development builds read the files, release builds never do.
    fn default() -> Self {
        if cfg!(debug_assertions) { Self::Disk } else { Self::Embedded }
    }
}

/// Renders pages. Make one at start and share it.
pub struct Engine {
    env: Environment<'static>,
}

/// A mail, ready to be sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mail {
    pub subject: String,
    pub text: String,
    pub html: String,
}

/// Stands where the patterns of a page belong until it is known which ones the page uses. Page data cannot contain it,
/// because everything from outside is escaped.
const PATTERNS: &str = "<!--patterns-->";

impl Engine {
    /// `sets` are the templates of the calling crates; those of this crate are always there.
    pub fn new(
        sets: &[&'static TemplateSet],
        assets: Arc<Assets>,
        site: &Site,
        source: Source,
    ) -> Result<Self, RenderError> {
        let mut env = Environment::new();
        env.set_undefined_behavior(UndefinedBehavior::Strict);
        env.set_auto_escape_callback(|name| if name.ends_with(".txt") { AutoEscape::None } else { AutoEscape::Html });
        env.set_formatter(|out, state, value| match value.as_str() {
            Some(text) if !value.is_safe() && matches!(state.auto_escape(), AutoEscape::Html) => {
                Ok(out.write_str(&filters::escape_html(text))?)
            }
            // A mail as text has nothing to escape, but a value must not start a line of its own, such as a second subject.
            Some(text) if !value.is_safe() => Ok(out.write_str(&filters::one_line(text))?),
            _ => minijinja::escape_formatter(out, state, value),
        });
        env.set_syntax(SyntaxConfig::builder().trim_blocks(true).lstrip_blocks(true).build()?);
        env.set_auto_reload(source == Source::Disk);
        let sets: Vec<&'static TemplateSet> = std::iter::once(&crate::TEMPLATES).chain(sets.iter().copied()).collect();
        env.set_loader(move |name| load(&sets, name, source));
        env.add_global("site", Value::from(Serde(site)));
        env.add_function("asset", move |name: &str| {
            assets.address(name).ok_or_else(|| crate::error::wrong(format!("there is no asset {name:?}")))
        });
        env.add_function("patterns", || Value::from_safe_string(PATTERNS.to_owned()));
        filters::register(&mut env);
        dates::register(&mut env);
        draw::register(&mut env);
        side::register(&mut env);
        charts::register(&mut env);
        capped::register(&mut env);
        Ok(Self { env })
    }

    /// A whole page. `data` is a structure whose fields the template sees by name, next to `page` and `site`.
    pub fn page(&self, template: &str, page: &Page, data: impl Serialize) -> Result<String, RenderError> {
        let (html, used) = self.render(template, page, data)?;
        Ok(html.replacen(PATTERNS, &used.page_defs(), 1))
    }

    /// A part of a page for `/app/live`: elements with ids that replace those on the page. Patterns that the page may
    /// not have yet follow after them, and the script keeps only the new ones.
    pub fn fragment(&self, template: &str, page: &Page, data: impl Serialize) -> Result<String, RenderError> {
        let (html, used) = self.render(template, page, data)?;
        Ok(html + &used.fragment_defs())
    }

    /// A mail in both forms: `ui/mail/code` stands for `ui/mail/code.txt`, whose first line is the subject, and
    /// `ui/mail/code.html`. Times in it are those of `zone`.
    pub fn mail(&self, template: &str, now: Ms, zone: &str, data: impl Serialize) -> Result<Mail, RenderError> {
        let page = Page::for_mail(now, zone);
        let data = Value::from(Serde(data));
        let (text, _) = self.render(&format!("{template}.txt"), &page, &data)?;
        let (html, _) = self.render(&format!("{template}.html"), &page, &data)?;
        let (subject, text) = text.trim_start().split_once('\n').unwrap_or_default();
        let subject = subject.strip_prefix("Subject: ").unwrap_or(subject).trim().to_owned();
        Ok(Mail { subject, text: text.trim().to_owned() + "\n", html })
    }

    fn render(&self, template: &str, page: &Page, data: impl Serialize) -> Result<(String, Used), RenderError> {
        let data = Value::from(Serde(data));
        let context = context! { page => Value::from(Serde(page)), ..data };
        let mut captured = self.env.get_template(template)?.render_captured(context)?;
        let used = captured.with_state_mut(|state| std::mem::take(state.get_or_insert_extension_with(Used::default)));
        Ok((captured.into_output(), used))
    }
}

fn load(sets: &[&'static TemplateSet], name: &str, source: Source) -> Result<Option<TemplateSource>, minijinja::Error> {
    // The files of this crate lie in a folder with its own prefix, so that the name is the path.
    let in_set = |set: &'static TemplateSet| {
        if set.prefix == "ui" {
            name.starts_with("ui/").then_some(name)
        } else {
            name.strip_prefix(set.prefix)?.strip_prefix('/')
        }
    };
    for set in sets {
        let Some(file) = in_set(set) else { continue };
        if source == Source::Disk
            && Path::new(set.folder).is_dir()
            && let Some(found) = path_loader(set.folder)(file)?
        {
            return Ok(Some(found));
        }
        if let Some((_, text)) = set.files.iter().find(|(known, _)| *known == file) {
            return Ok(Some(TemplateSource::new(*text)));
        }
    }
    Ok(None)
}
