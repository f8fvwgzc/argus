//! Workspaces: the frame the four pages of a workspace stand in.
//!
//! What it shows follows what the engine said ([`shape`]):
//!
//! | State | The page |
//! |---|---|
//! | the engine is older than the workspaces | the sentence every such page has, and the way to the updates |
//! | no answer yet | grey shapes; an error with "Try again" when the answer did not come |
//! | this computer has no workspace, or a project without one led here | what a workspace is, and the ways to one (`start_page.rs`) |
//! | a workspace | the page of the part that is chosen: `chat_page.rs`, `branches_page.rs`, `repositories_page.rs`, `people_page.rs` |
//!
//! The frame draws what the four have in common: the strip with the place in words, the button
//! of the own agent and "Invite", and under it the lines that say what became of the workspace,
//! that the link does not carry anything or that this computer is in another network, who asks to
//! join, and what waits for this person (`lines.rs`). Over the chat a quiet one says that nobody
//! else is there, and what helps. A page is a view of its own, made when it shows
//! before anything else needs it, and kept: it draws everything under the lines, reads the
//! workspace that is shown from [`TeamData::shown_workspace`], and shares only the small parts
//! at the end of this file with the others.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_component::skeleton::Skeleton;
use gpui_component::{Disableable as _, Sizable as _, h_flex, v_flex};

use super::branches_page::BranchesPage;
use super::chat_page::ChatPage;
use super::data::TeamData;
use super::dialogs::{self, Ask};
use super::lines::lines as agent_lines;
use super::people_page::PeoplePage;
use super::repositories_page::RepositoriesPage;
use super::{agent_words, link_page, link_words, start_page, words};
use crate::api::OLDER_ENGINE;
use crate::api::team::{JoinRequest, TeamLink, Workspace, WorkspaceRow};
use crate::state::{AppState, SettingsPage, WorkspacePart};
use crate::theme::{self, Palette};
use crate::ui::overlay::{self, ButtonHeights as _};
use crate::ui::projects::head;
use crate::ui::transcript::skeleton;
use crate::ui::widgets::{self, Tone};
use crate::ui::{icons, parts};

/// Which of its states the page is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// The engine does not know the team link.
    Older,
    /// The link was not answered: the error is shown.
    Failed,
    /// Nothing is known yet.
    Loading,
    /// What a workspace is, and the ways to one.
    Start,
    /// A workspace whose members are not here yet.
    Opening,
    /// A workspace.
    Workspace,
}

/// The state of the page, from what is known. `start`: the place is the page without a
/// workspace; `workspace`: the one that is shown is held.
pub fn shape(older: bool, link: Option<&TeamLink>, failed: bool, start: bool, workspace: bool) -> Shape {
    match link {
        _ if older => Shape::Older,
        None if failed => Shape::Failed,
        None => Shape::Loading,
        Some(link) if start || link.workspaces.is_empty() => Shape::Start,
        Some(_) if workspace => Shape::Workspace,
        Some(_) => Shape::Opening,
    }
}

/// What stands over a page while the link does not carry anything.
pub fn link_trouble(link: &TeamLink) -> Option<String> {
    if !link.on {
        return Some("The team link is off. Your teammates do not see this computer, and no post arrives.".into());
    }
    if link.listening {
        return None;
    }
    Some(match link.error.as_deref().map(str::trim).filter(|e| !e.is_empty()) {
        Some(error) => format!("The team link does not listen. {error}"),
        None => "The team link does not listen yet.".into(),
    })
}

/// How many lines stand under the strip; the others are counted.
const LINES: usize = 3;

/// How many lines are only counted, in words.
pub fn more_lines(lines: usize) -> Option<String> {
    (lines > LINES).then(|| format!("{} more", lines - LINES))
}

/// The view of the Workspaces icon.
pub struct TeamView {
    state: Entity<AppState>,
    data: Entity<TeamData>,
    chat: Option<Entity<ChatPage>>,
    branches: Option<Entity<BranchesPage>>,
    repositories: Option<Entity<RepositoriesPage>>,
    people: Option<Entity<PeoplePage>>,
    _subscriptions: Vec<Subscription>,
}

impl TeamView {
    pub fn new(state: Entity<AppState>, data: Entity<TeamData>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.observe(&data, |_, _, cx| cx.notify()),
        ];
        Self {
            state,
            data,
            chat: None,
            branches: None,
            repositories: None,
            people: None,
            _subscriptions: subscriptions,
        }
    }

    /// The page of a part. Made when it is shown, and kept: a text in the message box and the
    /// place in the channel are there when one comes back.
    fn part(&mut self, part: WorkspacePart, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (state, data) = (self.state.clone(), self.data.clone());
        match part {
            WorkspacePart::Chat => self
                .chat
                .get_or_insert_with(|| cx.new(|cx| ChatPage::new(state, data, window, cx)))
                .clone()
                .into_any_element(),
            WorkspacePart::Branches => self
                .branches
                .get_or_insert_with(|| cx.new(|cx| BranchesPage::new(state, data, window, cx)))
                .clone()
                .into_any_element(),
            WorkspacePart::Repositories => self
                .repositories
                .get_or_insert_with(|| cx.new(|cx| RepositoriesPage::new(state, data, window, cx)))
                .clone()
                .into_any_element(),
            WorkspacePart::People => self
                .people
                .get_or_insert_with(|| cx.new(|cx| PeoplePage::new(state, data, window, cx)))
                .clone()
                .into_any_element(),
        }
    }

    fn ask(&self, ask: Ask) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
        asks(&self.data, ask)
    }

    // ---------------------------------------------------------------- the strip

    fn strip(
        &self,
        shown: Option<(&WorkspaceRow, WorkspacePart)>,
        workspace: Option<&Workspace>,
        p: &Palette,
        cx: &App,
    ) -> gpui::Div {
        // In the tab of a project the head over it says whose workspace this is, and the parts
        // that the sidebar lists elsewhere are in the strip itself.
        let in_project = self.state.read(cx).place.is_team();
        let Some((row, part)) = shown else {
            return match in_project {
                true => gpui::div(),
                false => parts::page_strip("Team", parts::PAGE_INSET, p),
            };
        };
        // The head of People has the button itself.
        let invite = invite_button("team-invite", &self.data, row, false).filter(|_| part != WorkspacePart::People);
        // The menu of the workspace is over the rows of the sidebar: here only while those are
        // hidden.
        let hidden = in_project || self.state.read(cx).prefs.sidebar_hidden;
        let menu = hidden.then(|| workspace_menu("team-menu", &self.data, row, p, cx));
        let strip = match in_project {
            true => parts::tab_strip(p)
                .child(head::workspace_parts(&self.state, part))
                .child(div().flex_1()),
            false => parts::page_strip(format!("{} / {}", row.name, part.label()), parts::PAGE_INSET, p),
        };
        strip.child(
            h_flex()
                .flex_none()
                .gap(theme::SM)
                .children(workspace.and_then(|workspace| self.agent_button(workspace, p)))
                .children(invite)
                .children(menu),
        )
    }

    /// What the own agent does in this workspace, and the way to change it. A viewer has none.
    fn agent_button(&self, workspace: &Workspace, p: &Palette) -> Option<AnyElement> {
        if !workspace.takes_part() {
            return None;
        }
        let mine = workspace.my_agent();
        let label = agent_words::label(mine.chosen, &mine.level, &mine.state);
        let why = mine.why.as_deref().map(str::trim).filter(|why| !why.is_empty());
        let tip = SharedString::from(why.unwrap_or("What your agent may do in this workspace").to_string());
        let lead = match label.dot {
            Some(dot) => widgets::state_dot("team-agent-dot", dot, p),
            None => parts::head_icon(icons::bot()).text_color(p.dim).into_any_element(),
        };
        let button = parts::head_button("team-agent")
            .tooltip(tip)
            .child(
                h_flex()
                    .gap(theme::ICON_GAP)
                    .when(label.asks, |s| s.text_color(p.warn))
                    .child(lead)
                    .child(label.text),
            )
            .on_click(self.ask(Ask::MyAgent {
                workspace: workspace.id.clone(),
            }));
        Some(button.into_any_element())
    }

    // ---------------------------------------------------------------- the lines under it

    /// What became of the workspace, that the link carries nothing, who asks to join, what waits
    /// for this person: in this order, because each makes the next one matter less.
    fn lines(
        &self,
        workspace: &Workspace,
        link: &TeamLink,
        part: WorkspacePart,
        p: &Palette,
        cx: &App,
    ) -> Vec<AnyElement> {
        let mut lines: Vec<AnyElement> = Vec::new();
        let standing = words::standing(workspace.removed, workspace.closed);
        lines.extend(standing.map(|text| self.standing_line(workspace, text, p)));
        // In another network the link does not listen either: what helps is one of the addresses.
        lines.extend(moved_card(&self.data, link, p, cx).or_else(|| {
            let trouble = link_trouble(link)?;
            Some(self.link_line(link, trouble, p, cx))
        }));
        if workspace.is_admin() {
            let joins: Vec<AnyElement> = self
                .data
                .read(cx)
                .joins_of(&workspace.id)
                .map(|join| self.join_line(join, p, cx))
                .collect();
            lines.extend(joins);
        }
        if !workspace.removed {
            lines.extend(agent_lines(&self.data, workspace, p, cx));
            let lost = link_words::lost(workspace).filter(|_| part == WorkspacePart::Chat);
            lines.extend(lost.map(|lost| self.lost_line(workspace, lost, p)));
        }
        let more = more_lines(lines.len());
        lines.truncate(LINES);
        lines.extend(more.map(|more| {
            div()
                .px(theme::MD)
                .text_size(theme::LABEL)
                .text_color(p.dim)
                .child(more)
                .into_any_element()
        }));
        lines
    }

    /// Somebody asks to join: the name, the address, the fingerprint to compare, and the answer.
    fn join_line(&self, join: &JoinRequest, p: &Palette, cx: &App) -> AnyElement {
        let busy = self.data.read(cx).is_busy(&join.id);
        let (data, id) = (self.data.clone(), join.id.clone());
        let name = match join.name.trim() {
            "" => "Someone",
            name => name,
        };
        widgets::banner(Tone::Warn, p)
            .items_start()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap(theme::SM)
                            .text_size(theme::CAPTION)
                            .child(
                                div()
                                    .flex_none()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.ink)
                                    .child(format!("{name} wants to join")),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(p.dim)
                                    .font_features(theme::tabular())
                                    .child(join.address.clone()),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .font_family(theme::mono(cx))
                            .text_size(theme::LABEL)
                            .text_color(p.dim)
                            .child(words::fingerprint(&join.fingerprint, false)),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap(theme::SM)
                    .child(
                        Button::new(SharedString::from(format!("team-admit-{}", join.id)))
                            .label("Admit…")
                            .primary()
                            .dense()
                            .rounded(theme::RADIUS_BUTTON)
                            .disabled(busy)
                            .on_click(self.ask(Ask::Admit { join: join.id.clone() })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("team-refuse-{}", join.id)))
                            .label("Refuse")
                            .dense()
                            .rounded(theme::RADIUS_BUTTON)
                            .loading(busy)
                            .on_click(move |_, _, cx| data.update(cx, |data, cx| data.refuse(&id, cx))),
                    ),
            )
            .into_any_element()
    }

    /// What became of the workspace: this computer was removed from it (with the way out), or
    /// its admin left.
    fn standing_line(&self, workspace: &Workspace, text: &'static str, p: &Palette) -> AnyElement {
        let leave = workspace.removed.then(|| {
            Button::new("team-standing-leave")
                .label("Leave workspace")
                .dense()
                .rounded(theme::RADIUS_BUTTON)
                .on_click(self.ask(Ask::Leave {
                    workspace: workspace.id.clone(),
                    name: workspace.name.clone(),
                }))
        });
        widgets::banner(Tone::Warn, p)
            .child(div().flex_1().min_w_0().text_size(theme::CAPTION).child(text))
            .children(leave.map(|leave| div().flex_none().child(leave)))
            .into_any_element()
    }

    /// Nobody else of the workspace is there: who is looked for, and what helps. Quiet: a team
    /// goes home, and nothing is wrong then.
    fn lost_line(&self, workspace: &Workspace, lost: link_words::Lost, p: &Palette) -> AnyElement {
        let (label, ask) = match lost.admin {
            true => {
                let workspace = workspace.id.clone();
                ("Invite…", Ask::Invite { workspace })
            }
            false => ("Paste a link…", Ask::Join),
        };
        let act = Button::new("team-lost")
            .label(label)
            .dense()
            .rounded(theme::RADIUS_BUTTON)
            .on_click(self.ask(ask));
        widgets::banner(Tone::Dim, p)
            .border_color(p.hairline)
            .items_start()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .text_size(theme::CAPTION)
                    .child(div().w_full().text_color(p.ink).child(lost.line))
                    .child(div().w_full().text_color(p.dim).child(lost.help)),
            )
            .child(div().flex_none().child(act))
            .into_any_element()
    }

    /// The link does not carry anything: why, and the way out of it.
    fn link_line(&self, link: &TeamLink, trouble: String, p: &Palette, cx: &App) -> AnyElement {
        widgets::banner(Tone::Warn, p)
            .child(div().flex_1().min_w_0().text_size(theme::CAPTION).child(trouble))
            .child(turn_on_button(&self.data, link, cx))
            .into_any_element()
    }
}

impl Render for TeamView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let place = &self.state.read(cx).place;
        let (start, part) = (place.workspace_shown().is_none(), place.workspace_part);
        let data = self.data.read(cx);
        // An engine that knows the chat only counts as too old as well: every page here is about
        // branches, repositories and agents it cannot say anything of.
        let older = data.older || data.link.as_deref().is_some_and(TeamLink::is_older);
        let (link, failed) = (data.link.clone(), data.error.clone());
        let row = data.shown_row(cx).cloned();
        let workspace = data.shown_workspace(cx);
        let trouble = row
            .as_ref()
            .and_then(|row| data.held(&row.id))
            .and_then(|held| held.error.clone());
        let shape = shape(older, link.as_deref(), failed.is_some(), start, workspace.is_some());
        let named = row
            .as_ref()
            .filter(|_| matches!(shape, Shape::Workspace | Shape::Opening));
        let held = workspace.as_deref().filter(|_| shape == Shape::Workspace);
        let strip = self.strip(named.map(|row| (row, part)), held, &p, cx);
        let lines = match (shape, &link, &workspace) {
            (Shape::Workspace, Some(link), Some(workspace)) => self.lines(workspace, link, part, &p, cx),
            _ => Vec::new(),
        };
        let again = |cx: &mut Context<Self>| {
            Button::new("team-retry")
                .label("Try again")
                .small()
                .rounded(theme::RADIUS_BUTTON)
                .on_click(cx.listener(|this, _, _, cx| this.data.update(cx, |data, cx| data.refresh(cx))))
                .into_any_element()
        };
        let body = match (shape, link) {
            (Shape::Older, _) => {
                let state = self.state.clone();
                let updates = overlay::button("team-older", "Open Updates")
                    .primary()
                    .on_click(move |_, _, cx| state.update(cx, |s, cx| s.select_settings(SettingsPage::Updates, cx)));
                parts::empty_card(
                    icons::users(),
                    "Argus needs an update for this",
                    OLDER_ENGINE,
                    Some(updates.into_any_element()),
                    &p,
                )
            }
            (Shape::Failed, _) => parts::empty_card(
                icons::users(),
                "The workspaces did not load",
                failed.unwrap_or_default(),
                Some(again(cx)),
                &p,
            ),
            (Shape::Start, Some(link)) => start_page::start_page(&self.data, &link, &p, cx),
            (Shape::Workspace, _) => self.part(part, window, cx),
            (Shape::Opening, _) if trouble.is_some() => parts::empty_card(
                icons::users(),
                "The workspace did not load",
                trouble.unwrap_or_default(),
                Some(again(cx)),
                &p,
            ),
            _ => opening(part, &p),
        };
        v_flex()
            .size_full()
            .child(strip)
            .when(!lines.is_empty(), |s| {
                s.child(
                    v_flex()
                        .w_full()
                        .flex_none()
                        .px(parts::PAGE_INSET)
                        .py(theme::SM)
                        .gap(theme::SM)
                        .border_b_1()
                        .border_color(p.hairline)
                        .children(lines),
                )
            })
            .child(div().flex_1().min_h_0().child(body))
    }
}

// ------------------------------------------------------------------------------------------
// Parts of the pages
// ------------------------------------------------------------------------------------------

/// Opens a dialog of the team with a click.
pub(super) fn asks(data: &Entity<TeamData>, ask: Ask) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
    let data = data.clone();
    move |_, window, cx| dialogs::open(ask.clone(), &data, window, cx)
}

/// "Invite", in the head of a page: for the admin, while somebody can still be let in. `main`:
/// it is the next thing to do there, because nobody else is in the workspace yet.
pub(super) fn invite_button(
    id: &'static str,
    data: &Entity<TeamData>,
    row: &WorkspaceRow,
    main: bool,
) -> Option<AnyElement> {
    row.can_invite().then(|| {
        parts::head_button(id)
            .icon(parts::head_icon(icons::user_plus()))
            .label("Invite")
            .when(main, |button| button.primary())
            .on_click(asks(
                data,
                Ask::Invite {
                    workspace: row.id.clone(),
                },
            ))
            .into_any_element()
    })
}

/// Turns the link on where a click is enough; the way to its settings where an address must be
/// chosen before, and where it is on and does not listen.
pub(super) fn turn_on_button(data: &Entity<TeamData>, link: &TeamLink, cx: &App) -> AnyElement {
    let button =
        |id: &'static str, label: &'static str| Button::new(id).label(label).dense().rounded(theme::RADIUS_BUTTON);
    if link.on || link_page::cannot_turn_on(link).is_some() {
        return button("team-link-settings", "Team link settings")
            .on_click(asks(data, Ask::LinkSettings))
            .into_any_element();
    }
    let busy = data.read(cx).is_busy(super::data::TURN_ON);
    let data = data.clone();
    button("team-link-turn-on", "Turn on")
        .loading(busy)
        .on_click(move |_, _, cx| data.update(cx, |data, cx| data.turn_on(cx)))
        .into_any_element()
}

/// This computer is in another network than the one the link was turned on in: a button for each
/// of its addresses. `None`: it is not, or it has no address there.
pub(super) fn moved_card(data: &Entity<TeamData>, link: &TeamLink, p: &Palette, cx: &App) -> Option<AnyElement> {
    let now = link_words::moved_to(link);
    if now.is_empty() {
        return None;
    }
    let busy = data.read(cx).is_busy(super::data::GO_ON);
    let buttons = now.into_iter().map(|way| {
        let data = data.clone();
        Button::new(SharedString::from(format!("team-go-on-{}", way.ip)))
            .label(way.label)
            .dense()
            .rounded(theme::RADIUS_BUTTON)
            .when(way.main, |button| button.primary().loading(busy))
            .disabled(busy)
            .on_click(move |_, _, cx| data.update(cx, |data, cx| data.go_on_at(&way.ip, cx)))
    });
    let card = widgets::banner(Tone::Warn, p).child(
        v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(2.))
            .text_size(theme::CAPTION)
            .child(div().w_full().child(link_words::MOVED))
            .child(div().w_full().text_color(p.dim).child(link_words::MOVED_HELP))
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .pt(theme::XS)
                    .gap(theme::SM)
                    .children(buttons),
            ),
    );
    Some(card.into_any_element())
}

/// The menu of a workspace: over its rows in the sidebar, and in the strip while the sidebar is
/// hidden.
pub fn workspace_menu(
    id: &'static str,
    data: &Entity<TeamData>,
    row: &WorkspaceRow,
    p: &Palette,
    cx: &App,
) -> AnyElement {
    // Known once the workspace itself answered.
    let held = data.read(cx).workspace(&row.id).cloned();
    let (data, row, p) = (data.clone(), row.clone(), *p);
    let admin = row.can_invite();
    parts::icon_button(id, icons::more(), "Invite, your agent, leave")
        .dropdown_menu(move |menu, _, _| {
            let item = |label: &'static str, ask: Ask| PopupMenuItem::new(label).on_click(asks(&data, ask));
            let workspace = row.id.clone();
            let menu = match admin {
                true => menu.item(item("Invite…", Ask::Invite { workspace })),
                false => menu,
            };
            let menu = match held.as_deref() {
                Some(held) if held.takes_part() => show_item(agent_items(menu, &data, held, &p), &data, held, &p),
                // A viewer has no agent here; what the own agents read is still their choice.
                Some(held) if !held.removed => reads_item(menu, &data, held, &p),
                _ => menu,
            };
            let workspace = row.id.clone();
            let menu = match admin {
                true => menu.item(item("Rename…", Ask::Rename { workspace })),
                false => menu,
            };
            menu.separator().item(item(
                "Leave…",
                Ask::Leave {
                    workspace: row.id.clone(),
                    name: row.name.clone(),
                },
            ))
        })
        .into_any_element()
}

/// "My agent…", and the pause for everybody.
fn agent_items(menu: PopupMenu, data: &Entity<TeamData>, held: &Workspace, p: &Palette) -> PopupMenu {
    let workspace = held.id.clone();
    let mine = PopupMenuItem::new("My agent…").on_click(asks(data, Ask::MyAgent { workspace }));
    let paused = held.agents_paused.is_some();
    let (label, line) = match paused {
        true => ("Let the agents work", "On every computer of the workspace."),
        false => (
            "Pause all agents",
            "On every computer: running ones finish, no new one starts.",
        ),
    };
    let (data, workspace) = (data.clone(), held.id.clone());
    menu.item(mine)
        .item(parts::menu_item(label, &[line.into()], p).on_click(move |_, _, cx| {
            data.update(cx, |data, cx| data.pause_agents(&workspace, !paused, cx));
        }))
}

/// The switch that lets the members look at what is changed here.
pub const SHOW_OPEN: &str = "Show my open changes to members";
/// What it means. It is off until somebody switches it on.
pub const SHOW_OPEN_TEXT: &str =
    "Members then see the lines you changed in the connected folders, also before you commit.";

/// Whether the members see what is changed in the connected folders of this computer.
fn show_item(menu: PopupMenu, data: &Entity<TeamData>, held: &Workspace, p: &Palette) -> PopupMenu {
    let (data, workspace, show) = (data.clone(), held.id.clone(), held.show_open);
    let item = parts::menu_item(SHOW_OPEN, &[SHOW_OPEN_TEXT.into()], p);
    menu.item(item.checked(show).on_click(move |_, _, cx| {
        data.update(cx, |data, cx| data.set_show_open(&workspace, !show, cx));
    }))
}

/// Whether the agents of this computer read the chat.
fn reads_item(menu: PopupMenu, data: &Entity<TeamData>, held: &Workspace, p: &Palette) -> PopupMenu {
    let (data, workspace, read) = (data.clone(), held.id.clone(), held.agents_read);
    let lines = ["What your teammates and their agents post goes into the work of your agents."];
    let item = parts::menu_item("My agents read this workspace", &lines.map(Into::into), p);
    menu.item(item.checked(read).on_click(move |_, _, cx| {
        data.update(cx, |data, cx| data.set_agents_read(&workspace, !read, cx));
    }))
}

/// The widest a list of a page gets: a name and its button stay near each other.
const COLUMN: Pixels = theme::READING_WIDTH;

/// A page that is a list: its title with the facts and the buttons, then its groups, in one
/// column that scrolls.
pub(super) fn list_page(
    id: &'static str,
    title: &'static str,
    facts: impl Into<SharedString>,
    actions: Vec<AnyElement>,
    groups: Vec<AnyElement>,
    p: &Palette,
) -> AnyElement {
    let head = h_flex()
        .w_full()
        .flex_none()
        .h(px(80.))
        .gap(theme::SM)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(theme::TITLE)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.ink)
                        .truncate()
                        .child(title),
                )
                .child(
                    div()
                        .text_size(theme::LABEL)
                        .text_color(p.dim)
                        .font_features(theme::tabular())
                        .truncate()
                        .child(facts.into()),
                ),
        )
        .child(h_flex().flex_none().gap(theme::XS).children(actions));
    div()
        .id(id)
        .size_full()
        .overflow_y_scroll()
        .child(
            v_flex()
                .w_full()
                .max_w(COLUMN + parts::PAGE_INSET * 2.)
                .px(parts::PAGE_INSET)
                .pb(theme::XXL)
                .gap(theme::LG)
                .child(head)
                .children(groups),
        )
        .into_any_element()
}

/// A group of rows in a card, under its name; `nothing` stands in the card while there is none.
pub(super) fn group(
    name: Option<SharedString>,
    rows: Vec<AnyElement>,
    nothing: &'static str,
    p: &Palette,
) -> AnyElement {
    let rows = match rows.is_empty() {
        true => vec![
            div()
                .px(theme::LG)
                .py(theme::MD)
                .text_size(theme::CAPTION)
                .text_color(p.dim)
                .child(nothing)
                .into_any_element(),
        ],
        false => rows,
    };
    v_flex()
        .w_full()
        .flex_none()
        .gap(theme::SM)
        .children(name.map(|name| {
            div()
                .text_size(theme::CAPTION)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.dim)
                .child(name)
        }))
        .child(parts::card_rows(rows, p))
        .into_any_element()
}

/// A row of a [`group`]: what it is about at the left, in one or more lines, and what can be done
/// at the right. The right side keeps its place when the lines get more.
pub(super) fn list_line(left: impl IntoElement, right: Option<AnyElement>) -> gpui::Div {
    h_flex()
        .w_full()
        .min_w_0()
        .min_h(px(52.))
        .items_start()
        .px(theme::LG)
        .py(theme::MD)
        .gap(theme::LG)
        .child(div().flex_1().min_w_0().child(left))
        .children(right.map(|right| div().flex_none().child(right)))
}

/// A small word beside a name, which keeps its width: the name gives way.
pub(super) fn word(text: impl Into<SharedString>, p: &Palette) -> gpui::Div {
    div()
        .flex_none()
        .text_size(theme::LABEL)
        .text_color(p.dim)
        .child(text.into())
}

/// A title and a sentence in the middle of a page, with what can be done about it.
pub(super) fn sentence(
    title: impl Into<SharedString>,
    text: SharedString,
    action: Option<AnyElement>,
    p: &Palette,
) -> AnyElement {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap(theme::XS)
        .p(theme::XXL)
        .child(
            div()
                .text_size(theme::BODY)
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.ink)
                .child(title.into()),
        )
        .when(!text.is_empty(), |s| {
            s.child(
                div()
                    .max_w(px(360.))
                    .text_center()
                    .text_size(theme::CAPTION)
                    .text_color(p.dim)
                    .child(text),
            )
        })
        .children(action.map(|action| div().pt(theme::SM).child(action)))
        .into_any_element()
}

/// A page before the workspace is here, as grey shapes: the channel, or the rows of a list.
fn opening(part: WorkspacePart, p: &Palette) -> AnyElement {
    if part == WorkspacePart::Chat {
        return skeleton();
    }
    let rows = [(180., 260.), (140., 220.), (200., 180.)].map(|(name, facts)| {
        let lines = v_flex()
            .gap(theme::SM)
            .child(Skeleton::new().w(px(name)).h(px(12.)))
            .child(Skeleton::new().w(px(facts)).h(px(10.)));
        list_line(lines, None).into_any_element()
    });
    list_page(
        "team-opening",
        part.label(),
        "",
        Vec::new(),
        vec![group(None, rows.into(), "", p)],
        p,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_has_one_state_for_what_is_known() {
        let none = TeamLink::default();
        let link = TeamLink {
            workspaces: vec![WorkspaceRow::default()],
            ..Default::default()
        };
        assert_eq!(shape(true, None, true, false, false), Shape::Older);
        assert_eq!(shape(false, None, true, false, false), Shape::Failed);
        assert_eq!(shape(false, None, false, false, false), Shape::Loading);
        // Without a workspace, whatever the place names.
        assert_eq!(shape(false, Some(&none), false, false, false), Shape::Start);
        assert_eq!(shape(false, Some(&none), false, true, false), Shape::Start);
        assert_eq!(shape(false, Some(&link), false, false, false), Shape::Opening);
        assert_eq!(shape(false, Some(&link), false, false, true), Shape::Workspace);
        // A project without a workspace led here, on a computer that has others.
        assert_eq!(shape(false, Some(&link), false, true, true), Shape::Start);
        // An answer that fails once does not take away what is on the page.
        assert_eq!(shape(false, Some(&link), true, false, true), Shape::Workspace);
        assert_eq!(shape(false, Some(&none), true, false, false), Shape::Start);
    }

    #[test]
    fn a_link_that_carries_nothing_says_why() {
        let link = |on, listening, error: Option<&str>| TeamLink {
            on,
            listening,
            error: error.map(str::to_string),
            ..Default::default()
        };
        assert_eq!(link_trouble(&link(true, true, None)), None);
        assert!(
            link_trouble(&link(false, false, None))
                .unwrap()
                .starts_with("The team link is off.")
        );
        assert_eq!(
            link_trouble(&link(true, false, Some("Port 8788 is in use by another program."))).unwrap(),
            "The team link does not listen. Port 8788 is in use by another program."
        );
        assert_eq!(
            link_trouble(&link(true, false, Some(" "))).unwrap(),
            "The team link does not listen yet."
        );
    }

    #[test]
    fn three_lines_stand_over_a_page_and_the_others_are_counted() {
        assert_eq!(more_lines(0), None);
        assert_eq!(more_lines(LINES), None);
        assert_eq!(more_lines(LINES + 2).as_deref(), Some("2 more"));
    }
}
