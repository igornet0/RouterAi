use serde::{Deserialize, Serialize};
use tiktoken_rs::{bpe_for_model, CoreBPE};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TokenizerKind {
    Approx,
    Cl100kBase,
    O200kBase,
}

impl Default for TokenizerKind {
    fn default() -> Self {
        Self::Cl100kBase
    }
}

pub struct Tokenizer {
    kind: TokenizerKind,
    bpe: Option<CoreBPE>,
}

impl Tokenizer {
    pub fn new(kind: TokenizerKind) -> anyhow::Result<Self> {
        let bpe = match kind {
            TokenizerKind::Approx => None,
        
            TokenizerKind::Cl100kBase => {
                Some(bpe_for_model("gpt-4")?.clone())
            }
        
            TokenizerKind::O200kBase => {
                Some(bpe_for_model("gpt-4o")?.clone())
            }
        };

        Ok(Self { kind, bpe })
    }

    pub fn kind(&self) -> TokenizerKind {
        self.kind
    }

    pub fn count(&self, text: &str) -> usize {
        match &self.bpe {
            Some(bpe) => bpe.encode_ordinary(text).len(),
            None => Self::approximate(text),
        }
    }

    fn approximate(text: &str) -> usize {
        if text.is_empty() {
            return 0;
        }

        text.chars().count().div_ceil(4)
    }
}