use super::*;
use base64::Engine;
use gpui::{TestAppContext, VisualTestContext, point};

#[gpui::test]
fn image_lightbox_opens_from_composer_and_sent_images_and_restores_focus(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::input::bind(cx);
        crate::image_lightbox::bind(cx);
        cx.set_reduce_motion(true);
    });
    let (window, _, active) = super::tests::window(cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    let path =
        std::env::temp_dir().join(format!("natsu-lightbox-{}.png", natsu_core::mono::new_id()));
    std::fs::write(&path, base64::engine::general_purpose::STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap()).unwrap();
    let input = window
        .update(visual, |shell, window, cx| {
            let input = shell.sessions[&active].read(cx).input.clone();
            shell.sessions[&active].update(cx, |view, cx| {
                view.input
                    .update(cx, |input, cx| input.set_text("Keep this draft".into(), cx));
                cx.notify();
            });
            window.focus(&input.focus_handle(cx), cx);
            input
        })
        .unwrap();
    visual.update(|_, cx| {
        cx.write_to_clipboard(ClipboardItem {
            entries: vec![gpui::ClipboardEntry::ExternalPaths(gpui::ExternalPaths(
                vec![path.clone()].into(),
            ))],
        })
    });
    let modifier = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    visual.simulate_keystrokes(&format!("{modifier}-v"));
    visual.run_until_parked();
    visual.refresh().unwrap();
    let thumbnail = visual.debug_bounds("composer-image-0").unwrap();
    visual.simulate_click(thumbnail.center(), Default::default());
    assert_eq!(
        visual.debug_bounds("image-lightbox").unwrap().size,
        window.update(visual, |_, w, _| w.viewport_size()).unwrap()
    );
    visual.simulate_keystrokes("escape");
    assert!(visual.debug_bounds("image-lightbox").is_none());
    window
        .update(visual, |shell, w, cx| {
            assert!(input.focus_handle(cx).is_focused(w));
            assert_eq!(input.read(cx).content.as_ref(), "Keep this draft");
            assert!(shell.image_lightbox.is_none());
        })
        .unwrap();

    // The remove button overlaps the thumbnail but must not open its preview.
    let thumbnail = visual.debug_bounds("composer-image-0").unwrap();
    visual.simulate_click(
        point(thumbnail.right() - px(4.), thumbnail.top() + px(4.)),
        Default::default(),
    );
    assert!(visual.debug_bounds("composer-image-0").is_none());
    assert!(visual.debug_bounds("image-lightbox").is_none());

    let data = base64::engine::general_purpose::STANDARD.encode(br##"<svg xmlns="http://www.w3.org/2000/svg" width="640" height="480"><rect width="640" height="480" fill="#4da3f5"/></svg>"##);
    window.update(visual, |shell, _, cx| {
        shell.sessions[&active].update(cx, |view, cx| {
            view.summary.has_messages = true;
            cx.notify();
        });
        let transcript = shell.sessions[&active].read(cx).transcript.clone();
        transcript.update(cx, |view, cx| view.patch(0, vec![
            natsu_core::transcript::Row { role: "user".into(), text: "Look at this".into(), first: true, sent_at: None },
            natsu_core::transcript::Row { role: natsu_core::transcript::attachments::ROLE.into(), text: serde_json::json!([{"kind":"image", "name":"Persisted image", "mimeType":"image/svg+xml", "data":data}]).to_string(), first: true, sent_at: None },
        ], cx));
    }).unwrap();
    visual.refresh().unwrap();
    let sent = visual.debug_bounds("transcript-image-0").unwrap();
    visual.simulate_click(sent.center(), Default::default());
    assert!(visual.debug_bounds("image-lightbox").is_some());
    assert!(visual.debug_bounds("lightbox-image").is_some());
    // A press on the backdrop closes immediately, just like onMouseDown in React.
    visual.simulate_mouse_down(point(px(4.), px(4.)), MouseButton::Left, Default::default());
    visual.simulate_mouse_up(point(px(4.), px(4.)), MouseButton::Left, Default::default());
    assert!(visual.debug_bounds("image-lightbox").is_none());
    let sent = visual.debug_bounds("transcript-image-0").unwrap();
    visual.simulate_click(sent.center(), Default::default());
    let close = visual.debug_bounds("close-image-preview").unwrap();
    visual.simulate_click(close.center(), Default::default());
    assert!(visual.debug_bounds("image-lightbox").is_none());
    std::fs::remove_file(path).unwrap();
}

#[gpui::test]
fn image_lightbox_annotation_replaces_composer_attachment_and_attaches_from_transcript(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        crate::input::bind(cx);
        crate::image_lightbox::bind(cx);
        cx.set_reduce_motion(true);
    });
    let (window, _, active) = super::tests::window(cx);
    let visual = &mut VisualTestContext::from_window(window.into(), cx);

    // 1. Create a real 120x90 PNG on disk and attach it to the composer.
    let original_path = std::env::temp_dir().join(format!(
        "natsu-annotate-src-{}.png",
        natsu_core::mono::new_id()
    ));
    let img = image::RgbaImage::from_pixel(120, 90, image::Rgba([30, 41, 59, 255]));
    img.save_with_format(&original_path, image::ImageFormat::Png)
        .unwrap();
    let original_bytes = std::fs::read(&original_path).unwrap();

    let input = window
        .update(visual, |shell, window, cx| {
            let input = shell.sessions[&active].read(cx).input.clone();
            shell.sessions[&active].update(cx, |view, cx| {
                view.input.update(cx, |input, cx| {
                    input.set_text("Please fix these:".into(), cx)
                });
                cx.notify();
            });
            window.focus(&input.focus_handle(cx), cx);
            input
        })
        .unwrap();
    visual.update(|_, cx| {
        cx.write_to_clipboard(ClipboardItem {
            entries: vec![gpui::ClipboardEntry::ExternalPaths(gpui::ExternalPaths(
                vec![original_path.clone()].into(),
            ))],
        })
    });
    let modifier = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    visual.simulate_keystrokes(&format!("{modifier}-v"));
    visual.run_until_parked();
    visual.refresh().unwrap();

    // Open composer attachment in ImageLightbox.
    let thumbnail = visual.debug_bounds("composer-image-0").unwrap();
    visual.simulate_click(thumbnail.center(), Default::default());
    visual.run_until_parked();
    visual.refresh().unwrap();
    assert!(visual.debug_bounds("image-lightbox").is_some());

    // Toggle Annotate, draw a rectangle, add a note, and click Apply.
    let toggle = visual.debug_bounds("toggle-annotate-mode").unwrap();
    visual.simulate_click(toggle.center(), Default::default());
    visual.refresh().unwrap();

    let img_bounds = visual.debug_bounds("lightbox-image").unwrap();
    let p0 = point(img_bounds.left() + px(15.), img_bounds.top() + px(15.));
    let p1 = point(img_bounds.right() - px(15.), img_bounds.bottom() - px(15.));
    visual.simulate_mouse_down(p0, MouseButton::Left, Default::default());
    visual.simulate_mouse_move(p1, Some(MouseButton::Left), Default::default());
    visual.simulate_mouse_up(p1, MouseButton::Left, Default::default());
    visual.refresh().unwrap();
    assert!(visual.debug_bounds("annotation-badge-1").is_some());

    // Focus note input and type a note.
    let note_row = visual.debug_bounds("annotation-note-1").unwrap();
    visual.simulate_click(note_row.center(), Default::default());
    visual.simulate_input("Fix broken layout");
    visual.refresh().unwrap();

    let apply = visual.debug_bounds("annotation-apply").unwrap();
    visual.simulate_click(apply.center(), Default::default());
    visual.run_until_parked();
    visual.refresh().unwrap();

    // Lightbox closes, original file is untouched, attachment is replaced with
    // a new annotated PNG, and numbered note is appended to the draft.
    assert!(visual.debug_bounds("image-lightbox").is_none());
    assert_eq!(std::fs::read(&original_path).unwrap(), original_bytes);
    let annotated_path = window
        .update(visual, |shell, _, cx| {
            let conv = shell.sessions[&active].read(cx);
            assert_eq!(
                input.read(cx).content.as_ref(),
                "Please fix these:\n\n[1] Fix broken layout"
            );
            assert_eq!(conv.attachments().len(), 1);
            assert_ne!(conv.attachments()[0], original_path);
            conv.attachments()[0].clone()
        })
        .unwrap();
    assert!(annotated_path.exists());
    let decoded = image::open(&annotated_path).unwrap().to_rgba8();
    assert_eq!(decoded.dimensions(), (120, 90));

    // 2. Annotating a transcript image adds a new attachment to the composer.
    let svg_data = base64::engine::general_purpose::STANDARD.encode(
        br##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="240"><rect width="320" height="240" fill="#334155"/></svg>"##,
    );
    window
        .update(visual, |shell, _, cx| {
            shell.sessions[&active].update(cx, |view, cx| {
                view.summary.has_messages = true;
                cx.notify();
            });
            let transcript = shell.sessions[&active].read(cx).transcript.clone();
            transcript.update(cx, |view, cx| {
                view.patch(
                    0,
                    vec![
                        natsu_core::transcript::Row {
                            role: "user".into(),
                            text: "Earlier screenshot".into(),
                            first: true,
                            sent_at: None,
                        },
                        natsu_core::transcript::Row {
                            role: natsu_core::transcript::attachments::ROLE.into(),
                            text: serde_json::json!([{"kind":"image", "name":"Turn 1", "mimeType":"image/svg+xml", "data":svg_data}]).to_string(),
                            first: true,
                            sent_at: None,
                        },
                    ],
                    cx,
                )
            });
        })
        .unwrap();
    visual.refresh().unwrap();

    let sent = visual.debug_bounds("transcript-image-0").unwrap();
    visual.simulate_click(sent.center(), Default::default());
    visual.run_until_parked();
    visual.refresh().unwrap();

    let toggle = visual.debug_bounds("toggle-annotate-mode").unwrap();
    visual.simulate_click(toggle.center(), Default::default());
    visual.refresh().unwrap();

    let img_bounds = visual.debug_bounds("lightbox-image").unwrap();
    let p0 = point(img_bounds.left() + px(30.), img_bounds.top() + px(30.));
    let p1 = point(img_bounds.left() + px(120.), img_bounds.top() + px(110.));
    visual.simulate_mouse_down(p0, MouseButton::Left, Default::default());
    visual.simulate_mouse_move(p1, Some(MouseButton::Left), Default::default());
    visual.simulate_mouse_up(p1, MouseButton::Left, Default::default());
    visual.refresh().unwrap();

    let apply = visual.debug_bounds("annotation-apply").unwrap();
    visual.simulate_click(apply.center(), Default::default());
    visual.run_until_parked();
    visual.refresh().unwrap();

    assert!(visual.debug_bounds("image-lightbox").is_none());
    let second_path = window
        .update(visual, |shell, _, cx| {
            let conv = shell.sessions[&active].read(cx);
            assert_eq!(conv.attachments().len(), 2);
            conv.attachments()[1].clone()
        })
        .unwrap();
    assert!(second_path.exists());

    let _ = std::fs::remove_file(original_path);
    let _ = std::fs::remove_file(annotated_path);
    let _ = std::fs::remove_file(second_path);
}
