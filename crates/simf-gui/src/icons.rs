//! The window's icons, drawn as lines in a 24 × 24 box (no icon font), and the buttons
//! that carry them.
//!
//! Every button here reports its text to egui's accessibility tree, so a screen reader,
//! and the tests, find it by the same words a person reads (or by its tooltip's words
//! for one that shows an icon only).

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Response, Role, Sense, Shape, Stroke,
    StrokeKind, Ui, Vec2, WidgetInfo,
};

use crate::theme;

/// An icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    /// An arrow pointer.
    Select,
    /// A wire with a corner.
    Wire,
    /// A tag.
    Label,
    /// A capital T.
    Text,
    /// The ground symbol.
    Ground,
    /// A dot where wires join.
    Junction,
    /// A probe's tip.
    Probe,
    /// A turning arrow.
    Rotate,
    /// Two triangles facing each other across a line.
    Mirror,
    /// A bin.
    Delete,
    /// A triangle pointing right.
    Play,
    /// Two triangles pointing right (a run as fast as it can).
    Run,
    /// Two bars.
    Pause,
    /// A square.
    Stop,
    /// A magnifying glass.
    Search,
    /// A chevron pointing right (a closed list).
    Closed,
    /// A chevron pointing down (an open list).
    Open,
    /// A chevron pointing up.
    Up,
    /// An arrow turning back to the left.
    Undo,
    /// An arrow turning on to the right.
    Redo,
    /// Two slashes.
    Comment,
    /// An arrow leaving a box.
    OpenOutside,
    /// A cross.
    Close,
    /// A triangle with an exclamation mark.
    Warning,
    /// An octagon with a cross.
    Error,
}

/// A polyline in the 24 × 24 box; `true` closes it.
type Line = (&'static [(f32, f32)], bool);

/// The lines of `icon`, and the dots and filled shapes it has.
fn lines(icon: Icon) -> &'static [Line] {
    match icon {
        Icon::Warning => &[
            (&[(12.0, 3.0), (22.0, 20.0), (2.0, 20.0)], true),
            (&[(12.0, 9.0), (12.0, 14.0)], false),
            (&[(12.0, 16.4), (12.0, 17.6)], false),
        ],
        Icon::Error => &[
            (
                &[
                    (8.0, 2.0),
                    (16.0, 2.0),
                    (22.0, 8.0),
                    (22.0, 16.0),
                    (16.0, 22.0),
                    (8.0, 22.0),
                    (2.0, 16.0),
                    (2.0, 8.0),
                ],
                true,
            ),
            (&[(8.5, 8.5), (15.5, 15.5)], false),
            (&[(15.5, 8.5), (8.5, 15.5)], false),
        ],
        Icon::Select => &[(&[(6.0, 3.0), (18.0, 12.0), (12.0, 13.0), (9.0, 19.0)], true)],
        Icon::Wire => &[(
            &[(3.0, 18.0), (10.0, 18.0), (10.0, 6.0), (21.0, 6.0)],
            false,
        )],
        Icon::Label => &[(
            &[
                (3.0, 7.0),
                (14.0, 7.0),
                (19.0, 12.0),
                (14.0, 17.0),
                (3.0, 17.0),
            ],
            true,
        )],
        Icon::Text => &[
            (&[(5.0, 8.0), (5.0, 5.0), (19.0, 5.0), (19.0, 8.0)], false),
            (&[(12.0, 5.0), (12.0, 19.0)], false),
            (&[(9.0, 19.0), (15.0, 19.0)], false),
        ],
        Icon::Ground => &[
            (&[(12.0, 3.0), (12.0, 12.0)], false),
            (&[(5.0, 12.0), (19.0, 12.0)], false),
            (&[(8.0, 16.0), (16.0, 16.0)], false),
            (&[(11.0, 20.0), (13.0, 20.0)], false),
        ],
        Icon::Junction => &[
            (&[(3.0, 12.0), (21.0, 12.0)], false),
            (&[(12.0, 12.0), (12.0, 21.0)], false),
        ],
        Icon::Probe => &[
            (
                &[
                    (7.0, 4.0),
                    (17.0, 4.0),
                    (17.0, 11.0),
                    (12.0, 15.0),
                    (7.0, 11.0),
                ],
                true,
            ),
            (&[(12.0, 15.0), (12.0, 21.0)], false),
        ],
        Icon::Rotate => &[(&[(20.0, 4.0), (20.0, 9.0), (15.0, 9.0)], false)],
        Icon::Mirror => &[
            (&[(12.0, 3.0), (12.0, 21.0)], false),
            (&[(3.0, 7.0), (8.0, 12.0), (3.0, 17.0)], true),
            (&[(21.0, 7.0), (16.0, 12.0), (21.0, 17.0)], true),
        ],
        Icon::Delete => &[
            (&[(4.0, 7.0), (20.0, 7.0)], false),
            (&[(9.0, 7.0), (9.0, 4.0), (15.0, 4.0), (15.0, 7.0)], false),
            (&[(6.0, 7.0), (7.0, 20.0), (17.0, 20.0), (18.0, 7.0)], false),
        ],
        Icon::Search => &[(&[(15.0, 15.0), (20.0, 20.0)], false)],
        Icon::Closed => &[(&[(9.0, 6.0), (15.0, 12.0), (9.0, 18.0)], false)],
        Icon::Open => &[(&[(6.0, 9.0), (12.0, 15.0), (18.0, 9.0)], false)],
        Icon::Up => &[(&[(6.0, 15.0), (12.0, 9.0), (18.0, 15.0)], false)],
        Icon::Undo => &[
            (&[(9.0, 5.0), (4.0, 10.0), (9.0, 15.0)], false),
            (
                &[
                    (4.0, 10.0),
                    (15.0, 10.0),
                    (19.0, 12.0),
                    (20.0, 16.0),
                    (20.0, 19.0),
                ],
                false,
            ),
        ],
        Icon::Redo => &[
            (&[(15.0, 5.0), (20.0, 10.0), (15.0, 15.0)], false),
            (
                &[
                    (20.0, 10.0),
                    (9.0, 10.0),
                    (5.0, 12.0),
                    (4.0, 16.0),
                    (4.0, 19.0),
                ],
                false,
            ),
        ],
        Icon::Comment => &[
            (&[(11.0, 4.0), (5.0, 20.0)], false),
            (&[(19.0, 4.0), (13.0, 20.0)], false),
        ],
        Icon::Close => &[
            (&[(6.0, 6.0), (18.0, 18.0)], false),
            (&[(18.0, 6.0), (6.0, 18.0)], false),
        ],
        Icon::OpenOutside => &[
            (
                &[
                    (11.0, 5.0),
                    (4.0, 5.0),
                    (4.0, 20.0),
                    (19.0, 20.0),
                    (19.0, 13.0),
                ],
                false,
            ),
            (&[(14.0, 4.0), (20.0, 4.0), (20.0, 10.0)], false),
            (&[(20.0, 4.0), (11.0, 13.0)], false),
        ],
        Icon::Play | Icon::Run | Icon::Pause | Icon::Stop => &[],
    }
}

/// Draws `icon` in `rect` (a square) in `color`.
pub fn paint(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    painter.extend(shapes(rect, icon, color));
}

/// The shapes of `icon` in `rect` (a square) in `color`.
fn shapes(rect: Rect, icon: Icon, color: Color32) -> Vec<Shape> {
    let unit = rect.width() / 24.0;
    let at = |(x, y): (f32, f32)| rect.min + Vec2::new(x, y) * unit;
    let stroke = Stroke::new((1.8 * unit).max(1.2), color);
    let mut out = Vec::new();
    for (points, closed) in lines(icon) {
        let points: Vec<Pos2> = points.iter().map(|&p| at(p)).collect();
        out.push(if *closed {
            Shape::closed_line(points, stroke)
        } else {
            Shape::line(points, stroke)
        });
    }
    let bar = |from: (f32, f32), to: (f32, f32), radius: u8| {
        Shape::rect_filled(
            Rect::from_min_max(at(from), at(to)),
            CornerRadius::same(radius),
            color,
        )
    };
    match icon {
        Icon::Junction => out.push(Shape::circle_filled(at((12.0, 12.0)), 3.2 * unit, color)),
        Icon::Rotate => {
            // Most of a circle, open at the top right where the arrow is.
            let center = at((12.0, 12.0));
            let points: Vec<Pos2> = (0..=28)
                .map(|k| {
                    let angle = (-40.0 + 300.0 * k as f32 / 28.0f32).to_radians();
                    center + Vec2::new(angle.cos(), -angle.sin()) * 8.0 * unit
                })
                .collect();
            out.push(Shape::line(points, stroke));
        }
        Icon::Search => out.push(Shape::circle_stroke(at((10.5, 10.5)), 6.5 * unit, stroke)),
        Icon::Play => out.push(Shape::convex_polygon(
            vec![at((7.0, 4.0)), at((20.0, 12.0)), at((7.0, 20.0))],
            color,
            Stroke::NONE,
        )),
        Icon::Run => {
            for x in [3.0, 12.0] {
                out.push(Shape::convex_polygon(
                    vec![at((x, 5.0)), at((x + 9.0, 12.0)), at((x, 19.0))],
                    color,
                    Stroke::NONE,
                ));
            }
        }
        Icon::Pause => {
            out.push(bar((7.0, 5.0), (10.5, 19.0), 1));
            out.push(bar((13.5, 5.0), (17.0, 19.0), 1));
        }
        Icon::Stop => out.push(bar((6.0, 6.0), (18.0, 18.0), 2)),
        _ => {}
    }
    out
}

/// How a button looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// No fill until the pointer is over it: tools and small actions.
    Quiet,
    /// Orange: the one thing to do next (Play).
    Primary,
    /// An orange edge: a second choice beside the primary one (Run beside Play).
    Outlined,
}

/// The side of an icon in a button, in points.
const ICON: f32 = 18.0;
/// A button's height.
const HEIGHT: f32 = 36.0;

/// A [`button`] with `text`, as wide as it would be with the longest of `texts`: one whose
/// words change stays where it is, and so does what is beside it.
pub fn steady_button(ui: &mut Ui, icon: Icon, text: &str, texts: &[&str], look: Look) -> Response {
    sized_button(ui, icon, Some(text), texts, text, look, false)
}

/// A button with `icon` and, if given, `text` beside it. `chosen` marks the tool in use.
/// Without text, `name` is what it reports (and should be its tooltip too).
pub fn button(
    ui: &mut Ui,
    icon: Icon,
    text: Option<&str>,
    name: &str,
    look: Look,
    chosen: bool,
) -> Response {
    sized_button(ui, icon, text, &[], name, look, chosen)
}

fn sized_button(
    ui: &mut Ui,
    icon: Icon,
    text: Option<&str>,
    texts: &[&str],
    name: &str,
    look: Look,
    chosen: bool,
) -> Response {
    let colors = theme::of(ui.ctx());
    let enabled = ui.is_enabled();
    let font = match look {
        Look::Quiet => FontId::proportional(14.5),
        Look::Primary | Look::Outlined => theme::bold_font(14.5),
    };
    let lay = |t: &str| {
        ui.painter()
            .layout_no_wrap(t.to_string(), font.clone(), Color32::PLACEHOLDER)
    };
    let galley = text.map(lay);
    let widest = texts.iter().map(|t| lay(t).size().x).fold(0.0, f32::max);
    let pad = 10.0;
    let width = match &galley {
        Some(g) => pad + ICON + 8.0 + g.size().x.max(widest) + pad + 2.0,
        None => HEIGHT,
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, HEIGHT), Sense::click());
    response
        .widget_info(|| WidgetInfo::selected(Role::Button, enabled, chosen, text.unwrap_or(name)));
    if ui.is_rect_visible(rect) {
        let hovered = response.hovered() && enabled;
        let pressed = response.is_pointer_button_down_on() && enabled;
        let (fill, edge, ink) = match look {
            Look::Primary => (
                if pressed {
                    colors.button_deep
                } else {
                    colors.button
                },
                Stroke::NONE,
                colors.on_button,
            ),
            Look::Outlined => (
                if hovered {
                    colors.touch_tint
                } else {
                    Color32::TRANSPARENT
                },
                Stroke::new(1.5, colors.touch),
                colors.touch,
            ),
            Look::Quiet if chosen => (
                colors.touch_tint,
                Stroke::new(1.0, colors.touch),
                colors.touch,
            ),
            Look::Quiet => (
                if pressed {
                    colors.raised_active
                } else if hovered {
                    colors.raised_hover
                } else {
                    Color32::TRANSPARENT
                },
                Stroke::NONE,
                colors.ink,
            ),
        };
        let fade = |c: Color32| if enabled { c } else { c.gamma_multiply(0.4) };
        let painter = ui.painter();
        painter.rect(
            rect,
            CornerRadius::same(8),
            fade(fill),
            Stroke::new(edge.width, fade(edge.color)),
            StrokeKind::Inside,
        );
        if response.has_focus() {
            painter.rect_stroke(
                rect.expand(2.0),
                CornerRadius::same(10),
                Stroke::new(2.0, colors.told),
                StrokeKind::Outside,
            );
        }
        let icon_rect = match &galley {
            Some(_) => Rect::from_min_size(
                Pos2::new(rect.min.x + pad, rect.center().y - ICON / 2.0),
                Vec2::splat(ICON),
            ),
            None => Rect::from_center_size(rect.center(), Vec2::splat(ICON)),
        };
        paint(painter, icon_rect, icon, fade(ink));
        if let Some(galley) = galley {
            let at = Pos2::new(
                icon_rect.max.x + 8.0,
                rect.center().y - galley.size().y / 2.0,
            );
            painter.galley(at, galley, fade(ink));
        }
    }
    response
}

/// A small button of a bar, with `icon` alone; it reports `name`.
pub fn small(ui: &mut Ui, icon: Icon, name: &str) -> Response {
    square(ui, icon, name, 28.0)
}

/// A [`small`] button for a row of text; `name` is its tooltip too.
pub fn tiny(ui: &mut Ui, icon: Icon, name: &str) -> Response {
    square(ui, icon, name, 20.0).on_hover_text(name)
}

/// A square button `side` points wide.
fn square(ui: &mut Ui, icon: Icon, name: &str, side: f32) -> Response {
    let colors = theme::of(ui.ctx());
    let enabled = ui.is_enabled();
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, name));
    if ui.is_rect_visible(rect) {
        let look = ui.style().interact(&response);
        let ink = if enabled {
            colors.ink
        } else {
            colors.ink.gamma_multiply(0.4)
        };
        ui.painter().rect(
            rect,
            look.corner_radius,
            look.weak_bg_fill,
            look.bg_stroke,
            StrokeKind::Inside,
        );
        let drawing = Rect::from_center_size(rect.center(), Vec2::splat(side * 16.0 / 28.0));
        paint(ui.painter(), drawing, icon, ink);
    }
    response
}

/// A thin vertical line between groups of buttons.
pub fn divider(ui: &mut Ui) {
    let colors = theme::of(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(Vec2::new(13.0, 28.0), Sense::hover());
    ui.painter().line_segment(
        [rect.center_top(), rect.center_bottom()],
        Stroke::new(1.0, colors.line),
    );
}

/// A row title in a list: a chevron and `text`, clicked to open or close it. Returns
/// whether it was clicked.
pub fn section(ui: &mut Ui, text: &str, count: Option<usize>, open: bool) -> bool {
    let colors = theme::of(ui.ctx());
    let enabled = ui.is_enabled();
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 28.0), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, open, text));
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        if response.hovered() {
            painter.rect_filled(rect, CornerRadius::same(6), colors.raised);
        }
        let chevron = Rect::from_min_size(
            Pos2::new(rect.min.x + 4.0, rect.center().y - 7.0),
            Vec2::splat(14.0),
        );
        paint(
            painter,
            chevron,
            if open { Icon::Open } else { Icon::Closed },
            colors.weak,
        );
        painter.text(
            Pos2::new(chevron.max.x + 6.0, rect.center().y),
            Align2::LEFT_CENTER,
            text,
            theme::bold_font(13.0),
            colors.weak,
        );
        if let Some(n) = count {
            painter.text(
                Pos2::new(rect.max.x - 8.0, rect.center().y),
                Align2::RIGHT_CENTER,
                n.to_string(),
                FontId::proportional(12.5),
                colors.weak,
            );
        }
    }
    response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Icon; 25] = [
        Icon::Warning,
        Icon::Error,
        Icon::Select,
        Icon::Wire,
        Icon::Label,
        Icon::Text,
        Icon::Ground,
        Icon::Junction,
        Icon::Probe,
        Icon::Rotate,
        Icon::Mirror,
        Icon::Delete,
        Icon::Play,
        Icon::Run,
        Icon::Pause,
        Icon::Stop,
        Icon::Search,
        Icon::Closed,
        Icon::Open,
        Icon::Up,
        Icon::Undo,
        Icon::Redo,
        Icon::Comment,
        Icon::OpenOutside,
        Icon::Close,
    ];

    #[test]
    fn every_icon_stays_inside_its_box() {
        for icon in ALL {
            for (points, _) in lines(icon) {
                for &(x, y) in *points {
                    assert!(
                        (0.0..=24.0).contains(&x) && (0.0..=24.0).contains(&y),
                        "{icon:?}: ({x}, {y}) outside the 24 × 24 box"
                    );
                }
            }
        }
    }

    #[test]
    fn every_icon_draws_something() {
        let square = Rect::from_min_size(Pos2::ZERO, Vec2::splat(24.0));
        for icon in ALL {
            assert!(!shapes(square, icon, Color32::WHITE).is_empty(), "{icon:?}");
        }
    }
}
