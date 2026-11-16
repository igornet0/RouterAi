//! Tokenizer selection and counting.
//!
//! `tiktoken-rs 0.12.1` `bpe_for_model` returns `&'static CoreBPE`.
//! We store the reference directly and never clone.

use std::str::FromStr;

use serde::{Deserialize, Serialize};
use tiktoken_rs::{bpe_for_model, CoreBPE};

use super::report::{TokenizerInfo, TreeError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TokenizerKind {
    Approx,
    #[default]
    Cl100kBase,
    O200kBase,
}

impl TokenizerKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Approx => "approx",
            Self::Cl100kBase => "cl100k_base",
            Self::O200kBase => "o200k_base",
        }
    }
}

impl FromStr for TokenizerKind {
    type Err = TreeError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "approx" | "approximate" => Ok(Self::Approx),
            "cl100k" | "cl100k_base" => Ok(Self::Cl100kBase),
            "o200k" | "o200k_base" => Ok(Self::O200kBase),
            other => Err(TreeError::InvalidTokenizer(other.to_string())),
        }
    }
}

pub struct Tokenizer {
    kind: TokenizerKind,
    bpe: Option<&'static CoreBPE>,
}

impl Tokenizer {
    pub fn new(kind: TokenizerKind) -> Result<Self, TreeError> {
        let bpe = match kind {
            TokenizerKind::Approx => None,
            TokenizerKind::Cl100kBase => Some(
                bpe_for_model("gpt-4")
                    .map_err(|e| TreeError::InvalidTokenizer(format!("cl100k_base: {e}")))?,
            ),
            TokenizerKind::O200kBase => Some(
                bpe_for_model("gpt-4o")
                    .map_err(|e| TreeError::InvalidTokenizer(format!("o200k_base: {e}")))?,
            ),
        };
        Ok(Self { kind, bpe })
    }

    pub fn kind(&self) -> TokenizerKind {
        self.kind
    }

    pub fn info(&self) -> TokenizerInfo {
        TokenizerInfo {
            name: self.kind.as_str().to_string(),
            approximate: matches!(self.kind, TokenizerKind::Approx),
        }
    }

    pub fn count(&self, text: &str) -> u64 {
        match self.bpe {
            Some(bpe) => bpe.encode_ordinary(text).len() as u64,
            None => Self::approximate(text),
        }
    }

    fn approximate(text: &str) -> u64 {
        if text.is_empty() {
            return 0;
        }
        text.chars().count().div_ceil(4) as u64
    }
}
