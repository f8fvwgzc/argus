//! The dialog that makes a branch of a workspace, in one or several of its repositories.
//!
//! ```text
//!  New branch
//!  Name          [Fix the login                   ]
//!                It is called #fix-the-login.
//!  Repositories  [x] web   [x] api
//!                [x] deployment  starts on Saraa's computer
//!                [ ] docs        nobody online has it
//!  Starts from main, as this computer last fetched it.  Change…
//!                               [Cancel] [Make branch]
//! ```
//!
//! - What is typed is turned into a name git and every computer take ([`slug`]); the dialog shows
//!   it before the branch is made.
//! - A branch begins from the default branch, or from an own local branch: then what is committed
//!   on that one goes to the members, and the dialog says so. The engine fetches nothing for it.
//! - Made from the chat, the name stands in the message box afterwards; made from the page of the
//!   branches, the page of the new one opens.

use std::collections::{BTreeMap, BTreeSet};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::dialog::DialogId;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::{Disableable as _, WindowExt as _, h_flex, v_flex};

use super::branches::words::online_with;
use super::calls;
use super::data::TeamData;
use super::dialogs::{field, plain_refusal, quiet, refused};
use crate::api::projects::{ProjectDetail, project_path};
use crate::api::team::Workspace;
use crate::api::workspace::{Branch, Of};
use crate::state::WorkspacePart;
use crate::theme::{self, Palette};
use crate::ui::overlay::{self, ButtonHeights as _, Width};
use crate::ui::projects::data::get;
use crate::ui::widgets::{Tone, counted};

/// The longest name of a branch.
const LONGEST: usize = 40;

/// What is said when nothing of a name is left.
pub const NO_NAME: &str = "Use letters and digits.";
/// What is said when no computer that is online has one of the repositories.
pub const NOBODY: &str =
    "Nobody online has a repository of this workspace. Connect one of them on this computer first.";
pub const NO_REPOSITORY: &str = "Tick at least one repository.";

/// The name a branch gets from what is typed: small letters and digits, a `-` for a blank and for
/// `/`, and `.`, `_` and `-` inside it. `None` when no letter is left. The engine makes the same
/// of it, so the dialog shows the name before the branch is made.
pub fn slug(typed: &str) -> Option<String> {
    let mut name = String::new();
    for c in typed.trim().chars() {
        let c = match c {
            '/' => '-',
            c if c.is_whitespace() => '-',
            c => c.to_ascii_lowercase(),
        };
        let last = name.chars().next_back();
        let fits = match c {
            'a'..='z' | '0'..='9' => true,
            '_' => last.is_some(),
            // One of them is enough, and git takes no two dots.
            '-' | '.' => last.is_some_and(|last| !matches!(last, '-' | '.')),
            _ => false,
        };
        if fits {
            name.push(c);
        }
    }
    name.truncate(LONGEST);
    loop {
        let short = name.trim_end_matches(['.', '-', '_']);
        // git keeps files of its own under such a name.
        let short = short.strip_suffix(".lock").unwrap_or(short).len();
        if short == name.len() {
            break;
        }
        name.truncate(short);
    }
    name.contains(|c: char| c.is_ascii_lowercase()).then_some(name)
}

/// What is wrong with a name that is typed, and the branch that has it already.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Taken {
    pub text: &'static str,
    /// What the button beside it says: a closed branch is shown, and reopened there.
    pub show: &'static str,
    /// The id of the branch, to open it.
    pub branch: String,
}

/// The branch of the workspace that has this name already.
pub fn taken(workspace: &Workspace, name: &str) -> Option<Taken> {
    let has = |branch: &&Branch| branch.name.eq_ignore_ascii_case(name);
    // An open one first: a closed one may have the same name since before.
    let open = workspace.open_branches().find(has);
    let branch = open.or_else(|| workspace.branches.iter().find(has))?;
    let (text, show) = match branch.is_open() {
        true => ("There is a branch with this name.", "Open it"),
        false => (
            "There is a closed branch with this name. Reopen it or take another name.",
            "Show it",
        ),
    };
    Some(Taken {
        text,
        show,
        branch: branch.id.clone(),
    })
}

/// A repository in the list of the dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub name: String,
    /// The project of this computer that stands for it: the branch begins here, and can begin
    /// from an own branch.
    pub project: Option<String>,
    /// Somebody can begin the branch there now.
    pub can: bool,
    /// Where it begins, or why it cannot.
    pub note: Option<String>,
}

pub fn rows(workspace: &Workspace, listening: bool) -> Vec<Row> {
    let row = |repo: &crate::api::workspace::Repo| {
        let here = repo.project_id.is_some();
        let other = online_with(workspace, &repo.id, listening);
        let note = match (here, other) {
            (true, _) => None,
            (false, Some(member)) => Some(format!("starts on {}'s computer", member.name)),
            (false, None) => Some("nobody online has it".to_string()),
        };
        Row {
            id: repo.id.clone(),
            name: repo.name.clone(),
            project: repo.project_id.clone(),
            can: here || other.is_some(),
            note,
        }
    };
    workspace.repos.iter().map(row).collect()
}

/// The repositories that are ticked at first: those of this computer.
pub fn first_ticks(rows: &[Row]) -> BTreeSet<String> {
    let here = rows.iter().filter(|row| row.project.is_some());
    here.map(|row| row.id.clone()).collect()
}

/// What a branch can begin from in a repository of this computer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Start {
    pub default: String,
    /// The default branch is the one of the remote, as it was fetched last: commits that nobody
    /// pushed are not in it.
    pub remote: bool,
    /// The own local branches, each with how many files of its worktree have changes that are not
    /// committed.
    pub own: Vec<(String, i64)>,
}

/// Reads them from the project. The folders Argus made for branches of the workspace are left
/// out (`copies`): what is in them belongs to those.
pub fn start(detail: &ProjectDetail, copies: &[String]) -> Start {
    let default = detail.project.default_branch.clone().unwrap_or_default();
    let dirty = |path: Option<&String>| {
        let tree = path.and_then(|path| detail.worktrees.iter().find(|tree| tree.path == *path));
        tree.map_or(0, |tree| tree.dirty)
    };
    let own = detail.branches.iter().filter(|branch| {
        !branch.remote && !branch.name.trim().is_empty() && branch.name != default && !copies.contains(&branch.name)
    });
    Start {
        own: own
            .map(|branch| (branch.name.clone(), dirty(branch.checked_out_in.as_ref())))
            .collect(),
        remote: detail
            .project
            .remote_url
            .as_ref()
            .is_some_and(|url| !url.trim().is_empty()),
        default,
    }
}

/// "Starts from main, as this computer last fetched it.", over the repositories that are ticked.
pub fn begins(starts: &[&Start]) -> String {
    let names: BTreeSet<&str> = starts
        .iter()
        .map(|start| start.default.as_str())
        .filter(|name| !name.is_empty())
        .collect();
    let branch = match names.len() {
        1 => names.first().unwrap_or(&""),
        _ => "the default branch",
    };
    match starts.iter().any(|start| start.remote) {
        true => format!("Starts from {branch}, as this computer last fetched it."),
        false => format!("Starts from {branch}."),
    }
}

/// The first of the branches to begin from: the one without a choice.
fn usual(start: &Start) -> String {
    let branch = match start.default.is_empty() {
        true => "the default branch",
        false => &start.default,
    };
    match start.remote {
        true => format!("{branch}, as last fetched"),
        false => branch.to_string(),
    }
}

/// What it means to begin from an own branch.
pub fn from_own(branch: &str, dirty: i64) -> String {
    let goes = format!("What is committed on {branch} goes to the members.");
    match dirty {
        ..=0 => goes,
        n => format!(
            "{goes} The changes in {} are not committed and stay here.",
            counted(n, "file")
        ),
    }
}

struct NewBranchForm {
    data: Entity<TeamData>,
    workspace: String,
    name: Entity<InputState>,
    ticks: BTreeSet<String>,
    /// What is known of the repositories of this computer, by their ids.
    starts: BTreeMap<String, Start>,
    /// "Change…" was pressed: a menu for each repository.
    choosing: bool,
    /// The own branches that were chosen, by the ids of the repositories.
    from: BTreeMap<String, String>,
    sent: bool,
    refusal: Option<SharedString>,
    dialog: Option<DialogId>,
}

/// Asks for the name of the branch and for its repositories; `name`: what was typed already.
pub fn open(data: &Entity<TeamData>, workspace: &str, name: Option<String>, window: &mut Window, cx: &mut App) {
    let held = data.read(cx);
    let Some(shown) = held.workspace(workspace).cloned() else {
        return;
    };
    let rows = rows(&shown, held.listening());
    let data = data.clone();
    let form = cx.new(|cx| {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("fix-login")
                .default_value(name.unwrap_or_default())
        });
        cx.observe(&input, |this: &mut NewBranchForm, _, cx| {
            this.refusal = None;
            cx.notify();
        })
        .detach();
        cx.subscribe_in(
            &input,
            window,
            |this: &mut NewBranchForm, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.make(window, cx);
                }
            },
        )
        .detach();
        cx.observe(&data, |_, _, cx| cx.notify()).detach();
        let mut form = NewBranchForm {
            data,
            workspace: shown.id.clone(),
            name: input,
            ticks: first_ticks(&rows),
            starts: BTreeMap::new(),
            choosing: false,
            from: BTreeMap::new(),
            sent: false,
            refusal: None,
            dialog: None,
        };
        form.load(&shown, &rows, cx);
        form
    });
    let dialog = overlay::open("New branch", Width::Form, &form, window, cx);
    form.update(cx, |form, cx| {
        form.dialog = Some(dialog);
        form.name.update(cx, |input, cx| input.focus(window, cx));
    });
}

impl NewBranchForm {
    /// Asks what the branch can begin from in the repositories of this computer.
    fn load(&mut self, workspace: &Workspace, rows: &[Row], cx: &mut Context<Self>) {
        let copies: Vec<String> = workspace
            .branches
            .iter()
            .flat_map(|branch| &branch.repos)
            .flat_map(|repo| [&repo.copy, &repo.agent_copy])
            .flatten()
            .map(|copy| copy.branch.clone())
            .collect();
        for row in rows {
            let Some(project) = row.project.clone() else { continue };
            let state = self.data.read(cx).app_state().clone();
            let task = state.read(cx).call(cx, move |client| {
                get::<ProjectDetail>(client, &project_path(&project, false))
            });
            let (id, copies) = (row.id.clone(), copies.clone());
            cx.spawn(async move |this, cx| {
                // Without an answer there is no choice, and the branch begins from the default one.
                if let Ok(detail) = task.await {
                    this.update(cx, |this, cx| {
                        this.starts.insert(id, start(&detail, &copies));
                        cx.notify();
                    })
                    .ok();
                }
            })
            .detach();
        }
    }

    /// The workspace as it is now, and its rows.
    fn look(&self, cx: &App) -> Option<(Workspace, Vec<Row>)> {
        let data = self.data.read(cx);
        let workspace = data.workspace(&self.workspace)?.as_ref().clone();
        let rows = rows(&workspace, data.listening());
        Some((workspace, rows))
    }

    /// What would be made now: the name, the repositories, and the own branches they begin from.
    fn wanted(
        &self,
        workspace: &Workspace,
        rows: &[Row],
        cx: &App,
    ) -> Option<(String, Vec<String>, BTreeMap<String, String>)> {
        let name = slug(&self.name.read(cx).value())?;
        let ticked = rows.iter().filter(|row| row.can && self.ticks.contains(&row.id));
        let repos: Vec<String> = ticked.map(|row| row.id.clone()).collect();
        if repos.is_empty() || taken(workspace, &name).is_some() {
            return None;
        }
        let from = self.from.iter().filter(|(repo, _)| repos.contains(repo));
        let from = from.map(|(repo, branch)| (repo.clone(), branch.clone())).collect();
        Some((name, repos, from))
    }

    fn make(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((workspace, rows)) = self.look(cx).filter(|_| !self.sent) else {
            return;
        };
        let Some((name, repos, from)) = self.wanted(&workspace, &rows, cx) else {
            return;
        };
        (self.sent, self.refusal) = (true, None);
        cx.notify();
        let state = self.data.read(cx).app_state().clone();
        let (data, id, called) = (self.data.clone(), self.workspace.clone(), name.clone());
        let task = state
            .read(cx)
            .call(cx, move |client| calls::make_branch(client, &id, &name, &repos, &from));
        cx.spawn_in(window, async move |this, cx| {
            let answer = task.await.map_err(|error| error.to_string());
            let refused = answer.as_ref().err().cloned();
            // Also when the dialog was closed meanwhile: the branch is there.
            match answer {
                Ok(made) => {
                    let workspace = made.workspace.id.clone();
                    data.update(cx, |data, cx| data.took_workspace(made.workspace, cx));
                    let chat = state.read_with(cx, |state, _| state.shows_workspace_part(WorkspacePart::Chat));
                    match chat {
                        true => data.update(cx, |data, cx| data.write(&workspace, format!("#{called} "), cx)),
                        false => state.update(cx, |state, cx| {
                            state.open_branch(&workspace, &made.branch, Of::Together, cx)
                        }),
                    }
                }
                Err(_) => data.update(cx, |data, cx| data.refresh(cx)),
            }
            let shown = this.update_in(cx, |this, window, cx| {
                match refused.clone() {
                    None => {
                        if let Some(dialog) = this.dialog {
                            window.close_dialog_by_id(dialog, cx);
                        }
                    }
                    Some(why) => {
                        let why = plain_refusal(&why, &[("name", "The name"), ("repos", "The repositories")]);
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

    /// What stands under the name: what it becomes, or why it is not taken.
    fn under_name(&self, workspace: &Workspace, p: &Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let typed = self.name.read(cx).value().trim().to_string();
        if typed.is_empty() {
            return None;
        }
        let Some(name) = slug(&typed) else {
            return Some(refused(NO_NAME, p));
        };
        // Once it is sent, the branch with this name is the one that was made.
        if let Some(taken) = taken(workspace, &name).filter(|_| !self.sent) {
            let (state, workspace, dialog) = (
                self.data.read(cx).app_state().clone(),
                workspace.id.clone(),
                self.dialog,
            );
            let show = Button::new("branch-new-show")
                .label(taken.show)
                .dense()
                .rounded(theme::RADIUS_BUTTON)
                .on_click(move |_, window, cx| {
                    if let Some(dialog) = dialog {
                        window.close_dialog_by_id(dialog, cx);
                    }
                    state.update(cx, |state, cx| {
                        state.open_branch(&workspace, &taken.branch, Of::Together, cx);
                    });
                });
            return Some(
                h_flex()
                    .w_full()
                    .gap(theme::SM)
                    .child(div().min_w_0().child(refused(taken.text, p)))
                    .child(div().flex_none().child(show))
                    .into_any_element(),
            );
        }
        (typed != name && typed != format!("#{name}")).then(|| quiet(format!("It is called #{name}."), p))
    }

    fn repositories(&self, rows: &[Row], p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let row = |row: &Row| {
            let id = row.id.clone();
            let tick = Checkbox::new(SharedString::from(format!("branch-new-repo-{id}")))
                .label(row.name.clone())
                .checked(row.can && self.ticks.contains(&id))
                .disabled(!row.can || self.sent)
                .on_click(cx.listener(move |this, tick: &bool, _, cx| {
                    match tick {
                        true => this.ticks.insert(id.clone()),
                        false => this.ticks.remove(&id),
                    };
                    this.refusal = None;
                    cx.notify();
                }));
            h_flex()
                .w_full()
                .min_h(px(20.))
                .gap(theme::MD)
                .child(div().flex_none().child(tick))
                .children(row.note.clone().map(|note| div().min_w_0().child(quiet(note, p))))
        };
        v_flex()
            .w_full()
            .gap(theme::SM)
            .children(rows.iter().map(row).collect::<Vec<_>>())
            .into_any_element()
    }

    /// Where the branch begins: one line, and after "Change…" a menu for each repository of this
    /// computer that has own branches.
    fn beginning(&self, rows: &[Row], p: &Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let ticked = rows.iter().filter(|row| self.ticks.contains(&row.id));
        let known: Vec<(&Row, &Start)> = ticked
            .filter_map(|row| Some((row, self.starts.get(&row.id)?)))
            .collect();
        let starts: Vec<&Start> = known.iter().map(|(_, start)| *start).collect();
        let choice = starts.iter().any(|start| !start.own.is_empty());
        if !self.choosing || !choice {
            let change = Button::new("branch-new-change")
                .label("Change…")
                .ghost()
                .dense()
                .rounded(theme::RADIUS_BUTTON)
                .disabled(self.sent)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.choosing = true;
                    cx.notify();
                }));
            let line = h_flex()
                .w_full()
                .min_h(theme::BUTTON_SMALL)
                .gap(theme::SM)
                .child(div().min_w_0().child(quiet(begins(&starts), p)))
                .when(choice, |line| line.child(div().flex_none().child(change)));
            return vec![line.into_any_element()];
        }
        let mut lines = vec![quiet("Starts from", p)];
        for (row, start) in known.into_iter().filter(|(_, start)| !start.own.is_empty()) {
            lines.push(self.start_menu(row, start, cx));
            let chosen = self.from.get(&row.id);
            let own = chosen.and_then(|chosen| start.own.iter().find(|(name, _)| name == chosen));
            lines.extend(own.map(|(name, dirty)| quiet(from_own(name, *dirty), p)));
        }
        lines
    }

    fn start_menu(&self, row: &Row, start: &Start, cx: &mut Context<Self>) -> AnyElement {
        let usual = usual(start);
        let chosen = self.from.get(&row.id).cloned();
        let label = format!("{}: {}", row.name, chosen.clone().unwrap_or_else(|| usual.clone()));
        let (view, id) = (cx.entity().downgrade(), row.id.clone());
        let own: Vec<String> = start.own.iter().map(|(name, _)| name.clone()).collect();
        let menu = Button::new(SharedString::from(format!("branch-new-from-{id}")))
            .label(label)
            .dropdown_caret(true)
            .rounded(theme::RADIUS_BUTTON)
            .disabled(self.sent)
            .dropdown_menu(move |menu, _, _| {
                let pick = |branch: Option<String>| {
                    let (view, id) = (view.clone(), id.clone());
                    move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                        let (id, branch) = (id.clone(), branch.clone());
                        view.update(cx, |this, cx| {
                            match branch {
                                Some(branch) => this.from.insert(id, branch),
                                None => this.from.remove(&id),
                            };
                            this.refusal = None;
                            cx.notify();
                        })
                        .ok();
                    }
                };
                let first = PopupMenuItem::new(usual.clone())
                    .checked(chosen.is_none())
                    .on_click(pick(None));
                own.iter().fold(menu.item(first).separator(), |menu, name| {
                    let item = PopupMenuItem::new(name.clone()).checked(chosen.as_ref() == Some(name));
                    menu.item(item.on_click(pick(Some(name.clone()))))
                })
            });
        h_flex().w_full().min_w_0().child(menu).into_any_element()
    }
}

impl Render for NewBranchForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let Some((workspace, rows)) = self.look(cx) else {
            return overlay::inside(quiet("This workspace is gone.", &p), overlay::foot(), window);
        };
        let can = self.wanted(&workspace, &rows, cx).is_some();
        let ticked = rows.iter().any(|row| row.can && self.ticks.contains(&row.id));
        let hint = match (rows.iter().any(|row| row.can), ticked) {
            (false, _) => Some(NOBODY),
            (true, false) => Some(NO_REPOSITORY),
            (true, true) => None,
        };
        let name = v_flex()
            .w_full()
            .gap(theme::XS)
            .child(Input::new(&self.name))
            .children(self.under_name(&workspace, &p, cx));
        let body = v_flex()
            .gap(theme::MD)
            .child(field("Name", name, None, &p))
            .child(field("Repositories", self.repositories(&rows, &p, cx), None, &p))
            .children(hint.map(|hint| quiet(hint, &p)))
            .children(ticked.then(|| v_flex().w_full().gap(theme::XS).children(self.beginning(&rows, &p, cx))))
            .children(self.refusal.clone().map(|why| refused(why, &p)));
        let foot = overlay::foot()
            .child(overlay::cancel("branch-new-cancel", self.sent).on_click(|_, window, cx| window.close_dialog(cx)))
            .child(
                overlay::button("branch-new-make", "Make branch")
                    .primary()
                    .loading(self.sent)
                    .disabled(!can || self.sent)
                    .on_click(cx.listener(|this, _, window, cx| this.make(window, cx))),
            );
        overlay::inside(body, foot, window)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn workspace() -> Workspace {
        serde_json::from_value(json!({
            "id": "w_1", "name": "shop", "role": "admin", "me": "fp_bat", "open": true,
            "members": [
                {"id": "fp_bat", "name": "Bat", "me": true, "role": "admin", "state": "online"},
                {"id": "fp_saraa", "name": "Saraa", "role": "participant", "state": "online"},
                {"id": "fp_tomo", "name": "Tomo", "role": "participant", "state": "away"},
            ],
            "repos": [
                {"id": "r_web", "name": "web", "project_id": "p1", "here": ["fp_bat", "fp_saraa"]},
                {"id": "r_deployment", "name": "deployment", "here": ["fp_tomo", "fp_saraa"]},
                {"id": "r_docs", "name": "docs", "here": ["fp_tomo"]},
            ],
            "branches": [
                {"id": "b_1", "name": "fix-login", "state": "closed"},
                {"id": "b_2", "name": "dark-mode", "state": "open"},
            ],
        }))
        .unwrap()
    }

    #[test]
    fn what_is_typed_becomes_a_name_git_takes() {
        let names = [
            ("fix-login", Some("fix-login")),
            ("#fix-login ", Some("fix-login")),
            ("Fix the  Login page!", Some("fix-the-login-page")),
            ("feature/prices", Some("feature-prices")),
            ("v2.1", Some("v2.1")),
            ("snake_case", Some("snake_case")),
            ("_draft_", Some("draft")),
            ("../../etc/passwd", Some("etc-passwd")),
            ("a..b", Some("a.b")),
            ("--force", Some("force")),
            ("name.lock", Some("name")),
            ("name.lock.lock.", Some("name")),
            ("$(rm -rf ~)", Some("rm-rf")),
            ("2026", None),
            ("ログイン", None),
            (" # ", None),
            ("", None),
        ];
        for (typed, name) in names {
            assert_eq!(slug(typed).as_deref(), name, "{typed}");
        }
    }

    #[test]
    fn a_name_has_only_what_every_computer_takes() {
        let typed = [
            "x".repeat(90),
            format!("{}.lock", "x".repeat(35)),
            format!("{}.-.", "y".repeat(39)),
            "Ünï cödé / Ωmega 7 · \u{202e}abc\0\n\t".to_string(),
            "a.-.-.b--..c".to_string(),
        ];
        for typed in typed {
            let name = slug(&typed).unwrap();
            assert!(name.len() <= LONGEST, "{name}");
            assert!(
                name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit()),
                "{name}"
            );
            let fits = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c);
            assert!(name.chars().all(fits), "{name}");
            assert!(
                !name.contains("..") && !name.ends_with('.') && !name.ends_with(".lock"),
                "{name}"
            );
            // What the dialog shows is what is made: the engine finds nothing more to change.
            assert_eq!(slug(&name).as_deref(), Some(name.as_str()));
        }
    }

    #[test]
    fn a_name_that_is_there_leads_to_its_branch() {
        let workspace = workspace();
        let open = taken(&workspace, "dark-mode").unwrap();
        assert_eq!(
            (open.text, open.branch.as_str()),
            ("There is a branch with this name.", "b_2")
        );
        let closed = taken(&workspace, "fix-login").unwrap();
        assert_eq!(closed.branch, "b_1");
        assert!(closed.text.ends_with("Reopen it or take another name."));
        assert_eq!((open.show, closed.show), ("Open it", "Show it"));
        assert_eq!(taken(&workspace, "prices"), None);
    }

    #[test]
    fn a_branch_begins_here_or_on_a_computer_that_is_online() {
        let rows = rows(&workspace(), true);
        let row = |name: &str| rows.iter().find(|row| row.name == name).unwrap();
        assert_eq!((row("web").can, row("web").note.clone()), (true, None));
        assert_eq!(row("deployment").note.as_deref(), Some("starts on Saraa's computer"));
        assert!(row("deployment").can);
        assert_eq!(row("docs").note.as_deref(), Some("nobody online has it"));
        assert!(!row("docs").can);
        assert_eq!(first_ticks(&rows).into_iter().collect::<Vec<_>>(), ["r_web"]);
    }

    #[test]
    fn it_begins_from_the_default_branch_or_from_an_own_one() {
        let detail: ProjectDetail = serde_json::from_value(json!({
            "project": {"id": "p1", "name": "web", "path": "/w", "default_branch": "main", "remote_url": "git@example.invalid:shop/web.git"},
            "worktrees": [{"path": "/w/cart", "name": "cart", "branch": "cart-fixes", "dirty": 2}],
            "branches": [
                {"name": "main"},
                {"name": "cart-fixes", "checked_out_in": "/w/cart"},
                {"name": "argus/dark-mode"},
                {"name": "origin/prices", "remote": true},
                {"name": "prices"},
            ],
        }))
        .unwrap();
        let web = start(&detail, &["argus/dark-mode".to_string()]);
        assert_eq!(web.own, [("cart-fixes".to_string(), 2), ("prices".to_string(), 0)]);
        let of = |default: &str| Start {
            default: default.into(),
            ..Default::default()
        };
        // Nothing is fetched for a new branch, so it says how new the one of the remote is.
        assert_eq!(
            begins(&[&web, &of("main")]),
            "Starts from main, as this computer last fetched it."
        );
        assert_eq!(
            begins(&[&web, &of("trunk")]),
            "Starts from the default branch, as this computer last fetched it."
        );
        assert_eq!(begins(&[&of("main")]), "Starts from main.");
        assert_eq!(begins(&[]), "Starts from the default branch.");
        assert_eq!(usual(&web), "main, as last fetched");
        assert_eq!(usual(&of("")), "the default branch");
        assert_eq!(
            from_own("prices", 0),
            "What is committed on prices goes to the members."
        );
        assert!(from_own("cart-fixes", 2).ends_with("The changes in 2 files are not committed and stay here."));
    }
}
