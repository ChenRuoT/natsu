use super::*;
use gpui::{TestAppContext, WindowHandle};
use natsu_core::store::Store;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, mpsc};
struct Setup {
    window: WindowHandle<Shell>,
    manager: Entity<Monos>,
    id: String,
    project: String,
    session: i64,
    root: PathBuf,
    store: Database,
}

#[gpui::test]
fn missing_document_uses_error_cards_without_moving_content(cx: &mut TestAppContext) {
    let s = setup(cx);
    let visual = &mut gpui::VisualTestContext::from_window(s.window.into(), cx);
    visual.run_until_parked();
    visual.refresh().unwrap();
    let body = visual.debug_bounds("main-pane-frame").unwrap();
    s.manager.update(visual, |m, cx| {
        m.failed_reports.insert("failed-report".into());
        m.open_document("deleted-document", cx);
    });
    visual.run_until_parked();
    visual.refresh().unwrap();
    assert_eq!(
        s.manager
            .read_with(visual, |m, _| m.error.clone())
            .as_deref(),
        Some("Document unavailable. It may have been deleted.")
    );
    let error = visual.debug_bounds("mono-error").unwrap();
    let viewport = s
        .window
        .update(visual, |_, w, _| w.viewport_size())
        .unwrap();
    assert_eq!(error.top(), px(12.));
    assert_eq!(error.right(), viewport.width - px(12.));
    assert_eq!(error.size.width, px(360.));
    assert_eq!(visual.debug_bounds("main-pane-frame").unwrap(), body);

    let close = visual.debug_bounds("mono-error-close").unwrap();
    visual.simulate_click(close.center(), Default::default());
    visual.run_until_parked();
    visual.refresh().unwrap();
    assert!(visual.debug_bounds("mono-error").is_none());
    s.manager.read_with(visual, |m, _| {
        assert!(m.error.is_none());
        assert!(m.failed_reports.is_empty());
        assert!(
            m.settings.is_some(),
            "dismissing an error keeps settings open"
        );
        assert_eq!(m.active.as_deref(), Some(s.id.as_str()));
    });
}

#[gpui::test]
fn saved_desktop_mono_opens_in_actual_manager_without_replacing_its_conversation(
    cx: &mut TestAppContext,
) {
    let db = Store::open_natsu(std::path::Path::new(":memory:")).unwrap();
    let session = db.create("codex", "/saved-project").unwrap();
    let original = db.persisted_session_id(session.id).unwrap();
    let settings = Settings {
        model: Some("gpt-6.1-sol".into()),
        access: AccessMode::Auto,
        ..Default::default()
    };
    db.configure_agent(session.id, "codex", &settings).unwrap();
    let mut roster = Roster::default();
    roster.monos.push(Mono {
        id: "desktop-original-mono".into(),
        session_id: Some(session.id),
        name: "Big Boss".into(),
        mascot: "ghost".into(),
        color: 0xe25a9e,
        projects: vec!["/saved-project".into()],
        ..Default::default()
    });
    roster.save(&db).unwrap();
    let summaries = db.sessions().unwrap();
    let store = Arc::new(Mutex::new(db));
    let database = store.clone();
    let window = cx.update(|cx| {
        cx.open_window(Default::default(), |_, cx| {
            cx.new(|cx| Shell::new(database, summaries, "/saved-project".into(), None, cx))
        })
        .unwrap()
    });
    cx.run_until_parked();
    let manager = window
        .update(cx, |shell, _, _| shell.mono_manager())
        .unwrap();
    window
        .update(cx, |_, window, cx| {
            manager.update(cx, |m, cx| m.open("desktop-original-mono", window, cx));
        })
        .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        manager.update(cx, |m, cx| {
            m.ensure_chat("desktop-original-mono", cx);
            let mono = m.current().unwrap();
            assert_eq!(mono.id, "desktop-original-mono");
            assert_eq!(mono.session_id, Some(session.id));
            assert_eq!(mono.name, "Big Boss");
            assert_eq!(mono.mascot, "ghost");
            let chat = m.chats[&mono.id].read(cx);
            assert_eq!(chat.summary.id, session.id);
            assert_eq!(chat.summary.provider, "codex");
            assert_eq!(chat.settings.model.as_deref(), Some("gpt-6.1-sol"));
            assert_eq!(m.chats.len(), 1);
        });
    });
    let db = locked(&store).unwrap();
    assert_eq!(db.sessions().unwrap().len(), 1);
    assert_eq!(db.persisted_session_id(session.id).unwrap(), original);
}

#[gpui::test]
fn settings_reset_restores_only_mono_soul_and_name(cx: &mut TestAppContext) {
    let s = setup(cx);
    mono::files::save(&s.root, &s.id, None, "SOUL.md", "# Custom soul", None).unwrap();
    mono::files::save(&s.root, &s.id, None, "MEMORY.md", "Keep this memory", None).unwrap();
    let before = cx.update(|cx| {
        s.manager.update(cx, |m, cx| {
            m.roster.get_mut(&s.id).unwrap().name = "Custom name".into();
            m.save(cx);
            m.roster.get(&s.id).unwrap().clone()
        })
    });
    cx.run_until_parked();
    let _reset = cx.update(|cx| s.manager.update(cx, |m, cx| m.reset_defaults(&s.id, cx)));
    cx.run_until_parked();
    let roster = Roster::load(&locked(&s.store).unwrap()).unwrap();
    let after = roster.get(&s.id).unwrap();
    assert!(after.name.is_empty());
    assert_eq!(after.session_id, before.session_id);
    assert_eq!(after.projects, before.projects);
    assert_eq!(after.habit_sessions, before.habit_sessions);
    let files = mono::files::load(&s.root, &s.id, None).unwrap();
    assert_eq!(files.soul.as_deref(), Some(mono::DEFAULT_SOUL));
    assert_eq!(files.memory, "Keep this memory");
}

#[gpui::test]
fn detail_pages_slide_over_the_overview_and_back_without_recreating_content(
    cx: &mut TestAppContext,
) {
    for kind in ["markdown", "html", "session"] {
        cx.update(|cx| cx.set_reduce_motion(true));
        let s = setup(cx);
        let session = s
            .window
            .update(cx, |shell, _, _| shell.workspace.active.unwrap())
            .unwrap();
        s.window
            .update(cx, |_, _, cx| {
                s.manager.update(cx, |m, cx| {
                    m.settings = None;
                    m.overview_tab = OverviewTab::Documents;
                    m.roster
                        .get_mut(&s.id)
                        .unwrap()
                        .documents
                        .push(mono::Document {
                            id: "slide-document".into(),
                            kind: kind.into(),
                            title: "Slide document".into(),
                            summary: String::new(),
                            body: "# Document\n\nKeep this reader alive.".into(),
                            created_at: 1,
                            updated_at: 1,
                        });
                    cx.notify();
                });
            })
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(s.window.into(), cx);
        visual.run_until_parked();
        visual.update(|_, cx| cx.set_reduce_motion(false));
        let action = if kind == "session" {
            json!({"type":"session", "sessionId":session})
        } else {
            json!({"type":"document", "documentId":"slide-document"})
        };
        s.window
            .update(visual, |_, _, cx| {
                s.manager
                    .update(cx, |m, cx| m.card_action(&s.id, &action, cx))
            })
            .unwrap();
        visual.run_until_parked();
        let page: &'static str = Box::leak(
            format!(
                "mono-detail-page-{}",
                if kind == "session" {
                    format!("session:{session}")
                } else {
                    "document:slide-document".into()
                }
            )
            .into_boxed_str(),
        );
        let advance = |visual: &mut gpui::VisualTestContext, ms| {
            let details = s.manager.read_with(visual, |m, _| m.details.clone());
            details.update(visual, |d, cx| d.elapsed(Duration::from_millis(ms), cx));
            visual
                .update_window(s.window.into(), |_, w, cx| {
                    w.simulate_next_frame(cx);
                    w.draw(cx).clear(cx);
                })
                .unwrap();
        };
        advance(visual, 70);
        let stack = visual.debug_bounds("mono-detail-stack").unwrap();
        let incoming = visual.debug_bounds(page).unwrap();
        assert!(incoming.left() > stack.left() && incoming.left() < stack.right());
        assert_eq!(
            incoming.size, stack.size,
            "sliding pages keep their full layout size"
        );
        assert!(visual.debug_bounds("mono-detail-base").unwrap().left() < stack.left());
        advance(visual, 1000);
        assert_eq!(visual.debug_bounds(page).unwrap().left(), stack.left());
        let reader = s.manager.read_with(visual, |m, cx| match kind {
            "html" => m.html_documents["slide-document"].entity_id(),
            "session" => m
                .owner
                .upgrade()
                .unwrap()
                .read(cx)
                .mono_session_entity(session)
                .unwrap()
                .entity_id(),
            _ => m.documents["slide-document"].entity_id(),
        });
        assert_eq!(
            s.manager
                .read_with(visual, |m, cx| m.native_detail_content(cx)),
            kind == "html"
        );
        let back = visual.debug_bounds("mono-page-back").unwrap().center();
        visual.simulate_click(back, Default::default());
        visual.run_until_parked();
        advance(visual, 70);
        let outgoing = visual
            .debug_bounds(page)
            .expect("Back keeps the outgoing page mounted");
        assert!(outgoing.left() > stack.left() && outgoing.left() < stack.right());
        advance(visual, 1000);
        assert!(visual.debug_bounds(page).is_none());
        assert_eq!(
            visual.debug_bounds("mono-detail-base").unwrap().left(),
            stack.left()
        );
        assert!(
            !s.manager
                .read_with(visual, |m, cx| m.native_detail_content(cx))
        );

        visual.update(|_, cx| cx.set_reduce_motion(true));
        s.window
            .update(visual, |_, _, cx| {
                s.manager
                    .update(cx, |m, cx| m.card_action(&s.id, &action, cx))
            })
            .unwrap();
        visual.run_until_parked();
        assert_eq!(visual.debug_bounds(page).unwrap().left(), stack.left());
        s.manager.read_with(visual, |m, cx| {
            let reopened = match kind {
                "html" => m.html_documents["slide-document"].entity_id(),
                "session" => m
                    .owner
                    .upgrade()
                    .unwrap()
                    .read(cx)
                    .mono_session_entity(session)
                    .unwrap()
                    .entity_id(),
                _ => m.documents["slide-document"].entity_id(),
            };
            assert_eq!(reader, reopened);
        });
        visual.update(|_, cx| cx.set_reduce_motion(false));
        s.window
            .update(visual, |_, w, cx| {
                s.manager.update(cx, |m, cx| {
                    m.close(cx);
                    m.open(&s.id, w, cx);
                });
            })
            .unwrap();
        visual.run_until_parked();
        let tab = if kind == "session" {
            OverviewTab::Sessions
        } else {
            OverviewTab::Documents
        };
        assert_eq!(
            visual.debug_bounds(page).unwrap().left(),
            stack.left(),
            "returning to a Mono shows its remembered page in place, without sliding"
        );
        assert_eq!(s.manager.read_with(visual, |m, _| m.overview_tab), tab);
    }
}
#[gpui::test]
fn each_mono_remembers_its_details_tab_and_open_session(cx: &mut TestAppContext) {
    let s = setup(cx);
    let session = s
        .window
        .update(cx, |shell, _, _| shell.workspace.active.unwrap())
        .unwrap();
    let action = json!({"type":"session", "sessionId":session});
    let other = s
        .window
        .update(cx, |_, w, cx| {
            s.manager.update(cx, |m, cx| {
                m.card_action(&s.id, &action, cx);
                m.create(vec![s.project.clone()], w, cx);
                m.active.clone().unwrap()
            })
        })
        .unwrap();
    cx.run_until_parked();
    assert_ne!(other, s.id);
    let view = |cx: &mut TestAppContext| {
        s.manager.read_with(cx, |m, _| {
            (m.active.clone().unwrap(), m.overview_tab, m.route.clone())
        })
    };
    assert_eq!(view(cx), (other.clone(), OverviewTab::Overview, None));
    s.window
        .update(cx, |_, w, cx| {
            s.manager.update(cx, |m, cx| {
                m.select_overview(OverviewTab::Habits, cx);
                m.open(&s.id, w, cx);
            })
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        view(cx),
        (
            s.id.clone(),
            OverviewTab::Sessions,
            Some(Route::Session(session))
        )
    );
    // An archived session falls back to the list; the other Mono keeps its tab.
    s.window
        .update(cx, |shell, w, cx| {
            s.manager.update(cx, |m, cx| m.open(&other, w, cx));
            shell.mono_remove(session, false, w, cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(view(cx), (other.clone(), OverviewTab::Habits, None));
    s.window
        .update(cx, |_, w, cx| {
            s.manager.update(cx, |m, cx| m.open(&s.id, w, cx))
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(view(cx), (s.id.clone(), OverviewTab::Sessions, None));
    // A card from another Mono's chat switches to that Mono's own view and
    // leaves the one it came from intact.
    let pr = json!({"type":"pr", "repo":"o/r", "number":1});
    s.manager.update(cx, |m, cx| m.card_action(&other, &pr, cx));
    assert_eq!(view(cx), (other.clone(), OverviewTab::Habits, None));
    s.window
        .update(cx, |_, w, cx| {
            s.manager.update(cx, |m, cx| m.open(&s.id, w, cx))
        })
        .unwrap();
    assert_eq!(view(cx), (s.id.clone(), OverviewTab::Sessions, None));
}

#[gpui::test]
fn a_card_switching_monos_shows_the_target_monos_habits(cx: &mut TestAppContext) {
    let s = setup(cx);
    let mut h = Habit::new(
        "Daily review".into(),
        "Review changes.".into(),
        habits::Schedule::default(),
        natsu_core::time::now_ms(),
    )
    .unwrap();
    h.id = "target-habit".into();
    habits::update(&s.root, &s.id, |all| {
        all.push(h.clone());
        Ok(())
    })
    .unwrap();
    let other = s
        .window
        .update(cx, |_, w, cx| {
            s.manager.update(cx, |m, cx| {
                m.open(&s.id, w, cx);
                m.create(vec![s.project.clone()], w, cx);
                m.active.clone().unwrap()
            })
        })
        .unwrap();
    cx.run_until_parked();
    assert!(s.manager.read_with(cx, |m, _| m.habits.is_empty()));
    let ids = |cx: &mut TestAppContext| {
        s.manager.read_with(cx, |m, _| {
            m.habits.iter().map(|h| h.id.clone()).collect::<Vec<_>>()
        })
    };
    // Back on the first Mono, then a card from the second's chat switches over.
    s.window
        .update(cx, |_, w, cx| {
            s.manager.update(cx, |m, cx| m.open(&s.id, w, cx))
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(ids(cx), vec!["target-habit".to_string()]);
    let pr = json!({"type":"pr", "repo":"o/r", "number":1});
    s.manager.update(cx, |m, cx| m.card_action(&other, &pr, cx));
    assert!(
        ids(cx).is_empty(),
        "the previous Mono's habits must not linger"
    );
    cx.run_until_parked();
    assert_eq!(
        s.manager.read_with(cx, |m, _| m.active.clone()),
        Some(other)
    );
    assert!(ids(cx).is_empty());
}

#[gpui::test]
fn a_document_deleted_by_the_desktop_while_its_mono_is_inactive_returns_to_documents(
    cx: &mut TestAppContext,
) {
    let s = setup_shared(cx);
    let doc = "saved-document";
    // The desktop app writes the same SQLite file through its own connection.
    let desktop =
        rusqlite::Connection::open(std::path::Path::new(&s.project).join("native.sqlite")).unwrap();
    let original = locked(&s.store)
        .unwrap()
        .persisted_session_id(s.session)
        .unwrap();
    desktop
        .execute(
            "INSERT INTO notes(id,slug,title,body,tags_json,created_at,updated_at,content_kind,artifact_kind)
             VALUES(?1,?1,'Saved document','# Saved\n\nBody.','[]',10,20,'artifact','document')",
            [doc],
        )
        .unwrap();
    let blocks = json!([{"id":"reply","role":"assistant","text":"Saved it.",
        "artifactCards":[{"id":doc,"kind":"document","title":"Saved document","summary":""}]}]);
    desktop
        .execute(
            "UPDATE sessions SET blocks_json=?2 WHERE id=?1",
            rusqlite::params![original, blocks.to_string()],
        )
        .unwrap();
    s.manager.update(cx, |m, cx| m.refresh_work(&s.id, cx));
    cx.run_until_parked();
    let listed = |cx: &mut TestAppContext| {
        s.manager.read_with(cx, |m, _| {
            m.roster
                .get(&s.id)
                .unwrap()
                .documents
                .iter()
                .any(|d| d.id == doc)
        })
    };
    assert!(listed(cx), "the chat's card lists the saved document");

    // Open it on this Mono, then switch to another.
    let action = json!({"type":"document", "documentId":doc});
    s.manager
        .update(cx, |m, cx| m.card_action(&s.id, &action, cx));
    cx.run_until_parked();
    s.manager.read_with(cx, |m, _| {
        assert_eq!(m.route, Some(Route::Document(doc.into())));
        assert!(m.work.documents.contains_key(doc));
    });
    let other = s
        .window
        .update(cx, |_, w, cx| {
            s.manager.update(cx, |m, cx| {
                m.create(vec![s.project.clone()], w, cx);
                m.active.clone().unwrap()
            })
        })
        .unwrap();
    cx.run_until_parked();
    assert_ne!(other, s.id);

    // The desktop deletes the artifact (src-tauri/src/artifacts.rs). Its card
    // stays in the transcript, so the Mono keeps a placeholder entry.
    desktop
        .execute(
            "DELETE FROM notes WHERE id = ?1 AND content_kind = 'artifact'",
            [doc],
        )
        .unwrap();
    s.window
        .update(cx, |_, w, cx| {
            s.manager.update(cx, |m, cx| m.open(&s.id, w, cx))
        })
        .unwrap();
    cx.run_until_parked();
    assert!(listed(cx), "the placeholder entry survives the deletion");
    s.manager.read_with(cx, |m, _| {
        assert_eq!(m.active.as_deref(), Some(s.id.as_str()));
        assert_eq!(m.overview_tab, OverviewTab::Documents);
        assert_eq!(m.route, None, "the deleted document's page is not restored");
        assert!(!m.work.documents.contains_key(doc));
        assert!(!m.documents.contains_key(doc));
        assert!(
            m.panel_views
                .values()
                .all(|v| v.route != Some(Route::Document(doc.into())))
        );
    });
}

#[gpui::test]
fn an_unavailable_document_page_keeps_its_back_control(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let s = setup(cx);
    s.manager.update(cx, |m, cx| {
        m.settings = None;
        m.overview_tab = OverviewTab::Documents;
        m.route = Some(Route::Document("never-loaded".into()));
        cx.notify();
    });
    let visual = &mut gpui::VisualTestContext::from_window(s.window.into(), cx);
    visual.run_until_parked();
    visual.refresh().unwrap();
    let back = visual
        .debug_bounds("mono-page-back")
        .expect("an unavailable document still offers Back");
    visual.simulate_click(back.center(), Default::default());
    visual.run_until_parked();
    assert_eq!(s.manager.read_with(visual, |m, _| m.route.clone()), None);
}

#[test]
fn restored_panel_views_keep_only_pages_whose_subject_exists() {
    let view = |route| PanelView {
        tab: OverviewTab::Habits,
        previous: OverviewTab::Overview,
        route: Some(route),
    };
    let missing = view(Route::Session(7)).restored(|_| false);
    assert_eq!((missing.tab, missing.route), (OverviewTab::Habits, None));
    let kept = view(Route::Document("d".into())).restored(|_| true);
    assert_eq!(kept.route, Some(Route::Document("d".into())));
    assert_eq!(
        view(Route::Habit("h".into())).restored(|_| true).route,
        None
    );
}

fn setup(cx: &mut TestAppContext) -> Setup {
    setup_with(cx, |path| Store::open(path).unwrap())
}
/// `setup` over the desktop's shared database, at `<project>/native.sqlite`.
fn setup_shared(cx: &mut TestAppContext) -> Setup {
    setup_with(cx, |path| Store::open_natsu(path).unwrap())
}
fn setup_with(cx: &mut TestAppContext, open: impl FnOnce(&std::path::Path) -> Store) -> Setup {
    let dir = std::env::temp_dir().join(format!("native-monos-{}", mono::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let project = dir.to_string_lossy().to_string();
    let store = Arc::new(Mutex::new(open(&dir.join("native.sqlite"))));
    let db = store.clone();
    let cwd = project.clone();
    let window = cx.update(|cx| {
        cx.open_window(Default::default(), |_, cx| {
            cx.new(|cx| Shell::new(db, Vec::new(), cwd, None, cx))
        })
        .unwrap()
    });
    cx.run_until_parked();
    let manager = window
        .update(cx, |shell, _, cx| {
            // These tests were written for the Focused layout.
            shell.workspace.classic_layout = false;
            shell.layout_changed(cx);
            shell.workspace.right_panel_open = true;
            cx.notify();
            shell.mono_manager()
        })
        .unwrap();
    let handle: gpui::AnyWindowHandle = window.into();
    handle
        .update(cx, |_, w, cx| {
            manager.update(cx, |m, cx| m.create(vec![project.clone()], w, cx))
        })
        .unwrap();
    cx.run_until_parked();
    let (id, session, root) = cx.update(|cx| {
        let m = manager.read(cx);
        let mono = m.current().unwrap();
        (mono.id.clone(), mono.session_id.unwrap(), m.root.clone())
    });
    Setup {
        window,
        manager,
        id,
        project,
        session,
        root,
        store,
    }
}

#[gpui::test]
fn a_monos_diff_loads_and_its_comments_belong_to_the_mono(cx: &mut TestAppContext) {
    let s = setup(cx);
    let git = |args: &[&str]| {
        let identity = ["-c", "user.name=T", "-c", "user.email=t@example.com"];
        let done = std::process::Command::new("git")
            .args(identity)
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(&s.project)
            .output()
            .unwrap();
        assert!(done.status.success(), "{done:?}");
    };
    let file = std::path::Path::new(&s.project).join("a.txt");
    std::fs::write(&file, "base\n").unwrap();
    git(&["init"]);
    git(&["add", "a.txt"]);
    git(&["commit", "-m", "base"]);
    std::fs::write(&file, "edited\n").unwrap();
    let handle: gpui::AnyWindowHandle = s.window.into();
    let review = handle
        .update(cx, |_, window, cx| {
            s.manager.update(cx, |m, cx| m.open_all_changes(window, cx))
        })
        .unwrap();
    cx.run_until_parked();
    let diff = review
        .read_with(cx, |review, _| review.loaded_diff())
        .expect("the diff loads instead of showing a spinner for good");
    diff.update(cx, |view, _| view.queue_for_test("for the Mono"));
    cx.update(|cx| {
        let owner = crate::diff_view::DraftOwner::Mono;
        crate::diff_view::forget(&owner("another".into()), cx);
        assert_eq!(diff.read(cx).queued_for_test(), ["for the Mono"]);
        crate::diff_view::forget(&owner(s.id.clone()), cx);
        assert!(diff.read(cx).queued_for_test().is_empty());
    });
}

#[gpui::test]
fn mono_switch_updates_inherited_model_before_save_completes(cx: &mut TestAppContext) {
    let s = setup(cx);
    s.manager.update(cx, |m, cx| {
        m.chats[&s.id].update(cx, |chat, cx| {
            chat.settings.model = Some("old".into());
            for model in [Some("new".to_owned()), None] {
                chat.mono_config(
                    natsu_core::provider::Kind::Claude,
                    model.clone(),
                    Default::default(),
                    cx,
                )
                .unwrap();
                // Both the scheduler and sessions.start clone this live snapshot.
                assert_eq!(chat.settings.model, model);
            }
        });
    });
}

#[gpui::test]
fn heartbeat_runs_keep_the_monos_selected_permissions(cx: &mut TestAppContext) {
    for mode in [
        AccessMode::ReadOnly,
        AccessMode::Supervised,
        AccessMode::AutoAcceptEdits,
        AccessMode::Auto,
        AccessMode::FullAccess,
    ] {
        let s = setup(cx);
        s.manager.update(cx, |m, cx| {
            m.chats[&s.id].update(cx, |chat, _| {
                // Avoid catalog probes or provider requests: exercise the actual
                // background runner, stopping before it dispatches a prompt.
                chat.settings.access = mode;
                chat.settings.usage_limit = Some(Default::default());
            });
            m.start_heartbeat(&s.id, "Check for follow-ups".into(), cx);
        });
        cx.run_until_parked();
        s.manager.read_with(cx, |m, cx| {
            assert!(m.error.is_none(), "heartbeat failed: {:?}", m.error);
            let run = &m.running[&m.active_run.expect("heartbeat session was created")];
            assert_eq!(run.view.read(cx).settings.access, mode);
            assert!(
                !run.view.read(cx).busy,
                "the fixture must not start a provider"
            );
        });
    }
}

fn call(
    s: &Setup,
    request: &str,
    action: &str,
    input: Value,
    cx: &mut TestAppContext,
) -> mpsc::Receiver<Result<Value, String>> {
    let (reply, rx) = mpsc::channel();
    let call = mono::bridge::Call {
        session: s.session,
        request_id: request.into(),
        action: action.into(),
        input,
        reply,
    };
    let handle: gpui::AnyWindowHandle = s.window.into();
    handle
        .update(cx, |_, w, cx| {
            s.manager.update(cx, |m, cx| m.app_call(call, w, cx))
        })
        .unwrap();
    cx.run_until_parked();
    rx
}
#[gpui::test]
fn settings_match_react_dialog_and_left_navigation_geometry(cx: &mut TestAppContext) {
    let s = setup(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    let visual = &mut gpui::VisualTestContext::from_window(s.window.into(), cx);
    visual.run_until_parked();
    let dialog = visual.debug_bounds("mono-settings-dialog").unwrap();
    let nav = visual.debug_bounds("mono-settings-navigation").unwrap();
    let viewport = s
        .window
        .update(visual, |_, w, _| w.viewport_size())
        .unwrap();
    assert_eq!(
        dialog.size.width + px(2.),
        px(880.).min(viewport.width - px(24.))
    );
    assert!((dialog.center().x - viewport.width / 2.).abs() <= px(1.));
    assert_eq!(nav.size.width, px(192.));
    for section in ["General", "Soul", "Memory"] {
        let row = visual
            .debug_bounds(Box::leak(
                format!("mono-settings-{section}").into_boxed_str(),
            ))
            .unwrap();
        let icon = visual
            .debug_bounds(Box::leak(
                format!("mono-settings-icon-{section}").into_boxed_str(),
            ))
            .unwrap();
        let label = visual
            .debug_bounds(Box::leak(
                format!("mono-settings-label-{section}").into_boxed_str(),
            ))
            .unwrap();
        assert_eq!(row.size.height, px(32.));
        assert_eq!(icon.left() - row.left(), px(10.));
        assert_eq!(label.left() - icon.right(), px(10.));
    }
    assert_eq!(
        visual.debug_bounds("mono-look").unwrap().size,
        gpui::size(px(80.), px(80.))
    );
    assert_eq!(
        visual.debug_bounds("mono-name-field").unwrap().size,
        gpui::size(px(256.), px(32.))
    );
}

#[gpui::test]
fn settings_color_popover_follows_its_mascot_when_the_window_resizes(cx: &mut TestAppContext) {
    let s = setup(cx);
    cx.update(|cx| {
        crate::shell::bind_keys(cx);
        crate::popover::bind(cx);
    });
    let visual = &mut gpui::VisualTestContext::from_window(s.window.into(), cx);
    visual.run_until_parked();
    let face = visual.debug_bounds("mono-look").unwrap();
    visual.simulate_click(face.center(), Default::default());
    visual.run_until_parked();
    for size in [
        gpui::size(px(1300.), px(900.)),
        gpui::size(px(1050.), px(760.)),
    ] {
        visual.simulate_resize(size);
        visual.run_until_parked();
        let face = visual.debug_bounds("mono-look").unwrap();
        let picker = visual.debug_bounds("mono-settings-look-picker").unwrap();
        assert!((picker.center().x - face.center().x).abs() <= px(1.));
        assert!(picker.top() >= face.bottom());
    }
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    visual.update(|_, cx| {
        let m = s.manager.read(cx);
        assert!(m.picker.is_none());
        assert!(m.settings.is_some());
    });
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    visual.update(|_, cx| assert!(s.manager.read(cx).settings.is_none()));
}

#[gpui::test]
fn memory_editor_saves_with_enter_and_stays_open_for_the_next_fact(cx: &mut TestAppContext) {
    let s = setup(cx);
    cx.update(input::bind);
    s.window
        .update(cx, |_, _, cx| {
            s.manager.update(cx, |m, cx| {
                m.settings = Some(SettingsSection::Memory);
                m.memory_adding = true;
                cx.notify();
            })
        })
        .unwrap();
    let visual = &mut gpui::VisualTestContext::from_window(s.window.into(), cx);
    visual.run_until_parked();
    s.window
        .update(visual, |_, w, cx| {
            let field = s.manager.read(cx).fields["memory-fact"].clone();
            w.focus(&field.focus_handle(cx), cx);
        })
        .unwrap();
    visual.simulate_input("Keep UI aligned with React.");
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
    assert!(
        mono::files::read(&s.root, &s.id, None, "MEMORY.md")
            .unwrap()
            .text
            .unwrap()
            .contains("Keep UI aligned with React.")
    );
    visual.update(|_, cx| {
        let m = s.manager.read(cx);
        assert!(m.memory_adding);
        assert!(m.fields["memory-fact"].read(cx).content.is_empty());
    });
}

#[gpui::test]
fn overview_activity_returns_to_its_previous_tab_and_uses_the_shared_reveal(
    cx: &mut TestAppContext,
) {
    let s = setup(cx);
    s.window
        .update(cx, |_, window, cx| {
            s.manager.update(cx, |m, cx| {
                m.select_overview(OverviewTab::Documents, cx);
                assert!(m.overview_reveal.is_some());
                m.select_overview(OverviewTab::Activity, cx);
                assert!(m.overview_previous == OverviewTab::Documents);
                m.select_overview(m.overview_previous, cx);
                assert!(m.overview_tab == OverviewTab::Documents);
                cx.set_reduce_motion(true);
                assert!(
                    m.overview_reveal
                        .as_ref()
                        .unwrap()
                        .progress(OverviewTab::Documents, window, cx)
                        .is_none()
                );
            });
        })
        .unwrap();
}

#[gpui::test]
fn floating_window_title_clears_private_name_on_mode_change(cx: &mut TestAppContext) {
    let s = setup(cx);
    cx.update(|cx| {
        s.manager.update(cx, |m, cx| {
            m.roster.get_mut(&s.id).unwrap().name = "Private Mono".into();
            m.open_floating(s.id.clone(), cx);
        });
    });
    cx.run_until_parked();
    let panel = cx.update(|cx| s.manager.read(cx).floating[0]);
    for (mode, expected) in [
        ("project", "Monos"),
        ("full", "Private Mono"),
        ("type", "Monos"),
    ] {
        if mode != "project" {
            cx.update(|cx| {
                cx.set_global(crate::settings::Preferences {
                    window_title: mode.into(),
                    ..Default::default()
                })
            });
        }
        cx.run_until_parked();
        panel
            .update(cx, |_, window, _| {
                assert_eq!(
                    crate::window_title::synced_title(window),
                    Some(crate::window_title::format_title(&[expected]))
                );
            })
            .unwrap();
    }
}

#[gpui::test]
fn floating_chat_opens_after_releasing_the_manager_and_shares_the_runtime(cx: &mut TestAppContext) {
    let s = setup(cx);
    cx.update(|cx| {
        s.manager
            .update(cx, |m, cx| m.open_floating(s.id.clone(), cx))
    });
    cx.run_until_parked();
    cx.update(|cx| {
        s.manager
            .update(cx, |m, cx| m.open_floating(s.id.clone(), cx))
    });
    cx.run_until_parked();
    cx.update(|cx| {
        let manager = s.manager.read(cx);
        assert_eq!(manager.floating.len(), 1);
        assert_eq!(manager.chats.len(), 1);
        assert!(manager.chats.contains_key(&s.id));
        // The panel owns the chat; the workspace draws a placeholder rather
        // than the same transcript in a second window.
        assert!(manager.floating_shows(&s.id, cx));
    });
    cx.update(|cx| {
        s.manager
            .update(cx, |m, cx| m.hide_floating(&s.id.clone(), cx))
    });
    cx.run_until_parked();
    cx.update(|cx| assert!(!s.manager.read(cx).floating_shows(&s.id, cx)));
}

#[gpui::test]
fn failed_completion_focus_scrolls_after_moving_between_windows(cx: &mut TestAppContext) {
    let s = setup(cx);
    let workspace: gpui::AnyWindowHandle = s.window.into();
    workspace
        .update(cx, |_, window, cx| {
            s.manager.update(cx, |m, cx| {
                m.dismiss_settings(window, cx);
                for id in ["first", "second"] {
                    m.roster.get_mut(&s.id).unwrap().outbox.push(Message {
                        id: id.into(),
                        text: "completion".into(),
                        internal: true,
                        sent_at: None,
                        error: Some("Long failure. ".repeat(500)),
                        attachments: Vec::new(),
                    });
                }
                m.configure_chat(&s.id, cx);
            });
        })
        .unwrap();
    let mut main = gpui::VisualTestContext::from_window(workspace, cx);
    main.run_until_parked();
    main.refresh().unwrap();
    s.manager
        .update(&mut main, |m, cx| m.open_floating(s.id.clone(), cx));
    main.run_until_parked();
    let panel = s.manager.read_with(&main, |m, _| m.floating[0]);
    let mut floating = gpui::VisualTestContext::from_window(panel, cx);
    panel
        .update(&mut floating, |_, w, _| w.activate_window())
        .unwrap();
    floating.run_until_parked();
    floating.refresh().unwrap();
    let chat = s
        .manager
        .read_with(&floating, |m, _| m.chats[&s.id].clone());
    let second = chat.read_with(&floating, |c, _| c.queue_test_focus("second", 0));
    panel
        .update(&mut floating, |_, w, cx| w.focus(&second, cx))
        .unwrap();
    floating.refresh().unwrap();
    floating.run_until_parked();
    floating.refresh().unwrap();
    let list = floating.debug_bounds("mono-internal-queue-list").unwrap();
    let retry = floating.debug_bounds("mono-queue-retry-second").unwrap();
    assert!(
        retry.top() >= list.top() && retry.bottom() <= list.bottom(),
        "floating action {retry:?} outside {list:?}"
    );

    s.manager
        .update(&mut floating, |m, cx| m.hide_floating(&s.id, cx));
    floating.run_until_parked();
    workspace
        .update(&mut main, |_, w, _| w.activate_window())
        .unwrap();
    main.run_until_parked();
    main.refresh().unwrap();
    let first = chat.read_with(&main, |c, _| c.queue_test_focus("first", 0));
    workspace
        .update(&mut main, |_, w, cx| w.focus(&first, cx))
        .unwrap();
    main.refresh().unwrap();
    main.run_until_parked();
    main.refresh().unwrap();
    let list = main.debug_bounds("mono-internal-queue-list").unwrap();
    let retry = main.debug_bounds("mono-queue-retry-first").unwrap();
    assert!(
        retry.top() >= list.top() && retry.bottom() <= list.bottom(),
        "workspace action {retry:?} outside {list:?}"
    );
}

#[gpui::test]
fn floating_chat_leaves_the_workspace_selection_alone(cx: &mut TestAppContext) {
    let s = setup(cx);
    let other = cx.update(|cx| {
        s.manager.update(cx, |m, cx| {
            let before = m.active.clone();
            let id = m.create_floating(Vec::new(), cx);
            assert_eq!(
                m.active, before,
                "a panel's new Mono stays out of the workspace"
            );
            m.open_floating(id.clone(), cx);
            assert_eq!(m.active, before);
            id
        })
    });
    cx.run_until_parked();
    cx.update(|cx| {
        let manager = s.manager.read(cx);
        assert!(manager.floating_shows(&other, cx));
        assert!(!manager.floating_shows(&s.id, cx));
    });
}

#[gpui::test]
fn note_actions_preserve_tags_when_updating_the_body(cx: &mut TestAppContext) {
    let s = setup(cx);
    let note = call(
        &s,
        "note-create",
        "notes.write",
        json!({"title":"QA note","body":"First","tags":["work","mono"]}),
        cx,
    )
    .try_recv()
    .unwrap()
    .unwrap();
    let updated = call(
        &s,
        "note-update",
        "notes.write",
        json!({"id":note["id"],"title":"QA note","body":"Second"}),
        cx,
    )
    .try_recv()
    .unwrap()
    .unwrap();
    assert_eq!(updated["tags"], json!(["work", "mono"]));
    assert_eq!(updated["body"], "Second");
}
#[gpui::test]
fn identity_and_context_editors_survive_switches_and_save_to_their_own_files(
    cx: &mut TestAppContext,
) {
    let s = setup(cx);
    cx.update(|cx| {
        s.manager.update(cx, |m, cx| {
            m.settings = Some(SettingsSection::Soul);
            let mono = m.current().unwrap().clone();
            let _ = m.soul_page(&mono, cx);
            let key = format!("file:{}:SOUL.md", s.id);
            m.fields[&key].update(cx, |f, cx| {
                f.set_text("# Soul\nKeep replies concise.\n".into(), cx)
            });
            m.save_open_file(cx);
        })
    });
    cx.run_until_parked();
    assert_eq!(
        mono::files::read(&s.root, &s.id, None, "SOUL.md")
            .unwrap()
            .text
            .as_deref(),
        Some("# Soul\nKeep replies concise.\n")
    );
    let saved = Roster::load(&locked(&s.store).unwrap()).unwrap();
    assert_eq!(saved.monos.len(), 1);
    assert_eq!(saved.monos[0].session_id, Some(s.session));
    assert!(saved.hidden_sessions.contains(&s.session));
    let handle: gpui::AnyWindowHandle = s.window.into();
    handle
        .update(cx, |_, w, cx| {
            s.manager
                .update(cx, |m, cx| m.create(vec![s.project.clone()], w, cx))
        })
        .unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        s.manager.update(cx, |m, cx| {
            let mono = m.current().unwrap().clone();
            assert_ne!(mono.id, s.id);
            assert_ne!(mono.mascot, m.roster.get(&s.id).unwrap().mascot);
            m.settings = Some(SettingsSection::Soul);
            let _ = m.soul_page(&mono, cx);
            let key = format!("file:{}:SOUL.md", mono.id);
            assert!(
                !m.fields[&key]
                    .read(cx)
                    .content
                    .contains("Keep replies concise")
            );
        })
    });
}
#[gpui::test]
fn app_receipt_lookup_does_not_wait_for_storage_on_the_ui_thread(cx: &mut TestAppContext) {
    let s = setup(cx);
    let store = s.store.clone();
    let (held, acquired) = mpsc::sync_channel(0);
    let (release, released) = mpsc::channel();
    let holder = std::thread::spawn(move || {
        let _guard = store.lock().unwrap();
        held.send(()).unwrap();
        // A regression must fail rather than hang the whole test suite.
        released.recv_timeout(Duration::from_secs(2)).is_ok()
    });
    acquired.recv().unwrap();
    let (reply, response) = mpsc::channel();
    let call = mono::bridge::Call {
        session: s.session,
        request_id: "contended-lookup".into(),
        action: "sessions.list".into(),
        input: json!({}),
        reply,
    };
    s.window
        .update(cx, |_, window, cx| {
            s.manager
                .update(cx, |manager, cx| manager.app_call(call, window, cx));
        })
        .unwrap();
    assert!(response.try_recv().is_err());
    let _ = release.send(());
    assert!(
        holder.join().unwrap(),
        "app request blocked the UI waiting for the store"
    );
    cx.run_until_parked();
    assert!(response.try_recv().unwrap().is_ok());
}

#[gpui::test]
fn durable_app_receipts_survive_cache_eviction_and_invalid_receipts_do_not_repeat_mutations(
    cx: &mut TestAppContext,
) {
    let s = setup(cx);
    let input = json!({"name":"Digest","instructions":"Summarize changes","schedule":{"kind":"daily","time":"09:00"}});
    let first = call(&s, "durable-habit", "habits.add", input.clone(), cx)
        .try_recv()
        .unwrap()
        .unwrap();
    s.manager.update(cx, |m, _| m.app_results.clear());
    let retry = call(&s, "durable-habit", "habits.add", input, cx)
        .try_recv()
        .unwrap()
        .unwrap();
    assert_eq!(first, retry);
    assert_eq!(habits::load(&s.root, &s.id).unwrap().len(), 1);
    assert!(
        call(
            &s,
            "durable-habit",
            "habits.add",
            json!({"name":"different"}),
            cx
        )
        .try_recv()
        .unwrap()
        .is_err()
    );
    let key = format!(
        "mono-app-receipt:{}:{}",
        s.session,
        mono::files::content_hash("corrupt-habit")
    );
    locked(&s.store)
        .unwrap()
        .save_setting(&key, "invalid receipt")
        .unwrap();
    let error = call(&s, "corrupt-habit", "habits.add", json!({"name":"Another","instructions":"Summarize changes","schedule":{"kind":"daily","time":"09:00"}}), cx).try_recv().unwrap().unwrap_err();
    assert!(error.contains("Could not read app result"));
    assert_eq!(habits::load(&s.root, &s.id).unwrap().len(), 1);
}

#[gpui::test]
fn app_actions_are_project_scoped_and_mutation_retries_are_idempotent(cx: &mut TestAppContext) {
    let s = setup(cx);
    assert!(
        call(
            &s,
            "outside",
            "sessions.list",
            json!({"project":"/not-assigned"}),
            cx
        )
        .try_recv()
        .unwrap()
        .is_err()
    );
    let input = json!({"name":"Morning digest","instructions":"Summarize changes without editing","schedule":{"kind":"daily","time":"09:00"}});
    let first = call(&s, "habit", "habits.add", input.clone(), cx)
        .try_recv()
        .unwrap()
        .unwrap();
    let retry = call(&s, "habit", "habits.add", input, cx)
        .try_recv()
        .unwrap()
        .unwrap();
    assert_eq!(first, retry);
    assert_eq!(habits::load(&s.root, &s.id).unwrap().len(), 1);
    assert!(
        call(&s, "habit", "habits.add", json!({"name":"different"}), cx)
            .try_recv()
            .unwrap()
            .is_err()
    );
    let start=call(&s,"draft","sessions.start",json!({"project":s.project,"prompt":"Review the project","title":"Review draft","draft":true}),cx).try_recv().unwrap().unwrap();
    let child = start["sessionId"].as_i64().unwrap();
    cx.update(|cx| {
        let m = s.manager.read(cx);
        assert_eq!(m.roster.get(&s.id).unwrap().launches.len(), 1);
        assert_eq!(
            locked(&s.store)
                .unwrap()
                .started_links()
                .unwrap()
                .get(&child)
                .copied(),
            m.roster.get(&s.id).unwrap().session_id
        );
        let owner = m.owner.upgrade().unwrap();
        let view = owner.read(cx).mono_session_entity(child).unwrap();
        assert!(view.read(cx).has_saved_draft());
        assert_eq!(
            locked(&s.store)
                .unwrap()
                .follow_ups(child)
                .unwrap()
                .draft
                .unwrap()
                .text,
            "Review the project"
        );
        assert!(!view.read(cx).busy);
        assert!(m.hidden_session(child));
    });
}
#[gpui::test]
fn mono_launches_ignore_tab_reveal_and_keep_the_current_chat(cx: &mut TestAppContext) {
    let s = setup(cx);
    let before = s
        .window
        .update(cx, |shell, _, _| shell.workspace.open_sessions())
        .unwrap();
    for show in [false, true] {
        s.manager
            .update(cx, |m, cx| m.sidebar_preferences(&s.id, show, false, cx));
        let started = call(
            &s,
            if show {
                "listed-reveal"
            } else {
                "hidden-reveal"
            },
            "sessions.start",
            json!({"project":s.project,"prompt":"Test quietly","draft":true,"reveal":true}),
            cx,
        )
        .try_recv()
        .unwrap()
        .unwrap();
        let child = started["sessionId"].as_i64().unwrap();
        s.window
            .update(cx, |shell, _, cx| {
                assert_eq!(
                    shell.workspace.open_sessions(),
                    before,
                    "a Mono launch must not create or select a tab"
                );
                assert!(
                    shell.mono_session_entity(child).is_some(),
                    "the background session still exists"
                );
                let m = s.manager.read(cx);
                assert_eq!(m.active.as_deref(), Some(s.id.as_str()));
                assert_eq!(m.hidden_session(child), !show);
            })
            .unwrap();
    }
}

#[gpui::test]
fn internal_completion_queue_stays_hidden_until_delivery_fails(cx: &mut TestAppContext) {
    let s = setup(cx);
    let handle: gpui::AnyWindowHandle = s.window.into();
    handle
        .update(cx, |_, window, cx| {
            s.manager.update(cx, |m, cx| {
                m.dismiss_settings(window, cx);
                m.roster.get_mut(&s.id).unwrap().outbox.push(Message {
                    id: "completion".into(),
                    text: "[Delegated work completed]".into(),
                    internal: true,
                    sent_at: None,
                    error: None,
                    attachments: Vec::new(),
                });
                // Keep the notification queued without starting a provider.
                m.configure_chat(&s.id, cx);
            });
        })
        .unwrap();
    let visual = &mut gpui::VisualTestContext::from_window(s.window.into(), cx);
    visual.run_until_parked();
    visual.refresh().unwrap();
    assert!(
        visual.debug_bounds("mono-internal-queue").is_none(),
        "a routine completion must not flash a Pending card in the composer"
    );
    assert!(
        visual.debug_bounds("mono-internal-queue-list").is_none(),
        "no invisible queue tab stop"
    );
    s.manager.update(visual, |m, cx| {
        m.roster.get_mut(&s.id).unwrap().outbox[0].error = Some("Delivery failed".into());
        m.configure_chat(&s.id, cx);
    });
    visual.run_until_parked();
    visual.refresh().unwrap();
    assert!(
        visual.debug_bounds("mono-internal-queue").is_some(),
        "a failed notification keeps its retry and discard controls"
    );
}

#[gpui::test]
fn long_completion_error_keeps_composer_in_view(cx: &mut TestAppContext) {
    let s = setup(cx);
    let handle: gpui::AnyWindowHandle = s.window.into();
    handle
        .update(cx, |_, window, cx| {
            s.manager.update(cx, |m, cx| {
                m.dismiss_settings(window, cx);
                m.roster.get_mut(&s.id).unwrap().outbox.push(Message {
                    id: "completion".into(),
                    text: "completion".into(),
                    internal: true,
                    sent_at: None,
                    error: Some("Long failure message. ".repeat(500)),
                    attachments: Vec::new(),
                });
                m.configure_chat(&s.id, cx);
            });
        })
        .unwrap();
    let visual = &mut gpui::VisualTestContext::from_window(s.window.into(), cx);
    visual.run_until_parked();
    visual.refresh().unwrap();
    let composer = visual.debug_bounds("mono-composer").unwrap();
    let viewport = s
        .window
        .update(visual, |_, w, _| w.viewport_size())
        .unwrap();
    assert!(
        composer.bottom() <= viewport.height,
        "composer {composer:?}, viewport {viewport:?}"
    );
}

#[gpui::test]
fn failed_completion_keyboard_recovery_reveals_controls(cx: &mut TestAppContext) {
    let s = setup(cx);
    s.window
        .update(cx, |_, window, cx| {
            s.manager.update(cx, |m, cx| {
                m.dismiss_settings(window, cx);
                for id in ["first", "second"] {
                    m.roster.get_mut(&s.id).unwrap().outbox.push(Message {
                        id: id.into(),
                        text: "completion".into(),
                        internal: true,
                        sent_at: None,
                        error: Some("Long failure. ".repeat(500)),
                        attachments: Vec::new(),
                    });
                }
                m.configure_chat(&s.id, cx);
            });
        })
        .unwrap();
    let visual = &mut gpui::VisualTestContext::from_window(s.window.into(), cx);
    visual.run_until_parked();
    visual.refresh().unwrap();
    s.window
        .update(visual, |_, w, _| w.activate_window())
        .unwrap();
    visual.run_until_parked();
    visual.refresh().unwrap();
    let chat = s.manager.read_with(visual, |m, _| m.chats[&s.id].clone());
    let first_retry = chat.read_with(visual, |c, _| c.queue_test_focus("first", 0));
    let first_discard = chat.read_with(visual, |c, _| c.queue_test_focus("first", 1));
    let second_retry = chat.read_with(visual, |c, _| c.queue_test_focus("second", 0));
    let second_discard = chat.read_with(visual, |c, _| c.queue_test_focus("second", 1));
    s.window
        .update(visual, |_, w, cx| w.focus(&first_retry, cx))
        .unwrap();
    visual.run_until_parked();
    visual.refresh().unwrap();
    s.window
        .update(visual, |_, w, cx| w.focus_prev(cx))
        .unwrap();
    visual.refresh().unwrap();
    let before = visual.debug_bounds("mono-queue-retry-first").unwrap().top();
    visual.simulate_keystrokes("down");
    visual.refresh().unwrap();
    let after = visual.debug_bounds("mono-queue-retry-first").unwrap().top();
    assert!(after < before, "down must scroll the focused failure list");
    s.window
        .update(visual, |_, w, cx| w.focus_next(cx))
        .unwrap();
    s.window
        .update(visual, |_, w, _| assert!(first_retry.is_focused(w)))
        .unwrap();
    s.window
        .update(visual, |_, w, cx| w.focus_next(cx))
        .unwrap();
    s.window
        .update(visual, |_, w, _| assert!(first_discard.is_focused(w)))
        .unwrap();
    s.window
        .update(visual, |_, w, cx| w.focus_next(cx))
        .unwrap();
    visual.refresh().unwrap();
    visual.run_until_parked();
    visual.refresh().unwrap();
    s.window
        .update(visual, |_, w, _| assert!(second_retry.is_focused(w)))
        .unwrap();
    let list = visual.debug_bounds("mono-internal-queue-list").unwrap();
    let retry = visual.debug_bounds("mono-queue-retry-second").unwrap();
    assert!(
        retry.top() >= list.top() && retry.bottom() <= list.bottom(),
        "{retry:?} outside {list:?}"
    );
    s.manager.update(visual, |m, cx| {
        m.roster.get_mut(&s.id).unwrap().outbox.push(Message {
            id: "third".into(),
            text: "completion".into(),
            internal: true,
            sent_at: None,
            error: Some("new failure".into()),
            attachments: Vec::new(),
        });
        m.configure_chat(&s.id, cx);
    });
    visual.run_until_parked();
    visual.refresh().unwrap();
    let list_focus = chat.read_with(visual, |c, _| c.queue_test_list_focus());
    s.window
        .update(visual, |_, w, _| {
            assert!(list_focus.is_focused(w), "focus follows the reset list")
        })
        .unwrap();
    let list = visual.debug_bounds("mono-internal-queue-list").unwrap();
    let first = visual.debug_bounds("mono-queue-retry-first").unwrap();
    assert!(first.top() >= list.top() && first.bottom() <= list.bottom());
    s.manager
        .update(visual, |m, cx| m.queue_changed(&s.id, "third", true, cx));
    visual.run_until_parked();
    visual.refresh().unwrap();
    s.window
        .update(visual, |_, w, cx| w.focus(&second_discard, cx))
        .unwrap();
    s.window
        .update(visual, |_, w, _| assert!(second_discard.is_focused(w)))
        .unwrap();
    visual.refresh().unwrap();
    visual.run_until_parked();
    visual.refresh().unwrap();
    visual.simulate_keystrokes("enter");
    let handle: gpui::AnyWindowHandle = s.window.into();
    handle
        .update(visual, |_, w, cx| {
            w.dispatch_event(
                gpui::PlatformInput::KeyUp(gpui::KeyUpEvent {
                    keystroke: gpui::Keystroke::parse("enter").unwrap(),
                }),
                cx,
            );
        })
        .unwrap();
    visual.run_until_parked();
    assert!(!s.manager.read_with(visual, |m, _| {
        m.roster
            .get(&s.id)
            .unwrap()
            .outbox
            .iter()
            .any(|m| m.id == "second")
    }));
    visual.refresh().unwrap();
    let list = visual.debug_bounds("mono-internal-queue-list").unwrap();
    let retry = visual.debug_bounds("mono-queue-retry-first").unwrap();
    assert!(
        retry.top() >= list.top() && retry.bottom() <= list.bottom(),
        "remaining action {retry:?} outside {list:?}"
    );
    chat.update(visual, |c, _| c.busy = true);
    s.window
        .update(visual, |_, w, cx| w.focus(&first_retry, cx))
        .unwrap();
    visual.refresh().unwrap();
    visual.run_until_parked();
    visual.refresh().unwrap();
    handle
        .update(visual, |_, w, cx| {
            w.dispatch_event(
                gpui::PlatformInput::KeyDown(gpui::KeyDownEvent {
                    keystroke: gpui::Keystroke::parse("space").unwrap(),
                    is_held: false,
                    prefer_character_input: false,
                }),
                cx,
            );
            w.dispatch_event(
                gpui::PlatformInput::KeyUp(gpui::KeyUpEvent {
                    keystroke: gpui::Keystroke::parse("space").unwrap(),
                }),
                cx,
            );
        })
        .unwrap();
    visual.run_until_parked();
    assert!(s.manager.read_with(visual, |m, _| {
        m.roster
            .get(&s.id)
            .unwrap()
            .outbox
            .iter()
            .any(|m| m.id == "first" && m.error.is_none())
    }));
    s.manager.update(visual, |m, cx| {
        m.roster.get_mut(&s.id).unwrap().outbox[0].error = Some("Long failure. ".repeat(500));
        m.configure_chat(&s.id, cx);
    });
    visual.run_until_parked();
    visual.refresh().unwrap();
    let first_retry = chat.read_with(visual, |c, _| c.queue_test_focus("first", 0));
    s.window
        .update(visual, |_, w, cx| w.focus(&first_retry, cx))
        .unwrap();
    visual.refresh().unwrap();
    visual.run_until_parked();
    visual.refresh().unwrap();
    s.window
        .update(visual, |_, w, cx| w.focus_prev(cx))
        .unwrap();
    visual.refresh().unwrap();
    visual.simulate_keystrokes("pagedown");
    visual.refresh().unwrap();
    let list = visual.debug_bounds("mono-internal-queue-list").unwrap();
    let retry = visual.debug_bounds("mono-queue-retry-first").unwrap();
    assert!(
        retry.top() < list.top(),
        "test must scroll before clearing the queue"
    );
    s.manager
        .update(visual, |m, cx| m.queue_changed(&s.id, "first", true, cx));
    visual.run_until_parked();
    visual.refresh().unwrap();
    assert!(visual.debug_bounds("mono-internal-queue-list").is_none());
    let input_focus = chat.read_with(visual, |c, cx| c.input.focus_handle(cx));
    s.window
        .update(visual, |_, w, _| assert!(input_focus.is_focused(w)))
        .unwrap();
    s.manager.update(visual, |m, cx| {
        m.roster.get_mut(&s.id).unwrap().outbox.push(Message {
            id: "new".into(),
            text: "completion".into(),
            internal: true,
            sent_at: None,
            error: Some("Long failure. ".repeat(500)),
            attachments: Vec::new(),
        });
        m.configure_chat(&s.id, cx);
    });
    visual.run_until_parked();
    visual.refresh().unwrap();
    let list = visual.debug_bounds("mono-internal-queue-list").unwrap();
    let retry = visual.debug_bounds("mono-queue-retry-new").unwrap();
    assert!(
        retry.top() >= list.top() && retry.bottom() <= list.bottom(),
        "new action {retry:?} outside {list:?}"
    );
}

#[gpui::test]
fn sidebar_hidden_launches_still_list_in_the_mono_panel_after_a_restart(cx: &mut TestAppContext) {
    let s = setup(cx);
    let started = call(
        &s,
        "hidden-launch",
        "sessions.start",
        json!({"project":s.project,"prompt":"Review quietly","title":"Quiet review","draft":true}),
        cx,
    )
    .try_recv()
    .unwrap()
    .unwrap();
    let child = started["sessionId"].as_i64().unwrap();
    let owner = cx.update(|cx| s.manager.read(cx).owner.upgrade().unwrap());
    cx.update(|cx| {
        assert!(s.manager.read(cx).hidden_session(child));
        owner.update(cx, |shell, _| shell.mono_forget_session(child));
        assert!(
            !owner
                .read(cx)
                .mono_session_views(cx)
                .iter()
                .any(|v| v.id == child)
        );
    });
    s.manager.update(cx, |m, cx| m.configure_chat(&s.id, cx));
    cx.run_until_parked();
    cx.update(|cx| {
        let views = owner.read(cx).mono_session_views(cx);
        let view = views
            .iter()
            .find(|v| v.id == child)
            .expect("the launch lists again");
        assert!(view.title.contains("Quiet review"), "{}", view.title);
        assert!(
            owner
                .update(cx, |shell, cx| shell.mono_ensure_session(child, cx))
                .is_some()
        );
        assert!(s.manager.read(cx).hidden_session(child));
    });
}
#[gpui::test]
fn mono_app_launch_visibility_can_be_toggled_and_survives_roster_reload(cx: &mut TestAppContext) {
    let s = setup(cx);
    let started = call(
        &s,
        "visibility-draft",
        "sessions.start",
        json!({"project":s.project,"prompt":"Review quietly","draft":true}),
        cx,
    )
    .try_recv()
    .unwrap()
    .unwrap();
    let child = started["sessionId"].as_i64().unwrap();
    cx.update(|cx| assert!(s.manager.read(cx).hidden_session(child)));
    s.manager
        .update(cx, |m, cx| m.sidebar_preferences(&s.id, true, true, cx));
    cx.run_until_parked();
    cx.update(|cx| {
        assert!(!s.manager.read(cx).hidden_session(child));
        assert!(s.manager.read(cx).is_mono_session(s.session));
    });
    assert!(
        mono::Roster::load(&locked(&s.store).unwrap())
            .unwrap()
            .get(&s.id)
            .unwrap()
            .show_started_sessions_in_sidebar
    );
    s.manager
        .update(cx, |m, cx| m.sidebar_preferences(&s.id, false, false, cx));
    cx.run_until_parked();
    cx.update(|cx| assert!(s.manager.read(cx).hidden_session(child)));
    assert!(
        !mono::Roster::load(&locked(&s.store).unwrap())
            .unwrap()
            .get(&s.id)
            .unwrap()
            .show_started_sessions_in_sidebar
    );
}
#[gpui::test]
fn queued_messages_are_saved_before_dispatch_and_do_not_run_while_blocked(cx: &mut TestAppContext) {
    let s = setup(cx);
    let message = mono::new_id();
    cx.update(|cx| {
        s.manager.update(cx, |m, cx| {
            m.roster.get_mut(&s.id).unwrap().outbox.push(Message {
                sent_at: None,
                id: message.clone(),
                text: "Keep this queued".into(),
                internal: false,
                error: Some("Retry required".into()),
                attachments: Vec::new(),
            });
            m.save(cx);
            m.configure_chat(&s.id, cx);
        })
    });
    cx.run_until_parked();
    let saved = Roster::load(&locked(&s.store).unwrap()).unwrap();
    assert_eq!(saved.monos[0].outbox[0].id, message);
    assert_eq!(
        locked(&s.store)
            .unwrap()
            .load(s.session)
            .unwrap()
            .rows
            .len(),
        0
    );
}

#[gpui::test]
fn chat_composer_matches_the_session_box_and_opens_the_model_list(cx: &mut TestAppContext) {
    let s = setup(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    let handle: gpui::AnyWindowHandle = s.window.into();
    handle
        .update(cx, |_, w, cx| {
            s.manager.update(cx, |m, cx| m.dismiss_settings(w, cx));
        })
        .unwrap();
    let visual = &mut gpui::VisualTestContext::from_window(s.window.into(), cx);
    visual.run_until_parked();
    let field = visual.debug_bounds("mono-composer").unwrap();
    let send = visual.debug_bounds("mono-send").unwrap();
    let attach = visual.debug_bounds("mono-attach").unwrap();
    let model = visual.debug_bounds("mono-model").unwrap();
    // A click anywhere in the box, toolbar included, focuses the field.
    let toolbar = visual.debug_bounds("mono-composer-toolbar").unwrap();
    for point in [
        gpui::point(toolbar.center().x, toolbar.top() + px(13.)),
        gpui::point(send.left() - px(4.), toolbar.top() + px(13.)),
    ] {
        handle.update(visual, |_, w, cx| w.blur(cx)).unwrap();
        visual.simulate_click(point, Default::default());
        visual.run_until_parked();
        let chat = visual.update(|_, cx| s.manager.read(cx).chat().unwrap());
        assert!(
            handle
                .update(visual, |_, w, cx| chat
                    .read(cx)
                    .input
                    .focus_handle(cx)
                    .is_focused(w))
                .unwrap(),
            "a click at {point:?} focuses the composer"
        );
    }
    // One line: the session composer's 84px box; send sits 10px above the border.
    assert_eq!(field.size.height, px(84.));
    assert_eq!(field.bottom() - send.bottom(), px(11.));
    // The session composer's box: the model picker and send inside it,
    // attach underneath on the left.
    assert!(field.contains(&send.center()));
    assert!(field.contains(&model.center()));
    assert!(model.right() < send.left());
    assert!(attach.top() >= field.bottom());
    assert_eq!(attach.size, gpui::size(px(26.), px(26.)));
    let meter = visual.debug_bounds("mono-context-meter").unwrap();
    assert!(
        (f32::from(meter.center().x) - f32::from(send.center().x)).abs() < 0.5,
        "the context meter sits under send: {meter:?} vs {send:?}"
    );
    let chat = visual.update(|_, cx| s.manager.read(cx).chat().unwrap());
    for draft in [
        "".to_owned(),
        "First line\nSecond line".to_owned(),
        "A message that wraps automatically. ".repeat(40),
        "".to_owned(),
    ] {
        chat.update(visual, |chat, cx| {
            chat.input.update(cx, |input, cx| input.set_text(draft, cx));
        });
        visual.run_until_parked();
        visual.refresh().unwrap();
        let field = visual.debug_bounds("mono-composer").unwrap();
        let send = visual.debug_bounds("mono-send").unwrap();
        let attach = visual.debug_bounds("mono-attach").unwrap();
        assert!(field.contains(&send.center()));
        assert!(attach.top() >= field.bottom());
    }
    handle
        .update(visual, |_, w, cx| {
            chat.update(cx, |c, cx| c.toggle_model_menu(w, cx))
        })
        .unwrap();
    visual.run_until_parked();
    visual.update(|_, cx| {
        let (models, menu) = chat.read(cx).mono_menus_open();
        assert!(models, "the trigger opens the model list itself");
        assert!(!menu, "not the session composer's settings menu");
    });
}

#[gpui::test]
fn details_tabs_share_the_session_titlebar_in_both_layouts(cx: &mut TestAppContext) {
    let s = setup(cx);
    cx.update(|cx| {
        cx.set_reduce_motion(true);
        crate::shell::bind_keys(cx);
    });
    let session = s
        .window
        .update(cx, |shell, w, cx| {
            s.manager.update(cx, |m, cx| {
                m.settings = None;
                m.focus_active(w, cx);
                cx.notify();
            });
            shell.workspace.active.unwrap()
        })
        .unwrap();
    let visual = &mut gpui::VisualTestContext::from_window(s.window.into(), cx);
    for classic in [false, true] {
        s.window
            .update(visual, |shell, _, cx| {
                shell.workspace.new_layout_boxy = classic;
                cx.notify();
            })
            .unwrap();
        visual.run_until_parked();
        let panel = visual.debug_bounds("right-panel-frame").unwrap();
        let tabs = visual.debug_bounds("mono-overview-tabs").unwrap();
        let toggle = visual.debug_bounds("toggle-right-panel").unwrap();
        let title_tabs = visual.debug_bounds("title-tab-strip").unwrap();
        assert!((tabs.top() - title_tabs.top()).abs() <= px(0.5));
        assert_eq!(tabs.size.height, px(TITLE_BAR_HEIGHT));
        assert_eq!(
            tabs.left(),
            panel.left() + px(if classic { 6. } else { 7. })
        );
        let activity = visual.debug_bounds("mono-activity").unwrap();
        let search = visual.debug_bounds("titlebar-file-search").unwrap();
        assert_eq!(search.left() - activity.right(), px(6.));
        assert_eq!(toggle.left() - search.right(), px(4.));
        assert!(tabs.bottom() <= panel.top() + px(if classic { TITLE_BAR_HEIGHT } else { 0. }));
        assert_eq!(
            visual.debug_bounds("mono-dashboard").unwrap().top(),
            panel.top() + px(if classic { TITLE_BAR_HEIGHT } else { 0. })
        );
        assert!(
            visual.debug_bounds("mono-overview-toggle").is_none(),
            "only the shell owns the panel toggle"
        );
        assert!(title_tabs.right() <= tabs.left());
        s.window
            .update(visual, |shell, w, cx| shell.open(session, w, cx))
            .unwrap();
        visual.run_until_parked();
        if !s
            .window
            .update(visual, |shell, _, _| shell.workspace.right_panel_open)
            .unwrap()
        {
            let button = visual.debug_bounds("toggle-right-panel").unwrap();
            visual.simulate_click(button.center(), Default::default());
            visual.run_until_parked();
        }
        assert_eq!(
            visual.debug_bounds("toggle-right-panel").unwrap(),
            toggle,
            "the toggle stays put when changing tab types"
        );
        let selector = if classic {
            "right-panel-explorer"
        } else {
            "project-tabs-separator"
        };
        assert_eq!(
            visual.debug_bounds(selector).unwrap().center().y,
            tabs.center().y
        );
        s.window
            .update(visual, |_, w, cx| {
                s.manager.update(cx, |m, cx| m.open(&s.id, w, cx))
            })
            .unwrap();
        visual.run_until_parked();
    }
}

#[gpui::test]
fn titlebar_details_tabs_switch_pages_and_keep_activity_and_habit_actions(cx: &mut TestAppContext) {
    let s = setup(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    s.window
        .update(cx, |shell, _, cx| {
            shell.workspace.right_panel_width = 400.;
            s.manager.update(cx, |m, cx| {
                m.settings = None;
                cx.notify();
            })
        })
        .unwrap();
    let visual = &mut gpui::VisualTestContext::from_window(s.window.into(), cx);
    visual.run_until_parked();
    for (selector, tab) in [
        ("mono-overview-Documents", OverviewTab::Documents),
        ("mono-overview-Habits", OverviewTab::Habits),
    ] {
        let button = visual.debug_bounds(selector).unwrap();
        visual.simulate_click(button.center(), Default::default());
        visual.run_until_parked();
        assert!(s.manager.read_with(visual, |m, _| m.overview_tab == tab));
        assert!(visual.debug_bounds(selector).unwrap().size.width > px(26.));
    }
    let add = visual.debug_bounds("mono-new-habit").unwrap();
    visual.simulate_click(add.center(), Default::default());
    visual.run_until_parked();
    assert!(
        s.manager
            .read_with(visual, |m, _| matches!(m.route, Some(Route::NewHabit)))
    );
    assert!(visual.debug_bounds("mono-overview-tabs").is_some());
    let sessions = visual.debug_bounds("mono-overview-Sessions").unwrap();
    visual.simulate_click(sessions.center(), Default::default());
    visual.run_until_parked();
    assert!(s.manager.read_with(visual, |m, _| m.route.is_none()
        && m.overview_tab == OverviewTab::Sessions));
    for expected in [OverviewTab::Activity, OverviewTab::Sessions] {
        let activity = visual.debug_bounds("mono-activity").unwrap();
        visual.simulate_click(activity.center(), Default::default());
        visual.run_until_parked();
        assert!(
            s.manager
                .read_with(visual, |m, _| m.overview_tab == expected)
        );
    }
}

#[gpui::test]
fn titlebar_divider_resizes_mono_details_and_closed_panels_keep_the_corner(
    cx: &mut TestAppContext,
) {
    let s = setup(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    s.window
        .update(cx, |shell, _, cx| {
            // The titlebar divider belongs to the rounded frame.
            shell.workspace.new_layout_boxy = false;
            s.manager.update(cx, |m, cx| {
                m.settings = None;
                cx.notify();
            })
        })
        .unwrap();
    let visual = &mut gpui::VisualTestContext::from_window(s.window.into(), cx);
    visual.run_until_parked();
    for width in [220., 280., 400., 500.] {
        s.window
            .update(visual, |shell, _, cx| {
                shell.workspace.right_panel_width = width;
                cx.notify();
            })
            .unwrap();
        visual.run_until_parked();
        assert_eq!(
            visual
                .debug_bounds("project-tabs-separator")
                .unwrap()
                .left(),
            visual.debug_bounds("right-panel-frame").unwrap().left()
        );
        let activity = visual.debug_bounds("mono-activity").unwrap();
        let toggle = visual.debug_bounds("toggle-right-panel").unwrap();
        assert!(
            activity.right() < toggle.left(),
            "Mono controls fit the session sidebar's minimum width"
        );
    }
    let start = visual
        .debug_bounds("titlebar-right-panel-resize")
        .unwrap()
        .center();
    let end = start - gpui::point(px(40.), px(0.));
    visual.simulate_mouse_down(start, MouseButton::Left, Default::default());
    visual.simulate_mouse_move(end, MouseButton::Left, Default::default());
    visual.simulate_mouse_up(end, MouseButton::Left, Default::default());
    visual.run_until_parked();
    s.window
        .update(visual, |shell, _, _| {
            assert_eq!(shell.workspace.right_panel_width, 540.);
        })
        .unwrap();
    assert_eq!(
        visual
            .debug_bounds("project-tabs-separator")
            .unwrap()
            .left(),
        visual.debug_bounds("right-panel-frame").unwrap().left()
    );
    for classic in [false, true] {
        s.window
            .update(visual, |shell, _, cx| {
                shell.workspace.new_layout_boxy = classic;
                shell.git.update(cx, |g, cx| g.set_project("~".into(), cx));
                cx.notify();
            })
            .unwrap();
        visual.run_until_parked();
        let open = visual.debug_bounds("toggle-right-panel").unwrap();
        visual.simulate_click(open.center(), Default::default());
        visual.run_until_parked();
        assert!(visual.debug_bounds("mono-overview-tabs").is_none());
        assert!(visual.debug_bounds("mono-overview-panel").is_none());
        assert_eq!(visual.debug_bounds("toggle-right-panel").unwrap(), open);
        visual.simulate_click(open.center(), Default::default());
        visual.run_until_parked();
        assert!(visual.debug_bounds("mono-overview-tabs").is_some());
    }
}

#[gpui::test]
fn opening_a_session_card_uses_the_shared_sidebar_state(cx: &mut TestAppContext) {
    let s = setup(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    let session = s
        .window
        .update(cx, |shell, _, cx| {
            s.manager.update(cx, |m, cx| {
                m.settings = None;
                cx.notify();
            });
            shell.workspace.active.unwrap()
        })
        .unwrap();
    let visual = &mut gpui::VisualTestContext::from_window(s.window.into(), cx);
    visual.run_until_parked();
    let toggle = visual.debug_bounds("toggle-right-panel").unwrap();
    visual.simulate_click(toggle.center(), Default::default());
    visual.run_until_parked();
    assert!(visual.debug_bounds("right-panel-frame").is_none());
    s.window
        .update(visual, |_, _, cx| {
            s.manager.update(cx, |m, cx| {
                m.card_action(&s.id, &json!({"type":"session", "sessionId":session}), cx);
            })
        })
        .unwrap();
    visual.run_until_parked();
    let details = visual.debug_bounds("right-panel-frame").unwrap();
    assert!(s.manager.read_with(
        visual,
        |m, _| matches!(m.route, Some(Route::Session(id)) if id == session)
    ));
    s.window
        .update(visual, |shell, w, cx| {
            assert!(shell.workspace.right_panel_open);
            shell.open(session, w, cx);
        })
        .unwrap();
    visual.run_until_parked();
    assert_eq!(visual.debug_bounds("right-panel-frame").unwrap(), details);
}

#[gpui::test]
fn a_session_open_in_mono_details_keeps_its_history(cx: &mut TestAppContext) {
    let s = setup(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    let session = s
        .window
        .update(cx, |shell, _, cx| {
            s.manager.update(cx, |m, cx| {
                m.settings = None;
                cx.notify();
            });
            shell.workspace.active.unwrap()
        })
        .unwrap();
    let visual = &mut gpui::VisualTestContext::from_window(s.window.into(), cx);
    visual.run_until_parked();
    s.window
        .update(visual, |_, _, cx| {
            s.manager.update(cx, |m, cx| {
                m.card_action(&s.id, &json!({"type":"session", "sessionId":session}), cx);
            })
        })
        .unwrap();
    visual.run_until_parked();
    // The details panel shows this session, so memory trimming must not
    // release its transcript while the Mono view is active.
    s.window
        .update(visual, |shell, _, cx| {
            assert!(shell.workspace.right_panel_open);
            let chat = shell.mono_ensure_session(session, cx).unwrap();
            assert!(chat.read(cx).history_loaded());
            assert!(!chat.update(cx, |chat, cx| chat.unload_history(cx)));
        })
        .unwrap();
}

#[gpui::test]
fn long_habit_draft_keeps_fields_and_schedule_inside_the_scrolling_page(cx: &mut TestAppContext) {
    let s = setup(cx);
    cx.update(|cx| {
        cx.set_reduce_motion(true);
        input::bind(cx);
        crate::popover::bind(cx);
    });
    s.window
        .update(cx, |shell, _, cx| {
            shell.workspace.right_panel_width = 220.;
            s.manager.update(cx, |m, cx| {
                m.settings = None;
                m.overview_tab = OverviewTab::Habits;
                m.route = Some(Route::NewHabit);
                cx.notify();
            });
        })
        .unwrap();
    let visual = &mut gpui::VisualTestContext::from_window(s.window.into(), cx);
    visual.run_until_parked();
    s.manager.update(visual, |m, cx| {
        m.fields["habit-name"].update(cx, |f, cx| {
            f.set_text(
                "A long but valid habit name that fills the narrow panel".into(),
                cx,
            )
        });
        m.fields["habit-instructions"].update(cx, |f, cx| {
            f.set_text(
                "Report useful updates on the current project.\n".repeat(65),
                cx,
            )
        });
        m.fields["habit-kind"].update(cx, |f, cx| f.set_text("weekly".into(), cx));
        cx.notify();
    });
    visual.run_until_parked();
    let body = visual.debug_bounds("mono-habit-editor").unwrap();
    let name = visual.debug_bounds("mono-habit-name-field").unwrap();
    let schedule = visual.debug_bounds("mono-habit-schedule").unwrap();
    let prompt = visual.debug_bounds("mono-habit-prompt-field").unwrap();
    let create = visual.debug_bounds("mono-habit-save").unwrap();
    assert!(name.size.height >= px(36.));
    assert!(schedule.top() >= name.bottom());
    assert!(prompt.top() > schedule.bottom());
    assert!(prompt.size.height >= px(300.));
    assert!(prompt.size.height <= px(328.));
    for bounds in [name, schedule, prompt] {
        assert!(bounds.left() >= body.left());
        assert!(bounds.right() <= body.right() + px(1.));
    }
    assert!(create.bottom() <= body.top());
    let day = visual.debug_bounds("mono-habit-weekday-picker").unwrap();
    assert!(day.left() >= schedule.left());
    assert!(day.right() <= schedule.right() + px(1.));
    visual.simulate_click(day.center(), Default::default());
    visual.run_until_parked();
    // Escape returns focus to the trigger; arrow keys reopen the list with
    // the current weekday highlighted, and Enter retains that selection.
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(s.manager.read_with(visual, |m, _| m.picker.is_none()));
    visual.simulate_keystrokes("down");
    visual.run_until_parked();
    assert!(s.manager.read_with(visual, |m, _| m.picker.is_some()));
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
    assert_eq!(
        s.manager
            .read_with(visual, |m, cx| m.value("habit-weekday", cx)),
        "1"
    );
    assert!(s.manager.read_with(visual, |m, _| m.picker.is_none()));
    visual.simulate_click(day.center(), Default::default());
    visual.run_until_parked();
    let saturday = visual.debug_bounds("menu-action-6").unwrap();
    visual.simulate_click(saturday.center(), Default::default());
    visual.run_until_parked();
    assert_eq!(
        s.manager
            .read_with(visual, |m, cx| m.value("habit-weekday", cx)),
        "6"
    );
    // Invalid schedules keep the full draft in place instead of navigating away.
    s.manager.update(visual, |m, cx| {
        m.fields["habit-time"].update(cx, |f, cx| f.set_text("25:00".into(), cx));
    });
    visual.run_until_parked();
    visual.simulate_click(create.center(), Default::default());
    visual.run_until_parked();
    assert!(
        s.manager
            .read_with(visual, |m, _| m.route == Some(Route::NewHabit))
    );
    assert!(s.manager.read_with(visual, |m, cx| {
        m.fields["habit-instructions"].read(cx).content.len() > 2000
    }));
    assert!(habits::load(&s.root, &s.id).unwrap().is_empty());
    s.manager.update(visual, |m, cx| {
        m.fields["habit-time"].update(cx, |f, cx| f.set_text("09:00".into(), cx));
    });
    visual.run_until_parked();
    visual.simulate_click(create.center(), Default::default());
    visual.run_until_parked();
    let saved = habits::load(&s.root, &s.id).unwrap();
    assert_eq!(saved.len(), 1);
    assert!(saved[0].instructions.len() > 2000);
    assert_eq!(saved[0].schedule.schedule_kind, "weekly");
    assert_eq!(saved[0].schedule.day_of_week, 6);
    assert!(s.manager.read_with(visual, |m, _| m.route.is_none()));
}

#[gpui::test]
fn habit_detail_preserves_long_content_history_and_actions_without_edit_fields(
    cx: &mut TestAppContext,
) {
    let s = setup(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    let mut h = Habit::new(
        "A long habit title that should truncate before the action buttons".into(),
        "Review changes and report anything that needs attention.".into(),
        habits::Schedule::default(),
        natsu_core::time::now_ms(),
    )
    .unwrap();
    h.id = "layout-history".into();
    h.runs.push(habits::Run {
        at: natsu_core::time::now_ms() - 60_000,
        duration_ms: 72_000,
        outcome: "posted".into(),
        execution_cwd: None,
        operation_dirs: Vec::new(),
        report: Some("**Result**\n\nThe project is ready to review.".into()),
        error: None,
    });
    habits::update(&s.root, &s.id, |all| {
        all.push(h.clone());
        Ok(())
    })
    .unwrap();
    s.window
        .update(cx, |shell, _, cx| {
            shell.workspace.right_panel_width = 280.;
            s.manager.update(cx, |m, cx| {
                m.settings = None;
                m.overview_tab = OverviewTab::Habits;
                m.habits = vec![h.clone()];
                m.route = Some(Route::Habit(h.id.clone()));
                cx.notify();
            });
        })
        .unwrap();
    let visual = &mut gpui::VisualTestContext::from_window(s.window.into(), cx);
    visual.run_until_parked();
    assert!(
        s.manager
            .read_with(visual, |m, _| !m.fields.contains_key("habit-name"))
    );
    let body = visual.debug_bounds("mono-habit-editor").unwrap();
    let description = visual.debug_bounds("mono-habit-instructions").unwrap();
    let row_id = format!("mono-habit-history-{}-{}", h.id, h.runs[0].at);
    let row = visual
        .debug_bounds(Box::leak(row_id.into_boxed_str()))
        .unwrap();
    assert!(row.top() > description.bottom());
    assert!(description.right() <= body.right());
    for selector in ["mono-habit-run", "mono-habit-toggle", "mono-habit-delete"] {
        let action = visual.debug_bounds(selector).unwrap();
        assert!(action.bottom() <= body.top());
        assert!(action.right() <= body.right());
    }
    visual.simulate_click(row.center(), Default::default());
    visual.run_until_parked();
    assert!(
        visual
            .debug_bounds(Box::leak(
                format!("mono-habit-report-{}-{}", h.id, h.runs[0].at).into_boxed_str()
            ))
            .is_some()
    );
    let toggle = visual.debug_bounds("mono-habit-toggle").unwrap();
    visual.simulate_click(toggle.center(), Default::default());
    visual.run_until_parked();
    assert!(!habits::load(&s.root, &s.id).unwrap()[0].enabled);
    assert!(
        s.manager
            .read_with(visual, |m, _| m.route == Some(Route::Habit(h.id.clone())))
    );
    let remove = visual.debug_bounds("mono-habit-delete").unwrap();
    visual.simulate_click(remove.center(), Default::default());
    visual.run_until_parked();
    assert!(habits::load(&s.root, &s.id).unwrap().is_empty());
    assert!(s.manager.read_with(visual, |m, _| m.route.is_none()));
}

#[gpui::test]
fn new_habit_click_transfers_composer_focus_after_the_animated_page_mounts(
    cx: &mut TestAppContext,
) {
    let s = setup(cx);
    cx.update(|cx| cx.set_reduce_motion(false));
    s.window
        .update(cx, |_, window, cx| {
            s.manager.update(cx, |m, cx| {
                m.settings = None;
                m.overview_tab = OverviewTab::Habits;
                m.route = None;
                m.focus_active(window, cx);
                cx.notify();
            });
        })
        .unwrap();
    let visual = &mut gpui::VisualTestContext::from_window(s.window.into(), cx);
    visual.run_until_parked();
    s.window
        .update(visual, |_, window, cx| {
            s.manager.read_with(cx, |m, cx| {
                assert!(
                    m.chat()
                        .unwrap()
                        .read(cx)
                        .input
                        .focus_handle(cx)
                        .is_focused(window)
                );
            });
        })
        .unwrap();
    let advance_focus_frame = |visual: &mut gpui::VisualTestContext| {
        visual
            .update_window(s.window.into(), |_, window, cx| {
                // Use the untyped window context: callbacks and drawing may
                // update the root Shell, so it must not already be borrowed.
                // Parking executor tasks does not deliver platform frame callbacks.
                // Flush the requested next frame before drawing its focused field.
                assert!(window.simulate_next_frame(cx) > 0);
                window.draw(cx).clear(cx);
            })
            .unwrap();
        visual.run_until_parked();
    };
    // Follow the actual header action, with the old composer still focused.
    let add = visual.debug_bounds("mono-new-habit").unwrap();
    visual.simulate_click(add.center(), Default::default());
    visual.run_until_parked();
    advance_focus_frame(visual);
    s.window
        .update(visual, |_, window, cx| {
            s.manager.read_with(cx, |m, cx| {
                assert_eq!(m.route, Some(Route::NewHabit));
                assert!(m.fields["habit-name"].focus_handle(cx).is_focused(window));
                assert!(
                    !m.chat()
                        .unwrap()
                        .read(cx)
                        .input
                        .focus_handle(cx)
                        .is_focused(window)
                );
            });
        })
        .unwrap();
    let page = "mono-detail-page-new-habit";
    assert!(visual.debug_bounds(page).is_some());
    // Complete the real page transition, then leave/reopen through its controls.
    for reopen in [false, true] {
        visual
            .update_window(s.window.into(), |_, window, cx| {
                let details = s.manager.read(cx).details.clone();
                details.update(cx, |v, cx| v.elapsed(std::time::Duration::from_secs(1), cx));
                window.draw(cx).clear(cx);
            })
            .unwrap();
        let back = visual.debug_bounds("mono-page-back").unwrap();
        visual.simulate_click(back.center(), Default::default());
        visual.run_until_parked();
        assert!(s.manager.read_with(visual, |m, _| m.route.is_none()));
        if !reopen {
            let add = visual.debug_bounds("mono-new-habit").unwrap();
            visual.simulate_click(add.center(), Default::default());
            visual.run_until_parked();
            advance_focus_frame(visual);
            s.window
                .update(visual, |_, window, cx| {
                    s.manager.read_with(cx, |m, cx| {
                        assert!(m.fields["habit-name"].focus_handle(cx).is_focused(window))
                    });
                })
                .unwrap();
        }
    }
}

#[gpui::test]
fn sidebar_mono_only_marks_unread_replies_and_swaps_the_mark_for_options_on_hover(
    cx: &mut TestAppContext,
) {
    let s = setup(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    s.window
        .update(cx, |_, _, cx| {
            s.manager.update(cx, |m, cx| {
                m.settings = None;
                m.close(cx);
            });
        })
        .unwrap();
    let visual = &mut gpui::VisualTestContext::from_window(s.window.into(), cx);
    let unread_selector: &'static str =
        Box::leak(format!("mono-rail-unread-{}", s.id).into_boxed_str());
    let options_selector: &'static str =
        Box::leak(format!("mono-rail-options-{}", s.id).into_boxed_str());
    let row_selector: &'static str = Box::leak(format!("mono-rail-{}", s.id).into_boxed_str());
    let away = gpui::point(px(5.), px(5.));
    visual.simulate_mouse_move(away, None, Default::default());
    visual.run_until_parked();
    visual.refresh().unwrap();
    let row = visual.debug_bounds(row_selector).unwrap();
    assert!(visual.debug_bounds(unread_selector).is_none());
    assert!(visual.debug_bounds(options_selector).is_none());
    // Check the painted output too: an idle Mono used to paint a gray
    // status dot here, even with no unread reply and no pointer over it.
    s.window
        .update(visual, |_, window, _| {
            let scale = window.scale_factor();
            assert!(!window.painted_quads().iter().any(|quad| {
                let bounds = quad.bounds;
                bounds.left().0 >= f32::from(row.right() - px(28.)) * scale
                    && bounds.right().0 <= f32::from(row.right() - px(4.)) * scale
                    && bounds.top().0 >= f32::from(row.top()) * scale
                    && bounds.bottom().0 <= f32::from(row.bottom()) * scale
                    && (3. * scale..=8. * scale).contains(&bounds.size.width.0)
                    && (3. * scale..=8. * scale).contains(&bounds.size.height.0)
            }));
        })
        .unwrap();

    let post = |role, text: &str, visual: &mut gpui::VisualTestContext| {
        s.window
            .update(visual, |_, _, cx| {
                let chat = s.manager.read(cx).chats[&s.id].clone();
                chat.update(cx, |v, cx| v.mono_post(role, text.into(), cx))
                    .unwrap();
            })
            .unwrap();
        visual.run_until_parked();
        visual.refresh().unwrap();
    };
    post("user", "My question", visual);
    assert!(visual.debug_bounds(unread_selector).is_none());
    post("assistant", "A new reply", visual);
    let unread = visual
        .debug_bounds(unread_selector)
        .expect("an unseen assistant reply has an accent circle");
    assert_eq!(unread.size, gpui::size(px(6.), px(6.)));
    assert!(visual.debug_bounds(options_selector).is_none());
    let before_hover = visual.debug_bounds(row_selector).unwrap();
    visual.simulate_mouse_move(before_hover.center(), None, Default::default());
    visual.run_until_parked();
    visual.refresh().unwrap();
    assert!(
        visual.debug_bounds(unread_selector).is_none(),
        "options replace the unread circle on hover"
    );
    let options = visual.debug_bounds(options_selector).unwrap();
    assert_eq!(options.size, gpui::size(px(24.), px(24.)));
    assert_eq!(options.center(), unread.center());
    assert_eq!(visual.debug_bounds(row_selector).unwrap(), before_hover);
    visual.simulate_click(options.center(), Default::default());
    visual.run_until_parked();
    s.manager.read_with(visual, |m, _| {
        assert!(m.menu.is_some(), "the hover action opens Mono options");
        assert!(m.active.is_none(), "options must not open the Mono");
    });

    s.window
        .update(visual, |_, window, cx| {
            s.manager.update(cx, |m, cx| {
                m.menu = None;
                m.open(&s.id, window, cx);
            });
        })
        .unwrap();
    visual.simulate_mouse_move(away, None, Default::default());
    visual.run_until_parked();
    visual.refresh().unwrap();
    assert!(visual.debug_bounds(unread_selector).is_none());
    s.window
        .update(visual, |_, _, cx| {
            s.manager.update(cx, |m, cx| {
                assert_eq!(
                    m.roster.get(&s.id).unwrap().seen_rows,
                    m.chats[&s.id].read(cx).mono_rows(cx).len()
                );
                m.close(cx);
            });
        })
        .unwrap();
    visual.run_until_parked();
    visual.refresh().unwrap();
    assert!(
        visual.debug_bounds(unread_selector).is_none(),
        "a reply stays read when the Mono closes"
    );
}

#[gpui::test]
fn sidebar_right_click_opens_mono_menu_outside_the_mono_and_edits_its_look(
    cx: &mut TestAppContext,
) {
    cx.update(input::bind);
    let s = setup(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    // Leave the Mono, as when a session is open: only the rail remains.
    s.window
        .update(cx, |_, _, cx| {
            s.manager.update(cx, |m, cx| {
                m.settings = None;
                m.active = None;
                cx.notify();
            })
        })
        .unwrap();
    let visual = &mut gpui::VisualTestContext::from_window(s.window.into(), cx);
    visual.run_until_parked();
    let row = s
        .manager
        .read_with(visual, |m, _| m.rail_bounds[&s.id].get())
        .expect("the sidebar lists the Mono");
    let at = row.center();
    visual.simulate_event(gpui::MouseDownEvent {
        position: at,
        button: MouseButton::Right,
        modifiers: Default::default(),
        click_count: 1,
        first_mouse: false,
    });
    visual.simulate_event(gpui::MouseUpEvent {
        position: at,
        button: MouseButton::Right,
        modifiers: Default::default(),
        click_count: 1,
    });
    visual.run_until_parked();
    // MonoMenu opens beside the pointer with ten mascots and nine presets
    // plus the custom swatch, all in single rows.
    let first = visual
        .debug_bounds("mono-mascot-0")
        .expect("right-click opens the Mono's menu");
    let last = visual.debug_bounds("mono-mascot-9").unwrap();
    assert_eq!(first.top(), last.top());
    assert_eq!(first.size.height, px(32.));
    assert!(first.left() >= at.x);
    let custom = visual.debug_bounds("mono-custom-color").unwrap();
    assert_eq!(
        visual.debug_bounds("mono-color-0").unwrap().top(),
        custom.top()
    );
    let pink = visual.debug_bounds("mono-color-4").unwrap().center();
    visual.simulate_click(pink, Default::default());
    visual.run_until_parked();
    let color = s
        .manager
        .read_with(visual, |m, _| m.roster.get(&s.id).unwrap().color);
    assert_eq!(color, mono::COLORS_MONO[4]);
    // Enter in the name field commits and closes the menu.
    let name = visual.debug_bounds("mono-options-name").unwrap();
    visual.simulate_click(name.center(), Default::default());
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
    s.manager
        .read_with(visual, |m, _| assert!(m.menu.is_none()));
    visual.refresh().unwrap();
    visual
        .update_window(s.window.into(), |_, window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        })
        .unwrap();
    assert!(visual.debug_bounds("mono-mascot-0").is_none());
}

#[gpui::test]
fn habits_and_documents_search_like_sessions(cx: &mut TestAppContext) {
    let s = setup(cx);
    cx.update(|cx| cx.set_reduce_motion(true));
    let habit = |id: &str, name: &str| {
        let mut h = Habit::new(
            name.into(),
            "Do the work.".into(),
            habits::Schedule::default(),
            natsu_core::time::now_ms(),
        )
        .unwrap();
        h.id = id.into();
        h
    };
    let document = |id: &str, title: &str| mono::Document {
        id: id.into(),
        kind: "markdown".into(),
        title: title.into(),
        summary: String::new(),
        body: String::new(),
        created_at: 1,
        updated_at: 1,
    };
    s.window
        .update(cx, |_, _, cx| {
            s.manager.update(cx, |m, cx| {
                m.settings = None;
                m.overview_tab = OverviewTab::Habits;
                m.habits = vec![
                    habit("digest", "Morning digest"),
                    habit("report", "Weekly report"),
                ];
                let documents = &mut m.roster.get_mut(&s.id).unwrap().documents;
                documents.push(document("plan", "Launch plan"));
                documents.push(document("summary", "Release summary"));
                cx.notify();
            });
        })
        .unwrap();
    let visual = &mut gpui::VisualTestContext::from_window(s.window.into(), cx);
    visual.run_until_parked();
    let search = |visual: &mut gpui::VisualTestContext, key: &str, text: &str| {
        s.manager.update(visual, |m, cx| {
            m.fields[key].update(cx, |f, cx| f.set_text(text.into(), cx));
        });
        visual.run_until_parked();
    };
    assert!(visual.debug_bounds("mono-habit-report").is_some());
    search(visual, "mono-habit-search", "DIGEST");
    assert!(visual.debug_bounds("mono-habit-digest").is_some());
    assert!(visual.debug_bounds("mono-habit-report").is_none());

    s.manager.update(visual, |m, cx| {
        m.select_overview(OverviewTab::Documents, cx)
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("mono-document-plan").is_some());
    search(visual, "mono-document-search", "release");
    assert!(visual.debug_bounds("mono-document-plan").is_none());
    assert!(visual.debug_bounds("mono-document-summary").is_some());
}

/// A delegated session interrupted by an app restart reports its turn as
/// unfinished, and the read call it offers names the project a multi-project
/// Mono needs.
#[gpui::test]
fn completion_report_flags_an_interrupted_child_and_names_its_project(cx: &mut TestAppContext) {
    let s = setup(cx);
    let tool = serde_json::to_string(&natsu_core::tool::ToolCall::new("t", "Read")).unwrap();
    let progress = format!("Now reading main.rs...{}", " more".repeat(3000));
    let child = {
        let mut store = s.store.lock().unwrap();
        let child = store.create("codex", &s.project).unwrap().id;
        let mut transcript = natsu_core::transcript::Transcript::default();
        for (role, text) in [
            ("user", "Investigate"),
            ("assistant", progress.as_str()),
            ("tool", tool.as_str()),
        ] {
            transcript.begin(role);
            transcript.append(text);
        }
        store.write_rows(child, 0, &transcript.rows).unwrap();
        // The receipt opened when the turn started; the app quit before closing it.
        let mut settings = store.agent_settings(child).unwrap().unwrap_or_default();
        let turn = transcript.rows.iter().rposition(|r| r.is_prompt()).unwrap() + 1;
        settings.turns.insert(
            turn,
            natsu_core::agent::TurnInfo {
                started_at: Some(1),
                ..Default::default()
            },
        );
        store.save_agent_settings(child, &settings).unwrap();
        child
    };
    s.manager.update(cx, |m, cx| {
        m.chats[&s.id].update(cx, |chat, _| {
            chat.settings.usage_limit = Some(Default::default())
        });
        let mono = m.roster.get_mut(&s.id).unwrap();
        mono.projects.push("/elsewhere/other".into());
        mono.launches.push(natsu_core::mono::Launch {
            session_id: child,
            cwd: s.project.clone(),
            title: "Child".into(),
            harness: "codex".into(),
            model: None,
            request_id: None,
            origin_session_id: Some(s.session),
            origin_turn: 1,
            notify_on_complete: true,
            completed: false,
            dismissed: false,
            owned: true,
        });
        m.check_completions(cx);
    });
    cx.run_until_parked();
    s.manager.read_with(cx, |m, _| {
        let mono = m.roster.get(&s.id).unwrap();
        assert!(mono.launches.iter().all(|l| l.completed));
        let report = mono
            .outbox
            .iter()
            .find(|message| message.text.starts_with("[Delegated work completed]"))
            .map(|message| message.text.clone())
            .expect("the completion report is queued for the Mono");
        assert!(
            report.contains(&format!(
                "Session {child}: Child\n(its latest turn did not finish: the app quit or restarted while it was running. This is the last message it wrote, not a final answer:)"
            )),
            "{report}"
        );
        let json = &report[report.find("sessions.read {").unwrap() + "sessions.read ".len()..];
        let json = &json[..=json.find('}').unwrap()];
        let input: Value = serde_json::from_str(json).unwrap();
        natsu_core::mono::api::validate("sessions.read", &input).unwrap();
        assert_eq!(mono.project(input["project"].as_str()).unwrap(), s.project);
        assert_eq!(input["sessionId"], child);
    });
}

/// A report is read in the background after the readiness check. If the child
/// changes in between, `disturb` (applied right after the check) must hold the
/// report back, and `settle` lets the next check deliver a fresh one.
fn completion_is_held_until_the_child_settles(
    cx: &mut TestAppContext,
    disturb: impl Fn(&mut crate::conversation::Conversation),
    settle: impl Fn(&mut crate::conversation::Conversation),
) {
    let s = setup(cx);
    let child = {
        let mut store = s.store.lock().unwrap();
        let child = store.create("codex", &s.project).unwrap().id;
        let mut transcript = natsu_core::transcript::Transcript::default();
        for (role, text) in [("user", "Investigate"), ("assistant", "THE ANSWER")] {
            transcript.begin(role);
            transcript.append(text);
        }
        store.write_rows(child, 0, &transcript.rows).unwrap();
        child
    };
    s.window
        .update(cx, |shell, _, cx| {
            shell.mono_track_sessions(vec![child], cx)
        })
        .unwrap();
    cx.run_until_parked();
    let view = s
        .window
        .update(cx, |shell, _, cx| shell.mono_ensure_session(child, cx))
        .unwrap()
        .unwrap();
    cx.run_until_parked();
    let delivered = |m: &Monos| {
        m.roster
            .get(&s.id)
            .unwrap()
            .outbox
            .iter()
            .any(|message| message.text.starts_with("[Delegated work completed]"))
    };
    let completed = |m: &Monos| {
        m.roster
            .get(&s.id)
            .unwrap()
            .launches
            .iter()
            .all(|l| l.completed)
    };
    s.manager.update(cx, |m, cx| {
        m.chats[&s.id].update(cx, |chat, _| {
            chat.settings.usage_limit = Some(Default::default())
        });
        m.roster
            .get_mut(&s.id)
            .unwrap()
            .launches
            .push(natsu_core::mono::Launch {
                session_id: child,
                cwd: s.project.clone(),
                title: "Child".into(),
                harness: "codex".into(),
                model: None,
                request_id: None,
                origin_session_id: Some(s.session),
                origin_turn: 1,
                notify_on_complete: true,
                completed: false,
                dismissed: false,
                owned: true,
            });
        m.check_completions(cx);
        view.update(cx, |chat, _| disturb(chat));
    });
    cx.run_until_parked();
    s.manager.read_with(cx, |m, _| {
        assert!(
            !delivered(m),
            "the report must describe the child's latest turn"
        );
        assert!(!completed(m));
    });
    view.update(cx, |chat, _| settle(chat));
    s.manager.update(cx, |m, cx| m.check_completions(cx));
    cx.run_until_parked();
    s.manager.read_with(cx, |m, _| {
        assert!(delivered(m), "once the turn settles, the group reports");
        assert!(completed(m));
    });
}

/// A turn that starts after the readiness check, while the report is being
/// read, holds the report back until that turn settles.
#[gpui::test]
fn completion_waits_for_a_turn_started_while_its_report_was_read(cx: &mut TestAppContext) {
    completion_is_held_until_the_child_settles(
        cx,
        |chat| chat.busy = true,
        |chat| chat.busy = false,
    );
}

/// A whole turn can start and finish between the readiness check and delivery,
/// so busy is never seen. Its updated_at moved, so the held report is dropped
/// and the next check reports the newer turn.
#[gpui::test]
fn completion_drops_a_report_when_a_newer_turn_ran_while_it_was_read(cx: &mut TestAppContext) {
    completion_is_held_until_the_child_settles(cx, |chat| chat.summary.updated_at += 1, |_| {});
}

/// A stop clears busy at once, but the runtime settles the rows and the
/// receipt later; until then the child isn't ready to report.
#[gpui::test]
fn completion_waits_for_a_stop_to_settle(cx: &mut TestAppContext) {
    completion_is_held_until_the_child_settles(
        cx,
        |chat| chat.mono_set_stopping(true),
        |chat| chat.mono_set_stopping(false),
    );
}

/// A native stop leaves no row. Its closed receipt records the stop, so a
/// child stopped before an app restart still reports its turn as unfinished.
#[gpui::test]
fn completion_report_flags_a_child_stopped_before_a_restart(cx: &mut TestAppContext) {
    let s = setup(cx);
    let progress = "I will investigate this now";
    let child = {
        let mut store = s.store.lock().unwrap();
        let child = store.create("codex", &s.project).unwrap().id;
        let mut transcript = natsu_core::transcript::Transcript::default();
        for (role, text) in [("user", "Investigate"), ("assistant", progress)] {
            transcript.begin(role);
            transcript.append(text);
        }
        store.write_rows(child, 0, &transcript.rows).unwrap();
        let mut settings = store.agent_settings(child).unwrap().unwrap_or_default();
        settings.turns.insert(
            1,
            natsu_core::agent::TurnInfo {
                started_at: Some(1),
                duration_known: true,
                stopped: true,
                ..Default::default()
            },
        );
        store.save_agent_settings(child, &settings).unwrap();
        child
    };
    s.manager.update(cx, |m, cx| {
        m.chats[&s.id].update(cx, |chat, _| {
            chat.settings.usage_limit = Some(Default::default())
        });
        m.roster
            .get_mut(&s.id)
            .unwrap()
            .launches
            .push(natsu_core::mono::Launch {
                session_id: child,
                cwd: s.project.clone(),
                title: "Child".into(),
                harness: "codex".into(),
                model: None,
                request_id: None,
                origin_session_id: Some(s.session),
                origin_turn: 1,
                notify_on_complete: true,
                completed: false,
                dismissed: false,
                owned: true,
            });
        m.check_completions(cx);
    });
    cx.run_until_parked();
    s.manager.read_with(cx, |m, _| {
        let report = m
            .roster
            .get(&s.id)
            .unwrap()
            .outbox
            .iter()
            .find(|message| message.text.starts_with("[Delegated work completed]"))
            .map(|message| message.text.clone())
            .expect("the completion report is queued for the Mono");
        assert!(
            report.ends_with(&format!(
                "Session {child}: Child\n(its latest turn did not finish: it was stopped. This is the last message it wrote, not a final answer:)\n\n{progress}"
            )),
            "{report}"
        );
    });
}

/// Regression test for #419: while a delegated launch is waiting for queue
/// persistence or before its first turn writes a receipt, `check_completions`
/// must not send an empty report or mark the launch completed. Once the real
/// turn finishes and closes its receipt, exactly one report is sent with the
/// real answer.
#[gpui::test]
fn completion_waits_through_queued_launch_persistence_and_unstarted_turn(cx: &mut TestAppContext) {
    let s = setup(cx);
    let mut summary = {
        let store = s.store.lock().unwrap();
        let mut summary = store.create("codex", &s.project).unwrap();
        store
            .prepare_app_prompt(summary.id, "req-queued", "Investigate the bug")
            .unwrap();
        summary.has_messages = true;
        summary
    };
    let child = summary.id;
    summary.title = "Queued child".into();
    let view = s
        .window
        .update(cx, |shell, _, cx| {
            shell.mono_install_app(summary.clone(), Settings::default(), true, cx);
            shell.mono_session_entity(child).unwrap()
        })
        .unwrap();
    cx.run_until_parked();

    // Simulate draft_action having queued the launch prompt while save_follow_ups
    // has not yet persisted the new revision.
    view.update(cx, |chat, _| {
        chat.mono_test_queue_launch("app-prompt-queued", "Investigate the bug", true);
    });
    s.window
        .update(cx, |shell, _, cx| {
            let views = shell.mono_session_views(cx);
            let child_view = views.iter().find(|v| v.id == child).unwrap();
            assert!(
                child_view.busy,
                "a queued launch awaiting persistence must count as busy"
            );
        })
        .unwrap();

    s.manager.update(cx, |m, cx| {
        m.chats[&s.id].update(cx, |chat, _| {
            chat.settings.usage_limit = Some(Default::default())
        });
        m.roster
            .get_mut(&s.id)
            .unwrap()
            .launches
            .push(natsu_core::mono::Launch {
                session_id: child,
                cwd: s.project.clone(),
                title: "Queued child".into(),
                harness: "codex".into(),
                model: None,
                request_id: None,
                origin_session_id: Some(s.session),
                origin_turn: 1,
                notify_on_complete: true,
                completed: false,
                dismissed: false,
                owned: true,
            });
        m.check_completions(cx);
    });
    cx.run_until_parked();

    s.manager.read_with(cx, |m, _| {
        let mono = m.roster.get(&s.id).unwrap();
        assert!(!mono.launches.iter().any(|l| l.completed));
        assert!(
            !mono
                .outbox
                .iter()
                .any(|msg| msg.text.starts_with("[Delegated work completed]")),
            "no report may be sent while the launch is queued"
        );
    });

    // Even if the live view is idle (e.g. queue cleared before the first turn
    // writes rows/receipt), the turn-end gate must still refuse to complete.
    view.update(cx, |chat, _| chat.mono_test_clear_queue());
    s.manager.update(cx, |m, cx| m.check_completions(cx));
    cx.run_until_parked();
    s.manager.read_with(cx, |m, _| {
        let mono = m.roster.get(&s.id).unwrap();
        assert!(
            !mono.launches.iter().any(|l| l.completed),
            "an unstarted session without a turn receipt must not be marked completed"
        );
        assert!(
            !mono
                .outbox
                .iter()
                .any(|msg| msg.text.starts_with("[Delegated work completed]"))
        );
    });

    // Now the real first turn runs and closes its receipt.
    {
        let mut store = s.store.lock().unwrap();
        let mut transcript = natsu_core::transcript::Transcript::default();
        for (role, text) in [
            ("user", "Investigate the bug"),
            ("assistant", "Root cause found and fixed."),
        ] {
            transcript.begin(role);
            transcript.append(text);
        }
        store.write_rows(child, 0, &transcript.rows).unwrap();
        let mut settings = store.agent_settings(child).unwrap().unwrap_or_default();
        settings.turns.insert(
            1,
            natsu_core::agent::TurnInfo {
                started_at: Some(1),
                duration_known: true,
                ..Default::default()
            },
        );
        store.save_agent_settings(child, &settings).unwrap();
    }
    s.manager.update(cx, |m, cx| m.check_completions(cx));
    cx.run_until_parked();
    s.manager.read_with(cx, |m, _| {
        let mono = m.roster.get(&s.id).unwrap();
        assert!(mono.launches.iter().all(|l| l.completed));
        let reports: Vec<_> = mono
            .outbox
            .iter()
            .filter(|msg| msg.text.starts_with("[Delegated work completed]"))
            .collect();
        assert_eq!(reports.len(), 1);
        assert!(
            reports[0].text.contains(&format!(
                "Session {child}: Queued child\nRoot cause found and fixed."
            )),
            "{}",
            reports[0].text
        );
    });
}

/// While `install_app_launch` is deferred waiting for conversation history to
/// load, `mono_session_views` must treat the session as busy and
/// `check_completions` must not complete it prematurely.
#[gpui::test]
fn completion_waits_while_app_launch_awaits_history_load(cx: &mut TestAppContext) {
    let s = setup(cx);
    let mut summary = {
        let store = s.store.lock().unwrap();
        let mut summary = store.create("codex", &s.project).unwrap();
        store
            .prepare_app_prompt(summary.id, "req-history", "Start after load")
            .unwrap();
        summary.has_messages = true;
        summary
    };
    let child = summary.id;
    summary.title = "Loading child".into();

    s.window
        .update(cx, |shell, _, cx| {
            let mut settings = Settings::default();
            settings.account.id = "offline-history-fixture".into();
            shell.mono_install_app(summary.clone(), settings, false, cx);
            let views = shell.mono_session_views(cx);
            let child_view = views.iter().find(|v| v.id == child).unwrap();
            assert!(
                child_view.busy,
                "a non-draft app launch waiting for history load must be busy immediately"
            );
            shell
                .mono_ensure_session(child, cx)
                .unwrap()
                .update(cx, |v, cx| v.cancel_mono_start(cx));
        })
        .unwrap();

    s.manager.update(cx, |m, cx| {
        m.chats[&s.id].update(cx, |chat, _| {
            chat.settings.usage_limit = Some(Default::default())
        });
        m.roster
            .get_mut(&s.id)
            .unwrap()
            .launches
            .push(natsu_core::mono::Launch {
                session_id: child,
                cwd: s.project.clone(),
                title: "Loading child".into(),
                harness: "codex".into(),
                model: None,
                request_id: None,
                origin_session_id: Some(s.session),
                origin_turn: 1,
                notify_on_complete: true,
                completed: false,
                dismissed: false,
                owned: true,
            });
        m.check_completions(cx);
    });
    cx.run_until_parked();
    s.window
        .update(cx, |shell, _, cx| {
            let view = shell.mono_ensure_session(child, cx).unwrap();
            assert!(!view.read(cx).busy && !view.read(cx).mono_launch_pending());
        })
        .unwrap();
    s.manager.read_with(cx, |m, _| {
        let mono = m.roster.get(&s.id).unwrap();
        assert!(!mono.launches.iter().any(|l| l.completed));
        assert!(
            !mono
                .outbox
                .iter()
                .any(|msg| msg.text.starts_with("[Delegated work completed]"))
        );
    });
}

/// If a delegated launch fails before its first turn begins (via
/// `fail_follow_up` or a precondition like `worktree_removed`), startup-busy
/// clears and `check_completions` sends an explicit failure report instead of
/// hanging forever.
#[gpui::test]
fn completion_reports_explicit_startup_failures(cx: &mut TestAppContext) {
    let s = setup(cx);
    let make_child = |title: &str| {
        let store = s.store.lock().unwrap();
        let mut summary = store.create("codex", &s.project).unwrap();
        summary.title = title.into();
        summary.has_messages = true;
        summary
    };
    let failed_summary = make_child("Failed launch");
    let removed_summary = make_child("Removed worktree launch");
    let failed_id = failed_summary.id;
    let removed_id = removed_summary.id;

    let (failed_view, removed_view) = s
        .window
        .update(cx, |shell, _, cx| {
            shell.mono_install_app(failed_summary.clone(), Settings::default(), true, cx);
            shell.mono_install_app(removed_summary.clone(), Settings::default(), true, cx);
            (
                shell.mono_session_entity(failed_id).unwrap(),
                shell.mono_session_entity(removed_id).unwrap(),
            )
        })
        .unwrap();
    cx.run_until_parked();

    failed_view.update(cx, |chat, cx| {
        chat.mono_test_queue_launch("app-prompt-fail", "Run checks", false);
        chat.mono_test_fail_launch("app-prompt-fail", "Account is unavailable", cx);
    });
    removed_view.update(cx, |chat, _| {
        chat.mono_test_queue_launch("app-prompt-wt", "Run checks", false);
        chat.settings.worktree_removed = true;
    });
    cx.run_until_parked();

    s.window
        .update(cx, |shell, _, cx| {
            let views = shell.mono_session_views(cx);
            for id in [failed_id, removed_id] {
                let v = views.iter().find(|v| v.id == id).unwrap();
                assert!(!v.busy, "failed startup must release startup-busy");
                assert!(v.launch_failure.is_some());
            }
        })
        .unwrap();

    s.manager.update(cx, |m, cx| {
        m.chats[&s.id].update(cx, |chat, _| {
            chat.settings.usage_limit = Some(Default::default())
        });
        let launches = &mut m.roster.get_mut(&s.id).unwrap().launches;
        for (id, title) in [
            (failed_id, "Failed launch"),
            (removed_id, "Removed worktree launch"),
        ] {
            launches.push(natsu_core::mono::Launch {
                session_id: id,
                cwd: s.project.clone(),
                title: title.into(),
                harness: "codex".into(),
                model: None,
                request_id: None,
                origin_session_id: Some(s.session),
                origin_turn: 1,
                notify_on_complete: true,
                completed: false,
                dismissed: false,
                owned: true,
            });
        }
        m.check_completions(cx);
    });
    cx.run_until_parked();

    s.manager.read_with(cx, |m, _| {
        let mono = m.roster.get(&s.id).unwrap();
        assert!(mono.launches.iter().all(|l| l.completed));
        let report = mono
            .outbox
            .iter()
            .find(|msg| msg.text.starts_with("[Delegated work completed]"))
            .map(|msg| msg.text.clone())
            .expect("startup failure produces a completion report");
        assert!(
            report.contains(&format!(
                "Session {failed_id}: Failed launch\n(its turn could not start: Account is unavailable)"
            )),
            "{report}"
        );
        assert!(
            report.contains(&format!(
                "Session {removed_id}: Removed worktree launch\n(its turn could not start: the worktree was removed)"
            )),
            "{report}"
        );
    });
}

/// A silent turn with a closed receipt still reports once, and legacy/remote
/// sessions without receipts still report when rows show an answer or error.
#[gpui::test]
fn completion_reports_silent_settled_turn_and_receiptless_legacy_sessions(cx: &mut TestAppContext) {
    let s = setup(cx);
    let (silent_id, legacy_reply_id, legacy_error_id) = {
        let mut store = s.store.lock().unwrap();

        let silent_id = store.create("codex", &s.project).unwrap().id;
        let mut silent = natsu_core::transcript::Transcript::default();
        silent.begin("user");
        silent.append("Run silent command");
        store.write_rows(silent_id, 0, &silent.rows).unwrap();
        let mut settings = store.agent_settings(silent_id).unwrap().unwrap_or_default();
        settings.turns.insert(
            1,
            natsu_core::agent::TurnInfo {
                started_at: Some(1),
                duration_known: true,
                ..Default::default()
            },
        );
        store.save_agent_settings(silent_id, &settings).unwrap();

        let legacy_reply_id = store.create("codex", &s.project).unwrap().id;
        let mut legacy_reply = natsu_core::transcript::Transcript::default();
        for (role, text) in [("user", "Legacy prompt"), ("assistant", "Legacy answer")] {
            legacy_reply.begin(role);
            legacy_reply.append(text);
        }
        store
            .write_rows(legacy_reply_id, 0, &legacy_reply.rows)
            .unwrap();

        let legacy_error_id = store.create("codex", &s.project).unwrap().id;
        let mut legacy_error = natsu_core::transcript::Transcript::default();
        for (role, text) in [("user", "Legacy prompt"), ("error", "Provider crashed")] {
            legacy_error.begin(role);
            legacy_error.append(text);
        }
        store
            .write_rows(legacy_error_id, 0, &legacy_error.rows)
            .unwrap();

        (silent_id, legacy_reply_id, legacy_error_id)
    };

    s.manager.update(cx, |m, cx| {
        m.chats[&s.id].update(cx, |chat, _| {
            chat.settings.usage_limit = Some(Default::default())
        });
        let launches = &mut m.roster.get_mut(&s.id).unwrap().launches;
        for (id, title) in [
            (silent_id, "Silent"),
            (legacy_reply_id, "Legacy reply"),
            (legacy_error_id, "Legacy error"),
        ] {
            launches.push(natsu_core::mono::Launch {
                session_id: id,
                cwd: s.project.clone(),
                title: title.into(),
                harness: "codex".into(),
                model: None,
                request_id: None,
                origin_session_id: Some(s.session),
                origin_turn: 1,
                notify_on_complete: true,
                completed: false,
                dismissed: false,
                owned: true,
            });
        }
        m.check_completions(cx);
    });
    cx.run_until_parked();

    s.manager.read_with(cx, |m, _| {
        let mono = m.roster.get(&s.id).unwrap();
        assert!(mono.launches.iter().all(|l| l.completed));
        let report = mono
            .outbox
            .iter()
            .find(|msg| msg.text.starts_with("[Delegated work completed]"))
            .map(|msg| msg.text.clone())
            .expect("group report is delivered");
        assert!(
            report.contains(&format!(
                "Session {silent_id}: Silent\n(no written reply on its latest turn)"
            )),
            "{report}"
        );
        assert!(
            report.contains(&format!(
                "Session {legacy_reply_id}: Legacy reply\nLegacy answer"
            )),
            "{report}"
        );
        assert!(
            report.contains(&format!(
                "Session {legacy_error_id}: Legacy error\n(its latest turn did not finish: it failed with an error: Provider crashed. It wrote no message.)"
            )),
            "{report}"
        );
    });
}

#[gpui::test]
fn outbox_failed_rows_are_retryable_without_blocking_later_sends(cx: &mut TestAppContext) {
    let s = setup(cx);
    s.manager.update(cx, |m, _| {
        let row = |id: &str, internal, error| Message {
            id: id.into(),
            text: id.into(),
            sent_at: None,
            internal,
            error,
            attachments: Vec::new(),
        };
        m.roster.get_mut(&s.id).unwrap().outbox = vec![
            row("failed", false, Some("offline".into())),
            row("report", true, None),
            row("user", false, None),
        ];
        m.persisted_messages
            .extend(["failed".to_owned(), "user".to_owned()]);
        // A pending write must still hold the queue even if later rows are durable.
        assert!(m.next_outbox_message(&s.id, false).is_none());
        assert_eq!(m.next_outbox_message(&s.id, true).unwrap().id, "user");
        m.persisted_messages.insert("report".into());
        assert_eq!(m.next_outbox_message(&s.id, false).unwrap().id, "report");
        let failed = &mut m.roster.get_mut(&s.id).unwrap().outbox[0];
        assert_eq!(failed.error.as_deref(), Some("offline"));
        failed.error = None;
        assert_eq!(m.next_outbox_message(&s.id, false).unwrap().id, "failed");
    });
}

#[gpui::test]
fn background_document_and_launch_updates_preserve_open_document_selection(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let s = setup_shared(cx);
    let doc_a = "doc-a";
    let doc_b = "doc-b";
    let desktop =
        rusqlite::Connection::open(std::path::Path::new(&s.project).join("native.sqlite")).unwrap();
    let original = locked(&s.store)
        .unwrap()
        .persisted_session_id(s.session)
        .unwrap();
    desktop
        .execute(
            "INSERT INTO notes(id,slug,title,body,tags_json,created_at,updated_at,content_kind,artifact_kind)
             VALUES(?1,?1,'Document A','# Title A\n\nBody text.','[]',10,20,'artifact','document')",
            [doc_a],
        )
        .unwrap();
    let blocks_a = json!([{
        "id": "reply-a",
        "role": "assistant",
        "text": "Saved A.",
        "artifactCards": [{"id": doc_a, "kind": "document", "title": "Document A", "summary": ""}]
    }]);
    desktop
        .execute(
            "UPDATE sessions SET blocks_json=?2, updated_at=20 WHERE id=?1",
            rusqlite::params![original, blocks_a.to_string()],
        )
        .unwrap();
    s.manager.update(cx, |m, cx| m.refresh_work(&s.id, cx));
    cx.run_until_parked();

    let action = json!({"type": "document", "documentId": doc_a});
    s.manager
        .update(cx, |m, cx| m.card_action(&s.id, &action, cx));
    let visual = &mut gpui::VisualTestContext::from_window(s.window.into(), cx);
    visual.run_until_parked();
    visual.refresh().unwrap();

    let (reader_a_id, gen_before) = s.manager.update(visual, |m, cx| {
        let reader = m.documents[doc_a].clone();
        let selected = reader.update(cx, |view, cx| {
            let ok = view.select_substring_for_test("Body", cx);
            assert!(ok);
            assert_eq!(view.selected_text_for_test().as_deref(), Some("Body"));
            assert!(view.has_selection_menu_for_test(cx));
            ok
        });
        assert!(selected);
        (reader.entity_id(), m.work.document_generation(doc_a))
    });

    // Background connection inserts Document B and its card.
    desktop
        .execute(
            "INSERT INTO notes(id,slug,title,body,tags_json,created_at,updated_at,content_kind,artifact_kind)
             VALUES(?1,?1,'Document B','# Title B\n\nSecond document.','[]',25,25,'artifact','document')",
            [doc_b],
        )
        .unwrap();
    let blocks_ab = json!([
        blocks_a[0],
        {
            "id": "reply-b",
            "role": "assistant",
            "text": "Saved B.",
            "artifactCards": [{"id": doc_b, "kind": "document", "title": "Document B", "summary": ""}]
        }
    ]);
    desktop
        .execute(
            "UPDATE sessions SET blocks_json=?2, updated_at=25 WHERE id=?1",
            rusqlite::params![original, blocks_ab.to_string()],
        )
        .unwrap();
    s.manager.update(visual, |m, cx| {
        m.work.checked.remove(&s.id);
        m.refresh_work(&s.id, cx);
    });
    visual.run_until_parked();
    visual.refresh().unwrap();

    // Document B is listed, while Document A keeps its exact reader entity, selection, and Copy menu.
    s.manager.update(visual, |m, cx| {
        assert!(
            m.roster
                .get(&s.id)
                .unwrap()
                .documents
                .iter()
                .any(|d| d.id == doc_b)
        );
        let reader = m.documents[doc_a].clone();
        assert_eq!(reader.entity_id(), reader_a_id);
        reader.update(cx, |view, cx| {
            assert_eq!(view.selected_text_for_test().as_deref(), Some("Body"));
            assert!(view.has_selection_menu_for_test(cx));
        });
    });

    // Refreshing a side session launch also preserves Document A's reader and selection.
    let child_id = {
        let db = locked(&s.store).unwrap();
        let child = db.create("claude", &s.project).unwrap();
        db.persisted_session_id(child.id).unwrap()
    };
    let blocks_with_launch = json!([
        blocks_ab[0],
        blocks_ab[1],
        {
            "id": "reply-launch",
            "role": "assistant",
            "text": "Started a child.",
            "monoSpawnedSessions": [{
                "sessionId": child_id,
                "cwd": s.project,
                "title": "Side session",
                "harness": "claude",
                "model": "opus"
            }]
        }
    ]);
    desktop
        .execute(
            "UPDATE sessions SET blocks_json=?2, updated_at=28 WHERE id=?1",
            rusqlite::params![original, blocks_with_launch.to_string()],
        )
        .unwrap();
    s.manager.update(visual, |m, cx| {
        m.work.checked.remove(&s.id);
        m.refresh_work(&s.id, cx);
    });
    visual.run_until_parked();
    visual.refresh().unwrap();

    s.manager.update(visual, |m, cx| {
        assert!(!m.roster.get(&s.id).unwrap().launches.is_empty());
        let reader = m.documents[doc_a].clone();
        assert_eq!(reader.entity_id(), reader_a_id);
        reader.update(cx, |view, cx| {
            assert_eq!(view.selected_text_for_test().as_deref(), Some("Body"));
            assert!(view.has_selection_menu_for_test(cx));
        });
    });

    // Editing Document A's body still replaces its reader with the updated content.
    desktop
        .execute(
            "UPDATE notes SET body='# Title A\n\nRevised body.', updated_at=30 WHERE id=?1",
            [doc_a],
        )
        .unwrap();
    s.manager.update(visual, |m, cx| {
        m.work.checked.remove(&s.id);
        m.refresh_work(&s.id, cx);
    });
    visual.run_until_parked();
    visual.refresh().unwrap();

    s.manager.update(visual, |m, cx| {
        assert_eq!(m.work.documents[doc_a].body, "# Title A\n\nRevised body.");
        let reader = m.documents[doc_a].clone();
        assert_ne!(reader.entity_id(), reader_a_id);
        // Late read from an older revision must be ignored.
        m.finish_document_load(
            doc_a,
            gen_before,
            Ok(Some(mono::Document {
                id: doc_a.into(),
                kind: "document".into(),
                title: "Document A".into(),
                summary: String::new(),
                body: "# Stale\n\nOld body.".into(),
                created_at: 10,
                updated_at: 20,
            })),
            cx,
        );
        assert_eq!(m.work.documents[doc_a].body, "# Title A\n\nRevised body.");
    });

    // Deleting Document A discards its reader and surfaces the missing-document state.
    let gen_before_delete = s
        .manager
        .read_with(visual, |m, _| m.work.document_generation(doc_a));
    desktop
        .execute("DELETE FROM notes WHERE id=?1", [doc_a])
        .unwrap();
    s.manager.update(visual, |m, cx| {
        m.work.checked.remove(&s.id);
        m.refresh_work(&s.id, cx);
    });
    visual.run_until_parked();
    visual.refresh().unwrap();

    s.manager.update(visual, |m, cx| {
        assert_eq!(m.route, None);
        assert!(!m.work.documents.contains_key(doc_a));
        assert!(!m.documents.contains_key(doc_a));
        assert_eq!(
            m.error.as_deref(),
            Some("Document unavailable. It may have been deleted.")
        );
        // A late read from before deletion must never resurrect the document.
        m.finish_document_load(
            doc_a,
            gen_before_delete,
            Ok(Some(mono::Document {
                id: doc_a.into(),
                kind: "document".into(),
                title: "Document A".into(),
                summary: String::new(),
                body: "# Zombie".into(),
                created_at: 10,
                updated_at: 30,
            })),
            cx,
        );
        assert!(!m.work.documents.contains_key(doc_a));
        assert!(!m.documents.contains_key(doc_a));
    });
}

#[gpui::test]
fn upgraded_legacy_mono_recovers_memory_and_habits_whether_opened_or_scanned_first(
    cx: &mut TestAppContext,
) {
    for (scan_first, legacy_root_name) in [(false, "monos"), (true, "monos"), (true, "agents")] {
        let dir = std::env::temp_dir().join(format!("natsu-mono-legacy-{}", mono::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("natsu.db");
        let legacy_root = dir.join(legacy_root_name);
        let old = legacy_root.join("old-project-mono");
        std::fs::create_dir_all(old.join("memory")).unwrap();
        std::fs::write(old.join("MEMORY.md"), "- legacy fact\n").unwrap();
        std::fs::write(
            old.join("habits.json"),
            r#"[{"id":"h1","name":"Check CI","instructions":"Review failing builds","enabled":false,"schedule":{"kind":"daily"}}]"#,
        )
        .unwrap();
        std::fs::write(
            legacy_root.join("index.json"),
            r#"{"agents":[{"id":"old-project-mono","projects":["/legacy/app"]}]}"#,
        )
        .unwrap();

        let db = Store::open_natsu(&db_path).unwrap();
        let mut roster = Roster::default();
        roster.monos.push(Mono {
            id: "upgraded-mono".into(),
            name: "Upgraded".into(),
            projects: vec!["/legacy/app".into()],
            legacy_project: Some("/legacy/app".into()),
            ..Default::default()
        });
        roster.save(&db).unwrap();
        let summaries = db.sessions().unwrap();
        let store = Arc::new(Mutex::new(db));
        let database = store.clone();
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| Shell::new(database, summaries, "/legacy/app".into(), None, cx))
            })
            .unwrap()
        });
        cx.run_until_parked();
        let manager = window
            .update(cx, |shell, _, _| shell.mono_manager())
            .unwrap();
        if scan_first {
            manager.update(cx, |m, cx| m.check_habits(cx));
            cx.run_until_parked();
        }
        window
            .update(cx, |_, window, cx| {
                manager.update(cx, |m, cx| m.open("upgraded-mono", window, cx));
            })
            .unwrap();
        cx.run_until_parked();
        manager.read_with(cx, |m, _| {
            assert!(m.error.is_none(), "{:?}", m.error);
            assert!(
                m.roster
                    .get("upgraded-mono")
                    .unwrap()
                    .legacy_project
                    .is_none()
            );
            assert_eq!(m.files.as_ref().unwrap().memory, "- legacy fact\n");
            assert_eq!(m.habits.len(), 1);
            assert_eq!(m.habits[0].name, "Check CI");
        });

        // Reopen with a fresh Shell/Monos against the same database: imported once.
        let reopened_db = Store::open_natsu(&db_path).unwrap();
        let reopened_summaries = reopened_db.sessions().unwrap();
        let reopened_store = Arc::new(Mutex::new(reopened_db));
        let reopened_window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| {
                    Shell::new(
                        reopened_store,
                        reopened_summaries,
                        "/legacy/app".into(),
                        None,
                        cx,
                    )
                })
            })
            .unwrap()
        });
        cx.run_until_parked();
        let reopened_manager = reopened_window
            .update(cx, |shell, _, _| shell.mono_manager())
            .unwrap();
        reopened_window
            .update(cx, |_, window, cx| {
                reopened_manager.update(cx, |m, cx| m.open("upgraded-mono", window, cx));
            })
            .unwrap();
        cx.run_until_parked();
        reopened_manager.read_with(cx, |m, _| {
            assert!(m.error.is_none(), "{:?}", m.error);
            assert_eq!(m.files.as_ref().unwrap().memory, "- legacy fact\n");
            assert_eq!(m.habits.len(), 1);
            assert_eq!(m.habits[0].name, "Check CI");
        });
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[gpui::test]
fn upgraded_legacy_mono_conflict_reports_error_and_keeps_both_folders(cx: &mut TestAppContext) {
    let dir = std::env::temp_dir().join(format!("natsu-mono-conflict-{}", mono::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("natsu.db");
    let root = dir.join("monos");
    let old = root.join("old-project-mono");
    let dest = root.join("upgraded-mono");
    std::fs::create_dir_all(old.join("memory")).unwrap();
    std::fs::create_dir_all(dest.join("memory")).unwrap();
    std::fs::write(old.join("MEMORY.md"), "- old edit\n").unwrap();
    std::fs::write(dest.join("MEMORY.md"), "- new edit\n").unwrap();
    std::fs::write(
        root.join("index.json"),
        r#"{"agents":[{"id":"old-project-mono","projects":["/legacy/app"]}]}"#,
    )
    .unwrap();

    let db = Store::open_natsu(&db_path).unwrap();
    let mut roster = Roster::default();
    roster.monos.push(Mono {
        id: "upgraded-mono".into(),
        name: "Upgraded".into(),
        projects: vec!["/legacy/app".into()],
        legacy_project: Some("/legacy/app".into()),
        ..Default::default()
    });
    roster.save(&db).unwrap();
    let summaries = db.sessions().unwrap();
    let store = Arc::new(Mutex::new(db));
    let window = cx.update(|cx| {
        cx.open_window(Default::default(), |_, cx| {
            cx.new(|cx| Shell::new(store, summaries, "/legacy/app".into(), None, cx))
        })
        .unwrap()
    });
    cx.run_until_parked();
    let manager = window
        .update(cx, |shell, _, _| shell.mono_manager())
        .unwrap();
    manager.read_with(cx, |m, _| {
        assert!(
            m.error
                .as_deref()
                .is_some_and(|e| e.contains("/legacy/app"))
        );
        assert!(m.legacy_conflicts.contains("upgraded-mono"));
        assert_eq!(
            m.roster
                .get("upgraded-mono")
                .unwrap()
                .legacy_project
                .as_deref(),
            Some("/legacy/app")
        );
    });
    assert_eq!(
        std::fs::read_to_string(old.join("MEMORY.md")).unwrap(),
        "- old edit\n"
    );
    assert_eq!(
        std::fs::read_to_string(dest.join("MEMORY.md")).unwrap(),
        "- new edit\n"
    );
    assert!(
        std::fs::read_to_string(root.join("index.json"))
            .unwrap()
            .contains("old-project-mono")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

fn call_from(
    s: &Setup,
    session: i64,
    request: &str,
    action: &str,
    input: Value,
    cx: &mut TestAppContext,
) -> mpsc::Receiver<Result<Value, String>> {
    let (reply, rx) = mpsc::channel();
    let call = mono::bridge::Call {
        session,
        request_id: request.into(),
        action: action.into(),
        input,
        reply,
    };
    let handle: gpui::AnyWindowHandle = s.window.into();
    handle
        .update(cx, |_, w, cx| {
            s.manager.update(cx, |m, cx| m.app_call(call, w, cx))
        })
        .unwrap();
    cx.run_until_parked();
    rx
}

fn create_settled_child(
    s: &Setup,
    answer: &str,
    cx: &mut TestAppContext,
) -> (i64, Entity<Conversation>) {
    let child = {
        let mut store = s.store.lock().unwrap();
        let child = store.create("codex", &s.project).unwrap().id;
        let mut transcript = natsu_core::transcript::Transcript::default();
        for (role, text) in [("user", "Investigate"), ("assistant", answer)] {
            transcript.begin(role);
            transcript.append(text);
        }
        store.write_rows(child, 0, &transcript.rows).unwrap();
        child
    };
    s.window
        .update(cx, |shell, _, cx| {
            shell.mono_track_sessions(vec![child], cx)
        })
        .unwrap();
    cx.run_until_parked();
    let view = s
        .window
        .update(cx, |shell, _, cx| shell.mono_ensure_session(child, cx))
        .unwrap()
        .unwrap();
    cx.run_until_parked();
    (child, view)
}

fn install_running_habit(s: &Setup, cx: &mut TestAppContext) -> (i64, Entity<Conversation>) {
    let summary = {
        let store = s.store.lock().unwrap();
        store.create("codex", &s.project).unwrap()
    };
    let habit_session = summary.id;
    let view = cx.update(|cx| {
        let store = s.store.clone();
        let view = cx.new(|cx| Conversation::new(summary, store, cx));
        view.update(cx, |v, _| {
            v.mono_turn = 1;
            v.settings.usage_limit = Some(Default::default());
        });
        view
    });
    s.manager.update(cx, |m, _| {
        let mono = m.roster.get_mut(&s.id).unwrap();
        mono.habit_sessions.push(habit_session);
        let now = natsu_core::time::now_ms();
        m.running.insert(
            habit_session,
            RunningHabit {
                mono: s.id.clone(),
                habit: "habit-1".into(),
                view: view.clone(),
                started: now,
                launched: now,
                failure: None,
                waiting_since: None,
                cards: Vec::new(),
                mailbox: Vec::new(),
            },
        );
        m.active_run = Some(habit_session);
    });
    (habit_session, view)
}

#[gpui::test]
fn shared_db_habit_waits_for_delegated_sessions_and_receives_reports_in_mailbox(
    cx: &mut TestAppContext,
) {
    let s = setup_shared(cx);
    assert!(s.session > u32::MAX as i64, "shared DB uses 53-bit IDs");
    let (habit_session, habit_view) = install_running_habit(&s, cx);
    assert!(habit_session > u32::MAX as i64);

    // 1. Habit delegates via sessions.start (draft=true avoids spawning a real CLI).
    let start = call_from(
        &s,
        habit_session,
        "habit-start",
        "sessions.start",
        json!({
            "project": s.project,
            "prompt": "Run check",
            "title": "Habit Child",
            "draft": true
        }),
        cx,
    )
    .try_recv()
    .unwrap()
    .unwrap();
    let started_child = start["sessionId"].as_i64().unwrap();
    assert!(started_child > u32::MAX as i64);

    // Verify full 53-bit origin_session_id and unshifted origin_turn were persisted.
    s.manager.update(cx, |m, _| {
        let launch = m
            .roster
            .get_mut(&s.id)
            .unwrap()
            .launches
            .iter_mut()
            .find(|l| l.session_id == started_child)
            .unwrap();
        assert_eq!(launch.origin_session_id, Some(habit_session));
        assert_eq!(launch.origin_turn, 1);
        launch.notify_on_complete = true;
    });

    // 2. Habit stays open while delegated child is unfinished.
    s.manager
        .update(cx, |m, cx| m.habit_changed(habit_session, cx));
    cx.run_until_parked();
    s.manager.read_with(cx, |m, _| {
        assert!(
            m.running.contains_key(&habit_session),
            "habit must stay running until its delegated child completes"
        );
    });

    // 3. Test sessions.send with notifyOnComplete=true (both insert and update branches).
    let (sent_child, sent_view) = create_settled_child(&s, "HABIT RESULT", cx);
    s.manager.update(cx, |m, _| {
        // Dismiss the draft child so only sent_child is pending.
        for l in &mut m.roster.get_mut(&s.id).unwrap().launches {
            l.dismissed = true;
        }
    });
    sent_view.update(cx, |v, cx| v.load(cx));
    cx.run_until_parked();
    sent_view.update(cx, |v, _| {
        assert!(v.history_loaded());
        v.settings.account.id = "offline-mailbox-fixture".into();
        // Block dispatch even when a real CLI is installed.
        v.settings.worktree_removed = true;
    });
    let sent = call_from(
        &s,
        habit_session,
        "habit-send",
        "sessions.send",
        json!({
            "sessionId": sent_child,
            "prompt": "Follow up",
            "notifyOnComplete": true
        }),
        cx,
    )
    .try_recv()
    .unwrap();
    assert!(sent.is_ok(), "{sent:?}");

    s.manager.read_with(cx, |m, _| {
        let launch = m
            .roster
            .get(&s.id)
            .unwrap()
            .launches
            .iter()
            .find(|l| l.session_id == sent_child)
            .unwrap();
        assert_eq!(launch.origin_session_id, Some(habit_session));
        assert_eq!(launch.origin_turn, 1);
    });

    // Clear unsent input and bump habit turn, then call sessions.send again to exercise the update branch.
    sent_view.update(cx, |v, cx| {
        v.cancel_mono_start(cx);
        v.busy = false;
        v.input.update(cx, |input, _| input.content = "".into());
    });
    habit_view.update(cx, |v, _| v.mono_turn = 2);
    let sent_again = call_from(
        &s,
        habit_session,
        "habit-send-2",
        "sessions.send",
        json!({
            "sessionId": sent_child,
            "prompt": "Follow up 2",
            "notifyOnComplete": true
        }),
        cx,
    )
    .try_recv()
    .unwrap();
    assert!(sent_again.is_ok(), "{sent_again:?}");

    s.manager.read_with(cx, |m, _| {
        let launch = m
            .roster
            .get(&s.id)
            .unwrap()
            .launches
            .iter()
            .find(|l| l.session_id == sent_child)
            .unwrap();
        assert_eq!(launch.origin_session_id, Some(habit_session));
        assert_eq!(launch.origin_turn, 2);
    });

    // While habit_view is busy, completion report is deferred.
    habit_view.update(cx, |v, _| v.busy = true);
    s.manager.update(cx, |m, cx| m.check_completions(cx));
    cx.run_until_parked();
    s.manager.read_with(cx, |m, _| {
        let launch = m
            .roster
            .get(&s.id)
            .unwrap()
            .launches
            .iter()
            .find(|l| l.session_id == sent_child)
            .unwrap();
        assert!(!launch.completed, "report must wait while habit is busy");
        assert!(m.running[&habit_session].mailbox.is_empty());
    });

    // Once habit_view is idle, completion starts; mark busy during async read so
    // the delivered message remains inspectable in run.mailbox.
    habit_view.update(cx, |v, _| v.busy = false);
    s.manager.update(cx, |m, cx| {
        m.check_completions(cx);
        habit_view.update(cx, |v, _| v.busy = true);
    });
    cx.run_until_parked();
    s.manager.read_with(cx, |m, _| {
        let mono = m.roster.get(&s.id).unwrap();
        let launch = mono
            .launches
            .iter()
            .find(|l| l.session_id == sent_child)
            .unwrap();
        assert!(launch.completed);
        assert!(
            mono.outbox
                .iter()
                .all(|msg| !msg.text.starts_with("[Delegated work completed]")),
            "habit report must not leak into main chat outbox"
        );
        let mailbox = &m.running[&habit_session].mailbox;
        assert_eq!(mailbox.len(), 1);
        assert!(mailbox[0].text.starts_with("[Delegated work completed]"));
        assert!(mailbox[0].text.contains(&format!("Session {sent_child}:")));
        assert!(!mailbox[0].text.contains("HABIT RESULT"));
        assert!(mailbox[0].text.contains("worktree was removed"));
    });
}

#[gpui::test]
fn shared_db_main_chat_busy_defers_completion_until_idle(cx: &mut TestAppContext) {
    let s = setup_shared(cx);
    assert!(s.session > u32::MAX as i64);
    let (child, _view) = create_settled_child(&s, "MAIN RESULT", cx);

    s.manager.update(cx, |m, cx| {
        m.chats[&s.id].update(cx, |chat, _| {
            chat.settings.usage_limit = Some(Default::default());
            chat.busy = true;
        });
        m.roster
            .get_mut(&s.id)
            .unwrap()
            .launches
            .push(natsu_core::mono::Launch {
                session_id: child,
                cwd: s.project.clone(),
                title: "Child".into(),
                harness: "codex".into(),
                model: None,
                request_id: None,
                origin_session_id: Some(s.session),
                origin_turn: 1,
                notify_on_complete: true,
                completed: false,
                dismissed: false,
                owned: true,
            });
        m.check_completions(cx);
    });
    cx.run_until_parked();
    s.manager.read_with(cx, |m, _| {
        let mono = m.roster.get(&s.id).unwrap();
        assert!(!mono.launches[0].completed);
        assert!(mono.outbox.is_empty());
    });

    s.manager.update(cx, |m, cx| {
        m.chats[&s.id].update(cx, |chat, _| chat.busy = false);
        m.check_completions(cx);
    });
    cx.run_until_parked();
    s.manager.read_with(cx, |m, _| {
        let mono = m.roster.get(&s.id).unwrap();
        assert!(mono.launches[0].completed);
        assert!(
            mono.outbox
                .iter()
                .any(|msg| msg.text.starts_with("[Delegated work completed]"))
        );
    });
}

#[gpui::test]
fn shared_db_habit_child_approval_surfaces_in_attention_views_and_extends_timeout(
    cx: &mut TestAppContext,
) {
    let s = setup_shared(cx);
    let (habit_session, _habit_view) = install_running_habit(&s, cx);
    let (child, child_view) = create_settled_child(&s, "Pending", cx);

    child_view.update(cx, |v, cx| {
        v.push_test_approval("approval-1", "Run git status", cx);
    });
    s.manager.update(cx, |m, _| {
        m.roster
            .get_mut(&s.id)
            .unwrap()
            .launches
            .push(natsu_core::mono::Launch {
                session_id: child,
                cwd: s.project.clone(),
                title: "Child".into(),
                harness: "codex".into(),
                model: None,
                request_id: None,
                origin_session_id: Some(habit_session),
                origin_turn: 1,
                notify_on_complete: true,
                completed: false,
                dismissed: false,
                owned: true,
            });
        // Exceed the 60-minute normal timeout; approval wait should grant 12h grace.
        m.running.get_mut(&habit_session).unwrap().started =
            natsu_core::time::now_ms().saturating_sub(habits::TIMEOUT_MS + 60_000);
    });

    s.manager.read_with(cx, |m, cx| {
        let views = m.attention_views(&s.id, cx);
        assert!(
            views.iter().any(|v| v.read(cx).summary.id == child),
            "habit child approval must appear in attention_views on 53-bit IDs"
        );
    });

    s.manager.update(cx, |m, cx| m.check_habits(cx));
    cx.run_until_parked();
    s.manager.read_with(cx, |m, _| {
        let run = m
            .running
            .get(&habit_session)
            .expect("habit stays alive under 12h approval grace");
        assert!(run.waiting_since.is_some());
        assert!(run.failure.is_none());
    });
}

#[gpui::test]
fn shared_db_habit_timeout_detaches_without_stopping_running_child(cx: &mut TestAppContext) {
    let s = setup_shared(cx);
    let (habit_session, _habit_view) = install_running_habit(&s, cx);
    let (child, child_view) = create_settled_child(&s, "Long running", cx);

    s.manager.update(cx, |m, _| {
        m.roster
            .get_mut(&s.id)
            .unwrap()
            .launches
            .push(natsu_core::mono::Launch {
                session_id: child,
                cwd: s.project.clone(),
                title: "Long Child".into(),
                harness: "codex".into(),
                model: None,
                request_id: None,
                origin_session_id: Some(habit_session),
                origin_turn: 1,
                notify_on_complete: true,
                completed: false,
                dismissed: false,
                owned: true,
            });
        m.running.get_mut(&habit_session).unwrap().started =
            natsu_core::time::now_ms().saturating_sub(habits::TIMEOUT_MS + 60_000);
    });

    s.manager.update(cx, |m, cx| {
        m.check_completions(cx);
        assert!(!m.completion_work.is_empty());
        child_view.update(cx, |v, _| v.busy = true);
        m.check_habits(cx);
        assert!(child_view.read(cx).busy);
        child_view.update(cx, |v, _| v.busy = false);
    });
    cx.run_until_parked();
    s.manager.read_with(cx, |m, _| {
        assert!(
            !m.running.contains_key(&habit_session),
            "timed-out habit should finish and release active_run"
        );
        assert!(m.active_run.is_none());
        let launch = m
            .roster
            .get(&s.id)
            .unwrap()
            .launches
            .iter()
            .find(|l| l.session_id == child)
            .unwrap();
        assert!(launch.dismissed && !launch.completed);
        assert!(
            m.roster
                .get(&s.id)
                .unwrap()
                .outbox
                .iter()
                .all(|msg| !msg.text.starts_with("[Delegated work completed]"))
        );
    });
}

#[gpui::test]
fn shared_db_legacy_launch_recovers_unique_low32_and_rejects_ambiguous(cx: &mut TestAppContext) {
    let s = setup_shared(cx);
    let (habit_session, habit_view) = install_running_habit(&s, cx);
    let (child, _child_view) = create_settled_child(&s, "LEGACY RESULT", cx);

    // Deserialize legacy JSON missing originSessionId, with truncated 32-bit packed originTurn.
    let legacy: natsu_core::mono::Launch = serde_json::from_value(json!({
        "sessionId": child,
        "cwd": s.project,
        "title": "Legacy Child",
        "harness": "codex",
        "model": null,
        "originTurn": ((habit_session as u64) << 32) | 1,
        "notifyOnComplete": true
    }))
    .unwrap();
    assert_eq!(legacy.origin_session_id, None);

    s.manager.update(cx, |m, _| {
        m.roster.get_mut(&s.id).unwrap().launches.push(legacy);
    });

    // Unique low-32 match keeps the habit waiting and routes completion to its mailbox.
    s.manager
        .update(cx, |m, cx| m.habit_changed(habit_session, cx));
    cx.run_until_parked();
    assert!(
        s.manager
            .read_with(cx, |m, _| m.running.contains_key(&habit_session))
    );

    s.manager.update(cx, |m, cx| {
        m.check_completions(cx);
        habit_view.update(cx, |v, _| v.busy = true);
    });
    cx.run_until_parked();
    s.manager.read_with(cx, |m, _| {
        assert_eq!(m.running[&habit_session].mailbox.len(), 1);
        assert!(
            m.roster
                .get(&s.id)
                .unwrap()
                .outbox
                .iter()
                .all(|msg| !msg.text.starts_with("[Delegated work completed]"))
        );
    });

    // Ambiguous low-32 match (two distinct sessions share the same low 32 bits) must not match.
    let colliding = habit_session ^ (1_i64 << 40);
    s.manager.update(cx, |m, _| {
        let mono = m.roster.get_mut(&s.id).unwrap();
        mono.habit_sessions.push(colliding);
        mono.launches[0].completed = false;
        m.running.get_mut(&habit_session).unwrap().mailbox.clear();
    });
    habit_view.update(cx, |v, _| v.busy = false);
    s.manager.update(cx, |m, cx| {
        m.chats[&s.id].update(cx, |chat, _| {
            chat.settings.usage_limit = Some(Default::default());
        });
        m.check_completions(cx);
    });
    cx.run_until_parked();
    s.manager.read_with(cx, |m, _| {
        assert!(
            m.running[&habit_session].mailbox.is_empty(),
            "ambiguous legacy record must not guess the habit session"
        );
        assert!(
            m.roster
                .get(&s.id)
                .unwrap()
                .outbox
                .iter()
                .all(|msg| !msg.text.starts_with("[Delegated work completed]")),
            "ambiguous legacy record must not leak to main"
        );
    });
}
#[test]
fn compact_error_summary_drops_multiline_markdown_prose_and_caps_length() {
    let raw = format!(
        "Codex: session/prompt timed out\n\n# Heading\n{}",
        "**Markdown prose** ".repeat(500)
    );
    let summary = crate::conversation::composer_features::compact_error_summary(&raw);
    assert_eq!(summary, "Codex: session/prompt timed out");
    assert!(!summary.contains('\n'));

    let single_long = "Long single line error detail. ".repeat(100);
    let clipped = crate::conversation::composer_features::compact_error_summary(&single_long);
    assert!(clipped.encode_utf16().count() <= 240);
    assert!(clipped.ends_with('…'));
    assert!(!clipped.contains('\n'));
}

#[gpui::test]
fn delivered_mono_turn_failure_is_not_reinserted_into_outbox(cx: &mut TestAppContext) {
    let s = setup(cx);
    let handle: gpui::AnyWindowHandle = s.window.into();
    let chat = s.manager.read_with(cx, |m, _| m.chats[&s.id].clone());
    handle
        .update(cx, |_, window, cx| {
            s.manager.update(cx, |m, cx| m.dismiss_settings(window, cx));
        })
        .unwrap();

    // Simulate a delivered turn that produced assistant prose and then timed out.
    let delivered_msg = Message {
        id: "delivered-1".into(),
        text: "Commit and push the release".into(),
        sent_at: Some(1_000),
        internal: false,
        error: None,
        attachments: Vec::new(),
    };
    chat.update(cx, |c, cx| {
        c.mono_post("user", delivered_msg.text.clone(), cx).unwrap();
        c.mono_post(
            "assistant",
            format!("# Release notes\n{}", "Long markdown reply. ".repeat(200)),
            cx,
        )
        .unwrap();
        c.mono_post("error", "Codex: session/prompt timed out".into(), cx)
            .unwrap();
        c.mark_test_delivered(delivered_msg.id.clone(), cx);
        c.busy = false;
        c.set_test_status("Codex: session/prompt timed out");
    });
    s.manager.update(cx, |m, cx| {
        // Already removed from outbox once delivered; still tracked in inflight until turn ends.
        m.roster.get_mut(&s.id).unwrap().outbox.clear();
        m.inflight.insert(s.id.clone(), delivered_msg.clone());
        m.chat_changed(&s.id, cx);
    });

    let visual = &mut gpui::VisualTestContext::from_window(s.window.into(), cx);
    visual.run_until_parked();
    visual.refresh().unwrap();

    assert!(
        s.manager.read_with(visual, |m, _| m
            .roster
            .get(&s.id)
            .unwrap()
            .outbox
            .is_empty()),
        "delivered turn must never be re-inserted into mono.outbox on failure"
    );
    assert!(
        visual.debug_bounds("mono-pending-message").is_none(),
        "delivered turn must not render a duplicate Not sent bubble or Retry button"
    );
}

#[gpui::test]
fn undelivered_mono_turn_failure_stores_concise_diagnostic_without_prose(cx: &mut TestAppContext) {
    let s = setup(cx);
    let chat = s.manager.read_with(cx, |m, _| m.chats[&s.id].clone());
    let queued_msg = Message {
        id: "undelivered-1".into(),
        text: "Run tests".into(),
        sent_at: Some(2_000),
        internal: false,
        error: None,
        attachments: Vec::new(),
    };
    chat.update(cx, |c, cx| {
        c.mono_post("user", "Previous turn".into(), cx).unwrap();
        c.mono_post(
            "assistant",
            format!("Previous prose {}", "**markdown** ".repeat(300)),
            cx,
        )
        .unwrap();
        c.busy = false;
        c.set_test_status("Provider: connection refused");
    });
    s.manager.update(cx, |m, cx| {
        m.roster
            .get_mut(&s.id)
            .unwrap()
            .outbox
            .push(queued_msg.clone());
        m.inflight.insert(s.id.clone(), queued_msg.clone());
        m.chat_changed(&s.id, cx);
    });

    s.manager.read_with(cx, |m, _| {
        let outbox = &m.roster.get(&s.id).unwrap().outbox;
        assert_eq!(outbox.len(), 1);
        assert_eq!(outbox[0].id, "undelivered-1");
        let err = outbox[0].error.as_deref().unwrap();
        assert_eq!(err, "Provider: connection refused");
        assert!(!err.contains("Previous prose"));
        assert!(!err.contains('\n'));
    });
}

#[gpui::test]
fn mono_system_turn_boundary_excludes_previous_user_prose(cx: &mut TestAppContext) {
    let s = setup(cx);
    let chat = s.manager.read_with(cx, |m, _| m.chats[&s.id].clone());
    chat.update(cx, |c, cx| {
        c.mono_post("user", "Earlier user prompt".into(), cx)
            .unwrap();
        c.mono_post(
            "assistant",
            "Previous user reply with **secret markdown** prose.".into(),
            cx,
        )
        .unwrap();
        c.mono_post("mono-system", "[Delegated work completed]".into(), cx)
            .unwrap();
        c.mono_post("error", "ACP: session/prompt timed out".into(), cx)
            .unwrap();
        c.set_test_status("ACP: session/prompt timed out");
    });

    chat.read_with(cx, |c, cx| {
        let (ok, outcome) = c.external_outcome(cx);
        assert!(!ok);
        assert!(
            !outcome.contains("Previous user reply"),
            "mono-system turn outcome must not sweep up previous user turn prose: {outcome}"
        );
        let diagnostic = c.external_failure_diagnostic(cx).unwrap();
        assert_eq!(diagnostic, "ACP: session/prompt timed out");
        assert!(!diagnostic.contains("Previous user reply"));
        assert_eq!(c.external_status_state(cx), "failed");
    });

    // Verify full-prose contract of external_outcome() remains intact for normal completed turns.
    chat.update(cx, |c, cx| {
        c.mono_post("user", "Summarize status".into(), cx).unwrap();
        c.mono_post("assistant", "All systems nominal.".into(), cx)
            .unwrap();
        c.set_test_status("Ready");
    });
    chat.read_with(cx, |c, cx| {
        let (ok, outcome) = c.external_outcome(cx);
        assert!(ok);
        assert!(outcome.contains("All systems nominal."));
        assert!(c.external_failure_diagnostic(cx).is_none());
        assert_eq!(c.external_status_state(cx), "done");
    });
}

#[gpui::test]
fn pending_row_long_error_stays_within_viewport_without_scroll_hint(cx: &mut TestAppContext) {
    let s = setup(cx);
    let handle: gpui::AnyWindowHandle = s.window.into();
    let long_error = format!(
        "Codex: session/prompt timed out {}\n\n# Raw Markdown\n{}",
        "extra context ".repeat(40),
        "**prose** ".repeat(300)
    );
    handle
        .update(cx, |_, window, cx| {
            s.manager.update(cx, |m, cx| {
                m.dismiss_settings(window, cx);
                // Ensure the transcript body is mounted (`has_messages == true`).
                m.chats[&s.id].update(cx, |c, cx| {
                    c.mono_post("user", "Earlier message".into(), cx).unwrap();
                });
                m.roster.get_mut(&s.id).unwrap().outbox.push(Message {
                    id: "user-failed".into(),
                    text: "Run migration".into(),
                    sent_at: Some(3_000),
                    internal: false,
                    error: Some(long_error),
                    attachments: Vec::new(),
                });
                m.configure_chat(&s.id, cx);
            });
        })
        .unwrap();

    let visual = &mut gpui::VisualTestContext::from_window(s.window.into(), cx);
    visual.run_until_parked();
    visual.refresh().unwrap();

    let viewport = s
        .window
        .update(visual, |_, w, _| w.viewport_size())
        .unwrap();
    let error_bounds = visual
        .debug_bounds("mono-pending-error-user-failed")
        .expect("pending error alert must render");
    let retry_bounds = visual
        .debug_bounds("mono-pending-retry-user-failed")
        .expect("pending retry button must render");
    let discard_bounds = visual
        .debug_bounds("mono-pending-discard-user-failed")
        .expect("pending discard button must render");

    assert!(
        error_bounds.left() >= gpui::px(0.),
        "pending error must not overflow left edge: {error_bounds:?}"
    );
    assert!(
        discard_bounds.right() <= viewport.width,
        "pending controls must stay inside viewport: {discard_bounds:?} vs {viewport:?}"
    );
    assert!(
        retry_bounds.right() <= discard_bounds.left(),
        "retry and discard buttons must not overlap: {retry_bounds:?} vs {discard_bounds:?}"
    );
    assert!(
        error_bounds.size.height <= gpui::px(24.),
        "pending error alert must remain compact single-line: {error_bounds:?}"
    );
    assert!(
        visual
            .debug_bounds("mono-internal-queue-scroll-hint")
            .is_none(),
        "scroll hint must not render when only user-message failures exist"
    );
}

#[gpui::test]
fn internal_queue_scroll_hint_only_renders_when_list_overflows(cx: &mut TestAppContext) {
    let s = setup(cx);
    let handle: gpui::AnyWindowHandle = s.window.into();
    handle
        .update(cx, |_, window, cx| {
            s.manager.update(cx, |m, cx| {
                m.dismiss_settings(window, cx);
                m.roster.get_mut(&s.id).unwrap().outbox.push(Message {
                    id: "short-internal".into(),
                    text: "completion".into(),
                    sent_at: None,
                    internal: true,
                    error: Some("Offline".into()),
                    attachments: Vec::new(),
                });
                m.configure_chat(&s.id, cx);
            });
        })
        .unwrap();

    let visual = &mut gpui::VisualTestContext::from_window(s.window.into(), cx);
    visual.run_until_parked();
    visual.refresh().unwrap();
    handle
        .update(visual, |_, w, cx| {
            w.simulate_next_frame(cx);
        })
        .unwrap();
    visual.refresh().unwrap();

    assert!(visual.debug_bounds("mono-internal-queue-list").is_some());
    assert!(
        visual
            .debug_bounds("mono-internal-queue-scroll-hint")
            .is_none(),
        "short non-overflowing internal completion error must not show scroll hint"
    );

    s.manager.update(visual, |m, cx| {
        for id in ["overflow-1", "overflow-2", "overflow-3"] {
            m.roster.get_mut(&s.id).unwrap().outbox.push(Message {
                id: id.into(),
                text: "completion".into(),
                sent_at: None,
                internal: true,
                error: Some("Long failure. ".repeat(100)),
                attachments: Vec::new(),
            });
        }
        m.configure_chat(&s.id, cx);
    });
    visual.run_until_parked();
    visual.refresh().unwrap();
    handle
        .update(visual, |_, w, cx| {
            w.simulate_next_frame(cx);
        })
        .unwrap();
    visual.refresh().unwrap();

    assert!(
        visual
            .debug_bounds("mono-internal-queue-scroll-hint")
            .is_some(),
        "overflowing internal completion list must show scroll hint"
    );
}

#[gpui::test]
fn accessible_reorder_mono_rail_respects_bounds_and_updates_order(cx: &mut TestAppContext) {
    use crate::reorderable::ReorderAction;
    let s = setup(cx);
    s.manager.update(cx, |m, cx| {
        m.rail_ids = vec!["mono-a".into(), "mono-b".into(), "mono-c".into()];
        assert!(!m.reorder_mono_action("mono-a", ReorderAction::MoveEarlier, cx));
        assert!(m.reorder_mono_action("mono-a", ReorderAction::MoveLater, cx));
        assert_eq!(m.rail_ids, vec!["mono-b", "mono-a", "mono-c"]);
        assert!(m.reorder_mono_action("mono-c", ReorderAction::MoveToStart, cx));
        assert_eq!(m.rail_ids, vec!["mono-c", "mono-b", "mono-a"]);
        assert!(m.reorder_mono_action("mono-c", ReorderAction::MoveToEnd, cx));
        assert_eq!(m.rail_ids, vec!["mono-b", "mono-a", "mono-c"]);
        assert!(!m.reorder_mono_action("mono-c", ReorderAction::MoveLater, cx));
    });
}
