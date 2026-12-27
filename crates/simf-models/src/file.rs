//! A file the user downloaded: a model, or a ZIP archive with models in it.

use std::fmt;
use std::io::Read;
use std::path::Path;

use sha2::{Digest, Sha256};
use simf_netlist::{model_subcircuits, model_text};

use crate::add::pin_names;
use crate::pins::Drawings;
use crate::zip::{self, ZipError};
use crate::{KNOWN, KnownModel};

/// The largest file, packed or not, and the largest model unpacked: 20 MB.
pub const MAX_FILE: u64 = 20 * 1024 * 1024;

/// How much SimF unpacks of one archive while it looks for models.
const MAX_UNPACKED: u64 = 100 * 1024 * 1024;

/// How many files an archive may have.
const MAX_ENTRIES: usize = 10_000;

/// A subcircuit of a model file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subcircuit {
    pub name: String,
    /// Its nodes, in the order an `X` line gives them.
    pub nodes: Vec<String>,
    /// The name each has as a pin of a component: the node's, or what the comments above the
    /// `.subckt` say it is if it is a number.
    pub pins: Vec<String>,
}

/// A model file as downloaded, checked, and not yet added.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelFile {
    /// What it will be called in the models folder: one of [`KNOWN`]'s names, or its own
    /// without folders and without what a file name cannot have.
    pub name: String,
    pub bytes: Vec<u8>,
    /// Its subcircuits, or why SimF cannot read it.
    pub subcircuits: Result<Vec<Subcircuit>, String>,
}

impl ModelFile {
    /// Its subcircuits, if SimF can read it.
    pub fn subcircuits(&self) -> Option<&[Subcircuit]> {
        self.subcircuits.as_deref().ok()
    }

    /// Its SHA-256, in hexadecimal.
    pub fn sha256(&self) -> String {
        sha256(&self.bytes)
    }

    /// The model of [`KNOWN`] that it is, by its name.
    pub fn known(&self) -> Option<&'static KnownModel> {
        known_file(&self.name)
    }

    /// Whether it is, byte for byte, the version of [`ModelFile::known`] SimF was tested
    /// with.
    pub fn is_tested(&self) -> bool {
        self.known().is_some_and(|k| k.sha256 == self.sha256())
    }
}

pub(crate) fn known_file(name: &str) -> Option<&'static KnownModel> {
    KNOWN.iter().find(|k| k.file.eq_ignore_ascii_case(name))
}

/// The SHA-256 of `bytes`, in hexadecimal.
pub(crate) fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Why a file has no model SimF can add.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenError {
    /// The system does not let it be read: why.
    Unreadable(String),
    /// It is larger than [`MAX_FILE`].
    TooLarge,
    /// The archive is damaged: what is wrong with it.
    Damaged(&'static str),
    /// The archive uses the format for very large ones.
    Zip64,
    /// This file of the archive needs a password.
    Password(String),
    /// This file of the archive is packed in a way SimF does not know.
    Packing(String),
    /// This file of the archive is not as it was packed.
    Checksum(String),
    /// This file of the archive is too large unpacked; or all of them together, if none is
    /// named.
    UnpacksTooLarge(Option<String>),
    /// There is no model in it.
    NoModel,
    /// There is no model in it, but there is this other archive.
    Nested(String),
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mb = MAX_FILE / (1024 * 1024);
        match self {
            Self::Unreadable(why) => write!(f, "it cannot be read: {why}"),
            Self::TooLarge => write!(f, "it is larger than {mb} MB, the most SimF opens"),
            Self::Damaged(what) => {
                write!(f, "the ZIP file is damaged ({what}): download it again")
            }
            Self::Zip64 => f.write_str(
                "it is a ZIP file of the kind for very large archives (ZIP64), which SimF does not read: unpack it, and give SimF the model file",
            ),
            Self::Password(name) => write!(
                f,
                "`{name}` in the ZIP file needs a password: unpack it, and give SimF the model file"
            ),
            Self::Packing(name) => write!(
                f,
                "`{name}` in the ZIP file is packed in a way SimF does not read: unpack it, and give SimF the model file"
            ),
            Self::Checksum(name) => write!(
                f,
                "the ZIP file is damaged (the checksum of `{name}` is wrong): download it again"
            ),
            Self::UnpacksTooLarge(Some(name)) => write!(
                f,
                "`{name}` in the ZIP file is larger than {mb} MB unpacked, the most SimF reads"
            ),
            Self::UnpacksTooLarge(None) => f.write_str(
                "the ZIP file has too much in it to look through: unpack it, and give SimF the model file",
            ),
            Self::NoModel => f.write_str(
                "there is no model in it: SimF looks for a SPICE file with a `.subckt`",
            ),
            Self::Nested(name) => write!(
                f,
                "there is no model in it, but there is another ZIP file, `{name}`: unpack it, and give SimF that one"
            ),
        }
    }
}

impl std::error::Error for OpenError {}

impl From<ZipError> for OpenError {
    fn from(e: ZipError) -> Self {
        match e {
            ZipError::Damaged(what) => Self::Damaged(what),
            ZipError::Zip64 => Self::Zip64,
            ZipError::Encrypted(name) => Self::Password(name),
            ZipError::Method(name, _) => Self::Packing(name),
            ZipError::Checksum(name) => Self::Checksum(name),
            ZipError::TooLarge(name) => Self::UnpacksTooLarge(Some(name)),
        }
    }
}

/// The models in the file `path`, which the user downloaded. `folder` is the models folder,
/// where files that a model includes are looked for.
pub fn open(path: &Path, folder: &Path) -> Result<Vec<ModelFile>, OpenError> {
    let unreadable = |e: std::io::Error| OpenError::Unreadable(e.to_string());
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(unreadable)?
        .take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(unreadable)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    open_bytes(&name, bytes, folder)
}

/// [`open`], of a file `name` with the contents `bytes`. An archive that has one of
/// [`KNOWN`]'s models gives only those; of each, the version SimF was tested with, if it has
/// several.
pub fn open_bytes(name: &str, bytes: Vec<u8>, folder: &Path) -> Result<Vec<ModelFile>, OpenError> {
    if bytes.len() as u64 > MAX_FILE {
        return Err(OpenError::TooLarge);
    }
    if !zip::is_zip(&bytes) {
        return model(name, bytes, folder)
            .map(|m| vec![m])
            .ok_or(OpenError::NoModel);
    }
    let entries = zip::entries(&bytes)?;
    if entries.len() > MAX_ENTRIES {
        return Err(OpenError::UnpacksTooLarge(None));
    }
    let (wanted, others): (Vec<_>, Vec<_>) = entries
        .iter()
        .partition(|e| known_file(base_name(&e.name)).is_some());
    check_total(&wanted)?;
    let mut known = Vec::new();
    for entry in wanted {
        let contents = zip::unpack(&bytes, entry, MAX_FILE)?;
        known.extend(model(&entry.name, contents, folder));
    }
    if !known.is_empty() {
        known.sort_by_cached_key(|m| (m.name.clone(), !m.is_tested()));
        known.dedup_by(|later, first| later.name == first.name);
        return Ok(known);
    }

    // One too large for a model is a manual or a picture, say: what is in it does not matter.
    let others: Vec<_> = others.into_iter().filter(|e| e.size <= MAX_FILE).collect();
    check_total(&others)?;
    let mut found: Vec<ModelFile> = Vec::new();
    let mut nested = None;
    for entry in others {
        let contents = zip::unpack(&bytes, entry, MAX_FILE)?;
        if zip::is_zip(&contents) && entry.name.to_ascii_lowercase().ends_with(".zip") {
            nested.get_or_insert_with(|| entry.name.clone());
        } else if let Some(model) = model(&entry.name, contents, folder)
            && !found
                .iter()
                .any(|m| m.name == model.name && m.bytes == model.bytes)
        {
            found.push(model);
        }
    }
    match (found.is_empty(), nested) {
        (false, _) => Ok(found),
        (true, Some(nested)) => Err(OpenError::Nested(nested)),
        (true, None) => Err(OpenError::NoModel),
    }
}

/// Whether all of `entries` can be unpacked, by what the archive says of them (which
/// [`zip::unpack`] holds it to).
fn check_total(entries: &[&zip::Entry]) -> Result<(), OpenError> {
    match entries.iter().map(|e| e.size).sum::<u64>() {
        0..=MAX_UNPACKED => Ok(()),
        // One alone may be too large, which says more.
        _ => Err(OpenError::UnpacksTooLarge(
            entries
                .iter()
                .find(|e| e.size > MAX_FILE)
                .map(|e| e.name.clone()),
        )),
    }
}

/// The model file `name`, if its contents `bytes` are one.
fn model(name: &str, bytes: Vec<u8>, folder: &Path) -> Option<ModelFile> {
    let text = model_text(&bytes);
    let encrypted = is_encrypted(&text);
    let has_subcircuit = text.lines().any(|l| {
        l.split_whitespace()
            .next()
            .is_some_and(|word| word.eq_ignore_ascii_case(".subckt"))
    });
    if !encrypted && !has_subcircuit {
        return None;
    }
    let name = match known_file(base_name(name)) {
        Some(known) => known.file.to_string(),
        None => safe_name(base_name(name)),
    };
    let subcircuits = if encrypted {
        Err("it is encrypted for another simulator, so SimF cannot read it: look for a version of the model in plain text".into())
    } else {
        model_subcircuits(&bytes, &folder.join(&name))
            .map(|found| {
                let drawings = Drawings::read(&text);
                let read = |s: simf_netlist::ModelSubcircuit| Subcircuit {
                    pins: pin_names(
                        drawings
                            .names(&s.name, &s.nodes)
                            .as_ref()
                            .unwrap_or(&s.nodes),
                    ),
                    name: s.name,
                    nodes: s.nodes,
                };
                found.into_iter().map(read).collect()
            })
            .map_err(|e| e.to_string())
    };
    Some(ModelFile {
        name,
        bytes,
        subcircuits,
    })
}

/// Whether a model file's text is encrypted, by the marks the simulators that do it leave.
fn is_encrypted(text: &str) -> bool {
    text.lines().any(|line| {
        let line = line.trim().to_ascii_lowercase();
        line.starts_with("$cdnencstart")
            || line.starts_with("**$encrypted_lib")
            || line.starts_with("* ltspice encrypted file")
            || matches!(line.split_whitespace().next(), Some(".prot" | ".protect"))
    })
}

/// The last part of a path as archives write them, on any system.
fn base_name(name: &str) -> &str {
    name.rsplit(['/', '\\']).next().unwrap_or(name)
}

/// `name` without what a file's name cannot have on some system: never empty, a path, hidden
/// or a component file.
fn safe_name(name: &str) -> String {
    let mut safe: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ' | '+' | '(' | ')') {
                c
            } else {
                '_'
            }
        })
        .take(100)
        .collect();
    safe = safe
        .trim_start_matches(['.', ' '])
        .trim_end_matches(['.', ' '])
        .to_string();
    let stem = safe.split('.').next().unwrap_or_default().trim_end();
    if stem.is_empty() || is_device(stem) {
        safe.insert_str(0, "model_");
    }
    if safe.to_ascii_lowercase().ends_with(".toml") {
        safe.push_str(".lib");
    }
    safe
}

/// Whether Windows takes a file of this name (without its extension) for a device.
pub(crate) fn is_device(stem: &str) -> bool {
    let stem = stem.to_ascii_lowercase();
    matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
        || ["com", "lpt"].iter().any(|d| {
            stem.strip_prefix(d)
                .is_some_and(|n| n.chars().count() == 1 && n != "0")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NIST's published examples for SHA-256 (FIPS 180-2, appendix B).
    #[test]
    fn sha256_gives_nists_examples() {
        assert_eq!(
            sha256(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        assert_eq!(
            sha256(&vec![b'a'; 1_000_000]),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn file_names_are_made_safe() {
        for (name, safe) in [
            ("LM324.5_1", "LM324.5_1"),
            ("op amp (rev+B).lib", "op amp (rev+B).lib"),
            ("a:b*c?.lib", "a_b_c_.lib"),
            ("..", "model_"),
            (".hidden.lib", "hidden.lib"),
            ("", "model_"),
            ("nul.lib", "model_nul.lib"),
            ("COM1", "model_COM1"),
            ("com10.lib", "com10.lib"),
            ("ua741.toml", "ua741.toml.lib"),
            ("x.lib. ", "x.lib"),
        ] {
            assert_eq!(safe_name(name), safe, "{name}");
        }
        assert_eq!(safe_name(&"x".repeat(500)).len(), 100);
        assert_eq!(base_name("..\\..\\a/b.lib"), "b.lib");
    }
}
