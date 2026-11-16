use super::filters::{split_includes, FileFilters};
use super::report::TreeOptions;
use super::scanner::scan;
use super::tokenizer::{Tokenizer, TokenizerKind};

#[test]
fn exclude_regex_matches_components() {
    let f = FileFilters::new(&[r"^(?:\.git|target|node_modules)$".into()], &[]).unwrap();
    assert!(f.is_excluded_path(std::path::Path::new("target")));
    assert!(f.is_excluded_path(std::path::Path::new("crates/x/target")));
    assert!(f.is_excluded_path(std::path::Path::new(".git/HEAD")));
    assert!(!f.is_excluded_path(std::path::Path::new("targets")));
    assert!(!f.is_excluded_path(std::path::Path::new("src/main.rs")));
}

#[test]
fn include_glob_filters_files_only() {
    let f = FileFilters::new(&[], &["*.rs".into(), "*.py".into()]).unwrap();
    assert!(f.is_included_path(std::path::Path::new("src/main.rs")));
    assert!(f.is_included_path(std::path::Path::new("deep/nested/x.py")));
    assert!(!f.is_included_path(std::path::Path::new("Cargo.toml")));
}

#[test]
fn split_includes_respects_braces() {
    assert_eq!(split_includes("*.rs,*.py"), vec!["*.rs", "*.py"]);
    assert_eq!(split_includes("*.{rs,py},*.ts"), vec!["*.{rs,py}", "*.ts"]);
    assert_eq!(split_includes(" , "), Vec::<String>::new());
    assert_eq!(split_includes(""), Vec::<String>::new());
}

#[test]
fn statistics_invariants_hold_for_fixture() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.rs"), "fn main() {}\n// note\n\n").unwrap();
    std::fs::write(dir.path().join("b.txt"), "hello\n").unwrap();
    let opts = TreeOptions {
        tokenizer: TokenizerKind::Approx,
        ..TreeOptions::default()
    };
    let r = scan(dir.path(), opts).unwrap();
    let s = &r.statistics;
    assert_eq!(s.total_lines, s.non_empty_lines + s.blank_lines);
    assert_eq!(s.non_empty_lines, s.code_lines + s.comment_lines);
    assert!(s.total_bytes >= s.text_bytes);
    assert_eq!(r.skipped.total_files, s.skipped_files);
    assert_eq!(r.root_node.size_bytes, s.total_bytes);
}

#[test]
fn filter_matched_counts_excludes_and_includes() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("skipme")).unwrap();
    std::fs::write(dir.path().join("keep.rs"), "").unwrap();
    let opts = TreeOptions {
        excludes: vec![r"^(?:skipme)$".into()],
        includes: vec!["*.rs".into()],
        tokenizer: TokenizerKind::Approx,
        ..TreeOptions::default()
    };
    let r = scan(dir.path(), opts).unwrap();
    assert_eq!(r.filter_matches.excluded_paths, 1);
    assert_eq!(r.filter_matches.included_files, 1);
}

#[test]
fn test_approx_tokenizer() {
    let tokenizer = Tokenizer::new(TokenizerKind::Approx).expect("approx tokenizer builds");

    assert_eq!(tokenizer.count(""), 0);
    assert_eq!(tokenizer.count("1234"), 1);
    assert_eq!(tokenizer.count("12345678"), 2);
}

#[test]
fn test_tokenizer_kinds() {
    assert!(Tokenizer::new(TokenizerKind::Cl100kBase).is_ok());
    assert!(Tokenizer::new(TokenizerKind::O200kBase).is_ok());
}

#[test]
fn test_default_options() {
    let options = TreeOptions::default();

    assert_eq!(options.tokenizer, TokenizerKind::Cl100kBase);
    assert!(options.max_depth.is_none());
    assert!(!options.follow_symlinks);
    assert!(!options.include_hidden);
    assert!(options.respect_gitignore);
    assert_eq!(options.max_file_size, 2 * 1024 * 1024);
    assert_eq!(options.max_nodes, 100_000);
    assert!(!options.summary);
}
