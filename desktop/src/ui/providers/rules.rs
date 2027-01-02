//! "Which model does the work": the default, and the rules as sentences with a menu for each part.

use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{Anchor, AnyElement, Context, IntoElement as _, ParentElement as _, SharedString, Styled as _, div, px};
use gpui_component::button::Button;
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::{Disableable as _, Sizable as _, h_flex, v_flex};

use super::words::{self, WORKS};
use super::{Auto, Picker, ProvidersPage};
use crate::api::board::{BoardContext, COLUMNS};
use crate::api::providers::{Provider, ProvidersResponse, Rule, Use};
use crate::theme::{self, Palette};
use crate::ui::settings::{group, setting_row};
use crate::ui::{icons, parts};

const ORDER: &str = "The most exact rule wins: a context counts more than a project, then the status, then the kind \
                     of work. A model chosen in an issue or for a review beats every rule.";

/// A part of a rule as its menu offers it: what is set, and its words.
type Choice = (Option<String>, String);

/// A model for `work` that can run now: the default, else the first one there is.
fn usable(providers: &[Provider], default: Option<&Use>, work: Option<&str>) -> Option<Use> {
    let fits = |p: &&Provider| words::missing(p).is_none() && work.is_none_or(|w| p.can(w));
    let all = || providers.iter().filter(fits);
    if let Some(pick) = default.filter(|d| all().any(|p| p.id == d.group())) {
        return Some(pick.clone());
    }
    // A model of this computer is smaller: it is proposed when there is nothing else.
    let (here, others): (Vec<_>, Vec<_>) = all().partition(|p| p.is_here());
    others.into_iter().chain(here).find_map(|p| match p.models.first() {
        None if !p.is_cli() => None,
        None => Some(p.choice("", "")),
        Some(first) => Some(p.choice(&first.id, &first.effort)),
    })
}

/// What happens without a rule: work the default cannot do goes to another provider.
fn no_rules(providers: &[Provider], default: Option<&Use>) -> &'static str {
    let default = default.and_then(|d| providers.iter().find(|p| p.id == d.group()));
    let lacks = |work: &str| default.is_some_and(|p| !p.can(work));
    if lacks("review") {
        "No rules yet: the default does everything except code reviews, which need an API key or a model on this computer."
    } else if lacks("work") {
        "No rules yet: the default does everything except changing files, which needs Codex or Claude."
    } else if default.is_some_and(|p| !p.is_cli() && !p.is_here()) {
        // The engine keeps it so: an API bills each request, and a run that changes files has many.
        "No rules yet: the default does everything, but Codex or Claude changes files while one of them is ready. \
         Add a rule to let this API change files."
    } else {
        "No rules yet: the default does everything."
    }
}

/// Sets the kind of work. A review has no context and no status, and its model must be able to do
/// it: one that cannot is replaced when there is another.
fn set_work(rule: &mut Rule, work: Option<String>, providers: &[Provider], default: Option<&Use>) {
    if work.as_deref() == Some("review") {
        (rule.context, rule.status) = (None, None);
    }
    let can = |p: &Provider| work.as_deref().is_none_or(|w| p.can(w));
    if !providers.iter().any(|p| p.id == rule.pick.group() && can(p))
        && let Some(pick) = usable(providers, default, work.as_deref())
    {
        rule.pick = pick;
    }
    rule.work = work;
}

/// Sets the project; a context of another one no longer fits.
fn set_project(rule: &mut Rule, project: Option<String>, contexts: &[BoardContext]) {
    if let (Some(project), Some(context)) = (&project, &rule.context)
        && !contexts.iter().any(|c| c.id == *context && c.project_id == *project)
    {
        rule.context = None;
    }
    rule.project = project;
}

impl ProvidersPage {
    pub(super) fn choices(&self, all: &ProvidersResponse, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let data = self.data.clone();
        let default = Picker {
            id: "default-model".into(),
            providers: &all.providers,
            works: &["discuss", "plan", "work", "review"],
            chosen: all.default.as_ref(),
            auto: Some(Auto {
                label: "First connected".into(),
                why: vec!["The first provider above that is connected and can do the work".into()],
            }),
            anchor: Anchor::TopRight,
        }
        .build(p, move |pick, _, cx| data.update(cx, |d, cx| d.set_default(pick, cx)));
        let mut rows = vec![setting_row("Default", None, default, p)];
        rows.extend((0..all.rules.len()).map(|ix| self.rule(all, ix, p, cx)));

        let new = usable(&all.providers, all.default.as_ref(), Some("plan"));
        let hint = match (&new, all.rules.is_empty()) {
            (None, _) => Some("Connect a provider first."),
            (_, true) => Some(no_rules(&all.providers, all.default.as_ref())),
            _ => None,
        };
        rows.push(
            h_flex()
                .gap(theme::MD)
                .child(
                    Button::new("rule-add")
                        .label("Add a rule")
                        .icon(icons::dense::plus().size(px(12.)))
                        .small()
                        .flex_none()
                        .rounded(theme::RADIUS_BUTTON)
                        .disabled(new.is_none())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let Some(pick) = new.clone() else { return };
                            let rule = Rule {
                                work: Some("plan".into()),
                                pick,
                                ..Default::default()
                            };
                            this.data.update(cx, |d, cx| d.edit_rules(|rules| rules.push(rule), cx));
                        })),
                )
                .children(hint.map(|hint| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(theme::CAPTION)
                        .text_color(p.dim)
                        .child(hint)
                }))
                .into_any_element(),
        );
        v_flex()
            .w_full()
            .gap(theme::SM)
            .child(group(Some("Which model does the work"), rows, p))
            .child(div().text_size(theme::CAPTION).text_color(p.dim).child(ORDER))
            .into_any_element()
    }

    /// One rule: "*Plans* in *any project* with *any context* and *any status* use *Opus · high*".
    fn rule(&self, all: &ProvidersResponse, ix: usize, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let rule = &all.rules[ix];
        let state = self.state.read(cx);
        let board = self.data.read(cx).board.value.clone();
        let contexts = board.as_ref().map(|b| b.contexts.clone());
        let said = words::sentence(
            rule,
            state.projects.as_ref().map(|all| all.projects.as_slice()),
            contexts.as_deref(),
        );
        let contexts = contexts.unwrap_or_default();

        let works: Vec<Choice> = WORKS.map(|(id, name)| (id.map(String::from), name.to_string())).into();
        let mut projects: Vec<Choice> = vec![(None, "Any project".into())];
        projects.extend(
            state
                .projects_sorted()
                .into_iter()
                .map(|p| (Some(p.id.clone()), p.name.clone())),
        );
        let mut linked: Vec<Choice> = vec![(None, "Any context".into())];
        linked.extend(
            contexts
                .iter()
                .filter(|c| rule.project.as_ref().is_none_or(|p| *p == c.project_id))
                .map(|c| {
                    let project = state.project(&c.project_id).filter(|_| rule.project.is_none());
                    let name = project.map_or(c.title.clone(), |p| format!("{} ({})", c.title, p.name));
                    (Some(c.id.clone()), name)
                }),
        );
        let mut columns: Vec<Choice> = vec![(None, "Any status".into())];
        columns.extend(COLUMNS.map(|(id, name)| (Some(id.to_string()), name.to_string())));

        let word = |text: &str| div().flex_none().text_color(p.dim).child(text.to_string());
        let (providers, default) = (all.providers.clone(), all.default.clone());
        let mut sentence = vec![
            self.part(("work", ix), said.work, &rule.work, works, move |rule, work| {
                set_work(rule, work, &providers, default.as_ref())
            }),
            word("in").into_any_element(),
            self.part(
                ("project", ix),
                said.project,
                &rule.project,
                projects,
                move |rule, project| set_project(rule, project, &contexts),
            ),
        ];
        if rule.work.as_deref() != Some("review") {
            sentence.extend([
                word("with").into_any_element(),
                self.part(("context", ix), said.context, &rule.context, linked, |rule, context| {
                    rule.context = context
                }),
                word("and").into_any_element(),
                self.part(("status", ix), said.status, &rule.status, columns, |rule, status| {
                    rule.status = status
                }),
            ]);
        }
        let work = [rule.work.as_deref().unwrap_or_default()];
        let data = self.data.clone();
        let model = Picker {
            id: format!("rule-model-{ix}").into(),
            providers: &all.providers,
            works: match &rule.work {
                Some(_) => &work,
                None => &["discuss", "plan", "work", "review"],
            },
            chosen: Some(&rule.pick),
            auto: None,
            anchor: Anchor::TopLeft,
        }
        .build(p, move |pick, _, cx| {
            let Some(pick) = pick else { return };
            data.update(cx, |d, cx| {
                d.edit_rules(
                    |rules| {
                        if let Some(rule) = rules.get_mut(ix) {
                            rule.pick = pick;
                        }
                    },
                    cx,
                )
            });
        });
        sentence.extend([word(said.verb).into_any_element(), model]);

        let remove = parts::row_button(("rule-remove", ix), icons::trash(), "Remove this rule").on_click(cx.listener(
            move |this, _, _, cx| {
                this.data.update(cx, |d, cx| {
                    d.edit_rules(
                        |rules| {
                            if ix < rules.len() {
                                rules.remove(ix);
                            }
                        },
                        cx,
                    )
                });
            },
        ));
        v_flex()
            .w_full()
            .gap(theme::XS)
            .child(
                h_flex()
                    .w_full()
                    .items_start()
                    .gap(theme::SM)
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .flex_wrap()
                            .gap(theme::ICON_GAP)
                            .children(sentence),
                    )
                    .child(remove),
            )
            .when_some(said.gone, |s, gone| {
                s.child(div().text_size(theme::CAPTION).text_color(p.warn).child(gone))
            })
            .into_any_element()
    }

    /// A word of a rule that opens to what it can be.
    fn part(
        &self,
        (name, ix): (&str, usize),
        label: String,
        current: &Option<String>,
        choices: Vec<Choice>,
        set: impl Fn(&mut Rule, Option<String>) + 'static,
    ) -> AnyElement {
        let (data, current, set) = (self.data.clone(), current.clone(), Rc::new(set));
        Button::new(SharedString::from(format!("rule-{name}-{ix}")))
            .label(label.clone())
            .dropdown_caret(true)
            .small()
            .max_w(px(220.))
            .rounded(theme::RADIUS_BUTTON)
            // A long name is cut on the button.
            .tooltip(label)
            .dropdown_menu(move |menu, _, _| {
                let menu = menu.scrollable(true).max_h(px(420.));
                choices.iter().cloned().fold(menu, |menu, (value, words)| {
                    let (data, set) = (data.clone(), set.clone());
                    menu.item(
                        PopupMenuItem::new(words)
                            .checked(value == current)
                            .on_click(move |_, _, cx| {
                                data.update(cx, |d, cx| {
                                    d.edit_rules(
                                        |rules| {
                                            if let Some(rule) = rules.get_mut(ix) {
                                                set(rule, value.clone());
                                            }
                                        },
                                        cx,
                                    )
                                });
                            }),
                    )
                })
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider(id: &str, state: &str, can: &[&str]) -> Provider {
        Provider {
            id: id.into(),
            kind: if id == "codex" { "cli" } else { "api" }.into(),
            can: can.iter().map(|w| w.to_string()).collect(),
            enabled: true,
            state: state.into(),
            ..Default::default()
        }
    }

    fn pick(provider: &str) -> Use {
        Use {
            provider: provider.into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_new_rule_takes_a_model_that_can_run() {
        let mut all = [
            provider("codex", "ready", &["plan", "work"]),
            provider("openai", "ready", &["review"]),
        ];
        assert_eq!(usable(&all, Some(&pick("codex")), Some("plan")), Some(pick("codex")));
        assert_eq!(
            usable(&all, None, Some("plan")),
            Some(pick("codex")),
            "a CLI needs no model"
        );
        assert_eq!(usable(&all, None, Some("review")), None, "an API does");
        all[1].models = vec![Default::default()];
        assert_eq!(usable(&all, Some(&pick("codex")), Some("review")), Some(pick("openai")));
        all[0].enabled = false;
        assert_eq!(usable(&all, Some(&pick("codex")), Some("plan")), None);
    }

    #[test]
    fn what_the_default_cannot_do_is_said() {
        let all = [
            provider("codex", "ready", &["discuss", "plan", "work"]),
            provider("openai", "ready", &["discuss", "plan", "review"]),
        ];
        let said = |default: Option<&str>| no_rules(&all, default.map(pick).as_ref());
        assert!(
            said(Some("codex")).ends_with("except code reviews, which need an API key or a model on this computer.")
        );
        assert!(said(Some("openai")).ends_with("except changing files, which needs Codex or Claude."));
        assert_eq!(said(None), "No rules yet: the default does everything.");
        // An engine since 0.10 says that an API can change files too.
        let all = [
            provider("codex", "ready", &["discuss", "plan", "work"]),
            provider("openai", "ready", &["discuss", "plan", "work", "review"]),
        ];
        let said = no_rules(&all, Some(&pick("openai")));
        assert!(said.ends_with("Add a rule to let this API change files."), "{said}");
    }

    #[test]
    fn the_parts_of_a_rule_stay_in_step() {
        let mut all = [
            provider("codex", "ready", &["plan", "work"]),
            provider("openai", "ready", &["review"]),
        ];
        all[1].models = vec![Default::default()];
        let contexts = [BoardContext {
            id: "c1".into(),
            project_id: "p1".into(),
            ..Default::default()
        }];
        let mut rule = Rule {
            context: Some("c1".into()),
            status: Some("todo".into()),
            pick: pick("codex"),
            ..Default::default()
        };
        set_project(&mut rule, Some("p1".into()), &contexts);
        assert_eq!(rule.context.as_deref(), Some("c1"));
        set_project(&mut rule, Some("p2".into()), &contexts);
        assert_eq!((rule.context.as_deref(), rule.project.as_deref()), (None, Some("p2")));

        set_work(&mut rule, Some("work".into()), &all, None);
        assert_eq!(
            (rule.pick.provider.as_str(), rule.status.as_deref()),
            ("codex", Some("todo"))
        );
        set_work(&mut rule, Some("review".into()), &all, None);
        assert_eq!((rule.pick.provider.as_str(), rule.status), ("openai", None));
    }
}
