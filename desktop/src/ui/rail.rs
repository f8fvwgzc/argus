//! The rail: icons only, at the left edge of the main window, always there (DESIGN.md section 2).
//!
//! ```text
//!  ● ●     the traffic lights are wider than the rail: its top stays empty
//!
//!  ▥ •     Projects (⌘1): a dot while a run goes on in a project, or something waits for the user
//!  ⑂       Repository (⌘2): the repository of the same chosen project
//!  ▦       Dashboard (⌘3)
//!  ⚇ •     Workspaces (⌘4): a dot while something waits for this person there (somebody wants in,
//!          changes do not fit, a new post names them) or an own agent works; the tooltip says it
//!          each has a tooltip that names it and its shortcut; the chosen one stands on the
//!          surface with a light ring
//!
//!  ☾       light or dark: a moon while the app is light, a sun while it is dark; a click
//!          changes the look at once and saves it as Settings > Appearance does
//!  ⌕       the search (⌘K)
//!  ⚙       Settings (⌘,)
//!  •       the engine: green while it answers, amber while it starts, red when it is down
//! ```
//!
//! A click on an icon opens what was open under it last ([`AppState::select_rail`]); the sidebar
//! next to the rail lists that icon's rows (`sidebar.rs`).

use gpui::{
    AnyElement, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, h_flex, v_flex};

use super::board::BoardData;
use super::chats::{self, ChatData};
use super::projects::style;
use super::reviewer::ReviewData;
use super::sidebar::{EngineNote, Lead, rail_icon};
use super::team::{TeamData, words};
use super::{icons, parts, search};
use crate::state::{AppState, Rail, SettingsPage};
use crate::theme::{self, Palette};

/// The rail.
pub struct IconRail {
    state: Entity<AppState>,
    board: Entity<BoardData>,
    reviews: Entity<ReviewData>,
    chats: Entity<ChatData>,
    team: Entity<TeamData>,
    _subscriptions: Vec<Subscription>,
}

impl IconRail {
    pub fn new(
        state: Entity<AppState>,
        board: Entity<BoardData>,
        reviews: Entity<ReviewData>,
        chats: Entity<ChatData>,
        team: Entity<TeamData>,
        cx: &mut Context<Self>,
    ) -> Self {
        // The dots follow what runs and what waits.
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.observe(&board, |_, _, cx| cx.notify()),
            cx.observe(&reviews, |_, _, cx| cx.notify()),
            cx.observe(&chats, |_, _, cx| cx.notify()),
            cx.observe(&team, |_, _, cx| cx.notify()),
        ];
        Self {
            state,
            board,
            reviews,
            chats,
            team,
            _subscriptions: subscriptions,
        }
    }

    /// The places, from the top. Projects carries the dot the six icons of 0.5.5 had between
    /// them: a session, an issue, a review or a chat is at work, or a chat waits for the user.
    /// Workspaces has one while something waits for this person, or an own agent works there: the
    /// numbers are in the status, which is asked for always; the names of those who want in are
    /// known while the workspaces are asked for.
    fn places(&self, p: &Palette, cx: &Context<Self>) -> Vec<AnyElement> {
        let state = self.state.read(cx);
        let current = state.place.section.rail();
        let open_chats = self.chats.read(cx).open();
        let sessions = state
            .projects
            .as_ref()
            .is_some_and(|all| all.projects.iter().any(|p| p.running > 0));
        let team = self.team.read(cx);
        let counted = state.status.as_ref().and_then(|status| status.team.clone());
        let counted = counted.or_else(|| team.link.as_ref().map(|link| link.counted()));
        let waits = words::waits(counted.as_ref(), &state.prefs.team_seen);
        let (joins, working) = counted.as_ref().map_or((0, 0), |team| (team.joins, team.working));
        let there = words::waits_words(waits, team.joins(), joins).or_else(|| words::agents_at_work(working));
        let works = Works {
            sessions,
            board: self.board.read(cx).any_running(),
            reviews: self.reviews.read(cx).any_running(),
            chats: open_chats.iter().any(|chat| chat.is_running()),
            waits: open_chats.iter().any(|chat| chat.is_waiting()),
            asked: waits > 0,
            agents: working > 0,
        };
        Rail::TOP
            .into_iter()
            .map(|rail| {
                let mark = works.mark(rail);
                let dot =
                    mark.map(|mark| style::dot(SharedString::from(format!("rail-dot-{rail:?}")), mark, theme::DOT, p));
                let name = format!("{} ({})", rail.label(), rail.shortcut());
                let more = match rail {
                    Rail::Projects => chats::words::at_work(open_chats).map(|at_work| format!("Chats: {at_work}")),
                    Rail::Workspaces => there.clone(),
                    _ => None,
                };
                let words = match more {
                    Some(more) => format!("{name}\n{more}"),
                    None => name,
                };
                let state = self.state.clone();
                parts::rail_button(
                    SharedString::from(format!("rail-{rail:?}")),
                    rail_icon(rail),
                    rail == current,
                    words,
                    dot,
                    p,
                )
                .on_click(move |_, _, cx| state.update(cx, |s, cx| s.select_rail(rail, cx)))
                .into_any_element()
            })
            .collect()
    }

    /// The engine's state as a dot; its tooltip says what the line at the sidebar's foot says.
    /// A click opens the page of Settings that belongs to it.
    fn engine(&self, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let note = EngineNote::of(self.state.read(cx));
        let (color, words, page) = match note {
            None => (p.success, SharedString::from("Argus is running"), SettingsPage::Proxy),
            Some(note) => (
                match note.lead {
                    Lead::Busy => p.warn,
                    Lead::Bad => p.bad,
                    Lead::Update => p.success,
                },
                note.text,
                note.page.unwrap_or(SettingsPage::Proxy),
            ),
        };
        let state = self.state.clone();
        h_flex()
            .id("rail-engine")
            .flex_none()
            .w(px(parts::RAIL_BUTTON))
            // The dot is small; what is clicked is as high as the smallest button.
            .h(theme::BUTTON_SMALL)
            .justify_center()
            .cursor_pointer()
            .tooltip(move |window, cx| Tooltip::new(words.clone()).build(window, cx))
            .on_click(move |_, _, cx| {
                // The window is open: it was clicked in.
                state.update(cx, |s, cx| s.go(|at| at.show_settings(Some(page)), cx))
            })
            .child(parts::dot(color))
            .into_any_element()
    }
}

/// The icon and the tooltip of the button that changes the look, while the app shows dark or
/// light: they name what a click gives.
fn look_button(dark: bool) -> (Icon, &'static str) {
    match dark {
        true => (icons::sun(), "Switch to light"),
        false => (icons::moon(), "Switch to dark"),
    }
}

/// What goes on under the icons that can have a dot.
#[derive(Debug, Clone, Copy, Default)]
struct Works {
    sessions: bool,
    board: bool,
    reviews: bool,
    chats: bool,
    /// A chat waits for the user.
    waits: bool,
    /// Something waits for the user in a workspace.
    asked: bool,
    /// An agent of this computer works for a workspace.
    agents: bool,
}

impl Works {
    /// The dot of an icon. Waiting comes before working: it is the user's turn.
    fn mark(self, rail: Rail) -> Option<style::Live> {
        let (waits, works) = match rail {
            Rail::Projects => (self.waits, self.sessions || self.board || self.reviews || self.chats),
            Rail::Workspaces => (self.asked, self.agents),
            Rail::Repository | Rail::Dashboard | Rail::Settings => (false, false),
        };
        match (waits, works) {
            (true, _) => Some(style::Live::NeedsYou),
            (false, true) => Some(style::Live::Working),
            (false, false) => None,
        }
    }
}

impl Render for IconRail {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let places = self.places(&p, cx);
        let engine = self.engine(&p, cx);
        let on_settings = self.state.read(cx).place.section.rail() == Rail::Settings;
        // What a click gives is what the button shows: a moon for dark, a sun for light. Its
        // tooltip reads the look when it opens: after a click the mouse is still on the button.
        let (look_icon, _) = look_button(theme::is_dark(cx));
        let says =
            |window: &mut Window, cx: &mut gpui::App| Tooltip::new(look_button(theme::is_dark(cx)).1).build(window, cx);
        let state = self.state.clone();
        let look =
            parts::rail_button_saying("rail-look", look_icon, false, says, None, &p).on_click(move |_, _, cx| {
                // The opposite of what shows now, saved as the choice of Settings > Appearance.
                let next = theme::appearance(cx).switched(theme::system_is_dark(cx));
                state.update(cx, |s, cx| s.set_appearance(next, cx));
            });
        let search = parts::rail_button("rail-search", icons::search(), false, "Search (⌘K)", None, &p)
            .on_click(|_, _, cx| search::open(cx));
        let state = self.state.clone();
        let settings = parts::rail_button(
            "rail-Settings",
            rail_icon(Rail::Settings),
            on_settings,
            format!("{} ({})", Rail::Settings.label(), Rail::Settings.shortcut()),
            None,
            &p,
        )
        .on_click(move |_, _, cx| state.update(cx, |s, cx| s.select_rail(Rail::Settings, cx)));
        v_flex()
            .flex_none()
            .w(theme::RAIL_WIDTH)
            .h_full()
            .bg(p.rail)
            .border_r_1()
            .border_color(p.sidebar_line)
            // The traffic lights; the shell draws the window's buttons after them.
            .child(parts::title_strip())
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .pl(parts::rail_inset())
                    .pb(theme::MD)
                    .gap(theme::XS)
                    .children(places)
                    .child(div().flex_1())
                    .child(look)
                    .child(search)
                    .child(settings)
                    .child(engine),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_look_button_names_what_a_click_gives() {
        use crate::theme::Appearance;
        assert_eq!(look_button(false).1, "Switch to dark");
        assert_eq!(look_button(true).1, "Switch to light");
        // A click sets the opposite of what shows, whatever macOS shows.
        for system_dark in [false, true] {
            assert_eq!(Appearance::Light.switched(system_dark), Appearance::Dark);
            assert_eq!(Appearance::Dark.switched(system_dark), Appearance::Light);
        }
        // A choice that follows macOS becomes the opposite of what macOS shows now.
        assert_eq!(Appearance::System.switched(true), Appearance::Light);
        assert_eq!(Appearance::System.switched(false), Appearance::Dark);
        // What it sets shows at once, and a second click brings the first look back.
        for (choice, system_dark) in [
            (Appearance::System, true),
            (Appearance::System, false),
            (Appearance::Light, true),
            (Appearance::Dark, false),
        ] {
            let before = choice.is_dark(system_dark);
            let once = choice.switched(system_dark);
            assert_eq!(once.is_dark(system_dark), !before, "{choice:?}");
            assert_eq!(once.switched(system_dark).is_dark(system_dark), before, "{choice:?}");
            assert_ne!(once, Appearance::System, "the click fixes the look");
        }
    }

    #[test]
    fn projects_and_workspaces_have_a_dot_and_waiting_comes_first() {
        let none = Works::default();
        for rail in Rail::ALL {
            assert_eq!(none.mark(rail), None);
        }
        let each = [
            Works { sessions: true, ..none },
            Works { board: true, ..none },
            Works { reviews: true, ..none },
            Works { chats: true, ..none },
        ];
        for works in each {
            assert_eq!(works.mark(Rail::Projects), Some(style::Live::Working), "{works:?}");
            assert_eq!(works.mark(Rail::Repository), None);
            assert_eq!(works.mark(Rail::Dashboard), None);
            assert_eq!(works.mark(Rail::Workspaces), None);
            assert_eq!(works.mark(Rail::Settings), None);
        }
        let waits = Works {
            waits: true,
            board: true,
            ..none
        };
        assert_eq!(waits.mark(Rail::Projects), Some(style::Live::NeedsYou));
        // What waits in a workspace, and an agent that works there, are under its icon alone.
        let agents = Works { agents: true, ..none };
        let asked = Works { asked: true, ..agents };
        for rail in Rail::ALL {
            let dot = |live: style::Live| (rail == Rail::Workspaces).then_some(live);
            assert_eq!(agents.mark(rail), dot(style::Live::Working), "{rail:?}");
            assert_eq!(asked.mark(rail), dot(style::Live::NeedsYou), "{rail:?}");
        }
    }
}
