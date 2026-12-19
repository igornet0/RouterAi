//! Workflow listing, inspection and enable/disable.
//!
//! * `GET /repos/{o}/{r}/actions/workflows` — list;
//! * `GET /repos/{o}/{r}/actions/workflows/{workflow_id}` — view;
//! * `PUT /repos/{o}/{r}/actions/workflows/{workflow_id}/enable` — enable;
//! * `PUT /repos/{o}/{r}/actions/workflows/{workflow_id}/disable` — disable.
//!
//! GitHub's list endpoint does not include trigger events, so each workflow
//! is enriched with the `on:` section of its YAML file read via the contents
//! API (`GET /repos/{o}/{r}/contents/{path}`) — best effort: a missing file or
//! decode error simply leaves `events` empty.

use serde_json::Value;

use crate::github::error::GitHubError;
use crate::github::repo::GitHubRepository;

use super::types::{
    workflow_matches, ActionsWorkflowDetailJson, ActionsWorkflowJson, ActionsWorkflowStateJson,
    GhWorkflow, GhWorkflowRun, GhWorkflowsResponse,
};
use super::ActionsService;

/// Parse the trigger event names out of a workflow `on:` value.
///
/// GitHub allows `on: push`, `on: [push, pull_request]`, or
/// `on: { push: { branches: [...] }, workflow_dispatch: null }`.
pub fn parse_workflow_events(on: &Value) -> Vec<String> {
    let mut events = Vec::new();
    match on {
        Value::String(s) => {
            if !s.trim().is_empty() {
                events.push(s.trim().to_string());
            }
        }
        Value::Array(items) => {
            for item in items {
                if let Some(s) = item.as_str() {
                    if !s.trim().is_empty() {
                        events.push(s.trim().to_string());
                    }
                }
            }
        }
        Value::Object(map) => {
            for key in map.keys() {
                if !key.trim().is_empty() {
                    events.push(key.trim().to_string());
                }
            }
        }
        _ => {}
    }
    events
}

/// Extract the `on:` section of a workflow YAML value (parsed by serde_yaml
/// or a TOML-ish fallback). Also accepts `true` as the YAML key `on` (YAML
/// 1.1 booleans) — serde_yaml 0.9 keeps `on` as a string key, but a quoted
/// key is handled too.
pub fn workflow_events_from_file(file: &Value) -> Vec<String> {
    let on = file
        .get("on")
        .or_else(|| file.get("\"on\""))
        .or_else(|| file.get("true"));
    match on {
        Some(v) => parse_workflow_events(v),
        None => Vec::new(),
    }
}

/// Minimal YAML reader for the subset of a GitHub workflow file that matters
/// here: top-level keys and the `on:` section (string, flow list, block list
/// or mapping). No external YAML dependency is pulled in.
pub fn parse_workflow_yaml(text: &str) -> Value {
    let mut root = serde_json::Map::new();
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            i += 1;
            continue;
        }
        if line_indent(line) != 0 {
            i += 1;
            continue;
        }
        let Some((key, rest)) = trimmed.split_once(':') else {
            i += 1;
            continue;
        };
        let key = key.trim().trim_matches(|c| c == '"' || c == '\'');
        let rest = rest.trim();
        if key == "on" {
            // Collect the indented block under `on:`.
            let mut block: Vec<&str> = Vec::new();
            i += 1;
            while i < lines.len() {
                let l = lines[i];
                if l.trim().is_empty() || l.trim_start().starts_with('#') {
                    i += 1;
                    continue;
                }
                if line_indent(l) == 0 {
                    break;
                }
                block.push(l);
                i += 1;
            }
            let normalized = normalize_block(&block);
            root.insert("on".into(), parse_on_value(rest, &normalized));
            continue;
        }
        if !rest.is_empty() {
            root.insert(key.to_string(), Value::String(rest.to_string()));
            i += 1;
        } else {
            i += 1;
            while i < lines.len() {
                let l = lines[i];
                if l.trim().is_empty() || l.trim_start().starts_with('#') {
                    i += 1;
                    continue;
                }
                if line_indent(l) == 0 {
                    break;
                }
                i += 1;
            }
        }
    }
    Value::Object(root)
}

fn line_indent(line: &str) -> usize {
    line.bytes().take_while(|b| *b == b' ').count()
}

/// Strip the block's common leading indentation while keeping the relative
/// indentation of nested lines (so recursive parsing can see the structure).
fn normalize_block<'a>(block: &[&'a str]) -> Vec<&'a str> {
    let base = block
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| line_indent(l))
        .min()
        .unwrap_or(0);
    block
        .iter()
        .map(|l| {
            let cut = line_indent(l).min(base);
            l[cut..].trim_end()
        })
        .filter(|l| !l.trim().is_empty())
        .collect()
}

fn parse_on_value(rest: &str, block: &[&str]) -> Value {
    let rest = rest.trim();
    if !rest.is_empty() {
        if let Some(inner) = rest.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            let items: Vec<Value> = inner
                .split(',')
                .map(|s| s.trim().trim_matches(|c| c == '"' || c == '\''))
                .filter(|s| !s.is_empty())
                .map(|s| Value::String(s.to_string()))
                .collect();
            return Value::Array(items);
        }
        if let Some(inner) = rest.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
            let mut map = serde_json::Map::new();
            for part in inner.split(',') {
                if let Some((k, _)) = part.split_once(':') {
                    map.insert(
                        k.trim().trim_matches(|c| c == '"' || c == '\'').to_string(),
                        Value::Null,
                    );
                }
            }
            return Value::Object(map);
        }
        return Value::String(rest.trim_matches(|c| c == '"' || c == '\'').to_string());
    }
    // Block form: list items (`- push`) or a mapping (`push:`, with nested
    // blocks such as `workflow_dispatch.inputs`).
    if let Some(first) = block.first() {
        if first.starts_with('-') {
            let list: Vec<Value> = block
                .iter()
                .filter_map(|l| l.strip_prefix('-'))
                .map(|s| s.trim().trim_matches(|c| c == '"' || c == '\''))
                .filter(|s| !s.is_empty())
                .map(|s| Value::String(s.to_string()))
                .collect();
            return Value::Array(list);
        }
    }
    parse_block_mapping(block)
}

/// Parse a mapping block with arbitrary nesting: a `key:` line opens a child
/// block made of the following lines with greater indentation, a `key: value`
/// line stores a scalar, and `- item` lines build a list.
fn parse_block_mapping(lines: &[&str]) -> Value {
    let mut map = serde_json::Map::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            i += 1;
            continue;
        }
        if trimmed.starts_with('-') {
            // A list directly under the mapping (rare in `on:`); ignore here,
            // list items are handled by the caller's scalar/list logic.
            i += 1;
            continue;
        }
        let Some((key, rest)) = trimmed.split_once(':') else {
            i += 1;
            continue;
        };
        let key = key
            .trim()
            .trim_matches(|c| c == '"' || c == '\'')
            .to_string();
        let rest = rest.trim();
        let child_indent = line.len() - line.trim_start().len();
        i += 1;
        if !rest.is_empty() {
            map.insert(key, scalar_value(rest));
            continue;
        }
        // Collect the child block: lines more indented than this key.
        let start = i;
        let mut end = i;
        while end < lines.len() {
            let l = lines[end];
            if l.trim().is_empty() {
                end += 1;
                continue;
            }
            let ind = l.len() - l.trim_start().len();
            if ind <= child_indent {
                break;
            }
            end += 1;
        }
        let child = normalize_block(&lines[start..end]);
        i = end;
        if child.is_empty() {
            map.insert(key, Value::Null);
        } else if child.iter().all(|l| l.starts_with('-')) {
            let list: Vec<Value> = child
                .iter()
                .filter_map(|l| l.strip_prefix('-'))
                .map(|s| s.trim().trim_matches(|c| c == '"' || c == '\''))
                .filter(|s| !s.is_empty())
                .map(|s| Value::String(s.to_string()))
                .collect();
            map.insert(key, Value::Array(list));
        } else {
            map.insert(key, parse_block_mapping(&child));
        }
    }
    Value::Object(map)
}

fn scalar_value(raw: &str) -> Value {
    let s = raw.trim();
    if let Some(inner) = s.strip_prefix('[').and_then(|x| x.strip_suffix(']')) {
        let items: Vec<Value> = inner
            .split(',')
            .map(|x| x.trim().trim_matches(|c| c == '"' || c == '\''))
            .filter(|x| !x.is_empty())
            .map(|x| Value::String(x.to_string()))
            .collect();
        return Value::Array(items);
    }
    if s.eq_ignore_ascii_case("true") {
        return Value::Bool(true);
    }
    if s.eq_ignore_ascii_case("false") {
        return Value::Bool(false);
    }
    if let Ok(n) = s.parse::<i64>() {
        return Value::Number(n.into());
    }
    Value::String(s.trim_matches(|c| c == '"' || c == '\'').to_string())
}

fn workflow_file_name(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_string()
}

fn workflow_to_json(
    w: &GhWorkflow,
    events: Vec<String>,
    last: Option<&GhWorkflowRun>,
) -> ActionsWorkflowJson {
    let state = w.state.trim().to_ascii_lowercase();
    let enabled = state == "active" || state.is_empty();
    let url = w
        .html_url
        .clone()
        .or_else(|| w.url.clone())
        .unwrap_or_default();
    ActionsWorkflowJson {
        id: w.id,
        name: w.name.clone(),
        path: w.path.clone(),
        file: workflow_file_name(&w.path),
        state: if state.is_empty() {
            "active".into()
        } else {
            state
        },
        enabled,
        events,
        created_at: w.created_at.clone(),
        updated_at: w.updated_at.clone(),
        last_run_at: last.and_then(|r| r.updated_at.clone().or_else(|| r.created_at.clone())),
        last_run_id: last.map(|r| r.id),
        url,
    }
}

impl ActionsService {
    /// Best-effort workflow YAML lookup via the contents API.
    async fn fetch_workflow_yaml(&self, repo: &GitHubRepository, path: &str) -> Option<Value> {
        let path = path.trim().trim_start_matches('/');
        if path.is_empty() {
            return None;
        }
        // `GET /repos/{o}/{r}/contents/{path}` returns base64 content.
        let url = self.repo_path(repo, &format!("/contents/{path}"));
        let body: Value = self
            .client
            .get_json(&url, &[("ref".to_string(), "HEAD".to_string())])
            .await
            .ok()?;
        let encoded = body.get("content")?.as_str()?;
        let cleaned: String = encoded.chars().filter(|c| !c.is_whitespace()).collect();
        let bytes = base64_decode(&cleaned)?;
        let text = String::from_utf8(bytes).ok()?;
        Some(parse_workflow_yaml(&text))
    }

    /// Most recent run per workflow ID (best effort, for "last activity").
    async fn latest_runs_by_workflow(
        &self,
        repo: &GitHubRepository,
    ) -> std::collections::HashMap<u64, GhWorkflowRun> {
        let mut out: std::collections::HashMap<u64, GhWorkflowRun> =
            std::collections::HashMap::new();
        let path = self.repo_path(repo, "/actions/runs");
        let query = vec![("per_page".to_string(), "100".to_string())];
        if let Ok(runs) = self
            .client
            .get_paginated_objects::<super::types::GhWorkflowRunsResponse, GhWorkflowRun>(
                &path,
                &query,
                None,
                |p| p.workflow_runs,
            )
            .await
        {
            for run in runs {
                if let Some(wid) = run.workflow_id {
                    out.entry(wid).or_insert(run);
                }
            }
        }
        out
    }

    /// List workflows (enriched with events and last activity).
    pub async fn list_workflows(
        &self,
        repo: &GitHubRepository,
    ) -> Result<Vec<ActionsWorkflowJson>, GitHubError> {
        let path = self.repo_path(repo, "/actions/workflows");
        let resp: GhWorkflowsResponse = self
            .client
            .get_json(&path, &[("per_page".into(), "100".into())])
            .await?;
        let latest = self.latest_runs_by_workflow(repo).await;
        let mut items = Vec::with_capacity(resp.workflows.len());
        for w in &resp.workflows {
            let events = self
                .fetch_workflow_yaml(repo, &w.path)
                .await
                .map(|f| workflow_events_from_file(&f))
                .unwrap_or_default();
            items.push(workflow_to_json(w, events, latest.get(&w.id)));
        }
        Ok(items)
    }

    /// Resolve a workflow reference (`ci.yml`, full path, numeric ID, or
    /// name) to its raw GitHub workflow object.
    pub async fn resolve_workflow(
        &self,
        repo: &GitHubRepository,
        reference: &str,
    ) -> Result<GhWorkflow, GitHubError> {
        let r = reference.trim();
        if r.is_empty() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "workflow reference is required (file name, path or numeric ID)".into(),
            });
        }
        // Numeric ID → direct lookup (404 maps to NotFound).
        if let Ok(id) = r.parse::<u64>() {
            return self.workflow_by_id(repo, id).await;
        }
        let path = self.repo_path(repo, "/actions/workflows");
        let resp: GhWorkflowsResponse = self
            .client
            .get_json(&path, &[("per_page".into(), "100".into())])
            .await?;
        resp.workflows
            .into_iter()
            .find(|w| workflow_matches(w, r))
            .ok_or_else(|| GitHubError::NotFound {
                status: 404,
                message: format!("workflow {r:?} not found in {}", repo.full_name()),
            })
    }

    async fn workflow_by_id(
        &self,
        repo: &GitHubRepository,
        id: u64,
    ) -> Result<GhWorkflow, GitHubError> {
        let path = self.repo_path(repo, &format!("/actions/workflows/{id}"));
        self.client.get_json(&path, &[]).await
    }

    /// View a single workflow with events and last activity.
    pub async fn view_workflow(
        &self,
        repo: &GitHubRepository,
        reference: &str,
    ) -> Result<ActionsWorkflowDetailJson, GitHubError> {
        let w = self.resolve_workflow(repo, reference).await?;
        let events = self
            .fetch_workflow_yaml(repo, &w.path)
            .await
            .map(|f| workflow_events_from_file(&f))
            .unwrap_or_default();
        let latest = self.latest_runs_by_workflow(repo).await;
        let item = workflow_to_json(&w, events, latest.get(&w.id));
        Ok(ActionsWorkflowDetailJson {
            repository: repo.full_name(),
            workflow: item,
        })
    }

    async fn set_enabled(
        &self,
        repo: &GitHubRepository,
        reference: &str,
        enable: bool,
    ) -> Result<ActionsWorkflowStateJson, GitHubError> {
        let w = self.resolve_workflow(repo, reference).await?;
        let verb = if enable { "enable" } else { "disable" };
        let path = self.repo_path(repo, &format!("/actions/workflows/{}/{}", w.id, verb));
        // GitHub returns 204 No Content on success.
        self.client
            .send_no_content(reqwest::Method::PUT, &path)
            .await?;
        // Re-read the workflow so the returned state is GitHub's, not ours.
        // The mutation has already succeeded; a failed re-read is surfaced as
        // an error rather than silently returning a guessed state.
        let refreshed = self.workflow_by_id(repo, w.id).await?;
        let events = self
            .fetch_workflow_yaml(repo, &refreshed.path)
            .await
            .map(|f| workflow_events_from_file(&f))
            .unwrap_or_default();
        let latest = self.latest_runs_by_workflow(repo).await;
        let item = workflow_to_json(&refreshed, events, latest.get(&refreshed.id));
        Ok(ActionsWorkflowStateJson {
            repository: repo.full_name(),
            action: verb.to_string(),
            workflow: item,
            message: Some(format!(
                "workflow {} {verb}d",
                w.path.rsplit('/').next().unwrap_or(&w.path)
            )),
        })
    }

    /// Enable a workflow (`PUT /actions/workflows/{id}/enable`).
    pub async fn enable_workflow(
        &self,
        repo: &GitHubRepository,
        reference: &str,
    ) -> Result<ActionsWorkflowStateJson, GitHubError> {
        self.set_enabled(repo, reference, true).await
    }

    /// Disable a workflow (`PUT /actions/workflows/{id}/disable`).
    pub async fn disable_workflow(
        &self,
        repo: &GitHubRepository,
        reference: &str,
    ) -> Result<ActionsWorkflowStateJson, GitHubError> {
        self.set_enabled(repo, reference, false).await
    }

    /// Raw YAML of a workflow file (used by `run trigger` for inputs and by
    /// tests); returns `None` when the contents API has no inline content
    /// (e.g. files > 1 MiB).
    pub async fn workflow_yaml(&self, repo: &GitHubRepository, path: &str) -> Option<Value> {
        self.fetch_workflow_yaml(repo, path).await
    }
}

/// Minimal standard base64 decoder (no extra dependency).
pub(crate) fn base64_decode(input: &str) -> Option<Vec<u8>> {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut lookup = [255u8; 256];
    for (i, b) in TABLE.iter().enumerate() {
        lookup[*b as usize] = i as u8;
    }
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u32;
    for byte in input.bytes() {
        if byte == b'=' {
            break;
        }
        let v = lookup[byte as usize];
        if v == 255 {
            return None;
        }
        buf = (buf << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn events_from_string_array_and_map() {
        assert_eq!(parse_workflow_events(&json!("push")), vec!["push"]);
        assert_eq!(
            parse_workflow_events(&json!(["push", "pull_request"])),
            vec!["push", "pull_request"]
        );
        let map = json!({ "push": { "branches": ["main"] }, "workflow_dispatch": null });
        let mut events = parse_workflow_events(&map);
        events.sort();
        assert_eq!(events, vec!["push", "workflow_dispatch"]);
    }

    #[test]
    fn events_from_file_reads_on_section() {
        let file = json!({ "name": "CI", "on": ["push", "workflow_dispatch"] });
        assert_eq!(
            workflow_events_from_file(&file),
            vec!["push", "workflow_dispatch"]
        );
        assert!(workflow_events_from_file(&json!({ "name": "x" })).is_empty());
    }

    #[test]
    fn base64_decode_roundtrip() {
        assert_eq!(base64_decode("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(base64_decode("").unwrap(), b"");
        assert!(base64_decode("!!").is_none());
    }
}
