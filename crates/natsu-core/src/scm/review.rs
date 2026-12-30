//! The working-tree and commit reads behind the unified review, and partial
//! staging. Ported from fs.rs `git_file_diff_for`, `git_commit_files_for`,
//! `git_commit_file_diff_for` and `git_stage_contents_for`.
use super::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    io::Write,
    path::Path,
    process::Stdio,
};

/// fs.rs `MAX_TEXT_FILE_BYTES`: larger sides show as too large to diff.
pub const MAX_TEXT_FILE_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct FileDiff {
    pub path: String,
    pub relative: String,
    pub status: String,
    pub original: String,
    pub current: String,
    pub binary: bool,
    pub too_large: bool,
}

/// Pick the editor baseline for one file. Only a staged-only change uses
/// HEAD. Mixed changes compare the working copy with the index.
pub fn editor_staged_only(cwd: &Path, relative: &str) -> Result<bool, String> {
    if remote_workspace::is_remote(cwd) {
        return Ok(diff_files(cwd)?
            .files
            .iter()
            .any(|f| f.relative == relative && f.staged && !f.unstaged));
    }
    let root = expand_home(cwd);
    let path = resolve_repo_path(&root, relative)?;
    let status = git_output(
        &root,
        &[
            "--literal-pathspecs",
            "status",
            "--porcelain=v1",
            "-z",
            "--no-renames",
            "--untracked-files=no",
            "--",
            &path,
        ],
    )
    .ok_or("Could not read Git status")?;
    Ok(matches!(
        status.as_slice(),
        [b'M' | b'A' | b'D' | b'T', b' ', ..]
    ))
}

/// Changed files and counts, without the branch and upstream reads.
pub fn diff_files(cwd: &Path) -> Result<DiffIndex, String> {
    if remote_workspace::is_remote(cwd) {
        return remote_workspace::command("git_diff_files", json!({"cwd":cwd}));
    }
    Ok(diff_index_with(&expand_home(cwd), false))
}

/// Revalidate the review's file list without computing every file's line
/// counts or querying remotes. Loaded diffs supply their own exact counts.
pub fn review_index(cwd: &Path, previous: Option<&DiffIndex>) -> Result<DiffIndex, String> {
    if remote_workspace::is_remote(cwd) {
        return diff_files(cwd);
    }
    let root = expand_home(cwd);
    let status = git_run(
        &root,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--no-renames",
            "--",
            ".",
        ],
    )
    .ok_or_else(|| "Could not read Git status".to_string())?;
    let prefix = git_stdout(&root, &["rev-parse", "--show-prefix"]).unwrap_or_default();
    let previous: HashMap<_, _> = previous
        .into_iter()
        .flat_map(|i| &i.files)
        .map(|f| (f.relative.as_str(), f))
        .collect();
    let mut files = Vec::new();
    for record in status.split('\0').filter(|r| !r.is_empty()) {
        let bytes = record.as_bytes();
        if bytes.len() < 4 {
            continue;
        }
        let Some(relative) = record[3..].strip_prefix(&prefix) else {
            continue;
        };
        let untracked = &bytes[..2] == b"??";
        let (x, y) = (bytes[0], bytes[1]);
        let old = previous.get(relative);
        files.push(ChangedFile {
            path: path_to_js(&root.join(relative)),
            relative: relative.to_string(),
            status: if untracked {
                "untracked"
            } else if x == b'D' || y == b'D' {
                "deleted"
            } else if x == b'A' {
                "added"
            } else {
                "modified"
            }
            .into(),
            additions: old.map_or(0, |f| f.additions),
            deletions: old.map_or(0, |f| f.deletions),
            staged: !untracked && x != b' ',
            unstaged: untracked || y != b' ',
        });
    }
    files.sort_by(|a, b| a.relative.cmp(&b.relative));
    Ok(DiffIndex {
        head: git_stdout(&root, &["rev-parse", "HEAD"]),
        files,
        ..Default::default()
    })
}

/// The inputs to one diff, without reading its contents. Index object IDs
/// invalidate only the affected paths; disk metadata also catches edits that
/// leave Git's status and line counts unchanged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDiffVersion {
    index: String,
    head: Option<String>,
    disk: Option<DiskVersion>,
}

#[cfg(test)]
impl FileDiffVersion {
    pub(super) fn index(&self) -> &str {
        &self.index
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DiskVersion {
    len: u64,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
    identity: Option<(u64, u64, i64, i64)>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoteDiskVersion {
    len: u64,
    modified_ns: Option<String>,
    created_ns: Option<String>,
    dev: Option<u64>,
    ino: Option<u64>,
    ctime: Option<i64>,
    ctime_nsec: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoteFileDiffVersion {
    index: String,
    head: Option<String>,
    disk: Option<RemoteDiskVersion>,
}

fn system_time_from_unix_ns(ns: &str) -> Option<SystemTime> {
    let ns: i128 = ns.parse().ok()?;
    if ns >= 0 {
        let secs = u64::try_from(ns / 1_000_000_000).ok()?;
        let nanos = (ns % 1_000_000_000) as u32;
        UNIX_EPOCH.checked_add(std::time::Duration::new(secs, nanos))
    } else {
        let abs = ns.checked_neg()?;
        let secs = u64::try_from(abs / 1_000_000_000).ok()?;
        let nanos = (abs % 1_000_000_000) as u32;
        UNIX_EPOCH.checked_sub(std::time::Duration::new(secs, nanos))
    }
}

impl From<RemoteFileDiffVersion> for FileDiffVersion {
    fn from(remote: RemoteFileDiffVersion) -> Self {
        Self {
            index: remote.index,
            head: remote.head,
            disk: remote.disk.map(|disk| DiskVersion {
                len: disk.len,
                modified: disk
                    .modified_ns
                    .as_deref()
                    .and_then(system_time_from_unix_ns),
                created: disk
                    .created_ns
                    .as_deref()
                    .and_then(system_time_from_unix_ns),
                identity: match (disk.dev, disk.ino, disk.ctime, disk.ctime_nsec) {
                    (Some(dev), Some(ino), Some(ctime), Some(ctime_nsec)) => {
                        Some((dev, ino, ctime, ctime_nsec))
                    }
                    _ => None,
                },
            }),
        }
    }
}

/// The most files the host accepts in one request (`MAX_DIFF_VERSION_FILES` in
/// `host/workspace.ts`).
pub(super) const REMOTE_VERSION_FILES: usize = 1000;

type RemoteRequest<'a> =
    &'a mut dyn FnMut(&str, serde_json::Value) -> Result<serde_json::Value, String>;

pub(super) fn remote_file_diff_versions(
    cwd: &Path,
    snapshot: &DiffIndex,
    request: RemoteRequest,
) -> Result<HashMap<String, FileDiffVersion>, String> {
    let mut versions = HashMap::new();
    for files in snapshot.files.chunks(REMOTE_VERSION_FILES) {
        let raw = match request(
            "git_file_diff_versions",
            json!({
                "cwd": cwd,
                "head": snapshot.head,
                "files": files
                    .iter()
                    .map(|file| {
                        json!({
                            "relative": file.relative,
                            "staged": file.staged,
                            "unstaged": file.unstaged,
                        })
                    })
                    .collect::<Vec<_>>(),
            }),
        ) {
            Err(error) if remote_workspace::is_outdated(&error) => {
                return remote_diff_fingerprints(cwd, snapshot, request);
            }
            raw => raw?,
        };
        let mut parsed: HashMap<String, RemoteFileDiffVersion> = serde_json::from_value(raw)
            .map_err(|error| format!("Invalid remote workspace response: {error}"))?;
        for file in files {
            for (side, _) in changed_sides(file) {
                let key = format!("{side}:{}", file.relative);
                let version = parsed.remove(&key).ok_or_else(|| {
                    format!("Invalid remote workspace response: no version for {key}")
                })?;
                versions.insert(key, version.into());
            }
        }
    }
    Ok(versions)
}

fn changed_sides(file: &ChangedFile) -> impl Iterator<Item = (&'static str, bool)> {
    [
        file.staged.then_some(("staged", true)),
        file.unstaged.then_some(("unstaged", false)),
    ]
    .into_iter()
    .flatten()
}

/// Versions from a host without `git_file_diff_versions`, which exposes no
/// index object IDs. Fingerprint the bounded diff contents so equal line counts
/// cannot hide an external host edit.
fn remote_diff_fingerprints(
    cwd: &Path,
    snapshot: &DiffIndex,
    request: RemoteRequest,
) -> Result<HashMap<String, FileDiffVersion>, String> {
    use sha2::{Digest, Sha256};
    let mut versions = HashMap::new();
    for file in &snapshot.files {
        for (side, staged) in changed_sides(file) {
            let diff = request(
                "git_file_diff",
                json!({"cwd":cwd,"relative":file.relative,"staged":staged}),
            )?;
            let bytes = serde_json::to_vec(&diff).map_err(|error| error.to_string())?;
            versions.insert(
                format!("{side}:{}", file.relative),
                FileDiffVersion {
                    index: format!("{:x}", Sha256::digest(bytes)),
                    head: snapshot.head.clone(),
                    disk: None,
                },
            );
        }
    }
    Ok(versions)
}

/// Conservative per-batch limits for `git --literal-pathspecs ls-files --stage -z -- <paths>`.
/// Keeps command lines well under Windows' 32 KiB `CreateProcess` limit and Unix `ARG_MAX`.
pub(super) const LS_FILES_BATCH_MAX_PATHS: usize = 256;
pub(super) const LS_FILES_BATCH_MAX_BYTES: usize = 16 * 1024;
const LS_FILES_PREFIX: &[&str] = &["--literal-pathspecs", "ls-files", "--stage", "-z", "--"];

pub(super) fn batch_ls_files_paths<'a>(
    paths: &'a [&'a str],
    max_paths: usize,
    max_bytes: usize,
) -> Vec<&'a [&'a str]> {
    let max_paths = max_paths.max(1);
    let mut batches = Vec::new();
    let mut start = 0;
    while start < paths.len() {
        let mut end = start;
        let mut bytes = 0usize;
        while end < paths.len() && end - start < max_paths {
            // Reserve 4 bytes per argument for quoting/separator overhead on Windows
            // and NUL termination on Unix.
            let cost = paths[end].len().saturating_add(4);
            if end > start && bytes.saturating_add(cost) > max_bytes {
                break;
            }
            bytes = bytes.saturating_add(cost);
            end += 1;
        }
        batches.push(&paths[start..end]);
        start = end;
    }
    batches
}

pub fn file_diff_versions(
    cwd: &Path,
    snapshot: &DiffIndex,
) -> Result<HashMap<String, FileDiffVersion>, String> {
    if remote_workspace::is_remote(cwd) {
        return remote_file_diff_versions(cwd, snapshot, &mut remote_workspace::run_remote_command);
    }
    if snapshot.files.is_empty() {
        return Ok(HashMap::new());
    }
    let root = expand_home(cwd);
    let mut seen = HashSet::with_capacity(snapshot.files.len());
    let paths: Vec<&str> = snapshot
        .files
        .iter()
        .map(|file| file.relative.as_str())
        .filter(|path| !path.is_empty() && seen.insert(*path))
        .collect();
    let mut index: HashMap<String, String> = HashMap::with_capacity(paths.len());
    for batch in batch_ls_files_paths(&paths, LS_FILES_BATCH_MAX_PATHS, LS_FILES_BATCH_MAX_BYTES) {
        let mut args = Vec::with_capacity(LS_FILES_PREFIX.len() + batch.len());
        args.extend_from_slice(LS_FILES_PREFIX);
        args.extend_from_slice(batch);
        let listing =
            git_run(&root, &args).ok_or_else(|| "Could not read Git index versions".to_string())?;
        for record in listing.split('\0') {
            if let Some((version, path)) = record.split_once('\t') {
                let entry = index.entry(path.to_string()).or_default();
                entry.push_str(version);
                entry.push('\n');
            }
        }
    }
    let mut versions = HashMap::new();
    for file in &snapshot.files {
        let indexed = index
            .get(file.relative.as_str())
            .cloned()
            .unwrap_or_default();
        if file.staged {
            versions.insert(
                format!("staged:{}", file.relative),
                FileDiffVersion {
                    index: indexed.clone(),
                    head: snapshot.head.clone(),
                    disk: None,
                },
            );
        }
        if file.unstaged {
            let disk = match std::fs::metadata(root.join(&file.relative)) {
                Ok(meta) => Some(DiskVersion {
                    len: meta.len(),
                    modified: meta.modified().ok(),
                    created: meta.created().ok(),
                    identity: {
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::MetadataExt;
                            Some((meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()))
                        }
                        #[cfg(not(unix))]
                        {
                            None
                        }
                    },
                }),
                Err(error) if error.kind() == ErrorKind::NotFound => None,
                Err(error) => return Err(error.to_string()),
            };
            versions.insert(
                format!("unstaged:{}", file.relative),
                FileDiffVersion {
                    index: indexed,
                    head: None,
                    disk,
                },
            );
        }
    }
    Ok(versions)
}

/// One file's index or HEAD side against its other side. `staged` compares
/// HEAD with the index; otherwise the index with the working tree.
pub fn file_diff(cwd: &Path, relative: &str, staged: bool) -> Result<FileDiff, String> {
    if remote_workspace::is_remote(cwd) {
        return remote_workspace::command(
            "git_file_diff",
            json!({"cwd":cwd,"relative":relative,"staged":staged}),
        );
    }
    let root = expand_home(cwd);
    let relative = resolve_repo_path(&root, relative)?;
    let abs = root.join(&relative);
    if !git_is_work_tree(&root) {
        return Err("Not a git repository".into());
    }
    let prefix = git_stdout(&root, &["rev-parse", "--show-prefix"]).unwrap_or_default();
    let index_spec = format!(":{prefix}{relative}");
    let (original, current) = if staged {
        let head_spec = format!("HEAD:{prefix}{relative}");
        (git_blob(&root, &head_spec), git_blob(&root, &index_spec))
    } else {
        let current = abs
            .is_file()
            .then(|| std::fs::read(&abs).unwrap_or_default());
        (git_blob(&root, &index_spec), current)
    };
    let status = match (original.is_some(), current.is_some()) {
        (false, true) if staged => "added",
        (false, true) => "untracked",
        (true, false) => "deleted",
        _ => "modified",
    };
    Ok(text_diff(
        path_to_js(&abs),
        relative,
        status,
        original.unwrap_or_default(),
        current.unwrap_or_default(),
    ))
}

/// The files a commit changed, against its first parent (or nothing).
pub fn commit_files(cwd: &Path, sha: &str) -> Result<Vec<ChangedFile>, String> {
    if remote_workspace::is_remote(cwd) {
        return remote_workspace::command("git_commit_files", json!({"cwd":cwd,"sha":sha}));
    }
    let root = expand_home(cwd);
    if !git_is_work_tree(&root) {
        return Err("Not a git repository".into());
    }
    let sha = peel_commit(&root, sha)?;
    let mut files: HashMap<String, FileAcc> = HashMap::new();
    let mut statuses: HashMap<String, &'static str> = HashMap::new();
    let tree = |kind: &str| {
        git_run(
            &root,
            &[
                "diff-tree",
                "-z",
                "--no-commit-id",
                "-r",
                "--root",
                "--no-renames",
                kind,
                &sha,
            ],
        )
    };
    if let Some(text) = tree("--numstat") {
        add_numstat_map(&text, &mut files);
    }
    if let Some(names) = tree("--name-status") {
        add_name_status(&names, &mut statuses);
    }
    let mut out = Vec::with_capacity(files.len().max(statuses.len()));
    let mut seen = HashSet::new();
    let file = |relative: String, status: &str, additions, deletions| ChangedFile {
        path: path_to_js(&root.join(&relative)),
        relative,
        status: status.to_string(),
        additions,
        deletions,
        staged: false,
        unstaged: false,
    };
    for (relative, acc) in files {
        seen.insert(relative.clone());
        let status = statuses.get(&relative).copied().unwrap_or("modified");
        out.push(file(relative, status, acc.additions, acc.deletions));
    }
    for (relative, status) in statuses {
        if !seen.contains(&relative) {
            out.push(file(relative, status, 0, 0));
        }
    }
    out.sort_by(|a, b| a.relative.cmp(&b.relative));
    Ok(out)
}

/// One file in a commit against its first parent.
pub fn commit_file_diff(cwd: &Path, sha: &str, relative: &str) -> Result<FileDiff, String> {
    if remote_workspace::is_remote(cwd) {
        return remote_workspace::command(
            "git_commit_file_diff",
            json!({"cwd":cwd,"sha":sha,"relative":relative}),
        );
    }
    let root = expand_home(cwd);
    let relative = resolve_repo_path(&root, relative)?;
    if !git_is_work_tree(&root) {
        return Err("Not a git repository".into());
    }
    let sha = peel_commit(&root, sha)?;
    let parent = git_stdout(&root, &["rev-parse", "--verify", &format!("{sha}^")]);
    let original = parent
        .and_then(|parent| git_blob(&root, &format!("{parent}:{relative}")))
        .unwrap_or_default();
    let current = git_blob(&root, &format!("{sha}:{relative}")).unwrap_or_default();
    let status = if original.is_empty() && !current.is_empty() {
        "added"
    } else if !original.is_empty() && current.is_empty() {
        "deleted"
    } else {
        "modified"
    };
    Ok(text_diff(
        path_to_js(&root.join(&relative)),
        relative,
        status,
        original,
        current,
    ))
}

/// Writes `contents` as the file's index entry, keeping its mode: stages a
/// single hunk without touching the working tree.
pub fn stage_contents(cwd: &Path, relative: &str, contents: &[u8]) -> Result<(), String> {
    if remote_workspace::is_remote(cwd) {
        let contents = std::str::from_utf8(contents).map_err(|_| "File is not valid UTF-8.")?;
        return remote_workspace::command(
            "git_stage_contents",
            json!({"cwd":cwd,"relative":relative,"contents":contents}),
        );
    }
    let root = expand_home(cwd);
    let relative = resolve_repo_path(&root, relative)?;
    if contents.len() as u64 > MAX_TEXT_FILE_BYTES {
        return Err("File too large".into());
    }
    let hash = hash_object(&root, &relative, contents)?;
    let mode = index_mode(&root, &relative).unwrap_or_else(|| "100644".into());
    git_checked(
        &root,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &mode,
            &hash,
            &relative,
        ],
    )
}

fn text_diff(
    path: String,
    relative: String,
    status: &str,
    original: Vec<u8>,
    current: Vec<u8>,
) -> FileDiff {
    let binary = original.contains(&0) || current.contains(&0);
    let too_large =
        original.len() as u64 > MAX_TEXT_FILE_BYTES || current.len() as u64 > MAX_TEXT_FILE_BYTES;
    let (original, current) = if binary || too_large {
        (String::new(), String::new())
    } else {
        (
            String::from_utf8_lossy(&original).into_owned(),
            String::from_utf8_lossy(&current).into_owned(),
        )
    };
    FileDiff {
        path,
        relative,
        status: status.into(),
        original,
        current,
        binary,
        too_large,
    }
}
fn git_blob(root: &Path, spec: &str) -> Option<Vec<u8>> {
    git_output(root, &["cat-file", "-p", spec])
}
fn peel_commit(root: &Path, spec: &str) -> Result<String, String> {
    let spec = spec.trim();
    if spec.len() < 4 || spec.len() > 40 || !spec.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid commit".into());
    }
    git_stdout(
        root,
        &["rev-parse", "--verify", &format!("{spec}^{{commit}}")],
    )
    .ok_or_else(|| "Unknown commit".into())
}
fn index_mode(root: &Path, relative: &str) -> Option<String> {
    let out = git_run(root, &["ls-files", "--stage", "--", relative])?;
    let mode = out.lines().next()?.split_whitespace().next()?;
    (mode.len() == 6 && mode.bytes().all(|b| b.is_ascii_digit())).then(|| mode.to_string())
}
fn hash_object(root: &Path, relative: &str, contents: &[u8]) -> Result<String, String> {
    let mut command = git_cmd();
    command
        .arg("--no-pager")
        .arg("-C")
        .arg(root)
        .args(["hash-object", "-w", "--path", relative, "--stdin"])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    crate::process::configure_child(&mut command);
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "hash-object stdin".to_string())?;
    stdin.write_all(contents).map_err(|e| e.to_string())?;
    drop(stdin);
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err([stderr.trim(), stdout.trim()]
            .into_iter()
            .find(|m| !m.is_empty())
            .unwrap_or("git hash-object failed")
            .to_string());
    }
    let hash = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if hash.len() != 40 && hash.len() != 64 {
        return Err("git hash-object returned an invalid hash".into());
    }
    Ok(hash)
}
