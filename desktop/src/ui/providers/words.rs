//! Providers, models and rules in plain words. Pure functions.

use crate::api::board::BoardContext;
use crate::api::board::COLUMNS;
use crate::api::projects::Project;
use crate::api::providers::{Provider, Rule, Use, provider_name};
use crate::ui::widgets::DotState;

/// Kinds of work with their name in a rule. The first one is every kind.
pub const WORKS: [(Option<&str>, &str); 5] = [
    (None, "Everything"),
    (Some("discuss"), "Discussions"),
    (Some("plan"), "Plans"),
    (Some("work"), "Work"),
    (Some("review"), "Code reviews"),
];

/// Why a provider cannot be used, in a few words; `None` when it can. A CLI that is still being
/// looked at can: the daemon uses it too.
pub fn missing(provider: &Provider) -> Option<&'static str> {
    if !provider.enabled {
        return Some("Turned off");
    }
    match provider.state.as_str() {
        "ready" | "checking" => None,
        "not_installed" => Some("Not installed"),
        "not_signed_in" => Some("Not signed in"),
        "no_key" => Some("No API key"),
        "failed" => Some("Last check failed"),
        _ => Some("Not connected"),
    }
}

/// The dot of a connection: red only for something that should work and does not.
pub fn dot(provider: &Provider) -> DotState {
    match provider.state.as_str() {
        _ if !provider.enabled => DotState::Idle,
        "ready" => DotState::Up,
        "checking" => DotState::Working,
        "failed" => DotState::Down,
        _ => DotState::Idle,
    }
}

/// Where a connection stands, in one sentence. What to do about it is in the opened row.
pub fn line(provider: &Provider) -> String {
    let version = |text: &str| match provider.version.as_deref().filter(|v| !v.is_empty()) {
        Some(version) => format!("{text}, version {version}"),
        None => text.to_string(),
    };
    // Commands are written in backticks.
    let detail = provider.detail.replace('`', "");
    match provider.state.as_str() {
        _ if !provider.enabled => "Turned off. Nothing runs here.".into(),
        "checking" => "Checking the connection".into(),
        "not_installed" => "Not installed on this Mac".into(),
        "not_signed_in" => version("Nobody is signed in"),
        "no_key" => "No API key yet".into(),
        "ready" if detail.is_empty() => version("Connected"),
        "ready" => version(&detail),
        _ if detail.is_empty() => "Not connected".into(),
        _ => detail,
    }
}

/// The model of a choice: its name, its id when it is not one of the configured ones, or the
/// CLI's own setting. Two providers can have a model of one name: then the provider is named too.
pub fn model(providers: &[Provider], pick: &Use) -> String {
    let who = provider_name(&pick.provider);
    if pick.model.is_empty() {
        return format!("{who}'s own setting");
    }
    let known = |p: &Provider| {
        p.models
            .iter()
            .find(|m| m.id == pick.model)
            .map(|m| m.label().to_string())
    };
    let own = providers.iter().find(|p| p.id == pick.provider).and_then(known);
    let name = own.unwrap_or_else(|| pick.model.clone());
    let twice = providers
        .iter()
        .filter(|p| p.id != pick.provider)
        .any(|p| p.models.iter().any(|m| m.label() == name));
    if twice { format!("{name} ({who})") } else { name }
}

/// `GPT-6-Luna · high`.
pub fn label(providers: &[Provider], pick: &Use) -> String {
    let model = model(providers, pick);
    match pick.effort.as_str() {
        "" => model,
        effort => format!("{model} · {effort}"),
    }
}

/// The parts of a rule as they are read:
/// "*Plans* in *any project* with *any context* and *any status* use …".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sentence {
    pub work: String,
    pub project: String,
    pub context: String,
    pub status: String,
    pub verb: &'static str,
    /// Why the rule never applies: what it names is gone.
    pub gone: Option<&'static str>,
}

/// `projects` and `contexts` are `None` while they are not known: then nothing counts as gone.
pub fn sentence(rule: &Rule, projects: Option<&[Project]>, contexts: Option<&[BoardContext]>) -> Sentence {
    let work = WORKS.iter().find(|(id, _)| *id == rule.work.as_deref());
    let project = rule.project.as_ref().map(|id| {
        projects.map_or(Some("one project".into()), |all| {
            all.iter().find(|p| p.id == *id).map(|p| p.name.clone())
        })
    });
    let context = rule.context.as_ref().map(|id| {
        contexts.map_or(Some("one context".into()), |all| {
            all.iter().find(|c| c.id == *id).map(|c| c.title.clone())
        })
    });
    let status = rule.status.as_ref().map(|id| {
        let column = COLUMNS.iter().find(|(status, _)| status == id);
        column.map_or(id.as_str(), |(_, name)| name).to_string()
    });
    let gone = match (&project, &context) {
        (Some(None), _) => Some("This rule never applies: its project is gone. Choose another one or remove the rule."),
        (_, Some(None)) => Some("This rule never applies: its context is gone. Choose another one or remove the rule."),
        _ => None,
    };
    let named = |found: Option<Option<String>>, any: &str, lost: &str| match found {
        None => any.to_string(),
        Some(name) => name.unwrap_or_else(|| lost.to_string()),
    };
    Sentence {
        work: work.map_or("Everything", |(_, name)| name).to_string(),
        project: named(project, "any project", "a project that is gone"),
        context: named(context, "any context", "a context that is gone"),
        status: status.unwrap_or_else(|| "any status".into()),
        verb: match rule.work.as_deref() {
            None | Some("work") => "uses",
            _ => "use",
        },
        gone,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::providers::Model;

    fn provider(id: &str, state: &str, detail: &str) -> Provider {
        Provider {
            id: id.into(),
            enabled: true,
            state: state.into(),
            detail: detail.into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_state_is_one_plain_sentence() {
        let mut codex = provider("codex", "ready", "Signed in with ChatGPT");
        codex.version = Some("0.160.0".into());
        assert_eq!(line(&codex), "Signed in with ChatGPT, version 0.160.0");
        assert_eq!((dot(&codex), missing(&codex)), (DotState::Up, None));
        codex.enabled = false;
        assert_eq!(line(&codex), "Turned off. Nothing runs here.");
        assert_eq!((dot(&codex), missing(&codex)), (DotState::Idle, Some("Turned off")));

        let claude = provider("claude", "not_signed_in", "Nobody is signed in. Run `claude` …");
        assert_eq!(line(&claude), "Nobody is signed in");
        assert_eq!(missing(&claude), Some("Not signed in"));
        let failed = provider("codex", "failed", "Codex does not start. Run `codex --version`.");
        assert_eq!(line(&failed), "Codex does not start. Run codex --version.");
        assert_eq!(dot(&failed), DotState::Down);
        assert_eq!(missing(&provider("claude", "checking", "")), None);
        let later = provider("claude", "a_state_of_a_later_daemon", "");
        assert_eq!(
            (line(&later).as_str(), missing(&later)),
            ("Not connected", Some("Not connected"))
        );
    }

    #[test]
    fn a_choice_is_named_by_its_model() {
        let with = |id: &str, model: &str, name: &str| Provider {
            models: vec![Model {
                id: model.into(),
                name: name.into(),
                ..Default::default()
            }],
            ..provider(id, "ready", "")
        };
        let pick = |provider: &str, model: &str, effort: &str| Use {
            provider: provider.into(),
            model: model.into(),
            effort: effort.into(),
        };
        let mut all = vec![with("codex", "gpt-6-luna", "GPT-6-Luna"), with("openai", "gpt-5.5", "")];
        assert_eq!(label(&all, &pick("codex", "gpt-6-luna", "high")), "GPT-6-Luna · high");
        assert_eq!(label(&all, &pick("codex", "", "")), "Codex's own setting");
        assert_eq!(label(&all, &pick("openai", "gpt-5.5", "low")), "gpt-5.5 · low");
        assert_eq!(label(&all, &pick("claude", "typed-by-hand", "")), "typed-by-hand");
        all[1].models[0].name = "GPT-6-Luna".into();
        assert_eq!(model(&all, &pick("openai", "gpt-5.5", "")), "GPT-6-Luna (OpenAI API)");
    }

    #[test]
    fn a_rule_reads_as_a_sentence_and_says_what_is_gone() {
        let projects = [Project {
            id: "p1".into(),
            name: "repo-a".into(),
            ..Default::default()
        }];
        let contexts = [BoardContext {
            id: "c1".into(),
            title: "Webhook rules".into(),
            ..Default::default()
        }];
        let any = sentence(&Rule::default(), Some(&projects), Some(&contexts));
        assert_eq!(
            (
                any.work.as_str(),
                any.project.as_str(),
                any.context.as_str(),
                any.status.as_str(),
                any.verb
            ),
            ("Everything", "any project", "any context", "any status", "uses")
        );
        let mut rule = Rule {
            project: Some("p1".into()),
            context: Some("c1".into()),
            status: Some("in_progress".into()),
            work: Some("plan".into()),
            ..Default::default()
        };
        let all = sentence(&rule, Some(&projects), Some(&contexts));
        assert_eq!(
            (
                all.work.as_str(),
                all.project.as_str(),
                all.context.as_str(),
                all.status.as_str(),
                all.verb
            ),
            ("Plans", "repo-a", "Webhook rules", "In progress", "use")
        );
        assert_eq!(all.gone, None);
        rule.project = Some("p2".into());
        let gone = sentence(&rule, Some(&projects), Some(&contexts));
        assert_eq!(gone.project, "a project that is gone");
        assert!(gone.gone.is_some_and(|why| why.contains("its project is gone")));
        assert_eq!(sentence(&rule, None, None).gone, None, "not known yet is not gone");
        rule.project = None;
        rule.context = Some("c2".into());
        assert!(sentence(&rule, Some(&projects), Some(&contexts)).gone.is_some());
    }
}
