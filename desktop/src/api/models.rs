//! Wire types of the daemon's page API (`/argus/api/*`, `/lge/api/*` on daemons before v0.1).
//!
//! Field names and meanings follow `.notes/map_api.md` (v0.0.20). Every type is declared with
//! [`wire!`], which makes the whole thing tolerant: a missing key takes its default, `null` in a
//! non-`Option` field takes its default, a float where an integer was expected is rounded, a
//! number sent as a string is parsed, and any other mismatch falls back to the default *for that
//! field only*. An older or newer daemon therefore never breaks parsing of the rest.
//!
//! Counts and token numbers are `i64` (some are negative, e.g. `net_tokens`); fractions are `f64`.
//! Keys that a rename may change (`lge_breaks` and friends become `proxy_*`) are kept as separate
//! optional fields with an accessor that prefers the new key, because a serde alias would reject
//! a daemon that sends both for one release.

use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// Declares one or more wire structs: `Debug, Clone, Default, PartialEq, Serialize, Deserialize`,
/// container-level `#[serde(default)]`, and [`lenient`] on every field.
macro_rules! wire {
    ($(
        $(#[$meta:meta])*
        pub struct $name:ident {
            $( $(#[$fmeta:meta])* pub $field:ident : $ty:ty ),* $(,)?
        }
    )*) => {$(
        $(#[$meta])*
        #[derive(Debug, Clone, Default, PartialEq, ::serde::Serialize, ::serde::Deserialize)]
        #[serde(default)]
        pub struct $name {
            $(
                $(#[$fmeta])*
                #[serde(deserialize_with = "crate::api::models::lenient")]
                pub $field: $ty,
            )*
        }
    )*};
}
pub(crate) use wire;

/// Field deserializer used by [`wire!`]: never fails, see the module docs.
pub(crate) fn lenient<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    let value = Value::deserialize(deserializer)?;
    Ok(coerce(&value))
}

/// Converts `value` to `T`, trying a few repairs before giving up with `T::default()`.
pub(crate) fn coerce<T: DeserializeOwned + Default>(value: &Value) -> T {
    if let Ok(parsed) = T::deserialize(value) {
        return parsed;
    }
    let retry = |candidate: Value| T::deserialize(&candidate).ok();
    let repaired = match value {
        Value::Number(number) => number
            .as_f64()
            .filter(|f| f.is_finite())
            .and_then(|f| retry(Value::from(f.round() as i64)))
            .or_else(|| retry(Value::String(number.to_string()))),
        Value::String(text) => match text.trim().parse::<f64>() {
            Ok(f) if f.is_finite() => retry(Value::from(f)).or_else(|| retry(Value::from(f.round() as i64))),
            _ => None,
        },
        Value::Bool(flag) => retry(Value::from(i64::from(*flag))).or_else(|| retry(Value::String(flag.to_string()))),
        _ => None,
    };
    repaired.unwrap_or_default()
}

/// Parses a whole response leniently: a body that is not even the right JSON shape gives the
/// default value rather than an error. Callers that need to tell "missing" from "empty" should
/// look at the raw [`Value`].
pub fn from_value<T: DeserializeOwned + Default>(value: &Value) -> T {
    coerce(value)
}

wire! {
    /// `GET /health`. v0.0.20 answers `{"ok":true}` only; v0.1 adds `name`, `version`, `api`.
    pub struct Health {
        pub ok: bool,
        pub name: Option<String>,
        pub version: Option<String>,
        /// API prefix such as `/argus/api`. Missing on daemons before v0.1 (use `/lge/api`).
        pub api: Option<String>,
    }

    /// `400 {"error": "…"}` and `403 {"error": "…"}` bodies.
    pub struct ErrorBody {
        pub error: String,
        /// `"trust"`: it works once the user has said that a folder can be trusted.
        pub needs: String,
    }

    /// `GET status`: the whole state the web page polls every 3 s.
    pub struct Status {
        pub version: String,
        pub uptime_seconds: i64,
        /// `"host:port"` as configured, e.g. `127.0.0.1:8787`.
        pub listen: String,
        pub upstream_api: String,
        pub upstream_chatgpt: String,
        /// Allowed folders; empty means any.
        pub workspaces: Vec<String>,
        /// Agent home; null disables import-history, discover and the what-ifs.
        pub codex_home: Option<String>,
        pub settings: Settings,
        pub settings_error: Option<String>,
        /// Where Codex compacts and who set that. Missing from a daemon before v0.5.
        pub compaction: Option<Compaction>,
        pub repos: Vec<Repo>,
        pub graph_calls: Vec<GraphCall>,
        pub graphs: GraphsReport,
        pub stored_records: i64,
        pub modes: Vec<ModeTotals>,
        pub saved: Saved,
        /// Newest first by `finished_at`; at most 50 ordinary + 10 background rows.
        pub sessions: Vec<SessionRow>,
        pub rules: Vec<RuleRow>,
        pub thresholds: Thresholds,
        pub cohorts: Vec<Cohort>,
        pub holdout: Holdout,
        /// What Argus and its tests save. Missing from a daemon that only has `holdout`.
        pub proof: Option<Proofs>,
        pub profile_notes: NoteCounts,
        pub table_notes: NoteCounts,
        pub duplicate_notes: NoteCounts,
        pub prefix: Prefix,
        pub ghost_tools: Vec<GhostTool>,
        pub monitor: Monitor,
        pub annuity: Annuity,
        pub packs: Packs,
        pub unread_scripts: UnreadScripts,
        pub wrapped: Wrapped,
        pub background: Vec<BackgroundRow>,
        pub guardian: Guardian,
        pub long_sessions: LongSessions,
        pub prompts: Prompts,
        /// The team link in two numbers. Missing from a daemon before 0.8.0.
        pub team: Option<super::team::TeamStatus>,
    }

    /// `status.settings`, also the answer of `POST settings`.
    pub struct Settings {
        pub inject_context: bool,
        pub shorten_outputs: bool,
        pub shorten_reads: bool,
        pub context_budget: i64,
        pub pack_conversation_budget: i64,
        pub auto_index: bool,
        /// 0 = never; > 0 = daily cleanup of unused graphs.
        pub prune_graphs_days: i64,
        /// rule id -> `"off" | "shadow" | "on"`.
        pub rules: BTreeMap<String, String>,
        pub holdout_share: f64,
        /// rule id -> reason.
        pub demoted: BTreeMap<String, String>,
        pub rule_since: BTreeMap<String, i64>,
        /// `"off" | "low-only" | "low-and-medium"`.
        pub router_apply: String,
        /// `"on" | "off" | ""`.
        pub ab_arm: String,
        /// The prompt enhancer: each new typed request goes into the template of its kind. Off, it
        /// goes as typed; requests rewritten before keep their text. `None` from a daemon without
        /// the key, which always rewrote: read it with [`Settings::enhancer_on`].
        pub enhance_prompts: Option<bool>,
        /// The map after a compaction: `"off" | "shadow" | "trial" | "on"`. Empty from a daemon
        /// without it.
        pub working_map: String,
        /// Reading several things in one step: `"off" | "trial" | "on"`. Empty from a daemon
        /// without it.
        pub batch_reads: String,
        /// The line against thinking about what is settled already, in the same way.
        pub focus_line: String,
        /// The tokens at which Codex starts a compaction; 0 leaves it to Codex. `None` from a daemon
        /// without it.
        pub compact_limit: Option<i64>,
        /// Notes for right answers, each `"off" | "shadow" | "trial" | "on"` and empty from a daemon
        /// without it: where the time goes, tables and code that exist already.
        pub profile_notes: String,
        pub table_notes: String,
        pub duplicate_notes: String,
    }

    /// `status.compaction`: the limit that counts for Codex.
    pub struct Compaction {
        pub limit: i64,
        /// `"argus" | "config" | "waiting" | "off"`: set here, set in Codex's own config, not asked for
        /// yet, left to Codex.
        pub state: String,
        /// The state in a sentence.
        pub text: String,
    }

    /// `status.profile_notes`, `status.table_notes`, `status.duplicate_notes`: what was counted, in the
    /// daemon's words.
    pub struct NoteCounts {
        pub headline: String,
        pub detail: String,
    }

    /// `status.repos[]`.
    pub struct Repo {
        /// Canonical path; pass it verbatim to `DELETE repos`.
        pub root: String,
        pub name: String,
        /// `"indexing" | "ready" | "failed" | "missing"`.
        pub state: String,
        pub detail: String,
        pub files: i64,
        pub symbols: i64,
        pub services: i64,
        pub memories: i64,
        pub bulky: Vec<Bulky>,
        pub index_seconds: Option<f64>,
        pub graph_dir: String,
    }

    /// A folder that searches would read (`repos[].bulky[]`).
    pub struct Bulky {
        pub path: String,
        pub bytes: i64,
        pub files: i64,
        pub reason: String,
        pub ignore_line: String,
        pub ignore_file: String,
    }

    /// `status.graph_calls[]`: newest MCP graph-tool calls, oldest first.
    pub struct GraphCall {
        pub at: i64,
        pub tool: String,
        pub folder: String,
        pub seconds: f64,
        pub waited: f64,
        pub arguments: String,
        pub outcome: String,
    }

    /// `status.graphs`.
    pub struct GraphsReport {
        pub graphs: Vec<GraphDir>,
        pub total_bytes: i64,
        pub unlisted: i64,
        pub unlisted_bytes: i64,
    }

    /// `status.graphs.graphs[]`.
    pub struct GraphDir {
        pub dir: String,
        pub path: String,
        pub root: Option<String>,
        pub bytes: i64,
        pub listed: bool,
        pub exists: Option<bool>,
    }

    /// `status.modes[]`.
    pub struct ModeTotals {
        /// `"proxy" | "proxy-holdout" | "ab" | "history" | "other" | …`.
        pub mode: String,
        pub sessions: i64,
        pub input_tokens: i64,
        pub cached_input_tokens: i64,
        pub output_tokens: i64,
        pub reasoning_tokens: i64,
    }

    /// `status.saved`: live conversations of this daemon process only.
    pub struct Saved {
        pub outputs_shortened: i64,
        pub tokens_before: i64,
        pub tokens_after: i64,
        pub contexts_added: i64,
        pub context_tokens: i64,
        pub by_rule: Value,
        pub cohorts: Value,
        pub condensed_upstream: i64,
        pub contexts_would_add: i64,
        pub context_tokens_would_add: i64,
        pub contexts_known: i64,
        pub contexts_over_budget: i64,
        pub contexts_too_large: i64,
        pub contexts_retired: i64,
        pub unread_script_outputs: i64,
        pub unread_script_tokens: i64,
        pub contexts_at_limit: i64,
        pub contexts_at_limit_live_would_add: i64,
        pub contexts_no_graph: i64,
        pub output_tokens_seen: i64,
        /// Daemon start time.
        pub since: i64,
    }

    /// `status.sessions[]`. `task` holds user prompt text: never log it.
    pub struct SessionRow {
        /// Conversation key; use in `sessions/<id>/requests`.
        pub id: String,
        pub task: String,
        pub model: String,
        pub repo: Option<String>,
        /// `"proxy" | "proxy-holdout" | "proxy-background"`.
        pub mode: String,
        pub background: Option<String>,
        pub ab_arm: Option<String>,
        pub requests: Option<i64>,
        pub mean_input_tokens: Option<i64>,
        pub packs_added: i64,
        pub packs_known: i64,
        pub packs_over_budget: i64,
        pub packs_too_large: i64,
        pub packs_retired: i64,
        pub packs_no_graph: i64,
        /// Messages the user typed that went out rewritten; 0 from a daemon before v0.5.
        pub prompts_rewritten: i64,
        pub started_at: i64,
        pub finished_at: i64,
        pub input_tokens: i64,
        pub cached_input_tokens: i64,
        pub output_tokens: i64,
        pub reasoning_tokens: i64,
        /// `"low" | "medium" | "top" | ""`.
        pub recommended_level: String,
        /// `"low" | "medium" | ""`.
        pub applied_level: String,
        pub outputs_shortened: i64,
        pub tokens_before: i64,
        pub tokens_after: i64,
        pub contexts_added: i64,
        pub context_tokens: i64,
        pub removed_tokens_sent: i64,
        pub added_tokens_sent: i64,
        pub net_tokens: i64,
        pub net_share: f64,
        pub lge_breaks: i64,
        pub proxy_breaks: Option<i64>,
        pub client_breaks: i64,
        pub first_lge_break_item: Option<i64>,
        pub first_proxy_break_item: Option<i64>,
        pub cold_restarts: i64,
        pub cold_tokens: i64,
        pub raw_retries: i64,
        /// Missing when OpenAI left nothing out, and from a daemon before v0.5.
        pub withheld_reasoning: Option<Withheld>,
    }

    /// `sessions[].withheld_reasoning`: earlier thinking that OpenAI did not give back to the model.
    pub struct Withheld {
        pub items: i64,
        /// OpenAI's word for the reason -> times, such as `prefix_mismatch`.
        pub reasons: BTreeMap<String, i64>,
    }

    /// `status.rules[]`: every rule the daemon has, in rule order.
    pub struct RuleRow {
        pub id: String,
        /// `"lossy" | "lossless" | "measure_only"`.
        pub kind: String,
        pub mode: String,
        pub effective_mode: String,
        pub demoted: Option<String>,
        pub since: Option<i64>,
        pub stats: RuleStats,
        pub rate: Option<f64>,
        pub healthy: bool,
    }

    /// `status.rules[].stats`.
    pub struct RuleStats {
        pub items: i64,
        pub tokens_before: i64,
        pub tokens_after: i64,
        pub shadow_items: i64,
        pub shadow_tokens_before: i64,
        pub shadow_tokens_after: i64,
        pub judged: i64,
        pub recovered: i64,
        pub shadow_judged: i64,
        pub shadow_followed: i64,
    }

    /// `status.thresholds`.
    pub struct Thresholds {
        pub min_judged: i64,
        pub demote_above: f64,
        pub healthy_below: f64,
        pub window_days: i64,
    }

    /// `status.cohorts[]`, e.g. `"rust:16-64K"`.
    pub struct Cohort {
        pub cohort: String,
        pub reads: i64,
        pub would_save_tokens: i64,
        pub patched_within_5: i64,
    }

    /// `status.holdout`.
    pub struct Holdout {
        pub proxy: Arm,
        pub holdout: Arm,
        pub differences: Vec<Difference>,
        pub note: Option<String>,
        pub left_out: i64,
        pub left_out_note: Option<String>,
        pub share: f64,
    }

    /// One arm of the holdout comparison.
    pub struct Arm {
        pub arm: String,
        pub sessions: i64,
        /// metric -> median; empty when the arm has no session.
        pub medians: BTreeMap<String, f64>,
    }

    /// Proxy minus holdout, with a 95% bootstrap interval.
    pub struct Difference {
        pub metric: String,
        pub difference: f64,
        pub low: f64,
        pub high: f64,
    }

    /// `status.proof`: the sessions of the last `window_days` days. The words in it are the
    /// daemon's, and are shown as they are.
    pub struct Proofs {
        pub weights: CostWeights,
        pub window_days: i64,
        /// With Argus against held out.
        pub argus: Proof,
        /// The test of reading several things in one step: with the line against without it.
        pub batch_reads: Proof,
        /// The test of the line against thinking twice, in the same way.
        pub focus_line: Proof,
        pub working_map: MapProof,
        /// How much of the output and of the cost is thinking. Missing from a daemon before v0.5.
        pub thinking: Option<Thinking>,
        pub calculated: Option<Calculated>,
        pub calculated_today: Option<Calculated>,
    }

    /// One comparison of conversations that got something with conversations that did not.
    pub struct Proof {
        /// `"off" | "blocked" | "not_enough" | "saves" | "costs" | "saves_per_request" |
        /// "costs_per_request" | "unclear"`. Blocked: a test that is chosen but cannot run.
        pub verdict: String,
        /// One short sentence.
        pub headline: String,
        /// The numbers in a sentence or two.
        pub detail: String,
        pub treated: ProofArm,
        pub control: ProofArm,
        pub effects: Vec<Effect>,
        /// The two cost metrics with other price weights, as a check.
        pub effects_other_weights: Vec<Effect>,
        pub left_out: LeftOut,
        /// Conversations in all that a change of `detect_percent` needs to be seen: in the cost per
        /// message, and in the cost per request.
        pub needed: Option<i64>,
        pub needed_per_request: Option<i64>,
        pub detect_percent: Option<f64>,
    }

    /// One side of a [`Proof`]. A family is a conversation with its copies and sub-agents.
    pub struct ProofArm {
        pub families: i64,
        pub requests: i64,
        pub messages: i64,
        /// metric -> geometric mean; `null` while it is not known.
        pub typical: BTreeMap<String, Option<f64>>,
    }

    /// The change of a metric in percent, with its 95% interval; negative is less.
    pub struct Effect {
        pub metric: String,
        pub percent: Option<f64>,
        pub low: Option<f64>,
        pub high: Option<f64>,
    }

    /// The conversations a [`Proof`] does not compare, by the reason.
    pub struct LeftOut {
        /// Not used for the numbers per request only: too few requests.
        pub short: i64,
        pub mixed: i64,
        pub not_random: i64,
        pub no_count: i64,
        /// Recorded by a version that did not say which copies and sub-agents belong together.
        pub old: i64,
        /// On a model without a conversation in the other group.
        pub no_partner: i64,
        /// On a model with one, but none that started under the same share held out.
        pub no_partner_at_share: i64,
    }

    /// `status.proof.thinking`: the thinking of the last `window_days` days.
    pub struct Thinking {
        pub window_days: i64,
        pub tokens: i64,
        pub output_tokens: i64,
        /// 0 to 1; `null` while nothing is counted.
        pub share_of_output: Option<f64>,
        /// The same of the cost, with thinking counted at the price of output only.
        pub share_of_cost: Option<f64>,
        /// Tokens for one typed message.
        pub per_message: Option<f64>,
        /// The numbers in a sentence.
        pub text: String,
    }

    /// `status.proof.working_map`: what Codex looks up again after a compaction.
    pub struct MapProof {
        pub verdict: String,
        pub headline: String,
        pub detail: String,
        pub compactions: i64,
        /// Missing before the first compaction.
        pub per_compaction: Option<PerCompaction>,
        /// Mean size of a map, where one was built.
        pub map_tokens: Option<f64>,
        /// The part of the files read again that the maps name.
        pub named_share: Option<f64>,
        pub trial: Option<MapTrial>,
    }

    /// Means per compaction.
    pub struct PerCompaction {
        pub again_calls: Option<f64>,
        pub again_tokens: Option<f64>,
        pub search_calls: Option<f64>,
        pub search_tokens: Option<f64>,
    }

    /// Compactions with the map against compactions without it.
    pub struct MapTrial {
        pub with: MapArm,
        pub without: MapArm,
        /// `find_calls`, `find_tokens`, `net_tokens` (the tokens with the map's own counted) and,
        /// where the daemon counted it, `reasoning_tokens`.
        pub effects: Vec<MapEffect>,
    }

    /// One side of a [`MapTrial`]: means per compaction.
    pub struct MapArm {
        pub windows: i64,
        pub find_calls: Option<f64>,
        pub find_tokens: Option<f64>,
    }

    /// A difference of means, with its 95% interval.
    pub struct MapEffect {
        pub metric: String,
        pub difference: Option<f64>,
        pub low: Option<f64>,
        pub high: Option<f64>,
    }

    /// `status.proof.calculated`: what the tokens removed and added come to in cost. Counted from
    /// what was sent, not measured against anything.
    pub struct Calculated {
        pub window_days: i64,
        pub cost: f64,
        pub removed_once: i64,
        pub removed_later: i64,
        pub added_once: i64,
        pub added_later: i64,
        /// The part of the two above that the templates for typed requests added; below 0 when they
        /// made them shorter.
        pub prompts_once: i64,
        pub prompts_later: i64,
        /// False when no record counts them: then they are missing from what was added.
        pub prompts_counted: bool,
        /// The conversations in these numbers, and those that do not count all their templates.
        pub conversations: i64,
        pub prompts_missing: i64,
        /// What that means for the numbers, in a sentence; empty when none of them is missing any.
        pub prompts_note: Option<String>,
        pub net: f64,
        /// The part of the cost of the conversations Argus worked on, 0 to 1. Negative when more
        /// was added than removed.
        pub share: Option<f64>,
        /// The same of all conversations, the held-out ones too.
        pub share_of_all: Option<f64>,
    }

    /// `status.prefix`.
    pub struct Prefix {
        pub lge_breaks: i64,
        pub proxy_breaks: Option<i64>,
        pub client_breaks: i64,
        pub conversations: Vec<PrefixConversation>,
        pub fixed: FixedPrefix,
    }

    /// `status.prefix.conversations[]`. `task` is prompt text.
    pub struct PrefixConversation {
        pub id: String,
        pub task: String,
        pub lge_breaks: i64,
        pub proxy_breaks: Option<i64>,
        pub client_breaks: i64,
        pub first_lge_break_item: Option<i64>,
        pub first_proxy_break_item: Option<i64>,
        pub cold_restarts: i64,
        /// The breaks by cause. Missing from a daemon before v0.0.21.
        pub causes: BTreeMap<String, CauseCount>,
    }

    /// The cache breaks of one cause.
    pub struct CauseCount {
        pub breaks: i64,
        pub uncached_tokens: i64,
    }

    /// `status.prefix.fixed`.
    pub struct FixedPrefix {
        pub instructions_tokens: i64,
        pub tool_tokens: i64,
        pub groups: Vec<ToolGroup>,
    }

    /// `status.prefix.fixed.groups[]`.
    pub struct ToolGroup {
        pub group: String,
        pub mcp: bool,
        pub tools: i64,
        pub tokens: i64,
        pub requests_seen: i64,
        pub config: String,
    }

    /// `status.ghost_tools[]`: tools seen in definitions but never called.
    pub struct GhostTool {
        pub name: String,
        pub group: String,
        pub mcp: bool,
        pub tokens: i64,
        pub requests_seen: i64,
        pub config: String,
    }

    /// `status.monitor`.
    pub struct Monitor {
        pub raw_retries: i64,
        pub cold_restarts: i64,
        pub cold_tokens: i64,
        pub lge_breaks: i64,
        pub proxy_breaks: Option<i64>,
        pub client_breaks: i64,
        /// Most frequent first. Missing from a daemon before v0.0.21.
        pub causes: Vec<BreakCause>,
        pub copies: Copies,
    }

    /// `status.monitor.causes[]`.
    pub struct BreakCause {
        pub cause: String,
        pub breaks: i64,
        pub uncached_tokens: i64,
    }

    /// `status.monitor.copies`: the first requests of sessions that started with a history.
    pub struct Copies {
        pub from_parent: CopyTotals,
        pub no_parent: CopyTotals,
    }

    /// One row of `status.monitor.copies`.
    pub struct CopyTotals {
        pub sessions: i64,
        pub input_tokens: i64,
        pub cached_input_tokens: i64,
    }

    /// `status.annuity`.
    pub struct Annuity {
        pub removed_tokens_sent: i64,
        pub added_tokens_sent: i64,
        pub net_tokens: i64,
    }

    /// `status.packs`.
    pub struct Packs {
        pub no_graph: i64,
        pub added: i64,
        pub known: i64,
        pub over_budget: i64,
        pub retired: i64,
        pub too_large: i64,
        pub tokens_sent: i64,
        pub tokens_sent_uncounted: i64,
        pub tokens_sent_background: i64,
        pub since: Option<i64>,
        pub holdout_would_add: i64,
        pub at_limit: i64,
        pub at_limit_live_would_add: i64,
    }

    /// `status.unread_scripts`.
    pub struct UnreadScripts {
        pub outputs: i64,
        pub tokens: i64,
        pub tool_output_tokens: i64,
        pub share: Option<f64>,
    }

    /// `status.wrapped`: what `argus wrap` had shortened before Codex read it, each output once.
    pub struct Wrapped {
        pub commands: i64,
        /// Tokens Codex would have read, and those it did.
        pub tokens_before: i64,
        pub tokens_after: i64,
        /// Times Codex opened a file with a whole output.
        pub opened: i64,
    }

    /// `status.background[]`, one row per label.
    pub struct BackgroundRow {
        pub label: String,
        pub sessions: Option<i64>,
        pub requests: i64,
        pub input_tokens: i64,
        pub request_input_tokens: i64,
        pub input_counted_requests: i64,
        pub cached_tokens: Option<i64>,
        pub uncached_tokens: Option<i64>,
        pub cached_basis_tokens: i64,
        pub removed_tokens: i64,
    }

    /// `status.guardian`.
    pub struct Guardian {
        pub threads: i64,
        pub requests: i64,
        pub parents: i64,
        pub threads_without_parent: i64,
        pub requests_per_parent: Option<f64>,
        pub single_request_threads: i64,
        pub single_request_input_tokens: i64,
        pub thread_input_tokens: i64,
        pub with_previous: i64,
        pub long_prefix: i64,
        pub lcp_tokens: i64,
        pub input_tokens: i64,
        pub cached_tokens: i64,
        pub shareable_uncached: i64,
        pub shareable_uncached_weighted: i64,
        /// `overlapped`, `gap_over_300s`, `key_same`, `lge_changed_bytes`, `same_thread`, … -> split.
        pub splits: BTreeMap<String, GuardianSplit>,
    }

    /// One bucket of `status.guardian.splits`.
    pub struct GuardianSplit {
        pub requests: i64,
        pub shareable_uncached: i64,
    }

    /// `status.long_sessions`.
    pub struct LongSessions {
        pub min_requests: i64,
        pub min_mean_input_tokens: i64,
        pub sessions: Vec<LongSession>,
        pub note: Option<String>,
    }

    /// `status.long_sessions.sessions[]`. `task` is prompt text.
    pub struct LongSession {
        pub id: String,
        pub task: String,
        pub requests: i64,
        pub mean_input_tokens: i64,
        pub started_at: i64,
        pub finished_at: i64,
    }

    /// `status.prompts`.
    pub struct Prompts {
        pub dir: String,
        pub recent: Vec<PromptRewrite>,
    }

    /// `status.prompts.recent[]`, newest first. `original` and `sent` are prompt text.
    pub struct PromptRewrite {
        pub at: i64,
        pub conversation: String,
        pub kind: String,
        pub original: String,
        pub sent: String,
    }

    /// `GET sessions/<id>/requests`.
    pub struct SessionRequests {
        pub thread: String,
        pub known: bool,
        pub requests: Vec<RequestTrace>,
    }

    /// One model request of a conversation (in memory on the daemon).
    pub struct RequestTrace {
        pub request: i64,
        pub status: i64,
        pub retried: bool,
        pub usage_found: bool,
        pub input_tokens: i64,
        pub cached_input_tokens: i64,
        pub output_tokens: i64,
        pub reasoning_tokens: i64,
        pub lge_added_tokens: i64,
        pub lge_removed_tokens: i64,
        pub proxy_added_tokens: Option<i64>,
        pub proxy_removed_tokens: Option<i64>,
        pub largest_outputs: Vec<LargestOutput>,
    }

    /// `requests[].largest_outputs[]`.
    pub struct LargestOutput {
        pub command: String,
        pub tokens: i64,
        pub shortened: bool,
    }

    /// `GET compact-whatif`.
    pub struct CompactWhatIf {
        pub generated_at: i64,
        pub days: i64,
        pub sessions: Vec<WhatIfAnalysis>,
        pub total: Option<WhatIfTotal>,
        pub rollouts_read: i64,
        pub explain: Vec<WhatIfExplain>,
        pub caveats: Vec<String>,
    }

    /// `{cached: 0.1, uncached: 1.0, output: 8.0}`.
    pub struct CostWeights {
        pub cached: f64,
        pub uncached: f64,
        pub output: f64,
    }

    /// `compact-whatif.sessions[]`.
    pub struct WhatIfAnalysis {
        pub session_id: String,
        pub model: String,
        pub work_requests: i64,
        pub limit: i64,
        /// `"config" | "observed" | "default"`.
        pub limit_source: String,
        pub window: i64,
        pub observed_compactions: i64,
        pub measured: Run,
        pub model_run: Run,
        pub error_pct: ErrorPct,
        pub params: WhatIfParams,
        pub candidates: Vec<Candidate>,
        pub body_after_prefix_note: bool,
        /// `"low" | "ok"`.
        pub confidence: String,
    }

    /// A measured or modelled run of a session.
    pub struct Run {
        pub compactions: i64,
        pub requests: i64,
        pub input: i64,
        pub cached: i64,
        pub output: i64,
        pub compaction_input: i64,
        pub compaction_output: i64,
        pub cost: f64,
        pub mean_input: i64,
        pub max_input: i64,
    }

    /// Model error against the measured totals, in percent.
    pub struct ErrorPct {
        pub input: f64,
        pub cached: f64,
        pub output: f64,
        pub cost: f64,
        pub compactions: f64,
    }

    /// Parameters of the compaction model.
    pub struct WhatIfParams {
        pub growth_median: f64,
        pub tail_median: f64,
        pub static_cached: f64,
        pub summary_tokens: i64,
        pub summary_source: String,
        pub post_size: i64,
        pub post_source: String,
    }

    /// One candidate compaction limit; `limit: null` means "never compact".
    pub struct Candidate {
        pub limit: Option<i64>,
        pub applied: Option<i64>,
        pub capped: bool,
        pub run: Run,
        pub delta_pct: Option<f64>,
        pub thrash: bool,
        /// `"thrash" | "capped" | "prior" | "session limit"`.
        pub flags: Vec<String>,
    }

    /// `compact-whatif.total`.
    pub struct WhatIfTotal {
        pub measured: Run,
        pub model_run: Run,
        pub candidates: Vec<Candidate>,
    }

    /// `compact-whatif.explain[]`.
    pub struct WhatIfExplain {
        pub session_id: String,
        pub requests: i64,
        pub compacted_lines: i64,
        pub context_compacted_events: i64,
        pub recompute_events: i64,
        pub usage_records: i64,
        pub compaction_requests: i64,
    }

    /// `GET trim-whatif` (not used by the web page).
    pub struct TrimWhatIf {
        pub generated_at: i64,
        pub days: i64,
        pub stub_tokens: i64,
        pub rollouts_read: i64,
        pub policies: Vec<TrimPolicy>,
        pub totals: Vec<TrimOutcome>,
        pub best: Option<i64>,
        pub rereads: Rereads,
        pub sessions: Vec<TrimSession>,
        pub caveats: Vec<String>,
    }

    /// One trim policy.
    pub struct TrimPolicy {
        pub threshold: i64,
        pub age_turns: i64,
        pub min_output: i64,
        pub min_gain: i64,
    }

    /// The outcome of one policy.
    pub struct TrimOutcome {
        pub policy: TrimPolicy,
        pub actual_cost: f64,
        pub trimmed_cost: f64,
        pub net: f64,
        pub net_pct: f64,
        pub saving: f64,
        pub checkpoint_cost: f64,
        pub recovery_cost: f64,
        pub checkpoints: i64,
        pub outputs_trimmed: i64,
        pub tokens_trimmed: i64,
        pub recoveries: i64,
        pub recovery_share: f64,
    }

    /// Re-reads after compactions.
    pub struct Rereads {
        pub compactions: i64,
        pub outputs: i64,
        pub tokens: i64,
        pub cost: f64,
    }

    /// `trim-whatif.sessions[]`.
    pub struct TrimSession {
        pub session_id: String,
        pub model: String,
        pub requests: i64,
        pub tool_outputs: i64,
        pub tool_output_tokens: i64,
        pub actual_cost: f64,
        pub rereads: Rereads,
        pub outcomes: Vec<TrimOutcome>,
    }

    /// `GET browse?path=`: problems come back in `error` with status 200.
    pub struct Browse {
        pub path: String,
        pub parent: Option<String>,
        pub folders: Vec<BrowseFolder>,
        pub note: Option<String>,
        pub error: Option<String>,
    }

    /// `browse.folders[]`.
    pub struct BrowseFolder {
        pub name: String,
        pub path: String,
        pub git: bool,
    }

    /// `POST repos` answer.
    pub struct AddedRepo {
        pub root: String,
    }

    /// `DELETE repos` answer.
    pub struct RemovedRepo {
        pub removed: bool,
    }

    /// `POST graphs/prune` answer.
    pub struct PrunedGraphs {
        pub deleted: Vec<String>,
        pub bytes: i64,
        pub days: i64,
    }

    /// `DELETE graphs` answer.
    pub struct DeletedGraph {
        pub deleted: String,
        pub bytes: i64,
    }

    /// `POST import-history` answer.
    pub struct ImportedHistory {
        pub imported: i64,
        pub skipped: i64,
        pub unreadable: i64,
        pub background: i64,
    }

    /// `POST discover` answer.
    pub struct Discover {
        pub days: i64,
        pub files: i64,
        pub unreadable: i64,
        pub outputs: i64,
        pub output_tokens: i64,
        pub by_rule: BTreeMap<String, i64>,
        pub unrecognised_tokens: i64,
        pub families: Vec<CommandFamily>,
        pub scripts: DiscoverScripts,
        pub requests: DiscoverRequests,
        pub corrected: Vec<CorrectedCommand>,
        pub corrections_from: Option<String>,
    }

    /// `discover.families[]`.
    pub struct CommandFamily {
        pub family: String,
        pub outputs: i64,
        pub output_tokens: i64,
        pub by_rule: BTreeMap<String, i64>,
        pub unrecognised_tokens: i64,
    }

    /// `discover.scripts`.
    pub struct DiscoverScripts {
        pub scripts: i64,
        pub single_exec: i64,
        pub several_exec: i64,
        pub unread: i64,
    }

    /// `discover.requests`.
    pub struct DiscoverRequests {
        pub sessions: i64,
        pub total: i64,
        pub median: f64,
        pub max: i64,
    }

    /// `discover.corrected[]`.
    pub struct CorrectedCommand {
        pub wrong: String,
        pub right: String,
        pub class: String,
        pub count: i64,
    }
}

/// Body of `POST settings`: only the keys that are `Some` are sent, and only those change.
/// Send one group at a time, like the web page (see `.notes/map_web-ui.md` §0).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SettingsPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inject_context: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enhance_prompts: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shorten_outputs: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shorten_reads: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_budget: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pack_conversation_budget: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_index: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prune_graphs_days: Option<i64>,
    /// rule id -> `"off" | "shadow" | "on"`, partial.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rules: Option<BTreeMap<String, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub holdout_share: Option<f64>,
    /// `"off" | "low-only" | "low-and-medium"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub router_apply: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ab_arm: Option<String>,
    /// A rule id: removes its demotion.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clear_demotion: Option<String>,
    /// `"off" | "shadow" | "trial" | "on"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub working_map: Option<String>,
    /// `"off" | "trial" | "on"`, as the next one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch_reads: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focus_line: Option<String>,
    /// 0, or 100,000 to 2,000,000 tokens.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compact_limit: Option<i64>,
    /// `"off" | "shadow" | "trial" | "on"`, as the two below.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_notes: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table_notes: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duplicate_notes: Option<String>,
}

impl Settings {
    /// The prompt enhancer's switch, on unless the daemon says it is off (like the web page's
    /// `enhance_prompts !== false`).
    pub fn enhancer_on(&self) -> bool {
        self.enhance_prompts != Some(false)
    }
}

impl Status {
    /// `modes.find(m => m.mode === 'proxy')`, or zeros.
    pub fn proxy_mode(&self) -> ModeTotals {
        self.modes
            .iter()
            .find(|m| m.mode == "proxy")
            .cloned()
            .unwrap_or_default()
    }

    /// The port of `listen` (`"127.0.0.1:8787"` -> `"8787"`), if any.
    pub fn port(&self) -> Option<&str> {
        self.listen
            .rsplit_once(':')
            .map(|(_, port)| port)
            .filter(|p| !p.is_empty())
    }

    /// Ordinary (non-background) session rows.
    pub fn foreground_sessions(&self) -> impl Iterator<Item = &SessionRow> {
        self.sessions
            .iter()
            .filter(|s| s.background.is_none() && s.mode != "proxy-background")
    }
}

impl SessionRow {
    /// Breaks caused by the proxy (`proxy_breaks` on renamed daemons, else `lge_breaks`).
    pub fn proxy_breaks(&self) -> i64 {
        self.proxy_breaks.unwrap_or(self.lge_breaks)
    }

    /// First item the proxy changed, if any.
    pub fn first_proxy_break_item(&self) -> Option<i64> {
        self.first_proxy_break_item.or(self.first_lge_break_item)
    }
}

impl PrefixConversation {
    /// Breaks caused by the proxy.
    pub fn proxy_breaks(&self) -> i64 {
        self.proxy_breaks.unwrap_or(self.lge_breaks)
    }

    /// First item the proxy changed, if any.
    pub fn first_proxy_break_item(&self) -> Option<i64> {
        self.first_proxy_break_item.or(self.first_lge_break_item)
    }
}

impl Prefix {
    /// Breaks caused by the proxy.
    pub fn proxy_breaks(&self) -> i64 {
        self.proxy_breaks.unwrap_or(self.lge_breaks)
    }
}

impl Monitor {
    /// Breaks caused by the proxy.
    pub fn proxy_breaks(&self) -> i64 {
        self.proxy_breaks.unwrap_or(self.lge_breaks)
    }
}

impl RequestTrace {
    /// Tokens the proxy added to this request.
    pub fn proxy_added_tokens(&self) -> i64 {
        self.proxy_added_tokens.unwrap_or(self.lge_added_tokens)
    }

    /// Tokens the proxy removed from this request.
    pub fn proxy_removed_tokens(&self) -> i64 {
        self.proxy_removed_tokens.unwrap_or(self.lge_removed_tokens)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn missing_and_null_fields_take_defaults() {
        let status: Status = from_value(&json!({"version": "0.0.20", "settings": null, "sessions": [{"id": "a"}]}));
        assert_eq!(status.version, "0.0.20");
        assert_eq!(status.settings, Settings::default());
        assert_eq!(status.sessions.len(), 1);
        assert_eq!(status.sessions[0].requests, None);
        assert_eq!(status.sessions[0].input_tokens, 0);
    }

    #[test]
    fn wrong_types_are_repaired_or_defaulted_per_field() {
        let row: SessionRow = from_value(&json!({
            "id": "x", "input_tokens": 12.6, "output_tokens": "40", "requests": 3.0,
            "net_share": "0.25", "task": 7, "model": null, "cold_restarts": {"no": 1}
        }));
        assert_eq!(row.input_tokens, 13);
        assert_eq!(row.output_tokens, 40);
        assert_eq!(row.requests, Some(3));
        assert_eq!(row.net_share, 0.25);
        assert_eq!(row.task, "7");
        assert_eq!(row.model, "");
        assert_eq!(row.cold_restarts, 0);
        assert_eq!(row.id, "x");
    }

    #[test]
    fn renamed_keys_prefer_the_new_name_and_accept_both() {
        let old: SessionRow = from_value(&json!({"lge_breaks": 2, "first_lge_break_item": 5}));
        assert_eq!(old.proxy_breaks(), 2);
        assert_eq!(old.first_proxy_break_item(), Some(5));
        let both: SessionRow = from_value(&json!({"lge_breaks": 2, "proxy_breaks": 3}));
        assert_eq!(both.proxy_breaks(), 3);
    }

    #[test]
    fn parses_the_documented_status_example() {
        let example = json!({
            "version": "0.0.20", "uptime_seconds": 15996, "listen": "127.0.0.1:8787",
            "modes": [{"mode": "proxy", "sessions": 20, "input_tokens": 2168692}],
            "holdout": {"proxy": {"arm": "proxy", "sessions": 0, "medians": {}}, "note": "not enough sessions"},
            "guardian": {"requests_per_parent": null, "splits": {"key_same": {"requests": 1, "shareable_uncached": 9}}},
            "long_sessions": {"min_requests": 50, "sessions": [], "note": null}
        });
        let status: Status = from_value(&example);
        assert_eq!(status.port(), Some("8787"));
        assert_eq!(status.proxy_mode().sessions, 20);
        assert_eq!(status.holdout.note.as_deref(), Some("not enough sessions"));
        assert_eq!(status.guardian.splits["key_same"].shareable_uncached, 9);
    }

    #[test]
    fn a_proof_is_optional_in_every_part() {
        assert_eq!(from_value::<Status>(&json!({"proof": null})).proof, None);
        let status: Status = from_value(&json!({"proof": {
            "argus": {"verdict": "not_enough", "treated": {"typical": {"cost_per_message": 12, "cost_per_request": null}},
                      "effects": [{"metric": "cost_per_request"}], "needed": null},
            "working_map": {"trial": null, "per_compaction": null},
            "batch_reads": {"needed_per_request": 80, "left_out": {"old": 5, "no_partner": 2}},
            "calculated": {"share": null, "net": -3, "prompts_once": -4}
        }}));
        let proof = status.proof.unwrap();
        assert_eq!(proof.argus.verdict, "not_enough");
        // One unknown value does not take the known ones with it.
        assert_eq!(proof.argus.treated.typical["cost_per_message"], Some(12.0));
        assert_eq!(proof.argus.treated.typical["cost_per_request"], None);
        assert_eq!(proof.argus.effects[0].percent, None);
        assert_eq!((proof.argus.needed, proof.argus.needed_per_request), (None, None));
        let left_out = LeftOut {
            old: 5,
            no_partner: 2,
            ..Default::default()
        };
        assert_eq!(
            (proof.batch_reads.needed_per_request, proof.batch_reads.left_out),
            (Some(80), left_out)
        );
        assert_eq!(proof.working_map, MapProof::default());
        let calculated = proof.calculated.unwrap();
        assert_eq!((calculated.net, calculated.share), (-3.0, None));
        // The templates' part can be negative; a daemon that says nothing has not counted them.
        assert_eq!((calculated.prompts_once, calculated.prompts_counted), (-4, false));
        assert_eq!(proof.calculated_today, None);
    }

    #[test]
    fn what_an_older_daemon_does_not_send_stays_unknown() {
        let old: Status = from_value(&json!({
            "settings": {"batch_reads": "off"},
            "proof": {"batch_reads": {"verdict": "off"}},
            "sessions": [{"id": "a", "reasoning_tokens": 5}]
        }));
        assert_eq!(old.compaction, None);
        assert_eq!(
            (old.settings.compact_limit, old.settings.focus_line.as_str()),
            (None, "")
        );
        let proof = old.proof.unwrap();
        assert_eq!((proof.thinking, proof.focus_line), (None, Proof::default()));
        assert_eq!(old.sessions[0].withheld_reasoning, None);
    }

    #[test]
    fn parses_the_compaction_the_thinking_and_what_was_withheld() {
        let status: Status = from_value(&json!({
            "settings": {"compact_limit": 0, "focus_line": "trial"},
            "compaction": {"limit": 150000, "state": "argus", "config_limit": null, "models": [{"id": "gpt-6.2-sol"}],
                           "text": "Codex compacts at 150,000 tokens, as set here."},
            "proof": {"focus_line": {"verdict": "not_enough"},
                      "thinking": {"window_days": 30, "tokens": 9, "share_of_output": 0.31, "share_of_cost": null}},
            "sessions": [{"withheld_reasoning": {"items": 3, "reasons": {"prefix_mismatch": 3}}},
                         {"withheld_reasoning": null}]
        }));
        // 0 is a choice, not a daemon that does not know the setting.
        assert_eq!(status.settings.compact_limit, Some(0));
        let compaction = status.compaction.unwrap();
        assert_eq!((compaction.limit, compaction.state.as_str()), (150_000, "argus"));
        assert!(compaction.text.ends_with("as set here."));
        let proof = status.proof.unwrap();
        assert_eq!(proof.focus_line.verdict, "not_enough");
        let thinking = proof.thinking.unwrap();
        assert_eq!((thinking.share_of_output, thinking.share_of_cost), (Some(0.31), None));
        let withheld = status.sessions[0].withheld_reasoning.as_ref().unwrap();
        assert_eq!((withheld.items, withheld.reasons["prefix_mismatch"]), (3, 3));
        assert_eq!(status.sessions[1].withheld_reasoning, None);
    }

    #[test]
    fn settings_patch_sends_only_present_keys() {
        let patch = SettingsPatch {
            clear_demotion: Some("check".into()),
            ..Default::default()
        };
        assert_eq!(serde_json::to_string(&patch).unwrap(), r#"{"clear_demotion":"check"}"#);
    }
}
