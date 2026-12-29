//! Getting what compiles sketches: SimF's own copy of arduino-cli, and the boards' platforms,
//! which arduino-cli downloads from their makers. SimF brings none of it: the user says yes to
//! each.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::TryLockError;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::Value;

use super::{ArduinoCli, CompileError, NOT_FOUND, PROGRAM, Processes, RUNNING, Runner, Settings};

/// What a compile did not find.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Missing {
    /// arduino-cli.
    Cli,
    /// A board's platform, such as `arduino:avr`.
    Platform(String),
}

/// What an error of a compile says is missing, if that is what it says.
pub fn missing(message: &str) -> Option<Missing> {
    if message.contains(NOT_FOUND) {
        return Some(Missing::Cli);
    }
    // arduino-cli's hint, a command, is the same in every language it speaks.
    let (_, platform) = message.split_once("arduino-cli core install ")?;
    let end = platform.find(|c: char| c == '`' || c.is_whitespace());
    let platform = &platform[..end.unwrap_or(platform.len())];
    (platform_of(platform)? == platform).then(|| Missing::Platform(platform.to_string()))
}

/// The platform of the board `fqbn`: `arduino:avr` of `arduino:avr:uno`. None if it names none:
/// it comes from a schematic, and goes to arduino-cli, which must not take it for an option.
pub fn platform_of(fqbn: &str) -> Option<String> {
    let name = |part: &&str| {
        let inside = |c: char| c.is_ascii_alphanumeric() || "_-.".contains(c);
        part.starts_with(|c: char| c.is_ascii_alphanumeric()) && part.chars().all(inside)
    };
    let mut parts = fqbn.trim().split(':');
    let (maker, architecture) = (parts.next().filter(name)?, parts.next().filter(name)?);
    Some(format!("{maker}:{architecture}"))
}

/// The folder of SimF's own copy of arduino-cli: in a portable SimF's folder, else
/// `%LOCALAPPDATA%\SimF\arduino-cli`. None on a system for which SimF gets none.
fn own_folder(var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    if let Some(folder) = crate::host::portable_folder() {
        return Some(folder.join("arduino-cli"));
    }
    let local = var("LOCALAPPDATA").filter(|v| !v.is_empty())?;
    Some(PathBuf::from(local).join("SimF").join("arduino-cli"))
}

/// SimF's own copy of arduino-cli, which may not be there.
pub(super) fn own_program(var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    Some(own_folder(var)?.join(PROGRAM))
}

/// The boards' platforms, by arduino-cli.
#[derive(Debug, Clone)]
pub struct Platforms {
    cli: ArduinoCli,
    runner: Arc<dyn Runner>,
}

impl Platforms {
    /// arduino-cli as `settings` find it: the one that builds.
    pub fn new(settings: &Settings) -> Result<Self, CompileError> {
        let runner = settings.runner.clone();
        Ok(Self {
            cli: settings.cli()?,
            runner: runner.unwrap_or_else(|| Arc::new(Processes)),
        })
    }

    /// Those installed, such as `arduino:avr`.
    pub fn installed(&self, stop: &AtomicBool) -> Result<Vec<String>, CompileError> {
        let ran = self.run(&["core", "list", "--format", "json"], &mut |_| {}, stop)?;
        let unreadable = || CompileError::Unreadable {
            program: self.cli.program.clone(),
            output: String::from_utf8_lossy(&ran).trim().to_string(),
        };
        let answer: Value = serde_json::from_slice(&ran).map_err(|_| unreadable())?;
        // An object with a list; older ones give the list alone, and null for an empty one.
        let list = answer.get("platforms").unwrap_or(&answer);
        Ok((list.as_array().into_iter().flatten())
            .filter_map(|p| p["id"].as_str().map(str::to_string))
            .collect())
    }

    /// Downloads the list of what there is again.
    pub fn update_index(&self, stop: &AtomicBool) -> Result<(), CompileError> {
        self.run(&["core", "update-index"], &mut |_| {}, stop)
            .map(drop)
    }

    /// Installs the newest version of `platform` and its tools, telling `told` each line that
    /// arduino-cli says. It does not run what comes with some to install the boards' USB
    /// drivers: SimF needs none, and Windows would ask for an administrator.
    pub fn install(
        &self,
        platform: &str,
        told: &mut dyn FnMut(&str),
        stop: &AtomicBool,
    ) -> Result<(), CompileError> {
        self.run(
            &["core", "install", "--skip-post-install", platform],
            told,
            stop,
        )
        .map(drop)
    }

    /// Runs arduino-cli once no build runs, until it is told to stop; what it wrote.
    fn run(
        &self,
        args: &[&str],
        told: &mut dyn FnMut(&str),
        stop: &AtomicBool,
    ) -> Result<Vec<u8>, CompileError> {
        let mut args: Vec<OsString> = args.iter().map(OsString::from).collect();
        if let Some(config) = &self.cli.config {
            args.push("--config-file".into());
            args.push(config.clone().into_os_string());
        }
        let _one_at_a_time = loop {
            match RUNNING.try_lock() {
                Ok(lock) => break lock,
                Err(TryLockError::Poisoned(lock)) => break lock.into_inner(),
                Err(TryLockError::WouldBlock) if stop.load(Ordering::Relaxed) => {
                    return Err(CompileError::Refused {
                        said: "stopped".into(),
                    });
                }
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(30)),
            }
        };
        let ran = self.runner.run_told(&self.cli.program, &args, told, stop);
        let ran = ran.map_err(|e| CompileError::Run {
            program: self.cli.program.clone(),
            error: e.to_string(),
        })?;
        if ran.success {
            return Ok(ran.stdout);
        }
        let said = [ran.stderr, ran.stdout]
            .map(|text| String::from_utf8_lossy(&text).trim().to_string())
            .into_iter()
            .find(|text| !text.is_empty());
        Err(CompileError::Refused {
            said: said.unwrap_or_else(|| "arduino-cli failed, and does not say why".into()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_says_what_is_missing() {
        let nowhere = super::super::Lookup::default().find().unwrap_err();
        let said = format!("part X1: the firmware a.ino: {nowhere}");
        assert_eq!(missing(&said), Some(Missing::Cli));
        // As arduino-cli 1.6.1 says it in Spanish, by lines or whole.
        let platform = Some(Missing::Platform("arduino:avr".into()));
        let hint = "Try running `arduino-cli core install arduino:avr`";
        assert_eq!(missing(hint), platform);
        let whole = format!(
            "Error durante la compilación: Platform 'arduino:avr' not found: plataforma no \
             instalada\n{hint}"
        );
        assert_eq!(missing(&whole), platform);
        for other in [
            "blink.ino:3:1: error: 'x' was not declared",
            "`arduino-cli core install `",
            "run arduino-cli core install arduino",
        ] {
            assert_eq!(missing(other), None, "{other}");
        }
    }

    #[test]
    fn a_board_has_its_platform() {
        assert_eq!(
            platform_of("arduino:avr:uno").as_deref(),
            Some("arduino:avr")
        );
        let options = platform_of("esp32:esp32:esp32doit-devkit-v1:CPUFreq=80");
        assert_eq!(options.as_deref(), Some("esp32:esp32"));
        for none in [
            "uno",
            "",
            "a:",
            ":b",
            "--config-file=x:y:z",
            "a:-b:c",
            "a b:c:d",
        ] {
            assert_eq!(platform_of(none), None, "{none}");
        }
    }
}
