//! "Have the previous agent write it" on the handoff card. It runs only when
//! the user asks, because it uses that agent's quota, and its text goes onto
//! the card for the user to read before anything is sent.
use super::*;
use natsu_core::agent::{Handoff, SwitchReason};
use natsu_core::handoff_summary::{self, Job};

pub(super) enum State {
    Writing {
        run: Running,
        /// The user tried to send meanwhile.
        held: bool,
    },
    /// The card shows the agent's text; `previous` is what it showed before.
    Written {
        previous: Handoff,
    },
    Failed(String),
}
/// Dropping it stops the agent, so replacing the state is enough to cancel.
pub(super) struct Running(Arc<AtomicBool>);
impl Drop for Running {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl Conversation {
    pub(super) fn writing_handoff_summary(&self) -> bool {
        matches!(self.handoff_summary, Some(State::Writing { .. }))
    }
    /// Keeps a message in the composer while the summary it would go with is
    /// still being written: nothing is sent that the user has not seen.
    pub(super) fn hold_for_handoff_summary(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(State::Writing { held, .. }) = &mut self.handoff_summary else {
            return false;
        };
        *held = true;
        cx.notify();
        true
    }
    /// The agent that can write the summary now. One that ran out of quota
    /// cannot, and a running turn is not over yet.
    fn handoff_summary_writer(&self) -> Option<Kind> {
        let source = self.settings.pending_provider_switch.as_ref()?;
        let handoff = self.settings.handoff.as_ref()?;
        let kind = Kind::from_id(&source.from);
        (!handoff.dismissed
            && source.reason != SwitchReason::QuotaExhausted
            && !self.busy
            && !self.stopping
            && !self.is_remote()
            && handoff_summary::supports(kind))
        .then_some(kind)
    }
    pub(super) fn write_handoff_summary(&mut self, cx: &mut Context<Self>) {
        self.write_handoff_summary_with(handoff_summary::write, cx);
    }
    fn write_handoff_summary_with(
        &mut self,
        write: impl FnOnce(Job, Arc<AtomicBool>) -> Result<String, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.writing_handoff_summary() {
            return;
        }
        let Some(kind) = self.handoff_summary_writer() else {
            return;
        };
        let Some(source) = self.settings.pending_provider_switch.clone() else {
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.handoff_editor = None;
        self.handoff_summary = Some(State::Writing {
            run: Running(cancel.clone()),
            held: false,
        });
        let cwd = if source.cwd.is_empty() {
            self.execution_cwd().to_owned()
        } else {
            source.cwd
        };
        let newest = self.transcript.read(cx).source_rows().to_vec();
        let store = self.store.clone();
        let id = self.summary.id;
        let run = cancel.clone();
        let work = cx.background_executor().spawn(async move {
            let mut account = source.account;
            let rows = {
                let store = locked(&store)?;
                if account.id != natsu_core::accounts::DEFAULT {
                    if !store.provider_accounts()?.exists(kind, &account.id) {
                        return Err(tr("This provider account is no longer signed in.").into());
                    }
                    if account.root.is_none() {
                        account.root = store.data_dir().map(Path::to_path_buf);
                    }
                }
                // The view holds the newest turns; these are the ones before.
                let mut rows = match store.history_before(id)? {
                    Some(before) => store.load_before(id, before, true)?.rows,
                    None => Vec::new(),
                };
                rows.extend(newest);
                rows
            };
            let job = Job {
                kind,
                model: source.model,
                account,
                cwd: cwd.into(),
                prompt: handoff_summary::prompt(&rows),
            };
            write(job, run)
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.handoff_summary_done(&cancel, result, cx)
            });
        })
        .detach();
        cx.notify();
    }
    fn handoff_summary_done(
        &mut self,
        run: &Arc<AtomicBool>,
        result: Result<String, String>,
        cx: &mut Context<Self>,
    ) {
        // Cancelled, sent or switched back since: the card is not this run's.
        if !matches!(&self.handoff_summary, Some(State::Writing { run: Running(current), .. })
            if Arc::ptr_eq(current, run))
        {
            return;
        }
        self.handoff_summary = match (result, &mut self.settings.handoff) {
            (Ok(brief), Some(handoff)) => {
                let previous = handoff.clone();
                handoff.brief = brief;
                // Like the user's own text, it stays if they pick yet another agent.
                handoff.edited = true;
                self.save_settings(cx);
                Some(State::Written { previous })
            }
            (Err(error), Some(_)) => Some(State::Failed(error)),
            (_, None) => None,
        };
        cx.notify();
    }
    fn undo_handoff_summary(&mut self, cx: &mut Context<Self>) {
        if let Some(State::Written { previous }) = self.handoff_summary.take() {
            self.handoff_editor = None;
            self.settings.handoff = Some(previous);
            self.save_settings(cx);
        }
        cx.notify();
    }
    /// The line under the card's text: the offer, its progress or its result.
    pub(super) fn handoff_summary_line(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let kind = Kind::from_id(&self.settings.pending_provider_switch.as_ref()?.from);
        let provider = kind.label();
        let line = div()
            .id("handoff-summary-line")
            .debug_selector(|| "handoff-summary-line".into())
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(px(11.5));
        let text = |text: String| div().flex_1().min_w_0().child(text);
        let pill = |id: &'static str, label: String| {
            tool_pill(id, label.clone())
                .debug_selector(move || id.into())
                .child(label)
        };
        let write = |label: String, cx: &mut Context<Self>| {
            pill("handoff-summary-write", label)
                .tab_index(0)
                .focus_visible(crate::theme::focus_ring)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.write_handoff_summary(cx);
                }))
        };
        Some(
            match &self.handoff_summary {
                Some(State::Writing { held, .. }) => line
                    .role(Role::Status)
                    .child(crate::session_mark::spinner(
                        "handoff-summary-spinner",
                        crate::pulse::Rate::Half,
                    ))
                    .child(
                        text(tr_fmt(
                            "{provider} is writing a summary. Send your message once you have read it, or cancel to send the text above.",
                            &[("provider", &provider)],
                        ))
                        .text_color(content(if *held { 1. } else { 0.55 })),
                    )
                    .child(
                        pill("handoff-summary-cancel", tr("Cancel").into())
                            .tab_index(0)
                            .focus_visible(crate::theme::focus_ring)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.handoff_summary = None;
                                cx.notify();
                            })),
                    ),
                Some(State::Written { .. }) => line
                    .role(Role::Status)
                    .child(
                        text(tr_fmt(
                            "Written by {provider}. Nothing has been sent yet.",
                            &[("provider", &provider)],
                        ))
                        .text_color(content(0.55)),
                    )
                    .child(
                        pill("handoff-summary-undo", tr("Use the previous text").into())
                            .tab_index(0)
                            .focus_visible(crate::theme::focus_ring)
                            .on_click(cx.listener(|this, _, _, cx| this.undo_handoff_summary(cx))),
                    ),
                Some(State::Failed(error)) => {
                    let line = line.role(Role::Status).child(
                        text(tr_fmt(
                            "{provider} couldn't write the summary: {error}",
                            &[("provider", &provider), ("error", error)],
                        ))
                        .text_color(content(0.75)),
                    );
                    match self.handoff_summary_writer() {
                        Some(_) => line.child(write(tr("Try again").into(), cx)),
                        None => line,
                    }
                }
                None => {
                    self.handoff_summary_writer()?;
                    line.child(
                        text(tr_fmt(
                            "For long work, {provider} can write a fuller summary. This uses its quota.",
                            &[("provider", &provider)],
                        ))
                        .text_color(content(0.55)),
                    )
                    .child(write(tr("Write summary").into(), cx))
                }
            }
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext, WindowHandle};
    use natsu_core::{store::Store, transcript::Transcript};
    use std::sync::Mutex;

    fn row(role: &str, text: &str) -> natsu_core::transcript::Row {
        natsu_core::transcript::Row {
            role: role.into(),
            text: text.into(),
            first: true,
            sent_at: None,
            delivered: false,
        }
    }
    /// A chat with Claude whose user just picked Codex.
    fn switched(cx: &mut TestAppContext) -> WindowHandle<Conversation> {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let summary = store.create("claude", "/work/natsu").unwrap();
        let store = Arc::new(Mutex::new(store));
        let window = cx.update(|cx| {
            input::bind(cx);
            crate::popover::bind(cx);
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| Conversation::new(summary, store, cx))
            })
            .unwrap()
        });
        cx.run_until_parked();
        window
            .update(cx, |view, _, cx| {
                view.loaded = true;
                view.summary.provider_id = Some("claude-session".into());
                view.summary.has_messages = true;
                view.model = Some("opus".into());
                let rows = vec![row("user", "Split the parser"), row("assistant", "Done.")];
                view.transcript.update(cx, |v, cx| v.patch(0, rows, cx));
                assert!(view.apply_model_pick(&ModelPicked(Kind::Codex, None), cx));
            })
            .unwrap();
        window
    }
    fn brief(view: &Conversation) -> String {
        view.settings.handoff.as_ref().unwrap().brief.clone()
    }
    fn shown(visual: &mut VisualTestContext, id: &'static str) -> bool {
        visual.refresh().unwrap();
        visual.debug_bounds(id).is_some()
    }

    #[gpui::test]
    fn the_previous_agent_writes_only_when_asked_and_its_text_waits_on_the_card(
        cx: &mut TestAppContext,
    ) {
        let window = switched(cx);
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        assert!(shown(visual, "handoff-summary-write"));
        let (jobs, asked) = std::sync::mpsc::channel();
        let local = window
            .update(visual, |view, _, cx| {
                assert!(view.handoff_summary.is_none(), "a switch asks nobody");
                view.write_handoff_summary_with(
                    move |job, _| {
                        jobs.send(job).unwrap();
                        Ok("The lexer is next, because the parser is split.".into())
                    },
                    cx,
                );
                // Enter before the summary is there sends nothing.
                view.input
                    .update(cx, |i, cx| i.set_text("Go on".into(), cx));
                view.send(cx);
                assert!(!view.busy);
                assert_eq!(view.input.read(cx).content.as_str(), "Go on");
                assert!(view.follow_ups.state.messages.is_empty());
                brief(view)
            })
            .unwrap();
        assert!(shown(visual, "handoff-summary-cancel"));
        assert!(!shown(visual, "handoff-edit-toggle"));
        visual.run_until_parked();

        let job = asked.try_recv().unwrap();
        assert_eq!(job.kind, Kind::Claude);
        assert_eq!(job.model.as_deref(), Some("opus"));
        assert!(job.prompt.contains("User: Split the parser"));
        assert!(shown(visual, "handoff-summary-undo"));
        window
            .update(visual, |view, _, cx| {
                assert_eq!(
                    brief(view),
                    "The lexer is next, because the parser is split."
                );
                assert!(!view.busy, "the user reads it first");
                // The old session was not used, so it can still be reopened.
                let pending = view.settings.pending_provider_switch.as_ref().unwrap();
                assert_eq!(pending.provider_id.as_deref(), Some("claude-session"));
                view.undo_handoff_summary(cx);
                assert_eq!(brief(view), local);
                assert!(!view.settings.handoff.as_ref().unwrap().edited);
            })
            .unwrap();
        assert!(shown(visual, "handoff-summary-write"));
    }

    #[gpui::test]
    fn a_cancelled_or_failed_summary_leaves_the_card_as_it_was(cx: &mut TestAppContext) {
        let window = switched(cx);
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        let (flags, stopped) = std::sync::mpsc::channel();
        let local = window
            .update(visual, |view, _, cx| {
                view.write_handoff_summary_with(
                    move |_, cancel| {
                        flags.send(cancel.load(Ordering::Relaxed)).unwrap();
                        Ok("Too late".into())
                    },
                    cx,
                );
                view.handoff_summary = None;
                brief(view)
            })
            .unwrap();
        visual.run_until_parked();
        assert!(stopped.try_recv().unwrap(), "cancelling stops the agent");
        window
            .update(visual, |view, _, cx| {
                assert_eq!(brief(view), local);
                assert!(view.handoff_summary.is_none());
                view.write_handoff_summary_with(|_, _| Err("API Error: 529".into()), cx);
            })
            .unwrap();
        visual.run_until_parked();
        window
            .update(visual, |view, _, _| {
                assert_eq!(brief(view), local);
                assert!(
                    matches!(&view.handoff_summary, Some(State::Failed(e)) if e.contains("529"))
                );
            })
            .unwrap();
        assert!(shown(visual, "handoff-summary-write"), "it can be retried");

        // Going back to the old agent drops the card and the run with it.
        window
            .update(visual, |view, _, cx| {
                view.write_handoff_summary_with(|_, _| Ok("Too late".into()), cx);
                assert!(view.apply_model_pick(&ModelPicked(Kind::Claude, None), cx));
            })
            .unwrap();
        visual.run_until_parked();
        window
            .update(visual, |view, _, _| {
                assert!(view.settings.handoff.is_none());
                assert!(view.handoff_summary.is_none());
                assert_eq!(view.summary.provider_id.as_deref(), Some("claude-session"));
            })
            .unwrap();
    }

    #[gpui::test]
    fn agents_that_cannot_write_now_are_not_offered(cx: &mut TestAppContext) {
        let window = switched(cx);
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        window
            .update(visual, |view, _, cx| {
                assert_eq!(view.handoff_summary_writer(), Some(Kind::Claude));
                view.busy = true;
                assert_eq!(view.handoff_summary_writer(), None, "still working");
                view.busy = false;
                let set = |view: &mut Conversation, from: &str, reason| {
                    let pending = view.settings.pending_provider_switch.as_mut().unwrap();
                    pending.from = from.into();
                    pending.reason = reason;
                };
                set(view, "claude", SwitchReason::ProviderError);
                assert!(view.handoff_summary_writer().is_some());
                set(view, "antigravity", SwitchReason::ManualSwitch);
                assert_eq!(view.handoff_summary_writer(), None, "it always has tools");
                set(view, "claude", SwitchReason::QuotaExhausted);
                assert_eq!(view.handoff_summary_writer(), None, "no quota left");
                cx.notify();
            })
            .unwrap();
        assert!(!shown(visual, "handoff-summary-line"));
    }

    #[gpui::test]
    fn the_agent_reads_the_turns_the_view_has_not_loaded(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!(
            "natsu-handoff-summary-{}-{}",
            std::process::id(),
            natsu_core::time::now_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("natsu.db");
        let mut store = Store::open_natsu(&path).unwrap();
        let id = store.create("claude", "/work/natsu").unwrap().id;
        let mut history = Transcript::default();
        for turn in 0..25 {
            history.begin("user");
            history.append(&format!("Question {turn}"));
            history.begin("assistant");
            history.append(&format!("Answer {turn} {}", "x".repeat(60_000)));
        }
        store.write_rows(id, 0, &history.rows).unwrap();
        drop(store);
        let store = Store::open_natsu(&path).unwrap();
        let session = store.sessions().unwrap().remove(0);
        let chat = cx.new(|cx| Conversation::new(session, Arc::new(Mutex::new(store)), cx));
        chat.update(cx, |chat, cx| chat.load(cx));
        cx.run_until_parked();
        let (jobs, asked) = std::sync::mpsc::channel();
        chat.update(cx, |chat, cx| {
            assert!(!chat.transcript.read(cx).history_complete());
            assert!(chat.apply_model_pick(&ModelPicked(Kind::Codex, None), cx));
            chat.write_handoff_summary_with(
                move |job, _| {
                    jobs.send(job.prompt).unwrap();
                    Err("done".into())
                },
                cx,
            );
        });
        cx.run_until_parked();
        let prompt = asked.try_recv().unwrap();
        let at = |text: &str| prompt.find(text).unwrap_or_else(|| panic!("no {text}"));
        assert!(at("User: Question 0\n") < at("User: Question 20\n"));
        assert!(at("User: Question 20\n") < at("User: Question 24\n"));
        drop(chat);
        let _ = std::fs::remove_dir_all(dir);
    }
}
