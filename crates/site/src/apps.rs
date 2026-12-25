//! The programs for customers, with the line that installs each one.

use std::sync::Arc;

use axum::extract::State;
use axum::response::Response;
use serde::Serialize;

use crate::downloads::{Release, ReleaseFile};
use crate::site::{Asked, Site};

/// The systems, in the order of the page.
const SYSTEMS: [(&str, &str); 3] = [("macos", "macOS"), ("windows", "Windows"), ("linux", "Linux")];

#[derive(Serialize)]
struct Shown {
    version: String,
    /// When it was made: `23 Dec 2026`.
    made: String,
    cli: Vec<System>,
    desktop: Vec<System>,
    /// Whether a file is there that the system will warn about.
    has_unsigned: bool,
    telegram: Option<String>,
    /// `in the terminal and on the desktop`: where a program exists. Empty: there is none yet.
    places: String,
    canonical: String,
    site_url: String,
}

#[derive(Serialize)]
struct System {
    name: &'static str,
    files: Vec<File>,
}

#[derive(Serialize)]
struct File {
    #[serde(flatten)]
    file: ReleaseFile,
    href: String,
    /// `Mac with Apple or Intel processor`
    fits: &'static str,
    /// `Installer`
    what: &'static str,
    /// `12,4 MB`
    size_words: String,
}

/// `/apps`
pub(crate) async fn page(State(site): State<Arc<Site>>, asked: Asked) -> Response {
    let look = site.look(&asked).await;
    let release = site.downloads.release();
    let systems = |program: &str| release.as_deref().map(|r| systems(r, program)).unwrap_or_default();
    let released = look.facts.released;
    let places =
        [(released.cli, "in the terminal"), (released.desktop, "on the desktop"), (released.telegram, "in Telegram")];
    let places: Vec<&str> = places.iter().filter(|(is_there, _)| *is_there).map(|(_, words)| *words).collect();
    let shown = Shown {
        places: crate::facts::in_words(&places, "and"),
        version: release.as_ref().map(|r| r.version.clone()).unwrap_or_default(),
        made: release.as_ref().and_then(|r| r.at).map(crate::facts::day).unwrap_or_default(),
        cli: systems("cli"),
        desktop: systems("desktop"),
        has_unsigned: release.as_ref().is_some_and(|r| r.files.iter().any(|f| !f.signed && f.system != "linux")),
        telegram: bot(&site).await,
        canonical: site.config.site.at("/apps"),
        site_url: site.config.site.to_string(),
    };
    site.show(look, "Apps", "site/apps.html", shown)
}

fn systems(release: &Release, program: &str) -> Vec<System> {
    let of = |(id, name): (&str, &'static str)| {
        let files = release.of(program).filter(|f| f.system == id).map(|file| File {
            href: release.address(file),
            fits: match (id, file.processor.as_str()) {
                ("macos", "universal") => "Apple and Intel processors",
                (_, "aarch64") => "ARM processors, 64 bit",
                (_, "x86_64") => "Intel and AMD processors, 64 bit",
                _ => "All processors",
            },
            what: match file.kind.as_str() {
                "deb" => "Package for Debian and Ubuntu",
                "rpm" => "Package for Fedora and openSUSE",
                "dmg" => "Disk image",
                "exe" => "Installer",
                "AppImage" => "Runs without installing",
                _ => "Archive",
            },
            size_words: megabytes(file.size),
            file: file.clone(),
        });
        System { name, files: files.collect() }
    };
    SYSTEMS.into_iter().map(of).filter(|system| !system.files.is_empty()).collect()
}

fn megabytes(bytes: u64) -> String {
    let tenths = (bytes.max(1) * 10).div_ceil(1_000_000);
    format!("{},{} MB", tenths / 10, tenths % 10)
}

/// The name of the customers' bot, once it has said it.
pub(crate) async fn bot(site: &Site) -> Option<String> {
    let name = site.store.read(|c| blance_store::settings::recall(c, "telegram.bot_name")).await;
    let name = name.inspect_err(|error| tracing::warn!(%error, "the name of the bot could not be read")).ok()??;
    let name = name.as_str()?.trim_start_matches('@').to_owned();
    (!name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')).then_some(name)
}

#[cfg(test)]
mod tests {
    #[test]
    fn sizes_are_rounded_up() {
        assert_eq!(super::megabytes(12_340_000), "12,4 MB");
        assert_eq!(super::megabytes(0), "0,1 MB");
    }
}
