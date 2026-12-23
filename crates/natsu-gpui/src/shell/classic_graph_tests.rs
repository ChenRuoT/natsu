//! The commit graph under Classic's Changes, over real throwaway checkouts.
use super::*;
use crate::history::{GRAPH_DEFAULT, GRAPH_HEADER, GRAPH_MIN, History};
use gpui::{Modifiers, TestAppContext, VisualTestContext, WindowHandle, point, size};
use natsu_core::store::Store;
use std::path::PathBuf;

struct Repo(PathBuf);
impl Repo {
    fn new(name: &str, commits: &[&str]) -> Self {
        let root = std::env::temp_dir().join(format!(
            "natsu-classic-graph-{name}-{}",
            natsu_core::mono::new_id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let repo = Self(root);
        repo.git(&["init", "-q", "-b", "main"]);
        for subject in commits {
            repo.commit(subject);
        }
        repo
    }
    fn commit(&self, subject: &str) {
        self.git(&["commit", "-q", "--allow-empty", "-m", subject]);
    }
    fn git(&self, args: &[&str]) {
        let result = std::process::Command::new("git")
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(&self.0)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    fn cwd(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }
}
impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A shell on `repo` in Classic, with its Changes tab open.
fn changes_window<'a>(
    repo: &Repo,
    cx: &'a mut TestAppContext,
) -> (WindowHandle<Shell>, &'a mut VisualTestContext) {
    cx.update(|cx| {
        cx.set_reduce_motion(true);
        input::bind(cx);
        crate::history::bind(cx);
        bind_keys(cx);
    });
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let session = store.create("claude", &repo.cwd()).unwrap();
    let id = session.id;
    let mut state = Workspace {
        classic_layout: true,
        ..Default::default()
    };
    state.add_project(&repo.cwd());
    state.open(id);
    let saved = serde_json::to_string(&state).unwrap();
    let store = Arc::new(Mutex::new(store));
    let cwd = repo.cwd();
    let window = cx.update(|cx| {
        cx.open_window(Default::default(), |_, cx| {
            cx.new(|cx| Shell::new(store, vec![session], cwd, Some(saved), cx))
        })
        .unwrap()
    });
    let visual = VisualTestContext::from_window(window.into(), cx).into_mut();
    visual.simulate_resize(size(px(1500.), px(900.)));
    select(window, classic_sidebar::ClassicSidebarTab::Changes, visual);
    (window, visual)
}
fn select(
    window: WindowHandle<Shell>,
    tab: classic_sidebar::ClassicSidebarTab,
    cx: &mut VisualTestContext,
) {
    window
        .update(cx, |shell, window, cx| {
            shell.select_classic_sidebar_tab(tab, window, cx)
        })
        .unwrap();
    cx.run_until_parked();
}
fn click(selector: &'static str, cx: &mut VisualTestContext) {
    let bounds = cx.debug_bounds(selector).expect(selector);
    cx.simulate_click(bounds.center(), Modifiers::default());
    cx.run_until_parked();
}
/// A whole key press: buttons act on the release.
fn press(key: &str, cx: &mut VisualTestContext) {
    let keystroke = gpui::Keystroke::parse(key).unwrap();
    let down = gpui::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    };
    cx.update(|window, cx| {
        window.dispatch_event(gpui::PlatformInput::KeyDown(down), cx);
        let up = gpui::KeyUpEvent { keystroke };
        window.dispatch_event(gpui::PlatformInput::KeyUp(up), cx);
    });
    cx.run_until_parked();
}
fn history(window: WindowHandle<Shell>, cx: &mut VisualTestContext) -> Entity<History> {
    window
        .update(cx, |shell, _, cx| {
            let panel = shell.right_panel.as_ref().unwrap();
            panel.read(cx).history.clone()
        })
        .unwrap()
}
fn subjects(window: WindowHandle<Shell>, cx: &mut VisualTestContext) -> Vec<String> {
    let history = history(window, cx);
    cx.read(|cx| history.read(cx).shown_subjects())
}
fn requests(window: WindowHandle<Shell>, cx: &mut VisualTestContext) -> u64 {
    let history = history(window, cx);
    cx.read(|cx| history.read(cx).requests())
}
fn restored(window: WindowHandle<Shell>, cx: &mut VisualTestContext) -> Workspace {
    window
        .update(cx, |shell, _, _| {
            let saved = shell.latest_state.lock().unwrap().clone();
            Workspace::restore(Some(&saved), &[], "/work/natsu")
        })
        .unwrap()
}

#[gpui::test]
fn only_classic_changes_carries_the_graph(cx: &mut TestAppContext) {
    let repo = Repo::new("layouts", &["first", "second"]);
    let (window, cx) = changes_window(&repo, cx);
    let changes = cx.debug_bounds("changes-header").unwrap();
    let graph = cx.debug_bounds("graph-header").unwrap();
    assert!(graph.top() > changes.bottom());
    assert_eq!(subjects(window, cx), ["second", "first"]);
    let row = cx.debug_bounds("history-row-0").unwrap();
    assert_eq!(row.size.height, px(22.), "compact rows");
    assert!(cx.debug_bounds("history-toolbar").is_none());

    for tab in [
        classic_sidebar::ClassicSidebarTab::Files,
        classic_sidebar::ClassicSidebarTab::Sessions,
    ] {
        select(window, tab, cx);
        assert!(cx.debug_bounds("graph-header").is_none());
    }
    select(window, classic_sidebar::ClassicSidebarTab::Changes, cx);

    // Focused keeps History in its own tab, and Changes without a graph.
    for (tab, toolbar) in [
        (crate::right_panel::RightTab::Changes, false),
        (crate::right_panel::RightTab::Graph, true),
    ] {
        window
            .update(cx, |shell, window, cx| {
                if shell.workspace.classic_layout {
                    shell.toggle_layout(cx);
                    shell.set_right_panel_open(true, window, cx);
                }
                let panel = shell.right_panel.clone().unwrap();
                panel.update(cx, |panel, cx| panel.select(tab, cx));
            })
            .unwrap();
        cx.run_until_parked();
        assert!(cx.debug_bounds("graph-header").is_none());
        assert_eq!(cx.debug_bounds("changes-header").is_some(), !toolbar);
        assert_eq!(cx.debug_bounds("history-toolbar").is_some(), toolbar);
    }
    let row = cx.debug_bounds("history-row-0").unwrap();
    assert_eq!(row.size.height, px(44.), "the History tab keeps its rows");

    window
        .update(cx, |shell, _, cx| shell.toggle_layout(cx))
        .unwrap();
    cx.run_until_parked();
    assert!(cx.debug_bounds("graph-header").is_some());
    let row = cx.debug_bounds("history-row-0").unwrap();
    assert_eq!(row.size.height, px(22.));
}

#[gpui::test]
fn folding_the_graph_is_saved_and_stops_its_reads(cx: &mut TestAppContext) {
    let repo = Repo::new("fold", &["first"]);
    let (window, cx) = changes_window(&repo, cx);
    assert!(restored(window, cx).classic_graph_open);
    click("graph-toggle", cx);
    assert!(!restored(window, cx).classic_graph_open);
    let graph = cx.debug_bounds("classic-graph").unwrap();
    assert_eq!(graph.size.height, px(GRAPH_HEADER + 1.));
    assert!(cx.debug_bounds("history-row-0").is_none());
    assert!(cx.debug_bounds("classic-graph-sash").is_none());

    let before = requests(window, cx);
    repo.commit("while folded");
    window
        .update(cx, |shell, _, cx| {
            shell.git.update(cx, |git, cx| git.changed(cx));
            shell.resume_git(cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(requests(window, cx), before, "a folded graph reads nothing");

    // The header keeps focus from the click; the keyboard opens it again.
    press("enter", cx);
    cx.run_until_parked();
    assert!(restored(window, cx).classic_graph_open);
    assert_eq!(subjects(window, cx), ["while folded", "first"]);
    press("space", cx);
    cx.run_until_parked();
    assert!(!restored(window, cx).classic_graph_open);
}

#[gpui::test]
fn dragging_the_graph_leaves_changes_its_room(cx: &mut TestAppContext) {
    let repo = Repo::new("resize", &["first"]);
    let (window, cx) = changes_window(&repo, cx);
    let height = |cx: &mut VisualTestContext| {
        let bounds = cx.debug_bounds("classic-graph").unwrap();
        bounds.size.height.as_f32()
    };
    assert_eq!(height(cx), GRAPH_DEFAULT);
    let drag = |by: f32, cx: &mut VisualTestContext| {
        let from = cx.debug_bounds("classic-graph-sash").unwrap().center();
        // The pointer stays inside the window.
        let to = point(from.x, (from.y - px(by)).clamp(px(1.), px(899.)));
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
    };
    drag(60., cx);
    assert_eq!(height(cx), GRAPH_DEFAULT + 60.);
    assert_eq!(
        restored(window, cx).classic_graph_height,
        GRAPH_DEFAULT + 60.
    );
    drag(-600., cx);
    assert_eq!(height(cx), GRAPH_MIN);
    drag(5000., cx);
    let reserved = window
        .update(cx, |shell, _, cx| {
            let panel = shell.right_panel.as_ref().unwrap().read(cx);
            panel.changes.read(cx).reserved_height()
        })
        .unwrap();
    let changes = cx.debug_bounds("changes-header").unwrap();
    let graph = cx.debug_bounds("classic-graph").unwrap();
    assert!((graph.top() - changes.top()).as_f32() >= reserved - 1.);

    // A short window squeezes the graph, never the commit box and files.
    let saved = restored(window, cx).classic_graph_height;
    cx.simulate_resize(size(px(1500.), px(420.)));
    cx.run_until_parked();
    let changes = cx.debug_bounds("changes-header").unwrap();
    let graph = cx.debug_bounds("classic-graph").unwrap();
    assert!((graph.top() - changes.top()).as_f32() >= reserved - 1.);
    assert!(graph.size.height.as_f32() < saved);
    assert!(graph.bottom() <= px(420.));
    assert_eq!(restored(window, cx).classic_graph_height, saved);
    cx.simulate_resize(size(px(1500.), px(900.)));
    cx.run_until_parked();
    assert_eq!(height(cx), saved);
}

#[gpui::test]
fn a_graph_commit_opens_its_diff_in_the_main_area(cx: &mut TestAppContext) {
    let repo = Repo::new("open", &["first", "second"]);
    let (window, cx) = changes_window(&repo, cx);
    click("history-row-1", cx);
    window
        .update(cx, |shell, _, cx| {
            assert!(shell.workspace.classic_layout);
            let review = shell.active_review(cx).expect("a review pane opened");
            let state = &review.read(cx).state;
            assert!(state.tabs.iter().any(|tab| matches!(
                tab,
                crate::review::ReviewTab::Commit { cwd, subject, .. }
                    if *cwd == repo.cwd() && subject == "first"
            )));
        })
        .unwrap();
    assert!(cx.debug_bounds("graph-header").is_some());
}

#[gpui::test]
fn the_open_graph_follows_commits_projects_and_search(cx: &mut TestAppContext) {
    let repo = Repo::new("a", &["alpha one", "alpha two"]);
    let other = Repo::new("b", &["beta"]);
    let empty = Repo::new("empty", &[]);
    let plain = Repo::new("plain", &[]);
    std::fs::remove_dir_all(plain.0.join(".git")).unwrap();
    let (window, cx) = changes_window(&repo, cx);
    repo.commit("alpha three");
    window
        .update(cx, |shell, _, cx| {
            shell.git.update(cx, |git, cx| git.changed(cx))
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        subjects(window, cx),
        ["alpha three", "alpha two", "alpha one"]
    );

    click("history-search", cx);
    cx.simulate_input("TWO");
    cx.run_until_parked();
    assert_eq!(subjects(window, cx), ["alpha two"]);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(subjects(window, cx).len(), 3);

    click("history-search", cx);
    cx.simulate_input("alpha");
    for (repo, expected) in [
        (&other, vec!["beta"]),
        (&empty, vec![]),
        (&plain, vec![]),
        (&repo, vec!["alpha three", "alpha two", "alpha one"]),
    ] {
        window
            .update(cx, |shell, _, cx| {
                shell
                    .git
                    .update(cx, |git, cx| git.set_project(repo.cwd(), cx))
            })
            .unwrap();
        cx.run_until_parked();
        assert_eq!(
            subjects(window, cx),
            expected,
            "switching checkouts drops the search and reads the new one"
        );
        assert!(cx.debug_bounds("graph-header").is_some());
    }
}

#[gpui::test]
fn a_failed_read_says_so_and_keeps_the_last_commits(cx: &mut TestAppContext) {
    let repo = Repo::new("broken", &["first", "second"]);
    let (window, cx) = changes_window(&repo, cx);
    let refresh = |cx: &mut VisualTestContext| {
        window
            .update(cx, |shell, _, cx| {
                shell.git.update(cx, |git, cx| git.changed(cx))
            })
            .unwrap();
        cx.run_until_parked();
    };
    assert!(cx.debug_bounds("history-error").is_none());
    let reference = repo.0.join(".git/refs/heads/main");
    let head = std::fs::read(&reference).unwrap();
    std::fs::write(&reference, "broken\n").unwrap();
    refresh(cx);
    assert!(cx.debug_bounds("history-error").is_some());
    assert_eq!(subjects(window, cx), ["second", "first"]);

    std::fs::write(&reference, head).unwrap();
    refresh(cx);
    assert!(cx.debug_bounds("history-error").is_none());
    assert_eq!(subjects(window, cx), ["second", "first"]);
}
