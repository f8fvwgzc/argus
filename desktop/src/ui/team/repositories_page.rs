//! Workspaces > Repositories: the code the members work on together, and where it is here.
//!
//! ```text
//!  Repositories                                          [Connect 2] [Add…]
//!  1 of 4 is connected here
//!  ┌────────────────────────────────────────────────────────────────────┐
//!  │ 🗀 web  frontend                                   ● Connected   … │
//!  │   ~/src/shop-web · 7 of 10 members have it                         │
//!  │ 🗀 api  backend                    Found: shop-api   [Connect]   … │
//!  │ 🗀 docs                      Here in 2 folders   [Connect ▾]     … │
//!  │ 🗀 deployment      Not on this computer  [Choose a folder…]      … │
//!  │ 🗀 mobile                             Use a folder on this Mac…  … │
//!  │   On Bat's computer. Your agent works there. · 2 of 10 members …   │
//!  └────────────────────────────────────────────────────────────────────┘
//!  Agents of members
//!  ┌────────────────────────────────────────────────────────────────────┐
//!  │ Members' agents work on this computer                         [on] │
//!  │ They read the code of the repositories that are connected here …   │
//!  └────────────────────────────────────────────────────────────────────┘
//! ```
//!
//! A repository has one name for everybody; its folder is that of each computer and is told to
//! nobody. A folder is connected by the person only, and never guessed among several. What the
//! engine refuses stands under the row it is about.
//!
//! A repository that is not here is on the computer of another member, and the own agent works
//! there: its row says on whose, and whether that computer lets the agent in. A folder of this
//! computer is the second choice then. The switch under the list is the other side of it: it is
//! there while a repository is connected here, and one for the whole workspace. While its maker
//! did not decide and an agent waits, the card (`core_cards.rs`) stands over the list.

use std::collections::{BTreeMap, BTreeSet};

use gpui::{
    AnyElement, App, Context, Entity, FontWeight, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Subscription, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_component::{Disableable as _, h_flex, v_flex};

use super::agent_words::person;
use super::core_cards;
use super::core_words;
use super::data::{TeamData, core_key};
use super::dialogs::{self, Ask, refused};
use super::form_parts::{choose_folder, core_switch};
use super::ready_card::looking_for;
use super::{calls, page};
use crate::api::projects::Project;
use crate::api::team::Workspace;
use crate::api::workspace::{Candidate, Elsewhere, Repo};
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::overlay::{ButtonHeights as _, Question};
use crate::ui::projects::style;
use crate::ui::widgets::{self, DotState};
use crate::ui::{icons, parts};

/// What taking a repository out of a workspace means.
const REMOVE_TEXT: &str = "Its branches are closed for everybody. Nothing is deleted on any computer.";
/// What disconnecting means, in the menu.
const DISCONNECT_LINE: &str = "Members no longer see your branches there. Nothing is deleted.";
/// Stands in the list while there is no repository.
const NOTHING: &str = "This workspace has no repository yet.";
/// The second choice for a repository that is on the computer of another member.
const FOLDER_HERE: &str = "Use a folder on this Mac…";

/// Where a repository of the workspace is on this computer.
#[derive(Debug, Clone, PartialEq)]
pub enum Here {
    Connected,
    /// It is connected, and its folder is not there any more.
    Missing,
    /// One folder of this computer is a copy of it.
    Found(Candidate),
    /// Several are: the person says which.
    Several(Vec<Candidate>),
    /// Argus has not looked at every project of this computer yet; the name of the repository.
    Looking(String),
    /// It is on the computer of another member, and the own agent works there.
    There(Elsewhere),
    Nowhere,
}

/// Where `repo` is; `project`: the one that stands for it here.
pub fn here(repo: &Repo, project: Option<&Project>) -> Here {
    match (&repo.project_id, repo.candidates.as_slice()) {
        (Some(_), _) if project.is_some_and(|project| project.missing) => Here::Missing,
        (Some(_), _) => Here::Connected,
        (None, []) if repo.elsewhere.is_some() => Here::There(repo.elsewhere.clone().unwrap_or_default()),
        (None, []) if repo.looking => Here::Looking(repo.name.clone()),
        (None, []) => Here::Nowhere,
        (None, [one]) => Here::Found(one.clone()),
        (None, several) => Here::Several(several.to_vec()),
    }
}

impl Here {
    /// What stands before the button of the row. Where it is instead of here is a sentence, and
    /// stands under the name.
    fn words(&self) -> String {
        match self {
            Self::There(_) => String::new(),
            Self::Connected => "Connected".into(),
            Self::Missing => "Folder missing".into(),
            Self::Found(one) => format!("Found: {}", one.name),
            Self::Several(all) => format!("Here in {} folders", all.len()),
            Self::Looking(name) => looking_for(name),
            Self::Nowhere => "Not on this computer".into(),
        }
    }

    fn dot(&self) -> Option<DotState> {
        match self {
            Self::Connected => Some(DotState::Up),
            Self::Missing => Some(DotState::Down),
            _ => None,
        }
    }
}

/// How many repositories are connected here, under the title of the page.
pub fn facts(workspace: &Workspace) -> String {
    let all = workspace.repos.len();
    let here = workspace.repos.iter().filter(|repo| repo.project_id.is_some()).count();
    let mut there = workspace.repos.iter().map(|repo| repo.elsewhere.as_ref());
    // All of them are at one member: "none is connected here" would sound like something to do.
    let one = there.next().flatten().filter(|first| {
        let same = |there: Option<&Elsewhere>| there.is_some_and(|there| there.member == first.member);
        here == 0 && there.all(same)
    });
    if let Some(one) = one {
        let name = person(&one.name);
        return match all {
            1 => format!("It is on {name}'s computer"),
            all => format!("All {all} are on {name}'s computer"),
        };
    }
    match (here, all) {
        (_, 0) => "No repository yet".into(),
        (0, _) => "None is connected here".into(),
        (1, 1) => "It is connected here".into(),
        (here, all) if here == all => format!("All {all} are connected here"),
        (1, all) => format!("1 of {all} is connected here"),
        (here, all) => format!("{here} of {all} are connected here"),
    }
}

/// Who has a repository: "7 of 10 members have it". A member who left is not counted.
pub fn who_has(workspace: &Workspace, repo: &Repo) -> String {
    let members: Vec<_> = workspace.members.iter().filter(|member| !member.left).collect();
    let have = members.iter().filter(|member| repo.here.contains(&member.id)).count();
    match (have, members.len()) {
        (_, ..=1) if repo.project_id.is_some() => "On your computer only".into(),
        (0, _) => "Nobody has it connected".into(),
        (1, all) => format!("1 of {all} members has it"),
        (have, all) => format!("{have} of {all} members have it"),
    }
}

/// The repositories that lie here in one folder and are not connected: each with its project.
pub fn to_connect(workspace: &Workspace) -> Vec<(String, String)> {
    let one = |repo: &Repo| match here(repo, None) {
        Here::Found(one) => Some((repo.id.clone(), one.project_id)),
        _ => None,
    };
    workspace.repos.iter().filter_map(one).collect()
}

/// The question before a repository goes.
pub fn remove_title(repo: &str, workspace: &str) -> String {
    match workspace.trim() {
        "" => format!("Remove {repo}?"),
        workspace => format!("Remove {repo} from {workspace}?"),
    }
}

/// A repository of a workspace: the ids of both.
type Key = (String, String);

/// The repositories of the workspace that is shown.
pub struct RepositoriesPage {
    state: Entity<AppState>,
    data: Entity<TeamData>,
    /// The repositories whose change is on its way.
    busy: BTreeSet<Key>,
    /// What the engine refused last about a repository.
    refusals: BTreeMap<Key, SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl RepositoriesPage {
    pub fn new(state: Entity<AppState>, data: Entity<TeamData>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.observe(&data, |_, _, cx| cx.notify()),
        ];
        Self {
            state,
            data,
            busy: BTreeSet::new(),
            refusals: BTreeMap::new(),
            _subscriptions: subscriptions,
        }
    }

    /// Changes something of a repository. `project`: a project of this computer stands for it
    /// from now on, or none does; `None`: it goes out of the workspace.
    fn change(&mut self, key: Key, project: Option<Option<String>>, cx: &mut Context<Self>) {
        if !self.busy.insert(key.clone()) {
            return;
        }
        self.refusals.remove(&key);
        cx.notify();
        let (workspace, repo) = key.clone();
        let task = self.state.read(cx).call(cx, move |client| match project {
            Some(project) => calls::connect_repo(client, &workspace, &repo, project.as_deref()),
            None => calls::remove_repo(client, &workspace, &repo),
        });
        let data = self.data.clone();
        cx.spawn(async move |this, cx| {
            let answer = task.await;
            let refused = answer.as_ref().err().map(|error| error.to_string().replace('`', ""));
            data.update(cx, |data, cx| match answer {
                Ok(workspace) => data.took_workspace(workspace, cx),
                Err(_) => data.refresh(cx),
            });
            this.update(cx, |this, cx| {
                this.busy.remove(&key);
                if let Some(why) = refused {
                    this.refusals.insert(key, why.into());
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn choose(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.clone();
        choose_folder(&state, window, cx, move |this: &mut Self, chosen, _, cx| {
            match chosen {
                Ok(project) => this.change(key, Some(Some(project.id)), cx),
                Err(why) => {
                    this.refusals.insert(key, why.replace('`', "").into());
                }
            }
            cx.notify();
        });
    }

    /// The button of a row: what connects the repository here.
    fn connect(&self, here: &Here, key: &Key, cx: &mut Context<Self>) -> Option<AnyElement> {
        let busy = self.busy.contains(key);
        let button = |label: &'static str| {
            Button::new(SharedString::from(format!("team-repo-connect-{}", key.1)))
                .label(label)
                .dense()
                .rounded(theme::RADIUS_BUTTON)
                .loading(busy)
                .disabled(busy)
        };
        let made = match here {
            Here::Connected | Here::Missing => return None,
            Here::Found(one) => {
                let (key, project) = (key.clone(), one.project_id.clone());
                button("Connect")
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.change(key.clone(), Some(Some(project.clone())), cx)),
                    )
                    .into_any_element()
            }
            Here::Several(folders) => {
                let (view, key, folders) = (cx.entity().downgrade(), key.clone(), folders.clone());
                button("Connect")
                    .dropdown_caret(true)
                    .dropdown_menu(move |menu, _, _| {
                        folders.iter().fold(menu, |menu, folder| {
                            let (view, key, project) = (view.clone(), key.clone(), folder.project_id.clone());
                            let item = PopupMenuItem::new(style::tilde(&folder.path));
                            menu.item(item.on_click(move |_, _, cx| {
                                let (key, project) = (key.clone(), project.clone());
                                view.update(cx, |this, cx| this.change(key, Some(Some(project)), cx))
                                    .ok();
                            }))
                        })
                    })
                    .into_any_element()
            }
            Here::There(_) => {
                let key = key.clone();
                button(FOLDER_HERE)
                    .ghost()
                    .on_click(cx.listener(move |this, _, window, cx| this.choose(key.clone(), window, cx)))
                    .into_any_element()
            }
            // The person can say where it is before Argus found it.
            Here::Looking(_) | Here::Nowhere => {
                let key = key.clone();
                button("Choose a folder…")
                    .on_click(cx.listener(move |this, _, window, cx| this.choose(key.clone(), window, cx)))
                    .into_any_element()
            }
        };
        Some(made)
    }

    /// Everything else that can be done with a repository.
    fn menu(&self, workspace: &Workspace, repo: &Repo, key: &Key, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let (view, state, data) = (cx.entity().downgrade(), self.state.clone(), self.data.clone());
        let (key, name, place, p) = (key.clone(), repo.name.clone(), workspace.name.clone(), *p);
        let (project, can_remove) = (repo.project_id.clone(), repo.can_remove);
        parts::icon_button(
            SharedString::from(format!("team-repo-more-{}", repo.id)),
            icons::more(),
            format!("What can be done with {}", repo.name),
        )
        .dropdown_menu(move |menu, _, _| {
            let menu = match &project {
                Some(project) => here_items(menu, &state, project),
                None => menu,
            };
            let rename = Ask::RenameRepo {
                workspace: key.0.clone(),
                repo: key.1.clone(),
            };
            let menu = menu.item(PopupMenuItem::new("Rename…").on_click(page::asks(&data, rename)));
            let menu = match project {
                Some(_) => {
                    let (view, key) = (view.clone(), key.clone());
                    let item = parts::menu_item("Disconnect here", &[DISCONNECT_LINE.into()], &p);
                    menu.item(item.on_click(move |_, _, cx| {
                        let key = key.clone();
                        view.update(cx, |this, cx| this.change(key, Some(None), cx)).ok();
                    }))
                }
                None => menu,
            };
            if !can_remove {
                return menu;
            }
            let (view, key, title) = (view.clone(), key.clone(), remove_title(&name, &place));
            let remove = PopupMenuItem::new("Remove from the workspace…").on_click(move |_, window, cx| {
                let (view, key) = (view.clone(), key.clone());
                Question::new(title.clone())
                    .text(REMOVE_TEXT)
                    .deletes("Remove from the workspace")
                    .ask(window, cx, move |_, cx| {
                        let key = key.clone();
                        view.update(cx, |this, cx| this.change(key, None, cx)).ok();
                    });
            });
            menu.separator().item(remove)
        })
        .into_any_element()
    }

    fn row(&self, workspace: &Workspace, repo: &Repo, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let project = repo
            .project_id
            .as_deref()
            .and_then(|id| self.state.read(cx).project(id).cloned());
        let (here, key) = (here(repo, project.as_ref()), (workspace.id.clone(), repo.id.clone()));
        // Under the name, not under the icon.
        let inset = px(14.) + theme::SM;
        let kind = Some(repo.kind.trim()).filter(|kind| !kind.is_empty());
        let head = h_flex()
            .w_full()
            .min_w_0()
            .h(theme::BUTTON_SMALL)
            .gap(theme::SM)
            .child(icons::folder_tree().size(px(14.)).flex_none().text_color(p.dim))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(theme::MESSAGE)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.ink)
                    .child(repo.name.clone()),
            )
            .children(kind.map(|kind| page::word(kind.to_string(), p)));
        // The folder of this computer, and who has it.
        let folder = repo
            .path
            .as_deref()
            .or(project.as_ref().map(|project| project.root.as_str()));
        // A long path gives way, and who has it stays to be read.
        let who = who_has(workspace, repo);
        let who = match folder {
            Some(_) => format!("· {who}"),
            None => who,
        };
        let line = h_flex()
            .w_full()
            .min_w_0()
            .gap(px(4.))
            .children(folder.map(|folder| {
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .child(style::tilde(folder))
            }))
            .child(page::word(who, p));
        let why = self.refusals.get(&key);
        let acts = workspace.takes_part();
        // A folder that was found here does not say where the agent works until it is connected.
        let there = repo.elsewhere.as_ref().filter(|_| repo.project_id.is_none());
        let there = there.map(|there| {
            div()
                .w_full()
                .pl(inset)
                .text_size(theme::CAPTION)
                .text_color(p.ink)
                .child(core_words::place(there, acts))
        });
        let left = v_flex()
            .w_full()
            .min_w_0()
            .gap(px(2.))
            .child(head)
            .children(there)
            .child(div().w_full().min_w_0().pl(inset).child(line))
            .children(why.map(|why| div().w_full().pl(inset).child(refused(why.clone(), p))));
        let words = here.words();
        let right = h_flex()
            .h(theme::BUTTON_SMALL)
            .gap(theme::SM)
            .children(
                here.dot()
                    .map(|dot| widgets::state_dot(SharedString::from(format!("team-repo-dot-{}", repo.id)), dot, p)),
            )
            .children((!words.is_empty()).then(|| page::word(words, p)))
            .children(acts.then(|| self.connect(&here, &key, cx)).flatten())
            .children(acts.then(|| self.menu(workspace, repo, &key, p, cx)));
        page::list_line(left, Some(right.into_any_element())).into_any_element()
    }

    /// Whether agents of members may work on this computer, and whether they may run commands
    /// here: two switches for the workspace, and the second one only where the first is on.
    fn guests(&self, workspace: &Workspace, p: &Palette, cx: &App) -> Option<AnyElement> {
        let core = workspace.core.as_ref().filter(|_| workspace.takes_part())?;
        let (data, id) = (self.data.clone(), workspace.id.clone());
        let busy = self.data.read(cx).is_busy(&core_key(&id));
        let switch = core_switch(
            "team-repos-core",
            core.open == Some(true),
            (core_words::SWITCH, core_words::MEANS_HERE),
            busy,
            p,
            move |on, _, cx| data.update(cx, |data, cx| data.set_core(&id, *on, cx)),
        );
        let ends = core_words::ends_now(&core.works).map(|ends| dialogs::plain(ends, p));
        let row = |line: gpui::Div| {
            div()
                .w_full()
                .px(theme::LG)
                .py(theme::MD)
                .child(line)
                .into_any_element()
        };
        let mut rows = vec![row(v_flex().w_full().gap(theme::SM).child(switch).children(ends))];
        if let Some(on) = core_words::runs_switch(core) {
            let (data, id) = (self.data.clone(), workspace.id.clone());
            let switch = core_switch(
                "team-repos-core-runs",
                on,
                (core_words::RUNS, core_words::RUNS_MEAN),
                busy,
                p,
                move |on, _, cx| data.update(cx, |data, cx| data.set_core_runs(&id, *on, cx)),
            );
            rows.push(row(v_flex().w_full().child(switch)));
        }
        Some(page::group(Some("Agents of members".into()), rows, "", p))
    }
}

/// The ways from a repository that is connected here to its project.
fn here_items(menu: PopupMenu, state: &Entity<AppState>, project: &str) -> PopupMenu {
    let id = SharedString::from(project.to_string());
    let board = {
        let (state, id) = (state.clone(), id.clone());
        PopupMenuItem::new("Open its board").on_click(move |_, _, cx| {
            state.update(cx, |state, cx| state.select_project(id.clone(), cx));
        })
    };
    let state = state.clone();
    let repository = PopupMenuItem::new("Open the repository").on_click(move |_, _, cx| {
        state.update(cx, |state, cx| {
            state.go(
                |place| {
                    place.choose_project(Some(id.clone()));
                    place.show_repo(place.repo_tab);
                },
                cx,
            );
        })
    });
    menu.item(board).item(repository).separator()
}

impl Render for RepositoriesPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let Some(workspace) = self.data.read(cx).shown_workspace(cx) else {
            return div().size_full().into_any_element();
        };
        let mut actions = Vec::new();
        if workspace.takes_part() {
            let found = to_connect(&workspace);
            // One has its own button in its row.
            if found.len() > 1 {
                let id = workspace.id.clone();
                let label = format!("Connect {}", found.len());
                let busy = found
                    .iter()
                    .any(|(repo, _)| self.busy.contains(&(id.clone(), repo.clone())));
                actions.push(
                    parts::head_button("team-repos-connect")
                        .label(label)
                        .primary()
                        .loading(busy)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            for (repo, project) in found.clone() {
                                this.change((id.clone(), repo), Some(Some(project)), cx);
                            }
                        }))
                        .into_any_element(),
                );
            }
            let ask = Ask::AddRepos {
                workspace: workspace.id.clone(),
            };
            actions.push(
                parts::head_button("team-repos-add")
                    .label("Add…")
                    .on_click(page::asks(&self.data, ask))
                    .into_any_element(),
            );
        }
        let rows = workspace
            .repos
            .iter()
            .map(|repo| self.row(&workspace, repo, &p, cx))
            .collect();
        page::list_page(
            "team-repositories",
            "Repositories",
            facts(&workspace),
            actions,
            core_cards::cards(&self.data, Some(&workspace.id), &p, cx)
                .into_iter()
                .chain([page::group(None, rows, NOTHING, &p)])
                .chain(self.guests(&workspace, &p, cx))
                .collect(),
            &p,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::team::Member;

    fn repo(name: &str, project: Option<&str>, folders: &[&str]) -> Repo {
        Repo {
            id: format!("r_{name}"),
            name: name.into(),
            project_id: project.map(str::to_string),
            candidates: folders
                .iter()
                .map(|folder| Candidate {
                    project_id: format!("p_{folder}"),
                    name: folder.to_string(),
                    path: format!("/srv/{folder}"),
                })
                .collect(),
            ..Default::default()
        }
    }

    fn shop(repos: Vec<Repo>) -> Workspace {
        Workspace {
            repos,
            ..Default::default()
        }
    }

    #[test]
    fn a_repository_says_where_it_is_on_this_computer() {
        assert_eq!(here(&repo("web", Some("p1"), &[]), None), Here::Connected);
        let gone = Project {
            missing: true,
            ..Default::default()
        };
        let missing = here(&repo("web", Some("p1"), &[]), Some(&gone));
        assert_eq!(
            (missing.words(), missing.dot()),
            ("Folder missing".into(), Some(DotState::Down))
        );
        let found = here(&repo("api", None, &["shop-api"]), None);
        assert_eq!((found.words(), found.dot()), ("Found: shop-api".into(), None));
        assert_eq!(
            here(&repo("docs", None, &["docs", "docs-old"]), None).words(),
            "Here in 2 folders"
        );
        assert_eq!(here(&repo("deploy", None, &[]), None).words(), "Not on this computer");
        // Not every project was looked at yet: nobody has to get a second copy.
        let looked_for = Repo {
            looking: true,
            ..repo("shared-lib", None, &[])
        };
        assert_eq!(
            here(&looked_for, None).words(),
            "Argus is looking for shared-lib on this computer."
        );
        let found = Repo {
            looking: true,
            ..repo("shared-lib", None, &["lib"])
        };
        assert_eq!(here(&found, None).words(), "Found: lib");
    }

    #[test]
    fn a_repository_at_another_member_is_not_missing_here() {
        let there = |name: &str, folders: &[&str], at: &str| Repo {
            elsewhere: Some(Elsewhere {
                member: at.to_lowercase(),
                name: at.into(),
                state: "open".into(),
            }),
            ..repo(name, None, folders)
        };
        let bat = here(&there("web", &[], "Bat"), None);
        assert!(matches!(&bat, Here::There(at) if at.name == "Bat"));
        assert_eq!((bat.words().as_str(), bat.dot()), ("", None));
        // It is looked for all the same: nothing waits for that.
        let looked_for = Repo {
            looking: true,
            ..there("web", &[], "Bat")
        };
        assert_eq!(here(&looked_for, None), bat);
        // A folder of this computer was found: one click connects it.
        assert_eq!(here(&there("web", &["web"], "Bat"), None).words(), "Found: web");
        assert_eq!(facts(&shop(vec![there("web", &[], "Bat")])), "It is on Bat's computer");
        assert_eq!(
            facts(&shop(vec![there("web", &[], "Bat"), there("api", &[], "Bat")])),
            "All 2 are on Bat's computer"
        );
        let two = shop(vec![there("web", &[], "Bat"), there("api", &[], "Saraa")]);
        assert_eq!(facts(&two), "None is connected here");
        let some = shop(vec![there("web", &[], "Bat"), repo("api", Some("p1"), &[])]);
        assert_eq!(facts(&some), "1 of 2 is connected here");
    }

    #[test]
    fn only_a_repository_in_one_folder_is_connected_without_asking_which() {
        let shop = shop(vec![
            repo("web", Some("p1"), &["web"]),
            repo("api", None, &["shop-api"]),
            repo("docs", None, &["docs", "docs-old"]),
            repo("deploy", None, &[]),
        ]);
        assert_eq!(to_connect(&shop), [("r_api".to_string(), "p_shop-api".to_string())]);
        assert_eq!(facts(&shop), "1 of 4 is connected here");
    }

    #[test]
    fn how_many_are_connected_here_is_said() {
        let of = |here: usize, all: usize| {
            facts(&shop(
                (0..all).map(|n| repo("web", (n < here).then_some("p1"), &[])).collect(),
            ))
        };
        assert_eq!(of(0, 0), "No repository yet");
        assert_eq!(of(0, 3), "None is connected here");
        assert_eq!(of(2, 3), "2 of 3 are connected here");
        assert_eq!(of(3, 3), "All 3 are connected here");
        assert_eq!(of(1, 1), "It is connected here");
    }

    #[test]
    fn who_has_a_repository_is_counted_without_those_who_left() {
        let member = |id: &str, left: bool| Member {
            id: id.into(),
            left,
            ..Default::default()
        };
        let mut web = repo("web", Some("p1"), &[]);
        web.here = vec!["bat".into(), "saraa".into(), "gone".into()];
        let team = Workspace {
            members: vec![
                member("bat", false),
                member("saraa", false),
                member("tomo", false),
                member("gone", true),
            ],
            ..shop(Vec::new())
        };
        assert_eq!(who_has(&team, &web), "2 of 3 members have it");
        web.here.clear();
        assert_eq!(who_has(&team, &web), "Nobody has it connected");
        web.here = vec!["bat".into()];
        assert_eq!(who_has(&team, &web), "1 of 3 members has it");
        let alone = Workspace {
            members: vec![member("bat", false)],
            ..shop(Vec::new())
        };
        assert_eq!(who_has(&alone, &web), "On your computer only");
    }

    #[test]
    fn the_question_says_which_repository_leaves_what() {
        assert_eq!(remove_title("web", "shop"), "Remove web from shop?");
        assert_eq!(remove_title("web", " "), "Remove web?");
    }
}
