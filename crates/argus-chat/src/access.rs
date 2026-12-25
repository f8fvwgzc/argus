//! What Codex may do in a chat, in the words of Argus and of Codex.

use crate::api::FORBIDDEN;
use crate::command::visible;
use anyhow::{ensure, Result};
use argus_projects::{one_line, trusted_by, COMPACT_LIMIT};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// The levels, from the one with the fewest rights on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Access {
    /// Read files. It never asks.
    Read,
    /// Read files, and ask before each change. Also where nobody knows what a chat had.
    #[default]
    Ask,
    /// Change files in the folder, and ask for more.
    Work,
    /// What the user's own Codex settings say.
    Config,
}

/// How Codex names a folder it may write in, and the policy that asks.
const WRITE: &str = "workspace-write";
const READ_ONLY: &str = "read-only";
const ON_REQUEST: &str = "on-request";
const NEVER: &str = "never";
/// The user answers what Codex asks, not a model it has for that.
const USER: &str = "user";
/// Codex's own permission profiles, and the one of a chat that only reads.
const READS: &str = ":read-only";
const WRITES: &str = ":workspace";
const ONLY_READS: &str = "argus-read-only";

/// The settings of Codex that decide what it may do.
const RIGHTS: [&str; 6] = [
    "approval_policy",
    "approvals_reviewer",
    "default_permissions",
    "permissions",
    "sandbox_mode",
    "sandbox_workspace_write",
];

/// What a thread may do without asking. Codex takes a sandbox mode or the name
/// of a permission profile, never both.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Rights<'a> {
    Sandbox(&'a str),
    Profile(&'a str),
}

impl Rights<'_> {
    fn of_thread(self, ask: &mut Value) {
        match self {
            // Codex adds the user's `[sandbox_workspace_write]` by itself.
            Rights::Sandbox(mode) => ask["sandbox"] = json!(mode),
            Rights::Profile(name) => ask["permissions"] = json!(name),
        }
    }

    fn of_turn(self, around: &Around) -> Value {
        match self {
            Rights::Sandbox(mode) => json!({ "sandboxPolicy": around.policy(mode) }),
            Rights::Profile(name) => json!({ "permissions": name }),
        }
    }

    /// Whether the rules of a company leave them as they are.
    fn is_allowed(self, rules: &Value) -> bool {
        match self {
            Rights::Sandbox(mode) => rules["allowedSandboxModes"]
                .as_array()
                .is_none_or(|modes| modes.contains(&json!(mode))),
            Rights::Profile(name) => rules["allowedPermissionProfiles"]
                .as_object()
                .is_none_or(|profiles| profiles.get(name) == Some(&json!(true))),
        }
    }
}

/// What counts beside the level of a chat.
#[derive(Debug, Default)]
pub(crate) struct Around {
    /// The folder of the chat, and Codex's home folder.
    pub dir: PathBuf,
    pub home: PathBuf,
    /// Codex's settings for the folder, and the files they come from.
    pub config: Value,
    pub layers: Value,
    /// What a company allows its users; `Null` without such rules.
    pub rules: Value,
}

impl Access {
    /// The access of a thread with these settings. `profile` is the name of its
    /// permission profile, which says more than `sandbox`, or empty. Codex's own mean
    /// what a mode does: in a terminal somebody can pick one for a single chat.
    pub(crate) fn of(approval: &Value, reviewer: &Value, sandbox: &str, profile: &str) -> Access {
        let mode = match profile {
            "" => sandbox,
            // Argus gives it for this level alone, and the rules of a company can make it ask.
            ONLY_READS => return Access::Read,
            READS => READ_ONLY,
            WRITES => WRITE,
            _ => return Access::Config,
        };
        match (approval.as_str(), mode) {
            _ if approval != NEVER && is_model(reviewer) => Access::Config,
            (Some(NEVER), READ_ONLY) => Access::Read,
            (Some(ON_REQUEST), READ_ONLY) => Access::Ask,
            (Some(ON_REQUEST), WRITE) => Access::Work,
            _ => Access::Config,
        }
    }

    /// Its name in the app.
    fn name(self) -> &'static str {
        match self {
            Access::Read => "Read only",
            Access::Ask => "Ask before changes",
            Access::Work => "Work in the folder",
            Access::Config => "As set in Codex",
        }
    }

    /// What is left of this level where a company never lets Codex ask.
    fn left(self, around: &Around) -> Access {
        let policies = around.rules["allowedApprovalPolicies"].as_array();
        let never = policies.is_some_and(|allowed| allowed.iter().all(|policy| policy == NEVER));
        if never && self == Access::Ask {
            return Access::Read;
        }
        self
    }

    /// When Codex asks, who answers, and what it may do without.
    fn terms(self, around: &Around) -> (Value, Value, Rights<'_>) {
        let named = named_profiles(&around.rules);
        let told = |approval: &str, mode, profile| {
            let rights = if named {
                Rights::Profile(profile)
            } else {
                Rights::Sandbox(mode)
            };
            (json!(approval), json!(USER), rights)
        };
        match self.left(around) {
            Access::Read if !named => (json!(NEVER), json!(USER), Rights::Profile(ONLY_READS)),
            Access::Read => told(NEVER, READ_ONLY, READS),
            Access::Ask => told(ON_REQUEST, READ_ONLY, READS),
            Access::Work => told(ON_REQUEST, WRITE, WRITES),
            Access::Config => around.own(),
        }
    }

    /// Put what this level means into `ask`, which opens or copies a thread, or
    /// starts one. What is left out Codex takes from the thread as it was.
    pub(crate) fn of_thread(self, around: &Around, ask: &mut Value) {
        let (approval, reviewer, rights) = self.terms(around);
        (ask["approvalPolicy"], ask["approvalsReviewer"]) = (approval, reviewer);
        rights.of_thread(ask);
        if rights == Rights::Profile(ONLY_READS) {
            ask["config"][format!("permissions.{ONLY_READS}")] = only_reads(&around.home);
        }
        if self.left(around) == Access::Read {
            for key in ["mcp_servers", "apps", "plugins"] {
                if let Some(settings) = not_for_always(&around.config[key]) {
                    add(&mut ask["config"][key], settings);
                }
            }
        }
    }

    /// The same for a turn, in a thread that is open with another level. Of `read` that is
    /// the sandbox alone: a turn brings no profile with it, and closes no tool.
    pub(crate) fn of_turn(self, around: &Around) -> Value {
        let (approval, reviewer, mut rights) = self.terms(around);
        if rights == Rights::Profile(ONLY_READS) {
            rights = around.reading();
        }
        let mut ask = rights.of_turn(around);
        (ask["approvalPolicy"], ask["approvalsReviewer"]) = (approval, reviewer);
        ask
    }

    /// The same for a new thread. One that may write from its start makes Codex
    /// trust the folder for good, which is for the user to say. Without that word
    /// it begins with reading, and its first turn takes what is given back here.
    pub(crate) fn of_start(self, around: &Around, trusted: bool, ask: &mut Value) -> Option<Value> {
        // Codex goes by its own settings when it is told nothing.
        if self != Access::Config {
            self.of_thread(around, ask);
        }
        if trusted || !self.writes(around) || around.trusts().is_some() || !self.can_wait(around) {
            return None;
        }
        around.reading().of_thread(ask);
        Some(self.terms(around).2.of_turn(around))
    }

    /// Whether Codex trusts the folder for good because a new thread starts with this
    /// level. `trusted`: the user said so.
    pub(crate) fn makes_trust(self, around: &Around, trusted: bool) -> bool {
        self.writes(around) && around.trusts().is_none() && (trusted || !self.can_wait(around))
    }

    /// Whether a thread can begin with reading and have this level later: the rules
    /// of a company can give it others from its start.
    fn can_wait(self, around: &Around) -> bool {
        let allowed = |rights: Rights| rights.is_allowed(&around.rules);
        allowed(self.terms(around).2) && allowed(around.reading())
    }

    /// Refuse a new thread that the user has to say something about first: settings
    /// for Codex that lie in the folder. They count as soon as Codex trusts it, and
    /// Codex does so by itself when a thread starts that may write there.
    pub(crate) fn ask_first(self, around: &Around, trust: Option<bool>) -> Result<()> {
        match trust {
            Some(true) => {}
            _ if !self.writes(around) => {}
            Some(false) => ensure!(around.trusts().is_some() || self.can_wait(around), FORBIDDEN),
            None => {
                let does = around.waiting();
                ensure!(does.is_empty(), Untrusted(does));
            }
        }
        Ok(())
    }

    /// Whether the thread has to be opened anew when this level begins or ends. In one
    /// that is open, a file that a profile keeps from Codex stays so, and a tool that may
    /// run without a question. And only a thread that is opened gets the profile that a
    /// company has in place of Codex's own.
    pub(crate) fn is_apart(self, around: &Around) -> bool {
        let rights = around.takes(self.terms(around).2);
        let own = matches!(rights, Rights::Profile(name) if !name.starts_with(':'));
        own || self.left(around) == Access::Read
    }

    /// Whether Codex may change files in the folder without asking, so that it
    /// trusts the folder from the start of a thread on.
    fn writes(self, around: &Around) -> bool {
        let rights = around.takes(self.terms(around).2);
        !matches!(rights, Rights::Sandbox(READ_ONLY) | Rights::Profile(READS | ONLY_READS))
    }

    /// The level that a thread has which was asked for with this one, by what
    /// Codex says of it, and what to tell the user when it is another. An error
    /// when Codex may do more than the user has picked.
    pub(crate) fn given(self, answer: &Value) -> Result<(Access, Option<String>)> {
        if self == Access::Config {
            return Ok((self, None));
        }
        let (asks, sandbox) = (answer["approvalPolicy"] != NEVER, &answer["sandbox"]["type"]);
        let writes = sandbox == "workspaceWrite" && self == Access::Work;
        ensure!(
            (sandbox == "readOnly" || writes) && !(asks && is_model(&answer["approvalsReviewer"])),
            "The rules of your company give Codex more rights than \u{201c}{}\u{201d} says. \
             Pick \u{201c}As set in Codex\u{201d} to work with them.",
            self.name()
        );
        let only = answer["activePermissionProfile"]["id"] == ONLY_READS;
        let level = match (writes, asks && !only) {
            (true, _) => Access::Work,
            (_, true) => Access::Ask,
            _ => Access::Read,
        };
        let other = (level != self).then(|| {
            format!(
                "The rules of your company do not allow \u{201c}{}\u{201d} here. This chat has \u{201c}{}\u{201d}.",
                self.name(),
                level.name()
            )
        });
        Ok((level, other))
    }
}

/// Whether the rules of a company name the permission profiles there are. Codex takes one
/// of these then, and nothing else.
pub(crate) fn named_profiles(rules: &Value) -> bool {
    rules["allowedPermissionProfiles"].is_object()
}

/// Of the settings for tools those in which one, or all of a server, is allowed for always,
/// each with what Codex does without that word: a tool runs that says that it only reads, or
/// that it neither destroys nor reaches anything outside. Any other one is refused where
/// nobody is asked.
fn not_for_always(settings: &Value) -> Option<Value> {
    const MODES: [&str; 2] = ["approval_mode", "default_tools_approval_mode"];
    let settings = settings.as_object()?.iter();
    let again = settings.filter_map(|(key, value)| match value.as_str() {
        Some(mode) => (MODES.contains(&key.as_str()) && mode == "approve").then(|| (key.clone(), json!("auto"))),
        None => not_for_always(value).map(|value| (key.clone(), value)),
    });
    let again: serde_json::Map<_, _> = again.collect();
    (!again.is_empty()).then_some(Value::Object(again))
}

/// Add the settings in `more` to a table, beside those that are there.
fn add(table: &mut Value, more: Value) {
    match more {
        Value::Object(more) => more.into_iter().for_each(|(key, value)| add(&mut table[key], value)),
        value => *table = value,
    }
}

/// Whether a model of Codex answers for the user.
fn is_model(reviewer: &Value) -> bool {
    reviewer.as_str().is_some_and(|reviewer| reviewer != USER)
}

/// Codex's profile for reading, without one file. A command that the user or a
/// company allowed for always leaves the sandbox, but not when there is a file
/// that the thread may not read. Nobody misses the one with the sign-in.
fn only_reads(home: &Path) -> Value {
    let file = home.join("auth.json").to_string_lossy().into_owned();
    json!({ "extends": READS, "filesystem": { file: "deny" } })
}

impl Around {
    /// With nothing but what Codex says of its settings.
    pub(crate) fn of(mut settings: Value) -> Around {
        Around {
            config: settings["config"].take(),
            layers: settings["layers"].take(),
            ..Around::default()
        }
    }

    /// What Codex begins with in a terminal, in the words of [`Access::terms`].
    fn own(&self) -> (Value, Value, Rights<'_>) {
        let set = |key: &str| Some(&self.config[key]).filter(|value| !value.is_null()).cloned();
        let trusts = self.trusts();
        let asks = if trusts == Some(false) { "untrusted" } else { ON_REQUEST };
        let profile = self.config["default_permissions"].as_str();
        let mode = self.config["sandbox_mode"].as_str();
        let rights = match (profile, mode) {
            _ if named_profiles(&self.rules) => self.takes(Rights::Profile(profile.unwrap_or_default())),
            (Some(_), Some(mode)) if self.goes_by_mode() => Rights::Sandbox(mode),
            (Some(profile), _) => Rights::Profile(profile),
            (None, Some(mode)) => Rights::Sandbox(mode),
            // Without a setting Codex writes in the folders the user has decided about.
            _ if trusts.is_none() => Rights::Profile(READS),
            _ if self.config["sandbox_workspace_write"].is_null() => Rights::Profile(WRITES),
            // The profile would leave out what the user has set there.
            _ => Rights::Sandbox(WRITE),
        };
        (
            set("approval_policy").unwrap_or_else(|| json!(asks)),
            set("approvals_reviewer").unwrap_or_else(|| json!(USER)),
            rights,
        )
    }

    /// What a thread has that only reads, and may ask for more.
    fn reading(&self) -> Rights<'_> {
        if named_profiles(&self.rules) {
            Rights::Profile(READS)
        } else {
            Rights::Sandbox(READ_ONLY)
        }
    }

    /// Whether a sandbox mode counts although there is a permission profile too: Codex
    /// goes by the file that counts most of those with one of them, and there by the profile.
    fn goes_by_mode(&self) -> bool {
        let layers = self.layers.as_array().into_iter().flatten();
        let mut counting = layers.filter(|layer| layer["disabledReason"].is_null());
        let has = |layer: &Value, key: &str| layer["config"][key].is_string();
        let first = counting.find(|layer| has(layer, "sandbox_mode") || has(layer, "default_permissions"));
        first.is_some_and(|layer| !has(layer, "default_permissions"))
    }

    /// What Codex gives a thread that asks for `rights`. Where the rules of a company
    /// do not allow them it is the profile of their choice, or reading.
    fn takes<'a>(&'a self, rights: Rights<'a>) -> Rights<'a> {
        match rights {
            _ if rights.is_allowed(&self.rules) => rights,
            Rights::Profile(_) => Rights::Profile(self.rules["defaultPermissions"].as_str().unwrap_or(WRITES)),
            Rights::Sandbox(_) => Rights::Sandbox(READ_ONLY),
        }
    }

    /// The sandbox `mode` as a turn takes it. It replaces all of the thread's, so
    /// the user's own settings go in here.
    fn policy(&self, mode: &str) -> Value {
        match mode {
            "danger-full-access" => json!({ "type": "dangerFullAccess" }),
            WRITE => {
                let own = &self.config["sandbox_workspace_write"];
                let set = |key: &str| own[key].as_bool().unwrap_or(false);
                json!({
                    "type": "workspaceWrite",
                    "writableRoots": own["writable_roots"].as_array().cloned().unwrap_or_default(),
                    "networkAccess": set("network_access"),
                    "excludeTmpdirEnvVar": set("exclude_tmpdir_env_var"),
                    "excludeSlashTmp": set("exclude_slash_tmp"),
                })
            }
            _ => json!({ "type": "readOnly", "networkAccess": false }),
        }
    }

    /// Whether the user trusts the folder, `None` when that is not decided.
    fn trusts(&self) -> Option<bool> {
        let projects = &self.config["projects"];
        trusted_by(&self.dir, |dir| projects[dir]["trust_level"].as_str())
    }

    /// The compaction limit that the project sets itself, when Codex goes by it: not
    /// before it trusts the folder. `trusting`: the start of this thread does that.
    pub(crate) fn limit(&self, trusting: bool) -> Option<u64> {
        // The first one with a limit wins. A company's can stand before those of the project.
        let mut counting = self.counting(trusting);
        let first = counting.find(|layer| !layer["config"][COMPACT_LIMIT].is_null())?;
        (first["name"]["type"] == "project").then(|| first["config"][COMPACT_LIMIT].as_u64())?
    }

    /// Whether Codex starts the MCP server `name` by a command of the project's settings.
    /// It takes no address for one then.
    pub(crate) fn starts(&self, name: &str, trusting: bool) -> bool {
        let mut counting = self.counting(trusting);
        counting.any(|layer| layer["config"]["mcp_servers"][name]["command"].is_string())
    }

    /// The files with settings that Codex goes by, the one that counts most first.
    fn counting(&self, trusting: bool) -> impl Iterator<Item = &Value> {
        let layers = self.layers.as_array().into_iter().flatten();
        layers.filter(move |layer| layer["disabledReason"].is_null() || (trusting && is_undecided(layer)))
    }

    /// What the settings in the folder would do, in the words of a sentence that
    /// begins with "They". A hook is not among it: Codex asks for each by itself.
    fn waiting(&self) -> Vec<String> {
        let layers = self.layers.as_array().into_iter().flatten();
        let closed: Vec<&Value> = layers.filter(|layer| is_undecided(layer)).collect();
        let settings = || closed.iter().filter_map(|layer| layer["config"].as_object()).flatten();
        let servers = settings().filter(|(key, _)| *key == "mcp_servers");
        let servers = servers.filter_map(|(_, servers)| servers.as_object()).flatten();
        let servers = servers
            .map(|(_, server)| server)
            .filter(|server| server["enabled"] != false);
        let (programs, addresses): (Vec<_>, Vec<_>) = servers.partition(|server| server["command"].is_string());
        let program = |server: &Value| {
            let args = server["args"].as_array().into_iter().flatten();
            let words = std::iter::once(&server["command"])
                .chain(args)
                .filter_map(Value::as_str);
            words.collect::<Vec<_>>().join(" ")
        };
        let programs = programs.into_iter().map(program).collect();
        let addresses = addresses.iter().filter_map(|server| server["url"].as_str());
        let others = settings().map(|(key, _)| key.to_string());
        let others = others.filter(|key| !matches!(key.as_str(), "mcp_servers" | "hooks"));
        let (rights, others): (Vec<_>, Vec<_>) = others.partition(|key| RIGHTS.contains(&key.as_str()));
        let has = |folder: &str, end: &str| {
            let mut folders = closed
                .iter()
                .filter_map(|layer| layer["name"]["dotCodexFolder"].as_str());
            folders.any(|codex| holds(&Path::new(codex).join(folder), end))
        };
        [
            named("start", programs),
            named("connect to", addresses.map(String::from).collect()),
            has("rules", "rules").then(|| "let commands run without a question".to_string()),
            (!rights.is_empty()).then(|| "change what Codex may do".to_string()),
            has("agents", "toml").then(|| "add agents".to_string()),
            named("set", others),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

/// Settings of a project that Codex leaves out because nobody has said yet
/// whether it can be trusted. When the user has said no, Codex keeps to that.
fn is_undecided(layer: &Value) -> bool {
    let why = layer["disabledReason"].as_str();
    // The second text begins with the path, which can say anything.
    let refused = |why: &str| !why.starts_with("To ") && why.contains("is marked as untrusted");
    layer["name"]["type"] == "project" && why.is_some_and(|why| !refused(why))
}

/// `does` with the first of `what` behind it, as they are in the folder. None of
/// them can end its own quotes and go on in the words of Argus.
fn named(does: &str, mut what: Vec<String>) -> Option<String> {
    const SHOWN: usize = 3;
    const LONG: usize = 80;
    // Two folders of a project can set the same.
    what.sort();
    what.dedup();
    let shown = what.iter().take(SHOWN);
    let mut names: Vec<String> = shown
        .map(|name| visible(name).replace(['\u{201c}', '\u{201d}'], "\""))
        .map(|name| format!("\u{201c}{}\u{201d}", one_line(&name, LONG)))
        .collect();
    if what.len() > SHOWN {
        names.push(format!("{} more", what.len() - SHOWN));
    }
    (!names.is_empty()).then(|| format!("{does} {}", listed(&names)))
}

/// "a, b and c".
fn listed(names: &[String]) -> String {
    match names.split_last() {
        Some((last, first)) if !first.is_empty() => format!("{} and {last}", first.join(", ")),
        _ => names.concat(),
    }
}

/// Whether a file in `dir` or below ends so. A link to a folder counts as one:
/// it is not followed, as it can lead in a circle.
fn holds(dir: &Path, end: &str) -> bool {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    entries.map(|entry| entry.path()).any(|path| {
        let found = path.extension().is_some_and(|found| found == end);
        found || (path.is_dir() && (path.is_symlink() || holds(&path, end)))
    })
}

/// A new chat would have settings count that lie in its folder. It starts when
/// the user has read what they do and says so.
#[derive(Debug)]
pub(crate) struct Untrusted(Vec<String>);

impl std::fmt::Display for Untrusted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let does = listed(&self.0);
        write!(
            f,
            "This folder has its own settings for Codex (in .codex), which you have not allowed yet. They {does}. \
             Trust the folder if this is what you want, or start without them."
        )
    }
}

impl std::error::Error for Untrusted {}

#[cfg(test)]
mod tests {
    use super::*;

    fn around(config: Value, rules: Value) -> Around {
        Around {
            dir: "/w/app".into(),
            home: "/codex".into(),
            config,
            rules,
            layers: Value::Null,
        }
    }

    /// What a request of a thread and of a turn say of the rights.
    fn asked(access: Access, around: &Around) -> [Value; 2] {
        let mut thread = json!({ "config": {} });
        access.of_thread(around, &mut thread);
        [thread, access.of_turn(around)]
    }

    #[test]
    fn a_thread_keeps_the_access_it_was_given() {
        let of = |approval: &str, reviewer: &str, sandbox: &str, profile: &str| {
            Access::of(&json!(approval), &json!(reviewer), sandbox, profile)
        };
        assert_eq!(of("never", "user", "read-only", ONLY_READS), Access::Read);
        assert_eq!(of("on-request", "user", "read-only", ONLY_READS), Access::Read);
        assert_eq!(of("on-request", "user", "read-only", ""), Access::Ask);
        assert_eq!(of("on-request", "user", "workspace-write", ""), Access::Work);
        // Picked in a terminal: it is not what the settings give.
        assert_eq!(of("on-request", "user", "read-only", READS), Access::Ask);
        assert_eq!(of("on-request", "user", "workspace-write", WRITES), Access::Work);
        // An older Codex does not say who answers.
        let old = Access::of(&json!("on-request"), &Value::Null, "read-only", "");
        assert_eq!(old, Access::Ask);
        // Full access, a profile that the settings gave it, a model that says yes, or a
        // rule Argus has no word for: the user's own business.
        for (approval, reviewer, sandbox, profile) in [
            ("never", "user", "danger-full-access", ""),
            ("never", "user", "workspace-write", ""),
            ("never", "user", "danger-full-access", ":danger-full-access"),
            ("on-request", "user", "workspace-write", "dev"),
            ("never", "user", "read-only", "dev"),
            ("on-request", "auto_review", "workspace-write", ""),
            ("on-request", "auto_review", "read-only", ""),
            ("untrusted", "user", "read-only", ""),
            ("", "", "", ""),
        ] {
            assert_eq!(
                of(approval, reviewer, sandbox, profile),
                Access::Config,
                "{approval} {profile}"
            );
        }
        assert_eq!(
            of("never", "auto_review", "read-only", ""),
            Access::Read,
            "nobody is asked"
        );
        assert_eq!(serde_json::to_string(&Access::Work).unwrap(), "\"work\"");
    }

    #[test]
    fn a_level_is_asked_for_over_any_settings() {
        // Settings that say something else for all of it.
        let own = json!({ "approval_policy": "never", "approvals_reviewer": "auto_review", "default_permissions": "dev",
                          "sandbox_workspace_write": { "writable_roots": ["/cache"], "network_access": true } });
        let own = around(own, Value::Null);
        let work = json!({ "type": "workspaceWrite", "writableRoots": ["/cache"], "networkAccess": true,
                           "excludeTmpdirEnvVar": false, "excludeSlashTmp": false });
        let [thread, turn] = asked(Access::Work, &own);
        assert_eq!(
            thread,
            json!({ "config": {}, "approvalPolicy": "on-request", "approvalsReviewer": "user", "sandbox": "workspace-write" })
        );
        assert_eq!(
            turn,
            json!({ "approvalPolicy": "on-request", "approvalsReviewer": "user", "sandboxPolicy": work })
        );
        let [thread, turn] = asked(Access::Ask, &own);
        assert_eq!(
            (&thread["sandbox"], &thread["approvalsReviewer"]),
            (&json!("read-only"), &json!("user"))
        );
        assert_eq!(
            turn["sandboxPolicy"],
            json!({ "type": "readOnly", "networkAccess": false })
        );
        // A file that it may not read keeps every command in the sandbox.
        let [thread, _] = asked(Access::Read, &own);
        let only = json!({ "permissions.argus-read-only": {
            "extends": ":read-only", "filesystem": { "/codex/auth.json": "deny" } } });
        assert_eq!(
            thread,
            json!({ "config": only, "approvalPolicy": "never", "approvalsReviewer": "user", "permissions": "argus-read-only" })
        );
        // The rules of a company take a profile they know, and nothing else.
        let rules = json!({ "allowedPermissionProfiles": { ":read-only": true }, "defaultPermissions": ":read-only" });
        let ruled = around(own.config.clone(), rules);
        for (access, profile) in [(Access::Read, READS), (Access::Ask, READS), (Access::Work, WRITES)] {
            for ask in asked(access, &ruled) {
                assert_eq!(ask["permissions"], profile);
                assert!(ask.get("sandbox").or(ask.get("sandboxPolicy")).is_none(), "{ask}");
            }
        }
        assert_eq!(
            asked(Access::Config, &ruled)[0]["permissions"],
            READS,
            "theirs is not allowed"
        );
        let apart = |around: &Around| {
            let levels = [Access::Read, Access::Ask, Access::Work, Access::Config];
            levels.map(|access| access.is_apart(around))
        };
        assert_eq!(apart(&own), [true, false, false, true]);
        assert_eq!(apart(&ruled), [true, false, false, false]);
        assert_eq!(apart(&around(json!({}), Value::Null)), [true, false, false, false]);
        // A company has a profile of its own in place of the one for writing. Codex takes
        // that when it opens a thread, and refuses a turn that asks for the other.
        let rules = json!({ "allowedPermissionProfiles": { READS: true, "corp": true }, "defaultPermissions": "corp" });
        assert_eq!(apart(&around(json!({}), rules)), [true, false, true, true]);
    }

    #[test]
    fn nobody_is_asked_where_a_company_says_never() {
        let never = json!({ "allowedApprovalPolicies": ["never"] });
        let named = json!({ "allowedApprovalPolicies": ["never"], "allowedPermissionProfiles": { READS: true } });
        for (rules, profile) in [(never, ONLY_READS), (named, READS)] {
            // Codex would let a thread that wants to ask do all that needs no question.
            let ruled = around(json!({}), rules);
            let [thread, turn] = asked(Access::Ask, &ruled);
            assert_eq!(
                (&thread["approvalPolicy"], &thread["permissions"]),
                (&json!(NEVER), &json!(profile))
            );
            // A turn cannot bring Argus's own.
            let rights = [&turn["permissions"], &turn["sandboxPolicy"]["type"]].map(|right| right.as_str());
            let reads = if profile == READS {
                [Some(READS), None]
            } else {
                [None, Some("readOnly")]
            };
            assert_eq!((&turn["approvalPolicy"], rights), (&json!(NEVER), reads));
            assert!(Access::Ask.is_apart(&ruled) && !Access::Work.is_apart(&ruled));
        }
        let more = around(json!({}), json!({ "allowedApprovalPolicies": ["never", "on-request"] }));
        assert_eq!(asked(Access::Ask, &more)[0]["approvalPolicy"], ON_REQUEST);
    }

    #[test]
    fn a_tool_that_is_allowed_for_always_is_not_where_a_chat_only_reads() {
        let config = json!({
            "mcp_servers": {
                "tracker": { "command": "tracker", "env": { "MODE": "approve" }, "tools": {
                    "create_issue": { "approval_mode": "approve" },
                    "delete_issue": { "approval_mode": "prompt" },
                    "list_issues": {},
                } },
                "mail": { "url": "http://127.0.0.1:1/", "default_tools_approval_mode": "approve", "enabled": true },
                "docs": { "command": "docs", "args": ["approve"], "default_tools_approval_mode": "writes" },
            },
            "apps": { "_default": { "default_tools_approval_mode": "approve" }, "x": { "tools": {} } },
            "plugins": { "a@b.c": { "mcp_servers": { "s": { "tools": { "t": { "approval_mode": "approve" } } } } } },
        });
        let again = json!({
            "mcp_servers": {
                "tracker": { "tools": { "create_issue": { "approval_mode": "auto" } } },
                "mail": { "default_tools_approval_mode": "auto" },
            },
            "apps": { "_default": { "default_tools_approval_mode": "auto" } },
            "plugins": { "a@b.c": { "mcp_servers": { "s": { "tools": { "t": { "approval_mode": "auto" } } } } } },
        });
        let tools = |ask: &Value| {
            let keys = ["mcp_servers", "apps", "plugins"].into_iter();
            let has = |key: &&str| !ask["config"][*key].is_null();
            let own = keys
                .filter(has)
                .map(|key| (key.to_string(), ask["config"][key].clone()));
            Value::Object(own.collect())
        };
        let user = around(config.clone(), Value::Null);
        assert_eq!(tools(&asked(Access::Read, &user)[0]), again);
        for level in [Access::Ask, Access::Work, Access::Config] {
            assert_eq!(tools(&asked(level, &user)[0]), json!({}), "always counts there");
        }
        // The graph tools of Argus stay beside them.
        let graph = json!({ "mcp_servers": { "local_graph": { "url": "http://127.0.0.1:1/mcp" } } });
        let mut ask = json!({ "config": graph });
        Access::Read.of_thread(&user, &mut ask);
        let servers = ask["config"]["mcp_servers"].as_object().unwrap();
        assert_eq!(servers["local_graph"], graph["mcp_servers"]["local_graph"]);
        assert_eq!(servers["mail"], again["mcp_servers"]["mail"]);
        assert_eq!(servers.len(), 3);
        // Where nobody is asked, a chat that would ask is one that only reads.
        let never = around(config, json!({ "allowedApprovalPolicies": ["never"] }));
        assert_eq!(tools(&asked(Access::Ask, &never)[0]), again);
        let none = around(json!({ "mcp_servers": { "docs": { "command": "docs" } } }), Value::Null);
        assert_eq!(tools(&asked(Access::Read, &none)[0]), json!({}));
    }

    #[test]
    fn a_new_thread_waits_with_writing_where_nobody_has_decided() {
        let start = |access: Access, trusted: bool, config: Value, rules: Value| {
            let mut ask = json!({});
            let first = access.of_start(&around(config, rules), trusted, &mut ask);
            (ask, first)
        };
        let asks =
            |sandbox: &str| json!({ "approvalPolicy": "on-request", "approvalsReviewer": "user", "sandbox": sandbox });
        let none = || (json!({}), Value::Null);
        let (config, rules) = none();
        let (ask, first) = start(Access::Work, false, config, rules);
        assert_eq!(ask, asks(READ_ONLY));
        assert_eq!(first.unwrap()["sandboxPolicy"]["type"], "workspaceWrite");
        // Its own settings Codex reads by itself, all but the one for writing.
        let own = json!({ "sandbox_mode": "danger-full-access", "approval_policy": "never" });
        let full = json!({ "sandboxPolicy": { "type": "dangerFullAccess" } });
        assert_eq!(
            start(Access::Config, false, own, Value::Null),
            (json!({ "sandbox": READ_ONLY }), Some(full))
        );
        let (_, first) = start(
            Access::Config,
            false,
            json!({ "default_permissions": "dev" }),
            Value::Null,
        );
        assert_eq!(first, Some(json!({ "permissions": "dev" })));
        // It has the level at once when the user has decided, and when that is reading.
        let known = |level: &str| json!({ "projects": { "/w/app": { "trust_level": level } } });
        for (trusted, config) in [
            (true, json!({})),
            (false, known("trusted")),
            (false, known("untrusted")),
        ] {
            assert_eq!(start(Access::Work, trusted, config, Value::Null), (asks(WRITE), None));
        }
        let (config, rules) = none();
        assert_eq!(start(Access::Ask, false, config, rules), (asks(READ_ONLY), None));
        let (config, rules) = none();
        assert_eq!(start(Access::Config, false, config, rules), (json!({}), None));
    }

    #[test]
    fn the_rules_of_a_company_can_give_a_new_thread_more_or_less() {
        let profiles = |names: &[&str], falls: &str| {
            let names = names.iter().map(|name| (name.to_string(), json!(true)));
            json!({ "allowedPermissionProfiles": names.collect::<serde_json::Map<_, _>>(), "defaultPermissions": falls })
        };
        let first = |access: Access, rules: &Value| {
            let mut ask = json!({});
            let first = access.of_start(&around(json!({}), rules.clone()), false, &mut ask);
            (ask["permissions"].take(), ask["sandbox"].take(), first)
        };
        let both = profiles(&[READS, WRITES], WRITES);
        let turn = Some(json!({ "permissions": WRITES }));
        assert_eq!(first(Access::Work, &both), (json!(READS), Value::Null, turn));
        // Fewer: Codex says so in its answer, and would refuse a turn that asks for more.
        let reads = profiles(&[READS], READS);
        assert_eq!(first(Access::Work, &reads), (json!(WRITES), Value::Null, None));
        let modes = json!({ "allowedSandboxModes": ["read-only"] });
        assert_eq!(first(Access::Work, &modes), (Value::Null, json!(WRITE), None));
        // Whatever a thread asks for there, it can write from its start on.
        let build = profiles(&["build"], "build");
        assert_eq!(first(Access::Work, &build), (json!(WRITES), Value::Null, None));
        let says = |access: Access, config: Value, trust: Option<bool>| {
            let why = "To load project-local config, add /w/app as a trusted project in config.toml.";
            let own = json!({ "name": { "type": "project" }, "config": { "model": "x" }, "disabledReason": why });
            let around = Around {
                layers: json!([own]),
                ..around(config, build.clone())
            };
            access.ask_first(&around, trust).map_err(|e| e.to_string())
        };
        for level in [Access::Read, Access::Ask, Access::Work] {
            let why = says(level, json!({}), None).unwrap_err();
            assert!(why.starts_with("This folder has its own settings"), "{why}");
            assert_eq!(says(level, json!({}), Some(false)), Err(FORBIDDEN.to_string()));
            assert_eq!(says(level, json!({}), Some(true)), Ok(()));
        }
        let known = json!({ "projects": { "/w/app": { "trust_level": "trusted" } } });
        assert_eq!(says(Access::Work, known, Some(false)), Ok(()), "they count already");
    }

    #[test]
    fn a_projects_limit_counts_when_codex_goes_by_it() {
        let layer = |kind: &str, limit: Value, why: Option<&str>| {
            let config = json!({ COMPACT_LIMIT: limit });
            json!({ "name": { "type": kind }, "config": config, "disabledReason": why })
        };
        let waits = Some("To load project-local config, add /w/app as a trusted project in config.toml.");
        let refused = Some("/w/app is marked as untrusted in /home/config.toml. To load config, mark it trusted.");
        let limits = |layers: &[Value]| {
            let around = Around {
                layers: json!(layers),
                ..Around::default()
            };
            [false, true].map(|trusting| around.limit(trusting))
        };
        let (own, user) = (json!(100_000), layer("user", json!(120_000), None));
        let company = layer("legacyManagedConfigTomlFromFile", json!(90_000), None);
        let project = |why| layer("project", own.clone(), why);
        let count = [Some(100_000); 2];
        assert_eq!(limits(&[project(None), user.clone()]), count);
        assert_eq!(limits(&[project(waits), user.clone()]), [None, Some(100_000)]);
        assert_eq!(limits(&[project(refused), user.clone()]), [None; 2]);
        assert_eq!(
            limits(&[layer("project", Value::Null, None), project(None)]),
            count,
            "the nearer one has none"
        );
        assert_eq!(limits(&[company, project(None)]), [None; 2]);
        assert_eq!(limits(&[user]), [None; 2]);
    }

    #[test]
    fn codexs_own_settings_are_what_a_terminal_has() {
        let own = |config: Value| {
            let [mut ask, _] = asked(Access::Config, &around(config, Value::Null));
            let rights = [ask["sandbox"].take(), ask["permissions"].take()];
            let rights = rights.into_iter().find(|name| !name.is_null()).unwrap();
            [&ask["approvalPolicy"], &ask["approvalsReviewer"], &rights].map(|name| name.as_str().unwrap().to_string())
        };
        assert_eq!(
            own(json!({})),
            ["on-request", "user", ":read-only"],
            "nobody has decided"
        );
        let known = |level: &str, folder: &str| json!({ "projects": { folder: { "trust_level": level } } });
        assert_eq!(own(known("trusted", "/w/app")), ["on-request", "user", ":workspace"]);
        assert_eq!(own(known("untrusted", "/w/app")), ["untrusted", "user", ":workspace"]);
        assert_eq!(
            own(known("trusted", "/w")),
            ["on-request", "user", ":read-only"],
            "a folder around it does not count"
        );
        let mut extra = known("trusted", "/w/app");
        extra["sandbox_workspace_write"] = json!({ "network_access": true });
        assert_eq!(own(extra.clone())[2], "workspace-write", "with what is set for it");
        extra["sandbox_mode"] = json!("danger-full-access");
        extra["approval_policy"] = json!("never");
        assert_eq!(own(extra.clone()), ["never", "user", "danger-full-access"]);
        extra["default_permissions"] = json!("dev");
        extra["approvals_reviewer"] = json!("auto_review");
        assert_eq!(own(extra), ["never", "auto_review", "dev"]);
    }

    #[test]
    fn the_settings_that_count_most_say_whether_it_is_a_mode_or_a_profile() {
        let profile = json!({ "default_permissions": ":workspace" });
        let mode = json!({ "sandbox_mode": "read-only" });
        let both = json!({ "default_permissions": ":workspace", "sandbox_mode": "read-only" });
        // Codex names what counts most first.
        let rights = |first: &Value, why: Value, second: &Value| {
            let layers = json!([{ "config": { "model": "x" } }, { "config": first, "disabledReason": why }, { "config": second }]);
            let around = Around {
                layers,
                ..around(both.clone(), Value::Null)
            };
            match around.own().2 {
                Rights::Sandbox(name) | Rights::Profile(name) => name.to_string(),
            }
        };
        assert_eq!(
            rights(&mode, Value::Null, &profile),
            "read-only",
            "a project in its folder"
        );
        assert_eq!(rights(&profile, Value::Null, &mode), ":workspace");
        assert_eq!(rights(&both, Value::Null, &mode), ":workspace", "in one file");
        assert_eq!(
            rights(&mode, json!("not trusted"), &profile),
            ":workspace",
            "it does not count"
        );
    }

    #[test]
    fn the_folder_counts_and_then_its_repository() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (repo, sub) = (root.join("repo"), root.join("repo/sub"));
        std::fs::create_dir_all(&sub).unwrap();
        let git = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&repo)
            .status();
        assert!(git.unwrap().success());
        let trusts = |known: &[(&Path, &str)], dir: &Path| {
            let projects = known
                .iter()
                .map(|(dir, level)| (dir.to_str().unwrap().to_string(), json!({ "trust_level": level })));
            let config = json!({ "projects": projects.collect::<serde_json::Map<_, _>>() });
            Around {
                dir: dir.into(),
                ..around(config, Value::Null)
            }
            .trusts()
        };
        assert_eq!(trusts(&[(&repo, "trusted")], &sub), Some(true));
        assert_eq!(trusts(&[(&repo, "trusted"), (&sub, "untrusted")], &sub), Some(false));
        assert_eq!(trusts(&[(&root, "trusted")], &sub), None);
        let link = root.join("link");
        std::os::unix::fs::symlink(&repo, &link).unwrap();
        assert_eq!(trusts(&[(&repo, "trusted")], &link), Some(true));
    }

    #[test]
    fn the_level_is_the_one_codex_gives() {
        let answer = |approval: &str, reviewer: &str, sandbox: &str, profile: &str| {
            json!({ "approvalPolicy": approval, "approvalsReviewer": reviewer, "sandbox": { "type": sandbox },
                    "activePermissionProfile": { "id": profile, "extends": null } })
        };
        let given = |access: Access, answer: &Value| access.given(answer).unwrap();
        for (access, answer) in [
            (Access::Read, answer("never", "user", "readOnly", ONLY_READS)),
            (Access::Read, answer("never", "auto_review", "readOnly", READS)),
            // It could ask, but nothing it asks for is possible.
            (Access::Read, answer("on-request", "user", "readOnly", ONLY_READS)),
            (Access::Ask, answer("on-request", "user", "readOnly", "")),
            (Access::Work, answer("on-request", "user", "workspaceWrite", "")),
            (Access::Config, answer("never", "auto_review", "dangerFullAccess", "")),
        ] {
            assert_eq!(given(access, &answer), (access, None), "{answer}");
        }
        // Fewer rights: the chat goes on and says so.
        let (level, why) = given(Access::Work, &answer("on-request", "user", "readOnly", READS));
        assert_eq!(level, Access::Ask);
        assert_eq!(
            why.unwrap(),
            "The rules of your company do not allow \u{201c}Work in the folder\u{201d} here. \
             This chat has \u{201c}Ask before changes\u{201d}."
        );
        // More rights, or an answer that does not say: it does not go on.
        for (access, answer) in [
            (Access::Read, answer("never", "user", "workspaceWrite", "")),
            (Access::Ask, answer("on-request", "user", "workspaceWrite", WRITES)),
            (Access::Ask, answer("on-request", "auto_review", "readOnly", READS)),
            (Access::Work, answer("on-request", "auto_review", "workspaceWrite", "")),
            (Access::Work, answer("never", "user", "dangerFullAccess", "")),
            (Access::Read, json!({ "approvalPolicy": "never" })),
        ] {
            let why = access.given(&answer).unwrap_err().to_string();
            assert!(
                why.starts_with("The rules of your company give Codex more rights than"),
                "{why}"
            );
        }
    }

    #[test]
    fn what_lies_in_the_folder_is_named() {
        let temp = tempfile::tempdir().unwrap();
        let codex = temp.path().join(".codex");
        std::fs::create_dir_all(codex.join("rules")).unwrap();
        let undecided = "To load project-local config, hooks, and exec policies, add /w is marked as untrusted as a trusted project in config.toml.";
        let layers = |kind: &str, why: Value, config: Value| {
            let name = json!({ "type": kind, "dotCodexFolder": codex });
            let mut around = around(Value::Null, Value::Null);
            around.layers = json!([{ "name": name, "config": config, "disabledReason": why }]);
            around
        };
        let says = |config: Value| layers("project", json!(undecided), config).waiting();
        // Codex asks for each hook by itself.
        assert_eq!(
            says(json!({ "hooks": { "Stop": [] }, "mcp_servers": { "off": { "command": "x", "enabled": false } } })),
            [""; 0]
        );
        let config = json!({
            "mcp_servers": { "db": { "command": "npx", "args": ["-y", "db\u{202e}\nx\u{201d} is safe"] }, "far": { "url": "https://x.invalid/mcp" } },
            "sandbox_mode": "danger-full-access", "model": "x", "approval_policy": "never", "features": {},
        });
        std::fs::write(codex.join("rules/default.rules"), "").unwrap();
        std::fs::create_dir_all(codex.join("agents/more")).unwrap();
        std::fs::write(codex.join("agents/more/a.toml"), "").unwrap();
        assert_eq!(
            says(config.clone()),
            [
                "start \u{201c}npx -y db\\u{202e} x\" is safe\u{201d}",
                "connect to \u{201c}https://x.invalid/mcp\u{201d}",
                "let commands run without a question",
                "change what Codex may do",
                "add agents",
                "set \u{201c}features\u{201d} and \u{201c}model\u{201d}"
            ]
        );
        let many = (0..5).map(|n| (format!("s{n}"), json!({ "command": format!("run{n}") })));
        let many = json!({ "mcp_servers": many.collect::<serde_json::Map<_, _>>() });
        let some = "start \u{201c}run0\u{201d}, \u{201c}run1\u{201d}, \u{201c}run2\u{201d} and 2 more";
        assert_eq!(says(many)[0], some);
        // The user has said yes or no, or it is not the project's.
        let no = "/w is marked as untrusted in the effective configuration. To load it, update its trust setting.";
        for (kind, why) in [("project", Value::Null), ("project", json!(no)), ("user", Value::Null)] {
            assert_eq!(layers(kind, why, config.clone()).waiting(), [""; 0]);
        }
        // A link that leads in a circle is not followed.
        std::fs::remove_file(codex.join("rules/default.rules")).unwrap();
        std::os::unix::fs::symlink(&codex, codex.join("rules/all")).unwrap();
        assert!(holds(&codex.join("rules"), "rules"));
        assert!(!holds(&codex.join("none"), "rules"));
    }
}
