//! Core annotation data model, normalized coordinate mapping, and PNG
//! rasterization for the GPUI image lightbox overlay.

use image::{ImageFormat, Rgba, RgbaImage};
use std::path::{Path, PathBuf};

/// Drawing tool active in the lightbox annotation overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnnotationTool {
    Rect,
    Ellipse,
    Arrow,
    Brush,
}

/// Curated high-contrast annotation stroke and badge colors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnnotationColor {
    Red,
    Amber,
    Green,
    Sky,
    Violet,
    White,
}

impl AnnotationColor {
    pub const ALL: [Self; 6] = [
        Self::Red,
        Self::Amber,
        Self::Green,
        Self::Sky,
        Self::Violet,
        Self::White,
    ];

    /// RGBA8 color value for rasterization and UI swatches.
    pub const fn rgba(self) -> [u8; 4] {
        match self {
            Self::Red => [239, 68, 68, 255],     // #ef4444
            Self::Amber => [245, 158, 11, 255],  // #f59e0b
            Self::Green => [34, 197, 94, 255],   // #22c55e
            Self::Sky => [56, 189, 248, 255],    // #38bdf8 (Glacier-adjacent)
            Self::Violet => [168, 85, 247, 255], // #a855f7
            Self::White => [255, 255, 255, 255], // #ffffff
        }
    }

    /// Foreground ink color for text/digits rendered on top of this badge color.
    pub const fn badge_ink(self) -> [u8; 4] {
        match self {
            Self::White | Self::Amber | Self::Sky => [17, 24, 39, 255],
            Self::Red | Self::Green | Self::Violet => [255, 255, 255, 255],
        }
    }

    /// Packed 0xRRGGBB hex value for GPUI `rgb(...)`.
    pub const fn hex(self) -> u32 {
        let [r, g, b, _] = self.rgba();
        ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
    }

    /// Packed 0xRRGGBB hex value for badge foreground text.
    pub const fn badge_ink_hex(self) -> u32 {
        let [r, g, b, _] = self.badge_ink();
        ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Red => "Red",
            Self::Amber => "Amber",
            Self::Green => "Green",
            Self::Sky => "Sky",
            Self::Violet => "Violet",
            Self::White => "White",
        }
    }
}

/// Point in normalized image coordinates, clamped to `[0.0, 1.0]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NormPoint {
    pub x: f32,
    pub y: f32,
}

impl NormPoint {
    pub fn new(x: f32, y: f32) -> Self {
        Self {
            x: x.clamp(0.0, 1.0),
            y: y.clamp(0.0, 1.0),
        }
    }
}

/// Converts a screen-space pointer coordinate into normalized `[0.0, 1.0]` image
/// coordinates given the rendered image bounds `(origin_x, origin_y, width, height)`.
pub fn screen_to_normalized(
    px: f32,
    py: f32,
    origin_x: f32,
    origin_y: f32,
    width: f32,
    height: f32,
) -> NormPoint {
    if width <= f32::EPSILON || height <= f32::EPSILON {
        return NormPoint::new(0.0, 0.0);
    }
    NormPoint::new((px - origin_x) / width, (py - origin_y) / height)
}

/// Projects a normalized `[0.0, 1.0]` point back into screen-space coordinates
/// for the given rendered image bounds.
pub fn normalized_to_screen(
    pt: NormPoint,
    origin_x: f32,
    origin_y: f32,
    width: f32,
    height: f32,
) -> (f32, f32) {
    (origin_x + pt.x * width, origin_y + pt.y * height)
}

/// Projects a normalized `[0.0, 1.0]` point into pixel coordinates on a raster
/// image of `(img_width, img_height)`.
pub fn normalized_to_pixel(pt: NormPoint, img_width: u32, img_height: u32) -> (f32, f32) {
    let max_x = img_width.saturating_sub(1) as f32;
    let max_y = img_height.saturating_sub(1) as f32;
    (pt.x.clamp(0.0, 1.0) * max_x, pt.y.clamp(0.0, 1.0) * max_y)
}

/// Shape geometry stored in normalized image coordinates.
#[derive(Clone, Debug, PartialEq)]
pub enum AnnotationGeometry {
    Rect { start: NormPoint, end: NormPoint },
    Ellipse { start: NormPoint, end: NormPoint },
    Arrow { start: NormPoint, end: NormPoint },
    Brush { points: Vec<NormPoint> },
}

impl AnnotationGeometry {
    /// Deterministic normalized anchor position for the region's numbered badge.
    pub fn badge_anchor(&self) -> NormPoint {
        match self {
            Self::Rect { start, end } | Self::Ellipse { start, end } => {
                NormPoint::new(start.x.min(end.x), start.y.min(end.y))
            }
            Self::Arrow { start, .. } => *start,
            Self::Brush { points } => points
                .first()
                .copied()
                .unwrap_or_else(|| NormPoint::new(0.0, 0.0)),
        }
    }
}

/// A single annotated region with its color, normalized geometry, and optional note.
#[derive(Clone, Debug, PartialEq)]
pub struct AnnotationRegion {
    pub id: u64,
    pub color: AnnotationColor,
    pub geometry: AnnotationGeometry,
    pub note: String,
}

/// Undo/redo-capable collection of annotated regions with sequential 1-based numbering.
#[derive(Clone, Debug, Default)]
pub struct AnnotationDocument {
    regions: Vec<AnnotationRegion>,
    undo_stack: Vec<Vec<AnnotationRegion>>,
    redo_stack: Vec<Vec<AnnotationRegion>>,
    next_id: u64,
}

impl AnnotationDocument {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn regions(&self) -> &[AnnotationRegion] {
        &self.regions
    }

    pub fn is_empty(&self) -> bool {
        self.regions.is_empty()
    }

    pub fn len(&self) -> usize {
        self.regions.len()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Returns the 1-based sequential badge number for `id`, updating
    /// automatically when earlier regions are deleted or undone.
    pub fn badge_number(&self, id: u64) -> Option<usize> {
        self.regions
            .iter()
            .position(|region| region.id == id)
            .map(|idx| idx + 1)
    }

    /// Appends a new region and records an undo snapshot.
    pub fn push_region(&mut self, color: AnnotationColor, geometry: AnnotationGeometry) -> u64 {
        self.undo_stack.push(self.regions.clone());
        self.redo_stack.clear();
        self.next_id += 1;
        let id = self.next_id;
        self.regions.push(AnnotationRegion {
            id,
            color,
            geometry,
            note: String::new(),
        });
        id
    }

    /// Removes a region by `id`, automatically renumbering subsequent regions.
    pub fn delete_region(&mut self, id: u64) -> bool {
        let Some(pos) = self.regions.iter().position(|r| r.id == id) else {
            return false;
        };
        self.undo_stack.push(self.regions.clone());
        self.redo_stack.clear();
        self.regions.remove(pos);
        true
    }

    /// Updates the text note for `id` in place.
    pub fn set_note(&mut self, id: u64, note: String) {
        if let Some(region) = self.regions.iter_mut().find(|r| r.id == id) {
            region.note = note;
        }
    }

    /// Clears all regions if non-empty, recording an undo snapshot.
    pub fn clear(&mut self) -> bool {
        if self.regions.is_empty() {
            return false;
        }
        self.undo_stack.push(self.regions.clone());
        self.redo_stack.clear();
        self.regions.clear();
        true
    }

    /// Reverts the last structural change (add/delete/clear).
    pub fn undo(&mut self) -> bool {
        let Some(previous) = self.undo_stack.pop() else {
            return false;
        };
        self.redo_stack
            .push(std::mem::replace(&mut self.regions, previous));
        true
    }

    /// Re-applies the most recently undone structural change.
    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        self.undo_stack
            .push(std::mem::replace(&mut self.regions, next));
        true
    }
}

/// Formats non-empty per-region notes with their sequential 1-based badge numbers
/// for inclusion in the outgoing composer prompt.
pub fn format_region_notes(regions: &[AnnotationRegion]) -> Option<String> {
    let lines: Vec<String> = regions
        .iter()
        .enumerate()
        .filter_map(|(idx, region)| {
            let trimmed = region.note.trim();
            (!trimmed.is_empty()).then(|| format!("[{}] {}", idx + 1, trimmed))
        })
        .collect();
    if lines.is_empty() {
        None
    } else {
        Some(lines.join("\n"))
    }
}

/// Appends formatted annotation notes to an existing composer draft cleanly.
pub fn append_annotation_notes(draft: &str, notes: &str) -> String {
    let notes = notes.trim();
    if notes.is_empty() {
        return draft.to_owned();
    }
    if draft.trim().is_empty() {
        return notes.to_owned();
    }
    let sep = if draft.ends_with("\n\n") {
        ""
    } else if draft.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    format!("{draft}{sep}{notes}")
}

/// Converts raw BGRA8 pixels (such as GPUI `RenderImage` frames) into an `RgbaImage`.
pub fn bgra_to_rgba_image(width: u32, height: u32, bgra: &[u8]) -> Result<RgbaImage, String> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| "Image dimensions overflow".to_owned())?;
    if bgra.len() < expected {
        return Err("Image pixel buffer is smaller than its dimensions".to_owned());
    }
    let mut rgba = Vec::with_capacity(expected);
    for chunk in bgra[..expected].as_chunks::<4>().0 {
        rgba.extend_from_slice(&[chunk[2], chunk[1], chunk[0], chunk[3]]);
    }
    RgbaImage::from_raw(width, height, rgba)
        .ok_or_else(|| "Failed to construct RGBA image buffer".to_owned())
}

/// Rasterizes all annotation shapes and numbered badges onto a clone of `base`.
/// Never mutates `base`.
pub fn rasterize_annotations(base: &RgbaImage, regions: &[AnnotationRegion]) -> RgbaImage {
    let mut out = base.clone();
    let (w, h) = out.dimensions();
    if w == 0 || h == 0 || regions.is_empty() {
        return out;
    }

    let min_dim = w.min(h) as f32;
    let stroke_width = (min_dim * 0.0055).clamp(2.5, 10.0);
    let badge_radius = (min_dim * 0.022).clamp(11.0, 26.0);

    // Draw all shapes first so numbered badges sit cleanly on top.
    for region in regions {
        let color = region.color.rgba();
        match &region.geometry {
            AnnotationGeometry::Rect { start, end } => {
                let (x0, y0) = normalized_to_pixel(*start, w, h);
                let (x1, y1) = normalized_to_pixel(*end, w, h);
                let left = x0.min(x1);
                let right = x0.max(x1);
                let top = y0.min(y1);
                let bottom = y0.max(y1);
                draw_segment(&mut out, left, top, right, top, stroke_width, color);
                draw_segment(&mut out, right, top, right, bottom, stroke_width, color);
                draw_segment(&mut out, right, bottom, left, bottom, stroke_width, color);
                draw_segment(&mut out, left, bottom, left, top, stroke_width, color);
            }
            AnnotationGeometry::Ellipse { start, end } => {
                let (x0, y0) = normalized_to_pixel(*start, w, h);
                let (x1, y1) = normalized_to_pixel(*end, w, h);
                let cx = (x0 + x1) * 0.5;
                let cy = (y0 + y1) * 0.5;
                let rx = ((x1 - x0) * 0.5).abs().max(1.0);
                let ry = ((y1 - y0) * 0.5).abs().max(1.0);
                draw_ellipse_stroke(&mut out, cx, cy, rx, ry, stroke_width, color);
            }
            AnnotationGeometry::Arrow { start, end } => {
                let (x0, y0) = normalized_to_pixel(*start, w, h);
                let (x1, y1) = normalized_to_pixel(*end, w, h);
                draw_arrow(&mut out, x0, y0, x1, y1, stroke_width, color);
            }
            AnnotationGeometry::Brush { points } => {
                if points.len() == 1 {
                    let (x, y) = normalized_to_pixel(points[0], w, h);
                    draw_filled_circle(&mut out, x, y, stroke_width * 0.5, color);
                } else {
                    for pair in points.windows(2) {
                        let (x0, y0) = normalized_to_pixel(pair[0], w, h);
                        let (x1, y1) = normalized_to_pixel(pair[1], w, h);
                        draw_segment(&mut out, x0, y0, x1, y1, stroke_width, color);
                    }
                }
            }
        }
    }

    // Draw sequential numbered badges on top of shapes.
    for (idx, region) in regions.iter().enumerate() {
        let anchor = region.geometry.badge_anchor();
        let (ax, ay) = normalized_to_pixel(anchor, w, h);
        // Clamp badge center inside image bounds so the circle is never clipped.
        let pad = badge_radius + 2.0;
        let cx = ax.clamp(pad, (w as f32 - pad).max(pad));
        let cy = ay.clamp(pad, (h as f32 - pad).max(pad));
        draw_numbered_badge(
            &mut out,
            cx,
            cy,
            badge_radius,
            idx + 1,
            region.color.rgba(),
            region.color.badge_ink(),
        );
    }

    out
}

/// Rasterizes annotations onto a copy of `base` and writes a new PNG file into
/// `output_dir` with a unique filename so the original image is never modified.
pub fn export_annotated_png(
    base: &RgbaImage,
    regions: &[AnnotationRegion],
    output_dir: &Path,
) -> Result<PathBuf, String> {
    std::fs::create_dir_all(output_dir).map_err(|e| e.to_string())?;
    let rendered = rasterize_annotations(base, regions);
    let path = output_dir.join(format!("annotated-{}.png", uuid::Uuid::new_v4()));
    rendered
        .save_with_format(&path, ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(path)
}

fn blend_pixel(img: &mut RgbaImage, x: i32, y: i32, color: [u8; 4], coverage: f32) {
    if coverage <= 0.0 {
        return;
    }
    if x < 0 || y < 0 || x >= img.width() as i32 || y >= img.height() as i32 {
        return;
    }
    let src_a = (color[3] as f32 / 255.0) * coverage.clamp(0.0, 1.0);
    if src_a <= 0.0 {
        return;
    }
    let dst = img.get_pixel_mut(x as u32, y as u32);
    let dst_a = dst.0[3] as f32 / 255.0;
    let out_a = src_a + dst_a * (1.0 - src_a);
    if out_a <= f32::EPSILON {
        *dst = Rgba([0, 0, 0, 0]);
        return;
    }
    let blend = |s: u8, d: u8| -> u8 {
        let v = ((s as f32 * src_a) + (d as f32 * dst_a * (1.0 - src_a))) / out_a;
        v.round().clamp(0.0, 255.0) as u8
    };
    *dst = Rgba([
        blend(color[0], dst.0[0]),
        blend(color[1], dst.0[1]),
        blend(color[2], dst.0[2]),
        (out_a * 255.0).round().clamp(0.0, 255.0) as u8,
    ]);
}

fn draw_filled_circle(img: &mut RgbaImage, cx: f32, cy: f32, radius: f32, color: [u8; 4]) {
    let min_x = (cx - radius - 1.5).floor() as i32;
    let max_x = (cx + radius + 1.5).ceil() as i32;
    let min_y = (cy - radius - 1.5).floor() as i32;
    let max_y = (cy + radius + 1.5).ceil() as i32;
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            let cov = (radius + 0.5 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_pixel(img, x, y, color, cov);
            }
        }
    }
}

fn draw_segment(
    img: &mut RgbaImage,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    thickness: f32,
    color: [u8; 4],
) {
    let half = thickness * 0.5;
    let min_x = (x0.min(x1) - half - 1.5).floor() as i32;
    let max_x = (x0.max(x1) + half + 1.5).ceil() as i32;
    let min_y = (y0.min(y1) - half - 1.5).floor() as i32;
    let max_y = (y0.max(y1) + half + 1.5).ceil() as i32;
    let vx = x1 - x0;
    let vy = y1 - y0;
    let len_sq = vx * vx + vy * vy;

    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let t = if len_sq <= f32::EPSILON {
                0.0
            } else {
                (((px - x0) * vx + (py - y0) * vy) / len_sq).clamp(0.0, 1.0)
            };
            let proj_x = x0 + t * vx;
            let proj_y = y0 + t * vy;
            let dist = ((px - proj_x).powi(2) + (py - proj_y).powi(2)).sqrt();
            let cov = (half + 0.5 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_pixel(img, x, y, color, cov);
            }
        }
    }
}

fn draw_ellipse_stroke(
    img: &mut RgbaImage,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    thickness: f32,
    color: [u8; 4],
) {
    // Approximate ellipse with 72 smooth segments for uniform stroke thickness
    // regardless of aspect ratio.
    const STEPS: usize = 72;
    let mut prev_x = cx + rx;
    let mut prev_y = cy;
    for i in 1..=STEPS {
        let angle = (i as f32 / STEPS as f32) * std::f32::consts::TAU;
        let nx = cx + rx * angle.cos();
        let ny = cy + ry * angle.sin();
        draw_segment(img, prev_x, prev_y, nx, ny, thickness, color);
        prev_x = nx;
        prev_y = ny;
    }
}

fn draw_filled_triangle(
    img: &mut RgbaImage,
    a: (f32, f32),
    b: (f32, f32),
    c: (f32, f32),
    color: [u8; 4],
) {
    let min_x = a.0.min(b.0).min(c.0).floor() as i32 - 1;
    let max_x = a.0.max(b.0).max(c.0).ceil() as i32 + 1;
    let min_y = a.1.min(b.1).min(c.1).floor() as i32 - 1;
    let max_y = a.1.max(b.1).max(c.1).ceil() as i32 + 1;
    let edge = |p: (f32, f32), q: (f32, f32), r: (f32, f32)| -> f32 {
        (r.0 - p.0) * (q.1 - p.1) - (r.1 - p.1) * (q.0 - p.0)
    };
    let area = edge(a, b, c);
    if area.abs() <= f32::EPSILON {
        return;
    }
    let sign = area.signum();
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let p = (x as f32 + 0.5, y as f32 + 0.5);
            let w0 = edge(b, c, p) * sign;
            let w1 = edge(c, a, p) * sign;
            let w2 = edge(a, b, p) * sign;
            if w0 >= 0.0 && w1 >= 0.0 && w2 >= 0.0 {
                blend_pixel(img, x, y, color, 1.0);
            }
        }
    }
}

fn draw_arrow(
    img: &mut RgbaImage,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    thickness: f32,
    color: [u8; 4],
) {
    let dx = x1 - x0;
    let dy = y1 - y0;
    let len = (dx * dx + dy * dy).sqrt();
    if len <= 1.0 {
        draw_filled_circle(img, x0, y0, thickness * 0.5, color);
        return;
    }
    let ux = dx / len;
    let uy = dy / len;
    let head_len = (thickness * 4.2).min(len * 0.45).max(thickness * 2.0);
    let head_half_width = head_len * 0.55;
    let shaft_end_x = x1 - ux * (head_len * 0.65);
    let shaft_end_y = y1 - uy * (head_len * 0.65);

    draw_segment(img, x0, y0, shaft_end_x, shaft_end_y, thickness, color);

    let base_x = x1 - ux * head_len;
    let base_y = y1 - uy * head_len;
    let perp_x = -uy;
    let perp_y = ux;
    let left = (
        base_x + perp_x * head_half_width,
        base_y + perp_y * head_half_width,
    );
    let right = (
        base_x - perp_x * head_half_width,
        base_y - perp_y * head_half_width,
    );
    draw_filled_triangle(img, (x1, y1), left, right, color);
}

fn draw_numbered_badge(
    img: &mut RgbaImage,
    cx: f32,
    cy: f32,
    radius: f32,
    number: usize,
    fill: [u8; 4],
    ink: [u8; 4],
) {
    // Crisp white halo behind the colored badge for contrast on dark or busy screenshots.
    draw_filled_circle(img, cx, cy, radius + 2.0, [255, 255, 255, 235]);
    draw_filled_circle(img, cx, cy, radius, fill);

    let digits = number.to_string();
    let count = digits.len() as f32;
    // Each glyph is 5x7 on a logical grid with 1 unit spacing between digits.
    let total_units_w = count * 5.0 + (count - 1.0).max(0.0);
    let scale = ((radius * 1.15) / total_units_w.max(7.0)).max(1.0);
    let glyph_w = 5.0 * scale;
    let glyph_h = 7.0 * scale;
    let spacing = scale;
    let total_w = count * glyph_w + (count - 1.0).max(0.0) * spacing;
    let start_x = cx - total_w * 0.5;
    let start_y = cy - glyph_h * 0.5;

    for (i, ch) in digits.chars().enumerate() {
        let bitmap = digit_bitmap(ch);
        let ox = start_x + i as f32 * (glyph_w + spacing);
        for (row_idx, row_bits) in bitmap.iter().enumerate() {
            for col_idx in 0..5 {
                if (row_bits >> (4 - col_idx)) & 1 == 1 {
                    let rx0 = (ox + col_idx as f32 * scale).floor() as i32;
                    let ry0 = (start_y + row_idx as f32 * scale).floor() as i32;
                    let rx1 = (ox + (col_idx + 1) as f32 * scale).ceil() as i32;
                    let ry1 = (start_y + (row_idx + 1) as f32 * scale).ceil() as i32;
                    for py in ry0..ry1 {
                        for px in rx0..rx1 {
                            blend_pixel(img, px, py, ink, 1.0);
                        }
                    }
                }
            }
        }
    }
}

/// Crisp 5x7 bitmap font for ASCII digits `'0'..='9'`.
const fn digit_bitmap(ch: char) -> [u8; 7] {
    match ch {
        '0' => [
            0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111,
        ],
        '3' => [
            0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ],
        '6' => [
            0b01110, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001, 0b01110,
        ],
        _ => [0; 7],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalized_coordinate_mapping_clamps_and_round_trips_across_zooms_and_resizes() {
        // Initial viewport bounds: origin (40, 20), size (800, 600).
        let pt = screen_to_normalized(240.0, 320.0, 40.0, 20.0, 800.0, 600.0);
        assert!((pt.x - 0.25).abs() < 1e-5);
        assert!((pt.y - 0.50).abs() < 1e-5);

        // After zooming 2x and panning, normalized point maps to the matching zoomed location.
        let (sx, sy) = normalized_to_screen(pt, -100.0, -50.0, 1600.0, 1200.0);
        assert!((sx - 300.0).abs() < 1e-4);
        assert!((sy - 550.0).abs() < 1e-4);

        // Out-of-bounds pointer coordinates clamp to [0.0, 1.0].
        assert_eq!(
            screen_to_normalized(-50.0, 900.0, 40.0, 20.0, 800.0, 600.0),
            NormPoint::new(0.0, 1.0)
        );
        // Zero-sized bounds degrade safely without NaN.
        assert_eq!(
            screen_to_normalized(10.0, 10.0, 0.0, 0.0, 0.0, 0.0),
            NormPoint::new(0.0, 0.0)
        );

        // Pixel projection onto a 1001x501 raster.
        let (px, py) = normalized_to_pixel(pt, 1001, 501);
        assert!((px - 250.0).abs() < 1e-4);
        assert!((py - 250.0).abs() < 1e-4);
    }

    #[test]
    fn region_renumbering_updates_automatically_on_delete_undo_and_redo() {
        let mut doc = AnnotationDocument::new();
        let r1 = doc.push_region(
            AnnotationColor::Red,
            AnnotationGeometry::Rect {
                start: NormPoint::new(0.1, 0.1),
                end: NormPoint::new(0.3, 0.3),
            },
        );
        let r2 = doc.push_region(
            AnnotationColor::Sky,
            AnnotationGeometry::Arrow {
                start: NormPoint::new(0.4, 0.4),
                end: NormPoint::new(0.7, 0.6),
            },
        );
        let r3 = doc.push_region(
            AnnotationColor::Green,
            AnnotationGeometry::Ellipse {
                start: NormPoint::new(0.6, 0.6),
                end: NormPoint::new(0.9, 0.9),
            },
        );
        doc.set_note(r1, "Fix header padding".into());
        doc.set_note(r2, "Align button".into());
        doc.set_note(r3, "Clipped badge".into());

        assert_eq!(doc.badge_number(r1), Some(1));
        assert_eq!(doc.badge_number(r2), Some(2));
        assert_eq!(doc.badge_number(r3), Some(3));

        // Deleting region 2 renumbers region 3 -> 2.
        assert!(doc.delete_region(r2));
        assert_eq!(doc.len(), 2);
        assert_eq!(doc.badge_number(r1), Some(1));
        assert_eq!(doc.badge_number(r2), None);
        assert_eq!(doc.badge_number(r3), Some(2));
        assert_eq!(
            format_region_notes(doc.regions()).as_deref(),
            Some("[1] Fix header padding\n[2] Clipped badge")
        );

        // Undo restores region 2 and renumbers region 3 back to 3.
        assert!(doc.undo());
        assert_eq!(doc.len(), 3);
        assert_eq!(doc.badge_number(r2), Some(2));
        assert_eq!(doc.badge_number(r3), Some(3));

        // Redo deletes region 2 again.
        assert!(doc.redo());
        assert_eq!(doc.len(), 2);
        assert_eq!(doc.badge_number(r3), Some(2));
    }

    #[test]
    fn append_annotation_notes_handles_empty_and_existing_drafts() {
        assert_eq!(
            append_annotation_notes("", "[1] Fix spacing"),
            "[1] Fix spacing"
        );
        assert_eq!(
            append_annotation_notes("Please check this screenshot", "[1] Fix spacing"),
            "Please check this screenshot\n\n[1] Fix spacing"
        );
        assert_eq!(
            append_annotation_notes("Line 1\n", "[1] Fix spacing"),
            "Line 1\n\n[1] Fix spacing"
        );
    }

    #[test]
    fn export_annotated_png_writes_valid_png_with_drawn_shapes_and_preserves_original() {
        let dir =
            std::env::temp_dir().join(format!("natsu-annotation-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        let base = RgbaImage::from_pixel(320, 240, Rgba([24, 28, 36, 255]));
        let original_path = dir.join("original.png");
        base.save_with_format(&original_path, ImageFormat::Png)
            .unwrap();
        let original_bytes = std::fs::read(&original_path).unwrap();

        let mut doc = AnnotationDocument::new();
        doc.push_region(
            AnnotationColor::Red,
            AnnotationGeometry::Rect {
                start: NormPoint::new(0.15, 0.2),
                end: NormPoint::new(0.45, 0.55),
            },
        );
        doc.push_region(
            AnnotationColor::Sky,
            AnnotationGeometry::Arrow {
                start: NormPoint::new(0.55, 0.3),
                end: NormPoint::new(0.85, 0.7),
            },
        );
        doc.push_region(
            AnnotationColor::Green,
            AnnotationGeometry::Ellipse {
                start: NormPoint::new(0.2, 0.65),
                end: NormPoint::new(0.5, 0.9),
            },
        );
        doc.push_region(
            AnnotationColor::Amber,
            AnnotationGeometry::Brush {
                points: vec![
                    NormPoint::new(0.6, 0.15),
                    NormPoint::new(0.75, 0.2),
                    NormPoint::new(0.85, 0.12),
                ],
            },
        );

        let exported_path = export_annotated_png(&base, doc.regions(), &dir).unwrap();
        assert_ne!(exported_path, original_path);
        assert!(exported_path.exists());
        // Original image file is untouched.
        assert_eq!(std::fs::read(&original_path).unwrap(), original_bytes);

        // Exported file decodes as a valid PNG of the same dimensions with modified pixels.
        let decoded = image::open(&exported_path).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (320, 240));
        let changed_pixels = decoded
            .pixels()
            .zip(base.pixels())
            .filter(|(a, b)| a != b)
            .count();
        assert!(
            changed_pixels > 500,
            "expected rasterized shapes and badges to paint >500 pixels, got {changed_pixels}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
