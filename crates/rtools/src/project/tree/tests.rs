use super::{
    scanner::TreeOptions,
    tokenizer::{Tokenizer, TokenizerKind},
};

#[test]
fn test_approx_tokenizer() {
    let tokenizer = Tokenizer::new(
        TokenizerKind::Approx
    )
    .unwrap();

    assert_eq!(tokenizer.count(""), 0);

    assert_eq!(tokenizer.count("1234"), 1);

    assert_eq!(tokenizer.count("12345678"), 2);
}

#[test]
fn test_tokenizer_kinds() {
    assert!(Tokenizer::new(
        TokenizerKind::Cl100kBase
    ).is_ok());

    assert!(Tokenizer::new(
        TokenizerKind::O200kBase
    ).is_ok());
}

#[test]
fn test_default_options() {
    let options = TreeOptions::default();

    assert_eq!(
        options.tokenizer,
        TokenizerKind::Cl100kBase
    );

    assert!(options.max_depth.is_none());

    assert!(!options.follow_symlinks);
}