//! What is stored of an issue and a context, and the checks on what a caller
//! sends for them.

use anyhow::{anyhow, bail, Result};
use argus_providers::{ProviderId, Tokens, Use, Work};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashMap;

/// Longest title, in characters.
pub(crate) const TITLE_MAX: usize = 200;
/// Longest body, plan or message, in characters.
pub(crate) const BODY_MAX: usize = 200_000;
/// Longest branch name and path, in characters.
const BRANCH_MAX: usize = 250;
const PATH_MAX: usize = 4_096;

/// The columns of the board, in their order.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Status {
    #[default]
    Backlog,
    Todo,
    InProgress,
    Hold,
    Done,
    Canceled,
}

impl Status {
    /// As the API writes it.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Status::Backlog => "backlog",
            Status::Todo => "todo",
            Status::InProgress => "in_progress",
            Status::Hold => "hold",
            Status::Done => "done",
            Status::Canceled => "canceled",
        }
    }
}

/// What a model is asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
    Discuss,
    Plan,
    Work,
}

impl Mode {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Mode::Discuss => "discuss",
            Mode::Plan => "plan",
            Mode::Work => "work",
        }
    }

    /// The same for the routing.
    pub(crate) fn work(self) -> Work {
        match self {
            Mode::Discuss => Work::Discuss,
            Mode::Plan => Work::Plan,
            Mode::Work => Work::Work,
        }
    }
}

/// An issue as stored. Every field has a default, so a record written by
/// another version of Argus stays readable.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Issue {
    pub id: String,
    pub project_id: String,
    pub number: i64,
    pub title: String,
    pub body: String,
    pub status: Status,
    /// Orders the issues of one column.
    pub position: f64,
    pub contexts: Vec<String>,
    /// Empty without one.
    pub branch: String,
    pub worktree: Option<String>,
    pub plan: String,
    /// The model chosen for this issue; `None`: the rules decide.
    #[serde(rename = "use")]
    pub pick: Option<Use>,
    /// What each provider has of the conversation.
    pub threads: HashMap<ProviderId, Thread>,
    pub created_at: i64,
    pub updated_at: i64,
    /// Codex's thread in a record from before there were others: read by
    /// [`Issue::with_old_thread`], never written.
    #[serde(skip_serializing)]
    pub session_id: Option<String>,
    #[serde(skip_serializing)]
    pub told: Option<Told>,
}

impl Issue {
    /// The issue with the one thread of an old record in its place.
    pub(crate) fn with_old_thread(mut self) -> Issue {
        if let Some(id) = self.session_id.take() {
            let thread = Thread {
                id: Some(id),
                told: self.told.take(),
                ..Thread::default()
            };
            self.threads.entry(ProviderId::Codex).or_insert(thread);
        }
        self
    }
}

/// What one provider has of an issue's conversation.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Thread {
    /// The CLI's own id of it.
    pub id: Option<String>,
    /// What it has been given; `None` until it has read its first prompt.
    pub told: Option<Told>,
    /// The last message in the issue's conversation it was told of.
    pub seen: i64,
    /// What the CLI has counted for the whole thread. `None` when that is not
    /// known: a run goes on or was cut off, or the record is from before this
    /// was kept.
    pub used: Option<Tokens>,
    /// Whether anybody named a model or a level for its last run: the choice for the issue,
    /// or Codex's settings. `None` in a record from before this was kept.
    pub named: Option<bool>,
}

/// A named note of a project, as stored.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Context {
    pub id: String,
    pub project_id: String,
    pub title: String,
    pub body: String,
    /// Empty without one.
    pub branch: String,
    pub worktree: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Hashes of what a thread has read of its issue, so that a later prompt
/// carries only what is new.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Told {
    pub mode: Option<Mode>,
    pub title: String,
    pub body: String,
    pub notes: Vec<ToldNote>,
    /// The plan the thread knows: it wrote it, or was given it.
    pub plan: String,
    /// The plan the thread was last given to work on.
    pub work_plan: String,
    /// It began before the code graph was ready, so it still gets a brief.
    pub no_code: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ToldNote {
    pub id: String,
    /// Kept to name a note that is no longer linked.
    pub title: String,
    pub hash: String,
}

/// The fields of a request body.
pub(crate) struct Fields<'a>(&'a Map<String, Value>);

impl<'a> Fields<'a> {
    pub(crate) fn of(body: &'a Value) -> Result<Fields<'a>> {
        body.as_object()
            .map(Fields)
            .ok_or_else(|| anyhow!("the request needs a JSON object of at most 1 MiB"))
    }

    /// A text of at most `max` characters; `None` when the field is not sent.
    fn text(&self, key: &str, max: usize) -> Result<Option<&'a str>> {
        let Some(value) = self.0.get(key) else {
            return Ok(None);
        };
        let text = value.as_str().ok_or_else(|| anyhow!("`{key}` must be a text"))?;
        let length = text.chars().count();
        if length > max {
            bail!("`{key}` has {length} characters, at most {max} are allowed");
        }
        Ok(Some(text))
    }

    /// One line, without the spaces around it.
    pub(crate) fn title(&self) -> Result<Option<String>> {
        let Some(text) = self.text("title", TITLE_MAX)? else {
            return Ok(None);
        };
        let title = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if title.is_empty() {
            bail!("`title` is empty, give it a name");
        }
        Ok(Some(title))
    }

    pub(crate) fn new_title(&self) -> Result<String> {
        self.title()?
            .ok_or_else(|| anyhow!("`title` is required, give it a name"))
    }

    /// A long text: `body`, `plan` or `message`.
    pub(crate) fn long(&self, key: &str) -> Result<Option<String>> {
        Ok(self.text(key, BODY_MAX)?.map(String::from))
    }

    pub(crate) fn project_id(&self) -> Result<Option<&'a str>> {
        self.text("project_id", PATH_MAX)
    }

    /// Refuse a change of project: numbers, notes and worktrees are the
    /// project's.
    pub(crate) fn stays_in(&self, project_id: &str) -> Result<()> {
        match self.project_id()? {
            Some(id) if id != project_id => bail!("it cannot move to another project, create it there"),
            _ => Ok(()),
        }
    }

    pub(crate) fn status(&self) -> Result<Option<Status>> {
        let Some(value) = self.0.get("status") else {
            return Ok(None);
        };
        Status::deserialize(value)
            .map(Some)
            .map_err(|_| anyhow!("`status` must be backlog, todo, in_progress, hold, done or canceled"))
    }

    pub(crate) fn mode(&self) -> Result<Mode> {
        let value = self.0.get("mode").unwrap_or(&Value::Null);
        Mode::deserialize(value).map_err(|_| anyhow!("`mode` must be discuss, plan or work"))
    }

    pub(crate) fn position(&self) -> Result<Option<f64>> {
        let Some(value) = self.0.get("position") else {
            return Ok(None);
        };
        value
            .as_f64()
            .filter(|p| p.is_finite())
            .map(Some)
            .ok_or_else(|| anyhow!("`position` must be a number"))
    }

    /// The model chosen for the issue; `Some(None)` (`null`) leaves it to the rules.
    pub(crate) fn pick(&self) -> Result<Option<Option<Use>>> {
        self.0.get("use").map(Use::read).transpose()
    }

    /// The linked contexts, each once and in the order sent.
    pub(crate) fn contexts(&self) -> Result<Option<Vec<String>>> {
        let Some(value) = self.0.get("contexts") else {
            return Ok(None);
        };
        let wrong = || anyhow!("`contexts` must be a list of context ids");
        let mut ids: Vec<String> = Vec::new();
        for id in value.as_array().ok_or_else(wrong)? {
            let id = id.as_str().ok_or_else(wrong)?;
            if !ids.iter().any(|known| known == id) {
                ids.push(id.to_string());
            }
        }
        Ok(Some(ids))
    }

    /// A branch name; `null` and the empty text clear it.
    pub(crate) fn branch(&self) -> Result<Option<String>> {
        if self.0.get("branch").is_some_and(Value::is_null) {
            return Ok(Some(String::new()));
        }
        let Some(name) = self.text("branch", BRANCH_MAX)?.map(str::trim) else {
            return Ok(None);
        };
        if name.starts_with('-') || name.contains(|c: char| c.is_whitespace() || c.is_control()) {
            bail!("`branch` is not a branch name");
        }
        Ok(Some(name.to_string()))
    }

    /// A worktree path, not yet checked against the project; `Some(None)`
    /// (`null` or the empty text) clears it.
    pub(crate) fn worktree(&self) -> Result<Option<Option<&'a str>>> {
        if self.0.get("worktree").is_some_and(Value::is_null) {
            return Ok(Some(None));
        }
        Ok(self
            .text("worktree", PATH_MAX)?
            .map(|path| Some(path).filter(|p| !p.trim().is_empty())))
    }
}

/// The first line with words in `text`, on one line and at most `max`
/// characters.
pub(crate) fn brief(text: &str, max: usize) -> String {
    let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= max {
        return line;
    }
    let cut: String = line.chars().take(max.saturating_sub(1)).collect();
    cut.trim_end().to_string() + "…"
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fields_are_checked() {
        let body = json!({
            "title": "  Fix\n the  cache ", "status": "in_progress", "position": 3.5,
            "contexts": ["a", "b", "a"], "branch": null, "worktree": ""
        });
        let f = Fields::of(&body).unwrap();
        assert_eq!(f.title().unwrap().unwrap(), "Fix the cache");
        assert_eq!(f.status().unwrap(), Some(Status::InProgress));
        assert_eq!(f.position().unwrap(), Some(3.5));
        assert_eq!(f.contexts().unwrap().unwrap(), ["a", "b"]);
        assert_eq!(f.branch().unwrap(), Some(String::new()));
        assert_eq!(f.worktree().unwrap(), Some(None));
        assert_eq!(f.long("plan").unwrap(), None);
        assert!(f.mode().is_err());

        for body in [
            json!({ "title": " \n" }),
            json!({ "title": 3 }),
            json!({ "title": "x".repeat(TITLE_MAX + 1) }),
        ] {
            assert!(Fields::of(&body).unwrap().title().is_err(), "{body}");
        }
        let exact = json!({ "title": "ü".repeat(TITLE_MAX), "body": "ü".repeat(BODY_MAX) });
        let exact = Fields::of(&exact).unwrap();
        assert!(exact.title().is_ok() && exact.long("body").is_ok());
        let long = json!({ "body": "x".repeat(BODY_MAX + 1) });
        assert!(Fields::of(&long).unwrap().long("body").is_err());
        let wrong = json!({ "status": "open", "position": "1", "contexts": "a", "branch": "--force", "mode": "yolo" });
        let wrong = Fields::of(&wrong).unwrap();
        assert!(wrong.status().is_err() && wrong.position().is_err() && wrong.contexts().is_err());
        assert!(wrong.branch().is_err() && wrong.mode().is_err());
        assert!(Fields::of(&Value::Null).is_err());
    }

    #[test]
    fn a_record_of_another_version_is_read() {
        let issue: Issue = serde_json::from_str(r#"{"id":"a","status":"hold","labels":["new"]}"#).unwrap();
        assert_eq!((issue.id.as_str(), issue.status), ("a", Status::Hold));
        assert!(issue.with_old_thread().threads.is_empty());

        // All that was stored while Codex was the only one.
        let old = r##"{"id":"a","project_id":"p1","number":12,"title":"Fix the cache","body":"It forgets.",
            "status":"in_progress","position":3.5,"contexts":["n1"],"branch":"argus/12-fix-the-cache",
            "worktree":"/w/12-fix-the-cache","session_id":"t-1","plan":"# Goal","created_at":5,"updated_at":6,
            "told":{"mode":"plan","title":"h1","body":"h2","notes":[{"id":"n1","title":"Meeting","hash":"h3"}],
                    "plan":"h4","work_plan":"h5"}}"##;
        let issue = serde_json::from_str::<Issue>(old).unwrap().with_old_thread();
        let told = Told {
            mode: Some(Mode::Plan),
            title: "h1".into(),
            body: "h2".into(),
            notes: vec![ToldNote {
                id: "n1".into(),
                title: "Meeting".into(),
                hash: "h3".into(),
            }],
            plan: "h4".into(),
            work_plan: "h5".into(),
            no_code: false,
        };
        let thread = Thread {
            id: Some("t-1".into()),
            told: Some(told),
            ..Thread::default()
        };
        assert_eq!(
            issue,
            Issue {
                id: "a".into(),
                project_id: "p1".into(),
                number: 12,
                title: "Fix the cache".into(),
                body: "It forgets.".into(),
                status: Status::InProgress,
                position: 3.5,
                contexts: vec!["n1".into()],
                branch: "argus/12-fix-the-cache".into(),
                worktree: Some("/w/12-fix-the-cache".into()),
                plan: "# Goal".into(),
                threads: HashMap::from([(ProviderId::Codex, thread)]),
                created_at: 5,
                updated_at: 6,
                ..Issue::default()
            }
        );
        // Written and read again it is the same.
        let again = serde_json::to_string(&issue).unwrap();
        assert_eq!(serde_json::from_str::<Issue>(&again).unwrap().with_old_thread(), issue);
        // One nobody had talked about yet.
        let quiet: Issue = serde_json::from_str(r#"{"id":"a","session_id":null,"told":null}"#).unwrap();
        assert!(quiet.with_old_thread().threads.is_empty());
    }

    #[test]
    fn brief_is_one_short_line() {
        assert_eq!(brief("\n  a   b\nc", 10), "a b");
        assert_eq!(brief("abcdef", 4), "abc…");
        assert_eq!(brief("", 4), "");
    }
}
