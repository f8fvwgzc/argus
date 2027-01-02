//! The button a model is chosen with, wherever work starts: in an issue, for a review, as the
//! default and in a rule. It opens to "Auto", with what that is now and why, and the configured
//! models of every provider that can do the work; the reasoning level is a second, smaller button.

use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, App, FontWeight, IntoElement as _, ParentElement as _, SharedString, Styled as _, Window, div,
    px,
};
use gpui_component::Sizable as _;
use gpui_component::button::Button;
use gpui_component::h_flex;
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};

use super::words;
use crate::api::providers::{Provider, Route, Use, provider_name};
use crate::theme::{self, Palette};
use crate::ui::parts;
use crate::ui::widgets::folded;

/// Widest label of the button.
const BUTTON: f32 = 220.;
/// What a level of "" is called: none is sent.
const NO_LEVEL: &str = "no level";

/// What is used when nothing is chosen.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Auto {
    /// On the button.
    pub label: String,
    /// What it is now and why, under it in the menu and in the tooltip.
    pub why: Vec<String>,
}

impl Auto {
    /// "Auto" of the routes of the kinds of work a page starts, each with the name of its button.
    pub fn of(routes: &[(&str, &Route)]) -> Self {
        let said = |route: &Route| match &route.error {
            Some(error) => error.replace('`', ""),
            None if route.why.is_empty() => route.label.clone(),
            None => format!("{}. {}", route.label, route.why),
        };
        let Some((_, first)) = routes.first() else {
            return Self::default();
        };
        let labels = distinct(routes.iter().map(|(_, r)| r.label.as_str()));
        let models = distinct(routes.iter().map(|(_, r)| without_level(r)));
        let label = match (labels.as_slice(), models.as_slice()) {
            ([], _) => "Auto".to_string(),
            ([one], _) | (_, [one]) => format!("Auto · {one}"),
            (_, many) => format!("Auto · {} models", many.len()),
        };
        let same = routes.iter().all(|(_, route)| said(route) == said(first));
        let mut why: Vec<String> = match same {
            true => vec![said(first)],
            false => routes.iter().map(|(name, r)| format!("{name}: {}", said(r))).collect(),
        };
        why.retain(|line| !line.is_empty());
        Self { label, why }
    }

    /// "Auto" while a model is chosen: the routes then tell of that one.
    pub fn by_rules() -> Self {
        Self {
            label: "Auto".into(),
            why: vec!["The rules in Settings > AI providers decide".into()],
        }
    }
}

/// The texts that are not empty, each once.
fn distinct<'a>(texts: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut out: Vec<&str> = texts.filter(|text| !text.is_empty()).collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// The label of a route without the reasoning level: the model alone.
fn without_level(route: &Route) -> &str {
    let level = route.pick.as_ref().map_or("", |pick| pick.effort.as_str());
    let name = route
        .label
        .strip_suffix(level)
        .and_then(|rest| rest.strip_suffix(" · "));
    name.unwrap_or(&route.label)
}

/// A row of the menu.
#[derive(Debug, Clone)]
enum Entry {
    /// A provider, and what keeps it from some or all of the work.
    Provider { name: String, note: Option<String> },
    Model {
        pick: Use,
        name: String,
        usable: bool,
        chosen: bool,
    },
}

/// The rows below "Auto": providers that can do one of `works`, with their models.
fn entries(providers: &[Provider], works: &[&str], chosen: Option<&Use>) -> Vec<Entry> {
    let mut out = Vec::new();
    for provider in providers.iter().filter(|p| works.iter().any(|w| p.can(w))) {
        let missing = words::missing(provider);
        let current = chosen.filter(|c| c.group() == provider.id);
        let use_of = |model: &str, effort: &str| provider.choice(model, effort);
        let mut picks: Vec<Use> = provider.models.iter().map(|m| use_of(&m.id, &m.effort)).collect();
        if provider.is_cli() {
            picks.push(use_of("", ""));
        }
        // One that was chosen before it was taken off the list is still what runs.
        picks.extend(current.filter(|c| picks.iter().all(|p| p.model != c.model)).cloned());
        let note = missing
            .or_else(|| picks.is_empty().then_some("No model yet"))
            .or_else(|| (works.contains(&"work") && !provider.can("work")).then_some("Cannot change files"))
            .or_else(|| provider.is_here().then_some("On this computer"));
        out.push(Entry::Provider {
            name: provider_name(&provider.id).into(),
            note: note.map(String::from),
        });
        out.extend(picks.into_iter().map(|pick| Entry::Model {
            name: match pick.model.as_str() {
                "" => words::model(providers, &pick),
                id => {
                    let known = provider.models.iter().find(|m| m.id == id);
                    known.map_or(id, |m| m.label()).to_string()
                }
            },
            usable: missing.is_none(),
            chosen: current.is_some_and(|c| c.model == pick.model),
            pick,
        }));
    }
    out
}

/// The levels the model of `pick` has, and the one it is used with when that is another.
fn levels(providers: &[Provider], pick: &Use) -> Vec<String> {
    let provider = providers.iter().find(|p| p.id == pick.group());
    let model = provider.and_then(|p| p.models.iter().find(|m| m.id == pick.model));
    with_current(model.map(|m| m.efforts.clone()).unwrap_or_default(), &pick.effort)
}

fn with_current(mut levels: Vec<String>, current: &str) -> Vec<String> {
    if !current.is_empty() && levels.iter().all(|level| level != current) {
        levels.push(current.to_string());
    }
    levels
}

type OnPick = Rc<dyn Fn(Option<Use>, &mut Window, &mut App)>;

/// The two buttons. See the module docs.
pub struct Picker<'a> {
    pub id: SharedString,
    pub providers: &'a [Provider],
    /// The kinds of work started here; a provider that can do none of them is left out.
    pub works: &'a [&'a str],
    pub chosen: Option<&'a Use>,
    /// `None` where a model must be chosen.
    pub auto: Option<Auto>,
    /// The corner of the menu that stays at the button: the bottom one opens it upwards.
    pub anchor: Anchor,
}

impl Picker<'_> {
    /// `on_pick` gets the new choice, `None` for "Auto".
    pub fn build(self, p: &Palette, on_pick: impl Fn(Option<Use>, &mut Window, &mut App) + 'static) -> AnyElement {
        let on_pick: OnPick = Rc::new(on_pick);
        let level = self.chosen.and_then(|pick| {
            let levels = levels(self.providers, pick);
            (!levels.is_empty()).then(|| {
                let (pick, on_pick) = (pick.clone(), on_pick.clone());
                level_button(
                    format!("{}-level", self.id),
                    &pick.effort.clone(),
                    levels,
                    self.anchor,
                    move |effort, window, cx| {
                        let pick = Use { effort, ..pick.clone() };
                        on_pick(Some(pick), window, cx);
                    },
                )
            })
        });
        h_flex()
            .min_w_0()
            .gap(theme::XS)
            .child(self.model_button(p, on_pick))
            .children(level)
            .into_any_element()
    }

    fn model_button(self, p: &Palette, on_pick: OnPick) -> AnyElement {
        let (label, tip) = match (self.chosen, &self.auto) {
            (Some(pick), _) => {
                let model = words::model(self.providers, pick);
                let who = provider_name(pick.group());
                (model.clone(), format!("{who}: {}", words::label(self.providers, pick)))
            }
            (None, Some(auto)) => (auto.label.clone(), auto.why.join("\n")),
            (None, None) => ("Choose a model".into(), "Which model does it".into()),
        };
        let entries = entries(self.providers, self.works, self.chosen);
        let (auto, is_auto, p) = (self.auto, self.chosen.is_none(), *p);
        Button::new(self.id)
            .label(label)
            .dropdown_caret(true)
            .small()
            .max_w(px(BUTTON))
            .rounded(theme::RADIUS_BUTTON)
            .tooltip(folded(&tip))
            .dropdown_menu_with_anchor(self.anchor, move |menu, _, _| {
                let mut menu = menu.scrollable(true).max_h(px(420.));
                if let Some(auto) = auto.clone() {
                    let on_pick = on_pick.clone();
                    menu = menu
                        .item(
                            parts::menu_item(auto.label, &lines(&auto.why), &p)
                                .accessibility_label("Auto")
                                .checked(is_auto)
                                .on_click(move |_, window, cx| on_pick(None, window, cx)),
                        )
                        .separator();
                }
                entries.iter().cloned().fold(menu, |menu, entry| match entry {
                    Entry::Provider { name, note } => menu
                        .item(PopupMenuItem::element(move |_, _| heading(&name, note.as_deref(), &p)).disabled(true)),
                    Entry::Model {
                        pick,
                        name,
                        usable,
                        chosen,
                    } => {
                        let (on_pick, level, spoken) = (on_pick.clone(), pick.effort.clone(), name.clone());
                        menu.item(
                            PopupMenuItem::element(move |_, _| model_row(&name, &level, usable, &p))
                                .accessibility_label(spoken)
                                .checked(chosen)
                                .disabled(!usable)
                                .on_click(move |_, window, cx| {
                                    // A second click on the chosen one keeps its level.
                                    if !chosen {
                                        on_pick(Some(pick.clone()), window, cx);
                                    }
                                }),
                        )
                    }
                })
            })
            .into_any_element()
    }
}

/// The menu of a reasoning level. "No level" sends none, for a model that does not reason.
pub(super) fn level_button(
    id: impl Into<SharedString>,
    current: &str,
    levels: Vec<String>,
    anchor: Anchor,
    on_pick: impl Fn(String, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let (on_pick, current) = (Rc::new(on_pick), current.to_string());
    let name = |level: &str| {
        if level.is_empty() {
            NO_LEVEL.to_string()
        } else {
            level.to_string()
        }
    };
    Button::new(id.into())
        .label(name(&current))
        .dropdown_caret(true)
        .small()
        .flex_none()
        .rounded(theme::RADIUS_BUTTON)
        .tooltip("How hard it thinks")
        .dropdown_menu_with_anchor(anchor, move |menu, _, _| {
            let levels = with_current(levels.clone(), &current)
                .into_iter()
                .chain([String::new()]);
            levels.fold(menu, |menu, level| {
                let on_pick = on_pick.clone();
                menu.item(
                    PopupMenuItem::new(name(&level))
                        .checked(level == current)
                        .on_click(move |_, window, cx| on_pick(level.clone(), window, cx)),
                )
            })
        })
        .into_any_element()
}

fn lines(texts: &[String]) -> Vec<SharedString> {
    texts.iter().cloned().map(SharedString::from).collect()
}

pub(crate) fn heading(name: &str, note: Option<&str>, p: &Palette) -> AnyElement {
    h_flex()
        .w(parts::MENU_ROW)
        .gap(theme::SM)
        .text_size(theme::LABEL)
        .text_color(p.dim)
        .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(name.to_string()))
        .children(note.map(|note| div().flex_none().child(note.to_string())))
        .into_any_element()
}

fn model_row(name: &str, level: &str, usable: bool, p: &Palette) -> AnyElement {
    h_flex()
        .w(parts::MENU_ROW)
        .gap(theme::SM)
        .when(!usable, |s| s.text_color(p.dim))
        .child(div().flex_1().min_w_0().truncate().child(name.to_string()))
        .child(
            div()
                .flex_none()
                .text_size(theme::LABEL)
                .text_color(p.dim)
                .child(level.to_string()),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::providers::{Model, ProvidersResponse};

    fn provider(id: &str, state: &str, can: &[&str], models: &[&str]) -> Provider {
        let model = |id: &&str| Model {
            id: id.to_string(),
            name: id.to_uppercase(),
            effort: "high".into(),
            efforts: vec!["low".into(), "high".into()],
        };
        Provider {
            id: id.into(),
            kind: if matches!(id, "codex" | "claude") { "cli" } else { "api" }.into(),
            can: can.iter().map(|w| w.to_string()).collect(),
            enabled: true,
            state: state.into(),
            models: models.iter().map(model).collect(),
            ..Default::default()
        }
    }

    fn four() -> Vec<Provider> {
        const CLI: [&str; 3] = ["discuss", "plan", "work"];
        const API: [&str; 3] = ["discuss", "plan", "review"];
        vec![
            provider("codex", "ready", &CLI, &["luna"]),
            provider("claude", "not_signed_in", &CLI, &["opus"]),
            provider("openai", "ready", &API, &["gpt"]),
            provider("anthropic", "no_key", &API, &[]),
        ]
    }

    /// `Codex`, `Claude (Not signed in)`, `+ LUNA`, `- OPUS` for one that cannot be chosen, `* …`
    /// for the chosen one.
    fn shown(works: &[&str], chosen: Option<&Use>) -> Vec<String> {
        entries(&four(), works, chosen)
            .into_iter()
            .map(|entry| match entry {
                Entry::Provider { name, note: None } => name,
                Entry::Provider { name, note: Some(note) } => format!("{name} ({note})"),
                Entry::Model { name, chosen: true, .. } => format!("* {name}"),
                Entry::Model { name, usable: true, .. } => format!("+ {name}"),
                Entry::Model { name, .. } => format!("- {name}"),
            })
            .collect()
    }

    #[test]
    fn the_models_of_this_computer_stand_under_argus_own_agent() {
        let mut all = ProvidersResponse {
            providers: four(),
            here: Some(provider(
                "local",
                "ready",
                &["discuss", "plan", "work", "review"],
                &["local/qwen"],
            )),
            ..Default::default()
        };
        // Codex has it in its list too: there it would be worked with by Codex.
        all.providers[0]
            .models
            .push(all.here.as_ref().unwrap().models[0].clone());
        let all = all.with_here().providers;
        let pick = all[0].choice("local/qwen", "low");
        assert_eq!((pick.provider.as_str(), pick.group()), ("codex", "local"));
        let rows = entries(&all, &["work"], Some(&pick));
        let begins: Vec<String> = rows
            .iter()
            .take(4)
            .map(|entry| match entry {
                Entry::Provider { name, note } => format!("{name} ({})", note.as_deref().unwrap_or("")),
                Entry::Model { name, chosen, .. } => format!("{name} {chosen}"),
            })
            .collect();
        assert_eq!(
            begins,
            [
                "Argus agent (On this computer)",
                "LOCAL/QWEN true",
                "Codex ()",
                "LUNA false"
            ]
        );
        assert_eq!(levels(&all, &pick), ["low", "high"]);
        assert_eq!(words::label(&all, &pick), "LOCAL/QWEN · low");
    }

    #[test]
    fn only_providers_that_can_do_the_work_are_offered() {
        assert_eq!(
            shown(&["review"], None),
            ["OpenAI API", "+ GPT", "Anthropic API (No API key)"]
        );
        assert_eq!(
            shown(&["work"], None),
            [
                "Codex",
                "+ LUNA",
                "+ Codex's own setting",
                "Claude (Not signed in)",
                "- OPUS",
                "- Claude's own setting"
            ]
        );
        let issue = shown(&["discuss", "plan", "work"], None);
        assert!(issue.contains(&"OpenAI API (Cannot change files)".to_string()));
    }

    #[test]
    fn a_choice_that_is_not_on_the_list_is_still_shown() {
        let mut pick = Use {
            provider: "openai".into(),
            model: "gpt".into(),
            effort: "low".into(),
        };
        assert_eq!(shown(&["review"], Some(&pick))[1], "* GPT");
        pick.model = "older".into();
        assert_eq!(shown(&["review"], Some(&pick))[..3], ["OpenAI API", "+ GPT", "* older"]);
        assert_eq!(levels(&four(), &pick), ["low"]);
        pick.model = "gpt".into();
        assert_eq!(levels(&four(), &pick), ["low", "high"]);
        pick.effort = "max".into();
        assert_eq!(levels(&four(), &pick), ["low", "high", "max"]);
    }

    #[test]
    fn auto_says_what_it_is_and_why() {
        let route = |label: &str, why: &str| Route {
            label: label.into(),
            why: why.into(),
            ..Default::default()
        };
        let (luna, opus) = (route("Luna · high", "The default"), route("Opus", "Rule: plans"));
        let same = Auto::of(&[("Ask", &luna), ("Start work", &luna)]);
        assert_eq!(same.label, "Auto · Luna · high");
        assert_eq!(same.why, ["Luna · high. The default"]);
        let two = Auto::of(&[("Ask", &luna), ("Make plan", &opus)]);
        assert_eq!(two.label, "Auto · 2 models");
        assert_eq!(
            two.why,
            ["Ask: Luna · high. The default", "Make plan: Opus. Rule: plans"]
        );
        let at = |level: &str| Route {
            pick: Some(Use {
                effort: level.into(),
                ..Default::default()
            }),
            ..route(&format!("Luna · {level}"), "")
        };
        let levels = Auto::of(&[("Ask", &at("high")), ("Make plan", &at("xhigh"))]);
        assert_eq!(levels.label, "Auto · Luna", "one model, at two levels");
        assert_eq!(levels.why, ["Ask: Luna · high", "Make plan: Luna · xhigh"]);
        let none = Route {
            error: Some("Run `codex login` in Terminal.".into()),
            ..Default::default()
        };
        assert_eq!(Auto::of(&[("Ask", &none)]).why, ["Run codex login in Terminal."]);
        assert_eq!(Auto::of(&[("Ask", &none)]).label, "Auto");
        // An older daemon says nothing.
        assert!(Auto::of(&[("Ask", &Route::default())]).why.is_empty());
    }
}
