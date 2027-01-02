//! Native adapter of the original Tauri Inbox provider. Network parsing and secret-file formats remain identical.
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{json, Value};

use super::http::{Body, Client};

const LINEAR_API: &str = "https://api.linear.app/graphql";
static HTTP: Client = Client::new(5);
const DEFAULT_LIMIT: u32 = 40;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinearStatus {
    pub connected: bool,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LinearTeam {
    pub id: String,
    pub key: String,
    pub name: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LinearLabel {
    pub name: String,
    pub color: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LinearAssignee {
    pub login: String,
    pub avatar_url: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LinearIssue {
    pub provider: String,
    pub kind: String,
    pub id: String,
    pub identifier: String,
    pub number: i64,
    pub title: String,
    pub url: String,
    pub state: String,
    pub state_type: String,
    pub updated_at: String,
    pub labels: Vec<LinearLabel>,
    pub assignees: Vec<LinearAssignee>,
    pub draft: bool,
    pub repo: String,
    pub team_id: String,
    pub team_name: String,
    pub project_id: String,
    pub project_name: String,
    pub project_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LinearWorkflowState {
    pub id: String,
    pub name: String,
    pub state_type: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LinearMember {
    pub id: String,
    pub login: String,
    pub name: String,
    pub avatar_url: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LinearTeamLabel {
    pub id: String,
    pub name: String,
    pub color: String,
}

#[derive(Serialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LinearTeamMetadata {
    pub states: Vec<LinearWorkflowState>,
    pub members: Vec<LinearMember>,
    pub labels: Vec<LinearTeamLabel>,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LinearIssueDetails {
    pub body: String,
    pub author: String,
    pub author_avatar_url: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LinearIssueComment {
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
    pub replies: Vec<LinearIssueComment>,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LinearIssueThread {
    pub comments: Vec<LinearIssueComment>,
    pub truncated: bool,
    pub review_decision: String,
    pub base_ref_name: String,
    pub head_ref_name: String,
}

pub fn linear_status(app: PathBuf) -> Result<LinearStatus, String> {
    Ok(LinearStatus {
        connected: read_token(&app)?.is_some(),
    })
}

pub fn linear_set_token(app: PathBuf, token: String) -> Result<LinearStatus, String> {
    let trimmed = token.trim().to_string();
    if trimmed.is_empty() {
        delete_token(&app)?;
        return Ok(LinearStatus { connected: false });
    }
    graphql_with_token(&trimmed, VIEWER_QUERY, json!({}))?;
    write_token(&app, &trimmed)?;
    Ok(LinearStatus { connected: true })
}

pub fn linear_list_teams(app: PathBuf) -> Result<Vec<LinearTeam>, String> {
    let token = require_token(&app)?;
    let data = graphql_with_token(&token, TEAMS_QUERY, json!({}))?;
    parse_linear_teams(&data)
}

pub fn linear_list_issues(
    app: PathBuf,
    assigned_to_me: bool,
    state: String,
    team_ids: Vec<String>,
    limit: Option<u32>,
) -> Result<Vec<LinearIssue>, String> {
    let Some(token) = read_token(&app)? else {
        return Ok(Vec::new());
    };
    let limit = limit.unwrap_or(DEFAULT_LIMIT).clamp(1, 100);
    let filter = issue_filter(assigned_to_me, &state, &team_ids);
    let data = graphql_with_token(
        &token,
        ISSUES_QUERY,
        json!({ "first": limit, "filter": filter }),
    )?;
    parse_linear_issues(&data)
}

pub fn linear_issue_details(app: PathBuf, id: String) -> Result<LinearIssueDetails, String> {
    let token = require_token(&app)?;
    let id = id.trim();
    if id.is_empty() {
        return Err("Missing Linear issue".into());
    }
    let data = graphql_with_token(&token, ISSUE_QUERY, json!({ "id": id }))?;
    parse_linear_issue_details(&data)
}

pub fn linear_issue_thread(app: PathBuf, id: String) -> Result<LinearIssueThread, String> {
    let token = require_token(&app)?;
    let id = id.trim();
    if !valid_linear_id(id) {
        return Err("Missing Linear issue".into());
    }
    let data = graphql_with_token(&token, ISSUE_COMMENTS_QUERY, json!({ "id": id }))?;
    parse_linear_issue_thread(&data)
}

pub fn linear_issue_comment(
    app: PathBuf,
    id: String,
    body: String,
    parent_id: String,
) -> Result<String, String> {
    let token = require_token(&app)?;
    let id = id.trim();
    if !valid_linear_id(id) {
        return Err("Missing Linear issue".into());
    }
    let body = body.trim();
    if body.is_empty() {
        return Err("Comment cannot be empty".into());
    }
    let parent = parent_id.trim();
    if !parent.is_empty() && !valid_linear_id(parent) {
        return Err("Invalid Linear comment".into());
    }
    let mut input = serde_json::Map::new();
    input.insert("issueId".into(), json!(id));
    input.insert("body".into(), json!(body));
    if !parent.is_empty() {
        input.insert("parentId".into(), json!(parent));
    }
    let data = graphql_mutation(
        &token,
        COMMENT_CREATE_MUTATION,
        json!({ "input": Value::Object(input) }),
    )?;
    parse_linear_comment_create(&data)
}

pub fn linear_team_metadata(app: PathBuf, team_id: String) -> Result<LinearTeamMetadata, String> {
    let token = require_token(&app)?;
    let team_id = team_id.trim();
    if !valid_linear_id(team_id) {
        return Err("Missing Linear team".into());
    }
    let data = graphql_with_token(&token, TEAM_METADATA_QUERY, json!({ "id": team_id }))?;
    parse_linear_team_metadata(&data)
}

pub fn linear_issue_create(
    app: PathBuf,
    team_id: String,
    title: String,
    description: String,
    priority: Option<String>,
    label_ids: Vec<String>,
    assignee_id: Option<String>,
) -> Result<LinearIssue, String> {
    let token = require_token(&app)?;
    let input = build_linear_create_input(
        &team_id,
        &title,
        &description,
        priority.as_deref(),
        &label_ids,
        assignee_id.as_deref(),
    )?;
    let data = graphql_mutation(&token, ISSUE_CREATE_MUTATION, json!({ "input": input }))?;
    parse_linear_issue_mutation(&data, "issueCreate")
}

pub fn linear_issue_update(
    app: PathBuf,
    id: String,
    state_id: Option<String>,
    assignee_id: Option<Option<String>>,
    priority: Option<Option<String>>,
    label_ids: Option<Vec<String>>,
) -> Result<LinearIssue, String> {
    let token = require_token(&app)?;
    let id = id.trim();
    if !valid_linear_id(id) {
        return Err("Missing Linear issue".into());
    }
    let input = build_linear_update_input(
        state_id.as_deref(),
        assignee_id.as_ref().map(|v| v.as_deref()),
        priority.as_ref().map(|v| v.as_deref()),
        label_ids.as_deref(),
    )?;
    let data = graphql_mutation(
        &token,
        ISSUE_UPDATE_MUTATION,
        json!({ "id": id, "input": input }),
    )?;
    parse_linear_issue_mutation(&data, "issueUpdate")
}

pub fn linear_transition_in_progress(
    app: PathBuf,
    id: String,
    team_id: String,
) -> Result<LinearIssue, String> {
    let metadata = linear_team_metadata(app.clone(), team_id)?;
    let started = pick_started_state(&metadata.states)
        .ok_or_else(|| "No In Progress workflow state found for this Linear team".to_string())?;
    linear_issue_update(app, id, Some(started.id.clone()), None, None, None)
}

const VIEWER_QUERY: &str = "query { viewer { id } }";
const TEAMS_QUERY: &str = r#"
query {
  teams(first: 50) {
    nodes { id key name }
  }
}
"#;
const ISSUES_QUERY: &str = r#"
query InboxIssues($first: Int!, $filter: IssueFilter) {
  issues(first: $first, filter: $filter, orderBy: updatedAt) {
    nodes {
      id
      identifier
      number
      title
      url
      branchName
      priority
      updatedAt
      state { name type }
      team { id key name }
      project { id name }
      labels { nodes { name color } }
      assignee { name displayName avatarUrl }
    }
  }
}
"#;
const TEAM_METADATA_QUERY: &str = r#"
query InboxTeamMetadata($id: String!) {
  team(id: $id) {
    states(first: 50) {
      nodes { id name type }
    }
    members(first: 100) {
      nodes { id name displayName avatarUrl }
    }
    labels(first: 100) {
      nodes { id name color }
    }
  }
  issueLabels(first: 100, filter: { team: { null: true } }) {
    nodes { id name color }
  }
}
"#;
const ISSUE_CREATE_MUTATION: &str = r#"
mutation InboxIssueCreate($input: IssueCreateInput!) {
  issueCreate(input: $input) {
    success
    issue {
      id
      identifier
      number
      title
      url
      branchName
      priority
      updatedAt
      state { name type }
      team { id key name }
      project { id name }
      labels { nodes { name color } }
      assignee { name displayName avatarUrl }
    }
  }
}
"#;
const ISSUE_UPDATE_MUTATION: &str = r#"
mutation InboxIssueUpdate($id: String!, $input: IssueUpdateInput!) {
  issueUpdate(id: $id, input: $input) {
    success
    issue {
      id
      identifier
      number
      title
      url
      branchName
      priority
      updatedAt
      state { name type }
      team { id key name }
      project { id name }
      labels { nodes { name color } }
      assignee { name displayName avatarUrl }
    }
  }
}
"#;
const ISSUE_QUERY: &str = r#"
query InboxIssue($id: String!) {
  issue(id: $id) {
    description
    creator { name displayName avatarUrl }
    assignee { name displayName avatarUrl }
  }
}
"#;
const ISSUE_COMMENTS_QUERY: &str = r#"
query InboxIssueComments($id: String!) {
  issue(id: $id) {
    comments(first: 50) {
      pageInfo { hasNextPage }
      nodes {
        id
        body
        createdAt
        url
        user { name displayName avatarUrl }
        parent { id }
      }
    }
  }
}
"#;
const COMMENT_CREATE_MUTATION: &str = r#"
mutation InboxCommentCreate($input: CommentCreateInput!) {
  commentCreate(input: $input) {
    success
    comment { id url }
  }
}
"#;

fn issue_filter(assigned_to_me: bool, state: &str, team_ids: &[String]) -> Value {
    let mut filter = serde_json::Map::new();
    if assigned_to_me {
        filter.insert("assignee".into(), json!({ "isMe": { "eq": true } }));
    }
    let ids: Vec<String> = team_ids
        .iter()
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .collect();
    if !ids.is_empty() {
        filter.insert("team".into(), json!({ "id": { "in": ids } }));
    }
    if !state.trim().eq_ignore_ascii_case("all") {
        filter.insert(
            "state".into(),
            json!({ "type": { "nin": ["completed", "canceled"] } }),
        );
    }
    Value::Object(filter)
}

fn linear_authorization(token: &str) -> String {
    let trimmed = token.trim();
    trimmed
        .strip_prefix("Bearer ")
        .or_else(|| trimmed.strip_prefix("bearer "))
        .unwrap_or(trimmed)
        .trim()
        .to_string()
}

/// Run a query. It changes nothing, although GraphQL sends it as a POST.
fn graphql_with_token(token: &str, query: &str, variables: Value) -> Result<Value, String> {
    let payload = graphql_payload(query, variables)?;
    read_linear_response(
        HTTP.read(&[LINEAR_API, token], Body::Json(&payload), |agent| {
            linear_request(agent, token)
        }),
    )
}

fn graphql_mutation(token: &str, query: &str, variables: Value) -> Result<Value, String> {
    let payload = graphql_payload(query, variables)?;
    read_linear_response(HTTP.write(Body::Json(&payload), |agent| linear_request(agent, token)))
}

fn graphql_payload(query: &str, variables: Value) -> Result<String, String> {
    serde_json::to_string(&json!({ "query": query, "variables": variables }))
        .map_err(|error| error.to_string())
}

fn linear_request(agent: &ureq::Agent, token: &str) -> ureq::Request {
    agent
        .post(LINEAR_API)
        .set("Authorization", &linear_authorization(token))
}

fn read_linear_response(result: Result<ureq::Response, ureq::Error>) -> Result<Value, String> {
    let response = match result {
        Ok(response) => response,
        Err(ureq::Error::Status(401, _)) | Err(ureq::Error::Status(403, _)) => {
            return Err("Linear API key is invalid".into());
        }
        Err(ureq::Error::Status(status, response)) => {
            let body = response.into_string().unwrap_or_default();
            return Err(linear_http_error(status, &body));
        }
        Err(_) => return Err("Could not reach Linear".into()),
    };
    let status = response.status();
    let body = response
        .into_string()
        .map_err(|_| "Linear returned an unreadable response".to_string())?;
    if status == 401 || status == 403 {
        return Err("Linear API key is invalid".into());
    }
    if !(200..300).contains(&status) {
        return Err(linear_http_error(status, &body));
    }
    parse_graphql_data(&body)
}

fn linear_http_error(status: u16, body: &str) -> String {
    graphql_error_message(body).unwrap_or_else(|| format!("Linear request failed ({status})"))
}

fn parse_graphql_data(body: &str) -> Result<Value, String> {
    let parsed: Value =
        serde_json::from_str(body).map_err(|_| "Linear returned invalid JSON".to_string())?;
    if let Some(message) = graphql_error_message_from_value(&parsed) {
        if message.to_ascii_lowercase().contains("auth")
            || message.to_ascii_lowercase().contains("unauthor")
        {
            return Err("Linear API key is invalid".into());
        }
        return Err(message);
    }
    parsed
        .get("data")
        .cloned()
        .ok_or_else(|| "Linear returned no data".to_string())
}

fn graphql_error_message(body: &str) -> Option<String> {
    let parsed: Value = serde_json::from_str(body).ok()?;
    graphql_error_message_from_value(&parsed)
}

fn graphql_error_message_from_value(parsed: &Value) -> Option<String> {
    parsed
        .get("errors")
        .and_then(Value::as_array)
        .and_then(|errors| errors.first())
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .map(|message| message.trim().to_string())
        .filter(|message| !message.is_empty())
}

fn parse_linear_teams(data: &Value) -> Result<Vec<LinearTeam>, String> {
    let nodes = data
        .pointer("/teams/nodes")
        .and_then(Value::as_array)
        .ok_or_else(|| "Linear did not return teams".to_string())?;
    Ok(nodes
        .iter()
        .filter_map(|node| {
            let id = string_field(node, "id")?;
            let key = string_field(node, "key").unwrap_or_default();
            let name = string_field(node, "name").unwrap_or_else(|| key.clone());
            if id.is_empty() {
                return None;
            }
            Some(LinearTeam { id, key, name })
        })
        .collect())
}

fn parse_linear_issues(data: &Value) -> Result<Vec<LinearIssue>, String> {
    let nodes = data
        .pointer("/issues/nodes")
        .and_then(Value::as_array)
        .ok_or_else(|| "Linear did not return issues".to_string())?;
    Ok(nodes.iter().filter_map(parse_linear_issue).collect())
}

fn parse_linear_issue(node: &Value) -> Option<LinearIssue> {
    let id = string_field(node, "id")?;
    if id.is_empty() {
        return None;
    }
    let identifier = string_field(node, "identifier").unwrap_or_default();
    let number = node.get("number").and_then(Value::as_i64).unwrap_or(0);
    let team = node.get("team");
    let team_id = team
        .and_then(|value| string_field(value, "id"))
        .unwrap_or_default();
    let team_key = team
        .and_then(|value| string_field(value, "key"))
        .unwrap_or_default();
    let team_name = team
        .and_then(|value| string_field(value, "name"))
        .unwrap_or_else(|| team_key.clone());
    let project = node.get("project");
    let project_id = project
        .and_then(|value| string_field(value, "id"))
        .unwrap_or_default();
    let project_name = project
        .and_then(|value| string_field(value, "name"))
        .unwrap_or_default();
    let state = node.get("state");
    let branch_name = string_field(node, "branchName").filter(|b| !b.is_empty());
    let priority = node
        .get("priority")
        .and_then(Value::as_i64)
        .and_then(linear_priority_label)
        .map(str::to_string);
    Some(LinearIssue {
        provider: "linear".into(),
        kind: "linear".into(),
        id,
        identifier,
        number,
        title: string_field(node, "title").unwrap_or_default(),
        url: string_field(node, "url").unwrap_or_default(),
        state: state
            .and_then(|value| string_field(value, "name"))
            .unwrap_or_else(|| "Open".into()),
        state_type: state
            .and_then(|value| string_field(value, "type"))
            .unwrap_or_default(),
        updated_at: string_field(node, "updatedAt").unwrap_or_default(),
        labels: parse_labels(node),
        assignees: parse_assignees(node),
        draft: false,
        repo: team_key,
        team_id,
        team_name,
        project_id,
        project_name,
        project_path: String::new(),
        branch_name,
        priority,
    })
}

pub fn linear_priority_label(priority: i64) -> Option<&'static str> {
    match priority {
        1 => Some("Urgent"),
        2 => Some("High"),
        3 => Some("Medium"),
        4 => Some("Low"),
        _ => None,
    }
}

pub fn linear_priority_value(label_or_id: &str) -> i64 {
    match label_or_id.trim().to_ascii_lowercase().as_str() {
        "1" | "urgent" => 1,
        "2" | "high" => 2,
        "3" | "medium" => 3,
        "4" | "low" => 4,
        _ => 0,
    }
}

fn pick_started_state(states: &[LinearWorkflowState]) -> Option<&LinearWorkflowState> {
    states
        .iter()
        .find(|s| {
            s.state_type.eq_ignore_ascii_case("started")
                && s.name.to_ascii_lowercase().contains("progress")
        })
        .or_else(|| {
            states
                .iter()
                .find(|s| s.state_type.eq_ignore_ascii_case("started"))
        })
}

fn build_linear_create_input(
    team_id: &str,
    title: &str,
    description: &str,
    priority: Option<&str>,
    label_ids: &[String],
    assignee_id: Option<&str>,
) -> Result<Value, String> {
    let team_id = team_id.trim();
    if !valid_linear_id(team_id) {
        return Err("Missing Linear team".into());
    }
    let title = title.trim();
    if title.is_empty() {
        return Err("Issue title cannot be empty".into());
    }
    let mut input = serde_json::Map::new();
    input.insert("teamId".into(), json!(team_id));
    input.insert("title".into(), json!(title));
    if !description.trim().is_empty() {
        input.insert("description".into(), json!(description.trim()));
    }
    if let Some(p) = priority {
        let value = linear_priority_value(p);
        if value > 0 {
            input.insert("priority".into(), json!(value));
        }
    }
    let labels: Vec<&str> = label_ids
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .collect();
    if !labels.is_empty() {
        input.insert("labelIds".into(), json!(labels));
    }
    if let Some(assignee) = assignee_id.map(str::trim).filter(|s| !s.is_empty()) {
        input.insert("assigneeId".into(), json!(assignee));
    }
    Ok(Value::Object(input))
}

fn build_linear_update_input(
    state_id: Option<&str>,
    assignee_id: Option<Option<&str>>,
    priority: Option<Option<&str>>,
    label_ids: Option<&[String]>,
) -> Result<Value, String> {
    let mut input = serde_json::Map::new();
    if let Some(state) = state_id.map(str::trim).filter(|s| !s.is_empty()) {
        input.insert("stateId".into(), json!(state));
    }
    if let Some(assignee) = assignee_id {
        match assignee.map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => {
                input.insert("assigneeId".into(), json!(id));
            }
            None => {
                input.insert("assigneeId".into(), Value::Null);
            }
        }
    }
    if let Some(priority) = priority {
        let value = priority.map(linear_priority_value).unwrap_or(0);
        input.insert("priority".into(), json!(value));
    }
    if let Some(labels) = label_ids {
        let ids: Vec<&str> = labels
            .iter()
            .map(String::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .collect();
        input.insert("labelIds".into(), json!(ids));
    }
    if input.is_empty() {
        return Err("No Linear issue changes requested".into());
    }
    Ok(Value::Object(input))
}

fn parse_linear_issue_mutation(data: &Value, field: &str) -> Result<LinearIssue, String> {
    let payload = data
        .get(field)
        .ok_or_else(|| format!("Linear did not return {field}"))?;
    if !payload
        .get("success")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Err("Linear rejected the issue update".into());
    }
    let issue = payload
        .get("issue")
        .ok_or_else(|| "Linear did not return the updated issue".to_string())?;
    parse_linear_issue(issue).ok_or_else(|| "Could not parse Linear issue".into())
}

fn parse_linear_team_metadata(data: &Value) -> Result<LinearTeamMetadata, String> {
    let team = data
        .get("team")
        .ok_or_else(|| "Linear did not return team metadata".to_string())?;
    let states = team
        .pointer("/states/nodes")
        .and_then(Value::as_array)
        .map(|nodes| {
            nodes
                .iter()
                .filter_map(|n| {
                    let id = string_field(n, "id").filter(|s| !s.is_empty())?;
                    let name = string_field(n, "name").filter(|s| !s.is_empty())?;
                    let state_type = string_field(n, "type").unwrap_or_default();
                    Some(LinearWorkflowState {
                        id,
                        name,
                        state_type,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let members = team
        .pointer("/members/nodes")
        .and_then(Value::as_array)
        .map(|nodes| {
            nodes
                .iter()
                .filter_map(|n| {
                    let id = string_field(n, "id").filter(|s| !s.is_empty())?;
                    let display = string_field(n, "displayName").filter(|s| !s.is_empty());
                    let name = string_field(n, "name").filter(|s| !s.is_empty());
                    let login = display.clone().or_else(|| name.clone())?;
                    let full_name = name.unwrap_or_else(|| login.clone());
                    let avatar_url = string_field(n, "avatarUrl").unwrap_or_default();
                    Some(LinearMember {
                        id,
                        login,
                        name: full_name,
                        avatar_url,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let mut seen_labels = HashSet::new();
    let mut labels = Vec::new();
    for pointer in ["/team/labels/nodes", "/issueLabels/nodes"] {
        if let Some(nodes) = data.pointer(pointer).and_then(Value::as_array) {
            for n in nodes {
                let Some(id) = string_field(n, "id").filter(|s| !s.is_empty()) else {
                    continue;
                };
                let Some(name) = string_field(n, "name").filter(|s| !s.is_empty()) else {
                    continue;
                };
                if seen_labels.insert(id.clone()) {
                    labels.push(LinearTeamLabel {
                        id,
                        name,
                        color: string_field(n, "color")
                            .unwrap_or_default()
                            .trim_start_matches('#')
                            .to_string(),
                    });
                }
            }
        }
    }
    Ok(LinearTeamMetadata {
        states,
        members,
        labels,
    })
}

fn parse_linear_issue_details(data: &Value) -> Result<LinearIssueDetails, String> {
    let issue = data
        .get("issue")
        .ok_or_else(|| "Linear did not return that issue".to_string())?;
    let creator = person_fields(issue.get("creator"));
    let assignee = person_fields(issue.get("assignee"));
    let (author, author_avatar_url) = if creator.0.is_some() {
        creator
    } else {
        assignee
    };
    Ok(LinearIssueDetails {
        body: string_field(issue, "description").unwrap_or_default(),
        author: author.unwrap_or_default(),
        author_avatar_url,
    })
}

fn parse_linear_issue_thread(data: &Value) -> Result<LinearIssueThread, String> {
    let issue = data
        .get("issue")
        .ok_or_else(|| "Linear did not return that issue".to_string())?;
    let comments_field = issue
        .get("comments")
        .ok_or_else(|| "Linear did not return comments".to_string())?;
    let truncated = comments_field
        .pointer("/pageInfo/hasNextPage")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let nodes = comments_field
        .get("nodes")
        .and_then(Value::as_array)
        .ok_or_else(|| "Linear did not return comments".to_string())?;
    let rows: Vec<ParsedLinearComment> = nodes.iter().filter_map(parse_linear_comment).collect();
    Ok(LinearIssueThread {
        comments: nest_linear_comments(rows),
        truncated,
        review_decision: String::new(),
        base_ref_name: String::new(),
        head_ref_name: String::new(),
    })
}

struct ParsedLinearComment {
    id: String,
    parent_id: String,
    comment: LinearIssueComment,
}

fn parse_linear_comment(node: &Value) -> Option<ParsedLinearComment> {
    let id = string_field(node, "id").filter(|value| !value.is_empty())?;
    let (author, author_avatar_url) = person_fields(node.get("user"));
    let parent_id = node
        .get("parent")
        .and_then(|parent| string_field(parent, "id"))
        .unwrap_or_default();
    Some(ParsedLinearComment {
        id: id.clone(),
        parent_id,
        comment: LinearIssueComment {
            id,
            kind: "comment".into(),
            author: author.unwrap_or_default(),
            author_avatar_url,
            body: string_field(node, "body").unwrap_or_default(),
            created_at: string_field(node, "createdAt").unwrap_or_default(),
            url: string_field(node, "url").unwrap_or_default(),
            state: String::new(),
            path: String::new(),
            line: None,
            resolved: false,
            thread_id: String::new(),
            replies: Vec::new(),
        },
    })
}

fn nest_linear_comments(mut rows: Vec<ParsedLinearComment>) -> Vec<LinearIssueComment> {
    rows.sort_by(|left, right| left.comment.created_at.cmp(&right.comment.created_at));
    let ids: HashSet<String> = rows.iter().map(|row| row.id.clone()).collect();
    let mut parent_of = HashMap::new();
    for row in &rows {
        if !row.parent_id.is_empty() && ids.contains(&row.parent_id) {
            parent_of.insert(row.id.clone(), row.parent_id.clone());
        }
    }
    let mut top = Vec::new();
    let mut replies: HashMap<String, Vec<LinearIssueComment>> = HashMap::new();
    for row in rows {
        let root = linear_comment_root(&row.id, &parent_of);
        if root == row.id {
            top.push(row.comment);
        } else {
            replies.entry(root).or_default().push(row.comment);
        }
    }
    for comment in &mut top {
        if let Some(children) = replies.remove(&comment.id) {
            comment.replies = children;
        }
    }
    top
}

fn linear_comment_root(id: &str, parent_of: &HashMap<String, String>) -> String {
    let mut current = id.to_string();
    let mut seen = HashSet::new();
    while let Some(parent) = parent_of.get(&current) {
        if !seen.insert(current.clone()) {
            break;
        }
        current = parent.clone();
    }
    current
}

fn parse_linear_comment_create(data: &Value) -> Result<String, String> {
    let payload = data
        .get("commentCreate")
        .ok_or_else(|| "Linear did not return a comment".to_string())?;
    let success = payload
        .get("success")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !success {
        return Err("Could not post Linear comment".into());
    }
    Ok(payload
        .get("comment")
        .and_then(|comment| string_field(comment, "url"))
        .unwrap_or_default())
}

fn valid_linear_id(id: &str) -> bool {
    let id = id.trim();
    !id.is_empty()
        && id.len() < 128
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
}

fn parse_labels(node: &Value) -> Vec<LinearLabel> {
    node.pointer("/labels/nodes")
        .and_then(Value::as_array)
        .map(|nodes| {
            nodes
                .iter()
                .filter_map(|label| {
                    let name = string_field(label, "name")?;
                    let color = string_field(label, "color")
                        .unwrap_or_default()
                        .trim_start_matches('#')
                        .to_string();
                    Some(LinearLabel { name, color })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_assignees(node: &Value) -> Vec<LinearAssignee> {
    let (name, avatar_url) = person_fields(node.get("assignee"));
    name.map(|login| vec![LinearAssignee { login, avatar_url }])
        .unwrap_or_default()
}

fn person_fields(node: Option<&Value>) -> (Option<String>, String) {
    let Some(node) = node else {
        return (None, String::new());
    };
    (
        display_name(Some(node)),
        string_field(node, "avatarUrl").unwrap_or_default(),
    )
}

fn display_name(node: Option<&Value>) -> Option<String> {
    let node = node?;
    string_field(node, "displayName")
        .filter(|value| !value.is_empty())
        .or_else(|| string_field(node, "name"))
        .filter(|value| !value.is_empty())
}

fn string_field(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(|text| text.trim().to_string())
}

fn token_path(app: &Path) -> Result<PathBuf, String> {
    Ok(app.join("linear-token"))
}

fn read_token(app: &Path) -> Result<Option<String>, String> {
    let path = token_path(app)?;
    match fs::read_to_string(&path) {
        Ok(raw) => {
            let token = raw.trim().to_string();
            if token.is_empty() {
                Ok(None)
            } else {
                Ok(Some(token))
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

fn require_token(app: &Path) -> Result<String, String> {
    read_token(app)?.ok_or_else(|| "Connect Linear in Settings".to_string())
}

fn write_token(app: &Path, token: &str) -> Result<(), String> {
    let path = token_path(app)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    write_secret_file(&path, token)
}

fn delete_token(app: &Path) -> Result<(), String> {
    let path = token_path(app)?;
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

fn write_secret_file(path: &std::path::Path, token: &str) -> Result<(), String> {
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
        file.write_all(token.as_bytes())
            .map_err(|error| error.to_string())?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        fs::write(path, token).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_linear_issue_branch_name_and_priority() {
        let data = json!({
            "issues": {
                "nodes": [{
                    "id": "issue-1",
                    "identifier": "ENG-123",
                    "number": 123,
                    "title": "Add worktree launch",
                    "url": "https://linear.app/acme/issue/ENG-123",
                    "branchName": "eng-123-add-worktree-launch",
                    "priority": 2,
                    "updatedAt": "2027-01-01T00:00:00Z",
                    "state": { "name": "Todo", "type": "unstarted" },
                    "team": { "id": "team-1", "key": "ENG", "name": "Engineering" },
                    "labels": { "nodes": [] },
                    "assignee": null
                }]
            }
        });
        let issues = parse_linear_issues(&data).unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(
            issues[0].branch_name.as_deref(),
            Some("eng-123-add-worktree-launch")
        );
        assert_eq!(issues[0].priority.as_deref(), Some("High"));
    }

    #[test]
    fn builds_linear_create_and_update_inputs_and_picks_started_state() {
        let create = build_linear_create_input(
            "team-1",
            "Ship feature",
            "Details",
            Some("Urgent"),
            &["lbl-1".into()],
            Some("usr-1"),
        )
        .unwrap();
        assert_eq!(create["teamId"], "team-1");
        assert_eq!(create["title"], "Ship feature");
        assert_eq!(create["priority"], 1);
        assert_eq!(create["labelIds"], json!(["lbl-1"]));
        assert_eq!(create["assigneeId"], "usr-1");

        let update = build_linear_update_input(
            Some("state-2"),
            Some(None),
            Some(Some("Low")),
            Some(&["lbl-2".into()]),
        )
        .unwrap();
        assert_eq!(update["stateId"], "state-2");
        assert!(update["assigneeId"].is_null());
        assert_eq!(update["priority"], 4);
        assert_eq!(update["labelIds"], json!(["lbl-2"]));

        let states = vec![
            LinearWorkflowState {
                id: "s1".into(),
                name: "Todo".into(),
                state_type: "unstarted".into(),
            },
            LinearWorkflowState {
                id: "s2".into(),
                name: "In Review".into(),
                state_type: "started".into(),
            },
            LinearWorkflowState {
                id: "s3".into(),
                name: "In Progress".into(),
                state_type: "started".into(),
            },
        ];
        assert_eq!(pick_started_state(&states).unwrap().id, "s3");
    }
}
