//! A theme as a file (`.toml`): a name, the theme of SimF's it started from, and the
//! colours changed. Nothing in it runs.

use std::collections::BTreeMap;

use toml::Spanned;

use super::color::{hex, parse_hex};
use super::custom::{BUILT_IN, Custom, built_in, role};

/// The version of the format this SimF writes.
const FORMAT: i64 = 1;
/// The largest file read as a theme, in bytes: a theme with every colour set is under 2 kB.
pub const LARGEST: u64 = 64 * 1024;
/// The longest name of a theme, in characters.
const LONGEST_NAME: usize = 60;

#[derive(serde::Deserialize)]
struct Stored {
    format: Option<i64>,
    name: Option<String>,
    base: Option<String>,
    #[serde(default)]
    colors: BTreeMap<Spanned<String>, Spanned<toml::Value>>,
}

/// `name` fit to show and to write: one line, not too long, not empty.
pub fn tidy_name(name: &str) -> String {
    let line: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let short: String = line.trim().chars().take(LONGEST_NAME).collect();
    match short.trim_end() {
        "" => "My theme".into(),
        name => name.into(),
    }
}

/// The theme as its file says it, with what a newer SimF wrote there.
pub fn write(theme: &Custom) -> String {
    let mut all = theme.unknown.clone();
    all.entry("format").or_insert(FORMAT.into());
    all.insert("name".into(), theme.name.clone().into());
    all.entry("base").or_insert(theme.base().id.into());
    let colors = all
        .entry("colors")
        .or_insert_with(|| toml::Table::new().into());
    if let Some(colors) = colors.as_table_mut() {
        for (key, color) in theme.colors() {
            colors.insert(key.into(), hex(color).into());
        }
    }
    let text = toml::to_string(&all).expect("names, numbers and colours can be written");
    format!("# A theme of SimF. Colours that are not here follow from those that are.\n{text}")
}

/// Reads the theme written in `text`, with what was left out of it and why. An error
/// names the line at fault.
pub fn read(text: &str) -> Result<(Custom, Vec<String>), String> {
    let line = |at: usize| text[..at.min(text.len())].matches('\n').count() + 1;
    let stored: Stored = toml::from_str(text).map_err(|e| {
        let what = e.message().lines().next().unwrap_or_default().to_string();
        match e.span() {
            Some(span) => format!("line {}: {what}", line(span.start)),
            None => what,
        }
    })?;
    let mut notes = Vec::new();
    // What this SimF does not know, for `write` to put back.
    let mut unknown: toml::Table = toml::from_str(text).map_err(|e| e.message().to_string())?;
    unknown.remove("name");
    match stored.format {
        None => return Err("it is not a theme of SimF: `format = 1` is missing".into()),
        Some(f) if f > FORMAT => notes.push(
            "it was written by a newer SimF: what this one does not know is left out".to_string(),
        ),
        Some(_) => {
            unknown.remove("format");
        }
    }
    let base = stored.base.as_deref().unwrap_or(BUILT_IN[0].id);
    if built_in(base).is_some() {
        unknown.remove("base");
    }
    let base = built_in(base).unwrap_or_else(|| {
        notes.push(format!(
            "SimF has no theme \u{201c}{}\u{201d} to start from: {} is used",
            tidy_name(base),
            BUILT_IN[0].name
        ));
        &BUILT_IN[0]
    });
    let mut theme = Custom::new(&tidy_name(stored.name.as_deref().unwrap_or("")), base);
    for (key, value) in &stored.colors {
        let at = line(value.span().start);
        if role(key.get_ref()).is_none() {
            notes.push(format!(
                "line {}: there is no colour called \u{201c}{}\u{201d}: it is left out",
                line(key.span().start),
                tidy_name(key.get_ref())
            ));
            continue;
        }
        let color = value
            .get_ref()
            .as_str()
            .and_then(parse_hex)
            .ok_or_else(|| {
                format!(
                    "line {at}: {} is not a colour: write it as \"#RRGGBB\", such as \"#0C1017\"",
                    tidy_name(&value.get_ref().to_string())
                )
            })?;
        theme.set(key.get_ref(), color);
        if let Some(colors) = unknown.get_mut("colors").and_then(|c| c.as_table_mut()) {
            colors.remove(key.get_ref());
        }
    }
    if unknown
        .get("colors")
        .and_then(|c| c.as_table())
        .is_some_and(|c| c.is_empty())
    {
        unknown.remove("colors");
    }
    theme.unknown = unknown;
    Ok((theme, notes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::Color32;

    #[test]
    fn a_theme_comes_back_as_it_was_written() {
        let mut theme = Custom::new("My \"blue\" \\ théme", built_in("blueprint").unwrap());
        theme.set("sheet", Color32::from_rgb(1, 2, 3));
        theme.set("trace_8", Color32::from_rgb(0xFE, 0xDC, 0xBA));
        let text = write(&theme);
        assert!(text.contains("sheet = \"#010203\"\n"), "{text}");
        assert_eq!(read(&text), Ok((theme, Vec::new())));
        let plain = Custom::new("Plain", built_in("simf").unwrap());
        assert_eq!(read(&write(&plain)), Ok((plain, Vec::new())));
    }

    #[test]
    fn a_bad_file_says_which_line() {
        for (text, said) in [
            (
                "format = 1\n[colors]\n\nsheet = \"blue\"\n",
                "line 4: \"blue\" is not a colour",
            ),
            (
                "format = 1\n[colors]\nsheet = 12\n",
                "line 3: 12 is not a colour",
            ),
            ("format = 1\nname = \n", "line 2: "),
            (
                "format = 1\n[colors]\nsheet = \"#000000\"\nsheet = \"#000000\"\n",
                "line 4: ",
            ),
            ("name = \"A list\"\n", "not a theme of SimF"),
        ] {
            let error = read(text).unwrap_err();
            assert!(error.contains(said), "{text:?}: {error}");
        }
    }

    #[test]
    fn what_a_newer_file_has_more_is_left_out() {
        let text = "format = 2\nname = \"Later\"\nbase = \"neon\"\nshine = true\n\
                    [colors]\nsheet = \"#101010\"\nsparkle = \"#FFFFFF\"\n";
        let (theme, notes) = read(text).unwrap();
        assert_eq!(theme.name, "Later");
        assert_eq!(theme.base().id, "simf");
        assert_eq!(theme.colors().count(), 1);
        assert_eq!(notes.len(), 3, "{notes:?}");
        assert!(notes[0].contains("newer SimF"), "{notes:?}");
        assert!(notes[1].contains("neon"), "{notes:?}");
        assert!(
            notes[2].contains("line 7") && notes[2].contains("sparkle"),
            "{notes:?}"
        );
    }

    #[test]
    fn a_name_is_one_short_line() {
        assert_eq!(tidy_name("  Two\nlines\u{7} "), "Two lines");
        assert_eq!(tidy_name(" \n"), "My theme");
        assert_eq!(tidy_name(&"é".repeat(500)).chars().count(), 60);
    }
}
