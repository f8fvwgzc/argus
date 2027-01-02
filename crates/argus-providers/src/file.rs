//! The settings (`<data dir>/providers.json`), and the checks on what a caller
//! sends for them: every value is checked before the first is written.

use crate::model::{check_effort, check_model};
use crate::secrets::{own_url, parse_base_url, write_private, Secret};
use crate::{Model, ProviderId, Rule, Use, Work};
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashSet;
use std::path::Path;

const FILE: &str = "providers.json";
/// Where the Reviewer kept its model and address before there were providers.
const OLD_FILE: &str = "reviewer.json";
/// The columns an issue can be in.
const STATUSES: [&str; 6] = ["backlog", "todo", "in_progress", "hold", "canceled", "done"];

/// What the user set for one provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Connection {
    pub enabled: bool,
    /// A CLI runs with the stored API key instead of its own sign-in.
    pub use_key: bool,
    /// The address of an API; empty: the company's own.
    pub base_url: String,
    /// The first is used where no default or rule names one.
    pub models: Vec<Model>,
}

impl Default for Connection {
    fn default() -> Connection {
        Connection {
            enabled: true,
            use_key: false,
            base_url: String::new(),
            models: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Saved {
    codex: Connection,
    claude: Connection,
    openai: Connection,
    anthropic: Connection,
    pub default: Option<Use>,
    pub rules: Vec<Rule>,
    /// The models of this computer. They are set up elsewhere, and put in here to choose from.
    #[serde(skip)]
    pub(crate) near: Vec<crate::Near>,
}

impl Default for Saved {
    /// Codex as the user set it up: what Argus ran before there was a choice.
    fn default() -> Saved {
        Saved {
            codex: Connection::default(),
            claude: Connection::default(),
            openai: Connection::default(),
            anthropic: Connection::default(),
            default: Some(Use {
                provider: ProviderId::Codex,
                model: String::new(),
                effort: String::new(),
            }),
            rules: Vec::new(),
            near: Vec::new(),
        }
    }
}

/// Settings that could not be read.
#[derive(Debug, Clone)]
pub(crate) struct Damage {
    /// Why, and what holds now, in sentences for the user.
    pub text: String,
    /// The file has no copy, so nothing may be written over it.
    pub only_copy: bool,
}

impl Saved {
    pub(crate) fn of(&self, id: ProviderId) -> &Connection {
        match id {
            ProviderId::Codex => &self.codex,
            ProviderId::Claude => &self.claude,
            ProviderId::Openai => &self.openai,
            ProviderId::Anthropic => &self.anthropic,
        }
    }

    fn of_mut(&mut self, id: ProviderId) -> &mut Connection {
        match id {
            ProviderId::Codex => &mut self.codex,
            ProviderId::Claude => &mut self.claude,
            ProviderId::Openai => &mut self.openai,
            ProviderId::Anthropic => &mut self.anthropic,
        }
    }

    /// The address of an API.
    pub(crate) fn base_url(&self, api: ProviderId) -> &str {
        match self.of(api).base_url.as_str() {
            "" => own_url(api),
            url => url,
        }
    }

    /// The stored settings. The first start takes over what the Reviewer was
    /// set to; a damaged file is kept aside and gives the defaults.
    pub(crate) fn load(data_dir: &Path) -> (Saved, Option<Damage>) {
        let path = data_dir.join(FILE);
        let why = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(saved) => return (saved, None),
                Err(e) => e.to_string(),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Saved::taken_over(data_dir), None),
            Err(e) => e.to_string(),
        };
        let aside = data_dir.join(format!("{FILE}.unreadable"));
        let copied = std::fs::copy(&path, &aside).is_ok();
        let mut text = format!(
            "{} could not be read ({why}), so the AI providers have their first settings again.",
            path.display()
        );
        text += &match copied {
            true => format!(" The file was copied to {}.", aside.display()),
            false => " Repair the file or delete it, then restart Argus.".to_string(),
        };
        eprintln!("argus: warning: {text}");
        let damage = Damage {
            text,
            only_copy: !copied,
        };
        (Saved::default(), Some(damage))
    }

    fn taken_over(data_dir: &Path) -> Saved {
        let mut saved = Saved::default();
        let old: Map<String, Value> = std::fs::read(data_dir.join(OLD_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let text = |name: &str| old.get(name).and_then(Value::as_str).unwrap_or("").trim().to_string();
        if let Ok((url, _)) = parse_base_url(&text("base_url")) {
            saved.openai.base_url = url;
        }
        let pick = Use {
            provider: ProviderId::Openai,
            model: text("model"),
            effort: text("effort"),
        };
        if pick.check(Some(Work::Review)).is_ok() {
            saved.openai.models = vec![Model {
                id: pick.model.clone(),
                name: pick.model.clone(),
                effort: pick.effort.clone(),
                efforts: crate::catalog::OPENAI_LEVELS.map(String::from).to_vec(),
            }];
            saved.rules = vec![Rule {
                id: "r1".to_string(),
                project: None,
                context: None,
                status: None,
                work: Some(Work::Review),
                pick,
            }];
        }
        if saved != Saved::default() {
            if let Err(e) = saved.store(data_dir) {
                eprintln!("argus: warning: {e:#}");
            }
        }
        saved
    }

    pub(crate) fn store(&self, data_dir: &Path) -> Result<()> {
        write_private(&data_dir.join(FILE), &serde_json::to_vec_pretty(self)?)
            .context("the AI providers could not be saved")
    }

    /// Take over `POST providers`: the default and the rules.
    pub(crate) fn set_choices(&mut self, body: &Value) -> Result<()> {
        for (name, value) in fields(body)? {
            match name.as_str() {
                "default" => {
                    self.default = Use::read(value)?;
                }
                "rules" => {
                    let mut rules: Vec<Rule> = serde_json::from_value(value.clone())
                        .map_err(|_| anyhow!("`rules` must be a list of conditions, each with what it uses"))?;
                    rules.iter().try_for_each(check_rule)?;
                    name_rules(&mut rules);
                    self.rules = rules;
                }
                _ => bail!("unknown setting `{}`", argus_projects::one_line(name, 40)),
            }
        }
        Ok(())
    }

    /// Take over `POST providers/<id>`. The key it came with is returned, as it
    /// is stored elsewhere: `Some(None)` removes the stored one.
    pub(crate) fn set_connection(&mut self, id: ProviderId, body: &Value) -> Result<Option<Option<Secret>>> {
        let mut new_key = None;
        let models_before = self.of(id).models.clone();
        let connection = self.of_mut(id);
        for (name, value) in fields(body)? {
            let yes_or_no = || value.as_bool().ok_or_else(|| anyhow!("`{name}` must be true or false"));
            let text = || value.as_str().ok_or_else(|| anyhow!("`{name}` must be a text"));
            match name.as_str() {
                "enabled" => connection.enabled = yes_or_no()?,
                "use_key" if id.is_cli() => connection.use_key = yes_or_no()?,
                "base_url" if !id.is_cli() => connection.base_url = address(id, text()?)?,
                "models" => connection.models = models(value)?,
                "api_key" => {
                    let key = text()?.trim();
                    new_key = Some(if key.is_empty() {
                        None
                    } else {
                        Some(Secret::parse(key)?)
                    });
                }
                _ => bail!("{} has no setting `{}`", id.name(), argus_projects::one_line(name, 40)),
            }
        }
        self.follow_models(id, &models_before);
        Ok(new_key)
    }

    /// The first model of `id` at its level; without one, what a CLI itself is
    /// set to, and nothing an API could be asked with.
    pub(crate) fn first_choice(&self, id: ProviderId) -> Use {
        let first = self.of(id).models.first();
        Use {
            provider: id,
            model: first.map(|m| m.id.clone()).unwrap_or_default(),
            effort: first.map(|m| m.effort.clone()).unwrap_or_default(),
        }
    }

    /// Let the default follow the models of `id`, which were `before`: to the
    /// first one the user adds, to one that is left when its own is taken off,
    /// and to the new level of its model. What the user chose apart from the
    /// list stays, and so do the rules.
    fn follow_models(&mut self, id: ProviderId, before: &[Model]) {
        let Some(default) = self.default.as_ref().filter(|pick| pick.provider == id) else {
            return;
        };
        let now = &self.of(id).models;
        let level_in = |models: &[Model]| {
            let model = models.iter().find(|m| m.id == default.model);
            model.map(|m| m.effort.clone())
        };
        let next = match (level_in(before), level_in(now)) {
            (Some(old), Some(new)) if default.effort == old => Use {
                effort: new,
                ..default.clone()
            },
            (Some(_), None) => self.first_choice(id),
            (None, None) if default.model.is_empty() && before.is_empty() && !now.is_empty() => self.first_choice(id),
            _ => return,
        };
        self.default = Some(next).filter(|pick| id.is_cli() || !pick.model.is_empty());
    }
}

fn fields(body: &Value) -> Result<&Map<String, Value>> {
    body.as_object()
        .ok_or_else(|| anyhow!("the body must be a JSON object"))
}

fn address(id: ProviderId, text: &str) -> Result<String> {
    let url = parse_base_url(text)?.0;
    // The Anthropic client adds the version itself.
    Ok(match id {
        ProviderId::Anthropic => url.trim_end_matches("/v1").to_string(),
        _ => url,
    })
}

fn check_rule(rule: &Rule) -> Result<()> {
    let empty = |id: &Option<String>| id.as_ref().is_some_and(|id| id.trim().is_empty());
    if empty(&rule.project) || empty(&rule.context) {
        bail!("a rule names a project or a context, or neither");
    }
    if rule.status.as_ref().is_some_and(|s| !STATUSES.contains(&s.as_str())) {
        bail!("a rule's `status` is one of {}", STATUSES.join(", "));
    }
    rule.pick.check(rule.work)
}

/// Give a rule without an id of its own the next free one.
fn name_rules(rules: &mut [Rule]) {
    let mut taken = HashSet::new();
    let sent: HashSet<String> = rules.iter().map(|r| r.id.clone()).collect();
    for rule in rules {
        if rule.id.is_empty() || taken.contains(&rule.id) {
            let free = (1..)
                .map(|n| format!("r{n}"))
                .find(|id| !sent.contains(id) && !taken.contains(id));
            rule.id = free.unwrap_or_default();
        }
        taken.insert(rule.id.clone());
    }
}

fn models(value: &Value) -> Result<Vec<Model>> {
    let mut models: Vec<Model> = serde_json::from_value(value.clone())
        .map_err(|_| anyhow!("`models` must be a list of models, each with an `id`"))?;
    let mut seen = HashSet::new();
    for model in &mut models {
        check_model(&model.id)?;
        std::iter::once(&model.effort)
            .chain(&model.efforts)
            .try_for_each(|e| check_effort(e))?;
        if !seen.insert(model.id.clone()) {
            bail!("the model {} is there twice", model.id);
        }
        model.name = match argus_projects::one_line(&model.name, 100) {
            name if name.is_empty() => model.id.clone(),
            name => name,
        };
    }
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn model(id: &str, effort: &str) -> Value {
        json!({ "id": id, "effort": effort })
    }

    fn pick(provider: &str, model: &str, effort: &str) -> Value {
        json!({ "provider": provider, "model": model, "effort": effort })
    }

    /// The default after the models of `id` became `models`.
    fn default_after(saved: &mut Saved, id: ProviderId, models: &[Value]) -> Value {
        saved.set_connection(id, &json!({ "models": models })).unwrap();
        json!(saved.default)
    }

    #[test]
    fn the_first_model_added_becomes_the_default_of_a_cli_without_one() {
        let mut saved = Saved::default();
        // Another provider's models are none of its business, and no model is no choice.
        assert_eq!(
            default_after(&mut saved, ProviderId::Openai, &[model("gpt-6", "high")]),
            pick("codex", "", "")
        );
        assert_eq!(default_after(&mut saved, ProviderId::Codex, &[]), pick("codex", "", ""));
        assert_eq!(
            default_after(
                &mut saved,
                ProviderId::Codex,
                &[model("luna", "high"), model("sol", "low")]
            ),
            pick("codex", "luna", "high")
        );
        // Codex's own setting, chosen while it has models, stays the choice.
        saved.set_choices(&json!({ "default": pick("codex", "", "") })).unwrap();
        assert_eq!(
            default_after(&mut saved, ProviderId::Codex, &[model("sol", "low")]),
            pick("codex", "", "")
        );
    }

    #[test]
    fn a_default_that_is_taken_off_the_list_gives_way() {
        for (id, alone) in [
            (ProviderId::Claude, pick("claude", "", "")),
            (ProviderId::Openai, Value::Null),
        ] {
            let mut saved = Saved::default();
            let of = |name: &str, effort: &str| pick(id.id(), name, effort);
            default_after(
                &mut saved,
                id,
                &[model("a", "high"), model("b", "low"), model("c", "max")],
            );
            let rules = json!([{ "work": "plan", "use": of("a", "high") }]);
            saved
                .set_choices(&json!({ "default": of("a", "high"), "rules": rules }))
                .unwrap();
            let rules = saved.rules.clone();
            let left = default_after(&mut saved, id, &[model("b", "low"), model("c", "max")]);
            assert_eq!(left, of("b", "low"));
            // Another one that goes changes nothing.
            assert_eq!(default_after(&mut saved, id, &[model("b", "low")]), of("b", "low"));
            assert_eq!(default_after(&mut saved, id, &[]), alone);
            assert_eq!(saved.rules, rules, "a rule is the user's alone");
        }
        // A name that was typed and never was on the list is not taken off it.
        let mut saved = Saved::default();
        let typed = json!({ "default": pick("codex", "typed", "low") });
        saved.set_choices(&typed).unwrap();
        default_after(&mut saved, ProviderId::Codex, &[model("a", "high")]);
        assert_eq!(
            default_after(&mut saved, ProviderId::Codex, &[]),
            pick("codex", "typed", "low")
        );
    }

    #[test]
    fn the_default_follows_the_level_of_its_model() {
        let mut saved = Saved::default();
        let mut level = |effort: &str, apart: Option<&str>| {
            let after = default_after(&mut saved, ProviderId::Codex, &[model("a", effort)]);
            if let Some(apart) = apart {
                let choice = json!({ "default": pick("codex", "a", apart) });
                saved.set_choices(&choice).unwrap();
            }
            after["effort"].clone()
        };
        assert_eq!(level("medium", None), "medium");
        assert_eq!(level("high", Some("low")), "high");
        assert_eq!(level("max", None), "low", "a level set apart stays");
    }
}
