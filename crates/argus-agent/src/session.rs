//! One review while the daemon knows it: its state in memory, and its rows in
//! the database, written as things happen.
//!
//! The app polls a review every second, so it is answered from memory; no
//! lock on that state is held while the database or the network works.

use crate::claims::Tally;
use crate::process::Cancel;
use crate::review::{Item, ItemKind, Private, Review, RunState};
use crate::{Call, Host};
use anyhow::{Context, Result};
use argus_core::AppRecord;
use argus_providers::{ProviderId, Tokens};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// A review, by id; owner: its project.
pub(crate) const REVIEW: &str = "review";
/// A row of its chat; owner: the review.
pub(crate) const ITEM: &str = "review_item";
/// An item of the conversation with the provider; owner: the review.
pub(crate) const INPUT: &str = "review_input";

/// What a running review says after the daemon went away under it.
const INTERRUPTED: &str = "Argus stopped while the agent was working. Send a message to go on.";
const STOP_WAIT: Duration = Duration::from_secs(5);

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The JSON of a [`REVIEW`] row.
#[derive(Serialize, Deserialize)]
struct Stored {
    review: Review,
    private: Private,
}

struct Row {
    item: Item,
    /// Counts of [`State::clock`]: an item that changed after the last one a
    /// caller saw was made is sent to it again.
    created: u64,
    updated: u64,
}

pub(crate) struct State {
    pub review: Review,
    pub private: Private,
    /// Messages the user sent while the agent worked.
    pub pending: Vec<String>,
    /// Stops the current run.
    pub cancel: Option<Cancel>,
    rows: Vec<Row>,
    clock: u64,
    /// Nothing is written for it: it was deleted, or is no review at all.
    unstored: bool,
}

pub(crate) struct Session {
    pub id: String,
    /// Milliseconds: the order of reviews made in the same second.
    created_ms: i64,
    state: Mutex<State>,
    /// Held while a row is written, so the newest state is always the last one
    /// written. Taken before `state`, never after it.
    writes: Mutex<()>,
    used: Mutex<Instant>,
    /// Gets a row whenever it is added or changes.
    watch: Option<Sender<Item>>,
}

impl Session {
    pub(crate) fn new(review: Review, private: Private) -> Session {
        Session::with(review, private, Vec::new(), crate::text::now_ms())
    }

    /// For a talk that is no review: it lives in memory only, and whoever
    /// asked watches its rows.
    pub(crate) fn watched(review: Review, private: Private, watch: Sender<Item>) -> Session {
        let session = Session {
            watch: Some(watch),
            ..Session::new(review, private)
        };
        session.with_state(|s| s.unstored = true);
        session
    }

    fn with(review: Review, private: Private, rows: Vec<Row>, created_ms: i64) -> Session {
        Session {
            id: review.id.clone(),
            created_ms,
            state: Mutex::new(State {
                review,
                private,
                pending: Vec::new(),
                cancel: None,
                rows,
                clock: 1,
                unstored: false,
            }),
            writes: Mutex::new(()),
            used: Mutex::new(Instant::now()),
            watch: None,
        }
    }

    /// Read a review from the database; `None` when there is none.
    pub(crate) fn load(host: &dyn Host, id: &str) -> Result<Option<Session>> {
        let Some(record) = host.store().get_record(REVIEW, id)? else {
            return Ok(None);
        };
        let data: Value = serde_json::from_str(&record.data).context("the stored review cannot be read")?;
        let noted = |what: &str| data.pointer(what).is_some();
        let (effort, began) = (noted("/review/effort"), noted("/private/began"));
        let mut stored: Stored = serde_json::from_value(data).context("the stored review cannot be read")?;
        if !effort {
            stored.review.effort = level(host, &stored.review.model);
        }
        if !began && stored.review.tokens != Tokens::default() {
            stored.private.began = Some(stored.review.pick());
        }
        let rows = host
            .store()
            .list_records(ITEM, id, i64::MIN)?
            .iter()
            .filter_map(|r| serde_json::from_str::<Item>(&r.data).ok())
            .map(|item| Row {
                // A caller that polled the last daemon may still hold a step as
                // running that ended with it: failed steps are sent once more.
                updated: u64::from(!item.ok),
                created: 0,
                item,
            })
            .collect();
        Ok(Some(Session::with(stored.review, stored.private, rows, record.seq)))
    }

    pub(crate) fn touch(&self) {
        *lock(&self.used) = Instant::now();
    }

    pub(crate) fn last_used(&self) -> Instant {
        *lock(&self.used)
    }

    /// Run `f` on the state. Only quick work belongs in `f`.
    pub(crate) fn with_state<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        f(&mut lock(&self.state))
    }

    pub(crate) fn review(&self) -> Review {
        lock(&self.state).review.clone()
    }

    /// Change the state and store the review.
    pub(crate) fn change<T>(&self, host: &dyn Host, f: impl FnOnce(&mut State) -> T) -> T {
        let now = host.now();
        let out = self.with_state(|s| {
            let out = f(s);
            s.review.updated_at = now;
            out
        });
        self.store(host, |s| {
            let data = serde_json::to_string(&json!({ "review": s.review, "private": s.private })).ok()?;
            Some(AppRecord {
                kind: REVIEW.to_string(),
                id: self.id.clone(),
                owner: s.review.project_id.clone(),
                seq: self.created_ms,
                updated_at: now,
                data,
            })
        });
        out
    }

    /// Add a row to the chat; returns its number.
    pub(crate) fn add(&self, host: &dyn Host, mut item: Item) -> i64 {
        let seq = self.with_state(|s| {
            s.clock += 1;
            item.seq = s.rows.last().map_or(0, |r| r.item.seq) + 1;
            let seq = item.seq;
            self.tell(&item);
            s.rows.push(Row {
                item,
                created: s.clock,
                updated: s.clock,
            });
            seq
        });
        self.store_item(host, seq);
        seq
    }

    fn tell(&self, item: &Item) {
        if let Some(watch) = &self.watch {
            // Nobody listens any more: the talk ends by itself.
            let _ = watch.send(item.clone());
        }
    }

    /// Change the row `seq` in memory: for text that is still being written.
    pub(crate) fn edit(&self, seq: i64, f: impl FnOnce(&mut Item)) {
        self.with_state(|s| {
            s.clock += 1;
            let clock = s.clock;
            if let Some(row) = s.rows.iter_mut().rev().find(|r| r.item.seq == seq) {
                f(&mut row.item);
                row.updated = clock;
                self.tell(&row.item);
            }
        });
    }

    /// Change the row `seq` and store it.
    pub(crate) fn update(&self, host: &dyn Host, seq: i64, f: impl FnOnce(&mut Item)) {
        self.edit(seq, f);
        self.store_item(host, seq);
    }

    fn store_item(&self, host: &dyn Host, seq: i64) {
        let now = host.now();
        self.store(host, |s| {
            let row = s.rows.iter().rev().find(|r| r.item.seq == seq)?;
            Some(AppRecord {
                kind: ITEM.to_string(),
                id: format!("{}:{seq}", self.id),
                owner: self.id.clone(),
                seq,
                updated_at: now,
                data: serde_json::to_string(&row.item).ok()?,
            })
        });
    }

    /// Write the row `make` takes from the state, if this is a review that is
    /// still there. A database that refuses it does not end the review.
    fn store(&self, host: &dyn Host, make: impl FnOnce(&State) -> Option<AppRecord>) {
        let _writing = lock(&self.writes);
        let record = self.with_state(|s| if s.unstored { None } else { make(s) });
        if let Some(record) = record {
            if host.store().put_records(&[record]).is_err() {
                eprintln!("argus: a step of review {} could not be stored", self.id);
            }
        }
    }

    /// Store items of the conversation; `from` is the place of the first one.
    pub(crate) fn store_input(&self, host: &dyn Host, from: usize, items: &[Value]) {
        let now = host.now();
        let records: Vec<AppRecord> = items
            .iter()
            .enumerate()
            .map(|(i, item)| AppRecord {
                kind: INPUT.to_string(),
                id: format!("{}:{}", self.id, from + i),
                owner: self.id.clone(),
                seq: (from + i) as i64,
                updated_at: now,
                data: item.to_string(),
            })
            .collect();
        let _writing = lock(&self.writes);
        let unstored = self.with_state(|s| s.unstored);
        if !unstored && !records.is_empty() && host.store().put_records(&records).is_err() {
            eprintln!("argus: the conversation of review {} could not be stored", self.id);
        }
    }

    /// The conversation as it was stored.
    pub(crate) fn load_input(&self, host: &dyn Host) -> Result<Vec<Value>> {
        let records = host.store().list_records(INPUT, &self.id, i64::MIN)?;
        records
            .iter()
            .map(|r| serde_json::from_str(&r.data).context("the stored conversation cannot be read"))
            .collect()
    }

    /// The rows after `after` (all without it), and those before it that
    /// changed since: a step that finished, a text that grew.
    pub(crate) fn rows(&self, after: Option<i64>) -> Vec<Item> {
        self.with_state(|s| {
            let Some(after) = after else {
                return s.rows.iter().map(|r| r.item.clone()).collect();
            };
            let seen = s
                .rows
                .iter()
                .rev()
                .find(|r| r.item.seq <= after)
                .map_or(0, |r| r.created);
            s.rows
                .iter()
                .filter(|r| r.item.seq > after || r.updated > seen)
                .map(|r| r.item.clone())
                .collect()
        })
    }

    /// The last thing the agent said, as its row and its text, with every
    /// message of the user.
    pub(crate) fn last_said(&self) -> Option<(i64, String, Vec<String>)> {
        self.with_state(|s| {
            let of = |kind| s.rows.iter().map(|r| &r.item).filter(move |i| i.kind == kind);
            let last = of(ItemKind::Assistant).next_back()?;
            let asked = of(ItemKind::User).map(|i| i.text.clone()).collect();
            Some((last.seq, last.text.clone(), asked))
        })
    }

    /// The claims of this review, all texts together.
    pub(crate) fn tally(&self) -> Tally {
        self.with_state(|s| tally(&s.review, &s.private))
    }

    pub(crate) fn is_running(&self) -> bool {
        self.with_state(|s| s.review.state == RunState::Running)
    }

    /// Stop the current run and wait until it ended.
    pub(crate) fn stop(&self) {
        self.with_state(|s| {
            if let Some(cancel) = &s.cancel {
                cancel.cancel();
            }
        });
        let until = Instant::now() + STOP_WAIT;
        while self.is_running() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Remove every row of the review; nothing is written for it afterwards.
    pub(crate) fn delete(&self, host: &dyn Host) -> Result<()> {
        let _writing = lock(&self.writes);
        self.with_state(|s| s.unstored = true);
        let store = host.store();
        store.delete_records(INPUT, &self.id)?;
        store.delete_records(ITEM, &self.id)?;
        store.delete_record(REVIEW, &self.id)
    }

    /// End every row that still says it is running: what it stood for is over.
    pub(crate) fn close_rows(&self, host: &dyn Host) {
        let open: Vec<i64> =
            self.with_state(|s| s.rows.iter().filter(|r| r.item.running).map(|r| r.item.seq).collect());
        for seq in open {
            self.update(host, seq, |item| {
                item.running = false;
                item.ok = false;
            });
        }
    }

    /// A review that was running when the daemon went away becomes `stopped`.
    fn recover(&self, host: &dyn Host) {
        self.close_rows(host);
        self.change(host, |s| {
            s.review.state = RunState::Stopped;
            s.review.error = Some(INTERRUPTED.to_string());
        });
    }
}

/// The level the user has set for a model of the OpenAI API: a review from
/// before the providers ran with it, and did not note it.
fn level(host: &dyn Host, model: &str) -> String {
    let call = Call {
        method: "GET",
        path: "providers",
        query: "",
        body: &Value::Null,
        local: true,
    };
    let all = host.providers().handle(&call).unwrap_or_default();
    let providers = all["providers"].as_array().into_iter().flatten();
    let openai = providers.filter(|p| p["id"] == json!(ProviderId::Openai));
    let mut models = openai.flat_map(|p| p["models"].as_array().into_iter().flatten());
    let known = models.find(|m| m["id"] == model).and_then(|m| m["effort"].as_str());
    known.unwrap_or("high").to_string()
}

/// The claims of the findings, the summary and the answers of a review.
fn tally(review: &Review, private: &Private) -> Tally {
    let mut all = private.chat;
    let findings = review.findings.iter().filter_map(|f| f.claims.as_ref());
    findings.chain(&review.claims).for_each(|claims| all.add(claims));
    all
}

/// Every stored review (of one project, or of all with ""), newest first, and
/// the claims of all of them.
pub(crate) fn stored_with_claims(host: &dyn Host, project: &str) -> Result<(Vec<Review>, Tally)> {
    let mut records = host.store().list_records(REVIEW, project, i64::MIN)?;
    records.sort_by_key(|r| std::cmp::Reverse(r.seq));
    let mut all = Tally::default();
    let stored = records
        .iter()
        .filter_map(|r| serde_json::from_str::<Stored>(&r.data).ok());
    let reviews = stored
        .map(|s| {
            all.join(tally(&s.review, &s.private));
            s.review
        })
        .collect();
    Ok((reviews, all))
}

/// The reviews alone.
pub(crate) fn stored_reviews(host: &dyn Host, project: &str) -> Result<Vec<Review>> {
    Ok(stored_with_claims(host, project)?.0)
}

/// Mark what was running when the last daemon ended. Called once, before
/// this daemon starts a review of its own.
pub(crate) fn recover_all(host: &dyn Host) -> Result<()> {
    for review in stored_reviews(host, "")? {
        if review.state == RunState::Running {
            if let Some(session) = Session::load(host, &review.id)? {
                session.recover(host);
            }
        }
    }
    Ok(())
}
