//! The one setting of the Reviewer itself (`<data dir>/reviewer.json`): how
//! many tokens a review may use. Its model, address and key are those of the
//! AI providers (`argus-providers`).

use anyhow::{anyhow, bail, Context, Result};
use argus_providers::write_private;
use serde_json::{json, Value};
use std::path::Path;

const FILE: &str = "reviewer.json";
const NAME: &str = "max_tokens";
const DEFAULT: u64 = 2_000_000;
const ALLOWED: std::ops::RangeInclusive<u64> = 10_000..=1_000_000_000;

/// What a review may use, input and output together.
pub(crate) fn max_tokens(data_dir: &Path) -> u64 {
    let file: Value = std::fs::read(data_dir.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    allowed(&file[NAME]).unwrap_or(DEFAULT)
}

fn allowed(value: &Value) -> Option<u64> {
    value.as_u64().filter(|n| ALLOWED.contains(n))
}

/// Apply `POST reviewer`.
pub(crate) fn update(data_dir: &Path, body: &Value) -> Result<()> {
    let fields = body
        .as_object()
        .ok_or_else(|| anyhow!("the body must be a JSON object"))?;
    if let Some(name) = fields.keys().find(|name| *name != NAME) {
        bail!("unknown setting `{}`", crate::text::cut(name, 40));
    }
    let Some(value) = fields.get(NAME) else {
        return Ok(());
    };
    let max =
        allowed(value).ok_or_else(|| anyhow!("`{NAME}` must be from {} to {}", ALLOWED.start(), ALLOWED.end()))?;
    let bytes = serde_json::to_vec_pretty(&json!({ NAME: max }))?;
    write_private(&data_dir.join(FILE), &bytes).context("the settings could not be saved")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_limit_is_kept_and_a_refused_value_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(max_tokens(dir.path()), DEFAULT);
        // What the file held before there were AI providers is no trouble.
        std::fs::write(dir.path().join(FILE), r#"{"model":"m-1","max_tokens":50000}"#).unwrap();
        assert_eq!(max_tokens(dir.path()), 50_000);
        for bad in [
            json!({ "max_tokens": 5 }),
            json!({ "max_tokens": -1 }),
            json!({ "max_tokens": "many" }),
            json!({ "max_tokens": 20_000, "model": "m-1" }),
            json!(["max_tokens"]),
        ] {
            assert!(update(dir.path(), &bad).is_err(), "{bad}");
        }
        assert_eq!(max_tokens(dir.path()), 50_000);
        update(dir.path(), &json!({ "max_tokens": 20_000 })).unwrap();
        assert_eq!(max_tokens(dir.path()), 20_000);
    }
}
