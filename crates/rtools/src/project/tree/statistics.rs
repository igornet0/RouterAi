//! Aggregated project statistics.
//!
//! See Tree-TZ §4.5. Invariants (asserted in tests, not in release):
//!
//! - `total_lines == non_empty_lines + blank_lines`
//! - `non_empty_lines == code_lines + comment_lines`
//! - `total_bytes >= text_bytes`
//! - `files + skipped_files == number of file entries`
//! - `root.size_bytes == total_bytes` (when not truncated)

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProjectStatistics {
    pub directories: u64,
    pub files: u64,
    pub skipped_files: u64,

    pub total_lines: u64,
    pub non_empty_lines: u64,
    pub code_lines: u64,
    pub comment_lines: u64,
    pub blank_lines: u64,

    pub total_tokens: u64,
    pub total_bytes: u64,
    pub text_bytes: u64,
}

impl ProjectStatistics {
    pub fn add_directory(&mut self) {
        self.directories += 1;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_file(
        &mut self,
        lines: u64,
        non_empty_lines: u64,
        code_lines: u64,
        comment_lines: u64,
        blank_lines: u64,
        tokens: u64,
        bytes: u64,
    ) {
        self.files += 1;
        self.total_lines += lines;
        self.non_empty_lines += non_empty_lines;
        self.code_lines += code_lines;
        self.comment_lines += comment_lines;
        self.blank_lines += blank_lines;
        self.total_tokens += tokens;
        self.total_bytes += bytes;
        self.text_bytes += bytes;
    }

    pub fn add_skipped_file(&mut self, size_bytes: u64) {
        self.skipped_files += 1;
        self.total_bytes += size_bytes;
    }

    pub fn merge(&mut self, other: &Self) {
        self.directories += other.directories;
        self.files += other.files;
        self.skipped_files += other.skipped_files;
        self.total_lines += other.total_lines;
        self.non_empty_lines += other.non_empty_lines;
        self.code_lines += other.code_lines;
        self.comment_lines += other.comment_lines;
        self.blank_lines += other.blank_lines;
        self.total_tokens += other.total_tokens;
        self.total_bytes += other.total_bytes;
        self.text_bytes += other.text_bytes;
    }

    pub fn size_human(&self) -> String {
        let bytes = self.total_bytes as f64;
        if bytes >= 1_048_576.0 {
            format!("{:.2} MB", bytes / 1_048_576.0)
        } else if bytes >= 1024.0 {
            format!("{:.2} KB", bytes / 1024.0)
        } else {
            format!("{} B", self.total_bytes)
        }
    }
}
