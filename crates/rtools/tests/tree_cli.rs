//! CLI integration tests. See Tree-TZ §5.4, §11 P0, §12.

use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rtools")
}

#[test]
fn tree_dot_returns_zero_and_stdout() {
    let out = Command::new(bin())
        .args(["tree", "."])
        .output()
        .expect("spawn rtools");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!out.stdout.is_empty(), "stdout is empty");
}

#[test]
fn pretty_without_json_is_usage_error() {
    let out = Command::new(bin())
        .args(["tree", ".", "--pretty"])
        .output()
        .expect("spawn rtools");
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn summary_with_depth_is_usage_error() {
    let out = Command::new(bin())
        .args(["tree", ".", "--summary", "--depth", "1"])
        .output()
        .expect("spawn rtools");
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn invalid_regex_is_usage_error() {
    let out = Command::new(bin())
        .args(["tree", ".", "-I", "(["])
        .output()
        .expect("spawn rtools");
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn json_format_is_valid_json() {
    let out = Command::new(bin())
        .args(["tree", ".", "--format", "json"])
        .output()
        .expect("spawn rtools");
    assert!(out.status.success());
    let v: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("stdout is valid JSON");
    assert_eq!(v["schema_version"], 1);
    assert_eq!(v["root_node"]["path"], ".");
}

#[test]
fn csv_format_has_expected_header() {
    let out = Command::new(bin())
        .args(["tree", ".", "--format", "csv"])
        .output()
        .expect("spawn rtools");
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    let first = s.lines().next().unwrap_or("");
    assert_eq!(
        first,
        "path,depth,type,size_bytes,lines,non_empty_lines,code_lines,comment_lines,blank_lines,tokens,skipped_reason"
    );
}

#[test]
fn ndjson_starts_with_meta_ends_with_summary() {
    let out = Command::new(bin())
        .args(["tree", ".", "--format", "ndjson"])
        .output()
        .expect("spawn rtools");
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    let mut lines = s.lines();
    let first = lines.next().expect("first line");
    assert!(first.contains("\"type\":\"meta\""), "got: {first}");
    let last = s.lines().last().unwrap_or("");
    assert!(last.contains("\"type\":\"summary\""), "got: {last}");
}

#[test]
fn summary_text_has_no_tree_connectors() {
    let out = Command::new(bin())
        .args(["tree", ".", "--summary"])
        .output()
        .expect("spawn rtools");
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(!s.contains("├──"));
    assert!(!s.contains("└──"));
}

#[test]
fn missing_path_is_runtime_error() {
    let out = Command::new(bin())
        .args(["tree", "__definitely_not_here__"])
        .output()
        .expect("spawn rtools");
    assert_eq!(out.status.code(), Some(1));
}