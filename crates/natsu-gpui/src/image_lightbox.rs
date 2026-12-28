//! Native port of `src/shared/ui/ImageLightbox.tsx`, extended with an
//! in-lightbox annotation overlay (shapes, numbered badges, per-region notes,
//! and background PNG export).
use crate::conversation::Conversation;
use crate::input::Input;
use crate::swarm::Tip;
use crate::theme::{accent_color, black, content, floating_fill, icon, white};
use gpui::{
    App, Bounds, BoxShadow, Context, CursorStyle, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, Image, ImageFormat, ImgResourceLoader, KeyBinding, MouseButton, PathBuilder,
    Pixels, Point, PromptLevel, RenderImage, Role, ScrollHandle, SharedString, Size, Window,
    actions, canvas, div, img, point, prelude::*, px, rgb, size,
};
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::image_annotation::{
    self as annotation, AnnotationColor, AnnotationDocument, AnnotationGeometry, AnnotationRegion,
    AnnotationTool, BADGE, BADGE_RING, DIGITS, NormPoint, STROKE, format_region_notes,
    screen_to_normalized,
};
use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Instant};

mod export;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Source {
    Path(PathBuf),
    Embedded { data: Arc<str>, mime: SharedString },
}

#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(namespace = image_lightbox, no_json)]
pub(crate) struct Open {
    pub source: Source,
    pub alt: SharedString,
    /// The composer attachment the annotated image takes the place of.
    pub replace_attachment: Option<PathBuf>,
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
            replace_attachment: None,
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
        RedoAnnotation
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
/// Room kept free around the image for the toolbar and the notes panel, so
/// neither covers what is being marked.
const TOOLBAR_ROOM: f32 = 56.;
const PANEL_WIDTH: f32 = 268.;
const PANEL_HEIGHT: f32 = 156.;
const PANEL_GAP: f32 = 16.;
const HANDLE: f32 = 10.;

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
    if let Some(edge) = color.edge_hex() {
        draw(edge, annotation::EDGE);
    }
    draw(color.hex(), 0.);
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
    pub replace_attachment: Option<PathBuf>,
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

pub(crate) struct ImageLightbox {
    source: Source,
    alt: SharedString,
    replace_attachment: Option<PathBuf>,
    target: Option<Entity<Conversation>>,
    /// The first badge number, after those already in the image or the draft.
    first_number: usize,
    image: Option<Arc<RenderImage>>,
    failed: bool,
    focus: FocusHandle,
    restore: Option<FocusHandle>,
    viewport: Size<Pixels>,
    image_size: Size<Pixels>,
    view: View,
    transition: Option<(View, Instant)>,
    drag: Option<(View, Point<Pixels>)>,
    annotating: bool,
    active_tool: AnnotationTool,
    active_color: AnnotationColor,
    document: AnnotationDocument,
    draft_region: Option<(AnnotationTool, AnnotationColor, Vec<NormPoint>)>,
    edit: Option<Edit>,
    selected_region: Option<u64>,
    notes_scroll: ScrollHandle,
    note_inputs: HashMap<u64, Entity<Input>>,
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
                    Source::Embedded { .. } => 0,
                },
            ])
            .max()
            .unwrap_or(0);
        let restore = window.focused(cx);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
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
            if let Some(image) = this.image.take() {
                cx.drop_image(image, None);
            }
            if let Source::Path(path) = &this.source {
                cx.remove_asset::<ImgResourceLoader>(&path.clone().into());
            }
        })
        .detach();
        Self {
            source: open.source,
            alt: open.alt,
            replace_attachment: open.replace_attachment,
            target: open.target,
            first_number: highest + 1,
            image: None,
            failed: false,
            focus,
            restore,
            viewport: window.viewport_size(),
            image_size: size(px(0.), px(0.)),
            view: View::IDENTITY,
            transition: None,
            drag: None,
            annotating: false,
            active_tool: AnnotationTool::Rect,
            active_color: AnnotationColor::Red,
            document: AnnotationDocument::new(),
            draft_region: None,
            edit: None,
            selected_region: None,
            notes_scroll: ScrollHandle::new(),
            note_inputs: HashMap::new(),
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
        let typing = self
            .note_inputs
            .values()
            .any(|input| input.focus_handle(cx).contains_focused(window, cx));
        if self.draft_region.take().is_some() || self.cancel_edit() {
            cx.stop_propagation();
            cx.notify();
        } else if typing {
            cx.stop_propagation();
            window.focus(&self.focus, cx);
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
        self.draft_region = None;
        self.edit = None;
        self.export_error = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn sync_notes_from_inputs(&mut self, cx: &App) {
        for (id, input) in &self.note_inputs {
            self.document.set_note(*id, &input.read(cx).content);
        }
    }

    fn ensure_note_inputs(&mut self, cx: &mut Context<Self>) {
        let regions = self.document.regions();
        self.note_inputs
            .retain(|id, _| regions.iter().any(|region| region.id == *id));
        for (ix, region) in regions.iter().enumerate() {
            let n = (ix + self.first_number).to_string();
            let label = tr_fmt("Note for region {n}", &[("n", &n)]);
            let placeholder = tr_fmt("Add note for region {n}…", &[("n", &n)]);
            if let Some(input) = self.note_inputs.get(&region.id) {
                input.update(cx, |input, cx| {
                    input.set_label(label);
                    input.set_placeholder(placeholder, cx);
                });
            } else {
                let input = cx.new(|cx| {
                    let mut input = Input::field(label, placeholder, content(0.45), cx);
                    if !region.note.is_empty() {
                        input.set_text(region.note.clone(), cx);
                    }
                    input.enable_history();
                    input
                });
                self.note_inputs.insert(region.id, input);
            }
        }
    }

    fn select(&mut self, id: Option<u64>) {
        self.selected_region = id;
        if let Some(ix) = self
            .document
            .regions()
            .iter()
            .position(|region| Some(region.id) == id)
        {
            self.notes_scroll.scroll_to_item(ix);
        }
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
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        self.select(Some(id));
        cx.notify();
        if self.applying || !self.annotating {
            return;
        }
        self.edit = self.document.region(id).map(|region| Edit {
            region: id,
            handle,
            origin: region.geometry.clone(),
            from,
            changed: false,
        });
    }

    fn drag_edit(&mut self, to: Point<Pixels>, cx: &mut Context<Self>) {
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
        edit.changed = true;
        cx.notify();
    }

    fn finish_draft(&mut self, cx: &mut Context<Self>) {
        let Some((tool, color, pts)) = self.draft_region.take() else {
            return;
        };
        let bounds = self.image_bounds(self.displayed_view());
        let w = bounds.size.width.as_f32();
        let h = bounds.size.height.as_f32();
        let significant = match tool {
            AnnotationTool::Brush => pts.len() >= 2,
            AnnotationTool::Rect | AnnotationTool::Ellipse | AnnotationTool::Arrow => {
                if let (Some(a), Some(b)) = (pts.first(), pts.last()) {
                    let dx = (b.x - a.x) * w;
                    let dy = (b.y - a.y) * h;
                    (dx * dx + dy * dy).sqrt() >= 3.0
                } else {
                    false
                }
            }
        };
        if !significant {
            cx.notify();
            return;
        }
        if let Some(geometry) = draft_to_geometry(tool, &pts) {
            self.sync_notes_from_inputs(cx);
            let unit = self.draw_unit();
            let id = self.document.push_region(color, geometry, unit);
            self.ensure_note_inputs(cx);
            self.select(Some(id));
            cx.notify();
        }
    }

    fn delete_region(&mut self, id: u64, cx: &mut Context<Self>) {
        self.sync_notes_from_inputs(cx);
        if self.document.delete_region(id) {
            if self.selected_region == Some(id) {
                self.selected_region = self.document.regions().last().map(|r| r.id);
            }
            self.ensure_note_inputs(cx);
            cx.notify();
        }
    }

    fn undo_annotation(&mut self, cx: &mut Context<Self>) {
        if !self.annotating || self.applying || self.edit.is_some() {
            return;
        }
        self.sync_notes_from_inputs(cx);
        if self.document.undo() {
            self.ensure_note_inputs(cx);
            self.selected_region = self.document.regions().last().map(|r| r.id);
            cx.notify();
        }
        cx.stop_propagation();
    }

    fn redo_annotation(&mut self, cx: &mut Context<Self>) {
        if !self.annotating || self.applying || self.edit.is_some() {
            return;
        }
        self.sync_notes_from_inputs(cx);
        if self.document.redo() {
            self.ensure_note_inputs(cx);
            self.selected_region = self.document.regions().last().map(|r| r.id);
            cx.notify();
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
        let replace_attachment = self.replace_attachment.clone();
        let regions = self.document.regions().to_vec();
        let notes = format_region_notes(&regions, self.first_number);
        let job = export::Job {
            image,
            regions,
            first_number: self.first_number,
            photo: match &self.source {
                Source::Path(path) => natsu_core::composer::image_mime(path) == Some("image/jpeg"),
                Source::Embedded { mime, .. } => mime.as_ref() == "image/jpeg",
            },
            beside: chat
                .attachments()
                .iter()
                .filter(|path| Some(*path) != replace_attachment.as_ref())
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
                            replace_attachment,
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

    /// Whether the notes panel is beside the image rather than below it,
    /// whichever leaves the image larger.
    fn panel_beside(&self) -> bool {
        let natural = self.natural_size();
        let [beside, below] =
            [true, false].map(|beside| fitted_size(natural, self.stage_with(beside).size).width);
        beside >= below
    }

    fn stage_with(&self, beside: bool) -> Bounds<Pixels> {
        let (right, bottom) = if beside {
            (PANEL_WIDTH + PANEL_GAP, 0.)
        } else {
            (0., PANEL_HEIGHT + PANEL_GAP)
        };
        Bounds::new(
            point(px(0.), px(TOOLBAR_ROOM)),
            size(
                (self.viewport.width - px(right)).max(px(0.)),
                (self.viewport.height - px(TOOLBAR_ROOM + bottom)).max(px(0.)),
            ),
        )
    }

    /// The part of the window the image is centred in.
    fn stage(&self) -> Bounds<Pixels> {
        if self.annotating {
            self.stage_with(self.panel_beside())
        } else {
            Bounds::new(Default::default(), self.viewport)
        }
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
        let active_color = self.active_color;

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
                if self.viewport.width < px(860.) {
                    d.pl(px(PANEL_GAP))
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
                    .children(
                        AnnotationColor::ALL
                            .into_iter()
                            .enumerate()
                            .map(|(ix, color)| {
                                let selected = active_color == color;
                                let label =
                                    tr_fmt("Color: {color}", &[("color", &tr(color.label()))]);
                                div()
                                    .id(("annotation-color", ix))
                                    .debug_selector(move || format!("annotation-color-{ix}"))
                                    .role(Role::Button)
                                    .aria_label(label.clone())
                                    .tip(label)
                                    .size(px(22.))
                                    .rounded_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .when(selected, |d| d.border_2().border_color(white(0.95)))
                                    .when(!selected, |d| d.hover(|s| s.bg(white(0.12))))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.active_color = color;
                                        cx.notify();
                                        cx.stop_propagation();
                                    }))
                                    .child(
                                        div()
                                            .size(px(14.))
                                            .rounded_full()
                                            .bg(rgb(color.hex()))
                                            .border_1()
                                            .border_color(black(0.35)),
                                    )
                            }),
                    )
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
                                    .text_color(white(0.85))
                                    .hover(|s| s.bg(white(0.12)).text_color(white(1.)))
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.undo_annotation(cx)),
                                    )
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
                                    .text_color(white(0.85))
                                    .hover(|s| s.bg(white(0.12)).text_color(white(1.)))
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.redo_annotation(cx)),
                                    )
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
                            .aria_label(if self.applying {
                                tr("Applying…")
                            } else {
                                tr("Apply")
                            })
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
                            .child(if self.applying {
                                tr("Applying…")
                            } else {
                                tr("Apply")
                            }),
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
        let Some(AnnotationRegion {
            id,
            geometry,
            color,
            ..
        }) = region
        else {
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
                    .rounded_sm()
                    .bg(white(1.))
                    .border_2()
                    .border_color(rgb(color.edge_hex().unwrap_or(color.hex())))
                    .cursor(CursorStyle::PointingHand)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                            this.start_edit(id, Some(ix), event.position, cx);
                        }),
                    )
            })
            .collect()
    }

    fn render_notes_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let regions = self.document.regions();
        let selected = self.selected_region;
        div()
            .id("annotation-notes-panel")
            .debug_selector(|| "annotation-notes-panel".into())
            .absolute()
            .map(|d| {
                if self.panel_beside() {
                    d.top(px(TOOLBAR_ROOM + 8.))
                        .right(px(PANEL_GAP))
                        .w(px(PANEL_WIDTH))
                        .max_h(
                            (self.viewport.height - px(TOOLBAR_ROOM + 8. + PANEL_GAP)).max(px(0.)),
                        )
                } else {
                    d.left(px(PANEL_GAP))
                        .right(px(PANEL_GAP))
                        .bottom(px(PANEL_GAP))
                        .h(px(PANEL_HEIGHT))
                }
            })
            .rounded_xl()
            .border_1()
            .border_color(content(0.12))
            // The notes are ordinary fields, whose text follows the theme.
            .bg(floating_fill())
            .text_color(content(1.))
            .shadow_lg()
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px(px(12.))
                    .py(px(8.))
                    .border_b_1()
                    .border_color(content(0.1))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(content(0.85))
                    .child(tr("Annotations"))
                    .child(
                        div()
                            .px(px(6.))
                            .py(px(1.))
                            .rounded_full()
                            .bg(content(0.12))
                            .text_color(content(0.8))
                            .child(regions.len().to_string()),
                    ),
            )
            .when(regions.is_empty(), |d| {
                d.child(
                    div()
                        .px(px(12.))
                        .py(px(10.))
                        .text_xs()
                        .text_color(content(0.6))
                        .child(tr(
                            "Drag on the image to mark a region, then describe it here.",
                        )),
                )
            })
            .child(
                div()
                    .id("annotation-notes-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.notes_scroll)
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .p(px(8.))
                    .children(regions.iter().enumerate().map(|(idx, region)| {
                        let num = idx + self.first_number;
                        let id = region.id;
                        let is_selected = selected == Some(id);
                        let input = self.note_inputs.get(&id).cloned();
                        let n = num.to_string();
                        div()
                            .id(("annotation-row", id as usize))
                            .flex_shrink_0()
                            .debug_selector(move || format!("annotation-note-{num}"))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .px(px(6.))
                            .py(px(4.))
                            .rounded_lg()
                            .border_1()
                            .border_color(if is_selected {
                                content(0.28)
                            } else {
                                content(0.08)
                            })
                            .bg(if is_selected {
                                content(0.09)
                            } else {
                                content(0.04)
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.select(Some(id));
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            )
                            .child(
                                div()
                                    .size(px(20.))
                                    .flex_shrink_0()
                                    .rounded_full()
                                    .bg(rgb(region.color.hex()))
                                    .text_color(rgb(region.color.badge_ink_hex()))
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(n.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_color(content(0.95))
                                    .children(input),
                            )
                            .child(
                                div()
                                    .id(("annotation-delete", id as usize))
                                    .debug_selector(move || format!("annotation-delete-{num}"))
                                    .role(Role::Button)
                                    .aria_label(tr_fmt("Delete annotation {n}", &[("n", &n)]))
                                    .tip(tr_fmt("Delete annotation {n}", &[("n", &n)]))
                                    .size(px(22.))
                                    .flex_shrink_0()
                                    .rounded_md()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_color(content(0.55))
                                    .hover(|s| s.bg(content(0.12)).text_color(content(1.)))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.delete_region(id, cx);
                                        cx.stop_propagation();
                                    }))
                                    .child(icon("trash", 12.).text_color(content(0.7))),
                            )
                    })),
            )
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
        let draft_for_paint = self.draft_region.as_ref().and_then(|(tool, color, pts)| {
            draft_to_geometry(*tool, pts).map(|geom| (*color, geom))
        });

        div()
            .id("image-lightbox")
            .debug_selector(|| "image-lightbox".into())
            .role(Role::Dialog)
            .aria_label(tr_fmt("Image preview: {alt}", &[("alt", &self.alt)]))
            .key_context("ImageLightbox")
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
            .on_action(cx.listener(|this, _: &UndoAnnotation, _, cx| this.undo_annotation(cx)))
            .on_action(cx.listener(|this, _: &RedoAnnotation, _, cx| this.redo_annotation(cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    let img_bounds = this.image_bounds(this.displayed_view());
                    if this.annotating {
                        if this.image.is_some()
                            && !this.applying
                            && img_bounds.contains(&event.position)
                        {
                            window.focus(&this.focus, cx);
                            let pt = screen_to_normalized(
                                event.position.x.as_f32(),
                                event.position.y.as_f32(),
                                img_bounds.origin.x.as_f32(),
                                img_bounds.origin.y.as_f32(),
                                img_bounds.size.width.as_f32(),
                                img_bounds.size.height.as_f32(),
                            );
                            this.transition = None;
                            this.export_error = None;
                            this.draft_region =
                                Some((this.active_tool, this.active_color, vec![pt, pt]));
                            cx.notify();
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
            .on_click(cx.listener(|this, _, _, cx| {
                if this.draft_region.is_some() {
                    this.finish_draft(cx);
                }
                this.drag = None;
                this.edit = None;
                cx.stop_propagation();
            }))
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                if this.annotating {
                    if this.edit.is_some() {
                        if event.pressed_button == Some(MouseButton::Left) {
                            this.drag_edit(event.position, cx);
                        } else {
                            this.edit = None;
                        }
                    } else if this.draft_region.is_some() {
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
                            if let Some((tool, _, ref mut pts)) = this.draft_region {
                                if tool == AnnotationTool::Brush {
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
                            this.finish_draft(cx);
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
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.draft_region.is_some() {
                        this.finish_draft(cx);
                    }
                    this.edit = None;
                    this.drag = None;
                    cx.notify();
                    cx.stop_propagation();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.draft_region.is_some() {
                        this.finish_draft(cx);
                    }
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
                    div()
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
                        .children(self.document.regions().iter().enumerate().map(
                            |(idx, region)| {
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
                                    .rounded_full()
                                    .bg(rgb(region.color.hex()))
                                    .border(px(BADGE_RING * unit))
                                    .border_color(rgb(region.color.ring_hex()))
                                    .text_color(rgb(region.color.badge_ink_hex()))
                                    .text_size(px(DIGITS * unit))
                                    .line_height(px(DIGITS * unit))
                                    .font_weight(FontWeight::BOLD)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(annotating, |d| d.cursor(CursorStyle::OpenHand))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(
                                            move |this, event: &gpui::MouseDownEvent, _, cx| {
                                                this.start_edit(id, None, event.position, cx);
                                            },
                                        ),
                                    )
                                    .child(num.to_string())
                            },
                        ))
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
            .when(self.annotating, |d| d.child(self.render_notes_panel(cx)))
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
