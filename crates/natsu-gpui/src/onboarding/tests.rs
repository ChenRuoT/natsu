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
