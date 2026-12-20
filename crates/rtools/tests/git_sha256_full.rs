//! End-to-end Git tool tests for both SHA-1 and SHA-256 object formats.
//!
//! Repositories are created with `git init --object-format=<fmt>`; each tool
//! is exercised for real (status/diff/changes/log/blame/branch/commit), on
//! both formats, via the library entry points. This verifies that:
//!  * SHA-1 still uses the libgit2 backend unchanged.
//!  * SHA-256 is transparently routed to the system `git` CLI backend.
//!  * OID lengths are format-aware (40 vs 64 hex chars).
//!  * No code path assumes a 40-char SHA-1 hash.
//!
//! If `git` is unavailable or lacks `--object-format=sha256`, the SHA-256
//! suite skips (prints a message) rather than failing.

use std::path::Path;
use std::process::Command;

use rtools::git::blame::{git_blame, GitBlameOptions};
use rtools::git::branch::{git_branch, GitBranchOptions};
use rtools::git::changes::{git_changes, GitChangesOptions};
use rtools::git::commit::{git_commit, GitCommitOptions};
use rtools::git::diff::{git_diff, GitDiffOptions};
use rtools::git::log::{git_log, GitLogOptions};
use rtools::git::status::{git_status, GitStatusOptions};
use rtools::ToolContext;
use tempfile::TempDir;

fn git_available() -> bool {
    Command::new("git")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn init_repo(path: &Path, format: &str) -> bool {
    if !git_available() {
        return false;
    }
    let fmt_arg = format!("--object-format={format}");
    // Pin the initial branch name: distro git (e.g. Debian) may default to
    // `master` while the tests create `--base main` / expect `main`.
    let ok = Command::new("git")
        .args(["init", "-q", "-b", "main", &fmt_arg])
        .arg(path)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !ok {
        return false;
    }
    for (k, v) in [
        ("user.name", "Test User"),
        ("user.email", "test@example.com"),
        ("commit.gpgsign", "false"),
    ] {
        let _ = Command::new("git")
            .arg("-C")
            .arg(path)
            .args(["config", k, v])
            .status();
    }
    true
}

fn git_add_all(path: &Path) {
    let s = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["add", "-A"])
        .status()
        .unwrap();
    assert!(s.success(), "git add -A failed");
}

fn git_commit_msg(path: &Path, msg: &str) {
    let s = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["commit", "-q", "--no-verify", "-m", msg])
        .status()
        .unwrap();
    assert!(s.success(), "git commit failed");
}

fn write(path: &Path, rel: &str, content: &str) {
    std::fs::write(path.join(rel), content).unwrap();
}

macro_rules! sha_suite {
    ($mod_name:ident, $fmt:literal, $oid_len:literal) => {
        mod $mod_name {
            use super::*;

            fn setup() -> Option<TempDir> {
                let dir = TempDir::new().ok()?;
                if !init_repo(dir.path(), $fmt) {
                    eprintln!("skip {}: git CLI or --object-format not supported", $fmt);
                    return None;
                }
                Some(dir)
            }

            #[test]
            fn status_clean_then_modified() {
                let Some(dir) = setup() else {
                    return;
                };
                write(dir.path(), "a.txt", "hello\n");
                git_add_all(dir.path());
                git_commit_msg(dir.path(), "initial");

                let ctx = ToolContext::new(dir.path()).unwrap();
                let s = git_status(&ctx, GitStatusOptions::default()).unwrap();
                assert!(s.clean, "expected clean repo");

                write(dir.path(), "a.txt", "modified\n");
                let s = git_status(&ctx, GitStatusOptions::default()).unwrap();
                assert!(!s.clean);
                assert!(s
                    .unstaged
                    .iter()
                    .any(|e| e.path == "a.txt" && e.status == "modified"));
            }

            #[test]
            fn diff_unstaged_and_staged() {
                let Some(dir) = setup() else {
                    return;
                };
                write(dir.path(), "a.txt", "line1\nline2\n");
                git_add_all(dir.path());
                git_commit_msg(dir.path(), "initial");
                write(dir.path(), "a.txt", "line1\nmodified\n");

                let ctx = ToolContext::new(dir.path()).unwrap();
                let d = git_diff(&ctx, GitDiffOptions::default()).unwrap();
                assert!(d.patch.contains("-line2"), "patch: {:?}", d.patch);
                assert!(d.patch.contains("+modified"), "patch: {:?}", d.patch);
                assert_eq!(d.files.len(), 1);
                assert_eq!(d.files[0].status, "M");
                assert!(!d.truncated);

                git_add_all(dir.path());
                let d = git_diff(
                    &ctx,
                    GitDiffOptions {
                        staged: true,
                        ..GitDiffOptions::default()
                    },
                )
                .unwrap();
                assert!(d.patch.contains("+modified"));
                assert_eq!(d.files.len(), 1);
                assert_eq!(d.files[0].status, "M");
            }

            #[test]
            fn changes_aggregate() {
                let Some(dir) = setup() else {
                    return;
                };
                write(dir.path(), "a.txt", "hello\n");
                git_add_all(dir.path());
                git_commit_msg(dir.path(), "initial");
                write(dir.path(), "a.txt", "modified\n");
                write(dir.path(), "new.txt", "new\n");

                let ctx = ToolContext::new(dir.path()).unwrap();
                let c = git_changes(&ctx, GitChangesOptions::default()).unwrap();
                assert!(!c.clean);
                assert!(c.files.iter().any(|f| f.path == "a.txt" && f.status == "M"));
                assert!(c
                    .files
                    .iter()
                    .any(|f| f.path == "new.txt" && f.status == "A"));
                assert!(c.unstaged_patch.contains("+modified"));
                assert_eq!(c.unstaged_paths, vec!["a.txt".to_string()]);
                assert_eq!(c.untracked_paths, vec!["new.txt".to_string()]);
            }

            #[test]
            fn log_oid_len_and_history() {
                let Some(dir) = setup() else {
                    return;
                };
                write(dir.path(), "a.txt", "one\n");
                git_add_all(dir.path());
                git_commit_msg(dir.path(), "first");
                write(dir.path(), "a.txt", "two\n");
                git_add_all(dir.path());
                git_commit_msg(dir.path(), "second");

                let ctx = ToolContext::new(dir.path()).unwrap();
                let l = git_log(&ctx, GitLogOptions::default()).unwrap();
                assert_eq!(l.count, 2);
                assert_eq!(l.commits[0].hash.len(), $oid_len);
                assert_eq!(l.commits[1].hash.len(), $oid_len);
                assert!(l.commits[0].message.contains("second"));
                assert!(l.commits[1].message.contains("first"));
                assert_eq!(l.commits[0].parents.len(), 1);
                assert_eq!(l.commits[0].parents[0], l.commits[1].hash);
            }

            #[test]
            fn blame_full_file() {
                let Some(dir) = setup() else {
                    return;
                };
                write(dir.path(), "a.txt", "alpha\nbeta\ngamma\n");
                git_add_all(dir.path());
                git_commit_msg(dir.path(), "initial");

                let ctx = ToolContext::new(dir.path()).unwrap();
                let b = git_blame(
                    &ctx,
                    GitBlameOptions {
                        path: "a.txt".into(),
                        ..GitBlameOptions::default()
                    },
                )
                .unwrap();
                assert_eq!(b.lines.len(), 3);
                assert_eq!(b.lines[0].line, 1);
                assert_eq!(b.lines[0].content, "alpha");
                assert_eq!(b.lines[0].hash.len(), $oid_len);
                assert_eq!(b.lines[2].content, "gamma");
            }

            #[test]
            fn branch_lists_and_marks_current() {
                let Some(dir) = setup() else {
                    return;
                };
                write(dir.path(), "a.txt", "x\n");
                git_add_all(dir.path());
                git_commit_msg(dir.path(), "initial");
                Command::new("git")
                    .arg("-C")
                    .arg(dir.path())
                    .args(["branch", "feat-a"])
                    .status()
                    .unwrap();
                Command::new("git")
                    .arg("-C")
                    .arg(dir.path())
                    .args(["branch", "feat-b"])
                    .status()
                    .unwrap();

                let ctx = ToolContext::new(dir.path()).unwrap();
                let b = git_branch(&ctx, GitBranchOptions::default()).unwrap();
                assert!(b.current.is_some());
                let current = b.current.clone().unwrap();
                let marked: Vec<&str> = b
                    .branches
                    .iter()
                    .filter(|x| x.current)
                    .map(|x| x.name.as_str())
                    .collect();
                assert_eq!(marked.len(), 1);
                assert_eq!(marked[0], current);
                assert!(b.branches.iter().any(|x| x.name == "feat-a"));
                assert!(b.branches.iter().any(|x| x.name == "feat-b"));
            }

            #[test]
            fn commit_creates_commit() {
                let Some(dir) = setup() else {
                    return;
                };
                write(dir.path(), "a.txt", "hello\n");
                git_add_all(dir.path());
                git_commit_msg(dir.path(), "initial");
                write(dir.path(), "b.txt", "new\n");
                git_add_all(dir.path());

                let ctx = ToolContext::new(dir.path()).unwrap();
                let r = git_commit(
                    &ctx,
                    GitCommitOptions {
                        message: "add b".to_string(),
                        files: vec!["b.txt".to_string()],
                        ..GitCommitOptions::default()
                    },
                )
                .unwrap();
                assert!(!r.dry_run);
                let hash = r.hash.as_ref().expect("commit hash");
                assert_eq!(hash.len(), $oid_len);
                assert_eq!(r.files_committed, vec!["b.txt".to_string()]);

                let l = git_log(&ctx, GitLogOptions::default()).unwrap();
                assert!(l.commits[0].message.contains("add b"));
            }

            #[test]
            fn branch_management_lifecycle() {
                use rtools::git::branch::management::{self, *};
                let Some(dir) = setup() else {
                    return;
                };
                write(dir.path(), "a.txt", "hello\n");
                git_add_all(dir.path());
                git_commit_msg(dir.path(), "initial");
                let ctx = ToolContext::new(dir.path()).unwrap();
                let path = dir.path().to_string_lossy().into_owned();
                let base = git_log(&ctx, GitLogOptions::default()).unwrap().commits[0]
                    .hash
                    .clone();
                assert_eq!(base.len(), $oid_len);

                // create (with --base <local branch> and --checkout) and
                // rename must resolve full object ids of the repository's
                // hash length instead of failing on 64-hex SHA-256 ids.
                let created = management::create(
                    &ctx,
                    CreateOptions {
                        path: path.clone(),
                        name: "topic".into(),
                        base: Some("main".into()),
                        checkout: true,
                    },
                )
                .unwrap();
                let ManagementResult::Create(c) = created.result else {
                    panic!("unexpected create report");
                };
                assert_eq!(c.branch, "topic");
                assert_eq!(c.commit, base);
                assert!(c.checked_out);

                write(dir.path(), "b.txt", "topic\n");
                git_add_all(dir.path());
                git_commit_msg(dir.path(), "topic commit");
                let topic_commit = git_log(&ctx, GitLogOptions::default()).unwrap().commits[0]
                    .hash
                    .clone();
                assert_eq!(topic_commit.len(), $oid_len);

                let renamed = management::rename(
                    &ctx,
                    RenameOptions {
                        path: path.clone(),
                        old_name: "topic".into(),
                        new_name: "topic2".into(),
                    },
                )
                .unwrap();
                let ManagementResult::Rename(r) = renamed.result else {
                    panic!("unexpected rename report");
                };
                assert_eq!(r.new_name, "topic2");
                assert_eq!(r.commit, topic_commit);

                // switch back to main
                let switched = management::checkout(
                    &ctx,
                    CheckoutOptions {
                        path: path.clone(),
                        name: "main".into(),
                    },
                )
                .unwrap();
                let ManagementResult::Checkout(ch) = switched.result else {
                    panic!("unexpected checkout report");
                };
                assert_eq!(ch.branch, "main");
                assert_eq!(ch.commit, base);

                // topic2 is not merged into main: refused without --force
                let refused = management::delete(
                    &ctx,
                    DeleteOptions {
                        path: path.clone(),
                        name: "topic2".into(),
                        remote: None,
                        force: false,
                    },
                );
                assert!(refused.is_err());
                let deleted = management::delete(
                    &ctx,
                    DeleteOptions {
                        path: path.clone(),
                        name: "topic2".into(),
                        remote: None,
                        force: true,
                    },
                )
                .unwrap();
                let ManagementResult::Delete(d) = deleted.result else {
                    panic!("unexpected delete report");
                };
                assert_eq!(d.commit, topic_commit);
                assert_eq!(d.merged, Some(false));
            }

            #[test]
            fn merge_plan_and_apply_use_format_aware_oids() {
                use rtools::git::branch::management::{self, *};
                use rtools::git::branch_ops::{apply_merge, merge_plan};
                let Some(dir) = setup() else {
                    return;
                };
                write(dir.path(), "a.txt", "base\n");
                std::fs::create_dir_all(dir.path().join(".rtools")).unwrap();
                write(
                    dir.path(),
                    ".rtools/branch.toml",
                    "[branch]\nname = \"main\"\npolicy = \"managed\"\n\n[paths]\ninclude = [\"**\"]\n",
                );
                git_add_all(dir.path());
                git_commit_msg(dir.path(), "base");
                let ctx = ToolContext::new(dir.path()).unwrap();
                let path = dir.path().to_string_lossy().into_owned();
                let base = git_log(&ctx, GitLogOptions::default()).unwrap().commits[0]
                    .hash
                    .clone();

                management::create(
                    &ctx,
                    CreateOptions {
                        path: path.clone(),
                        name: "feature".into(),
                        base: Some("main".into()),
                        checkout: true,
                    },
                )
                .unwrap();
                write(dir.path(), "feature.txt", "feature\n");
                git_add_all(dir.path());
                git_commit_msg(dir.path(), "feature");
                let feature_commit = git_log(&ctx, GitLogOptions::default()).unwrap().commits[0]
                    .hash
                    .clone();

                let plan = merge_plan(&ctx, &path, "feature", "main").unwrap();
                assert_eq!(plan.analysis, "fast-forward");
                assert_eq!(plan.merge_base.as_deref(), Some(base.as_str()));
                assert_eq!(plan.source_commit.as_deref(), Some(feature_commit.as_str()));
                assert!(plan.mergeable);
                assert!(plan
                    .expected_additions
                    .iter()
                    .any(|p| p == "feature.txt"));

                management::checkout(
                    &ctx,
                    CheckoutOptions {
                        path: path.clone(),
                        name: "main".into(),
                    },
                )
                .unwrap();
                let applied = apply_merge(&ctx, &path, "feature", "main", true).unwrap();
                assert!(applied.applied);
                assert!(applied.merge_performed);
                assert!(!applied.conflicted);
                assert!(applied.committed);
                assert_eq!(applied.merge_base.as_deref(), Some(base.as_str()));
                let log = git_log(&ctx, GitLogOptions::default()).unwrap();
                assert_eq!(log.commits[0].parents.len(), 2);
                assert_eq!(log.commits[0].hash.len(), $oid_len);
            }
        }
    };
}

sha_suite!(sha1_suite, "sha1", 40);
sha_suite!(sha256_suite, "sha256", 64);
