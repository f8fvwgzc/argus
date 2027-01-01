//! The tokens at which Codex compacts a conversation, set in the list of models
//! it asks for.
//!
//! Codex compacts at 90% of a model's window unless something says less: the
//! user's `model_auto_compact_token_limit`, else `auto_compact_token_limit` of
//! the model in that list (codex-rs/protocol/src/openai_models.rs,
//! codex-rs/models-manager/src/model_info.rs). Argus writes its limit into the
//! list, so nothing has to be set in Codex. Codex asks for the list with a
//! ChatGPT sign-in only, at its start and every 270 seconds
//! (codex-rs/app-server/src/models_refresh_worker.rs), and a new limit counts from
//! the next message the person types.
//!
//! The limit is all that is written: every other byte stays, and so does the
//! list's tag. Codex compares that tag with the one that comes with every answer
//! of a model ([`NAMES_THE_LIST`]) and asks for the list again when they differ, so a
//! tag of Argus's own in the list would cost a request each time. A conversation that
//! is open does not ask by itself. So the first answer it gets after the limit changed
//! names a list that Codex does not have, and only that one: the next one does it again
//! only when nobody has asked for the list since.

use crate::responses::{element_spans, top_level_spans};
use argus_core::codex_setup::{CodexRoute, CodexSetup};
use argus_usage::REVIEWER_MODEL;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// The header of an answer that names the provider's list of models of now, by its tag.
pub(crate) const NAMES_THE_LIST: &str = "x-models-etag";

/// Codex can begin a conversation with a list that is up to five minutes old
/// (codex-rs/models-manager/src/manager.rs). Some seconds more are for its way here.
pub(crate) const KEPT_SECONDS: i64 = 330;

/// So many answers in a row name a list that Codex does not have, when it does not ask for it.
pub(crate) const TOLD_AT_MOST: u32 = 3;

/// A limit counts as roomy when what a compaction leaves is at most three fifths of it. With less
/// room the conversation is full again after a few steps, and each time it is read and written
/// anew: Codex 0.180.0 keeps up to 64,000 tokens of what the person wrote beside the summary
/// (codex-rs/core/src/compact_remote_v2.rs), and its tools and instructions come on top.
const ROOM: (u64, u64) = (5, 3);

/// So long a compaction that left much counts.
pub(crate) const LEFT_SECONDS: i64 = 24 * 3600;

/// `limit`, or the higher one that leaves room after a compaction that left `left` tokens.
pub(crate) fn with_room(limit: u64, left: u64) -> u64 {
    match limit {
        0 => 0,
        // In full thousands: a little more or less each time is no new limit.
        _ => limit.max((left.saturating_mul(ROOM.0) / ROOM.1).div_ceil(10_000) * 10_000),
    }
}

/// The longest list that is read. A longer one goes through as it comes.
pub(crate) const MAX_LIST: usize = 8 * 1024 * 1024;

/// What Argus reads of the list. A field that is there twice or holds something
/// else is an error here as it is in Codex, and the list then goes through as it came.
#[derive(Deserialize)]
struct List {
    models: Vec<Model>,
}

#[derive(Deserialize)]
struct Model {
    slug: String,
    context_window: Option<u64>,
    auto_compact_token_limit: Option<u64>,
}

impl Model {
    /// True when `limit` goes into this entry: it has none, and Codex would
    /// compact later without it. The model that approves commands never gets one:
    /// Codex keeps the user's own limit from it too (codex-rs/core/src/guardian/review.rs).
    fn takes(&self, limit: u64) -> bool {
        limit > 0
            && self.auto_compact_token_limit.is_none()
            && !is_reviewer(&self.slug)
            && self
                .context_window
                .is_some_and(|window| limit < window.saturating_mul(9) / 10)
    }
}

fn is_reviewer(model: &str) -> bool {
    model.eq_ignore_ascii_case(REVIEWER_MODEL)
}

/// A model of the list, for the status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Listed {
    id: String,
    window: Option<u64>,
    /// The limit the list had itself.
    own: Option<u64>,
    /// The limit Codex got.
    limit: Option<u64>,
}

/// The last list of models that went to Codex.
#[derive(Debug, Clone)]
pub(crate) struct Sent {
    /// Unix seconds.
    pub at: i64,
    /// The limit that was set here then.
    pub limit: u64,
    /// It was asked for with a ChatGPT login, not for a provider of the user's own.
    pub chatgpt: bool,
    /// `None` when Argus could not read the list.
    pub models: Option<Vec<Listed>>,
}

/// Read `body` as Codex's list of models and write `limit` into every entry that
/// takes it. Returns the new body, `None` when the list stays as it is, and its
/// models. `None` for anything else, such as the list an API key gets.
pub(crate) fn with_limit(body: &[u8], limit: u64) -> Option<(Option<String>, Vec<Listed>)> {
    let text = std::str::from_utf8(body).ok()?;
    let list: List = serde_json::from_str(text).ok()?;
    let written = if list.models.iter().any(|m| m.takes(limit)) {
        Some(write(text, &list.models, limit)?)
    } else {
        None
    };
    let models = list.models.into_iter().map(|m| Listed {
        limit: m.takes(limit).then_some(limit).or(m.auto_compact_token_limit),
        window: m.context_window,
        own: m.auto_compact_token_limit,
        id: m.slug,
    });
    Some((written, models.collect()))
}

/// `text`, the list of `models`, with `limit` in the entries that take it.
fn write(text: &str, models: &[Model], limit: u64) -> Option<String> {
    let value_of = |object: &str, key: &str| {
        let fields = top_level_spans(object)?;
        fields.into_iter().find(|(k, _)| k == key).map(|(_, value)| value)
    };
    let list = value_of(text, "models")?;
    let entries = element_spans(&text[list.clone()])?;
    let mut out = String::with_capacity(text.len() + 40 * models.len());
    let mut copied = 0;
    for (_, entry) in models.iter().zip(entries).filter(|(m, _)| m.takes(limit)) {
        let start = list.start + entry.start;
        let entry = &text[start..list.start + entry.end];
        // A `null` gives way to the number. A missing field goes behind the window.
        let (from, to, new) = match value_of(entry, "auto_compact_token_limit") {
            Some(null) => (null.start, null.end, limit.to_string()),
            None => {
                let behind = value_of(entry, "context_window")?.end;
                (behind, behind, format!(",\"auto_compact_token_limit\":{limit}"))
            }
        };
        out.push_str(&text[copied..start + from]);
        out.push_str(&new);
        copied = start + to;
    }
    out.push_str(&text[copied..]);
    Some(out)
}

/// True when Codex finds `model` in the list: it takes the entry whose name
/// `model` starts with, also behind one `provider/`. Without one it goes by
/// values of its own, which have no limit (codex-rs/models-manager/src/manager.rs).
fn is_listed(models: &[Listed], model: &str) -> bool {
    let finds = |model: &str| models.iter().any(|m| model.starts_with(&m.id));
    finds(model) || model.split_once('/').is_some_and(|(_, name)| finds(name))
}

/// `compaction` of the status: the limit that is `set` here (0: none), and
/// whether Codex has it. `codex` is how the user set Codex up; `sent` the last
/// list since Argus started; `in_use` the models of the latest conversations, the
/// newest first.
pub(crate) fn status<'a>(
    (chosen, set): (u64, u64),
    codex: CodexSetup,
    sent: Option<&Sent>,
    in_use: impl Iterator<Item = &'a str>,
) -> Value {
    let (state, mut text) = in_words(set, &codex, sent, in_use);
    if set > chosen && state != "config" {
        text.push_str(&format!(
            " A compaction left so much of a conversation that the next one would have come at once, so the limit is \
             {} tokens for now instead of {}.",
            grouped(set),
            grouped(chosen)
        ));
    }
    let (config_limit, config_source) = codex.compact_limit.unzip();
    json!({
        "limit": chosen,
        "now": set,
        "state": state,
        "text": text,
        "config_limit": config_limit,
        "config_source": config_source.unwrap_or_default(),
        "asked_at": sent.map(|s| s.at),
        "models": sent.and_then(|s| s.models.as_deref()).unwrap_or_default(),
    })
}

/// `state` and `text` of [`status`].
fn in_words<'a>(
    set: u64,
    codex: &CodexSetup,
    sent: Option<&Sent>,
    mut in_use: impl Iterator<Item = &'a str>,
) -> (&'static str, String) {
    let line = format!("`model_auto_compact_token_limit = {set}`");
    if let Some((own, file)) = &codex.compact_limit {
        let own = grouped(*own);
        let text = format!("{file} sets a limit of {own} tokens, and that wins over the setting here.");
        return ("config", text);
    }
    if set == 0 {
        let text = if sent.is_some_and(|s| s.limit > 0) {
            "No limit is set here. Codex goes back to 90% of the model's window with its next list of models: after \
             the next answer in an open conversation, at its start, or within five minutes while it runs."
        } else {
            "No limit is set here, so Codex compacts at 90% of the model's window."
        };
        return ("off", text.to_string());
    }
    // A list may have gone out all the same, to a Codex that Argus started itself.
    match codex.route {
        CodexRoute::Through => {}
        CodexRoute::Open => {
            let text = "Codex is not connected to Argus, so it compacts at a limit of its own. Chats and issues in \
                        Argus have the limit set here.";
            return ("waiting", text.to_string());
        }
        CodexRoute::Elsewhere(_) => {
            let text = format!(
                "Codex's requests do not go through Argus, so it compacts at a limit of its own. To set this one, \
                 write {line} into ~/.codex/config.toml. Chats and issues in Argus have it either way."
            );
            return ("waiting", text);
        }
    }
    let Some(sent) = sent else {
        let text = format!(
            "Codex gets this limit when it next asks Argus for its list of models, which it does with a ChatGPT \
             sign-in; with an API key, set {line} in ~/.codex/config.toml. Chats and issues in Argus have the limit \
             either way."
        );
        return ("waiting", text);
    };
    if sent.limit != set {
        let text = "Codex gets the new limit with its next list of models: after the next answer in an open \
                    conversation, at its start, or within five minutes while it runs.";
        return ("waiting", text.to_string());
    }
    let Some(models) = &sent.models else {
        let text = format!(
            "Argus could not read Codex's list of models and passed it on without the limit. To set it all the same, \
             write {line} into ~/.codex/config.toml."
        );
        return ("waiting", text);
    };
    let unlisted = in_use.find(|model| !is_listed(models, model));
    let models = models.iter().filter(|m| !is_reviewer(&m.id));
    let (with, without): (Vec<_>, Vec<_>) = models.partition(|m| m.limit == Some(set));
    if with.is_empty() {
        let text = "The limit set here is not used: every model in Codex's list has one of its own, or a window too \
                    small for it.";
        return ("waiting", text.to_string());
    }
    let mut text = format!("Codex compacts at {} tokens, as set here.", grouped(set));
    match without[..] {
        [] => {}
        [one] => text.push_str(&format!(" {} compacts at a limit of its own.", one.id)),
        _ => text.push_str(&format!(
            " {} other models compact at limits of their own.",
            without.len()
        )),
    }
    if let Some(model) = unlisted {
        text.push_str(&format!(
            " {model} is not in Codex's list of models, so it has the limit only in the chats and issues of \
             Argus. To set it everywhere, write {line} into ~/.codex/config.toml."
        ));
    }
    ("argus", text)
}

/// `150,000`.
fn grouped(n: u64) -> String {
    let mut digits = n.to_string();
    let mut at = digits.len();
    while at > 3 {
        at -= 3;
        digits.insert(at, ',');
    }
    digits
}
