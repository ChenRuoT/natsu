//! Git-backed recordings of workspace changes during a turn, ported from
//! src-tauri/src/checkpoint/turn.rs. These snapshots record what changed.
//! A turn's baseline keeps the previous turn's pending files as they were
//! before it, so the latest recording covers the session's outstanding work.
//! Shared reviews require successful edit evidence for each displayed file,
//! without inferring which process owns individual lines. Synchronous: callers
//! run these on a background executor.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};

use crate::scm::{expand_home, path_to_js, MAX_TEXT_FILE_BYTES};

#[cfg(test)]
mod tests;

mod worker;
pub use worker::{outside_scopes, WorkerApply, MAX_WORKER_FILES};

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointFile {
    pub path: String,
    pub relative: String,
    pub status: String,
    pub additions: i64,
    pub deletions: i64,
    /// True when an exact recorded before/after diff is available.
    pub exact: bool,
    /// False when restoring could overwrite a change made outside this session.
    pub undoable: bool,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointStatus {
    pub files: Vec<CheckpointFile>,
    /// Some pending changes in a shared checkout have no edit evidence
    /// for this session. They must stay out of its commit/undo selection.
    #[serde(skip)]
    pub unattributed: bool,
}

enum FileState {
    Contents(Vec<u8>),
    Missing,
    Skipped,
}

/// Per-session recordings under the app's data directory. Every operation
/// runs under one lock, as the Tauri `CheckpointStore` did.
#[derive(Clone)]
pub struct Store {
    root: PathBuf,
    gate: Arc<Mutex<()>>,
    active_index: Arc<Mutex<Option<ActiveIndex>>>,
    indexes: Arc<Mutex<Vec<CachedIndex>>>,
}

static STORE: OnceLock<Store> = OnceLock::new();

/// Install the app's store once, at `data_dir/checkpoints`.
pub fn init(root: PathBuf) {
    let _ = STORE.set(Store::new(root));
}

pub fn store() -> Option<&'static Store> {
    STORE.get()
}

impl Store {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            active_index: Default::default(),
            gate: Arc::new(Mutex::new(())),
            indexes: Default::default(),
        }
    }

    pub fn exclusive<T>(
        &self,
        operation: impl FnOnce(&Self) -> Result<T, String>,
    ) -> Result<T, String> {
        let _guard = self
            .gate
            .lock()
            .map_err(|_| "Checkpoint store lock poisoned".to_string())?;
        operation(self)
    }

    fn session_dir(&self, session_id: &str) -> PathBuf {
        self.root.join(session_id)
    }

    // Keep the first checkout in the existing layout. A second checkout
    // gets its own pending baseline and turn receipts under the same session.
    fn review_dir(&self, session: &str, cwd: &str) -> Result<PathBuf, String> {
        let dir = self.session_dir(session);
        let Some(first) = read_review(&dir)? else {
            return Ok(dir);
        };
        let root = std::fs::canonicalize(project_root(cwd)?).map_err(|e| e.to_string())?;
        let path = path_to_js(&root);
        if first.cwd == path {
            return Ok(dir);
        }
        Ok(dir
            .join("checkouts")
            .join(crate::mono::files::content_hash(&path)))
    }

    pub fn verify_idle(&self, session: &str, cwd: &str) -> Result<(), String> {
        validate_id(session, "session")?;
        if let Some(review) = self.matching_turn_review(session, cwd)? {
            if review.active.is_some() || review.latest.is_some_and(|t| t.error.is_some()) {
                return Err("The checkout has an unfinished or failed checkpoint".into());
            }
        }
        Ok(())
    }

    /// Successful structured edits by this session's running turn.
    pub fn capture(&self, session_id: &str, cwd: &str, paths: &[String]) -> Result<(), String> {
        let _lock = self.lock_reviews()?;
        validate_id(session_id, "session")?;
        if paths.is_empty() {
            return Ok(());
        }
        self.capture_turn_paths(session_id, cwd, paths).map(|_| ())
    }

    pub fn status(&self, session_id: &str, cwd: &str) -> Result<CheckpointStatus, String> {
        let _lock = self.lock_reviews()?;
        validate_id(session_id, "session")?;
        Ok(self.turn_status(session_id, cwd)?.unwrap_or_default())
    }

    /// A presentation-only read, without persisting newly resolved paths.
    pub fn status_readonly(&self, session_id: &str, cwd: &str) -> Result<CheckpointStatus, String> {
        let _lock = self.lock_reviews()?;
        validate_id(session_id, "session")?;
        Ok(self
            .turn_status_inner(session_id, cwd, false, true)?
            .unwrap_or_default())
    }

    /// Native UI handles and desktop UUIDs can name the same conversation.
    /// Read its newest recording in place, without migrating either directory.
    pub fn status_readonly_aliases(
        &self,
        session_ids: &[String],
        cwd: &str,
    ) -> Result<CheckpointStatus, String> {
        for id in session_ids {
            validate_id(id, "session")?;
        }
        let latest = session_ids
            .iter()
            .enumerate()
            .filter_map(|(index, id)| {
                let modified =
                    std::fs::metadata(self.review_dir(id, cwd).ok()?.join("turn-review.json"))
                        .ok()?
                        .modified()
                        .ok()?;
                Some((modified, std::cmp::Reverse(index), id))
            })
            .max_by_key(|(modified, index, _)| (*modified, *index));
        latest.map_or_else(
            || Ok(CheckpointStatus::default()),
            |(_, _, id)| self.status_readonly(id, cwd),
        )
    }

    pub fn file_diff(
        &self,
        session_id: &str,
        cwd: &str,
        relative: &str,
    ) -> Result<crate::scm::FileDiff, String> {
        validate_id(session_id, "session")?;
        self.turn_file_diff(session_id, cwd, relative)?
            .ok_or_else(|| "Session changes are no longer available".into())
    }

    pub fn undo(
        &self,
        session_id: &str,
        cwd: &str,
        relative: Option<&str>,
    ) -> Result<CheckpointStatus, String> {
        let _lock = self.lock_reviews()?;
        validate_id(session_id, "session")?;
        Ok(self
            .undo_turn(session_id, cwd, relative)?
            .unwrap_or_default())
    }

    /// Put the files changed by these turns, given oldest first, back as they
    /// were when the first one began. Work from earlier turns and the user's
    /// own edits stay. It refuses, touching nothing, when the turns were not
    /// all recorded or a file they changed was also edited outside them.
    pub fn restore_before_turns(
        &self,
        session_id: &str,
        cwd: &str,
        turn_ids: &[String],
    ) -> Result<(), String> {
        let _lock = self.lock_reviews()?;
        validate_id(session_id, "session")?;
        for id in turn_ids {
            validate_id(id, "turn")?;
        }
        self.restore_turns(session_id, cwd, turn_ids)
    }

    pub fn keep(
        &self,
        session_id: &str,
        cwd: &str,
        relative: Option<&str>,
    ) -> Result<CheckpointStatus, String> {
        let _lock = self.lock_reviews()?;
        validate_id(session_id, "session")?;
        Ok(self
            .keep_turn(session_id, cwd, relative)?
            .unwrap_or_default())
    }

    pub fn forget(&self, session_id: &str) -> Result<(), String> {
        let _lock = self.lock_reviews()?;
        validate_id(session_id, "session")?;
        self.forget_turns(session_id)?;
        let dir = self.session_dir(session_id);
        self.change_membership(|markers| {
            if dir.try_exists().map_err(|e| e.to_string())? {
                std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
            }
            markers.retain(|_, m| m.session_id != session_id);
            Ok(())
        })?;
        Ok(())
    }

    pub fn begin_turn(&self, session_id: &str, cwd: &str, id: &str) -> Result<(), String> {
        let _lock = self.lock_reviews()?;
        validate_id(session_id, "session")?;
        validate_id(id, "turn")?;
        let root = std::fs::canonicalize(project_root(cwd)?).map_err(|e| e.to_string())?;
        let discovered = run_git(&root, &["rev-parse", "--show-toplevel"]);
        if let Err(error) = &discovered {
            if error.contains("not a git repository")
                && read_review(&self.review_dir(session_id, cwd)?)?.is_none()
            {
                // Folders without Git have no recorded review.
                return Ok(());
            }
        }
        let dir = self.review_dir(session_id, cwd)?;
        let mut review = self
            .matching_turn_review(session_id, cwd)?
            .unwrap_or(TurnReview {
                checkout: crate::git::inventory::checkout_identity(&root),
                cwd: path_to_js(&root),
                repo: String::new(),
                active: None,
                latest: None,
            });
        let overlap = self.mark_peers_shared(&root, session_id);
        let pending = review
            .active
            .clone()
            .filter(|turn| turn.before.is_some() && turn.error.is_none());
        if let Some(pending) = &pending {
            // A reload can interrupt checkpoint completion after the provider
            // already wrote files. Continue from that original boundary.
            self.finish_locked(
                session_id,
                cwd,
                &pending.id,
                Some(*overlap.as_ref().map_err(Clone::clone)?),
            )?;
            review = read_review(&dir)?.ok_or("Missing continued turn review")?;
        }
        // Work the previous turn left pending keeps its original contents in
        // this turn's baseline, so the review covers the session until it is
        // kept, undone or committed. Every other file starts fresh.
        let carried = if pending.is_none() {
            self.pending_baseline(session_id, cwd, &review)
        } else {
            Carried::default()
        };
        let mut turn = RecordedTurn {
            id: id.into(),
            before: pending.as_ref().and_then(|turn| turn.before.clone()),
            // Finishing the interrupted turn above captured the files as they
            // are now.
            start: pending
                .as_ref()
                .and(review.latest.as_ref())
                .and_then(|turn| turn.after.clone()),
            after: None,
            head: if let Some(pending) = &pending {
                pending.head.clone()
            } else {
                run_git(&root, &["rev-parse", "--verify", "HEAD"])
                    .ok()
                    .map(|bytes| String::from_utf8_lossy(&bytes).trim().to_string())
            },
            shared: pending.as_ref().is_some_and(|turn| turn.shared) || carried.shared,
            owner: Some(TurnOwner::current()),
            error: None,
            dismissed: BTreeSet::new(),
            edited: pending
                .as_ref()
                .map(|turn| turn.edited.clone())
                .unwrap_or_else(|| carried.edited.clone()),
        };
        let marker = ActiveTurnMarker {
            session_id: session_id.to_owned(),
            review_dir: dir.clone(),
            cwd: review.cwd.clone(),
            owner: TurnOwner::current(),
        };
        // Publish pending state before Git capture, even on lookup failure.
        turn.shared |= overlap.as_ref().copied().unwrap_or(true);
        review.active = Some(turn.clone());
        let key = self.active_marker_path(session_id, &dir);
        self.change_membership(|markers| {
            write_review(&dir, &review)?;
            markers.insert(key, marker);
            Ok(())
        })?;
        let capture = (|| {
            overlap?;
            review.repo = String::from_utf8(discovered?)
                .map_err(|e| e.to_string())?
                .trim_end_matches(['\r', '\n'])
                .to_string();
            let reference = turn_ref(session_id, id, "before");
            if let Some(before) = &turn.before {
                run_git(&root, &["update-ref", &reference, before])?;
                Ok(before.clone())
            } else {
                let fresh = self.capture_workspace(&root, &reference)?;
                run_git(
                    &root,
                    &["update-ref", &turn_ref(session_id, id, "start"), &fresh],
                )?;
                turn.start = Some(fresh.clone());
                if carried.files.is_empty() {
                    Ok(fresh)
                } else {
                    overlay_baseline(&root, &fresh, &carried.files, &reference)
                }
            }
        })();
        match capture {
            Ok(oid) => turn.before = Some(oid),
            Err(error) => turn.error = Some(error),
        }
        review.active = Some(turn.clone());
        write_review(&dir, &review)?;
        match turn.error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    pub fn finish_turn(&self, session_id: &str, cwd: &str, id: &str) -> Result<(), String> {
        let _lock = self.lock_reviews()?;
        self.finish_locked(session_id, cwd, id, None)
    }

    // Mark peers before publishing our own review. A failed baseline or
    // interrupted write must never leave an overlapping peer restorable.
    fn mark_peers_shared(&self, root: &Path, session_id: &str) -> Result<bool, String> {
        let peers = self.active_turns(root, session_id)?;
        let shared = !peers.is_empty();
        for (dir, mut review) in peers {
            if let Some(active) = review.active.as_mut() {
                if !active.shared {
                    active.shared = true;
                    write_review(&dir, &review)?;
                }
            }
        }
        Ok(shared)
    }

    fn finish_locked(
        &self,
        session_id: &str,
        cwd: &str,
        id: &str,
        known_overlap: Option<bool>,
    ) -> Result<(), String> {
        validate_id(session_id, "session")?;
        validate_id(id, "turn")?;
        let dir = self.review_dir(session_id, cwd)?;
        let Some(mut review) = self.matching_turn_review(session_id, cwd)? else {
            return Ok(());
        };
        let Some(mut turn) = review.active.take().filter(|turn| turn.id == id) else {
            return Ok(());
        };
        // Either writer can finish first after a peer update failed. A
        // continuation already checked under the same lock in begin_turn.
        if let Some(shared) = known_overlap {
            turn.shared |= shared;
        } else if !turn.shared || turn.error.is_some() {
            turn.shared |= self.mark_peers_shared(Path::new(&review.cwd), session_id)?;
        }
        if turn.before.is_some() {
            match self.capture_workspace(Path::new(&review.cwd), &turn_ref(session_id, id, "after"))
            {
                Ok(oid) => turn.after = Some(oid),
                Err(error) => turn.error = Some(error),
            }
        }
        let error = turn.error.clone();
        write_json(
            &dir.join("turns").join(format!("{id}.json")),
            &SavedTurn {
                cwd: review.cwd.clone(),
                repo: review.repo.clone(),
                turn: turn.clone(),
            },
        )?;
        review.latest = Some(turn);
        self.change_membership(|markers| {
            write_review(&dir, &review)?;
            markers.remove(&self.active_marker_path(session_id, &dir));
            Ok(())
        })?;
        match error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// The previous turn's still-pending files with their contents before it,
    /// as its review shows them: not kept, undone or committed.
    fn pending_baseline(&self, session_id: &str, cwd: &str, review: &TurnReview) -> Carried {
        let Some(previous) = review.latest.as_ref().filter(|_| review.active.is_none()) else {
            return Carried::default();
        };
        let Ok(Some(status)) = self.turn_status_inner(session_id, cwd, false, false) else {
            return Carried::default();
        };
        let pending: HashSet<_> = status.files.iter().map(|f| f.relative.as_str()).collect();
        let Ok(recorded) = changes(Path::new(&review.cwd), previous) else {
            return Carried::default();
        };
        let files: Vec<_> = recorded
            .into_iter()
            .filter(|change| pending.contains(change.relative.as_str()))
            .map(|change| (change.relative, change.before))
            .collect();
        Carried {
            shared: previous.shared && !files.is_empty(),
            edited: previous
                .edited
                .iter()
                .filter(|path| pending.contains(path.as_str()))
                .cloned()
                .collect(),
            files,
        }
    }

    fn capture_turn_paths(
        &self,
        session_id: &str,
        cwd: &str,
        paths: &[String],
    ) -> Result<bool, String> {
        let Some(mut review) = self.matching_turn_review(session_id, cwd)? else {
            return Ok(false);
        };
        let Some(active) = review.active.as_mut() else {
            // Late tool events must not change the last completed turn.
            return Ok(true);
        };
        let workspace = project_root(cwd)?;
        let mut dirty = false;
        for path in paths {
            if let Ok(relative) = resolve_edit_path(&workspace, Path::new(&review.cwd), path) {
                dirty |= active.edited.insert(relative);
            }
        }
        if dirty {
            write_review(&self.review_dir(session_id, cwd)?, &review)?;
        }
        Ok(true)
    }

    /// Repair the interrupted-turn state left by versions that replaced its
    /// baseline on Continue. Only transcript-confirmed edits can be recovered.
    pub fn recover_orphaned_turn(
        &self,
        session_id: &str,
        cwd: &str,
        paths: &[String],
    ) -> Result<(), String> {
        let _lock = self.lock_reviews()?;
        if paths.is_empty() {
            return Ok(());
        }
        let Some(mut review) = self.matching_turn_review(session_id, cwd)? else {
            return Ok(());
        };
        if review.active.is_some() {
            return Ok(());
        }
        let turn = completed_turn(&review)?;
        let root = Path::new(&review.cwd);
        if !turn.edited.is_empty() || !changes(root, turn)?.is_empty() {
            return Ok(());
        }
        let workspace = project_root(cwd)?;
        let edited: BTreeSet<_> = paths
            .iter()
            .filter_map(|path| resolve_edit_path(&workspace, root, path).ok())
            .collect();
        if edited.is_empty() {
            return Ok(());
        }
        // Legacy orphan refs have no checkout identity. With multiple
        // checkouts they cannot be safely attributed to this review.
        if self.session_dir(session_id).join("checkouts").exists() {
            return Ok(());
        }
        let prefix = format!("refs/natsu/checkpoints/{session_id}/");
        let refs = run_git(
            root,
            &[
                "for-each-ref",
                "--sort=-committerdate",
                "--format=%(refname) %(objectname)",
                &prefix,
            ],
        )?;
        let refs: Vec<_> = String::from_utf8_lossy(&refs)
            .lines()
            .filter_map(|line| {
                line.split_once(' ')
                    .map(|(name, oid)| (name.to_string(), oid.to_string()))
            })
            .collect();
        let names: HashSet<_> = refs.iter().map(|(name, _)| name.as_str()).collect();
        let dir = self.review_dir(session_id, cwd)?;
        for (reference, before) in &refs {
            let Some(id) = reference
                .strip_prefix(&prefix)
                .and_then(|name| name.strip_suffix("/before"))
            else {
                continue;
            };
            if id == turn.id
                || names.contains(turn_ref(session_id, id, "after").as_str())
                || dir.join("turns").join(format!("{id}.json")).exists()
            {
                continue;
            }
            validate_id(id, "turn")?;
            let mut recovered = turn.clone();
            recovered.before = Some(before.clone());
            recovered.edited = edited.clone();
            // The orphan lost its original HEAD and overlap metadata. Review
            // remains available, but recovery must never make Undo available.
            recovered.head = None;
            recovered.shared = true;
            if !changes(root, &recovered)?
                .iter()
                .any(|change| edited.contains(&change.relative))
            {
                continue;
            }
            let mut archived = recovered.clone();
            archived.id = id.into();
            for saved in [archived, recovered.clone()] {
                write_json(
                    &dir.join("turns").join(format!("{}.json", saved.id)),
                    &SavedTurn {
                        cwd: review.cwd.clone(),
                        repo: review.repo.clone(),
                        turn: saved,
                    },
                )?;
            }
            review.latest = Some(recovered);
            return write_review(&dir, &review);
        }
        Ok(())
    }

    fn matching_turn_review(
        &self,
        session_id: &str,
        cwd: &str,
    ) -> Result<Option<TurnReview>, String> {
        let Some(review) = read_review(&self.review_dir(session_id, cwd)?)? else {
            return Ok(None);
        };
        let root = std::fs::canonicalize(project_root(cwd)?).map_err(|e| e.to_string())?;
        if review.checkout.is_some()
            && review.checkout != crate::git::inventory::checkout_identity(&root)
        {
            return Err("The recorded checkout was replaced. Review is unavailable.".into());
        }
        Ok((review.cwd == path_to_js(&root)).then_some(review))
    }

    fn active_dir(&self) -> PathBuf {
        self.root.join(ACTIVE_DIR_NAME)
    }

    fn active_initialized_path(&self) -> PathBuf {
        self.root.join(".active-generation")
    }

    fn active_marker_path(&self, session_id: &str, review_dir: &Path) -> PathBuf {
        let key = format!("{session_id}\0{}", path_to_js(review_dir));
        let hash = crate::mono::files::content_hash(&key);
        self.active_dir().join(format!("{hash}.json"))
    }

    // The app gate serializes clones. Separate Stores (including other
    // processes) must also serialize the whole check-and-restore operation.
    fn lock_reviews(&self) -> Result<std::fs::File, String> {
        std::fs::create_dir_all(&self.root).map_err(|e| e.to_string())?;
        let lock = std::fs::File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.root.join(".active.lock"))
            .map_err(|e| e.to_string())?;
        lock.lock().map_err(|e| e.to_string())?;
        Ok(lock)
    }

    // Only trust a generation witnessed by this Store after a complete
    // authoritative scan. Never use paths, owners or filters from disk alone.
    fn witnessed(&self) -> Result<Option<ActiveIndex>, String> {
        let index = self
            .active_index
            .lock()
            .map_err(|_| "Active index lock poisoned")?;
        Ok(index
            .as_ref()
            .filter(|i| {
                std::fs::read(self.active_initialized_path()).is_ok_and(|bytes| {
                    serde_json::from_slice::<String>(&bytes).is_ok_and(|g| g == i.generation)
                })
            })
            .cloned())
    }

    // Invalidate before changing review membership. A crash or write error
    // anywhere up to the last rename forces every reader back to the reviews.
    fn change_membership(
        &self,
        change: impl FnOnce(&mut Markers) -> Result<(), String>,
    ) -> Result<(), String> {
        let index = self.witnessed()?;
        remove_file_if_exists(&self.active_initialized_path())?;
        let mut markers = index
            .as_ref()
            .map(|i| i.markers.clone())
            .unwrap_or_default();
        change(&mut markers)?;
        if let Some(old) = index {
            // Cache I/O is optional. Without a published generation the next
            // lookup will retry a full scan, even if cleanup only partly ran.
            let _ = self.publish_index(markers, Some(&old.markers));
        }
        Ok(())
    }

    fn publish_index(&self, markers: Markers, old: Option<&Markers>) -> Result<(), String> {
        let dir = self.active_dir();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        if !std::fs::symlink_metadata(&dir)
            .map_err(|e| e.to_string())?
            .is_dir()
        {
            return Err("Invalid checkpoint index directory".into());
        }
        if let Some(old) = old {
            for path in old.keys().filter(|p| !markers.contains_key(*p)) {
                remove_file_if_exists(path)?;
            }
        } else {
            for entry in std::fs::read_dir(dir).map_err(|e| e.to_string())? {
                let path = entry.map_err(|e| e.to_string())?.path();
                if is_active_marker_file(&path) && !markers.contains_key(&path) {
                    remove_file_if_exists(&path)?;
                }
            }
        }
        for (path, marker) in &markers {
            if old.and_then(|m| m.get(path)) != Some(marker) {
                write_json(path, marker)?;
            }
        }
        let generation = unique_id();
        write_json(&self.active_initialized_path(), &generation)?;
        *self
            .active_index
            .lock()
            .map_err(|_| "Active index lock poisoned")? = Some(ActiveIndex {
            generation,
            markers,
        });
        Ok(())
    }

    fn rebuild_active_index(
        &self,
        root: &Path,
        except: &str,
    ) -> Result<Vec<(PathBuf, TurnReview)>, String> {
        let mut active = Vec::new();
        let mut markers = Markers::new();
        for entry in std::fs::read_dir(&self.root).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            if entry.file_name() == ACTIVE_DIR_NAME
                || !entry.file_type().map_err(|e| e.to_string())?.is_dir()
            {
                continue;
            }
            let session_id = entry
                .file_name()
                .into_string()
                .map_err(|_| "Invalid checkpoint directory")?;
            for dir in review_dirs(entry.path())? {
                let Some(review) = read_review(&dir)? else {
                    continue;
                };
                if let Some(owner) = review
                    .active
                    .as_ref()
                    .and_then(|t| t.owner.clone())
                    .filter(TurnOwner::running)
                {
                    let path = self.active_marker_path(&session_id, &dir);
                    let marker = ActiveTurnMarker {
                        session_id: session_id.clone(),
                        review_dir: dir.clone(),
                        cwd: review.cwd.clone(),
                        owner,
                    };
                    if marker.overlaps(root, except) {
                        active.push((dir, review));
                    }
                    if markers.insert(path, marker).is_some() {
                        return Err("Ambiguous active checkpoint marker".into());
                    }
                }
            }
        }
        let _ = self.publish_index(markers, None);
        Ok(active)
    }

    fn marker_set_matches(&self, markers: &Markers) -> bool {
        let Ok(entries) = std::fs::read_dir(self.active_dir()) else {
            return false;
        };
        let mut count = 0;
        for entry in entries {
            let Ok(entry) = entry else { return false };
            let path = entry.path();
            if is_active_marker_file(&path) {
                if !markers.contains_key(&path) {
                    return false;
                }
                count += 1;
            }
        }
        count == markers.len()
    }

    fn active_turns(
        &self,
        root: &Path,
        except: &str,
    ) -> Result<Vec<(PathBuf, TurnReview)>, String> {
        #[cfg(test)]
        ACTIVE_TURNS_CALL_COUNT.with(|count| count.set(count.get() + 1));

        let root = review_comparison_path(root);
        let Some(index) = self.witnessed()? else {
            return self.rebuild_active_index(&root, except);
        };
        let mut active = Vec::new();
        if !self.marker_set_matches(&index.markers) {
            return self.rebuild_active_index(&root, except);
        }
        for (path, marker) in index.markers {
            let disk = std::fs::read(path)
                .ok()
                .and_then(|b| serde_json::from_slice::<ActiveTurnMarker>(&b).ok());
            if disk.as_ref() != Some(&marker) || !marker.owner.running() {
                return self.rebuild_active_index(&root, except);
            }
            if !marker.overlaps(&root, except) {
                continue;
            }
            let review =
                read_review(&marker.review_dir)?.ok_or("Missing active checkpoint review")?;
            if review.cwd != marker.cwd
                || review.active.as_ref().and_then(|t| t.owner.as_ref()) != Some(&marker.owner)
            {
                return self.rebuild_active_index(&root, except);
            }
            active.push((marker.review_dir, review));
        }
        Ok(active)
    }

    fn turn_status(&self, session_id: &str, cwd: &str) -> Result<Option<CheckpointStatus>, String> {
        self.turn_status_inner(session_id, cwd, true, true)
    }

    fn turn_status_inner(
        &self,
        session_id: &str,
        cwd: &str,
        persist_resolved: bool,
        compute_undoable: bool,
    ) -> Result<Option<CheckpointStatus>, String> {
        let Some(mut review) = self.matching_turn_review(session_id, cwd)? else {
            return Ok(None);
        };
        let turn = completed_turn(&review)?;
        let root = PathBuf::from(&review.cwd);
        let head = run_git(&root, &["rev-parse", "--verify", "HEAD"])
            .ok()
            .map(|bytes| String::from_utf8_lossy(&bytes).trim().to_string());
        let recorded = changes(&root, turn)?;
        let mut resolved = resolved_turn_paths(&root, turn, &recorded, head.as_deref())?;
        let can_restore = compute_undoable
            && !turn.shared
            && head == turn.head
            && self
                .active_turns(&root, session_id)
                .is_ok_and(|peers| peers.is_empty());
        let resolved_set: HashSet<&str> = resolved.iter().map(String::as_str).collect();
        let candidates: Vec<_> = recorded
            .iter()
            .filter(|change| {
                !turn.dismissed.contains(&change.relative)
                    && !resolved_set.contains(change.relative.as_str())
            })
            .map(|change| {
                let check_after =
                    can_restore && (!turn.shared || turn.edited.contains(&change.relative));
                (
                    change.relative.as_str(),
                    change.before.as_ref(),
                    check_after.then_some(change.after.as_ref()).flatten(),
                )
            })
            .collect();
        let worktree = inspect_worktree(&root, &candidates);
        // Discarded outside the app, as from the changes panel: the file is
        // back to its contents before the session, so nothing is pending.
        resolved.extend(
            recorded
                .iter()
                .filter(|change| {
                    !turn.dismissed.contains(&change.relative)
                        && !resolved_set.contains(change.relative.as_str())
                        && reverted_with(&worktree, change)
                })
                .map(|change| change.relative.clone())
                .collect::<Vec<_>>(),
        );
        if !resolved.is_empty() {
            // Dismiss accepted work durably so later edits cannot resurrect
            // this turn's card. Its saved snapshots remain available to review.
            review.latest.as_mut().unwrap().dismissed.extend(resolved);
            if persist_resolved {
                write_review(&self.review_dir(session_id, cwd)?, &review)?;
            }
        }
        let turn = completed_turn(&review)?;
        let mut unattributed = false;
        let files = recorded
            .into_iter()
            .filter(|change| !turn.dismissed.contains(&change.relative))
            .filter(|change| {
                let include = !turn.shared || turn.edited.contains(&change.relative);
                unattributed |= !include;
                include
            })
            .map(|change| {
                let undoable = can_restore && restorable_with(&worktree, &change);
                CheckpointFile {
                    path: path_to_js(&root.join(&change.relative)),
                    relative: change.relative,
                    status: change.status,
                    additions: change.additions,
                    deletions: change.deletions,
                    exact: true,
                    undoable,
                }
            })
            .collect();
        Ok(Some(CheckpointStatus {
            files,
            unattributed,
        }))
    }

    fn turn_file_diff(
        &self,
        session_id: &str,
        cwd: &str,
        relative: &str,
    ) -> Result<Option<crate::scm::FileDiff>, String> {
        let Some(review) = self.matching_turn_review(session_id, cwd)? else {
            return Ok(None);
        };
        let turn = completed_turn(&review)?;
        let root = Path::new(&review.cwd);
        let relative = resolve_turn_path(relative)?;
        let change = changes(root, turn)?
            .into_iter()
            .find(|change| change.relative == relative)
            .ok_or("This file did not change during the recorded turn")?;
        let original = read_blob(root, change.before.as_ref())?;
        let current = read_blob(root, change.after.as_ref())?;
        let too_large =
            matches!(original, FileState::Skipped) || matches!(current, FileState::Skipped);
        let binary = state_is_binary(&original) || state_is_binary(&current);
        let (original, current) = if too_large || binary {
            (String::new(), String::new())
        } else {
            (state_text(original), state_text(current))
        };
        Ok(Some(crate::scm::FileDiff {
            path: path_to_js(&root.join(&relative)),
            relative,
            status: change.status,
            original,
            current,
            binary,
            too_large,
        }))
    }

    fn keep_turn(
        &self,
        session_id: &str,
        cwd: &str,
        relative: Option<&str>,
    ) -> Result<Option<CheckpointStatus>, String> {
        let Some(mut review) = self.matching_turn_review(session_id, cwd)? else {
            return Ok(None);
        };
        let recorded = completed_turn(&review)?;
        let root = Path::new(&review.cwd);
        let dismissed = match relative {
            Some(relative) => vec![resolve_turn_path(relative)?],
            None => changes(root, recorded)?
                .into_iter()
                .map(|change| change.relative)
                .collect(),
        };
        review.latest.as_mut().unwrap().dismissed.extend(dismissed);
        write_review(&self.review_dir(session_id, cwd)?, &review)?;
        self.turn_status(session_id, cwd)
    }

    fn undo_turn(
        &self,
        session_id: &str,
        cwd: &str,
        relative: Option<&str>,
    ) -> Result<Option<CheckpointStatus>, String> {
        let Some(review) = self.matching_turn_review(session_id, cwd)? else {
            return Ok(None);
        };
        let status = self.turn_status(session_id, cwd)?.unwrap();
        let root = Path::new(&review.cwd);
        let relative = relative.map(resolve_turn_path).transpose()?;
        let selected: Vec<_> = status
            .files
            .iter()
            .filter(|file| {
                relative
                    .as_ref()
                    .is_none_or(|relative| *relative == file.relative)
            })
            .collect();
        if selected.iter().any(|file| !file.undoable) {
            return Err("Cannot safely undo this turn: the workspace was shared, the branch moved, or a recorded file changed afterward".into());
        }
        let turn = completed_turn(&review)?;
        let selected: HashSet<_> = selected.iter().map(|file| file.relative.as_str()).collect();
        let changes: Vec<_> = changes(root, turn)?
            .into_iter()
            .filter(|change| selected.contains(change.relative.as_str()))
            .collect();
        // Validate all paths again before restoring any, preserving later edits
        // and refusing symlink traversal. The user's Git index is never reset.
        let candidates: Vec<_> = changes
            .iter()
            .map(|change| (change.relative.as_str(), None, change.after.as_ref()))
            .collect();
        let worktree = inspect_worktree(root, &candidates);
        if changes
            .iter()
            .any(|change| !restorable_with(&worktree, change))
        {
            return Err("Cannot safely undo: a recorded file changed after the checkpoint".into());
        }
        restore_changes(root, turn.before.as_deref().unwrap(), &changes)?;
        self.keep_turn(session_id, cwd, relative.as_deref())
    }

    fn restore_turns(
        &self,
        session_id: &str,
        cwd: &str,
        turn_ids: &[String],
    ) -> Result<(), String> {
        let dir = self.review_dir(session_id, cwd)?;
        let mut review = self
            .matching_turn_review(session_id, cwd)?
            .ok_or("No file changes were recorded for this chat")?;
        if turn_ids.is_empty() || turn_ids.last() != Some(&completed_turn(&review)?.id) {
            return Err("The file changes of a later turn were not recorded".into());
        }
        let root = PathBuf::from(&review.cwd);
        let head = run_git(&root, &["rev-parse", "--verify", "HEAD"])
            .ok()
            .map(|bytes| String::from_utf8_lossy(&bytes).trim().to_string());
        let mut turns = Vec::new();
        for id in turn_ids {
            let path = dir.join("turns").join(format!("{id}.json"));
            let saved: SavedTurn = std::fs::read(path)
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .ok_or("The file changes of a turn were not recorded")?;
            let turn = saved.turn;
            if saved.cwd != review.cwd || turn.error.is_some() {
                return Err("The file changes of a turn were not recorded".into());
            }
            if turn.shared {
                return Err("Another session worked in this folder at the same time".into());
            }
            if turn.head != head {
                return Err("The branch moved since that turn".into());
            }
            let (Some(start), Some(after)) = (turn.start.clone(), turn.after.clone()) else {
                return Err("The file changes of a turn were not recorded".into());
            };
            turns.push((turn, start, after));
        }
        if !self.active_turns(&root, session_id)?.is_empty() {
            return Err("Another session is working in this folder".into());
        }
        // Follow each file from its first change to its last. A gap between
        // two turns is someone else's edit.
        let mut files: BTreeMap<String, Change> = BTreeMap::new();
        for (_, start, after) in &turns {
            for change in raw_changes_between(&root, start, after)? {
                match files.get_mut(&change.relative) {
                    Some(known) if known.after == change.before => known.after = change.after,
                    Some(_) => {
                        return Err(format!(
                            "{} was also edited outside these turns",
                            change.relative
                        ))
                    }
                    None => {
                        files.insert(change.relative.clone(), change);
                    }
                }
            }
        }
        let candidates: Vec<_> = files
            .values()
            .map(|change| (change.relative.as_str(), None, change.after.as_ref()))
            .collect();
        let worktree = inspect_worktree(&root, &candidates);
        if let Some(change) = files
            .values()
            .find(|change| !restorable_with(&worktree, change))
        {
            return Err(format!(
                "{} was also edited outside these turns",
                change.relative
            ));
        }
        let (first, start, _) = turns.swap_remove(0);
        restore_changes(
            &root,
            &start,
            files.values().filter(|c| c.before != c.after),
        )?;
        // What is left to review is what was pending when the first turn began.
        review.latest = Some(RecordedTurn {
            after: Some(start),
            dismissed: BTreeSet::new(),
            ..first
        });
        write_review(&dir, &review)
    }

    fn forget_turns(&self, session_id: &str) -> Result<(), String> {
        let dir = self.session_dir(session_id);
        let mut repos = BTreeSet::new();
        for dir in review_dirs(dir)? {
            if let Some(review) = read_review(&dir)? {
                if !review.repo.is_empty() {
                    repos.insert(review.repo);
                    continue;
                }
            }
            let history = dir.join("turns");
            if history.exists() {
                for entry in std::fs::read_dir(history).map_err(|e| e.to_string())? {
                    let saved: SavedTurnRepo = serde_json::from_slice(
                        &std::fs::read(entry.map_err(|e| e.to_string())?.path())
                            .map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| e.to_string())?;
                    if !saved.repo.is_empty() {
                        repos.insert(saved.repo);
                    }
                }
            }
        }
        let prefix = format!("refs/natsu/checkpoints/{session_id}/");
        for repo in repos {
            let repo_path = Path::new(&repo);
            if repo.is_empty() || !repo_path.is_dir() {
                continue;
            }
            let refs = run_git(repo_path, &["for-each-ref", "--format=%(refname)", &prefix])?;
            let mut stdin = Vec::new();
            for reference in String::from_utf8_lossy(&refs)
                .lines()
                .filter(|reference| reference.starts_with(&prefix))
            {
                stdin.extend_from_slice(b"delete ");
                stdin.extend_from_slice(reference.as_bytes());
                stdin.extend_from_slice(b"\0\0");
            }
            if !stdin.is_empty() {
                run_git_stdin(repo_path, &["update-ref", "-z", "--stdin"], &stdin)?;
            }
        }
        Ok(())
    }
}

fn review_comparison_path(path: &Path) -> PathBuf {
    // path_to_js replaces Windows separators, including in canonical verbatim
    // paths. Restore native separators before comparing path components.
    if cfg!(windows) {
        PathBuf::from(path.to_string_lossy().replace('/', "\\"))
    } else {
        path.to_path_buf()
    }
}

fn completed_turn(review: &TurnReview) -> Result<&RecordedTurn, String> {
    let turn = review
        .active
        .as_ref()
        .or(review.latest.as_ref())
        .ok_or("No recorded turn is available")?;
    if let Some(error) = &turn.error {
        return Err(format!("Could not record workspace changes: {error}"));
    }
    if review.active.is_some() {
        return Err("The turn ended without a final workspace checkpoint".into());
    }
    if turn.before.is_none() || turn.after.is_none() {
        return Err("The turn's workspace checkpoints are incomplete".into());
    }
    Ok(turn)
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecordedTurn {
    id: String,
    before: Option<String>,
    /// The files as they were when this turn began. `before` differs from it
    /// for files whose changes were still pending from earlier turns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    start: Option<String>,
    after: Option<String>,
    head: Option<String>,
    shared: bool,
    /// The process recording the active turn. Older recordings have none and
    /// count as abandoned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    owner: Option<TurnOwner>,
    error: Option<String>,
    #[serde(default)]
    dismissed: BTreeSet<String>,
    /// Files reported by this session's successful structured edit tools.
    /// Older shared snapshots have no attribution evidence and stay out of the card.
    #[serde(default)]
    edited: BTreeSet<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct TurnOwner {
    pid: u32,
    /// Tells this launch apart from an earlier process that had the same pid.
    launch: String,
}

impl TurnOwner {
    fn current() -> Self {
        Self {
            pid: std::process::id(),
            launch: launch_id().to_owned(),
        }
    }

    fn running(&self) -> bool {
        if self.pid == std::process::id() {
            return self.launch == launch_id();
        }
        process_running(self.pid)
    }
}

fn launch_id() -> &'static str {
    static LAUNCH: OnceLock<String> = OnceLock::new();
    LAUNCH.get_or_init(new_turn_id)
}

#[cfg(unix)]
fn process_running(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // Signal 0 only checks that the process exists.
    let found = unsafe { libc::kill(pid, 0) } == 0;
    found || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Without a cheap check, another process's turn stays shared.
#[cfg(not(unix))]
fn process_running(_pid: u32) -> bool {
    true
}

const ACTIVE_DIR_NAME: &str = ".active";
type Markers = BTreeMap<PathBuf, ActiveTurnMarker>;

#[derive(Clone)]
struct ActiveIndex {
    generation: String,
    markers: Markers,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ActiveTurnMarker {
    session_id: String,
    review_dir: PathBuf,
    cwd: String,
    owner: TurnOwner,
}

impl ActiveTurnMarker {
    fn overlaps(&self, root: &Path, except: &str) -> bool {
        let other = review_comparison_path(Path::new(&self.cwd));
        self.session_id != except && (root.starts_with(&other) || other.starts_with(root))
    }
}

#[derive(Serialize, Deserialize)]
struct TurnReview {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    checkout: Option<String>,
    cwd: String,
    repo: String,
    active: Option<RecordedTurn>,
    latest: Option<RecordedTurn>,
}

#[derive(Serialize, Deserialize)]
struct SavedTurn {
    cwd: String,
    repo: String,
    turn: RecordedTurn,
}

#[derive(Deserialize)]
struct SavedTurnRepo {
    repo: String,
}

#[derive(Clone, PartialEq, Eq)]
struct Blob {
    mode: String,
    oid: String,
}

struct Change {
    relative: String,
    before: Option<Blob>,
    after: Option<Blob>,
    status: String,
    additions: i64,
    deletions: i64,
}

fn turn_ref(session: &str, turn: &str, side: &str) -> String {
    format!("refs/natsu/checkpoints/{session}/{turn}/{side}")
}

// Git's NUL-delimited output already contains literal paths. Never trim them
// or interpret rename notation: those characters can be part of a filename.
fn resolve_turn_path(relative: &str) -> Result<String, String> {
    if relative.is_empty()
        || relative.contains('\0')
        || Path::new(relative).is_absolute()
        || Path::new(relative)
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
        || relative
            .split('/')
            .any(|part| part.is_empty() || matches!(part, "." | ".." | ".git"))
    {
        return Err("Invalid checkpoint path".into());
    }
    Ok(relative.into())
}

fn resolve_edit_path(workspace: &Path, root: &Path, path: &str) -> Result<String, String> {
    let path = expand_home(Path::new(path));
    let relative = if path.is_absolute() {
        let relative = path
            .strip_prefix(workspace)
            .or_else(|_| path.strip_prefix(root))
            .map_err(|_| "Path is outside the project")?;
        path_to_js(relative)
    } else {
        path_to_js(&path)
    };
    resolve_turn_path(&relative)
}

#[cfg(test)]
std::thread_local! {
    static GIT_SPAWN_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static ACTIVE_TURNS_CALL_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static REVIEW_READ_DIRS: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
pub(crate) fn count_git_spawns<T>(operation: impl FnOnce() -> T) -> (T, usize) {
    let start = GIT_SPAWN_COUNT.with(|count| count.get());
    let result = operation();
    let end = GIT_SPAWN_COUNT.with(|count| count.get());
    (result, end.saturating_sub(start))
}

#[cfg(test)]
fn count_active_turns_calls<T>(operation: impl FnOnce() -> T) -> (T, usize) {
    let start = ACTIVE_TURNS_CALL_COUNT.with(|count| count.get());
    let result = operation();
    let end = ACTIVE_TURNS_CALL_COUNT.with(|count| count.get());
    (result, end.saturating_sub(start))
}

#[cfg(test)]
fn capture_review_reads<T>(operation: impl FnOnce() -> T) -> (T, Vec<PathBuf>) {
    let start = REVIEW_READ_DIRS.with(|dirs| dirs.borrow().len());
    let result = operation();
    let reads = REVIEW_READ_DIRS.with(|dirs| dirs.borrow()[start..].to_vec());
    (result, reads)
}

fn git_command(root: &Path, args: &[&str]) -> Command {
    #[cfg(test)]
    GIT_SPAWN_COUNT.with(|count| count.set(count.get() + 1));

    let mut command = Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    command
        .args(["--no-pager", "-C"])
        .arg(root)
        .args(["-c", "core.fsmonitor=false"])
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_LITERAL_PATHSPECS", "1")
        .env("PATH", crate::scm::shell::cached_gui_search_path());
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
    ] {
        command.env_remove(name);
    }
    command
}

fn checked_output(command: &mut Command) -> Result<Vec<u8>, String> {
    let output = command.output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    Ok(output.stdout)
}

fn run_git(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    checked_output(&mut git_command(root, args))
}

/// Run `command` with `input` written to stdin concurrently with reading
/// stdout/stderr so large batches cannot deadlock OS pipe buffers.
fn checked_output_stdin(command: &mut Command, input: &[u8]) -> Result<Vec<u8>, String> {
    command
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    let mut stdin = child.stdin.take();
    let (write_result, output) = std::thread::scope(|scope| {
        let writer = scope.spawn(move || {
            if let Some(mut pipe) = stdin.take() {
                pipe.write_all(input)
            } else {
                Ok(())
            }
        });
        let output = child.wait_with_output();
        (writer.join(), output)
    });
    let output = output.map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    match write_result {
        Ok(Ok(())) => Ok(output.stdout),
        Ok(Err(error)) => Err(error.to_string()),
        Err(_) => Err("Failed to write Git command stdin".into()),
    }
}

fn run_git_stdin(root: &Path, args: &[&str], input: &[u8]) -> Result<Vec<u8>, String> {
    checked_output_stdin(&mut git_command(root, args), input)
}

/// Keep CLI path arguments well below the Windows 32 KB `CreateProcess` limit.
const MAX_CLI_PATH_BYTES: usize = 16 * 1024;

fn chunk_paths<'a>(paths: &'a [&'a str]) -> Vec<&'a [&'a str]> {
    let mut chunks = Vec::new();
    let mut start = 0;
    let mut bytes = 0;
    for (index, path) in paths.iter().enumerate() {
        let cost = path.len() + 3;
        if index > start && bytes + cost > MAX_CLI_PATH_BYTES {
            chunks.push(&paths[start..index]);
            start = index;
            bytes = 0;
        }
        bytes += cost;
    }
    if start < paths.len() {
        chunks.push(&paths[start..]);
    }
    chunks
}

struct PrivateIndex(PathBuf);
impl Drop for PrivateIndex {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let _ = std::fs::remove_file(self.0.with_extension("lock"));
    }
}

// Keep only disposable Git indexes, never checkpoint contents or the user's
// index. Memory bounds also keep idle worktrees from accumulating temp files.
struct CachedIndex {
    root: String,
    head: Vec<u8>,
    paths: Vec<u8>,
    bytes: Vec<u8>,
    modified: std::time::SystemTime,
}

impl CachedIndex {
    fn matches(&self, listed: &[u8]) -> bool {
        // Git lists untracked and tracked paths in separate groups. Compare
        // raw NUL-delimited names, including non-UTF8 paths. A new ignore rule
        // must not turn a previously untracked file into a tracked one.
        if self.paths.len() != listed.len() {
            return false;
        }
        let mut paths: Vec<_> = listed
            .split(|b| *b == 0)
            .filter(|p| !p.is_empty())
            .collect();
        paths.sort_unstable();
        self.paths
            .split(|b| *b == 0)
            .filter(|p| !p.is_empty())
            .eq(paths)
    }

    fn restore(&self, path: &Path) -> std::io::Result<()> {
        let mut file = std::fs::File::create(path)?;
        file.write_all(&self.bytes)?;
        // Git uses the index timestamp to detect racy same-size edits.
        file.set_modified(self.modified)
    }
}

impl Store {
    fn capture_workspace(&self, root: &Path, reference: &str) -> Result<String, String> {
        if run_git(root, &["config", "--bool", "core.sparseCheckout"])
            .ok()
            .is_some_and(|bytes| bytes.starts_with(b"true"))
        {
            return Err("Workspace checkpoints are unavailable for sparse checkouts".into());
        }
        let index =
            PrivateIndex(std::env::temp_dir().join(format!("natsu-checkpoint-{}", unique_id())));
        let run = |args: &[&str]| {
            checked_output(
                git_command(root, args)
                    .env("GIT_INDEX_FILE", &index.0)
                    .env("GIT_AUTHOR_NAME", "Natsu")
                    .env("GIT_AUTHOR_EMAIL", "checkpoint@natsu.local")
                    .env("GIT_COMMITTER_NAME", "Natsu")
                    .env("GIT_COMMITTER_EMAIL", "checkpoint@natsu.local"),
            )
        };
        let head = run_git(root, &["rev-parse", "--verify", "HEAD"]).ok();
        let seed = || {
            if let Some(oid) = &head {
                let oid = std::str::from_utf8(oid).map_err(|e| e.to_string())?;
                run(&["read-tree", oid.trim()])
            } else {
                run(&["read-tree", "--empty"])
            }
        };
        seed()?;
        let key = path_to_js(root);
        let cached = self.indexes.lock().ok().and_then(|mut indexes| {
            let pos = indexes.iter().position(|entry| entry.root == key)?;
            Some(indexes.remove(pos))
        });
        let durable = [
            "-c",
            "core.fsync=objects,reference",
            "-c",
            "core.fsyncMethod=fsync",
        ];
        let stage = || {
            run(&[durable.as_slice(), &["add", "-A", "--", "."]].concat())?;
            run(&[durable.as_slice(), &["write-tree"]].concat())
        };
        let cached = cached.filter(|entry| {
            Some(&entry.head) == head.as_ref()
                && run(&[
                    "ls-files",
                    "--cached",
                    "--others",
                    "--exclude-standard",
                    "-z",
                ])
                .is_ok_and(|listed| entry.matches(&listed))
        });
        let tree = if let Some(entry) = cached {
            entry
                .restore(&index.0)
                .map_err(|e| e.to_string())
                .and_then(|_| stage())
                .or_else(|_| {
                    // A corrupt or incompatible cache cannot prevent a clean capture.
                    let _ = std::fs::remove_file(&index.0);
                    seed()?;
                    stage()
                })?
        } else {
            stage()?
        };
        let tree = String::from_utf8(tree).map_err(|e| e.to_string())?;
        let commit = String::from_utf8(run(&[
            durable.as_slice(),
            &[
                "commit-tree",
                tree.trim(),
                "-m",
                "Natsu workspace checkpoint",
            ],
        ]
        .concat())?)
        .map_err(|e| e.to_string())?;
        run(&[
            durable.as_slice(),
            &["update-ref", reference, commit.trim()],
        ]
        .concat())?;
        if let Some(head) = head {
            self.remember_index(key, head, &index.0, run);
        }
        Ok(commit.trim().to_string())
    }

    fn remember_index(
        &self,
        root: String,
        head: Vec<u8>,
        path: &Path,
        run: impl Fn(&[&str]) -> Result<Vec<u8>, String>,
    ) {
        let Ok(meta) = path.metadata() else { return };
        // For small workspaces the two ls-files processes cost more than
        // refreshing the index. Cap retained bytes for large workspaces too.
        if !(16 * 1024..=8 * 1024 * 1024).contains(&meta.len()) {
            return;
        }
        let Ok(paths) = run(&["ls-files", "--cached", "-z"]) else {
            return;
        };
        if paths.len() > 8 * 1024 * 1024
            || paths
                .split(|b| *b == 0)
                .any(|p| p.rsplit(|b| *b == b'/').next() == Some(b".gitattributes".as_slice()))
        {
            return;
        }
        let (Ok(bytes), Ok(modified)) = (std::fs::read(path), meta.modified()) else {
            return;
        };
        if let Ok(mut indexes) = self.indexes.lock() {
            indexes.retain(|entry| entry.root != root);
            if indexes.len() >= 4 {
                indexes.remove(0);
            }
            indexes.push(CachedIndex {
                root,
                head,
                paths,
                bytes,
                modified,
            });
        }
    }
}

/// Files carried into a new turn's baseline from the turn before it.
#[derive(Default)]
struct Carried {
    files: Vec<(String, Option<Blob>)>,
    edited: BTreeSet<String>,
    shared: bool,
}

/// `fresh` with each carried file put back as it was before the session's
/// pending work: its earlier blob, or absent when the session created it.
/// Files the session created go first, because a folder of them may stand where
/// a file was, or the other way round.
fn overlay_baseline(
    root: &Path,
    fresh: &str,
    files: &[(String, Option<Blob>)],
    reference: &str,
) -> Result<String, String> {
    let index =
        PrivateIndex(std::env::temp_dir().join(format!("natsu-checkpoint-{}", unique_id())));
    let cmd = |args: &[&str]| {
        let mut command = git_command(root, args);
        command
            .env("GIT_INDEX_FILE", &index.0)
            .env("GIT_AUTHOR_NAME", "Natsu")
            .env("GIT_AUTHOR_EMAIL", "checkpoint@natsu.local")
            .env("GIT_COMMITTER_NAME", "Natsu")
            .env("GIT_COMMITTER_EMAIL", "checkpoint@natsu.local");
        command
    };
    let run = |args: &[&str]| checked_output(&mut cmd(args));
    let run_stdin = |args: &[&str], input: &[u8]| checked_output_stdin(&mut cmd(args), input);
    run(&["read-tree", fresh])?;

    let mut remove_stdin = Vec::new();
    for (relative, blob) in files {
        if blob.is_none() {
            if relative.as_bytes().contains(&0) {
                return Err("Invalid checkpoint path".into());
            }
            remove_stdin.extend_from_slice(relative.as_bytes());
            remove_stdin.push(0);
        }
    }
    if !remove_stdin.is_empty() {
        run_stdin(
            &["update-index", "--force-remove", "-z", "--stdin"],
            &remove_stdin,
        )?;
    }

    let restore: Vec<(&str, &Blob)> = files
        .iter()
        .filter_map(|(relative, blob)| blob.as_ref().map(|blob| (relative.as_str(), blob)))
        .collect();
    if !restore.is_empty() {
        // Unlike `--force-remove`, `--index-info` takes paths from the top of
        // the repository, and the workspace can be a folder inside it.
        let prefix = if root.join(".git").exists() {
            String::new()
        } else {
            String::from_utf8(run(&["rev-parse", "--show-prefix"])?)
                .map_err(|e| e.to_string())?
                .trim_end_matches(['\r', '\n'])
                .to_string()
        };
        if prefix.as_bytes().contains(&0) {
            return Err("Invalid checkpoint path".into());
        }

        // A file that is not part of the pending work, because the user kept
        // or added it, can need the place as a folder or as a file. Because
        // `update-index --index-info` overwrites D/F conflicts instead of
        // rejecting them, pre-filter against the current index paths so
        // non-carried entries stay and conflicting carried entries are skipped.
        let listed = run(&["ls-files", "--cached", "-z"])?;
        let mut existing_files: HashSet<&[u8]> = HashSet::new();
        let mut existing_dirs: HashSet<&[u8]> = HashSet::new();
        for path in listed
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty())
        {
            existing_files.insert(path);
            for (idx, &byte) in path.iter().enumerate() {
                if byte == b'/' {
                    existing_dirs.insert(&path[..idx]);
                }
            }
        }

        let mut index_info = Vec::new();
        for (relative, blob) in restore {
            let rel_bytes = relative.as_bytes();
            if existing_dirs.contains(rel_bytes)
                || rel_bytes
                    .iter()
                    .enumerate()
                    .any(|(idx, &byte)| byte == b'/' && existing_files.contains(&rel_bytes[..idx]))
            {
                continue;
            }
            if rel_bytes.is_empty() || rel_bytes.contains(&0) {
                return Err("Invalid checkpoint path".into());
            }
            if blob.mode.is_empty()
                || !blob.mode.bytes().all(|byte| byte.is_ascii_digit())
                || blob.mode.bytes().all(|byte| byte == b'0')
            {
                return Err("Invalid checkpoint blob mode".into());
            }
            if !(blob.oid.len() == 40 || blob.oid.len() == 64)
                || !blob.oid.bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                return Err("Invalid checkpoint blob oid".into());
            }

            index_info.extend_from_slice(blob.mode.as_bytes());
            index_info.push(b' ');
            index_info.extend_from_slice(blob.oid.as_bytes());
            index_info.push(b'\t');
            index_info.extend_from_slice(prefix.as_bytes());
            index_info.extend_from_slice(rel_bytes);
            index_info.push(0);

            existing_files.insert(rel_bytes);
            for (idx, &byte) in rel_bytes.iter().enumerate() {
                if byte == b'/' {
                    existing_dirs.insert(&rel_bytes[..idx]);
                }
            }
        }

        if !index_info.is_empty() {
            run_stdin(&["update-index", "-z", "--index-info"], &index_info)?;
        }
    }

    let durable = [
        "-c",
        "core.fsync=objects,reference",
        "-c",
        "core.fsyncMethod=fsync",
    ];
    let tree = String::from_utf8(run(&[durable.as_slice(), &["write-tree"]].concat())?)
        .map_err(|e| e.to_string())?;
    let commit = String::from_utf8(run(&[
        durable.as_slice(),
        &[
            "commit-tree",
            tree.trim(),
            "-m",
            "Natsu workspace checkpoint",
        ],
    ]
    .concat())?)
    .map_err(|e| e.to_string())?;
    run(&[
        durable.as_slice(),
        &["update-ref", reference, commit.trim()],
    ]
    .concat())?;
    Ok(commit.trim().to_string())
}

fn changes(root: &Path, turn: &RecordedTurn) -> Result<Vec<Change>, String> {
    let before = turn.before.as_deref().ok_or("Missing turn baseline")?;
    let after = turn.after.as_deref().ok_or("Missing turn result")?;
    changes_between(root, before, after)
}

const DIFF_BASE_ARGS: &[&str] = &[
    "diff",
    "--relative",
    "--no-ext-diff",
    "--no-textconv",
    "--no-renames",
    "--no-abbrev",
    "-z",
];

fn raw_changes_between(root: &Path, before: &str, after: &str) -> Result<Vec<Change>, String> {
    let raw = run_git(
        root,
        &[DIFF_BASE_ARGS, &["--raw", before, after, "--", "."]].concat(),
    )?;
    let mut records = raw.split(|byte| *byte == 0).filter(|row| !row.is_empty());
    let mut out = Vec::new();
    while let Some(header) = records.next() {
        let path = records.next().ok_or("Invalid checkpoint path")?;
        let fields: Vec<_> = std::str::from_utf8(header)
            .map_err(|e| e.to_string())?
            .split_whitespace()
            .collect();
        if fields.len() != 5 || !fields[0].starts_with(':') {
            return Err("Invalid checkpoint file status".into());
        }
        let blob = |mode: &str, oid: &str| {
            (mode != "000000").then(|| Blob {
                mode: mode.into(),
                oid: oid.into(),
            })
        };
        out.push(Change {
            relative: String::from_utf8(path.to_vec()).map_err(|e| e.to_string())?,
            before: blob(&fields[0][1..], fields[2]),
            after: blob(fields[1], fields[3]),
            status: match fields[4] {
                "A" => "added",
                "D" => "deleted",
                _ => "modified",
            }
            .into(),
            additions: 0,
            deletions: 0,
        });
    }
    out.sort_by(|a, b| a.relative.cmp(&b.relative));
    Ok(out)
}

fn changes_between(root: &Path, before: &str, after: &str) -> Result<Vec<Change>, String> {
    let mut out = raw_changes_between(root, before, after)?;
    if out.is_empty() {
        return Ok(out);
    }
    let numstat = run_git(
        root,
        &[DIFF_BASE_ARGS, &["--numstat", before, after, "--", "."]].concat(),
    )?;
    let mut stats = BTreeMap::new();
    for row in numstat
        .split(|byte| *byte == 0)
        .filter(|row| !row.is_empty())
    {
        let mut fields = row.splitn(3, |byte| *byte == b'\t');
        let additions = fields.next().ok_or("Invalid checkpoint line counts")?;
        let deletions = fields.next().ok_or("Invalid checkpoint line counts")?;
        let path = fields.next().ok_or("Invalid checkpoint path")?;
        let count = |bytes: &[u8]| -> Result<i64, String> {
            if bytes == b"-" {
                return Ok(0);
            }
            String::from_utf8_lossy(bytes)
                .parse()
                .map_err(|_| "Invalid checkpoint line counts".into())
        };
        stats.insert(path.to_vec(), (count(additions)?, count(deletions)?));
    }
    for change in &mut out {
        let (additions, deletions) = stats
            .remove(change.relative.as_bytes())
            .ok_or("Missing checkpoint line counts")?;
        change.additions = additions;
        change.deletions = deletions;
    }
    Ok(out)
}

fn resolved_turn_paths(
    root: &Path,
    turn: &RecordedTurn,
    recorded: &[Change],
    head: Option<&str>,
) -> Result<Vec<String>, String> {
    let Some(head) = head.filter(|head| Some(*head) != turn.head.as_deref()) else {
        return Ok(Vec::new());
    };
    if recorded
        .iter()
        .all(|change| turn.dismissed.contains(&change.relative))
    {
        return Ok(Vec::new());
    }
    let diff = [
        "diff",
        "--relative",
        "--no-ext-diff",
        "--no-textconv",
        "--no-renames",
        "--name-only",
        "-z",
    ];
    let after = turn.after.as_deref().ok_or("Missing turn result")?;
    let differs_from_result =
        git_paths(root, &[diff.as_slice(), &[after, head, "--", "."]].concat())?;
    let mut pending = git_paths(root, &[diff.as_slice(), &[head, "--", "."]].concat())?;
    pending.extend(git_paths(
        root,
        &[
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            ".",
        ],
    )?);
    // A file is resolved when its recorded result is in HEAD, even if someone
    // edited it again, or when it is clean after a commit that included more edits.
    Ok(recorded
        .iter()
        .filter(|change| {
            !turn.dismissed.contains(&change.relative)
                && (!differs_from_result.contains(&change.relative)
                    || !pending.contains(&change.relative))
        })
        .map(|change| change.relative.clone())
        .collect())
}

fn git_paths(root: &Path, args: &[&str]) -> Result<HashSet<String>, String> {
    run_git(root, args)?
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| String::from_utf8(path.to_vec()).map_err(|e| e.to_string()))
        .collect()
}

enum WorktreeEntry {
    Missing,
    /// No file, but a folder of that name.
    Folder,
    File {
        mode: &'static str,
        oid: Option<String>,
    },
    Other,
}

fn is_regular_blob_mode(mode: &str) -> bool {
    matches!(mode, "100644" | "100755")
}

fn hash_object_single(root: &Path, relative: &str) -> Option<String> {
    run_git(
        root,
        &["hash-object", &format!("--path={relative}"), "--", relative],
    )
    .ok()
    .map(|bytes| String::from_utf8_lossy(&bytes).trim().to_string())
}

fn hash_worktree_files(root: &Path, paths: &[&str]) -> HashMap<String, String> {
    if paths.is_empty() {
        return HashMap::new();
    }
    let mut oids = HashMap::with_capacity(paths.len());
    // `git hash-object --stdin-paths` resolves paths relative to the repository
    // top-level, so prepend `--show-prefix` when `root` is a subdirectory.
    let prefix = if root.join(".git").exists() {
        String::new()
    } else {
        match run_git(root, &["rev-parse", "--show-prefix"]) {
            Ok(bytes) => String::from_utf8_lossy(&bytes)
                .trim_end_matches(['\r', '\n'])
                .to_string(),
            Err(_) => {
                for &relative in paths {
                    if let Some(oid) = hash_object_single(root, relative) {
                        oids.insert(relative.to_string(), oid);
                    }
                }
                return oids;
            }
        }
    };

    let mut batch: Vec<(&str, String)> = Vec::new();
    let mut fallback: Vec<&str> = Vec::new();
    for &relative in paths {
        let full = if prefix.is_empty() {
            relative.to_string()
        } else {
            format!("{prefix}{relative}")
        };
        // Line-delimited `--stdin-paths` cannot carry newlines and C-unquotes
        // lines beginning with `"`.
        if full.contains(['\n', '\r']) || full.starts_with('"') {
            fallback.push(relative);
        } else {
            batch.push((relative, full));
        }
    }

    if !batch.is_empty() {
        let mut stdin = Vec::new();
        for (_, full) in &batch {
            stdin.extend_from_slice(full.as_bytes());
            stdin.push(b'\n');
        }
        let parsed = run_git_stdin(root, &["hash-object", "--stdin-paths"], &stdin)
            .ok()
            .and_then(|stdout| {
                let text = String::from_utf8(stdout).ok()?;
                let lines: Vec<_> = text.lines().map(str::trim).collect();
                (lines.len() == batch.len()).then(|| {
                    batch
                        .iter()
                        .zip(lines)
                        .map(|((relative, _), oid)| ((*relative).to_string(), oid.to_string()))
                        .collect::<Vec<_>>()
                })
            });
        if let Some(entries) = parsed {
            for (relative, oid) in entries {
                oids.insert(relative, oid);
            }
        } else {
            fallback.extend(batch.iter().map(|(relative, _)| *relative));
        }
    }

    for relative in fallback {
        if let Some(oid) = hash_object_single(root, relative) {
            oids.insert(relative.to_string(), oid);
        }
    }
    oids
}

/// Inspect each candidate working-tree path once in Rust (symlink check,
/// metadata, file mode), then hash all eligible regular files in one batched
/// `git hash-object --stdin-paths` call.
fn inspect_worktree(
    root: &Path,
    candidates: &[(&str, Option<&Blob>, Option<&Blob>)],
) -> HashMap<String, WorktreeEntry> {
    let mut entries = HashMap::with_capacity(candidates.len());
    let mut to_hash: Vec<&str> = Vec::new();
    for &(relative, before, after) in candidates {
        if path_contains_symlink(root, relative) {
            // Unix reports a path below a file as an error, not as missing.
            let entry = match file_in_place_of_folder(root, relative) {
                Some(_) => WorktreeEntry::Missing,
                None => WorktreeEntry::Other,
            };
            entries.insert(relative.to_string(), entry);
            continue;
        }
        let path = root.join(relative);
        let entry = match std::fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => WorktreeEntry::Missing,
            Ok(meta) if meta.is_file() => {
                let mode = if file_mode(&path).is_some_and(|mode| mode & 0o111 != 0) {
                    "100755"
                } else {
                    "100644"
                };
                let needs_hash = [before, after]
                    .into_iter()
                    .flatten()
                    .any(|blob| is_regular_blob_mode(&blob.mode) && blob.mode == mode);
                if needs_hash {
                    to_hash.push(relative);
                }
                WorktreeEntry::File { mode, oid: None }
            }
            Ok(meta) if meta.is_dir() => WorktreeEntry::Folder,
            _ => WorktreeEntry::Other,
        };
        entries.insert(relative.to_string(), entry);
    }
    let oids = hash_worktree_files(root, &to_hash);
    for (relative, oid) in oids {
        if let Some(WorktreeEntry::File { oid: slot, .. }) = entries.get_mut(&relative) {
            *slot = Some(oid);
        }
    }
    entries
}

fn worktree_matches(
    entries: &HashMap<String, WorktreeEntry>,
    relative: &str,
    blob: Option<&Blob>,
) -> bool {
    match (blob, entries.get(relative)) {
        (None, Some(WorktreeEntry::Missing)) => true,
        (
            Some(blob),
            Some(WorktreeEntry::File {
                mode,
                oid: Some(oid),
            }),
        ) => is_regular_blob_mode(&blob.mode) && *mode == blob.mode && oid == &blob.oid,
        _ => false,
    }
}

/// The file is back to its recorded baseline: absent when the session
/// created it, or a regular file with the earlier blob and mode.
fn reverted_with(entries: &HashMap<String, WorktreeEntry>, change: &Change) -> bool {
    worktree_matches(entries, &change.relative, change.before.as_ref())
}

fn restorable_with(entries: &HashMap<String, WorktreeEntry>, change: &Change) -> bool {
    if [change.before.as_ref(), change.after.as_ref()]
        .into_iter()
        .flatten()
        .any(|blob| !is_regular_blob_mode(&blob.mode))
    {
        return false;
    }
    // A file replaced by a folder is gone as recorded. `restore_changes` checks
    // what is in the folder before it removes anything.
    if change.after.is_none()
        && matches!(entries.get(&change.relative), Some(WorktreeEntry::Folder))
    {
        return true;
    }
    worktree_matches(entries, &change.relative, change.after.as_ref())
}

/// Puts each file back to its contents in `source`, in the order that leaves
/// the working tree as it was. Files the turn created go first, because one may
/// stand where a folder was. The attribute files come next, because Git converts
/// line endings by the rules it finds on disk while it writes the others.
fn restore_changes<'a>(
    root: &Path,
    source: &str,
    changes: impl IntoIterator<Item = &'a Change>,
) -> Result<(), String> {
    let (to_restore, to_remove): (Vec<&Change>, Vec<&Change>) = changes
        .into_iter()
        .partition(|change| change.before.is_some());
    let removed: HashSet<&str> = to_remove.iter().map(|c| c.relative.as_str()).collect();
    // Git would delete a file that stands where it needs a folder.
    // It would also delete a folder that stands where it needs a file, with
    // everything in it, so only the files removed below may be in there.
    let mut folders = Vec::new();
    for change in &to_restore {
        if let Some(file) = file_in_place_of_folder(root, &change.relative) {
            if !removed.contains(file) {
                return Err(format!(
                    "Cannot undo {} on its own: {file} is now a file",
                    change.relative
                ));
            }
        } else if is_folder(&root.join(&change.relative)) {
            if let Some(other) = file_in_folder(root, &change.relative, &removed)? {
                return Err(format!(
                    "Cannot undo {}: {} is now a folder and {other} would be deleted",
                    change.relative, change.relative
                ));
            }
            folders.push(root.join(&change.relative));
        }
    }
    for change in to_remove {
        std::fs::remove_file(root.join(&change.relative)).map_err(|e| e.to_string())?;
    }
    for folder in folders {
        remove_empty_folders(&folder).map_err(|e| e.to_string())?;
    }
    let (attributes, files): (Vec<&str>, Vec<&str>) = to_restore
        .iter()
        .map(|change| change.relative.as_str())
        .partition(|relative| is_attributes_file(relative));
    // The rules can cover the attribute files themselves, so write those once
    // more under the restored rules.
    restore_paths(root, source, &attributes)?;
    restore_paths(root, source, &attributes)?;
    restore_paths(root, source, &files)
}

fn is_attributes_file(relative: &str) -> bool {
    relative
        .rsplit('/')
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case(".gitattributes"))
}

fn restore_paths(root: &Path, source: &str, paths: &[&str]) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut stdin = Vec::new();
    for relative in paths {
        stdin.extend_from_slice(relative.as_bytes());
        stdin.push(0);
    }
    run_git_stdin(
        root,
        &[
            "restore",
            "--source",
            source,
            "--worktree",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ],
        &stdin,
    )
    .map(|_| ())
}

/// The part of `relative` that is a regular file on disk although `relative`
/// needs a folder there. Nothing can exist below it.
fn file_in_place_of_folder<'a>(root: &Path, relative: &'a str) -> Option<&'a str> {
    for (end, _) in relative.match_indices('/') {
        let ancestor = &relative[..end];
        match std::fs::symlink_metadata(root.join(ancestor)) {
            Ok(meta) if meta.is_dir() => {}
            Ok(meta) if meta.is_file() => return Some(ancestor),
            _ => return None,
        }
    }
    None
}

/// Whether `path` itself is a folder, and not a link to one.
fn is_folder(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

/// The first thing in the folder `relative`, other than folders, that is not
/// one of `expected`. Unlike a checkpoint it also finds what Git ignores.
fn file_in_folder(
    root: &Path,
    relative: &str,
    expected: &HashSet<&str>,
) -> Result<Option<String>, String> {
    for entry in std::fs::read_dir(root.join(relative)).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = format!("{relative}/{}", entry.file_name().to_string_lossy());
        let other = if is_folder(&entry.path()) {
            file_in_folder(root, &path, expected)?
        } else {
            (!expected.contains(path.as_str())).then_some(path)
        };
        if other.is_some() {
            return Ok(other);
        }
    }
    Ok(None)
}

/// Removes a folder that holds nothing but folders. Fails if a file is left.
fn remove_empty_folders(folder: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if is_folder(&path) {
            remove_empty_folders(&path)?;
        }
    }
    std::fs::remove_dir(folder)
}

fn read_blob(root: &Path, blob: Option<&Blob>) -> Result<FileState, String> {
    let Some(blob) = blob else {
        return Ok(FileState::Missing);
    };
    if blob.mode == "160000" {
        return Ok(FileState::Contents(
            format!("Subproject commit {}\n", blob.oid).into_bytes(),
        ));
    }
    let size = run_git(root, &["cat-file", "-s", &blob.oid])?;
    let size: u64 = String::from_utf8_lossy(&size)
        .trim()
        .parse()
        .map_err(|_| "Invalid checkpoint blob size")?;
    if size > MAX_TEXT_FILE_BYTES {
        return Ok(FileState::Skipped);
    }
    Ok(FileState::Contents(run_git(
        root,
        &["cat-file", "blob", &blob.oid],
    )?))
}

fn review_dirs(dir: PathBuf) -> Result<Vec<PathBuf>, String> {
    let children = dir.join("checkouts");
    let mut dirs = vec![dir];
    if children.try_exists().map_err(|e| e.to_string())? {
        for entry in std::fs::read_dir(children).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
                dirs.push(entry.path());
            }
        }
    }
    Ok(dirs)
}

fn read_review(dir: &Path) -> Result<Option<TurnReview>, String> {
    #[cfg(test)]
    REVIEW_READ_DIRS.with(|dirs| dirs.borrow_mut().push(dir.to_path_buf()));

    match std::fs::read(dir.join("turn-review.json")) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| e.to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

fn is_active_marker_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    !name.starts_with('.') && path.extension().and_then(|ext| ext.to_str()) == Some("json")
}

fn remove_file_if_exists(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

fn write_review(dir: &Path, review: &TurnReview) -> Result<(), String> {
    write_json(&dir.join("turn-review.json"), review)
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let parent = path.parent().ok_or("Invalid checkpoint metadata path")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    let mut file = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
    file.write_all(&serde_json::to_vec(value).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())?;
    drop(file);
    std::fs::rename(tmp, path).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    std::fs::File::open(parent)
        .and_then(|dir| dir.sync_all())
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn unique_id() -> String {
    format!("{:032x}", rand::random::<u128>())
}

/// A turn id for `begin_turn`.
pub fn new_turn_id() -> String {
    unique_id()
}

fn project_root(cwd: &str) -> Result<PathBuf, String> {
    let trimmed = cwd.trim();
    if trimmed.is_empty() || trimmed == "~" {
        return Err("cwd is required".into());
    }
    let root = expand_home(Path::new(trimmed));
    if !root.is_dir() {
        return Err(format!("{}: Not a directory", root.display()));
    }
    Ok(root)
}

fn validate_id(value: &str, label: &str) -> Result<(), String> {
    if value.is_empty()
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(format!("Invalid {label} id"));
    }
    Ok(())
}

fn path_contains_symlink(root: &Path, relative: &str) -> bool {
    let mut current = root.to_path_buf();
    for part in relative.split('/') {
        current.push(part);
        match std::fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_symlink() => return true,
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return false,
            Err(_) => return true,
        }
    }
    false
}

#[cfg(unix)]
fn file_mode(path: &Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::symlink_metadata(path)
        .ok()
        .filter(|meta| meta.is_file() && !meta.file_type().is_symlink())
        .map(|meta| meta.permissions().mode() & 0o777)
}

#[cfg(not(unix))]
fn file_mode(_path: &Path) -> Option<u32> {
    None
}

fn state_is_binary(state: &FileState) -> bool {
    matches!(state, FileState::Contents(bytes) if bytes.contains(&0))
}

fn state_text(state: FileState) -> String {
    match state {
        FileState::Contents(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        FileState::Missing | FileState::Skipped => String::new(),
    }
}
