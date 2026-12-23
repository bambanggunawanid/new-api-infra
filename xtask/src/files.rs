use std::path::Path;

use anyhow::{Context as _, Result};

/// Folders of the stack that this one replaces. They keep their own words until they are deleted.
const OLD_STACK: [&str; 7] = ["compose", "host", "ops", "scripts", "services", "systemd", "web"];
/// What is made by programs, and what belongs to a tool.
const NOT_OURS: [&str; 3] = ["target", "node_modules", ".git"];
/// Larger files are data, not something that a person wrote.
const LARGEST: u64 = 2 << 20;

/// A text file of the repository.
pub struct File {
    /// From the root, with `/`.
    pub path: String,
    pub text: String,
}

impl File {
    pub fn extension(&self) -> &str {
        self.path.rsplit_once('.').map_or("", |(_, extension)| extension)
    }
}

/// Every text file below `root` that belongs to the new product, in the order of their names.
pub fn all(root: &Path) -> Result<Vec<File>> {
    let mut files = Vec::new();
    walk(root, "", &mut files).with_context(|| format!("Could not read {}", root.display()))?;
    Ok(files)
}

fn walk(folder: &Path, prefix: &str, files: &mut Vec<File>) -> Result<()> {
    let mut entries = std::fs::read_dir(folder)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let (path, kind) = (format!("{prefix}{name}"), entry.file_type()?);
        let is_old = prefix.is_empty() && OLD_STACK.contains(&name.as_str());
        if kind.is_dir() && !is_old && !NOT_OURS.contains(&name.as_str()) {
            walk(&entry.path(), &format!("{path}/"), files)?;
        } else if kind.is_file()
            && entry.metadata()?.len() <= LARGEST
            && let Ok(text) = String::from_utf8(std::fs::read(entry.path())?)
        {
            files.push(File { path, text });
        }
    }
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A folder with these files in it.
    pub fn folder(files: &[(&str, &str)]) -> tempfile::TempDir {
        let folder = tempfile::tempdir().unwrap();
        for (path, text) in files {
            let path = folder.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        folder
    }

    #[test]
    fn the_old_stack_and_what_programs_make_are_left_out() {
        let folder = folder(&[
            ("README.md", "a"),
            ("web/index.html", "old"),
            ("services/payments/app.py", "old"),
            ("crates/web/src/lib.rs", "new"),
            ("target/debug/x.d", "made"),
            ("crates/desktop/target/x.rs", "made"),
            (".github/workflows/ci.yml", "ci"),
            (".git/config", "git"),
        ]);
        std::fs::write(folder.path().join("picture.png"), [0x89, b'P', 0xff, 0xfe]).unwrap();
        std::fs::write(folder.path().join("huge.txt"), "x".repeat(3 << 20)).unwrap();
        let files = all(folder.path()).unwrap();
        let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, [".github/workflows/ci.yml", "README.md", "crates/web/src/lib.rs"]);
        assert_eq!((files[0].extension(), files[2].extension()), ("yml", "rs"));
        assert!(all(&folder.path().join("nowhere")).is_err());
    }
}
