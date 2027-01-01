use super::*;
use gpui::{TestAppContext, VisualTestContext};
use natsu_core::store::Store;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Mutex;

struct Fixture {
    view: Entity<Onboarding>,
    events: Rc<RefCell<Vec<OnboardingEvent>>>,
}

fn open(cx: &mut TestAppContext) -> (Fixture, &mut VisualTestContext) {
    cx.update(|cx| cx.set_global(Preferences::default()));
    let store = Arc::new(Mutex::new(
        Store::open_natsu(Path::new(":memory:")).unwrap(),
    ));
    let (view, cx) = cx.add_window_view(|_, cx| {
        Onboarding::new(store, Preferences::default(), cx)
            .with_sources(vec![Kind::Codex, Kind::Claude], HistoryHomes::default())
    });
    let events = Rc::new(RefCell::new(Vec::new()));
    let sink = events.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &OnboardingEvent, _| {
            sink.borrow_mut().push(match event {
                OnboardingEvent::Preferences(prefs) => OnboardingEvent::Preferences(prefs.clone()),
                OnboardingEvent::AddProject => OnboardingEvent::AddProject,
                OnboardingEvent::Done(paths) => OnboardingEvent::Done(paths.clone()),
            })
        })
        .detach();
    });
    cx.run_until_parked();
    (Fixture { view, events }, cx)
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let at = cx.debug_bounds(selector).unwrap().center();
    cx.simulate_click(at, gpui::Modifiers::default());
}

#[gpui::test]
fn the_three_steps_scan_agents_then_projects_and_save_agent_choices(cx: &mut TestAppContext) {
    let (fixture, cx) = open(cx);
    let view = fixture.view.clone();
    assert!(cx.debug_bounds("first-launch-panel").is_some());
    assert!(cx.debug_bounds("first-launch-font-serif").is_some());

    view.update(cx, |view, cx| view.continue_setup(cx));
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert_eq!(view.step, Step::Agents);
        assert_eq!(view.agent_state, Scan::Done);
        assert_eq!(view.agents, vec![Kind::Codex, Kind::Claude]);
    });
    // Unchecking an agent hides it from the picker when the step is left.
    click(cx, "first-launch-agent-claude");
    view.update(cx, |view, cx| view.continue_setup(cx));
    cx.run_until_parked();
    let hidden = fixture
        .events
        .borrow()
        .iter()
        .rev()
        .find_map(|event| match event {
            OnboardingEvent::Preferences(prefs) => Some(prefs.hidden_providers.clone()),
            _ => None,
        });
    assert_eq!(hidden, Some(vec!["claude".to_owned()]));
    view.read_with(cx, |view, _| {
        assert_eq!(view.step, Step::Projects);
        assert_eq!(view.project_state, Scan::Done);
        assert!(view.projects().is_empty());
    });
    assert!(cx.debug_bounds("first-launch-no-projects").is_some());

    // Nothing chosen: Open Natsu finishes with no folders.
    view.update(cx, |view, cx| view.continue_setup(cx));
    cx.run_until_parked();
    assert!(matches!(
        fixture.events.borrow().last(),
        Some(OnboardingEvent::Done(paths)) if paths.is_empty()
    ));
}

#[gpui::test]
fn appearance_choices_apply_as_they_are_made(cx: &mut TestAppContext) {
    let (fixture, cx) = open(cx);
    click(cx, "first-launch-font-serif");
    click(cx, "first-launch-scale-up");
    click(cx, "first-launch-accent-1");
    cx.run_until_parked();
    let events = fixture.events.borrow();
    let Some(OnboardingEvent::Preferences(prefs)) = events.last() else {
        panic!("no preference change");
    };
    assert_eq!(prefs.ui_font, "serif");
    assert_eq!(prefs.ui_scale, 110);
    assert_eq!(prefs.accent_color.as_deref(), Some("#4da3f5"));
}

#[gpui::test]
fn chosen_folders_are_capped_and_imported_on_finish(cx: &mut TestAppContext) {
    let (fixture, cx) = open(cx);
    let view = fixture.view.clone();
    view.update(cx, |view, cx| {
        view.step = Step::Projects;
        view.project_state = Scan::Done;
        view.add_folders((0..25).map(|ix| format!("/work/project-{ix}")).collect());
        assert_eq!(view.chosen.len(), MAX_PROJECTS);
        assert_eq!(view.projects().len(), 25);
        view.toggle_project("/work/project-0", cx);
        assert_eq!(view.chosen.len(), MAX_PROJECTS - 1);
        view.toggle_project("/work/project-24", cx);
        assert!(view.chosen.contains(&"/work/project-24".to_owned()));
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("first-launch-project-limit").is_some());
    // The in-memory test database cannot be shared with the import, which
    // reports it; the folders can still be opened.
    view.update(cx, |view, cx| view.continue_setup(cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("first-launch-import-error").is_some());
    view.update(cx, |view, cx| view.continue_setup(cx));
    cx.run_until_parked();
    assert!(matches!(
        fixture.events.borrow().last(),
        Some(OnboardingEvent::Done(paths)) if paths.len() == MAX_PROJECTS
    ));
}

#[gpui::test]
fn the_garden_pauses_and_rests_under_reduced_motion(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(false));
    let (fixture, cx) = open(cx);
    // Drawing the window paints the garden.
    assert!(cx.debug_bounds("first-launch-motion-toggle").is_some());
    let bounds = cx.debug_bounds("first-launch-garden");
    let garden = fixture.view.read_with(cx, |view, _| view.garden().clone());
    garden.read_with(cx, |garden, _| {
        assert!(!garden.paused());
        assert!(
            garden.lattice().is_some(),
            "the garden painted a lattice in {bounds:?}"
        );
    });
    cx.update(|_, cx| assert!(crate::pulse::running(cx)));
    click(cx, "first-launch-motion-toggle");
    cx.run_until_parked();
    garden.read_with(cx, |garden, _| assert!(garden.paused()));
}

#[gpui::test]
fn oversized_history_reports_reason_lists_file_and_hides_retry(cx: &mut TestAppContext) {
    let dir = std::env::temp_dir().join(format!("natsu-onboarding-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let project_dir = dir.join("project");
    let codex_dir = dir.join("codex/sessions/2026/12/01");
    std::fs::create_dir_all(&project_dir).unwrap();
    std::fs::create_dir_all(&codex_dir).unwrap();
    let project = natsu_core::onboarding::local_project(&project_dir.to_string_lossy()).unwrap();
    let oversized = codex_dir.join("rollout-huge.jsonl");
    let meta = serde_json::json!({"type":"session_meta", "payload":{"cwd":project, "id":"huge"}});
    std::fs::write(&oversized, format!("{meta}\n")).unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&oversized)
        .unwrap()
        .set_len(16 * 1024 * 1024 + 1)
        .unwrap();

    let database = dir.join("natsu.db");
    let store = Arc::new(Mutex::new(Store::open_natsu(&database).unwrap()));
    let homes = HistoryHomes(vec![(
        natsu_core::onboarding::Provider::Codex,
        dir.join("codex"),
    )]);
    cx.update(|cx| cx.set_global(Preferences::default()));
    let (view, cx) = cx.add_window_view(|_, cx| {
        Onboarding::new(store, Preferences::default(), cx).with_sources(vec![Kind::Codex], homes)
    });
    view.update(cx, |view, cx| {
        view.step = Step::Projects;
        view.project_state = Scan::Done;
        view.add_folders(vec![project]);
        view.continue_setup(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        let report = view.import_result.as_ref().unwrap();
        assert_eq!(report.too_large, 1);
        assert_eq!(report.not_reached, 0);
        assert!(!view.can_retry_import());
        assert_eq!(view.primary_label(), tr("Continue"));
    });
    assert!(cx.debug_bounds("first-launch-import-summary").is_some());
    assert!(cx.debug_bounds("first-launch-retry").is_none());
    assert!(cx.debug_bounds("first-launch-import-files").is_none());
    click(cx, "first-launch-import-files-toggle");
    cx.run_until_parked();
    assert!(cx.debug_bounds("first-launch-import-files").is_some());
    assert!(cx.debug_bounds("first-launch-import-file-1-0").is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn import_file_display_keeps_filename_and_middle_truncates_long_paths() {
    let win_long = r"C:\Users\20554\.gemini\antigravity-cli\brain\29df5a0c-58cf-4335-96c6-f3333131303b\scratch\cua-codex\sessions\2026\12\01\rollout-2026-12-01T12-34-56-abcdef.jsonl";
    let display = format_import_file_str(win_long, 64);
    assert_eq!(display.name, "rollout-2026-12-01T12-34-56-abcdef.jsonl");
    assert_eq!(display.full, win_long);
    let parent = display.parent.expect("parent present");
    assert!(parent.contains('…'), "expected ellipsis in {parent}");
    assert!(parent.starts_with(r"C:\Users\20554\"), "got {parent}");
    assert!(parent.ends_with(r"sessions\2026\12\01"), "got {parent}");
    assert!(parent.chars().count() <= 64);

    let posix_long = "/home/developer/workspaces/very/deeply/nested/project/history/codex/sessions/2026/12/01/rollout-2026-12-01T12-34-56-abcdef.jsonl";
    let display = format_import_file_str(posix_long, 48);
    assert_eq!(display.name, "rollout-2026-12-01T12-34-56-abcdef.jsonl");
    assert_eq!(display.full, posix_long);
    let parent = display.parent.expect("parent present");
    assert!(parent.contains('…'), "expected ellipsis in {parent}");
    assert!(parent.starts_with("/home/developer/"), "got {parent}");
    assert!(parent.ends_with("/2026/12/01"), "got {parent}");
    assert!(parent.chars().count() <= 48);
}

#[test]
fn import_file_display_handles_short_root_and_bare_paths() {
    let short_win = r"C:\proj\rollout-1.jsonl";
    let display = format_import_file_str(short_win, 64);
    assert_eq!(display.name, "rollout-1.jsonl");
    assert_eq!(display.parent.as_deref(), Some(r"C:\proj"));
    assert_eq!(display.full, short_win);

    let short_posix = "/tmp/rollout-1.jsonl";
    let display = format_import_file_str(short_posix, 64);
    assert_eq!(display.name, "rollout-1.jsonl");
    assert_eq!(display.parent.as_deref(), Some("/tmp"));
    assert_eq!(display.full, short_posix);

    let posix_root_file = "/rollout-1.jsonl";
    let display = format_import_file_str(posix_root_file, 64);
    assert_eq!(display.name, "rollout-1.jsonl");
    assert_eq!(display.parent.as_deref(), Some("/"));

    let win_root_file = r"C:\rollout-1.jsonl";
    let display = format_import_file_str(win_root_file, 64);
    assert_eq!(display.name, "rollout-1.jsonl");
    assert_eq!(display.parent.as_deref(), Some(r"C:\"));

    let bare = "rollout-1.jsonl";
    let display = format_import_file_str(bare, 64);
    assert_eq!(display.name, "rollout-1.jsonl");
    assert_eq!(display.parent, None);

    let trailing_sep = "/a/b/c/";
    let display = format_import_file_str(trailing_sep, 64);
    assert_eq!(display.name, "c");
    assert_eq!(display.parent.as_deref(), Some("/a/b"));

    assert_eq!(format_import_file_str("/", 64).parent, None);
    assert_eq!(format_import_file_str(r"C:\", 64).parent, None);
}

#[test]
fn import_file_display_and_truncation_are_utf8_safe() {
    let utf8_path =
        r"C:\Users\张三\文档\工作项目\超长中文目录名称\会话记录\2026\12\01\会话-测试记录.jsonl";
    for limit in [0, 1, 2, 3, 15, 20, 31, 64] {
        let display = format_import_file_str(utf8_path, limit);
        assert_eq!(display.name, "会话-测试记录.jsonl");
        assert_eq!(display.full, utf8_path);
        let parent = display.parent.expect("parent present");
        assert!(
            parent.chars().count() <= limit,
            "limit={limit}, parent={parent}"
        );
    }

    let sample = "你好世界🎉测试路径";
    let total = sample.chars().count();
    for limit in 0..=total + 2 {
        let truncated = middle_truncate_chars(sample, limit);
        assert!(
            truncated.chars().count() <= limit,
            "limit={limit}, truncated={truncated}"
        );
        if limit >= total {
            assert_eq!(truncated, sample);
        } else if limit == 0 {
            assert_eq!(truncated, "");
        } else if limit == 1 {
            assert_eq!(truncated, "…");
        } else {
            assert!(
                truncated.contains('…'),
                "limit={limit}, truncated={truncated}"
            );
        }
    }

    // `format_import_file_path` wraps `Path` cleanly.
    let from_path = format_import_file_path(Path::new(utf8_path));
    assert_eq!(from_path.name, "会话-测试记录.jsonl");
    assert_eq!(from_path.full, utf8_path);
}

#[gpui::test]
fn the_agents_step_shows_who_is_signed_in_and_how_to_install_the_rest(cx: &mut TestAppContext) {
    let (fixture, cx) = open(cx);
    fixture.view.update(cx, |view, cx| view.continue_setup(cx));
    cx.run_until_parked();
    // Codex names its account. Claude does not here, which proves nothing, so
    // it keeps its sign-in button instead of being called signed out.
    assert!(
        cx.debug_bounds("first-launch-signed-in-codex").is_some(),
        "a known account is shown"
    );
    assert!(cx.debug_bounds("first-launch-signed-in-claude").is_none());
    assert!(cx.debug_bounds("first-launch-missing-codex").is_none());
    assert!(cx.debug_bounds("first-launch-missing-pi").is_some());
    // Replaced by Grok Build, so nobody is told to install it.
    assert!(cx.debug_bounds("first-launch-missing-cursor").is_none());
}
