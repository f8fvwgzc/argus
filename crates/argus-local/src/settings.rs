//! What the user set (`<data dir>/local-models.json`), and the checks on it.

use crate::docker;
use crate::gguf::Head;
use crate::gigabytes;
use anyhow::{anyhow, bail, Context, Result};
use argus_providers::write_private;
use serde::{Deserialize, Serialize};
use std::path::Path;

const FILE: &str = "local-models.json";
/// How Codex and Argus tell a model of this computer from all others.
pub const LOCAL: &str = argus_providers::LOCAL;
const MODELS_MAX: usize = 50;
const TEXT_MAX: usize = 1_000;

/// Tokens that a prompt can have at least: below it the first request of Codex does not fit.
pub(crate) const WINDOW_MIN: u32 = 8_192;
const WINDOW_MAX: u32 = 1_000_000;
const WINDOWS: [u32; 6] = [65_536, 49_152, 32_768, 24_576, 16_384, 12_288];
/// The longest window that is chosen for a model which takes most of the memory, and the bytes
/// that stay free then.
const TIGHT: u32 = 16_384;
const SPARE: u64 = 500_000_000;
const REPLY: u32 = 4_096;
const REPLY_MIN: u32 = 256;
const REPLY_MAX: u32 = 65_536;
/// Tokens of a prompt that the server keeps in the room for the reply.
pub(crate) const REST: u32 = 256;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Saved {
    /// Codex and Argus offer the models.
    pub on: bool,
    /// Where `llama-blood-server` is; empty: looked for where programs are.
    pub program: String,
    /// The server ends when nobody asked it anything for so many minutes.
    pub idle_minutes: u32,
    /// Gigabytes of the disk for prompts that were read once. 0: none are kept.
    pub disk_gb: u32,
    pub models: Vec<Model>,
}

impl Default for Saved {
    fn default() -> Saved {
        Saved {
            on: true,
            program: String::new(),
            idle_minutes: 10,
            disk_gb: 8,
            models: Vec::new(),
        }
    }
}

/// A model on this computer: a file that Argus starts a server for, or one that a server
/// offers which runs here without Argus.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Model {
    /// Its name behind [`LOCAL`].
    pub id: String,
    /// As the user reads it.
    pub name: String,
    pub file: String,
    /// The address of the other server, and what it calls the model.
    pub address: String,
    pub served: String,
    /// Tokens of the longest conversation. At an `address` the reply is a part of them.
    pub window: u32,
    /// Tokens of the longest reply.
    pub reply: u32,
    /// It can think before it answers, and can be told not to.
    pub thinks: bool,
}

impl Model {
    pub(crate) fn slug(&self) -> String {
        format!("{LOCAL}{}", self.id)
    }

    /// Tokens that a prompt can have.
    pub(crate) fn prompt(&self) -> u32 {
        match self.file.is_empty() {
            true => self.window.saturating_sub(self.reply).max(self.window / 2),
            false => self.window,
        }
    }

    /// What its server calls it.
    pub(crate) fn at_server(&self) -> &str {
        match self.file.is_empty() {
            true => &self.served,
            false => stem(Path::new(&self.file)),
        }
    }

    /// Bytes of memory that it takes while its server runs.
    pub(crate) fn needs(&self, head: &Head) -> u64 {
        // At the address of another server the reply is a part of the window.
        let more = if self.file.is_empty() { 0 } else { self.reply + REST };
        let tokens = u64::from(self.window) + u64::from(more);
        let work = if head.full { docker::WORK } else { 0 };
        head.bytes + tokens * head.per_token + work
    }

    /// Why this computer, which has `memory`, cannot hold it.
    pub(crate) fn too_big(&self, head: &Head, memory: u64) -> Option<String> {
        let needs = self.needs(head);
        let room = match head.full {
            true => docker::room(memory),
            false => memory / 5 * 4,
        };
        if memory == 0 || needs <= room {
            return None;
        }
        let (name, needs, all) = (&self.name, gigabytes(needs), gigabytes(memory));
        if !head.full {
            return Some(format!(
                "{name} needs about {needs} GB of the {all} GB of memory that this computer has. Choose a shorter \
                 window for it, or a smaller model."
            ));
        }
        let shortest = Model {
            window: WINDOW_MIN,
            ..self.clone()
        };
        let advice = match shortest.needs(head) <= room {
            true => "Choose a shorter conversation for it, or a smaller form of the model.",
            false => "No length fits. A smaller form of the model takes about a third.",
        };
        Some(format!(
            "{name} is kept in its full form (safetensors). With {} tokens it needs about {needs} GB of memory, and \
             Docker's program for this form can use about {} of the {all} GB here. {advice}",
            self.window,
            gigabytes(room)
        ))
    }

    /// A model for the file `path`, which who keeps it calls `called`, with the longest window
    /// that leaves half of `memory` free.
    pub(crate) fn of_file(path: &Path, called: Option<&str>, head: &Head, memory: u64) -> Model {
        let called = plain(called.unwrap_or_else(|| stem(path)));
        let name = head.name.as_deref().unwrap_or(&called);
        let mut model = Model {
            id: id_of(&called),
            name: shown(name),
            // Docker runs the full form, and no file of it is a model of its own.
            file: match head.full {
                true => String::new(),
                false => path.display().to_string(),
            },
            reply: REPLY,
            thinks: head.thinks,
            ..Model::default()
        };
        let trained = head.trained.unwrap_or(WINDOW_MIN).max(WINDOW_MIN);
        let longest = |most: u32, room: u64| {
            let fits = |window: &u32| {
                let wider = Model {
                    window: *window,
                    ..model.clone()
                };
                *window <= trained.min(most) && wider.needs(head) <= room
            };
            WINDOWS.iter().copied().find(fits)
        };
        // When the weights alone take more than half, a conversation of some length is still
        // better than the shortest one.
        let tight = || longest(TIGHT, docker::room(memory).saturating_sub(SPARE)).filter(|_| head.full);
        model.window = longest(WINDOW_MAX, memory / 2).or_else(tight).unwrap_or(WINDOW_MIN);
        model
    }

    /// A model that the server at `address` calls `served`.
    pub(crate) fn at(address: &str, served: &str) -> Model {
        let short = plain(crate::found::short(served));
        Model {
            id: id_of(&short),
            name: shown(&short),
            address: address.to_string(),
            served: served.to_string(),
            window: 16_384,
            reply: REPLY,
            ..Model::default()
        }
    }

    /// The windows that this computer has the memory for, and what the model then takes of it.
    pub(crate) fn windows(&self, head: &Head, memory: u64) -> Vec<(u32, u64)> {
        let trained = head.trained.unwrap_or(WINDOW_MAX).max(WINDOW_MIN);
        let all = WINDOWS.iter().rev().filter(|window| **window <= trained);
        std::iter::once(&WINDOW_MIN)
            .chain(all)
            .map(|window| Model {
                window: *window,
                ..self.clone()
            })
            .filter(|model| model.too_big(head, memory).is_none())
            .map(|model| (model.window, model.needs(head)))
            .collect()
    }

    fn check(&self) -> Result<()> {
        if self.id.is_empty() || id_of(&self.id) != self.id {
            bail!("\"{}\" is no name that a model can have", self.id);
        }
        if self.name.trim().is_empty() {
            bail!("the model needs a name");
        }
        if [&self.name, &self.file, &self.served]
            .iter()
            .any(|text| text.len() > TEXT_MAX)
        {
            bail!("a name or a path is too long");
        }
        match (self.file.is_empty(), self.served.is_empty()) {
            (false, true) if Path::new(&self.file).is_absolute() => {}
            (true, false) => drop(here(&self.address)?),
            _ => bail!("the model needs a file, or the address of a server and the name it has there"),
        }
        if !(WINDOW_MIN..=WINDOW_MAX).contains(&self.window) {
            bail!(
                "the window has to be {WINDOW_MIN} tokens at least: the first request of Codex does not fit below it"
            );
        }
        if !(REPLY_MIN..=REPLY_MAX).contains(&self.reply) || self.reply > self.window / 2 {
            bail!("the longest answer has to be {REPLY_MIN} tokens at least, and half of the window at most");
        }
        Ok(())
    }
}

impl Saved {
    /// The stored settings, and why they could not be read.
    pub(crate) fn load(data_dir: &Path) -> (Saved, Option<String>) {
        let path = data_dir.join(FILE);
        let why = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<Saved>(&bytes) {
                Ok(saved) => return (saved, None),
                Err(error) => error.to_string(),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return (Saved::default(), None),
            Err(error) => error.to_string(),
        };
        let aside = data_dir.join(format!("{FILE}.unreadable"));
        let kept = match std::fs::copy(&path, &aside) {
            Ok(_) => format!(" The file was copied to {}.", aside.display()),
            Err(_) => String::new(),
        };
        let why = format!(
            "{} could not be read ({why}), so no local model is set.{kept}",
            path.display()
        );
        eprintln!("argus: warning: {why}");
        (Saved::default(), Some(why))
    }

    pub(crate) fn store(&self, data_dir: &Path) -> Result<()> {
        write_private(&data_dir.join(FILE), &serde_json::to_vec_pretty(self)?)
            .context("the settings of the local models were not saved")
    }

    pub(crate) fn check(&self) -> Result<()> {
        if !self.program.is_empty() && !Path::new(&self.program).is_absolute() {
            bail!("give the whole path of llama-blood-server, from / on");
        }
        if !(1..=24 * 60).contains(&self.idle_minutes) {
            bail!("the server can wait for 1 to 1440 minutes");
        }
        if self.disk_gb > 1_000 {
            bail!("the prompts that were read can take 1000 GB at most");
        }
        if self.models.len() > MODELS_MAX {
            bail!("{MODELS_MAX} models are the most");
        }
        self.models.iter().try_for_each(Model::check)
    }

    pub(crate) fn model(&self, slug: &str) -> Option<&Model> {
        let id = slug.strip_prefix(LOCAL)?;
        self.models.iter().find(|model| model.id == id)
    }

    /// Takes `model` in, under a name that no other one has.
    pub(crate) fn add(&mut self, mut model: Model) -> String {
        let first = model.id.clone();
        for count in 2.. {
            if self.models.iter().all(|other| other.id != model.id) {
                break;
            }
            model.id = format!("{first}-{count}");
        }
        let id = model.id.clone();
        self.models.push(model);
        id
    }
}

/// The address of a server on this computer, without a `/` at its end. What is asked there
/// never leaves the computer.
pub(crate) fn here(address: &str) -> Result<String> {
    let address = address.trim().trim_end_matches('/');
    let rest = address
        .strip_prefix("http://")
        .ok_or_else(|| anyhow!("the address has to begin with http://127.0.0.1"))?;
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (name, port) = match host.strip_prefix("[::1]") {
        Some(port) => ("127.0.0.1", port.strip_prefix(':').unwrap_or(port)),
        None => host.split_once(':').unwrap_or((host, "")),
    };
    let is_here = matches!(name, "localhost" | "127.0.0.1");
    if !is_here || !(port.is_empty() || port.parse::<u16>().is_ok_and(|port| port > 0)) {
        bail!("the address has to be one of this computer, such as http://127.0.0.1:8080/v1");
    }
    if path.contains(['?', '#', '@', ' ', '\\']) {
        bail!("the address must end with its path, such as /v1");
    }
    // What every one of these servers has its calls under.
    Ok(match path {
        "" => format!("{address}/v1"),
        _ => address.to_string(),
    })
}

fn stem(path: &Path) -> &str {
    path.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default()
}

/// The name of a model without its maker, and without what says that it is a GGUF file.
fn plain(name: &str) -> String {
    let name = name.rsplit('/').next().unwrap_or(name);
    ["-gguf:", "-GGUF:"]
        .iter()
        .fold(name.to_string(), |name, form| name.replace(form, ":"))
}

/// `name` in the letters that a model's name has in Codex.
fn id_of(name: &str) -> String {
    let mut id = String::new();
    for c in name.trim_end_matches(".gguf").chars().map(|c| c.to_ascii_lowercase()) {
        match c {
            'a'..='z' | '0'..='9' | '.' | '_' => id.push(c),
            _ if id.is_empty() || id.ends_with('-') => {}
            _ => id.push('-'),
        }
    }
    let id: String = id.chars().take(48).collect();
    match id.trim_matches(['-', '.', '_']) {
        "" => "model".to_string(),
        id => id.to_string(),
    }
}

/// A name in one line, without what its makers add for machines.
fn shown(name: &str) -> String {
    // Behind a colon stands the form of the model, as in `Q4_K_M`.
    let (name, form) = name.split_at(name.find(':').unwrap_or(name.len()));
    let words: Vec<&str> = name
        .split(|c: char| c.is_whitespace() || c == '_' || c.is_control())
        .filter(|word| !word.is_empty())
        .collect();
    let form = form.chars().filter(|c| !c.is_control());
    words.join(" ").chars().chain(form).take(60).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1_000_000_000;

    fn head(bytes: u64) -> Head {
        Head {
            family: "qwen3".into(),
            name: Some("Qwen3 4B Instruct".into()),
            trained: Some(40_960),
            per_token: 147_456,
            experts: false,
            thinks: true,
            quality: Some(15),
            bytes,
            ..Head::default()
        }
    }

    #[test]
    fn the_window_leaves_half_of_the_memory_free() {
        let window = |bytes: u64, memory: u64| {
            let model = Model::of_file(Path::new("/m/Qwen3-4B-Q4_K_M.gguf"), None, &head(bytes), memory);
            model.check().unwrap();
            assert!(model.window == WINDOW_MIN || model.needs(&head(bytes)) <= memory / 2);
            model.window
        };
        assert_eq!(window(5 * GB / 2, 17 * GB), 32_768);
        assert_eq!(window(5 * GB, 17 * GB), 16_384);
        assert_eq!(window(9 * GB, 17 * GB), WINDOW_MIN);
        // It was trained for 40,960.
        assert_eq!(window(5 * GB / 2, 68 * GB), 32_768);
        // The user can take more, as long as the rest of the computer has room.
        let of = |called| Model::of_file(Path::new("/m/2af3"), Some(called), &head(5 * GB / 2), 17 * GB);
        let model = of("ai/qwen3:4B-Q4_K_M");
        assert_eq!(
            (model.id.as_str(), model.name.as_str()),
            ("qwen3-4b-q4_k_m", "Qwen3 4B Instruct")
        );
        let windows = |memory: u64| -> Vec<u32> {
            let windows = model.windows(&head(5 * GB / 2), memory);
            windows.into_iter().map(|(window, _)| window).collect()
        };
        assert_eq!(windows(17 * GB), [8_192, 12_288, 16_384, 24_576, 32_768]);
        assert_eq!(windows(8 * GB), [8_192, 12_288, 16_384]);
        assert!(windows(4 * GB).is_empty());
    }

    #[test]
    fn a_model_has_a_name_that_codex_takes() {
        let ids = [
            ("Qwen3-4B-Q4_K_M", "qwen3-4b-q4_k_m"),
            ("qwen3:8b", "qwen3-8b"),
            ("  Mistral Nemo (12B)", "mistral-nemo-12b"),
            ("日本語", "model"),
        ];
        for (name, id) in ids {
            assert_eq!(id_of(name), id);
            assert_eq!(id_of(id), id, "a name that was made is one");
        }
        let mut saved = Saved::default();
        let add = |saved: &mut Saved| saved.add(Model::at("http://127.0.0.1:1234/v1", "qwen/qwen3-8b"));
        assert_eq!(
            [add(&mut saved), add(&mut saved), add(&mut saved)],
            ["qwen3-8b", "qwen3-8b-2", "qwen3-8b-3"]
        );
        saved.check().unwrap();
        assert_eq!(saved.model("local/qwen3-8b-2").unwrap().served, "qwen/qwen3-8b");
        assert_eq!((saved.model("qwen3-8b"), saved.model("local/none")), (None, None));
    }

    #[test]
    fn only_a_server_of_this_computer_is_asked() {
        for (address, is) in [
            ("http://127.0.0.1:1234", "http://127.0.0.1:1234/v1"),
            (" http://localhost:11434/v1/ ", "http://localhost:11434/v1"),
            ("http://[::1]:8080/v1", "http://[::1]:8080/v1"),
        ] {
            assert_eq!(here(address).unwrap(), is);
        }
        for address in [
            "https://api.openai.com/v1",
            "http://192.168.1.9:8080/v1",
            "http://127.0.0.1.example.com/v1",
            "http://127.0.0.1@example.com/v1",
            "http://localhost:80:80/v1",
            "http://127.0.0.1:1234/v1?to=x",
            "127.0.0.1:8080",
            "file:///etc/passwd",
        ] {
            assert!(here(address).is_err(), "{address}");
        }
    }

    #[test]
    fn settings_are_checked_and_come_back() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Saved::load(dir.path()), (Saved::default(), None));
        let mut saved = Saved::default();
        saved.add(Model::of_file(Path::new("/m/a.gguf"), None, &head(GB), 17 * GB));
        saved.check().unwrap();
        saved.store(dir.path()).unwrap();
        assert_eq!(Saved::load(dir.path()), (saved.clone(), None));
        // A later version can have written more into it.
        std::fs::write(
            dir.path().join(FILE),
            r#"{"on":false,"more":1,"models":[{"id":"a","new":2}]}"#,
        )
        .unwrap();
        assert!(!Saved::load(dir.path()).0.on);
        std::fs::write(dir.path().join(FILE), "{").unwrap();
        let (back, why) = Saved::load(dir.path());
        assert_eq!(back, Saved::default());
        assert!(why.unwrap().contains("local-models.json.unreadable"));

        let refuses = |change: fn(&mut Saved)| {
            let mut other = saved.clone();
            change(&mut other);
            other.check().unwrap_err().to_string()
        };
        assert!(refuses(|s| s.models[0].window = 2_000).contains("window"));
        assert!(refuses(|s| s.models[0].reply = 30_000).contains("half of the window"));
        assert!(refuses(|s| s.models[0].file = "a.gguf".into()).contains("needs a file"));
        assert!(refuses(|s| s.models[0].id = "A b".into()).contains("no name"));
        assert!(refuses(|s| s.program = "llama".into()).contains("whole path"));
        assert!(refuses(|s| s.idle_minutes = 0).contains("minutes"));
    }
}
