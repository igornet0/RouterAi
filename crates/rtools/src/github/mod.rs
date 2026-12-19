//! GitHub integration (`rtools git github`, `rtools git repo`, `rtools git issue`,
//! `rtools git milestone`, `rtools git label`, `rtools git pr`,
//! `rtools git actions`).
//!
//! Layering:
//!   * [`client::GitHubClient`] — HTTP, auth header, errors, rate limits,
//!     pagination, timeout, JSON. Independent of the CLI and reused by agents.
//!   * [`config::GitHubConfig`] — token / endpoint resolution (`GITHUB_TOKEN`,
//!     `github.toml`).
//!   * [`repo::RepositoryResolver`] — `owner/repo` from Git remotes or an
//!     explicit `--repo`.
//!   * [`operations::GitHubService`] — connectivity/auth checks (`github check`)
//!     and repository metadata (`repo info`); [`operations::repo_url_json`] —
//!     pure repository URL computation (`repo url`).
//!   * [`issue::IssueService`] — issue operations.
//!   * [`comment::CommentService`] — comment operations.
//!   * [`milestone::MilestoneService`] — milestone CRUD (`git milestone ...`).
//!   * [`label::LabelService`] — repository label CRUD (`git label ...`).
//!   * [`pr::PullRequestService`] — pull request operations (`git pr ...`):
//!     list/view/diff/commits/files, create/edit/close/reopen/ready/draft,
//!     reviews, checks and merge.
//!   * [`actions::ActionsService`] — GitHub Actions management
//!     (`git actions ...`): workflows, runs, jobs, logs, dispatch,
//!     secrets, variables and deterministic CI diagnostics.
//!   * [`format::OutputFormatter`] — human-readable tables and JSON output.
//!
//! CLI handlers live in `crate::cli::github` and only parse arguments, call
//! the services and render the result.

pub mod actions;
pub mod client;
pub mod comment;
pub mod config;
pub mod error;
pub mod format;
pub mod issue;
pub mod label;
pub mod milestone;
pub mod operations;
pub mod pr;
pub mod releases;
pub mod repo;
pub mod tags;
pub mod types;

pub use actions::{
    ActionsDiagnosisJson, ActionsDispatchJson, ActionsJobJson, ActionsJobLogsJson, ActionsJobsJson,
    ActionsProblemJson, ActionsRunActionJson, ActionsRunDetailJson, ActionsRunJson,
    ActionsRunsJson, ActionsSecretActionJson, ActionsSecretJson, ActionsSecretsJson,
    ActionsService, ActionsStepJson, ActionsVariableActionJson, ActionsVariableJson,
    ActionsVariablesJson, ActionsWorkflowDetailJson, ActionsWorkflowJson, ActionsWorkflowStateJson,
    ActionsWorkflowsJson, CreatedFilter, DispatchInput, DispatchInputKind, DispatchOptions,
    LogOptions, LogSlice, ProblemGroup, RunListOptions, RunSort, RunStatusFilter,
    WorkflowInputSpec,
};
pub use client::GitHubClient;
pub use comment::{CommentCreateOptions, CommentListOptions, CommentService};
pub use config::GitHubConfig;
pub use error::GitHubError;
pub use format::OutputFormatter;
pub use issue::{
    IssueCreateOptions, IssueListOptions, IssueListResult, IssueSearchOptions, IssueService,
    IssueSort, IssueState, IssueUpdate, MilestoneUpdate, SearchReason, SearchType, SortDirection,
};
pub use label::{LabelCreateOptions, LabelService, LabelUpdateOptions};
pub use milestone::{MilestoneCreateOptions, MilestoneService, MilestoneUpdateOptions};
pub use operations::{
    repo_url_json, GhRepo, GitHubCheckJson, GitHubService, RepoInfoJson, RepoUrlJson,
};
pub use pr::{
    GhPullRequestPayload, MergeMethod, PrAutoMergeJson, PrCheckJson, PrChecksJson, PrCommitJson,
    PrCommitsJson, PrCreateOptions, PrDetailJson, PrDiffJson, PrDirection, PrFileJson, PrFilesJson,
    PrJson, PrListJson, PrListOptions, PrMergeJson, PrReviewCommentJson, PrReviewCreatedJson,
    PrReviewJson, PrReviewsJson, PrSort, PrState, PrUpdateOptions, PullRequestService, ReviewEvent,
};
pub use releases::{
    ChangelogCategory, ChangelogContributorJson, ChangelogEntryJson, ChangelogJson,
    ChangelogOptions, GhRelease, GhReleaseAsset, ReleaseAssetDeleteJson, ReleaseAssetJson,
    ReleaseAssetUploadOptions, ReleaseAssetsJson, ReleaseCreateOptions, ReleaseDeleteJson,
    ReleaseDownloadJson, ReleaseDownloadOptions, ReleaseEditOptions, ReleaseJson, ReleaseListJson,
    ReleaseListOptions, ReleaseNotesOptions, ReleaseService, ReleaseUploadJson,
    ReleaseValidateJson, ReleaseValidationCheckJson, ReleaseValidationJson, ReleaseViewJson,
    TagRefJson,
};
pub use repo::{parse_remote_url, GitHubRepository, RepositoryResolver};
pub use tags::{TagActionJson, TagCreateOptions, TagJson, TagListJson, TagService, TagViewJson};
pub use types::{
    CommentJson, CommentListJson, DeletedJson, IssueDetailJson, IssueJson, IssueListJson,
    IssueResultJson, IssueStateJson, LabelJson, LabelListJson, LabelResultJson, MilestoneJson,
    MilestoneListJson, MilestoneResultJson,
};
