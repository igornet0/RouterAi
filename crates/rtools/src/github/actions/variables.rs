//! Repository variables (non-secret configuration values).
//!
//! * `GET /repos/{o}/{r}/actions/variables` — list (paginated);
//! * `GET /repos/{o}/{r}/actions/variables/{name}` — read one;
//! * `POST /repos/{o}/{r}/actions/variables` — create (`201`);
//! * `PATCH /repos/{o}/{r}/actions/variables/{name}` — update (`204`);
//! * `DELETE /repos/{o}/{r}/actions/variables/{name}` — delete (`204`).
//!
//! `set` is idempotent: an existing variable with the same value is reported
//! as `unchanged` (no request), a different value is updated with `PATCH`,
//! and a missing variable is created with `POST`.

use reqwest::Method;

use crate::github::error::GitHubError;
use crate::github::issue::urlencode_path_segment;
use crate::github::repo::GitHubRepository;

use super::types::{
    ActionsVariableActionJson, ActionsVariableJson, ActionsVariablesJson, GhVariable,
    GhVariablesResponse,
};
use super::ActionsService;

/// Validate a variable name against GitHub's rules: `[A-Za-z_][A-Za-z0-9_]*`,
/// max 100 characters, must not start with `GITHUB_`.
pub fn validate_variable_name(name: &str) -> Result<(), GitHubError> {
    let n = name.trim();
    if n.is_empty() {
        return Err(GitHubError::Validation {
            status: 0,
            message: "variable name must not be empty".into(),
        });
    }
    if n.len() > 100 {
        return Err(GitHubError::Validation {
            status: 0,
            message: format!("variable name {n:?} is too long (max 100 characters)"),
        });
    }
    let mut chars = n.chars();
    let first = chars.next().unwrap();
    if !(first.is_ascii_alphabetic() || first == '_')
        || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(GitHubError::Validation {
            status: 0,
            message: format!(
                "invalid variable name {n:?}: use letters, digits and underscores, starting with a letter or underscore"
            ),
        });
    }
    if n.to_ascii_uppercase().starts_with("GITHUB_") {
        return Err(GitHubError::Validation {
            status: 0,
            message: format!(
                "variable name {n:?} must not start with GITHUB_ (reserved by GitHub)"
            ),
        });
    }
    Ok(())
}

fn variable_to_json(v: &GhVariable) -> ActionsVariableJson {
    ActionsVariableJson {
        name: v.name.clone(),
        value: v.value.clone(),
        created_at: v.created_at.clone(),
        updated_at: v.updated_at.clone(),
    }
}

impl ActionsService {
    /// List all repository variables (paginated).
    pub async fn list_variables(
        &self,
        repo: &GitHubRepository,
    ) -> Result<ActionsVariablesJson, GitHubError> {
        let path = self.repo_path(repo, "/actions/variables");
        let mut all: Vec<GhVariable> = Vec::new();
        let mut page = 1u32;
        loop {
            let query = vec![
                ("per_page".to_string(), "100".to_string()),
                ("page".to_string(), page.to_string()),
            ];
            let resp: GhVariablesResponse = self.client.get_json(&path, &query).await?;
            let received = resp.variables.len();
            all.extend(resp.variables);
            if received < 100 || (resp.total_count as usize) <= all.len() {
                break;
            }
            page += 1;
            if page > 1000 {
                break;
            }
        }
        let items: Vec<ActionsVariableJson> = all.iter().map(variable_to_json).collect();
        Ok(ActionsVariablesJson {
            repository: repo.full_name(),
            count: items.len(),
            items,
        })
    }

    /// Read a single variable; `NotFound` when it does not exist.
    pub async fn get_variable(
        &self,
        repo: &GitHubRepository,
        name: &str,
    ) -> Result<GhVariable, GitHubError> {
        let name = name.trim();
        validate_variable_name(name)?;
        let path = self.repo_path(
            repo,
            &format!("/actions/variables/{}", urlencode_path_segment(name)),
        );
        self.client.get_json(&path, &[]).await
    }

    /// Create or update a variable.
    ///
    /// * existing with the same value → `unchanged` (no request);
    /// * existing with a different value → `PATCH` → `updated`;
    /// * missing → `POST` → `created`.
    pub async fn set_variable(
        &self,
        repo: &GitHubRepository,
        name: &str,
        value: &str,
    ) -> Result<ActionsVariableActionJson, GitHubError> {
        let name = name.trim();
        validate_variable_name(name)?;
        let existing = match self.get_variable(repo, name).await {
            Ok(v) => Some(v),
            Err(GitHubError::NotFound { .. }) => None,
            Err(e) => return Err(e),
        };
        if let Some(v) = existing {
            if v.value == value {
                return Ok(ActionsVariableActionJson {
                    repository: repo.full_name(),
                    action: "unchanged".into(),
                    name: name.to_string(),
                    value: Some(v.value),
                    ok: true,
                    message: Some(format!("variable {name} already has this value")),
                });
            }
            let path = self.repo_path(
                repo,
                &format!("/actions/variables/{}", urlencode_path_segment(name)),
            );
            // PATCH .../variables/{name} with { name, value } → 204.
            let body = serde_json::json!({ "name": name, "value": value });
            self.client
                .send_with_body(Method::PATCH, &path, &body)
                .await?;
            return Ok(ActionsVariableActionJson {
                repository: repo.full_name(),
                action: "updated".into(),
                name: name.to_string(),
                value: Some(value.to_string()),
                ok: true,
                message: Some(format!("variable {name} updated")),
            });
        }
        let path = self.repo_path(repo, "/actions/variables");
        // POST /actions/variables with { name, value } → 201.
        let body = serde_json::json!({ "name": name, "value": value });
        self.client
            .send_with_body(Method::POST, &path, &body)
            .await?;
        Ok(ActionsVariableActionJson {
            repository: repo.full_name(),
            action: "created".into(),
            name: name.to_string(),
            value: Some(value.to_string()),
            ok: true,
            message: Some(format!("variable {name} created")),
        })
    }

    /// Delete a variable (`DELETE .../variables/{name}`, 204).
    pub async fn delete_variable(
        &self,
        repo: &GitHubRepository,
        name: &str,
    ) -> Result<ActionsVariableActionJson, GitHubError> {
        let name = name.trim();
        validate_variable_name(name)?;
        let path = self.repo_path(
            repo,
            &format!("/actions/variables/{}", urlencode_path_segment(name)),
        );
        self.client.send_no_content(Method::DELETE, &path).await?;
        Ok(ActionsVariableActionJson {
            repository: repo.full_name(),
            action: "deleted".into(),
            name: name.to_string(),
            value: None,
            ok: true,
            message: Some(format!("variable {name} deleted")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variable_name_validation() {
        assert!(validate_variable_name("ENVIRONMENT").is_ok());
        assert!(validate_variable_name("_x1").is_ok());
        assert!(validate_variable_name("").is_err());
        assert!(validate_variable_name("1X").is_err());
        assert!(validate_variable_name("A-B").is_err());
        assert!(validate_variable_name("GITHUB_SHA").is_err());
        assert!(validate_variable_name(&"V".repeat(101)).is_err());
    }
}
