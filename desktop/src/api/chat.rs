//! Wire types and paths of the chats with Codex and with Argus's own agent (DESIGN.md section 14), tolerant like
//! [`super::models`]. The items of a chat are those of every other conversation,
//! [`super::reviewer::ReviewItem`].

use serde::Serialize;

use super::client::encode_component;
use super::models::wire;
use super::reviewer::{ChangedFile, ReviewItem};

/// The values of [`Thread::state`].
pub mod thread_state {
    pub const IDLE: &str = "idle";
    pub const RUNNING: &str = "running";
    /// A question is open: nothing goes on until it is answered.
    pub const WAITING: &str = "waiting";
    pub const FAILED: &str = "failed";
    /// Another Codex writes to this chat.
    pub const ELSEWHERE: &str = "elsewhere";
}

wire! {
    /// `GET chat`: the Codex that answers, what can be picked, and the chats the daemon has open.
    /// The first call starts Codex, so it answers without `ready` for a moment.
    pub struct ChatStatus {
        pub codex: CodexState,
        /// Codex's requests go through Argus; `route_note` says why not.
        pub through: Option<bool>,
        pub route_note: String,
        pub wrap: Wrap,
        pub models: Vec<ChatModel>,
        pub defaults: Defaults,
        pub threads: Vec<Thread>,
    }

    /// The Codex CLI on this Mac.
    pub struct CodexState {
        pub path: Option<String>,
        pub version: String,
        pub ready: bool,
        pub signed_in: bool,
        pub account: String,
        /// Why there are no chats, with what to do about it.
        pub error: String,
        /// Why it takes long to start.
        pub note: String,
    }

    /// Argus's hook that shortens the output of Codex's commands.
    pub struct Wrap {
        /// `"on" | "untrusted" | "off" | "unknown"`.
        pub state: String,
        pub text: String,
    }

    /// A model for chats, with its levels of reasoning, lowest first: Codex's, and those of this computer.
    pub struct ChatModel {
        pub id: String,
        pub name: String,
        pub description: String,
        pub efforts: Vec<Effort>,
        /// The level it is used with unless another one is set.
        pub effort: String,
        #[serde(rename = "default")]
        pub is_default: bool,
        /// Who works with it: `"argus"`, or `""` for Codex.
        pub agent: String,
    }

    /// One level of reasoning.
    pub struct Effort {
        pub id: String,
        pub text: String,
    }

    /// What a new chat uses when nothing is picked, as set in Codex.
    pub struct Defaults {
        pub model: String,
        pub effort: String,
        pub access: String,
        /// Those settings have no sandbox.
        pub full_access: bool,
    }

    /// `GET chat/threads`: 50 at a time, the newest first.
    pub struct ThreadsResponse {
        pub threads: Vec<Thread>,
        /// Goes into [`ThreadsQuery::cursor`] for older ones.
        pub next: Option<String>,
        /// Why those of Codex are missing.
        pub error: Option<String>,
    }

    /// One chat. Times are in seconds.
    pub struct Thread {
        pub id: String,
        pub title: String,
        pub project_id: Option<String>,
        pub project: Option<String>,
        pub cwd: String,
        pub branch: Option<String>,
        /// The folder is a worktree beside the project's own.
        pub worktree: bool,
        /// See [`thread_state`].
        pub state: String,
        pub model: String,
        pub effort: String,
        /// `"read" | "ask" | "work" | "config"`.
        pub access: String,
        pub started_at: i64,
        pub updated_at: i64,
        pub error: Option<String>,
        /// One line of the last message.
        pub last: String,
        pub tokens: Option<ChatTokens>,
        /// Where it was started: `"argus" | "desktop" | "cli" | "ide" | "exec" | "other"`.
        pub source: String,
        /// `"argus"` for a chat with Argus's own agent, `""` for one with Codex.
        pub agent: String,
        pub archived: bool,
        /// The project's own compaction limit; only in [`ChatDetail`].
        pub compact_limit: Option<i64>,
    }

    /// Tokens of a whole chat, and how full its context is.
    pub struct ChatTokens {
        pub input: i64,
        pub cached: i64,
        pub output: i64,
        pub reasoning: i64,
        pub context: i64,
        pub window: i64,
    }

    /// `GET chat/<id>`: what changed since the `rev` that was asked with. Another `epoch` than
    /// before means the daemon counts anew and sends everything again.
    pub struct ChatDetail {
        pub thread: Thread,
        pub items: Vec<ReviewItem>,
        pub rev: i64,
        pub epoch: String,
        pub questions: Vec<Question>,
        /// What its agents left running: no row of the chat has it.
        pub left: Vec<AgentCommand>,
        pub plan: Vec<PlanStep>,
        /// There are turns before the first one here.
        pub older: bool,
    }

    /// A command of an agent that goes on after its turn.
    pub struct AgentCommand {
        pub agent: String,
        pub command: String,
    }

    /// One step of Codex's plan.
    pub struct PlanStep {
        pub step: String,
        /// `"pending" | "running" | "done"`.
        pub status: String,
    }

    /// Something Codex waits for. The turn stands still until it is answered.
    pub struct Question {
        pub id: String,
        /// `"command" | "edit" | "permissions" | "choice" | "mcp"`.
        pub kind: String,
        pub title: String,
        pub command: Option<String>,
        pub cwd: Option<String>,
        pub reason: Option<String>,
        pub files: Vec<ChangedFile>,
        pub diff: Option<String>,
        pub choices: Vec<Choice>,
        pub fields: Vec<Field>,
        /// An address a server asks to open.
        pub url: Option<String>,
        /// See [`Question::asked_by`].
        pub agent: Option<String>,
        /// In milliseconds.
        pub at: i64,
    }

    /// One answer to a question.
    pub struct Choice {
        pub id: String,
        pub label: String,
    }

    /// One thing a question asks for.
    pub struct Field {
        pub id: String,
        pub header: String,
        pub question: String,
        pub options: Vec<FieldOption>,
        /// Something else than the options may be typed.
        pub other: bool,
        /// A password or the like: never shown.
        pub secret: bool,
    }

    /// One option of a field.
    pub struct FieldOption {
        pub label: String,
        pub description: String,
    }
}

/// The own agent of Argus, as [`ChatModel::agent`] and [`Thread::agent`] name it.
const OWN: &str = "argus";

impl ChatModel {
    /// Argus's own agent works with it, without Codex.
    pub fn is_own(&self) -> bool {
        self.agent == OWN
    }
}

impl ChatStatus {
    /// A chat can be had: with Codex, or with a model of this computer.
    pub fn has_chats(&self) -> bool {
        self.codex.ready || self.models.iter().any(ChatModel::is_own)
    }

    /// The model `id` is one of this computer, with which Argus's own agent works.
    pub fn is_own(&self, id: &str) -> bool {
        self.model(id).is_some_and(ChatModel::is_own)
    }

    /// An answer that says nothing about it counts as yes: a warning needs a reason.
    pub fn is_through(&self) -> bool {
        self.through != Some(false)
    }

    pub fn model(&self, id: &str) -> Option<&ChatModel> {
        self.models.iter().find(|m| m.id == id)
    }
}

impl Question {
    /// The agent that asks, when it is not the chat itself.
    pub fn asked_by(&self) -> Option<&str> {
        self.agent.as_deref().filter(|agent| !agent.trim().is_empty())
    }
}

impl CodexState {
    /// Codex was asked to start and has not answered yet.
    pub fn is_starting(&self) -> bool {
        !self.ready && self.error.is_empty()
    }
}

impl Thread {
    /// A chat with Argus's own agent. It takes a message only while it rests, and no pictures.
    pub fn is_own(&self) -> bool {
        self.agent == OWN
    }

    pub fn is_running(&self) -> bool {
        self.state == thread_state::RUNNING
    }

    pub fn is_waiting(&self) -> bool {
        self.state == thread_state::WAITING
    }

    /// A turn is open: Codex works, or waits for an answer.
    pub fn is_active(&self) -> bool {
        self.is_running() || self.is_waiting()
    }

    pub fn is_elsewhere(&self) -> bool {
        self.state == thread_state::ELSEWHERE
    }

    pub fn takes_messages(&self) -> bool {
        !self.is_elsewhere() && !self.archived && !(self.is_own() && self.is_active())
    }
}

/// `POST chat/<id>/send`: the words, pictures by their paths, and what is to be different from now
/// on. What is left out stays as it is.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Message {
    pub text: String,
    pub images: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

/// `POST chat`: where a new chat works, and its first message.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct NewChat {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// Instead of a project.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// `"folder" | "new_worktree"`.
    pub place: String,
    /// What a new worktree starts from.
    pub branch: String,
    /// Whether the folder's own settings for Codex count. `None`: the user was not asked yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trust: Option<bool>,
    #[serde(flatten)]
    pub message: Message,
}

impl NewChat {
    /// Codex would work in the same place as in `other`, with the same access.
    pub fn works_like(&self, other: &Self) -> bool {
        let work = |chat: &Self| Self {
            trust: None,
            message: Message {
                access: chat.message.access.clone(),
                ..Default::default()
            },
            ..chat.clone()
        };
        work(self) == work(other)
    }
}

/// Which chats [`threads_path`] asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThreadsQuery {
    pub project: Option<String>,
    pub search: String,
    pub archived: bool,
    pub cursor: Option<String>,
}

/// `chat`.
pub fn chat_path() -> &'static str {
    "chat"
}

impl ThreadsQuery {
    /// A chat of the project `id` (`None`: of none) is asked for. `project` holds one id, or
    /// several with commas between them: a folder and the repositories in it.
    pub fn takes(&self, id: Option<&str>) -> bool {
        let asked = self.project.as_deref();
        asked.is_none_or(|ids| id.is_some_and(|id| ids.split(',').any(|one| one == id)))
    }
}

/// `chat/threads?…`.
pub fn threads_path(query: &ThreadsQuery) -> String {
    let mut parts = Vec::new();
    if let Some(project) = &query.project {
        parts.push(format!("project={}", encode_component(project)));
    }
    if !query.search.is_empty() {
        parts.push(format!("search={}", encode_component(&query.search)));
    }
    if query.archived {
        parts.push("archived=1".into());
    }
    if let Some(cursor) = &query.cursor {
        parts.push(format!("cursor={}", encode_component(cursor)));
    }
    let query = if parts.is_empty() { "" } else { "?" };
    format!("chat/threads{query}{}", parts.join("&"))
}

/// `chat/<id>`.
pub fn thread_path(id: &str) -> String {
    format!("chat/{}", encode_component(id))
}

/// `chat/<id>?after=<rev>&epoch=<epoch>`.
pub fn thread_after_path(id: &str, after: i64, epoch: &str) -> String {
    format!("{}?after={after}&epoch={}", thread_path(id), encode_component(epoch))
}

/// What goes on with a chat in a terminal. Codex reads in the chat's file what it may do, but it does not
/// know the profile that Argus gives a chat that only reads: that level has to be named.
pub fn resume_command(id: &str, access: &str) -> String {
    let level = if access == "read" { " --sandbox read-only" } else { "" };
    format!("codex resume {id}{level}")
}

/// `chat/<id>/<action>`: `send`, `answer`, `stop`, `compact`, `name`, `archive`, `fork`, `release`.
pub fn thread_action_path(id: &str, action: &str) -> String {
    format!("{}/{action}", thread_path(id))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::api::models::from_value;

    #[test]
    fn a_status_says_whether_codex_starts_or_cannot() {
        let status: ChatStatus = from_value(&json!({"codex": {"ready": false}}));
        assert!(status.codex.is_starting());
        assert!(status.is_through(), "nothing said is no warning");
        let status: ChatStatus = from_value(&json!({
            "codex": {"path": null, "ready": false, "error": "Codex is not installed."},
            "through": false, "route_note": "Codex sends its requests to OpenAI itself."}));
        assert!(!status.codex.is_starting(), "it does not start by itself any more");
        assert!(!status.is_through());
        let status: ChatStatus = from_value(&json!({"models": [
            {"id": "gpt-6.2-sol", "name": "GPT-6.2 Sol", "effort": "medium", "default": true,
             "efforts": [{"id": "high", "text": "Thinks longer"}]}]}));
        let model = status.model("gpt-6.2-sol").unwrap();
        assert!(model.is_default);
        assert_eq!(model.efforts[0].text, "Thinks longer");
        assert_eq!(status.model("gpt-6.2-luna"), None);
    }

    #[test]
    fn a_model_of_this_computer_needs_no_codex() {
        let mut status: ChatStatus = from_value(&json!({
            "codex": {"ready": false, "error": "Codex is not installed."},
            "models": [{"id": "local/small", "name": "Small", "agent": "argus"}]}));
        assert!(status.has_chats() && status.is_own("local/small") && !status.is_own("gpt-6.2-sol"));
        // One that an older Argus lists is for Codex.
        status.models[0].agent.clear();
        assert!(!status.has_chats() && !status.is_own("local/small"));
        let chat = |state: &str| from_value::<Thread>(&json!({"agent": "argus", "state": state}));
        assert!(chat("idle").takes_messages() && !chat("running").takes_messages());
        assert!(from_value::<Thread>(&json!({"state": "running"})).takes_messages());
    }

    #[test]
    fn a_chat_reads_with_what_an_other_daemon_leaves_out_or_adds() {
        let detail: ChatDetail = from_value(&json!({
            "thread": {"id": "t1", "state": "waiting", "project_id": null, "tokens": null, "branch": null, "new": 1},
            "items": [{"seq": 3, "rev": 9, "kind": "tool", "tool": "edit", "args": "src/a.rs", "output": "+x",
                       "files": [{"path": "src/a.rs", "kind": "changed", "added": 1, "removed": 0}],
                       "images": ["/tmp/a.png"]}],
            "rev": 9, "epoch": "e1", "older": true, "left": [{"agent": "helper", "command": "npm run dev"}],
            "questions": [{"id": "q1", "kind": "command", "command": "npm test", "choices": [{"id": "accept", "label": "Yes"}],
                           "files": null, "fields": null}],
            "plan": [{"step": "Read", "status": "done"}]}));
        assert!(detail.thread.is_active() && detail.thread.is_waiting() && !detail.thread.is_running());
        assert_eq!(detail.items[0].files[0].added, 1);
        assert_eq!(detail.items[0].images, ["/tmp/a.png"]);
        assert_eq!(detail.questions[0].choices[0].label, "Yes");
        assert_eq!(detail.questions[0].url, None);
        assert_eq!((detail.rev, detail.plan.len(), detail.older), (9, 1, true));
        assert_eq!(
            (detail.left[0].agent.as_str(), detail.left[0].command.as_str()),
            ("helper", "npm run dev")
        );
        let older: ChatDetail = from_value(&json!({"thread": {"id": "t1"}}));
        assert!(older.left.is_empty());
    }

    #[test]
    fn a_terminal_gets_no_more_than_the_chat_had() {
        assert_eq!(resume_command("t1", "read"), "codex resume t1 --sandbox read-only");
        for access in ["ask", "work", "config", ""] {
            assert_eq!(resume_command("t1", access), "codex resume t1");
        }
    }

    #[test]
    fn only_what_was_picked_is_sent() {
        let plain = Message {
            text: "Why?".into(),
            ..Default::default()
        };
        assert_eq!(json!(plain), json!({"text": "Why?", "images": []}));
        let picked = NewChat {
            project_id: Some("p1".into()),
            place: "new_worktree".into(),
            branch: "main".into(),
            message: Message {
                model: Some("gpt-6.2-sol".into()),
                effort: Some("high".into()),
                access: Some("ask".into()),
                ..plain
            },
            ..Default::default()
        };
        assert_eq!(
            json!(picked),
            json!({"project_id": "p1", "place": "new_worktree", "branch": "main", "text": "Why?", "images": [],
                   "access": "ask", "model": "gpt-6.2-sol", "effort": "high"})
        );
        // The user can still change the words before an answer for the folder, not where Codex works or what it may do.
        let answered = NewChat {
            trust: Some(false),
            message: Message {
                text: "How?".into(),
                access: Some("ask".into()),
                ..Default::default()
            },
            ..picked.clone()
        };
        assert_eq!(json!(answered)["trust"], false);
        assert!(answered.works_like(&picked));
        let mut others = [picked.clone(), picked.clone(), picked.clone()];
        others[0].project_id = Some("p2".into());
        others[1].branch = "feat/x".into();
        others[2].message.access = Some("work".into());
        assert!(others.iter().all(|other| !other.works_like(&picked)));
    }

    #[test]
    fn paths_carry_what_is_asked_for() {
        assert_eq!(threads_path(&ThreadsQuery::default()), "chat/threads");
        let query = ThreadsQuery {
            project: Some("p1".into()),
            search: "two words & more".into(),
            archived: true,
            cursor: Some("a/b".into()),
        };
        assert_eq!(
            threads_path(&query),
            "chat/threads?project=p1&search=two%20words%20%26%20more&archived=1&cursor=a%2Fb"
        );
        assert_eq!(thread_after_path("t 1", 41, "e1"), "chat/t%201?after=41&epoch=e1");
        assert_eq!(thread_action_path("t1", "send"), "chat/t1/send");
    }
}
