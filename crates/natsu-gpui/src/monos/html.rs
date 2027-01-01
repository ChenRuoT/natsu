//! Generated HTML lives in an opaque sandbox with no app bridge or network.
#[cfg(target_os = "macos")]
use gpui::canvas;
#[cfg(not(target_os = "macos"))]
use gpui::div;
use gpui::{Context, Window, prelude::*};
#[cfg(not(target_os = "macos"))]
use natsu_core::i18n::{tr, tr_fmt};
#[cfg(target_os = "macos")]
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained,
    runtime::ProtocolObject,
};
#[cfg(target_os = "macos")]
use objc2_app_kit::{NSView, NSWindowOrderingMode};
#[cfg(target_os = "macos")]
use objc2_foundation::{NSObject, NSObjectProtocol};
#[cfg(target_os = "macos")]
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
#[cfg(target_os = "macos")]
use objc2_web_kit::{
    WKNavigationAction, WKNavigationActionPolicy, WKNavigationDelegate, WKNavigationType,
    WKWebView, WKWebViewConfiguration, WKWebsiteDataStore,
};
#[cfg(target_os = "macos")]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
#[cfg(target_os = "macos")]
use std::{cell::RefCell, rc::Rc, sync::Arc};
#[cfg(target_os = "macos")]
define_class!(
    #[unsafe(super(NSView))]
    #[name = "NatsuArtifactClip"]
    #[thread_kind = MainThreadOnly]
    #[ivars = std::cell::Cell<bool>]
    struct ArtifactClip;
    unsafe impl NSObjectProtocol for ArtifactClip {}
    impl ArtifactClip {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool { true }

        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> Option<Retained<NSView>> {
            if !self.ivars().get() {
                None
            } else {
                unsafe { msg_send![super(self), hitTest: point] }
            }
        }
    }
);
#[cfg(target_os = "macos")]
define_class!(
    #[unsafe(super(NSObject))]
    #[name = "NatsuArtifactNavigation"]
    #[thread_kind=MainThreadOnly]
    #[ivars=gpui::AsyncApp]
    struct NavigationGuard;
    unsafe impl NSObjectProtocol for NavigationGuard {}
    unsafe impl WKNavigationDelegate for NavigationGuard {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        unsafe fn decide(
            &self,
            _: &WKWebView,
            action: &WKNavigationAction,
            reply: &block2::DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            let url = unsafe { action.request().URL() }.and_then(|url| url.absoluteString());
            if unsafe { action.navigationType() } == WKNavigationType::LinkActivated
                && let Some(url) = url.as_ref()
                && (url.to_string().starts_with("https://")
                    || url.to_string().starts_with("http://"))
            {
                let url = url.to_string();
                self.ivars().clone().update(|cx| cx.open_url(&url));
            }
            let allowed = url.is_none_or(|url| {
                let s = url.to_string();
                s.starts_with("about:blank") || s.starts_with("about:srcdoc")
            });
            reply.call((if allowed {
                WKNavigationActionPolicy::Allow
            } else {
                WKNavigationActionPolicy::Cancel
            },));
        }
    }
);
#[cfg(target_os = "macos")]
struct Hosted {
    clip: Retained<ArtifactClip>,
    web: Retained<WKWebView>,
    _guard: Retained<NavigationGuard>,
    markup: Arc<str>,
}
#[cfg(target_os = "macos")]
struct Markup {
    ink: gpui::Hsla,
    accent: gpui::Hsla,
    html: Arc<str>,
}
pub(super) struct Html {
    body: String,
    interactive: bool,
    #[cfg(target_os = "macos")]
    markup: Option<Markup>,
    #[cfg(target_os = "macos")]
    view: Rc<RefCell<Option<Hosted>>>,
    #[cfg(not(target_os = "macos"))]
    title: Option<String>,
    #[cfg(not(target_os = "macos"))]
    open_error: Option<String>,
}
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
fn sandbox(body: &str) -> String {
    let color = |value: gpui::Hsla| {
        let value: gpui::Rgba = value.into();
        format!(
            "#{:02x}{:02x}{:02x}",
            (value.r * 255.) as u8,
            (value.g * 255.) as u8,
            (value.b * 255.) as u8
        )
    };
    let ink: gpui::Rgba = crate::theme::content(1.).into();
    let foreground = color(crate::theme::content(1.));
    let accent = color(crate::theme::accent_color());
    let light = ink.r * 0.2126 + ink.g * 0.7152 + ink.b * 0.0722 < 0.5;
    let background = if light { "#fafafa" } else { "#141414" };
    let muted = if light { "#737373" } else { "#969696" };
    let surface = if light { "#eeeeee" } else { "#222222" };
    let border = if light { "#d4d4d4" } else { "#383838" };
    let source = format!(
        "<!doctype html><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; script-src 'unsafe-inline' https:; style-src 'unsafe-inline' https:; img-src data: blob: https:; font-src data: https:; media-src data: blob: https:; worker-src blob:; connect-src 'none'; frame-src 'none'; base-uri 'none'; form-action 'none'\"><meta name=viewport content=\"width=device-width,initial-scale=1\"><style>:root{{--background:{background};--foreground:{foreground};--muted:{muted};--surface:{surface};--border:{border};--accent:{accent};--link:{accent};--positive:#10b981;--negative:#f43f5e;--chart-1:{accent};--chart-2:#10b981;--chart-3:#f59e0b;--chart-4:#f43f5e;--chart-5:#a78bfa;--chart-6:#22d3ee;--font-sans:system-ui;--font-mono:ui-monospace,monospace;--radius:10px;color-scheme:{scheme}}}body{{font:14px var(--font-sans);margin:20px;color:var(--foreground);background:var(--background)}}a{{color:var(--link)}}</style>{body}",
        scheme = if light { "light" } else { "dark" }
    );
    format!(
        "<!doctype html><meta charset=\"utf-8\"><style>html,body,iframe{{margin:0;border:0;width:100%;height:100%;overflow:hidden;background:{background}}}</style><iframe sandbox=\"allow-scripts\" referrerpolicy=\"no-referrer\" srcdoc=\"{}\"></iframe>",
        escape(&source)
    )
}
impl Html {
    pub(super) fn new(body: String) -> Self {
        Self {
            #[cfg(not(target_os = "macos"))]
            title: extract_title(&body),
            #[cfg(not(target_os = "macos"))]
            open_error: None,
            body,
            interactive: true,
            #[cfg(target_os = "macos")]
            markup: None,
            #[cfg(target_os = "macos")]
            view: Rc::new(RefCell::new(None)),
        }
    }
    #[cfg(target_os = "macos")]
    fn markup(&mut self) -> Arc<str> {
        let ink = crate::theme::content(1.);
        let accent = crate::theme::accent_color();
        if self
            .markup
            .as_ref()
            .is_none_or(|m| m.ink != ink || m.accent != accent)
        {
            self.markup = Some(Markup {
                ink,
                accent,
                html: sandbox(&self.body).into(),
            });
        }
        self.markup.as_ref().unwrap().html.clone()
    }
    pub(super) fn set_interactive(&mut self, interactive: bool) {
        if self.interactive != interactive {
            self.interactive = interactive;
        }
    }
    pub(super) fn hide(&self) {
        #[cfg(target_os = "macos")]
        if let Some(view) = self.view.borrow().as_ref() {
            view.clip.setHidden(true);
        }
    }
}
impl gpui::Render for Html {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(target_os = "macos")]
        {
            let view = self.view.clone();
            let html = self.markup();
            let app = cx.to_async();
            let interactive = self.interactive;
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let Ok(handle) = HasWindowHandle::window_handle(window) else {
                        return;
                    };
                    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
                        return;
                    };
                    // GPUI keeps its AppKit content view alive throughout paint.
                    let parent = unsafe { &*handle.ns_view.as_ptr().cast::<NSView>() };
                    // AppKit frames are in window points; GPUI's are divided
                    // by the interface zoom.
                    let zoom = window.content_zoom();
                    let clipped = bounds
                        .intersect(&window.content_mask().bounds)
                        .map(|v| v * zoom);
                    let bounds = bounds.map(|v| v * zoom);
                    let mut view = view.borrow_mut();
                    if clipped.size.width <= gpui::px(0.) || clipped.size.height <= gpui::px(0.) {
                        if let Some(view) = view.as_ref() {
                            view.clip.setHidden(true);
                        }
                        return;
                    }
                    let x = f64::from(clipped.origin.x);
                    let y = f64::from(clipped.origin.y);
                    let clip_width = f64::from(clipped.size.width);
                    let clip_height = f64::from(clipped.size.height);
                    let width = f64::from(bounds.size.width);
                    let height = f64::from(bounds.size.height);
                    let y = if parent.isFlipped() {
                        y
                    } else {
                        parent.bounds().size.height - y - clip_height
                    };
                    let rect =
                        NSRect::new(NSPoint::new(x, y), NSSize::new(clip_width, clip_height));
                    // Keep the document at its full layout size while its
                    // native host follows GPUI's moving content mask.
                    let web_rect = NSRect::new(
                        NSPoint::new(
                            f64::from(bounds.left() - clipped.left()),
                            f64::from(bounds.top() - clipped.top()),
                        ),
                        NSSize::new(width, height),
                    );
                    if view.is_none() {
                        let Some(mtm) = MainThreadMarker::new() else {
                            return;
                        };
                        // No message handlers, file base URL,
                        // app credentials or persistent website data are installed.
                        let hosted = unsafe {
                            let clip = ArtifactClip::alloc(mtm)
                                .set_ivars(std::cell::Cell::new(interactive));
                            let clip: Retained<ArtifactClip> =
                                msg_send![super(clip), initWithFrame: rect];
                            clip.setWantsLayer(true);
                            clip.setClipsToBounds(true);
                            let config = WKWebViewConfiguration::new(mtm);
                            config
                                .preferences()
                                .setJavaScriptCanOpenWindowsAutomatically(false);
                            config.setWebsiteDataStore(
                                &WKWebsiteDataStore::nonPersistentDataStore(mtm),
                            );
                            let web = WKWebView::initWithFrame_configuration(
                                WKWebView::alloc(mtm),
                                web_rect,
                                &config,
                            );
                            let guard = NavigationGuard::alloc(mtm).set_ivars(app.clone());
                            let guard: Retained<NavigationGuard> = msg_send![super(guard), init];
                            web.setNavigationDelegate(Some(ProtocolObject::from_ref(&*guard)));
                            web.loadHTMLString_baseURL(&NSString::from_str(&html), None);
                            clip.addSubview(&web);
                            Hosted {
                                clip,
                                web,
                                _guard: guard,
                                markup: html.clone(),
                            }
                        };
                        *view = Some(hosted);
                    }
                    if let Some(view) = view.as_mut() {
                        if !Arc::ptr_eq(&view.markup, &html) {
                            unsafe {
                                view.web
                                    .loadHTMLString_baseURL(&NSString::from_str(&html), None);
                            }
                            view.markup = html.clone();
                        }
                        parent.addSubview_positioned_relativeTo(
                            &view.clip,
                            NSWindowOrderingMode::Above,
                            None,
                        );
                        view.clip.ivars().set(interactive);
                        view.clip.setFrame(rect);
                        view.web.setFrame(web_rect);
                        unsafe { view.web.setPageZoom(f64::from(zoom)) };
                        view.clip.setHidden(false);
                    }
                },
            )
            .size_full()
            .into_any_element()
        }
        #[cfg(not(target_os = "macos"))]
        {
            use crate::theme::content;
            let title = self
                .title
                .clone()
                .unwrap_or_else(|| tr("HTML artifact").to_string());
            let open = tr("Open in browser");
            div()
                .id("mono-html-preview")
                .size_full()
                .p_4()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_sm().text_color(content(0.9)).child(title))
                .child(
                    div()
                        .text_xs()
                        .text_color(content(0.55))
                        .child(format!("HTML · {}", byte_size(self.body.len()))),
                )
                .child(div().text_xs().text_color(content(0.7)).child(tr(
                    "Opens in your default browser as a sandboxed local file, with no access to Natsu.",
                )))
                .child(
                    div().flex().child(
                        div()
                            .id("mono-html-open")
                            .role(gpui::Role::Button)
                            .aria_label(open)
                            .px_3()
                            .py_1()
                            .rounded_md()
                            .text_sm()
                            .bg(content(0.1))
                            .hover(|s| s.bg(content(0.15)))
                            .cursor_pointer()
                            .child(open)
                            .tab_index(0).focus_visible(crate::theme::focus_ring).on_click(cx.listener(|this, _, _, cx| this.open_in_browser(cx))),
                    ),
                )
                .when_some(self.open_error.clone(), |d, error| {
                    d.child(div().text_xs().text_color(content(0.7)).child(error))
                })
                .into_any_element()
        }
    }
}
#[cfg(not(target_os = "macos"))]
impl Html {
    /// Writes the sandboxed page to its content-addressed temp file and
    /// hands its file:// URL to the default browser.
    fn open_in_browser(&mut self, cx: &mut Context<Self>) {
        let page = sandbox(&self.body);
        let path = preview_path(&std::env::temp_dir(), &page);
        self.open_error = match write_preview(&path, &page) {
            Ok(()) => {
                cx.open_url(&file_url(&path));
                None
            }
            Err(error) => Some(tr_fmt(
                "Couldn't open the preview: {error}",
                &[("error", &error)],
            )),
        };
        cx.notify();
    }
}
/// The page's `<title>`, else its first heading, as plain text.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn extract_title(html: &str) -> Option<String> {
    // ASCII lowercasing keeps every byte offset valid in `html`.
    let lower = html.to_ascii_lowercase();
    let inner = |open: &str, close: &str| -> Option<String> {
        let start = lower.find(open)?;
        let start = start + lower[start..].find('>')? + 1;
        let end = start + lower[start..].find(close)?;
        let text = plain_text(&html[start..end]);
        (!text.is_empty()).then_some(text)
    };
    inner("<title", "</title")
        .or_else(|| (1..=6).find_map(|level| inner(&format!("<h{level}"), &format!("</h{level}"))))
}
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn plain_text(fragment: &str) -> String {
    let mut text = String::new();
    let mut in_tag = false;
    for c in fragment.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => text.push(c),
            _ => {}
        }
    }
    let text = text
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&");
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match text.char_indices().nth(120) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text,
    }
}
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn byte_size(bytes: usize) -> String {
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
/// `<temp>/natsu-html/<fnv1a-64 of the page>.html`; the name depends only on
/// the written bytes, so reopening the same artifact reuses its file.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn preview_path(temp: &std::path::Path, page: &str) -> std::path::PathBuf {
    let hash = page.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    temp.join("natsu-html").join(format!("{hash:016x}.html"))
}
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn write_preview(path: &std::path::Path, page: &str) -> std::io::Result<()> {
    use std::io::Write;
    let dir = path
        .parent()
        .ok_or_else(|| std::io::Error::other("preview path has no parent"))?;
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)?;
    // A shared temp dir could hold a planted symlink; refuse to follow it.
    if !std::fs::symlink_metadata(dir)?.is_dir() {
        return Err(std::io::Error::other("natsu-html is not a directory"));
    }
    // Write a fresh file and rename it over the target, which replaces
    // (never follows) whatever is already at that name.
    let staging = path.with_extension(format!("{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&staging);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&staging)?;
    // On a shared /tmp another user could have made natsu-html first: the
    // directory must belong to us (the owner of the file just created) and
    // be closed to everyone else before anything is written into it.
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let ours = file.metadata()?.uid();
        let meta = std::fs::symlink_metadata(dir)?;
        if meta.uid() != ours || meta.mode() & 0o077 != 0 {
            drop(file);
            let _ = std::fs::remove_file(&staging);
            return Err(std::io::Error::other(
                "natsu-html belongs to another user or is open to them",
            ));
        }
    }
    file.write_all(page.as_bytes())?;
    drop(file);
    std::fs::rename(&staging, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&staging);
    })
}
/// A `file://` URL for a local path, percent-encoding everything but
/// unreserved characters and separators.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn file_url(path: &std::path::Path) -> String {
    let raw = path.to_string_lossy();
    let raw = if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_string()
    };
    let raw = if cfg!(windows) {
        raw.replace('\\', "/")
    } else {
        raw
    };
    let mut encoded = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' | b':' => {
                encoded.push(byte as char)
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    if encoded.starts_with("//") {
        format!("file:{encoded}")
    } else if encoded.starts_with('/') {
        format!("file://{encoded}")
    } else {
        format!("file:///{encoded}")
    }
}
#[cfg(target_os = "macos")]
impl Drop for Html {
    fn drop(&mut self) {
        if let Some(view) = self.view.borrow_mut().take() {
            view.clip.removeFromSuperview();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn generated_markup_cannot_escape_the_opaque_iframe() {
        let html = sandbox("\"><script>window.top.postMessage('x','*')</script>");
        assert!(html.contains("sandbox=\"allow-scripts\""));
        assert!(!html.contains("allow-same-origin"));
        assert!(html.contains("connect-src 'none'"));
        assert!(html.contains("&lt;script&gt;"));
    }

    #[test]
    fn title_comes_from_title_then_first_heading() {
        assert_eq!(
            extract_title("<HTML><Title lang=en>\n  Q3 &amp; Q4 <b>report</b> </TITLE><h1>x</h1>")
                .as_deref(),
            Some("Q3 & Q4 report")
        );
        assert_eq!(
            extract_title("<title> </title><h2 class=a>Sales</h2><h1>Later</h1>").as_deref(),
            Some("Later")
        );
        assert_eq!(
            extract_title("<p>no title</p><h3>Chart</h3>").as_deref(),
            Some("Chart")
        );
        assert_eq!(extract_title("<p>plain</p>"), None);
        assert_eq!(extract_title("<title>never closed"), None);
        let long = format!("<title>{}</title>", "é".repeat(200));
        assert_eq!(
            extract_title(&long).unwrap().chars().count(),
            121,
            "truncated on a char boundary with an ellipsis"
        );
    }

    #[test]
    fn preview_files_are_named_by_content_hash_under_natsu_html() {
        let temp = std::path::Path::new("tmp-root");
        let a = preview_path(temp, "<p>a</p>");
        assert_eq!(a, preview_path(temp, "<p>a</p>"));
        assert_ne!(a, preview_path(temp, "<p>b</p>"));
        assert_eq!(a.parent(), Some(temp.join("natsu-html").as_path()));
        let name = a.file_name().unwrap().to_str().unwrap();
        assert_eq!(name.len(), "0123456789abcdef.html".len());
        assert!(name.ends_with(".html"));
        // FNV-1a 64 of the empty page is its offset basis.
        assert_eq!(
            preview_path(temp, "").file_name().unwrap(),
            "cbf29ce484222325.html"
        );
    }

    #[test]
    fn written_previews_stay_in_their_temp_file() {
        let temp = std::env::temp_dir().join(format!("natsu-html-test-{}", std::process::id()));
        let path = preview_path(&temp, "<p>x</p>");
        write_preview(&path, "<p>x</p>").unwrap();
        write_preview(&path, "<p>x</p>").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "<p>x</p>");
        let entries = std::fs::read_dir(path.parent().unwrap()).unwrap().count();
        assert_eq!(entries, 1, "no staging file is left behind");
        std::fs::remove_dir_all(&temp).unwrap();
    }

    #[test]
    fn file_urls_are_absolute_and_encoded() {
        #[cfg(windows)]
        {
            let url = file_url(std::path::Path::new(r"\\?\C:\Users\李 a\natsu-html\f.html"));
            assert_eq!(url, "file:///C:/Users/%E6%9D%8E%20a/natsu-html/f.html");
            let url = file_url(std::path::Path::new(r"C:\Temp\x#.html"));
            assert_eq!(url, "file:///C:/Temp/x%23.html");
        }
        #[cfg(unix)]
        assert_eq!(
            file_url(std::path::Path::new("/tmp/natsu-html/a b.html")),
            "file:///tmp/natsu-html/a%20b.html"
        );
    }
}
