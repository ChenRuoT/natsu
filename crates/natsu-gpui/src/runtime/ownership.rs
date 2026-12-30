//! Observe execution after checkout authorization, never infer intent from a tool.
use super::{Database, locked};
use crate::file_editor::FileContext;
use natsu_core::{
    git::inventory::{Inventory, Observation, Visit},
    i18n::tr,
    tool::{ToolCall, ToolState},
};
use std::{collections::HashSet, path::Path};

#[derive(Default)]
pub(super) struct Activity {
    project: String,
    root: String,
    pub(super) visits: Vec<Visit>,
    inventory: Option<Inventory>,
    execution: Option<Observation>,
    // Streaming providers can publish the same running tool hundreds of times.
    started: HashSet<String>,
    seen: HashSet<(String, String)>,
}

impl Activity {
    pub(super) fn observe(
        &mut self,
        store: &Database,
        id: i64,
        project: &str,
        cwd: &str,
    ) -> Result<(), String> {
        if natsu_core::remote::parse_remote_path(project).is_some()
            || !Path::new(project).is_absolute()
        {
            return Ok(());
        }
        self.project = project.into();
        self.root = cwd.into();
        self.inventory = Inventory::read(Path::new(project)).ok();
        self.execution = self.inventory.as_ref().and_then(|i| i.at(cwd)).cloned();
        if let Some(saved) = locked(store)?.ownership(id)?
            && self
                .execution
                .as_ref()
                .is_none_or(|current| current.id != saved.primary.id)
        {
            return Err(tr("The original checkout is unavailable or has changed. Check the worktree before continuing.").into());
        }
        Ok(())
    }

    pub(super) fn begin(&mut self, store: &Database, id: i64, history: bool) -> Result<(), String> {
        if let Some(primary) = &self.execution {
            locked(store)?.record_execution(id, primary, history)?;
            self.visits.push(Visit {
                tree: primary.clone(),
                tool: None,
            });
        }
        Ok(())
    }

    pub(super) fn tool(
        &mut self,
        store: &Database,
        id: i64,
        tool: &ToolCall,
    ) -> Result<bool, String> {
        let running = tool.state == ToolState::Running;
        if tool.is_milestone() || (running && !self.started.insert(tool.id.clone())) {
            return Ok(false);
        }
        let shown = tool.presentation();
        if shown.command.is_none()
            && shown.directories.is_empty()
            && shown.file_path.is_none()
            && shown.steps.is_empty()
        {
            return Ok(false);
        }
        let Some(initial) = &self.execution else {
            return Ok(!running);
        };
        let ctx = FileContext::new(&self.root).operation(&shown.directories);
        let mut paths = ctx.dirs.clone();
        for file in shown
            .file_path
            .iter()
            .chain(shown.steps.iter().filter_map(|s| s.file_path.as_ref()))
        {
            let link = ctx.link(file, None);
            if let Some(target) = link.single() {
                paths.push(target.path.clone());
            }
        }
        if paths.is_empty() {
            return Ok(!running);
        }
        if self.inventory.as_ref().is_none_or(Inventory::changed) {
            self.inventory = Inventory::read(Path::new(&self.project)).ok();
        }
        let before = self.visits.len();
        if let Some(inventory) = &self.inventory {
            for path in paths {
                if let Some(target) = inventory.at(&path)
                    && target.id.repository == initial.id.repository
                    && target.id != initial.id
                    && self
                        .seen
                        .insert((tool.id.clone(), natsu_core::files::path_key(&target.path)))
                {
                    locked(store)?.record_temporary(id, target)?;
                    self.visits.push(Visit {
                        tree: target.clone(),
                        tool: Some(tool.id.clone()),
                    });
                }
            }
        }
        Ok(!running || self.visits.len() != before)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use natsu_core::store::Store;
    use std::{
        fs,
        sync::{Arc, Mutex},
    };
    #[test]
    fn checkout_activity_uses_tool_evidence_and_refuses_recycled_execution_directory() {
        let temp =
            std::env::temp_dir().join(format!("natsu-activity-{}", natsu_core::mono::new_id()));
        #[cfg(unix)]
        let temp = temp
            .parent()
            .unwrap()
            .canonicalize()
            .unwrap()
            .join(temp.file_name().unwrap());
        let a = temp.join("a");
        let b = temp.join("b");
        let db = temp.join("history.db");
        fs::create_dir_all(&a).unwrap();
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .current_dir(&a)
                .args([
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@example.org",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        let main = a.to_str().unwrap();
        let other = b.to_str().unwrap();
        run(&["init", "-b", "main"]);
        run(&["commit", "--allow-empty", "-m", "seed"]);
        let open = || Arc::new(Mutex::new(Store::open_natsu(&db).unwrap()));
        let store = open();
        let id = locked(&store).unwrap().create("codex", main).unwrap().id;
        let mut activity = Activity::default();
        activity.observe(&store, id, main, main).unwrap();
        activity.begin(&store, id, false).unwrap();
        run(&["worktree", "add", "-b", "feature", other]);
        let mut tool = ToolCall::new("read", "commandExecution");
        tool.input = serde_json::json!({"command":"cat same.txt","cwd":b}).to_string();
        assert!(activity.tool(&store, id, &tool).unwrap());
        assert!(!activity.tool(&store, id, &tool).unwrap());
        tool.state = ToolState::Completed;
        assert!(activity.tool(&store, id, &tool).unwrap());
        let owner = locked(&store).unwrap().ownership(id).unwrap().unwrap();
        assert_eq!(owner.primary.branch.as_deref(), Some("main"));
        assert_eq!(owner.recent.len(), 1);
        assert_eq!(activity.visits.len(), 2);
        assert_eq!(activity.visits[1].tool.as_deref(), Some("read"));
        assert_eq!(owner.recent[0].branch.as_deref(), Some("feature"));
        let linked = locked(&store).unwrap().create("codex", main).unwrap().id;
        let mut second = Activity::default();
        second.observe(&store, linked, main, other).unwrap();
        second.begin(&store, linked, false).unwrap();
        drop(store);
        run(&["worktree", "remove", other]);
        run(&["worktree", "add", other, "feature"]);
        run(&["switch", "-c", "changed"]);
        let store = open();
        assert!(
            Activity::default()
                .observe(&store, linked, main, other)
                .is_err()
        );
        let mut next = Activity::default();
        next.observe(&store, id, main, main).unwrap();
        next.begin(&store, id, true).unwrap();
        assert_eq!(next.execution.unwrap().branch.as_deref(), Some("changed"));
        assert_eq!(
            locked(&store).unwrap().ownership(id).unwrap().unwrap(),
            owner
        );
        assert_eq!(
            locked(&store)
                .unwrap()
                .agent_settings(id)
                .unwrap()
                .unwrap()
                .worktree_cwd,
            None
        );
        drop(store);
        fs::remove_dir_all(temp).unwrap();
    }
}
