//! How many tokens of a tool's output Codex passes on: its setting `tool_output_token_limit`, else
//! the number in its list of models, `models_cache.json` beside its config.toml
//! (codex-rs/models-manager/src/model_info.rs). A model that is not in the list gets 10,000 bytes.

use crate::wrapped::CODEX_CUT;
use serde::Deserialize;
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;

/// Codex counts four bytes as a token.
const BYTES_PER_TOKEN: usize = 4;
const UNLISTED: usize = 10_000 / BYTES_PER_TOKEN;

#[derive(Debug, Default)]
pub struct CodexLimit(Mutex<Option<Read>>);

/// Both files as they were read last.
#[derive(Debug)]
struct Read {
    changed: [Option<SystemTime>; 2],
    setting: Option<usize>,
    /// Each model's name with its limit; none without a list.
    models: Option<Vec<(String, usize)>>,
}

#[derive(Deserialize)]
struct List {
    models: Vec<Model>,
}

#[derive(Deserialize)]
struct Model {
    slug: String,
    truncation_policy: Option<Policy>,
}

#[derive(Deserialize)]
struct Policy {
    mode: String,
    limit: usize,
}

impl CodexLimit {
    /// That of `model` for the Codex whose folder is `home`.
    pub fn of(&self, home: &Path, model: &str) -> usize {
        let files = [home.join("config.toml"), home.join("models_cache.json")];
        let changed = files
            .each_ref()
            .map(|file| std::fs::metadata(file).and_then(|m| m.modified()).ok());
        let mut read = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if read.as_ref().is_none_or(|read| read.changed != changed) {
            let [config, list] = files.map(|file| std::fs::read_to_string(file).unwrap_or_default());
            *read = Some(Read {
                changed,
                setting: setting(&config),
                models: models(&list),
            });
        }
        let Some(read) = read.as_ref() else { return CODEX_CUT };
        read.setting
            .or_else(|| read.models.as_ref().map(|models| listed(models, model)))
            .unwrap_or(CODEX_CUT)
    }
}

fn setting(config: &str) -> Option<usize> {
    let config: toml::Table = toml::from_str(config).ok()?;
    let limit = config.get("tool_output_token_limit")?.as_integer()?;
    usize::try_from(limit).ok()
}

fn models(list: &str) -> Option<Vec<(String, usize)>> {
    let list: List = serde_json::from_str(list).ok()?;
    let limit = |policy: Policy| match policy.mode.as_str() {
        "bytes" => policy.limit / BYTES_PER_TOKEN,
        _ => policy.limit,
    };
    let models = list.models.into_iter();
    Some(
        models
            .map(|model| (model.slug, model.truncation_policy.map_or(CODEX_CUT, limit)))
            .collect(),
    )
}

/// Codex takes the longest name that `model` starts with, also behind one `provider/`.
fn listed(models: &[(String, usize)], model: &str) -> usize {
    let find = |model: &str| {
        let fits = models.iter().filter(|(name, _)| model.starts_with(name.as_str()));
        fits.max_by_key(|(name, _)| name.len()).map(|(_, limit)| *limit)
    };
    let behind = || model.split_once('/').and_then(|(_, name)| find(name));
    find(model).or_else(behind).unwrap_or(UNLISTED)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_setting_wins_over_the_list_and_the_list_over_the_usual() {
        let home = tempfile::tempdir().unwrap();
        let (config, list) = (home.path().join("config.toml"), home.path().join("models_cache.json"));
        let limit = CodexLimit::default();
        let of = |model: &str| limit.of(home.path(), model);
        assert_eq!(of("gpt-6-luna"), CODEX_CUT, "nothing to go by");
        std::fs::write(
            &list,
            r#"{"etag": "x", "models": [
                {"slug": "gpt-6", "truncation_policy": {"mode": "bytes", "limit": 20000}},
                {"slug": "gpt-6-luna", "truncation_policy": {"mode": "tokens", "limit": 12000}, "priority": 1},
                {"slug": "old"}
            ]}"#,
        )
        .unwrap();
        for (model, wanted) in [
            ("gpt-6-luna", 12_000),
            ("gpt-6-luna-2026-12-01", 12_000),
            ("company/gpt-6-luna", 12_000),
            ("gpt-6-terra", 5_000),
            ("old", 10_000),
            ("gpt-5.2-codex", 2_500),
            ("", 2_500),
        ] {
            assert_eq!(of(model), wanted, "{model}");
        }
        std::fs::write(&config, "model = \"gpt-6-luna\"\ntool_output_token_limit = 2000\n").unwrap();
        assert_eq!((of("gpt-6-luna"), of("gpt-5.2-codex")), (2_000, 2_000));
        std::fs::write(&config, "model = \n").unwrap();
        std::fs::write(&list, "{").unwrap();
        assert_eq!(of("gpt-6-luna"), CODEX_CUT, "neither can be read");
    }
}
