//! Native port of `src/shared/ui/ImageLightbox.tsx`, extended with an
//! in-lightbox annotation overlay: draw a shape, say in the note attached to it
//! what should change, and send the marked image with the numbered notes.
use crate::conversation::Conversation;
use crate::input::{AlternateSubmitted, Input, Submitted};
use crate::swarm::Tip;
use crate::theme::{accent_color, black, content, floating_fill, focus_ring, icon, white};
use gpui::{
    App, Bounds, BoxShadow, Context, CursorStyle, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, Image, ImageFormat, ImgResourceLoader, KeyBinding, MouseButton, PathBuilder,
    Pixels, Point, PromptLevel, RenderImage, Role, SharedString, Size, Stateful, Subscription,
    Window, actions, canvas, div, img, point, prelude::*, px, rgb, size,
};
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::image_annotation::{
    self as annotation, AnnotationColor, AnnotationDocument, AnnotationGeometry, AnnotationRegion,
    AnnotationTool, BADGE, BADGE_CORNER, BADGE_RING, DIGITS, LIGHT, NormPoint, STROKE,
    format_region_notes, screen_to_normalized,
};
use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Instant};

mod export;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Source {
    Path(PathBuf),
    Embedded {
        data: Arc<str>,
        mime: SharedString,
    },
    /// An image another view already shows, and keeps.
    Shown(ImageFile),
}

/// An image file as its tab shows it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ImageFile {
    pub image: Arc<RenderImage>,
    pub name: SharedString,
    pub photo: bool,
}

/// Where the image was opened, which says what an annotated one does.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Origin {
    /// Part of a chat: opens to look at, and is annotated on request.
    Message,
    /// Waiting in the composer: the annotated image takes its place.
    Composer(PathBuf),
    /// A file's tab, which may cover the chat the annotated image goes to.
    File,
}

#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(namespace = image_lightbox, no_json)]
pub(crate) struct Open {
    pub source: Source,
    pub alt: SharedString,
    pub origin: Origin,
    /// The chat an annotated image goes to. Without one the image cannot be
    /// annotated: guessing would put it in a chat the user may not see.
    pub target: Option<Entity<Conversation>>,
}

impl Open {
    pub(crate) fn preview(
        source: Source,
        alt: impl Into<SharedString>,
        target: Option<Entity<Conversation>>,
    ) -> Self {
        Self {
            source,
            alt: alt.into(),
            origin: Origin::Message,
            target,
        }
    }
}

actions!(
    image_lightbox,
    [
        Close,
        ZoomIn,
        ZoomOut,
        ResetZoom,
        UndoAnnotation,
        RedoAnnotation,
        ApplyAnnotations
    ]
);

pub(crate) fn bind(cx: &mut App) {
    for modifier in ["cmd", "ctrl"] {
        cx.bind_keys([
            KeyBinding::new(&format!("{modifier}-+"), ZoomIn, Some("ImageLightbox")),
            KeyBinding::new(&format!("{modifier}-="), ZoomIn, Some("ImageLightbox")),
            KeyBinding::new(&format!("{modifier}--"), ZoomOut, Some("ImageLightbox")),
            KeyBinding::new(&format!("{modifier}-0"), ResetZoom, Some("ImageLightbox")),
            KeyBinding::new(
                &format!("{modifier}-z"),
                UndoAnnotation,
                Some("ImageLightbox"),
            ),
            KeyBinding::new(
                &format!("{modifier}-shift-z"),
                RedoAnnotation,
                Some("ImageLightbox"),
            ),
            KeyBinding::new(
                &format!("{modifier}-enter"),
                ApplyAnnotations,
                Some("ImageLightbox"),
            ),
            // While a note is typed, these are about its text.
            KeyBinding::new(
                &format!("{modifier}-z"),
                crate::input::Undo,
                Some("ImageLightbox > Composer"),
            ),
            KeyBinding::new(
                &format!("{modifier}-shift-z"),
                crate::input::Redo,
                Some("ImageLightbox > Composer"),
            ),
        ]);
    }
    cx.bind_keys([
        KeyBinding::new("ctrl-y", RedoAnnotation, Some("ImageLightbox")),
        KeyBinding::new(
            "ctrl-y",
            crate::input::Redo,
            Some("ImageLightbox > Composer"),
        ),
        KeyBinding::new("escape", Close, Some("ImageLightbox")),
    ]);
}

const MIN_SCALE: f32 = 1.;
const MAX_SCALE: f32 = 8.;
const DOUBLE_CLICK_SCALE: f32 = 2.5;
const KEY_ZOOM_STEP: f32 = 1.25;
/// Room kept free above the image, so the toolbar never covers what is marked.
const TOOLBAR_ROOM: f32 = 56.;
const HANDLE: f32 = 12.;
/// A note's height with one line of text, and its width while it is typed.
const NOTE_HEIGHT: f32 = 40.;
const NOTE_WIDTH: f32 = 300.;
const NOTE_MAX_SHOWN: f32 = 240.;
/// Clears the badge, which reaches out of its region.
const NOTE_GAP: f32 = 16.;
const NOTE_MARGIN: f32 = 12.;

#[derive(Clone, Copy, Debug, PartialEq)]
struct View {
    scale: f32,
    x: f32,
    y: f32,
}
impl View {
    const IDENTITY: Self = Self {
        scale: 1.,
        x: 0.,
        y: 0.,
    };

    fn clamp(self, viewport: Size<Pixels>, image: Size<Pixels>) -> Self {
        if self.scale <= MIN_SCALE {
            return Self::IDENTITY;
        }
        let max_x = ((image.width.as_f32() * self.scale - viewport.width.as_f32()) / 2.).max(0.);
        let max_y = ((image.height.as_f32() * self.scale - viewport.height.as_f32()) / 2.).max(0.);
        Self {
            x: self.x.clamp(-max_x, max_x),
            y: self.y.clamp(-max_y, max_y),
            ..self
        }
    }

    fn zoom_at(
        self,
        scale: f32,
        pointer: Point<Pixels>,
        viewport: Size<Pixels>,
        image: Size<Pixels>,
    ) -> Self {
        let scale = scale.clamp(MIN_SCALE, MAX_SCALE);
        let dx = pointer.x.as_f32() - viewport.width.as_f32() / 2.;
        let dy = pointer.y.as_f32() - viewport.height.as_f32() / 2.;
        let ratio = scale / self.scale;
        Self {
            scale,
            x: dx - ratio * (dx - self.x),
            y: dy - ratio * (dy - self.y),
        }
        .clamp(viewport, image)
    }
}

fn fitted_size(natural: Size<Pixels>, viewport: Size<Pixels>) -> Size<Pixels> {
    let ratio = ((viewport.width.as_f32() - 48.).max(0.) / natural.width.as_f32().max(1.))
        .min((viewport.height.as_f32() - 48.).max(0.) / natural.height.as_f32().max(1.))
        .min(1.);
    size(natural.width * ratio, natural.height * ratio)
}

/// Paints a region's lines over the image shown in `bounds`, with a design unit
/// taking `unit` on the screen.
fn paint_region(
    geometry: &AnnotationGeometry,
    color: AnnotationColor,
    unit: f32,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let marks = geometry.marks(
        bounds.size.width.as_f32(),
        bounds.size.height.as_f32(),
        unit,
    );
    let mut draw = |color: u32, grow: f32| {
        for mark in &marks {
            let mut paths = Vec::with_capacity(2);
            if mark.filled {
                paths.push(PathBuilder::fill());
            }
            let width = if mark.filled { 0. } else { STROKE } + grow * 2.;
            if width > 0. {
                paths.push(PathBuilder::stroke(px(width * unit)));
            }
            for mut path in paths {
                for (ix, (x, y)) in mark.points.iter().enumerate() {
                    let at = bounds.origin + point(px(*x), px(*y));
                    if ix == 0 {
                        path.move_to(at);
                    } else {
                        path.line_to(at);
                    }
                }
                if mark.closed {
                    path.close();
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, rgb(color));
                }
            }
        }
    };
    draw(LIGHT, annotation::EDGE);
    draw(color.hex(), 0.);
}

/// Darkens the image around a region, so it is clear which one is meant.
fn paint_spotlight(geometry: &AnnotationGeometry, bounds: Bounds<Pixels>, window: &mut Window) {
    if !matches!(
        geometry,
        AnnotationGeometry::Rect { .. } | AnnotationGeometry::Ellipse { .. }
    ) {
        return;
    }
    let (w, h) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
    // The even-odd rule leaves the inner outline open.
    let mut path = PathBuilder::fill();
    let outer = vec![(0., 0.), (w, 0.), (w, h), (0., h)];
    let inner = geometry.marks(w, h, 1.).into_iter().map(|mark| mark.points);
    for points in std::iter::once(outer).chain(inner) {
        for (ix, (x, y)) in points.into_iter().enumerate() {
            let at = bounds.origin + point(px(x), px(y));
            if ix == 0 {
                path.move_to(at);
            } else {
                path.line_to(at);
            }
        }
        path.close();
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, black(0.45));
    }
}

/// Where a region's note goes: above it, else below, else beside it, and only
/// inside it when it fills the window. `taken` is what it should not cover.
/// The flag says that the note grows upwards.
fn place_note(
    region: Bounds<Pixels>,
    note: Size<Pixels>,
    room: Bounds<Pixels>,
    taken: &[Bounds<Pixels>],
) -> (Bounds<Pixels>, bool) {
    let gap = px(NOTE_GAP);
    let within = |x: Pixels| x.min(room.right() - note.width).max(room.left());
    let (above, below) = (region.top() - gap - note.height, region.bottom() + gap);
    let (left, right) = (within(region.left()), within(region.right() - note.width));
    let beside = region.top().max(room.top());
    let places = [
        (left, above),
        (left, below),
        (right, above),
        (right, below),
        (region.right() + gap, beside),
        (region.left() - gap - note.width, beside),
    ]
    .map(|(x, y)| Bounds::new(point(x, y), note));
    let fits = |place: &&Bounds<Pixels>| {
        place.left() >= room.left()
            && place.right() <= room.right()
            && place.top() >= room.top()
            && place.bottom() <= room.bottom()
    };
    let place = places
        .iter()
        .filter(fits)
        .find(|place| !taken.iter().any(|other| other.intersects(place)))
        .or_else(|| places.iter().find(fits))
        .copied()
        .unwrap_or_else(|| {
            let y = (region.top() + gap)
                .min(room.bottom() - note.height)
                .max(room.top());
            Bounds::new(point(within(region.left() + gap), y), note)
        });
    (place, place.top() == above)
}

/// Roughly how large a note is, enough to keep it clear of the others: a typed
/// one wraps in its fixed width, the others show one line.
fn note_size(text: &str, open: bool) -> Size<Pixels> {
    let wide = |text: &str| -> f32 {
        text.chars()
            .map(|c| if c.is_ascii() { 7.5 } else { 13.5 })
            .sum()
    };
    if !open {
        return size(px((wide(text) + 50.).min(NOTE_MAX_SHOWN)), px(NOTE_HEIGHT));
    }
    // The number, the delete button and the space around them.
    let room = NOTE_WIDTH - 80.;
    let rows: f32 = text
        .split('\n')
        .map(|line| (wide(line) / room).ceil().max(1.))
        .sum();
    size(px(NOTE_WIDTH), px(NOTE_HEIGHT + 20. * (rows.min(5.) - 1.)))
}

fn draft_to_geometry(tool: AnnotationTool, pts: &[NormPoint]) -> Option<AnnotationGeometry> {
    match tool {
        AnnotationTool::Rect => {
            let start = *pts.first()?;
            let end = *pts.last()?;
            Some(AnnotationGeometry::Rect { start, end })
        }
        AnnotationTool::Ellipse => {
            let start = *pts.first()?;
            let end = *pts.last()?;
            Some(AnnotationGeometry::Ellipse { start, end })
        }
        AnnotationTool::Arrow => {
            let start = *pts.first()?;
            let end = *pts.last()?;
            Some(AnnotationGeometry::Arrow { start, end })
        }
        AnnotationTool::Brush => {
            if pts.len() < 2 {
                return None;
            }
            Some(AnnotationGeometry::Brush {
                points: pts.to_vec(),
            })
        }
    }
}

pub(crate) struct Closed;

pub(crate) struct Annotated {
    pub path: PathBuf,
    pub origin: Origin,
    pub notes: Option<String>,
    pub target: Entity<Conversation>,
}

/// A region being moved by its badge or resized by one of its handles.
struct Edit {
    region: u64,
    /// `None` moves the whole shape.
    handle: Option<usize>,
    origin: AnnotationGeometry,
    from: Point<Pixels>,
    changed: bool,
}

/// A shape being drawn.
struct Draft {
    tool: AnnotationTool,
    color: AnnotationColor,
    points: Vec<NormPoint>,
    from: Point<Pixels>,
}

struct Note {
    input: Entity<Input>,
    _events: [Subscription; 2],
}

pub(crate) struct ImageLightbox {
    source: Source,
    alt: SharedString,
    origin: Origin,
    target: Option<Entity<Conversation>>,
    /// The first badge number, after those already in the image or the draft.
    first_number: usize,
    image: Option<Arc<RenderImage>>,
    failed: bool,
    /// The close button, where a preview starts.
    focus: FocusHandle,
    /// The image while it is annotated: Enter there must not close it.
    canvas_focus: FocusHandle,
    restore: Option<FocusHandle>,
    viewport: Size<Pixels>,
    image_size: Size<Pixels>,
    view: View,
    transition: Option<(View, Instant)>,
    drag: Option<(View, Point<Pixels>)>,
    annotating: bool,
    active_tool: AnnotationTool,
    document: AnnotationDocument,
    draft: Option<Draft>,
    edit: Option<Edit>,
    /// The region whose note is open.
    selected_region: Option<u64>,
    notes: HashMap<u64, Note>,
    applying: bool,
    export_error: Option<SharedString>,
}
impl EventEmitter<Closed> for ImageLightbox {}
impl EventEmitter<Annotated> for ImageLightbox {}

impl ImageLightbox {
    pub(crate) fn new(open: Open, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = |path: &PathBuf| {
            path.file_name().map_or(0, |name| {
                annotation::highest_number(&name.to_string_lossy())
            })
        };
        // One message may carry several annotated images, and an image may be
        // annotated twice: every number means one region.
        let highest = open
            .target
            .iter()
            .flat_map(|chat| chat.read(cx).attachments().iter().map(name))
            .chain([
                annotation::highest_number(&open.alt),
                match &open.source {
                    Source::Path(path) => name(path),
                    Source::Embedded { .. } | Source::Shown(_) => 0,
                },
            ])
            .max()
            .unwrap_or(0);
        let restore = window.focused(cx);
        let focus = cx.focus_handle();
        let canvas_focus = cx.focus_handle();
        // Opened from a file or the composer, the image is there to be marked:
        // the first drag already draws.
        let annotating = open.target.is_some() && open.origin != Origin::Message;
        window.focus(if annotating { &canvas_focus } else { &focus }, cx);
        if let Source::Embedded { data, mime } = &open.source {
            let data = data.clone();
            let format = ImageFormat::from_mime_type(mime).unwrap_or(ImageFormat::Png);
            let renderer = cx.svg_renderer();
            let work = cx.background_executor().spawn(async move {
                let bytes = natsu_core::composer::decode_image_data(&data).ok()?;
                Image::from_bytes(format, bytes)
                    .to_image_data(renderer)
                    .ok()
            });
            cx.spawn(async move |this, cx| {
                let image = work.await;
                let _ = this.update(cx, |this, cx| {
                    this.failed = image.is_none();
                    this.image = image;
                    cx.notify();
                });
            })
            .detach();
        }
        // GPUI keeps decoded files and atlas sprites until told; closing the
        // preview must give back the full-resolution copy.
        cx.on_release(|this, cx| {
            if let Some(image) = this.image.take()
                && !matches!(this.source, Source::Shown(_))
            {
                cx.drop_image(image, None);
            }
            if let Source::Path(path) = &this.source {
                cx.remove_asset::<ImgResourceLoader>(&path.clone().into());
            }
        })
        .detach();
        let image = match &open.source {
            Source::Shown(file) => Some(file.image.clone()),
            _ => None,
        };
        Self {
            annotating,
            source: open.source,
            alt: open.alt,
            origin: open.origin,
            target: open.target,
            first_number: highest + 1,
            image,
            failed: false,
            focus,
            canvas_focus,
            restore,
            viewport: window.viewport_size(),
            image_size: size(px(0.), px(0.)),
            view: View::IDENTITY,
            transition: None,
            drag: None,
            active_tool: AnnotationTool::Rect,
            document: AnnotationDocument::new(),
            draft: None,
            edit: None,
            selected_region: None,
            notes: HashMap::new(),
            applying: false,
            export_error: None,
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(restore) = self.restore.take() {
            window.focus(&restore, cx);
        }
        cx.emit(Closed);
    }

    /// Closes the preview, asking first when that would throw marks away.
    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if self.applying || window.has_active_prompt() {
            return;
        }
        if self.document.is_empty() {
            self.close(window, cx);
            return;
        }
        let answer = window.prompt(
            PromptLevel::Critical,
            tr("Discard annotations?"),
            Some(tr("The marks and notes on this image are not applied yet.")),
            &crate::modal::confirm_buttons(tr("Discard")),
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update_in(cx, |this, window, cx| this.close(window, cx));
            }
        })
        .detach();
    }

    /// Escape leaves what is going on before it closes the preview: a drag
    /// first, then a note.
    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.draft.take().is_some() || self.cancel_edit() {
            cx.stop_propagation();
            cx.notify();
        } else if self.selected_region.is_some() {
            cx.stop_propagation();
            self.select(None, window, cx);
        } else {
            self.request_close(window, cx);
        }
    }

    fn cancel_edit(&mut self) -> bool {
        let Some(edit) = self.edit.take() else {
            return false;
        };
        if edit.changed {
            self.document.undo();
        }
        true
    }

    fn toggle_annotate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.image.is_none() || self.target.is_none() || self.applying {
            return;
        }
        self.annotating = !self.annotating;
        self.drag = None;
        self.draft = None;
        self.edit = None;
        self.export_error = None;
        self.select(None, window, cx);
    }

    fn sync_notes_from_inputs(&mut self, cx: &App) {
        for (id, note) in &self.notes {
            self.document.set_note(*id, &note.input.read(cx).content);
        }
    }

    /// Gives every region a note field, and only those.
    fn ensure_note_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let regions = self.document.regions();
        self.notes
            .retain(|id, _| regions.iter().any(|region| region.id == *id));
        for (ix, region) in regions.iter().enumerate() {
            let n = (ix + self.first_number).to_string();
            let label = tr_fmt("Note for region {n}", &[("n", &n)]);
            if let Some(note) = self.notes.get(&region.id) {
                note.input.update(cx, |input, _| input.set_label(label));
                continue;
            }
            let input = cx.new(|cx| {
                let mut input = Input::region_note(label, cx);
                if !region.note.is_empty() {
                    input.set_text(region.note.clone(), cx);
                }
                input
            });
            let events = [
                cx.subscribe_in(&input, window, |this, _, _: &Submitted, window, cx| {
                    this.select(None, window, cx)
                }),
                cx.subscribe_in(
                    &input,
                    window,
                    |this, _, _: &AlternateSubmitted, window, cx| {
                        this.apply_annotations(window, cx)
                    },
                ),
            ];
            self.notes.insert(
                region.id,
                Note {
                    input,
                    _events: events,
                },
            );
        }
    }

    /// Opens a region's note to type in, or closes the open one.
    fn select(&mut self, id: Option<u64>, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_notes_from_inputs(cx);
        self.selected_region = id;
        let focus = id.and_then(|id| self.notes.get(&id)).map_or_else(
            || self.canvas_focus.clone(),
            |note| note.input.focus_handle(cx),
        );
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Image pixels per design unit for a mark drawn at the current zoom.
    fn draw_unit(&self) -> f32 {
        let natural = self.natural_size();
        annotation::unit_for(
            self.image_bounds(self.displayed_view()).size.width.as_f32(),
            natural.width.as_f32() as u32,
            natural.height.as_f32() as u32,
        )
    }

    fn natural_size(&self) -> Size<Pixels> {
        self.image.as_ref().map_or_else(Default::default, |image| {
            image.size(0).map(|side| px(side.0 as f32))
        })
    }

    fn start_edit(
        &mut self,
        id: u64,
        handle: Option<usize>,
        from: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        if self.applying || !self.annotating {
            return;
        }
        self.select(Some(id), window, cx);
        self.edit = self.document.region(id).map(|region| Edit {
            region: id,
            handle,
            origin: region.geometry.clone(),
            from,
            changed: false,
        });
    }

    fn drag_edit(&mut self, to: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let bounds = self.image_bounds(self.displayed_view());
        let Some(edit) = &mut self.edit else {
            return;
        };
        let dx = (to.x - edit.from.x).as_f32();
        let dy = (to.y - edit.from.y).as_f32();
        // A click on a badge selects; it does not nudge the shape.
        if !edit.changed && dx.hypot(dy) < 3. {
            return;
        }
        let dx = dx / bounds.size.width.as_f32().max(1.);
        let dy = dy / bounds.size.height.as_f32().max(1.);
        let geometry = match edit.handle {
            None => edit.origin.moved(dx, dy),
            Some(ix) => {
                let handle = edit.origin.handles()[ix];
                edit.origin
                    .with_handle(ix, NormPoint::new(handle.x + dx, handle.y + dy))
            }
        };
        self.document
            .set_geometry(edit.region, geometry, !edit.changed);
        if !edit.changed {
            // Undo right after a drag takes back the drag, not the note's text.
            window.focus(&self.canvas_focus, cx);
        }
        edit.changed = true;
        cx.notify();
    }

    fn finish_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.draft.take() else {
            return;
        };
        cx.notify();
        let bounds = self.image_bounds(self.displayed_view());
        let geometry = draft_to_geometry(draft.tool, &draft.points).filter(|geometry| {
            let (left, top, right, bottom) = geometry.bounds();
            let w = (right - left) * bounds.size.width.as_f32();
            let h = (bottom - top) * bounds.size.height.as_f32();
            match draft.tool {
                AnnotationTool::Rect | AnnotationTool::Ellipse => w.min(h) >= 4.,
                AnnotationTool::Arrow | AnnotationTool::Brush => w.hypot(h) >= 6.,
            }
        });
        if let Some(geometry) = geometry {
            let unit = self.draw_unit();
            let id = self.document.push_region(draft.color, geometry, unit);
            self.ensure_note_inputs(window, cx);
            self.select(Some(id), window, cx);
        } else if bounds.contains(&draft.from) {
            // A click opens the note of the region it is in.
            if let Some(id) = draft
                .points
                .first()
                .and_then(|at| self.document.region_at(*at))
            {
                self.select(Some(id), window, cx);
            }
        } else if self.document.is_empty() {
            self.request_close(window, cx);
        }
    }

    /// After regions came or went: a note stays open only with its region, and
    /// the next Undo is about the shapes again.
    fn regions_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_note_inputs(window, cx);
        let selected = self
            .selected_region
            .filter(|id| self.document.region(*id).is_some());
        self.select(selected, window, cx);
        window.focus(&self.canvas_focus, cx);
    }

    fn delete_region(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_notes_from_inputs(cx);
        if !self.applying && self.document.delete_region(id) {
            self.regions_changed(window, cx);
        }
    }

    fn undo_annotation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.annotating || self.applying || self.edit.is_some() {
            return;
        }
        self.sync_notes_from_inputs(cx);
        if self.document.undo() {
            self.regions_changed(window, cx);
        }
        cx.stop_propagation();
    }

    fn redo_annotation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.annotating || self.applying || self.edit.is_some() {
            return;
        }
        self.sync_notes_from_inputs(cx);
        if self.document.redo() {
            self.regions_changed(window, cx);
        }
        cx.stop_propagation();
    }

    fn apply_annotations(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(target), Some(image)) = (self.target.clone(), self.image.clone()) else {
            return;
        };
        if self.applying || self.document.is_empty() {
            return;
        }
        self.sync_notes_from_inputs(cx);
        self.applying = true;
        self.export_error = None;
        cx.notify();

        let chat = target.read(cx);
        let origin = self.origin.clone();
        let replaced = match &origin {
            Origin::Composer(path) => Some(path.clone()),
            Origin::Message | Origin::File => None,
        };
        let regions = self.document.regions().to_vec();
        let notes = format_region_notes(&regions, self.first_number);
        let job = export::Job {
            image,
            regions,
            first_number: self.first_number,
            photo: match &self.source {
                Source::Path(path) => natsu_core::composer::image_mime(path) == Some("image/jpeg"),
                Source::Embedded { mime, .. } => mime.as_ref() == "image/jpeg",
                Source::Shown(file) => file.photo,
            },
            beside: chat
                .attachments()
                .iter()
                .filter(|path| Some(*path) != replaced.as_ref())
                .cloned()
                .collect(),
            output_dir: chat.annotation_output_dir(),
        };
        let renderer = cx.svg_renderer();
        let work = cx
            .background_executor()
            .spawn(async move { job.run(&renderer) });

        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.applying = false;
                match result {
                    Ok(path) => {
                        cx.emit(Annotated {
                            path,
                            origin,
                            notes,
                            target,
                        });
                        this.close(window, cx);
                    }
                    Err(err) => {
                        this.export_error = Some(match err.as_str() {
                            "Attachments must total 20 MB or less." => {
                                tr("Attachments must total 20 MB or less.").into()
                            }
                            "Attach up to 20 files at a time." => {
                                tr("Attach up to 20 files at a time.").into()
                            }
                            _ => err.into(),
                        });
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn displayed_view(&self) -> View {
        let Some((from, born)) = self.transition else {
            return self.view;
        };
        let t = crate::reveal::bezier(
            (born.elapsed().as_secs_f32() / 0.06).min(1.),
            0.,
            0.,
            0.58,
            1.,
        );
        View {
            scale: from.scale + (self.view.scale - from.scale) * t,
            x: from.x + (self.view.x - from.x) * t,
            y: from.y + (self.view.y - from.y) * t,
        }
    }

    fn set_view(&mut self, next: View, cx: &mut Context<Self>) {
        let next = next.clamp(self.stage().size, self.image_size);
        if next != self.view {
            self.transition = self
                .drag
                .is_none()
                .then(|| (self.displayed_view(), Instant::now()));
            self.view = next;
            cx.notify();
        }
    }

    fn zoom_at(&mut self, scale: f32, pointer: Point<Pixels>, cx: &mut Context<Self>) {
        let stage = self.stage();
        self.set_view(
            self.view
                .zoom_at(scale, pointer - stage.origin, stage.size, self.image_size),
            cx,
        );
    }

    fn zoom_key(&mut self, factor: f32, cx: &mut Context<Self>) {
        self.zoom_at(self.view.scale * factor, self.stage().center(), cx);
        cx.stop_propagation();
    }

    fn image_bounds(&self, view: View) -> Bounds<Pixels> {
        let dimensions = size(
            self.image_size.width * view.scale,
            self.image_size.height * view.scale,
        );
        let center = self.stage().center();
        Bounds::new(
            point(
                center.x - dimensions.width / 2. + px(view.x),
                center.y - dimensions.height / 2. + px(view.y),
            ),
            dimensions,
        )
    }

    /// The part of the window the image is centred in.
    fn stage(&self) -> Bounds<Pixels> {
        let top = px(if self.annotating { TOOLBAR_ROOM } else { 0. });
        Bounds::new(
            point(px(0.), top),
            size(
                self.viewport.width,
                (self.viewport.height - top).max(px(0.)),
            ),
        )
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tool_btn = |tool: AnnotationTool,
                        icon_name: &'static str,
                        label: String,
                        selector: &'static str,
                        active: bool| {
            div()
                .id(selector)
                .debug_selector(move || selector.into())
                .role(Role::Button)
                .aria_label(label.clone())
                .tip(label)
                .size(px(30.))
                .rounded_lg()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .tab_index(0)
                .focus_visible(focus_ring)
                .when(active, |d| d.bg(accent_color()).text_color(white(1.)))
                .when(!active, |d| {
                    d.text_color(white(0.75))
                        .hover(|s| s.bg(white(0.12)).text_color(white(1.)))
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.active_tool = tool;
                    cx.notify();
                    cx.stop_propagation();
                }))
                .child(icon(icon_name, 15.).text_color(if active { white(1.) } else { white(0.8) }))
        };

        let can_undo = self.document.can_undo() && !self.applying;
        let can_redo = self.document.can_redo() && !self.applying;
        let can_apply = !self.document.is_empty() && !self.applying;
        let active_tool = self.active_tool;
        // An image waiting in the composer is already part of the message.
        let apply = if self.applying {
            tr("Applying…")
        } else if matches!(self.origin, Origin::Composer(_)) {
            tr("Done")
        } else {
            tr("Add to message")
        };

        div()
            .id("annotation-toolbar")
            .debug_selector(|| "annotation-toolbar".into())
            .absolute()
            .top(px(16.))
            .left_0()
            .right_0()
            .flex()
            // A narrow window needs the right side for the buttons there.
            .map(|d| {
                if self.viewport.width < px(780.) {
                    d.pl(px(16.))
                } else {
                    d.justify_center()
                }
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .px(px(8.))
                    .py(px(5.))
                    .rounded_xl()
                    .border_1()
                    .border_color(white(0.16))
                    .bg(black(0.78))
                    .shadow_lg()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(tool_btn(
                        AnnotationTool::Rect,
                        "annotate-rect",
                        tr("Rectangle").into(),
                        "annotation-tool-rect",
                        active_tool == AnnotationTool::Rect,
                    ))
                    .child(tool_btn(
                        AnnotationTool::Ellipse,
                        "annotate-ellipse",
                        tr("Ellipse").into(),
                        "annotation-tool-ellipse",
                        active_tool == AnnotationTool::Ellipse,
                    ))
                    .child(tool_btn(
                        AnnotationTool::Arrow,
                        "annotate-arrow",
                        tr("Arrow").into(),
                        "annotation-tool-arrow",
                        active_tool == AnnotationTool::Arrow,
                    ))
                    .child(tool_btn(
                        AnnotationTool::Brush,
                        "annotate-brush",
                        tr("Brush").into(),
                        "annotation-tool-brush",
                        active_tool == AnnotationTool::Brush,
                    ))
                    .child(div().w(px(1.)).h(px(18.)).mx(px(4.)).bg(white(0.16)))
                    .child(
                        div()
                            .id("annotation-undo")
                            .debug_selector(|| "annotation-undo".into())
                            .role(Role::Button)
                            .aria_label(tr("Undo"))
                            .tip(tr("Undo"))
                            .size(px(30.))
                            .rounded_lg()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(can_undo, |d| {
                                d.cursor_pointer()
                                    .tab_index(0)
                                    .focus_visible(focus_ring)
                                    .text_color(white(0.85))
                                    .hover(|s| s.bg(white(0.12)).text_color(white(1.)))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.undo_annotation(window, cx)
                                    }))
                            })
                            .when(!can_undo, |d| d.text_color(white(0.3)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(icon("undo", 15.).text_color(if can_undo {
                                white(0.85)
                            } else {
                                white(0.3)
                            })),
                    )
                    .child(
                        div()
                            .id("annotation-redo")
                            .debug_selector(|| "annotation-redo".into())
                            .role(Role::Button)
                            .aria_label(tr("Redo"))
                            .tip(tr("Redo"))
                            .size(px(30.))
                            .rounded_lg()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(can_redo, |d| {
                                d.cursor_pointer()
                                    .tab_index(0)
                                    .focus_visible(focus_ring)
                                    .text_color(white(0.85))
                                    .hover(|s| s.bg(white(0.12)).text_color(white(1.)))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.redo_annotation(window, cx)
                                    }))
                            })
                            .when(!can_redo, |d| d.text_color(white(0.3)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(icon("redo", 15.).text_color(if can_redo {
                                white(0.85)
                            } else {
                                white(0.3)
                            })),
                    )
                    .child(div().w(px(1.)).h(px(18.)).mx(px(4.)).bg(white(0.16)))
                    .child(
                        div()
                            .id("annotation-apply")
                            .debug_selector(|| "annotation-apply".into())
                            .role(Role::Button)
                            .aria_label(apply)
                            .tip(format!(
                                "{apply} ({})",
                                if cfg!(target_os = "macos") {
                                    "⌘↩"
                                } else {
                                    "Ctrl+Enter"
                                }
                            ))
                            .h(px(30.))
                            .px(px(12.))
                            .rounded_lg()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .when(can_apply, |d| {
                                d.bg(accent_color())
                                    .text_color(white(1.))
                                    .cursor_pointer()
                                    .tab_index(0)
                                    .focus_visible(focus_ring)
                                    .hover(|s| s.opacity(0.9))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.apply_annotations(window, cx);
                                        cx.stop_propagation();
                                    }))
                            })
                            .when(!can_apply, |d| d.bg(white(0.12)).text_color(white(0.4)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(icon("check", 13.).text_color(if can_apply {
                                white(1.)
                            } else {
                                white(0.4)
                            }))
                            .child(apply),
                    ),
            )
    }

    /// The corners that resize the selected shape. The one under the badge is
    /// left out: dragging the badge moves the shape.
    fn render_handles(
        &self,
        width: f32,
        height: f32,
        cx: &mut Context<Self>,
    ) -> Vec<impl IntoElement + use<>> {
        let region = self
            .selected_region
            .filter(|_| self.annotating && !self.applying)
            .and_then(|id| self.document.region(id));
        let Some(AnnotationRegion { id, geometry, .. }) = region else {
            return Vec::new();
        };
        let id = *id;
        geometry
            .handles()
            .into_iter()
            .enumerate()
            .filter(|(_, at)| *at != geometry.badge_anchor())
            .map(|(ix, at)| {
                div()
                    .id(("annotation-handle", ix))
                    .debug_selector(move || format!("annotation-handle-{ix}"))
                    .absolute()
                    .left(px(at.x * width - HANDLE / 2.))
                    .top(px(at.y * height - HANDLE / 2.))
                    .size(px(HANDLE))
                    .rounded(px(3.))
                    .bg(black(0.75))
                    .border_2()
                    .border_color(white(1.))
                    .shadow_md()
                    .cursor(CursorStyle::PointingHand)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                            this.start_edit(id, Some(ix), event.position, window, cx);
                        }),
                    )
            })
            .collect()
    }

    /// Every region's note, attached to it: the open one to type in, the others
    /// as they read. `image` is where the image is shown.
    fn render_notes(&self, image: Bounds<Pixels>, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        // While a shape is drawn, notes would be in the way.
        if !self.annotating || self.draft.is_some() {
            return Vec::new();
        }
        let room = Bounds::new(
            point(px(NOTE_MARGIN), px(TOOLBAR_ROOM)),
            size(
                (self.viewport.width - px(NOTE_MARGIN * 2.)).max(px(0.)),
                (self.viewport.height - px(TOOLBAR_ROOM + NOTE_MARGIN)).max(px(0.)),
            ),
        );
        let mut regions: Vec<(usize, &AnnotationRegion)> =
            self.document.regions().iter().enumerate().collect();
        // The open note chooses its place first, and is drawn on top.
        regions.sort_by_key(|(_, region)| Some(region.id) != self.selected_region);
        let mut taken = Vec::new();
        let mut notes = Vec::new();
        for (ix, region) in regions {
            let (left, top, right, bottom) = region.geometry.bounds();
            let at =
                |x: f32, y: f32| image.origin + point(image.size.width * x, image.size.height * y);
            let shown = Bounds::from_corners(at(left, top), at(right, bottom));
            let selected = self.selected_region == Some(region.id);
            let Some(note) = self.notes.get(&region.id) else {
                continue;
            };
            let text = note.input.read(cx).content.trim().to_owned();
            if !selected && (text.is_empty() || !shown.intersects(&room)) {
                continue;
            }
            let mut wanted = note_size(&text, selected);
            wanted.width = wanted.width.min(room.size.width);
            let (place, up) = place_note(shown, wanted, room, &taken);
            taken.push(place);
            if selected {
                taken.push(shown);
            }
            notes.push(self.render_note(ix, region, note, text, place, up, cx));
        }
        notes.reverse();
        notes
    }

    #[allow(clippy::too_many_arguments)]
    fn render_note(
        &self,
        ix: usize,
        region: &AnnotationRegion,
        note: &Note,
        text: String,
        place: Bounds<Pixels>,
        up: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let num = ix + self.first_number;
        let n = num.to_string();
        let id = region.id;
        let selected = self.selected_region == Some(id);
        let delete = tr_fmt("Delete annotation {n}", &[("n", &n)]);
        div()
            .id(("annotation-note", id as usize))
            .debug_selector(move || format!("annotation-note-{num}"))
            .absolute()
            .left(place.left())
            // A longer text grows away from its region.
            .map(|d| {
                if up {
                    d.bottom(self.viewport.height - place.bottom())
                } else {
                    d.top(place.top())
                }
            })
            .map(|d| {
                if selected {
                    d.w(place.size.width)
                } else {
                    d.max_w(px(NOTE_MAX_SHOWN))
                }
            })
            .min_h(px(NOTE_HEIGHT))
            .px(px(9.))
            .py(px(8.))
            .flex()
            .items_start()
            .gap(px(8.))
            .rounded(px(20.))
            .border_1()
            .border_color(content(if selected { 0.22 } else { 0.1 }))
            // A note is an ordinary field, whose text follows the theme.
            .bg(floating_fill())
            .text_color(content(1.))
            .text_size(px(13.))
            .line_height(px(22.))
            .shadow_lg()
            .when(!selected, |d| {
                d.role(Role::Button)
                    .aria_label(tr_fmt("Note for region {n}", &[("n", &n)]))
                    .cursor_pointer()
                    .when(self.selected_region.is_some(), |d| d.opacity(0.6))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    if !this.applying {
                        this.select(Some(id), window, cx);
                    }
                }),
            )
            .child(
                div()
                    .size(px(22.))
                    .flex_shrink_0()
                    .rounded(px(11.))
                    .rounded_bl(px(BADGE_CORNER))
                    .bg(rgb(region.color.hex()))
                    .text_color(rgb(LIGHT))
                    .text_size(px(DIGITS))
                    .font_weight(FontWeight::BOLD)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(n),
            )
            .map(|d| {
                if !selected {
                    return d.child(div().min_w_0().truncate().child(text));
                }
                d.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .py(px(1.))
                        .child(note.input.clone()),
                )
                .child(
                    div()
                        .id("annotation-delete")
                        .debug_selector(|| "annotation-delete".into())
                        .role(Role::Button)
                        .aria_label(delete.clone())
                        .tip(delete)
                        .size(px(22.))
                        .flex_shrink_0()
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .tab_index(0)
                        .focus_visible(focus_ring)
                        .hover(|s| s.bg(content(0.12)))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.delete_region(id, window, cx);
                            cx.stop_propagation();
                        }))
                        .child(icon("trash", 13.).text_color(content(0.7))),
                )
            })
            .into_any_element()
    }
}

impl Render for ImageLightbox {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.image.is_none()
            && !self.failed
            && let Source::Path(path) = &self.source
            && let Some(result) = window.use_asset::<ImgResourceLoader>(&path.clone().into(), cx)
        {
            match result {
                Ok(image) => self.image = Some(image),
                Err(_) => self.failed = true,
            }
        }
        self.viewport = window.viewport_size();
        if let Some(image) = &self.image {
            let natural = image.size(0);
            self.image_size = fitted_size(
                size(px(natural.width.0 as f32), px(natural.height.0 as f32)),
                self.stage().size,
            );
        }
        let stage = self.stage().size;
        self.view = self.view.clamp(stage, self.image_size);
        let view = self.displayed_view().clamp(stage, self.image_size);
        if self
            .transition
            .is_some_and(|(_, born)| born.elapsed().as_secs_f32() < 0.06)
        {
            window.request_animation_frame();
        } else {
            self.transition = None;
        }
        let bounds = self.image_bounds(view);
        let zoomed = self.view.scale > MIN_SCALE;
        let annotating = self.annotating;
        let natural = self.natural_size();
        // The screen size of one image pixel.
        let shown = bounds.size.width.as_f32() / natural.width.as_f32().max(1.);
        let draw_unit = self.draw_unit() * shown;
        let regions_for_paint = self.document.regions().to_vec();
        let draft_for_paint = self.draft.as_ref().and_then(|draft| {
            draft_to_geometry(draft.tool, &draft.points).map(|geom| (draft.color, geom))
        });
        let spotlight = match &draft_for_paint {
            Some((_, geometry)) => Some(geometry.clone()),
            None => self
                .selected_region
                .and_then(|id| self.document.region(id))
                .map(|region| region.geometry.clone()),
        };

        div()
            .id("image-lightbox")
            .debug_selector(|| "image-lightbox".into())
            .role(Role::Dialog)
            .aria_label(tr_fmt("Image preview: {alt}", &[("alt", &self.alt)]))
            .key_context("ImageLightbox")
            .track_focus(&self.canvas_focus)
            .absolute()
            .top_0()
            .left_0()
            .w(self.viewport.width)
            .h(self.viewport.height)
            .overflow_hidden()
            .on_action(cx.listener(|this, _: &Close, window, cx| this.escape(window, cx)))
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| this.zoom_key(KEY_ZOOM_STEP, cx)))
            .on_action(
                cx.listener(|this, _: &ZoomOut, _, cx| this.zoom_key(1. / KEY_ZOOM_STEP, cx)),
            )
            .on_action(cx.listener(|this, _: &ResetZoom, _, cx| {
                this.set_view(View::IDENTITY, cx);
                cx.stop_propagation();
            }))
            .on_action(
                cx.listener(|this, _: &UndoAnnotation, window, cx| {
                    this.undo_annotation(window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &RedoAnnotation, window, cx| {
                    this.redo_annotation(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &ApplyAnnotations, window, cx| {
                this.apply_annotations(window, cx);
                cx.stop_propagation();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    let img_bounds = this.image_bounds(this.displayed_view());
                    if this.annotating {
                        // A drag may start beside the image, to reach its edge.
                        if this.image.is_some() && !this.applying {
                            let at = screen_to_normalized(
                                event.position.x.as_f32(),
                                event.position.y.as_f32(),
                                img_bounds.origin.x.as_f32(),
                                img_bounds.origin.y.as_f32(),
                                img_bounds.size.width.as_f32(),
                                img_bounds.size.height.as_f32(),
                            );
                            this.transition = None;
                            this.export_error = None;
                            this.select(None, window, cx);
                            this.draft = Some(Draft {
                                tool: this.active_tool,
                                color: this.document.next_color(this.first_number),
                                points: vec![at, at],
                                from: event.position,
                            });
                        } else if this.failed {
                            this.request_close(window, cx);
                        }
                        return;
                    }
                    if !img_bounds.contains(&event.position) || this.image.is_none() {
                        this.request_close(window, cx);
                    } else if event.click_count == 2 {
                        this.drag = None;
                        if this.view.scale > MIN_SCALE {
                            this.set_view(View::IDENTITY, cx);
                        } else {
                            this.zoom_at(DOUBLE_CLICK_SCALE, event.position, cx);
                        }
                    } else if this.view.scale > MIN_SCALE {
                        this.transition = None;
                        this.drag = Some((this.view, event.position));
                        cx.notify();
                    }
                }),
            )
            // focus-exempt: mouse click propagation stop on zoomable canvas
            .on_click(cx.listener(|this, _, window, cx| {
                this.finish_draft(window, cx);
                this.drag = None;
                this.edit = None;
                cx.stop_propagation();
            }))
            .on_mouse_move(
                cx.listener(|this, event: &gpui::MouseMoveEvent, window, cx| {
                    if this.annotating {
                        if this.edit.is_some() {
                            if event.pressed_button == Some(MouseButton::Left) {
                                this.drag_edit(event.position, window, cx);
                            } else {
                                this.edit = None;
                            }
                        } else if this.draft.is_some() {
                            if event.pressed_button == Some(MouseButton::Left) {
                                let img_bounds = this.image_bounds(this.displayed_view());
                                let pt = screen_to_normalized(
                                    event.position.x.as_f32(),
                                    event.position.y.as_f32(),
                                    img_bounds.origin.x.as_f32(),
                                    img_bounds.origin.y.as_f32(),
                                    img_bounds.size.width.as_f32(),
                                    img_bounds.size.height.as_f32(),
                                );
                                if let Some(Draft {
                                    tool, points: pts, ..
                                }) = &mut this.draft
                                {
                                    if *tool == AnnotationTool::Brush {
                                        let push = pts.last().is_none_or(|prev| {
                                            let dx = pt.x - prev.x;
                                            let dy = pt.y - prev.y;
                                            (dx * dx + dy * dy).sqrt() >= 0.002
                                        });
                                        if push {
                                            pts.push(pt);
                                        }
                                    } else if pts.len() >= 2 {
                                        pts[1] = pt;
                                    } else {
                                        pts.push(pt);
                                    }
                                }
                                cx.notify();
                            } else {
                                this.finish_draft(window, cx);
                            }
                        }
                        cx.stop_propagation();
                        return;
                    }
                    if let Some((origin, pointer)) = this.drag {
                        if event.pressed_button == Some(MouseButton::Left) {
                            this.set_view(
                                View {
                                    x: origin.x + (event.position.x - pointer.x).as_f32(),
                                    y: origin.y + (event.position.y - pointer.y).as_f32(),
                                    ..origin
                                },
                                cx,
                            );
                        } else {
                            this.drag = None;
                            cx.notify();
                        }
                    }
                    cx.stop_propagation();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.finish_draft(window, cx);
                    this.edit = None;
                    this.drag = None;
                    cx.notify();
                    cx.stop_propagation();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.finish_draft(window, cx);
                    this.edit = None;
                    this.drag = None;
                    cx.notify();
                }),
            )
            .on_scroll_wheel(cx.listener(|this, event: &gpui::ScrollWheelEvent, _, cx| {
                let delta = event.delta.pixel_delta(px(16.));
                if event.modifiers.control || event.modifiers.platform {
                    // GPUI's wheel deltas have the opposite sign to DOM wheel deltas.
                    this.zoom_at(
                        this.view.scale * (delta.y.as_f32() * 0.01).exp(),
                        event.position,
                        cx,
                    );
                } else if this.view.scale > MIN_SCALE {
                    this.set_view(
                        View {
                            x: this.view.x + delta.x.as_f32(),
                            y: this.view.y + delta.y.as_f32(),
                            ..this.view
                        },
                        cx,
                    );
                }
                cx.stop_propagation();
            }))
            .on_pinch(cx.listener(|this, event: &gpui::PinchEvent, _, cx| {
                this.zoom_at(this.view.scale * (1. + event.delta), event.position, cx);
                cx.stop_propagation();
            }))
            .child(
                canvas(
                    |_, _, _| {},
                    |bounds, _, window, _| {
                        let quad = gpui::fill(bounds, black(0.85));
                        #[cfg(any(target_os = "macos", target_os = "windows"))]
                        let quad = quad
                            .border_color(gpui::backdrop_blur_marker(4. * window.scale_factor()));
                        window.paint_quad(quad);
                    },
                )
                .absolute()
                .size_full(),
            )
            .when_some(self.image.clone(), |d, image| {
                let w = bounds.size.width.as_f32();
                let h = bounds.size.height.as_f32();
                d.child(
                    crate::visuals::a11y::accessible_image(
                        "lightbox-image",
                        crate::visuals::a11y::image_alt_label(&self.alt),
                    )
                    .absolute()
                    .left(bounds.left())
                    .top(bounds.top())
                    .w(bounds.size.width)
                    .h(bounds.size.height)
                    .debug_selector(|| "lightbox-image".into())
                    .cursor(if annotating {
                        CursorStyle::Crosshair
                    } else if !zoomed {
                        CursorStyle::PointingHand
                    } else if self.drag.is_some() {
                        CursorStyle::ClosedHand
                    } else {
                        CursorStyle::OpenHand
                    })
                    .shadow(vec![
                        BoxShadow::new(px(0.), px(25.), black(0.25))
                            .blur_radius(px(50.))
                            .spread_radius(px(-12.)),
                    ])
                    .child(img(image).size_full())
                    .when(
                        !regions_for_paint.is_empty() || draft_for_paint.is_some(),
                        |d| {
                            d.child(
                                canvas(
                                    |_, _, _| {},
                                    move |canvas_bounds, _, window, _| {
                                        if let Some(geometry) = &spotlight {
                                            paint_spotlight(geometry, canvas_bounds, window);
                                        }
                                        for region in &regions_for_paint {
                                            paint_region(
                                                &region.geometry,
                                                region.color,
                                                region.unit * shown,
                                                canvas_bounds,
                                                window,
                                            );
                                        }
                                        if let Some((color, ref geom)) = draft_for_paint {
                                            paint_region(
                                                geom,
                                                color,
                                                draw_unit,
                                                canvas_bounds,
                                                window,
                                            );
                                        }
                                    },
                                )
                                .absolute()
                                .inset_0()
                                .size_full(),
                            )
                        },
                    )
                    .children(
                        self.document
                            .regions()
                            .iter()
                            .enumerate()
                            .map(|(idx, region)| {
                                let num = idx + self.first_number;
                                let id = region.id;
                                let unit = region.unit * shown;
                                let side = BADGE * unit;
                                let (cx_, cy_) = region.geometry.badge_center(w, h, unit);
                                div()
                                    .id(("annotation-badge", id as usize))
                                    .debug_selector(move || format!("annotation-badge-{num}"))
                                    .absolute()
                                    .left(px(cx_ - side / 2.))
                                    .top(px(cy_ - side / 2.))
                                    .size(px(side))
                                    .rounded(px(side / 2.))
                                    .rounded_bl(px(BADGE_CORNER * unit))
                                    .bg(rgb(region.color.hex()))
                                    .border(px(BADGE_RING * unit))
                                    .border_color(rgb(LIGHT))
                                    .text_color(rgb(LIGHT))
                                    .text_size(px(DIGITS * unit))
                                    .line_height(px(DIGITS * unit))
                                    .font_weight(FontWeight::BOLD)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(annotating, |d| {
                                        d.cursor(CursorStyle::OpenHand).tip(tr("Drag to move"))
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(
                                            move |this,
                                                  event: &gpui::MouseDownEvent,
                                                  window,
                                                  cx| {
                                                this.start_edit(
                                                    id,
                                                    None,
                                                    event.position,
                                                    window,
                                                    cx,
                                                );
                                            },
                                        ),
                                    )
                                    .child(num.to_string())
                            }),
                    )
                    .children(self.render_handles(w, h, cx)),
                )
            })
            .when(self.failed, |d| {
                d.child(
                    div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(white(0.8))
                        .child(tr("Couldn’t load image")),
                )
            })
            .when(self.annotating, |d| d.child(self.render_toolbar(cx)))
            .children(self.render_notes(bounds, cx))
            .when_some(self.export_error.clone(), |d, err| {
                d.child(
                    div()
                        .debug_selector(|| "annotation-error".into())
                        .absolute()
                        .bottom(px(20.))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px(px(12.))
                                .py(px(6.))
                                .rounded_lg()
                                .bg(rgb(0x991b1b))
                                .text_color(white(0.95))
                                .text_xs()
                                .shadow_md()
                                .child(err),
                        ),
                )
            })
            .child(
                div()
                    .absolute()
                    .top(px(16.))
                    .right(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when(self.image.is_some() && self.target.is_some(), |d| {
                        let active = self.annotating;
                        d.child(
                            div()
                                .id("toggle-annotate-mode")
                                .debug_selector(|| "toggle-annotate-mode".into())
                                .role(Role::Button)
                                .aria_label(if active {
                                    tr("Exit annotate mode")
                                } else {
                                    tr("Annotate")
                                })
                                .h(px(36.))
                                .px(px(12.))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .rounded_full()
                                .border_1()
                                .border_color(if active { accent_color() } else { white(0.15) })
                                .bg(if active { accent_color() } else { black(0.45) })
                                .text_color(if active { white(1.) } else { white(0.85) })
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .shadow_lg()
                                .cursor_pointer()
                                .tab_index(0)
                                .focus_visible(focus_ring)
                                .hover(|s| {
                                    if active {
                                        s.opacity(0.92)
                                    } else {
                                        s.bg(black(0.65)).text_color(white(1.))
                                    }
                                })
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_annotate(window, cx);
                                    cx.stop_propagation();
                                }))
                                .child(icon("pencil", 14.).text_color(if active {
                                    white(1.)
                                } else {
                                    white(0.85)
                                }))
                                .child(tr("Annotate")),
                        )
                    })
                    .child(
                        div()
                            .id("close-image-preview")
                            .group("image-preview-close")
                            .debug_selector(|| "close-image-preview".into())
                            .role(Role::Button)
                            .aria_label(tr("Close image preview"))
                            .tip(tr("Close image preview"))
                            .track_focus(&self.focus)
                            .size(px(36.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .border_1()
                            .border_color(white(0.15))
                            .bg(black(0.45))
                            .text_color(white(0.8))
                            .shadow_lg()
                            .cursor_pointer()
                            .hover(|s| s.bg(black(0.65)).text_color(white(1.)))
                            .focus_visible(|s| s.border_2().border_color(white(0.8)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.request_close(window, cx)),
                            )
                            .child(
                                canvas(
                                    |_, _, _| {},
                                    |bounds, _, window, _| {
                                        #[cfg(any(target_os = "macos", target_os = "windows"))]
                                        window.paint_quad(
                                            gpui::fill(bounds, gpui::transparent_black())
                                                .corner_radii(px(18.))
                                                .border_color(gpui::backdrop_blur_marker(
                                                    12. * window.scale_factor(),
                                                )),
                                        );
                                        #[cfg(not(any(
                                            target_os = "macos",
                                            target_os = "windows"
                                        )))]
                                        let _ = (bounds, window);
                                    },
                                )
                                .absolute()
                                .size_full(),
                            )
                            .child(
                                icon("close", 16.)
                                    .text_color(white(0.8))
                                    .group_hover("image-preview-close", |s| {
                                        s.text_color(white(1.))
                                    }),
                            ),
                    ),
            )
    }
}

/// The button that opens an image file's tab for annotating.
pub(crate) fn annotate_button() -> Stateful<gpui::Div> {
    div()
        .id("annotate-image-file")
        .debug_selector(|| "annotate-image-file".into())
        .role(Role::Button)
        .aria_label(tr("Annotate"))
        .tip(tr("Mark what should change and add it to the chat"))
        .absolute()
        .top(px(12.))
        .right(px(16.))
        .h(px(30.))
        .px(px(12.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded_full()
        .border_1()
        .border_color(content(0.14))
        .bg(floating_fill())
        .text_color(content(0.9))
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .shadow_md()
        .cursor_pointer()
        .tab_index(0)
        .focus_visible(focus_ring)
        .hover(|s| s.border_color(content(0.3)).text_color(content(1.)))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(icon("pencil", 13.).text_color(content(0.8)))
        .child(tr("Annotate"))
}

pub(crate) fn overlay(view: &Entity<ImageLightbox>) -> impl IntoElement {
    gpui::deferred(
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(view.clone()),
    )
    .with_priority(100)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{
        Modifiers, ScrollDelta, ScrollWheelEvent, TestAppContext, TouchPhase, VisualTestContext,
        WindowBounds, WindowOptions,
    };

    #[test]
    fn fit_uses_reacts_24px_padding_without_upscaling_small_images() {
        let viewport = size(px(800.), px(600.));
        assert_eq!(
            fitted_size(size(px(100.), px(50.)), viewport),
            size(px(100.), px(50.))
        );
        assert_eq!(
            fitted_size(size(px(1600.), px(1200.)), viewport),
            size(px(736.), px(552.))
        );
    }

    #[test]
    fn zoom_keeps_the_pointer_pixel_fixed_and_clamps_pan_and_scale() {
        let viewport = size(px(800.), px(600.));
        let image = size(px(752.), px(552.));
        let pointer = point(px(500.), px(350.));
        let zoom = View::IDENTITY.zoom_at(2.5, pointer, viewport, image);
        assert_eq!(
            zoom,
            View {
                scale: 2.5,
                x: -150.,
                y: -75.
            }
        );
        assert_eq!((100. - zoom.x) / zoom.scale, 100.);
        assert_eq!((50. - zoom.y) / zoom.scale, 50.);
        assert_eq!(zoom.zoom_at(0.1, pointer, viewport, image), View::IDENTITY);
        assert_eq!(zoom.zoom_at(100., pointer, viewport, image).scale, 8.);
        assert_eq!(
            View {
                scale: 2.,
                x: 10000.,
                y: -10000.
            }
            .clamp(viewport, image),
            View {
                scale: 2.,
                x: 352.,
                y: -252.
            }
        );
        assert_eq!(
            View {
                scale: 8.,
                x: 100.,
                y: -100.
            }
            .clamp(viewport, size(px(20.), px(10.))),
            View {
                scale: 8.,
                x: 0.,
                y: 0.
            }
        );
    }

    #[test]
    fn a_note_stays_by_its_region_inside_the_window_and_off_the_others() {
        let at =
            |x: f32, y: f32, w: f32, h: f32| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
        let room = at(12., 56., 776., 532.);
        let note = size(px(300.), px(40.));
        let place = |region, taken: &[Bounds<Pixels>]| place_note(region, note, room, taken);

        let middle = at(200., 200., 100., 80.);
        let (above, up) = place(middle, &[]);
        assert!(up);
        assert_eq!(above, at(200., 144., 300., 40.));
        // Something is there already.
        assert_eq!(place(middle, &[above]), (at(200., 296., 300., 40.), false));
        // No room above, and none to the right.
        assert_eq!(
            place(at(700., 60., 60., 60.), &[]),
            (at(488., 136., 300., 40.), false)
        );
        // Room only beside it.
        assert_eq!(
            place(at(20., 60., 200., 520.), &[]).0,
            at(236., 60., 300., 40.)
        );
        // A longer text keeps its distance from its region.
        assert_eq!(note_size("Short", true).height, px(NOTE_HEIGHT));
        let long = note_size(&"改".repeat(40), true);
        assert_eq!(long.height, px(NOTE_HEIGHT + 40.));
        let (tall, up) = place_note(middle, long, room, &[]);
        assert!(up && tall.bottom() == middle.top() - px(NOTE_GAP));
        // It fills the window.
        let (inside, up) = place(at(0., 56., 800., 540.), &[]);
        assert!(!up && room.contains(&inside.origin) && room.contains(&inside.bottom_right()));
    }

    #[gpui::test]
    fn lightbox_handles_keyboard_pinch_wheel_drag_double_click_and_resize(cx: &mut TestAppContext) {
        cx.update(bind);
        let window = cx.update(|cx| cx.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(0.), px(0.)), size(px(800.), px(600.)),
            ))),
            ..Default::default()
        }, |window, cx| cx.new(|cx| {
            let mut preview = ImageLightbox::new(Open::preview(Source::Path("unused.png".into()), "Test image", None), window, cx);
            preview.image = Some(Image::from_bytes(ImageFormat::Svg, br##"<svg xmlns="http://www.w3.org/2000/svg" width="1600" height="1200"><rect width="1600" height="1200" fill="#4da3f5"/></svg>"##.to_vec()).to_image_data(cx.svg_renderer()).unwrap());
            preview
        })).unwrap());
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.refresh().unwrap();
        let modifier = if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "ctrl"
        };
        visual.simulate_keystrokes(&format!("{modifier}-="));
        window
            .update(visual, |view, _, _| assert_eq!(view.view.scale, 1.25))
            .unwrap();
        visual.simulate_keystrokes(&format!("{modifier}--"));
        window
            .update(visual, |view, _, _| assert_eq!(view.view, View::IDENTITY))
            .unwrap();
        let pointer = point(px(500.), px(350.));
        visual.simulate_mouse_move(pointer, None, Default::default());
        visual.simulate_event(gpui::PinchEvent {
            position: pointer,
            delta: 1.,
            modifiers: Default::default(),
            phase: TouchPhase::Moved,
        });
        window
            .update(visual, |view, _, _| {
                assert_eq!(
                    view.view,
                    View {
                        scale: 2.,
                        x: -100.,
                        y: -50.
                    }
                )
            })
            .unwrap();
        visual.simulate_event(ScrollWheelEvent {
            position: pointer,
            delta: ScrollDelta::Pixels(point(px(20.), px(-30.))),
            modifiers: Default::default(),
            touch_phase: TouchPhase::Moved,
        });
        window
            .update(visual, |view, _, _| {
                assert_eq!(
                    view.view,
                    View {
                        scale: 2.,
                        x: -80.,
                        y: -80.
                    }
                )
            })
            .unwrap();
        visual.simulate_event(ScrollWheelEvent {
            position: pointer,
            delta: ScrollDelta::Lines(point(0., 1.)),
            modifiers: Modifiers {
                control: true,
                ..Default::default()
            },
            touch_phase: TouchPhase::Moved,
        });
        window
            .update(visual, |view, _, _| {
                assert!((view.view.scale - 2. * 0.16_f32.exp()).abs() < 0.0001)
            })
            .unwrap();
        visual.simulate_keystrokes(&format!("{modifier}-0"));
        // Double-click a real image hitbox, then drag without a CSS transition.
        visual.simulate_event(gpui::MouseDownEvent {
            button: MouseButton::Left,
            position: pointer,
            click_count: 2,
            modifiers: Default::default(),
            first_mouse: false,
        });
        visual.simulate_mouse_up(pointer, MouseButton::Left, Default::default());
        window
            .update(visual, |view, _, _| {
                assert_eq!(view.view.scale, 2.5);
                view.transition = None;
            })
            .unwrap();
        visual.simulate_mouse_down(pointer, MouseButton::Left, Default::default());
        visual.simulate_mouse_move(
            point(px(520.), px(360.)),
            Some(MouseButton::Left),
            Default::default(),
        );
        window
            .update(visual, |view, _, _| {
                assert_eq!(
                    view.view,
                    View {
                        scale: 2.5,
                        x: -130.,
                        y: -65.
                    }
                );
                assert!(view.transition.is_none());
            })
            .unwrap();
        visual.simulate_mouse_up(pointer, MouseButton::Left, Default::default());
        visual.simulate_resize(size(px(1000.), px(700.)));
        visual.refresh().unwrap();
        assert_eq!(
            visual.debug_bounds("image-lightbox").unwrap().size,
            size(px(1000.), px(700.))
        );
        visual.simulate_keystrokes(&format!("{modifier}-0"));
        window
            .update(visual, |view, _, _| assert_eq!(view.view, View::IDENTITY))
            .unwrap();
        visual.update(|_, cx| {
            let mut prefs = crate::settings::Preferences::default();
            prefs
                .keybindings
                .insert("View: Zoom In".into(), Some("alt-z".into()));
            crate::settings::apply_keybindings(&prefs, cx);
        });
        visual.simulate_keystrokes(&format!("{modifier}-="));
        window
            .update(visual, |view, _, _| assert_eq!(view.view, View::IDENTITY))
            .unwrap();
        visual.simulate_keystrokes("alt-z");
        window
            .update(visual, |view, _, _| {
                assert_eq!(view.view.scale, KEY_ZOOM_STEP)
            })
            .unwrap();
    }
}
