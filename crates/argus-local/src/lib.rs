//! Open-weight models that run on this computer, for Codex and for Argus's own agent.
//!
//! Codex stays connected to Argus as it is. Argus puts the models of this computer into the list
//! that Codex asks for, and answers the requests for them itself: it asks a model server on this
//! computer, and nothing of such a request goes to OpenAI. A model is used only where the user
//! chose it.
//!
//! | Part | What it does |
//! |---|---|
//! | `settings` | what the user set, and the checks on it |
//! | `gguf` | what a model file says of its model |
//! | `found` | the models that Docker and others keep here, and the servers that run already |
//! | `docker` | Docker's model runner: its own calls, its errors, and what it fetches |
//! | `get` | the files that the user lets Argus fetch |
//! | `listed` | the entries in Codex's list of models |
//! | `ask`, `tell` | a request in the form that a model server reads, and its answer in Codex's |
//! | `server` | the server of the model files: started for a request, ended when it rests |
//! | `api` | the calls of Argus.app |

mod api;
mod ask;
mod docker;
mod found;
mod get;
mod gguf;
mod listed;
mod server;
mod settings;
mod tell;
#[cfg(test)]
mod tests;
mod words;

pub use ask::for_others;
pub use settings::LOCAL;

use argus_core::programs;
use argus_providers::outbound::{self, in_turns};
use argus_providers::Spent;
use ask::{asked, Asked, LOOSE};
use gguf::Head;
use serde_json::{json, Value};
use server::{No, Server, Start};
use settings::{Model, Saved};
use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tell::{Telling, Used, Why};

/// How often the client is asked for while the model is silent.
const TURN: Duration = Duration::from_millis(500);
/// How often it is told that the model still works. Codex gives a silent answer up after 300 s.
const STILL: Duration = Duration::from_secs(15);
/// A model that reads a long prompt is silent for minutes, and one that hangs for ever.
const SILENCE_MAX: Duration = Duration::from_secs(900);
/// A comment between two events, which its reader passes over.
const COMMENT: &[u8] = b":\n\n";
/// The parts of a window that are filled, one after the other, until the server takes the prompt.
const TIGHTER: [f64; 2] = [0.75, 0.55];
const ERROR_MAX: u64 = 64 * 1024;
/// Docker's list is asked for again after this.
const LIST_LASTS: Duration = Duration::from_secs(60);
const JSON: &str = "application/json";

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Who gets an answer. An error means that they have gone.
pub trait Client {
    /// The answer begins, with this HTTP status and kind. Once, and before anything is sent.
    /// `renew`: Codex does not know the model yet, and should ask for its list of models again.
    fn begin(&mut self, status: u16, kind: &str, renew: bool) -> io::Result<()>;
    fn send(&mut self, bytes: &[u8]) -> io::Result<()>;
}

/// How the last answer of a local model went.
#[derive(Debug, Clone, PartialEq)]
struct Last {
    /// The model's id, and its name.
    id: String,
    model: String,
    at: Instant,
    used: Used,
    /// Until the first word, and from there to the last.
    waited: Duration,
    wrote: Duration,
    /// Bytes of the request.
    asked: usize,
    why: Option<String>,
}

impl Last {
    /// In words, for the settings.
    fn text(&self) -> String {
        if let Some(why) = &self.why {
            return why.clone();
        }
        let Used {
            input, cached, output, ..
        } = self.used;
        let cached = match cached {
            Some(cached) if cached > 0 => format!(", {cached} of them from its cache"),
            _ => String::new(),
        };
        let (waited, wrote) = (self.waited.as_secs_f64(), self.wrote.as_secs_f64());
        let speed = if wrote >= 0.1 {
            format!(", {:.0} a second", output as f64 / wrote)
        } else {
            String::new()
        };
        let mut text = format!("Read {input} tokens{cached} in {waited:.1} s, wrote {output}{speed}.");
        // No long text has so many letters to a token: a server that was set up for less drops the
        // beginning of what it is sent, and does not say so.
        if input > 0 && self.asked > 8_000 && self.asked as u64 / input > 12 {
            text.push_str(" It read only a part of the request: its own window is shorter than the one set here.");
        }
        text
    }
}

/// Add `text` as the last words to the model. Servers want the user and the model in turns.
fn add_words(body: &mut Value, text: &str) {
    let Some(messages) = body["messages"].as_array_mut() else {
        return;
    };
    match messages.last_mut().filter(|last| last["role"] == "user") {
        Some(last) => last["content"] = json!(format!("{}\n\n{text}", last["content"].as_str().unwrap_or_default())),
        None => messages.push(json!({ "role": "user", "content": text })),
    }
}

/// A request that no tool can answer. Ollama has no `tool_choice`; llama.blood wants one.
fn without_tools(body: &mut Value, model: &Model) {
    if !model.file.is_empty() {
        body["tool_choice"] = json!("none");
    } else if let Some(body) = body.as_object_mut() {
        body.shift_remove("tools");
    }
}

/// What a file says, as long as it is the same one (its length and its date).
type Heads = HashMap<String, (Option<(u64, i64)>, Result<Head, String>)>;

/// The program that was asked for its version, when, and the answer.
type Version = (PathBuf, Option<(u64, i64)>, Instant, Result<Option<String>, String>);

/// When a server was asked for its list of models, and the list if it is Docker.
type Heard = (Instant, Option<Vec<docker::Kept>>);

pub struct Local {
    data_dir: PathBuf,
    saved: Mutex<Saved>,
    /// Why the settings could not be read, until they are saved anew.
    damage: Mutex<Option<String>>,
    server: Arc<Server>,
    http: outbound::Client,
    heads: Mutex<Heads>,
    last: Mutex<Option<Last>>,
    /// What each model took for its answers, by its id.
    spent: Mutex<HashMap<String, Spent>>,
    tried: Mutex<Option<api::Tried>>,
    getting: Mutex<Option<Arc<get::Getting>>>,
    /// For files of other computers; `http` asks only this one.
    web: outbound::Client,
    /// The names of the models in the list that Codex got last.
    listed: Mutex<HashSet<String>>,
    /// Bytes of a token, as the server of each model counted them last.
    tokens: Mutex<HashMap<String, f64>>,
    /// Where Docker's own calls begin, with its list; `None` where another server listens.
    dockers: Mutex<HashMap<String, Heard>>,
    /// The smaller form of a model that the user asked for last.
    smaller: Mutex<Option<api::Looked>>,
    /// Ports of this computer where Docker listens, and the address of Hugging Face.
    ports: fn() -> Vec<u16>,
    hub: String,
    /// What llama.blood said of itself, until its file is another one.
    version: Mutex<Option<Version>>,
    /// Docker's models that were given their window since Argus runs.
    widened: Mutex<HashSet<String>>,
    home: PathBuf,
    /// Where servers of models may run already, and what the user calls them.
    servers: Vec<(&'static str, String)>,
}

impl Local {
    pub fn open(data_dir: &Path) -> Local {
        let (saved, damage) = Saved::load(data_dir);
        let server = Server::new(data_dir);
        server.set_idle(saved.idle_minutes);
        Local {
            data_dir: data_dir.to_path_buf(),
            saved: Mutex::new(saved),
            damage: Mutex::new(damage),
            server,
            http: outbound::client(|config| {
                config
                    .timeout_connect(Some(Duration::from_secs(5)))
                    .http_status_as_error(false)
                    .max_redirects(0)
            }),
            heads: Mutex::default(),
            last: Mutex::default(),
            spent: Mutex::default(),
            tried: Mutex::default(),
            getting: Mutex::default(),
            web: outbound::client(|config| {
                config
                    .timeout_connect(Some(Duration::from_secs(15)))
                    .http_status_as_error(false)
                    .https_only(true)
            }),
            listed: Mutex::default(),
            tokens: Mutex::default(),
            dockers: Mutex::default(),
            smaller: Mutex::default(),
            ports: docker::ports,
            hub: "https://huggingface.co".into(),
            widened: Mutex::default(),
            version: Mutex::default(),
            home: std::env::home_dir().unwrap_or_default(),
            servers: found::SERVERS
                .map(|(name, address)| (name, address.to_string()))
                .to_vec(),
        }
    }

    /// Where Argus puts the programs and the models that it fetched.
    fn tools(&self) -> PathBuf {
        self.data_dir.join("tools")
    }

    fn own_models(&self) -> PathBuf {
        self.data_dir.join("models")
    }

    /// The server of the model files, when there is one.
    fn program(&self, saved: &Saved) -> anyhow::Result<PathBuf> {
        server::find(&saved.program, &self.tools().join(server::PROGRAM))
    }

    /// Argus ends, and the server of its models with it.
    pub fn close(&self) {
        self.stop_getting();
        self.server.close();
    }

    /// The model that `request` is for, when it is one of this computer.
    pub fn named_in(request: &[u8]) -> Option<String> {
        #[derive(serde::Deserialize)]
        struct Named {
            model: String,
        }
        // Most requests are for another model, and are long.
        let mark = LOCAL.as_bytes();
        request.windows(mark.len()).position(|bytes| bytes == mark)?;
        let named: Named = serde_json::from_slice(request).ok()?;
        named.model.starts_with(LOCAL).then_some(named.model)
    }

    /// The models that Argus lets the user choose for Codex in an issue or a rule.
    pub fn of_provider(&self, answer: Value) -> Value {
        self.to_choose(answer, listed::of_provider, false)
    }

    /// Those that are set up, for Argus's own agent.
    pub fn near(&self) -> Vec<argus_providers::Near> {
        let saved = lock(&self.saved);
        let models = saved.models.iter().filter(|_| saved.on);
        models.map(listed::near).collect()
    }

    /// Those of a chat. They are there without Codex too: Argus's own agent works with them.
    pub fn of_chats(&self, answer: Value) -> Value {
        self.to_choose(answer, listed::of_chats, true)
    }

    /// `answer`, in which `models` are those that Codex says it has, with the ones of this computer
    /// as they are set now. Codex knows of a change only when it has read its list again.
    /// `alone`: also where Codex has none.
    fn to_choose(&self, mut answer: Value, shape: fn(&Model) -> Value, alone: bool) -> Value {
        if let Some(list) = answer.get_mut("models").and_then(Value::as_array_mut) {
            list.retain(|model| !model["id"].as_str().is_some_and(|id| id.starts_with(LOCAL)));
            let saved = lock(&self.saved);
            let models = saved.models.iter().filter(|_| saved.on && (alone || !list.is_empty()));
            let models: Vec<Value> = models.map(shape).collect();
            list.extend(models);
        }
        answer
    }

    /// `list`, Codex's list of models, with those of this computer.
    pub fn in_list(&self, list: Vec<u8>) -> Vec<u8> {
        let models = match &*lock(&self.saved) {
            saved if saved.on && !saved.models.is_empty() => saved.models.clone(),
            _ => return list,
        };
        match listed::with_models(&list, &models) {
            Some(longer) => {
                *lock(&self.listed) = models.iter().map(Model::slug).collect();
                longer
            }
            None => list,
        }
    }

    /// Answer `request`, which is for the model `slug`. Says for the log what came of it: numbers,
    /// and no word of the request or the answer.
    pub fn answer(&self, slug: &str, request: &[u8], client: &mut dyn Client) -> String {
        self.settle();
        let found = {
            let saved = lock(&self.saved);
            match saved.model(slug) {
                _ if !saved.on => Err("The models of this computer are switched off in Argus.".to_string()),
                Some(model) => Ok((model.clone(), saved.clone())),
                None => Err(format!("Argus has no model {slug} on this computer any longer.")),
            }
        };
        let found = found
            .map_err(|why| format!("{why} Choose another model, or set it up in Argus: Settings, AI providers."))
            .and_then(|found| match serde_json::from_slice::<Value>(request) {
                Ok(request) => Ok((found, request)),
                Err(error) => Err(format!("The request cannot be read: {error}.")),
            });
        let ((model, saved), request) = match found {
            Ok(found) => found,
            Err(why) => {
                let error = json!({ "error": Why::Other(why).to_json() }).to_string();
                let begun = client.begin(400, JSON, false);
                let _ = begun.and_then(|()| client.send(error.as_bytes()));
                return "no such model is set".into();
            }
        };
        let begun = Instant::now();
        let token = lock(&self.tokens).get(&model.id).copied().unwrap_or(LOOSE);
        let first = asked(&request, &model, token);
        let mut telling = Telling::new(&first, slug);
        // Codex keeps its list for minutes. Once it has one with this model, it is left alone.
        let renew = first.unknown && lock(&self.listed).insert(slug.to_string());
        let mut turn = Turn {
            client,
            renew,
            stream: first.stream,
            heard: Instant::now(),
            first_word: None,
            asked: 0,
        };
        let end = turn
            .begin(&telling)
            .and_then(|()| self.ask(&request, &model, &saved, (&first, token), &mut telling, &mut turn));
        let first_word = turn.first_word.unwrap_or_else(Instant::now);
        let why = match end {
            Ok(()) => None,
            Err(End::Gone | End::NoSummary | End::Forgot(_)) => return "the client left".into(),
            Err(End::Why(why)) => {
                let _ = turn.end(400, &telling.failed(&why));
                Some(why)
            }
        };
        let used = telling.used.unwrap_or_default();
        self.learn(&model.id, token, turn.asked, used.input);
        let told = match &why {
            None => {
                let cached = used.cached.map(|cached| format!(" (cached {cached})"));
                format!("in {}{} out {}", used.input, cached.unwrap_or_default(), used.output)
            }
            Some(Why::TooLong(_)) => "too long for its window".into(),
            Some(Why::Other(_)) => "no answer: the reason is in Settings, AI providers".into(),
        };
        // What the model was asked from the settings is older now.
        let mut tried = lock(&self.tried);
        if tried.as_ref().is_some_and(|tried| tried.is_over_for(&model.id)) {
            *tried = None;
        }
        drop(tried);
        let (waited, wrote) = (first_word - begun, first_word.elapsed());
        if why.is_none() {
            let mut spent = lock(&self.spent);
            let spent = spent.entry(model.id.clone()).or_default();
            spent.answers += 1;
            spent.waited += waited;
            spent.wrote += wrote;
            spent.output += used.output;
        }
        *lock(&self.last) = Some(Last {
            id: model.id.clone(),
            model: model.name.clone(),
            at: Instant::now(),
            used,
            waited,
            wrote,
            asked: turn.asked,
            why: why.map(|why| why.text().to_string()),
        });
        told
    }

    /// What the model with this `slug` took for its answers since the daemon began.
    pub fn spent(&self, slug: &str) -> Option<Spent> {
        let id = slug.strip_prefix(argus_providers::LOCAL)?;
        lock(&self.spent).get(id).copied()
    }

    /// The version of llama.blood at `path`, or why it does not run here.
    fn version(&self, path: &Path) -> Result<Option<String>, String> {
        let now = programs::identity(path);
        let mut known = lock(&self.version);
        match known.as_ref() {
            // That it does not start can pass, so it is asked again after a while.
            Some((of, then, at, version))
                if of == path && *then == now && now.is_some() && (version.is_ok() || at.elapsed() < LIST_LASTS) =>
            {
                version.clone()
            }
            _ => {
                let version = server::version(path);
                *known = Some((path.to_path_buf(), now, Instant::now(), version.clone()));
                version
            }
        }
    }

    /// The program that serves models at `address`, as the user calls it.
    fn keeper(&self, address: &str) -> Option<&'static str> {
        if address.contains("/engines/") {
            return Some(found::DOCKER);
        }
        let (name, _) = self.servers.iter().find(|(_, other)| other == address)?;
        Some(*name).filter(|name| !name.starts_with("Port"))
    }

    /// What the file `path` says of its model, or why it cannot be read.
    fn head(&self, path: &str) -> Result<Head, String> {
        let file = Path::new(path);
        let now = programs::identity(file);
        let mut heads = lock(&self.heads);
        match heads.get(path) {
            Some((then, head)) if *then == now && now.is_some() => head.clone(),
            _ => {
                let head = gguf::read(file).map_err(|error| format!("{error:#}."));
                heads.insert(path.to_string(), (now, head.clone()));
                head
            }
        }
    }

    /// Where the server keeps the prompts that it has read.
    fn prompts(&self) -> PathBuf {
        self.data_dir.join("local-cache")
    }

    /// Ask the server of `model`, and tell the client what it says.
    fn ask(
        &self,
        request: &Value,
        model: &Model,
        saved: &Saved,
        (first, token): (&Asked, f64),
        telling: &mut Telling,
        turn: &mut Turn,
    ) -> Result<(), End> {
        let (_guest, address) = match model.file.is_empty() {
            true => {
                if let Some(why) = self.no_room(model) {
                    return Err(End::Why(Why::Other(why)));
                }
                self.widen(model);
                (None, model.address.clone())
            }
            false => {
                let start = self.start_of(model, saved).map_err(|why| End::Why(Why::Other(why)))?;
                let guest = self
                    .server
                    .enter(&start, &mut || turn.still(telling).is_ok())
                    .map_err(|no| match no {
                        No::Gone => End::Gone,
                        No::Why(why) => End::Why(Why::Other(why)),
                    })?;
                let address = format!("http://127.0.0.1:{}/v1", guest.port);
                (Some(guest), address)
            }
        };
        let (mut body, mut tighter) = (first.body.clone(), TIGHTER.iter());
        // Docker forgets the window of a model when it is started anew.
        let is_docker = model.file.is_empty() && self.docker(&model.address).is_some();
        let (mut forgot, mut once_more) = (is_docker, false);
        loop {
            match self.ask_once(&address, model, &body.to_string(), telling, turn) {
                Err(End::Why(Why::TooLong(_))) if forgot && !telling.has_begun() => {
                    forgot = false;
                    lock(&self.widened).clear();
                    self.widen(model);
                }
                // A server counts the tokens itself: with less of the old outputs it may fit.
                Err(End::Why(Why::TooLong(why))) if !telling.has_begun() => match tighter.next() {
                    Some(part) => {
                        body = asked(request, model, token * part).body;
                        if once_more {
                            without_tools(&mut body, model);
                        }
                    }
                    None => return Err(End::Why(Why::TooLong(why))),
                },
                Err(End::NoSummary) if !once_more => {
                    once_more = true;
                    without_tools(&mut body, model);
                    telling.again();
                }
                Err(End::Forgot(cannot)) => {
                    add_words(&mut body, &words::told(cannot, &first.tools));
                    telling.again();
                }
                Err(End::NoSummary) => {
                    let why = format!(
                        "This conversation became too long for {}, and the model wrote no summary of it. Begin a new \
                         one, or go on with another model.",
                        model.name
                    );
                    return Err(End::Why(Why::Other(why)));
                }
                end => return end,
            }
        }
    }

    /// Code has other tokens than prose, and each model its own: the next request fills the
    /// window by what the server counted in this one. Small differences change nothing, so that
    /// a long conversation is cut at the same places again.
    fn learn(&self, id: &str, before: f64, bytes: usize, tokens: u64) {
        let now = bytes as f64 / tokens.max(1) as f64 * 0.97;
        if tokens > 1_000 && (2.0..=5.0).contains(&now) && (now / before - 1.0).abs() > 0.06 {
            lock(&self.tokens).insert(id.to_string(), now);
        }
    }

    /// Docker starts a model with a window of its own, which is short, unless it was told another
    /// one (`docker model configure`). It is told once; that it answers later shows if it worked.
    fn widen(&self, model: &Model) {
        let Some(root) = self.docker(&model.address) else {
            return;
        };
        let told = format!("{} {}", model.served, model.window);
        if !lock(&self.widened).insert(told.clone()) {
            return;
        }
        let url = format!("{root}/engines/_configure");
        let wish = json!({ "model": model.served, "context-size": model.window }).to_string();
        let asked = self.http.to(&url).post(&url).header("Content-Type", JSON).config();
        let asked = asked.timeout_global(Some(Duration::from_secs(30))).build();
        // While the model answers somebody else Docker refuses, so it is told again the next time.
        if !asked
            .send(wish.as_bytes())
            .is_ok_and(|answer| answer.status().is_success())
        {
            lock(&self.widened).remove(&told);
        }
    }

    /// Where Docker's own calls begin, when it is Docker that serves models at `address`.
    fn docker(&self, address: &str) -> Option<String> {
        let root = docker::root(address)?;
        let other = |(name, known): &(&str, String)| *name != found::DOCKER && known == address;
        let is_docker =
            address.contains("/engines/") || !self.servers.iter().any(other) && self.docker_list(root).is_some();
        is_docker.then(|| root.to_string())
    }

    /// Docker's own list, when it is Docker that listens at `root`.
    fn docker_list(&self, root: &str) -> Option<Vec<docker::Kept>> {
        let known = lock(&self.dockers).get(root).cloned();
        if let Some((_, list)) = known.filter(|(at, _)| at.elapsed() < LIST_LASTS) {
            return list;
        }
        // Another server answers something else, and one that is not there nothing.
        let answer = self.json_at(&format!("{root}/models"), Duration::from_secs(2)).ok()?;
        let list = docker::list(&answer);
        lock(&self.dockers).insert(root.to_string(), (Instant::now(), list.clone()));
        list
    }

    /// What is known of the model that Docker at `root` calls `served`.
    fn kept(&self, root: &str, served: &str) -> Option<Head> {
        let name = found::short(served);
        let mut files = Vec::new();
        found::docker(&self.home, &mut files);
        if let Some(it) = files.into_iter().find(|it| it.name.eq_ignore_ascii_case(name)) {
            return it.full.or_else(|| self.head(&it.path.display().to_string()).ok());
        }
        // Its files are elsewhere: the list has the form and the size.
        let list = self.docker_list(root)?;
        let it = list
            .into_iter()
            .find(|it| it.names.iter().any(|other| other.eq_ignore_ascii_case(name)))?;
        it.full.then(|| Head {
            bytes: it.bytes,
            full: true,
            // It was made for more, most likely. Nobody has said so.
            trained: Some(16_384),
            ..Head::default()
        })
    }

    /// Why Docker cannot start `model`, when that is sure before it has tried for minutes.
    fn no_room(&self, model: &Model) -> Option<String> {
        let root = self.docker(&model.address)?;
        let head = self.kept(&root, &model.served).filter(|head| head.full)?;
        model.too_big(&head, gguf::memory())
    }

    /// Why a server gave no answer.
    fn refused(&self, status: u16, text: &str, model: &Model) -> Why {
        let root = model.file.is_empty().then(|| self.docker(&model.address)).flatten();
        let why = root.and_then(|root| {
            let head = self.kept(&root, &model.served);
            docker::failed(text, model, head.as_ref(), gguf::memory())
        });
        why.map_or_else(|| refusal(status, text, model), Why::Other)
    }

    fn start_of(&self, model: &Model, saved: &Saved) -> Result<Start, String> {
        let head = self.head(&model.file)?;
        if let Some(why) = model.too_big(&head, gguf::memory()) {
            return Err(why);
        }
        Ok(Start {
            name: model.name.clone(),
            id: model.id.clone(),
            program: self
                .program(saved)
                .map_err(|error| format!("{error}. Install it in Argus: Settings, AI providers."))?,
            file: model.file.clone(),
            window: model.window,
            reply: model.reply,
            disk: (saved.disk_gb > 0).then(|| (self.prompts(), saved.disk_gb)),
            unfit: api::not_for_blood(&head),
        })
    }

    fn ask_once(
        &self,
        address: &str,
        model: &Model,
        body: &str,
        telling: &mut Telling,
        turn: &mut Turn,
    ) -> Result<(), End> {
        let other = |why: String| End::Why(Why::Other(why));
        let url = format!("{address}/chat/completions");
        let asked = self
            .http
            .to(&url)
            .post(&url)
            .header("Content-Type", "application/json")
            .header("Accept", "text/event-stream")
            .header("Accept-Encoding", "identity");
        let went = |error: String| match model.file.is_empty() {
            true => other(format!(
                "The server at {address} does not answer ({error}). Start it, then ask again."
            )),
            false => other(match self.server.ended_with() {
                Some(last) => format!("The server of {} ended: {last}", model.name),
                None => format!("The server of {} broke off ({error}).", model.name),
            }),
        };
        // Until a server has read the prompt it may say nothing at all, not even that it is there.
        let (tell, answers) = std::sync::mpsc::channel();
        turn.asked = body.len();
        let sent = body.as_bytes().to_vec();
        std::thread::spawn(move || {
            let _ = tell.send(asked.send(&sent[..]).map_err(|error| error.to_string()));
        });
        let began = Instant::now();
        let answer = loop {
            match answers.recv_timeout(TURN) {
                Ok(answer) => break answer.map_err(went)?,
                Err(_) if began.elapsed() > SILENCE_MAX => return Err(went("it said nothing for 15 minutes".into())),
                Err(_) => turn.still(telling)?,
            }
        };
        let status = answer.status().as_u16();
        let mut reader = BufReader::new(answer.into_body().into_reader());
        if status != 200 {
            let mut text = Vec::new();
            let _ = reader.take(ERROR_MAX).read_to_end(&mut text);
            return Err(End::Why(self.refused(status, &String::from_utf8_lossy(&text), model)));
        }
        let (mut line, mut whole, mut heard) = (Vec::new(), Vec::new(), Instant::now());
        loop {
            match in_turns(TURN, || reader.read_until(b'\n', &mut line)) {
                Ok(0) if line.is_empty() => break,
                Ok(_) => heard = Instant::now(),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if heard.elapsed() > SILENCE_MAX {
                        return Err(went("it said nothing for 15 minutes".into()));
                    }
                    turn.still(telling)?;
                    continue;
                }
                Err(error) => return Err(went(error.to_string())),
            }
            let text = String::from_utf8_lossy(&line).trim().to_string();
            let ended = !line.ends_with(b"\n");
            line.clear();
            match text.strip_prefix("data:").map(str::trim) {
                Some("[DONE]") => break,
                Some(data) => turn.pass(data, telling, model)?,
                // One that does not stream sends an object in one piece.
                None if text.starts_with('{') || !whole.is_empty() => whole.extend(text.bytes()),
                None => {}
            }
            if ended {
                break;
            }
        }
        if !whole.is_empty() {
            turn.pass(&String::from_utf8_lossy(&whole), telling, model)?;
        }
        if telling.lacks_summary() {
            return Err(End::NoSummary);
        }
        if let Some(cannot) = telling.forgot_its_tools() {
            return Err(End::Forgot(cannot));
        }
        let end = telling.end();
        turn.end(200, &end)
    }
}

enum End {
    Gone,
    NoSummary,
    /// The model said that it cannot do what it can.
    Forgot(words::Cannot),
    Why(Why),
}

/// An answer on its way to the client.
struct Turn<'a> {
    client: &'a mut dyn Client,
    renew: bool,
    stream: bool,
    /// When the client last got an event.
    heard: Instant,
    first_word: Option<Instant>,
    /// Bytes of the request to the server.
    asked: usize,
}

impl Turn<'_> {
    fn begin(&mut self, telling: &Telling) -> Result<(), End> {
        if !self.stream {
            return Ok(());
        }
        let hello = telling.begin();
        let begun = self.client.begin(200, "text/event-stream", self.renew);
        begun.and_then(|()| self.client.send(&hello)).map_err(|_| End::Gone)
    }

    /// The last of the answer, or all of one that comes in one piece.
    fn end(&mut self, status: u16, bytes: &[u8]) -> Result<(), End> {
        let begun = if self.stream {
            Ok(())
        } else {
            self.client.begin(status, JSON, self.renew)
        };
        begun.and_then(|()| self.client.send(bytes)).map_err(|_| End::Gone)
    }

    /// The model is silent. Whoever has gone is missed now, and not at its next word.
    fn still(&mut self, telling: &Telling) -> Result<(), End> {
        if !self.stream {
            return Ok(());
        }
        let event = match self.heard.elapsed() >= STILL {
            true => {
                self.heard = Instant::now();
                telling.still()
            }
            false => COMMENT.to_vec(),
        };
        self.client.send(&event).map_err(|_| End::Gone)
    }

    fn pass(&mut self, data: &str, telling: &mut Telling, model: &Model) -> Result<(), End> {
        let Ok(piece) = serde_json::from_str::<Value>(data) else {
            return Ok(());
        };
        if !piece["error"].is_null() {
            return Err(End::Why(refusal(500, data, model)));
        }
        let events = telling.hear(&piece);
        if telling.has_begun() {
            self.first_word.get_or_insert_with(Instant::now);
        }
        if events.is_empty() {
            // A model that thinks or writes a call for long says nothing to the client meanwhile.
            return match self.heard.elapsed() >= STILL {
                true => self.still(telling),
                false => Ok(()),
            };
        }
        self.heard = Instant::now();
        self.client.send(&events).map_err(|_| End::Gone)
    }
}

/// What a server answered instead of words, for the user.
fn refusal(status: u16, text: &str, model: &Model) -> Why {
    let parsed: Value = serde_json::from_str(text).unwrap_or_default();
    let error = &parsed["error"];
    let said = error["message"]
        .as_str()
        .or_else(|| error.as_str())
        .or_else(|| parsed["message"].as_str())
        .unwrap_or(text);
    let said = gist(said);
    let small = said.to_lowercase();
    let too_long = error["type"] == "exceed_context_size_error"
        || small.contains("context")
            && [
                "more than",
                "exceed",
                "too long",
                "larger",
                "maximum",
                "overflow",
                "no room",
            ]
            .iter()
            .any(|w| small.contains(w));
    match too_long {
        true => Why::TooLong(format!(
            "The conversation is longer than the window of {}: {said}",
            model.name
        )),
        false if said.is_empty() => Why::Other(format!(
            "The server of {} refused the request (HTTP {status}).",
            model.name
        )),
        false => Why::Other(format!("The server of {} refused the request: {said}", model.name)),
    }
}

/// What of a long report a person can use: the error that it ends with, or how it begins.
pub(crate) fn gist(said: &str) -> String {
    // Some begin each line with who writes it, in brackets.
    let bare = |line: &str| {
        let line = line.trim();
        let rest = line.strip_prefix('(').and_then(|line| line.split_once(") "));
        rest.map_or(line, |(_, rest)| rest.trim()).to_string()
    };
    let is_error = |line: &String| {
        let kind = line.split(": ").next().unwrap_or_default();
        kind.len() < line.len() && !kind.contains(' ') && (kind.ends_with("Error") || kind.ends_with("Exception"))
    };
    let said = said
        .lines()
        .map(bare)
        .rfind(is_error)
        .unwrap_or(said.trim().to_string());
    let mut short: String = said.chars().take(300).collect();
    if short.len() < said.len() {
        short.truncate(short.rfind(char::is_whitespace).unwrap_or(short.len()));
        short.push_str(" …");
    }
    short
}

/// `bytes` in gigabytes, as a person says it.
pub(crate) fn gigabytes(bytes: u64) -> String {
    let tenths = (bytes + 50_000_000) / 100_000_000;
    match tenths % 10 {
        0 => (tenths / 10).to_string(),
        tenth => format!("{}.{tenth}", tenths / 10),
    }
}
