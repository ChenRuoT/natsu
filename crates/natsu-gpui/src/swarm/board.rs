//! SwarmBoard.tsx: who is in the swarm, what they said, and the few actions a
//! person takes on it (merge, retire, +20 turns, post). Everything else is
//! the agents' to decide.
use super::card::{SwarmCard, SwarmCommand, quiet_button};
use super::selection::mention_style;
use super::{Tip, author_color};
use crate::input::{self, Input};
use crate::theme::{content, provider_icon};
use gpui::{
    AnyElement, Context, Entity, FontWeight, Role, ScrollHandle, SharedString, Task, Window, div,
    prelude::*, px,
};
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::swarm::{
    ALL, LEAD, MemberState, SwarmMember, SwarmPost, SwarmRun, SwarmStatus, USER, busy, jump_target,
    live, mention_segments, read_only, remaining_turns, rounds, shared_folder,
};
use std::collections::HashSet;
use std::time::Duration;

/// The board's own state inside the card.
pub(crate) struct Board {
    pub(super) frame: crate::popover::AnchorSlot,
    /// Show only posts from or to this member.
    pub(crate) filter: String,
    pub(crate) recipient: String,
    recipients_open: bool,
    pub(crate) draft: Entity<Input>,
    pub(crate) pending: bool,
    /// The post a jump landed on, highlighted for 1.6 s.
    pub(crate) flash: Option<u32>,
    flash_task: Option<Task<()>>,
    /// Long posts the user unfolded.
    open_posts: HashSet<u32>,
    scroll: ScrollHandle,
    /// The post number of each row in the list, separators as `None`.
    rows: Vec<Option<u32>>,
    pending_jump: Option<u32>,
}

impl Board {
    pub(crate) fn new(cx: &mut Context<SwarmCard>) -> Self {
        let draft = cx.new(|cx| {
            let mut input = Input::field(
                tr("Post to the board"),
                tr("Post to the board…"),
                content(0.35),
                cx,
            );
            input.set_font_size(12.);
            input.set_max_chars(20_000);
            input
        });
        cx.subscribe(
            &draft,
            |this: &mut SwarmCard, _, _: &input::Submitted, cx| this.submit_post(cx),
        )
        .detach();
        Self {
            frame: Default::default(),
            filter: String::new(),
            recipient: LEAD.into(),
            recipients_open: false,
            draft,
            pending: false,
            flash: None,
            flash_task: None,
            open_posts: HashSet::new(),
            scroll: ScrollHandle::new(),
            rows: Vec::new(),
            pending_jump: None,
        }
    }
}

/// SwarmBoard's STATE labels.
pub(crate) fn state_label(state: MemberState) -> &'static str {
    match state {
        MemberState::Idle => tr("Idle"),
        MemberState::Running => tr("Working"),
        MemberState::Stopping => tr("Stopping"),
        MemberState::Merging => tr("Merging"),
        MemberState::Stopped => tr("Stopped"),
        MemberState::Retired => tr("Retired"),
    }
}

/// An author or recipient as the board names it.
pub(crate) fn label(name: &str) -> String {
    match name {
        LEAD => tr("Lead").into(),
        USER => tr("You").into(),
        ALL => tr("All members").into(),
        other => other.into(),
    }
}

/// `minutes(ms)`: "12m" or "1h 5m".
pub(crate) fn minutes(ms: i64) -> String {
    let total = (ms.max(0) as f64 / 60_000.).round() as i64;
    if total < 60 {
        format!("{total}m")
    } else {
        format!("{}h {}m", total / 60, total % 60)
    }
}

/// Elapsed duration for the board meter: frozen once a run finishes or stops
/// (falling back to the last post for legacy runs without `ended_at`).
pub(crate) fn elapsed_ms(run: &SwarmRun, now: i64) -> Option<i64> {
    match run.status {
        SwarmStatus::Finished | SwarmStatus::Stopped => {
            let end = run
                .ended_at
                .or_else(|| run.posts.iter().map(|post| post.at).max())?;
            Some((end - run.started_at).max(0))
        }
        SwarmStatus::Active | SwarmStatus::Paused => Some((now - run.started_at).max(0)),
    }
}

/// Posts the member filter keeps: from or to the member, or to everyone.
pub(crate) fn filtered<'a>(run: &'a SwarmRun, filter: &str) -> Vec<&'a SwarmPost> {
    run.posts
        .iter()
        .filter(|post| {
            filter.is_empty()
                || post.from == filter
                || post.to.iter().any(|to| to == filter || to == ALL)
        })
        .collect()
}

/// A post starts folded past 600 characters or 10 lines.
pub(crate) fn long_post(text: &str) -> bool {
    text.encode_utf16().count() > 600 || text.split('\n').count() > 10
}

/// Whether the user may bring this member's checkout into the lead's now.
pub(crate) fn mergeable(run: &SwarmRun, member: &SwarmMember) -> bool {
    run.status == SwarmStatus::Active
        && !shared_folder(run)
        && !read_only(member)
        && member.workspace.is_some()
        && !busy(member)
        && live(member)
}

/// Raise the budget from the board once fewer than two rounds of turns remain.
pub(crate) fn offers_more_turns(run: &SwarmRun) -> bool {
    run.status == SwarmStatus::Active && remaining_turns(run) < run.limits.active * 2
}

fn board_height(viewport: f32, narrow: bool) -> f32 {
    (viewport * 0.31 - if narrow { 80. } else { 0. }).clamp(96., 320.)
}

/// Turns are a budget, not a completion estimate. Use the same threshold as +20.
fn budget(run: &SwarmRun) -> impl IntoElement {
    let fraction = run.turns as f32 / run.limits.turns.max(1) as f32;
    let color = if offers_more_turns(run) || remaining_turns(run) == 0 {
        crate::theme::warning_ink()
    } else {
        super::glacier(1.)
    };
    div()
        .w(px(64.))
        .h(px(5.))
        .rounded_full()
        .bg(content(0.1))
        .overflow_hidden()
        .child(
            div()
                .w(gpui::relative(fraction.clamp(0., 1.)))
                .h_full()
                .rounded_full()
                .bg(color),
        )
}

fn dot(state: MemberState) -> gpui::Hsla {
    match state {
        MemberState::Idle => content(0.25),
        MemberState::Running | MemberState::Merging => super::glacier(1.),
        MemberState::Stopping => content(0.4),
        MemberState::Stopped => super::amber(1.),
        MemberState::Retired => content(0.15),
    }
}

impl SwarmCard {
    /// Show a post, clearing a member filter that hides it, and flash it.
    pub(crate) fn jump(&mut self, n: u32, cx: &mut Context<Self>) {
        let Some(run) = &self.run else { return };
        let board = &mut self.board;
        if let Some(target) = run.posts.iter().find(|post| post.n == n)
            && !board.filter.is_empty()
            && target.from != board.filter
            && !target.to.iter().any(|to| *to == board.filter || to == ALL)
        {
            board.filter.clear();
        }
        board.flash = Some(n);
        board.pending_jump = Some(n);
        board.flash_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1600))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.board.flash == Some(n) {
                    this.board.flash = None;
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    pub(crate) fn submit_post(&mut self, cx: &mut Context<Self>) {
        let Some(run) = &self.run else { return };
        let active = run.status == SwarmStatus::Active;
        let reopen = matches!(run.status, SwarmStatus::Finished | SwarmStatus::Stopped);
        let text = self.board.draft.read(cx).content.trim().to_owned();
        if self.board.pending || text.is_empty() || !(active || reopen) {
            return;
        }
        let (id, to) = (run.id.clone(), vec![self.board.recipient.clone()]);
        self.board.pending = true;
        self.board
            .draft
            .update(cx, |input, cx| input.set_text(String::new(), cx));
        self.command(
            if active {
                SwarmCommand::Post { run: id, to, text }
            } else {
                SwarmCommand::Reopen { run: id, to, text }
            },
            cx,
        );
    }

    fn mention(
        &self,
        id: SharedString,
        text: String,
        target: Option<u32>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let base = div()
            .id(id)
            .font_weight(FontWeight::MEDIUM)
            .text_color(super::glacier(1.))
            .child(text);
        match target {
            None => base.tip(tr("No post to show yet")).into_any_element(),
            Some(n) => base
                .role(Role::Link)
                .aria_label(tr_fmt("Go to post #{n}", &[("n", &n)]))
                .cursor_pointer()
                .hover(|s| s.underline())
                .tip(tr_fmt("Go to post #{n}", &[("n", &n)]))
                .tab_index(0)
                .focus_visible(crate::theme::focus_ring)
                .on_click(cx.listener(move |this, _, _, cx| this.jump(n, cx)))
                .into_any_element(),
        }
    }

    fn post_text(
        &self,
        post: &SwarmPost,
        handles: &HashSet<String>,
        run: &SwarmRun,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let long = long_post(&post.text);
        let open = self.board.open_posts.contains(&post.n);
        let n = post.n;
        let from = post.from.clone();
        let folded = long && !open;
        // Folded posts keep their first lines; the full text is one click away.
        let shown: String = if folded {
            post.text.lines().take(6).collect::<Vec<_>>().join("\n")
        } else {
            post.text.clone()
        };
        // One selectable text; mentions keep their colour and still jump.
        let mut text = String::with_capacity(shown.len());
        let mut highlights = Vec::new();
        let mut links = Vec::new();
        for segment in mention_segments(&shown, handles) {
            let range = text.len()..text.len() + segment.text.len();
            text.push_str(&segment.text);
            if let Some(name) = segment.mention {
                let target = (name != ALL && name != from)
                    .then(|| jump_target(&run.posts, &name, n))
                    .flatten();
                highlights.push((range.clone(), mention_style(target.is_some())));
                if let Some(target) = target {
                    links.push((range, target));
                }
            }
        }
        div()
            .mt_1()
            .child(
                div()
                    .debug_selector(move || format!("swarm-post-text-{n}"))
                    .w_full()
                    .text_size(px(12.))
                    .line_height(px(20.))
                    .text_color(content(0.8))
                    .when(folded, |d| d.max_h(px(120.)).overflow_hidden())
                    .child(self.selectable(format!("post-{n}"), text, highlights, links, cx)),
            )
            .when(long, |d| {
                let count = post.text.encode_utf16().count();
                d.child(
                    crate::focus_nav::focusable_row(("swarm-post-fold", n as usize))
                        .role(Role::Button)
                        .aria_expanded(open)
                        .cursor_pointer()
                        .mt(px(2.))
                        .text_size(px(11.))
                        .text_color(content(0.45))
                        .hover(|s| s.text_color(content(0.75)))
                        .child(if open {
                            tr("Show less").to_owned()
                        } else {
                            tr_fmt("Show all · {n} characters", &[("n", &count)])
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.board.open_posts.remove(&n) {
                                this.board.open_posts.insert(n);
                            }
                            cx.notify();
                        })),
                )
            })
            .into_any_element()
    }

    fn member_entry(
        &self,
        run: &SwarmRun,
        ix: usize,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entry = &run.members[ix];
        let selected = self.board.filter == entry.name;
        let active = run.status == SwarmStatus::Active;
        let name = entry.name.clone();
        let model = crate::pickers::cached_model_name(
            natsu_core::provider::Kind::from_id(&entry.harness),
            super::catalog::native_model(&entry.harness, &entry.model).as_deref(),
        );
        let scope = if read_only(entry) {
            tr("Read-only").to_owned()
        } else {
            tr_fmt("Writes {files}", &[("files", &entry.files.join(", "))])
        };
        let watches = if entry.watches.is_empty() {
            String::new()
        } else {
            tr_fmt(
                " · Watches {names}",
                &[("names", &entry.watches.join(", "))],
            )
        };
        let mut actions: Vec<AnyElement> = Vec::new();
        if active && live(entry) {
            if mergeable(run, entry) {
                let (id, member) = (run.id.clone(), name.clone());
                actions.push(
                    quiet_button(("swarm-merge", ix), tr("Merge"), !self.board.pending)
                        .h(px(24.))
                        .px_2()
                        .tip(tr("Bring this member's checkout into the lead's"))
                        .child(tr("Merge"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.command(
                                SwarmCommand::Act {
                                    run: id.clone(),
                                    action: "merge".into(),
                                    input: serde_json::json!({"member": member}),
                                },
                                cx,
                            )
                        }))
                        .into_any_element(),
                );
            }
            if !busy(entry) {
                let (id, member) = (run.id.clone(), name.clone());
                actions.push(
                    quiet_button(("swarm-retire", ix), tr("Retire"), !self.board.pending)
                        .h(px(24.))
                        .px_2()
                        .child(tr("Retire"))
                        .tab_index(0)
                        .focus_visible(crate::theme::focus_ring)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.command(
                                SwarmCommand::Act {
                                    run: id.clone(),
                                    action: "retire".into(),
                                    input: serde_json::json!({"member": member}),
                                },
                                cx,
                            )
                        }))
                        .into_any_element(),
                );
            }
        }
        let color = author_color(&run.members, &entry.name);
        let run_id = run.id.clone();
        let session_id = entry.session_id.clone();
        let open = tr_fmt("Open {name}’s conversation", &[("name", &name)]);
        let filter = if selected {
            tr("Clear filter").to_owned()
        } else {
            tr_fmt("Show posts from or to {name}", &[("name", &name)])
        };
        div()
            .min_w_0()
            .flex_shrink_0()
            .rounded_md()
            .when(selected, |d| d.bg(crate::right_panel::selection()))
            .when(!selected, |d| d.hover(|s| s.bg(content(0.05))))
            .child(
                div()
                    .id(("swarm-board-member", ix))
                    .debug_selector(move || format!("swarm-board-member-{ix}"))
                    .tip(format!(
                        "{open} · {} · {model} · {scope}{watches}",
                        entry.role
                    ))
                    .role(Role::Button)
                    .aria_label(format!(
                        "{open} · {} · {} · {model} · {scope}{watches}",
                        state_label(entry.state),
                        entry.role
                    ))
                    .cursor_pointer()
                    .w_full()
                    .min_w_0()
                    .px_2()
                    .py_1()
                    .line_height(px(15.))
                    .tab_index(0)
                    .focus_visible(crate::theme::focus_ring)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(SwarmCommand::OpenMember {
                            run: run_id.clone(),
                            session_id: session_id.clone(),
                        });
                    }))
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .size(px(6.))
                                    .flex_shrink_0()
                                    .rounded_full()
                                    .bg(dot(entry.state)),
                            )
                            .child(
                                div()
                                    .id(("swarm-board-name", ix))
                                    .debug_selector(move || format!("swarm-board-name-{ix}"))
                                    .role(Role::Button)
                                    .aria_label(filter.clone())
                                    .aria_toggled(if selected {
                                        gpui::Toggled::True
                                    } else {
                                        gpui::Toggled::False
                                    })
                                    .tip(filter)
                                    .cursor_pointer()
                                    .hover(|s| s.underline())
                                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .tab_index(0)
                                    .focus_visible(crate::theme::focus_ring)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        if this.board.filter == name {
                                            this.board.filter.clear();
                                        } else {
                                            this.board.filter.clone_from(&name);
                                        }
                                        cx.notify();
                                    }))
                                    .truncate()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .when(live(entry), |d| {
                                        d.text_color(color.unwrap_or(content(0.8)))
                                    })
                                    .when(!live(entry), |d| {
                                        d.text_color(content(0.4)).line_through()
                                    })
                                    .child(entry.name.clone()),
                            )
                            .child(
                                div()
                                    .ml_auto()
                                    .flex_shrink_0()
                                    .text_size(px(11.))
                                    .text_color(if entry.state == MemberState::Stopped {
                                        crate::theme::warning_ink()
                                    } else {
                                        content(0.55)
                                    })
                                    .child(state_label(entry.state)),
                            ),
                    )
                    .when(!narrow, |d| {
                        d.child(
                            div()
                                .pl_3()
                                .truncate()
                                .text_size(px(11.))
                                .text_color(content(0.55))
                                .child(entry.role.clone()),
                        )
                    })
                    .child(
                        div()
                            .pl_3()
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap_1()
                            .text_size(px(11.))
                            .text_color(content(0.5))
                            .child(provider_icon(&entry.harness, 12.))
                            .child(div().truncate().child(if narrow {
                                format!("{} · {scope}", entry.role)
                            } else {
                                format!("{model} · {scope}{watches}")
                            })),
                    )
                    .when_some(
                        (entry.state == MemberState::Stopped)
                            .then(|| entry.note.clone())
                            .flatten(),
                        |d, note| {
                            d.child(
                                div()
                                    .mt(px(2.))
                                    .pl_3()
                                    .text_size(px(11.))
                                    .line_height(px(16.))
                                    .text_color(super::amber(0.9))
                                    .child(note),
                            )
                        },
                    ),
            )
            .when(!actions.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .gap(px(2.))
                        .px(px(6.))
                        .pb(px(6.))
                        .pl_4()
                        .children(actions),
                )
            })
            .into_any_element()
    }

    fn post_row(
        &self,
        run: &SwarmRun,
        post: &SwarmPost,
        handles: &HashSet<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let color = author_color(&run.members, &post.from);
        let flash = self.board.flash == Some(post.n);
        let n = post.n;
        let mut recipients: Vec<AnyElement> = Vec::new();
        if post.to.is_empty() {
            recipients.push(tr("Board").into_any_element());
        }
        for (position, name) in post.to.iter().enumerate() {
            if position > 0 {
                recipients.push(", ".into_any_element());
            }
            let target = (name != ALL && *name != post.from)
                .then(|| jump_target(&run.posts, name, n))
                .flatten();
            recipients.push(self.mention(
                SharedString::from(format!("swarm-to-{n}-{position}")),
                label(name),
                target,
                cx,
            ));
        }
        div()
            .id(("swarm-post", n as usize))
            .debug_selector(move || format!("swarm-post-{n}"))
            .my_1()
            .rounded_r_md()
            .border_l_2()
            .border_color(color.map_or(content(0.3), |mut c| {
                c.a = 0.55;
                c
            }))
            .when(flash, |d| d.bg(super::glacier(0.14)))
            .py(px(6.))
            .pr_2()
            .pl(px(10.))
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .text_size(px(11.))
                    .text_color(content(0.45))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color.unwrap_or(content(0.8)))
                            .child(label(&post.from)),
                    )
                    .child("→")
                    .child(div().flex().min_w_0().truncate().children(recipients))
                    .when(post.quiet, |d| {
                        d.child(
                            div()
                                .id(("swarm-post-quiet", n as usize))
                                .tip(tr("Read at the next turn; does not wake"))
                                .child(tr("· quiet")),
                        )
                    })
                    .child(div().ml_auto().child(format!(
                        "#{n} · {}",
                        natsu_core::response::local_clock(post.at.max(0) as u64)
                    ))),
            )
            .child(self.post_text(post, handles, run, cx))
            .into_any_element()
    }

    pub(super) fn board_controls(&self, run: &SwarmRun, cx: &mut Context<Self>) -> AnyElement {
        let active = run.status == SwarmStatus::Active;
        let show = self.show_board;
        let toggle = if show {
            tr("Hide board")
        } else {
            tr("Show board")
        };
        let working = run
            .members
            .iter()
            .filter(|m| m.state == MemberState::Running)
            .count();
        let now = natsu_core::time::now_ms() as i64;
        let mut meter: Vec<AnyElement> = vec![
            quiet_button("swarm-board-toggle", toggle, true)
                .debug_selector(|| "swarm-board-toggle".into())
                .aria_expanded(show)
                .px_1()
                .h(px(24.))
                .text_color(content(0.8))
                .child(crate::theme::icon(
                    if show {
                        "chevron-down"
                    } else {
                        "chevron-right"
                    },
                    14.,
                ))
                .child(toggle)
                .tab_index(0)
                .focus_visible(crate::theme::focus_ring)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.show_board = !this.show_board;
                    cx.notify();
                }))
                .into_any_element(),
            tr_fmt(
                "Turn {used}/{limit}",
                &[("used", &run.turns), ("limit", &run.limits.turns)],
            )
            .into_any_element(),
            budget(run).into_any_element(),
            if working > 0 {
                tr_fmt("{n} working", &[("n", &working)])
            } else {
                tr("None working").to_owned()
            }
            .into_any_element(),
            "·".into_any_element(),
            tr_fmt("{n} posts", &[("n", &run.posts.len())]).into_any_element(),
        ];
        if let Some(ms) = elapsed_ms(run, now) {
            meter.push("·".into_any_element());
            meter.push(minutes(ms).into_any_element());
        }
        if active && let Some(reading) = cx.try_global::<crate::resource_pressure::LatestMemory>() {
            let text = reading.label();
            if !text.is_empty() {
                meter.push(
                    div()
                        .id("swarm-memory")
                        .debug_selector(|| "swarm-memory".into())
                        .when(reading.high(), |d| d.text_color(super::amber(1.)))
                        .child(format!("· {text}"))
                        .into_any_element(),
                );
            }
        }
        if shared_folder(run) {
            meter.push(
                div()
                    .id("swarm-shared-folder")
                    .tip(tr("Not a Git repository with a commit: writers edit the lead's folder directly, each in its own files"))
                    .child(tr("· Shared folder"))
                    .into_any_element(),
            );
        }
        if active && remaining_turns(run) == 0 {
            meter.push(
                div()
                    .text_color(super::amber(1.))
                    .child(tr("· Budget spent"))
                    .into_any_element(),
            );
        }
        if offers_more_turns(run) {
            let id = run.id.clone();
            meter.push(
                quiet_button("swarm-extend", tr("+20 turns"), !self.board.pending)
                    .ml_auto()
                    .h(px(20.))
                    .px(px(6.))
                    .tip(tr("Raise the turn budget"))
                    .child(tr("+20 turns"))
                    .tab_index(0)
                    .focus_visible(crate::theme::focus_ring)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.command(
                            SwarmCommand::Extend {
                                run: id.clone(),
                                turns: 20,
                            },
                            cx,
                        )
                    }))
                    .into_any_element(),
            );
        }
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_2()
            .gap_y_1()
            .px_2()
            .py_1()
            .border_t_1()
            .border_color(crate::right_panel::stroke())
            .font_features(crate::right_panel::tabular())
            .text_size(px(11.))
            .text_color(content(0.6))
            .children(meter)
            .into_any_element()
    }

    pub(super) fn render_board(
        &mut self,
        run: &SwarmRun,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = run.status == SwarmStatus::Active;
        let can_continue = matches!(run.status, SwarmStatus::Finished | SwarmStatus::Stopped);
        let width = self
            .board
            .frame
            .get()
            .map_or(560., |b| b.size.width.as_f32());
        let narrow = width < 560.;
        let columns = if width < 330. {
            1
        } else if width < 500. {
            2
        } else {
            3
        };
        let height = board_height(window.viewport_size().height.as_f32(), narrow);
        let handles: HashSet<String> = [LEAD.to_owned(), ALL.to_owned()]
            .into_iter()
            .chain(run.members.iter().map(|m| m.name.clone()))
            .collect();
        let round_of = rounds(&run.posts);
        let posts = filtered(run, &self.board.filter);
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut row_posts: Vec<Option<u32>> = Vec::new();
        for (index, post) in posts.iter().enumerate() {
            let round = round_of.get(post.n as usize - 1).copied().unwrap_or(1);
            let opens =
                index == 0 || round_of.get(posts[index - 1].n as usize - 1).copied() != Some(round);
            if opens {
                let size = posts[index..]
                    .iter()
                    .take_while(|post| {
                        round_of.get(post.n as usize - 1).copied().unwrap_or(1) == round
                    })
                    .count();
                rows.push(
                    div()
                        .id(SharedString::from(format!("swarm-round-{round}")))
                        .role(Role::Group)
                        .aria_label(tr_fmt("Round {n}", &[("n", &round)]))
                        .flex()
                        .items_center()
                        .gap_2()
                        .pt_3()
                        .pb_1()
                        .text_size(px(10.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(content(0.4))
                        .child(tr_fmt("ROUND {n}", &[("n", &round)]))
                        .child(div().h(px(1.)).flex_1().bg(content(0.1)))
                        .child(if size == 1 {
                            tr_fmt("{n} post", &[("n", &size)])
                        } else {
                            tr_fmt("{n} posts", &[("n", &size)])
                        })
                        .into_any_element(),
                );
                row_posts.push(None);
            }
            rows.push(self.post_row(run, post, &handles, cx));
            row_posts.push(Some(post.n));
        }
        if let Some(n) = self.board.pending_jump.take()
            && let Some(ix) = row_posts.iter().position(|row| *row == Some(n))
        {
            self.board.scroll.scroll_to_item(ix);
        }
        self.board.rows = row_posts;
        let empty = posts.is_empty().then(|| {
            div()
                .px_3()
                .py_3()
                .text_size(px(12.))
                .text_color(content(0.45))
                .child(if self.board.filter.is_empty() {
                    tr("No posts yet").to_owned()
                } else {
                    tr_fmt(
                        "No posts from or to {name}",
                        &[("name", &self.board.filter)],
                    )
                })
        });
        let members: Vec<_> = (0..run.members.len())
            .map(|ix| self.member_entry(run, ix, narrow, cx))
            .collect();
        let composer = (active || can_continue).then(|| self.post_box(run, can_continue, cx));
        div()
            .id("swarm-board")
            .aria_label(tr("Swarm board"))
            .when_some(
                (run.status == SwarmStatus::Paused)
                    .then(|| run.error.clone())
                    .flatten(),
                |d, error| {
                    d.child(
                        div()
                            .id("swarm-pause-reason")
                            .max_h(px(64.))
                            .overflow_y_scroll()
                            .bg(crate::theme::warning_ink().opacity(0.07))
                            .px_3()
                            .py_1()
                            .text_size(px(12.))
                            .line_height(px(20.))
                            .text_color(super::amber(1.))
                            .child(tr_fmt("Paused: {error}", &[("error", &error)])),
                    )
                },
            )
            .child(
                div()
                    .flex()
                    .when(narrow, |d| d.flex_col())
                    .min_w_0()
                    .border_t_1()
                    .border_color(crate::right_panel::stroke())
                    .child(
                        div()
                            .id("swarm-board-members")
                            .debug_selector(|| "swarm-board-members".into())
                            .aria_label(tr("Members"))
                            .flex_shrink_0()
                            .flex()
                            .gap(px(2.))
                            .p_1()
                            .border_color(crate::right_panel::stroke())
                            .map(|d| {
                                if narrow {
                                    d.w_full()
                                        .grid()
                                        .grid_cols(columns)
                                        .max_h(px(96.))
                                        .overflow_y_scroll()
                                        .border_b_1()
                                } else {
                                    d.w(px(184.))
                                        .flex_col()
                                        .max_h(px(height))
                                        .overflow_y_scroll()
                                        .border_r_1()
                                }
                            })
                            .children(members),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .map(|d| if narrow { d.w_full() } else { d.flex_1() })
                            .when(!self.board.filter.is_empty(), |d| {
                                d.child(
                                    quiet_button("swarm-clear-filter", tr("Clear filter"), true)
                                        .debug_selector(|| "swarm-clear-filter".into())
                                        .text_color(content(0.85))
                                        .child(crate::theme::icon("x", 12.))
                                        .child(tr("Clear filter"))
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .child(format!("@{}", self.board.filter)),
                                        )
                                        .tab_index(0)
                                        .focus_visible(crate::theme::focus_ring)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.board.filter.clear();
                                            cx.notify();
                                        })),
                                )
                            })
                            .child(
                                div()
                                    .id("swarm-posts")
                                    .debug_selector(|| "swarm-posts".into())
                                    .aria_label(tr("Posts"))
                                    .max_h(px(if self.board.filter.is_empty() {
                                        height
                                    } else {
                                        height - 28.
                                    }))
                                    .overflow_y_scroll()
                                    .track_scroll(&self.board.scroll)
                                    .px_3()
                                    .children(rows),
                            )
                            .children(empty),
                    ),
            )
            .children(composer)
            .into_any_element()
    }

    fn post_box(
        &mut self,
        run: &SwarmRun,
        can_continue: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pending = self.board.pending;
        let mut options = vec![LEAD.to_owned(), ALL.to_owned()];
        options.extend(
            run.members
                .iter()
                .filter(|m| live(m))
                .map(|m| m.name.clone()),
        );
        if !options.contains(&self.board.recipient) {
            self.board.recipient = LEAD.into();
        }
        self.board.draft.update(cx, |input, cx| {
            input.set_placeholder(
                if can_continue {
                    tr("Continue this swarm…")
                } else {
                    tr("Post to the board…")
                },
                cx,
            )
        });
        let has_text = !self.board.draft.read(cx).content.trim().is_empty();
        let open = self.board.recipients_open;
        let choices = open.then(|| {
            div().flex().flex_wrap().gap_1().px_2().pt(px(6.)).children(
                options.iter().enumerate().map(|(ix, name)| {
                    let chosen = *name == self.board.recipient;
                    let name = name.clone();
                    div()
                        .id(("swarm-recipient", ix))
                        .role(Role::RadioButton)
                        .aria_selected(chosen)
                        .aria_label(label(&name))
                        .cursor_pointer()
                        .h(px(22.))
                        .px_2()
                        .flex()
                        .items_center()
                        .rounded_md()
                        .text_size(px(11.))
                        .text_color(content(if chosen { 1. } else { 0.6 }))
                        .bg(content(if chosen { 0.12 } else { 0.05 }))
                        .hover(|s| s.bg(content(0.1)))
                        .child(label(&name))
                        .tab_index(0)
                        .focus_visible(crate::theme::focus_ring)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.board.recipient = name.clone();
                            this.board.recipients_open = false;
                            cx.notify();
                        }))
                }),
            )
        });
        div()
            .border_t_1()
            .border_color(content(0.08))
            .children(choices)
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(px(6.))
                    .px_2()
                    .py(px(6.))
                    .child(
                        div()
                            .id("swarm-recipient")
                            .role(Role::ComboBox)
                            .aria_label(tr("Recipient"))
                            .aria_expanded(open)
                            .cursor_pointer()
                            .h(px(28.))
                            .max_w(px(160.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_1()
                            .px(px(6.))
                            .rounded_md()
                            .bg(content(0.05))
                            .hover(|s| s.bg(content(0.1)))
                            .text_size(px(11.))
                            .text_color(content(0.7))
                            .child(div().truncate().child(label(&self.board.recipient)))
                            .child(crate::theme::icon("chevron-down", 10.))
                            .tab_index(0)
                            .focus_visible(crate::theme::focus_ring)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.board.recipients_open = !this.board.recipients_open;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(28.))
                            .flex()
                            .items_center()
                            .px_2()
                            .rounded_md()
                            .border_1()
                            .border_color(content(0.12))
                            .text_color(content(1.))
                            .child(self.board.draft.clone()),
                    )
                    .child(
                        div()
                            .id("swarm-post-submit")
                            .role(Role::Button)
                            .aria_label(if can_continue {
                                tr("Continue")
                            } else {
                                tr("Post")
                            })
                            .h(px(28.))
                            .px(px(10.))
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .rounded_md()
                            .text_size(px(11.))
                            .font_weight(FontWeight::MEDIUM)
                            .bg(content(1.))
                            .text_color(crate::theme::background_base())
                            .when(pending || !has_text, |d| d.opacity(0.35))
                            .when(!pending && has_text, |d| {
                                d.cursor_pointer().hover(|s| s.bg(content(0.8)))
                            })
                            .child(if can_continue {
                                tr("Continue")
                            } else {
                                tr("Post")
                            })
                            .tab_index(0)
                            .focus_visible(crate::theme::focus_ring)
                            .on_click(cx.listener(|this, _, _, cx| this.submit_post(cx))),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use natsu_core::swarm::{SwarmLimits, Workspace};

    fn member(name: &str, state: MemberState, files: &[&str]) -> SwarmMember {
        SwarmMember {
            name: name.into(),
            session_id: format!("s-{name}"),
            harness: "codex".into(),
            model: "codex:gpt".into(),
            files: files.iter().map(|f| f.to_string()).collect(),
            state,
            ..Default::default()
        }
    }

    fn post(n: u32, from: &str, to: &[&str]) -> SwarmPost {
        SwarmPost {
            n,
            from: from.into(),
            to: to.iter().map(|t| t.to_string()).collect(),
            text: format!("post {n}"),
            at: 0,
            quiet: false,
        }
    }

    fn run() -> SwarmRun {
        SwarmRun {
            version: 1,
            id: "run".into(),
            lead_id: "lead".into(),
            status: SwarmStatus::Active,
            limits: SwarmLimits {
                active: 3,
                turns: 40,
            },
            members: vec![
                member("parser", MemberState::Idle, &["src/parse.rs"]),
                member("reviewer", MemberState::Running, &[]),
            ],
            posts: vec![
                post(1, LEAD, &["parser"]),
                post(2, "parser", &[LEAD]),
                post(3, "reviewer", &[ALL]),
                post(4, USER, &["reviewer"]),
            ],
            ..Default::default()
        }
    }

    #[gpui::test]
    fn active_board_tracks_published_memory_without_changing_the_run(
        cx: &mut gpui::TestAppContext,
    ) {
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| {
                    let proposal = natsu_core::swarm::SwarmProposal::draft(
                        "1",
                        "C:/repo",
                        None,
                        "Plan it",
                        Default::default(),
                        vec![],
                    );
                    let mut card = SwarmCard::new("run".into(), proposal, cx);
                    card.set_run(Some(run()), cx);
                    card
                })
            })
            .unwrap()
        });
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        assert!(visual.debug_bounds("swarm-memory").is_none());
        window
            .update(visual, |_, _, cx| {
                cx.set_global(crate::resource_pressure::LatestMemory(
                    natsu_core::resources::MemoryUsage {
                        physical_percent: Some(91),
                        ..Default::default()
                    },
                ))
            })
            .unwrap();
        visual.run_until_parked();
        assert!(visual.debug_bounds("swarm-memory").is_some());
        window
            .update(visual, |card, _, cx| {
                assert_eq!(card.run.as_ref().unwrap().limits.active, 3);
                let mut finished = run();
                finished.status = SwarmStatus::Finished;
                card.set_run(Some(finished), cx);
            })
            .unwrap();
        visual.run_until_parked();
        assert!(visual.debug_bounds("swarm-memory").is_none());
    }

    #[gpui::test]
    fn post_text_is_selected_by_dragging_and_copied(cx: &mut gpui::TestAppContext) {
        use gpui::{
            Bounds, Modifiers, MouseButton, VisualTestContext, WindowBounds, WindowOptions, point,
            size,
        };
        cx.update(crate::input::bind);
        let mut fixture = run();
        fixture.posts[1].text = "parser finished the scanner".into();
        let window = cx
            .update(|cx| {
                cx.open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            point(px(0.), px(0.)),
                            size(px(900.), px(900.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| {
                        cx.new(|cx| {
                            let proposal = natsu_core::swarm::SwarmProposal::draft(
                                "1",
                                "C:/repo",
                                None,
                                "Plan it",
                                Default::default(),
                                Vec::new(),
                            );
                            let mut card = SwarmCard::new("run".into(), proposal, cx);
                            card.set_run(Some(fixture.clone()), cx);
                            card
                        })
                    },
                )
            })
            .unwrap();
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let bounds = visual
            .debug_bounds("swarm-post-text-2")
            .expect("post 2 is on the board");
        let y = bounds.top() + px(10.);
        let (start, end) = (
            point(bounds.left() + px(1.), y),
            point(bounds.right() - px(1.), y),
        );
        visual.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
        visual.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::none());
        visual.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
        visual.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-c"
        } else {
            "ctrl-c"
        });
        let copied = visual.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied.as_deref(), Some("parser finished the scanner"));
        // A click elsewhere on the card drops the selection.
        visual.simulate_click(
            point(bounds.left() + px(1.), bounds.top() - px(14.)),
            Modifiers::none(),
        );
        window
            .update(visual, |card, _, _| {
                assert_eq!(card.selection.selected_text(), None)
            })
            .unwrap();
    }

    #[gpui::test]
    fn compact_roster_opens_members_and_only_names_filter_posts(cx: &mut gpui::TestAppContext) {
        check_roster(cx, 410.);
    }

    #[gpui::test]
    fn wide_roster_opens_members_and_only_names_filter_posts(cx: &mut gpui::TestAppContext) {
        check_roster(cx, 900.);
    }

    fn check_roster(cx: &mut gpui::TestAppContext, width: f32) {
        let window = cx.update(|cx| {
            cx.open_window(
                gpui::WindowOptions {
                    window_bounds: Some(gpui::WindowBounds::Windowed(gpui::Bounds::new(
                        gpui::point(px(0.), px(0.)),
                        gpui::size(px(width), px(720.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| {
                    cx.new(|cx| {
                        let proposal = natsu_core::swarm::SwarmProposal::draft(
                            "1",
                            "C:/repo",
                            None,
                            "Plan",
                            Default::default(),
                            vec![],
                        );
                        let mut card = SwarmCard::new("run".into(), proposal, cx);
                        let mut fixture = run();
                        fixture.status = SwarmStatus::Paused;
                        fixture
                            .members
                            .push(member("tests", MemberState::Stopped, &[]));
                        fixture.members.push(member("docs", MemberState::Idle, &[]));
                        card.set_run(Some(fixture), cx);
                        card
                    })
                },
            )
            .unwrap()
        });
        let card = window.update(cx, |_, _, cx| cx.entity()).unwrap();
        let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = opened.clone();
        let _watch = cx.update(|cx| {
            cx.subscribe(&card, move |_, event: &SwarmCommand, _| {
                if let SwarmCommand::OpenMember { run, session_id } = event {
                    seen.borrow_mut().push((run.clone(), session_id.clone()));
                }
            })
        });
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let members = visual.debug_bounds("swarm-board-members").unwrap();
        let posts = visual.debug_bounds("swarm-posts").unwrap();
        if width < 560. {
            assert!(members.bottom() <= posts.top());
            assert!(
                visual
                    .debug_bounds("swarm-board-member-3")
                    .unwrap()
                    .bottom()
                    <= members.bottom()
            );
            assert!(posts.size.height <= px(150.));
        } else {
            assert!(members.right() <= posts.left(), "{members:?} {posts:?}");
        }
        let click = |v: &mut gpui::VisualTestContext, id: &'static str| {
            let p = v.debug_bounds(id).unwrap().center();
            v.simulate_click(p, Default::default());
            v.run_until_parked();
        };
        // Even the gap immediately after the name opens the member, not a filter.
        let name = visual.debug_bounds("swarm-board-name-0").unwrap();
        let row = visual.debug_bounds("swarm-board-member-0").unwrap();
        assert!(name.right() < row.center().x);
        visual.simulate_click(
            gpui::point(name.right() + px(2.), name.center().y),
            Default::default(),
        );
        visual.run_until_parked();
        assert_eq!(
            &*opened.borrow(),
            &[("run".to_owned(), "s-parser".to_owned())]
        );
        assert!(visual.debug_bounds("swarm-post-4").is_some());
        click(visual, "swarm-board-name-0");
        assert!(visual.debug_bounds("swarm-post-4").is_none());
        assert_eq!(opened.borrow().len(), 1);
        click(visual, "swarm-board-member-1");
        assert_eq!(opened.borrow()[1].1, "s-reviewer");
        assert!(visual.debug_bounds("swarm-post-4").is_none());
        click(visual, "swarm-board-name-0");
        assert!(visual.debug_bounds("swarm-post-4").is_some());
        assert_eq!(opened.borrow().len(), 2);
        click(visual, "swarm-board-name-0");
        click(visual, "swarm-clear-filter");
        assert!(visual.debug_bounds("swarm-post-4").is_some());
        click(visual, "swarm-board-toggle");
        assert!(visual.debug_bounds("swarm-posts").is_none());
        click(visual, "swarm-board-toggle");
        assert!(visual.debug_bounds("swarm-posts").is_some());

        // The lead changes width as the member pane opens or closes.
        visual.simulate_resize(gpui::size(
            px(if width < 560. { 900. } else { 410. }),
            px(720.),
        ));
        // The layout probe measures the width on one frame, then the next
        // lays out both columns using that measurement.
        visual.refresh().unwrap();
        visual.run_until_parked();
        visual.update(|window, _| window.refresh());
        visual.run_until_parked();
        let members = visual.debug_bounds("swarm-board-members").unwrap();
        let posts = visual.debug_bounds("swarm-posts").unwrap();
        if width < 560. {
            assert!(members.right() <= posts.left(), "{members:?} {posts:?}");
        } else {
            assert!(members.bottom() <= posts.top(), "{members:?} {posts:?}");
        }
        click(visual, "swarm-board-name-0");
        assert!(visual.debug_bounds("swarm-post-4").is_none());
        assert_eq!(opened.borrow().len(), 2);
    }

    #[test]
    fn member_filter_keeps_posts_from_to_or_for_everyone() {
        let run = run();
        let parser: Vec<u32> = filtered(&run, "parser").iter().map(|p| p.n).collect();
        assert_eq!(parser, vec![1, 2, 3]);
        let reviewer: Vec<u32> = filtered(&run, "reviewer").iter().map(|p| p.n).collect();
        assert_eq!(reviewer, vec![3, 4]);
        assert_eq!(filtered(&run, "").len(), 4);
    }

    #[test]
    fn merge_needs_a_live_idle_writer_with_a_checkout() {
        let mut run = run();
        assert!(!mergeable(&run, &run.members[0]), "no checkout yet");
        run.members[0].workspace = Some(Workspace::identity("/p", "/p-worktrees/a", None));
        assert!(mergeable(&run, &run.members[0]));
        assert!(!mergeable(&run, &run.members[1]), "read-only and busy");
        run.isolation = Some(natsu_core::swarm::SwarmIsolation::Shared);
        assert!(
            !mergeable(&run, &run.members[0]),
            "nothing to merge in a shared folder"
        );
        run.isolation = None;
        run.status = SwarmStatus::Paused;
        assert!(!mergeable(&run, &run.members[0]));
    }

    #[test]
    fn more_turns_are_offered_when_under_two_rounds_remain() {
        let mut run = run();
        run.turns = 30;
        assert!(!offers_more_turns(&run));
        run.turns = 35;
        assert!(offers_more_turns(&run));
        run.status = SwarmStatus::Finished;
        assert!(!offers_more_turns(&run));
    }

    #[test]
    fn labels_minutes_and_folding_follow_the_desktop() {
        assert_eq!(label(LEAD), "Lead");
        assert_eq!(label(USER), "You");
        assert_eq!(label(ALL), "All members");
        assert_eq!(label("parser"), "parser");
        assert_eq!(minutes(-5), "0m");
        assert_eq!(minutes(59 * 60_000), "59m");
        assert_eq!(minutes(65 * 60_000), "1h 5m");
        assert!(!long_post("short"));
        assert!(long_post(&"x".repeat(601)));
        assert!(long_post(&"a\n".repeat(10)));
    }

    #[test]
    fn elapsed_ms_freezes_for_finished_and_stopped_runs_with_legacy_fallback() {
        let mut active = run();
        active.started_at = 10_000;
        active.status = SwarmStatus::Active;
        assert_eq!(elapsed_ms(&active, 10_000 + 5 * 60_000), Some(5 * 60_000));

        // Finished run with ended_at stays frozen even days later.
        let mut finished = active.clone();
        finished.status = SwarmStatus::Finished;
        finished.ended_at = Some(10_000 + 48 * 60_000);
        assert_eq!(
            elapsed_ms(&finished, 10_000 + 48 * 3_600_000),
            Some(48 * 60_000)
        );
        assert_eq!(
            minutes(elapsed_ms(&finished, 10_000 + 96 * 3_600_000).unwrap()),
            "48m"
        );

        // Stopped run with ended_at stays frozen too.
        let mut stopped = active.clone();
        stopped.status = SwarmStatus::Stopped;
        stopped.ended_at = Some(10_000 + 12 * 60_000);
        assert_eq!(
            elapsed_ms(&stopped, 10_000 + 24 * 3_600_000),
            Some(12 * 60_000)
        );

        // Legacy finished run without ended_at falls back to last post timestamp.
        let mut legacy = active.clone();
        legacy.status = SwarmStatus::Finished;
        legacy.ended_at = None;
        legacy.posts[0].at = 10_000 + 3 * 60_000;
        legacy.posts[1].at = 10_000 + 15 * 60_000;
        legacy.posts[2].at = 10_000 + 9 * 60_000;
        legacy.posts[3].at = 10_000 + 20 * 60_000;
        assert_eq!(
            elapsed_ms(&legacy, 10_000 + 72 * 3_600_000),
            Some(20 * 60_000)
        );

        // Legacy finished run with no ended_at and no posts omits elapsed time.
        legacy.posts.clear();
        assert_eq!(elapsed_ms(&legacy, 10_000 + 72 * 3_600_000), None);
    }
}
