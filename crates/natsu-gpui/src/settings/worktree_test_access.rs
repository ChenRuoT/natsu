//! Drives the worktree dialogs for tests that need the whole window.
use super::{SettingsView, management::Target};
use gpui::{Context, Window};
use std::path::PathBuf;

impl SettingsView {
    pub(crate) fn test_show_worktrees(&mut self, project: &str, cx: &mut Context<Self>) {
        self.selected_project = project.into();
        self.refresh(cx);
    }
    pub(crate) fn test_new_worktree(
        &mut self,
        branch: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_management(Target::Worktree, window, cx);
        let name = self.management.as_ref().unwrap().name.clone();
        name.update(cx, |input, cx| input.set_text(branch.to_owned(), cx));
    }
    pub(crate) fn test_delete_worktree(
        &mut self,
        branch: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tree = self.discovery.worktrees.trees.iter();
        let tree = tree
            .clone()
            .find(|t| t.tree.branch.as_deref() == Some(branch))
            .unwrap()
            .clone();
        self.open_management(Target::DeleteTree(tree), window, cx);
    }
    /// What Enter in the dialog does.
    pub(crate) fn test_submit(&mut self, cx: &mut Context<Self>) {
        self.submit_management(cx);
    }
    pub(crate) fn test_cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_management(window, cx);
    }
    pub(crate) fn test_copies(&self) -> Vec<String> {
        let info = self.discovery.worktrees.hook_info.as_ref().unwrap();
        info.plan.copies.clone()
    }
    /// The error of the open dialog, once its work is done.
    pub(crate) fn test_dialog_error(&self) -> Option<String> {
        let editor = self.management.as_ref().expect("the dialog stays open");
        assert!(!editor.busy);
        editor.error.clone()
    }
    pub(crate) fn test_worktree(&self, branch: &str) -> PathBuf {
        assert!(self.management.is_none(), "the dialog closes when done");
        self.discovery
            .worktrees
            .trees
            .iter()
            .find(|t| t.tree.branch.as_deref() == Some(branch))
            .map(|t| t.tree.path.clone().into())
            .unwrap_or_else(|| panic!("no worktree for {branch}"))
    }
}
