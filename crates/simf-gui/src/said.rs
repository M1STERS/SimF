//! How the window writes what SimF says: names between backquotes in the monospace font,
//! without the backquotes.

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{Color32, FontId};

/// `text` cut at its backquotes: each piece, and whether it stood between two. A backquote
/// without its second on the same line is text.
fn pieces(text: &str) -> Vec<(&str, bool)> {
    let mut out = Vec::new();
    let mut rest = text;
    let mut from = 0;
    while let Some(open) = rest[from..].find('`').map(|k| k + from) {
        let inside = &rest[open + 1..];
        match inside.find(['`', '\n']) {
            Some(end) if inside.as_bytes()[end] == b'`' && end > 0 => {
                out.push((&rest[..open], false));
                out.push((&inside[..end], true));
                rest = &inside[end + 1..];
                from = 0;
            }
            _ => from = open + 1,
        }
    }
    out.push((rest, false));
    out.retain(|(piece, _)| !piece.is_empty());
    out
}

/// `text` as it is written, without the backquotes round its names.
pub(crate) fn plain(text: &str) -> String {
    pieces(text).into_iter().map(|(piece, _)| piece).collect()
}

/// `text` laid out in `font` and `color`, its names in the monospace font.
pub(crate) fn job(text: &str, font: &FontId, color: Color32) -> LayoutJob {
    let mut job = LayoutJob::default();
    for (piece, name) in pieces(text) {
        let font = if name {
            FontId::monospace(font.size)
        } else {
            font.clone()
        };
        job.append(piece, 0.0, TextFormat::simple(font, color));
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_told_from_the_text_round_them() {
        assert_eq!(
            pieces("pin `p` of `V1` is not connected"),
            [
                ("pin ", false),
                ("p", true),
                (" of ", false),
                ("V1", true),
                (" is not connected", false)
            ]
        );
        assert_eq!(pieces("`a``b`"), [("a", true), ("b", true)]);
        // One alone, or on another line, or round nothing, is a character like another.
        for text in ["a ` b", "a `b\nc` d", "``", "", "plain"] {
            assert_eq!(plain(text), text);
        }
        assert_eq!(plain("a ` b\n`c` d"), "a ` b\nc d");
    }
}
