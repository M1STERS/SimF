//! Pictures of a schematic for documents: PNG and SVG files, drawn as the canvas draws it.
//!
//! The canvas's own code draws the sheet on a context without a window. An SVG file keeps
//! egui's shapes as shapes, so it stays sharp at any size. For a PNG file egui makes triangles
//! of them, as for the graphics card, and `paint` fills those.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;

use eframe::egui::epaint::{
    ClippedPrimitive, ClippedShape, ColorImage, ImageData, Mesh, Primitive, TextShape,
};
use eframe::egui::{self, Color32, Pos2, Rect, Shape, Stroke, Vec2};
use simf_schematic::{Catalog, Connectivity, Schematic, connect};

use crate::canvas;
use crate::theme::{self, Palette};

/// Points per grid unit: where the canvas's texts have the size they are designed for.
const SCALE: f32 = 20.0;

/// The room round the drawing, in grid units.
const MARGIN: f32 = 1.5;

/// Pixels per point of a PNG file: some 40 pixels for a grid unit, 300 dots per inch when a
/// grid unit is printed 3.4 mm wide.
const SHARPNESS: f32 = 2.0;

/// The most pixels a PNG file gets; a larger sheet is drawn less sharp.
const MOST_PIXELS: f32 = 40e6;

/// A drawn sheet.
pub struct Picture {
    shapes: Vec<ClippedShape>,
    size: Vec2,
    context: egui::Context,
    letters: ColorImage,
    sharpness: f32,
    paper: Color32,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Picture")
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

/// What the wires of `schematic` connect; a part that cannot be drawn has no pins.
fn connectivity(schematic: &Schematic, catalog: &Catalog) -> Connectivity {
    let pins: Vec<_> = schematic
        .parts
        .iter()
        .map(|p| (p.id, catalog.pins(p).unwrap_or_default()))
        .collect();
    connect(schematic, &pins).connectivity
}

/// The picture that holds the letters, from what egui says to put in it.
fn letters(deltas: &[egui::epaint::ImageDelta]) -> Option<ColorImage> {
    let mut whole: Option<ColorImage> = None;
    for delta in deltas {
        let ImageData::Color(part) = &delta.image;
        let Some([x, y]) = delta.pos else {
            whole = Some(ColorImage::clone(part));
            continue;
        };
        let whole = whole.as_mut()?;
        for (k, row) in part.pixels.chunks_exact(part.size[0]).enumerate() {
            let from = (y + k) * whole.size[0] + x;
            whole.pixels[from..from + row.len()].copy_from_slice(row);
        }
    }
    whole
}

/// Draws the whole of `schematic` in SimF's light colours, on white: for paper.
pub fn on_white(schematic: &Schematic, catalog: &Catalog) -> Option<Picture> {
    picture(schematic, catalog, theme::SIMF_LIGHT)
}

/// Draws the whole of `schematic` in `colors`. `None` if there is nothing on it.
pub(crate) fn picture(
    schematic: &Schematic,
    catalog: &Catalog,
    colors: Palette,
) -> Option<Picture> {
    let area = canvas::drawn(schematic, catalog)
        .into_iter()
        .reduce(Rect::union)?
        .expand(MARGIN);
    let size = (area.size() * SCALE).ceil();
    let sharpness = SHARPNESS.min((MOST_PIXELS / (size.x * size.y)).sqrt());
    let rect = Rect::from_min_size(Pos2::ZERO, size);
    let connectivity = connectivity(schematic, catalog);

    let context = egui::Context::default();
    theme::apply(&context);
    theme::wear(&context, colors, colors, false);
    let mut input = egui::RawInput {
        screen_rect: Some(rect),
        ..egui::RawInput::default()
    };
    if let Some(viewport) = input.viewports.get_mut(&input.viewport_id) {
        viewport.native_pixels_per_point = Some(sharpness);
    }
    let output = context.run_ui(input, |ui| {
        let layer = egui::LayerId::background();
        let painter = egui::Painter::new(ui.ctx().clone(), layer, rect);
        let offset = -area.min.to_vec2() * SCALE;
        canvas::draw_whole(&painter, offset, SCALE, schematic, catalog, &connectivity);
    });
    let letters = letters(
        output
            .textures_delta
            .set
            .get(&egui::TextureId::Managed(0))?,
    )?;
    let shapes = output.shapes.clone();
    output.drop_without_applying_deltas();
    Some(Picture {
        shapes,
        size,
        context,
        letters,
        sharpness,
        paper: colors.sheet,
    })
}

impl Picture {
    /// The picture as pixels.
    pub fn pixels(&self) -> ColorImage {
        let size = (self.size * self.sharpness).ceil();
        let mut image = ColorImage::filled([size.x as usize, size.y as usize], self.paper);
        let primitives = self.context.tessellate(self.shapes.clone(), self.sharpness);
        for ClippedPrimitive {
            clip_rect,
            primitive,
        } in &primitives
        {
            if let Primitive::Mesh(mesh) = primitive {
                paint(&mut image, mesh, *clip_rect, self.sharpness, &self.letters);
            }
        }
        image
    }

    /// The bytes of a PNG file.
    pub fn png(&self) -> std::io::Result<Vec<u8>> {
        png(&self.pixels())
    }

    /// The text of an SVG file.
    pub fn svg(&self) -> String {
        let (w, h) = (self.size.x, self.size.y);
        let mut out = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" \
             viewBox=\"0 0 {w} {h}\" font-family=\"Ubuntu, 'Segoe UI', Arial, sans-serif\" \
             stroke-linejoin=\"round\">\n"
        );
        for clipped in &self.shapes {
            svg_shape(&mut out, &clipped.shape);
        }
        out.push_str("</svg>\n");
        out
    }

    /// Writes the picture to `path`: an SVG file if its extension says so, otherwise a PNG
    /// file.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("svg"))
        {
            std::fs::write(path, self.svg())
        } else {
            std::fs::write(path, self.png()?)
        }
    }
}

/// `name="colour"`, with its opacity if it is not opaque.
fn svg_color(name: &str, color: Color32) -> String {
    if color.a() == 0 {
        return format!(" {name}=\"none\"");
    }
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    let mut text = format!(" {name}=\"#{r:02x}{g:02x}{b:02x}\"");
    if a < 255 {
        let _ = write!(text, " {name}-opacity=\"{:.3}\"", f32::from(a) / 255.0);
    }
    text
}

fn svg_stroke(stroke: Stroke) -> String {
    if stroke.width <= 0.0 || stroke.color.a() == 0 {
        return String::new();
    }
    format!(
        "{} stroke-width=\"{:.2}\"",
        svg_color("stroke", stroke.color),
        stroke.width
    )
}

fn svg_shape(out: &mut String, shape: &Shape) {
    // Writing to a `String` cannot fail.
    let _ = match shape {
        Shape::Vec(shapes) => {
            for shape in shapes {
                svg_shape(out, shape);
            }
            Ok(())
        }
        Shape::Circle(c) => writeln!(
            out,
            "<circle cx=\"{:.2}\" cy=\"{:.2}\" r=\"{:.2}\"{}{}/>",
            c.center.x,
            c.center.y,
            c.radius,
            svg_color("fill", c.fill),
            svg_stroke(c.stroke)
        ),
        Shape::LineSegment { points, stroke } => writeln!(
            out,
            "<line x1=\"{:.2}\" y1=\"{:.2}\" x2=\"{:.2}\" y2=\"{:.2}\"{}/>",
            points[0].x,
            points[0].y,
            points[1].x,
            points[1].y,
            svg_stroke(*stroke)
        ),
        Shape::Path(path) => {
            let mut points = String::new();
            for p in &path.points {
                let _ = write!(points, "{:.2},{:.2} ", p.x, p.y);
            }
            let color = match path.stroke.color {
                egui::epaint::ColorMode::Solid(color) => color,
                egui::epaint::ColorMode::UV(_) => Color32::TRANSPARENT,
            };
            writeln!(
                out,
                "<{} points=\"{}\"{}{}/>",
                if path.closed { "polygon" } else { "polyline" },
                points.trim_end(),
                svg_color("fill", path.fill),
                svg_stroke(Stroke::new(path.stroke.width, color))
            )
        }
        Shape::Rect(r) => {
            // The outline goes inside, outside or over the edge.
            let rect = match r.stroke_kind {
                egui::StrokeKind::Inside => r.rect.shrink(r.stroke.width / 2.0),
                egui::StrokeKind::Outside => r.rect.expand(r.stroke.width / 2.0),
                egui::StrokeKind::Middle => r.rect,
            };
            writeln!(
                out,
                "<rect x=\"{:.2}\" y=\"{:.2}\" width=\"{:.2}\" height=\"{:.2}\" rx=\"{}\"{}{}/>",
                rect.min.x,
                rect.min.y,
                rect.width(),
                rect.height(),
                r.corner_radius.nw,
                svg_color("fill", r.fill),
                svg_stroke(r.stroke)
            )
        }
        Shape::Text(text) => svg_text(out, text),
        // The canvas draws none of the others.
        _ => Ok(()),
    };
}

fn svg_text(out: &mut String, text: &TextShape) -> std::fmt::Result {
    let color = text.override_text_color.unwrap_or_else(|| {
        let own = text.galley.job.sections.first().map(|s| s.format.color);
        own.filter(|&c| c != Color32::PLACEHOLDER)
            .unwrap_or(text.fallback_color)
    });
    let size = (text.galley.job.sections.first()).map_or(12.0, |s| s.format.font_id.size);
    for row in &text.galley.rows {
        let (Some(first), Some(last)) = (row.glyphs.first(), row.glyphs.last()) else {
            continue;
        };
        let words: String = row.glyphs.iter().map(|g| g.chr).collect();
        let words = words
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        // The baseline's start, turned about the text's corner with it.
        let from = row.pos.to_vec2() + first.pos.to_vec2();
        let at = text.pos + egui::emath::Rot2::from_angle(text.angle) * from;
        let turn = if text.angle == 0.0 {
            String::new()
        } else {
            let degrees = text.angle.to_degrees();
            format!(
                " transform=\"rotate({degrees:.1} {:.2} {:.2})\"",
                at.x, at.y
            )
        };
        writeln!(
            out,
            "<text x=\"{:.2}\" y=\"{:.2}\" font-size=\"{size:.2}\" textLength=\"{:.2}\" \
             lengthAdjust=\"spacingAndGlyphs\" xml:space=\"preserve\"{}{turn}>{words}</text>",
            at.x,
            at.y,
            last.pos.x + last.advance_width - first.pos.x,
            svg_color("fill", color),
        )?;
    }
    Ok(())
}

/// Fills the triangles of `mesh`, whose colours and `letters` egui gives with their opacity
/// already in them.
fn paint(image: &mut ColorImage, mesh: &Mesh, clip: Rect, sharpness: f32, letters: &ColorImage) {
    /// Steps of a pixel to which corners are rounded, so that two triangles that share an edge
    /// agree on each pixel.
    const STEPS: f32 = 256.0;
    let [width, height] = image.size;
    let bound = |v: f32, most: usize| (v * sharpness).round().clamp(0.0, most as f32) as i64;
    let (x0, x1) = (bound(clip.min.x, width), bound(clip.max.x, width));
    let (y0, y1) = (bound(clip.min.y, height), bound(clip.max.y, height));
    for corners in mesh.indices.as_chunks::<3>().0 {
        let mut v = [0, 1, 2].map(|k| mesh.vertices[corners[k] as usize]);
        let mut p = v.map(|v| {
            let at = v.pos * sharpness * STEPS;
            [at.x.round() as i64, at.y.round() as i64]
        });
        let side = |a: [i64; 2], b: [i64; 2], c: [i64; 2]| {
            (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
        };
        let mut area = side(p[0], p[1], p[2]);
        if area == 0 {
            continue;
        }
        if area < 0 {
            v.swap(1, 2);
            p.swap(1, 2);
            area = -area;
        }
        let steps = STEPS as i64;
        let low = |k: usize| p.iter().map(|p| p[k]).min().unwrap_or(0).div_euclid(steps);
        let high = |k: usize| p.iter().map(|p| p[k]).max().unwrap_or(0).div_euclid(steps) + 1;
        // A pixel on an edge belongs to the triangle on one side of it only.
        let owns = |a: [i64; 2], b: [i64; 2]| b[1] < a[1] || (b[1] == a[1] && b[0] > a[0]);
        let bias = [
            i64::from(!owns(p[1], p[2])),
            i64::from(!owns(p[2], p[0])),
            i64::from(!owns(p[0], p[1])),
        ];
        let plain = v[0].color == v[1].color
            && v[1].color == v[2].color
            && v[0].uv == v[1].uv
            && v[1].uv == v[2].uv;
        let flat = plain.then(|| shade(&v, [1.0, 0.0, 0.0], letters));
        for y in low(1).max(y0)..high(1).min(y1) {
            for x in low(0).max(x0)..high(0).min(x1) {
                let at = [x * steps + steps / 2, y * steps + steps / 2];
                let w = [
                    side(p[1], p[2], at),
                    side(p[2], p[0], at),
                    side(p[0], p[1], at),
                ];
                if (0..3).any(|k| w[k] < bias[k]) {
                    continue;
                }
                let color =
                    flat.unwrap_or_else(|| shade(&v, w.map(|w| w as f32 / area as f32), letters));
                let pixel = &mut image.pixels[y as usize * width + x as usize];
                *pixel = theme::over(*pixel, color);
            }
        }
    }
}

/// The colour at a point of a triangle, by the weights of its corners.
fn shade(v: &[egui::epaint::Vertex; 3], w: [f32; 3], letters: &ColorImage) -> [f32; 4] {
    let mix = |of: &dyn Fn(usize) -> f32| w[0] * of(0) + w[1] * of(1) + w[2] * of(2);
    let own = [0, 1, 2, 3].map(|c| mix(&|k| f32::from(v[k].color.to_array()[c])));
    // The letters' picture, between its pixels.
    let [lw, lh] = letters.size;
    let x = (mix(&|k| v[k].uv.x) * lw as f32 - 0.5).clamp(0.0, lw as f32 - 1.0);
    let y = (mix(&|k| v[k].uv.y) * lh as f32 - 0.5).clamp(0.0, lh as f32 - 1.0);
    let (fx, fy) = (x.fract(), y.fract());
    let at = |dx: usize, dy: usize| {
        let x = (x as usize + dx).min(lw - 1);
        let y = (y as usize + dy).min(lh - 1);
        letters.pixels[y * lw + x].to_array()
    };
    let near = [at(0, 0), at(1, 0), at(0, 1), at(1, 1)];
    let part = [
        (1.0 - fx) * (1.0 - fy),
        fx * (1.0 - fy),
        (1.0 - fx) * fy,
        fx * fy,
    ];
    [0, 1, 2, 3].map(|c| {
        let texel: f32 = (0..4).map(|k| part[k] * f32::from(near[k][c])).sum();
        own[c] * texel / 255.0
    })
}

/// The bytes of a PNG file of an opaque picture.
///
/// Source: W3C, "Portable Network Graphics (PNG) Specification (Third Edition)", sections 5
/// and 11.
fn png(image: &ColorImage) -> std::io::Result<Vec<u8>> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |name: &[u8; 4], data: &[u8]| {
        let mut crc = flate2::Crc::new();
        crc.update(name);
        crc.update(data);
        out.extend((data.len() as u32).to_be_bytes());
        out.extend(name);
        out.extend(data);
        out.extend(crc.sum().to_be_bytes());
    };
    let [width, height] = image.size;
    let mut header = Vec::new();
    header.extend((width as u32).to_be_bytes());
    header.extend((height as u32).to_be_bytes());
    // Eight bits each of red, green and blue.
    header.extend([8, 2, 0, 0, 0]);
    chunk(b"IHDR", &header);
    let mut packed = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    for row in image.pixels.chunks_exact(width) {
        let mut line = vec![0]; // no filter
        line.extend(row.iter().flat_map(|c| [c.r(), c.g(), c.b()]));
        packed.write_all(&line)?;
    }
    chunk(b"IDAT", &packed.finish()?);
    chunk(b"IEND", &[]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::io::Read as _;

    use egui_kittest::Harness;
    use simf_schematic::Schematic;

    use super::*;

    fn example(name: &str) -> (Schematic, Catalog) {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/schematics");
        let text = std::fs::read_to_string(folder.join(name)).unwrap();
        let schematic = Schematic::parse(&text).unwrap();
        (schematic, Catalog::for_folder(&folder, &[]))
    }

    /// The graphics card (or its software driver) draws the same sheet with the canvas's code:
    /// the picture is the same, except for how edges are smoothed.
    #[test]
    fn a_png_looks_as_the_window_draws_it() {
        let (schematic, catalog) = example("rc_filter.simf");
        let picture = on_white(&schematic, &catalog).unwrap();
        let own = picture.pixels();
        let area = canvas::drawn(&schematic, &catalog)
            .into_iter()
            .reduce(Rect::union)
            .unwrap()
            .expand(MARGIN);
        let connectivity = connectivity(&schematic, &catalog);
        let mut h = Harness::builder()
            .with_size(picture.size)
            .with_pixels_per_point(picture.sharpness)
            .wgpu()
            .build_ui(move |ui| {
                theme::apply(ui.ctx());
                theme::wear(ui.ctx(), theme::SIMF_LIGHT, theme::SIMF_LIGHT, false);
                let layer = egui::LayerId::background();
                let rect = ui.ctx().content_rect();
                let painter = egui::Painter::new(ui.ctx().clone(), layer, rect);
                let offset = -area.min.to_vec2() * SCALE;
                canvas::draw_whole(&painter, offset, SCALE, &schematic, &catalog, &connectivity);
            });
        h.run();
        let card = h.render().unwrap();
        assert_eq!(
            [card.width() as usize, card.height() as usize],
            own.size,
            "the same size"
        );
        let (mut far, mut drawn) = (0, 0);
        for (a, b) in own.pixels.iter().zip(card.pixels()) {
            let away = (0..3).map(|c| a.to_array()[c].abs_diff(b.0[c])).max();
            far += usize::from(away > Some(48));
            drawn += usize::from(*a != picture.paper);
        }
        assert!(drawn > 5_000, "something is drawn: {drawn}");
        assert!(far * 50 < drawn, "{far} of {drawn} pixels differ");
    }

    /// Two triangles that share an edge cover each pixel of their square once, also those whose
    /// middle is on the edge, whichever corner each triangle begins with.
    #[test]
    fn triangles_leave_no_seam_and_no_pixel_twice() {
        let color = Color32::from_rgba_premultiplied(0, 0, 0, 128);
        let letters = ColorImage::filled([1, 1], Color32::WHITE);
        let all = Rect::from_min_size(Pos2::ZERO, Vec2::splat(10.0));
        for turn in 0..3 {
            let mut mesh = Mesh::default();
            for (x, y) in [(1.0, 1.0), (9.0, 1.0), (9.0, 9.0), (1.0, 9.0)] {
                mesh.colored_vertex(Pos2::new(x, y), color);
            }
            for mut corners in [[0, 1, 2], [0, 2, 3]] {
                corners.rotate_left(turn);
                let [a, b, c] = corners;
                mesh.add_triangle(a, b, c);
            }
            let mut image = ColorImage::filled([10, 10], Color32::WHITE);
            paint(&mut image, &mesh, all, 1.0, &letters);
            for y in 0..10 {
                for x in 0..10 {
                    let inside = (1..9).contains(&x) && (1..9).contains(&y);
                    // White under a black that lets half through: 127.
                    let want = if inside { 127 } else { 255 };
                    assert_eq!(image.pixels[y * 10 + x].r(), want, "{x} {y}, turn {turn}");
                }
            }
        }
    }

    /// Reads the file as the PNG specification has it, without the code that wrote it.
    #[test]
    fn a_png_file_holds_the_pixels() {
        let pixels = [
            Color32::RED,
            Color32::from_rgb(1, 2, 3),
            Color32::WHITE,
            Color32::BLACK,
            Color32::GREEN,
            Color32::from_rgb(250, 251, 252),
        ];
        let mut image = ColorImage::filled([3, 2], Color32::WHITE);
        image.pixels.copy_from_slice(&pixels);
        let bytes = png(&image).unwrap();
        let mut rest = bytes.strip_prefix(b"\x89PNG\r\n\x1a\n").unwrap();
        let mut chunks = Vec::new();
        while !rest.is_empty() {
            let n = u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize;
            // Annex D: CRC-32 over the name and the data, a bit at a time.
            let crc = !rest[4..8 + n].iter().fold(u32::MAX, |crc, &byte| {
                (0..8).fold(crc ^ u32::from(byte), |c, _| {
                    (c >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(c & 1))
                })
            });
            assert_eq!(rest[8 + n..12 + n], crc.to_be_bytes());
            chunks.push((&rest[4..8], &rest[8..8 + n]));
            rest = &rest[12 + n..];
        }
        let names: Vec<&[u8]> = chunks.iter().map(|c| c.0).collect();
        assert_eq!(names, [&b"IHDR"[..], b"IDAT", b"IEND"]);
        // 3 by 2, eight bits, colour type 2 (red, green, blue), no interlace.
        assert_eq!(chunks[0].1, [0, 0, 0, 3, 0, 0, 0, 2, 8, 2, 0, 0, 0]);
        let mut lines = Vec::new();
        flate2::read::ZlibDecoder::new(chunks[1].1)
            .read_to_end(&mut lines)
            .unwrap();
        let rows: Vec<u8> = pixels
            .chunks(3)
            .flat_map(|row| {
                let colors = row.iter().flat_map(|c| [c.r(), c.g(), c.b()]);
                std::iter::once(0).chain(colors)
            })
            .collect();
        assert_eq!(lines, rows);
    }

    #[test]
    fn an_svg_has_the_texts_as_texts_and_closes_what_it_opens() {
        let (mut schematic, catalog) = example("rc_filter.simf");
        let value = "a<b & \"c\">d";
        let part = schematic.parts.iter_mut().find(|p| p.name == "R1");
        part.unwrap().value = value.into();
        let svg = on_white(&schematic, &catalog).unwrap().svg();
        assert!(svg.contains(">R1</text>"), "{svg}");
        assert!(svg.contains("a&lt;b &amp; \"c\"&gt;d</text>"), "{svg}");
        assert_eq!(svg.matches("<text").count(), svg.matches("</text>").count());
        assert!(svg.starts_with("<svg ") && svg.ends_with("</svg>\n"));
        // Numbers that no reader takes.
        assert!(!svg.contains("NaN") && !svg.contains("inf"));
    }

    /// The window shows the segments of a display that is off: the picture too.
    #[test]
    fn a_display_has_its_dark_segments() {
        use simf_schematic::{Part, PartKind, Point};
        let mut schematic = Schematic::new();
        let kind = PartKind::Component("seven_segment".into());
        schematic.add_part(Part::new("DS1", kind, Point::new(0, 0)));
        let catalog = Catalog::new(Vec::new());
        let area = canvas::drawn(&schematic, &catalog)
            .into_iter()
            .reduce(Rect::union)
            .unwrap()
            .expand(MARGIN);
        let picture = on_white(&schematic, &catalog).unwrap();
        let image = picture.pixels();
        let at = |x: f32, y: f32| {
            let p = (Pos2::new(x, y) - area.min) * SCALE * picture.sharpness;
            image.pixels[p.y as usize * image.size[0] + p.x as usize]
        };
        // Inside segment a, and between a and g (`[lights]` of the component).
        assert_eq!(at(4.9, 0.81), theme::SIMF_LIGHT.line);
        assert_ne!(at(4.9, 1.5), theme::SIMF_LIGHT.line);
    }

    /// The room a text is taken to need holds what is drawn, in every size and with the widest
    /// letters, so that a picture does not cut it; and it is not much more.
    #[test]
    fn a_text_fits_in_the_room_it_is_given() {
        use simf_schematic::{Point, TextSize};
        let catalog = Catalog::new(Vec::new());
        for size in TextSize::ALL {
            for words in [
                "Proyecto II, equipo 4: ADC0808",
                "WMWMWM@%",
                "THE QUICK BROWN FOX 0123456789",
                "illicit jail, it: 'fits'",
                "Señal de 5 kΩ\nand a second line",
            ] {
                let mut schematic = Schematic::new();
                schematic.add_text(words, Point::new(3, -2), size);
                let (low, high) = schematic.texts[0].corners();
                let room =
                    Pos2::new(high.x as f32, high.y as f32) - Pos2::new(low.x as f32, low.y as f32);
                let picture = on_white(&schematic, &catalog).unwrap();
                let drawn = (picture.shapes.iter())
                    .find_map(|s| match &s.shape {
                        Shape::Text(text) => Some(text.galley.size() / SCALE),
                        _ => None,
                    })
                    .expect("the text");
                let said = format!("{words:?} {size:?}: {:?} in {room:?}", (drawn.x, drawn.y));
                assert!(drawn.x <= room.x && drawn.y <= room.y, "{said}");
                assert!(room.x <= 2.0 * drawn.x + 1.0, "{said}");
                assert!(room.y <= drawn.y + 1.0 + 0.3 * size.font() * 2.0, "{said}");
                let svg = picture.svg();
                assert_eq!(svg.matches("<text").count(), words.lines().count(), "{svg}");
            }
        }
    }

    #[test]
    fn an_empty_sheet_has_no_picture() {
        assert!(on_white(&Schematic::new(), &Catalog::new(Vec::new())).is_none());
    }
}
