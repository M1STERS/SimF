//! Help › Check for updates…, against a small server on this computer in place of GitHub.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use eframe::egui::{OutputCommand, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use simf_gui::SimfApp;
use simf_gui::settings::UpdateChoices;
use simf_gui::updates::{self, Download, Release, Source, Version};
use simf_schematic::{Document, Point};

/// A server that answers each path with its bytes, and 404 for any other. What it was asked, as
/// it came, is in `asked`. It answers nothing while it is `held`, and [`STALLED`] never ends.
struct Server {
    port: u16,
    held: &'static AtomicBool,
    asked: &'static Mutex<Vec<String>>,
}

impl Server {
    fn start(answers: impl FnOnce(u16) -> HashMap<String, Vec<u8>>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let answers = answers(port);
        let asked: &'static Mutex<Vec<String>> = Box::leak(Box::default());
        let held: &'static AtomicBool = Box::leak(Box::default());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut request = Vec::new();
                let mut part = [0; 1024];
                while !request.ends_with(b"\r\n\r\n") {
                    match stream.read(&mut part) {
                        Ok(n) if n > 0 => request.extend(&part[..n]),
                        _ => break,
                    }
                }
                let request = String::from_utf8_lossy(&request).into_owned();
                let path = request.split(' ').nth(1).unwrap_or_default().to_string();
                asked.lock().unwrap().push(request);
                while held.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                let (code, body) = match answers.get(&path) {
                    Some(body) => ("200 OK", body.as_slice()),
                    None => ("404 Not Found", &b"no"[..]),
                };
                let size = if body == STALLED { SIZE } else { body.len() };
                let head = format!(
                    "HTTP/1.1 {code}\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(body);
                if body == STALLED {
                    // Until the other side goes away.
                    let _ = stream.read(&mut part);
                    asked.lock().unwrap().push("gone".into());
                }
            }
        });
        Self { port, held, asked }
    }

    fn source(&self) -> Source {
        let base = format!("http://127.0.0.1:{}", self.port);
        Source {
            list: format!("{base}/list"),
            files: format!("{base}/files/"),
            pages: format!("{base}/tag/"),
            protocols: "=http",
        }
    }
}

/// The beginning of a file that never ends, and the size it is said to have.
const STALLED: &[u8] = &[7; 20_000];
const SIZE: usize = 100_000;

/// What the installer of these tests is, and its SHA-256: NIST's example of FIPS 180-2.
const MSI: &[u8] = b"abc";
const SUM: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

/// A server with the releases 0.1.1 to 0.1.3, the last with an installer that says `sum`.
fn releases(sum: &'static str) -> Server {
    releases_with(sum, MSI, MSI.len())
}

fn releases_with(sum: &'static str, msi: &'static [u8], size: usize) -> Server {
    Server::start(move |port| {
        let list = format!(
            r###"[
            {{"tag_name": "v0.1.3", "body": "## Added\n- A third thing", "assets": [
              {{"name": "SimF.msi", "size": {size}, "digest": "sha256:{sum}",
                "browser_download_url": "http://127.0.0.1:{port}/files/v0.1.3/SimF.msi"}}]}},
            {{"tag_name": "v0.1.2", "body": "- A second thing", "assets": []}},
            {{"tag_name": "v0.1.1", "body": "- A first thing", "assets": []}}]"###
        );
        HashMap::from([
            ("/list".into(), list.into_bytes()),
            ("/files/v0.1.3/SimF.msi".into(), msi.to_vec()),
        ])
    })
}

/// The newest release of `server`.
fn newest(server: &Server) -> Release {
    let work = updates::check(&server.source(), OWN);
    let found = wait(|| work.result());
    found.unwrap().remove(0)
}

fn wait<T>(mut get: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(got) = get() {
            return got;
        }
        assert!(start.elapsed() < Duration::from_secs(30), "never");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// What was installed: the file's name and its bytes.
static INSTALLED: Mutex<Vec<(String, Vec<u8>)>> = Mutex::new(Vec::new());

fn install(file: &Path) -> std::io::Result<()> {
    let name = file.file_name().unwrap().to_string_lossy().into_owned();
    INSTALLED.lock().unwrap().push((name, std::fs::read(file)?));
    Ok(())
}

fn no_install(_: &Path) -> std::io::Result<()> {
    Err(std::io::Error::other("not today"))
}

fn app(source: Source, own: Version, installed: bool) -> SimfApp {
    let mut app = SimfApp::new(Document::default(), Vec::new());
    app.set_updates(source, own, installed, install);
    app
}

fn window(app: SimfApp) -> Harness<'static, SimfApp> {
    let mut h = Harness::builder()
        .with_size(Vec2::new(1200.0, 900.0))
        .build_ui_state(|ui, app: &mut SimfApp| app.show(ui), app);
    h.run_steps(3);
    h
}

fn from_the_help_menu(h: &mut Harness<'_, SimfApp>) {
    for label in ["Help", "Check for updates…"] {
        h.get_by_label(label).click();
        h.run_steps(3);
    }
}

fn until(h: &mut Harness<'_, SimfApp>, words: &str) {
    let start = Instant::now();
    while h.query_by_label_contains(words).is_none() {
        assert!(start.elapsed() < Duration::from_secs(30), "never: {words}");
        std::thread::sleep(Duration::from_millis(10));
        h.step();
    }
    h.run_steps(2);
}

fn press(h: &mut Harness<'_, SimfApp>, label: &str) {
    h.get_by_label(label).click();
    h.run_steps(3);
}

fn settings(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("simf-updates-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("settings.toml")
}

const OWN: Version = Version(0, 1, 1);

/// The changes of every version since this one, and no older; then the installer, checked,
/// started once unsaved work is dealt with. GitHub is told nothing of this SimF.
#[test]
fn an_installed_simf_shows_the_changes_and_updates() {
    let server = releases(SUM);
    let mut app = app(server.source(), OWN, true);
    // With something that is not saved.
    app.document_mut().change("wire", |s| {
        s.add_wire(Point::new(0, 0), Point::new(5, 0));
    });
    let mut h = window(app);
    from_the_help_menu(&mut h);
    until(&mut h, "SimF 0.1.3 is here");
    for words in ["You have SimF 0.1.1", "• A third thing", "• A second thing"] {
        h.get_by_label_contains(words);
    }
    assert!(h.query_by_label_contains("A first thing").is_none());
    press(&mut h, "Update");
    until(&mut h, "SimF 0.1.3 is ready to install");
    assert!(
        INSTALLED.lock().unwrap().is_empty(),
        "not before it is asked"
    );
    press(&mut h, "Close and install");
    // Cancel keeps both the work and the update.
    h.get_by_label_contains("Without saving, they are lost.");
    press(&mut h, "Cancel");
    h.get_by_label_contains("SimF 0.1.3 is ready to install");
    assert!(INSTALLED.lock().unwrap().is_empty());
    press(&mut h, "Close and install");
    press(&mut h, "Don't save");
    let installed = std::mem::take(&mut *INSTALLED.lock().unwrap());
    assert_eq!(installed, [("SimF-0.1.3.msi".to_string(), MSI.to_vec())]);

    let asked = server.asked.lock().unwrap();
    assert_eq!(asked.len(), 2, "{asked:?}");
    for request in asked.iter() {
        assert!(!request.contains("0.1.1"), "{request}");
        let lower = request.to_lowercase();
        assert!(
            !lower.contains("simf/") && !lower.contains("cookie"),
            "{request}"
        );
    }
}

/// A file that is not the published one is not kept, nor offered.
#[test]
fn a_wrong_sum_stops_the_update() {
    let wrong = "00000000000000000000000000000000000000000000000000000000000000ff";
    let server = releases(wrong);
    let mut h = window(app(server.source(), OWN, true));
    from_the_help_menu(&mut h);
    until(&mut h, "SimF 0.1.3 is here");
    press(&mut h, "Update");
    until(&mut h, "SimF 0.1.3 was not installed");
    h.get_by_label_contains("is not the one that was published");
    assert!(h.query_by_label("Close and install").is_none());
}

#[test]
fn an_installer_that_does_not_start_keeps_simf_open() {
    let server = releases(SUM);
    let mut simf = app(server.source(), OWN, true);
    simf.set_updates(server.source(), OWN, true, no_install);
    let mut h = window(simf);
    from_the_help_menu(&mut h);
    until(&mut h, "SimF 0.1.3 is here");
    press(&mut h, "Update");
    until(&mut h, "SimF 0.1.3 is ready to install");
    press(&mut h, "Close and install");
    h.get_by_label_contains("the installer does not start: not today");
}

/// A file that is not wanted any more does not stay: a wrong one, one that is let go of, and one
/// that is let go of on its way, whose curl stops too.
#[test]
fn no_download_is_left_behind() {
    let zeros = "0000000000000000000000000000000000000000000000000000000000000000";
    let gone = |file: &Path| assert!(!file.parent().unwrap().exists(), "{}", file.display());

    let server = releases(zeros);
    let download = Download::start(&server.source(), &newest(&server)).unwrap();
    assert!(wait(|| download.result()).is_err());
    let file = download.file.clone();
    drop(download);
    gone(&file);

    let server = releases(SUM);
    let download = Download::start(&server.source(), &newest(&server)).unwrap();
    wait(|| download.result()).unwrap();
    let file = download.file.clone();
    assert_eq!(std::fs::read(&file).unwrap(), MSI);
    download.check().unwrap();
    // Changed while it waited.
    std::fs::write(&file, b"abd").unwrap();
    assert!(download.check().is_err());
    drop(download);
    gone(&file);

    let server = releases_with(SUM, STALLED, SIZE);
    let download = Download::start(&server.source(), &newest(&server)).unwrap();
    wait(|| (download.progress() > 0.0).then_some(()));
    let start = Instant::now();
    let file = download.file.clone();
    drop(download);
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "it waits for curl"
    );
    gone(&file);
    wait(|| (server.asked.lock().unwrap().last()? == "gone").then_some(()));
}

/// A version that SimF finds by itself waits for a live run to end, and for another window to
/// close.
#[test]
fn what_it_finds_by_itself_waits_for_the_user() {
    let server = releases(SUM);
    let circuit = "format = 1\n[[part]]\nname = \"V1\"\nelement = \"V\"\nat = [0, 0]\nvalue = \"5\"\n\
                   [[part]]\nname = \"R1\"\nelement = \"R\"\nat = [0, 0]\nvalue = \"1k\"\n\
                   [[ground]]\nat = [0, 4]\n";
    type Do = fn(&mut Harness<'_, SimfApp>);
    let cases: [(&str, Do, Do); 2] = [
        ("run", |h| press(h, "Play"), |h| press(h, "Stop")),
        (
            "dialog",
            |h| {
                press(h, "File");
                // (The property pane has a button with these words too.)
                h.get_all_by_label("Circuit properties…")
                    .last()
                    .unwrap()
                    .click();
                h.run_steps(3);
            },
            |h| h.key_press(eframe::egui::Key::Escape),
        ),
    ];
    for (name, begin, end) in cases {
        server.held.store(true, Ordering::Relaxed);
        let path = settings(name);
        let choices = UpdateChoices {
            check: Some(true),
            ..UpdateChoices::default()
        };
        choices.save(&path).unwrap();
        let document = Document::new(simf_schematic::Schematic::parse(circuit).unwrap());
        let mut simf = SimfApp::new(document, Vec::new());
        simf.set_updates(server.source(), OWN, true, install);
        simf.use_update_settings(path.clone());
        let mut h = window(simf);
        begin(&mut h);
        server.held.store(false, Ordering::Relaxed);
        wait(|| {
            h.step();
            UpdateChoices::load(&path).last
        });
        h.run_steps(5);
        assert!(h.query_by_label_contains("is here").is_none(), "{name}");
        end(&mut h);
        until(&mut h, "SimF 0.1.3 is here");
        // It stays, now that it is open.
        h.run_steps(3);
        press(&mut h, "Keep my version");
        assert!(h.query_by_label_contains("is here").is_none(), "{name}");
    }
}

/// The portable one, and one built from source, open the release's page.
#[test]
fn a_simf_that_was_not_installed_opens_the_page() {
    let server = releases(SUM);
    let mut h = window(app(server.source(), OWN, false));
    from_the_help_menu(&mut h);
    until(&mut h, "SimF 0.1.3 is here");
    assert!(h.query_by_label("Update").is_none());
    h.get_by_label("Open its page").click();
    let mut opened = Vec::new();
    for _ in 0..3 {
        h.step();
        for command in &h.output().platform_output.commands {
            if let OutputCommand::OpenUrl(open) = command {
                opened.push(open.url.clone());
            }
        }
    }
    assert_eq!(
        opened,
        [format!("http://127.0.0.1:{}/tag/v0.1.3", server.port)]
    );
    assert!(h.query_by_label_contains("SimF 0.1.3 is here").is_none());
}

#[test]
fn the_same_or_a_newer_simf_is_up_to_date() {
    let server = releases(SUM);
    for own in [Version(0, 1, 3), Version(0, 2, 0)] {
        let mut h = window(app(server.source(), own, true));
        from_the_help_menu(&mut h);
        until(&mut h, "SimF is up to date");
        press(&mut h, "Close");
        assert!(h.query_by_label_contains("SimF is up to date").is_none());
    }
}

#[test]
fn what_goes_wrong_is_said() {
    // An answer that is not a list; none at all; nobody there.
    let odd = Server::start(|_| HashMap::from([("/list".into(), b"<html>".to_vec())]));
    let empty = Server::start(|_| HashMap::new());
    let mut nobody = empty.source();
    let free = TcpListener::bind("127.0.0.1:0").unwrap();
    nobody.list = format!("http://{}/list", free.local_addr().unwrap());
    drop(free);
    for (source, words) in [
        (odd.source(), "not a list of releases"),
        (empty.source(), "answers with an error"),
        (nobody, "cannot be reached"),
    ] {
        let mut h = window(app(source, OWN, true));
        from_the_help_menu(&mut h);
        until(&mut h, "SimF could not look for updates");
        h.get_by_label_contains(words);
        h.get_by_label("Try again");
    }
}

/// By itself SimF looks only after a yes, once a day, and says nothing of a version that is
/// skipped, nor when it cannot reach the network.
#[test]
fn it_looks_by_itself_only_when_told() {
    let server = releases(SUM);
    let asked = || server.asked.lock().unwrap().len();
    let path = settings("daily");
    let open = |path: &Path| {
        let mut app = app(server.source(), OWN, true);
        app.use_update_settings(path.to_path_buf());
        app.show_start_page();
        window(app)
    };
    // Not asked yet: a question on the start page, and no look.
    let mut h = open(&path);
    std::thread::sleep(Duration::from_millis(300));
    h.run_steps(3);
    assert_eq!(asked(), 0);
    press(&mut h, "Yes, look");
    assert!(h.query_by_label("Yes, look").is_none());
    until(&mut h, "SimF 0.1.3 is here");
    press(&mut h, "Keep my version");
    let kept = UpdateChoices::load(&path);
    assert_eq!((kept.check, &kept.skipped), (Some(true), &None));
    let day = kept.last.unwrap();

    // The same day again: no look. The next day: one, and Skip.
    drop(open(&path));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(asked(), 1);
    let yesterday = |path: &Path| {
        let kept = UpdateChoices::load(path);
        let last = Some(day - 1);
        UpdateChoices { last, ..kept }.save(path).unwrap();
    };
    yesterday(&path);
    let mut h = open(&path);
    until(&mut h, "SimF 0.1.3 is here");
    press(&mut h, "Skip this version");
    assert_eq!(UpdateChoices::load(&path).skipped.as_deref(), Some("0.1.3"));

    // Skipped: looked for, and not said.
    yesterday(&path);
    let mut h = open(&path);
    let start = Instant::now();
    while UpdateChoices::load(&path).last == Some(day - 1) {
        assert!(start.elapsed() < Duration::from_secs(30), "no look");
        std::thread::sleep(Duration::from_millis(10));
        h.step();
    }
    h.run_steps(3);
    assert_eq!(asked(), 3);
    assert!(h.query_by_label_contains("is here").is_none());
    // But a click says it.
    from_the_help_menu(&mut h);
    until(&mut h, "SimF 0.1.3 is here");

    // No, and no look.
    UpdateChoices {
        check: Some(false),
        ..UpdateChoices::default()
    }
    .save(&path)
    .unwrap();
    let before = asked();
    let mut h = open(&path);
    std::thread::sleep(Duration::from_millis(300));
    h.run_steps(3);
    assert_eq!(asked(), before);
    assert!(h.query_by_label("Yes, look").is_none());
}
