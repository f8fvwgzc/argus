//! Wire types and paths of the Reviewer agent (DESIGN.md section 9), tolerant like
//! [`super::models`].

use serde_json::{Value, json};

use super::client::encode_component;
use super::models::wire;
use super::providers::{Route, Use};

wire! {
    /// `GET reviewer`: the agent's settings and what it found on this Mac.
    pub struct ReviewerStatus {
        /// What reviews when nothing is chosen, in the project that was asked for.
        pub route: Route,
        pub max_tokens: i64,
        pub gh: GhStatus,
    }

    /// The GitHub CLI.
    pub struct GhStatus {
        pub path: Option<String>,
        pub login: Option<String>,
    }

    /// `GET reviewer/targets`: what of a project can be reviewed.
    pub struct Targets {
        pub prs: Vec<PullRequest>,
        pub branches: Vec<String>,
        pub default_branch: Option<String>,
        pub commits: Vec<TargetCommit>,
        /// Why there are no pull requests (no `gh`, no GitHub remote, …).
        pub error: Option<String>,
    }

    /// An open pull request.
    pub struct PullRequest {
        pub number: i64,
        pub title: String,
        pub author: String,
        pub base: String,
        pub head: String,
        pub url: String,
        pub draft: bool,
        pub updated_at: i64,
        /// `"pass" | "fail" | "pending" | "none"`.
        pub checks: String,
    }

    /// A recent commit.
    pub struct TargetCommit {
        pub sha: String,
        pub subject: String,
        pub at: i64,
    }

    /// `GET reviews`.
    pub struct ReviewsResponse {
        pub reviews: Vec<AgentReview>,
    }

    /// `GET reviews/<id>`.
    pub struct ReviewDetail {
        pub review: AgentReview,
        pub items: Vec<ReviewItem>,
    }

    /// One review and its chat.
    pub struct AgentReview {
        pub id: String,
        pub project_id: String,
        pub project: String,
        pub target: Target,
        pub title: String,
        /// `"running" | "idle" | "failed" | "stopped"`.
        pub state: String,
        /// `"approve" | "request_changes" | "revert" | "needs_info"`.
        pub verdict: Option<String>,
        pub summary: String,
        pub base: String,
        pub head: String,
        pub files: i64,
        pub additions: i64,
        pub deletions: i64,
        pub skipped: Vec<SkippedFile>,
        pub findings: Vec<Finding>,
        pub stage: Stage,
        /// The id of the provider that answered first; it and the model stay for the whole chat.
        pub provider: String,
        pub model: String,
        pub effort: String,
        pub tokens: ReviewTokens,
        pub error: Option<String>,
        pub posted_url: Option<String>,
        pub created_at: i64,
        pub updated_at: i64,
    }

    /// What is reviewed; which fields are set depends on `kind`
    /// (`"pr" | "branches" | "commits" | "worktree"`).
    pub struct Target {
        pub kind: String,
        pub number: Option<i64>,
        pub base: Option<String>,
        pub head: Option<String>,
        pub path: Option<String>,
    }

    /// A changed file the agent did not read, and why.
    pub struct SkippedFile {
        pub path: String,
        pub reason: String,
    }

    /// Where the change stands between checks and deployment.
    pub struct Stage {
        pub checks: String,
        pub merged: bool,
        pub deployed: Option<String>,
    }

    /// Tokens of a review or of a run.
    pub struct ReviewTokens {
        pub input: i64,
        pub cached: i64,
        pub output: i64,
        pub reasoning: i64,
    }

    /// One finding.
    pub struct Finding {
        pub id: String,
        pub kind: String,
        pub severity: String,
        pub title: String,
        pub body: String,
        pub file: String,
        pub line: i64,
        pub end_line: i64,
        pub side: String,
        pub quote: String,
        pub confidence: String,
        pub fix: String,
        /// `"open" | "accepted" | "dismissed"`.
        pub state: String,
        pub reason: String,
    }

    /// One step of a conversation, of a review or of an issue. `at` is in milliseconds.
    pub struct ReviewItem {
        pub seq: i64,
        pub at: i64,
        /// `"user" | "assistant" | "reasoning" | "tool" | "finding" | "verdict" | "error"`, of an
        /// issue also `"run"`: which model did the work, from `use` to `tokens`.
        pub kind: String,
        pub text: String,
        #[serde(rename = "use")]
        pub pick: Option<Use>,
        /// Model and level, the provider's name, and why it was this one.
        pub label: String,
        pub provider: String,
        pub why: String,
        pub tokens: ReviewTokens,
        pub tool: Option<String>,
        pub args: Option<String>,
        pub output: Option<String>,
        pub ms: Option<i64>,
        pub ok: Option<bool>,
        pub running: bool,
    }

    /// `GET reviews/<id>/github`: exactly what would be posted.
    pub struct GithubDraft {
        pub event: String,
        pub body: String,
        pub comments: Vec<GithubComment>,
    }

    /// A line comment of the draft.
    pub struct GithubComment {
        pub path: String,
        pub line: i64,
        pub body: String,
    }

    /// `POST reviews/<id>/github`.
    pub struct Posted {
        pub url: String,
    }
}

impl AgentReview {
    /// The agent is working.
    pub fn is_running(&self) -> bool {
        self.state == "running"
    }
}

impl Target {
    /// A pull request.
    pub fn pr(number: i64) -> Value {
        json!({ "kind": "pr", "number": number })
    }

    /// One branch against another.
    pub fn branches(base: &str, head: &str) -> Value {
        json!({ "kind": "branches", "base": base, "head": head })
    }

    /// One commit against another.
    pub fn commits(base: &str, head: &str) -> Value {
        json!({ "kind": "commits", "base": base, "head": head })
    }

    /// A worktree with what is not committed in it.
    pub fn worktree(path: &str) -> Value {
        json!({ "kind": "worktree", "path": path })
    }

    /// In a few words: `#12`, `main ← feat/x`, `1a2b3c4 ← 5d6e7f8`, `worktree repo-a-fix`.
    pub fn label(&self) -> String {
        let short = |s: &Option<String>| s.as_deref().map(|s| s.get(..7).unwrap_or(s).to_string());
        match self.kind.as_str() {
            "pr" => format!("#{}", self.number.unwrap_or_default()),
            "commits" => format!(
                "{} ← {}",
                short(&self.base).unwrap_or_default(),
                short(&self.head).unwrap_or_default()
            ),
            "worktree" => {
                let path = self.path.as_deref().unwrap_or_default();
                format!(
                    "worktree {}",
                    path.trim_end_matches('/').rsplit('/').next().unwrap_or(path)
                )
            }
            _ => format!(
                "{} ← {}",
                self.base.as_deref().unwrap_or_default(),
                self.head.as_deref().unwrap_or_default()
            ),
        }
    }
}

/// `reviewer`.
pub fn reviewer_path() -> &'static str {
    "reviewer"
}

/// `reviewer?project=<id>`: with what reviews a change of this project.
pub fn reviewer_in_path(project: &str) -> String {
    format!("{}?project={}", reviewer_path(), encode_component(project))
}

/// `reviewer/targets?project=<id>`.
pub fn targets_path(project: &str) -> String {
    format!("reviewer/targets?project={}", encode_component(project))
}

/// `reviews`.
pub fn reviews_path() -> &'static str {
    "reviews"
}

/// `reviews/<id>`.
pub fn review_path(id: &str) -> String {
    format!("reviews/{}", encode_component(id))
}

/// `reviews/<id>?after=<seq>`.
pub fn review_after_path(id: &str, after: i64) -> String {
    format!("{}?after={after}", review_path(id))
}

/// `reviews/<id>/<action>`: `message`, `stop`, `github`.
pub fn review_action_path(id: &str, action: &str) -> String {
    format!("{}/{action}", review_path(id))
}

/// `reviews/<id>/findings/<fid>`.
pub fn finding_path(id: &str, finding: &str) -> String {
    format!("{}/findings/{}", review_path(id), encode_component(finding))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_read_in_a_few_words() {
        let target = |v: Value| crate::api::models::from_value::<Target>(&v).label();
        assert_eq!(target(Target::pr(12)), "#12");
        assert_eq!(target(Target::branches("main", "feat/x")), "main ← feat/x");
        assert_eq!(target(Target::commits("0123456789", "abcdef0123")), "0123456 ← abcdef0");
        assert_eq!(target(Target::worktree("/tmp/repo-a-fix/")), "worktree repo-a-fix");
    }
}
