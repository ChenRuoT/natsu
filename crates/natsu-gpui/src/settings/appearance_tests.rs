//! The Appearance page as a user meets it: by its names, a pointer and keys.
use super::*;
use gpui::{
    Bounds, TestAppContext, VisualTestContext, WindowBounds, WindowHandle, WindowOptions, point,
    size,
};

/// Tall enough for the whole page, so everything on it can be clicked.
fn page(cx: &mut TestAppContext) -> WindowHandle<SettingsView> {
    let window = cx.update(|cx| {
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(1000.), px(3200.)));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };
        cx.open_window(options, |_, cx| {
            cx.new(|cx| {
                let context = SettingsContext::default();
                let mut view =
                    SettingsView::new(Section::Appearance, Preferences::default(), context, cx);
                view.discovery_task = None;
                view.discovery_loading = false;
                // Whatever the computer running this has.
                view.faces = Some(
                    ["", "MiSans", "Noto Serif SC"]
                        .map(|name| natsu_ui::Face::named(name).unwrap_or_default())
                        .into(),
                );
                view
            })
        })
        .unwrap()
    });
    cx.refresh().unwrap();
    cx.run_until_parked();
    window
}
fn click(name: &'static str, cx: &mut VisualTestContext) {
    let at = cx.debug_bounds(name).unwrap_or_else(|| panic!("no {name}"));
    cx.simulate_click(at.center(), Default::default());
    cx.run_until_parked();
}
fn prefs(window: WindowHandle<SettingsView>, cx: &mut VisualTestContext) -> Preferences {
    window.update(cx, |view, _, _| view.prefs.clone()).unwrap()
}

#[gpui::test]
fn every_appearance_result_of_the_search_has_its_row(cx: &mut TestAppContext) {
    let window = page(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    // Neither has had a row here for a while, or has one on this system.
    let gone = ["collapsed-project-rail", "wayland-window-decorations"];
    for (id, section, ..) in model::INDEX {
        if *section == Section::Appearance && !gone.contains(id) {
            let row: &'static str = Box::leak(format!("settings-row-{id}").into());
            assert!(cx.debug_bounds(row).is_some(), "{id}");
        }
    }
}

#[gpui::test]
fn a_palette_tile_sets_its_whole_palette(cx: &mut TestAppContext) {
    let window = page(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    click("Moss", cx);
    let mut expected = Preferences::default();
    expected.apply_workspace_theme("moss".into());
    let now = prefs(window, cx);
    assert_eq!(now.workspace_theme, "moss");
    for kind in [
        SliderKind::Hue,
        SliderKind::Saturation,
        SliderKind::DarkLightness,
    ] {
        assert_eq!(kind.get(&now), kind.get(&expected), "{}", kind.id());
    }
}

#[gpui::test]
fn a_typeface_is_saved_by_name(cx: &mut TestAppContext) {
    let window = page(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    for face in ["MiSans", "Noto Serif SC"] {
        click(face, cx);
        let now = prefs(window, cx);
        assert_eq!((now.ui_font.as_str(), now.ui_font()), (face, face));
    }
}

#[gpui::test]
fn an_accent_code_counts_once_it_is_whole(cx: &mut TestAppContext) {
    let window = page(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    click("Custom accent color", cx);
    cx.simulate_input("#1a2B3");
    cx.run_until_parked();
    let draft = |view: &mut SettingsView| view.accent_draft.clone();
    assert_eq!(prefs(window, cx).accent_color, None, "not a color yet");
    assert_eq!(
        window.update(cx, |v, _, _| draft(v)).unwrap().as_deref(),
        Some("#1a2B3")
    );
    cx.simulate_input("c");
    cx.run_until_parked();
    assert_eq!(prefs(window, cx).accent_color.as_deref(), Some("#1a2b3c"));
    assert_eq!(window.update(cx, |v, _, _| draft(v)).unwrap(), None);
    click("Violet", cx);
    assert_eq!(prefs(window, cx).accent_color.as_deref(), Some("#8b5cf6"));
}

#[gpui::test]
fn a_level_moves_by_the_pointer_and_by_keys(cx: &mut TestAppContext) {
    let window = page(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    click("Hue", cx);
    let middle = SliderKind::Hue.get(&prefs(window, cx));
    assert!((170..=190).contains(&middle), "{middle}");
    cx.simulate_keystrokes("right");
    cx.run_until_parked();
    assert_eq!(SliderKind::Hue.get(&prefs(window, cx)), middle + 5);
    click("Saturation", cx);
    let middle = SliderKind::Saturation.get(&prefs(window, cx));
    cx.simulate_keystrokes("left left");
    cx.run_until_parked();
    assert_eq!(SliderKind::Saturation.get(&prefs(window, cx)), middle - 2);
}

#[gpui::test]
fn the_sample_stays_in_sight_of_what_it_shows(cx: &mut TestAppContext) {
    let window = page(cx);
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    let scroll = |y: f32, cx: &mut VisualTestContext| {
        window
            .update(cx, |view, _, cx| {
                view.scroll.set_offset(point(px(0.), px(-y)));
                cx.notify()
            })
            .unwrap();
        cx.run_until_parked();
        let view = window.update(cx, |v, _, _| v.scroll.bounds()).unwrap();
        cx.debug_bounds("appearance-preview").unwrap().top() - view.top()
    };
    cx.simulate_resize(size(px(1000.), px(800.)));
    cx.run_until_parked();
    let rest = scroll(0., cx);
    assert!(rest > px(100.), "at its own place: {rest:?}");
    assert_eq!(scroll(600., cx), px(0.), "held at the top");
    // What passes below it cannot be clicked through it.
    let at = cx.debug_bounds("appearance-preview").unwrap();
    let under = cx.debug_bounds("Blue").unwrap();
    let covered = scroll(600. + (under.center().y - at.center().y).as_f32(), cx);
    assert_eq!(covered, px(0.));
    click("Blue", cx);
    assert_eq!(prefs(window, cx).accent_color, None);
    assert!(scroll(1500., cx) < px(-100.), "gone with its settings");
    // In a low window it takes too much room.
    cx.simulate_resize(size(px(1000.), px(480.)));
    cx.run_until_parked();
    assert!(scroll(600., cx) < px(0.));
}

/// The desktop shows through a card as much as its own setting says, whatever
/// the window under it is set to.
#[test]
fn a_card_does_not_count_the_window_twice() {
    let mut p = Preferences {
        theme: "dark".into(),
        ..Default::default()
    };
    if !glass_available() {
        return;
    }
    for sidebar_opacity in [15, 30, 60, 85] {
        for card_opacity in [15, 50, 70, 100] {
            (p.sidebar_opacity, p.card_opacity) = (sidebar_opacity, card_opacity);
            configure(&p, false);
            let open = (1. - shell_fill().a) * (1. - crate::ui::card_veil(&p).alpha());
            let hidden = card_opacity.max(sidebar_opacity) as f32 / 100.;
            assert!(
                (1. - open - hidden).abs() < 1e-4,
                "{sidebar_opacity} {card_opacity}"
            );
        }
    }
    configure(&Preferences::default(), false);
}
