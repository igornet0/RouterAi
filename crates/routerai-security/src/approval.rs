//! Unified approval model for tool execution.
//!
//! Every tool call that needs an explicit operator decision is represented by a
//! [`PermissionRequest`]. The operator answers with a [`PermissionDecision`]
//! carrying an [`ApprovalMode`]; non-transient modes persist a
//! [`PermissionGrant`] that lets matching future calls proceed without asking
//! again.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::permission::Permission;

/// How long an approval applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalMode {
    /// Do not remember: the next call asks again (the default answer on an
    /// explicit `allow_once` decision).
    Ask,
    /// Approve this single call only.
    AllowOnce,
    /// Approve every matching call for the lifetime of the session.
    AllowSession,
    /// Approve every matching call for the lifetime of the project.
    AllowProject,
    /// Approve every matching call globally (always allow).
    Always,
}

impl ApprovalMode {
    /// Stable wire / audit name.
    pub fn as_str(&self) -> &'static str {
        match self {
            ApprovalMode::Ask => "ask",
            ApprovalMode::AllowOnce => "allow_once",
            ApprovalMode::AllowSession => "allow_session",
            ApprovalMode::AllowProject => "allow_project",
            ApprovalMode::Always => "always",
        }
    }

    /// Parse a wire name.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "ask" => Some(ApprovalMode::Ask),
            "allow_once" => Some(ApprovalMode::AllowOnce),
            "allow_session" => Some(ApprovalMode::AllowSession),
            "allow_project" => Some(ApprovalMode::AllowProject),
            "always" => Some(ApprovalMode::Always),
            _ => None,
        }
    }

    /// True when the mode persists a reusable grant.
    pub fn persists_grant(&self) -> bool {
        matches!(
            self,
            ApprovalMode::AllowSession | ApprovalMode::AllowProject | ApprovalMode::Always
        )
    }
}

/// What a permission applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ResourceKind {
    /// A filesystem path.
    Path,
    /// A command line (`argv`).
    Command,
    /// A full URL.
    Url,
    /// A network host.
    Host,
    /// A tool invocation.
    Tool,
    /// Anything else.
    #[default]
    Other,
}

/// The concrete resource an approval request is about.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionResource {
    /// Resource kind.
    #[serde(default = "default_kind")]
    pub kind: ResourceKind,
    /// Filesystem path (for `Path` and `Command` working directory).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Command line (for `Command`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<String>,
    /// Working directory (for `Command`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// URL (for `Url`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Host (for `Host`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// Tool id (for `Tool`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_id: Option<String>,
    /// Free-form detail shown to the operator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

fn default_kind() -> ResourceKind {
    ResourceKind::Other
}

impl PermissionResource {
    /// A resource describing a single filesystem path.
    pub fn for_path(path: impl Into<String>) -> Self {
        Self {
            kind: ResourceKind::Path,
            path: Some(path.into()),
            ..Self::default()
        }
    }

    /// A resource describing a command line run in `cwd`.
    pub fn for_command(
        command: impl IntoIterator<Item = impl Into<String>>,
        cwd: Option<impl Into<String>>,
    ) -> Self {
        Self {
            kind: ResourceKind::Command,
            command: command.into_iter().map(Into::into).collect(),
            cwd: cwd.map(Into::into),
            ..Self::default()
        }
    }

    /// A resource describing a URL (and its host).
    pub fn for_url(url: impl Into<String>, host: Option<impl Into<String>>) -> Self {
        Self {
            kind: ResourceKind::Url,
            url: Some(url.into()),
            host: host.map(Into::into),
            ..Self::default()
        }
    }

    /// A resource describing a tool invocation.
    pub fn for_tool(tool_id: impl Into<String>) -> Self {
        Self {
            kind: ResourceKind::Tool,
            tool_id: Some(tool_id.into()),
            ..Self::default()
        }
    }

    /// A generic resource.
    pub fn other(detail: impl Into<String>) -> Self {
        Self {
            kind: ResourceKind::Other,
            detail: Some(detail.into()),
            ..Self::default()
        }
    }

    /// Canonical pattern stored in a grant for this resource.
    ///
    /// - `Path`: the normalized path, or `**` when empty.
    /// - `Command`: the exact JSON array of argv tokens. Matching treats a
    ///   trailing `*` as "any remaining tokens (including none)" and a pattern
    ///   without `*` as exact token equality, so exact stored argv matches
    ///   itself and `["cargo","test","*"]` covers `cargo test --lib`.
    /// - `Url`: `scheme://host/*`.
    /// - `Host` / `Tool` / `Other`: the value or `*`.
    pub fn default_pattern(&self) -> String {
        match self.kind {
            ResourceKind::Path => normalize_pattern_path(self.path.as_deref().unwrap_or("")),
            ResourceKind::Command => {
                let tokens: Vec<String> = self
                    .command
                    .iter()
                    .map(|t| t.trim().to_string())
                    .filter(|t| !t.is_empty())
                    .collect();
                if tokens.is_empty() {
                    return "[\"*\"]".to_string();
                }
                serde_json::to_string(&tokens).unwrap_or_else(|_| "[\"*\"]".to_string())
            }
            ResourceKind::Url => {
                let url = self.url.as_deref().unwrap_or("");
                match url.split_once("://") {
                    Some((scheme, rest)) => {
                        let authority = rest
                            .split(['/', '?', '#'])
                            .next()
                            .filter(|h| !h.is_empty())
                            .or(self.host.as_deref())
                            .unwrap_or("*");
                        let host = strip_default_port(authority);
                        format!("{scheme}://{host}/*").to_ascii_lowercase()
                    }
                    None => self.host.clone().unwrap_or_else(|| "*".to_string()),
                }
            }
            ResourceKind::Host => self
                .host
                .clone()
                .or_else(|| {
                    self.url.as_deref().and_then(|u| {
                        u.split_once("://")
                            .map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or(""))
                            .filter(|h| !h.is_empty())
                            .map(str::to_string)
                    })
                })
                .unwrap_or_else(|| "*".to_string())
                .to_ascii_lowercase(),
            ResourceKind::Tool => self.tool_id.clone().unwrap_or_else(|| "*".to_string()),
            ResourceKind::Other => self.detail.clone().unwrap_or_else(|| "*".to_string()),
        }
    }

    /// Does `pattern` (produced by [`Self::default_pattern`] or written by the
    /// operator) cover this resource?
    pub fn matches_pattern(&self, pattern: &str) -> bool {
        let pattern = pattern.trim();
        if pattern.is_empty() || pattern == "*" {
            return true;
        }
        match self.kind {
            ResourceKind::Path => {
                let path = normalize_pattern_path(self.path.as_deref().unwrap_or(""));
                path_glob_match(pattern, &path)
            }
            ResourceKind::Command => command_pattern_match(pattern, &self.command),
            ResourceKind::Url => match self.url.as_deref() {
                Some(url) => url_pattern_match(pattern, url),
                None => false,
            },
            ResourceKind::Host => match self.host.as_deref() {
                Some(host) => host_match(pattern, host),
                None => false,
            },
            ResourceKind::Tool => match self.tool_id.as_deref() {
                Some(tool) => host_match(pattern, tool),
                None => false,
            },
            ResourceKind::Other => host_match(pattern, self.detail.as_deref().unwrap_or("")),
        }
    }
}

fn normalize_pattern_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "." {
        return "**".to_string();
    }
    let replaced = trimmed.replace('\\', "/");
    let mut out: Vec<&str> = Vec::new();
    for part in replaced.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    let joined = out.join("/");
    if joined.is_empty() {
        "**".to_string()
    } else {
        joined
    }
}

/// Glob-style matching for path patterns.
///
/// Supports `**` (any number of path segments, including none), `*` (any run of
/// characters except `/`) and `?` (one character except `/`). A pattern that
/// does not start with `/` also matches the absolute form (leading `/` is
/// ignored on both sides) when comparing a workspace-relative path.
pub fn path_glob_match(pattern: &str, path: &str) -> bool {
    let pattern = pattern
        .replace('\\', "/")
        .trim_start_matches('/')
        .to_string();
    let path = path.replace('\\', "/").trim_start_matches('/').to_string();
    if pattern == "**" {
        return true;
    }
    let pattern_segs: Vec<&str> = pattern
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    let path_segs: Vec<&str> = path
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    segments_match(&pattern_segs, &path_segs)
}

fn segments_match(pattern: &[&str], path: &[&str]) -> bool {
    if pattern.is_empty() {
        return path.is_empty();
    }
    let head = pattern[0];
    if head == "**" {
        // `**` matches zero or more segments.
        if segments_match(&pattern[1..], path) {
            return true;
        }
        return !path.is_empty() && segments_match(pattern, &path[1..]);
    }
    if path.is_empty() {
        return false;
    }
    if segment_wildcard_match(head, path[0]) {
        segments_match(&pattern[1..], &path[1..])
    } else {
        false
    }
}

/// Single-segment wildcard matcher (`*` and `?` only).
pub fn segment_wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star, mut mark) = (usize::MAX, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = pi;
            mark = ti;
            pi += 1;
        } else if star != usize::MAX {
            pi = star + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Command pattern matching.
///
/// A pattern is either a JSON array of tokens (`["cargo", "test", "*"]`) or a
/// plain string (treated as the binary name, optionally followed by tokens).
/// `*` matches any remaining tokens; other tokens must match exactly.
pub fn command_pattern_match(pattern: &str, command: &[String]) -> bool {
    let pattern = pattern.trim();
    if pattern.is_empty() || pattern == "*" {
        return true;
    }
    let tokens: Vec<String> = match serde_json::from_str::<Vec<String>>(pattern) {
        Ok(list) => list,
        Err(_) => pattern.split_whitespace().map(str::to_string).collect(),
    };
    if tokens.is_empty() {
        return true;
    }
    if tokens.iter().any(|t| t == "*") && tokens.len() == 1 {
        return true;
    }
    for (idx, expected) in tokens.iter().enumerate() {
        if expected == "*" {
            // A trailing `*` matches any remaining tokens (including none).
            return true;
        }
        match command.get(idx) {
            Some(actual) if actual == expected => {}
            _ => return false,
        }
    }
    // Pattern exhausted without `*`: require exact token count unless the
    // pattern explicitly included a trailing wildcard (handled above).
    tokens.len() == command.len()
}

fn strip_default_port(authority: &str) -> String {
    let lower = authority.to_ascii_lowercase();
    if let Some(host) = lower.strip_suffix(":80") {
        host.to_string()
    } else if let Some(host) = lower.strip_suffix(":443") {
        host.to_string()
    } else {
        lower
    }
}

fn url_pattern_match(pattern: &str, url: &str) -> bool {
    let pattern = pattern.trim().to_ascii_lowercase();
    if pattern == "*" || pattern == "**" {
        return true;
    }
    let Some((pat_scheme, pat_rest)) = pattern.split_once("://") else {
        return host_match(&pattern, url_host(url).as_deref().unwrap_or(""));
    };
    let Some((url_scheme, url_rest)) = url.split_once("://") else {
        return false;
    };
    if !pat_scheme.eq_ignore_ascii_case(url_scheme) {
        return false;
    }
    let (pat_auth, pat_path) = split_authority(pat_rest);
    let (url_authority, url_path) = split_authority(url_rest);
    if !host_match(pat_auth, &strip_default_port(url_authority)) {
        return false;
    }
    let pat_path = pat_path.split(['?', '#']).next().unwrap_or("");
    let url_path = url_path.split(['?', '#']).next().unwrap_or("");
    if pat_path.is_empty() || pat_path == "/*" || pat_path == "/**" {
        return true;
    }
    let pat_segs: Vec<&str> = pat_path.split('/').filter(|s| !s.is_empty()).collect();
    let url_segs: Vec<&str> = url_path.split('/').filter(|s| !s.is_empty()).collect();
    segments_match(&pat_segs, &url_segs)
}

fn split_authority(rest: &str) -> (&str, &str) {
    match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    }
}

fn url_host(url: &str) -> Option<String> {
    let (_, rest) = url.split_once("://")?;
    let (authority, _) = split_authority(rest);
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let host = match host.rfind(':') {
        Some(idx)
            if !host[idx + 1..].is_empty()
                && host[idx + 1..].chars().all(|c| c.is_ascii_digit()) =>
        {
            &host[..idx]
        }
        _ => host,
    };
    Some(host.to_ascii_lowercase())
}

fn host_match(pattern: &str, host: &str) -> bool {
    let pattern = pattern.trim().to_ascii_lowercase();
    let host = host.trim().to_ascii_lowercase();
    if pattern == "*" || pattern == "**" {
        return true;
    }
    if let Some(suffix) = pattern.strip_prefix("*.") {
        return host == suffix || host.ends_with(&format!(".{suffix}"));
    }
    if pattern.contains('*') || pattern.contains('?') {
        return segment_wildcard_match(&pattern, &host);
    }
    pattern == host
}

/// Risk level shown to the operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PermissionRisk {
    /// Read-only or low-impact operation.
    Low,
    /// Can modify files or run local commands.
    #[default]
    Medium,
    /// Can destroy data, execute arbitrary code or reach the network.
    High,
}

/// Lifecycle state of a [`PermissionRequest`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionRequestStatus {
    /// Waiting for an operator decision.
    Pending,
    /// Approved.
    Approved,
    /// Denied by the operator, due to timeout, or by policy.
    Denied,
    /// Cancelled because the run was cancelled.
    Cancelled,
    /// Expired without a decision.
    Expired,
}

impl PermissionRequestStatus {
    /// Stable wire / audit name.
    pub fn as_str(&self) -> &'static str {
        match self {
            PermissionRequestStatus::Pending => "pending",
            PermissionRequestStatus::Approved => "approved",
            PermissionRequestStatus::Denied => "denied",
            PermissionRequestStatus::Cancelled => "cancelled",
            PermissionRequestStatus::Expired => "expired",
        }
    }

    /// Parse a wire name.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "pending" => Some(PermissionRequestStatus::Pending),
            "approved" => Some(PermissionRequestStatus::Approved),
            "denied" => Some(PermissionRequestStatus::Denied),
            "cancelled" => Some(PermissionRequestStatus::Cancelled),
            "expired" => Some(PermissionRequestStatus::Expired),
            _ => None,
        }
    }

    /// True when the request is still waiting for a decision.
    pub fn is_pending(&self) -> bool {
        matches!(self, PermissionRequestStatus::Pending)
    }
}

/// A pending or resolved approval request emitted as `permission.requested` /
/// `permission.resolved`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionRequest {
    /// Unique request id (`perm_…`).
    pub id: String,
    /// Owning session.
    pub session_id: String,
    /// Owning run.
    pub run_id: String,
    /// Owning project, when the session belongs to one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// Tool call that triggered the request.
    pub tool_call_id: String,
    /// Tool that triggered the request.
    pub tool_id: String,
    /// Permission being requested.
    pub permission: Permission,
    /// Resource the permission applies to.
    pub resource: PermissionResource,
    /// Human-readable summary of the arguments (truncated).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub arguments_summary: String,
    /// Risk level.
    #[serde(default)]
    pub risk: PermissionRisk,
    /// Current status.
    pub status: PermissionRequestStatus,
    /// Creation time.
    pub created_at: DateTime<Utc>,
    /// Deadline after which the request expires.
    pub expires_at: DateTime<Utc>,
    /// Reason for the decision (deny reason, timeout, cancellation, policy).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Approval mode chosen when approved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<ApprovalMode>,
    /// Resolution time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_at: Option<DateTime<Utc>>,
}

impl PermissionRequest {
    /// True when the request is still pending.
    pub fn is_pending(&self) -> bool {
        self.status.is_pending()
    }
}

/// The operator's answer to a [`PermissionRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionDecision {
    /// Request being answered.
    pub request_id: String,
    /// `"approved"` or `"denied"`.
    pub decision: String,
    /// Approval mode (only for approvals).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<ApprovalMode>,
    /// Optional reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl PermissionDecision {
    /// An approval with the given mode.
    pub fn approve(request_id: impl Into<String>, mode: ApprovalMode) -> Self {
        Self {
            request_id: request_id.into(),
            decision: "approved".to_string(),
            mode: Some(mode),
            reason: None,
        }
    }

    /// A denial with an optional reason.
    pub fn deny(request_id: impl Into<String>, reason: Option<String>) -> Self {
        Self {
            request_id: request_id.into(),
            decision: "denied".to_string(),
            mode: None,
            reason,
        }
    }

    /// True when the decision approves the request.
    pub fn is_approved(&self) -> bool {
        self.decision == "approved"
    }
}

/// A remembered approval.
///
/// Scope rules:
/// - `AllowSession`: only matches inside the same session.
/// - `AllowProject`: only matches inside the same project.
/// - `Always`: matches everywhere.
/// - `AllowOnce` / `Ask`: never persisted as a grant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionGrant {
    /// Unique grant id (`grant_…`).
    pub id: String,
    /// Permission granted.
    pub permission: Permission,
    /// Tool id the grant applies to, or `*` for any tool.
    pub tool_id: String,
    /// Approval mode (scope).
    pub mode: ApprovalMode,
    /// Resource pattern (`**` = any path, `["cargo","test","*"]` = command
    /// prefix, `https://host/*` = URL, or a literal value).
    pub resource_pattern: String,
    /// Session scope for `AllowSession`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Project scope for `AllowProject`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// Creation time.
    pub created_at: DateTime<Utc>,
}

impl PermissionGrant {
    /// Does this grant cover the given call?
    pub fn matches(
        &self,
        permission: Permission,
        tool_id: &str,
        resource: &PermissionResource,
        session_id: Option<&str>,
        project_id: Option<&str>,
    ) -> bool {
        if self.permission != permission {
            return false;
        }
        if self.tool_id != "*" && self.tool_id != tool_id {
            return false;
        }
        match self.mode {
            ApprovalMode::Ask | ApprovalMode::AllowOnce => return false,
            ApprovalMode::AllowSession => match (self.session_id.as_deref(), session_id) {
                (Some(granted), Some(current)) if granted == current => {}
                _ => return false,
            },
            ApprovalMode::AllowProject => match (self.project_id.as_deref(), project_id) {
                (Some(granted), Some(current)) if granted == current => {}
                _ => return false,
            },
            ApprovalMode::Always => {}
        }
        resource.matches_pattern(&self.resource_pattern)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grant(mode: ApprovalMode, pattern: &str) -> PermissionGrant {
        PermissionGrant {
            id: "grant_1".into(),
            permission: Permission::FsWrite,
            tool_id: "fs.write".into(),
            mode,
            resource_pattern: pattern.into(),
            session_id: Some("ses_1".into()),
            project_id: Some("prj_1".into()),
            created_at: Utc::now(),
        }
    }

    #[test]
    fn path_patterns_and_glob_matching() {
        let res = PermissionResource::for_path("src/main.rs");
        assert_eq!(res.default_pattern(), "src/main.rs");
        assert!(res.matches_pattern("src/main.rs"));
        assert!(res.matches_pattern("src/**"));
        assert!(res.matches_pattern("**/*.rs"));
        assert!(res.matches_pattern("src/ma?n.rs"));
        assert!(!res.matches_pattern("tests/**"));
        assert!(!res.matches_pattern("tests/*.rs"));

        let deep = PermissionResource::for_path("src/a/b/c.rs");
        assert!(deep.matches_pattern("src/**/*.rs"));
        assert!(deep.matches_pattern("src/**"));
        assert!(!deep.matches_pattern("src/*.rs"));

        assert!(PermissionResource::for_path("").matches_pattern("**"));
    }

    #[test]
    fn command_patterns_cover_prefix() {
        let res = PermissionResource::for_command(["cargo", "test", "--lib"], None::<&str>);
        assert_eq!(res.default_pattern(), "[\"cargo\",\"test\",\"--lib\"]");
        assert!(res.matches_pattern("[\"cargo\",\"test\",\"--lib\"]"));
        assert!(res.matches_pattern("[\"cargo\",\"test\",\"*\"]"));
        assert!(res.matches_pattern("[\"cargo\",\"*\"]"));
        assert!(res.matches_pattern("[\"cargo\",\"*\",\"*\"]"));
        assert!(!res.matches_pattern("[\"cargo\",\"test\"]"));
        assert!(!res.matches_pattern("[\"cargo\",\"build\",\"*\"]"));

        let build = PermissionResource::for_command(["cargo", "build"], None::<&str>);
        assert!(build.matches_pattern("[\"cargo\",\"build\",\"*\"]"));
        assert!(build.matches_pattern("[\"cargo\",\"*\"]"));
        assert!(!build.matches_pattern("[\"cargo\",\"build\",\"--release\"]"));

        let single = PermissionResource::for_command(["ls"], None::<&str>);
        assert_eq!(single.default_pattern(), "[\"ls\"]");
        assert!(single.matches_pattern("[\"ls\",\"*\"]"));
        assert!(single.matches_pattern("[\"ls\"]"));
    }

    #[test]
    fn url_and_host_patterns() {
        let res = PermissionResource::for_url("https://api.example.com:443/v1/chat", None::<&str>);
        assert_eq!(res.default_pattern(), "https://api.example.com/*");
        assert!(res.matches_pattern("https://api.example.com/*"));
        assert!(res.matches_pattern("https://*.example.com/*"));
        assert!(!res.matches_pattern("https://evil.example.com.evil/*"));
        assert!(!res.matches_pattern("http://api.example.com/*"));

        let host = PermissionResource {
            kind: ResourceKind::Host,
            host: Some("api.example.com".into()),
            ..Default::default()
        };
        assert!(host.matches_pattern("*.example.com"));
        assert!(host.matches_pattern("api.example.com"));
        assert!(!host.matches_pattern("other.example.com"));
    }

    #[test]
    fn grant_scopes() {
        let res = PermissionResource::for_path("src/main.rs");
        let once = grant(ApprovalMode::AllowOnce, "**");
        assert!(!once.matches(
            Permission::FsWrite,
            "fs.write",
            &res,
            Some("ses_1"),
            Some("prj_1")
        ));

        let session = grant(ApprovalMode::AllowSession, "src/**");
        assert!(session.matches(
            Permission::FsWrite,
            "fs.write",
            &res,
            Some("ses_1"),
            Some("prj_1")
        ));
        assert!(!session.matches(
            Permission::FsWrite,
            "fs.write",
            &res,
            Some("ses_2"),
            Some("prj_1")
        ));
        assert!(!session.matches(
            Permission::Shell,
            "fs.write",
            &res,
            Some("ses_1"),
            Some("prj_1")
        ));
        assert!(!session.matches(
            Permission::FsWrite,
            "fs.patch",
            &res,
            Some("ses_1"),
            Some("prj_1")
        ));

        let project = grant(ApprovalMode::AllowProject, "src/**");
        assert!(project.matches(
            Permission::FsWrite,
            "fs.write",
            &res,
            Some("ses_9"),
            Some("prj_1")
        ));
        assert!(!project.matches(
            Permission::FsWrite,
            "fs.write",
            &res,
            Some("ses_1"),
            Some("prj_2")
        ));
        assert!(!project.matches(Permission::FsWrite, "fs.write", &res, None, None));

        let always = grant(ApprovalMode::Always, "src/**");
        assert!(always.matches(Permission::FsWrite, "fs.write", &res, None, None));
        assert!(always.matches(
            Permission::FsWrite,
            "fs.write",
            &res,
            Some("other"),
            Some("other")
        ));
    }

    #[test]
    fn decision_helpers() {
        let approve = PermissionDecision::approve("perm_1", ApprovalMode::AllowSession);
        assert!(approve.is_approved());
        assert_eq!(approve.mode, Some(ApprovalMode::AllowSession));
        let deny = PermissionDecision::deny("perm_1", Some("no".into()));
        assert!(!deny.is_approved());
        assert_eq!(deny.reason.as_deref(), Some("no"));
        assert_eq!(
            ApprovalMode::parse("allow_project"),
            Some(ApprovalMode::AllowProject)
        );
        assert_eq!(ApprovalMode::parse("nope"), None);
    }
}
