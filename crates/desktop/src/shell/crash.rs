use std::backtrace::Backtrace;
use std::fs;
use std::io::Write as _;
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};

/// The note of an unexpected end: where it happened and in which version. Never what was asked or answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crash {
    pub file: PathBuf,
}

const NAME: &str = "crash.txt";
const SEEN: &str = "crash-seen.txt";

/// Writes a note into `folder` when the app ends unexpectedly. Nothing is ever sent by itself.
pub fn install(folder: PathBuf) {
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        write(&folder, info).ok();
        before(info);
    }));
}

fn write(folder: &Path, info: &PanicHookInfo<'_>) -> std::io::Result<()> {
    private_folder(folder)?;
    let file = folder.join(NAME);
    let mut out = private(&file)?;
    let place = info.location().map_or_else(|| "unknown".to_owned(), ToString::to_string);
    let thread = std::thread::current().name().unwrap_or("unnamed").to_owned();
    // The message of a panic can contain a text that was being handled, so only its place is written.
    writeln!(out, "BlanceAI {} on {} {}", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH)?;
    writeln!(out, "Thread {thread}, at {place}\n")?;
    writeln!(out, "{}", Backtrace::force_capture())?;
    out.sync_all()
}

/// A folder that only this user can look into, also when it was there before.
fn private_folder(folder: &Path) -> std::io::Result<()> {
    if let Some(above) = folder.parent() {
        fs::create_dir_all(above)?;
    }
    let mut how = fs::DirBuilder::new();
    how.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut how, 0o700);
    how.create(folder)?;
    #[cfg(unix)]
    fs::set_permissions(folder, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    Ok(())
}

/// A file that only this user can read.
fn private(file: &Path) -> std::io::Result<fs::File> {
    let mut how = fs::OpenOptions::new();
    how.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut how, 0o600);
    how.open(file)
}

/// The note of the last end, if it was not shown yet. It is kept under another name, so it is shown once.
pub fn last(folder: &Path) -> Option<Crash> {
    let file = folder.join(SEEN);
    fs::rename(folder.join(NAME), &file).ok()?;
    Some(Crash { file })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_is_written_once_without_the_words_of_the_panic() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(last(folder.path()), None);
        let place = folder.path().to_owned();
        install(place);
        let ended =
            std::thread::Builder::new().name("engine".into()).spawn(|| panic!("secret question")).unwrap().join();
        // Other tests must not write here.
        drop(std::panic::take_hook());
        assert!(ended.is_err());
        let crash = last(folder.path()).unwrap();
        let note = fs::read_to_string(&crash.file).unwrap();
        assert!(note.contains("Thread engine, at src/shell/crash.rs") && note.contains(env!("CARGO_PKG_VERSION")));
        assert!(!note.contains("secret question"));
        assert_eq!(last(folder.path()), None, "it is shown once");
        #[cfg(unix)]
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(&fs::metadata(crash.file).unwrap().permissions()) & 0o777,
            0o600
        );
    }
}
