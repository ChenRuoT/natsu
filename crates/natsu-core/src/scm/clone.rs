//! Unified Git URL / clone-command parser and streaming `git clone --progress` executor.

use std::fmt;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{git_cmd_for_args, shell};

/// Directory layout for cloned repositories beneath the configured clone root.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CloneLayout {
    /// `<clone_root>/<repo>` (or `<clone_root>/<explicit_dir>`).
    #[default]
    Flat,
    /// `<clone_root>/<host>/<owner>/<repo>`.
    HostOwnerRepo,
}

impl CloneLayout {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Flat => "flat",
            Self::HostOwnerRepo => "host-owner-repo",
        }
    }

    pub fn from_pref(value: &str) -> Self {
        match value.trim() {
            "host-owner-repo" => Self::HostOwnerRepo,
            _ => Self::Flat,
        }
    }
}

/// Normalized target parsed from a Git URL, web URL, `owner/repo` shorthand, or clone command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedCloneTarget {
    /// Normalized URL passed to `git clone`.
    pub clone_url: String,
    /// Hostname (e.g. `github.com`, `gitlab.com`).
    pub host: String,
    /// Owner or nested group path (e.g. `ChenRuoT`, `group/subgroup`).
    pub owner: String,
    /// Repository name without `.git`.
    pub repo: String,
    /// Optional branch specified via `-b`/`--branch` in a pasted clone command.
    pub branch: Option<String>,
    /// Optional explicit destination directory specified in a pasted clone command.
    pub explicit_dir: Option<String>,
}

/// Streaming progress update emitted during `git clone --progress`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloneProgress {
    pub message: String,
    pub percent: Option<u8>,
}

/// Structured error returned by clone validation and execution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CloneError {
    InvalidInput(String),
    DestinationIsFile(PathBuf),
    NonEmptyDestination(PathBuf),
    Cancelled,
    TimedOut,
    Failed(String),
}

impl fmt::Display for CloneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(msg) => write!(f, "{msg}"),
            Self::DestinationIsFile(path) => {
                write!(
                    f,
                    "Destination exists and is not a directory: {}",
                    path.display()
                )
            }
            Self::NonEmptyDestination(path) => {
                write!(
                    f,
                    "Destination directory already exists and is not empty: {}",
                    path.display()
                )
            }
            Self::Cancelled => write!(f, "Clone cancelled"),
            Self::TimedOut => write!(f, "Clone timed out"),
            Self::Failed(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for CloneError {}

/// Options for executing a background repository clone.
#[derive(Clone, Debug)]
pub struct CloneOptions {
    pub clone_url: String,
    pub destination: PathBuf,
    pub root: Option<PathBuf>,
    pub branch: Option<String>,
    pub timeout: Option<Duration>,
}

/// Returns the default local directory where cloned repositories are placed (`~/Projects`).
pub fn default_clone_root() -> PathBuf {
    shell::dirs_home()
        .map(|home| PathBuf::from(home).join("Projects"))
        .unwrap_or_else(|| PathBuf::from("Projects"))
}

/// Expands a leading `~` in a user-provided clone root path.
pub fn expand_clone_root(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return default_clone_root();
    }
    shell::expand_home(Path::new(trimmed))
}

/// Computes the target directory path for a parsed clone target.
pub fn resolve_clone_destination(
    root: &Path,
    target: &ParsedCloneTarget,
    layout: CloneLayout,
) -> PathBuf {
    let expanded_root = shell::expand_home(root);
    if let Some(explicit) = target
        .explicit_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let explicit_path = shell::expand_home(Path::new(explicit));
        if explicit_path.is_absolute() {
            return explicit_path;
        }
        return expanded_root.join(sanitize_relative_path(explicit));
    }

    match layout {
        CloneLayout::Flat => expanded_root.join(sanitize_segment(&target.repo)),
        CloneLayout::HostOwnerRepo => {
            let mut path = expanded_root;
            let host = sanitize_segment(&target.host);
            if !host.is_empty() {
                path = path.join(host);
            }
            for part in target.owner.split('/') {
                let seg = sanitize_segment(part);
                if !seg.is_empty() {
                    path = path.join(seg);
                }
            }
            path.join(sanitize_segment(&target.repo))
        }
    }
}

/// Checks whether a clone destination is safe to clone into (non-existent or empty directory).
pub fn validate_clone_destination(dest: &Path) -> Result<(), CloneError> {
    if !dest.exists() {
        return Ok(());
    }
    if !dest.is_dir() {
        return Err(CloneError::DestinationIsFile(dest.to_path_buf()));
    }
    let mut entries = std::fs::read_dir(dest).map_err(|e| CloneError::Failed(e.to_string()))?;
    if entries.next().is_some() {
        return Err(CloneError::NonEmptyDestination(dest.to_path_buf()));
    }
    Ok(())
}

/// Parses a Git URL, repository web page URL, `owner/repo` shorthand, or `git clone` / `gh repo clone` command.
pub fn parse_clone_input(raw: &str) -> Result<ParsedCloneTarget, CloneError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CloneError::InvalidInput(
            "Enter a Git repository URL or clone command.".into(),
        ));
    }

    let tokens = split_shell_tokens(trimmed);
    if tokens.is_empty() {
        return Err(CloneError::InvalidInput(
            "Enter a Git repository URL or clone command.".into(),
        ));
    }

    // Check for `git clone ...` or `gh repo clone ...`
    if let Some(parsed) = try_parse_clone_command(&tokens)? {
        return Ok(parsed);
    }

    // Otherwise parse the raw string (or single unquoted token) as a repository reference.
    let single = if tokens.len() == 1 {
        tokens[0].as_str()
    } else {
        return Err(CloneError::InvalidInput(
            "Unsupported command. Paste a Git URL, owner/repo, `git clone`, or `gh repo clone` command."
                .into(),
        ));
    };

    parse_repo_reference(single)
}

fn try_parse_clone_command(tokens: &[String]) -> Result<Option<ParsedCloneTarget>, CloneError> {
    let first = tokens[0].to_ascii_lowercase();
    let (start_idx, is_gh) = if first == "git"
        && tokens
            .get(1)
            .is_some_and(|t| t.eq_ignore_ascii_case("clone"))
    {
        (2usize, false)
    } else if first == "gh"
        && tokens
            .get(1)
            .is_some_and(|t| t.eq_ignore_ascii_case("repo"))
        && tokens
            .get(2)
            .is_some_and(|t| t.eq_ignore_ascii_case("clone"))
    {
        (3usize, true)
    } else {
        return Ok(None);
    };

    let mut branch: Option<String> = None;
    let mut positional: Vec<String> = Vec::new();
    let mut i = start_idx;
    while i < tokens.len() {
        let tok = &tokens[i];
        if tok == "--" {
            // For `gh repo clone <repo> [dir] -- <gitflags>`, stop parsing positional args after `--`
            // but still inspect `-b`/`--branch` if present.
            if is_gh {
                i += 1;
                while i < tokens.len() {
                    let gtok = &tokens[i];
                    if (gtok == "-b" || gtok == "--branch") && i + 1 < tokens.len() {
                        branch = Some(tokens[i + 1].clone());
                        i += 2;
                    } else if let Some(val) = gtok.strip_prefix("--branch=") {
                        branch = Some(val.to_string());
                        i += 1;
                    } else {
                        i += 1;
                    }
                }
                break;
            } else {
                // For `git clone -- <repo> [dir]`, remaining tokens are positional.
                positional.extend(tokens[i + 1..].iter().cloned());
                break;
            }
        }

        if tok == "-b" || tok == "--branch" {
            if let Some(val) = tokens.get(i + 1) {
                branch = Some(val.clone());
                i += 2;
                continue;
            }
        } else if let Some(val) = tok.strip_prefix("--branch=") {
            branch = Some(val.to_string());
            i += 1;
            continue;
        } else if matches!(
            tok.as_str(),
            "-o" | "--origin"
                | "--depth"
                | "--shallow-since"
                | "--shallow-exclude"
                | "--reference"
                | "--reference-if-able"
                | "--separate-git-dir"
                | "--template"
                | "-c"
                | "--config"
                | "-j"
                | "--jobs"
                | "--filter"
                | "--bundle-uri"
                | "--upload-pack"
                | "-u"
                | "--upstream-remote-name"
        ) {
            // Known flag that consumes one argument.
            i += 2;
            continue;
        } else if tok.starts_with('-') {
            // Boolean flag or `--flag=value`.
            i += 1;
            continue;
        }

        positional.push(tok.clone());
        i += 1;
    }

    let Some(repo_ref) = positional.first() else {
        return Err(CloneError::InvalidInput(
            "Clone command is missing a repository URL.".into(),
        ));
    };

    let mut parsed = parse_repo_reference(repo_ref)?;
    if branch.is_some() {
        parsed.branch = branch;
    }
    if let Some(dir) = positional.get(1) {
        parsed.explicit_dir = Some(dir.clone());
    }
    Ok(Some(parsed))
}

fn parse_repo_reference(raw: &str) -> Result<ParsedCloneTarget, CloneError> {
    let trimmed = raw.trim().trim_matches(|c| c == '\'' || c == '"');
    if trimmed.is_empty() {
        return Err(CloneError::InvalidInput(
            "Enter a Git repository URL or owner/repo.".into(),
        ));
    }

    // 1. Standard URL with scheme: https://, http://, ssh://, git://, file://
    if let Some((scheme, rest)) = trimmed.split_once("://") {
        let scheme_lower = scheme.to_ascii_lowercase();
        if matches!(scheme_lower.as_str(), "https" | "http" | "ssh" | "git") {
            return parse_scheme_url(&scheme_lower, rest);
        }
        if scheme_lower == "file" {
            return parse_file_url(trimmed, rest);
        }
        return Err(CloneError::InvalidInput(format!(
            "Unsupported URL scheme `{scheme}`."
        )));
    }

    // 2. SCP-style SSH URL: [user@]host:owner/repo[.git]
    if let Some(parsed) = try_parse_scp_ssh(trimmed) {
        return Ok(parsed);
    }

    // 3. GitHub `owner/repo` shorthand (e.g. `ChenRuoT/natsu`)
    if let Some(parsed) = try_parse_owner_repo_shorthand(trimmed) {
        return Ok(parsed);
    }

    Err(CloneError::InvalidInput(
        "Unrecognized Git URL. Try an HTTPS/SSH URL, `owner/repo`, or `git clone` command.".into(),
    ))
}

fn parse_scheme_url(scheme: &str, rest: &str) -> Result<ParsedCloneTarget, CloneError> {
    // Strip fragment and query string.
    let no_frag = rest.split('#').next().unwrap_or(rest);
    let no_query = no_frag.split('?').next().unwrap_or(no_frag);

    let (authority, raw_path) = no_query
        .split_once('/')
        .ok_or_else(|| CloneError::InvalidInput("Repository URL is missing a path.".into()))?;

    if authority.trim().is_empty() {
        return Err(CloneError::InvalidInput(
            "Repository URL is missing a host.".into(),
        ));
    }

    // Extract host without optional `user@` and `:port`.
    let host_port = authority
        .rsplit_once('@')
        .map(|(_, h)| h)
        .unwrap_or(authority);
    let host = strip_port(host_port).to_ascii_lowercase();
    if host.is_empty() {
        return Err(CloneError::InvalidInput(
            "Repository URL is missing a valid host.".into(),
        ));
    }

    let raw_segments: Vec<&str> = raw_path
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();

    if raw_segments.len() < 2 {
        return Err(CloneError::InvalidInput(
            "Repository URL must include owner and repository name.".into(),
        ));
    }

    let (repo_segments, web_branch) = extract_repo_segments_from_web_path(&host, &raw_segments);
    if repo_segments.len() < 2 {
        return Err(CloneError::InvalidInput(
            "Repository URL must include owner and repository name.".into(),
        ));
    }

    let raw_repo = *repo_segments.last().unwrap();
    let repo = strip_git_suffix(raw_repo);
    if repo.is_empty() {
        return Err(CloneError::InvalidInput(
            "Repository name cannot be empty.".into(),
        ));
    }
    let owner = repo_segments[..repo_segments.len() - 1].join("/");

    let clone_url = match scheme {
        "https" | "http" => {
            let repo_path = format!("{owner}/{repo}.git");
            format!("{scheme}://{authority}/{repo_path}")
        }
        _ => {
            let repo_path = repo_segments.join("/");
            format!("{scheme}://{authority}/{repo_path}")
        }
    };

    Ok(ParsedCloneTarget {
        clone_url,
        host,
        owner,
        repo: repo.to_string(),
        branch: web_branch,
        explicit_dir: None,
    })
}

fn parse_file_url(full: &str, rest: &str) -> Result<ParsedCloneTarget, CloneError> {
    let trimmed = rest.trim_end_matches('/');
    let raw_repo = trimmed
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| CloneError::InvalidInput("Invalid file:// repository URL.".into()))?;
    let repo = strip_git_suffix(raw_repo);
    if repo.is_empty() {
        return Err(CloneError::InvalidInput(
            "Invalid file:// repository URL.".into(),
        ));
    }
    Ok(ParsedCloneTarget {
        clone_url: full.to_string(),
        host: "local".into(),
        owner: "local".into(),
        repo: repo.to_string(),
        branch: None,
        explicit_dir: None,
    })
}

fn try_parse_scp_ssh(input: &str) -> Option<ParsedCloneTarget> {
    // Must not start with `/` or `~` or Windows drive letter like `C:\`.
    if input.starts_with('/') || input.starts_with('~') {
        return None;
    }
    let (left, right) = input.split_once(':')?;
    // Reject Windows drive letters (`C:\...` or `C:/...`).
    if left.len() == 1 && left.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    // Reject spaces or path separators in host part.
    if left.is_empty() || left.contains('/') || left.contains('\\') || left.contains(' ') {
        return None;
    }
    let host = left
        .rsplit_once('@')
        .map(|(_, h)| h)
        .unwrap_or(left)
        .to_ascii_lowercase();
    if host.is_empty() || (!host.contains('.') && host != "localhost") {
        // Also allow custom SSH config aliases if `user@alias:owner/repo`.
        if !left.contains('@') {
            return None;
        }
    }
    let clean_path = right.trim_matches('/');
    let segments: Vec<&str> = clean_path.split('/').filter(|s| !s.is_empty()).collect();
    if segments.len() < 2 {
        return None;
    }
    let raw_repo = *segments.last()?;
    let repo = strip_git_suffix(raw_repo);
    if repo.is_empty() {
        return None;
    }
    let owner = segments[..segments.len() - 1].join("/");
    Some(ParsedCloneTarget {
        clone_url: input.to_string(),
        host,
        owner,
        repo: repo.to_string(),
        branch: None,
        explicit_dir: None,
    })
}

fn try_parse_owner_repo_shorthand(input: &str) -> Option<ParsedCloneTarget> {
    if input.starts_with('/')
        || input.starts_with('.')
        || input.starts_with('~')
        || input.contains('\\')
        || input.contains(':')
        || input.contains(' ')
    {
        return None;
    }
    let parts: Vec<&str> = input.trim_end_matches('/').split('/').collect();
    if parts.len() != 2 {
        return None;
    }
    let owner = parts[0];
    let raw_repo = parts[1];
    let repo = strip_git_suffix(raw_repo);
    if !is_valid_gh_segment(owner) || !is_valid_gh_segment(repo) {
        return None;
    }
    Some(ParsedCloneTarget {
        clone_url: format!("https://github.com/{owner}/{repo}.git"),
        host: "github.com".into(),
        owner: owner.to_string(),
        repo: repo.to_string(),
        branch: None,
        explicit_dir: None,
    })
}

fn is_valid_gh_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg != "."
        && seg != ".."
        && seg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn strip_port(host_port: &str) -> &str {
    if host_port.starts_with('[') {
        // IPv6 `[::1]:2222`
        return host_port
            .split_once(']')
            .map(|(h, _)| h.trim_start_matches('['))
            .unwrap_or(host_port);
    }
    host_port
        .rsplit_once(':')
        .filter(|(_, port)| !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()))
        .map(|(host, _)| host)
        .unwrap_or(host_port)
}

fn strip_git_suffix(name: &str) -> &str {
    name.strip_suffix(".git").unwrap_or(name)
}

/// Strips web UI path suffixes (e.g. `/tree/main/...`, `/pull/123`, `/-/merge_requests/1`)
/// from GitHub, GitLab, Bitbucket, and Gitea/Forgejo URLs.
fn extract_repo_segments_from_web_path<'a>(
    host: &str,
    segments: &[&'a str],
) -> (Vec<&'a str>, Option<String>) {
    // GitLab uses `/-/` as a clean separator between nested groups/repo and UI routes.
    if let Some(dash_pos) = segments.iter().position(|&s| s == "-") {
        let repo_part = segments[..dash_pos].to_vec();
        let branch = if segments.get(dash_pos + 1).copied() == Some("tree") {
            segments.get(dash_pos + 2).map(|s| (*s).to_string())
        } else {
            None
        };
        if repo_part.len() >= 2 {
            return (repo_part, branch);
        }
    }

    // GitHub / Bitbucket / Gitea standard `owner/repo/<section>/...`
    if segments.len() > 2 {
        let third = segments[2];
        let is_web_section = matches!(
            third,
            "tree"
                | "blob"
                | "pull"
                | "pulls"
                | "issues"
                | "issue"
                | "commits"
                | "commit"
                | "releases"
                | "actions"
                | "settings"
                | "wiki"
                | "discussions"
                | "branches"
                | "tags"
                | "compare"
                | "src"
                | "pull-requests"
        );
        if is_web_section || host == "github.com" || host == "bitbucket.org" {
            let branch = if third == "tree" && segments.len() == 4 {
                Some(segments[3].to_string())
            } else {
                None
            };
            return (segments[..2].to_vec(), branch);
        }
    }

    (segments.to_vec(), None)
}

fn split_shell_tokens(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut chars = input.chars().peekable();

    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                } else if c == '\\' && q == '"' {
                    if let Some(&next) = chars.peek() {
                        if next == '"' || next == '\\' {
                            current.push(chars.next().unwrap());
                        } else {
                            current.push(c);
                        }
                    }
                } else {
                    current.push(c);
                }
            }
            None => {
                if c == '\'' || c == '"' {
                    quote = Some(c);
                } else if c.is_whitespace() {
                    if !current.is_empty() {
                        tokens.push(std::mem::take(&mut current));
                    }
                } else {
                    current.push(c);
                }
            }
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn sanitize_segment(segment: &str) -> String {
    segment
        .trim()
        .chars()
        .filter(|c| {
            !matches!(
                c,
                '/' | '\\' | '\0' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
            )
        })
        .collect::<String>()
        .trim_matches('.')
        .to_string()
}

fn sanitize_relative_path(raw: &str) -> PathBuf {
    let mut out = PathBuf::new();
    for part in raw.split(['/', '\\']) {
        let seg = sanitize_segment(part);
        if !seg.is_empty() {
            out.push(seg);
        }
    }
    out
}

/// Parses a single stderr progress chunk from `git clone --progress`.
pub fn parse_git_progress_line(line: &str) -> Option<CloneProgress> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let percent = extract_percent(trimmed);
    Some(CloneProgress {
        message: trimmed.to_string(),
        percent,
    })
}

fn extract_percent(line: &str) -> Option<u8> {
    let pct_idx = line.find('%')?;
    let prefix = &line[..pct_idx];
    let digits: String = prefix
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse::<u8>().ok().map(|v| v.min(100))
}

/// Executes `git clone --progress` in the current thread (callers run this on a background
/// executor), streaming progress lines and supporting cancellation + automatic partial cleanup.
pub fn clone_repository(
    options: &CloneOptions,
    cancel: &Arc<AtomicBool>,
    mut on_progress: impl FnMut(CloneProgress),
) -> Result<PathBuf, CloneError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(CloneError::Cancelled);
    }

    validate_clone_destination(&options.destination)?;

    let existed_before = options.destination.exists();
    let created_parents = ensure_parent_dirs(&options.destination, options.root.as_deref())
        .map_err(|e| CloneError::Failed(format!("Could not create destination folder: {e}")))?;

    let mut cmd = git_cmd_for_args(&["clone"]);
    cmd.arg("clone").arg("--progress");
    if let Some(branch) = options
        .branch
        .as_deref()
        .map(str::trim)
        .filter(|b| !b.is_empty())
    {
        cmd.arg("--branch").arg(branch);
    }
    cmd.arg("--")
        .arg(&options.clone_url)
        .arg(&options.destination)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| {
        cleanup_partial(&options.destination, existed_before, &created_parents);
        CloneError::Failed(format!("Could not start git clone: {e}"))
    })?;

    let stderr = child.stderr.take();
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let reader_handle = stderr.map(|stream| {
        std::thread::spawn(move || {
            read_cr_lf_lines(stream, |line| {
                let _ = tx.send(line);
            });
        })
    });

    let started = Instant::now();
    let mut last_lines: Vec<String> = Vec::new();
    let mut outcome: Option<Result<(), CloneError>> = None;

    while outcome.is_none() {
        // Drain any progress lines.
        while let Ok(line) = rx.try_recv() {
            if let Some(progress) = parse_git_progress_line(&line) {
                if last_lines.len() >= 12 {
                    last_lines.remove(0);
                }
                last_lines.push(progress.message.clone());
                on_progress(progress);
            }
        }

        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            outcome = Some(Err(CloneError::Cancelled));
            break;
        }

        if let Some(timeout) = options.timeout {
            if started.elapsed() >= timeout {
                let _ = child.kill();
                let _ = child.wait();
                outcome = Some(Err(CloneError::TimedOut));
                break;
            }
        }

        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    outcome = Some(Ok(()));
                } else {
                    outcome = Some(Err(CloneError::Failed(String::new())));
                }
            }
            Ok(None) => {
                std::thread::sleep(Duration::from_millis(40));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                outcome = Some(Err(CloneError::Failed(e.to_string())));
            }
        }
    }

    if let Some(handle) = reader_handle {
        let _ = handle.join();
    }
    while let Ok(line) = rx.try_recv() {
        if let Some(progress) = parse_git_progress_line(&line) {
            if last_lines.len() >= 12 {
                last_lines.remove(0);
            }
            last_lines.push(progress.message.clone());
            on_progress(progress);
        }
    }

    match outcome.unwrap_or(Err(CloneError::Failed("git clone failed".into()))) {
        Ok(()) => Ok(options.destination.clone()),
        Err(CloneError::Cancelled) => {
            cleanup_partial(&options.destination, existed_before, &created_parents);
            Err(CloneError::Cancelled)
        }
        Err(CloneError::TimedOut) => {
            cleanup_partial(&options.destination, existed_before, &created_parents);
            Err(CloneError::TimedOut)
        }
        Err(CloneError::Failed(msg)) => {
            cleanup_partial(&options.destination, existed_before, &created_parents);
            let detail = if !msg.is_empty() {
                msg
            } else {
                extract_git_error(&last_lines).unwrap_or_else(|| "git clone failed".into())
            };
            Err(CloneError::Failed(detail))
        }
        Err(other) => {
            cleanup_partial(&options.destination, existed_before, &created_parents);
            Err(other)
        }
    }
}

fn read_cr_lf_lines(stream: impl Read, mut emit: impl FnMut(String)) {
    let mut reader = BufReader::new(stream);
    let mut buf = Vec::with_capacity(256);
    while let Ok(available) = reader.fill_buf() {
        if available.is_empty() {
            break;
        }
        let mut consumed = 0;
        for &byte in available {
            consumed += 1;
            if byte == b'\r' || byte == b'\n' {
                if !buf.is_empty() {
                    let line = String::from_utf8_lossy(&buf).into_owned();
                    buf.clear();
                    emit(line);
                }
            } else if buf.len() < 4096 {
                buf.push(byte);
            }
        }
        reader.consume(consumed);
    }
    if !buf.is_empty() {
        let line = String::from_utf8_lossy(&buf).into_owned();
        emit(line);
    }
}

fn extract_git_error(lines: &[String]) -> Option<String> {
    if let Some(fatal) = lines
        .iter()
        .rev()
        .find(|l| l.starts_with("fatal:") || l.starts_with("error:"))
    {
        return Some(fatal.clone());
    }
    lines.last().cloned()
}

fn ensure_parent_dirs(dest: &Path, root: Option<&Path>) -> std::io::Result<Vec<PathBuf>> {
    let Some(parent) = dest.parent() else {
        return Ok(Vec::new());
    };
    if parent.exists() {
        return Ok(Vec::new());
    }
    // Track which ancestors we create so we can prune empty ones on cancel/error.
    let mut missing = Vec::new();
    let mut cur = Some(parent);
    while let Some(dir) = cur {
        if dir.exists() {
            break;
        }
        if root.is_some_and(|r| r == dir) {
            // Create root itself if needed, but do not mark root for deletion.
            break;
        }
        missing.push(dir.to_path_buf());
        cur = dir.parent();
    }
    std::fs::create_dir_all(parent)?;
    Ok(missing)
}

fn cleanup_partial(dest: &Path, existed_before: bool, created_parents: &[PathBuf]) {
    if !existed_before && dest.exists() {
        let _ = std::fs::remove_dir_all(dest);
    }
    // `created_parents` is ordered deepest-first; only remove if empty.
    for dir in created_parents {
        let _ = std::fs::remove_dir(dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn parses_https_ssh_web_shorthand_and_commands() {
        let https = parse_clone_input("https://github.com/ChenRuoT/natsu").unwrap();
        assert_eq!(https.clone_url, "https://github.com/ChenRuoT/natsu.git");
        assert_eq!(https.host, "github.com");
        assert_eq!(https.owner, "ChenRuoT");
        assert_eq!(https.repo, "natsu");

        let web = parse_clone_input("https://github.com/ChenRuoT/natsu/pull/445?w=1#top").unwrap();
        assert_eq!(web.clone_url, "https://github.com/ChenRuoT/natsu.git");
        assert_eq!(web.owner, "ChenRuoT");
        assert_eq!(web.repo, "natsu");

        let web_tree = parse_clone_input("https://github.com/ChenRuoT/natsu/tree/main").unwrap();
        assert_eq!(web_tree.clone_url, "https://github.com/ChenRuoT/natsu.git");
        assert_eq!(web_tree.branch.as_deref(), Some("main"));

        let gitlab =
            parse_clone_input("https://gitlab.com/org/sub/my-app/-/merge_requests/12").unwrap();
        assert_eq!(gitlab.clone_url, "https://gitlab.com/org/sub/my-app.git");
        assert_eq!(gitlab.host, "gitlab.com");
        assert_eq!(gitlab.owner, "org/sub");
        assert_eq!(gitlab.repo, "my-app");

        let scp = parse_clone_input("git@github.com:ChenRuoT/natsu.git").unwrap();
        assert_eq!(scp.clone_url, "git@github.com:ChenRuoT/natsu.git");
        assert_eq!(scp.host, "github.com");
        assert_eq!(scp.owner, "ChenRuoT");
        assert_eq!(scp.repo, "natsu");

        let ssh = parse_clone_input("ssh://git@github.com:22/ChenRuoT/natsu.git").unwrap();
        assert_eq!(ssh.host, "github.com");
        assert_eq!(ssh.owner, "ChenRuoT");
        assert_eq!(ssh.repo, "natsu");

        let shorthand = parse_clone_input("ChenRuoT/natsu").unwrap();
        assert_eq!(shorthand.clone_url, "https://github.com/ChenRuoT/natsu.git");
        assert_eq!(shorthand.host, "github.com");
        assert_eq!(shorthand.owner, "ChenRuoT");
        assert_eq!(shorthand.repo, "natsu");

        let git_cmd = parse_clone_input(
            "git clone --depth 1 -b feat/test https://github.com/ChenRuoT/natsu.git my-dir",
        )
        .unwrap();
        assert_eq!(git_cmd.clone_url, "https://github.com/ChenRuoT/natsu.git");
        assert_eq!(git_cmd.branch.as_deref(), Some("feat/test"));
        assert_eq!(git_cmd.explicit_dir.as_deref(), Some("my-dir"));

        let gh_cmd = parse_clone_input("gh repo clone ChenRuoT/natsu -- --branch dev").unwrap();
        assert_eq!(gh_cmd.clone_url, "https://github.com/ChenRuoT/natsu.git");
        assert_eq!(gh_cmd.branch.as_deref(), Some("dev"));
    }

    #[test]
    fn rejects_invalid_inputs_and_local_paths() {
        assert!(parse_clone_input("").is_err());
        assert!(parse_clone_input("/Users/me/project").is_err());
        assert!(parse_clone_input("C:\\Users\\me\\project").is_err());
        assert!(parse_clone_input("./relative/path").is_err());
        assert!(parse_clone_input("not-a-repo").is_err());
        assert!(parse_clone_input("git clone").is_err());
    }

    #[test]
    fn resolves_flat_and_nested_destinations() {
        let target = parse_clone_input("https://github.com/ChenRuoT/natsu").unwrap();
        let root = PathBuf::from("/tmp/projects");
        assert_eq!(
            resolve_clone_destination(&root, &target, CloneLayout::Flat),
            PathBuf::from("/tmp/projects/natsu")
        );
        assert_eq!(
            resolve_clone_destination(&root, &target, CloneLayout::HostOwnerRepo),
            PathBuf::from("/tmp/projects/github.com/ChenRuoT/natsu")
        );
    }

    #[test]
    fn parses_git_progress_percentages() {
        let p = parse_git_progress_line("Receiving objects:  42% (21/50)").unwrap();
        assert_eq!(p.percent, Some(42));
        let p2 = parse_git_progress_line("Cloning into '/tmp/repo'...").unwrap();
        assert_eq!(p2.percent, None);
    }

    fn make_local_repo(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        let run = |args: &[&str]| {
            let status = Command::new("git")
                .current_dir(dir)
                .args(args)
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "test@example.com")
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "test@example.com")
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed");
        };
        run(&["init", "-b", "main"]);
        std::fs::write(dir.join("README.md"), "hello\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-m", "init"]);
    }

    #[test]
    fn clones_local_repo_blocks_non_empty_and_cleans_up_on_cancel() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src-repo");
        make_local_repo(&src);

        let dest = tmp.path().join("clones/natsu");
        let cancel = Arc::new(AtomicBool::new(false));
        let mut updates = Vec::new();
        let cloned = clone_repository(
            &CloneOptions {
                clone_url: src.to_string_lossy().into_owned(),
                destination: dest.clone(),
                root: Some(tmp.path().join("clones")),
                branch: None,
                timeout: Some(Duration::from_secs(30)),
            },
            &cancel,
            |p| updates.push(p),
        )
        .unwrap();
        assert_eq!(cloned, dest);
        assert!(dest.join("README.md").exists());
        assert!(!updates.is_empty());

        // Non-empty destination is rejected before spawning git.
        let err = clone_repository(
            &CloneOptions {
                clone_url: src.to_string_lossy().into_owned(),
                destination: dest.clone(),
                root: Some(tmp.path().join("clones")),
                branch: None,
                timeout: None,
            },
            &cancel,
            |_| {},
        )
        .unwrap_err();
        assert!(matches!(err, CloneError::NonEmptyDestination(_)));

        // Pre-cancelled clone returns Cancelled and does not create destination.
        let dest_cancel = tmp.path().join("clones/cancelled-repo");
        let pre_cancel = Arc::new(AtomicBool::new(true));
        let err = clone_repository(
            &CloneOptions {
                clone_url: src.to_string_lossy().into_owned(),
                destination: dest_cancel.clone(),
                root: Some(tmp.path().join("clones")),
                branch: None,
                timeout: None,
            },
            &pre_cancel,
            |_| {},
        )
        .unwrap_err();
        assert_eq!(err, CloneError::Cancelled);
        assert!(!dest_cancel.exists());

        // Failed clone cleans up newly created partial parent directories.
        let dest_bad = tmp.path().join("clones/nested/owner/bad-repo");
        let err = clone_repository(
            &CloneOptions {
                clone_url: tmp
                    .path()
                    .join("does-not-exist")
                    .to_string_lossy()
                    .into_owned(),
                destination: dest_bad.clone(),
                root: Some(tmp.path().join("clones")),
                branch: None,
                timeout: Some(Duration::from_secs(10)),
            },
            &cancel,
            |_| {},
        )
        .unwrap_err();
        assert!(matches!(err, CloneError::Failed(_)));
        assert!(!dest_bad.exists());
        assert!(!tmp.path().join("clones/nested").exists());
    }
}
