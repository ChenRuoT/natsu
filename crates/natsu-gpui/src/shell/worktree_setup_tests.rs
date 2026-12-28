//! What a repository asks for in new worktrees, from the dialogs to the disk.
use super::*;
use crate::input;
use gpui::{TestAppContext, VisualTestContext, WindowHandle};
use natsu_core::{store::Store, worktree_hooks};
use std::path::PathBuf;

struct Fixture {
    root: PathBuf,
    project: String,
    window: WindowHandle<Shell>,
    session: i64,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn git(cwd: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A repository that copies `.env` and has `config`, open in a window with
/// Settings > Worktrees.
fn fixture(config: &str, cx: &mut TestAppContext) -> Fixture {
    // The checkouts are real, so the app watches them on a thread of its own.
    cx.executor().allow_parking();
    cx.update(|cx| {
        input::bind(cx);
        crate::popover::bind(cx);
        crate::shell::bind_keys(cx);
    });
    let root = std::env::temp_dir().join(format!("worktree-setup-{}", natsu_core::mono::new_id()));
    let project = root.join("project");
    std::fs::create_dir_all(project.join(".natsu")).unwrap();
    std::fs::write(project.join(".gitignore"), ".env\n").unwrap();
    std::fs::write(project.join(".worktreeinclude"), ".env\n").unwrap();
    std::fs::write(project.join(".natsu/worktree.json"), config).unwrap();
    git(&project, &["init", "-q"]);
    git(&project, &["add", "."]);
    git(&project, &["commit", "-qm", "Fixture"]);
    std::fs::write(project.join(".env"), "KEY=synthetic\n").unwrap();
    let project = project.to_string_lossy().into_owned();
    let store = Store::open(Path::new(":memory:")).unwrap();
    let summary = store.create("codex", &project).unwrap();
    let session = summary.id;
    let mut state = Workspace::default();
    state.add_project(&project);
    state.open(session);
    let saved = serde_json::to_string(&state).unwrap();
    let store = Arc::new(Mutex::new(store));
    let window = cx.update(|cx| {
        cx.open_window(Default::default(), |_, cx| {
            cx.new(|cx| {
                let mut shell = Shell::new(store, vec![summary], project.clone(), Some(saved), cx);
                shell.ensure_session(session, cx);
                shell
            })
        })
        .unwrap()
    });
    cx.run_until_parked();
    let fixture = Fixture {
        root,
        project,
        window,
        session,
    };
    fixture.open_worktrees(cx);
    fixture
}

impl Fixture {
    fn open_worktrees(&self, cx: &mut TestAppContext) {
        self.window
            .update(cx, |shell, window, cx| {
                shell.open_settings(Section::Worktrees, window, cx);
                let view = shell.settings.clone().unwrap();
                view.update(cx, |view, cx| view.test_show_worktrees(&self.project, cx));
            })
            .unwrap();
        cx.run_until_parked();
    }
    fn view<R>(
        &self,
        cx: &mut TestAppContext,
        run: impl FnOnce(&mut SettingsView, &mut Window, &mut Context<SettingsView>) -> R,
    ) -> R {
        let result = self
            .window
            .update(cx, |shell, window, cx| {
                let view = shell.settings.clone().expect("Settings is open");
                view.update(cx, |view, cx| run(view, window, cx))
            })
            .unwrap();
        cx.run_until_parked();
        result
    }
    fn name_new_worktree(&self, branch: &str, cx: &mut TestAppContext) {
        self.view(cx, |view, window, cx| {
            view.test_new_worktree(branch, window, cx)
        });
    }
    fn worktree(&self, branch: &str, cx: &mut TestAppContext) -> PathBuf {
        self.view(cx, |view, _, _| view.test_worktree(branch))
    }
}

fn click(window: WindowHandle<Shell>, selector: &'static str, cx: &mut TestAppContext) {
    let visual = &mut VisualTestContext::from_window(window.into(), cx);
    let target = visual
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is on screen"));
    visual.simulate_click(target.center(), Default::default());
    visual.run_until_parked();
}

fn shown(window: WindowHandle<Shell>, selector: &'static str, cx: &mut TestAppContext) -> bool {
    VisualTestContext::from_window(window.into(), cx)
        .debug_bounds(selector)
        .is_some()
}

#[gpui::test]
fn nothing_is_copied_until_the_listed_files_are_allowed(cx: &mut TestAppContext) {
    let f = fixture("{}", cx);
    f.name_new_worktree("without", cx);
    assert!(shown(f.window, "worktree-setup-copies", cx));
    f.view(cx, |view, _, cx| {
        assert_eq!(view.test_copies(), [".env"]);
        view.test_submit(cx);
    });
    let without = f.worktree("without", cx);
    assert!(without.join(".gitignore").is_file());
    assert!(!without.join(".env").exists());
    assert!(worktree_hooks::attention(&without).is_some());

    f.name_new_worktree("with", cx);
    click(f.window, "allow-and-create-worktree", cx);
    let with = f.worktree("with", cx);
    assert!(with.join(".env").is_file());
    assert!(worktree_hooks::attention(&with).is_none());
    f.window
        .update(cx, |shell, _, _| {
            assert_eq!(shell.workspace.preferences.worktree_hook_trust.len(), 1)
        })
        .unwrap();

    // Allowed once, not asked again.
    f.name_new_worktree("later", cx);
    assert!(!shown(f.window, "allow-and-create-worktree", cx));
    f.view(cx, |view, window, cx| view.test_cancel(window, cx));

    // One more file to copy: asked again.
    std::fs::write(Path::new(&f.project).join(".worktreeinclude"), ".env*\n").unwrap();
    std::fs::write(Path::new(&f.project).join(".gitignore"), ".env*\n").unwrap();
    std::fs::write(Path::new(&f.project).join(".env.local"), "KEY=synthetic\n").unwrap();
    f.view(cx, |view, _, cx| view.test_show_worktrees(&f.project, cx));
    f.name_new_worktree("changed", cx);
    assert!(shown(f.window, "allow-and-create-worktree", cx));
    f.view(cx, |view, window, cx| view.test_cancel(window, cx));

    // Without a name nothing is created, so nothing is allowed either.
    let allowed = |cx: &mut TestAppContext| {
        f.window
            .update(cx, |shell, _, _| {
                shell.workspace.preferences.worktree_hook_trust.clone()
            })
            .unwrap()
    };
    let before = allowed(cx);
    f.name_new_worktree("", cx);
    click(f.window, "allow-and-create-worktree", cx);
    assert_eq!(allowed(cx), before);
}

#[gpui::test]
fn a_long_list_leaves_the_buttons_in_a_small_window(cx: &mut TestAppContext) {
    let commands: Vec<_> = (0..60).map(|n| format!("echo {n}")).collect();
    let config = serde_json::json!({"setup": commands, "cleanup": commands});
    let f = fixture(&config.to_string(), cx);
    f.name_new_worktree("long", cx);
    let visual = &mut VisualTestContext::from_window(f.window.into(), cx);
    // The smallest window Natsu allows.
    visual.simulate_resize(gpui::size(px(820.), px(520.)));
    visual.run_until_parked();
    let dialog = visual.debug_bounds("settings-management-dialog").unwrap();
    let button = visual.debug_bounds("allow-and-create-worktree").unwrap();
    assert!(dialog.top() >= px(0.), "{dialog:?}");
    assert!(button.bottom() <= px(520.), "{button:?}");
}

#[gpui::test]
fn a_chat_says_that_the_setup_was_skipped_and_opens_the_place_to_allow_it(cx: &mut TestAppContext) {
    let f = fixture("{}", cx);
    f.name_new_worktree("skipped", cx);
    f.view(cx, |view, _, cx| view.test_submit(cx));
    let path = f.worktree("skipped", cx);
    f.window
        .update(cx, |shell, window, cx| {
            shell.close_settings(window, cx);
            let path = path.to_string_lossy().into_owned();
            shell.sessions[&f.session].update(cx, |view, cx| {
                view.settings.worktree_cwd = Some(path);
                cx.notify();
            });
        })
        .unwrap();
    cx.run_until_parked();
    assert!(shown(f.window, "worktree-setup-notice", cx));
    click(f.window, "worktree-setup-open", cx);
    assert!(
        shown(f.window, "worktree-setup-card", cx),
        "Settings > Worktrees shows what to allow"
    );

    f.window
        .update(cx, |shell, window, cx| shell.close_settings(window, cx))
        .unwrap();
    cx.run_until_parked();
    click(f.window, "worktree-setup-dismiss", cx);
    assert!(!shown(f.window, "worktree-setup-notice", cx));
}

#[gpui::test]
fn a_failed_cleanup_keeps_the_worktree_until_it_is_deleted_anyway(cx: &mut TestAppContext) {
    let f = fixture(r#"{"cleanup":["exit 3"]}"#, cx);
    f.name_new_worktree("stuck", cx);
    click(f.window, "allow-and-create-worktree", cx);
    let path = f.worktree("stuck", cx);
    f.view(cx, |view, window, cx| {
        view.test_delete_worktree("stuck", window, cx);
        view.test_submit(cx);
    });
    let error = f.view(cx, |view, _, _| view.test_dialog_error());
    assert!(
        error.as_ref().is_some_and(|e| e.contains("exit 3")),
        "{error:?}"
    );
    assert!(path.join(".env").is_file(), "nothing was deleted");
    f.view(cx, |view, _, cx| view.test_submit(cx));
    assert!(!path.exists());
    assert!(Path::new(&f.project).join(".env").is_file());
}
