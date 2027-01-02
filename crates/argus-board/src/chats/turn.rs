//! One turn of Argus's own agent in a chat: the folder it works in, what it is told, and what came
//! of it. It runs on a thread of its own, so the page shows the message at once.

use super::{is_same, repository, Chat, FULL, LAST_MAX, SHORTER};
use crate::own::{whole, OwnTurn, LIMIT};
use crate::run::Refused;
use crate::start::INDEX_WAIT;
use crate::steps::{in_words, Steps};
use crate::talk::Talk;
use crate::{lock, prompt, BriefAsk, Host, ProjectInfo, Shared};
use anyhow::{bail, Result};
use argus_projects::{checkout, one_line};
use argus_providers::{Tokens, WorkAsk, WorkEnd, Worked};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Characters of the error that is shown.
const ERROR_MAX: usize = 1_000;
/// Characters of a token, for the part of the room that what was said before may take.
const PER_TOKEN: u64 = 3;
/// What may be told of what was said before, in characters: a quarter of the room, and no more
/// than this.
const TOLD_MAX: u64 = 24_000;
const GONE: &str = "The worktree of this chat is gone. The agent works in a new one.";
const CHANGED: &str = "What you changed for it is in this worktree. See it with show_changes.";

const READS: &str = "\
Answer the developer's message. Look up in the code what you need, and answer with facts from it, naming files and \
functions. You can only read here: change nothing. When the message asks for a change, say what you would change, and \
that the developer can allow it with the button under the message box.";
const WRITES: &str = "\
Do what the developer's message asks. A question only needs an answer. For a change, change the files with your tools \
instead of writing down what should be done. You work in a git worktree that is there for this chat alone. Leave every \
change uncommitted: the developer looks at it first.";

/// What the turn came to.
struct Done {
    worked: Worked,
    /// The folder it worked in and whether it was told to write, when it began at all.
    told: Option<bool>,
}

/// Start the turn. `steps` has the message and is what shows of it.
pub(super) fn start(
    shared: &Arc<Shared>,
    host: &Arc<dyn Host>,
    chat: Chat,
    steps: Steps,
    talk: Arc<Talk>,
    text: String,
    cancel: Arc<AtomicBool>,
) {
    let (shared, host) = (shared.clone(), host.clone());
    std::thread::spawn(move || {
        let (began, steps) = (Instant::now(), Mutex::new(steps));
        let id = chat.id.clone();
        let turn = Turn {
            shared: &shared,
            host: &*host,
            steps: &steps,
            talk: &talk,
            cancel: &cancel,
        };
        // A panic must not leave a turn that never ends.
        let done = catch_unwind(AssertUnwindSafe(|| turn.run(chat, &text)));
        let failed = |why: String| Done {
            worked: Worked::failed(None, why),
            told: None,
        };
        let done = match done {
            Ok(Ok(done)) => done,
            Ok(Err(error)) => failed(format!("{error:#}")),
            Err(_) => failed("Argus's agent failed unexpectedly. Try again.".to_string()),
        };
        turn.end(&id, done, began);
    });
}

struct Turn<'a> {
    shared: &'a Arc<Shared>,
    host: &'a dyn Host,
    steps: &'a Mutex<Steps>,
    talk: &'a Talk,
    cancel: &'a Arc<AtomicBool>,
}

impl Turn<'_> {
    fn run(&self, chat: Chat, text: &str) -> Result<Done> {
        let project = repository(self.host, &chat.project_id, &chat.folder)?;
        let (chat, dir) = self.place(chat, &project)?;
        let room = self.shared.room_of(self.host, &chat.pick);
        let is_full = room > 0 && chat.size * 100 >= room * FULL;
        let thread = chat
            .thread
            .clone()
            .filter(|thread| !is_full && self.host.goes_on(thread, &chat.pick));
        if is_full && chat.thread.is_some() {
            self.note(SHORTER);
        }
        let prompt = match &thread {
            Some(_) => self.next(&chat, &dir, text),
            None => self.first(&chat, &project, &dir, text, room)?,
        };
        self.wanted()?;
        self.shared.runs.works_at(&chat.id, &dir)?;
        let worked = self.ask(&project, &dir, &chat, thread.clone(), prompt);
        if !worked.thread_lost || thread.is_none() {
            return Ok(Done {
                worked,
                told: Some(chat.writes),
            });
        }
        // Its conversation was over after all, and nothing was asked.
        let prompt = self.told(&chat, &project, &dir, text, room);
        let worked = self.ask(&project, &dir, &chat, None, prompt);
        Ok(Done {
            worked,
            told: Some(chat.writes),
        })
    }

    fn ask(&self, project: &ProjectInfo, dir: &Path, chat: &Chat, thread: Option<String>, prompt: String) -> Worked {
        let turn = OwnTurn {
            project,
            dir,
            write: chat.writes,
            ask: WorkAsk {
                pick: chat.pick.clone(),
                prompt,
                thread: thread.clone(),
                limit: LIMIT,
                cancel: self.cancel.clone(),
            },
        };
        whole(thread, |hear| self.host.work(&turn, hear), &mut |heard| {
            if let Some(words) = in_words(&heard).filter(|words| !words.trim().is_empty()) {
                self.shared.runs.set_last(&chat.id, &words);
            }
            lock(self.steps).hear(self.host, heard);
        })
    }

    /// An error once the turn was stopped, for what takes time before the agent begins.
    fn wanted(&self) -> Result<()> {
        if self.cancel.load(Ordering::SeqCst) {
            bail!(Refused::Stopped);
        }
        Ok(())
    }

    fn note(&self, text: &str) {
        lock(self.steps).note(self.host, text);
    }

    /// The folder of this turn. A worktree that is needed is made now and stored with the chat.
    fn place(&self, mut chat: Chat, project: &ProjectInfo) -> Result<(Chat, PathBuf)> {
        let data = self.host.data_dir();
        if let Some(dir) = chat.place(project, &data) {
            if chat.worktree.as_ref().is_some_and(|worktree| !is_same(worktree, &dir)) {
                // It only reads now, and reads where the work went to.
                self.store(&chat.id, |chat| chat.worktree = None)?;
                chat.worktree = None;
            }
            return Ok((chat, dir));
        }
        if chat.worktree.is_some() {
            self.note(GONE);
        }
        self.shared.runs.set_last(&chat.id, "Making the worktree");
        let made = checkout::add_worktree(project, &data, "chat", &chat.title, &chat.from)?;
        (chat.worktree, chat.branch) = (Some(made.path.clone()), made.branch.clone());
        if let Err(error) = self.store(&chat.id, |chat| {
            (chat.worktree, chat.branch) = (Some(made.path.clone()), made.branch.clone());
        }) {
            checkout::take_back(project, &made);
            return Err(error);
        }
        Ok((chat, made.path))
    }

    fn store(&self, id: &str, change: impl FnOnce(&mut Chat)) -> Result<()> {
        self.shared.change_chat(self.host, id, change).map(drop)
    }

    /// What the agent is told with the first message of a conversation, once the first index of the
    /// project is there.
    fn first(&self, chat: &Chat, project: &ProjectInfo, dir: &Path, text: &str, room: u64) -> Result<String> {
        let deadline = Instant::now() + INDEX_WAIT;
        while self.host.indexing(project, dir) && Instant::now() < deadline {
            self.shared.runs.set_last(&chat.id, "Reading the code");
            self.wanted()?;
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(self.told(chat, project, dir, text, room))
    }

    fn told(&self, chat: &Chat, project: &ProjectInfo, dir: &Path, text: &str, room: u64) -> String {
        let brief = self.host.brief(&BriefAsk {
            project,
            root: dir,
            text,
            contexts: &[],
            skip: &chat.id,
        });
        let most = match room {
            0 => TOLD_MAX,
            room => (room / 4 * PER_TOKEN).min(TOLD_MAX),
        };
        let before = self.talk.last_said(lock(self.steps).asked, most as usize);
        let mut parts: Vec<String> = brief.text.into_iter().collect();
        parts.push(rule(chat.writes).to_string());
        if !before.is_empty() {
            let said = before.iter().map(|(who, text)| format!("{who}: {text}"));
            let said = said.collect::<Vec<_>>().join("\n\n");
            parts.push(format!("What was said in this chat before, the last of it:\n\n{said}"));
            if chat.worktree.is_some() {
                parts.push(CHANGED.to_string());
            }
        }
        parts.push(format!("The developer's message:\n\n{text}"));
        self.with_skills(parts.join("\n\n"), dir, text, true)
    }

    /// What it is told with a later one.
    fn next(&self, chat: &Chat, dir: &Path, text: &str) -> String {
        let prompt = match chat.told == Some(chat.writes) {
            true => text.to_string(),
            false => format!("{}\n\nThe developer's message:\n\n{text}", rule(chat.writes)),
        };
        self.with_skills(prompt, dir, text, false)
    }

    fn with_skills(&self, text: String, dir: &Path, about: &str, first: bool) -> String {
        match self.host.skills(dir, about, first, true) {
            Some(skills) => prompt::with_skills(&text, &skills),
            None => text,
        }
    }

    /// Store what came of the turn, and show it as ended.
    fn end(&self, id: &str, done: Done, began: Instant) {
        let Done { worked, told } = done;
        let is_ok = worked.end == WorkEnd::Answered;
        let stopped = !is_ok && (worked.end == WorkEnd::Stopped || self.cancel.load(Ordering::SeqCst));
        let why = worked.why.filter(|_| !is_ok && !stopped);
        let why = why.map(|why| why.chars().take(ERROR_MAX).collect::<String>());
        eprintln!(
            "argus: chat {id}: turn of Argus's agent {} after {} s, {} requests",
            if stopped { "stopped" } else { "ended" },
            began.elapsed().as_secs(),
            worked.requests,
        );
        let tokens = Some(worked.tokens).filter(|tokens| *tokens != Tokens::default());
        lock(self.steps).end(self.host, is_ok, tokens, why.as_deref());
        let size = worked.thread.as_deref().and_then(|thread| self.host.size_of(thread));
        let stored = self.store(id, |chat| {
            chat.working = false;
            chat.updated_at = self.host.now();
            chat.tokens.add(worked.tokens);
            chat.error = why.clone().unwrap_or_default();
            if let Some(told) = told {
                // One that was lost is forgotten, and what it was told with it.
                (chat.thread, chat.told) = (worked.thread, (worked.requests > 0).then_some(told));
                chat.size = size.unwrap_or_default();
            }
            if let Some(answer) = &worked.answer {
                chat.last = one_line(answer, LAST_MAX);
            }
        });
        if stored.is_err() {
            eprintln!("argus: chat {id}: what came of its turn could not be stored");
        }
        self.shared.runs.end(id, stopped, why);
    }
}

fn rule(writes: bool) -> &'static str {
    match writes {
        true => WRITES,
        false => READS,
    }
}
