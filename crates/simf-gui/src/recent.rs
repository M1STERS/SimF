//! The files opened or saved last, for the start page: kept in the user's settings
//! folder (`%APPDATA%\SimF\recent.toml` on Windows), never in a schematic.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// How many files the list keeps.
pub const KEPT: usize = 8;

/// The recent files, newest first, and the file they are kept in.
#[derive(Debug, Clone, Default)]
pub struct RecentFiles {
    /// Where the list is kept; none: only for this session.
    path: Option<PathBuf>,
    files: Vec<PathBuf>,
}

/// The list as its file holds it.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Stored {
    #[serde(default)]
    files: Vec<PathBuf>,
}

impl RecentFiles {
    /// The list kept in `path`: empty if the file is missing or cannot be read (it is
    /// written afresh at the next file opened). Files that no longer exist are left out.
    pub fn load(path: &Path) -> Self {
        let stored: Stored = std::fs::read_to_string(path)
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default();
        let mut files: Vec<PathBuf> = stored.files.into_iter().filter(|f| f.exists()).collect();
        files.truncate(KEPT);
        Self {
            path: Some(path.to_path_buf()),
            files,
        }
    }

    /// The list kept in the user's settings folder ([`settings_file`]), or one for this
    /// session only if there is none.
    pub fn for_user() -> Self {
        settings_file().map_or_else(Self::default, |path| Self::load(&path))
    }

    /// The files, newest first, leaving out those deleted since.
    pub fn files(&self) -> Vec<PathBuf> {
        self.files.iter().filter(|f| f.exists()).cloned().collect()
    }

    /// Puts `file` at the front (once), keeps [`KEPT`] files, and writes the list to its
    /// file. A list that cannot be written stays as it is for this session.
    pub fn add(&mut self, file: &Path) {
        let file = std::path::absolute(file).unwrap_or_else(|_| file.to_path_buf());
        self.files.retain(|f| !same_file(f, &file) && f.exists());
        self.files.insert(0, file);
        self.files.truncate(KEPT);
        if let Some(path) = &self.path {
            let stored = Stored {
                files: self.files.clone(),
            };
            if let Ok(text) = toml::to_string(&stored) {
                if let Some(folder) = path.parent() {
                    let _ = std::fs::create_dir_all(folder);
                }
                let _ = std::fs::write(path, text);
            }
        }
    }
}

/// Whether `a` and `b` name the same file (letter case aside on Windows).
fn same_file(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
    } else {
        a == b
    }
}

/// The user's settings folder: a portable SimF's own, else `SimF` in `%APPDATA%` on Windows, in `$XDG_CONFIG_HOME` or
/// `~/.config` elsewhere.
pub fn settings_folder() -> Option<PathBuf> {
    if let Some(folder) = simf_mcu::host::portable_folder() {
        return Some(folder);
    }
    let folder = if cfg!(windows) {
        PathBuf::from(std::env::var_os("APPDATA")?)
    } else if let Some(config) = std::env::var_os("XDG_CONFIG_HOME") {
        PathBuf::from(config)
    } else {
        PathBuf::from(std::env::var_os("HOME")?).join(".config")
    };
    Some(folder.join("SimF"))
}

/// Where the list is kept: `recent.toml` in the user's settings folder.
pub fn settings_file() -> Option<PathBuf> {
    Some(settings_folder()?.join("recent.toml"))
}
