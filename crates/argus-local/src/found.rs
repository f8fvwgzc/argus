//! Models that other programs keep on this computer: files that can be run as they are, and
//! servers that run already.

use crate::docker;
use crate::gguf::Head;
use serde_json::Value;
use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};

const FILES_MAX: usize = 200;
/// Folders below the one where a program keeps its models.
const DEEP: usize = 6;
/// A list of what a program keeps is short.
const LIST_MAX: u64 = 4 * 1024 * 1024;
/// The settings of a model are short; the list of its words is not.
const SETTINGS_MAX: u64 = 256 * 1024;

pub(crate) const DOCKER: &str = "Docker";
pub(crate) const OLLAMA: &str = "Ollama";
pub(crate) const LM_STUDIO: &str = "LM Studio";

/// Servers of models, where each listens when nobody told it another port.
pub(crate) const SERVERS: [(&str, &str); 4] = [
    (DOCKER, "http://127.0.0.1:12434/engines/v1"),
    (OLLAMA, "http://127.0.0.1:11434/v1"),
    (LM_STUDIO, "http://127.0.0.1:1234/v1"),
    ("Port 8080", "http://127.0.0.1:8080/v1"),
];

/// A name as Docker's user knows it, without the place that Docker takes it from when none is said.
pub(crate) fn short(name: &str) -> &str {
    let name = ["index.docker.io/", "docker.io/"]
        .iter()
        .find_map(|start| name.strip_prefix(start))
        .unwrap_or(name);
    name.strip_suffix(":latest").unwrap_or(name)
}

/// A model file that is here.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Found {
    /// Who keeps it, as the user knows that program.
    pub from: &'static str,
    /// What that program calls it.
    pub name: String,
    pub path: PathBuf,
    /// What its settings say, when it is no GGUF file but in the form that its makers publish.
    pub full: Option<Head>,
}

/// The model files of the user with the folder `home`; `own` is where Argus keeps those that it
/// fetched, and `set` reads the environment, where a program may have been told another place.
pub(crate) fn files(home: &Path, own: &Path, set: &dyn Fn(&str) -> Option<PathBuf>) -> Vec<Found> {
    let at = |name: &str, usual: &str| set(name).unwrap_or_else(|| home.join(usual));
    let hub = set("HF_HUB_CACHE").or_else(|| set("HF_HOME").map(|home| home.join("hub")));
    let mut found = Vec::new();
    docker(home, &mut found);
    ollama(&at("OLLAMA_MODELS", ".ollama/models"), &mut found);
    let caches = match cfg!(target_os = "macos") {
        true => "Library/Caches/llama.cpp",
        false => ".cache/llama.cpp",
    };
    for (from, folder) in [
        ("Argus", own.to_path_buf()),
        (
            "Hugging Face",
            hub.unwrap_or_else(|| home.join(".cache/huggingface/hub")),
        ),
        (LM_STUDIO, home.join(".lmstudio/models")),
        (LM_STUDIO, home.join(".cache/lm-studio/models")),
        ("llama.cpp", at("LLAMA_CACHE", caches)),
    ] {
        below(&folder, DEEP, &mut |path| {
            let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
            if let Some(name) = name.strip_suffix(".gguf").filter(|name| is_whole(name)) {
                found.push(Found {
                    from,
                    name: name.to_string(),
                    path: path.to_path_buf(),
                    full: None,
                });
            }
        });
    }
    // The same file under two names is one model.
    let mut seen = HashSet::new();
    found.retain(|it| it.path.canonicalize().is_ok_and(|path| seen.insert(path)));
    found.truncate(FILES_MAX);
    found
}

/// A file that is a model: neither a part of one nor the eyes of one that sees.
fn is_whole(name: &str) -> bool {
    !name.contains("-of-0") && !name.to_lowercase().contains("mmproj")
}

/// Docker's model runner: a list of models, each with the sums of its files.
pub(crate) fn docker(home: &Path, found: &mut Vec<Found>) {
    let store = home.join(".docker/models");
    let Some(list) = json(&store.join("models.json")) else {
        return;
    };
    for model in list["models"].as_array().into_iter().flatten() {
        let tag = model["tags"][0].as_str().unwrap_or("model");
        let files = model["files"].as_array().into_iter().flatten();
        let blobs = files.filter_map(|file| sum(file.as_str()?));
        // Its license, its template and its settings are files of the model as well.
        let blobs: Vec<PathBuf> = blobs.map(|sum| store.join("blobs/sha256").join(sum)).collect();
        let whole = blobs.iter().find(|path| is_model(path));
        let model = match whole {
            Some(path) => Some((path.clone(), None)),
            None => full(&blobs).map(|(path, head)| (path, Some(head))),
        };
        found.extend(model.map(|(path, full)| Found {
            from: DOCKER,
            name: short(tag).to_string(),
            path,
            full,
        }));
    }
}

/// A model in the form that its makers publish: its weights, in one file or more, and a file with
/// its settings.
fn full(blobs: &[PathBuf]) -> Option<(PathBuf, Head)> {
    let length = |path: &Path| std::fs::metadata(path).map_or(0, |about| about.len());
    let (weights, others): (Vec<&PathBuf>, Vec<&PathBuf>) = blobs.iter().partition(|path| is_weights(path));
    let first = weights.first()?.to_path_buf();
    let bytes = weights.iter().map(|path| length(path)).sum();
    let settings = others.into_iter().filter(|path| length(path) < SETTINGS_MAX);
    let settings = settings.filter_map(|path| json(path)).find(|it| {
        [it, &it["text_config"]]
            .iter()
            .any(|it| it["num_hidden_layers"].is_u64())
    });
    Some((first, docker::head(&settings.unwrap_or_default(), bytes)))
}

/// A safetensors file: the length of its head in eight bytes, and then the head, which is JSON.
fn is_weights(path: &Path) -> bool {
    let mut begin = [0; 9];
    let read = std::fs::File::open(path).and_then(|mut file| file.read_exact(&mut begin));
    // No head has more than a few megabytes.
    read.is_ok() && begin[4..8] == [0; 4] && begin[8] == b'{'
}

/// Ollama: a file for each tag of each model, which names the one with the weights.
fn ollama(store: &Path, found: &mut Vec<Found>) {
    let list = store.join("manifests");
    below(&list, DEEP, &mut |path| {
        let Some(tag) = json(path) else { return };
        let layers = tag["layers"].as_array().into_iter().flatten();
        let weights = layers
            .filter(|layer| layer["mediaType"].as_str().is_some_and(|kind| kind.ends_with(".model")))
            .find_map(|layer| sum(layer["digest"].as_str()?));
        let blob = weights.map(|sum| store.join("blobs").join(format!("sha256-{sum}")));
        let Some(blob) = blob.filter(|blob| is_model(blob)) else {
            return;
        };
        let name = path
            .strip_prefix(&list)
            .map(|name| name.display().to_string())
            .unwrap_or_default();
        let name = name
            .trim_start_matches("registry.ollama.ai/")
            .trim_start_matches("library/");
        found.push(Found {
            from: OLLAMA,
            name: match name.rsplit_once('/') {
                Some((model, tag)) => short(&format!("{model}:{tag}")).to_string(),
                None => name.to_string(),
            },
            path: blob,
            full: None,
        });
    });
}

/// The SHA-256 in `sha256:…`, when it is one: it becomes the name of a file.
fn sum(digest: &str) -> Option<&str> {
    let sum = digest.strip_prefix("sha256:")?;
    (sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit())).then_some(sum)
}

fn is_model(path: &Path) -> bool {
    let mut begin = [0; 4];
    let read = std::fs::File::open(path).and_then(|mut file| file.read_exact(&mut begin));
    read.is_ok() && &begin == b"GGUF"
}

fn json(path: &Path) -> Option<Value> {
    let mut text = Vec::new();
    let file = std::fs::File::open(path).ok()?;
    file.take(LIST_MAX).read_to_end(&mut text).ok()?;
    serde_json::from_slice(&text).ok()
}

/// Calls `each` with the files below `folder`, in the order of their names.
fn below(folder: &Path, deep: usize, each: &mut dyn FnMut(&Path)) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    let mut entries: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    entries.sort();
    for path in entries.into_iter().take(1_000) {
        // Hugging Face keeps a link to each file; a link to a folder is not followed.
        match std::fs::symlink_metadata(&path) {
            Ok(about) if about.is_dir() && deep > 0 => below(&path, deep - 1, each),
            Ok(about) if about.is_dir() => {}
            Ok(_) if path.is_file() => each(&path),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn put(path: PathBuf, text: &[u8]) -> PathBuf {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn the_models_of_the_usual_programs_are_found() {
        let dir = tempfile::tempdir().unwrap();
        let (home, own) = (dir.path(), dir.path().join("argus/models"));
        let (one, two, three) = ("1".repeat(64), "2".repeat(64), "3".repeat(64));
        // Docker: the weights are behind the license, and a model of another kind has none.
        let docker = home.join(".docker/models");
        let list = format!(
            r#"{{"models":[{{"id":"sha256:{one}","tags":["index.docker.io/ai/qwen3:latest"],"files":["sha256:{three}","sha256:{one}"]}},
                {{"id":"x","tags":["huggingface.co/a/b:Q4_K_M"],"files":["sha256:{two}","sha256:../../secret"]}},{{"id":"y"}}]}}"#
        );
        put(docker.join("models.json"), list.as_bytes());
        put(docker.join("blobs/sha256").join(&three), b"Apache License");
        put(docker.join("blobs/sha256").join(&one), b"GGUF one");
        put(docker.join("blobs/sha256").join(&two), b"safetensors");
        // Ollama: one of its own library, one from Hugging Face, and what is no list.
        let ollama = home.join(".ollama/models");
        let tag = |sum: &str| {
            format!(
                r#"{{"layers":[{{"mediaType":"application/vnd.ollama.image.license","digest":"sha256:{three}"}},
                {{"mediaType":"application/vnd.ollama.image.model","digest":"sha256:{sum}"}}]}}"#
            )
        };
        put(
            ollama.join("manifests/registry.ollama.ai/library/qwen3/4b"),
            tag(&one).as_bytes(),
        );
        put(
            ollama.join("manifests/hf.co/Qwen/Qwen3-8B-GGUF/latest"),
            tag(&two).as_bytes(),
        );
        put(ollama.join("manifests/.DS_Store"), b"\x00");
        put(ollama.join(format!("blobs/sha256-{one}")), b"GGUF one of Ollama");
        put(ollama.join(format!("blobs/sha256-{two}")), b"GGUF two");
        // Hugging Face: links to the files, in the snapshots of two times.
        let hub = home.join(".cache/huggingface/hub/models--Qwen--Qwen3-4B-GGUF");
        let blob = put(hub.join("blobs/abc"), b"GGUF hub");
        for time in ["a1", "b2"] {
            fs::create_dir_all(hub.join("snapshots").join(time)).unwrap();
            std::os::unix::fs::symlink(&blob, hub.join("snapshots").join(time).join("Qwen3-4B-Q4_K_M.gguf")).unwrap();
        }
        put(home.join(".lmstudio/models/org/Repo/Model-Q8_0.gguf"), b"GGUF");
        put(home.join(".lmstudio/models/org/Repo/mmproj-Model.gguf"), b"GGUF");
        put(home.join(".lmstudio/models/org/Repo/Big-00001-of-00002.gguf"), b"GGUF");
        put(own.join("Qwen3-8B-Q4_K_M.gguf"), b"GGUF");
        put(own.join("Qwen3-14B-Q4_K_M.gguf.part"), b"GGUF");

        let found = files(home, &own, &|_| None);
        let names: Vec<(&str, &str)> = found.iter().map(|it| (it.from, it.name.as_str())).collect();
        assert_eq!(
            names,
            [
                ("Docker", "ai/qwen3"),
                ("Ollama", "hf.co/Qwen/Qwen3-8B-GGUF"),
                ("Ollama", "qwen3:4b"),
                ("Argus", "Qwen3-8B-Q4_K_M"),
                ("Hugging Face", "Qwen3-4B-Q4_K_M"),
                ("LM Studio", "Model-Q8_0"),
            ]
        );
        assert!(found[0].path.ends_with(&one));
        // Another place, which the environment names; nothing where there is nothing.
        let other = dir.path().join("other");
        put(other.join("hub/models--a--b/snapshots/c/Small.gguf"), b"GGUF");
        let set = |name: &str| (name == "HF_HOME").then(|| other.clone());
        assert_eq!(
            files(&dir.path().join("nobody"), &dir.path().join("none"), &set).len(),
            1
        );
    }
}
