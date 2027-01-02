//! Wire types and paths of the AI providers and of the choice which model does the work (DESIGN.md
//! section 10), tolerant like [`super::models`]. An API key is only ever sent, never received.

use super::client::encode_component;
use super::models::wire;

wire! {
    /// `GET providers`, and the answer to every change of them.
    pub struct ProvidersResponse {
        pub providers: Vec<Provider>,
        pub default: Option<Use>,
        pub rules: Vec<Rule>,
        /// The models of this computer, which Argus's own agent works with; `None` without any, and
        /// from an engine before 0.10.9. [`ProvidersResponse::with_here`] puts it into `providers`.
        pub here: Option<Provider>,
        /// Only when the stored settings or keys could not be read: what holds now, in sentences.
        pub settings_error: Option<String>,
    }

    /// One connection.
    pub struct Provider {
        /// `"codex" | "claude" | "openai" | "anthropic"`, and [`HERE`].
        pub id: String,
        pub name: String,
        /// `"cli" | "api" | "local"`.
        pub kind: String,
        /// Kinds of work: `"discuss" | "plan" | "work" | "review"`.
        pub can: Vec<String>,
        pub enabled: bool,
        /// `"ready" | "checking" | "not_installed" | "not_signed_in" | "no_key" | "failed"`.
        pub state: String,
        /// The state as a sentence.
        pub detail: String,
        pub path: Option<String>,
        pub version: Option<String>,
        /// `"file" | "env"`, or `None` without a key. Of a CLI: the key `use_key` would use.
        pub key: Option<String>,
        pub use_key: bool,
        pub base_url: Option<String>,
        /// The first one is what it is used with while there is no default.
        pub models: Vec<Model>,
    }

    /// A model with the reasoning level it is used with and the ones it has, lowest first.
    pub struct Model {
        pub id: String,
        pub name: String,
        pub effort: String,
        pub efforts: Vec<String>,
    }

    /// `GET providers/<id>/models`: what can be picked.
    pub struct ModelsResponse {
        pub models: Vec<Model>,
    }

    /// A choice. An empty `model` is what the CLI itself is set to, an empty `effort` sends none.
    pub struct Use {
        pub provider: String,
        pub model: String,
        pub effort: String,
    }

    /// Which choice does which work; a condition that is `None` always holds.
    pub struct Rule {
        /// Given by the daemon when empty.
        pub id: String,
        pub project: Option<String>,
        pub context: Option<String>,
        pub status: Option<String>,
        pub work: Option<String>,
        #[serde(rename = "use")]
        pub pick: Use,
    }

    /// What will do a piece of work, and why; with an `error` nothing can.
    pub struct Route {
        #[serde(rename = "use")]
        pub pick: Option<Use>,
        /// The provider's name.
        pub provider: String,
        /// Model and level: `GPT-6-Luna · high`.
        pub label: String,
        pub why: String,
        pub error: Option<String>,
    }
}

/// The id of the models of this computer among the providers.
pub const HERE: &str = "local";
/// How their names begin. In a choice they stand as models of Codex.
const LOCAL: &str = "local/";

impl ProvidersResponse {
    /// With the models of this computer as a provider, before the others: whoever set them up
    /// looks for them.
    pub fn with_here(mut self) -> Self {
        if let Some(here) = self.here.take() {
            for provider in &mut self.providers {
                provider.models.retain(|model| !model.id.starts_with(LOCAL));
            }
            self.providers.insert(0, here);
        }
        self
    }
}

impl Use {
    /// The provider under which the model stands in a menu.
    pub fn group(&self) -> &str {
        if self.model.starts_with(LOCAL) {
            HERE
        } else {
            &self.provider
        }
    }
}

impl Provider {
    /// A choice of the model `id`.
    pub fn choice(&self, id: &str, effort: &str) -> Use {
        let provider = if self.is_here() { "codex" } else { &self.id };
        Use {
            provider: provider.into(),
            model: id.into(),
            effort: effort.into(),
        }
    }

    /// The models of this computer.
    pub fn is_here(&self) -> bool {
        self.id == HERE
    }

    /// A program of the user's, not an API.
    pub fn is_cli(&self) -> bool {
        self.kind == "cli"
    }

    pub fn can(&self, work: &str) -> bool {
        self.can.iter().any(|w| w == work)
    }
}

impl Model {
    /// Its name, or its id when it has none.
    pub fn label(&self) -> &str {
        if self.name.is_empty() { &self.id } else { &self.name }
    }
}

/// The name of a provider, as the daemon writes it.
pub fn provider_name(id: &str) -> &str {
    match id {
        "codex" => "Codex",
        "claude" => "Claude",
        "openai" => "OpenAI API",
        "anthropic" => "Anthropic API",
        HERE => "Argus agent",
        other => other,
    }
}

/// `providers`.
pub fn providers_path() -> &'static str {
    "providers"
}

/// `providers/<id>`.
pub fn provider_path(id: &str) -> String {
    format!("providers/{}", encode_component(id))
}

/// `providers/<id>/check`.
pub fn check_path(id: &str) -> String {
    format!("{}/check", provider_path(id))
}

/// `providers/<id>/models`. The daemon waits for the CLI or the API: call it with a long timeout.
pub fn models_path(id: &str) -> String {
    format!("{}/models", provider_path(id))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::api::models::from_value;

    #[test]
    fn a_rule_is_sent_with_the_names_of_the_contract() {
        let rule = Rule {
            work: Some("plan".into()),
            pick: Use {
                provider: "claude".into(),
                model: "opus".into(),
                effort: "high".into(),
            },
            ..Default::default()
        };
        assert_eq!(
            json!(rule),
            json!({ "id": "", "project": null, "context": null, "status": null, "work": "plan",
                    "use": { "provider": "claude", "model": "opus", "effort": "high" } })
        );
    }

    #[test]
    fn odd_answers_still_show() {
        let answer: ProvidersResponse = from_value(&json!({
            "providers": [{ "id": "codex", "models": null, "version": 7, "soon": true }, { "id": "claude" }],
            "default": "codex",
            "rules": null
        }));
        assert_eq!(answer.providers.len(), 2);
        assert!(answer.providers[0].models.is_empty() && answer.default.is_none() && answer.rules.is_empty());
        assert_eq!(answer.settings_error, None, "nothing is wrong with the settings");
        let damaged: ProvidersResponse = from_value(&json!({ "settings_error": "The file could not be read." }));
        assert_eq!(damaged.settings_error.as_deref(), Some("The file could not be read."));
        let route: Route = from_value(&json!({ "use": null, "label": "x" }));
        assert!(route.pick.is_none() && route.error.is_none());
    }
}
