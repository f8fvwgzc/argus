//! The calls of Argus.app (desktop/DESIGN.md section 10). They name files of the user and start
//! programs, so only this computer gets an answer. No answer holds a prompt.

use crate::docker::{self, Small};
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
use std::time::{Duration, Instant};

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
/// The ways to split text that it knows.
const SPLITS: [&str; 2] = ["llama-bpe", "qwen2"];
/// The shapes of attention that llama.blood 1.0.0 has code for on a Mac: how many heads make a
/// group, and the numbers in each. With another one it ends at its start: Qwen3 14B has groups of 5.
const SHAPES: [(u64, u64); 5] = [(2, 128), (3, 64), (3, 128), (4, 64), (4, 128)];

/// A short question to a model, asked from the settings.
#[derive(Debug, Clone)]
pub(crate) struct Tried {
    id: String,
    since: Instant,
    /// What it answered, or why it did not. `None` while it is being asked.
    end: Option<Result<String, String>>,
}

impl Tried {
    pub(crate) fn is_over_for(&self, id: &str) -> bool {
        self.id == id && self.end.is_some()
    }
}

/// A smaller form of a model, looked for because the user asked for one.
#[derive(Debug, Clone)]
pub(crate) struct Looked {
    /// The model, as its row calls it.
    of: String,
    /// What there is, or why nothing. `None` while Argus looks.
    end: Option<Result<Small, String>>,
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

/// A model that Docker serves at `address`.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Smaller {
    name: String,
    address: String,
}

/// Why llama.blood does not run a model with this head; `None` when it does.
pub(crate) fn not_for_blood(head: &Head) -> Option<String> {
    if head.full {
        return Some("it is in its full form (safetensors)".into());
    }
    if head.experts {
        return Some("it is a mixture of experts".into());
    }
    if !FAMILIES.contains(&head.family.as_str()) {
        return Some(format!("it is of the kind {}", head.family));
    }
    if head.quality.is_some_and(|quality| !QUALITIES.contains(&quality)) {
        return Some("its numbers are stored in a form that llama.blood does not read (it reads Q4_K_M)".into());
    }
    if let Some(splits) = head.splits.as_deref().filter(|splits| !SPLITS.contains(splits)) {
        return Some(format!(
            "it splits text in a way that llama.blood does not know ({splits})"
        ));
    }
    // Its program for graphics cards is another one.
    let shape = head.shape.filter(|_| cfg!(any(target_os = "macos", test)))?;
    (!SHAPES.contains(&(shape.group, shape.size))).then(|| {
        format!(
            "it has no code for the shape of this model on a Mac ({} attention heads in groups of {}, of {} numbers each)",
            shape.heads, shape.group, shape.size
        )
    })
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
            ("POST", ["delete"]) => self.delete_fetched(&read::<Get>(call.body)?.id)?,
            ("POST", ["smaller"]) => self.look_for_smaller(read(call.body)?)?,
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
        self.settle();
        let saved = lock(&self.saved).clone();
        let memory = gguf::memory();
        let (path, missing) = match self.program(&saved) {
            Ok(path) => (Some(path.display().to_string()), None),
            Err(why) => (None, Some(format!("{why}."))),
        };
        let version = path.as_ref().map(|path| self.version(Path::new(path)));
        let (version, problem) = match version {
            Some(Ok(version)) => (version, None),
            Some(Err(why)) => (
                None,
                Some(format!("llama.blood does not start on this computer: {why}.")),
            ),
            None => (None, missing),
        };
        let offer = Offer::named(PROGRAM.id).ok().filter(|_| path.is_none());
        let offer = offer.map(
            |offer| json!({ "id": offer.id, "name": offer.name, "about": offer.about, "size": get::size(offer.bytes) }),
        );
        let models: Vec<Value> = saved.models.iter().map(|model| self.shown(model, memory)).collect();
        let mut all = json!({
            "on": saved.on,
            "program": { "set": saved.program, "path": path, "version": version, "problem": problem, "offer": offer },
            "idle_minutes": saved.idle_minutes,
            "disk_gb": saved.disk_gb,
            "memory_gb": gigabytes(memory),
            "models": models,
            "server": self.server.status(),
        });
        if all["server"]["state"] == "off" && all["program"]["path"].is_string() {
            all["server"]["text"] = json!(self.at_rest(&saved, all["program"]["version"].is_string()));
        }
        if let Some(last) = lock(&self.last).as_ref() {
            all["last"] = json!({
                "id": last.id,
                "model": last.model,
                "ok": last.why.is_none(),
                "text": last.text(),
                "minutes": last.at.elapsed().as_secs() / 60,
            });
        }
        if let Some(tried) = lock(&self.tried).as_ref() {
            let (state, text) = match &tried.end {
                None => ("asking", self.waiting(tried, &saved)),
                Some(Ok(text)) => ("ok", text.clone()),
                Some(Err(text)) => ("failed", text.clone()),
            };
            all["tried"] = json!({ "id": tried.id, "state": state, "text": text });
        }
        if let Some(getting) = lock(&self.getting).as_ref() {
            all["getting"] = getting.json();
        }
        if let Some(looked) = lock(&self.smaller).as_ref() {
            let (state, text) = match &looked.end {
                None => ("looking", "Argus asks Hugging Face for a smaller form of it."),
                Some(Ok(_)) => ("found", ""),
                Some(Err(why)) => ("none", why.as_str()),
            };
            all["smaller"] = json!({ "of": looked.of, "state": state, "text": text, "offer": null });
            if let Some(Ok(small)) = &looked.end {
                let added = saved.models.iter().find(|model| small.is(&model.served));
                all["smaller"]["offer"] = json!({
                    "id": small.id(),
                    "name": small.name(),
                    "about": small.about(),
                    "size": get::size(small.bytes),
                    "added": added.map(|model| &model.id),
                });
            }
        }
        if let Some(damage) = lock(&self.damage).as_ref() {
            all["settings_error"] = json!(damage);
        }
        all
    }

    /// What llama.blood is there for while it runs nothing. Most models are run by the program that
    /// keeps them, and then nothing is missing.
    fn at_rest(&self, saved: &Saved, works: bool) -> String {
        let works = if works { "It works" } else { "It is installed" };
        let (own, others): (Vec<&Model>, Vec<&Model>) = saved.models.iter().partition(|model| !model.file.is_empty());
        let only = "llama.blood is only for Llama and Qwen3 files";
        let whom = match (own.as_slice(), others.as_slice()) {
            ([], []) => return format!("{works}. Add a Llama or Qwen3 model below, or download one: it runs that."),
            ([], [one]) => {
                let keeper = self.keeper(&one.address).unwrap_or("another server");
                return format!("{works}, and has nothing to do: {keeper} runs {}. {only}.", one.name);
            }
            ([], _) => return format!("{works}, and has nothing to do: other programs run your models. {only}."),
            ([one], _) => one.name.clone(),
            (many, _) => format!("one of its {} models", many.len()),
        };
        let minutes = match saved.idle_minutes {
            1 => "a minute".to_string(),
            minutes => format!("{minutes} minutes"),
        };
        format!("{works}. It starts when you ask {whom}, and ends after {minutes} without a question.")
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
            shown["by"] = json!(self.keeper(&model.address));
            let there = is_there(&model.address);
            let root = there.then(|| self.docker(&model.address)).flatten();
            let head = root.as_ref().and_then(|root| self.kept(root, &model.served));
            let known = if head.is_some() { memory } else { 0 };
            let windows = model.windows(head.as_ref().unwrap_or(&Head::default()), known);
            shown["windows"] = json!(windows.into_iter().map(window).collect::<Vec<_>>());
            if !there {
                problem = Some(format!("No server answers at {} now. Start it there.", model.address));
            }
            if let Some(head) = head {
                shown["size_gb"] = json!(gigabytes(head.bytes));
                shown["needs_gb"] = json!(gigabytes(model.needs(&head)));
                problem = problem.or_else(|| model.too_big(&head, memory));
                if head.full {
                    shown["note"] = json!(FULL);
                    shown["smaller"] = can_be_smaller(&model.served, &model.address);
                }
            }
        } else {
            shown["file"] = json!(model.file);
            shown["by"] = json!("llama.blood");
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
                        "llama.blood does not run it, because {why}. Download another one, or run this one with another \
                         server on this computer and add it by the address of that server."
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
        self.offer_of(Path::new(file)).is_some()
    }

    fn offer_of(&self, file: &Path) -> Option<&'static Offer> {
        let own = self.own_models();
        MODELS.iter().find(|offer| file == own.join(offer.file))
    }

    /// Delete the model `id` that Argus fetched, or the part of it that came before a stop. What
    /// another program or the user keeps here has no such id.
    fn delete_fetched(&self, id: &str) -> Result<()> {
        let offer = MODELS.iter().find(|offer| offer.id == id);
        let offer = offer.with_context(|| format!("Argus did not download {id}, so it does not delete it"))?;
        // Kept to the end, so that no download of it begins now.
        let getting = lock(&self.getting);
        if getting.as_ref().is_some_and(|it| it.fetches(id)) {
            bail!("{} is being downloaded. Stop that first", offer.name);
        }
        let path = self.own_models().join(offer.file);
        let file = path.display().to_string();
        let mut gone = Vec::new();
        if lock(&self.saved).models.iter().any(|model| model.file == file) {
            self.save(|saved| {
                let (with_it, others) = saved.models.drain(..).partition(|model| model.file == file);
                (gone, saved.models) = (with_it, others);
                Ok(())
            })?;
        }
        gone.iter().for_each(|model| self.server.stop_if(&model.id));
        for file in [get::part(&path), path] {
            match std::fs::remove_file(&file) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => {
                    return Err(error).with_context(|| format!("{} could not be deleted", file.display()))
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Downloads that were stopped, each with what is here of it.
    fn stopped(&self) -> Vec<Value> {
        let now = lock(&self.getting).clone();
        let part = |offer: &'static Offer| {
            let path = self.own_models().join(offer.file);
            let bytes = std::fs::metadata(get::part(&path)).ok()?.len();
            let goes_on = now.as_ref().is_some_and(|it| it.fetches(offer.id));
            (!goes_on && !path.exists()).then(|| {
                let of = format!("The download was stopped after {} of {}.", get::size(bytes), get::size(offer.bytes));
                let next = if offer.runs() { " Download goes on from there." } else { "" };
                json!({ "from": "Argus", "name": offer.name, "add": null, "note": format!("{of}{next}"), "delete": offer.id })
            })
        };
        MODELS.iter().filter_map(part).collect()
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
        if let Some(root) = self.docker(address) {
            let model = Model::at(&docker::address(&root), served);
            let Some(head) = self.kept(&root, served) else {
                return model;
            };
            let known = Model::of_file(Path::new(""), Some(found::short(served)), &head, gguf::memory());
            return Model {
                name: known.name,
                window: known.window,
                // Only Docker passes on whether the model shall think.
                thinks: known.thinks,
                ..model
            };
        }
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
            ..model
        }
    }

    /// A model that was added by Docker's short address, before Argus knew that for Docker's, was
    /// never given its window there. It gets the address and the window that it would get now.
    pub(crate) fn settle(&self) {
        let short = |model: &&Model| model.file.is_empty() && !model.address.contains("/engines/");
        let old: Vec<Model> = lock(&self.saved).models.iter().filter(short).cloned().collect();
        for old in old {
            if !is_there(&old.address) || self.docker(&old.address).is_none() {
                continue;
            }
            let new = self.at(&old.address, &old.served);
            let set_by_user = old.window != Model::at("", "").window;
            let _ = self.save(|saved| {
                let same = saved.models.iter_mut().find(|model| model.id == old.id);
                if let Some(model) = same.filter(|model| model.address == old.address) {
                    model.address = new.address.clone();
                    model.window = if set_by_user { old.window } else { new.window };
                }
                Ok(())
            });
        }
    }

    /// The servers that may run here: each where it usually listens, and Docker where the user
    /// told it to.
    fn around(&self, saved: &Saved) -> Vec<(&'static str, String)> {
        let mut all = self.servers.clone();
        let set = saved.models.iter().filter(|model| model.file.is_empty());
        let set = set.filter_map(|model| docker::root(&model.address).map(String::from));
        let heard = (self.ports)()
            .into_iter()
            .map(|port| format!("http://127.0.0.1:{port}"));
        for root in set.chain(heard) {
            let address = docker::address(&root);
            let known = all.iter().any(|(_, other)| port(other) == port(&address));
            if !known && is_there(&address) && self.docker_list(&root).is_some() {
                all.push((found::DOCKER, address));
            }
        }
        all
    }

    /// `GET local-models/found`: what other programs keep here, each with the call that adds it,
    /// what runs already, and what could be fetched.
    fn found(&self) -> Value {
        let (saved, memory) = (lock(&self.saved).clone(), gguf::memory());
        let has_program = self.program(&saved).is_ok();
        let for_blood = has_program || Offer::named(PROGRAM.id).is_ok();
        // What was fetched or deleted a moment ago counts.
        lock(&self.dockers).clear();
        let around = self.around(&saved);
        let mut servers: Vec<(&str, &str, Vec<String>)> = around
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
            let own = self.offer_of(&it.path);
            let name = own.map_or(it.name.as_str(), |offer| offer.name);
            let mut row = json!({ "from": it.from, "name": name, "file": path, "add": null, "note": null });
            row["delete"] = json!(own.map(|offer| offer.id));
            let head = match it.full.clone().map_or_else(|| self.head(&path), Ok) {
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
            if let Some((address, name)) = served.as_ref().filter(|_| head.full) {
                row["smaller"] = can_be_smaller(name, address);
            }
            let (add, note) = match (&served, &why_not) {
                _ if model.too_big(&head, memory).is_some() => (Value::Null, model.too_big(&head, memory)),
                (served, None) if for_blood && (has_program || served.is_none()) => (json!({ "file": path }), None),
                (Some((address, name)), _) => (
                    json!({ "address": address, "served": name }),
                    by_its_own(it.from, model.window).or_else(|| head.full.then(|| FULL.to_string())),
                ),
                (None, why) => (Value::Null, Some(how_else(it.from, why.as_deref()))),
            };
            row["size_gb"] = json!(gigabytes(head.bytes));
            row["needs_gb"] = json!(gigabytes(model.needs(&head)));
            row["window"] = json!(model.window);
            row["added"] = json!(added(&|model| model.file == path
                || served.as_ref().is_some_and(
                    |(address, name)| port(&model.address) == port(address) && model.served == *name
                )));
            row["add"] = add;
            row["note"] = json!(note);
            files.push(row);
        }
        files.extend(self.stopped());
        for (from, address, names) in servers {
            files.extend(names.into_iter().map(|name| {
                json!({
                    "from": from,
                    "name": found::short(&name),
                    "address": address,
                    "added": added(&|model| port(&model.address) == port(address) && model.served == name),
                    "add": { "address": address, "served": name },
                    "note": by_its_own(from, Model::at(address, &name).window),
                })
            }));
        }
        let offers = MODELS.iter().filter(|offer| for_blood && offer.runs()).map(|offer| {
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
        // Docker fetches only what was shown with its size.
        let small = match lock(&self.smaller).as_ref().map(|looked| &looked.end) {
            Some(Some(Ok(small))) if small.id() == what.id => Some(small.clone()),
            _ => None,
        };
        let (getting, offer) = match &small {
            Some(small) => (Getting::new(small.id(), small.name(), small.bytes), None),
            None => {
                let offer = Offer::named(&what.id)?;
                (Getting::of(offer), Some(offer))
            }
        };
        let mut now = lock(&self.getting);
        if let Some(other) = now.as_ref().filter(|it| it.goes_on()) {
            bail!("{} is being fetched already", other.name);
        }
        let getting = Arc::new(getting);
        *now = Some(getting.clone());
        drop(now);
        let local = self.clone();
        std::thread::spawn(move || {
            let end = match (offer, small) {
                (Some(offer), _) => local.bring(offer, &getting),
                (None, Some(small)) => local.bring_by_docker(&small, &getting),
                (None, None) => Ok(()),
            };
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

    /// Docker keeps the model that it fetched, and serves it like its others.
    fn bring_by_docker(&self, small: &Small, getting: &Getting) -> Result<()> {
        docker::has_room(small, &self.home)?;
        docker::pull(&self.http, small, getting)?;
        lock(&self.dockers).clear();
        let address = docker::address(&small.root);
        let names = self.names_at(&address, Duration::from_secs(10))?;
        let served = names.into_iter().find(|name| small.is(name));
        let served = served.context("Docker fetched it, but does not have it in its list. Look again")?;
        if lock(&self.saved).models.iter().all(|model| model.served != served) {
            self.add(Add {
                address,
                served,
                ..Add::default()
            })?;
        }
        Ok(())
    }

    /// Look for a smaller form of a model that Docker serves. What came of it is in the state.
    fn look_for_smaller(self: &Arc<Self>, what: Smaller) -> Result<()> {
        let address = here(&what.address)?;
        let root = self.docker(&address);
        let root = root.with_context(|| format!("Docker does not answer at {address}. Start it, then try again"))?;
        if docker::published(&what.name).is_none() {
            bail!("Argus looks only for models that are published at Hugging Face");
        }
        let mut now = lock(&self.smaller);
        if now.as_ref().is_some_and(|looked| looked.end.is_none()) {
            bail!("Argus looks for a smaller form of another model now");
        }
        *now = Some(Looked {
            of: what.name.clone(),
            end: None,
        });
        drop(now);
        let local = self.clone();
        std::thread::spawn(move || {
            let page = docker::published(&what.name).unwrap_or_default();
            let end = docker::smaller(&local.web, &local.hub, &root, page);
            if let Some(looked) = lock(&local.smaller).as_mut() {
                looked.end = Some(end.map_err(|why| format!("{why:#}.")));
            }
        });
        Ok(())
    }

    /// What there is to say while the model that is being tried says nothing.
    fn waiting(&self, tried: &Tried, saved: &Saved) -> String {
        let model = saved.models.iter().find(|model| model.id == tried.id);
        let root = model
            .filter(|model| model.file.is_empty())
            .map(|model| self.docker(&model.address));
        if root.flatten().is_none() {
            return String::new();
        }
        let seconds = tried.since.elapsed().as_secs();
        format!(
            "Docker loads the model before it answers, which can take some minutes. {}:{:02} so far.",
            seconds / 60,
            seconds % 60
        )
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
        let list = self
            .json_at(&format!("{address}/models"), patience)
            .map_err(|error| anyhow!("no server answers at {address} ({error}). Start it, then try again"))?;
        let list = list["data"].as_array();
        let list = list.with_context(|| format!("what answers at {address} gives no list of models"))?;
        Ok(list
            .iter()
            .filter_map(|model| model["id"].as_str().map(String::from))
            .collect())
    }

    /// What a server on this computer answers to a question at `url`; null for what is no JSON.
    pub(crate) fn json_at(&self, url: &str, patience: Duration) -> Result<Value> {
        let asked = self.http.to(url).get(url).config();
        let answer = asked.timeout_global(Some(patience)).build().call()?;
        let mut body = Vec::new();
        answer.into_body().into_reader().take(LIST_MAX).read_to_end(&mut body)?;
        Ok(serde_json::from_slice(&body).unwrap_or_default())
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
            since: Instant::now(),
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

/// What the user has to know of a model that Docker keeps as its makers published it.
const FULL: &str =
    "Docker keeps it in its full form (safetensors), which takes the most memory and minutes to start. A \
                    smaller form of the same model (GGUF) takes about a third, and Docker runs that with llama.cpp.";

/// What the app sends to look for a smaller form of the model that Docker serves as `name`; null
/// when there is no page to begin at.
fn can_be_smaller(name: &str, address: &str) -> Value {
    match docker::published(name) {
        Some(_) => json!({ "name": name, "address": address }),
        None => Value::Null,
    }
}

/// The port of an address of this computer: what listens there is one server.
fn port(address: &str) -> Option<&str> {
    address.split('/').nth(2)?.rsplit_once(':').map(|(_, port)| port)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gguf::Shape;

    #[test]
    fn a_model_that_llama_blood_has_no_code_for_is_known_before_it_is_fetched() {
        let of = |heads, kept, size| {
            not_for_blood(&Head {
                family: "qwen3".into(),
                shape: Shape::of(heads, kept, size),
                splits: Some("qwen2".into()),
                ..Head::default()
            })
        };
        // Qwen3 1.7B, 4B and 8B; Llama 3.2 1B and 3B. Each was tried with llama.blood 1.0.0.
        for (heads, size) in [(16, 128), (32, 128), (32, 64), (24, 128)] {
            assert_eq!(of(heads, 8, size), None, "{heads} heads of {size}");
        }
        // Qwen3 14B and 32B, and others that ended at their start.
        for (heads, kept, size) in [(40, 8, 128), (64, 8, 128), (8, 8, 128), (16, 8, 64), (32, 8, 80)] {
            let why = of(heads, kept, size).unwrap();
            assert!(
                why.contains(&format!("in groups of {}, of {size}", heads / kept)),
                "{why}"
            );
        }
        // What the file does not say is left to llama.blood.
        assert_eq!(of(0, 0, 0), None);
        let other = Head {
            family: "llama".into(),
            splits: Some("tekken".into()),
            ..Head::default()
        };
        assert!(not_for_blood(&other).unwrap().contains("(tekken)"));
    }
}
