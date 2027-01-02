//! AI providers (desktop/DESIGN.md section 10): the Codex CLI, Claude Code, the
//! OpenAI API and the Anthropic API, what each is set to, and which of them
//! does a piece of work.
//!
//! | Part | What it does |
//! |---|---|
//! | `model` | the words of the contract |
//! | `file`, `secrets` | the settings and the keys on disk, and the checks on both |
//! | `route` | who does the work, and why: a pure function |
//! | `cli`, `catalog` | asking the CLIs and the APIs: version, sign-in, models |
//! | `api` | the HTTP calls |
//! | `near` | the models of this computer, which Argus's own agent asks |
//! | `outbound` | the client of every call that leaves this computer: certificates and proxy |
//! | `talk` | what a talk over an API is asked with and gives |
//!
//! Looking at a CLI or an API happens on a thread of its own: nothing here
//! waits for a process or the network, but for the list of models.

mod api;
mod catalog;
mod cli;
mod file;
mod model;
mod near;
pub mod outbound;
mod route;
mod secrets;
mod talk;

pub use catalog::{anthropic_client, anthropic_error, http_error, read_text, unreachable};
pub use cli::sign_in_command;
pub use model::{Model, ProviderId, Rule, Use, Work};
pub use near::{Near, Nearby, Spent, LOCAL};
pub use route::{Ask, Route};
pub use secrets::{write_private, Secret};
pub use talk::{Answer, ApiAsk, Heard, NoAnswer, Tokens, WorkAsk, WorkEnd, Worked};

use anyhow::{anyhow, bail, Result};
use argus_core::programs;
use cli::Seen;
use file::{Damage, Saved};
use model::State;
use secrets::Keys;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// How long what a look found holds.
const HOLDS: Duration = Duration::from_secs(300);
/// The same of a CLI that cannot be used: the user may be putting that right.
const HOLDS_NOT_READY: Duration = Duration::from_secs(10);
/// How long a list of models holds.
const LIST_HOLDS: Duration = Duration::from_secs(60);

/// A CLI that can be run.
#[derive(Debug, Clone)]
pub struct Cli {
    pub program: PathBuf,
    /// The variable and the key to set for the process, when the user wants the
    /// key used instead of the CLI's own sign-in.
    pub key: Option<(&'static str, Secret)>,
}

/// An API that can be asked.
#[derive(Debug, Clone)]
pub struct Api {
    /// Without a trailing `/`.
    pub base_url: String,
    pub key: Secret,
    /// Tokens that a request can have, of a model of this computer. Nobody is paid for it.
    pub window: Option<u64>,
}

/// Where a key came from, as the API names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeySource {
    File,
    /// This variable of the daemon.
    Env(&'static str),
}

/// The settings and keys, as on disk.
#[derive(Clone)]
struct Kept {
    saved: Saved,
    /// Why the settings could not be read, until they are saved anew.
    damage: Option<Damage>,
    keys: Keys,
}

/// The last look at a provider.
#[derive(Clone)]
struct Look {
    began: Instant,
    /// `None` while it goes on.
    ended: Option<Instant>,
    /// Where the CLI is; `None` for an API and for a CLI that is not installed.
    program: Option<PathBuf>,
    /// Which file that was: an update puts another one there.
    file: Option<(u64, i64)>,
    /// `None` until the first look is over.
    seen: Option<Seen>,
}

impl Look {
    fn begin(program: Option<PathBuf>, seen: Option<Seen>) -> Look {
        Look {
            began: Instant::now(),
            ended: None,
            file: program.as_deref().and_then(programs::identity),
            program,
            seen,
        }
    }

    /// Whether it was at the CLI that is there now.
    fn is_of(&self, program: Option<&Path>) -> bool {
        self.program.as_deref() == program && self.file == program.and_then(programs::identity)
    }

    /// Whether no new look at the CLI is due.
    fn holds(&self) -> bool {
        match self.ended {
            None => self.began.elapsed() < HOLDS,
            Some(ended) => {
                let ready = self.seen.as_ref().is_some_and(|seen| seen.state == State::Ready);
                ended.elapsed() < if ready { HOLDS } else { HOLDS_NOT_READY }
            }
        }
    }
}

/// The models a provider was last asked for, or why it gave none.
struct List {
    at: Instant,
    models: Result<Vec<Model>, String>,
}

/// A provider as the user sees it now.
struct Standing {
    state: State,
    detail: String,
    program: Option<PathBuf>,
    version: Option<String>,
    key: Option<KeySource>,
}

type Find = dyn Fn(&str) -> Option<PathBuf> + Send + Sync;
pub(crate) type Variable = dyn Fn(&str) -> Option<String> + Send + Sync;

/// The AI providers. One per daemon.
pub struct Providers {
    data_dir: PathBuf,
    find: Box<Find>,
    variable: Arc<Variable>,
    /// Taken before `looks`, never after it.
    kept: Mutex<Kept>,
    looks: Arc<Mutex<HashMap<ProviderId, Look>>>,
    /// Each with a lock of its own, held while the list is asked for.
    lists: Mutex<HashMap<ProviderId, Arc<Mutex<Option<List>>>>>,
    near: OnceLock<Box<dyn Nearby>>,
}

/// A poisoned lock only means another thread panicked; the data is still whole.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Providers {
    pub fn new(data_dir: PathBuf) -> Providers {
        let find = |name: &str| match name {
            "codex" => programs::find_codex(),
            _ => programs::find_program(name),
        };
        Providers::with(data_dir, find, |name| std::env::var(name).ok())
    }

    /// With its own way to find programs and read variables: a test must reach
    /// neither the CLIs nor the keys of the user.
    pub fn with(
        data_dir: PathBuf,
        find: impl Fn(&str) -> Option<PathBuf> + Send + Sync + 'static,
        variable: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) -> Providers {
        let (saved, damage) = Saved::load(&data_dir);
        let keys = Keys::load(&data_dir, damage.is_none().then_some(&saved));
        Providers {
            data_dir,
            find: Box::new(find),
            variable: Arc::new(variable),
            kept: Mutex::new(Kept { saved, damage, keys }),
            looks: Arc::default(),
            lists: Mutex::default(),
            near: OnceLock::new(),
        }
    }

    /// Who does the work, and why. It waits for no provider, only for the user's shell when
    /// nobody else knows where Codex is.
    pub fn route(&self, ask: &Ask) -> Route {
        // A copy, as `ask.name` is the caller's code: no lock is held for it.
        let mut kept = lock(&self.kept).clone();
        kept.saved.near = self.near();
        route::route(ask, &kept.saved, &|id| self.standing(&kept, id).state)
    }

    /// [`Providers::route`] for work that Codex as it is set up may do: where the model of Codex's
    /// settings, `set`, is one of this computer, Argus's own agent does the work with it.
    pub fn route_past_codex(&self, ask: &Ask, set: impl FnOnce() -> Option<String>) -> Route {
        let mut kept = lock(&self.kept).clone();
        kept.saved.near = self.near();
        let near = &kept.saved.near;
        let set = (!near.is_empty()).then(set).flatten();
        let set = set.filter(|set| near.iter().any(|near| near.model.id == *set));
        let mut own = ask.own.cloned();
        if let Some(set) = set {
            let saved = &mut kept.saved;
            let rules = saved.rules.iter_mut().map(|rule| &mut rule.pick);
            let picks = rules.chain(&mut saved.default).chain(&mut own);
            for pick in picks.filter(|pick| pick.provider == ProviderId::Codex && pick.model.is_empty()) {
                pick.model.clone_from(&set);
            }
        }
        let ask = Ask {
            own: own.as_ref(),
            ..*ask
        };
        route::route(&ask, &kept.saved, &|id| self.standing(&kept, id).state)
    }

    /// The provider's name and the choice in words: `Codex`, `GPT-6-Luna · high`.
    pub fn describe(&self, pick: &Use) -> (&'static str, String) {
        let mut saved = lock(&self.kept).saved.clone();
        if pick.is_local() {
            saved.near = self.near();
        }
        (pick.who(), route::label(&saved, pick))
    }

    /// Say who knows of the models of this computer. Once: a second call does nothing.
    pub fn set_nearby(&self, nearby: impl Nearby + 'static) {
        let _ = self.near.set(Box::new(nearby));
    }

    /// The models of this computer.
    pub fn near(&self) -> Vec<Near> {
        self.near.get().map(|near| near.models()).unwrap_or_default()
    }

    /// What the model `id` of this computer took for its answers so far.
    pub fn spent(&self, id: &str) -> Option<Spent> {
        self.near.get()?.spent(id)
    }

    /// Where to ask for the model of `pick`.
    pub fn api_for(&self, pick: &Use) -> Result<Api> {
        if !pick.is_local() {
            return self.api(pick.provider);
        }
        let near = self.near().into_iter().find(|near| near.model.id == pick.model);
        let near =
            near.ok_or_else(|| anyhow!("The model is not set up on this computer any longer. Choose another."))?;
        let address = self.near.get().and_then(|near| near.address());
        let address = address.ok_or_else(|| anyhow!("Argus is still starting. Try again."))?;
        Ok(Api {
            base_url: format!("{address}/v1"),
            // Nobody asks for one here.
            key: Secret::parse("argus-own-agent")?,
            window: Some(near.window),
        })
    }

    /// The CLI of `id` to run.
    pub fn cli(&self, id: ProviderId) -> Result<Cli> {
        if !id.is_cli() {
            bail!("{} is not a program", id.name());
        }
        let program = (self.find)(id.id())
            .ok_or_else(|| anyhow!("{} is not installed. Install it and sign in first.", id.name()))?;
        let kept = lock(&self.kept);
        let key = match kept.saved.of(id).use_key {
            true => Some((key_variable(id), self.needed_key(&kept, id)?)),
            false => None,
        };
        Ok(Cli { program, key })
    }

    /// The first two numbers of the CLI's version, as `(0, 180)`: from the last look at
    /// it, else it is asked now. `None` when it does not say.
    pub fn version(&self, id: ProviderId) -> Option<(u64, u64)> {
        if !id.is_cli() {
            return None;
        }
        let look = self.look_at_cli(id, false);
        let version = match look.seen.and_then(|seen| seen.version) {
            Some(version) => version,
            None => {
                let program = look.program?;
                cli::version(id, &Cli { program, key: None })?
            }
        };
        cli::major_minor(&version)
    }

    /// The API of `id` to ask.
    pub fn api(&self, id: ProviderId) -> Result<Api> {
        if id.is_cli() {
            bail!("{} is not an API", id.name());
        }
        self.api_of(&lock(&self.kept), id)
    }

    fn api_of(&self, kept: &Kept, id: ProviderId) -> Result<Api> {
        Ok(Api {
            base_url: kept.saved.base_url(id).to_string(),
            key: self.needed_key(kept, id)?,
            window: None,
        })
    }

    fn needed_key(&self, kept: &Kept, id: ProviderId) -> Result<Secret> {
        let (key, _) = self
            .key(kept, id)
            .ok_or_else(|| anyhow!("{} has no API key. Add one in Settings > AI providers.", id.name()))?;
        Ok(key)
    }

    /// The key of an API, or the one a CLI can use. A stored key is for the
    /// address it was given with, this process's own for the company's host: a
    /// CLI talks to that host only, an API set to another one gets no variable.
    fn key(&self, kept: &Kept, id: ProviderId) -> Option<(Secret, KeySource)> {
        let api = id.api();
        let own_host = secrets::same_host(kept.saved.base_url(api), secrets::own_url(api));
        let stored = kept.keys.for_address(api, kept.saved.base_url(api));
        if let Some(key) = stored.filter(|_| own_host || !id.is_cli()) {
            return Some((key.clone(), KeySource::File));
        }
        if !own_host && !id.is_cli() {
            return None;
        }
        secrets::variables(id).iter().find_map(|name| {
            let key = Secret::parse(&(self.variable)(name)?).ok()?;
            Some((key, KeySource::Env(name)))
        })
    }

    /// Where a provider stands. Starts a look when one is due, and never waits
    /// for it.
    fn standing(&self, kept: &Kept, id: ProviderId) -> Standing {
        let source = self.key(kept, id).map(|(_, source)| source);
        let look = match id.is_cli() {
            true => Some(self.look_at_cli(id, false)),
            false => lock(&self.looks)
                .get(&id)
                .filter(|look| look.began.elapsed() < HOLDS)
                .cloned(),
        };
        let seen = look.as_ref().and_then(|look| look.seen.clone());
        let program = look.as_ref().and_then(|look| look.program.clone());
        let version = seen.as_ref().and_then(|seen| seen.version.clone());
        let by_key = !id.is_cli() || kept.saved.of(id).use_key;
        let with_key = match source {
            Some(KeySource::Env(name)) => format!("Uses the key in {name}"),
            _ => "Uses the saved API key".to_string(),
        };
        let (state, detail) = match (seen, look) {
            _ if id.is_cli() && program.is_none() => (
                State::NotInstalled,
                format!("{} is not installed. Install it, then check again.", id.name()),
            ),
            // After the settings were lost: the key may be for another host than the first one.
            _ if source.is_none() && !id.is_cli() && kept.keys.has(id) => (
                State::NoKey,
                "The saved API key is for another address. Set that address again, or add a key for this one."
                    .to_string(),
            ),
            _ if by_key && source.is_none() => (State::NoKey, "No API key yet. Add one to use it.".to_string()),
            // With a key its own sign-in does not matter, only that it starts.
            (Some(seen), _) if id.is_cli() && by_key && seen.version.is_some() => (State::Ready, with_key),
            (Some(seen), _) => (seen.state, seen.detail),
            (None, Some(_)) => (State::Checking, "Checking the connection".to_string()),
            (None, None) => (State::Ready, with_key),
        };
        Standing {
            state,
            detail,
            program,
            version,
            key: source,
        }
    }

    /// The last look at a CLI; a new one starts on the first question, when the
    /// last is too old, or `again`. Meanwhile an old answer still holds. One
    /// that was not there is looked for each time: that costs nothing.
    fn look_at_cli(&self, id: ProviderId, again: bool) -> Look {
        let mut looks = lock(&self.looks);
        if let Some(look) = looks.get(&id) {
            if !again && look.program.is_some() && look.is_of(look.program.as_deref()) && look.holds() {
                return look.clone();
            }
        }
        let program = (self.find)(id.id());
        let before = looks
            .remove(&id)
            .filter(|look| !again && look.is_of(program.as_deref()));
        let look = Look::begin(program.clone(), before.and_then(|look| look.seen));
        looks.insert(id, look.clone());
        if let Some(program) = program {
            let variable = self.variable.clone();
            self.look(id, look.began, move || cli::look(id, &program, &*variable));
        }
        look
    }

    /// Ask an API whether its key works: one free request for its models.
    fn look_at_api(&self, id: ProviderId, api: Api) {
        let look = Look::begin(None, None);
        lock(&self.looks).insert(id, look.clone());
        self.look(id, look.began, move || {
            let answer = match id {
                ProviderId::Anthropic => catalog::anthropic(&api),
                _ => catalog::openai(&api),
            };
            let (state, detail) = match answer {
                Ok(_) => (State::Ready, "Connected, the API key works".to_string()),
                Err(e) => (State::Failed, sentence(&format!("{e:#}"))),
            };
            Seen {
                state,
                detail,
                version: None,
            }
        });
    }

    /// Run `find_out` on a thread, and keep what it saw unless a newer look
    /// began or the settings changed since.
    fn look(&self, id: ProviderId, began: Instant, find_out: impl FnOnce() -> Seen + Send + 'static) {
        let looks = self.looks.clone();
        std::thread::spawn(move || {
            let seen = find_out();
            if let Some(look) = lock(&looks).get_mut(&id).filter(|look| look.began == began) {
                look.seen = Some(seen);
                look.ended = Some(Instant::now());
            }
        });
    }
}

/// The variable a CLI reads its key from.
fn key_variable(id: ProviderId) -> &'static str {
    match id {
        ProviderId::Claude => "ANTHROPIC_API_KEY",
        _ => "CODEX_API_KEY",
    }
}

/// `text` as a sentence of its own: a capital first, a period last.
fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    let first = chars.next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    let end = if text.ends_with(['.', '!', '?']) { "" } else { "." };
    format!("{first}{}{end}", chars.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cli_that_cannot_be_used_is_looked_at_again_soon() {
        let look = |state: State, seconds: u64| {
            let mut look = Look::begin(None, None);
            look.seen = Some(Seen {
                state,
                detail: String::new(),
                version: None,
            });
            look.ended = Instant::now().checked_sub(Duration::from_secs(seconds));
            look
        };
        assert!(look(State::Ready, 200).holds());
        assert!(!look(State::Ready, 400).holds());
        for state in [State::NotSignedIn, State::Failed] {
            assert!(look(state, 5).holds());
            assert!(!look(state, 20).holds());
            // While it is being looked at again, no other look begins.
            let mut again = look(state, 20);
            again.ended = None;
            assert!(again.holds());
        }
    }
}
