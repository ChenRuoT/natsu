//! Worker checkpoints for isolated Swarm members and Orchestrator workers,
//! ported from src-tauri/src/checkpoint/worker.rs and the ensure, apply and
//! cleanup_safe parts of src-tauri/src/checkpoint.rs.
//!
//! A worker's checkout belongs to that worker alone, so everything that
//! differs from the state it was seeded with is the worker's change, whichever
//! tool or shell command made it. [`Store::worker_baseline`] records that state
//! when the worktree is created; [`Store::worker_sync`] records the whole
//! difference at turn end and before a merge, so the caller can refuse changes
//! outside the member's scopes ([`outside_scopes`]); [`Store::worker_apply`]
//! integrates it into the lead checkout with a three-way merge that checks
//! every path before writing any. The desktop app's tool-boundary `prepare`
//! is not ported: native workers are always compared as a whole checkout.
//!
//! The state lives in `<checkpoints>/<session>/worker/` beside the session's
//! turn recordings, so [`Store::forget`] removes it too. Synchronous: callers
//! run these on a background executor, inside [`Store::exclusive`].
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{
    chunk_paths, file_mode, path_contains_symlink, project_root, run_git, run_git_stdin, unique_id,
    validate_id, Store,
};
use crate::scm::MAX_TEXT_FILE_BYTES;

/// A worker that changes more files than this is refused, as in Tauri.
pub const MAX_WORKER_FILES: usize = 500;

const NO_CHECKPOINT: &str = "This worker has no recoverable change checkpoint";

/// What [`Store::worker_apply`] did to the lead checkout.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorkerApply {
    /// Every path the worker changed, project-relative with `/`, sorted.
    pub files: Vec<String>,
    /// Paths the lead checkout already held as the worker left them.
    pub already_applied: usize,
    /// Paths combined with the lead's own edits by a three-way merge.
    pub merged: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    cwd: String,
    /// The worker's HEAD when its baseline was taken. A worker must never
    /// move it; the lead may move its own and is merged three ways.
    #[serde(default)]
    base_head: Option<String>,
    /// The state each path had when the worker started.
    files: BTreeMap<String, Kind>,
    /// The state each changed path had at the latest sync.
    #[serde(default)]
    after: BTreeMap<String, Kind>,
    /// Paths a sync recorded as the worker's.
    #[serde(default)]
    touched: BTreeSet<String>,
    /// Paths whose starting state was read from HEAD: they were clean when
    /// the worker started.
    #[serde(default)]
    from_head: BTreeSet<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Kind {
    Contents,
    Missing,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    Contents(Vec<u8>),
    Missing,
    Skipped,
}

type Snapshot = (State, Option<u32>);

impl Store {
    fn worker_dir(&self, session_id: &str) -> PathBuf {
        self.session_dir(session_id).join("worker")
    }

    fn worker_manifest(&self, session_id: &str, cwd: &str) -> Result<Option<Manifest>, String> {
        let Some(manifest) = read_manifest(&self.worker_dir(session_id))? else {
            return Ok(None);
        };
        Ok(same_cwd(&manifest.cwd, cwd).then_some(manifest))
    }

    /// Record the worker checkout as it was created: its HEAD and every file
    /// that already differs from it (the lead's seeded work). Idempotent for
    /// the same checkout, so a restart keeps the original baseline.
    pub fn worker_baseline(&self, session_id: &str, cwd: &str) -> Result<(), String> {
        validate_id(session_id, "session")?;
        let root = project_root(cwd)?;
        let dir = self.worker_dir(session_id);
        if let Some(manifest) = read_manifest(&dir)? {
            if same_cwd(&manifest.cwd, cwd) {
                return Ok(());
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
        let changed = crate::git::changed_paths(&root)?;
        if changed.len() > MAX_WORKER_FILES {
            return Err(format!(
                "This checkout already has more than {MAX_WORKER_FILES} changed files, too many to track a worker safely."
            ));
        }
        std::fs::create_dir_all(dir.join("files")).map_err(|e| e.to_string())?;
        let mut files = BTreeMap::new();
        for relative in changed {
            let relative = repo_relative(&relative)?;
            let kind = snapshot_file(&dir.join("files"), &root, &relative)?;
            files.insert(relative, kind);
        }
        write_manifest(
            &dir,
            &Manifest {
                cwd: root.to_string_lossy().into_owned(),
                base_head: git_head(&root).ok(),
                files,
                after: BTreeMap::new(),
                touched: BTreeSet::new(),
                from_head: BTreeSet::new(),
            },
        )
    }

    /// Record the worker checkout as it is now. Returns the project-relative
    /// paths (with `/`, sorted) that differ from the baseline.
    pub fn worker_sync(&self, session_id: &str, cwd: &str) -> Result<Vec<String>, String> {
        validate_id(session_id, "session")?;
        let mut manifest = self
            .worker_manifest(session_id, cwd)?
            .ok_or(NO_CHECKPOINT)?;
        let root = project_root(cwd)?;
        ensure_worker_head_unchanged(&manifest, &root, None)?;
        let dir = self.worker_dir(session_id);
        let prefix = repo_prefix(&root)?;

        let mut paths: BTreeSet<String> = manifest.files.keys().cloned().collect();
        paths.extend(manifest.touched.iter().cloned());
        for relative in crate::git::changed_paths(&root)? {
            paths.insert(repo_relative(&relative)?);
        }
        if paths.len() > MAX_WORKER_FILES {
            return Err(format!(
                "This worker changed more than {MAX_WORKER_FILES} files, too many to integrate safely. The worker worktree was kept."
            ));
        }

        let new_paths: Vec<String> = paths
            .iter()
            .filter(|relative| !manifest.files.contains_key(*relative))
            .cloned()
            .collect();
        let new_set: HashSet<&str> = new_paths.iter().map(String::as_str).collect();
        if !new_paths.is_empty() {
            for (relative, kind) in snapshot_head_files(&dir, &root, &prefix, &new_paths)? {
                manifest.files.insert(relative.clone(), kind);
                manifest.from_head.insert(relative);
            }
        }

        let mut changed = Vec::new();
        for relative in paths {
            let was_known = !new_set.contains(relative.as_str());
            let before = manifest.files[&relative];
            let before_state = stored_snapshot(&dir, &relative, before, false);
            let current = worktree_snapshot(&root, &relative);
            // A path Git reports as changed is the worker's even when its
            // contents cannot be compared.
            let differs = current != before_state || (!was_known && current.0 == State::Skipped);
            if !differs && !manifest.touched.contains(&relative) {
                continue;
            }
            let after = snapshot_file(&dir.join("after"), &root, &relative)?;
            manifest.after.insert(relative.clone(), after);
            manifest.touched.insert(relative.clone());
            if differs {
                changed.push(relative);
            }
        }
        write_manifest(&dir, &manifest)?;
        Ok(changed)
    }

    /// Integrate the worker's recorded change into the lead checkout. Every
    /// path is checked first; a conflict, a binary or permission clash, or an
    /// unsynced edit refuses the whole merge before any file is written.
    /// Repeating an apply that succeeded is a no-op.
    pub fn worker_apply(
        &self,
        session_id: &str,
        from_cwd: &str,
        to_cwd: &str,
    ) -> Result<WorkerApply, String> {
        validate_id(session_id, "session")?;
        let manifest = self
            .worker_manifest(session_id, from_cwd)?
            .ok_or(NO_CHECKPOINT)?;
        let from_root = project_root(from_cwd)?;
        let to_root = project_root(to_cwd)?;
        if same_cwd(from_cwd, to_cwd) {
            return Err("An isolated worker cannot be integrated into itself".into());
        }
        let worker_head = ensure_worker_head_unchanged(&manifest, &from_root, Some(&to_root))?;
        let lead_head = git_head(&to_root)?;
        let dir = self.worker_dir(session_id);
        let changed = verified_delta(&dir, &from_root, &manifest)?;

        let mut already_applied = 0;
        let mut merged = Vec::new();
        let mut planned: Vec<(String, State, Option<u32>)> = Vec::new();
        let mut head_check: Option<HeadApplyCheck> = None;
        for (index, relative) in changed.iter().enumerate() {
            if path_contains_symlink(&to_root, relative) {
                return Err(format!(
                    "Cannot integrate {relative}: the target path contains a symbolic link. The worker worktree was kept."
                ));
            }
            let before = manifest
                .files
                .get(relative)
                .copied()
                .ok_or_else(|| format!("Missing original snapshot for {relative}"))?;
            let after = manifest
                .after
                .get(relative)
                .copied()
                .ok_or_else(|| format!("Missing worker snapshot for {relative}"))?;
            let target = worktree_snapshot(&to_root, relative);
            let before_state = stored_snapshot(&dir, relative, before, false);
            let after_state = stored_snapshot(&dir, relative, after, true);
            if target == after_state {
                already_applied += 1;
            } else if target == before_state
                || (manifest.from_head.contains(relative) && {
                    let check = head_check.get_or_insert_with(|| {
                        let remaining: Vec<&str> = changed[index..]
                            .iter()
                            .filter(|path| manifest.from_head.contains(*path))
                            .map(String::as_str)
                            .collect();
                        HeadApplyCheck::build(
                            &from_root,
                            &to_root,
                            worker_head == lead_head,
                            &remaining,
                        )
                    });
                    check.unchanged_since_head(relative) && check.same_head_blob(relative)
                })
            {
                planned.push((relative.clone(), after_state.0, after_state.1));
            } else if let (State::Contents(ours), State::Contents(base), State::Contents(theirs)) =
                (&target.0, &before_state.0, &after_state.0)
            {
                if [ours, base, theirs].iter().any(|bytes| bytes.contains(&0)) {
                    return Err(format!(
                        "Cannot integrate {relative}: the lead checkout changed this binary file since this worker started. The worker worktree was kept."
                    ));
                }
                let Some(mode) = merge_file_mode(target.1, before_state.1, after_state.1) else {
                    return Err(format!(
                        "Cannot integrate {relative}: the lead checkout changed file permissions since this worker started. The worker worktree was kept."
                    ));
                };
                match three_way_merge(&to_root, ours, base, theirs)? {
                    Some(bytes) if bytes == *ours && mode == target.1 => already_applied += 1,
                    Some(bytes) => {
                        planned.push((relative.clone(), State::Contents(bytes), mode));
                        merged.push(relative.clone());
                    }
                    None => {
                        return Err(format!(
                            "Cannot integrate {relative}: the lead checkout changed on conflicting lines since this worker started. The worker worktree was kept."
                        ));
                    }
                }
            } else {
                return Err(format!(
                    "Cannot integrate {relative}: the lead checkout changed since this worker started. The worker worktree was kept."
                ));
            }
        }

        // Every write must be able to land before the first one does: a file
        // in the lead checkout where a new file needs a folder would stop the
        // merge halfway. (A worker cannot turn a file into a same-named
        // folder: that path is unsupported, so it never reaches this point.)
        for (relative, state, _) in &planned {
            if matches!(state, State::Contents(_)) {
                ensure_parent_folders(&to_root, relative)?;
            }
        }
        for (relative, state, mode) in planned {
            write_state(&to_root, &relative, state, mode)?;
        }
        Ok(WorkerApply {
            files: changed,
            already_applied,
            merged,
        })
    }

    /// Whether removing the worker checkout would lose nothing: its HEAD has
    /// not moved and nothing differs from the baseline. Sync first so a
    /// change made since the last sync counts.
    pub fn worker_cleanup_safe(&self, session_id: &str, cwd: &str) -> Result<bool, String> {
        validate_id(session_id, "session")?;
        let Some(manifest) = self.worker_manifest(session_id, cwd)? else {
            return Ok(false);
        };
        let root = project_root(cwd)?;
        if ensure_worker_head_unchanged(&manifest, &root, None).is_err() {
            return Ok(false);
        }
        Ok(
            verified_delta(&self.worker_dir(session_id), &root, &manifest)
                .is_ok_and(|changed| changed.is_empty()),
        )
    }

    /// Drop the worker baseline, keeping the session's turn recordings.
    pub fn worker_forget(&self, session_id: &str) -> Result<(), String> {
        validate_id(session_id, "session")?;
        let dir = self.worker_dir(session_id);
        if dir.exists() {
            std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

/// The changed paths that lie outside every scope. Both are project-relative;
/// a scope owns itself and, as a directory, its descendants, and `.` owns the
/// whole checkout. Backslashes count as `/`, and Windows compares without case.
/// A scope that names nothing (blank, `/`, rooted, or with `..`) owns nothing,
/// and a changed path that cannot be read that way is always outside.
pub fn outside_scopes(changed: &[String], scopes: &[String]) -> Vec<String> {
    let scopes: Vec<ScopeKey> = scopes.iter().map(|scope| scope_key(scope)).collect();
    if scopes.contains(&ScopeKey::Whole) {
        return Vec::new();
    }
    changed
        .iter()
        .filter(|path| {
            let ScopeKey::Path(key) = scope_key(path) else {
                return true;
            };
            !scopes.iter().any(|scope| match scope {
                ScopeKey::Path(scope) => key == *scope || key.starts_with(&format!("{scope}/")),
                _ => false,
            })
        })
        .cloned()
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
enum ScopeKey {
    /// `.`: the whole checkout.
    Whole,
    /// A project-relative path with `/`, without empty or `.` parts.
    Path(String),
    /// Names nothing inside the checkout.
    Invalid,
}

fn scope_key(path: &str) -> ScopeKey {
    let slashed = path.trim().replace('\\', "/");
    if slashed.is_empty() || slashed.starts_with('/') || slashed.contains('\0') {
        return ScopeKey::Invalid;
    }
    let mut parts = Vec::new();
    for part in slashed.split('/') {
        match part {
            "" | "." => {}
            ".." => return ScopeKey::Invalid,
            // A drive-relative path (`C:x`) is not project-relative.
            part if parts.is_empty() && cfg!(windows) && has_drive(part) => {
                return ScopeKey::Invalid;
            }
            part => parts.push(part),
        }
    }
    if parts.is_empty() {
        // Only `.` parts, as `.` and `./` are.
        return ScopeKey::Whole;
    }
    let key = parts.join("/");
    ScopeKey::Path(if cfg!(windows) {
        key.to_lowercase()
    } else {
        key
    })
}

/// Rebuild the worker's delta and refuse anything a sync did not record.
/// Stricter than a review, because cleanup must never discard an ambiguous
/// edit.
fn verified_delta(dir: &Path, root: &Path, manifest: &Manifest) -> Result<Vec<String>, String> {
    for relative in crate::git::changed_paths(root)? {
        if !manifest.files.contains_key(&relative) {
            return Err(format!(
                "Cannot safely integrate {relative}: its change was not captured for this worker. The worker worktree was kept."
            ));
        }
    }
    let mut changed = Vec::new();
    for (relative, before) in &manifest.files {
        if path_contains_symlink(root, relative) {
            return Err(format!(
                "Cannot safely integrate {relative}: the worker path contains a symbolic link. The worker worktree was kept."
            ));
        }
        let skipped = || {
            format!(
                "Cannot safely integrate {relative}: this file type or size cannot be checkpointed. The worker worktree was kept."
            )
        };
        if *before == Kind::Skipped {
            return Err(skipped());
        }
        let before_state = stored_snapshot(dir, relative, *before, false);
        if manifest.touched.contains(relative) {
            let after = manifest
                .after
                .get(relative)
                .copied()
                .ok_or_else(|| format!("Missing worker snapshot for {relative}"))?;
            if after == Kind::Skipped {
                return Err(skipped());
            }
            let after_state = stored_snapshot(dir, relative, after, true);
            if worktree_snapshot(root, relative) != after_state {
                return Err(format!(
                    "Cannot safely integrate {relative}: it changed after the worker checkpoint. The worker worktree was kept."
                ));
            }
            if before_state != after_state {
                changed.push(relative.clone());
            }
        } else if worktree_snapshot(root, relative) != before_state {
            return Err(format!(
                "Cannot safely integrate {relative}: its change was not attributed to this worker. The worker worktree was kept."
            ));
        }
    }
    Ok(changed)
}

fn git_text(root: &Path, args: &[&str]) -> Result<String, String> {
    Ok(String::from_utf8_lossy(&run_git(root, args)?)
        .trim()
        .to_string())
}

fn git_head(root: &Path) -> Result<String, String> {
    git_text(root, &["rev-parse", "--verify", "HEAD"])
}

/// The checkout directory's path inside its repository, ending in `/` or
/// empty at the top. `HEAD:<path>` names are relative to the repository.
fn repo_prefix(root: &Path) -> Result<String, String> {
    git_text(root, &["rev-parse", "--show-prefix"])
}

fn ensure_worker_head_unchanged(
    manifest: &Manifest,
    from_root: &Path,
    to_root: Option<&Path>,
) -> Result<String, String> {
    let worker_head = git_head(from_root)?;
    if let Some(base) = manifest.base_head.as_deref() {
        if worker_head != base {
            return Err("The worker branch moved while this task was running. The worker worktree was kept for manual review.".into());
        }
    } else if let Some(to_root) = to_root {
        if worker_head != git_head(to_root)? {
            return Err("The worker or lead branch moved while this task was running. The worker worktree was kept for manual review.".into());
        }
    }
    Ok(worker_head)
}

struct HeadTreeEntry {
    mode: String,
    oid: String,
    size: Option<u64>,
}

fn ls_tree_head_long(root: &Path, paths: &[&str]) -> HashMap<String, HeadTreeEntry> {
    let mut entries = HashMap::new();
    for chunk in chunk_paths(paths) {
        let mut args = Vec::with_capacity(5 + chunk.len());
        args.extend_from_slice(&["ls-tree", "-z", "-l", "HEAD", "--"]);
        args.extend_from_slice(chunk);
        let Ok(stdout) = run_git(root, &args) else {
            continue;
        };
        for record in stdout
            .split(|byte| *byte == 0)
            .filter(|row| !row.is_empty())
        {
            let Some(tab) = record.iter().position(|byte| *byte == b'\t') else {
                continue;
            };
            let Ok(meta) = std::str::from_utf8(&record[..tab]) else {
                continue;
            };
            let Ok(path) = String::from_utf8(record[tab + 1..].to_vec()) else {
                continue;
            };
            let mut fields = meta.split_whitespace();
            let (Some(mode), Some(_obj_type), Some(oid), Some(size)) =
                (fields.next(), fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            entries.insert(
                path,
                HeadTreeEntry {
                    mode: mode.to_string(),
                    oid: oid.to_string(),
                    size: size.parse::<u64>().ok(),
                },
            );
        }
    }
    entries
}

fn ls_tree_head_oids(root: &Path, paths: &[&str]) -> HashMap<String, String> {
    let mut oids = HashMap::new();
    for chunk in chunk_paths(paths) {
        let mut args = Vec::with_capacity(4 + chunk.len());
        args.extend_from_slice(&["ls-tree", "-z", "HEAD", "--"]);
        args.extend_from_slice(chunk);
        let Ok(stdout) = run_git(root, &args) else {
            continue;
        };
        for record in stdout
            .split(|byte| *byte == 0)
            .filter(|row| !row.is_empty())
        {
            let Some(tab) = record.iter().position(|byte| *byte == b'\t') else {
                continue;
            };
            let Ok(meta) = std::str::from_utf8(&record[..tab]) else {
                continue;
            };
            let Ok(path) = String::from_utf8(record[tab + 1..].to_vec()) else {
                continue;
            };
            let mut fields = meta.split_whitespace();
            let (Some(_mode), Some(_obj_type), Some(oid)) =
                (fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            oids.insert(path, oid.to_string());
        }
    }
    oids
}

fn diff_dirty_since_head(root: &Path, paths: &[&str]) -> HashSet<String> {
    let mut dirty = HashSet::new();
    for chunk in chunk_paths(paths) {
        let mut args = Vec::with_capacity(9 + chunk.len());
        args.extend_from_slice(&[
            "diff",
            "--relative",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--name-only",
            "-z",
            "HEAD",
            "--",
        ]);
        args.extend_from_slice(chunk);
        match run_git(root, &args) {
            Ok(stdout) => {
                for path in stdout
                    .split(|byte| *byte == 0)
                    .filter(|row| !row.is_empty())
                {
                    if let Ok(path) = String::from_utf8(path.to_vec()) {
                        dirty.insert(path);
                    }
                }
            }
            Err(_) => {
                for &path in chunk {
                    dirty.insert(path.to_string());
                }
            }
        }
    }
    dirty
}

struct HeadApplyCheck {
    lead_head_oids: HashMap<String, String>,
    lead_dirty: HashSet<String>,
    worker_head_oids: Option<HashMap<String, String>>,
}

impl HeadApplyCheck {
    fn build(from_root: &Path, to_root: &Path, same_head: bool, paths: &[&str]) -> Self {
        let lead_head_oids = ls_tree_head_oids(to_root, paths);
        let lead_dirty = diff_dirty_since_head(to_root, paths);
        let worker_head_oids = (!same_head).then(|| ls_tree_head_oids(from_root, paths));
        Self {
            lead_head_oids,
            lead_dirty,
            worker_head_oids,
        }
    }

    /// Whether Git sees the lead's file as HEAD has it. A clean file need not
    /// match a fresh checkout byte for byte: its line endings may predate the
    /// repository's conversion settings.
    fn unchanged_since_head(&self, relative: &str) -> bool {
        self.lead_head_oids.contains_key(relative) && !self.lead_dirty.contains(relative)
    }

    fn same_head_blob(&self, relative: &str) -> bool {
        match &self.worker_head_oids {
            None => true,
            Some(worker) => {
                matches!(
                    (worker.get(relative), self.lead_head_oids.get(relative)),
                    (Some(a), Some(b)) if a == b
                )
            }
        }
    }
}

#[cfg(test)]
fn unchanged_since_head(root: &Path, _prefix: &str, relative: &str) -> bool {
    HeadApplyCheck::build(root, root, true, &[relative]).unchanged_since_head(relative)
}

struct HeadBlobFetch<'a> {
    relative: &'a str,
    mode: &'a str,
    oid: &'a str,
    size: u64,
    blob: PathBuf,
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn parse_cat_file_batch<'a>(
    stdout: &'a [u8],
    sentinel: &str,
    items: &[&HeadBlobFetch<'_>],
) -> Option<Vec<&'a [u8]>> {
    let mut bodies = Vec::with_capacity(items.len());
    let mut pos = 0;
    for (index, item) in items.iter().enumerate() {
        let header = format!("{sentinel} {} blob {}\n", item.oid, item.size);
        if !stdout.get(pos..)?.starts_with(header.as_bytes()) {
            return None;
        }
        pos += header.len();
        if index + 1 < items.len() {
            let next = items[index + 1];
            let next_header = format!("\n{sentinel} {} blob {}\n", next.oid, next.size);
            let offset = find_subslice(&stdout[pos..], next_header.as_bytes())?;
            bodies.push(&stdout[pos..pos + offset]);
            pos += offset + 1;
        } else {
            let tail = stdout.get(pos..)?;
            let body = tail.strip_suffix(b"\n")?;
            bodies.push(body);
        }
    }
    Some(bodies)
}

fn write_head_blob(blob: &Path, mode: &str, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(blob, bytes).map_err(|e| e.to_string())?;
    if mode == "100755" {
        if let Some(current) = file_mode(blob) {
            // As Git does: executable for whoever may read it.
            set_file_mode(blob, Some(current | ((current & 0o444) >> 2)))?;
        }
    }
    Ok(())
}

/// Snapshot each path as a checkout of HEAD would write it, in batched
/// `ls-tree -z -l` and `cat-file --batch --filters` calls.
fn snapshot_head_files(
    dir: &Path,
    root: &Path,
    prefix: &str,
    paths: &[String],
) -> Result<Vec<(String, Kind)>, String> {
    let path_refs: Vec<&str> = paths.iter().map(String::as_str).collect();
    let head_entries = ls_tree_head_long(root, &path_refs);
    let files_dir = dir.join("files");

    let mut kinds = Vec::with_capacity(paths.len());
    let mut to_fetch = Vec::new();
    for relative in paths {
        let blob = blob_path(&files_dir, relative)?;
        if let Some(parent) = blob.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        // A stale blob would keep its old permissions.
        let _ = std::fs::remove_file(&blob);
        let Some(entry) = head_entries.get(relative) else {
            std::fs::write(&blob, []).map_err(|e| e.to_string())?;
            kinds.push((relative.clone(), Kind::Missing));
            continue;
        };
        // Symbolic links and submodules cannot be checkpointed.
        if entry.mode != "100644" && entry.mode != "100755" {
            kinds.push((relative.clone(), Kind::Skipped));
            continue;
        }
        let Some(size) = entry.size.filter(|size| *size <= MAX_TEXT_FILE_BYTES) else {
            kinds.push((relative.clone(), Kind::Skipped));
            continue;
        };
        to_fetch.push(HeadBlobFetch {
            relative: relative.as_str(),
            mode: entry.mode.as_str(),
            oid: entry.oid.as_str(),
            size,
            blob,
        });
        kinds.push((relative.clone(), Kind::Contents));
    }

    if to_fetch.is_empty() {
        return Ok(kinds);
    }

    let mut batch: Vec<&HeadBlobFetch<'_>> = Vec::new();
    let mut fallback: Vec<&HeadBlobFetch<'_>> = Vec::new();
    for item in &to_fetch {
        // Line-delimited `--batch` stdin cannot represent paths containing newlines.
        if prefix.contains(['\n', '\r']) || item.relative.contains(['\n', '\r']) {
            fallback.push(item);
        } else {
            batch.push(item);
        }
    }

    if !batch.is_empty() {
        let sentinel = format!("NATSU_CAT_{}", unique_id());
        let batch_arg = format!("--batch={sentinel} %(objectname) %(objecttype) %(objectsize)");
        let mut stdin = Vec::new();
        for item in &batch {
            stdin.extend_from_slice(item.oid.as_bytes());
            stdin.push(b' ');
            stdin.extend_from_slice(prefix.as_bytes());
            stdin.extend_from_slice(item.relative.as_bytes());
            stdin.push(b'\n');
        }
        // --filters applies a checkout's line-ending and smudge conversions, so
        // the snapshot matches the bytes in the lead's working tree.
        let batch_result = run_git_stdin(root, &["cat-file", &batch_arg, "--filters"], &stdin);
        let parsed = batch_result
            .as_ref()
            .ok()
            .and_then(|stdout| parse_cat_file_batch(stdout, &sentinel, &batch));
        if let Some(bodies) = parsed {
            for (item, body) in batch.iter().zip(bodies) {
                write_head_blob(&item.blob, item.mode, body)?;
            }
        } else {
            // Safe per-file fallback if an older Git binary rejects `--batch --filters`.
            fallback.extend(batch);
        }
    }

    for item in fallback {
        let object = format!("HEAD:{prefix}{}", item.relative);
        let bytes = run_git(root, &["cat-file", "--filters", &object])?;
        write_head_blob(&item.blob, item.mode, &bytes)?;
    }

    Ok(kinds)
}

fn snapshot_file(blob_root: &Path, root: &Path, relative: &str) -> Result<Kind, String> {
    let abs = root.join(relative);
    let blob = blob_path(blob_root, relative)?;
    if let Some(parent) = blob.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let meta = match std::fs::symlink_metadata(&abs) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            std::fs::write(blob, []).map_err(|e| e.to_string())?;
            return Ok(Kind::Missing);
        }
        Err(error) => return Err(error.to_string()),
    };
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > MAX_TEXT_FILE_BYTES {
        return Ok(Kind::Skipped);
    }
    let bytes = std::fs::read(&abs).map_err(|e| e.to_string())?;
    std::fs::write(&blob, bytes).map_err(|e| e.to_string())?;
    set_file_mode(&blob, file_mode(&abs))?;
    Ok(Kind::Contents)
}

fn stored_snapshot(dir: &Path, relative: &str, kind: Kind, after: bool) -> Snapshot {
    let blob_root = dir.join(if after { "after" } else { "files" });
    let blob = blob_path(&blob_root, relative).ok();
    let state = match kind {
        Kind::Missing => State::Missing,
        Kind::Skipped => State::Skipped,
        Kind::Contents => match blob.as_ref().and_then(|path| std::fs::read(path).ok()) {
            Some(bytes) => State::Contents(bytes),
            None => State::Missing,
        },
    };
    let mode = (kind == Kind::Contents)
        .then(|| blob.as_deref().and_then(file_mode))
        .flatten();
    (state, mode)
}

fn worktree_snapshot(root: &Path, relative: &str) -> Snapshot {
    let abs = root.join(relative);
    let state = match std::fs::symlink_metadata(&abs) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => State::Missing,
        Err(_) => State::Skipped,
        Ok(meta) if !meta.is_file() || meta.len() > MAX_TEXT_FILE_BYTES => State::Skipped,
        // An existing file that cannot be read is not a missing one.
        Ok(_) => std::fs::read(&abs).map_or(State::Skipped, State::Contents),
    };
    (state, file_mode(&abs))
}

/// Refuse a write whose folders cannot be created in `root`: every ancestor
/// of `relative` must be missing or a real folder.
fn ensure_parent_folders(root: &Path, relative: &str) -> Result<(), String> {
    let refuse = |what: &str| {
        Err(format!(
            "Cannot integrate {relative}: {what} in the lead checkout. The worker worktree was kept."
        ))
    };
    let parts: Vec<&str> = relative.split('/').collect();
    let mut current = root.to_path_buf();
    for (index, part) in parts.iter().enumerate().take(parts.len().saturating_sub(1)) {
        current.push(part);
        let ancestor = parts[..=index].join("/");
        match std::fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return refuse(&format!("{ancestor} is a symbolic link"));
            }
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return refuse(&format!("{ancestor} is a file, not a folder")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return refuse(&format!("{ancestor} cannot be read ({error})")),
        }
    }
    Ok(())
}

fn merge_file_mode(
    ours: Option<u32>,
    base: Option<u32>,
    theirs: Option<u32>,
) -> Option<Option<u32>> {
    if ours == theirs || ours == base {
        Some(theirs)
    } else if theirs == base {
        Some(ours)
    } else {
        None
    }
}

/// `git merge-file`: the merged bytes, or `None` on conflicting lines.
fn three_way_merge(
    root: &Path,
    ours: &[u8],
    base: &[u8],
    theirs: &[u8],
) -> Result<Option<Vec<u8>>, String> {
    let dir = tempfile::Builder::new()
        .prefix("natsu-merge-")
        .tempdir()
        .map_err(|e| e.to_string())?;
    let paths = ["ours", "base", "theirs"].map(|name| dir.path().join(name));
    for (path, bytes) in paths.iter().zip([ours, base, theirs]) {
        std::fs::write(path, bytes).map_err(|e| e.to_string())?;
    }
    let names = paths
        .each_ref()
        .map(|path| path.to_string_lossy().into_owned());
    let output = super::git_command(root, &["merge-file", "-p", &names[0], &names[1], &names[2]])
        .output()
        .map_err(|e| e.to_string())?;
    match output.status.code() {
        Some(0) => Ok(Some(output.stdout)),
        Some(code) if code > 0 => Ok(None),
        _ => Err(String::from_utf8_lossy(&output.stderr).trim().to_string()),
    }
}

fn write_state(root: &Path, relative: &str, state: State, mode: Option<u32>) -> Result<(), String> {
    let relative = repo_relative(relative)?;
    if path_contains_symlink(root, &relative) {
        return Err(format!("Cannot write through symbolic link {relative}"));
    }
    let path = root.join(&relative);
    match state {
        State::Contents(bytes) => {
            if path.is_dir() {
                return Err(format!("{} is a directory", path.display()));
            }
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
            set_file_mode(&path, mode)
        }
        State::Missing if path.is_dir() => Err(format!("{} is a directory", path.display())),
        State::Missing => match std::fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
            _ => Ok(()),
        },
        State::Skipped => Err(format!("Cannot write unsupported file {relative}")),
    }
}

#[cfg(unix)]
fn set_file_mode(path: &Path, mode: Option<u32>) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    if let Some(mode) = mode {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn set_file_mode(_path: &Path, _mode: Option<u32>) -> Result<(), String> {
    Ok(())
}

/// `C:` and longer: a Windows drive prefix.
fn has_drive(part: &str) -> bool {
    let bytes = part.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// A project-relative path with `/` that cannot leave the checkout or reach
/// its `.git`. On Windows a drive-relative `C:x` is refused too.
fn repo_relative(relative: &str) -> Result<String, String> {
    let relative = relative.replace('\\', "/");
    if relative.is_empty()
        || relative.starts_with('/')
        || relative.contains('\0')
        || Path::new(&relative).is_absolute()
        || Path::new(&relative)
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
        || (cfg!(windows) && has_drive(&relative))
        || relative.split('/').any(|part| {
            part.is_empty() || part == "." || part == ".." || part.eq_ignore_ascii_case(".git")
        })
    {
        return Err(format!("Invalid path {relative}"));
    }
    Ok(relative)
}

fn blob_path(blob_root: &Path, relative: &str) -> Result<PathBuf, String> {
    Ok(blob_root.join(repo_relative(relative)?))
}

/// Whether two checkouts are the same folder, however spelled: a canonical
/// `\\?\C:\x` and a plain `c:\x\` compare equal.
fn same_cwd(saved: &str, cwd: &str) -> bool {
    match (project_root(saved), project_root(cwd)) {
        (Ok(left), Ok(right)) => {
            let spelled = |root: PathBuf| {
                std::fs::canonicalize(&root)
                    .unwrap_or(root)
                    .to_string_lossy()
                    .into_owned()
            };
            crate::swarm::paths::same_checkout(&spelled(left), &spelled(right))
        }
        _ => false,
    }
}

fn read_manifest(dir: &Path) -> Result<Option<Manifest>, String> {
    let path = dir.join("manifest.json");
    if !path.is_file() {
        return Ok(None);
    }
    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|e| e.to_string())
}

fn write_manifest(dir: &Path, manifest: &Manifest) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let tmp = dir.join("manifest.json.tmp");
    let bytes = serde_json::to_vec_pretty(manifest).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(tmp, dir.join("manifest.json")).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests;
