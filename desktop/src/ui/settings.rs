//! Settings: everything of the web page's Settings and Connect Codex dialogs, plus the groups
//! the page never had (DESIGN.md §2 and §5). It is a window of its own with
//! one page at a time, chosen in its sidebar:
//!
//! - **AI providers**: the connections and which model does the work, in `providers/`.
//! - **Proxy**: status, Start / Stop / Restart, "start when you log in" (the LaunchAgent), the
//!   log tail. Driven by `argus daemon status|start|stop|restart|install|uninstall|logs --json`.
//! - **Codex**: connected?, Connect / Disconnect, the exact lines written (`argus codex …`), and
//!   the web page's "Connect Codex" text for doing it by hand.
//! - **Code review**: the Reviewer agent, in `reviewer/settings.rs`.
//! - **Tokens**: the web page's Settings dialog, control for control (`POST settings` with the
//!   same bodies: the four switches together, `pack_conversation_budget`, `compact_limit`,
//!   `router_apply`).
//! - **Updates** (`argus update check|apply`), **Appearance**, and the app's own preferences
//!   (daemon address, path of the command-line tool, what the menu-bar icon opens).
//!
//! The CLI commands are new; an older or missing CLI is reported in the group and the HTTP
//! parts keep working. Destructive actions ask first (AlertDialog); every action ends with a
//! toast and a status refresh. CLI output is read on the background executor; nothing here
//! blocks the main thread. Spec: `.notes/map_web-ui.md` §6.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, WeakEntity, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState, NumberInput};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::notification::Notification;
use gpui_component::radio::RadioGroup;
use gpui_component::switch::Switch;
use gpui_component::{Disableable as _, Icon, Sizable as _, TitleBar, WindowExt as _, h_flex, v_flex};
use serde::de::DeserializeOwned;

use crate::api::client::normalize_base;
use crate::api::models::{Compaction, Settings, SettingsPatch, Status, Wrapped};
use crate::api::{self, DEFAULT_DAEMON};
use crate::cli::{self, CliError, CodexStatus, DaemonAction, DaemonLogs, DaemonStatus, UpdateApply, UpdateCheck};
use crate::log::info;
use crate::state::{AppState, Connection, Section, SettingsPage};
use crate::theme::{self, Appearance, Palette};
use crate::ui::icons;
use crate::ui::parts::{self, SidebarRow};
use crate::ui::prompts::{api_error_kind, api_error_text, copy_chip, pre_block, rich_text};
use crate::ui::providers::ProvidersPage;
use crate::ui::reviewer::{ReviewData, ReviewSettings};
use crate::ui::setup::STOPS;
use crate::ui::widgets::{self, DotState, Tone};

/// Options of the router select, verbatim: (value, text).
pub const ROUTER_OPTIONS: [(&str, &str); 3] = [
    ("off", "off (log the recommendation only)"),
    ("low-only", "low only (a change in one file)"),
    ("low-and-medium", "low and medium (one service)"),
];
/// The dim help under the router select, verbatim.
pub const ROUTER_HELP: &str = "Never raises the effort. Decided on a conversation's first request (only when Argus \
                               sees it from its start) and kept for all of it, the request for a compaction's summary \
                               included. Held-out and background sessions are never changed.";
/// Labels of the four switches, verbatim.
pub const INJECT_LABEL: &str = "Add graph context after a message about the code";
pub const ENHANCE_LABEL: &str = "Rewrite each request you type with the prompt templates";
/// The dim line under the enhancer's switch, verbatim.
pub const ENHANCE_HELP: &str = "Each new request you type goes, word for word, into the template of its kind; one of a \
                                 single line loses words such as please and thanks first. Off, it is sent as you typed \
                                 it, and messages already sent keep their text, so the cache is not broken.";
pub const SHORTEN_LABEL: &str = "Apply the rules to tool output (each rule's own switch is on the Rules page)";
pub const AUTO_INDEX_LABEL: &str = "Index a git repository the first time the agent works in it";
/// Label of the budget row, verbatim.
pub const BUDGET_LABEL: &str =
    "Tokens of graph context in one request at most (every pack is re-sent on every later request):";
/// The row of the compaction limit, and what a compaction is. The daemon's sentence follows.
const LIMIT_LABEL: &str = "Codex compacts at";
const LIMIT_HELP: &str = "At this length Codex goes on from a summary of the conversation.";
/// The limits to choose from, in tokens; 0 leaves it to Codex.
const LIMITS: [i64; 5] = [0, 120_000, 150_000, 200_000, 250_000];
/// The row that leads to the tests and notes, which are set where their counts are.
pub const TESTS_LABEL: &str = "Tests and notes";
pub const TESTS_HELP: &str = "The focus line, the map after a compaction, where the time goes, tables and code that \
                              exist already. Each is set beside its counts.";
/// Label of the router row, verbatim.
pub const ROUTER_LABEL: &str = "Lower the reasoning effort when the router recommends it:";
/// Lines of the proxy log shown.
const LOG_LINES: usize = 200;

/// The four switches, sent together like the page does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Flags {
    pub inject_context: bool,
    pub enhance_prompts: bool,
    pub shorten_outputs: bool,
    pub auto_index: bool,
}

/// One of the four switches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flag {
    Inject,
    Enhance,
    Shorten,
    AutoIndex,
}

impl Flags {
    /// The switches as the snapshot has them.
    pub fn of(settings: &Settings) -> Self {
        Self {
            inject_context: settings.inject_context,
            enhance_prompts: settings.enhancer_on(),
            shorten_outputs: settings.shorten_outputs,
            auto_index: settings.auto_index,
        }
    }

    /// With one switch changed.
    pub fn with(mut self, flag: Flag, on: bool) -> Self {
        match flag {
            Flag::Inject => self.inject_context = on,
            Flag::Enhance => self.enhance_prompts = on,
            Flag::Shorten => self.shorten_outputs = on,
            Flag::AutoIndex => self.auto_index = on,
        }
        self
    }

    /// `{inject_context, enhance_prompts, shorten_outputs, auto_index}`, all four, like the page.
    pub fn patch(self) -> SettingsPatch {
        SettingsPatch {
            inject_context: Some(self.inject_context),
            enhance_prompts: Some(self.enhance_prompts),
            shorten_outputs: Some(self.shorten_outputs),
            auto_index: Some(self.auto_index),
            ..Default::default()
        }
    }
}

/// `{pack_conversation_budget: v}` where `v = Math.max(0, Math.round(Number(text) || 0))`.
pub fn budget_value(text: &str) -> i64 {
    let text = text.trim();
    let number = if text.is_empty() {
        0.0
    } else {
        text.parse::<f64>().unwrap_or(0.0)
    };
    if !number.is_finite() {
        return 0;
    }
    widgets::js_round(number).clamp(0.0, i64::MAX as f64) as i64
}

/// `{pack_conversation_budget: v}`.
pub fn budget_patch(v: i64) -> SettingsPatch {
    SettingsPatch {
        pack_conversation_budget: Some(v),
        ..Default::default()
    }
}

/// `{router_apply: value}`.
pub fn router_patch(value: &str) -> SettingsPatch {
    SettingsPatch {
        router_apply: Some(value.to_string()),
        ..Default::default()
    }
}

/// The selected router option for a daemon value (`value || 'off'`; unknown values select
/// nothing, like a `<select>` given a value it has no option for).
pub fn router_index(value: &str) -> Option<usize> {
    let value = if value.is_empty() { "off" } else { value };
    ROUTER_OPTIONS.iter().position(|(v, _)| *v == value)
}

/// The limits offered, with the one that is set when it is another.
pub fn limit_choices(current: i64) -> Vec<i64> {
    let mut choices = LIMITS.to_vec();
    if !choices.contains(&current) {
        choices.push(current);
        choices.sort_unstable();
    }
    choices
}

/// A limit in words.
pub fn limit_label(tokens: i64) -> String {
    match tokens {
        0 => "Leave it to Codex".into(),
        tokens => format!("{} tokens", widgets::n(tokens)),
    }
}

/// `{compact_limit: tokens}`.
pub fn limit_patch(tokens: i64) -> SettingsPatch {
    SettingsPatch {
        compact_limit: Some(tokens),
        ..Default::default()
    }
}

/// What a compaction is, and the limit that counts now in the daemon's words.
pub fn limit_hint(compaction: Option<&Compaction>) -> String {
    let now = compaction.map(|c| c.text.replace('`', "")).unwrap_or_default();
    format!("{LIMIT_HELP} {now}").trim_end().to_string()
}

/// The two lines the page shows in "Connect Codex", for a daemon at `base`.
pub fn connect_snippets(base: &str) -> (String, String) {
    (
        format!("openai_base_url = \"{base}/v1\""),
        format!("codex mcp add local_graph --url {base}/mcp"),
    )
}

/// What the user agrees to before an update is installed.
fn update_text(to: &str) -> String {
    format!("Argus {to} replaces the installed version and the proxy restarts. This {STOPS}")
}

/// `argus daemon install` arguments: the daemon's port and its allowed folders, so the login item
/// runs the proxy the way it runs now.
pub fn install_args(port: Option<&str>, workspaces: &[String]) -> Vec<String> {
    let mut args = vec!["daemon".to_string(), "install".to_string()];
    if let Some(port) = port {
        args.extend(["--port".to_string(), port.to_string()]);
    }
    for folder in workspaces {
        args.extend(["--workspace".to_string(), folder.clone()]);
    }
    args
}

/// `argus codex connect` arguments: Codex goes to the daemon that this app shows.
pub fn connect_args(port: Option<&str>, force: bool) -> Vec<String> {
    let mut args = vec!["codex".to_string(), "connect".to_string()];
    if let Some(port) = port {
        args.extend(["--port".to_string(), port.to_string()]);
    }
    if force {
        args.push("--force".to_string());
    }
    args
}

/// `argus codex wrap on|off` arguments.
pub fn wrap_args(on: bool) -> Vec<String> {
    let switch = if on { "on" } else { "off" };
    ["codex", "wrap", switch].map(str::to_string).to_vec()
}

/// What stands under the switch for `argus wrap`: what it does, and what it did in the stored
/// sessions.
pub fn wrap_hint(done: &Wrapped) -> String {
    let what = "Argus runs the commands Codex asks for and hands it a short version of what they print. The whole \
                output stays in a file Codex can open. Codex shows these commands with argus wrap in front.";
    if done.commands <= 0 {
        return what.to_string();
    }
    let shorter = widgets::pct(done.tokens_before - done.tokens_after, done.tokens_before);
    format!(
        "{what} So far {}, {shorter} smaller.",
        widgets::counted(done.commands, "output")
    )
}

/// What a notice says after `argus codex wrap on|off`.
pub fn wrapped_text(on: bool, wrap: Option<&cli::WrapStatus>) -> &'static str {
    let waits = |what: fn(&cli::WrapStatus) -> &Option<String>| wrap.is_some_and(|wrap| what(wrap).is_some());
    match on {
        false => "Argus's hook is out of Codex: it reads the whole output of its commands.",
        true if waits(|wrap| &wrap.blocked) => "Argus's hook is in Codex, but it has no effect yet.",
        true if waits(|wrap| &wrap.todo) => "Argus's hook is in Codex. It runs once you trust it there.",
        true => "What Codex's commands print gets shorter before Codex reads it.",
    }
}

/// The banners below the switch for `argus wrap`, in this order: why commands stay as they are, or
/// what is left to do in Codex; what other hooks mean beside it; what the last change left behind.
pub fn wrap_warnings(codex: &CodexStatus) -> Vec<String> {
    let wrap = codex.wrap.as_ref();
    let first = wrap.and_then(|wrap| wrap.blocked.as_ref().or(wrap.todo.as_ref()));
    let beside = wrap.and_then(|wrap| wrap.beside.as_ref());
    let left = codex.warning.as_ref().filter(|left| Some(*left) != beside);
    let all = [first, beside, left].into_iter().flatten();
    all.filter(|text| !text.is_empty()).cloned().collect()
}

/// The question before Argus replaces another model address in Codex's config.toml.
pub const REPLACE_TITLE: &str = "Replace Codex's model address?";

/// What the user agrees to before Argus replaces `other` in Codex's config.toml. `kept`: the CLI
/// keeps the line in a comment, and disconnecting puts it back (not for a value over several
/// lines, nor with a CLI before 0.3.2).
pub fn replace_text(other: &str, kept: bool) -> String {
    let back = match kept {
        true => format!("Disconnecting puts {other} back."),
        false => "Disconnecting does not put it back: only the backup has it.".to_string(),
    };
    format!(
        "Codex's config.toml sends its model requests to {other} now. Connecting replaces that address with Argus's \
         and keeps a backup of the file. {back} An address of your company usually means the company routes \
         Codex's requests itself: ask your IT team before you replace it."
    )
}

/// What a notice says after `argus codex connect`.
pub fn connected_text(codex: &CodexStatus) -> String {
    let more = codex.next.as_ref().map(|more| format!(" {more}"));
    format!(
        "Codex is connected: its model requests go through Argus.{}",
        more.unwrap_or_default()
    )
}

/// What disconnecting does not change.
const OPEN_SESSIONS: &str = "A Codex session that is open now still asks Argus: quit it and start Codex again.";

/// What a notice says after `argus codex disconnect`: `before` and `after` are the status then.
/// When another provider or a company setting decides where Codex's requests go (or a provider
/// whose own address is Argus), Argus's line had no effect, and the notice says no more.
pub fn disconnected_text(before: Option<&CodexStatus>, after: &CodexStatus) -> String {
    let back = before.and_then(|c| c.replaced.as_deref()).filter(|url| !url.is_empty());
    let elsewhere = after.blocked().is_some() || after.through_argus();
    match (elsewhere, back.filter(|url| after.other_url() == Some(*url))) {
        (true, _) => "Argus's line is out of Codex's config.toml. It had no effect, so nothing else changes.".into(),
        (false, Some(url)) => {
            format!("Codex is disconnected: its model requests go to {url} again. {OPEN_SESSIONS}")
        }
        (false, None) => format!(
            "Codex is disconnected: its model requests no longer go through Argus, only those of the chats and \
             issues in Argus. {OPEN_SESSIONS}"
        ),
    }
}

/// What the user agrees to before Argus's lines come out of Codex's config.toml, and its hook
/// out of hooks.json.
pub fn disconnect_text(codex: &CodexStatus) -> String {
    let lines = disconnect_lines(codex);
    match codex.wrap.as_ref().is_some_and(|wrap| wrap.on) {
        true => format!("{lines} Its hook goes too, so Codex reads the whole output of its commands."),
        false => lines,
    }
}

fn disconnect_lines(codex: &CodexStatus) -> String {
    match (codex.blocked(), codex.replaced.as_deref().filter(|url| !url.is_empty())) {
        (Some(_), Some(url)) => format!(
            "Argus removes its lines from Codex's config.toml and puts {url} back. They have no effect now, so \
             nothing else changes."
        ),
        (Some(_), None) => {
            "Argus removes its lines from Codex's config.toml. They have no effect now, so nothing else changes."
                .to_string()
        }
        (None, Some(url)) => format!(
            "Argus removes its lines from Codex's config.toml and puts {url} back. Codex's model requests then go \
             to {url} again, and Argus no longer shortens them or adds graph context."
        ),
        (None, None) => "Argus removes its lines from Codex's config.toml. Codex's model requests then go straight to \
                         OpenAI and Argus no longer shortens them or adds graph context. Chats and issues in Argus \
                         still go through it."
            .to_string(),
    }
}

/// Asks before an action that changes what the user set (AlertDialog with a danger OK button),
/// and runs `action` on the view on OK. Settings asks so before every destructive action, and
/// Set up Argus before it replaces an address.
pub fn ask<V: 'static>(
    view: WeakEntity<V>,
    window: &mut Window,
    cx: &mut App,
    title: &'static str,
    description: impl Into<SharedString>,
    ok: &'static str,
    action: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) {
    let description: SharedString = description.into();
    let action = Rc::new(action);
    window.open_alert_dialog(cx, move |alert, _, _| {
        let view = view.clone();
        let action = action.clone();
        alert
            .title(title)
            .description(description.clone())
            .show_cancel(true)
            .ok_text(ok)
            .ok_variant(ButtonVariant::Danger)
            .on_ok(move |_, window, cx| {
                view.update(cx, |this, cx| action(this, window, cx)).ok();
                true
            })
    });
}

/// How Codex stands on its Settings page: the dot, the word, and one line after it.
pub fn codex_state(codex: Option<&CodexStatus>, loading: bool) -> (DotState, &'static str, &'static str) {
    match codex {
        Some(c) if c.blocked().is_some() && c.connected => (
            DotState::Idle,
            "Not through Argus",
            "Argus's line in config.toml has no effect.",
        ),
        Some(c) if c.blocked().is_some() => (DotState::Idle, "Not through Argus", "Connecting would change nothing."),
        Some(c) if c.through_argus() => (DotState::Up, "Connected", "Codex's model requests go through Argus."),
        Some(c) if c.other_argus && c.other_url().is_some() => {
            (DotState::Idle, "Not connected", "Argus's line is for another port.")
        }
        Some(c) if c.other_url().is_some() => (
            DotState::Idle,
            "Not connected",
            "Codex sends its model requests to another address.",
        ),
        Some(_) => (
            DotState::Idle,
            "Not connected",
            "Only chats and issues in Argus go through it.",
        ),
        None if loading => (DotState::Unknown, "Checking…", ""),
        None => (DotState::Unknown, "Unknown", ""),
    }
}

/// What the Codex page offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodexOffer {
    /// Argus's line is there: Disconnect, asked first with this text.
    Disconnect(String),
    /// Another address is there: replace it, asked first with this text.
    Replace(String),
    /// Argus's own line for another port: Connect points it at this port, without a question.
    Move,
    Connect,
    /// Connecting would change nothing: another provider or a company setting decides, or Codex
    /// goes through Argus already without Argus's line (a provider whose address is Argus).
    Nothing,
}

pub fn codex_offer(codex: Option<&CodexStatus>) -> CodexOffer {
    match codex {
        Some(c) if c.connected => CodexOffer::Disconnect(disconnect_text(c)),
        Some(c) if c.blocked().is_some() || c.through_argus() => CodexOffer::Nothing,
        Some(c) => match c.other_url() {
            Some(_) if c.other_argus => CodexOffer::Move,
            Some(other) => CodexOffer::Replace(replace_text(other, c.other_kept)),
            None => CodexOffer::Connect,
        },
        None => CodexOffer::Connect,
    }
}

/// The warnings on the Codex page, in this order: why Codex's requests do not go through Argus
/// or where they go instead, then why Codex does not use the graph tools.
pub fn codex_warnings(c: &CodexStatus) -> Vec<String> {
    let first = match (c.blocked(), c.other_url()) {
        (Some(why), _) => Some(why.to_string()),
        (None, Some(other)) if c.other_argus => Some(format!(
            "Codex's config has Argus's line for another port: {other}. Connect points it at this port."
        )),
        (None, Some(other)) => Some(format!(
            "Codex's config sends model requests to another address: {other}"
        )),
        (None, None) => None,
    };
    first.into_iter().chain(c.mcp_blocked().map(str::to_string)).collect()
}

/// Safe to log: which kind of CLI failure (the message can hold paths).
fn cli_error_kind(error: &CliError) -> &'static str {
    match error {
        CliError::Missing { .. } => "the CLI was not found",
        CliError::Spawn(_) => "the CLI could not start",
        CliError::Unsupported { .. } => "the CLI is too old",
        CliError::Failed { .. } => "the command failed",
        CliError::BadOutput { .. } => "unexpected CLI output",
    }
}

/// The CLI cannot run this kind of command at all (missing or too old).
fn cli_unusable(error: Option<&CliError>) -> bool {
    matches!(error, Some(CliError::Missing { .. } | CliError::Unsupported { .. }))
}

/// A value the user just set, shown instead of the snapshot's until the daemon has answered and
/// a snapshot with that value arrived (or two snapshots said otherwise: another client won).
#[derive(Debug, Clone)]
struct Pending<T> {
    value: T,
    in_flight: bool,
    seq: u64,
    misses: u8,
}

impl<T: Copy + PartialEq> Pending<T> {
    /// What the control shows.
    fn shown(pending: &Option<Self>, from_status: T) -> T {
        pending.as_ref().map_or(from_status, |p| p.value)
    }

    /// Settles against a snapshot value; returns false when the pending value can go.
    fn keep(&mut self, from_status: T) -> bool {
        if self.in_flight {
            return true;
        }
        if self.value == from_status {
            return false;
        }
        self.misses += 1;
        self.misses < 2
    }
}

/// A setting that shows what was chosen until a snapshot has it.
struct Choice<T: 'static> {
    /// In the log.
    name: &'static str,
    pending: fn(&mut SettingsView) -> &mut Option<Pending<T>>,
    /// `None`: a value this app has no name for.
    saved: fn(&Settings) -> Option<T>,
    patch: fn(T) -> SettingsPatch,
}

const FLAGS: Choice<Flags> = Choice {
    name: "the switches",
    pending: |view| &mut view.flags,
    saved: |settings| Some(Flags::of(settings)),
    patch: Flags::patch,
};
/// The place in [`ROUTER_OPTIONS`].
const ROUTER: Choice<usize> = Choice {
    name: "router_apply",
    pending: |view| &mut view.router,
    saved: |settings| router_index(&settings.router_apply),
    patch: |ix| router_patch(ROUTER_OPTIONS[ix].0),
};
const LIMIT: Choice<i64> = Choice {
    name: "compact_limit",
    pending: |view| &mut view.limit,
    saved: |settings| settings.compact_limit,
    patch: limit_patch,
};

/// The result of one CLI query, kept with its last good value.
#[derive(Debug, Clone)]
struct CliSlot<T> {
    value: Option<T>,
    error: Option<CliError>,
    loading: bool,
}

impl<T> Default for CliSlot<T> {
    fn default() -> Self {
        Self {
            value: None,
            error: None,
            loading: false,
        }
    }
}

impl<T> CliSlot<T> {
    fn finish(&mut self, result: Result<T, CliError>) {
        self.loading = false;
        match result {
            Ok(value) => {
                self.value = Some(value);
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }
}

/// A CLI action in flight (the daemon start/stop/restart use `AppState::daemon_busy`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Busy {
    Install,
    Uninstall,
    Connect,
    Disconnect,
    Wrap,
    UpdateApply,
}

/// The parts of `AppState` besides the status snapshot this view draws; it re-renders only
/// when they change (or when the parts of the snapshot it shows change).
#[derive(Debug, Clone, PartialEq)]
struct Seen {
    connection: Connection,
    daemon_busy: Option<DaemonAction>,
    update: Option<UpdateCheck>,
    appearance: Appearance,
    panel: Option<String>,
    cli_path: Option<String>,
    daemon_url: Option<String>,
    open: bool,
    page: SettingsPage,
}

impl Seen {
    fn of(state: &AppState) -> Self {
        Self {
            connection: state.connection,
            daemon_busy: state.daemon_busy,
            update: state.update.clone(),
            appearance: state.prefs.appearance,
            panel: state.prefs.panel.clone(),
            cli_path: state.prefs.cli_path.clone(),
            daemon_url: state.prefs.daemon_url.clone(),
            open: state.settings_open,
            page: state.settings_page,
        }
    }
}

/// The parts of a status snapshot this view shows.
fn drawn(status: Option<&Arc<Status>>) -> Option<(&Settings, Option<&Compaction>, &str, &str, &Wrapped)> {
    status.map(|s| {
        let (listen, version) = (s.listen.as_str(), s.version.as_str());
        (&s.settings, s.compaction.as_ref(), listen, version, &s.wrapped)
    })
}

/// Settings view.
pub struct SettingsView {
    state: Entity<AppState>,
    providers: Entity<ProvidersPage>,
    review: Entity<ReviewSettings>,
    seen: Option<Seen>,
    /// The status snapshot last looked at (compared by pointer).
    status: Option<Arc<Status>>,
    flags: Option<Pending<Flags>>,
    router: Option<Pending<usize>>,
    limit: Option<Pending<i64>>,
    seq: u64,
    budget: Entity<InputState>,
    budget_saving: bool,
    daemon: CliSlot<DaemonStatus>,
    logs: CliSlot<DaemonLogs>,
    codex: CliSlot<CodexStatus>,
    busy: Option<Busy>,
    checking_update: bool,
    update_error: Option<CliError>,
    daemon_url: Entity<InputState>,
    cli_path: Entity<InputState>,
    log_scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl SettingsView {
    /// Entry point (see `ui/mod.rs`).
    pub fn new(
        state: Entity<AppState>,
        reviews: Entity<ReviewData>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let providers = reviews.read(cx).providers.clone();
        let providers = cx.new(|cx| ProvidersPage::new(state.clone(), providers, window, cx));
        let review = cx.new(|cx| ReviewSettings::new(state.clone(), reviews, window, cx));
        let (budget, daemon_url, cli_path) = {
            let s = state.read(cx);
            (
                s.status
                    .as_ref()
                    .map(|st| st.settings.pack_conversation_budget.to_string())
                    .unwrap_or_default(),
                s.prefs.daemon_url.clone().unwrap_or_default(),
                s.prefs.cli_path.clone().unwrap_or_default(),
            )
        };
        let budget = cx.new(|cx| InputState::new(window, cx).default_value(budget).step(100.).min(0.));
        let daemon_url = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(DEFAULT_DAEMON)
                .default_value(daemon_url)
        });
        let cli_path = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("~/.local/bin/argus")
                .default_value(cli_path)
        });
        let enter = |save: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            move |this: &mut Self,
                  _: &Entity<InputState>,
                  event: &InputEvent,
                  window: &mut Window,
                  cx: &mut Context<Self>| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    save(this, window, cx);
                }
            }
        };
        let subscriptions = vec![
            cx.observe_in(&state, window, |this, _, window, cx| this.on_state(window, cx)),
            cx.subscribe_in(&budget, window, enter(Self::save_budget)),
            cx.subscribe_in(&daemon_url, window, enter(Self::save_daemon_url)),
            cx.subscribe_in(&cli_path, window, enter(Self::save_cli_path)),
        ];
        let mut this = Self {
            state,
            providers,
            review,
            seen: None,
            status: None,
            flags: None,
            router: None,
            limit: None,
            seq: 0,
            budget,
            budget_saving: false,
            daemon: CliSlot::default(),
            logs: CliSlot::default(),
            codex: CliSlot::default(),
            busy: None,
            checking_update: false,
            update_error: None,
            daemon_url,
            cli_path,
            log_scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        this.on_state(window, cx);
        this
    }

    /// Called when `AppState` notifies: settles pending values, keeps the budget field in step
    /// with the daemon (unless it has focus), loads the CLI facts when the section is shown.
    fn on_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (seen, status) = {
            let s = self.state.read(cx);
            (Seen::of(s), s.status.clone())
        };
        let status_changed = match (&status, &self.status) {
            (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
            (None, None) => false,
            _ => true,
        };
        let seen_changed = self.seen.as_ref() != Some(&seen);
        if !status_changed && !seen_changed {
            return;
        }
        let mut redraw = seen_changed || drawn(status.as_ref()) != drawn(self.status.as_ref());
        let previous = self.seen.replace(seen.clone());
        let previous_status = std::mem::replace(&mut self.status, status.clone());
        if status_changed && let Some(status) = &status {
            let settings = &status.settings;
            redraw |= self.settle(&FLAGS, settings) | self.settle(&ROUTER, settings) | self.settle(&LIMIT, settings);
            let budget = settings.pack_conversation_budget.to_string();
            let focused = self.budget.read(cx).focus_handle(cx).is_focused(window);
            if !focused && self.budget.read(cx).value() != budget {
                self.budget.update(cx, |input, cx| input.set_value(budget, window, cx));
            }
            if previous_status.is_none() {
                info!(
                    "settings: router_apply {}, budget {}, switches {:?}",
                    if settings.router_apply.is_empty() {
                        "off"
                    } else {
                        settings.router_apply.as_str()
                    },
                    settings.pack_conversation_budget,
                    Flags::of(settings)
                );
            }
        }
        let visible = seen.open;
        let was_visible = previous.as_ref().is_some_and(|p| p.open);
        if visible && !was_visible {
            self.load_cli(cx);
        } else if visible
            && previous
                .as_ref()
                .is_some_and(|p| p.connection != seen.connection && p.connection != Connection::Connecting)
        {
            // The proxy came up or went down: ask launchd's view again.
            self.load_daemon(cx);
            self.load_logs(cx);
        }
        if previous.as_ref().and_then(|p| p.cli_path.clone()) != seen.cli_path && previous.is_some() {
            self.load_cli(cx);
        }
        if redraw {
            cx.notify();
        }
    }

    fn cli_path(&self, cx: &Context<Self>) -> Option<std::path::PathBuf> {
        self.state.read(cx).cli_path()
    }

    fn port(&self, cx: &Context<Self>) -> Option<String> {
        self.state
            .read(cx)
            .status
            .as_ref()
            .and_then(|s| s.port().map(str::to_string))
    }

    // ------------------------------------------------------------------ CLI queries

    fn load_cli(&mut self, cx: &mut Context<Self>) {
        self.load_daemon(cx);
        self.load_codex(cx);
        self.load_logs(cx);
    }

    fn load_daemon(&mut self, cx: &mut Context<Self>) {
        if self.daemon.loading {
            return;
        }
        self.daemon.loading = true;
        let task = cli::daemon(cx, self.cli_path(cx), DaemonAction::Status);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                match &result {
                    Ok(d) => info!(
                        "settings: daemon status: installed {}, running {}, launchd {}",
                        d.installed, d.running, d.launchd
                    ),
                    Err(error) => info!("settings: daemon status unavailable: {}", cli_error_kind(error)),
                }
                this.daemon.finish(result);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn load_codex(&mut self, cx: &mut Context<Self>) {
        if self.codex.loading {
            return;
        }
        self.codex.loading = true;
        let task = cli::spawn::<CodexStatus>(cx, self.cli_path(cx), vec!["codex".into(), "status".into()]);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                match &result {
                    Ok(c) => info!(
                        "settings: codex status: connected {}, graph tools {}, {} lines",
                        c.connected,
                        c.mcp,
                        c.lines.len()
                    ),
                    Err(error) => info!("settings: codex status unavailable: {}", cli_error_kind(error)),
                }
                this.codex.finish(result);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn load_logs(&mut self, cx: &mut Context<Self>) {
        if self.logs.loading {
            return;
        }
        self.logs.loading = true;
        let task = cli::spawn::<DaemonLogs>(
            cx,
            self.cli_path(cx),
            vec!["daemon".into(), "logs".into(), "--lines".into(), LOG_LINES.to_string()],
        );
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                match &result {
                    Ok(l) => info!("settings: proxy log: {} lines", l.lines.len()),
                    Err(error) => info!("settings: proxy log unavailable: {}", cli_error_kind(error)),
                }
                let loaded = result.is_ok();
                this.logs.finish(result);
                if loaded {
                    this.log_scroll.scroll_to_bottom();
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ------------------------------------------------------------------ CLI actions

    /// `argus daemon start|stop|restart`, sharing `AppState::daemon_busy` with the banner and
    /// the menu-bar panel.
    fn run_daemon(&mut self, action: DaemonAction, window: &mut Window, cx: &mut Context<Self>) {
        let (busy, cli_path) = {
            let s = self.state.read(cx);
            (s.daemon_busy.is_some(), s.cli_path())
        };
        if busy {
            return;
        }
        info!("settings: running `argus daemon {}`", action.word());
        self.state.update(cx, |s, cx| {
            s.daemon_busy = Some(action);
            cx.notify();
        });
        let task = cli::daemon(cx, cli_path, action);
        let state = self.state.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            state.update(cx, |s, cx| {
                s.daemon_busy = None;
                if let Ok(answer) = &result {
                    s.follow(&answer.url);
                }
                s.client().forget_prefix();
                s.refresh(cx);
                cx.notify();
            });
            let note = match &result {
                Ok(answer) => {
                    Notification::success(answer.message.clone().filter(|m| !m.is_empty()).unwrap_or_else(|| {
                        if answer.running {
                            "Argus is running.".into()
                        } else {
                            "Argus is stopped.".into()
                        }
                    }))
                }
                Err(error) => {
                    info!(
                        "settings: `argus daemon {}` failed: {}",
                        action.word(),
                        cli_error_kind(error)
                    );
                    Notification::error(error.to_string())
                }
            };
            cx.update(|window, cx| window.push_notification(note, cx)).ok();
            this.update(cx, |this, cx| {
                if let Ok(answer) = result {
                    this.daemon.value = Some(answer);
                    this.daemon.error = None;
                }
                this.load_logs(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Runs one CLI action; `done` turns its answer into a toast (and may store it).
    fn run_action<T>(
        &mut self,
        busy: Busy,
        args: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<T, CliError>, &mut Context<Self>) -> Notification + 'static,
    ) where
        T: DeserializeOwned + Default + Send + 'static,
    {
        if self.busy.is_some() {
            return;
        }
        let words = args.iter().take(2).cloned().collect::<Vec<_>>().join(" ");
        info!("settings: running `argus {words}`");
        self.busy = Some(busy);
        cx.notify();
        let task = cli::spawn::<T>(cx, self.cli_path(cx), args);
        let state = self.state.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            if let Err(error) = &result {
                info!("settings: `argus {words}` failed: {}", cli_error_kind(error));
            }
            let note = this
                .update(cx, |this, cx| {
                    this.busy = None;
                    let note = done(this, result, cx);
                    cx.notify();
                    note
                })
                .ok();
            state.update(cx, |s, cx| s.refresh(cx));
            if let Some(note) = note {
                cx.update(|window, cx| window.push_notification(note, cx)).ok();
            }
        })
        .detach();
    }

    fn install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (port, workspaces) = {
            let s = self.state.read(cx);
            (
                s.status.as_ref().and_then(|st| st.port().map(str::to_string)),
                s.status.as_ref().map(|st| st.workspaces.clone()).unwrap_or_default(),
            )
        };
        let args = install_args(port.as_deref(), &workspaces);
        self.run_action::<DaemonStatus>(Busy::Install, args, window, cx, |this, result, cx| {
            this.state.read(cx).client().forget_prefix();
            this.load_logs(cx);
            match result {
                Ok(answer) => {
                    let text = answer
                        .message
                        .clone()
                        .filter(|m| !m.is_empty())
                        .unwrap_or_else(|| "Argus now starts when you log in.".into());
                    this.daemon.value = Some(answer);
                    this.daemon.error = None;
                    Notification::success(text)
                }
                Err(error) => Notification::error(error.to_string()),
            }
        });
    }

    fn uninstall(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let args = vec!["daemon".to_string(), "uninstall".to_string()];
        self.run_action::<DaemonStatus>(Busy::Uninstall, args, window, cx, |this, result, cx| {
            this.state.read(cx).client().forget_prefix();
            this.load_daemon(cx);
            this.load_logs(cx);
            match result {
                Ok(answer) => Notification::success(
                    answer
                        .message
                        .filter(|m| !m.is_empty())
                        .unwrap_or_else(|| "Argus no longer starts when you log in.".into()),
                ),
                Err(error) => Notification::error(error.to_string()),
            }
        });
    }

    fn connect_codex(&mut self, force: bool, window: &mut Window, cx: &mut Context<Self>) {
        let args = connect_args(self.port(cx).as_deref(), force);
        self.run_action::<CodexStatus>(Busy::Connect, args, window, cx, |this, result, _| match result {
            Ok(answer) => {
                let note = match answer.blocked() {
                    Some(why) => Notification::warning(format!("Argus's line has no effect: {why}")),
                    // More than anybody reads in the five seconds that a notice stays.
                    None => Notification::success(connected_text(&answer)).autohide(answer.next.is_none()),
                };
                this.codex.value = Some(answer);
                this.codex.error = None;
                note
            }
            Err(error) => Notification::error(error.to_string()),
        });
    }

    /// Argus's hook into Codex, or out of it.
    fn wrap_commands(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.run_action::<CodexStatus>(
            Busy::Wrap,
            wrap_args(on),
            window,
            cx,
            move |this, result, _| match result {
                Ok(answer) => {
                    let text = wrapped_text(on, answer.wrap.as_ref());
                    this.codex.value = Some(answer);
                    this.codex.error = None;
                    Notification::success(text)
                }
                Err(error) => Notification::error(error.to_string()),
            },
        );
    }

    fn disconnect_codex(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let args = vec!["codex".to_string(), "disconnect".to_string()];
        self.run_action::<CodexStatus>(Busy::Disconnect, args, window, cx, |this, result, _| match result {
            Ok(answer) => {
                let text = disconnected_text(this.codex.value.as_ref(), &answer);
                this.codex.value = Some(answer);
                this.codex.error = None;
                Notification::success(text).autohide(false)
            }
            Err(error) => Notification::error(error.to_string()),
        });
    }

    fn check_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.checking_update {
            return;
        }
        self.checking_update = true;
        cx.notify();
        let task = cli::update_check(cx, self.cli_path(cx));
        let state = self.state.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let note = match &result {
                Ok(check) if check.available => Notification::info(format!(
                    "Argus {} is available.",
                    check.latest.clone().unwrap_or_default()
                )),
                Ok(check) => Notification::success(format!("Argus {} is up to date.", check.current)),
                Err(error) => {
                    info!("settings: update check failed: {}", cli_error_kind(error));
                    Notification::error(error.to_string())
                }
            };
            if let Ok(check) = &result {
                let check = check.clone();
                state.update(cx, |s, cx| {
                    if s.update.as_ref() != Some(&check) {
                        s.update = Some(check);
                        cx.notify();
                    }
                });
            }
            this.update(cx, |this, cx| {
                this.checking_update = false;
                this.update_error = result.err();
                cx.notify();
            })
            .ok();
            cx.update(|window, cx| window.push_notification(note, cx)).ok();
        })
        .detach();
    }

    fn apply_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let args = vec!["update".to_string(), "apply".to_string()];
        self.run_action::<UpdateApply>(Busy::UpdateApply, args, window, cx, |this, result, cx| {
            this.state.read(cx).client().forget_prefix();
            this.load_daemon(cx);
            this.load_logs(cx);
            match result {
                Ok(answer) => {
                    let text = if answer.message.is_empty() {
                        format!("Argus is updated from {} to {}.", answer.from, answer.to)
                    } else {
                        answer.message.clone()
                    };
                    if let Some(check) = &mut this.state.read(cx).update.clone() {
                        check.available = false;
                        check.current = answer.to.clone();
                        let check = check.clone();
                        this.state.update(cx, |s, cx| {
                            s.update = Some(check);
                            cx.notify();
                        });
                    }
                    Notification::success(text)
                }
                Err(error) => Notification::error(error.to_string()),
            }
        });
    }

    /// Asks before a destructive action (AlertDialog with a danger OK button).
    fn confirm(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
        title: &'static str,
        description: impl Into<SharedString>,
        ok: &'static str,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        ask(cx.entity().downgrade(), window, cx, title, description, ok, action);
    }

    // ------------------------------------------------------------------ POST settings

    fn next_seq(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    /// A switch changed: `POST settings {inject_context, enhance_prompts, shorten_outputs, auto_index}`.
    fn set_flag(&mut self, flag: Flag, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(status) = self.state.read(cx).status.clone() else {
            return;
        };
        let flags = Pending::shown(&self.flags, Flags::of(&status.settings)).with(flag, on);
        self.choose(&FLAGS, flags, window, cx);
    }

    /// Lets a chosen value go once a snapshot has it. True when there was one to let go.
    fn settle<T: Copy + PartialEq>(&mut self, choice: &Choice<T>, settings: &Settings) -> bool {
        let pending = (choice.pending)(self);
        let saved = (choice.saved)(settings);
        let done = pending
            .as_mut()
            .is_some_and(|pending| !saved.is_some_and(|value| pending.keep(value)));
        if done {
            *pending = None;
        }
        done
    }

    /// Shows a chosen value at once and saves it; on an error the daemon's value shows again.
    fn choose<T: Copy + PartialEq>(
        &mut self,
        choice: &'static Choice<T>,
        value: T,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.read(cx).status.is_none() {
            return;
        }
        let seq = self.next_seq();
        *(choice.pending)(self) = Some(Pending {
            value,
            in_flight: true,
            seq,
            misses: 0,
        });
        cx.notify();
        let patch = (choice.patch)(value);
        let task = self
            .state
            .read(cx)
            .call(cx, move |client| client.post::<Settings>(api::SETTINGS, &patch));
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let note = match &result {
                Ok(_) => Notification::success("Settings saved."),
                Err(error) => {
                    info!("settings: saving {} failed: {}", choice.name, api_error_kind(error));
                    Notification::error(api_error_text(error))
                }
            };
            this.update(cx, |this, cx| {
                let slot = (choice.pending)(this);
                if let Some(pending) = slot
                    && pending.seq == seq
                {
                    match &result {
                        Ok(saved) if (choice.saved)(saved) == Some(pending.value) => pending.in_flight = false,
                        Ok(_) | Err(_) => *slot = None,
                    }
                }
                this.state.update(cx, |s, cx| s.refresh(cx));
                cx.notify();
            })
            .ok();
            cx.update(|window, cx| window.push_notification(note, cx)).ok();
        })
        .detach();
    }

    /// Save next to the budget field: `POST settings {pack_conversation_budget: v}`.
    fn save_budget(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.budget_saving || self.state.read(cx).status.is_none() {
            return;
        }
        let v = budget_value(&self.budget.read(cx).value());
        self.budget_saving = true;
        cx.notify();
        let patch = budget_patch(v);
        let task = self
            .state
            .read(cx)
            .call(cx, move |client| client.post::<Settings>(api::SETTINGS, &patch));
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let note = match &result {
                Ok(_) => Notification::success("Settings saved."),
                Err(error) => {
                    info!("settings: saving the budget failed: {}", api_error_kind(error));
                    Notification::error(api_error_text(error))
                }
            };
            this.update_in(cx, |this, window, cx| {
                this.budget_saving = false;
                if result.is_ok() {
                    // Show what was saved (the page's field updates once it loses focus).
                    this.budget
                        .update(cx, |input, cx| input.set_value(v.to_string(), window, cx));
                }
                this.state.update(cx, |s, cx| s.refresh(cx));
                cx.notify();
            })
            .ok();
            cx.update(|window, cx| window.push_notification(note, cx)).ok();
        })
        .detach();
    }

    // ------------------------------------------------------------------ app preferences

    fn save_daemon_url(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.daemon_url.read(cx).value().trim().to_string();
        let value = if text.is_empty() {
            Ok(None)
        } else {
            normalize_base(&text).map(Some)
        };
        match value {
            Ok(value) => {
                let shown = value.clone().unwrap_or_default();
                self.state
                    .update(cx, |s, cx| s.update_prefs(|prefs| prefs.daemon_url = value, cx));
                self.daemon_url
                    .update(cx, |input, cx| input.set_value(shown, window, cx));
                window.push_notification(
                    Notification::success("Saved. Argus.app uses this address from its next start."),
                    cx,
                );
            }
            Err(error) => window.push_notification(Notification::error(error.to_string()), cx),
        }
    }

    fn save_cli_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.cli_path.read(cx).value().trim().to_string();
        if !text.is_empty() && !std::path::Path::new(&text).is_absolute() {
            window.push_notification(
                Notification::error("Give the full path of the argus tool, starting with /."),
                cx,
            );
            return;
        }
        let value = (!text.is_empty()).then_some(text);
        self.state
            .update(cx, |s, cx| s.update_prefs(|prefs| prefs.cli_path = value, cx));
        window.push_notification(Notification::success("Saved."), cx);
    }

    // ------------------------------------------------------------------ rendering

    fn proxy_group(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::palette(cx);
        let (connection, daemon_busy, version, listen, base) = {
            let s = self.state.read(cx);
            (
                s.connection,
                s.daemon_busy,
                s.version(),
                s.status.as_ref().map(|st| st.listen.clone()),
                s.client().base(),
            )
        };
        let d = self.daemon.value.clone();
        let error = self.daemon.error.clone();
        let unusable = cli_unusable(error.as_ref());
        let (dot, word) = match connection {
            Connection::Up => (DotState::Up, "Running"),
            Connection::Down => (DotState::Down, "Not running"),
            Connection::Connecting => (DotState::Unknown, "Checking…"),
        };
        let mut facts: Vec<String> = Vec::new();
        if connection == Connection::Up {
            if let Some(version) = version {
                facts.push(format!("v{version}"));
            }
            if let Some(listen) = listen.filter(|l| !l.is_empty()) {
                facts.push(format!("listening on {listen}"));
            }
        }
        if let Some(pid) = d.as_ref().and_then(|d| d.pid) {
            facts.push(format!("process {pid}"));
        }

        let any_busy = daemon_busy.is_some() || self.busy.is_some();
        let running = connection == Connection::Up;
        let mut buttons = h_flex().gap(theme::SM);
        if !running {
            buttons = buttons.child(
                Button::new("proxy-start")
                    .label(if daemon_busy == Some(DaemonAction::Start) {
                        DaemonAction::Start.progress()
                    } else {
                        "Start"
                    })
                    .primary()
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .loading(daemon_busy == Some(DaemonAction::Start))
                    .disabled(any_busy || unusable)
                    .on_click(cx.listener(|this, _, window, cx| this.run_daemon(DaemonAction::Start, window, cx))),
            );
        } else {
            buttons = buttons
                .child(
                    Button::new("proxy-restart")
                        .label(if daemon_busy == Some(DaemonAction::Restart) {
                            DaemonAction::Restart.progress()
                        } else {
                            "Restart"
                        })
                        .small()
                        .rounded(theme::RADIUS_BUTTON)
                        .loading(daemon_busy == Some(DaemonAction::Restart))
                        .disabled(any_busy || unusable)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.run_daemon(DaemonAction::Restart, window, cx)),
                        ),
                )
                .child(
                    Button::new("proxy-stop")
                        .label(if daemon_busy == Some(DaemonAction::Stop) {
                            DaemonAction::Stop.progress()
                        } else {
                            "Stop"
                        })
                        .danger()
                        .small()
                        .rounded(theme::RADIUS_BUTTON)
                        .loading(daemon_busy == Some(DaemonAction::Stop))
                        .disabled(any_busy || unusable)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.confirm(
                                window,
                                cx,
                                "Stop Argus?",
                                "While the proxy is stopped, Codex's model requests and the graph tools fail until \
                                 it runs again, unless you disconnect Codex first.",
                                "Stop",
                                |this, window, cx| this.run_daemon(DaemonAction::Stop, window, cx),
                            )
                        })),
                );
        }
        buttons = buttons.child(
            Button::new("proxy-reload")
                .icon(icons::refresh())
                .ghost()
                .small()
                .rounded(theme::RADIUS_BUTTON)
                .tooltip("Check again")
                .loading(self.daemon.loading)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.load_daemon(cx);
                    this.load_logs(cx);
                })),
        );

        let status_line = h_flex()
            .gap(theme::SM)
            .child(widgets::state_dot("settings-proxy-dot", dot, &p))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(word))
            .children((!facts.is_empty()).then(|| {
                div()
                    .text_color(p.dim)
                    .font_features(theme::tabular())
                    .truncate()
                    .child(facts.join(" · "))
            }));

        let mut body: Vec<AnyElement> = vec![
            h_flex()
                .w_full()
                .gap(theme::LG)
                .child(div().flex_1().min_w_0().child(status_line))
                .child(buttons)
                .into_any_element(),
        ];
        if let Some(error) = &error {
            body.push(cli_banner(error, &p));
        }
        let installed = d.as_ref().is_some_and(|d| d.installed);
        let login_busy = matches!(self.busy, Some(Busy::Install | Busy::Uninstall));
        body.push(setting_row(
            "Start Argus when you log in",
            Some(
                "A LaunchAgent starts the proxy at login and starts it again if it stops. Off: the proxy runs only \
                 when you start it."
                    .into(),
            ),
            Switch::new("proxy-login-item")
                .checked(installed)
                .disabled(d.is_none() || any_busy || login_busy)
                .on_click(cx.listener(|this, on: &bool, window, cx| {
                    if *on {
                        this.install(window, cx);
                    } else {
                        this.confirm(
                            window,
                            cx,
                            "Stop starting Argus at login?",
                            "This removes the LaunchAgent. Argus goes on running until you log out. After that, \
                             Codex's model requests fail until you start Argus, unless you disconnect Codex first.",
                            "Remove",
                            |this, window, cx| this.uninstall(window, cx),
                        );
                    }
                }))
                .into_any_element(),
            &p,
        ));
        let mono = |text: String| widgets::mono(text, cx).truncate().into_any_element();
        body.push(widgets::kv_row("Address", mono(base), &p));
        if let Some(d) = &d {
            body.push(widgets::kv_row(
                "LaunchAgent",
                match d.plist.clone().filter(|p| !p.is_empty()) {
                    Some(plist) => mono(plist),
                    None => div().text_color(p.dim).child("not installed").into_any_element(),
                },
                &p,
            ));
            if !d.binary.is_empty() {
                body.push(widgets::kv_row("Program", mono(d.binary.clone()), &p));
            }
            if !d.log.is_empty() {
                body.push(widgets::kv_row("Log file", mono(d.log.clone()), &p));
            }
        }
        body.push(self.log_tail(cx));
        group(None, body, &p)
    }

    fn log_tail(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::palette(cx);
        let mono = theme::mono(cx);
        let header = h_flex()
            .gap(theme::SM)
            .child(
                div()
                    .flex_1()
                    .text_size(theme::CAPTION)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.dim)
                    .child(format!("Log (last {LOG_LINES} lines)")),
            )
            .child(
                Button::new("proxy-log-reload")
                    .icon(icons::refresh())
                    .ghost()
                    .xsmall()
                    .tooltip("Read the log again")
                    .loading(self.logs.loading)
                    .on_click(cx.listener(|this, _, _, cx| this.load_logs(cx))),
            );
        let content: AnyElement = match (&self.logs.value, &self.logs.error) {
            (Some(logs), _) if !logs.lines.is_empty() => div()
                .id("proxy-log")
                .w_full()
                .max_h(px(260.))
                .px(theme::MD)
                .py(px(10.))
                .rounded(theme::RADIUS_ROW)
                .bg(p.muted)
                .font_family(mono)
                .text_size(theme::LABEL)
                .overflow_y_scroll()
                .track_scroll(&self.log_scroll)
                .children(
                    logs.lines
                        .iter()
                        .map(|line| div().child(SharedString::from(line.clone()))),
                )
                .into_any_element(),
            (Some(_), _) => div().text_color(p.dim).child("The log is empty.").into_any_element(),
            (None, Some(_)) => div()
                .text_color(p.dim)
                .child("The log needs the argus command-line tool (see above).")
                .into_any_element(),
            (None, None) => div().text_color(p.dim).child("Reading…").into_any_element(),
        };
        v_flex().gap(theme::SM).child(header).child(content).into_any_element()
    }

    fn codex_group(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::palette(cx);
        let base = self.state.read(cx).client().base();
        let c = self.codex.value.clone();
        let error = self.codex.error.clone();
        let unusable = cli_unusable(error.as_ref());
        let busy = self.busy;
        let any_busy = busy.is_some();
        let mut body: Vec<AnyElement> = Vec::new();

        let (dot, word, detail) = codex_state(c.as_ref(), self.codex.loading);
        let mut buttons = h_flex().gap(theme::SM);
        match codex_offer(c.as_ref()) {
            CodexOffer::Disconnect(text) => {
                buttons = buttons.child(
                    Button::new("codex-disconnect")
                        .label("Disconnect")
                        .small()
                        .rounded(theme::RADIUS_BUTTON)
                        .loading(busy == Some(Busy::Disconnect))
                        .disabled(any_busy || unusable)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.confirm(
                                window,
                                cx,
                                "Disconnect Codex?",
                                text.clone(),
                                "Disconnect",
                                |this, window, cx| this.disconnect_codex(window, cx),
                            )
                        })),
                );
            }
            CodexOffer::Replace(question) => {
                buttons = buttons.child(
                    Button::new("codex-connect-force")
                        .label("Connect anyway")
                        .primary()
                        .small()
                        .rounded(theme::RADIUS_BUTTON)
                        .loading(busy == Some(Busy::Connect))
                        .disabled(any_busy || unusable)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.confirm(
                                window,
                                cx,
                                REPLACE_TITLE,
                                question.clone(),
                                "Replace and connect",
                                |this, window, cx| this.connect_codex(true, window, cx),
                            )
                        })),
                );
            }
            // Argus's own line: nothing of the user's is replaced, so no question.
            CodexOffer::Move => {
                buttons = buttons.child(
                    Button::new("codex-connect-port")
                        .label("Connect")
                        .primary()
                        .small()
                        .rounded(theme::RADIUS_BUTTON)
                        .loading(busy == Some(Busy::Connect))
                        .disabled(any_busy || unusable)
                        .on_click(cx.listener(|this, _, window, cx| this.connect_codex(true, window, cx))),
                );
            }
            CodexOffer::Nothing => {}
            CodexOffer::Connect => {
                buttons = buttons.child(
                    Button::new("codex-connect")
                        .label("Connect")
                        .primary()
                        .small()
                        .rounded(theme::RADIUS_BUTTON)
                        .loading(busy == Some(Busy::Connect))
                        .disabled(any_busy || unusable || c.is_none())
                        .on_click(cx.listener(|this, _, window, cx| this.connect_codex(false, window, cx))),
                );
            }
        }
        buttons = buttons.child(
            Button::new("codex-reload")
                .icon(icons::refresh())
                .ghost()
                .small()
                .rounded(theme::RADIUS_BUTTON)
                .tooltip("Check again")
                .loading(self.codex.loading)
                .on_click(cx.listener(|this, _, _, cx| this.load_codex(cx))),
        );
        body.push(
            h_flex()
                .w_full()
                .gap(theme::LG)
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(theme::SM)
                        .child(widgets::state_dot("settings-codex-dot", dot, &p))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(word))
                        .children((!detail.is_empty()).then(|| div().text_color(p.dim).truncate().child(detail))),
                )
                .child(buttons)
                .into_any_element(),
        );
        if let Some(error) = &error {
            body.push(cli_banner(error, &p));
        }
        if let Some(c) = &c {
            for text in codex_warnings(c) {
                body.push(widgets::text_banner(Tone::Warn, text, &p));
            }
            if let Some(wrap) = &c.wrap {
                let done = self.state.read(cx).status.as_ref().map(|s| wrap_hint(&s.wrapped));
                body.push(setting_row(
                    "Shorten what commands print",
                    Some(done.unwrap_or_else(|| wrap_hint(&Wrapped::default())).into()),
                    Switch::new("codex-wrap")
                        .checked(wrap.on)
                        .disabled(any_busy || unusable || (wrap.blocked.is_some() && !wrap.on))
                        .on_click(cx.listener(|this, on: &bool, window, cx| this.wrap_commands(*on, window, cx)))
                        .into_any_element(),
                    &p,
                ));
                for text in wrap_warnings(c) {
                    body.push(widgets::text_banner(Tone::Warn, text, &p));
                }
            }
            let mono = |text: String| widgets::mono(text, cx).truncate().into_any_element();
            let dash = || div().text_color(p.dim).child(widgets::UNKNOWN).into_any_element();
            if !c.config.is_empty() {
                body.push(widgets::kv_row("Config file", mono(c.config.clone()), &p));
            }
            body.push(widgets::kv_row(
                "Model address",
                c.base_url.clone().filter(|u| !u.is_empty()).map_or_else(dash, mono),
                &p,
            ));
            if let Some(replaced) = c.replaced.clone().filter(|u| !u.is_empty()) {
                body.push(widgets::kv_row("Disconnect puts back", mono(replaced), &p));
            }
            body.push(widgets::kv_row(
                "Graph tools",
                div()
                    .child(if c.mcp {
                        "registered (local_graph)"
                    } else {
                        "not registered"
                    })
                    .into_any_element(),
                &p,
            ));
            body.push(widgets::kv_row(
                "Backup",
                c.backup.clone().filter(|b| !b.is_empty()).map_or_else(dash, mono),
                &p,
            ));
            if !c.lines.is_empty() {
                let lines = c.lines.join("\n");
                body.push(
                    v_flex()
                        .gap(theme::ICON_GAP)
                        .child(
                            h_flex()
                                .gap(theme::SM)
                                .child(sub_heading("The lines Argus writes into config.toml", &p))
                                .child(copy_chip("codex-lines-copy", &lines)),
                        )
                        .child(pre_block(&lines, &p, cx))
                        .into_any_element(),
                );
            }
        }
        // By hand the line would have no effect either, or change nothing.
        if codex_offer(c.as_ref()) != CodexOffer::Nothing {
            body.push(self.connect_by_hand(&base, cx));
        }
        group(None, body, &p)
    }

    /// The web page's "Connect Codex" dialog, verbatim, for the daemon this app talks to.
    fn connect_by_hand(&self, base: &str, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::palette(cx);
        let (snippet, mcp) = connect_snippets(base);
        let intro = rich_text(
            &[
                ("Add this to ".into(), false),
                ("~/.codex/config.toml".into(), true),
                (
                    ". One line: model requests go through this proxy, your ChatGPT or API-key login stays as it is, \
                     and the CLI and the desktop app both read this file. Remove the line to stop."
                        .into(),
                    false,
                ),
            ],
            p.ink,
            cx,
        );
        let optional = rich_text(
            &[
                ("Optional: the graph tools for the agent: ".into(), false),
                (mcp.clone(), true),
            ],
            p.dim,
            cx,
        );
        v_flex()
            .gap(theme::SM)
            .child(sub_heading("Connect by hand", &p))
            .child(div().child(intro))
            .child(
                h_flex()
                    .gap(theme::SM)
                    .items_start()
                    .child(div().flex_1().min_w_0().child(pre_block(&snippet, &p, cx)))
                    .child(copy_chip("codex-snippet-copy", &snippet)),
            )
            .child(
                h_flex()
                    .gap(theme::SM)
                    .child(div().flex_1().min_w_0().child(optional))
                    .child(copy_chip("codex-mcp-copy", &mcp)),
            )
            .into_any_element()
    }

    fn requests_group(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::palette(cx);
        let settings = self.state.read(cx).status.as_ref().map(|s| s.settings.clone());
        let disabled = settings.is_none();
        let settings = settings.unwrap_or_default();
        let flags = Pending::shown(&self.flags, Flags::of(&settings));
        let router = self
            .router
            .as_ref()
            .map(|r| Some(r.value))
            .unwrap_or_else(|| router_index(&settings.router_apply));

        let switch = |id: &'static str, flag: Flag, on: bool, cx: &mut Context<Self>| -> AnyElement {
            Switch::new(id)
                .checked(on)
                .disabled(disabled)
                .on_click(cx.listener(move |this, on: &bool, window, cx| this.set_flag(flag, *on, window, cx)))
                .into_any_element()
        };
        let inject = switch("settings-inject", Flag::Inject, flags.inject_context, cx);
        let enhance = switch("settings-enhance", Flag::Enhance, flags.enhance_prompts, cx);
        let shorten = switch("settings-shorten", Flag::Shorten, flags.shorten_outputs, cx);
        let auto = switch("settings-auto-index", Flag::AutoIndex, flags.auto_index, cx);
        let budget = h_flex()
            .gap(theme::SM)
            .child(NumberInput::new(&self.budget).small().disabled(disabled).w(px(140.)))
            .child(
                Button::new("settings-budget-save")
                    .label("Save")
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .loading(self.budget_saving)
                    .disabled(disabled || self.budget_saving)
                    .on_click(cx.listener(|this, _, window, cx| this.save_budget(window, cx))),
            )
            .into_any_element();
        // An older daemon does not have it.
        let limit = settings.compact_limit.map(|limit| {
            let hint = limit_hint(self.status.as_ref().and_then(|s| s.compaction.as_ref()));
            let select = self.limit_select(Pending::shown(&self.limit, limit), cx);
            setting_row(LIMIT_LABEL, Some(hint.into()), select, &p)
        });
        let tests = Button::new("settings-tests")
            .label("Open Savings")
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .on_click(|_, _, cx| crate::app::open_section(Section::Savings, cx))
            .into_any_element();
        let router_select = RadioGroup::vertical("settings-router-apply")
            .selected_index(router)
            .disabled(disabled)
            .children(ROUTER_OPTIONS.map(|(_, text)| text))
            .on_click(cx.listener(|this, ix: &usize, window, cx| this.choose(&ROUTER, *ix, window, cx)));
        let mut body = vec![
            setting_row(INJECT_LABEL, None, inject, &p),
            setting_row(ENHANCE_LABEL, Some(ENHANCE_HELP.into()), enhance, &p),
            setting_row(SHORTEN_LABEL, None, shorten, &p),
            setting_row(AUTO_INDEX_LABEL, None, auto, &p),
            setting_row(BUDGET_LABEL, None, budget, &p),
        ];
        body.extend(limit);
        body.extend([
            setting_row(TESTS_LABEL, Some(TESTS_HELP.into()), tests, &p),
            v_flex()
                .gap(theme::SM)
                .child(div().child(ROUTER_LABEL))
                .child(div().pl(px(4.)).child(router_select))
                .into_any_element(),
            div()
                .text_size(theme::LABEL)
                .text_color(p.dim)
                .child(ROUTER_HELP)
                .into_any_element(),
        ]);
        group(None, body, &p)
    }

    /// The button that names the compaction limit and opens to the others.
    fn limit_select(&self, current: i64, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        Button::new("settings-compact-limit")
            .label(limit_label(current))
            .dropdown_caret(true)
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .dropdown_menu(move |menu, _, _| {
                limit_choices(current).into_iter().fold(menu, |menu, tokens| {
                    let view = view.clone();
                    menu.item(
                        PopupMenuItem::new(limit_label(tokens))
                            .checked(tokens == current)
                            .on_click(move |_, window, cx| {
                                view.update(cx, |this, cx| this.choose(&LIMIT, tokens, window, cx)).ok();
                            }),
                    )
                })
            })
            .into_any_element()
    }

    fn updates_group(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::palette(cx);
        let (check, version) = {
            let s = self.state.read(cx);
            (s.update.clone(), s.version())
        };
        let current = check
            .as_ref()
            .map(|c| c.current.clone())
            .filter(|c| !c.is_empty())
            .or_else(|| version.map(|v| v.to_string()))
            .unwrap_or_else(|| widgets::UNKNOWN.into());
        let latest = check
            .as_ref()
            .and_then(|c| c.latest.clone())
            .filter(|l| !l.is_empty())
            .unwrap_or_else(|| widgets::UNKNOWN.into());
        let available = check.as_ref().is_some_and(|c| c.available);
        let method = check.as_ref().map(|c| c.method.clone()).unwrap_or_default();
        let can_apply = available && method != "none" && !method.is_empty();
        let (dot, word) = match &check {
            Some(_) if available => (DotState::Finished, format!("Argus {latest} is available")),
            Some(_) => (DotState::Idle, "Argus is up to date".to_string()),
            None => (DotState::Unknown, "Not checked yet".to_string()),
        };
        let how = match method.as_str() {
            "download" => Some(
                "Update now downloads the release, checks its SHA-256, installs it next to the old one and restarts \
                 the proxy; if the new version does not answer, the old one comes back."
                    .to_string(),
            ),
            "source" => Some(format!(
                "Update now checks out the release in {} and runs scripts/install-macos.sh, then restarts the proxy.",
                check
                    .as_ref()
                    .and_then(|c| c.source_dir.clone())
                    .unwrap_or_else(|| "the source folder".into())
            )),
            "none" => Some("This install cannot update itself. Get the new version from the release page.".to_string()),
            _ => None,
        };
        let url = check
            .as_ref()
            .map(|c| c.url.clone())
            .filter(|u| u.starts_with("https://"));
        let busy = self.busy;
        let to = latest.clone();
        let buttons = h_flex()
            .gap(theme::SM)
            .child(
                Button::new("update-check")
                    .label("Check now")
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .loading(self.checking_update)
                    .disabled(self.checking_update)
                    .on_click(cx.listener(|this, _, window, cx| this.check_update(window, cx))),
            )
            .when(can_apply, |row| {
                row.child(
                    Button::new("update-apply")
                        .label("Update now")
                        .primary()
                        .small()
                        .rounded(theme::RADIUS_BUTTON)
                        .loading(busy == Some(Busy::UpdateApply))
                        .disabled(busy.is_some())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.confirm(
                                window,
                                cx,
                                "Update Argus?",
                                update_text(&to),
                                "Update",
                                |this, window, cx| this.apply_update(window, cx),
                            )
                        })),
                )
            })
            .when_some(url, |row, url| {
                row.child(
                    Button::new("update-release-page")
                        .label("Release page")
                        .ghost()
                        .small()
                        .rounded(theme::RADIUS_BUTTON)
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                )
            });
        let mut body = vec![
            h_flex()
                .w_full()
                .gap(theme::LG)
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(theme::SM)
                        .child(widgets::state_dot("settings-update-dot", dot, &p))
                        .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(word)),
                )
                .child(buttons)
                .into_any_element(),
            widgets::kv_row(
                "Installed",
                div().font_features(theme::tabular()).child(current).into_any_element(),
                &p,
            ),
            widgets::kv_row(
                "Latest",
                div().font_features(theme::tabular()).child(latest).into_any_element(),
                &p,
            ),
        ];
        if let Some(how) = how {
            body.push(
                div()
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .child(how)
                    .into_any_element(),
            );
        }
        if let Some(error) = &self.update_error {
            body.push(cli_banner(error, &p));
        }
        group(None, body, &p)
    }

    /// The way back to the page of the first start (`setup.rs`).
    fn setup_group(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::palette(cx);
        let open = Button::new("settings-setup")
            .label("Open")
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .on_click(|_, _, cx| crate::ui::setup::open(cx));
        group(
            None,
            vec![setting_row(
                "Set up Argus",
                Some(
                    "Shows the first steps again: install the engine, connect Codex, shorten what commands print, \
                     connect your AI."
                        .into(),
                ),
                open.into_any_element(),
                &p,
            )],
            &p,
        )
    }

    fn appearance_group(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::palette(cx);
        let current = self.state.read(cx).prefs.appearance;
        let choices = [Appearance::System, Appearance::Light, Appearance::Dark];
        let selected = choices.iter().position(|a| *a == current);
        let state = self.state.clone();
        let choice = parts::segmented(
            "settings-appearance",
            choices.map(|a| a.label().into()).into(),
            selected,
            move |ix, _, cx| {
                if let Some(appearance) = choices.get(ix).copied() {
                    state.update(cx, |s, cx| s.set_appearance(appearance, cx));
                }
            },
        );
        group(
            Some("Look"),
            vec![setting_row("Colours", Some("System follows macOS.".into()), choice, &p)],
            &p,
        )
    }

    fn app_group(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::palette(cx);
        let (base, from_env, panel) = {
            let s = self.state.read(cx);
            (
                s.client().base(),
                std::env::var("ARGUS_DAEMON").is_ok() || std::env::var("LGE_DAEMON").is_ok(),
                s.prefs.panel.clone(),
            )
        };
        let address_hint: SharedString = if from_env {
            format!("Used from the next start of Argus.app. Now {base}, set by ARGUS_DAEMON, which wins.").into()
        } else {
            format!("Used from the next start of Argus.app. Now {base}.").into()
        };
        let address = h_flex()
            .gap(theme::SM)
            .child(Input::new(&self.daemon_url).small().w(px(260.)))
            .child(
                Button::new("settings-daemon-url-save")
                    .label("Save")
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .on_click(cx.listener(|this, _, window, cx| this.save_daemon_url(window, cx))),
            )
            .into_any_element();
        let tool = h_flex()
            .gap(theme::SM)
            .child(Input::new(&self.cli_path).small().w(px(260.)))
            .child(
                Button::new("settings-cli-path-save")
                    .label("Save")
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .on_click(cx.listener(|this, _, window, cx| this.save_cli_path(window, cx))),
            )
            .into_any_element();
        let menu = panel.as_deref() == Some("menu");
        let state = self.state.clone();
        let panel_choice = parts::segmented(
            "settings-panel",
            vec!["Panel".into(), "Menu".into()],
            Some(usize::from(menu)),
            move |ix, _, cx| {
                let value = if ix == 1 { "menu" } else { "popup" };
                state.update(cx, |s, cx| s.update_prefs(|prefs| prefs.panel = Some(value.into()), cx));
            },
        );
        group(
            Some("App"),
            vec![
                setting_row("Proxy address", Some(address_hint), address, &p),
                setting_row(
                    "Command-line tool",
                    Some("Empty: ~/.local/bin/argus, then ~/.local/bin/lge.".into()),
                    tool,
                    &p,
                ),
                setting_row(
                    "Clicking the menu-bar icon opens",
                    Some(
                        "The panel shows the proxy, today's savings and your projects; the menu lists commands.".into(),
                    ),
                    panel_choice,
                    &p,
                ),
            ],
            &p,
        )
    }
}

/// A settings group: its rows on one card. `title` is left out when the page says it already.
pub(crate) fn group(title: Option<&'static str>, body: Vec<AnyElement>, p: &Palette) -> AnyElement {
    let rows = body
        .into_iter()
        .map(|row| {
            div()
                .w_full()
                .px(theme::LG)
                .py(theme::MD)
                .text_size(theme::MESSAGE)
                .child(row)
                .into_any_element()
        })
        .collect();
    v_flex()
        .w_full()
        .flex_none()
        .gap(theme::SM)
        .children(title.map(|title| sub_heading(title, p)))
        .child(parts::card_rows(rows, p))
        .into_any_element()
}

/// Label (and dim hint) on the left, the control on the right.
pub(crate) fn setting_row(
    label: impl Into<SharedString>,
    hint: Option<SharedString>,
    control: AnyElement,
    p: &Palette,
) -> AnyElement {
    h_flex()
        .w_full()
        .min_h(px(28.))
        .gap(theme::LG)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(div().child(label.into()))
                .children(hint.map(|h| div().text_size(theme::CAPTION).text_color(p.dim).child(h))),
        )
        .child(div().flex_none().child(control))
        .into_any_element()
}

fn sub_heading(text: &'static str, p: &Palette) -> AnyElement {
    div()
        .text_size(theme::CAPTION)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.dim)
        .child(text)
        .into_any_element()
}

/// Why a CLI-driven part cannot show: the tool is missing, too old, or the command failed.
fn cli_banner(error: &CliError, p: &Palette) -> AnyElement {
    let tone = if cli_unusable(Some(error)) {
        Tone::Warn
    } else {
        Tone::Bad
    };
    widgets::banner(tone, p)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(theme::LABEL)
                .child(error.to_string()),
        )
        .into_any_element()
}

/// What a page is for, under its title.
fn page_text(page: SettingsPage) -> &'static str {
    match page {
        SettingsPage::Providers => "The models Argus can use, and which one does the work.",
        SettingsPage::Proxy => "The program between Codex and OpenAI.",
        SettingsPage::Codex => "Whether Codex's requests and commands go through Argus.",
        SettingsPage::Review => "The limit of a review, and GitHub.",
        SettingsPage::Tokens => "What Argus may change in a request to save tokens.",
        SettingsPage::Appearance => "How Argus looks and opens.",
        SettingsPage::Updates => "The installed version and the newest one.",
    }
}

fn page_icon(page: SettingsPage) -> Icon {
    match page {
        SettingsPage::Providers => icons::brain(),
        SettingsPage::Proxy => icons::server(),
        SettingsPage::Codex => icons::plug(),
        SettingsPage::Review => icons::pull_request(),
        SettingsPage::Tokens => icons::scissors(),
        SettingsPage::Appearance => icons::palette(),
        SettingsPage::Updates => icons::download(),
    }
}

impl SettingsView {
    /// A page in the window's sidebar.
    fn nav_row(&self, page: SettingsPage, selected: bool, p: &Palette) -> AnyElement {
        let state = self.state.clone();
        SidebarRow::new(page_icon(page), page.label(), selected)
            .build(SharedString::from(format!("settings-{page:?}")), p)
            .h(px(34.))
            .on_click(move |_, _, cx| state.update(cx, |s, cx| s.show_settings_page(page, cx)))
            .into_any_element()
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let page = self.state.read(cx).settings_page;
        let groups = match page {
            SettingsPage::Providers => vec![self.providers.clone().into_any_element()],
            SettingsPage::Proxy => vec![self.proxy_group(cx)],
            SettingsPage::Codex => vec![self.codex_group(cx)],
            SettingsPage::Review => vec![self.review.clone().into_any_element()],
            SettingsPage::Tokens => vec![self.requests_group(cx)],
            SettingsPage::Appearance => vec![self.appearance_group(cx), self.app_group(cx)],
            SettingsPage::Updates => vec![self.updates_group(cx), self.setup_group(cx)],
        };
        let row = |wanted: SettingsPage| self.nav_row(wanted, wanted == page, &p);
        let (last, pages) = SettingsPage::ALL.split_last().expect("there are pages");
        let nav = v_flex()
            .flex_none()
            .w(px(188.))
            .h_full()
            .bg(p.sidebar)
            .text_color(p.sidebar_ink)
            .border_r_1()
            .border_color(p.sidebar_line)
            .child(
                TitleBar::new()
                    .h(theme::TITLEBAR)
                    .bg(gpui::transparent_black())
                    .border_b_0(),
            )
            .child(
                div()
                    .flex_none()
                    .pr(theme::LG)
                    .pt(theme::XS)
                    .pb(theme::LG)
                    .child(parts::sidebar_title("Settings", window)),
            )
            .child(
                v_flex()
                    .flex_1()
                    .px(px(parts::SIDEBAR_EDGE))
                    .gap(px(2.))
                    .children(pages.iter().copied().map(row)),
            )
            .child(
                div()
                    .flex_none()
                    .px(px(parts::SIDEBAR_EDGE))
                    .pb(theme::SM)
                    .child(row(*last)),
            );
        h_flex()
            .size_full()
            .items_start()
            .bg(p.window)
            .text_color(p.ink)
            .text_size(theme::BODY)
            .child(nav)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(
                        v_flex()
                            .flex_none()
                            .px(theme::XXL)
                            .pt(px(20.))
                            .pb(theme::LG)
                            .gap(px(5.))
                            .child(
                                div()
                                    .text_size(theme::TITLE)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(page.label()),
                            )
                            .child(div().text_size(theme::CAPTION).text_color(p.dim).child(page_text(page))),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("settings-scroll-{page:?}")))
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(
                                v_flex()
                                    .w_full()
                                    .px(theme::XXL)
                                    .pb(theme::XXL)
                                    .gap(theme::LG)
                                    .children(groups),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_update_says_what_it_stops() {
        assert_eq!(
            update_text("0.1.1"),
            "Argus 0.1.1 replaces the installed version and the proxy restarts. This pauses Codex's requests for a few \
             seconds and stops the chats, the work on issues and the reviews that run now."
        );
    }

    #[test]
    fn switch_bodies_send_all_four_like_the_page() {
        let flags = Flags {
            inject_context: true,
            enhance_prompts: true,
            shorten_outputs: true,
            auto_index: true,
        }
        .with(Flag::Shorten, false);
        assert_eq!(
            serde_json::to_string(&flags.patch()).unwrap(),
            r#"{"inject_context":true,"enhance_prompts":true,"shorten_outputs":false,"auto_index":true}"#
        );
        // The enhancer's switch, read from the daemon and sent back with the others.
        let settings: Settings =
            serde_json::from_str(r#"{"inject_context":true,"enhance_prompts":false,"auto_index":true}"#).unwrap();
        let read = Flags::of(&settings);
        assert!(!read.enhance_prompts && read.inject_context);
        // A daemon without the key always rewrote: the switch reads on, as on the web page.
        let older: Settings = serde_json::from_str(r#"{"inject_context":true}"#).unwrap();
        assert!(Flags::of(&older).enhance_prompts);
        assert_eq!(
            serde_json::to_string(&read.with(Flag::Enhance, true).patch()).unwrap(),
            r#"{"inject_context":true,"enhance_prompts":true,"shorten_outputs":false,"auto_index":true}"#
        );
        assert!(ENHANCE_HELP.contains("sent as you typed it") && ENHANCE_HELP.contains("keep their text"));
        assert!(
            ENHANCE_HELP.starts_with("Each new request you type goes, word for word, into the template"),
            "says what it does"
        );
        assert_eq!(
            serde_json::to_string(&budget_patch(3000)).unwrap(),
            r#"{"pack_conversation_budget":3000}"#
        );
        assert_eq!(
            serde_json::to_string(&router_patch("low-only")).unwrap(),
            r#"{"router_apply":"low-only"}"#
        );
    }

    #[test]
    fn budget_is_rounded_and_never_negative() {
        assert_eq!(budget_value("3000"), 3000);
        assert_eq!(budget_value(" 1234.5 "), 1235);
        assert_eq!(budget_value("1234.4"), 1234);
        assert_eq!(budget_value("-50"), 0);
        assert_eq!(budget_value("-0.4"), 0);
        assert_eq!(budget_value(""), 0);
        assert_eq!(budget_value("abc"), 0);
        assert_eq!(budget_value("1e3"), 1000);
        assert_eq!(budget_value("inf"), 0);
    }

    #[test]
    fn router_options_match_the_page() {
        assert_eq!(router_index(""), Some(0));
        assert_eq!(router_index("off"), Some(0));
        assert_eq!(router_index("low-only"), Some(1));
        assert_eq!(router_index("low-and-medium"), Some(2));
        assert_eq!(router_index("sideways"), None);
        assert_eq!(ROUTER_OPTIONS[0].1, "off (log the recommendation only)");
        assert_eq!(ROUTER_OPTIONS[1].1, "low only (a change in one file)");
        assert_eq!(ROUTER_OPTIONS[2].1, "low and medium (one service)");
    }

    #[test]
    fn the_limits_offered_name_the_one_that_is_set() {
        assert_eq!(limit_choices(150_000), LIMITS);
        assert_eq!(limit_choices(0), LIMITS);
        // One that was set elsewhere is shown in its place, not lost.
        assert_eq!(limit_choices(180_000), [0, 120_000, 150_000, 180_000, 200_000, 250_000]);
        assert_eq!(limit_label(150_000), "150,000 tokens");
        assert_eq!(limit_label(0), "Leave it to Codex");
        assert_eq!(
            serde_json::to_string(&limit_patch(0)).unwrap(),
            r#"{"compact_limit":0}"#
        );
    }

    #[test]
    fn the_limit_says_what_counts_in_the_daemons_words() {
        let compaction = Compaction {
            text: "`~/.codex/config.toml` says 120,000 tokens, and that wins.".into(),
            ..Default::default()
        };
        assert_eq!(
            limit_hint(Some(&compaction)),
            format!("{LIMIT_HELP} ~/.codex/config.toml says 120,000 tokens, and that wins.")
        );
        assert_eq!(limit_hint(None), LIMIT_HELP);
        // Codex took the limit over: the page draws the new sentence.
        let status = |state: &str| {
            let compaction = Compaction {
                state: state.into(),
                ..Default::default()
            };
            Arc::new(Status {
                compaction: Some(compaction),
                ..Default::default()
            })
        };
        assert_ne!(drawn(Some(&status("waiting"))), drawn(Some(&status("argus"))));
    }

    #[test]
    fn connect_snippets_use_the_app_address() {
        let (line, mcp) = connect_snippets("http://127.0.0.1:8787");
        assert_eq!(line, r#"openai_base_url = "http://127.0.0.1:8787/v1""#);
        assert_eq!(mcp, "codex mcp add local_graph --url http://127.0.0.1:8787/mcp");
    }

    #[test]
    fn cli_arguments() {
        assert_eq!(install_args(None, &[]), ["daemon", "install"]);
        assert_eq!(
            install_args(Some("8890"), &["/w/a".to_string()]),
            ["daemon", "install", "--port", "8890", "--workspace", "/w/a"]
        );
        assert_eq!(connect_args(None, false), ["codex", "connect"]);
        // The usual port is named, too: the CLI could know another one from an earlier start.
        assert_eq!(
            connect_args(Some("8787"), true),
            ["codex", "connect", "--port", "8787", "--force"]
        );
    }

    #[test]
    fn codex_is_connected_only_when_its_requests_go_through_argus() {
        let plain = CodexStatus {
            lines: vec!["openai_base_url = \"http://127.0.0.1:8787/v1\"".into()],
            ..Default::default()
        };
        assert_eq!(codex_state(Some(&plain), false).1, "Not connected");
        assert_eq!(codex_offer(Some(&plain)), CodexOffer::Connect);
        assert_eq!(codex_state(None, true).1, "Checking…");

        let connected = CodexStatus {
            connected: true,
            effective: Some(true),
            ..plain.clone()
        };
        assert_eq!(codex_state(Some(&connected), false).1, "Connected");
        let CodexOffer::Disconnect(text) = codex_offer(Some(&connected)) else {
            panic!("Disconnect is offered");
        };
        assert!(text.contains("straight to OpenAI"), "{text}");

        // connect --force replaced an address: Disconnect says it comes back.
        let replaced = CodexStatus {
            replaced: Some("https://gateway.example.com/v1".into()),
            ..connected.clone()
        };
        let CodexOffer::Disconnect(text) = codex_offer(Some(&replaced)) else {
            panic!("Disconnect is offered");
        };
        assert!(text.contains("puts https://gateway.example.com/v1 back"), "{text}");

        let other = CodexStatus {
            other_url: Some("https://gateway.example.com/v1".into()),
            other_kept: true,
            ..plain.clone()
        };
        assert_eq!(
            codex_offer(Some(&other)),
            CodexOffer::Replace(replace_text("https://gateway.example.com/v1", true))
        );
        assert_eq!(
            codex_state(Some(&other), false).2,
            "Codex sends its model requests to another address."
        );

        // Another provider or a company setting: never "Connected", and nothing to connect.
        let why = "Your company sets Codex's model address to https://gateway.example.com/v1 \
                   (/etc/codex/managed_config.toml), which wins over config.toml, so its requests do not go \
                   through Argus.";
        let blocked = CodexStatus {
            blocked: Some(why.into()),
            effective: Some(false),
            ..other
        };
        assert_eq!(
            codex_state(Some(&blocked), false),
            (DotState::Idle, "Not through Argus", "Connecting would change nothing.")
        );
        assert_eq!(codex_offer(Some(&blocked)), CodexOffer::Nothing);
        let useless = CodexStatus {
            connected: true,
            other_url: None,
            ..blocked
        };
        assert_eq!(codex_state(Some(&useless), false).1, "Not through Argus");
        let CodexOffer::Disconnect(text) = codex_offer(Some(&useless)) else {
            panic!("its line can still be removed");
        };
        assert!(text.contains("no effect now"), "{text}");

        // Another provider whose own address is Argus: connected without Argus's line, and a
        // Connect would only write a line that changes nothing.
        let own = CodexStatus {
            effective: Some(true),
            ..plain.clone()
        };
        assert_eq!(codex_state(Some(&own), false).1, "Connected");
        assert_eq!(codex_offer(Some(&own)), CodexOffer::Nothing);
    }

    #[test]
    fn replacing_promises_the_address_back_only_when_the_cli_keeps_it() {
        let kept = replace_text("https://gateway.example.com/v1", true);
        assert!(
            kept.contains("Disconnecting puts https://gateway.example.com/v1 back."),
            "{kept}"
        );
        // A value over several lines, or a CLI before 0.3.2: only the backup has it.
        let lost = replace_text("https://gateway.example.com/v1", false);
        assert!(!lost.contains("puts"), "{lost}");
        assert!(
            lost.contains("Disconnecting does not put it back: only the backup has it."),
            "{lost}"
        );
        for text in [kept, lost] {
            assert!(text.contains("the company routes Codex's requests itself"), "{text}");
        }
        let gateway = CodexStatus {
            other_url: Some("https://gateway.example.com/v1".into()),
            ..Default::default()
        };
        let CodexOffer::Replace(question) = codex_offer(Some(&gateway)) else {
            panic!("replacing is offered");
        };
        assert!(question.contains("only the backup has it"), "{question}");
    }

    #[test]
    fn argus_line_for_another_port_is_moved_without_a_question() {
        let old_port = CodexStatus {
            other_url: Some("http://127.0.0.1:8787/v1".into()),
            other_argus: true,
            lines: vec!["openai_base_url = \"http://127.0.0.1:8788/v1\"".into()],
            ..Default::default()
        };
        assert_eq!(codex_offer(Some(&old_port)), CodexOffer::Move);
        assert_eq!(
            codex_state(Some(&old_port), false).2,
            "Argus's line is for another port."
        );
        let warnings = codex_warnings(&old_port);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("Argus's line for another port: http://127.0.0.1:8787/v1"));
        assert!(!warnings[0].contains("another address"), "{warnings:?}");
    }

    #[test]
    fn the_codex_page_warns_about_the_graph_tools_in_every_state() {
        let mcp = "Your company allows only the MCP servers it lists (/etc/codex/requirements.toml), and local_graph \
                   is not one of them, so Codex does not use Argus's graph tools.";
        let why = "Codex uses the provider 'acme-gateway' set by your company (/etc/codex/requirements.toml), so its \
                   requests do not go through Argus.";
        let connected = CodexStatus {
            connected: true,
            effective: Some(true),
            mcp_blocked: Some(mcp.into()),
            ..Default::default()
        };
        assert_eq!(codex_warnings(&connected), [mcp]);
        let other = CodexStatus {
            connected: false,
            other_url: Some("https://gateway.example.com/v1".into()),
            ..connected.clone()
        };
        assert_eq!(
            codex_warnings(&other),
            [
                "Codex's config sends model requests to another address: https://gateway.example.com/v1",
                mcp
            ]
        );
        // The reason Codex's requests do not go through Argus comes first, and once.
        let blocked = CodexStatus {
            blocked: Some(why.into()),
            effective: Some(false),
            ..other
        };
        assert_eq!(codex_warnings(&blocked), [why, mcp]);
        let quiet = CodexStatus {
            mcp_blocked: Some(String::new()),
            ..Default::default()
        };
        assert!(codex_warnings(&quiet).is_empty());
    }

    #[test]
    fn the_disconnect_notice_does_not_claim_a_change_that_did_not_happen() {
        let gateway = "https://gateway.example.com/v1";
        let before = CodexStatus {
            connected: true,
            effective: Some(true),
            replaced: Some(gateway.into()),
            ..Default::default()
        };
        let back = CodexStatus {
            other_url: Some(gateway.into()),
            effective: Some(false),
            ..Default::default()
        };
        assert_eq!(
            disconnected_text(Some(&before), &back),
            "Codex is disconnected: its model requests go to https://gateway.example.com/v1 again. A Codex session \
             that is open now still asks Argus: quit it and start Codex again."
        );
        assert_eq!(
            disconnected_text(None, &CodexStatus::default()),
            "Codex is disconnected: its model requests no longer go through Argus, only those of the chats and issues \
             in Argus. A Codex session that is open now still asks Argus: quit it and start Codex again."
        );
        // Another provider or a company setting: the line had no effect, and nothing else changes.
        let blocked = CodexStatus {
            blocked: Some(
                "Codex uses the provider 'acme-gateway' (model_provider in config.toml), so its requests \
                           do not go through Argus."
                    .into(),
            ),
            ..back
        };
        let text = disconnected_text(Some(&before), &blocked);
        assert!(text.contains("It had no effect"), "{text}");
        assert!(
            !text.contains("again") && !text.contains("no longer go through") && !text.contains("open now"),
            "{text}"
        );
        // A provider whose own address is Argus: still through Argus after it.
        let own = CodexStatus {
            effective: Some(true),
            ..Default::default()
        };
        assert!(disconnected_text(Some(&before), &own).contains("It had no effect"));
        // What connecting changes about approval questions, as the engine says it.
        let plain = "Codex is connected: its model requests go through Argus.";
        assert_eq!(connected_text(&own), plain);
        let asks = CodexStatus {
            next: Some("Through Argus, Codex asks you.".into()),
            ..own
        };
        assert_eq!(connected_text(&asks), format!("{plain} Through Argus, Codex asks you."));
    }

    #[test]
    fn the_hook_says_what_it_does_and_goes_with_disconnecting() {
        assert_eq!(wrap_args(true), ["codex", "wrap", "on"]);
        assert_eq!(wrap_args(false), ["codex", "wrap", "off"]);
        let idle = wrap_hint(&Wrapped::default());
        assert!(idle.ends_with("with argus wrap in front."), "{idle}");
        let done = Wrapped {
            commands: 1_200,
            tokens_before: 2_000_000,
            tokens_after: 500_000,
            opened: 9,
        };
        assert_eq!(wrap_hint(&done), format!("{idle} So far 1,200 outputs, 75% smaller."));

        let with = |on| CodexStatus {
            connected: true,
            wrap: Some(cli::WrapStatus {
                on,
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(disconnect_text(&with(true)).ends_with("Codex reads the whole output of its commands."));
        assert!(!disconnect_text(&with(false)).contains("hook"));
    }

    #[test]
    fn what_is_left_to_do_about_the_hook_is_told_once() {
        let some = |text: &str| Some(text.to_string());
        let status = |wrap: cli::WrapStatus, warning: Option<String>| CodexStatus {
            wrap: Some(wrap),
            warning,
            ..Default::default()
        };
        let on = cli::WrapStatus {
            on: true,
            trusted: true,
            ..Default::default()
        };
        assert!(wrap_warnings(&status(on.clone(), None)).is_empty());
        assert!(wrap_warnings(&CodexStatus::default()).is_empty());
        assert!(wrapped_text(true, Some(&on)).contains("gets shorter"));
        assert!(wrapped_text(false, Some(&on)).contains("out of Codex"));

        // Right after it is turned on, the CLI warns of other hooks in the words of the status.
        let waits = cli::WrapStatus {
            trusted: false,
            todo: some("trust it"),
            beside: some("another hook"),
            ..on.clone()
        };
        assert_eq!(
            wrap_warnings(&status(waits.clone(), some("another hook"))),
            ["trust it", "another hook"]
        );
        assert!(wrapped_text(true, Some(&waits)).contains("once you trust it"));

        let blocked = cli::WrapStatus {
            blocked: some("your company"),
            ..on.clone()
        };
        assert_eq!(wrap_warnings(&status(blocked.clone(), None)), ["your company"]);
        assert!(wrapped_text(true, Some(&blocked)).contains("no effect yet"));

        // Disconnecting could not take the hook out.
        assert_eq!(wrap_warnings(&status(on, some("the hook stays"))), ["the hook stays"]);
    }

    #[test]
    fn pending_values_settle_on_a_matching_snapshot() {
        let mut pending = Pending {
            value: 2usize,
            in_flight: true,
            seq: 1,
            misses: 0,
        };
        assert!(pending.keep(0), "kept while the POST is in flight");
        pending.in_flight = false;
        assert!(pending.keep(0), "one stale snapshot may still be on its way");
        assert!(!pending.keep(0), "two snapshots disagree: another client won");
        let mut pending = Pending {
            value: 2usize,
            in_flight: false,
            seq: 1,
            misses: 0,
        };
        assert!(!pending.keep(2));
        assert_eq!(Pending::shown(&Some(pending), 0), 2);
        assert_eq!(Pending::<usize>::shown(&None, 0), 0);
    }

    #[test]
    fn old_cli_is_reported_as_unusable() {
        let old = cli::parse_output(
            "lge daemon status --json",
            false,
            b"",
            b"error: unrecognized subcommand 'daemon'\n\nUsage: lge",
        )
        .unwrap_err();
        assert!(cli_unusable(Some(&old)));
        assert!(old.to_string().contains("too old"));
        assert!(cli_unusable(Some(&CliError::Missing { searched: vec![] })));
        assert!(!cli_unusable(Some(&CliError::Failed {
            command: "x".into(),
            message: "y".into()
        })));
        assert!(!cli_unusable(None));
    }
}
