//! AgentMarkdown's file-link actions, with browser actions for web links.
use super::*;
use crate::popover::{Menu, MenuAction, MenuEvent, MenuItem, menu_popover};
use gpui::{AnyElement, Entity, Point, Subscription};
use natsu_core::files;
use natsu_core::i18n::{tr, tr_fmt};
use std::path::Path;
use std::time::Duration;

const LINK_ERROR_TIMEOUT: Duration = Duration::from_secs(7);

#[derive(Default)]
pub(super) struct State {
    pub(super) open: Option<OpenMenu>,
    error: Option<String>,
    error_timer: Option<gpui::Task<()>>,
}
impl State {
    pub(super) fn has_error(&self) -> bool {
        self.error.is_some()
    }
}
pub(super) struct OpenMenu {
    position: Point<Pixels>,
    menu: Entity<Menu>,
    _events: Subscription,
}
enum Target {
    File {
        path: String,
        location: Option<(usize, usize)>,
        base: Option<String>,
    },
    Web(String),
}
impl Target {
    fn resolve(url: &str, bases: &[String]) -> Option<Self> {
        if markdown::web_link(url) {
            return Some(Self::Web(url.into()));
        }
        if !markdown::local_link(url) {
            return None;
        }
        let (path, location, base) = crate::file_editor::resolve_file_location_in(url, bases);
        if !Path::new(&path).is_absolute() {
            return None;
        }
        Some(Self::File {
            path,
            location,
            base: base.map(str::to_owned),
        })
    }
    fn items(&self) -> Vec<MenuItem> {
        match self {
            Self::Web(_) => vec![
                MenuAction::new("open-web", tr("Open Link")).into(),
                MenuAction::new("copy-link", tr("Copy Link Address")).into(),
            ],
            Self::File { base, .. } => {
                let reveal = if cfg!(target_os = "macos") {
                    tr("Reveal in Finder")
                } else if cfg!(target_os = "windows") {
                    tr("Reveal in File Explorer")
                } else {
                    tr("Open Containing Folder")
                };
                let mut items = vec![
                    MenuAction::new("open-natsu", tr("Open in Natsu")).into(),
                    MenuAction::new("open-default", tr("Open in Default App")).into(),
                    MenuAction::new("reveal", reveal).into(),
                    MenuItem::Separator,
                    MenuAction::new("copy-path", tr("Copy Path")).into(),
                ];
                if base.is_some() {
                    items.push(
                        MenuAction::new("copy-relative-path", tr("Copy Relative Path")).into(),
                    );
                }
                items
            }
        }
    }
}
impl TranscriptView {
    pub(crate) fn file_link_roots(&self) -> Vec<String> {
        if !self.file_link_bases.is_empty() {
            self.file_link_bases.clone()
        } else if let Some(base) = &self.file_link_base {
            vec![base.clone()]
        } else {
            Vec::new()
        }
    }
    pub(super) fn clear_link_error(&mut self, cx: &mut Context<Self>) {
        self.links.error = None;
        self.links.error_timer = None;
        cx.notify();
    }
    pub(super) fn set_link_error(&mut self, message: String, cx: &mut Context<Self>) {
        self.links.error = Some(message);
        self.links.error_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LINK_ERROR_TIMEOUT).await;
            let _ = this.update(cx, |this, cx| {
                this.links.error = None;
                this.links.error_timer = None;
                cx.notify();
            });
        }));
        cx.notify();
    }
    pub(super) fn open_link_menu(
        &mut self,
        request: &markdown::LinkMenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let roots = self.file_link_roots();
        let Some(target) = Target::resolve(&request.url, &roots) else {
            return;
        };
        self.selection.hide_menu();
        self.links.error = None;
        self.links.error_timer = None;
        self.links.open = None;
        // Replacing an open menu must restore to the transcript, rather than
        // retaining a focus handle owned by the menu that is being discarded.
        if let Some(focus) = &self.selection_focus {
            window.focus(focus, cx);
        }
        let label = if matches!(&target, Target::File { .. }) {
            tr("File link actions")
        } else {
            tr("Link actions")
        };
        let menu = cx.new(|cx| Menu::new(label, target.items(), window, cx));
        let events = cx.subscribe_in(
            &menu,
            window,
            move |this, _, event: &MenuEvent, window, cx| {
                this.links.open = None;
                if let MenuEvent::Picked(id, _) = event {
                    this.run_link_action(id, &target, window, cx);
                }
                cx.notify();
            },
        );
        self.links.open = Some(OpenMenu {
            position: request.position,
            menu,
            _events: events,
        });
        cx.stop_propagation();
        cx.notify();
    }
    fn run_link_action(
        &mut self,
        action: &str,
        target: &Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match (action, target) {
            ("open-web", Target::Web(url)) => cx.open_url(url),
            ("copy-link", Target::Web(url)) => {
                cx.write_to_clipboard(ClipboardItem::new_string(url.clone()))
            }
            ("open-natsu", Target::File { path, location, .. }) => {
                let target = location.map_or_else(
                    || path.clone(),
                    |(line, column)| format!("{path}:{line}:{column}"),
                );
                window.dispatch_action(Box::new(crate::file_editor::OpenPath(target)), cx);
            }
            ("copy-path", Target::File { path, .. }) => {
                cx.write_to_clipboard(ClipboardItem::new_string(path.clone()))
            }
            ("copy-relative-path", Target::File { path, base, .. }) => cx.write_to_clipboard(
                ClipboardItem::new_string(files::display_path(path, base.as_deref())),
            ),
            ("open-default" | "reveal", Target::File { path, .. }) => {
                let path = path.clone();
                let external = action == "open-default";
                let work = cx.background_executor().spawn(async move {
                    if external {
                        files::open_path_with_default_app(Path::new(&path))
                    } else {
                        files::reveal_path(Path::new(&path))
                    }
                });
                cx.spawn(async move |this, cx| {
                    if let Err(error) = work.await {
                        let _ = this.update(cx, |this, cx| {
                            let action = if external {
                                "open the file in its default app"
                            } else {
                                "complete the file action"
                            };
                            this.set_link_error(
                                tr_fmt(
                                    "Could not {action}: {error}",
                                    &[("action", &tr(action)), ("error", &error)],
                                ),
                                cx,
                            );
                        });
                    }
                })
                .detach();
            }
            _ => {}
        }
    }
    pub(super) fn link_overlays(&self, cx: &mut Context<Self>) -> AnyElement {
        let max_width = if self.viewport.size.width > px(0.) {
            (self.viewport.size.width - px(32.))
                .max(px(0.))
                .min(px(384.))
        } else {
            px(384.)
        };
        div()
            .absolute()
            .inset_0()
            .when_some(self.links.open.as_ref(), |d, open| {
                d.child(
                    menu_popover(&open.menu, Anchor::Point(open.position), cx)
                        .allow_outside_press(),
                )
            })
            .when_some(self.links.error.as_ref(), |d, error| {
                d.child(
                    div()
                        .id("transcript-link-error")
                        .debug_selector(|| "transcript-link-error".into())
                        .role(Role::Alert)
                        .absolute()
                        .bottom(px(16.))
                        .right(px(16.))
                        .max_w(max_width)
                        .flex()
                        .items_start()
                        .gap_3()
                        .px_3()
                        .py_2()
                        .rounded(px(12.))
                        .border_1()
                        .border_color(rgb(0xf87171))
                        .bg(rgb(0x252525))
                        .text_size(px(12.))
                        .text_color(rgb(0xfca5a5))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_x_hidden()
                                .child(error.clone()),
                        )
                        .child(
                            div()
                                .id("dismiss-link-error")
                                .debug_selector(|| "dismiss-link-error".into())
                                .role(Role::Button)
                                .aria_label(tr("Dismiss file action error"))
                                .flex_shrink_0()
                                .cursor_pointer()
                                .child(tr("Dismiss"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear_link_error(cx);
                                })),
                        ),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext, size};

    #[gpui::test]
    fn link_error_toast_fits_narrow_pane_and_dismisses_by_click_escape_and_timeout(
        cx: &mut TestAppContext,
    ) {
        let window = cx.update(|cx| {
            cx.open_window(
                gpui::WindowOptions {
                    window_bounds: Some(gpui::WindowBounds::Windowed(gpui::Bounds::centered(
                        None,
                        size(px(358.), px(500.)),
                        cx,
                    ))),
                    ..Default::default()
                },
                |_, cx| cx.new(|_| TranscriptView::new()),
            )
            .unwrap()
        });
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.simulate_window_resize(window.into(), size(px(358.), px(500.)));
        visual.run_until_parked();
        visual.refresh().unwrap();

        let long_error = "Could not open the file in its default app: \
            C:\\Users\\Administrator\\very-long-workspace-folder-name\\nested-subdir\\report.md: \
            No such file or directory";
        window
            .update(visual, |view, _, cx| {
                view.set_link_error(long_error.into(), cx);
            })
            .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();

        let toast = visual
            .debug_bounds("transcript-link-error")
            .expect("toast should render");
        let dismiss = visual
            .debug_bounds("dismiss-link-error")
            .expect("dismiss button should render");
        assert!(
            toast.left() >= px(0.) && toast.right() <= px(358.),
            "toast {toast:?} must stay within 358px pane"
        );
        assert!(
            dismiss.left() >= px(0.)
                && dismiss.right() <= px(358.)
                && dismiss.size.width > px(0.)
                && dismiss.size.height > px(0.),
            "dismiss button {dismiss:?} must remain visible and clickable in 358px pane"
        );

        // Clicking Dismiss clears the error.
        visual.simulate_click(dismiss.center(), Default::default());
        visual.run_until_parked();
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("transcript-link-error").is_none());

        // Pressing Escape clears the error when transcript is focused.
        window
            .update(visual, |view, window, cx| {
                if let Some(focus) = &view.selection_focus {
                    window.focus(focus, cx);
                }
                view.set_link_error(long_error.into(), cx);
            })
            .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("transcript-link-error").is_some());
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("transcript-link-error").is_none());

        // Auto-dismiss timer cancels on replacement so old timer cannot clear a newer error.
        window
            .update(visual, |view, _, cx| {
                view.set_link_error("first error".into(), cx);
            })
            .unwrap();
        visual.run_until_parked();
        visual.executor().advance_clock(Duration::from_secs(4));
        visual.run_until_parked();
        window
            .update(visual, |view, _, cx| {
                assert!(view.links.has_error());
                view.set_link_error("second error".into(), cx);
            })
            .unwrap();
        visual.run_until_parked();
        visual.executor().advance_clock(Duration::from_secs(4));
        visual.run_until_parked();
        window
            .read_with(visual, |view, _| {
                assert_eq!(
                    view.links.error.as_deref(),
                    Some("second error"),
                    "previous timer must not clear newer error"
                );
            })
            .unwrap();
        visual.executor().advance_clock(Duration::from_secs(4));
        visual.run_until_parked();
        window
            .read_with(visual, |view, _| {
                assert!(
                    !view.links.has_error(),
                    "error should auto-dismiss after timeout"
                );
            })
            .unwrap();
    }
}
