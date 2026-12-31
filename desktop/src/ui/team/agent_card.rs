//! The own agent on the page of the people: what it may do, how it stands, what waits for it,
//! and its last runs.
//!
//! ```text
//!  My agent
//!  ┌────────────────────────────────────────────────────────────────────┐
//!  │ • Works in #fix-login (web) for Saraa, since 14:02. [Stop] [Change…] │
//!  │   Codex · changes code                                             │
//!  │   3 of 10 runs this hour, 12 of 40 today                           │
//!  ├────────────────────────────────────────────────────────────────────┤
//!  │ Tomo: can you look at the staging data?      [Answer now] [Leave out] │
//!  │ It came more than 4 hours ago.                                     │
//!  ├────────────────────────────────────────────────────────────────────┤
//!  │ 14:03  answered Saraa · 14 s                                       │
//!  │ 13:50  changed 3 files in #fix-login · 4 min                       │
//!  └────────────────────────────────────────────────────────────────────┘
//! ```
//!
//! The runs are asked for when the page opens and whenever the agent began or ended one: its
//! state and its counts come with the workspace.

use gpui::{
    AnyElement, Context, Entity, IntoElement, ParentElement as _, Render, SharedString, Styled as _, Window, div,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, h_flex, v_flex};

use super::agent_words::{self, person};
use super::branches_page::quiet;
use super::data::{STOP, TeamData};
use super::dialogs::Ask;
use super::{calls, core_words, page};
use crate::api::team::{Workspace, unix_of};
use crate::api::workspace::{MyAgent, Turn, Waiting, agent, waits};
use crate::theme::{self, Palette};
use crate::ui::overlay::ButtonHeights as _;
use crate::ui::widgets::{self, DotState, unix_now};

/// How many of the last runs are listed.
const RUNS: usize = 3;
/// How many posts that wait are listed; the others are counted.
const POSTS: usize = 4;

/// What the runs were asked for: another one when a run began or ended.
type Asked = (String, String, i64, i64);

pub struct AgentCard {
    data: Entity<TeamData>,
    /// The workspace the runs are of, and what the agent was like when they were asked for.
    asked: Option<Asked>,
    /// The last runs; none: they are not known yet.
    turns: Option<Vec<Turn>>,
}

/// The dot of the own agent.
pub fn dot(mine: &MyAgent) -> DotState {
    match mine.state.as_str() {
        _ if !mine.is_on() => DotState::Idle,
        agent::WORKING => DotState::Working,
        agent::NOT_READY => DotState::NeedsYou,
        agent::READY => DotState::Up,
        _ => DotState::Idle,
    }
}

/// Which program it is and what it may do: "Codex · changes code".
pub fn what_it_is(mine: &MyAgent) -> String {
    let program = match mine.label.trim() {
        "" => agent_words::program(&mine.program),
        label => label,
    };
    let may = agent_words::may(&mine.level);
    match program.trim() {
        "" => may.to_string(),
        program => format!("{program} · {may}"),
    }
}

/// Whether a post can be answered after all: it is too old to start a run by itself, and the
/// person decides. For every other reason something else has to happen first.
pub fn can_answer(waiting: &Waiting) -> bool {
    waiting.code == waits::OLD
}

/// The agent has not run for this workspace: no run is listed, not even one that goes on, and
/// none is told of.
fn never_ran(turns: &[Turn], mine: &MyAgent) -> bool {
    turns.is_empty() && mine.turn.is_none() && mine.state != agent::WORKING
}

/// "Saraa's agent: the api answers 401 …" in one line.
pub fn waiting_words(waiting: &Waiting) -> String {
    let who = match waiting.agent {
        true => format!("{}'s agent", person(&waiting.name)),
        false => person(&waiting.name).to_string(),
    };
    let text = waiting.text.split_whitespace().collect::<Vec<_>>().join(" ");
    format!("{who}: {text}")
}

impl AgentCard {
    pub fn new(data: Entity<TeamData>, cx: &mut Context<Self>) -> Self {
        cx.observe(&data, |this, _, cx| {
            this.follow(cx);
            cx.notify();
        })
        .detach();
        let mut card = Self {
            data,
            asked: None,
            turns: None,
        };
        card.follow(cx);
        card
    }

    /// Asks for the runs again when there can be another one.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let Some(workspace) = self.data.read(cx).shown_workspace(cx) else {
            return;
        };
        let mine = workspace.my_agent();
        let now = (workspace.id.clone(), mine.state.clone(), mine.hour, mine.today);
        if !mine.chosen || self.asked.as_ref() == Some(&now) {
            return;
        }
        if self.asked.as_ref().is_none_or(|(id, ..)| *id != workspace.id) {
            self.turns = None;
        }
        self.asked = Some(now);
        let id = workspace.id.clone();
        let state = self.data.read(cx).app_state().clone();
        let task = state.read(cx).call(cx, move |client| calls::turns(client, &id));
        cx.spawn(async move |this, cx| {
            let answer = task.await;
            this.update(cx, |this, cx| {
                let same = this.asked.as_ref().is_some_and(|(id, ..)| *id == workspace.id);
                if let (true, Ok(answer)) = (same, answer) {
                    this.turns = Some(answer.turns);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Answers a post that waits after all, or leaves it out.
    fn decide(&mut self, workspace: &str, post: &str, answers: bool, cx: &mut Context<Self>) {
        let (id, post) = (workspace.to_string(), post.to_string());
        self.data.update(cx, |data, cx| {
            data.change(
                format!("post {post}"),
                move |client| match answers {
                    true => calls::answer_now(client, &id, &post),
                    false => calls::drop_post(client, &id, &post),
                },
                None,
                cx,
            );
        });
    }

    /// What it is, how it stands, and its two buttons.
    fn head(&self, workspace: &Workspace, mine: &MyAgent, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let change = Ask::MyAgent {
            workspace: workspace.id.clone(),
        };
        let button =
            |id: &'static str, label: &'static str| Button::new(id).label(label).dense().rounded(theme::RADIUS_BUTTON);
        if !mine.is_on() {
            let left = h_flex()
                .h(theme::BUTTON_SMALL)
                .child(quiet("Your agent does nothing here.", p).text_color(p.ink));
            let on = button("team-my-agent-on", "Turn on…").on_click(page::asks(&self.data, change));
            return page::list_line(left, Some(on.into_any_element())).into_any_element();
        }
        let local = |at: i64| widgets::local_time(at as f64);
        let state = agent_words::my_state(mine, workspace, unix_now(), &local);
        let stop = (mine.state == agent::WORKING).then(|| {
            let (data, id) = (self.data.clone(), workspace.id.clone());
            button("team-my-agent-stop", "Stop")
                .loading(self.data.read(cx).is_busy(STOP))
                .on_click(move |_, _, cx| data.update(cx, |data, cx| data.stop_agent(&id, cx)))
        });
        // Under the words, not under the dot.
        let under = theme::DOT + theme::SM;
        // Whose computer it works on; else, while it cannot run, who can let it in.
        let stuck = mine.state == agent::NOT_READY;
        let help = stuck.then(|| core_words::who_can_help(workspace)).flatten();
        let there = help.or_else(|| core_words::works_on(workspace));
        let left = v_flex()
            .w_full()
            .min_w_0()
            .gap(gpui::px(2.))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .min_h(theme::BUTTON_SMALL)
                    .gap(theme::SM)
                    .child(widgets::state_dot("team-my-agent-dot", dot(mine), p))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(theme::CAPTION)
                            .text_color(if stuck { p.warn } else { p.ink })
                            .child(state),
                    ),
            )
            .children(there.map(|there| div().pl(under).child(quiet(there, p))))
            .child(div().pl(under).child(quiet(what_it_is(mine), p)))
            .child(div().pl(under).child(quiet(agent_words::runs(mine), p)));
        let right = h_flex()
            .gap(theme::SM)
            .children(stop)
            .child(button("team-my-agent-change", "Change…").on_click(page::asks(&self.data, change)));
        page::list_line(left, Some(right.into_any_element())).into_any_element()
    }

    fn waiting_row(&self, workspace: &Workspace, waiting: &Waiting, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.data.read(cx).is_busy(&format!("post {}", waiting.post));
        let button = |what: &str, label: &'static str| {
            Button::new(SharedString::from(format!("team-post-{what}-{}", waiting.post)))
                .label(label)
                .dense()
                .rounded(theme::RADIUS_BUTTON)
                .disabled(busy)
        };
        let decide = |answers: bool| {
            let (id, post) = (workspace.id.clone(), waiting.post.clone());
            cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, _, cx| this.decide(&id, &post, answers, cx))
        };
        let answer = can_answer(waiting).then(|| button("answer", "Answer now").on_click(decide(true)));
        let leave = button("leave", "Leave out").ghost().on_click(decide(false));
        let left = v_flex()
            .w_full()
            .min_w_0()
            .gap(gpui::px(2.))
            .child(
                h_flex()
                    .w_full()
                    .h(theme::BUTTON_SMALL)
                    .child(quiet(waiting_words(waiting), p).text_color(p.ink)),
            )
            .child(
                div()
                    .w_full()
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .child(core_words::why_not(&waiting.why, workspace)),
            );
        let right = h_flex().gap(theme::SM).children(answer).child(leave);
        page::list_line(left, Some(right.into_any_element())).into_any_element()
    }

    /// The last runs, or that there was none.
    fn runs(&self, workspace: &Workspace, mine: &MyAgent, p: &Palette) -> Option<AnyElement> {
        let turns = self.turns.as_ref()?;
        let line = |time: String, words: String| {
            h_flex()
                .w_full()
                .min_w_0()
                .gap(theme::MD)
                .child(
                    div()
                        .flex_none()
                        // "Yesterday" stands in one line.
                        .w(gpui::px(64.))
                        .text_size(theme::LABEL)
                        .text_color(p.dim)
                        .font_features(theme::tabular())
                        .child(time),
                )
                .child(quiet(words, p))
        };
        let lines: Vec<_> = turns
            .iter()
            // The one that goes on is what the card says first.
            .filter(|turn| turn.state != "working")
            .take(RUNS)
            .map(|turn| {
                let at = unix_of(&turn.at).map(|at| widgets::when_short(at, unix_now()));
                line(at.unwrap_or_default(), agent_words::turn_line(turn, workspace))
            })
            .collect();
        if lines.is_empty() && !never_ran(turns, mine) {
            return None;
        }
        let body = match lines.is_empty() {
            true => quiet("It has not run yet.", p).into_any_element(),
            false => v_flex().w_full().gap(theme::XS).children(lines).into_any_element(),
        };
        Some(
            div()
                .w_full()
                .px(theme::LG)
                .py(theme::MD)
                .child(body)
                .into_any_element(),
        )
    }
}

impl Render for AgentCard {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let Some(workspace) = self.data.read(cx).shown_workspace(cx) else {
            return div().into_any_element();
        };
        if !workspace.takes_part() {
            return div().into_any_element();
        }
        let mine = workspace.my_agent();
        let mut rows = vec![self.head(&workspace, &mine, &p, cx)];
        for waiting in mine.waiting.iter().take(POSTS) {
            rows.push(self.waiting_row(&workspace, waiting, &p, cx));
        }
        let more = mine.waiting.len().saturating_sub(POSTS);
        if more > 0 {
            let more = quiet(format!("{more} more posts wait"), &p);
            rows.push(
                div()
                    .w_full()
                    .px(theme::LG)
                    .py(theme::MD)
                    .child(more)
                    .into_any_element(),
            );
        }
        if mine.chosen {
            rows.extend(self.runs(&workspace, &mine, &p));
        }
        page::group(Some("My agent".into()), rows, "", &p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::workspace::level;

    #[test]
    fn the_own_agent_says_what_it_is_and_the_dot_how_it_stands() {
        let mine = |state: &str| MyAgent {
            chosen: true,
            level: level::CHANGES.into(),
            program: "codex".into(),
            state: state.into(),
            ..Default::default()
        };
        assert_eq!(what_it_is(&mine("ready")), "Codex · changes code");
        let named = MyAgent {
            label: "Codex · gpt-5.6".into(),
            level: level::ANSWERS.into(),
            ..mine("ready")
        };
        assert_eq!(what_it_is(&named), "Codex · gpt-5.6 · answers");
        assert_eq!(dot(&mine("ready")), DotState::Up);
        assert_eq!(dot(&mine("working")), DotState::Working);
        assert_eq!(dot(&mine("not_ready")), DotState::NeedsYou);
        assert_eq!(dot(&mine("limit")), DotState::Idle);
        let off = MyAgent {
            level: level::OFF.into(),
            ..mine("ready")
        };
        assert_eq!(dot(&off), DotState::Idle);
    }

    #[test]
    fn an_agent_in_its_first_run_is_not_said_to_have_never_run() {
        let ready = MyAgent {
            state: agent::READY.into(),
            ..Default::default()
        };
        let works = MyAgent {
            state: agent::WORKING.into(),
            ..Default::default()
        };
        assert!(never_ran(&[], &ready));
        // The list came before the run began, or it has that run alone.
        assert!(!never_ran(&[], &works));
        let first = Turn {
            state: "working".into(),
            ..Default::default()
        };
        assert!(!never_ran(&[first], &ready));
    }

    #[test]
    fn only_a_post_that_came_too_late_is_answered_by_a_click() {
        let waiting = |code: &str| Waiting {
            code: code.into(),
            name: "Tomo".into(),
            text: "@bat-agent can you\n  look at the data?".into(),
            ..Default::default()
        };
        assert!(can_answer(&waiting(waits::OLD)));
        for code in [
            waits::LEVEL,
            waits::REPOSITORY,
            waits::HELD,
            "next",
            "order",
            "conflict",
            "closed",
            "later",
        ] {
            assert!(!can_answer(&waiting(code)), "{code}");
        }
        assert_eq!(
            waiting_words(&waiting(waits::OLD)),
            "Tomo: @bat-agent can you look at the data?"
        );
        let agent = Waiting {
            agent: true,
            ..waiting("next")
        };
        assert!(waiting_words(&agent).starts_with("Tomo's agent: "));
    }
}
