//! The calls of Argus.app (desktop/DESIGN.md section 10). They name files of the user and start
//! programs, so only this computer gets an answer. No answer holds a prompt.

use crate::get::{Getting, Offer, State, MODELS, PROGRAM};
use crate::gguf::Head;
use crate::settings::{here, Model, Saved, LOCAL};
use crate::{found, get, gguf, gigabytes, lock, Client, Local};
use anyhow::{anyhow, bail, Context, Result};
use argus_projects::Call;
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{self, Read};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

/// A list of models is short.
const LIST_MAX: u64 = 4 * 1024 * 1024;
/// A server on this computer that runs answers at once, and has its list soon.
const NEAR: Duration = Duration::from_millis(300);
const SOON: Duration = Duration::from_secs(2);
const QUESTION: &str = "Say in one short sentence that you are ready to help with code.";

/// The kinds of models that llama.blood runs, and how their numbers may be stored: as F16,
/// Q4_0, Q4_1, Q8_0, Q4_K_S, Q4_K_M, Q6_K and BF16.
const FAMILIES: [&str; 2] = ["llama", "qwen3"];
const QUALITIES: [u64; 8] = [1, 2, 3, 7, 14, 15, 18, 32];

/// A short question to a model, asked from the settings.
#[derive(Debug, Clone, Default)]
pub(crate) struct Tried {
    id: String,
    /// What it answered, or why it did not. `None` while it is being asked.
    end: Option<Result<String, String>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Set {
    on: Option<bool>,
    program: Option<String>,
    idle_minutes: Option<u32>,
    disk_gb: Option<u32>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Add {
    file: String,
    address: String,
    served: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Change {
    name: Option<String>,
    window: Option<u32>,
    reply: Option<u32>,
    thinks: Option<bool>,
    remove: bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Get {
    id: String,
}

/// Why llama.blood does not run a model with this head; `None` when it does.
fn not_for_blood(head: &Head) -> Option<String> {
    if head.experts {
        return Some("it is a mixture of experts".into());
    }
    if !FAMILIES.contains(&head.family.as_str()) {
        return Some(format!("it is of the kind {}", head.family));
    }
    let other = head.quality.is_some_and(|quality| !QUALITIES.contains(&quality));
    other.then(|| "its numbers are stored in a form that llama.blood does not read (it reads Q4_K_M)".into())
}

fn read<T: for<'a> Deserialize<'a>>(body: &Value) -> Result<T> {
    Ok(T::deserialize(body)?)
}

impl Local {
    /// True when `path` (after `/argus/api/`) is one of these calls.
    pub fn handles(path: &str) -> bool {
        path == "local-models" || path.starts_with("local-models/")
    }

    /// Answer one call. An error is the caller's (the daemon answers 400).
    pub fn handle(self: &Arc<Self>, call: &Call) -> Result<Value> {
        call.only_local()?;
        let path: Vec<&str> = call.path.trim_end_matches('/').split('/').collect();
        match (call.method, &path[1..]) {
            ("GET", []) => {}
            ("GET", ["served"]) => return self.served(&call.param("address").unwrap_or_default()),
            ("GET", ["found"]) => return Ok(self.found()),
            ("POST", ["get"]) => self.get(read(call.body)?)?,
            ("POST", ["get", "stop"]) => self.stop_getting(),
            ("POST", []) => self.set(read(call.body)?)?,
            ("POST", ["add"]) => {
                let added = self.add(read(call.body)?)?;
                let mut all = self.json();
                all["added"] = json!(added);
                return Ok(all);
            }
            ("POST", ["model", id]) => self.change_model(id, read(call.body)?)?,
            ("POST", ["model", id, "try"]) => self.try_out(id)?,
            ("POST", ["stop"]) => self.server.stop(),
            _ => bail!("no such endpoint"),
        }
        Ok(self.json())
    }

    /// `GET local-models`.
    fn json(&self) -> Value {
        let saved = lock(&self.saved).clone();
        let memory = gguf::memory();
        let (path, missing) = match self.program(&saved) {
            Ok(path) => (Some(path.display().to_string()), None),
            Err(why) => (None, Some(format!("{why}."))),
        };
        let offer = Offer::named(PROGRAM.id).ok().filter(|_| path.is_none());
        let offer = offer.map(
            |offer| json!({ "id": offer.id, "name": offer.name, "about": offer.about, "size": get::size(offer.bytes) }),
        );
        let models: Vec<Value> = saved.models.iter().map(|model| self.shown(model, memory)).collect();
        let mut all = json!({
            "on": saved.on,
            "program": { "set": saved.program, "path": path, "problem": missing, "offer": offer },
            "idle_minutes": saved.idle_minutes,
            "disk_gb": saved.disk_gb,
            "memory_gb": gigabytes(memory),
            "models": models,
            "server": self.server.status(),
        });
        if let Some(last) = lock(&self.last).as_ref() {
            all["last"] = json!({ "model": last.model, "ok": last.why.is_none(), "text": last.text() });
        }
        if let Some(tried) = lock(&self.tried).as_ref() {
            let (state, text) = match &tried.end {
                None => ("asking", ""),
                Some(Ok(text)) => ("ok", text.as_str()),
                Some(Err(text)) => ("failed", text.as_str()),
            };
            all["tried"] = json!({ "id": tried.id, "state": state, "text": text });
        }
        if let Some(getting) = lock(&self.getting).as_ref() {
            all["getting"] = getting.json();
        }
        if let Some(damage) = lock(&self.damage).as_ref() {
            all["settings_error"] = json!(damage);
        }
        all
    }

    fn shown(&self, model: &Model, memory: u64) -> Value {
        let mut shown = json!({
            "id": model.id,
            "slug": model.slug(),
            "name": model.name,
            "window": model.window,
            "reply": model.reply,
            "thinks": model.thinks,
        });
        let mut problem = None;
        if model.file.is_empty() {
            shown["address"] = json!(model.address);
            shown["served"] = json!(model.served);
            shown["windows"] = json!(model
                .windows(&Head::default(), 0)
                .into_iter()
                .map(window)
                .collect::<Vec<_>>());
            if !is_there(&model.address) {
                problem = Some(format!("No server answers at {} now. Start it there.", model.address));
            }
        } else {
            shown["file"] = json!(model.file);
            // Argus fetched it, so it deletes it with the model.
            shown["own"] = json!(self.is_fetched(&model.file));
            match self.head(&model.file) {
                Ok(head) => {
                    shown["size_gb"] = json!(gigabytes(head.bytes));
                    shown["needs_gb"] = json!(gigabytes(model.needs(&head)));
                    shown["trained"] = json!(head.trained);
                    shown["windows"] = json!(model.windows(&head, memory).into_iter().map(window).collect::<Vec<_>>());
                    problem = model.too_big(&head, memory);
                    shown["note"] = json!(not_for_blood(&head).map(|why| format!(
                        "llama.blood may not start it, because {why}. Another server on this computer can run it: add \
                         the model by the address of that server."
                    )));
                }
                Err(why) => problem = Some(why),
            }
        }
        shown["problem"] = json!(problem);
        shown
    }

    /// Change the settings. What was not changed stays as it is on the disk.
    fn save(&self, change: impl FnOnce(&mut Saved) -> Result<()>) -> Result<()> {
        let mut saved = lock(&self.saved);
        let mut new = saved.clone();
        change(&mut new)?;
        new.check()?;
        new.store(&self.data_dir)?;
        self.server.set_idle(new.idle_minutes);
        *saved = new;
        *lock(&self.damage) = None;
        Ok(())
    }

    fn set(&self, set: Set) -> Result<()> {
        let keeps_no_prompts = set.disk_gb == Some(0);
        let ends = set.on == Some(false) || keeps_no_prompts;
        self.save(|saved| {
            saved.on = set.on.unwrap_or(saved.on);
            if let Some(program) = &set.program {
                saved.program = whole(program).map_or_else(String::new, |path| path.display().to_string());
                if !saved.program.is_empty() {
                    self.program(saved)?;
                }
            }
            saved.idle_minutes = set.idle_minutes.unwrap_or(saved.idle_minutes);
            saved.disk_gb = set.disk_gb.unwrap_or(saved.disk_gb);
            Ok(())
        })?;
        if ends {
            self.server.stop();
        }
        if keeps_no_prompts {
            self.forget_prompts()?;
        }
        Ok(())
    }

    /// Removes what the server kept of prompts that it has read.
    fn forget_prompts(&self) -> Result<()> {
        match std::fs::remove_dir_all(self.prompts()) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                Err(error).context("the prompts that were kept could not be removed")
            }
            _ => Ok(()),
        }
    }

    fn add(&self, add: Add) -> Result<String> {
        let model = match whole(&add.file) {
            Some(path) => {
                let head = self.head(&path.display().to_string()).map_err(|why| anyhow!(why))?;
                let offer = MODELS.iter().find(|offer| path == self.own_models().join(offer.file));
                let known = self.files().into_iter().find(|it| it.path == path).map(|it| it.name);
                let name = offer.map(|offer| offer.name.to_string());
                let called = name.clone().or(known);
                let model = Model::of_file(&path, called.as_deref(), &head, gguf::memory());
                let name = name.unwrap_or(model.name);
                Model { name, ..model }
            }
            None if add.address.trim().is_empty() => bail!("say which model file it is, or the address of its server"),
            None if add.served.trim().is_empty() => bail!("say what the server calls the model"),
            None => self.at(&here(&add.address)?, add.served.trim()),
        };
        let mut id = String::new();
        self.save(|saved| {
            id = saved.add(model);
            Ok(())
        })?;
        Ok(id)
    }

    fn change_model(&self, id: &str, change: Change) -> Result<()> {
        let mut file = None;
        self.save(|saved| {
            let at = saved.models.iter().position(|model| model.id == id);
            let at = at.with_context(|| format!("there is no model {id}"))?;
            if change.remove {
                let gone = saved.models.remove(at).file;
                file = Some(gone).filter(|file| saved.models.iter().all(|model| model.file != *file));
                return Ok(());
            }
            let model = &mut saved.models[at];
            model.name = change.name.unwrap_or_else(|| model.name.clone()).trim().to_string();
            model.window = change.window.unwrap_or(model.window);
            model.reply = change.reply.unwrap_or(model.reply);
            model.thinks = change.thinks.unwrap_or(model.thinks);
            Ok(())
        })?;
        if change.remove {
            self.server.stop_if(id);
        }
        // What the user or another program keeps here stays.
        if let Some(file) = file.filter(|file| self.is_fetched(file)) {
            std::fs::remove_file(&file).with_context(|| format!("{file} could not be deleted"))?;
        }
        Ok(())
    }

    /// Argus fetched `file`. Others in the same folder can be the user's.
    fn is_fetched(&self, file: &str) -> bool {
        let own = self.own_models();
        MODELS.iter().any(|offer| Path::new(file) == own.join(offer.file))
    }

    /// The files of models on this computer.
    fn files(&self) -> Vec<found::Found> {
        let set = |name: &str| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        };
        found::files(&self.home, &self.own_models(), &set)
    }

    /// A model that the server at `address` calls `served`. When its file is known, its window is
    /// as long as the memory lets it be.
    fn at(&self, address: &str, served: &str) -> Model {
        let model = Model::at(address, served);
        let keeper = self.servers.iter().find(|(_, other)| other == address);
        let file = keeper.and_then(|(name, _)| {
            let same = |it: &found::Found| it.from == *name && it.name == found::short(served);
            self.files().into_iter().find(same)
        });
        let Some(file) = file else { return model };
        let Ok(head) = self.head(&file.path.display().to_string()) else {
            return model;
        };
        let known = Model::of_file(&file.path, Some(&file.name), &head, gguf::memory());
        Model {
            name: known.name,
            window: known.window,
            // Only Docker passes on whether the model shall think.
            thinks: known.thinks && file.from == found::DOCKER,
            ..model
        }
    }

    /// `GET local-models/found`: what other programs keep here, each with the call that adds it,
    /// what runs already, and what could be fetched.
    fn found(&self) -> Value {
        let (saved, memory) = (lock(&self.saved).clone(), gguf::memory());
        let has_program = self.program(&saved).is_ok();
        let for_blood = has_program || Offer::named(PROGRAM.id).is_ok();
        let mut servers: Vec<(&str, &str, Vec<String>)> = self
            .servers
            .iter()
            .filter(|(_, address)| is_there(address))
            .filter_map(|(name, address)| Some((*name, address.as_str(), self.names_at(address, SOON).ok()?)))
            .collect();
        let added = |is: &dyn Fn(&Model) -> bool| {
            saved
                .models
                .iter()
                .find(|model| is(model))
                .map(|model| model.id.clone())
        };
        let mut files = Vec::new();
        for it in self.files() {
            let path = it.path.display().to_string();
            let mut row = json!({ "from": it.from, "name": it.name, "file": path, "add": null, "note": null });
            let head = match self.head(&path) {
                Ok(head) => head,
                Err(why) => {
                    row["note"] = json!(why);
                    files.push(row);
                    continue;
                }
            };
            // Its own program runs it as well, when that answers now.
            let mut served = None;
            for (_, address, names) in servers.iter_mut().filter(|(name, ..)| *name == it.from) {
                if let Some(at) = names.iter().position(|name| found::short(name) == it.name) {
                    served = Some((*address, names.remove(at)));
                }
            }
            let model = Model::of_file(&it.path, Some(&it.name), &head, memory);
            let why_not = not_for_blood(&head);
            let (add, note) = match (&served, &why_not) {
                _ if model.too_big(&head, memory).is_some() => (Value::Null, model.too_big(&head, memory)),
                (served, None) if for_blood && (has_program || served.is_none()) => (json!({ "file": path }), None),
                (Some((address, name)), _) => (
                    json!({ "address": address, "served": name }),
                    by_its_own(it.from, model.window),
                ),
                (None, why) => (Value::Null, Some(how_else(it.from, why.as_deref()))),
            };
            row["size_gb"] = json!(gigabytes(head.bytes));
            row["needs_gb"] = json!(gigabytes(model.needs(&head)));
            row["window"] = json!(model.window);
            row["added"] = json!(added(&|model| model.file == path
                || served
                    .as_ref()
                    .is_some_and(|(address, name)| model.address == *address && model.served == *name)));
            row["add"] = add;
            row["note"] = json!(note);
            files.push(row);
        }
        for (from, address, names) in servers {
            files.extend(names.into_iter().map(|name| {
                json!({
                    "from": from,
                    "name": found::short(&name),
                    "address": address,
                    "added": added(&|model| model.address == address && model.served == name),
                    "add": { "address": address, "served": name },
                    "note": by_its_own(from, Model::at(address, &name).window),
                })
            }));
        }
        let offers = MODELS.iter().filter(|_| for_blood).map(|offer| {
            let head = offer.head();
            let model = Model::of_file(&self.own_models().join(offer.file), None, &head, memory);
            json!({
                "id": offer.id,
                "name": offer.name,
                "about": offer.about,
                "size": get::size(offer.bytes),
                "needs_gb": gigabytes(model.needs(&head)),
                "window": model.window,
                "problem": model.too_big(&head, memory),
                "here": Path::new(&model.file).is_file(),
                "added": added(&|other| other.file == model.file),
            })
        });
        json!({ "files": files, "offers": offers.collect::<Vec<_>>() })
    }

    /// Fetch the file that the user clicked on. How far it is, is in the state.
    fn get(self: &Arc<Self>, what: Get) -> Result<()> {
        let offer = Offer::named(&what.id)?;
        let mut now = lock(&self.getting);
        if let Some(other) = now.as_ref().filter(|it| it.goes_on()) {
            bail!("{} is being fetched already", other.offer.name);
        }
        let getting = Arc::new(Getting::of(offer));
        *now = Some(getting.clone());
        drop(now);
        let local = self.clone();
        std::thread::spawn(move || {
            let end = local.bring(offer, &getting);
            *lock(&getting.state) = match end {
                Ok(()) => State::Done,
                Err(why) => State::Failed(format!("{why:#}.")),
            };
        });
        Ok(())
    }

    /// The program is used from now on, and a model is one of those that can be chosen.
    pub(crate) fn bring(&self, offer: &'static Offer, getting: &Getting) -> Result<()> {
        if offer.is_program() {
            get::fetch(&self.web, offer, &self.tools(), getting)?;
            return self.save(|saved| {
                saved.program.clear();
                Ok(())
            });
        }
        let path = get::fetch(&self.web, offer, &self.own_models(), getting)?;
        let file = path.display().to_string();
        if lock(&self.saved).models.iter().all(|model| model.file != file) {
            self.add(Add { file, ..Add::default() })?;
        }
        Ok(())
    }

    pub(crate) fn stop_getting(&self) {
        if let Some(getting) = lock(&self.getting).as_ref() {
            getting.stop.store(true, Ordering::Relaxed);
        }
    }

    /// The models that the server at `address` offers.
    fn served(&self, address: &str) -> Result<Value> {
        let address = here(address)?;
        let names = self.names_at(&address, Duration::from_secs(5))?;
        Ok(json!({ "address": address, "models": names }))
    }

    fn names_at(&self, address: &str, patience: Duration) -> Result<Vec<String>> {
        let url = format!("{address}/models");
        let asked = self.http.to(&url).get(&url).config();
        let asked = asked.timeout_global(Some(patience)).build();
        let answer = asked
            .call()
            .map_err(|error| anyhow!("no server answers at {address} ({error}). Start it, then try again"))?;
        let mut body = Vec::new();
        answer.into_body().into_reader().take(LIST_MAX).read_to_end(&mut body)?;
        let list: Value = serde_json::from_slice(&body).unwrap_or_default();
        let list = list["data"].as_array();
        let list = list.with_context(|| format!("what answers at {address} gives no list of models"))?;
        Ok(list
            .iter()
            .filter_map(|model| model["id"].as_str().map(String::from))
            .collect())
    }

    /// Ask the model `id` a short question. The answer is in the state when it has come.
    fn try_out(self: &Arc<Self>, id: &str) -> Result<()> {
        if lock(&self.saved).models.iter().all(|model| model.id != id) {
            bail!("there is no model {id}");
        }
        let mut tried = lock(&self.tried);
        if tried.as_ref().is_some_and(|tried| tried.end.is_none()) {
            bail!("a model is being asked already");
        }
        *tried = Some(Tried {
            id: id.to_string(),
            end: None,
        });
        drop(tried);
        let (local, slug) = (self.clone(), format!("{LOCAL}{id}"));
        std::thread::spawn(move || {
            let request = json!({
                "model": slug,
                "input": QUESTION,
                "stream": false,
                "max_output_tokens": 300,
                "reasoning": { "effort": "low" },
            });
            let mut heard = Heard::default();
            local.answer(&slug, request.to_string().as_bytes(), &mut heard);
            if let Some(tried) = lock(&local.tried).as_mut() {
                tried.end = Some(heard.text());
            }
        });
        Ok(())
    }
}

/// An answer in one piece.
#[derive(Default)]
struct Heard(Vec<u8>);

impl Client for Heard {
    fn begin(&mut self, _status: u16, _kind: &str, _renew: bool) -> io::Result<()> {
        Ok(())
    }

    fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.0.extend_from_slice(bytes);
        Ok(())
    }
}

impl Heard {
    fn text(&self) -> Result<String, String> {
        let answer: Value = serde_json::from_slice(&self.0).unwrap_or_default();
        let error = answer["error"]["message"].as_str().map(String::from);
        match answer["output"][0]["content"][0]["text"].as_str() {
            Some(text) if error.is_none() => Ok(text.chars().take(500).collect()),
            _ => Err(error.unwrap_or_else(|| "The model gave no answer.".to_string())),
        }
    }
}

fn window((tokens, bytes): (u32, u64)) -> Value {
    json!({ "tokens": tokens, "needs_gb": if bytes > 0 { Some(gigabytes(bytes)) } else { None } })
}

/// What the user has to know of a model that the program runs which keeps it.
fn by_its_own(from: &str, window: u32) -> Option<String> {
    (from == found::OLLAMA).then(|| {
        format!(
            "Ollama cuts a conversation that is longer than its own setting, and does not say so. Set the context \
             length in Ollama's settings to {window} at least."
        )
    })
}

/// How a model can be run that llama.blood does not run, when its own program does not answer.
fn how_else(from: &str, why: Option<&str>) -> String {
    let why = why.map_or_else(String::new, |why| {
        format!("llama.blood does not run it, because {why}. ")
    });
    let how = match from {
        found::DOCKER => {
            "Docker runs it when other programs may ask it: in Docker Desktop, Settings, AI, turn on \"Enable host-side \
             TCP support\" with the port 12434, or run `docker desktop enable model-runner --tcp 12434`."
        }
        found::OLLAMA => "Ollama runs it: start Ollama, then look again.",
        found::LM_STUDIO => "LM Studio runs it: start its server there (Developer), then look again.",
        _ => "Another server, such as llama-server, can run it: start it there, then add the model by its address.",
    };
    format!("{why}{how}")
}

/// The path that the user typed or dropped, from `/` on; `None` for an empty one.
fn whole(path: &str) -> Option<PathBuf> {
    let path = path.trim();
    match (path.is_empty(), path.strip_prefix("~/")) {
        (true, _) => None,
        (_, Some(rest)) => std::env::home_dir().map(|home| home.join(rest)),
        _ => Some(Path::new(path).to_path_buf()),
    }
}

/// Whether something listens at `address`, an address of this computer.
fn is_there(address: &str) -> bool {
    let host = address
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap_or_default();
    let host = match host.rsplit_once(':') {
        Some((_, port)) if port.parse::<u16>().is_ok() => host.to_string(),
        _ => format!("{host}:80"),
    };
    let places = host.to_socket_addrs().into_iter().flatten();
    places
        .into_iter()
        .any(|place| TcpStream::connect_timeout(&place, NEAR).is_ok())
}
