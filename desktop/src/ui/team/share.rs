//! Sharing a branch with the team: which one, and what that means.
//!
//! ```text
//!  Share a branch with cart-demo
//!  Branch   [argus/6-show-the-order-state ▾]
//!  Head 6b2d4f8a · 3 files changed against main
//!  Members who take part can fetch its commits from this computer while it is shared. …
//!  Cancel  Share branch
//! ```
//!
//! The branches are the local ones of the project (`GET projects/<id>`). The number of changed
//! files is known for a branch that is checked out in a worktree without uncommitted changes
//! (`GET projects/<id>/review`); with such changes the dialog says how many files have them and
//! that they are not shared. For every other branch it shows the head and says that the number
//! of changed files shows on the row of the branch once it is shared: the engine counts then.
//! Nothing is offered before "Share branch" is pressed: sharing is the owner's click.

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::dialog::DialogId;
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::skeleton::Skeleton;
use gpui_component::{Disableable as _, WindowExt as _, h_flex, v_flex};

use super::calls;
use super::data::TeamData;
use super::dialogs::{label, plain_refusal, quiet, refused};
use crate::api::projects::{Branch, ProjectDetail, Review, Worktree, project_path, review_path};
use crate::theme::{self, Palette};
use crate::ui::overlay::{self, Width};
use crate::ui::projects::data::get;
use crate::ui::widgets::Tone;

/// What sharing a branch means, in one line.
pub const MEANS: &str = "Members who take part can fetch the commits of this branch from this computer while it is \
                         shared. Nothing is pushed, and changes that are not committed stay here.";

/// A local branch that can be offered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub name: String,
    /// The commit at its tip.
    pub head: String,
    /// The worktree it is checked out in: its path, and how many of its files have changes that
    /// are not committed.
    pub worktree: Option<(String, i64)>,
    /// This computer shares it already.
    pub shared: bool,
}

/// The local branches of a project, as the dialog lists them: those that are not shared yet
/// first, each group in the engine's order. `copies`: the branches of [`copies`], which are
/// not offered.
pub fn choices(branches: &[Branch], worktrees: &[Worktree], shared: &[String], copies: &[String]) -> Vec<Choice> {
    let mut choices: Vec<Choice> = branches
        .iter()
        .filter(|branch| !branch.remote && !branch.name.trim().is_empty())
        .filter(|branch| !copies.contains(&branch.name) || shared.contains(&branch.name))
        .map(|branch| {
            let path = branch.checked_out_in.as_deref().filter(|path| !path.is_empty());
            let worktree = path.map(|path| {
                let dirty = worktrees.iter().find(|w| w.path == path).map_or(0, |w| w.dirty);
                (path.to_string(), dirty)
            });
            Choice {
                name: branch.name.clone(),
                head: branch.tip.clone(),
                worktree,
                shared: shared.contains(&branch.name),
            }
        })
        .collect();
    choices.sort_by_key(|choice| choice.shared);
    choices
}

/// The local branches of the own copies of the workspace's branches: what is committed there
/// goes to every member by itself.
pub fn copies(workspace: &crate::api::team::Workspace) -> Vec<String> {
    let repos = workspace.branches.iter().flat_map(|branch| &branch.repos);
    let copies = repos.flat_map(|repo| [&repo.copy, &repo.agent_copy]).flatten();
    copies.map(|copy| copy.branch.clone()).collect()
}

/// The branch the dialog begins with: the one that is not the default branch and not shared
/// yet; with several, the one the engine lists before the others.
pub fn first_choice(choices: &[Choice], default_branch: &str) -> Option<usize> {
    let open = |choice: &Choice| !choice.shared;
    choices
        .iter()
        .position(|choice| open(choice) && choice.name != default_branch)
        .or_else(|| choices.iter().position(open))
}

/// A commit as the app shows it: its first eight characters.
pub fn short(head: &str) -> &str {
    head.get(..8).unwrap_or(head)
}

/// What is known of the files of a branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Files {
    /// It is checked out nowhere: the engine counts when it is shared.
    Unknown,
    /// The count is asked for.
    Asking,
    /// So many files differ from the branch named.
    Changed(usize, String),
}

/// What the dialog says in the place of a count it cannot have.
pub const COUNT_LATER: &str = "the number of changed files shows on its row once it is shared";

/// The line under the select: the head, and what is known of the files. A count is shown only
/// where it is known; where it is not, the line says where it will be, so nobody waits for a
/// number here.
pub fn facts(choice: &Choice, files: &Files) -> String {
    let head = format!("Head {}", short(&choice.head));
    match files {
        Files::Changed(1, base) => format!("{head} · 1 file changed against {base}"),
        Files::Changed(n, base) => format!("{head} · {n} files changed against {base}"),
        Files::Asking => head,
        Files::Unknown => format!("{head} · {COUNT_LATER}"),
    }
}

/// What is said of changes that no commit has: they are not part of what is shared.
pub fn uncommitted(dirty: i64) -> Option<String> {
    match dirty {
        ..=0 => None,
        1 => Some("1 file of its worktree has changes that are not committed. They are not shared.".into()),
        n => Some(format!(
            "{n} files of its worktree have changes that are not committed. They are not shared."
        )),
    }
}

struct ShareForm {
    data: Entity<TeamData>,
    workspace: String,
    project: String,
    /// The branches, once the engine listed them; why it did not.
    choices: Option<Result<Vec<Choice>, SharedString>>,
    default_branch: String,
    chosen: Option<usize>,
    files: Files,
    sent: bool,
    refusal: Option<SharedString>,
    dialog: Option<DialogId>,
}

/// Opens the dialog that offers a branch to the team of a workspace.
pub fn open(data: &Entity<TeamData>, workspace: &str, window: &mut Window, cx: &mut App) {
    let Some(held) = data.read(cx).workspace(workspace).cloned() else {
        return;
    };
    let title = format!("Share a branch with {}", held.name);
    let mine: Vec<String> = held
        .shared
        .iter()
        .filter(|shared| shared.mine)
        .map(|shared| shared.branch.clone())
        .collect();
    let data = data.clone();
    let form = cx.new(|cx| {
        let mut form = ShareForm {
            data,
            workspace: held.id.clone(),
            project: held.project_id.clone(),
            choices: None,
            default_branch: String::new(),
            chosen: None,
            files: Files::Unknown,
            sent: false,
            refusal: None,
            dialog: None,
        };
        form.load(mine, cx);
        form
    });
    let dialog = overlay::open(title, Width::Form, &form, window, cx);
    form.update(cx, |form, _| form.dialog = Some(dialog));
}

impl ShareForm {
    /// Asks for the branches of the project.
    fn load(&mut self, mine: Vec<String>, cx: &mut Context<Self>) {
        let state = self.data.read(cx).app_state().clone();
        let held = self.data.read(cx).workspace(&self.workspace);
        let copies = held.map(|workspace| copies(workspace)).unwrap_or_default();
        let id = self.project.clone();
        let task = state.read(cx).call(cx, move |client| {
            get::<ProjectDetail>(client, &project_path(&id, false))
        });
        cx.spawn(async move |this, cx| {
            let answer = task.await;
            this.update(cx, |this, cx| {
                match answer {
                    Ok(detail) => {
                        let choices = choices(&detail.branches, &detail.worktrees, &mine, &copies);
                        this.default_branch = detail.project.default_branch.clone().unwrap_or_default();
                        let first = first_choice(&choices, &this.default_branch);
                        this.choices = Some(Ok(choices));
                        this.choose(first, cx);
                    }
                    Err(error) => this.choices = Some(Err(error.to_string().into())),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn chosen(&self) -> Option<&Choice> {
        let choices = self.choices.as_ref()?.as_ref().ok()?;
        choices.get(self.chosen?)
    }

    /// Chooses a branch, and asks how many files it changed where that can be known.
    fn choose(&mut self, at: Option<usize>, cx: &mut Context<Self>) {
        (self.chosen, self.refusal) = (at, None);
        let clean = self
            .chosen()
            .and_then(|choice| choice.worktree.clone())
            .filter(|(_, dirty)| *dirty <= 0);
        let Some((worktree, _)) = clean else {
            self.files = Files::Unknown;
            return cx.notify();
        };
        self.files = Files::Asking;
        cx.notify();
        let state = self.data.read(cx).app_state().clone();
        let (id, default) = (self.project.clone(), self.default_branch.clone());
        let task = state
            .read(cx)
            .call(cx, move |client| get::<Review>(client, &review_path(&id, &worktree)));
        cx.spawn(async move |this, cx| {
            let answer = task.await;
            this.update(cx, |this, cx| {
                // Another branch was chosen meanwhile: this count is not its count.
                if this.chosen != at {
                    return;
                }
                this.files = match answer {
                    Ok(review) => {
                        let base = review.base_ref.clone().filter(|base| !base.is_empty());
                        let base = base.unwrap_or(match default.is_empty() {
                            true => "the default branch".to_string(),
                            false => default,
                        });
                        Files::Changed(review.files.len(), base)
                    }
                    Err(_) => Files::Unknown,
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn share(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(branch) = self.chosen().filter(|choice| !choice.shared).map(|c| c.name.clone()) else {
            return;
        };
        if self.sent {
            return;
        }
        (self.sent, self.refusal) = (true, None);
        cx.notify();
        let state = self.data.read(cx).app_state().clone();
        let (data, id) = (self.data.clone(), self.workspace.clone());
        let task = state
            .read(cx)
            .call(cx, move |client| calls::share(client, &id, &branch));
        cx.spawn_in(window, async move |this, cx| {
            let refused = task.await.err().map(|error| error.to_string());
            data.update(cx, |data, cx| data.refresh(cx));
            let shown = this.update_in(cx, |this, window, cx| {
                match refused.clone() {
                    None => {
                        if let Some(dialog) = this.dialog {
                            window.close_dialog_by_id(dialog, cx);
                        }
                    }
                    Some(why) => {
                        let why = plain_refusal(&why, &[("branch", "The branch")]);
                        (this.sent, this.refusal) = (false, Some(why.into()));
                    }
                }
                cx.notify();
                window.has_active_dialog(cx)
            });
            if let (Some(why), Err(_) | Ok(false)) = (refused, shown) {
                state.update(cx, |s, cx| s.say(why, Tone::Bad, cx));
            }
        })
        .detach();
    }

    fn select(&self, choices: &[Choice], cx: &mut Context<Self>) -> AnyElement {
        let name = self
            .chosen()
            .map_or_else(|| "Choose a branch".to_string(), |choice| choice.name.clone());
        let view = cx.entity().downgrade();
        let (chosen, mono) = (self.chosen, theme::mono(cx));
        let rows: Vec<(String, bool)> = choices.iter().map(|c| (c.name.clone(), c.shared)).collect();
        Button::new("team-share-branch")
            .label(name)
            .dropdown_caret(true)
            .rounded(theme::RADIUS_BUTTON)
            .font_family(mono)
            .disabled(self.sent)
            .dropdown_menu(move |menu, _, _| {
                rows.iter().enumerate().fold(menu, |menu, (at, (name, shared))| {
                    let view = view.clone();
                    let label = match shared {
                        true => format!("{name} · shared already"),
                        false => name.clone(),
                    };
                    menu.item(
                        PopupMenuItem::new(label)
                            .checked(chosen == Some(at))
                            .disabled(*shared)
                            .on_click(move |_, _, cx| {
                                view.update(cx, |this, cx| this.choose(Some(at), cx)).ok();
                            }),
                    )
                })
            })
            .into_any_element()
    }
}

/// The dialog while the branches are asked for.
fn loading(p: &Palette) -> AnyElement {
    v_flex()
        .gap(theme::MD)
        .child(label("Branch", p))
        .child(Skeleton::new().w(px(260.)).h(px(32.)))
        .child(Skeleton::new().w(px(200.)).h(px(12.)))
        .into_any_element()
}

impl Render for ShareForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let cancel = overlay::cancel("team-share-cancel", self.sent).on_click(|_, window, cx| window.close_dialog(cx));
        let choices = match self.choices.clone() {
            None => return overlay::inside(loading(&p), overlay::foot().child(cancel), window),
            Some(Err(why)) => {
                let body = v_flex()
                    .gap(theme::SM)
                    .child(quiet("The branches of this project could not be read.", &p))
                    .child(refused(why, &p));
                return overlay::inside(body, overlay::foot().child(cancel), window);
            }
            Some(Ok(choices)) => choices,
        };
        let chosen = self.chosen().cloned();
        let can = chosen.as_ref().is_some_and(|choice| !choice.shared);
        let none = choices.iter().all(|choice| choice.shared);
        let under: Vec<AnyElement> = match &chosen {
            Some(choice) => {
                let dirty = choice.worktree.as_ref().map_or(0, |(_, dirty)| *dirty);
                let facts = div()
                    .w_full()
                    .text_size(theme::CAPTION)
                    .text_color(p.ink)
                    .font_features(theme::tabular())
                    .child(facts(choice, &self.files))
                    .into_any_element();
                let warn = uncommitted(dirty).map(|text| {
                    div()
                        .w_full()
                        .text_size(theme::CAPTION)
                        .text_color(p.warn)
                        .child(text)
                        .into_any_element()
                });
                std::iter::once(facts).chain(warn).collect()
            }
            None if choices.is_empty() => vec![quiet("This project has no local branch.", &p)],
            None if none => vec![quiet("Every local branch is shared already.", &p)],
            None => Vec::new(),
        };
        let body = v_flex()
            .gap(theme::MD)
            .child(
                v_flex()
                    .w_full()
                    .gap(theme::XS)
                    .child(label("Branch", &p))
                    .child(h_flex().min_w_0().child(self.select(&choices, cx)))
                    .children(under)
                    .children(self.refusal.clone().map(|why| refused(why, &p))),
            )
            .child(quiet(MEANS, &p));
        let foot = overlay::foot().child(cancel).child(
            overlay::button("team-share-ok", "Share branch")
                .primary()
                .loading(self.sent)
                .disabled(!can || self.sent)
                .on_click(cx.listener(|this, _, window, cx| this.share(window, cx))),
        );
        overlay::inside(body, foot, window)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn branch(name: &str, tip: &str, worktree: Option<&str>, remote: bool) -> Branch {
        Branch {
            name: name.into(),
            tip: tip.into(),
            checked_out_in: worktree.map(str::to_string),
            remote,
            ..Default::default()
        }
    }

    fn worktree(path: &str, dirty: i64) -> Worktree {
        Worktree {
            path: path.into(),
            dirty,
            ..Default::default()
        }
    }

    #[test]
    fn the_local_branches_are_offered_and_what_is_shared_comes_last() {
        let branches = [
            branch("main", "3d9e5c1a7b2f4e60", Some("/src/shop"), false),
            branch("argus/7-charge", "7a1c3e5b9d2f4a6c", Some("/wt/shop-7"), false),
            branch("origin/main", "3d9e5c1a7b2f4e60", None, true),
            branch("fix/rounding", "e2b8d4f6a0c13579", None, false),
            branch(" ", "", None, false),
        ];
        let worktrees = [worktree("/src/shop", 0), worktree("/wt/shop-7", 4)];
        let listed = choices(&branches, &worktrees, &["argus/7-charge".to_string()], &[]);
        let names: Vec<&str> = listed.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["main", "fix/rounding", "argus/7-charge"]);
        assert_eq!(listed[0].worktree, Some(("/src/shop".to_string(), 0)));
        assert_eq!(listed[1].worktree, None);
        assert_eq!(listed[2].worktree, Some(("/wt/shop-7".to_string(), 4)));
        assert!(listed[2].shared && !listed[0].shared);
        // It begins with a branch of work, not with the default branch.
        assert_eq!(first_choice(&listed, "main"), Some(1));
        assert_eq!(first_choice(&listed[..1], "main"), Some(0));
        assert_eq!(first_choice(&listed[2..], "main"), None);
        assert_eq!(first_choice(&[], "main"), None);
        // The copies of a branch of the workspace are left out, and nothing else that begins so.
        let shop: crate::api::team::Workspace = serde_json::from_value(serde_json::json!({ "branches": [
            { "name": "fix-login", "repos": [{ "copy": { "branch": "argus/fix-login" }, "agent_copy": null }] },
            { "name": "rounding", "repos": [{ "agent_copy": { "branch": "fix/rounding" } }] },
        ] }))
        .expect("a workspace");
        assert_eq!(copies(&shop), ["argus/fix-login", "fix/rounding"]);
        let listed = choices(&branches, &worktrees, &[], &copies(&shop));
        let names: Vec<&str> = listed.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["main", "argus/7-charge"]);
    }

    #[test]
    fn the_dialog_says_the_head_and_the_files_it_knows() {
        let choice = Choice {
            name: "fix/rounding".into(),
            head: "e2b8d4f6a0c13579b1d3f5a7c9e0b2d4f6a8c0e1".into(),
            worktree: None,
            shared: false,
        };
        // No count can be shown before the branch is shared: the line says where it will be.
        assert_eq!(
            facts(&choice, &Files::Unknown),
            "Head e2b8d4f6 · the number of changed files shows on its row once it is shared"
        );
        assert_eq!(facts(&choice, &Files::Asking), "Head e2b8d4f6");
        assert_eq!(
            facts(&choice, &Files::Changed(3, "main".into())),
            "Head e2b8d4f6 · 3 files changed against main"
        );
        assert_eq!(
            facts(&choice, &Files::Changed(1, "origin/main".into())),
            "Head e2b8d4f6 · 1 file changed against origin/main"
        );
        assert_eq!(short("abc"), "abc");
        assert_eq!(uncommitted(0), None);
        assert!(
            uncommitted(1)
                .unwrap()
                .starts_with("1 file of its worktree has changes")
        );
        assert!(uncommitted(4).unwrap().ends_with("They are not shared."));
        assert!(MEANS.contains("Nothing is pushed"));
    }
}
