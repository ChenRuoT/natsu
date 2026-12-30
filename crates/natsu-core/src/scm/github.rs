//! GitHub repository browser powered exclusively by the user's local `gh` CLI session.
//! Never stores or accepts plaintext GitHub tokens/PATs.

use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Deserialize;

use super::shell;

const LIST_CACHE_TTL: Duration = Duration::from_secs(120);
const SEARCH_CACHE_TTL: Duration = Duration::from_secs(60);
const GH_COMMAND_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_ORG_REPOS_QUERIES: usize = 5;

/// Availability and authentication status of the local `gh` CLI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GhStatus {
    Ready,
    NotInstalled,
    NotAuthenticated { detail: String },
    RateLimited { detail: String },
    Cancelled,
    Error { detail: String },
}

/// A GitHub repository returned by `gh repo list` or `gh search repos`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubRepo {
    pub name: String,
    pub name_with_owner: String,
    pub owner: String,
    pub description: Option<String>,
    pub is_private: bool,
    pub is_fork: bool,
    pub is_archived: bool,
    pub url: String,
    pub ssh_url: Option<String>,
    pub default_branch: Option<String>,
    pub updated_at: String,
}

impl GitHubRepo {
    /// HTTPS clone URL for this repository.
    pub fn clone_url(&self) -> String {
        let base = self.url.trim_end_matches('/');
        if base.ends_with(".git") {
            base.to_string()
        } else {
            format!("{base}.git")
        }
    }
}

/// Result of listing or searching GitHub repositories.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubRepoListResult {
    pub status: GhStatus,
    pub repos: Vec<GitHubRepo>,
    pub from_cache: bool,
}

struct CachedList {
    fetched_at: Instant,
    repos: Vec<GitHubRepo>,
}

struct RepoCache {
    list: Option<CachedList>,
    searches: HashMap<String, CachedList>,
}

fn cache() -> &'static Mutex<RepoCache> {
    static CACHE: OnceLock<Mutex<RepoCache>> = OnceLock::new();
    CACHE.get_or_init(|| {
        Mutex::new(RepoCache {
            list: None,
            searches: HashMap::new(),
        })
    })
}

/// Clears the in-memory GitHub repository list and search cache.
pub fn clear_github_repo_cache() {
    if let Ok(mut guard) = cache().lock() {
        guard.list = None;
        guard.searches.clear();
    }
}

/// Lists the authenticated user's personal and organization GitHub repositories via `gh`.
/// Uses in-memory caching unless `force_refresh` is true.
pub fn list_github_repos(force_refresh: bool, cancel: &Arc<AtomicBool>) -> GitHubRepoListResult {
    if cancel.load(Ordering::Relaxed) {
        return GitHubRepoListResult {
            status: GhStatus::Cancelled,
            repos: Vec::new(),
            from_cache: false,
        };
    }

    if !force_refresh {
        if let Ok(guard) = cache().lock() {
            if let Some(entry) = &guard.list {
                if entry.fetched_at.elapsed() < LIST_CACHE_TTL {
                    return GitHubRepoListResult {
                        status: GhStatus::Ready,
                        repos: entry.repos.clone(),
                        from_cache: true,
                    };
                }
            }
        }
    }

    let Some(program) = shell::resolve_gui_binary("gh") else {
        return GitHubRepoListResult {
            status: GhStatus::NotInstalled,
            repos: Vec::new(),
            from_cache: false,
        };
    };

    // Query personal repositories first; this also validates auth status in a single round-trip.
    let personal_json = match run_gh_cancellable(
        &program,
        &[
            "repo",
            "list",
            "--limit",
            "60",
            "--json",
            "name,nameWithOwner,owner,description,isPrivate,isFork,isArchived,url,sshUrl,defaultBranchRef,updatedAt",
        ],
        cancel,
        GH_COMMAND_TIMEOUT,
    ) {
        Ok(out) => out,
        Err(status) => {
            return GitHubRepoListResult {
                status,
                repos: Vec::new(),
                from_cache: false,
            };
        }
    };

    let mut repos = match parse_repo_list_json(&personal_json) {
        Ok(list) => list,
        Err(detail) => {
            return GitHubRepoListResult {
                status: GhStatus::Error { detail },
                repos: Vec::new(),
                from_cache: false,
            };
        }
    };

    // Best-effort fetch of organization repositories so team repos are immediately browsable.
    if !cancel.load(Ordering::Relaxed) {
        if let Ok(orgs_out) = run_gh_cancellable(
            &program,
            &["api", "user/orgs", "--jq", ".[].login"],
            cancel,
            Duration::from_secs(6),
        ) {
            for org in orgs_out
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .take(MAX_ORG_REPOS_QUERIES)
            {
                if cancel.load(Ordering::Relaxed) {
                    return GitHubRepoListResult {
                        status: GhStatus::Cancelled,
                        repos: Vec::new(),
                        from_cache: false,
                    };
                }
                if let Ok(org_json) = run_gh_cancellable(
                    &program,
                    &[
                        "repo",
                        "list",
                        org,
                        "--limit",
                        "30",
                        "--json",
                        "name,nameWithOwner,owner,description,isPrivate,isFork,isArchived,url,sshUrl,defaultBranchRef,updatedAt",
                    ],
                    cancel,
                    Duration::from_secs(8),
                ) {
                    if let Ok(org_repos) = parse_repo_list_json(&org_json) {
                        repos.extend(org_repos);
                    }
                }
            }
        }
    }

    let repos = merge_and_sort_repos(repos);
    if let Ok(mut guard) = cache().lock() {
        guard.list = Some(CachedList {
            fetched_at: Instant::now(),
            repos: repos.clone(),
        });
    }

    GitHubRepoListResult {
        status: GhStatus::Ready,
        repos,
        from_cache: false,
    }
}

/// Searches GitHub repositories via `gh search repos`.
pub fn search_github_repos(query: &str, cancel: &Arc<AtomicBool>) -> GitHubRepoListResult {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return list_github_repos(false, cancel);
    }
    if cancel.load(Ordering::Relaxed) {
        return GitHubRepoListResult {
            status: GhStatus::Cancelled,
            repos: Vec::new(),
            from_cache: false,
        };
    }

    let cache_key = trimmed.to_ascii_lowercase();
    if let Ok(guard) = cache().lock() {
        if let Some(entry) = guard.searches.get(&cache_key) {
            if entry.fetched_at.elapsed() < SEARCH_CACHE_TTL {
                return GitHubRepoListResult {
                    status: GhStatus::Ready,
                    repos: entry.repos.clone(),
                    from_cache: true,
                };
            }
        }
    }

    let Some(program) = shell::resolve_gui_binary("gh") else {
        return GitHubRepoListResult {
            status: GhStatus::NotInstalled,
            repos: Vec::new(),
            from_cache: false,
        };
    };

    let output = match run_gh_cancellable(
        &program,
        &[
            "search",
            "repos",
            trimmed,
            "--limit",
            "30",
            "--json",
            "name,fullName,owner,description,isPrivate,isFork,isArchived,url,updatedAt",
        ],
        cancel,
        GH_COMMAND_TIMEOUT,
    ) {
        Ok(out) => out,
        Err(status) => {
            return GitHubRepoListResult {
                status,
                repos: Vec::new(),
                from_cache: false,
            };
        }
    };

    let repos = match parse_search_repos_json(&output) {
        Ok(list) => merge_and_sort_repos(list),
        Err(detail) => {
            return GitHubRepoListResult {
                status: GhStatus::Error { detail },
                repos: Vec::new(),
                from_cache: false,
            };
        }
    };

    if let Ok(mut guard) = cache().lock() {
        if guard.searches.len() >= 24 {
            guard.searches.clear();
        }
        guard.searches.insert(
            cache_key,
            CachedList {
                fetched_at: Instant::now(),
                repos: repos.clone(),
            },
        );
    }

    GitHubRepoListResult {
        status: GhStatus::Ready,
        repos,
        from_cache: false,
    }
}

fn run_gh_cancellable(
    program: &std::path::Path,
    args: &[&str],
    cancel: &Arc<AtomicBool>,
    timeout: Duration,
) -> Result<String, GhStatus> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_PAGER", "cat")
        .env("GIT_PAGER", "cat")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    shell::apply_gui_env(&mut cmd);
    crate::process::configure_child(&mut cmd);

    let mut child = cmd.spawn().map_err(|error| {
        if error.kind() == ErrorKind::NotFound {
            GhStatus::NotInstalled
        } else {
            GhStatus::Error {
                detail: error.to_string(),
            }
        }
    })?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_thread = stdout_pipe.map(|mut r| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = std::io::Read::read_to_end(&mut r, &mut buf);
            buf
        })
    });
    let stderr_thread = stderr_pipe.map(|mut r| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = std::io::Read::read_to_end(&mut r, &mut buf);
            buf
        })
    });

    let started = Instant::now();
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(GhStatus::Cancelled);
        }
        if started.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(GhStatus::Error {
                detail: "GitHub CLI request timed out.".into(),
            });
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(GhStatus::Error {
                    detail: error.to_string(),
                });
            }
        }
    };

    let stdout_bytes = stdout_thread
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr_bytes = stderr_thread
        .and_then(|h| h.join().ok())
        .unwrap_or_default();

    if status.success() {
        return Ok(String::from_utf8_lossy(&stdout_bytes).trim().to_string());
    }

    let stderr = String::from_utf8_lossy(&stderr_bytes).trim().to_string();
    let stdout = String::from_utf8_lossy(&stdout_bytes).trim().to_string();
    let detail = if !stderr.is_empty() {
        stderr
    } else if !stdout.is_empty() {
        stdout
    } else {
        format!("gh {} failed", args.join(" "))
    };
    Err(classify_gh_error(&detail))
}

/// Classifies `gh` stderr output into actionable status variants.
pub fn classify_gh_error(detail: &str) -> GhStatus {
    let lower = detail.to_ascii_lowercase();
    if lower.contains("not logged")
        || lower.contains("gh auth login")
        || lower.contains("authentication")
        || lower.contains("no oauth token")
        || lower.contains("401")
    {
        return GhStatus::NotAuthenticated {
            detail: detail.to_string(),
        };
    }
    if lower.contains("rate limit")
        || lower.contains("secondary rate")
        || lower.contains("api rate limit exceeded")
        || lower.contains("403")
    {
        return GhStatus::RateLimited {
            detail: detail.to_string(),
        };
    }
    GhStatus::Error {
        detail: detail.to_string(),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhOwner {
    login: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhBranchRef {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhRepoListRow {
    name: String,
    #[serde(default)]
    name_with_owner: String,
    owner: Option<GhOwner>,
    description: Option<String>,
    #[serde(default)]
    is_private: bool,
    #[serde(default)]
    is_fork: bool,
    #[serde(default)]
    is_archived: bool,
    url: String,
    ssh_url: Option<String>,
    default_branch_ref: Option<GhBranchRef>,
    #[serde(default)]
    updated_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhSearchRepoRow {
    name: String,
    #[serde(default)]
    full_name: String,
    owner: Option<GhOwner>,
    description: Option<String>,
    #[serde(default)]
    is_private: bool,
    #[serde(default)]
    is_fork: bool,
    #[serde(default)]
    is_archived: bool,
    url: String,
    #[serde(default)]
    updated_at: String,
}

fn parse_repo_list_json(json: &str) -> Result<Vec<GitHubRepo>, String> {
    if json.trim().is_empty() {
        return Ok(Vec::new());
    }
    let rows: Vec<GhRepoListRow> =
        serde_json::from_str(json).map_err(|e| format!("Invalid gh repo list JSON: {e}"))?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let owner = row
                .owner
                .map(|o| o.login)
                .or_else(|| {
                    row.name_with_owner
                        .split_once('/')
                        .map(|(o, _)| o.to_string())
                })
                .unwrap_or_default();
            let name_with_owner = if row.name_with_owner.is_empty() && !owner.is_empty() {
                format!("{owner}/{}", row.name)
            } else {
                row.name_with_owner
            };
            GitHubRepo {
                name: row.name,
                name_with_owner,
                owner,
                description: row.description.filter(|d| !d.trim().is_empty()),
                is_private: row.is_private,
                is_fork: row.is_fork,
                is_archived: row.is_archived,
                url: row.url,
                ssh_url: row.ssh_url.filter(|s| !s.trim().is_empty()),
                default_branch: row
                    .default_branch_ref
                    .map(|b| b.name)
                    .filter(|b| !b.is_empty()),
                updated_at: row.updated_at,
            }
        })
        .collect())
}

fn parse_search_repos_json(json: &str) -> Result<Vec<GitHubRepo>, String> {
    if json.trim().is_empty() {
        return Ok(Vec::new());
    }
    let rows: Vec<GhSearchRepoRow> =
        serde_json::from_str(json).map_err(|e| format!("Invalid gh search repos JSON: {e}"))?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let owner = row
                .owner
                .map(|o| o.login)
                .or_else(|| row.full_name.split_once('/').map(|(o, _)| o.to_string()))
                .unwrap_or_default();
            let name_with_owner = if row.full_name.is_empty() && !owner.is_empty() {
                format!("{owner}/{}", row.name)
            } else {
                row.full_name
            };
            GitHubRepo {
                name: row.name,
                name_with_owner,
                owner,
                description: row.description.filter(|d| !d.trim().is_empty()),
                is_private: row.is_private,
                is_fork: row.is_fork,
                is_archived: row.is_archived,
                url: row.url,
                ssh_url: None,
                default_branch: None,
                updated_at: row.updated_at,
            }
        })
        .collect())
}

fn merge_and_sort_repos(repos: Vec<GitHubRepo>) -> Vec<GitHubRepo> {
    let mut seen = HashSet::new();
    let mut unique = Vec::with_capacity(repos.len());
    for repo in repos {
        let key = repo.name_with_owner.to_ascii_lowercase();
        if seen.insert(key) {
            unique.push(repo);
        }
    }
    unique.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.name_with_owner.cmp(&b.name_with_owner))
    });
    unique
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gh_repo_list_and_search_json() {
        let list_json = r#"[
            {
                "name": "natsu",
                "nameWithOwner": "ChenRuoT/natsu",
                "owner": { "login": "ChenRuoT" },
                "description": "Multi-agent workbench",
                "isPrivate": false,
                "isFork": false,
                "isArchived": false,
                "url": "https://github.com/ChenRuoT/natsu",
                "sshUrl": "git@github.com:ChenRuoT/natsu.git",
                "defaultBranchRef": { "name": "main" },
                "updatedAt": "2026-12-29T10:00:00Z"
            },
            {
                "name": "secret-app",
                "nameWithOwner": "acme/secret-app",
                "owner": { "login": "acme" },
                "description": "",
                "isPrivate": true,
                "isFork": true,
                "isArchived": false,
                "url": "https://github.com/acme/secret-app",
                "defaultBranchRef": { "name": "develop" },
                "updatedAt": "2026-12-30T10:00:00Z"
            }
        ]"#;
        let parsed = merge_and_sort_repos(parse_repo_list_json(list_json).unwrap());
        assert_eq!(parsed.len(), 2);
        // Sorted by updated_at descending
        assert_eq!(parsed[0].name_with_owner, "acme/secret-app");
        assert!(parsed[0].is_private);
        assert!(parsed[0].is_fork);
        assert_eq!(parsed[0].description, None);
        assert_eq!(parsed[0].default_branch.as_deref(), Some("develop"));
        assert_eq!(
            parsed[1].clone_url(),
            "https://github.com/ChenRuoT/natsu.git"
        );

        let search_json = r#"[
            {
                "name": "natsu",
                "fullName": "ChenRuoT/natsu",
                "owner": { "login": "ChenRuoT" },
                "description": "Workbench",
                "isPrivate": false,
                "isFork": false,
                "isArchived": false,
                "url": "https://github.com/ChenRuoT/natsu",
                "updatedAt": "2026-12-29T10:00:00Z"
            }
        ]"#;
        let searched = parse_search_repos_json(search_json).unwrap();
        assert_eq!(searched.len(), 1);
        assert_eq!(searched[0].name_with_owner, "ChenRuoT/natsu");
    }

    #[test]
    fn classifies_gh_auth_and_rate_limit_errors() {
        assert!(matches!(
            classify_gh_error("To get started with GitHub CLI, please run:  gh auth login"),
            GhStatus::NotAuthenticated { .. }
        ));
        assert!(matches!(
            classify_gh_error("HTTP 403: API rate limit exceeded for user"),
            GhStatus::RateLimited { .. }
        ));
        assert!(matches!(
            classify_gh_error("dial tcp: lookup api.github.com: no such host"),
            GhStatus::Error { .. }
        ));
    }

    #[test]
    fn deduplicates_repos_case_insensitively() {
        let a = GitHubRepo {
            name: "natsu".into(),
            name_with_owner: "ChenRuoT/natsu".into(),
            owner: "ChenRuoT".into(),
            description: None,
            is_private: false,
            is_fork: false,
            is_archived: false,
            url: "https://github.com/ChenRuoT/natsu".into(),
            ssh_url: None,
            default_branch: Some("main".into()),
            updated_at: "2026-12-29T10:00:00Z".into(),
        };
        let mut b = a.clone();
        b.name_with_owner = "chenruot/natsu".into();
        let merged = merge_and_sort_repos(vec![a, b]);
        assert_eq!(merged.len(), 1);
    }
}
