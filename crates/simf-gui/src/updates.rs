//! Whether there is a newer SimF: the project's releases as GitHub tells them, the changes of
//! each, and the download of the Windows installer, checked before it is offered.
//!
//! The network is reached with `curl`, which is part of Windows 10 and 11. It asks for the list
//! of releases and sends nothing else: no version, no name, no circuit. What comes back is not
//! trusted: its size is limited, its text is shown as text, and only addresses of the project's
//! own releases are used.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread::JoinHandle;
use std::time::Duration;

/// A version, `0.1.2`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u32, pub u32, pub u32);

impl Version {
    /// This SimF's.
    pub fn own() -> Self {
        Self::read(env!("CARGO_PKG_VERSION")).expect("the workspace's version is x.y.z")
    }

    /// The version a tag names: `v0.1.2` or `0.1.2`, and nothing else.
    pub fn read(tag: &str) -> Option<Self> {
        let digits = tag.strip_prefix('v').unwrap_or(tag);
        let mut parts = digits.split('.').map(|part| {
            let plain = part.bytes().all(|b| b.is_ascii_digit());
            part.parse().ok().filter(|_| plain)
        });
        let version = Self(parts.next()??, parts.next()??, parts.next()??);
        parts.next().is_none().then_some(version)
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// Where the releases are.
#[derive(Debug, Clone)]
pub struct Source {
    /// The list of releases, in the form of GitHub's API.
    pub list: String,
    /// How the address of a release's file begins.
    pub files: String,
    /// The address of a release's page, before its tag.
    pub pages: String,
    /// The protocols curl may use.
    pub protocols: &'static str,
}

impl Source {
    /// The project's releases on GitHub.
    pub fn github() -> Self {
        Self {
            list: "https://api.github.com/repos/M1STERS/SimF/releases?per_page=30".into(),
            files: "https://github.com/M1STERS/SimF/releases/download/".into(),
            pages: "https://github.com/M1STERS/SimF/releases/tag/".into(),
            protocols: "=https",
        }
    }

    /// See [`fetch`].
    fn host(&self) -> (&str, &str) {
        ("GitHub", self.protocols)
    }

    /// The page of the release of `version`.
    pub fn page(&self, version: Version) -> String {
        format!("{}v{version}", self.pages)
    }
}

/// A Windows installer of a release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installer {
    /// Its address.
    pub url: String,
    /// Its size, in bytes.
    pub size: u64,
    /// Its SHA-256, in hexadecimal.
    pub sha256: String,
}

/// A release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// Its version.
    pub version: Version,
    /// Its notes, as they were written.
    pub notes: String,
    /// Its installer, if it has one that can be checked.
    pub installer: Option<Installer>,
}

/// The most bytes read of the list of releases, of an installer, and the most characters shown
/// of one release's notes.
const LIST: u64 = 4_000_000;
const INSTALLER: u64 = 400_000_000;
const NOTES: usize = 20_000;

/// The releases newer than `own` in GitHub's answer `list`, the newest first. Drafts,
/// pre-releases, and tags that are not a version are passed over.
pub fn newer(list: &[u8], own: Version, source: &Source) -> Result<Vec<Release>, String> {
    let strange = || "the answer is not a list of releases".to_string();
    let list: serde_json::Value = serde_json::from_slice(list).map_err(|_| strange())?;
    let mut found: Vec<Release> = Vec::new();
    for release in list.as_array().ok_or_else(strange)? {
        let is = |key: &str| release[key].as_bool().unwrap_or(false);
        let tag = release["tag_name"].as_str().unwrap_or_default();
        // (The project's tags are `v` and the version: the page's address is made from it.)
        if let Some(version) = Version::read(tag)
            && tag == format!("v{version}")
            && version > own
            && !is("draft")
            && !is("prerelease")
        {
            found.push(Release {
                version,
                notes: release["body"].as_str().unwrap_or_default().to_string(),
                installer: installer(release, tag, source),
            });
        }
    }
    found.sort_by_key(|release| std::cmp::Reverse(release.version));
    Ok(found)
}

/// The one `.msi` of the release `tag`, if it is that release's own file and GitHub says its
/// SHA-256.
fn installer(release: &serde_json::Value, tag: &str, source: &Source) -> Option<Installer> {
    let mut found = (release["assets"].as_array()?.iter()).filter(|asset| {
        let name = asset["name"].as_str().unwrap_or_default();
        name.to_ascii_lowercase().ends_with(".msi")
    });
    let (asset, None) = (found.next()?, found.next()) else {
        return None;
    };
    let url = asset["browser_download_url"].as_str()?;
    let size = asset["size"].as_u64()?;
    let sha256 = asset["digest"].as_str()?.strip_prefix("sha256:")?;
    let whole = sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit());
    // The whole address, and not only how it begins: `..`, also written `%2e%2e`, leads elsewhere.
    let name = asset["name"].as_str()?;
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"._-".contains(&b);
    let ours = name.bytes().all(plain) && url == format!("{}{tag}/{name}", source.files);
    (whole && ours && (1..=INSTALLER).contains(&size)).then(|| Installer {
        url: url.to_string(),
        size,
        sha256: sha256.to_ascii_lowercase(),
    })
}

/// A release's notes as lines to show, and whether each is a heading. They are text of the
/// network's: marks that turn or hide text are left out, and a very long one is cut.
pub fn lines(notes: &str) -> Vec<(bool, String)> {
    let plain = |c: &char| {
        let turns = matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}');
        (*c == '\n' || !c.is_control()) && !turns
    };
    let text: String = notes.chars().filter(plain).take(NOTES).collect();
    let mut lines: Vec<(bool, String)> = text
        .lines()
        .map(|line| {
            let line = line.trim_end();
            let heading = line.trim_start_matches('#');
            if heading.len() < line.len() && heading.starts_with(' ') {
                return (true, heading.trim().to_string());
            }
            let inside = line.trim_start();
            let line = match inside.strip_prefix("- ").or(inside.strip_prefix("* ")) {
                Some(item) => format!("• {item}"),
                None => line.to_string(),
            };
            (false, line.replace("**", "").replace('`', ""))
        })
        .collect();
    if notes.chars().filter(plain).nth(NOTES).is_some() {
        lines.push((false, "…".into()));
    }
    lines
}

/// The `curl` to run: on Windows its own, not one that another program put before it.
fn curl() -> PathBuf {
    let own = std::env::var_os("SystemRoot")
        .filter(|_| cfg!(windows))
        .map(|root| PathBuf::from(root).join("System32/curl.exe"));
    own.unwrap_or_else(|| "curl".into())
}

/// Writes what is at `url` to `file`, at most `limit` bytes, until it is told to stop. `host` is
/// what the messages call the place, and `protocols` those curl may use.
pub(crate) fn fetch(
    (host, protocols): (&str, &str),
    url: &str,
    file: &Path,
    limit: u64,
    stop: &AtomicBool,
) -> Result<(), String> {
    let (Some(folder), Some(name)) = (file.parent(), file.file_name()) else {
        return Err(format!("{} is not a file's path", file.display()));
    };
    let mut command = Command::new(curl());
    // In the folder: a path may have letters that the program cannot take.
    command.current_dir(folder);
    // `-q`, the first: whatever the user's own settings of curl say.
    command
        .args(["-q", "--silent", "--location", "--fail", "--globoff"])
        .args(["--proto", protocols, "--max-redirs", "5"])
        .args(["--connect-timeout", "10", "--speed-limit", "500"])
        .args(["--speed-time", "20", "--max-filesize", &limit.to_string()])
        .arg("--output")
        .arg(name)
        .args(["--url", url])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = simf_mcu::host::background(&mut command, 0)
        .spawn()
        .map_err(|e| format!("curl, which SimF reaches the network with, does not start: {e}"))?;
    let status = loop {
        if stop.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("stopped".into());
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(Duration::from_millis(30)),
            Err(e) => return Err(e.to_string()),
        }
    };
    // (The meanings of curl's exit codes, from its manual.)
    match status.code() {
        Some(0) => Ok(()),
        Some(5..=7) => Err(format!(
            "{host} cannot be reached. Is this computer online?"
        )),
        Some(18 | 52 | 55 | 56) => Err("the connection was lost on the way. Try again.".into()),
        Some(22) => Err(format!("{host} answers with an error. Try again later.")),
        Some(28) => Err(format!("{host} does not answer in time.")),
        Some(35 | 51 | 58 | 59 | 60 | 77 | 83 | 90 | 91) => {
            Err(format!("a safe connection to {host} could not be made"))
        }
        Some(63) => Err("the answer is larger than it should be".into()),
        code => Err(format!(
            "curl stopped with the code {}",
            code.map_or_else(|| "?".into(), |c| c.to_string())
        )),
    }
}

/// How the names of the folders of what is fetched begin.
const FOLDER: &str = "simf-update-";

/// A new empty folder for what is fetched.
pub(crate) fn work_folder() -> Result<PathBuf, String> {
    let base = std::env::temp_dir();
    for k in 0..1000 {
        let folder = base.join(format!("{FOLDER}{}-{k}", std::process::id()));
        match std::fs::create_dir(&folder) {
            Ok(()) => return Ok(folder),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("cannot make {}: {e}", folder.display())),
        }
    }
    Err(format!("no free name for a folder in {}", base.display()))
}

/// The file at `path`, if it is not larger than `limit`.
fn read(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let bytes = std::fs::metadata(path).and_then(|about| {
        if about.len() > limit {
            return Err(std::io::Error::other("it is larger than it should be"));
        }
        std::fs::read(path)
    });
    bytes.map_err(|e| format!("cannot read {}: {e}", path.display()))
}

/// Something done beside the window. Letting go of it stops it, and waits until it has: a closed
/// SimF leaves no curl running and no half of a file.
#[derive(Debug)]
pub struct Work<T> {
    stop: Arc<AtomicBool>,
    done: Receiver<Result<T, String>>,
    thread: Option<JoinHandle<()>>,
}

impl<T: Send + 'static> Work<T> {
    pub(crate) fn start(
        work: impl FnOnce(&AtomicBool) -> Result<T, String> + Send + 'static,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let (tell, done) = channel();
        let told = stop.clone();
        let thread = std::thread::spawn(move || {
            let _ = tell.send(work(&told));
        });
        let thread = Some(thread);
        Self { stop, done, thread }
    }

    /// What came of it, once.
    pub fn result(&self) -> Option<Result<T, String>> {
        match self.done.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("it stopped by itself".into())),
        }
    }
}

impl<T> Drop for Work<T> {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Asks for the releases newer than `own`.
pub fn check(source: &Source, own: Version) -> Work<Vec<Release>> {
    let source = source.clone();
    Work::start(move |stop| {
        let folder = work_folder()?;
        let file = folder.join("releases.json");
        let list =
            fetch(source.host(), &source.list, &file, LIST, stop).and_then(|()| read(&file, LIST));
        let _ = std::fs::remove_dir_all(&folder);
        newer(&list?, own, &source)
    })
}

/// A download of an installer. Its file is deleted with it, but for one that was handed to the
/// installer ([`Download::keep`]).
#[derive(Debug)]
pub struct Download {
    /// The file it is written to.
    pub file: PathBuf,
    /// The size it will have.
    pub size: u64,
    sha256: String,
    keep: bool,
    // (Some until it is dropped.)
    work: Option<Work<()>>,
}

impl Drop for Download {
    fn drop(&mut self) {
        // It has to stop before its file can go.
        self.work = None;
        if !self.keep
            && let Some(folder) = self.file.parent()
        {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
}

/// Whether `file` is the one that was published.
pub(crate) fn whole(file: &Path, size: u64, sha256: &str) -> Result<(), String> {
    let bytes = read(file, size)?;
    if bytes.len() as u64 == size && simf_models::sha256(&bytes) == sha256 {
        return Ok(());
    }
    Err(
        "the file that came is not the one that was published (its size or its SHA-256 is \
         another): it was deleted"
            .into(),
    )
}

/// Deletes the installers that earlier updates left, a day old or more.
pub fn tidy() {
    let day = Duration::from_secs(86_400);
    let Ok(folders) = std::fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    for folder in folders.flatten() {
        let ours = folder.file_name().to_string_lossy().starts_with(FOLDER);
        let age = (folder.metadata().and_then(|about| about.modified()).ok())
            .and_then(|then| then.elapsed().ok());
        if ours && age.is_some_and(|age| age > day) {
            let _ = std::fs::remove_dir_all(folder.path());
        }
    }
}

impl Download {
    /// Begins the download of `release`'s installer.
    pub fn start(source: &Source, release: &Release) -> Result<Self, String> {
        let installer = (release.installer.clone()).ok_or("this release has no installer")?;
        let file = work_folder()?.join(format!("SimF-{}.msi", release.version));
        let (source, to, size) = (source.clone(), file.clone(), installer.size);
        let sha256 = installer.sha256.clone();
        let work = Work::start(move |stop| {
            fetch(source.host(), &installer.url, &to, installer.size, stop)
                .and_then(|()| whole(&to, installer.size, &installer.sha256))
        });
        Ok(Self {
            file,
            size,
            sha256,
            keep: false,
            work: Some(work),
        })
    }

    /// How much of it is here, from 0 to 1.
    pub fn progress(&self) -> f32 {
        let here = std::fs::metadata(&self.file).map_or(0, |about| about.len());
        (here as f64 / self.size as f64).min(1.0) as f32
    }

    /// Once it has ended: whether the file is whole and the one that was published.
    pub fn result(&self) -> Option<Result<(), String>> {
        self.work.as_ref()?.result()
    }

    /// Whether the file still is the one that was published: it may have waited for hours.
    pub fn check(&self) -> Result<(), String> {
        whole(&self.file, self.size, &self.sha256)
    }

    /// Leaves the file where it is: the installer reads it after SimF has closed.
    pub fn keep(&mut self) {
        self.keep = true;
    }
}

/// The file that the Windows installer puts beside the program, and nothing else does.
pub const INSTALLED: &str = "installed.txt";

/// Whether this SimF was put here by its Windows installer, so that a newer one replaces it.
pub fn is_installed() -> bool {
    let beside = |program: PathBuf| program.with_file_name(INSTALLED).is_file();
    cfg!(windows) && std::env::current_exe().is_ok_and(beside)
}

/// Starts the Windows installer `file`.
pub fn install(file: &Path) -> std::io::Result<()> {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:/Windows".into());
    Command::new(PathBuf::from(root).join("System32/msiexec.exe"))
        .arg("/i")
        .arg(file)
        .spawn()
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, more: &str) -> String {
        format!(r#"{{"tag_name": "{tag}", "body": "notes of {tag}"{more}}}"#)
    }

    fn asset(name: &str, url: &str, digest: &str) -> String {
        format!(
            r#"{{"name": "{name}", "size": 5, "digest": "{digest}", "browser_download_url": "{url}"}}"#
        )
    }

    fn found(releases: &[String]) -> Vec<Release> {
        let list = format!("[{}]", releases.join(","));
        newer(list.as_bytes(), Version(0, 1, 9), &Source::github()).unwrap()
    }

    #[test]
    fn a_version_is_three_numbers() {
        assert_eq!(Version::read("v0.1.12"), Some(Version(0, 1, 12)));
        assert_eq!(Version::read("1.2.3"), Some(Version(1, 2, 3)));
        for tag in [
            "",
            "v1.2",
            "1.2.3.4",
            "1.2.x",
            "1.2.3-rc1",
            "vv1.2.3",
            "1.+2.3",
            "1..3",
        ] {
            assert_eq!(Version::read(tag), None, "{tag}");
        }
        assert!(Version(0, 1, 12) > Version(0, 1, 9) && Version(0, 2, 0) > Version(0, 1, 12));
        assert_eq!(Version::own().to_string(), env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn every_newer_release_is_found_the_newest_first() {
        let found = found(&[
            release("v0.1.9", ""),
            release("v0.1.10", ""),
            release("v0.3.0", r#", "prerelease": true"#),
            release("v0.4.0", r#", "draft": true"#),
            release("v0.2.0", ""),
            release("nightly", ""),
            release("0.5.0", ""),
            release("v0.0.99", ""),
        ]);
        let versions: Vec<String> = found.iter().map(|r| r.version.to_string()).collect();
        assert_eq!(versions, ["0.2.0", "0.1.10"]);
        assert_eq!(found[1].notes, "notes of v0.1.10");
    }

    #[test]
    fn an_answer_that_is_no_list_is_an_error() {
        let source = Source::github();
        for list in ["", "<html>", "{\"message\": \"rate limit\"}", "3"] {
            assert!(
                newer(list.as_bytes(), Version(0, 1, 0), &source).is_err(),
                "{list}"
            );
        }
        // What is in it is not relied on.
        let odd = br#"[3, null, {}, {"tag_name": 5}, {"tag_name": "v9.0.0", "assets": 7}]"#;
        let found = newer(odd, Version(0, 1, 0), &source).unwrap();
        assert_eq!((found.len(), &found[0].installer), (1, &None));
    }

    /// Only the project's own file, with the sum to check it by.
    #[test]
    fn an_installer_must_be_the_project_s_and_have_its_sum() {
        let sum = "AB".repeat(32);
        let digest = format!("sha256:{sum}");
        let ours = "https://github.com/M1STERS/SimF/releases/download/v0.2.0/SimF.msi";
        let one = |assets: &[String]| {
            let assets = format!(r#", "assets": [{}]"#, assets.join(","));
            found(&[release("v0.2.0", &assets)]).remove(0).installer
        };
        let good = asset("SimF.msi", ours, &digest);
        let zip = asset("SimF.zip", ours, &digest);
        let installer = one(&[zip, good.clone()]).unwrap();
        assert_eq!(installer.sha256, sum.to_lowercase());
        assert_eq!((installer.url.as_str(), installer.size), (ours, 5));
        for bad in [
            asset("a.msi", "https://github.com/M1STERS/Other/x.msi", &digest),
            asset(
                "a.msi",
                "http://github.com/M1STERS/SimF/releases/download/x.msi",
                &digest,
            ),
            asset(
                "a.msi",
                "https://github.com/M1STERS/SimF/releases/download/../../../x.msi",
                &digest,
            ),
            // Another release's, another name's, and ways up and out of the folder.
            asset("SimF.msi", &ours.replace("v0.2.0", "v0.1.0"), &digest),
            asset("a.msi", ours, &digest),
            asset("SimF.msi", &ours.replace("v0.2.0", "%2e%2e/x"), &digest),
            asset("SimF.msi", &format!("{ours}?x"), &digest),
            asset(
                "../SimF.msi",
                &ours.replace("SimF.msi", "../SimF.msi"),
                &digest,
            ),
            asset(
                "%2e%2e/a.msi",
                &ours.replace("SimF.msi", "%2e%2e/a.msi"),
                &digest,
            ),
            asset("SimF.msi", ours, "sha256:12"),
            asset("SimF.msi", ours, "md5:12"),
            asset("a.exe", ours, &digest),
        ] {
            assert_eq!(one(std::slice::from_ref(&bad)), None, "{bad}");
        }
        assert_eq!(one(&[good.clone(), good]), None, "which of the two?");
    }

    #[test]
    fn notes_are_shown_as_text() {
        let notes = "## Added\r\n\r\n- **Two** `parts`\n  * one\u{202e} more\u{7}\n#no heading";
        let expected = [
            (true, "Added"),
            (false, ""),
            (false, "• Two parts"),
            (false, "• one more"),
            (false, "#no heading"),
        ];
        let lines = lines(notes);
        let lines: Vec<(bool, &str)> = lines.iter().map(|(h, l)| (*h, l.as_str())).collect();
        assert_eq!(lines, expected);
        let long = super::lines(&"a".repeat(NOTES + 1));
        assert_eq!((long[0].1.len(), long[1].1.as_str()), (NOTES, "…"));
    }
}
