//! Docker's model runner: whether it is Docker that serves an address, what it says of the models
//! it keeps, a smaller form of one that it can fetch, and what its errors mean.
//!
//! Docker keeps a model in one of two forms. A GGUF file runs with llama.cpp. The full form that
//! makers publish (safetensors) runs on a Mac with vllm-metal, which wants all of it in memory and
//! does not start when the longest conversation has no room beside it.

use crate::get::{self, Getting};
use crate::gguf::Head;
use crate::settings::Model;
use crate::{found, gigabytes, gist, TURN};
use anyhow::{anyhow, bail, Context, Result};
use argus_core::process;
use argus_providers::outbound::{self, in_turns};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read};
use std::process::Command;
use std::time::{Duration, Instant};

/// Bytes that vllm-metal works in, beside the weights and the conversation.
pub(crate) const WORK: u64 = 600_000_000;
/// The numbers of the smaller form have about four bits each.
const QUALITY: &str = "Q4_K_M";
/// More memory for a token than any model takes.
const PER_TOKEN_MAX: u64 = 1 << 30;
const PORTS_MAX: usize = 8;
/// Databases write a line into their logs when somebody asks them for a page.
const NOT_THESE: [u16; 8] = [2_375, 3_306, 5_432, 6_379, 6_443, 9_200, 11_211, 27_017];
const LSOF_MAX: Duration = Duration::from_secs(3);
/// Hugging Face answers soon or not at all.
const PAGE_WAIT: Duration = Duration::from_secs(15);
const PAGE_MAX: u64 = 4 * 1024 * 1024;
/// While Docker fetches it tells how far it is; while it puts the file away it is silent.
const SILENCE: Duration = Duration::from_secs(600);

/// Where Docker's own calls begin, if it is Docker that serves models at `address`.
pub(crate) fn root(address: &str) -> Option<&str> {
    let front = address.strip_suffix("/v1")?;
    let root = front.split_once("/engines").map_or(front, |(root, _)| root);
    (root.matches('/').count() == 2).then_some(root)
}

/// Where Docker, whose own calls begin at `root`, serves its models.
pub(crate) fn address(root: &str) -> String {
    format!("{root}/engines/v1")
}

/// Ports of this computer alone at which Docker listens: the user can choose any for the models.
pub(crate) fn ports() -> Vec<u16> {
    if !cfg!(target_os = "macos") {
        return Vec::new();
    }
    let mut command = Command::new("/usr/sbin/lsof");
    command.args(["-nP", "-a", "-iTCP@127.0.0.1", "-sTCP:LISTEN"]);
    command.args(["-c", "com.docker", "-c", "docker", "-Fn"]);
    match process::output(command, LSOF_MAX) {
        Ok(said) => ports_in(&said.stdout),
        Err(_) => Vec::new(),
    }
}

fn ports_in(said: &str) -> Vec<u16> {
    let names = said.lines().filter_map(|line| line.strip_prefix('n'));
    let mut ports: Vec<u16> = names
        .filter_map(|name| name.rsplit_once(':')?.1.parse().ok())
        .filter(|port| !NOT_THESE.contains(port))
        .collect();
    ports.sort_unstable();
    ports.dedup();
    ports.truncate(PORTS_MAX);
    ports
}

/// A model in Docker's own list.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Kept {
    pub names: Vec<String>,
    /// It is in the full form.
    pub full: bool,
    pub bytes: u64,
}

/// What Docker answers to `GET /models`. No other server has a list like it there.
pub(crate) fn list(answer: &Value) -> Option<Vec<Kept>> {
    let kept = |model: &Value| {
        let config = &model["config"];
        // Of a model that another tool packed, the same is one step further in.
        let word = |key: &str| {
            let word = config[key].as_str().or_else(|| config["config"][key].as_str());
            word.unwrap_or_default()
        };
        let tags = model["tags"].as_array().into_iter().flatten();
        Kept {
            names: tags
                .filter_map(|tag| Some(found::short(tag.as_str()?).to_string()))
                .collect(),
            full: word("format") == "safetensors",
            bytes: bytes(word("size")),
        }
    };
    Some(answer.as_array()?.iter().map(kept).collect())
}

/// `15.23GB` or `256.35 MiB` in bytes; 0 for what is no size.
fn bytes(size: &str) -> u64 {
    let end = size
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(size.len());
    let (number, unit) = size.split_at(end);
    let unit: f64 = match unit.trim() {
        "MB" => 1e6,
        "GB" => 1e9,
        "TB" => 1e12,
        "MiB" => 1024.0 * 1024.0,
        "GiB" => 1024.0 * 1024.0 * 1024.0,
        _ => return 0,
    };
    number.parse::<f64>().map_or(0, |number| (number * unit) as u64)
}

/// What the settings of a model in its full form say of it; its weights have `bytes`.
pub(crate) fn head(config: &Value, bytes: u64) -> Head {
    // A model that also sees has those of its words apart.
    let words = Some(&config["text_config"])
        .filter(|it| it.is_object())
        .unwrap_or(config);
    let number = |key: &str| words[key].as_u64().unwrap_or(0);
    let heads = number("num_attention_heads").max(1);
    let kept = words["num_key_value_heads"].as_u64().unwrap_or(heads);
    let wide = words["head_dim"].as_u64().unwrap_or(number("hidden_size") / heads);
    let layers = number("num_hidden_layers");
    Head {
        family: config["model_type"].as_str().unwrap_or_default().to_string(),
        trained: u32::try_from(number("max_position_embeddings"))
            .ok()
            .filter(|tokens| *tokens > 0),
        // Two numbers of two bytes each.
        per_token: [layers, kept, wide]
            .iter()
            .fold(4, |all: u64, more| all.saturating_mul(*more))
            .min(PER_TOKEN_MAX),
        bytes,
        full: true,
        ..Head::default()
    }
}

/// Bytes that vllm-metal can use: nine tenths of what macOS leaves to models, which is about three
/// quarters of `memory`, and more on a Mac with much of it.
pub(crate) fn room(memory: u64) -> u64 {
    // Elsewhere the full form runs on a graphics card, which has a memory of its own.
    if !cfg!(any(target_os = "macos", test)) {
        return u64::MAX;
    }
    memory / 100 * if memory < 34_000_000_000 { 67 } else { 76 }
}

/// Why `model` did not start in Docker, when that is what Docker `said`.
pub(crate) fn failed(said: &str, model: &Model, head: Option<&Head>, memory: u64) -> Option<String> {
    let (_, why) = said.split_once("unable to load runner")?;
    let program = why.split_once("ready: ").map_or("", |(_, rest)| rest);
    let program = program.split([' ', ':']).next().unwrap_or_default();
    let is_name = (1..20).contains(&program.len())
        && program
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b));
    let program = if is_name { program } else { "its program" };
    let log = "The command `docker model logs` shows what Docker wrote about it.";
    let name = &model.name;
    let full = program.starts_with("vllm") || head.is_some_and(|head| head.full);
    if !full || !why.contains("ready: ") {
        let why = gist(why.trim_start_matches([':', ' ']));
        return Some(format!("Docker could not start {name}. It said: {why} {log}"));
    }
    // Only when there is little room left.
    let is_tight = |head: &&Head| memory > 0 && model.needs(head) > room(memory) / 5 * 4;
    let memory = head.filter(is_tight).map(|head| {
        format!(
            " The likely reason is memory: with {} tokens it needs about {} GB, and {program} can use about {} of the \
             {} GB here.",
            model.window,
            gigabytes(model.needs(head)),
            gigabytes(room(memory)),
            gigabytes(memory)
        )
    });
    Some(format!(
        "Docker could not start {name}. It keeps the model in its full form (safetensors) and runs that with {program}, \
         which ended before it was ready.{} Choose a shorter conversation for it, or a smaller form of the model. {log}",
        memory.unwrap_or_default()
    ))
}

/// A smaller form of a model that Docker can fetch from Hugging Face.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Small {
    /// Where the calls of the Docker begin that shall fetch it.
    pub root: String,
    /// Who made it, and its name there.
    page: String,
    license: String,
    pub bytes: u64,
}

impl Small {
    pub(crate) fn id(&self) -> String {
        format!("docker:{}", self.page)
    }

    pub(crate) fn name(&self) -> String {
        let name = self.page.rsplit('/').next().unwrap_or_default();
        format!("{}, smaller form", name.trim_end_matches("-GGUF"))
    }

    /// Where it comes from, and its license.
    pub(crate) fn about(&self) -> String {
        format!("huggingface.co/{}, {}", self.page, self.license)
    }

    /// What Docker is asked for.
    fn wanted(&self) -> String {
        format!("huggingface.co/{}:{QUALITY}", self.page)
    }

    /// Whether `name`, which Docker has in its list, is this one.
    pub(crate) fn is(&self, name: &str) -> bool {
        found::short(name).eq_ignore_ascii_case(&self.wanted())
    }
}

/// Who published the model that Docker calls `name`, and its name there, when that is at Hugging
/// Face.
pub(crate) fn published(name: &str) -> Option<(&str, &str)> {
    let name = found::short(name);
    let page = ["huggingface.co/", "hf.co/"]
        .iter()
        .find_map(|site| name.strip_prefix(site))?;
    let (maker, model) = page.split(':').next()?.split_once('/')?;
    [maker, model]
        .iter()
        .all(|part| is_plain(part))
        .then_some((maker, model))
}

/// A part of a page's name with nothing in it that means something in an address.
fn is_plain(part: &str) -> bool {
    (1..=96).contains(&part.len())
        && !part.starts_with('.')
        && part.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
}

/// Asks Hugging Face (`site`) for a smaller form of `model` by `maker`: the maker's own, or one of
/// those who publish them for many models.
pub(crate) fn smaller(http: &outbound::Client, site: &str, root: &str, (maker, model): (&str, &str)) -> Result<Small> {
    let pages = [
        format!("{maker}/{model}-GGUF"),
        format!("unsloth/{model}-GGUF"),
        format!("bartowski/{model}-GGUF"),
        format!("bartowski/{maker}_{model}-GGUF"),
        format!("lmstudio-community/{model}-GGUF"),
    ];
    for page in pages {
        let url = format!("{site}/api/models/{page}?blobs=true");
        let asked = http.to(&url).get(&url).config();
        let asked = asked.timeout_global(Some(PAGE_WAIT)).build();
        let answer = asked
            .call()
            .map_err(|error| anyhow!("huggingface.co cannot be reached ({error})"))?;
        match answer.status().as_u16() {
            200 => {}
            // It says so of a page that does not exist, and of one that is not for everybody.
            401 | 403 | 404 => continue,
            status => bail!("huggingface.co gave no answer (HTTP {status}). Try it again later"),
        }
        let mut body = Vec::new();
        answer.into_body().into_reader().take(PAGE_MAX).read_to_end(&mut body)?;
        let about: Value = serde_json::from_slice(&body).unwrap_or_default();
        let Some(bytes) = taken(&about["siblings"]).filter(|_| about["gated"] == false) else {
            continue;
        };
        // Its name as its maker writes it.
        let id = about["id"].as_str().filter(|id| id.eq_ignore_ascii_case(&page));
        let license = about["cardData"]["license"].as_str().unwrap_or_default();
        return Ok(Small {
            root: root.to_string(),
            page: id.unwrap_or(&page).to_string(),
            license: match license {
                "apache-2.0" => "Apache 2.0".into(),
                "mit" => "MIT".into(),
                "" => "its license is on that page".into(),
                other => format!("license {}", other.chars().take(40).collect::<String>()),
            },
            bytes,
        });
    }
    bail!("Hugging Face has no smaller form of {model} that Docker can take: none from {maker}, unsloth, bartowski or LM Studio")
}

/// Bytes of the model that Docker takes from a page with these files. It takes every file with
/// [`QUALITY`] in its name, so a page that has the model twice gives one that does not run.
fn taken(files: &Value) -> Option<u64> {
    let mut all = Vec::new();
    for file in files.as_array()? {
        let name = file["rfilename"].as_str()?.to_lowercase();
        let name = name.rsplit('/').next().unwrap_or_default();
        if let Some(name) = name.strip_suffix(".gguf").filter(|name| is_quality(name)) {
            all.push((name.to_string(), file["size"].as_u64()?));
        }
    }
    let bytes = all.iter().map(|(_, bytes)| bytes).sum();
    let whole = match all.as_slice() {
        [] => false,
        [(name, _)] if part(name).is_none() => true,
        // One model in parts: each has the same beginning, and none is missing.
        parts => {
            let first = part(&parts[0].0);
            first.is_some_and(|(_, count)| count == parts.len()) && parts.iter().all(|(name, _)| part(name) == first)
        }
    };
    (whole && bytes > 0).then_some(bytes)
}

fn is_quality(name: &str) -> bool {
    let quality = QUALITY.to_lowercase();
    !name.contains("mmproj")
        && ['-', '.', '_'].iter().any(|mark| {
            let rest = name.split_once(&format!("{mark}{quality}")).map(|(_, rest)| rest);
            rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(['-', '.', '_']))
        })
}

/// What `model-00001-of-00003` is a part of, and how many there are.
fn part(name: &str) -> Option<(&str, usize)> {
    let (front, count) = name.rsplit_once("-of-")?;
    let (front, number) = front.rsplit_once('-')?;
    number.parse::<usize>().ok()?;
    Some((front, count.parse().ok()?))
}

/// Lets Docker fetch `small`. It keeps what came when it is stopped.
pub(crate) fn pull(http: &outbound::Client, small: &Small, getting: &Getting) -> Result<()> {
    let url = format!("{}/models/create", small.root);
    let wish = json!({ "from": small.wanted() }).to_string();
    let asked = http.to(&url).post(&url).header("Content-Type", "application/json");
    let answer = asked
        .header("Accept", "application/json")
        .send(wish.as_bytes())
        .map_err(|error| anyhow!("Docker does not answer ({error})"))?;
    let status = answer.status().as_u16();
    let mut from = BufReader::new(answer.into_body().into_reader());
    if status != 200 {
        let mut text = Vec::new();
        from.take(4_000).read_to_end(&mut text)?;
        let text = gist(&String::from_utf8_lossy(&text));
        bail!("Docker did not fetch it (HTTP {status}): {text}");
    }
    let (mut line, mut heard, mut last) = (Vec::new(), Instant::now(), String::new());
    let mut parts: HashMap<String, u64> = HashMap::new();
    loop {
        getting.has(parts.values().sum())?;
        match in_turns(TURN, || from.read_until(b'\n', &mut line)) {
            Ok(0) if line.is_empty() && last.is_empty() => {
                bail!("Docker broke off. Start it again: it goes on where it was")
            }
            Ok(0) if line.is_empty() => bail!("Docker did not fetch it: {last}"),
            Ok(_) => heard = Instant::now(),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock && heard.elapsed() < SILENCE => continue,
            Err(error) => bail!("Docker broke off ({error}). Start it again: it goes on where it was"),
        }
        let said = String::from_utf8_lossy(&std::mem::take(&mut line)).trim().to_string();
        let told: Value = serde_json::from_str(&said).unwrap_or_default();
        let message = told["message"].as_str().unwrap_or_default();
        match told["type"].as_str() {
            Some("success") => return Ok(()),
            Some("error") => bail!("Docker did not fetch it: {}", gist(message)),
            Some(_) => {
                if let Some(part) = told["layer"]["id"].as_str() {
                    parts.insert(part.to_string(), told["layer"]["current"].as_u64().unwrap_or(0));
                }
            }
            // What goes wrong later comes as plain text.
            None if !said.is_empty() => last = gist(&said),
            None => {}
        }
    }
}

/// Room on the disk for `small` where Docker keeps its models.
pub(crate) fn has_room(small: &Small, home: &std::path::Path) -> Result<()> {
    get::has_room(&home.join(".docker"), small.bytes).context("Docker cannot fetch it")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(window: u32) -> Model {
        Model {
            name: "Coder 7B".into(),
            window,
            ..Model::at("http://127.0.0.1:9777/engines/v1", "hf.co/maker/coder-7b")
        }
    }

    #[test]
    fn docker_is_known_by_its_addresses_and_its_list() {
        for address in ["/v1", "/engines/v1", "/engines/llama.cpp/v1"] {
            let address = format!("http://127.0.0.1:9777{address}");
            assert_eq!(root(&address), Some("http://127.0.0.1:9777"), "{address}");
        }
        assert_eq!(root("http://127.0.0.1:1234/api/v1"), None);
        assert_eq!(root("http://127.0.0.1:1234/other"), None);
        let all = list(&json!([
            { "id": "sha256:1", "tags": ["huggingface.co/maker/coder-7b:latest"],
              "config": { "format": "safetensors", "size": "15.23GB" } },
            { "id": "sha256:2", "tags": ["docker.io/ai/small:latest", "ai/small:Q4"], "config": { "config": { "format": "gguf" }, "size": "256.5 MiB" } },
            { "id": "sha256:3", "config": null }
        ]))
        .unwrap();
        assert_eq!(all[0].names, ["huggingface.co/maker/coder-7b"]);
        assert!(all[0].full && !all[1].full && !all[2].full);
        assert_eq!(
            (all[0].bytes, all[1].bytes, all[2].bytes),
            (15_230_000_000, 268_959_744, 0)
        );
        assert_eq!(list(&json!([])), Some(Vec::new()));
        assert_eq!(list(&json!({ "object": "list", "data": [] })), None);
    }

    #[test]
    fn the_ports_of_docker_are_read_without_those_of_databases() {
        let said =
            "p812\nf33\nn127.0.0.1:9777\nf34\nn127.0.0.1:5432\np900\nf3\nn127.0.0.1:12434\nn127.0.0.1:9777\nnx\n";
        assert_eq!(ports_in(said), [9_777, 12_434]);
        assert!(ports_in("").is_empty());
    }

    #[test]
    fn a_model_in_its_full_form_says_what_it_needs() {
        let config = json!({ "model_type": "qwen2", "hidden_size": 3584, "num_attention_heads": 28,
            "num_hidden_layers": 28, "num_key_value_heads": 4, "max_position_embeddings": 32768 });
        let it = head(&config, 15_230_000_000);
        assert_eq!((it.per_token, it.trained, it.full), (57_344, Some(32_768), true));
        let inner = head(&json!({ "model_type": "sees", "text_config": config }), 1);
        assert_eq!((inner.per_token, inner.family.as_str()), (57_344, "sees"));
        let wild = json!({ "num_hidden_layers": u64::MAX, "num_attention_heads": 9, "head_dim": u64::MAX });
        assert_eq!(head(&wild, 1).per_token, PER_TOKEN_MAX);

        // 24 GB: the longest conversation has no room, half of it may have some.
        let memory = 24 << 30;
        assert!(model(32_768).too_big(&it, memory).is_some());
        assert!(model(16_384).too_big(&it, memory).is_none());
        let why = model(8_192).too_big(&it, 16 << 30).unwrap();
        assert!(
            why.contains("full form") && why.contains("11.5 of the 17.2 GB"),
            "{why}"
        );
        assert_eq!(model(8_192).too_big(&it, 0), None, "nothing is known of this computer");
    }

    #[test]
    fn why_a_model_did_not_start_is_said_in_plain_words() {
        let said = "unable to load runner: error waiting for runner to be ready: vllm-metal terminated unexpectedly: \
                    vllm-metal failed: e \"/Users/sam/.docker/model-runner/vllm-metal/lib/core_client.py\", line 535, in \
                    __init__\n(APIServer pid=30588)     with launch_core_engines(\nRuntimeError: Engine core \
                    initialization failed.";
        let head = head(
            &json!({ "num_hidden_layers": 28, "num_attention_heads": 4, "head_dim": 128 }),
            15_230_000_000,
        );
        let why = failed(said, &model(16_384), Some(&head), 24 << 30).unwrap();
        assert!(
            why.starts_with("Docker could not start Coder 7B. It keeps the model in its full form"),
            "{why}"
        );
        assert!(why.contains("with 16384 tokens it needs about 16.8 GB"), "{why}");
        assert!(
            why.contains("vllm-metal can use about 17.3 of the 25.8 GB here"),
            "{why}"
        );
        assert!(!why.contains("/Users/") && !why.contains("pid"), "{why}");
        let why = failed(said, &model(16_384), None, 0).unwrap();
        assert!(why.contains("full form") && !why.contains("likely"), "{why}");
        let why = failed(said, &model(16_384), Some(&head), 64 << 30).unwrap();
        assert!(!why.contains("likely"), "there is room enough: {why}");
        let said = "unable to load runner: backend vllm-metal is not installed";
        let why = failed(said, &model(16_384), Some(&head), 24 << 30).unwrap();
        assert!(why.contains("It said: backend vllm-metal is not installed"), "{why}");

        let said =
            "unable to load runner: error waiting for runner to be ready: llama.cpp failed: unknown architecture";
        let why = failed(said, &model(16_384), None, 24 << 30).unwrap();
        assert!(why.contains("llama.cpp failed: unknown architecture"), "{why}");
        assert_eq!(failed("out of memory", &model(16_384), None, 0), None);
    }

    #[test]
    fn docker_gets_one_model_from_a_page_or_none() {
        let files = |names: &[(&str, u64)]| {
            let files = names
                .iter()
                .map(|(name, size)| json!({ "rfilename": name, "size": size }));
            taken(&Value::Array(files.collect()))
        };
        let (one, readme) = (("Coder-7B-Q4_K_M.gguf", 40), ("README.md", 1));
        assert_eq!(files(&[readme, one, ("Coder-7B-Q4_K_S.gguf", 30)]), Some(40));
        assert_eq!(
            files(&[one, ("mmproj-Q4_K_M.gguf", 5)]),
            Some(40),
            "the eyes of one that sees"
        );
        let parts = [
            ("q/coder-q4_k_m-00001-of-00002.gguf", 30),
            ("q/coder-q4_k_m-00002-of-00002.gguf", 9),
        ];
        assert_eq!(files(&parts), Some(39));
        assert_eq!(files(&parts[..1]), None, "a part is missing");
        assert_eq!(files(&[one, parts[0], parts[1]]), None, "the model is there twice");
        assert_eq!(files(&[readme]), None);
        assert_eq!(files(&[("Coder-Q4_K_MX.gguf", 30)]), None);
    }

    #[test]
    fn only_a_page_of_hugging_face_is_asked_for() {
        let coder = Some(("maker", "coder-7b"));
        assert_eq!(published("huggingface.co/maker/coder-7b:latest"), coder);
        assert_eq!(published("hf.co/maker/coder-7b:BF16"), coder);
        for other in [
            "ai/qwen3",
            "huggingface.co/coder",
            "hf.co/a/b/c",
            "hf.co/../x",
            "hf.co/a/b?x=1",
        ] {
            assert_eq!(published(other), None, "{other}");
        }
    }
}
