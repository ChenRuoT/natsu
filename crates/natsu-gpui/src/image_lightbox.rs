//! Native port of `src/shared/ui/ImageLightbox.tsx`, extended with an
//! in-lightbox annotation overlay (shapes, numbered badges, per-region notes,
//! and background PNG export).
use crate::conversation::Conversation;
use crate::input::Input;
use crate::theme::{accent_color, black, icon, white};
use gpui::{
    App, Bounds, BoxShadow, Context, CursorStyle, Entity, EventEmitter, FocusHandle, FontWeight,
    Image, ImageFormat, ImgResourceLoader, KeyBinding, MouseButton, PathBuilder, Pixels, Point,
    RenderImage, Role, SharedString, Size, Window, actions, canvas, div, img, point, prelude::*,
    px, rgb, size,
};
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::image_annotation::{
    AnnotationColor, AnnotationDocument, AnnotationGeometry, AnnotationTool, NormPoint,
    bgra_to_rgba_image, export_annotated_png, format_region_notes, screen_to_normalized,
};
use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Instant};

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
    pub replace_attachment: Option<PathBuf>,
    pub target: Option<Entity<Conversation>>,
}

impl Open {
    pub(crate) fn preview(source: Source, alt: impl Into<SharedString>) -> Self {
        Self {
            source,
            alt: alt.into(),
            replace_attachment: None,
            target: None,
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
        ]);
    }
    cx.bind_keys([
        KeyBinding::new("ctrl-y", RedoAnnotation, Some("ImageLightbox")),
        KeyBinding::new("escape", Close, Some("ImageLightbox")),
    ]);
}

const MIN_SCALE: f32 = 1.;
const MAX_SCALE: f32 = 8.;
const DOUBLE_CLICK_SCALE: f32 = 2.5;
const KEY_ZOOM_STEP: f32 = 1.25;
const STROKE_PX: f32 = 3.0;
const BADGE_SIDE: f32 = 22.0;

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

fn paint_geometry(
    geometry: &AnnotationGeometry,
    color: AnnotationColor,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let ox = bounds.origin.x.as_f32();
    let oy = bounds.origin.y.as_f32();
    let w = bounds.size.width.as_f32();
    let h = bounds.size.height.as_f32();
    if w <= 1.0 || h <= 1.0 {
        return;
    }
    let to_pt = |n: NormPoint| point(px(ox + n.x * w), px(oy + n.y * h));
    let stroke_color = rgb(color.hex());

    match geometry {
        AnnotationGeometry::Rect { start, end } => {
            let x0 = ox + start.x.min(end.x) * w;
            let x1 = ox + start.x.max(end.x) * w;
            let y0 = oy + start.y.min(end.y) * h;
            let y1 = oy + start.y.max(end.y) * h;
            let mut path = PathBuilder::stroke(px(STROKE_PX));
            path.move_to(point(px(x0), px(y0)));
            path.line_to(point(px(x1), px(y0)));
            path.line_to(point(px(x1), px(y1)));
            path.line_to(point(px(x0), px(y1)));
            path.line_to(point(px(x0), px(y0)));
            if let Ok(built) = path.build() {
                window.paint_path(built, stroke_color);
            }
        }
        AnnotationGeometry::Ellipse { start, end } => {
            let x0 = ox + start.x * w;
            let y0 = oy + start.y * h;
            let x1 = ox + end.x * w;
            let y1 = oy + end.y * h;
            let cx = (x0 + x1) * 0.5;
            let cy = (y0 + y1) * 0.5;
            let rx = ((x1 - x0) * 0.5).abs().max(1.0);
            let ry = ((y1 - y0) * 0.5).abs().max(1.0);
            const STEPS: usize = 48;
            let mut path = PathBuilder::stroke(px(STROKE_PX));
            path.move_to(point(px(cx + rx), px(cy)));
            for i in 1..=STEPS {
                let angle = (i as f32 / STEPS as f32) * std::f32::consts::TAU;
                path.line_to(point(px(cx + rx * angle.cos()), px(cy + ry * angle.sin())));
            }
            if let Ok(built) = path.build() {
                window.paint_path(built, stroke_color);
            }
        }
        AnnotationGeometry::Arrow { start, end } => {
            let x0 = ox + start.x * w;
            let y0 = oy + start.y * h;
            let x1 = ox + end.x * w;
            let y1 = oy + end.y * h;
            let dx = x1 - x0;
            let dy = y1 - y0;
            let len = (dx * dx + dy * dy).sqrt();
            if len <= 1.0 {
                return;
            }
            let ux = dx / len;
            let uy = dy / len;
            let head_len = (STROKE_PX * 4.5).min(len * 0.45).max(8.0);
            let head_half = head_len * 0.55;
            let shaft_x = x1 - ux * (head_len * 0.65);
            let shaft_y = y1 - uy * (head_len * 0.65);

            let mut shaft = PathBuilder::stroke(px(STROKE_PX));
            shaft.move_to(point(px(x0), px(y0)));
            shaft.line_to(point(px(shaft_x), px(shaft_y)));
            if let Ok(built) = shaft.build() {
                window.paint_path(built, stroke_color);
            }

            let base_x = x1 - ux * head_len;
            let base_y = y1 - uy * head_len;
            let perp_x = -uy;
            let perp_y = ux;
            let mut head = PathBuilder::fill();
            head.move_to(point(px(x1), px(y1)));
            head.line_to(point(
                px(base_x + perp_x * head_half),
                px(base_y + perp_y * head_half),
            ));
            head.line_to(point(
                px(base_x - perp_x * head_half),
                px(base_y - perp_y * head_half),
            ));
            head.close();
            if let Ok(built) = head.build() {
                window.paint_path(built, stroke_color);
            }
        }
        AnnotationGeometry::Brush { points } => {
            if points.len() < 2 {
                return;
            }
            let mut path = PathBuilder::stroke(px(STROKE_PX));
            path.move_to(to_pt(points[0]));
            for pt in &points[1..] {
                path.line_to(to_pt(*pt));
            }
            if let Ok(built) = path.build() {
                window.paint_path(built, stroke_color);
            }
        }
    }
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
    pub target: Option<Entity<Conversation>>,
}

pub(crate) struct ImageLightbox {
    source: Source,
    alt: SharedString,
    replace_attachment: Option<PathBuf>,
    target: Option<Entity<Conversation>>,
    output_dir: Option<PathBuf>,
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
    selected_region: Option<u64>,
    note_inputs: HashMap<u64, Entity<Input>>,
    applying: bool,
    export_error: Option<SharedString>,
}
impl EventEmitter<Closed> for ImageLightbox {}
impl EventEmitter<Annotated> for ImageLightbox {}

impl ImageLightbox {
    pub(crate) fn new(
        open: Open,
        output_dir: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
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
            output_dir,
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
            selected_region: None,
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
        cx.stop_propagation();
    }

    fn toggle_annotate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.image.is_none() || self.applying {
            return;
        }
        self.annotating = !self.annotating;
        self.drag = None;
        self.draft_region = None;
        self.export_error = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn sync_notes_from_inputs(&mut self, cx: &App) {
        let updates: Vec<(u64, String)> = self
            .note_inputs
            .iter()
            .map(|(id, input)| (*id, input.read(cx).content.to_string()))
            .collect();
        for (id, note) in updates {
            self.document.set_note(id, note);
        }
    }

    fn ensure_note_inputs(&mut self, cx: &mut Context<Self>) {
        let live_ids: Vec<(u64, usize, String)> = self
            .document
            .regions()
            .iter()
            .enumerate()
            .map(|(idx, r)| (r.id, idx + 1, r.note.clone()))
            .collect();
        self.note_inputs
            .retain(|id, _| live_ids.iter().any(|(live, _, _)| live == id));
        for (id, badge_num, note) in live_ids {
            let n = badge_num.to_string();
            let placeholder = tr_fmt("Add note for region {n}…", &[("n", &n)]);
            let label = tr_fmt("Note for region {n}", &[("n", &n)]);
            if let Some(existing) = self.note_inputs.get(&id) {
                existing.update(cx, |input, cx| {
                    if input.placeholder().as_ref() != placeholder {
                        *input = Input::field(label.clone(), placeholder.clone(), white(0.45), cx);
                        input.set_text(note.clone(), cx);
                    }
                });
            } else {
                let entity = cx.new(|cx| {
                    let mut input = Input::field(label, placeholder, white(0.45), cx);
                    if !note.is_empty() {
                        input.set_text(note, cx);
                    }
                    input
                });
                self.note_inputs.insert(id, entity);
            }
        }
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
            let id = self.document.push_region(color, geometry);
            self.selected_region = Some(id);
            self.ensure_note_inputs(cx);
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
        if !self.annotating || self.applying {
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
        if !self.annotating || self.applying {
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
        if self.applying || self.document.is_empty() {
            return;
        }
        self.sync_notes_from_inputs(cx);
        self.applying = true;
        self.export_error = None;
        cx.notify();

        let source = self.source.clone();
        let regions = self.document.regions().to_vec();
        let notes = format_region_notes(&regions);
        let output_dir = self
            .output_dir
            .clone()
            .unwrap_or_else(|| std::env::temp_dir().join("natsu-attachments"));
        let replace_attachment = self.replace_attachment.clone();
        let target = self.target.clone();
        let fallback_bgra = self.image.as_ref().and_then(|render_img| {
            let sz = render_img.size(0);
            let bytes = render_img.as_bytes(0)?;
            Some((sz.width.0 as u32, sz.height.0 as u32, bytes.to_vec()))
        });

        let work = cx.background_executor().spawn(async move {
            let decode_bytes = |bytes: &[u8]| -> Option<image::RgbaImage> {
                image::load_from_memory(bytes).ok().map(|i| i.to_rgba8())
            };
            let base = match &source {
                Source::Path(path) => std::fs::read(path)
                    .ok()
                    .and_then(|bytes| decode_bytes(&bytes)),
                Source::Embedded { data, .. } => natsu_core::composer::decode_image_data(data)
                    .ok()
                    .and_then(|bytes| decode_bytes(&bytes)),
            };
            let base = match base {
                Some(img) => img,
                None => {
                    let (w, h, bgra) = fallback_bgra
                        .ok_or_else(|| tr("Couldn’t export annotated image").to_owned())?;
                    bgra_to_rgba_image(w, h, &bgra)?
                }
            };
            export_annotated_png(&base, &regions, &output_dir)
        });

        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.applying = false;
                match result {
                    Ok(path) => {
                        if let Some(restore) = this.restore.take() {
                            window.focus(&restore, cx);
                        }
                        cx.emit(Annotated {
                            path,
                            replace_attachment,
                            notes,
                            target,
                        });
                        cx.emit(Closed);
                    }
                    Err(err) => {
                        this.export_error = Some(err.into());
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
        let next = next.clamp(self.viewport, self.image_size);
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
        self.set_view(
            self.view
                .zoom_at(scale, pointer, self.viewport, self.image_size),
            cx,
        );
    }

    fn zoom_key(&mut self, factor: f32, cx: &mut Context<Self>) {
        self.zoom_at(
            self.view.scale * factor,
            point(self.viewport.width / 2., self.viewport.height / 2.),
            cx,
        );
        cx.stop_propagation();
    }

    fn image_bounds(&self, view: View) -> Bounds<Pixels> {
        let dimensions = size(
            self.image_size.width * view.scale,
            self.image_size.height * view.scale,
        );
        Bounds::new(
            point(
                (self.viewport.width - dimensions.width) / 2. + px(view.x),
                (self.viewport.height - dimensions.height) / 2. + px(view.y),
            ),
            dimensions,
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
                .aria_label(label)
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
            .justify_center()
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
                                let color_name = tr(color.label());
                                div()
                                    .id(("annotation-color", ix))
                                    .debug_selector(move || format!("annotation-color-{ix}"))
                                    .role(Role::Button)
                                    .aria_label(tr_fmt("Color: {color}", &[("color", &color_name)]))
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

    fn render_notes_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let regions = self.document.regions();
        let selected = self.selected_region;
        div()
            .id("annotation-notes-panel")
            .debug_selector(|| "annotation-notes-panel".into())
            .absolute()
            .top(px(68.))
            .right(px(16.))
            .w(px(268.))
            .max_h(px(380.))
            .rounded_xl()
            .border_1()
            .border_color(white(0.15))
            .bg(black(0.78))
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
                    .border_color(white(0.1))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(white(0.85))
                    .child(tr("Annotations"))
                    .child(
                        div()
                            .px(px(6.))
                            .py(px(1.))
                            .rounded_full()
                            .bg(white(0.12))
                            .text_color(white(0.8))
                            .child(regions.len().to_string()),
                    ),
            )
            .child(
                div()
                    .id("annotation-notes-list")
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .p(px(8.))
                    .children(regions.iter().enumerate().map(|(idx, region)| {
                        let num = idx + 1;
                        let id = region.id;
                        let is_selected = selected == Some(id);
                        let input = self.note_inputs.get(&id).cloned();
                        let n = num.to_string();
                        div()
                            .id(("annotation-row", id as usize))
                            .debug_selector(move || format!("annotation-note-{num}"))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .px(px(6.))
                            .py(px(4.))
                            .rounded_lg()
                            .border_1()
                            .border_color(if is_selected {
                                white(0.28)
                            } else {
                                white(0.08)
                            })
                            .bg(if is_selected {
                                white(0.09)
                            } else {
                                white(0.04)
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.selected_region = Some(id);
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
                                    .text_color(white(0.95))
                                    .children(input),
                            )
                            .child(
                                div()
                                    .id(("annotation-delete", id as usize))
                                    .debug_selector(move || format!("annotation-delete-{num}"))
                                    .role(Role::Button)
                                    .aria_label(tr_fmt("Delete annotation {n}", &[("n", &n)]))
                                    .size(px(22.))
                                    .flex_shrink_0()
                                    .rounded_md()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_color(white(0.55))
                                    .hover(|s| s.bg(white(0.12)).text_color(white(1.)))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.delete_region(id, cx);
                                        cx.stop_propagation();
                                    }))
                                    .child(icon("trash", 12.).text_color(white(0.7))),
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
                self.viewport,
            );
        }
        self.view = self.view.clamp(self.viewport, self.image_size);
        let view = self.displayed_view().clamp(self.viewport, self.image_size);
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
            .on_action(cx.listener(|this, _: &Close, window, cx| this.close(window, cx)))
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
                        this.close(window, cx);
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
                cx.stop_propagation();
            }))
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                if this.annotating {
                    if this.draft_region.is_some() {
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
                let half = BADGE_SIDE * 0.5;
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
                                                paint_geometry(
                                                    &region.geometry,
                                                    region.color,
                                                    canvas_bounds,
                                                    window,
                                                );
                                            }
                                            if let Some((color, ref geom)) = draft_for_paint {
                                                paint_geometry(geom, color, canvas_bounds, window);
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
                                let num = idx + 1;
                                let id = region.id;
                                let anchor = region.geometry.badge_anchor();
                                let bx = (anchor.x * w).clamp(half, (w - half).max(half)) - half;
                                let by = (anchor.y * h).clamp(half, (h - half).max(half)) - half;
                                div()
                                    .id(("annotation-badge", id as usize))
                                    .debug_selector(move || format!("annotation-badge-{num}"))
                                    .absolute()
                                    .left(px(bx))
                                    .top(px(by))
                                    .size(px(BADGE_SIDE))
                                    .rounded_full()
                                    .bg(rgb(region.color.hex()))
                                    .border_2()
                                    .border_color(white(0.95))
                                    .text_color(rgb(region.color.badge_ink_hex()))
                                    .text_xs()
                                    .font_weight(FontWeight::BOLD)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .shadow_md()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.selected_region = Some(id);
                                            cx.notify();
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child(num.to_string())
                            },
                        )),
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
            .when(self.annotating && !self.document.is_empty(), |d| {
                d.child(self.render_notes_panel(cx))
            })
            .when_some(self.export_error.clone(), |d, err| {
                d.child(
                    div()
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
                    .when(self.image.is_some(), |d| {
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
                            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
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
            let mut preview = ImageLightbox::new(Open::preview(Source::Path("unused.png".into()), "Test image"), None, window, cx);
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

    #[gpui::test]
    fn annotate_mode_draws_renumbers_undoes_and_exports_png(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::input::bind(cx);
            bind(cx);
        });
        let out_dir = std::env::temp_dir().join(format!(
            "natsu-lightbox-export-{}",
            natsu_core::mono::new_id()
        ));
        let out_dir_clone = out_dir.clone();
        let window = cx
            .update(|cx| {
                cx.open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            point(px(0.), px(0.)),
                            size(px(800.), px(600.)),
                        ))),
                        ..Default::default()
                    },
                    move |window, cx| {
                        cx.new(|cx| {
                            let mut preview = ImageLightbox::new(
                                Open::preview(Source::Path("unused.png".into()), "Test image"),
                                Some(out_dir_clone.clone()),
                                window,
                                cx,
                            );
                            preview.image = Some(
                                Image::from_bytes(
                                    ImageFormat::Svg,
                                    br##"<svg xmlns="http://www.w3.org/2000/svg" width="800" height="600"><rect width="800" height="600" fill="#1e293b"/></svg>"##
                                        .to_vec(),
                                )
                                .to_image_data(cx.svg_renderer())
                                .unwrap(),
                            );
                            preview
                        })
                    },
                )
            })
            .unwrap();
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.refresh().unwrap();

        type EmittedAnnotation = Option<(PathBuf, Option<String>)>;
        let emitted: Arc<std::sync::Mutex<EmittedAnnotation>> =
            Arc::new(std::sync::Mutex::new(None));
        let emitted_clone = emitted.clone();
        let _sub = window
            .update(visual, |_, _, cx| {
                let entity = cx.entity();
                cx.subscribe(&entity, move |_, _, event: &Annotated, _| {
                    *emitted_clone.lock().unwrap() =
                        Some((event.path.clone(), event.notes.clone()));
                })
            })
            .unwrap();

        // Toggle Annotate mode on.
        let toggle = visual.debug_bounds("toggle-annotate-mode").unwrap();
        visual.simulate_click(toggle.center(), Default::default());
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("annotation-toolbar").is_some());

        // Draw rectangle #1 on the image.
        visual.simulate_mouse_down(
            point(px(150.), px(150.)),
            MouseButton::Left,
            Default::default(),
        );
        visual.simulate_mouse_move(
            point(px(300.), px(260.)),
            Some(MouseButton::Left),
            Default::default(),
        );
        visual.simulate_mouse_up(
            point(px(300.), px(260.)),
            MouseButton::Left,
            Default::default(),
        );
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("annotation-badge-1").is_some());

        // Switch to Arrow tool and draw region #2.
        let arrow_btn = visual.debug_bounds("annotation-tool-arrow").unwrap();
        visual.simulate_click(arrow_btn.center(), Default::default());
        visual.refresh().unwrap();
        visual.simulate_mouse_down(
            point(px(400.), px(200.)),
            MouseButton::Left,
            Default::default(),
        );
        visual.simulate_mouse_move(
            point(px(540.), px(340.)),
            Some(MouseButton::Left),
            Default::default(),
        );
        visual.simulate_mouse_up(
            point(px(540.), px(340.)),
            MouseButton::Left,
            Default::default(),
        );
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("annotation-badge-2").is_some());

        // Add notes to both regions.
        window
            .update(visual, |view, _, cx| {
                let ids: Vec<u64> = view.document.regions().iter().map(|r| r.id).collect();
                assert_eq!(ids.len(), 2);
                view.note_inputs[&ids[0]].update(cx, |input, cx| {
                    input.set_text("Fix header alignment".into(), cx)
                });
                view.note_inputs[&ids[1]].update(cx, |input, cx| {
                    input.set_text("Adjust button spacing".into(), cx)
                });
            })
            .unwrap();

        // Delete region #1 -> region #2 renumbers to badge #1.
        let del1 = visual.debug_bounds("annotation-delete-1").unwrap();
        visual.simulate_click(del1.center(), Default::default());
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("annotation-badge-1").is_some());
        assert!(visual.debug_bounds("annotation-badge-2").is_none());

        // Undo restores region #1 so both badges are back.
        let undo_btn = visual.debug_bounds("annotation-undo").unwrap();
        visual.simulate_click(undo_btn.center(), Default::default());
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("annotation-badge-2").is_some());

        // Click Apply -> exports PNG on background task and emits Annotated.
        let apply_btn = visual.debug_bounds("annotation-apply").unwrap();
        visual.simulate_click(apply_btn.center(), Default::default());
        visual.run_until_parked();

        let (exported_path, notes) = emitted
            .lock()
            .unwrap()
            .clone()
            .expect("Annotated event should be emitted");
        assert!(exported_path.exists());
        let img = image::open(&exported_path).unwrap().to_rgba8();
        assert!(img.width() >= 800 && img.height() >= 600);
        assert_eq!(
            notes.as_deref(),
            Some("[1] Fix header alignment\n[2] Adjust button spacing")
        );

        let _ = std::fs::remove_dir_all(&out_dir);
    }
}
