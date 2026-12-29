//! AgentMarkdown's file-link actions, with browser actions for web links.
use super::*;
use crate::file_editor::{FileContext, FileLink, Target as FileTarget};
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
    File(FileTarget),
    Web(String),
}
impl Target {
    fn items(&self) -> Vec<MenuItem> {
        match self {
            Self::Web(_) => vec![
                MenuAction::new("open-web", tr("Open Link")).into(),
                MenuAction::new("copy-link", tr("Copy Link Address")).into(),
            ],
            Self::File(FileTarget { base, path, .. }) => {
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
                if natsu_core::remote::parse_remote_path(path).is_some() {
                    items.drain(1..4);
                }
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
    pub(crate) fn clear_file_contexts(&mut self) {
        self.file_contexts.clear();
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
    pub(crate) fn turn_context(&self, turn: usize) -> FileContext {
        let info = self.turns.get(&turn);
        let root = info
            .and_then(|t| t.joined_turn)
            .and_then(|t| self.turns.get(&t))
            .or(info);
        let saved = info
            .and_then(|t| t.execution_cwd.as_deref())
            .filter(|s| !s.is_empty())
            .or_else(|| root.and_then(|t| t.execution_cwd.as_deref()));
        // The host is a session property. In particular, a host-supplied
        // absolute cwd can never turn a remote link into a local disk read.
        let session = self.file_link_base.as_deref().unwrap_or("");
        let remote = natsu_core::remote::parse_remote_path(session);
        let saved = saved.filter(|cwd| {
            !cwd.is_empty()
                && natsu_core::remote::parse_remote_path(cwd).is_none_or(|origin| {
                    remote
                        .as_ref()
                        .is_some_and(|host| host.environment_id == origin.environment_id)
                })
        });
        let mut context = FileContext::new(saved.unwrap_or(session));
        if remote.is_some()
            && let Some(cwd) = saved
            && !cwd.starts_with("remote://")
        {
            context.root =
                natsu_core::files::document::resolve_path(Path::new(cwd), Path::new(session))
                    .to_string_lossy()
                    .into_owned();
        }
        context.legacy = !self.document && saved.is_none();
        if remote.is_none()
            && let Some(root) = root
        {
            for visit in &root.checkouts {
                if !context.checkouts.iter().any(|c| c.id == visit.tree.id) {
                    context.checkouts.push(visit.tree.clone());
                }
                if let Some(tool) = &visit.tool {
                    context
                        .tool_roots
                        .push((tool.clone(), visit.tree.path.clone()));
                } else if context.legacy {
                    context.root.clone_from(&visit.tree.path);
                    context.legacy = false;
                }
            }
        }
        if remote.is_none() && context.legacy {
            context.candidates.clone_from(&self.file_link_bases);
        }
        context
    }

    pub(super) fn tool_context(&self, start: usize) -> FileContext {
        let turn = self.source[..start.min(self.source.len())]
            .iter()
            .rposition(Row::is_prompt)
            .map_or(0, |i| i + 1);
        self.turn_context(turn)
    }

    /// Only earlier operations in this prompt can explain a reply. This also
    /// keeps a later tool update from redirecting an earlier Markdown message.
    pub(crate) fn reply_context(&mut self, turn: usize, start: usize) -> Arc<FileContext> {
        let base = self.turn_context(turn);
        if self.document || start <= turn || start > self.source.len() {
            return Arc::new(base);
        }
        if let Some(cached) = self.file_contexts.get(&(turn, start))
            && cached.root == base.root
            && cached.legacy == base.legacy
            && cached.checkouts == base.checkouts
            && cached.tool_roots == base.tool_roots
            && cached.candidates == base.candidates
        {
            return cached.clone();
        }
        let mut context = base.clone();
        for at in turn..start {
            if self.source[at].role != "tool" || !self.source[at].first {
                continue;
            }
            if let Some(tool) = self.ensure_tool_parsed(at) {
                let shown = tool.summary.presentation();
                let op = base
                    .for_tool(&tool.summary.id)
                    .operation(&shown.directories);
                context.record(&op, shown.file_path.as_deref());
                for step in &shown.steps {
                    context.record(&op, step.file_path.as_deref());
                }
            }
        }
        let context = Arc::new(context);
        if self.file_contexts.len() >= 128 {
            self.file_contexts.clear();
        }
        self.file_contexts.insert((turn, start), context.clone());
        context
    }
    pub(super) fn open_link_menu(
        &mut self,
        request: &markdown::LinkMenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(file) = &request.file {
            if let Some(target) = file.single() {
                self.show_link_menu(Target::File(target.clone()), request.position, window, cx);
            } else {
                let choose = file.prompt(window, cx);
                let position = request.position;
                cx.spawn_in(window, async move |this, cx| {
                    if let Some(target) = choose.await {
                        let _ = this.update_in(cx, |this, window, cx| {
                            this.show_link_menu(Target::File(target), position, window, cx)
                        });
                    }
                })
                .detach();
            }
        } else if markdown::web_link(&request.url) {
            self.show_link_menu(
                Target::Web(request.url.clone()),
                request.position,
                window,
                cx,
            );
        } else if markdown::local_link(&request.url)
            && let Some(target) = FileContext::default().link(&request.url, None).single()
        {
            self.show_link_menu(Target::File(target.clone()), request.position, window, cx);
        }
    }

    fn show_link_menu(
        &mut self,
        target: Target,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selection.hide_menu();
        self.links.error = None;
        self.links.error_timer = None;
        self.links.open = None;
        // Replacing an open menu must restore to the transcript, rather than
        // retaining a focus handle owned by the menu that is being discarded.
        if let Some(focus) = &self.selection_focus {
            window.focus(focus, cx);
        }
        let label = if matches!(&target, Target::File(_)) {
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
            position,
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
            ("open-web", Target::Web(url)) => {
                if crate::browser::is_localhost_url(url) {
                    window
                        .dispatch_action(Box::new(crate::browser::OpenBrowserUrl(url.clone())), cx);
                } else {
                    cx.open_url(url);
                }
            }
            ("copy-link", Target::Web(url)) => {
                cx.write_to_clipboard(ClipboardItem::new_string(url.clone()))
            }
            ("open-natsu", Target::File(target)) => {
                let target = FileLink::from(target.clone());
                window.dispatch_action(Box::new(crate::file_editor::OpenPath(target)), cx);
            }
            ("copy-path", Target::File(FileTarget { path, .. })) => {
                cx.write_to_clipboard(ClipboardItem::new_string(path.clone()))
            }
            ("copy-relative-path", Target::File(FileTarget { path, base, .. })) => cx
                .write_to_clipboard(ClipboardItem::new_string(files::display_path(
                    path,
                    base.as_deref(),
                ))),
            ("open-default" | "reveal", Target::File(target)) => {
                let target = target.clone();
                let external = action == "open-default";
                let work = cx.background_executor().spawn(async move {
                    target.verify()?;
                    let path = target.path;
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

    #[gpui::test]
    fn file_provenance_project_replacement_does_not_rebind_history(cx: &mut TestAppContext) {
        let view = cx.new(|_| TranscriptView::new());
        view.update(cx, |view, _| {
            view.file_link_base = Some("/home".into());
            view.file_link_bases = vec!["/new".into()];
            let unknown = view.turn_context(1).operation(&[]).link("same.rs", None);
            assert!(unknown.confirm && unknown.single().is_none());
            view.turns.entry(1).or_default().execution_cwd = Some("/removed".into());
            view.turns.entry(3).or_default().joined_turn = Some(1);
            for turn in [1, 3] {
                let link = view.turn_context(turn).link("same.rs", None);
                assert_eq!(
                    link.single().unwrap().path.replace('\\', "/"),
                    "/removed/same.rs"
                );
            }
        });
    }

    #[gpui::test]
    fn file_provenance_remote_turn_never_opens_a_host_path_locally(cx: &mut gpui::TestAppContext) {
        let view = cx.new(|_| TranscriptView::new());
        view.update(cx, |view, _| {
            view.file_link_base = Some("remote://server/a".into());
            view.turns.entry(1).or_default().execution_cwd = Some("/b".into());
            let context = view.turn_context(1);
            assert_eq!(
                context
                    .link("file:///tmp/a.rs", None)
                    .single()
                    .unwrap()
                    .path,
                "remote://server/tmp/a.rs"
            );
            assert_eq!(
                context.link("same.rs", None).single().unwrap().path,
                "remote://server/b/same.rs"
            );
            view.turns.entry(1).or_default().execution_cwd = Some("remote://other/b".into());
            assert!(
                view.turn_context(1)
                    .link("same.rs", None)
                    .single()
                    .is_none()
            );
        });
    }

    #[gpui::test]
    fn file_provenance_menu_keeps_path_and_relative_base_across_switch(
        cx: &mut gpui::TestAppContext,
    ) {
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|_| TranscriptView::new())
            })
            .unwrap()
        });
        window
            .update(cx, |view, window, cx| {
                let base = FileContext::new(if cfg!(windows) { "D:/b" } else { "/b" });
                let link = base.link("natsu-literal-file:docs/a%20b#L7", None);
                let target = Target::File(link.single().unwrap().clone());
                view.file_link_base = Some("/other".into());
                for (id, expected) in [
                    ("copy-path", link.label()),
                    ("copy-relative-path", "docs/a%20b#L7".into()),
                ] {
                    view.run_link_action(id, &target, window, cx);
                    assert_eq!(
                        cx.read_from_clipboard()
                            .unwrap()
                            .text()
                            .unwrap()
                            .replace('\\', "/"),
                        expected.replace('\\', "/")
                    );
                }
            })
            .unwrap();
    }
}
