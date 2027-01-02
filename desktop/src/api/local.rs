//! Wire types and paths of the models that run on this computer (DESIGN.md section 10), tolerant
//! like [`super::models`]. Sizes in gigabytes are texts that are ready to show.

use serde_json::Value;

use super::client::encode_component;
use super::models::wire;

wire! {
    /// `GET local-models`, and the answer to every change of them.
    pub struct LocalModels {
        pub on: bool,
        pub program: Program,
        pub models: Vec<LocalModel>,
        pub server: Server,
        /// The last answer of a model, in numbers, or why there was none.
        pub last: Option<Last>,
        pub tried: Option<Tried>,
        pub getting: Option<Getting>,
        pub smaller: Option<Smaller>,
        pub settings_error: Option<String>,
    }

    /// llama.blood, the program that runs a model file.
    pub struct Program {
        pub path: Option<String>,
        /// What the program says when it is asked, so it runs on this computer.
        pub version: Option<String>,
        pub problem: Option<String>,
        /// What a click installs, when it is not here.
        pub offer: Option<Offer>,
    }

    /// A model that Codex can use: a file that Argus runs, or one that another program serves.
    pub struct LocalModel {
        pub id: String,
        /// `local/<id>`, its name in Codex.
        pub slug: String,
        pub name: String,
        /// Tokens of a conversation, and the other choices.
        pub window: u32,
        pub windows: Vec<WindowSize>,
        pub size_gb: Option<String>,
        pub needs_gb: Option<String>,
        /// Argus fetched the file, and deletes it with the model.
        pub own: bool,
        pub address: Option<String>,
        /// The program that runs it: `Docker`, `llama.blood`.
        pub by: Option<String>,
        pub note: Option<String>,
        pub problem: Option<String>,
        /// What `POST local-models/smaller` wants to look for a smaller form of it.
        pub smaller: Option<Value>,
    }

    pub struct WindowSize {
        pub tokens: u32,
        pub needs_gb: Option<String>,
    }

    pub struct Server {
        /// `"off" | "starting" | "running" | "failed"`.
        pub state: String,
        pub text: String,
    }

    pub struct Last {
        /// The model's id, and its name.
        pub id: String,
        pub model: String,
        pub ok: bool,
        pub text: String,
        /// How long ago it ended.
        pub minutes: u64,
    }

    pub struct Tried {
        pub id: String,
        /// `"asking" | "ok" | "failed"`.
        pub state: String,
        pub text: String,
    }

    /// The smaller form of a model that was looked for last.
    pub struct Smaller {
        /// The model, by the name in its `smaller`.
        pub of: String,
        /// `"looking" | "found" | "none"`.
        pub state: String,
        pub text: String,
        pub offer: Option<Offer>,
    }

    /// A download that goes on, or the last one.
    pub struct Getting {
        pub id: String,
        pub name: String,
        /// `"loading" | "checking" | "done" | "failed"`.
        pub state: String,
        pub percent: u32,
        pub text: String,
    }

    /// `GET local-models/found`.
    pub struct Found {
        pub files: Vec<Installed>,
        pub offers: Vec<Offer>,
    }

    /// A model that is on this computer already.
    pub struct Installed {
        /// The program that keeps it: `Docker`.
        pub from: String,
        pub name: String,
        pub address: Option<String>,
        pub size_gb: Option<String>,
        pub needs_gb: Option<String>,
        /// The id it has in Argus.
        pub added: Option<String>,
        /// What `POST local-models/add` wants for it; `None`: it cannot be added now.
        pub add: Option<Value>,
        pub note: Option<String>,
        pub smaller: Option<Value>,
        /// What `POST local-models/delete` calls it. Only Argus's own downloads have it.
        pub delete: Option<String>,
    }

    /// A file that a click fetches.
    pub struct Offer {
        pub id: String,
        pub name: String,
        /// Where it comes from, and its licence.
        pub about: String,
        pub size: String,
        pub needs_gb: Option<String>,
        pub problem: Option<String>,
        /// It was fetched already.
        pub here: bool,
        /// The model that runs from its file.
        pub added: Option<String>,
    }

    /// `GET local-models/served?address=…`: what a server on this computer has.
    pub struct Served {
        pub address: String,
        pub models: Vec<String>,
    }
}

impl LocalModels {
    /// Something happens now that the card shows.
    pub fn is_busy(&self) -> bool {
        self.getting.as_ref().is_some_and(Getting::goes_on)
            || self.server.state == "starting"
            || self.tried.as_ref().is_some_and(|tried| tried.state == "asking")
            || self.smaller.as_ref().is_some_and(Smaller::goes_on)
    }

    /// What was looked for because of the button that sends `of`.
    pub fn smaller_of(&self, of: &Value) -> Option<&Smaller> {
        self.smaller.as_ref().filter(|it| of["name"] == it.of.as_str())
    }
}

impl Smaller {
    pub fn goes_on(&self) -> bool {
        self.state == "looking"
    }
}

impl Getting {
    pub fn goes_on(&self) -> bool {
        matches!(self.state.as_str(), "loading" | "checking")
    }
}

/// `local-models`.
pub fn local_path() -> &'static str {
    "local-models"
}

/// `local-models/<what>`: `found`, `add`, `get`, `get/stop`, `smaller`, `stop`.
pub fn local_call(what: &str) -> String {
    format!("local-models/{what}")
}

/// `local-models/model/<id>`.
pub fn local_model_path(id: &str) -> String {
    format!("local-models/model/{}", encode_component(id))
}

/// `local-models/served?address=…`.
pub fn served_path(address: &str) -> String {
    format!("local-models/served?address={}", encode_component(address))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::api::models::from_value;

    #[test]
    fn what_the_engine_says_is_read() {
        let all: LocalModels = from_value(&json!({
            "on": true,
            "program": { "set": "", "path": null, "problem": "It is not installed.",
                "offer": { "id": "llama-blood", "name": "llama.blood 1.0.0", "about": "github.com, MIT", "size": "1.6 MB" } },
            "models": [{ "id": "qwen3", "slug": "local/qwen3", "name": "Qwen3 4B", "window": 32768, "needs_gb": "8",
                "windows": [{ "tokens": 32768, "needs_gb": "8" }, { "tokens": 65536, "needs_gb": null }], "own": true }],
            "server": { "state": "starting", "text": "Qwen3 4B starts." },
            "smaller": { "of": "hf.co/a/b", "state": "found", "text": "",
                "offer": { "id": "docker:x/b-GGUF", "name": "b", "size": "4.7 GB", "added": null } },
            "soon": 1
        }));
        let of = json!({ "name": "hf.co/a/b", "address": "http://127.0.0.1:9777/engines/v1" });
        assert_eq!(all.smaller_of(&of).unwrap().offer.as_ref().unwrap().size, "4.7 GB");
        assert!(all.smaller_of(&json!({ "name": "hf.co/a/c" })).is_none());
        assert!(all.is_busy() && all.models[0].own && all.getting.is_none());
        assert_eq!(all.program.offer.unwrap().size, "1.6 MB");
        assert_eq!(all.models[0].windows[1].needs_gb, None);
        let found: Found = from_value(&json!({ "files": [
            { "from": "Docker", "name": "ai/qwen3", "added": null, "add": { "file": "/x" }, "note": null },
            { "from": "Ollama", "name": "gemma3", "add": null, "note": "Start Ollama." }], "offers": null }));
        assert_eq!(found.files[0].add, Some(json!({ "file": "/x" })));
        assert!(found.files[1].add.is_none() && found.offers.is_empty());
    }

    #[test]
    fn an_address_goes_whole_into_the_question() {
        assert_eq!(
            served_path("http://127.0.0.1:1234/v1?a=b"),
            "local-models/served?address=http%3A%2F%2F127.0.0.1%3A1234%2Fv1%3Fa%3Db"
        );
        assert_eq!(local_model_path("a b"), "local-models/model/a%20b");
    }
}
