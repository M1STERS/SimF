//! The colours of a theme: one field for each use. Everything that lists them (theme
//! files, the Appearance panel, the tests) reads [`ROLES`], made from the same list.

use eframe::egui::Color32;

/// How many traces a pane tells apart by colour.
pub const TRACE_COLORS: usize = 8;

/// One colour of a [`Palette`]: its name in a theme file, its name in the window, and
/// how to reach it.
#[derive(Clone, Copy)]
pub struct Role {
    /// Its name in a theme file (`sheet`).
    pub key: &'static str,
    /// Its name in the window (`Sheet`).
    pub title: &'static str,
    pub get: fn(&Palette) -> Color32,
    pub set: fn(&mut Palette, Color32),
}

macro_rules! palette {
    (
        $($(#[$doc:meta])* $field:ident: $title:literal,)*
        ; traces $($index:literal: $key:literal $trace:literal,)*
    ) => {
        /// The colours of a theme.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct Palette {
            $($(#[$doc])* pub $field: Color32,)*
            /// The traces of a pane, each told from the next by hue and lightness.
            pub traces: [Color32; TRACE_COLORS],
        }

        /// Every colour of a [`Palette`], in the order the window lists them.
        pub const ROLES: &[Role] = &[
            $(Role {
                key: stringify!($field),
                title: $title,
                get: |p| p.$field,
                set: |p, c| p.$field = c,
            },)*
            $(Role {
                key: $key,
                title: $trace,
                get: |p| p.traces[$index],
                set: |p, c| p.traces[$index] = c,
            },)*
        ];
    };
}

palette! {
    /// The sheet, the scope's screen, input fields.
    sheet: "Sheet",
    /// Panels and menus.
    chrome: "Panels",
    /// Raised surfaces: buttons, cards, windows.
    raised: "Buttons and cards",
    /// A raised surface under the pointer.
    raised_hover: "Buttons under the pointer",
    /// A raised surface being pressed.
    raised_active: "Buttons being pressed",
    /// Dividers between panels.
    line: "Dividers",
    /// The edges of fields and buttons.
    field_line: "Edges of fields and buttons",
    /// The dots of the sheet's grid.
    grid: "Grid",
    /// Text.
    text: "Text",
    /// Secondary text.
    weak: "Secondary text",
    /// Text that stands out: names in bold, a button being pressed.
    strong: "Text that stands out",
    /// Parts' symbols and their names.
    ink: "Symbols",
    /// Wires and junctions.
    wire: "Wires",
    /// Net labels.
    net_label: "Net labels",
    /// What you touch: the selection, the tool in use, knobs.
    touch: "What you touch",
    /// Behind the text of the main button.
    button: "Main button",
    /// The main button being pressed.
    button_deep: "Main button being pressed",
    /// Text on the main button.
    on_button: "Text on the main button",
    /// Behind something chosen: the tool in use, a selected row.
    touch_tint: "Behind what is chosen",
    /// What the circuit tells you: voltages, readings.
    told: "What the circuit tells",
    /// Currents written on the sheet.
    current: "Currents",
    /// Warnings.
    warn: "Warnings",
    /// Errors.
    error: "Errors",
    /// Something running: an oscilloscope's RUN/STOP key while it runs.
    running: "Running",
    /// Keywords in the Code tab. (Comments are `weak`, plain words `text`.)
    code_keyword: "Code: keywords",
    /// Types, lifetimes, a manifest's keys.
    code_type: "Code: types",
    /// Functions and macros.
    code_function: "Code: functions",
    /// Strings and characters.
    code_string: "Code: strings",
    /// Numbers and constants.
    code_number: "Code: numbers",
    /// `#include`, attributes, a manifest's tables.
    code_directive: "Code: directives",
    /// Behind the line the cursor is on.
    code_line: "Code: the cursor's line",
    /// Behind the match Find is on.
    code_match: "Code: the match Find is on",
    /// Behind the other matches.
    code_matches: "Code: the other matches",
    /// A line of code with an error.
    code_error_line: "Code: a line with an error",
    /// What is said beside a line with an error.
    code_error_tag: "Code: an error's text",
    /// A line of code with a warning.
    code_warn_line: "Code: a line with a warning",
    /// What is said beside a line with a warning.
    code_warn_tag: "Code: a warning's text",
    ; traces
    0: "trace_1" "Trace 1",
    1: "trace_2" "Trace 2",
    2: "trace_3" "Trace 3",
    3: "trace_4" "Trace 4",
    4: "trace_5" "Trace 5",
    5: "trace_6" "Trace 6",
    6: "trace_7" "Trace 7",
    7: "trace_8" "Trace 8",
}

/// The colour `0xRRGGBB`.
pub(super) const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// SimF's own look, and the default: the colours of its icon (an orange chip whose navy
/// screen shows a cyan signal). Written out one by one, so that no change elsewhere
/// moves them.
pub const SIMF: Palette = Palette {
    sheet: rgb(0x0C1017),
    chrome: rgb(0x131922),
    raised: rgb(0x1B2330),
    raised_hover: rgb(0x242F40),
    raised_active: rgb(0x2E3B50),
    line: rgb(0x273142),
    field_line: rgb(0x2C3748),
    grid: rgb(0x263142),
    text: rgb(0xE8EDF4),
    weak: rgb(0x93A0B4),
    strong: rgb(0xFFFFFF),
    ink: rgb(0xDDE5EF),
    wire: rgb(0xA9B6C8),
    net_label: rgb(0xA6C4EE),
    touch: rgb(0xFD9222),
    button: rgb(0xFD9222),
    button_deep: rgb(0xFC6A07),
    on_button: rgb(0x0C1017),
    touch_tint: rgb(0x3A2814),
    told: rgb(0x00EDFC),
    current: rgb(0x7CB8FF),
    warn: rgb(0xFFD45C),
    error: rgb(0xFF6B81),
    running: rgb(0x4CD964),
    code_keyword: rgb(0xB39DFF),
    code_type: rgb(0x5EA8FF),
    code_function: rgb(0xA6E3F2),
    code_string: rgb(0x8CF07A),
    code_number: rgb(0xFF9B6A),
    code_directive: rgb(0xFF7ED1),
    code_line: rgb(0x131A24),
    code_match: rgb(0x7A4A12),
    code_matches: rgb(0x3A2F1C),
    code_error_line: rgb(0x24151C),
    code_error_tag: rgb(0x3E1C27),
    code_warn_line: rgb(0x211D14),
    code_warn_tag: rgb(0x382E17),
    traces: [
        rgb(0x00EDFC),
        rgb(0xFFD45C),
        rgb(0xFF7ED1),
        rgb(0x8CF07A),
        rgb(0xB39DFF),
        rgb(0xFF9B6A),
        rgb(0x5EA8FF),
        rgb(0xF2F5F8),
    ],
};

/// A white sheet, with SimF's orange and cyan made darker so that they read on it.
pub const SIMF_LIGHT: Palette = Palette {
    sheet: rgb(0xFFFFFF),
    chrome: rgb(0xF3F6FA),
    raised: rgb(0xE8EDF4),
    raised_hover: rgb(0xDDE5EF),
    raised_active: rgb(0xCBD6E4),
    line: rgb(0xD3DBE6),
    field_line: rgb(0xB4C0D0),
    grid: rgb(0xC3CDDA),
    text: rgb(0x18202C),
    weak: rgb(0x4F5B6E),
    strong: rgb(0x000000),
    ink: rgb(0x1F2A3A),
    wire: rgb(0x46546A),
    net_label: rgb(0x2A5599),
    touch: rgb(0xA64B00),
    button: rgb(0xFD9222),
    button_deep: rgb(0xF07C05),
    on_button: rgb(0x0C1017),
    touch_tint: rgb(0xFFE9D2),
    told: rgb(0x006F7D),
    current: rgb(0x1F3F9E),
    warn: rgb(0x5F4700),
    error: rgb(0xB8203A),
    running: rgb(0x17702B),
    code_keyword: rgb(0x5B3FC4),
    code_type: rgb(0x1F5FB0),
    code_function: rgb(0x0B6678),
    code_string: rgb(0x2C6B1E),
    code_number: rgb(0xA03E10),
    code_directive: rgb(0xA02578),
    code_line: rgb(0xF0F4F9),
    code_match: rgb(0xFFB866),
    code_matches: rgb(0xFFE6C2),
    code_error_line: rgb(0xFDEBEE),
    code_error_tag: rgb(0xF9D5DB),
    code_warn_line: rgb(0xFBF3DC),
    code_warn_tag: rgb(0xF3E4B4),
    traces: [
        rgb(0x087F9C),
        rgb(0xB47F22),
        rgb(0xC5247F),
        rgb(0x298012),
        rgb(0x764CE6),
        rgb(0xC55028),
        rgb(0x3969C2),
        rgb(0x1A343B),
    ],
};

/// A deep blue sheet with pale lines, as a drawing copied on blue paper.
pub const BLUEPRINT: Palette = Palette {
    sheet: rgb(0x0B2A4A),
    chrome: rgb(0x0E2238),
    raised: rgb(0x17324F),
    raised_hover: rgb(0x1D3C5E),
    raised_active: rgb(0x28507A),
    line: rgb(0x264867),
    field_line: rgb(0x335A7D),
    grid: rgb(0x1E4A75),
    text: rgb(0xEAF2FB),
    weak: rgb(0xA9C1DA),
    strong: rgb(0xFFFFFF),
    ink: rgb(0xF2F8FF),
    wire: rgb(0xBCD6F0),
    net_label: rgb(0xFFE3A3),
    touch: rgb(0xFFB35C),
    button: rgb(0xFFB35C),
    button_deep: rgb(0xFF9A2E),
    on_button: rgb(0x0B2138),
    touch_tint: rgb(0x4A3A26),
    told: rgb(0x7DF0FF),
    current: rgb(0xA5B6FF),
    warn: rgb(0xFFE27A),
    error: rgb(0xFF9FAE),
    running: rgb(0x7BE88F),
    code_keyword: rgb(0xC9BBFF),
    code_type: rgb(0x8CC6FF),
    code_function: rgb(0xA8ECF7),
    code_string: rgb(0xA5F093),
    code_number: rgb(0xFFB692),
    code_directive: rgb(0xFFA6DE),
    code_line: rgb(0x10335A),
    code_match: rgb(0x7A5420),
    code_matches: rgb(0x3D4438),
    code_error_line: rgb(0x2E2A45),
    code_error_tag: rgb(0x4C2D45),
    code_warn_line: rgb(0x26384A),
    code_warn_tag: rgb(0x3F4538),
    traces: [
        rgb(0x81F8FF),
        rgb(0xF1E36A),
        rgb(0xFFA7E0),
        rgb(0x84E58A),
        rgb(0xD4B8F6),
        rgb(0xF2A47F),
        rgb(0x78AEED),
        rgb(0xFFFFF0),
    ],
};

/// Neutral greys: what you touch is blue, and what the circuit tells you is green.
pub const GRAPHITE: Palette = Palette {
    sheet: rgb(0x161616),
    chrome: rgb(0x1F1F1F),
    raised: rgb(0x2A2A2A),
    raised_hover: rgb(0x343434),
    raised_active: rgb(0x424242),
    line: rgb(0x383838),
    field_line: rgb(0x444444),
    grid: rgb(0x363636),
    text: rgb(0xEDEDED),
    weak: rgb(0xABABAB),
    strong: rgb(0xFFFFFF),
    ink: rgb(0xE2E2E2),
    wire: rgb(0xB4B4B4),
    net_label: rgb(0xB9C9DE),
    touch: rgb(0x6FC3FF),
    button: rgb(0x6FC3FF),
    button_deep: rgb(0x43A9F2),
    on_button: rgb(0x101010),
    touch_tint: rgb(0x1D3546),
    told: rgb(0x9BE86B),
    current: rgb(0xD99BFF),
    warn: rgb(0xFFD45C),
    error: rgb(0xFF8A94),
    running: rgb(0x4CD98A),
    code_keyword: rgb(0xC3AEFF),
    code_type: rgb(0x7CBCFF),
    code_function: rgb(0xA6E3E8),
    code_string: rgb(0xA9E58B),
    code_number: rgb(0xFFAE80),
    code_directive: rgb(0xFF9AD8),
    code_line: rgb(0x202020),
    code_match: rgb(0x2F5E80),
    code_matches: rgb(0x243B4B),
    code_error_line: rgb(0x2C1D1F),
    code_error_tag: rgb(0x45262A),
    code_warn_line: rgb(0x29251A),
    code_warn_tag: rgb(0x3D351D),
    traces: [
        rgb(0x9EED85),
        rgb(0xFFCA57),
        rgb(0xF394D9),
        rgb(0x5BC4EB),
        rgb(0xCDABFF),
        rgb(0xF29567),
        rgb(0x2ADBB7),
        rgb(0xFCF5EC),
    ],
};

/// Black, white and few strong colours: every text at 7:1 or more (WCAG's AAA).
pub const HIGH_CONTRAST: Palette = Palette {
    sheet: rgb(0x000000),
    chrome: rgb(0x000000),
    raised: rgb(0x141414),
    raised_hover: rgb(0x262626),
    raised_active: rgb(0x3A3A3A),
    line: rgb(0x8A8A8A),
    field_line: rgb(0xB0B0B0),
    grid: rgb(0x4A4A4A),
    text: rgb(0xFFFFFF),
    weak: rgb(0xD6D6D6),
    strong: rgb(0xFFFFFF),
    ink: rgb(0xFFFFFF),
    wire: rgb(0xE6E6E6),
    net_label: rgb(0xC6DEFF),
    touch: rgb(0xFFB000),
    button: rgb(0xFFB000),
    button_deep: rgb(0xFF9500),
    on_button: rgb(0x000000),
    touch_tint: rgb(0x2B1E00),
    told: rgb(0x00FFFF),
    current: rgb(0xA8C8FF),
    warn: rgb(0xFFF06A),
    error: rgb(0xFF9EAA),
    running: rgb(0x66FF7F),
    code_keyword: rgb(0xD0C2FF),
    code_type: rgb(0x9CCBFF),
    code_function: rgb(0xA8F4FF),
    code_string: rgb(0x9CFF8A),
    code_number: rgb(0xFFBC94),
    code_directive: rgb(0xFFA8E0),
    code_line: rgb(0x161616),
    code_match: rgb(0x664400),
    code_matches: rgb(0x2E2300),
    code_error_line: rgb(0x26080D),
    code_error_tag: rgb(0x3A0E16),
    code_warn_line: rgb(0x1F1A00),
    code_warn_tag: rgb(0x332B00),
    traces: [
        rgb(0x48FFF3),
        rgb(0xFFEF7F),
        rgb(0xFF95DE),
        rgb(0x87FB3F),
        rgb(0xD5B1F5),
        rgb(0xF29A6B),
        rgb(0x7EAFF6),
        rgb(0xFFFFF9),
    ],
};
