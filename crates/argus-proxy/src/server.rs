//! The daemon: one local HTTP server that is the proxy in front of the model
//! provider, the owner of every graph database, the MCP endpoint, and the page
//! that shows what was spent and saved.
//!
//! Rules of the proxy path:
//! * Fail open. If anything about rewriting a request goes wrong, the original
//!   bytes are forwarded.
//! * The response is relayed as it arrives, byte for byte; the proxy only reads
//!   the token usage out of it. There are two exceptions. When the provider
//!   refuses a rewritten request with 400, 413 or 422, before any byte is
//!   relayed, the request is sent once more without the rewrites first made in
//!   it. And Codex's list of models gets the compaction limit (see
//!   [`crate::models`]).
//! * Nothing of a conversation is stored except token counts, rule counts, the
//!   first typed message cut to 200 characters, the decisions needed to
//!   repeat a rewrite (the packs and notes Argus added among them, which are its
//!   own text; a working map in it may name the last two test commands), and for
//!   two days the whole text of an output that `long_output` cut ([`crate::keep`]).

use crate::caller;
use crate::codex_limit::CodexLimit;
use crate::models;
use crate::nearby;
use crate::notes::behind::{same_in_words, tables_in_words, BehindCounts, Kind, Outcomes, Told};
use crate::notes::beside::Beside;
use crate::notes::{self, Asked, Trial, Window};
use crate::profiles::{self, Import, Profiles, Shelf, Why};
use crate::responses::{
    agent_name, background_label, before_last_typed, client_hashes, compaction_request, effort, inspect,
    memory_request, opening, opens_a_turn, spawned_agent, transform, updated_effort, OutputFact, Seen, Usage,
    UsageScanner, Withheld, WithheldItems, SUBAGENT_HEADER, TURN_METADATA_HEADER,
};
use crate::rules::{
    CohortStats, Mode, RuleId, RuleKind, RuleModes, RuleStats, DEMOTE_ABOVE, HEALTHY_BELOW, MIN_JUDGED,
};
use crate::session::{
    shared_start, CauseCount, Graph, Ledger, Options, PrefixStats, ProfileNotes, Saved, SentItems, Session,
};
use crate::wrapped;
use anyhow::{anyhow, bail, Context, Result};
use argus_core::codex_setup::{CodexRoute, CodexSetup};
use argus_core::{content_hash, outcome, stable_id, Level, UsageRecord};
use argus_providers::outbound::in_turns;
use argus_providers::Tokens;
use argus_retrieve::{unix_now, IndexOptions};
use argus_store::{GraphStore, Store};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::{Read, Write};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};
use tiny_http::{Header, Method, Request, Response};

mod graph_calls;
mod guests;
mod listen;
mod local;
mod mate;
mod own;
mod team;
pub mod there;

pub use listen::Serving;

use graph_calls::{folder_asked, is_open, is_without_memory, named_folders, named_paths};

const UI: &str = include_str!("ui.html");
/// How long the first request in a new repository waits for its index.
const FIRST_INDEX_WAIT: Duration = Duration::from_secs(10);
/// How long a graph tool call waits for its folder's first index before it
/// answers that the folder is still being indexed: well below Codex's tool
/// timeout (60 seconds), also when four calls arrive together.
const MCP_INDEX_WAIT: Duration = Duration::from_secs(20);
/// How long a graph tool call waits for the folder's graph while other calls
/// and requests use it, before it answers that the graph is busy.
const MCP_LOCK_WAIT: Duration = Duration::from_secs(20);
/// How long a question of the app or the command line waits for a folder that
/// is being indexed or is busy. Shorter than a tool call: a person is told, and
/// asks again.
const ASK_WAIT: Duration = Duration::from_secs(5);
/// The longest body of a call to the API that is read.
const API_BODY: usize = 1024 * 1024;
/// The longest a request someone typed waits for a folder's graph to be
/// whole again after a change (see `argus_mcp::Server::rebuilding`), before
/// it is sent without new graph context.
const REBUILD_WAIT: Duration = Duration::from_secs(30);
/// How long a request waits for a folder's graph while something else uses it, before it is sent
/// without new graph context.
const GRAPH_WAIT: Duration = Duration::from_secs(5);
/// How long the status waits for all the conversations whose requests are being rewritten. For
/// those left then it shows what is stored of them.
const STATUS_WAIT: Duration = Duration::from_millis(500);
/// How much longer than that the first request of a copy waits for its parent
/// to be done with a request of its own: the time that one is rewritten in.
const PARENT_WAIT: Duration = Duration::from_secs(5);
/// How long the start of a run waits for a graph other calls keep busy, before
/// the model gets a brief without the code.
const BRIEF_WAIT: Duration = Duration::from_secs(2);
/// A graph tool call that took this long is logged with where the time went.
const MCP_SLOW: Duration = Duration::from_secs(5);
/// Graph tool calls kept for the status page.
const MCP_CALLS_KEPT: usize = 30;
/// How long the prompt templates read from disk are used before reading again.
const TEMPLATES_FRESH: Duration = Duration::from_secs(10);
/// Rewritten prompts the page shows.
const PROMPTS_SHOWN: usize = 100;
/// A status call slower than this (milliseconds) is logged with its record count.
const STATUS_SLOW_MS: u128 = 200;
/// So long an answer about how Codex is set up holds.
const SETUP_KEPT: Duration = Duration::from_secs(5);
/// How long the provider may take until its answer begins. One that takes a request and never says
/// anything would keep a connection and its threads for ever. Codex gives up long before this; an
/// answer that is not streamed begins only when all of it is there.
const PROVIDER_WAIT: Duration = Duration::from_secs(20 * 60);
/// Largest request body the proxy reads into memory.
const MAX_BODY: usize = 128 * 1024 * 1024;
/// Most of a refused request's error body that is read before the retry.
const MAX_ERROR_BODY: u64 = 64 * 1024;
/// Statuses after which a rewritten request is sent again without the
/// rewrites first made in it: the provider refused the body itself. Never
/// 429 (rate limit) or 5xx (the provider's own trouble).
const RETRY_STATUSES: [u16; 3] = [400, 413, 422];
/// A response more than this long after the previous one of a conversation
/// may find the provider's prompt cache gone.
const COLD_GAP_SECONDS: i64 = 300;
/// A cold restart is counted only after a request of at least this many input tokens.
const COLD_MIN_INPUT: i64 = 4096;
/// The window of stored sessions the rule check, the cohorts, the holdout
/// comparison and the proof read.
const WINDOW_SECONDS: i64 = 30 * 24 * 3600;
/// How long the proof of the status is shown before it is made again. It parses
/// the JSON of every stored record several times and draws thousands of
/// resamples, the page asks every 3 seconds, and one more response changes
/// nothing in it that anyone could see.
const PROOF_FRESH_SECONDS: i64 = 30;
/// The rules' recovery rates are checked once per this many recorded responses.
const CHECK_EVERY: u64 = 50;
/// Request traces kept in memory: conversations, and requests per conversation.
const TRACE_CONVERSATIONS: usize = 200;
const TRACE_REQUESTS: usize = 500;

#[derive(Debug, Clone)]
pub struct Config {
    pub host: String,
    /// 0 lets the system choose (tests).
    pub port: u16,
    /// Where graph databases, the usage log and the daemon's settings live.
    pub data_dir: PathBuf,
    /// Folders the daemon may index. Empty = any folder.
    pub workspaces: Vec<PathBuf>,
    /// Provider base for API-key requests.
    pub upstream_api: String,
    /// Provider base for requests made with a ChatGPT login.
    pub upstream_chatgpt: String,
    /// The agent's home (`~/.codex`), where its past sessions are read. It need not be there:
    /// Codex can come after Argus.
    pub codex_home: Option<PathBuf>,
    /// The person's home, where their skills are read. `None`: no skill is named, as in tests,
    /// which must not see those of the computer they run on.
    pub home: Option<PathBuf>,
    /// Let the prompt enhancer run at all. On in the daemon, where the setting
    /// [`Settings::enhance_prompts`] switches it; tests that compare the
    /// client's bytes turn it off here.
    pub enhance_prompts: bool,
    /// Forward the history of a conversation first met with history in it
    /// unchanged (always on in the daemon; tests whose first request carries
    /// tool outputs turn it off to exercise the rules).
    pub untouched_copies: bool,
    /// How long a graph tool call or a request waits for a changed folder to
    /// be indexed again before it is answered from the graph as it is, while
    /// the index goes on in the background.
    pub refresh_wait: Duration,
    /// How long the graph may be read for one working map: what was not read
    /// by then is left out of it (see [`crate::notes`]).
    pub map_time: Duration,
    /// How long a request waits for what a recorded profile says (see
    /// [`crate::profiles`]): after that it goes without.
    pub profile_time: Duration,
    /// How long a request waits for a note behind its last tool output (see
    /// [`notes::behind`]).
    pub note_time: Duration,
    /// Reads how Codex is set up on this machine. Without one, as in tests,
    /// nothing is set.
    pub codex_setup: ReadSetup,
    /// The times of the team link, and whether this computer may link to itself (tests
    /// with two daemons on one computer). The defaults are the product's.
    pub team: argus_team::TeamOptions,
}

/// Reads Codex's settings, the company's among them (`argus codex status`).
#[derive(Clone)]
pub struct ReadSetup(Arc<dyn Fn() -> CodexSetup + Send + Sync>);

impl ReadSetup {
    pub fn new(read: impl Fn() -> CodexSetup + Send + Sync + 'static) -> ReadSetup {
        ReadSetup(Arc::new(read))
    }
}

impl std::fmt::Debug for ReadSetup {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("ReadSetup")
    }
}

impl Config {
    pub fn new(data_dir: PathBuf) -> Config {
        Config {
            host: "127.0.0.1".to_string(),
            port: 8787,
            data_dir,
            workspaces: Vec::new(),
            upstream_api: "https://api.openai.com/v1".to_string(),
            upstream_chatgpt: "https://chatgpt.com/backend-api/codex".to_string(),
            codex_home: None,
            home: None,
            enhance_prompts: true,
            untouched_copies: true,
            refresh_wait: Duration::from_secs(3),
            map_time: notes::MAP_TIME,
            profile_time: profiles::PROFILE_TIME,
            note_time: notes::behind::NOTE_TIME,
            codex_setup: ReadSetup::new(CodexSetup::default),
            team: argus_team::TeamOptions::default(),
        }
    }
}

/// What the page can switch. Saved in `daemon.json`.
///
/// Every key may be missing: a file or a request without it keeps the default
/// (or, for a request, the current value), so settings saved by an older
/// version still load. `shorten_reads` is the older name of the skeleton
/// rule's switch and is read and written for compatibility: it is always
/// `rules.skeleton == on`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "SettingsPatch")]
pub struct Settings {
    pub inject_context: bool,
    pub shorten_outputs: bool,
    /// The skeleton rule is `on`. Kept for older clients.
    pub shorten_reads: bool,
    pub context_budget: usize,
    /// Tokens of the packs present in one request together at most.
    pub pack_conversation_budget: usize,
    /// Index a git repository the first time the agent works in it.
    pub auto_index: bool,
    /// Delete, once a day, graphs of folders the daemon does not list that
    /// were not written for this many days or whose folder is gone. 0: never
    /// (the default; a graph also holds the facts learned in its folder).
    pub prune_graphs_days: u32,
    /// The mode of each rule.
    pub rules: RuleModes,
    /// The share of new conversations in the holdout arm (every rule in
    /// shadow, the client's bytes forwarded), from 0 to 1.
    pub holdout_share: f64,
    /// Rules moved to shadow by the recovery check: rule id -> why.
    pub demoted: BTreeMap<String, String>,
    /// Rule id -> the unix time from which its recovery rate is counted (set
    /// when a demotion is cleared).
    pub rule_since: BTreeMap<String, i64>,
    /// Which of the router's recommendations lower a conversation's reasoning
    /// effort. Off by default: the effort stays what the client asked for.
    pub router_apply: RouterApply,
    /// The arm of an `argus ab` run new conversations belong to (`on` or
    /// `off`), or "" outside one. Set by `argus ab` while it runs; never read
    /// from `daemon.json`, so a restart ends it. Such conversations are kept
    /// out of the cards, the holdout comparison and before and after.
    pub ab_arm: String,
    /// Rewrite each new typed request with the prompt templates (see
    /// [`crate::enhance`]). On by default. Off, a new typed message is sent as
    /// it was typed; one rewritten before keeps the bytes it went out with, so
    /// the provider's cache still serves it. The lines behind the first message
    /// (`batch_reads`, `focus_line`) need it on. `argus ab` sets it for its arms
    /// (off in the arm with Argus's features off) and puts the value back when
    /// the run ends.
    pub enhance_prompts: bool,
    /// The working map behind the summary of a compaction (see
    /// [`crate::notes`]). A test by default: about half of the compactions are
    /// followed by one.
    pub working_map: Trial,
    /// The line that asks to read several things in one step. It says nothing
    /// until it is sent, so `shadow` is read as `off`.
    pub batch_reads: Trial,
    /// The line against thinking about what is settled already (see
    /// [`crate::notes`]). `shadow` is read as `off`, as for `batch_reads`. A test
    /// by default: half of the new conversations get it.
    pub focus_line: Trial,
    /// The tokens at which Codex starts a compaction, as Argus writes it into the
    /// list of models that Codex asks for (see [`crate::models`]). 0 leaves it
    /// to Codex.
    pub compact_limit: u64,
    /// Where the time goes, from a recorded profile, for a message about speed
    /// (see [`crate::profiles`]). Worked out and counted by default, not sent.
    pub profile_notes: Trial,
    /// The old tables closest to one that an edit just added, and the names of
    /// all tables at the first look at a database (see [`notes::behind`]).
    /// Worked out and counted by default, not sent.
    pub table_notes: Trial,
    /// Functions that an edit wrote a second time, in the same way.
    pub duplicate_notes: Trial,
}

/// Which router recommendations are applied to the reasoning effort.
///
/// An applied recommendation only ever lowers the effort the client asked for,
/// never raises it, and is decided once, on a conversation's genuine first
/// request (one without an earlier turn), so every request of the
/// conversation, the request for a compaction's summary included, has the
/// same effort. Held-out conversations and Codex's background requests are
/// never changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RouterApply {
    /// Log the recommendation only.
    #[default]
    Off,
    /// Apply `low` (a change in one file); keep the effort otherwise.
    LowOnly,
    /// Apply `low` and `medium` (several files in one service).
    LowAndMedium,
}

impl RouterApply {
    pub fn allows(self, level: Level) -> bool {
        match self {
            RouterApply::Off => false,
            RouterApply::LowOnly => level == Level::Low,
            RouterApply::LowAndMedium => level != Level::Top,
        }
    }
}

/// The reasoning effort a router level stands for; `None` keeps the client's.
fn effort_of(level: Level) -> Option<&'static str> {
    match level {
        Level::Low => Some("low"),
        Level::Medium => Some("medium"),
        Level::Top => None,
    }
}

fn effort_rank(effort: &str) -> Option<u8> {
    match effort {
        "none" => Some(0),
        "minimal" => Some(1),
        "low" => Some(2),
        "medium" => Some(3),
        "high" => Some(4),
        "xhigh" => Some(5),
        _ => None,
    }
}

/// Lower the request's `reasoning.effort` to `level`'s. Never raises it, and
/// leaves a request alone that names no effort, or one this version does not
/// know. Returns the effort before and after when it changed.
pub(crate) fn lower_effort(value: &mut Value, level: Level) -> Option<(String, String)> {
    let target = effort_of(level)?;
    let effort = value.get_mut("reasoning")?.get_mut("effort")?;
    let asked = effort.as_str()?.to_string();
    if effort_rank(target)? >= effort_rank(&asked)? {
        return None;
    }
    *effort = Value::String(target.to_string());
    Some((asked, target.to_string()))
}

impl Default for Settings {
    fn default() -> Self {
        let o = Options::default();
        Settings {
            inject_context: o.inject_context,
            shorten_outputs: o.shorten_outputs,
            shorten_reads: o.rules.skeleton == Mode::On,
            context_budget: o.context_budget,
            pack_conversation_budget: o.pack_conversation_budget,
            auto_index: true,
            prune_graphs_days: 0,
            rules: o.rules,
            holdout_share: 0.0,
            demoted: BTreeMap::new(),
            rule_since: BTreeMap::new(),
            router_apply: RouterApply::Off,
            ab_arm: String::new(),
            enhance_prompts: true,
            working_map: Trial::Trial,
            batch_reads: Trial::Off,
            focus_line: Trial::Trial,
            compact_limit: COMPACT_LIMIT,
            profile_notes: o.profile_notes,
            table_notes: o.table_notes,
            duplicate_notes: o.duplicate_notes,
        }
    }
}

/// Settings as written in a file or a request: every key optional.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct SettingsPatch {
    inject_context: Option<bool>,
    shorten_outputs: Option<bool>,
    shorten_reads: Option<bool>,
    context_budget: Option<usize>,
    pack_conversation_budget: Option<usize>,
    auto_index: Option<bool>,
    prune_graphs_days: Option<u32>,
    rules: Option<serde_json::Map<String, Value>>,
    holdout_share: Option<f64>,
    demoted: Option<BTreeMap<String, String>>,
    rule_since: Option<BTreeMap<String, i64>>,
    router_apply: Option<RouterApply>,
    /// Request only: the arm of an `argus ab` run, `on`, `off`, or "" to end it.
    ab_arm: Option<String>,
    /// The prompt enhancer's switch; `argus ab` sets it with `ab_arm`.
    enhance_prompts: Option<bool>,
    /// Request only: lift the demotion of this rule.
    clear_demotion: Option<String>,
    /// Read by [`counted_word`] and [`line_word`].
    working_map: Option<Value>,
    batch_reads: Option<Value>,
    focus_line: Option<Value>,
    /// Read by [`limit_number`].
    compact_limit: Option<Value>,
    profile_notes: Option<Value>,
    table_notes: Option<Value>,
    duplicate_notes: Option<Value>,
}

/// The value of a test setting: one of `words`, or the name of another
/// [`Trial`], which a client of another version may still send. `None` for a
/// key that is missing.
fn trial_word(key: &str, words: &[Trial], value: Option<&Value>) -> Result<Option<Trial>> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    value.as_str().and_then(Trial::parse).map(Some).ok_or_else(|| {
        let names: Vec<String> = words.iter().map(|t| format!("\"{}\"", trial_name(*t))).collect();
        let (last, others) = names.split_last().expect("a setting has words");
        anyhow!("{key}: expected {} or {last}, got {value}", others.join(", "))
    })
}

/// A [`Trial`] as the settings spell it.
fn trial_name(t: Trial) -> &'static str {
    match t {
        Trial::Off => "off",
        Trial::Shadow => "shadow",
        Trial::Trial => "trial",
        Trial::On => "on",
    }
}

/// The value of a setting that can be counted without being sent:
/// `working_map`, `profile_notes`, `table_notes` and `duplicate_notes`.
fn counted_word(key: &str, value: Option<&Value>) -> Result<Option<Trial>> {
    trial_word(key, &[Trial::Off, Trial::Shadow, Trial::Trial, Trial::On], value)
}

/// The value of `batch_reads` or `focus_line`, which have nothing to count
/// without sending it: `shadow` is read as `off`.
fn line_word(key: &str, value: Option<&Value>) -> Result<Option<Trial>> {
    let word = trial_word(key, &[Trial::Off, Trial::Trial, Trial::On], value)?;
    Ok(word.map(|t| if t == Trial::Shadow { Trial::Off } else { t }))
}

/// Where a compaction starts by default, in tokens: near the cheapest limit of
/// every cost model tried, and what long sessions were measured with.
const COMPACT_LIMIT: u64 = 150_000;
/// Below the first, compactions cost more than they save and lose more of the
/// work (docs/PROXY.md).
const COMPACT_LIMITS: std::ops::RangeInclusive<u64> = 100_000..=2_000_000;

/// The value of `compact_limit`; `None` for a key that is missing.
fn limit_number(value: Option<&Value>) -> Result<Option<u64>> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let fits = |n: &u64| *n == 0 || COMPACT_LIMITS.contains(n);
    value.as_u64().filter(fits).map(Some).ok_or_else(|| {
        let (least, most) = COMPACT_LIMITS.into_inner();
        anyhow!("compact_limit: expected 0, or a number of tokens from {least} to {most}, got {value}")
    })
}

impl SettingsPatch {
    /// The rule modes the patch names. A rule id this version does not know
    /// is ignored; a mode it does not know is an error.
    fn modes(&self) -> Result<Vec<(RuleId, Mode)>> {
        let mut out = Vec::new();
        for (id, value) in self.rules.iter().flatten() {
            let Some(rule) = RuleId::parse(id) else { continue };
            let mode: Mode = serde_json::from_value(value.clone())
                .map_err(|_| anyhow!("rules.{id}: expected \"off\", \"shadow\" or \"on\", got {value}"))?;
            out.push((rule, mode));
        }
        Ok(out)
    }
}

impl TryFrom<SettingsPatch> for Settings {
    type Error = anyhow::Error;

    /// Settings read from `daemon.json`: missing keys take their defaults. An
    /// explicit `rules.skeleton` wins over `shorten_reads`; without it,
    /// `shorten_reads` true sets the skeleton rule to `on`, false to `shadow`.
    fn try_from(p: SettingsPatch) -> Result<Settings> {
        let mut s = Settings::default();
        let modes = p.modes()?;
        if let Some(reads) = p.shorten_reads {
            s.rules.skeleton = if reads { Mode::On } else { Mode::Shadow };
        }
        for (rule, mode) in modes {
            s.rules.set(rule, mode);
        }
        s.inject_context = p.inject_context.unwrap_or(s.inject_context);
        s.shorten_outputs = p.shorten_outputs.unwrap_or(s.shorten_outputs);
        s.enhance_prompts = p.enhance_prompts.unwrap_or(s.enhance_prompts);
        s.context_budget = p.context_budget.unwrap_or(s.context_budget);
        s.pack_conversation_budget = p.pack_conversation_budget.unwrap_or(s.pack_conversation_budget);
        s.auto_index = p.auto_index.unwrap_or(s.auto_index);
        s.prune_graphs_days = p.prune_graphs_days.unwrap_or(s.prune_graphs_days);
        s.holdout_share = valid_share(p.holdout_share.unwrap_or(0.0));
        s.demoted = p.demoted.unwrap_or_default();
        s.rule_since = p.rule_since.unwrap_or_default();
        s.router_apply = p.router_apply.unwrap_or_default();
        // A word a newer version wrote must not cost the other settings.
        let map = counted_word("working_map", p.working_map.as_ref()).ok().flatten();
        s.working_map = map.unwrap_or(s.working_map);
        let profile = counted_word("profile_notes", p.profile_notes.as_ref()).ok().flatten();
        s.profile_notes = profile.unwrap_or(s.profile_notes);
        let tables = counted_word("table_notes", p.table_notes.as_ref()).ok().flatten();
        s.table_notes = tables.unwrap_or(s.table_notes);
        let duplicates = counted_word("duplicate_notes", p.duplicate_notes.as_ref());
        s.duplicate_notes = duplicates.ok().flatten().unwrap_or(s.duplicate_notes);
        let batch = line_word("batch_reads", p.batch_reads.as_ref()).ok().flatten();
        s.batch_reads = batch.unwrap_or(s.batch_reads);
        let focus = line_word("focus_line", p.focus_line.as_ref()).ok().flatten();
        s.focus_line = focus.unwrap_or(s.focus_line);
        let limit = limit_number(p.compact_limit.as_ref()).ok().flatten();
        s.compact_limit = limit.unwrap_or(s.compact_limit);
        Ok(s.synced())
    }
}

/// The router level applied to a proxy conversation's reasoning effort, or ""
/// when the client's effort was kept.
fn applied_level(r: &UsageRecord) -> &str {
    match r.level.as_str() {
        "low" | "medium" if r.mode == "proxy" => &r.level,
        _ => "",
    }
}

/// A share outside 0 to 1, or not a number, is 0: nobody is held out.
fn valid_share(share: f64) -> f64 {
    if (0.0..=1.0).contains(&share) {
        share
    } else {
        0.0
    }
}

impl Settings {
    fn synced(mut self) -> Settings {
        self.shorten_reads = self.rules.skeleton == Mode::On;
        self
    }

    /// Apply a request from the page or a client onto these settings. Only
    /// the keys it has change. The skeleton switch changes through whichever
    /// of `rules.skeleton` and `shorten_reads` differs from its current value,
    /// so a client that knows only one of them and sends the other back as it
    /// read it still works. Demotions and their dates are the daemon's; a
    /// request lifts one with `clear_demotion` and changes them no other way.
    fn apply(&mut self, p: SettingsPatch, now: i64) -> Result<()> {
        let modes = p.modes()?;
        let skeleton = modes.iter().find(|(r, _)| *r == RuleId::Skeleton).map(|(_, m)| *m);
        for (rule, mode) in &modes {
            if *rule != RuleId::Skeleton {
                self.rules.set(*rule, *mode);
            }
        }
        match (skeleton, p.shorten_reads) {
            (Some(mode), _) if mode != self.rules.skeleton => self.rules.skeleton = mode,
            (_, Some(reads)) if reads != (self.rules.skeleton == Mode::On) => {
                self.rules.skeleton = if reads { Mode::On } else { Mode::Shadow };
            }
            _ => {}
        }
        if let Some(v) = p.inject_context {
            self.inject_context = v;
        }
        if let Some(v) = p.shorten_outputs {
            self.shorten_outputs = v;
        }
        if let Some(v) = p.context_budget {
            self.context_budget = v;
        }
        if let Some(v) = p.pack_conversation_budget {
            self.pack_conversation_budget = v;
        }
        if let Some(v) = p.auto_index {
            self.auto_index = v;
        }
        if let Some(v) = p.prune_graphs_days {
            self.prune_graphs_days = v;
        }
        if let Some(v) = p.holdout_share {
            self.holdout_share = valid_share(v);
        }
        if let Some(v) = p.router_apply {
            self.router_apply = v;
        }
        if let Some(v) = p.ab_arm {
            if !matches!(v.as_str(), "" | "on" | "off") {
                bail!("ab_arm: expected \"on\", \"off\" or \"\", got {v:?}");
            }
            self.ab_arm = v;
        }
        if let Some(v) = p.enhance_prompts {
            self.enhance_prompts = v;
        }
        if let Some(v) = counted_word("working_map", p.working_map.as_ref())? {
            self.working_map = v;
        }
        if let Some(v) = counted_word("profile_notes", p.profile_notes.as_ref())? {
            self.profile_notes = v;
        }
        if let Some(v) = counted_word("table_notes", p.table_notes.as_ref())? {
            self.table_notes = v;
        }
        if let Some(v) = counted_word("duplicate_notes", p.duplicate_notes.as_ref())? {
            self.duplicate_notes = v;
        }
        if let Some(v) = line_word("batch_reads", p.batch_reads.as_ref())? {
            self.batch_reads = v;
        }
        if let Some(v) = line_word("focus_line", p.focus_line.as_ref())? {
            self.focus_line = v;
        }
        if let Some(v) = limit_number(p.compact_limit.as_ref())? {
            self.compact_limit = v;
        }
        if let Some(id) = p.clear_demotion {
            let rule = RuleId::parse(&id).ok_or_else(|| anyhow!("no rule `{id}`"))?;
            self.demoted.remove(rule.as_str());
            self.rule_since.insert(rule.as_str().to_string(), now);
        }
        *self = self.clone().synced();
        Ok(())
    }

    /// The mode a rule runs in for new items: a demoted rule set to `on` runs
    /// in `shadow`.
    fn effective_mode(&self, rule: RuleId) -> Mode {
        match self.rules.get(rule) {
            Mode::On if self.demoted.contains_key(rule.as_str()) => Mode::Shadow,
            mode => mode,
        }
    }

    /// The options of a new request. In the arm of an `argus ab` run with
    /// Argus's features off, the notes are worked out and counted, not sent.
    fn options(&self) -> Options {
        let mut rules = self.rules.clone();
        for rule in RuleId::ALL {
            rules.set(rule, self.effective_mode(rule));
        }
        let mut options = Options {
            inject_context: self.inject_context,
            shorten_outputs: self.shorten_outputs,
            rules,
            context_budget: self.context_budget,
            pack_conversation_budget: self.pack_conversation_budget,
            working_map: self.working_map,
            profile_notes: self.profile_notes,
            table_notes: self.table_notes,
            duplicate_notes: self.duplicate_notes,
            ..Options::default()
        };
        if self.features_off() {
            let notes = [
                &mut options.working_map,
                &mut options.profile_notes,
                &mut options.table_notes,
                &mut options.duplicate_notes,
            ];
            for mode in notes.into_iter().filter(|m| **m != Trial::Off) {
                *mode = Trial::Shadow;
            }
        }
        options
    }

    /// The arm of an `argus ab` run with Argus's features off (variant
    /// `features`), which adds no note either: the arm has graph context, the
    /// rules and the enhancer all off. The arms of a `terse` or `batch` run keep
    /// the person's settings, so one who has only the enhancer off keeps the
    /// notes as set in both. Outside a run the switch changes the enhancer only.
    fn features_off(&self) -> bool {
        !self.ab_arm.is_empty() && !self.inject_context && !self.shorten_outputs && !self.enhance_prompts
    }

    /// Whether a new conversation gets the line that the setting `line` is
    /// about, and its arm when the setting is a test, whose coin is named
    /// `test`. `may`: one a line can be sent in at all, so every conversation
    /// of the test is in it from its first request. `key`: what its holdout arm
    /// was drawn with; its sub-agents share it and their arm. A line needs
    /// graph context and the prompt enhancer on: with either off, no new
    /// conversation is in the test.
    fn line_arm(&self, line: Trial, test: &str, may: bool, key: &str) -> (bool, Option<bool>) {
        match line {
            _ if !may || !self.inject_context || !self.enhance_prompts => (false, None),
            Trial::On => (true, None),
            Trial::Trial => {
                let arm = notes::coin(test, key);
                (arm, Some(arm))
            }
            Trial::Off | Trial::Shadow => (false, None),
        }
    }

    fn batch_arm(&self, may: bool, key: &str) -> (bool, Option<bool>) {
        self.line_arm(self.batch_reads, "batch reads", may, key)
    }

    fn focus_arm(&self, may: bool, key: &str) -> (bool, Option<bool>) {
        self.line_arm(self.focus_line, "focus line", may, key)
    }
}

#[derive(Default, Serialize, Deserialize)]
struct SavedState {
    #[serde(default)]
    repos: Vec<String>,
    #[serde(default)]
    settings: Option<Settings>,
    /// The defaults that `settings` were saved with, see [`DEFAULTS`].
    #[serde(default)]
    defaults: u32,
}

/// Counts the changes of a default. Every setting is written out in the file, so
/// one that nobody touched would keep an old default for ever: at the first start
/// after such a change it takes the new one, once.
///
/// 1 (0.5.0): `working_map` was `shadow`, which only counts.
const DEFAULTS: u32 = 1;

impl SavedState {
    fn with_new_defaults(mut self) -> SavedState {
        let settings = self.settings.as_mut().filter(|_| self.defaults < 1);
        if let Some(settings) = settings.filter(|s| s.working_map == Trial::Shadow) {
            settings.working_map = Settings::default().working_map;
        }
        self
    }
}

/// Read `daemon.json`. A missing file gives the defaults. A file that exists
/// but cannot be read or parsed also gives the default settings (the
/// repository list is kept when it can still be read), is copied to
/// `daemon.json.unreadable` so nothing is lost when it is next saved, and
/// gives the error to show.
fn load_saved(data_dir: &Path) -> (SavedState, Option<String>) {
    let path = data_dir.join("daemon.json");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (SavedState::default(), None),
        Err(e) => {
            return (
                SavedState::default(),
                Some(format!("{} could not be read: {e}", path.display())),
            )
        }
    };
    match serde_json::from_str::<SavedState>(&text) {
        Ok(saved) => (saved.with_new_defaults(), None),
        Err(e) => {
            let repos = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| serde_json::from_value::<Vec<String>>(v.get("repos")?.clone()).ok())
                .unwrap_or_default();
            let backup = data_dir.join("daemon.json.unreadable");
            let kept = std::fs::write(&backup, &text).is_ok();
            let error = format!(
                "{} could not be read ({e}); the default settings are in use until they are saved from this page{}",
                path.display(),
                if kept {
                    format!(". The file was copied to {}", backup.display())
                } else {
                    String::new()
                }
            );
            let saved = SavedState {
                repos,
                ..SavedState::default()
            };
            (saved, Some(error))
        }
    }
}

enum RepoState {
    Indexing,
    Ready(Box<argus_mcp::Server>),
    Failed(String),
}

impl RepoState {
    /// What an index leads to. One that panicked has failed as well: else its
    /// folder would count as being indexed for ever, and every run wait for it.
    fn after(index: impl FnOnce() -> Result<argus_mcp::Server>) -> RepoState {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(index)) {
            Ok(Ok(server)) => RepoState::Ready(Box::new(server)),
            Ok(Err(e)) => RepoState::Failed(format!("{e:#}")),
            Err(panic) => RepoState::Failed(format!("the index broke off: {}", panic_text(panic.as_ref()))),
        }
    }
}

struct Repo {
    root: PathBuf,
    state: Mutex<RepoState>,
    /// Folders searches would wade through, found when the repository is
    /// indexed (not on every status call).
    bulky: Mutex<Vec<argus_index::BulkyDir>>,
    /// Seconds the last index took (the first index of a worktree decides
    /// whether the first message waits for it).
    index_seconds: Mutex<Option<f64>>,
    /// The counts of the graph as last read, for a status call that arrives
    /// while a graph tool call or a request uses the graph.
    stats: Mutex<Vec<(String, i64)>>,
    /// Where the notes behind tool outputs are worked out for its graph.
    beside: Mutex<Option<Arc<Beside>>>,
}

impl Repo {
    /// The [`Beside`] of the graph `server` answers from: made with the first
    /// request that reads it, and again for another store of the folder.
    fn beside(&self, server: &argus_mcp::Server) -> Arc<Beside> {
        let store = server.shared_store();
        let mut beside = lock(&self.beside);
        match &*beside {
            Some(kept) if kept.is_of(&store) => kept.clone(),
            _ => beside.insert(Beside::new(store, server.root())).clone(),
        }
    }
}

/// What each rule did in a session, as stored in `UsageRecord.rule_stats`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct RuleTotals {
    by_rule: BTreeMap<String, RuleStats>,
    cohorts: BTreeMap<String, CohortStats>,
    condensed_upstream: u64,
}

impl RuleTotals {
    fn plus(&self, saved: &Saved) -> RuleTotals {
        let mut out = self.clone();
        for (id, stats) in &saved.by_rule {
            let slot = out.by_rule.entry(id.clone()).or_default();
            *slot = slot.plus(stats);
        }
        for (key, stats) in &saved.cohorts {
            let slot = out.cohorts.entry(key.clone()).or_default();
            *slot = slot.plus(stats);
        }
        out.condensed_upstream += saved.condensed_upstream as u64;
        out
    }
}

/// The cache monitor of a session, as stored in `UsageRecord.monitor`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct MonitorJson {
    prefix: PrefixStats,
    /// Requests sent again without their new rewrites after a refusal.
    raw_retries: u64,
    /// Responses after an idle gap whose cached tokens fell below half of the
    /// previous request's input, and the input tokens that were not cached
    /// because of it.
    cold_restarts: u64,
    cold_tokens: i64,
    /// Packs a holdout conversation would have added.
    contexts_would_add: u64,
    /// Model requests of the session.
    requests: u64,
    /// Each item's decision by hash, so a restarted daemon sends the same
    /// bytes for it and does not count it again.
    ledger: Ledger,
    /// The label of a session of Codex's background requests (`guardian`,
    /// `title`, `recap`, ...), fixed by its first request.
    background: Option<String>,
    /// Background requests by label, in this session.
    background_requests: BTreeMap<String, u64>,
    /// Packs added; follow-ups skipped as already known; packs skipped for
    /// the conversation budget; packs retired after the history was rewritten.
    packs_added: u64,
    packs_known: u64,
    packs_over_budget: u64,
    packs_retired: u64,
    /// Follow-ups skipped as larger than a follow-up may be (counted under
    /// `packs_over_budget` before this field existed).
    packs_too_large: u64,
    /// Placed in an arm at random: new while the holdout share was above 0,
    /// and not a background session. Only such sessions are compared.
    randomized: bool,
    /// The arm of the `argus ab` run the conversation started in, if any.
    ab_arm: Option<String>,
    /// Input tokens of the background requests (and requests for a
    /// compaction's summary) by label, in this session.
    background_input: BTreeMap<String, i64>,
    /// Cached input tokens of those requests by label, and how many requests
    /// of each label had their input (and cached input) counted: requests
    /// of older versions are in `background_requests` only.
    background_cached: BTreeMap<String, i64>,
    background_input_requests: BTreeMap<String, u64>,
    /// Input tokens counted together with their cached tokens, by label (less
    /// than `background_input` for a session that spans an upgrade).
    #[serde(default)]
    background_cached_basis: BTreeMap<String, i64>,
    /// Outputs of scripts Argus could not read (400 tokens or more), their
    /// tokens, and the tokens of all tool outputs decided (the base of a share).
    unread_script_outputs: u64,
    unread_script_tokens: u64,
    output_tokens_seen: u64,
    /// What `argus wrap` had shortened before Codex got it.
    wrapped: wrapped::Counts,
    /// Typed messages with a strong starting point declined for the limit of
    /// packs, and how many of them only because versions before 0.5.0 also
    /// counted the packs that a compaction had taken away.
    packs_at_limit: u64,
    packs_at_limit_live_would_add: u64,
    /// Typed messages first seen with no graph for their folder.
    packs_no_graph: u64,
    /// Guardian only: a short hash of the parent thread the reviewer worked
    /// for, and the measure of its requests' common prefixes with the previous
    /// request of the same parent (counts only).
    guardian_parent: Option<String>,
    guardian: crate::guardian::Stats,
    /// Tokens Argus removed from the requests of each background label.
    background_removed: BTreeMap<String, i64>,
    /// Set when the conversation's first request already had a history.
    copy: Option<CopyStart>,
    /// The share of new conversations held out when this one started (a copy
    /// or a sub-agent has its parent's): the chance its arm was drawn with. Missing in a
    /// record of an older version.
    share: Option<f64>,
    /// The same for a conversation, its copies and its sub-agents: 12
    /// characters of a hash of the key its holdout arm was drawn with.
    family: Option<String>,
    /// Messages the person typed in this conversation: none in the thread of
    /// an agent another one started. Missing in a record of an older version,
    /// whose ledger has one key per distinct message.
    typed_messages: Option<u64>,
    /// Tokens the prompt enhancer added to those messages, each once (see
    /// [`Saved::prompt_tokens`]). Missing in a record of an older version.
    prompt_tokens: Option<i64>,
    /// The conversation gets the line that asks to read several things in one
    /// step, and its arm in the test of that line; `None` outside the test.
    batch_reads: bool,
    batch_arm: Option<bool>,
    /// The same for the line against thinking about what is settled already.
    focus_line: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    focus_arm: Option<bool>,
    /// Batch lines, focus lines and working maps added, their tokens (each
    /// counted once), and the maps that were built and not sent.
    batch_lines: u64,
    focus_lines: u64,
    maps_added: u64,
    maps_would_add: u64,
    note_tokens: u64,
    /// What recorded profiles had to say to its messages about speed.
    profile_notes: ProfileNotes,
    /// The notes behind tool outputs: their counts, and each with what came of it.
    behind: BehindCounts,
    told: Vec<Told>,
    /// One entry per compaction, the newest [`notes::WINDOWS_KEPT`].
    windows: Vec<Window>,
    /// The reasoning the provider kept from the model.
    withheld: WithheldItems,
    /// The reasoning effort of its last request, "" when that named none.
    effort: String,
    /// The Argus version the conversation started with.
    version: Option<String>,
}

/// The first request of a conversation that started with a history: a copy of
/// another one (a fork, a side chat), or a thread Argus did not see start. How
/// much of it the provider had cached says whether the copy matched what Argus
/// sent for its parent.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct CopyStart {
    /// Leading items that went out as they did in the parent; 0 = no parent
    /// known whose items Argus had changed.
    from_parent: u64,
    /// Packs among them: the parent added them, not this conversation.
    packs: u64,
    input_tokens: i64,
    cached_tokens: i64,
}

/// What a later conversation is compared with to see whether it is a copy of
/// this one. Kept beside the conversation, whose own lock is held while its
/// request waits for a graph.
#[derive(Debug, Clone, Default)]
struct History {
    /// The input items of its last request.
    items: SentItems,
    /// How their hashes were taken ([`Ledger::without_ids`]).
    without_ids: bool,
    /// Counts up when an answer of a graph tool may be gone from it: the client
    /// took items out (a compaction, a rollback, an edit), or an answer never
    /// arrived.
    stretch: u64,
    /// The folder it works in, as its requests name it.
    cwd: Option<PathBuf>,
    /// What a copy and a sub-agent of it have from it besides.
    drawn: Drawn,
}

/// How it is known which folder a graph tool call is about.
#[derive(Clone, Copy, PartialEq)]
enum Found {
    /// The call names it, or its conversation works in it. Also where nobody says who asks.
    Sure,
    /// The conversation works above it, and named a file of it before.
    Named,
    /// It is the one last worked in, or the only one there is.
    Guessed,
}

/// Who makes a graph tool call, as far as somebody says so.
#[derive(Clone, Copy)]
struct Asker<'a> {
    /// The folder it is about: the one it names, else the one its conversation
    /// works in.
    folder: Option<&'a Path>,
    /// The folder the agent works in, for relative paths.
    cwd: Option<&'a Path>,
    /// See [`Daemon::mcp_asker`].
    by: Option<&'a str>,
    found: Found,
    /// See [`argus_mcp::Server::set_for_others`].
    for_others: bool,
}

/// The messages of one post to the graph tools: a batch has several.
fn messages(post: &Value) -> &[Value] {
    match post {
        Value::Array(batch) => batch,
        single => std::slice::from_ref(single),
    }
}

/// The arms of a conversation and what they were drawn with. One piece of work
/// has one of these: its copies and sub-agents take it over, whatever the
/// settings say when they start.
#[derive(Debug, Clone, Default)]
struct Drawn {
    holdout: bool,
    randomized: bool,
    /// The share held out when it started.
    share: Option<f64>,
    /// `None` for one recorded by an older version.
    family: Option<String>,
    batch_reads: bool,
    batch_arm: Option<bool>,
    focus_line: bool,
    focus_arm: Option<bool>,
}

impl Drawn {
    fn of(holdout: bool, monitor: &MonitorJson) -> Drawn {
        Drawn {
            holdout,
            randomized: monitor.randomized,
            share: monitor.share,
            family: monitor.family.clone(),
            batch_reads: monitor.batch_reads,
            batch_arm: monitor.batch_arm,
            focus_line: monitor.focus_line,
            focus_arm: monitor.focus_arm,
        }
    }
}

/// What a conversation's stored record had counted before this daemon
/// started: added to what the new session counts, so a restart continues the
/// counters instead of starting them from zero.
#[derive(Debug, Clone, Default)]
struct Carried {
    rules: RuleTotals,
    monitor: MonitorJson,
    pack_tokens: i64,
}

/// One tool definition of a request, for the fixed-prefix report.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ToolDef {
    /// As Codex names the tool in a call: its namespace, if any, then its name.
    name: String,
    group: String,
    /// The group is an MCP server (`mcp__` names).
    mcp: bool,
    tokens: usize,
    /// The name a script calls it by from code mode (`tools.<name>(...)`).
    code_mode_name: String,
}

/// The fixed part of a conversation's requests, counted once per distinct
/// instructions and tool list.
#[derive(Debug, Clone, Default)]
struct FixedPrefix {
    instructions_hash: String,
    instructions_tokens: usize,
    tools_hash: String,
    tools: Vec<ToolDef>,
}

/// A tool seen in the definitions since the daemon started.
#[derive(Debug, Clone, Default)]
struct ToolSeen {
    group: String,
    mcp: bool,
    tokens: usize,
    /// Requests whose definitions included it.
    requests_seen: u64,
    /// When a request last showed a call of it.
    last_called: Option<i64>,
}

/// One request of a conversation, kept in memory for `argus ab`.
#[derive(Debug, Clone, Default, Serialize)]
struct Trace {
    request: u64,
    /// The provider's status for the request as relayed.
    status: u16,
    /// Sent a second time without its new rewrites.
    retried: bool,
    /// The usage was found in the response.
    usage_found: bool,
    input_tokens: i64,
    cached_input_tokens: i64,
    output_tokens: i64,
    reasoning_tokens: i64,
    /// Tokens the proxy added to (packs, notes, the templates of typed
    /// requests) and removed from (replaced outputs) this request.
    proxy_added_tokens: i64,
    proxy_removed_tokens: i64,
    /// The largest tool outputs new in this request.
    largest_outputs: Vec<OutputFact>,
}

impl Trace {
    /// The trace as the API sends it: with the old key names
    /// (`lge_added_tokens`, `lge_removed_tokens`) too, for one release, so an
    /// older `ab` runner still reads them.
    fn to_json(&self) -> Value {
        let mut v = serde_json::to_value(self).unwrap_or(Value::Null);
        if let Value::Object(m) = &mut v {
            m.insert("lge_added_tokens".into(), json!(self.proxy_added_tokens));
            m.insert("lge_removed_tokens".into(), json!(self.proxy_removed_tokens));
        }
        v
    }
}

/// The last requests of the last conversations.
#[derive(Default)]
struct Traces {
    order: VecDeque<String>,
    by_conv: HashMap<String, VecDeque<Trace>>,
}

impl Traces {
    fn push(&mut self, key: &str, trace: Trace) {
        if !self.by_conv.contains_key(key) {
            if self.order.len() >= TRACE_CONVERSATIONS {
                if let Some(old) = self.order.pop_front() {
                    self.by_conv.remove(&old);
                }
            }
            self.order.push_back(key.to_string());
        }
        let list = self.by_conv.entry(key.to_string()).or_default();
        if list.len() >= TRACE_REQUESTS {
            list.pop_front();
        }
        list.push_back(trace);
    }
}

/// What the Codex of a conversation was told of the compaction limit.
#[derive(Clone, Copy)]
struct LimitTold {
    limit: u64,
    /// A list of models that went out since then (Unix seconds) has it.
    since: i64,
    /// So many answers have said so.
    times: u32,
}

/// One conversation as the proxy sees it.
struct Conv {
    key: String,
    session: Session,
    record: UsageRecord,
    repo: Option<PathBuf>,
    requests: u64,
    routed: bool,
    /// In the holdout arm: fixed when the conversation is first seen.
    holdout: bool,
    /// First seen with history in it: that history was forwarded unchanged,
    /// or as its parent sent it.
    copy: Option<CopyStart>,
    /// A conversation of Codex's background requests, by label: fixed when
    /// the conversation is first seen.
    background: Option<String>,
    /// Background requests by label.
    background_requests: BTreeMap<String, u64>,
    /// Their input tokens by label.
    background_input: BTreeMap<String, i64>,
    /// Their cached input tokens by label, and the requests that counted input.
    background_cached: BTreeMap<String, i64>,
    background_input_requests: BTreeMap<String, u64>,
    background_cached_basis: BTreeMap<String, i64>,
    /// Guardian: the hashed parent thread and the measure so far (carried
    /// from the stored record, then added to).
    guardian_parent: Option<String>,
    guardian: crate::guardian::Stats,
    background_removed: BTreeMap<String, i64>,
    /// The request waited for the graph to send a pack decided before a
    /// restart again (once per conversation).
    waited_for_graph: bool,
    carried: Carried,
    raw_retries: u64,
    /// Carried from the stored record, then added to.
    withheld: WithheldItems,
    /// What its Codex knows of the compaction limit, as far as Argus knows that.
    limit_told: Option<LimitTold>,
    /// The reasoning effort of the last request of the work.
    effort: String,
    cold_restarts: u64,
    cold_tokens: i64,
    last_response_at: Option<i64>,
    last_input_tokens: i64,
    fixed: FixedPrefix,
}

impl Conv {
    /// Start as a copy of the conversation `drawn` was drawn for: in its arm, and
    /// with its `decisions` unless everything went out there as the client has it.
    /// True when they were taken over.
    fn take_over(&mut self, drawn: Drawn, decisions: Option<Session>, shared: usize) -> bool {
        if self.requests > 0 || !self.session.decided_nothing() {
            return false;
        }
        let monitor = &mut self.carried.monitor;
        let randomized = monitor.randomized;
        if self.holdout != drawn.holdout && (randomized || !drawn.holdout) {
            self.holdout = drawn.holdout;
            self.record.mode = if drawn.holdout { "proxy-holdout" } else { "proxy" }.to_string();
        }
        // Its arm is as random as its parent's, and was drawn with it.
        monitor.randomized = randomized && drawn.randomized;
        monitor.share = drawn.share;
        // It is one piece of work with its parent, and has its lines.
        if drawn.family.is_some() {
            monitor.family = drawn.family;
        }
        monitor.batch_reads = drawn.batch_reads;
        monitor.batch_arm = drawn.batch_arm;
        monitor.focus_line = drawn.focus_line;
        monitor.focus_arm = drawn.focus_arm;
        let Some(decisions) = decisions else {
            return false;
        };
        self.session = decisions;
        self.copy = Some(CopyStart {
            from_parent: shared as u64,
            ..CopyStart::default()
        });
        true
    }

    fn monitor_json(&self) -> MonitorJson {
        let base = &self.carried.monitor;
        let prefix = &self.session.prefix;
        let saved = &self.session.saved;
        let mut windows = base.windows.clone();
        // A compaction since the restart ended the window before it.
        if let Some(last) = windows.last_mut().filter(|_| !self.session.windows().is_empty()) {
            last.closed = true;
        }
        windows.extend_from_slice(self.session.windows());
        windows.drain(..windows.len().saturating_sub(notes::WINDOWS_KEPT));
        let mut profile_notes = base.profile_notes.clone();
        profile_notes.add(&saved.profile_notes);
        let mut behind = base.behind.clone();
        behind.add(&saved.behind);
        MonitorJson {
            prefix: base.prefix.plus(prefix),
            raw_retries: self.raw_retries,
            cold_restarts: self.cold_restarts,
            cold_tokens: self.cold_tokens,
            contexts_would_add: base.contexts_would_add + self.session.saved.contexts_would_add as u64,
            requests: self.requests,
            ledger: self.session.ledger().clone(),
            background: self.background.clone(),
            background_requests: self.background_requests.clone(),
            packs_added: base.packs_added + saved.contexts_added as u64,
            packs_known: base.packs_known + saved.contexts_known as u64,
            packs_over_budget: base.packs_over_budget + saved.contexts_over_budget as u64,
            packs_retired: base.packs_retired + saved.contexts_retired as u64,
            packs_too_large: base.packs_too_large + saved.contexts_too_large as u64,
            randomized: base.randomized,
            ab_arm: base.ab_arm.clone(),
            background_input: self.background_input.clone(),
            background_cached: self.background_cached.clone(),
            background_input_requests: self.background_input_requests.clone(),
            background_cached_basis: self.background_cached_basis.clone(),
            unread_script_outputs: base.unread_script_outputs + saved.unread_script_outputs as u64,
            unread_script_tokens: base.unread_script_tokens + saved.unread_script_tokens,
            output_tokens_seen: base.output_tokens_seen + saved.output_tokens_seen,
            wrapped: base.wrapped.plus(&saved.wrapped),
            packs_at_limit: base.packs_at_limit + saved.contexts_at_limit as u64,
            packs_at_limit_live_would_add: base.packs_at_limit_live_would_add,
            packs_no_graph: base.packs_no_graph + saved.contexts_no_graph as u64,
            guardian_parent: self.guardian_parent.clone(),
            guardian: self.guardian.clone(),
            background_removed: self.background_removed.clone(),
            copy: self.copy.clone(),
            share: base.share,
            family: base.family.clone(),
            typed_messages: Some(base.typed_messages.unwrap_or(0) + saved.typed_messages as u64),
            prompt_tokens: Some(base.prompt_tokens.unwrap_or(0) + saved.prompt_tokens),
            batch_reads: base.batch_reads,
            batch_arm: base.batch_arm,
            batch_lines: base.batch_lines + saved.batch_lines as u64,
            focus_line: base.focus_line,
            focus_arm: base.focus_arm,
            focus_lines: base.focus_lines + saved.focus_lines as u64,
            maps_added: base.maps_added + saved.maps_added as u64,
            maps_would_add: base.maps_would_add + saved.maps_would_add as u64,
            note_tokens: base.note_tokens + saved.note_tokens as u64,
            profile_notes,
            behind,
            told: self.session.told().to_vec(),
            windows,
            withheld: self.withheld.clone(),
            effort: self.effort.clone(),
            version: base.version.clone(),
        }
    }

    /// Write the session's counts into the record.
    fn sync_record(&mut self) {
        self.record.pack_tokens = self.carried.pack_tokens + self.session.saved.context_tokens as i64;
        let rules = self.carried.rules.plus(&self.session.saved);
        self.record.rule_stats = serde_json::to_string(&rules).unwrap_or_default();
        self.record.monitor = serde_json::to_string(&self.monitor_json()).unwrap_or_default();
    }

    /// Count a cold restart: this request was sent more than
    /// [`COLD_GAP_SECONDS`] after the previous response ended (the time the
    /// model took to answer, and the tool's, is not idle time), the previous
    /// request had at least [`COLD_MIN_INPUT`] input tokens, and this
    /// response read less than half of that from the cache. The tokens
    /// counted are the previous input less what was cached. `request_at` is
    /// when the request arrived, `now` when its response ended.
    fn observe_response(&mut self, request_at: i64, now: i64, usage: &Usage) {
        if let Some(at) = self.last_response_at {
            let previous = self.last_input_tokens;
            if request_at - at > COLD_GAP_SECONDS
                && previous >= COLD_MIN_INPUT
                && usage.cached_input_tokens * 2 < previous
            {
                self.cold_restarts += 1;
                self.cold_tokens += (previous - usage.cached_input_tokens).max(0);
            }
        }
        self.last_response_at = Some(now);
        self.last_input_tokens = usage.input_tokens;
    }
}

impl Rewritten {
    /// It was sent without anything of Argus's after all: nothing is counted for that.
    fn unchanged(mut self) -> Rewritten {
        (self.changed, self.cause) = (false, None);
        (self.trace.proxy_added_tokens, self.trace.proxy_removed_tokens) = (0, 0);
        for output in &mut self.trace.largest_outputs {
            output.shortened = false;
        }
        self
    }
}

/// The result of rewriting one request.
struct Rewritten {
    /// What to forward.
    body: Vec<u8>,
    /// It differs from what the client sent (beyond decoding).
    changed: bool,
    /// Items first decided in this request that changed what is sent.
    new_changes: usize,
    /// Which request of its session it is.
    number: u64,
    /// The label of a background request of Codex, or of the request for a
    /// compaction's summary, for the log line and the counts by label.
    background: Option<String>,
    /// The cause of the cache break this request is, if it is one: the
    /// input its response did not read from the cache is counted under it.
    cause: Option<String>,
    /// The requests the enhancer rewrote for the first time, as sent: taken
    /// off the page again when the provider refuses the request.
    new_prompts: Vec<String>,
    /// The request's reasoning effort was lowered (in this request or an
    /// earlier one): a refusal falls back to the client's effort.
    effort_changed: bool,
    /// The conversation's record when this request decided its effort or a
    /// note, to store at once: a restart before the first usage keeps the
    /// decision.
    decided_record: Option<UsageRecord>,
    conv: Arc<Mutex<Conv>>,
    /// The thread whose work it is: an agent works for the one that somebody began, and what
    /// Codex reads for its memories is nobody's.
    root: Option<String>,
    /// When the request arrived, for the idle time before it.
    request_at: i64,
    /// Guardian only: the parent thread, the request's place in the parent's
    /// table and its comparison with the previous sibling, completed with the
    /// response's usage.
    guardian: Option<GuardianPending>,
    /// The window after a compaction this request is in: its usage counts there.
    window: Option<u64>,
    /// It is the first one after a compaction: its length is what that left.
    after_compaction: bool,
    /// The trace of this request, completed with the response's numbers. It
    /// travels with the request: Codex may send the next request of the same
    /// conversation before this response has been fully relayed.
    trace: Trace,
}

pub struct Daemon {
    /// Itself, for a thread that outlives the call it was started in.
    me: Weak<Daemon>,
    pub cfg: Config,
    /// The client towards the provider: the system's certificates and proxy.
    agent: argus_providers::outbound::Client,
    usage: Store,
    repos: Mutex<BTreeMap<PathBuf, Arc<Repo>>>,
    convs: Mutex<HashMap<String, Arc<Mutex<Conv>>>>,
    /// The last request of each conversation someone works in, by its key.
    /// Never held while another lock is taken.
    histories: Mutex<HashMap<String, History>>,
    settings: Mutex<Settings>,
    /// Why `daemon.json` could not be read, until the settings are saved.
    settings_error: Mutex<Option<String>>,
    last_repo: Mutex<Option<PathBuf>>,
    /// The working folder of the newest request of a conversation someone
    /// works in (not one of Codex's background requests), whether or not its
    /// graph is ready: the folder the graph tools answer for when the client
    /// does not say who asks.
    last_cwd: Mutex<Option<PathBuf>>,
    /// The folder a conversation, or a session of the graph tools that does not
    /// say which one asks, last named a file of by its absolute path: later
    /// calls are answered from that folder's graph while no graph holds the
    /// folder they are made in, and it lies below that one.
    mcp_folders: Mutex<HashMap<String, PathBuf>>,
    /// The newest graph tool calls: tool, seconds, outcome. For the status page.
    mcp_calls: Mutex<VecDeque<Value>>,
    /// Where Codex cuts an output, by its settings and its list of models.
    codex_limit: CodexLimit,
    /// The last list of models that went to Codex since the start.
    models: Mutex<Option<models::Sent>>,
    /// The compaction limit, and since when it is set, as far as this process knows.
    limit_since: Mutex<(u64, i64)>,
    /// The most that a compaction left of a conversation lately, and when (Unix seconds).
    left: Mutex<(u64, i64)>,
    /// What each thread used since the start of Argus, with its compactions and its agents.
    used: Mutex<HashMap<String, Tokens>>,
    /// The prompt templates, read again from `<data dir>/prompts` at most
    /// every [`TEMPLATES_FRESH`].
    templates: Mutex<Option<(Instant, Arc<crate::enhance::Templates>)>>,
    /// The newest typed requests the prompt enhancer rewrote, newest last.
    prompts: Mutex<std::collections::VecDeque<Value>>,
    /// Tool name -> what was seen of it since start, for the fixed-prefix report.
    tools: Mutex<BTreeMap<String, ToolSeen>>,
    /// Tokens of the instructions of the latest request.
    instructions_tokens: AtomicU64,
    traces: Mutex<Traces>,
    /// Responses recorded since start, for the periodic rule check.
    recorded: AtomicU64,
    /// Seconds added to the system clock (tests).
    clock_offset: AtomicI64,
    started: Instant,
    /// The same moment as unix seconds: what the live counts are since.
    started_unix: i64,
    /// The graph folders on disk with their sizes, read at most once a minute
    /// (a status call every 3 seconds must not walk them).
    graph_sizes: Mutex<Option<(Instant, Vec<crate::graphs::GraphDir>)>>,
    /// The last guardian request of each parent (hashes only), for the
    /// common-prefix measure.
    guardian_prev: Mutex<crate::guardian::Table>,
    /// The compaction what-if: (signature of the rollouts it was made from, when, answer).
    compact_cache: Mutex<Option<(String, Instant, Value)>>,
    /// The checkpoint-trim what-if, cached the same way.
    trim_cache: Mutex<Option<(String, Instant, Value)>>,
    /// The proof of the status: (what it was made for, when by this daemon's
    /// clock, the answer).
    proof_cache: Mutex<Option<(String, i64, Value)>>,
    /// The recorded profiles, also in the usage store.
    profiles: Profiles,
    /// The desktop app's Projects API and its caches (no database).
    projects: argus_projects::Projects,
    board: argus_board::Board,
    chats: argus_chat::Chats,
    reviewer: argus_agent::Reviewer,
    /// How Codex is set up, as last read ([`Config::codex_setup`]).
    codex_setup: Mutex<Option<(Instant, CodexSetup)>>,
    providers: argus_providers::Providers,
    /// The open-weight models that run on this computer.
    local_models: Arc<argus_local::Local>,
    /// The skills on this computer, and what the person decided about them.
    skills: Option<Arc<argus_skills::Registry>>,
    /// The team workspaces and their link to other computers, made at the first need.
    team: team::TeamSide,
    /// The user's agent in those workspaces. Its worker starts with the team.
    mate: mate::MateSide,
    /// Where the daemon listens, once it does.
    bound: OnceLock<std::net::SocketAddr>,
    /// The socket of [`bind`], from there to [`run`].
    socket: Mutex<Option<std::net::TcpListener>>,
}

/// A poisoned lock means another request panicked; its data is still the best there is.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The JSON of a request's body; null when there is none. A body that is too
/// long or broken is said to be that: read in part, it would look like one
/// that leaves something out.
fn read_json(body: impl Read) -> Result<Value> {
    let mut bytes = Vec::new();
    body.take(API_BODY as u64 + 1)
        .read_to_end(&mut bytes)
        .context("the body could not be read to its end")?;
    if bytes.len() > API_BODY {
        bail!("the body is longer than {API_BODY} bytes, the most that is read");
    }
    if bytes.trim_ascii().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&bytes).context("the body is not valid JSON")
}

/// The lock when nobody holds it (a poisoned one too), else `None`.
fn lock_now<T>(m: &Mutex<T>) -> Option<MutexGuard<'_, T>> {
    match m.try_lock() {
        Ok(guard) => Some(guard),
        Err(std::sync::TryLockError::Poisoned(e)) => Some(e.into_inner()),
        Err(std::sync::TryLockError::WouldBlock) => None,
    }
}

/// The lock, waited for at most `limit`.
fn lock_within<T>(m: &Mutex<T>, limit: Duration) -> Option<MutexGuard<'_, T>> {
    let deadline = Instant::now() + limit;
    loop {
        if let Some(guard) = lock_now(m) {
            return Some(guard);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// What a panic said, for a log line.
fn panic_text(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "no message".to_string())
}

fn header(name: &str, value: &str) -> Option<Header> {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).ok()
}

/// True for a folder that is not a repository itself but holds git
/// repositories as direct children (a Codex worktree task, a workspace
/// folder). Never a home folder, the file system's root, or the agent's own
/// home (`~/.codex`) itself.
fn holds_repositories(dir: &Path, codex_home: Option<&Path>) -> bool {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if dir.parent().is_none()
        || home.as_deref() == Some(dir)
        || codex_home == Some(dir)
        || codex_home.is_some_and(|h| dir == h.join("worktrees"))
        || dir.components().count() < 3
    {
        return false;
    }
    // A Codex worktree task always; elsewhere a small folder of a few
    // repositories, never one right under the home folder (`~/Documents`).
    let worktree_task = codex_home.is_some_and(|h| dir.parent() == Some(h.join("worktrees").as_path()));
    if !worktree_task && home.is_some_and(|h| dir.parent() == Some(h.as_path())) {
        return false;
    }
    let entries: Vec<std::fs::DirEntry> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .take(101)
        .collect();
    let repos = entries
        .iter()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()) && e.path().join(".git").exists())
        .count();
    repos > 0 && (worktree_task || (repos <= 10 && entries.len() <= 100))
}

/// How many facts are stored in a graph before it is let go.
const TOLD_AT_ONCE: usize = 20;

/// Store the facts of one checkout's graph in another's, when both are ready.
/// Only one of them is held at a time.
fn tell(from: &Repo, to: &Repo) -> Result<()> {
    let facts = match &*lock(&from.state) {
        RepoState::Ready(server) => argus_memory::facts_to_share(server.store())?,
        _ => return Ok(()),
    };
    // Each fact is looked for first, so a few hundred take seconds: a request that comes
    // meanwhile gets the graph in between.
    for some in facts.chunks(TOLD_AT_ONCE) {
        match &*lock(&to.state) {
            RepoState::Ready(server) => server.learn(some)?,
            _ => return Ok(()),
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// A new MCP session id: unique in this process, not guessable from the last.
fn new_session_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(NEXT.fetch_add(1, Ordering::Relaxed));
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    format!("argus-{:016x}", h.finish())
}

fn respond_json(request: Request, status: u16, body: &Value) {
    let mut response = Response::from_string(body.to_string()).with_status_code(status);
    if let Some(h) = header("Content-Type", "application/json") {
        response = response.with_header(h);
    }
    let _ = request.respond(response);
}

/// Headers that belong to one hop and are never forwarded.
fn hop_by_hop(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "host"
            | "content-length"
            | "expect"
    )
}

/// When Codex began the thread with this id, in Unix seconds: an id begins with its time (UUIDv7).
fn begun_at(id: &str) -> Option<i64> {
    let is_v7 = id.len() == 36 && id.get(8..9) == Some("-") && id.get(13..15) == Some("-7");
    let millis = is_v7.then(|| format!("{}{}", &id[..8], &id[9..13]))?;
    Some(i64::from_str_radix(&millis, 16).ok()? / 1000)
}

/// True for a request with a ChatGPT login: it names its account, one with an
/// API key does not.
fn is_chatgpt_login(headers: &[(String, String)]) -> bool {
    headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("chatgpt-account-id"))
}

/// How long the provider may say nothing in a stream of events before the
/// client is asked for with [`STILL_THERE`].
const SILENCE: Duration = Duration::from_millis(500);

/// A comment in a stream of events, which its reader passes over
/// (<https://html.spec.whatwg.org/multipage/server-sent-events.html>). Writing
/// it fails when nobody reads any more.
const STILL_THERE: &[u8] = b":\n\n";

/// True when the bytes sent so far, which end in `last`, end with an event: a
/// comment may stand there. In the middle of one it would break its line.
fn ends_an_event(last: &[u8]) -> bool {
    last.is_empty() || last.ends_with(b"\n\n") || last.ends_with(b"\r\n\r\n")
}

/// Write one chunk of a chunked body. No bytes are no chunk: an empty one ends
/// the body.
fn write_chunk(to: &mut impl Write, bytes: &[u8]) -> std::io::Result<()> {
    if bytes.is_empty() {
        return Ok(());
    }
    write!(to, "{:x}\r\n", bytes.len())?;
    to.write_all(bytes)?;
    to.write_all(b"\r\n")?;
    to.flush()
}

/// What the log says when the provider kept `items` more reasoning items from
/// the model because the history before them had changed. That can be Argus's own
/// doing where it `rewrites` the conversation, or did; elsewhere there is nothing to say.
fn history_changed(items: usize, rewrites: bool, breaks: &PrefixStats) -> Option<String> {
    let (argus, codex) = (breaks.proxy_breaks, breaks.client_breaks);
    let items = match items {
        0 => return None,
        1 => "a reasoning item".to_string(),
        n => format!("{n} reasoning items"),
    };
    (rewrites || argus > 0).then(|| {
        format!(
            "the provider kept {items} from the model, because something earlier in the conversation had changed. \
             Requests with such a change so far: {argus} by Argus, {codex} by Codex"
        )
    })
}

/// `/v1/responses?x=1` -> (`/v1/responses`, `x=1`).
fn split_url(url: &str) -> (&str, &str) {
    url.split_once('?').unwrap_or((url, ""))
}

fn query_value(query: &str, key: &str) -> Option<String> {
    query
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| percent_decode(v))
}

fn percent_decode(s: &str) -> String {
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match (
            bytes[i],
            bytes.get(i + 1).copied().and_then(hex),
            bytes.get(i + 2).copied().and_then(hex),
        ) {
            (b'%', Some(high), Some(low)) => {
                out.push(high * 16 + low);
                i += 3;
            }
            (b'+', _, _) => {
                out.push(b' ');
                i += 1;
            }
            (b, _, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

/// What `/health` answers: alive, which program, its version, and where its
/// API is. `ok` stays the first key (the install script looks for `"ok":true`);
/// a client that finds no `api` talks to a daemon from before the rename and
/// uses `/lge/api`.
fn health() -> Value {
    let api = argus_core::names::API_PREFIX.trim_end_matches('/');
    json!({ "ok": true, "name": argus_core::names::BIN, "version": env!("CARGO_PKG_VERSION"), "api": api })
}

/// The conversation of `sessions/<id>/requests`, the API path after its
/// prefix (`/argus/api/` or `/lge/api/`).
fn trace_id(path: &str) -> Option<&str> {
    path.strip_prefix("sessions/")?
        .strip_suffix("/requests")
        .filter(|id| !id.is_empty() && !id.contains('/'))
}

/// 0 = the repository is one service; 1 = each top-level folder that has its
/// own manifest is a service (a monorepo).
fn guess_service_depth(root: &Path) -> usize {
    const MANIFESTS: [&str; 6] = [
        "package.json",
        "pyproject.toml",
        "requirements.txt",
        "setup.py",
        "Cargo.toml",
        "go.mod",
    ];
    let with_manifest = std::fs::read_dir(root)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.path())
                .filter(|dir| dir.is_dir() && MANIFESTS.iter().any(|m| dir.join(m).exists()))
                .filter(|dir| !argus_index::is_in_other_checkout(root, dir))
                .count()
        })
        .unwrap_or(0);
    usize::from(with_manifest >= 2)
}

/// Where a conversation falls between 0 and 1, from the first 16 hex
/// characters of the content hash of `key`. The same key always falls in the
/// same place.
fn holdout_bucket(key: &str) -> f64 {
    let hash = content_hash(key.as_bytes());
    let n = u64::from_str_radix(&hash[..16], 16).unwrap_or(0);
    n as f64 / 18_446_744_073_709_551_616.0
}

/// True when the conversation keyed `key` is in the holdout arm.
fn in_holdout(share: f64, key: &str) -> bool {
    share >= 1.0 || (share > 0.0 && holdout_bucket(key) < share)
}

/// `YYYY-MM-DD` (UTC) of a unix time.
fn date_of(unix: i64) -> String {
    let z = unix.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Codex's namespace for its own tools (codex-rs/protocol/src/tool_name.rs).
const CODEX_NAMESPACE: &str = "functions";

/// The group of a tool namespace: Codex's own (`functions`) is `built-in`;
/// an MCP server's (`mcp__server__`, or `mcp__server` in newer versions;
/// codex-rs/codex-mcp/src/tools.rs) is the server's name; any other namespace
/// is its own name.
fn namespace_group(namespace: &str) -> (String, bool) {
    if namespace.is_empty() || namespace == CODEX_NAMESPACE {
        return ("built-in".to_string(), false);
    }
    match namespace.strip_prefix("mcp__") {
        Some(rest) => (rest.trim_end_matches("__").to_string(), true),
        None => (namespace.trim_end_matches("__").to_string(), false),
    }
}

/// The name a tool has inside a code-mode script, as Codex builds it
/// (codex-rs/tools/src/code_mode.rs): the bare name for a tool without a
/// namespace or in the default one, else the namespace and the name joined
/// directly when the namespace ends with `_` or the name starts with `_`, and
/// with `__` between them otherwise.
fn code_mode_name(namespace: &str, name: &str) -> String {
    if namespace.is_empty() || namespace == CODEX_NAMESPACE {
        name.to_string()
    } else if namespace.ends_with('_') || name.starts_with('_') {
        format!("{namespace}{name}")
    } else {
        format!("{namespace}__{name}")
    }
}

/// The group of a tool defined without a namespace: a flat MCP name
/// (`mcp__server__tool`, Codex's older form) is grouped by the part before
/// the last `__`, without `mcp__`; any other name is `built-in`.
fn tool_group(name: &str) -> (String, bool) {
    match name.rsplit_once("__") {
        Some((head, _)) if !head.is_empty() => match head.strip_prefix("mcp__") {
            Some(server) => (server.to_string(), true),
            None if head == "mcp" => ("mcp".to_string(), true),
            None => (head.to_string(), false),
        },
        _ => ("built-in".to_string(), false),
    }
}

/// The tool definitions of a request: its `tools` field and the `tools` of
/// any `additional_tools` input item (where Codex puts them in its lite
/// request form; codex-rs/core/src/client.rs). A namespace entry is split into
/// its tools, each named as a call names it (`namespace` + `name`). Each tool
/// is counted by the tokens of its own definition.
fn tool_defs(body: &Value) -> Vec<ToolDef> {
    let mut entries: Vec<&Value> = body
        .get("tools")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    for item in body.get("input").and_then(Value::as_array).into_iter().flatten() {
        if item.get("type").and_then(Value::as_str) == Some("additional_tools") {
            entries.extend(item.get("tools").and_then(Value::as_array).into_iter().flatten());
        }
    }
    let name_of = |v: &Value| -> String {
        v.get("name")
            .and_then(Value::as_str)
            .or_else(|| v.get("type").and_then(Value::as_str))
            .unwrap_or("")
            .to_string()
    };
    let tokens = |v: &Value| argus_retrieve::budget::count(&v.to_string());
    let mut out = Vec::new();
    for entry in entries {
        if entry.get("type").and_then(Value::as_str) == Some("namespace") {
            let namespace = entry.get("name").and_then(Value::as_str).unwrap_or("");
            let (group, mcp) = namespace_group(namespace);
            for tool in entry.get("tools").and_then(Value::as_array).into_iter().flatten() {
                let name = name_of(tool);
                out.push(ToolDef {
                    code_mode_name: code_mode_name(namespace, &name),
                    name: if namespace == CODEX_NAMESPACE {
                        name
                    } else {
                        format!("{namespace}{name}")
                    },
                    group: group.clone(),
                    mcp,
                    tokens: tokens(tool),
                });
            }
        } else {
            let name = name_of(entry);
            let (group, mcp) = tool_group(&name);
            out.push(ToolDef {
                code_mode_name: name.clone(),
                name,
                group,
                mcp,
                tokens: tokens(entry),
            });
        }
    }
    out
}

/// The content hash of a request's tool definitions, to count them only when
/// they change; [`tool_defs`] reads them.
fn tools_hash(body: &Value) -> String {
    let mut bytes = body.get("tools").map(Value::to_string).unwrap_or_default().into_bytes();
    for item in body.get("input").and_then(Value::as_array).into_iter().flatten() {
        if item.get("type").and_then(Value::as_str) == Some("additional_tools") {
            bytes.extend_from_slice(item.get("tools").map(Value::to_string).unwrap_or_default().as_bytes());
        }
    }
    content_hash(&bytes)
}

/// The request's base instructions: its `instructions` field, or, as newer
/// Codex versions send them, the developer message that opens `input` (after
/// any `additional_tools` item; codex-rs/core/src/client.rs).
fn instructions_text(body: &Value) -> String {
    if let Some(text) = body.get("instructions").and_then(Value::as_str) {
        return text.to_string();
    }
    let first = body.get("input").and_then(Value::as_array).and_then(|items| {
        items
            .iter()
            .find(|i| i.get("type").and_then(Value::as_str) != Some("additional_tools"))
    });
    match first {
        Some(item)
            if item.get("type").and_then(Value::as_str) == Some("message")
                && item.get("role").and_then(Value::as_str) == Some("developer") =>
        {
            item.get("content").map(Value::to_string).unwrap_or_default()
        }
        _ => String::new(),
    }
}

/// A guardian request's measure, waiting for its response.
#[derive(Debug, Clone)]
struct GuardianPending {
    parent: String,
    seq: u64,
    observation: Option<crate::guardian::Observation>,
}

/// What a request's headers say about where it comes from, for
/// [`background_label`].
#[derive(Debug, Clone, Default)]
struct Origin {
    /// The `x-openai-subagent` header.
    subagent: Option<String>,
    /// The `x-codex-turn-metadata` header.
    turn_metadata: Option<String>,
    /// The `x-codex-parent-thread-id` header: the thread a reviewer works for.
    parent_thread: Option<String>,
    /// The `session-id` header.
    session_id: Option<String>,
}

/// The thread the history of a request was copied from, when Codex names one:
/// a fork says so, and an agent that started with the history of another names
/// that one as its parent.
fn copied_thread(origin: &Origin, body: &Value) -> Option<String> {
    let named = |field| crate::responses::turn_metadata_field(origin.turn_metadata.as_deref(), body, field);
    named("forked_from_thread_id")
        .or_else(|| named("parent_thread_id"))
        .or_else(|| origin.parent_thread.clone())
}

/// The label under which requests for a compaction's summary are counted.
const COMPACTION_LABEL: &str = "compaction";

/// True when a conversation with this background label can have the history of another one:
/// one that somebody works in, or an app's own prompt in a copy of it.
fn may_be_a_copy(background: Option<&str>) -> bool {
    background.is_none_or(|label| label == argus_usage::SAMPLE)
}

/// The record mode of a conversation of Codex's background requests (an
/// approval review, a review, a title, a recap, a memory consolidation): its
/// rules apply as usual, it gets no pack, it is never held out, and it is
/// left out of the holdout comparison and the before-and-after numbers.
const BACKGROUND_MODE: &str = "proxy-background";

/// Rows of the session table: the newest sessions of the user's, and the
/// newest of Codex's background ones.
const ORDINARY_ROWS: usize = 50;
const BACKGROUND_ROWS: usize = 10;

/// A proxy conversation's record (`proxy`, `proxy-holdout` or `proxy-background`).
fn is_proxy_mode(mode: &str) -> bool {
    mode == "proxy" || mode == "proxy-holdout" || mode == BACKGROUND_MODE
}

/// A session whose requests re-send this many input tokens on average, over at
/// least [`LONG_SESSION_REQUESTS`] requests, is named in the page's note.
const LONG_SESSION_MEAN_INPUT: i64 = 150_000;
const LONG_SESSION_REQUESTS: u64 = 50;

/// What each rule did over `records`, counting a record for a rule only when
/// it started at or after the rule's `since` time. Also gives, per rule, the
/// start of the earliest record that judged an item of it.
fn rule_totals(
    records: &[UsageRecord],
    since: &BTreeMap<String, i64>,
) -> (BTreeMap<String, RuleStats>, BTreeMap<String, i64>) {
    let mut totals: BTreeMap<String, RuleStats> = BTreeMap::new();
    let mut earliest: BTreeMap<String, i64> = BTreeMap::new();
    for r in records.iter().filter(|r| is_proxy_mode(&r.mode)) {
        let Ok(stats) = serde_json::from_str::<RuleTotals>(&r.rule_stats) else {
            continue;
        };
        for (id, s) in stats.by_rule {
            if r.started_at < since.get(&id).copied().unwrap_or(i64::MIN) {
                continue;
            }
            if s.judged > 0 {
                let e = earliest.entry(id.clone()).or_insert(r.started_at);
                *e = (*e).min(r.started_at);
            }
            let slot = totals.entry(id).or_default();
            *slot = slot.plus(&s);
        }
    }
    (totals, earliest)
}

/// The skeleton cohorts over `records`.
fn cohort_totals(records: &[UsageRecord]) -> BTreeMap<String, CohortStats> {
    let mut out: BTreeMap<String, CohortStats> = BTreeMap::new();
    for r in records.iter().filter(|r| is_proxy_mode(&r.mode)) {
        if let Ok(stats) = serde_json::from_str::<RuleTotals>(&r.rule_stats) {
            for (key, c) in stats.cohorts {
                let slot = out.entry(key).or_default();
                *slot = slot.plus(&c);
            }
        }
    }
    out
}

/// A judged rule's verdict: `healthy` below [`HEALTHY_BELOW`], demotion due
/// above [`DEMOTE_ABOVE`], once at least [`MIN_JUDGED`] items were judged.
fn rule_rate(stats: &RuleStats) -> (Option<f64>, bool, bool) {
    let rate = stats.recovery_rate();
    let judged = stats.judged >= MIN_JUDGED;
    let healthy = judged && rate.is_some_and(|r| r < HEALTHY_BELOW);
    let demote = judged && rate.is_some_and(|r| r > DEMOTE_ABOVE);
    (rate, healthy, demote)
}

/// The rules to demote now: in `on`, not demoted yet, and over the
/// threshold. Each with the reason shown on the page.
fn due_demotions(settings: &Settings, records: &[UsageRecord]) -> Vec<(String, String)> {
    let (totals, earliest) = rule_totals(records, &settings.rule_since);
    let mut out = Vec::new();
    for rule in RuleId::ALL {
        let id = rule.as_str();
        if settings.rules.get(rule) != Mode::On || settings.demoted.contains_key(id) {
            continue;
        }
        let Some(stats) = totals.get(id) else { continue };
        let (rate, _, demote) = rule_rate(stats);
        if !demote {
            continue;
        }
        let since = earliest.get(id).copied().unwrap_or_default();
        out.push((
            id.to_string(),
            format!(
                "recovery {:.1}% over {} items since {}",
                rate.unwrap_or(0.0) * 100.0,
                stats.judged,
                date_of(since)
            ),
        ));
    }
    out
}

/// The start of the local day `now` falls in: where the newest day of the usage
/// series starts, so that "today" is the same day here and in the app's chart.
fn day_start(now: i64) -> i64 {
    let series = argus_projects::usage_series(&[], "7d", now).unwrap_or_default();
    let newest = series["buckets"].as_array().and_then(|days| days.last());
    newest
        .and_then(|day| day["t"].as_i64())
        .unwrap_or_else(|| now - now.rem_euclid(86_400))
}

/// Input tokens per model request of a session; 0 before its first request.
fn mean_input(r: &UsageRecord, requests: u64) -> i64 {
    if requests == 0 {
        0
    } else {
        r.input_tokens / requests as i64
    }
}

/// Labels that are counted per request and never form a session of their
/// own: the request for a compaction's summary belongs to its conversation.
const REQUEST_ONLY_LABELS: [&str; 1] = [COMPACTION_LABEL];

/// Stored sessions of Codex's background requests that a version before
/// v0.0.3 recorded as ordinary ones (mode `proxy` or `proxy-holdout`, no
/// label), told by what the record keeps ([`argus_usage::background_record`]),
/// get mode [`BACKGROUND_MODE`] and their label here, in memory only, and
/// count their stored requests under that label. Nothing is written: the
/// same records always give the same page. The monitor JSON is patched as
/// JSON, so a key it lacks (a request count, the pack counts) stays missing.
fn classify_stored(records: &mut [UsageRecord]) {
    for r in records
        .iter_mut()
        .filter(|r| r.mode == "proxy" || r.mode == "proxy-holdout")
    {
        let mut m: Value = serde_json::from_str(&r.monitor).unwrap_or_else(|_| json!({}));
        if !m.is_object() {
            m = json!({});
        }
        if m.get("background").is_some_and(|b| !b.is_null()) {
            continue;
        }
        let counted = m
            .get("background_requests")
            .and_then(Value::as_object)
            .is_some_and(|o| !o.is_empty());
        let Some(label) = argus_usage::background_record(&r.model, &r.task, counted) else {
            continue;
        };
        r.mode = BACKGROUND_MODE.to_string();
        m["background"] = json!(label);
        if !counted {
            if let Some(n) = m.get("requests").and_then(Value::as_u64) {
                m["background_requests"] = json!({ label: n });
            }
        }
        r.monitor = m.to_string();
    }
}

/// A stored record of v0.0.5 has input by label but no count of the requests
/// that counted it: seed the count from the requests by label, so requests
/// added by this daemon continue it instead of replacing it.
fn seed_background_counts(monitor: &mut MonitorJson) {
    for label in monitor.background_input.keys() {
        let seeded = monitor.background_requests.get(label).copied().unwrap_or(0);
        monitor.background_input_requests.entry(label.clone()).or_insert(seeded);
    }
}

/// Codex's background requests by label: the sessions that were background
/// sessions (their tokens included), every background request, in such
/// sessions or in others, and the input tokens of those requests. A label
/// that never forms a session (a compaction's summary) has `sessions` null.
fn background_totals(records: &[UsageRecord]) -> Vec<Value> {
    #[derive(Default)]
    struct Label {
        sessions: u64,
        requests: u64,
        /// Input tokens of its sessions.
        input: i64,
        /// Input tokens of its requests, and the requests that counted them.
        request_input: i64,
        counted_requests: u64,
        /// Cached tokens of those requests, over the input tokens they were
        /// counted for (`cached_basis`): older records have no cached count.
        cached: i64,
        cached_basis: i64,
        /// Tokens Argus removed from its requests.
        removed: i64,
    }
    let mut by_label: BTreeMap<String, Label> = BTreeMap::new();
    for r in records.iter().filter(|r| is_proxy_mode(&r.mode)) {
        let m: MonitorJson = serde_json::from_str(&r.monitor).unwrap_or_default();
        let session_label = m.background.as_ref().filter(|_| r.mode == BACKGROUND_MODE);
        if let Some(label) = session_label {
            let slot = by_label.entry(label.clone()).or_default();
            slot.sessions += 1;
            slot.input += r.input_tokens;
        }
        for (label, n) in &m.background_requests {
            by_label.entry(label.clone()).or_default().requests += n;
        }
        // Input of the requests by label: counted per request since v0.0.5; a
        // background session recorded before has its own input (and cached
        // input), for all its requests.
        let mut by_request = m.background_input.clone();
        let mut cached = m.background_cached.clone();
        let mut counted = m.background_input_requests.clone();
        if let Some(label) = session_label.filter(|l| !by_request.contains_key(*l)) {
            by_request.insert(label.clone(), r.input_tokens);
            cached.insert(label.clone(), r.cached_input_tokens);
            counted.insert(label.clone(), m.background_requests.get(label).copied().unwrap_or(0));
        }
        // A background session's own total covers requests counted before an
        // upgrade too: take the larger.
        let mut removed = m.background_removed.clone();
        if let Some(label) = session_label {
            let e = removed.entry(label.clone()).or_insert(0);
            *e = (*e).max(r.removed_tokens_sent);
        }
        for (label, n) in removed {
            by_label.entry(label).or_default().removed += n;
        }
        for (label, input) in by_request {
            let slot = by_label.entry(label.clone()).or_default();
            slot.request_input += input;
            // v0.0.5 counted input for every request without counting them.
            let n = counted
                .get(&label)
                .copied()
                .unwrap_or_else(|| m.background_requests.get(&label).copied().unwrap_or(0));
            slot.counted_requests += n;
            if let Some(c) = cached.get(&label) {
                slot.cached += c;
                slot.cached_basis += m.background_cached_basis.get(&label).copied().unwrap_or(input);
            }
        }
    }
    by_label
        .into_iter()
        .map(|(label, l)| {
            let sessions = (!REQUEST_ONLY_LABELS.contains(&label.as_str())).then_some(l.sessions);
            let counted_any = l.request_input > 0 || l.counted_requests > 0;
            json!({ "label": label, "sessions": sessions, "requests": l.requests, "input_tokens": l.input,
                    "request_input_tokens": l.request_input,
                    // How many requests the input is counted for: fewer than `requests` for
                    // records of versions before v0.0.5, which stored none by label.
                    "input_counted_requests": if counted_any { l.counted_requests } else { 0 },
                    "cached_tokens": (l.cached_basis > 0).then_some(l.cached),
                    "uncached_tokens": (l.cached_basis > 0).then_some(l.cached_basis - l.cached),
                    "cached_basis_tokens": l.cached_basis,
                    "removed_tokens": l.removed })
        })
        .collect()
}

/// The approval reviewer's sessions and requests as the page's guardian line
/// reports them: its sessions are reviewer threads (a fork or a replaced trunk
/// each), not approvals, and its requests include resampled denials and
/// retries. With the parent threads the requests belong to, and the measure
/// of how much of each request's start the previous request of its parent
/// shares ([`crate::guardian`]); an upper bound, and a measurement only.
fn guardian_totals(records: &[UsageRecord]) -> Value {
    use std::collections::BTreeSet;
    let mut stats = crate::guardian::Stats::default();
    let mut parents: BTreeSet<String> = BTreeSet::new();
    let (mut threads, mut without_parent, mut requests) = (0u64, 0u64, 0u64);
    let (mut single, mut single_input, mut thread_input) = (0u64, 0i64, 0i64);
    for r in records
        .iter()
        .filter(|r| r.mode == BACKGROUND_MODE && is_proxy_mode(&r.mode))
    {
        let m: MonitorJson = serde_json::from_str(&r.monitor).unwrap_or_default();
        if m.background.as_deref() != Some("guardian") {
            continue;
        }
        threads += 1;
        let n = m
            .background_requests
            .get("guardian")
            .copied()
            .filter(|n| *n > 0)
            .unwrap_or(m.requests);
        requests += n;
        thread_input += r.input_tokens;
        if n == 1 {
            single += 1;
            single_input += r.input_tokens;
        }
        match m.guardian_parent {
            Some(p) => {
                parents.insert(p);
            }
            None => without_parent += 1,
        }
        stats = stats.plus(&m.guardian);
    }
    // Records from before the rename count this split under its old name only, later ones
    // under both: the old name has every request.
    for (name, old) in [
        ("proxy_changed_bytes", "lge_changed_bytes"),
        ("proxy_unchanged_bytes", "lge_unchanged_bytes"),
    ] {
        if let Some(all) = stats.splits.get(old).cloned() {
            stats.splits.insert(name.to_string(), all);
        }
    }
    json!({
        "threads": threads, "requests": requests, "parents": parents.len(), "threads_without_parent": without_parent,
        "requests_per_parent": (!parents.is_empty()).then(|| requests as f64 / parents.len() as f64),
        "single_request_threads": single, "single_request_input_tokens": single_input, "thread_input_tokens": thread_input,
        "with_previous": stats.with_previous, "long_prefix": stats.long_prefix,
        "lcp_tokens": stats.lcp_tokens, "input_tokens": stats.input_tokens, "cached_tokens": stats.cached_tokens,
        "shareable_uncached": stats.shareable_uncached,
        // The same tokens weighted as the cost goal does (a cached token costs a tenth): x0.9.
        "shareable_uncached_weighted": (stats.shareable_uncached as f64 * 0.9).round() as i64,
        "splits": stats.splits,
    })
}

/// The rows of the page's session table (`rows`, as the status gives them)
/// that are not background sessions or sessions of an `argus ab` run and
/// re-send more than [`LONG_SESSION_MEAN_INPUT`] input tokens per request on
/// average over at least [`LONG_SESSION_REQUESTS`] requests, with the note
/// the page shows under the table, the most recent first, each with when it
/// started and when its last request was recorded. Read from the rows, so the
/// note and the table give the same counts. A report only: Argus never changes
/// Codex's configuration.
fn long_sessions(rows: &[Value]) -> Value {
    let mut sessions: Vec<Value> = rows
        .iter()
        .filter(|row| row["mode"] != BACKGROUND_MODE && row["ab_arm"].is_null())
        .filter_map(|row| {
            let requests = row["requests"].as_u64().unwrap_or(0);
            let mean = row["mean_input_tokens"].as_i64().unwrap_or(0);
            (requests >= LONG_SESSION_REQUESTS && mean > LONG_SESSION_MEAN_INPUT).then(|| {
                json!({ "id": row["id"], "task": row["task"], "requests": requests, "mean_input_tokens": mean,
                        "started_at": row["started_at"], "finished_at": row["finished_at"] })
            })
        })
        .collect();
    sessions.sort_by_key(|s| std::cmp::Reverse(s["finished_at"].as_i64().unwrap_or(0)));
    // Plain text: the page shows it as text.
    let note = (!sessions.is_empty()).then(|| {
        "Every request of these sessions re-sends that many input tokens. A new session per task makes each \
         request smaller. So does a lower limit under \"Codex compacts at\" in Argus's Settings: Codex then \
         compacts sooner, and works from a summary after that. With an API key, set the limit yourself: \
         model_auto_compact_token_limit in ~/.codex/config.toml."
            .to_string()
    });
    json!({
        "min_requests": LONG_SESSION_REQUESTS,
        "min_mean_input_tokens": LONG_SESSION_MEAN_INPUT,
        "sessions": sessions,
        "note": note,
    })
}

/// The type and code of a provider's error body, for the log. Nothing else of
/// the body is kept.
fn error_kind(body: &[u8]) -> String {
    let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let field = |k: &str| {
        v.get("error")
            .and_then(|e| e.get(k))
            .and_then(Value::as_str)
            .unwrap_or("-")
            .to_string()
    };
    format!("type {}, code {}", field("type"), field("code"))
}

impl Daemon {
    /// Open the data directory, the usage log and the saved repositories.
    pub fn open(cfg: Config) -> Result<Arc<Daemon>> {
        std::fs::create_dir_all(&cfg.data_dir).with_context(|| format!("cannot create {}", cfg.data_dir.display()))?;
        let providers = argus_providers::Providers::new(cfg.data_dir.clone());
        let usage = Store::open_records(&cfg.data_dir.join("usage.lbug")).map_err(|e| {
            let hint = if argus_store::is_in_use(&e) {
                " (is another Argus daemon running?)"
            } else {
                ""
            };
            e.context(format!("cannot open the usage log{hint}"))
        })?;
        // It ends a server that an Argus left behind. Only now is it sure that none is running.
        let local_models = Arc::new(argus_local::Local::open(&cfg.data_dir));
        let skills = cfg.home.clone().map(|home| {
            let codex = cfg.codex_home.clone().unwrap_or_else(|| home.join(".codex"));
            Arc::new(argus_skills::Registry::open(
                argus_skills::Places { home, codex },
                &cfg.data_dir,
            ))
        });
        if let Some(copy) = usage.damaged_log() {
            eprintln!(
                "argus: warning: Argus was stopped in the middle of a write to the usage log. What was written before is \
                 there, that last write is not. A copy of the log as it was found is in {}.",
                copy.display()
            );
        }
        let profiles = Profiles::open(&usage);
        let (saved, settings_error) = load_saved(&cfg.data_dir);
        if let Err(e) = crate::enhance::Templates::write_defaults(&cfg.data_dir.join("prompts")) {
            eprintln!("argus: the prompt templates could not be written: {e}");
        }
        if let Some(e) = &settings_error {
            eprintln!("argus: warning: {e}");
        }
        let agent = argus_providers::outbound::client(|c| {
            c.http_status_as_error(false)
                .max_redirects(0)
                .timeout_connect(Some(Duration::from_secs(20)))
                .timeout_recv_response(Some(PROVIDER_WAIT))
        });
        let settings = saved.settings.unwrap_or_default();
        let limit = settings.compact_limit;
        let daemon = Arc::new_cyclic(|me| Daemon {
            me: me.clone(),
            cfg,
            agent,
            usage,
            repos: Mutex::new(BTreeMap::new()),
            convs: Mutex::new(HashMap::new()),
            histories: Mutex::new(HashMap::new()),
            settings: Mutex::new(settings),
            settings_error: Mutex::new(settings_error),
            last_repo: Mutex::new(None),
            last_cwd: Mutex::new(None),
            mcp_folders: Mutex::new(HashMap::new()),
            mcp_calls: Mutex::new(VecDeque::new()),
            codex_limit: CodexLimit::default(),
            models: Mutex::new(None),
            limit_since: Mutex::new((limit, unix_now())),
            left: Mutex::default(),
            used: Mutex::default(),
            templates: Mutex::new(None),
            prompts: Mutex::new(std::collections::VecDeque::new()),
            tools: Mutex::new(BTreeMap::new()),
            instructions_tokens: AtomicU64::new(0),
            graph_sizes: Mutex::new(None),
            guardian_prev: Mutex::new(crate::guardian::Table::default()),
            compact_cache: Mutex::new(None),
            trim_cache: Mutex::new(None),
            proof_cache: Mutex::new(None),
            profiles,
            projects: argus_projects::Projects::new(),
            board: argus_board::Board::new(),
            chats: argus_chat::Chats::new(),
            reviewer: argus_agent::Reviewer::new(),
            codex_setup: Mutex::new(None),
            providers,
            team: team::TeamSide::default(),
            mate: mate::MateSide::default(),
            local_models,
            skills,
            bound: OnceLock::new(),
            socket: Mutex::default(),
            traces: Mutex::new(Traces::default()),
            recorded: AtomicU64::new(0),
            clock_offset: AtomicI64::new(0),
            started: Instant::now(),
            started_unix: unix_now(),
        });
        daemon.providers.set_nearby(local::Near(daemon.me.clone()));
        // A folder that went away, or one Argus no longer indexes (a folder
        // Codex keeps for itself), is dropped from the list, not an error.
        let mut left_out = false;
        for path in saved.repos {
            if let Err(e) = daemon.add_repo(Path::new(&path)) {
                eprintln!("argus: left out {path}: {e:#}");
                left_out = true;
            }
        }
        if left_out {
            daemon.save();
        }
        // The temporary folders of turns for workspaces, when the daemon before this one was
        // killed in the middle of one.
        argus_board::Board::clear_visits(&daemon.cfg.data_dir);
        // A team link the user had switched on listens again. Nothing else of the team
        // is made here.
        daemon.start_team();
        Ok(daemon)
    }

    /// The agent's home: the configured one, or `$CODEX_HOME` or `~/.codex`.
    fn codex_home(&self) -> PathBuf {
        self.cfg.codex_home.clone().unwrap_or_else(argus_usage::codex_home)
    }

    /// The configured home of the agent when the folder is there. Looked at each time: Codex
    /// makes it when it first runs, and Argus may run by then.
    fn codex_home_there(&self) -> Option<&Path> {
        self.cfg.codex_home.as_deref().filter(|home| home.is_dir())
    }

    /// [`Daemon::codex_home_there`], for what cannot be done without it.
    fn need_codex_home(&self) -> Result<&Path> {
        self.codex_home_there().ok_or_else(|| {
            anyhow!(
                "there is no Codex folder at {}: Codex makes it when it first runs. If yours is in another place, \
                 set ARGUS_CODEX_HOME to it (in a container, mount it first) and restart Argus",
                self.codex_home().display()
            )
        })
    }

    /// How Codex is set up, read again after [`SETUP_KEPT`]: the app asks for the
    /// status every 3 seconds, and a company's settings take a program to read.
    fn codex_setup(&self) -> CodexSetup {
        let mut kept = lock(&self.codex_setup);
        if let Some((_, setup)) = kept.as_ref().filter(|(read, _)| read.elapsed() < SETUP_KEPT) {
            return setup.clone();
        }
        let setup = (self.cfg.codex_setup.0)();
        *kept = Some((Instant::now(), setup.clone()));
        setup
    }

    /// This daemon as a program on this machine reaches it; `None` when it
    /// cannot.
    fn address(&self) -> Option<String> {
        let here = self.bound.get()?;
        let reached = here.ip() == Ipv4Addr::LOCALHOST || here.ip().is_unspecified();
        reached.then(|| format!("http://127.0.0.1:{}", here.port()))
    }

    /// The settings a Codex that Argus starts itself is given, as keys and values
    /// of its config: the address of this daemon where Codex's own settings name
    /// none, and the compaction limit where they have none. A Codex that sends its
    /// requests elsewhere keeps doing so.
    fn codex_options(&self) -> Vec<(String, Value)> {
        let setup = self.codex_setup();
        let mut options = Vec::new();
        if let (CodexRoute::Open, Some(address)) = (&setup.route, self.address()) {
            options.push(("openai_base_url".to_string(), json!(format!("{address}/v1"))));
        }
        let limit = self.compact_limit();
        if limit > 0 && setup.compact_limit.is_none() {
            options.push(("model_auto_compact_token_limit".to_string(), json!(limit)));
        }
        options
    }

    /// True for a git folder Codex keeps for itself, never the user's
    /// repository: one whose `.git` carries Codex's baseline marker
    /// (`codex-baseline-version`, written each time Codex resets its memory
    /// folder's baseline), Codex's memory folder itself
    /// (`<CODEX_HOME>/memories` or `memories_v2`), which a reset that was cut
    /// short may have left without the marker, or any other folder inside
    /// `CODEX_HOME` (plugin and skill clones, imports). The exception is
    /// `<CODEX_HOME>/worktrees`: Codex's desktop app checks out the user's own
    /// repositories there, and they stay indexable.
    fn codex_internal(&self, dir: &Path) -> bool {
        if dir.join(".git").join("codex-baseline-version").is_file() {
            return true;
        }
        let home = self.codex_home();
        let home = home.canonicalize().unwrap_or(home);
        let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        if ["memories", "memories_v2"].iter().any(|name| {
            let memory = home.join(name);
            dir == memory || memory.canonicalize().is_ok_and(|m| dir == m)
        }) {
            return true;
        }
        dir.starts_with(&home) && !dir.starts_with(home.join("worktrees"))
    }

    /// Unix seconds, as this daemon counts them.
    pub fn now(&self) -> i64 {
        unix_now() + self.clock_offset.load(Ordering::Relaxed)
    }

    /// [`Daemon::now`] in milliseconds, as files have their times: what was written
    /// in this second is not from a time to come.
    fn now_ms(&self) -> i64 {
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        since.map_or(0, |d| d.as_millis() as i64) + self.clock_offset.load(Ordering::Relaxed) * 1000
    }

    /// Move this daemon's clock forward by `seconds`: for tests and
    /// simulations of idle gaps. Nothing else uses it.
    #[doc(hidden)]
    pub fn advance_clock(&self, seconds: i64) {
        self.clock_offset.fetch_add(seconds, Ordering::Relaxed);
    }

    /// Waits until the notes of every folder have worked out what the requests
    /// asked for beside them, at most `limit` each; whether they did. For tests,
    /// which send their requests faster than Codex does.
    #[doc(hidden)]
    pub fn notes_settled(&self, limit: Duration) -> bool {
        let repos: Vec<Arc<Repo>> = lock(&self.repos).values().cloned().collect();
        let besides = repos.iter().filter_map(|repo| lock(&repo.beside).clone());
        besides.collect::<Vec<_>>().iter().all(|beside| beside.settle(limit))
    }

    fn save(&self) {
        let repos: Vec<String> = lock(&self.repos)
            .keys()
            .map(|p| p.to_string_lossy().to_string())
            .collect();
        let file = self.cfg.data_dir.join("daemon.json");
        let text = if lock(&self.settings_error).is_some() {
            // The file's settings could not be read: they stay as written, so the
            // error stays until settings are saved from the page. Only the list of
            // folders is updated, and only when the file is JSON at all.
            match std::fs::read_to_string(&file)
                .ok()
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            {
                Some(Value::Object(mut fields)) => {
                    fields.insert("repos".to_string(), json!(repos));
                    serde_json::to_string_pretty(&Value::Object(fields)).ok()
                }
                _ => None,
            }
        } else {
            serde_json::to_string_pretty(&SavedState {
                repos,
                settings: Some(lock(&self.settings).clone()),
                defaults: DEFAULTS,
            })
            .ok()
        };
        if let Some(text) = text {
            let _ = std::fs::write(file, text);
        }
    }

    /// Whether `host` (a `Host` header, or the host and port of an `Origin`)
    /// names this daemon: a loopback name, or the host it was told to listen
    /// on, with any port. A page served from any other name (another site, or
    /// one whose name resolves to this machine) is refused.
    fn own_host(&self, host: &str) -> bool {
        let name = match host.strip_prefix('[') {
            Some(rest) => match rest.split_once(']') {
                Some((inside, after)) if after.is_empty() || port_only(after) => format!("[{inside}]"),
                _ => return false,
            },
            None => match host.split_once(':') {
                Some((name, port)) if port.chars().all(|c| c.is_ascii_digit()) && !port.is_empty() => name.to_string(),
                Some(_) => return false,
                None => host.to_string(),
            },
        };
        let name = name.to_ascii_lowercase();
        let configured = self.cfg.host.to_ascii_lowercase();
        matches!(name.as_str(), "127.0.0.1" | "localhost" | "[::1]")
            || (!matches!(configured.as_str(), "0.0.0.0" | "::" | "[::]") && name == configured)
    }

    /// Why a request is refused that another site's page may have sent; `None`
    /// lets it through. Any page the user visits can reach this port, and one
    /// whose name was made to resolve to this machine (DNS rebinding) could
    /// read the answers. So the `Host` must name this daemon (unless
    /// `any_host`), an `Origin` must be this daemon's, a browser must not say
    /// that another site asks, and a POST must be JSON, which a page elsewhere
    /// cannot send without asking first. Codex, Claude Code and the desktop
    /// app send neither `Origin` nor `Sec-Fetch-Site`.
    fn foreign(&self, request: &Request, any_host: bool) -> Option<&'static str> {
        let header = |name: &str| header_value(request, name);
        if !any_host && header("Host").is_some_and(|h| !self.own_host(&h)) {
            return Some("requests for another host name are refused");
        }
        let origin = header("Origin").is_some_and(|o| {
            let host = o.strip_prefix("http://").or_else(|| o.strip_prefix("https://"));
            !host.is_some_and(|h| !h.contains(['/', '@', '?', '#']) && self.own_host(h))
        });
        let site = header("Sec-Fetch-Site").is_some_and(|s| s.eq_ignore_ascii_case("cross-site"));
        let json_body = header("Content-Type").is_some_and(|t| {
            t.split(';')
                .next()
                .is_some_and(|m| m.trim().eq_ignore_ascii_case("application/json"))
        });
        let form = *request.method() == Method::Post && !json_body;
        (origin || site || form).then_some("requests from other sites are refused")
    }

    fn allowed(&self, path: &Path) -> bool {
        self.cfg.workspaces.is_empty() || self.cfg.workspaces.iter().any(|w| path.starts_with(w))
    }

    /// Register a folder and index it in the background; one on the list
    /// already is indexed again.
    pub fn add_repo(self: &Arc<Self>, path: &Path) -> Result<PathBuf> {
        self.register(path, true)
    }

    /// [`Daemon::add_repo`]; without `again` a folder on the list stays as it is.
    fn register(self: &Arc<Self>, path: &Path, again: bool) -> Result<PathBuf> {
        let root = path
            .canonicalize()
            .with_context(|| format!("{} does not exist", path.display()))?;
        if !root.is_dir() {
            bail!("{} is not a folder", root.display());
        }
        if !self.allowed(&root) {
            bail!("{} is outside the folders this daemon may index", root.display());
        }
        if self.codex_internal(&root) {
            bail!(
                "{} is a folder Codex keeps for itself (its memory baseline); it is not indexed",
                root.display()
            );
        }
        let repo = Arc::new(Repo {
            root: root.clone(),
            state: Mutex::new(RepoState::Indexing),
            bulky: Mutex::new(Vec::new()),
            index_seconds: Mutex::new(None),
            stats: Mutex::new(Vec::new()),
            beside: Mutex::default(),
        });
        {
            let mut repos = lock(&self.repos);
            if !again && repos.contains_key(&root) {
                return Ok(root);
            }
            repos.insert(root.clone(), repo.clone());
        }
        self.save();
        let daemon = self.clone();
        std::thread::spawn(move || {
            // Beside the index, so the warning shows while a slow index runs (a
            // bulky folder is often why it is slow) without holding the index
            // up, and a failure there never fails the index.
            let bulky = {
                let repo = repo.clone();
                std::thread::spawn(move || *lock(&repo.bulky) = argus_index::bulky_dirs(&repo.root))
            };
            let started = Instant::now();
            let state = RepoState::after(|| daemon.open_repo(&repo.root));
            *lock(&repo.index_seconds) = Some(started.elapsed().as_secs_f64());
            // A repository listed as ready has its warnings too.
            let _ = bulky.join();
            // And its counts, also for a status that comes while the graph is in use already.
            if let RepoState::Ready(server) = &state {
                *lock(&repo.stats) = server.store().stats().unwrap_or_default();
            }
            *lock(&repo.state) = state;
            daemon.share_facts(&repo);
        });
        Ok(root)
    }

    pub fn remove_repo(&self, path: &Path) -> bool {
        let removed = lock(&self.repos).remove(path).is_some();
        self.save();
        removed
    }

    fn graph_dir(&self, root: &Path) -> PathBuf {
        self.cfg.data_dir.join("graphs").join(crate::graphs::dir_name(root))
    }

    fn open_repo(&self, root: &Path) -> Result<argus_mcp::Server> {
        let dir = self.graph_dir(root);
        std::fs::create_dir_all(&dir)?;
        crate::graphs::write_root(&dir, root);
        // A listing read between those two lines has the graph without its folder.
        *lock(&self.graph_sizes) = None;
        let index = IndexOptions {
            service_depth: guess_service_depth(root),
            ..IndexOptions::default()
        };
        let db = dir.join("graph.lbug");
        if !db.exists() {
            self.start_from_main_checkout(root, &db, &index);
        }
        // The graph of a folder that is added again may still be held for a
        // moment by a refresh that runs in the background for the old entry.
        let opened = Instant::now();
        let store = loop {
            match Store::open(&db) {
                Ok(store) => break store,
                Err(e) if format!("{e:#}").contains("already open") && opened.elapsed() < Duration::from_secs(60) => {
                    std::thread::sleep(Duration::from_millis(200))
                }
                Err(e) => return Err(e),
            }
        };
        // The tree is looked at before the index reads it: a file that
        // changes while the index runs is then indexed by the first check.
        let (_, seen) = argus_retrieve::index_repo_fresh(&store, root, &index)?;
        // Recent commits and merged pull requests, as facts linked to their files.
        let _ = argus_memory::ingest_repo_history(&store, root, argus_retrieve::unix_now());
        let _ = argus_memory::export_pages(&store, &dir.join("pages"));
        let mut server = argus_mcp::Server::new(Box::new(store), root, index);
        server.pages_dir = Some(dir.join("pages"));
        // A changed folder is indexed again beside the calls, which wait for
        // it only this long; the index above is the first check.
        server.refresh_wait = Some(self.cfg.refresh_wait);
        server.set_fresh(seen);
        Ok(server)
    }

    /// Let the graph of a new worktree start at `db` from the one of the main
    /// checkout, when that is ready: nearly all files are the same, and only the
    /// others are read then. Whatever stands against it, the index that follows
    /// reads all files.
    fn start_from_main_checkout(&self, root: &Path, db: &Path, index: &IndexOptions) {
        let main = argus_index::main_checkout(root);
        let Some(repo) = lock(&self.repos).get(&main).filter(|_| main != root).cloned() else {
            return;
        };
        let store = match &*lock(&repo.state) {
            RepoState::Ready(server) => server.shared_store(),
            _ => return,
        };
        if let Err(e) = argus_retrieve::start_from_copy(store.as_ref(), db, root, index) {
            eprintln!(
                "argus: the graph of {} is made from nothing, the one of {} could not be copied: {e:#}",
                root.display(),
                main.display()
            );
        }
    }

    /// The registered repository that holds `path`, the innermost one. Never one
    /// for a second checkout inside of it (a worktree, a clone): that has files of
    /// its own, and what is true of one branch is not said of another. A folder
    /// that only holds repositories is the one graph they have.
    fn holding(&self, path: &Path) -> Option<Arc<Repo>> {
        let innermost = lock(&self.repos)
            .iter()
            .filter(|(root, _)| path.starts_with(root))
            .max_by_key(|(root, _)| root.as_os_str().len())
            .map(|(_, repo)| repo.clone());
        innermost.filter(|repo| !argus_index::is_in_other_checkout(&repo.root, path))
    }

    /// The registered repository that holds `cwd`. With auto-indexing on and
    /// `register` (a request of a conversation someone works in, not one of
    /// Codex's background requests), a git repository seen for the first
    /// time is registered and `None` is returned until its index is ready,
    /// which is waited for up to [`FIRST_INDEX_WAIT`].
    ///
    /// Not with `request` for a checkout inside one on the list (a worktree in
    /// a folder of the main checkout): the request goes without a graph, and
    /// the graph is there for a later one. Its first index can take as long as
    /// one of the whole project, and nothing of the checkout around it is
    /// answered for it. A graph tool call waits, as it needs the answer.
    fn repo_for(self: &Arc<Self>, cwd: &Path, register: bool, request: bool) -> Option<Arc<Repo>> {
        self.holding(cwd).or_else(|| {
            let root = register.then(|| self.start_first_index(cwd)).flatten()?;
            if request && self.is_inside_listed(&root) {
                return None;
            }
            self.wait_ready(&root, FIRST_INDEX_WAIT)
        })
    }

    /// `root` is a checkout of its own inside a folder on the list.
    fn is_inside_listed(&self, root: &Path) -> bool {
        let listed: Vec<PathBuf> = lock(&self.repos).keys().cloned().collect();
        listed
            .iter()
            .any(|outer| argus_index::is_in_other_checkout(outer, root))
    }

    /// Register the git repository `dir` is in, which no registered one holds,
    /// when auto-indexing is on; its root. The index goes on in the background.
    fn start_first_index(self: &Arc<Self>, dir: &Path) -> Option<PathBuf> {
        self.register(self.indexes_itself(dir)?, false).ok()
    }

    /// What is indexed when Codex works in `dir`, without anybody adding it.
    fn indexes_itself<'a>(&self, dir: &'a Path) -> Option<&'a Path> {
        if !lock(&self.settings).auto_index {
            return None;
        }
        // A folder of repositories (a Codex worktree task holding several
        // checkouts, a workspace folder): one graph of all of them, on the
        // branches checked out there.
        let repositories = || holds_repositories(dir, self.cfg.codex_home.as_deref()).then_some(dir);
        let root = dir
            .ancestors()
            .find(|d| d.join(".git").exists())
            .or_else(repositories)?;
        self.allowed(root).then_some(root)
    }

    /// Wait up to `limit` for the first index of a repository. The first
    /// message of a session is where context saves the most, and a context
    /// added on a later turn would change the cached prefix; a small
    /// repository is indexed in well under the limit. A larger one is used as
    /// soon as it is ready, on a later request.
    fn wait_ready(&self, root: &Path, limit: Duration) -> Option<Arc<Repo>> {
        let repo = lock(&self.repos).get(root).cloned()?;
        let deadline = Instant::now() + limit;
        loop {
            // One that is in use is ready, or about to be.
            let is = |wanted: fn(&RepoState) -> bool| lock_now(&repo.state).is_some_and(|state| wanted(&state));
            if is(|state| matches!(state, RepoState::Ready(_))) {
                return Some(repo);
            }
            if is(|state| matches!(state, RepoState::Failed(_))) || Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    // ---- the proxy path ---------------------------------------------------

    /// The conversation `key` belongs to, created on its first request. A new
    /// conversation continues the counters of a stored record with the same
    /// id (the daemon restarted), keeps its arm, and otherwise is placed in
    /// the holdout arm by its bucket. A conversation whose first request is
    /// one of Codex's background requests (`background`, its label) is a
    /// background session, never held out. `spawned`: the request is one of an
    /// agent that another one started; it is placed where its parent is.
    fn conv_for(&self, key: &str, seen: &Seen, background: Option<&str>, spawned: bool) -> Arc<Mutex<Conv>> {
        if let Some(c) = lock(&self.convs).get(key) {
            return c.clone();
        }
        let id = stable_id(&["session", key]);
        let stored = self.usage.get_usage(&id).unwrap_or_else(|e| {
            eprintln!("argus: the stored record of a conversation could not be read; it starts anew: {e:#}");
            None
        });
        let settings = lock(&self.settings).clone();
        let (share, ab_arm) = (settings.holdout_share, settings.ab_arm.clone());
        // Codex reads its list of models when a conversation begins. An agent can begin with what
        // was said before in the one it works for.
        let (limit, since) = self.limit_since();
        let begins = stored.is_none() && (spawned || !seen.has_history);
        // A terminal can stand open for an hour before the first word is typed.
        let begun_at = begun_at(key).unwrap_or(i64::MAX).min(self.now());
        // Nobody changed it since the start of Argus: then the list of before had it as well,
        // or the first one from here has it.
        let is_the_same = since <= self.started_unix && since <= begun_at;
        let is_listed = is_the_same && self.listed_limit().is_some_and(|(of, _)| of == limit);
        let has_it = begun_at - since > models::KEPT_SECONDS || is_listed;
        let limit_told = (begins && has_it).then_some(LimitTold { limit, since, times: 0 });
        let bucket_key = seen.conversation.as_deref().unwrap_or(key);
        let family = || Some(stable_id(&["family", bucket_key])[..12].to_string());
        let now = self.now();
        let mut session = Session::default();
        let (record, holdout, carried) = match stored {
            Some(mut record) if is_proxy_mode(&record.mode) => {
                let mut monitor: MonitorJson = serde_json::from_str(&record.monitor).unwrap_or_default();
                // A session of Codex's background requests that started before
                // Argus told them apart (no label stored) becomes a background
                // session: no pack, never held out, and out of the
                // comparisons from now on. Its items decided before keep their
                // bytes (packs decided before are sent again). Told by its
                // own first message, whatever it had; told only by this
                // request (its headers, its model), when it never had a pack
                // (one with packs keeps its arm). The model stored is the last
                // request's, which may have gone to the reviewer in a session
                // someone works in: it decides only on the page, until this
                // request replaces it.
                let had_pack = monitor.ledger.contexts.values().any(|added| *added) || record.pack_tokens > 0;
                let label = match (argus_usage::background_task(&record.task), background) {
                    (Some(label), _) => Some(label),
                    (None, Some(label)) if !had_pack => Some(label),
                    _ => None,
                };
                if let (Some(label), None) = (label, &monitor.background) {
                    if record.mode != BACKGROUND_MODE {
                        record.mode = BACKGROUND_MODE.to_string();
                    }
                    monitor.background = Some(label.to_string());
                    // Its stored requests count under its label, as the page
                    // counted them before this request.
                    if monitor.background_requests.is_empty() && monitor.requests > 0 {
                        monitor.background_requests.insert(label.to_string(), monitor.requests);
                    }
                }
                // A background session recorded before input was counted by
                // label: the input of its requests is its own, as the page
                // counted it before this request.
                if let Some(label) = monitor.background.clone().filter(|_| record.mode == BACKGROUND_MODE) {
                    monitor.background_input.entry(label).or_insert(record.input_tokens);
                }
                seed_background_counts(&mut monitor);
                // With a lowered effort an older version sent the rewritten
                // request, enhanced requests and all.
                let lowered = Level::parse(&record.level).is_some_and(|level| level != Level::Top);
                monitor.ledger.prompts_on_wire |= lowered && record.mode == "proxy";
                // Recorded by an older version: its family is told as for a
                // new one, its typed messages from what was decided for them
                // (another agent typed those of one it started).
                monitor.family = monitor.family.take().or_else(family);
                let typed = if spawned { 0 } else { monitor.ledger.contexts.len() };
                monitor.typed_messages.get_or_insert(typed as u64);
                // The items decided before the restart keep their bytes and are not counted again.
                session.restore(std::mem::take(&mut monitor.ledger));
                session.restore_would_add(monitor.contexts_would_add as usize);
                session.restore_told(std::mem::take(&mut monitor.told));
                let carried = Carried {
                    rules: serde_json::from_str(&record.rule_stats).unwrap_or_default(),
                    monitor,
                    pack_tokens: record.pack_tokens,
                };
                let holdout = record.mode == "proxy-holdout";
                (record, holdout, carried)
            }
            _ => {
                // A run of the issue board gets its brief in either arm, so
                // it says nothing about what Argus's context does.
                let compared = background.is_none() && !seen.own_run;
                // A sub-agent works for its parent, whose arm was drawn with
                // the settings of then: drawn again with those of now, the
                // two could be in different arms, and their family in none.
                // That holds for a held-out parent also when nobody new is.
                let parent = (spawned && background.is_none() && bucket_key != key)
                    .then(|| self.drawn_by(bucket_key))
                    .flatten();
                let drawn = parent.unwrap_or_else(|| {
                    let holdout = compared && in_holdout(share, bucket_key);
                    let may = compared && !holdout && !seen.has_history;
                    let (batch_reads, batch_arm) = settings.batch_arm(may, bucket_key);
                    let (focus_line, focus_arm) = settings.focus_arm(may, bucket_key);
                    Drawn {
                        holdout,
                        // Placed in an arm at random only while a share is held out.
                        randomized: compared && share > 0.0,
                        share: Some(share),
                        family: None,
                        batch_reads,
                        batch_arm,
                        focus_line,
                        focus_arm,
                    }
                });
                let mode = match (background, drawn.holdout) {
                    (Some(_), _) => BACKGROUND_MODE,
                    (None, true) => "proxy-holdout",
                    (None, false) => "proxy",
                };
                let record = UsageRecord {
                    id,
                    task_id: key.to_string(),
                    task: seen.first_user_message.clone(),
                    attempt: 1,
                    level: "top".to_string(),
                    runner: "codex".to_string(),
                    session_id: key.to_string(),
                    started_at: now,
                    finished_at: now,
                    outcome: outcome::UNKNOWN.to_string(),
                    mode: mode.to_string(),
                    ..UsageRecord::default()
                };
                let carried = Carried {
                    monitor: MonitorJson {
                        background: background.map(str::to_string),
                        randomized: drawn.randomized,
                        ab_arm: (background.is_none() && !ab_arm.is_empty()).then_some(ab_arm),
                        share: drawn.share,
                        family: drawn.family.or_else(family),
                        batch_reads: drawn.batch_reads,
                        batch_arm: drawn.batch_arm,
                        focus_line: drawn.focus_line,
                        focus_arm: drawn.focus_arm,
                        version: Some(env!("CARGO_PKG_VERSION").to_string()),
                        ..MonitorJson::default()
                    },
                    ..Carried::default()
                };
                (record, drawn.holdout, carried)
            }
        };
        let conv = Conv {
            key: key.to_string(),
            session,
            requests: carried.monitor.requests,
            raw_retries: carried.monitor.raw_retries,
            withheld: carried.monitor.withheld.clone(),
            limit_told,
            effort: carried.monitor.effort.clone(),
            cold_restarts: carried.monitor.cold_restarts,
            cold_tokens: carried.monitor.cold_tokens,
            record,
            repo: None,
            routed: false,
            holdout,
            copy: carried.monitor.copy.clone(),
            background: carried.monitor.background.clone(),
            background_requests: carried.monitor.background_requests.clone(),
            background_input: carried.monitor.background_input.clone(),
            background_cached: carried.monitor.background_cached.clone(),
            background_input_requests: carried.monitor.background_input_requests.clone(),
            background_cached_basis: carried.monitor.background_cached_basis.clone(),
            guardian_parent: carried.monitor.guardian_parent.clone(),
            guardian: carried.monitor.guardian.clone(),
            background_removed: carried.monitor.background_removed.clone(),
            waited_for_graph: false,
            carried,
            last_response_at: None,
            last_input_tokens: 0,
            fixed: FixedPrefix::default(),
        };
        lock(&self.convs)
            .entry(key.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(conv)))
            .clone()
    }

    /// What was drawn for the conversation `key` someone works in: as it last
    /// went out, or as its record says when the daemon restarted since.
    fn drawn_by(&self, key: &str) -> Option<Drawn> {
        if let Some(history) = lock(&self.histories).get(key) {
            return Some(history.drawn.clone());
        }
        self.recorded(key).map(|(drawn, _)| drawn)
    }

    /// The same with what was decided in it, from memory: its record is written with the
    /// usage of an answer, so what a request decided whose answer is still coming, or was
    /// broken off, is not in there yet.
    fn in_memory(&self, key: &str) -> Option<(Drawn, Ledger)> {
        let conv = lock(&self.convs).get(key).cloned()?;
        let c = lock_within(&conv, REBUILD_WAIT + PARENT_WAIT)?;
        (c.requests > 0 && c.background.is_none())
            .then(|| (Drawn::of(c.holdout, &c.carried.monitor), c.session.ledger().clone()))
    }

    /// The same from its record alone.
    fn recorded(&self, key: &str) -> Option<(Drawn, Ledger)> {
        let record = self.usage.get_usage(&stable_id(&["session", key])).ok().flatten()?;
        let mut monitor: MonitorJson = serde_json::from_str(&record.monitor).ok()?;
        let holdout = match record.mode.as_str() {
            "proxy" => false,
            "proxy-holdout" => true,
            _ => return None,
        };
        let ledger = std::mem::take(&mut monitor.ledger);
        monitor
            .background
            .is_none()
            .then(|| (Drawn::of(holdout, &monitor), ledger))
    }

    /// Start a conversation Argus first meets with history in it from the
    /// decisions of the conversation it is a copy of (a fork, a side chat, a
    /// thread under a new id), when Argus has that one.
    ///
    /// The provider's cache holds the history as Argus sent it for the parent:
    /// with its shortened outputs, its packs and its enhanced requests. Sent
    /// as the client has it, the copy misses the cache from the first such
    /// item on (measured: the median session, one request long, read 46% of
    /// its input from the cache through Argus, and 93% held out, where the
    /// parent went out unchanged too). With the parent's decisions, the items
    /// they share go out with the same bytes.
    ///
    /// The parent is the conversation whose last request starts with the most
    /// of this request's items. They must share more than the opening every
    /// conversation of a folder has, and more than the same first words: an
    /// item of an answered turn that no other conversation has
    /// ([`opening`]). For the thread that Codex says the copy was made of the
    /// same words are enough. Where that one is not in memory, or has another history
    /// by now, what was decided in it says more than a relative that shares only a part
    /// ([`Daemon::start_as_named_copy`]). Codex's background conversations are
    /// never a parent.
    ///
    /// The arms of the holdout are compared by what Argus changes in them, so a
    /// copy belongs in its parent's arm. With no share held out any more, it
    /// does not join a held-out parent there.
    fn start_as_copy(&self, conv: &Arc<Mutex<Conv>>, body: &Value, origin: &Origin) {
        let key = {
            let c = lock(conv);
            if c.requests > 0 || !may_be_a_copy(c.background.as_deref()) || !c.session.decided_nothing() {
                return;
            }
            c.key.clone()
        };
        let client = [false, true].map(|without_ids| client_hashes(body, without_ids));
        let (typed, of_its_own) = opening(body);
        let before = before_last_typed(body);
        let named = copied_thread(origin, body).filter(|parent| *parent != key);
        let is_named = |other: &str| named.as_deref() == Some(other);
        let found = lock(&self.histories)
            .iter()
            .filter(|(other, _)| **other != key)
            .map(|(other, h)| (shared_start(&h.items, &client[usize::from(h.without_ids)]), other, h))
            .filter(|((shared, _), other, _)| *shared > if is_named(other) { typed } else { of_its_own })
            .max_by_key(|((shared, changed), other, _)| (*shared, is_named(other), *changed))
            .map(|(start, other, h)| (start, other.clone(), h.clone()));
        // It has all that was said before, or the parent's whole last request.
        let has_all = found
            .as_ref()
            .is_some_and(|((shared, _), other, h)| *shared >= before || (is_named(other) && *shared == h.items.len()));
        if let Some(parent) = named.as_ref().filter(|_| !has_all) {
            if self.start_as_named_copy(conv, &key, parent, before) {
                return;
            }
        }
        let Some(((shared, changed), parent, history)) = found else {
            return;
        };
        let name = |key: &str| key.chars().take(8).collect::<String>();
        let decisions = if changed {
            let parent_conv = lock(&self.convs).get(&parent).cloned();
            let taken =
                parent_conv.and_then(|p| Some(lock_within(&p, REBUILD_WAIT + PARENT_WAIT)?.session.for_copy(shared)));
            if taken.is_none() {
                eprintln!(
                    "argus: conversation {} is a copy of {}, which is busy: its history goes out as the client has it",
                    name(&key),
                    name(&parent)
                );
            }
            taken
        } else {
            None
        };
        // The parent is not held any more: no two conversations ever are.
        if lock(conv).take_over(history.drawn, decisions, shared) {
            eprintln!(
                "argus: conversation {} is a copy of {}: its first {shared} items go out as they did there",
                name(&key),
                name(&parent)
            );
        }
    }

    /// [`Daemon::start_as_copy`] when no conversation in memory has the whole history of
    /// the copy: Codex says that it was made of the thread `parent`. The daemon has
    /// restarted since that one's last request, an older version began it, its history was
    /// compacted since the copy was made, or the copy has more in front of what was typed.
    /// False when nothing is known of it.
    ///
    /// What was decided there is known by the text of each item, in the
    /// parent's record as well, so an item of the copy goes out as it did
    /// there, and one that is not from there is new. `history`: the items
    /// before what was typed in the copy.
    fn start_as_named_copy(&self, conv: &Arc<Mutex<Conv>>, key: &str, parent: &str, history: usize) -> bool {
        let Some((drawn, ledger)) = self.in_memory(parent).or_else(|| self.recorded(parent)) else {
            return false;
        };
        let decisions = ledger.changed_something().then(|| Session::for_copy_of(ledger));
        if lock(conv).take_over(drawn, decisions, history.max(1)) {
            let name = |key: &str| key.chars().take(8).collect::<String>();
            eprintln!(
                "argus: conversation {} is a copy of {}, as Codex says: what went out there goes out the same",
                name(key),
                name(parent)
            );
        }
        true
    }

    /// Rewrite a Responses request body. Returns the bytes to forward and the
    /// conversation they belong to, or `None` to forward the original.
    /// `origin`: the request's `x-openai-subagent` and `x-codex-turn-metadata`
    /// headers. `again`: the same request a second time, after the provider
    /// refused it and the request's new decisions were reverted; it is not
    /// counted as another request.
    fn rewrite(self: &Arc<Self>, body: &[u8], thread: Option<&str>, origin: &Origin, again: bool) -> Option<Rewritten> {
        let mut value: Value = serde_json::from_slice(body).ok()?;
        let seen = inspect(&value);
        let background = background_label(origin.subagent.as_deref(), origin.turn_metadata.as_deref(), &value);
        // Codex's request for a compaction's summary: a request of the
        // conversation itself, counted apart, never a background session.
        let compaction = compaction_request(origin.turn_metadata.as_deref(), &value);
        // An agent the model started: what is typed in its thread, another agent wrote.
        let spawned = spawned_agent(origin.subagent.as_deref(), origin.turn_metadata.as_deref(), &value);
        // Sub-agents share the cache key of their parent; the thread header tells them apart.
        let key = thread
            .map(str::to_string)
            .or_else(|| seen.conversation.clone())
            .unwrap_or_else(|| {
                let began_in = seen.first_cwd.as_deref().unwrap_or("");
                stable_id(&["conversation", &seen.first_user_raw, began_in])
            });
        // Codex reads an earlier conversation for its memories under the thread that is open now, often
        // before that one's first request. Under its key it would make a background session of it.
        let for_memory = memory_request(origin.turn_metadata.as_deref(), &value);
        let key = match for_memory {
            true => format!("{key}-memory"),
            false => key,
        };
        let conv = self.conv_for(&key, &seen, background.as_deref(), spawned);
        let arrived = Instant::now();
        if self.cfg.untouched_copies && !again && seen.has_history && may_be_a_copy(background.as_deref()) {
            self.start_as_copy(&conv, &value, origin);
        }
        // The arm of an `argus ab` run with Argus's features off adds nothing
        // (see `Settings::options`). The enhancer switched off by itself leaves
        // the notes alone.
        let (mut options, router_apply, enhance, batch, focus) = {
            let settings = lock(&self.settings);
            (
                settings.options(),
                settings.router_apply,
                settings.enhance_prompts,
                settings.batch_reads != Trial::Off,
                settings.focus_line != Trial::Off,
            )
        };
        // A file with a whole output is of no use where Codex cannot read it: on
        // another computer, or when it may run its commands on one.
        let elsewhere = self.bound.get().is_some_and(|here| !here.ip().is_loopback())
            || self.codex_home().join("environments.toml").exists();
        if elsewhere {
            options.keep = None;
        }
        // One of Codex's background requests, or a request of a background
        // session (a compaction's summary is not: it belongs to the
        // conversation). It never adds a folder to the graph, refreshes an
        // index or changes the folder the graph tools answer for; the graph
        // of a folder already added is read as for any request.
        let codex_background = background.is_some() || lock(&conv).background.is_some();
        if !codex_background {
            if let Some(cwd) = seen.cwd.as_deref().filter(|c| !c.is_empty()) {
                *lock(&self.last_cwd) = Some(PathBuf::from(cwd));
            }
        }
        let repo = seen
            .cwd
            .as_deref()
            .and_then(|cwd| self.repo_for(Path::new(cwd), !codex_background, true));
        // A pack decided before a restart whose text the ledger does not keep
        // (an older version) can only be sent again from the graph: the first
        // request after the restart waits for a folder still being indexed,
        // once, rather than sending the conversation without it. A background
        // request waits too (a session an older version recorded as an
        // ordinary one had packs): waiting only reads a folder already added.
        if let Some(repo) = repo.as_ref().filter(|_| !again) {
            let wait = {
                let mut c = lock(&conv);
                let due = !c.waited_for_graph
                    && c.session.needs_graph_to_replay()
                    && lock_now(&repo.state).is_some_and(|state| matches!(*state, RepoState::Indexing));
                c.waited_for_graph |= due;
                due
            };
            if wait {
                let _ = self.wait_ready(&repo.root, FIRST_INDEX_WAIT);
            }
        }
        let fixed_instructions = instructions_text(&value);
        let fixed_tools = tools_hash(&value);
        let now = self.now();
        let first = seen.first_user_message.clone();
        // The router reads the whole first message (up to ROUTED_CHARS).
        let first_text = seen.first_user_text.clone();
        let has_history = seen.has_history;
        let (own_run, workspace_turn) = (seen.own_run, seen.workspace_turn);
        let model = seen.model.clone();
        options.codex_limit = self
            .codex_limit
            .of(&self.codex_home(), model.as_deref().unwrap_or_default());
        let seen;
        let (mut new_changes, number);
        let cause;
        let window;
        let after_compaction;
        let trace;
        let label;
        let mut effort_decided = false;
        let mut effort_changed = false;
        let mut decided_record = None;
        {
            let mut guard = lock(&conv);
            let c = &mut *guard;
            options.holdout = c.holdout;
            // A background request (or any request of a background session),
            // and the request for a compaction's summary, never get a new
            // pack; their outputs are shortened as usual and packs decided
            // before are sent again.
            let with_context = options.inject_context;
            let is_background = background.is_some() || c.background.is_some();
            let background = background
                .or_else(|| c.background.clone())
                .or_else(|| compaction.then(|| COMPACTION_LABEL.to_string()));
            if background.is_some() {
                options.inject_context = false;
                options.asked = if is_background {
                    Asked::Background
                } else {
                    Asked::Summary
                };
            }
            // Every request someone typed is enhanced while the setting is on;
            // Codex's own background requests, a compaction's summary and what
            // another agent wrote are sent as they are, and so is the arm of an `argus ab` run with
            // Argus's features off. Without templates a new typed message goes
            // as typed, and one decided before is still replayed with its
            // bytes ([`crate::session::Session::enhanced_request`]).
            if self.cfg.enhance_prompts && enhance && !is_background && background.is_none() && !spawned {
                options.enhance = Some(self.templates());
            }
            // The same for the skills that fit it. They do not need the templates; an arm of
            // `argus ab` with Argus's features off has neither.
            let typed = !is_background && background.is_none() && !spawned;
            if self.cfg.enhance_prompts && typed && (enhance || with_context) {
                options.skills = self.skills.clone();
            }
            label = background.clone();
            if !again {
                c.requests += 1;
                if let Some(label) = &background {
                    *c.background_requests.entry(label.clone()).or_default() += 1;
                }
            }
            // A conversation Argus first meets with history in it (a copy of
            // another conversation, a side chat, a resumed thread without a
            // record): that history goes exactly as the client sent it, as in
            // a held-out conversation, so the provider's cache of the original
            // still serves it. The decisions are recorded as "sent as is", so
            // later requests replay those items unchanged; what comes after is
            // handled as usual. Measured: such one-request copies were 0-30%
            // cached through Argus and 98% held out.
            // A request typed now, at the end of such a history, is new to
            // the provider: it is enhanced and gets its pack like any other. A compaction's
            // summary asked for first is such a history too. What a copy
            // took over from its parent ([`Daemon::start_as_copy`]) is
            // replayed whatever the options say.
            let may_be_a_copy = !is_background || may_be_a_copy(background.as_deref());
            if self.cfg.untouched_copies && c.requests == 1 && has_history && !c.holdout && may_be_a_copy {
                (options.holdout, options.copied) = (true, true);
            }
            if c.requests == 1 && has_history && !is_background {
                c.copy.get_or_insert_default();
            }
            // Told the same by its AGENTS.md or its instructions, a
            // conversation says nothing about a line, whichever arm it is in.
            let drawn = &mut c.carried.monitor;
            if c.requests == 1 && !again && !has_history {
                let told = notes::told_by_the_user(&value, opening(&value).0);
                if told.batch {
                    (drawn.batch_reads, drawn.batch_arm) = (false, None);
                }
                if told.focus {
                    (drawn.focus_line, drawn.focus_arm) = (false, None);
                }
            }
            // The lines go only while the enhancer is on (both need it).
            options.batch_line = batch && enhance && drawn.batch_reads;
            options.focus_line = focus && enhance && drawn.focus_line;
            options.first_request = c.requests == 1;
            options.family = c.carried.monitor.family.clone().unwrap_or_default();
            options.typed_by_person = !spawned;
            options.map_time = self.cfg.map_time;
            options.note_time = self.cfg.note_time;
            // A turn for a team's workspace: others wrote a part of its prompt and read what it
            // answers. Nothing that this computer knows is put beside it.
            if workspace_turn {
                options.add_nothing();
            }
            if let Some(repo) = repo.as_ref().filter(|_| options.profile_notes != Trial::Off) {
                options.profiles = self.shelf(&repo.root, self.cfg.profile_time);
            }
            if c.record.task.is_empty() {
                c.record.task = first.clone();
            }
            // Nobody typed in it: an agent has the name its parent gave it.
            if c.record.task.is_empty() {
                c.record.task = match (agent_name(origin.turn_metadata.as_deref(), &value), &label) {
                    (Some(name), None) if spawned => format!("Agent {}", name.trim_start_matches("/root/")),
                    (_, Some(label)) if label == "review" => "Code review".to_string(),
                    _ => String::new(),
                };
            }
            if let Some(model) = &model {
                c.record.model = model.clone();
            }
            // Starts the request: what it decides for the first time can be reverted.
            c.session.begin_request();
            match &repo {
                Some(repo) => {
                    if !is_background {
                        *lock(&self.last_repo) = Some(repo.root.clone());
                    }
                    c.repo = Some(repo.root.clone());
                    let mut held = lock_within(&repo.state, GRAPH_WAIT);
                    if !again && !is_background {
                        // The index is brought up to date beside the calls.
                        // While that run writes, the graph is not whole (a
                        // changed file's symbols have no edges yet), and
                        // context read from it would stay in the
                        // conversation: a request that someone typed waits
                        // for the graph, without holding it from the graph
                        // tools. One after a tool call goes on without: there
                        // is one at each step, and its notes come later.
                        // What a copy waited for its parent counts.
                        let deadline = arrived + REBUILD_WAIT;
                        let waits = opens_a_turn(&value);
                        while let Some(state) = held.as_deref_mut() {
                            let rebuilding = match state {
                                RepoState::Ready(server) => {
                                    let _ = server.freshen_unhurried();
                                    server.rebuilding()
                                }
                                _ => false,
                            };
                            if !rebuilding || !waits || Instant::now() >= deadline {
                                break;
                            }
                            drop(held.take());
                            std::thread::sleep(Duration::from_millis(100));
                            held = lock_within(&repo.state, GRAPH_WAIT);
                        }
                    }
                    match held.as_deref_mut() {
                        // Something else keeps it: an answer without it is
                        // better than none.
                        None => {
                            seen = transform(&mut value, &mut c.session, None, &options);
                        }
                        // A graph that is still being rebuilt (the wait above
                        // ran out, or this request did not wait) is not read:
                        // the request goes as for a folder without a graph.
                        Some(RepoState::Ready(server)) if server.rebuilding() => {
                            seen = transform(&mut value, &mut c.session, None, &options);
                        }
                        Some(RepoState::Ready(server)) => {
                            // New commits since the last request (Codex may
                            // have committed, a PR may have been merged); a
                            // refresh that is running reads them itself.
                            if !again && !is_background && !server.refreshing() {
                                let _ = argus_memory::ingest_repo_history(
                                    server.store(),
                                    server.root(),
                                    argus_retrieve::unix_now(),
                                );
                            }
                            let graph = Graph {
                                store: server.store(),
                                root: server.root(),
                            };
                            // The schema and the comparisons of the notes are
                            // worked out beside the request.
                            options.beside = Some(repo.beside(server));
                            // Routed once per conversation. A conversation
                            // restored after a restart keeps its decision, so
                            // its reasoning effort never changes mid-way.
                            if !c.routed && !first.is_empty() && c.background.is_none() {
                                c.routed = true;
                                if c.record.recommended_level.is_empty() {
                                    if let Ok(route) = argus_router::route(
                                        graph.store,
                                        &first_text,
                                        &argus_router::RouterConfig::default(),
                                    ) {
                                        c.record.recommended_level = route.level.as_str().to_string();
                                        c.record.reason = route.reason;
                                        c.record.files = route.files;
                                        c.record.services = route.services;
                                        // Applied only from a conversation's genuine
                                        // first request: one Argus meets midway (a
                                        // resumed or forked thread, a lost record,
                                        // a compaction's summary first) already
                                        // went out at the client's effort, and a
                                        // later start would change it mid-way.
                                        // The level of a board run is the
                                        // user's choice, and so is one that
                                        // comes with the message.
                                        if !c.holdout && !own_run && router_apply.allows(route.level) {
                                            let opens = !has_history && label.is_none();
                                            if c.requests == 1 && opens && updated_effort(&value).is_none() {
                                                c.record.level = route.level.as_str().to_string();
                                                effort_decided = true;
                                            } else if c.requests == 1 {
                                                c.record.reason.push_str(if opens {
                                                    "; not applied: the reasoning effort was picked for this message"
                                                } else {
                                                    "; not applied: the conversation was already under way when Argus first saw it"
                                                });
                                            }
                                        }
                                    }
                                }
                            }
                            seen = transform(&mut value, &mut c.session, Some(&graph), &options);
                        }
                        _ => {
                            seen = transform(&mut value, &mut c.session, None, &options);
                        }
                    }
                }
                None => {
                    seen = transform(&mut value, &mut c.session, None, &options);
                }
            }
            (new_changes, number) = (c.session.new_changes(), c.session.current());
            if let (Some(packs), Some(copy)) = (c.session.keep_used(), &mut c.copy) {
                copy.packs = packs as u64;
            }
            if !is_background {
                let items = c.session.last_items();
                let drawn = Drawn::of(c.holdout, &c.carried.monitor);
                let mut histories = lock(&self.histories);
                let last = histories.get(&key);
                let stretch = last.map_or(0, |last| {
                    let kept = last.items.iter().zip(items.iter()).take_while(|(a, b)| a.0 == b.0);
                    last.stretch + u64::from(kept.count() < last.items.len())
                });
                let cwd = seen.cwd.as_deref().filter(|c| !c.is_empty()).map(PathBuf::from);
                let cwd = cwd.or_else(|| last?.cwd.clone());
                let without_ids = c.session.ledger().without_ids;
                histories.insert(
                    key.clone(),
                    History {
                        items,
                        without_ids,
                        stretch,
                        cwd,
                        drawn,
                    },
                );
            }
            cause = c.session.break_cause().map(str::to_string);
            window = c.session.window();
            after_compaction = c.session.is_after_compaction();
            if !seen.prompts.is_empty() {
                let mut shown = lock(&self.prompts);
                for p in &seen.prompts {
                    shown.push_back(json!({
                        "at": unix_now(),
                        "conversation": c.record.session_id,
                        "kind": p.kind,
                        "original": p.original,
                        "sent": p.sent,
                    }));
                    if shown.len() > PROMPTS_SHOWN {
                        shown.pop_front();
                    }
                }
            }
            // The router's level, once applied, holds for every request of
            // the conversation, the request for a compaction's summary
            // included (only its effort changes, never its input), except
            // Codex's background ones.
            if !is_background && !c.holdout {
                if let Some(level) = Level::parse(&c.record.level) {
                    if let Some((asked, sent)) = lower_effort(&mut value, level) {
                        effort_changed = true;
                        if effort_decided {
                            new_changes += 1;
                            eprintln!(
                                "argus: router applied: reasoning effort {asked} -> {sent} for conversation {} ({})",
                                key.chars().take(8).collect::<String>(),
                                c.record.reason
                            );
                        }
                    } else if effort_decided {
                        // Nothing to lower: the client already asked for this
                        // effort or less, or named none.
                        c.record.level = Level::Top.as_str().to_string();
                        effort_decided = false;
                    }
                }
            }
            // That of a background request under the same key is not the conversation's.
            if label.is_none() || c.background.is_some() {
                c.effort = effort(&value).unwrap_or_default().to_string();
            }
            c.sync_record();
            // The record holds the note too: it goes out again as it was when
            // the daemon ends before the usage of this request comes.
            if effort_decided || c.session.added_a_note() {
                decided_record = Some(c.record.clone());
            }
            trace = Trace {
                request: c.requests,
                proxy_added_tokens: seen.added_present,
                proxy_removed_tokens: seen.removed_present,
                largest_outputs: seen.largest_new_outputs.clone(),
                ..Trace::default()
            };
            if let Some(item) = seen.proxy_break_item {
                eprintln!(
                    "argus: cache break caused by the proxy at item {item} (conversation {})",
                    key.chars().take(8).collect::<String>()
                );
            }
            // The fixed prefix, counted once per distinct instructions and tools.
            let instructions_hash = content_hash(fixed_instructions.as_bytes());
            if c.fixed.instructions_hash != instructions_hash {
                c.fixed.instructions_hash = instructions_hash;
                c.fixed.instructions_tokens = argus_retrieve::budget::count(&fixed_instructions);
            }
            if c.fixed.tools_hash != fixed_tools {
                c.fixed.tools_hash = fixed_tools;
                c.fixed.tools = tool_defs(&value);
            }
            if !again {
                self.instructions_tokens
                    .store(c.fixed.instructions_tokens as u64, Ordering::Relaxed);
                let mut tools = lock(&self.tools);
                // Newer versions of Codex append a tool that changed once more: the last counts.
                let mut counted = HashSet::new();
                for def in &c.fixed.tools {
                    let t = tools.entry(def.name.clone()).or_default();
                    t.group = def.group.clone();
                    t.mcp = def.mcp;
                    t.tokens = def.tokens;
                    t.requests_seen += u64::from(counted.insert(&def.name));
                }
                for name in &seen.called_tools {
                    if let Some(t) = tools.get_mut(name) {
                        t.last_called = Some(now);
                    }
                }
                // Called from inside an `exec` script: only its code-mode
                // name (or the name Argus gives it) appears in the request.
                for def in &c.fixed.tools {
                    let nested = |n: &String| *n == def.code_mode_name || *n == def.name;
                    if seen.code_mode_calls.iter().any(nested) {
                        if let Some(t) = tools.get_mut(&def.name) {
                            t.last_called = Some(now);
                        }
                    }
                }
            }
        }
        // Nothing was replaced, added or rewritten: send the bytes exactly as
        // they came. Told from the items themselves, so a request whose only
        // change is an enhanced request goes out with it.
        let changed = seen.forwarded_hashes != seen.client_hashes || effort_changed;
        let body = if changed {
            serde_json::to_vec(&value).ok()?
        } else {
            body.to_vec()
        };
        // The approval reviewer's requests: how much of each one's start the
        // previous request of the same parent shares (measured on the bytes
        // sent; nothing is changed).
        let guardian = if label.as_deref() == Some("guardian") && !again {
            let parent = origin
                .parent_thread
                .clone()
                .or_else(|| {
                    value
                        .get("client_metadata")
                        .and_then(|m| m.get("parent_thread_id"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .or_else(|| {
                    crate::responses::turn_metadata_field(origin.turn_metadata.as_deref(), &value, "parent_thread_id")
                });
            parent.map(|parent| {
                let current = crate::guardian::Current {
                    thread: thread.map(str::to_string),
                    prompt_cache_key: value
                        .get("prompt_cache_key")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    session_id: origin.session_id.clone(),
                    proxy_changed_bytes: changed,
                };
                let (observation, seq) =
                    lock(&self.guardian_prev).observe(&parent, now, crate::guardian::signature(&value), current);
                lock(&conv).guardian_parent = Some(stable_id(&["guardian-parent", &parent])[..12].to_string());
                GuardianPending {
                    parent,
                    seq,
                    observation,
                }
            })
        } else {
            None
        };
        Some(Rewritten {
            body,
            changed,
            new_changes,
            number,
            cause,
            new_prompts: seen.prompts.iter().map(|p| p.sent.clone()).collect(),
            background: label,
            effort_changed,
            decided_record,
            root: (!for_memory).then(|| origin.session_id.clone().unwrap_or_else(|| key.clone())),
            conv,
            request_at: now,
            guardian,
            window,
            after_compaction,
            trace,
        })
    }

    /// Store a conversation's record now, before any usage: a decision a
    /// restart must keep. A failed write is logged; the request goes on.
    fn store_record(&self, record: &UsageRecord) {
        if let Err(e) = self.usage.put_usage(record) {
            eprintln!("argus: the record of a conversation could not be stored: {e:#}");
        }
    }

    /// Add a response's usage to its conversation and store the record.
    /// `label`: the request's background label (or `compaction`), whose
    /// input tokens are counted by label. Every [`CHECK_EVERY`] records, the
    /// rules' recovery rates are checked.
    fn record_usage(&self, r: &Rewritten, usage: Usage) {
        let now = self.now();
        let count = |tokens: i64| u64::try_from(tokens).unwrap_or(0);
        if let Some(root) = &r.root {
            lock(&self.used).entry(root.clone()).or_default().add(Tokens {
                input: count(usage.input_tokens),
                cached: count(usage.cached_input_tokens),
                output: count(usage.output_tokens),
                reasoning: count(usage.reasoning_tokens),
            });
        }
        let record = {
            let mut c = lock(&r.conv);
            if let Some(cause) = &r.cause {
                c.session
                    .charge_break(cause, usage.input_tokens - usage.cached_input_tokens);
            }
            if let Some(copy) = c.copy.as_mut().filter(|_| r.trace.request == 1) {
                copy.input_tokens = usage.input_tokens;
                copy.cached_tokens = usage.cached_input_tokens;
            }
            if let Some(o) = r.guardian.as_ref().and_then(|g| g.observation.as_ref()) {
                c.guardian.add(o, usage.input_tokens, usage.cached_input_tokens);
            }
            if let Some(label) = &r.background {
                *c.background_input.entry(label.to_string()).or_default() += usage.input_tokens;
                *c.background_cached.entry(label.to_string()).or_default() += usage.cached_input_tokens;
                *c.background_input_requests.entry(label.to_string()).or_default() += 1;
                *c.background_cached_basis.entry(label.to_string()).or_default() += usage.input_tokens;
                *c.background_removed.entry(label.to_string()).or_default() += r.trace.proxy_removed_tokens;
            }
            if let Some(window) = r.window {
                c.session.charge_window(window, &usage);
            }
            c.observe_response(r.request_at, now, &usage);
            c.record.input_tokens += usage.input_tokens;
            c.record.cached_input_tokens += usage.cached_input_tokens;
            c.record.output_tokens += usage.output_tokens;
            c.record.reasoning_tokens += usage.reasoning_tokens;
            // The annuity: tokens kept out of, and added to, what was sent. Of the requests
            // alone whose input is counted too: one that was refused, or whose answer broke
            // off, has no usage.
            c.record.removed_tokens_sent += r.trace.proxy_removed_tokens;
            c.record.added_tokens_sent += r.trace.proxy_added_tokens;
            c.record.finished_at = now;
            c.sync_record();
            c.record.clone()
        };
        if let Some(left) = u64::try_from(usage.input_tokens).ok().filter(|_| r.after_compaction) {
            self.note_left(left);
        }
        if let Err(e) = self.usage.put_usage(&record) {
            eprintln!("argus: the usage of a session could not be stored: {e:#}");
        }
        if (self.recorded.fetch_add(1, Ordering::Relaxed) + 1).is_multiple_of(CHECK_EVERY) {
            self.check_rules();
        }
    }

    /// Count the reasoning the provider kept from the model. Returns the record
    /// when some of it is new, for the caller to store.
    fn count_withheld(&self, r: &Rewritten, withheld: &[Withheld]) -> Option<UsageRecord> {
        let mut c = lock(&r.conv);
        let (new, changed) = c.withheld.add(withheld);
        if new == 0 {
            return None;
        }
        let breaks = c.carried.monitor.prefix.plus(&c.session.prefix);
        if let Some(warning) = history_changed(changed, r.changed, &breaks) {
            eprintln!("argus: warning: conversation {}: {warning}", c.record.session_id);
        }
        c.sync_record();
        Some(c.record.clone())
    }

    /// The harm tripwire: a rule in `on` whose recovery rate over the stored
    /// sessions of the last 30 days (since its `rule_since`) is above
    /// [`DEMOTE_ABOVE`], over at least [`MIN_JUDGED`] judged items, is moved to
    /// `shadow` for new items. Items decided before keep their bytes. The
    /// demotion is saved in `daemon.json` and shown with its reason.
    fn check_rules(&self) {
        let Ok(records) = self.usage.list_usage(self.now() - WINDOW_SECONDS) else {
            return;
        };
        let due = due_demotions(&lock(&self.settings), &records);
        if due.is_empty() {
            return;
        }
        {
            let mut settings = lock(&self.settings);
            for (id, reason) in due {
                eprintln!("argus: rule {id} moved to shadow for new items: {reason}");
                settings.demoted.insert(id, reason);
            }
        }
        self.save();
    }

    fn upstream_for(&self, headers: &[(String, String)]) -> &str {
        if is_chatgpt_login(headers) {
            &self.cfg.upstream_chatgpt
        } else {
            &self.cfg.upstream_api
        }
    }

    /// Send one request to the provider. `accept-encoding` is replaced by
    /// `identity` so the usage can be read from the stream.
    fn send(
        &self,
        method: &str,
        target: &str,
        headers: &[(String, String)],
        body: Vec<u8>,
    ) -> Result<ureq::http::Response<ureq::Body>> {
        let mut builder = ureq::http::Request::builder().method(method).uri(target);
        for (k, v) in headers {
            if hop_by_hop(k) || k.eq_ignore_ascii_case("accept-encoding") {
                continue;
            }
            builder = builder.header(k.as_str(), v.as_str());
        }
        builder = builder.header("accept-encoding", "identity");
        let agent = self.agent.to(target);
        if body.is_empty() && method != "POST" {
            builder
                .body(())
                .map_err(|e| anyhow!("{e}"))
                .and_then(|r| agent.run(r).map_err(|e| anyhow!("{e}")))
        } else {
            builder
                .body(body)
                .map_err(|e| anyhow!("{e}"))
                .and_then(|r| agent.run(r).map_err(|e| anyhow!("{e}")))
        }
    }

    /// The compaction limit that Codex gets: the one that is set, or a higher one while
    /// compactions leave so much of a conversation that the next one would come at once.
    fn compact_limit(&self) -> u64 {
        let set = lock(&self.settings).compact_limit;
        let (left, at) = *lock(&self.left);
        match self.now() - at < models::LEFT_SECONDS {
            true => models::with_room(set, left),
            false => set,
        }
    }

    /// A compaction left `tokens` of a conversation.
    fn note_left(&self, tokens: u64) {
        let (before, now) = (self.compact_limit(), self.now());
        let mut left = lock(&self.left);
        if tokens >= left.0 || now - left.1 >= models::LEFT_SECONDS {
            *left = (tokens, now);
        }
        drop(left);
        let limit = self.compact_limit();
        if limit > before {
            eprintln!("argus: a compaction left {tokens} tokens, so Codex compacts at {limit} instead of {before}");
        }
    }

    /// The compaction limit of now, and since when, as far as this process knows.
    fn limit_since(&self) -> (u64, i64) {
        let limit = self.compact_limit();
        let mut since = lock(&self.limit_since);
        if since.0 != limit {
            *since = (limit, self.now());
        }
        *since
    }

    /// The limit when a list of models last went out from here, and when that was. One that nobody
    /// could write it into counts too: asking for it again brings nothing else.
    fn listed_limit(&self) -> Option<(u64, i64)> {
        lock(&self.models).as_ref().map(|sent| (sent.limit, sent.at))
    }

    /// The compaction limit, when the Codex of a conversation that is open can still have
    /// another one: each is told of each limit, with the answer to a request of its work. A
    /// Codex that heard it asks for its list of models at once. When none has, the person has
    /// stopped that request before the answer came, and the next answer says it again.
    fn limit_to_tell(&self, r: &Rewritten, headers: &[(String, String)]) -> Option<u64> {
        let list = self.listed_limit();
        // With an API key Codex has no use for the list.
        if r.background.is_some() || list.is_none() && !is_chatgpt_login(headers) {
            return None;
        }
        let (limit, _) = self.limit_since();
        let mut conv = lock(&r.conv);
        let mut told = conv.limit_told.filter(|told| told.limit == limit);
        let has_it = told.is_some_and(|told| list.is_some_and(|(of, at)| of == limit && at >= told.since));
        // One that never asks here is not told for ever.
        let tells = !has_it && told.is_none_or(|told| told.times < models::TOLD_AT_MOST);
        if tells {
            let (since, times) = (self.now(), told.map_or(1, |told| told.times + 1));
            conv.limit_told = Some(LimitTold { limit, since, times });
        } else if let Some(told) = told.as_mut().filter(|_| has_it) {
            told.times = 0;
            conv.limit_told = Some(*told);
        }
        tells.then_some(limit)
    }

    /// `body`, the list of models a client asked for, as it goes out: Codex's with
    /// the compaction limit and the models of this computer in it, any other and one
    /// that is not `readable` as it came. With it what the status says of Codex's list.
    fn models_out(&self, body: Vec<u8>, readable: bool, chatgpt: bool) -> (Vec<u8>, Option<models::Sent>) {
        let limit = self.compact_limit();
        let (written, models) = match readable.then(|| models::with_limit(&body, limit)).flatten() {
            Some((written, models)) => (written, Some(models)),
            None if chatgpt => (None, None),
            None => return (body, None),
        };
        let sent = models::Sent {
            at: self.now(),
            limit,
            chatgpt,
            models,
        };
        let body = written.map_or(body, String::into_bytes);
        (
            if readable {
                self.local_models.in_list(body)
            } else {
                body
            },
            Some(sent),
        )
    }

    fn proxy(self: &Arc<Self>, mut request: Request) {
        // Codex opens a WebSocket first. 426 makes it switch to HTTP streaming
        // for the session at once (a 400 would end the turn), and the proxy can
        // only read and rewrite HTTP requests.
        let upgrade = request
            .headers()
            .iter()
            .any(|h| h.field.equiv("Upgrade") && h.value.as_str().eq_ignore_ascii_case("websocket"));
        if upgrade {
            return respond_json(
                request,
                426,
                &json!({ "error": { "message": "argus proxy: use HTTP streaming for this provider", "type": "upgrade_required" } }),
            );
        }
        let method = request.method().as_str().to_string();
        let url = request.url().to_string();
        let (path, query) = split_url(&url);
        let original_headers: Vec<(String, String)> = request
            .headers()
            .iter()
            .map(|h| (h.field.as_str().as_str().to_string(), h.value.as_str().to_string()))
            .collect();
        let mut original_headers = original_headers;
        let mut original_body = Vec::new();
        if request
            .as_reader()
            .take(MAX_BODY as u64)
            .read_to_end(&mut original_body)
            .is_err()
        {
            return respond_json(
                request,
                400,
                &json!({ "error": { "message": "argus proxy: the request body could not be read" } }),
            );
        }
        let sent_as = |headers: &[(String, String)], name: &str| {
            let header = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name));
            header.map(|(_, v)| v.clone())
        };
        let encoding = sent_as(&original_headers, "content-encoding").map(|v| v.to_ascii_lowercase());
        let mut plain: Option<Vec<u8>> = match encoding.as_deref() {
            _ if method != "POST" => None,
            None | Some("identity") => Some(original_body.clone()),
            Some("zstd") => ruzstd::decoding::StreamingDecoder::new(&original_body[..])
                .ok()
                .and_then(|mut d| {
                    let mut out = Vec::new();
                    d.read_to_end(&mut out).ok().map(|_| out)
                }),
            Some(_) => None,
        };
        let thread = sent_as(&original_headers, "thread-id");
        // For a model of this computer: whatever the path, nothing of it goes to the provider.
        if let Some((slug, plain)) = plain
            .as_deref()
            .and_then(|p| Some((argus_local::Local::named_in(p)?, p)))
        {
            return self.answer_here(request, &slug, plain, thread.as_deref());
        }
        // What such a model wrote for a conversation that became too long, the provider reads
        // as a message.
        if let Some(readable) = plain.as_deref().and_then(argus_local::for_others) {
            original_headers.retain(|(k, _)| !k.eq_ignore_ascii_case("content-encoding"));
            original_body = readable.clone();
            plain = Some(readable);
        }
        let mut headers = original_headers.clone();
        let mut body = original_body.clone();

        // Rewrite a Responses request; anything else, and any failure, passes as it came.
        let mut rewritten: Option<Rewritten> = None;
        let mut origin = Origin::default();
        // One line per model request in the log, without any content: what came
        // in, what was done with it, and whether the usage was read.
        let mut note = String::new();
        let is_responses = method == "POST" && path.trim_end_matches('/').ends_with("/responses");
        if is_responses {
            if thread.is_some() && !is_chatgpt_login(&headers) {
                // This Codex may ask for no list: what one with a ChatGPT login got
                // says nothing of it.
                let mut sent = lock(&self.models);
                sent.take_if(|sent| sent.chatgpt);
            }
            let header = |name: &str| sent_as(&headers, name);
            origin = Origin {
                subagent: header(SUBAGENT_HEADER),
                turn_metadata: header(TURN_METADATA_HEADER),
                parent_thread: header("x-codex-parent-thread-id"),
                session_id: header("session-id"),
            };
            rewritten = plain
                .as_deref()
                .and_then(|p| self.rewrite_safely(p, thread.as_deref(), &origin, false));
            note = format!(
                "{} {}B {}",
                encoding.as_deref().unwrap_or("plain"),
                body.len(),
                match (plain.is_some(), &rewritten) {
                    (false, _) => "not decoded: forwarded as is",
                    (true, None) => "not a request Argus reads: forwarded as is",
                    (true, Some(_)) => "read",
                }
            );
            if let Some(r) = &rewritten {
                // The effort decided now is stored at once, so a restart
                // before the first usage keeps it.
                if let Some(record) = &r.decided_record {
                    self.store_record(record);
                }
                note.push_str(&format!(" -> {}B", r.body.len()));
                if let Some(label) = &r.background {
                    note.push_str(&format!(" (background: {label})"));
                }
                body = r.body.clone();
                headers.retain(|(k, _)| !k.eq_ignore_ascii_case("content-encoding"));
            }
        }

        let base = self.upstream_for(&headers).trim_end_matches('/').to_string();
        let tail = path
            .strip_prefix("/v1")
            .filter(|rest| rest.is_empty() || rest.starts_with('/'))
            .unwrap_or(path);
        let target = if query.is_empty() {
            format!("{base}{tail}")
        } else {
            format!("{base}{tail}?{query}")
        };
        let mut response = match self.send(&method, &target, &headers, body) {
            Ok(r) => r,
            Err(e) => {
                return respond_json(
                    request,
                    502,
                    &json!({ "error": { "message": format!("argus proxy: the provider could not be reached: {e}"), "type": "proxy_error" } }),
                );
            }
        };

        // The provider refused a body Argus changed, before anything was
        // relayed: send it once more without the rewrites first made in this
        // request, and with the client's reasoning effort when Argus lowered
        // it. Older decisions stay, so the cached prefix survives, and the
        // reverted items stay as the client sent them from now on. When the
        // person stopped this request and typed on, the next one went out with
        // its decisions meanwhile: they stay, and this one goes as it came.
        let mut retried = false;
        let first_status = response.status().as_u16();
        let due = rewritten.as_ref().is_some_and(|r| {
            RETRY_STATUSES.contains(&first_status) && r.changed && (r.new_changes > 0 || r.effort_changed)
        });
        let refused = if due && plain.is_some() { rewritten.take() } else { None };
        if let (Some(r), Some(plain)) = (refused, &plain) {
            {
                let mut error = Vec::new();
                let _ = response
                    .into_body()
                    .into_reader()
                    .take(MAX_ERROR_BODY)
                    .read_to_end(&mut error);
                let mut latest = false;
                let reset = {
                    let mut c = lock(&r.conv);
                    if c.session.current() == r.number {
                        latest = true;
                        c.session.revert_new();
                    }
                    // Sent as typed after all: not shown as enhanced.
                    if latest && !r.new_prompts.is_empty() {
                        let id = c.record.session_id.as_str();
                        lock(&self.prompts).retain(|p| {
                            p["conversation"].as_str() != Some(id)
                                || !p["sent"]
                                    .as_str()
                                    .is_some_and(|sent| r.new_prompts.iter().any(|n| n == sent))
                        });
                    }
                    // The provider may have refused the lowered effort (on
                    // any request: the thread may have moved to a model that
                    // does not take it): the conversation keeps the client's
                    // effort from now on, stored at once.
                    (latest && r.effort_changed && Level::parse(&c.record.level) != Some(Level::Top)).then(|| {
                        c.record.level = Level::Top.as_str().to_string();
                        c.record
                            .reason
                            .push_str("; not applied: the provider refused the request");
                        c.sync_record();
                        c.record.clone()
                    })
                };
                if let Some(record) = &reset {
                    self.store_record(record);
                }
                let again = latest
                    .then(|| self.rewrite_safely(plain, thread.as_deref(), &origin, true))
                    .flatten();
                // Unchanged now: the client's own bytes and headers, as they came.
                let (retry_headers, retry_body) = match &again {
                    Some(a) if a.changed => (headers.clone(), a.body.clone()),
                    _ => (original_headers.clone(), original_body.clone()),
                };
                response = match self.send(&method, &target, &retry_headers, retry_body) {
                    Ok(resp) => resp,
                    Err(e) => {
                        return respond_json(
                            request,
                            502,
                            &json!({ "error": { "message": format!("argus proxy: the provider could not be reached: {e}"), "type": "proxy_error" } }),
                        );
                    }
                };
                retried = true;
                {
                    let mut c = lock(&r.conv);
                    c.raw_retries += 1;
                    c.sync_record();
                }
                let without = match r.effort_changed {
                    _ if !latest => "as it came".to_string(),
                    true => format!(
                        "without its {} new rewrites and with the client's reasoning effort",
                        r.new_changes
                    ),
                    false => format!("without its {} new rewrites", r.new_changes),
                };
                eprintln!(
                    "argus: the provider refused a rewritten request with {first_status} ({}); sent again {without}: {}",
                    error_kind(&error),
                    response.status().as_u16()
                );
                rewritten = Some(again.unwrap_or_else(|| r.unchanged()));
            }
        }

        // Relay the status, the headers and the body as they arrive.
        let status = response.status();
        let mut head = format!(
            "HTTP/1.1 {} {}\r\n",
            status.as_u16(),
            status.canonical_reason().unwrap_or("")
        );
        let mut event_stream = false;
        let (mut kind, mut response_encoding) = (String::new(), String::new());
        // Codex asks for its list of models again when an answer names another one than it has.
        let answered = rewritten.as_ref().filter(|_| is_responses && status.is_success());
        let new_limit = answered.and_then(|r| self.limit_to_tell(r, &headers));
        if let Some(limit) = new_limit {
            head.push_str(&format!("{}: argus-{limit}\r\n", models::NAMES_THE_LIST));
        }
        for (name, value) in response.headers() {
            if hop_by_hop(name.as_str()) || new_limit.is_some() && name.as_str() == models::NAMES_THE_LIST {
                continue;
            }
            let Ok(value) = value.to_str() else { continue };
            if name.as_str().eq_ignore_ascii_case("content-type") {
                kind = value.to_string();
                if value.contains("text/event-stream") {
                    event_stream = true;
                }
            }
            if name.as_str().eq_ignore_ascii_case("content-encoding") {
                response_encoding = value.to_string();
            }
            head.push_str(&format!("{}: {value}\r\n", name.as_str()));
        }
        head.push_str("Transfer-Encoding: chunked\r\nConnection: close\r\n\r\n");
        let mut reader = response.into_body().into_reader();
        let mut writer = request.into_writer();
        let mut scanner = UsageScanner::default();
        let mut whole = Vec::new();
        let is_list = method == "GET" && status.as_u16() == 200 && path.trim_end_matches('/').ends_with("/models");
        let mut sent_models = None;
        // What this request changed first, every later one of the conversation carries. It is stored as
        // soon as the answer begins: the person can stop that and type on, and Argus can end before it
        // hears of it.
        let mut to_store = rewritten.as_ref().filter(|r| r.new_changes > 0 && status.is_success());
        let relay = (|| -> std::io::Result<()> {
            writer.write_all(head.as_bytes())?;
            if is_list {
                let mut body = Vec::new();
                let read = (&mut reader).take(models::MAX_LIST as u64 + 1).read_to_end(&mut body);
                let readable = read.is_ok() && body.len() <= models::MAX_LIST && response_encoding.is_empty();
                let (body, sent) = self.models_out(body, readable, is_chatgpt_login(&headers));
                write_chunk(&mut writer, &body)?;
                // One that broke off must not look like a whole one to the client.
                read?;
                sent_models = sent;
            }
            let mut buf = vec![0u8; 16 * 1024];
            // While the model thinks, nothing arrives, and a client that left would only be missed at
            // its next word. So the client is asked for in between, and when it has gone the
            // provider's connection is closed: it stops thinking for nobody.
            let in_events = event_stream && response_encoding.is_empty();
            let mut last = Vec::new();
            loop {
                let read = match in_events {
                    true => in_turns(SILENCE, || reader.read(&mut buf)),
                    false => reader.read(&mut buf),
                };
                let n = match read {
                    Err(e) if in_events && e.kind() == std::io::ErrorKind::WouldBlock => {
                        if ends_an_event(&last) {
                            write_chunk(&mut writer, STILL_THERE)?;
                        }
                        continue;
                    }
                    read => read?,
                };
                if n == 0 {
                    break;
                }
                // Read the usage whatever the content type says: some backends
                // stream events without naming them as such.
                scanner.feed(&buf[..n]);
                if !event_stream && whole.len() < 8 * 1024 * 1024 {
                    whole.extend_from_slice(&buf[..n]);
                }
                write_chunk(&mut writer, &buf[..n])?;
                last.extend_from_slice(&buf[..n]);
                last.drain(..last.len().saturating_sub(4));
                if let Some(r) = to_store.take() {
                    let record = lock(&r.conv).record.clone();
                    self.store_record(&record);
                }
            }
            Ok(())
        })();
        // Closes the provider's connection when the answer was not read to its end.
        drop(reader);
        // A response that was not streamed carries its usage in the body.
        if scanner.usage.is_none() {
            if let Ok(response) = serde_json::from_slice(&whole) {
                scanner.read(&response);
            }
        }
        // A stream the client cut still used tokens: record what was seen.
        let usage = scanner.usage;
        if is_responses {
            eprintln!(
                "argus: {method} {path} {}{} | {note} | {} | usage {}",
                status.as_u16(),
                if retried {
                    format!(" (after {first_status})")
                } else {
                    String::new()
                },
                format!("{kind} {response_encoding}").trim(),
                match usage {
                    Some(u) => format!(
                        "in {} (cached {}) out {} (reasoning {})",
                        u.input_tokens, u.cached_input_tokens, u.output_tokens, u.reasoning_tokens
                    ),
                    None => "not found".to_string(),
                }
            );
        }
        // Recorded before the last chunk goes out, so a client that asks for
        // the numbers right after the answer ends sees them.
        if let Some(r) = &rewritten {
            let counted = self.count_withheld(r, &scanner.withheld);
            if let Some(usage) = usage {
                self.record_usage(r, usage);
            } else if let Some(record) = counted {
                // An answer can name such items and not say what it used.
                self.store_record(&record);
            } else if status.is_success() {
                // The answer broke off, as when the person types on. The next request goes on
                // with what this one decided, after a restart too.
                let record = lock(&r.conv).record.clone();
                self.store_record(&record);
            }
            if let Some(g) = &r.guardian {
                lock(&self.guardian_prev).ended(&g.parent, g.seq, self.now());
            }
            self.trace(&r.conv, r.trace.clone(), status.as_u16(), retried, usage);
        }
        let end: &[u8] = if relay.is_ok() {
            if let Some(sent) = sent_models {
                *lock(&self.models) = Some(sent);
            }
            b"0\r\n\r\n"
        } else {
            // The answer broke off. This server cannot close the connection, and
            // a client that hears nothing waits for the rest until its own time
            // limit (5 minutes in Codex). What is no chunk fails there at once.
            b"!\r\n"
        };
        let _ = writer.write_all(end).and_then(|_| writer.flush());
        drop(writer);
    }

    /// [`Daemon::rewrite`], with a panic taken as "forward the original".
    fn rewrite_safely(
        self: &Arc<Self>,
        plain: &[u8],
        thread: Option<&str>,
        origin: &Origin,
        again: bool,
    ) -> Option<Rewritten> {
        let daemon = self.clone();
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            daemon.rewrite(plain, thread, origin, again)
        }))
        .ok()
        .flatten()
    }

    /// Keep the trace of the request that just ended.
    fn trace(&self, conv: &Arc<Mutex<Conv>>, mut t: Trace, status: u16, retried: bool, usage: Option<Usage>) {
        let (key, trace) = {
            let c = lock(conv);
            t.status = status;
            t.retried = retried;
            if let Some(u) = usage {
                t.usage_found = true;
                t.input_tokens = u.input_tokens;
                t.cached_input_tokens = u.cached_input_tokens;
                t.output_tokens = u.output_tokens;
                t.reasoning_tokens = u.reasoning_tokens;
            }
            (c.key.clone(), t)
        };
        lock(&self.traces).push(&key, trace);
    }

    /// The traces of one conversation, oldest first.
    fn requests_of(&self, key: &str) -> Value {
        let traces = lock(&self.traces);
        let list: Vec<Value> = traces
            .by_conv
            .get(key)
            .map(|l| l.iter().map(Trace::to_json).collect())
            .unwrap_or_default();
        json!({ "thread": key, "known": traces.by_conv.contains_key(key), "requests": list })
    }

    // ---- MCP over HTTP ----------------------------------------------------

    /// The prompt templates, from `<data dir>/prompts`.
    fn templates(&self) -> Arc<crate::enhance::Templates> {
        let mut cache = lock(&self.templates);
        if let Some((at, t)) = cache.as_ref() {
            if at.elapsed() < TEMPLATES_FRESH {
                return t.clone();
            }
        }
        let t = Arc::new(crate::enhance::Templates::load(&self.cfg.data_dir.join("prompts")));
        *cache = Some((Instant::now(), t.clone()));
        t
    }

    /// Whether a graph tool call may have `root` indexed. Anything on this
    /// computer can call `/mcp`, a web page too, so only a checkout of a
    /// project Argus shows, or one it made for an issue.
    fn may_index(&self, root: &Path) -> bool {
        let made = self.cfg.data_dir.join("worktrees").canonicalize();
        made.is_ok_and(|made| root.starts_with(made))
            || self
                .with_projects(|projects, ctx| projects.infos(ctx))
                .iter()
                .any(|project| project.worktrees.iter().any(|checkout| checkout == root))
    }

    /// The folder that the conversation behind a graph tool call works in: the
    /// one its last request named, else the git repository Codex names with
    /// the call (a conversation whose requests did not come through here).
    /// `None` for a client that says neither.
    fn mcp_cwd(&self, message: &Value) -> Option<PathBuf> {
        let cwd = messages(message).iter().find_map(|m| {
            let thread = argus_mcp::asking_thread(m);
            let named = thread.and_then(|thread| lock(&self.histories).get(thread)?.cwd.clone());
            named.or_else(|| argus_mcp::workspace(m).map(PathBuf::from))
        })?;
        Some(cwd.canonicalize().unwrap_or(cwd))
    }

    /// The folder a graph tool call answers for: the one named in the URL (or
    /// the registered folder that holds it; with several, the one a path of the
    /// call lies in, else the first), else the registered folder that
    /// holds a file the call names by its absolute path (for that call), else
    /// the registered folder (ready or still being indexed: the call waits for
    /// it) that holds `cwd`, where the conversation that asks works
    /// ([`Daemon::mcp_cwd`]), or the newest one when nobody says who asks. When
    /// none holds that: the folder the asker last named a file of, else the one
    /// of the newest answered request, else the only one. No `cwd`: Argus knows
    /// nothing of the conversation that asks (its requests go to another
    /// provider, say), so what others work on is no answer to it. With it how
    /// that is known.
    fn mcp_repo(
        self: &Arc<Self>,
        query: &str,
        session: Option<&str>,
        own: Option<&Path>,
        cwd: Option<&Path>,
        message: &Value,
    ) -> (Option<Arc<Repo>>, Found) {
        let known = |root: PathBuf| lock(&self.repos).get(&root).cloned();
        let calls = messages(message);
        if let Some(root) = folder_asked(query, calls) {
            // The worktree of an issue is new when Claude Code asks about it:
            // indexed now, as for a conversation that works there. Until that
            // is done the call waits for it.
            let repo = known(root.clone()).or_else(|| {
                let root = root.canonicalize().ok()?;
                self.repo_for(&root, self.may_index(&root), false)
                    .or_else(|| known(root))
            });
            return (repo, Found::Sure);
        }
        let paths = named_paths(calls);
        // Conversations of one Codex program can share a session.
        let asker = calls.iter().find_map(argus_mcp::asking_thread).or(session);
        // A path decides for the call that names it. One call that reads a
        // file of another folder (a sibling checkout) must not move the asker
        // there: its later calls go by the working folder again.
        if let Some(repo) = paths.iter().find_map(|p| self.holding(p)) {
            if let Some(id) = asker {
                self.asks_about(id, &repo.root);
            }
            return (Some(repo), Found::Sure);
        }
        if let Some(repo) = cwd.and_then(|cwd| self.holding(cwd)) {
            return (Some(repo), Found::Sure);
        }
        // No conversation has said where it works (the daemon was restarted,
        // say), or it works above the folders that have a graph. The graph of
        // a folder elsewhere is no answer to it.
        let fits = |root: &PathBuf| own.is_none_or(|own| root.starts_with(own));
        let named = asker.and_then(|id| lock(&self.mcp_folders).get(id).cloned());
        let last = || lock(&self.last_repo).clone().filter(|_| cwd.is_some());
        let only = || {
            let repos = lock(&self.repos);
            (repos.len() == 1).then(|| repos.keys().next().cloned()).flatten()
        };
        let named = named.filter(fits).and_then(known);
        if named.is_some() {
            return (named, Found::Named);
        }
        let repo = last().filter(fits).and_then(known);
        (repo.or_else(|| only().filter(fits).and_then(known)), Found::Guessed)
    }

    /// The graph tools answer `asker` for the folder `root` where no call says another.
    fn asks_about(&self, asker: &str, root: &Path) {
        let mut folders = lock(&self.mcp_folders);
        if folders.len() >= 512 {
            folders.clear();
        }
        folders.insert(asker.to_string(), root.to_path_buf());
    }

    /// Somebody begins who will ask about `root`: its first index begins too.
    fn expect_calls(self: &Arc<Self>, root: &Path) {
        let Ok(root) = root.canonicalize() else { return };
        if self.holding(&root).is_none() && self.may_index(&root) {
            self.start_first_index(&root);
        }
    }

    /// The project `root` is a checkout of.
    fn project_of(&self, root: &Path) -> Option<argus_projects::ProjectInfo> {
        self.with_projects(|projects, ctx| projects.infos(ctx))
            .into_iter()
            .find(|project| project.root == root || project.worktrees.iter().any(|checkout| checkout == root))
    }

    /// What answers for `folder` in a checkout that is not indexed
    /// (auto-indexing is off, say): another one of its project, or at least
    /// the main one that still is being indexed.
    fn stand_in(&self, folder: &Path) -> Option<Arc<Repo>> {
        let root = folder.ancestors().find(|dir| dir.join(".git").exists());
        let root = root.unwrap_or(folder);
        self.other_checkout(root)
            .or_else(|| self.holding(&self.project_of(root)?.root))
    }

    /// Another checkout of the project of `root` that has a graph: the one last
    /// answered from, else the main one, else any. A graph of another project
    /// is no answer.
    fn other_checkout(&self, root: &Path) -> Option<Arc<Repo>> {
        let mut others = self.other_checkouts(root);
        let last = lock(&self.last_repo).clone();
        // Stable: after the one last answered from, the main one comes first.
        others.sort_by_key(|repo| Some(&repo.root) != last.as_ref());
        // One that is busy is ready: an index does not hold its folder.
        let ready = |repo: &Arc<Repo>| lock_now(&repo.state).is_none_or(|state| matches!(*state, RepoState::Ready(_)));
        others.into_iter().find(ready)
    }

    /// The other checkouts of the project of `root` that are on the list, the
    /// main one first.
    fn other_checkouts(&self, root: &Path) -> Vec<Arc<Repo>> {
        let Some(project) = self.project_of(root) else {
            return Vec::new();
        };
        let mut checkouts = project.worktrees;
        if !checkouts.contains(&project.root) {
            checkouts.insert(0, project.root);
        }
        let repos = lock(&self.repos);
        let others = checkouts.iter().filter(|checkout| *checkout != root);
        others.filter_map(|checkout| repos.get(checkout).cloned()).collect()
    }

    /// Let `repo` and the other checkouts of its project know what each of
    /// them learned. It waits for graphs that are busy.
    fn share_facts(&self, repo: &Repo) {
        for other in self.other_checkouts(&repo.root) {
            for (from, to) in [(&*other, repo), (repo, &*other)] {
                if let Err(e) = tell(from, to) {
                    let (from, to) = (from.root.display(), to.root.display());
                    eprintln!("argus: what was learned in {from} could not be stored for {to}: {e:#}");
                }
            }
        }
    }

    /// [`Daemon::share_facts`] in a thread of its own, as it waits for the graph that the caller
    /// holds.
    fn share_facts_soon(&self, repo: &Arc<Repo>) {
        if let (Some(daemon), repo) = (self.me.upgrade(), repo.clone()) {
            std::thread::spawn(move || daemon.share_facts(&repo));
        }
    }

    /// Answer one graph tool call from the graph of `repo`. Every way this
    /// can go without the graph (no folder, a folder still being indexed or
    /// that could not be, a graph other calls keep busy) is an answer that
    /// says so, not an error: the client's turn goes on, and the model knows
    /// to ask again or to read the files. `waited` is the time spent waiting
    /// for the folder, before the tool ran.
    fn mcp_call(
        &self,
        repo: Option<&Arc<Repo>>,
        asked: Asker,
        name: &str,
        args: &Value,
        waited: &mut Duration,
    ) -> Result<String> {
        let started = Instant::now();
        let Some(repo) = repo else {
            let folder = asked.folder.or(asked.cwd);
            let folder = folder.map_or("the working folder".into(), Path::to_string_lossy);
            // A fact is not kept in the graph of another checkout: see below.
            let about = asked.folder.filter(|_| name != "retain_memory");
            if let Some(other) = about.and_then(|about| self.stand_in(about)) {
                // The line below says whose answer it is.
                let sure = Asker {
                    found: Found::Sure,
                    ..asked
                };
                let answer = self.mcp_call(Some(&other), sure, name, args, waited)?;
                return Ok(format!(
                    "note: {folder} has no graph of its own; this answer is about {} (another checkout, maybe another branch).\n{answer}",
                    other.root.display()
                ));
            }
            let Some(about) = asked.folder else {
                return Ok("It is not known here where you work, so the graph has no answer. To ask about a project that has a graph, name a file in it by its absolute path. Else read the files instead.\n".to_string());
            };
            return Ok(match self.indexes_itself(about) {
                Some(_) => format!(
                    "No indexed folder holds {folder}, so the graph has no answer yet. A folder is indexed the first time Codex works in a git repository in it (or add it on the Argus page); ask again in a minute, and read the files for this step.\n"
                ),
                None => format!(
                    "No indexed folder holds {folder}, so the graph has no answer. It gets a graph only when it is added on the Argus page. Read the files instead.\n"
                ),
            });
        };
        if asked.found != Found::Sure {
            // A fact would be lost or wrong in another project.
            if asked.found == Found::Guessed && name == "retain_memory" {
                return Ok("Not stored: it is not clear which project this is about. Name a file of that project by its absolute path first (in get_file_outline, say), then store it again.\n".to_string());
            }
            let sure = Asker {
                found: Found::Sure,
                ..asked
            };
            let answer = self.mcp_call(Some(repo), sure, name, args, waited)?;
            let why = match asked.folder {
                Some(folder) => format!("one of the folders in {}", folder.display()),
                None => "as it is not known here where you work".to_string(),
            };
            return Ok(format!(
                "note: this answer is about {}, {why}. To ask about another folder, name a file in it by its absolute path.\n{answer}",
                repo.root.display()
            ));
        }
        // A folder still being indexed: wait for it rather than fail.
        let indexing = || lock_now(&repo.state).is_some_and(|s| matches!(*s, RepoState::Indexing));
        let deadline = started + MCP_INDEX_WAIT;
        while indexing() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        if indexing() {
            // Its first index is not ready yet: answer from another
            // checkout's graph, and say so.
            // A fact to keep waits for its own graph: in another one it would be lost or wrong.
            let other = (name != "retain_memory")
                .then(|| self.other_checkout(&repo.root))
                .flatten();
            if let Some(other) = other {
                if let Some(mut state) = lock_within(&other.state, Duration::from_secs(5)) {
                    if let RepoState::Ready(server) = &mut *state {
                        *waited = started.elapsed();
                        server.set_cwd(asked.cwd.map(Path::to_path_buf));
                        server.set_for_others(asked.for_others);
                        let answer = server.call_in(asked.by, name, args)?;
                        return Ok(format!(
                            "note: {} is still being indexed; this answer comes from the graph of {} (another checkout, maybe another branch).\n{answer}",
                            repo.root.display(),
                            other.root.display()
                        ));
                    }
                }
            }
        }
        let state = lock_within(&repo.state, MCP_LOCK_WAIT);
        *waited = started.elapsed();
        let Some(mut state) = state else {
            return Ok(format!(
                "The graph of {} is busy with other calls and did not come free in {} seconds, so nothing was looked up. Ask again in a moment, one call at a time, or read the files for this step.\n",
                repo.root.display(),
                MCP_LOCK_WAIT.as_secs()
            ));
        };
        match &mut *state {
            RepoState::Ready(server) => {
                server.set_cwd(asked.cwd.map(Path::to_path_buf));
                server.set_for_others(asked.for_others);
                let answer = server.call_in(asked.by, name, args);
                if name == "retain_memory" {
                    self.share_facts_soon(repo);
                }
                // The graph is let go first: the team's lines need the list of projects.
                drop(state);
                // In front of what the tool said, the same answer as before or a new one.
                answer.map(|answer| self.with_team_notes(&repo.root, asked.cwd, name, args, answer))
            }
            RepoState::Indexing => Ok(format!(
                "{} is still being indexed (a large folder takes a few minutes the first time), so the graph has no answer yet. Ask again shortly, and read the files for this step.\n",
                repo.root.display()
            )),
            RepoState::Failed(e) => Ok(format!(
                "{} could not be indexed, so its graph has no answer: {e}. On the Argus page, press Re-index for the folder; if it fails again, remove the folder, delete its graph under Graphs on disk, and add it again. Read the files for this step.\n",
                repo.root.display()
            )),
        }
    }

    /// The name under which the graph tools remember what they answer to a
    /// `tools/call`: the Codex thread that asks, in a stretch of its history
    /// that nothing left. So no answer points to one that a compaction took
    /// away. `None` when nobody can tell: another client, or a thread whose
    /// requests do not go through Argus.
    fn mcp_asker(&self, message: &Value) -> Option<String> {
        let thread = argus_mcp::thread(message)?;
        let stretch = lock(&self.histories).get(thread)?.stretch;
        Some(format!("{thread} {stretch}"))
    }

    /// The answer to a `tools/call` never arrived: no later one may point to it.
    fn mcp_undelivered(&self, message: &Value) {
        if let Some(thread) = argus_mcp::thread(message) {
            if let Some(history) = lock(&self.histories).get_mut(thread) {
                history.stretch += 1;
            }
        }
    }

    fn mcp(self: &Arc<Self>, mut request: Request) {
        if *request.method() != Method::Post {
            // No server-initiated stream is offered.
            let _ = request.respond(Response::empty(405));
            return;
        }
        // Where others may reach the daemon (a container), they know it by
        // names it does not know itself.
        let only_here = self.bound.get().is_none_or(|here| here.ip().is_loopback());
        if let Some(why) = self.foreign(&request, !only_here) {
            return respond_json(request, 403, &json!({ "error": why }));
        }
        let url = request.url().to_string();
        let (_, query) = split_url(&url);
        // Streamable HTTP sessions: an id is given with the answer to
        // `initialize` and sent back by the client with every later request.
        // The folder a session last named a file of is remembered per id. An
        // id this daemon did not give (one from before a restart) is taken as
        // it is.
        let mut session = request
            .headers()
            .iter()
            .find(|h| h.field.equiv("Mcp-Session-Id"))
            .map(|h| h.value.as_str().to_string())
            .filter(|v| !v.is_empty() && v.len() <= 128);
        let mut text = String::new();
        if request
            .as_reader()
            .take(8 * 1024 * 1024)
            .read_to_string(&mut text)
            .is_err()
        {
            return respond_json(request, 400, &json!({ "error": "unreadable body" }));
        }
        let Ok(message) = serde_json::from_str::<Value>(&text) else {
            return respond_json(
                request,
                400,
                &json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "invalid JSON" } }),
            );
        };
        if message.as_array().is_some_and(Vec::is_empty) {
            return respond_json(
                request,
                200,
                &json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32600, "message": "an empty batch" } }),
            );
        }
        let initialize = |m: &Value| m.get("method").and_then(Value::as_str) == Some("initialize");
        let initializing = messages(&message).iter().any(initialize);
        let issued = (session.is_none() && initializing).then(new_session_id);
        if issued.is_some() {
            session = issued.clone();
        }
        let own = self.mcp_cwd(&message);
        let named = folder_asked(query, messages(&message)).or_else(|| own.clone());
        let says_who = messages(&message).iter().any(|m| argus_mcp::asking_thread(m).is_some());
        let newest = || lock(&self.last_cwd).clone().filter(|_| !says_who);
        let cwd = own.clone().or_else(newest);
        // Only a call needs a graph, and may wait for it. Codex 0.180 begins without the tools of
        // a server that takes longer than a second to say which it has.
        let calls = |m: &Value| m.get("method").and_then(Value::as_str) == Some("tools/call");
        let (repo, found) = match messages(&message).iter().any(calls) {
            true => self.mcp_repo(query, session.as_deref(), own.as_deref(), cwd.as_deref(), &message),
            false => (None, Found::Sure),
        };
        // A client that never says who asks is told nothing of it.
        let found = if says_who || own.is_some() { found } else { Found::Sure };
        let expected = named_folders(query);
        if initializing && repo.is_none() && !expected.is_empty() {
            let daemon = self.clone();
            std::thread::spawn(move || expected.iter().for_each(|root| daemon.expect_calls(root)));
        }
        let folder = repo
            .as_ref()
            .map_or("(no folder)".to_string(), |r| r.root.display().to_string());
        let without_memory = is_without_memory(query);
        let is_open = repo.is_some() && is_open(query, messages(&message));
        // The calls of this message, for the log when the answer cannot be
        // delivered.
        let mut made: Vec<(String, Duration)> = Vec::new();
        let mut call = |asker: Option<String>, name: &str, args: &Value| -> Result<String> {
            let started = Instant::now();
            let mut waited = Duration::ZERO;
            // A panic in a tool is an answered error with its reason in the
            // log, not a connection closed without a word.
            let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let asked = Asker {
                    folder: named.as_deref(),
                    cwd: cwd.as_deref(),
                    by: asker.as_deref(),
                    found,
                    for_others: without_memory,
                };
                let answer = self.mcp_call(repo.as_ref(), asked, name, args, &mut waited)?;
                Ok(match is_open {
                    true => format!(
                        "note: this answer is about {folder}. To ask about another folder, name a file in it by its absolute path, or search it with grep.\n{answer}"
                    ),
                    false => answer,
                })
            }))
            .unwrap_or_else(|panic| Err(anyhow!("internal error in {name}: {}", panic_text(panic.as_ref()))));
            let took = started.elapsed();
            made.push((name.to_string(), took));
            match &answer {
                Err(e) => eprintln!(
                    "argus: graph tool {name} in {folder} failed after {:.1}s ({}): {e:#}",
                    took.as_secs_f64(),
                    argus_mcp::shape(args)
                ),
                Ok(_) if took > MCP_SLOW => eprintln!(
                    "argus: graph tool {name} in {folder} took {:.1}s ({:.1}s of it waiting for the folder's graph)",
                    took.as_secs_f64(),
                    waited.as_secs_f64()
                ),
                Ok(_) => {}
            }
            let mut calls = lock(&self.mcp_calls);
            if calls.len() >= MCP_CALLS_KEPT {
                calls.pop_front();
            }
            calls.push_back(json!({
                "at": self.now(),
                "tool": name,
                "folder": folder,
                "seconds": (took.as_secs_f64() * 10.0).round() / 10.0,
                "waited": (waited.as_secs_f64() * 10.0).round() / 10.0,
                "arguments": argus_mcp::shape(args),
                "outcome": match &answer {
                    Ok(_) => "answered".to_string(),
                    Err(e) => format!("failed: {e:#}"),
                },
            }));
            answer
        };
        let mut reply = |m: &Value| {
            let answer = argus_mcp::reply(m, &mut |name, args| {
                if without_memory && argus_mcp::MEMORY_TOOLS.contains(&name) {
                    return Ok(argus_mcp::MEMORY_CLOSED.to_string());
                }
                call(self.mcp_asker(m), name, args)
            });
            match without_memory {
                true => answer.map(argus_mcp::without_memory),
                false => answer,
            }
        };
        let answer = match &message {
            Value::Array(batch) => {
                let replies: Vec<Value> = batch.iter().filter_map(&mut reply).collect();
                (!replies.is_empty()).then_some(Value::Array(replies))
            }
            single => reply(single),
        };
        let delivered = match answer {
            Some(v) => {
                let mut response = Response::from_string(v.to_string()).with_status_code(200);
                if let Some(h) = header("Content-Type", "application/json") {
                    response = response.with_header(h);
                }
                if let Some(h) = issued.as_deref().and_then(|id| header("Mcp-Session-Id", id)) {
                    response = response.with_header(h);
                }
                request.respond(response)
            }
            None => request.respond(Response::empty(202)),
        };
        // The client had gone (its own time limit, a cancelled turn): it
        // shows the call as failed, and never saw the answer. Say so in the
        // log, and point no later call to it.
        if let Err(e) = delivered {
            for (name, took) in &made {
                eprintln!(
                    "argus: graph tool {name} in {folder}: the client had gone when the answer was ready after {:.1}s ({e})",
                    took.as_secs_f64()
                );
                if let Some(entry) = lock(&self.mcp_calls)
                    .iter_mut()
                    .rev()
                    .find(|c| c["tool"] == name.as_str())
                {
                    entry["outcome"] = json!("answered, but the client had gone");
                }
            }
            match &message {
                Value::Array(batch) => batch.iter().for_each(|m| self.mcp_undelivered(m)),
                single => self.mcp_undelivered(single),
            }
        }
    }

    // ---- the page and its API ----------------------------------------------

    fn repo_json(&self, repo: &Repo) -> Value {
        // A graph that a call or a request is using is not waited for: only
        // a ready folder is held that long, and its last counts are shown.
        let state = lock_now(&repo.state);
        let (word, detail, stats) = match state.as_deref() {
            // Deleted or moved since it was added: its graph is stale, and no
            // request can come from it any more.
            _ if !repo.root.is_dir() => (
                "missing",
                "The folder no longer exists (deleted or moved). Remove it from the list.".to_string(),
                Vec::new(),
            ),
            None => {
                let stats = lock(&repo.stats).clone();
                // They are read before it is ready for the first time.
                let word = if stats.is_empty() { "indexing" } else { "ready" };
                (word, String::new(), stats)
            }
            Some(RepoState::Indexing) => ("indexing", String::new(), Vec::new()),
            Some(RepoState::Failed(e)) => ("failed", e.clone(), Vec::new()),
            Some(RepoState::Ready(server)) => {
                let stats = server.store().stats().unwrap_or_default();
                *lock(&repo.stats) = stats.clone();
                ("ready", String::new(), stats)
            }
        };
        drop(state);
        let stat = |k: &str| stats.iter().find(|(n, _)| n == k).map(|(_, v)| *v).unwrap_or(0);
        let bulky: Vec<Value> = lock(&repo.bulky)
            .iter()
            .map(|d| {
                let file = repo.root.join(d.ignore_file(&repo.root));
                json!({ "path": d.path, "bytes": d.bytes, "files": d.files, "reason": d.reason, "ignore_line": d.ignore_line(), "ignore_file": file.to_string_lossy() })
            })
            .collect();
        json!({
            "root": repo.root.to_string_lossy(),
            "name": repo.root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
            "state": word,
            "detail": detail,
            "files": stat("files"),
            "symbols": stat("symbols"),
            "services": stat("services"),
            "memories": stat("memories"),
            "bulky": bulky,
            "index_seconds": *lock(&repo.index_seconds),
            "graph_dir": crate::graphs::dir_name(&repo.root),
        })
    }

    /// The graph folders on disk (sizes read at most once a minute) with
    /// whether the daemon lists the folder each was built for and whether that
    /// folder still exists. A report: nothing is deleted here.
    fn graphs_json(&self) -> Value {
        let fresh = {
            let mut cache = lock(&self.graph_sizes);
            if cache
                .as_ref()
                .is_none_or(|(at, _)| at.elapsed() > Duration::from_secs(60))
            {
                *cache = Some((Instant::now(), crate::graphs::list(&self.cfg.data_dir)));
            }
            cache.as_ref().map(|(_, g)| g.clone()).unwrap_or_default()
        };
        let listed: std::collections::HashSet<String> =
            lock(&self.repos).keys().map(|r| crate::graphs::dir_name(r)).collect();
        let rows: Vec<Value> = fresh
            .iter()
            .map(|g| {
                json!({
                    "dir": g.name,
                    "path": self.cfg.data_dir.join("graphs").join(&g.name).to_string_lossy(),
                    "root": g.root.as_ref().map(|r| r.to_string_lossy().to_string()),
                    "bytes": g.bytes,
                    "listed": listed.contains(&g.name),
                    "exists": g.root.as_ref().map(|r| r.is_dir()),
                })
            })
            .collect();
        let unused = |r: &Value| r["listed"] == false;
        let (n, bytes) = rows
            .iter()
            .filter(|r| unused(r))
            .fold((0u64, 0u64), |(n, b), r| (n + 1, b + r["bytes"].as_u64().unwrap_or(0)));
        json!({
            "graphs": rows,
            "total_bytes": rows.iter().map(|r| r["bytes"].as_u64().unwrap_or(0)).sum::<u64>(),
            "unlisted": n,
            "unlisted_bytes": bytes,
        })
    }

    /// The compaction what-if from the rollouts of the last 30 days, read only
    /// and never inside `status()`: cached in memory for ten minutes and made
    /// again when a rollout changed. The answer says nothing about the
    /// configuration, which Argus never writes.
    fn compact_whatif(&self) -> Result<Value> {
        self.cached_whatif(&self.compact_cache, |home, days| {
            let opts = argus_usage::compact::Options {
                config: argus_usage::compact::read_config(home),
                ..Default::default()
            };
            serde_json::to_value(argus_usage::compact::whatif(home, days, None, &opts))
        })
    }

    /// The checkpoint-trim what-if, read only and cached like the compaction one.
    fn trim_whatif(&self) -> Result<Value> {
        self.cached_whatif(&self.trim_cache, |home, days| {
            let opts = argus_usage::trim::Options {
                count: argus_retrieve::budget::count,
                ..Default::default()
            };
            serde_json::to_value(argus_usage::trim::whatif(home, days, None, &opts))
        })
    }

    /// A what-if over the rollouts of the last 30 days, kept in `cache` for ten
    /// minutes and made again when a rollout changed.
    fn cached_whatif(
        &self,
        cache: &Mutex<Option<(String, Instant, Value)>>,
        make: impl FnOnce(&Path, i64) -> serde_json::Result<Value>,
    ) -> Result<Value> {
        let home = self.need_codex_home()?;
        let days = 30;
        let mut signature = String::new();
        for f in argus_usage::rollout_files(home, unix_now() - days * 86_400) {
            let m = std::fs::metadata(&f).ok();
            let mtime = m
                .as_ref()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            signature.push_str(&format!("{}:{}:{};", f.display(), mtime, m.map_or(0, |m| m.len())));
        }
        if let Some((sig, at, value)) = lock(cache).as_ref() {
            if *sig == signature && at.elapsed() < Duration::from_secs(600) {
                return Ok(value.clone());
            }
        }
        let value = make(home, days)?;
        *lock(cache) = Some((signature, Instant::now(), value.clone()));
        Ok(value)
    }

    /// Whether [`Daemon::compact_whatif`] may have a session to show, told from
    /// the stored records of the last 30 days: no rollout is read here. The
    /// limits are the what-if's own, lower than those of the note on long
    /// sessions ([`long_sessions`]). A record without a count of its requests
    /// (an imported session) counts when so few requests of that size could
    /// not have added up to its input. Sessions that are in no record (they
    /// did not go through Argus and were not imported) are not seen. What the
    /// what-if itself said last is believed until a longer session is recorded.
    fn whatif_available(&self, records: &[UsageRecord], now: i64) -> bool {
        use argus_usage::compact::{LONG_SESSION_MEAN_INPUT, LONG_SESSION_REQUESTS};
        if self.codex_home_there().is_none() {
            return false;
        }
        let mut since = now - WINDOW_SECONDS;
        if let Some((_, _, said)) = lock(&self.compact_cache).as_ref() {
            if said["sessions"].as_array().is_some_and(|s| !s.is_empty()) {
                return true;
            }
            since = since.max(said["generated_at"].as_i64().unwrap_or(0));
        }
        // The input first: the count of requests is inside a long JSON text.
        let least = LONG_SESSION_REQUESTS as i64 * LONG_SESSION_MEAN_INPUT;
        let long = |n: u64, r: &UsageRecord| n >= LONG_SESSION_REQUESTS && mean_input(r, n) > LONG_SESSION_MEAN_INPUT;
        records
            .iter()
            .filter(|r| r.input_tokens > least && r.mode != BACKGROUND_MODE)
            .filter(|r| r.finished_at.max(r.started_at) >= since)
            .any(|r| argus_usage::stored_requests(r).is_none_or(|n| long(n, r)))
    }

    /// What Argus and its tests save ([`argus_usage::proof`]): over `window`, the
    /// stored records started in the last 30 days, and for today over those of
    /// `records` whose last request was today. Kept for [`PROOF_FRESH_SECONDS`]
    /// and made again at once when a setting its words depend on changed, so a
    /// test just switched on is not called off, or when a conversation is new.
    fn proof(&self, records: &[UsageRecord], window: &[UsageRecord], settings: &Settings, now: i64) -> Value {
        let today = day_start(now);
        let (batch, focus) = (trial_name(settings.batch_reads), trial_name(settings.focus_line));
        let map = trial_name(settings.working_map);
        let made_for = format!(
            "{} {batch} {focus} {map} {} {} {today} {}",
            settings.holdout_share,
            settings.inject_context,
            settings.enhance_prompts,
            records.len()
        );
        // Held while it is made: a second caller waits for it instead of making it too.
        let mut cache = lock(&self.proof_cache);
        if let Some((key, at, value)) = cache.as_ref() {
            if *key == made_for && (0..PROOF_FRESH_SECONDS).contains(&(now - at)) {
                return value.clone();
            }
        }
        let last_day: Vec<&UsageRecord> = records
            .iter()
            .filter(|r| if r.finished_at > 0 { r.finished_at } else { r.started_at } >= today)
            .collect();
        let proofs = argus_usage::proof::all(
            &window.iter().collect::<Vec<_>>(),
            &last_day,
            WINDOW_SECONDS / 86_400,
            settings.holdout_share,
            batch,
            focus,
            map,
            !settings.inject_context,
            // The lines need the enhancer; the map does not.
            !settings.enhance_prompts,
            now,
        );
        let value = serde_json::to_value(proofs).unwrap_or(Value::Null);
        *cache = Some((made_for, now, value.clone()));
        value
    }

    /// Delete the graphs no listed folder uses (see [`crate::graphs::unused`]):
    /// on the page's button, and once a day when `prune_graphs_days` is set.
    fn prune_graphs(&self, days: u32) -> Value {
        let listed: std::collections::HashSet<String> =
            lock(&self.repos).keys().map(|r| crate::graphs::dir_name(r)).collect();
        let deleted = crate::graphs::prune(&self.cfg.data_dir, &listed, days, std::time::SystemTime::now());
        *lock(&self.graph_sizes) = None;
        let bytes: u64 = deleted.iter().map(|(_, b)| b).sum();
        if !deleted.is_empty() {
            eprintln!(
                "argus: deleted {} unused graph(s), {} MB, unused for {days} day(s) or their folder gone",
                deleted.len(),
                bytes / 1_048_576
            );
        }
        json!({ "deleted": deleted.iter().map(|(n, _)| n).collect::<Vec<_>>(), "bytes": bytes, "days": days })
    }

    /// Delete the graph folder of a project folder or by name, after a person
    /// asked: refused for a listed folder. Returns the bytes freed.
    fn delete_graph(&self, root: Option<&Path>, dir: Option<&str>) -> Result<Value> {
        let name = match (dir, root) {
            (Some(d), _) => d.to_string(),
            (None, Some(r)) => crate::graphs::dir_name(r),
            (None, None) => bail!("`path` or `dir` is required"),
        };
        let listed: std::collections::HashSet<String> =
            lock(&self.repos).keys().map(|r| crate::graphs::dir_name(r)).collect();
        let bytes = crate::graphs::delete(&self.cfg.data_dir, &name, &listed)?;
        *lock(&self.graph_sizes) = None;
        Ok(json!({ "deleted": name, "bytes": bytes }))
    }

    /// The certificates and the proxy of the calls to the provider, for the log.
    pub fn outbound(&self) -> &argus_core::outbound::Outbound {
        self.agent.outbound()
    }

    fn status(&self) -> Value {
        // The list is copied first: reading a folder's state can wait for a
        // call that uses its graph, and nothing else may wait for the list
        // meanwhile (every graph tool message and request reads it).
        let listed: Vec<Arc<Repo>> = lock(&self.repos).values().cloned().collect();
        let repos: Vec<Value> = listed.iter().map(|r| self.repo_json(r)).collect();
        let mut records = self.usage.list_usage(0).unwrap_or_else(|e| {
            eprintln!("argus: the usage log could not be read: {e:#}");
            Vec::new()
        });
        // Every number below reads the same records, with Codex's background
        // sessions of older versions told apart.
        classify_stored(&mut records);
        let monitor_of = |r: &UsageRecord| -> MonitorJson { serde_json::from_str(&r.monitor).unwrap_or_default() };
        // Sessions of an `argus ab` run: listed, and kept out of the cards, before
        // and after and the long-session note (the holdout comparison never
        // has them: an ab run holds nobody out).
        let ab_run = |r: &UsageRecord| monitor_of(r).ab_arm.is_some();
        let now = self.now();
        let window: Vec<UsageRecord> = records
            .iter()
            .filter(|r| r.started_at >= now - WINDOW_SECONDS)
            .cloned()
            .collect();
        // Live conversations: requests, what they saved, folder, and whether
        // they belong to an `argus ab` run. This list is copied first too: one
        // whose request waits for a graph would else keep it from all others.
        let convs: Vec<Arc<Mutex<Conv>>> = lock(&self.convs).values().cloned().collect();
        let until = Instant::now() + STATUS_WAIT;
        let live: HashMap<String, (u64, Saved, Option<String>, bool)> = convs
            .iter()
            .filter_map(|c| {
                let c = lock_within(c, until.saturating_duration_since(Instant::now()))?;
                let of = (
                    c.requests,
                    c.session.saved.clone(),
                    c.repo.as_ref().map(|p| p.to_string_lossy().to_string()),
                    c.carried.monitor.ab_arm.is_some(),
                );
                Some((c.record.id.clone(), of))
            })
            .collect();
        // Totals per mode: what past sessions cost, and what sessions through the proxy cost.
        let mut by_mode: BTreeMap<String, [i64; 5]> = BTreeMap::new();
        // Codex's background requests are not sessions anyone worked in.
        for r in records.iter().filter(|r| r.mode != BACKGROUND_MODE) {
            let mode = if is_proxy_mode(&r.mode) && ab_run(r) {
                "ab".to_string()
            } else if r.mode.is_empty() {
                "other".to_string()
            } else {
                r.mode.clone()
            };
            let t = by_mode.entry(mode).or_insert([0; 5]);
            t[0] += 1;
            t[1] += r.input_tokens;
            t[2] += r.cached_input_tokens;
            t[3] += r.output_tokens;
            t[4] += r.reasoning_tokens;
        }
        let modes: Vec<Value> = by_mode
            .iter()
            .map(|(mode, t)| json!({ "mode": mode, "sessions": t[0], "input_tokens": t[1], "cached_input_tokens": t[2], "output_tokens": t[3], "reasoning_tokens": t[4] }))
            .collect();
        // The cards of tool output and packs, since the daemon started:
        // sessions of an `argus ab` run are left out, as from the others.
        let mut saved = Saved::default();
        for (_, s, _, _) in live.values().filter(|(_, _, _, ab)| !ab) {
            saved.outputs_shortened += s.outputs_shortened;
            saved.tokens_before += s.tokens_before;
            saved.tokens_after += s.tokens_after;
            saved.contexts_added += s.contexts_added;
            saved.context_tokens += s.context_tokens;
            saved.contexts_known += s.contexts_known;
            saved.contexts_over_budget += s.contexts_over_budget;
            saved.contexts_too_large += s.contexts_too_large;
            saved.contexts_retired += s.contexts_retired;
            saved.maps_added += s.maps_added;
            saved.maps_would_add += s.maps_would_add;
            saved.batch_lines += s.batch_lines;
            saved.focus_lines += s.focus_lines;
            saved.note_tokens += s.note_tokens;
            saved.typed_messages += s.typed_messages;
            saved.prompt_tokens += s.prompt_tokens;
            saved.wrapped = saved.wrapped.plus(&s.wrapped);
        }
        // Packs a conversation added, from its ledger as well: a session of
        // v0.0.2 had no pack counts, and a pack restored after a restart is
        // not counted again, while its retirement is. The packs a copy took
        // over are its parent's.
        let packs_added_of = |m: &MonitorJson| -> u64 {
            let in_ledger = m.ledger.contexts.values().filter(|added| **added).count() as u64;
            let taken_over = m.copy.as_ref().map_or(0, |copy| copy.packs);
            m.packs_added.max(in_ledger.saturating_sub(taken_over))
        };
        let mut recent: Vec<&UsageRecord> = records.iter().filter(|r| is_proxy_mode(&r.mode)).collect();
        recent.sort_by_key(|r| std::cmp::Reverse(r.finished_at));
        // One row per stored session, newest first. The note on long sessions
        // reads all of them; the table shows a window (below).
        let all_rows: Vec<Value> = recent
            .iter()
            .map(|r| {
                let current = live.get(&r.id).cloned();
                let (s, repo) = current
                    .as_ref()
                    .map(|(_, s, repo, _)| (s.clone(), repo.clone()))
                    .unwrap_or_default();
                let m = monitor_of(r);
                let net = r.removed_tokens_sent - r.added_tokens_sent;
                let share = if r.input_tokens + net > 0 {
                    net as f64 / (r.input_tokens + net) as f64
                } else {
                    0.0
                };
                // A session recorded before v0.0.2 stored no request count:
                // unknown (null), not 0, unless it is live in this daemon.
                let stored = argus_usage::stored_requests(r);
                let requests = match (current.as_ref().map(|(n, _, _, _)| *n), stored) {
                    (None, None) => None,
                    (live, stored) => Some(live.unwrap_or(0).max(stored.unwrap_or(0))),
                };
                let mut row = json!({
                    "id": r.session_id, "task": r.task, "model": r.model, "repo": repo, "mode": r.mode,
                    "background": m.background,
                    "ab_arm": m.ab_arm,
                    "requests": requests,
                    "mean_input_tokens": requests.map(|n| mean_input(r, n)),
                    "packs_added": packs_added_of(&m), "packs_known": m.packs_known,
                    "packs_over_budget": m.packs_over_budget, "packs_too_large": m.packs_too_large,
                    "packs_retired": m.packs_retired, "packs_no_graph": m.packs_no_graph,
                    "started_at": r.started_at, "finished_at": r.finished_at,
                    "input_tokens": r.input_tokens, "cached_input_tokens": r.cached_input_tokens,
                    "output_tokens": r.output_tokens, "reasoning_tokens": r.reasoning_tokens,
                    "recommended_level": r.recommended_level,
                    "applied_level": applied_level(r),
                    "effort": m.effort,
                    "outputs_shortened": s.outputs_shortened, "tokens_before": s.tokens_before, "tokens_after": s.tokens_after,
                    "contexts_added": s.contexts_added, "context_tokens": s.context_tokens,
                    "removed_tokens_sent": r.removed_tokens_sent, "added_tokens_sent": r.added_tokens_sent,
                    "net_tokens": net, "net_share": share,
                    "proxy_breaks": m.prefix.proxy_breaks, "client_breaks": m.prefix.client_breaks,
                    "first_proxy_break_item": m.prefix.first_proxy_break_item,
                    // The old names, for one release (clients of 0.0.x read them).
                    "lge_breaks": m.prefix.proxy_breaks, "first_lge_break_item": m.prefix.first_proxy_break_item,
                    "cold_restarts": m.cold_restarts, "cold_tokens": m.cold_tokens, "raw_retries": m.raw_retries,
                });
                row["prompts_rewritten"] = json!(m.ledger.prompts.values().flatten().count());
                if let Some(withheld) = m.withheld.counts() {
                    row["withheld_reasoning"] = withheld;
                }
                row
            })
            .collect();

        // The table: the newest ORDINARY_ROWS sessions that are not Codex's
        // background ones, and the newest BACKGROUND_ROWS of those, so that
        // hundreds of approvals cannot push a long session out of it.
        let long_sessions = long_sessions(&all_rows);
        let (mut ordinary, mut background) = (0usize, 0usize);
        let sessions: Vec<Value> = all_rows
            .iter()
            .filter(|row| {
                let (count, limit) = if row["mode"] == BACKGROUND_MODE {
                    (&mut background, BACKGROUND_ROWS)
                } else {
                    (&mut ordinary, ORDINARY_ROWS)
                };
                *count += 1;
                *count <= limit
            })
            .cloned()
            .collect();

        let settings = lock(&self.settings).clone();
        let (totals, _) = rule_totals(&window, &settings.rule_since);
        let rules: Vec<Value> = RuleId::ALL
            .iter()
            .map(|rule| {
                let id = rule.as_str();
                let stats = totals.get(id).copied().unwrap_or_default();
                let (rate, healthy, _) = rule_rate(&stats);
                json!({
                    "id": id,
                    "kind": match rule.kind() { RuleKind::Lossy => "lossy", RuleKind::Lossless => "lossless", RuleKind::MeasureOnly => "measure_only" },
                    "mode": settings.rules.get(*rule),
                    "effective_mode": settings.effective_mode(*rule),
                    "demoted": settings.demoted.get(id),
                    "since": settings.rule_since.get(id),
                    "stats": stats,
                    "rate": rate,
                    "healthy": healthy,
                })
            })
            .collect();
        let cohorts: Vec<Value> = cohort_totals(&window)
            .into_iter()
            .map(|(cohort, c)| json!({ "cohort": cohort, "reads": c.reads, "would_save_tokens": c.would_save_tokens, "patched_within_5": c.patched_within_5 }))
            .collect();
        let mut holdout = serde_json::to_value(argus_usage::compare_arms(&window)).unwrap_or(Value::Null);
        holdout["share"] = json!(settings.holdout_share);
        let proof = self.proof(&records, &window, &settings, now);

        // The cache monitor over every proxy session.
        let (mut proxy_breaks, mut client_breaks, mut raw_retries, mut cold_restarts, mut cold_tokens) =
            (0, 0, 0, 0, 0);
        // First requests that already had a history: sessions, input tokens
        // and cached ones, by whether Argus knew a parent whose items
        // it had changed.
        let mut copies = [(0u64, 0i64, 0i64); 2];
        let mut break_causes: BTreeMap<String, CauseCount> = BTreeMap::new();
        for r in records.iter().filter(|r| is_proxy_mode(&r.mode)) {
            let m = monitor_of(r);
            proxy_breaks += m.prefix.proxy_breaks;
            client_breaks += m.prefix.client_breaks;
            if let Some(copy) = m.copy.as_ref().filter(|c| c.input_tokens > 0) {
                let of = &mut copies[usize::from(copy.from_parent == 0)];
                *of = (of.0 + 1, of.1 + copy.input_tokens, of.2 + copy.cached_tokens);
            }
            for (cause, n) in &m.prefix.causes {
                break_causes.entry(cause.clone()).or_default().add(*n);
            }
            raw_retries += m.raw_retries;
            cold_restarts += m.cold_restarts;
            cold_tokens += m.cold_tokens;
        }
        // The breaks by what changed, most first. Breaks an older version
        // counted have no cause: the totals above include them.
        let mut cause_rows: Vec<Value> = break_causes
            .iter()
            .map(|(cause, n)| json!({ "cause": cause, "breaks": n.breaks, "uncached_tokens": n.uncached_tokens }))
            .collect();
        cause_rows.sort_by_key(|c| std::cmp::Reverse(c["breaks"].as_u64().unwrap_or(0)));
        let copy_row = |(sessions, input, cached): (u64, i64, i64)| json!({ "sessions": sessions, "input_tokens": input, "cached_input_tokens": cached });
        let tools = lock(&self.tools).clone();
        let mut groups: BTreeMap<String, (bool, usize, usize, u64)> = BTreeMap::new();
        for t in tools.values() {
            let g = groups.entry(t.group.clone()).or_insert((t.mcp, 0, 0, 0));
            g.1 += 1;
            g.2 += t.tokens;
            g.3 = g.3.max(t.requests_seen);
        }
        let instructions_tokens = self.instructions_tokens.load(Ordering::Relaxed);
        // The tools of each group, to tell sub-agent tools by their names.
        let mut group_tools: HashMap<String, Vec<String>> = HashMap::new();
        for (name, t) in tools.iter() {
            group_tools.entry(t.group.clone()).or_default().push(name.clone());
        }
        let home = self.codex_home_there();
        let mut group_rows: Vec<Value> = groups
            .iter()
            .map(|(group, (mcp, n, tokens, requests))| {
                let names = group_tools.get(group).map(Vec::as_slice).unwrap_or(&[]);
                json!({ "group": group, "mcp": mcp, "tools": n, "tokens": tokens, "requests_seen": requests,
                        "config": crate::config_hint::config_hint(group, None, *mcp, names, home) })
            })
            .collect();
        group_rows.sort_by_key(|g| std::cmp::Reverse(g["tokens"].as_u64().unwrap_or(0)));
        let tool_tokens: usize = tools.values().map(|t| t.tokens).sum();
        let mut ghosts: Vec<(&String, &ToolSeen)> = tools.iter().filter(|(_, t)| t.last_called.is_none()).collect();
        ghosts.sort_by_key(|(name, t)| (std::cmp::Reverse(t.tokens), (*name).clone()));
        let ghost_tools: Vec<Value> = ghosts
            .iter()
            .map(|(name, t)| {
                let names = group_tools.get(&t.group).map(Vec::as_slice).unwrap_or(&[]);
                json!({ "name": name, "group": t.group, "mcp": t.mcp, "tokens": t.tokens, "requests_seen": t.requests_seen,
                        "config": crate::config_hint::config_hint(&t.group, Some(name), t.mcp, names, home) })
            })
            .collect();
        let conversations: Vec<Value> = recent
            .iter()
            .filter(|r| r.mode != BACKGROUND_MODE)
            .take(ORDINARY_ROWS)
            .map(|r| {
                let m = monitor_of(r);
                json!({ "id": r.session_id, "task": r.task, "proxy_breaks": m.prefix.proxy_breaks, "client_breaks": m.prefix.client_breaks,
                        "first_proxy_break_item": m.prefix.first_proxy_break_item, "cold_restarts": m.cold_restarts,
                        "lge_breaks": m.prefix.proxy_breaks, "first_lge_break_item": m.prefix.first_proxy_break_item,
                        "causes": m.prefix.causes })
            })
            .collect();
        let counted: Vec<&UsageRecord> = records
            .iter()
            .filter(|r| r.mode == "proxy" || r.mode == BACKGROUND_MODE)
            .collect();
        let (removed, added): (i64, i64) = counted
            .iter()
            .fold((0, 0), |(a, b), r| (a + r.removed_tokens_sent, b + r.added_tokens_sent));
        // No rule changes a request that is held out, but `argus wrap` works in every
        // conversation: what those came without is all of its doing, and was kept out too.
        let held_out = records.iter().filter(|r| r.mode == "proxy-holdout");
        let removed = removed + held_out.map(|r| r.removed_tokens_sent).sum::<i64>();
        // The tokens of packs sent, over the same sessions as the counts: of
        // them, those of sessions whose packs no count covers (no
        // `packs_added` in their raw monitor JSON and no pack in their ledger:
        // recorded before v0.0.2; one such session continued since moves to
        // the counted part), and those of Codex's background sessions; and
        // since when. A session of v0.0.2 has its packs counted as added, from
        // its ledger.
        let has_pack_counts = |r: &UsageRecord| {
            serde_json::from_str::<Value>(&r.monitor).ok().is_some_and(|m| {
                m.get("packs_added").is_some()
                    || m.pointer("/ledger/contexts")
                        .and_then(Value::as_object)
                        .is_some_and(|c| c.values().any(|added| added.as_bool() == Some(true)))
            })
        };
        let tokens_uncounted: i64 = counted
            .iter()
            .filter(|r| !has_pack_counts(r))
            .map(|r| r.added_tokens_sent)
            .sum();
        let tokens_background: i64 = counted
            .iter()
            .filter(|r| r.mode == BACKGROUND_MODE)
            .map(|r| r.added_tokens_sent)
            .sum();
        let packs_since = counted.iter().map(|r| r.started_at).min();
        // Packs over the sessions that get them (not the held-out ones, whose
        // packs are decided and never added): what was added and why others
        // were not. What the held-out sessions would have added, apart.
        let mut packs = [0u64; 5];
        let mut would_add = 0u64;
        let (mut at_limit, mut at_limit_live, mut no_graph) = (0u64, 0u64, 0u64);
        let (mut unread_outputs, mut unread_tokens, mut tokens_seen) = (0u64, 0u64, 0u64);
        let mut wrapped = wrapped::Counts::default();
        let mut profile_notes = ProfileNotes::default();
        let mut behind = BehindCounts::default();
        let (mut of_tables, mut of_functions) = (Outcomes::default(), Outcomes::default());
        for r in records.iter().filter(|r| is_proxy_mode(&r.mode)) {
            let m = monitor_of(r);
            if r.mode != BACKGROUND_MODE && m.ab_arm.is_none() {
                unread_outputs += m.unread_script_outputs;
                unread_tokens += m.unread_script_tokens;
                tokens_seen += m.output_tokens_seen;
                wrapped = wrapped.plus(&m.wrapped);
                profile_notes.add(&m.profile_notes);
                behind.add(&m.behind);
                of_tables.add(&m.told, Kind::Tables);
                of_functions.add(&m.told, Kind::Same);
            }
            if r.mode == "proxy-holdout" {
                would_add += m.contexts_would_add;
                continue;
            }
            no_graph += m.packs_no_graph;
            at_limit += m.packs_at_limit;
            at_limit_live += m.packs_at_limit_live_would_add;
            for (slot, n) in packs.iter_mut().zip([
                packs_added_of(&m),
                m.packs_known,
                m.packs_over_budget,
                m.packs_retired,
                m.packs_too_large,
            ]) {
                *slot += n;
            }
        }
        let background = background_totals(&records);
        let (headline, detail) = profiles::in_words(&profile_notes, settings.profile_notes, settings.inject_context);
        let mut profile_notes = json!(profile_notes);
        profile_notes["headline"] = json!(headline);
        profile_notes["detail"] = json!(detail);
        let packs_on = settings.inject_context;
        let (headline, detail) = tables_in_words(&behind, &of_tables, settings.table_notes, packs_on);
        let table_notes = json!({ "headline": headline, "detail": detail, "closest": behind.tables, "names": behind.names, "outcomes": of_tables });
        let (headline, detail) = same_in_words(&behind.same, &of_functions, settings.duplicate_notes, packs_on);
        let duplicate_notes =
            json!({ "headline": headline, "detail": detail, "same": behind.same, "outcomes": of_functions });
        // The models people worked with in the last day.
        let in_use = recent
            .iter()
            .filter(|r| r.mode != BACKGROUND_MODE && r.finished_at > now - 24 * 3600 && !r.model.is_empty())
            .map(|r| r.model.as_str());
        let compaction = models::status(
            (settings.compact_limit, self.compact_limit()),
            self.codex_setup(),
            lock(&self.models).as_ref(),
            in_use,
        );

        // Counted from the conversations live in this daemon, each change
        // once; not from the stored sessions.
        let mut saved_json = serde_json::to_value(&saved).unwrap_or(Value::Null);
        saved_json["since"] = json!(self.started_unix);
        json!({
            "version": env!("CARGO_PKG_VERSION"),
            "uptime_seconds": self.started.elapsed().as_secs(),
            // The team link: its switch, and how many teammates are connected.
            "team": self.team_status(),
            "listen": format!("{}:{}", self.cfg.host, self.cfg.port),
            // The certificates and the proxy of the calls to the provider.
            "outbound": self.agent.outbound().summary(),
            "upstream_api": self.cfg.upstream_api,
            "upstream_chatgpt": self.cfg.upstream_chatgpt,
            "workspaces": self.cfg.workspaces.iter().map(|w| w.to_string_lossy().to_string()).collect::<Vec<_>>(),
            "codex_home": self.codex_home_there().map(Path::to_string_lossy),
            "settings": settings,
            "settings_error": *lock(&self.settings_error),
            "repos": repos,
            // The newest graph tool calls, for telling a slow call from a failed one.
            "graph_calls": lock(&self.mcp_calls).iter().cloned().collect::<Vec<Value>>(),
            "graphs": self.graphs_json(),
            "stored_records": records.len(),
            "modes": modes,
            "saved": saved_json,
            "sessions": sessions,
            "rules": rules,
            "thresholds": { "min_judged": MIN_JUDGED, "demote_above": DEMOTE_ABOVE, "healthy_below": HEALTHY_BELOW, "window_days": WINDOW_SECONDS / 86_400 },
            "cohorts": cohorts,
            // Medians per session, for an app from before `proof`.
            "holdout": holdout,
            "proof": proof,
            "prefix": {
                "proxy_breaks": proxy_breaks,
                "lge_breaks": proxy_breaks,
                "client_breaks": client_breaks,
                "conversations": conversations,
                "fixed": { "instructions_tokens": instructions_tokens, "tool_tokens": tool_tokens, "groups": group_rows },
            },
            "ghost_tools": ghost_tools,
            "monitor": { "raw_retries": raw_retries, "cold_restarts": cold_restarts, "cold_tokens": cold_tokens, "proxy_breaks": proxy_breaks, "lge_breaks": proxy_breaks, "client_breaks": client_breaks,
                         "causes": cause_rows, "copies": { "from_parent": copy_row(copies[0]), "no_parent": copy_row(copies[1]) } },
            "annuity": { "removed_tokens_sent": removed, "added_tokens_sent": added, "net_tokens": removed - added },
            "packs": {
                "no_graph": no_graph,
                "added": packs[0], "known": packs[1], "over_budget": packs[2], "retired": packs[3], "too_large": packs[4],
                "tokens_sent": added, "tokens_sent_uncounted": tokens_uncounted,
                "tokens_sent_background": tokens_background, "since": packs_since,
                "holdout_would_add": would_add,
                "at_limit": at_limit, "at_limit_live_would_add": at_limit_live,
            },
            // Outputs of scripts Argus could not match to a command, of 400 tokens or more,
            // over the tool output tokens decided in the same sessions. A count.
            "unread_scripts": {
                "outputs": unread_outputs, "tokens": unread_tokens, "tool_output_tokens": tokens_seen,
                "share": (tokens_seen > 0).then(|| unread_tokens as f64 / tokens_seen as f64),
            },
            // What `argus wrap` had shortened before Codex got it, over the same sessions.
            "wrapped": wrapped,
            // What recorded profiles said to messages about speed, over the same sessions.
            "profile_notes": profile_notes,
            // What was said, or would have been, behind an edit that added a
            // table or a function the project has already.
            "table_notes": table_notes,
            "duplicate_notes": duplicate_notes,
            "background": background,
            "guardian": guardian_totals(&records),
            "long_sessions": long_sessions,
            "compaction": compaction,
            "whatif_available": self.whatif_available(&records, now),
            "prompts": {
                "dir": self.cfg.data_dir.join("prompts").to_string_lossy(),
                "recent": lock(&self.prompts).iter().rev().cloned().collect::<Vec<_>>(),
            },
        })
    }

    /// Folders under `path`, for the folder picker.
    fn browse(&self, path: Option<String>) -> Value {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        browse_listing(path.as_deref(), &self.cfg.workspaces, home.as_deref())
    }

    /// Token counts of sessions the agent recorded itself, as the baseline.
    /// Sessions the proxy already measured are not counted twice, and threads
    /// Codex ran in the background (an approval review, a review, a memory
    /// consolidation; see [`argus_usage::background_session`]) are left out, as
    /// they are on the proxy's side. Only counts, ids and the model are read;
    /// no conversation text is stored.
    fn import_history(&self) -> Result<Value> {
        let home = self.need_codex_home()?;
        let known = self.usage.list_usage(0)?.into_iter().map(|r| (r.id.clone(), r));
        let known: HashMap<String, UsageRecord> = known.collect();
        let (mut imported, mut skipped, mut failed, mut background) = (0, 0, 0, 0);
        // By the thread and the second id in the name: a session in which an earlier message
        // was edited has several files.
        let mut files: BTreeMap<(String, String), (argus_usage::ParsedSession, i64)> = BTreeMap::new();
        // Its walk ends also where a link leads back up.
        for path in argus_usage::rollout_files(home, 0) {
            let Ok(session) = argus_usage::parse_rollout_file(&path) else {
                failed += 1;
                continue;
            };
            if session.background.is_some() {
                background += 1;
                continue;
            }
            // What a model of this computer read is no use of a provider.
            if session.session_id.is_empty() || argus_usage::is_local(&session.model) {
                skipped += 1;
                continue;
            }
            let when = std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let part = argus_usage::rollout_part(&name).unwrap_or("");
            let key = (session.session_id.clone(), part.to_string());
            let file = match files.remove(&key) {
                // Somebody made a copy of it.
                Some((other, at)) => (other.merged_with(&session), when.max(at)),
                None => (session, when),
            };
            files.insert(key, file);
        }
        let mut sessions: BTreeMap<String, (argus_usage::ParsedSession, i64)> = BTreeMap::new();
        for ((id, _), (file, when)) in files {
            let whole = match sessions.remove(&id) {
                Some((earlier, at)) => (earlier.followed_by(file), when.max(at)),
                None => (file, when),
            };
            sessions.insert(id, whole);
        }
        for (session_id, (session, when)) in sessions {
            let id = stable_id(&["session", &session_id]);
            let (before, used) = (known.get(&id), &session.usage);
            // What went through Argus was counted there. What an import wrote is counted again: the
            // session went on since then, or an older Argus counted it wrong.
            let is_counted = before.is_some_and(|r| {
                r.mode != "history"
                    || [
                        r.input_tokens,
                        r.cached_input_tokens,
                        r.reasoning_tokens,
                        r.output_tokens,
                    ] == [
                        used.input_tokens,
                        used.cached_input_tokens,
                        used.reasoning_tokens,
                        used.output_tokens,
                    ]
            });
            // A copy that used nothing itself was counted with what it is a copy of.
            if is_counted || before.is_none() && used.total() == 0 {
                skipped += 1;
                continue;
            }
            let outcome = before.map_or_else(|| outcome::UNKNOWN.to_string(), |r| r.outcome.clone());
            let record = UsageRecord {
                id,
                task_id: session_id.clone(),
                attempt: 1,
                level: "top".to_string(),
                runner: "codex".to_string(),
                model: session.model,
                session_id,
                started_at: when,
                finished_at: when,
                input_tokens: session.usage.input_tokens,
                cached_input_tokens: session.usage.cached_input_tokens,
                reasoning_tokens: session.usage.reasoning_tokens,
                output_tokens: session.usage.output_tokens,
                outcome,
                mode: "history".to_string(),
                ..UsageRecord::default()
            };
            // It may have gone on through Argus while all the files were read.
            let now = self.usage.get_usage(&record.id)?;
            if now.is_some_and(|now| now.mode != "history") {
                skipped += 1;
                continue;
            }
            self.usage.put_usage(&record)?;
            imported += 1;
        }
        Ok(json!({ "imported": imported, "skipped": skipped, "unreadable": failed, "background": background }))
    }

    fn api(self: &Arc<Self>, mut request: Request) {
        let url = request.url().to_string();
        let (full_path, query) = split_url(&url);
        // `/argus/api/` and the old `/lge/api/` reach the same endpoints.
        let path = argus_core::names::api_path(full_path).unwrap_or("");
        let method = request.method().clone();
        let local = request.remote_addr().is_some_and(|a| a.ip().is_loopback());
        if let Some(why) = self.foreign(&request, false) {
            return respond_json(request, 403, &json!({ "error": why }));
        }
        if method != Method::Get && only_the_user_asks(path) {
            if let Some(why) = caller::refused(request.remote_addr()) {
                return respond_json(request, 403, &json!({ "error": why }));
            }
        }
        let body = match read_json(request.as_reader()) {
            Ok(body) => body,
            Err(e) => return respond_json(request, 400, &json!({ "error": format!("{e:#}") })),
        };
        let path_arg = || body.get("path").and_then(Value::as_str).map(PathBuf::from);
        let result: Result<Value> = match (method, path) {
            (Method::Get, "status") => {
                let began = Instant::now();
                let status = self.status();
                // The page asks every 3 seconds and each call reads every stored
                // record: say so in the log when it gets slow (measure before caching).
                let ms = began.elapsed().as_millis();
                if ms > STATUS_SLOW_MS {
                    eprintln!(
                        "argus: status took {ms} ms over {} stored records",
                        status["stored_records"].as_u64().unwrap_or(0)
                    );
                }
                Ok(status)
            }
            (Method::Get, "compact-whatif") => self.compact_whatif(),
            (Method::Get, "trim-whatif") => self.trim_whatif(),
            (Method::Get, "browse") => Ok(self.browse(query_value(query, "path"))),
            (Method::Post, "repos") => path_arg()
                .ok_or_else(|| anyhow!("`path` is required"))
                .and_then(|p| self.add_repo(&p))
                .map(|root| json!({ "root": root.to_string_lossy() })),
            (Method::Delete, "repos") => {
                let path = query_value(query, "path")
                    .map(PathBuf::from)
                    .or_else(path_arg)
                    .ok_or_else(|| anyhow!("`path` is required"));
                path.map(|p| json!({ "removed": self.remove_repo(&p) }))
            }
            (Method::Post, "graphs/prune") => {
                let days = body
                    .get("days")
                    .and_then(Value::as_u64)
                    .map(|d| d.min(3650) as u32)
                    .unwrap_or_else(|| lock(&self.settings).prune_graphs_days);
                if days == 0 {
                    Err(anyhow!("give `days` (at least 1), or set prune_graphs_days first"))
                } else {
                    Ok(self.prune_graphs(days))
                }
            }
            (Method::Delete, "graphs") => {
                let dir = query_value(query, "dir");
                let root = query_value(query, "path").map(PathBuf::from).or_else(path_arg);
                self.delete_graph(root.as_deref(), dir.as_deref())
            }
            (Method::Post, "settings") => serde_json::from_value::<SettingsPatch>(body.clone())
                .map_err(|e| anyhow!("{e}"))
                .and_then(|patch| {
                    let now = self.now();
                    let mut settings = lock(&self.settings).clone();
                    settings.apply(patch, now)?;
                    *lock(&self.settings) = settings.clone();
                    *lock(&self.settings_error) = None;
                    self.limit_since();
                    self.save();
                    Ok(json!(settings))
                }),
            (Method::Post, "import-history") => self.import_history(),
            (Method::Post, "discover") => self
                .need_codex_home()
                .and_then(|home| crate::discover::replay(home, 30))
                .and_then(|report| serde_json::to_value(report).map_err(|e| anyhow!("{e}"))),
            (Method::Get, p) if trace_id(p).is_some() => {
                Ok(self.requests_of(&percent_decode(trace_id(p).unwrap_or(""))))
            }
            (Method::Post, "ask") => self.ask(&body),
            (Method::Post, "schema") => self.schema(&body),
            (Method::Post, "same") => self.same(&body),
            (Method::Post, "memory") => self.memory(&body),
            (Method::Get, "ask/forms") => Ok(json!({ "ok": true, "forms": argus_retrieve::ask::EXAMPLES })),
            (Method::Get, "usage/series") => self.usage_series(query),
            (Method::Get, p) if argus_projects::Projects::handles(p) => self.projects_api(p, query),
            (Method::Post, path) if argus_projects::Projects::acts(path) => self.git_step(&argus_projects::Call {
                method: "POST",
                path,
                query,
                body: &body,
                local,
            }),
            (method, path) if argus_projects::Projects::changes(method.as_str(), path) => {
                self.change_projects(&argus_projects::Call {
                    method: method.as_str(),
                    path,
                    query,
                    body: &body,
                    local,
                })
            }
            (method, path) if argus_board::Board::handles(path) => {
                let host: Arc<dyn argus_board::Host> = self.clone();
                self.board.handle(
                    &host,
                    &argus_projects::Call {
                        method: method.as_str(),
                        path,
                        query,
                        body: &body,
                        local,
                    },
                )
            }
            (method, path) if argus_team::Team::handles(path) => self.team_api(&argus_projects::Call {
                method: method.as_str(),
                path,
                query,
                body: &body,
                local,
            }),
            (method, path) if argus_chat::Chats::handles(path) => {
                let host: Arc<dyn argus_chat::Host> = self.clone();
                let call = argus_projects::Call {
                    method: method.as_str(),
                    path,
                    query,
                    body: &body,
                    local,
                };
                let said = self.chats.handle(&host, &call);
                match (call.method, path) {
                    ("GET", "chat") => said.map(|said| self.local_models.of_chats(said)),
                    _ => said,
                }
            }
            (method, path) if argus_agent::Reviewer::handles(path) => {
                let host: Arc<dyn argus_agent::Host> = self.clone();
                self.reviewer.handle(
                    &host,
                    &argus_projects::Call {
                        method: method.as_str(),
                        path,
                        query,
                        body: &body,
                        local,
                    },
                )
            }
            (method, "skills") if matches!(method.as_str(), "GET" | "POST") => match &self.skills {
                // The list tells what is installed here: only for programs of this computer.
                Some(skills) if local => skills
                    .handle((method.as_str() == "POST").then_some(&body))
                    .map_err(anyhow::Error::msg),
                Some(_) => Err(anyhow::anyhow!("the skills are shown only on their own computer")),
                None => Err(anyhow::anyhow!("no skills are read here")),
            },
            (method, path) if path == "profiles" || path.starts_with("profiles/") => {
                self.profiles_api(&argus_projects::Call {
                    method: method.as_str(),
                    path,
                    query,
                    body: &body,
                    local,
                })
            }
            (method, path) if argus_local::Local::handles(path) => self.local_models.handle(&argus_projects::Call {
                method: method.as_str(),
                path,
                query,
                body: &body,
                local,
            }),
            (method, path) if argus_providers::Providers::handles(path) => {
                let said = self.providers.handle(&argus_projects::Call {
                    method: method.as_str(),
                    path,
                    query,
                    body: &body,
                    local,
                });
                match path {
                    "providers/codex/models" => said.map(|said| self.local_models.of_provider(said)),
                    _ => said,
                }
            }
            _ => Err(anyhow!("no such endpoint")),
        };
        match result {
            Ok(v) => respond_json(request, 200, &v),
            Err(e) => {
                let mut why = json!({ "error": format!("{e:#}") });
                if let Some(needs) = argus_chat::needs(&e) {
                    why["needs"] = json!(needs);
                }
                respond_json(request, 400, &why)
            }
        }
    }

    /// Serve one request: the page and its API, MCP, or the proxy.
    pub fn handle(self: &Arc<Self>, request: Request) {
        let url = request.url().to_string();
        let (path, _) = split_url(&url);
        if argus_core::names::api_path(path).is_some() {
            self.api(request);
        } else if path == "/mcp" || path == "/mcp/" {
            self.mcp(request);
        } else if Daemon::is_there(path) {
            self.answer_there(request);
        } else if (path == "/" || path == "/index.html") && *request.method() == Method::Get {
            let mut response = Response::from_string(UI);
            if let Some(h) = header("Content-Type", "text/html; charset=utf-8") {
                response = response.with_header(h);
            }
            let _ = request.respond(response);
        } else if path == "/health" {
            respond_json(request, 200, &health());
        } else if path == "/favicon.ico" {
            let _ = request.respond(Response::empty(204));
        } else if path.contains("/.well-known/") {
            // Codex asks a server of tools here how to sign in to it. Nobody signs in to
            // Argus, and the provider has nothing to say about it.
            let _ = request.respond(Response::empty(404));
        } else {
            self.proxy(request);
        }
    }
}

/// The endpoints of Argus.app that have a model work, answer its questions, change a
/// repository or spend money, when they are not only read. Argus's page uses none of
/// them.
fn only_the_user_asks(path: &str) -> bool {
    argus_chat::Chats::handles(path)
        || argus_board::Board::handles(path)
        // The team: its switch, who is let in, what is said to the others and which code
        // is fetched from them.
        || argus_team::Team::handles(path)
        || argus_agent::Reviewer::handles(path)
        || argus_providers::Providers::handles(path)
        || argus_local::Local::handles(path)
        || argus_projects::Projects::acts(path)
        // Making, naming and forgetting a project: `POST` is taken on both of its paths.
        || argus_projects::Projects::changes("POST", path)
}

/// The value of the request header `name`, any case.
fn header_value(request: &Request, name: &str) -> Option<String> {
    request
        .headers()
        .iter()
        .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str().to_string())
}

/// `:8787`: a colon and a port number.
fn port_only(s: &str) -> bool {
    s.strip_prefix(':')
        .is_some_and(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

/// Bind the listening socket. Returns the server and the address it got.
pub fn bind(daemon: &Arc<Daemon>) -> Result<(tiny_http::Server, std::net::SocketAddr)> {
    let addr = format!("{}:{}", daemon.cfg.host, daemon.cfg.port);
    let cannot = |e: anyhow::Error| anyhow!("cannot listen on {addr}: {e}");
    let socket = std::net::TcpListener::bind(&addr).map_err(|e| cannot(e.into()))?;
    let server = listen::server_on(&socket).map_err(cannot)?;
    let bound = socket.local_addr()?;
    let _ = daemon.bound.set(bound);
    *lock(&daemon.socket) = Some(socket);
    Ok((server, bound))
}

/// The record kind of a project the user made or named: one record per
/// project under its id, its data an [`argus_projects::Stored`] as JSON. An
/// engine that does not know the kind never reads it.
const PROJECT_RECORD: &str = "project";

/// The projects the user made or named, as records of the daemon's database.
struct KeptProjects<'a>(&'a Store);

impl argus_projects::Shelf for KeptProjects<'_> {
    fn all(&self) -> Result<Vec<argus_projects::Stored>> {
        let records = self.0.list_records(PROJECT_RECORD, "", i64::MIN)?;
        let read = |r: &argus_core::AppRecord| match serde_json::from_str::<argus_projects::Stored>(&r.data) {
            // The record's id is the project's, whatever its data says.
            Ok(project) => Some(argus_projects::Stored {
                id: r.id.clone(),
                ..project
            }),
            Err(e) => {
                eprintln!("argus: the stored project {} cannot be read: {e}", r.id);
                None
            }
        };
        Ok(records.iter().filter_map(read).collect())
    }

    fn put(&self, project: &argus_projects::Stored) -> Result<()> {
        self.0.put_records(&[argus_core::AppRecord {
            kind: PROJECT_RECORD.to_string(),
            id: project.id.clone(),
            owner: String::new(),
            seq: 0,
            updated_at: unix_now(),
            data: serde_json::to_string(project)?,
        }])
    }

    fn forget(&self, id: &str) -> Result<()> {
        self.0.delete_record(PROJECT_RECORD, id)
    }
}

impl Daemon {
    /// The desktop app's Projects API (`projects`, `projects/<id>[/commits|/git|/review|/review/diff]`,
    /// `sessions/<id>/trace`, `live`), answered by the argus-projects crate from
    /// the Codex home (read-only) and git, with the graphs this daemon keeps and
    /// the projects the user made or named. `POST projects`, `PATCH` and
    /// `DELETE projects/<id>` change only those stored projects.
    fn projects_api(&self, path: &str, query: &str) -> Result<Value> {
        self.with_projects(|projects, ctx| projects.get(ctx, path, query))
    }

    /// `POST projects/<id>/git`: the user clicked to commit, push or create a
    /// pull request. Nothing else in Argus asks for this.
    fn git_step(&self, call: &argus_projects::Call) -> Result<Value> {
        let busy = |dir: &Path| {
            let mate = self.mate.works_in(dir).map(|_| "your agent".to_string());
            mate.or_else(|| self.board.works_in(dir).then(|| "a run of the Board".to_string()))
        };
        self.with_projects(|projects, ctx| projects.act(ctx, call, &busy))
    }

    /// A project is opened, changed or removed.
    fn change_projects(&self, call: &argus_projects::Call) -> Result<Value> {
        // The issue of a run would be gone from every board, and the run would go on.
        if let ("DELETE", Some(id)) = (call.method, call.path.strip_prefix("projects/")) {
            let id = percent_decode(id.trim_end_matches('/'));
            let held = self.with_projects(|projects, ctx| projects.held(ctx, &id));
            if self.board.works_for(self, &held)? {
                bail!("a model works on an issue of this project, stop the run first");
            }
        }
        let changed = self.with_projects(|projects, ctx| projects.change(ctx, call))?;
        // A folder was opened, or a project got another one: what was noted for it under another
        // id comes home.
        if call.path == "projects" || call.body.get("root").is_some() {
            self.gather_issues();
        }
        Ok(changed)
    }

    /// Bring home the issues and contexts that were noted for a folder before it was listed as
    /// another project, as it is when it becomes a repository. Nobody waits for more than that:
    /// what fails is said in the log and tried again at the next start.
    fn gather_issues(&self) {
        let formerly = self.with_projects(|projects, ctx| projects.formerly(ctx));
        match self.board.gather(self, &formerly) {
            Ok(0) => {}
            Ok(n) => eprintln!("argus: {n} issues are with the project of their folder again"),
            Err(e) => eprintln!("argus: the issues of former projects were not looked at: {e:#}"),
        }
    }

    /// Run `f` with the projects and what they need of this daemon.
    fn with_projects<T>(&self, f: impl FnOnce(&argus_projects::Projects, &argus_projects::Context) -> T) -> T {
        let graphs = || -> Vec<argus_projects::Graph> {
            let listed: Vec<Arc<Repo>> = lock(&self.repos).values().cloned().collect();
            listed
                .iter()
                .map(|r| {
                    let v = self.repo_json(r);
                    argus_projects::Graph {
                        root: r.root.clone(),
                        files: v["files"].as_i64().unwrap_or(0),
                        symbols: v["symbols"].as_i64().unwrap_or(0),
                    }
                })
                .collect()
        };
        let ctx = argus_projects::Context {
            codex_home: self.cfg.codex_home.as_deref(),
            graphs: &graphs,
            stored: &KeptProjects(&self.usage),
        };
        f(&self.projects, &ctx)
    }

    /// The profiles a message in `root` may hear of.
    fn shelf(&self, root: &Path, time: Duration) -> Shelf {
        Shelf {
            kept: self.profiles.of(&owner_of(root)),
            now: self.now_ms(),
            time,
        }
    }

    /// The recorded profiles: `GET profiles?repo=` (a list, without `repo` of
    /// every folder), `POST profiles/import`, `GET profiles/hot?repo=` (what a
    /// message about speed would hear now), `GET profiles/<id>[?width=]` (the
    /// flame graph), `GET profiles/<id>/calls` (every call, for a page that draws
    /// it itself), `GET profiles/<id>/hot` and `DELETE profiles/<id>`. None of
    /// them runs a command.
    fn profiles_api(&self, call: &argus_projects::Call) -> Result<Value> {
        let text = |key: &str| {
            let given = call.body.get(key).and_then(Value::as_str).map(str::to_string);
            let given = given.or_else(|| call.param(key)).map(|t| t.trim().to_string());
            given.filter(|t| !t.is_empty())
        };
        let folder = || text("repo").map(|f| self.code_folder(&f)).transpose();
        let parts: Vec<&str> = call.path.split('/').skip(1).collect();
        match (call.method, &parts[..]) {
            ("GET", []) => {
                let owner = folder()?.map(|root| owner_of(&root));
                let all = match &owner {
                    Some(owner) => BTreeMap::from([(owner.clone(), self.profiles.of(owner))]),
                    None => self.profiles.all(),
                };
                let heads = all.iter().flat_map(|(owner, list)| {
                    list.iter().map(move |kept| {
                        let mut head = kept.head();
                        head["repo"] = json!(owner);
                        head
                    })
                });
                Ok(json!({ "repo": owner, "kept": profiles::KEPT, "profiles": heads.collect::<Vec<_>>() }))
            }
            ("POST", ["import"]) => {
                call.only_local()?;
                let file = text("path").ok_or_else(|| anyhow!("`path` is required: the file of the profile"))?;
                if !Path::new(&file).is_absolute() {
                    bail!("`path` must be absolute, got {file}");
                }
                let root = folder()?.ok_or_else(|| anyhow!("`repo` is required: the folder of the code"))?;
                if self.holding(&root).is_none() && !root.join(".git").exists() {
                    bail!(
                        "{} is not a git repository and not a folder Argus has a graph of. Add it first.",
                        root.display()
                    );
                }
                let title = text("title");
                let from = Import {
                    file: Path::new(&file),
                    title: title.as_deref(),
                    root: &root,
                    service_depth: guess_service_depth(&root),
                    now: self.now_ms(),
                };
                let (kept, dropped) = self.profiles.import(&self.usage, &owner_of(&root), &from)?;
                Ok(json!({
                    "profile": kept.head(),
                    "dropped": dropped,
                    "hot": self.profile_text(Some(&kept.id), Some(root))?,
                }))
            }
            ("GET", ["hot"]) => {
                let root = folder()?.ok_or_else(|| anyhow!("`repo` is required: the folder of the code"))?;
                self.profile_text(None, Some(root))
            }
            ("GET", [id]) => {
                let (owner, kept) = self.profiles.find(id)?;
                let width = match text("width") {
                    Some(w) => w.parse().ok().filter(|w| (100.0..=100_000.0).contains(w)),
                    None => Some(1200.0),
                };
                let width = width.ok_or_else(|| anyhow!("`width` must be a number from 100 to 100000"))?;
                let root = self.checkout(&owner, folder()?);
                let draw = |code: Option<&Graph>| self.profiles.picture(&self.usage, &kept, width, code);
                // Without a graph the functions stand as they were recorded.
                self.with_graph(&root, |graph| draw(Some(graph)))
                    .unwrap_or_else(|_| draw(None))
            }
            ("GET", [id, "calls"]) => {
                let (owner, kept) = self.profiles.find(id)?;
                let root = self.checkout(&owner, folder()?);
                let read = |code: Option<&Graph>| self.profiles.calls(&self.usage, &kept, code);
                self.with_graph(&root, |graph| read(Some(graph)))
                    .unwrap_or_else(|_| read(None))
            }
            ("GET", [id, "hot"]) => self.profile_text(Some(id), folder()?),
            ("DELETE", [id]) => {
                call.only_local()?;
                Ok(json!({ "deleted": self.profiles.delete(&self.usage, id)? }))
            }
            _ => bail!("no such endpoint"),
        }
    }

    /// What Codex would hear in `root`, its main checkout without one: of the
    /// profile `id`, else of the one a message about speed would hear of. Of a
    /// profile that holds while a newer one does too, `told_instead` names the
    /// newer one: a message about speed hears of that one only.
    fn profile_text(&self, id: Option<&str>, root: Option<PathBuf>) -> Result<Value> {
        let mut told_instead = None;
        let (kept, said) = match id {
            Some(id) => {
                let (owner, kept) = self.profiles.find(id)?;
                let root = self.checkout(&owner, root);
                let now = self.now_ms();
                let shelf = self.shelf(&root, ASK_WAIT);
                let said = self.with_graph(&root, |graph| {
                    let said = kept.measured(graph.store, graph.root, now);
                    let told = said.is_ok().then(|| shelf.measured(graph).ok()).flatten();
                    (said, told.map(|told| told.id))
                });
                let said = said.and_then(|(said, told)| {
                    told_instead = told
                        .filter(|told| *told != kept.id)
                        .and_then(|told| shelf.kept.iter().find(|k| k.id == told))
                        .map(|k| k.mapped.title.clone());
                    said
                });
                (Some(kept), said)
            }
            None => {
                let root = root.ok_or_else(|| anyhow!("`repo` is required: the folder of the code"))?;
                let shelf = self.shelf(&root, ASK_WAIT);
                let said = match shelf.kept.is_empty() {
                    true => Err(Why::NoProfile),
                    false => self
                        .with_graph(&root, |graph| shelf.measured(graph))
                        .and_then(|said| said),
                };
                let told = shelf.kept.iter().find(|k| said.as_ref().is_ok_and(|m| m.id == k.id));
                (told.or(shelf.kept.first()).cloned(), said)
            }
        };
        let mut answer = profiles::hot(kept.as_ref(), &said);
        answer["told_instead"] = json!(told_instead);
        let settings = lock(&self.settings);
        answer["profile_notes"] = json!(settings.profile_notes);
        answer["packs"] = json!(settings.inject_context);
        Ok(answer)
    }

    /// The folder of code that `folder` is in: the listed one, else its git
    /// repository, else itself.
    fn code_folder(&self, folder: &str) -> Result<PathBuf> {
        let path = Path::new(folder);
        if !path.is_absolute() {
            bail!("`repo` must be an absolute path, got {folder}");
        }
        let path = path
            .canonicalize()
            .with_context(|| format!("{folder} does not exist"))?;
        if !self.allowed(&path) {
            bail!("{} is outside the folders this daemon may index", path.display());
        }
        if let Some(repo) = self.holding(&path) {
            return Ok(repo.root.clone());
        }
        // A repository that starts above the folders of this daemon is not taken.
        let mut inside = path.ancestors().take_while(|d| self.allowed(d));
        let repository = inside.find(|d| d.join(".git").exists());
        Ok(repository.unwrap_or(&path).to_path_buf())
    }

    /// The checkout a profile of the project `owner` is compared with: the one
    /// asked for when it is one of that project, else the main one.
    fn checkout(&self, owner: &str, asked: Option<PathBuf>) -> PathBuf {
        asked
            .filter(|root| owner_of(root) == owner)
            .unwrap_or_else(|| PathBuf::from(owner))
    }

    /// Run `f` with the graph of `root`, brought up to date as for a message.
    fn with_graph<T>(&self, root: &Path, f: impl FnOnce(&Graph) -> T) -> Result<T, Why> {
        let no = |why: &str| Err(Why::NoGraph(why.to_string()));
        let Some(repo) = self.holding(root) else {
            return no("Argus has no code graph of this folder. Add the folder to have it indexed.");
        };
        let started = Instant::now();
        loop {
            let Some(mut state) = lock_within(&repo.state, ASK_WAIT.saturating_sub(started.elapsed())) else {
                return no("The code graph of this folder is busy. Ask again in a moment.");
            };
            match &mut *state {
                RepoState::Ready(server) => {
                    let _ = server.freshen();
                    if !server.rebuilding() {
                        let (store, root) = (server.store(), server.root());
                        return Ok(f(&Graph { store, root }));
                    }
                }
                RepoState::Indexing => {}
                RepoState::Failed(_) => return no("This folder could not be indexed."),
            }
            drop(state);
            if started.elapsed() >= ASK_WAIT {
                return no("This folder is being indexed. Ask again in a moment.");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// End the Codex runs of the issue board and the chats and let no other
    /// start, for a process about to exit. At once without any, else within 5 s.
    /// The server of the local models ends with them.
    /// Before them the agent of the workspaces stops to begin turns, as the board ends the
    /// ones that go on. The team link is closed after them, so the others see this computer
    /// as away.
    pub fn end_runs(&self) {
        self.mate.close();
        std::thread::scope(|s| {
            s.spawn(|| self.chats.close());
            s.spawn(|| self.local_models.close());
            self.board.close();
        });
        self.close_team();
        // What no run and no turn waited for, also a command that does not want to end.
        argus_board::end_commands(&self.cfg.data_dir);
    }

    /// `usage/series?range=24h|7d|30d|1y` over the stored usage records.
    fn usage_series(&self, query: &str) -> Result<Value> {
        let range = query_value(query, "range").unwrap_or_else(|| "7d".to_string());
        let records = self.usage.list_usage(0)?;
        argus_projects::usage_series(&records, &range, self.now())
    }
}

/// What the profiles of the project `root` is a checkout of are kept under.
fn owner_of(root: &Path) -> String {
    profiles::project_folder(root).to_string_lossy().into_owned()
}

const FOLDER_REQUIRED: &str = "`repo` is required: the folder the question is about";

/// `why` of a refused question when no listed folder holds the one asked about.
pub const ASK_UNKNOWN_FOLDER: &str = "unknown_folder";
/// `why` of a refused question about a listed folder that is no longer on disk.
pub const ASK_GONE_FOLDER: &str = "gone";

impl Daemon {
    /// `POST ask`: a question about the code of a listed folder, answered from
    /// its graph by fixed forms ([`argus_retrieve::ask`]). The answer itself is
    /// worked out after the folder is let go, so that the requests of a
    /// conversation do not wait for it.
    fn ask(&self, body: &Value) -> Result<Value> {
        let text = |key: &str| {
            body.get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        };
        text("repo").ok_or_else(|| anyhow!(FOLDER_REQUIRED))?;
        let question = text("question").ok_or_else(|| anyhow!("`question` is required"))?;
        let target = text("target").map(str::to_string);
        let refused = |why: &str, reason: String| {
            let mut no = json!(argus_retrieve::ask::refused(reason));
            no["why"] = json!(why);
            no
        };
        let mut answer = match self.reader_of(body)? {
            Ok(reader) => match reader.ask(question, target)? {
                Some(answer) => json!(answer),
                None => refused("busy", argus_mcp::BEING_WRITTEN.to_string()),
            },
            Err((why, reason)) => refused(why, reason),
        };
        answer["ok"] = json!(true);
        Ok(answer)
    }

    /// `POST schema`: what is known about the databases of a listed folder
    /// ([`argus_retrieve::schema::Known`]), or why there is none, as `why` and
    /// `reason`.
    fn schema(&self, body: &Value) -> Result<Value> {
        let mut answer = match self.reader_of(body)? {
            Ok(reader) => match reader.schema()? {
                Some(known) => json!(known),
                None => json!({ "why": "busy", "reason": argus_mcp::BEING_WRITTEN }),
            },
            Err((why, reason)) => json!({ "why": why, "reason": reason }),
        };
        answer["ok"] = json!(true);
        Ok(answer)
    }

    /// `POST same`: the functions of a listed folder that repeat another one
    /// ([`argus_retrieve::same::Report`]), for `asked` of the body, or why there is
    /// no answer, as `why` and `reason`. `reading` goes away by itself: ask again.
    fn same(&self, body: &Value) -> Result<Value> {
        let asked: argus_retrieve::same::Asked = serde_json::from_value(body["asked"].clone())
            .map_err(|_| anyhow!("`asked` is required: \"changed\", \"all\" or {{\"under\": \"a path\"}}"))?;
        let mut answer = match self.reader_of(body)? {
            Ok(reader) => match reader.same(&asked)? {
                Some(report) => json!(report),
                None => json!({ "why": "reading", "reason": nearby::BEING_READ }),
            },
            Err((why, reason)) => json!({ "why": why, "reason": reason }),
        };
        answer["ok"] = json!(true);
        Ok(answer)
    }

    /// `POST memory`: the answer ([`argus_memory::Said`]) to what `argus memory` asks
    /// ([`argus_memory::Asked`]) about a listed folder, or why there is none, as `why` and
    /// `reason`. A fact goes to every checkout of the project, as one that Codex stores.
    fn memory(&self, body: &Value) -> Result<Value> {
        let asked: argus_memory::Asked =
            serde_json::from_value(body.clone()).map_err(|e| anyhow!("no question to the memory: {e}"))?;
        let is_fact = matches!(asked, argus_memory::Asked::Retain(_));
        let said = self.graph_of(body, |repo, server, _| {
            let said = server.memory(asked);
            if is_fact && said.is_ok() {
                self.share_facts_soon(repo);
            }
            said
        })?;
        let mut answer = match said {
            Ok(Ok(said)) => json!(said),
            Ok(Err(e)) => json!({ "why": "refused", "reason": format!("{e:#}") }),
            Err((why, reason)) => json!({ "why": why, "reason": reason }),
        };
        answer["ok"] = json!(true);
        Ok(answer)
    }

    /// The graph of the folder a question is about, brought up to date as for a graph tool call.
    fn reader_of(&self, body: &Value) -> Result<std::result::Result<argus_mcp::Reader, (&'static str, String)>> {
        self.graph_of(body, |_, server, until| server.reader(until))
    }

    /// What `read` makes of the graph of the folder a question is about (`repo` of the body). The
    /// folder is waited for, and `read` is told until when it may wait too. Without a graph: why,
    /// as a word and as a sentence.
    fn graph_of<T>(
        &self,
        body: &Value,
        read: impl FnOnce(&Arc<Repo>, &mut argus_mcp::Server, Instant) -> T,
    ) -> Result<std::result::Result<T, (&'static str, String)>> {
        let folder = body.get("repo").and_then(Value::as_str).map(str::trim);
        let folder = folder
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!(FOLDER_REQUIRED))?;
        let started = Instant::now();
        let until = started + ASK_WAIT;
        let path = Path::new(folder);
        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let Some(repo) = self.holding(&path) else {
            return Ok(Err((
                ASK_UNKNOWN_FOLDER,
                format!("Argus has no code graph of {folder}. Add the folder to have it indexed."),
            )));
        };
        // Its graph still answers, about files that are no more.
        if !path.is_dir() {
            return Ok(Err((
                ASK_GONE_FOLDER,
                format!("The folder {folder} is gone: it was deleted or moved. Add it where it is now."),
            )));
        }
        while lock_now(&repo.state).is_some_and(|s| matches!(*s, RepoState::Indexing)) && started.elapsed() < ASK_WAIT {
            std::thread::sleep(Duration::from_millis(50));
        }
        let Some(mut state) = lock_within(&repo.state, ASK_WAIT.saturating_sub(started.elapsed())) else {
            return Ok(Err((
                "busy",
                "The graph is busy with other calls. Ask again in a moment.".to_string(),
            )));
        };
        Ok(match &mut *state {
            RepoState::Ready(server) => Ok(read(&repo, server, until)),
            RepoState::Indexing => Err((
                "indexing",
                "This folder is being indexed. The first time takes up to a few minutes for a large one; ask again then."
                    .to_string(),
            )),
            RepoState::Failed(e) => Err(("failed", format!("This folder could not be indexed: {e}"))),
        })
    }
}

impl argus_board::Host for Daemon {
    fn skills(&self, folder: &Path, text: &str, first: bool, whole: bool) -> Option<String> {
        let registry = self.skills.as_ref()?;
        match whole {
            true => registry.with_text(folder, text, first),
            false => registry.for_message(Some(folder), text, first, ""),
        }
    }

    fn store(&self) -> &dyn GraphStore {
        &self.usage
    }

    fn work(
        &self,
        turn: &argus_board::OwnTurn,
        hear: &mut dyn FnMut(argus_providers::Heard),
    ) -> argus_providers::Worked {
        let spot = own::Spot {
            name: turn.project.name.clone(),
            project: turn.project.clone(),
            folder: turn.dir.to_path_buf(),
            write: true,
        };
        match own::Tools::here(self, vec![spot]) {
            Ok(tools) => argus_agent::work(self, turn.ask.clone(), &tools, hear),
            Err(why) => argus_providers::Worked::failed(turn.ask.thread.clone(), why),
        }
    }

    fn goes_on(&self, thread: &str, pick: &argus_providers::Use) -> bool {
        argus_agent::goes_on(self, thread, pick)
    }

    fn projects(&self) -> Vec<argus_projects::ProjectInfo> {
        self.with_projects(|projects, ctx| projects.infos(ctx))
    }

    fn keep_project(&self, id: &str) {
        if let Err(e) = self.with_projects(|projects, ctx| projects.keep(ctx, id)) {
            eprintln!("argus: the project {id} could not be kept as it is: {e:#}");
        }
    }

    fn open_project(&self, id: &str) {
        if let Err(e) = self.with_projects(|projects, ctx| projects.reopen(ctx, id)) {
            eprintln!("argus: the project {id} could not be opened: {e:#}");
        }
    }

    fn removed_projects(&self) -> Vec<String> {
        self.with_projects(|projects, ctx| projects.removed(ctx))
    }

    fn project_name_given(&self, id: &str) -> String {
        self.with_projects(|projects, ctx| projects.name_given(ctx, id))
    }

    fn project_over(&self, root: &Path, name: &str) -> Result<argus_projects::ProjectInfo> {
        self.with_projects(|projects, ctx| projects.over(ctx, root, name))
    }

    fn retire_project(&self, id: &str) {
        if let Err(e) = self.with_projects(|projects, ctx| projects.retire(ctx, id)) {
            eprintln!("argus: the project {id} is still stored: {e:#}");
        }
    }

    fn look_again(&self) {
        self.with_projects(|projects, _| projects.look_again());
    }

    fn data_dir(&self) -> PathBuf {
        self.cfg.data_dir.clone()
    }

    fn now(&self) -> i64 {
        Daemon::now(self)
    }

    fn providers(&self) -> &argus_providers::Providers {
        &self.providers
    }

    fn prepare(&self, root: &Path) {
        if self.holding(root).is_none() {
            if let Some(daemon) = self.me.upgrade() {
                daemon.start_first_index(root);
            }
        }
    }

    fn indexing(&self, project: &argus_projects::ProjectInfo, root: &Path) -> bool {
        let mut runs = false;
        for repo in [root, &project.root].into_iter().filter_map(|root| self.holding(root)) {
            // One that stays busy is ready: an index does not hold its folder.
            match lock_within(&repo.state, Duration::from_millis(100)).as_deref() {
                Some(RepoState::Indexing) => runs = true,
                Some(RepoState::Failed(_)) => {}
                Some(RepoState::Ready(_)) | None => return false,
            }
        }
        runs
    }

    fn brief(&self, ask: &argus_board::BriefAsk) -> argus_board::Brief {
        let deadline = Instant::now() + BRIEF_WAIT;
        let mut whole = false;
        // The worktree's own graph knows its changes; a new one has none yet.
        for repo in [ask.root, &ask.project.root]
            .into_iter()
            .filter_map(|root| self.holding(root))
        {
            let state = lock_within(&repo.state, deadline.saturating_duration_since(Instant::now()));
            let Some(RepoState::Ready(server)) = state.as_deref() else {
                continue;
            };
            if server.rebuilding() {
                continue;
            }
            whole = true;
            let text = crate::brief::brief(Some(server.store()), &self.usage, ask);
            if text.is_some() {
                return argus_board::Brief { text, whole };
            }
        }
        let text = crate::brief::brief(None, &self.usage, ask);
        argus_board::Brief { text, whole }
    }

    fn codex_home(&self) -> PathBuf {
        Daemon::codex_home(self)
    }

    fn codex_starts_graph_tools(&self) -> bool {
        argus_projects::starts_graph_tools(&Daemon::codex_home(self))
    }

    fn counted(&self, thread: &str) -> Tokens {
        lock(&self.used).get(thread).copied().unwrap_or_default()
    }

    fn codex_options(&self) -> Vec<(String, Value)> {
        Daemon::codex_options(self)
    }

    fn codex_model_reviews(&self) -> bool {
        self.codex_setup().model_reviews
    }

    fn codex_elsewhere(&self) -> Option<String> {
        match self.codex_setup().route {
            CodexRoute::Elsewhere(why) => Some(why),
            CodexRoute::Through | CodexRoute::Open => None,
        }
    }

    fn mcp_url(&self) -> Option<String> {
        self.address().map(|address| format!("{address}/mcp"))
    }

    fn ask(
        &self,
        ask: argus_providers::ApiAsk,
        hear: &mut dyn FnMut(argus_providers::Heard),
    ) -> Result<argus_providers::Answer> {
        argus_agent::ask(self, ask, hear)
    }

    fn review(&self, work: &argus_board::Work) -> Option<argus_board::Reviewed> {
        let about = argus_agent::About {
            pull_request: work.pull_request,
            worktree: work.worktree,
            branch: work.branch,
        };
        let newest = self.reviewer.newest(self, work.project_id, &about)?;
        Some(argus_board::Reviewed {
            id: newest.id,
            state: newest.state.to_string(),
            findings: newest.findings,
            made_at: newest.made_at,
        })
    }

    fn recording(&self, project: &argus_projects::ProjectInfo) -> Option<argus_board::Recording> {
        // The profiles are kept under the folder that `GET profiles?repo=` finds for it.
        let root = self.code_folder(&project.root.to_string_lossy()).ok()?;
        let kept = self.profiles.of(&owner_of(&root));
        let newest = kept.first()?;
        let name = match newest.mapped.title.trim() {
            "" => newest.file.clone(),
            title => title.to_string(),
        };
        Some(argus_board::Recording {
            id: newest.id.clone(),
            name,
            // Kept in milliseconds.
            recorded_at: newest.recorded_at() / 1000,
        })
    }

    fn team_block(&self, ask: &argus_board::TeamAsk) -> Option<argus_board::TeamBlock> {
        Daemon::team_block(self, ask)
    }

    fn team_event(&self, event: &argus_board::TeamEvent) {
        Daemon::team_event(self, event);
    }
}

impl argus_chat::Host for Daemon {
    fn projects(&self) -> Vec<argus_projects::ProjectInfo> {
        self.with_projects(|projects, ctx| projects.infos(ctx))
    }

    fn data_dir(&self) -> PathBuf {
        self.cfg.data_dir.clone()
    }

    fn codex_home(&self) -> PathBuf {
        Daemon::codex_home(self)
    }

    fn codex_options(&self) -> Vec<(String, Value)> {
        Daemon::codex_options(self)
    }

    fn codex_elsewhere(&self) -> Option<String> {
        match self.codex_setup().route {
            CodexRoute::Elsewhere(why) => Some(why),
            CodexRoute::Through | CodexRoute::Open => None,
        }
    }

    fn mcp_url(&self) -> Option<String> {
        argus_board::Host::mcp_url(self)
    }

    fn codex_starts_graph_tools(&self) -> bool {
        argus_board::Host::codex_starts_graph_tools(self)
    }

    fn prepare(&self, root: &Path) {
        argus_board::Host::prepare(self, root);
    }
}

impl argus_agent::Host for Daemon {
    fn store(&self) -> &dyn GraphStore {
        &self.usage
    }

    fn projects(&self) -> Vec<argus_projects::ProjectInfo> {
        self.with_projects(|projects, ctx| projects.infos(ctx))
    }

    fn data_dir(&self) -> PathBuf {
        self.cfg.data_dir.clone()
    }

    fn now(&self) -> i64 {
        Daemon::now(self)
    }

    fn providers(&self) -> &argus_providers::Providers {
        &self.providers
    }

    fn graph(&self, root: &Path, tool: &str, args: &Value) -> Result<String> {
        let repo = self.holding(root);
        let asked = Asker {
            folder: Some(root),
            cwd: Some(root),
            by: None,
            found: Found::Sure,
            for_others: false,
        };
        let mut waited = Duration::ZERO;
        self.mcp_call(repo.as_ref(), asked, tool, args, &mut waited)
    }

    fn graph_roots(&self) -> Vec<PathBuf> {
        lock(&self.repos).keys().cloned().collect()
    }

    fn nearby(&self, root: &Path, files: &[argus_agent::ChangedFile]) -> Result<Vec<argus_agent::Nearby>> {
        nearby::nearby(|| self.reader_of(&json!({ "repo": root.to_string_lossy() })), files)
    }

    fn shared(&self) -> Option<Arc<dyn argus_agent::Host>> {
        let me = self.me.upgrade()?;
        Some(me)
    }
}

/// Serve until the process ends: one thread per request. `server` is the one of [`bind`].
pub fn run(daemon: Arc<Daemon>, server: tiny_http::Server) {
    // The daily clean-up of unused graphs, when it is turned on: checked every
    // hour, run once a day (and an hour after the daemon starts).
    {
        let daemon = daemon.clone();
        std::thread::spawn(move || {
            let mut last: Option<Instant> = None;
            loop {
                std::thread::sleep(Duration::from_secs(3600));
                let days = lock(&daemon.settings).prune_graphs_days;
                if days > 0 && last.is_none_or(|t| t.elapsed() >= Duration::from_secs(86_400)) {
                    daemon.prune_graphs(days);
                    last = Some(Instant::now());
                }
            }
        });
    }
    // Issues that an older Argus lost sight of when their folder became a repository.
    {
        let daemon = daemon.clone();
        std::thread::spawn(move || daemon.gather_issues());
    }
    // Only the user's shell may know where Codex is, and it can take seconds to say so: it is
    // asked before somebody looks.
    std::thread::spawn(argus_core::programs::find_codex);
    let socket = lock(&daemon.socket).take().expect("bind() made the server");
    listen::serve(server, socket, &AtomicBool::new(false), move |request| {
        let daemon = daemon.clone();
        std::thread::spawn(move || daemon.handle(request));
    });
}

/// Serve as [`run`] does, in a thread of this program and without the daily work, until the
/// value is dropped. It does not keep the daemon.
pub fn serve(daemon: &Arc<Daemon>) -> Result<Serving> {
    let (server, _) = bind(daemon)?;
    let socket = lock(&daemon.socket).take().expect("bind() made the server");
    let daemon = Arc::downgrade(daemon);
    Serving::start(server, socket, move |request| {
        if let Some(daemon) = daemon.upgrade() {
            std::thread::spawn(move || daemon.handle(request));
        }
    })
}

/// The folders the page's picker shows for `path`. With no path it starts at
/// the workspaces, or at `home` when any folder may be indexed. A path that no
/// longer exists (a folder deleted or renamed) shows the nearest folder above
/// it that does, with a note, instead of an empty list.
fn browse_listing(path: Option<&str>, workspaces: &[PathBuf], home: Option<&Path>) -> Value {
    let allowed = |p: &Path| workspaces.is_empty() || workspaces.iter().any(|w| p.starts_with(w));
    let typed = path.map(str::trim).filter(|p| !p.is_empty());
    let requested = match typed {
        Some("~") => home.map(Path::to_path_buf),
        Some(p) => match (p.strip_prefix("~/"), home) {
            (Some(rest), Some(h)) => Some(h.join(rest)),
            _ => Some(PathBuf::from(p)),
        },
        None if workspaces.is_empty() => home.map(Path::to_path_buf),
        None => None,
    };
    let Some(requested) = requested else {
        let roots: Vec<Value> = workspaces
            .iter()
            .map(
                |w| json!({ "name": w.to_string_lossy(), "path": w.to_string_lossy(), "git": w.join(".git").exists() }),
            )
            .collect();
        let error = roots.is_empty().then_some("Type the path of a folder, then Browse.");
        return json!({ "path": "", "folders": roots, "error": error });
    };
    let mut dir = requested.clone();
    while !dir.is_dir() {
        match dir.parent() {
            Some(up) if !up.as_os_str().is_empty() => dir = up.to_path_buf(),
            _ => break,
        }
    }
    let note = (dir != requested && dir.is_dir())
        .then(|| format!("{} does not exist; showing {}", requested.display(), dir.display()));
    if !dir.is_dir() {
        return json!({ "path": requested.to_string_lossy(), "folders": [], "error": format!("{} does not exist", requested.display()) });
    }
    if !allowed(&dir) {
        return json!({ "path": dir.to_string_lossy(), "folders": [], "error": "outside the folders this daemon may index" });
    }
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) => {
            return json!({ "path": dir.to_string_lossy(), "folders": [], "error": format!("{} cannot be read: {e}", dir.display()) });
        }
    };
    let mut folders: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| (e.file_name().to_string_lossy().to_string(), e.path()))
        .filter(|(name, _)| !name.starts_with('.') && name != "node_modules" && name != "target")
        .collect();
    folders.sort();
    let folders: Vec<Value> = folders
        .into_iter()
        .take(500)
        .map(|(name, p)| json!({ "name": name, "path": p.to_string_lossy(), "git": p.join(".git").exists() }))
        .collect();
    json!({
        "path": dir.to_string_lossy(),
        "parent": dir.parent().filter(|p| allowed(p)).map(|p| p.to_string_lossy().to_string()),
        "folders": folders,
        "note": note,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_busy_or_poisoned_lock_never_holds_a_graph_call_for_long() {
        use std::sync::{Arc, Mutex};
        use std::time::{Duration, Instant};
        let m = Arc::new(Mutex::new(1));
        // Held by another call: not waited for past the limit, then given.
        let held = m.lock().unwrap();
        assert!(super::lock_now(&m).is_none());
        let started = Instant::now();
        assert!(super::lock_within(&m, Duration::from_millis(60)).is_none());
        assert!(started.elapsed() >= Duration::from_millis(60) && started.elapsed() < Duration::from_secs(5));
        drop(held);
        assert_eq!(super::lock_within(&m, Duration::ZERO).map(|g| *g), Some(1));
        // A call that panicked while it held the lock does not fail the next ones.
        let other = m.clone();
        let _ = std::thread::spawn(move || {
            let _guard = other.lock().unwrap();
            panic!("a tool panicked");
        })
        .join();
        assert!(m.is_poisoned());
        assert_eq!(super::lock_now(&m).map(|g| *g), Some(1));
        assert_eq!(super::lock_within(&m, Duration::from_millis(10)).map(|g| *g), Some(1));
        let caught = std::panic::catch_unwind(|| panic!("slice index out of range")).unwrap_err();
        assert_eq!(super::panic_text(caught.as_ref()), "slice index out of range");
    }

    #[test]
    fn a_background_session_stored_before_the_upgrade_keeps_its_counts_when_more_requests_are_added() {
        let mut monitor = MonitorJson {
            background: Some("compaction".into()),
            background_requests: BTreeMap::from([("compaction".to_string(), 3)]),
            background_input: BTreeMap::from([("compaction".to_string(), 300_000)]),
            ..MonitorJson::default()
        };
        seed_background_counts(&mut monitor);
        // One more request after the restart, as record_usage counts it.
        *monitor.background_input.get_mut("compaction").unwrap() += 100_000;
        *monitor.background_cached.entry("compaction".into()).or_default() += 90_000;
        *monitor.background_input_requests.get_mut("compaction").unwrap() += 1;
        *monitor.background_cached_basis.entry("compaction".into()).or_default() += 100_000;
        *monitor.background_removed.entry("compaction".into()).or_default() += 500;
        monitor.background_requests.insert("compaction".into(), 4);
        let record = UsageRecord {
            mode: BACKGROUND_MODE.into(),
            input_tokens: 400_000,
            cached_input_tokens: 90_000,
            removed_tokens_sent: 2_000,
            monitor: serde_json::to_string(&monitor).unwrap(),
            ..UsageRecord::default()
        };
        let rows = background_totals(&[record]);
        let row = &rows[0];
        assert_eq!(row["request_input_tokens"], 400_000);
        assert_eq!(row["input_counted_requests"], 4, "the three before and the new one");
        assert_eq!(row["cached_tokens"], 90_000);
        assert_eq!(
            row["cached_basis_tokens"], 100_000,
            "cached counts exist for the new request only"
        );
        assert_eq!(row["uncached_tokens"], 10_000);
        assert_eq!(
            row["removed_tokens"], 2_000,
            "the session's own total covers the earlier requests"
        );
    }

    #[test]
    fn the_effort_is_only_ever_lowered() {
        let lowered = |asked: Value, level: Level| {
            let mut body = json!({ "model": "m", "reasoning": { "effort": asked, "summary": "auto" } });
            let change = lower_effort(&mut body, level);
            (
                change,
                body["reasoning"]["effort"].clone(),
                body["reasoning"]["summary"].clone(),
            )
        };
        let (change, effort, summary) = lowered(json!("xhigh"), Level::Low);
        assert_eq!(change, Some(("xhigh".to_string(), "low".to_string())));
        assert_eq!(
            (effort, summary),
            (json!("low"), json!("auto")),
            "only the effort changes"
        );
        assert_eq!(lowered(json!("high"), Level::Medium).1, json!("medium"));
        // Never raised, never below what was asked, top keeps it, unknown values stay.
        assert_eq!(lowered(json!("minimal"), Level::Low).0, None);
        assert_eq!(lowered(json!("low"), Level::Low).0, None);
        assert_eq!(lowered(json!("low"), Level::Medium).0, None);
        assert_eq!(lowered(json!("high"), Level::Top).0, None);
        assert_eq!(lowered(json!("turbo"), Level::Low).0, None);
        assert_eq!(lowered(json!(3), Level::Low).0, None);
        let mut none = json!({ "model": "m" });
        assert_eq!(lower_effort(&mut none, Level::Low), None);
        assert_eq!(none, json!({ "model": "m" }));
    }

    #[test]
    fn router_apply_allows_by_level() {
        assert!(!RouterApply::Off.allows(Level::Low));
        assert!(RouterApply::LowOnly.allows(Level::Low) && !RouterApply::LowOnly.allows(Level::Medium));
        assert!(RouterApply::LowAndMedium.allows(Level::Medium) && !RouterApply::LowAndMedium.allows(Level::Top));
    }

    #[test]
    fn the_folder_picker_starts_at_home_and_survives_a_deleted_folder() {
        let home = tempfile::tempdir().unwrap();
        let h = home.path().canonicalize().unwrap();
        std::fs::create_dir_all(h.join("code/shop/.git")).unwrap();
        std::fs::create_dir_all(h.join("notes")).unwrap();
        let names = |v: &Value| -> Vec<String> {
            v["folders"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| f["name"].as_str().unwrap().to_string())
                .collect()
        };

        // Nothing typed and no workspace limit: the home folder.
        let start = browse_listing(None, &[], Some(&h));
        assert_eq!(start["path"].as_str(), Some(h.to_str().unwrap()));
        assert_eq!(names(&start), ["code", "notes"]);
        assert_eq!(names(&browse_listing(Some("  "), &[], Some(&h))), ["code", "notes"]);
        assert_eq!(names(&browse_listing(Some("~/code"), &[], Some(&h))), ["shop"]);

        // A folder that was deleted: the nearest one above it, with a note.
        let gone = h.join("code/old-project/src");
        let up = browse_listing(Some(gone.to_str().unwrap()), &[], Some(&h));
        assert_eq!(up["path"].as_str(), Some(h.join("code").to_str().unwrap()));
        assert_eq!(names(&up), ["shop"]);
        assert!(up["note"].as_str().unwrap().contains("does not exist"), "{up}");
        assert_eq!(up["folders"][0]["git"], true);

        // With workspaces, nothing typed lists them; outside them is refused.
        let ws = vec![h.join("code")];
        let roots = browse_listing(None, &ws, Some(&h));
        assert_eq!(
            roots["folders"][0]["path"].as_str(),
            Some(h.join("code").to_str().unwrap())
        );
        assert!(browse_listing(Some(h.join("notes").to_str().unwrap()), &ws, Some(&h))["error"].is_string());
        // No home and nothing typed: a message, not a silent empty list.
        assert!(browse_listing(None, &[], None)["error"].is_string());
    }
    use super::*;

    fn patch(v: Value) -> SettingsPatch {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn old_settings_files_load_and_shorten_reads_maps_the_skeleton() {
        let old: Settings = serde_json::from_value(json!({
            "inject_context": false, "shorten_outputs": true, "shorten_reads": true, "context_budget": 900, "auto_index": true
        }))
        .unwrap();
        assert_eq!(old.rules.skeleton, Mode::On);
        assert!(old.shorten_reads && !old.inject_context);
        assert_eq!(old.context_budget, 900);
        assert_eq!(old.rules.check, Mode::On, "the other rules take their defaults");
        assert_eq!(old.holdout_share, 0.0);
        let off: Settings = serde_json::from_value(json!({ "shorten_reads": false })).unwrap();
        assert_eq!(off.rules.skeleton, Mode::Shadow);
        // An explicit rules.skeleton wins in a file.
        let both: Settings =
            serde_json::from_value(json!({ "shorten_reads": true, "rules": { "skeleton": "off" } })).unwrap();
        assert_eq!((both.rules.skeleton, both.shorten_reads), (Mode::Off, false));
        let empty: Settings = serde_json::from_value(json!({})).unwrap();
        assert_eq!(empty, Settings::default());
        assert_eq!(empty.rules.skeleton, Mode::Shadow, "shadow by default");
        assert!(serde_json::from_value::<Settings>(json!({ "rules": { "check": "maybe" } })).is_err());
        let future: Settings = serde_json::from_value(json!({ "rules": { "a_later_rule": "on" }, "x": 1 })).unwrap();
        assert_eq!(future, Settings::default());
        for share in [json!(-0.5), json!(1.5)] {
            let s: Settings = serde_json::from_value(json!({ "holdout_share": share })).unwrap();
            assert_eq!(s.holdout_share, 0.0);
        }
        // Written and read back: the same.
        let round: Settings = serde_json::from_str(&serde_json::to_string(&old).unwrap()).unwrap();
        assert_eq!(round, old);
        // The prompt enhancer is on unless the file says otherwise; the arm of
        // a run is never read back, so a restart ends it.
        assert!(old.enhance_prompts, "on by default");
        let plain: Settings = serde_json::from_value(json!({ "enhance_prompts": false, "ab_arm": "off" })).unwrap();
        assert!(!plain.enhance_prompts && plain.ab_arm.is_empty(), "{plain:?}");
        assert!(!plain.features_off(), "off outside a run leaves the notes alone");
        let round: Settings = serde_json::from_str(&serde_json::to_string(&plain).unwrap()).unwrap();
        assert_eq!(round, plain);
    }

    #[test]
    fn the_enhancer_is_a_setting_and_a_run_sets_it_for_its_arm() {
        let mut s = Settings::default();
        s.apply(patch(json!({ "enhance_prompts": false })), 100).unwrap();
        assert!(!s.enhance_prompts && !s.features_off());
        s.apply(patch(json!({ "inject_context": false })), 100).unwrap();
        assert!(!s.enhance_prompts, "a request that does not name it keeps it");
        // The lines need the enhancer and graph context: with either off,
        // nobody is in a test.
        let drawn = |s: &Settings| {
            let key = "conversation-1";
            [s.batch_arm(true, key), s.focus_arm(true, key)]
        };
        for (word, arms) in [("on", false), ("trial", true)] {
            for (context, enhance) in [(true, false), (false, true), (true, true)] {
                let set = json!({ "inject_context": context, "enhance_prompts": enhance, "batch_reads": word, "focus_line": word });
                s.apply(patch(set), 100).unwrap();
                for (goes, arm) in drawn(&s) {
                    match (context && enhance, arms) {
                        (false, _) => assert_eq!((goes, arm), (false, None)),
                        (true, false) => assert_eq!((goes, arm), (true, None)),
                        (true, true) => assert_eq!(arm, Some(goes)),
                    }
                }
            }
        }
        // `argus ab --variant features` switches graph context, the rules and
        // the enhancer with the arm, and puts back what it read when the run ends.
        let arm = |on: bool, name: &str| json!({ "inject_context": on, "shorten_outputs": on, "enhance_prompts": on, "ab_arm": name });
        let before = serde_json::to_value(&s).unwrap();
        s.apply(patch(arm(false, "off")), 100).unwrap();
        assert!(!s.enhance_prompts && s.features_off());
        s.apply(patch(arm(true, "on")), 100).unwrap();
        assert!(s.enhance_prompts && !s.features_off());
        s.apply(patch(before), 100).unwrap();
        assert!(s.enhance_prompts && s.ab_arm.is_empty());
        // A person who has it off keeps it off after a run of another variant.
        s.apply(patch(json!({ "enhance_prompts": false })), 100).unwrap();
        let before = serde_json::to_value(&s).unwrap();
        s.apply(patch(json!({ "ab_arm": "on" })), 100).unwrap();
        s.apply(patch(before), 100).unwrap();
        assert!(!s.enhance_prompts && !s.features_off());
    }

    #[test]
    fn both_arms_of_a_terse_or_batch_run_keep_the_notes_with_the_enhancer_off() {
        let mut s = Settings::default();
        let mine = json!({
            "enhance_prompts": false,
            "working_map": "on",
            "table_notes": "trial",
            "profile_notes": "on",
            "duplicate_notes": "off",
        });
        s.apply(patch(mine), 100).unwrap();
        let notes = |s: &Settings| {
            let o = s.options();
            (o.working_map, o.table_notes, o.profile_notes, o.duplicate_notes)
        };
        let set = (Trial::On, Trial::Trial, Trial::On, Trial::Off);
        assert_eq!(notes(&s), set);
        // `terse` and `batch` name the arm and keep everything else.
        let before = serde_json::to_value(&s).unwrap();
        for name in ["off", "on"] {
            s.apply(patch(json!({ "ab_arm": name })), 100).unwrap();
            assert!(!s.enhance_prompts && !s.features_off(), "{name}");
            assert_eq!(notes(&s), set, "{name}");
        }
        s.apply(patch(before.clone()), 100).unwrap();
        assert_eq!(notes(&s), set);
        // The arm of `features` with Argus off only counts its notes; one set
        // to off stays off. The on arm sends them as set.
        let features = |on: bool, name: &str| json!({ "inject_context": on, "shorten_outputs": on, "enhance_prompts": on, "ab_arm": name });
        s.apply(patch(features(false, "off")), 100).unwrap();
        assert!(s.features_off());
        assert_eq!(notes(&s), (Trial::Shadow, Trial::Shadow, Trial::Shadow, Trial::Off));
        s.apply(patch(features(true, "on")), 100).unwrap();
        assert_eq!(notes(&s), set);
        s.apply(patch(before), 100).unwrap();
        assert!(!s.enhance_prompts && s.ab_arm.is_empty() && !s.features_off());
        assert_eq!(notes(&s), set);
    }

    #[test]
    fn a_request_changes_only_what_it_names() {
        let mut s = Settings::default();
        s.apply(patch(json!({ "rules": { "noise": "on" }, "holdout_share": 0.25 })), 100)
            .unwrap();
        assert_eq!(
            (s.rules.noise, s.holdout_share, s.inject_context),
            (Mode::On, 0.25, true)
        );
        // A client that knows only shorten_reads and sends the rest back as read.
        let mut sent = serde_json::to_value(&s).unwrap();
        sent["shorten_reads"] = json!(true);
        s.apply(patch(sent), 100).unwrap();
        assert_eq!((s.rules.skeleton, s.shorten_reads), (Mode::On, true));
        // A client that changes rules.skeleton and sends shorten_reads back as read.
        let mut sent = serde_json::to_value(&s).unwrap();
        sent["rules"]["skeleton"] = json!("off");
        s.apply(patch(sent), 100).unwrap();
        assert_eq!((s.rules.skeleton, s.shorten_reads), (Mode::Off, false));
        // Demotions are the daemon's: a request lifts one only by name.
        s.demoted
            .insert("check".into(), "recovery 20.0% over 200 items since 2026-11-01".into());
        let mut sent = serde_json::to_value(Settings::default()).unwrap();
        sent["demoted"] = json!({});
        s.apply(patch(sent), 100).unwrap();
        assert!(s.demoted.contains_key("check"));
        assert_eq!(s.effective_mode(RuleId::Check), Mode::Shadow);
        assert_eq!(s.options().rules.check, Mode::Shadow, "a demoted rule runs in shadow");
        s.apply(patch(json!({ "clear_demotion": "check" })), 1234).unwrap();
        assert!(s.demoted.is_empty());
        assert_eq!(s.rule_since["check"], 1234);
        assert_eq!(s.options().rules.check, Mode::On);
        assert!(s.apply(patch(json!({ "clear_demotion": "nope" })), 1).is_err());
        assert!(s.apply(patch(json!({ "rules": { "check": 3 } })), 1).is_err());
    }

    #[test]
    fn an_unreadable_settings_file_gives_the_defaults_and_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load_saved(dir.path()).1.is_none(), "no file: no error");
        std::fs::write(
            dir.path().join("daemon.json"),
            r#"{"repos":["/work/a"],"settings":{"rules":{"check":"sometimes"}}}"#,
        )
        .unwrap();
        let (saved, error) = load_saved(dir.path());
        assert_eq!(saved.repos, ["/work/a"], "the repository list is kept");
        assert!(saved.settings.is_none());
        let error = error.expect("an error to show");
        assert!(
            error.contains("daemon.json") && error.contains("default settings"),
            "{error}"
        );
        assert!(dir.path().join("daemon.json.unreadable").exists());
        std::fs::write(dir.path().join("daemon.json"), "{not json").unwrap();
        let (saved, error) = load_saved(dir.path());
        assert!(saved.repos.is_empty() && error.is_some());
    }

    #[test]
    fn a_new_default_reaches_a_file_that_has_the_old_one_once() {
        let dir = tempfile::tempdir().unwrap();
        let read = |text: &str| {
            std::fs::write(dir.path().join("daemon.json"), text).unwrap();
            let (saved, error) = load_saved(dir.path());
            assert!(error.is_none(), "{error:?}");
            saved.settings.unwrap()
        };
        let new = Settings::default();
        assert_eq!(new.working_map, Trial::Trial);
        // Every setting is written out in the file, so an old default looks chosen.
        let old = read(r#"{"settings":{"working_map":"shadow","table_notes":"shadow"}}"#);
        assert_eq!((old.working_map, old.table_notes), (Trial::Trial, Trial::Shadow));
        assert_eq!((old.focus_line, old.compact_limit), (new.focus_line, new.compact_limit));
        // What was chosen stays, and so does `shadow` once the file is a new one.
        for word in ["off", "on"] {
            let kept = read(&format!(r#"{{"settings":{{"working_map":"{word}"}}}}"#));
            assert_eq!(trial_name(kept.working_map), word);
        }
        let again = read(r#"{"settings":{"working_map":"shadow"},"defaults":1}"#);
        assert_eq!(again.working_map, Trial::Shadow);
    }

    #[test]
    fn a_history_that_changed_is_a_warning_only_where_argus_rewrites() {
        let seen = |proxy_breaks, client_breaks| PrefixStats {
            proxy_breaks,
            client_breaks,
            ..PrefixStats::default()
        };
        assert_eq!(history_changed(0, true, &seen(1, 1)), None);
        assert_eq!(history_changed(3, false, &seen(0, 2)), None, "Codex changed it");
        assert_eq!(
            history_changed(1, true, &seen(0, 2)).unwrap(),
            "the provider kept a reasoning item from the model, because something earlier in the conversation had changed. \
             Requests with such a change so far: 0 by Argus, 2 by Codex"
        );
        // This request went out as it came, after others that did not.
        let warning = history_changed(3, false, &seen(1, 0)).unwrap();
        assert!(warning.contains("kept 3 reasoning items"), "{warning}");
    }

    #[test]
    fn a_compaction_limit_is_zero_or_in_its_range() {
        let mut s = Settings::default();
        assert_eq!(s.compact_limit, 150_000);
        for good in [0, 100_000, 120_000, 2_000_000] {
            s.apply(patch(json!({ "compact_limit": good })), 1).unwrap();
            assert_eq!(s.compact_limit, good);
        }
        for bad in [
            json!(99_999),
            json!(2_000_001),
            json!(-1),
            json!(150_000.5),
            json!("150000"),
        ] {
            let error = s
                .apply(patch(json!({ "compact_limit": bad })), 1)
                .unwrap_err()
                .to_string();
            assert!(error.starts_with("compact_limit: expected 0, or a number of tokens from 100000 to 2000000"));
            assert_eq!(s.compact_limit, 2_000_000, "{bad} changes nothing");
        }
        let read: Settings = serde_json::from_value(json!({ "compact_limit": 5 })).unwrap();
        assert_eq!(read.compact_limit, 150_000, "a bad value in the file gives the default");
    }

    #[test]
    fn the_holdout_bucket_is_stable_and_follows_the_share() {
        let keys: Vec<String> = (0..400).map(|i| format!("conversation-{i}")).collect();
        for k in &keys {
            assert_eq!(holdout_bucket(k), holdout_bucket(k));
            assert!((0.0..1.0).contains(&holdout_bucket(k)));
            assert!(!in_holdout(0.0, k), "share 0 holds out nobody");
            assert!(in_holdout(1.0, k), "share 1 holds out everybody");
        }
        let held = keys.iter().filter(|k| in_holdout(0.25, k)).count();
        assert!((60..=140).contains(&held), "{held} of 400 at 25%");
    }

    #[test]
    fn tools_are_grouped_as_codex_names_them() {
        let body = json!({
            "tools": [
                { "type": "function", "name": "exec_command", "description": "Runs a command.", "parameters": {} },
                { "type": "custom", "name": "apply_patch", "description": "Patches files.", "format": {} },
                { "type": "web_search" },
                { "type": "function", "name": "mcp__github__create_issue", "description": "Creates an issue.", "parameters": {} },
                { "type": "namespace", "name": "mcp__docs__", "description": "Docs.", "tools": [
                    { "type": "function", "name": "lookup", "description": "Looks up.", "parameters": {} },
                    { "type": "function", "name": "fetch", "description": "Fetches.", "parameters": {} }
                ] },
                { "type": "namespace", "name": "mcp__linear", "description": "", "tools": [
                    { "type": "function", "name": "list_issues", "description": "Lists.", "parameters": {} }
                ] },
                { "type": "namespace", "name": "functions", "description": "", "tools": [
                    { "type": "function", "name": "update_plan", "description": "Plans.", "parameters": {} }
                ] }
            ],
            "input": [
                { "type": "additional_tools", "role": "developer", "tools": [
                    { "type": "namespace", "name": "multi_agent", "description": "", "tools": [
                        { "type": "function", "name": "spawn", "description": "Spawns.", "parameters": {} }
                    ] }
                ] }
            ]
        });
        let defs = tool_defs(&body);
        let groups: Vec<(&str, &str, bool)> = defs
            .iter()
            .map(|d| (d.name.as_str(), d.group.as_str(), d.mcp))
            .collect();
        assert_eq!(
            groups,
            [
                ("exec_command", "built-in", false),
                ("apply_patch", "built-in", false),
                ("web_search", "built-in", false),
                ("mcp__github__create_issue", "github", true),
                ("mcp__docs__lookup", "docs", true),
                ("mcp__docs__fetch", "docs", true),
                ("mcp__linearlist_issues", "linear", true),
                ("update_plan", "built-in", false),
                ("multi_agentspawn", "multi_agent", false),
            ]
        );
        assert!(defs.iter().all(|d| d.tokens > 0));
        assert_eq!(tools_hash(&body), tools_hash(&body.clone()));
        assert_ne!(tools_hash(&body), tools_hash(&json!({ "tools": [] })));
        assert_eq!(instructions_text(&json!({ "instructions": "Be brief." })), "Be brief.");
        let newer = json!({ "input": [
            { "type": "additional_tools", "tools": [] },
            { "type": "message", "role": "developer", "content": [{ "type": "input_text", "text": "Base." }] },
            { "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "hi" }] }
        ] });
        assert!(instructions_text(&newer).contains("Base."));
        assert_eq!(instructions_text(&json!({ "input": [] })), "");
    }

    fn judged(id: &str, started_at: i64, rule: &str, judged: u64, recovered: u64) -> UsageRecord {
        let mut totals = RuleTotals::default();
        totals.by_rule.insert(
            rule.to_string(),
            RuleStats {
                items: judged,
                judged,
                recovered,
                ..RuleStats::default()
            },
        );
        UsageRecord {
            id: id.to_string(),
            mode: "proxy".to_string(),
            started_at,
            rule_stats: serde_json::to_string(&totals).unwrap(),
            ..UsageRecord::default()
        }
    }

    #[test]
    fn a_rule_over_the_recovery_threshold_is_demoted() {
        let day = 86_400;
        let records = vec![
            judged("a", 20_000 * day, "check", 120, 24),
            judged("b", 20_001 * day, "check", 80, 16),
            judged("c", 20_000 * day, "search_cap", 400, 4),
            judged("d", 20_000 * day, "line_clip", 300, 200),
        ];
        let settings = Settings::default();
        let due = due_demotions(&settings, &records);
        assert_eq!(
            due,
            [(
                "check".to_string(),
                format!("recovery 20.0% over 200 items since {}", date_of(20_000 * day))
            )],
            "line_clip is in shadow: never demoted"
        );
        let (totals, _) = rule_totals(&records, &BTreeMap::new());
        let (rate, healthy, _) = rule_rate(&totals["search_cap"]);
        assert_eq!((rate, healthy), (Some(0.01), true));
        // Below the minimum, nothing is judged.
        assert!(due_demotions(&settings, &records[..1]).is_empty());
        // Counting restarts after a demotion is cleared.
        let mut since = settings.clone();
        since.rule_since.insert("check".into(), 20_001 * day);
        assert!(due_demotions(&since, &records).is_empty());
        let mut demoted = settings;
        demoted.demoted.insert("check".into(), "x".into());
        assert!(due_demotions(&demoted, &records).is_empty(), "demoted once");
        assert_eq!(date_of(0), "1970-01-01");
        assert_eq!(date_of(1_771_200_000), "2026-02-16");
        assert_eq!(date_of(951_782_400), "2000-02-29");
    }

    #[test]
    fn a_cold_restart_needs_a_gap_a_large_request_and_a_cache_miss() {
        let mut conv = Conv {
            key: "k".into(),
            session: Session::default(),
            record: UsageRecord::default(),
            repo: None,
            requests: 0,
            routed: false,
            holdout: false,
            copy: None,
            background: None,
            background_requests: BTreeMap::new(),
            background_input: BTreeMap::new(),
            background_cached: BTreeMap::new(),
            background_input_requests: BTreeMap::new(),
            background_cached_basis: BTreeMap::new(),
            guardian_parent: None,
            guardian: crate::guardian::Stats::default(),
            background_removed: BTreeMap::new(),
            waited_for_graph: false,
            carried: Carried::default(),
            limit_told: None,
            raw_retries: 0,
            withheld: WithheldItems::default(),
            effort: String::new(),
            cold_restarts: 0,
            cold_tokens: 0,
            last_response_at: None,
            last_input_tokens: 0,
            fixed: FixedPrefix::default(),
        };
        let usage = |input, cached| Usage {
            input_tokens: input,
            cached_input_tokens: cached,
            ..Usage::default()
        };
        conv.observe_response(950, 1000, &usage(50_000, 0));
        conv.observe_response(1050, 1100, &usage(52_000, 1000));
        assert_eq!(conv.cold_restarts, 0, "no gap");
        conv.observe_response(1450, 1500, &usage(53_000, 40_000));
        assert_eq!(conv.cold_restarts, 0, "a gap, but the cache held");
        conv.observe_response(1950, 2000, &usage(54_000, 3_000));
        assert_eq!((conv.cold_restarts, conv.cold_tokens), (1, 50_000));
        conv.last_input_tokens = 1000;
        conv.observe_response(2950, 3000, &usage(2000, 0));
        assert_eq!(conv.cold_restarts, 1, "too small to matter");
        assert_eq!(conv.monitor_json().cold_restarts, 1);
    }

    #[test]
    fn time_the_model_takes_to_answer_is_not_an_idle_gap() {
        let mut conv = Conv {
            key: "k".into(),
            session: Session::default(),
            record: UsageRecord::default(),
            repo: None,
            requests: 0,
            routed: false,
            holdout: false,
            copy: None,
            background: None,
            background_requests: BTreeMap::new(),
            background_input: BTreeMap::new(),
            background_cached: BTreeMap::new(),
            background_input_requests: BTreeMap::new(),
            background_cached_basis: BTreeMap::new(),
            guardian_parent: None,
            guardian: crate::guardian::Stats::default(),
            background_removed: BTreeMap::new(),
            waited_for_graph: false,
            carried: Carried::default(),
            limit_told: None,
            raw_retries: 0,
            withheld: WithheldItems::default(),
            effort: String::new(),
            cold_restarts: 0,
            cold_tokens: 0,
            last_response_at: None,
            last_input_tokens: 0,
            fixed: FixedPrefix::default(),
        };
        let usage = |input, cached| Usage {
            input_tokens: input,
            cached_input_tokens: cached,
            ..Usage::default()
        };
        conv.observe_response(950, 1000, &usage(50_000, 0));
        // Sent 200 s after the previous response, answered after 200 s more:
        // the cache had not expired when the request came.
        conv.observe_response(1200, 1400, &usage(52_000, 1000));
        assert_eq!(conv.cold_restarts, 0);
        // Sent 400 s after the previous response ended.
        conv.observe_response(1800, 1850, &usage(54_000, 1000));
        assert_eq!((conv.cold_restarts, conv.cold_tokens), (1, 51_000));
    }

    #[test]
    fn traces_are_bounded() {
        let mut traces = Traces::default();
        for c in 0..TRACE_CONVERSATIONS + 5 {
            traces.push(&format!("c{c}"), Trace::default());
        }
        assert_eq!(traces.by_conv.len(), TRACE_CONVERSATIONS);
        assert!(!traces.by_conv.contains_key("c0") && traces.by_conv.contains_key("c204"));
        for r in 0..TRACE_REQUESTS + 3 {
            traces.push(
                "c204",
                Trace {
                    request: r as u64,
                    ..Trace::default()
                },
            );
        }
        let list = &traces.by_conv["c204"];
        assert_eq!(list.len(), TRACE_REQUESTS);
        assert_eq!(list.back().map(|t| t.request), Some(TRACE_REQUESTS as u64 + 2));
        assert_eq!(trace_id("sessions/abc-1/requests"), Some("abc-1"));
        assert_eq!(trace_id("sessions/requests"), None);
        assert_eq!(trace_id("sessions//requests"), None);
        let h = health().to_string();
        assert!(h.starts_with(r#"{"ok":true,"name":"argus","version":""#), "{h}");
        assert!(h.ends_with(r#","api":"/argus/api"}"#), "{h}");
    }

    #[test]
    fn the_status_says_which_certificates_and_proxy_the_calls_use() {
        let dir = tempfile::tempdir().unwrap();
        let daemon = daemon_in(dir.path());
        let status = daemon.status();
        let outbound = &status["outbound"];
        assert_eq!(outbound["certificates"], argus_core::outbound::Outbound::certificates());
        assert_eq!(outbound["text"], daemon.outbound().describe());
        assert!(outbound["pac_ignored"].is_boolean(), "{outbound}");
        assert_eq!(
            outbound["proxy"].is_null(),
            outbound["proxy_from"].is_null(),
            "{outbound}"
        );
        // The fields from before stay.
        assert_eq!(status["version"], env!("CARGO_PKG_VERSION"));
        assert!(status["listen"].is_string() && status["upstream_api"].is_string());
        // The provider is never reached through a proxy at a local address.
        assert!(daemon
            .agent
            .to("http://127.0.0.1:9/v1/responses")
            .config()
            .proxy()
            .is_none());
    }

    /// A daemon of its own, over an empty Codex home.
    fn daemon_in(dir: &Path) -> Arc<Daemon> {
        let mut cfg = Config::new(dir.join("data"));
        cfg.codex_home = Some(dir.join("codex"));
        Daemon::open(cfg).unwrap()
    }

    #[test]
    fn no_graph_tool_points_to_an_answer_that_never_arrived() {
        let dir = tempfile::tempdir().unwrap();
        let daemon = daemon_in(dir.path());
        let call =
            json!({ "method": "tools/call", "params": { "name": "search_symbols", "_meta": { "threadId": "t1" } } });
        daemon.mcp_undelivered(&call);
        assert_eq!(daemon.mcp_asker(&call), None, "a thread Argus has not seen");
        let body = json!({ "input": [{ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": "hi" }] }] });
        daemon.rewrite(
            &serde_json::to_vec(&body).unwrap(),
            Some("t1"),
            &Origin::default(),
            false,
        );
        let before = daemon.mcp_asker(&call);
        assert!(before.is_some() && daemon.mcp_asker(&call) == before);
        daemon.mcp_undelivered(&call);
        assert_ne!(daemon.mcp_asker(&call), before);
    }

    /// Put `root` on the daemon's list with an index that never ends.
    fn add_indexing(daemon: &Daemon, root: &Path) {
        let repo = Repo {
            root: root.to_path_buf(),
            state: Mutex::new(RepoState::Indexing),
            bulky: Mutex::default(),
            index_seconds: Mutex::default(),
            stats: Mutex::default(),
            beside: Mutex::default(),
        };
        lock(&daemon.repos).insert(root.to_path_buf(), Arc::new(repo));
    }

    fn git(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=Dev", "-c", "user.email=dev@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// In `root` the repositories `project` and `other`, and `worktree` of the first.
    fn checkouts(root: &Path) -> [PathBuf; 3] {
        let [project, worktree, other] = ["project", "worktree", "other"].map(|name| root.join(name));
        for repo in [&project, &other] {
            std::fs::create_dir(repo).unwrap();
            std::fs::write(repo.join("a.py"), "def warm_cache():\n    pass\n").unwrap();
            git(repo, &["init", "-q", "-b", "main"]);
            git(repo, &["add", "."]);
            git(repo, &["commit", "-q", "-m", "Add a"]);
        }
        git(
            &project,
            &["worktree", "add", "-q", "-b", "issue", worktree.to_str().unwrap()],
        );
        [project, worktree, other]
    }

    fn info(root: &Path) -> argus_projects::ProjectInfo {
        argus_projects::ProjectInfo {
            id: "p1".to_string(),
            root: root.to_path_buf(),
            ..Default::default()
        }
    }

    #[test]
    fn the_board_has_a_project_indexed_only_where_the_user_allows_it() {
        use argus_board::Host;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let [project, _, other] = checkouts(&root);
        let plain = root.join("plain");
        std::fs::create_dir_all(project.join("sub")).unwrap();
        std::fs::create_dir(&plain).unwrap();
        let mut cfg = Config::new(root.join("data"));
        cfg.codex_home = Some(root.join("codex"));
        cfg.workspaces = vec![project.clone(), plain.clone()];
        let daemon = Daemon::open(cfg).unwrap();
        let listed = || lock(&daemon.repos).keys().cloned().collect::<Vec<_>>();

        lock(&daemon.settings).auto_index = false;
        daemon.prepare(&project);
        assert!(listed().is_empty(), "it is turned off");
        lock(&daemon.settings).auto_index = true;
        for refused in [&plain, &other, &root.join("gone")] {
            daemon.prepare(refused);
            assert!(listed().is_empty(), "{}", refused.display());
        }
        daemon.prepare(&project);
        assert_eq!(listed(), std::slice::from_ref(&project));
        // What is there stays, also for a folder inside it.
        let first = daemon.holding(&project).unwrap();
        daemon.prepare(&project);
        daemon.prepare(&project.join("sub"));
        daemon.register(&project, false).unwrap();
        assert_eq!(listed(), std::slice::from_ref(&project));
        assert!(Arc::ptr_eq(&first, &daemon.holding(&project).unwrap()));
    }

    #[test]
    fn a_run_waits_for_a_first_index_only() {
        use argus_board::Host;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let [project, worktree, _] = checkouts(&root);
        let daemon = daemon_in(&root);
        let waits = || daemon.indexing(&info(&project), &worktree);
        assert!(!waits(), "nobody indexes it");
        add_indexing(&daemon, &project);
        assert!(waits());
        *lock(&daemon.holding(&project).unwrap().state) = RepoState::Failed("no".to_string());
        assert!(!waits());
        add_indexing(&daemon, &worktree);
        assert!(waits(), "that of the worktree is still to come");
        daemon.add_repo(&project).unwrap();
        assert!(daemon.wait_ready(&project, Duration::from_secs(60)).is_some());
        assert!(!waits(), "the main checkout can answer");
        let state = daemon.holding(&project).unwrap();
        let _busy = lock(&state.state);
        assert!(!waits(), "so can one that is asked by others right now");
    }

    #[test]
    fn a_folder_in_use_is_ready_only_with_its_counts() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let [project, worktree, _] = checkouts(&root);
        let daemon = daemon_in(&root);
        let told = |root: &Path| {
            let repo = daemon.holding(root).unwrap();
            let _in_use = lock(&repo.state);
            let told = daemon.repo_json(&repo);
            (
                told["state"].as_str().unwrap().to_string(),
                told["files"].as_i64().unwrap(),
            )
        };
        add_indexing(&daemon, &worktree);
        assert_eq!(told(&worktree), ("indexing".to_string(), 0));
        daemon.add_repo(&project).unwrap();
        assert!(daemon.wait_ready(&project, Duration::from_secs(60)).is_some());
        let (state, files) = told(&project);
        assert!(
            state == "ready" && files > 0,
            "{state} {files}: no status was asked for before"
        );
    }

    #[test]
    fn an_index_that_panics_has_failed() {
        let state = RepoState::after(|| panic!("slice index out of range"));
        let RepoState::Failed(why) = state else {
            panic!("it is not being indexed any more")
        };
        assert_eq!(why, "the index broke off: slice index out of range");
        let failed = RepoState::after(|| anyhow::bail!("no space left"));
        assert!(matches!(failed, RepoState::Failed(why) if why == "no space left"));
    }

    #[test]
    fn a_brief_says_whether_the_code_was_looked_up() {
        use argus_board::Host;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let [project, worktree, _] = checkouts(&root);
        let daemon = daemon_in(&root);
        let episode = argus_memory::Episode {
            project_id: "p1".to_string(),
            of: "another".to_string(),
            title: "Make warm_cache fast".to_string(),
            ..Default::default()
        };
        argus_memory::remember_episode(&daemon.usage, &episode).unwrap();
        let brief = || {
            daemon.brief(&argus_board::BriefAsk {
                project: &info(&project),
                root: &worktree,
                text: "warm_cache forgets",
                contexts: &[],
                skip: "this",
            })
        };
        let only_the_past = |why: &str| {
            let brief = brief();
            let text = brief.text.unwrap();
            assert!(!brief.whole && text.contains("Make warm_cache fast"), "{why}: {text}");
            assert!(!text.contains("a.py"), "{why}: {text}");
        };
        only_the_past("no graph");
        add_indexing(&daemon, &project);
        only_the_past("a first index");
        daemon.add_repo(&project).unwrap();
        assert!(daemon.wait_ready(&project, Duration::from_secs(60)).is_some());
        let known = brief();
        let text = known.text.unwrap();
        assert!(known.whole && text.contains("Make warm_cache fast"), "{text}");
        assert!(text.contains("a.py:1-2  function warm_cache"), "{text}");
        if let RepoState::Ready(server) = &*lock(&daemon.holding(&project).unwrap().state) {
            server.set_rebuilding(true);
        }
        only_the_past("a graph that is being rebuilt");
    }

    /// What someone typed in `folder`, as the first request of a conversation.
    fn typed_in(folder: &Path, text: &str) -> Value {
        let message = |text: &str| json!({ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": text }] });
        let context = format!(
            "<environment_context>\n  <cwd>{}</cwd>\n</environment_context>",
            folder.display()
        );
        json!({ "model": "gpt-test", "input": [message(&context), message(text)] })
    }

    /// The same request after the agent ran `command`, which printed `output`.
    fn after(mut request: Value, command: &str, output: &str) -> Value {
        let arguments = json!({ "command": ["bash", "-lc", command] }).to_string();
        let items = request["input"].as_array_mut().unwrap();
        items.push(json!({ "type": "function_call", "name": "shell", "call_id": "c1", "arguments": arguments }));
        let output = format!("Exit code: 0\nWall time: 0.1 seconds\nOutput:\n{output}");
        items.push(json!({ "type": "function_call_output", "call_id": "c1", "output": output }));
        request
    }

    /// What goes out for a request of `conversation`, and how long that took.
    fn sent(daemon: &Arc<Daemon>, conversation: &str, request: &Value) -> (String, Duration) {
        let began = Instant::now();
        let body = serde_json::to_vec(request).unwrap();
        let sent = daemon.rewrite(&body, Some(conversation), &Origin::default(), false);
        (String::from_utf8(sent.unwrap().body).unwrap(), began.elapsed())
    }

    /// What `work` answers. It runs on a thread of its own, since one that hangs cannot be stopped.
    fn in_time<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
        let (tell, told) = std::sync::mpsc::channel();
        std::thread::spawn(move || tell.send(work()));
        told.recv_timeout(Duration::from_secs(60)).expect("an answer in time")
    }

    #[test]
    fn a_graph_that_something_keeps_holds_up_no_other_project_and_its_own_not_for_long() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let [project, _, other] = checkouts(&root);
        let daemon = daemon_in(&root);
        for repo in [&project, &other] {
            daemon.add_repo(repo).unwrap();
            assert!(daemon.wait_ready(repo, Duration::from_secs(60)).is_some());
        }
        let ask = |conversation: &str, folder: &Path| {
            sent(
                &daemon,
                conversation,
                &typed_in(folder, "`warm_cache` forgets what it holds"),
            )
        };
        let has_code = |sent: &str| sent.contains("a.py:1-2");
        assert!(has_code(&ask("t1", &project).0));
        let held = daemon.holding(&project).unwrap();
        let (tell, told) = std::sync::mpsc::channel();
        let keeps = std::thread::spawn(move || {
            let _in_use = lock(&held.state);
            tell.send(()).unwrap();
            std::thread::sleep(GRAPH_WAIT * 2);
        });
        told.recv().unwrap();
        std::thread::scope(|s| {
            let waits = s.spawn(|| ask("t2", &project));
            std::thread::sleep(Duration::from_millis(500));
            let began = Instant::now();
            assert!(daemon.status()["repos"]
                .as_array()
                .is_some_and(|repos| repos.len() == 2));
            assert!(began.elapsed() < Duration::from_secs(3), "status {:?}", began.elapsed());
            let (text, took) = ask("t3", &other);
            assert!(has_code(&text) && took < Duration::from_secs(3), "{took:?}: {text}");
            let (text, took) = waits.join().unwrap();
            assert!(!has_code(&text), "it goes out without the graph: {text}");
            assert!(took < GRAPH_WAIT + Duration::from_secs(3), "{took:?}");
        });
        keeps.join().unwrap();
        assert!(has_code(&ask("t4", &project).0));
    }

    #[test]
    fn only_what_is_typed_waits_for_a_graph_that_is_being_rebuilt() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let [project, _, _] = checkouts(&root);
        let daemon = daemon_in(&root);
        daemon.add_repo(&project).unwrap();
        assert!(daemon.wait_ready(&project, Duration::from_secs(60)).is_some());
        let rebuilding = |on: bool| match &mut *lock(&daemon.holding(&project).unwrap().state) {
            RepoState::Ready(server) => {
                // No refresh of its own, which would end the one that is played here.
                server.keep_fresh = false;
                server.set_rebuilding(on);
            }
            _ => panic!("it was ready"),
        };
        rebuilding(true);
        let typed = typed_in(&project, "`warm_cache` forgets what it holds");
        let (_, took) = sent(&daemon, "t1", &after(typed.clone(), "make test", "ok"));
        assert!(took < REBUILD_WAIT / 3, "{took:?}");
        std::thread::scope(|s| {
            let waits = s.spawn(|| sent(&daemon, "t2", &typed));
            std::thread::sleep(Duration::from_millis(500));
            assert!(!waits.is_finished());
            rebuilding(false);
            let (text, _) = waits.join().unwrap();
            assert!(text.contains("a.py:1-2"), "{text}");
        });
    }

    #[test]
    fn a_pipe_of_the_project_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let [project, _, _] = checkouts(&root);
        let daemon = daemon_in(&root);
        daemon.add_repo(&project).unwrap();
        assert!(daemon.wait_ready(&project, Duration::from_secs(60)).is_some());
        let made = std::process::Command::new("mkfifo")
            .arg(project.join("build.pipe"))
            .status();
        assert!(made.unwrap().success());
        let lines: String = (0..400).map(|i| format!("built part {i} of the shop\n")).collect();
        let request = after(typed_in(&project, "what did the build say?"), "cat build.pipe", &lines);
        let (text, _) = in_time(move || sent(&daemon, "t1", &request));
        assert!(text.contains("built part 0 of the shop"), "{text}");
    }

    #[test]
    fn a_graph_can_be_used_while_it_is_told_many_facts() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let [project, worktree, _] = checkouts(&root);
        let daemon = daemon_in(&root);
        let [from, to] = [&project, &worktree].map(|repo| {
            daemon.add_repo(repo).unwrap();
            assert!(daemon.wait_ready(repo, Duration::from_secs(60)).is_some());
            daemon.holding(repo).unwrap()
        });
        let facts = |repo: &Repo| match &*lock(&repo.state) {
            RepoState::Ready(server) => argus_memory::facts_to_share(server.store()).unwrap().len(),
            _ => panic!("it was ready"),
        };
        if let RepoState::Ready(server) = &*lock(&from.state) {
            for i in 0..240 {
                let fact = argus_memory::RetainInput {
                    text: format!("Shelf number {i} is for the books of the year {}.", 1700 + i),
                    ..Default::default()
                };
                argus_memory::retain(server.store(), &fact, 1_800_000_000 + i).unwrap();
            }
        }
        std::thread::scope(|s| {
            let telling = s.spawn(|| {
                let began = Instant::now();
                tell(&from, &to).unwrap();
                began.elapsed()
            });
            let mut longest = Duration::ZERO;
            while !telling.is_finished() {
                let began = Instant::now();
                drop(lock(&to.state));
                longest = longest.max(began.elapsed());
                std::thread::sleep(Duration::from_millis(5));
            }
            let all = telling.join().unwrap();
            assert!(longest < all / 3, "{longest:?} of {all:?}");
        });
        assert_eq!((facts(&from), facts(&to)), (240, 240));
    }

    #[test]
    fn past_sessions_are_found_where_a_link_leads_back_up() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let sessions = root.join("codex/sessions");
        let day = sessions.join("2026/12/25");
        std::fs::create_dir_all(&day).unwrap();
        for id in ["one", "two"] {
            let used = json!({ "total_token_usage": { "input_tokens": 9000, "output_tokens": 10 } });
            let lines = [
                json!({ "type": "session_meta", "payload": { "id": id, "source": "cli" } }),
                json!({ "type": "event_msg", "payload": { "type": "token_count", "info": used } }),
            ];
            let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
            std::fs::write(day.join(format!("rollout-2026-12-25T00-00-00-{id}.jsonl")), text).unwrap();
        }
        std::os::unix::fs::symlink("../sessions", sessions.join("again")).unwrap();
        std::os::unix::fs::symlink("..", sessions.join("2026/up")).unwrap();
        let daemon = daemon_in(&root);
        let told = in_time(move || daemon.import_history().unwrap());
        assert_eq!(told["imported"], 2, "{told}");
    }

    #[test]
    fn a_question_waits_for_a_graph_that_is_being_rebuilt() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let [project, _, _] = checkouts(&root);
        let daemon = daemon_in(&root);
        daemon.add_repo(&project).unwrap();
        assert!(daemon.wait_ready(&project, Duration::from_secs(60)).is_some());
        let rebuilding = |on: bool| match &mut *lock(&daemon.holding(&project).unwrap().state) {
            RepoState::Ready(server) => {
                // No refresh of its own, which would end the one that is played here.
                server.keep_fresh = false;
                server.set_rebuilding(on);
            }
            _ => panic!("it was ready"),
        };
        let body = json!({ "repo": project, "question": "where is warm_cache defined" });
        let began = Instant::now();
        rebuilding(true);
        let told = daemon.ask(&body).unwrap();
        assert_eq!(
            (&told["answered"], &told["why"]),
            (&json!(false), &json!("busy")),
            "{told}"
        );
        assert!(began.elapsed() >= ASK_WAIT, "it waits for as long as it may");
        assert!(
            told["reason"].as_str().unwrap().contains("brought up to date"),
            "{told}"
        );
        // One that is done in time is waited for.
        let told = std::thread::scope(|s| {
            let asked = s.spawn(|| daemon.ask(&body).unwrap());
            std::thread::sleep(Duration::from_millis(200));
            rebuilding(false);
            asked.join().unwrap()
        });
        assert_eq!(told["answered"], true, "{told}");
    }

    #[test]
    fn a_checkout_without_a_graph_is_answered_for_by_its_project() {
        use argus_agent::Host;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let [project, worktree, _] = checkouts(&root);
        let daemon = daemon_in(&root);
        let ask = |tool: &str| {
            let args = json!({ "query": "warm_cache", "text": "warm_cache is slow", "kind": "decision" });
            daemon.graph(&worktree, tool, &args).unwrap()
        };
        // The index of the project was just started: that is what it says.
        add_indexing(&daemon, &project);
        let told = ask("search_symbols");
        assert!(told.contains("project is still being indexed"), "{told}");
        daemon.add_repo(&project).unwrap();
        assert!(daemon.wait_ready(&project, Duration::from_secs(60)).is_some());
        let found = ask("search_symbols");
        assert!(
            found.starts_with("note: ") && found.contains("has no graph of its own"),
            "{found}"
        );
        assert!(found.contains("a.warm_cache"), "{found}");
        // One that Codex only names as its folder is told the same, and nothing else.
        let guessed = Asker {
            folder: Some(&worktree),
            cwd: Some(&worktree),
            by: None,
            found: Found::Guessed,
            for_others: false,
        };
        let args = json!({ "query": "warm_cache" });
        let mut waited = Duration::ZERO;
        let told = daemon.mcp_call(None, guessed, "search_symbols", &args, &mut waited);
        let told = told.unwrap();
        assert!(told.contains("has no graph of its own"), "{told}");
        assert_eq!(told.matches("note: ").count(), 1, "{told}");
        // A fact of a branch is not kept as one of another.
        assert!(ask("retain_memory").starts_with("No indexed folder holds"));
        let own = daemon
            .graph(&project, "search_symbols", &json!({ "query": "warm_cache" }))
            .unwrap();
        assert!(!own.starts_with("note: "), "{own}");
        // A folder inside an indexed one has its graph.
        let inside = daemon
            .graph(
                &project.join("sub"),
                "search_symbols",
                &json!({ "query": "warm_cache" }),
            )
            .unwrap();
        assert!(
            inside.contains("a.warm_cache") && !inside.starts_with("note: "),
            "{inside}"
        );
    }

    #[test]
    fn what_one_checkout_learns_its_project_knows() {
        use argus_agent::Host;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let [project, worktree, other] = checkouts(&root);
        let daemon = daemon_in(&root);
        let index = |repo: &Path| {
            daemon.add_repo(repo).unwrap();
            assert!(daemon.wait_ready(repo, Duration::from_secs(60)).is_some());
        };
        let retain = |repo: &Path, text: &str, key: &str| {
            let fact = json!({ "text": text, "kind": "decision", "key": key });
            let told = daemon.graph(repo, "retain_memory", &fact).unwrap();
            assert!(told.starts_with("stored"), "{told}");
        };
        let recalled = |repo: &Path, query: &str| {
            let query = json!({ "query": query });
            daemon.graph(repo, "recall_memory", &query).unwrap()
        };
        let knows = |repo: &Path, query: &str, line: &str| {
            let deadline = Instant::now() + Duration::from_secs(30);
            while !recalled(repo, query).contains(line) {
                assert!(Instant::now() < deadline, "{line}: {}", recalled(repo, query));
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        index(&project);
        index(&other);
        retain(&project, "Amounts are kept in cents.", "");
        // Known before the worktree was there.
        index(&worktree);
        knows(&worktree, "amounts", "Amounts are kept in cents. (2");
        // Learned in the worktree, and replaced in the main checkout.
        retain(&worktree, "warm_cache holds 100 entries.", "cache.size");
        knows(
            &project,
            "warm_cache",
            "warm_cache holds 100 entries. (cache.size; branch issue; ",
        );
        std::thread::sleep(Duration::from_millis(1100));
        retain(&project, "The cache drops nothing, whatever its size.", "cache.size");
        knows(&worktree, "cache", "drops nothing");
        assert!(!recalled(&worktree, "cache").contains("100 entries"));
        // The commits of a branch are no facts of the others.
        let history = recalled(&worktree, "Add a");
        let commits = history
            .lines()
            .filter(|line| line.starts_with("- [experience] Commit "));
        assert_eq!(commits.count(), 1, "{history}");
        assert!(!recalled(&other, "cache amounts").contains("cents"), "another project");
    }

    #[test]
    fn a_folder_of_a_member_that_is_gone_takes_its_graph_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let [project, worktree, _] = checkouts(&root);
        let daemon = daemon_in(&root);
        for repo in [&project, &worktree] {
            daemon.add_repo(repo).unwrap();
            assert!(daemon.wait_ready(repo, Duration::from_secs(60)).is_some());
        }
        let host: &dyn argus_team::Host = &*daemon;
        let (kept, graph) = (daemon.graph_dir(&project), daemon.graph_dir(&worktree));
        host.folder_gone(&worktree);
        assert!(graph.exists(), "the folder is still there");
        std::fs::remove_dir_all(&worktree).unwrap();
        host.folder_gone(&worktree);
        assert!(!graph.exists() && kept.exists());
        let listed: Vec<PathBuf> = lock(&daemon.repos).keys().cloned().collect();
        assert_eq!(listed, [project]);
    }

    #[test]
    fn a_folder_still_being_indexed_is_answered_for_by_its_own_project_only() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let [project, worktree, other] = checkouts(&root);
        let daemon = daemon_in(&root);
        for repo in [&project, &other] {
            daemon.add_repo(repo).unwrap();
            assert!(daemon.wait_ready(repo, Duration::from_secs(60)).is_some());
        }
        add_indexing(&daemon, &worktree);
        // The user works elsewhere meanwhile.
        *lock(&daemon.last_repo) = Some(other.clone());
        let found = |daemon: &Daemon| daemon.other_checkout(&worktree).map(|repo| repo.root.clone());
        assert_eq!(found(&daemon), Some(project.clone()));
        *lock(&daemon.last_repo) = Some(project.clone());
        assert_eq!(found(&daemon), Some(project.clone()));
        daemon.remove_repo(&project);
        assert_eq!(found(&daemon), None, "no graph of another project");
    }

    #[test]
    fn stopping_a_question_does_not_wait_for_a_graph_call() {
        use argus_providers::{ApiAsk, Heard, ProviderId, Use};
        use std::sync::atomic::AtomicBool;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("project");
        std::fs::create_dir(&root).unwrap();
        // A provider whose model asks the graph.
        let provider = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let address = format!("http://{}/v1", provider.server_addr());
        std::thread::spawn(move || {
            let call = json!({ "type": "function_call", "call_id": "c1", "name": "search_symbols",
                               "arguments": "{\"query\":\"warm_cache\"}" });
            for request in provider.incoming_requests() {
                let item = json!({ "type": "response.output_item.done", "output_index": 0, "item": call });
                let end = json!({ "type": "response.completed", "response": { "usage": {} } });
                let _ = request.respond(Response::from_string(format!("data: {item}\n\ndata: {end}\n\n")));
            }
        });
        let daemon = daemon_in(dir.path());
        let shared = argus_agent::Host::shared(&*daemon).expect("a handle of its own");
        assert!(std::ptr::addr_eq(Arc::as_ptr(&shared), Arc::as_ptr(&daemon)));
        daemon
            .providers
            .handle(&argus_projects::Call {
                method: "POST",
                path: "providers/openai",
                query: "",
                body: &json!({ "base_url": address, "api_key": "sk-test-0123456789" }),
                local: true,
            })
            .unwrap();
        // The call waits for this index, for up to 20 seconds.
        add_indexing(&daemon, &root);
        let project = argus_board::Host::projects(&*daemon).remove(0);
        let cancel = Arc::new(AtomicBool::new(false));
        let ask = ApiAsk {
            pick: Use {
                provider: ProviderId::Openai,
                model: "gpt-test".to_string(),
                effort: String::new(),
            },
            project_id: project.id,
            root,
            instructions: "Help.".to_string(),
            prompt: "Where is warm_cache?".to_string(),
            cache_key: "test".to_string(),
            cancel: cancel.clone(),
        };
        let mut stopped = None;
        let answer = argus_board::Host::ask(&*daemon, ask, &mut |heard| {
            if matches!(heard, Heard::Tool { output: None, .. }) {
                let cancel = cancel.clone();
                stopped.get_or_insert_with(|| {
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(300));
                        cancel.store(true, Ordering::Relaxed);
                        Instant::now()
                    })
                });
            }
        });
        let took = stopped.expect("the graph was asked").join().unwrap().elapsed();
        assert!(answer.is_err(), "{answer:?}");
        assert!(took < Duration::from_secs(5), "{took:?}");
    }
}
