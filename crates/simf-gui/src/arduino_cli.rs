//! SimF's own copy of arduino-cli: downloaded from Arduino when the user says yes, checked
//! against the sum that Arduino publishes, and unpacked into a folder of SimF's. SimF does not
//! come with it: it is a program of its own, under its own licence, which is put beside it.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::updates::{fetch, whole, work_folder};

/// A published arduino-cli.
#[derive(Debug, Clone)]
pub struct CliSource {
    /// Its version.
    pub version: String,
    /// The address of its ZIP file.
    pub url: String,
    /// The file's size, in bytes.
    pub size: u64,
    /// The file's SHA-256, in hexadecimal.
    pub sha256: String,
    /// The protocols curl may use.
    pub protocols: &'static str,
}

impl CliSource {
    /// The version SimF is tested with, for Windows. Size and sum: GitHub's release v1.5.1 of
    /// arduino/arduino-cli, and the sum also in Arduino's `1.5.1-checksums.txt`.
    pub fn arduino() -> Self {
        Self {
            version: "1.5.1".into(),
            url: "https://downloads.arduino.cc/arduino-cli/arduino-cli_1.5.1_Windows_64bit.zip"
                .into(),
            size: 17_965_819,
            sha256: "fabe42e0eb04d00e776a66178299ff95a46c623dbc260f997e58fd514853dd40".into(),
            protocols: "=https",
        }
    }
}

/// Gets arduino-cli from `source` so that its program is `program`, until it is told to stop.
/// What was in the program's folder is replaced once the new one is whole. `begun` is told the
/// file that is being written.
pub fn get(
    source: &CliSource,
    program: &Path,
    begun: impl FnOnce(&Path),
    stop: &AtomicBool,
) -> Result<(), String> {
    let folder = work_folder()?;
    let zip = folder.join("arduino-cli.zip");
    begun(&zip);
    let host = ("Arduino's server", source.protocols);
    let got = fetch(host, &source.url, &zip, source.size, stop)
        .and_then(|()| whole(&zip, source.size, &source.sha256))
        .and_then(|()| {
            if stop.load(Ordering::Relaxed) {
                return Err("stopped".into());
            }
            put(&zip, program)
        });
    let _ = std::fs::remove_dir_all(&folder);
    got
}

/// Unpacks the program and its licence from `zip` beside where they go, then puts them there.
fn put(zip: &Path, program: &Path) -> Result<(), String> {
    let (Some(folder), Some(name)) = (program.parent(), program.file_name()) else {
        return Err(format!("{} is not a program's path", program.display()));
    };
    let new = folder.with_extension("new");
    let cannot = |what: &str, e: std::io::Error| format!("cannot {what}: {e}");
    let _ = std::fs::remove_dir_all(&new);
    std::fs::create_dir_all(&new)
        .map_err(|e| cannot(&format!("make the folder {}", new.display()), e))?;
    // tar is part of Windows 10 and 11, and reads ZIP files. It cannot open paths with letters
    // that are not of the system's code page, as a user's name may have: it works in the folder.
    const HERE: &str = "arduino-cli.zip";
    std::fs::copy(zip, new.join(HERE)).map_err(|e| cannot("copy the file", e))?;
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:/Windows".into());
    let mut command = Command::new(Path::new(&root).join("System32/tar.exe"));
    command.args(["-xf", HERE]).current_dir(&new);
    command.arg(name).arg("LICENSE.txt");
    command.stdin(Stdio::null()).stdout(Stdio::null());
    let unpacked = simf_mcu::host::background(&mut command, 0)
        .output()
        .map_err(|e| cannot("start tar, which unpacks the file", e))
        .and_then(|ran| {
            if ran.status.success() && new.join(name).is_file() {
                let _ = std::fs::remove_file(new.join(HERE));
                return Ok(());
            }
            let said = String::from_utf8_lossy(&ran.stderr);
            Err(format!("the file could not be unpacked: {}", said.trim()))
        })
        .and_then(|()| {
            if folder.exists() {
                std::fs::remove_dir_all(folder)
                    .map_err(|e| cannot(&format!("replace {}", folder.display()), e))?;
            }
            std::fs::rename(&new, folder)
                .map_err(|e| cannot(&format!("put arduino-cli in {}", folder.display()), e))
        });
    if unpacked.is_err() {
        let _ = std::fs::remove_dir_all(&new);
    }
    unpacked
}
