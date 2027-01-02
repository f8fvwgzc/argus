//! What is stored of an issue and a context, and the checks on what a caller
//! sends for them.

use anyhow::{anyhow, bail, Result};
use argus_providers::{ProviderId, Tokens, Use, Work};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use std::collections::HashMap;

/// Longest title, in characters.
pub(crate) const TITLE_MAX: usize = 200;
/// Longest body, plan or message, in characters.
pub(crate) const BODY_MAX: usize = 200_000;
/// Longest branch name and path, in characters.
const BRANCH_MAX: usize = 250;
const PATH_MAX: usize = 4_096;
/// Most columns a board has, and the longest name of one, in characters.
pub(crate) const COLUMNS_MAX: usize = 12;
pub(crate) const COLUMN_NAME_MAX: usize = 40;
/// Longest id of a column a caller can name.
const COLUMN_ID_MAX: usize = 64;
/// Most tasks a plan has, and most files one task names.
pub(crate) const TASKS_MAX: usize = 100;
pub(crate) const FILES_MAX: usize = 50;
/// Longest detail of a task, in characters. A longer one that a model wrote is cut
/// there; a longer one that a caller sends is refused, so that nothing typed is lost
/// without a word.
pub(crate) const DETAIL_MAX: usize = 4_000;
/// The colours a column can have. The app knows what each name looks like.
pub(crate) const COLORS: [&str; 8] = ["grey", "navy", "blue", "teal", "green", "amber", "red", "violet"];

/// What a column of the board means, in the order of the board. Every issue has one of
/// them as its status; the columns a project shows are [`Column`]s, each of one kind.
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

/// A column of a project's board.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Column {
    /// Never changes and is never given to another column of the project.
    pub id: String,
    pub name: String,
    pub kind: Status,
    /// One of [`COLORS`].
    pub color: String,
}

/// The columns of a project that has none of its own: one per kind, its id the kind's name.
pub(crate) fn default_columns() -> Vec<Column> {
    let column = |kind: Status, name: &str, color: &str| Column {
        id: kind.name().to_string(),
        name: name.to_string(),
        kind,
        color: color.to_string(),
    };
    vec![
        column(Status::Backlog, "Backlog", "grey"),
        column(Status::Todo, "Todo", "blue"),
        column(Status::InProgress, "In progress", "navy"),
        column(Status::Hold, "On hold", "amber"),
        column(Status::Done, "Done", "green"),
        column(Status::Canceled, "Canceled", "grey"),
    ]
}

/// The place in `columns` of the one an issue is shown in: its own, else the first one
/// of its status, else the first one. The app shows it by the same rule.
pub(crate) fn shown_in(columns: &[Column], issue: &Issue) -> usize {
    let own = columns
        .iter()
        .position(|c| !issue.column.is_empty() && c.id == issue.column);
    own.or_else(|| columns.iter().position(|c| c.kind == issue.status))
        .unwrap_or(0)
}

/// One task of a plan.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct PlanTask {
    pub title: String,
    /// The files it changes, as the plan names them.
    pub files: Vec<String>,
    pub done: bool,
    /// What to do in it and how to check it: the lines under it in the plan, or the
    /// developer's own. Empty and not written without one, like `skip`, so a task that has
    /// neither is as 0.6.0 wrote it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// The developer left it out of the work.
    #[serde(skip_serializing_if = "is_false")]
    pub skip: bool,
}

fn is_false(flag: &bool) -> bool {
    !*flag
}

impl PlanTask {
    /// Chosen for the work and not done yet.
    pub(crate) fn waits(&self) -> bool {
        !self.done && !self.skip
    }
}

/// `text` as the detail of a task: without the space around it, at most [`DETAIL_MAX`]
/// characters.
pub(crate) fn detail_of(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let cut: String = text.trim().chars().take(DETAIL_MAX).collect();
    cut.trim_end().to_string()
}

/// Where the tasks of an approved plan stand, which go to the model one by one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum QueueState {
    /// A task is worked on, or the next one is being started.
    On,
    /// The developer stopped it, or Argus could not go on by itself.
    #[default]
    Stopped,
    /// A task failed.
    Failed,
    /// No chosen task is left.
    Done,
}

impl<'de> Deserialize<'de> for QueueState {
    /// A state that a later version writes reads as stopped: an issue must stay readable,
    /// and from there the developer can go on.
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<QueueState, D::Error> {
        Ok(match Value::deserialize(from)?.as_str() {
            Some("on") => QueueState::On,
            Some("failed") => QueueState::Failed,
            Some("done") => QueueState::Done,
            _ => QueueState::Stopped,
        })
    }
}

/// Longest reason a queue keeps for not going on, in characters.
const WHY_MAX: usize = 1_000;

/// The queue of an issue: there once its plan was approved.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Queue {
    pub state: QueueState,
    /// The place in the tasks, from 0, of the one that is worked on or comes next; none
    /// when no chosen task is left.
    pub at: Option<usize>,
    /// Why it does not go on; empty while it does and after a stop of the developer.
    pub why: String,
    /// The engine that runs it. Run state is in memory, so a queue that is on for
    /// another engine than the one asked was cut off by a restart. Not shown.
    pub engine: String,
}

impl Queue {
    pub(crate) fn on(at: usize, engine: &str) -> Queue {
        Queue {
            state: QueueState::On,
            at: Some(at),
            why: String::new(),
            engine: engine.to_string(),
        }
    }

    /// It does not go on, at the task `at`. Of `why` it keeps [`WHY_MAX`] characters.
    pub(crate) fn halted(state: QueueState, at: Option<usize>, why: &str) -> Queue {
        Queue {
            state,
            at,
            why: why.chars().take(WHY_MAX).collect(),
            engine: String::new(),
        }
    }

    /// The list was `before` and is `tasks` now: the queue points at the task it stood
    /// at, wherever the developer put that. A task is known by its title; one that is
    /// gone or worded anew leaves the queue where it was.
    pub(crate) fn keep_at(&mut self, before: &[PlanTask], tasks: &[PlanTask]) {
        let Some(was) = self.at.and_then(|at| before.get(at)) else {
            return;
        };
        let same = |at: &usize| tasks.get(*at).is_some_and(|task| task.title == was.title);
        let open = || tasks.iter().position(|task| !task.done && task.title == was.title);
        self.at = self.at.filter(same).or_else(open).or(self.at);
    }

    /// The tasks changed under a queue that does not run: it points at the next chosen
    /// task again. Without one it is done; with one, a queue that was done waits for the
    /// developer to go on, and so does one that failed at another task than the next one:
    /// "failed" with its reason is said of the task the queue stands at. `engine` names
    /// the board that asks: a queue that another one left on does not run either.
    pub(crate) fn follow(&mut self, tasks: &[PlanTask], engine: &str) {
        if self.state == QueueState::On && self.engine == engine {
            return;
        }
        if self.state == QueueState::On {
            *self = Queue::halted(QueueState::Stopped, self.at, "");
        }
        let was = self.at;
        self.at = tasks.iter().position(PlanTask::waits);
        match (self.at, self.state) {
            (None, _) => (self.state, self.why) = (QueueState::Done, String::new()),
            (Some(_), QueueState::Done) => self.state = QueueState::Stopped,
            // The task that failed is not the next one any more (it was ticked, left out,
            // or another one is chosen before it): the next one did not fail, and the
            // reason was not its own.
            (at, QueueState::Failed) if at != was => (self.state, self.why) = (QueueState::Stopped, String::new()),
            // A reason of a stopped queue speaks of the task it stood at, too.
            (at, QueueState::Stopped) if at != was => self.why.clear(),
            _ => {}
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
    /// The column it stands in, by id. Empty: the first one of its status. What is
    /// empty of these three is not written, so such a record is as 0.5.5 wrote it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub column: String,
    /// The folder of the project it is about, relative to the project's; empty: none.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub service: String,
    /// The project whose repository the work is in, where its own one is a folder that holds
    /// it. Empty: its own.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub repository: String,
    /// The tasks of its plan, in their order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<PlanTask>,
    /// There once the plan was approved, and not written before: the record of an issue
    /// without one is as 0.6.0 wrote it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queue: Option<Queue>,
    /// Codex's thread in a record from before there were others: read by
    /// [`Issue::with_old_thread`], never written.
    #[serde(skip_serializing)]
    pub session_id: Option<String>,
    #[serde(skip_serializing)]
    pub told: Option<Told>,
}

impl Issue {
    /// The project whose repository the work is in.
    pub(crate) fn works_in(&self) -> &str {
        match self.repository.as_str() {
            "" => &self.project_id,
            repository => repository,
        }
    }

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
    /// The tasks the thread was last given to work on, with their marks; empty and
    /// not written without tasks. The hash of the list in the form it was given: whole
    /// for a run on all tasks, short for one that goes task by task (`prompt`).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub work_tasks: String,
    /// The folder of the project the thread was last told the issue is about; empty
    /// and not written when it was told of none.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub service: String,
    /// What the thread was last told of the branch; empty and not written before that.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub branch: String,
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
        let title = one_line(text);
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
            .map_err(|_| anyhow!("`status` must be {KINDS}"))
    }

    /// The id of a column; `Some("")` (`null` or the empty text) is no column of its own.
    pub(crate) fn column(&self) -> Result<Option<&'a str>> {
        if self.0.get("column").is_some_and(Value::is_null) {
            return Ok(Some(""));
        }
        Ok(self.text("column", COLUMN_ID_MAX)?.map(str::trim))
    }

    /// A folder inside the project, relative to its root and with `/` between its
    /// parts; `null`, the empty text and `.` are none.
    pub(crate) fn service(&self) -> Result<Option<String>> {
        if self.0.get("service").is_some_and(Value::is_null) {
            return Ok(Some(String::new()));
        }
        let Some(path) = self.text("service", PATH_MAX)? else {
            return Ok(None);
        };
        let path = path.trim();
        if matches!(path, "" | "." | "./") {
            return Ok(Some(String::new()));
        }
        let path = path.strip_prefix("./").unwrap_or(path);
        let path = path.strip_suffix('/').unwrap_or(path);
        let inside = !path.is_empty() && path.split('/').all(|part| !matches!(part, "" | "." | ".."));
        if !inside || path.contains(|c: char| c.is_control() || c == '\\') {
            bail!("`service` must be a folder inside the project, relative to its root");
        }
        Ok(Some(path.to_string()))
    }

    /// The tasks of the plan as the developer has them now.
    pub(crate) fn tasks(&self) -> Result<Option<Vec<PlanTask>>> {
        let Some(value) = self.0.get("tasks") else {
            return Ok(None);
        };
        let wrong = || anyhow!("`tasks` must be a list of tasks, each with a title");
        let list = value.as_array().ok_or_else(wrong)?;
        if list.len() > TASKS_MAX {
            bail!("`tasks` has {} tasks, at most {TASKS_MAX} are allowed", list.len());
        }
        let mut tasks = Vec::new();
        for (n, task) in list.iter().enumerate() {
            let n = n + 1;
            let task = task.as_object().ok_or_else(wrong)?;
            let title = task.get("title").and_then(Value::as_str);
            let title = one_line(title.ok_or_else(|| anyhow!("task {n}: `title` must be a text"))?);
            match title.chars().count() {
                0 => bail!("task {n}: `title` is empty, say what is to do"),
                length if length > TITLE_MAX => {
                    bail!("task {n}: `title` has {length} characters, at most {TITLE_MAX} are allowed")
                }
                _ => {}
            }
            let mut files: Vec<String> = Vec::new();
            if let Some(sent) = task.get("files").filter(|sent| !sent.is_null()) {
                let wrong = || anyhow!("task {n}: `files` must be a list of at most {FILES_MAX} paths");
                for file in sent.as_array().ok_or_else(wrong)? {
                    let file = file.as_str().ok_or_else(wrong)?.trim();
                    if file.chars().count() > PATH_MAX {
                        return Err(wrong());
                    }
                    if !file.is_empty() && !files.iter().any(|known| known == file) {
                        files.push(file.to_string());
                    }
                }
                if files.len() > FILES_MAX {
                    return Err(wrong());
                }
            }
            let flag = |key: &str| match task.get(key) {
                None | Some(Value::Null) => Ok(false),
                Some(Value::Bool(flag)) => Ok(*flag),
                Some(_) => Err(anyhow!("task {n}: `{key}` must be true or false")),
            };
            let detail = match task.get("detail") {
                None | Some(Value::Null) => String::new(),
                Some(Value::String(text)) => {
                    // Counted as it is kept: without the space around it.
                    let length = text.replace("\r\n", "\n").trim().chars().count();
                    if length > DETAIL_MAX {
                        bail!("task {n}: `detail` has {length} characters, at most {DETAIL_MAX} are allowed");
                    }
                    detail_of(text)
                }
                Some(_) => bail!("task {n}: `detail` must be a text"),
            };
            tasks.push(PlanTask {
                title,
                files,
                done: flag("done")?,
                detail,
                skip: flag("skip")?,
            });
        }
        Ok(Some(tasks))
    }

    /// `true` or `false`; `false` when the field is not sent.
    pub(crate) fn flag(&self, key: &str) -> Result<bool> {
        match self.0.get(key) {
            None | Some(Value::Null) => Ok(false),
            Some(Value::Bool(flag)) => Ok(*flag),
            Some(_) => bail!("`{key}` must be true or false"),
        }
    }

    /// The place of a task in the list, from 0.
    pub(crate) fn place(&self, key: &str) -> Result<usize> {
        let place = self.0.get(key).and_then(Value::as_u64);
        let place = place.and_then(|place| usize::try_from(place).ok());
        place.ok_or_else(|| anyhow!("`{key}` must be the place of a task in the list, counted from 0"))
    }

    /// The columns of a board as a caller wants them, checked. `known` are the columns
    /// it has. A new one has no id yet.
    pub(crate) fn columns(&self, known: &[Column]) -> Result<Vec<Column>> {
        let wrong = || anyhow!("`columns` must be a list of columns, each with a name, a kind and a color");
        let list = self.0.get("columns").and_then(Value::as_array).ok_or_else(wrong)?;
        if !(1..=COLUMNS_MAX).contains(&list.len()) {
            bail!(
                "`columns` has {} columns, a board has between 1 and {COLUMNS_MAX}",
                list.len()
            );
        }
        let mut columns: Vec<Column> = Vec::new();
        for (n, sent) in list.iter().enumerate() {
            let n = n + 1;
            let sent = sent.as_object().ok_or_else(wrong)?;
            let text = |key: &str| match sent.get(key) {
                None | Some(Value::Null) => Ok(""),
                Some(value) => value
                    .as_str()
                    .ok_or_else(|| anyhow!("column {n}: `{key}` must be a text")),
            };
            let name = one_line(text("name")?);
            match name.chars().count() {
                0 => bail!("column {n}: `name` is empty, give the column a name"),
                length if length > COLUMN_NAME_MAX => {
                    bail!("column {n}: `name` has {length} characters, at most {COLUMN_NAME_MAX} are allowed")
                }
                _ => {}
            }
            if columns.iter().any(|c| c.name.to_lowercase() == name.to_lowercase()) {
                bail!(
                    "column {n}: the name \"{name}\" is taken by another column (capital letters make no difference)"
                );
            }
            let kind = Status::deserialize(sent.get("kind").unwrap_or(&Value::Null))
                .map_err(|_| anyhow!("column {n}: `kind` must be {KINDS}"))?;
            let color = match text("color")? {
                "" => COLORS[0],
                color => color,
            };
            if !COLORS.contains(&color) {
                bail!("column {n}: `color` must be grey, navy, blue, teal, green, amber, red or violet");
            }
            let id = text("id")?.trim();
            if !id.is_empty() {
                if !known.iter().any(|c| c.id == id) {
                    bail!("column {n}: `id` is not a column of this board, leave it empty for a new column");
                }
                if columns.iter().any(|c| c.id == id) {
                    bail!("column {n}: `id` is the one of another column in the list");
                }
            }
            columns.push(Column {
                id: id.to_string(),
                name,
                kind,
                color: color.to_string(),
            });
        }
        Ok(columns)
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

/// The six kinds, as an error names them.
const KINDS: &str = "backlog, todo, in_progress, hold, done or canceled";

/// `text` on one line, with one space between its words and none around them.
pub(crate) fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The first line with words in `text`, on one line and at most `max`
/// characters.
pub(crate) fn brief(text: &str, max: usize) -> String {
    let line = one_line(text.lines().find(|l| !l.trim().is_empty()).unwrap_or(""));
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
            work_tasks: String::new(),
            branch: String::new(),
            service: String::new(),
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
    fn an_issue_is_shown_in_one_column() {
        let columns = default_columns();
        let ids: Vec<&str> = columns.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["backlog", "todo", "in_progress", "hold", "done", "canceled"]);
        assert!(columns
            .iter()
            .all(|c| c.id == c.kind.name() && COLORS.contains(&c.color.as_str())));
        let issue = |status: Status, column: &str| Issue {
            status,
            column: column.into(),
            ..Issue::default()
        };
        // Its own column, whatever its status; without one, the first of its status.
        assert_eq!(shown_in(&columns, &issue(Status::Hold, "")), 3);
        assert_eq!(shown_in(&columns, &issue(Status::Hold, "done")), 4);
        assert_eq!(shown_in(&columns, &issue(Status::Hold, "gone")), 3);
        let column = |id: &str, kind: Status| Column {
            id: id.into(),
            kind,
            ..Column::default()
        };
        let own = [
            column("a", Status::Todo),
            column("b", Status::Done),
            column("c", Status::Todo),
        ];
        assert_eq!(shown_in(&own, &issue(Status::Todo, "c")), 2);
        assert_eq!(shown_in(&own, &issue(Status::Todo, "")), 0);
        assert_eq!(shown_in(&own, &issue(Status::Done, "gone")), 1);
        // No column of its status: the first one.
        assert_eq!(shown_in(&own[1..], &issue(Status::Hold, "")), 0);
        assert_eq!(shown_in(&[], &issue(Status::Hold, "")), 0);
    }

    #[test]
    fn what_is_new_in_a_record_is_beside_what_0_5_5_wrote() {
        let plain = Issue {
            id: "a".into(),
            ..Issue::default()
        };
        let written = serde_json::to_value(&plain).unwrap();
        for key in ["column", "service", "tasks", "queue", "session_id", "told"] {
            assert!(written.get(key).is_none(), "{key} is not written while it is empty");
        }
        let full = Issue {
            column: "c1".into(),
            service: "apps/api".into(),
            tasks: vec![PlanTask {
                title: "One".into(),
                files: vec!["a.rs".into()],
                done: true,
                ..PlanTask::default()
            }],
            ..plain.clone()
        };
        let written = serde_json::to_value(&full).unwrap();
        assert_eq!(
            written["tasks"],
            json!([{ "title": "One", "files": ["a.rs"], "done": true }])
        );
        assert_eq!(
            (&written["column"], &written["service"]),
            (&json!("c1"), &json!("apps/api"))
        );
        assert_eq!(written["status"], "backlog", "the status stays one of the six");
        assert_eq!(serde_json::from_value::<Issue>(written).unwrap(), full);
        // A task of which a later version keeps more.
        let later: Issue = serde_json::from_str(r#"{"id":"a","tasks":[{"title":"One","test":"cargo test"}]}"#).unwrap();
        assert_eq!((later.tasks[0].title.as_str(), later.tasks[0].done), ("One", false));
    }

    #[test]
    fn what_0_7_0_keeps_of_a_task_and_a_queue_is_written_only_when_it_is_there() {
        let task = PlanTask {
            title: "One".into(),
            detail: "Do it.\nCheck it.".into(),
            skip: true,
            ..PlanTask::default()
        };
        let written = serde_json::to_value(&task).unwrap();
        assert_eq!(
            written,
            json!({ "title": "One", "files": [], "done": false, "detail": "Do it.\nCheck it.", "skip": true })
        );
        assert_eq!(serde_json::from_value::<PlanTask>(written).unwrap(), task);
        // A task of 0.6.0 reads as chosen and without a detail, and is written as it was.
        let old = r#"{"title":"One","files":["a.rs"],"done":true}"#;
        let read: PlanTask = serde_json::from_str(old).unwrap();
        assert_eq!((read.detail.as_str(), read.skip, read.waits()), ("", false, false));
        assert_eq!(serde_json::to_string(&read).unwrap(), old);
        assert_eq!(detail_of(" a\r\nb \n"), "a\nb");
        assert_eq!(detail_of(&"ü".repeat(DETAIL_MAX + 9)).chars().count(), DETAIL_MAX);

        let issue = Issue {
            id: "a".into(),
            queue: Some(Queue::on(2, "e1")),
            ..Issue::default()
        };
        let written = serde_json::to_value(&issue).unwrap();
        assert_eq!(
            written["queue"],
            json!({ "state": "on", "at": 2, "why": "", "engine": "e1" })
        );
        assert_eq!(serde_json::from_value::<Issue>(written).unwrap(), issue);
        // A state of a later version leaves the issue readable.
        let later: Issue = serde_json::from_str(r#"{"id":"a","queue":{"state":"paused","at":1}}"#).unwrap();
        assert_eq!(later.queue, Some(Queue::halted(QueueState::Stopped, Some(1), "")));
    }

    #[test]
    fn a_queue_that_does_not_run_follows_its_tasks() {
        let task = |done: bool, skip: bool| PlanTask {
            done,
            skip,
            ..PlanTask::default()
        };
        let tasks = [task(true, false), task(false, true), task(false, false)];
        // The task that failed is done now: the next one did not fail, the queue waits at it.
        let mut queue = Queue::halted(QueueState::Failed, Some(0), "no credit");
        queue.follow(&tasks, "e1");
        assert_eq!(queue, Queue::halted(QueueState::Stopped, Some(2), ""));
        // While the failed task is still the next one, it stays failed with its reason.
        let mut failed = Queue::halted(QueueState::Failed, Some(2), "no credit");
        failed.follow(&tasks, "e1");
        assert_eq!(failed, Queue::halted(QueueState::Failed, Some(2), "no credit"));
        // A task before it is chosen again: that one is next, and it did not fail.
        failed.follow(&[task(false, false), task(false, true), task(false, false)], "e1");
        assert_eq!(failed, Queue::halted(QueueState::Stopped, Some(0), ""));
        // A queue that was stopped in a task says so only while that task is the next one.
        let mut stopped = Queue::halted(QueueState::Stopped, Some(2), "stopped in this task");
        stopped.follow(&tasks, "e1");
        assert_eq!(
            stopped,
            Queue::halted(QueueState::Stopped, Some(2), "stopped in this task")
        );
        stopped.follow(&[task(false, false), task(false, true), task(false, false)], "e1");
        assert_eq!(stopped, Queue::halted(QueueState::Stopped, Some(0), ""));
        // Nothing is left: it is done. A task comes back: it waits for the developer.
        queue.follow(&tasks[..2], "e1");
        assert_eq!(queue, Queue::halted(QueueState::Done, None, ""));
        queue.follow(&tasks, "e1");
        assert_eq!(queue, Queue::halted(QueueState::Stopped, Some(2), ""));
        let long = Queue::halted(QueueState::Failed, Some(0), &"é".repeat(1_001));
        assert_eq!(long.why, "é".repeat(1_000));
        // One that runs stays at its task when the list is sorted.
        let named = |titles: &[&str]| -> Vec<PlanTask> {
            let task = |title: &&str| PlanTask {
                title: title.to_string(),
                ..PlanTask::default()
            };
            titles.iter().map(task).collect()
        };
        let mut runs = Queue::on(1, "e1");
        runs.keep_at(&named(&["a", "b", "c"]), &named(&["b", "c", "a"]));
        assert_eq!(runs, Queue::on(0, "e1"));
        runs.keep_at(&named(&["b", "c", "a"]), &named(&["x", "c", "a"]));
        assert_eq!(runs, Queue::on(0, "e1"), "its task is gone");
        runs.keep_at(&named(&["x"]), &[]);
        assert_eq!(runs, Queue::on(0, "e1"));
        // One that runs is the run's; one that another engine left on does not run.
        let mut on = Queue::on(0, "e1");
        on.follow(&tasks, "e1");
        assert_eq!(on, Queue::on(0, "e1"));
        on.follow(&tasks, "e2");
        assert_eq!(on, Queue::halted(QueueState::Stopped, Some(2), ""));
    }

    #[test]
    fn brief_is_one_short_line() {
        assert_eq!(brief("\n  a   b\nc", 10), "a b");
        assert_eq!(brief("abcdef", 4), "abc…");
        assert_eq!(brief("", 4), "");
    }
}
