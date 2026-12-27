//! macOS WKWebView backend for the embedded browser pane.
//!
//! Strictly separate from `crate::monos::html::NavigationGuard` so static Mono
//! HTML artifacts remain sandboxed without network access.
use crate::browser::picker::{
    PICKER_ACTIVATE_JS, PICKER_DEACTIVATE_JS, PickerBridgeMessage, parse_picker_message,
};
use crate::browser::state::is_allowed_navigation_url;
use crate::browser::webview::{WebViewConfig, WebViewEvent};
use gpui::{Bounds, Pixels, Window};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained,
    runtime::ProtocolObject,
};
use objc2_app_kit::{NSView, NSWindowOrderingMode};
use objc2_foundation::{
    NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSURL, NSURLRequest,
};
use objc2_web_kit::{
    WKNavigation, WKNavigationAction, WKNavigationActionPolicy, WKNavigationDelegate,
    WKScriptMessage, WKScriptMessageHandler, WKUserContentController, WKWebView,
    WKWebViewConfiguration, WKWebsiteDataStore,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::cell::Cell;
use std::sync::{Arc, Mutex};

define_class!(
    #[unsafe(super(NSView))]
    #[name = "NatsuBrowserClip"]
    #[thread_kind = MainThreadOnly]
    #[ivars = Cell<bool>]
    struct BrowserClip;
    unsafe impl NSObjectProtocol for BrowserClip {}
    impl BrowserClip {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool {
            true
        }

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

struct NavIvars {
    events: Arc<Mutex<Vec<WebViewEvent>>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "NatsuBrowserNavigation"]
    #[thread_kind = MainThreadOnly]
    #[ivars = NavIvars]
    struct BrowserNavigation;
    unsafe impl NSObjectProtocol for BrowserNavigation {}
    unsafe impl WKNavigationDelegate for BrowserNavigation {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        unsafe fn decide(
            &self,
            _: &WKWebView,
            action: &WKNavigationAction,
            reply: &block2::DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            let allowed = unsafe { action.request().URL() }
                .and_then(|url| url.absoluteString())
                .is_none_or(|url| is_allowed_navigation_url(&url.to_string()));
            reply.call((if allowed {
                WKNavigationActionPolicy::Allow
            } else {
                WKNavigationActionPolicy::Cancel
            },));
        }

        #[unsafe(method(webView:didStartProvisionalNavigation:))]
        unsafe fn did_start(&self, _: &WKWebView, _: Option<&WKNavigation>) {
            if let Ok(mut events) = self.ivars().events.lock() {
                events.push(WebViewEvent::Loading(true));
            }
        }

        #[unsafe(method(webView:didFinishNavigation:))]
        unsafe fn did_finish(&self, web: &WKWebView, _: Option<&WKNavigation>) {
            let url = unsafe { web.URL() }
                .and_then(|u| u.absoluteString())
                .map(|s| s.to_string())
                .unwrap_or_default();
            let title = unsafe { web.title() }.map(|t| t.to_string());
            let can_go_back = unsafe { web.canGoBack() };
            let can_go_forward = unsafe { web.canGoForward() };
            if let Ok(mut events) = self.ivars().events.lock() {
                events.push(WebViewEvent::Loading(false));
                if !url.is_empty() {
                    events.push(WebViewEvent::Navigated {
                        url,
                        title,
                        can_go_back,
                        can_go_forward,
                    });
                }
            }
        }
    }
);

struct PickerHandlerIvars {
    events: Arc<Mutex<Vec<WebViewEvent>>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "NatsuBrowserPickerHandler"]
    #[thread_kind = MainThreadOnly]
    #[ivars = PickerHandlerIvars]
    struct PickerScriptHandler;
    unsafe impl NSObjectProtocol for PickerScriptHandler {}
    unsafe impl WKScriptMessageHandler for PickerScriptHandler {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        unsafe fn did_receive(&self, _: &WKUserContentController, message: &WKScriptMessage) {
            let body = unsafe { message.body() };
            let description = body.description().to_string();
            if let Some(parsed) = parse_picker_message(&description) {
                if let Ok(mut events) = self.ivars().events.lock() {
                    match parsed {
                        PickerBridgeMessage::Picked(el) => events.push(WebViewEvent::Picked(el)),
                        PickerBridgeMessage::Exited => events.push(WebViewEvent::PickerExited),
                    }
                }
            }
        }
    }
);

struct HostedMac {
    clip: Retained<BrowserClip>,
    web: Retained<WKWebView>,
    _nav: Retained<BrowserNavigation>,
    _picker_handler: Retained<PickerScriptHandler>,
}

impl Drop for HostedMac {
    fn drop(&mut self) {
        self.clip.removeFromSuperview();
    }
}

pub(crate) struct MacWebView {
    config: WebViewConfig,
    hosted: Option<HostedMac>,
    events: Arc<Mutex<Vec<WebViewEvent>>>,
    pending_url: Option<String>,
    picker_active: bool,
}

impl MacWebView {
    pub(crate) fn new(config: WebViewConfig) -> Self {
        Self {
            config,
            hosted: None,
            events: Arc::new(Mutex::new(Vec::new())),
            pending_url: None,
            picker_active: false,
        }
    }

    pub(crate) fn sync_frame(
        &mut self,
        window: &Window,
        bounds: Bounds<Pixels>,
        visible: bool,
        interactive: bool,
    ) {
        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            return;
        };
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
            return;
        };
        let parent = unsafe { &*handle.ns_view.as_ptr().cast::<NSView>() };
        let zoom = window.content_zoom();
        let clipped = bounds
            .intersect(&window.content_mask().bounds)
            .map(|v| v * zoom);
        let bounds = bounds.map(|v| v * zoom);
        if !visible || clipped.size.width <= gpui::px(0.) || clipped.size.height <= gpui::px(0.) {
            self.hide();
            return;
        }

        let x = f64::from(clipped.origin.x);
        let y = f64::from(clipped.origin.y);
        let clip_w = f64::from(clipped.size.width);
        let clip_h = f64::from(clipped.size.height);
        let y = if parent.isFlipped() {
            y
        } else {
            parent.bounds().size.height - y - clip_h
        };
        let rect = NSRect::new(NSPoint::new(x, y), NSSize::new(clip_w, clip_h));
        let web_rect = NSRect::new(
            NSPoint::new(
                f64::from(bounds.left() - clipped.left()),
                f64::from(bounds.top() - clipped.top()),
            ),
            NSSize::new(f64::from(bounds.size.width), f64::from(bounds.size.height)),
        );

        if self.hosted.is_none() {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            let hosted = unsafe {
                let clip = BrowserClip::alloc(mtm).set_ivars(Cell::new(interactive));
                let clip: Retained<BrowserClip> = msg_send![super(clip), initWithFrame: rect];
                clip.setWantsLayer(true);
                clip.setClipsToBounds(true);

                let config = WKWebViewConfiguration::new(mtm);
                config
                    .preferences()
                    .setJavaScriptCanOpenWindowsAutomatically(false);
                if self.config.ephemeral {
                    config.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(mtm));
                } else {
                    config.setWebsiteDataStore(&WKWebsiteDataStore::defaultDataStore(mtm));
                }

                let picker_handler =
                    PickerScriptHandler::alloc(mtm).set_ivars(PickerHandlerIvars {
                        events: self.events.clone(),
                    });
                let picker_handler: Retained<PickerScriptHandler> =
                    msg_send![super(picker_handler), init];
                config.userContentController().addScriptMessageHandler_name(
                    ProtocolObject::from_ref(&*picker_handler),
                    &NSString::from_str("natsuPicker"),
                );

                let web = WKWebView::initWithFrame_configuration(
                    WKWebView::alloc(mtm),
                    web_rect,
                    &config,
                );
                let nav = BrowserNavigation::alloc(mtm).set_ivars(NavIvars {
                    events: self.events.clone(),
                });
                let nav: Retained<BrowserNavigation> = msg_send![super(nav), init];
                web.setNavigationDelegate(Some(ProtocolObject::from_ref(&*nav)));
                clip.addSubview(&web);
                HostedMac {
                    clip,
                    web,
                    _nav: nav,
                    _picker_handler: picker_handler,
                }
            };
            self.hosted = Some(hosted);
            if let Some(url) = self.pending_url.clone() {
                self.navigate(&url);
            }
            if self.picker_active {
                self.set_picker_active(true);
            }
        }

        if let Some(hosted) = &self.hosted {
            parent.addSubview_positioned_relativeTo(
                &hosted.clip,
                NSWindowOrderingMode::Above,
                None,
            );
            hosted.clip.ivars().set(interactive);
            hosted.clip.setFrame(rect);
            hosted.web.setFrame(web_rect);
            unsafe { hosted.web.setPageZoom(f64::from(zoom)) };
            hosted.clip.setHidden(false);
        }
    }

    pub(crate) fn navigate(&mut self, url: &str) {
        if !is_allowed_navigation_url(url) {
            return;
        }
        self.pending_url = Some(url.to_owned());
        if let Some(hosted) = &self.hosted {
            unsafe {
                if let Some(ns_url) = NSURL::URLWithString(&NSString::from_str(url)) {
                    let req = NSURLRequest::requestWithURL(&ns_url);
                    hosted.web.loadRequest(&req);
                }
            }
        }
    }

    pub(crate) fn go_back(&mut self) {
        if let Some(hosted) = &self.hosted {
            unsafe {
                hosted.web.goBack();
            }
        }
    }

    pub(crate) fn go_forward(&mut self) {
        if let Some(hosted) = &self.hosted {
            unsafe {
                hosted.web.goForward();
            }
        }
    }

    pub(crate) fn reload(&mut self) {
        if let Some(hosted) = &self.hosted {
            unsafe {
                hosted.web.reload();
            }
        }
    }

    pub(crate) fn set_picker_active(&mut self, active: bool) {
        self.picker_active = active;
        if let Some(hosted) = &self.hosted {
            let script = if active {
                PICKER_ACTIVATE_JS
            } else {
                PICKER_DEACTIVATE_JS
            };
            unsafe {
                hosted
                    .web
                    .evaluateJavaScript_completionHandler(&NSString::from_str(script), None);
            }
        }
    }

    pub(crate) fn hide(&mut self) {
        if let Some(hosted) = &self.hosted {
            hosted.clip.setHidden(true);
        }
    }

    pub(crate) fn take_events(&mut self) -> Vec<WebViewEvent> {
        self.events
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default()
    }

    pub(crate) fn availability_note(&self) -> Option<&str> {
        None
    }
}
