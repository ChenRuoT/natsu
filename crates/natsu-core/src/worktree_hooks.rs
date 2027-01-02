//! Repo-tracked worktree setup: `.natsu/worktree.json` (files to copy, folders
//! to link, setup and cleanup commands) and `.worktreeinclude`.
//!
//! The repository's author writes these files, not necessarily the user, so
//! nothing in them takes effect until the user approved this repository's
//! exact list of files, links and commands. Another list or another command
//! needs a new approval. Without one the worktree is created all the same;
//! it just gets no copies, no links and no commands.
//!
//! Only this computer: a remote host has nobody to ask, so it does none of it.
use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{OnceLock, RwLock},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub const CONFIG_RELATIVE_PATH: &str = ".natsu/worktree.json";
pub const INCLUDE_RELATIVE_PATH: &str = ".worktreeinclude";
pub const DEFAULT_TIMEOUT_SECS: u64 = 120;
pub const MAX_TIMEOUT_SECS: u64 = 600;
/// More files than anyone reviews one by one. Such a folder is for `linkPaths`
/// or a setup command.
pub const MAX_COPIES: usize = 2_000;
const MAX_CAPTURE_BYTES: usize = 65_536;
/// In the worktree's own Git folder: the links Natsu made there, so a removal
/// takes them away first even after the repository's list changed.
const LINK_RECORD: &str = "natsu-links";

/// Repo-tracked `.natsu/worktree.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WorktreeConfig {
    pub copy_paths: Vec<String>,
    pub link_paths: Vec<String>,
    pub setup: Vec<String>,
    pub wait_for_setup: bool,
    pub cleanup: Vec<String>,
    pub timeout_secs: u64,
}

impl Default for WorktreeConfig {
    fn default() -> Self {
        Self {
            copy_paths: Vec::new(),
            link_paths: Vec::new(),
            setup: Vec::new(),
            wait_for_setup: true,
            cleanup: Vec::new(),
            timeout_secs: DEFAULT_TIMEOUT_SECS,
        }
    }
}

impl WorktreeConfig {
    pub fn effective_timeout(&self) -> Duration {
        Duration::from_secs(self.timeout_secs.clamp(1, MAX_TIMEOUT_SECS))
    }
}

/// What the user approved for one repository. Files and commands are kept
/// apart so a cleanup command approved earlier still runs for its worktrees
/// after, say, a new `.env.test` changed the file list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookTrustRecord {
    /// SHA-256 of the files to copy and the paths to link.
    pub files: String,
    /// SHA-256 of the setup and cleanup commands.
    pub commands: String,
    pub approved_at: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrustStatus {
    /// The repository asks for nothing.
    Nothing,
    Trusted,
    Untrusted,
    /// Approved once, but the list or a command is different now.
    Modified,
}

impl TrustStatus {
    pub fn needs_approval(self) -> bool {
        matches!(self, Self::Untrusted | Self::Modified)
    }
}

/// An entry that is left out, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub path: String,
    pub reason: Reason,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    /// Absolute, outside the repository, or inside Git's own folder.
    NotInRepository,
    /// A link on the way there could lead anywhere.
    ThroughLink,
    /// Not a `.gitignore` pattern.
    Pattern,
    /// The worktree already has something at this path.
    Exists,
    TooMany,
    Io(String),
}

impl Problem {
    fn new(path: impl Into<String>, reason: Reason) -> Self {
        Self {
            path: path.into(),
            reason,
        }
    }

    pub fn text(&self) -> String {
        use crate::i18n::tr_fmt;
        let path = ("path", &self.path as &dyn std::fmt::Display);
        match &self.reason {
            Reason::NotInRepository => tr_fmt("{path}: not a path in this repository", &[path]),
            Reason::ThroughLink => tr_fmt("{path}: leads through a link", &[path]),
            Reason::Pattern => tr_fmt("{path}: not a valid pattern", &[path]),
            Reason::Exists => tr_fmt("{path}: already exists in the worktree", &[path]),
            Reason::TooMany => tr_fmt(
                "{path}: more than {count} files to copy. Link the folder or use a setup command instead.",
                &[path, ("count", &MAX_COPIES)],
            ),
            Reason::Io(error) => tr_fmt("{path}: {error}", &[path, ("error", error)]),
        }
    }
}

/// Everything a new worktree of this repository would get, as single files
/// and links. The user approves exactly this.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub has_json_config: bool,
    pub has_worktree_include: bool,
    pub config: WorktreeConfig,
    /// Files, relative to the main checkout with `/`, sorted.
    pub copies: Vec<String>,
    /// Folders or files the worktree shares with the main checkout.
    pub links: Vec<String>,
    pub problems: Vec<Problem>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.copies.is_empty()
            && self.links.is_empty()
            && self.config.setup.is_empty()
            && self.config.cleanup.is_empty()
    }

    /// The approval that covers exactly this plan.
    pub fn approval(&self) -> HookTrustRecord {
        HookTrustRecord {
            files: digest(&[&self.copies, &self.links]),
            commands: digest(&[&self.config.setup, &self.config.cleanup]),
            approved_at: now_epoch_secs(),
        }
    }
}

fn digest(lists: &[&Vec<String>]) -> String {
    let json = serde_json::to_string(lists).unwrap_or_default();
    Sha256::digest(json.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Output captured from a single command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookCommandOutput {
    pub command: String,
    pub success: bool,
    pub timed_out: bool,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Setup,
    Cleanup,
}

/// What happened last for a repository.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HookStatusSnapshot {
    pub worktree_path: String,
    pub phase: Phase,
    pub running: bool,
    /// Nothing was copied, linked or run: the user has not approved it.
    pub skipped: bool,
    pub copied: Vec<String>,
    pub linked: Vec<String>,
    pub problems: Vec<Problem>,
    pub error: Option<String>,
}

/// Why a worktree is not set up as its repository asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attention {
    NeedsApproval,
    Incomplete,
}

/// UI-friendly inspection result for Settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeHookInspection {
    pub repo_key: String,
    pub plan: Plan,
    pub trust_status: TrustStatus,
    /// The cleanup commands as they are now were allowed.
    pub cleanup_trusted: bool,
    /// The configuration could not be read at all.
    pub config_error: Option<String>,
    pub latest_status: Option<HookStatusSnapshot>,
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

type Store<T> = RwLock<HashMap<String, T>>;

fn trust_store() -> &'static Store<HookTrustRecord> {
    static STORE: OnceLock<Store<HookTrustRecord>> = OnceLock::new();
    STORE.get_or_init(Default::default)
}

/// By repository.
fn status_store() -> &'static Store<HookStatusSnapshot> {
    static STORE: OnceLock<Store<HookStatusSnapshot>> = OnceLock::new();
    STORE.get_or_init(Default::default)
}

/// By worktree.
fn attention_store() -> &'static Store<Attention> {
    static STORE: OnceLock<Store<Attention>> = OnceLock::new();
    STORE.get_or_init(Default::default)
}

fn lookup<T: Clone>(store: &Store<T>, key: &str) -> Option<T> {
    store.read().ok()?.get(key).cloned()
}

fn insert<T>(store: &Store<T>, key: &str, value: Option<T>) {
    if let Ok(mut store) = store.write() {
        match value {
            Some(value) => store.insert(key.to_owned(), value),
            None => store.remove(key),
        };
    }
}

/// One key per folder, however its path is written.
pub fn canonical_repo_key(repo_root: &Path) -> String {
    if crate::files::remote::is_remote(repo_root) {
        return crate::files::path_key(&repo_root.to_string_lossy());
    }
    let canonical = repo_root
        .canonicalize()
        .unwrap_or_else(|_| repo_root.to_path_buf());
    crate::files::path_key(&canonical.to_string_lossy())
}

/// Load the approvals saved in the preferences.
pub fn sync_trust_records(records: &HashMap<String, HookTrustRecord>) {
    if let Ok(mut guard) = trust_store().write() {
        *guard = records.clone();
    }
}

/// Approve `record` for a repository in memory.
pub fn set_trusted(repo_key: &str, record: HookTrustRecord) {
    insert(trust_store(), repo_key, Some(record));
}

/// Take back a repository's approval in memory.
pub fn revoke_trust(repo_key: &str) {
    insert(trust_store(), repo_key, None);
}

pub fn trust_status_for(repo_key: &str, plan: &Plan) -> TrustStatus {
    if plan.is_empty() {
        return TrustStatus::Nothing;
    }
    let wanted = plan.approval();
    match lookup(trust_store(), repo_key) {
        Some(saved) if saved.files == wanted.files && saved.commands == wanted.commands => {
            TrustStatus::Trusted
        }
        Some(_) => TrustStatus::Modified,
        None => TrustStatus::Untrusted,
    }
}

/// Whether the cleanup commands as they are now were approved.
fn cleanup_trusted(repo_key: &str, config: &WorktreeConfig) -> bool {
    lookup(trust_store(), repo_key)
        .is_some_and(|saved| saved.commands == digest(&[&config.setup, &config.cleanup]))
}

fn record_status(repo_key: &str, snapshot: HookStatusSnapshot) {
    let attention = if snapshot.skipped {
        Some(Attention::NeedsApproval)
    } else if snapshot.error.is_some() || !snapshot.problems.is_empty() {
        Some(Attention::Incomplete)
    } else {
        None
    };
    if snapshot.phase == Phase::Setup {
        let tree = path_text_key(Path::new(&snapshot.worktree_path));
        insert(attention_store(), &tree, attention);
    }
    insert(status_store(), repo_key, Some(snapshot));
}

pub fn latest_status(repo_root: &Path) -> Option<HookStatusSnapshot> {
    lookup(status_store(), &canonical_repo_key(repo_root))
}

/// Whether the worktree at `path`, created since the app started, was left
/// without some of what its repository asks for. Asked on every frame, so it
/// does not look at the disk.
pub fn attention(path: &Path) -> Option<Attention> {
    lookup(attention_store(), &path_text_key(path))
}

/// The user has seen it.
pub fn dismiss_attention(path: &Path) {
    insert(attention_store(), &path_text_key(path), None);
}

fn path_text_key(path: &Path) -> String {
    crate::files::path_key(&path.to_string_lossy())
}

/// A path from `.natsu/worktree.json` as a clean relative path with `/`, or
/// `None` when it is empty, absolute, leaves the repository, or names Git's
/// own folder in any spelling Windows accepts.
fn relative_path(raw: &str) -> Option<String> {
    let raw = raw.trim();
    // A drive (`C:x`) or an alternate data stream; Unix allows the character.
    if raw.contains('\0') || (cfg!(windows) && raw.contains(':')) {
        return None;
    }
    let path = raw.replace('\\', "/");
    if path.starts_with('/') {
        return None;
    }
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            _ => {
                let name = part.trim_end_matches(['.', ' ']).to_ascii_lowercase();
                if name == ".git" || name == "git~1" || name.is_empty() {
                    return None;
                }
                parts.push(part);
            }
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// `Path::is_symlink`, but from metadata; on Windows it covers junctions too,
/// and not other reparse points such as OneDrive placeholders.
fn is_link(meta: &std::fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

pub fn is_link_or_junction(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| is_link(&meta))
}

/// What is at `relative` below `root`, looking at every level itself: a link
/// anywhere on the way is refused, so the path cannot leave `root`.
fn inside(root: &Path, relative: &str) -> Result<Option<std::fs::Metadata>, Reason> {
    let mut path = root.to_path_buf();
    let mut found = None;
    for part in relative.split('/') {
        path.push(part);
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if is_link(&meta) => return Err(Reason::ThroughLink),
            Ok(meta) => found = Some(meta),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            // A file where a folder is expected.
            Err(error) if error.kind() == std::io::ErrorKind::NotADirectory => return Ok(None),
            Err(error) => return Err(Reason::Io(error.to_string())),
        }
    }
    Ok(found)
}

/// One line of `.worktreeinclude`, which uses `.gitignore` syntax.
/// <https://code.claude.com/docs/en/worktrees#copy-gitignored-files-into-worktrees>
struct Pattern {
    negated: bool,
    folder_only: bool,
    /// `/`-separated; a pattern without a slash starts with `**`.
    segments: Vec<String>,
    regex: Regex,
}

impl Pattern {
    /// `None` for a blank line or a comment.
    fn parse(line: &str, ignore_case: bool) -> Option<Result<Self, ()>> {
        let mut text = line;
        // Trailing spaces count only when escaped.
        while let Some(rest) = text.strip_suffix([' ', '\t']) {
            if rest.ends_with('\\') {
                break;
            }
            text = rest;
        }
        if text.is_empty() || text.starts_with('#') {
            return None;
        }
        let negated = text.starts_with('!');
        text = text.strip_prefix('!').unwrap_or(text);
        let folder_only = text.ends_with('/');
        text = text.strip_suffix('/').unwrap_or(text);
        let anchored = text.contains('/');
        text = text.strip_prefix('/').unwrap_or(text);
        if text.is_empty() {
            return Some(Err(()));
        }
        let mut segments: Vec<String> = text.split('/').map(str::to_owned).collect();
        if !anchored {
            segments.insert(0, "**".into());
        }
        let mut source = String::from(if ignore_case { "(?i)^" } else { "^" });
        let last = segments.len() - 1;
        for (index, segment) in segments.iter().enumerate() {
            match (segment == "**", index == last) {
                (true, true) => source.push_str(".+"),
                (true, false) => source.push_str("(?:.*/)?"),
                (false, end) => {
                    let Some(part) = segment_source(segment) else {
                        return Some(Err(()));
                    };
                    source.push_str(&part);
                    if !end {
                        source.push('/');
                    }
                }
            }
        }
        source.push('$');
        Some(Regex::new(&source).map_err(|_| ()).map(|regex| Self {
            negated,
            folder_only,
            segments,
            regex,
        }))
    }

    /// Whether the pattern can match something inside `folder`, a folder Git
    /// ignores as a whole. Like Claude Code, only a pattern that names the
    /// folder does: `.env` and `**/config.json` do not search `node_modules`.
    fn reaches_into(&self, folder: &str, ignore_case: bool) -> bool {
        let same = |segment: &str, name: &str| {
            segment_source(segment).is_some_and(|source| {
                let flags = if ignore_case { "(?i)" } else { "" };
                Regex::new(&format!("{flags}^{source}$")).is_ok_and(|r| r.is_match(name))
            })
        };
        let names: Vec<&str> = folder.split('/').collect();
        if self.negated || self.segments.len() < 2 {
            return false;
        }
        if self.segments[0] == "**" {
            // The `**` put before a pattern without a slash has one name after it.
            return self.segments.len() > 2
                && names.iter().any(|name| same(&self.segments[1], name));
        }
        for (index, name) in names.iter().enumerate() {
            match self.segments.get(index) {
                Some(segment) if segment == "**" => return true,
                Some(segment) if same(segment, name) => {}
                _ => return false,
            }
        }
        self.segments.len() > names.len()
    }
}

/// A regular expression for one path segment of a `.gitignore` pattern.
fn segment_source(segment: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = segment.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' => {
                while chars.next_if_eq(&'*').is_some() {}
                out.push_str("[^/]*");
            }
            '?' => out.push_str("[^/]"),
            '\\' => out.push_str(&regex::escape(&chars.next()?.to_string())),
            '[' => {
                let mut class = String::new();
                if chars.next_if(|c| matches!(c, '!' | '^')).is_some() {
                    class.push('^');
                }
                let mut first = true;
                loop {
                    match chars.next()? {
                        ']' if !first => break,
                        '[' if chars.peek() == Some(&':') => {
                            class.push('[');
                            loop {
                                let c = chars.next()?;
                                class.push(c);
                                if c == ']' {
                                    break;
                                }
                            }
                        }
                        '\\' => class.push_str(&regex::escape(&chars.next()?.to_string())),
                        '-' => class.push('-'),
                        c => class.push_str(&regex::escape(&c.to_string())),
                    }
                    first = false;
                }
                out.push_str(&format!("[[{class}]&&[^/]]"));
            }
            c => out.push_str(&regex::escape(&c.to_string())),
        }
    }
    Some(out)
}

/// Whether the patterns select `path`. As in Git, the last match decides, and
/// nothing below a selected folder can be left out again.
fn selects(patterns: &[Pattern], path: &str, folder: bool) -> bool {
    let decide = |path: &str, folder: bool| {
        patterns
            .iter()
            .rev()
            .find(|p| (folder || !p.folder_only) && p.regex.is_match(path))
            .is_some_and(|p| !p.negated)
    };
    path.match_indices('/')
        .any(|(end, _)| decide(&path[..end], true))
        || decide(path, folder)
}

/// Collects files below the main checkout without following links.
struct Collector<'a> {
    root: &'a Path,
    copies: std::collections::BTreeSet<String>,
    problems: Vec<Problem>,
    full: bool,
}

impl Collector<'_> {
    fn add(&mut self, relative: &str, wanted: &dyn Fn(&str) -> bool) {
        match inside(self.root, relative) {
            Ok(Some(meta)) => self.walk(relative, &meta, wanted),
            Ok(None) => {}
            Err(reason) => self.problems.push(Problem::new(relative, reason)),
        }
    }

    /// `wanted` decides about the files; folders are always looked into.
    fn walk(&mut self, relative: &str, meta: &std::fs::Metadata, wanted: &dyn Fn(&str) -> bool) {
        if self.full {
            return;
        }
        if is_link(meta) {
            if wanted(relative) {
                self.problems
                    .push(Problem::new(relative, Reason::ThroughLink));
            }
        } else if meta.is_dir() {
            let entries = match std::fs::read_dir(self.root.join(relative)) {
                Ok(entries) => entries,
                Err(error) => {
                    let reason = Reason::Io(error.to_string());
                    self.problems.push(Problem::new(relative, reason));
                    return;
                }
            };
            for entry in entries.flatten() {
                let name = entry.file_name();
                // Another repository's Git folder is never copied.
                let Some(child) = name
                    .to_str()
                    .and_then(|name| relative_path(&format!("{relative}/{name}")))
                else {
                    continue;
                };
                if let Ok(meta) = entry.metadata() {
                    self.walk(&child, &meta, wanted);
                }
            }
        } else if meta.is_file() && wanted(relative) {
            if self.copies.len() >= MAX_COPIES {
                self.full = true;
                let top = relative.split('/').next().unwrap_or(relative);
                self.problems.push(Problem::new(top, Reason::TooMany));
                return;
            }
            self.copies.insert(relative.to_owned());
        }
    }
}

fn read_optional(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text.trim_start_matches('\u{feff}').to_owned())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

/// `.natsu/worktree.json`, and whether there is one.
fn read_config(main_repo: &Path) -> Result<(bool, WorktreeConfig), String> {
    let Some(raw) = read_optional(&main_repo.join(CONFIG_RELATIVE_PATH))
        .map_err(|e| format!("Failed to read {CONFIG_RELATIVE_PATH}: {e}"))?
    else {
        return Ok((false, WorktreeConfig::default()));
    };
    let config =
        serde_json::from_str(&raw).map_err(|e| format!("Invalid {CONFIG_RELATIVE_PATH}: {e}"))?;
    Ok((true, config))
}

/// What `.natsu/worktree.json` and `.worktreeinclude` in the main checkout
/// ask for right now.
pub fn load_plan(main_repo: &Path) -> Result<Plan, String> {
    let (has_json_config, config) = read_config(main_repo)?;
    let include = read_optional(&main_repo.join(INCLUDE_RELATIVE_PATH))
        .map_err(|e| format!("Failed to read {INCLUDE_RELATIVE_PATH}: {e}"))?;
    let mut collector = Collector {
        root: main_repo,
        copies: Default::default(),
        problems: Vec::new(),
        full: false,
    };
    let mut links: Vec<String> = Vec::new();
    for raw in &config.link_paths {
        let Some(path) = relative_path(raw) else {
            let problem = Problem::new(raw.clone(), Reason::NotInRepository);
            collector.problems.push(problem);
            continue;
        };
        match inside(main_repo, &path) {
            Ok(Some(_)) if !links.contains(&path) => links.push(path),
            Ok(_) => {}
            Err(reason) => collector.problems.push(Problem::new(path, reason)),
        }
    }
    links.sort();
    for raw in &config.copy_paths {
        match relative_path(raw) {
            Some(path) => collector.add(&path, &|_| true),
            None => {
                let problem = Problem::new(raw.clone(), Reason::NotInRepository);
                collector.problems.push(problem);
            }
        }
    }
    if let Some(include) = &include {
        add_included(&mut collector, include)?;
    }
    // A copy below a link would be written into the main checkout.
    let copies = collector
        .copies
        .into_iter()
        .filter(|path| {
            !links
                .iter()
                .any(|link| path == link || path.starts_with(&format!("{link}/")))
        })
        .collect();
    let mut plan = Plan {
        has_json_config,
        has_worktree_include: include.is_some(),
        config,
        copies,
        links,
        problems: collector.problems,
    };
    if collector.full {
        // A part of the list would be worse than none of it.
        plan.copies.clear();
    }
    Ok(plan)
}

/// Files `.worktreeinclude` selects among those Git ignores.
fn add_included(collector: &mut Collector, include: &str) -> Result<(), String> {
    let git = |args: &[&str]| crate::git::git(collector.root, args);
    let ignore_case = git(&["config", "--type=bool", "core.ignorecase"])
        .is_ok_and(|value| value.trim() == "true");
    let mut patterns = Vec::new();
    let mut problems = Vec::new();
    for line in include.lines() {
        match Pattern::parse(line, ignore_case) {
            Some(Ok(pattern)) => patterns.push(pattern),
            Some(Err(())) => problems.push(Problem::new(line, Reason::Pattern)),
            None => {}
        }
    }
    let ignored = if patterns.is_empty() {
        String::new()
    } else {
        // Folders ignored as a whole come back as one entry.
        git(&[
            "ls-files",
            "-z",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
        ])?
    };
    collector.problems.append(&mut problems);
    for entry in ignored.split('\0').filter(|entry| !entry.is_empty()) {
        let path = entry.trim_end_matches('/');
        let folder = path.len() < entry.len();
        // Ignored entries inside Git's folder do not exist; an odd name is skipped.
        let Some(path) = relative_path(path) else {
            continue;
        };
        if selects(&patterns, &path, folder)
            || (folder
                && patterns
                    .iter()
                    .any(|pattern| pattern.reaches_into(&path, ignore_case)))
        {
            collector.add(&path, &|file| selects(&patterns, file, false));
        }
    }
    Ok(())
}

/// Inspect what a repository asks for, whether that is approved, and what
/// happened last.
pub fn inspect_repo(repo_root: &Path) -> WorktreeHookInspection {
    let repo_key = canonical_repo_key(repo_root);
    let (plan, config_error) = if crate::files::remote::is_remote(repo_root) {
        (Plan::default(), None)
    } else {
        match load_plan(repo_root) {
            Ok(plan) => (plan, None),
            Err(error) => (Plan::default(), Some(error)),
        }
    };
    WorktreeHookInspection {
        trust_status: trust_status_for(&repo_key, &plan),
        cleanup_trusted: cleanup_trusted(&repo_key, &plan.config),
        latest_status: lookup(status_store(), &repo_key),
        repo_key,
        plan,
        config_error,
    }
}

/// Copy one approved file. Both sides are checked level by level first.
fn copy_file(main_repo: &Path, worktree: &Path, relative: &str) -> Result<(), Reason> {
    let io = |error: std::io::Error| Reason::Io(error.to_string());
    match inside(main_repo, relative)? {
        Some(meta) if meta.is_file() => {}
        _ => return Err(io(std::io::ErrorKind::NotFound.into())),
    }
    if inside(worktree, relative)?.is_some_and(|meta| !meta.is_file()) {
        return Err(Reason::Exists);
    }
    let target = worktree.join(relative);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(io)?;
    }
    std::fs::copy(main_repo.join(relative), target).map_err(io)?;
    Ok(())
}

/// Link `relative` in the worktree to the main checkout.
fn link_path(main_repo: &Path, worktree: &Path, relative: &str) -> Result<(), Reason> {
    let io = |error: std::io::Error| Reason::Io(error.to_string());
    let Some(source) = inside(main_repo, relative)? else {
        return Err(io(std::io::ErrorKind::NotFound.into()));
    };
    if inside(worktree, relative)?.is_some() {
        return Err(Reason::Exists);
    }
    let (from, to) = (main_repo.join(relative), worktree.join(relative));
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(io)?;
    }
    #[cfg(unix)]
    {
        let _ = source;
        std::os::unix::fs::symlink(from, to).map_err(io)
    }
    #[cfg(windows)]
    {
        if source.is_dir() {
            junction(&from, &to).map_err(io)
        } else {
            std::os::windows::fs::symlink_file(from, to).map_err(io)
        }
    }
}

/// Create a directory junction, which unlike a symbolic link needs no
/// privilege. The path goes to Windows as data and never through a shell.
#[cfg(windows)]
fn junction(target: &Path, link: &Path) -> std::io::Result<()> {
    use std::os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::{
        Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT},
        System::IO::DeviceIoControl,
    };
    const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
    const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
    const MAX_DATA: usize = 16 * 1024;

    let target = std::path::absolute(target)?;
    let wide: Vec<u16> = target.as_os_str().encode_wide().collect();
    let verbatim: Vec<u16> = r"\\?\".encode_utf16().collect();
    let print = wide.strip_prefix(&verbatim[..]).unwrap_or(&wide);
    if print.get(1) != Some(&u16::from(b':')) {
        return Err(std::io::Error::other(
            "Windows can only link folders on a local drive",
        ));
    }
    let substitute: Vec<u16> = r"\??\"
        .encode_utf16()
        .chain(print.iter().copied())
        .collect();
    let bytes = |text: &[u16]| text.len() * 2;
    // Two lengths and offsets, then both names, each with a final zero.
    let data = 8 + bytes(&substitute) + 2 + bytes(print) + 2;
    if data > MAX_DATA {
        return Err(std::io::ErrorKind::InvalidFilename.into());
    }
    let mut buffer = Vec::with_capacity(8 + data);
    buffer.extend(IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
    for value in [
        data,
        0,
        0,
        bytes(&substitute),
        bytes(&substitute) + 2,
        bytes(print),
    ] {
        buffer.extend((value as u16).to_le_bytes());
    }
    for unit in substitute.iter().chain(&[0]).chain(print).chain(&[0]) {
        buffer.extend(unit.to_le_bytes());
    }

    std::fs::create_dir(link)?;
    let set = || {
        let folder = std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(link)?;
        let mut returned = 0;
        // SAFETY: `buffer` is a complete REPARSE_DATA_BUFFER of the given
        // size, and the handle stays open for the call.
        let done = unsafe {
            DeviceIoControl(
                folder.as_raw_handle(),
                FSCTL_SET_REPARSE_POINT,
                buffer.as_ptr().cast(),
                buffer.len() as u32,
                std::ptr::null_mut(),
                0,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        if done == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    };
    set().inspect_err(|_| {
        let _ = std::fs::remove_dir(link);
    })
}

/// Remove a link itself, never what it points to.
pub fn remove_link_only(path: &Path) -> Result<(), String> {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return Ok(());
    };
    if !is_link(&meta) {
        return Ok(());
    }
    #[cfg(windows)]
    let removed = {
        use std::os::windows::fs::FileTypeExt;
        if meta.file_type().is_symlink_file() {
            std::fs::remove_file(path)
        } else {
            std::fs::remove_dir(path)
        }
    };
    #[cfg(not(windows))]
    let removed = std::fs::remove_file(path);
    removed.map_err(|e| format!("Failed to remove the link {}: {e}", path.display()))
}

/// The worktree's own folder inside the repository's `.git`.
fn link_record(worktree: &Path) -> Option<PathBuf> {
    let folder = crate::git::git(worktree, &["rev-parse", "--absolute-git-dir"]).ok()?;
    Some(Path::new(folder.trim_end_matches(['\r', '\n'])).join(LINK_RECORD))
}

/// Take away the links in a worktree before Git or `remove_dir_all` deletes
/// its folder, so nothing can delete the main checkout's files through them:
/// those Natsu made, and any at the top of the worktree.
pub fn unlink_worktree_links(worktree: &Path) -> Result<(), String> {
    if !worktree.exists() {
        return Ok(());
    }
    let made: Vec<String> = link_record(worktree)
        .and_then(|record| std::fs::read_to_string(record).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    for relative in made.iter().filter_map(|path| relative_path(path)) {
        // Only the last part may be a link: another one above it leads
        // somewhere this worktree does not own.
        let parent = relative.rsplit_once('/').map(|(parent, _)| parent);
        if parent.is_none_or(|parent| matches!(inside(worktree, parent), Ok(Some(_)))) {
            remove_link_only(&worktree.join(&relative))?;
        }
    }
    for entry in std::fs::read_dir(worktree).into_iter().flatten().flatten() {
        remove_link_only(&entry.path())?;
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
    project_env: &HashMap<String, String>,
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
    for (key, value) in project_env {
        if !crate::project_env::is_reserved_key(key) {
            command.env(key, value);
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
fn run_single_hook_command(
    script: &str,
    worktree_path: &Path,
    main_repo: &Path,
    branch: Option<&str>,
    timeout: Duration,
    project_env: &crate::project_env::ResolvedProjectEnv,
) -> Result<HookCommandOutput, String> {
    let mut command =
        build_hook_command(script, worktree_path, main_repo, branch, &project_env.env);

    let failed = |e| format!("Failed to start hook command `{script}`: {e}");
    // A job of its own, so what the command left running ends with it.
    #[cfg(windows)]
    let (mut child, _job_guard) = crate::process::spawn_scoped(&mut command)
        .map(|(child, job)| (child, Some(job)))
        .or_else(|_| crate::process::spawn(&mut command).map(|child| (child, None)))
        .map_err(failed)?;
    #[cfg(not(windows))]
    let mut child = crate::process::spawn(&mut command).map_err(failed)?;
    let _registration = crate::process::register(child.id());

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
    let stdout = crate::project_env::redact_secrets(
        &stdout_handle.join().unwrap_or_default(),
        &project_env.secret_values,
    );
    let stderr = crate::project_env::redact_secrets(
        &stderr_handle.join().unwrap_or_default(),
        &project_env.secret_values,
    );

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
fn format_hook_failure(phase: Phase, out: &HookCommandOutput) -> String {
    let phase = match phase {
        Phase::Setup => "setup",
        Phase::Cleanup => "cleanup",
    };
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
    let separator = if details.is_empty() { "" } else { ": " };
    format!(
        "Worktree {phase} command `{}` {reason}{separator}{details}",
        out.command
    )
}

/// Where a repository's commands run.
#[derive(Clone)]
struct Checkout {
    main: PathBuf,
    path: PathBuf,
    branch: Option<String>,
}

/// Run the commands one after another; the first failure ends it.
fn run_commands(
    commands: &[String],
    phase: Phase,
    at: &Checkout,
    timeout: Duration,
) -> Result<(), String> {
    let project_env = crate::project_env::resolve_synced_for_repo(&at.main);
    for script in commands {
        let output = run_single_hook_command(
            script,
            &at.path,
            &at.main,
            at.branch.as_deref(),
            timeout,
            &project_env,
        )?;
        if !output.success {
            return Err(format_hook_failure(phase, &output));
        }
    }
    Ok(())
}

/// The paths among `paths` that Git ignores in `worktree`.
fn ignored_only(worktree: &Path, paths: &[String]) -> Result<Vec<String>, String> {
    let mut command = Command::new("git");
    command
        .args(["check-ignore", "-z", "--stdin"])
        .current_dir(worktree)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    crate::process::configure_child(&mut command);
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    let mut stdin = child.stdin.take().ok_or("Git has no input")?;
    let list = paths
        .iter()
        .flat_map(|path| [path, "\0"])
        .collect::<String>();
    // Written on its own thread: Git answers while it still reads.
    let writer = std::thread::spawn(move || stdin.write_all(list.as_bytes()));
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    let _ = writer.join();
    Ok(String::from_utf8_lossy(&output.stdout)
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect())
}

/// Set up a new worktree as the repository asks, if the user approved exactly
/// that; otherwise only note that it was skipped. A file or link that does
/// not work is left out and reported. Only a failed setup command is an
/// error, and the caller then takes the worktree away again.
///
/// `seeded` is for an agent's worktree that already holds the lead's changes:
/// it gets only files Git ignores, and its setup always finishes first, so
/// none of it counts as the agent's work.
pub fn apply_on_create(
    main_repo: &Path,
    worktree: &Path,
    branch: Option<&str>,
    seeded: bool,
) -> Result<(), String> {
    let repo_key = canonical_repo_key(main_repo);
    let mut status = HookStatusSnapshot {
        worktree_path: worktree.to_string_lossy().into_owned(),
        ..Default::default()
    };
    let plan = match load_plan(main_repo) {
        Ok(plan) => plan,
        Err(error) => {
            // Nobody can approve what cannot be read, and that must not keep
            // the user from creating worktrees.
            status.error = Some(error);
            record_status(&repo_key, status);
            return Ok(());
        }
    };
    match trust_status_for(&repo_key, &plan) {
        TrustStatus::Nothing => return Ok(()),
        TrustStatus::Trusted => {}
        TrustStatus::Untrusted | TrustStatus::Modified => {
            status.skipped = true;
            record_status(&repo_key, status);
            return Ok(());
        }
    }
    let copies = if seeded {
        ignored_only(worktree, &plan.copies)?
    } else {
        plan.copies
    };
    for path in copies {
        match copy_file(main_repo, worktree, &path) {
            Ok(()) => status.copied.push(path),
            Err(reason) => status.problems.push(Problem { path, reason }),
        }
    }
    for path in plan.links {
        match link_path(main_repo, worktree, &path) {
            Ok(()) => status.linked.push(path),
            Err(reason) => status.problems.push(Problem { path, reason }),
        }
    }
    if !status.linked.is_empty() {
        let record = link_record(worktree).ok_or("The worktree has no Git folder")?;
        let list = serde_json::to_string(&status.linked).map_err(|e| e.to_string())?;
        std::fs::write(record, list).map_err(|e| e.to_string())?;
    }
    if plan.config.setup.is_empty() {
        record_status(&repo_key, status);
        return Ok(());
    }
    status.running = true;
    record_status(&repo_key, status.clone());
    let at = Checkout {
        main: main_repo.to_path_buf(),
        path: worktree.to_path_buf(),
        branch: branch.map(str::to_owned),
    };
    let timeout = plan.config.effective_timeout();
    let commands = plan.config.setup;
    let run = move || {
        let result = run_commands(&commands, Phase::Setup, &at, timeout);
        status.running = false;
        status.error = result.clone().err();
        record_status(&repo_key, status);
        result
    };
    if plan.config.wait_for_setup || seeded {
        run()
    } else {
        std::thread::spawn(run);
        Ok(())
    }
}

/// Run the approved cleanup commands of a worktree that is about to be
/// deleted. Nothing is deleted yet, so the caller can report a failure and
/// let the user delete the worktree without them.
pub fn run_cleanup(main_repo: &Path, worktree: &Path, branch: Option<&str>) -> Result<(), String> {
    if crate::files::remote::is_remote(main_repo) || !worktree.exists() {
        return Ok(());
    }
    let repo_key = canonical_repo_key(main_repo);
    let Ok((_, config)) = read_config(main_repo) else {
        return Ok(());
    };
    if config.cleanup.is_empty() || !cleanup_trusted(&repo_key, &config) {
        return Ok(());
    }
    let mut status = HookStatusSnapshot {
        worktree_path: worktree.to_string_lossy().into_owned(),
        phase: Phase::Cleanup,
        running: true,
        ..Default::default()
    };
    record_status(&repo_key, status.clone());
    let at = Checkout {
        main: main_repo.to_path_buf(),
        path: worktree.to_path_buf(),
        branch: branch.map(str::to_owned),
    };
    let result = run_commands(
        &config.cleanup,
        Phase::Cleanup,
        &at,
        config.effective_timeout(),
    );
    status.running = false;
    status.error = result.clone().err();
    record_status(&repo_key, status);
    result
}

#[cfg(test)]
mod tests;
