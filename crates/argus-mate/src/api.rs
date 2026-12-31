//! The calls of the app about the agent, and what it is shown. A `GET` reads memory only.

use crate::host::{Host, Level, Standing};
use crate::mate::{Life, Mate};
use crate::records::{self, Rights, Turn};
use crate::time::rfc3339;
use crate::words;
use anyhow::{anyhow, bail, Result};
use argus_projects::Call;
use argus_providers::Use;
use serde_json::{json, Map, Value};
use std::sync::Arc;

const TURNS_SHOWN: usize = 50;
/// The most runs a user can allow.
const HOUR_MAX: u64 = 100;
const DAY_MAX: u64 = 1_000;
/// So much of a post is shown in the list of those that wait.
const TEXT_SHOWN: usize = 300;

/// What [`Mate::handle`] answers.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    Json(Value),
    /// The call is done: the answer is that of `GET team/workspaces/<id>`.
    Workspace(String),
}

impl Mate {
    /// Whether `path` (what follows `/argus/api/`) is a call of the agent. To be asked before
    /// the team's own calls, which are below the same path.
    pub fn handles(path: &str) -> bool {
        matches!(
            parts(path)[..],
            ["team", "agents", "stop"] | ["team", "workspaces", _, "agent", ..]
        )
    }

    /// Answer one call of the local API. An error is the caller's, in words for the user.
    pub fn handle(&self, host: &Arc<dyn Host>, call: &Call) -> Result<Answer> {
        call.only_local()?;
        let host = host.as_ref();
        let done = |workspace: &str| Ok(Answer::Workspace(workspace.to_string()));
        match (call.method, &parts(call.path)[..]) {
            ("POST", ["team", "agents", "stop"]) => {
                self.inner.stop(host, None);
                Ok(Answer::Json(json!({"ok": true})))
            }
            ("GET", ["team", "workspaces", id, "agent", "turns"]) => self.turns(id).map(Answer::Json),
            ("GET", ["team", "workspaces", id, "agent", "turns", turn]) => self.one_turn(id, turn).map(Answer::Json),
            ("POST", ["team", "workspaces", id, "agent"]) => {
                self.choose(host, id, call.body)?;
                self.poke();
                done(id)
            }
            ("POST", ["team", "workspaces", id, "agent", "stop"]) => {
                self.with(id, |_| Ok(()))?;
                self.inner.stop(host, Some(id));
                done(id)
            }
            ("POST", ["team", "workspaces", id, "agent", "go"]) => {
                self.go(host, id, call.body)?;
                self.poke();
                done(id)
            }
            _ => bail!("unknown call"),
        }
    }

    /// Do something with a workspace this computer takes part in.
    fn with<T>(&self, workspace: &str, act: impl FnOnce(&mut Life) -> Result<T>) -> Result<T> {
        let mut known = self.inner.known();
        let life = known.lives.get_mut(workspace).filter(|life| life.here);
        let life = life.ok_or_else(|| anyhow!("This workspace is not on this computer."))?;
        if !life.space.takes_part {
            bail!("A viewer cannot do this.");
        }
        act(life)
    }

    /// The user's choice for a workspace. What is not named stays.
    fn choose(&self, host: &dyn Host, workspace: &str, body: &Value) -> Result<()> {
        let now = host.now();
        // A workspace that was joined a moment ago is not known yet.
        let is_known = self.inner.known().lives.contains_key(workspace);
        if !is_known {
            self.inner.know(host);
        }
        let newest = host.spaces().into_iter().find(|space| space.id == workspace);
        let newest = newest.map_or(0, |space| space.last_seq);
        let view = host.view(workspace);
        let mut unsaid = Vec::new();
        let picks = body.get("use").is_some();
        let stops = self.with(workspace, |life| {
            let rights = changed(&life.rights, body)?;
            if let Some(view) = view {
                life.view = view;
            }
            let was_on = life.rights.level != Level::Off;
            let before = std::mem::replace(&mut life.rights, rights).level;
            let level = life.rights.level;
            if level != Level::Off && !was_on {
                // It begins at the newest post: nothing that was written before starts it.
                life.rights.on_at = now;
                life.rights.since = newest.max(life.space.last_seq).max(life.talk.read);
                life.talk.read = life.rights.since;
                life.talk.rounds = false;
                life.talk.asked.clear();
                life.talk.waiting.clear();
            }
            if level == Level::Off {
                life.talk.waiting.clear();
                life.talk.asked.clear();
                life.talk.rounds = false;
                // An answer that is not in the chat yet does not come days later.
                for turn in life.turns.iter_mut().filter(|turn| turn.pending.is_some()) {
                    turn.pending = None;
                    turn.why = Some(words::STOPPED.to_string());
                    unsaid.push(turn.id.clone());
                }
            } else if level < Level::Changes && before >= Level::Changes {
                life.talk.waiting.retain(|waiting| waiting.work.is_none());
            }
            Ok(level == Level::Off)
        })?;
        if stops {
            self.inner.stop(host, Some(workspace));
        }
        if picks {
            self.inner.picked(workspace);
        }
        self.inner.save_rights(host, workspace, picks)?;
        match unsaid.is_empty() {
            true => Ok(()),
            false => self.inner.save(host, workspace, &unsaid),
        }
    }

    /// The user's word for a post that waits: answer it now, or let it go.
    fn go(&self, host: &dyn Host, workspace: &str, body: &Value) -> Result<()> {
        let (post, drop) = match (body["post"].as_str(), body["drop"].as_str()) {
            (Some(post), None) => (post, false),
            (None, Some(post)) => (post, true),
            _ => bail!("Say which post it is."),
        };
        self.with(workspace, |life| {
            let waiting = &mut life.talk.waiting;
            let at = waiting.iter().position(|waiting| waiting.post == post);
            let at = at.ok_or_else(|| anyhow!("This post does not wait any more."))?;
            match drop {
                true => {
                    waiting.remove(at);
                }
                false => {
                    waiting[at].go = true;
                    waiting[at].later = 0;
                }
            }
            Ok(())
        })?;
        self.inner.save(host, workspace, &[])
    }

    /// `GET …/agent/turns`: the newest first.
    fn turns(&self, workspace: &str) -> Result<Value> {
        let known = self.inner.known();
        let life = known.lives.get(workspace);
        let life = life.ok_or_else(|| anyhow!("This workspace is not on this computer."))?;
        let turns: Vec<Value> = life
            .turns
            .iter()
            .rev()
            .take(TURNS_SHOWN)
            .map(|turn| turn_json(turn, known.now()))
            .collect();
        Ok(json!({"turns": turns}))
    }

    /// `GET …/agent/turns/<id>`: with what it did, as long as that is in memory.
    fn one_turn(&self, workspace: &str, id: &str) -> Result<Value> {
        let known = self.inner.known();
        let life = known.lives.get(workspace);
        let turn = life.and_then(|life| life.turns.iter().find(|turn| turn.id == id));
        let turn = turn.ok_or_else(|| anyhow!("This run is no longer there."))?;
        let items = known.items.iter().find(|(known, _)| known == id);
        Ok(json!({
            "turn": turn_json(turn, known.now()),
            "items": items.map_or(&[][..], |(_, items)| &items[..]),
        }))
    }

    /// The key `agent` of `GET team/workspaces/<id>`. From memory only.
    pub fn agent_json(&self, host: &dyn Host, workspace: &str) -> Value {
        let now = host.now();
        let offset = host.offset(now);
        let known = self.inner.known();
        let none = Life::default();
        let life = known.lives.get(workspace).unwrap_or(&none);
        let out = known.look(life, now, offset);
        let (program, label) = life.program();
        let rights = &life.rights;
        let waiting: Vec<Value> = life
            .talk
            .waiting
            .iter()
            .zip(&out.reasons)
            .map(|(waiting, (code, why))| {
                json!({
                    "post": waiting.post,
                    "at": rfc3339(waiting.at),
                    "name": waiting.name,
                    "agent": waiting.by_agent,
                    "text": waiting.text.chars().take(TEXT_SHOWN).collect::<String>(),
                    "branch": waiting.branch,
                    "code": code.id(),
                    "why": why,
                })
            })
            .collect();
        let turn = life.shown().map(|turn| {
            json!({
                "id": turn.id,
                "kind": turn.kind.id(),
                "branch": turn.branch,
                "repos": turn.repos,
                "there": turn.there,
                "started_at": rfc3339(turn.at),
                "asked_by": turn.asked_by,
            })
        });
        json!({
            "chosen": rights.chosen,
            "level": rights.level.id(),
            "program": program,
            "label": label,
            "use": rights.pick,
            "draft": rights.draft,
            "per_hour": rights.per_hour,
            "per_day": rights.per_day,
            "state": out.standing.id(),
            "why": out.why,
            "until": out.until.map(rfc3339),
            "hour": out.hour,
            "today": out.today,
            "turn": turn,
            "waiting": waiting,
        })
    }

    /// The key `agent` of a workspace in `GET team`. From memory only.
    pub fn agent_short_json(&self, host: &dyn Host, workspace: &str) -> Value {
        let now = host.now();
        let known = self.inner.known();
        let Some(life) = known.lives.get(workspace) else {
            return json!({"chosen": false, "level": "off", "state": Standing::Off.id()});
        };
        json!({
            "chosen": life.rights.chosen,
            "level": life.rights.level.id(),
            "state": known.look(life, now, 0).standing.id(),
        })
    }
}

fn parts(path: &str) -> Vec<&str> {
    path.trim_end_matches('/').split('/').collect()
}

fn turn_json(turn: &Turn, now: i64) -> Value {
    let mut out = Map::new();
    out.insert("id".into(), json!(turn.id));
    out.insert("kind".into(), json!(turn.kind.id()));
    out.insert("at".into(), json!(rfc3339(turn.at)));
    out.insert("seconds".into(), json!((turn.ended.unwrap_or(now) - turn.at).max(0)));
    out.insert("asked_by".into(), json!(turn.asked_by));
    out.insert("branch".into(), json!(turn.branch));
    out.insert("there".into(), json!(turn.there));
    out.insert("state".into(), json!(turn.state.id()));
    out.insert("tokens".into(), json!(turn.tokens));
    out.insert("files".into(), json!(turn.files));
    out.insert("post".into(), json!(turn.post));
    out.insert("why".into(), json!(turn.why));
    Value::Object(out)
}

/// The user's choice with what `body` says. What it does not know is refused: a choice about
/// what runs on this computer is never guessed.
fn changed(rights: &Rights, body: &Value) -> Result<Rights> {
    let body = body.as_object().ok_or_else(|| anyhow!("Say what to change."))?;
    let mut rights = rights.clone();
    let number = |value: &Value, most: u64, of: &str| {
        let number = value.as_u64().filter(|number| (1..=most).contains(number));
        number
            .map(|number| number as u32)
            .ok_or_else(|| anyhow!("The runs of {of} are a number from 1 to {most}."))
    };
    for (key, value) in body {
        match key.as_str() {
            "level" => {
                let level = value.as_str().and_then(Level::parse);
                rights.level = level.ok_or_else(|| anyhow!("A level is off, answers, changes or pulls."))?;
                rights.chosen = true;
            }
            "use" => {
                let pick = Use::read(value)?;
                if pick.as_ref().is_some_and(|pick| !pick.provider.is_cli()) {
                    bail!("Agents of a workspace run with Codex or Claude Code.");
                }
                rights.pick = pick;
            }
            "per_hour" => rights.per_hour = number(value, HOUR_MAX, "an hour")?,
            "per_day" => rights.per_day = number(value, DAY_MAX, "a day")?,
            "draft" => rights.draft = value.as_bool().ok_or_else(|| anyhow!("A draft is true or false."))?,
            _ => bail!("Unknown setting: {key}"),
        }
    }
    Ok(rights)
}

impl crate::mate::Inner {
    /// The user chose a program in this workspace: it holds from now on wherever nothing was
    /// chosen yet.
    fn picked(&self, workspace: &str) {
        let mut known = self.known();
        let Some(life) = known.lives.get(workspace) else { return };
        let pick = life.rights.pick.clone();
        for life in known.lives.values_mut().filter(|life| !life.rights.chosen) {
            life.rights.pick.clone_from(&pick);
        }
        known.last = Some(pick);
    }

    /// `picks`: the program is part of the choice.
    fn save_rights(&self, host: &dyn Host, workspace: &str, picks: bool) -> Result<()> {
        let _one = self.write();
        let now = host.now();
        let records = {
            let known = self.known();
            let Some(life) = known.lives.get(workspace) else {
                return Ok(());
            };
            let mut records = vec![
                records::of_rights(&life.owner, &life.rights, now)?,
                records::of_talk(&life.owner, &life.talk, now)?,
            ];
            if let Some(last) = known.last.as_ref().filter(|_| picks) {
                records.push(records::of_last(last, now)?);
            }
            records
        };
        host.store().put_records(&records)
    }
}
