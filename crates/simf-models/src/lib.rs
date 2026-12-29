//! # simf-models
//!
//! Models that component vendors publish. SimF ships none of them, since their licences
//! differ: the user downloads a file in a browser, under the vendor's terms, and gives it to
//! SimF. This crate says where to get the models SimF's own components need ([`KNOWN`]),
//! reads a downloaded file ([`open`]), and puts it in the user's [`models_folder`], where the
//! `simf` and `simf-gui` programs look last.
//!
//! It never uses the network. A downloaded file is not trusted: nothing in it is ever run, no
//! path inside an archive is used, and sizes are limited before anything is unpacked.

mod add;
mod file;
mod installed;
mod pins;
mod zip;

use std::path::PathBuf;

pub use add::{Added, Problem, add, add_known, component_text, pin_names, suggest_name};
pub use file::{MAX_FILE, ModelFile, OpenError, Subcircuit, open, open_bytes, sha256};
pub use installed::{Deletion, Installed, delete, deletion, installed};

/// What a vendor allows, in our words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Terms {
    pub vendor: &'static str,
    /// One line: not legal advice, and not the vendor's words but where it quotes them.
    pub summary: &'static str,
    pub url: &'static str,
    /// When we read them.
    pub read: &'static str,
}

/// A vendor's model that one of SimF's components needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KnownModel {
    /// The component (`library/components/<name>.toml`).
    pub component: &'static str,
    /// The part, as people call it.
    pub part: &'static str,
    /// The model's file, as its component names it.
    pub file: &'static str,
    /// The vendor's page, or its file: opened in the browser.
    pub link: &'static str,
    /// What to download, and where it is there.
    pub download: &'static str,
    /// The SHA-256 of the file SimF was tested with.
    pub sha256: &'static str,
    pub terms: &'static Terms,
}

static TI: Terms = Terms {
    vendor: "Texas Instruments",
    summary: "you may download \"solely for non-commercial or personal use\"; a model follows the licence that comes with it, if any",
    url: "https://www.ti.com/legal/terms-conditions/terms-of-use.html",
    read: "2026-12-25",
};

/// The models SimF's own components need.
pub static KNOWN: &[KnownModel] = &[
    KnownModel {
        component: "lm358",
        part: "LM358",
        file: "lmx58b_lm2904b.lib",
        link: "https://www.ti.com/lit/mo/slom472c/slom472c.zip",
        download: "SLOM472C.ZIP, the PSpice model of the LMx58B and LM2904B: the link downloads it",
        sha256: "fe8f4aa3ce85692504cc95d50373828b20c7d42fa15aed644b5c13f1576575bb",
        terms: &TI,
    },
    KnownModel {
        component: "ua741",
        part: "UA741",
        file: "UA741.301",
        link: "https://www.ti.com/product/UA741",
        download: "SLOJ138.ZIP, the \"UA741 PSpice Model\" under Design & development on that page",
        sha256: "6fc707dc0f43edccf82c22ca3cf582f8fa3e65b3ceb8e73fc6caf6d8679b6f17",
        terms: &TI,
    },
];

/// The model that SimF's component `name` needs, if it is one of [`KNOWN`].
pub fn known_component(name: &str) -> Option<&'static KnownModel> {
    KNOWN
        .iter()
        .find(|k| k.component.eq_ignore_ascii_case(name))
}

/// The user's models folder: `$SIMF_MODELS_DIR` if set, else a portable SimF's own, else `SimF\models` in `%APPDATA%` on
/// Windows, and in `$XDG_DATA_HOME` or `~/.local/share` elsewhere. It may not exist.
pub fn models_folder() -> Option<PathBuf> {
    let set = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if let Some(folder) = set("SIMF_MODELS_DIR") {
        return Some(folder);
    }
    if let Some(folder) = simf_netlist::host::portable_folder() {
        return Some(folder.join("models"));
    }
    let data = if cfg!(windows) {
        set("APPDATA")?
    } else {
        match set("XDG_DATA_HOME") {
            Some(data) => data,
            None => set("HOME")?.join(".local").join("share"),
        }
    };
    Some(data.join("SimF").join("models"))
}
