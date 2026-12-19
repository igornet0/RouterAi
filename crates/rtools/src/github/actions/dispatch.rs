//! Manual `workflow_dispatch` trigger with input validation.
//!
//! * `GET /repos/{o}/{r}/contents/{path}` — workflow YAML (to discover the
//!   `workflow_dispatch.inputs` schema: required, type, options, default);
//! * `GET /repos/{o}/{r}/git/ref/heads/{branch}` and `.../tags/{tag}` — check
//!   that the requested ref exists before dispatching;
//! * `POST /repos/{o}/{r}/actions/workflows/{workflow_id}/dispatches` —
//!   dispatch (`{ "ref", "inputs" }`), GitHub answers `204 No Content`.
//!
//! Never pushes and never edits workflow files.

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};

use crate::github::error::GitHubError;
use crate::github::issue::urlencode_path_segment;
use crate::github::repo::GitHubRepository;

use super::types::{ActionsDispatchJson, GhWorkflow};
use super::ActionsService;

/// Supported `workflow_dispatch` input types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DispatchInputKind {
    #[default]
    String,
    Choice,
    Boolean,
    Number,
    Environment,
}

impl DispatchInputKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Choice => "choice",
            Self::Boolean => "boolean",
            Self::Number => "number",
            Self::Environment => "environment",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "choice" => Self::Choice,
            "boolean" => Self::Boolean,
            "number" => Self::Number,
            "environment" => Self::Environment,
            _ => Self::String,
        }
    }
}

/// One declared `workflow_dispatch` input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowInputSpec {
    pub name: String,
    pub description: Option<String>,
    pub required: bool,
    pub default: Option<String>,
    pub kind: DispatchInputKind,
    pub options: Vec<String>,
}

/// A value supplied for a dispatch input (already validated / typed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchInput {
    pub name: String,
    pub value: String,
}

/// Options for `run trigger`.
#[derive(Debug, Clone, Default)]
pub struct DispatchOptions {
    /// Branch or tag name to run the workflow on.
    pub ref_name: String,
    /// Raw `--input key=value` pairs, validated against the workflow schema.
    pub inputs: BTreeMap<String, String>,
}

/// Extract the `workflow_dispatch` input specs from a parsed workflow YAML.
pub fn workflow_dispatch_inputs(workflow_yaml: &Value) -> Option<Vec<WorkflowInputSpec>> {
    let on = workflow_yaml.get("on")?;
    let map = on.as_object()?;
    let dispatch = map.get("workflow_dispatch")?;
    let inputs = dispatch.get("inputs").and_then(|v| v.as_object())?;
    let mut specs = Vec::new();
    for (name, def) in inputs {
        let def = def.as_object();
        let description = def
            .and_then(|d| d.get("description"))
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let required = def
            .and_then(|d| d.get("required"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let kind = def
            .and_then(|d| d.get("type"))
            .and_then(|v| v.as_str())
            .map(DispatchInputKind::parse)
            .unwrap_or_default();
        let options = def
            .and_then(|d| d.get("options"))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| {
                        v.as_str()
                            .map(str::to_string)
                            .or_else(|| v.as_number().map(|n| n.to_string()))
                            .or_else(|| v.as_bool().map(|b| b.to_string()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let default = def.and_then(|d| d.get("default")).and_then(|v| match v {
            Value::String(s) => Some(s.clone()),
            Value::Bool(b) => Some(b.to_string()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        });
        specs.push(WorkflowInputSpec {
            name: name.clone(),
            description,
            required,
            default,
            kind,
            options,
        });
    }
    Some(specs)
}

/// Whether a workflow YAML declares the `workflow_dispatch` trigger at all.
pub fn has_workflow_dispatch(workflow_yaml: &Value) -> bool {
    workflow_yaml
        .get("on")
        .and_then(|v| match v {
            Value::String(s) => Some(s == "workflow_dispatch"),
            Value::Array(arr) => Some(arr.iter().any(|x| x.as_str() == Some("workflow_dispatch"))),
            Value::Object(map) => Some(map.contains_key("workflow_dispatch")),
            _ => None,
        })
        .unwrap_or(false)
}

/// Parse `--input key=value` pairs.
pub fn parse_input_pairs(pairs: &[String]) -> Result<BTreeMap<String, String>, GitHubError> {
    let mut out = BTreeMap::new();
    for pair in pairs {
        let Some((key, value)) = pair.split_once('=') else {
            return Err(GitHubError::Validation {
                status: 0,
                message: format!("invalid --input {pair:?}; expected key=value"),
            });
        };
        let key = key.trim();
        if key.is_empty() {
            return Err(GitHubError::Validation {
                status: 0,
                message: format!("invalid --input {pair:?}; key must not be empty"),
            });
        }
        out.insert(key.to_string(), value.to_string());
    }
    Ok(out)
}

/// Validate supplied inputs against the workflow schema and produce the
/// typed JSON object GitHub expects (booleans → bool, numbers → number).
pub fn validate_dispatch_inputs(
    specs: &[WorkflowInputSpec],
    supplied: &BTreeMap<String, String>,
) -> Result<(Map<String, Value>, Vec<String>), GitHubError> {
    let mut out = Map::new();
    let mut warnings = Vec::new();
    // Unknown inputs: GitHub rejects them; fail early with the list of
    // available inputs.
    for key in supplied.keys() {
        if !specs.iter().any(|s| &s.name == key) {
            let available: Vec<&str> = specs.iter().map(|s| s.name.as_str()).collect();
            return Err(GitHubError::Validation {
                status: 0,
                message: format!(
                    "unknown workflow input {key:?}; available inputs: {}",
                    if available.is_empty() {
                        "(none)".to_string()
                    } else {
                        available.join(", ")
                    }
                ),
            });
        }
    }
    for spec in specs {
        // Optional inputs the user did not pass are left to GitHub's
        // defaults (GitHub applies them when the `inputs` object omits the
        // key). Required inputs fall back to a declared default if present.
        let raw = supplied.get(&spec.name).cloned().or_else(|| {
            if spec.required {
                spec.default.clone()
            } else {
                None
            }
        });
        let Some(raw) = raw else {
            if spec.required {
                return Err(GitHubError::Validation {
                    status: 0,
                    message: format!(
                        "missing required workflow input {:?} (type: {}); pass --input {}=<value>",
                        spec.name,
                        spec.kind.as_str(),
                        spec.name
                    ),
                });
            }
            continue;
        };
        if spec.required && raw.trim().is_empty() && !supplied.contains_key(&spec.name) {
            return Err(GitHubError::Validation {
                status: 0,
                message: format!("missing required workflow input {:?}", spec.name),
            });
        }
        match spec.kind {
            DispatchInputKind::String => {
                out.insert(spec.name.clone(), Value::String(raw));
            }
            DispatchInputKind::Environment => {
                out.insert(spec.name.clone(), Value::String(raw));
            }
            DispatchInputKind::Choice => {
                if !spec.options.is_empty() && !spec.options.iter().any(|o| o == &raw) {
                    return Err(GitHubError::Validation {
                        status: 0,
                        message: format!(
                            "invalid value {raw:?} for input {:?}; allowed: {}",
                            spec.name,
                            spec.options.join(", ")
                        ),
                    });
                }
                out.insert(spec.name.clone(), Value::String(raw));
            }
            DispatchInputKind::Boolean => {
                let lower = raw.trim().to_ascii_lowercase();
                let b = match lower.as_str() {
                    "true" | "1" | "yes" => true,
                    "false" | "0" | "no" => false,
                    _ => {
                        return Err(GitHubError::Validation {
                            status: 0,
                            message: format!(
                            "invalid boolean value {raw:?} for input {:?}; expected true or false",
                            spec.name
                        ),
                        })
                    }
                };
                out.insert(spec.name.clone(), Value::Bool(b));
            }
            DispatchInputKind::Number => {
                let trimmed = raw.trim();
                let v: Value = if let Ok(i) = trimmed.parse::<i64>() {
                    json!(i)
                } else if let Ok(f) = trimmed.parse::<f64>() {
                    if !f.is_finite() {
                        return Err(GitHubError::Validation {
                            status: 0,
                            message: format!(
                                "invalid number value {raw:?} for input {:?}",
                                spec.name
                            ),
                        });
                    }
                    json!(f)
                } else {
                    return Err(GitHubError::Validation {
                        status: 0,
                        message: format!(
                            "invalid number value {raw:?} for input {:?}; expected a number",
                            spec.name
                        ),
                    });
                };
                out.insert(spec.name.clone(), v);
            }
        }
    }
    // Optional inputs the user did not pass are left to GitHub's defaults.
    for key in supplied.keys() {
        if let Some(spec) = specs.iter().find(|s| &s.name == key) {
            if spec.kind == DispatchInputKind::Environment && spec.options.is_empty() {
                warnings.push(format!(
                    "input {:?} is an environment name; GitHub validates it against the repository environments",
                    spec.name
                ));
            }
        }
    }
    Ok((out, warnings))
}

impl ActionsService {
    /// Discover the `workflow_dispatch` inputs of a workflow (best effort;
    /// `None` when the YAML is unavailable).
    pub async fn dispatch_inputs(
        &self,
        repo: &GitHubRepository,
        workflow: &GhWorkflow,
    ) -> Option<Vec<WorkflowInputSpec>> {
        let yaml = self.workflow_yaml(repo, &workflow.path).await?;
        workflow_dispatch_inputs(&yaml)
    }

    /// Whether the ref (branch or tag) exists on the remote. Returns `None`
    /// when it cannot be determined (best effort).
    pub async fn ref_exists(&self, repo: &GitHubRepository, ref_name: &str) -> Option<bool> {
        let name = ref_name.trim();
        if name.is_empty() {
            return Some(false);
        }
        // Full refs (`refs/heads/x`, `refs/tags/x`) are accepted as-is.
        if let Some(rest) = name.strip_prefix("refs/heads/") {
            return self.git_ref_exists(repo, "heads", rest).await;
        }
        if let Some(rest) = name.strip_prefix("refs/tags/") {
            return self.git_ref_exists(repo, "tags", rest).await;
        }
        // Branch first, then tag.
        match self.git_ref_exists(repo, "heads", name).await {
            Some(true) => Some(true),
            Some(false) => self.git_ref_exists(repo, "tags", name).await,
            None => None,
        }
    }

    async fn git_ref_exists(
        &self,
        repo: &GitHubRepository,
        kind: &str,
        name: &str,
    ) -> Option<bool> {
        let encoded = urlencode_path_segment(name);
        let path = self.repo_path(repo, &format!("/git/ref/{kind}/{encoded}"));
        match self.client.get_json::<Value>(&path, &[]).await {
            Ok(_) => Some(true),
            Err(GitHubError::NotFound { .. }) => Some(false),
            Err(_) => None,
        }
    }

    /// Trigger `workflow_dispatch` on a workflow.
    ///
    /// Validates the ref exists, validates inputs against the workflow's
    /// `workflow_dispatch.inputs` schema (required, choice options, boolean /
    /// number types), and only then sends
    /// `POST /actions/workflows/{id}/dispatches`. A workflow without the
    /// `workflow_dispatch` trigger is rejected before any POST.
    pub async fn trigger_workflow(
        &self,
        repo: &GitHubRepository,
        workflow_ref: &str,
        options: &DispatchOptions,
    ) -> Result<ActionsDispatchJson, GitHubError> {
        let ref_name = options.ref_name.trim();
        if ref_name.is_empty() {
            return Err(GitHubError::Validation {
                status: 0,
                message: "missing --ref <branch|tag>; workflow_dispatch requires a ref".into(),
            });
        }
        let workflow = self.resolve_workflow(repo, workflow_ref).await?;
        let yaml = self.workflow_yaml(repo, &workflow.path).await;
        match &yaml {
            Some(y) if !has_workflow_dispatch(y) => {
                return Err(GitHubError::Validation {
                    status: 0,
                    message: format!(
                        "workflow {} does not declare the `workflow_dispatch` trigger; add `on: workflow_dispatch` to the workflow file (rtools does not edit workflow files)",
                        workflow.path
                    ),
                });
            }
            None => {
                // No contents access (e.g. fine-grained token without
                // contents:read): fall back to GitHub's own validation.
            }
            Some(_) => {}
        }
        // Ref must exist on the remote: a typo would otherwise dispatch nothing
        // or fail later with an opaque 422.
        if self.ref_exists(repo, ref_name).await == Some(false) {
            return Err(GitHubError::Validation {
                status: 0,
                message: format!(
                    "ref {ref_name:?} does not exist in {}; choose an existing branch or tag",
                    repo.full_name()
                ),
            });
        }
        let specs = yaml
            .as_ref()
            .and_then(workflow_dispatch_inputs)
            .unwrap_or_default();
        let (inputs, warnings) = validate_dispatch_inputs(&specs, &options.inputs)?;

        let path = self.repo_path(
            repo,
            &format!("/actions/workflows/{}/dispatches", workflow.id),
        );
        let mut body = Map::new();
        body.insert("ref".into(), Value::String(ref_name.to_string()));
        if !inputs.is_empty() {
            body.insert("inputs".into(), Value::Object(inputs.clone()));
        }
        // 204 No Content on success.
        self.client
            .send_with_body(reqwest::Method::POST, &path, &body)
            .await?;
        // GitHub accepts the dispatch asynchronously; `send_no_content`
        // returns Ok only for 2xx, so `dispatched` is true here.
        let message = if warnings.is_empty() {
            Some(format!(
                "workflow {} dispatched on ref {ref_name}; a new run appears shortly",
                workflow.path.rsplit('/').next().unwrap_or(&workflow.path)
            ))
        } else {
            Some(format!(
                "workflow {} dispatched on ref {ref_name}; {}",
                workflow.path.rsplit('/').next().unwrap_or(&workflow.path),
                warnings.join("; ")
            ))
        };
        Ok(ActionsDispatchJson {
            repository: repo.full_name(),
            workflow_id: workflow.id,
            workflow_name: workflow.name,
            workflow_path: workflow.path,
            ref_name: ref_name.to_string(),
            ref_exists: true,
            dispatched: true,
            inputs,
            message,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::actions::workflows::parse_workflow_yaml;

    fn yaml_with_inputs() -> Value {
        parse_workflow_yaml(
            "name: Deploy\non:\n  workflow_dispatch:\n    inputs:\n      environment:\n        description: Target environment\n        required: true\n        type: choice\n        options:\n          - staging\n          - production\n      dry_run:\n        type: boolean\n        default: false\n      retries:\n        type: number\n      note:\n        type: string\njobs:\n  deploy:\n    runs-on: ubuntu-latest\n",
        )
    }

    #[test]
    fn parses_dispatch_input_specs() {
        let yaml = yaml_with_inputs();
        assert!(has_workflow_dispatch(&yaml));
        let specs = workflow_dispatch_inputs(&yaml).expect("inputs");
        assert_eq!(specs.len(), 4);
        let env = specs.iter().find(|s| s.name == "environment").unwrap();
        assert!(env.required);
        assert_eq!(env.kind, DispatchInputKind::Choice);
        assert_eq!(env.options, vec!["staging", "production"]);
        let dry = specs.iter().find(|s| s.name == "dry_run").unwrap();
        assert_eq!(dry.kind, DispatchInputKind::Boolean);
        assert_eq!(dry.default.as_deref(), Some("false"));
        assert!(!dry.required);
    }

    #[test]
    fn missing_required_input_is_rejected() {
        let specs = workflow_dispatch_inputs(&yaml_with_inputs()).unwrap();
        let err = validate_dispatch_inputs(&specs, &BTreeMap::new()).unwrap_err();
        assert!(
            err.to_string()
                .contains("missing required workflow input \"environment\""),
            "{err}"
        );
    }

    #[test]
    fn invalid_choice_is_rejected() {
        let specs = workflow_dispatch_inputs(&yaml_with_inputs()).unwrap();
        let mut supplied = BTreeMap::new();
        supplied.insert("environment".into(), "qa".into());
        let err = validate_dispatch_inputs(&specs, &supplied).unwrap_err();
        assert!(
            err.to_string().contains("allowed: staging, production"),
            "{err}"
        );
    }

    #[test]
    fn invalid_boolean_and_number_are_rejected() {
        let specs = workflow_dispatch_inputs(&yaml_with_inputs()).unwrap();
        let mut supplied = BTreeMap::new();
        supplied.insert("environment".into(), "staging".into());
        supplied.insert("dry_run".into(), "maybe".into());
        let err = validate_dispatch_inputs(&specs, &supplied).unwrap_err();
        assert!(err.to_string().contains("invalid boolean value"), "{err}");

        let mut supplied = BTreeMap::new();
        supplied.insert("environment".into(), "staging".into());
        supplied.insert("retries".into(), "abc".into());
        let err = validate_dispatch_inputs(&specs, &supplied).unwrap_err();
        assert!(err.to_string().contains("invalid number value"), "{err}");
    }

    #[test]
    fn unknown_input_is_rejected_with_available_list() {
        let specs = workflow_dispatch_inputs(&yaml_with_inputs()).unwrap();
        let mut supplied = BTreeMap::new();
        supplied.insert("bogus".into(), "x".into());
        let err = validate_dispatch_inputs(&specs, &supplied).unwrap_err();
        assert!(
            err.to_string().contains("unknown workflow input \"bogus\""),
            "{err}"
        );
        assert!(err.to_string().contains("environment"), "{err}");
    }

    #[test]
    fn typed_values_are_encoded() {
        let specs = workflow_dispatch_inputs(&yaml_with_inputs()).unwrap();
        let mut supplied = BTreeMap::new();
        supplied.insert("environment".into(), "staging".into());
        supplied.insert("dry_run".into(), "true".into());
        supplied.insert("retries".into(), "3".into());
        let (out, warnings) = validate_dispatch_inputs(&specs, &supplied).unwrap();
        assert!(warnings.is_empty());
        assert_eq!(out["environment"], json!("staging"));
        assert_eq!(out["dry_run"], json!(true));
        assert_eq!(out["retries"], json!(3));
    }

    #[test]
    fn defaults_fill_optional_inputs() {
        let specs = workflow_dispatch_inputs(&yaml_with_inputs()).unwrap();
        let mut supplied = BTreeMap::new();
        supplied.insert("environment".into(), "staging".into());
        let (out, _) = validate_dispatch_inputs(&specs, &supplied).unwrap();
        assert_eq!(out["environment"], json!("staging"));
        // Optional inputs the user did not pass are omitted so GitHub applies
        // the workflow's own defaults.
        assert!(!out.contains_key("dry_run"));
        assert!(!out.contains_key("retries"));
    }

    #[test]
    fn workflow_without_dispatch_is_detected() {
        let yaml = parse_workflow_yaml("name: CI\non:\n  push:\n    branches: [main]\njobs: {}\n");
        assert!(!has_workflow_dispatch(&yaml));
        assert!(workflow_dispatch_inputs(&yaml).is_none());
    }

    #[test]
    fn parse_input_pairs_requires_equals() {
        let pairs = parse_input_pairs(&["environment=staging".into(), "note=a=b".into()]).unwrap();
        assert_eq!(pairs["environment"], "staging");
        assert_eq!(pairs["note"], "a=b");
        assert!(parse_input_pairs(&["broken".into()]).is_err());
        assert!(parse_input_pairs(&["=x".into()]).is_err());
    }
}
