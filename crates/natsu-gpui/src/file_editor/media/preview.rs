//! A tab owns its input snapshot and at most one rasterized PDF page.
use super::*;
use crate::pdf_preview;
use gpui::{ListAlignment, ListState, list};

pub(super) struct Preview {
    bytes: Arc<Vec<u8>>,
    pub(super) page: u32,
    count: u32,
    loading: bool,
    error: Option<&'static str>,
    word: Option<(word::Content, ListState)>,
}

pub(super) fn sprite(mut pixels: image::RgbaImage) -> Arc<RenderImage> {
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]))
}

impl MediaPreview {
    pub(in crate::file_editor) fn snapshot(&self) -> Option<Arc<Vec<u8>>> {
        self.preview.as_ref().map(|p| p.bytes.clone())
    }

    pub(in crate::file_editor) fn document(
        path: String,
        format: &'static str,
        bytes: Vec<u8>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::canvas(path, format, bytes.len(), cx);
        this.preview = Some(Preview {
            bytes: Arc::new(bytes),
            page: 1,
            count: 0,
            loading: false,
            error: None,
            word: None,
        });
        cx.on_release(|this, cx| {
            if let Some((content, _)) = this.preview.as_mut().and_then(|p| p.word.take()) {
                for image in content.images {
                    cx.drop_image(image, None);
                }
            }
        })
        .detach();
        this.load_page(1, cx);
        this
    }

    pub(super) fn is_canvas(&self) -> bool {
        self.image.is_some() || self.decoded.is_some()
    }

    pub(super) fn page_title(&self) -> String {
        let name = file_name(&self.path);
        match &self.preview {
            Some(p) => tr_fmt(
                "{name} · Page {page}",
                &[("name", &name), ("page", &p.page)],
            ),
            None => name,
        }
    }

    fn load_page(&mut self, page: u32, cx: &mut Context<Self>) {
        let Some(p) = &mut self.preview else { return };
        if p.loading || page == 0 || page > p.count.max(1) {
            return;
        }
        p.page = page;
        p.loading = true;
        p.error = None;
        self.menu = None;
        self.scroll.set_offset(point(px(0.), px(0.)));
        if let Some(old) = self.decoded.take() {
            cx.drop_image(old, None);
        }
        let bytes = p.bytes.clone();
        let format = self.format.clone();
        enum Loaded {
            Word(word::Content),
            Pdf(u32, Arc<RenderImage>),
        }
        let work = cx.background_executor().spawn(async move {
            if format == "pdf" {
                pdf_preview::load(bytes, page - 1)
                    .map(|p| Loaded::Pdf(p.count, sprite(p.pixels)))
                    .map_err(|err| match err {
                        pdf_preview::Error::Encrypted => tr("Password-protected documents can’t be previewed."),
                        pdf_preview::Error::Timeout => tr("This page took too long to render."),
                        pdf_preview::Error::Invalid => tr("Couldn’t render this PDF page. The file may be damaged or unsupported."),
                    })
            } else {
                word::read(&bytes, format == "doc").map(Loaded::Word)
            }
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                let Some(p) = &mut this.preview else { return };
                p.loading = false;
                match result {
                    Ok(Loaded::Word(content)) => {
                        let state =
                            ListState::new(content.rows.len(), ListAlignment::Top, px(320.));
                        p.word = Some((content, state));
                    }
                    Ok(Loaded::Pdf(count, image)) => {
                        p.count = count;
                        this.width = image.size(0).width.0 as u32;
                        this.height = image.size(0).height.0 as u32;
                        this.decoded = Some(image);
                    }
                    Err(error) => p.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn document_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.preview.as_ref().unwrap();
        if let Some((_, state)) = &p.word {
            return div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .debug_selector(|| "word-preview".into())
                .child(
                    list(
                        state.clone(),
                        cx.processor(|this, ix, _, _| {
                            let (content, _) =
                                this.preview.as_ref().unwrap().word.as_ref().unwrap();
                            content.row(ix)
                        }),
                    )
                    .size_full()
                    .pb_5(),
                )
                .into_any_element();
        }
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .p_4()
            .gap_2()
            .text_size(px(13.))
            .text_color(content(0.7))
            .child(p.error.unwrap_or_else(|| tr("Opening file…")))
            .when(p.error.is_some(), |d| {
                d.child(
                    div()
                        .id("retry-preview")
                        .role(Role::Button)
                        .aria_label(tr("Retry"))
                        .child(tr("Retry"))
                        .cursor_pointer()
                        .tab_index(0)
                        .focus_visible(crate::theme::focus_ring)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(MediaEvent::Retry))),
                )
            })
            .into_any_element()
    }

    pub(super) fn document_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.preview.as_ref().unwrap();
        let bar = div().flex().items_center().gap_2().flex_shrink_0();
        if self.format != "pdf" {
            return bar
                .child(if self.format == "doc" {
                    tr("DOC · Text only · Read-only")
                } else {
                    tr("DOCX · Reflowed · Read-only")
                })
                .into_any_element();
        }
        let page = p.page;
        let prev = !p.loading && page > 1;
        let next = !p.loading && page < p.count;
        bar.child(
            icon_action("pdf-prev", tr("Previous page"), "chevron-left", prev)
                .debug_selector(|| "pdf-prev".into())
                .when(prev, |d| {
                    d.tab_index(0)
                        .focus_visible(crate::theme::focus_ring)
                        .on_click(cx.listener(move |this, _, _, cx| this.load_page(page - 1, cx)))
                }),
        )
        .child(if p.count == 0 {
            "PDF".to_string()
        } else {
            format!("{page} / {}", p.count)
        })
        .child(
            icon_action("pdf-next", tr("Next page"), "chevron-right", next)
                .debug_selector(|| "pdf-next".into())
                .when(next, |d| {
                    d.tab_index(0)
                        .focus_visible(crate::theme::focus_ring)
                        .on_click(cx.listener(move |this, _, _, cx| this.load_page(page + 1, cx)))
                }),
        )
        .into_any_element()
    }
}
