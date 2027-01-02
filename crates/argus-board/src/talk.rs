//! The conversation of an issue, whoever answers in it: what the developer
//! asked, which model ran, what it said and did.
//!
//! The app polls it every second while a model works, so it is answered from
//! memory. A row goes to the database when it is done (`steps`); one that was
//! still open when the daemon went away is lost, and its run shows as failed.

use crate::model::Mode;
use crate::rows::{new_id, Rows};
use crate::{lock, prompt, Host, TeamBlock};
use anyhow::Result;
use argus_providers::{ProviderId, Tokens, Use};
use serde::{Deserialize, Serialize};
use serde_json::Value;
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
pub enum Kind {
    User,
    Assistant,
    Reasoning,
    Tool,
    Error,
    /// The run that answers the message before it; its text is the mode.
    Run,
    /// A word of Argus to the developer about the run before it.
    Note,
    /// What the team's workspace gave the turn it stands in, behind the message
    /// of the user: its text is plain lines for the reader. A version from before
    /// 0.8.0 cannot read such a row and leaves it out (`Rows::items`).
    Team,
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

/// What a row of the team has beyond its text. None of it is written in any other row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FromTeam {
    /// How many posts and facts the text has.
    pub count: usize,
    /// What the model was told, to the letter: every later question to a model
    /// that keeps nothing quotes it from here. Stored, not shown ([`shown`]).
    pub sent: String,
    /// Where the news of the team ended with it ([`TeamBlock::seq`]).
    pub team_seq: i64,
}

/// One row, in the shape of a review's (`argus-agent`, `Item`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    /// Counted from 1.
    pub seq: i64,
    /// Unix milliseconds.
    pub at: i64,
    pub kind: Kind,
    pub text: String,
    /// Of a run only.
    #[serde(flatten)]
    pub(crate) ran: Option<Ran>,
    /// Of a row of the team only.
    #[serde(flatten)]
    pub(crate) team: Option<FromTeam>,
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
            team: None,
            tool: None,
            args: None,
            output: None,
            ms: 0,
            tokens: None,
            ok: true,
            running: false,
        }
    }

    /// The row of what the team's workspace gave a turn.
    pub(crate) fn team(block: &TeamBlock) -> Item {
        Item {
            team: Some(FromTeam {
                count: block.count,
                sent: block.sent.clone(),
                team_seq: block.seq,
            }),
            ..Item::new(Kind::Team, &*block.text)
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

/// A row as the API shows it: all of it, but the text a row of the team keeps for the
/// models.
pub(crate) fn shown(item: &Item) -> Value {
    let mut shown = serde_json::to_value(item).unwrap_or_default();
    if let (Some(_), Some(row)) = (&item.team, shown.as_object_mut()) {
        row.shift_remove("sent");
    }
    shown
}

/// `text` with at most about `max` characters: its beginning says what it is about, its end what
/// came of it.
fn shorter(text: &str, max: usize) -> String {
    let length = text.chars().count();
    if length <= max {
        return text.to_string();
    }
    let half = max / 2;
    let start: String = text.chars().take(half).collect();
    let end: String = text.chars().skip(length - half).collect();
    format!("{start}\n[…]\n{end}")
}

/// A message, as another model is told of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Said {
    /// Empty for what the team's workspace gave a turn: `text` is then all of it,
    /// as the model of that turn read it.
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

/// The conversation of one issue, or of one chat.
#[derive(Default)]
pub(crate) struct Talk {
    state: Mutex<State>,
    /// Names this copy of it: another one counts its changes anew.
    epoch: String,
}

/// What changed in a conversation since a caller saw it last.
pub(crate) struct News {
    pub items: Vec<Item>,
    /// The count to ask from next time, and the copy it is of.
    pub clock: u64,
    pub epoch: String,
    /// These are all rows.
    pub all: bool,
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
            epoch: new_id("talk"),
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

    /// The rows that were added or changed after the count `seen`, as they are now, and the
    /// count of now. 0 is the count before the first row.
    pub(crate) fn news(&self, seen: u64) -> (Vec<Item>, u64) {
        let state = lock(&self.state);
        let news = state.rows.iter().filter(|r| r.updated > seen);
        (news.map(|r| r.item.clone()).collect(), state.clock)
    }

    /// The same for a caller that saw the count `after` of the copy `epoch`: all rows when that was
    /// another copy, or none.
    pub(crate) fn since(&self, epoch: &str, after: Option<u64>) -> News {
        let seen = after.filter(|_| epoch == self.epoch);
        let state = lock(&self.state);
        let news = state.rows.iter().filter(|r| seen.is_none_or(|seen| r.updated > seen));
        News {
            items: news.map(|r| r.item.clone()).collect(),
            clock: state.clock,
            epoch: self.epoch.clone(),
            all: seen.is_none(),
        }
    }

    /// The last of what the developer and the agent said before the row `seq`, by who said it: as
    /// many messages as have room in `max` characters. A long one is there with its beginning and
    /// its end.
    pub(crate) fn last_said(&self, seq: i64, max: usize) -> Vec<(&'static str, String)> {
        let state = lock(&self.state);
        let (mut said, mut left) = (Vec::new(), max);
        for item in state.rows.iter().rev().map(|r| &r.item).filter(|i| i.seq < seq) {
            let who = match item.kind {
                Kind::User => "Developer",
                Kind::Assistant => "You",
                _ => continue,
            };
            let text = shorter(item.text.trim(), max / 3);
            let length = text.chars().count();
            if length > left {
                break;
            }
            left -= length;
            said.push((who, text));
        }
        said.reverse();
        said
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
        picks.any(|pick| pick.by() == provider && pick.is_named())
    }

    /// [`TeamBlock::seq`] of the last block of the team that a model read here: the
    /// newest one whose turn was answered. One nobody answered does not count, as
    /// the message it came with does not ([`Talk::said`]).
    pub(crate) fn team_told(&self) -> Option<i64> {
        let state = lock(&self.state);
        let (mut told, mut open) = (None, None);
        for item in state.rows.iter().map(|r| &r.item) {
            match item.kind {
                Kind::User => open = None,
                Kind::Team => open = item.team.as_ref().map(|team| team.team_seq),
                Kind::Assistant => told = open.take().or(told),
                _ => {}
            }
        }
        told
    }

    /// What was said after the row `seen`, without the runs of `own`, which
    /// has those in its thread. A message nobody answered is left out: the
    /// developer asks again. What the team's workspace gave a turn stands behind
    /// its message, in the words the model of that turn read.
    pub(crate) fn said(&self, seen: i64, own: Option<ProviderId>) -> Vec<Said> {
        let state = lock(&self.state);
        let mut said = Vec::new();
        let (mut asked, mut team, mut who) = (None, None, None);
        for item in state.rows.iter().map(|r| &r.item).filter(|i| i.seq > seen) {
            match (item.kind, &item.ran) {
                (Kind::User, _) => (asked, team) = (Some(&item.text), None),
                (Kind::Team, _) => team = item.team.as_ref(),
                (Kind::Run, Some(ran)) => {
                    // Over an API only the work goes on in one conversation.
                    let is_kept = ran.pick.by().is_cli() || item.text == Mode::Work.name();
                    who = Some(ran).filter(|ran| !is_kept || Some(ran.pick.by()) != own);
                }
                (Kind::Assistant, _) => {
                    let Some(ran) = who else { continue };
                    said.extend(asked.take().map(|text| Said {
                        who: "Developer".to_string(),
                        text: text.clone(),
                    }));
                    said.extend(team.take().map(|team| Said {
                        who: String::new(),
                        text: prompt::team(&team.sent),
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
    fn each_change_of_a_row_is_news_once() {
        let talk = Talk::default();
        assert_eq!(talk.news(0), (Vec::new(), 0));
        let first = talk.add(Item::new(Kind::Tool, "a"));
        talk.add(Item::new(Kind::Tool, "b"));
        let numbers = |seen| {
            let (news, now) = talk.news(seen);
            (news.iter().map(|i| i.seq).collect::<Vec<_>>(), now)
        };
        let (news, seen) = numbers(0);
        assert_eq!(news, [1, 2]);
        assert_eq!(numbers(seen), (vec![], seen));
        talk.change(first, |item| item.ok = false);
        let (news, seen) = numbers(seen);
        assert_eq!(news, [1]);
        assert_eq!(numbers(seen).0, [] as [i64; 0]);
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

    fn block(sent: &str, seq: i64) -> TeamBlock {
        TeamBlock {
            sent: sent.into(),
            text: "Bat: the price rule moved".into(),
            count: 1,
            seq,
        }
    }

    /// A turn with what the team gave it; `answer`: what the model said, if it did.
    fn turn_with_team(talk: &Talk, provider: ProviderId, asked: &str, sent: &str, seq: i64, answer: Option<&str>) {
        talk.add(Item::new(Kind::User, asked));
        talk.add(Item::team(&block(sent, seq)));
        talk.add(Item::run(Mode::Discuss, ran(provider)));
        if let Some(answer) = answer {
            talk.add(Item::new(Kind::Assistant, answer));
        }
    }

    #[test]
    fn what_the_team_gave_a_turn_is_quoted_with_the_turn() {
        let talk = Talk::default();
        assert_eq!(talk.team_told(), None);
        turn_with_team(&talk, ProviderId::Codex, "Why?", "<one>", 5, Some("Because."));
        exchange(&talk, ProviderId::Claude, "Sure?", &["Yes."]);
        let texts = |seen, own| -> Vec<String> {
            let said = talk.said(seen, own);
            said.iter().map(|s| format!("{}|{}", s.who, s.text)).collect()
        };
        let whole = [
            "Developer|Why?",
            "|From the team workspace of this project:\n\n<one>",
            "Codex (its model)|Because.",
            "Developer|Sure?",
            "Claude (its model)|Yes.",
        ];
        assert_eq!(
            texts(0, None),
            whole,
            "a model that keeps nothing reads it where it stood"
        );
        assert_eq!(
            texts(0, Some(ProviderId::Claude)),
            whole[..3],
            "another one is told of it"
        );
        assert_eq!(texts(0, Some(ProviderId::Codex)), whole[3..], "its own thread has it");
        assert_eq!(talk.team_told(), Some(5));

        // A turn nobody answered: the team's part of it was told to nobody.
        turn_with_team(&talk, ProviderId::Codex, "And?", "<two>", 9, None);
        assert_eq!(talk.team_told(), Some(5));
        assert_eq!(texts(0, None), whole);
        turn_with_team(&talk, ProviderId::Codex, "And?", "<two again>", 9, Some("Then this."));
        assert_eq!(talk.team_told(), Some(9));
        let all = texts(0, None);
        assert_eq!(all.len(), 8);
        assert!(all[6].ends_with("<two again>") && !all.iter().any(|said| said.ends_with("<two>")));
        // A turn without anything from the team leaves the last one standing.
        exchange(&talk, ProviderId::Codex, "More?", &["No."]);
        assert_eq!(talk.team_told(), Some(9));
    }

    #[test]
    fn a_row_of_the_team_is_written_as_the_contract_says() {
        let row = Item::team(&block("<fenced>", 7));
        let stored = serde_json::to_value(&row).unwrap();
        let keys: Vec<&String> = stored.as_object().unwrap().keys().collect();
        let usual = [
            "seq", "at", "kind", "text", "tool", "args", "output", "ms", "tokens", "ok", "running",
        ];
        assert_eq!(
            keys,
            [
                "seq", "at", "kind", "text", "count", "sent", "team_seq", "tool", "args", "output", "ms", "tokens",
                "ok", "running"
            ]
        );
        assert_eq!(
            (&stored["kind"], &stored["text"], &stored["count"]),
            (&"team".into(), &"Bat: the price rule moved".into(), &1.into())
        );
        assert_eq!((&stored["sent"], &stored["team_seq"]), (&"<fenced>".into(), &7.into()));
        assert_eq!(
            serde_json::from_value::<Item>(stored.clone()).unwrap(),
            row,
            "read back as it was"
        );
        // The API shows it without what the model was told.
        let served = shown(&row);
        let keys: Vec<&String> = served.as_object().unwrap().keys().collect();
        assert_eq!(
            keys,
            [
                "seq", "at", "kind", "text", "count", "team_seq", "tool", "args", "output", "ms", "tokens", "ok",
                "running"
            ]
        );
        // Every other row is written and shown as before there were such rows.
        for other in [
            Item::new(Kind::User, "Hi"),
            Item::new(Kind::Note, "x"),
            Item::new(Kind::Tool, ""),
        ] {
            let stored = serde_json::to_value(&other).unwrap();
            let keys: Vec<&String> = stored.as_object().unwrap().keys().collect();
            assert_eq!(keys, usual);
            assert_eq!(shown(&other), stored);
            assert_eq!(serde_json::from_value::<Item>(stored).unwrap().team, None);
        }
        let run = Item::run(Mode::Plan, ran(ProviderId::Codex));
        assert_eq!(shown(&run), serde_json::to_value(&run).unwrap());
        assert_eq!(serde_json::from_value::<Item>(shown(&run)).unwrap(), run);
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
