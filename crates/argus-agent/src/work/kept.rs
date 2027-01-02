//! The conversation of the agent in the daemon's database: its items as the provider gets them,
//! one record each, and one record about all of them.
//!
//! To go on in a conversation is cheap while the provider has it in its cache. Once it has
//! not, every word of it is paid for again, and most of that is text of files that may have
//! changed since. So a large conversation that has gone cold is over: whoever asks tells the
//! model anew what it is about, as with one that is not there.

use crate::input::Form;
use crate::text::new_id;
use crate::Host;
use anyhow::{Context, Result};
use argus_core::AppRecord;
use argus_providers::Use;
use serde::{Deserialize, Serialize};
use serde_json::Value;

const ABOUT: &str = "work";
const ITEM: &str = "work_item";

/// Tokens up to which a conversation goes on though the provider has to read it again.
const SMALL: u64 = 20_000;
/// Nobody goes on with a conversation after so many seconds.
const OLD: i64 = 7 * 24 * 3_600;

/// Seconds after which a provider has most likely dropped a conversation from its cache.
fn warm(form: Form) -> i64 {
    match form {
        Form::Responses => 600,
        Form::Messages => 300,
    }
}

/// What is known of a conversation beside its items.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Stored {
    /// It is written in the form of this provider.
    provider: argus_providers::ProviderId,
    model: String,
    /// Fingerprint of what stood before it; see [`Form::start_of`].
    start: String,
    /// Unix seconds of its last request.
    last_at: i64,
    /// Input tokens of its last request.
    pub size: u64,
    /// So many of its oldest outputs are left out by the provider.
    pub cleared: usize,
    /// It had another start once.
    pub retold: bool,
    items: usize,
}

pub(super) struct Kept {
    pub thread: String,
    pub form: Form,
    pub items: Vec<Value>,
    pub stored: Stored,
}

fn load(host: &dyn Host, thread: &str) -> Result<Option<(Stored, Vec<Value>)>> {
    let Some(about) = host.store().get_record(ABOUT, thread)? else {
        return Ok(None);
    };
    let stored: Stored = serde_json::from_str(&about.data).context("the stored conversation cannot be read")?;
    let records = host.store().list_records(ITEM, thread, i64::MIN)?;
    let items: Vec<Value> = records
        .iter()
        .map(|record| serde_json::from_str(&record.data).context("the stored conversation cannot be read"))
        .collect::<Result<_>>()?;
    Ok(Some((stored, items)))
}

impl Stored {
    /// Whether it is worth going on in with the model of `pick`.
    fn is_open(&self, host: &dyn Host, pick: &Use) -> bool {
        let form = Form::of(pick);
        // A model of this computer may have to read it anew, which costs nobody anything.
        let is_warm = pick.is_local() || host.now().saturating_sub(self.last_at) < warm(form);
        let is_warm = is_warm && self.model == pick.model;
        Form::from(self.provider) == form && self.items > 0 && (is_warm || self.size <= SMALL)
    }
}

/// See [`super::goes_on`].
pub(super) fn goes_on(host: &dyn Host, thread: &str, pick: &Use) -> bool {
    let found = host.store().get_record(ABOUT, thread).ok().flatten();
    let stored: Option<Stored> = found.and_then(|about| serde_json::from_str(&about.data).ok());
    stored.is_some_and(|stored| stored.is_open(host, pick))
}

/// See [`super::size_of`].
pub(super) fn size_of(host: &dyn Host, thread: &str) -> Option<u64> {
    let found = host.store().get_record(ABOUT, thread).ok().flatten();
    let stored: Option<Stored> = found.and_then(|about| serde_json::from_str(&about.data).ok());
    stored.map(|stored| stored.size)
}

/// Remove the conversation `thread`, and those nobody goes on with any more.
pub(super) fn forget(host: &dyn Host, thread: Option<&str>) {
    let old = host.now() - OLD;
    let all = host.store().list_records(ABOUT, "", i64::MIN).unwrap_or_default();
    let left = all
        .iter()
        .filter(|record| record.updated_at < old)
        .map(|record| record.id.as_str());
    for thread in left.chain(thread) {
        let gone = host.store().delete_records(ITEM, thread);
        if gone.and_then(|()| host.store().delete_record(ABOUT, thread)).is_err() {
            eprintln!("argus: a conversation of the agent could not be removed");
        }
    }
}

impl Kept {
    /// A new conversation with the model of `pick`.
    pub(super) fn new(host: &dyn Host, pick: &Use, start: String) -> Kept {
        Kept {
            thread: format!("a-{}", new_id("work")),
            form: Form::of(pick),
            items: Vec::new(),
            stored: Stored {
                provider: pick.by(),
                model: pick.model.clone(),
                start,
                last_at: host.now(),
                size: 0,
                cleared: 0,
                retold: false,
                items: 0,
            },
        }
    }

    /// The conversation `thread` to go on in with the model of `pick`. `None`: it is over.
    pub(super) fn again(host: &dyn Host, thread: &str, pick: &Use, start: String) -> Option<Kept> {
        let form = Form::of(pick);
        let found = load(host, thread).unwrap_or_else(|error| {
            eprintln!("argus: a conversation of the agent begins anew: {error:#}");
            None
        });
        let (mut stored, items) = found?;
        if stored.items != items.len() || !stored.is_open(host, pick) {
            return None;
        }
        stored.retold |= stored.start != start;
        stored.start = start;
        stored.provider = pick.by();
        stored.model.clone_from(&pick.model);
        let mut kept = Kept {
            thread: thread.to_string(),
            form,
            items,
            stored,
        };
        // A daemon that went away in the middle of a turn left calls without an answer.
        kept.push(host, form.repairs(&kept.items));
        Some(kept)
    }

    fn store(&self, host: &dyn Host, from: usize) {
        let now = host.now();
        let items = self.items.iter().enumerate().skip(from);
        let mut records: Vec<AppRecord> = items
            .map(|(place, item)| AppRecord {
                kind: ITEM.to_string(),
                id: format!("{}:{place}", self.thread),
                owner: self.thread.clone(),
                seq: place as i64,
                updated_at: now,
                data: item.to_string(),
            })
            .collect();
        records.push(AppRecord {
            kind: ABOUT.to_string(),
            id: self.thread.clone(),
            owner: String::new(),
            seq: 0,
            updated_at: now,
            data: serde_json::to_string(&self.stored).unwrap_or_default(),
        });
        // The turn goes on without: only the next one has to begin anew.
        if host.store().put_records(&records).is_err() {
            eprintln!("argus: a conversation of the agent could not be stored");
        }
    }

    /// Add items to the conversation, here and in the database.
    pub(super) fn push(&mut self, host: &dyn Host, items: Vec<Value>) {
        if items.is_empty() {
            return;
        }
        let from = self.items.len();
        self.items.extend(items);
        self.stored.items = self.items.len();
        self.store(host, from);
    }

    /// The provider has read `size` tokens of it. Stored with the next items.
    pub(super) fn was_read(&mut self, host: &dyn Host, size: u64) {
        self.stored.size = size;
        self.stored.last_at = host.now();
    }

    /// Store all of it again: older items were changed.
    pub(super) fn store_all(&self, host: &dyn Host) {
        self.store(host, 0);
    }
}
