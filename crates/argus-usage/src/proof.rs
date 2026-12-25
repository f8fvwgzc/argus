//! Does Argus save? What the stored sessions prove, measure and allow to calculate.
//!
//! Four kinds of numbers, never mixed up:
//!
//! * [`argus`], [`batch_reads`] and [`focus_line`] compare two groups of conversations
//!   that a coin put apart (the holdout, the tests of the two lines). Only these can prove
//!   a saving, because they see everything that changes, extra requests included.
//! * [`working_map`] measures how often Codex looks for things again after a
//!   compaction, and whether a map of the files it worked on spares that.
//! * [`calculated`] adds up the tokens Argus removed and added. A calculation: it
//!   cannot see whether Codex worked otherwise because of them.
//! * [`thinking`] counts what Codex used to think, and calculates its part of the cost.
//!
//! The unit of a comparison is the [`Family`]: a conversation with its copies and
//! sub-agents, because the coin is tossed once for all of them. Comparing single
//! sessions proved nothing: the median session is a copy with one request.
//!
//! A family is never left out for something the treatment can change, such as its
//! length: what is left over would no longer be alike in the two groups, and the
//! difference between them no longer the effect.
//!
//! The words of every result are made here too, so that the command, the page and
//! the app say the same and none says more than the numbers do.
//!
//! Pure functions over [`UsageRecord`]s. The `monitor` and `rule_stats` of a record
//! are JSON that other versions of Argus wrote: every field may be missing.
use crate::codex::TokenUsage;
use crate::prices::Weights;
use crate::report::{bootstrap_draws, percentile, HOLDOUT_ARM, PROXY_ARM};
use crate::trim::REREAD_WINDOW;
use argus_core::UsageRecord;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// A family with fewer requests has no cost per request of its own: it pays for a
/// cold start and little else. Only the numbers per request have this minimum. The
/// cost per message counts every family, because a treatment that saves requests
/// pushes families below any minimum, and from its own group only: in simulated
/// data a minimum of 10 hid most of a true saving of 17.5%. The numbers per request
/// keep that weakness, so they are dropped when the two groups differ in how many
/// families are short (see [`Uneven`]).
pub const MIN_FAMILY_REQUESTS: u64 = 10;
/// Families each arm needs, with a family of the other arm in the same stratum,
/// before any difference is given.
pub const MIN_ARM_FAMILIES: usize = 10;
/// Compactions each arm of the map's test needs.
pub const MIN_ARM_WINDOWS: usize = 10;
/// A conversation quiet for this long is over: its last window will not be closed.
const QUIET_SECONDS: i64 = 86_400;
/// The change [`Proof::needed`] is calculated for, in percent.
pub const DETECT_PERCENT: u32 = 10;
/// Fewer families than this give no usable spread, so no number of needed ones.
const MIN_SPREAD_FAMILIES: usize = 10;
const RESAMPLES: usize = 2000;
/// A fixed seed: the same records always give the same interval.
const SEED: u64 = 0x6172_6775_735f_7072;
/// The mode of Codex's background sessions (approval reviews, titles, recaps).
const BACKGROUND_MODE: &str = "proxy-background";
/// What the comparisons and the calculated saving weigh tokens with, on every model.
const WEIGHTS: Weights = Weights::new(0.1, 8.0);
/// The second set of prices, shown as a check: a result that holds only with one set
/// is a result about the prices.
const OTHER_WEIGHTS: Weights = Weights::new(0.05, 5.0);

const COST_PER_MESSAGE: &str = "cost_per_message";
const COST_PER_REQUEST: &str = "cost_per_request";
const REQUESTS_PER_MESSAGE: &str = "requests_per_message";
const OUTPUT_PER_REQUEST: &str = "output_tokens_per_request";
const REASONING_PER_MESSAGE: &str = "reasoning_per_message";
/// The measures of a family, in the order of [`Proof::effects`]. Only the two costs can
/// decide a verdict: thinking is a part of the cost already.
pub const FAMILY_METRICS: [&str; 5] = [
    COST_PER_MESSAGE,
    COST_PER_REQUEST,
    REQUESTS_PER_MESSAGE,
    OUTPUT_PER_REQUEST,
    REASONING_PER_MESSAGE,
];
const FIND_CALLS: &str = "find_calls";
const FIND_TOKENS: &str = "find_tokens";
const NET_TOKENS: &str = "net_tokens";
const REASONING_TOKENS: &str = "reasoning_tokens";

// ---------------------------------------------------------------------------
// What is given back
// ---------------------------------------------------------------------------

/// One arm of a comparison: the families that count, and their sums.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Arm {
    pub families: usize,
    pub requests: u64,
    pub messages: u64,
    /// The geometric mean of each of [`FAMILY_METRICS`] over the arm's families,
    /// whatever their model: the effect, which compares within a model, is not
    /// exactly the difference of two of these. A metric without a value is missing.
    pub typical: BTreeMap<String, f64>,
}

/// The change of one metric with the treatment, in percent, with its 95%
/// interval. Negative = less with the treatment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Effect {
    pub metric: String,
    pub percent: f64,
    pub low: f64,
    pub high: f64,
}

/// Families left out of a comparison, each counted once, under the first reason
/// of these that fits: `old`, `no_count`, `not_random`, `mixed`, then one of the two
/// without a partner. And `short`, which is not left out as a whole.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftOut {
    /// Fewer than [`MIN_FAMILY_REQUESTS`] requests: part of the cost per message,
    /// not of the numbers per request.
    pub short: usize,
    /// Its records are not all in one arm.
    pub mixed: usize,
    /// Some of it was not placed by the coin (or belongs to an `argus ab` run).
    pub not_random: usize,
    /// A record has no request count, or no token was counted at all.
    pub no_count: usize,
    /// Recorded by a version of Argus that stored no `family`. Its sub-agents and
    /// copies would each count as a conversation, though one coin placed them all,
    /// and the interval would be far too narrow.
    pub old: usize,
    /// On a model that the other arm has no family on: there is nothing to compare
    /// it with.
    pub no_partner: usize,
    /// The other arm has families on its model, but none that started under the same
    /// share held out. Only in the comparison that keeps the shares apart.
    pub no_partner_at_share: usize,
}

/// A comparison of two arms that a coin put apart.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Proof {
    /// `off`, `blocked`, `not_enough`, `saves`, `costs`, `saves_per_request`,
    /// `costs_per_request` or `unclear`.
    pub verdict: String,
    /// One sentence, and a few more with the numbers. Show them as they are.
    pub headline: String,
    pub detail: String,
    pub treated: Arm,
    pub control: Arm,
    /// One per metric that has enough families, in the order of [`FAMILY_METRICS`].
    /// Without the two numbers per request when the arms differ in how many of their
    /// families are short: the detail says so, and a table shows no difference.
    pub effects: Vec<Effect>,
    /// The two cost metrics with the other price weights (cached 0.05, output 5),
    /// the cost per request again only when it is in `effects`.
    pub effects_other_weights: Vec<Effect>,
    pub left_out: LeftOut,
    /// Families in all, about, to see a change of `detect_percent` in the cost per
    /// message (80% power at 5%). `None` when the spread is not known yet.
    pub needed: Option<u64>,
    /// The same for the cost per request, which varies less: families of at least
    /// [`MIN_FAMILY_REQUESTS`] requests. `None` too when that number is not used.
    pub needed_per_request: Option<u64>,
    pub detect_percent: u32,
}

/// Means over the compactions seen: what Codex did to find things again.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct PerCompaction {
    /// Reads of files it had read or changed before the compaction.
    pub again_calls: f64,
    pub again_tokens: f64,
    /// Searches and lists of paths.
    pub search_calls: f64,
    pub search_tokens: f64,
}

/// One arm of the map's test; the means are `None` while it has no compaction.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct TrialArm {
    pub windows: usize,
    /// Again plus search, per compaction.
    pub find_calls: Option<f64>,
    pub find_tokens: Option<f64>,
}

/// A difference of means, with the map less without it, with its 95% interval.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Difference {
    pub metric: String,
    pub difference: f64,
    pub low: f64,
    pub high: f64,
}

/// The compactions whose map was sent or not by a coin.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Trial {
    pub with: TrialArm,
    pub without: TrialArm,
    /// `find_calls`, `find_tokens`, `net_tokens` (the tokens to find things plus those
    /// the map adds, which decide the verdict) and `reasoning_tokens`, which older
    /// versions did not count per compaction. Each is missing while an arm has fewer
    /// than [`MIN_ARM_WINDOWS`] compactions with a number for it.
    pub effects: Vec<Difference>,
}

/// What the map after a compaction would spare, or spares.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MapProof {
    /// `off`, `blocked`, `not_enough`, `saves`, `costs` or `unclear`. About finding
    /// things again only, never about cost as a whole.
    pub verdict: String,
    pub headline: String,
    pub detail: String,
    /// Compactions whose window of requests is complete, or whose conversation is over.
    pub compactions: usize,
    /// `None` without a compaction.
    pub per_compaction: Option<PerCompaction>,
    /// Mean size of the maps built, sent or not.
    pub map_tokens: Option<f64>,
    /// Of the reads of known files where a map was built, the share whose file the
    /// map names, 0 to 1.
    pub named_share: Option<f64>,
    /// `None` while no compaction was in the test.
    pub trial: Option<Trial>,
}

/// The saving calculated from the tokens Argus removed and added (see [`calculated`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Calculated {
    /// The days the records cover, when the caller says so ([`all`] does).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_days: Option<i64>,
    /// The cost of the records as they were, in uncached input tokens.
    pub cost: f64,
    pub removed_once: i64,
    pub removed_later: i64,
    pub added_once: i64,
    pub added_later: i64,
    /// What the templates of the prompt enhancer added: parts of `added_once` and
    /// `added_later`, not on top of them.
    pub prompts_once: i64,
    pub prompts_later: i64,
    /// Whether a record of the window counted the templates at all. When false, they
    /// are in no number here. One new record makes it true, so it is no warning: that
    /// is `prompts_note`.
    pub prompts_counted: bool,
    /// The conversations in these numbers, held-out ones too, Codex's background
    /// sessions not; and those of them that do not count every template, because an
    /// older version of Argus recorded them or their beginning.
    pub conversations: usize,
    pub prompts_missing: usize,
    /// What `prompts_missing` means for the numbers, in one sentence; empty without
    /// any. Show it next to them.
    pub prompts_note: String,
    /// What was spared less what was added, in uncached input tokens; negative
    /// when Argus added more than it spared.
    pub net: f64,
    /// `net` over what these records would have cost without Argus (`cost + net`),
    /// 0 to 1. `None` without a cost.
    pub share: Option<f64>,
    /// The same over these records and the held-out ones.
    pub share_of_all: Option<f64>,
}

/// What Codex used to think (see [`thinking`]). The shares are 0 to 1.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Thinking {
    pub window_days: i64,
    /// Reasoning tokens, a part of `output_tokens`.
    pub tokens: i64,
    pub output_tokens: i64,
    /// `None` when nothing was written.
    pub share_of_output: Option<f64>,
    /// Calculated: each token once, at the price of output, over the cost of the same
    /// conversations, with the price ratios of each model.
    pub share_of_cost: Option<f64>,
    /// `None` when no typed message was counted.
    pub per_message: Option<f64>,
    /// A few sentences with the numbers, and whether Argus changes them. Show them as they are.
    pub text: String,
}

/// The whole `proof` object of the daemon's status.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Proofs {
    pub weights: Weights,
    pub window_days: i64,
    pub argus: Proof,
    pub batch_reads: Proof,
    pub focus_line: Proof,
    pub working_map: MapProof,
    pub thinking: Thinking,
    pub calculated: Calculated,
    pub calculated_today: Calculated,
}

/// Everything at once. `records` are those started in the last `window_days` days,
/// `today` those whose last request was today (a conversation that began before
/// counts whole). `share`, `batch_mode`, `focus_mode` and `map_mode` are the settings
/// `holdout_share`, `batch_reads`, `focus_line` and `working_map`; `notes_blocked` means
/// that "Add graph context" is off, so that no line and no map can be sent whatever these
/// say; `enhancer_off` means that the prompt enhancer ("Rewrite each request you type") is
/// off, which the lines need and the map does not; `now` is in unix seconds.
///
/// It reads the JSON of every record and draws a few thousand resamples for each
/// metric: keep the result for a while instead of making it for every status call.
#[allow(clippy::too_many_arguments)]
pub fn all(
    records: &[&UsageRecord],
    today: &[&UsageRecord],
    window_days: i64,
    share: f64,
    batch_mode: &str,
    focus_mode: &str,
    map_mode: &str,
    notes_blocked: bool,
    enhancer_off: bool,
    now: i64,
) -> Proofs {
    let over = |days: i64, records: &[&UsageRecord]| Calculated {
        window_days: Some(days),
        ..calculated(records.iter().copied())
    };
    let line_blocked = Block::of_line(notes_blocked, enhancer_off);
    let argus = argus(records.iter().copied(), share);
    Proofs {
        weights: WEIGHTS,
        window_days,
        thinking: thinking(records.iter().copied(), window_days, &argus),
        argus,
        batch_reads: batch_reads(records.iter().copied(), batch_mode, line_blocked),
        focus_line: focus_line(records.iter().copied(), focus_mode, line_blocked),
        working_map: working_map(records.iter().copied(), map_mode, notes_blocked, now),
        calculated: over(window_days, records),
        calculated_today: over(1, today),
    }
}

// ---------------------------------------------------------------------------
// Reading a record
// ---------------------------------------------------------------------------

/// The fields of the monitor JSON used here. Each is a raw value, so that one of
/// an unknown shape reads as missing instead of losing the others; the rest of the
/// JSON (a long ledger) is skipped, not stored.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Monitor {
    requests: Value,
    randomized: Value,
    ab_arm: Value,
    background: Value,
    family: Value,
    share: Value,
    typed_messages: Value,
    batch_arm: Value,
    focus_arm: Value,
    note_tokens: Value,
    /// What `argus wrap` had shortened before Codex got it.
    wrapped: Value,
    /// Read for being there too: a record without it did not count the templates.
    prompt_tokens: Option<Value>,
    /// Missing when the conversation began with an older version.
    version: Value,
    output_tokens_seen: Value,
    windows: Value,
    ledger: Option<LedgerSize>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct LedgerSize {
    /// One key for each distinct typed message.
    contexts: BTreeMap<String, serde::de::IgnoredAny>,
}

impl Monitor {
    fn of(rec: &UsageRecord) -> Monitor {
        serde_json::from_str(&rec.monitor).unwrap_or_default()
    }

    /// A session of an `argus ab` run: its arm was chosen by the run.
    fn ab_run(&self) -> bool {
        !self.ab_arm.is_null()
    }

    fn background(&self, rec: &UsageRecord) -> bool {
        rec.mode == BACKGROUND_MODE || !self.background.is_null()
    }

    /// What a conversation shares with its copies and sub-agents; `None` in a record
    /// of an older version.
    fn family(&self) -> Option<&str> {
        self.family.as_str().filter(|family| !family.is_empty())
    }

    /// It does not say what all its templates added: recorded by an older version, or
    /// begun with one and gone on since.
    fn misses_prompts(&self) -> bool {
        self.prompt_tokens.is_none() || self.version.is_null()
    }

    /// Tokens the outputs `argus wrap` shortened came without, each output once.
    fn wrapped_once(&self) -> i64 {
        let of = |key: &str| count_of(&self.wrapped[key]);
        of("tokens_before").saturating_sub(of("tokens_after")).max(0)
    }

    fn typed_messages(&self) -> u64 {
        self.typed_messages
            .as_u64()
            .unwrap_or_else(|| self.ledger.as_ref().map_or(0, |l| l.contexts.len() as u64))
    }
}

/// A whole number, 0 when missing or damaged.
fn whole_of(v: &Value) -> i64 {
    v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)).unwrap_or(0)
}

/// A count of tokens or calls: whole, never negative, 0 when missing or damaged.
fn count_of(v: &Value) -> i64 {
    whole_of(v).max(0)
}

/// How one record takes part in a comparison.
enum Place {
    /// Treated (true) or control (false), by the coin.
    Coin(bool),
    /// It says something about the family, but no coin placed it.
    NotRandom,
    /// Never in this comparison. A family of such records only is not one either.
    Outside,
}

/// A conversation with its copies and sub-agents: they share the key of the coin,
/// so they share the arm, and their sums are one observation.
#[derive(Debug, Clone, Default)]
struct Family {
    requests: u64,
    messages: u64,
    tokens: TokenUsage,
    /// Tokens of every tool output Codex read.
    outputs: u64,
    /// Cost by model, to find the one most of the work went to.
    models: BTreeMap<String, f64>,
    /// When its first record started, with that record's id to settle a tie, and
    /// the share held out then: the chance its coin was tossed with (the bits of
    /// the number, `None` when it was not stored).
    first: Option<(i64, String)>,
    share: Option<u64>,
    treated: bool,
    control: bool,
    not_random: bool,
    no_count: bool,
    old: bool,
}

impl Family {
    fn add(&mut self, rec: &UsageRecord, m: &Monitor, place: &Place) {
        match place {
            Place::Coin(true) => self.treated = true,
            Place::Coin(false) => self.control = true,
            Place::NotRandom | Place::Outside => self.not_random = true,
        }
        match m.requests.as_u64() {
            Some(n) => self.requests = self.requests.saturating_add(n),
            None => self.no_count = true,
        }
        let started = (rec.started_at, rec.id.clone());
        if self.first.as_ref().is_none_or(|first| started < *first) {
            self.first = Some(started);
            self.share = m.share.as_f64().map(f64::to_bits);
        }
        self.messages = self.messages.saturating_add(m.typed_messages());
        self.outputs = self.outputs.saturating_add(count_of(&m.output_tokens_seen) as u64);
        let tokens = TokenUsage::of(rec);
        *self.models.entry(rec.model.clone()).or_default() += cost_of(&tokens, WEIGHTS);
        self.tokens += tokens;
    }

    fn cost(&self) -> f64 {
        cost_of(&self.tokens, WEIGHTS)
    }

    /// Too short for the numbers per request.
    fn short(&self) -> bool {
        self.requests < MIN_FAMILY_REQUESTS
    }

    /// The same tokens at the other price weights.
    fn other_cost(&self) -> f64 {
        cost_of(&self.tokens, OTHER_WEIGHTS)
    }

    /// The model most of its cost went to: the stratum it is compared in, together
    /// with the share held out.
    fn model(&self) -> &str {
        self.models
            .iter()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map_or("", |(model, _)| model)
    }

    /// One measure, or `None` when the family has none: no tool output read, no thinking
    /// at all, or too short for a number per request.
    fn metric(&self, name: &str) -> Option<f64> {
        self.measure(name, self.cost())
    }

    /// [`Family::metric`] with `cost` for what the family cost.
    fn measure(&self, name: &str, cost: f64) -> Option<f64> {
        let requests = self.requests as f64;
        let messages = self.messages.max(1) as f64;
        let value = match name {
            COST_PER_MESSAGE => cost / messages,
            REQUESTS_PER_MESSAGE => requests / messages,
            COST_PER_REQUEST if !self.short() => cost / requests,
            OUTPUT_PER_REQUEST if !self.short() => self.outputs as f64 / requests,
            REASONING_PER_MESSAGE => self.tokens.reasoning_tokens as f64 / messages,
            _ => return None,
        };
        (value.is_finite() && value > 0.0).then_some(value)
    }
}

fn cost_of(t: &TokenUsage, weights: Weights) -> f64 {
    weights.cost(t.input_tokens, t.cached_input_tokens, t.output_tokens)
}

/// The families of a comparison, in the order of their ids, so that the order of
/// the records never changes a result; and what was left out of them (`short` and those
/// without a partner are found later, when the strata are known).
fn families<'a>(
    records: impl IntoIterator<Item = &'a UsageRecord>,
    place: impl Fn(&UsageRecord, &Monitor) -> Place,
) -> (Vec<Family>, LeftOut) {
    let mut by_id: BTreeMap<String, Family> = BTreeMap::new();
    // Records outside the comparison, kept until their family is known to be in it.
    let mut outside: Vec<(String, &UsageRecord, Monitor)> = Vec::new();
    for rec in records {
        // Only sessions of the proxy: the others have no monitor worth parsing.
        if rec.mode != PROXY_ARM && rec.mode != HOLDOUT_ARM {
            continue;
        }
        let m = Monitor::of(rec);
        // A background session (an approval review, a title) is Codex's own and
        // gets the same treatment in both arms. It can share the key of the
        // conversation it belongs to, which must not cost that one its place.
        if m.background(rec) {
            continue;
        }
        let old = m.family().is_none();
        let id = m.family().unwrap_or(&rec.id).to_string();
        match place(rec, &m) {
            Place::Outside => outside.push((id, rec, m)),
            placed => {
                let family = by_id.entry(id).or_default();
                family.add(rec, &m, &placed);
                family.old |= old;
            }
        }
    }
    for (id, rec, m) in outside {
        if let Some(family) = by_id.get_mut(&id) {
            family.add(rec, &m, &Place::Outside);
        }
    }
    let mut left_out = LeftOut::default();
    let mut counted = Vec::new();
    for f in by_id.into_values() {
        let slot = if f.old {
            &mut left_out.old
        } else if f.no_count || f.requests == 0 || f.cost() <= 0.0 {
            // No token at all: the usage of its responses was never read, so it has no cost.
            &mut left_out.no_count
        } else if f.not_random {
            &mut left_out.not_random
        } else if f.treated && f.control {
            &mut left_out.mixed
        } else {
            counted.push(f);
            continue;
        };
        *slot += 1;
    }
    (counted, left_out)
}

/// The stratum of each family: its model and, with `by_share`, the share held out
/// when it started. The chance of being held out is the same within a stratum, so
/// that a change of the share, in weeks with other work, is not taken for an effect.
/// A share that was not stored is a stratum of its own.
fn strata_of(families: &[Family], by_share: bool) -> Vec<usize> {
    let key = |f: &Family| (f.model().to_string(), f.share.filter(|_| by_share));
    let mut keys: Vec<_> = families.iter().map(key).collect();
    keys.sort_unstable();
    keys.dedup();
    let place = |f: &Family| keys.binary_search(&key(f)).unwrap_or_default();
    families.iter().map(place).collect()
}

/// How many of each group are too short for the numbers per request, when the two
/// shares differ by more than chance does. The families left for those numbers are
/// then not alike in the two groups, and nothing may rest on them.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Uneven {
    /// Percent of the families of each arm.
    with: f64,
    without: f64,
}

/// [`Uneven`] when a test of two proportions within the strata (Cochran, Mantel and
/// Haenszel) gives more than 2 standard deviations.
fn uneven(families: &[Family], strata: &[usize]) -> Option<Uneven> {
    // [control, treated] of [all, short] in each stratum.
    let mut cells = vec![[[0.0f64; 2]; 2]; strata.iter().max()? + 1];
    for (f, stratum) in families.iter().zip(strata) {
        let cell = &mut cells[*stratum][usize::from(f.treated)];
        cell[0] += 1.0;
        cell[1] += f64::from(u8::from(f.short()));
    }
    let (mut excess, mut variance) = (0.0, 0.0);
    for [control, treated] in &cells {
        let (n, short) = (control[0] + treated[0], control[1] + treated[1]);
        if n > 1.0 {
            excess += treated[1] - treated[0] * short / n;
            variance += treated[0] * control[0] * short * (n - short) / (n * n * (n - 1.0));
        }
    }
    if variance <= 0.0 || excess * excess <= 4.0 * variance {
        return None;
    }
    let percent = |arm: usize| {
        let sum = |of: usize| cells.iter().map(|c| c[arm][of]).sum::<f64>();
        100.0 * sum(1) / sum(0).max(1.0)
    };
    Some(Uneven {
        with: percent(1),
        without: percent(0),
    })
}

// ---------------------------------------------------------------------------
// The estimator
// ---------------------------------------------------------------------------

/// One observation of a comparison.
#[derive(Debug, Clone, Copy)]
struct Point {
    /// Only observations of the same stratum are compared with each other.
    stratum: usize,
    treated: bool,
    value: f64,
}

/// Count and sum of one arm in one stratum.
#[derive(Debug, Clone, Copy, Default)]
struct Cell {
    n: f64,
    sum: f64,
}

/// `[control, treated]` of each stratum.
type Cells = Vec<[Cell; 2]>;

/// The weight of a stratum: 0 when it has one arm only, for it compares nothing.
fn weight([control, treated]: &[Cell; 2]) -> f64 {
    if control.n > 0.0 && treated.n > 0.0 {
        control.n * treated.n / (control.n + treated.n)
    } else {
        0.0
    }
}

/// Treated less control within each stratum, averaged with the weights that give
/// the smallest variance. `None` when no stratum has both arms.
fn difference(cells: &[[Cell; 2]]) -> Option<f64> {
    let (mut sum, mut weights) = (0.0, 0.0);
    for cell in cells {
        let w = weight(cell);
        if w > 0.0 {
            sum += w * (cell[1].sum / cell[1].n - cell[0].sum / cell[0].n);
            weights += w;
        }
    }
    (weights > 0.0).then(|| sum / weights)
}

fn fill<'a>(cells: &mut Cells, points: impl Iterator<Item = &'a Point>) {
    cells.fill([Cell::default(); 2]);
    for p in points {
        let cell = &mut cells[p.stratum][usize::from(p.treated)];
        cell.n += 1.0;
        cell.sum += p.value;
    }
}

/// An estimate with its 95% interval, the one that is shown, and its 99% interval.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Interval {
    estimate: f64,
    low: f64,
    high: f64,
    wide: (f64, f64),
}

/// The [`difference`] of the two arms with its intervals: the percentile
/// bootstrap over the observations (drawn again within each arm, the estimate made
/// anew each time), then widened by [`small_sample`]. `None` while an arm
/// has fewer than `min_arm` observations in strata that have both arms.
fn compare(points: &[Point], min_arm: usize, seed: u64) -> Option<Interval> {
    let strata = points.iter().map(|p| p.stratum + 1).max()?;
    let mut cells: Cells = vec![[Cell::default(); 2]; strata];
    fill(&mut cells, points.iter());
    let points: Vec<Point> = points
        .iter()
        .copied()
        .filter(|p| weight(&cells[p.stratum]) > 0.0)
        .collect();
    let (treated, control): (Vec<Point>, Vec<Point>) = points.iter().copied().partition(|p| p.treated);
    if treated.len() < min_arm || control.len() < min_arm {
        return None;
    }
    let estimate = difference(&cells)?;
    let mut round: Cells = vec![[Cell::default(); 2]; strata];
    let draws = bootstrap_draws(RESAMPLES, seed, |below| {
        round.fill([Cell::default(); 2]);
        for (arm, points) in [(0, &control), (1, &treated)] {
            for _ in 0..points.len() {
                let p = &points[below(points.len())];
                let cell = &mut round[p.stratum][arm];
                cell.n += 1.0;
                cell.sum += p.value;
            }
        }
        difference(&round)
    });
    if draws.is_empty() {
        return None;
    }
    let (spread, freedom) = small_sample(&points, &cells, estimate);
    let around = |tail: f64, z: f64| {
        let k = spread * student_over_normal(freedom, z);
        let (low, high) = (percentile(&draws, tail), percentile(&draws, 100.0 - tail));
        (
            estimate - k * (estimate - low).max(0.0),
            estimate + k * (high - estimate).max(0.0),
        )
    };
    let (low, high) = around(2.5, 1.959_964);
    Some(Interval {
        estimate,
        low,
        high,
        wide: around(0.5, 2.575_829),
    })
}

/// How much larger the standard error is than the percentile bootstrap takes it
/// for, and the degrees of freedom of Student's t (see [`student_over_normal`]).
///
/// The bootstrap takes the spread from the sample itself, where every observation
/// helped to place the mean it is compared with, and reads it as if it were known
/// for sure. With 12 families in the smaller arm its "95%" interval holds the truth
/// in 91 to 93% of simulated data, so it would call a saving that is not there too
/// often. Two known corrections repair that (about 95%): each squared residual is
/// divided by one less its leverage (the HC2 variance), and the normal quantile is
/// replaced by Student's, with the degrees of freedom of both arms (Welch and
/// Satterthwaite). Near 1 from about a hundred families.
fn small_sample(points: &[Point], cells: &[[Cell; 2]], estimate: f64) -> (f64, f64) {
    let total: f64 = cells.iter().map(weight).sum();
    let strata = cells.iter().filter(|c| weight(c) > 0.0).count() as f64;
    let families = points.len() as f64;
    let (mut plain, mut corrected, mut sizes) = (0.0, [0.0; 2], [0.0; 2]);
    for p in points {
        let [control, treated] = cells[p.stratum];
        let n = control.n + treated.n;
        let z = f64::from(u8::from(p.treated)) - treated.n / n;
        let residual = p.value - (control.sum + treated.sum) / n - estimate * z;
        let leverage = 1.0 / n + z * z / total;
        let part = (z * residual).powi(2);
        let arm = usize::from(p.treated);
        sizes[arm] += 1.0;
        plain += part;
        if leverage < 1.0 - 1e-9 {
            corrected[arm] += part / (1.0 - leverage);
        }
    }
    let variance = corrected[0] + corrected[1];
    if plain <= 0.0 || variance <= 0.0 {
        return (1.0, f64::INFINITY);
    }
    // The strata's means and the effect are estimated too: each arm bears its share.
    let left = ((families - strata - 1.0) / families).max(0.0);
    let freedom = variance * variance
        / (0..2)
            .map(|arm| corrected[arm].powi(2) / (sizes[arm] * left))
            .sum::<f64>();
    (
        (variance / plain).sqrt(),
        if freedom.is_finite() { freedom } else { 3.0 },
    )
}

/// A quantile of Student's t over `z`, the same quantile of the normal distribution:
/// Fisher's expansion, within 1% (97.5%) and 3% (99.5%) from 4 degrees of freedom (10
/// families an arm leave at least that many).
fn student_over_normal(freedom: f64, z: f64) -> f64 {
    let v = freedom.max(3.0);
    let z2 = z * z;
    1.0 + (z2 + 1.0) / (4.0 * v)
        + (5.0 * z2 * z2 + 16.0 * z2 + 3.0) / (96.0 * v * v)
        + (3.0 * z2 * z2 * z2 + 19.0 * z2 * z2 + 17.0 * z2 - 15.0) / (384.0 * v * v * v)
}

/// The families as observations of the natural log of a measure. Costs spread over
/// orders of magnitude: on the log one huge conversation cannot decide the result,
/// and a difference is a percentage.
fn log_points(families: &[Family], strata: &[usize], value: impl Fn(&Family) -> Option<f64>) -> Vec<Point> {
    families
        .iter()
        .zip(strata)
        .filter_map(|(f, stratum)| {
            Some(Point {
                stratum: *stratum,
                treated: f.treated,
                value: value(f)?.ln(),
            })
        })
        .collect()
}

fn percent_of(log: f64) -> f64 {
    (log.exp() - 1.0) * 100.0
}

/// The effect on one metric, and the side of 0 its 99% interval lies on.
fn effect(metric: &str, points: &[Point], seed: u64) -> Option<(Effect, i8)> {
    let found = compare(points, MIN_ARM_FAMILIES, seed)?;
    let effect = Effect {
        metric: metric.to_string(),
        percent: percent_of(found.estimate),
        low: percent_of(found.low),
        high: percent_of(found.high),
    };
    Some((effect, side(percent_of(found.wide.0), percent_of(found.wide.1))))
}

/// Families in all to see a change of [`DETECT_PERCENT`] with 80% power at 5%, when
/// `sd` is the spread of the log and `each` what one family adds to the sum of the
/// strata's weights ([`weight`]): `p * (1 - p)` with a part `p` of them in one arm.
fn sample_size(sd: f64, each: f64) -> Option<f64> {
    const POWER: f64 = 1.96 + 0.84;
    let change = (1.0 - f64::from(DETECT_PERCENT) / 100.0).ln();
    let n = POWER * POWER * sd * sd / (change * change * each);
    // A spread that is only the rounding of floating point numbers is none.
    (n.is_finite() && sd > 1e-9).then_some(n)
}

/// [`sample_size`] with the spread within each arm of each stratum, pooled; never
/// fewer than the smaller arm needs to reach [`MIN_ARM_FAMILIES`].
fn needed(points: &[Point]) -> Option<u64> {
    let mut cells: Cells = vec![[Cell::default(); 2]; points.iter().map(|p| p.stratum + 1).max()?];
    fill(&mut cells, points.iter());
    let squares: f64 = points
        .iter()
        .map(|p| {
            let cell = cells[p.stratum][usize::from(p.treated)];
            (p.value - cell.sum / cell.n).powi(2)
        })
        .sum();
    let used = cells.iter().flatten().filter(|c| c.n > 0.0).count();
    let freedom = points.len().checked_sub(used).filter(|f| *f > 0)?;
    if points.len() < MIN_SPREAD_FAMILIES {
        return None;
    }
    let share = points.iter().filter(|p| !p.treated).count() as f64 / points.len() as f64;
    let each = cells.iter().map(weight).sum::<f64>() / points.len() as f64;
    let n = sample_size((squares / freedom as f64).sqrt(), each)?;
    let floor = MIN_ARM_FAMILIES as f64 / share.min(1.0 - share);
    Some(n.max(floor).round() as u64)
}

fn geometric_mean(values: &[f64]) -> Option<f64> {
    (!values.is_empty()).then(|| (values.iter().map(|v| v.ln()).sum::<f64>() / values.len() as f64).exp())
}

fn arm(families: &[Family], treated: bool) -> Arm {
    let of: Vec<&Family> = families.iter().filter(|f| f.treated == treated).collect();
    Arm {
        families: of.len(),
        requests: of.iter().fold(0, |n, f| n.saturating_add(f.requests)),
        messages: of.iter().fold(0, |n, f| n.saturating_add(f.messages.max(1))),
        typical: FAMILY_METRICS
            .iter()
            .filter_map(|m| {
                let values: Vec<f64> = of.iter().filter_map(|f| f.metric(m)).collect();
                Some((m.to_string(), geometric_mean(&values)?))
            })
            .collect(),
    }
}

// ---------------------------------------------------------------------------
// The comparisons of conversations
// ---------------------------------------------------------------------------

/// What a comparison is called in its sentences, and what may decide it.
struct Words<'a> {
    /// `<subject> saves 8.1% per message you type`.
    subject: &'a str,
    with: &'a str,
    without: &'a str,
    /// When there is nothing to compare: the headline and what to do about it.
    off: (&'a str, &'a str),
    /// When there are numbers but no coin is tossed any more.
    stopped: &'a str,
    /// When notes cannot be sent: what that means here.
    blocked: &'a str,
    /// What the comparison cannot see.
    blind: &'a str,
    /// Compare only conversations that started at the same share held out: the coin
    /// of this comparison is tossed with that share.
    by_share: bool,
    /// The cost per request may decide while the cost per message is open. Not where
    /// the treatment is meant to change how many requests there are.
    per_request_decides: bool,
    /// What to know about the cost per request.
    per_request: &'a str,
    /// The treatment is about thinking, so the change in it is told.
    thinking: bool,
}

/// Whether a comparison can still grow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Running,
    Stopped,
    /// Wanted, but notes cannot be sent.
    Blocked(Block),
}

/// The setting, switched off, that keeps a test that is wanted from sending anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Block {
    /// "Add graph context": neither the line nor the map goes out without it.
    Context,
    /// "Rewrite each request you type" (the prompt enhancer): the line needs it, the
    /// map does not.
    Enhancer,
}

impl Block {
    /// What keeps the lines behind the first message ("read several things in one step",
    /// the focus line) from going out, if anything: graph context first, as it also keeps
    /// the map back.
    pub fn of_line(context_off: bool, enhancer_off: bool) -> Option<Block> {
        if context_off {
            Some(Block::Context)
        } else if enhancer_off {
            Some(Block::Enhancer)
        } else {
            None
        }
    }

    /// The headline when nothing was compared.
    fn headline(self) -> &'static str {
        match self {
            Block::Context => "Not sent: \"Add graph context\" is off.",
            Block::Enhancer => "Not sent: \"Rewrite each request you type\" is off.",
        }
    }

    /// Why the numbers so far do not grow.
    fn now(self) -> &'static str {
        match self {
            Block::Context => "Nothing is sent now: \"Add graph context\" is off.",
            Block::Enhancer => "Nothing is sent now: \"Rewrite each request you type\" is off.",
        }
    }
}

/// Argus against the held-out conversations (modes `proxy` and `proxy-holdout`).
/// `records` is a slice or any iterator of references; `share` is the share held out
/// now, which only chooses the words when there is nothing to compare.
///
/// A held-out conversation still gets the prompt enhancer's templates while the
/// enhancer is on (and neither group gets them while it is off), so this cannot see
/// what those cost or spare; [`calculated`] counts their tokens. Nor what `argus wrap`
/// spares: that shortens a command's output before a request is made of it.
pub fn argus<'a>(records: impl IntoIterator<Item = &'a UsageRecord>, share: f64) -> Proof {
    let (families, left_out) = families(records, |rec, m| {
        if m.ab_run() || m.randomized.as_bool() != Some(true) {
            Place::NotRandom
        } else {
            Place::Coin(rec.mode == PROXY_ARM)
        }
    });
    let state = if share > 0.0 { State::Running } else { State::Stopped };
    prove(families, left_out, state, &argus_words())
}

fn argus_words() -> Words<'static> {
    Words {
        subject: "Argus",
        with: "with Argus",
        without: "held out",
        off: (
            "Not measured: no conversation is held out.",
            "With a share held out above 0, a coin leaves that part of the new conversations without Argus's shortened outputs, packs and notes, and the two groups are compared. The templates for your requests are used in both groups, or in neither when \"Rewrite each request you type\" is off. What argus wrap shortens is short in both groups, so what it saves does not show here.",
        ),
        stopped: "No new conversation is held out now, so this does not get clearer.",
        blocked: "",
        blind: "Both groups get the templates for your requests, or neither does, and what argus wrap shortens is short in both: this does not show what the templates cost or what argus wrap saves.",
        by_share: true,
        per_request_decides: true,
        per_request: "",
        thinking: false,
    }
}

/// The "read several things in one step" test ([`line_test`] of `batch_arm`). `mode` is
/// the setting (`off`, `trial`, `on`), which only chooses the words when there is
/// nothing to compare, and `blocked` names the setting that keeps the line from being
/// sent at all, if one does.
///
/// Only the cost per message decides: the line asks for fewer and bigger steps, so a
/// request is expected to cost more when it works.
pub fn batch_reads<'a>(
    records: impl IntoIterator<Item = &'a UsageRecord>,
    mode: &str,
    blocked: Option<Block>,
) -> Proof {
    line_test(records, |m| &m.batch_arm, State::of(mode, blocked), &batch_words(mode))
}

/// The test of the focus line, which asks Codex not to think again about what is settled
/// ([`line_test`] of `focus_arm`). `mode` and `blocked` are as in [`batch_reads`].
///
/// Only the cost per message decides here too: work that ends sooner has fewer requests
/// to spread its cold start over.
pub fn focus_line<'a>(records: impl IntoIterator<Item = &'a UsageRecord>, mode: &str, blocked: Option<Block>) -> Proof {
    line_test(records, |m| &m.focus_arm, State::of(mode, blocked), &focus_words(mode))
}

/// Conversations that got a line behind their first message against those that did not
/// (`arm` of the monitor), among the ones with Argus. A conversation that was never in the
/// test is not counted as left out of it.
fn line_test<'a>(
    records: impl IntoIterator<Item = &'a UsageRecord>,
    arm: impl Fn(&Monitor) -> &Value,
    state: State,
    words: &Words,
) -> Proof {
    let (families, left_out) = families(records, |rec, m| match arm(m).as_bool() {
        Some(_) if m.ab_run() || rec.mode != PROXY_ARM => Place::NotRandom,
        Some(arm) => Place::Coin(arm),
        None => Place::Outside,
    });
    prove(families, left_out, state, words)
}

fn batch_words(mode: &str) -> Words<'static> {
    Words {
        subject: "Reading in one step",
        per_request: "Bigger steps are expected to cost more each.",
        ..line_words(mode)
    }
}

fn focus_words(mode: &str) -> Words<'static> {
    Words {
        subject: "The focus line",
        thinking: true,
        ..line_words(mode)
    }
}

/// What the tests of the two lines say alike.
fn line_words(mode: &str) -> Words<'static> {
    Words {
        subject: "The line",
        with: "with the line",
        without: "without it",
        off: (
            if mode == "on" {
                "Not measured: every new conversation gets the line."
            } else {
                "Off: the test is not running."
            },
            "In the test a coin gives the line to half of the new conversations, and the two halves are compared.",
        ),
        stopped: "The test is not running now, so this does not get clearer.",
        blocked: "The line goes out only when that setting is on.",
        blind: "",
        by_share: false,
        per_request_decides: false,
        per_request: "",
        thinking: false,
    }
}

impl State {
    /// The state of a test whose setting is `mode`; `blocked`: the setting that keeps
    /// it from sending anything, if one does.
    fn of(mode: &str, blocked: Option<Block>) -> State {
        match (mode, blocked) {
            ("trial" | "on", Some(why)) => State::Blocked(why),
            ("trial", None) => State::Running,
            _ => State::Stopped,
        }
    }
}

/// What [`judge`] needs to know beyond the [`Proof`].
struct Seen {
    /// Families of each arm, those without a partner too.
    all: (usize, usize),
    /// The side of 0 the 99% interval of the cost per request lies on.
    sure_request: i8,
    uneven: Option<Uneven>,
    /// The share held out keeps families apart, so the words name it.
    shares: bool,
}

/// The comparison and its words.
fn prove(families: Vec<Family>, mut left_out: LeftOut, state: State, words: &Words) -> Proof {
    let strata = strata_of(&families, words.by_share);
    let mut arms = vec![[false; 2]; strata.iter().max().map_or(0, |last| last + 1)];
    for (f, stratum) in families.iter().zip(&strata) {
        arms[*stratum][usize::from(f.treated)] = true;
    }
    let count = |families: &[Family], treated: bool| families.iter().filter(|f| f.treated == treated).count();
    let all = (count(&families, true), count(&families, false));
    // A family without a partner says nothing about a difference, and it must not
    // look as if it did: it is in no count and no typical value.
    let (paired, alone): (Vec<_>, Vec<_>) = families
        .into_iter()
        .zip(strata)
        .partition(|(_, stratum)| arms[*stratum] == [true; 2]);
    // Whether only the share keeps it from one: then its model has families of the
    // other arm, which can be without a partner themselves.
    let models = |treated: bool| -> BTreeSet<&str> {
        let of = paired.iter().chain(&alone).filter(|(f, _)| f.treated == treated);
        of.map(|(f, _)| f.model()).collect()
    };
    let models = [models(false), models(true)];
    let has_other_arm = |f: &Family| models[usize::from(!f.treated)].contains(f.model());
    left_out.no_partner_at_share = alone.iter().filter(|(f, _)| has_other_arm(f)).count();
    left_out.no_partner = alone.len() - left_out.no_partner_at_share;
    let (families, strata): (Vec<Family>, Vec<usize>) = paired.into_iter().unzip();
    left_out.short = families.iter().filter(|f| f.short()).count();

    let points = |metric: &str| log_points(&families, &strata, |f| f.metric(metric));
    // Nothing may rest on the numbers per request then, a table neither.
    let uneven = uneven(&families, &strata);
    let given = |metric: &str| uneven.is_none() || ![COST_PER_REQUEST, OUTPUT_PER_REQUEST].contains(&metric);
    let mut sure_request = 0;
    let effects: Vec<Effect> = FAMILY_METRICS
        .iter()
        .zip(SEED..)
        .filter(|(m, _)| given(m))
        .filter_map(|(m, seed)| {
            let (effect, sure) = effect(m, &points(m), seed)?;
            if *m == COST_PER_REQUEST {
                sure_request = sure;
            }
            Some(effect)
        })
        .collect();
    let effects_other_weights: Vec<Effect> = [COST_PER_MESSAGE, COST_PER_REQUEST]
        .iter()
        .zip(SEED..)
        .filter(|(m, _)| given(m))
        .filter_map(|(m, seed)| {
            let value = |f: &Family| f.measure(m, f.other_cost());
            Some(effect(m, &log_points(&families, &strata, value), seed)?.0)
        })
        .collect();
    let mut proof = Proof {
        treated: arm(&families, true),
        control: arm(&families, false),
        effects,
        effects_other_weights,
        left_out,
        needed: needed(&points(COST_PER_MESSAGE)),
        needed_per_request: needed(&points(COST_PER_REQUEST)).filter(|_| given(COST_PER_REQUEST)),
        detect_percent: DETECT_PERCENT,
        ..Proof::default()
    };
    let shares = left_out.no_partner_at_share > 0 || families.iter().any(|f| f.share != families[0].share);
    let seen = Seen {
        all,
        sure_request,
        uneven,
        shares: words.by_share && shares,
    };
    let (verdict, headline, detail) = judge(&proof, &seen, state, words);
    proof.verdict = verdict.to_string();
    proof.headline = headline;
    proof.detail = detail;
    proof
}

/// Which side of 0 an interval lies on: -1, 1, or 0 when it includes 0. A distance
/// that is only the rounding of floating point numbers is none.
fn side(low: f64, high: f64) -> i8 {
    const ROUNDING: f64 = 1e-6;
    if high < -ROUNDING {
        -1
    } else if low > ROUNDING {
        1
    } else {
        0
    }
}

fn judge(p: &Proof, seen: &Seen, state: State, w: &Words) -> (&'static str, String, String) {
    let (with, without) = (p.treated.families, p.control.families);
    let found = |metric: &str| p.effects.iter().find(|e| e.metric == metric);
    let left_out = left_out_words(&p.left_out, seen);
    let same = if seen.shares {
        "on the same model and at the same share held out"
    } else {
        "on the same model"
    };
    let more = match state {
        State::Stopped => w.stopped.to_string(),
        State::Blocked(why) => why.now().to_string(),
        State::Running => more_words(p, w),
    };
    let Some(message) = found(COST_PER_MESSAGE) else {
        if let State::Blocked(why) = state {
            let detail = [w.blocked.to_string(), w.off.1.to_string(), left_out];
            return ("blocked", why.headline().to_string(), sentences(detail));
        }
        if state == State::Stopped && (seen.all.0 == 0 || seen.all.1 == 0) {
            return ("off", w.off.0.to_string(), w.off.1.to_string());
        }
        let comparable = with + without;
        let headline = match p.needed.filter(|n| *n > comparable as u64) {
            Some(n) => format!(
                "Not proven yet: {} of about {} conversations.",
                whole(comparable as f64),
                whole(n as f64)
            ),
            None if comparable == 0 => "Not proven yet: no conversation to compare so far.".to_string(),
            None => format!("Not proven yet: {} so far.", conversations(comparable)),
        };
        let (with, without) = if comparable > 0 { (with, without) } else { seen.all };
        let detail = sentences([
            format!(
                "{} {} and {} {}; a comparison needs at least {MIN_ARM_FAMILIES} of each {same}.",
                conversations(with),
                w.with,
                whole(without as f64),
                w.without
            ),
            more,
            left_out,
        ]);
        return ("not_enough", headline, detail);
    };
    let basis = format!(
        "{} {} against {} {}, placed by a coin and compared {same}.",
        conversations(with),
        w.with,
        whole(without as f64),
        w.without
    );
    let requests = found(REQUESTS_PER_MESSAGE).map_or_else(String::new, |e| {
        format!(
            "Requests per message: {} ({}).",
            change(e.percent),
            between(e.low, e.high)
        )
    });
    let request = found(COST_PER_REQUEST);
    let per_request = match (seen.uneven, request) {
        (Some(u), _) => format!(
            "The numbers per request are not used: {:.0}% of the conversations {} and {:.0}% of those {} have fewer than {MIN_FAMILY_REQUESTS} requests, so the longer ones are not the same kind in both groups.",
            u.with, w.with, u.without, w.without
        ),
        (None, Some(e)) => sentences([
            format!("Per request: {} ({}).", change(e.percent), between(e.low, e.high)),
            w.per_request.to_string(),
        ]),
        (None, None) => String::new(),
    };
    let thinking = found(REASONING_PER_MESSAGE)
        .filter(|_| w.thinking)
        .map_or_else(String::new, |e| {
            format!(
                "Thinking per message: {} ({}).",
                change(e.percent),
                between(e.low, e.high)
            )
        });
    // A result that the prices decide is said to be one.
    let holds = |metric: &str, sign: i8| {
        let other = p.effects_other_weights.iter().find(|e| e.metric == metric);
        if other.is_some_and(|e| side(e.low, e.high) != sign) {
            "With other price weights this is not clear.".to_string()
        } else {
            String::new()
        }
    };
    let blind = w.blind.to_string();
    let sign = side(message.low, message.high);
    if sign != 0 {
        let headline = if sign < 0 {
            format!(
                "{} saves {} per message you type ({}).",
                w.subject,
                size(message.percent),
                amounts(message, sign)
            )
        } else {
            format!(
                "{} costs {} more per message you type ({}).",
                w.subject,
                size(message.percent),
                amounts(message, sign)
            )
        };
        let verdict = if sign < 0 { "saves" } else { "costs" };
        let ended = if state == State::Running { String::new() } else { more };
        let detail = [
            basis,
            per_request,
            thinking,
            holds(COST_PER_MESSAGE, sign),
            blind,
            ended,
            left_out,
        ];
        return (verdict, headline, sentences(detail));
    }
    let request = request.filter(|_| w.per_request_decides);
    let points = request.map_or(0, |e| side(e.low, e.high));
    if let Some(e) = request.filter(|_| points != 0 && seen.sure_request == points) {
        let (verdict, headline, open) = if points < 0 {
            (
                "saves_per_request",
                format!(
                    "{} saves {} per request ({}); the number of requests is not settled.",
                    w.subject,
                    size(e.percent),
                    amounts(e, points)
                ),
                "More requests for the same work would use the saving up.",
            )
        } else {
            (
                "costs_per_request",
                format!(
                    "{} costs {} more per request ({}); the number of requests is not settled.",
                    w.subject,
                    size(e.percent),
                    amounts(e, points)
                ),
                "Fewer requests for the same work could make up for it.",
            )
        };
        let detail = [
            basis,
            requests,
            open.to_string(),
            holds(COST_PER_REQUEST, points),
            blind,
            more,
            left_out,
        ];
        return (verdict, headline, sentences(detail));
    }
    let chance = match points {
        0 => String::new(),
        sign => format!(
            "This points to {} per request, but may be chance: a second number from the same conversations has to be surer (99%).",
            if sign < 0 { "less" } else { "more" }
        ),
    };
    (
        "unclear",
        format!(
            "No clear difference yet: per message you type {}.",
            between(message.low, message.high)
        ),
        sentences([basis, per_request, thinking, chance, blind, more, left_out]),
    )
}

/// How many conversations are missing, and to see what. Those that are there are not
/// asked for again, and only the long ones help the cost per request.
fn more_words(p: &Proof, w: &Words) -> String {
    let seen = p.treated.families + p.control.families;
    let missing = |needed: Option<u64>, there: usize| needed?.checked_sub(there as u64).filter(|n| *n > 0);
    let Some(n) = missing(p.needed, seen) else {
        return String::new();
    };
    let per_request = missing(p.needed_per_request, seen - p.left_out.short)
        .filter(|_| w.per_request_decides)
        .map_or_else(String::new, |n| {
            format!(
                ", and about {} more with at least {MIN_FAMILY_REQUESTS} requests for the cost per request",
                whole(n as f64)
            )
        });
    format!(
        "About {} more {} needed to see a {DETECT_PERCENT}% change in the cost per message{per_request}.",
        whole(n as f64),
        if n == 1 { "is" } else { "are" }
    )
}

/// What was left out and why.
fn left_out_words(l: &LeftOut, seen: &Seen) -> String {
    let reasons = [
        (l.old, "recorded by an older version of Argus"),
        (l.not_random, "not placed by the coin"),
        (l.mixed, "partly in each group"),
        (l.no_count, "without a count of requests or tokens"),
        (l.no_partner, "on a model without a conversation in the other group"),
        (
            l.no_partner_at_share,
            "that started at a share held out with no conversation on the same model in the other group",
        ),
    ];
    let parts: Vec<String> = reasons
        .iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, why)| format!("{} {why}", whole(*n as f64)))
        .collect();
    let left_out = if parts.is_empty() {
        String::new()
    } else {
        format!("Left out: {}.", parts.join(", "))
    };
    // When the numbers per request are not used at all, that is said with its reason.
    let short = if l.short == 0 || seen.uneven.is_some() {
        String::new()
    } else {
        format!(
            "{} with fewer than {MIN_FAMILY_REQUESTS} requests count in the cost per message, not in the numbers per request.",
            whole(l.short as f64)
        )
    };
    sentences([left_out, short])
}

// ---------------------------------------------------------------------------
// The map after a compaction
// ---------------------------------------------------------------------------

/// What one window after a compaction counted.
#[derive(Debug, Clone, Copy)]
struct Window {
    /// The coin of the test; `None` when no coin was tossed, or it changed nothing
    /// (a held-out conversation).
    arm: Option<bool>,
    map_tokens: f64,
    /// Tokens the map put into the conversation: its size where it was sent.
    added: f64,
    again_calls: f64,
    again_tokens: f64,
    again_named: f64,
    search_calls: f64,
    search_tokens: f64,
    /// Tokens Codex used to think. `None` in the window of an older version, which did
    /// not count them.
    reasoning: Option<f64>,
}

impl Window {
    fn find_calls(&self) -> f64 {
        self.again_calls + self.search_calls
    }

    fn find_tokens(&self) -> f64 {
        self.again_tokens + self.search_tokens
    }

    fn net_tokens(&self) -> f64 {
        self.find_tokens() + self.added
    }
}

fn mean(windows: &[Window], value: impl Fn(&Window) -> f64) -> Option<f64> {
    (!windows.is_empty()).then(|| windows.iter().map(value).sum::<f64>() / windows.len() as f64)
}

/// What Codex does to find things again after a compaction, over the compactions
/// (`windows` of the monitor) in sessions that are not of an `argus ab` run; and the
/// test of the map, whose coin is tossed per compaction. `mode` is the setting
/// (`off`, `shadow`, `trial`, `on`), which only chooses the words when there is
/// nothing to compare, `notes_blocked` says that no map can be sent at all, and `now`
/// is in unix seconds.
///
/// A window counts when it is closed, or when its conversation has been quiet for a
/// day: work that ends soon after a compaction never closes it, and a map that helps
/// makes that more frequent. Without those windows the good cases would be missing,
/// and from the map's group only. One whose conversation goes on does not count yet,
/// whichever group it is in.
///
/// `saves` means the map spares more tokens of looking for things than it adds,
/// each counted once. It says nothing about the cost as a whole.
pub fn working_map<'a>(
    records: impl IntoIterator<Item = &'a UsageRecord>,
    mode: &str,
    notes_blocked: bool,
    now: i64,
) -> MapProof {
    let mut windows: Vec<Window> = Vec::new();
    let mut open: Vec<Option<bool>> = Vec::new();
    for rec in records {
        if rec.mode != PROXY_ARM && rec.mode != HOLDOUT_ARM {
            continue;
        }
        let m = Monitor::of(rec);
        if m.ab_run() || m.background(rec) {
            continue;
        }
        let quiet = now.saturating_sub(rec.finished_at.max(rec.started_at)) >= QUIET_SECONDS;
        for w in m.windows.as_array().into_iter().flatten() {
            let arm = w["arm"].as_bool().filter(|_| rec.mode == PROXY_ARM);
            if w["closed"].as_bool() != Some(true) && !quiet {
                open.push(arm);
                continue;
            }
            let n = |key: &str| count_of(&w[key]) as f64;
            let sent = arm == Some(true) && w["sent"].as_bool() != Some(false);
            windows.push(Window {
                arm,
                map_tokens: n("map_tokens"),
                added: if sent { n("map_tokens") } else { 0.0 },
                again_calls: n("again_calls"),
                again_tokens: n("again_tokens"),
                again_named: n("again_named"),
                search_calls: n("search_calls"),
                search_tokens: n("search_tokens"),
                reasoning: w["reasoning"].as_f64().map(|tokens| tokens.max(0.0)),
            });
        }
    }
    let built: Vec<Window> = windows.iter().copied().filter(|w| w.map_tokens > 0.0).collect();
    let again: f64 = built.iter().map(|w| w.again_calls).sum();
    let named: f64 = built.iter().map(|w| w.again_named).sum();
    let in_arm = |arm: bool| -> Vec<Window> { windows.iter().copied().filter(|w| w.arm == Some(arm)).collect() };
    let (with, without) = (in_arm(true), in_arm(false));
    let mut out = MapProof {
        compactions: windows.len(),
        per_compaction: mean(&windows, |w| w.again_calls).map(|again_calls| PerCompaction {
            again_calls,
            again_tokens: mean(&windows, |w| w.again_tokens).unwrap_or_default(),
            search_calls: mean(&windows, |w| w.search_calls).unwrap_or_default(),
            search_tokens: mean(&windows, |w| w.search_tokens).unwrap_or_default(),
        }),
        map_tokens: mean(&built, |w| w.map_tokens),
        named_share: (again > 0.0).then(|| (named / again).min(1.0)),
        trial: (!with.is_empty() || !without.is_empty()).then(|| trial(&with, &without)),
        ..MapProof::default()
    };
    let added = mean(&with, |w| w.added).unwrap_or_default();
    let blocked = notes_blocked.then_some(Block::Context);
    let (verdict, headline, detail) = judge_map(&out, added, &open, mode, State::of(mode, blocked));
    out.verdict = verdict.to_string();
    out.headline = headline;
    out.detail = detail;
    out
}

fn trial(with: &[Window], without: &[Window]) -> Trial {
    let side = |windows: &[Window]| TrialArm {
        windows: windows.len(),
        find_calls: mean(windows, Window::find_calls),
        find_tokens: mean(windows, Window::find_tokens),
    };
    let effect = |metric: &str, seed: u64, value: fn(&Window) -> Option<f64>| {
        let points: Vec<Point> = with
            .iter()
            .chain(without)
            .filter_map(|w| {
                Some(Point {
                    stratum: 0,
                    treated: w.arm == Some(true),
                    value: value(w)?,
                })
            })
            .collect();
        compare(&points, MIN_ARM_WINDOWS, seed).map(|found| Difference {
            metric: metric.to_string(),
            difference: found.estimate,
            low: found.low,
            high: found.high,
        })
    };
    Trial {
        with: side(with),
        without: side(without),
        effects: [
            effect(FIND_CALLS, SEED, |w| Some(w.find_calls())),
            effect(FIND_TOKENS, SEED + 1, |w| Some(w.find_tokens())),
            effect(NET_TOKENS, SEED + 1, |w| Some(w.net_tokens())),
            effect(REASONING_TOKENS, SEED + 2, |w| w.reasoning),
        ]
        .into_iter()
        .flatten()
        .collect(),
    }
}

/// `added` is the mean size of the maps that were sent in the test, `open` the arms
/// of the windows that do not count yet.
fn judge_map(
    p: &MapProof,
    added: f64,
    open: &[Option<bool>],
    mode: &str,
    state: State,
) -> (&'static str, String, String) {
    const ABOUT: &str = "This is about finding things again, not about cost as a whole.";
    const COIN: &str = "In the test a coin gives the map to half of the compactions, and the two halves are compared.";
    let seen = p.per_compaction.map_or_else(String::new, |c| {
        format!(
            "Over {}, Codex read known files again with {:.1} calls ({} tokens) and searched with {:.1} calls ({} tokens) in up to {REREAD_WINDOW} requests after each.",
            compactions(p.compactions),
            c.again_calls,
            whole(c.again_tokens),
            c.search_calls,
            whole(c.search_tokens)
        )
    });
    let tokens = p.map_tokens.map_or_else(String::new, |tokens| {
        format!("The map has about {} tokens.", whole(tokens))
    });
    // A map that only was built would have named them.
    let names = p.named_share.map_or_else(String::new, |share| {
        format!(
            "The map {} the file of {:.0}% of the known files that Codex read again.",
            if mode == "on" || state == State::Running {
                "names"
            } else {
                "would name"
            },
            share * 100.0
        )
    });
    let arms = p.trial.as_ref().map_or((0, 0), |t| (t.with.windows, t.without.windows));
    let waiting = waiting_words(open);
    let effect = |metric: &str| {
        let effects = p.trial.as_ref().map_or(&[][..], |t| &t.effects);
        effects.iter().find(|e| e.metric == metric)
    };
    let (Some(find), Some(net)) = (effect(FIND_TOKENS), effect(NET_TOKENS)) else {
        if let State::Blocked(why) = state {
            let goes = "The map goes out only when that setting is on.".to_string();
            let detail = [goes, seen, tokens, names, waiting, COIN.to_string()];
            return ("blocked", why.headline().to_string(), sentences(detail));
        }
        if state == State::Stopped && (arms.0 == 0 || arms.1 == 0) {
            let headline = match (mode, p.per_compaction) {
                ("on", _) => "Not measured: every compaction gets the map.".to_string(),
                ("shadow", Some(c)) => format!(
                    "Only measured, not sent: after a compaction Codex finds things again with about {} tokens.",
                    whole(c.again_tokens + c.search_tokens)
                ),
                ("shadow", None) => "Only measured, not sent: no compaction seen yet.".to_string(),
                _ => "Off: the test is not running.".to_string(),
            };
            let detail = [seen, tokens, names, waiting, COIN.to_string()];
            return ("off", headline, sentences(detail));
        }
        let headline = format!(
            "Not proven yet: {} with the map and {} without it.",
            compactions(arms.0),
            whole(arms.1 as f64)
        );
        let need = format!("At least {MIN_ARM_WINDOWS} of each are needed.");
        // Counted, and yet in neither group: that needs a reason.
        let outside = match p.compactions {
            n if n == 0 || arms != (0, 0) => String::new(),
            1 => "The one compaction counted so far was not in the test: it came before it, was in a held-out conversation, or no map could be built.".to_string(),
            n => format!(
                "None of the {} counted so far was in the test: they came before it, were in held-out conversations, or no map could be built.",
                compactions(n)
            ),
        };
        let detail = [need, outside, seen, tokens, names, waiting, ended(state)];
        return ("not_enough", headline, sentences(detail));
    };
    let basis = format!(
        "{} with the map against {} without it, placed by a coin.",
        compactions(arms.0),
        whole(arms.1 as f64)
    );
    let fewer = |x: f64| format!("{} {}", whole(x.abs()), if x <= 0.0 { "fewer" } else { "more" });
    let sign = side(net.low, net.high);
    let range = |e: &Difference| {
        if side(e.low, e.high) == 0 {
            return format!("between {} and {}", fewer(e.low), fewer(e.high));
        }
        let (a, b) = (e.low.abs(), e.high.abs());
        format!("between {} and {}", whole(a.min(b)), whole(a.max(b)))
    };
    // What the map does, and what is left of it.
    let does = if find.difference <= 0.0 {
        format!(
            "adds {} tokens and spares about {}",
            whole(added),
            whole(-find.difference)
        )
    } else {
        format!(
            "adds {} tokens, and Codex reads about {} more to find things again",
            whole(added),
            whole(find.difference)
        )
    };
    let in_all = format!(
        "{} tokens per compaction in all ({})",
        fewer(net.difference),
        range(net)
    );
    // Told beside the verdict, which stays about finding things. Nothing spreads where
    // Codex did not think at all.
    let thinking = effect(REASONING_TOKENS)
        .filter(|e| e.low < e.high)
        .map_or_else(String::new, |e| {
            format!(
                "Thinking per compaction: {} tokens with the map ({}).",
                fewer(e.difference),
                range(e)
            )
        });
    let (verdict, headline) = match sign {
        -1 => ("saves", format!("The map {does}: {in_all}.")),
        1 => ("costs", format!("The map {does}: {in_all}.")),
        _ => (
            "unclear",
            format!("Not clear yet whether the map pays for itself: it {does}, {in_all}."),
        ),
    };
    let detail = [basis, ABOUT.to_string(), thinking, names, waiting, ended(state)];
    (verdict, headline, sentences(detail))
}

/// Why the numbers of the map's test do not grow.
fn ended(state: State) -> String {
    match state {
        State::Running => String::new(),
        State::Stopped => "The test is not running now, so this does not get clearer.".to_string(),
        State::Blocked(why) => why.now().to_string(),
    }
}

fn waiting_words(open: &[Option<bool>]) -> String {
    if open.is_empty() {
        return String::new();
    }
    let of = |arm: bool| open.iter().filter(|a| **a == Some(arm)).count();
    let arms = match (of(true), of(false)) {
        (0, 0) => String::new(),
        (with, without) => format!(" ({with} with the map, {without} without it)"),
    };
    let one = open.len() == 1;
    format!(
        "{} more {} not count yet, because {} on{arms}.",
        whole(open.len() as f64),
        if one { "does" } else { "do" },
        if one {
            "its conversation goes"
        } else {
            "their conversations go"
        }
    )
}

// ---------------------------------------------------------------------------
// Thinking
// ---------------------------------------------------------------------------

/// What Codex used to think in the conversations that went through Argus (held-out ones
/// too, with their sub-agents and copies), without Codex's background sessions and runs of
/// `argus ab`. `argus` is the comparison with the held-out conversations: it alone can say
/// whether Argus changes this.
///
/// The share of the cost is calculated, and it is the direct one: a later request can carry
/// earlier thinking along, which then counts as input. It weighs each model by its own price
/// ratios ([`Weights::of_model`]), but not that one model costs more than another.
pub fn thinking<'a>(records: impl IntoIterator<Item = &'a UsageRecord>, window_days: i64, argus: &Proof) -> Thinking {
    let mut out = Thinking {
        window_days,
        ..Thinking::default()
    };
    let mut messages = 0u64;
    let (mut cost, mut thought, mut read) = (0.0, 0.0, 0.0);
    for rec in records {
        if rec.mode != PROXY_ARM && rec.mode != HOLDOUT_ARM {
            continue;
        }
        let m = Monitor::of(rec);
        if m.ab_run() || m.background(rec) {
            continue;
        }
        let t = TokenUsage::of(rec);
        let tokens = t.reasoning_tokens.min(t.output_tokens);
        out.tokens = out.tokens.saturating_add(tokens);
        out.output_tokens = out.output_tokens.saturating_add(t.output_tokens);
        messages = messages.saturating_add(m.typed_messages());
        let weights = Weights::of_model(&rec.model);
        cost += cost_of(&t, weights);
        thought += weights.output * tokens as f64;
        read += weights.cost(t.input_tokens, t.cached_input_tokens, 0);
    }
    let share = |part: f64, whole: f64| (whole > 0.0).then(|| part / whole);
    out.share_of_output = share(out.tokens as f64, out.output_tokens as f64);
    out.share_of_cost = share(thought, cost);
    out.per_message = share(out.tokens as f64, messages as f64);
    out.text = thinking_words(&out, share(read, cost), argus);
    out
}

/// `read` is the part of the cost that is input.
fn thinking_words(t: &Thinking, read: Option<f64>, argus: &Proof) -> String {
    let days = format!("In the last {} days", t.window_days);
    if t.tokens == 0 {
        return if t.output_tokens == 0 {
            format!("{days} no conversation of yours went through Argus.")
        } else {
            format!("{days} Codex used no tokens to think in your conversations.")
        };
    }
    let about = |share: Option<f64>| match share.unwrap_or_default() {
        share if share < 0.01 => "less than 1%".to_string(),
        share => format!("about {:.0}%", 100.0 * share),
    };
    let per_message = t.per_message.map_or_else(String::new, |n| {
        format!(", about {} for each message you typed", whole(n))
    });
    let input = if read > t.share_of_cost {
        format!(
            "What it read is {} of the cost, because every request sends the whole conversation again.",
            about(read)
        )
    } else {
        String::new()
    };
    let effect = argus.effects.iter().find(|e| e.metric == REASONING_PER_MESSAGE);
    let changed = match effect.map(|e| (e, side(e.low, e.high))) {
        Some((e, 0)) => format!(
            "Argus makes no clear difference to its thinking so far: per message {}, compared with conversations held out from Argus.",
            between(e.low, e.high)
        ),
        Some((e, sign)) => format!(
            "With Argus it thinks {} {} per message than in conversations held out from Argus ({}).",
            size(e.percent),
            if sign < 0 { "less" } else { "more" },
            amounts(e, sign)
        ),
        None if argus.verdict == "off" => {
            "Whether Argus changes how much it thinks is not measured: no conversation is held out.".to_string()
        }
        None => "Whether Argus changes how much it thinks is not known yet: there are too few conversations with thinking to compare."
            .to_string(),
    };
    sentences([
        format!(
            "{days} Codex used {} tokens to think in your conversations{per_message}.",
            whole(t.tokens as f64)
        ),
        format!(
            "That is {} of what it wrote and {} of the cost (calculated, at the price of output).",
            about(t.share_of_output),
            about(t.share_of_cost)
        ),
        input,
        changed,
    ])
}

// ---------------------------------------------------------------------------
// The calculated saving
// ---------------------------------------------------------------------------

/// What Argus removed and added over `records` (its modes `proxy` and
/// `proxy-background`, without `argus ab` runs), weighed as the provider bills it:
/// a token costs 1 the first time it is sent and 0.1 on every later request, where
/// the cache holds it. Give it the records of the time you want.
///
/// Removed is what the rules took out, and what `argus wrap` had taken out before
/// Codex got the output. That runs in held-out conversations too, so `share_of_all`
/// counts it there.
///
/// Added are the context packs, the notes, and what the prompt enhancer's templates
/// made the typed messages longer by. The later sends of these are counted together,
/// so the part of the templates in them (`prompts_later`) is shared out like the
/// first sends. The templates go out in held-out conversations too and are Argus's
/// doing there as well, so `share_of_all` subtracts them.
///
/// A calculation from counters, not a measurement. It leaves out:
///
/// * the templates of conversations that an older version recorded, or began: it did
///   not count them (`prompts_missing` says how many, `prompts_note` in words);
/// * cold caches: after a break the provider reads everything at the full price
///   again, so what was removed saved more and what was added cost more;
/// * compactions: a shorter history reaches the limit later, or fills up with other
///   things to the same limit, and then the later requests are not shorter at all;
/// * the work itself: whether Codex ran a command again because its output was
///   shortened, or needed fewer calls because of a pack. Only [`argus`] sees that.
pub fn calculated<'a>(records: impl IntoIterator<Item = &'a UsageRecord>) -> Calculated {
    let mut out = Calculated::default();
    let weighed = |once: i64, later: i64| once as f64 + WEIGHTS.cached * later as f64;
    // Cost of the held-out records, and what their templates added to it, less what
    // `argus wrap` took from it.
    let (mut held_out, mut held_out_added) = (0.0, 0.0);
    // The conversations, and whether one misses templates in a record of it.
    let mut conversations: BTreeMap<String, bool> = BTreeMap::new();
    for rec in records {
        let treated = rec.mode == PROXY_ARM || rec.mode == BACKGROUND_MODE;
        if !treated && rec.mode != HOLDOUT_ARM {
            continue;
        }
        let m = Monitor::of(rec);
        if m.ab_run() {
            continue;
        }
        out.prompts_counted |= m.prompt_tokens.is_some();
        // Codex's background requests get no template.
        if !m.background(rec) {
            let id = m.family().unwrap_or(&rec.id).to_string();
            *conversations.entry(id).or_default() |= m.misses_prompts();
        }
        // Below 0 when a template made the messages shorter.
        let prompts = m.prompt_tokens.as_ref().map_or(0, whole_of);
        let context = rec.pack_tokens.max(0).saturating_add(count_of(&m.note_tokens));
        let added = context.saturating_add(prompts);
        // Later sends are worked out per record: one that counted no later send (an
        // older version) must not lower the count of another.
        let later = |sent: i64, once: i64| sent.saturating_sub(once).max(0);
        let added_later = later(rec.added_tokens_sent, added);
        let spent = cost_of(&TokenUsage::of(rec), WEIGHTS);
        let wrapped = m.wrapped_once();
        if !treated {
            held_out += spent;
            // No rule runs there: all that is missing is the wrapper's doing.
            held_out_added += weighed(added, added_later) - weighed(wrapped, later(rec.removed_tokens_sent, wrapped));
            continue;
        }
        out.cost += spent;
        let removed = removed_once(rec).saturating_add(wrapped);
        out.removed_once = out.removed_once.saturating_add(removed);
        out.removed_later = out
            .removed_later
            .saturating_add(later(rec.removed_tokens_sent, removed));
        out.added_once = out.added_once.saturating_add(added);
        out.added_later = out.added_later.saturating_add(added_later);
        out.prompts_once = out.prompts_once.saturating_add(prompts);
        if prompts > 0 {
            let part = prompts as f64 / added as f64;
            out.prompts_later = out
                .prompts_later
                .saturating_add((added_later as f64 * part).round() as i64);
        }
    }
    out.net = weighed(out.removed_once, out.removed_later) - weighed(out.added_once, out.added_later);
    let share = |cost: f64, net: f64| (cost > 0.0 && cost + net > 0.0).then(|| net / (cost + net));
    out.share = share(out.cost, out.net);
    out.share_of_all = share(out.cost + held_out, out.net - held_out_added);
    out.conversations = conversations.len();
    out.prompts_missing = conversations.values().filter(|misses| **misses).count();
    out.prompts_note = prompts_note(&out);
    out
}

/// That conversations do not count all their templates, and which way that moves the
/// numbers: said as long as there is one of them.
fn prompts_note(c: &Calculated) -> String {
    if c.prompts_missing == 0 {
        return String::new();
    }
    let saves = [c.share, c.share_of_all].iter().all(|s| s.is_some_and(|s| s > 0.0));
    format!(
        "{} of {} {} not count all templates for your requests yet, so {}.",
        whole(c.prompts_missing as f64),
        conversations(c.conversations),
        if c.prompts_missing == 1 { "does" } else { "do" },
        if saves {
            "the real saving is smaller"
        } else {
            "Argus added more than these numbers say"
        }
    )
}

/// Tokens the rules took out of the outputs they changed, each output once. The
/// `shadow_` counters are left alone: those outputs were sent whole.
fn removed_once(rec: &UsageRecord) -> i64 {
    let stats: Value = serde_json::from_str(&rec.rule_stats).unwrap_or_default();
    let by_rule = stats["by_rule"].as_object();
    by_rule
        .into_iter()
        .flat_map(|rules| rules.values())
        .fold(0i64, |sum, r| {
            sum.saturating_add(count_of(&r["tokens_before"]).saturating_sub(count_of(&r["tokens_after"])))
        })
        .max(0)
}

// ---------------------------------------------------------------------------
// Words
// ---------------------------------------------------------------------------

/// The sentences that say something, one after the other.
fn sentences<const N: usize>(parts: [String; N]) -> String {
    let said: Vec<String> = parts.into_iter().filter(|s| !s.is_empty()).collect();
    said.join(" ")
}

/// A whole number, with commas between the thousands.
fn whole(n: f64) -> String {
    crate::report::grouped(n.round() as i64)
}

fn conversations(n: usize) -> String {
    format!("{} conversation{}", whole(n as f64), if n == 1 { "" } else { "s" })
}

fn compactions(n: usize) -> String {
    format!("{} compaction{}", whole(n as f64), if n == 1 { "" } else { "s" })
}

/// `8.1%`, without its sign.
fn size(percent: f64) -> String {
    format!("{:.1}%", percent.abs())
}

/// `8.1% less` or `3.0% more`.
fn change(percent: f64) -> String {
    if percent.abs() < 0.05 {
        return "no change".to_string();
    }
    format!("{} {}", size(percent), if percent <= 0.0 { "less" } else { "more" })
}

fn between(low: f64, high: f64) -> String {
    format!("between {} and {}", change(low), change(high))
}

/// The interval of an effect on one side of 0 as amounts, the smaller first.
fn amounts(e: &Effect, sign: i8) -> String {
    let (a, b) = if sign < 0 { (e.high, e.low) } else { (e.low, e.high) };
    format!("between {} and {}", size(a), size(b))
}

#[cfg(test)]
mod tests;
