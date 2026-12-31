//! The computer SimF runs on: where a portable SimF keeps its files, and how other programs are
//! started.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

/// The folder beside the program that makes a SimF portable: with it, everything SimF keeps
/// (settings, themes, models, the cache) is in there and not in the user's own folders.
pub const PORTABLE: &str = "SimF-data";

/// This SimF's [`PORTABLE`] folder, if it has one.
pub fn portable_folder() -> Option<PathBuf> {
    portable_beside(&std::env::current_exe().ok()?)
}

fn portable_beside(program: &Path) -> Option<PathBuf> {
    let folder = program.with_file_name(PORTABLE);
    folder.is_dir().then_some(folder)
}

/// Whether the programs SimF starts get no console window.
static HIDDEN: AtomicBool = AtomicBool::new(false);

/// From now on, the programs that SimF starts in the background open no console window: for
/// SimF's window, which has no console that they could share. (From a console they share it, so
/// that Ctrl+C reaches them too.)
pub fn hide_consoles() {
    HIDDEN.store(true, Ordering::Relaxed);
}

/// Prepares `command`, a program that works in the background, as [`hide_consoles`] says, with
/// Windows' other creation flags `flags`. It does nothing on another system.
pub fn background(command: &mut Command, flags: u32) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let hidden = HIDDEN.load(Ordering::Relaxed);
        command.creation_flags(flags | if hidden { CREATE_NO_WINDOW } else { 0 });
    }
    #[cfg(not(windows))]
    let _ = flags;
    command
}

/// The folder for SimF's own copy of the program `name`: in a portable SimF's folder, else
/// `%LOCALAPPDATA%\SimF\<name>`, from the environment's variables as `var` gives them. None
/// on a system for which SimF gets none.
pub(crate) fn own_folder(name: &str, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    if let Some(folder) = portable_folder() {
        return Some(folder.join(name));
    }
    let local = var("LOCALAPPDATA").filter(|v| !v.is_empty())?;
    Some(PathBuf::from(local).join("SimF").join(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_portable_simf_has_its_folder_beside_it() {
        let dir = std::env::temp_dir().join(format!("simf-portable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let program = dir.join("simf-gui.exe");
        assert_eq!(portable_beside(&program), None);
        // A file of that name is no folder.
        std::fs::write(dir.join(PORTABLE), "").unwrap();
        assert_eq!(portable_beside(&program), None);
        std::fs::remove_file(dir.join(PORTABLE)).unwrap();
        std::fs::create_dir(dir.join(PORTABLE)).unwrap();
        assert_eq!(portable_beside(&program), Some(dir.join(PORTABLE)));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
