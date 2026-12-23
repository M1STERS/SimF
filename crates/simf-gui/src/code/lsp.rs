//! A language server (`clangd`, `rust-analyzer`): a program that reads the code and says
//! what may come next at the cursor, and what a name is. It speaks the Language Server
//! Protocol, JSON messages over its input and output.
//!
//! The window never waits for it: threads read and write, and [`Server::poll`] gives what
//! has come. An answer about a text that has changed since is dropped. A server that ends
//! is started once more, then left off.

use std::collections::HashMap;
use std::fmt;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::complete;

/// How long a server may take to answer that it started.
const START: Duration = Duration::from_secs(30);

/// The number of the next question, to any server: no two have the same.
static NEXT: AtomicU64 = AtomicU64::new(1);

/// The two ends of a server, and its process if it is one.
pub struct Link {
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    pub child: Option<Child>,
}

impl Link {
    /// Starts `command` and takes its input and output; what it logs is dropped. On
    /// Windows it gives way to what else runs: reading the code at each letter typed must
    /// not slow a live run.
    pub fn start(mut command: Command) -> io::Result<Self> {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x4000;
            command.creation_flags(BELOW_NORMAL_PRIORITY_CLASS);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let (Some(reader), Some(writer)) = (child.stdout.take(), child.stdin.take()) else {
            return Err(io::Error::other("no pipes"));
        };
        Ok(Self {
            reader: Box::new(reader),
            writer: Box::new(writer),
            child: Some(child),
        })
    }
}

/// What tells that a server has read a file, and answers about it in earnest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reads {
    /// Its first report on that file: before, clangd offers the words of the text only.
    AFile,
    /// That it has nothing more to do, for the whole project (rust-analyzer).
    TheProject,
}

impl fmt::Debug for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Link").field(&self.child).finish()
    }
}

/// How a server is started.
#[derive(Clone)]
pub struct Setup {
    /// Its name, for messages.
    pub name: String,
    pub start: Arc<dyn Fn() -> io::Result<Link> + Send + Sync>,
    /// The project's folder, as a URI; `None` for files on their own.
    pub root: Option<String>,
    /// Its own settings.
    pub options: Value,
    pub reads: Reads,
}

impl fmt::Debug for Setup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Setup").field(&self.name).finish()
    }
}

/// Where a server is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// Started, not yet of use.
    Starting,
    Ready,
    /// It is not there any more, and why.
    Off(String),
}

/// A line and a place in it as the protocol counts them: from 0, in UTF-16 units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    pub line: usize,
    pub character: usize,
}

impl Position {
    /// That of the byte `at` of `text`.
    pub fn of(text: &str, at: usize) -> Self {
        let before = &text[..at];
        let start = before.rfind('\n').map_or(0, |n| n + 1);
        Self {
            line: before.bytes().filter(|&b| b == b'\n').count(),
            character: before[start..].encode_utf16().count(),
        }
    }

    fn json(self) -> Value {
        json!({"line": self.line, "character": self.character})
    }
}

/// The URI of the file `path`, which is absolute.
pub fn uri(path: &Path) -> String {
    let path = path.to_string_lossy().replace('\\', "/");
    // As Windows gives a path resolved: `\\?\C:\…`.
    let path = path.strip_prefix("//?/").unwrap_or(&path);
    let mut uri = String::from(if path.starts_with('/') {
        "file://"
    } else {
        "file:///"
    });
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~:".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

/// `uri` in one spelling: servers write a drive's letter and `:` in their own way.
fn plain(uri: &str) -> String {
    let bytes = uri.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut k = 0;
    while k < bytes.len() {
        let coded = uri.get(k + 1..k + 3).filter(|_| bytes[k] == b'%');
        if let Some(byte) = coded.and_then(|c| u8::from_str_radix(c, 16).ok()) {
            out.push(byte);
            k += 3;
        } else {
            out.push(bytes[k]);
            k += 1;
        }
    }
    let out = String::from_utf8_lossy(&out).into_owned();
    if cfg!(windows) {
        out.to_lowercase()
    } else {
        out
    }
}

/// One thing that may come next.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Item {
    /// How it is shown: `print(int)`.
    pub label: String,
    /// The name it writes: `print`.
    pub insert: String,
    /// The brackets it writes after the name, empty: `()`.
    pub call: String,
    /// How much of those is after the cursor then.
    pub inside: usize,
    /// Its type, or what it gives.
    pub detail: String,
    /// Its place among the others, as text.
    pub sort: String,
    /// How much of the text after the cursor it takes the place of, in UTF-16 units.
    pub after: usize,
}

/// What a question is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Completion,
    Hover,
}

/// What a server said to the question `id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Items {
        id: u64,
        items: Vec<Item>,
    },
    /// What a name is; empty if it does not know.
    Hover {
        id: u64,
        said: String,
    },
}

/// The last question of a kind.
#[derive(Debug, Clone)]
struct Asked {
    id: u64,
    uri: String,
    version: u64,
    at: Position,
    /// Not until the server has read the file.
    sent: bool,
}

#[derive(Debug)]
struct Doc {
    uri: String,
    language: &'static str,
    text: String,
    version: u64,
    read: bool,
}

/// What the reading thread says.
enum Came {
    Message(Value),
    End,
}

struct Connection {
    send: Sender<Vec<u8>>,
    receive: Receiver<Came>,
    child: Option<Child>,
}

/// A server, and what it was told.
pub struct Server {
    setup: Setup,
    wake: Arc<dyn Fn() + Send + Sync>,
    connection: Option<Connection>,
    state: State,
    since: Instant,
    /// Whether it said that it started.
    answered: bool,
    again: bool,
    docs: Vec<Doc>,
    settings: Option<Value>,
    asked: HashMap<Kind, Asked>,
}

impl fmt::Debug for Server {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Server")
            .field("name", &self.setup.name)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

/// Reads one message; `None` at the end, or at something that is none.
fn read(from: &mut impl BufRead) -> Option<Value> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if from.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse::<u64>().ok();
        }
    }
    let mut body = Vec::new();
    let length = length?;
    from.take(length).read_to_end(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

fn framed(message: &Value) -> Vec<u8> {
    let body = message.to_string();
    format!("Content-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
}

impl Connection {
    fn new(link: Link, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        let Link {
            reader,
            mut writer,
            child,
        } = link;
        let (send, to_write) = channel::<Vec<u8>>();
        std::thread::spawn(move || {
            for bytes in to_write {
                if writer
                    .write_all(&bytes)
                    .and_then(|()| writer.flush())
                    .is_err()
                {
                    return;
                }
            }
        });
        let (came, receive) = channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(reader);
            while let Some(message) = read(&mut reader) {
                if came.send(Came::Message(message)).is_err() {
                    return;
                }
                wake();
            }
            let _ = came.send(Came::End);
            wake();
        });
        Self {
            send,
            receive,
            child,
        }
    }

    fn send(&self, message: &Value) {
        // Its end is told by the reading side.
        let _ = self.send.send(framed(message));
    }
}

impl Drop for Connection {
    /// Asks the server to end; one that does not is ended. Its input closes too, which
    /// ends it even if SimF is gone by then.
    fn drop(&mut self) {
        self.send(&json!({"jsonrpc": "2.0", "id": 0, "method": "shutdown"}));
        self.send(&json!({"jsonrpc": "2.0", "method": "exit"}));
        if let Some(mut child) = self.child.take() {
            std::thread::spawn(move || {
                for _ in 0..20 {
                    if matches!(child.try_wait(), Ok(Some(_))) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                let _ = child.kill();
                let _ = child.wait();
            });
        }
    }
}

impl Server {
    /// Starts a server; `wake` is called when it said something.
    pub fn new(setup: Setup, now: Instant, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        let mut server = Self {
            setup,
            wake,
            connection: None,
            state: State::Starting,
            since: now,
            answered: false,
            again: false,
            docs: Vec::new(),
            settings: None,
            asked: HashMap::new(),
        };
        server.connect(now);
        server
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    fn connect(&mut self, now: Instant) {
        self.since = now;
        self.answered = false;
        match (self.setup.start)() {
            Err(e) => {
                self.connection = None;
                self.state = State::Off(format!("{} does not start: {e}", self.setup.name));
            }
            Ok(link) => {
                self.state = State::Starting;
                self.connection = Some(Connection::new(link, self.wake.clone()));
                let root = &self.setup.root;
                let folders = root.iter().map(|r| json!({"uri": r, "name": "project"}));
                let folders: Vec<Value> = folders.collect();
                self.send(json!({"id": 0, "method": "initialize", "params": {
                    "processId": std::process::id(),
                    "clientInfo": {"name": "SimF"},
                    "rootUri": root,
                    "workspaceFolders": folders,
                    "initializationOptions": self.setup.options,
                    "capabilities": {
                        "general": {"positionEncodings": ["utf-16"]},
                        "textDocument": {
                            "synchronization": {},
                            "completion": {"completionItem": {"snippetSupport": true}},
                            "hover": {"contentFormat": ["plaintext"]},
                            "publishDiagnostics": {},
                        },
                        "experimental": {"serverStatusNotification": true},
                    },
                }}));
            }
        }
    }

    fn send(&self, mut message: Value) {
        message["jsonrpc"] = "2.0".into();
        if let Some(connection) = &self.connection {
            connection.send(&message);
        }
    }

    fn notify(&self, method: &str, params: &Value) {
        self.send(json!({"method": method, "params": params}));
    }

    /// Gives it settings, now and if it is started again.
    pub fn set(&mut self, settings: Value) {
        if self.settings.as_ref() == Some(&settings) {
            return;
        }
        if self.answered {
            self.notify(
                "workspace/didChangeConfiguration",
                &json!({"settings": settings}),
            );
        }
        self.settings = Some(settings);
    }

    /// The text of the file `uri` is `text` now.
    pub fn show(&mut self, uri: &str, language: &'static str, text: &str) {
        let known = self.docs.iter().position(|d| d.uri == uri);
        if let Some(k) = known {
            let doc = &mut self.docs[k];
            if doc.text == text {
                return;
            }
            doc.text = text.to_string();
            doc.version += 1;
            if self.answered {
                let doc = &self.docs[k];
                self.notify(
                    "textDocument/didChange",
                    &json!({
                        "textDocument": {"uri": uri, "version": doc.version},
                        "contentChanges": [{"text": text}],
                    }),
                );
            }
            return;
        }
        self.docs.push(Doc {
            uri: uri.to_string(),
            language,
            text: text.to_string(),
            version: 1,
            read: false,
        });
        if self.answered {
            self.open(self.docs.len() - 1);
        }
    }

    /// Closes the files that are not `wanted`: what the disk has of them counts again.
    pub fn keep(&mut self, wanted: impl Fn(&str) -> bool) {
        let mut closed = Vec::new();
        self.docs.retain(|doc| {
            let keep = wanted(&doc.uri);
            if !keep {
                closed.push(doc.uri.clone());
            }
            keep
        });
        for uri in closed.iter().filter(|_| self.answered) {
            self.notify(
                "textDocument/didClose",
                &json!({"textDocument": {"uri": uri}}),
            );
        }
    }

    fn open(&self, k: usize) {
        let doc = &self.docs[k];
        self.notify(
            "textDocument/didOpen",
            &json!({"textDocument": {
                "uri": doc.uri,
                "languageId": doc.language,
                "version": doc.version,
                "text": doc.text,
            }}),
        );
    }

    /// Asks about the place `at` of the file `uri`, as last shown: the answer has the
    /// number given. The question of the same kind before it is dropped.
    pub fn ask(&mut self, kind: Kind, uri: &str, at: Position) -> u64 {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        self.forget(kind);
        let version = self.docs.iter().find(|d| d.uri == uri);
        let asked = Asked {
            id,
            uri: uri.to_string(),
            version: version.map_or(0, |d| d.version),
            at,
            sent: false,
        };
        self.asked.insert(kind, asked);
        self.send_asked();
        id
    }

    /// Drops the question of the kind `kind`.
    pub fn forget(&mut self, kind: Kind) {
        if let Some(old) = self.asked.remove(&kind)
            && old.sent
        {
            self.notify("$/cancelRequest", &json!({"id": old.id}));
        }
    }

    /// Whether the question `id` has no answer yet.
    #[cfg(test)]
    fn waits_for(&self, id: u64) -> bool {
        self.asked.values().any(|a| a.id == id)
    }

    /// Sends the questions about files the server has read.
    fn send_asked(&mut self) {
        let mut messages = Vec::new();
        for (kind, asked) in &mut self.asked {
            let read = match self.setup.reads {
                Reads::TheProject => self.state == State::Ready,
                Reads::AFile => self.docs.iter().any(|d| d.uri == asked.uri && d.read),
            };
            if self.answered && read && !asked.sent {
                asked.sent = true;
                let method = match kind {
                    Kind::Completion => "textDocument/completion",
                    Kind::Hover => "textDocument/hover",
                };
                messages.push(json!({"id": asked.id, "method": method, "params": {
                    "textDocument": {"uri": asked.uri},
                    "position": asked.at.json(),
                }}));
            }
        }
        for message in messages {
            self.send(message);
        }
    }

    /// What has come since the last call.
    pub fn poll(&mut self, now: Instant) -> Vec<Answer> {
        let mut answers = Vec::new();
        while let Some(connection) = &self.connection {
            match connection.receive.try_recv() {
                Ok(Came::Message(message)) => answers.extend(self.take(&message)),
                Err(TryRecvError::Empty) => break,
                Ok(Came::End) | Err(TryRecvError::Disconnected) => self.ended(now),
            }
        }
        if self.connection.is_some() && !self.answered && now > self.since + START {
            self.off(format!("{} does not answer", self.setup.name));
        }
        answers
    }

    fn off(&mut self, why: String) {
        self.connection = None;
        self.asked.clear();
        self.state = State::Off(why);
    }

    fn ended(&mut self, now: Instant) {
        if self.again {
            self.off(format!("{} stopped twice", self.setup.name));
            return;
        }
        self.again = true;
        for doc in &mut self.docs {
            doc.read = false;
        }
        for asked in self.asked.values_mut() {
            asked.sent = false;
        }
        self.connect(now);
    }

    fn take(&mut self, message: &Value) -> Option<Answer> {
        let method = message["method"].as_str();
        let params = &message["params"];
        match (method, message.get("id")) {
            // It asks: whatever it is, SimF has nothing to say.
            (Some(method), Some(id)) => {
                let result = match method {
                    "workspace/configuration" => {
                        let items = params["items"].as_array().map_or(0, Vec::len);
                        json!(vec![Value::Null; items])
                    }
                    _ => Value::Null,
                };
                self.send(json!({"id": id, "result": result}));
                None
            }
            (Some("textDocument/publishDiagnostics"), None) => {
                let about = plain(params["uri"].as_str()?);
                let doc = self.docs.iter_mut().find(|d| plain(&d.uri) == about)?;
                doc.read = true;
                self.send_asked();
                None
            }
            (Some("experimental/serverStatus"), None) => {
                if self.setup.reads == Reads::TheProject && params["quiescent"] == true {
                    self.state = State::Ready;
                    self.send_asked();
                }
                None
            }
            (Some(_), None) => None,
            (None, Some(id)) if *id == 0 => {
                self.started();
                None
            }
            (None, _) => self.answer(message),
        }
    }

    /// It said that it started: it is told what there is.
    fn started(&mut self) {
        self.answered = true;
        if self.setup.reads == Reads::AFile {
            self.state = State::Ready;
        }
        self.notify("initialized", &json!({}));
        if let Some(settings) = &self.settings {
            self.notify(
                "workspace/didChangeConfiguration",
                &json!({"settings": settings}),
            );
        }
        for k in 0..self.docs.len() {
            self.open(k);
        }
    }

    fn answer(&mut self, message: &Value) -> Option<Answer> {
        let id = message["id"].as_u64()?;
        let (&kind, asked) = self.asked.iter().find(|(_, a)| a.id == id)?;
        let doc = self.docs.iter().find(|d| d.uri == asked.uri);
        let doc = doc.filter(|d| d.version == asked.version);
        let at = asked.at;
        let name = doc.map(|d| name_start(&d.text, at));
        self.asked.remove(&kind);
        let name = name?;
        let result = &message["result"];
        Some(match kind {
            Kind::Completion => Answer::Items {
                id,
                items: items(result, name, at),
            },
            Kind::Hover => Answer::Hover {
                id,
                said: said(&result["contents"]).trim().to_string(),
            },
        })
    }
}

/// Where the name that ends at `at` starts in `text`.
fn name_start(text: &str, at: Position) -> Position {
    let line = text.split('\n').nth(at.line).unwrap_or_default();
    let mut units = 0;
    let before = line.char_indices().find(|(_, c)| {
        let here = units >= at.character;
        units += c.len_utf16();
        here
    });
    let before = before.map_or(line.len(), |(k, _)| k);
    let name = &line[complete::typed(line, before)];
    Position {
        character: at.character.saturating_sub(name.encode_utf16().count()),
        ..at
    }
}

/// The items of an answer about `at`, those that SimF can write: they take the place of
/// the name from `name` on, and change nothing elsewhere.
fn items(result: &Value, name: Position, at: Position) -> Vec<Item> {
    let list = result.as_array().or_else(|| result["items"].as_array());
    let text = |v: &Value| v.as_str().unwrap_or("").trim().to_string();
    // After the cursor, if it is an edit that SimF makes; none given is one.
    let after = |i: &Value| {
        let more = i["additionalTextEdits"].as_array();
        if more.is_some_and(|m| !m.is_empty()) {
            return None;
        }
        let Some(range) = i["textEdit"].get("range") else {
            return Some(0);
        };
        let end = &range["end"];
        if range["start"] != name.json() || end["line"] != at.line {
            return None;
        }
        (end["character"].as_u64()? as usize).checked_sub(at.character)
    };
    list.into_iter()
        .flatten()
        .filter(|i| i["kind"] != SNIPPET)
        .filter_map(|i| Some((i, after(i)?)))
        .map(|(i, after)| {
            let label = text(&i["label"]);
            let insert = [&i["textEdit"]["newText"], &i["insertText"], &i["label"]];
            let insert = insert.into_iter().find_map(Value::as_str);
            let insert = insert.unwrap_or("").trim();
            let (insert, call, inside) = if i["insertTextFormat"] == 2 {
                call(insert)
            } else {
                (insert, String::new(), 0)
            };
            let sort = i["sortText"].as_str().unwrap_or(&label).to_string();
            Item {
                insert: insert.to_string(),
                call,
                inside,
                detail: text(&i["detail"]),
                sort,
                label,
                after,
            }
        })
        .collect()
}

/// The kind of an item that is a pattern to fill in: `for (…) {…}`.
const SNIPPET: u32 = 15;

/// What the snippet `text` (`conv<$1>($0)`) writes: a name, the brackets after it with
/// nothing in them, and how much of those is after the cursor, which goes into the first
/// that has a place for it. Of what is no call, its first word; of a function, a type or
/// a constant that a trait wants, all before the first place.
fn call(text: &str) -> (&str, String, usize) {
    let end = text.find(['$', '\n']).unwrap_or(text.len());
    if ["fn ", "type ", "const "]
        .iter()
        .any(|w| text.starts_with(w))
    {
        return (text[..end].trim_end(), String::new(), 0);
    }
    let opens = |c: char| "([<{$".contains(c) || c.is_whitespace();
    let (name, mut rest) = text.split_at(text.find(opens).unwrap_or(text.len()));
    let (mut brackets, mut cursor) = (String::new(), None);
    while let Some((open, close)) = rest.chars().next().and_then(|c| {
        [('(', ')'), ('[', ']'), ('<', '>')]
            .into_iter()
            .find(|b| b.0 == c)
    }) {
        let mut depth = 0;
        let end = rest.char_indices().find(|&(_, c)| {
            depth += i32::from(c == open) - i32::from(c == close);
            depth == 0
        });
        let Some((end, _)) = end else {
            break;
        };
        brackets.push(open);
        if end > 1 {
            cursor.get_or_insert(brackets.len());
        }
        brackets.push(close);
        rest = &rest[end + 1..];
    }
    let inside = cursor.map_or(0, |at| brackets.len() - at);
    (name, brackets, inside)
}

/// The text of a hover's contents, in each form the protocol has.
fn said(contents: &Value) -> String {
    match contents {
        Value::String(text) => text.clone(),
        Value::Array(parts) => {
            let parts: Vec<String> = parts.iter().map(said).collect();
            parts.join("\n\n")
        }
        _ => contents["value"].as_str().unwrap_or("").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::io::pipe;
    use std::path::PathBuf;
    use std::sync::Mutex;

    use super::*;

    /// A server of the test's own: what it was told, and what it says back.
    #[derive(Clone, Default)]
    struct Stand {
        heard: Arc<Mutex<Vec<Value>>>,
        /// The write end of each start, the last one last.
        says: Arc<Mutex<Vec<io::PipeWriter>>>,
        /// Whether it says that it started.
        mute: bool,
    }

    impl Stand {
        fn setup(&self, reads: Reads) -> Setup {
            let stand = self.clone();
            Setup {
                name: "stand".into(),
                start: Arc::new(move || Ok(stand.link())),
                root: None,
                options: Value::Null,
                reads,
            }
        }

        fn link(&self) -> Link {
            let (theirs, to_them) = pipe().unwrap();
            let (from_them, says) = pipe().unwrap();
            self.says.lock().unwrap().push(says);
            let stand = self.clone();
            std::thread::spawn(move || {
                let mut from = BufReader::new(theirs);
                while let Some(message) = read(&mut from) {
                    if message["method"] == "initialize" && !stand.mute {
                        stand.say(&json!({"id": message["id"], "result": {}}));
                    }
                    stand.heard.lock().unwrap().push(message);
                }
            });
            Link {
                reader: Box::new(from_them),
                writer: Box::new(to_them),
                child: None,
            }
        }

        fn raw(&self, bytes: &[u8]) {
            let mut says = self.says.lock().unwrap();
            let says = says.last_mut().unwrap();
            says.write_all(bytes).unwrap();
            says.flush().unwrap();
        }

        fn say(&self, message: &Value) {
            self.raw(&framed(message));
        }

        fn end(&self) {
            self.says.lock().unwrap().pop();
        }

        /// The messages of the method `method`, once there are `count`.
        fn heard(&self, method: &str, count: usize) -> Vec<Value> {
            let start = Instant::now();
            loop {
                let heard = self.heard.lock().unwrap().clone();
                let of: Vec<Value> = heard
                    .into_iter()
                    .filter(|m| m["method"] == method)
                    .collect();
                if of.len() >= count {
                    return of;
                }
                assert!(start.elapsed() < Duration::from_secs(5), "never {method}");
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    fn server(stand: &Stand, reads: Reads) -> Server {
        Server::new(stand.setup(reads), Instant::now(), Arc::new(|| {}))
    }

    /// Polls until `ok`, and gives what was answered.
    fn until(server: &mut Server, ok: impl Fn(&Server, &[Answer]) -> bool) -> Vec<Answer> {
        let start = Instant::now();
        let mut answers = Vec::new();
        while !ok(server, &answers) {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "never: {answers:?}"
            );
            answers.extend(server.poll(Instant::now()));
            std::thread::sleep(Duration::from_millis(1));
        }
        answers
    }

    fn report(uri: &str) -> Value {
        json!({"method": "textDocument/publishDiagnostics", "params": {"uri": uri}})
    }

    const AT: Position = Position {
        line: 0,
        character: 1,
    };

    #[test]
    fn a_place_is_counted_as_the_protocol_does() {
        let text = "a\n\u{e9}\u{1F600}x\n";
        let of = |at| {
            let p = Position::of(text, at);
            (p.line, p.character)
        };
        assert_eq!(of(0), (0, 0));
        assert_eq!(of(2), (1, 0));
        // One letter of two bytes and one unit; one of four bytes and two units.
        assert_eq!(of(4), (1, 1));
        assert_eq!(of(8), (1, 3));
        assert_eq!(of(text.len()), (2, 0));
    }

    #[test]
    fn only_what_takes_the_place_of_the_name_typed_is_offered() {
        let stand = Stand::default();
        let mut server = server(&stand, Reads::AFile);
        let text = "x\r\n\u{e9}\u{1F600} <my-li>\r\n";
        server.show("file:///a", "cpp", text);
        until(&mut server, |s, _| *s.state() == State::Ready);
        stand.say(&report("file:///a"));
        // After `my-li`, whose name to SimF is `li`: units 8 to 10.
        let at = Position {
            line: 1,
            character: 10,
        };
        let id = server.ask(Kind::Completion, "file:///a", at);
        until(&mut server, |s, _| s.docs[0].read);
        stand.heard("textDocument/completion", 1);
        let item = |new: &str, line: usize, start: usize, end: usize| {
            json!({"label": new, "textEdit": {"newText": new, "range": {
                "start": {"line": line, "character": start},
                "end": {"line": 1, "character": end}}}})
        };
        let mut more = item("&led", 1, 8, 10);
        more["additionalTextEdits"] = json!([{"newText": "&"}]);
        stand.say(&json!({"id": id, "result": [
            item("my-lib.h>", 1, 5, 10),
            item("lib", 1, 8, 10),
            item("line", 0, 8, 10),
            item("lib>", 1, 8, 11),
            more,
            {"label": "list", "additionalTextEdits": []},
        ]}));
        let answers = until(&mut server, |_, a| !a.is_empty());
        let Answer::Items { items, .. } = &answers[0] else {
            panic!("{answers:?}");
        };
        let of = |i: &Item| (i.insert.clone(), i.after);
        let items: Vec<_> = items.iter().map(of).collect();
        let expected = [("lib", 0), ("lib>", 1), ("list", 0)];
        assert_eq!(
            items,
            expected.map(|(name, after)| (name.to_string(), after))
        );
    }

    #[test]
    fn what_a_snippet_writes() {
        let of = |kind: u32, text: &str| {
            let item = json!({"label": "x", "kind": kind, "insertText": text,
                "insertTextFormat": 2});
            let at = Position {
                line: 0,
                character: 0,
            };
            let items = items(&json!([item]), at, at);
            let item = items.into_iter().next()?;
            Some((item.insert, item.call, item.inside))
        };
        // As clangd 14 and rust-analyzer give them.
        for (text, insert, call, inside) in [
            ("available()", "available", "()", 0),
            ("toggle()$0", "toggle", "()", 0),
            ("println($0)", "println", "()", 1),
            ("write(${1:int a}, ${2:int b})", "write", "()", 1),
            ("Some(${1:()})$0", "Some", "()", 1),
            ("println!($0)", "println!", "()", 1),
            ("vec![$0]", "vec!", "[]", 1),
            ("conv<$1>($0)", "conv", "<>()", 3),
            ("map<${1:class K}, ${2:class V}>", "map", "<>", 1),
            ("name", "name", "", 0),
            // More than a call: its first word, or a function's head.
            ("Led { on: ${1:()} }$0", "Led", "", 0),
            ("if $1 {\n    $0\n}", "if", "", 0),
            (
                "fn set(&mut self) {\n    $0\n}",
                "fn set(&mut self) {",
                "",
                0,
            ),
            ("const ON: bool = $0;", "const ON: bool =", "", 0),
            ("const $1", "const", "", 0),
            ("broken(", "broken", "", 0),
        ] {
            let expected = Some((insert.to_string(), call.to_string(), inside));
            assert_eq!(of(3, text), expected, "{text}");
        }
        // A pattern to fill in (`for (…) {…}`) is none of these.
        assert_eq!(of(15, "for (${1:a}; ${2:b}) {}"), None);
        // Without the mark of a snippet a text is what it says.
        let at = Position {
            line: 0,
            character: 0,
        };
        let plain = items(&json!([{"label": "f($0)"}]), at, at);
        assert_eq!((&*plain[0].insert, &*plain[0].call), ("f($0)", ""));
    }

    #[test]
    fn a_file_no_longer_wanted_is_closed() {
        let stand = Stand::default();
        let mut server = server(&stand, Reads::AFile);
        server.show("file:///a", "rust", "a");
        server.show("file:///b", "rust", "b");
        until(&mut server, |s, _| *s.state() == State::Ready);
        server.keep(|uri| uri == "file:///b");
        let closed = stand.heard("textDocument/didClose", 1);
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0]["params"]["textDocument"]["uri"], "file:///a");
        // Shown again, it is opened again.
        server.show("file:///a", "rust", "a");
        assert_eq!(stand.heard("textDocument/didOpen", 3).len(), 3);
    }

    #[test]
    fn a_files_uri() {
        let of = |path: &str| uri(&PathBuf::from(path));
        assert_eq!(
            of("/home/me/a b/\u{e9}.ino"),
            "file:///home/me/a%20b/%C3%A9.ino"
        );
        assert_eq!(of("C:\\x\\a#1.rs"), "file:///C:/x/a%231.rs");
        assert_eq!(of("\\\\?\\C:\\x"), "file:///C:/x");
        if cfg!(windows) {
            assert_eq!(plain("file:///c%3A/X/a%20b"), plain("file:///C:/x/a b"));
        }
    }

    #[test]
    fn messages_come_split_or_joined() {
        let stand = Stand::default();
        let mut server = server(&stand, Reads::AFile);
        server.show("file:///a", "cpp", "a.");
        stand.heard("textDocument/didOpen", 0);
        until(&mut server, |s, _| *s.state() == State::Ready);
        stand.heard("textDocument/didOpen", 1);
        let id = server.ask(Kind::Completion, "file:///a", AT);
        let hover = server.ask(Kind::Hover, "file:///a", AT);
        stand.say(&report("file:///a"));
        until(&mut server, |s, _| s.docs[0].read);
        stand.heard("textDocument/hover", 1);
        let first = framed(&json!({"id": id, "result": {"items": [
            {"label": " print(int)", "insertText": "print", "detail": "size_t", "sortText": "1"},
            {"label": "x", "textEdit": {"newText": "xy"}},
        ]}}));
        // The first split inside its header and inside a letter, the second joined to it.
        let second = json!({"id": hover, "result": {"contents": [
            {"value": "caf\u{e9}"}, "int x"]}});
        let second = framed(&second);
        stand.raw(&first[..9]);
        assert!(server.poll(Instant::now()).is_empty());
        stand.raw(&[&first[9..], &second[..second.len() - 14]].concat());
        std::thread::sleep(Duration::from_millis(20));
        stand.raw(&second[second.len() - 14..]);
        let answers = until(&mut server, |_, a| a.len() == 2);
        let item = |label: &str, insert: &str, detail: &str, sort: &str| Item {
            label: label.into(),
            insert: insert.into(),
            detail: detail.into(),
            sort: sort.into(),
            ..Item::default()
        };
        assert_eq!(
            answers[0],
            Answer::Items {
                id,
                items: vec![
                    item("print(int)", "print", "size_t", "1"),
                    item("x", "xy", "", "x")
                ]
            }
        );
        assert_eq!(
            answers[1],
            Answer::Hover {
                id: hover,
                said: "caf\u{e9}\n\nint x".into()
            }
        );
    }

    #[test]
    fn nothing_is_asked_before_the_file_is_read() {
        let stand = Stand::default();
        let mut one = server(&stand, Reads::AFile);
        one.show("file:///a", "cpp", "a.");
        one.ask(Kind::Completion, "file:///a", AT);
        until(&mut one, |s, _| *s.state() == State::Ready);
        stand.heard("textDocument/didOpen", 1);
        // Another file's report says nothing of this one.
        stand.say(&report("file:///b"));
        stand.say(&json!({"id": 77, "method": "workspace/configuration",
            "params": {"items": [{}, {}]}}));
        until(&mut one, |_, _| {
            let heard = stand.heard.lock().unwrap();
            heard.iter().any(|m| m["id"] == 77)
        });
        assert!(stand.heard("textDocument/completion", 0).is_empty());
        let heard = stand.heard.lock().unwrap().clone();
        let said = heard.iter().find(|m| m["id"] == 77).unwrap();
        assert_eq!(said["result"], json!([null, null]));
        stand.say(&report("file:///a"));
        until(&mut one, |s, _| s.docs[0].read);
        let asked = &stand.heard("textDocument/completion", 1)[0];
        assert_eq!(
            asked["params"]["position"],
            json!({"line": 0, "character": 1})
        );

        let stand = Stand::default();
        let mut project = server(&stand, Reads::TheProject);
        project.show("file:///a", "rust", "a.");
        project.ask(Kind::Completion, "file:///a", AT);
        stand.heard("initialize", 1);
        let busy = |quiescent: bool| {
            json!({"method": "experimental/serverStatus",
                "params": {"health": "ok", "quiescent": quiescent}})
        };
        until(&mut project, |s, _| s.answered);
        stand.say(&report("file:///a"));
        stand.say(&busy(false));
        until(&mut project, |s, _| s.docs[0].read);
        assert_eq!(*project.state(), State::Starting);
        assert!(stand.heard("textDocument/completion", 0).is_empty());
        stand.say(&busy(true));
        until(&mut project, |s, _| *s.state() == State::Ready);
        stand.heard("textDocument/completion", 1);
    }

    #[test]
    fn an_answer_about_an_older_text_or_question_is_dropped() {
        let stand = Stand::default();
        let mut server = server(&stand, Reads::AFile);
        server.show("file:///a", "cpp", "a.");
        until(&mut server, |s, _| *s.state() == State::Ready);
        stand.heard("textDocument/didOpen", 1);
        stand.say(&report("file:///a"));
        until(&mut server, |s, _| s.docs[0].read);
        let first = server.ask(Kind::Completion, "file:///a", AT);
        let second = server.ask(Kind::Completion, "file:///a", AT);
        let cancelled = &stand.heard("$/cancelRequest", 1)[0];
        assert_eq!(cancelled["params"]["id"], first);
        server.show("file:///a", "cpp", "a.b");
        let change = &stand.heard("textDocument/didChange", 1)[0];
        assert_eq!(change["params"]["textDocument"]["version"], 2);
        let third = server.ask(Kind::Hover, "file:///a", AT);
        let items = json!({"items": [{"label": "x"}]});
        stand.say(&json!({"id": first, "result": items}));
        stand.say(&json!({"id": second, "result": items}));
        stand.say(&json!({"id": third, "result": null}));
        let answers = until(&mut server, |s, _| !s.waits_for(third));
        let hover = Answer::Hover {
            id: third,
            said: String::new(),
        };
        assert_eq!(answers, [hover]);
    }

    #[test]
    fn a_server_that_ends_is_started_once_more() {
        let stand = Stand::default();
        let mut server = server(&stand, Reads::AFile);
        server.set(json!({"flags": 1}));
        server.show("file:///a", "cpp", "a.");
        until(&mut server, |s, _| *s.state() == State::Ready);
        stand.heard("workspace/didChangeConfiguration", 1);
        server.show("file:///a", "cpp", "a.b");
        stand.heard("textDocument/didChange", 1);
        server.ask(Kind::Completion, "file:///a", AT);
        stand.end();
        until(&mut server, |s, _| s.again && s.answered);
        // Told all again, as it is now.
        let opened = &stand.heard("textDocument/didOpen", 2)[1];
        assert_eq!(opened["params"]["textDocument"]["text"], "a.b");
        let settings = &stand.heard("workspace/didChangeConfiguration", 2)[1];
        assert_eq!(settings["params"]["settings"], json!({"flags": 1}));
        stand.say(&report("file:///a"));
        until(&mut server, |s, _| s.docs[0].read);
        stand.heard("textDocument/completion", 1);
        stand.end();
        until(&mut server, |s, _| *s.state() != State::Ready);
        assert_eq!(*server.state(), State::Off("stand stopped twice".into()));
        assert_eq!(stand.heard("initialize", 2).len(), 2);
    }

    #[test]
    fn a_server_that_never_answers_or_starts_is_left_off() {
        let stand = Stand {
            mute: true,
            ..Stand::default()
        };
        let mut mute = server(&stand, Reads::AFile);
        mute.show("file:///a", "cpp", "a.");
        mute.ask(Kind::Completion, "file:///a", AT);
        assert!(mute.poll(Instant::now()).is_empty());
        assert_eq!(*mute.state(), State::Starting);
        mute.poll(Instant::now() + START + Duration::from_secs(1));
        assert_eq!(*mute.state(), State::Off("stand does not answer".into()));
        let mut setup = stand.setup(Reads::AFile);
        setup.start = Arc::new(|| Err(io::Error::other("not here")));
        let none = Server::new(setup, Instant::now(), Arc::new(|| {}));
        let why = "stand does not start: not here".to_string();
        assert_eq!(*none.state(), State::Off(why));
    }

    #[test]
    fn one_that_is_dropped_is_told_to_end() {
        let stand = Stand::default();
        let mut server = server(&stand, Reads::AFile);
        until(&mut server, |s, _| *s.state() == State::Ready);
        drop(server);
        stand.heard("shutdown", 1);
        stand.heard("exit", 1);
    }
}
