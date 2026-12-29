//! On-demand local workspace preview. The store lock covers only the summary
//! snapshot. Join Git and already-materialized views on a background thread.
use super::{ownership::Ownership, MobileSessionMetadata, Session, Store};
use crate::{
    files::path_key,
    git::inventory::{Identity, Inventory, Observation, Presence},
};
use std::{collections::HashMap, path::Path};

// For rows without receipts, check the innermost Git marker as well as the
// path. A separate repository may be nested inside this project's directory.
// Cache by folder, not session, and never run Git per archived chat.
#[derive(Default)]
struct Folders(HashMap<String, Option<Identity>>);

impl Folders {
    fn get(&mut self, git: Option<&Inventory>, path: &str) -> Option<Identity> {
        let git = git?;
        self.0
            .entry(path_key(path))
            .or_insert_with(|| {
                let tree = git.at(path)?;
                let id = crate::git::inventory::checkout_identity(Path::new(path))?;
                (id == tree.id.checkout).then(|| tree.id.clone())
            })
            .clone()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activity {
    Idle,
    Running,
    Waiting,
}

pub struct LiveSession {
    pub summary: Session,
    pub worktree_cwd: Option<String>,
    pub removed: bool,
    pub model: Option<String>,
    pub activity: Activity,
}

pub struct Summaries {
    sessions: HashMap<i64, Session>,
    details: HashMap<i64, MobileSessionMetadata>,
    owners: HashMap<i64, Ownership>,
}

impl Store {
    /// All listable local rows, including archives independent of sidebar filters.
    /// Pre-index databases have no cheap history flag. Treat them as having
    /// history rather than inspecting blocks or assigning them like blank tabs.
    pub fn workspace_summaries(&self) -> Result<Summaries, String> {
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|e| e.to_string())?;
        let rows = if self.shared.is_some() {
            self.shared_session_index(super::shared::SessionIndex::WorkspacePreview)?
        } else {
            self.local_sessions()?
        };
        let result = Summaries {
            sessions: rows.into_iter().map(|s| (s.id, s)).collect(),
            details: self.mobile_session_metadata()?,
            owners: self.checkout_owners()?,
        };
        tx.commit().map_err(|e| e.to_string())?;
        Ok(result)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct View {
    /// None means discovery failed or is pending. Some(empty) is a successful read.
    pub checkouts: Option<Vec<Checkout>>,
    pub unavailable_paths: Vec<String>,
    /// Includes history without a current parent. Stable order for equal timestamps.
    pub sessions: Vec<Entry>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Checkout {
    pub current: Observation,
    pub unarchived: usize,
    pub archived: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Location {
    Current(Identity),
    Removed,
    Unavailable,
    Unknown,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: i64,
    pub title: String,
    pub provider: String,
    pub model: Option<String>,
    pub updated_at: u64,
    pub archived: bool,
    pub activity: Option<Activity>,
    pub cwd: String,
    /// The session column, independent of the first observation and live HEAD.
    pub saved_branch: Option<String>,
    pub primary: Location,
    pub recorded: Option<Observation>,
    pub legacy_history: bool,
    /// Bounded to the sidebar's recent visits. Never counted as parents.
    pub temporary: Vec<(Observation, Location)>,
}

fn locate(git: Option<&Inventory>, tree: &Observation) -> Location {
    match git.map(|g| g.presence(tree)) {
        Some(Presence::Present(current)) => Location::Current(current.id.clone()),
        Some(Presence::Removed) => Location::Removed,
        _ => Location::Unavailable,
    }
}

impl Summaries {
    /// `project` is the requested project folder, never the selected sidebar
    /// checkout. A live editor supersedes its saved row, not its Git receipts.
    pub fn project(
        mut self,
        project: &str,
        git: Option<&Inventory>,
        live: impl IntoIterator<Item = LiveSession>,
    ) -> View {
        let mut activity = HashMap::new();
        for row in live {
            let id = row.summary.id;
            let detail = self.details.entry(id).or_default();
            detail.worktree_cwd = row.worktree_cwd;
            detail.worktree_removed |= row.removed;
            if row.model.is_some() {
                detail.model = row.model;
            }
            activity.insert(id, row.activity);
            self.sessions.insert(id, row.summary);
        }
        let mut folders = Folders::default();
        let mut sessions = vec![];
        let mut counts = HashMap::<Identity, (usize, usize)>::new();
        let project = path_key(project);
        for (id, row) in self.sessions {
            if !Path::new(&row.cwd).is_absolute() {
                continue;
            }
            let detail = self.details.remove(&id).unwrap_or_default();
            let cwd = detail.worktree_cwd.unwrap_or_else(|| row.cwd.clone());
            let owner = self.owners.remove(&id);
            // Direct opens can have a different project path, including after
            // a move. Never let a matching folder override a foreign identity.
            let belongs = match (&owner, git) {
                (Some(saved), Some(g)) => g.contains_repository(&saved.primary.id),
                (Some(saved), None) => {
                    saved.primary.id.host == "local" && path_key(&row.cwd) == project
                }
                (None, _) => path_key(&row.cwd) == project || folders.get(git, &row.cwd).is_some(),
            };
            if !belongs {
                continue;
            }
            let legacy_history = owner
                .as_ref()
                .map_or(row.has_messages, |o| o.legacy_history);
            let primary = if detail.worktree_removed {
                Location::Removed
            } else if let Some(saved) = &owner {
                locate(git, &saved.primary)
            } else if row.has_messages || row.archived {
                Location::Unknown
            } else if let Some(tree) = folders.get(git, &cwd) {
                // An empty composer has a destination, no historical attribution.
                Location::Current(tree)
            } else {
                Location::Unavailable
            };
            if let Location::Current(key) = &primary {
                let count = counts.entry(key.clone()).or_default();
                if row.archived {
                    count.1 += 1;
                } else {
                    count.0 += 1;
                }
            }
            let mut temporary = vec![];
            let recorded = owner.map(|saved| {
                for visit in saved.recent {
                    let location = locate(git, &visit);
                    temporary.push((visit, location));
                }
                saved.primary
            });
            sessions.push(Entry {
                id,
                title: row.title,
                provider: row.provider,
                model: detail.model,
                updated_at: row.updated_at,
                archived: row.archived,
                activity: activity.remove(&id),
                cwd,
                saved_branch: detail.branch,
                primary,
                recorded,
                legacy_history,
                temporary,
            });
        }
        sessions.sort_by_key(|row| (std::cmp::Reverse(row.updated_at), row.id));
        let checkouts = git.map(|g| {
            g.checkouts
                .iter()
                .map(|current| {
                    let (unarchived, archived) = counts.remove(&current.id).unwrap_or_default();
                    Checkout {
                        current: current.clone(),
                        unarchived,
                        archived,
                    }
                })
                .collect()
        });
        View {
            checkouts,
            unavailable_paths: git
                .map(|g| g.unavailable_paths().to_vec())
                .unwrap_or_default(),
            sessions,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn workspace_map_read_only_archive_direct_opens_empty_detached_and_unknown_history() {
        let temp = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        let root = temp.path().canonicalize().unwrap();
        #[cfg(not(unix))]
        let root = temp.path();
        let a = root.join("a");
        let b = a.join("b");
        let c = root.join("c");
        fs::create_dir(&a).unwrap();
        let run = |args: &[&str]| {
            let mut cmd = vec![
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.org",
                "-c",
                "commit.gpgsign=false",
            ];
            cmd.extend_from_slice(args);
            crate::git::git(&a, &cmd).unwrap();
        };
        run(&["init", "-b", "main"]);
        run(&["commit", "--allow-empty", "-m", "seed"]);
        run(&["worktree", "add", "-b", "topic", b.to_str().unwrap()]);
        run(&["worktree", "add", "--detach", c.to_str().unwrap()]);
        let project = a.to_str().unwrap();
        let subdir = b.join("sub");
        fs::create_dir(&subdir).unwrap();
        let sub = subdir.to_str().unwrap();
        let nested = a.join("foreign");
        run(&["init", nested.to_str().unwrap()]);
        let git = Inventory::read(&a).unwrap();
        let topic = git.at(sub).unwrap();
        let path = root.join("test.db");
        let store = Store::open_natsu(&path).unwrap();
        let archive = store.create("claude", sub).unwrap();
        store.record_execution(archive.id, topic, false).unwrap();
        store
            .conn
            .execute(
                "UPDATE sessions SET archived=1,has_user_message=1,branch='earlier',
             model='claude:sonnet',blocks_json='broken',model_settings='invalid'",
                [],
            )
            .unwrap();
        let blank = store.create("codex", project).unwrap();
        let legacy = store.create("codex", project).unwrap();
        store
            .conn
            .execute(
                "UPDATE sessions SET has_user_message=1,branch='topic' WHERE id=?1",
                [store.persisted_session_id(legacy.id).unwrap()],
            )
            .unwrap();
        let removed = store.create("codex", project).unwrap();
        store
            .conn
            .execute(
                "UPDATE sessions SET worktree_removed=1,worktree_cwd=?1 WHERE id=?2",
                rusqlite::params![sub, store.persisted_session_id(removed.id).unwrap()],
            )
            .unwrap();
        store.create("codex", nested.to_str().unwrap()).unwrap();
        for attr in ["host", "repository"] {
            let foreign = store.create("codex", project).unwrap();
            let mut wrong = topic.clone();
            if attr == "host" {
                wrong.id.host = "remote".into();
            } else {
                wrong.id.repository = "other".into();
            }
            store.record_execution(foreign.id, &wrong, false).unwrap();
        }
        drop(store);
        run(&["-C", sub, "switch", "-c", "now"]);
        let git = Inventory::read(&a).unwrap();
        let store = Store::read_natsu(&path).unwrap();
        let preview = || {
            store.workspace_summaries().unwrap().project(
                project,
                Some(&git),
                [LiveSession {
                    summary: blank.clone(),
                    worktree_cwd: Some(sub.into()),
                    removed: false,
                    model: Some("live".into()),
                    activity: Activity::Running,
                }],
            )
        };
        let view = preview();
        assert_eq!(view, preview());
        assert_eq!(view.sessions.len(), 4);
        let find = |id| view.sessions.iter().find(|s| s.id == id).unwrap();
        assert_eq!(find(blank.id).activity, Some(Activity::Running));
        assert_eq!(find(blank.id).model.as_deref(), Some("live"));
        assert_eq!(find(blank.id).primary, Location::Current(topic.id.clone()));
        let saved = find(archive.id);
        assert!(saved.archived);
        assert_eq!(saved.saved_branch.as_deref(), Some("earlier"));
        assert_eq!(saved.recorded.as_ref(), Some(topic));
        assert_eq!(saved.activity, None);
        assert_eq!(saved.model.as_deref(), Some("sonnet"));
        assert_eq!(find(legacy.id).primary, Location::Unknown);
        assert_eq!(find(removed.id).primary, Location::Removed);
        let trees = view.checkouts.unwrap();
        assert_eq!(trees.len(), 3);
        for tree in trees {
            if tree.current.id == topic.id {
                assert_eq!(tree.current.branch.as_deref(), Some("now"));
                assert_eq!((tree.unarchived, tree.archived), (1, 1));
            } else {
                assert_eq!((tree.unarchived, tree.archived), (0, 0));
                if tree.current.id == git.at(c.to_str().unwrap()).unwrap().id {
                    assert!(tree.current.branch.is_none());
                    assert!(!tree.current.head.is_empty());
                }
            }
        }
        let offline = store.workspace_summaries().unwrap().project(sub, None, []);
        assert!(offline.checkouts.is_none());
        assert_eq!(offline.sessions[0].primary, Location::Unavailable);
        assert_eq!(store.conn.total_changes(), 0);
        assert!(!git.changed());
        // The registration survives an offline disk. Losing the folder
        // does not turn this archive into a removed or empty checkout.
        let offline_path = root.join("offline");
        fs::rename(&b, &offline_path).unwrap();
        let missing = Inventory::read(&a).unwrap();
        let view = store
            .workspace_summaries()
            .unwrap()
            .project(project, Some(&missing), []);
        assert!(view.unavailable_paths.contains(&topic.path));
        assert_eq!(
            view.sessions
                .iter()
                .find(|s| s.id == archive.id)
                .unwrap()
                .primary,
            Location::Unavailable
        );
        fs::rename(offline_path, &b).unwrap();
    }

    #[test]
    fn workspace_map_legacy_index_never_queries_bodies_or_assumes_empty_history() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("legacy.db");
        let db = rusqlite::Connection::open(&path).unwrap();
        // Reading this column fails, even for a SQL comparison with '[]'.
        db.execute_batch(
            "CREATE VIEW sessions AS
             WITH RECURSIVE ids(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM ids WHERE n<4096)
             SELECT 'saved-'||n id, 'claude' harness, 'claude:default' model, '{}' model_settings,
                'supervised' runtime_mode, 'test' title, NULL provider_session_id,
                json_extract('broken','$') blocks_json, 0 created_at, n updated_at,
                1 archived, '/repo' cwd FROM ids;",
        )
        .unwrap();
        drop(db);
        let store = Store::read_natsu(&path).unwrap();
        assert!(store
            .conn
            .query_row("SELECT blocks_json FROM sessions", [], |_| Ok(()))
            .is_err());
        let result = store.workspace_summaries().unwrap();
        assert_eq!(result.sessions.len(), 4096);
        assert!(result
            .sessions
            .values()
            .all(|s| s.has_messages && s.archived));
    }
}
