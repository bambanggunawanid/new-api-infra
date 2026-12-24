use std::io;

/// Starts the app when the customer logs in, or no longer.
///
/// Linux: a file in `autostart`, tried here. macOS: a launch agent for the user, and Windows: the `Run` key through the
/// system's own tool; both written after their documentation and not run yet.
pub fn set(on: bool) -> io::Result<()> {
    let program = std::env::current_exe()?;
    system::set(on, &program)
}

#[cfg(target_os = "linux")]
mod system {
    use std::path::{Path, PathBuf};
    use std::{fs, io};

    fn folder() -> Option<PathBuf> {
        let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
        config.or_else(|| std::env::home_dir().map(|h| h.join(".config"))).map(|c| c.join("autostart"))
    }

    pub fn set(on: bool, program: &Path) -> io::Result<()> {
        let folder = folder().ok_or(io::ErrorKind::NotFound)?;
        set_in(&folder, on, program)
    }

    pub fn set_in(folder: &Path, on: bool, program: &Path) -> io::Result<()> {
        let file = folder.join(format!("{}.desktop", crate::shell::APP_ID));
        if !on {
            return match fs::remove_file(file) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                other => other,
            };
        }
        fs::create_dir_all(folder)?;
        fs::write(file, entry(program))
    }

    /// The path in quotes, with the characters escaped that the desktop entry format names.
    fn entry(program: &Path) -> String {
        let mut path = String::new();
        for c in program.to_string_lossy().chars() {
            match c {
                '"' | '`' | '$' | '\\' => path.extend(['\\', '\\', c]),
                '%' => path.push_str("%%"),
                c if c.is_control() => {}
                c => path.push(c),
            }
        }
        format!(
            "[Desktop Entry]\nType=Application\nName=BlanceAI\nExec=\"{path}\" --hidden\nX-GNOME-Autostart-enabled=true\n"
        )
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn it_is_written_and_taken_away_again() {
            let folder = tempfile::tempdir().unwrap();
            set_in(folder.path(), true, Path::new("/opt/My $App/blance-desktop")).unwrap();
            let file = folder.path().join("id.blance.desktop.desktop");
            let text = fs::read_to_string(&file).unwrap();
            assert!(text.contains("Exec=\"/opt/My \\\\$App/blance-desktop\" --hidden\n"), "{text}");
            set_in(folder.path(), false, Path::new("/x")).unwrap();
            assert!(!file.exists());
            set_in(folder.path(), false, Path::new("/x")).unwrap();
        }
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::path::Path;
    use std::{fs, io};

    /// Not run yet. A launch agent works from macOS 12 on; the newer service needs a signed bundle.
    pub fn set(on: bool, program: &Path) -> io::Result<()> {
        let home = std::env::home_dir().ok_or(io::ErrorKind::NotFound)?;
        let folder = home.join("Library/LaunchAgents");
        let file = folder.join(format!("{}.plist", crate::shell::APP_ID));
        if !on {
            return match fs::remove_file(file) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                other => other,
            };
        }
        let path = program.to_string_lossy().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        fs::create_dir_all(&folder)?;
        fs::write(
            file,
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>Label</key><string>{}</string>\
                 <key>ProgramArguments</key><array><string>{path}</string><string>--hidden</string></array>\
                 <key>RunAtLoad</key><true/></dict></plist>\n",
                crate::shell::APP_ID
            ),
        )
    }
}

#[cfg(target_os = "windows")]
mod system {
    use std::io;
    use std::path::Path;
    use std::process::Command;

    /// Not run yet. A copy from the Store uses a start-up task of its package instead.
    pub fn set(on: bool, program: &Path) -> io::Result<()> {
        const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
        let mut command = Command::new("reg");
        if on {
            let value = format!("\"{}\" --hidden", program.display());
            command.args(["add", KEY, "/v", "BlanceAI", "/t", "REG_SZ", "/f", "/d", &value]);
        } else {
            command.args(["delete", KEY, "/v", "BlanceAI", "/f"]);
        }
        if command.status()?.success() || !on { Ok(()) } else { Err(io::ErrorKind::PermissionDenied.into()) }
    }
}
