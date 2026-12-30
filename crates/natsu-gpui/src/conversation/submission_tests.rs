use super::*;
use gpui::{TestAppContext, WindowHandle};
use natsu_core::{store::Store, transcript::attachments};
use std::sync::Mutex;

fn conversation(cx: &mut TestAppContext) -> WindowHandle<Conversation> {
    let store = Store::open(Path::new(":memory:")).unwrap();
    // Fail after saving the turn, without ever launching a real provider.
    let mut summary = store
        .create("codex", "/missing/optimistic-send-project")
        .unwrap();
    summary.provider = "fixture".into();
    cx.update(|cx| {
        input::bind(cx);
        cx.open_window(Default::default(), |_, cx| {
            cx.new(|cx| {
                let mut view = Conversation::new(summary, Arc::new(Mutex::new(store)), cx);
                view.loaded = true;
                view
            })
        })
        .unwrap()
    })
}

#[gpui::test]
fn mono_messages_steer_the_ready_provider_once_and_keep_their_send_time(cx: &mut TestAppContext) {
    let window = conversation(cx);
    let (send, receive) = std::sync::mpsc::channel();
    window
        .update(cx, |view, _, cx| {
            view.summary.provider = "codex".into();
            view.configure_mono(
                natsu_core::mono::Mono::default(),
                "/tmp".into(),
                Default::default(),
                cx,
            );
            view.busy = true;
            view.controls = Some(send);
            let message = natsu_core::mono::Message {
                id: "follow-up".into(),
                text: "is".into(),
                sent_at: Some(1234),
                internal: false,
                error: None,
                attachments: vec!["/tmp/image.png".into()],
            };
            assert!(
                !view.mono_dispatch(&message, cx),
                "wait for provider readiness"
            );
            view.follow_ups.ready = true;
            assert!(view.mono_dispatch(&message, cx));
            let control = receive.try_recv().unwrap();
            let Decision::Steer(steer) = control.decision else {
                panic!("expected a real steer");
            };
            assert_eq!(steer.id, message.id);
            assert_eq!(steer.text, "is");
            assert_eq!(steer.sent_at, Some(1234));
            assert_eq!(
                steer.attachments,
                vec![std::path::PathBuf::from("/tmp/image.png")]
            );
            assert!(view.busy);
            assert!(
                !view.mono_dispatch(&message, cx),
                "do not send twice while acknowledgement is pending"
            );
            assert!(receive.try_recv().is_err());
            view.mono_message_delivered(message.id.clone(), cx);
            assert!(
                !view.mono_dispatch(&message, cx),
                "an acknowledged message cannot be resent"
            );
            let second = natsu_core::mono::Message {
                id: "next".into(),
                ..message
            };
            assert!(view.mono_dispatch(&second, cx));
            view.mono_message_failed(second.id.clone(), "Could not steer".into());
            assert_eq!(
                view.mono_take_failures(),
                vec![(second.id, "Could not steer".into())]
            );
            assert!(view.mono_ui.sending.is_none());
        })
        .unwrap();
}

#[gpui::test]
fn send_paints_before_storage_and_keeps_one_message_after_startup_failure(cx: &mut TestAppContext) {
    for text in [
        "First message".to_owned(),
        "🙂 café\n".repeat(400),
        String::new(),
    ] {
        let window = conversation(cx);
        let attachment = std::path::PathBuf::from("/missing/optimistic-attachment.png");
        let sent_at = window
            .update(cx, |view, _, cx| {
                view.attachments.push(attachment.clone());
                view.input
                    .update(cx, |input, cx| input.set_text(text.clone(), cx));
                view.send(cx);
                assert!(view.busy);
                assert!(view.summary.has_messages);
                assert!(view.input.read(cx).content.is_empty());
                assert!(view.attachments.is_empty());
                let rows = view.transcript.read(cx).source_rows();
                assert_eq!(
                    rows.iter()
                        .filter(|row| row.first && row.is_prompt())
                        .count(),
                    1
                );
                assert_eq!(
                    rows.iter()
                        .filter(|row| row.is_prompt())
                        .map(|row| row.text.as_str())
                        .collect::<String>(),
                    text
                );
                assert_eq!(rows.last().unwrap().role, "assistant");
                let manifest = rows
                    .iter()
                    .find(|row| row.role == attachments::ROLE)
                    .unwrap();
                assert_eq!(
                    attachments::paths(manifest).unwrap(),
                    std::slice::from_ref(&attachment)
                );
                assert!(
                    locked(&view.store)
                        .unwrap()
                        .load(view.summary.id)
                        .unwrap()
                        .rows
                        .is_empty(),
                    "the bubble must exist before the background save runs"
                );
                rows[0].sent_at
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |view, _, cx| {
                assert!(!view.busy);
                let rows = view.transcript.read(cx).source_rows();
                assert_eq!(
                    rows.iter()
                        .filter(|row| row.first && row.is_prompt())
                        .count(),
                    1
                );
                assert_eq!(
                    rows[0].sent_at, sent_at,
                    "acceptance keeps the original send time"
                );
                assert_eq!(rows.last().unwrap().role, "error");
                assert_eq!(
                    rows,
                    locked(&view.store)
                        .unwrap()
                        .load(view.summary.id)
                        .unwrap()
                        .rows
                );
                // A later send must append after the failed message, not replace it.
                view.input
                    .update(cx, |input, cx| input.set_text("Try again".into(), cx));
                view.send(cx);
                assert_eq!(
                    view.transcript
                        .read(cx)
                        .source_rows()
                        .iter()
                        .filter(|row| row.first && row.is_prompt())
                        .count(),
                    2
                );
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |view, _, cx| {
                let rows = view.transcript.read(cx).source_rows();
                assert_eq!(
                    rows.iter()
                        .filter(|row| row.first && row.is_prompt())
                        .count(),
                    2
                );
                assert_eq!(
                    rows,
                    locked(&view.store)
                        .unwrap()
                        .load(view.summary.id)
                        .unwrap()
                        .rows
                );
            })
            .unwrap();
    }
}

#[gpui::test]
fn worktree_setup_shows_the_prompt_immediately_and_preserves_it_on_failure(
    cx: &mut TestAppContext,
) {
    let window = conversation(cx);
    window
        .update(cx, |view, _, cx| {
            view.settings.new_worktree = true;
            view.settings.plan = true;
            view.input.update(cx, |input, cx| {
                input.set_text("Start in a worktree".into(), cx)
            });
            view.send(cx);
            assert!(view.busy && view.preparing_worktree);
            assert_eq!(view.status, "Creating worktree…");
            assert!(view.input.read(cx).content.is_empty());
            assert!(!view.settings.plan);
            assert_eq!(
                view.transcript.read(cx).source_rows()[0].text,
                "Start in a worktree"
            );
            view.input
                .update(cx, |input, cx| input.set_text("Follow up".into(), cx));
            view.send(cx);
            assert_eq!(view.follow_ups.state.messages[0].text, "Follow up");
            assert_eq!(view.follow_ups.state.messages[0].mode, None);
            view.input
                .update(cx, |input, cx| input.set_text("Unsent draft".into(), cx));
        })
        .unwrap();
    cx.run_until_parked();
    window
        .update(cx, |view, _, cx| {
            assert!(!view.busy && !view.preparing_worktree);
            assert_eq!(view.input.read(cx).content, "Unsent draft");
            assert!(view.follow_ups.state.paused);
            assert_eq!(view.follow_ups.state.messages[0].text, "Follow up");
            let rows = view.transcript.read(cx).source_rows();
            assert_eq!(rows[0].text, "Start in a worktree");
            assert_eq!(rows.last().unwrap().role, "error");
            assert_eq!(
                rows,
                locked(&view.store)
                    .unwrap()
                    .load(view.summary.id)
                    .unwrap()
                    .rows
            );
        })
        .unwrap();
}

#[gpui::test]
fn stopping_before_the_worker_runs_keeps_the_optimistic_message(cx: &mut TestAppContext) {
    for new_worktree in [false, true] {
        let window = conversation(cx);
        window
            .update(cx, |view, _, cx| {
                view.settings.new_worktree = new_worktree;
                view.input.update(cx, |input, cx| {
                    input.set_text("Keep this message".into(), cx)
                });
                view.send(cx);
                view.stop(natsu_core::agent::StopReason::Composer, cx);
                assert!(!view.busy);
                assert_eq!(
                    view.transcript.read(cx).source_rows()[0].text,
                    "Keep this message"
                );
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |view, _, cx| {
                assert!(!view.stopping);
                assert!(!view.preparing_worktree);
                let rows = view.transcript.read(cx).source_rows();
                assert_eq!(
                    rows.iter()
                        .filter(|row| row.first && row.is_prompt())
                        .count(),
                    1
                );
                assert_eq!(rows[0].text, "Keep this message");
                assert_eq!(
                    rows,
                    locked(&view.store)
                        .unwrap()
                        .load(view.summary.id)
                        .unwrap()
                        .rows
                );
                let turns = locked(&view.store)
                    .unwrap()
                    .agent_settings(view.summary.id)
                    .unwrap()
                    .unwrap_or_default()
                    .turns;
                // Native stops leave no row; the closed receipt keeps the stop
                // for completion reports after a reload.
                assert_eq!(
                    natsu_core::response::turn_end(rows, &turns),
                    natsu_core::response::TurnEnd::Stopped(Some(
                        natsu_core::agent::StopReason::Composer,
                    ))
                );
            })
            .unwrap();
    }
}

#[gpui::test]
fn new_chat_first_send_commits_once_even_when_provider_start_fails(cx: &mut TestAppContext) {
    let store = Store::open_natsu(Path::new(":memory:")).unwrap();
    let mut chat = store
        .new_chat("codex", "/missing/optimistic-send-project")
        .unwrap();
    // Same offline failure path as the optimistic submission tests above.
    chat.provider = "fixture".into();
    let id = chat.id;
    let db = Arc::new(Mutex::new(store));
    let win = cx.update(|cx| {
        input::bind(cx);
        cx.open_window(Default::default(), |_, cx| {
            cx.new(|cx| {
                let mut view = Conversation::new(chat, db.clone(), cx);
                view.loaded = true;
                view
            })
        })
        .unwrap()
    });
    win.update(cx, |view, _, cx| {
        view.input
            .update(cx, |input, cx| input.set_text("first prompt".into(), cx));
        view.attachments.push("/missing/new-chat.png".into());
        view.send(cx);
        assert!(view.busy);
        assert!(locked(&db).unwrap().sessions().unwrap().is_empty());
    })
    .unwrap();
    cx.run_until_parked();
    let store = locked(&db).unwrap();
    let sessions = store.sessions().unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, id);
    let history = store.load(id).unwrap();
    assert_eq!(history.rows.iter().filter(|row| row.is_prompt()).count(), 1);
    assert_eq!(history.rows[0].text, "first prompt");
    assert!(history.rows.iter().any(|row| row.role == attachments::ROLE));
}

fn click_button(visual: &mut gpui::VisualTestContext, selector: &'static str, click_count: usize) {
    visual.refresh().unwrap();
    let position = visual.debug_bounds(selector).unwrap().center();
    visual.simulate_mouse_move(position, None, Default::default());
    visual.simulate_event(gpui::MouseDownEvent {
        position,
        button: MouseButton::Left,
        modifiers: Default::default(),
        click_count,
        first_mouse: false,
    });
    visual.simulate_event(gpui::MouseUpEvent {
        position,
        button: MouseButton::Left,
        modifiers: Default::default(),
        click_count,
    });
    visual.refresh().unwrap();
}

#[gpui::test]
fn double_clicking_send_does_not_immediately_stop_the_turn(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let window = conversation(cx);
    let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
    window
        .update(visual, |view, _, cx| {
            view.input
                .update(cx, |input, cx| input.set_text("Hello".into(), cx));
            cx.notify();
        })
        .unwrap();

    // First click sends the message and records the send timestamp.
    click_button(visual, "send-or-stop", 1);
    window
        .update(visual, |view, _, cx| {
            assert!(view.input.read(cx).content.is_empty());
            assert!(view.last_send_click.is_some());
            // Keep the turn running (the synthetic "fixture" provider exits on refresh)
            // so the button renders in its Stop state at the same position.
            view.busy = true;
            view.stopping = false;
            cx.notify();
        })
        .unwrap();

    // Second half of a double-click (click_count = 2) is ignored.
    click_button(visual, "send-or-stop", 2);
    window
        .update(visual, |view, _, _| {
            assert!(view.busy);
            assert!(!view.stopping);
        })
        .unwrap();

    // A rapid single click still inside the post-send cooldown is also ignored.
    click_button(visual, "send-or-stop", 1);
    window
        .update(visual, |view, _, _| {
            assert!(view.busy);
            assert!(!view.stopping);
        })
        .unwrap();

    // After the cooldown expires, a double-click (click_count = 2) is still ignored,
    // while a deliberate single click stops the turn immediately.
    window
        .update(visual, |view, _, _| {
            view.last_send_click = Some(Instant::now() - SEND_STOP_COOLDOWN);
        })
        .unwrap();
    click_button(visual, "send-or-stop", 2);
    window
        .update(visual, |view, _, _| {
            assert!(view.busy);
            assert!(!view.stopping);
        })
        .unwrap();

    click_button(visual, "send-or-stop", 1);
    window
        .update(visual, |view, _, _| {
            assert!(!view.busy);
            assert!(view.stopping);
        })
        .unwrap();
}

#[gpui::test]
fn a_turn_shows_only_notices_beside_the_composer(cx: &mut TestAppContext) {
    let window = conversation(cx);
    let (tx, _rx) = std::sync::mpsc::channel();
    let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
    let shown = |visual: &mut gpui::VisualTestContext| {
        visual.refresh().unwrap();
        visual.debug_bounds("provider-status").is_some()
    };
    window
        .update(visual, |view, _, _| {
            view.summary.provider = "claude".into();
            view.summary.provider_id = Some("session-1".into());
            view.busy = true;
            view.controls = Some(tx);
        })
        .unwrap();

    // What the provider reports during a turn stays out of the footer.
    for status in [
        "Connecting…",
        "Preparing handoff…",
        "Streaming…",
        "Working…",
    ] {
        window
            .update(visual, |view, _, cx| {
                view.status = status.into();
                assert_eq!(view.footer_status(), None, "{status}");
                cx.notify();
            })
            .unwrap();
        assert!(!shown(visual), "{status}");
    }

    // A refused command says why, and the next provider update keeps it.
    let refusal = tr("Wait for the current turn and queued messages before compacting context.");
    window
        .update(visual, |view, _, cx| {
            view.input
                .update(cx, |input, cx| input.set_text("/compact".into(), cx));
            view.send(cx);
            view.status = "Streaming…".into();
            assert_eq!(view.footer_status(), Some(refusal));
            assert_eq!(view.input.read(cx).content, "/compact");
            cx.notify();
        })
        .unwrap();
    assert!(shown(visual));

    // The turn's end drops it, and a finished turn's error still shows.
    window
        .update(visual, |view, _, cx| {
            view.busy = false;
            view.controls = None;
            view.status = "Ready".into();
            assert_eq!(view.footer_status(), None);
            view.status = "Network timeout".into();
            assert_eq!(view.footer_status(), Some("Network timeout"));
            view.begin_turn(cx);
            assert_eq!(view.footer_status(), None);
            // Compaction is a turn of its own; its progress shows.
            view.show_notice(tr("Compacting context…"), cx);
            assert_eq!(view.footer_status(), Some(tr("Compacting context…")));
        })
        .unwrap();
    assert!(shown(visual));
}

#[gpui::test]
fn compact_context_shows_wait_status_while_turn_is_running(cx: &mut TestAppContext) {
    let window = conversation(cx);
    let (tx, _rx) = std::sync::mpsc::channel();
    let expected = tr("Wait for the current turn and queued messages before compacting context.");
    window
        .update(cx, |view, _, cx| {
            view.summary.provider = "claude".into();
            view.summary.provider_id = Some("session-1".into());
            view.busy = true;
            view.controls = Some(tx);
            view.input
                .update(cx, |input, cx| input.set_text("/compact".into(), cx));

            view.send(cx);
            assert_eq!(view.status, expected);
            assert_eq!(view.input.read(cx).content, "/compact");

            // While stopping, /compact also reports the wait status safely.
            view.busy = false;
            view.controls = None;
            view.stopping = true;
            view.status.clear();
            view.compact_context(cx);
            assert_eq!(view.status, expected);
            assert_eq!(view.input.read(cx).content, "/compact");
        })
        .unwrap();
}
