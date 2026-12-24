//! Attacks on what the app leaves on the disk. A process of its own, because the hook for panics is shared.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt as _;

/// desktop.md 4.1: the folder for log and crash notes is only for this user (0700), the note itself too (0600).
#[test]
fn the_folder_of_the_crash_note_is_private() {
    let outside = tempfile::tempdir().unwrap();
    let folder = outside.path().join("blance");
    blance_desktop::shell::watch_for_crashes(folder.clone());
    std::thread::spawn(|| panic!("secret question")).join().unwrap_err();
    drop(std::panic::take_hook());
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&folder.join("crash.txt")), 0o600);
    assert_eq!(mode(&folder), 0o700, "everybody on this computer can look into the folder");
}
