//! Per-worktree embedded browser pane UI for the GPUI right panel.
use crate::browser::state::{
    LOCALHOST_PRESETS, PickedElement, ViewportPreset, WorktreeBrowserState, normalize_browser_url,
    worktree_storage_key,
};
use crate::browser::webview::{NativeWebView, WebViewConfig, WebViewEvent};
use crate::git_status::{GitChanged, ProjectGit};
use crate::input::{self, Input};
use crate::right_panel::{icon_action, stroke};
use crate::theme::{accent_color, content, icon};
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    MouseButton, Role, Subscription, Task, Window, canvas, div, prelude::*, px,
};
use natsu_core::i18n::{tr, tr_fmt};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

pub(crate) enum BrowserEvent {
    ElementPicked(Box<PickedElement>),
    StateChanged,
}

pub(crate) struct BrowserPane {
    git: Entity<ProjectGit>,
    focus: FocusHandle,
    address: Entity<Input>,
    picker_note: Entity<Input>,
    worktree: String,
    worktrees: HashMap<String, WorktreeBrowserState>,
    views: HashMap<(String, String), Rc<RefCell<NativeWebView>>>,
    enabled: bool,
    loading: bool,
    can_go_back: bool,
    can_go_forward: bool,
    picker_active: bool,
    url_error: Option<String>,
    poll_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<BrowserEvent> for BrowserPane {}

impl Focusable for BrowserPane {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.address.focus_handle(cx)
    }
}

impl Drop for BrowserPane {
    fn drop(&mut self) {
        for view in self.views.values() {
            let mut v = view.borrow_mut();
            v.set_picker_active(false);
            v.hide();
        }
    }
}

impl BrowserPane {
    pub(crate) fn new(
        git: Entity<ProjectGit>,
        initial: HashMap<String, WorktreeBrowserState>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let address =
            cx.new(|cx| Input::field(tr("Browser URL"), "http://localhost:3000", content(0.4), cx));
        let picker_note = cx.new(|cx| {
            Input::field(
                tr("Element note"),
                tr("Optional note for picked element…"),
                content(0.4),
                cx,
            )
        });
        let worktree = git.read(cx).project().to_owned();
        let mut worktrees = initial;
        for state in worktrees.values_mut() {
            state.ensure_non_empty();
        }
        let initial_url = worktrees
            .get(&worktree)
            .and_then(|s| s.active_tab())
            .map(|t| t.url.clone())
            .unwrap_or_default();
        if !initial_url.is_empty() {
            address.update(cx, |input, cx| input.set_text(initial_url, cx));
        }

        let subscriptions = vec![
            cx.observe(&git, |this, _, cx| this.sync_worktree(cx)),
            cx.subscribe(&git, |this, _, _: &GitChanged, cx| this.sync_worktree(cx)),
            cx.subscribe(&address, |this, _, _: &input::Submitted, cx| {
                this.submit_address(cx);
            }),
        ];

        Self {
            git,
            focus: cx.focus_handle(),
            address,
            picker_note,
            worktree,
            worktrees,
            views: HashMap::new(),
            enabled: false,
            loading: false,
            can_go_back: false,
            can_go_forward: false,
            picker_active: false,
            url_error: None,
            poll_task: None,
            _subscriptions: subscriptions,
        }
    }

    pub(crate) fn snapshot(&self) -> HashMap<String, WorktreeBrowserState> {
        self.worktrees.clone()
    }

    pub(crate) fn active_url(&self) -> String {
        self.worktrees
            .get(&self.worktree)
            .and_then(|s| s.active_tab())
            .map(|t| t.url.clone())
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub(crate) fn picker_active(&self) -> bool {
        self.picker_active
    }

    fn current_state(&self) -> WorktreeBrowserState {
        self.worktrees
            .get(&self.worktree)
            .cloned()
            .unwrap_or_default()
    }

    fn current_state_mut(&mut self) -> &mut WorktreeBrowserState {
        let entry = self.worktrees.entry(self.worktree.clone()).or_default();
        entry.ensure_non_empty();
        entry
    }

    fn active_view_key(&self) -> Option<(String, String)> {
        let tab = self.worktrees.get(&self.worktree)?.active_tab()?;
        if tab.url.trim().is_empty() {
            return None;
        }
        Some((self.worktree.clone(), tab.id.clone()))
    }

    fn hide_all_views(&mut self) {
        for view in self.views.values() {
            view.borrow_mut().hide();
        }
    }

    fn hide_inactive_views(&mut self, active: Option<&(String, String)>) {
        for (key, view) in &self.views {
            if active != Some(key) {
                view.borrow_mut().hide();
            }
        }
    }

    fn ensure_active_view(&mut self) -> Option<Rc<RefCell<NativeWebView>>> {
        let state = self.current_state();
        let tab = state.active_tab()?;
        if tab.url.trim().is_empty() {
            return None;
        }
        let key = (self.worktree.clone(), tab.id.clone());
        let url = tab.url.clone();
        let ephemeral = state.ephemeral;
        let storage_key = worktree_storage_key(&self.worktree);
        let view = self
            .views
            .entry(key)
            .or_insert_with(|| {
                let mut native = NativeWebView::new(WebViewConfig {
                    worktree_key: storage_key,
                    ephemeral,
                });
                native.navigate(&url);
                Rc::new(RefCell::new(native))
            })
            .clone();
        Some(view)
    }

    pub(crate) fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.enabled == enabled {
            return;
        }
        self.enabled = enabled;
        if !enabled {
            self.set_picker_active(false, cx);
            self.hide_all_views();
            self.poll_task = None;
        } else {
            self.ensure_poll_task(cx);
        }
        cx.notify();
    }

    fn ensure_poll_task(&mut self, cx: &mut Context<Self>) {
        if self.poll_task.is_some() || !self.enabled {
            return;
        }
        self.poll_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                let keep_going = this
                    .update(cx, |this, cx| {
                        if !this.enabled {
                            this.poll_task = None;
                            return false;
                        }
                        this.drain_webview_events(cx);
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        }));
    }

    fn drain_webview_events(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.active_view_key() else {
            return;
        };
        let Some(view) = self.views.get(&key).cloned() else {
            return;
        };
        let events = view.borrow_mut().take_events();
        if events.is_empty() {
            return;
        }
        let mut state_changed = false;
        for event in events {
            match event {
                WebViewEvent::Loading(loading) => {
                    self.loading = loading;
                }
                WebViewEvent::Navigated {
                    url,
                    title,
                    can_go_back,
                    can_go_forward,
                } => {
                    self.can_go_back = can_go_back;
                    self.can_go_forward = can_go_forward;
                    let mut updated_url = None;
                    {
                        let state = self.current_state_mut();
                        let tab = state.active_tab_mut();
                        if tab.url != url {
                            tab.url = url.clone();
                            updated_url = Some(url);
                            state_changed = true;
                        }
                        if let Some(title) = title
                            && !title.trim().is_empty()
                            && tab.title != title
                        {
                            tab.title = title;
                            state_changed = true;
                        }
                    }
                    if let Some(url) = updated_url {
                        self.address.update(cx, |input, cx| input.set_text(url, cx));
                    }
                }
                WebViewEvent::Picked(element) => {
                    self.handle_picked_element(*element, cx);
                }
                WebViewEvent::PickerExited => {
                    self.picker_active = false;
                }
            }
        }
        if state_changed {
            cx.emit(BrowserEvent::StateChanged);
        }
        cx.notify();
    }

    fn handle_picked_element(&mut self, mut element: PickedElement, cx: &mut Context<Self>) {
        let note = self.picker_note.read(cx).content.trim().to_owned();
        if !note.is_empty() {
            element.note = Some(note);
            self.picker_note
                .update(cx, |input, cx| input.set_text(String::new(), cx));
        }
        if element.url.trim().is_empty() {
            element.url = self.active_url();
        }
        cx.emit(BrowserEvent::ElementPicked(Box::new(element)));
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn simulate_pick(&mut self, element: PickedElement, cx: &mut Context<Self>) {
        self.handle_picked_element(element, cx);
    }

    fn sync_worktree(&mut self, cx: &mut Context<Self>) {
        let next = self.git.read(cx).project().to_owned();
        if next == self.worktree {
            return;
        }
        self.set_picker_active(false, cx);
        self.hide_all_views();
        self.worktree = next;
        self.url_error = None;
        self.loading = false;
        self.can_go_back = false;
        self.can_go_forward = false;
        let url = self.active_url();
        self.address.update(cx, |input, cx| input.set_text(url, cx));
        cx.notify();
    }

    pub(crate) fn open_url(&mut self, raw: &str, cx: &mut Context<Self>) {
        match normalize_browser_url(raw) {
            Ok(url) => {
                self.url_error = None;
                self.set_picker_active(false, cx);
                let tab_id = {
                    let state = self.current_state_mut();
                    let tab = state.active_tab_mut();
                    tab.url = url.clone();
                    tab.title.clear();
                    tab.id.clone()
                };
                self.address
                    .update(cx, |input, cx| input.set_text(url.clone(), cx));
                let key = (self.worktree.clone(), tab_id);
                if let Some(view) = self.views.get(&key) {
                    view.borrow_mut().navigate(&url);
                } else {
                    let _ = self.ensure_active_view();
                }
                self.ensure_poll_task(cx);
                cx.emit(BrowserEvent::StateChanged);
                cx.notify();
            }
            Err(error) => {
                self.url_error = Some(tr(error).to_owned());
                cx.notify();
            }
        }
    }

    fn submit_address(&mut self, cx: &mut Context<Self>) {
        let raw = self.address.read(cx).content.to_string();
        self.open_url(&raw, cx);
    }

    fn add_tab(&mut self, cx: &mut Context<Self>) {
        self.set_picker_active(false, cx);
        self.hide_all_views();
        self.current_state_mut().add_tab(String::new());
        self.url_error = None;
        self.address
            .update(cx, |input, cx| input.set_text(String::new(), cx));
        cx.emit(BrowserEvent::StateChanged);
        cx.notify();
    }

    fn select_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        let state = self.current_state_mut();
        if ix >= state.tabs.len() || state.active == ix {
            return;
        }
        self.set_picker_active(false, cx);
        self.hide_all_views();
        let url = {
            let state = self.current_state_mut();
            state.active = ix;
            state
                .active_tab()
                .map(|t| t.url.clone())
                .unwrap_or_default()
        };
        self.url_error = None;
        self.address.update(cx, |input, cx| input.set_text(url, cx));
        cx.emit(BrowserEvent::StateChanged);
        cx.notify();
    }

    fn close_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.set_picker_active(false, cx);
        let removed_id = self.current_state_mut().close_tab(ix);
        if let Some(id) = removed_id
            && let Some(view) = self.views.remove(&(self.worktree.clone(), id))
        {
            view.borrow_mut().hide();
        }
        let url = self.active_url();
        self.address.update(cx, |input, cx| input.set_text(url, cx));
        cx.emit(BrowserEvent::StateChanged);
        cx.notify();
    }

    pub(crate) fn set_viewport(&mut self, preset: ViewportPreset, cx: &mut Context<Self>) {
        let state = self.current_state_mut();
        if state.viewport == preset {
            return;
        }
        state.viewport = preset;
        cx.emit(BrowserEvent::StateChanged);
        cx.notify();
    }

    pub(crate) fn toggle_ephemeral(&mut self, cx: &mut Context<Self>) {
        self.set_picker_active(false, cx);
        let worktree = self.worktree.clone();
        let state = self.current_state_mut();
        state.ephemeral = !state.ephemeral;
        // Recreate this worktree's native WebView instances so storage isolation
        // takes effect immediately without carrying over prior cookies.
        self.views.retain(|(wt, _), view| {
            if wt == &worktree {
                view.borrow_mut().hide();
                false
            } else {
                true
            }
        });
        cx.emit(BrowserEvent::StateChanged);
        cx.notify();
    }

    pub(crate) fn toggle_picker(&mut self, cx: &mut Context<Self>) {
        let next = !self.picker_active;
        self.set_picker_active(next, cx);
    }

    pub(crate) fn set_picker_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if active && self.active_url().trim().is_empty() {
            return;
        }
        if self.picker_active == active {
            return;
        }
        self.picker_active = active;
        if let Some(key) = self.active_view_key()
            && let Some(view) = self.views.get(&key)
        {
            view.borrow_mut().set_picker_active(active);
        }
        cx.notify();
    }

    fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(key) = self.active_view_key()
            && let Some(view) = self.views.get(&key).cloned()
        {
            self.set_picker_active(false, cx);
            view.borrow_mut().go_back();
        }
    }

    fn go_forward(&mut self, cx: &mut Context<Self>) {
        if let Some(key) = self.active_view_key()
            && let Some(view) = self.views.get(&key).cloned()
        {
            self.set_picker_active(false, cx);
            view.borrow_mut().go_forward();
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if let Some(key) = self.active_view_key()
            && let Some(view) = self.views.get(&key).cloned()
        {
            self.set_picker_active(false, cx);
            view.borrow_mut().reload();
        }
    }

    fn render_tab_strip(&self, state: &WorktreeBrowserState, cx: &mut Context<Self>) -> AnyElement {
        let ephemeral = state.ephemeral;
        div()
            .id("browser-tab-strip")
            .h(px(30.))
            .flex_shrink_0()
            .px_2()
            .flex()
            .items_center()
            .gap_1()
            .border_b_1()
            .border_color(stroke())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_1()
                    .overflow_hidden()
                    .children(state.tabs.iter().enumerate().map(|(ix, tab)| {
                        let active = ix == state.active;
                        let title = tab.display_title();
                        div()
                            .id(("browser-tab", ix))
                            .role(Role::Tab)
                            .cursor_pointer()
                            .h(px(22.))
                            .max_w(px(140.))
                            .px_2()
                            .rounded(px(5.))
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_size(px(11.))
                            .when(active, |d| {
                                d.bg(content(0.1))
                                    .text_color(content(0.95))
                                    .font_weight(FontWeight::MEDIUM)
                            })
                            .when(!active, |d| {
                                d.text_color(content(0.55))
                                    .hover(|s| s.bg(content(0.06)).text_color(content(0.85)))
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_tab(ix, cx);
                            }))
                            .child(div().flex_1().min_w_0().truncate().child(title))
                            .when(state.tabs.len() > 1 || !tab.url.is_empty(), |d| {
                                d.child(
                                    div()
                                        .id(("browser-tab-close", ix))
                                        .role(Role::Button)
                                        .aria_label(tr("Close tab"))
                                        .size(px(14.))
                                        .rounded(px(3.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .hover(|s| s.bg(content(0.12)))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.close_tab(ix, cx);
                                        }))
                                        .child(icon("close", 10.).text_color(content(0.6))),
                                )
                            })
                    })),
            )
            .child(
                icon_action("browser-new-tab", tr("New browser tab"), "plus", true)
                    .on_click(cx.listener(|this, _, _, cx| this.add_tab(cx))),
            )
            .child(
                div()
                    .id("browser-ephemeral-toggle")
                    .debug_selector(|| "browser-ephemeral-toggle".into())
                    .role(Role::Button)
                    .aria_label(if ephemeral {
                        tr("Ephemeral session enabled")
                    } else {
                        tr("Enable ephemeral session")
                    })
                    .cursor_pointer()
                    .h(px(20.))
                    .px_1p5()
                    .rounded(px(4.))
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_size(px(10.))
                    .when(ephemeral, |d| {
                        d.bg(accent_color().opacity(0.18))
                            .text_color(accent_color())
                    })
                    .when(!ephemeral, |d| {
                        d.text_color(content(0.5))
                            .hover(|s| s.bg(content(0.08)).text_color(content(0.85)))
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_ephemeral(cx)))
                    .child(icon("shield", 11.).text_color(if ephemeral {
                        accent_color()
                    } else {
                        content(0.55)
                    }))
                    .child(tr("Private")),
            )
            .into_any_element()
    }

    fn render_toolbar(&self, state: &WorktreeBrowserState, cx: &mut Context<Self>) -> AnyElement {
        let has_url = !self.active_url().trim().is_empty();
        let picker_active = self.picker_active;
        let url_for_external = self.active_url();
        div()
            .id("browser-toolbar")
            .flex_shrink_0()
            .px_2()
            .py_1p5()
            .flex()
            .flex_col()
            .gap_1p5()
            .border_b_1()
            .border_color(stroke())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        icon_action("browser-back", tr("Back"), "chevron-left", self.can_go_back)
                            .on_click(cx.listener(|this, _, _, cx| this.go_back(cx))),
                    )
                    .child(
                        icon_action(
                            "browser-forward",
                            tr("Forward"),
                            "chevron-right",
                            self.can_go_forward,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.go_forward(cx))),
                    )
                    .child(
                        icon_action("browser-reload", tr("Reload"), "refresh-cw", has_url)
                            .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                    )
                    .child(
                        div()
                            .id("browser-address-bar")
                            .debug_selector(|| "browser-address-bar".into())
                            .flex_1()
                            .min_w_0()
                            .h(px(26.))
                            .px_2()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(content(0.1))
                            .bg(content(0.04))
                            .flex()
                            .items_center()
                            .child(self.address.clone()),
                    )
                    .child(
                        div()
                            .id("browser-element-picker")
                            .debug_selector(|| "browser-element-picker".into())
                            .role(Role::Button)
                            .aria_label(tr("Pick DOM element"))
                            .cursor_pointer()
                            .size(px(24.))
                            .flex_shrink_0()
                            .rounded(px(5.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(!has_url, |d| d.opacity(0.4))
                            .when(picker_active, |d| {
                                d.bg(accent_color().opacity(0.22))
                                    .border_1()
                                    .border_color(accent_color().opacity(0.5))
                            })
                            .when(!picker_active && has_url, |d| {
                                d.hover(|s| s.bg(content(0.1)))
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_picker(cx)))
                            .child(icon("pipette", 13.).text_color(if picker_active {
                                accent_color()
                            } else {
                                content(0.75)
                            })),
                    )
                    .child(
                        icon_action(
                            "browser-open-external",
                            tr("Open in external browser"),
                            "external-link",
                            has_url,
                        )
                        .on_click(move |_, _, cx| {
                            if !url_for_external.trim().is_empty() {
                                cx.open_url(&url_for_external);
                            }
                        }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .child(
                        div().flex().items_center().gap_1().children(
                            ViewportPreset::ALL
                                .into_iter()
                                .enumerate()
                                .map(|(ix, preset)| {
                                    let selected = state.viewport == preset;
                                    div()
                                        .id(("browser-viewport", ix))
                                        .role(Role::Button)
                                        .cursor_pointer()
                                        .px_1p5()
                                        .py(px(2.))
                                        .rounded(px(4.))
                                        .text_size(px(10.))
                                        .when(selected, |d| {
                                            d.bg(content(0.12))
                                                .text_color(content(0.95))
                                                .font_weight(FontWeight::MEDIUM)
                                        })
                                        .when(!selected, |d| {
                                            d.text_color(content(0.5)).hover(|s| {
                                                s.bg(content(0.06)).text_color(content(0.85))
                                            })
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.set_viewport(preset, cx);
                                        }))
                                        .child(preset.label())
                                }),
                        ),
                    )
                    .when(self.loading, |d| {
                        d.child(
                            div()
                                .text_size(px(10.))
                                .text_color(content(0.5))
                                .child(tr("Loading…")),
                        )
                    }),
            )
            .when_some(self.url_error.clone(), |d, err| {
                d.child(
                    div()
                        .text_size(px(11.))
                        .text_color(gpui::rgb(crate::right_panel::RED_400))
                        .child(err),
                )
            })
            .when(picker_active, |d| {
                d.child(
                    div()
                        .id("browser-picker-banner")
                        .debug_selector(|| "browser-picker-banner".into())
                        .px_2()
                        .py_1p5()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(accent_color().opacity(0.35))
                        .bg(accent_color().opacity(0.1))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .text_size(px(11.))
                                .text_color(content(0.9))
                                .child(tr("Element Picker active — click an element to attach"))
                                .child(
                                    div()
                                        .id("browser-picker-done")
                                        .role(Role::Button)
                                        .cursor_pointer()
                                        .px_1p5()
                                        .py(px(1.))
                                        .rounded(px(4.))
                                        .bg(content(0.12))
                                        .text_size(px(10.))
                                        .hover(|s| s.bg(content(0.2)))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.set_picker_active(false, cx);
                                        }))
                                        .child(tr("Done")),
                                ),
                        )
                        .child(
                            div()
                                .h(px(24.))
                                .px_1p5()
                                .rounded(px(4.))
                                .border_1()
                                .border_color(content(0.1))
                                .bg(content(0.05))
                                .flex()
                                .items_center()
                                .child(self.picker_note.clone()),
                        ),
                )
            })
            .into_any_element()
    }

    fn render_empty_state(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("browser-empty-state")
            .debug_selector(|| "browser-empty-state".into())
            .flex_1()
            .min_h_0()
            .p_4()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .child(icon("globe", 24.).text_color(content(0.35)))
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(content(0.85))
                    .child(tr("Preview a local dev server")),
            )
            .child(
                div()
                    .max_w(px(240.))
                    .text_size(px(11.))
                    .text_color(content(0.5))
                    .child(tr(
                        "Enter a localhost or HTTPS URL above, or open a common dev server port:",
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_center()
                    .gap_1p5()
                    .children(
                        LOCALHOST_PRESETS
                            .into_iter()
                            .enumerate()
                            .map(|(ix, preset)| {
                                div()
                                    .id(("browser-preset", ix))
                                    .role(Role::Button)
                                    .cursor_pointer()
                                    .px_2()
                                    .py_1()
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(content(0.1))
                                    .bg(content(0.04))
                                    .text_size(px(11.))
                                    .text_color(content(0.8))
                                    .hover(|s| s.bg(content(0.1)).text_color(content(1.)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_url(preset, cx);
                                    }))
                                    .child(preset)
                            }),
                    ),
            )
            .into_any_element()
    }

    fn render_viewport(&mut self, state: &WorktreeBrowserState) -> AnyElement {
        let active_key = self.active_view_key();
        self.hide_inactive_views(active_key.as_ref());
        let Some(view) = self.ensure_active_view() else {
            return div().flex_1().into_any_element();
        };
        let unavailable = view.borrow().availability_note().map(str::to_owned);
        let url = self.active_url();
        let visible = self.enabled;
        let view_for_canvas = view.clone();
        let surface = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                view_for_canvas
                    .borrow_mut()
                    .sync_frame(window, bounds, visible, true);
            },
        )
        .size_full();

        let container = div()
            .id("browser-webview-surface")
            .debug_selector(|| "browser-webview-surface".into())
            .relative()
            .overflow_hidden()
            .when_some(state.viewport.dimensions(), |d, (w, h)| {
                d.w(px(w))
                    .max_w_full()
                    .h(px(h))
                    .max_h_full()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(content(0.12))
            })
            .when(state.viewport.dimensions().is_none(), |d| d.size_full())
            .child(surface)
            .when_some(unavailable, |d, note| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .p_4()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .bg(content(0.03))
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(content(0.85))
                                .child(tr_fmt("Loaded {url}", &[("url", &url)])),
                        )
                        .child(
                            div()
                                .max_w(px(260.))
                                .text_size(px(11.))
                                .text_color(content(0.55))
                                .child(note),
                        ),
                )
            });

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .when(state.viewport.dimensions().is_some(), |d| d.p_2())
            .child(container)
            .into_any_element()
    }
}

impl Render for BrowserPane {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.current_state();
        let has_url = !self.active_url().trim().is_empty();
        let body = if has_url {
            self.render_viewport(&state)
        } else {
            self.hide_all_views();
            self.render_empty_state(cx)
        };
        div()
            .id("browser-pane")
            .debug_selector(|| "browser-pane".into())
            .track_focus(&self.focus)
            .role(Role::Group)
            .aria_label(tr("Browser"))
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(self.render_tab_strip(&state, cx))
            .child(self.render_toolbar(&state, cx))
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::state::ElementBounds;
    use gpui::TestAppContext;

    #[gpui::test]
    fn switching_worktrees_preserves_independent_urls(cx: &mut TestAppContext) {
        let git = cx.new(|cx| ProjectGit::new("/repo/wt-a".into(), cx));
        let (pane, cx) = cx.add_window_view(|window, cx| {
            BrowserPane::new(git.clone(), HashMap::new(), window, cx)
        });

        pane.update(cx, |pane, cx| {
            pane.open_url("http://localhost:3000", cx);
            assert_eq!(pane.active_url(), "http://localhost:3000");
        });

        git.update(cx, |git, cx| git.set_project("/repo/wt-b".into(), cx));
        cx.run_until_parked();

        pane.update(cx, |pane, cx| {
            assert_eq!(pane.active_url(), "");
            pane.open_url("http://localhost:5173/admin", cx);
            assert_eq!(pane.active_url(), "http://localhost:5173/admin");
        });

        git.update(cx, |git, cx| git.set_project("/repo/wt-a".into(), cx));
        cx.run_until_parked();

        pane.read_with(cx, |pane, _| {
            assert_eq!(pane.active_url(), "http://localhost:3000");
        });

        let snapshot = pane.read_with(cx, |pane, _| pane.snapshot());
        assert_eq!(
            snapshot["/repo/wt-a"].active_tab().unwrap().url,
            "http://localhost:3000"
        );
        assert_eq!(
            snapshot["/repo/wt-b"].active_tab().unwrap().url,
            "http://localhost:5173/admin"
        );
    }

    #[gpui::test]
    fn element_picker_emits_picked_element_with_optional_note(cx: &mut TestAppContext) {
        let git = cx.new(|cx| ProjectGit::new("/repo/wt-a".into(), cx));
        let (pane, cx) = cx.add_window_view(|window, cx| {
            BrowserPane::new(git.clone(), HashMap::new(), window, cx)
        });

        let picked = Rc::new(RefCell::new(Vec::<PickedElement>::new()));
        let picked_sink = picked.clone();
        cx.update(|_, cx| {
            cx.subscribe(&pane, move |_, event: &BrowserEvent, _| {
                if let BrowserEvent::ElementPicked(el) = event {
                    picked_sink.borrow_mut().push(el.as_ref().clone());
                }
            })
            .detach();
        });

        pane.update(cx, |pane, cx| {
            pane.open_url("http://localhost:3000", cx);
            pane.toggle_picker(cx);
            assert!(pane.picker_active());
            pane.picker_note
                .update(cx, |input, cx| input.set_text("Tighten padding".into(), cx));
            pane.simulate_pick(
                PickedElement {
                    id: "dom-1".into(),
                    url: String::new(),
                    tag: "button".into(),
                    selector: "button.cta".into(),
                    text: "Continue".into(),
                    bbox: ElementBounds {
                        x: 24.0,
                        y: 80.0,
                        width: 110.0,
                        height: 36.0,
                    },
                    note: None,
                    screenshot_path: None,
                },
                cx,
            );
        });

        let events = picked.borrow();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].url, "http://localhost:3000");
        assert_eq!(events[0].selector, "button.cta");
        assert_eq!(events[0].note.as_deref(), Some("Tighten padding"));
    }

    #[gpui::test]
    fn ephemeral_toggle_and_viewport_presets_persist_per_worktree(cx: &mut TestAppContext) {
        let git = cx.new(|cx| ProjectGit::new("/repo/wt-a".into(), cx));
        let (pane, cx) = cx.add_window_view(|window, cx| {
            BrowserPane::new(git.clone(), HashMap::new(), window, cx)
        });

        pane.update(cx, |pane, cx| {
            pane.open_url("http://localhost:3000", cx);
            pane.set_viewport(ViewportPreset::Mobile, cx);
            pane.toggle_ephemeral(cx);
        });

        git.update(cx, |git, cx| git.set_project("/repo/wt-b".into(), cx));
        cx.run_until_parked();

        pane.update(cx, |pane, cx| {
            pane.open_url("http://localhost:5173", cx);
            pane.set_viewport(ViewportPreset::Desktop, cx);
        });

        let snapshot = pane.read_with(cx, |pane, _| pane.snapshot());
        assert_eq!(snapshot["/repo/wt-a"].viewport, ViewportPreset::Mobile);
        assert!(snapshot["/repo/wt-a"].ephemeral);
        assert_eq!(snapshot["/repo/wt-b"].viewport, ViewportPreset::Desktop);
        assert!(!snapshot["/repo/wt-b"].ephemeral);
    }
}
