//! One file drawn: its text in egui's text field, with line numbers, the cursor's line
//! and what Find found behind it. What egui counts in characters becomes the bytes the
//! rest of `code` counts in, here only.

use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use eframe::egui::{
    self, Color32, FontId, Galley, Id, Pos2, Rect, Shape, Vec2,
    text::{ByteIndex, CCursor, CCursorRange, CharIndex, LayoutJob, LayoutSection, TextFormat},
    text_edit::TextEditState,
};

use super::file::{CodeFile, Mark};
use super::highlight::{Language, Token, highlight};
use crate::theme::{self, Palette};

/// A file of more lines than this is shown without colours: laying it out again at each
/// letter would be felt.
pub const COLOURED_LINES: usize = 5_000;

/// The size of the text, and the distance from one line to the next.
const FONT: f32 = 14.5;
const LINE: f32 = 22.0;
/// The room above the first line, and between the numbers and the text.
const TOP: i8 = 8;
const LEFT: i8 = 10;

/// The text field's id for the file `path`: each has its own cursor.
pub fn id(path: &Path) -> Id {
    Id::unique(("code", path))
}

/// The byte where the character `index` of `text` starts.
fn byte(text: &str, index: CharIndex) -> usize {
    text.char_indices()
        .nth(index.0)
        .map_or(text.len(), |(at, _)| at)
}

fn cursor(text: &str, byte: usize) -> CCursor {
    CCursor::new(text[..byte].chars().count())
}

fn format(colors: &Palette, token: Token) -> TextFormat {
    TextFormat {
        font_id: FontId::monospace(FONT),
        line_height: Some(LINE),
        color: match token {
            Token::Plain => colors.text,
            Token::Keyword => colors.code_keyword,
            Token::Type => colors.code_type,
            Token::Function => colors.code_function,
            Token::String => colors.code_string,
            Token::Number => colors.code_number,
            Token::Comment => colors.weak,
            Token::Directive => colors.code_directive,
        },
        ..TextFormat::default()
    }
}

/// `text` laid out on one row a line, its colours as `sections` say.
fn job(text: &str, sections: Vec<LayoutSection>) -> LayoutJob {
    LayoutJob {
        text: text.to_string(),
        sections,
        keep_trailing_whitespace: true,
        ..LayoutJob::default()
    }
}

/// What the row `row` is painted on: a marked line's colour, or that of the cursor's
/// (`here`).
fn line_fill(colors: &Palette, file: &CodeFile, row: usize, here: usize) -> Option<Color32> {
    match file.mark(row + 1) {
        Some((mark, _)) if mark.warning => Some(colors.code_warn_line),
        Some(_) => Some(colors.code_error_line),
        None => (row == here).then_some(colors.code_line),
    }
}

/// The text as a frame drew it, for what is drawn over it.
#[derive(Debug, Clone)]
pub struct Drawn {
    galley: Arc<Galley>,
    at: Pos2,
    /// The room the text shows in.
    pub clip: Rect,
    /// Where the pointer is, if it is over the text and over nothing on it.
    pub pointer: Option<Pos2>,
    /// Whether the text has the keys, or was just given them.
    pub focused: bool,
}

impl Drawn {
    /// Where the byte `at` of `text`, which is the text drawn, is: a line's height, and
    /// no width.
    pub fn place(&self, text: &str, at: usize) -> Rect {
        let rect = self.galley.pos_from_cursor(cursor(text, at));
        let rect = rect.translate(self.at.to_vec2());
        Rect::from_min_size(rect.left_top(), Vec2::new(0.0, LINE))
    }

    /// The byte of `text` nearest to the pointer, on a line that the pointer is on.
    pub fn under(&self, text: &str) -> Option<usize> {
        let at = self.pointer? - self.at;
        let inside = (0.0..self.galley.rows.len() as f32 * LINE).contains(&at.y);
        inside.then(|| byte(text, self.galley.cursor_from_pos(at).index))
    }
}

/// How a file is shown: what is kept from one frame to the next.
#[derive(Debug, Default)]
pub struct View {
    /// The text the colours are of, the theme they are of, and they.
    text: String,
    theme: Option<Palette>,
    sections: Vec<LayoutSection>,
    /// Whether the text has too many lines to be coloured.
    long: bool,
    /// Whether the text field had the keys at the end of the last frame.
    focused: bool,
    /// How many lines the room shows.
    pub page: usize,
}

impl View {
    /// Whether the file is too long to be coloured.
    pub fn is_long(&self) -> bool {
        self.long
    }

    /// Whether the cursor was in the text at the end of the last frame.
    pub fn had_focus(&self) -> bool {
        self.focused
    }

    /// Reads the colours of `text` again, if it is another text or another theme.
    fn colour(&mut self, colors: &Palette, text: &str, language: Language) {
        if self.theme == Some(*colors) && self.text == text && !self.sections.is_empty() {
            return;
        }
        self.theme = Some(*colors);
        self.text.clear();
        self.text.push_str(text);
        self.long = text.bytes().filter(|&b| b == b'\n').count() >= COLOURED_LINES;
        let language = if self.long { Language::Plain } else { language };
        self.sections = highlight(text, language)
            .into_iter()
            .map(|(range, token)| LayoutSection {
                leading_space: 0.0,
                byte_range: ByteIndex(range.start)..ByteIndex(range.end),
                format: format(colors, token),
            })
            .collect();
        if self.sections.is_empty() {
            // An empty text still has a line, as high as the others.
            self.sections.push(LayoutSection {
                leading_space: 0.0,
                byte_range: ByteIndex(0)..ByteIndex(0),
                format: format(colors, Token::Plain),
            });
        }
    }

    fn layout(&mut self, ui: &egui::Ui, text: &str, language: Language) -> Arc<Galley> {
        self.colour(&theme::of(ui.ctx()), text, language);
        ui.fonts_mut(|f| f.layout_job(job(text, self.sections.clone())))
    }

    /// Draws `file` in the room `ui` has, with `found` marked in it. `focus` gives it
    /// the keys.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        file: &mut CodeFile,
        found: &[Range<usize>],
        focus: bool,
    ) -> Drawn {
        let id = id(file.path());
        let language = file.language();
        let room = ui.available_rect_before_wrap();
        self.page = ((room.height() / LINE) as usize).max(2);
        let lines = file.text.bytes().filter(|&b| b == b'\n').count() + 1;
        let digits = lines.to_string().len().max(3) as f32;
        let digit = ui.fonts_mut(|f| f.glyph_width(&FontId::monospace(FONT), '0'));
        let gutter = Rect::from_min_size(
            room.min,
            Vec2::new((digit * digits + 24.0).round(), room.height()),
        );
        let mut inside = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_min_max(gutter.right_top(), room.max))
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        // egui forgets a selection while its field has no keys: it is given back.
        let has_focus = ui.memory(|m| m.has_focus(id));
        if file.moved || (has_focus && !self.focused) {
            let mut state = TextEditState::load(ui.ctx(), id).unwrap_or_default();
            state.cursor.set_char_range(Some(CCursorRange::two(
                cursor(&file.text, file.selection.start),
                cursor(&file.text, file.selection.end),
            )));
            state.store(ui.ctx(), id);
        }
        let (galley, at, clip, pointer) = egui::ScrollArea::both()
            .id_salt(id)
            .auto_shrink([false, false])
            .show(&mut inside, |ui| {
                let behind = ui.painter().add(Shape::Noop);
                let size = self.layout(ui, &file.text, language).size();
                // Room for what is typed at the end of the longest line, and to scroll
                // the last line up.
                let min = Vec2::new(
                    ui.available_width().max(size.x + 8.0 * digit),
                    ui.available_height()
                        .max(size.y + (room.height() / 2.0).round()),
                );
                let before = file.text.clone();
                let from = file.selection.clone();
                let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, _wrap: f32| {
                    self.layout(ui, text.as_str(), language)
                };
                let output = egui::TextEdit::multiline(&mut file.text)
                    .id(id)
                    .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                        left: LEFT,
                        top: TOP,
                        right: 0,
                        bottom: 0,
                    }))
                    .min_size(min)
                    .desired_width(f32::INFINITY)
                    .lock_focus(true)
                    .layouter(&mut layouter)
                    .show(ui);
                let name = format!("Code of {}", file.name());
                ui.ctx()
                    .accesskit_node_builder(id, |node| node.set_label(name));
                // Undo is the file's own (`history`): egui's would keep up to 100
                // copies of the text.
                let mut state = output.state;
                state.clear_undoer();
                self.focused = ui.memory(|m| m.has_focus(id));
                if (self.focused || output.response.changed())
                    && let Some(range) = state.cursor.char_range()
                {
                    let chars = range.as_sorted_char_range();
                    file.selection = byte(&file.text, chars.start)..byte(&file.text, chars.end);
                    file.cursor = byte(&file.text, range.primary.index);
                }
                if output.response.changed() {
                    file.typed(&before, from, ui.input(|i| i.time));
                }
                let at = output.galley_pos;
                if std::mem::take(&mut file.moved) {
                    let rect = output
                        .galley
                        .pos_from_cursor(cursor(&file.text, file.cursor))
                        .translate(at.to_vec2());
                    ui.scroll_to_rect(rect.expand2(Vec2::new(4.0 * digit, 2.0 * LINE)), None);
                }
                let marks = Self::marks(
                    &theme::of(ui.ctx()),
                    file,
                    found,
                    &output.galley,
                    at,
                    ui.clip_rect(),
                );
                ui.painter().set(behind, Shape::Vec(marks));
                Self::said(ui, file, &output.galley, at);
                let pointer = output.response.hover_pos();
                (output.galley, at, ui.clip_rect(), pointer)
            })
            .inner;
        Self::gutter(ui, gutter, file, &galley, at);
        if focus {
            // From the next frame on: this one's keys were for what had them (the Enter
            // of Go to line is not a new line here).
            ui.memory_mut(|m| m.request_focus(id));
            ui.ctx().request_repaint();
        }
        Drawn {
            galley,
            at,
            clip,
            pointer,
            focused: self.focused || focus,
        }
    }

    /// The rows of `galley`, at `at`, that show in `clip`.
    fn visible(galley: &Galley, at: Pos2, clip: Rect) -> Range<usize> {
        let above = |y: f32| galley.rows.partition_point(|r| at.y + r.pos.y <= y);
        above(clip.top()).saturating_sub(1)..above(clip.bottom())
    }

    /// What the last build said of the lines in sight, each beside its line; all of it
    /// under the pointer.
    fn said(ui: &mut egui::Ui, file: &CodeFile, galley: &Galley, at: Pos2) {
        let colors = theme::of(ui.ctx());
        for row in Self::visible(galley, at, ui.clip_rect()) {
            let Some((mark, message)) = file.mark(row + 1) else {
                continue;
            };
            let (color, tag) = if mark.warning {
                (colors.warn, colors.code_warn_tag)
            } else {
                (colors.error, colors.code_error_tag)
            };
            let placed = &galley.rows[row];
            let text =
                ui.painter()
                    .layout_no_wrap(message.to_string(), FontId::proportional(13.0), color);
            let left = at.x + placed.x_offset(CharIndex(usize::MAX)) + 28.0;
            let top = at.y + placed.pos.y + 1.0;
            let size = Vec2::new(text.size().x + 18.0, LINE - 2.0);
            let rect = Rect::from_min_size(Pos2::new(left, top), size);
            ui.painter().rect_filled(rect, 4.0, tag);
            let y = rect.center().y - text.size().y / 2.0;
            ui.painter().galley(Pos2::new(left + 9.0, y), text, color);
            let all: Vec<&str> = file
                .marks
                .iter()
                .filter(|m| m.line == row + 1)
                .filter_map(|m| m.message.as_deref())
                .collect();
            let response = ui.interact(
                rect,
                Id::unique(("said", file.path(), row)),
                egui::Sense::hover(),
            );
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, message));
            response.on_hover_text(all.join("\n"));
        }
    }

    /// What is painted behind the text: the marked lines and the cursor's, then the
    /// matches.
    fn marks(
        colors: &Palette,
        file: &CodeFile,
        found: &[Range<usize>],
        galley: &Galley,
        at: Pos2,
        clip: Rect,
    ) -> Vec<Shape> {
        let mut shapes = Vec::new();
        let fill = |rect: Rect, color: Color32| Shape::rect_filled(rect, 2.0, color);
        let here = super::edit::line_column(&file.text, file.cursor).0 - 1;
        let rows = Self::visible(galley, at, clip);
        let mut start = super::edit::line_start(&file.text, rows.start + 1);
        for row in rows {
            let top = at.y + galley.rows[row].pos.y;
            if let Some(color) = line_fill(colors, file, row, here) {
                shapes.push(fill(
                    Rect::from_min_max(
                        Pos2::new(clip.left(), top),
                        Pos2::new(clip.right(), top + LINE),
                    ),
                    color,
                ));
            }
            let line = file.text[start..].split('\n').next().unwrap_or_default();
            let end = start + line.len();
            let x = |byte: usize| {
                // The matches are of the text before this frame's typing: one may end
                // inside a letter now, until the next frame finds them again.
                let byte = file.text.floor_char_boundary(byte);
                let column = file.text[start..byte].chars().count();
                at.x + galley.rows[row].x_offset(CharIndex(column))
            };
            let first = found.partition_point(|m| m.end <= start);
            for m in found[first..].iter().take_while(|m| m.start < end) {
                let color = if *m == file.selection {
                    colors.code_match
                } else {
                    colors.code_matches
                };
                let rect = Rect::from_min_max(
                    Pos2::new(x(m.start.max(start)), top + 1.0),
                    Pos2::new(x(m.end.min(end)), top + LINE - 1.0),
                );
                shapes.push(fill(rect, color));
            }
            start = end + 1;
        }
        shapes
    }

    /// The line numbers, each on its line's row, whatever the text is scrolled to
    /// sideways.
    fn gutter(ui: &egui::Ui, gutter: Rect, file: &CodeFile, galley: &Galley, at: Pos2) {
        let colors = theme::of(ui.ctx());
        let painter = ui.painter_at(gutter);
        let here = super::edit::line_column(&file.text, file.cursor).0 - 1;
        for row in Self::visible(galley, at, gutter) {
            let top = at.y + galley.rows[row].pos.y;
            if let Some(fill) = line_fill(&colors, file, row, here) {
                let rect = Rect::from_x_y_ranges(gutter.x_range(), top..=top + LINE);
                painter.rect_filled(rect, 0.0, fill);
            }
            let color = match file.mark(row + 1) {
                Some((Mark { warning: true, .. }, _)) => colors.warn,
                Some(_) => colors.error,
                None if row == here => colors.text,
                None => colors.weak,
            };
            let number = (row + 1).to_string();
            let section = LayoutSection {
                leading_space: 0.0,
                byte_range: ByteIndex(0)..ByteIndex(number.len()),
                format: TextFormat {
                    color,
                    ..format(&colors, Token::Plain)
                },
            };
            let number = ui.fonts_mut(|f| f.layout_job(job(&number, vec![section])));
            let left = gutter.right() - 8.0 - number.size().x;
            painter.galley(Pos2::new(left, top), number, color);
        }
    }
}
