use super::*;
use crate::popover::{Align, Anchor, popover};
use gpui::{
    Animation, AnimationExt, AnyElement, ClipboardItem, CursorStyle, Div, FontWeight, Hsla,
    MouseButton, Pixels, Role, SharedString, Stateful, Toggled, Window, canvas, div, list,
    prelude::*, px, rgb,
};
use natsu_core::i18n::{tr, tr_fmt};

fn action(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Stateful<Div> {
    plain_action(id, label).hover(|s| s.bg(content(0.07)).text_color(content(1.)))
}
/// An [`action`] without its hover, for callers that set their own.
fn plain_action(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Stateful<Div> {
    let id: SharedString = id.into();
    let label = label.into();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .h(px(28.))
        .px(px(10.))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .rounded(px(6.))
        .text_size(px(12.))
        .text_color(content(0.7))
        .cursor_pointer()
        .child(label)
}
/// The green of the tick that confirms a copy.
const COPIED: Hsla = Hsla {
    h: 0.396,
    s: 0.72,
    l: 0.56,
    a: 1.,
};
const COPIED_POP: Duration = Duration::from_millis(260);

fn icon_action(id: impl Into<SharedString>, label: &str, name: &'static str) -> Stateful<Div> {
    icon_action_ink(id, label, name, content(0.7))
}
fn icon_action_ink(
    id: impl Into<SharedString>,
    label: &str,
    name: &'static str,
    ink: Hsla,
) -> Stateful<Div> {
    icon_action_with(id, label, action_icon(name, ink), ink)
}
fn icon_action_with(
    id: impl Into<SharedString>,
    label: &str,
    glyph: impl IntoElement,
    ink: Hsla,
) -> Stateful<Div> {
    let id: SharedString = id.into();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.to_owned())
        .h(px(28.))
        .px(px(10.))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .rounded(px(6.))
        .text_size(px(12.))
        .text_color(content(0.7))
        .cursor_pointer()
        .hover(move |s| {
            if ink == background_base() {
                s.bg(background_base().opacity(0.1)).text_color(ink)
            } else {
                s.bg(content(0.07)).text_color(content(1.))
            }
        })
        .child(glyph)
        .child(label.to_owned())
}
fn action_icon(name: &'static str, ink: Hsla) -> gpui::Svg {
    icon(name, 14.).text_color(ink)
}
pub(crate) fn relative_time(iso: &str) -> String {
    if model::timestamp_ms(iso) == 0 {
        return String::new();
    }
    let mut value =
        (((model::timestamp_ms(iso) - chrono::Utc::now().timestamp_millis()) as f64 / 1000.) + 0.5)
            .floor();
    let mut unit = "second";
    for (step, name) in [
        (60., "second"),
        (60., "minute"),
        (24., "hour"),
        (7., "day"),
        (4.34524, "week"),
        (12., "month"),
        (f64::INFINITY, "year"),
    ] {
        unit = name;
        if value.abs() < step {
            break;
        }
        value = ((value / step) + 0.5).floor();
    }
    let amount = value as i64;
    match (unit, amount) {
        ("second", 0) => tr("now").into(),
        ("day", -1) => tr("yesterday").into(),
        ("day", 1) => tr("tomorrow").into(),
        ("week" | "month" | "year", -1) => tr_fmt("last {unit}", &[("unit", &tr(unit))]),
        ("week" | "month" | "year", 1) => tr_fmt("next {unit}", &[("unit", &tr(unit))]),
        _ => {
            let count = amount.unsigned_abs();
            let label = if count == 1 {
                tr_fmt("{count} {unit}", &[("count", &count), ("unit", &tr(unit))])
            } else {
                tr_fmt("{count} {unit}s", &[("count", &count), ("unit", &tr(unit))])
            };
            if amount > 0 {
                tr_fmt("in {label}", &[("label", &label)])
            } else {
                tr_fmt("{label} ago", &[("label", &label)])
            }
        }
    }
}
fn review_label(state: &str) -> String {
    match state.trim().to_uppercase().as_str() {
        "APPROVED" => tr("Approved").into(),
        "CHANGES_REQUESTED" => tr("Changes requested").into(),
        "COMMENTED" => tr("Commented").into(),
        "DISMISSED" => tr("Dismissed").into(),
        "PENDING" => tr("Pending").into(),
        "REVIEW_REQUIRED" => tr("Review required").into(),
        _ => state.replace('_', " ").to_lowercase(),
    }
}
fn failed_check(state: &str) -> bool {
    matches!(
        state.to_lowercase().as_str(),
        "failure" | "failed" | "error" | "timed_out" | "cancelled" | "action_required"
    )
}
fn review_event(comment: &model::Comment) -> bool {
    comment.kind == "review" && comment.body.trim().is_empty() && comment.replies.is_empty()
}
#[derive(Clone)]
pub(super) enum Activity {
    Comment(std::sync::Arc<model::Comment>),
    Commits(Vec<model::Commit>),
}
#[derive(Default)]
pub(super) struct SummaryRows {
    revision: u64,
    discussion: bool,
    keys: Vec<SharedString>,
}
/// Uniform estimated row height for the 3-line inbox item card (plus 2 px gap).
pub(super) const INBOX_ROW_HEIGHT: Pixels = px(78.);
#[derive(Default)]
pub(super) struct ListRows {
    generation: u64,
    scope: Option<index::VisibleScopeKey>,
    keys: Vec<String>,
}
fn timeline_event(name: &str, action: &str, time: &str) -> Div {
    div()
        .h(px(20.))
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(px(12.))
        .text_color(content(0.5))
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .text_color(content(1.))
                .child(if name.is_empty() {
                    "ghost".to_owned()
                } else {
                    name.to_owned()
                }),
        )
        .child(action.to_owned())
        .when(!time.is_empty(), |d| {
            d.child("·").child(relative_time(time))
        })
}
fn menu_row(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    checked: bool,
) -> Stateful<Div> {
    let id: SharedString = id.into();
    let label = label.into();
    div()
        .id(id)
        .role(Role::MenuItemCheckBox)
        .aria_label(label.clone())
        .h(px(28.))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(8.))
        .rounded(px(6.))
        .text_size(px(12.))
        .text_color(content(0.8))
        .cursor_pointer()
        .hover(|s| s.bg(content(0.06)))
        .child(
            div()
                .size(px(14.))
                .when(checked, |d| d.child(icon("check", 14.))),
        )
        .child(div().flex_1().min_w_0().truncate().child(label))
}
fn caption(text: impl Into<SharedString>) -> Div {
    div()
        .px(px(8.))
        .pt(px(10.))
        .pb(px(4.))
        .text_size(px(10.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(content(0.4))
        .child(text.into())
}
fn message(text: impl Into<SharedString>) -> Div {
    div()
        .p(px(12.))
        .text_size(px(12.))
        .line_height(px(19.))
        .text_color(content(0.5))
        .child(text.into())
}
fn error(text: impl Into<SharedString>) -> Div {
    message(text).text_color(rgb(0xf87171))
}
fn provider_mark(provider: &str) -> gpui::Svg {
    let (path, color) = match provider {
        "linear" => ("inbox-linear", content(0.8)),
        "jira" => ("inbox-jira", rgb(0x2684ff).into()),
        "gitlab" => ("inbox-gitlab", rgb(0xfc6d26).into()),
        "azuredevops" => ("inbox-azuredevops", content(0.8)),
        _ => ("inbox-github", content(0.8)),
    };
    icon(path, 14.).text_color(color)
}
fn status_color(item: &Item) -> Hsla {
    let light = is_light();
    match item.status() {
        "Merged" => rgb(if light { 0x7c3aed } else { 0xc4b5fd }).into(),
        "Closed" => rgb(if light { 0xb91c1c } else { 0xfca5a5 }).into(),
        "Draft" => content(0.7),
        _ => rgb(if light { 0x15803d } else { 0x4ade80 }).into(),
    }
}
fn status_icon(item: &Item) -> &'static str {
    if item.kind == "pr" {
        match item.status() {
            "Draft" => "git-pull-request-draft",
            "Merged" => "git-merge",
            "Closed" => "git-pull-request-closed",
            _ => "git-pull-request",
        }
    } else if item.status() == "Closed" {
        "check-circle"
    } else {
        "circle-dot"
    }
}
fn status_label(item: &Item) -> &'static str {
    match item.status() {
        "Open" => natsu_core::i18n::tr_ctx("inbox status", "Open"),
        status => tr(status),
    }
}
fn item_kind_label(item: &Item) -> &'static str {
    if item.kind == "pr" {
        if item.provider == "gitlab" {
            tr("Merge request")
        } else {
            tr("Pull request")
        }
    } else {
        tr("Issue")
    }
}
fn item_aria_label(item: &Item) -> String {
    let kind = item_kind_label(item);
    let status = status_label(item);
    let title = item.title.trim();
    if title.is_empty() {
        format!("{kind}, {status}")
    } else {
        format!("{title}, {kind}, {status}")
    }
}
fn list_row_meta(item: &Item, attention: &str) -> String {
    let kind = item_kind_label(item);
    let status = status_label(item);
    if attention.is_empty() {
        format!("{status} · {kind} · {}", item.reference())
    } else {
        format!("{status} · {kind} · {} · {attention}", item.reference())
    }
}
fn attention_label(reason: &str) -> String {
    let reason = reason.trim().to_lowercase();
    match reason.as_str() {
        "assigned" => tr("Assigned to you"),
        "mentioned" | "directly_addressed" => tr("Mentioned you"),
        "review_requested" => tr("Review requested"),
        "review_submitted" => tr("Review submitted"),
        "approval_required" => tr("Approval required"),
        "build_failed" => tr("Pipeline failed"),
        "unmergeable" => tr("Cannot be merged"),
        "merge_train_removed" => tr("Removed from merge train"),
        "member_access_requested" => tr("Access requested"),
        "marked" => tr("Added to your to-dos"),
        _ => {
            return reason
                .split('_')
                .filter(|word| !word.is_empty())
                .enumerate()
                .map(|(ix, word)| {
                    if ix == 0 {
                        let mut chars = word.chars();
                        chars
                            .next()
                            .map(|c| c.to_uppercase().to_string() + chars.as_str())
                            .unwrap_or_default()
                    } else {
                        word.to_string()
                    }
                })
                .collect::<Vec<_>>()
                .join(" ");
        }
    }
    .into()
}
fn toggle(list: &mut Vec<String>, key: String) {
    if list.contains(&key) {
        list.retain(|value| value != &key);
    } else {
        list.push(key);
    }
}
fn project_name(path: &std::path::Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn label_badge(label: &model::Label, compact: bool) -> Div {
    let color = u32::from_str_radix(label.color.trim().trim_start_matches('#'), 16)
        .ok()
        .filter(|_| label.color.trim().trim_start_matches('#').len() == 6);
    div()
        .max_w(px(if compact { 80. } else { 200. }))
        .rounded(px(3.))
        .px(px(6.))
        .py(px(1.))
        .flex()
        .items_center()
        .gap(px(4.))
        .bg(content(0.08))
        .text_size(px(if compact { 10. } else { 11. }))
        .text_color(content(0.5))
        .when_some(color, |d, color| {
            d.child(div().size(px(6.)).rounded_full().bg(rgb(color)))
        })
        .child(div().min_w_0().truncate().child(label.name.clone()))
}

#[derive(Clone, Copy)]
enum CommentStyle {
    Plain,
    Timeline,
    Reply,
}

impl Inbox {
    fn project_label(&self, path: &str) -> String {
        self.appearances.get(path).map_or_else(
            || project_name(std::path::Path::new(path)),
            |appearance| appearance.label(path),
        )
    }
    fn project_mark(&self, path: &str, side: f32) -> AnyElement {
        crate::project_settings::project_icon(
            &self.appearances.get(path).cloned().unwrap_or_default(),
            path,
            side,
        )
    }

    fn list_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let connected = model::PROVIDERS
            .into_iter()
            .filter(|provider| {
                self.snapshot
                    .connections
                    .get(*provider)
                    .is_some_and(|s| s.connected)
            })
            .collect::<Vec<_>>();
        let count = self.sync_list_scroll(cx);
        #[cfg(test)]
        self.rendered_list_rows.set(0);
        let sources = div()
            .h(px(36.))
            .px(px(8.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(1.))
            .border_b_1()
            .border_color(content(0.07))
            .children(connected.iter().map(|provider| {
                let source = provider.to_string();
                div()
                    .id(SharedString::from(format!("inbox-source-{provider}")))
                    .role(Role::Tab)
                    .aria_label(model::provider_label(provider))
                    .flex_1()
                    .min_w_0()
                    .h(px(24.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(6.))
                    .rounded(px(6.))
                    .text_size(px(12.))
                    .text_color(content(if self.state.source == *provider {
                        1.
                    } else {
                        0.5
                    }))
                    .when(self.state.source == *provider, |d| d.bg(content(0.1)))
                    .hover(|s| s.bg(content(0.05)))
                    .child(provider_mark(provider))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(model::provider_label(provider)),
                    )
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.change_source(source.clone(), cx)),
                    )
            }))
            .child(
                div()
                    .id("inbox-add-connection")
                    .role(Role::Button)
                    .aria_label(tr("Add connection"))
                    .relative()
                    .h(px(24.))
                    .flex_1()
                    .min_w_0()
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(6.))
                    .rounded(px(6.))
                    .text_size(px(12.))
                    .text_color(content(0.4))
                    .hover(|s| s.bg(content(0.05)))
                    .child(self.connection_anchor.probe())
                    .child(icon("plus", 14.))
                    .when(connected.len() < 2, |d| {
                        d.child(div().truncate().child(tr("Add connection")))
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.connections_open = !this.connections_open;
                        this.filters_open = false;
                        cx.notify();
                    })),
            );
        let tools = div()
            .h(px(36.))
            .px(px(8.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(1.))
            .border_b_1()
            .border_color(content(0.07))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(28.))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icon("search", 12.))
                    .child(self.search.clone()),
            )
            .child(
                icon_button("inbox-filter", tr("Filter inbox"), "filter")
                    .relative()
                    .child(self.filter_anchor.probe())
                    .when(self.filters_open || self.filters_active(), |d| {
                        d.bg(content(0.1))
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.filters_open = !this.filters_open;
                        this.connections_open = false;
                        cx.notify();
                    })),
            )
            .child(
                icon_button("inbox-read-all", tr("Mark all as read"), "check-2").on_click(
                    cx.listener(|this, _, _, cx| {
                        for item in &this.snapshot.items {
                            if item.provider == this.state.source {
                                this.state.seen.mark(item);
                            }
                        }
                        this.save();
                        cx.notify();
                    }),
                ),
            )
            .child(
                icon_button(
                    "inbox-refresh",
                    tr("Refresh"),
                    if self.loading { "loader" } else { "refresh-cw" },
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.snapshot_scope.clear();
                    this.refresh(cx);
                    this.load_detail(false, cx);
                })),
            )
            .when(!self.available_create_providers().is_empty(), |d| {
                d.child(
                    icon_button("inbox-new-issue", tr("New issue"), "plus")
                        .debug_selector(|| "inbox-new-issue".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_create_issue(cx);
                        })),
                )
            });
        let partial = self.has_more();
        let empty = if connected.is_empty() && !self.loading {
            tr("Add a connection to start using the Inbox.").into()
        } else if self.loading && self.snapshot.items.is_empty() {
            tr("Loading inbox…").into()
        } else if let Some(error) = self.snapshot.errors.get(&self.state.source) {
            error.clone()
        } else if self.projects.is_empty() && !model::is_tracker(&self.state.source) {
            tr("Open a project to fill the inbox").into()
        } else if partial {
            tr("No matches in loaded items").into()
        } else if self.filters_active() || !self.search.read(cx).content.is_empty() {
            tr("No items match these filters").into()
        } else if model::is_tracker(&self.state.source) {
            tr_fmt(
                "No {provider} issues",
                &[("provider", &model::provider_label(&self.state.source))],
            )
        } else {
            tr("No matching issues or pull requests").into()
        };
        let entity = cx.entity();
        div()
            .relative()
            .w(px(self.state.list_width.clamp(240., 420.)))
            .h_full()
            .flex_shrink_0()
            .border_r_1()
            .border_color(content(0.07))
            .flex()
            .flex_col()
            .child(sources)
            .when(!connected.is_empty(), |d| d.child(tools))
            .child(
                div()
                    .id("inbox-list-scroll")
                    .role(Role::ListBox)
                    .aria_label(tr("Inbox items"))
                    .min_h_0()
                    .flex_1()
                    .overflow_hidden()
                    .when(count == 0, |d| d.p(px(6.)).child(message(empty)))
                    .when(count > 0, |d| {
                        d.child(
                            list(self.list_scroll.clone(), move |ix, _, cx| {
                                entity.update(cx, |this, cx| this.list_row(ix, count, cx))
                            })
                            .size_full(),
                        )
                    }),
            )
            .when(partial, |d| {
                let label = if self.loading_more || self.loading {
                    tr("Loading more items…")
                } else if self.more_failed {
                    tr("Could not load more · Retry")
                } else {
                    tr("Partial results · Load more")
                };
                d.child(
                    action("inbox-load-more", label)
                        .flex_shrink_0()
                        .on_click(cx.listener(|this, _, _, cx| this.load_more(cx))),
                )
            })
            .child(
                div()
                    .id("inbox-list-resize")
                    .role(Role::Splitter)
                    .aria_label(tr("Resize inbox list"))
                    .absolute()
                    .right(px(-3.))
                    .top_0()
                    .bottom_0()
                    .w(px(6.))
                    .cursor(CursorStyle::ResizeLeftRight)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                            this.resize_start =
                                Some((f32::from(event.position.x), this.state.list_width));
                            cx.stop_propagation();
                        }),
                    ),
            )
            .into_any_element()
    }

    fn sync_list_scroll(&self, cx: &App) -> usize {
        self.ensure_visible_cache(cx);
        let cache = self.visible_cache.borrow();
        let count = cache.entries.len();
        let mut rows = self.list_rows.borrow_mut();
        if rows.generation == cache.generation {
            return count;
        }
        let keys: Vec<String> = cache
            .entries
            .iter()
            .filter_map(|entry| entry.resolve(&self.snapshot).map(Item::key))
            .collect();
        let scope = cache.scope().cloned();
        let scope_changed = rows.scope != scope;
        if scope_changed || rows.keys.is_empty() || keys.is_empty() {
            self.list_scroll
                .reset_with_uniform_height(keys.len(), INBOX_ROW_HEIGHT);
        } else {
            let prefix = rows
                .keys
                .iter()
                .zip(&keys)
                .take_while(|(old, new)| old == new)
                .count();
            let suffix = rows.keys[prefix..]
                .iter()
                .rev()
                .zip(keys[prefix..].iter().rev())
                .take_while(|(old, new)| old == new)
                .count();
            // `splice` moves the scroll position with the rows: at the top, new
            // items would land above the view, and an item that moves to the
            // front would jump the list there. Rows are uniform, so keeping the
            // index keeps the distance scrolled.
            let top = self.list_scroll.logical_scroll_top();
            self.list_scroll.splice(
                prefix..rows.keys.len() - suffix,
                keys.len() - prefix - suffix,
            );
            self.list_scroll.scroll_to(top);
        }
        rows.generation = cache.generation;
        rows.scope = scope;
        rows.keys = keys;
        count
    }

    fn list_row(&self, ix: usize, count: usize, cx: &mut Context<Self>) -> AnyElement {
        #[cfg(test)]
        self.rendered_list_rows
            .set(self.rendered_list_rows.get() + 1);
        let entry = self.visible_cache.borrow().entries.get(ix).copied();
        let Some(entry) = entry else {
            return div().into_any_element();
        };
        let Some(item) = entry.resolve(&self.snapshot) else {
            return div().into_any_element();
        };
        let key = item.key();
        let active = self.selected.as_ref() == Some(&key);
        let unread = !entry.is_github_history() && self.state.seen.unseen(item);
        let sessions = self.related_session_count(item);
        let tracker = model::is_tracker(&item.provider);
        let source = if tracker && !item.team_name.is_empty() {
            item.team_name.clone()
        } else if !item.repo.is_empty() {
            item.repo.clone()
        } else {
            self.project_label(&item.project_path)
        };
        let attention = attention_label(&item.attention_reason);
        div()
            .w_full()
            .px(px(6.))
            .when(ix == 0, |d| d.pt(px(6.)))
            .pb(px(if ix + 1 == count { 6. } else { 2. }))
            .child(
                div()
                    .id(SharedString::from(format!("inbox-item-{key}")))
                    .role(Role::Button)
                    .aria_label(item_aria_label(item))
                    .w_full()
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(content(0.))
                    .cursor_pointer()
                    .when(active, |d| d.bg(content(0.1)))
                    .when(!active, |d| d.hover(|s| s.bg(content(0.05))))
                    .child(
                        div()
                            .h(px(16.))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(11.))
                            .text_color(content(0.75))
                            .child(provider_mark(&item.provider))
                            .child(icon(status_icon(item), 12.).text_color(status_color(item)))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .child(list_row_meta(item, &attention)),
                            )
                            .when(sessions > 0, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(2.))
                                        .text_color(accent_color())
                                        .child(
                                            icon("message-multiple", 12.)
                                                .text_color(accent_color()),
                                        )
                                        .child(sessions.to_string()),
                                )
                            })
                            .child(
                                div()
                                    .text_color(content(0.45))
                                    .child(relative_time(&item.updated_at)),
                            )
                            .when(unread, |d| {
                                d.child(div().size(px(6.)).rounded_full().bg(accent_color()))
                            }),
                    )
                    .child(
                        div()
                            .mt(px(4.))
                            .h(px(18.))
                            .truncate()
                            .text_size(px(13.))
                            .line_height(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(content(1.))
                            .child(item.title.clone()),
                    )
                    .child(
                        div()
                            .mt(px(4.))
                            .h(px(16.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .text_size(px(11.))
                                    .text_color(content(0.45))
                                    .when(!tracker && !item.project_path.is_empty(), |d| {
                                        d.child(self.project_mark(&item.project_path, 12.))
                                    })
                                    .child(div().min_w_0().truncate().child(source)),
                            )
                            .children(
                                item.labels
                                    .iter()
                                    .take(2)
                                    .map(|label| label_badge(label, true)),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.select(key.clone(), cx))),
            )
            .into_any_element()
    }

    #[cfg(test)]
    fn related_sessions(&self, item: &Item) -> Vec<Session> {
        self.related_session_indices(item)
            .into_iter()
            .filter_map(|ix| self.sessions.get(ix).cloned())
            .collect()
    }

    fn detail_view(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(item) = self.item() else {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.))
                .child(icon("inbox", 24.).text_color(content(0.3)))
                .child(message(tr("Select an inbox item")).text_size(px(13.)))
                .into_any_element();
        };
        let is_pr = item.kind == "pr";
        let details = self.details.clone().unwrap_or_default();
        let assignees = item
            .assignees
            .iter()
            .filter(|person| {
                !person
                    .login
                    .trim()
                    .eq_ignore_ascii_case(details.author.trim())
            })
            .collect::<Vec<_>>();
        let base_ref = if details.base_ref_name.is_empty() {
            self.thread
                .as_ref()
                .map(|t| t.base_ref_name.as_str())
                .unwrap_or("")
        } else {
            &details.base_ref_name
        };
        let head_ref = if details.head_ref_name.is_empty() {
            self.thread
                .as_ref()
                .map(|t| t.head_ref_name.as_str())
                .unwrap_or("")
        } else {
            &details.head_ref_name
        };
        let related_sessions = self.related_session_indices(&item);
        let title = div()
            .w_full()
            .flex_shrink_0()
            .border_b_1()
            .border_color(content(0.07))
            .child(
                div()
                    .w_full()
                    .px(px(12.))
                    .pt(px(20.))
                    .pb(px(if is_pr { 0. } else { 20. }))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .id("inbox-detail-metadata")
                            .role(Role::Group)
                            .aria_label(item_aria_label(&item))
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(12.))
                            .text_color(content(0.75))
                            .child(provider_mark(&item.provider))
                            .child(item_kind_label(&item))
                            .child(item.reference())
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .flex_shrink_0()
                                    .text_color(status_color(&item))
                                    .child(
                                        icon(status_icon(&item), 14.)
                                            .text_color(status_color(&item)),
                                    )
                                    .child(status_label(&item)),
                            )
                            .when(!item.attention_reason.is_empty(), |d| {
                                d.child(
                                    div()
                                        .text_color(accent_color())
                                        .child(attention_label(&item.attention_reason)),
                                )
                            })
                            .child(div().min_w_0().truncate().child(
                                if item.team_name.is_empty() {
                                    item.repo.clone()
                                } else {
                                    item.team_name.clone()
                                },
                            )),
                    )
                    .child(
                        div()
                            .line_clamp(2)
                            .text_size(px(20.))
                            .line_height(px(25.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(content(1.))
                            .child(item.title.clone()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .overflow_hidden()
                            .text_size(px(12.))
                            .text_color(content(0.5))
                            .when(!details.author.is_empty(), |d| {
                                d.child(avatar::person(
                                    &item.provider,
                                    &details.author,
                                    &details.author_avatar_url,
                                    16.,
                                    window,
                                    cx,
                                ))
                            })
                            .when(!assignees.is_empty(), |d| {
                                d.child("·").children(assignees.iter().map(|person| {
                                    avatar::person(
                                        &item.provider,
                                        &person.login,
                                        &person.avatar_url,
                                        16.,
                                        window,
                                        cx,
                                    )
                                }))
                            })
                            .when(
                                item.assignees.is_empty()
                                    && matches!(
                                        item.provider.as_str(),
                                        "github" | "gitlab" | "azuredevops"
                                    ),
                                |d| d.child("·").child(tr("Unassigned")),
                            )
                            .when(!item.created_at.is_empty(), |d| {
                                d.child("·").child(tr_fmt(
                                    "Created {time}",
                                    &[("time", &relative_time(&item.created_at))],
                                ))
                            })
                            .when(!item.updated_at.is_empty(), |d| {
                                d.child("·").child(tr_fmt(
                                    "Updated {time}",
                                    &[("time", &relative_time(&item.updated_at))],
                                ))
                            })
                            .when(!base_ref.is_empty() && !head_ref.is_empty(), |d| {
                                let branch = head_ref.to_owned();
                                d.child("·").child(
                                    div()
                                        .min_w_0()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.))
                                        .child(icon("git-compare", 12.).text_color(content(0.5)))
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .child(format!("{base_ref} ← {head_ref}")),
                                        )
                                        .child(
                                            icon_button(
                                                "inbox-copy-branch",
                                                tr("Copy branch name"),
                                                "response-copy",
                                            )
                                            .size(px(18.))
                                            .on_click(
                                                move |_, _, cx| {
                                                    cx.write_to_clipboard(
                                                        ClipboardItem::new_string(branch.clone()),
                                                    )
                                                },
                                            ),
                                        ),
                                )
                            })
                            .when(!details.review_decision.is_empty(), |d| {
                                d.child("·").child(review_label(&details.review_decision))
                            }),
                    )
                    .when(Self::supports_inline_edit(&item), |d| {
                        d.child(self.inline_properties_bar(&item, cx))
                    })
                    .when_some(self.edit_error.clone(), |d, text| d.child(error(text)))
                    .when(!related_sessions.is_empty(), |d| {
                        d.child(
                            div()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .overflow_hidden()
                                .child(icon("message-multiple", 14.).text_color(content(0.45)))
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(content(0.45))
                                        .child(tr("Related threads")),
                                )
                                .children(related_sessions.iter().filter_map(|ix| {
                                    let session = self.sessions.get(*ix)?;
                                    let session_id = session.id;
                                    Some(
                                        action(
                                            format!("inbox-session-{session_id}"),
                                            session.title.clone(),
                                        )
                                        .h(px(24.))
                                        .bg(content(0.05))
                                        .max_w(px(256.))
                                        .truncate()
                                        .on_click(
                                            cx.listener(move |_, _, _, cx| {
                                                cx.emit(Event::OpenSession(session_id))
                                            }),
                                        ),
                                    )
                                })),
                        )
                    })
                    .child(
                        div()
                            .pt(px(2.))
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.))
                            .when(!is_pr, |d| {
                                d.child(
                                    icon_action_ink(
                                        "inbox-start-worktree",
                                        tr("Start in worktree"),
                                        "git-branch",
                                        background_base(),
                                    )
                                    .debug_selector(|| "inbox-start-worktree".to_string())
                                    .px(px(12.))
                                    .bg(content(1.))
                                    .text_color(background_base())
                                    .font_weight(FontWeight::MEDIUM)
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.open_worktree_dialog(cx);
                                        },
                                    )),
                                )
                                .child(
                                    action("inbox-send-agent", tr("Open in new session"))
                                        .px(px(10.))
                                        .border_1()
                                        .border_color(content(0.12))
                                        .when(self.detail_loading || self.details.is_none(), |d| {
                                            d.opacity(0.4)
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if !this.detail_loading && this.details.is_some() {
                                                this.start(cx);
                                            }
                                        })),
                                )
                            })
                            .when(!is_pr && item.project_path.is_empty(), |d| {
                                d.child(
                                    icon_action(
                                        "inbox-choose-project",
                                        &self.project_label(&self.start_project.to_string_lossy()),
                                        "folder",
                                    )
                                    .relative()
                                    .border_1()
                                    .border_color(content(0.1))
                                    .child(icon("chevron-down", 12.))
                                    .child(self.project_anchor.probe())
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.project_picker = !this.project_picker;
                                            cx.notify();
                                        },
                                    )),
                                )
                            })
                            .when(is_pr && item.provider == "github", |d| {
                                d.child(self.pr_actions(&item, cx))
                            })
                            .child(self.copy_link_button(&item, cx))
                            .child(
                                icon_action(
                                    "inbox-open-external",
                                    &if is_pr {
                                        tr_fmt(
                                            "Review on {provider}",
                                            &[("provider", &model::provider_label(&item.provider))],
                                        )
                                    } else {
                                        tr_fmt(
                                            "Open in {provider}",
                                            &[("provider", &model::provider_label(&item.provider))],
                                        )
                                    },
                                    "external-link",
                                )
                                .when(!super::is_http_url(&item.url), |d| d.opacity(0.4))
                                .on_click({
                                    let url = item.url.clone();
                                    move |_, _, cx| {
                                        if super::is_http_url(&url) {
                                            cx.open_url(url.trim());
                                        }
                                    }
                                }),
                            ),
                    )
                    .when(is_pr, |d| {
                        d.child(
                            div()
                                .id("inbox-pr-tabs")
                                .role(Role::TabList)
                                .aria_label(tr("Pull request details"))
                                .h(px(36.))
                                .flex()
                                .items_stretch()
                                .gap(px(16.))
                                .children(
                                    [
                                        (Tab::Summary, tr("Summary")),
                                        (Tab::Code, tr("Code")),
                                        (Tab::Checks, tr("Checks")),
                                    ]
                                    .into_iter()
                                    .filter(|(tab, _)| {
                                        *tab != Tab::Checks || item.provider == "github"
                                    })
                                    .map(|(tab, label)| {
                                        plain_action(format!("inbox-tab-{label}"), label)
                                            .role(Role::Tab)
                                            .h_full()
                                            .px_0()
                                            .rounded_none()
                                            .hover(|s| s.text_color(content(1.)))
                                            .when(self.tab == tab, |d| {
                                                d.border_b_2()
                                                    .border_color(content(1.))
                                                    .text_color(content(1.))
                                            })
                                            .when(tab == Tab::Checks, |d| {
                                                let failed = self
                                                    .checks
                                                    .as_ref()
                                                    .map(|checks| {
                                                        checks
                                                            .checks
                                                            .iter()
                                                            .filter(|check| {
                                                                failed_check(&check.state)
                                                            })
                                                            .count()
                                                    })
                                                    .unwrap_or(0);
                                                d.when(failed > 0, |d| {
                                                    d.child(
                                                        icon("circle-x", 13.)
                                                            .text_color(rgb(0xf87171)),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_color(rgb(0xf87171))
                                                            .child(failed.to_string()),
                                                    )
                                                })
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.set_tab(tab, cx)
                                            }))
                                    }),
                                ),
                        )
                    }),
            );
        let body = match self.tab {
            Tab::Summary => self.summary_view(&item, window, cx),
            Tab::Code => self.diff_view(),
            Tab::Checks => self.checks_view(cx),
        };
        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .child(title)
            .when_some(self.detail_error.clone(), |d, text| d.child(error(text)))
            .child(body)
            .into_any_element()
    }

    /// Copy link, which turns into a green tick reading "Copied link" for a
    /// moment once the address is on the clipboard.
    fn copy_link_button(&self, item: &Item, cx: &mut Context<Self>) -> AnyElement {
        let copied = self
            .copied_link
            .as_ref()
            .filter(|(url, _)| *url == item.url)
            .map(|(_, press)| *press);
        let url = item.url.clone();
        let on_click = cx.listener(move |this, _, _, cx| this.copy_link(url.clone(), cx));
        let button = match copied {
            Some(press) => icon_action_with(
                "inbox-copy-link",
                tr("Copied link"),
                action_icon("check", COPIED).with_animation(
                    ("inbox-copied-tick", press),
                    Animation::new(COPIED_POP).with_easing(|t| 1. - (1. - t).powi(3)),
                    |svg, t| svg.size(px(14. * (0.5 + 0.5 * t))).opacity(t),
                ),
                COPIED,
            )
            .text_color(content(1.)),
            None => icon_action("inbox-copy-link", tr("Copy link"), "response-copy")
                .when(item.url.is_empty(), |d| d.opacity(0.4)),
        };
        button.on_click(on_click).into_any_element()
    }
    fn pr_actions(&self, item: &Item, cx: &mut Context<Self>) -> AnyElement {
        let open = item.state.eq_ignore_ascii_case("open");
        let selected = self.merge_action.clone();
        let merge_label = match selected.as_str() {
            "squash" => tr("Squash and merge"),
            "rebase" => tr("Rebase and merge"),
            _ => tr("Merge pull request"),
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .when(open && !item.draft, |d| {
                d.child(
                    div()
                        .relative()
                        .h(px(28.))
                        .flex()
                        .items_stretch()
                        .rounded(px(6.))
                        .bg(content(1.))
                        .text_color(background_base())
                        .child(self.action_anchor.probe())
                        .child(
                            icon_action_ink(
                                "inbox-pr-merge",
                                merge_label,
                                "git-merge",
                                background_base(),
                            )
                            .px(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(background_base())
                            .when(self.acting, |d| d.opacity(0.4))
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if !this.acting {
                                        this.confirm_action = Some(selected.clone());
                                        this.action_error = None;
                                        this.action_notice = None;
                                        cx.notify();
                                    }
                                },
                            )),
                        )
                        .child(
                            div()
                                .id("inbox-merge-options")
                                .role(Role::Button)
                                .aria_label(tr("Merge options"))
                                .h_full()
                                .w(px(28.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .border_l_1()
                                .border_color(background_base().opacity(0.2))
                                .cursor_pointer()
                                .child(icon("chevron-down", 12.).text_color(background_base()))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if !this.acting {
                                        this.action_menu = !this.action_menu;
                                        cx.notify();
                                    }
                                })),
                        ),
                )
            })
            .children(
                [
                    (open && item.draft, "ready", tr("Ready for review")),
                    (open && !item.draft, "draft", tr("Convert to draft")),
                    (open, "close", tr("Close pull request")),
                    (
                        item.state.eq_ignore_ascii_case("closed"),
                        "reopen",
                        tr("Reopen pull request"),
                    ),
                ]
                .into_iter()
                .filter(|(show, _, _)| *show)
                .map(|(_, action_name, label)| {
                    let anchor_ix = match action_name {
                        "ready" => 0,
                        "draft" => 1,
                        "close" => 2,
                        _ => 3,
                    };
                    icon_action(
                        format!("inbox-pr-{action_name}"),
                        label,
                        match action_name {
                            "draft" => "git-pull-request-draft",
                            "close" => "git-pull-request-closed",
                            _ => "git-pull-request",
                        },
                    )
                    .relative()
                    .child(self.pr_action_anchors[anchor_ix].probe())
                    .border_1()
                    .border_color(content(0.15))
                    .px(px(12.))
                    .when(self.acting, |d| d.opacity(0.4))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.acting {
                            this.confirm_action = Some(action_name.into());
                            this.action_error = None;
                            this.action_notice = None;
                            cx.notify();
                        }
                    }))
                }),
            )
            .when_some(self.action_notice.clone(), |d, notice| {
                d.child(
                    div()
                        .text_size(px(11.))
                        .text_color(content(0.55))
                        .child(notice),
                )
            })
            .into_any_element()
    }

    fn comment_card(
        &self,
        item: &Item,
        comment: &model::Comment,
        style: CommentStyle,
        width: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let nested = matches!(style, CommentStyle::Reply);
        let timeline = matches!(style, CommentStyle::Timeline);
        let has_body = !comment.body.trim().is_empty();
        let has_replies = !nested && !comment.replies.is_empty();
        let author = if comment.author.is_empty() {
            "ghost"
        } else {
            &comment.author
        };
        let reply_id = if item.provider == "linear" {
            comment.id.clone()
        } else if item.provider == "github" {
            comment.thread_id.clone()
        } else {
            String::new()
        };
        let state = comment.state.trim().to_uppercase();
        let review_color = if state == "APPROVED" {
            rgb(0x4ade80).into()
        } else if state == "CHANGES_REQUESTED" {
            rgb(0xf87171).into()
        } else {
            content(0.5)
        };
        let document = self
            .comments
            .iter()
            .find(|(cached, _)| cached.id == comment.id)
            .map(|(_, document)| document.clone());
        let clamped = timeline
            && !self.expanded_comments.contains(&comment.id)
            && (comment.body.len() > 1200 || comment.body.lines().count() > 12);
        let expandable =
            timeline && (comment.body.len() > 1200 || comment.body.lines().count() > 12);
        let header = div()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .text_size(px(12.))
            .text_color(content(0.5))
            .when(!nested, |d| {
                d.px(px(12.))
                    .py(px(if timeline { 6. } else { 8. }))
                    .min_h(px(if timeline { 36. } else { 0. }))
            })
            .when(!nested && (has_body || has_replies), |d| {
                d.border_b_1().border_color(content(0.07))
            })
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(content(1.))
                    .child(if timeline {
                        div().child(author.to_string()).into_any_element()
                    } else {
                        avatar::person(
                            &item.provider,
                            author,
                            &comment.author_avatar_url,
                            20.,
                            window,
                            cx,
                        )
                    }),
            )
            .when(!state.is_empty(), |d| {
                d.child("·")
                    .child(div().text_color(review_color).child(review_label(&state)))
            })
            .when(!comment.path.is_empty(), |d| {
                d.child("·").child(div().min_w_0().truncate().child(format!(
                        "{}{}",
                        comment.path,
                        comment
                            .line
                            .map(|line| format!(":{line}"))
                            .unwrap_or_default()
                    )))
            })
            .when(comment.resolved, |d| {
                d.child("·")
                    .child(div().text_color(rgb(0x4ade80)).child(tr("Resolved")))
            })
            .when(!comment.created_at.is_empty(), |d| {
                d.child("·").child(
                    action(
                        format!("inbox-comment-time-{}", comment.id),
                        relative_time(&comment.created_at),
                    )
                    .h_auto()
                    .px_0()
                    .text_color(content(0.5))
                    .on_click({
                        let url = comment.url.clone();
                        move |_, _, cx| {
                            if super::is_http_url(&url) {
                                cx.open_url(url.trim());
                            }
                        }
                    }),
                )
            })
            .when(!reply_id.is_empty(), |d| {
                let name = author.to_string();
                d.child("·").child(
                    action(format!("inbox-reply-{}", comment.id), tr("Reply"))
                        .h_auto()
                        .px_0()
                        .text_color(content(0.5))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.reply = Some((reply_id.clone(), name.clone()));
                            this.summary_scroll.scroll_to_end();
                            window.focus(&this.comment.focus_handle(cx), cx);
                            cx.notify();
                        })),
                )
            });
        div()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .when(!nested, |d| {
                d.rounded(px(6.))
                    .border_1()
                    .border_color(content(0.1))
                    .bg(content(0.05))
                    .overflow_hidden()
            })
            .child(header)
            .when(has_body, |d| {
                d.child(
                    div()
                        .when(nested, |d| d.mt(px(8.)))
                        .when(!nested, |d| d.px(px(12.)).py(px(10.)))
                        .child(
                            div()
                                .id(format!("inbox-comment-body-{}", comment.id))
                                .w_full()
                                .when(clamped, |d| d.max_h(px(180.)).overflow_hidden())
                                .when_some(document, |d, document| {
                                    d.child(document::DocumentElement::new(
                                        document,
                                        if nested {
                                            width
                                        } else {
                                            (width - px(26.)).max(px(1.))
                                        },
                                        clamped.then_some(px(180.)),
                                    ))
                                }),
                        )
                        .when(expandable, |d| {
                            let id = comment.id.clone();
                            d.child(
                                action(
                                    format!("inbox-expand-comment-{}", comment.id),
                                    if clamped {
                                        tr("Show more")
                                    } else {
                                        tr("Show less")
                                    },
                                )
                                .mt(px(6.))
                                .h_auto()
                                .px_0()
                                .text_color(content(0.5))
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if !this.expanded_comments.remove(&id) {
                                            this.expanded_comments.insert(id.clone());
                                        }
                                        this.summary_scroll.remeasure();
                                        cx.notify();
                                    },
                                )),
                            )
                        }),
                )
            })
            .when(has_replies, |d| {
                d.child(
                    div()
                        .border_t_1()
                        .border_color(content(0.07))
                        .px(px(12.))
                        .children(comment.replies.iter().enumerate().map(|(ix, reply)| {
                            div()
                                .py(px(10.))
                                .when(ix > 0, |d| d.border_t_1().border_color(content(0.07)))
                                .child(self.comment_card(
                                    item,
                                    reply,
                                    CommentStyle::Reply,
                                    (width - px(26.)).max(px(1.)),
                                    window,
                                    cx,
                                ))
                        })),
                )
            })
            .into_any_element()
    }

    fn timeline_rail(&self, node: AnyElement, first: bool, last: bool, card: bool) -> Div {
        div()
            .w(px(20.))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .w(px(1.))
                    .h(px(if card { 8. } else { 0. }))
                    .flex_shrink_0()
                    .when(!first, |d| d.bg(content(0.1))),
            )
            .child(
                div()
                    .size(px(20.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(node),
            )
            .when(!last, |d| {
                d.child(div().w(px(1.)).flex_1().bg(content(0.1)))
            })
    }

    pub(super) fn rebuild_activity(&mut self) {
        self.activity.clear();
        self.activity_revision += 1;
        let Some(thread) = &self.thread else {
            return;
        };
        let timeline = self
            .item()
            .is_some_and(|item| item.kind == "pr" && item.provider == "github");
        if timeline {
            let mut entries = thread
                .comments
                .iter()
                .map(|comment| {
                    (
                        model::timestamp_ms(&comment.created_at),
                        Activity::Comment(std::sync::Arc::new(comment.clone())),
                    )
                })
                .chain(thread.commits.iter().map(|commit| {
                    (
                        model::timestamp_ms(&commit.committed_date),
                        Activity::Commits(vec![commit.clone()]),
                    )
                }))
                .collect::<Vec<_>>();
            entries.sort_by_key(|(at, _)| *at);
            let mut groups: Vec<Activity> = Vec::new();
            for (_, entry) in entries {
                match entry {
                    Activity::Commits(mut commits) => {
                        if let Some(Activity::Commits(previous)) = groups.last_mut()
                            && previous
                                .last()
                                .is_some_and(|c| c.author == commits[0].author)
                        {
                            previous.append(&mut commits);
                            continue;
                        }
                        groups.push(Activity::Commits(commits));
                    }
                    entry => groups.push(entry),
                }
            }
            self.activity = groups;
        } else {
            self.activity = thread
                .comments
                .iter()
                .cloned()
                .map(std::sync::Arc::new)
                .map(Activity::Comment)
                .collect();
        }
        self.summary_scroll.remeasure();
    }

    fn discussion_row(
        &self,
        item: &Item,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entry = self.activity[ix].clone();
        let timeline = item.kind == "pr" && item.provider == "github";
        let width = self.summary_body_width();
        if !timeline {
            let Activity::Comment(comment) = entry else {
                unreachable!()
            };
            return div()
                .pb(px(if ix + 1 == self.activity.len() {
                    0.
                } else {
                    8.
                }))
                .child(self.comment_card(item, &comment, CommentStyle::Plain, width, window, cx))
                .into_any_element();
        }
        let first = ix == 0;
        let last = ix + 1 == self.activity.len();
        let mut activity = Vec::new();
        match entry {
            Activity::Comment(comment) => {
                let event = review_event(&comment);
                let state = comment.state.to_uppercase();
                let color = if state == "APPROVED" {
                    rgb(0x4ade80).into()
                } else if state == "CHANGES_REQUESTED" {
                    rgb(0xf87171).into()
                } else {
                    content(0.45)
                };
                let node = if event {
                    icon(
                        if state == "APPROVED" {
                            "check-circle"
                        } else if state == "CHANGES_REQUESTED" {
                            "circle-x"
                        } else {
                            "message-multiple"
                        },
                        16.,
                    )
                    .text_color(color)
                    .into_any_element()
                } else {
                    avatar::image(
                        &item.provider,
                        &comment.author,
                        &comment.author_avatar_url,
                        20.,
                        window,
                        cx,
                    )
                };
                let body = if event {
                    let verb = match state.as_str() {
                        "APPROVED" => tr("approved"),
                        "CHANGES_REQUESTED" => tr("requested changes"),
                        "DISMISSED" => tr("had a review dismissed"),
                        _ => tr("reviewed"),
                    };
                    timeline_event(&comment.author, verb, &comment.created_at).into_any_element()
                } else {
                    self.comment_card(
                        item,
                        &comment,
                        CommentStyle::Timeline,
                        (width - px(32.)).max(px(1.)),
                        window,
                        cx,
                    )
                };
                activity.push(
                    div()
                        .min_w_0()
                        .flex()
                        .gap(px(12.))
                        .child(self.timeline_rail(node, first, last, !event))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .when(!last, |d| d.pb(px(12.)))
                                .child(body),
                        )
                        .into_any_element(),
                );
            }
            Activity::Commits(commits) => {
                let author = commits[0].author.clone();
                let time = commits
                    .last()
                    .map(|commit| commit.committed_date.clone())
                    .unwrap_or_default();
                let node = avatar::image(&item.provider, &author, "", 20., window, cx);
                activity.push(
                    div()
                        .min_w_0()
                        .flex()
                        .gap(px(12.))
                        .child(self.timeline_rail(node, first, false, false))
                        .child(div().min_w_0().flex_1().pb(px(12.)).child(timeline_event(
                            &author,
                            &if commits.len() == 1 {
                                tr("added a commit").to_string()
                            } else {
                                tr_fmt("added {count} commits", &[("count", &commits.len())])
                            },
                            &time,
                        )))
                        .into_any_element(),
                );
                let commit_count = commits.len();
                for (commit_ix, commit) in commits.into_iter().enumerate() {
                    let final_commit = last && commit_ix + 1 == commit_count;
                    let url = commit.url.clone();
                    activity.push(
                        div()
                            .min_w_0()
                            .flex()
                            .gap(px(12.))
                            .child(
                                div()
                                    .w(px(20.))
                                    .flex_shrink_0()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .child(div().h(px(6.)).w(px(1.)).bg(content(0.1)))
                                    .child(
                                        div()
                                            .size(px(8.))
                                            .rounded_full()
                                            .border_1()
                                            .border_color(content(0.35)),
                                    )
                                    .when(!final_commit, |d| {
                                        d.child(div().w(px(1.)).flex_1().bg(content(0.1)))
                                    }),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .when(!final_commit, |d| d.pb(px(12.)))
                                    .child(
                                        div()
                                            .id(format!("inbox-commit-{}", commit.oid))
                                            .role(Role::Button)
                                            .aria_label(tr("Open commit"))
                                            .h(px(20.))
                                            .flex()
                                            .items_center()
                                            .gap(px(12.))
                                            .text_size(px(12.))
                                            .cursor_pointer()
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .truncate()
                                                    .text_color(content(0.7))
                                                    .child(commit.message_headline),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(11.))
                                                    .font_family("monospace")
                                                    .text_color(content(0.35))
                                                    .child(
                                                        commit
                                                            .oid
                                                            .chars()
                                                            .take(7)
                                                            .collect::<String>(),
                                                    ),
                                            )
                                            .on_click(move |_, _, cx| {
                                                if super::is_http_url(&url) {
                                                    cx.open_url(url.trim());
                                                }
                                            }),
                                    ),
                            )
                            .into_any_element(),
                    );
                }
            }
        }
        div()
            .min_w_0()
            .flex()
            .flex_col()
            .children(activity)
            .into_any_element()
    }

    fn discussion_heading(
        &self,
        item: &Item,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let thread = self.thread.as_ref()?;
        if thread.comments.is_empty() && thread.commits.is_empty() && !thread.truncated {
            return None;
        }
        let timeline = item.kind == "pr" && item.provider == "github";
        let count = thread
            .comments
            .iter()
            .filter(|comment| !(timeline && review_event(comment)))
            .map(|comment| 1 + comment.replies.len())
            .sum::<usize>();
        Some(
            div()
                .w_full()
                .flex_shrink_0()
                .border_t_1()
                .border_color(content(0.07))
                .pt(px(20.))
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(12.))
                        .text_color(content(0.5))
                        .child(div().text_color(content(0.7)).child(if timeline {
                            tr("Activity").into()
                        } else {
                            if count == 1 {
                                tr_fmt("{count} comment", &[("count", &count)])
                            } else {
                                tr_fmt("{count} comments", &[("count", &count)])
                            }
                        }))
                        .when(timeline, |d| {
                            let comments = if count == 1 {
                                tr_fmt("{count} comment", &[("count", &count)])
                            } else {
                                tr_fmt("{count} comments", &[("count", &count)])
                            };
                            let commits = if thread.commits.is_empty() {
                                String::new()
                            } else if thread.commits.len() == 1 {
                                tr_fmt(" · {count} commit", &[("count", &thread.commits.len())])
                            } else {
                                tr_fmt(" · {count} commits", &[("count", &thread.commits.len())])
                            };
                            d.child(format!("{comments}{commits}"))
                        })
                        .when(thread.truncated, |d| {
                            d.child(tr_fmt(
                                "Latest comments · more on {provider}",
                                &[("provider", &model::provider_label(&item.provider))],
                            ))
                        }),
                )
                .when_some(self.thread_error.clone(), |d, text| d.child(error(text)))
                .into_any_element(),
        )
    }

    fn summary_body_width(&self) -> Pixels {
        (self.summary_width.get().min(px(1024.)) - px(24.)).max(px(1.))
    }

    fn summary_view(&self, item: &Item, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let discussion = self.thread.as_ref().is_some_and(|thread| {
            !thread.comments.is_empty() || !thread.commits.is_empty() || thread.truncated
        });
        let count = 2 + if discussion {
            1 + self.activity.len()
        } else {
            0
        };
        let mut rows = self.summary_rows.borrow_mut();
        if rows.keys.is_empty()
            || rows.revision != self.activity_revision
            || rows.discussion != discussion
        {
            let mut keys: Vec<SharedString> = vec!["intro".into()];
            if discussion {
                keys.push("activity".into());
                keys.extend(self.activity.iter().map(|activity| match activity {
                    Activity::Comment(comment) => format!("comment:{}", comment.id).into(),
                    Activity::Commits(commits) => format!("push:{}", commits[0].oid).into(),
                }));
            }
            keys.push("composer".into());
            // Retain unchanged prefix/suffix rows so refreshes preserve the
            // reader's item and pixel offset, including a focused composer.
            let prefix = rows
                .keys
                .iter()
                .zip(&keys)
                .take_while(|(old, new)| old == new)
                .count();
            let suffix = rows.keys[prefix..]
                .iter()
                .rev()
                .zip(keys[prefix..].iter().rev())
                .take_while(|(old, new)| old == new)
                .count();
            self.summary_scroll.splice_focusable(
                prefix..rows.keys.len() - suffix,
                (prefix..keys.len() - suffix)
                    .map(|ix| (ix + 1 == count).then(|| self.comment.focus_handle(cx))),
            );
            *rows = SummaryRows {
                revision: self.activity_revision,
                discussion,
                keys,
            };
        }
        drop(rows);
        let width = self.summary_width.clone();
        let entity = cx.entity();
        let item = item.clone();
        div()
            .id(format!("inbox-summary-{}", item.key()))
            .relative()
            .min_h_0()
            .min_w_0()
            .flex_1()
            .child(
                canvas(
                    move |bounds, _, _| {
                        width.set(bounds.size.width);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                list(self.summary_scroll.clone(), move |ix, window, cx| {
                    entity.update(cx, |this, cx| {
                        this.summary_row(&item, ix, count, discussion, window, cx)
                    })
                })
                .size_full(),
            )
            .into_any_element()
    }

    fn summary_row(
        &self,
        item: &Item,
        ix: usize,
        count: usize,
        discussion: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let can_post = !self.posting && !self.comment.read(cx).content.trim().is_empty();
        let body =
            if ix == 0 {
                div()
                    .pt(px(20.))
                    .pb(px(20.))
                    .flex()
                    .flex_col()
                    .gap(px(20.))
                    .when(!item.labels.is_empty(), |d| {
                        d.child(
                            div().flex().flex_wrap().gap(px(4.)).children(
                                item.labels.iter().map(|label| label_badge(label, false)),
                            ),
                        )
                    })
                    .when(self.detail_loading && self.details.is_none(), |d| {
                        d.child(message(tr("Loading description…")))
                    })
                    .when(
                        self.details
                            .as_ref()
                            .is_some_and(|d| d.body.trim().is_empty()),
                        |d| {
                            d.child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(content(0.45))
                                    .child(tr("No description")),
                            )
                        },
                    )
                    .when_some(self.document.clone(), |d, document| {
                        d.child(div().w_full().flex_shrink_0().child(
                            document::DocumentElement::new(
                                document,
                                self.summary_body_width(),
                                None,
                            ),
                        ))
                    })
                    .when(self.thread.is_none(), |d| {
                        d.when_some(self.thread_error.clone(), |d, text| d.child(error(text)))
                    })
                    .into_any_element()
            } else if ix + 1 == count {
                div()
                    .pb(px(20.))
                    .child(
                        div()
                            .w_full()
                            .flex_shrink_0()
                            .border_t_1()
                            .border_color(content(0.07))
                            .pt(px(20.))
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .when_some(self.reply.clone(), |d, (_, author)| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .text_size(px(12.))
                                        .text_color(content(0.5))
                                        .child(div().min_w_0().truncate().child(tr_fmt(
                                            "Replying to {author}",
                                            &[("author", &author)],
                                        )))
                                        .child(
                                            icon_button(
                                                "inbox-cancel-reply",
                                                tr("Cancel reply"),
                                                "close",
                                            )
                                            .size(px(20.))
                                            .on_click(
                                                cx.listener(|this, _, _, cx| {
                                                    this.reply = None;
                                                    this.post_error = None;
                                                    cx.notify();
                                                }),
                                            ),
                                        ),
                                )
                            })
                            .child(
                                div()
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(content(0.1))
                                    .bg(content(0.05))
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .px(px(12.))
                                            .py(px(8.))
                                            .when(self.posting, |d| d.opacity(0.4))
                                            .child(self.comment.clone()),
                                    )
                                    .child(
                                        div().px(px(8.)).pb(px(8.)).flex().justify_end().child(
                                            action(
                                                "inbox-post-comment",
                                                if self.posting {
                                                    tr("Posting...")
                                                } else if self.reply.is_some() {
                                                    tr("Reply")
                                                } else {
                                                    tr("Comment")
                                                },
                                            )
                                            .px(px(12.))
                                            .bg(content(1.))
                                            .text_color(background_base())
                                            .when(!can_post, |d| d.opacity(0.4))
                                            .on_click(
                                                cx.listener(|this, _, _, cx| this.post_comment(cx)),
                                            ),
                                        ),
                                    ),
                            )
                            .when_some(self.post_error.clone(), |d, text| d.child(error(text))),
                    )
                    .into_any_element()
            } else if discussion && ix == 1 {
                div()
                    .pb(px(if self.activity.is_empty() { 20. } else { 12. }))
                    .children(self.discussion_heading(item, window, cx))
                    .into_any_element()
            } else {
                div()
                    .pb(px(if ix + 2 == count { 20. } else { 0. }))
                    .child(self.discussion_row(item, ix - 2, window, cx))
                    .into_any_element()
            };
        div()
            .id(("inbox-summary-row", ix))
            .w_full()
            .px(px(12.))
            .child(body)
            .into_any_element()
    }

    fn diff_view(&self) -> AnyElement {
        div()
            .min_h_0()
            .flex_1()
            .flex()
            .flex_col()
            .when(self.extra_loading, |d| {
                d.child(message(tr("Loading changes…")))
            })
            .when_some(self.extra_error.clone(), |d, text| d.child(error(text)))
            .when(self.diff.is_some(), |d| {
                d.child(div().flex_1().min_h_0().child(self.diff_view.clone()))
            })
            .when(self.diff.as_ref().is_some_and(|diff| diff.truncated), |d| {
                d.child(message(tr(
                    "This diff is truncated. Open the pull request to see all changes.",
                )))
            })
            .into_any_element()
    }

    fn checks_view(&self, cx: &mut Context<Self>) -> AnyElement {
        div().id("inbox-checks-scroll").min_h_0().flex_1().overflow_y_scroll().px(px(12.)).py(px(20.))
            .when(self.extra_loading, |d| d.child(message(tr("Loading checks…"))))
            .when_some(self.extra_error.clone(), |d, text| d.child(error(text)))
            .when_some(self.checks.clone(), |d, checks| {
                let failed = checks.checks.iter().filter(|c| matches!(c.state.to_lowercase().as_str(), "failure" | "failed" | "error" | "timed_out" | "cancelled" | "action_required")).cloned().collect::<Vec<_>>();
                d.when(checks.checks.is_empty(), |d| d.child(message(tr("No checks reported"))))
                    .when(!failed.is_empty(), |d| d.child(div().mb(px(12.)).flex().items_center().gap(px(8.))
                        .child(div().flex_1().text_size(px(12.)).text_color(content(0.7)).child(tr_fmt("{count} failing checks", &[("count", &failed.len())])))
                        .child(action("inbox-fix-checks", tr("Fix with agent")).bg(content(0.1)).on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(mut item) = this.item() {
                                if item.project_path.is_empty() { item.project_path = this.start_project.to_string_lossy().into_owned(); }
                                let evidence = failed.iter().map(|check| format!("{}: {} {}", check.name, check.state, check.url.as_deref().unwrap_or(""))).collect::<Vec<_>>().join("\n");
                                let prompt = format!("Investigate and repair the failing CI checks for {} {}: {}\n{}\n\n{}\n\nRead the check logs, reproduce the failures, implement the fix, and run relevant checks.", item.repo, item.reference(), item.title, item.url, evidence);
                                cx.emit(Event::StartSession(Box::new(StartSessionRequest {
                                    item,
                                    prompt,
                                    send_prompt: true,
                                    worktree: None,
                                })));
                            }
                        })))))
                    .children(checks.checks.iter().enumerate().map(|(ix, check)| {
                        let state = check.state.to_lowercase();
                        let color: Hsla = if matches!(state.as_str(), "success" | "neutral" | "skipped") { rgb(0x4ade80).into() }
                            else if matches!(state.as_str(), "failure" | "failed" | "error" | "timed_out" | "cancelled" | "action_required") { rgb(0xf87171).into() }
                            else { rgb(0xfbbf24).into() };
                        let url = check.url.clone().filter(|url| super::is_http_url(url));
                        div().id(("inbox-check", ix)).py(px(12.)).border_b_1().border_color(content(0.07)).flex().items_center().gap(px(10.))
                            .child(icon(if state == "success" { "check-circle" } else { "circle-dot" }, 15.).text_color(color))
                            .child(div().flex_1().min_w_0().child(div().text_size(px(12.)).text_color(content(0.85)).child(check.name.clone()))
                                .child(div().text_size(px(11.)).text_color(content(0.4)).child(check.workflow.clone())))
                            .child(div().text_size(px(11.)).text_color(color).child(check.state.replace('_', " ").to_lowercase()))
                            .when_some(url, |d, url| d.child(action(format!("inbox-check-link-{ix}"), tr("Details ↗")).on_click(move |_, _, cx| cx.open_url(url.trim()))))
                    }))
            }).into_any_element()
    }

    fn filters_active(&self) -> bool {
        let f = &self.state.filters;
        f.assigned_to_me
            || !f.hidden_projects.is_empty()
            || !f.hidden_linear_projects.is_empty()
            || !f.hidden_kinds.is_empty()
            || f.time != "all"
            || f.status.open
            || f.status.draft
            || f.status.closed
            || f.status.merged
            || (self.state.source == "linear" && !self.state.hidden_linear_teams.is_empty())
            || (self.state.source == "jira" && !self.state.hidden_jira_projects.is_empty())
    }
    fn filters_changed(&mut self, refetch: bool, cx: &mut Context<Self>) {
        self.save();
        if let Some(key) = self.first_visible_key(cx) {
            self.select(key, cx);
        } else {
            self.selected = None;
        }
        if refetch {
            self.refresh(cx);
        }
        cx.notify();
    }
    fn filters_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.entity().downgrade();
        let f = &self.state.filters;
        let tracker = model::is_tracker(&self.state.source);
        let mut rows = vec![
            caption(tr("FILTER INBOX")).into_any_element(),
            menu_row(
                "inbox-assigned",
                if matches!(self.state.source.as_str(), "gitlab" | "azuredevops") {
                    tr("Needs my attention")
                } else {
                    tr("Assigned to me")
                },
                f.assigned_to_me,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.state.filters.assigned_to_me = !this.state.filters.assigned_to_me;
                this.filters_changed(true, cx);
            }))
            .into_any_element(),
            caption(tr("UPDATED")).into_any_element(),
        ];
        for (time, label) in [
            ("all", tr("Any time")),
            ("today", tr("Today")),
            ("7d", tr("Last 7 days")),
            ("30d", tr("Last 30 days")),
        ] {
            rows.push(
                menu_row(format!("inbox-time-{time}"), label, f.time == time)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.filters.time = time.into();
                        this.filters_changed(false, cx);
                    }))
                    .into_any_element(),
            );
        }
        rows.push(caption(tr("STATUS")).into_any_element());
        for status in ["Open", "Draft", "Closed", "Merged"]
            .into_iter()
            .filter(|s| !tracker || matches!(*s, "Open" | "Closed"))
        {
            let checked = match status {
                "Open" => f.status.open,
                "Draft" => f.status.draft,
                "Closed" => f.status.closed,
                _ => f.status.merged,
            };
            rows.push(
                menu_row(format!("inbox-status-{status}"), tr(status), checked)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let s = &mut this.state.filters.status;
                        match status {
                            "Open" => s.open = !s.open,
                            "Draft" => s.draft = !s.draft,
                            "Closed" => s.closed = !s.closed,
                            _ => s.merged = !s.merged,
                        }
                        this.filters_changed(true, cx);
                    }))
                    .into_any_element(),
            );
        }
        if !tracker {
            rows.push(caption(tr("TYPE")).into_any_element());
            for (kind, label) in [
                ("issue", tr("Issues")),
                (
                    "pr",
                    if self.state.source == "gitlab" {
                        tr("Merge requests")
                    } else {
                        tr("Pull requests")
                    },
                ),
            ] {
                rows.push(
                    menu_row(
                        format!("inbox-kind-{kind}"),
                        label,
                        !f.hidden_kinds.iter().any(|k| k == kind),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        toggle(&mut this.state.filters.hidden_kinds, kind.into());
                        this.filters_changed(false, cx);
                    }))
                    .into_any_element(),
                );
            }
            rows.push(caption(tr("PROJECTS")).into_any_element());
            for (ix, project) in self.projects.iter().enumerate() {
                let key = project.to_string_lossy().into_owned();
                rows.push(
                    menu_row(
                        format!("inbox-project-filter-{ix}"),
                        self.project_label(&key),
                        !f.hidden_projects.contains(&key),
                    )
                    .child(self.project_mark(&key, 12.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        toggle(&mut this.state.filters.hidden_projects, key.clone());
                        this.filters_changed(false, cx);
                    }))
                    .into_any_element(),
                );
            }
        }
        let provider_options = if self.state.source == "linear" {
            &self.snapshot.linear_teams
        } else {
            &self.snapshot.jira_projects
        };
        if tracker && !provider_options.is_empty() {
            rows.push(
                caption(if self.state.source == "linear" {
                    tr("TEAMS")
                } else {
                    tr("PROJECTS")
                })
                .into_any_element(),
            );
            for (ix, option) in provider_options.iter().enumerate() {
                let id = option.id.clone();
                let hidden = if self.state.source == "linear" {
                    &self.state.hidden_linear_teams
                } else {
                    &self.state.hidden_jira_projects
                };
                rows.push(
                    menu_row(
                        format!("inbox-tracker-filter-{ix}"),
                        option.name.clone(),
                        !hidden.contains(&id),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.state.source == "linear" {
                            toggle(&mut this.state.hidden_linear_teams, id.clone());
                        } else {
                            toggle(&mut this.state.hidden_jira_projects, id.clone());
                        }
                        this.filters_changed(true, cx);
                    }))
                    .into_any_element(),
                );
            }
        }
        if self.state.source == "linear" {
            let mut projects = std::collections::BTreeMap::new();
            for item in self
                .snapshot
                .items
                .iter()
                .filter(|i| i.provider == "linear")
            {
                projects
                    .entry(if item.project_id.is_empty() {
                        "~none".into()
                    } else {
                        item.project_id.clone()
                    })
                    .or_insert_with(|| {
                        if item.project_name.is_empty() {
                            tr("No project").into()
                        } else {
                            item.project_name.clone()
                        }
                    });
            }
            rows.push(caption(tr("LINEAR PROJECTS")).into_any_element());
            for (ix, (id, name)) in projects.into_iter().enumerate() {
                rows.push(
                    menu_row(
                        format!("inbox-linear-project-{ix}"),
                        name,
                        !f.hidden_linear_projects.contains(&id),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        toggle(&mut this.state.filters.hidden_linear_projects, id.clone());
                        this.filters_changed(false, cx);
                    }))
                    .into_any_element(),
                );
            }
        }
        rows.push(
            action("inbox-clear-filters", tr("Clear filters"))
                .w_full()
                .justify_start()
                .mt(px(8.))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.filters = model::Filters::default();
                    this.state.hidden_linear_teams.clear();
                    this.state.hidden_jira_projects.clear();
                    this.filters_changed(true, cx);
                }))
                .into_any_element(),
        );
        popover(
            "inbox-filter-menu",
            Anchor::Slot(self.filter_anchor.clone()),
        )
        .align(Align::End)
        .width(252.)
        .max_height(620.)
        .padding(4.)
        .on_dismiss(move |_, cx| {
            let _ = weak.update(cx, |this, cx| {
                this.filters_open = false;
                cx.notify();
            });
        })
        .child(
            div()
                .id("inbox-filter-scroll")
                .overflow_y_scroll()
                .children(rows),
        )
        .into_any_element()
    }

    fn connection_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.entity().downgrade();
        popover(
            "inbox-connections-menu",
            Anchor::Slot(self.connection_anchor.clone()),
        )
        .width(272.)
        .padding(4.)
        .on_dismiss(move |_, cx| {
            let _ = weak.update(cx, |this, cx| {
                this.connections_open = false;
                cx.notify();
            });
        })
        .child(caption(tr("CONNECTIONS")))
        .children(model::PROVIDERS.into_iter().map(|provider| {
            let connected = self
                .snapshot
                .connections
                .get(provider)
                .is_some_and(|s| s.connected);
            let label = if connected {
                tr_fmt(
                    "Manage {provider}",
                    &[("provider", &model::provider_label(provider))],
                )
            } else {
                tr_fmt(
                    "Connect {provider}",
                    &[("provider", &model::provider_label(provider))],
                )
            };
            div()
                .id(SharedString::from(format!("inbox-connect-{provider}")))
                .role(Role::Button)
                .aria_label(label.clone())
                .w_full()
                .h(px(28.))
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(6.))
                .text_size(px(12.))
                .text_color(content(0.7))
                .cursor_pointer()
                .hover(|s| s.bg(content(0.07)).text_color(content(1.)))
                .child(provider_mark(provider))
                .child(label)
                .on_click(
                    cx.listener(move |this, _, _, cx| this.open_connection(provider.into(), cx)),
                )
        }))
        .into_any_element()
    }

    fn connection_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let provider = self.connect_provider.clone().unwrap_or_default();
        let connected = self
            .snapshot
            .connections
            .get(&provider)
            .is_some_and(|s| s.connected);
        let title = if connected {
            tr_fmt(
                "Manage {provider}",
                &[("provider", &model::provider_label(&provider))],
            )
        } else {
            tr_fmt(
                "Connect {provider}",
                &[("provider", &model::provider_label(&provider))],
            )
        };
        let hint = match provider.as_str() {
            "github" => tr(
                "Install GitHub CLI, then run gh auth login in a terminal. Check again when signed in.",
            ),
            "linear" => tr("Create a personal API key in Linear → Settings → Security & Access."),
            "jira" => {
                tr("Connect your Jira Cloud site with your Atlassian email and an API token.")
            }
            "gitlab" => tr(
                "Connect GitLab.com or your GitLab instance with a personal access token with API access.",
            ),
            _ => tr(
                "Connect your ADO organization using a personal access token with Boards and Repos read & write access.",
            ),
        };
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .child(crate::modal::scrim("inbox-connect-scrim"))
            .child(crate::modal::enter(
                "inbox-connect-card",
                div()
                    .relative()
                    .w(px(440.))
                    .max_w_full()
                    .p(px(24.))
                    .rounded(px(crate::modal::RADIUS))
                    .border_1()
                    .border_color(content(crate::modal::BORDER))
                    .child(crate::modal::surface(crate::modal::RADIUS - 1.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(provider_mark(&provider))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(18.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(content(1.))
                                    .child(title),
                            )
                            .child(
                                icon_button("inbox-close-connect", tr("Close connection"), "close")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if !this.connecting {
                                            this.connect_provider = None;
                                            this.connect_token.update(cx, |input, cx| {
                                                input.set_text(String::new(), cx)
                                            });
                                            cx.notify();
                                        }
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(19.))
                            .text_color(content(0.5))
                            .child(hint),
                    )
                    .when(provider != "github" && provider != "linear", |d| {
                        d.child(
                            div()
                                .px(px(10.))
                                .py(px(8.))
                                .rounded(px(6.))
                                .border_1()
                                .border_color(content(0.1))
                                .child(self.connect_url.clone()),
                        )
                    })
                    .when(provider == "jira", |d| {
                        d.child(
                            div()
                                .px(px(10.))
                                .py(px(8.))
                                .rounded(px(6.))
                                .border_1()
                                .border_color(content(0.1))
                                .child(self.connect_email.clone()),
                        )
                    })
                    .when(provider != "github", |d| {
                        d.child(
                            div()
                                .px(px(10.))
                                .py(px(8.))
                                .rounded(px(6.))
                                .border_1()
                                .border_color(content(0.1))
                                .child(self.connect_token.clone()),
                        )
                    })
                    .when_some(self.connect_error.clone(), |d, text| d.child(error(text)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .when(connected && provider != "github", |d| {
                                d.child(
                                    action("inbox-disconnect", tr("Disconnect"))
                                        .text_color(rgb(0xf87171))
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.connect(true, cx)),
                                        ),
                                )
                            })
                            .when(provider == "github", |d| {
                                d.child(
                                    action("inbox-gh-guide", tr("Installation guide")).on_click(
                                        |_, _, cx| cx.open_url("https://cli.github.com/"),
                                    ),
                                )
                            })
                            .child(div().flex_1())
                            .child(
                                crate::modal::disabled(
                                    crate::modal::primary_button(
                                        "inbox-connect-submit",
                                        if self.connecting {
                                            tr("Connecting…")
                                        } else if provider == "github" {
                                            tr("Check again")
                                        } else {
                                            tr("Connect")
                                        },
                                    ),
                                    self.connecting,
                                )
                                .on_click(cx.listener(|this, _, _, cx| this.connect(false, cx))),
                            ),
                    ),
            ))
            .into_any_element()
    }

    fn project_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.entity().downgrade();
        popover(
            "inbox-project-menu",
            Anchor::Slot(self.project_anchor.clone()),
        )
        .width(240.)
        .padding(4.)
        .on_dismiss(move |_, cx| {
            let _ = weak.update(cx, |this, cx| {
                this.project_picker = false;
                cx.notify();
            });
        })
        .children(self.projects.iter().enumerate().map(|(ix, project)| {
            let path = project.clone();
            menu_row(
                format!("inbox-start-project-{ix}"),
                self.project_label(&project.to_string_lossy()),
                *project == self.start_project,
            )
            .child(self.project_mark(&project.to_string_lossy(), 14.))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.start_project = path.clone();
                this.project_picker = false;
                cx.notify();
            }))
        }))
        .into_any_element()
    }

    fn action_menu_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.entity().downgrade();
        popover(
            "inbox-action-menu",
            Anchor::Slot(self.action_anchor.clone()),
        )
        .width(272.)
        .padding(4.)
        .on_dismiss(move |_, cx| {
            let _ = weak.update(cx, |this, cx| {
                this.action_menu = false;
                cx.notify();
            });
        })
        .children(
            [
                (
                    "merge",
                    tr("Create a merge commit"),
                    tr("Add every commit to the base branch."),
                ),
                (
                    "squash",
                    tr("Squash and merge"),
                    tr("Combine the commits into one."),
                ),
                (
                    "rebase",
                    tr("Rebase and merge"),
                    tr("Add the commits without a merge commit."),
                ),
            ]
            .into_iter()
            .map(|(name, label, description)| {
                let selected = self.merge_action == name;
                div()
                    .id(format!("inbox-merge-{name}"))
                    .role(Role::MenuItemRadio)
                    .aria_label(label)
                    .aria_toggled(if selected {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .w_full()
                    .px(px(8.))
                    .py(px(8.))
                    .rounded(px(8.))
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .cursor_pointer()
                    .hover(|s| s.bg(content(0.08)))
                    .child(crate::status_indicator::radio_indicator(selected, 12.).mt(px(2.)))
                    .child(
                        div()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(content(0.9))
                                    .child(label),
                            )
                            .child(
                                div()
                                    .mt(px(2.))
                                    .text_size(px(11.))
                                    .line_height(px(15.))
                                    .text_color(content(0.45))
                                    .child(description),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.merge_action = name.into();
                        this.action_menu = false;
                        cx.notify();
                    }))
            }),
        )
        .into_any_element()
    }
    fn action_confirmation(&self, cx: &mut Context<Self>) -> AnyElement {
        let action_name = self.confirm_action.clone().unwrap_or_default();
        let details = self.details.clone().unwrap_or_default();
        let source = if details.head_ref_name.is_empty() {
            tr("this branch").into()
        } else {
            format!("“{}”", details.head_ref_name)
        };
        let destination = if details.base_ref_name.is_empty() {
            tr("the base branch").into()
        } else {
            format!("“{}”", details.base_ref_name)
        };
        let (title, detail, label, progress) = match action_name.as_str() {
            "merge" => (
                tr("Merge this pull request?"),
                tr_fmt(
                    "Every commit from {source} will be added to {destination} with a merge commit.",
                    &[("source", &source), ("destination", &destination)],
                ),
                tr("Merge pull request"),
                tr("Merging…"),
            ),
            "squash" => (
                tr("Squash and merge?"),
                tr_fmt(
                    "The commits from {source} will be combined into one commit on {destination}.",
                    &[("source", &source), ("destination", &destination)],
                ),
                tr("Squash and merge"),
                tr("Merging…"),
            ),
            "rebase" => (
                tr("Rebase and merge?"),
                tr_fmt(
                    "The commits from {source} will be rebased individually onto {destination}.",
                    &[("source", &source), ("destination", &destination)],
                ),
                tr("Rebase and merge"),
                tr("Merging…"),
            ),
            "close" => (
                tr("Close this pull request?"),
                tr("The pull request will close without merging. You can reopen it later.").into(),
                tr("Close pull request"),
                tr("Closing…"),
            ),
            "reopen" => (
                tr("Reopen this pull request?"),
                tr("The pull request will return to the open state.").into(),
                tr("Reopen pull request"),
                tr("Reopening…"),
            ),
            "ready" => (
                tr("Mark as ready for review?"),
                tr("Reviewers will see that this pull request is ready for feedback.").into(),
                tr("Ready for review"),
                tr("Updating…"),
            ),
            _ => (
                tr("Convert to draft?"),
                tr("Reviewers will see that this pull request is not ready to merge.").into(),
                tr("Convert to draft"),
                tr("Converting…"),
            ),
        };
        let anchor = match action_name.as_str() {
            "ready" => self.pr_action_anchors[0].clone(),
            "draft" => self.pr_action_anchors[1].clone(),
            "close" => self.pr_action_anchors[2].clone(),
            "reopen" => self.pr_action_anchors[3].clone(),
            _ => self.action_anchor.clone(),
        };
        let weak = cx.entity().downgrade();
        popover("inbox-pr-confirmation", Anchor::Slot(anchor))
            .width(320.)
            .gap(5.)
            .padding(12.)
            .on_dismiss(move |_, cx| {
                let _ = weak.update(cx, |this, cx| {
                    if !this.acting {
                        this.confirm_action = None;
                        this.action_error = None;
                        cx.notify();
                    }
                });
            })
            .child(
                crate::modal::dialog_shell(
                    "inbox-pr-confirmation-dialog",
                    title,
                    &self.confirm_focus,
                )
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(content(1.))
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(17.))
                                .text_color(content(0.55))
                                .child(detail),
                        ),
                )
                .when_some(self.action_error.clone(), |d, text| {
                    d.child(
                        div()
                            .mt(px(8.))
                            .text_size(px(11.))
                            .text_color(rgb(0xf87171))
                            .child(text),
                    )
                })
                .child(
                    div()
                        .mt(px(12.))
                        .flex()
                        .justify_end()
                        .gap(px(8.))
                        .child(
                            action("inbox-action-cancel", tr("Cancel"))
                                .when(self.acting, |d| d.opacity(0.4))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if !this.acting {
                                        this.confirm_action = None;
                                        this.action_error = None;
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            action(
                                "inbox-action-confirm",
                                if self.acting { progress } else { label },
                            )
                            .font_weight(FontWeight::MEDIUM)
                            .bg(if action_name == "close" {
                                Hsla::from(rgb(0xf43f5e)).opacity(0.2)
                            } else if matches!(action_name.as_str(), "merge" | "squash" | "rebase")
                            {
                                Hsla::from(rgb(0x10b981)).opacity(0.2)
                            } else {
                                content(1.)
                            })
                            .text_color(if action_name == "close" {
                                rgb(0xfda4af).into()
                            } else if matches!(action_name.as_str(), "merge" | "squash" | "rebase")
                            {
                                rgb(0x6ee7b7).into()
                            } else {
                                background_base()
                            })
                            .when(self.acting, |d| d.opacity(0.6))
                            .on_click(cx.listener(|this, _, _, cx| this.run_action(cx))),
                        ),
                ),
            )
            .into_any_element()
    }

    fn inline_properties_bar(&self, item: &Item, cx: &mut Context<Self>) -> AnyElement {
        let meta_key = item.metadata_cache_key();
        let meta_loading = meta_key
            .as_ref()
            .is_some_and(|k| self.metadata_loading.contains(k));
        let assignee_label = item
            .assignees
            .first()
            .map(|a| a.login.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| tr("Unassigned").to_string());
        let priority_label = item
            .priority
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| tr("No priority").to_string());
        let labels_label = if item.labels.is_empty() {
            tr("Labels").to_string()
        } else {
            item.labels
                .iter()
                .map(|l| l.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let chip = |id: &'static str,
                    label: String,
                    field: &'static str,
                    menu: PropertyMenu,
                    cx: &mut Context<Self>| {
            let busy = self.updating_field == Some(field);
            let active = self.property_menu == Some(menu);
            let text = if busy {
                tr("Saving…").to_string()
            } else {
                label
            };
            action(id, text)
                .h(px(24.))
                .px(px(8.))
                .border_1()
                .border_color(content(if active { 0.25 } else { 0.1 }))
                .when(active, |d| d.bg(content(0.08)))
                .when(busy, |d| d.opacity(0.6))
                .child(icon("chevron-down", 11.))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.updating_field.is_some() {
                        return;
                    }
                    if this.property_menu == Some(menu) {
                        this.property_menu = None;
                    } else {
                        if let Some(current) = this.item() {
                            this.ensure_metadata_for_item(&current, cx);
                        }
                        this.property_menu = Some(menu);
                    }
                    cx.notify();
                }))
        };
        div()
            .relative()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .child(self.property_anchor.probe())
            .child(chip(
                "inbox-prop-status",
                status_label(item).to_string(),
                "status",
                PropertyMenu::Status,
                cx,
            ))
            .child(chip(
                "inbox-prop-assignee",
                assignee_label,
                "assignee",
                PropertyMenu::Assignee,
                cx,
            ))
            .when(matches!(item.provider.as_str(), "linear" | "jira"), |d| {
                d.child(chip(
                    "inbox-prop-priority",
                    priority_label,
                    "priority",
                    PropertyMenu::Priority,
                    cx,
                ))
            })
            .child(chip(
                "inbox-prop-labels",
                labels_label,
                "labels",
                PropertyMenu::Labels,
                cx,
            ))
            .when(meta_loading, |d| {
                d.child(
                    div()
                        .text_size(px(11.))
                        .text_color(content(0.45))
                        .child(tr("Loading options…")),
                )
            })
            .into_any_element()
    }

    fn property_menu_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let (Some(item), Some(menu)) = (self.item(), self.property_menu) else {
            return div().into_any_element();
        };
        let meta_key = item.metadata_cache_key();
        let meta = meta_key
            .as_ref()
            .and_then(|k| self.metadata_cache.get(k))
            .cloned();
        let loading = meta_key
            .as_ref()
            .is_some_and(|k| self.metadata_loading.contains(k));
        let meta_error = meta_key
            .as_ref()
            .and_then(|k| self.metadata_errors.get(k))
            .cloned();
        let weak = cx.entity().downgrade();
        let mut pop = popover(
            "inbox-property-menu",
            Anchor::Slot(self.property_anchor.clone()),
        )
        .width(248.)
        .padding(4.)
        .on_dismiss(move |_, cx| {
            let _ = weak.update(cx, |this, cx| {
                this.property_menu = None;
                cx.notify();
            });
        });

        if loading && meta.is_none() {
            return pop
                .child(message(tr("Loading options…")))
                .into_any_element();
        }
        if let Some(err) = meta_error
            && meta.is_none()
        {
            return pop.child(error(err)).into_any_element();
        }
        let Some(meta) = meta else {
            return pop
                .child(message(tr("No options available")))
                .into_any_element();
        };

        match menu {
            PropertyMenu::Status => {
                pop = pop.child(caption(tr("Status")));
                if meta.statuses.is_empty() {
                    pop = pop.child(message(tr("No status transitions available")));
                } else {
                    for (ix, opt) in meta.statuses.iter().enumerate() {
                        let id = opt.id.clone();
                        let current = item.state.eq_ignore_ascii_case(&opt.name)
                            || item.state.eq_ignore_ascii_case(&opt.id);
                        pop = pop.child(
                            menu_row(format!("inbox-status-opt-{ix}"), opt.name.clone(), current)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.apply_issue_update(
                                        "status",
                                        model::IssueUpdate {
                                            status_id: Some(id.clone()),
                                            ..Default::default()
                                        },
                                        cx,
                                    );
                                })),
                        );
                    }
                }
            }
            PropertyMenu::Assignee => {
                pop = pop.child(caption(tr("Assignee")));
                let unassigned = item.assignees.is_empty();
                pop = pop.child(
                    menu_row("inbox-assignee-none", tr("Unassigned"), unassigned).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.apply_issue_update(
                                "assignee",
                                model::IssueUpdate {
                                    assignee_id: Some(None),
                                    ..Default::default()
                                },
                                cx,
                            );
                        }),
                    ),
                );
                for (ix, member) in meta.members.iter().take(40).enumerate() {
                    let id = member.id.clone();
                    let label = if member.name.is_empty() {
                        member.login.clone()
                    } else {
                        member.name.clone()
                    };
                    let current = item.assignees.iter().any(|a| {
                        a.login.eq_ignore_ascii_case(&member.login)
                            || a.login.eq_ignore_ascii_case(&member.name)
                    });
                    pop = pop.child(
                        menu_row(format!("inbox-assignee-opt-{ix}"), label, current).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.apply_issue_update(
                                    "assignee",
                                    model::IssueUpdate {
                                        assignee_id: Some(Some(id.clone())),
                                        ..Default::default()
                                    },
                                    cx,
                                );
                            }),
                        ),
                    );
                }
            }
            PropertyMenu::Priority => {
                pop = pop.child(caption(tr("Priority")));
                for (ix, opt) in meta.priorities.iter().enumerate() {
                    let id = opt.id.clone();
                    let current = item
                        .priority
                        .as_deref()
                        .is_some_and(|p| p.eq_ignore_ascii_case(&opt.name));
                    pop = pop.child(
                        menu_row(
                            format!("inbox-priority-opt-{ix}"),
                            opt.name.clone(),
                            current,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.apply_issue_update(
                                "priority",
                                model::IssueUpdate {
                                    priority_id: Some(Some(id.clone())),
                                    ..Default::default()
                                },
                                cx,
                            );
                        })),
                    );
                }
            }
            PropertyMenu::Labels => {
                pop = pop.child(caption(tr("Labels")));
                if meta.labels.is_empty() {
                    pop = pop.child(message(tr("No labels available")));
                } else {
                    let current_names: Vec<String> =
                        item.labels.iter().map(|l| l.name.clone()).collect();
                    let provider = item.provider.clone();
                    let all_labels = meta.labels.clone();
                    for (ix, opt) in meta.labels.iter().take(40).enumerate() {
                        let checked = current_names
                            .iter()
                            .any(|name| name.eq_ignore_ascii_case(&opt.name));
                        let opt_id = opt.id.clone();
                        let opt_name = opt.name.clone();
                        let current_names = current_names.clone();
                        let provider = provider.clone();
                        let all_labels = all_labels.clone();
                        pop = pop.child(
                            menu_row(format!("inbox-label-opt-{ix}"), opt.name.clone(), checked)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let update = if provider == "linear" {
                                        let mut next_ids: Vec<String> = all_labels
                                            .iter()
                                            .filter(|l| {
                                                current_names
                                                    .iter()
                                                    .any(|n| n.eq_ignore_ascii_case(&l.name))
                                            })
                                            .map(|l| l.id.clone())
                                            .collect();
                                        if checked {
                                            next_ids.retain(|id| id != &opt_id);
                                        } else if !next_ids.contains(&opt_id) {
                                            next_ids.push(opt_id.clone());
                                        }
                                        model::IssueUpdate {
                                            label_ids: Some(next_ids),
                                            ..Default::default()
                                        }
                                    } else {
                                        let mut next_names = current_names.clone();
                                        if checked {
                                            next_names
                                                .retain(|n| !n.eq_ignore_ascii_case(&opt_name));
                                        } else {
                                            next_names.push(opt_name.clone());
                                        }
                                        model::IssueUpdate {
                                            label_ids: Some(next_names),
                                            ..Default::default()
                                        }
                                    };
                                    this.apply_issue_update("labels", update, cx);
                                })),
                        );
                    }
                }
            }
        }
        pop.into_any_element()
    }

    fn worktree_launch_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(dialog) = &self.worktree_dialog else {
            return div().into_any_element();
        };
        let is_tracker = dialog.item.auto_in_progress_key().is_some();
        let project_label = self.project_label(&dialog.project.to_string_lossy());
        let base_label = dialog.base.clone().unwrap_or_else(|| {
            if dialog.loading_branches {
                tr("Loading branches…").to_string()
            } else {
                tr("Default branch").to_string()
            }
        });
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.worktree_dialog = None;
                            cx.notify();
                        }),
                    )
                    .child(crate::modal::scrim("inbox-worktree-scrim")),
            )
            .child(crate::modal::enter(
                "inbox-worktree-card",
                div()
                    .id("inbox-worktree-dialog")
                    .debug_selector(|| "inbox-worktree-dialog".to_string())
                    .relative()
                    .w(px(460.))
                    .max_w_full()
                    .p(px(24.))
                    .rounded(px(crate::modal::RADIUS))
                    .border_1()
                    .border_color(content(crate::modal::BORDER))
                    .child(crate::modal::surface(crate::modal::RADIUS - 1.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(provider_mark(&dialog.item.provider))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(content(1.))
                                    .child(tr("Start in worktree")),
                            )
                            .child(
                                icon_button("inbox-worktree-close", tr("Close"), "close").on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.worktree_dialog = None;
                                        cx.notify();
                                    }),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(content(0.6))
                            .truncate()
                            .child(format!(
                                "{} · {}",
                                dialog.item.reference(),
                                dialog.item.title
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(caption(tr("Project")).px_0().pt_0())
                            .child(
                                icon_action("inbox-wt-project", &project_label, "folder")
                                    .w_full()
                                    .justify_between()
                                    .border_1()
                                    .border_color(content(0.1))
                                    .child(icon("chevron-down", 12.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(d) = this.worktree_dialog.as_mut() {
                                            d.project_menu = !d.project_menu;
                                            d.base_menu = false;
                                        }
                                        cx.notify();
                                    })),
                            )
                            .when(dialog.project_menu, |d| {
                                d.child(
                                    div()
                                        .id("inbox-wt-project-list")
                                        .max_h(px(140.))
                                        .overflow_y_scroll()
                                        .rounded(px(6.))
                                        .border_1()
                                        .border_color(content(0.1))
                                        .bg(background_base())
                                        .p(px(4.))
                                        .children(self.projects.iter().enumerate().map(
                                            |(ix, proj)| {
                                                let path = proj.clone();
                                                let selected = *proj == dialog.project;
                                                menu_row(
                                                    format!("inbox-wt-proj-{ix}"),
                                                    self.project_label(&proj.to_string_lossy()),
                                                    selected,
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(d) = this.worktree_dialog.as_mut() {
                                                        d.project = path.clone();
                                                        d.project_menu = false;
                                                    }
                                                    this.load_worktree_branches(path.clone(), cx);
                                                    cx.notify();
                                                }))
                                            },
                                        )),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(caption(tr("Branch name")).px_0().pt_0())
                            .child(
                                div()
                                    .px(px(10.))
                                    .py(px(8.))
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(content(0.1))
                                    .child(dialog.branch.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(caption(tr("Base branch")).px_0().pt_0())
                            .child(
                                icon_action("inbox-wt-base", &base_label, "git-branch")
                                    .w_full()
                                    .justify_between()
                                    .border_1()
                                    .border_color(content(0.1))
                                    .child(icon("chevron-down", 12.))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(d) = this.worktree_dialog.as_mut() {
                                            d.base_menu = !d.base_menu;
                                            d.project_menu = false;
                                        }
                                        cx.notify();
                                    })),
                            )
                            .when(dialog.base_menu && !dialog.branches.is_empty(), |d| {
                                d.child(
                                    div()
                                        .id("inbox-wt-base-list")
                                        .max_h(px(140.))
                                        .overflow_y_scroll()
                                        .rounded(px(6.))
                                        .border_1()
                                        .border_color(content(0.1))
                                        .bg(background_base())
                                        .p(px(4.))
                                        .children(dialog.branches.iter().enumerate().map(
                                            |(ix, branch)| {
                                                let b = branch.clone();
                                                let selected =
                                                    dialog.base.as_deref() == Some(branch.as_str());
                                                menu_row(
                                                    format!("inbox-wt-base-{ix}"),
                                                    branch.clone(),
                                                    selected,
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(d) = this.worktree_dialog.as_mut() {
                                                        d.base = Some(b.clone());
                                                        d.base_menu = false;
                                                    }
                                                    cx.notify();
                                                }))
                                            },
                                        )),
                                )
                            }),
                    )
                    .child(
                        menu_row(
                            "inbox-wt-send-prompt",
                            tr("Send initial prompt automatically"),
                            dialog.send_prompt,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(d) = this.worktree_dialog.as_mut() {
                                d.send_prompt = !d.send_prompt;
                            }
                            cx.notify();
                        })),
                    )
                    .when(is_tracker, |d| {
                        d.child(
                            menu_row(
                                "inbox-wt-auto-progress",
                                tr("Auto-transition to In Progress"),
                                dialog.auto_in_progress,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(d) = this.worktree_dialog.as_mut() {
                                    d.auto_in_progress = !d.auto_in_progress;
                                    if let Some(key) = d.item.auto_in_progress_key() {
                                        let enabled = d.auto_in_progress;
                                        this.state.auto_in_progress.insert(key, enabled);
                                        this.save();
                                    }
                                }
                                cx.notify();
                            })),
                        )
                    })
                    .when_some(dialog.error.clone(), |d, text| d.child(error(text)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(8.))
                            .child(
                                action("inbox-wt-cancel", tr("Cancel")).on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.worktree_dialog = None;
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                crate::modal::primary_button(
                                    "inbox-wt-submit",
                                    tr("Start in worktree"),
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.launch_worktree_session(cx);
                                    },
                                )),
                            ),
                    ),
            ))
            .into_any_element()
    }

    fn create_issue_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let providers = self.available_create_providers();
        let provider = self.create_draft.provider.clone();
        let targets: Vec<(String, String, String)> = match provider.as_str() {
            "github" => self
                .github_repos
                .iter()
                .map(|(repo, path)| (repo.clone(), repo.clone(), path.clone()))
                .collect(),
            "linear" => self
                .snapshot
                .linear_teams
                .iter()
                .map(|team| (team.id.clone(), team.name.clone(), String::new()))
                .collect(),
            "jira" => self
                .snapshot
                .jira_projects
                .iter()
                .map(|proj| {
                    (
                        proj.key.clone(),
                        format!("{} ({})", proj.name, proj.key),
                        String::new(),
                    )
                })
                .collect(),
            _ => Vec::new(),
        };
        let target_label = targets
            .iter()
            .find(|(id, _, _)| *id == self.create_draft.target_id)
            .map(|(_, label, _)| label.clone())
            .unwrap_or_else(|| {
                if self.create_draft.target_id.is_empty() {
                    tr("Select destination").to_string()
                } else {
                    self.create_draft.target_id.clone()
                }
            });
        let meta_key = format!("{provider}:{}", self.create_draft.target_id);
        let meta = self.metadata_cache.get(&meta_key).cloned();
        let priority_label = self
            .create_draft
            .priority_id
            .as_deref()
            .and_then(|id| {
                meta.as_ref()
                    .and_then(|m| m.priorities.iter().find(|p| p.id == id))
                    .map(|p| p.name.clone())
            })
            .unwrap_or_else(|| tr("No priority").to_string());
        let labels_summary = if self.create_draft.label_ids.is_empty() {
            tr("No labels").to_string()
        } else if let Some(meta) = &meta {
            let names: Vec<&str> = self
                .create_draft
                .label_ids
                .iter()
                .map(|id| {
                    meta.labels
                        .iter()
                        .find(|l| &l.id == id)
                        .map(|l| l.name.as_str())
                        .unwrap_or(id.as_str())
                })
                .collect();
            names.join(", ")
        } else {
            self.create_draft.label_ids.join(", ")
        };

        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            if !this.create_submitting {
                                this.create_open = false;
                                cx.notify();
                            }
                        }),
                    )
                    .child(crate::modal::scrim("inbox-create-scrim")),
            )
            .child(crate::modal::enter(
                "inbox-create-card",
                div()
                    .id("inbox-create-dialog")
                    .debug_selector(|| "inbox-create-dialog".to_string())
                    .relative()
                    .w(px(480.))
                    .max_w_full()
                    .p(px(24.))
                    .rounded(px(crate::modal::RADIUS))
                    .border_1()
                    .border_color(content(crate::modal::BORDER))
                    .child(crate::modal::surface(crate::modal::RADIUS - 1.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(content(1.))
                                    .child(tr("New issue")),
                            )
                            .child(
                                icon_button("inbox-create-close", tr("Close"), "close").on_click(
                                    cx.listener(|this, _, _, cx| {
                                        if !this.create_submitting {
                                            this.create_open = false;
                                            cx.notify();
                                        }
                                    }),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.))
                                    .child(caption(tr("Provider")).px_0().pt_0())
                                    .child(
                                        action(
                                            "inbox-create-provider",
                                            model::provider_label(&provider),
                                        )
                                        .w_full()
                                        .justify_between()
                                        .border_1()
                                        .border_color(content(0.1))
                                        .child(icon("chevron-down", 12.))
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.create_provider_menu =
                                                    !this.create_provider_menu;
                                                this.create_target_menu = false;
                                                this.create_priority_menu = false;
                                                this.create_labels_menu = false;
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.))
                                    .child(
                                        caption(match provider.as_str() {
                                            "linear" => tr("Team"),
                                            "jira" => tr("Project"),
                                            _ => tr("Repository"),
                                        })
                                        .px_0()
                                        .pt_0(),
                                    )
                                    .child(
                                        action("inbox-create-target", target_label)
                                            .w_full()
                                            .justify_between()
                                            .border_1()
                                            .border_color(content(0.1))
                                            .child(icon("chevron-down", 12.))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.create_target_menu = !this.create_target_menu;
                                                this.create_provider_menu = false;
                                                this.create_priority_menu = false;
                                                this.create_labels_menu = false;
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    .when(self.create_provider_menu, |d| {
                        d.child(
                            div()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(content(0.1))
                                .bg(background_base())
                                .p(px(4.))
                                .children(providers.iter().map(|p| {
                                    let p_str = (*p).to_string();
                                    menu_row(
                                        format!("inbox-create-prov-{p}"),
                                        model::provider_label(p),
                                        provider == *p,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            if this.create_draft.provider != p_str {
                                                this.create_draft.provider = p_str.clone();
                                                this.create_draft.target_id.clear();
                                                this.create_draft.project_path.clear();
                                                this.create_draft.priority_id = None;
                                                this.create_draft.label_ids.clear();
                                                this.create_draft.assignee_id = None;
                                                this.sync_create_targets(cx);
                                            }
                                            this.create_provider_menu = false;
                                            cx.notify();
                                        },
                                    ))
                                })),
                        )
                    })
                    .when(self.create_target_menu, |d| {
                        d.child(
                            div()
                                .id("inbox-create-target-list")
                                .max_h(px(140.))
                                .overflow_y_scroll()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(content(0.1))
                                .bg(background_base())
                                .p(px(4.))
                                .when(targets.is_empty(), |d| {
                                    d.child(message(tr("No destinations available")))
                                })
                                .children(targets.iter().enumerate().map(
                                    |(ix, (id, label, path))| {
                                        let id = id.clone();
                                        let path = path.clone();
                                        let selected = id == self.create_draft.target_id;
                                        menu_row(
                                            format!("inbox-create-tgt-{ix}"),
                                            label.clone(),
                                            selected,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.create_draft.target_id = id.clone();
                                                this.create_draft.project_path = path.clone();
                                                this.create_draft.label_ids.clear();
                                                this.create_target_menu = false;
                                                let prov = this.create_draft.provider.clone();
                                                this.ensure_metadata_for_target(
                                                    prov,
                                                    id.clone(),
                                                    cx,
                                                );
                                                cx.notify();
                                            }),
                                        )
                                    },
                                )),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(caption(tr("Title")).px_0().pt_0())
                            .child(
                                div()
                                    .px(px(10.))
                                    .py(px(8.))
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(content(0.1))
                                    .child(self.create_title.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(caption(tr("Description")).px_0().pt_0())
                            .child(
                                div()
                                    .px(px(10.))
                                    .py(px(8.))
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(content(0.1))
                                    .child(self.create_body.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .when(matches!(provider.as_str(), "linear" | "jira"), |d| {
                                d.child(
                                    div()
                                        .flex_1()
                                        .flex()
                                        .flex_col()
                                        .gap(px(4.))
                                        .child(caption(tr("Priority")).px_0().pt_0())
                                        .child(
                                            action("inbox-create-priority", priority_label)
                                                .w_full()
                                                .justify_between()
                                                .border_1()
                                                .border_color(content(0.1))
                                                .child(icon("chevron-down", 12.))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.create_priority_menu =
                                                        !this.create_priority_menu;
                                                    this.create_labels_menu = false;
                                                    cx.notify();
                                                })),
                                        ),
                                )
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.))
                                    .child(caption(tr("Labels")).px_0().pt_0())
                                    .child(
                                        action("inbox-create-labels", labels_summary)
                                            .w_full()
                                            .justify_between()
                                            .border_1()
                                            .border_color(content(0.1))
                                            .child(icon("chevron-down", 12.))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.create_labels_menu = !this.create_labels_menu;
                                                this.create_priority_menu = false;
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    .when(self.create_priority_menu, |d| {
                        let priorities = meta
                            .as_ref()
                            .map(|m| m.priorities.clone())
                            .unwrap_or_default();
                        d.child(
                            div()
                                .id("inbox-create-priority-list")
                                .max_h(px(140.))
                                .overflow_y_scroll()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(content(0.1))
                                .bg(background_base())
                                .p(px(4.))
                                .children(priorities.into_iter().enumerate().map(|(ix, opt)| {
                                    let selected =
                                        self.create_draft.priority_id.as_deref() == Some(&opt.id);
                                    let id = opt.id.clone();
                                    menu_row(format!("inbox-create-prio-{ix}"), opt.name, selected)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.create_draft.priority_id = Some(id.clone());
                                            this.create_priority_menu = false;
                                            cx.notify();
                                        }))
                                })),
                        )
                    })
                    .when(self.create_labels_menu, |d| {
                        let labels = meta.as_ref().map(|m| m.labels.clone()).unwrap_or_default();
                        d.child(
                            div()
                                .id("inbox-create-labels-list")
                                .max_h(px(140.))
                                .overflow_y_scroll()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(content(0.1))
                                .bg(background_base())
                                .p(px(4.))
                                .when(labels.is_empty(), |d| {
                                    d.child(message(tr("No labels available")))
                                })
                                .children(labels.into_iter().enumerate().map(|(ix, opt)| {
                                    let selected = self.create_draft.label_ids.contains(&opt.id);
                                    let id = opt.id.clone();
                                    menu_row(format!("inbox-create-lbl-{ix}"), opt.name, selected)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if selected {
                                                this.create_draft
                                                    .label_ids
                                                    .retain(|existing| existing != &id);
                                            } else {
                                                this.create_draft.label_ids.push(id.clone());
                                            }
                                            cx.notify();
                                        }))
                                })),
                        )
                    })
                    .when_some(self.create_error.clone(), |d, text| d.child(error(text)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(8.))
                            .child(action("inbox-create-cancel", tr("Cancel")).on_click(
                                cx.listener(|this, _, _, cx| {
                                    if !this.create_submitting {
                                        this.create_open = false;
                                        cx.notify();
                                    }
                                }),
                            ))
                            .child(
                                crate::modal::disabled(
                                    crate::modal::primary_button(
                                        "inbox-create-submit",
                                        if self.create_submitting {
                                            tr("Creating…")
                                        } else {
                                            tr("Create issue")
                                        },
                                    ),
                                    self.create_submitting,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.submit_create_issue(cx);
                                    },
                                )),
                            ),
                    ),
            ))
            .into_any_element()
    }
}

impl gpui::Render for Inbox {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.focus_comment {
            self.focus_comment = false;
            window.focus(&self.comment.focus_handle(cx), cx);
        }
        let list = self.list_view(cx);
        let detail = self.detail_view(window, cx);
        div()
            .id("inbox-view")
            .role(Role::Group)
            .aria_label(tr("Inbox"))
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    if this.worktree_dialog.is_some() {
                        this.worktree_dialog = None;
                    } else if this.create_open && !this.create_submitting {
                        this.create_open = false;
                    } else if this.connect_provider.is_some() && !this.connecting {
                        this.connect_provider = None;
                    } else if this.confirm_action.is_some() && !this.acting {
                        this.confirm_action = None;
                    } else if this.filters_open
                        || this.connections_open
                        || this.project_picker
                        || this.action_menu
                        || this.property_menu.is_some()
                    {
                        this.filters_open = false;
                        this.connections_open = false;
                        this.project_picker = false;
                        this.action_menu = false;
                        this.property_menu = None;
                    } else {
                        cx.emit(Event::Close);
                    }
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_mouse_move(
                cx.listener(|this, event: &gpui::MouseMoveEvent, window, cx| {
                    if let Some((start, width)) = this.resize_start {
                        let max = (f32::from(window.viewport_size().width) * 0.5).clamp(240., 420.);
                        this.state.list_width =
                            (width + f32::from(event.position.x) - start).clamp(240., max);
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.resize_start.take().is_some() {
                        this.save();
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.resize_start.take().is_some() {
                        this.save();
                        cx.notify();
                    }
                }),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .flex()
                    .child(list)
                    .child(div().flex_1().min_w_0().min_h_0().child(detail)),
            )
            .when_some(self.error.clone(), |d, text| d.child(error(text)))
            .when(self.filters_open, |d| d.child(self.filters_menu(cx)))
            .when(self.connections_open, |d| d.child(self.connection_menu(cx)))
            .when(self.project_picker, |d| d.child(self.project_menu(cx)))
            .when(self.action_menu, |d| d.child(self.action_menu_view(cx)))
            .when(self.property_menu.is_some(), |d| {
                d.child(self.property_menu_view(cx))
            })
            .when(self.worktree_dialog.is_some(), |d| {
                d.child(crate::modal::window_overlay(
                    window,
                    self.worktree_launch_dialog(cx),
                ))
            })
            .when(self.create_open, |d| {
                d.child(crate::modal::window_overlay(
                    window,
                    self.create_issue_dialog(cx),
                ))
            })
            .when(self.connect_provider.is_some(), |d| {
                d.child(crate::modal::window_overlay(
                    window,
                    self.connection_dialog(cx),
                ))
            })
            .when(self.confirm_action.is_some(), |d| {
                d.child(self.action_confirmation(cx))
            })
            .children(
                self.cleanup_dialog(window, cx)
                    .map(|dialog| crate::modal::window_overlay(window, dialog)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{
        AssetSource, Bounds, Render, TestAppContext, WindowBounds, WindowHandle, WindowOptions,
        point, size,
    };
    use std::sync::{Arc, Mutex};

    struct Fixture {
        inbox: Entity<Inbox>,
        item: Item,
    }
    impl Render for Fixture {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.inbox.update(cx, |inbox, cx| {
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(inbox.pr_actions(&self.item, cx))
                    .child(inbox.summary_view(&self.item, window, cx))
            })
        }
    }
    fn fixture(cx: &mut TestAppContext) -> WindowHandle<Fixture> {
        let window = cx.update(|cx| cx.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(0.), px(0.)), size(px(1100.), px(700.))))),
            ..Default::default()
        }, |_, cx| cx.new(|cx| {
            let item = Item { provider: "github".into(), kind: "pr".into(), state: "open".into(), number: 7, ..Default::default() };
            let inbox = cx.new(|cx| {
                let store = Arc::new(Mutex::new(natsu_core::store::Store::open(std::path::Path::new(":memory:")).unwrap()));
                let mut view = Inbox::new_inner(store, vec![], PathBuf::from("/private/tmp/inbox-regression"), false, cx);
                view.snapshot.items = vec![item.clone()]; view.selected = Some(item.key());
                view.details = Some(Details { body: "Description".into(), ..Default::default() });
                let comments = (0..100).map(|ix| model::Comment {
                    id: format!("comment-{ix}"), body: (0..30).map(|line| format!("### Finding {line}\n\nReview **retry handling** in `src/main.rs` before returning.\n\n")).collect(),
                    created_at: format!("2026-10-22T08:{:02}:00Z", ix % 60), ..Default::default()
                }).collect::<Vec<_>>();
                view.comments = comments.iter().map(|comment| (comment.clone(), cx.new(|cx| document::InboxDocument::new(comment.body.clone(), PathBuf::from("/repo"), cx)))).collect();
                view.thread = Some(Thread { comments, ..Default::default() });
                view.rebuild_activity(); view
            });
            Fixture { inbox, item }
        })).unwrap());
        draw(window, cx);
        window
    }
    fn draw(window: WindowHandle<Fixture>, cx: &mut TestAppContext) {
        window.update(cx, |_, _, cx| cx.notify()).unwrap();
        cx.refresh().unwrap();
        cx.run_until_parked();
    }
    #[gpui::test]
    fn the_inbox_opens_scoped_to_its_project_and_labels_projects_by_appearance(
        cx: &mut TestAppContext,
    ) {
        let window = fixture(cx);
        window
            .update(cx, |fixture, _, cx| {
                fixture.inbox.update(cx, |inbox, _| {
                    let home = PathBuf::from("/work/home");
                    let other = PathBuf::from("/work/other");
                    assert_eq!(
                        super::super::other_projects(&[home.clone(), other.clone()], &home),
                        vec!["/work/other".to_string()]
                    );
                    assert_eq!(inbox.project_label("/work/other"), "other");
                    inbox.appearances.insert(
                        "/work/other".into(),
                        natsu_core::project_appearance::ProjectAppearance {
                            name: "Other app".into(),
                            ..Default::default()
                        },
                    );
                    assert_eq!(inbox.project_label("/work/other"), "Other app");
                });
            })
            .unwrap();
    }
    #[gpui::test]
    fn older_github_rows_are_selectable_and_stale_results_cannot_replace_them(
        cx: &mut TestAppContext,
    ) {
        let window = fixture(cx);
        window
            .update(cx, |fixture, _, cx| {
                fixture.inbox.update(cx, |inbox, cx| {
                    inbox.snapshot_scope = inbox.fetch_scope();
                    inbox.state.seen.seed(&inbox.snapshot.items);
                    let mut older = model::GitHubPages::default();
                    older.items = ["issue", "pr"]
                        .into_iter()
                        .map(|kind| Item {
                            provider: "github".into(),
                            kind: kind.into(),
                            state: "open".into(),
                            number: 9101,
                            repo: "org/app".into(),
                            ..Default::default()
                        })
                        .collect();
                    let count = inbox.unread_count();
                    let generation = inbox.generation;
                    inbox.finish_more(generation, Ok(older));
                    inbox
                        .search
                        .update(cx, |input, cx| input.set_text("9101".into(), cx));
                    let matches = inbox.visible_items(cx);
                    assert_eq!(matches.len(), 2);
                    assert_eq!(inbox.unread_count(), count);
                    for row in matches {
                        inbox.selected = Some(row.key());
                        assert_eq!(inbox.item(), Some(row));
                    }
                    inbox.finish_more(generation, Err("offline".into()));
                    assert!(inbox.more_failed);
                    assert_eq!(inbox.visible_items(cx).len(), 2);
                    inbox.generation += 1;
                    inbox.finish_more(generation, Ok(Default::default()));
                    inbox.state.filters.assigned_to_me = !inbox.state.filters.assigned_to_me;
                    inbox.finish_more(inbox.generation, Ok(Default::default()));
                    assert_eq!(inbox.snapshot.github.items.len(), 2);
                });
            })
            .unwrap();
    }

    #[gpui::test]
    fn switching_projects_drops_the_previous_projects_selection_and_detail(
        cx: &mut TestAppContext,
    ) {
        let window = fixture(cx);
        window
            .update(cx, |fixture, _, cx| {
                fixture.inbox.update(cx, |inbox, cx| {
                    let (a, b) = (PathBuf::from("/work/a"), PathBuf::from("/work/b"));
                    let item = |number, project: &PathBuf| Item {
                        provider: "github".into(),
                        kind: "pr".into(),
                        state: "open".into(),
                        repo: format!("acme/app-{number}"),
                        number,
                        project_path: project.to_string_lossy().into_owned(),
                        ..Default::default()
                    };
                    // Keep the list fetch queued instead of reaching real providers.
                    inbox.loading = true;
                    inbox.snapshot.items = vec![item(1, &a), item(2, &b)];
                    inbox.set_context(vec![a.clone(), b.clone()], a.clone(), cx);
                    inbox.selected = Some(item(1, &a).key());
                    inbox.details = Some(Details {
                        body: "From project A".into(),
                        ..Default::default()
                    });
                    inbox.detail_loading = true;
                    let request = inbox.detail_generation;
                    let scope = inbox.fetch_scope();

                    inbox.set_context(vec![a.clone(), b.clone()], b.clone(), cx);

                    assert_eq!(inbox.selected, None);
                    assert!(inbox.details.is_none() && inbox.thread.is_none());
                    assert!(inbox.document.is_none() && inbox.comments.is_empty());
                    assert!(!inbox.detail_loading);
                    assert_ne!(
                        inbox.detail_generation, request,
                        "project A's detail request must be discarded"
                    );
                    assert_ne!(inbox.fetch_scope(), scope, "a fetch made for A is stale");
                    assert_eq!(
                        inbox
                            .visible_items(cx)
                            .iter()
                            .map(Item::key)
                            .collect::<Vec<_>>(),
                        vec![item(2, &b).key()]
                    );
                });
            })
            .unwrap();
    }
    #[gpui::test]
    fn queued_comments_stay_with_their_pull_request(cx: &mut TestAppContext) {
        let window = fixture(cx);
        window
            .update(cx, |fixture, _, cx| {
                fixture.inbox.update(cx, |inbox, cx| {
                    let diff = |inbox: &Inbox, text: &str, cx: &mut Context<Inbox>| {
                        let unified = natsu_core::diff::build_unified_file("old\n", text, 3);
                        let file = crate::diff_view::DiffFile {
                            id: "a.rs".into(),
                            path: "a.rs".into(),
                            label: "a.rs".into(),
                            binary: false,
                            too_large: false,
                            empty_message: None,
                            additions: unified.additions,
                            deletions: unified.deletions,
                            blocks: std::sync::Arc::new(unified.blocks),
                            can_stage: false,
                            can_discard: false,
                            can_stage_hunk: false,
                        };
                        inbox
                            .diff_view
                            .update(cx, |view, cx| view.set_files(vec![file], cx));
                    };
                    let queued = |inbox: &Inbox, cx: &Context<Inbox>| {
                        inbox.diff_view.read(cx).queued_for_test()
                    };
                    inbox.selected = Some("pr-a".into());
                    inbox.reset_detail(cx);
                    diff(inbox, "new\n", cx);
                    inbox
                        .diff_view
                        .update(cx, |view, _| view.queue_for_test("about A"));

                    inbox.selected = Some("pr-b".into());
                    inbox.reset_detail(cx);
                    diff(inbox, "new\n", cx);
                    assert!(queued(inbox, cx).is_empty());

                    inbox.deselect(cx);
                    assert!(queued(inbox, cx).is_empty());

                    inbox.selected = Some("pr-a".into());
                    inbox.reset_detail(cx);
                    diff(inbox, "new\n", cx);
                    assert_eq!(queued(inbox, cx), ["about A"]);
                });
            })
            .unwrap();
    }
    #[gpui::test]
    fn long_discussion_materializes_only_viewport_comments_and_reply_focus_reaches_composer(
        cx: &mut TestAppContext,
    ) {
        let window = fixture(cx);
        window
            .update(cx, |fixture, _, cx| {
                fixture.inbox.update(cx, |inbox, cx| {
                    let measured = inbox
                        .comments
                        .iter()
                        .filter(|(_, doc)| doc.read(cx).measured_rows() > 0)
                        .count();
                    assert!(
                        measured > 0 && measured < 10,
                        "only viewport/overscan cards should be laid out, got {measured}"
                    );
                    assert_eq!(inbox.summary_scroll.item_count(), 103);
                    inbox.summary_scroll.scroll_by(px(2500.));
                })
            })
            .unwrap();
        draw(window, cx);
        window
            .update(cx, |fixture, window, cx| {
                fixture.inbox.update(cx, |inbox, cx| {
                    assert!(inbox.summary_scroll.logical_scroll_top().item_ix > 3);
                    inbox.reply = Some(("thread-1".into(), "Reviewer".into()));
                    inbox.summary_scroll.remeasure_items(102..103);
                    inbox.summary_scroll.scroll_to_end();
                    window.focus(&inbox.comment.focus_handle(cx), cx);
                })
            })
            .unwrap();
        draw(window, cx);
        window
            .update(cx, |fixture, window, cx| {
                fixture.inbox.update(cx, |inbox, cx| {
                    assert!(inbox.summary_scroll.logical_scroll_top().item_ix > 90);
                    assert!(inbox.comment.focus_handle(cx).is_focused(window));
                    inbox
                        .comment
                        .update(cx, |input, cx| input.set_text("A reply\n".repeat(8), cx));
                })
            })
            .unwrap();
        draw(window, cx);
        window
            .update(cx, |fixture, window, cx| {
                fixture.inbox.update(cx, |inbox, cx| {
                    assert!(inbox.comment.focus_handle(cx).is_focused(window));
                    assert_eq!(inbox.summary_scroll.item_count(), 103);
                })
            })
            .unwrap();
    }
    #[gpui::test]
    fn expanding_comment_invalidates_its_height_and_preserves_timeline_order(
        cx: &mut TestAppContext,
    ) {
        let window = fixture(cx);
        let (id, previous) = window
            .update(cx, |fixture, _, cx| {
                fixture.inbox.update(cx, |inbox, cx| {
                    let Activity::Comment(comment) = &inbox.activity[0] else {
                        panic!()
                    };
                    let id = comment.id.clone();
                    let doc = &inbox
                        .comments
                        .iter()
                        .find(|(comment, _)| comment.id == id)
                        .unwrap()
                        .1;
                    let previous = doc.read(cx).measured_rows();
                    inbox.expanded_comments.insert(id.clone());
                    inbox.summary_scroll.remeasure();
                    (id, previous)
                })
            })
            .unwrap();
        draw(window, cx);
        window
            .update(cx, |fixture, _, cx| {
                fixture.inbox.update(cx, |inbox, cx| {
                    let doc = &inbox
                        .comments
                        .iter()
                        .find(|(comment, _)| comment.id == id)
                        .unwrap()
                        .1;
                    assert!(doc.read(cx).measured_rows() > previous);
                    let Activity::Comment(first) = &inbox.activity[0] else {
                        panic!()
                    };
                    assert_eq!(first.id, id);
                    assert_eq!(inbox.summary_scroll.logical_scroll_top().item_ix, 0);
                })
            })
            .unwrap();
    }
    #[gpui::test]
    fn linear_team_filters_hide_cached_issues_before_refresh(cx: &mut TestAppContext) {
        let window = fixture(cx);
        window
            .update(cx, |fixture, _, cx| {
                fixture.inbox.update(cx, |inbox, cx| {
                    inbox.state.source = "linear".into();
                    inbox.state.filters = model::Filters::default();
                    inbox.snapshot.items = ["web", "mobile"]
                        .into_iter()
                        .map(|team| Item {
                            provider: "linear".into(),
                            identifier: format!("{team}-1"),
                            team_id: team.into(),
                            ..Default::default()
                        })
                        .collect();
                    let visible_teams = |inbox: &Inbox, cx: &App| {
                        inbox
                            .visible_items(cx)
                            .into_iter()
                            .map(|item| item.team_id)
                            .collect::<Vec<_>>()
                    };
                    assert_eq!(visible_teams(inbox, cx), ["web", "mobile"]);
                    toggle(&mut inbox.state.hidden_linear_teams, "web".into());
                    assert_eq!(visible_teams(inbox, cx), ["mobile"]);
                    let mobile = inbox.visible_items(cx).remove(0);
                    inbox.selected = Some(mobile.key());
                    inbox.filters_changed(false, cx);
                    assert_eq!(inbox.item().map(|item| item.team_id), Some("mobile".into()));
                    toggle(&mut inbox.state.hidden_linear_teams, "mobile".into());
                    assert!(inbox.visible_items(cx).is_empty());
                    inbox.filters_changed(false, cx);
                    assert!(inbox.item().is_none());
                    toggle(&mut inbox.state.hidden_linear_teams, "web".into());
                    assert_eq!(visible_teams(inbox, cx), ["web"]);
                    inbox.state.hidden_linear_teams.clear();
                    assert_eq!(visible_teams(inbox, cx), ["web", "mobile"]);
                });
            })
            .unwrap();
    }
    #[gpui::test]
    fn arriving_comment_preserves_the_readers_item_and_offset(cx: &mut TestAppContext) {
        let window = fixture(cx);
        window
            .update(cx, |fixture, _, cx| {
                fixture
                    .inbox
                    .update(cx, |inbox, _| inbox.summary_scroll.scroll_by(px(2500.)))
            })
            .unwrap();
        draw(window, cx);
        let before = window
            .update(cx, |fixture, _, cx| {
                fixture.inbox.update(cx, |inbox, cx| {
                    let before = inbox.summary_scroll.logical_scroll_top();
                    let comment = model::Comment {
                        id: "new-comment".into(),
                        body: "A new reply".into(),
                        created_at: "2026-10-22T09:00:00Z".into(),
                        ..Default::default()
                    };
                    let doc = cx.new(|cx| {
                        document::InboxDocument::new(
                            comment.body.clone(),
                            PathBuf::from("/repo"),
                            cx,
                        )
                    });
                    inbox.comments.push((comment.clone(), doc));
                    inbox.thread.as_mut().unwrap().comments.push(comment);
                    inbox.rebuild_activity();
                    before
                })
            })
            .unwrap();
        draw(window, cx);
        window
            .update(cx, |fixture, _, cx| {
                fixture.inbox.update(cx, |inbox, _| {
                    let after = inbox.summary_scroll.logical_scroll_top();
                    assert_eq!(after.item_ix, before.item_ix);
                    assert!((after.offset_in_item - before.offset_in_item).abs() < px(1.));
                    assert_eq!(inbox.summary_scroll.item_count(), 104);
                })
            })
            .unwrap();
    }

    #[test]
    fn toolbar_icons_have_explicit_ink_and_the_original_distinct_assets() {
        for (name, ink) in [
            ("git-merge", background_base()),
            ("git-pull-request-draft", content(0.7)),
            ("git-pull-request-closed", content(0.7)),
            ("external-link", content(0.7)),
        ] {
            let mut icon = action_icon(name, ink);
            assert_eq!(icon.style().text.color, Some(ink));
            let bytes = crate::assets::Assets.load(name).unwrap().unwrap();
            assert!(std::str::from_utf8(&bytes).unwrap().contains("<svg"));
        }
    }

    struct FullInboxFixture {
        inbox: Entity<Inbox>,
    }
    impl Render for FullInboxFixture {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.inbox.clone())
        }
    }
    fn full_inbox_fixture(
        items: Vec<Item>,
        sessions: Vec<Session>,
        cx: &mut TestAppContext,
    ) -> WindowHandle<FullInboxFixture> {
        let window = cx
            .update(|cx| {
                cx.open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            point(px(0.), px(0.)),
                            size(px(1100.), px(700.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        cx.new(|cx| {
                            let inbox = cx.new(|cx| {
                                let store = Arc::new(Mutex::new(
                                    natsu_core::store::Store::open(std::path::Path::new(
                                        ":memory:",
                                    ))
                                    .unwrap(),
                                ));
                                let mut view = Inbox::new_inner(
                                    store,
                                    vec![],
                                    PathBuf::from("/private/tmp/inbox-virt"),
                                    false,
                                    cx,
                                );
                                view.state.source = "github".into();
                                view.state.filters = model::Filters::default();
                                view.snapshot.connections.insert(
                                    "github".into(),
                                    model::Status {
                                        connected: true,
                                        ..Default::default()
                                    },
                                );
                                view.snapshot.connections.insert(
                                    "linear".into(),
                                    model::Status {
                                        connected: true,
                                        ..Default::default()
                                    },
                                );
                                view.snapshot.items = items;
                                view.snapshot_revision += 1;
                                view.snapshot_scope = view.fetch_scope();
                                view.selected = view.snapshot.items.first().map(Item::key);
                                view.set_sessions(sessions);
                                view
                            });
                            FullInboxFixture { inbox }
                        })
                    },
                )
            })
            .unwrap();
        draw_full(window, cx);
        window
    }
    fn draw_full(window: WindowHandle<FullInboxFixture>, cx: &mut TestAppContext) {
        window.update(cx, |_, _, cx| cx.notify()).unwrap();
        cx.refresh().unwrap();
        cx.run_until_parked();
    }

    fn make_session(id: i64, work_item: Option<natsu_core::session_groups::WorkItem>) -> Session {
        Session {
            id,
            title: format!("Session {id}"),
            provider: String::new(),
            cwd: String::new(),
            provider_id: None,
            has_messages: false,
            updated_at: 0,
            archived: false,
            pinned: false,
            work_item,
        }
    }

    fn linear_related_sessions(sessions: &[Session], item: &Item) -> Vec<Session> {
        let work_item = item.work_item();
        sessions
            .iter()
            .filter(|s| {
                s.work_item.as_ref().is_some_and(|work| {
                    (!work.url.is_empty() && work.url == work_item.url)
                        || (work.kind == work_item.kind
                            && work.number == work_item.number
                            && work.repo.eq_ignore_ascii_case(&work_item.repo))
                })
            })
            .cloned()
            .collect()
    }

    #[test]
    fn session_index_matches_linear_related_sessions_semantics() {
        use natsu_core::session_groups::WorkItem;

        let sessions = vec![
            // 0: no work_item
            make_session(10, None),
            // 1: matches by URL only (different repo/number)
            make_session(
                20,
                Some(WorkItem {
                    kind: "issue".into(),
                    repo: "other/repo".into(),
                    number: 999,
                    url: "https://github.com/Acme/App/pull/42".into(),
                    provider: None,
                    identifier: None,
                }),
            ),
            // 2: matches by case-insensitive repo ref only (different URL)
            make_session(
                30,
                Some(WorkItem {
                    kind: "pr".into(),
                    repo: "ACME/APP".into(),
                    number: 42,
                    url: "https://example.com/mirror/42".into(),
                    provider: None,
                    identifier: None,
                }),
            ),
            // 3: matches by BOTH URL and repo ref (must be deduplicated)
            make_session(
                40,
                Some(WorkItem {
                    kind: "pr".into(),
                    repo: "acme/app".into(),
                    number: 42,
                    url: "https://github.com/Acme/App/pull/42".into(),
                    provider: None,
                    identifier: None,
                }),
            ),
            // 4: empty URL with matching empty repo and number 0 (negative item.number clamps to 0)
            make_session(
                50,
                Some(WorkItem {
                    kind: "issue".into(),
                    repo: String::new(),
                    number: 0,
                    url: String::new(),
                    provider: None,
                    identifier: None,
                }),
            ),
            // 5: another URL-only match later in the list to check ordering preservation
            make_session(
                60,
                Some(WorkItem {
                    kind: "pr".into(),
                    repo: "different/repo".into(),
                    number: 1,
                    url: "https://github.com/Acme/App/pull/42".into(),
                    provider: None,
                    identifier: None,
                }),
            ),
        ];

        let index = index::SessionIndex::build(&sessions);

        let cases = vec![
            // Hits 1 (URL), 2 (ref), 3 (both -> dedup), 5 (URL) in exact order [1, 2, 3, 5]
            Item {
                provider: "github".into(),
                kind: "pr".into(),
                repo: "Acme/App".into(),
                number: 42,
                url: "https://github.com/Acme/App/pull/42".into(),
                ..Default::default()
            },
            // Empty URL must NOT match session 4 unless ref also matches
            Item {
                provider: "github".into(),
                kind: "pr".into(),
                repo: "unrelated/repo".into(),
                number: 7,
                url: String::new(),
                ..Default::default()
            },
            // Negative number clamps to 0, matching session 4 by ref
            Item {
                provider: "linear".into(),
                kind: "issue".into(),
                repo: String::new(),
                number: -5,
                url: String::new(),
                ..Default::default()
            },
            // Ref-only case-insensitive match when item URL is empty
            Item {
                provider: "github".into(),
                kind: "pr".into(),
                repo: "acme/APP".into(),
                number: 42,
                url: String::new(),
                ..Default::default()
            },
        ];

        for item in &cases {
            let expected = linear_related_sessions(&sessions, item);
            let actual_indices = index.indices_for(item);
            let actual_sessions: Vec<Session> = actual_indices
                .iter()
                .map(|ix| sessions[*ix].clone())
                .collect();
            assert_eq!(index.count_for(item), expected.len());
            assert_eq!(
                actual_sessions.iter().map(|s| s.id).collect::<Vec<_>>(),
                expected.iter().map(|s| s.id).collect::<Vec<_>>()
            );
        }
    }

    #[gpui::test]
    fn visible_items_cache_invalidates_on_filters_source_search_and_snapshot_changes(
        cx: &mut TestAppContext,
    ) {
        let window = fixture(cx);
        window
            .update(cx, |fixture, _, cx| {
                fixture.inbox.update(cx, |inbox, cx| {
                    inbox.state.source = "linear".into();
                    inbox.state.filters = model::Filters::default();
                    inbox.snapshot.items = vec![
                        Item {
                            provider: "linear".into(),
                            identifier: "WEB-1".into(),
                            title: "Fix sidebar".into(),
                            team_id: "web".into(),
                            ..Default::default()
                        },
                        Item {
                            provider: "linear".into(),
                            identifier: "MOB-2".into(),
                            title: "Mobile crash".into(),
                            team_id: "mobile".into(),
                            ..Default::default()
                        },
                        Item {
                            provider: "github".into(),
                            kind: "pr".into(),
                            number: 10,
                            repo: "acme/app".into(),
                            title: "Add caching".into(),
                            ..Default::default()
                        },
                    ];

                    assert_eq!(inbox.visible_items(cx).len(), 2);
                    let after_first = inbox.visible_cache.borrow().rebuilds;
                    // Repeated reads with unchanged inputs must hit the cache.
                    assert_eq!(inbox.visible_items(cx).len(), 2);
                    assert_eq!(inbox.visible_cache.borrow().rebuilds, after_first);

                    // Direct mutation of hidden_linear_teams invalidates immediately.
                    inbox.state.hidden_linear_teams.push("web".into());
                    let visible = inbox.visible_items(cx);
                    assert_eq!(visible.len(), 1);
                    assert_eq!(visible[0].team_id, "mobile");
                    assert_eq!(inbox.visible_cache.borrow().rebuilds, after_first + 1);

                    // Switching state.source invalidates immediately.
                    inbox.state.source = "github".into();
                    let visible = inbox.visible_items(cx);
                    assert_eq!(visible.len(), 1);
                    assert_eq!(visible[0].number, 10);
                    assert_eq!(inbox.visible_cache.borrow().rebuilds, after_first + 2);

                    // Updating search input invalidates immediately.
                    inbox
                        .search
                        .update(cx, |input, cx| input.set_text("nonexistent".into(), cx));
                    assert!(inbox.visible_items(cx).is_empty());
                    assert_eq!(inbox.visible_cache.borrow().rebuilds, after_first + 3);

                    inbox
                        .search
                        .update(cx, |input, cx| input.set_text("caching".into(), cx));
                    assert_eq!(inbox.visible_items(cx).len(), 1);
                    assert_eq!(inbox.visible_cache.borrow().rebuilds, after_first + 4);
                });
            })
            .unwrap();
    }

    #[gpui::test]
    fn virtualized_inbox_list_renders_only_viewport_rows_and_skips_rebuilds_on_resize_or_comment_edit(
        cx: &mut TestAppContext,
    ) {
        use natsu_core::session_groups::WorkItem;

        let items: Vec<Item> = (0..500)
            .map(|i| Item {
                provider: "github".into(),
                kind: "pr".into(),
                state: "open".into(),
                number: i + 1,
                repo: "acme/natsu".into(),
                title: format!("Pull request #{i}"),
                url: format!("https://github.com/acme/natsu/pull/{}", i + 1),
                updated_at: format!(
                    "2026-10-{:02}T{:02}:{:02}:00Z",
                    1 + (i % 28),
                    (i / 60) % 24,
                    i % 60
                ),
                ..Default::default()
            })
            .collect();
        let sessions: Vec<Session> = (0..2000)
            .map(|i| {
                make_session(
                    i,
                    Some(WorkItem {
                        kind: "pr".into(),
                        repo: "acme/natsu".into(),
                        number: ((i % 500) + 1) as u64,
                        url: format!("https://github.com/acme/natsu/pull/{}", (i % 500) + 1),
                        provider: None,
                        identifier: None,
                    }),
                )
            })
            .collect();

        let window = full_inbox_fixture(items, sessions, cx);

        let rebuilds_before = window
            .update(cx, |fixture, _, cx| {
                fixture.inbox.update(cx, |inbox, _| {
                    assert_eq!(inbox.list_scroll.item_count(), 500);
                    let first_item = &inbox.snapshot.items[0];
                    assert_eq!(
                        inbox.related_sessions(first_item).len(),
                        inbox.related_session_count(first_item)
                    );
                    let rendered = inbox.rendered_list_rows.get();
                    assert!(
                        rendered > 0 && rendered < 40,
                        "virtualized list must only materialize viewport/overscan rows, got {rendered}"
                    );
                    inbox.visible_cache.borrow().rebuilds
                })
            })
            .unwrap();

        // Simulate dragging #inbox-list-resize splitter.
        window
            .update(cx, |fixture, _, cx| {
                fixture.inbox.update(cx, |inbox, cx| {
                    inbox.state.list_width = 360.;
                    cx.notify();
                });
            })
            .unwrap();
        draw_full(window, cx);
        window
            .update(cx, |fixture, _, cx| {
                fixture.inbox.update(cx, |inbox, _| {
                    assert_eq!(
                        inbox.visible_cache.borrow().rebuilds,
                        rebuilds_before,
                        "resizing list pane must not rebuild visible_items cache"
                    );
                    let rendered = inbox.rendered_list_rows.get();
                    assert!(
                        rendered > 0 && rendered < 40,
                        "resizing list pane must stay virtualized, got {rendered}"
                    );
                });
            })
            .unwrap();

        // Simulate typing in the detail comment input.
        window
            .update(cx, |fixture, _, cx| {
                fixture.inbox.update(cx, |inbox, cx| {
                    inbox
                        .comment
                        .update(cx, |input, cx| input.set_text("Looks great!".into(), cx));
                });
            })
            .unwrap();
        draw_full(window, cx);
        window
            .update(cx, |fixture, _, cx| {
                fixture.inbox.update(cx, |inbox, _| {
                    assert_eq!(
                        inbox.visible_cache.borrow().rebuilds,
                        rebuilds_before,
                        "editing detail comment must not rebuild visible_items cache"
                    );
                    let rendered = inbox.rendered_list_rows.get();
                    assert!(
                        rendered > 0 && rendered < 40,
                        "editing detail comment must stay virtualized, got {rendered}"
                    );
                });
            })
            .unwrap();
    }

    #[gpui::test]
    fn source_change_resets_list_scroll_and_load_more_preserves_scroll(cx: &mut TestAppContext) {
        let mut items: Vec<Item> = (0..200)
            .map(|i| {
                // Match Inbox::refresh(), which keeps snapshot.items sorted newest-first.
                let rev = 200 - i;
                Item {
                    provider: "github".into(),
                    kind: "pr".into(),
                    state: "open".into(),
                    number: i + 1,
                    repo: "acme/natsu".into(),
                    title: format!("PR #{i}"),
                    updated_at: format!("2026-10-20T{:02}:{:02}:00Z", (rev / 60) % 24, rev % 60),
                    ..Default::default()
                }
            })
            .collect();
        for i in 0..10 {
            items.push(Item {
                provider: "linear".into(),
                identifier: format!("ENG-{i}"),
                title: format!("Linear issue {i}"),
                ..Default::default()
            });
        }

        let window = full_inbox_fixture(items, vec![], cx);

        // Scroll down in the GitHub list.
        window
            .update(cx, |fixture, _, cx| {
                fixture
                    .inbox
                    .update(cx, |inbox, _| inbox.list_scroll.scroll_by(px(3000.)));
            })
            .unwrap();
        draw_full(window, cx);

        let scrolled_ix = window
            .update(cx, |fixture, _, cx| {
                fixture.inbox.update(cx, |inbox, _| {
                    let top = inbox.list_scroll.logical_scroll_top().item_ix;
                    assert!(top > 15, "expected scrolled list index > 15, got {top}");
                    // Append older GitHub pages (earlier timestamps so they land after current items).
                    let mut older = model::GitHubPages::default();
                    older.items = (0..20)
                        .map(|i| Item {
                            provider: "github".into(),
                            kind: "issue".into(),
                            state: "open".into(),
                            number: 5000 + i,
                            repo: "acme/natsu".into(),
                            title: format!("Older #{i}"),
                            updated_at: format!("2026-09-01T00:{:02}:00Z", i),
                            ..Default::default()
                        })
                        .collect();
                    let generation = inbox.generation;
                    inbox.finish_more(generation, Ok(older));
                    top
                })
            })
            .unwrap();
        draw_full(window, cx);

        window
            .update(cx, |fixture, _, cx| {
                fixture.inbox.update(cx, |inbox, cx| {
                    assert_eq!(inbox.list_scroll.item_count(), 220);
                    let after_more = inbox.list_scroll.logical_scroll_top().item_ix;
                    assert!(
                        after_more >= scrolled_ix.saturating_sub(1),
                        "load_more should preserve scroll position (was {scrolled_ix}, got {after_more})"
                    );
                    // Switching source must reset scroll to top.
                    inbox.change_source("linear".into(), cx);
                });
            })
            .unwrap();
        draw_full(window, cx);

        window
            .update(cx, |fixture, _, cx| {
                fixture.inbox.update(cx, |inbox, _| {
                    assert_eq!(inbox.list_scroll.item_count(), 10);
                    assert_eq!(inbox.list_scroll.logical_scroll_top().item_ix, 0);
                });
            })
            .unwrap();
    }

    #[gpui::test]
    fn refresh_keeps_the_scroll_distance_when_items_arrive_or_move_to_the_front(
        cx: &mut TestAppContext,
    ) {
        let pr = |number: i64| Item {
            provider: "github".into(),
            kind: "pr".into(),
            state: "open".into(),
            number,
            repo: "acme/natsu".into(),
            title: format!("PR #{number}"),
            ..Default::default()
        };
        let window = full_inbox_fixture((1..=200).map(pr).collect(), vec![], cx);
        let scroll = |by: f32, cx: &mut TestAppContext| {
            window
                .update(cx, |f, _, cx| {
                    f.inbox
                        .update(cx, |inbox, _| inbox.list_scroll.scroll_by(px(by)))
                })
                .unwrap();
            draw_full(window, cx);
        };
        let refresh = |change: &dyn Fn(&mut Vec<Item>), cx: &mut TestAppContext| {
            window
                .update(cx, |f, _, cx| {
                    f.inbox.update(cx, |inbox, _| {
                        change(&mut inbox.snapshot.items);
                        inbox.snapshot_revision += 1;
                    })
                })
                .unwrap();
            draw_full(window, cx);
        };
        let top = |cx: &mut TestAppContext| {
            window
                .update(cx, |f, _, cx| {
                    f.inbox.read(cx).list_scroll.logical_scroll_top().item_ix
                })
                .unwrap()
        };
        // Scrolled away and back: a new item shows at the top.
        scroll(500., cx);
        scroll(-500., cx);
        refresh(&|items| items.insert(0, pr(900)), cx);
        assert_eq!(top(cx), 0);
        // An updated item moving to the front does not move the list.
        scroll(3000., cx);
        let before = top(cx);
        assert!(before > 15);
        refresh(
            &|items| {
                let moved = items.remove(100);
                items.insert(0, moved);
            },
            cx,
        );
        assert_eq!(top(cx), before);
    }

    #[test]
    #[ignore]
    fn bench_inbox_index_500_items_2000_sessions() {
        use natsu_core::session_groups::WorkItem;
        use std::hint::black_box;

        const I: usize = 500;
        const S: usize = 2000;
        const VIEWPORT: usize = 20;
        const ROUNDS: u32 = 200;

        let items: Vec<Item> = (0..I)
            .map(|i| Item {
                provider: "github".into(),
                kind: if i % 2 == 0 { "pr" } else { "issue" }.into(),
                state: "open".into(),
                number: (i + 1) as i64,
                repo: format!("acme/repo-{}", i % 10),
                title: format!("Work item #{i}: optimize inbox list rendering"),
                url: format!("https://github.com/acme/repo-{}/pull/{}", i % 10, i + 1),
                updated_at: format!(
                    "2026-10-{:02}T{:02}:{:02}:00Z",
                    1 + (i % 28),
                    (i / 60) % 24,
                    i % 60
                ),
                ..Default::default()
            })
            .collect();
        let sessions: Vec<Session> = (0..S)
            .map(|i| {
                make_session(
                    i as i64,
                    Some(WorkItem {
                        kind: if i % 2 == 0 { "pr" } else { "issue" }.into(),
                        repo: format!("acme/repo-{}", i % 10),
                        number: ((i % I) + 1) as u64,
                        url: format!(
                            "https://github.com/acme/repo-{}/pull/{}",
                            i % 10,
                            (i % I) + 1
                        ),
                        provider: None,
                        identifier: None,
                    }),
                )
            })
            .collect();

        // Baseline: linear related_sessions scan + Session clone across all I items
        let t0 = Instant::now();
        let mut baseline_total = 0usize;
        for _ in 0..10 {
            for item in &items {
                baseline_total += linear_related_sessions(&sessions, item).len();
            }
        }
        black_box(baseline_total);
        let baseline_scan_us = t0.elapsed().as_secs_f64() * 1e6 / 10.0;

        // Baseline: full Item clone across all I items
        let t1 = Instant::now();
        for _ in 0..ROUNDS {
            let cloned: Vec<Item> = items.clone();
            black_box(cloned);
        }
        let baseline_clone_us = t1.elapsed().as_secs_f64() * 1e6 / f64::from(ROUNDS);

        // Optimized: one-time SessionIndex build
        let t2 = Instant::now();
        let mut built = index::SessionIndex::default();
        for _ in 0..ROUNDS {
            built = index::SessionIndex::build(&sessions);
        }
        let index_build_us = t2.elapsed().as_secs_f64() * 1e6 / f64::from(ROUNDS);

        // Optimized: indexed full 500-item count query
        let t3 = Instant::now();
        let mut full_total = 0usize;
        for _ in 0..ROUNDS {
            for item in &items {
                full_total += built.count_for(item);
            }
        }
        black_box(full_total);
        let indexed_full_us = t3.elapsed().as_secs_f64() * 1e6 / f64::from(ROUNDS);

        // Optimized: indexed 20-row viewport count query
        let t4 = Instant::now();
        let mut vp_total = 0usize;
        for _ in 0..ROUNDS {
            for item in &items[..VIEWPORT] {
                vp_total += built.count_for(item);
            }
        }
        black_box(vp_total);
        let indexed_viewport_us = t4.elapsed().as_secs_f64() * 1e6 / f64::from(ROUNDS);

        // Optimized: VisibleItemsCache hit check (0 Item clones)
        let snapshot = Snapshot {
            items,
            ..Default::default()
        };
        let filters = model::Filters::default();
        let mut cache = index::VisibleItemsCache::default();
        cache.ensure(1, &snapshot, "github", &filters, &[], "");
        let t5 = Instant::now();
        for _ in 0..ROUNDS {
            cache.ensure(1, &snapshot, "github", &filters, &[], "");
            black_box(cache.entries.len());
        }
        let cache_hit_us = t5.elapsed().as_secs_f64() * 1e6 / f64::from(ROUNDS);

        eprintln!(
            "Inbox bench (I={I}, S={S}, viewport={VIEWPORT}):\n\
             - baseline linear session scan (500 rows): {baseline_scan_us:.1} us\n\
             - baseline full Item clone (500 rows):     {baseline_clone_us:.1} us\n\
             - SessionIndex one-time build (2000 sess): {index_build_us:.1} us\n\
             - SessionIndex count_for (500 rows):       {indexed_full_us:.1} us\n\
             - SessionIndex count_for (20 vp rows):     {indexed_viewport_us:.2} us\n\
             - VisibleItemsCache hit (0 Item clones):   {cache_hit_us:.3} us"
        );
    }

    fn test_item(provider: &str, kind: &str, state: &str, draft: bool, title: &str) -> Item {
        Item {
            provider: provider.into(),
            kind: kind.into(),
            state: state.into(),
            draft,
            number: 214,
            title: title.into(),
            ..Default::default()
        }
    }

    fn contrast_over(foreground: Hsla, background: Hsla) -> f32 {
        let fg = foreground.to_rgb();
        let bg = background.to_rgb();
        let blended = [
            fg.r * fg.a + bg.r * (1. - fg.a),
            fg.g * fg.a + bg.g * (1. - fg.a),
            fg.b * fg.a + bg.b * (1. - fg.a),
        ];
        let luminance = |rgb: [f32; 3]| {
            let linear = |v: f32| {
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(rgb[0]) + 0.7152 * linear(rgb[1]) + 0.0722 * linear(rgb[2])
        };
        let a = luminance(blended);
        let b = luminance([bg.r, bg.g, bg.b]);
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn status_icon_distinguishes_pr_states_and_preserves_issue_icons() {
        let open_pr = test_item("github", "pr", "open", false, "Open PR");
        let draft_pr = test_item("github", "pr", "open", true, "Draft PR");
        let merged_pr = test_item("github", "pr", "merged", false, "Merged PR");
        let closed_pr = test_item("github", "pr", "closed", false, "Closed PR");
        let gitlab_mr = test_item("gitlab", "pr", "merged", false, "GitLab MR");
        let open_issue = test_item("github", "issue", "open", false, "Open issue");
        let closed_issue = test_item("github", "issue", "closed", false, "Closed issue");

        assert_eq!(status_icon(&open_pr), "git-pull-request");
        assert_eq!(status_icon(&draft_pr), "git-pull-request-draft");
        assert_eq!(status_icon(&merged_pr), "git-merge");
        assert_eq!(status_icon(&closed_pr), "git-pull-request-closed");
        assert_eq!(status_icon(&gitlab_mr), "git-merge");
        assert_eq!(status_icon(&open_issue), "circle-dot");
        assert_eq!(status_icon(&closed_issue), "check-circle");
    }

    #[test]
    fn status_color_meets_contrast_in_light_and_dark_themes() {
        struct RestoreTheme;
        impl Drop for RestoreTheme {
            fn drop(&mut self) {
                crate::theme::configure(&crate::settings::Preferences::default(), false);
            }
        }
        let _restore = RestoreTheme;

        let items = [
            ("Open", test_item("github", "pr", "open", false, "Open PR")),
            ("Draft", test_item("github", "pr", "open", true, "Draft PR")),
            (
                "Merged",
                test_item("github", "pr", "merged", false, "Merged PR"),
            ),
            (
                "Closed",
                test_item("github", "pr", "closed", false, "Closed PR"),
            ),
        ];

        for theme in ["light", "dark"] {
            crate::theme::configure(
                &crate::settings::Preferences {
                    theme: theme.into(),
                    ..Default::default()
                },
                false,
            );
            let bg = background_base();
            for surface in [bg, bg.blend(content(0.05)), bg.blend(content(0.1))] {
                assert!(contrast_over(content(0.75), surface) >= 4.5);
                for (_, item) in &items {
                    assert!(contrast_over(status_color(item), surface) >= 3.);
                }
            }
            for (name, item) in &items {
                let fg = status_color(item);
                let ratio = contrast_over(fg, bg);
                assert!(
                    ratio >= 4.5,
                    "{theme} theme {name} status color contrast {ratio:.2}:1 is below 4.5:1 (fg={fg:?}, bg={bg:?})"
                );
            }
        }

        // Light and dark themes should select distinct hues for non-draft states.
        crate::theme::configure(
            &crate::settings::Preferences {
                theme: "light".into(),
                ..Default::default()
            },
            false,
        );
        let light_open = status_color(&items[0].1);
        let light_merged = status_color(&items[2].1);
        let light_closed = status_color(&items[3].1);

        crate::theme::configure(
            &crate::settings::Preferences {
                theme: "dark".into(),
                ..Default::default()
            },
            false,
        );
        assert_ne!(light_open, status_color(&items[0].1));
        assert_ne!(light_merged, status_color(&items[2].1));
        assert_ne!(light_closed, status_color(&items[3].1));
    }

    #[test]
    fn status_labels_and_item_aria_labels_are_localized() {
        use natsu_core::i18n::{Locale, locale, set_locale};

        struct RestoreLocale(Locale);
        impl Drop for RestoreLocale {
            fn drop(&mut self) {
                set_locale(self.0);
            }
        }
        let _restore = RestoreLocale(locale());

        let open_pr = test_item("github", "pr", "open", false, "Fix tide table");
        let draft_pr = test_item("github", "pr", "open", true, "WIP refactor");
        let merged_pr = test_item("github", "pr", "merged", false, "Ship icons");
        let closed_pr = test_item("github", "pr", "closed", false, "Old experiment");
        let gitlab_mr = test_item("gitlab", "pr", "merged", false, "Update CI");
        let closed_issue = test_item("github", "issue", "closed", false, "Bug report");

        set_locale(Locale::En);
        assert_eq!(status_label(&open_pr), "Open");
        assert_eq!(status_label(&draft_pr), "Draft");
        assert_eq!(status_label(&merged_pr), "Merged");
        assert_eq!(status_label(&closed_pr), "Closed");
        assert_eq!(
            item_aria_label(&merged_pr),
            "Ship icons, Pull request, Merged"
        );
        assert_eq!(
            item_aria_label(&gitlab_mr),
            "Update CI, Merge request, Merged"
        );
        assert_eq!(item_aria_label(&closed_issue), "Bug report, Issue, Closed");
        assert_eq!(
            list_row_meta(&merged_pr, ""),
            "Merged · Pull request · #214"
        );
        assert_eq!(
            list_row_meta(&open_pr, "Review requested"),
            "Open · Pull request · #214 · Review requested"
        );

        set_locale(Locale::ZhCn);
        assert_eq!(status_label(&open_pr), "开放中");
        assert_eq!(status_label(&draft_pr), "草稿");
        assert_eq!(status_label(&merged_pr), "已合并");
        assert_eq!(status_label(&closed_pr), "已关闭");
        assert_eq!(item_aria_label(&merged_pr), "Ship icons, 拉取请求, 已合并");
        assert_eq!(item_aria_label(&gitlab_mr), "Update CI, 合并请求, 已合并");
        assert_eq!(item_aria_label(&closed_issue), "Bug report, 议题, 已关闭");
        assert_eq!(list_row_meta(&merged_pr, ""), "已合并 · 拉取请求 · #214");
    }

    #[test]
    fn session_index_matches_linear_and_jira_by_identifier_and_url() {
        let mut linear_item = test_item("linear", "issue", "open", false, "Fix auth");
        linear_item.id = "lin-1".into();
        linear_item.repo = "ENG".into();
        linear_item.identifier = "ENG-123".into();
        linear_item.url = "https://linear.app/acme/issue/ENG-123/fix-auth".into();

        let mut jira_item = test_item("jira", "issue", "open", false, "Billing bug");
        jira_item.id = "jira-1".into();
        jira_item.repo = "PROJ".into();
        jira_item.identifier = "PROJ-45".into();
        jira_item.url = "https://acme.atlassian.net/browse/PROJ-45".into();

        let sessions = vec![
            Session {
                id: 101,
                provider: "codex".into(),
                provider_id: None,
                cwd: "/repo".into(),
                title: "Linear session".into(),
                has_messages: true,
                updated_at: 10,
                pinned: false,
                work_item: Some(natsu_core::session_groups::WorkItem {
                    kind: "issue".into(),
                    repo: "acme".into(),
                    number: 123,
                    url: "https://linear.app/acme/issue/ENG-123".into(),
                    provider: Some("linear".into()),
                    identifier: Some("ENG-123".into()),
                }),
                archived: false,
            },
            Session {
                id: 202,
                provider: "claude".into(),
                provider_id: None,
                cwd: "/repo".into(),
                title: "Jira session".into(),
                has_messages: true,
                updated_at: 20,
                pinned: false,
                work_item: Some(natsu_core::session_groups::WorkItem {
                    kind: "issue".into(),
                    repo: "PROJ".into(),
                    number: 45,
                    url: "https://acme.atlassian.net/browse/PROJ-45".into(),
                    provider: Some("jira".into()),
                    identifier: Some("PROJ-45".into()),
                }),
                archived: false,
            },
        ];

        let index = index::SessionIndex::build(&sessions);
        let linear_matches = index.indices_for(&linear_item);
        assert_eq!(linear_matches.len(), 1);
        assert_eq!(sessions[linear_matches[0]].id, 101);

        let jira_matches = index.indices_for(&jira_item);
        assert_eq!(jira_matches.len(), 1);
        assert_eq!(sessions[jira_matches[0]].id, 202);
    }

    #[gpui::test]
    fn worktree_dialog_prefills_branch_and_create_draft_persists_on_reopen(
        cx: &mut TestAppContext,
    ) {
        let dir = std::env::temp_dir().join(format!(
            "natsu-inbox-wt-draft-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let project = dir.clone();
        let mut linear_item = test_item("linear", "issue", "open", false, "Ship worktrees");
        linear_item.id = "lin-wt-1".into();
        linear_item.repo = "ENG".into();
        linear_item.team_id = "team-eng".into();
        linear_item.identifier = "ENG-77".into();
        linear_item.branch_name = Some("alice/eng-77-ship-worktrees".into());
        linear_item.project_path = project.to_string_lossy().into_owned();

        let window = fixture(cx);
        window
            .update(cx, |fixture, _, cx| {
                fixture.inbox.update(cx, |view, cx| {
                    view.projects = vec![project.clone()];
                    view.start_project = project.clone();
                    view.upsert_item(linear_item.clone(), cx);
                    view.selected = Some(linear_item.key());
                    view.open_worktree_dialog(cx);
                    let dialog = view
                        .worktree_dialog
                        .as_ref()
                        .expect("worktree dialog should open");
                    assert_eq!(
                        dialog.branch.read(cx).content,
                        "alice/eng-77-ship-worktrees"
                    );
                    assert_eq!(dialog.project, project);
                    view.worktree_dialog = None;

                    view.snapshot.connections.insert(
                        "linear".into(),
                        model::Status {
                            connected: true,
                            ..Default::default()
                        },
                    );
                    view.open_create_issue(cx);
                    assert!(view.create_open);
                    view.create_title.update(cx, |input, cx| {
                        input.set_text("Draft issue title".into(), cx);
                    });
                    view.create_open = false;
                    view.open_create_issue(cx);
                    assert!(view.create_open);
                    assert_eq!(view.create_title.read(cx).content, "Draft issue title");
                });
            })
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
