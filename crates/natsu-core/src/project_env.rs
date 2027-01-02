//! Project-level environment variables, OS keyring secrets vault, output
//! redaction, and composer paste leak detection.
//!
//! Non-sensitive `KEY=VALUE` pairs and secret metadata (`key`, `scope`,
//! `updated_at`) are persisted in `Workspace.project_env`. Plaintext secret
//! values are stored exclusively in the OS keyring under
//! [`SECRET_KEYRING_SERVICE`] and resolved in memory when launching agents,
//! embedded terminals, or local worktree hooks.
use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock, RwLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// OS keyring service namespace for per-project secrets.
pub const SECRET_KEYRING_SERVICE: &str = "com.chenruot.natsu.project-secrets";

/// Placeholder written in place of redacted secret values in hook logs.
pub const REDACTED_PLACEHOLDER: &str = "[REDACTED]";

/// Filename prefix for 24-hour temporary secure secret reference files.
pub const SECRET_TEMP_PREFIX: &str = "natsu-secret-ref-";

/// Time-to-live for temporary secure secret reference files (24 hours).
pub const SECRET_TEMP_TTL: Duration = Duration::from_secs(24 * 60 * 60);

const RESERVED_PREFIXES: [&str; 4] = [
    "NATSU_CONTROL_",
    "NATSU_APP_",
    "NATSU_WORKTREE_",
    "NATSU_WORKSPACE_",
];

const RESERVED_EXACT: [&str; 1] = ["NATSU_MAIN_REPO_PATH"];

/// A non-sensitive environment variable persisted for a project.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ProjectEnvVar {
    pub key: String,
    pub value: String,
}

/// Metadata for a project secret whose value lives in the OS keyring.
/// Plaintext secret values are never stored in this struct.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ProjectSecretMeta {
    pub key: String,
    pub scope: String,
    pub updated_at: u64,
}

/// Per-project environment configuration persisted in `Workspace`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ProjectEnvConfig {
    pub vars: Vec<ProjectEnvVar>,
    pub secrets: Vec<ProjectSecretMeta>,
}

impl ProjectEnvConfig {
    pub fn is_empty(&self) -> bool {
        self.vars.is_empty() && self.secrets.is_empty()
    }

    pub fn normalize(&mut self) {
        let mut seen_vars = HashSet::new();
        let mut vars = Vec::with_capacity(self.vars.len());
        for mut var in self.vars.drain(..) {
            var.key = var.key.trim().to_owned();
            if validate_env_key(&var.key).is_ok() && seen_vars.insert(var.key.clone()) {
                vars.push(var);
            }
        }
        self.vars = vars;

        let mut seen_secrets = HashSet::new();
        let mut secrets = Vec::with_capacity(self.secrets.len());
        for mut meta in self.secrets.drain(..) {
            meta.key = meta.key.trim().to_owned();
            if meta.scope.trim().is_empty() {
                meta.scope = "project".to_owned();
            } else {
                meta.scope = meta.scope.trim().to_owned();
            }
            if validate_env_key(&meta.key).is_ok() && seen_secrets.insert(meta.key.clone()) {
                secrets.push(meta);
            }
        }
        self.secrets = secrets;
    }

    pub fn upsert_var(&mut self, key: String, value: String) -> Result<(), EnvKeyError> {
        let key = key.trim().to_owned();
        validate_env_key(&key)?;
        if let Some(existing) = self.vars.iter_mut().find(|v| v.key == key) {
            existing.value = value;
        } else {
            self.vars.push(ProjectEnvVar { key, value });
        }
        Ok(())
    }

    pub fn remove_var(&mut self, key: &str) -> bool {
        let before = self.vars.len();
        self.vars.retain(|v| v.key != key);
        self.vars.len() != before
    }

    pub fn upsert_secret_meta(&mut self, key: String, scope: &str) -> Result<(), EnvKeyError> {
        let key = key.trim().to_owned();
        validate_env_key(&key)?;
        let scope = if scope.trim().is_empty() {
            "project".to_owned()
        } else {
            scope.trim().to_owned()
        };
        let now = unix_now();
        if let Some(existing) = self.secrets.iter_mut().find(|s| s.key == key) {
            existing.scope = scope;
            existing.updated_at = now;
        } else {
            self.secrets.push(ProjectSecretMeta {
                key,
                scope,
                updated_at: now,
            });
        }
        Ok(())
    }

    pub fn remove_secret_meta(&mut self, key: &str) -> bool {
        let before = self.secrets.len();
        self.secrets.retain(|s| s.key != key);
        self.secrets.len() != before
    }
}

/// Reason a candidate environment variable name was rejected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnvKeyError {
    Empty,
    InvalidCharacters(String),
    Reserved(String),
}

impl std::fmt::Display for EnvKeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(f, "Variable name cannot be empty."),
            Self::InvalidCharacters(key) => write!(
                f,
                "Invalid variable name `{key}`: use letters, digits, and underscores only."
            ),
            Self::Reserved(key) => write!(
                f,
                "`{key}` uses a reserved internal Natsu prefix and cannot be overridden."
            ),
        }
    }
}

/// Returns true if `key` is an internal Natsu variable that user project
/// configuration must never override.
pub fn is_reserved_key(key: &str) -> bool {
    let upper = key.trim().to_ascii_uppercase();
    if RESERVED_PREFIXES
        .iter()
        .any(|prefix| upper.starts_with(prefix))
    {
        return true;
    }
    if RESERVED_EXACT.iter().any(|exact| upper == *exact) {
        return true;
    }
    crate::control::ENV_KEYS
        .iter()
        .chain(crate::workspace_bridge::KEYS.iter())
        .any(|reserved| upper == *reserved)
}

/// Validates an environment variable identifier and rejects reserved Natsu keys.
pub fn validate_env_key(key: &str) -> Result<(), EnvKeyError> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return Err(EnvKeyError::Empty);
    }
    let mut chars = trimmed.chars();
    let Some(first) = chars.next() else {
        return Err(EnvKeyError::Empty);
    };
    let valid_first = first.is_ascii_alphabetic() || first == '_';
    let valid_rest = chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !valid_first || !valid_rest {
        return Err(EnvKeyError::InvalidCharacters(trimmed.to_owned()));
    }
    if is_reserved_key(trimmed) {
        return Err(EnvKeyError::Reserved(trimmed.to_owned()));
    }
    Ok(())
}

/// Returns true when a project path points to a remote host (`remote://...`).
pub fn is_remote_project(project_path: &str) -> bool {
    project_path.starts_with("remote://")
}

/// Heuristic indicating whether a key name likely holds a secret.
pub fn key_looks_secret(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    [
        "SECRET",
        "TOKEN",
        "API_KEY",
        "APIKEY",
        "PASSWORD",
        "PASSWD",
        "PRIVATE_KEY",
        "CREDENTIAL",
        "AUTH_KEY",
        "ACCESS_KEY",
        "SIGNING_KEY",
        "WEBHOOK_SECRET",
    ]
    .iter()
    .any(|needle| upper.contains(needle))
}

/// A parsed `KEY=VALUE` entry from a `.env` block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedEnvEntry {
    pub key: String,
    pub value: String,
    pub looks_secret: bool,
}

/// A parse error for a single line in a `.env` block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvParseError {
    pub line: usize,
    pub key: Option<String>,
    pub message: String,
}

/// Result of parsing a multi-line `.env` text block.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EnvParseResult {
    pub entries: Vec<ParsedEnvEntry>,
    pub errors: Vec<EnvParseError>,
}

/// Parses a multi-line `.env` text block into validated `KEY=VALUE` entries.
pub fn parse_env_block(input: &str) -> EnvParseResult {
    let mut result = EnvParseResult::default();
    let mut index_by_key: HashMap<String, usize> = HashMap::new();

    for (idx, raw_line) in input.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let body = trimmed
            .strip_prefix("export ")
            .or_else(|| trimmed.strip_prefix("export\t"))
            .map(str::trim_start)
            .unwrap_or(trimmed);

        let Some((raw_key, raw_val)) = body.split_once('=') else {
            result.errors.push(EnvParseError {
                line: line_no,
                key: None,
                message: format!("Line {line_no}: expected KEY=VALUE."),
            });
            continue;
        };

        let key = raw_key.trim();
        if let Err(err) = validate_env_key(key) {
            result.errors.push(EnvParseError {
                line: line_no,
                key: (!key.is_empty()).then(|| key.to_owned()),
                message: format!("Line {line_no}: {err}"),
            });
            continue;
        }

        let value = parse_env_value(raw_val);
        let looks_secret = key_looks_secret(key) || !detect_pasted_secrets(&value).is_empty();
        let entry = ParsedEnvEntry {
            key: key.to_owned(),
            value,
            looks_secret,
        };
        if let Some(&existing_ix) = index_by_key.get(key) {
            result.entries[existing_ix] = entry;
        } else {
            index_by_key.insert(key.to_owned(), result.entries.len());
            result.entries.push(entry);
        }
    }

    result
}

fn parse_env_value(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(c);
            }
        }
        return out;
    }
    if trimmed.len() >= 2 && trimmed.starts_with('\'') && trimmed.ends_with('\'') {
        return trimmed[1..trimmed.len() - 1].to_owned();
    }
    // Strip unquoted inline `# comment` only when preceded by whitespace.
    let mut prev_ws = false;
    for (byte_idx, ch) in trimmed.char_indices() {
        if ch == '#' && prev_ws {
            return trimmed[..byte_idx].trim_end().to_owned();
        }
        prev_ws = ch.is_whitespace();
    }
    trimmed.to_owned()
}

/// Abstract secret storage backend (OS keyring in production, in-memory in tests).
pub trait SecretVault: Send + Sync {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, String>;
    fn set(&self, service: &str, account: &str, value: &str) -> Result<(), String>;
    fn delete(&self, service: &str, account: &str) -> Result<(), String>;
}

struct OsKeyringVault;

impl SecretVault for OsKeyringVault {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, String> {
        let entry = keyring::Entry::new(service, account).map_err(|e| e.to_string())?;
        match entry.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(err.to_string()),
        }
    }

    fn set(&self, service: &str, account: &str, value: &str) -> Result<(), String> {
        let entry = keyring::Entry::new(service, account).map_err(|e| e.to_string())?;
        entry.set_password(value).map_err(|e| e.to_string())
    }

    fn delete(&self, service: &str, account: &str) -> Result<(), String> {
        let entry = keyring::Entry::new(service, account).map_err(|e| e.to_string())?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(err.to_string()),
        }
    }
}

/// In-memory vault for deterministic tests without requiring a live OS keyring.
#[derive(Default)]
pub struct MemorySecretVault {
    entries: RwLock<HashMap<(String, String), String>>,
}

impl SecretVault for MemorySecretVault {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, String> {
        let guard = self.entries.read().map_err(|e| e.to_string())?;
        Ok(guard
            .get(&(service.to_owned(), account.to_owned()))
            .cloned())
    }

    fn set(&self, service: &str, account: &str, value: &str) -> Result<(), String> {
        let mut guard = self.entries.write().map_err(|e| e.to_string())?;
        guard.insert((service.to_owned(), account.to_owned()), value.to_owned());
        Ok(())
    }

    fn delete(&self, service: &str, account: &str) -> Result<(), String> {
        let mut guard = self.entries.write().map_err(|e| e.to_string())?;
        guard.remove(&(service.to_owned(), account.to_owned()));
        Ok(())
    }
}

fn vault_slot() -> &'static RwLock<Arc<dyn SecretVault>> {
    static VAULT: OnceLock<RwLock<Arc<dyn SecretVault>>> = OnceLock::new();
    VAULT.get_or_init(|| RwLock::new(Arc::new(OsKeyringVault)))
}

fn active_vault() -> Arc<dyn SecretVault> {
    vault_slot()
        .read()
        .map(|guard| Arc::clone(&*guard))
        .unwrap_or_else(|_| Arc::new(OsKeyringVault))
}

/// Overrides the active secret vault backend (used in tests).
pub fn set_secret_vault_for_tests(vault: Arc<dyn SecretVault>) -> Arc<dyn SecretVault> {
    let mut guard = vault_slot().write().unwrap_or_else(|e| e.into_inner());
    std::mem::replace(&mut *guard, vault)
}

/// Computes a stable, normalized keyring account identifier for `(project_path, key)`.
pub fn keyring_account(project_path: &str, key: &str) -> String {
    let normalized = normalize_project_key(project_path);
    let mut hasher = Sha256::new();
    hasher.update(normalized.as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(32);
    for byte in &digest[..16] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    format!("{hex}:{}", key.trim())
}

fn normalize_project_key(project_path: &str) -> String {
    let trimmed = project_path.trim().trim_end_matches(['/', '\\']);
    #[cfg(windows)]
    {
        trimmed.replace('/', "\\").to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        trimmed.to_owned()
    }
}

/// Stores a project secret value in the OS keyring.
pub fn set_secret(project_path: &str, key: &str, value: &str) -> Result<(), String> {
    if is_remote_project(project_path) {
        return Err("Project secrets are only available for local projects.".into());
    }
    validate_env_key(key).map_err(|e| e.to_string())?;
    let account = keyring_account(project_path, key);
    active_vault().set(SECRET_KEYRING_SERVICE, &account, value)
}

/// Reads a project secret value from the OS keyring.
pub fn get_secret(project_path: &str, key: &str) -> Result<Option<String>, String> {
    if is_remote_project(project_path) {
        return Ok(None);
    }
    validate_env_key(key).map_err(|e| e.to_string())?;
    let account = keyring_account(project_path, key);
    active_vault().get(SECRET_KEYRING_SERVICE, &account)
}

/// Deletes a project secret value from the OS keyring.
pub fn delete_secret(project_path: &str, key: &str) -> Result<(), String> {
    if is_remote_project(project_path) {
        return Ok(());
    }
    let account = keyring_account(project_path, key);
    active_vault().delete(SECRET_KEYRING_SERVICE, &account)
}

/// Resolved environment variables and secret values ready for in-memory
/// injection into a child process.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResolvedProjectEnv {
    pub env: HashMap<String, String>,
    pub secret_values: Vec<String>,
    pub missing_secrets: Vec<String>,
    pub warnings: Vec<String>,
}

/// Resolves a local project's plain variables and OS keyring secrets in memory.
/// Returns an empty result for `remote://` projects and strips any reserved keys.
pub fn resolve_project_env(project_path: &str, config: &ProjectEnvConfig) -> ResolvedProjectEnv {
    let mut resolved = ResolvedProjectEnv::default();
    if is_remote_project(project_path) || config.is_empty() {
        return resolved;
    }

    for var in &config.vars {
        let key = var.key.trim();
        if validate_env_key(key).is_err() {
            continue;
        }
        resolved.env.insert(key.to_owned(), var.value.clone());
    }

    for meta in &config.secrets {
        let key = meta.key.trim();
        if validate_env_key(key).is_err() {
            continue;
        }
        match get_secret(project_path, key) {
            Ok(Some(value)) => {
                if !value.is_empty() {
                    resolved.secret_values.push(value.clone());
                }
                resolved.env.insert(key.to_owned(), value);
            }
            Ok(None) => {
                resolved.missing_secrets.push(key.to_owned());
            }
            Err(err) => {
                resolved.missing_secrets.push(key.to_owned());
                resolved
                    .warnings
                    .push(format!("Could not read secret `{key}`: {err}"));
            }
        }
    }

    resolved
}

fn synced_configs() -> &'static RwLock<HashMap<String, ProjectEnvConfig>> {
    static CONFIGS: OnceLock<RwLock<HashMap<String, ProjectEnvConfig>>> = OnceLock::new();
    CONFIGS.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Synchronizes persisted `Workspace.project_env` configs into `natsu-core`
/// so headless subsystems like worktree hooks can resolve them.
pub fn sync_project_configs(configs: &HashMap<String, ProjectEnvConfig>) {
    if let Ok(mut guard) = synced_configs().write() {
        *guard = configs.clone();
    }
}

/// Finds the matching project key & config for a directory or Git worktree path.
pub fn match_project_for_path<'a>(
    path: &Path,
    configs: &'a HashMap<String, ProjectEnvConfig>,
) -> Option<(&'a str, &'a ProjectEnvConfig)> {
    let raw = path.to_string_lossy();
    if is_remote_project(&raw) {
        return None;
    }
    if let Some((key, cfg)) = configs.get_key_value(raw.as_ref()) {
        return Some((key.as_str(), cfg));
    }

    let candidates = candidate_project_keys(path);
    for (key, cfg) in configs {
        if is_remote_project(key) {
            continue;
        }
        let norm_key = normalize_project_key(key);
        if candidates.iter().any(|c| c == &norm_key) {
            return Some((key.as_str(), cfg));
        }
        if let Ok(canon_key) = std::fs::canonicalize(key) {
            let norm_canon = normalize_project_key(&canon_key.to_string_lossy());
            if candidates.iter().any(|c| c == &norm_canon) {
                return Some((key.as_str(), cfg));
            }
        }
    }
    None
}

fn candidate_project_keys(path: &Path) -> Vec<String> {
    let mut keys = Vec::new();
    let mut push_path = |p: &Path| {
        let norm = normalize_project_key(&p.to_string_lossy());
        if !keys.contains(&norm) {
            keys.push(norm);
        }
        if let Ok(canon) = std::fs::canonicalize(p) {
            let norm_c = normalize_project_key(&canon.to_string_lossy());
            if !keys.contains(&norm_c) {
                keys.push(norm_c);
            }
        }
    };

    push_path(path);
    if let Some(main_repo) = resolve_worktree_main_repo(path) {
        push_path(&main_repo);
    }
    keys
}

/// Pure-filesystem resolution of a Git worktree's main repository root via
/// `.git` (`gitdir: ...`) and `commondir`. Returns `None` if `path` is not a
/// linked worktree.
fn resolve_worktree_main_repo(path: &Path) -> Option<PathBuf> {
    let dot_git = path.join(".git");
    if !dot_git.is_file() {
        return None;
    }
    let content = std::fs::read_to_string(&dot_git).ok()?;
    let gitdir_raw = content.trim().strip_prefix("gitdir:")?.trim();
    let gitdir = if Path::new(gitdir_raw).is_absolute() {
        PathBuf::from(gitdir_raw)
    } else {
        path.join(gitdir_raw)
    };
    let commondir_file = gitdir.join("commondir");
    let common_dir = if commondir_file.is_file() {
        let rel = std::fs::read_to_string(&commondir_file).ok()?;
        let rel = rel.trim();
        if Path::new(rel).is_absolute() {
            PathBuf::from(rel)
        } else {
            gitdir.join(rel)
        }
    } else {
        // Fallback: `<main>/.git/worktrees/<name>` -> parent of `worktrees`
        gitdir.parent()?.parent()?.to_path_buf()
    };
    let common_dir = std::fs::canonicalize(&common_dir).unwrap_or(common_dir);
    if common_dir.file_name().and_then(|n| n.to_str()) == Some(".git") {
        common_dir.parent().map(Path::to_path_buf)
    } else {
        Some(common_dir)
    }
}

/// Resolves synced project environment variables and secrets for a local
/// repository (used by worktree setup/cleanup hooks).
pub fn resolve_synced_for_repo(main_repo: &Path) -> ResolvedProjectEnv {
    let Ok(guard) = synced_configs().read() else {
        return ResolvedProjectEnv::default();
    };
    match match_project_for_path(main_repo, &guard) {
        Some((project_key, config)) => resolve_project_env(project_key, config),
        None => ResolvedProjectEnv::default(),
    }
}

/// Replaces all exact occurrences of injected secret values in `text` with
/// `[REDACTED]`, sorting longest-first to avoid partial leaks.
pub fn redact_secrets(text: &str, secret_values: &[String]) -> String {
    if text.is_empty() || secret_values.is_empty() {
        return text.to_owned();
    }
    let mut values: Vec<&str> = secret_values
        .iter()
        .map(String::as_str)
        .filter(|v| !v.is_empty())
        .collect();
    if values.is_empty() {
        return text.to_owned();
    }
    values.sort_by_key(|v| std::cmp::Reverse(v.len()));
    values.dedup();

    let mut redacted = text.to_owned();
    for secret in values {
        if redacted.contains(secret) {
            redacted = redacted.replace(secret, REDACTED_PLACEHOLDER);
        }
    }
    redacted
}

/// A suspected secret found in text pasted into the conversation composer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetectedSecret {
    pub kind: &'static str,
    pub suggested_key: String,
    pub raw_value: String,
    /// Byte span in the original pasted text covering the secret value itself.
    pub value_span: Range<usize>,
    /// Optional `KEY` name if the secret appeared inside a `KEY=VALUE` assignment.
    pub assignment_key: Option<String>,
}

struct SecretPattern {
    kind: &'static str,
    default_key: &'static str,
    regex: Regex,
}

fn secret_patterns() -> &'static [SecretPattern] {
    static PATTERNS: OnceLock<Vec<SecretPattern>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        vec![
            SecretPattern {
                kind: "Anthropic API Key",
                default_key: "ANTHROPIC_API_KEY",
                regex: Regex::new(r"\bsk-ant-[A-Za-z0-9_-]{20,}\b").unwrap(),
            },
            SecretPattern {
                kind: "OpenAI API Key",
                default_key: "OPENAI_API_KEY",
                regex: Regex::new(r"\bsk-proj-[A-Za-z0-9_-]{20,}\b").unwrap(),
            },
            SecretPattern {
                kind: "OpenAI API Key",
                default_key: "OPENAI_API_KEY",
                regex: Regex::new(r"\bsk-[A-Za-z0-9]{20,}\b").unwrap(),
            },
            SecretPattern {
                kind: "GitHub Token",
                default_key: "GITHUB_TOKEN",
                regex: Regex::new(r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{20,}\b").unwrap(),
            },
            SecretPattern {
                kind: "GitHub Token",
                default_key: "GITHUB_TOKEN",
                regex: Regex::new(r"\bgithub_pat_[A-Za-z0-9_]{20,}\b").unwrap(),
            },
            SecretPattern {
                kind: "AWS Access Key",
                default_key: "AWS_ACCESS_KEY_ID",
                regex: Regex::new(r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b").unwrap(),
            },
            SecretPattern {
                kind: "Stripe Secret Key",
                default_key: "STRIPE_SECRET_KEY",
                regex: Regex::new(r"\b(?:sk|rk)_(?:live|test)_[A-Za-z0-9]{16,}\b").unwrap(),
            },
            SecretPattern {
                kind: "Google API Key",
                default_key: "GOOGLE_API_KEY",
                regex: Regex::new(r"\bAIza[0-9A-Za-z_-]{30,}\b").unwrap(),
            },
            SecretPattern {
                kind: "Slack Token",
                default_key: "SLACK_TOKEN",
                regex: Regex::new(r"\bxox[baprs]-[0-9A-Za-z-]{10,}\b").unwrap(),
            },
        ]
    })
}

fn assignment_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?m)^[ \t]*(?:export[ \t]+)?([A-Za-z_][A-Za-z0-9_]*)[ \t]*=[ \t]*["']?([^\s"'#]+)["']?"#,
        )
        .unwrap()
    })
}

/// Detects common API keys and high-entropy `KEY=VALUE` secret assignments in
/// pasted text.
pub fn detect_pasted_secrets(text: &str) -> Vec<DetectedSecret> {
    if text.trim().is_empty() {
        return Vec::new();
    }

    let mut detections: Vec<DetectedSecret> = Vec::new();

    // 1. Check explicit `KEY=VALUE` assignments first so we capture the user's
    //    exact variable name when present.
    for caps in assignment_regex().captures_iter(text) {
        let Some(key_match) = caps.get(1) else {
            continue;
        };
        let Some(val_match) = caps.get(2) else {
            continue;
        };
        let key = key_match.as_str();
        let val = val_match.as_str();
        if is_placeholder_value(val) {
            continue;
        }
        let matched_pattern = secret_patterns()
            .iter()
            .find(|p| p.regex.find(val).is_some_and(|m| m.as_str() == val));

        if let Some(pattern) = matched_pattern {
            let suggested_key = if validate_env_key(key).is_ok() {
                key.to_owned()
            } else {
                pattern.default_key.to_owned()
            };
            detections.push(DetectedSecret {
                kind: pattern.kind,
                suggested_key,
                raw_value: val.to_owned(),
                value_span: val_match.range(),
                assignment_key: Some(key.to_owned()),
            });
        } else if key_looks_secret(key) && is_high_entropy_secret(val) {
            let suggested_key = if validate_env_key(key).is_ok() {
                key.to_owned()
            } else {
                "PROJECT_SECRET".to_owned()
            };
            detections.push(DetectedSecret {
                kind: "Secret Assignment",
                suggested_key,
                raw_value: val.to_owned(),
                value_span: val_match.range(),
                assignment_key: Some(key.to_owned()),
            });
        }
    }

    // 2. Scan for standalone known API key prefixes not already covered.
    for pattern in secret_patterns() {
        for m in pattern.regex.find_iter(text) {
            let span = m.range();
            if detections
                .iter()
                .any(|d| spans_overlap(&d.value_span, &span))
            {
                continue;
            }
            detections.push(DetectedSecret {
                kind: pattern.kind,
                suggested_key: pattern.default_key.to_owned(),
                raw_value: m.as_str().to_owned(),
                value_span: span,
                assignment_key: None,
            });
        }
    }

    detections.sort_by_key(|d| d.value_span.start);
    detections
}

fn spans_overlap(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start < b.end && b.start < a.end
}

fn is_placeholder_value(val: &str) -> bool {
    let lower = val.to_ascii_lowercase();
    val.starts_with("${")
        || val.starts_with('$')
        || val.starts_with('<')
        || lower.contains("redacted")
        || lower.contains("example")
        || lower.contains("placeholder")
        || lower.contains("your_")
        || lower.contains("changeme")
        || lower == "xxx"
        || lower.chars().all(|c| c == '*' || c == 'x' || c == 'X')
}

fn is_high_entropy_secret(val: &str) -> bool {
    if val.len() < 12 {
        return false;
    }
    shannon_entropy(val) >= 3.0
}

fn shannon_entropy(s: &str) -> f64 {
    if s.is_empty() {
        return 0.0;
    }
    let mut counts: HashMap<u8, usize> = HashMap::new();
    for &b in s.as_bytes() {
        *counts.entry(b).or_insert(0) += 1;
    }
    let len = s.len() as f64;
    counts.values().fold(0.0, |acc, &count| {
        let p = count as f64 / len;
        acc - p * p.log2()
    })
}

/// Replaces every detected secret's raw value span in `text` with a safe
/// `${KEY}` environment variable reference.
pub fn replace_with_key_references(text: &str, detections: &[DetectedSecret]) -> String {
    if detections.is_empty() {
        return text.to_owned();
    }
    let mut sorted: Vec<&DetectedSecret> = detections.iter().collect();
    sorted.sort_by_key(|d| d.value_span.start);

    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for detection in sorted {
        if detection.value_span.start < cursor || detection.value_span.end > text.len() {
            continue;
        }
        out.push_str(&text[cursor..detection.value_span.start]);
        out.push_str(&format!("${{{}}}", detection.suggested_key));
        cursor = detection.value_span.end;
    }
    out.push_str(&text[cursor..]);
    out
}

/// Writes `content` to a new owner-only (`0600` on Unix) temporary secret
/// reference file inside `dir`, sweeping any expired files first.
pub fn write_temp_secret_file(dir: &Path, content: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let _ = cleanup_expired_secret_files(dir, SystemTime::now());
    let path = dir.join(format!("{SECRET_TEMP_PREFIX}{}.txt", uuid::Uuid::new_v4()));

    #[cfg(unix)]
    {
        use std::io::Write as _;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(|e| e.to_string())?;
        file.write_all(content.as_bytes())
            .map_err(|e| e.to_string())?;
        file.flush().map_err(|e| e.to_string())?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| e.to_string())?;
    }
    #[cfg(not(unix))]
    {
        std::fs::write(&path, content.as_bytes()).map_err(|e| e.to_string())?;
    }

    Ok(path)
}

/// Deletes any temporary secret reference files in `dir` older than
/// [`SECRET_TEMP_TTL`] (24 hours). Returns how many files were removed.
pub fn cleanup_expired_secret_files(dir: &Path, now: SystemTime) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !name.starts_with(SECRET_TEMP_PREFIX) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let Ok(modified) = meta.modified() else {
            continue;
        };
        let expired = now
            .duration_since(modified)
            .is_ok_and(|age| age >= SECRET_TEMP_TTL);
        if expired && std::fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    // Serialize tests that swap the global test vault.
    static VAULT_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn validates_keys_and_rejects_reserved_prefixes() {
        assert!(validate_env_key("DATABASE_URL").is_ok());
        assert!(validate_env_key("_PRIVATE_1").is_ok());
        assert_eq!(validate_env_key(""), Err(EnvKeyError::Empty));
        assert!(matches!(
            validate_env_key("123_BAD"),
            Err(EnvKeyError::InvalidCharacters(_))
        ));
        assert!(matches!(
            validate_env_key("BAD-KEY"),
            Err(EnvKeyError::InvalidCharacters(_))
        ));
        for reserved in [
            "NATSU_CONTROL_TOKEN",
            "natsu_control_endpoint",
            "NATSU_APP_TOKEN",
            "NATSU_WORKTREE_PATH",
            "NATSU_MAIN_REPO_PATH",
            "NATSU_WORKSPACE_TOKEN",
        ] {
            assert!(
                matches!(validate_env_key(reserved), Err(EnvKeyError::Reserved(_))),
                "expected {reserved} to be rejected as reserved"
            );
        }
    }

    #[test]
    fn parses_dotenv_blocks_with_quotes_exports_comments_and_errors() {
        let block = r#"
            # Database config
            DATABASE_URL=postgres://localhost/app # inline comment
            export STRIPE_SECRET_KEY="sk_live_1234567890abcdef1234"
            SINGLE='hello # not a comment'
            ESCAPED="line1\nline2"
            NATSU_CONTROL_TOKEN=evil
            INVALID LINE
        "#;
        let parsed = parse_env_block(block);
        assert_eq!(parsed.entries.len(), 4);
        assert_eq!(parsed.entries[0].key, "DATABASE_URL");
        assert_eq!(parsed.entries[0].value, "postgres://localhost/app");
        assert!(!parsed.entries[0].looks_secret);

        assert_eq!(parsed.entries[1].key, "STRIPE_SECRET_KEY");
        assert_eq!(parsed.entries[1].value, "sk_live_1234567890abcdef1234");
        assert!(parsed.entries[1].looks_secret);

        assert_eq!(parsed.entries[2].key, "SINGLE");
        assert_eq!(parsed.entries[2].value, "hello # not a comment");

        assert_eq!(parsed.entries[3].key, "ESCAPED");
        assert_eq!(parsed.entries[3].value, "line1\nline2");

        assert_eq!(parsed.errors.len(), 2);
        assert_eq!(parsed.errors[0].key.as_deref(), Some("NATSU_CONTROL_TOKEN"));
    }

    #[test]
    fn vault_stores_and_resolves_secrets_without_persisting_plaintext() {
        let _lock = VAULT_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let vault = Arc::new(MemorySecretVault::default());
        let prev = set_secret_vault_for_tests(vault);

        let project = "/tmp/demo-project";
        let secret_val = "sk-proj-superSecretValue1234567890";
        set_secret(project, "OPENAI_API_KEY", secret_val).unwrap();
        assert_eq!(
            get_secret(project, "OPENAI_API_KEY").unwrap().as_deref(),
            Some(secret_val)
        );

        let mut cfg = ProjectEnvConfig::default();
        cfg.upsert_var("NODE_ENV".into(), "development".into())
            .unwrap();
        cfg.upsert_secret_meta("OPENAI_API_KEY".into(), "project")
            .unwrap();

        // Serialized workspace config must never contain secret plaintext.
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(!json.contains(secret_val));
        assert!(json.contains("OPENAI_API_KEY"));
        assert!(json.contains("NODE_ENV"));

        let resolved = resolve_project_env(project, &cfg);
        assert_eq!(
            resolved.env.get("NODE_ENV").map(String::as_str),
            Some("development")
        );
        assert_eq!(
            resolved.env.get("OPENAI_API_KEY").map(String::as_str),
            Some(secret_val)
        );
        assert_eq!(resolved.secret_values, vec![secret_val.to_owned()]);
        assert!(resolved.missing_secrets.is_empty());

        // Remote projects must never resolve local secrets.
        let remote_resolved = resolve_project_env("remote://host/repo", &cfg);
        assert!(remote_resolved.env.is_empty());
        assert!(set_secret("remote://host/repo", "OPENAI_API_KEY", "x").is_err());

        delete_secret(project, "OPENAI_API_KEY").unwrap();
        assert_eq!(get_secret(project, "OPENAI_API_KEY").unwrap(), None);

        let _ = set_secret_vault_for_tests(prev);
    }

    #[test]
    fn redacts_exact_secret_substrings_longest_first() {
        let secrets = vec!["abc".to_owned(), "abcdef123456".to_owned()];
        let out = redact_secrets("leaked=abcdef123456 and short=abc", &secrets);
        assert_eq!(out, "leaked=[REDACTED] and short=[REDACTED]");
    }

    #[test]
    fn detects_api_keys_and_key_value_assignments_and_replaces_references() {
        let text = "Use sk-proj-abcdefghijklmnopqrstuvwxyz1234 and\nGITHUB_TOKEN=ghp_1234567890abcdefghij1234567890\nCUSTOM_SECRET=9f8e7d6c5b4a3210XyZ!@#";
        let detections = detect_pasted_secrets(text);
        assert_eq!(detections.len(), 3);
        assert_eq!(detections[0].suggested_key, "OPENAI_API_KEY");
        assert_eq!(detections[1].suggested_key, "GITHUB_TOKEN");
        assert_eq!(detections[2].suggested_key, "CUSTOM_SECRET");

        let sanitized = replace_with_key_references(text, &detections);
        assert!(!sanitized.contains("sk-proj-"));
        assert!(!sanitized.contains("ghp_"));
        assert!(!sanitized.contains("9f8e7d6c5b4a3210"));
        assert!(sanitized.contains("${OPENAI_API_KEY}"));
        assert!(sanitized.contains("GITHUB_TOKEN=${GITHUB_TOKEN}"));
        assert!(sanitized.contains("CUSTOM_SECRET=${CUSTOM_SECRET}"));
    }

    #[test]
    fn ignores_normal_text_and_placeholders() {
        assert!(detect_pasted_secrets("Hello world, please fix the bug.").is_empty());
        assert!(detect_pasted_secrets("OPENAI_API_KEY=${OPENAI_API_KEY}").is_empty());
        assert!(detect_pasted_secrets("API_SECRET=your_secret_here").is_empty());
    }

    #[test]
    fn writes_restricted_temp_secret_file_and_cleans_expired() {
        let tmp = tempfile::tempdir().unwrap();
        let path =
            write_temp_secret_file(tmp.path(), "OPENAI_API_KEY=sk-proj-1234567890abcdefghijkl")
                .unwrap();
        assert!(path.exists());
        assert!(path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(SECRET_TEMP_PREFIX));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        // Not expired yet at current time.
        assert_eq!(
            cleanup_expired_secret_files(tmp.path(), SystemTime::now()),
            0
        );
        assert!(path.exists());

        // Expired after 24h + 1s.
        let future = SystemTime::now() + SECRET_TEMP_TTL + Duration::from_secs(1);
        assert_eq!(cleanup_expired_secret_files(tmp.path(), future), 1);
        assert!(!path.exists());
    }
}
