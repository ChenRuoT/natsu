use super::*;
use gpui::{Bounds, TestAppContext, VisualTestContext, WindowBounds, WindowOptions, point, size};
use std::sync::{Arc, Mutex};

type Requests = Arc<Mutex<Vec<Request>>>;

fn open(cx: &mut TestAppContext, shown: Cleanup) -> (gpui::WindowHandle<Inbox>, Requests) {
    let requests = Requests::default();
    let sent = requests.clone();
    let window = cx.update(|cx| {
        crate::shell::bind_keys(cx);
        cx.set_reduce_motion(true);
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(1100.), px(800.)));
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| {
                let store = natsu_core::store::Store::open(std::path::Path::new(":memory:"));
                let inbox = cx.new(|cx| {
                    let store = Arc::new(Mutex::new(store.unwrap()));
                    let mut inbox =
                        Inbox::new_inner(store, vec!["/repo".into()], "/repo".into(), false, cx);
                    inbox.cleanup = Some(Dialog::new(shown, "#42".into(), cx));
                    inbox
                });
                cx.subscribe(&inbox, move |_, event: &Event, _| {
                    if let Event::CleanUpWorktree(request) = event {
                        sent.lock().unwrap().push(request.as_ref().clone());
                    }
                })
                .detach();
                inbox
            },
        )
        .unwrap()
    });
    (window, requests)
}

fn shown() -> Cleanup {
    Cleanup {
        path: "/repo-worktrees/fix".into(),
        branch: "fix".into(),
        ..Default::default()
    }
}

fn click(visual: &mut VisualTestContext, id: &'static str) {
    let at = visual.debug_bounds(id).expect(id).center();
    visual.simulate_click(at, Default::default());
    visual.run_until_parked();
}

fn press(visual: &mut VisualTestContext, key: &str) {
    let keystroke = gpui::Keystroke::parse(key).unwrap();
    visual.simulate_event(gpui::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    visual.simulate_event(gpui::KeyUpEvent { keystroke });
    visual.run_until_parked();
}

#[gpui::test]
fn return_keeps_the_worktree_and_tab_reaches_the_other_answers(cx: &mut TestAppContext) {
    let (window, requests) = open(cx, shown());
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    assert!(visual.debug_bounds("merged-worktree-dialog").is_some());
    press(visual, "enter");
    assert!(visual.debug_bounds("merged-worktree-dialog").is_none());
    assert!(requests.lock().unwrap().is_empty());

    window
        .update(visual, |inbox, _, cx| {
            inbox.cleanup = Some(Dialog::new(shown(), "#42".into(), cx));
            cx.notify();
        })
        .unwrap();
    visual.run_until_parked();
    visual.simulate_keystrokes("tab");
    press(visual, "enter");
    let sent = requests.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert!(!sent[0].archive);
}

#[gpui::test]
fn lost_commits_and_changes_are_confirmed_one_by_one(cx: &mut TestAppContext) {
    let loss = Cleanup {
        changes: vec!["draft.txt".into()],
        commits: vec!["abc1234 Not pushed".into()],
        ignored: vec![".env".into()],
        ..shown()
    };
    let (window, requests) = open(cx, loss.clone());
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    for id in [
        "merged-worktree-changes",
        "merged-worktree-commits",
        "merged-worktree-ignored",
    ] {
        assert!(visual.debug_bounds(id).is_some(), "{id}");
    }
    click(visual, "merged-worktree-delete");
    click(visual, "merged-worktree-drop-changes");
    click(visual, "merged-worktree-archive");
    assert!(requests.lock().unwrap().is_empty());
    click(visual, "merged-worktree-drop-commits");
    click(visual, "merged-worktree-archive");
    let all = Confirmed {
        changes: true,
        commits: true,
    };
    let expected = Request {
        shown: loss.clone(),
        confirmed: all,
        archive: true,
    };
    assert_eq!(*requests.lock().unwrap(), [expected]);

    // Something new since then: show it, and ask again for all of it.
    let now = Cleanup {
        changes: vec!["draft.txt".into(), "more.txt".into()],
        ..loss
    };
    window
        .update(visual, |inbox, _, cx| {
            let changed = Refused::Changed(Some(Box::new(now.clone())));
            inbox.finish_cleanup(Err(changed), cx);
            let dialog = inbox.cleanup.as_ref().unwrap();
            assert_eq!(dialog.shown, now);
            assert!(dialog.error.is_some() && !dialog.can_delete());
            assert_eq!(dialog.confirmed, Confirmed::default());
        })
        .unwrap();
}

#[gpui::test]
fn a_locked_worktree_shows_why_and_cannot_be_deleted(cx: &mut TestAppContext) {
    let locked = Cleanup {
        locked: Some("on a USB drive".into()),
        changes: vec!["draft.txt".into()],
        ..shown()
    };
    let (window, requests) = open(cx, locked);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    assert!(visual.debug_bounds("merged-worktree-locked").is_some());
    assert!(
        visual
            .debug_bounds("merged-worktree-drop-changes")
            .is_none()
    );
    click(visual, "merged-worktree-delete");
    click(visual, "merged-worktree-archive");
    assert!(requests.lock().unwrap().is_empty());
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(visual.debug_bounds("merged-worktree-dialog").is_none());
}
