//! Settings > Skills: the skills on this computer and what Argus does with each. Two switches say
//! who names them to the model: Argus, a few behind a message they fit, and Codex, all of them in
//! a list. Everything else is a list with a search.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Subscription, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::switch::Switch;
use gpui_component::{Disableable as _, Sizable as _, h_flex, v_flex};
use serde_json::{Value, json};

use crate::api::skills::{Skill, Skills};
use crate::cli::{self, CodexStatus};
use crate::state::{AppState, SettingsPage};
use crate::theme::{self, Palette};
use crate::ui::icons;
use crate::ui::overlay::Notice;
use crate::ui::projects::data::{get_slow, post};
use crate::ui::settings::{explained_row, group};
use crate::ui::widgets::{self, Tone};

/// Rows drawn at once: with more, the search finds them.
const SHOWN: usize = 60;
/// What can be done with a skill, as the engine names it and as the page does.
pub const STATES: [(&str, &str); 3] = [("auto", "When it fits"), ("always", "Always"), ("off", "Never")];

pub const NAMES: &str = "Argus puts up to three skills that fit behind your message, with what each is for and where its \
                         file is. It works for GPT, for the models of this computer and for the work on issues.";
pub const CODEX_LIST: &str = "Codex lists all its skills in every conversation, in 2% of the model's window. With many \
                              skills it leaves out what they are for, and says so. Off, the list and that note are gone; \
                              $name still works for every skill. It counts in new conversations.";
pub const CLAUDE: &str = "The skills in ~/.claude/skills are written for Claude Code. Some need its tools.";

/// `argus codex skills on|off` arguments.
pub fn list_args(on: bool) -> Vec<String> {
    let switch = if on { "on" } else { "off" };
    ["codex", "skills", switch].map(str::to_string).to_vec()
}

/// What stands under the list: how many there are, and how many of them it shows.
pub fn count_line(shown: usize, found: usize, all: usize) -> String {
    match (shown < found, found < all) {
        (true, _) => format!("{shown} of {}", widgets::counted(found as i64, "skill")),
        (false, true) => format!("{found} of {}", widgets::counted(all as i64, "skill")),
        (false, false) => widgets::counted(all as i64, "skill"),
    }
}

pub struct SkillsPage {
    state: Entity<AppState>,
    all: Option<Skills>,
    error: Option<String>,
    /// A change, or the first answer, is on its way.
    busy: bool,
    shown: bool,
    search: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl SkillsPage {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search skills"));
        let subscriptions = vec![
            cx.observe(&state, |this, _, cx| this.follow(cx)),
            cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ];
        let mut page = Self {
            state,
            all: None,
            error: None,
            busy: false,
            shown: false,
            search,
            _subscriptions: subscriptions,
        };
        page.follow(cx);
        page
    }

    /// Reads the skills when the page opens, and when the engine is there again.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let shown = state.is_up() && state.settings_shown() == Some(SettingsPage::Skills);
        if shown && !self.shown {
            self.load(None, cx);
        }
        self.shown = shown;
    }

    /// Asks the engine; `change`: what to change first.
    fn load(&mut self, change: Option<Value>, cx: &mut Context<Self>) {
        self.busy = true;
        cx.notify();
        let client = self.state.read(cx).client();
        let task = cx.background_spawn(async move {
            match change {
                Some(change) => post::<Skills>(&client, "skills", &change),
                None => get_slow::<Skills>(&client, "skills"),
            }
        });
        cx.spawn(async move |this, cx| {
            let answer = task.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                match answer {
                    Ok(all) => (this.all, this.error) = (Some(all), None),
                    Err(error) => this.error = Some(error.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Codex's own list, on or off: `argus` changes Codex's config.toml.
    fn list_in_codex(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        cx.notify();
        let task = cli::spawn::<CodexStatus>(cx, self.state.read(cx).cli_path(), list_args(on));
        cx.spawn_in(window, async move |this, cx| {
            let note = match task.await {
                Ok(_) if on => Notice::ok("Codex lists its skills itself again, in new conversations."),
                Ok(_) => Notice::ok("Codex's own list is off in new conversations. Argus names the skills that fit."),
                Err(error) => Notice::failed(error.to_string()),
            };
            this.update(cx, |this, cx| this.load(None, cx)).ok();
            cx.update(|window, cx| note.show(window, cx)).ok();
        })
        .detach();
    }

    fn switch(
        &self,
        id: &'static str,
        on: bool,
        click: impl Fn(&mut Self, bool, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        Switch::new(id)
            .checked(on)
            .disabled(self.busy)
            .on_click(cx.listener(move |this, on: &bool, window, cx| click(this, *on, window, cx)))
            .into_any_element()
    }

    fn row(&self, ix: usize, skill: &Skill, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        let now = STATES
            .iter()
            .find(|(state, _)| *state == skill.state)
            .unwrap_or(&STATES[0]);
        let (name, current) = (skill.name.clone(), now.0);
        let choose = Button::new(SharedString::from(format!("skill-state-{ix}")))
            .label(now.1)
            .dropdown_caret(true)
            .ghost()
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .disabled(self.busy)
            .dropdown_menu(move |menu, _, _| {
                STATES.into_iter().fold(menu, |menu, (state, label)| {
                    let (view, name) = (view.clone(), name.clone());
                    menu.item(
                        PopupMenuItem::new(label)
                            .checked(state == current)
                            .on_click(move |_, _, cx| {
                                let change = json!({ "skills": { name.as_str(): state } });
                                view.update(cx, |this, cx| this.load(Some(change), cx)).ok();
                            }),
                    )
                })
            });
        let source = match skill.only_by_name {
            true => format!("{}, only by its name", skill.source_label()),
            false => skill.source_label().to_string(),
        };
        h_flex()
            .w_full()
            .gap(theme::LG)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .when(skill.state == "off", |row| row.text_color(p.dim))
                    .child(
                        h_flex()
                            .gap(theme::SM)
                            .child(div().truncate().child(skill.name.clone()))
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(theme::CAPTION)
                                    .text_color(p.dim)
                                    .child(source),
                            ),
                    )
                    .child(
                        div()
                            .text_size(theme::CAPTION)
                            .text_color(p.dim)
                            .truncate()
                            .child(skill.about.clone()),
                    ),
            )
            .child(div().flex_none().child(choose))
            .into_any_element()
    }
}

impl Render for SkillsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let error = self
            .error
            .clone()
            .map(|error| widgets::text_banner(Tone::Bad, error, &p));
        let page = v_flex().w_full().gap(theme::LG).children(error);
        let Some(all) = self.all.clone() else {
            let waits = match self.state.read(cx).is_up() {
                true => "Loading…",
                false => "Argus is not running.",
            };
            let waits = self.error.is_none().then(|| div().text_color(p.dim).child(waits));
            return page.children(waits);
        };
        let switches = vec![
            explained_row(
                "Name the skills that fit a message",
                NAMES,
                None,
                self.switch(
                    "skills-on",
                    all.on,
                    |this, on, _, cx| this.load(Some(json!({ "on": on })), cx),
                    cx,
                ),
                &p,
            ),
            explained_row(
                "Codex's own list of skills",
                CODEX_LIST,
                None,
                self.switch("skills-codex-list", all.codex_list, Self::list_in_codex, cx),
                &p,
            ),
            explained_row(
                "Skills of Claude Code",
                CLAUDE,
                None,
                self.switch(
                    "skills-claude",
                    all.claude,
                    |this, on, _, cx| this.load(Some(json!({ "claude": on })), cx),
                    cx,
                ),
                &p,
            ),
        ];
        let words = self.search.read(cx).value().to_string();
        let mut found: Vec<&Skill> = all.skills.iter().filter(|skill| skill.is_about(&words)).collect();
        // What the person decided stands first.
        found.sort_by_key(|skill| skill.state == "auto");
        let shown = found.len().min(SHOWN);
        let count = count_line(shown, found.len(), all.skills.len());
        let rows: Vec<AnyElement> = found[..shown]
            .iter()
            .enumerate()
            .map(|(ix, skill)| self.row(ix, skill, &p, cx))
            .collect();
        let search = Input::new(&self.search)
            .small()
            .cleanable(true)
            .prefix(icons::search().size(px(14.)).text_color(p.dim));
        page.child(group(None, switches, &p))
            .child(
                h_flex()
                    .w_full()
                    .gap(theme::LG)
                    .child(div().w(px(280.)).child(search))
                    .child(div().text_size(theme::CAPTION).text_color(p.dim).child(count)),
            )
            .when(!rows.is_empty(), |page| page.child(group(None, rows, &p)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_count_says_what_is_left_out() {
        assert_eq!(count_line(12, 12, 12), "12 skills");
        assert_eq!(count_line(3, 3, 456), "3 of 456 skills");
        assert_eq!(count_line(60, 456, 456), "60 of 456 skills");
    }

    #[test]
    fn a_search_reads_name_and_purpose() {
        let skill = Skill {
            name: "database-migration".into(),
            about: "Plan schema changes for Postgres".into(),
            ..Skill::default()
        };
        assert!(skill.is_about("") && skill.is_about("postgres Migration"));
        assert!(!skill.is_about("postgres redis"));
    }

    #[test]
    fn the_switch_of_codex_runs_argus() {
        assert_eq!(list_args(false).join(" "), "codex skills off");
    }
}
