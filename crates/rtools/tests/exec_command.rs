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
        assert!(
            err.to_string().contains("allowlist"),
            "got: {err}"
        );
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
        assert!(err.to_string().contains("allowlist"), "got: {err}");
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
        assert!(
            err.to_string().contains("denylist"),
            "got: {err}"
        );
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
