//! Native adapter of the original Tauri Inbox provider. Network parsing and secret-file formats remain identical.
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::http::{Body, Client};

const DEFAULT_LIMIT: u32 = 40;
static HTTP: Client = Client::new(0);
const MAX_DIFF_BYTES: usize = 2 * 1024 * 1024;
/// Per-file content cap for hunk generation; larger files stay listed.
const MAX_DIFF_FILE_BYTES: usize = 512 * 1024;
/// Hunks render for the first N files; the rest stay listed without hunks.
const MAX_DIFF_HUNK_FILES: usize = 40;
/// Maximum retries on HTTP 429 Too Many Requests for idempotent GET requests.
const MAX_RATE_LIMIT_RETRIES: usize = 3;
/// Total sleep budget across 429 retries for a single GET request.
const RATE_LIMIT_RETRY_BUDGET: Duration = Duration::from_secs(10);
/// Base backoff when a 429 response omits or sends an unparseable Retry-After header.
const RATE_LIMIT_FALLBACK_BASE_MS: u64 = 250;
const USER_AGENT: &str = "Natsu";
const API_VERSION: &str = "7.1";
const CONNECTION_DATA_API_VERSION: &str = "7.1-preview.1";
const WIT_COMMENTS_API_VERSION: &str = "7.1-preview.4";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AzureDevOpsStatus {
    pub connected: bool,
    pub url: String,
    pub organization: String,
}

#[derive(Serialize, Deserialize, Clone)]
struct AzureDevOpsConfig {
    url: String,
    token: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AzureDevOpsLabel {
    pub name: String,
    pub color: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AzureDevOpsAssignee {
    pub login: String,
    pub avatar_url: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AzureDevOpsWorkItem {
    pub kind: String,
    pub number: i64,
    pub title: String,
    pub url: String,
    pub state: String,
    pub updated_at: String,
    pub labels: Vec<AzureDevOpsLabel>,
    pub assignees: Vec<AzureDevOpsAssignee>,
    pub draft: bool,
    pub repo: String,
    pub attention_reason: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AzureDevOpsWorkItemDetails {
    pub body: String,
    pub author: String,
    pub author_avatar_url: String,
    pub base_ref_name: String,
    pub head_ref_name: String,
    pub review_decision: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AzureDevOpsWorkItemComment {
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
    pub replies: Vec<AzureDevOpsWorkItemComment>,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AzureDevOpsWorkItemThread {
    pub comments: Vec<AzureDevOpsWorkItemComment>,
    pub truncated: bool,
    pub review_decision: String,
    pub base_ref_name: String,
    pub head_ref_name: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AzureDevOpsMrFile {
    pub path: String,
    pub additions: i64,
    pub deletions: i64,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AzureDevOpsMrDiff {
    pub additions: i64,
    pub deletions: i64,
    pub files: Vec<AzureDevOpsMrFile>,
    pub patch: String,
    pub truncated: bool,
}

pub fn azure_devops_status(app: PathBuf) -> Result<AzureDevOpsStatus, String> {
    let config = read_config(&app)?;
    Ok(AzureDevOpsStatus {
        connected: config.is_some(),
        url: config
            .as_ref()
            .map(|config| config.url.clone())
            .unwrap_or_default(),
        organization: config
            .as_ref()
            .map(|config| organization_from_url(&config.url))
            .unwrap_or_default(),
    })
}

pub fn azure_devops_set_config(
    app: PathBuf,
    url: String,
    token: String,
) -> Result<AzureDevOpsStatus, String> {
    let url = normalize_azure_devops_url(&url)?;
    let token = token.trim().to_string();
    if token.is_empty() {
        delete_config(&app)?;
        let organization = organization_from_url(&url);
        return Ok(AzureDevOpsStatus {
            connected: false,
            url,
            organization,
        });
    }
    let config = AzureDevOpsConfig { url, token };
    // Validates the PAT and fails fast on 401/203 (non-visualstudio passthrough).
    let user_id = azure_current_user_id(&config)?;
    if user_id.trim().is_empty() {
        return Err("Azure DevOps did not return the current user".into());
    }
    write_config(&app, &config)?;
    Ok(AzureDevOpsStatus {
        connected: true,
        organization: organization_from_url(&config.url),
        url: config.url,
    })
}

pub fn azure_devops_repo(app: PathBuf, cwd: String) -> Result<String, String> {
    let config = require_config(&app)?;
    azure_devops_repo_for(&expand_home(&cwd), &config.url)
}

pub fn azure_devops_list_work_items(
    app: PathBuf,
    cwd: String,
    kind: String,
    assigned_to_me: bool,
    state: String,
    limit: Option<u32>,
) -> Result<Vec<AzureDevOpsWorkItem>, String> {
    let config = require_config(&app)?;
    let repo = azure_devops_repo_for(&expand_home(&cwd), &config.url)?;
    azure_devops_list_work_items_for(
        &config,
        &repo,
        &kind,
        assigned_to_me,
        &state,
        limit.unwrap_or(DEFAULT_LIMIT),
    )
}

pub fn azure_devops_list_work_items_for_repo(
    app: PathBuf,
    repo: String,
    kind: String,
    assigned_to_me: bool,
    state: String,
    limit: Option<u32>,
) -> Result<Vec<AzureDevOpsWorkItem>, String> {
    let config = require_config(&app)?;
    let repo = validate_repo(&repo)?;
    azure_devops_list_work_items_for(
        &config,
        &repo,
        &kind,
        assigned_to_me,
        &state,
        limit.unwrap_or(DEFAULT_LIMIT),
    )
}

/// The "all" view asks for each status on its own. Abandoned PRs surface there
/// too, like closed GitHub PRs.
pub(super) const ALL_PR_STATUSES: [&str; 3] = ["active", "completed", "abandoned"];

/// One status of a repository's pull requests, for a caller that runs several
/// repositories side by side and merges the statuses itself.
pub(super) fn azure_devops_list_prs_with_status(
    app: PathBuf,
    repo: String,
    status: &str,
    limit: u32,
) -> Result<Vec<AzureDevOpsWorkItem>, String> {
    let config = require_config(&app)?;
    let repo = validate_repo(&repo)?;
    let (project, repo_name) = split_repo(&repo)?;
    let repo = format!("{project}/{repo_name}");
    azure_fetch_prs(&config, &project, &repo_name, &repo, status, limit, None)
}

pub fn azure_devops_list_todos(
    app: PathBuf,
    kind: String,
    limit: Option<u32>,
) -> Result<Vec<AzureDevOpsWorkItem>, String> {
    let config = require_config(&app)?;
    azure_devops_list_todos_for(&config, &kind, limit.unwrap_or(DEFAULT_LIMIT))
}

pub fn azure_devops_work_item_details(
    app: PathBuf,
    repo: String,
    kind: String,
    number: i64,
) -> Result<AzureDevOpsWorkItemDetails, String> {
    let config = require_config(&app)?;
    // Boards work items carry only the project name in `repo`, so per-kind
    // validation happens inside the helper instead of here.
    azure_devops_work_item_details_for(&config, &repo, &kind, number)
}

pub fn azure_devops_work_item_thread(
    app: PathBuf,
    repo: String,
    kind: String,
    number: i64,
) -> Result<AzureDevOpsWorkItemThread, String> {
    let config = require_config(&app)?;
    azure_devops_work_item_thread_for(&config, &repo, &kind, number)
}

pub fn azure_devops_work_item_comment(
    app: PathBuf,
    repo: String,
    kind: String,
    number: i64,
    body: String,
) -> Result<String, String> {
    let config = require_config(&app)?;
    azure_devops_work_item_comment_for(&config, &repo, &kind, number, &body)
}

pub fn azure_devops_mr_diff(
    app: PathBuf,
    repo: String,
    number: i64,
) -> Result<AzureDevOpsMrDiff, String> {
    let config = require_config(&app)?;
    let repo = validate_repo(&repo)?;
    azure_devops_mr_diff_for(&config, &repo, number)
}

fn azure_devops_list_work_items_for(
    config: &AzureDevOpsConfig,
    repo: &str,
    kind: &str,
    assigned_to_me: bool,
    state: &str,
    limit: u32,
) -> Result<Vec<AzureDevOpsWorkItem>, String> {
    validate_kind(kind)?;
    let (project, repo_name) = split_repo(repo)?;
    let limit = limit.clamp(1, 100);
    if kind == "pr" {
        let me = if assigned_to_me {
            Some(azure_current_user_id(config)?)
        } else {
            None
        };
        return azure_list_prs_for(config, &project, &repo_name, me.as_deref(), state, limit);
    }
    azure_list_wit_for(config, Some(&project), assigned_to_me, state, limit)
}

fn azure_devops_list_todos_for(
    config: &AzureDevOpsConfig,
    kind: &str,
    limit: u32,
) -> Result<Vec<AzureDevOpsWorkItem>, String> {
    validate_kind(kind)?;
    let limit = limit.clamp(1, 100);
    if kind == "pr" {
        return azure_list_pr_reviews_for(config, limit);
    }
    let mut items = azure_list_wit_for(config, None, true, "open", limit)?;
    for item in &mut items {
        if item.attention_reason.is_empty() {
            item.attention_reason = "assigned".into();
        }
    }
    Ok(items)
}

fn azure_devops_work_item_details_for(
    config: &AzureDevOpsConfig,
    repo: &str,
    kind: &str,
    number: i64,
) -> Result<AzureDevOpsWorkItemDetails, String> {
    validate_item(kind, number)?;
    if kind == "pr" {
        let (project, repo_name) = split_repo(repo)?;
        let path = format!(
            "/{}/_apis/git/repositories/{}/pullrequests/{}?api-version={}",
            encode_segment(&project),
            encode_segment(&repo_name),
            number,
            API_VERSION
        );
        let response = azure_get(config, &path)?;
        return parse_pr_details(&response.value);
    }
    let path = format!(
        "/_apis/wit/workitems/{}?$expand=relations&api-version={}",
        number, API_VERSION
    );
    let response = azure_get(config, &path)?;
    parse_wit_details(&response.value)
}

fn azure_devops_work_item_thread_for(
    config: &AzureDevOpsConfig,
    repo: &str,
    kind: &str,
    number: i64,
) -> Result<AzureDevOpsWorkItemThread, String> {
    validate_item(kind, number)?;
    if kind == "pr" {
        let (project, repo_name) = split_repo(repo)?;
        let path = format!(
            "/{}/_apis/git/repositories/{}/pullrequests/{}/threads?api-version={}",
            encode_segment(&project),
            encode_segment(&repo_name),
            number,
            API_VERSION
        );
        let response = azure_get(config, &path)?;
        let pr_url = pr_web_url(config, &project, &repo_name, number);
        return parse_pr_thread(&response.value, &pr_url, response.truncated);
    }
    let project = wit_project(repo)?;
    let path = format!(
        "/{}/_apis/wit/workitems/{}/comments?api-version={}",
        encode_segment(&project),
        number,
        WIT_COMMENTS_API_VERSION
    );
    let response = azure_get(config, &path)?;
    parse_wit_thread(&response.value, response.truncated)
}

fn azure_devops_work_item_comment_for(
    config: &AzureDevOpsConfig,
    repo: &str,
    kind: &str,
    number: i64,
    body: &str,
) -> Result<String, String> {
    validate_item(kind, number)?;
    let body = body.trim();
    if body.is_empty() {
        return Err("Comment cannot be empty".into());
    }
    if kind == "pr" {
        let (project, repo_name) = split_repo(repo)?;
        let path = format!(
            "/{}/_apis/git/repositories/{}/pullrequests/{}/threads?api-version={}",
            encode_segment(&project),
            encode_segment(&repo_name),
            number,
            API_VERSION
        );
        let payload = json!({
            "comments": [{ "parentCommentId": 0, "content": body, "commentType": 1 }],
            "status": 1,
        });
        azure_post_json(config, &path, payload)?;
        return Ok(pr_web_url(config, &project, &repo_name, number));
    }
    let project = wit_project(repo)?;
    let path = format!(
        "/{}/_apis/wit/workitems/{}/comments?api-version={}",
        encode_segment(&project),
        number,
        WIT_COMMENTS_API_VERSION
    );
    let response = azure_post_json(config, &path, json!({ "text": body }))?;
    Ok(string_field(&response.value, "url").unwrap_or_default())
}

fn azure_devops_mr_diff_for(
    config: &AzureDevOpsConfig,
    repo: &str,
    number: i64,
) -> Result<AzureDevOpsMrDiff, String> {
    validate_item("pr", number)?;
    let (project, repo_name) = split_repo(repo)?;
    let iterations_path = format!(
        "/{}/_apis/git/repositories/{}/pullrequests/{}/iterations?api-version={}",
        encode_segment(&project),
        encode_segment(&repo_name),
        number,
        API_VERSION
    );
    let iterations = azure_get(config, &iterations_path)?;
    let Some((iteration_id, source_sha, base_sha)) = latest_iteration_commits(&iterations.value)
    else {
        return Ok(AzureDevOpsMrDiff {
            additions: 0,
            deletions: 0,
            files: Vec::new(),
            patch: String::new(),
            truncated: false,
        });
    };
    let changes_path = format!(
        "/{}/_apis/git/repositories/{}/pullrequests/{}/iterations/{}/changes?$top=100&api-version={}",
        encode_segment(&project),
        encode_segment(&repo_name),
        number,
        iteration_id,
        API_VERSION
    );
    let response = azure_get(config, &changes_path)?;
    let changes = parse_iteration_change_list(&response.value);
    let mut files: Vec<AzureDevOpsMrFile> = changes
        .iter()
        .map(|change| AzureDevOpsMrFile {
            path: change.path.clone(),
            additions: 0,
            deletions: 0,
        })
        .collect();
    let mut patch = String::new();
    let mut additions = 0_i64;
    let mut deletions = 0_i64;
    let mut truncated = response.truncated;
    let mut hunked = 0_usize;
    let mut cursor = 0_usize;
    let rate_limited = AtomicBool::new(false);
    while cursor < changes.len() {
        if hunked >= MAX_DIFF_HUNK_FILES {
            truncated = true;
            break;
        }
        let remaining_hunk_slots = MAX_DIFF_HUNK_FILES - hunked;
        let wave_len = remaining_hunk_slots
            .min(super::MAX_CONCURRENT_REQUESTS)
            .min(changes.len() - cursor);
        let wave = &changes[cursor..cursor + wave_len];
        let fetched = fetch_iteration_wave(
            config,
            &project,
            &repo_name,
            wave,
            &source_sha,
            &base_sha,
            &rate_limited,
        );
        let diffs = super::map_bounded(
            wave.iter().zip(fetched).collect(),
            super::MAX_CONCURRENT_REQUESTS,
            |(change, sides)| diff_fetched_file(change, sides),
        );
        for (offset, file_diff) in diffs.into_iter().enumerate() {
            let index = cursor + offset;
            match file_diff {
                Ok(FileDiff::Ready {
                    additions: file_adds,
                    deletions: file_dels,
                    block,
                }) => {
                    hunked += 1;
                    additions += file_adds;
                    deletions += file_dels;
                    if let Some(file) = files.get_mut(index) {
                        file.additions = file_adds;
                        file.deletions = file_dels;
                    }
                    if patch.len() + block.len() > MAX_DIFF_BYTES {
                        // Later files keep their counts, and smaller ones
                        // may still fit.
                        truncated = true;
                        continue;
                    }
                    patch.push_str(&block);
                }
                Ok(FileDiff::Unchanged) => {
                    hunked += 1;
                }
                Ok(FileDiff::Skipped { too_large }) => {
                    truncated = truncated || too_large;
                }
                Err(_) => {
                    // A single unreadable file must not fail the whole diff; the
                    // file stays listed without hunks.
                }
            }
        }
        cursor += wave_len;
        // Every further file would wait out its own retries and add to the
        // load the server just refused.
        if rate_limited.load(AtomicOrdering::Relaxed) {
            truncated = true;
            break;
        }
    }
    Ok(AzureDevOpsMrDiff {
        additions,
        deletions,
        files,
        patch,
        truncated,
    })
}

// ---- Pull requests ----

fn azure_list_prs_for(
    config: &AzureDevOpsConfig,
    project: &str,
    repo_name: &str,
    assigned_user_id: Option<&str>,
    state: &str,
    limit: u32,
) -> Result<Vec<AzureDevOpsWorkItem>, String> {
    let repo = format!("{project}/{repo_name}");
    let reviewer = assigned_user_id.map(str::trim).filter(|id| !id.is_empty());
    if state.trim().eq_ignore_ascii_case("all") {
        return azure_list_prs_all_with(limit, |status, fetch_limit| {
            azure_fetch_prs(
                config,
                project,
                repo_name,
                &repo,
                status,
                fetch_limit,
                reviewer,
            )
        });
    }
    azure_fetch_prs(config, project, repo_name, &repo, "active", limit, reviewer)
}

fn azure_list_prs_all_with(
    limit: u32,
    fetch: impl Fn(&str, u32) -> Result<Vec<AzureDevOpsWorkItem>, String> + Sync,
) -> Result<Vec<AzureDevOpsWorkItem>, String> {
    let fetch_limit = limit * 2;
    let batches = super::try_map_bounded(
        ALL_PR_STATUSES.to_vec(),
        super::MAX_CONCURRENT_REQUESTS,
        |status| fetch(status, fetch_limit),
    )?;
    let mut items = Vec::new();
    for mut batch in batches {
        items.append(&mut batch);
    }
    items.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    items.truncate(limit as usize);
    Ok(items)
}

fn azure_fetch_prs(
    config: &AzureDevOpsConfig,
    project: &str,
    repo_name: &str,
    repo: &str,
    status: &str,
    limit: u32,
    reviewer_id: Option<&str>,
) -> Result<Vec<AzureDevOpsWorkItem>, String> {
    let reviewer = reviewer_id
        .map(|id| format!("&searchCriteria.reviewerId={}", encode_segment(id)))
        .unwrap_or_default();
    let path = format!(
        "/{}/_apis/git/repositories/{}/pullrequests?searchCriteria.status={}{}&$top={}&api-version={}",
        encode_segment(project),
        encode_segment(repo_name),
        status,
        reviewer,
        limit.clamp(1, 100),
        API_VERSION
    );
    let response = azure_get(config, &path)?;
    parse_pr_list(&response.value, repo, &config.url)
}

fn azure_list_pr_reviews_for(
    config: &AzureDevOpsConfig,
    limit: u32,
) -> Result<Vec<AzureDevOpsWorkItem>, String> {
    let user_id = azure_current_user_id(config)?;
    let path = format!(
        "/_apis/git/pullrequests?searchCriteria.status=active&searchCriteria.reviewerId={}&$top={}&api-version={}",
        encode_segment(&user_id),
        limit.clamp(1, 100),
        API_VERSION
    );
    let response = azure_get(config, &path)?;
    let rows = response
        .value
        .get("value")
        .and_then(Value::as_array)
        .ok_or_else(|| "Azure DevOps did not return pull requests".to_string())?;
    let mut items = Vec::new();
    for row in rows {
        let (project, repo_name) = pr_repo_parts(row);
        let repo = match (project, repo_name) {
            (Some(project), Some(repo_name)) => format!("{project}/{repo_name}"),
            _ => continue,
        };
        if let Some(mut item) = parse_pr(row, &repo, &config.url) {
            if item.attention_reason.is_empty() {
                item.attention_reason = "review_requested".into();
            }
            items.push(item);
        }
    }
    Ok(items)
}

// ---- Work items (Boards) ----

fn azure_list_wit_for(
    config: &AzureDevOpsConfig,
    project: Option<&str>,
    assigned_to_me: bool,
    state: &str,
    limit: u32,
) -> Result<Vec<AzureDevOpsWorkItem>, String> {
    let limit = limit.clamp(1, 100);
    let wiql = wit_wiql(project, assigned_to_me, state);
    let ids = azure_query_wit_ids(config, &wiql, limit)?;
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    azure_fetch_wit_batch(config, &ids)
}

fn wit_wiql(project: Option<&str>, assigned_to_me: bool, state: &str) -> String {
    let mut query = String::from("SELECT [System.Id] FROM WorkItems WHERE ");
    let mut clauses: Vec<String> = Vec::new();
    if let Some(project) = project.map(str::trim).filter(|p| !p.is_empty()) {
        clauses.push(format!(
            "[System.TeamProject] = '{}'",
            project.replace('\'', "''")
        ));
    }
    if assigned_to_me {
        clauses.push("[System.AssignedTo] = @me".into());
    }
    if !state.trim().eq_ignore_ascii_case("all") {
        clauses.push("[System.State] NOT IN ('Closed', 'Done', 'Removed')".into());
    }
    if clauses.is_empty() {
        clauses.push("[System.Id] > 0".into());
    }
    query.push_str(&clauses.join(" AND "));
    query.push_str(" ORDER BY [System.ChangedDate] DESC");
    query
}

fn azure_query_wit_ids(
    config: &AzureDevOpsConfig,
    wiql: &str,
    limit: u32,
) -> Result<Vec<i64>, String> {
    let path = format!("/_apis/wit/wiql?$top={limit}&api-version={API_VERSION}");
    let response = azure_post_query(config, &path, json!({ "query": wiql }))?;
    let relations = response
        .value
        .get("workItems")
        .and_then(Value::as_array)
        .ok_or_else(|| "Azure DevOps did not return work items".to_string())?;
    Ok(relations
        .iter()
        .filter_map(|row| row.get("id").and_then(Value::as_i64))
        .filter(|id| *id > 0)
        .take(limit as usize)
        .collect())
}

fn azure_fetch_wit_batch(
    config: &AzureDevOpsConfig,
    ids: &[i64],
) -> Result<Vec<AzureDevOpsWorkItem>, String> {
    let joined = ids
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let fields = [
        "System.Id",
        "System.Title",
        "System.State",
        "System.ChangedDate",
        "System.CreatedDate",
        "System.AssignedTo",
        "System.Tags",
        "System.TeamProject",
    ]
    .join(",");
    let path = format!(
        "/_apis/wit/workitems?ids={joined}&fields={fields}&$expand=relations&api-version={API_VERSION}"
    );
    let response = azure_get(config, &path)?;
    let rows = response
        .value
        .get("value")
        .and_then(Value::as_array)
        .ok_or_else(|| "Azure DevOps did not return work items".to_string())?;
    let mut items: Vec<AzureDevOpsWorkItem> = rows.iter().filter_map(parse_wit).collect();
    items.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    Ok(items)
}

// ---- Parsing ----

fn parse_pr_list(
    value: &Value,
    repo: &str,
    base_url: &str,
) -> Result<Vec<AzureDevOpsWorkItem>, String> {
    let rows = value
        .get("value")
        .and_then(Value::as_array)
        .ok_or_else(|| "Azure DevOps did not return pull requests".to_string())?;
    Ok(rows
        .iter()
        .filter_map(|row| parse_pr(row, repo, base_url))
        .collect())
}

fn parse_pr(row: &Value, repo: &str, base_url: &str) -> Option<AzureDevOpsWorkItem> {
    let number = row.get("pullRequestId").and_then(Value::as_i64)?;
    if number <= 0 {
        return None;
    }
    let status = string_field(row, "status").unwrap_or_default();
    Some(AzureDevOpsWorkItem {
        kind: "pr".into(),
        number,
        title: string_field(row, "title").unwrap_or_default(),
        // List responses often omit `_links.web` and even `remoteUrl`, so the
        // last resort builds the standard web URL from request-side data.
        url: pr_link(row)
            .or_else(|| pr_url_from_repository(row, number))
            .or_else(|| pr_url_from_parts(repo, base_url, number))
            .unwrap_or_default(),
        state: normalize_pr_state(&status),
        updated_at: string_field(row, "closedDate")
            .or_else(|| string_field(row, "creationDate"))
            .unwrap_or_default(),
        labels: parse_pr_labels(row),
        assignees: parse_pr_assignees(row),
        draft: row.get("isDraft").and_then(Value::as_bool).unwrap_or(false),
        repo: repo.into(),
        attention_reason: String::new(),
    })
}

fn parse_pr_details(value: &Value) -> Result<AzureDevOpsWorkItemDetails, String> {
    if !value.is_object() {
        return Err("Azure DevOps did not return that pull request".into());
    }
    let creator = value.get("createdBy");
    Ok(AzureDevOpsWorkItemDetails {
        body: string_field(value, "description").unwrap_or_default(),
        author: creator
            .and_then(|user| string_field(user, "displayName"))
            .unwrap_or_default(),
        author_avatar_url: creator
            .and_then(|user| string_field(user, "imageUrl"))
            .or_else(|| {
                creator.and_then(|user| {
                    user.get("_links")
                        .and_then(|links| links.get("avatar"))
                        .and_then(|avatar| string_field(avatar, "href"))
                })
            })
            .unwrap_or_default(),
        base_ref_name: short_ref(&string_field(value, "targetRefName").unwrap_or_default()),
        head_ref_name: short_ref(&string_field(value, "sourceRefName").unwrap_or_default()),
        review_decision: String::new(),
    })
}

fn parse_pr_thread(
    value: &Value,
    pr_url: &str,
    truncated: bool,
) -> Result<AzureDevOpsWorkItemThread, String> {
    let rows = value
        .get("value")
        .and_then(Value::as_array)
        .ok_or_else(|| "Azure DevOps did not return comments".to_string())?;
    let mut comments: Vec<AzureDevOpsWorkItemComment> = Vec::new();
    for thread in rows {
        let thread_id = thread
            .get("id")
            .and_then(Value::as_i64)
            .map(|id| id.to_string())
            .unwrap_or_default();
        let status = string_field(thread, "status").unwrap_or_default();
        let resolved = matches!(
            status.to_ascii_lowercase().as_str(),
            "fixed" | "closed" | "resolved"
        );
        let Some(thread_comments) = thread.get("comments").and_then(Value::as_array) else {
            continue;
        };
        for comment in thread_comments {
            if comment
                .get("isDeleted")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                continue;
            }
            let body = string_field(comment, "content").unwrap_or_default();
            if body.is_empty() {
                continue;
            }
            let author = comment.get("author");
            let comment_id = comment
                .get("id")
                .and_then(Value::as_i64)
                .map(|id| id.to_string())
                .unwrap_or_default();
            comments.push(AzureDevOpsWorkItemComment {
                id: if thread_id.is_empty() {
                    comment_id.clone()
                } else {
                    format!("{thread_id}-{comment_id}")
                },
                kind: "comment".into(),
                author: author
                    .and_then(|user| string_field(user, "displayName"))
                    .unwrap_or_default(),
                author_avatar_url: author
                    .and_then(|user| string_field(user, "imageUrl"))
                    .unwrap_or_default(),
                body,
                created_at: string_field(comment, "publishedDate")
                    .or_else(|| string_field(comment, "lastUpdatedDate"))
                    .unwrap_or_default(),
                url: pr_url.into(),
                state: String::new(),
                path: String::new(),
                line: None,
                resolved,
                thread_id: thread_id.clone(),
                replies: Vec::new(),
            });
        }
    }
    comments.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    Ok(AzureDevOpsWorkItemThread {
        comments,
        truncated,
        review_decision: String::new(),
        base_ref_name: String::new(),
        head_ref_name: String::new(),
    })
}

fn parse_wit(row: &Value) -> Option<AzureDevOpsWorkItem> {
    let number = row.get("id").and_then(Value::as_i64)?;
    if number <= 0 {
        return None;
    }
    let fields = row.get("fields")?;
    let project = string_field(fields, "System.TeamProject").unwrap_or_default();
    Some(AzureDevOpsWorkItem {
        kind: "issue".into(),
        number,
        title: string_field(fields, "System.Title").unwrap_or_default(),
        url: row
            .get("_links")
            .and_then(|links| links.get("html"))
            .and_then(|html| string_field(html, "href"))
            .unwrap_or_default(),
        state: normalize_wit_state(&string_field(fields, "System.State").unwrap_or_default()),
        updated_at: string_field(fields, "System.ChangedDate")
            .or_else(|| string_field(fields, "System.CreatedDate"))
            .unwrap_or_default(),
        labels: parse_wit_labels(fields),
        assignees: parse_wit_assignees(fields),
        draft: false,
        repo: project,
        attention_reason: String::new(),
    })
}

fn parse_wit_details(value: &Value) -> Result<AzureDevOpsWorkItemDetails, String> {
    if !value.is_object() {
        return Err("Azure DevOps did not return that work item".into());
    }
    let fields = value
        .get("fields")
        .ok_or_else(|| "Azure DevOps did not return that work item".to_string())?;
    let creator = fields.get("System.CreatedBy");
    Ok(AzureDevOpsWorkItemDetails {
        body: string_field(fields, "System.Description").unwrap_or_default(),
        author: creator
            .and_then(|user| string_field(user, "displayName"))
            .unwrap_or_default(),
        author_avatar_url: creator
            .and_then(|user| string_field(user, "imageUrl"))
            .unwrap_or_default(),
        base_ref_name: String::new(),
        head_ref_name: String::new(),
        review_decision: String::new(),
    })
}

fn parse_wit_thread(value: &Value, truncated: bool) -> Result<AzureDevOpsWorkItemThread, String> {
    let rows = value
        .get("comments")
        .and_then(Value::as_array)
        .ok_or_else(|| "Azure DevOps did not return comments".to_string())?;
    let mut comments: Vec<AzureDevOpsWorkItemComment> = rows
        .iter()
        .filter_map(|row| {
            let id = row
                .get("commentId")
                .or_else(|| row.get("id"))
                .and_then(Value::as_i64)?;
            let body = string_field(row, "text").unwrap_or_default();
            if body.is_empty() {
                return None;
            }
            let author = row.get("createdBy");
            Some(AzureDevOpsWorkItemComment {
                id: id.to_string(),
                kind: "comment".into(),
                author: author
                    .and_then(|user| string_field(user, "displayName"))
                    .unwrap_or_default(),
                author_avatar_url: author
                    .and_then(|user| string_field(user, "imageUrl"))
                    .unwrap_or_default(),
                body,
                created_at: string_field(row, "createdDate").unwrap_or_default(),
                url: string_field(row, "url").unwrap_or_default(),
                state: String::new(),
                path: String::new(),
                line: None,
                resolved: false,
                thread_id: String::new(),
                replies: Vec::new(),
            })
        })
        .collect();
    comments.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    let total = value
        .get("totalCount")
        .and_then(Value::as_i64)
        .unwrap_or(comments.len() as i64);
    Ok(AzureDevOpsWorkItemThread {
        truncated: truncated || total > comments.len() as i64,
        comments,
        review_decision: String::new(),
        base_ref_name: String::new(),
        head_ref_name: String::new(),
    })
}

struct IterationChange {
    path: String,
    change_type: String,
}

fn parse_iteration_change_list(value: &Value) -> Vec<IterationChange> {
    let entries = value
        .get("changeEntries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut changes = Vec::new();
    for entry in &entries {
        let item = entry.get("item");
        let path = item
            .and_then(|item| string_field(item, "path"))
            .unwrap_or_default();
        let is_folder = item
            .and_then(|item| item.get("isFolder"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if path.is_empty() || is_folder || path == "/" {
            continue;
        }
        let clean = path.trim_start_matches('/').to_string();
        if clean.is_empty() {
            continue;
        }
        changes.push(IterationChange {
            path: clean,
            change_type: string_field(entry, "changeType").unwrap_or_default(),
        });
    }
    changes.sort_by(|a, b| a.path.cmp(&b.path));
    changes.dedup_by(|a, b| a.path == b.path);
    changes
}

/// Outcome of rendering one changed file. `Skipped` keeps the file listed
/// without hunks; only `too_large` marks the whole diff truncated.
enum FileDiff {
    Ready {
        additions: i64,
        deletions: i64,
        block: String,
    },
    Unchanged,
    Skipped {
        too_large: bool,
    },
}

#[derive(Clone, Copy)]
enum FetchSide {
    Base,
    Target,
}

struct FetchTask<'a> {
    slot: usize,
    side: FetchSide,
    path: &'a str,
    sha: &'a str,
}

struct FetchedFileSides {
    skipped: bool,
    base: Option<Result<Option<FileContent>, String>>,
    target: Option<Result<Option<FileContent>, String>>,
}

/// Fetch all needed `base_sha` and `source_sha` file versions for one wave in a
/// single flat bounded queue so peak concurrency never exceeds
/// `MAX_CONCURRENT_REQUESTS` and single-file edits still fetch both sides in
/// parallel.
fn fetch_iteration_wave(
    config: &AzureDevOpsConfig,
    project: &str,
    repo_name: &str,
    wave: &[IterationChange],
    source_sha: &str,
    base_sha: &str,
    rate_limited: &AtomicBool,
) -> Vec<FetchedFileSides> {
    let mut slots: Vec<FetchedFileSides> = (0..wave.len())
        .map(|_| FetchedFileSides {
            skipped: false,
            base: None,
            target: None,
        })
        .collect();
    let mut tasks = Vec::with_capacity(wave.len() * 2);
    let base_empty = base_sha.trim().is_empty();
    let source_empty = source_sha.trim().is_empty();
    for (slot, change) in wave.iter().enumerate() {
        let change_type = change.change_type.to_ascii_lowercase();
        let need_base = change_type != "add";
        let need_target = change_type != "delete";
        if (need_base && base_empty) || (need_target && source_empty) {
            slots[slot].skipped = true;
            continue;
        }
        if need_base {
            tasks.push(FetchTask {
                slot,
                side: FetchSide::Base,
                path: &change.path,
                sha: base_sha,
            });
        }
        if need_target {
            tasks.push(FetchTask {
                slot,
                side: FetchSide::Target,
                path: &change.path,
                sha: source_sha,
            });
        }
    }
    let results = super::map_bounded(tasks, super::MAX_CONCURRENT_REQUESTS, |task| {
        let content = azure_file_content(
            config,
            project,
            repo_name,
            task.path,
            task.sha,
            rate_limited,
        );
        (task.slot, task.side, content)
    });
    for (slot, side, content) in results {
        match side {
            FetchSide::Base => slots[slot].base = Some(content),
            FetchSide::Target => slots[slot].target = Some(content),
        }
    }
    slots
}

fn diff_fetched_file(
    change: &IterationChange,
    sides: FetchedFileSides,
) -> Result<FileDiff, String> {
    if sides.skipped {
        return Ok(FileDiff::Skipped { too_large: false });
    }
    let base = match sides.base {
        Some(result) => result?,
        None => None,
    };
    let target = match sides.target {
        Some(result) => result?,
        None => None,
    };
    if let (Some(FileContent::TooLarge), _) | (_, Some(FileContent::TooLarge)) = (&base, &target) {
        return Ok(FileDiff::Skipped { too_large: true });
    }
    if let (Some(FileContent::Binary), _) | (_, Some(FileContent::Binary)) = (&base, &target) {
        return Ok(FileDiff::Ready {
            additions: 0,
            deletions: 0,
            block: format!(
                "diff --git a/{0} b/{0}\nBinary files a/{0} and b/{0} differ\n",
                change.path
            ),
        });
    }
    let base_bytes = base.and_then(|content| content.into_text());
    let target_bytes = target.and_then(|content| content.into_text());
    if base_bytes.is_none() && target_bytes.is_none() {
        return Ok(FileDiff::Skipped { too_large: false });
    }
    if base_bytes == target_bytes {
        return Ok(FileDiff::Unchanged);
    }
    // Sides are already capped at MAX_DIFF_FILE_BYTES by azure_file_content.
    let is_add = base_bytes.is_none();
    let is_delete = target_bytes.is_none();
    let Some((additions, deletions, hunks)) =
        git_unified_hunks(base_bytes.as_deref(), target_bytes.as_deref())
    else {
        return Ok(FileDiff::Skipped { too_large: false });
    };
    let mut block = format!("diff --git a/{0} b/{0}\n", change.path);
    if is_add {
        block.push_str("new file mode 100644\n");
    }
    if is_delete {
        block.push_str("deleted file mode 100644\n");
    }
    if is_add {
        block.push_str(&format!("--- /dev/null\n+++ b/{}\n", change.path));
    } else if is_delete {
        block.push_str(&format!("--- a/{}\n+++ /dev/null\n", change.path));
    } else {
        block.push_str(&format!("--- a/{0}\n+++ b/{0}\n", change.path));
    }
    block.push_str(&hunks);
    Ok(FileDiff::Ready {
        additions,
        deletions,
        block,
    })
}

enum FileContent {
    Text(Vec<u8>),
    Binary,
    TooLarge,
}

impl FileContent {
    fn into_text(self) -> Option<Vec<u8>> {
        match self {
            FileContent::Text(bytes) => Some(bytes),
            FileContent::Binary | FileContent::TooLarge => None,
        }
    }
}

fn is_binary_bytes(bytes: &[u8]) -> bool {
    bytes.iter().take(8000).any(|byte| *byte == 0)
}

/// Fetch one file version via the Items API. `Ok(None)` means the path does
/// not exist at that commit (the other side of an add/delete).
fn azure_file_content(
    config: &AzureDevOpsConfig,
    project: &str,
    repo_name: &str,
    path: &str,
    sha: &str,
    rate_limited: &AtomicBool,
) -> Result<Option<FileContent>, String> {
    if rate_limited.load(AtomicOrdering::Relaxed) {
        return Err(azure_http_error(429, ""));
    }
    let encoded = path
        .split('/')
        .map(encode_segment)
        .collect::<Vec<_>>()
        .join("/");
    let url_path = format!(
        "/{}/_apis/git/repositories/{}/items?path=/{}&versionDescriptor.version={}&versionDescriptor.versionType=commit&includeContent=true&api-version={}",
        encode_segment(project),
        encode_segment(repo_name),
        encoded,
        encode_segment(sha.trim()),
        API_VERSION
    );
    let (bytes, _) = match azure_get_bytes(config, &url_path, rate_limited) {
        Ok(content) => content,
        Err(error) if error == "Azure DevOps did not find that item" => return Ok(None),
        Err(error) => return Err(error),
    };
    if bytes.len() > MAX_DIFF_FILE_BYTES {
        // Oversized bodies stay listed without hunks; the caller marks the
        // diff truncated.
        return Ok(Some(FileContent::TooLarge));
    }
    Ok(Some(sniff_content(&bytes)))
}

fn sniff_content(bytes: &[u8]) -> FileContent {
    let trimmed_start = bytes
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .map(|start| &bytes[start..])
        .unwrap_or(&[]);
    if trimmed_start.starts_with(b"{") {
        if let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(bytes) {
            if map
                .get("isTruncated")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                return FileContent::TooLarge;
            }
            if let Some(content) = map.get("content").and_then(Value::as_str) {
                let text = content.as_bytes();
                if is_binary_bytes(text) {
                    return FileContent::Binary;
                }
                return FileContent::Text(text.to_vec());
            }
        }
    }
    if is_binary_bytes(bytes) {
        return FileContent::Binary;
    }
    FileContent::Text(bytes.to_vec())
}

/// Creates a temporary directory with an unpredictable name and, on Unix,
/// owner-only permissions, so other local users on a shared machine cannot
/// guess or read the diff scratch files.
fn create_secure_tmp_dir() -> Option<PathBuf> {
    let dir =
        std::env::temp_dir().join(format!("natsu-ado-diff-{}", crate::accounts::request_id()));
    if fs::create_dir(&dir).is_err() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).is_err() {
            let _ = fs::remove_dir_all(&dir);
            return None;
        }
    }
    Some(dir)
}

/// Unified hunks between two file versions via the local `git` binary (the
/// provider already requires git for remote detection). Returns `None` when
/// the sides are identical or git is unavailable/fails, so callers degrade to
/// a hunk-less file entry instead of failing the whole diff.
fn git_unified_hunks(old: Option<&[u8]>, new: Option<&[u8]>) -> Option<(i64, i64, String)> {
    let dir = create_secure_tmp_dir()?;
    let cleanup = || {
        let _ = fs::remove_dir_all(&dir);
    };
    let old_path = dir.join("old");
    let new_path = dir.join("new");
    if let Some(bytes) = old {
        if fs::write(&old_path, bytes).is_err() {
            cleanup();
            return None;
        }
    }
    if let Some(bytes) = new {
        if fs::write(&new_path, bytes).is_err() {
            cleanup();
            return None;
        }
    }
    // Isolate the subprocess from user configuration: a global
    // `diff.external`, textconv driver, or attributes file could otherwise
    // replace the unified output this parser expects.
    let null_device = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let null_file: &Path = Path::new(null_device);
    let mut cmd = Command::new("git");
    crate::process::configure_child(&mut cmd);
    crate::scm::shell::apply_gui_env(&mut cmd);
    let output = cmd
        .args([
            "-c",
            "core.autocrlf=false",
            "-c",
            "core.safecrlf=false",
            "-c",
            "core.quotepath=false",
        ])
        .arg("-c")
        .arg(format!("core.attributesFile={null_device}"))
        .args([
            "diff",
            "--no-index",
            "--no-ext-diff",
            "--no-textconv",
            "--unified=3",
            "--no-color",
            "--",
        ])
        .arg(if old.is_some() {
            old_path.as_path()
        } else {
            null_file
        })
        .arg(if new.is_some() {
            new_path.as_path()
        } else {
            null_file
        })
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", null_device)
        .current_dir(&dir)
        .output();
    cleanup();
    let output = output.ok()?;
    // Exit 0 means identical; 1 means differences; anything else is a failure.
    if output
        .status
        .code()
        .is_none_or(|code| code != 0 && code != 1)
    {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let (additions, deletions, hunks, binary) = parse_git_diff_hunks(&stdout);
    if binary || !hunks.is_empty() {
        return Some((additions, deletions, hunks));
    }
    // Exit 1 without hunks only happens for mode-only changes; surface the
    // file without hunks rather than dropping it.
    if output.status.code() == Some(1) {
        return Some((0, 0, String::new()));
    }
    None
}

/// Split `git diff` output into counts plus the `@@` hunks (or the binary
/// marker). Header lines are regenerated by the caller with repo paths.
fn parse_git_diff_hunks(output: &str) -> (i64, i64, String, bool) {
    let mut additions = 0_i64;
    let mut deletions = 0_i64;
    let mut hunks = String::new();
    let mut in_hunks = false;
    for line in output.lines() {
        if line.starts_with("Binary files ") {
            return (0, 0, String::new(), true);
        }
        if line.starts_with("@@") {
            in_hunks = true;
        }
        if !in_hunks {
            continue;
        }
        hunks.push_str(line);
        hunks.push('\n');
        if line.starts_with('+') && !line.starts_with("+++") {
            additions += 1;
        } else if line.starts_with('-') && !line.starts_with("---") {
            deletions += 1;
        }
    }
    (additions, deletions, hunks, false)
}
fn parse_pr_labels(row: &Value) -> Vec<AzureDevOpsLabel> {
    row.get("labels")
        .and_then(Value::as_array)
        .map(|labels| {
            labels
                .iter()
                .filter_map(|label| {
                    let name = string_field(label, "name")?;
                    if name.is_empty() {
                        return None;
                    }
                    Some(AzureDevOpsLabel {
                        name,
                        color: String::new(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_pr_assignees(row: &Value) -> Vec<AzureDevOpsAssignee> {
    let mut people: Vec<AzureDevOpsAssignee> = row
        .get("reviewers")
        .and_then(Value::as_array)
        .map(|reviewers| {
            reviewers
                .iter()
                .filter_map(|reviewer| {
                    let login = string_field(reviewer, "displayName")?;
                    if login.is_empty() {
                        return None;
                    }
                    Some(AzureDevOpsAssignee {
                        login,
                        avatar_url: string_field(reviewer, "imageUrl").unwrap_or_default(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    if let Some(creator) = row.get("createdBy") {
        if let Some(login) = string_field(creator, "displayName").filter(|name| !name.is_empty()) {
            if !people.iter().any(|person| person.login == login) {
                people.push(AzureDevOpsAssignee {
                    login,
                    avatar_url: string_field(creator, "imageUrl").unwrap_or_default(),
                });
            }
        }
    }
    people
}

fn parse_wit_labels(fields: &Value) -> Vec<AzureDevOpsLabel> {
    string_field(fields, "System.Tags")
        .map(|tags| {
            tags.split(';')
                .map(str::trim)
                .filter(|tag| !tag.is_empty())
                .map(|tag| AzureDevOpsLabel {
                    name: tag.to_string(),
                    color: String::new(),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_wit_assignees(fields: &Value) -> Vec<AzureDevOpsAssignee> {
    let assigned = fields.get("System.AssignedTo");
    assigned
        .and_then(|user| {
            let login = string_field(user, "displayName")?;
            if login.is_empty() {
                return None;
            }
            Some(vec![AzureDevOpsAssignee {
                login,
                avatar_url: string_field(user, "imageUrl").unwrap_or_default(),
            }])
        })
        .unwrap_or_default()
}

fn normalize_pr_state(state: &str) -> String {
    match state.trim().to_ascii_lowercase().as_str() {
        "active" => "open".into(),
        "completed" => "merged".into(),
        "abandoned" => "closed".into(),
        other => other.into(),
    }
}

fn normalize_wit_state(state: &str) -> String {
    match state.trim().to_ascii_lowercase().as_str() {
        "new" | "active" | "to do" | "doing" | "in progress" | "resolved" | "proposed"
        | "approved" | "committed" => "open".into(),
        "closed" | "done" | "removed" | "abandoned" | "cut" => "closed".into(),
        other => other.into(),
    }
}

fn pr_link(row: &Value) -> Option<String> {
    row.get("_links")
        .and_then(|links| links.get("web"))
        .and_then(|web| string_field(web, "href"))
        .filter(|href| !href.is_empty())
}

fn pr_url_from_repository(row: &Value, number: i64) -> Option<String> {
    let remote = row
        .get("repository")
        .and_then(|repo| string_field(repo, "remoteUrl"))
        .filter(|url| !url.is_empty())?;
    Some(format!(
        "{}/pullrequest/{number}",
        remote.trim_end_matches('/')
    ))
}

fn pr_url_from_parts(repo: &str, base_url: &str, number: i64) -> Option<String> {
    let (project, repo_name) = split_repo(repo).ok()?;
    let base = base_url.trim_end_matches('/').trim();
    if base.is_empty() {
        return None;
    }
    Some(format!(
        "{base}/{}/_git/{}/pullrequest/{number}",
        project.trim(),
        repo_name.trim()
    ))
}

fn pr_repo_parts(row: &Value) -> (Option<String>, Option<String>) {
    let repository = row.get("repository");
    let project = repository
        .and_then(|repo| repo.get("project"))
        .and_then(|project| string_field(project, "name"));
    let repo_name = repository.and_then(|repo| string_field(repo, "name"));
    (project, repo_name)
}

fn pr_web_url(config: &AzureDevOpsConfig, project: &str, repo: &str, number: i64) -> String {
    format!(
        "{}/{}/_git/{}/pullrequest/{}",
        config.url.trim_end_matches('/'),
        project.trim(),
        repo.trim(),
        number
    )
}

fn short_ref(value: &str) -> String {
    value
        .trim()
        .strip_prefix("refs/heads/")
        .unwrap_or(value.trim())
        .to_string()
}

fn latest_iteration_commits(value: &Value) -> Option<(i64, String, String)> {
    let rows = value.get("value").and_then(Value::as_array)?;
    let row = rows
        .iter()
        .filter(|row| row.get("id").and_then(Value::as_i64).unwrap_or(0) > 0)
        .max_by_key(|row| row.get("id").and_then(Value::as_i64).unwrap_or(0))?;
    let id = row.get("id").and_then(Value::as_i64)?;
    let commit_id = |key: &str| {
        row.get(key)
            .and_then(|commit| string_field(commit, "commitId"))
            .unwrap_or_default()
    };
    let source = commit_id("sourceRefCommit");
    if source.trim().is_empty() {
        return None;
    }
    let base = commit_id("commonRefCommit");
    let base = if base.trim().is_empty() {
        commit_id("targetRefCommit")
    } else {
        base
    };
    if base.trim().is_empty() {
        return None;
    }
    Some((id, source, base))
}

// ---- Validation ----

fn validate_kind(kind: &str) -> Result<(), String> {
    if kind == "issue" || kind == "pr" {
        Ok(())
    } else {
        Err("Unknown Azure DevOps task kind".into())
    }
}

fn validate_item(kind: &str, number: i64) -> Result<(), String> {
    validate_kind(kind)?;
    if number <= 0 {
        return Err("Invalid Azure DevOps item number".into());
    }
    Ok(())
}

/// Boards work items carry only the project name in `repo` (e.g. `"platform"`
/// instead of `"platform/web"`), so comment paths take the leading segment.
fn wit_project(repo: &str) -> Result<String, String> {
    let project = repo.split('/').next().unwrap_or("").trim().to_string();
    if project.is_empty() || project == "." || project == ".." {
        return Err("Invalid Azure DevOps project".into());
    }
    Ok(project)
}

fn split_repo(repo: &str) -> Result<(String, String), String> {
    let repo = validate_repo(repo)?;
    let (project, name) = repo
        .split_once('/')
        .ok_or_else(|| "Invalid Azure DevOps repository".to_string())?;
    Ok((project.to_string(), name.to_string()))
}

fn validate_repo(repo: &str) -> Result<String, String> {
    let repo = repo.trim();
    let parts: Vec<&str> = repo.split('/').collect();
    if parts.len() != 2
        || parts.iter().any(|part| {
            part.trim().is_empty()
                || *part == "."
                || *part == ".."
                || part.contains(['?', '#', '\\'])
                || part.chars().any(char::is_control)
        })
    {
        return Err("Invalid Azure DevOps repository".into());
    }
    Ok(repo.to_string())
}

// ---- HTTP ----

struct AzureResponse {
    value: Value,
    truncated: bool,
}

fn basic_auth(token: &str) -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(format!(":{token}"));
    format!("Basic {encoded}")
}

fn azure_get(config: &AzureDevOpsConfig, path: &str) -> Result<AzureResponse, String> {
    read_azure_response(azure_send_get(config, path))
}

fn parse_retry_after(header: Option<&str>, attempt: usize) -> Duration {
    if let Some(raw) = header.map(str::trim).filter(|value| !value.is_empty()) {
        if let Ok(seconds) = raw.parse::<u64>() {
            return Duration::from_secs(seconds);
        }
        if let Ok(target) = chrono::DateTime::parse_from_rfc2822(raw) {
            let delta = target.signed_duration_since(chrono::Utc::now());
            return delta.to_std().unwrap_or(Duration::ZERO);
        }
    }
    let shift = (attempt as u32).min(4);
    Duration::from_millis(RATE_LIMIT_FALLBACK_BASE_MS.saturating_mul(1_u64 << shift))
}

#[allow(clippy::result_large_err)]
fn azure_send_get(config: &AzureDevOpsConfig, path: &str) -> Result<ureq::Response, ureq::Error> {
    let url = format!("{}{}", config.url.trim_end_matches('/'), path);
    let started = Instant::now();
    for attempt in 0..=MAX_RATE_LIMIT_RETRIES {
        let result = HTTP.read(&[&config.url, &config.token], Body::Empty, |agent| {
            agent
                .get(&url)
                .set("Authorization", &basic_auth(&config.token))
                .set("Accept", "application/json")
                .set("User-Agent", USER_AGENT)
        });
        match result {
            Err(ureq::Error::Status(429, response)) if attempt < MAX_RATE_LIMIT_RETRIES => {
                let delay = parse_retry_after(response.header("retry-after"), attempt);
                let remaining = RATE_LIMIT_RETRY_BUDGET.saturating_sub(started.elapsed());
                if delay > remaining {
                    return Err(ureq::Error::Status(429, response));
                }
                // Drain a small 429 body so ureq can return the keep-alive socket to the pool.
                let _ = std::io::copy(&mut response.into_reader().take(4096), &mut std::io::sink());
                if !delay.is_zero() {
                    std::thread::sleep(delay);
                }
            }
            other => return other,
        }
    }
    unreachable!("loop returns on attempt == MAX_RATE_LIMIT_RETRIES")
}

/// Post a comment, or anything else that changes something.
fn azure_post_json(
    config: &AzureDevOpsConfig,
    path: &str,
    body: Value,
) -> Result<AzureResponse, String> {
    let payload = serde_json::to_string(&body).map_err(|error| error.to_string())?;
    read_azure_response(HTTP.write(Body::Json(&payload), |agent| {
        azure_post(agent, config, path)
    }))
}

/// Run a query that Azure DevOps takes as a POST. It changes nothing.
fn azure_post_query(
    config: &AzureDevOpsConfig,
    path: &str,
    body: Value,
) -> Result<AzureResponse, String> {
    let payload = serde_json::to_string(&body).map_err(|error| error.to_string())?;
    read_azure_response(HTTP.read(
        &[&config.url, &config.token],
        Body::Json(&payload),
        |agent| azure_post(agent, config, path),
    ))
}

fn azure_post(agent: &ureq::Agent, config: &AzureDevOpsConfig, path: &str) -> ureq::Request {
    agent
        .post(&format!("{}{}", config.url.trim_end_matches('/'), path))
        .set("Authorization", &basic_auth(&config.token))
        .set("Accept", "application/json")
        .set("User-Agent", USER_AGENT)
}

fn azure_current_user_id(config: &AzureDevOpsConfig) -> Result<String, String> {
    // connectionData is still under preview and rejects stable api-versions.
    let response = azure_get(
        config,
        &format!("/_apis/connectionData?api-version={CONNECTION_DATA_API_VERSION}"),
    )?;
    let id = response
        .value
        .get("authenticatedUser")
        .and_then(|user| string_field(user, "id"))
        .or_else(|| {
            response
                .value
                .get("authorizedUser")
                .and_then(|user| string_field(user, "id"))
        })
        .unwrap_or_default();
    if id.trim().is_empty() {
        return Err("Azure DevOps did not return the current user".into());
    }
    Ok(id)
}

fn read_azure_response(
    result: Result<ureq::Response, ureq::Error>,
) -> Result<AzureResponse, String> {
    let (bytes, status, truncated) = read_azure_bytes(result, None)?;
    let body = String::from_utf8(bytes)
        .map_err(|_| "Azure DevOps returned an unreadable response".to_string())?;
    if !(200..300).contains(&status) {
        return Err(azure_http_error(status, &body));
    }
    let value: Value = serde_json::from_str(&body)
        .map_err(|_| "Azure DevOps returned invalid JSON".to_string())?;
    Ok(AzureResponse { value, truncated })
}

/// Raw-bytes variant for file content, which is not necessarily UTF-8 JSON.
/// Sets `rate_limited` when the server still refuses after the retries.
fn azure_get_bytes(
    config: &AzureDevOpsConfig,
    path: &str,
    rate_limited: &AtomicBool,
) -> Result<(Vec<u8>, bool), String> {
    let result = azure_send_get(config, path);
    if matches!(&result, Err(ureq::Error::Status(429, _))) {
        rate_limited.store(true, AtomicOrdering::Relaxed);
    }
    let (bytes, status, truncated) = read_azure_bytes(
        result,
        // One byte past the cap is enough to flag the content as too large
        // without buffering an unbounded blob.
        Some(MAX_DIFF_FILE_BYTES),
    )?;
    if !(200..300).contains(&status) {
        let body = String::from_utf8_lossy(&bytes);
        return Err(azure_http_error(status, &body));
    }
    Ok((bytes, truncated))
}

fn read_azure_bytes(
    result: Result<ureq::Response, ureq::Error>,
    max_bytes: Option<usize>,
) -> Result<(Vec<u8>, u16, bool), String> {
    let response = match result {
        Ok(response) => response,
        Err(ureq::Error::Status(401, _) | ureq::Error::Status(403, _)) => {
            return Err("Azure DevOps personal access token is invalid or lacks permission".into());
        }
        Err(ureq::Error::Status(404, _)) => {
            return Err("Azure DevOps did not find that item".into());
        }
        Err(ureq::Error::Status(status, response)) => {
            let body = response.into_string().unwrap_or_default();
            return Err(azure_http_error(status, &body));
        }
        Err(_) => return Err("Could not reach Azure DevOps".into()),
    };
    let status = response.status();
    let truncated = response
        .header("x-ms-continuationtoken")
        .map(str::trim)
        .is_some_and(|value| !value.is_empty());
    let mut bytes = Vec::new();
    let read_result = if let Some(max_bytes) = max_bytes {
        response
            .into_reader()
            .take((max_bytes as u64).saturating_add(1))
            .read_to_end(&mut bytes)
    } else {
        response.into_reader().read_to_end(&mut bytes)
    };
    read_result.map_err(|_| "Azure DevOps returned an unreadable response".to_string())?;
    Ok((bytes, status, truncated))
}

fn azure_http_error(status: u16, body: &str) -> String {
    let message = serde_json::from_str::<Value>(body).ok().and_then(|value| {
        value
            .get("message")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    });
    message.unwrap_or_else(|| format!("Azure DevOps request failed ({status})"))
}

fn string_field(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(|value| value.trim().to_string())
}

// ---- URLs / remotes ----

fn normalize_azure_devops_url(raw: &str) -> Result<String, String> {
    let raw = raw.trim().trim_end_matches('/');
    if raw.is_empty() {
        return Err(
            "Enter your Azure DevOps organization URL (e.g. https://dev.azure.com/myorg)".into(),
        );
    }
    if raw.chars().any(char::is_whitespace) || raw.contains(['?', '#', '\\']) {
        return Err("Azure DevOps URL is invalid".into());
    }
    // Bare `myorg` becomes the hosted organization URL.
    let with_scheme = if raw.contains("://") {
        raw.to_string()
    } else if raw.contains('.') || raw.contains('/') {
        format!("https://{raw}")
    } else {
        format!("https://dev.azure.com/{raw}")
    };
    // The PAT travels on every request as Basic auth, so cleartext HTTP is
    // never accepted, including for on-premises hosts.
    if !with_scheme.starts_with("https://") {
        return Err("Azure DevOps URL must use HTTPS".into());
    }
    let (_, rest) = with_scheme
        .split_once("://")
        .ok_or_else(|| "Azure DevOps URL is invalid".to_string())?;
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    if authority.contains('@') {
        return Err("Azure DevOps URL is invalid".into());
    }
    // Accept on-premises authorities such as `tfs.contoso.com:8080` or a
    // dotless `tfs` host; the port must be numeric when present.
    let (host, port) = authority.split_once(':').unwrap_or((authority, ""));
    if host.is_empty() || (!port.is_empty() && port.parse::<u16>().is_err()) {
        return Err("Azure DevOps URL is invalid".into());
    }
    let mut segments: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    // Drop API/git suffixes pasted from the browser address bar.
    if let Some(index) = segments.iter().position(|segment| {
        segment.eq_ignore_ascii_case("_apis") || segment.eq_ignore_ascii_case("_git")
    }) {
        segments.truncate(index);
    }
    let authority_lower = authority.to_ascii_lowercase();
    if authority_lower == "dev.azure.com" || authority_lower == "ssh.dev.azure.com" {
        let org = segments.first().ok_or_else(|| {
            "Azure DevOps URL must include your organization (e.g. https://dev.azure.com/myorg)"
                .to_string()
        })?;
        return Ok(format!("https://dev.azure.com/{}", org.trim()));
    }
    if let Some(org) = authority_lower.strip_suffix(".visualstudio.com") {
        let org = org.trim();
        if org.is_empty() || org.contains('.') {
            return Err("Azure DevOps URL is invalid".into());
        }
        return Ok(format!("https://dev.azure.com/{org}"));
    }
    if segments.is_empty() {
        return Err("Azure DevOps URL must include your organization or collection".into());
    }
    // On-premises (e.g. https://host/tfs/collection): keep host plus the
    // collection path so remotes match the same base.
    let kept = segments
        .iter()
        .take(2)
        .cloned()
        .collect::<Vec<_>>()
        .join("/");
    let scheme = with_scheme
        .split_once("://")
        .map(|(scheme, _)| scheme)
        .unwrap_or("https");
    Ok(format!("{}://{}/{}", scheme, authority, kept))
}

fn organization_from_url(url: &str) -> String {
    canonical_org_key(url).unwrap_or_default()
}

fn canonical_org_key(url: &str) -> Option<String> {
    let normalized = normalize_azure_devops_url(url).ok()?;
    Some(normalized.to_ascii_lowercase())
}

fn encode_segment(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(*byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(*byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn azure_devops_repo_for(root: &Path, organization_url: &str) -> Result<String, String> {
    let mut cmd = Command::new("git");
    crate::process::configure_child(&mut cmd);
    crate::scm::shell::apply_gui_env(&mut cmd);
    let output = cmd
        .args(["config", "--get-regexp", r"^remote\..*\.url$"])
        .current_dir(root)
        .output()
        .map_err(|_| "Could not run git".to_string())?;
    if !output.status.success() && output.status.code() != Some(1) {
        return Err("Could not read git remotes".into());
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut matches = Vec::new();
    for line in stdout.lines() {
        let Some((name, remote)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        if let Some(repo) = project_repo_from_remote(remote.trim(), organization_url) {
            matches.push((name == "remote.origin.url", repo));
        }
    }
    matches
        .iter()
        .find(|(origin, _)| *origin)
        .or_else(|| matches.first())
        .map(|(_, repo)| repo.clone())
        .ok_or_else(|| "No Azure DevOps remote matches the configured organization".to_string())
}

fn project_repo_from_remote(remote: &str, organization_url: &str) -> Option<String> {
    let expected = canonical_org_key(organization_url)?;
    let (org_key, project, repo) = parse_azure_remote(remote)?;
    if org_key.to_ascii_lowercase() != expected {
        return None;
    }
    if !valid_repo_parts(&project, &repo) {
        return None;
    }
    Some(format!("{project}/{repo}"))
}

fn parse_azure_remote(remote: &str) -> Option<(String, String, String)> {
    let remote = remote.trim();
    if remote.is_empty() {
        return None;
    }
    // SSH: git@ssh.dev.azure.com:v3/{org}/{project}/{repo} (no scheme).
    if !remote.contains("://") && remote.contains('@') {
        if let Some((_, path)) = remote.split_once(':') {
            let path = path.strip_prefix("v3/").unwrap_or(path);
            let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
            if parts.len() >= 3 && remote.contains("dev.azure.com") {
                let org = parts[0].to_string();
                let project = percent_decode(parts[1]);
                let repo = percent_decode(parts[2..].join("/").trim_end_matches(".git"));
                // Repository names never contain `/`; extra segments belong to
                // on-prem collection paths, which HTTPS remotes already cover.
                let repo = repo.split('/').next_back().unwrap_or("").to_string();
                return Some((
                    format!("https://dev.azure.com/{}", org.to_ascii_lowercase()),
                    project,
                    repo,
                ));
            }
        }
    }
    // HTTPS (credentials stripped first).
    let without_scheme = remote.split_once("://")?.1;
    let after_auth = without_scheme.rsplit('@').next().unwrap_or(without_scheme);
    let (authority, path) = after_auth.split_once('/')?;
    let authority_lower = authority.to_ascii_lowercase();
    let segments: Vec<String> = path
        .split('/')
        .filter(|part| !part.is_empty())
        .map(percent_decode)
        .collect();
    if authority_lower == "dev.azure.com" {
        // {org}/{project}/_git/{repo}
        if segments.len() >= 4 && segments[2].eq_ignore_ascii_case("_git") {
            let org_key = format!("https://dev.azure.com/{}", segments[0].to_ascii_lowercase());
            let repo = segments[3..]
                .join("/")
                .trim_end_matches(".git")
                .trim()
                .to_string();
            return Some((org_key, segments[1].clone(), repo));
        }
        return None;
    }
    if let Some(org) = authority_lower.strip_suffix(".visualstudio.com") {
        // {project}/_git/{repo}
        if segments.len() >= 3 && segments[1].eq_ignore_ascii_case("_git") {
            let org_key = format!("https://dev.azure.com/{}", org.to_ascii_lowercase());
            let repo = segments[2..]
                .join("/")
                .trim_end_matches(".git")
                .trim()
                .to_string();
            return Some((org_key, segments[0].clone(), repo));
        }
        return None;
    }
    // On-premises or custom host: {collection...}/{project}/_git/{repo}
    let git_index = segments
        .iter()
        .position(|segment| segment.eq_ignore_ascii_case("_git"))?;
    if git_index < 2 || git_index + 1 >= segments.len() {
        return None;
    }
    let project = segments[git_index - 1].clone();
    let repo = segments[git_index + 1..]
        .join("/")
        .trim_end_matches(".git")
        .trim()
        .to_string();
    let org_path = segments[..git_index - 1].join("/");
    Some((
        format!("https://{authority_lower}/{org_path}").to_ascii_lowercase(),
        project,
        repo,
    ))
}

fn percent_decode(value: &str) -> String {
    let mut out: Vec<u8> = Vec::new();
    let bytes = value.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(high), Some(low)) =
                (hex_value(bytes[index + 1]), hex_value(bytes[index + 2]))
            {
                out.push(high * 16 + low);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out)
        .trim()
        .trim_end_matches(".git")
        .to_string()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn valid_repo_parts(project: &str, repo: &str) -> bool {
    for part in [project, repo] {
        if part.trim().is_empty()
            || part == "."
            || part == ".."
            || part.contains(['?', '#', '\\'])
            || part.chars().any(char::is_control)
        {
            return false;
        }
    }
    !project.contains('/') && !repo.contains('/')
}

// ---- Config storage ----

fn config_path(app: &Path) -> Result<PathBuf, String> {
    Ok(app.join("azure-devops-config.json"))
}

fn read_config(app: &Path) -> Result<Option<AzureDevOpsConfig>, String> {
    let path = config_path(app)?;
    match fs::read_to_string(path) {
        Ok(raw) => {
            let mut config: AzureDevOpsConfig = serde_json::from_str(&raw)
                .map_err(|_| "Azure DevOps settings are invalid".to_string())?;
            config.url = normalize_azure_devops_url(&config.url)?;
            config.token = config.token.trim().to_string();
            if config.token.is_empty() {
                Ok(None)
            } else {
                Ok(Some(config))
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

fn require_config(app: &Path) -> Result<AzureDevOpsConfig, String> {
    read_config(app)?.ok_or_else(|| "Connect Azure DevOps in Settings".to_string())
}

fn write_config(app: &Path, config: &AzureDevOpsConfig) -> Result<(), String> {
    let path = config_path(app)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let value = serde_json::to_string(config).map_err(|error| error.to_string())?;
    write_secret_file(&path, &value)
}

fn delete_config(app: &Path) -> Result<(), String> {
    let path = config_path(app)?;
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

fn write_secret_file(path: &Path, value: &str) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
            .map_err(|error| error.to_string())?;
        file.write_all(value.as_bytes())
            .map_err(|error| error.to_string())?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        fs::write(path, value).map_err(|error| error.to_string())
    }
}

fn expand_home(input: &str) -> PathBuf {
    if input == "~" {
        return crate::scm::shell::dirs_home()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(input));
    }
    if let Some(rest) = input.strip_prefix("~/") {
        return crate::scm::shell::dirs_home()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("~"))
            .join(rest);
    }
    PathBuf::from(input)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn pr_item(number: i64, state: &str, updated_at: &str) -> AzureDevOpsWorkItem {
        AzureDevOpsWorkItem {
            kind: "pr".into(),
            number,
            title: format!("PR #{number}"),
            url: format!("https://dev.azure.com/org/proj/_git/repo/pullrequest/{number}"),
            state: state.into(),
            updated_at: updated_at.into(),
            labels: vec![],
            assignees: vec![],
            draft: false,
            repo: "proj/repo".into(),
            attention_reason: String::new(),
        }
    }

    #[test]
    fn azure_list_prs_all_fetches_statuses_concurrently_and_sorts_deterministically() {
        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let items = azure_list_prs_all_with(3, |status, fetch_limit| {
            assert_eq!(fetch_limit, 6);
            let now = active.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(now, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(35));
            active.fetch_sub(1, Ordering::SeqCst);
            Ok(match status {
                "active" => vec![
                    pr_item(1, "open", "2026-10-21T10:00:00Z"),
                    pr_item(4, "open", "2026-10-21T13:00:00Z"),
                ],
                "completed" => vec![pr_item(2, "merged", "2026-10-21T12:00:00Z")],
                "abandoned" => vec![pr_item(3, "closed", "2026-10-21T11:00:00Z")],
                other => panic!("unexpected status {other}"),
            })
        })
        .unwrap();
        assert!(
            peak.load(Ordering::SeqCst) >= 2,
            "expected concurrent PR status fetches, peak was {}",
            peak.load(Ordering::SeqCst)
        );
        assert_eq!(
            items.iter().map(|i| i.number).collect::<Vec<_>>(),
            vec![4, 2, 3]
        );
    }

    #[test]
    fn azure_devops_list_work_items_for_repo_rejects_invalid_repo_without_git_lookup() {
        let dir = tempfile::tempdir().unwrap();
        write_config(
            dir.path(),
            &AzureDevOpsConfig {
                url: "https://dev.azure.com/myorg".into(),
                token: "test-token".into(),
            },
        )
        .unwrap();
        let err = azure_devops_list_work_items_for_repo(
            dir.path().to_path_buf(),
            "not-a-valid-repo".into(),
            "issue".into(),
            false,
            "open".into(),
            Some(10),
        )
        .unwrap_err();
        assert_eq!(err, "Invalid Azure DevOps repository");
    }

    fn query_param(line: &str, key: &str) -> Option<String> {
        let path = line.split_whitespace().nth(1)?;
        let (_, query) = path.split_once('?')?;
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                if k == key {
                    return Some(percent_decode(v));
                }
            }
        }
        None
    }

    fn raw_ok(body: impl Into<Vec<u8>>) -> super::super::http::testing::Reply {
        super::super::http::testing::Reply::Raw {
            status: "200 OK".into(),
            headers: Vec::new(),
            body: body.into(),
        }
    }

    fn iterations_json() -> String {
        json!({
            "value": [{
                "id": 1,
                "sourceRefCommit": { "commitId": "src-sha" },
                "targetRefCommit": { "commitId": "base-sha" },
                "commonRefCommit": { "commitId": "base-sha" }
            }]
        })
        .to_string()
    }

    fn changes_json(entries: &[(String, &str)]) -> String {
        let change_entries: Vec<Value> = entries
            .iter()
            .map(|(path, change_type)| {
                json!({
                    "changeType": change_type,
                    "item": { "path": format!("/{path}"), "isFolder": false }
                })
            })
            .collect();
        json!({ "changeEntries": change_entries }).to_string()
    }

    fn merged_interval_duration(mut intervals: Vec<(Instant, Instant)>) -> Duration {
        intervals.sort_by_key(|(start, _)| *start);
        let mut total = Duration::ZERO;
        let mut current: Option<(Instant, Instant)> = None;
        for (start, end) in intervals {
            match current {
                Some((cur_start, cur_end)) if start <= cur_end => {
                    current = Some((cur_start, cur_end.max(end)));
                }
                Some((cur_start, cur_end)) => {
                    total += cur_end.saturating_duration_since(cur_start);
                    current = Some((start, end));
                }
                None => current = Some((start, end)),
            }
        }
        if let Some((cur_start, cur_end)) = current {
            total += cur_end.saturating_duration_since(cur_start);
        }
        total
    }

    #[test]
    fn azure_devops_mr_diff_fetches_40_files_concurrently_reuses_connections_and_beats_serial() {
        use super::super::http::testing::{one_at_a_time, Server};
        use std::collections::HashSet;
        use std::sync::{Arc, Mutex};

        let _turn = one_at_a_time();
        let file_count = MAX_DIFF_HUNK_FILES;
        let entries: Vec<(String, &str)> = (0..file_count)
            .map(|i| (format!("src/file_{i:02}.txt"), "edit"))
            .collect();
        // Return in reverse order to verify deterministic sorting by path.
        let reversed: Vec<(String, &str)> = entries.iter().rev().cloned().collect();
        let iter_body = Arc::new(iterations_json());
        let changes_body = Arc::new(changes_json(&reversed));
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let item_intervals: Arc<Mutex<Vec<(Instant, Instant)>>> = Arc::new(Mutex::new(Vec::new()));
        let delay = Duration::from_millis(30);

        let server = Server::start({
            let iter_body = iter_body.clone();
            let changes_body = changes_body.clone();
            let active = active.clone();
            let peak = peak.clone();
            let item_intervals = item_intervals.clone();
            move |seen| {
                if seen.line.contains("/iterations?") {
                    return raw_ok(iter_body.as_bytes().to_vec());
                }
                if seen.line.contains("/changes?") {
                    return raw_ok(changes_body.as_bytes().to_vec());
                }
                let req_start = Instant::now();
                let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                std::thread::sleep(delay);
                active.fetch_sub(1, Ordering::SeqCst);
                item_intervals
                    .lock()
                    .unwrap()
                    .push((req_start, Instant::now()));

                let path = query_param(&seen.line, "path").unwrap_or_default();
                let version =
                    query_param(&seen.line, "versionDescriptor.version").unwrap_or_default();
                let content = if version == "base-sha" {
                    format!("old line for {path}\n")
                } else {
                    format!("new line for {path}\n")
                };
                raw_ok(content.into_bytes())
            }
        });

        let config = AzureDevOpsConfig {
            url: server.url.clone(),
            token: "test-token".into(),
        };
        let diff = azure_devops_mr_diff_for(&config, "proj/repo", 42).unwrap();

        let observed_peak = peak.load(Ordering::SeqCst);
        assert!(
            (2..=super::super::MAX_CONCURRENT_REQUESTS).contains(&observed_peak),
            "expected concurrency peak in 2..={}, got {observed_peak}",
            super::super::MAX_CONCURRENT_REQUESTS
        );
        // Compare merged HTTP active wall time against the sum of individual
        // item fetch durations so the speedup check measures HTTP concurrency
        // without being skewed by OS-dependent `git diff` subprocess latency
        // (especially on macOS and Windows CI runners).
        let intervals = item_intervals.lock().unwrap().clone();
        assert_eq!(intervals.len(), file_count * 2);
        let serial_http_time: Duration = intervals
            .iter()
            .map(|(start, end)| end.saturating_duration_since(*start))
            .sum();
        let concurrent_http_time = merged_interval_duration(intervals);
        assert!(
            concurrent_http_time < serial_http_time.mul_f64(0.45),
            "expected concurrent HTTP fetch wall time ({concurrent_http_time:?}) to be <45% of serial HTTP total ({serial_http_time:?})"
        );

        assert_eq!(diff.files.len(), file_count);
        assert_eq!(diff.additions, file_count as i64);
        assert_eq!(diff.deletions, file_count as i64);
        assert!(!diff.truncated);
        for (i, file) in diff.files.iter().enumerate() {
            assert_eq!(file.path, format!("src/file_{i:02}.txt"));
            assert_eq!(file.additions, 1);
            assert_eq!(file.deletions, 1);
        }
        // Verify patch sections appear in deterministic sorted path order.
        let mut last_pos = 0;
        for i in 0..file_count {
            let marker = format!("diff --git a/src/file_{i:02}.txt b/src/file_{i:02}.txt\n");
            let pos = diff.patch.find(&marker).expect("missing file diff header");
            assert!(pos >= last_pos, "patch out of order at file {i}");
            last_pos = pos;
        }

        // Verify keep-alive connection reuse across waves.
        let seen = server.seen();
        assert_eq!(seen.len(), 2 + file_count * 2);
        let distinct_connections: HashSet<usize> = seen.iter().map(|s| s.connection).collect();
        assert!(
            distinct_connections.len() <= super::super::MAX_CONCURRENT_REQUESTS,
            "expected at most {} keep-alive connections, got {}",
            super::super::MAX_CONCURRENT_REQUESTS,
            distinct_connections.len()
        );
        assert!(
            seen.iter().any(|s| s.turn >= 4),
            "expected keep-alive connections to be reused across multiple waves"
        );
    }

    #[test]
    fn azure_devops_mr_diff_fetches_single_file_base_and_source_concurrently() {
        use super::super::http::testing::{one_at_a_time, Server};
        use std::sync::{Arc, Condvar, Mutex};

        let _turn = one_at_a_time();
        let iter_body = Arc::new(iterations_json());
        let changes_body = Arc::new(changes_json(&[("src/only.rs".into(), "edit")]));
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let rendezvous = Arc::new((Mutex::new(0_usize), Condvar::new()));

        let server = Server::start({
            let iter_body = iter_body.clone();
            let changes_body = changes_body.clone();
            let active = active.clone();
            let peak = peak.clone();
            let rendezvous = rendezvous.clone();
            move |seen| {
                if seen.line.contains("/iterations?") {
                    return raw_ok(iter_body.as_bytes().to_vec());
                }
                if seen.line.contains("/changes?") {
                    return raw_ok(changes_body.as_bytes().to_vec());
                }
                let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                let (lock, cvar) = &*rendezvous;
                let mut arrived = lock.lock().unwrap();
                *arrived += 1;
                if *arrived >= 2 {
                    cvar.notify_all();
                } else {
                    let _ = cvar
                        .wait_timeout_while(arrived, Duration::from_secs(2), |count| *count < 2)
                        .unwrap();
                }
                active.fetch_sub(1, Ordering::SeqCst);

                let version =
                    query_param(&seen.line, "versionDescriptor.version").unwrap_or_default();
                if version == "base-sha" {
                    raw_ok(b"fn a() {}\n".to_vec())
                } else {
                    raw_ok(b"fn b() {}\n".to_vec())
                }
            }
        });

        let config = AzureDevOpsConfig {
            url: server.url.clone(),
            token: "test-token".into(),
        };
        let diff = azure_devops_mr_diff_for(&config, "proj/repo", 7).unwrap();
        assert_eq!(
            peak.load(Ordering::SeqCst),
            2,
            "expected base_sha and source_sha to be fetched concurrently"
        );
        assert_eq!(diff.files.len(), 1);
        assert_eq!(diff.files[0].additions, 1);
        assert_eq!(diff.files[0].deletions, 1);
        assert!(diff.patch.contains("-fn a() {}"));
        assert!(diff.patch.contains("+fn b() {}"));
    }

    #[test]
    fn azure_devops_mr_diff_preserves_mixed_change_semantics_and_error_isolation() {
        use super::super::http::testing::{one_at_a_time, Reply, Server};
        use std::sync::Arc;

        let _turn = one_at_a_time();
        let iter_body = Arc::new(iterations_json());
        let changes_body = Arc::new(changes_json(&[
            ("a_add.txt".into(), "add"),
            ("b_binary.bin".into(), "edit"),
            ("c_delete.txt".into(), "delete"),
            ("d_error.txt".into(), "edit"),
            ("e_large.txt".into(), "edit"),
            ("f_unchanged.txt".into(), "edit"),
        ]));

        let server = Server::start({
            let iter_body = iter_body.clone();
            let changes_body = changes_body.clone();
            move |seen| {
                if seen.line.contains("/iterations?") {
                    return raw_ok(iter_body.as_bytes().to_vec());
                }
                if seen.line.contains("/changes?") {
                    return raw_ok(changes_body.as_bytes().to_vec());
                }
                let path = query_param(&seen.line, "path").unwrap_or_default();
                let version =
                    query_param(&seen.line, "versionDescriptor.version").unwrap_or_default();
                match (path.as_str(), version.as_str()) {
                    ("/a_add.txt", "src-sha") => raw_ok(b"added\n".to_vec()),
                    ("/b_binary.bin", "base-sha") => raw_ok(vec![0, 1, 2, 3]),
                    ("/b_binary.bin", "src-sha") => raw_ok(vec![0, 4, 5, 6]),
                    ("/c_delete.txt", "base-sha") => raw_ok(b"removed\n".to_vec()),
                    ("/d_error.txt", _) => Reply::Raw {
                        status: "500 Internal Server Error".into(),
                        headers: Vec::new(),
                        body: b"{\"message\":\"boom\"}".to_vec(),
                    },
                    ("/e_large.txt", _) => {
                        raw_ok(b"{\"isTruncated\":true,\"content\":\"\"}".to_vec())
                    }
                    ("/f_unchanged.txt", _) => raw_ok(b"same\n".to_vec()),
                    _ => Reply::Raw {
                        status: "404 Not Found".into(),
                        headers: Vec::new(),
                        body: Vec::new(),
                    },
                }
            }
        });

        let config = AzureDevOpsConfig {
            url: server.url.clone(),
            token: "test-token".into(),
        };
        let diff = azure_devops_mr_diff_for(&config, "proj/repo", 9).unwrap();

        assert_eq!(
            diff.files
                .iter()
                .map(|f| f.path.as_str())
                .collect::<Vec<_>>(),
            vec![
                "a_add.txt",
                "b_binary.bin",
                "c_delete.txt",
                "d_error.txt",
                "e_large.txt",
                "f_unchanged.txt",
            ]
        );
        assert_eq!(diff.files[0].additions, 1);
        assert_eq!(diff.files[0].deletions, 0);
        assert_eq!(diff.files[2].additions, 0);
        assert_eq!(diff.files[2].deletions, 1);
        // Unreadable and too-large files remain listed with zero counts.
        assert_eq!(diff.files[3].additions, 0);
        assert_eq!(diff.files[4].additions, 0);
        assert!(diff.truncated, "TooLarge file must mark diff truncated");
        assert!(diff.patch.contains("new file mode 100644"));
        assert!(diff
            .patch
            .contains("Binary files a/b_binary.bin and b/b_binary.bin differ"));
        assert!(diff.patch.contains("deleted file mode 100644"));
        assert!(!diff.patch.contains("d_error.txt"));
        assert!(!diff.patch.contains("f_unchanged.txt"));
    }

    #[test]
    fn azure_devops_mr_diff_stops_fetching_after_max_diff_hunk_files() {
        use super::super::http::testing::{one_at_a_time, Server};
        use std::sync::Arc;

        let _turn = one_at_a_time();
        let total_files = MAX_DIFF_HUNK_FILES + 5;
        let entries: Vec<(String, &str)> = (0..total_files)
            .map(|i| (format!("src/f_{i:02}.txt"), "add"))
            .collect();
        let iter_body = Arc::new(iterations_json());
        let changes_body = Arc::new(changes_json(&entries));

        let server = Server::start({
            let iter_body = iter_body.clone();
            let changes_body = changes_body.clone();
            move |seen| {
                if seen.line.contains("/iterations?") {
                    return raw_ok(iter_body.as_bytes().to_vec());
                }
                if seen.line.contains("/changes?") {
                    return raw_ok(changes_body.as_bytes().to_vec());
                }
                raw_ok(b"line\n".to_vec())
            }
        });

        let config = AzureDevOpsConfig {
            url: server.url.clone(),
            token: "test-token".into(),
        };
        let diff = azure_devops_mr_diff_for(&config, "proj/repo", 11).unwrap();
        assert!(diff.truncated);
        assert_eq!(diff.files.len(), total_files);
        let item_requests = server
            .seen()
            .into_iter()
            .filter(|s| s.line.contains("/items?"))
            .collect::<Vec<_>>();
        assert_eq!(
            item_requests.len(),
            MAX_DIFF_HUNK_FILES,
            "must not fetch files beyond MAX_DIFF_HUNK_FILES"
        );
        for file in &diff.files[MAX_DIFF_HUNK_FILES..total_files] {
            assert_eq!(file.additions, 0);
            assert_eq!(file.deletions, 0);
        }
    }

    #[test]
    fn azure_devops_mr_diff_keeps_counts_and_small_files_past_max_diff_bytes() {
        use super::super::http::testing::{one_at_a_time, Server};
        use std::sync::Arc;

        let _turn = one_at_a_time();
        // Each added file is 400 KiB (< MAX_DIFF_FILE_BYTES = 512 KiB), so 5
        // files produce ~2 MiB and file 6 exceeds MAX_DIFF_BYTES (2 MiB).
        let total_files = 9;
        let mut entries: Vec<(String, &str)> = (0..total_files - 1)
            .map(|i| (format!("big/f_{i:02}.txt"), "add"))
            .collect();
        entries.push(("small.txt".into(), "add"));
        let iter_body = Arc::new(iterations_json());
        let changes_body = Arc::new(changes_json(&entries));
        let large_text: Arc<Vec<u8>> = Arc::new(
            (0..4000)
                .map(|n| format!("line-{n:04}-xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\n"))
                .collect::<String>()
                .into_bytes(),
        );
        assert!(large_text.len() > 380 * 1024 && large_text.len() < MAX_DIFF_FILE_BYTES);

        let server = Server::start({
            let iter_body = iter_body.clone();
            let changes_body = changes_body.clone();
            let large_text = large_text.clone();
            move |seen| {
                if seen.line.contains("/iterations?") {
                    return raw_ok(iter_body.as_bytes().to_vec());
                }
                if seen.line.contains("/changes?") {
                    return raw_ok(changes_body.as_bytes().to_vec());
                }
                if query_param(&seen.line, "path").as_deref() == Some("/small.txt") {
                    return raw_ok(b"tiny\n".to_vec());
                }
                raw_ok((*large_text).clone())
            }
        });

        let config = AzureDevOpsConfig {
            url: server.url.clone(),
            token: "test-token".into(),
        };
        let diff = azure_devops_mr_diff_for(&config, "proj/repo", 12).unwrap();
        assert!(diff.truncated);
        assert!(diff.patch.len() <= MAX_DIFF_BYTES);
        assert!(diff.patch.contains("+tiny"));
        assert!(diff.files[..total_files - 1]
            .iter()
            .all(|file| file.additions == 4000));
        assert_eq!(diff.files[total_files - 1].additions, 1);
    }

    #[test]
    fn azure_devops_mr_diff_stops_once_the_server_keeps_refusing() {
        use super::super::http::testing::{one_at_a_time, Reply, Server};

        let _turn = one_at_a_time();
        let entries: Vec<(String, &str)> = (0..20)
            .map(|i| (format!("src/f_{i:02}.txt"), "edit"))
            .collect();
        let (iter_body, changes_body) = (iterations_json(), changes_json(&entries));
        let server = Server::start(move |seen| {
            if seen.line.contains("/iterations?") {
                return raw_ok(iter_body.as_bytes().to_vec());
            }
            if seen.line.contains("/changes?") {
                return raw_ok(changes_body.as_bytes().to_vec());
            }
            Reply::Raw {
                status: "429 Too Many Requests".into(),
                headers: vec![("Retry-After".into(), "120".into())],
                body: Vec::new(),
            }
        });
        let config = AzureDevOpsConfig {
            url: server.url.clone(),
            token: "test-token".into(),
        };
        let diff = azure_devops_mr_diff_for(&config, "proj/repo", 14).unwrap();
        assert!(diff.truncated);
        assert_eq!(diff.files.len(), 20);
        let refused = server
            .seen()
            .into_iter()
            .filter(|s| s.line.contains("/items?"))
            .count();
        // One wave of four files, both sides each.
        assert!(refused <= 8, "sent {refused} requests after a refusal");
    }

    #[test]
    fn azure_devops_mr_diff_retries_429_with_retry_after_and_preserves_hunks() {
        use super::super::http::testing::{one_at_a_time, Reply, Server};
        use std::sync::Arc;

        let _turn = one_at_a_time();
        let iter_body = Arc::new(iterations_json());
        let changes_body = Arc::new(changes_json(&[("src/rate_limited.rs".into(), "add")]));
        let item_attempts = Arc::new(AtomicUsize::new(0));

        let server = Server::start({
            let iter_body = iter_body.clone();
            let changes_body = changes_body.clone();
            let item_attempts = item_attempts.clone();
            move |seen| {
                if seen.line.contains("/iterations?") {
                    return raw_ok(iter_body.as_bytes().to_vec());
                }
                if seen.line.contains("/changes?") {
                    return raw_ok(changes_body.as_bytes().to_vec());
                }
                let attempt = item_attempts.fetch_add(1, Ordering::SeqCst);
                if attempt == 0 {
                    return Reply::Raw {
                        status: "429 Too Many Requests".into(),
                        headers: vec![("Retry-After".into(), "0".into())],
                        body: b"{\"message\":\"rate limited\"}".to_vec(),
                    };
                }
                raw_ok(b"fn recovered() {}\n".to_vec())
            }
        });

        let config = AzureDevOpsConfig {
            url: server.url.clone(),
            token: "test-token".into(),
        };
        let diff = azure_devops_mr_diff_for(&config, "proj/repo", 13).unwrap();
        assert_eq!(item_attempts.load(Ordering::SeqCst), 2);
        assert_eq!(diff.additions, 1);
        assert!(diff.patch.contains("+fn recovered() {}"));
    }

    #[test]
    fn azure_send_get_fails_fast_when_retry_after_exceeds_budget() {
        use super::super::http::testing::{one_at_a_time, Reply, Server};

        let _turn = one_at_a_time();
        let server = Server::start(|_| Reply::Raw {
            status: "429 Too Many Requests".into(),
            headers: vec![("Retry-After".into(), "120".into())],
            body: b"{\"message\":\"try again later\"}".to_vec(),
        });

        let config = AzureDevOpsConfig {
            url: server.url.clone(),
            token: "test-token".into(),
        };
        let started = Instant::now();
        let err = azure_get(&config, "/_apis/test")
            .err()
            .expect("expected 429 error");
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "should not sleep past retry budget"
        );
        assert_eq!(err, "try again later");
        assert_eq!(server.seen().len(), 1);
    }
}
