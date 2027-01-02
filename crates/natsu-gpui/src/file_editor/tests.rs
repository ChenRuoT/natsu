use super::*;
use gpui::{EntityInputHandler, TestAppContext};

#[gpui::test]
fn replace_is_one_undo_and_autosave_formats_with_original_encoding(cx: &mut TestAppContext) {
    let path =
        std::env::temp_dir().join(format!("natsu-editor-parity-{}.json", std::process::id()));
    let original = "\u{feff}{\"word\":\"hello\",\"other\":\"hello\"}\r\n";
    std::fs::write(&path, original).unwrap();
    cx.update(|cx| cx.set_global(crate::settings::Preferences::default()));
    let window = cx.update(|cx| {
        cx.open_window(Default::default(), |_, cx| {
            let git = cx
                .new(|cx| ProjectGit::new(std::env::temp_dir().to_string_lossy().into_owned(), cx));
            cx.new(|cx| FileEditor::new(path.to_string_lossy().into_owned(), git, cx))
        })
        .unwrap()
    });
    cx.run_until_parked();
    window
        .update(cx, |e, w, cx| {
            e.open_search(w, cx);
            e.replace_open = true;
            e.search.update(cx, |i, cx| i.set_text("hello".into(), cx));
            e.replacement
                .update(cx, |i, cx| i.set_text("world".into(), cx));
        })
        .unwrap();
    cx.run_until_parked();
    window
        .update(cx, |e, _, cx| {
            assert_eq!(e.matches.len(), 2);
            e.replace_matches(true, cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    window
        .update(cx, |e, w, cx| {
            assert!(e.dirty);
            e.dismiss_search(w, cx);
            w.dispatch_action(Box::new(input::Undo), cx);
        })
        .unwrap();
    cx.run_until_parked();
    window
        .update(cx, |e, w, cx| {
            assert!(!e.dirty);
            e.open_search(w, cx);
            e.find_matches(cx);
        })
        .unwrap();
    cx.run_until_parked();
    window
        .update(cx, |e, _, cx| {
            assert_eq!(e.matches.len(), 2);
            e.replace_matches(true, cx);
        })
        .unwrap();
    cx.run_until_parked();
    cx.update(|cx| cx.update_global::<crate::settings::Preferences, _>(|p, _| p.autosave = true));
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(999));
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    cx.executor().advance_clock(Duration::from_millis(1));
    cx.run_until_parked();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "\u{feff}{ \"word\": \"world\", \"other\": \"world\" }\r\n"
    );
    window
        .update(cx, |e, _, _| assert!(!e.dirty && !e.saving))
        .unwrap();
    std::fs::remove_file(path).unwrap();
}

#[gpui::test]
fn autosave_refuses_external_edits_even_before_the_file_poll(cx: &mut TestAppContext) {
    let path = std::env::temp_dir().join(format!(
        "natsu-autosave-conflict-{}.txt",
        std::process::id()
    ));
    std::fs::write(&path, "original\n").unwrap();
    cx.update(|cx| {
        cx.set_global(crate::settings::Preferences {
            autosave: true,
            ..Default::default()
        })
    });
    let window = cx.update(|cx| {
        cx.open_window(Default::default(), |_, cx| {
            let git = cx
                .new(|cx| ProjectGit::new(std::env::temp_dir().to_string_lossy().into_owned(), cx));
            cx.new(|cx| FileEditor::new(path.to_string_lossy().into_owned(), git, cx))
        })
        .unwrap()
    });
    cx.run_until_parked();
    window
        .update(cx, |e, w, cx| {
            e.input
                .update(cx, |i, cx| i.replace_text_in_range(None, "draft ", w, cx))
        })
        .unwrap();
    cx.run_until_parked();
    std::fs::write(&path, "external\n").unwrap();
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    window
        .update(cx, |e, _, _| {
            assert!(e.dirty);
            assert!(e.error.as_ref().unwrap().contains("changed on disk"));
        })
        .unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "external\n");
    std::fs::remove_file(path).unwrap();
}

#[gpui::test]
fn saving_a_clean_file_still_applies_the_format_on_save_preference(cx: &mut TestAppContext) {
    let path = std::env::temp_dir().join(format!("natsu-clean-format-{}.json", std::process::id()));
    std::fs::write(&path, "{\"value\":1}").unwrap();
    cx.update(|cx| cx.set_global(crate::settings::Preferences::default()));
    let window = cx.update(|cx| {
        cx.open_window(Default::default(), |_, cx| {
            let git = cx
                .new(|cx| ProjectGit::new(std::env::temp_dir().to_string_lossy().into_owned(), cx));
            cx.new(|cx| FileEditor::new(path.to_string_lossy().into_owned(), git, cx))
        })
        .unwrap()
    });
    cx.run_until_parked();
    window
        .update(cx, |e, _, cx| {
            assert!(!e.dirty);
            e.save(cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "{ \"value\": 1 }\n"
    );
    std::fs::remove_file(path).unwrap();
}

#[gpui::test]
fn gbk_is_read_only_and_reloading_utf16_restores_editing(cx: &mut TestAppContext) {
    let path = std::env::temp_dir().join(format!("natsu gbk {}.txt", std::process::id()));
    let original = b"\xd6\xd0\xce\xc4\r\n";
    std::fs::write(&path, original).unwrap();
    let window = cx.update(|cx| {
        cx.open_window(Default::default(), |_, cx| {
            let git = cx
                .new(|cx| ProjectGit::new(std::env::temp_dir().to_string_lossy().into_owned(), cx));
            cx.new(|cx| FileEditor::new(path.to_string_lossy().into_owned(), git, cx))
        })
        .unwrap()
    });
    cx.run_until_parked();
    window
        .update(cx, |e, w, cx| {
            assert_eq!(e.input.read(cx).content.as_ref(), "中文\n");
            e.input.update(cx, |input, cx| {
                input.replace_text_in_range(None, "edit", w, cx)
            });
            e.save(cx);
            assert!(!e.saving && !e.dirty);
            assert_eq!(e.input.read(cx).content.as_ref(), "中文\n");
        })
        .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), original);
    std::fs::write(&path, [0xff, 0xfe, b'A', 0]).unwrap();
    window.update(cx, |e, _, cx| e.load(true, cx)).unwrap();
    cx.run_until_parked();
    window
        .update(cx, |e, w, cx| {
            e.input.update(cx, |input, cx| {
                input.replace_text_in_range(Some(0..1), "B", w, cx)
            });
            e.save(cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(std::fs::read(&path).unwrap(), [0xff, 0xfe, b'B', 0]);
    std::fs::remove_file(path).unwrap();
}

#[gpui::test]
fn idle_editor_skips_unchanged_files_and_notices_external_edits(cx: &mut TestAppContext) {
    let path = std::env::temp_dir().join(format!("natsu-idle-{}.md", std::process::id()));
    std::fs::write(&path, "abc").unwrap();
    cx.update(|cx| cx.set_global(crate::settings::Preferences::default()));
    let window = cx.update(|cx| {
        cx.open_window(Default::default(), |_, cx| {
            let git = cx
                .new(|cx| ProjectGit::new(std::env::temp_dir().to_string_lossy().into_owned(), cx));
            cx.new(|cx| FileEditor::new_deferred(path.to_string_lossy().into_owned(), git, cx))
        })
        .unwrap()
    });
    window
        .update(cx, |v, _, cx| v.set_visible(true, cx))
        .unwrap();
    cx.run_until_parked();
    for _ in 0..3 {
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
    }
    window
        .update(cx, |v, _, _| {
            assert!(v.disk_stamp.is_some());
            assert!(read_if_changed(&path, v.disk_stamp, false).is_none());
            assert!(
                read_if_changed(&path, v.disk_stamp, true)
                    .unwrap()
                    .1
                    .is_ok()
            );
        })
        .unwrap();
    std::fs::write(&path, "external").unwrap();
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    window
        .update(cx, |v, _, cx| {
            assert_eq!(v.input.read(cx).content.as_ref(), "external")
        })
        .unwrap();
    std::fs::remove_file(path).unwrap();
}

#[gpui::test]
fn header_controls_are_keyboard_focusable_and_status_footer_reflects_tab_moves_focus(
    cx: &mut TestAppContext,
) {
    let path = std::env::temp_dir().join(format!(
        "natsu-editor-a11y-header-{}.md",
        std::process::id()
    ));
    std::fs::write(&path, "# Title\n\nBody\n").unwrap();
    cx.update(|cx| {
        crate::input::bind(cx);
        cx.set_global(crate::settings::Preferences::default());
    });
    let window = cx.update(|cx| {
        cx.open_window(Default::default(), |_, cx| {
            let git = cx
                .new(|cx| ProjectGit::new(std::env::temp_dir().to_string_lossy().into_owned(), cx));
            cx.new(|cx| FileEditor::new(path.to_string_lossy().into_owned(), git, cx))
        })
        .unwrap()
    });
    cx.run_until_parked();

    window
        .update(cx, |editor, w, cx| {
            assert!(editor.has_focusable_header_controls());
            assert!(editor.focus_header_controls(w, cx));
            assert!(editor.header_controls_focused(w, cx));
            assert!(!editor.input.focus_handle(cx).is_focused(w));

            // Switch to source mode if markdown opened in preview.
            if editor.preview {
                editor.toggle_preview(w, cx);
            }
            assert!(editor.focus_header_controls(w, cx));
            assert!(editor.word_wrap_focus.is_focused(w));

            editor
                .input
                .update(cx, |input, cx| input.set_tab_moves_focus(true, cx));
            assert!(editor.input.read(cx).tab_moves_focus());
        })
        .unwrap();
    cx.run_until_parked();
    let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
    for key in ["enter", "space"] {
        let before = window
            .update(&mut visual, |editor, _, cx| {
                editor.input.read(cx).word_wrap()
            })
            .unwrap();
        let keystroke = gpui::Keystroke::parse(key).unwrap();
        visual.simulate_event(gpui::KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        visual.simulate_event(gpui::KeyUpEvent { keystroke });
        visual.run_until_parked();
        window
            .update(&mut visual, |editor, _, cx| {
                assert_ne!(editor.input.read(cx).word_wrap(), before)
            })
            .unwrap();
    }
    std::fs::remove_file(path).unwrap();
}

#[gpui::test]
fn zoom_actions_scale_active_image_tabs_and_propagate_for_text_tabs(cx: &mut TestAppContext) {
    struct WorkspaceHost {
        editor: Entity<FileEditor>,
        workspace_zooms: usize,
    }
    impl gpui::Render for WorkspaceHost {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .key_context("Workspace")
                .on_action(cx.listener(|this, _: &crate::shell::ZoomIn, _, _| {
                    this.workspace_zooms += 1;
                }))
                .on_action(cx.listener(|this, _: &crate::shell::ZoomOut, _, _| {
                    this.workspace_zooms += 1;
                }))
                .on_action(cx.listener(|this, _: &crate::shell::ResetZoom, _, _| {
                    this.workspace_zooms += 1;
                }))
                .child(self.editor.clone())
        }
    }

    let tmp = std::env::temp_dir();
    let img_path = tmp.join(format!("natsu-zoom-test-{}.png", std::process::id()));
    let txt_path = tmp.join(format!("natsu-zoom-test-{}.txt", std::process::id()));
    std::fs::write(&img_path, include_bytes!("../../assets/natsu.png")).unwrap();
    std::fs::write(&txt_path, "hello world\n").unwrap();

    cx.update(|cx| {
        crate::input::bind(cx);
        cx.set_global(crate::settings::Preferences::default());
    });

    // 1. Image tab intercepts ZoomIn / ZoomOut / ResetZoom without propagating.
    let img_window = cx.update(|cx| {
        cx.open_window(Default::default(), |_, cx| {
            let git = cx.new(|cx| ProjectGit::new(tmp.to_string_lossy().into_owned(), cx));
            let editor =
                cx.new(|cx| FileEditor::new(img_path.to_string_lossy().into_owned(), git, cx));
            cx.new(|_| WorkspaceHost {
                editor,
                workspace_zooms: 0,
            })
        })
        .unwrap()
    });
    cx.run_until_parked();
    img_window
        .update(cx, |host, w, cx| {
            let focus = host.editor.read(cx).focus.clone();
            w.focus(&focus, cx);
        })
        .unwrap();
    cx.run_until_parked();
    let visual = &mut gpui::VisualTestContext::from_window(img_window.into(), cx);
    visual.dispatch_action(crate::shell::ZoomIn);
    visual.run_until_parked();
    img_window
        .read_with(visual, |host, cx| {
            assert_eq!(host.workspace_zooms, 0);
            let media = host.editor.read(cx).media.as_ref().unwrap().read(cx);
            assert!(media.is_canvas());
            assert!(media.zoom().is_some());
        })
        .unwrap();
    visual.dispatch_action(crate::shell::ResetZoom);
    visual.run_until_parked();
    img_window
        .read_with(visual, |host, cx| {
            assert_eq!(host.workspace_zooms, 0);
            let media = host.editor.read(cx).media.as_ref().unwrap().read(cx);
            assert_eq!(media.zoom(), None);
        })
        .unwrap();

    // 2. Text tab propagates ZoomIn to Workspace.
    let txt_window = cx.update(|cx| {
        cx.open_window(Default::default(), |_, cx| {
            let git = cx.new(|cx| ProjectGit::new(tmp.to_string_lossy().into_owned(), cx));
            let editor =
                cx.new(|cx| FileEditor::new(txt_path.to_string_lossy().into_owned(), git, cx));
            cx.new(|_| WorkspaceHost {
                editor,
                workspace_zooms: 0,
            })
        })
        .unwrap()
    });
    cx.run_until_parked();
    txt_window
        .update(cx, |host, w, cx| {
            let focus = host.editor.read(cx).focus.clone();
            w.focus(&focus, cx);
        })
        .unwrap();
    cx.run_until_parked();
    let visual = &mut gpui::VisualTestContext::from_window(txt_window.into(), cx);
    visual.dispatch_action(crate::shell::ZoomIn);
    visual.run_until_parked();
    txt_window
        .read_with(visual, |host, _| {
            assert_eq!(host.workspace_zooms, 1);
        })
        .unwrap();

    #[cfg(not(target_os = "macos"))]
    {
        let avif_path = tmp.join(format!("natsu-avif-test-{}.avif", std::process::id()));
        std::fs::write(
            &avif_path,
            b"\x00\x00\x00\x1cftypavif\x00\x00\x00\x00mif1avif",
        )
        .unwrap();
        let avif_window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                let git = cx.new(|cx| ProjectGit::new(tmp.to_string_lossy().into_owned(), cx));
                cx.new(|cx| FileEditor::new(avif_path.to_string_lossy().into_owned(), git, cx))
            })
            .unwrap()
        });
        cx.run_until_parked();
        avif_window
            .read_with(cx, |editor, cx| {
                assert!(editor.image.is_none());
                let media = editor
                    .media
                    .as_ref()
                    .expect("avif should open MediaPreview")
                    .read(cx);
                assert!(!media.is_canvas());
            })
            .unwrap();
        let _ = std::fs::remove_file(avif_path);
    }

    let _ = std::fs::remove_file(img_path);
    let _ = std::fs::remove_file(txt_path);
}
