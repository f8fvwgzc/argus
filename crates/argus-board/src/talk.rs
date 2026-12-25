//! The conversation of an issue, whoever answers in it: what the developer
//! asked, which model ran, what it said and did.
//!
//! The app polls it every second while a model works, so it is answered from
//! memory. A row goes to the database when it is done (`steps`); one that was
//! still open when the daemon went away is lost, and its run shows as failed.

use crate::model::Mode;
use crate::rows::Rows;
use crate::{lock, Host};
use anyhow::Result;
use argus_providers::{ProviderId, Tokens, Use};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

/// Conversations kept in memory. One that is written to stays in any case.
const KEPT: usize = 16;
/// Numbers left free after a run the daemon did not see end: a caller may have
/// seen rows with them that were never stored, and asks for what comes after.
const LOST: i64 = 1_000;
/// The error of such a run.
const CUT_OFF: &str = "Argus ended during this run. Start it again to go on.";
/// How a note begins that passes on what Codex says beside its steps.
pub(crate) const CODEX_SAYS: &str = "Codex says: ";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Kind {
    User,
    Assistant,
    Reasoning,
    Tool,
    Error,
    /// The run that answers the message before it; its text is the mode.
    Run,
    /// A word of Argus to the developer about the run before it.
    Note,
}

/// Which model does a run, and why that one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Ran {
    #[serde(rename = "use")]
    pub pick: Use,
    /// `GPT-6-Luna · high`.
    pub label: String,
    /// The provider's name on the screen.
    pub provider: String,
    pub why: String,
}

/// One row, in the shape of a review's (`argus-agent`, `Item`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Item {
    /// Counted from 1.
    pub seq: i64,
    /// Unix milliseconds.
    pub at: i64,
    pub kind: Kind,
    pub text: String,
    /// Of a run only.
    #[serde(flatten)]
    pub ran: Option<Ran>,
    pub tool: Option<String>,
    pub args: Option<String>,
    pub output: Option<String>,
    pub ms: i64,
    pub tokens: Option<Tokens>,
    pub ok: bool,
    pub running: bool,
}

impl Item {
    pub(crate) fn new(kind: Kind, text: impl Into<String>) -> Item {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        Item {
            seq: 0,
            at: now.map_or(0, |d| d.as_millis() as i64),
            kind,
            text: text.into(),
            ran: None,
            tool: None,
            args: None,
            output: None,
            ms: 0,
            tokens: None,
            ok: true,
            running: false,
        }
    }

    /// The row of a run that begins.
    pub(crate) fn run(mode: Mode, ran: Ran) -> Item {
        Item {
            ran: Some(ran),
            running: true,
            ..Item::new(Kind::Run, mode.name())
        }
    }
}

/// A message, as another model is told of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Said {
    pub who: String,
    pub text: String,
}

struct Row {
    item: Item,
    /// Counts of [`State::clock`]: an item that changed after the last one a
    /// caller saw was made is sent to it again.
    created: u64,
    updated: u64,
}

#[derive(Default)]
struct State {
    rows: Vec<Row>,
    clock: u64,
    /// The last number given.
    last: i64,
}

/// The conversation of one issue.
#[derive(Default)]
pub(crate) struct Talk {
    state: Mutex<State>,
}

impl Talk {
    fn load(host: &dyn Host, issue: &str) -> Result<Talk> {
        let stored = Rows(host.store());
        let mut items = stored.items(issue)?;
        let last = items.last().map_or(0, |item| item.seq);
        if items.iter().any(|item| item.running) {
            // Behind the gap, so that every later load counts on from there, and
            // stored before the run is changed, which is what asks for it.
            let error = Item {
                seq: last + LOST,
                ok: false,
                ..Item::new(Kind::Error, CUT_OFF)
            };
            stored.put_item(issue, &error, host.now())?;
            for item in items.iter_mut().filter(|item| item.running) {
                item.running = false;
                item.ok = false;
                stored.put_item(issue, item, host.now())?;
            }
            items.push(error);
        }
        let last = items.last().map_or(0, |item| item.seq);
        let rows = items.into_iter().map(|item| Row {
            created: 0,
            // A caller of the last daemon may still hold it as running.
            updated: u64::from(!item.ok),
            item,
        });
        let state = State {
            rows: rows.collect(),
            clock: 1,
            last,
        };
        Ok(Talk {
            state: Mutex::new(state),
        })
    }

    /// Add a row; returns its number.
    pub(crate) fn add(&self, mut item: Item) -> i64 {
        let mut state = lock(&self.state);
        state.clock += 1;
        state.last += 1;
        item.seq = state.last;
        let row = Row {
            item,
            created: state.clock,
            updated: state.clock,
        };
        state.rows.push(row);
        state.last
    }

    /// Change the row `seq`; returns it as it is then.
    pub(crate) fn change(&self, seq: i64, change: impl FnOnce(&mut Item)) -> Option<Item> {
        let mut state = lock(&self.state);
        state.clock += 1;
        let clock = state.clock;
        let row = state.rows.iter_mut().rev().find(|r| r.item.seq == seq)?;
        change(&mut row.item);
        row.updated = clock;
        Some(row.item.clone())
    }

    /// The rows after `after` (all without it), and those before it that
    /// changed since: a step that finished, a text that grew.
    pub(crate) fn rows(&self, after: Option<i64>) -> Vec<Item> {
        let state = lock(&self.state);
        let after = after.unwrap_or(0);
        let seen = state.rows.iter().rev().find(|r| r.item.seq <= after);
        let seen = seen.map_or(0, |r| r.created);
        let wanted = |r: &&Row| r.item.seq > after || r.updated > seen;
        state.rows.iter().filter(wanted).map(|r| r.item.clone()).collect()
    }

    /// Whether the note `text` was made and holds: one of Argus's own until another one
    /// takes its place, and what Codex says for good.
    pub(crate) fn noted(&self, text: &str) -> bool {
        let state = lock(&self.state);
        let notes = state.rows.iter().rev().filter(|r| r.item.kind == Kind::Note);
        let mut notes = notes.map(|r| r.item.text.as_str());
        if text.starts_with(CODEX_SAYS) {
            return notes.any(|note| note == text);
        }
        notes.find(|note| !note.starts_with(CODEX_SAYS)) == Some(text)
    }

    /// Whether a model or a level was chosen for a run of `provider` here.
    pub(crate) fn chose(&self, provider: ProviderId) -> bool {
        let state = lock(&self.state);
        let mut picks = state.rows.iter().filter_map(|r| Some(&r.item.ran.as_ref()?.pick));
        picks.any(|pick| pick.provider == provider && pick.is_named())
    }

    /// What was said after the row `seen`, without the runs of `own`, which
    /// has those in its thread. A message nobody answered is left out: the
    /// developer asks again.
    pub(crate) fn said(&self, seen: i64, own: Option<ProviderId>) -> Vec<Said> {
        let state = lock(&self.state);
        let mut said = Vec::new();
        let (mut asked, mut who) = (None, None);
        for item in state.rows.iter().map(|r| &r.item).filter(|i| i.seq > seen) {
            match (item.kind, &item.ran) {
                (Kind::User, _) => asked = Some(&item.text),
                (Kind::Run, Some(ran)) => who = Some(ran).filter(|ran| Some(ran.pick.provider) != own),
                (Kind::Assistant, _) => {
                    let Some(ran) = who else { continue };
                    said.extend(asked.take().map(|text| Said {
                        who: "Developer".to_string(),
                        text: text.clone(),
                    }));
                    said.push(Said {
                        who: format!("{} ({})", ran.provider, ran.label),
                        text: item.text.clone(),
                    });
                }
                _ => {}
            }
        }
        said
    }
}

/// The conversations in memory, by issue id.
#[derive(Default)]
pub(crate) struct Talks(Mutex<HashMap<String, Arc<Talk>>>);

impl Talks {
    pub(crate) fn of(&self, host: &dyn Host, issue: &str) -> Result<Arc<Talk>> {
        let mut talks = lock(&self.0);
        if let Some(talk) = talks.get(issue) {
            return Ok(talk.clone());
        }
        if talks.len() >= KEPT {
            talks.retain(|_, talk| Arc::strong_count(talk) > 1);
        }
        let talk = Arc::new(Talk::load(host, issue)?);
        talks.insert(issue.to_string(), talk.clone());
        Ok(talk)
    }

    /// Forget an issue that was deleted.
    pub(crate) fn forget(&self, issue: &str) {
        lock(&self.0).remove(issue);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ran(provider: ProviderId) -> Ran {
        Ran {
            pick: Use {
                provider,
                model: String::new(),
                effort: String::new(),
            },
            label: "its model".into(),
            provider: provider.name().into(),
            why: "The default".into(),
        }
    }

    fn exchange(talk: &Talk, provider: ProviderId, asked: &str, answers: &[&str]) -> i64 {
        let seq = talk.add(Item::new(Kind::User, asked));
        talk.add(Item::run(Mode::Discuss, ran(provider)));
        let mut tool = Item::new(Kind::Tool, "");
        tool.output = Some("not for others".into());
        talk.add(tool);
        for answer in answers {
            talk.add(Item::new(Kind::Assistant, *answer));
        }
        seq
    }

    #[test]
    fn a_row_that_changed_is_sent_again() {
        let talk = Talk::default();
        let first = talk.add(Item::new(Kind::Tool, "a"));
        let second = talk.add(Item::new(Kind::Tool, "b"));
        let numbers = |after| talk.rows(after).iter().map(|i| i.seq).collect::<Vec<_>>();
        assert_eq!((first, second), (1, 2));
        assert_eq!(numbers(None), [1, 2]);
        assert!(numbers(Some(2)).is_empty());
        talk.change(first, |item| item.ok = false);
        assert_eq!(numbers(Some(2)), [1]);
        talk.add(Item::new(Kind::Tool, "c"));
        assert_eq!(numbers(Some(2)), [1, 3]);
        assert!(numbers(Some(3)).is_empty());
        assert_eq!(talk.change(9, |_| {}), None);
    }

    #[test]
    fn a_provider_is_told_what_others_said_since() {
        let talk = Talk::default();
        exchange(&talk, ProviderId::Codex, "Why?", &["Because."]);
        let seen = exchange(&talk, ProviderId::Claude, "Sure?", &["Let me look.", "Yes."]);
        exchange(&talk, ProviderId::Codex, "Nobody answers", &[]);
        exchange(&talk, ProviderId::Codex, "And now?", &["Done."]);
        let texts = |seen, own| -> Vec<String> {
            let said = talk.said(seen, own);
            said.iter().map(|s| format!("{}: {}", s.who, s.text)).collect()
        };
        let since = ["Developer: And now?", "Codex (its model): Done."];
        assert_eq!(texts(seen, Some(ProviderId::Claude)), since);
        assert_eq!(
            texts(0, Some(ProviderId::Codex)),
            [
                "Developer: Sure?",
                "Claude (its model): Let me look.",
                "Claude (its model): Yes."
            ]
        );
        assert_eq!(texts(0, None).len(), 7, "one without a thread is told everything");
    }

    #[test]
    fn a_note_is_made_once() {
        let talk = Talk::default();
        let note = |text: &str| {
            let is_new = !talk.noted(text);
            is_new.then(|| talk.add(Item::new(Kind::Note, text)));
            is_new
        };
        let (long, other) = (
            "Codex says: AGENTS.md is too long.",
            "Codex says: Another model answers.",
        );
        assert!(note("Codex goes to A.") && note(long) && note(other));
        // Codex says it in each run.
        assert!(!note(long) && !note("Codex goes to A.") && !note(other));
        assert!(note("Codex goes to B.") && !note(long) && note("Codex goes to A."));
    }

    #[test]
    fn a_choice_is_found_in_the_runs() {
        let talk = Talk::default();
        exchange(&talk, ProviderId::Codex, "Why?", &["Because."]);
        assert!(!talk.chose(ProviderId::Codex));
        let mut chosen = ran(ProviderId::Codex);
        chosen.pick.effort = "max".into();
        talk.add(Item::run(Mode::Plan, chosen));
        assert!(talk.chose(ProviderId::Codex) && !talk.chose(ProviderId::Claude));
    }

    #[test]
    fn a_run_is_written_as_the_contract_says() {
        let item = serde_json::to_value(Item::run(Mode::Plan, ran(ProviderId::Codex))).unwrap();
        assert_eq!((&item["kind"], &item["text"]), (&"run".into(), &"plan".into()));
        assert_eq!(item["use"]["provider"], "codex");
        assert_eq!(
            (&item["provider"], &item["why"]),
            (&"Codex".into(), &"The default".into())
        );
        let back: Item = serde_json::from_value(item).unwrap();
        assert_eq!(back.ran, Some(ran(ProviderId::Codex)));
        let user = serde_json::to_value(Item::new(Kind::User, "Hi")).unwrap();
        assert!(user.get("use").is_none() && user.get("why").is_none());
        assert_eq!(serde_json::from_value::<Item>(user).unwrap().ran, None);
    }
}
