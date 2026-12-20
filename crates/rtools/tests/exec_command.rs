//! Integration tests for `exec.command` (P7).

#[cfg(unix)]
mod unix {
    use rtools::execution::command::run_command;
    use rtools::execution::policy::ShellPolicy;
    use std::collections::BTreeMap;
    use std::time::{Duration, Instant};
    use tempfile::TempDir;

    fn dir() -> TempDir {
        TempDir::new().unwrap()
    }

    fn argv(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn allowlist_denies_unlisted_binary() {
        let d = dir();
        let policy = ShellPolicy::with_allowed(["rustc"]);
        let err = run_command(
            &policy,
            d.path(),
            d.path(),
            &argv(&["echo", "hi"]),
            Duration::from_secs(1),
            &BTreeMap::new(),
            None,
        )
        .unwrap_err();
        assert!(err.to_string().contains("allow-list"), "got: {err}");
    }

    #[test]
    fn empty_allowlist_is_permissive_only_via_env() {
        let d = dir();
        let policy = ShellPolicy::with_allowed(Vec::<String>::new());
        let err = run_command(
            &policy,
            d.path(),
            d.path(),
            &argv(&["echo", "hi"]),
            Duration::from_secs(1),
            &BTreeMap::new(),
            None,
        )
        .unwrap_err();
        assert!(err.to_string().contains("allow-list"), "got: {err}");
    }

    #[test]
    fn echo_succeeds_with_allowlist() {
        let d = dir();
        let policy = ShellPolicy::with_allowed(["echo"]);
        let r = run_command(
            &policy,
            d.path(),
            d.path(),
            &argv(&["echo", "hello world"]),
            Duration::from_secs(5),
            &BTreeMap::new(),
            None,
        )
        .unwrap();
        assert_eq!(r.exit_code, 0);
        assert_eq!(r.stdout.trim(), "hello world");
        assert!(!r.timed_out);
        assert!(!r.stdout_truncated);
    }

    #[test]
    fn denylist_blocks_dangerous_argument() {
        let d = dir();
        let policy = ShellPolicy::with_allowed(["echo"]);
        let err = run_command(
            &policy,
            d.path(),
            d.path(),
            &argv(&["echo", "rm -rf /"]),
            Duration::from_secs(1),
            &BTreeMap::new(),
            None,
        )
        .unwrap_err();
        assert!(err.to_string().contains("denied pattern"), "got: {err}");
    }

    #[test]
    fn workspace_confinement_blocks_escape() {
        let d = dir();
        let policy = ShellPolicy::with_allowed(["echo"]);
        let outside = std::env::temp_dir();
        let err = run_command(
            &policy,
            d.path(),
            &outside,
            &argv(&["echo", "hi"]),
            Duration::from_secs(1),
            &BTreeMap::new(),
            None,
        )
        .unwrap_err();
        let msg = err.to_string().to_lowercase();
        assert!(
            msg.contains("outside") || msg.contains("workspace"),
            "got: {err}"
        );
    }

    #[test]
    fn timeout_kills_process() {
        let d = dir();
        let policy = ShellPolicy::with_allowed(["sleep"]);
        let start = Instant::now();
        let r = run_command(
            &policy,
            d.path(),
            d.path(),
            &argv(&["sleep", "10"]),
            Duration::from_millis(300),
            &BTreeMap::new(),
            None,
        )
        .unwrap();
        assert!(r.timed_out, "expected timed_out=true");
        assert_eq!(r.exit_code, 124);
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "timeout did not fire fast enough: {:?}",
            start.elapsed()
        );
    }

    #[test]
    fn test_exec_timeout_kills_process_tree() {
        // BUG-06: a shell that spawns a background grandchild (`sleep & wait`)
        // must have the whole process group killed on timeout; otherwise the
        // grandchild keeps the stdout/stderr pipes open and the call blocks
        // until `sleep` exits on its own.
        let d = dir();
        let policy = ShellPolicy::with_allowed(["sh"]);
        let start = Instant::now();
        let r = run_command(
            &policy,
            d.path(),
            d.path(),
            &argv(&["sh", "-c", "sleep 5 & wait"]),
            Duration::from_millis(300),
            &BTreeMap::new(),
            None,
        )
        .unwrap();
        let elapsed = start.elapsed();
        assert!(r.timed_out, "expected timed_out=true");
        assert_eq!(r.exit_code, 124);
        assert!(
            elapsed < Duration::from_secs(3),
            "process tree was not killed on timeout: {:?}",
            elapsed
        );

        // Nested subshell + background grandchild.
        let start = Instant::now();
        let r = run_command(
            &policy,
            d.path(),
            d.path(),
            &argv(&["sh", "-c", "(sleep 5; echo leaked) & wait"]),
            Duration::from_millis(300),
            &BTreeMap::new(),
            None,
        )
        .unwrap();
        assert!(r.timed_out);
        assert_eq!(r.exit_code, 124);
        assert!(!r.stdout.contains("leaked"), "stdout: {}", r.stdout);
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "nested process tree was not killed on timeout: {:?}",
            start.elapsed()
        );

        // Pipe-holding grandchild: the shell exits immediately while a
        // background grandchild keeps stdout open. Output written before the
        // shell exited must still be captured.
        let r = run_command(
            &policy,
            d.path(),
            d.path(),
            &argv(&["sh", "-c", "sleep 5 & echo done"]),
            Duration::from_secs(10),
            &BTreeMap::new(),
            None,
        )
        .unwrap();
        assert!(
            r.stdout.contains("done"),
            "stdout should contain output written before the grandchild holds the pipe: {:?}",
            r.stdout
        );
    }

    #[test]
    fn test_exec_propagates_exit_code() {
        // BUG-04 library side: a failing command reports its exit code.
        let d = dir();
        let policy = ShellPolicy::with_allowed(["sh"]);
        let r = run_command(
            &policy,
            d.path(),
            d.path(),
            &argv(&["sh", "-c", "exit 3"]),
            Duration::from_secs(5),
            &BTreeMap::new(),
            None,
        )
        .unwrap();
        assert_eq!(r.exit_code, 3);
        assert!(!r.timed_out);
    }

    #[test]
    fn env_sanitize_strips_secrets_keeps_plain() {
        let d = dir();
        std::env::set_var("RT_P7_SECRET", "must-be-stripped");
        std::env::set_var("RT_P7_PLAIN", "must-be-kept");
        let policy = ShellPolicy::with_allowed(["env"]);
        let r = run_command(
            &policy,
            d.path(),
            d.path(),
            &argv(&["env"]),
            Duration::from_secs(5),
            &BTreeMap::new(),
            None,
        )
        .unwrap();
        std::env::remove_var("RT_P7_SECRET");
        std::env::remove_var("RT_P7_PLAIN");
        assert_eq!(r.exit_code, 0);
        assert!(!r.stdout.contains("must-be-stripped"));
        assert!(r.stdout.contains("must-be-kept"));
    }

    #[test]
    fn extra_env_is_injected() {
        let d = dir();
        let policy = ShellPolicy::with_allowed(["env"]);
        let mut extra = BTreeMap::new();
        extra.insert("RT_P7_INJECTED".to_string(), "ok-value".to_string());
        let r = run_command(
            &policy,
            d.path(),
            d.path(),
            &argv(&["env"]),
            Duration::from_secs(5),
            &extra,
            None,
        )
        .unwrap();
        assert!(r.stdout.contains("RT_P7_INJECTED=ok-value"));
    }
}

#[cfg(unix)]
mod policy_security {
    use rtools::execution::command::run_command;
    use rtools::execution::policy::ShellPolicy;
    use std::collections::BTreeMap;
    use std::time::Duration;
    use tempfile::TempDir;

    fn argv(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn test_exec_rejects_shell_wrapper_for_non_shell_allowlist() {
        // SEC-05: a non-shell allowlist must not be bypassed by pointing at a
        // shell or a wrapper binary.
        let d = TempDir::new().unwrap();
        let policy = ShellPolicy::with_allowed(["echo"]);
        // `sh` is not in the allowlist at all.
        let err = run_command(
            &policy,
            d.path(),
            d.path(),
            &argv(&["sh", "-c", "echo hi"]),
            Duration::from_secs(2),
            &BTreeMap::new(),
            None,
        )
        .unwrap_err();
        assert!(err.to_string().contains("allowlist"), "got: {err}");

        // Wrappers cannot be allowlisted even explicitly.
        for wrapper in ["env", "xargs", "nohup"] {
            let policy = ShellPolicy::with_allowed([wrapper]);
            let err = run_command(
                &policy,
                d.path(),
                d.path(),
                &argv(&[wrapper, "echo", "hi"]),
                Duration::from_secs(2),
                &BTreeMap::new(),
                None,
            )
            .unwrap_err();
            assert!(
                err.to_string().contains("wrapper"),
                "wrapper {wrapper} should be rejected, got: {err}"
            );
        }

        // A shell name that is not itself allowlisted is rejected even if the
        // allowlist names some other shell (no cross-shell fallback).
        let policy = ShellPolicy::with_allowed(["bash"]);
        let err = run_command(
            &policy,
            d.path(),
            d.path(),
            &argv(&["sh", "-c", "echo hi"]),
            Duration::from_secs(2),
            &BTreeMap::new(),
            None,
        )
        .unwrap_err();
        assert!(err.to_string().contains("allowlist"), "got: {err}");
    }

    #[test]
    fn test_exec_rejects_symlink_impersonation() {
        // SEC-05: a symlink named like an allowed binary but pointing at a
        // shell must not pass the allowlist check.
        let d = TempDir::new().unwrap();
        let fake = d.path().join("echo");
        std::os::unix::fs::symlink("/bin/sh", &fake).unwrap();
        let policy = ShellPolicy::with_allowed(["echo"]);
        let err = run_command(
            &policy,
            d.path(),
            d.path(),
            &argv(&[fake.to_str().unwrap(), "-c", "echo hi"]),
            Duration::from_secs(2),
            &BTreeMap::new(),
            None,
        )
        .unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("resolves") || msg.contains("allowlist"),
            "expected symlink impersonation rejection, got: {msg}"
        );
    }

    #[test]
    fn test_exec_env_sanitize_extra_secrets() {
        // SEC-06: password/credential-like variables are stripped.
        let d = TempDir::new().unwrap();
        let vars = [
            ("RT_P8_PASSWORD", "pw1"),
            ("RT_P8_PASS", "pw2"),
            ("RT_P8_PASSWD", "pw3"),
            ("RT_P8_CREDENTIAL", "pw4"),
            ("RT_P8_CREDENTIALS_FILE", "pw5"),
            ("RT_P8_AUTH", "pw6"),
            ("RT_P8_COOKIE", "pw7"),
            ("RT_P8_PRIVATE_KEY", "pw8"),
            ("RT_P8_API_KEY", "pw9"),
            ("RT_P8_DB_PASSWORD_EXTRA", "pw10"),
        ];
        for (k, v) in vars {
            std::env::set_var(k, v);
        }
        std::env::set_var("RT_P8_PLAIN", "kept");
        let policy = ShellPolicy::with_allowed(["env"]);
        let r = run_command(
            &policy,
            d.path(),
            d.path(),
            &argv(&["env"]),
            Duration::from_secs(5),
            &BTreeMap::new(),
            None,
        )
        .unwrap();
        for (k, _) in vars {
            std::env::remove_var(k);
        }
        std::env::remove_var("RT_P8_PLAIN");
        for (_, v) in vars {
            assert!(!r.stdout.contains(v), "secret {v} leaked:\n{}", r.stdout);
        }
        assert!(r.stdout.contains("RT_P8_PLAIN=kept"));
    }
}
