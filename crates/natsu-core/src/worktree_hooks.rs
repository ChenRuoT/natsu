//! Repo-tracked `.natsu/worktree.json` lifecycle hooks, `.worktreeinclude`
//! fallback copy lists, directory linking (Windows junctions / Unix symlinks),
//! repository trust verification, and bounded-timeout hook execution.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashMap},
    io::Read,
    path::{Component, Path},
    process::{Command, Stdio},
    sync::{OnceLock, RwLock},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub const CONFIG_RELATIVE_PATH: &str = ".natsu/worktree.json";
pub const INCLUDE_RELATIVE_PATH: &str = ".worktreeinclude";
pub const DEFAULT_TIMEOUT_SECS: u64 = 120;
pub const MAX_TIMEOUT_SECS: u64 = 600;
const MAX_CAPTURE_BYTES: usize = 65_536;

fn default_wait_for_setup() -> bool {
    true
}

fn default_timeout_secs() -> u64 {
    DEFAULT_TIMEOUT_SECS
}

/// Repo-tracked `.natsu/worktree.json` schema shared with `host/`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WorktreeConfig {
    pub copy_paths: Vec<String>,
    pub link_paths: Vec<String>,
    pub setup: Vec<String>,
    #[serde(default = "default_wait_for_setup")]
    pub wait_for_setup: bool,
    pub cleanup: Vec<String>,
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
}

impl Default for WorktreeConfig {
    fn default() -> Self {
        Self {
            copy_paths: Vec::new(),
            link_paths: Vec::new(),
            setup: Vec::new(),
            wait_for_setup: default_wait_for_setup(),
            cleanup: Vec::new(),
            timeout_secs: default_timeout_secs(),
        }
    }
}

impl WorktreeConfig {
    pub fn has_hooks(&self) -> bool {
        !self.setup.is_empty() || !self.cleanup.is_empty()
    }

    pub fn effective_timeout(&self) -> Duration {
        Duration::from_secs(self.timeout_secs.clamp(1, MAX_TIMEOUT_SECS))
    }

    /// SHA-256 hex digest of the canonical hook commands (`setup` and `cleanup`).
    /// Must match `host/worktree-hooks.ts` byte-for-byte.
    pub fn hook_content_hash(&self) -> String {
        #[derive(Serialize)]
        struct Payload<'a> {
            setup: &'a [String],
            cleanup: &'a [String],
        }
        let json = serde_json::to_string(&Payload {
            setup: &self.setup,
            cleanup: &self.cleanup,
        })
        .unwrap_or_default();
        let digest = Sha256::digest(json.as_bytes());
        hex_encode(&digest)
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Persisted trust approval for a repository's `.natsu/worktree.json` hooks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookTrustRecord {
    pub hash: String,
    pub approved_at: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TrustStatus {
    NoHooks,
    Trusted,
    Untrusted,
    Modified,
}

/// Loaded configuration combining `.natsu/worktree.json` (authoritative) and
/// optional `.worktreeinclude` fallback copy paths.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedWorktreeConfig {
    pub has_json_config: bool,
    pub has_worktree_include: bool,
    pub config: WorktreeConfig,
    /// Deduplicated, validated copy paths (`copyPaths` plus `.worktreeinclude`
    /// entries not already covered by `copyPaths` or `linkPaths`).
    pub effective_copy_paths: Vec<String>,
    /// Validated link paths from `.natsu/worktree.json`.
    pub effective_link_paths: Vec<String>,
}

/// Output captured from a single hook command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookCommandOutput {
    pub command: String,
    pub success: bool,
    pub timed_out: bool,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// Latest execution status recorded for a repository's worktree hooks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookStatusSnapshot {
    pub worktree_path: String,
    pub phase: String,
    pub running: bool,
    pub skipped_untrusted: bool,
    pub copied_paths: Vec<String>,
    pub linked_paths: Vec<String>,
    pub outputs: Vec<HookCommandOutput>,
    pub error: Option<String>,
    pub updated_at: u64,
}

/// UI-friendly inspection result for GPUI Settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeHookInspection {
    pub repo_key: String,
    pub has_json_config: bool,
    pub has_worktree_include: bool,
    pub config: WorktreeConfig,
    pub effective_copy_paths: Vec<String>,
    pub effective_link_paths: Vec<String>,
    pub hook_hash: String,
    pub trust_status: TrustStatus,
    pub config_error: Option<String>,
    pub latest_status: Option<HookStatusSnapshot>,
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn trust_store() -> &'static RwLock<HashMap<String, HookTrustRecord>> {
    static STORE: OnceLock<RwLock<HashMap<String, HookTrustRecord>>> = OnceLock::new();
    STORE.get_or_init(Default::default)
}

fn status_store() -> &'static RwLock<HashMap<String, HookStatusSnapshot>> {
    static STORE: OnceLock<RwLock<HashMap<String, HookStatusSnapshot>>> = OnceLock::new();
    STORE.get_or_init(Default::default)
}

/// Canonical repository key used to index trust records and status snapshots.
pub fn canonical_repo_key(repo_root: &Path) -> String {
    if crate::files::remote::is_remote(repo_root) {
        return crate::files::path_key(&repo_root.to_string_lossy());
    }
    let canonical = repo_root
        .canonicalize()
        .unwrap_or_else(|_| repo_root.to_path_buf());
    crate::files::path_key(&canonical.to_string_lossy())
}

/// Sync persisted trust records from GPUI `Preferences` into `natsu-core`.
pub fn sync_trust_records(records: &HashMap<String, HookTrustRecord>) {
    if let Ok(mut guard) = trust_store().write() {
        *guard = records.clone();
    }
}

/// Approve a specific hook hash for a repository key in memory.
pub fn set_trusted_hash(repo_key: &str, hash: &str) -> HookTrustRecord {
    let record = HookTrustRecord {
        hash: hash.to_owned(),
        approved_at: now_epoch_secs(),
    };
    if let Ok(mut guard) = trust_store().write() {
        guard.insert(repo_key.to_owned(), record.clone());
    }
    record
}

/// Revoke trust for a repository key in memory.
pub fn revoke_trust(repo_key: &str) {
    if let Ok(mut guard) = trust_store().write() {
        guard.remove(repo_key);
    }
}

/// Return the currently trusted hook hash for `repo_root`, if any.
pub fn trusted_hash(repo_root: &Path) -> Option<String> {
    let key = canonical_repo_key(repo_root);
    trust_store()
        .read()
        .ok()
        .and_then(|guard| guard.get(&key).map(|r| r.hash.clone()))
}

pub fn trust_status_for(repo_key: &str, config: &WorktreeConfig) -> TrustStatus {
    if !config.has_hooks() {
        return TrustStatus::NoHooks;
    }
    let hash = config.hook_content_hash();
    let stored = trust_store()
        .read()
        .ok()
        .and_then(|guard| guard.get(repo_key).cloned());
    match stored {
        Some(record) if record.hash == hash => TrustStatus::Trusted,
        Some(_) => TrustStatus::Modified,
        None => TrustStatus::Untrusted,
    }
}

pub fn is_trusted(repo_root: &Path, config: &WorktreeConfig) -> bool {
    if !config.has_hooks() {
        return true;
    }
    trust_status_for(&canonical_repo_key(repo_root), config) == TrustStatus::Trusted
}

pub fn record_status(repo_key: &str, snapshot: HookStatusSnapshot) {
    if let Ok(mut guard) = status_store().write() {
        guard.insert(repo_key.to_owned(), snapshot);
    }
}

pub fn latest_status(repo_root: &Path) -> Option<HookStatusSnapshot> {
    let key = canonical_repo_key(repo_root);
    status_store()
        .read()
        .ok()
        .and_then(|guard| guard.get(&key).cloned())
}

/// Validate a relative path entry from `.natsu/worktree.json` or `.worktreeinclude`.
/// Rejects empty strings, NUL bytes, absolute paths, Windows drive letters,
/// `..` traversal, and `.git` paths.
pub fn validate_relative_path(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Worktree path entry cannot be empty".into());
    }
    if trimmed.contains('\0') {
        return Err("Worktree path entry cannot contain NUL bytes".into());
    }
    let normalized = trimmed.replace('\\', "/");
    if normalized.starts_with('/') {
        return Err(format!(
            "Worktree path must be relative to the repository root: {raw}"
        ));
    }
    // Reject Windows drive prefixes like C:foo or C:/foo on every platform.
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(format!(
            "Worktree path must be relative to the repository root: {raw}"
        ));
    }
    let mut parts: Vec<&str> = Vec::new();
    for segment in normalized.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return Err(format!(
                "Worktree path cannot traverse outside the repository: {raw}"
            ));
        }
        parts.push(segment);
    }
    if parts.is_empty() {
        return Err(format!(
            "Worktree path cannot be the repository root: {raw}"
        ));
    }
    if parts[0].eq_ignore_ascii_case(".git") {
        return Err(format!("Worktree path cannot target .git metadata: {raw}"));
    }
    // Double-check with std::path::Path components.
    let rel = parts.join("/");
    for comp in Path::new(&rel).components() {
        if !matches!(comp, Component::Normal(_)) {
            return Err(format!("Invalid relative worktree path: {raw}"));
        }
    }
    Ok(rel)
}

/// Parse `.worktreeinclude` lines (ignoring blank lines and `#` comments).
pub fn parse_worktree_include(content: &str) -> Result<Vec<String>, String> {
    let mut paths = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let validated = validate_relative_path(trimmed)?;
        if !paths.contains(&validated) {
            paths.push(validated);
        }
    }
    Ok(paths)
}

/// Load and validate `.natsu/worktree.json` and optional `.worktreeinclude` from `repo_root`.
pub fn load_config(repo_root: &Path) -> Result<LoadedWorktreeConfig, String> {
    let json_path = repo_root.join(".natsu").join("worktree.json");
    let include_path = repo_root.join(INCLUDE_RELATIVE_PATH);

    let (has_json_config, config) = if json_path.is_file() {
        let raw = std::fs::read_to_string(&json_path)
            .map_err(|e| format!("Failed to read {CONFIG_RELATIVE_PATH}: {e}"))?;
        let parsed: WorktreeConfig = serde_json::from_str(&raw)
            .map_err(|e| format!("Invalid {CONFIG_RELATIVE_PATH}: {e}"))?;
        (true, parsed)
    } else {
        (false, WorktreeConfig::default())
    };

    let (has_worktree_include, include_paths) = if include_path.is_file() {
        let raw = std::fs::read_to_string(&include_path)
            .map_err(|e| format!("Failed to read {INCLUDE_RELATIVE_PATH}: {e}"))?;
        (true, parse_worktree_include(&raw)?)
    } else {
        (false, Vec::new())
    };

    let mut effective_link_paths = Vec::new();
    let mut link_set = BTreeSet::new();
    for raw in &config.link_paths {
        let validated = validate_relative_path(raw)?;
        if link_set.insert(validated.clone()) {
            effective_link_paths.push(validated);
        }
    }

    let mut effective_copy_paths = Vec::new();
    let mut copy_set = BTreeSet::new();
    for raw in &config.copy_paths {
        let validated = validate_relative_path(raw)?;
        if !link_set.contains(&validated) && copy_set.insert(validated.clone()) {
            effective_copy_paths.push(validated);
        }
    }
    // `.worktreeinclude` acts as a fallback copy list while `.natsu/worktree.json` is authoritative.
    for path in include_paths {
        if !link_set.contains(&path) && copy_set.insert(path.clone()) {
            effective_copy_paths.push(path);
        }
    }

    Ok(LoadedWorktreeConfig {
        has_json_config,
        has_worktree_include,
        config,
        effective_copy_paths,
        effective_link_paths,
    })
}

/// Inspect a repository's worktree hook config, trust status, and latest execution status.
pub fn inspect_repo(repo_root: &Path) -> WorktreeHookInspection {
    let repo_key = canonical_repo_key(repo_root);
    let latest = latest_status(repo_root);
    if crate::files::remote::is_remote(repo_root) {
        return WorktreeHookInspection {
            repo_key,
            has_json_config: false,
            has_worktree_include: false,
            config: WorktreeConfig::default(),
            effective_copy_paths: Vec::new(),
            effective_link_paths: Vec::new(),
            hook_hash: String::new(),
            trust_status: TrustStatus::NoHooks,
            config_error: None,
            latest_status: latest,
        };
    }
    match load_config(repo_root) {
        Ok(loaded) => {
            let hook_hash = loaded.config.hook_content_hash();
            let trust_status = trust_status_for(&repo_key, &loaded.config);
            WorktreeHookInspection {
                repo_key,
                has_json_config: loaded.has_json_config,
                has_worktree_include: loaded.has_worktree_include,
                config: loaded.config,
                effective_copy_paths: loaded.effective_copy_paths,
                effective_link_paths: loaded.effective_link_paths,
                hook_hash,
                trust_status,
                config_error: None,
                latest_status: latest,
            }
        }
        Err(error) => WorktreeHookInspection {
            repo_key,
            has_json_config: repo_root.join(".natsu").join("worktree.json").is_file(),
            has_worktree_include: repo_root.join(INCLUDE_RELATIVE_PATH).is_file(),
            config: WorktreeConfig::default(),
            effective_copy_paths: Vec::new(),
            effective_link_paths: Vec::new(),
            hook_hash: String::new(),
            trust_status: TrustStatus::NoHooks,
            config_error: Some(error),
            latest_status: latest,
        },
    }
}

fn ensure_contained(root: &Path, candidate: &Path, label: &str) -> Result<(), String> {
    let canonical_root = root
        .canonicalize()
        .map_err(|e| format!("Cannot resolve {label} root {}: {e}", root.display()))?;
    // Walk up to the nearest existing ancestor to verify containment before creating directories.
    let mut check = candidate.to_path_buf();
    while !check.exists() {
        let Some(parent) = check.parent() else {
            return Err(format!("Path {} escapes {label} root", candidate.display()));
        };
        check = parent.to_path_buf();
    }
    let canonical_check = check
        .canonicalize()
        .map_err(|e| format!("Cannot resolve {label} path {}: {e}", check.display()))?;
    if !canonical_check.starts_with(&canonical_root) {
        return Err(format!(
            "Path {} escapes {label} root {}",
            candidate.display(),
            root.display()
        ));
    }
    Ok(())
}

fn is_gitignored(repo_root: &Path, relative: &str) -> bool {
    let mut cmd = Command::new("git");
    cmd.args(["check-ignore", "-q", "--", relative])
        .current_dir(repo_root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    crate::process::configure_child(&mut cmd);
    cmd.status().is_ok_and(|s| s.success())
}

fn copy_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(src)
        .map_err(|e| format!("Failed to read {}: {e}", src.display()))?;
    if meta.file_type().is_symlink() {
        return Err(format!(
            "Refusing to copy symbolic link in copyPaths: {}",
            src.display()
        ));
    }
    if meta.is_dir() {
        std::fs::create_dir_all(dst)
            .map_err(|e| format!("Failed to create directory {}: {e}", dst.display()))?;
        for entry in std::fs::read_dir(src)
            .map_err(|e| format!("Failed to read directory {}: {e}", src.display()))?
        {
            let entry = entry.map_err(|e| e.to_string())?;
            let name = entry.file_name();
            copy_recursive(&entry.path(), &dst.join(name))?;
        }
        Ok(())
    } else if meta.is_file() {
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                format!(
                    "Failed to create parent directory {}: {e}",
                    parent.display()
                )
            })?;
        }
        std::fs::copy(src, dst)
            .map_err(|e| format!("Failed to copy {} to {}: {e}", src.display(), dst.display()))?;
        let _ = std::fs::set_permissions(dst, meta.permissions());
        Ok(())
    } else {
        Err(format!("Unsupported file type at {}", src.display()))
    }
}

/// Check if a path is a symlink or (on Windows) a reparse point such as a directory junction.
pub fn is_link_or_junction(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        meta.file_type().is_symlink()
            || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

/// Create a Windows directory junction (or Unix symlink) at `dst` pointing to `src`.
fn create_link(src: &Path, dst: &Path) -> Result<(), String> {
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            format!(
                "Failed to create parent directory {}: {e}",
                parent.display()
            )
        })?;
    }
    if is_link_or_junction(dst) {
        remove_link_only(dst)?;
    } else if dst.exists() {
        return Err(format!(
            "Cannot link {}: destination already exists in worktree",
            dst.display()
        ));
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(src, dst).map_err(|e| {
            format!(
                "Failed to symlink {} -> {}: {e}",
                dst.display(),
                src.display()
            )
        })
    }
    #[cfg(windows)]
    {
        let meta = std::fs::metadata(src)
            .map_err(|e| format!("Failed to inspect {}: {e}", src.display()))?;
        if meta.is_dir() {
            let dst_win = dst.to_string_lossy().replace('/', "\\");
            let src_win = src.to_string_lossy().replace('/', "\\");
            let mut cmd = Command::new(windows_comspec());
            cmd.args(["/D", "/C", "mklink", "/J", &dst_win, &src_win])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            crate::process::configure_child(&mut cmd);
            let output = cmd
                .output()
                .map_err(|e| format!("Failed to create directory junction: {e}"))?;
            if !output.status.success() {
                let err = String::from_utf8_lossy(&output.stderr);
                let out = String::from_utf8_lossy(&output.stdout);
                return Err(format!(
                    "Failed to create directory junction {} -> {}: {}",
                    dst.display(),
                    src.display(),
                    format!("{err} {out}").trim()
                ));
            }
            Ok(())
        } else {
            std::os::windows::fs::symlink_file(src, dst).map_err(|e| {
                format!(
                    "Failed to create file symlink {} -> {}: {e}",
                    dst.display(),
                    src.display()
                )
            })
        }
    }
}

/// Remove a symlink or Windows directory junction WITHOUT ever deleting its target.
pub fn remove_link_only(path: &Path) -> Result<(), String> {
    if !is_link_or_junction(path) {
        return Ok(());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0010;
        let is_dir_link = std::fs::symlink_metadata(path)
            .map(|m| (m.file_attributes() & FILE_ATTRIBUTE_DIRECTORY) != 0)
            .unwrap_or(false);
        if is_dir_link {
            std::fs::remove_dir(path)
                .map_err(|e| format!("Failed to unlink junction {}: {e}", path.display()))
        } else {
            std::fs::remove_file(path)
                .map_err(|e| format!("Failed to unlink symlink {}: {e}", path.display()))
        }
    }
    #[cfg(not(windows))]
    {
        std::fs::remove_file(path)
            .map_err(|e| format!("Failed to unlink symlink {}: {e}", path.display()))
    }
}

/// Unlink all configured `linkPaths` (and any top-level junctions/symlinks)
/// inside `worktree_path` before Git or `remove_dir_all` removes the folder.
pub fn unlink_worktree_links(main_repo: &Path, worktree_path: &Path) -> Result<(), String> {
    if !worktree_path.exists() {
        return Ok(());
    }
    if let Ok(loaded) = load_config(main_repo) {
        for rel in &loaded.effective_link_paths {
            let candidate = worktree_path.join(rel);
            if is_link_or_junction(&candidate) {
                remove_link_only(&candidate)?;
            }
        }
    }
    // Also guard against any top-level directory junctions or symlinks in the worktree
    // (for instance if `.natsu/worktree.json` was edited after the worktree was created).
    if let Ok(entries) = std::fs::read_dir(worktree_path) {
        for entry in entries.flatten() {
            let path = entry.path();
            if is_link_or_junction(&path) {
                let _ = remove_link_only(&path);
            }
        }
    }
    Ok(())
}

#[cfg(windows)]
fn windows_comspec() -> String {
    std::env::var("ComSpec")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "cmd.exe".into())
}

#[cfg(any(windows, test))]
fn format_windows_cmd_script(script: &str) -> String {
    format!("\"{script}\"")
}

fn build_hook_command(
    script: &str,
    worktree_path: &Path,
    main_repo: &Path,
    branch: Option<&str>,
) -> Command {
    #[cfg(windows)]
    let mut command = {
        use std::os::windows::process::CommandExt;
        let mut cmd = Command::new(windows_comspec());
        // Pass `"<script>"` via `raw_arg` so Rust does not escape embedded
        // double quotes as `\"` (which `cmd.exe /S /C` does not unescape).
        cmd.args(["/D", "/S", "/C"])
            .raw_arg(format_windows_cmd_script(script));
        cmd
    };
    #[cfg(not(windows))]
    let mut command = {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", script]);
        cmd
    };
    crate::scm::shell::apply_gui_env(&mut command);
    #[cfg(windows)]
    {
        if std::env::var_os("PATHEXT").is_none() {
            command.env("PATHEXT", ".COM;.EXE;.BAT;.CMD");
        }
    }
    command
        .current_dir(worktree_path)
        .env("NATSU_WORKTREE_PATH", worktree_path)
        .env("NATSU_MAIN_REPO_PATH", main_repo)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(branch) = branch {
        command.env("NATSU_WORKTREE_BRANCH", branch);
    }
    crate::process::isolate(&mut command);
    command
}

fn read_bounded_pipe(mut pipe: Box<dyn Read + Send>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        while let Ok(n) = pipe.read(&mut chunk) {
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            if buf.len() > MAX_CAPTURE_BYTES {
                buf.drain(..buf.len() - MAX_CAPTURE_BYTES);
            }
        }
        String::from_utf8_lossy(&buf).trim().to_owned()
    })
}

/// Execute a single hook command with bounded timeout, captured stdout/stderr,
/// and clean child-tree termination.
pub fn run_single_hook_command(
    script: &str,
    worktree_path: &Path,
    main_repo: &Path,
    branch: Option<&str>,
    timeout: Duration,
    outside_worktree_reservation: bool,
) -> Result<HookCommandOutput, String> {
    let mut command = build_hook_command(script, worktree_path, main_repo, branch);

    #[cfg(windows)]
    let (mut child, _job_guard) = {
        let _ = outside_worktree_reservation;
        crate::process::spawn_scoped(&mut command)
            .map(|(child, job)| (child, Some(job)))
            .or_else(|_| crate::process::spawn_outside_worktrees(&mut command).map(|c| (c, None)))
            .map_err(|e| format!("Failed to start hook command `{script}`: {e}"))?
    };
    #[cfg(not(windows))]
    let mut child = {
        let spawned = if outside_worktree_reservation {
            crate::process::spawn_outside_worktrees(&mut command)
        } else {
            crate::process::spawn(&mut command)
        };
        spawned.map_err(|e| format!("Failed to start hook command `{script}`: {e}"))?
    };

    let _registration = if outside_worktree_reservation {
        None
    } else {
        Some(crate::process::register(child.id()))
    };

    let stdout_handle = read_bounded_pipe(Box::new(child.stdout.take().unwrap()));
    let stderr_handle = read_bounded_pipe(Box::new(child.stderr.take().unwrap()));

    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Err(e) => break Err(e.to_string()),
            Ok(None) if Instant::now() >= deadline => {
                timed_out = true;
                crate::process::terminate(&mut child);
                break Ok(child.wait().map_err(|e| e.to_string())?);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
        }
    };
    if !timed_out {
        // Ensure any lingering background descendants are terminated cleanly.
        crate::process::terminate(&mut child);
    }
    let stdout = stdout_handle.join().unwrap_or_default();
    let stderr = stderr_handle.join().unwrap_or_default();

    let status = status?;
    let exit_code = status.code();
    let success = !timed_out && status.success();

    Ok(HookCommandOutput {
        command: script.to_owned(),
        success,
        timed_out,
        exit_code,
        stdout,
        stderr,
    })
}

fn format_hook_failure(phase: &str, out: &HookCommandOutput) -> String {
    let reason = if out.timed_out {
        "timed out".to_owned()
    } else if let Some(code) = out.exit_code {
        format!("exited with code {code}")
    } else {
        "failed".to_owned()
    };
    let details = [out.stderr.as_str(), out.stdout.as_str()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if details.is_empty() {
        format!("Worktree {phase} hook `{}` {reason}", out.command)
    } else {
        format!(
            "Worktree {phase} hook `{}` {reason}: {}",
            out.command, details
        )
    }
}

/// Apply `.natsu/worktree.json` and `.worktreeinclude` on a newly created worktree.
/// When `gitignored_only` is `true` (used by `create_seeded_worktree`), only
/// gitignored paths from `copyPaths` / `.worktreeinclude` are copied so tracked
/// files and worker symlink guards remain untouched.
pub fn apply_on_create(
    main_repo: &Path,
    worktree_path: &Path,
    branch: Option<&str>,
    gitignored_only: bool,
) -> Result<HookStatusSnapshot, String> {
    let loaded = load_config(main_repo)?;
    let repo_key = canonical_repo_key(main_repo);
    let mut copied_paths = Vec::new();
    let mut linked_paths = Vec::new();

    for rel in &loaded.effective_copy_paths {
        let src = main_repo.join(rel);
        let dst = worktree_path.join(rel);
        ensure_contained(main_repo, &src, "repository")?;
        ensure_contained(worktree_path, &dst, "worktree")?;
        if !src.exists() {
            continue;
        }
        if gitignored_only && !is_gitignored(main_repo, rel) {
            continue;
        }
        copy_recursive(&src, &dst)?;
        copied_paths.push(rel.clone());
    }

    for rel in &loaded.effective_link_paths {
        let src = main_repo.join(rel);
        let dst = worktree_path.join(rel);
        ensure_contained(main_repo, &src, "repository")?;
        ensure_contained(worktree_path, &dst, "worktree")?;
        if !src.exists() {
            continue;
        }
        create_link(&src, &dst)?;
        linked_paths.push(rel.clone());
    }

    let mut snapshot = HookStatusSnapshot {
        worktree_path: worktree_path.to_string_lossy().into_owned(),
        phase: "setup".into(),
        running: false,
        skipped_untrusted: false,
        copied_paths,
        linked_paths,
        outputs: Vec::new(),
        error: None,
        updated_at: now_epoch_secs(),
    };

    if loaded.config.setup.is_empty() {
        if loaded.has_json_config || loaded.has_worktree_include {
            record_status(&repo_key, snapshot.clone());
        }
        return Ok(snapshot);
    }

    if !is_trusted(main_repo, &loaded.config) {
        snapshot.skipped_untrusted = true;
        record_status(&repo_key, snapshot.clone());
        return Ok(snapshot);
    }

    let timeout = loaded.config.effective_timeout();
    if loaded.config.wait_for_setup {
        snapshot.running = true;
        record_status(&repo_key, snapshot.clone());
        for script in &loaded.config.setup {
            let output =
                run_single_hook_command(script, worktree_path, main_repo, branch, timeout, false)?;
            let failed = !output.success;
            let err_msg = if failed {
                Some(format_hook_failure("setup", &output))
            } else {
                None
            };
            snapshot.outputs.push(output);
            if let Some(msg) = err_msg {
                snapshot.running = false;
                snapshot.error = Some(msg.clone());
                snapshot.updated_at = now_epoch_secs();
                record_status(&repo_key, snapshot);
                return Err(msg);
            }
        }
        snapshot.running = false;
        snapshot.updated_at = now_epoch_secs();
        record_status(&repo_key, snapshot.clone());
        Ok(snapshot)
    } else {
        snapshot.running = true;
        record_status(&repo_key, snapshot.clone());
        let bg_repo_key = repo_key.clone();
        let bg_main = main_repo.to_path_buf();
        let bg_worktree = worktree_path.to_path_buf();
        let bg_branch = branch.map(str::to_owned);
        let scripts = loaded.config.setup.clone();
        let mut bg_snapshot = snapshot.clone();
        std::thread::spawn(move || {
            for script in &scripts {
                match run_single_hook_command(
                    script,
                    &bg_worktree,
                    &bg_main,
                    bg_branch.as_deref(),
                    timeout,
                    false,
                ) {
                    Ok(output) => {
                        let failed = !output.success;
                        let err_msg = if failed {
                            Some(format_hook_failure("setup", &output))
                        } else {
                            None
                        };
                        bg_snapshot.outputs.push(output);
                        if let Some(msg) = err_msg {
                            bg_snapshot.error = Some(msg);
                            break;
                        }
                    }
                    Err(e) => {
                        bg_snapshot.error = Some(e);
                        break;
                    }
                }
            }
            bg_snapshot.running = false;
            bg_snapshot.updated_at = now_epoch_secs();
            record_status(&bg_repo_key, bg_snapshot);
        });
        Ok(snapshot)
    }
}

/// Run trusted `cleanup` hooks and safely unlink junctions/symlinks before
/// `git worktree remove --force`.
pub fn run_cleanup_before_remove(
    main_repo: &Path,
    worktree_path: &Path,
    branch: Option<&str>,
) -> Result<(), String> {
    if !worktree_path.exists() {
        return Ok(());
    }
    let repo_key = canonical_repo_key(main_repo);
    if let Ok(loaded) = load_config(main_repo) {
        if !loaded.config.cleanup.is_empty() && is_trusted(main_repo, &loaded.config) {
            let timeout = loaded.config.effective_timeout();
            let mut snapshot = HookStatusSnapshot {
                worktree_path: worktree_path.to_string_lossy().into_owned(),
                phase: "cleanup".into(),
                running: true,
                skipped_untrusted: false,
                copied_paths: Vec::new(),
                linked_paths: Vec::new(),
                outputs: Vec::new(),
                error: None,
                updated_at: now_epoch_secs(),
            };
            record_status(&repo_key, snapshot.clone());
            for script in &loaded.config.cleanup {
                // Cleanup runs while `reserve_removal` is held, so spawn outside worktree reservations.
                let output = run_single_hook_command(
                    script,
                    worktree_path,
                    main_repo,
                    branch,
                    timeout,
                    true,
                )?;
                let failed = !output.success;
                let err_msg = if failed {
                    Some(format_hook_failure("cleanup", &output))
                } else {
                    None
                };
                snapshot.outputs.push(output);
                if let Some(msg) = err_msg {
                    snapshot.running = false;
                    snapshot.error = Some(msg.clone());
                    snapshot.updated_at = now_epoch_secs();
                    record_status(&repo_key, snapshot);
                    return Err(msg);
                }
            }
            snapshot.running = false;
            snapshot.updated_at = now_epoch_secs();
            record_status(&repo_key, snapshot);
        }
    }
    unlink_worktree_links(main_repo, worktree_path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn init_repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let run = |args: &[&str]| crate::git::git(dir.path(), args).unwrap();
        run(&["init", "-b", "main"]);
        run(&["config", "user.email", "hooks@example.invalid"]);
        run(&["config", "user.name", "Hooks Test"]);
        std::fs::write(
            dir.path().join(".gitignore"),
            ".env\nnode_modules/\nignored.txt\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("README.md"), "hello\n").unwrap();
        run(&["add", "."]);
        run(&["-c", "commit.gpgsign=false", "commit", "-m", "init"]);
        dir
    }

    #[test]
    fn validates_relative_paths_and_rejects_traversal() {
        assert_eq!(validate_relative_path(".env").unwrap(), ".env");
        assert_eq!(
            validate_relative_path("apps/web/.env.local").unwrap(),
            "apps/web/.env.local"
        );
        assert_eq!(
            validate_relative_path(".\\node_modules").unwrap(),
            "node_modules"
        );
        assert!(validate_relative_path("").is_err());
        assert!(validate_relative_path("   ").is_err());
        assert!(validate_relative_path("../outside").is_err());
        assert!(validate_relative_path("a/../../outside").is_err());
        assert!(validate_relative_path("/etc/passwd").is_err());
        assert!(validate_relative_path("C:\\Windows\\System32").is_err());
        assert!(validate_relative_path("C:relative").is_err());
        assert!(validate_relative_path(".git/config").is_err());
        assert!(validate_relative_path(".git").is_err());
        assert!(validate_relative_path("foo\0bar").is_err());
    }

    #[test]
    fn parses_worktree_json_and_worktreeinclude_fallback() {
        let dir = init_repo();
        std::fs::create_dir_all(dir.path().join(".natsu")).unwrap();
        std::fs::write(
            dir.path().join(".natsu/worktree.json"),
            r#"{
                "copyPaths": [".env"],
                "linkPaths": ["node_modules"],
                "setup": ["echo ready"],
                "waitForSetup": true,
                "cleanup": ["echo bye"]
            }"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join(".worktreeinclude"),
            "# comment\n\n.env\nnode_modules\nignored.txt\n",
        )
        .unwrap();

        let loaded = load_config(dir.path()).unwrap();
        assert!(loaded.has_json_config);
        assert!(loaded.has_worktree_include);
        assert_eq!(loaded.effective_link_paths, vec!["node_modules"]);
        assert_eq!(loaded.effective_copy_paths, vec![".env", "ignored.txt"]);
        assert_eq!(loaded.config.setup, vec!["echo ready"]);
        assert_eq!(loaded.config.cleanup, vec!["echo bye"]);
        assert!(loaded.config.wait_for_setup);
    }

    #[test]
    fn trust_hash_invalidates_when_hooks_change() {
        let dir = init_repo();
        let key = canonical_repo_key(dir.path());
        let mut cfg = WorktreeConfig {
            setup: vec!["echo v1".into()],
            cleanup: vec!["echo clean1".into()],
            ..Default::default()
        };
        assert_eq!(trust_status_for(&key, &cfg), TrustStatus::Untrusted);

        let hash1 = cfg.hook_content_hash();
        set_trusted_hash(&key, &hash1);
        assert_eq!(trust_status_for(&key, &cfg), TrustStatus::Trusted);

        cfg.setup = vec!["echo v2".into()];
        assert_ne!(cfg.hook_content_hash(), hash1);
        assert_eq!(trust_status_for(&key, &cfg), TrustStatus::Modified);

        revoke_trust(&key);
        assert_eq!(trust_status_for(&key, &cfg), TrustStatus::Untrusted);
    }

    #[test]
    fn untrusted_hooks_do_not_execute_but_copy_and_link_run() {
        let dir = init_repo();
        std::fs::write(dir.path().join(".env"), "SECRET=1\n").unwrap();
        std::fs::create_dir_all(dir.path().join("node_modules/pkg")).unwrap();
        std::fs::write(dir.path().join("node_modules/pkg/index.js"), "ok").unwrap();
        std::fs::create_dir_all(dir.path().join(".natsu")).unwrap();
        std::fs::write(
            dir.path().join(".natsu/worktree.json"),
            r#"{
                "copyPaths": [".env"],
                "linkPaths": ["node_modules"],
                "setup": ["echo ran > setup-ran.txt"]
            }"#,
        )
        .unwrap();

        let tree = crate::git::create_named_worktree(dir.path(), "untrusted-test").unwrap();
        let wt = Path::new(&tree.path);
        assert_eq!(
            std::fs::read_to_string(wt.join(".env")).unwrap(),
            "SECRET=1\n"
        );
        assert!(is_link_or_junction(&wt.join("node_modules")));
        assert!(!wt.join("setup-ran.txt").exists());
        let status = latest_status(dir.path()).unwrap();
        assert!(status.skipped_untrusted);

        crate::worktree_management::remove(dir.path(), wt).unwrap();
        // Main checkout's node_modules must remain intact!
        assert!(dir.path().join("node_modules/pkg/index.js").is_file());
        let _ = std::fs::remove_dir(crate::worktree_management::default_root(dir.path()));
    }

    #[test]
    fn trusted_setup_and_cleanup_hooks_execute_and_preserve_link_targets() {
        let dir = init_repo();
        std::fs::write(dir.path().join(".env"), "API=yes\n").unwrap();
        std::fs::create_dir_all(dir.path().join("node_modules/demo")).unwrap();
        std::fs::write(dir.path().join("node_modules/demo/file.txt"), "keep-me").unwrap();
        let marker_dir = tempfile::tempdir().unwrap();
        let cleanup_marker = marker_dir.path().join("cleaned.txt");

        std::fs::create_dir_all(dir.path().join(".natsu")).unwrap();
        let config_json = serde_json::json!({
            "copyPaths": [".env"],
            "linkPaths": ["node_modules"],
            "setup": ["echo setup-ok > setup-done.txt"],
            "cleanup": [format!("echo cleanup-ok > \"{}\"", cleanup_marker.display())]
        });
        std::fs::write(
            dir.path().join(".natsu/worktree.json"),
            serde_json::to_string_pretty(&config_json).unwrap(),
        )
        .unwrap();

        let loaded = load_config(dir.path()).unwrap();
        let key = canonical_repo_key(dir.path());
        set_trusted_hash(&key, &loaded.config.hook_content_hash());

        let tree = crate::git::create_named_worktree(dir.path(), "trusted-test").unwrap();
        let wt = Path::new(&tree.path);
        assert!(wt.join("setup-done.txt").is_file());
        assert!(is_link_or_junction(&wt.join("node_modules")));

        crate::worktree_management::remove(dir.path(), wt).unwrap();
        assert!(!wt.exists());
        assert!(cleanup_marker.is_file());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("node_modules/demo/file.txt")).unwrap(),
            "keep-me"
        );
        revoke_trust(&key);
        let _ = std::fs::remove_dir(crate::worktree_management::default_root(dir.path()));
    }

    #[test]
    fn seeded_worktree_copies_only_gitignored_config_paths_and_keeps_symlink_guards() {
        let dir = init_repo();
        std::fs::write(dir.path().join(".env"), "LOCAL=1\n").unwrap();
        std::fs::write(dir.path().join("README.md"), "modified-tracked\n").unwrap();
        std::fs::create_dir_all(dir.path().join(".natsu")).unwrap();
        std::fs::write(
            dir.path().join(".natsu/worktree.json"),
            r#"{
                "copyPaths": [".env", "README.md"]
            }"#,
        )
        .unwrap();

        let tree = crate::git::create_seeded_worktree(dir.path(), "natsu/seeded-hooks").unwrap();
        let wt = Path::new(&tree.path);
        assert_eq!(
            std::fs::read_to_string(wt.join(".env")).unwrap(),
            "LOCAL=1\n"
        );
        assert_eq!(
            std::fs::read_to_string(wt.join("README.md")).unwrap(),
            "modified-tracked\n"
        );
        let status = latest_status(dir.path()).unwrap();
        // Only the gitignored `.env` should be copied by the hook step (not tracked `README.md`).
        assert_eq!(status.copied_paths, vec![".env"]);

        crate::worktree_management::remove(dir.path(), wt).unwrap();
        let _ = std::fs::remove_dir(crate::worktree_management::default_root(dir.path()));
    }

    #[test]
    fn hook_timeout_kills_hung_command() {
        let dir = init_repo();
        #[cfg(windows)]
        let script = "ping -n 30 127.0.0.1 >nul";
        #[cfg(not(windows))]
        let script = "sleep 30";

        let out = run_single_hook_command(
            script,
            dir.path(),
            dir.path(),
            Some("main"),
            Duration::from_millis(250),
            true,
        )
        .unwrap();
        assert!(out.timed_out);
        assert!(!out.success);
    }

    #[test]
    fn windows_cmd_script_wraps_quotes_without_backslash_escaping() {
        let script = r#"echo cleanup-ok > "C:\Users\RUNNER~1\AppData\Local\Temp\cleaned.txt""#;
        let formatted = format_windows_cmd_script(script);
        assert_eq!(formatted, format!("\"{script}\""));
        assert!(!formatted.contains(r#"\""#));
    }
}
