use super::*;
use base64::Engine;
use gpui::{TestAppContext, VisualTestContext, point};
use std::path::PathBuf;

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
            natsu_core::transcript::Row { role: "user".into(), text: "Look at this".into(), first: true, sent_at: None, delivered: false },
            natsu_core::transcript::Row { role: natsu_core::transcript::attachments::ROLE.into(), text: serde_json::json!([{"kind":"image", "name":"Persisted image", "mimeType":"image/svg+xml", "data":data}]).to_string(), first: true, sent_at: None, delivered: false },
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

    // It is ready to draw on. The note opens with the rectangle and has the
    // focus, so typing goes straight into it.
    assert!(visual.debug_bounds("annotation-toolbar").is_some());

    let img_bounds = visual.debug_bounds("lightbox-image").unwrap();
    let p0 = point(img_bounds.left() + px(15.), img_bounds.top() + px(15.));
    let p1 = point(img_bounds.right() - px(15.), img_bounds.bottom() - px(15.));
    visual.simulate_mouse_down(p0, MouseButton::Left, Default::default());
    visual.simulate_mouse_move(p1, Some(MouseButton::Left), Default::default());
    visual.simulate_mouse_up(p1, MouseButton::Left, Default::default());
    visual.refresh().unwrap();
    assert!(visual.debug_bounds("annotation-badge-1").is_some());

    assert!(visual.debug_bounds("annotation-note-1").is_some());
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
                            delivered: false,
                        },
                        natsu_core::transcript::Row {
                            role: natsu_core::transcript::attachments::ROLE.into(),
                            text: serde_json::json!([{"kind":"image", "name":"Turn 1", "mimeType":"image/svg+xml", "data":svg_data}]).to_string(),
                            first: true,
                            sent_at: None,
                            delivered: false,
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

const MODIFIER: &str = if cfg!(target_os = "macos") {
    "cmd"
} else {
    "ctrl"
};

fn setup(cx: &mut TestAppContext) -> (gpui::WindowHandle<Shell>, Entity<Conversation>) {
    cx.update(|cx| {
        crate::input::bind(cx);
        crate::image_lightbox::bind(cx);
        cx.set_reduce_motion(true);
    });
    let (window, _, active) = super::tests::window(cx);
    let chat = window
        .update(cx, |shell, w, cx| {
            let chat = shell.sessions[&active].clone();
            w.focus(&chat.read(cx).input.focus_handle(cx), cx);
            chat
        })
        .unwrap();
    (window, chat)
}

fn temp(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("natsu-{}-{name}", natsu_core::mono::new_id()))
}

fn settle(visual: &mut VisualTestContext) {
    visual.run_until_parked();
    visual.refresh().unwrap();
}

fn attach(visual: &mut VisualTestContext, chat: &Entity<Conversation>, paths: &[&PathBuf]) {
    let paths = paths.iter().map(|path| (*path).clone()).collect();
    chat.update(visual, |chat, cx| chat.add_attachments(paths, cx));
    settle(visual);
}

fn click(visual: &mut VisualTestContext, selector: &'static str) {
    let bounds = visual.debug_bounds(selector).expect(selector);
    visual.simulate_click(bounds.center(), Default::default());
    settle(visual);
}

fn drag(visual: &mut VisualTestContext, from: gpui::Point<Pixels>, to: gpui::Point<Pixels>) {
    visual.simulate_mouse_down(from, MouseButton::Left, Default::default());
    visual.simulate_mouse_move(to, Some(MouseButton::Left), Default::default());
    visual.simulate_mouse_up(to, MouseButton::Left, Default::default());
    settle(visual);
}

/// Drags between two places given as fractions of the shown image.
fn draw(visual: &mut VisualTestContext, from: (f32, f32), to: (f32, f32)) {
    let image = visual.debug_bounds("lightbox-image").unwrap();
    let at = |(x, y): (f32, f32)| image.origin + point(image.size.width * x, image.size.height * y);
    drag(visual, at(from), at(to));
}

fn note(visual: &mut VisualTestContext, badge: &'static str, text: &str) {
    click(visual, badge);
    visual.simulate_input(text);
    settle(visual);
}

fn draft(visual: &mut VisualTestContext, chat: &Entity<Conversation>) -> String {
    chat.read_with(visual, |chat, cx| chat.input.read(cx).content.to_string())
}

fn attached(visual: &mut VisualTestContext, chat: &Entity<Conversation>) -> Vec<PathBuf> {
    chat.read_with(visual, |chat, _| chat.attachments().to_vec())
}

fn show_image(visual: &mut VisualTestContext, chat: &Entity<Conversation>) {
    let data = base64::engine::general_purpose::STANDARD.encode(br##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="240"><rect width="320" height="240" fill="#334155"/></svg>"##);
    chat.update(visual, |chat, cx| {
        chat.summary.has_messages = true;
        chat.transcript.update(cx, |view, cx| view.patch(0, vec![
            natsu_core::transcript::Row { role: "user".into(), text: "Look".into(), first: true, sent_at: None, delivered: false },
            natsu_core::transcript::Row { role: natsu_core::transcript::attachments::ROLE.into(), text: serde_json::json!([{"kind":"image", "name":"Sent", "mimeType":"image/svg+xml", "data":data}]).to_string(), first: true, sent_at: None, delivered: false },
        ], cx));
        cx.notify();
    });
    settle(visual);
}

#[gpui::test]
fn an_image_annotated_in_a_mono_chat_goes_to_that_mono(cx: &mut TestAppContext) {
    let (window, project_chat) = setup(cx);
    window
        .update(cx, |shell, w, cx| {
            shell
                .mono_manager()
                .update(cx, |m, cx| m.create(Vec::new(), w, cx));
        })
        .unwrap();
    cx.run_until_parked();
    let mono = window
        .update(cx, |shell, _, cx| {
            assert!(shell.mono_active(cx));
            shell.mono_manager().read(cx).chat().unwrap()
        })
        .unwrap();
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    show_image(visual, &mono);
    click(visual, "mono-composer");
    visual.update(|w, cx| w.focus(&mono.read(cx).input.focus_handle(cx), cx));
    settle(visual);
    visual.simulate_input("[1] red");
    settle(visual);
    assert_eq!(draft(visual, &mono), "[1] red");
    click(visual, "transcript-image-0");
    click(visual, "toggle-annotate-mode");
    draw(visual, (0.2, 0.2), (0.6, 0.6));
    note(visual, "annotation-badge-1", "red");
    click(visual, "annotation-apply");
    assert!(visual.debug_bounds("image-lightbox").is_none());

    assert_eq!(draft(visual, &mono), "[1] red\n\n[1] red");
    let files = attached(visual, &mono);
    assert_eq!(files.len(), 1);
    remove_first_image(visual);
    assert_eq!(draft(visual, &mono), "[1] red");
    assert!(attached(visual, &mono).is_empty());
    assert_eq!(draft(visual, &project_chat), "");
    assert!(attached(visual, &project_chat).is_empty());
    std::fs::remove_file(&files[0]).unwrap();
}

#[gpui::test]
fn an_image_without_a_chat_offers_no_annotation(cx: &mut TestAppContext) {
    let (window, _) = setup(cx);
    let path = temp("plain.png");
    image::RgbaImage::new(40, 30).save(&path).unwrap();
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    settle(visual);
    window
        .update(visual, |_, w, cx| {
            w.dispatch_action(
                Box::new(crate::image_lightbox::Open::preview(
                    crate::image_lightbox::Source::Path(path.clone()),
                    "Plain",
                    None,
                )),
                cx,
            )
        })
        .unwrap();
    settle(visual);
    assert!(visual.debug_bounds("lightbox-image").is_some());
    assert!(visual.debug_bounds("toggle-annotate-mode").is_none());
    std::fs::remove_file(path).unwrap();
}

#[gpui::test]
fn a_rotated_photo_is_exported_upright_as_a_photo(cx: &mut TestAppContext) {
    let (window, chat) = setup(cx);
    // 400x200 pixels that EXIF says to turn a quarter clockwise.
    let mut jpeg = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(400, 200, image::Rgb([20, 30, 40]))
        .write_to(&mut jpeg, image::ImageFormat::Jpeg)
        .unwrap();
    let mut bytes = jpeg.into_inner();
    let mut exif = b"\xff\xe1\x00\x22Exif\0\0II*\0\x08\0\0\0\x01\0".to_vec();
    exif.extend(b"\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0");
    bytes.splice(2..2, exif);
    let path = temp("rotated.jpg");
    std::fs::write(&path, bytes).unwrap();

    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    attach(visual, &chat, &[&path]);
    click(visual, "composer-image-0");
    let shown = visual.debug_bounds("lightbox-image").unwrap();
    assert!(shown.size.height > shown.size.width);
    draw(visual, (0.25, 0.25), (0.75, 0.5));
    click(visual, "annotation-apply");

    let files = attached(visual, &chat);
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].extension().unwrap(), "jpg");
    let image = image::open(&files[0]).unwrap().to_rgb8();
    assert_eq!(image.dimensions(), (200, 400));
    let red = |x, y| {
        let [r, g, b] = image.get_pixel(x, y).0;
        r > 150 && g < 130 && b < 200
    };
    // The top, bottom and right lines are where they were drawn.
    assert!(red(100, 100) && red(100, 200) && red(150, 150));
    assert!(!red(100, 150) && !red(100, 300));
    std::fs::remove_file(path).unwrap();
    std::fs::remove_file(&files[0]).unwrap();
}

#[gpui::test]
fn marks_that_would_not_fit_the_message_stay_in_the_preview(cx: &mut TestAppContext) {
    let (window, chat) = setup(cx);
    let image = temp("small.png");
    image::RgbaImage::from_pixel(120, 90, image::Rgba([30, 41, 59, 255]))
        .save(&image)
        .unwrap();
    let other = temp("other.bin");
    let room = 60 + std::fs::metadata(&image).unwrap().len();
    std::fs::File::create(&other)
        .unwrap()
        .set_len(natsu_core::composer::MAX_EMBED_BYTES - room)
        .unwrap();
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    attach(visual, &chat, &[&image, &other]);
    click(visual, "composer-image-0");
    draw(visual, (0.2, 0.2), (0.8, 0.8));
    note(visual, "annotation-badge-1", "Too much");
    click(visual, "annotation-apply");

    assert!(visual.debug_bounds("annotation-badge-1").is_some());
    assert!(visual.debug_bounds("annotation-error").is_some());
    assert_eq!(attached(visual, &chat), [image.clone(), other.clone()]);
    assert_eq!(draft(visual, &chat), "");
    std::fs::remove_file(image).unwrap();
    std::fs::remove_file(other).unwrap();
}

#[gpui::test]
fn leaving_the_preview_asks_before_discarding_marks(cx: &mut TestAppContext) {
    let (window, chat) = setup(cx);
    let path = temp("asks.png");
    image::RgbaImage::from_pixel(120, 90, image::Rgba([30, 41, 59, 255]))
        .save(&path)
        .unwrap();
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    attach(visual, &chat, &[&path]);
    click(visual, "composer-image-0");
    draw(visual, (0.1, 0.3), (0.5, 0.8));
    draw(visual, (0.6, 0.3), (0.9, 0.8));

    // Undo in a note is about its text; the shapes stay.
    note(visual, "annotation-badge-1", "ab");
    visual.simulate_keystrokes(&format!("{MODIFIER}-z"));
    settle(visual);
    assert!(visual.debug_bounds("annotation-badge-2").is_some());

    // Escape leaves the note, then asks. So does the close button.
    visual.simulate_keystrokes("escape");
    settle(visual);
    assert!(!visual.has_pending_prompt());
    visual.simulate_keystrokes("escape");
    assert!(visual.has_pending_prompt());
    visual.simulate_prompt_answer("Cancel");
    settle(visual);
    assert!(visual.debug_bounds("annotation-badge-2").is_some());

    // Outside a note, undo is about the shapes.
    visual.simulate_keystrokes(&format!("{MODIFIER}-z"));
    settle(visual);
    assert!(visual.debug_bounds("annotation-badge-1").is_some());
    assert!(visual.debug_bounds("annotation-badge-2").is_none());

    // The backdrop asks too, once annotating is over.
    click(visual, "toggle-annotate-mode");
    visual.simulate_click(point(px(4.), px(300.)), Default::default());
    assert!(visual.has_pending_prompt());
    visual.simulate_prompt_answer("Cancel");
    settle(visual);
    click(visual, "close-image-preview");
    assert!(visual.has_pending_prompt());
    visual.simulate_prompt_answer("Discard");
    settle(visual);
    assert!(visual.debug_bounds("image-lightbox").is_none());
    assert_eq!(attached(visual, &chat), std::slice::from_ref(&path));

    // Nothing drawn, nothing to ask.
    click(visual, "composer-image-0");
    visual.simulate_keystrokes("escape");
    settle(visual);
    assert!(visual.debug_bounds("image-lightbox").is_none());
    std::fs::remove_file(path).unwrap();
}

fn remove_first_image(visual: &mut VisualTestContext) {
    let chip = visual.debug_bounds("composer-image-0").unwrap();
    visual.simulate_click(
        point(chip.right() - px(4.), chip.top() + px(4.)),
        Default::default(),
    );
    settle(visual);
}

#[gpui::test]
fn numbers_are_unique_in_a_message_and_notes_leave_with_their_image(cx: &mut TestAppContext) {
    let (window, chat) = setup(cx);
    let (first, second) = (temp("first.png"), temp("second.png"));
    for path in [&first, &second] {
        image::RgbaImage::from_pixel(120, 90, image::Rgba([30, 41, 59, 255]))
            .save(path)
            .unwrap();
    }
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    attach(visual, &chat, &[&first, &second]);
    chat.update(visual, |chat, cx| {
        chat.input
            .update(cx, |input, cx| input.set_text("Please fix".into(), cx))
    });
    let mut annotate = |image, badge, text| {
        click(visual, image);
        draw(visual, (0.2, 0.3), (0.8, 0.8));
        note(visual, badge, text);
        click(visual, "annotation-apply");
        assert!(visual.debug_bounds("image-lightbox").is_none());
    };
    annotate("composer-image-0", "annotation-badge-1", "one");
    annotate("composer-image-1", "annotation-badge-2", "two");
    // The first image again: it already shows a 1.
    annotate("composer-image-0", "annotation-badge-3", "three");
    assert_eq!(
        draft(visual, &chat),
        "Please fix\n\n[1] one\n\n[2] two\n\n[3] three"
    );

    let files = attached(visual, &chat);
    assert_eq!(files.len(), 2);
    chat.update(visual, |chat, cx| {
        chat.input.update(cx, |input, cx| {
            input.replace_bytes(0..0, "前言\n[1] one\n", 0, cx);
            let end = input.content.len();
            input.replace_bytes(end..end, " edited", 7, cx);
        })
    });
    settle(visual);
    remove_first_image(visual);
    assert_eq!(
        draft(visual, &chat),
        "前言\n[1] one\nPlease fix\n\n[2] two\n\n[3] three edited"
    );
    remove_first_image(visual);
    assert_eq!(
        draft(visual, &chat),
        "前言\n[1] one\nPlease fix\n\n[3] three edited"
    );
    for path in files.iter().chain([&first, &second]) {
        std::fs::remove_file(path).unwrap();
    }
}

#[gpui::test]
fn shapes_move_and_resize_and_nothing_covers_the_image(cx: &mut TestAppContext) {
    let (window, chat) = setup(cx);
    let path = temp("wide.png");
    image::RgbaImage::from_pixel(1600, 1000, image::Rgba([30, 41, 59, 255]))
        .save(&path)
        .unwrap();
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    attach(visual, &chat, &[&path]);
    click(visual, "composer-image-0");
    for size in [
        gpui::size(px(1300.), px(800.)),
        gpui::size(px(720.), px(760.)),
    ] {
        visual.simulate_resize(size);
        settle(visual);
        let image = visual.debug_bounds("lightbox-image").unwrap();
        let cover = visual.debug_bounds("annotation-toolbar").unwrap();
        assert!(!cover.intersects(&image), "{cover:?} covers {image:?}");
    }

    draw(visual, (0.2, 0.2), (0.5, 0.5));
    let image = visual.debug_bounds("lightbox-image").unwrap();
    let near = |a: f32, b: f32| (a - b).abs() < 1.5;
    let badge = visual.debug_bounds("annotation-badge-1").unwrap().center();
    drag(visual, badge, badge + point(px(60.), px(40.)));
    let moved = visual.debug_bounds("annotation-badge-1").unwrap().center();
    assert!(near((moved.x - badge.x).as_f32(), 60.) && near((moved.y - badge.y).as_f32(), 40.));

    let corner = visual.debug_bounds("annotation-handle-2").unwrap().center();
    drag(visual, corner, corner + point(px(30.), px(20.)));
    let resized = visual.debug_bounds("annotation-handle-2").unwrap().center();
    assert!(near((resized.x - corner.x).as_f32(), 30.));
    // The corner across from it stays.
    let still = visual.debug_bounds("annotation-badge-1").unwrap().center();
    assert!(near((still.x - moved.x).as_f32(), 0.) && image.contains(&still));

    // Each drag is one step back.
    for expected in [moved, badge] {
        visual.simulate_keystrokes(&format!("{MODIFIER}-z"));
        settle(visual);
        let now = visual.debug_bounds("annotation-badge-1").unwrap().center();
        assert!(near((now.x - expected.x).as_f32(), 0.));
    }
    visual.simulate_keystrokes(&format!("{MODIFIER}-z"));
    settle(visual);
    assert!(visual.debug_bounds("annotation-badge-1").is_none());
    std::fs::remove_file(path).unwrap();
}

fn open_file(
    cx: &mut TestAppContext,
    window: gpui::WindowHandle<Shell>,
    path: &std::path::Path,
    file_tabs: &str,
) {
    window
        .update(cx, |shell, w, cx| {
            shell.workspace.preferences.file_tabs = file_tabs.into();
            let cwd = shell.workspace.project.clone();
            let path = path.to_string_lossy().into_owned();
            shell.open_review(crate::review::ReviewTab::File { cwd, path }, w, cx);
        })
        .unwrap();
    cx.run_until_parked();
}

/// Opens an image file beside its chat and in a tab of its own, annotates it
/// there and expects the result in the chat's composer, on screen.
#[gpui::test]
fn an_image_files_tab_annotates_for_its_chat_and_shows_it(cx: &mut TestAppContext) {
    let (window, chat) = setup(cx);
    let png = temp("shot.png");
    image::RgbaImage::from_pixel(240, 180, image::Rgba([30, 41, 59, 255]))
        .save(&png)
        .unwrap();
    let svg = temp("logo.svg");
    std::fs::write(&svg, br##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="240"><rect width="320" height="240" fill="#334155"/></svg>"##).unwrap();
    for (ix, (path, tabs)) in [(&png, "pane"), (&png, "workspace"), (&svg, "pane")]
        .into_iter()
        .enumerate()
    {
        open_file(cx, window, path, tabs);
        let visual = &mut VisualTestContext::from_window(window.into(), cx);
        settle(visual);
        if tabs == "workspace" {
            window
                .update(visual, |shell, _, cx| {
                    let pane = shell.workspace.active.unwrap();
                    assert!(shell.workspace.review_owners.contains_key(&pane));
                    assert!(shell.active_review(cx).unwrap().read(cx).state.chat_hidden);
                })
                .unwrap();
        }
        let original = std::fs::read(path).unwrap();
        click(visual, "annotate-image-file");
        assert!(visual.debug_bounds("annotation-toolbar").is_some());
        draw(visual, (0.3, 0.3), (0.7, 0.7));
        visual.simulate_input("Rounder");
        // The shortcut works from inside the note.
        visual.simulate_keystrokes(&format!("{MODIFIER}-enter"));
        settle(visual);
        assert!(visual.debug_bounds("image-lightbox").is_none());
        assert_eq!(attached(visual, &chat).len(), ix + 1);
        assert!(draft(visual, &chat).ends_with(&format!("[{}] Rounder", ix + 1)));
        // The file itself stays, and the chat is there to go on in.
        assert_eq!(std::fs::read(path).unwrap(), original);
        assert!(visual.debug_bounds("composer-image-0").is_some());
        window
            .update(visual, |_, w, cx| {
                assert!(chat.read(cx).input.focus_handle(cx).is_focused(w))
            })
            .unwrap();
    }
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    for path in attached(visual, &chat).iter().chain([&png, &svg]) {
        std::fs::remove_file(path).unwrap();
    }
}

#[gpui::test]
fn a_note_opens_with_its_region_and_closes_with_enter(cx: &mut TestAppContext) {
    let (window, chat) = setup(cx);
    let path = temp("notes.png");
    image::RgbaImage::from_pixel(1200, 900, image::Rgba([30, 41, 59, 255]))
        .save(&path)
        .unwrap();
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    attach(visual, &chat, &[&path]);
    click(visual, "composer-image-0");
    draw(visual, (0.1, 0.4), (0.3, 0.6));
    visual.simulate_input("First");
    visual.simulate_keystrokes("enter");
    settle(visual);
    // It reads on beside its region; the next shape needs no other click.
    assert!(visual.debug_bounds("annotation-note-1").is_some());
    assert!(visual.debug_bounds("annotation-delete").is_none());
    // Another Enter does nothing; it is not on the close button.
    visual.simulate_keystrokes("enter");
    settle(visual);
    assert!(!visual.has_pending_prompt());
    draw(visual, (0.5, 0.4), (0.9, 0.8));
    assert!(visual.debug_bounds("annotation-delete").is_some());
    // Nothing was typed: only the badge stays.
    visual.simulate_keystrokes("escape");
    settle(visual);
    assert!(visual.debug_bounds("annotation-note-2").is_none());
    assert!(visual.debug_bounds("annotation-badge-2").is_some());

    // A click inside a region opens its note, and draws nothing.
    let image = visual.debug_bounds("lightbox-image").unwrap();
    let inside = image.origin + point(image.size.width * 0.7, image.size.height * 0.6);
    visual.simulate_click(inside, Default::default());
    settle(visual);
    visual.simulate_input("Second");
    click(visual, "annotation-note-1");
    visual.simulate_input("!");
    click(visual, "annotation-apply");
    assert_eq!(draft(visual, &chat), "[1] First!\n[2] Second");

    // Beside the image, a click leaves while there is nothing to lose.
    let files = attached(visual, &chat);
    click(visual, "composer-image-0");
    visual.simulate_click(point(px(4.), px(300.)), Default::default());
    settle(visual);
    assert!(visual.debug_bounds("image-lightbox").is_none());
    for path in files.iter().chain([&path]) {
        std::fs::remove_file(path).unwrap();
    }
}

#[gpui::test]
fn document_preview_pdf_page_two_zoom_undo_cancel_and_attach(cx: &mut TestAppContext) {
    let (window, chat) = setup(cx);
    let path = temp("图表.PDF");
    let original = crate::pdf_preview::sample();
    std::fs::write(&path, &original).unwrap();
    open_file(cx, window, &path, "pane");
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    settle(visual);
    click(visual, "pdf-next");
    click(visual, "pdf-prev");
    click(visual, "pdf-next");
    click(visual, "annotate-image-file");
    click(visual, "annotation-tool-ellipse");
    draw(visual, (0.35, 0.35), (0.65, 0.65));
    click(visual, "annotation-undo");
    assert!(visual.debug_bounds("annotation-badge-1").is_none());
    draw(visual, (0.35, 0.35), (0.65, 0.65));
    click(visual, "close-image-preview");
    visual.simulate_prompt_answer("Discard");
    settle(visual);
    assert!(attached(visual, &chat).is_empty());
    assert!(draft(visual, &chat).is_empty());

    click(visual, "annotate-image-file");
    click(visual, "annotation-tool-ellipse");
    let before = visual.debug_bounds("lightbox-image").unwrap();
    visual.simulate_keystrokes(&format!("{MODIFIER}-="));
    settle(visual);
    assert!(visual.debug_bounds("lightbox-image").unwrap().size.width > before.size.width);
    draw(visual, (0.35, 0.35), (0.65, 0.65));
    visual.simulate_input("检查这里");
    click(visual, "annotation-apply");
    let files = attached(visual, &chat);
    assert_eq!(files.len(), 1);
    assert!(files[0].to_string_lossy().contains("pdf-page-2-"));
    assert!(draft(visual, &chat).ends_with("[1] 检查这里"));
    let img = image::open(&files[0]).unwrap().into_rgba8();
    assert_eq!(img.dimensions(), (900, 600));
    assert_eq!(img.get_pixel(450, 300).0, [0, 0, 255, 255]);
    // The rightmost point of the ellipse remains at 65% in page coordinates.
    assert!((581..590).any(|x| img.get_pixel(x, 300).0 != [0, 0, 255, 255]));
    assert_eq!(std::fs::read(&path).unwrap(), original);
    std::fs::remove_file(path).unwrap();
    std::fs::remove_file(&files[0]).unwrap();
}
