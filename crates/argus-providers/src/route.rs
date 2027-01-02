//! Which model does a piece of work, and why. A pure function of the settings,
//! of where each provider stands, and of what is asked.

use crate::catalog::claude_name;
use crate::file::Saved;
use crate::model::State;
use crate::near::LOCAL;
use crate::{ProviderId, Rule, Use, Work};
use anyhow::{bail, Result};
use serde::Serialize;

/// Where the user puts right what is missing.
const PAGE: &str = "Settings > AI providers";

/// The piece of work a model is looked for.
#[derive(Clone, Copy)]
pub struct Ask<'a> {
    pub work: Work,
    /// Ids. An empty project matches no rule that names one.
    pub project: &'a str,
    /// The project of the repository the work is in when that is another one: a rule for it
    /// counts as well, and before one for `project`. Else empty.
    pub repository: &'a str,
    pub contexts: &'a [String],
    /// The column of the issue.
    pub status: Option<&'a str>,
    /// What was chosen on the issue or for this review.
    pub own: Option<&'a Use>,
    /// The name of the project or context with this id: for `why`, asked only
    /// for rules that match.
    pub name: &'a dyn Fn(&str) -> Option<String>,
}

/// What will run, and why. With an `error` nothing can.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Route {
    #[serde(rename = "use")]
    pub pick: Option<Use>,
    /// The provider's name on the screen. With an error: of what was chosen.
    pub provider: String,
    pub label: String,
    pub why: String,
    pub error: Option<String>,
}

impl Route {
    /// What to run, or the reason it cannot.
    pub fn usable(self) -> Result<Use> {
        match (self.pick, self.error) {
            (Some(pick), None) => Ok(pick),
            (_, error) => bail!("{}", error.unwrap_or_default()),
        }
    }
}

/// `GPT-6-Luna · high`: a choice as the user reads it.
pub(crate) fn label(saved: &Saved, pick: &Use) -> String {
    if pick.is_local() {
        let model = saved.near.iter().map(|near| &near.model).find(|m| m.id == pick.model);
        let name = model.map_or(&pick.model[LOCAL.len()..], |model| &model.name);
        // With one level there is nothing to tell.
        let levels = model.is_some_and(|model| model.efforts.len() > 1) && !pick.effort.is_empty();
        return match levels {
            true => format!("{name} · {}", pick.effort),
            false => name.to_string(),
        };
    }
    let known = saved.of(pick.provider).models.iter().find(|m| m.id == pick.model);
    let model = match known {
        Some(model) => model.name.clone(),
        None if pick.model.is_empty() => format!("{}'s own setting", pick.provider.name()),
        None => claude_name(&pick.model).unwrap_or(&pick.model).to_string(),
    };
    match pick.effort.as_str() {
        "" => model,
        effort => format!("{model} · {effort}"),
    }
}

/// Why a choice cannot run, and what to do about it.
struct Missing {
    what: String,
    /// `None` when nothing but another model helps.
    fix: Option<String>,
    /// Nothing of the provider is set up, not even in part.
    untouched: bool,
}

/// What `pick` lacks for `work`; `None` when it can run.
fn missing(saved: &Saved, state: &dyn Fn(ProviderId) -> State, work: Work, pick: &Use) -> Option<Missing> {
    let id = pick.provider;
    if pick.is_local() {
        let is_there = saved.near.iter().any(|near| near.model.id == pick.model);
        return (!is_there).then(|| Missing {
            what: format!("The model {} is not set up on this computer", label(saved, pick)),
            fix: Some(format!("Set it up in {PAGE}")),
            untouched: false,
        });
    }
    let because = |what: &str, fix: Option<String>| {
        Some(Missing {
            what: format!("{} {what}", id.name()),
            fix,
            untouched: false,
        })
    };
    let untouched = |found: Option<Missing>| found.map(|m| Missing { untouched: true, ..m });
    if !id.can().contains(&work) {
        return because(&format!("cannot {}", work.goal()), None);
    }
    if !saved.of(id).enabled {
        return because("is turned off", Some(format!("Turn it on in {PAGE}")));
    }
    let no_model = !id.is_cli() && pick.model.is_empty();
    match state(id) {
        State::NotInstalled => untouched(because("is not installed", Some("Install it".to_string()))),
        // The key first: without it there is no list of models to choose from.
        State::NoKey if no_model => untouched(because(
            "has no API key",
            Some(format!("Add a key and a model in {PAGE}")),
        )),
        State::NoKey => because("has no API key", Some(format!("Add a key in {PAGE}"))),
        _ if no_model => because("has no model", Some(format!("Add a model in {PAGE}"))),
        // A CLI that is there is used while it is still being looked at.
        State::Ready | State::Checking => None,
        State::NotSignedIn => because(
            "is not signed in",
            Some(format!("Run `{}` in Terminal", crate::cli::sign_in_command(id))),
        ),
        State::Failed => because("failed its last check", Some(format!("See why in {PAGE}"))),
    }
}

/// How exactly a rule describes the work, and whether it names the repository the work is in and
/// not only the project around it; `None` when it does not match.
fn weight(rule: &Rule, ask: &Ask) -> Option<(u8, bool)> {
    let inner = rule.project.as_deref().is_some_and(|p| p == ask.repository);
    let conditions = [
        (8, rule.context.as_ref().map(|c| ask.contexts.contains(c))),
        (4, rule.project.as_ref().map(|p| inner || p == ask.project)),
        (2, rule.status.as_deref().map(|s| ask.status == Some(s))),
        (1, rule.work.map(|w| w == ask.work)),
    ];
    let sum = conditions.into_iter().try_fold(0, |sum, (worth, holds)| match holds {
        None => Some(sum),
        Some(true) => Some(sum + worth),
        Some(false) => None,
    });
    Some((sum?, inner))
}

/// A rule in words: "plans in repo-a with Decision, status todo".
fn in_words(rule: &Rule, ask: &Ask) -> String {
    let name = |id: &str, other: &str| (ask.name)(id).unwrap_or_else(|| other.to_string());
    let mut words = rule.work.map_or("everything", Work::words).to_string();
    if let Some(project) = &rule.project {
        words += &format!(" in {}", name(project, "this project"));
    }
    if let Some(context) = &rule.context {
        words += &format!(" with {}", name(context, "this context"));
    }
    if let Some(status) = &rule.status {
        words += &format!(", status {}", status.replace('_', " "));
    }
    words
}

/// The sentences of `why`: for the first choice, and after others were passed over.
struct Reason {
    first: String,
    after: String,
}

/// The first usable choice: the one made for this work, the rules that match
/// (the most exact first), the default, the first provider that is connected.
pub(crate) fn route(ask: &Ask, saved: &Saved, state: &dyn Fn(ProviderId) -> State) -> Route {
    let lacks = |pick: &Use| missing(saved, state, ask.work, pick);
    let shown = |pick: &Use, why: String| Route {
        pick: Some(pick.clone()),
        provider: pick.who().to_string(),
        label: label(saved, pick),
        why,
        error: None,
    };
    if let Some(own) = ask.own {
        let what = if ask.work == Work::Review { "review" } else { "issue" };
        let route = shown(own, format!("Chosen for this {what}"));
        return match lacks(own) {
            None => route,
            Some(Missing { what, fix, .. }) => Route {
                pick: None,
                error: Some(match fix {
                    Some(fix) => format!("{what}. {fix}, or choose another model."),
                    None => format!("{what}. Choose another model."),
                }),
                ..route
            },
        };
    }

    let mut passed: Vec<Missing> = Vec::new();
    for (pick, reason) in by_the_user(ask, saved) {
        match lacks(pick) {
            None if passed.is_empty() => return shown(pick, reason.first),
            None => return shown(pick, format!("{}, so {}", joined(&passed, " and "), reason.after)),
            Some(missing) => passed.push(missing),
        }
    }
    // A default that can never do this work is no default for it. Neither is
    // the one Argus starts with, Codex as it is set up, where there is no Codex.
    let has_default = saved.default.as_ref().is_some_and(|d| {
        if d.is_local() {
            return true;
        }
        let absent = d.model.is_empty() && state(d.provider) == State::NotInstalled;
        d.provider.can().contains(&ask.work) && !absent && !waits_for_a_cli(ask.work, d)
    });
    if !has_default {
        let before = joined(&passed, " and ");
        for id in ProviderId::ALL.into_iter().filter(|id| id.can().contains(&ask.work)) {
            let default = saved.default.as_ref().filter(|d| d.provider == id && !id.is_cli());
            let pick = default.cloned().unwrap_or_else(|| saved.first_choice(id));
            match lacks(&pick) {
                None if before.is_empty() && default.is_some() => return shown(&pick, "The default".to_string()),
                None if before.is_empty() => return shown(&pick, "The first connected provider".to_string()),
                None => return shown(&pick, format!("{before}, so the first connected provider is used")),
                Some(missing) => passed.push(missing),
            }
        }
    }
    Route {
        pick: None,
        provider: String::new(),
        label: String::new(),
        why: String::new(),
        error: Some(match only_near(ask.work, saved).filter(|_| !has_default) {
            Some(error) => error,
            None => nothing_usable(ask.work, &passed, !has_default),
        }),
    }
}

/// Whether the default `pick` does this work only where neither Codex nor Claude can. An API is
/// paid by what it is used for, and the work on an issue takes many requests: it goes there when
/// the user says so for the work or for the issue, or when there is nothing else.
fn waits_for_a_cli(work: Work, pick: &Use) -> bool {
    work == Work::Work && !pick.provider.is_cli()
}

/// What the user decided for this work, in the order it counts.
fn by_the_user<'a>(ask: &Ask, saved: &'a Saved) -> Vec<(&'a Use, Reason)> {
    let mut rules: Vec<((u8, bool), &Rule)> = saved
        .rules
        .iter()
        .filter_map(|rule| Some((weight(rule, ask)?, rule)))
        .collect();
    // Stable: equal weights stay in the order of the list.
    rules.sort_by_key(|(weight, _)| std::cmp::Reverse(*weight));
    let rules = rules.into_iter().map(|(_, rule)| {
        let words = in_words(rule, ask);
        let reason = Reason {
            first: format!("Rule: {words}"),
            after: format!("the rule for {words} is used"),
        };
        (&rule.pick, reason)
    });
    let default = saved.default.iter().filter(|pick| !waits_for_a_cli(ask.work, pick));
    let default = default.map(|pick| {
        let reason = Reason {
            first: "The default".to_string(),
            after: "the default is used".to_string(),
        };
        (pick, reason)
    });
    rules.chain(default).collect()
}

/// Every reason once.
fn joined(passed: &[Missing], between: &str) -> String {
    let mut all: Vec<&str> = Vec::new();
    for missing in passed {
        if !all.contains(&missing.what.as_str()) {
            all.push(&missing.what);
        }
    }
    all.join(between)
}

/// One sentence about what is missing, one about what to do. Of several
/// providers it names the first that needs one more step. `all`: every provider
/// that can do this work was tried.
fn nothing_usable(work: Work, passed: &[Missing], all: bool) -> String {
    let able = || passed.iter().filter_map(|m| Some((m, m.fix.as_ref()?)));
    let nearest = able().find(|(missing, _)| !missing.untouched);
    match nearest.or_else(|| able().next().filter(|_| !all)) {
        Some((missing, fix)) => format!("No model is ready to {}: {}. {fix}.", work.goal(), missing.what),
        None => nothing_set_up(work),
    }
}

/// The same where a model of this computer could do it, which Argus does not choose by itself.
fn only_near(work: Work, saved: &Saved) -> Option<String> {
    let near = saved.near.first()?;
    Some(format!(
        "No model is chosen to {}. Choose {} in {PAGE}.",
        work.goal(),
        near.model.name
    ))
}

fn nothing_set_up(work: Work) -> String {
    match work {
        Work::Review => {
            format!("Code reviews need the OpenAI API or the Anthropic API. Add a key and a model in {PAGE}.")
        }
        Work::Work => format!(
            "Nothing here can change files yet. Install Codex or Claude and sign in, or add a key and a model in {PAGE}."
        ),
        Work::Discuss | Work::Plan => {
            format!("No model is set up yet. Install Codex or Claude, or add a key and a model in {PAGE}.")
        }
    }
}

#[cfg(test)]
mod tests;
