//! Marks drawn on an image in the GPUI lightbox: the data model, the shapes the
//! preview and the export share, the export's SVG overlay and its encoding.

use image::{ExtendedColorType, ImageEncoder, RgbImage, RgbaImage};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// Sizes in design units. A region's `unit` says how many image pixels one of
/// them takes, so the preview and the export draw the same picture.
pub const STROKE: f32 = 3.0;
pub const BADGE: f32 = 22.0;
pub const BADGE_RING: f32 = 2.0;
/// The radius of the badge's one tight corner; the others are round.
pub const BADGE_CORNER: f32 = 4.0;
pub const DIGITS: f32 = 12.0;
/// How far the white edge around a line reaches on either side. It keeps the
/// line visible on an image of its own color.
pub const EDGE: f32 = 1.25;
/// The longest side a model is likely to see an image at, roughly. Marks drawn
/// while zoomed far in stay large enough to read after that reduction.
const READABLE_SIDE: f32 = 2800.0;

/// Drawing tool active in the lightbox annotation overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnnotationTool {
    Rect,
    Ellipse,
    Arrow,
    Brush,
}

/// The ink of the digits on a badge and of the ring around shapes and badges.
pub const LIGHT: u32 = 0xffffff;

/// What tells the regions of an image apart. Each new one takes the next color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnnotationColor {
    Pink,
    Green,
    Blue,
    Orange,
    Violet,
    Red,
}

impl AnnotationColor {
    pub const ALL: [Self; 6] = [
        Self::Pink,
        Self::Green,
        Self::Blue,
        Self::Orange,
        Self::Violet,
        Self::Red,
    ];

    /// The color of the region numbered `number`.
    pub const fn for_number(number: usize) -> Self {
        Self::ALL[number.saturating_sub(1) % Self::ALL.len()]
    }

    /// Packed 0xRRGGBB, dark enough for white digits.
    pub const fn hex(self) -> u32 {
        match self {
            Self::Pink => 0xe61e8c,
            Self::Green => 0x15803d,
            Self::Blue => 0x2563eb,
            Self::Orange => 0xc2410c,
            Self::Violet => 0x7c3aed,
            Self::Red => 0xdc2626,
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

/// One line or filled outline of a shape, in the target's own coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub points: Vec<(f32, f32)>,
    /// A filled outline; otherwise a line, closed when `closed`.
    pub filled: bool,
    pub closed: bool,
}

/// How many image pixels a design unit takes for a mark drawn while the image
/// is shown `shown_width` wide, so it keeps the size it was drawn at.
pub fn unit_for(shown_width: f32, width: u32, height: u32) -> f32 {
    let drawn = width as f32 / shown_width.max(1.0);
    drawn.max(width.max(height) as f32 / READABLE_SIDE).max(1.0)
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

    fn points(&self) -> Vec<NormPoint> {
        match self {
            Self::Rect { start, end }
            | Self::Ellipse { start, end }
            | Self::Arrow { start, end } => {
                vec![*start, *end]
            }
            Self::Brush { points } => points.clone(),
        }
    }

    /// Left, top, right and bottom.
    pub fn bounds(&self) -> (f32, f32, f32, f32) {
        self.points().iter().fold(
            (f32::MAX, f32::MAX, f32::MIN, f32::MIN),
            |(l, t, r, b), p| (l.min(p.x), t.min(p.y), r.max(p.x), b.max(p.y)),
        )
    }

    /// The shape moved by a distance, kept whole inside the image.
    pub fn moved(&self, dx: f32, dy: f32) -> Self {
        let (left, top, right, bottom) = self.bounds();
        let dx = dx.clamp(-left, (1.0 - right).max(-left));
        let dy = dy.clamp(-top, (1.0 - bottom).max(-top));
        let at = |p: &NormPoint| NormPoint::new(p.x + dx, p.y + dy);
        match self {
            Self::Rect { start, end } => Self::Rect {
                start: at(start),
                end: at(end),
            },
            Self::Ellipse { start, end } => Self::Ellipse {
                start: at(start),
                end: at(end),
            },
            Self::Arrow { start, end } => Self::Arrow {
                start: at(start),
                end: at(end),
            },
            Self::Brush { points } => Self::Brush {
                points: points.iter().map(at).collect(),
            },
        }
    }

    /// The points that resize the shape. A freehand line has none.
    pub fn handles(&self) -> Vec<NormPoint> {
        match self {
            Self::Rect { start, end } | Self::Ellipse { start, end } => vec![
                *start,
                NormPoint::new(end.x, start.y),
                *end,
                NormPoint::new(start.x, end.y),
            ],
            Self::Arrow { start, end } => vec![*start, *end],
            Self::Brush { .. } => Vec::new(),
        }
    }

    /// The shape with one of its [`handles`](Self::handles) dragged to `to`.
    pub fn with_handle(&self, ix: usize, to: NormPoint) -> Self {
        let handles = self.handles();
        match self {
            Self::Rect { .. } => Self::Rect {
                start: handles[(ix + 2) % 4],
                end: to,
            },
            Self::Ellipse { .. } => Self::Ellipse {
                start: handles[(ix + 2) % 4],
                end: to,
            },
            Self::Arrow { end, .. } if ix == 0 => Self::Arrow {
                start: to,
                end: *end,
            },
            Self::Arrow { start, .. } => Self::Arrow {
                start: *start,
                end: to,
            },
            Self::Brush { .. } => self.clone(),
        }
    }

    /// The lines and fills to draw on an image shown `width` by `height`, with
    /// a design unit taking `unit` of the same pixels.
    pub fn marks(&self, width: f32, height: f32, unit: f32) -> Vec<Mark> {
        let at = |p: &NormPoint| (p.x * width, p.y * height);
        let line = |points, closed| Mark {
            points,
            filled: false,
            closed,
        };
        match self {
            Self::Rect { start, end } => {
                let ((x0, y0), (x1, y1)) = (at(start), at(end));
                vec![line(vec![(x0, y0), (x1, y0), (x1, y1), (x0, y1)], true)]
            }
            Self::Ellipse { start, end } => {
                const STEPS: usize = 72;
                let ((x0, y0), (x1, y1)) = (at(start), at(end));
                let (cx, cy) = ((x0 + x1) * 0.5, (y0 + y1) * 0.5);
                let rx = ((x1 - x0) * 0.5).abs().max(unit);
                let ry = ((y1 - y0) * 0.5).abs().max(unit);
                let points = (0..STEPS)
                    .map(|i| {
                        let angle = i as f32 / STEPS as f32 * std::f32::consts::TAU;
                        (cx + rx * angle.cos(), cy + ry * angle.sin())
                    })
                    .collect();
                vec![line(points, true)]
            }
            Self::Arrow { start, end } => {
                let ((x0, y0), (x1, y1)) = (at(start), at(end));
                let (dx, dy) = (x1 - x0, y1 - y0);
                let len = (dx * dx + dy * dy).sqrt();
                if len <= unit {
                    return Vec::new();
                }
                let (ux, uy) = (dx / len, dy / len);
                let head = (STROKE * 4.5 * unit).min(len * 0.45).max(8.0 * unit);
                let half = head * 0.55;
                let (bx, by) = (x1 - ux * head, y1 - uy * head);
                vec![
                    line(
                        vec![(x0, y0), (x1 - ux * head * 0.65, y1 - uy * head * 0.65)],
                        false,
                    ),
                    Mark {
                        points: vec![
                            (x1, y1),
                            (bx - uy * half, by + ux * half),
                            (bx + uy * half, by - ux * half),
                        ],
                        filled: true,
                        closed: true,
                    },
                ]
            }
            Self::Brush { points } if points.len() > 1 => {
                vec![line(points.iter().map(at).collect(), false)]
            }
            Self::Brush { .. } => Vec::new(),
        }
    }

    /// Where the numbered badge is centred, kept whole inside the image.
    pub fn badge_center(&self, width: f32, height: f32, unit: f32) -> (f32, f32) {
        let half = BADGE * 0.5 * unit;
        let anchor = self.badge_anchor();
        (
            (anchor.x * width).clamp(half, (width - half).max(half)),
            (anchor.y * height).clamp(half, (height - half).max(half)),
        )
    }
}

/// A single annotated region with its color, normalized geometry, and optional note.
#[derive(Clone, Debug, PartialEq)]
pub struct AnnotationRegion {
    pub id: u64,
    pub color: AnnotationColor,
    pub geometry: AnnotationGeometry,
    /// Image pixels per design unit, from [`unit_for`].
    pub unit: f32,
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

    /// The color for a new region: the one of its number, or the next that no
    /// other region has. `first` is the first region's number.
    pub fn next_color(&self, first: usize) -> AnnotationColor {
        let number = self.regions.len() + first;
        (number..number + AnnotationColor::ALL.len())
            .map(AnnotationColor::for_number)
            .find(|color| self.regions.iter().all(|region| region.color != *color))
            .unwrap_or(AnnotationColor::for_number(number))
    }

    /// The region at a point: the smallest one around it, so a region inside
    /// another can be picked.
    pub fn region_at(&self, at: NormPoint) -> Option<u64> {
        let area = |region: &&AnnotationRegion| {
            let (left, top, right, bottom) = region.geometry.bounds();
            (right - left) * (bottom - top)
        };
        self.regions
            .iter()
            .filter(|region| {
                let (left, top, right, bottom) = region.geometry.bounds();
                (left..=right).contains(&at.x) && (top..=bottom).contains(&at.y)
            })
            .min_by(|a, b| area(a).total_cmp(&area(b)))
            .map(|region| region.id)
    }

    pub fn region(&self, id: u64) -> Option<&AnnotationRegion> {
        self.regions.iter().find(|region| region.id == id)
    }

    fn record(&mut self) {
        self.undo_stack.push(self.regions.clone());
        self.redo_stack.clear();
    }

    /// Appends a new region and records an undo snapshot.
    pub fn push_region(
        &mut self,
        color: AnnotationColor,
        geometry: AnnotationGeometry,
        unit: f32,
    ) -> u64 {
        self.record();
        self.next_id += 1;
        let id = self.next_id;
        self.regions.push(AnnotationRegion {
            id,
            color,
            geometry,
            unit,
            note: String::new(),
        });
        id
    }

    /// Removes a region by `id`, automatically renumbering subsequent regions.
    pub fn delete_region(&mut self, id: u64) -> bool {
        let Some(pos) = self.regions.iter().position(|r| r.id == id) else {
            return false;
        };
        self.record();
        self.regions.remove(pos);
        true
    }

    /// Moves or resizes a region. A drag records one undo step, with its first
    /// change.
    pub fn set_geometry(&mut self, id: u64, geometry: AnnotationGeometry, record: bool) {
        if record {
            self.record();
        }
        if let Some(region) = self.regions.iter_mut().find(|r| r.id == id) {
            region.geometry = geometry;
        }
    }

    /// Updates the text note for `id`. Undo is about shapes, so the note is the
    /// same in every step and undoing a shape never brings back an older text.
    pub fn set_note(&mut self, id: u64, note: &str) {
        for region in self
            .undo_stack
            .iter_mut()
            .chain(&mut self.redo_stack)
            .chain([&mut self.regions])
            .flatten()
            .filter(|region| region.id == id)
        {
            if region.note != note {
                region.note = note.to_owned();
            }
        }
    }

    /// Reverts the last structural change (add/delete/move/resize).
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

/// Formats the regions' notes with their badge numbers, which count from
/// `first`, for the composer draft: one line each, however they were typed.
pub fn format_region_notes(regions: &[AnnotationRegion], first: usize) -> Option<String> {
    let lines: Vec<String> = regions
        .iter()
        .enumerate()
        .filter_map(|(idx, region)| {
            let words: Vec<&str> = region.note.split_whitespace().collect();
            (!words.is_empty()).then(|| format!("[{}] {}", idx + first, words.join(" ")))
        })
        .collect();
    if lines.is_empty() {
        None
    } else {
        Some(lines.join("\n"))
    }
}

/// Only the exact bytes inserted by the lightbox belong to an attachment.
/// Keep the generated separator separate from any newlines already in the draft.
#[derive(Default)]
pub struct AnnotationNotes(Vec<NoteLine>);

struct NoteLine {
    image: PathBuf,
    separator: usize,
    text: std::ops::Range<usize>,
}

fn note_separator(draft: &str) -> &'static str {
    if draft.is_empty() || draft.ends_with("\n\n") {
        ""
    } else if draft.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    }
}

impl AnnotationNotes {
    pub fn append(
        &mut self,
        draft: &mut String,
        image: &Path,
        replaced: Option<&Path>,
        notes: &str,
    ) {
        for line in &mut self.0 {
            if Some(line.image.as_path()) == replaced {
                line.image = image.to_owned();
            }
        }
        for (index, note) in notes.trim().lines().enumerate() {
            let separator = draft.len();
            draft.push_str(if index == 0 {
                note_separator(draft)
            } else {
                "\n"
            });
            let start = draft.len();
            draft.push_str(note);
            self.0.push(NoteLine {
                image: image.to_owned(),
                separator,
                text: start..draft.len(),
            });
        }
    }

    /// Map untouched lines through one exact input edit. Once a line is
    /// edited, even typing the same text back cannot reclaim it.
    pub fn edited(&mut self, range: std::ops::Range<usize>, inserted: usize, draft: &str) {
        self.0.retain_mut(|line| {
            if range.end <= line.text.start {
                let shift = |at: usize| at - range.len() + inserted;
                line.separator = shift(line.separator.max(range.end));
                line.text = shift(line.text.start)..shift(line.text.end);
            } else if range.start < line.text.end {
                return false;
            }
            let bytes = draft.as_bytes();
            (line.text.start == 0 || bytes[line.text.start - 1] == b'\n')
                && (line.text.end == bytes.len() || bytes[line.text.end] == b'\n')
        });
    }

    pub fn remove(&mut self, draft: &str, image: &Path) -> Option<String> {
        if !self.0.iter().any(|line| line.image == image) {
            return None;
        }
        let mut next = String::with_capacity(draft.len());
        let mut cursor = 0;
        self.0.retain_mut(|line| {
            next.push_str(&draft[cursor..line.separator]);
            cursor = line.text.end;
            if line.image == image {
                return false;
            }
            let separator = next.len();
            // Removing the preceding image may expose existing blank lines.
            let gap = &draft[line.separator..line.text.start];
            next.push_str(&gap[..gap.len().min(note_separator(&next).len())]);
            let start = next.len();
            next.push_str(&draft[line.text.clone()]);
            line.separator = separator;
            line.text = start..next.len();
            true
        });
        next.push_str(&draft[cursor..]);
        Some(next)
    }
}

/// The highest badge number drawn into an annotated image, from its file name.
/// The name goes with the image into the chat, so annotating it again, even
/// after a restart, continues from there. 0 for any other image.
pub fn highest_number(name: &str) -> usize {
    name.strip_prefix("annotated-")
        .and_then(|rest| rest.split_once('-'))
        .filter(|(number, _)| number.len() <= 4)
        .and_then(|(number, _)| number.parse().ok())
        .unwrap_or(0)
}

/// Converts raw BGRA8 pixels (such as GPUI `RenderImage` frames) into an `RgbaImage`.
pub fn bgra_to_rgba_image(width: u32, height: u32, bgra: &[u8]) -> Option<RgbaImage> {
    let expected = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    let mut rgba = bgra.get(..expected)?.to_vec();
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    RgbaImage::from_raw(width, height, rgba)
}

/// Part of an image, in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tile {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// The parts of a `width` by `height` image to draw the overlay in, so a large
/// image neither needs a second full-size buffer nor meets the SVG renderer's
/// size limit.
pub fn tiles(width: u32, height: u32) -> impl Iterator<Item = Tile> {
    const SIDE: u32 = 2048;
    (0..height).step_by(SIDE as usize).flat_map(move |y| {
        (0..width).step_by(SIDE as usize).map(move |x| Tile {
            x,
            y,
            width: SIDE.min(width - x),
            height: SIDE.min(height - y),
        })
    })
}

/// The shapes and badges over one tile as SVG; `None` when none reaches it.
/// Badge numbers count from `first`.
pub fn overlay_svg(
    regions: &[AnnotationRegion],
    first: usize,
    (width, height): (u32, u32),
    tile: Tile,
) -> Option<String> {
    let (w, h) = (width as f32, height as f32);
    let reaches = |region: &AnnotationRegion| {
        let (left, top, right, bottom) = region.geometry.bounds();
        // Badges, arrow heads and strokes reach at most this far outside.
        let pad = BADGE * 1.5 * region.unit;
        left * w - pad < (tile.x + tile.width) as f32
            && right * w + pad > tile.x as f32
            && top * h - pad < (tile.y + tile.height) as f32
            && bottom * h + pad > tile.y as f32
    };
    if !regions.iter().any(reaches) {
        return None;
    }
    let mut svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{}" height="{}" viewBox="{} {} {} {}">"#,
        tile.width, tile.height, tile.x, tile.y, tile.width, tile.height
    );
    for region in regions {
        let marks = region.geometry.marks(w, h, region.unit);
        let mut draw = |color: u32, grow: f32| {
            for mark in &marks {
                let mut d = String::new();
                for (ix, (x, y)) in mark.points.iter().enumerate() {
                    let _ = write!(d, "{}{x:.2} {y:.2}", if ix == 0 { 'M' } else { 'L' });
                }
                if mark.closed {
                    d.push('Z');
                }
                let line = if mark.filled { 0.0 } else { STROKE } + grow * 2.0;
                let _ = write!(
                    svg,
                    r##"<path d="{d}" fill="{}" stroke="#{color:06x}" stroke-width="{:.2}"/>"##,
                    if mark.filled {
                        format!("#{color:06x}")
                    } else {
                        "none".into()
                    },
                    line * region.unit,
                );
            }
        };
        draw(LIGHT, EDGE);
        draw(region.color.hex(), 0.0);
    }
    // Badges sit on top of every shape.
    for (ix, region) in regions.iter().enumerate() {
        let unit = region.unit;
        let (cx, cy) = region.geometry.badge_center(w, h, unit);
        // The ring is drawn inside the badge's side, as a border is.
        let half = (BADGE - BADGE_RING) * 0.5 * unit;
        let tight = (BADGE_CORNER - BADGE_RING * 0.5) * unit;
        let (left, right, top, bottom) = (cx - half, cx + half, cy - half, cy + half);
        let _ = write!(
            svg,
            r##"<path d="M{cx:.2} {top:.2}A{half:.2} {half:.2} 0 0 1 {right:.2} {cy:.2}A{half:.2} {half:.2} 0 0 1 {cx:.2} {bottom:.2}L{:.2} {bottom:.2}A{tight:.2} {tight:.2} 0 0 1 {left:.2} {:.2}L{left:.2} {cy:.2}A{half:.2} {half:.2} 0 0 1 {cx:.2} {top:.2}Z" fill="#{:06x}" stroke="#{LIGHT:06x}" stroke-width="{:.2}"/><text x="{cx:.2}" y="{:.2}" font-family="sans-serif" font-weight="700" font-size="{:.2}" text-anchor="middle" fill="#{LIGHT:06x}">{}</text>"##,
            left + tight,
            bottom - tight,
            region.color.hex(),
            BADGE_RING * unit,
            // Digits have no descender: centre their height on the badge.
            cy + DIGITS * 0.36 * unit,
            DIGITS * unit,
            ix + first,
        );
    }
    svg.push_str("</svg>");
    Some(svg)
}

/// Draws a rendered tile, in GPUI's straight-alpha BGRA, over the image.
pub fn blend_tile(image: &mut RgbaImage, tile: Tile, bgra: &[u8]) {
    let stride = image.width() as usize * 4;
    let row_bytes = tile.width as usize * 4;
    for (row, over) in bgra
        .chunks_exact(row_bytes)
        .take(tile.height as usize)
        .enumerate()
    {
        let at = (tile.y as usize + row) * stride + tile.x as usize * 4;
        let under = &mut image.as_mut()[at..at + row_bytes];
        for (under, over) in under
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(over.as_chunks::<4>().0)
        {
            let alpha = over[3] as f32 / 255.0;
            if alpha == 0.0 {
                continue;
            }
            let rest = under[3] as f32 / 255.0 * (1.0 - alpha);
            let total = alpha + rest;
            for (channel, source) in [(0, 2), (1, 1), (2, 0)] {
                under[channel] = ((over[source] as f32 * alpha + under[channel] as f32 * rest)
                    / total)
                    .round() as u8;
            }
            under[3] = (total * 255.0).round() as u8;
        }
    }
}

fn jpeg(image: &RgbImage, quality: u8) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, quality)
        .write_image(
            image,
            image.width(),
            image.height(),
            ExtendedColorType::Rgb8,
        )
        .ok()?;
    Some(bytes)
}

/// Encodes the image in at most `max_bytes`, with its file extension. A photo
/// stays a JPEG and anything else a PNG; only an image that would not fit is
/// compressed harder and then made smaller.
fn encode_within(image: RgbaImage, photo: bool, max_bytes: u64) -> Option<(Vec<u8>, &'static str)> {
    let fits = |bytes: &Vec<u8>| bytes.len() as u64 <= max_bytes;
    if !photo {
        let mut bytes = std::io::Cursor::new(Vec::new());
        if image.write_to(&mut bytes, image::ImageFormat::Png).is_ok() {
            let bytes = bytes.into_inner();
            if fits(&bytes) {
                return Some((bytes, "png"));
            }
        }
    }
    // JPEG has no transparency: show it on white.
    let mut flat = RgbImage::new(image.width(), image.height());
    for (to, from) in flat.pixels_mut().zip(image.pixels()) {
        let alpha = from.0[3] as u32;
        to.0 = std::array::from_fn(|ix| {
            ((from.0[ix] as u32 * alpha + 255 * (255 - alpha) + 127) / 255) as u8
        });
    }
    drop(image);
    if let Some(bytes) = jpeg(&flat, 92).filter(fits) {
        return Some((bytes, "jpg"));
    }
    loop {
        if let Some(bytes) = jpeg(&flat, 82).filter(fits) {
            return Some((bytes, "jpg"));
        }
        let (width, height) = (flat.width() * 3 / 4, flat.height() * 3 / 4);
        if width.max(height) < 600 || width.min(height) == 0 {
            return None;
        }
        flat = image::imageops::resize(&flat, width, height, image::imageops::FilterType::Triangle);
    }
}

/// Writes an annotated image as a new file in `dir`, in at most `max_bytes`.
/// `highest` is its highest badge number, see [`highest_number`].
pub fn save_annotated(
    image: RgbaImage,
    highest: usize,
    photo: bool,
    pdf_page: Option<u32>,
    max_bytes: u64,
    dir: &Path,
) -> Result<PathBuf, String> {
    let (bytes, extension) =
        encode_within(image, photo, max_bytes).ok_or("Attachments must total 20 MB or less.")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let page = pdf_page
        .map(|n| format!("pdf-page-{n}-"))
        .unwrap_or_default();
    let path = dir.join(format!(
        "annotated-{highest}-{page}{}.{extension}",
        uuid::Uuid::new_v4()
    ));
    use std::io::Write;
    let mut file = std::fs::File::create_new(&path).map_err(|e| e.to_string())?;
    if let Err(e) = file.write_all(&bytes) {
        drop(file);
        let _ = std::fs::remove_file(&path);
        return Err(e.to_string());
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> AnnotationGeometry {
        AnnotationGeometry::Rect {
            start: NormPoint::new(x0, y0),
            end: NormPoint::new(x1, y1),
        }
    }

    #[test]
    fn pointer_positions_become_image_positions_and_stay_inside() {
        let pt = screen_to_normalized(240.0, 320.0, 40.0, 20.0, 800.0, 600.0);
        assert!((pt.x - 0.25).abs() < 1e-5 && (pt.y - 0.5).abs() < 1e-5);
        assert_eq!(
            screen_to_normalized(-50.0, 900.0, 40.0, 20.0, 800.0, 600.0),
            NormPoint::new(0.0, 1.0)
        );
        assert_eq!(
            screen_to_normalized(10.0, 10.0, 0.0, 0.0, 0.0, 0.0),
            NormPoint::new(0.0, 0.0)
        );
    }

    #[test]
    fn numbers_follow_the_order_and_count_on_from_earlier_ones() {
        let mut doc = AnnotationDocument::new();
        let ids: Vec<u64> = ["Fix header padding", "Align button", "Clipped badge"]
            .into_iter()
            .map(|note| {
                let id = doc.push_region(AnnotationColor::Red, rect(0.1, 0.1, 0.3, 0.3), 1.0);
                doc.set_note(id, note);
                id
            })
            .collect();
        assert!(doc.delete_region(ids[1]));
        assert_eq!(
            format_region_notes(doc.regions(), 1).as_deref(),
            Some("[1] Fix header padding\n[2] Clipped badge")
        );
        assert_eq!(
            format_region_notes(doc.regions(), 4).as_deref(),
            Some("[4] Fix header padding\n[5] Clipped badge")
        );
        assert!(doc.undo());
        assert_eq!(doc.regions()[1].id, ids[1]);
        assert!(doc.redo());
        assert_eq!(doc.regions().len(), 2);
    }

    #[test]
    fn neighbouring_numbers_differ_in_color_and_a_note_is_one_line() {
        assert_eq!(AnnotationColor::for_number(1), AnnotationColor::Pink);
        for number in 1..20 {
            assert_ne!(
                AnnotationColor::for_number(number),
                AnnotationColor::for_number(number + 1)
            );
        }
        let mut doc = AnnotationDocument::new();
        assert_eq!(doc.next_color(3), AnnotationColor::Blue);
        let ids = [1, 1, 1].map(|first| {
            let color = doc.next_color(first);
            doc.push_region(color, rect(0.1, 0.1, 0.3, 0.3), 1.0)
        });
        // The third region has moved up to number 2 and keeps its color.
        doc.delete_region(ids[0]);
        assert_eq!(doc.next_color(1), AnnotationColor::Orange);

        let mut doc = AnnotationDocument::new();
        let id = doc.push_region(AnnotationColor::Pink, rect(0.1, 0.1, 0.3, 0.3), 1.0);
        doc.set_note(id, " Wider\n\nand blue ");
        assert_eq!(
            format_region_notes(doc.regions(), 1).as_deref(),
            Some("[1] Wider and blue")
        );
    }

    #[test]
    fn a_click_picks_the_innermost_region() {
        let mut doc = AnnotationDocument::new();
        let inner = doc.push_region(AnnotationColor::Pink, rect(0.4, 0.4, 0.5, 0.5), 1.0);
        let outer = doc.push_region(AnnotationColor::Green, rect(0.9, 0.9, 0.1, 0.1), 1.0);
        assert_eq!(doc.region_at(NormPoint::new(0.45, 0.45)), Some(inner));
        assert_eq!(doc.region_at(NormPoint::new(0.2, 0.2)), Some(outer));
        assert_eq!(doc.region_at(NormPoint::new(0.95, 0.2)), None);
    }

    #[test]
    fn undoing_a_shape_keeps_the_notes_typed_since() {
        let mut doc = AnnotationDocument::new();
        let first = doc.push_region(AnnotationColor::Red, rect(0.1, 0.1, 0.3, 0.3), 1.0);
        doc.push_region(AnnotationColor::Red, rect(0.4, 0.4, 0.6, 0.6), 1.0);
        doc.set_note(first, "Typed after the second shape");
        assert!(doc.undo());
        assert_eq!(doc.regions()[0].note, "Typed after the second shape");
    }

    #[test]
    fn a_drag_is_one_undo_step_and_stays_inside_the_image() {
        let mut doc = AnnotationDocument::new();
        let original = rect(0.1, 0.2, 0.4, 0.5);
        let id = doc.push_region(AnnotationColor::Red, original.clone(), 1.0);
        for (ix, dx) in [0.1, 0.3, 5.0].into_iter().enumerate() {
            doc.set_geometry(id, original.moved(dx, 0.0), ix == 0);
        }
        let (left, top, right, _) = doc.regions()[0].geometry.bounds();
        assert!((left - 0.7).abs() < 1e-5 && (right - 1.0).abs() < 1e-5);
        assert_eq!(top, 0.2);
        assert!(doc.undo());
        assert_eq!(doc.regions()[0].geometry, original);

        // A corner keeps the one across from it, also when dragged past it.
        let resized = original.with_handle(1, NormPoint::new(0.05, 0.9));
        assert_eq!(resized.bounds(), (0.05, 0.5, 0.1, 0.9));
    }

    #[test]
    fn notes_join_a_draft_and_leave_it_again() {
        let mut notes = AnnotationNotes::default();
        let (a, b, c) = (Path::new("a"), Path::new("b"), Path::new("c"));
        for original in ["", "Line\n", "[1] red", "  \n\n\n"] {
            let mut draft = original.to_owned();
            notes.append(&mut draft, a, None, "[1] red\n[2] Align");
            notes.append(&mut draft, b, None, "[3] Crop");
            notes.append(&mut draft, c, Some(a), "[4] Again");
            assert_eq!(notes.remove(&draft, a), None);
            let next = notes.remove(&draft, c).unwrap();
            assert_eq!(
                next,
                format!("{}[3] Crop", &draft[..draft.rfind("[1]").unwrap()])
            );
            assert_eq!(notes.remove(&next, b).unwrap(), original);
        }
    }

    #[test]
    fn edits_shift_notes_but_never_reclaim_handwritten_duplicates() {
        let image = Path::new("a");
        let mut notes = AnnotationNotes::default();
        let mut draft = String::new();
        notes.append(&mut draft, image, None, "[1] red\n[2] Align");
        draft.insert_str(0, "手写\n[1] red\n");
        notes.edited(0..0, "手写\n[1] red\n".len(), &draft);
        let end = draft.find("\n[2]").unwrap();
        draft.insert(end, '!');
        notes.edited(end..end, 1, &draft);
        draft.remove(end);
        notes.edited(end..end + 1, 0, &draft);
        assert_eq!(
            notes.remove(&draft, image).unwrap(),
            "手写\n[1] red\n[1] red"
        );

        draft.clear();
        notes.append(&mut draft, image, None, "[1] red");
        notes.edited(0..draft.len(), draft.len(), &draft);
        assert_eq!(notes.remove(&draft, image), None);
    }

    #[test]
    fn a_saved_image_carries_its_highest_number_in_its_name() {
        let dir = std::env::temp_dir().join(format!("natsu-annotation-{}", uuid::Uuid::new_v4()));
        let image = RgbaImage::from_pixel(32, 24, Rgba([24, 28, 36, 255]));
        let path = save_annotated(image.clone(), 7, false, None, u64::MAX, &dir).unwrap();
        assert_eq!(
            highest_number(path.file_name().unwrap().to_str().unwrap()),
            7
        );
        assert_eq!(image::open(&path).unwrap().to_rgba8(), image);
        assert_eq!(highest_number("screenshot-3-a.png"), 0);
        assert_eq!(highest_number("annotated-image.png"), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_image_over_the_limit_is_compressed_then_shrunk_or_refused() {
        // Noise, which PNG cannot compress.
        let mut seed = 1u32;
        let noise = RgbaImage::from_fn(900, 700, |_, _| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let [r, g, b, _] = seed.to_be_bytes();
            Rgba([r, g, b, 255])
        });
        let png = encode_within(noise.clone(), false, u64::MAX).unwrap();
        assert_eq!(png.1, "png");
        let limit = png.0.len() as u64 / 2;
        let smaller = encode_within(noise.clone(), false, limit).unwrap();
        assert_eq!(smaller.1, "jpg");
        assert!(smaller.0.len() as u64 <= limit);
        // A photo is a JPEG from the start.
        assert_eq!(
            encode_within(noise.clone(), true, u64::MAX).unwrap().1,
            "jpg"
        );
        assert!(encode_within(noise, false, 100).is_none());
    }

    #[test]
    fn tiles_cover_a_long_page_and_only_drawn_ones_render() {
        let size = (1000, 9000);
        let all: Vec<Tile> = tiles(size.0, size.1).collect();
        assert_eq!(all.len(), 5);
        assert_eq!(all.iter().map(|t| t.height).sum::<u32>(), 9000);

        let mut doc = AnnotationDocument::new();
        doc.push_region(AnnotationColor::Blue, rect(0.1, 0.9, 0.5, 0.95), 2.0);
        let drawn: Vec<usize> = (0..all.len())
            .filter(|ix| overlay_svg(doc.regions(), 4, size, all[*ix]).is_some())
            .collect();
        assert_eq!(drawn, [3, 4]);
        let svg = overlay_svg(doc.regions(), 4, size, all[4]).unwrap();
        assert!(svg.contains(">4</text>"));
        // A line has its white edge below it.
        assert!(svg.find("#ffffff").unwrap() < svg.find("#2563eb").unwrap());
    }

    #[test]
    fn marks_keep_their_drawn_size_but_never_get_unreadably_small() {
        assert_eq!(unit_for(500.0, 1000, 500), 2.0);
        assert_eq!(unit_for(4000.0, 1000, 500), 1.0);
        assert_eq!(unit_for(9000.0, 5600, 1000), 2.0);
    }

    #[test]
    fn a_tile_blends_over_opaque_and_transparent_pixels() {
        let mut image = RgbaImage::from_pixel(2, 1, Rgba([0, 0, 0, 255]));
        image.put_pixel(1, 0, Rgba([0, 0, 0, 0]));
        let tile = Tile {
            x: 0,
            y: 0,
            width: 2,
            height: 1,
        };
        blend_tile(&mut image, tile, &[0, 0, 255, 128, 0, 0, 255, 128]);
        assert_eq!(image.get_pixel(0, 0).0, [128, 0, 0, 255]);
        assert_eq!(image.get_pixel(1, 0).0, [255, 0, 0, 128]);
    }
}
