//! "My agent in shop": what the agent of this person does by itself in a workspace when
//! somebody asks it, with which program, and how often. Nothing is chosen before the person
//! chose it, and nothing of it changes before "Save".

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Window, div, px,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::checkbox::Checkbox;
use gpui_component::dialog::DialogId;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};

use super::agent_words::{LEVELS, level_text};
use super::data::TeamData;
use super::dialogs::{label, plain, quiet, refused};
use super::form_parts::{one_of, send};
use super::{calls, core_words};
use crate::api::providers::{Provider, Use};
use crate::api::team::Workspace;
use crate::api::workspace::{AgentPatch, MyAgent, agent, level};
use crate::theme::{self, Palette};
use crate::ui::composer::is_own_click;
use crate::ui::overlay::{self, Width, button};
use crate::ui::providers::{Auto, Picker};
use crate::ui::widgets::{self, Tone};

/// The question over the four choices.
pub const QUESTION: &str = "What may it do by itself when somebody asks?";
/// What such a run may read and reach.
pub const CLOSED: &str = "It runs here and can read what you have not committed. It cannot read files like .env, and it \
                          has no network.";
/// The same for a run that works on the computer of the member who has the repository.
fn closed(there: Option<&str>) -> String {
    match there {
        Some(name) => format!(
            "The program runs here and the code stays on {name}'s computer. It cannot read your files here. Over \
             there it cannot read files like .env, and it runs commands such as tests only when {name} allows it."
        ),
        None => CLOSED.into(),
    }
}
/// The most runs the engine takes, in an hour and in a day.
const MOST: (i64, i64) = (100, 1_000);

struct AgentForm {
    data: Entity<TeamData>,
    workspace: String,
    /// Which of [`LEVELS`]; `None`: the person did not choose yet.
    level: Option<usize>,
    /// The programs of this computer; empty until they are here.
    providers: Vec<Provider>,
    /// `None`: as Settings say.
    pick: Option<Use>,
    hour: Entity<InputState>,
    day: Entity<InputState>,
    /// The pull requests it opens are drafts.
    draft: bool,
    /// The other agents of this computer read the chat.
    reads: bool,
    sent: bool,
    refusal: Option<SharedString>,
    dialog: Option<DialogId>,
}

/// Which of the choices is the one of the engine.
fn at(mine: &MyAgent) -> Option<usize> {
    let known = LEVELS.iter().position(|(level, ..)| *level == mine.level);
    known.filter(|_| mine.chosen)
}

/// The choice is the one that opens pull requests: only then it is asked whether as a draft.
fn opens_pulls(level: Option<usize>) -> bool {
    level.is_some_and(|at| LEVELS[at].0 == level::PULLS)
}

/// What the form changes: only what is other than it was, and only what the form shows.
fn patch(mine: &MyAgent, level: Option<usize>, pick: &Option<Use>, runs: (i64, i64), draft: bool) -> AgentPatch {
    let draft = (opens_pulls(level) && draft != mine.draft).then_some(draft);
    let level = level.filter(|level| Some(*level) != at(mine));
    AgentPatch {
        level: level.map(|level| LEVELS[level].0.to_string()),
        pick: (*pick != mine.pick).then(|| pick.clone()),
        per_hour: (runs.0 != mine.per_hour).then_some(runs.0),
        per_day: (runs.1 != mine.per_day).then_some(runs.1),
        draft,
    }
}

/// The two numbers as they were typed, or why they do not do.
fn runs(hour: &str, day: &str) -> Result<(i64, i64), String> {
    let number = |typed: &str, most: i64, of: &str| {
        let number = typed.trim().parse::<i64>().ok();
        let number = number.filter(|number| (1..=most).contains(number));
        number.ok_or_else(|| format!("The runs of {of} are a number from 1 to {}.", widgets::n(most)))
    };
    Ok((number(hour, MOST.0, "an hour")?, number(day, MOST.1, "a day")?))
}

/// What one run costs, and who can start one.
pub fn whose_account(workspace: &Workspace) -> String {
    let mine = workspace.my_agent();
    let handle = workspace
        .own()
        .and_then(|me| me.agent.as_ref())
        .map(|agent| agent.handle.trim());
    let who = match handle.filter(|handle| !handle.is_empty()) {
        Some(handle) => format!(" Teammates can start one by writing @{handle}."),
        None => " Teammates can start one by writing its name.".into(),
    };
    let (hour, day) = (mine.per_hour.max(1), mine.per_day.max(1));
    format!("Each run uses your account and your plan: at most {hour} an hour and {day} a day.{who}")
}

/// Opens the dialog of the own agent in a workspace.
pub fn open(data: &Entity<TeamData>, workspace: &str, window: &mut Window, cx: &mut App) {
    let Some(shown) = data.read(cx).workspace(workspace).cloned() else {
        return;
    };
    let mine = shown.my_agent();
    let input = |runs: i64, most: i64, window: &mut Window, cx: &mut App| {
        cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(runs.clamp(1, most).to_string())
                .step(1.)
                .min(1.)
                .max(most as f64)
        })
    };
    let hour = input(mine.per_hour, MOST.0, window, cx);
    let day = input(mine.per_day, MOST.1, window, cx);
    let form = cx.new(|cx| {
        cx.observe(data, |_, _, cx| cx.notify()).detach();
        for input in [&hour, &day] {
            cx.subscribe_in(
                input,
                window,
                |this: &mut AgentForm, _, event, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.save(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            )
            .detach();
        }
        let form = AgentForm {
            data: data.clone(),
            workspace: workspace.to_string(),
            level: at(&mine),
            providers: Vec::new(),
            pick: mine.pick.clone(),
            hour,
            day,
            draft: mine.draft,
            reads: shown.agents_read,
            sent: false,
            refusal: None,
            dialog: None,
        };
        form.ask_providers(cx);
        form
    });
    let title = format!("My agent in {}", shown.name);
    let dialog = overlay::open(title, Width::Form, &form, window, cx);
    form.update(cx, |form, _| form.dialog = Some(dialog));
}

impl AgentForm {
    fn ask_providers(&self, cx: &mut Context<Self>) {
        let state = self.data.read(cx).app_state().clone();
        let task = state.read(cx).call(cx, calls::programs);
        cx.spawn(async move |this, cx| {
            // Without them the program stays the one of Settings.
            if let Ok(providers) = task.await {
                this.update(cx, |this, cx| {
                    this.providers = providers;
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn typed(&self, cx: &App) -> Result<(i64, i64), String> {
        runs(&self.hour.read(cx).value(), &self.day.read(cx).value())
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = self.data.read(cx).workspace(&self.workspace).cloned() else {
            return;
        };
        if self.sent || self.level.is_none() {
            return;
        }
        let runs = match self.typed(cx) {
            Ok(runs) => runs,
            Err(why) => {
                self.refusal = Some(why.into());
                cx.notify();
                return;
            }
        };
        let patch = patch(&shown.my_agent(), self.level, &self.pick, runs, self.draft);
        let reads = (self.reads != shown.agents_read).then_some(self.reads);
        (self.sent, self.refusal) = (true, None);
        cx.notify();
        let state = self.data.read(cx).app_state().clone();
        let (data, id) = (self.data.clone(), self.workspace.clone());
        send(
            &state,
            window,
            cx,
            move |client| {
                let mut answer = None;
                if patch != AgentPatch::default() {
                    answer = Some(calls::set_agent(client, &id, &patch)?);
                }
                if let Some(read) = reads {
                    answer = Some(calls::set_agents_read(client, &id, read)?);
                }
                Ok(answer)
            },
            move |answer, cx| {
                if let Some(workspace) = answer {
                    data.update(cx, |data, cx| data.took_workspace(workspace, cx));
                }
            },
            |this: &mut Self, refused, window, cx| match refused {
                None => {
                    if let Some(dialog) = this.dialog {
                        window.close_dialog_by_id(dialog, cx);
                    }
                }
                Some(why) => (this.sent, this.refusal) = (false, Some(why.into())),
            },
        );
    }

    /// The program, and the numbers.
    fn how(&self, mine: &MyAgent, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity();
        let as_set = match mine.pick.is_none() && !mine.label.is_empty() {
            true => format!("{}, as in Settings", mine.label),
            false => "As in Settings".into(),
        };
        let picker = Picker {
            id: "team-agent-model".into(),
            providers: &self.providers,
            works: &["work"],
            chosen: self.pick.as_ref(),
            auto: Some(Auto {
                label: as_set,
                why: vec!["The program that Settings > AI providers names for this work".into()],
            }),
            anchor: Anchor::BottomLeft,
        }
        .build(p, move |pick, _, cx| {
            view.update(cx, |this, cx| {
                this.pick = pick;
                cx.notify();
            });
        });
        let row = |name: &'static str| {
            h_flex()
                .w_full()
                .min_h(px(32.))
                .gap(theme::SM)
                .child(div().w(px(88.)).flex_none().child(label(name, p)))
        };
        let word = |text: &'static str| {
            div()
                .flex_none()
                .text_size(theme::CAPTION)
                .text_color(p.dim)
                .child(text)
        };
        let number = |input: &Entity<InputState>| div().w(px(64.)).child(Input::new(input).small());
        v_flex()
            .w_full()
            .gap(theme::XS)
            .child(row("Runs with").child(picker))
            .child(
                row("At most")
                    .child(number(&self.hour))
                    .child(word("an hour"))
                    .child(number(&self.day))
                    .child(word("a day")),
            )
            .into_any_element()
    }
}

impl Render for AgentForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let Some(shown) = self.data.read(cx).workspace(&self.workspace).cloned() else {
            let foot = overlay::foot()
                .child(button("team-agent-close", "Close").on_click(|_, window, cx| window.close_dialog(cx)));
            return overlay::inside(quiet("You are no longer in this workspace.", &p), foot, window);
        };
        let mine = shown.my_agent();
        let there = core_words::only_there(&shown);
        let text = |at: usize| SharedString::from(level_text(at, there.as_deref()));
        let rows: [_; LEVELS.len()] = std::array::from_fn(|at| (LEVELS[at].1, text(at)));
        let choice = one_of("team-agent-level", &rows, self.level, self.sent, &p).on_click(cx.listener(
            |this, at: &usize, _, cx| {
                this.level = Some((*at).min(LEVELS.len() - 1));
                cx.notify();
            },
        ));
        // Under the last choice, as far in as its words.
        let draft = opens_pulls(self.level).then(|| {
            let tick = Checkbox::new("team-agent-draft")
                .label("As a draft")
                .checked(self.draft)
                .disabled(self.sent)
                .on_click(cx.listener(|this, on: &bool, _, cx| {
                    this.draft = *on;
                    cx.notify();
                }));
            div().w_full().pl(px(36.)).child(tick)
        });
        let stuck = (mine.state == agent::NOT_READY).then(|| mine.why.clone()).flatten();
        let help = stuck.as_ref().and_then(|_| core_words::who_can_help(&shown));
        let stuck = stuck.map(|why| {
            let why = core_words::why_not(&why, &shown);
            let lines = std::iter::once(why).chain(help);
            lines.collect::<Vec<_>>().join(" ")
        });
        let works = core_words::works_on(&shown).map(|works| plain(works, &p));
        // Close together: a dialog has a greatest height, and with "As a draft" the last box to
        // tick would else be under the edge, where nobody looks for it.
        let body = v_flex()
            .w_full()
            .gap(theme::SM)
            .children(stuck.map(|why| widgets::text_banner(Tone::Warn, why, &p)))
            .children(works)
            .child(plain(QUESTION, &p))
            .child(v_flex().w_full().gap(theme::XS).child(choice).children(draft))
            .child(quiet(whose_account(&shown), &p))
            // Off: nothing runs, and how it runs is not asked.
            .when(self.level.is_some_and(|at| at > 0), |s| {
                s.child(self.how(&mine, &p, cx))
                    .child(quiet(closed(there.as_deref()), &p))
            })
            .child(
                Checkbox::new("team-agent-reads")
                    .label("My other agents read this chat")
                    .checked(self.reads)
                    .disabled(self.sent)
                    .on_click(cx.listener(|this, on: &bool, _, cx| {
                        this.reads = *on;
                        cx.notify();
                    })),
            )
            .children(self.refusal.clone().map(|why| refused(why, &p)));
        let stop = (mine.state == agent::WORKING).then(|| {
            let (data, id) = (self.data.clone(), shown.id.clone());
            button("team-agent-stop", "Stop the run")
                .loading(self.data.read(cx).is_busy(super::data::STOP))
                .on_click(move |event, _, cx| {
                    if is_own_click(event) {
                        data.update(cx, |data, cx| data.stop_agent(&id, cx));
                    }
                })
        });
        let foot = overlay::foot()
            .children(stop)
            .child(overlay::gap())
            .child(overlay::cancel("team-agent-cancel", self.sent).on_click(|_, window, cx| window.close_dialog(cx)))
            .child(
                button("team-agent-save", "Save")
                    .primary()
                    .loading(self.sent)
                    .disabled(self.sent || self.level.is_none())
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            );
        overlay::inside(body, foot, window)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::team::Member;
    use crate::api::workspace::MemberAgent;

    fn mine(chosen: bool, level: &str) -> MyAgent {
        MyAgent {
            chosen,
            level: level.into(),
            per_hour: 10,
            per_day: 40,
            draft: true,
            ..Default::default()
        }
    }

    #[test]
    fn a_run_reads_nothing_of_this_computer_while_the_code_is_at_a_member() {
        assert_eq!(closed(None), CLOSED);
        let there = closed(Some("Bat"));
        assert!(there.starts_with("The program runs here and the code stays on Bat's computer."));
        assert!(there.contains("It cannot read your files here"));
    }

    #[test]
    fn nothing_is_chosen_before_the_person_chose() {
        // The engine says "off" also while nobody chose: that is no choice.
        assert_eq!(at(&mine(false, "off")), None);
        assert_eq!(at(&mine(false, "changes")), None);
        assert_eq!(at(&mine(true, "off")), Some(0));
        assert_eq!(at(&mine(true, "pulls")), Some(3));
        assert_eq!(at(&mine(true, "more")), None);
    }

    #[test]
    fn only_what_is_other_than_before_is_sent() {
        let before = mine(true, "answers");
        assert_eq!(patch(&before, Some(1), &None, (10, 40), true), AgentPatch::default());
        let more = patch(&before, Some(2), &None, (10, 40), true);
        assert_eq!(more, AgentPatch::level("changes"));
        // "Off" by the person's own choice is told, also when it was off before.
        assert_eq!(
            patch(&mine(false, "off"), Some(0), &None, (10, 40), true),
            AgentPatch::level("off")
        );
        let codex = Some(Use {
            provider: "codex".into(),
            ..Default::default()
        });
        let other = patch(&before, Some(1), &codex, (3, 40), true);
        assert_eq!(
            (other.pick, other.per_hour, other.per_day),
            (Some(codex.clone()), Some(3), None)
        );
        // Back to what Settings say.
        let picked = MyAgent { pick: codex, ..before };
        assert_eq!(patch(&picked, Some(1), &None, (10, 40), true).pick, Some(None));
    }

    #[test]
    fn whether_as_a_draft_is_told_only_where_it_is_asked() {
        let before = mine(true, "pulls");
        let draft = |of: &MyAgent, level: usize, draft: bool| patch(of, Some(level), &None, (10, 40), draft).draft;
        assert_eq!(draft(&before, 3, true), None);
        assert_eq!(draft(&before, 3, false), Some(false));
        let ready = MyAgent { draft: false, ..before };
        assert_eq!(draft(&ready, 3, true), Some(true));
        // The tick goes with the choice it stands under, and what it said is not sent.
        for level in 0..3 {
            assert!(!opens_pulls(Some(level)));
            assert_eq!(draft(&mine(true, "pulls"), level, false), None);
        }
        assert!(opens_pulls(Some(3)) && !opens_pulls(None));
        // The words of the choice hold with and without the tick.
        assert!(LEVELS[3].2.contains("opens a pull request") && !LEVELS[3].2.contains("draft"));
    }

    #[test]
    fn the_numbers_are_checked_before_anything_is_sent() {
        assert_eq!(runs(" 10", "40"), Ok((10, 40)));
        assert_eq!(
            runs("0", "40").unwrap_err(),
            "The runs of an hour are a number from 1 to 100."
        );
        assert_eq!(
            runs("5", "many").unwrap_err(),
            "The runs of a day are a number from 1 to 1,000."
        );
    }

    #[test]
    fn the_form_says_whose_account_pays_and_who_can_start_a_run() {
        let mut shop = Workspace {
            agent: Some(mine(false, "off")),
            members: vec![Member {
                me: true,
                agent: Some(MemberAgent {
                    handle: "bat-agent".into(),
                    ..Default::default()
                }),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(
            whose_account(&shop),
            "Each run uses your account and your plan: at most 10 an hour and 40 a day. Teammates can start one by \
             writing @bat-agent."
        );
        shop.members.clear();
        assert!(whose_account(&shop).ends_with("by writing its name."));
    }
}
