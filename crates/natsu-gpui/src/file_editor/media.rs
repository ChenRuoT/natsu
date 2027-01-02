//! BinaryFileView's image canvas and native video player. No file is executed
//! as HTML; playback is paused when its tab leaves the visible workspace.
use super::*;
use crate::popover::{Anchor, AnchorSlot, Menu, MenuAction, MenuEvent, menu_popover};
use gpui::{
    Bounds, ClipboardEntry, ClipboardItem, Corners, ExternalPaths, ImageSource, MouseButton, Point,
    RenderImage, ScrollHandle, ScrollWheelEvent, Size, canvas, point, size,
};
use std::sync::LazyLock;

const CHECKERBOARD_CELL_PX: u32 = 8;
const CHECKERBOARD_TILE_PX: u32 = 256;

static CHECKERBOARD_TILE: LazyLock<Arc<RenderImage>> = LazyLock::new(|| {
    let pixels = image::RgbaImage::from_fn(CHECKERBOARD_TILE_PX, CHECKERBOARD_TILE_PX, |x, y| {
        if ((x / CHECKERBOARD_CELL_PX) + (y / CHECKERBOARD_CELL_PX)).is_multiple_of(2) {
            image::Rgba([0x80, 0x80, 0x80, 0x1a])
        } else {
            image::Rgba([0, 0, 0, 0])
        }
    });
    Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]))
});

fn checkerboard_tile_grid(viewport: Size<gpui::Pixels>) -> (usize, usize) {
    let tile = CHECKERBOARD_TILE_PX as f32;
    let cols = (viewport.width.as_f32() / tile).ceil().max(0.) as usize;
    let rows = (viewport.height.as_f32() / tile).ceil().max(0.) as usize;
    (cols, rows)
}

#[cfg(target_os = "macos")]
#[path = "video.rs"]
mod video;

pub(super) fn prepare_document(doc: Document) -> Result<Document, String> {
    #[cfg(target_os = "macos")]
    if let Document::Image {
        ref bytes,
        format: "avif",
        original_size,
        ..
    } = doc
    {
        use objc2::AnyThread;
        use objc2_app_kit::NSImage;
        let data = objc2_foundation::NSData::with_bytes(bytes);
        let image = NSImage::initWithData(NSImage::alloc(), &data)
            .ok_or(tr("Couldn’t decode this image"))?;
        let dimensions = image.size();
        let data = image
            .TIFFRepresentation()
            .ok_or(tr("Couldn’t decode this image"))?;
        return Ok(Document::Image {
            bytes: data.to_vec(),
            format: "tiff",
            display_format: "avif",
            original_size,
            width: dimensions.width as u32,
            height: dimensions.height as u32,
        });
    }
    Ok(doc)
}

mod preview;
mod word;

pub(super) enum MediaEvent {
    Retry,
    Annotate(crate::image_lightbox::ImageFile),
}
pub(super) struct MediaPreview {
    path: String,
    image: Option<Arc<Image>>,
    preview: Option<preview::Preview>,
    /// Decoded here rather than by `img(Image)`: GPUI keeps those decodes and
    /// sprites for the life of the app, and closing a tab must give them back.
    decoded: Option<Arc<RenderImage>>,
    width: u32,
    height: u32,
    size: u64,
    format: String,
    zoom: Option<f32>,
    bounds: AnchorSlot,
    scroll: ScrollHandle,
    pointer: Option<Point<gpui::Pixels>>,
    drag: Option<(Point<gpui::Pixels>, Point<gpui::Pixels>)>,
    visible: bool,
    copied: bool,
    modified: Option<std::time::SystemTime>,
    duration: Option<f64>,
    failed: bool,
    error_title: Option<&'static str>,
    error_detail: Option<&'static str>,
    menu: Option<(Point<gpui::Pixels>, Entity<Menu>, Subscription)>,
    #[cfg(target_os = "macos")]
    video: Option<video::Video>,
    _poll: Option<Task<()>>,
    _source: Option<Arc<document::TemporaryMedia>>,
}
impl EventEmitter<MediaEvent> for MediaPreview {}
fn file_size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.;
    let mut unit = 0;
    let units = ["KB", "MB", "GB"];
    while value >= 1024. && unit < 2 {
        value /= 1024.;
        unit += 1;
    }
    if value < 10. {
        format!("{value:.1} {}", units[unit])
    } else {
        format!("{value:.0} {}", units[unit])
    }
}
impl MediaPreview {
    pub(super) fn image(
        path: String,
        image: Arc<Image>,
        width: u32,
        height: u32,
        bytes: usize,
        format: &str,
        cx: &mut Context<Self>,
    ) -> Self {
        let renderer = cx.svg_renderer();
        let encoded = image.clone();
        let work = cx.background_executor().spawn(async move {
            encoded
                .to_image_data(renderer)
                .map_err(|err| err.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(decoded) => {
                        if this.width == 0 || this.height == 0 {
                            let size = decoded.size(0);
                            this.width = size.width.0 as u32;
                            this.height = size.height.0 as u32;
                        }
                        this.decoded = Some(decoded);
                        this.failed = false;
                        this.error_title = None;
                        this.error_detail = None;
                    }
                    Err(err) => {
                        log::warn!("Failed to decode image {}: {err}", this.path);
                        this.decoded = None;
                        this.failed = true;
                        this.error_title = Some(tr("Couldn’t decode this image"));
                        this.error_detail = Some(tr(
                            "This image’s format is unsupported, or the file is damaged.",
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        let mut this = Self::canvas(path, format, bytes, cx);
        this.image = Some(image);
        this.width = width;
        this.height = height;
        this
    }
    pub(super) fn unsupported_image(
        path: String,
        width: u32,
        height: u32,
        bytes: usize,
        format: &str,
        detail: &'static str,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::canvas(path, format, bytes, cx);
        this.width = width;
        this.height = height;
        this.failed = true;
        this.error_title = Some(tr("Couldn’t preview this image"));
        this.error_detail = Some(detail);
        this
    }
    fn canvas(path: String, format: &str, bytes: usize, cx: &mut Context<Self>) -> Self {
        cx.on_release(|this, cx| {
            if let Some(decoded) = this.decoded.take() {
                cx.drop_image(decoded, None);
            }
        })
        .detach();
        Self {
            path,
            preview: None,
            image: None,
            decoded: None,
            width: 0,
            height: 0,
            size: bytes as u64,
            format: format.into(),
            zoom: None,
            bounds: Default::default(),
            scroll: Default::default(),
            pointer: None,
            drag: None,
            visible: true,
            copied: false,
            modified: None,
            duration: None,
            failed: false,
            error_title: None,
            error_detail: None,
            menu: None,
            #[cfg(target_os = "macos")]
            video: None,
            _poll: None,
            _source: None,
        }
    }
    pub(super) fn video(
        path: String,
        bytes: u64,
        modified: Option<std::time::SystemTime>,
        source: Option<Arc<document::TemporaryMedia>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            format: PathBuf::from(&path)
                .extension()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            path: path.clone(),
            image: None,
            decoded: None,
            width: 0,
            height: 0,
            size: bytes,
            preview: None,
            zoom: None,
            bounds: Default::default(),
            scroll: Default::default(),
            pointer: None,
            drag: None,
            visible: true,
            copied: false,
            modified,
            duration: None,
            failed: false,
            error_title: None,
            error_detail: None,
            menu: None,
            #[cfg(target_os = "macos")]
            video: Some(video::Video::new(
                source
                    .as_ref()
                    .map(|source| source.path().to_string_lossy().into_owned())
                    .unwrap_or(path),
            )),
            _poll: None,
            _source: source,
        };
        this._poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                if this
                    .update(cx, |this, cx| {
                        #[cfg(not(target_os = "macos"))]
                        let _ = (this, cx);
                        #[cfg(target_os = "macos")]
                        if this.visible
                            && let Some(video) = &this.video
                            && let Some((width, height, duration, failed)) = video.metadata()
                            && (this.width != width
                                || this.height != height
                                || this.duration != Some(duration)
                                || this.failed != failed)
                        {
                            this.width = width;
                            this.height = height;
                            this.duration = Some(duration);
                            this.failed = failed;
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
        this
    }
    pub(super) fn same_video(&self, size: u64, modified: Option<std::time::SystemTime>) -> bool {
        self.preview.is_none()
            && self.image.is_none()
            && self.size == size
            && self.modified == modified
    }
    pub(super) fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.visible = visible;
        if !visible {
            let dismissed = self.menu.take().is_some() || self.drag.take().is_some();
            #[cfg(target_os = "macos")]
            if let Some(video) = &self.video {
                video.hide();
            }
            if dismissed {
                cx.notify();
            }
        }
    }
    fn supports_copy_original() -> bool {
        cfg!(any(target_os = "macos", target_os = "windows"))
    }
    fn can_copy_original(&self) -> bool {
        Self::supports_copy_original()
            && !self.path.is_empty()
            && !natsu_core::files::remote::is_remote(std::path::Path::new(&self.path))
    }
    fn scale(&self) -> f32 {
        self.zoom.unwrap_or_else(|| {
            self.bounds.get().map_or(1., |b| {
                ((b.size.width.as_f32() - 32.) / self.width.max(1) as f32)
                    .min((b.size.height.as_f32() - 32.) / self.height.max(1) as f32)
                    .clamp(0.001, 1.)
            })
        })
    }
    fn max_scroll(&self) -> (f32, f32) {
        let Some(bounds) = self.bounds.get() else {
            return (0., 0.);
        };
        let scale = self.scale();
        let content_w = self.width as f32 * scale + 32.;
        let content_h = self.height as f32 * scale + 32.;
        (
            (content_w - bounds.size.width.as_f32()).max(0.),
            (content_h - bounds.size.height.as_f32()).max(0.),
        )
    }
    fn can_pan(&self) -> bool {
        let (max_x, max_y) = self.max_scroll();
        max_x > 0.5 || max_y > 0.5
    }
    fn clamped_offset(&self, offset: Point<gpui::Pixels>) -> Point<gpui::Pixels> {
        let (max_x, max_y) = self.max_scroll();
        point(
            offset.x.clamp(px(-max_x), px(0.)),
            offset.y.clamp(px(-max_y), px(0.)),
        )
    }
    fn zoom_at(
        &mut self,
        value: Option<f32>,
        anchor: Option<Point<gpui::Pixels>>,
        cx: &mut Context<Self>,
    ) {
        let old_scale = self.scale();
        let old_offset = self.scroll.offset();
        let previous = self.zoom;
        self.zoom = value.map(|v| v.clamp(0.1, 16.));
        if let Some(bounds) = self.bounds.get() {
            let pointer = anchor.unwrap_or(bounds.center());
            let position = |scale: f32| {
                point(
                    bounds.left()
                        + px(16.
                            + ((bounds.size.width.as_f32() - 32. - self.width as f32 * scale)
                                / 2.)
                                .max(0.)),
                    bounds.top()
                        + px(16.
                            + ((bounds.size.height.as_f32() - 32. - self.height as f32 * scale)
                                / 2.)
                                .max(0.)),
                )
            };
            let local = pointer - position(old_scale) - old_offset;
            let new_scale = self.scale();
            let offset = pointer - position(new_scale) - local * (new_scale / old_scale);
            self.scroll.set_offset(if value.is_none() {
                point(px(0.), px(0.))
            } else {
                self.clamped_offset(offset)
            });
        }
        if previous != self.zoom || self.scroll.offset() != old_offset {
            cx.notify();
        }
    }
    pub(super) fn zoom_in(&mut self, cx: &mut Context<Self>) {
        self.zoom_at(Some(self.scale() * 1.5), self.pointer, cx);
    }
    pub(super) fn zoom_out(&mut self, cx: &mut Context<Self>) {
        self.zoom_at(Some(self.scale() / 1.5), self.pointer, cx);
    }
    pub(super) fn reset_zoom(&mut self, cx: &mut Context<Self>) {
        self.zoom_at(None, None, cx);
    }
    #[cfg(test)]
    pub(super) fn zoom(&self) -> Option<f32> {
        self.zoom
    }
    fn copy_original(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        if !self.can_copy_original() {
            cx.notify();
            return;
        }
        cx.write_to_clipboard(ClipboardItem {
            entries: vec![ClipboardEntry::ExternalPaths(ExternalPaths(
                vec![PathBuf::from(&self.path)].into(),
            ))],
        });
        self.copied = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.copied = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn annotate(&mut self, cx: &mut Context<Self>) {
        if let Some(image) = self.decoded.clone() {
            cx.emit(MediaEvent::Annotate(crate::image_lightbox::ImageFile {
                image,
                name: self.page_title().into(),
                pdf_page: self.preview.as_ref().map(|p| p.page),
                photo: self.format == "jpeg",
            }));
        }
    }
    fn image_menu(&mut self, at: Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let mut items = Vec::new();
        if self.decoded.is_some() {
            items.push(MenuAction::new("annotate", tr("Annotate")).into());
        }
        if self.can_copy_original() {
            items.push(MenuAction::new("copy", tr("Copy Original File")).into());
        }
        if items.is_empty() {
            return;
        }
        let menu = cx.new(|cx| Menu::new(tr("Image actions"), items, window, cx));
        let sub = cx.subscribe(&menu, |this, _, event: &MenuEvent, cx| {
            if let MenuEvent::Picked(action, _) = event {
                match action.as_ref() {
                    "annotate" => this.annotate(cx),
                    "copy" => this.copy_original(cx),
                    _ => {}
                }
            }
            this.menu = None;
            cx.notify();
        });
        self.menu = Some((at, menu, sub));
        cx.notify();
    }
    pub(super) fn zoom_key(&mut self, e: &gpui::KeyDownEvent, cx: &mut Context<Self>) {
        if !self.is_canvas() || (!e.keystroke.modifiers.platform && !e.keystroke.modifiers.control)
        {
            return;
        }
        match e.keystroke.key.as_str() {
            "+" | "=" => self.zoom_in(cx),
            "-" => self.zoom_out(cx),
            "0" => self.reset_zoom(cx),
            _ => return,
        }
        cx.stop_propagation();
    }
    fn wheel(&mut self, e: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        if e.modifiers.control || e.modifiers.platform {
            let delta = e.delta.pixel_delta(px(16.)).y.as_f32();
            self.zoom_at(
                Some(self.scale() * (delta * 0.01).exp()),
                Some(e.position),
                cx,
            );
            cx.stop_propagation();
        } else {
            cx.propagate();
        }
    }
    fn render_error_state(&self, cx: &mut Context<Self>) -> AnyElement {
        let title = self
            .error_title
            .unwrap_or_else(|| tr("Couldn’t play this video"));
        let detail = self.error_detail.unwrap_or_else(|| {
            tr("This video’s format or codec is unsupported, or the file is damaged.")
        });
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .p_6()
            .text_size(px(12.))
            .text_color(content(0.5))
            .child(title)
            .child(detail)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("retry-media")
                            .role(Role::Button)
                            .aria_label(tr("Retry"))
                            .px_3()
                            .py_1()
                            .rounded_md()
                            .bg(content(0.1))
                            .child(tr("Retry"))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(MediaEvent::Retry))),
                    )
                    .child(
                        div()
                            .id("open-media-externally")
                            .role(Role::Button)
                            .aria_label(tr("Open externally"))
                            .px_3()
                            .py_1()
                            .rounded_md()
                            .bg(content(0.1))
                            .child(tr("Open externally"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let path = PathBuf::from(&this.path);
                                cx.background_executor()
                                    .spawn(async move {
                                        let _ =
                                            natsu_core::files::open_path_with_default_app(&path);
                                    })
                                    .detach();
                            })),
                    )
                    .child(
                        div()
                            .id("reveal-media")
                            .role(Role::Button)
                            .aria_label(tr("Reveal"))
                            .px_3()
                            .py_1()
                            .rounded_md()
                            .bg(content(0.1))
                            .child(tr("Reveal"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let path = PathBuf::from(&this.path);
                                cx.background_executor()
                                    .spawn(async move {
                                        let _ = natsu_core::files::reveal_path(&path);
                                    })
                                    .detach();
                            })),
                    )
                    .child(
                        div()
                            .id("copy-media-path")
                            .role(Role::Button)
                            .aria_label(tr("Copy path"))
                            .px_3()
                            .py_1()
                            .rounded_md()
                            .bg(content(0.1))
                            .child(tr("Copy path"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(this.path.clone()))
                            })),
                    ),
            )
            .into_any_element()
    }
}
impl gpui::Render for MediaPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(not(target_os = "macos"))]
        let _ = window;
        let is_image = self.is_canvas();
        let pdf = self.format == "pdf";
        #[cfg(target_os = "macos")]
        if self.failed
            && let Some(video) = &self.video
        {
            video.hide();
        }
        #[cfg(target_os = "macos")]
        if !window.is_window_active()
            && let Some(video) = &self.video
        {
            video.pause();
        }
        let body = if self.preview.is_some() && self.decoded.is_none() {
            self.document_body(cx)
        } else if self.failed {
            self.render_error_state(cx)
        } else if is_image {
            let source = match &self.decoded {
                Some(decoded) => ImageSource::Render(decoded.clone()),
                None => ImageSource::Custom(Arc::new(|_, _| None)),
            };
            let bounds = self.bounds.clone();
            let viewport_scroll = self.scroll.clone();
            let entity = cx.entity().downgrade();
            // The first paint has no measured bounds yet. Let layout fit
            // the page immediately, even if there is no subsequent input.
            let fit_page = pdf && self.zoom.is_none();
            let scale = self.scale();
            let can_pan = self.can_pan();
            let dragging = self.drag.is_some();
            let view_size = self
                .bounds
                .get()
                .map(|b| b.size)
                .unwrap_or(size(px(400.), px(300.)));
            div()
                .id("media-image-viewport")
                .relative()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .overflow_scroll()
                .track_scroll(&self.scroll)
                .when(dragging, |d| d.cursor_grabbing())
                .when(!dragging && can_pan, |d| d.cursor_grab())
                .on_pinch(cx.listener(|this, e: &gpui::PinchEvent, _, cx| {
                    this.zoom_at(Some(this.scale() * (1. + e.delta)), Some(e.position), cx);
                    cx.stop_propagation();
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, e: &gpui::MouseDownEvent, w, cx| {
                        this.image_menu(e.position, w, cx);
                        cx.stop_propagation();
                    }),
                )
                .on_mouse_move(cx.listener(|this, e: &gpui::MouseMoveEvent, _, cx| {
                    this.pointer = Some(e.position);
                    if let Some((origin_offset, start_pointer)) = this.drag {
                        if e.pressed_button == Some(MouseButton::Left) {
                            let target = point(
                                origin_offset.x + (e.position.x - start_pointer.x),
                                origin_offset.y + (e.position.y - start_pointer.y),
                            );
                            let clamped = this.clamped_offset(target);
                            if this.scroll.offset() != clamped {
                                this.scroll.set_offset(clamped);
                                cx.notify();
                            }
                        } else {
                            this.drag = None;
                            cx.notify();
                        }
                    }
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        if this.drag.take().is_some() {
                            cx.notify();
                        }
                    }),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        if this.drag.take().is_some() {
                            cx.notify();
                        }
                    }),
                )
                .child(
                    canvas(
                        |_, _, _| {},
                        move |_, _, w, cx| {
                            let b = viewport_scroll.bounds();
                            if bounds.get() != Some(b) {
                                bounds.set(Some(b));
                                let _ = entity.update(cx, |_, cx| cx.notify());
                            }
                            if pdf {
                                return;
                            }
                            let (cols, rows) = checkerboard_tile_grid(b.size);
                            let tile_px = CHECKERBOARD_TILE_PX as f32;
                            let tile = CHECKERBOARD_TILE.clone();
                            for row in 0..rows {
                                for col in 0..cols {
                                    let image_bounds = Bounds::new(
                                        b.origin
                                            + point(
                                                px(col as f32 * tile_px),
                                                px(row as f32 * tile_px),
                                            ),
                                        size(px(tile_px), px(tile_px)),
                                    );
                                    let _ = w.paint_image(
                                        b,
                                        image_bounds,
                                        Corners::default(),
                                        tile.clone(),
                                        0,
                                        false,
                                    );
                                }
                            }
                        },
                    )
                    .absolute()
                    .size_full(),
                )
                .child(
                    div()
                        .id("media-image-canvas")
                        .p_4()
                        .w(px(
                            (self.width as f32 * scale + 32.).max(view_size.width.as_f32())
                        ))
                        .h(px(
                            (self.height as f32 * scale + 32.).max(view_size.height.as_f32())
                        ))
                        .when(fit_page, |d| d.size_full())
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_scroll_wheel(cx.listener(Self::wheel))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| {
                                if e.click_count == 2 {
                                    this.drag = None;
                                    this.zoom_at(
                                        if this.zoom.is_none() { Some(1.) } else { None },
                                        Some(e.position),
                                        cx,
                                    );
                                } else if this.can_pan() {
                                    this.drag = Some((this.scroll.offset(), e.position));
                                    cx.notify();
                                }
                            }),
                        )
                        .child(
                            img(source)
                                .w(px(self.width.max(1) as f32 * scale))
                                .h(px(self.height.max(1) as f32 * scale))
                                .when(fit_page, |d| {
                                    d.size_full()
                                        .max_w(px(self.width as f32))
                                        .max_h(px(self.height as f32))
                                })
                                .object_fit(ObjectFit::Contain),
                        ),
                )
                .into_any_element()
        } else {
            #[cfg(target_os = "macos")]
            {
                self.video
                    .as_ref()
                    .map(|v| v.element())
                    .unwrap_or_else(|| div().into_any_element())
            }
            #[cfg(not(target_os = "macos"))]
            {
                div()
                    .flex_1()
                    .child(tr("Video playback is unavailable on this platform"))
                    .into_any_element()
            }
        };
        let footer = div()
            .h(px(32.))
            .px_3()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(if pdf { 6. } else { 12. }))
            .border_t_1()
            .border_color(stroke())
            .text_size(px(11.))
            .text_color(content(0.5))
            .when(self.preview.is_some(), |d| {
                d.child(self.document_footer(cx))
            })
            .when(self.preview.is_none(), |d| {
                d.child(if self.width > 0 {
                    format!("{} × {}", self.width, self.height)
                } else {
                    "—".into()
                })
                .when_some(
                    self.duration.filter(|d| d.is_finite() && *d >= 0.),
                    |d, duration| {
                        d.child(format!(
                            "{}:{:02}",
                            duration as u64 / 60,
                            duration as u64 % 60
                        ))
                    },
                )
                .child(file_size(self.size))
                .child(self.format.to_uppercase())
            })
            .child(div().flex_1())
            .when(is_image, |d| {
                d.when(!pdf && self.can_copy_original(), |d| {
                    d.child(
                        icon_action(
                            "copy-original-image",
                            if self.copied {
                                tr("Copied")
                            } else {
                                tr("Copy original file")
                            },
                            if self.copied { "check" } else { "copy" },
                            true,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.copy_original(cx))),
                    )
                })
                .child(
                    icon_action("image-zoom-out", tr("Zoom out"), "minus", true).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.zoom_at(Some(this.scale() / 1.5), None, cx)
                        }),
                    ),
                )
                .child(
                    div()
                        .id("image-fit")
                        .role(Role::Button)
                        .aria_label(tr("Fit to window"))
                        .w(px(44.))
                        .text_center()
                        .child(
                            self.zoom
                                .map_or(tr("Fit").into(), |z| format!("{:.0}%", z * 100.)),
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.zoom_at(None, None, cx))),
                )
                .child(
                    icon_action("image-zoom-in", tr("Zoom in"), "plus", true).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.zoom_at(Some(this.scale() * 1.5), None, cx)
                        }),
                    ),
                )
            });
        div()
            .relative()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(body)
            .when(self.decoded.is_some(), |d| {
                d.child(
                    crate::image_lightbox::annotate_button()
                        .on_click(cx.listener(|this, _, _, cx| this.annotate(cx))),
                )
            })
            .child(footer)
            .children(
                self.menu
                    .as_ref()
                    .map(|(at, menu, _)| menu_popover(menu, Anchor::Point(*at), cx).gap(0.)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, WindowBounds, WindowOptions};
    #[gpui::test]
    fn image_zoom_clamps_preserves_the_pointer_and_fits_after_panning(cx: &mut TestAppContext) {
        let window = cx.update(|cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(400.), px(300.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| {
                    cx.new(|cx| {
                        MediaPreview::image(
                            "/tmp/image.png".into(),
                            Arc::new(Image::from_bytes(
                                ImageFormat::Png,
                                include_bytes!("../../assets/natsu.png").to_vec(),
                            )),
                            800,
                            400,
                            1024,
                            "png",
                            cx,
                        )
                    })
                },
            )
            .unwrap()
        });
        cx.run_until_parked();
        window
            .update(cx, |m, _, cx| {
                let bounds = m.bounds.get().unwrap();
                let old_scale = m.scale();
                let anchor = bounds.center();
                m.zoom_at(Some(old_scale * 2.), Some(anchor), cx);
                assert!(m.scroll.offset().x < px(0.));
                m.zoom_at(Some(100.), None, cx);
                assert_eq!(m.zoom, Some(16.));
                m.zoom_at(Some(0.001), None, cx);
                assert_eq!(m.zoom, Some(0.1));
                m.zoom_at(None, None, cx);
                assert_eq!(m.zoom, None);
                assert_eq!(m.scroll.offset(), point(px(0.), px(0.)));
                assert!((m.scale() - old_scale).abs() < 0.001);
            })
            .unwrap();
        assert_eq!(file_size(1024), "1.0 KB");
        assert_eq!(file_size(24 * 1024), "24 KB");
    }

    #[gpui::test]
    fn image_menu_opens_on_viewport_and_clears_when_hidden(cx: &mut TestAppContext) {
        let window = cx.update(|cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(400.), px(300.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| {
                    cx.new(|cx| {
                        MediaPreview::image(
                            "/tmp/image.png".into(),
                            Arc::new(Image::from_bytes(
                                ImageFormat::Png,
                                include_bytes!("../../assets/natsu.png").to_vec(),
                            )),
                            800,
                            400,
                            1024,
                            "png",
                            cx,
                        )
                    })
                },
            )
            .unwrap()
        });
        cx.run_until_parked();
        window
            .update(cx, |m, w, cx| {
                assert!(m.decoded.is_some());
                assert!(m.menu.is_none());
                m.image_menu(point(px(24.), px(24.)), w, cx);
                assert!(m.menu.is_some());
                m.set_visible(false, cx);
                assert!(m.menu.is_none());
            })
            .unwrap();
    }

    #[gpui::test]
    fn single_click_does_not_zoom_double_click_toggles_and_drag_pans(cx: &mut TestAppContext) {
        let window = cx.update(|cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(400.), px(300.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| {
                    cx.new(|cx| {
                        MediaPreview::image(
                            "/tmp/image.png".into(),
                            Arc::new(Image::from_bytes(
                                ImageFormat::Png,
                                include_bytes!("../../assets/natsu.png").to_vec(),
                            )),
                            800,
                            600,
                            1024,
                            "png",
                            cx,
                        )
                    })
                },
            )
            .unwrap()
        });
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let center = window
            .read_with(visual, |m, _| m.bounds.get().unwrap().center())
            .unwrap();

        // Single left-click in Fit mode must NOT zoom.
        visual.simulate_event(gpui::MouseDownEvent {
            button: MouseButton::Left,
            position: center,
            modifiers: gpui::Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        });
        visual.simulate_event(gpui::MouseUpEvent {
            button: MouseButton::Left,
            position: center,
            modifiers: gpui::Modifiers::default(),
            click_count: 1,
        });
        visual.run_until_parked();
        window
            .read_with(visual, |m, _| {
                assert_eq!(m.zoom, None);
            })
            .unwrap();

        // Double left-click toggles from Fit to 100%.
        visual.simulate_event(gpui::MouseDownEvent {
            button: MouseButton::Left,
            position: center,
            modifiers: gpui::Modifiers::default(),
            click_count: 2,
            first_mouse: false,
        });
        visual.simulate_event(gpui::MouseUpEvent {
            button: MouseButton::Left,
            position: center,
            modifiers: gpui::Modifiers::default(),
            click_count: 2,
        });
        visual.run_until_parked();
        let offset_before_drag = window
            .read_with(visual, |m, _| {
                assert_eq!(m.zoom, Some(1.));
                assert!(m.can_pan());
                m.scroll.offset()
            })
            .unwrap();

        // Left-button drag pans the zoomed image.
        visual.simulate_event(gpui::MouseDownEvent {
            button: MouseButton::Left,
            position: center,
            modifiers: gpui::Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        });
        visual.simulate_event(gpui::MouseMoveEvent {
            position: center + point(px(40.), px(25.)),
            pressed_button: Some(MouseButton::Left),
            modifiers: gpui::Modifiers::default(),
        });
        visual.simulate_event(gpui::MouseUpEvent {
            button: MouseButton::Left,
            position: center + point(px(40.), px(25.)),
            modifiers: gpui::Modifiers::default(),
            click_count: 1,
        });
        visual.run_until_parked();
        window
            .read_with(visual, |m, _| {
                assert!(m.drag.is_none());
                assert_ne!(m.scroll.offset(), offset_before_drag);
            })
            .unwrap();

        // Second double-click returns to Fit.
        visual.simulate_event(gpui::MouseDownEvent {
            button: MouseButton::Left,
            position: center,
            modifiers: gpui::Modifiers::default(),
            click_count: 2,
            first_mouse: false,
        });
        visual.run_until_parked();
        window
            .read_with(visual, |m, _| {
                assert_eq!(m.zoom, None);
            })
            .unwrap();
    }

    #[gpui::test]
    fn ctrl_wheel_zooms_in_on_positive_delta_and_out_on_negative_delta(cx: &mut TestAppContext) {
        let window = cx.update(|cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(400.), px(300.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| {
                    cx.new(|cx| {
                        MediaPreview::image(
                            "/tmp/image.png".into(),
                            Arc::new(Image::from_bytes(
                                ImageFormat::Png,
                                include_bytes!("../../assets/natsu.png").to_vec(),
                            )),
                            800,
                            600,
                            1024,
                            "png",
                            cx,
                        )
                    })
                },
            )
            .unwrap()
        });
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let (center, initial_scale) = window
            .read_with(visual, |m, _| (m.bounds.get().unwrap().center(), m.scale()))
            .unwrap();

        // Positive delta.y (wheel up in GPUI) must zoom IN.
        visual.simulate_event(ScrollWheelEvent {
            position: center,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(40.))),
            modifiers: gpui::Modifiers {
                control: true,
                ..Default::default()
            },
            touch_phase: gpui::TouchPhase::Moved,
        });
        visual.run_until_parked();
        let zoomed_in = window
            .read_with(visual, |m, _| {
                assert!(m.scale() > initial_scale);
                m.scale()
            })
            .unwrap();

        // Negative delta.y (wheel down in GPUI) must zoom OUT.
        visual.simulate_event(ScrollWheelEvent {
            position: center,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-40.))),
            modifiers: gpui::Modifiers {
                control: true,
                ..Default::default()
            },
            touch_phase: gpui::TouchPhase::Moved,
        });
        visual.run_until_parked();
        window
            .read_with(visual, |m, _| {
                assert!(m.scale() < zoomed_in);
            })
            .unwrap();
    }

    #[gpui::test]
    fn corrupt_image_and_unsupported_avif_surface_error_state(cx: &mut TestAppContext) {
        let corrupt = cx.update(|cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(400.), px(300.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| {
                    cx.new(|cx| {
                        MediaPreview::image(
                            "/tmp/corrupt.png".into(),
                            Arc::new(Image::from_bytes(
                                ImageFormat::Png,
                                b"not a valid png".to_vec(),
                            )),
                            100,
                            100,
                            15,
                            "png",
                            cx,
                        )
                    })
                },
            )
            .unwrap()
        });
        cx.run_until_parked();
        corrupt
            .read_with(cx, |m, _| {
                assert!(m.failed);
                assert!(m.decoded.is_none());
                assert!(!m.is_canvas());
                assert_eq!(m.error_title, Some(tr("Couldn’t decode this image")));
                assert!(m.error_detail.is_some());
            })
            .unwrap();

        let avif = cx.update(|cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(400.), px(300.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| {
                    cx.new(|cx| {
                        MediaPreview::unsupported_image(
                            "/tmp/photo.avif".into(),
                            0,
                            0,
                            2048,
                            "avif",
                            tr("AVIF images aren’t supported on this platform yet."),
                            cx,
                        )
                    })
                },
            )
            .unwrap()
        });
        cx.run_until_parked();
        avif.read_with(cx, |m, _| {
            assert!(m.failed);
            assert!(!m.is_canvas());
            assert_eq!(m.format, "avif");
            assert_eq!(m.error_title, Some(tr("Couldn’t preview this image")));
        })
        .unwrap();
    }

    #[test]
    fn checkerboard_uses_low_primitive_tile_grid() {
        let (cols, rows) = checkerboard_tile_grid(size(px(1000.), px(800.)));
        assert_eq!((cols, rows), (4, 4));
        assert_eq!(cols * rows, 16);
    }
}
