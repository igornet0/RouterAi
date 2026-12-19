//! Human-readable and JSON rendering for GitHub Issues output.
//!
//! Keeps all terminal presentation (colors, tables, links) out of the service
//! layer. Color is emitted only when stdout is a TTY and `NO_COLOR` is unset,
//! so piped output (tests, scripts) is plain text.

use std::io::IsTerminal;

use crate::github::error::GitHubError;
use crate::github::types::{
    CommentJson, IssueDetailJson, IssueJson, IssueListJson, LabelJson, LabelListJson,
    MilestoneJson, MilestoneListJson,
};

/// Maximum display width used when padding a field whose text was sanitized.
/// Padding must be computed on the sanitized text so control characters (which
/// may expand to `?`) never shift the layout.
fn clean(s: &str) -> String {
    sanitize_terminal_text(s)
}

/// Replace control characters in untrusted terminal text so data from GitHub
/// (titles, bodies, logs, labels, error messages, ...) cannot inject ANSI
/// escape sequences or other terminal control instructions.
///
/// * `\n` and `\t` are preserved.
/// * ANSI CSI (`ESC [ ... final`), OSC (`ESC ] ... BEL`/ST), DCS/PM/APC/SOS
///   and other two/three-byte `ESC` sequences are dropped.
/// * Any remaining C0 control character (`0x00..=0x1F`, `0x7F`) is replaced
///   with `?` so an attempt stays visible instead of silently disappearing.
/// * C1 controls (`U+0080..=U+009F`) are replaced with `?` as well.
pub fn sanitize_terminal_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\u{1b}' => {
                // ESC: drop the whole escape sequence.
                match chars.peek().copied() {
                    Some('[') => {
                        // CSI: parameter bytes 0x30-0x3F, intermediate 0x20-0x2F,
                        // final byte 0x40-0x7E.
                        chars.next();
                        while let Some(&c) = chars.peek() {
                            chars.next();
                            if ('\u{40}'..='\u{7e}').contains(&c) {
                                break;
                            }
                        }
                    }
                    Some(']') | Some('P') | Some('^') | Some('_') | Some('X') => {
                        // OSC / DCS / PM / APC / SOS: terminated by BEL or ST
                        // (`ESC \`), or end of input.
                        chars.next();
                        while let Some(c) = chars.next() {
                            if c == '\u{07}' {
                                break;
                            }
                            if c == '\u{1b}' && chars.peek() == Some(&'\\') {
                                chars.next();
                                break;
                            }
                        }
                    }
                    Some(c) if ('\u{20}'..='\u{2f}').contains(&c) => {
                        // Intermediate bytes then a final byte (two-byte ESC
                        // sequences such as `ESC ( B`).
                        chars.next();
                        while let Some(&c) = chars.peek() {
                            if ('\u{20}'..='\u{2f}').contains(&c) {
                                chars.next();
                            } else {
                                chars.next();
                                break;
                            }
                        }
                    }
                    Some(_) => {
                        // Two-byte ESC sequence (e.g. `ESC c`, `ESC 7`).
                        chars.next();
                    }
                    None => {}
                }
            }
            '\n' | '\t' => out.push(ch),
            '\u{00}'..='\u{1f}' | '\u{7f}' | '\u{80}'..='\u{9f}' => out.push('?'),
            c => out.push(c),
        }
    }
    out
}

/// ANSI color palette.
#[derive(Debug, Clone, Copy)]
pub struct Color {
    pub enabled: bool,
}

impl Color {
    /// Auto-detect: enabled only when stdout is a TTY and `NO_COLOR` is absent.
    pub fn auto() -> Self {
        Self {
            enabled: std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none(),
        }
    }

    pub fn off() -> Self {
        Self { enabled: false }
    }

    fn wrap(&self, code: &str, s: &str) -> String {
        // All colored output goes through here, so sanitizing here protects
        // every formatter that wraps untrusted text in a color.
        let clean = sanitize_terminal_text(s);
        if self.enabled {
            format!("\x1b[{code}m{clean}\x1b[0m")
        } else {
            clean
        }
    }

    pub fn green(&self, s: &str) -> String {
        self.wrap("32", s)
    }
    pub fn red(&self, s: &str) -> String {
        self.wrap("31", s)
    }
    pub fn yellow(&self, s: &str) -> String {
        self.wrap("33", s)
    }
    pub fn cyan(&self, s: &str) -> String {
        self.wrap("36", s)
    }
    pub fn dim(&self, s: &str) -> String {
        self.wrap("2", s)
    }
    pub fn bold(&self, s: &str) -> String {
        self.wrap("1", s)
    }
}

/// Renderer.
#[derive(Debug, Clone, Copy)]
pub struct OutputFormatter {
    color: Color,
}

impl Default for OutputFormatter {
    fn default() -> Self {
        Self::auto()
    }
}

impl OutputFormatter {
    pub fn auto() -> Self {
        Self {
            color: Color::auto(),
        }
    }

    pub fn plain() -> Self {
        Self {
            color: Color::off(),
        }
    }

    pub fn with_color(color: Color) -> Self {
        Self { color }
    }

    fn state_badge(&self, state: &str) -> String {
        match state {
            "open" => self.color.green("OPEN"),
            "closed" => self.color.red("CLOSED"),
            other => self.color.yellow(&other.to_uppercase()),
        }
    }

    fn date_short(s: &str) -> &str {
        s.get(..10).unwrap_or(s)
    }

    fn truncate(s: &str, max: usize) -> String {
        let single = sanitize_terminal_text(s).replace(['\n', '\r'], " ");
        if single.chars().count() <= max {
            single
        } else {
            let cut: String = single.chars().take(max.saturating_sub(1)).collect();
            format!("{cut}…")
        }
    }

    /// Compact table: `#1234  OPEN    @alice   2026-01-02  title  [labels]`.
    pub fn issue_table(&self, list: &IssueListJson) -> String {
        if list.items.is_empty() {
            return format!("No issues found in {}.\n", list.repository);
        }
        let mut out = String::new();
        let num_w = list
            .items
            .iter()
            .map(|i| format!("#{}", i.number).len())
            .max()
            .unwrap_or(4);
        let author_w = list
            .items
            .iter()
            .map(|i| i.author.len() + 1)
            .max()
            .unwrap_or(1);
        for issue in &list.items {
            let num = format!("#{}", issue.number);
            let author = format!("@{}", issue.author);
            let state = self.state_badge(&issue.state);
            let state_plain = if issue.state == "open" {
                "OPEN  "
            } else {
                "CLOSED"
            };
            let date = clean(Self::date_short(issue.created_at.as_deref().unwrap_or("")));
            let labels = if issue.labels.is_empty() {
                String::new()
            } else {
                format!(
                    "  {}",
                    self.color.cyan(&format!("[{}]", issue.labels.join(", ")))
                )
            };
            let assignees = if issue.assignees.is_empty() {
                String::new()
            } else {
                format!(
                    "  {}",
                    self.color.dim(&format!(
                        "→ {}",
                        issue
                            .assignees
                            .iter()
                            .map(|a| format!("@{a}"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))
                )
            };
            let _ = state_plain;
            out.push_str(&format!(
                "{num:<num_w$}  {state}  {author:<author_w$}  {date}  {}{labels}{assignees}\n",
                clean(&issue.title)
            ));
        }
        out.push_str(&format!(
            "{} issue(s) in {}\n",
            list.items.len(),
            clean(&list.repository)
        ));
        out
    }

    /// Detailed view of one issue with comments.
    pub fn issue_detail(&self, detail: &IssueDetailJson) -> String {
        let issue = &detail.issue;
        let mut out = String::new();
        out.push_str(&format!(
            "{} {}  {}\n",
            self.color.bold(&format!("#{}", issue.number)),
            self.state_badge(&issue.state),
            self.color.bold(&issue.title)
        ));
        out.push_str(&format!(
            "  {} {}\n",
            self.color.dim("url:      "),
            self.color.cyan(&issue.url)
        ));
        out.push_str(&format!(
            "  {} @{}\n",
            self.color.dim("author:   "),
            clean(&issue.author)
        ));
        let assignees = if issue.assignees.is_empty() {
            "—".to_string()
        } else {
            issue
                .assignees
                .iter()
                .map(|a| format!("@{a}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        out.push_str(&format!(
            "  {} {}\n",
            self.color.dim("assignees:"),
            clean(&assignees)
        ));
        let labels = if issue.labels.is_empty() {
            "—".to_string()
        } else {
            issue.labels.join(", ")
        };
        out.push_str(&format!(
            "  {} {}\n",
            self.color.dim("labels:   "),
            self.color.cyan(&labels)
        ));
        if let Some(m) = &issue.milestone {
            out.push_str(&format!(
                "  {} {}\n",
                self.color.dim("milestone:"),
                clean(m)
            ));
        }
        out.push_str(&format!(
            "  {} {}\n",
            self.color.dim("created:  "),
            clean(issue.created_at.as_deref().unwrap_or("—"))
        ));
        out.push_str(&format!(
            "  {} {}\n",
            self.color.dim("updated:  "),
            clean(issue.updated_at.as_deref().unwrap_or("—"))
        ));
        if let Some(closed) = &issue.closed_at {
            out.push_str(&format!(
                "  {} {}\n",
                self.color.dim("closed:   "),
                clean(closed)
            ));
        }
        out.push_str(&format!("\n{}\n", self.color.dim("── Description ──")));
        if issue.body.trim().is_empty() {
            out.push_str("(no description)\n");
        } else {
            out.push_str(&sanitize_terminal_text(issue.body.trim_end()));
            out.push('\n');
        }
        out.push_str(&format!(
            "\n{}\n",
            self.color
                .dim(&format!("── Comments ({}) ──", detail.comments.len()))
        ));
        if detail.comments.is_empty() {
            out.push_str("(no comments)\n");
        } else {
            for (i, c) in detail.comments.iter().enumerate() {
                out.push_str(&self.comment_block(i + 1, c));
                out.push('\n');
            }
        }
        out
    }

    fn comment_block(&self, index: usize, c: &CommentJson) -> String {
        let mut out = String::new();
        // Header: `[1] @login` then the timestamp on its own line.
        out.push_str(&format!(
            "{} {}\n",
            self.color.bold(&format!("[{index}]")),
            self.color.bold(&format!("@{}", c.author))
        ));
        out.push_str(&self.color.dim(c.created_at.as_deref().unwrap_or("")));
        out.push('\n');
        out.push_str(&sanitize_terminal_text(c.body.trim_end()));
        out.push('\n');
        if let Some(url) = &c.url {
            out.push_str(&self.color.dim(url));
            out.push('\n');
        }
        out.push_str(&self.color.dim("--------------------------------"));
        out
    }

    /// Comments list:
    ///
    /// ```text
    /// Issue #15 — Comments
    /// [1] igornet0
    /// 2026-12-19 10:30
    /// Fixed network discovery.
    /// https://github.com/o/r/issues/15#issuecomment-1
    /// --------------------------------
    /// ```
    pub fn comment_list(&self, _repository: &str, issue: u64, comments: &[CommentJson]) -> String {
        let mut out = format!(
            "{}\n",
            self.color.bold(&format!("Issue #{issue} — Comments"))
        );
        if comments.is_empty() {
            out.push_str("(no comments)\n");
            return out;
        }
        for (i, c) in comments.iter().enumerate() {
            out.push_str(&self.comment_block(i + 1, c));
            out.push('\n');
        }
        out
    }

    /// Confirmation after creating a comment.
    pub fn comment_created(&self, repository: &str, issue: u64, c: &CommentJson) -> String {
        let mut out = format!(
            "{} comment created on {} #{issue}\n",
            self.color.green("✓"),
            clean(repository)
        );
        if let Some(url) = &c.url {
            out.push_str(&format!("  {}\n", self.color.cyan(url)));
        }
        out
    }

    /// `rtools git github check` report.
    pub fn github_check(&self, check: &crate::github::GitHubCheckJson) -> String {
        let mark = |ok: bool| -> String {
            if ok {
                self.color.green("✓")
            } else {
                self.color.red("✗")
            }
        };
        let yes_no = |ok: bool| if ok { "ok" } else { "failed" };
        let mut out = String::new();
        out.push_str(&format!(
            "{} API: {} ({})\n",
            mark(check.api_reachable),
            clean(&check.api_url),
            yes_no(check.api_reachable)
        ));
        let token_state = if !check.token_present {
            "no token configured".to_string()
        } else if check.token_valid {
            format!(
                "valid, user: {}",
                clean(check.username.as_deref().unwrap_or("?"))
            )
        } else {
            "invalid or rejected".to_string()
        };
        out.push_str(&format!(
            "{} Token: {token_state}\n",
            mark(check.token_valid)
        ));
        match &check.repository {
            Some(repo) => out.push_str(&format!(
                "{} Repository: {} ({})\n",
                mark(check.repository_accessible),
                clean(repo),
                yes_no(check.repository_accessible)
            )),
            None => out.push_str("  Repository: (not resolved)\n"),
        }
        if let Some(msg) = &check.message {
            out.push_str(&format!("  {}\n", self.color.yellow(msg)));
        }
        out.push_str(&format!("Status: {}\n", clean(&check.status)));
        out
    }

    /// `rtools git repo info`.
    pub fn repo_info(&self, info: &crate::github::RepoInfoJson) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "{}  {}\n",
            self.color.bold(&info.full_name),
            if info.private {
                "(private)"
            } else {
                "(public)"
            }
        ));
        out.push_str(&format!(
            "  {} {}\n",
            self.color.dim("url:           "),
            clean(&info.url)
        ));
        if let Some(d) = &info.description {
            if !d.trim().is_empty() {
                out.push_str(&format!(
                    "  {} {}\n",
                    self.color.dim("description:   "),
                    clean(d)
                ));
            }
        }
        if let Some(b) = &info.default_branch {
            out.push_str(&format!(
                "  {} {}\n",
                self.color.dim("default branch:"),
                clean(b)
            ));
        }
        out
    }

    /// `rtools git repo url`.
    pub fn repo_url(&self, url: &crate::github::RepoUrlJson) -> String {
        format!("{}\n", clean(&url.url))
    }

    /// Confirmation after an issue was created / edited / closed / reopened.
    pub fn issue_changed(&self, action: &str, repository: &str, issue: &IssueJson) -> String {
        format!(
            "{} issue {} in {}: #{} {} ({})\n  {}\n",
            self.color.green("✓"),
            action,
            clean(repository),
            issue.number,
            clean(&issue.title),
            clean(&issue.state),
            self.color.cyan(&issue.url)
        )
    }

    /// Labels table.
    pub fn label_list(&self, list: &LabelListJson) -> String {
        if list.items.is_empty() {
            return format!("No labels in {}.\n", clean(&list.repository));
        }
        let name_w = list
            .items
            .iter()
            .map(|l| clean(&l.name).chars().count())
            .max()
            .unwrap_or(4);
        let mut out = String::new();
        for l in &list.items {
            let color = clean(l.color.as_deref().unwrap_or("------"));
            let desc = l.description.as_deref().unwrap_or("");
            out.push_str(&format!(
                "  {:<name_w$}  {}  {}\n",
                clean(&l.name),
                self.color.dim(&format!("#{color}")),
                Self::truncate(desc, 60)
            ));
        }
        out.push_str(&format!(
            "{} label(s) in {}\n",
            list.items.len(),
            clean(&list.repository)
        ));
        out
    }

    /// `milestone list` table:
    /// `#3  open    v2.0  1/4 issues  due 2026-06-30  description`.
    pub fn milestone_list(&self, list: &MilestoneListJson) -> String {
        if list.items.is_empty() {
            return format!("No milestones found in {}.\n", clean(&list.repository));
        }
        let num_w = list
            .items
            .iter()
            .map(|m| format!("#{}", m.number).len())
            .max()
            .unwrap_or(4);
        let title_w = list
            .items
            .iter()
            .map(|m| clean(&m.title).chars().count())
            .max()
            .unwrap_or(5)
            .max(5);
        let mut out = String::new();
        for m in &list.items {
            let state_plain = clean(&m.state).to_uppercase();
            let progress = format!("{}/{}", m.open_issues, m.closed_issues);
            let due = match m.due_on.as_deref() {
                Some(d) => format!("due {}", clean(Self::date_short(d))),
                None => "no due date".to_string(),
            };
            out.push_str(&format!(
                "{:<num_w$}  {:<8}  {:<title_w$}  {progress:>7} issues  {}\n",
                format!("#{}", m.number),
                self.state_badge(state_plain.trim()),
                self.color.cyan(&m.title),
                self.color.dim(&due),
            ));
        }
        out.push_str(&format!(
            "{} milestone(s) in {}\n",
            list.items.len(),
            clean(&list.repository)
        ));
        out
    }

    /// Detailed view of one milestone.
    pub fn milestone_detail(&self, repository: &str, m: &MilestoneJson) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "{} {}  {}\n",
            self.color.bold(&format!("#{}", m.number)),
            self.state_badge(&m.state),
            self.color.bold(&m.title)
        ));
        if let Some(url) = &m.url {
            out.push_str(&format!(
                "  {} {}\n",
                self.color.dim("url:      "),
                self.color.cyan(url)
            ));
        }
        out.push_str(&format!(
            "  {} {} open, {} closed\n",
            self.color.dim("progress: "),
            m.open_issues,
            m.closed_issues
        ));
        if let Some(due) = &m.due_on {
            out.push_str(&format!(
                "  {} {}\n",
                self.color.dim("due:      "),
                clean(due)
            ));
        }
        if let Some(created) = &m.created_at {
            out.push_str(&format!(
                "  {} {}\n",
                self.color.dim("created:  "),
                clean(created)
            ));
        }
        if let Some(updated) = &m.updated_at {
            out.push_str(&format!(
                "  {} {}\n",
                self.color.dim("updated:  "),
                clean(updated)
            ));
        }
        if let Some(closed) = &m.closed_at {
            out.push_str(&format!(
                "  {} {}\n",
                self.color.dim("closed:   "),
                clean(closed)
            ));
        }
        out.push_str(&format!(
            "  {} {}\n",
            self.color.dim("repository:"),
            clean(repository)
        ));
        let desc = m.description.as_deref().unwrap_or("").trim();
        if desc.is_empty() {
            out.push_str("\n(no description)\n");
        } else {
            out.push_str(&format!("\n{}\n", self.color.dim("── Description ──")));
            out.push_str(&clean(desc));
            out.push('\n');
        }
        out
    }

    /// Confirmation after a milestone was created / edited.
    pub fn milestone_changed(&self, action: &str, repository: &str, m: &MilestoneJson) -> String {
        format!(
            "{} milestone {} in {}: #{} {} ({})\n",
            self.color.green("✓"),
            action,
            clean(repository),
            m.number,
            clean(&m.title),
            clean(&m.state),
        )
    }

    pub fn milestone_deleted(&self, repository: &str, number: u64) -> String {
        format!(
            "{} milestone deleted in {}: #{}\n",
            self.color.green("✓"),
            clean(repository),
            number
        )
    }

    /// Detailed view of one label.
    pub fn label_detail(&self, repository: &str, l: &LabelJson) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "{}  {}\n",
            self.color.bold(&l.name),
            self.color
                .dim(&format!("#{}", l.color.as_deref().unwrap_or("------")))
        ));
        out.push_str(&format!(
            "  {} {}\n",
            self.color.dim("repository:"),
            clean(repository)
        ));
        if let Some(desc) = &l.description {
            out.push_str(&format!(
                "  {} {}\n",
                self.color.dim("description:"),
                if desc.trim().is_empty() {
                    "—".to_string()
                } else {
                    clean(desc)
                }
            ));
        }
        out
    }

    /// Confirmation after a label was created / edited / deleted.
    pub fn label_changed(&self, action: &str, repository: &str, l: &LabelJson) -> String {
        format!(
            "{} label {} in {}: {} {}\n",
            self.color.green("✓"),
            action,
            clean(repository),
            clean(&l.name),
            self.color
                .dim(&format!("#{}", l.color.as_deref().unwrap_or("------")))
        )
    }

    pub fn label_deleted(&self, repository: &str, name: &str) -> String {
        format!(
            "{} label deleted in {}: {}\n",
            self.color.green("✓"),
            clean(repository),
            clean(name)
        )
    }

    /// Generic API error message for stderr.
    pub fn error(&self, err: &GitHubError) -> String {
        let msg = sanitize_terminal_text(&err.to_string());
        match err {
            GitHubError::RateLimited { .. } => self.color.yellow(&format!("error: {msg}")),
            GitHubError::Unauthorized { .. } | GitHubError::Conflict { .. } => {
                self.color.red(&format!("error: {msg}"))
            }
            _ => format!("error: {msg}"),
        }
    }

    // -----------------------------------------------------------------------
    // Pull requests (`rtools git pr ...`)
    // -----------------------------------------------------------------------

    fn pr_state_badge(&self, state: &str) -> String {
        match state {
            "open" => self.color.green("OPEN  "),
            "draft" => self.color.cyan("DRAFT "),
            "merged" => self.color.yellow("MERGED"),
            "closed" => self.color.red("CLOSED"),
            other => self.color.yellow(&format!("{:<6}", other.to_uppercase())),
        }
    }

    fn mergeable_label(&self, pr: &crate::github::pr::PrJson) -> String {
        let state = clean(pr.mergeable_state.as_deref().unwrap_or(""));
        let state = state.as_str();
        match pr.mergeable {
            Some(true) if state == "clean" || state.is_empty() => self.color.green("mergeable"),
            Some(true) => format!("mergeable ({state})"),
            Some(false) if state == "dirty" => self.color.red("conflicts"),
            Some(false) => format!("not mergeable ({state})"),
            None if state == "unknown" || state.is_empty() => "unknown".to_string(),
            None => format!("unknown ({state})"),
        }
    }

    /// `pr list` table. One row per PR with number/title/state/author,
    /// `head → base` branches, reviewers, labels, comments and changed lines.
    pub fn pr_table(&self, list: &crate::github::pr::PrListJson) -> String {
        if list.items.is_empty() {
            return format!("No pull requests found in {}.\n", clean(&list.repository));
        }
        let mut out = String::new();
        let num_w = list
            .items
            .iter()
            .map(|p| format!("#{}", p.number).len())
            .max()
            .unwrap_or(4);
        let author_w = list
            .items
            .iter()
            .map(|p| p.author.len() + 1)
            .max()
            .unwrap_or(1);
        for pr in &list.items {
            let num = format!("#{}", pr.number);
            let author = format!("@{}", pr.author);
            let state = self.pr_state_badge(&pr.state);
            let date = clean(Self::date_short(pr.created_at.as_deref().unwrap_or("")));
            out.push_str(&format!(
                "{num:<num_w$}  {state}  {author:<author_w$}  {date}  {}\n",
                clean(&pr.title)
            ));
            let mut details: Vec<String> = vec![format!("{} → {}", pr.head, pr.base)];
            if pr.comments > 0 {
                details.push(format!("{} comments", pr.comments));
            }
            details.push(format!("+{} -{}", pr.additions, pr.deletions));
            if !pr.reviewers.is_empty() {
                details.push(format!(
                    "reviewers: {}",
                    pr.reviewers
                        .iter()
                        .map(|r| format!("@{r}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            if !pr.assignees.is_empty() {
                details.push(format!(
                    "assignees: {}",
                    pr.assignees
                        .iter()
                        .map(|a| format!("@{a}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            let labels = if pr.labels.is_empty() {
                String::new()
            } else {
                format!(
                    "  {}",
                    self.color.cyan(&format!("[{}]", pr.labels.join(", ")))
                )
            };
            out.push_str(&format!(
                "    {}{labels}\n",
                self.color.dim(&details.join("  ·  "))
            ));
        }
        out.push_str(&format!(
            "{} pull request(s) in {}\n",
            list.items.len(),
            clean(&list.repository)
        ));
        out
    }

    /// Detailed view of one pull request.
    pub fn pr_detail(&self, detail: &crate::github::pr::PrDetailJson) -> String {
        let pr = &detail.pull_request;
        let mut out = String::new();
        out.push_str(&format!(
            "{} {}  {}\n",
            self.color.bold(&format!("#{}", pr.number)),
            self.pr_state_badge(&pr.state),
            self.color.bold(&pr.title)
        ));
        out.push_str(&format!(
            "  {} {}\n",
            self.color.dim("url:        "),
            self.color.cyan(&pr.url)
        ));
        out.push_str(&format!(
            "  {} @{}\n",
            self.color.dim("author:     "),
            clean(&pr.author)
        ));
        out.push_str(&format!(
            "  {} {} → {}  (head {} @ {})\n",
            self.color.dim("branches:   "),
            clean(&pr.head),
            clean(&pr.base),
            clean(&pr.head),
            clean(pr.head_sha.get(..7).unwrap_or(&pr.head_sha))
        ));
        let list_or_dash = |items: &[String], prefix: &str| -> String {
            if items.is_empty() {
                "—".to_string()
            } else {
                items
                    .iter()
                    .map(|i| format!("{prefix}{i}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        };
        out.push_str(&format!(
            "  {} {}\n",
            self.color.dim("reviewers:  "),
            clean(&list_or_dash(&pr.reviewers, "@"))
        ));
        if !pr.reviewer_teams.is_empty() {
            out.push_str(&format!(
                "  {} {}\n",
                self.color.dim("teams:      "),
                clean(&pr.reviewer_teams.join(", "))
            ));
        }
        out.push_str(&format!(
            "  {} {}\n",
            self.color.dim("assignees:  "),
            clean(&list_or_dash(&pr.assignees, "@"))
        ));
        let labels = if pr.labels.is_empty() {
            "—".to_string()
        } else {
            self.color.cyan(&pr.labels.join(", "))
        };
        out.push_str(&format!("  {} {labels}\n", self.color.dim("labels:     ")));
        if let Some(m) = &pr.milestone {
            out.push_str(&format!(
                "  {} {}\n",
                self.color.dim("milestone:  "),
                clean(m)
            ));
        }
        out.push_str(&format!(
            "  {} {}  ({} on {} files, +{} -{})\n",
            self.color.dim("changes:    "),
            pr.commits
                .map(|c| format!("{c} commit(s)"))
                .unwrap_or_else(|| "commits n/a".to_string()),
            pr.comments,
            pr.changed_files,
            pr.additions,
            pr.deletions
        ));
        out.push_str(&format!(
            "  {} {}\n",
            self.color.dim("mergeable:  "),
            self.mergeable_label(pr)
        ));
        out.push_str(&format!(
            "  {} {}\n",
            self.color.dim("created:    "),
            clean(pr.created_at.as_deref().unwrap_or("—"))
        ));
        out.push_str(&format!(
            "  {} {}\n",
            self.color.dim("updated:    "),
            clean(pr.updated_at.as_deref().unwrap_or("—"))
        ));
        if let Some(closed) = &pr.closed_at {
            out.push_str(&format!(
                "  {} {}\n",
                self.color.dim("closed:     "),
                clean(closed)
            ));
        }
        if let Some(merged) = &pr.merged_at {
            out.push_str(&format!(
                "  {} {}\n",
                self.color.dim("merged:     "),
                clean(merged)
            ));
        }
        out.push_str(&format!("\n{}\n", self.color.dim("── Description ──")));
        if pr.body.trim().is_empty() {
            out.push_str("(no description)\n");
        } else {
            out.push_str(&sanitize_terminal_text(pr.body.trim_end()));
            out.push('\n');
        }
        out
    }

    /// `pr diff` output: the unified patch, with a truncation notice when the
    /// output exceeded `--max-bytes`.
    pub fn pr_diff(&self, diff: &crate::github::pr::PrDiffJson) -> String {
        let mut out = String::new();
        out.push_str(&sanitize_terminal_text(&diff.patch));
        if diff.patch.is_empty() {
            out.push_str(&format!(
                "No diff available for {} #{}.\n",
                clean(&diff.repository),
                diff.pull_request
            ));
        }
        if diff.truncated {
            out.push_str(&format!(
                "\n{} diff truncated at {} bytes ({} file(s) total); use `--max-bytes 0` for the full diff or `pr files` to list files\n",
                self.color.yellow("…"),
                diff.max_bytes,
                diff.files
            ));
        }
        out
    }

    /// `pr files` table: `status  path  +add -del  (previous path)`.
    pub fn pr_files(&self, files: &crate::github::pr::PrFilesJson) -> String {
        if files.items.is_empty() {
            return format!(
                "No files changed in {} #{}.\n",
                clean(&files.repository),
                files.pull_request
            );
        }
        let path_w = files
            .items
            .iter()
            .map(|f| clean(&f.filename).chars().count())
            .max()
            .unwrap_or(4);
        let mut out = String::new();
        for f in &files.items {
            let adds = self.color.green(&format!("+{}", f.additions));
            let dels = self.color.red(&format!("-{}", f.deletions));
            let rename = match &f.previous_filename {
                Some(prev) => format!("  (from {})", clean(prev)),
                None => String::new(),
            };
            out.push_str(&format!(
                "{:<9}  {:<path_w$}  {adds} {dels}{rename}\n",
                clean(&f.status),
                clean(&f.filename)
            ));
        }
        out.push_str(&format!(
            "{} file(s) changed, +{} -{} in {} #{}\n",
            files.count,
            files.total_additions,
            files.total_deletions,
            clean(&files.repository),
            files.pull_request
        ));
        out
    }

    /// `pr commits` list: short SHA, first line, author and date.
    pub fn pr_commits(&self, commits: &crate::github::pr::PrCommitsJson) -> String {
        if commits.items.is_empty() {
            return format!(
                "No commits found in {} #{}.\n",
                clean(&commits.repository),
                commits.pull_request
            );
        }
        let mut out = String::new();
        for c in &commits.items {
            let short = clean(c.sha.get(..8).unwrap_or(&c.sha));
            let date = clean(Self::date_short(c.date.as_deref().unwrap_or("")));
            let by = match &c.author_login {
                Some(login) => format!("@{}", clean(login)),
                None => clean(&c.author_name),
            };
            out.push_str(&format!(
                "{}  {date}  {}  {}\n",
                self.color.yellow(&short),
                self.color.dim(&by),
                clean(&c.title)
            ));
        }
        out.push_str(&format!(
            "{} commit(s) in {} #{}\n",
            commits.count,
            clean(&commits.repository),
            commits.pull_request
        ));
        out
    }

    fn review_state_badge(&self, state: &str) -> String {
        match state {
            "APPROVED" => self.color.green("APPROVED"),
            "CHANGES_REQUESTED" => self.color.red("CHANGES_REQUESTED"),
            "COMMENTED" => self.color.cyan("COMMENTED"),
            "PENDING" => self.color.yellow("PENDING"),
            "DISMISSED" => self.color.dim("DISMISSED"),
            other => self.color.yellow(other),
        }
    }

    /// `pr reviews` view: submitted reviews followed by inline comments.
    pub fn pr_reviews(&self, reviews: &crate::github::pr::PrReviewsJson) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "{}\n",
            self.color.bold(&format!(
                "PR #{} — Reviews ({})",
                reviews.pull_request, reviews.count
            ))
        ));
        if reviews.items.is_empty() {
            out.push_str("(no reviews)\n");
        }
        for r in &reviews.items {
            let id = r.id.map(|n| format!("[{n}] ")).unwrap_or_default();
            out.push_str(&format!(
                "{}{} @{}  {}\n",
                id,
                self.review_state_badge(&r.state),
                clean(&r.author),
                self.color.dim(r.submitted_at.as_deref().unwrap_or(""))
            ));
            if !r.body.trim().is_empty() {
                out.push_str(&sanitize_terminal_text(r.body.trim_end()));
                out.push('\n');
            }
            if let Some(url) = &r.url {
                out.push_str(&self.color.dim(url));
                out.push('\n');
            }
        }
        out.push_str(&format!(
            "\n{}\n",
            self.color.dim(&format!(
                "── Inline comments ({}) ──",
                reviews.comments.len()
            ))
        ));
        if reviews.comments.is_empty() {
            out.push_str("(no inline comments)\n");
        }
        for c in &reviews.comments {
            let side = clean(c.side.as_deref().unwrap_or("RIGHT"));
            let line = c.line.map(|l| format!(":{l}")).unwrap_or_default();
            out.push_str(&format!(
                "{} {} {} ({side})\n",
                self.color.bold(&c.path),
                self.color.dim(&line),
                self.color.dim(&format!("@{}", c.author))
            ));
            out.push_str(&sanitize_terminal_text(c.body.trim_end()));
            out.push('\n');
            if let Some(url) = &c.url {
                out.push_str(&self.color.dim(url));
                out.push('\n');
            }
            out.push_str(&self.color.dim("--------------------------------"));
            out.push('\n');
        }
        out
    }

    /// Confirmation after `pr review`.
    pub fn pr_review_created(&self, r: &crate::github::pr::PrReviewCreatedJson) -> String {
        let mut out = format!(
            "{} review {} submitted on {} #{}\n",
            self.color.green("✓"),
            self.review_state_badge(&r.review.state),
            clean(&r.repository),
            r.pull_request
        );
        if !r.review.body.trim().is_empty() {
            out.push_str(&sanitize_terminal_text(r.review.body.trim_end()));
            out.push('\n');
        }
        if !r.comments.is_empty() {
            out.push_str(&format!("  {} inline comment(s)\n", r.comments.len()));
        }
        if let Some(url) = &r.review.url {
            out.push_str(&format!("  {}\n", self.color.cyan(url)));
        }
        out
    }

    fn check_state_badge(&self, state: &str) -> String {
        match state {
            "success" => self.color.green("success"),
            "failure" | "error" | "timed_out" | "cancelled" | "action_required" => {
                self.color.red(state)
            }
            "pending" | "queued" | "in_progress" => self.color.yellow(state),
            "skipped" | "neutral" | "stale" => self.color.dim(state),
            other => self.color.yellow(other),
        }
    }

    fn format_duration(secs: Option<u64>) -> String {
        match secs {
            Some(s) if s >= 3600 => format!("{}h{:02}m{:02}s", s / 3600, (s % 3600) / 60, s % 60),
            Some(s) if s >= 60 => format!("{}m{:02}s", s / 60, s % 60),
            Some(s) => format!("{s}s"),
            None => "—".to_string(),
        }
    }

    /// `pr checks` / `pr status` report.
    pub fn pr_checks(&self, checks: &crate::github::pr::PrChecksJson) -> String {
        let mut out = format!(
            "{} {}  ({} checks)\n",
            self.color
                .bold(&format!("PR #{} — Checks", checks.pull_request)),
            self.check_state_badge(&checks.overall_state),
            checks.total
        );
        out.push_str(&format!(
            "  {} {}\n",
            self.color.dim("head:      "),
            clean(&checks.head_sha)
        ));
        let render = |out: &mut String, title: &str, items: &[crate::github::pr::PrCheckJson]| {
            if items.is_empty() {
                return;
            }
            out.push_str(&format!(
                "\n{}\n",
                self.color.dim(&format!("── {title} ({}) ──", items.len()))
            ));
            let name_w = items
                .iter()
                .map(|c| clean(&c.name).chars().count())
                .max()
                .unwrap_or(4);
            for c in items {
                let state = self.check_state_badge(&c.normalized_state);
                let duration = Self::format_duration(c.duration_seconds);
                out.push_str(&format!(
                    "  {:<name_w$}  {:<22}  {:>7}",
                    clean(&c.name),
                    state,
                    self.color.dim(&duration)
                ));
                if let Some(desc) = c.description.as_deref().filter(|d| !d.trim().is_empty()) {
                    out.push_str(&format!("  {}", Self::truncate(desc, 60)));
                }
                if let Some(url) = &c.details_url {
                    out.push_str(&format!("  {}", self.color.cyan(url)));
                }
                out.push('\n');
            }
        };
        if checks.total == 0 {
            out.push_str("\nNo checks or commit statuses reported for this commit.\n");
            return out;
        }
        render(&mut out, "Check runs", &checks.check_runs);
        render(&mut out, "Commit statuses", &checks.statuses);
        out
    }

    /// Confirmation after a successful `pr merge`.
    pub fn pr_merged(&self, m: &crate::github::pr::PrMergeJson) -> String {
        let mut out = format!(
            "{} pull request merged in {}: #{} (method: {})\n",
            self.color.green("✓"),
            clean(&m.repository),
            m.pull_request,
            clean(&m.method)
        );
        if let Some(sha) = &m.merge_commit_sha {
            out.push_str(&format!(
                "  {} {}\n",
                self.color.dim("merge commit:"),
                clean(sha)
            ));
        }
        if let Some(msg) = &m.message {
            out.push_str(&format!(
                "  {} {}\n",
                self.color.dim("message:     "),
                clean(msg)
            ));
        }
        if m.branch_deleted {
            out.push_str(&format!(
                "  {} remote branch {} deleted (local branches were not touched)\n",
                self.color.dim("branch:      "),
                clean(m.deleted_branch.as_deref().unwrap_or("?"))
            ));
        }
        out
    }

    /// Confirmation after auto-merge was enabled or disabled.
    pub fn pr_auto_merge(&self, m: &crate::github::pr::PrAutoMergeJson) -> String {
        let what = if m.auto_merge_enabled {
            "auto-merge enabled"
        } else if m.auto_merge_disabled {
            "auto-merge disabled"
        } else {
            "auto-merge unchanged"
        };
        format!(
            "{} {} in {}: #{}\n",
            self.color.green("✓"),
            what,
            clean(&m.repository),
            m.pull_request
        )
    }

    /// Confirmation after a PR state change (created / updated / closed /
    /// reopened / marked ready / converted to draft).
    pub fn pr_changed(&self, action: &str, detail: &crate::github::pr::PrDetailJson) -> String {
        let pr = &detail.pull_request;
        format!(
            "{} pull request {} in {}: #{} {} ({})\n  {}\n",
            self.color.green("✓"),
            action,
            clean(&detail.repository),
            pr.number,
            clean(&pr.title),
            clean(&pr.state),
            self.color.cyan(&pr.url)
        )
    }

    // -----------------------------------------------------------------------
    // GitHub Actions (`rtools git actions ...`)
    // -----------------------------------------------------------------------

    fn run_state_badge(&self, state: &str) -> String {
        match state {
            "success" => self.color.green(&format!("{:<14}", state)),
            "failure" | "error" | "timed_out" | "startup_failure" => {
                self.color.red(&format!("{:<14}", state))
            }
            "cancelled" | "action_required" => self.color.red(&format!("{:<14}", state)),
            "queued" | "in_progress" | "waiting" | "requested" | "pending" | "in_progress " => {
                self.color.yellow(&format!("{:<14}", state))
            }
            "skipped" | "neutral" | "stale" => self.color.dim(&format!("{:<14}", state)),
            other => self.color.yellow(&format!("{:<14}", other)),
        }
    }

    fn workflow_state_badge(&self, enabled: bool, state: &str) -> String {
        if enabled {
            self.color.green(&format!("{:<9}", "active"))
        } else if state == "deleted" {
            self.color.red(&format!("{:<9}", "deleted"))
        } else {
            self.color.yellow(&format!("{:<9}", "disabled"))
        }
    }

    fn actions_workflow_line(&self, w: &crate::github::actions::ActionsWorkflowJson) -> String {
        let events = if w.events.is_empty() {
            "—".to_string()
        } else {
            w.events.join(", ")
        };
        format!(
            "  {:<8}  {:<9}  {:<28}  {:<26}  {}",
            w.id,
            self.workflow_state_badge(w.enabled, &w.state),
            clean(&w.name),
            clean(&w.path),
            clean(&events)
        )
    }

    /// `actions workflows` / `actions workflow list` table.
    pub fn actions_workflows(&self, list: &crate::github::actions::ActionsWorkflowsJson) -> String {
        if list.items.is_empty() {
            return format!("No workflows found in {}.\n", clean(&list.repository));
        }
        let mut out = format!(
            "{} ({} workflow(s))\n",
            self.color
                .bold(&format!("Workflows in {}", list.repository)),
            list.count
        );
        out.push_str(&format!(
            "  {:<8}  {:<9}  {:<28}  {:<26}  {}\n",
            "ID", "STATE", "NAME", "PATH", "EVENTS"
        ));
        for w in &list.items {
            out.push_str(&self.actions_workflow_line(w));
            out.push('\n');
            let mut extras = Vec::new();
            if let Some(last) = w.last_run_at.as_deref() {
                match w.last_run_id {
                    Some(id) => extras.push(format!("last run #{id} at {last}")),
                    None => extras.push(format!("last run at {last}")),
                }
            }
            if !w.url.is_empty() {
                extras.push(w.url.clone());
            }
            if !extras.is_empty() {
                out.push_str(&format!(
                    "  {} {}\n",
                    self.color.dim("        "),
                    self.color.dim(&extras.join("  "))
                ));
            }
        }
        out
    }

    /// `actions workflow view`.
    pub fn actions_workflow_detail(
        &self,
        detail: &crate::github::actions::ActionsWorkflowDetailJson,
    ) -> String {
        let w = &detail.workflow;
        let mut out = format!(
            "{} {}  {}\n",
            self.color
                .bold(&format!("Workflow {} in {}", w.id, detail.repository)),
            self.workflow_state_badge(w.enabled, &w.state),
            clean(&w.name)
        );
        let row = |out: &mut String, k: &str, v: &str| {
            out.push_str(&format!(
                "  {} {}\n",
                self.color.dim(&format!("{:<13}", format!("{k}:"))),
                clean(v)
            ));
        };
        row(&mut out, "id", &w.id.to_string());
        row(&mut out, "name", &w.name);
        row(&mut out, "path", &w.path);
        row(&mut out, "state", &w.state);
        row(
            &mut out,
            "events",
            &if w.events.is_empty() {
                "—".to_string()
            } else {
                w.events.join(", ")
            },
        );
        if let Some(c) = &w.created_at {
            row(&mut out, "created", c);
        }
        if let Some(u) = &w.updated_at {
            row(&mut out, "updated", u);
        }
        match (&w.last_run_at, w.last_run_id) {
            (Some(at), Some(id)) => row(&mut out, "last run", &format!("#{id} at {at}")),
            (Some(at), None) => row(&mut out, "last run", at),
            _ => row(&mut out, "last run", "—"),
        }
        if !w.url.is_empty() {
            row(&mut out, "url", &w.url);
        }
        out
    }

    /// `actions workflow enable` / `disable`.
    pub fn actions_workflow_state(
        &self,
        r: &crate::github::actions::ActionsWorkflowStateJson,
    ) -> String {
        let mut out = format!(
            "{} workflow {} in {}: {} ({})\n",
            self.color.green("✓"),
            r.action,
            clean(&r.repository),
            clean(&r.workflow.name),
            clean(&r.workflow.state)
        );
        if let Some(msg) = &r.message {
            out.push_str(&format!("  {}\n", self.color.dim(msg)));
        }
        out
    }

    /// `actions runs` table.
    pub fn actions_runs(&self, list: &crate::github::actions::ActionsRunsJson) -> String {
        if list.items.is_empty() {
            return format!("No workflow runs found in {}.\n", clean(&list.repository));
        }
        let mut out = format!(
            "{} ({} run(s))\n",
            self.color
                .bold(&format!("Workflow runs in {}", list.repository)),
            list.count
        );
        let id_w = list
            .items
            .iter()
            .map(|r| r.id.to_string().len())
            .max()
            .unwrap_or(5)
            .max(5);
        for r in &list.items {
            let title = Self::truncate(&r.title, 44);
            out.push_str(&format!(
                "  {:<id_w$}  {}  {:<10}  {:<10}  {:<10}  {:>7}  {}\n",
                r.id,
                self.run_state_badge(&r.state),
                clean(&r.event),
                clean(r.head_branch.as_deref().unwrap_or("—")),
                clean(r.actor.as_deref().unwrap_or("—")),
                self.color.dim(&Self::format_duration(r.duration_seconds)),
                title
            ));
            let mut extras = Vec::new();
            if let Some(wf) = &r.workflow_name {
                extras.push(wf.clone());
            }
            if let Some(n) = r.run_number {
                extras.push(format!("run #{n}"));
            }
            if let Some(at) = &r.created_at {
                extras.push(at.clone());
            }
            if let Some(pr) = r.pr_number {
                extras.push(format!("PR #{pr}"));
            }
            if !extras.is_empty() {
                out.push_str(&format!(
                    "  {} {}\n",
                    self.color.dim(&" ".repeat(id_w)),
                    self.color.dim(&extras.join("  "))
                ));
            }
        }
        if let Some(next) = list.items.iter().find_map(|r| r.next_page) {
            out.push_str(
                &self
                    .color
                    .dim(&format!("More runs available: re-run with --page {next}\n")),
            );
        }
        out
    }

    fn actions_job_block(&self, out: &mut String, job: &crate::github::actions::ActionsJobJson) {
        out.push_str(&format!(
            "  {} {}  {}\n",
            self.color.bold(&job.id.to_string()),
            self.run_state_badge(&job.state),
            clean(&job.name)
        ));
        let mut meta = Vec::new();
        if let Some(r) = &job.runner {
            meta.push(format!("runner: {r}"));
        }
        if let Some(g) = &job.runner_group {
            meta.push(format!("group: {g}"));
        }
        if !job.labels.is_empty() {
            meta.push(format!("labels: {}", job.labels.join(", ")));
        }
        meta.push(format!(
            "duration: {}",
            Self::format_duration(job.duration_seconds)
        ));
        if let Some(attempt) = job.run_attempt {
            meta.push(format!("attempt: {attempt}"));
        }
        out.push_str(&format!("    {}\n", self.color.dim(&meta.join("  |  "))));
        if !job.url.is_empty() {
            out.push_str(&format!(
                "    {} {}\n",
                self.color.dim("logs:     "),
                self.color.cyan(&job.url)
            ));
        }
        if !job.steps.is_empty() {
            let name_w = job
                .steps
                .iter()
                .map(|s| clean(&s.name).chars().count())
                .max()
                .unwrap_or(4)
                .min(48);
            for (i, step) in job.steps.iter().enumerate() {
                let num = step.number.unwrap_or((i + 1) as u64);
                out.push_str(&format!(
                    "      {:>2}. {:<name_w$}  {}  {:>7}\n",
                    num,
                    Self::truncate(&step.name, 48),
                    self.run_state_badge(&step.state),
                    self.color
                        .dim(&Self::format_duration(step.duration_seconds))
                ));
            }
        }
    }

    /// `actions run view` detail with its jobs and steps.
    pub fn actions_run_detail(
        &self,
        detail: &crate::github::actions::ActionsRunDetailJson,
    ) -> String {
        let r = &detail.run;
        let mut out = format!(
            "{} {}  {}\n",
            self.color
                .bold(&format!("Run {} in {}", r.id, detail.repository)),
            self.run_state_badge(&r.state),
            clean(&r.title)
        );
        let row = |out: &mut String, k: &str, v: &str| {
            out.push_str(&format!(
                "  {} {}\n",
                self.color.dim(&format!("{:<13}", format!("{k}:"))),
                clean(v)
            ));
        };
        if let Some(wf) = &r.workflow_name {
            row(&mut out, "workflow", wf);
        }
        if let Some(p) = &r.workflow_path {
            row(&mut out, "path", p);
        }
        if let Some(n) = r.run_number {
            row(&mut out, "run number", &format!("#{n}"));
        }
        if let Some(a) = r.run_attempt {
            row(&mut out, "attempt", &a.to_string());
        }
        row(&mut out, "event", &r.event);
        row(
            &mut out,
            "branch",
            &match (&r.head_branch, &r.head_sha) {
                (Some(b), Some(sha)) => format!("{b} @ {}", sha.get(..12).unwrap_or(sha)),
                (Some(b), None) => b.clone(),
                (None, Some(sha)) => sha.clone(),
                _ => "—".to_string(),
            },
        );
        row(&mut out, "actor", r.actor.as_deref().unwrap_or("—"));
        if let Some(pr) = r.pr_number {
            row(&mut out, "pull request", &format!("#{pr}"));
        }
        row(&mut out, "status", &format!("{} ({})", r.status, r.state));
        if let Some(at) = &r.started_at {
            row(&mut out, "started", at);
        }
        if let Some(at) = &r.updated_at {
            row(&mut out, "updated", at);
        }
        row(
            &mut out,
            "duration",
            &Self::format_duration(r.duration_seconds),
        );
        if !r.url.is_empty() {
            row(&mut out, "url", &r.url);
        }
        if detail.jobs.is_empty() {
            out.push_str("\n  No jobs reported for this run.\n");
        } else {
            out.push_str(&format!(
                "\n{}\n",
                self.color
                    .dim(&format!("── Jobs ({}) ──", detail.jobs.len()))
            ));
            for job in &detail.jobs {
                self.actions_job_block(&mut out, job);
            }
        }
        out
    }

    /// `actions jobs` / `actions job view`.
    pub fn actions_jobs(&self, payload: &crate::github::actions::ActionsJobsJson) -> String {
        if payload.items.is_empty() {
            return match payload.run_id {
                Some(id) => format!(
                    "No jobs found for run {id} in {}.\n",
                    clean(&payload.repository)
                ),
                None => format!("No jobs found in {}.\n", clean(&payload.repository)),
            };
        }
        let mut out = match payload.run_id {
            Some(id) => format!(
                "{} ({} job(s))\n",
                self.color
                    .bold(&format!("Jobs for run {id} in {}", payload.repository)),
                payload.count
            ),
            None => format!(
                "{} ({} job(s))\n",
                self.color.bold(&format!("Jobs in {}", payload.repository)),
                payload.count
            ),
        };
        for (i, job) in payload.items.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            self.actions_job_block(&mut out, job);
        }
        out
    }

    /// `actions job logs`.
    pub fn actions_job_logs(
        &self,
        logs: &crate::github::actions::ActionsJobLogsJson,
        line_numbers: bool,
    ) -> String {
        let mut out = format!(
            "{} {}  {}\n",
            self.color.bold(&format!("Logs for job {}", logs.job_id)),
            self.run_state_badge(&logs.job_state),
            clean(&logs.job_name)
        );
        if !logs.available {
            out.push_str(
                "  The log archive is not available (expired, not yet ready, or restricted).\n  Open the job in GitHub to inspect the output.\n",
            );
            return out;
        }
        let mut meta = vec![format!("{} line(s) total", logs.total_lines)];
        if logs.line_start > 0 {
            meta.push(format!(
                "showing lines {}–{}",
                logs.line_start, logs.line_end
            ));
        }
        if let Some(g) = &logs.grep {
            meta.push(format!("grep {g:?}: {} match(es)", logs.matches));
        }
        if logs.truncated {
            meta.push(format!(
                "truncated at {} bytes (--max-bytes)",
                logs.max_bytes
            ));
        }
        if let Some(saved) = &logs.saved_to {
            meta.push(format!("saved to {saved}"));
        }
        out.push_str(&format!("  {}\n", self.color.dim(&meta.join("  |  "))));
        out.push_str(&format!(
            "{}\n",
            self.color.dim("────────────────────────────────────────")
        ));
        if logs.content.is_empty() {
            out.push_str("  (no matching log lines)\n");
        } else if line_numbers {
            let start = if logs.line_start > 0 {
                logs.line_start
            } else {
                1
            };
            for (i, line) in logs.content.lines().enumerate() {
                out.push_str(&format!(
                    "{:>6}  {}\n",
                    start + i,
                    sanitize_terminal_text(line)
                ));
            }
        } else {
            for line in logs.content.lines() {
                out.push_str(&sanitize_terminal_text(line));
                out.push('\n');
            }
        }
        out
    }

    /// `actions run rerun|rerun-failed|cancel|delete`.
    pub fn actions_run_action(&self, r: &crate::github::actions::ActionsRunActionJson) -> String {
        let (mark, verb) = if r.ok {
            (
                self.color.green("✓"),
                match r.action.as_str() {
                    "rerun" => "rerun requested",
                    "rerun_failed" => "rerun of failed jobs requested",
                    "cancel" => "cancellation requested",
                    "delete" => "deleted",
                    other => other,
                },
            )
        } else {
            (self.color.red("✗"), "not accepted by GitHub")
        };
        let mut out = format!(
            "{} run {} in {}: {}\n",
            mark,
            r.run_id,
            clean(&r.repository),
            clean(verb)
        );
        if let Some(status) = &r.status {
            out.push_str(&format!(
                "  {} {}\n",
                self.color.dim("status:     "),
                clean(status)
            ));
        }
        if let Some(attempt) = r.run_attempt {
            out.push_str(&format!(
                "  {} {}\n",
                self.color.dim("attempt:    "),
                attempt
            ));
        }
        if let Some(msg) = &r.message {
            out.push_str(&format!("  {}\n", self.color.dim(msg)));
        }
        out
    }

    /// `actions run trigger`.
    pub fn actions_dispatch(&self, r: &crate::github::actions::ActionsDispatchJson) -> String {
        let mark = if r.dispatched {
            self.color.green("✓")
        } else {
            self.color.red("✗")
        };
        let mut out = format!(
            "{} dispatched {} ({}) on ref {}\n",
            mark,
            clean(&r.workflow_name),
            clean(&r.workflow_path),
            clean(&r.ref_name)
        );
        if !r.inputs.is_empty() {
            out.push_str(&format!("  {}\n", self.color.dim("inputs:")));
            for (k, v) in &r.inputs {
                let rendered = match v {
                    serde_json::Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                out.push_str(&format!("    {} = {}\n", clean(k), clean(&rendered)));
            }
        }
        if let Some(msg) = &r.message {
            out.push_str(&format!("  {}\n", self.color.dim(msg)));
        }
        out
    }

    /// `actions secrets list` (names and timestamps only — never values).
    pub fn actions_secrets(&self, list: &crate::github::actions::ActionsSecretsJson) -> String {
        if list.items.is_empty() {
            return format!("No secrets configured in {}.\n", clean(&list.repository));
        }
        let mut out = format!(
            "{} ({} secret(s); values are never shown)\n",
            self.color
                .bold(&format!("Secrets in {}", clean(&list.repository))),
            list.count
        );
        let name_w = list
            .items
            .iter()
            .map(|s| clean(&s.name).chars().count())
            .max()
            .unwrap_or(4);
        for s in &list.items {
            out.push_str(&format!(
                "  {:<name_w$}  {}  {}\n",
                clean(&s.name),
                self.color.dim("updated:"),
                clean(s.updated_at.as_deref().unwrap_or("—"))
            ));
        }
        out
    }

    /// `actions secrets set` / `delete` confirmation.
    pub fn actions_secret_action(
        &self,
        r: &crate::github::actions::ActionsSecretActionJson,
    ) -> String {
        let verb = match r.action.as_str() {
            "set" => "stored",
            "deleted" => "deleted",
            "unchanged" => "unchanged",
            other => other,
        };
        format!(
            "{} secret {} in {}: {}\n",
            self.color.green("✓"),
            clean(&r.name),
            clean(&r.repository),
            clean(verb)
        )
    }

    /// `actions variables list`.
    pub fn actions_variables(&self, list: &crate::github::actions::ActionsVariablesJson) -> String {
        if list.items.is_empty() {
            return format!("No variables configured in {}.\n", clean(&list.repository));
        }
        let mut out = format!(
            "{} ({} variable(s))\n",
            self.color
                .bold(&format!("Variables in {}", clean(&list.repository))),
            list.count
        );
        let name_w = list
            .items
            .iter()
            .map(|v| clean(&v.name).chars().count())
            .max()
            .unwrap_or(4);
        for v in &list.items {
            out.push_str(&format!(
                "  {:<name_w$}  {}  {}\n",
                clean(&v.name),
                Self::truncate(&v.value, 60),
                self.color.dim(v.updated_at.as_deref().unwrap_or(""))
            ));
        }
        out
    }

    /// `actions variables set` / `delete` confirmation.
    pub fn actions_variable_action(
        &self,
        r: &crate::github::actions::ActionsVariableActionJson,
    ) -> String {
        let mark = if r.ok {
            self.color.green("✓")
        } else {
            self.color.red("✗")
        };
        let mut out = format!(
            "{} variable {} in {}: {}\n",
            mark,
            clean(&r.name),
            clean(&r.repository),
            clean(&r.action)
        );
        if let Some(v) = &r.value {
            out.push_str(&format!("  {} {}\n", self.color.dim("value:  "), clean(v)));
        }
        out
    }

    /// `actions diagnose` report.
    pub fn actions_diagnosis(&self, d: &crate::github::actions::ActionsDiagnosisJson) -> String {
        let mut out = format!(
            "{} {}  {}\n",
            self.color.bold(&format!(
                "CI diagnosis for run {} in {}",
                d.run.id,
                clean(&d.repository)
            )),
            self.run_state_badge(&d.run.state),
            clean(&d.run.title)
        );
        let row = |out: &mut String, k: &str, v: &str| {
            out.push_str(&format!(
                "  {} {}\n",
                self.color.dim(&format!("{:<13}", format!("{k}:"))),
                clean(v)
            ));
        };
        if let Some(wf) = &d.run.workflow_name {
            row(&mut out, "workflow", wf);
        }
        row(&mut out, "run", &d.run.id.to_string());
        row(&mut out, "event", &d.run.event);
        row(
            &mut out,
            "branch",
            d.run.head_branch.as_deref().unwrap_or("—"),
        );
        row(&mut out, "conclusion", &d.run.state);
        if !d.jobs.is_empty() {
            out.push_str(&format!(
                "\n{}\n",
                self.color.dim(&format!("── Jobs ({}) ──", d.jobs.len()))
            ));
            for j in &d.jobs {
                let steps = if j.failed_steps.is_empty() {
                    String::new()
                } else {
                    format!("  failed steps: {}", clean(&j.failed_steps.join(", ")))
                };
                out.push_str(&format!(
                    "  {:<8}  {}  {}{}{}\n",
                    j.id,
                    self.run_state_badge(&j.state),
                    clean(&j.name),
                    steps,
                    if j.log_available {
                        ""
                    } else {
                        "  (log unavailable)"
                    }
                ));
            }
        }
        if !d.problems.is_empty() {
            out.push_str(&format!(
                "\n{}\n",
                self.color
                    .dim(&format!("── Detected problems ({}) ──", d.problems.len()))
            ));
            for p in &d.problems {
                let mut loc = String::new();
                if let Some(f) = &p.file {
                    match p.line {
                        Some(l) => loc = format!(" ({f}:{l})"),
                        None => loc = format!(" ({f})"),
                    }
                }
                let count = if p.count > 1 {
                    format!(" [×{}]", p.count)
                } else {
                    String::new()
                };
                let line = format!(
                    "[{}] {}{} in job `{}`: {}{}",
                    p.severity.to_uppercase(),
                    p.title,
                    loc,
                    p.job,
                    p.message,
                    count
                );
                if p.severity == "error" {
                    out.push_str(&format!("  {}\n", self.color.red(&line)));
                } else {
                    out.push_str(&format!("  {}\n", self.color.yellow(&line)));
                }
            }
        } else {
            out.push_str("\n  No problems detected.\n");
        }
        if !d.suggested_files.is_empty() {
            out.push_str(&format!(
                "\n{}\n",
                self.color.dim("── Suggested investigation files ──")
            ));
            for f in &d.suggested_files {
                out.push_str(&format!("  {}\n", self.color.cyan(f)));
            }
        }
        out.push_str(&format!("\n{}\n", self.color.dim("── Diagnosis ──")));
        for line in d.diagnosis.lines() {
            out.push_str(&format!("  {}\n", sanitize_terminal_text(line)));
        }
        out
    }

    // -----------------------------------------------------------------------
    // Tags (`rtools git tag ...`)
    // -----------------------------------------------------------------------

    fn tag_kind_badge(&self, kind: &str) -> String {
        match kind {
            "annotated" => self.color.cyan("ANNOTATED"),
            _ => self.color.dim("LIGHTWEIGHT"),
        }
    }

    fn tag_line(&self, t: &crate::github::tags::TagJson) -> String {
        let sha = clean(t.commit_sha.get(..12).unwrap_or(&t.commit_sha));
        let mut line = format!(
            "{}  {:<9}  {}  {}",
            self.color.bold(&t.name),
            self.tag_kind_badge(&t.kind),
            self.color.cyan(&sha),
            self.color
                .dim(t.created_at.as_deref().map(Self::date_short).unwrap_or("—"))
        );
        if let Some(subject) = &t.commit_subject {
            line.push_str(&format!("  {}", Self::truncate(subject, 60)));
        }
        line
    }

    /// `tag list` table.
    pub fn tag_list(&self, list: &crate::github::tags::TagListJson) -> String {
        if list.items.is_empty() {
            return format!("No tags found in {}.\n", clean(&list.repository));
        }
        let mut out = format!(
            "{} ({} tag(s))\n",
            self.color
                .bold(&format!("Tags in {}", clean(&list.repository))),
            list.count
        );
        for t in &list.items {
            out.push_str("  ");
            out.push_str(&self.tag_line(t));
            out.push('\n');
        }
        out
    }

    /// `tag view` detail.
    pub fn tag_detail(&self, detail: &crate::github::tags::TagViewJson) -> String {
        let t = &detail.tag;
        let mut out = format!(
            "{} {}  {}\n",
            self.color.bold(&format!(
                "Tag {} in {}",
                clean(&t.name),
                clean(&detail.repository)
            )),
            self.tag_kind_badge(&t.kind),
            clean(&t.r#ref)
        );
        let row = |out: &mut String, k: &str, v: &str| {
            out.push_str(&format!(
                "  {} {}\n",
                self.color.dim(&format!("{:<14}", format!("{k}:"))),
                clean(v)
            ));
        };
        row(&mut out, "commit", &t.commit_sha);
        if let Some(sha) = &t.tag_sha {
            row(&mut out, "tag object", sha);
        }
        if let Some(msg) = &t.message {
            row(&mut out, "message", msg);
        }
        if let Some(name) = &t.tagger_name {
            let email = t
                .tagger_email
                .as_deref()
                .map(|e| format!(" <{e}>"))
                .unwrap_or_default();
            row(&mut out, "tagger", &format!("{name}{email}"));
        }
        if let Some(created) = &t.created_at {
            row(&mut out, "created", created);
        }
        if let Some(subject) = &t.commit_subject {
            row(&mut out, "commit subject", subject);
        }
        if let Some(author) = &t.commit_author {
            row(&mut out, "commit author", author);
        }
        if let Some(url) = &t.url {
            row(&mut out, "url", url);
        }
        out
    }

    /// `tag create` / `tag delete`.
    pub fn tag_action(&self, r: &crate::github::tags::TagActionJson) -> String {
        let mark = if r.ok {
            self.color.green("✓")
        } else {
            self.color.red("✗")
        };
        let verb = match r.action.as_str() {
            "create" => "created",
            "delete" => "deleted",
            other => other,
        };
        let mut out = format!(
            "{} {} {} tag {} in {}\n",
            mark,
            clean(verb),
            clean(&r.tag.kind),
            self.color.bold(&r.tag.name),
            clean(&r.repository)
        );
        if let Some(msg) = &r.message {
            out.push_str(&format!("  {}\n", self.color.dim(msg)));
        }
        out
    }

    // -----------------------------------------------------------------------
    // Releases (`rtools git release ...`)
    // -----------------------------------------------------------------------

    fn release_state_badge(&self, state: &str) -> String {
        match state {
            "draft" => self.color.yellow("DRAFT"),
            "prerelease" => self.color.cyan("PRERELEASE"),
            "published" => self.color.green("PUBLISHED"),
            other => self.color.yellow(&other.to_uppercase()),
        }
    }

    /// `release list` table.
    pub fn release_list(&self, list: &crate::github::releases::ReleaseListJson) -> String {
        if list.items.is_empty() {
            return format!("No releases found in {}.\n", clean(&list.repository));
        }
        let mut out = format!(
            "{} ({} release(s))\n",
            self.color
                .bold(&format!("Releases in {}", clean(&list.repository))),
            list.count
        );
        for r in &list.items {
            let date = r
                .published_at
                .as_deref()
                .or(r.created_at.as_deref())
                .map(Self::date_short)
                .unwrap_or("—");
            out.push_str(&format!(
                "  {}  {:<10}  {:<10}  {:<10}  {}  {} asset(s)\n",
                self.color.bold(&r.tag_name),
                self.release_state_badge(&r.state),
                self.color.cyan(date),
                self.color.dim(&format!("#{}", r.id)),
                Self::truncate(r.title.as_deref().unwrap_or(&r.tag_name), 50),
                r.assets_count
            ));
        }
        out
    }

    /// `release view` / `release latest` detail.
    pub fn release_detail(&self, detail: &crate::github::releases::ReleaseViewJson) -> String {
        let r = &detail.release;
        let mut out = format!(
            "{} {}  {}  {}\n",
            self.color.bold(&format!(
                "Release {} in {}",
                clean(&r.tag_name),
                clean(&detail.repository)
            )),
            self.release_state_badge(&r.state),
            self.color.dim(&format!("id {}", r.id)),
            clean(r.title.as_deref().unwrap_or(""))
        );
        let row = |out: &mut String, k: &str, v: &str| {
            out.push_str(&format!(
                "  {} {}\n",
                self.color.dim(&format!("{:<14}", format!("{k}:"))),
                clean(v)
            ));
        };
        if let Some(t) = &r.target_commitish {
            row(&mut out, "target", t);
        }
        if let Some(a) = &r.author {
            row(&mut out, "author", &format!("@{a}"));
        }
        if let Some(c) = &r.created_at {
            row(&mut out, "created", c);
        }
        if let Some(p) = &r.published_at {
            row(&mut out, "published", p);
        }
        if let Some(u) = &r.url {
            row(&mut out, "url", u);
        }
        if !r.body.trim().is_empty() {
            out.push_str(&format!("\n{}\n", self.color.dim("── Notes ──")));
            for line in r.body.lines() {
                out.push_str(&format!("  {}\n", sanitize_terminal_text(line)));
            }
        }
        if !r.assets.is_empty() {
            out.push_str(&format!(
                "\n{}\n",
                self.color
                    .dim(&format!("── Assets ({}) ──", r.assets.len()))
            ));
            for a in &r.assets {
                out.push_str("  ");
                out.push_str(&self.release_asset_line(a));
                out.push('\n');
            }
        }
        out
    }

    fn release_asset_line(&self, a: &crate::github::releases::ReleaseAssetJson) -> String {
        let size = crate::github::releases::format_bytes(a.size);
        let mut line = format!(
            "{}  {:>10}  {}  {}",
            self.color.bold(&a.name),
            size,
            self.color.dim(&a.content_type),
            self.color.dim(&format!("id {}", a.id))
        );
        if let Some(dc) = a.download_count {
            line.push_str(&format!("  {} download(s)", dc));
        }
        if let Some(digest) = &a.digest {
            line.push_str(&format!("  {}", self.color.dim(digest)));
        }
        line
    }

    /// `release create` / `release edit`.
    pub fn release_result(&self, r: &crate::github::releases::ReleaseResultJson) -> String {
        let mark = if r.ok {
            self.color.green("✓")
        } else {
            self.color.red("✗")
        };
        let verb = match r.action.as_str() {
            "create" => "created",
            "edit" => "updated",
            other => other,
        };
        let rel = &r.release;
        let mut out = format!(
            "{} {} release {} in {}  {}\n",
            mark,
            clean(verb),
            self.color.bold(&rel.tag_name),
            clean(&r.repository),
            self.release_state_badge(&rel.state)
        );
        if let Some(msg) = &r.message {
            out.push_str(&format!("  {}\n", self.color.dim(msg)));
        }
        if let Some(url) = &rel.url {
            out.push_str(&format!("  {}\n", self.color.cyan(url)));
        }
        out
    }

    /// `release delete`.
    pub fn release_deleted(&self, r: &crate::github::releases::ReleaseDeleteJson) -> String {
        let mark = if r.ok {
            self.color.green("✓")
        } else {
            self.color.red("✗")
        };
        let mut out = format!(
            "{} deleted release {} (id {}) in {}\n",
            mark,
            self.color.bold(&r.tag_name),
            r.id,
            clean(&r.repository)
        );
        if let Some(msg) = &r.message {
            out.push_str(&format!("  {}\n", self.color.dim(msg)));
        }
        out
    }

    /// `release assets`.
    pub fn release_assets(&self, p: &crate::github::releases::ReleaseAssetsJson) -> String {
        if p.items.is_empty() {
            return format!(
                "No assets on release {} in {}.\n",
                clean(&p.tag_name),
                clean(&p.repository)
            );
        }
        let mut out = format!(
            "{} ({} asset(s))\n",
            self.color.bold(&format!(
                "Assets of release {} in {}",
                clean(&p.tag_name),
                clean(&p.repository)
            )),
            p.count
        );
        for a in &p.items {
            out.push_str("  ");
            out.push_str(&self.release_asset_line(a));
            out.push('\n');
        }
        out
    }

    /// `release upload`.
    pub fn release_upload(&self, r: &crate::github::releases::ReleaseUploadJson) -> String {
        let mark = if r.ok {
            self.color.green("✓")
        } else {
            self.color.red("✗")
        };
        let mut out = format!(
            "{} uploaded {} ({}) to release {} in {}  {}\n",
            mark,
            self.color.bold(&r.asset.name),
            crate::github::releases::format_bytes(r.uploaded_bytes),
            clean(&r.tag_name),
            clean(&r.repository),
            self.color.dim(&r.content_type)
        );
        out.push_str(&format!(
            "  {} {}\n",
            self.color.dim("size verified:  "),
            if r.size_verified {
                self.color.green("yes")
            } else {
                self.color.red("no")
            }
        ));
        if let Some(dv) = r.digest_verified {
            out.push_str(&format!(
                "  {} {}\n",
                self.color.dim("digest verified:"),
                if dv {
                    self.color.green("yes")
                } else {
                    self.color.red("no")
                }
            ));
        }
        if let Some(sha) = &r.sha256 {
            out.push_str(&format!(
                "  {} {}\n",
                self.color.dim("sha256:         "),
                clean(sha)
            ));
        }
        if r.replaced {
            out.push_str(&format!(
                "  {}\n",
                self.color
                    .yellow("replaced an existing asset with the same name (--clobber)")
            ));
        }
        for w in &r.warnings {
            out.push_str(&format!("  {} {}\n", self.color.yellow("warning:"), w));
        }
        out
    }

    /// `release download`.
    pub fn release_download(&self, r: &crate::github::releases::ReleaseDownloadJson) -> String {
        let mut out = format!(
            "{} downloaded {} file(s) from release {} into {}\n",
            self.color.green("✓"),
            r.count,
            clean(&r.tag_name),
            clean(&r.output_dir)
        );
        for f in &r.files {
            if f.skipped {
                out.push_str(&format!(
                    "  {} {}  {} (already exists, skipped)\n",
                    self.color.yellow("skip"),
                    clean(&f.name),
                    clean(&f.path)
                ));
            } else {
                let digest = match f.digest_verified {
                    Some(true) => format!("  {}", self.color.green("digest ok")),
                    Some(false) => format!("  {}", self.color.red("digest mismatch")),
                    None => String::new(),
                };
                out.push_str(&format!(
                    "  {} {}  {}  {}{}\n",
                    self.color.green("ok"),
                    clean(&f.name),
                    clean(&f.path),
                    crate::github::releases::format_bytes(f.size),
                    digest
                ));
            }
        }
        out
    }

    /// `release asset delete`.
    pub fn release_asset_deleted(
        &self,
        r: &crate::github::releases::ReleaseAssetDeleteJson,
    ) -> String {
        let mark = if r.ok {
            self.color.green("✓")
        } else {
            self.color.red("✗")
        };
        let mut out = format!(
            "{} deleted asset {} (id {}) from release {} in {}\n",
            mark,
            self.color.bold(&r.name),
            r.asset_id,
            clean(&r.tag_name),
            clean(&r.repository)
        );
        if let Some(msg) = &r.message {
            out.push_str(&format!("  {}\n", self.color.dim(msg)));
        }
        out
    }

    /// `release notes generate` (the human output is the Markdown changelog
    /// itself; this helper is kept for callers that want a summary header).
    pub fn release_notes(&self, r: &crate::github::releases::ChangelogJson) -> String {
        sanitize_terminal_text(&r.markdown)
    }

    /// `release validate` report: `Release: <tag>` / `Validation:` / `[OK] ...`
    /// lines / `Result: READY|NOT READY`.
    pub fn release_validation(&self, r: &crate::github::releases::ReleaseValidateJson) -> String {
        let mut out = format!(
            "{} {}\n",
            self.color.bold("Release:"),
            self.color.bold(&r.tag)
        );
        out.push_str(&format!("{}\n", self.color.bold("Validation:")));
        for c in &r.checks {
            let (badge, msg) = match c.status.as_str() {
                "ok" => (self.color.green("[OK]"), clean(&c.message)),
                "warning" => (self.color.yellow("[WARN]"), clean(&c.message)),
                _ => (self.color.red("[FAIL]"), clean(&c.message)),
            };
            out.push_str(&format!("  {badge} {msg}\n"));
        }
        let result = if r.ready {
            self.color.green("READY")
        } else {
            self.color.red("NOT READY")
        };
        out.push_str(&format!("{} {result}\n", self.color.bold("Result:")));
        out
    }
}

/// Serialize to stable JSON (pretty when `pretty`).
pub fn to_json<T: serde::Serialize>(value: &T, pretty: bool) -> Result<String, GitHubError> {
    if pretty {
        serde_json::to_string_pretty(value).map_err(|e| GitHubError::Decode(e.to_string()))
    } else {
        serde_json::to_string(value).map_err(|e| GitHubError::Decode(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue_with(title: &str, body: &str) -> IssueJson {
        IssueJson {
            number: 7,
            title: title.to_string(),
            state: "open".to_string(),
            state_reason: None,
            author: "alice".to_string(),
            assignees: vec![],
            labels: vec![],
            milestone: None,
            created_at: Some("2026-01-02T03:04:05Z".to_string()),
            updated_at: None,
            closed_at: None,
            body: body.to_string(),
            url: "https://github.com/acme/widgets/issues/7".to_string(),
            is_pull_request: false,
        }
    }

    #[test]
    fn sanitize_strips_csi_and_preserves_text() {
        let s = "before\x1b[31mRED\x1b[0m after";
        assert_eq!(sanitize_terminal_text(s), "beforeRED after");
    }

    #[test]
    fn sanitize_strips_osc_terminated_by_bel_and_st() {
        assert_eq!(sanitize_terminal_text("a\x1b]0;window title\x07b"), "ab");
        assert_eq!(
            sanitize_terminal_text("a\x1b]8;;https://evil.example\x1b\\link\x1b]8;;\x1b\\"),
            "alink"
        );
        // Unterminated OSC is dropped to end of input.
        assert_eq!(sanitize_terminal_text("ok\x1b]0;never ends"), "ok");
    }

    #[test]
    fn sanitize_strips_two_byte_esc_and_replaces_controls() {
        assert_eq!(sanitize_terminal_text("a\x1b(Bb\x1b7c"), "abc");
        assert_eq!(sanitize_terminal_text("x\x00y\x07z\x7f"), "x?y?z?");
        // C1 controls (e.g. 8-bit CSI U+009B) are neutralised too.
        assert_eq!(sanitize_terminal_text("a\u{009b}31mb\u{0085}c"), "a?31mb?c");
    }

    #[test]
    fn sanitize_preserves_newline_and_tab() {
        assert_eq!(sanitize_terminal_text("line1\n\tline2"), "line1\n\tline2");
    }

    #[test]
    fn issue_detail_strips_escapes_with_and_without_color() {
        let detail = IssueDetailJson {
            repository: "acme/widgets".to_string(),
            issue: issue_with("t\x1b[2Jitle", "bo\x1b]0;evil\x07dy"),
            comments: vec![],
        };
        for color in [Color::off(), Color { enabled: true }] {
            let f = OutputFormatter::with_color(color);
            let out = f.issue_detail(&detail);
            // Only the formatter's own SGR color codes (`ESC [ <digits> m`) may
            // contain ESC; any injected sequence must be gone.
            let mut rest = out.clone();
            for code in ["0", "1", "2", "31", "32", "33", "36"] {
                rest = rest.replace(&format!("\x1b[{code}m"), "");
            }
            assert!(!rest.contains('\x1b'), "{out:?}");
            assert!(out.contains("title"), "{out}");
            assert!(out.contains("body"), "{out}");
            assert!(!out.contains("evil"), "{out}");
        }
    }

    #[test]
    fn issue_table_sanitizes_titles_and_truncates_on_sanitized_width() {
        let list = IssueListJson {
            repository: "acme/widgets".to_string(),
            count: 1,
            items: vec![issue_with("\x1b[31mred\x1b[0m title", "")],
        };
        let out = OutputFormatter::plain().issue_table(&list);
        assert!(!out.contains('\x1b'), "{out:?}");
        assert!(out.contains("red title"), "{out}");
    }

    #[test]
    fn error_message_sanitizes_api_text() {
        let err = GitHubError::Api {
            status: 422,
            message: "bad\x1b[31m input\x1b[0m".to_string(),
        };
        let out = OutputFormatter::plain().error(&err);
        assert!(!out.contains('\x1b'), "{out:?}");
        assert!(out.contains("bad input"), "{out}");
    }

    #[test]
    fn json_output_keeps_raw_data_untouched() {
        let issue = issue_with("raw\x1b[31m title", "raw\nbody");
        let json = to_json(&issue, false).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["title"], "raw\u{1b}[31m title");
        assert_eq!(parsed["body"], "raw\nbody");
    }
}
