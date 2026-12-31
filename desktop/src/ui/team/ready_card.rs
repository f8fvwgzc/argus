//! "Finish on this computer": what is left to do after a workspace was made or joined. Its
//! repositories that lie on this computer are connected with one click, and the person says what
//! their agent may do. It stands over the chat until both are done, or until "Later".
//!
//! A repository that is on the computer of a member is not asked for: the code stays there and
//! the own agent works there, which the card says. Then only the choice for the agent is left.

use std::collections::BTreeSet;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::scroll::{Scrollbar, ScrollbarMode};
use gpui_component::{Disableable as _, Sizable as _, h_flex, v_flex};

use super::agent_words::{LEVELS, level_text};
use super::data::TeamData;
use super::dialogs::{plain, quiet};
use super::form_parts::{choose_folder, one_of};
use super::{calls, core_words};
use crate::api::projects::Project;
use crate::api::team::Workspace;
use crate::api::workspace::{AgentPatch, Repo};
use crate::state::WorkspacePart;
use crate::theme::{self, Palette};
use crate::ui::widgets::Tone;

const TITLE: &str = "Finish on this computer";
/// What connecting a repository means for the others. `shown`: this person shows them the open
/// changes ([`page::SHOW_OPEN`](super::page::SHOW_OPEN)).
pub fn connected_means(shown: bool) -> &'static str {
    match shown {
        true => "Members then see your branches there and the lines you change.",
        false => "Members then see your branches there and the names of the files you change.",
    }
}
/// What a run means for this computer.
const EACH_RUN: &str = "Each run is on this computer and on your account, at most 10 an hour.";
/// The same while the code is on the computer of a member.
const EACH_RUN_THERE: &str = "Each run uses your account, at most 10 an hour.";
/// How many repositories that are not here get a line of their own.
const MISSING: usize = 3;
/// What is busy while the repositories are being connected, and while the choice is sent.
const CONNECT: &str = "connect repositories";
const LEVEL: &str = "level of my agent";

/// What is left to do on this computer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Left {
    /// Repositories that lie here in one folder: the id, the project, the name.
    pub found: Vec<(String, String, String)>,
    /// Names of those that lie here in several folders, and in how many.
    pub several: Vec<(String, usize)>,
    /// Those that are not on this computer: the id and the name.
    pub missing: Vec<(String, String)>,
    /// Names of those that Argus still looks for among the projects of this computer.
    pub looking: Vec<String>,
    /// The person has not said what their agent may do.
    pub asks: bool,
    /// The members see the lines that are changed in what is connected here.
    pub shown: bool,
    /// Where the repositories are that are on the computers of others, in finished sentences.
    pub there: Vec<String>,
}

/// What is left to do; `None`: nothing, or nothing this person can do.
pub fn left(workspace: &Workspace) -> Option<Left> {
    if !workspace.takes_part() {
        return None;
    }
    let mut left = Left {
        asks: !workspace.my_agent().chosen,
        shown: workspace.show_open,
        there: core_words::what_is_there(workspace),
        ..Default::default()
    };
    // Of a repository that is on the computer of a member nothing is missing here. That it lies
    // here too is on the page Repositories.
    let open = |repo: &&Repo| repo.project_id.is_none() && repo.elsewhere.is_none();
    for repo in workspace.repos.iter().filter(open) {
        match repo.candidates.as_slice() {
            [] if repo.looking => left.looking.push(repo.name.clone()),
            [] => left.missing.push((repo.id.clone(), repo.name.clone())),
            [one] => left
                .found
                .push((repo.id.clone(), one.project_id.clone(), repo.name.clone())),
            several => left.several.push((repo.name.clone(), several.len())),
        }
    }
    // A repository that is nowhere here is no reason for the card: nobody has to have them all.
    (left.asks || !left.found.is_empty() || !left.several.is_empty()).then_some(left)
}

/// "api, web and deploy".
pub fn and(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [more @ .., last] => format!("{} and {last}", more.join(", ")),
    }
}

/// One of them lies here and can be connected: then the card says what that means for the others.
/// Of a repository that is not here nobody sees anything.
fn can_connect(left: &Left) -> bool {
    !left.found.is_empty() || !left.several.is_empty()
}

/// What stands in the place of "is not on this computer" while that is not known yet.
pub fn looking_for(name: &str) -> String {
    format!("Argus is looking for {name} on this computer.")
}

/// Where the repositories are, in one line; `None`: every one is connected, or looked for.
pub fn where_they_are(left: &Left) -> Option<String> {
    let is = |names: &[String]| if names.len() == 1 { "is" } else { "are" };
    let mut parts = Vec::new();
    let found: Vec<String> = left.found.iter().map(|(_, _, name)| name.clone()).collect();
    if !found.is_empty() {
        parts.push(format!("{} {} here", and(&found), is(&found)));
    }
    parts.extend(
        left.several
            .iter()
            .map(|(name, folders)| format!("{name} is here in {folders} folders")),
    );
    let missing: Vec<String> = left.missing.iter().map(|(_, name)| name.clone()).collect();
    if !missing.is_empty() {
        let place = if parts.is_empty() { " on this computer" } else { "" };
        parts.push(format!("{} {} not{place}", and(&missing), is(&missing)));
    }
    (!parts.is_empty()).then(|| format!("{}.", parts.join(", ")))
}

pub struct ReadyCard {
    data: Entity<TeamData>,
    /// The workspace the choice below is for.
    of: String,
    /// Which of [`LEVELS`] is ticked: none before the person ticked one.
    level: Option<usize>,
    /// The workspaces whose card was put off, until the window goes.
    later: BTreeSet<String>,
    scroll: ScrollHandle,
}

impl ReadyCard {
    pub fn new(data: Entity<TeamData>, cx: &mut Context<Self>) -> Self {
        cx.observe(&data, |_, _, cx| cx.notify()).detach();
        Self {
            data,
            of: String::new(),
            level: None,
            later: BTreeSet::new(),
            scroll: ScrollHandle::new(),
        }
    }

    fn connect(&mut self, left: &Left, cx: &mut Context<Self>) {
        let (id, found) = (self.of.clone(), left.found.clone());
        self.data.update(cx, |data, cx| {
            data.change(
                CONNECT,
                move |client| {
                    let mut answer = Workspace::default();
                    for (repo, project, _) in &found {
                        answer = calls::connect_repo(client, &id, repo, Some(project))?;
                    }
                    Ok(answer)
                },
                None,
                cx,
            );
        });
    }

    fn connect_folder(&mut self, repo: String, made: Result<Project, String>, cx: &mut Context<Self>) {
        let id = self.of.clone();
        self.data.update(cx, |data, cx| match made {
            Ok(project) => data.change(
                CONNECT,
                move |client| calls::connect_repo(client, &id, &repo, Some(&project.id)),
                None,
                cx,
            ),
            Err(why) => {
                let state = data.app_state().clone();
                state.update(cx, |state, cx| state.say(why, Tone::Bad, cx));
            }
        });
    }

    fn choose(&mut self, cx: &mut Context<Self>) {
        let Some(level) = self.level else { return };
        let (id, patch) = (self.of.clone(), AgentPatch::level(LEVELS[level].0));
        self.data.update(cx, |data, cx| {
            data.change(LEVEL, move |client| calls::set_agent(client, &id, &patch), None, cx);
        });
    }

    /// Where the repositories are, and the way to connect them.
    fn repositories(&self, left: &Left, p: &Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let said = where_they_are(left);
        if said.is_none() && left.looking.is_empty() && left.there.is_empty() {
            return None;
        }
        let busy = self.data.read(cx).is_busy(CONNECT);
        let connect = (!left.found.is_empty()).then(|| {
            let label = match left.found.len() {
                1 => "Connect".to_string(),
                n => format!("Connect {n}"),
            };
            let left = left.clone();
            Button::new("team-ready-connect")
                .label(label)
                .primary()
                .small()
                .rounded(theme::RADIUS_BUTTON)
                .loading(busy)
                .on_click(cx.listener(move |this, _, _, cx| this.connect(&left, cx)))
        });
        let choose = (!left.several.is_empty()).then(|| {
            let (data, id) = (self.data.clone(), self.of.clone());
            Button::new("team-ready-several")
                .label("Choose…")
                .small()
                .rounded(theme::RADIUS_BUTTON)
                .on_click(move |_, _, cx| {
                    let state = data.read(cx).app_state().clone();
                    state.update(cx, |state, cx| {
                        state.open_workspace(id.clone(), WorkspacePart::Repositories, cx)
                    });
                })
        });
        let missing = left.missing.iter().take(MISSING).map(|(repo, name)| {
            let repo = repo.clone();
            line(
                quiet(
                    format!("Get {name} from your team's git server, then choose its folder."),
                    p,
                ),
                vec![
                    Button::new(SharedString::from(format!("team-ready-folder-{repo}")))
                        .label("Choose a folder…")
                        .small()
                        .rounded(theme::RADIUS_BUTTON)
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let (state, repo) = (this.data.read(cx).app_state().clone(), repo.clone());
                            choose_folder(&state, window, cx, move |this: &mut Self, made, _, cx| {
                                this.connect_folder(repo, made, cx)
                            });
                        }))
                        .into_any_element(),
                ],
            )
        });
        let means = can_connect(left);
        let looking = left.looking.iter().map(|name| quiet(looking_for(name), p));
        let buttons = connect
            .map(IntoElement::into_any_element)
            .into_iter()
            .chain(choose.map(IntoElement::into_any_element))
            .collect();
        Some(
            v_flex()
                .w_full()
                .gap(theme::SM)
                .children(left.there.iter().map(|there| plain(there.clone(), p)))
                .children(said.map(|said| {
                    let words = v_flex()
                        .gap(px(2.))
                        .child(plain(said, p))
                        .when(means, |s| s.child(quiet(connected_means(left.shown), p)));
                    line(words.into_any_element(), buttons)
                }))
                .children(looking)
                .children(missing)
                .into_any_element(),
        )
    }

    /// What the own agent may do.
    fn agent(&self, workspace: &Workspace, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.data.read(cx).is_busy(LEVEL);
        let there = core_words::only_there(workspace);
        let text = |at: usize| SharedString::from(level_text(at, there.as_deref()));
        let rows: [_; LEVELS.len()] = std::array::from_fn(|at| (LEVELS[at].1, text(at)));
        let choice =
            one_of("team-ready-level", &rows, self.level, busy, p).on_click(cx.listener(|this, at: &usize, _, cx| {
                this.level = Some((*at).min(LEVELS.len() - 1));
                cx.notify();
            }));
        v_flex()
            .w_full()
            .gap(theme::SM)
            .child(plain("What may your agent do by itself when asked?", p))
            .child(choice)
            .into_any_element()
    }

    /// The button that says so. It stands under what scrolls: in a low window the choices are
    /// longer than the card, and the button shows that there is something to choose.
    fn foot(&self, there: bool, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let label = match self.level {
            Some(0) => "Keep it off",
            _ => "Turn on",
        };
        line(
            quiet(if there { EACH_RUN_THERE } else { EACH_RUN }, p),
            vec![
                Button::new("team-ready-agent")
                    .label(label)
                    .primary()
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .loading(self.data.read(cx).is_busy(LEVEL))
                    .disabled(self.level.is_none())
                    .on_click(cx.listener(|this, _, _, cx| this.choose(cx)))
                    .into_any_element(),
            ],
        )
    }
}

/// Words at the left, buttons at the right.
fn line(words: AnyElement, buttons: Vec<AnyElement>) -> AnyElement {
    h_flex()
        .w_full()
        .min_w_0()
        .items_start()
        .gap(theme::MD)
        .child(div().flex_1().min_w_0().child(words))
        .child(h_flex().flex_none().gap(theme::SM).children(buttons))
        .into_any_element()
}

impl Render for ReadyCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let Some(shown) = self.data.read(cx).shown_workspace(cx) else {
            return div().into_any_element();
        };
        if shown.id != self.of {
            (self.of, self.level) = (shown.id.clone(), None);
        }
        let Some(left) = left(&shown).filter(|_| !self.later.contains(&shown.id)) else {
            return div().into_any_element();
        };
        let head = h_flex()
            .w_full()
            .gap(theme::SM)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(theme::BODY)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.ink)
                    .child(TITLE),
            )
            .child(
                Button::new("team-ready-later")
                    .label("Later")
                    .ghost()
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.later.insert(this.of.clone());
                        cx.notify();
                    })),
            );
        let repositories = self.repositories(&left, &p, cx);
        let both = repositories.is_some() && left.asks;
        let there = core_words::only_there(&shown).is_some();
        let list = v_flex()
            .id("team-ready")
            .w_full()
            .min_w_0()
            .min_h_0()
            .flex_shrink_1()
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .gap(theme::MD)
            .children(repositories)
            .when(both, |s| s.child(div().w_full().h(px(1.)).flex_none().bg(p.hairline)))
            .when(left.asks, |s| s.child(self.agent(&shown, &p, cx)));
        // In a low window not every choice has room. The bar is there all the time then, and not
        // only while somebody scrolls: nothing else shows that there is more. It stands in the
        // padding of the card, beside the buttons and not over them.
        let bar = div().absolute().top_0().bottom_0().left_0().right(-theme::LG).child(
            Scrollbar::vertical(&self.scroll)
                .mode(ScrollbarMode::Always)
                .viewport_from_layout(),
        );
        let card = crate::ui::chat::column(
            v_flex()
                .w_full()
                .min_w_0()
                .mt(theme::LG)
                // Never more than half of a low window: the chat goes on under it.
                .max_h(px(520.).min(window.viewport_size().height * 0.5))
                .px(theme::LG)
                .py(theme::MD)
                .gap(theme::MD)
                .rounded(theme::RADIUS_CARD)
                .border_1()
                .border_color(p.hairline)
                .bg(p.surface)
                .child(div().w_full().flex_none().child(head))
                .child(
                    v_flex()
                        .relative()
                        .w_full()
                        .min_h_0()
                        .flex_shrink_1()
                        .child(list)
                        .child(bar),
                )
                .when(left.asks, |s| {
                    s.child(div().w_full().flex_none().child(self.foot(there, &p, cx)))
                }),
        );
        // The posts scroll away at a line under the card, clear of its edge.
        div()
            .w_full()
            .flex_none()
            .pb(theme::MD)
            .border_b_1()
            .border_color(p.hairline)
            .child(card)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::team;
    use crate::api::workspace::{Candidate, Elsewhere, MyAgent};

    fn repo(name: &str, project: Option<&str>, candidates: usize) -> Repo {
        Repo {
            id: format!("r_{name}"),
            name: name.into(),
            project_id: project.map(str::to_string),
            candidates: (0..candidates)
                .map(|n| Candidate {
                    project_id: format!("p{n}"),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    fn shop(chosen: bool, repos: Vec<Repo>) -> Workspace {
        Workspace {
            id: "w_1".into(),
            role: team::PARTICIPANT.into(),
            agent: Some(MyAgent {
                chosen,
                ..Default::default()
            }),
            repos,
            ..Default::default()
        }
    }

    #[test]
    fn the_card_stands_until_everything_here_is_connected_and_the_agent_was_chosen() {
        let repos = || vec![repo("web", None, 1), repo("api", None, 1), repo("deploy", None, 0)];
        let first = left(&shop(false, repos())).expect("nothing was done yet");
        assert!(first.asks);
        assert_eq!(
            first.found,
            [
                ("r_web".into(), "p0".into(), "web".into()),
                ("r_api".into(), "p0".into(), "api".into())
            ]
        );
        assert_eq!(
            where_they_are(&first).as_deref(),
            Some("web and api are here, deploy is not.")
        );
        // The agent was chosen: the repositories are still to be connected.
        assert!(!left(&shop(true, repos())).unwrap().asks);
        // Nothing is left: what is not on this computer is no reason to stay.
        let done = vec![repo("web", Some("p0"), 1), repo("deploy", None, 0)];
        assert_eq!(left(&shop(true, done)), None);
        // The agent alone is left.
        let agent = left(&shop(false, vec![repo("web", Some("p0"), 1)])).unwrap();
        assert_eq!(where_they_are(&agent), None);
    }

    #[test]
    fn a_repository_that_is_still_looked_for_is_not_called_missing() {
        let looked_for = |name: &str| Repo {
            looking: true,
            ..repo(name, None, 0)
        };
        let shop = shop(false, vec![looked_for("shared-lib"), repo("deploy", None, 0)]);
        let left = left(&shop).unwrap();
        assert_eq!(left.looking, ["shared-lib"]);
        assert_eq!(left.missing, [("r_deploy".to_string(), "deploy".to_string())]);
        assert_eq!(
            where_they_are(&left).as_deref(),
            Some("deploy is not on this computer.")
        );
        assert_eq!(
            looking_for("shared-lib"),
            "Argus is looking for shared-lib on this computer."
        );
        // Found in the meantime, while others are still looked at.
        let found = Repo {
            looking: true,
            ..repo("shared-lib", None, 1)
        };
        assert_eq!(super::left(&self::shop(false, vec![found])).unwrap().found.len(), 1);
    }

    #[test]
    fn what_connecting_means_stands_beside_a_button_that_connects() {
        let of = |repos: Vec<Repo>| can_connect(&left(&shop(false, repos)).unwrap());
        assert!(of(vec![repo("web", None, 1), repo("deploy", None, 0)]));
        assert!(of(vec![repo("web", None, 2)]));
        assert!(!of(vec![repo("web", Some("p0"), 1), repo("deploy", None, 0)]));
    }

    #[test]
    fn what_connecting_means_follows_the_switch_for_open_changes() {
        let mut shop = shop(false, vec![repo("web", None, 1)]);
        let means = |shop: &Workspace| connected_means(left(shop).unwrap().shown);
        assert!(means(&shop).ends_with("and the names of the files you change."));
        shop.show_open = true;
        assert!(means(&shop).ends_with("and the lines you change."));
    }

    #[test]
    fn a_folder_is_never_guessed_where_there_are_several() {
        let several = left(&shop(true, vec![repo("web", None, 2), repo("api", None, 0)])).unwrap();
        assert!(several.found.is_empty(), "the person says which folder it is");
        assert_eq!(
            where_they_are(&several).as_deref(),
            Some("web is here in 2 folders, api is not.")
        );
        let none = left(&shop(false, vec![repo("api", None, 0)])).unwrap();
        assert_eq!(where_they_are(&none).as_deref(), Some("api is not on this computer."));
    }

    #[test]
    fn a_repository_on_the_computer_of_a_member_is_not_asked_for() {
        let there = |name: &str, state: &str, candidates: usize| Repo {
            elsewhere: Some(Elsewhere {
                member: "bat".into(),
                name: "Bat".into(),
                state: state.into(),
            }),
            ..repo(name, None, candidates)
        };
        let first = left(&shop(false, vec![there("web", "open", 0), there("api", "open", 0)])).unwrap();
        assert!(first.asks && first.missing.is_empty() && where_they_are(&first).is_none());
        assert_eq!(
            first.there,
            ["web and api are on Bat's computer. The code stays there, and your agent works there."]
        );
        // The agent was chosen: nothing is left, in whatever state that computer is.
        for state in ["open", "closed", "away", "old"] {
            assert_eq!(left(&shop(true, vec![there("web", state, 0)])), None, "{state}");
            assert!(
                left(&shop(false, vec![there("web", state, 1)]))
                    .unwrap()
                    .found
                    .is_empty()
            );
        }
        // Nobody has it: as before.
        let nobody = left(&shop(false, vec![repo("docs", None, 0), there("web", "open", 0)])).unwrap();
        assert_eq!(nobody.missing, [("r_docs".to_string(), "docs".to_string())]);
    }

    #[test]
    fn a_viewer_and_a_member_who_was_removed_have_no_card() {
        let mut viewer = shop(false, vec![repo("web", None, 1)]);
        viewer.role = team::VIEWER.into();
        assert_eq!(left(&viewer), None);
        let mut removed = shop(false, vec![repo("web", None, 1)]);
        removed.removed = true;
        assert_eq!(left(&removed), None);
    }
}
