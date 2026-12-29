//! What the user chose about the window's look, and how the last window was left, kept in
//! `settings.toml` beside the recent files, never in a schematic. A file that is damaged, or a value that makes no
//! sense, gives SimF's own look; what this SimF does not know in it is kept, and a file
//! that cannot be read is put aside before another is written.

use std::collections::BTreeMap;
use std::path::Path;

/// The sizes of the interface: 80 to 200 %.
pub const SIZES: std::ops::RangeInclusive<f32> = 0.8..=2.0;

/// How the sheet's grid is drawn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Grid {
    #[default]
    Dots,
    Lines,
    None,
}

/// The choices. A theme is named by its `id`: one of SimF's (`simf-light`), or the file
/// of one of the user's (`themes/mine.toml`).
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// The theme worn, unless `as_system`.
    pub theme: String,
    /// Whether the theme follows the system's, light or dark.
    pub as_system: bool,
    /// The themes worn then.
    pub light: String,
    pub dark: String,
    /// Whether the instruments' screens are light in a light theme (else they are dark in
    /// every theme, as on a bench).
    pub screens_as_theme: bool,
    pub grid: Grid,
    /// The interface's size: 1 is 100 %.
    pub size: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "simf".into(),
            as_system: false,
            light: "simf-light".into(),
            dark: "simf".into(),
            screens_as_theme: false,
            grid: Grid::Dots,
            size: 1.0,
        }
    }
}

/// The least size of the window, in points: less, and what is in it is cut off.
pub const LEAST: [f32; 2] = [800.0, 500.0];

/// The sizes a panel can have been left with, in points. Any other is a damaged file's.
const PANELS: std::ops::RangeInclusive<f32> = 20.0..=10_000.0;

/// How the last window was left.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    /// Its size on the screen while it does not fill it, in points of the system's (the
    /// interface's size does not change it).
    pub size: Option<[f32; 2]>,
    /// Whether it filled the screen.
    pub maximized: bool,
    /// Whether the panels beside the sheet were shown.
    pub parts_list: bool,
    pub property_pane: bool,
    /// The width or height of each panel that was dragged, by its name.
    pub panels: BTreeMap<String, f32>,
}

impl Default for Place {
    fn default() -> Self {
        Self {
            size: None,
            maximized: false,
            parts_list: true,
            property_pane: true,
            panels: BTreeMap::new(),
        }
    }
}

/// What the user chose about new versions of SimF.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdateChoices {
    /// Whether SimF looks for one once a day; none until the user says.
    pub check: Option<bool>,
    /// The version it says nothing more of by itself.
    pub skipped: Option<String>,
    /// The day of the last look, counted from 1970.
    pub last: Option<i64>,
}

impl UpdateChoices {
    /// The choices kept in `path`.
    pub fn load(path: &Path) -> Self {
        let all = table(path).unwrap_or_default();
        let kept = |key: &str| all.get(UPDATES).and_then(|kept| kept.get(key));
        Self {
            check: kept("check").and_then(toml::Value::as_bool),
            skipped: (kept("skipped").and_then(toml::Value::as_str)).map(str::to_string),
            last: kept("last").and_then(toml::Value::as_integer),
        }
    }

    /// Writes them to `path`, beside what else is there. A file that cannot be read is left as
    /// it is.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let mut all = table(path).map_err(std::io::Error::other)?;
        let kept = table_in(&mut all, UPDATES);
        for (key, value) in [
            ("check", self.check.map(toml::Value::from)),
            ("skipped", self.skipped.clone().map(toml::Value::from)),
            ("last", self.last.map(toml::Value::from)),
        ] {
            if let Some(value) = value {
                kept.insert(key.into(), value);
            }
        }
        let text = toml::to_string(&all).map_err(std::io::Error::other)?;
        write_whole(path, &text)
    }
}

/// The tables of `settings.toml` these are in: each is written without the other, so that
/// a window that closes does not undo what was chosen in another.
const TABLE: &str = "appearance";
const PLACE: &str = "window";
const UPDATES: &str = "updates";
const PANEL_SIZES: &str = "panels";

/// The tables of the file at `path`: none if there is no file; why, if it cannot be read.
fn table(path: &Path) -> Result<toml::Table, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => toml::from_str(&text).map_err(|e| e.message().to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(toml::Table::new()),
        Err(e) => Err(e.to_string()),
    }
}

/// Renames the file at `path`, which cannot be read, to a name that is free beside it
/// (`settings.bad.toml`).
fn put_aside(path: &Path) -> std::io::Result<()> {
    let aside = std::iter::once("bad.toml".to_string())
        .chain((2..).map(|k| format!("bad-{k}.toml")))
        .map(|end| path.with_extension(end))
        .find(|p| !p.exists())
        .expect("a number is free");
    std::fs::rename(path, aside)
}

impl Settings {
    /// The choices kept in `path`; SimF's own for those missing or not understood. And why
    /// the file could not be read, if so.
    pub fn load(path: &Path) -> (Self, Option<String>) {
        match table(path) {
            Ok(all) => (Self::of(&all), None),
            Err(why) => (Self::default(), Some(why)),
        }
    }

    fn of(all: &toml::Table) -> Self {
        let mut settings = Self::default();
        let Some(kept) = all.get(TABLE).and_then(toml::Value::as_table) else {
            return settings;
        };
        let text = |key: &str, into: &mut String| {
            if let Some(id) = kept.get(key).and_then(toml::Value::as_str) {
                *into = id.to_string();
            }
        };
        text("theme", &mut settings.theme);
        text("light", &mut settings.light);
        text("dark", &mut settings.dark);
        let flag = |key: &str| kept.get(key).and_then(toml::Value::as_bool);
        settings.as_system = flag("as_system").unwrap_or_default();
        settings.screens_as_theme = flag("screens_as_theme").unwrap_or_default();
        settings.grid = match kept.get("grid").and_then(toml::Value::as_str) {
            Some("lines") => Grid::Lines,
            Some("none") => Grid::None,
            _ => Grid::Dots,
        };
        if let Some(size) = kept.get("size_percent").and_then(toml::Value::as_integer) {
            let size = size as f32 / 100.0;
            if SIZES.contains(&size) {
                settings.size = size;
            }
        }
        settings
    }

    /// Writes the choices to `path`, beside what else is there. A file that cannot be read,
    /// or could not when it was loaded (`unread`), is put aside first.
    pub fn save(&self, path: &Path, unread: bool) -> std::io::Result<()> {
        let mut all = to_change(path, unread)?;
        let kept = table_in(&mut all, TABLE);
        let grid = match self.grid {
            Grid::Dots => "dots",
            Grid::Lines => "lines",
            Grid::None => "none",
        };
        for (key, value) in [
            ("theme", self.theme.clone().into()),
            ("as_system", self.as_system.into()),
            ("light", self.light.clone().into()),
            ("dark", self.dark.clone().into()),
            ("screens_as_theme", self.screens_as_theme.into()),
            ("grid", grid.into()),
            (
                "size_percent",
                toml::Value::Integer((self.size * 100.0).round() as i64),
            ),
        ] {
            kept.insert(key.into(), value);
        }
        let text = toml::to_string(&all).map_err(std::io::Error::other)?;
        write_whole(path, &text)
    }
}

/// The tables at `path`, to change and write again. A file that cannot be read, or could
/// not when it was loaded (`unread`), is put aside.
fn to_change(path: &Path, unread: bool) -> std::io::Result<toml::Table> {
    match table(path) {
        Ok(all) if !unread => Ok(all),
        _ => {
            if path.exists() {
                put_aside(path)?;
            }
            Ok(toml::Table::new())
        }
    }
}

/// The table `name` of `all`, made if there is none.
fn table_in<'a>(all: &'a mut toml::Table, name: &str) -> &'a mut toml::Table {
    let kept = all.entry(name).or_insert_with(|| toml::Table::new().into());
    if !kept.is_table() {
        *kept = toml::Table::new().into();
    }
    kept.as_table_mut().expect("made a table above")
}

impl Place {
    /// How the last window was left, as `path` says; what is missing or makes no sense is
    /// as in a first window.
    pub fn load(path: &Path) -> Self {
        let mut place = Self::default();
        let all = table(path).unwrap_or_default();
        let Some(kept) = all.get(PLACE).and_then(toml::Value::as_table) else {
            return place;
        };
        let number = |value: &toml::Value| {
            value
                .as_float()
                .or_else(|| value.as_integer().map(|n| n as f64))
                .map(|n| n as f32)
        };
        let flag = |key: &str, else_: bool| {
            let value = kept.get(key).and_then(toml::Value::as_bool);
            value.unwrap_or(else_)
        };
        let side = |key: &str, least: f32| {
            let size = kept.get(key).and_then(number);
            size.filter(|s| (least..=*PANELS.end()).contains(s))
        };
        place.size = side("width", LEAST[0])
            .zip(side("height", LEAST[1]))
            .map(|(width, height)| [width, height]);
        place.maximized = flag("maximized", false);
        place.parts_list = flag("parts_list", true);
        place.property_pane = flag("property_pane", true);
        let panels = kept.get(PANEL_SIZES).and_then(toml::Value::as_table);
        for (name, size) in panels.into_iter().flatten() {
            if let Some(size) = number(size).filter(|s| PANELS.contains(s)) {
                place.panels.insert(name.clone(), size);
            }
        }
        place
    }

    /// Writes it to `path`, beside what else is there. A file that cannot be read is left
    /// as it is: the user is told of it at each start until it is put right, or something
    /// is chosen.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let whole = |size: f32| toml::Value::Integer(size.round() as i64);
        let Ok(mut all) = table(path) else {
            return Ok(());
        };
        let kept = table_in(&mut all, PLACE);
        if let Some([width, height]) = self.size {
            kept.insert("width".into(), whole(width));
            kept.insert("height".into(), whole(height));
        }
        for (key, value) in [
            ("maximized", self.maximized),
            ("parts_list", self.parts_list),
            ("property_pane", self.property_pane),
        ] {
            kept.insert(key.into(), value.into());
        }
        let panels = table_in(kept, PANEL_SIZES);
        for (name, size) in &self.panels {
            panels.insert(name.clone(), whole(*size));
        }
        let text = toml::to_string(&all).map_err(std::io::Error::other)?;
        write_whole(path, &text)
    }
}

/// Writes `text` to `path`, making its folder: the file is the old one or the new one,
/// never a part of it.
pub fn write_whole(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let part = path.with_extension(format!("{}.part", std::process::id()));
    std::fs::write(&part, text)?;
    std::fs::rename(&part, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&part);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("simf-settings-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn the_choices_come_back_and_what_is_not_known_stays() {
        let dir = folder("back");
        // The folder is made.
        let path = dir.join("SimF/settings.toml");
        assert_eq!(Settings::load(&path).0, Settings::default());
        let chosen = Settings {
            theme: "themes/theme-mine.toml".into(),
            as_system: true,
            light: "blueprint".into(),
            dark: "graphite".into(),
            screens_as_theme: true,
            grid: Grid::Lines,
            size: 1.1,
        };
        chosen.save(&path, false).unwrap();
        assert_eq!(Settings::load(&path), (chosen.clone(), None));
        // From a newer SimF, say.
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, format!("{text}sounds = 3\n[window]\nwide = 7\n")).unwrap();
        Settings::default().save(&path, false).unwrap();
        assert_eq!(Settings::load(&path).0, Settings::default());
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("sounds = 3") && text.contains("wide = 7"),
            "{text}"
        );
        // Nothing half written is left beside it.
        assert_eq!(
            std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
            1
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_damaged_file_gives_simf_s_own_look() {
        let dir = folder("damaged");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.toml");
        for text in [
            "",
            "[appearance",
            "appearance = 3",
            "[appearance]\ntheme = 3\nas_system = \"yes\"\ngrid = \"hearts\"\nsize_percent = 5\n",
            "[appearance]\nsize_percent = 100000\ngrid = 7\n",
        ] {
            std::fs::write(&path, text).unwrap();
            assert_eq!(Settings::load(&path).0, Settings::default(), "{text}");
        }
        std::fs::write(&path, [0xFF, 0xFE, 0x00]).unwrap();
        assert_eq!(Settings::load(&path).0, Settings::default());
        // One wrong value does not take the others with it.
        let text = "[appearance]\ntheme = \"graphite\"\nsize_percent = \"big\"\n";
        std::fs::write(&path, text).unwrap();
        assert_eq!(Settings::load(&path).0.theme, "graphite");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_window_s_place_comes_back_beside_the_look() {
        let dir = folder("place");
        let path = dir.join("settings.toml");
        assert_eq!(Place::load(&path), Place::default());
        let place = Place {
            size: Some([1010.0, 640.0]),
            maximized: true,
            parts_list: false,
            property_pane: false,
            panels: [("parts".to_string(), 330.0)].into(),
        };
        let look = Settings {
            theme: "graphite".into(),
            ..Settings::default()
        };
        look.save(&path, false).unwrap();
        place.save(&path).unwrap();
        assert_eq!(Place::load(&path), place);
        assert_eq!(Settings::load(&path).0, look);
        // Neither takes what is the other's, nor what this SimF does not know.
        let text = std::fs::read_to_string(&path).unwrap();
        let text = text.replace("[window]\n", "[window]\nwide = 7\n");
        std::fs::write(&path, text).unwrap();
        Settings::default().save(&path, false).unwrap();
        assert_eq!(Place::load(&path), place);
        Place::default().save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("wide = 7"), "{text}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_damaged_place_is_left_out_value_by_value() {
        let dir = folder("place-damaged");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.toml");
        for text in [
            "[window",
            "window = 3",
            "[window]\nwidth = 1000\n",
            "[window]\nwidth = 0\nheight = 0\n",
            "[window]\nwidth = -900\nheight = 700\n",
            "[window]\nwidth = nan\nheight = 700\n",
            "[window]\nwidth = 9000000000\nheight = 700\n",
            "[window]\nmaximized = 1\nparts_list = \"no\"\npanels = 7\n",
            "[window.panels]\nparts = 0\ndrawer = inf\nproperties = \"wide\"\n",
        ] {
            std::fs::write(&path, text).unwrap();
            assert_eq!(Place::load(&path), Place::default(), "{text}");
        }
        let text = "[window]\nwidth = 3\nparts_list = false\n[window.panels]\nparts = -1\ndrawer = 300.5\n";
        std::fs::write(&path, text).unwrap();
        let place = Place {
            parts_list: false,
            panels: [("drawer".to_string(), 300.5)].into(),
            ..Place::default()
        };
        assert_eq!(Place::load(&path), place);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
