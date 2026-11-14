use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProjectStatistics {
    pub directories: usize,
    pub files: usize,

    pub total_lines: usize,
    pub non_empty_lines: usize,

    pub total_tokens: usize,
    pub total_bytes: u64,
}

impl ProjectStatistics {
    pub fn add_file(
        &mut self,
        lines: usize,
        non_empty_lines: usize,
        tokens: usize,
        bytes: u64,
    ) {
        self.files += 1;
        self.total_lines += lines;
        self.non_empty_lines += non_empty_lines;
        self.total_tokens += tokens;
        self.total_bytes += bytes;
    }

    pub fn add_directory(&mut self) {
        self.directories += 1;
    }

    pub fn merge(&mut self, other: &Self) {
        self.directories += other.directories;
        self.files += other.files;

        self.total_lines += other.total_lines;
        self.non_empty_lines += other.non_empty_lines;

        self.total_tokens += other.total_tokens;
        self.total_bytes += other.total_bytes;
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