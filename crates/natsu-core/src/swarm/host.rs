//! What the swarm engine needs from the app: sessions, checkouts, turns,
//! persistence and the lead's control grant. The desktop splits this into
//! `SwarmHost` and `SwarmStore` (`engine.ts`); here it is one trait, with
//! defaults for what natsu-core can do on its own (board file, isolation,
//! scope resolution).
//!
//! The engine is synchronous and calls the host from whichever thread drives
//! it. Long operations (`prepare`, `merge`, `discard`, `changes`) may block;
//! turns do not: `submit` only starts a turn, and the host reports its end
//! with `SwarmEngine::turn_ended(turn_id, outcome)`.
use super::types::{SwarmIsolation, SwarmMember, SwarmRun, Workspace};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// A session as the engine sees it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionInfo {
    pub id: String,
    /// The project folder the session belongs to.
    pub cwd: String,
    /// Its own worktree, when it runs in one; its checkout is this or `cwd`.
    pub worktree_cwd: Option<String>,
    pub branch: Option<String>,
    pub title: String,
    pub harness: String,
    /// A turn is in flight.
    pub busy: bool,
    /// The user has queued messages; the engine never interrupts them.
    pub queued: bool,
    /// Context window use, for `board`.
    pub context_percent: Option<f64>,
    /// An approval or question the session is waiting on.
    pub pending: Option<PendingInput>,
}

impl SessionInfo {
    pub fn checkout(&self) -> &str {
        self.worktree_cwd.as_deref().unwrap_or(&self.cwd)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingKind {
    Approval,
    Question,
}

impl PendingKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Approval => "approval",
            Self::Question => "question",
        }
    }
}

/// What a member is blocked on. The lead answers for it.
#[derive(Clone, Debug, PartialEq)]
pub struct PendingInput {
    pub kind: PendingKind,
    pub request_id: i64,
    pub label: String,
    /// The approval's tool detail.
    pub detail: Option<String>,
    /// The question's `[{id, options: [{id, ...}], ...}]`, as the desktop's
    /// `pendingQuestion.questions`.
    pub questions: Option<Value>,
}

/// The reply to a member's question.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuestionReply {
    Skipped,
    /// question id → chosen option ids.
    Answered(Vec<(String, Vec<String>)>),
}

/// A member's checkout for its turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prepared {
    pub workspace: Workspace,
    pub scratch_dir: Option<String>,
}

/// Persistence: the shared database's `swarm_runs` (core's store API).
pub trait SwarmStore {
    /// Save one run's state JSON; refuses a run owned by another lead.
    fn save(&self, id: &str, lead_id: &str, state: &str) -> Result<(), String>;
    /// A lead's saved runs, oldest first.
    fn list(&self, lead_id: &str) -> Result<Vec<String>, String>;
}

pub trait SwarmHost {
    /// Milliseconds since the Unix epoch.
    fn now(&self) -> i64 {
        crate::time::now_ms() as i64
    }
    /// A fresh ID for sessions, turns and epochs.
    fn new_id(&mut self) -> String {
        uuid::Uuid::new_v4().to_string()
    }

    // Sessions.
    fn session(&self, id: &str) -> Option<SessionInfo>;
    fn sessions(&self) -> Vec<SessionInfo>;
    /// Whether this harness/model pair can run now.
    fn available(&self, harness: &str, model: &str) -> bool;

    // Checkouts.
    /// The member's checkout: its own worktree with a checkpoint baseline,
    /// or the lead's checkout when it is read-only or the swarm is shared.
    fn prepare(&mut self, run: &SwarmRun, member: &SwarmMember) -> Result<Prepared, String>;
    /// Bring a member's checkout into the lead's; the files it wrote.
    /// Refuses changes outside the member's scope.
    fn merge(&mut self, run: &SwarmRun, member: &SwarmMember) -> Result<Vec<String>, String>;
    /// Remove a member's checkout; `Ok(false)` when it holds changes and
    /// `only_if_unchanged` keeps it.
    fn discard(
        &mut self,
        run: &SwarmRun,
        member: &SwarmMember,
        only_if_unchanged: bool,
    ) -> Result<bool, String>;
    /// The absolute paths a writer changed in its own checkout since its
    /// baseline, whichever tool or shell command changed them.
    fn changes(&mut self, run: &SwarmRun, member: &SwarmMember) -> Result<Vec<String>, String>;

    // Turns.
    /// Start a turn; report its end with `SwarmEngine::turn_ended(turn_id, ..)`.
    fn submit(&mut self, session_id: &str, turn_id: &str, text: &str) -> Result<(), String>;
    /// Stop the session's turn in flight; returns once it is stopped.
    fn stop(&mut self, session_id: &str);
    fn steer(&mut self, session_id: &str, text: &str) -> Result<(), String>;
    fn respond_approval(&mut self, session_id: &str, request_id: i64, allow: bool);
    fn answer_question(&mut self, session_id: &str, request_id: i64, reply: QuestionReply);

    // Persistence and the board.
    fn save(&mut self, run: &SwarmRun) -> Result<(), String>;
    fn list(&mut self, lead_id: &str) -> Result<Vec<SwarmRun>, String>;
    /// Write the board file members read; returns its path.
    fn write_board(&mut self, id: &str, text: &str) -> Result<String, String> {
        write_board(id, text)
    }
    /// The run changed in memory (before it is saved); mirror it in the UI.
    fn changed(&mut self, _run: &SwarmRun) {}

    // The lead's control grant.
    /// Grant the lead control of its swarm in `cwd`; returns the Natsu
    /// executable the lead's `natsu swarm` client runs. `exclusive_lead`
    /// (shared-folder mode) locks the folder against other writers.
    fn enable_control(
        &mut self,
        lead_id: &str,
        cwd: &str,
        exclusive_lead: bool,
    ) -> Result<String, String>;
    fn enable_control_with_label(
        &mut self,
        lead_id: &str,
        cwd: &str,
        exclusive_lead: bool,
        _label: Option<&str>,
    ) -> Result<String, String> {
        self.enable_control(lead_id, cwd, exclusive_lead)
    }
    fn disable_control(&mut self, lead_id: &str);

    // Paths.
    /// Write scopes resolved in `cwd` for exclusive ownership.
    fn scopes(&self, cwd: &str, files: &[String]) -> Result<Vec<String>, String> {
        resolve_scopes(cwd, files)
    }
    /// A reported write path, canonicalized as scopes are.
    fn resolve_path(&self, path: &str) -> Result<String, String> {
        resolve_write_path(path)
    }
    /// Whether writers can each get a Git worktree in this checkout.
    fn isolation(&self, cwd: &str) -> SwarmIsolation {
        isolation(Path::new(cwd))
    }
}

/// The shared database's `swarm_runs`, through core's store.
impl SwarmStore for crate::store::Store {
    fn save(&self, id: &str, lead_id: &str, state: &str) -> Result<(), String> {
        self.save_swarm(id, lead_id, state)
    }
    fn list(&self, lead_id: &str) -> Result<Vec<String>, String> {
        self.swarms(lead_id)
    }
}

/// The run's JSON through a [`SwarmStore`].
pub fn save_run(store: &dyn SwarmStore, run: &SwarmRun) -> Result<(), String> {
    store.save(&run.id, &run.lead_id, &run.to_json())
}

/// A lead's runs through a [`SwarmStore`]; unreadable entries are skipped.
pub fn list_runs(store: &dyn SwarmStore, lead_id: &str) -> Result<Vec<SwarmRun>, String> {
    Ok(store
        .list(lead_id)?
        .iter()
        .filter_map(|raw| SwarmRun::parse(raw).ok())
        .collect())
}

const MAX_BOARD_FILE: usize = 32_000_000;

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// `%TEMP%/natsu-swarm-<id>/board.md`, the same file the desktop writes.
pub fn board_path(id: &str) -> Result<PathBuf, String> {
    if !valid_id(id) {
        return Err("Invalid Swarm id".into());
    }
    Ok(std::env::temp_dir()
        .join(format!("natsu-swarm-{id}"))
        .join("board.md"))
}

/// Write the board Markdown members read, atomically, and return its path.
pub fn write_board(id: &str, text: &str) -> Result<String, String> {
    if text.len() > MAX_BOARD_FILE {
        return Err("The board is too large to write".into());
    }
    let path = board_path(id)?;
    let dir = path.parent().ok_or("Invalid board path")?;
    std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    // Replace atomically so a member never reads half a board.
    let partial = dir.join("board.md.partial");
    std::fs::write(&partial, text).map_err(|error| error.to_string())?;
    std::fs::rename(&partial, &path).map_err(|error| error.to_string())?;
    Ok(path.to_string_lossy().into_owned())
}

/// "worktree" when writers can each get their own Git worktree here (a Git
/// work tree with a commit), otherwise "shared".
pub fn isolation(cwd: &Path) -> SwarmIsolation {
    let inside = crate::git::git(cwd, &["rev-parse", "--is-inside-work-tree"])
        .is_ok_and(|out| out.trim() == "true");
    if inside && crate::git::git(cwd, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_ok() {
        SwarmIsolation::Worktree
    } else {
        SwarmIsolation::Shared
    }
}

fn comparison_path(path: &Path) -> String {
    let value = path.to_string_lossy().replace('\\', "/");
    if cfg!(windows) {
        value.to_lowercase()
    } else {
        value
    }
}

/// One write scope resolved under `root` (the desktop's `resolve_scope`):
/// project-relative, no `..`, and not escaping through a link.
pub fn resolve_scope(root: &Path, value: &str) -> Result<String, String> {
    use std::path::Component;
    let path = Path::new(value);
    if value.is_empty()
        || path.is_absolute()
        || path.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::Prefix(_) | Component::RootDir
            )
        })
    {
        return Err("Write scopes must be project-relative paths without '..'".into());
    }
    let root = std::fs::canonicalize(root).map_err(|error| error.to_string())?;
    let mut existing = root.join(path);
    let mut missing = Vec::new();
    while !existing.exists() {
        missing.push(existing.file_name().ok_or("Invalid scope")?.to_os_string());
        if !existing.pop() {
            return Err("Invalid scope".into());
        }
    }
    existing = std::fs::canonicalize(existing).map_err(|error| error.to_string())?;
    if !existing.starts_with(&root) {
        return Err("Write scope points outside the project".into());
    }
    for part in missing.into_iter().rev() {
        existing.push(part);
    }
    Ok(comparison_path(&existing))
}

/// The desktop's `control_scopes`.
pub fn resolve_scopes(cwd: &str, files: &[String]) -> Result<Vec<String>, String> {
    if files.len() > 64 {
        return Err("At most 64 write scopes per task".into());
    }
    let root = crate::scm::expand_home(Path::new(cwd));
    files
        .iter()
        .map(|file| {
            resolve_scope(&root, file)
                .map_err(|error| format!("Invalid write scope \"{file}\": {error}"))
        })
        .collect()
}

/// The desktop's `control_write_path`: aliases and symlinks must not turn a
/// private scratch directory into an exemption for another member's files.
pub fn resolve_write_path(path: &str) -> Result<String, String> {
    let path = Path::new(path);
    if !path.is_absolute() {
        return Err("Reported write paths must be absolute".into());
    }
    let mut existing = path;
    let mut missing = Vec::new();
    while !existing.exists() {
        // A dangling symlink cannot be treated as a new ordinary file.
        if std::fs::symlink_metadata(existing).is_ok() {
            return Err("Reported write path contains a dangling symlink".into());
        }
        missing.push(
            existing
                .file_name()
                .ok_or("Invalid write path")?
                .to_os_string(),
        );
        existing = existing.parent().ok_or("Invalid write path")?;
    }
    let mut resolved = std::fs::canonicalize(existing).map_err(|error| error.to_string())?;
    for part in missing.into_iter().rev() {
        resolved.push(part);
    }
    Ok(resolved.to_string_lossy().replace('\\', "/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn board_paths_stay_in_their_own_directory_and_writes_replace_atomically() {
        assert!(board_path("../escape").is_err());
        assert!(board_path("").is_err());
        assert!(board_path("abc-123")
            .unwrap()
            .ends_with("natsu-swarm-abc-123/board.md"));
        let id = format!("test-{}", uuid::Uuid::new_v4());
        let path = write_board(&id, "# one").unwrap();
        write_board(&id, "# two").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# two");
        assert!(!Path::new(&path).with_file_name("board.md.partial").exists());
        std::fs::remove_dir_all(Path::new(&path).parent().unwrap()).unwrap();
    }

    #[test]
    fn scopes_reject_escape_and_resolve_new_files() {
        let root = tempfile::tempdir().unwrap();
        assert!(resolve_scope(root.path(), "../escape").is_err());
        assert!(resolve_scope(root.path(), "/absolute").is_err());
        let error =
            resolve_scopes(&root.path().to_string_lossy(), &["../escape".into()]).unwrap_err();
        assert!(error.contains("Invalid write scope \"../escape\""));
        assert!(resolve_scope(root.path(), "src/new.ts")
            .unwrap()
            .ends_with("/src/new.ts"));
        let written =
            resolve_write_path(&root.path().join("a").join("b.txt").to_string_lossy()).unwrap();
        assert!(written.ends_with("/a/b.txt"));
        assert!(resolve_write_path("relative/path").is_err());
    }

    #[test]
    fn a_folder_without_a_commit_is_shared() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(isolation(root.path()), SwarmIsolation::Shared);
    }
}
