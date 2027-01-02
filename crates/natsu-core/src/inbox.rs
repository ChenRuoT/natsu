//! Native Inbox services. Provider adapters preserve the Tauri API's requests,
//! validation, response parsers and credential file formats.
mod avatar;
mod media;
pub use media::png as media_png;
pub mod azure_devops;
pub use avatar::png as avatar_png;
mod github;
mod http;
mod pages;
pub use pages::GitHubPages;
pub mod gitlab;
pub mod jira;
pub mod linear;

use crate::{desktop_preferences::DesktopPreferences, session_groups::WorkItem, store::Store};
use chrono::{Datelike, Local, TimeZone};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
};

/// How many requests one provider's refresh has open at a time.
pub(super) const MAX_CONCURRENT_REQUESTS: usize = 4;

pub(super) fn map_bounded<T, R, F>(items: Vec<T>, max_concurrency: usize, work: F) -> Vec<R>
where
    T: Send,
    R: Send,
    F: Fn(T) -> R + Sync,
{
    let total = items.len();
    if total == 0 {
        return Vec::new();
    }
    let workers = max_concurrency.max(1).min(total);
    if workers == 1 {
        return items.into_iter().map(work).collect();
    }
    let queue = Mutex::new(items.into_iter().enumerate().collect::<VecDeque<_>>());
    let collected = Mutex::new(Vec::with_capacity(total));
    let work_ref = &work;
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                let mut local = Vec::new();
                loop {
                    let next = queue.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
                    let Some((index, item)) = next else {
                        break;
                    };
                    local.push((index, work_ref(item)));
                }
                collected
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .extend(local);
            });
        }
    });
    let mut entries = collected.into_inner().unwrap_or_else(|e| e.into_inner());
    entries.sort_by_key(|(index, _)| *index);
    entries.into_iter().map(|(_, value)| value).collect()
}

pub(super) fn try_map_bounded<T, R, E, F>(
    items: Vec<T>,
    max_concurrency: usize,
    work: F,
) -> Result<Vec<R>, E>
where
    T: Send,
    R: Send,
    E: Send,
    F: Fn(T) -> Result<R, E> + Sync,
{
    let total = items.len();
    if total == 0 {
        return Ok(Vec::new());
    }
    let workers = max_concurrency.max(1).min(total);
    if workers == 1 {
        return items.into_iter().map(work).collect();
    }
    let queue = Mutex::new(items.into_iter().enumerate().collect::<VecDeque<_>>());
    let failed = AtomicBool::new(false);
    let collected = Mutex::new(Vec::with_capacity(total));
    let work_ref = &work;
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                let mut local = Vec::new();
                loop {
                    if failed.load(Ordering::Relaxed) {
                        break;
                    }
                    let next = queue.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
                    let Some((index, item)) = next else {
                        break;
                    };
                    let result = work_ref(item);
                    if result.is_err() {
                        failed.store(true, Ordering::Relaxed);
                    }
                    local.push((index, result));
                }
                collected
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .extend(local);
            });
        }
    });
    let mut entries = collected.into_inner().unwrap_or_else(|e| e.into_inner());
    entries.sort_by_key(|(index, _)| *index);
    let mut output = Vec::with_capacity(entries.len());
    for (_, result) in entries {
        output.push(result?);
    }
    Ok(output)
}

pub const PROVIDERS: [&str; 5] = ["github", "linear", "jira", "gitlab", "azuredevops"];
pub fn provider_label(provider: &str) -> &'static str {
    match provider {
        "linear" => "Linear",
        "jira" => "Jira",
        "gitlab" => "GitLab",
        "azuredevops" => "ADO",
        _ => "GitHub",
    }
}
pub fn is_tracker(provider: &str) -> bool {
    matches!(provider, "linear" | "jira")
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Label {
    pub name: String,
    pub color: String,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Person {
    pub login: String,
    pub avatar_url: String,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Item {
    pub provider: String,
    pub kind: String,
    pub id: String,
    pub identifier: String,
    pub number: i64,
    pub title: String,
    pub url: String,
    pub state: String,
    pub state_type: String,
    pub state_reason: String,
    pub created_at: String,
    pub updated_at: String,
    pub labels: Vec<Label>,
    pub assignees: Vec<Person>,
    pub draft: bool,
    pub repo: String,
    pub team_id: String,
    pub team_name: String,
    pub project_id: String,
    pub project_name: String,
    pub project_path: String,
    pub attention_reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
}
impl Item {
    pub fn key(&self) -> String {
        let identity = if self.provider == "linear" {
            let id = if self.identifier.trim().is_empty() {
                self.id.trim()
            } else {
                self.identifier.trim()
            };
            if id.is_empty() {
                format!("linear:{}", self.number)
            } else {
                id.to_lowercase()
            }
        } else if self.provider == "jira" {
            let id = if self.id.trim().is_empty() {
                self.identifier.trim()
            } else {
                self.id.trim()
            };
            if id.is_empty() {
                format!("jira:{}", self.number)
            } else {
                id.to_lowercase()
            }
        } else if !self.repo.trim().is_empty() {
            format!(
                "{}:{}:{}",
                self.repo.trim().to_lowercase(),
                self.kind,
                self.number
            )
        } else if !self.url.trim().is_empty() {
            self.url.trim().to_lowercase()
        } else {
            format!("{}:{}", self.kind, self.number)
        };
        format!("{}:{identity}", self.provider)
    }
    pub fn reference(&self) -> String {
        if self.identifier.is_empty() {
            format!("#{}", self.number)
        } else {
            self.identifier.clone()
        }
    }
    pub fn updated_ms(&self) -> i64 {
        timestamp_ms(&self.updated_at)
    }
    pub fn status(&self) -> &'static str {
        if self.state.eq_ignore_ascii_case("merged") {
            "Merged"
        } else if matches!(
            self.state.to_lowercase().as_str(),
            "closed" | "done" | "resolved" | "removed" | "completed"
        ) || matches!(self.state_type.as_str(), "completed" | "canceled" | "done")
        {
            "Closed"
        } else if self.draft {
            "Draft"
        } else {
            "Open"
        }
    }
    pub fn work_item(&self) -> WorkItem {
        WorkItem {
            kind: self.kind.clone(),
            repo: self.repo.clone(),
            number: self.number.max(0) as u64,
            url: self.url.clone(),
            provider: Some(self.provider.clone()),
            identifier: (!self.identifier.is_empty()).then(|| self.identifier.clone()),
        }
    }
    /// Suggested git branch name for starting a worktree from this item.
    /// Linear items prefer their API-provided `branchName`; Jira and GitHub
    /// generate `<identifier-or-number>-<slug>`.
    pub fn suggested_branch_name(&self) -> String {
        if let Some(branch) = self
            .branch_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return branch.to_string();
        }
        let raw_id = self.identifier.trim().trim_start_matches('#');
        let prefix = if !raw_id.is_empty() {
            slugify_branch_segment(raw_id, 32)
        } else if self.number > 0 {
            self.number.to_string()
        } else {
            "issue".to_string()
        };
        let slug = slugify_branch_segment(&self.title, 48);
        if slug.is_empty() {
            prefix
        } else {
            format!("{prefix}-{slug}")
        }
    }
    /// Scope key for remembering per-team / per-project "auto In Progress" preference.
    pub fn auto_in_progress_key(&self) -> Option<String> {
        if !is_tracker(&self.provider) {
            return None;
        }
        let scope = if !self.team_id.trim().is_empty() {
            self.team_id.trim()
        } else if !self.repo.trim().is_empty() {
            self.repo.trim()
        } else {
            "default"
        };
        Some(format!("{}:{scope}", self.provider))
    }
    /// Scope key used for caching issue metadata (statuses, members, labels, priorities).
    pub fn metadata_cache_key(&self) -> Option<String> {
        match self.provider.as_str() {
            "github" if !self.repo.trim().is_empty() => {
                Some(format!("github:{}", self.repo.trim().to_ascii_lowercase()))
            }
            "linear" if !self.team_id.trim().is_empty() => {
                Some(format!("linear:{}", self.team_id.trim()))
            }
            "jira" if !self.identifier.trim().is_empty() => Some(format!(
                "jira:{}",
                self.identifier.trim().to_ascii_uppercase()
            )),
            _ => None,
        }
    }
    pub fn prompt(&self, body: &str, ask: bool) -> String {
        format!(
            "{}\n\n{} {}: {}\n{}\n\n{}",
            if ask {
                "Help me understand and discuss this work item."
            } else {
                "Work on this item. Read its description and discussion, inspect the project, and implement the required changes."
            },
            provider_label(&self.provider),
            self.reference(),
            self.title,
            self.url,
            body
        )
    }
}
pub fn timestamp_ms(value: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(value)
        .map(|at| at.timestamp_millis())
        .unwrap_or(0)
}
pub fn relative_time(value: &str) -> String {
    let at = timestamp_ms(value);
    if at == 0 {
        return String::new();
    }
    let seconds = ((crate::time::now_ms() as i64 - at).max(0)) / 1000;
    match seconds {
        0..60 => "now".into(),
        60..3600 => format!("{}m", seconds / 60),
        3600..86400 => format!("{}h", seconds / 3600),
        86400..604800 => format!("{}d", seconds / 86400),
        _ => chrono::DateTime::from_timestamp_millis(at)
            .map(|d| d.format("%b %-d").to_string())
            .unwrap_or_default(),
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Details {
    pub body: String,
    pub author: String,
    pub author_avatar_url: String,
    pub base_ref_name: String,
    pub head_ref_name: String,
    pub review_decision: String,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Comment {
    pub id: String,
    pub kind: String,
    pub author: String,
    pub author_avatar_url: String,
    pub body: String,
    pub created_at: String,
    pub url: String,
    pub state: String,
    pub path: String,
    pub line: Option<i64>,
    pub resolved: bool,
    pub thread_id: String,
    pub replies: Vec<Comment>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Commit {
    pub oid: String,
    pub message_headline: String,
    pub author: String,
    pub committed_date: String,
    pub url: String,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Thread {
    pub comments: Vec<Comment>,
    pub commits: Vec<Commit>,
    pub truncated: bool,
    pub review_decision: String,
    pub base_ref_name: String,
    pub head_ref_name: String,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DiffFile {
    pub path: String,
    pub additions: i64,
    pub deletions: i64,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Diff {
    pub additions: i64,
    pub deletions: i64,
    pub files: Vec<DiffFile>,
    pub patch: String,
    pub truncated: bool,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Check {
    pub name: String,
    pub workflow: String,
    pub state: String,
    pub url: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Checks {
    pub head_oid: String,
    pub checks: Vec<Check>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Status {
    pub connected: bool,
    pub installed: bool,
    pub authenticated: bool,
    pub url: String,
    pub site: String,
    pub email: String,
    pub organization: String,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct OptionRow {
    pub id: String,
    pub name: String,
    pub key: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StatusOption {
    pub id: String,
    pub name: String,
    pub state_type: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MemberOption {
    pub id: String,
    pub login: String,
    pub name: String,
    pub avatar_url: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LabelOption {
    pub id: String,
    pub name: String,
    pub color: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PriorityOption {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct IssueMetadata {
    pub statuses: Vec<StatusOption>,
    pub members: Vec<MemberOption>,
    pub labels: Vec<LabelOption>,
    pub priorities: Vec<PriorityOption>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IssueUpdate {
    pub status_id: Option<String>,
    pub assignee_id: Option<Option<String>>,
    pub priority_id: Option<Option<String>>,
    pub label_ids: Option<Vec<String>>,
    pub add_labels: Vec<String>,
    pub remove_labels: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IssueCreate {
    pub provider: String,
    pub target_id: String,
    pub project_path: String,
    pub title: String,
    pub description: String,
    pub priority_id: Option<String>,
    pub label_ids: Vec<String>,
    pub assignee_id: Option<String>,
}

fn slugify_branch_segment(title: &str, max_len: usize) -> String {
    let mut slug = String::new();
    let mut last_dash = true;
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash {
            slug.push('-');
            last_dash = true;
        }
        if slug.len() >= max_len {
            break;
        }
    }
    slug.trim_matches('-').to_string()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StatusFilter {
    pub open: bool,
    pub draft: bool,
    pub closed: bool,
    pub merged: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Filters {
    pub assigned_to_me: bool,
    pub hidden_projects: Vec<String>,
    pub hidden_linear_projects: Vec<String>,
    pub hidden_kinds: Vec<String>,
    pub time: String,
    pub status: StatusFilter,
}
impl Default for Filters {
    fn default() -> Self {
        Self {
            assigned_to_me: false,
            hidden_projects: vec![],
            hidden_linear_projects: vec![],
            hidden_kinds: vec![],
            time: "all".into(),
            status: StatusFilter::default(),
        }
    }
}
impl Filters {
    pub fn fetch_state(&self) -> &str {
        if self.status.closed || self.status.merged || !(self.status.open || self.status.draft) {
            "all"
        } else {
            "open"
        }
    }
    pub fn matches(&self, item: &Item, source: &str, search: &str) -> bool {
        if item.provider != source {
            return false;
        }
        let tracker = is_tracker(source);
        if !tracker
            && !((source == "gitlab" || source == "azuredevops") && self.assigned_to_me)
            && self.hidden_projects.contains(&item.project_path)
        {
            return false;
        }
        if !tracker && self.hidden_kinds.contains(&item.kind) {
            return false;
        }
        let linear_project = if item.project_id.is_empty() {
            "~none"
        } else {
            &item.project_id
        };
        if source == "linear"
            && self
                .hidden_linear_projects
                .iter()
                .any(|id| id == linear_project)
        {
            return false;
        }
        let s = &self.status;
        if (s.open || s.closed || (!tracker && (s.draft || s.merged)))
            && !match item.status() {
                "Open" => s.open,
                "Draft" => s.draft && !tracker,
                "Closed" => s.closed,
                "Merged" => s.merged && !tracker,
                _ => true,
            }
        {
            return false;
        }
        let now = Local::now();
        let start = match self.time.as_str() {
            "today" => Local
                .with_ymd_and_hms(now.year(), now.month(), now.day(), 0, 0, 0)
                .single()
                .map(|d| d.timestamp_millis())
                .unwrap_or(0),
            "7d" => now.timestamp_millis() - 7 * 86400000,
            "30d" => now.timestamp_millis() - 30 * 86400000,
            _ => 0,
        };
        if start > 0 && item.updated_ms() < start {
            return false;
        }
        let text = format!(
            "{} {} {} {} {} {}",
            item.title,
            item.reference(),
            item.number,
            item.repo,
            item.team_name,
            item.labels
                .iter()
                .map(|l| l.name.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        )
        .to_lowercase();
        search
            .split_whitespace()
            .all(|word| text.contains(&word.to_lowercase()))
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Seen {
    pub seeded: bool,
    pub items: BTreeMap<String, i64>,
}
impl Seen {
    pub fn unseen(&self, item: &Item) -> bool {
        self.seeded
            && self
                .items
                .get(&item.key())
                .is_none_or(|at| item.updated_ms() > *at)
    }
    pub fn mark(&mut self, item: &Item) {
        let old = self.items.entry(item.key()).or_default();
        *old = (*old).max(item.updated_ms());
    }
    pub fn seed(&mut self, items: &[Item]) {
        if !self.seeded && !items.is_empty() {
            for item in items {
                self.mark(item);
            }
            self.seeded = true;
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewState {
    pub source: String,
    pub filters: Filters,
    pub seen: Seen,
    pub hidden_linear_teams: Vec<String>,
    pub hidden_jira_projects: Vec<String>,
    pub list_width: f32,
    #[serde(default)]
    pub auto_in_progress: BTreeMap<String, bool>,
}
impl Default for ViewState {
    fn default() -> Self {
        Self {
            source: "github".into(),
            filters: Filters::default(),
            seen: Seen::default(),
            hidden_linear_teams: vec![],
            hidden_jira_projects: vec![],
            list_width: 280.,
            auto_in_progress: BTreeMap::new(),
        }
    }
}
impl ViewState {
    pub fn fetch_scope(&self, projects: &[PathBuf]) -> String {
        let mut paths = projects
            .iter()
            .map(|p| crate::files::path_key(&p.to_string_lossy()))
            .collect::<Vec<_>>();
        paths.sort();
        paths.dedup();
        let mut teams = self.hidden_linear_teams.clone();
        teams.sort();
        let mut jira = self.hidden_jira_projects.clone();
        jira.sort();
        format!(
            "{}:{}:{}:{}:{}",
            self.filters.assigned_to_me,
            self.filters.fetch_state(),
            paths.join("|"),
            teams.join(","),
            jira.join(",")
        )
    }
    pub fn load(store: &Store) -> Self {
        if let Some(state) = store
            .setting("native-inbox-state")
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str(&s).ok())
        {
            return state;
        }
        let desktop = store
            .data_dir()
            .map(DesktopPreferences::load)
            .unwrap_or_default();
        let mut state = Self::default();
        if let Some(source) = desktop
            .get("natsu.inboxSource")
            .filter(|s| PROVIDERS.contains(s))
        {
            state.source = source.into();
        }
        if let Some(filters) = desktop
            .json("natsu.inboxFilters")
            .and_then(|v| serde_json::from_value(v).ok())
        {
            state.filters = filters;
        }
        if let Some(seen) = desktop.json("natsu.inboxSeen") {
            state.seen = serde_json::from_value(seen.clone()).unwrap_or_else(|_| Seen {
                seeded: true,
                items: serde_json::from_value(seen).unwrap_or_default(),
            });
        }
        state.hidden_linear_teams = desktop
            .json("natsu.linearHiddenTeams")
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        state.hidden_jira_projects = desktop
            .json("natsu.jiraHiddenProjects")
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        state
    }
    pub fn save(&self, store: &Store) -> Result<(), String> {
        store.save_setting(
            "native-inbox-state",
            &serde_json::to_string(self).map_err(|e| e.to_string())?,
        )
    }
}
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub items: Vec<Item>,
    pub github: GitHubPages,
    pub errors: BTreeMap<String, String>,
    pub connections: BTreeMap<String, Status>,
    pub linear_teams: Vec<OptionRow>,
    pub jira_projects: Vec<OptionRow>,
}

/// The Tauri InboxNotificationTracker: provider baselines and revisions are
/// separate from the user's read state. Startup and query changes never
/// trigger automations for an existing backlog.
#[derive(Default)]
pub struct NotificationTracker {
    revisions: HashMap<String, i64>,
    primed: HashSet<String>,
    scope: Option<String>,
}
impl NotificationTracker {
    pub fn observe(&mut self, snapshot: &Snapshot, scope: String) -> Vec<Item> {
        if self.scope.as_ref() != Some(&scope) {
            self.primed.clear();
        }
        self.scope = Some(scope);
        let mut appeared = vec![];
        for item in &snapshot.items {
            if snapshot.errors.contains_key(&item.provider) {
                continue;
            }
            let at = item.updated_ms();
            if at == 0 {
                continue;
            }
            let project = match item.provider.as_str() {
                "linear" if !item.project_id.is_empty() => {
                    format!("linear:project:{}", item.project_id)
                }
                "linear" => format!("linear:team:{}:unassigned", item.team_id),
                "jira" => format!(
                    "jira:{}:project:{}",
                    item.url
                        .split('/')
                        .nth(2)
                        .unwrap_or("unknown")
                        .to_lowercase(),
                    if item.team_id.is_empty() {
                        &item.repo
                    } else {
                        &item.team_id
                    }
                ),
                _ if !item.project_path.is_empty() => crate::files::path_key(&item.project_path),
                _ => format!("{}:{}", item.provider, item.repo.to_lowercase()),
            };
            let id = if item.id.is_empty() {
                item.number.to_string()
            } else {
                item.id.clone()
            };
            let key = format!("{project}:{}:{id}", item.kind);
            let previous = self.revisions.get(&key).copied();
            if self.primed.contains(&item.provider) && previous.is_none() {
                appeared.push(item.clone());
            }
            self.revisions.insert(key, previous.unwrap_or(0).max(at));
        }
        for provider in PROVIDERS {
            if !snapshot.errors.contains_key(provider) {
                self.primed.insert(provider.into());
            }
        }
        appeared
    }
}

#[derive(Clone)]
pub struct Service {
    pub data_dir: PathBuf,
    pub cwd: PathBuf,
}
/// Pairs each repository with one checkout to fetch it through. Several
/// checkouts of the same repository share its rows, so the active checkout
/// goes first and keeps them when the inbox is scoped to it.
fn repo_checkouts<'a>(
    projects: &'a [PathBuf],
    cwd: &Path,
    repos: impl Fn(&Path) -> Option<Vec<String>> + Sync,
) -> Vec<(&'a PathBuf, String)> {
    let mut ordered = projects.iter().collect::<Vec<_>>();
    ordered.sort_by_key(|project| project.as_path() != cwd);
    let resolved = map_bounded(ordered, MAX_CONCURRENT_REQUESTS, |project| {
        (project, repos(project).unwrap_or_default())
    });
    let mut visited = HashSet::new();
    let mut checkouts = vec![];
    for (project, project_repos) in resolved {
        for repo in project_repos {
            if visited.insert(repo.to_lowercase()) {
                checkouts.push((project, repo));
            }
        }
    }
    checkouts
}

struct ProviderOutcome {
    provider: &'static str,
    connection: Option<Status>,
    items: Vec<Item>,
    error: Option<String>,
    github: Option<GitHubPages>,
    linear_teams: Option<Vec<OptionRow>>,
    jira_projects: Option<Vec<OptionRow>>,
}

impl ProviderOutcome {
    fn new(provider: &'static str) -> Self {
        Self {
            provider,
            connection: None,
            items: Vec::new(),
            error: None,
            github: None,
            linear_teams: None,
            jira_projects: None,
        }
    }
}

fn list_providers_with(fetch: impl Fn(&'static str) -> ProviderOutcome + Sync) -> Snapshot {
    let outcomes = map_bounded(PROVIDERS.to_vec(), PROVIDERS.len(), fetch);
    let mut snapshot = Snapshot::default();
    for outcome in outcomes {
        if let Some(status) = outcome.connection {
            snapshot.connections.insert(outcome.provider.into(), status);
        }
        if let Some(teams) = outcome.linear_teams {
            snapshot.linear_teams = teams;
        }
        if let Some(projects) = outcome.jira_projects {
            snapshot.jira_projects = projects;
        }
        match outcome.error {
            Some(error) => {
                if outcome.provider == "github" {
                    snapshot.github = GitHubPages::default();
                }
                snapshot.errors.insert(outcome.provider.into(), error);
            }
            None => {
                if let Some(github) = outcome.github {
                    snapshot.github = github;
                }
                snapshot.items.extend(outcome.items);
            }
        }
    }
    snapshot.items.sort_by(|a, b| {
        b.updated_ms()
            .cmp(&a.updated_ms())
            .then_with(|| a.title.cmp(&b.title))
    });
    let mut seen = HashSet::new();
    snapshot.items.retain(|i| seen.insert(i.key()));
    snapshot
}
/// Fetch the issues and pull requests of each checkout, in order. With
/// `pr_statuses` the pull requests take one request per status. Each of those is
/// a task of its own here, so that the limit counts every request.
fn fetch_checkouts(
    checkouts: &[(&PathBuf, String)],
    pr_statuses: &[&'static str],
    limit: u32,
    fetch: impl Fn(&str, &'static str, Option<&'static str>) -> Result<Vec<Item>, String> + Sync,
) -> Result<Vec<Item>, String> {
    let mut requests = vec![("issue", None)];
    if pr_statuses.is_empty() {
        requests.push(("pr", None));
    }
    requests.extend(pr_statuses.iter().map(|status| ("pr", Some(*status))));
    let tasks = checkouts
        .iter()
        .flat_map(|(project, repo)| {
            requests
                .iter()
                .map(move |request| (project, repo, *request))
        })
        .collect();
    let mut batches = try_map_bounded(
        tasks,
        MAX_CONCURRENT_REQUESTS,
        |(project, repo, (kind, status))| {
            let mut rows = fetch(repo, kind, status)?;
            for row in &mut rows {
                row.project_path = project.to_string_lossy().into_owned();
            }
            Ok::<_, String>(rows)
        },
    )?;
    if !pr_statuses.is_empty() {
        // The statuses of a repository become one list, newest first.
        for repo in batches.chunks_mut(requests.len()) {
            let mut prs: Vec<Item> = repo[1..].iter_mut().flat_map(std::mem::take).collect();
            prs.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
            prs.truncate(limit as usize);
            repo[1] = prs;
        }
    }
    Ok(batches.into_iter().flatten().collect())
}
fn convert<T: Serialize, U: DeserializeOwned>(value: T) -> Result<U, String> {
    serde_json::from_value(serde_json::to_value(value).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())
}
impl Service {
    pub fn status(&self, provider: &str) -> Result<Status, String> {
        match provider {
            "linear" => convert(linear::linear_status(self.data_dir.clone())?),
            "jira" => convert(jira::jira_status(self.data_dir.clone())?),
            "gitlab" => convert(gitlab::gitlab_status(self.data_dir.clone())?),
            "azuredevops" => convert(azure_devops::azure_devops_status(self.data_dir.clone())?),
            _ => {
                let installed = crate::scm::resolve_gui_binary("gh").is_some();
                let authenticated = installed
                    && run_gh(
                        &self.cwd,
                        &["auth", "status", "--active", "--hostname", "github.com"],
                        true,
                    )
                    .is_ok();
                Ok(Status {
                    installed,
                    authenticated,
                    connected: authenticated,
                    ..Default::default()
                })
            }
        }
    }
    pub fn connect(
        &self,
        provider: &str,
        url: String,
        email: String,
        token: String,
    ) -> Result<Status, String> {
        match provider {
            "linear" => convert(linear::linear_set_token(self.data_dir.clone(), token)?),
            "jira" => convert(jira::jira_set_config(
                self.data_dir.clone(),
                url,
                email,
                token,
            )?),
            "gitlab" => convert(gitlab::gitlab_set_config(
                self.data_dir.clone(),
                url,
                token,
            )?),
            "azuredevops" => convert(azure_devops::azure_devops_set_config(
                self.data_dir.clone(),
                url,
                token,
            )?),
            _ => self.status("github"),
        }
    }
    pub fn list(&self, projects: &[PathBuf], state: &ViewState) -> Snapshot {
        let limit = if state.filters.fetch_state() == "all" {
            100
        } else {
            40
        };
        list_providers_with(|provider| self.list_provider(provider, projects, state, limit))
    }

    fn list_provider(
        &self,
        provider: &'static str,
        projects: &[PathBuf],
        state: &ViewState,
        limit: u32,
    ) -> ProviderOutcome {
        let mut outcome = ProviderOutcome::new(provider);
        let status = match self.status(provider) {
            Ok(status) => status,
            Err(error) => {
                outcome.error = Some(error);
                return outcome;
            }
        };
        let connected = status.connected;
        outcome.connection = Some(status);
        if !connected {
            return outcome;
        }
        let result: Result<Vec<Item>, String> = (|| {
            if provider == "linear" {
                let (teams, issues) = if state.hidden_linear_teams.is_empty() {
                    std::thread::scope(|scope| {
                        let teams_handle =
                            scope.spawn(|| linear::linear_list_teams(self.data_dir.clone()));
                        let issues_handle = scope.spawn(|| {
                            linear::linear_list_issues(
                                self.data_dir.clone(),
                                state.filters.assigned_to_me,
                                state.filters.fetch_state().into(),
                                vec![],
                                Some(limit),
                            )
                        });
                        let teams = teams_handle
                            .join()
                            .unwrap_or_else(|_| Err("Linear teams task panicked".into()));
                        let issues = issues_handle
                            .join()
                            .unwrap_or_else(|_| Err("Linear issues task panicked".into()));
                        (teams, Some(issues))
                    })
                } else {
                    (linear::linear_list_teams(self.data_dir.clone()), None)
                };
                let teams = teams?;
                let visible = teams
                    .iter()
                    .filter(|t| !state.hidden_linear_teams.contains(&t.id))
                    .map(|t| t.id.clone())
                    .collect::<Vec<_>>();
                outcome.linear_teams = Some(convert(teams)?);
                if !state.hidden_linear_teams.is_empty() && visible.is_empty() {
                    return Ok(vec![]);
                }
                let issues = match issues {
                    Some(result) => result?,
                    None => linear::linear_list_issues(
                        self.data_dir.clone(),
                        state.filters.assigned_to_me,
                        state.filters.fetch_state().into(),
                        visible,
                        Some(limit),
                    )?,
                };
                return convert(issues);
            }
            if provider == "jira" {
                let (jira_projects, issues) = if state.hidden_jira_projects.is_empty() {
                    std::thread::scope(|scope| {
                        let projects_handle =
                            scope.spawn(|| jira::jira_list_projects(self.data_dir.clone()));
                        let issues_handle = scope.spawn(|| {
                            jira::jira_list_issues(
                                self.data_dir.clone(),
                                state.filters.assigned_to_me,
                                state.filters.fetch_state().into(),
                                vec![],
                                Some(limit),
                            )
                        });
                        let jira_projects = projects_handle
                            .join()
                            .unwrap_or_else(|_| Err("Jira projects task panicked".into()));
                        let issues = issues_handle
                            .join()
                            .unwrap_or_else(|_| Err("Jira issues task panicked".into()));
                        (jira_projects, Some(issues))
                    })
                } else {
                    (jira::jira_list_projects(self.data_dir.clone()), None)
                };
                let jira_projects = jira_projects?;
                let visible = jira_projects
                    .iter()
                    .filter(|p| !state.hidden_jira_projects.contains(&p.id))
                    .map(|p| p.id.clone())
                    .collect::<Vec<_>>();
                outcome.jira_projects = Some(convert(jira_projects)?);
                if !state.hidden_jira_projects.is_empty() && visible.is_empty() {
                    return Ok(vec![]);
                }
                let issues = match issues {
                    Some(result) => result?,
                    None => jira::jira_list_issues(
                        self.data_dir.clone(),
                        state.filters.assigned_to_me,
                        state.filters.fetch_state().into(),
                        visible,
                        Some(limit),
                    )?,
                };
                return convert(issues);
            }
            if state.filters.assigned_to_me && provider != "github" {
                let batches =
                    try_map_bounded(vec!["issue", "pr"], MAX_CONCURRENT_REQUESTS, |kind| {
                        let rows: Vec<Item> = if provider == "gitlab" {
                            convert(gitlab::gitlab_list_todos(
                                self.data_dir.clone(),
                                kind.into(),
                                Some(limit),
                            )?)?
                        } else {
                            convert(azure_devops::azure_devops_list_todos(
                                self.data_dir.clone(),
                                kind.into(),
                                Some(limit),
                            )?)?
                        };
                        Ok::<Vec<Item>, String>(
                            rows.into_iter()
                                .map(|mut item| {
                                    item.provider = provider.into();
                                    item
                                })
                                .collect(),
                        )
                    })?;
                return Ok(batches.into_iter().flatten().collect());
            }
            let checkouts = repo_checkouts(projects, &self.cwd, |project| {
                match provider {
                    "github" => github::git_github_repositories_for(project),
                    "gitlab" => gitlab::gitlab_repo(
                        self.data_dir.clone(),
                        project.to_string_lossy().into_owned(),
                    )
                    .map(|r| vec![r]),
                    _ => azure_devops::azure_devops_repo(
                        self.data_dir.clone(),
                        project.to_string_lossy().into_owned(),
                    )
                    .map(|r| vec![r]),
                }
                .ok()
            });
            if provider == "github" {
                let mut github_pages = GitHubPages::default();
                let items = github_pages.first_all(&checkouts, &state.filters, limit)?;
                outcome.github = Some(github_pages);
                return Ok(items);
            }
            self.list_checkouts(provider, &checkouts, state.filters.fetch_state(), limit)
        })();
        match result {
            Ok(items) => outcome.items = items,
            Err(error) => {
                if provider == "github" {
                    outcome.github = None;
                }
                outcome.error = Some(error);
            }
        }
        outcome
    }
    /// The issues and pull requests of each GitLab or Azure DevOps checkout.
    fn list_checkouts(
        &self,
        provider: &'static str,
        checkouts: &[(&PathBuf, String)],
        fetch_state: &str,
        limit: u32,
    ) -> Result<Vec<Item>, String> {
        let statuses: &[&str] = if provider == "azuredevops" && fetch_state == "all" {
            &azure_devops::ALL_PR_STATUSES
        } else {
            &[]
        };
        let mut items = fetch_checkouts(checkouts, statuses, limit, |repo, kind, status| {
            let (app, repo) = (self.data_dir.clone(), repo.to_owned());
            match (provider, status) {
                (_, Some(status)) => convert(azure_devops::azure_devops_list_prs_with_status(
                    app,
                    repo,
                    status,
                    limit * 2,
                )?),
                ("gitlab", _) => convert(gitlab::gitlab_list_work_items_for_repo(
                    app,
                    repo,
                    kind.into(),
                    false,
                    fetch_state.into(),
                    Some(limit),
                )?),
                _ => convert(azure_devops::azure_devops_list_work_items_for_repo(
                    app,
                    repo,
                    kind.into(),
                    false,
                    fetch_state.into(),
                    Some(limit),
                )?),
            }
        })?;
        for item in &mut items {
            item.provider = provider.into();
        }
        Ok(items)
    }
    pub fn details(&self, item: &Item) -> Result<Details, String> {
        match item.provider.as_str() {
            "linear" => convert(linear::linear_issue_details(
                self.data_dir.clone(),
                item.id.clone(),
            )?),
            "jira" => convert(jira::jira_issue_details(
                self.data_dir.clone(),
                item.identifier.clone(),
            )?),
            "gitlab" => convert(gitlab::gitlab_work_item_details(
                self.data_dir.clone(),
                item.repo.clone(),
                item.kind.clone(),
                item.number,
            )?),
            "azuredevops" => convert(azure_devops::azure_devops_work_item_details(
                self.data_dir.clone(),
                item.repo.clone(),
                item.kind.clone(),
                item.number,
            )?),
            _ => convert(github::git_github_work_item_details_for(
                self.project(item),
                &item.repo,
                &item.kind,
                item.number,
            )?),
        }
    }
    fn project<'a>(&'a self, item: &'a Item) -> &'a Path {
        if item.project_path.is_empty() {
            &self.cwd
        } else {
            Path::new(&item.project_path)
        }
    }
    pub fn thread(&self, item: &Item) -> Result<Thread, String> {
        match item.provider.as_str() {
            "linear" => convert(linear::linear_issue_thread(
                self.data_dir.clone(),
                item.id.clone(),
            )?),
            "jira" => convert(jira::jira_issue_thread(
                self.data_dir.clone(),
                item.identifier.clone(),
            )?),
            "gitlab" => convert(gitlab::gitlab_work_item_thread(
                self.data_dir.clone(),
                item.repo.clone(),
                item.kind.clone(),
                item.number,
            )?),
            "azuredevops" => convert(azure_devops::azure_devops_work_item_thread(
                self.data_dir.clone(),
                item.repo.clone(),
                item.kind.clone(),
                item.number,
            )?),
            _ => convert(github::git_github_work_item_thread_for(
                self.project(item),
                &item.repo,
                &item.kind,
                item.number,
            )?),
        }
    }
    pub fn comment(&self, item: &Item, body: String, reply_to: String) -> Result<String, String> {
        match item.provider.as_str() {
            "linear" => {
                linear::linear_issue_comment(self.data_dir.clone(), item.id.clone(), body, reply_to)
            }
            "jira" => {
                jira::jira_issue_comment(self.data_dir.clone(), item.identifier.clone(), body)
            }
            "gitlab" => gitlab::gitlab_work_item_comment(
                self.data_dir.clone(),
                item.repo.clone(),
                item.kind.clone(),
                item.number,
                body,
            ),
            "azuredevops" => azure_devops::azure_devops_work_item_comment(
                self.data_dir.clone(),
                item.repo.clone(),
                item.kind.clone(),
                item.number,
                body,
            ),
            _ => github::git_github_work_item_comment_for(
                self.project(item),
                &item.repo,
                &item.kind,
                item.number,
                &body,
                &reply_to,
            ),
        }
    }
    pub fn diff(&self, item: &Item) -> Result<Diff, String> {
        self.diff_context(item, false)
    }
    pub fn diff_context(&self, item: &Item, full_context: bool) -> Result<Diff, String> {
        match item.provider.as_str() {
            "gitlab" => convert(gitlab::gitlab_mr_diff(
                self.data_dir.clone(),
                item.repo.clone(),
                item.number,
            )?),
            "azuredevops" => convert(azure_devops::azure_devops_mr_diff(
                self.data_dir.clone(),
                item.repo.clone(),
                item.number,
            )?),
            "github" => convert(github::git_github_pr_diff_for(
                self.project(item),
                &item.repo,
                item.number,
                full_context,
            )?),
            _ => Err("This issue has no pull request diff".into()),
        }
    }
    pub fn checks(&self, item: &Item) -> Result<Checks, String> {
        convert(github::git_github_pr_checks_for(
            self.project(item),
            &item.repo,
            item.number,
        )?)
    }
    pub fn action(&self, item: &Item, action: &str) -> Result<Item, String> {
        let mut updated: Item = convert(github::git_github_pr_action_for(
            self.project(item),
            &item.repo,
            item.number,
            action,
        )?)?;
        updated.provider = item.provider.clone();
        updated.project_path = item.project_path.clone();
        Ok(updated)
    }
    /// Lists GitHub repositories `(owner/repo, project_path)` across the known local projects.
    pub fn github_repos(&self, projects: &[PathBuf]) -> Vec<(String, String)> {
        repo_checkouts(projects, &self.cwd, |project| {
            github::git_github_repositories_for(project).ok()
        })
        .into_iter()
        .map(|(project, repo)| (repo, project.to_string_lossy().into_owned()))
        .collect()
    }
    /// Queries available statuses, members, labels, and priorities for an issue or target container.
    pub fn issue_metadata(
        &self,
        provider: &str,
        target_id: &str,
        item: Option<&Item>,
    ) -> Result<IssueMetadata, String> {
        match provider {
            "github" => {
                let root = item.map(|i| self.project(i)).unwrap_or(self.cwd.as_path());
                let repo = item
                    .map(|i| i.repo.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(target_id);
                let labels = github::git_github_repo_labels_for(root, repo)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|l| LabelOption {
                        id: l.name.clone(),
                        name: l.name,
                        color: l.color,
                    })
                    .collect();
                let members = github::git_github_repo_collaborators_for(root, repo)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|u| MemberOption {
                        id: u.login.clone(),
                        name: u.login.clone(),
                        login: u.login,
                        avatar_url: u.avatar_url,
                    })
                    .collect();
                Ok(IssueMetadata {
                    statuses: vec![
                        StatusOption {
                            id: "open".into(),
                            name: "Open".into(),
                            state_type: "open".into(),
                        },
                        StatusOption {
                            id: "closed".into(),
                            name: "Closed".into(),
                            state_type: "closed".into(),
                        },
                    ],
                    members,
                    labels,
                    priorities: Vec::new(),
                })
            }
            "linear" => {
                let team_id = item
                    .map(|i| i.team_id.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(target_id);
                let meta = linear::linear_team_metadata(self.data_dir.clone(), team_id.into())?;
                Ok(IssueMetadata {
                    statuses: meta
                        .states
                        .into_iter()
                        .map(|s| StatusOption {
                            id: s.id,
                            name: s.name,
                            state_type: s.state_type,
                        })
                        .collect(),
                    members: meta
                        .members
                        .into_iter()
                        .map(|m| MemberOption {
                            id: m.id,
                            login: m.login,
                            name: m.name,
                            avatar_url: m.avatar_url,
                        })
                        .collect(),
                    labels: meta
                        .labels
                        .into_iter()
                        .map(|l| LabelOption {
                            id: l.id,
                            name: l.name,
                            color: l.color,
                        })
                        .collect(),
                    priorities: vec![
                        PriorityOption {
                            id: "1".into(),
                            name: "Urgent".into(),
                        },
                        PriorityOption {
                            id: "2".into(),
                            name: "High".into(),
                        },
                        PriorityOption {
                            id: "3".into(),
                            name: "Medium".into(),
                        },
                        PriorityOption {
                            id: "4".into(),
                            name: "Low".into(),
                        },
                        PriorityOption {
                            id: "0".into(),
                            name: "No priority".into(),
                        },
                    ],
                })
            }
            "jira" => {
                let project = item
                    .map(|i| {
                        if !i.repo.is_empty() {
                            i.repo.as_str()
                        } else {
                            i.team_id.as_str()
                        }
                    })
                    .filter(|s| !s.is_empty())
                    .unwrap_or(target_id);
                let issue_key = item.map(|i| i.identifier.clone()).filter(|s| !s.is_empty());
                let meta =
                    jira::jira_project_metadata(self.data_dir.clone(), project.into(), issue_key)?;
                Ok(IssueMetadata {
                    statuses: meta
                        .transitions
                        .into_iter()
                        .map(|t| StatusOption {
                            id: t.id,
                            name: t.name,
                            state_type: t.state_type,
                        })
                        .collect(),
                    members: meta
                        .users
                        .into_iter()
                        .map(|u| MemberOption {
                            id: u.account_id,
                            login: u.display_name.clone(),
                            name: u.display_name,
                            avatar_url: u.avatar_url,
                        })
                        .collect(),
                    labels: meta
                        .labels
                        .into_iter()
                        .map(|l| LabelOption {
                            id: l.clone(),
                            name: l,
                            color: String::new(),
                        })
                        .collect(),
                    priorities: meta
                        .priorities
                        .into_iter()
                        .map(|p| PriorityOption {
                            id: p.id,
                            name: p.name,
                        })
                        .collect(),
                })
            }
            _ => Err("Issue editing is not supported for this provider".into()),
        }
    }
    /// Updates an existing GitHub, Linear, or Jira issue and returns the refreshed `Item`.
    pub fn update_issue(&self, item: &Item, update: &IssueUpdate) -> Result<Item, String> {
        match item.provider.as_str() {
            "github" => {
                if item.kind != "issue" {
                    return Err("Use pull request actions for pull requests".into());
                }
                let root = self.project(item);
                let mut latest: Option<Item> = None;
                if let Some(status) = update.status_id.as_deref() {
                    let close = status.eq_ignore_ascii_case("closed")
                        || status.eq_ignore_ascii_case("close");
                    let raw =
                        github::git_github_issue_state_for(root, &item.repo, item.number, close)?;
                    latest = Some(convert(raw)?);
                }
                let mut add_assignees = Vec::new();
                let mut remove_assignees = Vec::new();
                if let Some(assignee) = &update.assignee_id {
                    match assignee.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                        Some(login) => {
                            for existing in &item.assignees {
                                if !existing.login.eq_ignore_ascii_case(login) {
                                    remove_assignees.push(existing.login.clone());
                                }
                            }
                            if !item
                                .assignees
                                .iter()
                                .any(|existing| existing.login.eq_ignore_ascii_case(login))
                            {
                                add_assignees.push(login.to_string());
                            }
                        }
                        None => {
                            for existing in &item.assignees {
                                remove_assignees.push(existing.login.clone());
                            }
                        }
                    }
                }
                let mut add_labels = update.add_labels.clone();
                let mut remove_labels = update.remove_labels.clone();
                if let Some(desired) = &update.label_ids {
                    for label in desired {
                        if !item
                            .labels
                            .iter()
                            .any(|existing| existing.name.eq_ignore_ascii_case(label))
                        {
                            add_labels.push(label.clone());
                        }
                    }
                    for existing in &item.labels {
                        if !desired
                            .iter()
                            .any(|label| label.eq_ignore_ascii_case(&existing.name))
                        {
                            remove_labels.push(existing.name.clone());
                        }
                    }
                }
                if !add_labels.is_empty()
                    || !remove_labels.is_empty()
                    || !add_assignees.is_empty()
                    || !remove_assignees.is_empty()
                {
                    let raw = github::git_github_issue_edit_for(
                        root,
                        &item.repo,
                        item.number,
                        &add_labels,
                        &remove_labels,
                        &add_assignees,
                        &remove_assignees,
                    )?;
                    latest = Some(convert(raw)?);
                }
                let mut updated = latest.unwrap_or_else(|| item.clone());
                updated.provider = "github".into();
                updated.project_path = item.project_path.clone();
                Ok(updated)
            }
            "linear" => {
                let updated: Item = convert(linear::linear_issue_update(
                    self.data_dir.clone(),
                    item.id.clone(),
                    update.status_id.clone(),
                    update.assignee_id.clone(),
                    update.priority_id.clone(),
                    update.label_ids.clone(),
                )?)?;
                Ok(updated)
            }
            "jira" => {
                let mut latest: Option<Item> = None;
                if let Some(transition_id) = update.status_id.as_deref() {
                    latest = Some(convert(jira::jira_issue_transition(
                        self.data_dir.clone(),
                        item.identifier.clone(),
                        transition_id.to_string(),
                    )?)?);
                }
                if update.assignee_id.is_some()
                    || update.priority_id.is_some()
                    || update.label_ids.is_some()
                {
                    latest = Some(convert(jira::jira_issue_update(
                        self.data_dir.clone(),
                        item.identifier.clone(),
                        update.assignee_id.clone(),
                        update.priority_id.clone(),
                        update.label_ids.clone(),
                    )?)?);
                }
                latest.ok_or_else(|| "No Jira issue changes requested".into())
            }
            _ => Err("Issue editing is not supported for this provider".into()),
        }
    }
    /// Creates a new GitHub, Linear, or Jira issue and returns the created `Item`.
    pub fn create_issue(&self, request: &IssueCreate) -> Result<Item, String> {
        match request.provider.as_str() {
            "github" => {
                let root = if request.project_path.is_empty() {
                    self.cwd.as_path()
                } else {
                    Path::new(&request.project_path)
                };
                let mut item: Item = convert(github::git_github_issue_create_for(
                    root,
                    &request.target_id,
                    &request.title,
                    &request.description,
                    &request.label_ids,
                    request.assignee_id.as_deref(),
                )?)?;
                item.provider = "github".into();
                item.project_path = request.project_path.clone();
                Ok(item)
            }
            "linear" => convert(linear::linear_issue_create(
                self.data_dir.clone(),
                request.target_id.clone(),
                request.title.clone(),
                request.description.clone(),
                request.priority_id.clone(),
                request.label_ids.clone(),
                request.assignee_id.clone(),
            )?),
            "jira" => convert(jira::jira_issue_create(
                self.data_dir.clone(),
                request.target_id.clone(),
                request.title.clone(),
                request.description.clone(),
                request.priority_id.clone(),
                request.label_ids.clone(),
                request.assignee_id.clone(),
            )?),
            _ => Err("Creating issues is not supported for this provider".into()),
        }
    }
    /// Transitions a Linear or Jira issue to its "In Progress" state.
    pub fn transition_in_progress(&self, item: &Item) -> Result<Item, String> {
        match item.provider.as_str() {
            "linear" => convert(linear::linear_transition_in_progress(
                self.data_dir.clone(),
                item.id.clone(),
                item.team_id.clone(),
            )?),
            "jira" => convert(jira::jira_transition_in_progress(
                self.data_dir.clone(),
                item.identifier.clone(),
            )?),
            _ => Ok(item.clone()),
        }
    }
    /// The local worktree a merged pull request came from, if there is one.
    pub fn merged_worktree(
        &self,
        item: &Item,
    ) -> Result<Option<crate::merged_worktree::Cleanup>, String> {
        if item.provider != "github" || item.project_path.is_empty() {
            return Ok(None);
        }
        let project = self.project(item);
        let pr = github::git_github_merged_pr_for(project, &item.repo, item.number)?;
        crate::merged_worktree::find(project, &pr)
    }
}
pub(super) fn run_git(root: &Path, args: &[&str]) -> Result<String, String> {
    run_command("git", root, args, true)
}
/// githubWorkItem: one GitHub issue or pull request a message links to,
/// looked up with `gh` from `cwd` (any folder, when the session's is gone).
pub fn github_work_item(cwd: &Path, repo: &str, kind: &str, number: i64) -> Result<Item, String> {
    let mut item: Item = convert(github::git_github_work_item_for(
        &gh_root(cwd),
        repo,
        kind,
        number,
    )?)?;
    item.provider = "github".into();
    Ok(item)
}
/// githubWorkItemDetails for [`github_work_item`]'s item.
pub fn github_work_item_details(
    cwd: &Path,
    repo: &str,
    kind: &str,
    number: i64,
) -> Result<Details, String> {
    convert(github::git_github_work_item_details_for(
        &gh_root(cwd),
        repo,
        kind,
        number,
    )?)
}
fn gh_root(cwd: &Path) -> PathBuf {
    let cwd = crate::scm::expand_home(cwd);
    if cwd.is_dir() {
        cwd
    } else {
        crate::scm::shell::dirs_home()
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
    }
}
pub(super) fn run_gh(root: &Path, args: &[&str], allow_empty: bool) -> Result<String, String> {
    run_command("gh", root, args, allow_empty)
}
fn run_command(
    program: &str,
    root: &Path,
    args: &[&str],
    allow_empty: bool,
) -> Result<String, String> {
    let binary = crate::scm::resolve_gui_binary(program).ok_or_else(|| {
        format!(
            "{} is not installed. Install {} and check again.",
            if program == "gh" {
                "GitHub CLI (`gh`)"
            } else {
                program
            },
            program
        )
    })?;
    let mut command = Command::new(binary);
    command
        .current_dir(root)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_PAGER", "cat")
        .env("GIT_PAGER", "cat");
    crate::scm::shell::apply_gui_env(&mut command);
    crate::process::configure_child(&mut command);
    let output = command.output().map_err(|e| e.to_string())?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if stderr.is_empty() { stdout } else { stderr });
    }
    if stdout.is_empty() && !allow_empty {
        Err(format!("{program} returned no output"))
    } else {
        Ok(stdout)
    }
}

#[cfg(test)]
mod notification_tests {
    use super::*;

    fn item(number: i64, provider: &str) -> Item {
        Item {
            provider: provider.into(),
            kind: "issue".into(),
            repo: "acme/app".into(),
            number,
            id: number.to_string(),
            updated_at: "2026-10-21T10:00:00Z".into(),
            ..Item::default()
        }
    }
    fn snapshot(items: Vec<Item>) -> Snapshot {
        Snapshot {
            items,
            ..Snapshot::default()
        }
    }

    #[test]
    fn first_baseline_and_existing_revisions_never_appear() {
        let mut tracker = NotificationTracker::default();
        assert!(tracker
            .observe(&snapshot(vec![item(1, "github")]), "scope".into())
            .is_empty());
        let mut updated = item(1, "github");
        updated.updated_at = "2026-10-21T11:00:00Z".into();
        let appeared = tracker.observe(&snapshot(vec![updated, item(2, "github")]), "scope".into());
        assert_eq!(
            appeared.iter().map(|i| i.number).collect::<Vec<_>>(),
            vec![2]
        );
        assert!(tracker
            .observe(&snapshot(vec![item(2, "github")]), "scope".into())
            .is_empty());
    }

    #[test]
    fn failed_provider_has_its_own_successful_baseline() {
        let mut tracker = NotificationTracker::default();
        let mut failed = snapshot(vec![item(1, "linear")]);
        failed.errors.insert("linear".into(), "offline".into());
        assert!(tracker.observe(&failed, "scope".into()).is_empty());
        assert!(tracker
            .observe(&snapshot(vec![item(2, "linear")]), "scope".into())
            .is_empty());
        let appeared = tracker.observe(
            &snapshot(vec![item(2, "linear"), item(3, "linear")]),
            "scope".into(),
        );
        assert_eq!(appeared.len(), 1);
        assert_eq!(appeared[0].number, 3);
    }

    #[test]
    fn changing_query_baselines_new_scope_without_forgetting_known_items() {
        let mut tracker = NotificationTracker::default();
        assert!(tracker
            .observe(&snapshot(vec![item(1, "github")]), "one".into())
            .is_empty());
        assert!(tracker
            .observe(&snapshot(vec![item(2, "github")]), "two".into())
            .is_empty());
        assert!(tracker
            .observe(
                &snapshot(vec![item(1, "github"), item(2, "github")]),
                "two".into()
            )
            .is_empty());
        assert_eq!(
            tracker
                .observe(&snapshot(vec![item(3, "github")]), "two".into())
                .len(),
            1
        );
    }

    #[test]
    fn seen_keys_match_desktop_identity_rules() {
        let mut github = item(12, "github");
        github.url = "https://GitHub.com/Acme/App/pull/12/".into();
        assert_eq!(github.key(), "github:acme/app:issue:12");
        let mut linear = item(7, "linear");
        linear.id = "stable-id".into();
        linear.identifier = "MON-7".into();
        assert_eq!(linear.key(), "linear:mon-7");
    }

    #[test]
    fn two_checkouts_of_one_repository_fetch_it_through_the_active_one() {
        let first = PathBuf::from("/work/app");
        let second = PathBuf::from("/work/app-review");
        let other = PathBuf::from("/work/site");
        let projects = [first.clone(), second.clone(), other.clone()];
        let repos = |project: &Path| {
            Some(vec![if project == other {
                "acme/site".to_string()
            } else {
                "Acme/App".to_string()
            }])
        };
        for (cwd, owner) in [(&first, &first), (&second, &second), (&other, &first)] {
            let checkouts = repo_checkouts(&projects, cwd, repos);
            assert_eq!(checkouts.len(), 2, "each repository is fetched once");
            assert!(
                checkouts
                    .iter()
                    .any(|(project, repo)| *project == owner && repo == "Acme/App"),
                "from {cwd:?}: {checkouts:?}"
            );
        }
    }

    #[test]
    fn map_bounded_enforces_cap_and_preserves_input_order() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let inputs: Vec<usize> = (0..10).collect();
        let outputs = map_bounded(inputs.clone(), 3, |i| {
            let now = active.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(now, Ordering::SeqCst);
            // Reverse sleep so later items finish earlier if unordered.
            std::thread::sleep(Duration::from_millis(((10 - i) * 4) as u64));
            active.fetch_sub(1, Ordering::SeqCst);
            i * 2
        });
        let observed_peak = peak.load(Ordering::SeqCst);
        assert!(
            observed_peak >= 2,
            "expected parallel execution, peak was {observed_peak}"
        );
        assert!(
            observed_peak <= 3,
            "peak concurrency {observed_peak} exceeded cap 3"
        );
        assert_eq!(
            outputs,
            inputs.into_iter().map(|i| i * 2).collect::<Vec<_>>()
        );
    }

    #[test]
    fn requests_per_status_stay_within_the_limit_and_merge_per_repository() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        let projects: Vec<PathBuf> = (0..5)
            .map(|i| PathBuf::from(format!("/work/app-{i}")))
            .collect();
        let checkouts: Vec<(&PathBuf, String)> = projects
            .iter()
            .enumerate()
            .map(|(i, project)| (project, i.to_string()))
            .collect();
        let (open, peak) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let requests = AtomicUsize::new(0);
        let list = |statuses: &[&'static str], limit| {
            fetch_checkouts(&checkouts, statuses, limit, |repo, kind, status| {
                requests.fetch_add(1, Ordering::SeqCst);
                let now = open.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(20));
                open.fetch_sub(1, Ordering::SeqCst);
                // Later statuses hold newer pull requests.
                let at = status.map_or(0, |status| {
                    1 + azure_devops::ALL_PR_STATUSES
                        .iter()
                        .position(|known| *known == status)
                        .unwrap()
                });
                let mut row = item(repo.parse::<i64>().unwrap() * 10 + at as i64, "azuredevops");
                row.kind = kind.into();
                row.updated_at = format!("2026-10-21T1{at}:00:00Z");
                Ok(vec![row])
            })
            .unwrap()
        };

        let all = list(&azure_devops::ALL_PR_STATUSES, 2);
        assert_eq!(requests.load(Ordering::SeqCst), 5 * 4);
        let peak = peak.load(Ordering::SeqCst);
        assert!((2..=MAX_CONCURRENT_REQUESTS).contains(&peak), "peak {peak}");
        // An issue, then the two newest pull requests of any status.
        let numbers: Vec<_> = all.iter().map(|item| item.number).collect();
        let expected: Vec<i64> = (0..5)
            .flat_map(|repo| [0, 3, 2].map(|at| repo * 10 + at))
            .collect();
        assert_eq!(numbers, expected);
        for (item, repo) in all.iter().zip((0..5).flat_map(|repo| [repo; 3])) {
            assert_eq!(Path::new(&item.project_path), projects[repo]);
        }

        let open_only = list(&[], 2);
        assert_eq!(requests.load(Ordering::SeqCst), 5 * 4 + 5 * 2);
        assert_eq!(open_only.len(), 5 * 2);
    }

    #[test]
    fn repo_checkouts_runs_concurrently_with_deterministic_cwd_first_dedup() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        let active_cwd = PathBuf::from("/work/app-active");
        let other_checkout = PathBuf::from("/work/app-other");
        let extra_projects: Vec<PathBuf> = (0..4)
            .map(|i| PathBuf::from(format!("/work/extra-{i}")))
            .collect();
        let mut projects = vec![other_checkout.clone(), active_cwd.clone()];
        projects.extend(extra_projects.clone());

        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let calls = Mutex::new(HashMap::<PathBuf, usize>::new());

        let checkouts = repo_checkouts(&projects, &active_cwd, |project| {
            *calls
                .lock()
                .unwrap()
                .entry(project.to_path_buf())
                .or_default() += 1;
            let now = active.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(now, Ordering::SeqCst);
            // Make active_cwd slower than other_checkout to prove dedup order
            // does not depend on completion order.
            let delay_ms = if project == active_cwd.as_path() {
                60
            } else {
                25
            };
            std::thread::sleep(Duration::from_millis(delay_ms));
            active.fetch_sub(1, Ordering::SeqCst);

            if project == active_cwd.as_path() || project == other_checkout.as_path() {
                Some(vec!["Acme/App".into()])
            } else {
                Some(vec![format!(
                    "Acme/{}",
                    project.file_name().unwrap().to_string_lossy()
                )])
            }
        });

        let observed_peak = peak.load(Ordering::SeqCst);
        assert!(
            observed_peak >= 2,
            "expected concurrent repo_checkouts, peak was {observed_peak}"
        );
        assert!(
            observed_peak <= MAX_CONCURRENT_REQUESTS,
            "peak concurrency {observed_peak} exceeded cap {MAX_CONCURRENT_REQUESTS}"
        );
        // Single remote lookup per project.
        let calls = calls.into_inner().unwrap();
        assert_eq!(calls.len(), projects.len());
        for project in &projects {
            assert_eq!(calls.get(project), Some(&1));
        }
        // Active cwd must win deduplication over other_checkout despite being slower.
        assert_eq!(checkouts.len(), 5);
        assert_eq!(checkouts[0], (&active_cwd, "Acme/App".to_string()));
    }

    #[test]
    fn list_providers_runs_concurrently_isolates_errors_and_matches_sequential() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        let make_outcome = |provider: &'static str, delay_ms: u64| -> ProviderOutcome {
            if delay_ms > 0 {
                std::thread::sleep(Duration::from_millis(delay_ms));
            }
            let mut outcome = ProviderOutcome::new(provider);
            outcome.connection = Some(Status {
                connected: true,
                ..Default::default()
            });
            match provider {
                "github" => {
                    let mut gh_item = item(10, "github");
                    gh_item.title = "B".into();
                    gh_item.updated_at = "2026-10-21T12:00:00Z".into();
                    outcome.items.push(gh_item);
                }
                "linear" => {
                    outcome.linear_teams = Some(vec![OptionRow {
                        id: "team-1".into(),
                        name: "Core".into(),
                        key: "COR".into(),
                    }]);
                    let mut lin_item = item(20, "linear");
                    lin_item.title = "A".into();
                    lin_item.updated_at = "2026-10-21T12:00:00Z".into();
                    outcome.items.push(lin_item);
                }
                "jira" => {
                    outcome.error = Some("Jira timed out".into());
                }
                "gitlab" => {
                    let mut gl_item = item(30, "gitlab");
                    gl_item.title = "Older".into();
                    gl_item.updated_at = "2026-10-21T09:00:00Z".into();
                    outcome.items.push(gl_item);
                }
                "azuredevops" => {
                    let mut ado_item = item(40, "azuredevops");
                    ado_item.title = "Newest".into();
                    ado_item.updated_at = "2026-10-21T15:00:00Z".into();
                    outcome.items.push(ado_item);
                }
                _ => {}
            }
            outcome
        };

        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let snapshot = list_providers_with(|provider| {
            let now = active.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(now, Ordering::SeqCst);
            let out = make_outcome(provider, 35);
            active.fetch_sub(1, Ordering::SeqCst);
            out
        });

        let observed_peak = peak.load(Ordering::SeqCst);
        assert!(
            observed_peak >= 2,
            "expected concurrent provider execution, peak was {observed_peak}"
        );
        assert_eq!(snapshot.connections.len(), PROVIDERS.len());
        assert_eq!(
            snapshot.errors.get("jira").map(String::as_str),
            Some("Jira timed out")
        );
        assert_eq!(snapshot.errors.len(), 1);
        assert_eq!(snapshot.linear_teams.len(), 1);
        // Sorted by updated_ms DESC, then title ASC.
        assert_eq!(
            snapshot
                .items
                .iter()
                .map(|i| (i.provider.as_str(), i.title.as_str()))
                .collect::<Vec<_>>(),
            vec![
                ("azuredevops", "Newest"),
                ("linear", "A"),
                ("github", "B"),
                ("gitlab", "Older"),
            ]
        );
    }

    #[test]
    fn multi_provider_multi_repo_refresh_benchmark_beats_sequential_baseline() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::{Duration, Instant};

        let projects: Vec<PathBuf> = (0..4)
            .map(|i| PathBuf::from(format!("/work/repo-{i}")))
            .collect();
        let cwd = projects[0].clone();
        let step_delay = Duration::from_millis(20);

        // Sequential baseline: 5 providers in sequence, each scanning 4 projects
        // and fetching 2 kinds per repo sequentially (plus redundant remote lookup
        // per kind for GitLab/ADO as before).
        let seq_start = Instant::now();
        let mut seq_items = Vec::new();
        for provider in PROVIDERS {
            if is_tracker(provider) {
                std::thread::sleep(step_delay);
                std::thread::sleep(step_delay);
                seq_items.push(item(1, provider));
            } else {
                let mut repos = Vec::new();
                for project in &projects {
                    std::thread::sleep(step_delay);
                    repos.push((
                        project,
                        format!("org/{}", project.file_name().unwrap().to_string_lossy()),
                    ));
                }
                for (idx, (_project, _repo)) in repos.iter().enumerate() {
                    for kind in ["issue", "pr"] {
                        if provider == "gitlab" || provider == "azuredevops" {
                            // Previous redundant git config lookup per kind.
                            std::thread::sleep(step_delay);
                        }
                        std::thread::sleep(step_delay);
                        let mut row = item((idx as i64) + 1, provider);
                        row.kind = kind.into();
                        seq_items.push(row);
                    }
                }
            }
        }
        let seq_elapsed = seq_start.elapsed();

        // Concurrent implementation: all 5 providers in parallel, bounded concurrent
        // repo_checkouts (single-pass remote lookup), and bounded concurrent (repo, kind).
        let remote_lookups = AtomicUsize::new(0);
        let par_start = Instant::now();
        let par_snapshot = list_providers_with(|provider| {
            let mut outcome = ProviderOutcome::new(provider);
            outcome.connection = Some(Status {
                connected: true,
                ..Default::default()
            });
            if is_tracker(provider) {
                std::thread::scope(|scope| {
                    let meta = scope.spawn(|| std::thread::sleep(step_delay));
                    let issues = scope.spawn(|| {
                        std::thread::sleep(step_delay);
                        vec![item(1, provider)]
                    });
                    meta.join().unwrap();
                    outcome.items = issues.join().unwrap();
                });
                return outcome;
            }
            let checkouts = repo_checkouts(&projects, &cwd, |project| {
                remote_lookups.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(step_delay);
                Some(vec![format!(
                    "org/{}",
                    project.file_name().unwrap().to_string_lossy()
                )])
            });
            let mut tasks = Vec::with_capacity(checkouts.len() * 2);
            for (idx, (project, repo)) in checkouts.iter().enumerate() {
                for kind in ["issue", "pr"] {
                    tasks.push((idx, *project, repo.clone(), kind));
                }
            }
            let fetched = try_map_bounded(tasks, MAX_CONCURRENT_REQUESTS, |(idx, _, _, kind)| {
                std::thread::sleep(step_delay);
                let mut row = item((idx as i64) + 1, provider);
                row.kind = kind.into();
                Ok::<Item, String>(row)
            })
            .unwrap();
            outcome.items = fetched;
            outcome
        });
        let par_elapsed = par_start.elapsed();

        // Single-pass remote lookup: 3 repo-based providers * 4 projects = 12 (not 12 + 2*4*2 = 28).
        assert_eq!(remote_lookups.load(Ordering::SeqCst), 3 * projects.len());
        assert_eq!(par_snapshot.items.len(), seq_items.len());
        assert!(
            par_elapsed * 3 < seq_elapsed,
            "expected concurrent refresh ({par_elapsed:?}) to be at least 3x faster than sequential baseline ({seq_elapsed:?})"
        );
    }

    #[test]
    fn suggested_branch_name_prefers_linear_branch_name_and_slugifies_fallback() {
        let mut linear = item(123, "linear");
        linear.team_id = "team-1".into();
        linear.identifier = "ENG-123".into();
        linear.title = "Fix OAuth Refresh".into();
        linear.branch_name = Some("alice/eng-123-fix-oauth-refresh".into());
        assert_eq!(
            linear.suggested_branch_name(),
            "alice/eng-123-fix-oauth-refresh"
        );
        assert_eq!(
            linear.auto_in_progress_key().as_deref(),
            Some("linear:team-1")
        );

        linear.branch_name = None;
        assert_eq!(linear.suggested_branch_name(), "eng-123-fix-oauth-refresh");

        let mut jira = item(45, "jira");
        jira.identifier = "PROJ-45".into();
        jira.repo = "PROJ".into();
        jira.title = "Add Dark Mode / Toggle!".into();
        assert_eq!(jira.suggested_branch_name(), "proj-45-add-dark-mode-toggle");
        assert_eq!(jira.auto_in_progress_key().as_deref(), Some("jira:PROJ"));

        let mut gh = item(77, "github");
        gh.identifier = "#77".into();
        gh.title = "Fix crash on startup".into();
        assert_eq!(gh.suggested_branch_name(), "77-fix-crash-on-startup");
        assert_eq!(gh.auto_in_progress_key(), None);
        let work = gh.work_item();
        assert_eq!(work.provider.as_deref(), Some("github"));
        assert_eq!(work.identifier.as_deref(), Some("#77"));
    }
}
