//! SwarmCard.tsx: a Swarm in the lead's conversation. Before it starts, the
//! plan the lead proposed (members, models, scopes, watches, wake) and the
//! two limits the user sets; afterwards, the running swarm and its board.
//! The card only asks; the shell's engine acts on [`SwarmCommand`]s.
use super::Tip;
use super::board::Board;
use crate::input::{self, Input};
use crate::theme::{content, icon, provider_icon};
use gpui::{
    AnyElement, Context, ElementId, Entity, EventEmitter, FontWeight, MouseButton, Role,
    SharedString, Stateful, Subscription, Window, div, prelude::*, px,
};
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::provider::Kind;
use natsu_core::swarm::{
    ACTIVE_CHOICES, ProposalStatus, SwarmIsolation, SwarmPlanMember, SwarmPreferenceSnapshot,
    SwarmProposal, SwarmRun, SwarmStatus, TURN_CHOICES,
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// What the user asked the swarm to do.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum SwarmCommand {
    /// Start the plan as the card shows it.
    Start(Box<SwarmProposal>),
    /// Plan again: repair an invalid plan, or ask once more.
    Retry,
    /// Settings > Providers, where the model preferences are.
    OpenPreferences,
    /// A lead action the user takes on the board: merge, retire, finish.
    Act {
        run: String,
        action: String,
        input: Value,
    },
    /// Post to the board as the user.
    Post {
        run: String,
        to: Vec<String>,
        text: String,
    },
    /// Reopen a finished or stopped swarm with a follow-up post.
    Reopen {
        run: String,
        to: Vec<String>,
        text: String,
    },
    /// Raise the turn budget.
    Extend {
        run: String,
        turns: u32,
    },
    Resume {
        run: String,
    },
    Stop {
        run: String,
    },
    /// Open the members' conversations.
    OpenMembers {
        run: String,
    },
    /// Load the lead's saved swarms into the engine; one that was active
    /// when Natsu stopped comes back paused, ready to resume.
    Hydrate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Field {
    Role,
    Brief,
}

pub(crate) struct SwarmCard {
    /// The plan's block ID: the run started from it has this ID.
    pub(crate) block_id: String,
    pub(crate) proposal: SwarmProposal,
    pub(crate) run: Option<SwarmRun>,
    /// The lead is in a turn: the plan cannot change under it.
    busy: bool,
    /// A command is on its way to the engine.
    pending: bool,
    error: Option<String>,
    expanded: HashSet<usize>,
    /// The member whose model list is open.
    picking: Option<usize>,
    fields: HashMap<(usize, Field), Entity<Input>>,
    show_board: bool,
    pub(crate) board: Board,
    /// The selected text among posts, the summary and briefs.
    pub(crate) selection: super::selection::CardSelection,
    pub(crate) selection_focus: gpui::FocusHandle,
    subscriptions: Vec<Subscription>,
}
impl EventEmitter<SwarmCommand> for SwarmCard {}

/// The desktop's RUNTIME_MODE_LABEL for the modes that start without asking.
fn mode_label(mode: &str) -> &'static str {
    match mode {
        "full-access" => tr("Full access"),
        "auto" => tr("Auto"),
        "auto-accept-edits" => tr("Auto-accept edits"),
        "read-only" => tr("Read-only"),
        _ => tr("Supervised"),
    }
}

fn status_label(status: SwarmStatus) -> &'static str {
    match status {
        SwarmStatus::Active => tr("Running"),
        SwarmStatus::Paused => tr("Paused"),
        SwarmStatus::Finished => tr("Finished"),
        SwarmStatus::Stopped => tr("Stopped"),
    }
}

/// The card's label for a role or specialty in its preference summary.
pub(crate) fn kind_label(kind: &str) -> &'static str {
    match kind {
        "decide" => tr("Decision"),
        "investigate" => tr("Investigation"),
        "execute" => tr("Execution"),
        "frontend" => tr("Frontend"),
        "backend" => tr("Backend"),
        _ => tr("Text"),
    }
}

/// `(kind, label, unavailable)` for each configured role and specialty.
pub(crate) fn preference_entries(
    snapshot: &SwarmPreferenceSnapshot,
) -> Vec<(&'static str, String, bool)> {
    let mut out = Vec::new();
    let kinds = natsu_core::swarm::preferences::SWARM_WORK_KINDS
        .iter()
        .map(|kind| (*kind, snapshot.kinds.get(*kind)))
        .chain(
            natsu_core::swarm::preferences::SWARM_SPECIALTY_KINDS
                .iter()
                .map(|kind| {
                    (
                        *kind,
                        snapshot.specialties.as_ref().and_then(|s| s.get(*kind)),
                    )
                }),
        );
    for (kind, available) in kinds {
        if let Some(choice) = available {
            out.push((kind, choice.name.clone(), false));
        } else if let Some(missing) = snapshot.unavailable.as_ref().and_then(|u| u.get(kind)) {
            out.push((kind, missing.model.clone(), true));
        }
    }
    out
}

pub(super) fn quiet_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
) -> Stateful<gpui::Div> {
    let label = label.into();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .h(px(28.))
        .px(px(10.))
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(6.))
        .rounded_md()
        .text_size(px(11.))
        .text_color(content(0.5))
        .when(enabled, |d| {
            d.cursor_pointer()
                .hover(|s| s.bg(content(0.08)).text_color(content(1.)))
        })
        .when(!enabled, |d| d.opacity(0.35))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

fn primary_button(id: &'static str, label: &'static str, enabled: bool) -> Stateful<gpui::Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .h(px(28.))
        .px(px(10.))
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(6.))
        .rounded_md()
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .bg(content(1.))
        .text_color(crate::theme::background_base())
        .when(enabled, |d| {
            d.cursor_pointer().hover(|s| s.bg(content(0.8)))
        })
        .when(!enabled, |d| d.opacity(0.4))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

impl SwarmCard {
    pub(crate) fn new(block_id: String, proposal: SwarmProposal, cx: &mut Context<Self>) -> Self {
        cx.observe_global::<crate::resource_pressure::LatestMemory>(|this, cx| {
            if this.show_board
                && this
                    .run
                    .as_ref()
                    .is_some_and(|run| run.status == SwarmStatus::Active)
            {
                cx.notify();
            }
        })
        .detach();
        Self {
            block_id,
            proposal,
            run: None,
            busy: false,
            pending: false,
            error: None,
            expanded: HashSet::new(),
            picking: None,
            fields: HashMap::new(),
            show_board: true,
            board: Board::new(cx),
            selection: Default::default(),
            selection_focus: cx.focus_handle(),
            subscriptions: Vec::new(),
        }
    }

    /// A new state of the plan, from planning or a repair turn.
    pub(crate) fn set_proposal(&mut self, proposal: SwarmProposal, cx: &mut Context<Self>) {
        if proposal.members.len() != self.proposal.members.len()
            || proposal.status != ProposalStatus::Ready
        {
            self.expanded.clear();
            self.picking = None;
        }
        self.fields.clear();
        self.subscriptions.clear();
        self.proposal = proposal;
        cx.notify();
    }

    /// The engine's latest state of this card's swarm.
    pub(crate) fn set_run(&mut self, run: Option<SwarmRun>, cx: &mut Context<Self>) {
        if run.as_ref().map(|r| r.status) != self.run.as_ref().map(|r| r.status)
            && run
                .as_ref()
                .is_some_and(|r| matches!(r.status, SwarmStatus::Active | SwarmStatus::Paused))
        {
            self.show_board = true;
        }
        if self.run.is_none() && run.is_some() {
            self.fields.clear();
            self.subscriptions.clear();
            self.picking = None;
        }
        self.run = run;
        cx.notify();
    }

    pub(crate) fn set_busy(&mut self, busy: bool, cx: &mut Context<Self>) {
        if self.busy != busy {
            self.busy = busy;
            cx.notify();
        }
    }

    /// The engine finished a command: `Err` is shown on the card.
    pub(crate) fn settle(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        self.pending = false;
        self.board.pending = false;
        if result.is_err() && self.run.is_none() && self.proposal.status == ProposalStatus::Starting
        {
            // A start the engine refused leaves the plan editable again.
            self.proposal.status = ProposalStatus::Ready;
        }
        self.error = result.err();
        cx.notify();
    }

    pub(crate) fn editable(&self) -> bool {
        self.proposal.status == ProposalStatus::Ready
            && self.run.is_none()
            && !self.pending
            && !self.busy
    }

    fn starting(&self) -> bool {
        self.pending || self.proposal.status == ProposalStatus::Starting
    }

    /// Ask the engine; the card waits for [`Self::settle`].
    pub(crate) fn command(&mut self, command: SwarmCommand, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.pending = true;
        self.error = None;
        cx.emit(command);
        cx.notify();
    }

    /// Start swarm: the plan as edited, limits checked again.
    pub(crate) fn confirm(&mut self, cx: &mut Context<Self>) {
        if !self.editable() {
            return;
        }
        if let Err(error) = self.proposal.limits.validate() {
            self.error = Some(error);
            cx.notify();
            return;
        }
        // The engine starts only a `Ready` plan (as on the desktop); the card
        // itself shows `Starting` until the run arrives or the start fails.
        self.command(SwarmCommand::Start(Box::new(self.proposal.clone())), cx);
        self.proposal.status = ProposalStatus::Starting;
    }

    fn update_member(
        &mut self,
        ix: usize,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut SwarmPlanMember),
    ) {
        if !self.editable() {
            return;
        }
        if let Some(member) = self.proposal.members.get_mut(ix) {
            edit(member);
            self.error = None;
            cx.notify();
        }
    }

    fn field(&mut self, ix: usize, kind: Field, cx: &mut Context<Self>) -> Entity<Input> {
        if let Some(field) = self.fields.get(&(ix, kind)) {
            return field.clone();
        }
        let member = self.proposal.members[ix].clone();
        let field = cx.new(|cx| {
            let mut input = match kind {
                Field::Role => Input::field(
                    tr_fmt("Role for {name}", &[("name", &member.name)]),
                    "",
                    content(0.35),
                    cx,
                ),
                Field::Brief => Input::multiline_field(
                    &tr_fmt("Brief for {name}", &[("name", &member.name)]),
                    "",
                    cx,
                ),
            };
            input.set_font_size(12.);
            input.set_max_chars(match kind {
                Field::Role => 160,
                Field::Brief => 30_000,
            });
            input.set_text(
                match kind {
                    Field::Role => member.role.clone(),
                    Field::Brief => member.brief.clone(),
                },
                cx,
            );
            input
        });
        self.subscriptions.push(cx.subscribe(
            &field,
            move |this, input, _: &input::Changed, cx| {
                let text = input.read(cx).content.to_string();
                this.update_member(ix, cx, |member| match kind {
                    Field::Role => member.role = text,
                    Field::Brief => member.brief = text,
                });
            },
        ));
        self.fields.insert((ix, kind), field.clone());
        field
    }

    fn header(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let planning = self.proposal.status == ProposalStatus::Planning;
        let starting = self.starting();
        let run = self.run.as_ref();
        let members = run.map_or(self.proposal.members.len(), |r| r.members.len());
        let live =
            run.is_some_and(|r| matches!(r.status, SwarmStatus::Active | SwarmStatus::Paused));
        let title: SharedString = if planning {
            tr("Planning the swarm…").into()
        } else {
            run.map(|r| r.title.clone())
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| self.proposal.title.clone())
                .into()
        };
        let author = &self.proposal.author;
        let subtitle = tr_fmt("Swarm · Lead · {name}", &[("name", &author.name)]);
        let mut buttons: Vec<AnyElement> = Vec::new();
        if run.is_none() && self.proposal.status == ProposalStatus::Invalid {
            buttons.push(
                quiet_button("swarm-retry", tr("Try again"), !self.busy && !self.pending)
                    .child(tr("Try again"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if !this.busy {
                            this.command(SwarmCommand::Retry, cx)
                        }
                    }))
                    .into_any_element(),
            );
        }
        if run.is_none()
            && matches!(
                self.proposal.status,
                ProposalStatus::Ready | ProposalStatus::Starting
            )
        {
            let label = if starting {
                tr("Starting…")
            } else {
                tr("Start swarm")
            };
            buttons.push(
                primary_button("swarm-start", label, self.editable())
                    .child(icon("play", 12.).text_color(crate::theme::background_base()))
                    .child(label)
                    .on_click(cx.listener(|this, _, _, cx| this.confirm(cx)))
                    .into_any_element(),
            );
        }
        if let Some(run) = run {
            let id = run.id.clone();
            buttons.push(
                quiet_button("swarm-members", tr("View members"), true)
                    .child(tr("View members"))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(SwarmCommand::OpenMembers { run: id.clone() })
                    }))
                    .into_any_element(),
            );
            if run.status == SwarmStatus::Paused {
                let id = run.id.clone();
                buttons.push(
                    quiet_button("swarm-resume", tr("Resume"), !self.pending)
                        .child(icon("play", 12.))
                        .child(tr("Resume"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.command(SwarmCommand::Resume { run: id.clone() }, cx)
                        }))
                        .into_any_element(),
                );
            }
            if matches!(run.status, SwarmStatus::Finished | SwarmStatus::Stopped)
                && !self.show_board
            {
                buttons.push(
                    quiet_button("swarm-continue", tr("Continue"), !self.pending)
                        .tip(tr("Reopen the swarm and post a follow-up"))
                        .child(icon("play", 12.))
                        .child(tr("Continue"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_board = true;
                            cx.notify();
                        }))
                        .into_any_element(),
                );
            }
            if run.status == SwarmStatus::Active {
                let id = run.id.clone();
                buttons.push(
                    quiet_button("swarm-finish", tr("Finish"), !self.pending)
                        .tip(tr("Every member must be merged or unchanged"))
                        .child(icon("check", 12.))
                        .child(tr("Finish"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.command(
                                SwarmCommand::Act {
                                    run: id.clone(),
                                    action: "finish".into(),
                                    input: serde_json::json!({}),
                                },
                                cx,
                            )
                        }))
                        .into_any_element(),
                );
            }
            if live {
                let id = run.id.clone();
                buttons.push(
                    quiet_button("swarm-stop", tr("Stop"), !self.pending)
                        .tip(tr("Stop every member. Unchanged checkouts are removed; changed ones are kept."))
                        .child(icon("queue-pause", 12.))
                        .child(tr("Stop"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.command(SwarmCommand::Stop { run: id.clone() }, cx)
                        }))
                        .into_any_element(),
                );
            }
        }
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(10.))
            .px_3()
            .py(px(10.))
            .child(
                div()
                    .size(px(32.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_lg()
                    .bg(content(0.08))
                    .child(
                        icon(
                            if planning || starting {
                                "loader-03"
                            } else {
                                "message-multiple"
                            },
                            16.,
                        )
                        .text_color(super::glacier(0.9)),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(content(0.9))
                            .child(title),
                    )
                    .child(
                        div()
                            .mt_1()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(11.))
                            .text_color(content(0.45))
                            .child(provider_icon(&author.harness, 12.))
                            .child(div().truncate().child(subtitle))
                            .when(members > 0, |d| {
                                d.child(div().flex_shrink_0().child(if members == 1 {
                                    tr_fmt("· {n} member", &[("n", &members)])
                                } else {
                                    tr_fmt("· {n} members", &[("n", &members)])
                                }))
                            })
                            .when_some(run, |d, run| {
                                d.child(
                                    div()
                                        .flex_shrink_0()
                                        .child(format!("· {}", status_label(run.status))),
                                )
                            }),
                    ),
            )
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .children(buttons),
            )
            .into_any_element()
    }

    fn preferences(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let snapshot = self.proposal.preferences.as_ref()?;
        let entries = preference_entries(snapshot);
        if entries.is_empty() {
            return None;
        }
        Some(
            div()
                .id("swarm-preferences")
                .tip(tr("Your preferred models for each kind of work. The lead weighs them when it plans; they are not rules."))
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_x_3()
                .gap_y_1()
                .border_t_1()
                .border_color(content(0.08))
                .px_3()
                .py(px(6.))
                .text_size(px(11.))
                .text_color(content(0.5))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_x(px(6.))
                        .child(div().text_color(content(0.4)).child(tr("Preferences")))
                        .children(entries.into_iter().enumerate().map(
                            |(ix, (kind, label, unavailable))| {
                                let text = if unavailable {
                                    format!(
                                        "{} {label} ({})",
                                        kind_label(kind),
                                        tr("unavailable")
                                    )
                                } else {
                                    format!("{} {label}", kind_label(kind))
                                };
                                div()
                                    .flex()
                                    .gap(px(6.))
                                    .when(ix > 0, |d| d.child(div().text_color(content(0.3)).child("·")))
                                    .child(div().text_color(if unavailable {
                                        super::amber(0.9)
                                    } else {
                                        content(0.65)
                                    })
                                    .child(text))
                            },
                        )),
                )
                .child(
                    quiet_button("swarm-open-preferences", tr("Open settings"), true)
                        .h(px(20.))
                        .child(tr("Open settings"))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SwarmCommand::OpenPreferences))),
                )
                .into_any_element(),
        )
    }

    fn member(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let editable = self.editable();
        let member = self.proposal.members[ix].clone();
        let open = self.expanded.contains(&ix);
        let choice = self
            .proposal
            .choices
            .iter()
            .find(|c| c.harness == member.harness && c.model == member.model)
            .cloned();
        let model_name = choice
            .as_ref()
            .map(|c| c.name.clone())
            .unwrap_or_else(|| member.model.clone());
        let picking = editable && self.picking == Some(ix);
        let mut details: Vec<AnyElement> = Vec::new();
        if open {
            if editable {
                let role = self.field(ix, Field::Role, cx);
                let brief = self.field(ix, Field::Brief, cx);
                details.push(field_box(tr("Role"), role.into_any_element()));
                details.push(field_box(
                    tr("First post from the lead"),
                    brief.into_any_element(),
                ));
            } else {
                details.push(
                    div()
                        .text_size(px(12.))
                        .line_height(px(20.))
                        .text_color(content(0.6))
                        .child(self.selectable(
                            format!("brief-{ix}"),
                            member.brief.clone(),
                            Vec::new(),
                            Vec::new(),
                            cx,
                        ))
                        .into_any_element(),
                );
            }
            details.push(
                div()
                    .child(if member.files.is_empty() {
                        tr("Read-only").to_owned()
                    } else {
                        tr_fmt("Writes · {files}", &[("files", &member.files.join(", "))])
                    })
                    .into_any_element(),
            );
            if !member.watches.is_empty() {
                details.push(
                    div()
                        .child(tr_fmt(
                            "Watches · {names}",
                            &[("names", &member.watches.join(", "))],
                        ))
                        .into_any_element(),
                );
            }
        }
        let model = div()
            .id(("swarm-member-model", ix))
            .max_w(px(260.))
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(6.))
            .h(px(24.))
            .rounded_md()
            .text_size(px(11.))
            .text_color(content(0.5))
            .child(provider_icon(&member.harness, 12.))
            .child(div().truncate().child(model_name))
            .when(editable, |d| {
                d.role(Role::Button)
                    .aria_label(tr_fmt("Model for {name}", &[("name", &member.name)]))
                    .cursor_pointer()
                    .bg(content(0.05))
                    .hover(|s| s.bg(content(0.1)).text_color(content(1.)))
                    .child(icon("chevron-down", 10.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.picking = (this.picking != Some(ix)).then_some(ix);
                        cx.notify();
                    }))
            });
        let choices = picking.then(|| {
            div()
                .id(("swarm-member-choices", ix))
                .mx_3()
                .mb_2()
                .max_h(px(180.))
                .overflow_y_scroll()
                .rounded_md()
                .border_1()
                .border_color(content(0.1))
                .py_1()
                .children(self.proposal.choices.iter().enumerate().map(|(at, entry)| {
                    let selected = entry.harness == member.harness && entry.model == member.model;
                    let next = entry.clone();
                    div()
                        .id(("swarm-member-choice", ix * 1000 + at))
                        .role(Role::Button)
                        .aria_label(format!(
                            "{} · {}",
                            Kind::from_id(&entry.harness).label(),
                            entry.name
                        ))
                        .px_2()
                        .h(px(26.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(12.))
                        .cursor_pointer()
                        .text_color(content(if selected { 1. } else { 0.7 }))
                        .when(selected, |d| d.bg(content(0.08)))
                        .hover(|s| s.bg(content(0.06)))
                        .child(provider_icon(&entry.harness, 12.))
                        .child(div().truncate().child(entry.name.clone()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let next = next.clone();
                            this.picking = None;
                            this.update_member(ix, cx, |member| {
                                if member.harness != next.harness || member.model != next.model {
                                    member.model_settings = None;
                                }
                                member.harness = next.harness;
                                member.model = next.model;
                            });
                        }))
                }))
        });
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .min_h(px(36.))
                    .px_3()
                    .py_1()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x_2()
                    .gap_y_1()
                    .hover(|s| s.bg(content(0.05)))
                    .child(
                        div()
                            .id(("swarm-member", ix))
                            .role(Role::Button)
                            .aria_label(tr_fmt("Details for {name}", &[("name", &member.name)]))
                            .cursor_pointer()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .py_1()
                            .text_color(content(0.65))
                            .hover(|s| s.text_color(content(1.)))
                            .child(icon(
                                if open {
                                    "chevron-down"
                                } else {
                                    "chevron-right"
                                },
                                14.,
                            ))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(content(0.8))
                                    .child(member.name.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(content(0.5))
                                    .child(member.role.clone()),
                            )
                            .when(!member.wake, |d| {
                                d.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(11.))
                                        .text_color(content(0.35))
                                        .child(tr("· waits")),
                                )
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.expanded.remove(&ix) {
                                    this.expanded.insert(ix);
                                }
                                cx.notify();
                            })),
                    )
                    .child(model),
            )
            .children(choices)
            .when(open, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .px_3()
                        .pb_3()
                        .pl(px(32.))
                        .text_size(px(11.))
                        .line_height(px(16.))
                        .text_color(content(0.45))
                        .children(details),
                )
            })
            .into_any_element()
    }

    fn radios(
        &self,
        id: &'static str,
        label: &'static str,
        values: &[u32],
        value: u32,
        cx: &mut Context<Self>,
        set: fn(&mut SwarmProposal, u32),
    ) -> AnyElement {
        div()
            .id(id)
            .role(Role::RadioGroup)
            .aria_label(label)
            .flex()
            .items_center()
            .gap(px(2.))
            .rounded_md()
            .bg(content(0.05))
            .p(px(2.))
            .children(values.iter().copied().map(|number| {
                let checked = number == value;
                div()
                    .id(SharedString::from(format!("{id}-{number}")))
                    .role(Role::RadioButton)
                    .aria_label(number.to_string())
                    .cursor_pointer()
                    .h(px(20.))
                    .min_w(px(20.))
                    .px_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.))
                    .text_size(px(11.))
                    .when(checked, |d| {
                        d.bg(content(0.12))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(content(1.))
                    })
                    .when(!checked, |d| {
                        d.text_color(content(0.45))
                            .hover(|s| s.bg(content(0.08)).text_color(content(1.)))
                    })
                    .child(number.to_string())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.editable() {
                            set(&mut this.proposal, number);
                            cx.notify();
                        }
                    }))
            }))
            .into_any_element()
    }

    fn footer(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let limits = self.proposal.limits;
        let left: Vec<AnyElement> = if self.editable() {
            vec![
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .id("swarm-active-label")
                            .tip(tr("Members in a turn at the same time; the rest wait for a free slot"))
                            .child(tr("Running at once")),
                    )
                    .child(self.radios(
                        "swarm-active",
                        tr("Running at once"),
                        &ACTIVE_CHOICES,
                        limits.active,
                        cx,
                        |p, v| p.limits.active = v,
                    ))
                    .into_any_element(),
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .id("swarm-turns-label")
                            .tip(tr("Member and lead turns together. Once it is spent, members start no new turns and the lead is told; you can add more from the board."))
                            .child(tr("Turn budget")),
                    )
                    .child(self.radios(
                        "swarm-turns",
                        tr("Turn budget"),
                        &TURN_CHOICES,
                        limits.turns,
                        cx,
                        |p, v| p.limits.turns = v,
                    ))
                    .into_any_element(),
            ]
        } else {
            vec![
                div()
                    .child(tr_fmt(
                        "{active} at once · {turns} turns",
                        &[("active", &limits.active), ("turns", &limits.turns)],
                    ))
                    .into_any_element(),
            ]
        };
        let state = match self.proposal.status {
            ProposalStatus::Approved if self.proposal.auto_started.is_some() => {
                Some(tr("Started automatically"))
            }
            ProposalStatus::Approved => Some(tr("Approved")),
            ProposalStatus::Ready => Some(tr("Awaiting confirmation")),
            _ => None,
        };
        let isolation = if self.proposal.isolation == Some(SwarmIsolation::Shared) {
            tr("Shared folder")
        } else {
            tr("Own checkout per writer")
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_x_4()
            .gap_y_2()
            .border_t_1()
            .border_color(content(0.08))
            .px_3()
            .py_2()
            .text_size(px(11.))
            .text_color(content(0.45))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x_4()
                    .gap_y_2()
                    .children(left),
            )
            .child(div().child(match state {
                Some(state) => format!("{state} · {isolation}"),
                None => isolation.to_owned(),
            }))
            .into_any_element()
    }
}

fn field_box(label: &'static str, field: AnyElement) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .mb_1()
                .text_size(px(11.))
                .text_color(content(0.45))
                .child(label),
        )
        .child(
            div()
                .w_full()
                .rounded_md()
                .border_1()
                .border_color(content(0.12))
                .px_2()
                .py(px(6.))
                .text_color(content(1.))
                .child(field),
        )
        .into_any_element()
}

impl Render for SwarmCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let planning = self.proposal.status == ProposalStatus::Planning;
        let run = self.run.clone();
        let mut card = div()
            .id("swarm-card")
            .debug_selector(|| "swarm-card".into())
            .aria_label(tr("Swarm"))
            .mb_2()
            .w_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded_xl()
            .border_1()
            .border_color(content(0.1))
            .bg(content(0.03))
            .child(self.header(cx));
        if planning {
            card = card.child(
                div()
                    .px_3()
                    .pb(px(10.))
                    .text_size(px(12.))
                    .line_height(px(20.))
                    .text_color(content(0.5))
                    .child(if self.proposal.choices.is_empty() {
                        tr("Checking available harnesses and models…")
                    } else {
                        tr("Your lead is choosing members, what each owns and who watches whom. The plan appears here when it is ready.")
                    }),
            );
        }
        if run.is_none() && !planning && !self.proposal.summary.is_empty() {
            card = card.child(
                div()
                    .px_3()
                    .pb(px(10.))
                    .text_size(px(12.))
                    .line_height(px(20.))
                    .text_color(content(0.55))
                    .child(self.selectable(
                        "summary",
                        self.proposal.summary.clone(),
                        Vec::new(),
                        Vec::new(),
                        cx,
                    )),
            );
        }
        if run.is_none() && self.proposal.isolation == Some(SwarmIsolation::Shared) {
            card = card.child(
                div()
                    .px_3()
                    .pb(px(10.))
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .text_color(content(0.45))
                    .child(tr("This folder is not a Git repository with a commit, so writers edit it directly, each in its own files. Their changes land as they make them; there is no separate checkout to review or merge.")),
            );
        }
        if let Some(mode) = self.proposal.auto_started.clone() {
            card = card.child(
                div()
                    .px_3()
                    .pb(px(10.))
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .text_color(content(0.45))
                    .child(tr_fmt(
                        "Started without confirmation: this thread is in {mode}, so its members act without asking. Stop ends every member's turn.",
                        &[("mode", &mode_label(&mode))],
                    )),
            );
        }
        if run.is_none() && !planning {
            card = card.children(self.preferences(cx));
        }
        if run.is_none() && !self.proposal.members.is_empty() {
            let members: Vec<_> = (0..self.proposal.members.len())
                .map(|ix| self.member(ix, cx))
                .collect();
            card = card.child(
                div()
                    .id("swarm-plan-members")
                    .aria_label(tr("Members"))
                    .border_t_1()
                    .border_color(content(0.08))
                    .py_1()
                    .children(members),
            );
        }
        if let Some(run) = &run {
            let show = self.show_board;
            card = card.child(
                div()
                    .id("swarm-board-toggle")
                    .role(Role::Button)
                    .aria_label(if show {
                        tr("Hide board")
                    } else {
                        tr("Show board")
                    })
                    .cursor_pointer()
                    .h(px(32.))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .border_t_1()
                    .border_color(content(0.08))
                    .px_3()
                    .text_size(px(11.))
                    .text_color(content(0.45))
                    .hover(|s| s.bg(content(0.05)).text_color(content(0.7)))
                    .child(icon(
                        if show {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                        14.,
                    ))
                    .child(if show {
                        tr("Hide board").to_owned()
                    } else {
                        tr_fmt("Show board · {n} posts", &[("n", &run.posts.len())])
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_board = !this.show_board;
                        cx.notify();
                    })),
            );
            if show {
                card = card.child(self.render_board(run, window, cx));
            }
        }
        let error = self.error.clone().or_else(|| {
            (run.is_none() && self.proposal.status == ProposalStatus::Invalid)
                .then(|| self.proposal.error.clone())
                .flatten()
        });
        if let Some(error) = error {
            card = card.child(
                div()
                    .id("swarm-error")
                    .role(Role::Alert)
                    .border_t_1()
                    .border_color(content(0.08))
                    .px_3()
                    .py_2()
                    .text_size(px(12.))
                    .text_color(gpui::rgb(0xf87171))
                    .child(error),
            );
        }
        if run.is_none() && !planning {
            card = card.child(self.footer(cx));
        }
        self.selection_root(card, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[gpui::test]
    fn start_sends_a_ready_plan_and_a_refusal_makes_it_editable_again(cx: &mut TestAppContext) {
        let mut proposal = SwarmProposal::draft(
            "1",
            "C:/repo",
            None,
            "Plan it",
            Default::default(),
            Vec::new(),
        );
        proposal.status = ProposalStatus::Ready;
        let card = cx.new(|cx| SwarmCard::new("block".into(), proposal, cx));
        let sent = Rc::new(RefCell::new(None));
        let seen = sent.clone();
        cx.update(|cx| {
            cx.subscribe(&card, move |_, command: &SwarmCommand, _| {
                if let SwarmCommand::Start(proposal) = command {
                    *seen.borrow_mut() = Some(proposal.status);
                }
            })
            .detach();
        });
        card.update(cx, |card, cx| card.confirm(cx));
        assert_eq!(*sent.borrow(), Some(ProposalStatus::Ready));
        card.update(cx, |card, _| {
            assert_eq!(card.proposal.status, ProposalStatus::Starting);
            assert!(!card.editable());
        });
        card.update(cx, |card, cx| card.settle(Err("refused".into()), cx));
        card.update(cx, |card, _| {
            assert_eq!(card.proposal.status, ProposalStatus::Ready);
            assert!(card.editable());
            assert_eq!(card.error.as_deref(), Some("refused"));
        });
    }
}
