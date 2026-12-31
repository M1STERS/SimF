//! SimF's own copy of Rust, which builds the ESP32-C3's Rust programs: installed when the user
//! says yes, by Rust's own installer (rustup), which is checked against the sum that Rust
//! publishes. It goes into a folder of SimF's with settings of its own: another Rust on this
//! computer, and `PATH`, stay as they are. SimF does not come with it.

use std::ffi::OsString;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use simf_netlist::arduino::Runner;
use simf_netlist::cargo::{OWN_HOST, own_program, own_variables};

use crate::updates::{fetch, whole, work_folder};

/// The version of Rust that SimF's examples name in their `rust-toolchain.toml`.
pub const TOOLCHAIN: &str = "1.99.1";
/// The ESP32-C3's kind of processor, to Rust.
pub const TARGET: &str = "riscv32imc-unknown-none-elf";

/// A published rustup.
#[derive(Debug, Clone)]
pub struct RustSource {
    /// Its version.
    pub version: String,
    /// The address of its installer.
    pub url: String,
    /// The installer's size, in bytes.
    pub size: u64,
    /// The installer's SHA-256, in hexadecimal.
    pub sha256: String,
    /// The protocols curl may use.
    pub protocols: &'static str,
}

impl RustSource {
    /// The version SimF is tested with, for Windows (Rust publishes its installer for its `gnu`
    /// version and not for [`OWN_HOST`], which it installs all the same). The sum:
    /// `rustup-init.exe.sha256` beside it on Rust's server.
    pub fn rust() -> Self {
        Self {
            version: "1.29.4".into(),
            url: "https://static.rust-lang.org/rustup/archive/1.29.4/x86_64-pc-windows-gnu/\
                  rustup-init.exe"
                .into(),
            size: 14_888_894,
            sha256: "3363f8d4543cb7fc4fccd01acfd3cab48d17d6c2243e4fd8e8cc82db71ad5def".into(),
            protocols: "=https",
        }
    }
}

/// Gets rustup from `source`, and Rust by it, into `folder`, until it is told to stop. What was
/// in the folder is replaced once the new one is whole. `begun` is told the file that is being
/// written, and `told` each line of the installer.
pub fn get(
    source: &RustSource,
    folder: &Path,
    runner: &dyn Runner,
    begun: impl FnOnce(&Path),
    told: &mut dyn FnMut(&str),
    stop: &AtomicBool,
) -> Result<(), String> {
    let work = work_folder()?;
    // (Rustup is one program: as `rustup-init` it installs.)
    let installer = work.join("rustup-init.exe");
    begun(&installer);
    let new = folder.with_extension("new");
    let host = ("Rust's server", source.protocols);
    let got = fetch(host, &source.url, &installer, source.size, stop)
        .and_then(|()| whole(&installer, source.size, &source.sha256))
        .and_then(|()| {
            if stop.load(Ordering::Relaxed) {
                return Err("stopped".into());
            }
            let _ = std::fs::remove_dir_all(&new);
            std::fs::create_dir_all(&new)
                .map_err(|e| format!("cannot make the folder {}: {e}", new.display()))?;
            install(&installer, &new, runner, told, stop)
        })
        .and_then(|()| {
            let cannot = |what: &str, e: std::io::Error| format!("cannot {what}: {e}");
            if folder.exists() {
                std::fs::remove_dir_all(folder)
                    .map_err(|e| cannot(&format!("replace {}", folder.display()), e))?;
            }
            std::fs::rename(&new, folder)
                .map_err(|e| cannot(&format!("put Rust in {}", folder.display()), e))
        });
    let _ = std::fs::remove_dir_all(&work);
    if got.is_err() {
        clear(&new);
    }
    got
}

/// Runs the installer for `folder`.
fn install(
    installer: &Path,
    folder: &Path,
    runner: &dyn Runner,
    told: &mut dyn FnMut(&str),
    stop: &AtomicBool,
) -> Result<(), String> {
    let args = [
        "-y",
        "--no-modify-path",
        "--profile",
        "minimal",
        "--default-host",
        OWN_HOST,
        "--default-toolchain",
        TOOLCHAIN,
        "--target",
        TARGET,
    ];
    let args = args.map(OsString::from);
    let mut vars = own_variables(folder);
    // Another Rust on PATH is no reason not to install this one.
    vars.push(("RUSTUP_INIT_SKIP_PATH_CHECK", "yes".into()));
    let ran = runner
        .run_with(installer, &args, &vars, told, stop)
        .map_err(|e| format!("Rust's installer did not run: {e}"))?;
    if !ran.success {
        let said = String::from_utf8_lossy(&ran.stderr);
        return Err(format!(
            "Rust's installer failed. It said:\n{}",
            said.trim()
        ));
    }
    if !own_program(folder).is_file() {
        return Err("Rust's installer ended well, but cargo is not there".into());
    }
    Ok(())
}

/// Removes a folder in which a program that was just stopped may still have a file open.
fn clear(folder: &Path) {
    for _ in 0..20 {
        if std::fs::remove_dir_all(folder).is_ok() || !folder.exists() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}
