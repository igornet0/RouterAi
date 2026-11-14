//! Library-level format tests. See Tree-TZ §7, §12 (J/C/N).

use std::path::PathBuf;

use rtools::project::tree::{
    format_csv, format_json, format_ndjson, scan, TokenizerKind, TreeOptions,
};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn approx_report() -> rtools::project::tree::TreeReport {
    let opts = TreeOptions {
        tokenizer: TokenizerKind::Approx,
        ..TreeOptions::default()
    };
    scan(root(), opts).expect("scan")
}

#[test]
fn json_parses_and_has_expected_fields() {
    let r = approx_report();
    let s = format_json(&r, false).expect("json");
    let v: serde_json::Value = serde_json::from_str(&s).expect("parse");
    assert_eq!(v["schema_version"], 1);
    assert_eq!(v["root_node"]["path"], ".");
    assert_eq!(v["tokenizer"]["name"], "approx");
    assert_eq!(v["tokenizer"]["approximate"], true);
    assert!(v["options"].is_object());
    assert!(v["warnings"].is_object());
    assert!(v["skipped"].is_object());
    assert!(v["statistics"].is_object());
}

#[test]
fn json_compact_and_pretty_are_equivalent() {
    let r = approx_report();
    let compact = format_json(&r, false).expect("compact");
    let pretty = format_json(&r, true).expect("pretty");
    let a: serde_json::Value = serde_json::from_str(&compact).unwrap();
    let b: serde_json::Value = serde_json::from_str(&pretty).unwrap();
    assert_eq!(a, b);
}

#[test]
fn csv_round_trip_through_csv_crate() {
    let r = approx_report();
    let s = format_csv(&r).expect("csv");
    let mut rdr = csv::Reader::from_reader(s.as_bytes());
    let headers = rdr.headers().expect("headers").clone();
    assert_eq!(headers.len(), 11);
    let mut count = 0;
    for rec in rdr.records() {
        let _ = rec.expect("record");
        count += 1;
    }
    assert!(count >= 1, "expected at least one record");
}

#[test]
fn ndjson_each_line_is_json() {
    let r = approx_report();
    let s = format_ndjson(&r).expect("ndjson");
    let mut lines = s.lines();
    assert!(lines.clone().count() > 0);
    for line in &mut lines {
        let _: serde_json::Value = serde_json::from_str(line).expect("valid json");
    }
}