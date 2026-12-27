//! Codex's server for this daemon: when it starts, from what, and what it says of
//! itself. There is one. It starts when somebody looks at the chats, and again
//! when the installed Codex or what Argus sets for it has changed and no chat
//! needs it. A lock of this file is never held while Codex is asked something.

use crate::access::Access;
use crate::server::{Failure, Listener, Server, Start};
use crate::thread::Names;
use crate::{lock, Host, Shared};
use anyhow::{bail, ensure, Result};
use argus_core::process::output;
use argus_core::programs::{identity, is_starter};
use argus_core::terminal;
use argus_projects::COMPACT_LIMIT;
use serde::Serialize;
use serde_json::{json, Value};
use std::ops::Deref;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// The oldest Codex these chats were made for and tried with.
const OLDEST: [u64; 3] = [0, 160, 0];
/// How long it may take to start. It answers within a second, but a Codex with a new
/// database first reads all of its sessions into it, which takes minutes with many. One
/// that is ended in the middle of that keeps every other from starting for a quarter of
/// an hour, the one in a terminal too.
const START: Duration = Duration::from_secs(20 * 60);
/// From here on whoever looks is told why it takes so long.
const SLOW: Duration = Duration::from_secs(8);
/// How long it may take to answer what is asked of it then.
const ASK: Duration = Duration::from_secs(8);
/// How long a caller waits for a start.
const WAIT: Duration = Duration::from_secs(25);
/// After a start that failed, and while nobody is signed in, it is not started
/// again for this long just because somebody looks.
const REST: Duration = Duration::from_secs(30);
/// What it says of itself is asked again after this long.
const FRESH: Duration = Duration::from_secs(60);
/// The longest [`Shared::close`] takes.
const CLOSE: Duration = Duration::from_millis(4_500);

const NOT_INSTALLED: &str =
    "Codex is not installed. Install the Codex CLI with `npm install -g @openai/codex`, then come back here.";
const NOT_SIGNED_IN: &str = "Codex is not signed in. Run `codex login` in a terminal.";
const SLOW_START: &str =
    "Codex takes long to start. After an update it can read all of its past sessions first, which takes minutes with many.";
const UPDATED: &str = "Codex was updated. The chats use the new version when the running work is over.";
const READS_SESSIONS: &str = "Another Codex reads all past sessions right now, or was stopped while it did. No other one starts before that is done, or for 15 minutes. Argus tries again by itself.";
/// Newer versions of Codex know this rule. A company can have it where Argus cannot read it.
const PROVIDERS: &str =
    "Your company decides which model providers Codex may use, so its requests do not go through Argus.";
const NOT_TRUSTED: &str = "Codex does not use Argus's command wrapper yet. Start `codex` in a terminal. When it asks \"Hooks need review\", choose Review hooks, then PreToolUse, then the hook with the command `argus hook codex`, and press `t`. When it does not ask, type `/hooks`.";

/// What a server is started from. Another one is needed when any of it changes.
#[derive(Debug, Clone, PartialEq)]
struct From {
    start: Start,
    /// Not among the settings the server gets: those would win over a project's own
    /// limit. Each thread is told it, as it is opened.
    limit: Vec<(String, Value)>,
    file: Option<(u64, i64)>,
}

/// Which file it is in which Codex keeps who is signed in. Nothing here reads
/// what is in it.
fn sign_in(host: &dyn Host) -> Option<(u64, i64)> {
    identity(&host.codex_home().join("auth.json"))
}

impl From {
    /// `None` when Codex is not installed.
    fn now(host: &dyn Host) -> Option<From> {
        let program = host.codex()?;
        let home = host.codex_home();
        // Codex names a folder it is told in another way than its own.
        let usual = std::env::home_dir().is_some_and(|dir| dir.join(".codex") == home);
        let options = host.codex_options().into_iter();
        let (limit, mut options): (Vec<_>, Vec<_>) = options.partition(|(key, _)| key == COMPACT_LIMIT);
        // Newer versions of Codex take only the keys of a list of their own here. These two are in it.
        // Without this one Codex keeps a thread for a minute after it was let go.
        options.push(("thread_unload_delay_secs".to_string(), json!(0)));
        Some(From {
            file: identity(&program),
            limit,
            start: Start {
                program,
                key: argus_projects::provider_key(&home),
                home: (!usual).then_some(home),
                dir: host.data_dir(),
                options,
            },
        })
    }
}

impl From {
    /// Whether only the program is another one, as after an update of Codex. That can wait for
    /// what is lost with a server. What the user sets counts at once.
    fn is_updated(&self, old: &From) -> bool {
        let told = |from: &From| {
            let Start { home, options, key, .. } = from.start.clone();
            (from.limit.clone(), home, options, key)
        };
        self != old && told(self) == told(old)
    }
}

/// What `GET chat` says of Codex.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub(crate) struct About {
    pub path: String,
    pub version: String,
    pub ready: bool,
    pub signed_in: bool,
    /// The plan, or "API key". Never who it is.
    pub account: String,
    /// What to do about it, in one sentence.
    pub error: String,
    /// Why it is not ready yet, when it takes longer than usual, or why it is still
    /// the one before an update.
    pub note: &'static str,
}

/// Whether Codex runs its commands through Argus.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct Wrap {
    /// `on`, `untrusted`, `off` or `unknown`.
    pub state: &'static str,
    pub text: &'static str,
}

impl Default for Wrap {
    fn default() -> Wrap {
        Wrap {
            state: "unknown",
            text: "",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct Model {
    pub id: String,
    pub name: String,
    pub description: String,
    pub efforts: Vec<Effort>,
    pub effort: String,
    pub default: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct Effort {
    pub id: String,
    pub text: String,
}

/// What Codex's settings say; empty where they say nothing.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub(crate) struct Defaults {
    pub model: String,
    pub effort: String,
    pub access: String,
    /// They have no sandbox.
    pub full_access: bool,
}

/// What is known of Codex, for whoever asks: it is never waited for.
#[derive(Debug, Clone, Default)]
pub(crate) struct Facts {
    pub codex: About,
    pub wrap: Wrap,
    pub models: Vec<Model>,
    pub defaults: Defaults,
    pub names: Arc<Names>,
    /// Why its requests do not go through Argus, when only Codex itself knows.
    pub elsewhere: Option<&'static str>,
}

#[derive(Default)]
pub(crate) struct Codex {
    desk: Mutex<Desk>,
    /// A start is over, or nobody uses the server any more.
    turned: Condvar,
    /// The number of the newest server. What an older one still says does not count.
    newest: AtomicU64,
}

#[derive(Default)]
struct Desk {
    from: Option<From>,
    /// The one that runs, or that is being started.
    server: Option<Arc<Server>>,
    /// The file with the sign-in when it was started. Codex reads it only then.
    sign_in: Option<(u64, i64)>,
    /// Whether somebody finds out where Codex is.
    looking: bool,
    /// Since when it is being started.
    starting: Option<Instant>,
    /// When the last start was over.
    tried: Option<Instant>,
    /// A variable that its settings name was not set. Codex does not get it any
    /// more while it runs.
    lacks: bool,
    /// The version that a program which only starts Codex named, when the server was
    /// started again for it.
    renewed_for: String,
    facts: Facts,
    /// When the facts were last asked for, and whether that goes on.
    asked: Option<Instant>,
    asking: bool,
    /// Requests that use the server right now.
    users: usize,
    closed: bool,
}

impl Desk {
    /// Whether `server` is the one that is used now.
    fn is(&self, server: &Arc<Server>) -> bool {
        self.starting.is_none() && self.server.as_ref().is_some_and(|kept| Arc::ptr_eq(kept, server))
    }
}

/// What the server is asked for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Why {
    /// Only to look. When it did not start just now, that is the answer.
    Look,
    /// The user wants something done.
    Act,
    /// Somebody may have signed in since it was started.
    SignIn,
}

/// Codex's server for one request: it is not replaced meanwhile.
pub(crate) struct Lease {
    shared: Arc<Shared>,
    server: Arc<Server>,
}

impl Deref for Lease {
    type Target = Server;

    fn deref(&self) -> &Server {
        &self.server
    }
}

impl Lease {
    /// The server for what goes on after the request. It may be replaced meanwhile.
    pub(crate) fn kept(&self) -> Arc<Server> {
        self.server.clone()
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        lock(&self.shared.codex.desk).users -= 1;
        self.shared.codex.turned.notify_all();
    }
}

impl Codex {
    pub(crate) fn facts(&self) -> Facts {
        let desk = lock(&self.desk);
        let mut facts = desk.facts.clone();
        if desk.starting.is_some_and(|since| since.elapsed() >= SLOW) {
            facts.codex.note = SLOW_START;
        }
        facts
    }

    pub(crate) fn names(&self) -> Arc<Names> {
        lock(&self.desk).facts.names.clone()
    }

    /// Whether the server with this number is the one that counts.
    pub(crate) fn counts(&self, number: u64) -> bool {
        self.newest.load(Ordering::SeqCst) == number
    }

    /// The account changed, or a hook: ask again as soon as somebody looks.
    pub(crate) fn forget(&self) {
        lock(&self.desk).asked = None;
    }

    /// A turn failed for a variable that Codex does not have. The user sets it and
    /// sends the message again.
    pub(crate) fn lacks_variable(&self) {
        terminal::forget();
        lock(&self.desk).lacks = true;
    }

    /// The server is gone by itself. Whoever starts it finds that out too, and
    /// says why.
    pub(crate) fn lost(&self, server: &Arc<Server>) {
        let mut desk = lock(&self.desk);
        if desk.is(server) {
            desk.server = None;
            desk.facts.codex.ready = false;
            desk.facts.codex.error = stopped(server);
        }
    }
}

fn stopped(server: &Server) -> String {
    if server.has_hung() {
        return "Codex did not answer any more, so Argus ended it. It is started again with your next message."
            .to_string();
    }
    const ENDED: &str = "Codex ended unexpectedly. It is started again with your next message.";
    match server.last_error().as_str() {
        "" => ENDED.to_string(),
        // Not always the reason.
        line => format!("{ENDED} The last line of its log: {line}"),
    }
}

impl Shared {
    /// Codex's server, started when there is none. An error says what to do.
    pub(crate) fn server(self: &Arc<Shared>, host: &Arc<dyn Host>, why: Why) -> Result<Lease> {
        let (from, sign_in) = (From::now(&**host), sign_in(&**host));
        let until = Instant::now() + WAIT;
        let mut desk = lock(&self.codex.desk);
        let mut anew = why == Why::SignIn || (why == Why::Act && desk.lacks);
        let mut started = false;
        loop {
            ensure!(!desk.closed, "Argus is about to end");
            let left = until.saturating_duration_since(Instant::now());
            // Another account, or only a new token, which Codex writes there by itself.
            // So nobody who only looks starts it again for that, and no command ends.
            let other = why != Why::Look && desk.sign_in != sign_in;
            // The requests of others are short.
            if desk.starting.is_some() || ((anew || other) && desk.users > 0 && !left.is_zero() && !self.busy(!anew)) {
                ensure!(!left.is_zero(), "Codex is still starting. Try again in a moment.");
                let waited = self.codex.turned.wait_timeout(desk, left);
                desk = waited.unwrap_or_else(|e| e.into_inner()).0;
                continue;
            }
            if started && desk.server.is_none() {
                bail!(desk.facts.codex.error.clone());
            }
            let same = from.is_none() || (desk.from == from && !other);
            let updated = desk.from.as_ref().zip(from.as_ref());
            let updated = updated.is_some_and(|(old, new)| new.is_updated(old));
            if let Some(server) = desk.server.clone() {
                // Without a sign-in no chat goes on: then a command is no reason to wait. And
                // nothing waits for another account.
                let waits = updated && !anew && !other && self.holds();
                if (same && !anew) || desk.users > 0 || self.busy(!anew) || waits {
                    desk.users += 1;
                    return Ok(Lease {
                        shared: self.clone(),
                        server,
                    });
                }
            }
            let Some(from) = from.clone() else {
                bail!(NOT_INSTALLED);
            };
            let rested = desk.tried.is_none_or(|at| at.elapsed() >= REST);
            if why == Why::Look && desk.server.is_none() && same && !rested {
                bail!(desk.facts.codex.error.clone());
            }
            anew = false;
            (desk.starting, desk.sign_in) = (Some(Instant::now()), sign_in);
            // On a thread of its own: a new version of Codex can take minutes for its first
            // start, and who asked for it waits no longer than all others.
            started = true;
            let shared = self.clone();
            std::thread::spawn(move || shared.start(from));
        }
    }

    /// Somebody looks at the chats: start Codex's server when that makes sense,
    /// or ask it again how it is. Nothing here is waited for, except the user's shell once a
    /// minute while there is no Codex.
    pub(crate) fn wake(self: &Arc<Shared>, host: &Arc<dyn Host>) {
        if terminal::is_heard() {
            return self.wake_as(host, From::now(&**host));
        }
        // Where Codex is, the user's shell may have to say. Some take seconds to start.
        if !std::mem::replace(&mut lock(&self.codex.desk).looking, true) {
            let (shared, host) = (self.clone(), host.clone());
            std::thread::spawn(move || {
                let from = From::now(&*host);
                lock(&shared.codex.desk).looking = false;
                shared.wake_as(&host, from);
            });
        }
    }

    fn wake_as(self: &Arc<Shared>, host: &Arc<dyn Host>, from: Option<From>) {
        let mut desk = lock(&self.codex.desk);
        if desk.closed || desk.starting.is_some() {
            return;
        }
        let Some(from) = from else {
            if desk.server.is_none() {
                desk.facts.codex = About {
                    error: NOT_INSTALLED.to_string(),
                    ..About::default()
                };
                desk.from = None;
            }
            return;
        };
        let same = desk.from.as_ref() == Some(&from);
        let updated = desk.from.as_ref().is_some_and(|old| from.is_updated(old));
        let rested = desk.tried.is_none_or(|at| at.elapsed() >= REST);
        let start = match desk.server.is_some() {
            false => !same || rested,
            true => {
                // It does not notice when somebody signs in.
                let changed = !same && !(updated && self.holds());
                let useful = changed || (rested && !desk.facts.codex.signed_in);
                useful && desk.users == 0 && !self.busy(true)
            }
        };
        let waits = desk.server.is_some() && updated && !start;
        desk.facts.codex.note = if waits { UPDATED } else { "" };
        let shared = self.clone();
        if start {
            (desk.starting, desk.sign_in) = (Some(Instant::now()), sign_in(&**host));
            desk.facts.codex.path = from.start.program.to_string_lossy().into_owned();
            std::thread::spawn(move || shared.start(from));
        } else if desk.server.is_some() && !desk.asking && desk.asked.is_none_or(|at| at.elapsed() >= FRESH) {
            desk.asking = true;
            let (server, known) = (desk.server.clone(), desk.facts.clone());
            // Not a user of the server: it may be replaced in the middle of this.
            std::thread::spawn(move || {
                let Some(server) = server else { return };
                let facts = ask_facts(&server, &from.start.dir, known);
                shared.keep(&server, facts);
                shared.ask_account(&server);
                if is_starter(&from.start.program) {
                    shared.compare(&server, version_of(&from.start));
                }
            });
        }
    }

    /// `version` is what a program that only starts Codex says now. When the server is of
    /// another one, Codex was updated, which that file does not show.
    fn compare(&self, server: &Arc<Server>, version: String) {
        let mut desk = lock(&self.codex.desk);
        let is_new = ![&desk.facts.codex.version, &desk.renewed_for, ""].contains(&&*version);
        if desk.is(server) && is_new {
            if let Some(from) = &mut desk.from {
                // As if the file were another one.
                from.file = None;
            }
            // Once: such a program can say another version than it starts.
            desk.renewed_for = version;
        }
    }

    /// Start a server in place of the one there is. Whoever calls it has set
    /// `starting`, so there is only one at a time.
    fn start(self: &Arc<Shared>, from: From) {
        let old = {
            let mut desk = lock(&self.codex.desk);
            desk.facts.codex.ready = false;
            desk.server.take()
        };
        if let Some(old) = old {
            self.codex.newest.fetch_add(1, Ordering::SeqCst);
            old.end();
            self.all_closed();
        }
        let launched = self.launch(&from);
        let mut desk = lock(&self.codex.desk);
        desk.starting = None;
        desk.tried = Some(Instant::now());
        // One that ends later is found by `lost`.
        let launched = launched.and_then(|(server, facts)| match server.is_gone() {
            true => Err((facts.codex.version, stopped(&server))),
            false => Ok((server, facts)),
        });
        match launched {
            Ok((server, facts)) => {
                desk.facts = facts;
                desk.asked = Some(Instant::now());
                let shared = self.clone();
                // It asks ChatGPT, which can take long or fail.
                std::thread::spawn(move || shared.ask_account(&server));
            }
            Err((version, error)) => {
                desk.server = None;
                desk.facts.codex = About {
                    path: from.start.program.to_string_lossy().into_owned(),
                    version,
                    error,
                    ..About::default()
                };
            }
        }
        desk.from = Some(from);
        self.codex.turned.notify_all();
    }

    /// A server that is ready, with what it says of itself; else its version and
    /// what to do.
    fn launch(self: &Arc<Shared>, from: &From) -> Result<(Arc<Server>, Facts), (String, String)> {
        let program = &from.start.program;
        let number = self.codex.newest.fetch_add(1, Ordering::SeqCst) + 1;
        let ears: Arc<dyn Listener> = Arc::new(crate::Ears {
            shared: self.clone(),
            number,
        });
        let terminal = terminal::variables();
        let server = Server::start(&from.start, terminal.as_ref(), ears).map_err(|e| {
            (
                String::new(),
                format!("Codex could not be started ({}): {e}.", program.display()),
            )
        })?;
        {
            let mut desk = lock(&self.codex.desk);
            if desk.closed {
                drop(desk);
                server.end();
                return Err((String::new(), "Argus is about to end".to_string()));
            }
            // Registered at once, so that closing finds it.
            desk.server = Some(server.clone());
            desk.lacks = false;
        }
        let hello = json!({ "clientInfo": { "name": "argus", "title": "Argus", "version": env!("CARGO_PKG_VERSION") },
                    // To end the command of a turn that is stopped, and to hear of
                    // everything a command asks for beside what it runs.
                    "capabilities": { "experimentalApi": true } });
        let hello = match server.ask("initialize", hello, START) {
            Ok(hello) => hello,
            Err(failure) => {
                server.end();
                let version = version_of(&from.start);
                let why = match (too_old(&version, program), server.last_error().as_str(), failure) {
                    (Some(why), ..) => why,
                    (None, "", Failure::Late) => "Codex did not start in time. Try again.".to_string(),
                    (None, "", failure) => format!("Codex did not start. {failure}"),
                    (None, line, _) if line.contains("state db backfill") => READS_SESSIONS.to_string(),
                    (None, line, _) => format!("Codex did not start: {line}"),
                };
                return Err((version, why));
            }
        };
        // "argus/0.160.0 (Mac OS …) …"
        let agent = hello["userAgent"].as_str().unwrap_or("");
        let version = agent.split_once('/').map_or("", |(_, rest)| rest);
        let version = version.split_whitespace().next().unwrap_or("").to_string();
        if let Some(why) = too_old(&version, program) {
            server.end();
            return Err((version, why));
        }
        server.tell("initialized");
        let known = Facts {
            codex: About {
                path: program.to_string_lossy().into_owned(),
                version,
                ready: true,
                // Until it says otherwise.
                signed_in: true,
                ..About::default()
            },
            ..Facts::default()
        };
        let facts = ask_facts(&server, &from.start.dir, known);
        Shared::keep_tidy(self, &server, number);
        Ok((server, facts))
    }

    /// Take over what `server` said of itself.
    fn keep(&self, server: &Arc<Server>, facts: Facts) {
        let mut desk = lock(&self.codex.desk);
        desk.asking = false;
        if desk.is(server) {
            desk.asked = Some(Instant::now());
            desk.facts = facts;
        }
    }

    fn ask_account(&self, server: &Arc<Server>) {
        let Ok(answer) = server.ask("account/read", json!({ "refreshToken": false }), ASK) else {
            return;
        };
        let account = account(&answer["account"]);
        let mut desk = lock(&self.codex.desk);
        if desk.is(server) && desk.facts.codex.signed_in && !account.is_empty() {
            desk.facts.codex.account = account;
        }
    }

    /// End Codex's server and with it every turn, within 4.5 s, and start none
    /// any more.
    pub(crate) fn close(&self) {
        let server = {
            let mut desk = lock(&self.codex.desk);
            desk.closed = true;
            desk.facts.codex.ready = false;
            desk.server.take()
        };
        self.codex.newest.fetch_add(1, Ordering::SeqCst);
        self.codex.turned.notify_all();
        if let Some(server) = server {
            server.end_within(CLOSE);
        }
    }
}

/// Ask for what is shown of Codex. What it does not answer stays as in `known`.
fn ask_facts(server: &Server, dir: &Path, known: Facts) -> Facts {
    let ask = |method: &str, params: Value| server.ask(method, params, ASK).ok();
    let mut facts = known;
    // Without the token: Argus has no use for it.
    let auth = ask("getAuthStatus", json!({ "includeToken": false, "refreshToken": false }));
    if let Some(auth) = auth {
        let method = auth["authMethod"].as_str();
        let codex = &mut facts.codex;
        codex.signed_in = method.is_some() || auth["requiresOpenaiAuth"] == false;
        codex.error = if codex.signed_in { "" } else { NOT_SIGNED_IN }.to_string();
        // The plan, when it is known, says more.
        if !codex.signed_in || codex.account.is_empty() {
            codex.account = match method {
                Some("apikey") => "API key",
                Some(method) if method.starts_with("chatgpt") => "ChatGPT",
                _ => "",
            }
            .to_string();
        }
    }
    if let Some(config) = ask("config/read", json!({ "includeLayers": false })) {
        facts.defaults = defaults(&config["config"]);
    }
    if let Some(list) = ask("model/list", json!({ "limit": 100, "includeHidden": false })) {
        facts.models = models(&list["data"]);
        let names = facts.models.iter().map(|model| (model.id.clone(), model.name.clone()));
        facts.names = Arc::new(names.collect());
    }
    if let Some(rules) = ask("configRequirements/read", Value::Null) {
        let providers = &rules["requirements"]["allowedModelProviders"];
        facts.elsewhere = (!providers.is_null()).then_some(PROVIDERS);
    }
    facts.wrap = match ask("hooks/list", json!({ "cwds": [dir] })) {
        Some(list) => wrap(&list["data"]),
        None => Wrap::default(),
    };
    facts
}

/// The plan of an account, never its e-mail address.
fn account(account: &Value) -> String {
    let plan = account["planType"].as_str().unwrap_or("");
    let name = [
        ("free", "ChatGPT Free"),
        ("go", "ChatGPT Go"),
        ("plus", "ChatGPT Plus"),
        ("pro", "ChatGPT Pro"),
        ("team", "ChatGPT Business"),
        ("business", "ChatGPT Business"),
        ("self_serve_business", "ChatGPT Business"),
        ("ent", "ChatGPT Enterprise"),
        ("edu", "ChatGPT Edu"),
    ];
    match account["type"].as_str() {
        Some("apiKey") => "API key",
        Some("amazonBedrock") => "Amazon Bedrock",
        Some("chatgpt") => {
            let named = name.iter().find(|(start, _)| plan.starts_with(start));
            named.map_or("ChatGPT", |(_, name)| name)
        }
        _ => "",
    }
    .to_string()
}

fn defaults(config: &Value) -> Defaults {
    let text = |key: &str| config[key].as_str().unwrap_or("").to_string();
    let (approval, reviewer) = (&config["approval_policy"], &config["approvals_reviewer"]);
    let (sandbox, profile) = (text("sandbox_mode"), text("default_permissions"));
    let access = match approval.is_null() && reviewer.is_null() && sandbox.is_empty() && profile.is_empty() {
        true => String::new(),
        false => {
            let usual = json!("on-request");
            let approval = if approval.is_null() { &usual } else { approval };
            // Which of a mode and a profile counts, only Codex says. Not even its own profile is a
            // level: `[sandbox_workspace_write]` does not count there.
            let access = match profile.as_str() {
                "" => Access::of(approval, reviewer, &sandbox, ""),
                _ => Access::Config,
            };
            json!(access).as_str().unwrap_or("").to_string()
        }
    };
    Defaults {
        model: text("model"),
        effort: text("model_reasoning_effort"),
        access,
        full_access: sandbox == "danger-full-access" || profile == ":danger-full-access",
    }
}

fn models(list: &Value) -> Vec<Model> {
    let shown = list.as_array().into_iter().flatten();
    let shown = shown.filter(|model| model["hidden"] != true);
    let text = |model: &Value, key: &str| model[key].as_str().unwrap_or("").to_string();
    shown
        .map(|model| Model {
            id: text(model, "model"),
            name: text(model, "displayName"),
            description: text(model, "description"),
            efforts: model["supportedReasoningEfforts"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|effort| Effort {
                    id: text(effort, "reasoningEffort"),
                    text: text(effort, "description"),
                })
                .collect(),
            effort: text(model, "defaultReasoningEffort"),
            default: model["isDefault"] == true,
        })
        .collect()
}

/// What Codex does with Argus's hook, of all the hooks it knows.
fn wrap(list: &Value) -> Wrap {
    let folders = list.as_array().into_iter().flatten();
    let hooks = folders.flat_map(|folder| folder["hooks"].as_array().into_iter().flatten());
    // Another program has a `hook codex` too.
    let ours = |hook: &&Value| {
        let command = hook["command"].as_str().unwrap_or("");
        command.contains("argus") && command.contains("hook codex")
    };
    let states = hooks.filter(ours).map(|hook| {
        let trusted = matches!(hook["trustStatus"].as_str(), Some("trusted" | "managed"));
        match (hook["enabled"] != false, trusted) {
            (true, true) => 2,
            (true, false) => 1,
            (false, _) => 0,
        }
    });
    let (state, text) = match states.max() {
        Some(2) => ("on", ""),
        Some(1) => ("untrusted", NOT_TRUSTED),
        _ => (
            "off",
            "Codex gets the output of its commands in full: Argus's command wrapper is off.",
        ),
    };
    Wrap { state, text }
}

/// The version `codex --version` prints ("codex-cli 0.160.0"), empty when it does not.
fn version_of(Start { program, dir, .. }: &Start) -> String {
    let mut command = std::process::Command::new(program);
    terminal::start_in(terminal::variables().as_ref(), &mut command, program);
    command.arg("--version").current_dir(dir);
    let said = output(command, Duration::from_secs(5)).map(|said| said.stdout);
    let said = said.unwrap_or_default();
    said.split_whitespace().last().unwrap_or("").to_string()
}

/// What to say of a Codex that is older than chats need. There can be another one, which is
/// the one that an update reaches.
fn too_old(version: &str, program: &Path) -> Option<String> {
    let mut parts = version.split(['.', '-']).map(|part| part.parse::<u64>());
    let mut next = || parts.next()?.ok();
    let numbers = [next()?, next()?, next().unwrap_or(0)];
    (numbers < OLDEST).then(|| {
        format!(
            "Codex {version} is too old for chats, they need 0.160.0 or newer. Update it with `npm install -g \
             @openai/codex@latest`. Argus uses the one at {}.",
            program.display()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::Test;

    fn running(test: &Test) -> Arc<Server> {
        lock(&test.chats.shared.codex.desk).server.clone().unwrap()
    }

    #[test]
    fn a_server_that_hangs_is_ended_and_the_next_message_starts_another() {
        let test = Test::new();
        let other = test.start("hello");
        test.state(&other, "idle");
        let (id, server) = (test.start("hang"), running(&test));
        let chat = test.until(&id, |chat| {
            server.end_if_hung(Duration::from_millis(50));
            chat["thread"]["state"] == "failed"
        });
        let why = "Codex did not answer any more, so Argus ended it. Send a message to go on.";
        assert_eq!(chat["thread"]["error"], why);
        assert_eq!(test.get(&format!("chat/{other}"))["thread"]["state"], "idle");
        let codex = &test.get("chat")["codex"];
        let why = "Codex did not answer any more, so Argus ended it. It is started again with your next message.";
        assert_eq!((&codex["ready"], &codex["error"]), (&json!(false), &json!(why)));
        test.post(&format!("chat/{id}/send"), json!({ "text": "hello again" }));
        assert_eq!(test.state(&id, "idle")["thread"]["error"], "");
        assert_eq!(test.starts(), 2);
    }

    #[test]
    fn a_chat_says_when_its_agents_were_ended() {
        let test = Test::new();
        let other = test.start("hello");
        test.state(&other, "idle");
        // Its own turn is over, and an agent still asks something.
        let id = test.start("team, look");
        test.state(&id, "waiting");
        running(&test).end();
        let chat = test.state(&id, "failed");
        let last = chat["items"].as_array().unwrap().last().unwrap();
        let why = "Codex ended unexpectedly. Send a message to go on.";
        assert_eq!((&last["kind"], &last["text"]), (&json!("error"), &json!(why)));
        assert_eq!(chat["questions"], json!([]));
        assert_eq!(test.get(&format!("chat/{other}"))["thread"]["state"], "idle");
    }

    #[test]
    fn an_old_codex_is_told_from_a_new_one() {
        for (version, old) in [
            ("0.160.0", false),
            ("0.160.1-alpha.3", false),
            ("0.161", false),
            ("1.0.0", false),
            ("0.159.9", true),
            ("0.99.0", true),
            ("", false),
            ("dev", false),
        ] {
            let why = too_old(version, Path::new("/opt/codex"));
            assert_eq!(why.is_some(), old, "{version}");
            assert!(why.is_none_or(|why| why.ends_with(" /opt/codex.")));
        }
    }

    #[test]
    fn an_update_behind_a_program_that_starts_codex_is_noticed() {
        let test = Test::new();
        test.behind_a_starter("");
        let asked = || test.read("versions").lines().count();
        // As after a minute each time, until the program was asked `times` more.
        let look = |times: usize| {
            let before = asked();
            test.page(|_| {
                test.chats.shared.codex.forget();
                test.get("chat");
                asked() >= before + times
            })
        };
        let id = test.start("hello");
        test.state(&id, "idle");
        look(3);
        assert_eq!(test.starts(), 1);
        test.write("version", "0.180.0");
        look(1);
        test.page(|page| page["codex"]["ready"] == true && page["codex"]["version"] == "0.180.0");
        assert_eq!(test.starts(), 2);
        test.post(&format!("chat/{id}/send"), json!({ "text": "hello again" }));
        test.state(&id, "idle");
        look(3);
        assert_eq!(test.starts(), 2);

        // One that says another version than it starts is no reason to go on like that.
        test.behind_a_starter("[ \"$1\" = --version ] && { echo codex-cli 9.9.9; exit; }");
        test.page(|page| page["codex"]["ready"] == true && test.starts() == 3);
        look(1);
        test.page(|page| page["codex"]["ready"] == true && test.starts() == 4);
        look(3);
        assert_eq!(test.starts(), 4);
    }

    #[test]
    fn an_update_that_waits_for_the_running_work_is_said() {
        let test = Test::new();
        let id = test.start("wait");
        assert_eq!(test.get("chat")["codex"]["note"], "");
        test.install_again();
        let codex = test.get("chat")["codex"].take();
        assert_eq!((&codex["ready"], &codex["note"]), (&json!(true), &json!(UPDATED)));
        test.post(&format!("chat/{id}/stop"), json!({}));
        test.page(|page| page["codex"]["ready"] == true && test.starts() == 2);
        assert_eq!(test.get("chat")["codex"]["note"], "");
    }

    #[test]
    fn a_long_start_is_explained() {
        let codex = Codex::default();
        let note = |since: Option<Duration>| {
            lock(&codex.desk).starting = since.map(|long| Instant::now().checked_sub(long).unwrap());
            codex.facts().codex.note
        };
        assert_eq!([None, Some(Duration::ZERO)].map(note), ["", ""]);
        assert_eq!(note(Some(SLOW)), SLOW_START);
        assert_eq!(note(None), "");
    }

    #[test]
    fn the_account_is_its_plan() {
        let of = |kind: &str, plan: &str| account(&json!({ "type": kind, "email": "a@b.c", "planType": plan }));
        assert_eq!(of("chatgpt", "pro"), "ChatGPT Pro");
        assert_eq!(of("chatgpt", "enterprise_cbp_usage_based"), "ChatGPT Enterprise");
        assert_eq!(of("chatgpt", "something"), "ChatGPT");
        assert_eq!(of("apiKey", ""), "API key");
        assert_eq!(account(&Value::Null), "");
    }

    #[test]
    fn what_the_settings_say_is_the_default() {
        let config = json!({ "model": "gpt-6.2-sol", "model_reasoning_effort": "high", "approval_policy": null });
        let said = defaults(&config);
        assert_eq!(
            (said.model.as_str(), said.effort.as_str(), said.access.as_str()),
            ("gpt-6.2-sol", "high", "")
        );
        let access = |config: Value| defaults(&config).access;
        assert_eq!(access(json!({ "sandbox_mode": "workspace-write" })), "work");
        assert_eq!(
            access(json!({ "sandbox_mode": "read-only", "approval_policy": "never" })),
            "read"
        );
        assert_eq!(access(json!({ "approval_policy": "never" })), "config");
        assert_eq!(access(json!({ "sandbox_mode": "danger-full-access" })), "config");
        assert_eq!(access(json!({ "default_permissions": ":workspace" })), "config");
        assert_eq!(
            access(json!({ "default_permissions": ":read-only", "sandbox_mode": "workspace-write" })),
            "config"
        );
        assert_eq!(
            access(json!({ "approvals_reviewer": "auto_review", "sandbox_mode": "workspace-write" })),
            "config"
        );
        let full = |key: &str, name: &str| defaults(&json!({ key: name })).full_access;
        assert!(full("sandbox_mode", "danger-full-access") && !full("sandbox_mode", "workspace-write"));
        assert!(full("default_permissions", ":danger-full-access") && !full("default_permissions", "dev"));
        assert_eq!(defaults(&Value::Null), Defaults::default());
    }

    #[test]
    fn only_argus_own_hook_counts() {
        let hook =
            |command: &str, trust: &str, on: bool| json!({ "command": command, "trustStatus": trust, "enabled": on });
        let state = |hooks: Value| wrap(&json!([{ "cwd": "/d", "hooks": hooks }])).state;
        let own = "'/my apps/argus' hook codex 2>/dev/null || true";
        assert_eq!(state(json!([hook(own, "trusted", true)])), "on");
        assert_eq!(
            state(json!([
                hook("rtk hook codex", "trusted", true),
                hook(own, "untrusted", true)
            ])),
            "untrusted"
        );
        assert_eq!(state(json!([hook(own, "modified", true)])), "untrusted");
        assert_eq!(state(json!([hook(own, "trusted", false)])), "off");
        assert_eq!(state(json!([hook("rtk hook codex", "trusted", true)])), "off");
        assert_eq!(wrap(&Value::Null).state, "off");
        assert!(NOT_TRUSTED.contains("/hooks"));
    }

    #[test]
    fn a_model_has_its_levels() {
        let list = json!([
            { "id": "x", "model": "gpt-6.2-sol", "displayName": "GPT-6.2 Sol", "description": "Best", "hidden": false,
              "supportedReasoningEfforts": [{ "reasoningEffort": "high", "description": "Deep" }],
              "defaultReasoningEffort": "medium", "isDefault": true },
            { "id": "y", "model": "old", "hidden": true },
        ]);
        let json = r#"[{"id":"gpt-6.2-sol","name":"GPT-6.2 Sol","description":"Best","efforts":[{"id":"high","text":"Deep"}],"effort":"medium","default":true}]"#;
        assert_eq!(serde_json::to_string(&models(&list)).unwrap(), json);
    }
}
