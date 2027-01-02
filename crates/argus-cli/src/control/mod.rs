//! The commands the desktop app runs (`desktop/DESIGN.md`, section 5): `argus daemon`,
//! `argus codex`, `argus install` and `argus update`, one implementation for the app, the install script and
//! people.
//!
//! With `--json` each prints exactly one JSON object on stdout (one line) and exits 0, or
//! exits 1 with `{"ok": false, "error": "…"}`; without it, a few lines for a person (errors on
//! stderr). Everything that touches the machine goes through [`host::Host`].

mod binary;
pub mod codex;
mod codex_hooks;
mod codex_skills;
pub mod codex_wrap;
pub mod daemon;
pub mod host;
pub mod install;
pub mod update;

use serde::Serialize;
use serde_json::{Map, Value};
use std::io::Write;

/// A command that failed: what went wrong, and the state to report with it (a failed
/// `daemon start` still says whether the LaunchAgent is installed, where the log is, ...).
#[derive(Debug, Clone, PartialEq)]
pub struct Failure {
    pub error: String,
    pub state: Option<Value>,
}

impl Failure {
    pub fn new(error: impl Into<String>) -> Failure {
        Failure {
            error: error.into(),
            state: None,
        }
    }

    /// The fields of `state` go into the JSON beside `"ok": false` and `"error"`.
    pub fn with_state<T: Serialize>(mut self, state: &T) -> Failure {
        self.state = serde_json::to_value(state).ok().filter(Value::is_object);
        self
    }

    /// `{"ok": false, <the state's fields>, "error": "…"}`.
    pub fn to_json(&self) -> Value {
        let mut map = Map::new();
        map.insert("ok".into(), Value::Bool(false));
        if let Some(Value::Object(state)) = &self.state {
            for (key, value) in state {
                if !matches!(key.as_str(), "ok" | "error") {
                    map.insert(key.clone(), value.clone());
                }
            }
        }
        map.insert("error".into(), Value::String(self.error.clone()));
        Value::Object(map)
    }
}

impl From<String> for Failure {
    fn from(error: String) -> Failure {
        Failure::new(error)
    }
}

impl From<&str> for Failure {
    fn from(error: &str) -> Failure {
        Failure::new(error)
    }
}

pub type Outcome<T> = Result<T, Failure>;

/// Print the outcome and end: the JSON object (with `json`) or `human`'s text on stdout and
/// `Ok`; on failure the error JSON on stdout (or the error on stderr) and exit code 1.
pub fn finish<T: Serialize>(json: bool, outcome: Outcome<T>, human: impl FnOnce(&T) -> String) -> anyhow::Result<()> {
    let mut stdout = std::io::stdout().lock();
    match outcome {
        Ok(value) => {
            if json {
                writeln!(stdout, "{}", serde_json::to_string(&value)?)?;
            } else {
                let text = human(&value);
                write!(stdout, "{text}")?;
                if !text.is_empty() && !text.ends_with('\n') {
                    writeln!(stdout)?;
                }
            }
            stdout.flush()?;
            Ok(())
        }
        Err(failure) => {
            if json {
                writeln!(stdout, "{}", failure.to_json())?;
                stdout.flush()?;
            } else {
                eprintln!("argus: {}", failure.error);
            }
            std::process::exit(1);
        }
    }
}

/// The home folder: `$HOME`, which must be an absolute path.
pub fn home() -> Outcome<std::path::PathBuf> {
    std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .filter(|h| h.is_absolute())
        .ok_or_else(|| Failure::new("HOME is not set to an absolute folder"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_failure_carries_the_state_with_ok_first_and_the_error_last() {
        let f =
            Failure::new("it broke").with_state(&json!({"ok": true, "running": false, "message": "x", "error": "y"}));
        assert_eq!(
            serde_json::to_string(&f.to_json()).unwrap(),
            r#"{"ok":false,"running":false,"message":"x","error":"it broke"}"#
        );
        assert_eq!(Failure::from("plain").to_json(), json!({"ok": false, "error": "plain"}));
    }
}
