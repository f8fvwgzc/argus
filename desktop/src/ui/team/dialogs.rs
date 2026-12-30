//! What the team asks in a dialog. A page only names what it wants ([`Ask`]) and calls
//! [`open`]; every dialog of the team is opened here and goes through `overlay.rs`.
//!
//! | Ask | Dialog | Width |
//! |---|---|---|
//! | `NewWorkspace` | a name, the own name and the repositories (`new_form.rs`) | form |
//! | `Join` | the link, the code and a name; then it waits for the admin (`join_form.rs`) | form |
//! | `Admit` | who asks, the fingerprint to compare, and the role (`forms.rs`) | form |
//! | `Rename` | another name for a workspace (`forms.rs`) | form |
//! | `Invite` | the link and the code to pass on, shown once (`invite.rs`) | form |
//! | `MyAgent` | what the own agent may do when somebody asks (`agent_form.rs`) | form |
//! | `ShareBranch` | which branch to offer (`share.rs`) | form |
//! | `NewBranch` | its name and its repositories (`new_branch.rs`) | form |
//! | `PullRequest` | its title, its text and its repositories (`pull.rs`) | wide |
//! | `OpenWorktree`, `Leave`, removing a member, a new identity | a question | small |
//! | `LinkSettings` | no dialog: Settings > Team link | |
//!
//! Each form shows that it waits, puts what the engine refuses under the field it is about in
//! the engine's words, keeps what was typed, and closes with Escape. No dialog starts work of a
//! model, and none stands in the way of a run.

use gpui::{AnyElement, App, Entity, IntoElement, ParentElement as _, SharedString, Styled as _, Window, div};
use gpui_component::{h_flex, v_flex};

use super::data::TeamData;
use super::{agent_form, forms, invite, join_form, new_branch, new_form, pull, repo_form, share};
use crate::api::team;
use crate::state::SettingsPage;
use crate::theme::{self, Palette};
use crate::ui::overlay::Question;

/// What a teammate's code means for this computer: said before a shared branch is opened.
pub const TEAMMATE_CODE: &str = "This is a teammate's code. Running its tests runs that code on your computer.";
/// What leaving means, for every member.
pub const LEAVE_TEXT: &str = "Your teammates no longer see this computer, and this app no longer shows the workspace. \
                              Your copies of its branches stay in their folders.";
/// How a member who left comes back. Not said to the admin: nobody can invite the admin back.
pub const LEAVE_BACK: &str = "To come back you need an invite.";
/// What leaving means for the admin, after [`LEAVE_TEXT`]: nobody else becomes the admin.
pub const LEAVE_ADMIN: &str = "You are its admin: then nobody can be let in or removed any more, and that cannot be \
                               changed back. The others go on with the chat and the branches.";
/// What a new identity means.
pub const RESET_TEXT: &str = "This computer gets a new fingerprint and leaves every workspace. You have to join \
                              again, with a new invite or with one that is still open. Teammates who are not connected now are not told: \
                              ask the admin to remove the old entry of this computer.";

/// What a page wants to ask.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// A new workspace; `project`: the one whose repository is ticked in the form.
    NewWorkspace { project: Option<SharedString> },
    /// The link and the code somebody passed on.
    Join,
    /// Another name for a workspace (the admin).
    Rename { workspace: String },
    /// Shows the link and the code of a workspace to pass on (the admin).
    Invite { workspace: String },
    /// What the own agent may do in a workspace when somebody asks it.
    MyAgent { workspace: String },
    /// Repositories of this computer that come into a workspace.
    AddRepos { workspace: String },
    /// Another name for a repository of a workspace.
    RenameRepo { workspace: String, repo: String },
    /// Which branch to offer to the team.
    ShareBranch { workspace: String },
    /// A branch of the workspace, in one or several of its repositories; `name`: what was typed
    /// for it already.
    NewBranch { workspace: String, name: Option<String> },
    /// A pull request from a branch of the workspace.
    PullRequest { workspace: String, branch: String },
    /// Lets somebody in: the fingerprint to compare, and the role.
    Admit { join: String },
    /// A fetched branch of a teammate in a worktree of its own.
    OpenWorktree {
        workspace: String,
        shared: String,
        branch: String,
    },
    /// The page of Settings with the switch, the port and the address of the link.
    LinkSettings,
    /// Leaves a workspace.
    Leave { workspace: String, name: String },
}

/// Opens what was asked for.
pub fn open(ask: Ask, data: &Entity<TeamData>, window: &mut Window, cx: &mut App) {
    match ask {
        Ask::NewWorkspace { project } => new_form::open(data, project, window, cx),
        Ask::Join => join_form::open(data, window, cx),
        Ask::Admit { join } => forms::open_admit(data, &join, window, cx),
        Ask::Rename { workspace } => forms::open_rename(data, &workspace, window, cx),
        Ask::Invite { workspace } => invite::open(data, &workspace, window, cx),
        Ask::MyAgent { workspace } => agent_form::open(data, &workspace, window, cx),
        Ask::AddRepos { workspace } => repo_form::open(data, &workspace, window, cx),
        Ask::RenameRepo { workspace, repo } => forms::open_rename_repo(data, &workspace, &repo, window, cx),
        Ask::ShareBranch { workspace } => share::open(data, &workspace, window, cx),
        Ask::NewBranch { workspace, name } => new_branch::open(data, &workspace, name, window, cx),
        Ask::PullRequest { workspace, branch } => pull::open(data, &workspace, &branch, window, cx),
        Ask::OpenWorktree {
            workspace,
            shared,
            branch,
        } => {
            let data = data.clone();
            Question::new("Open this branch in a worktree?")
                .text(TEAMMATE_CODE)
                .path(branch)
                .ok("Open")
                .ask(window, cx, move |_, cx| {
                    data.update(cx, |data, cx| data.open(&workspace, &shared, cx));
                });
        }
        Ask::LinkSettings => {
            let state = data.read(cx).app_state().clone();
            state.update(cx, |state, cx| state.select_settings(SettingsPage::Team, cx));
        }
        Ask::Leave { workspace, name } => {
            let row = data.read(cx).row(&workspace);
            let admin = row.is_some_and(|row| row.role == team::ADMIN);
            let data = data.clone();
            Question::new("Leave this workspace?")
                .about(name)
                .text(leave_text(admin))
                .deletes("Leave workspace")
                .ask(window, cx, move |_, cx| {
                    data.update(cx, |data, cx| data.leave(&workspace, cx));
                });
        }
    }
}

/// What the question before leaving says.
pub fn leave_text(admin: bool) -> String {
    match admin {
        true => format!("{LEAVE_TEXT} {LEAVE_ADMIN}"),
        false => format!("{LEAVE_TEXT} {LEAVE_BACK}"),
    }
}

/// Asks before this computer gets a new identity. `then` runs after "Reset identity".
pub fn ask_reset(window: &mut Window, cx: &mut App, then: impl Fn(&mut Window, &mut App) + 'static) {
    Question::new("Reset the identity of this computer?")
        .text(RESET_TEXT)
        .deletes("Reset identity")
        .ask(window, cx, then);
}

// ------------------------------------------------------------------------------------------
// Parts of a form
// ------------------------------------------------------------------------------------------

/// A field under its name, with what the engine refused under it.
pub(super) fn field(
    name: &'static str,
    control: impl IntoElement,
    refusal: Option<SharedString>,
    p: &Palette,
) -> AnyElement {
    v_flex()
        .w_full()
        .gap(theme::XS)
        .child(label(name, p))
        .child(control)
        .children(refusal.map(|why| refused(why, p)))
        .into_any_element()
}

/// The name of a field.
pub(super) fn label(name: &'static str, p: &Palette) -> AnyElement {
    div()
        .text_size(theme::CAPTION)
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(p.dim)
        .child(name)
        .into_any_element()
}

/// What the engine refused, or what failed.
pub(super) fn refused(why: impl Into<SharedString>, p: &Palette) -> AnyElement {
    div()
        .w_full()
        .text_size(theme::CAPTION)
        .text_color(p.bad)
        .child(why.into())
        .into_any_element()
}

/// A quiet sentence.
pub(super) fn quiet(text: impl Into<SharedString>, p: &Palette) -> AnyElement {
    div()
        .w_full()
        .text_size(theme::CAPTION)
        .text_color(p.dim)
        .child(text.into())
        .into_any_element()
}

/// A sentence the reader should not miss, in the colour of the main text.
pub(super) fn plain(text: impl Into<SharedString>, p: &Palette) -> AnyElement {
    div()
        .w_full()
        .text_size(theme::CAPTION)
        .text_color(p.ink)
        .child(text.into())
        .into_any_element()
}

/// A notice inside a form: something to know before the button is pressed.
pub(super) fn notice(text: impl Into<SharedString>, p: &Palette) -> AnyElement {
    div()
        .w_full()
        .px(theme::MD)
        .py(theme::SM)
        .rounded(theme::RADIUS_ROW)
        .border_1()
        .border_color(p.hairline)
        .bg(p.muted)
        .text_size(theme::CAPTION)
        .text_color(p.ink)
        .child(text.into())
        .into_any_element()
}

/// Text to read letter by letter or to copy, in the font of code on a soft ground; `right`:
/// what stands beside it (a button that copies).
pub(super) fn mono_box(text: impl IntoElement, right: Option<AnyElement>, p: &Palette, cx: &App) -> AnyElement {
    h_flex()
        .w_full()
        .min_w_0()
        .gap(theme::SM)
        .px(theme::MD)
        .py(theme::SM)
        .rounded(theme::RADIUS_ROW)
        .border_1()
        .border_color(p.hairline)
        .bg(p.ink_alpha(0.04))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .font_family(theme::mono(cx))
                .text_size(theme::MONO)
                .text_color(p.ink)
                .child(text),
        )
        .children(right.map(|right| div().flex_none().child(right)))
        .into_any_element()
}

/// A whole fingerprint to compare, in two lines of eight groups.
pub(super) fn fingerprint_box(fingerprint: &str, p: &Palette, cx: &App) -> AnyElement {
    let lines = super::words::fingerprint_lines(fingerprint);
    let lines = v_flex()
        .gap(theme::XS)
        .children(lines.into_iter().map(|line| div().child(line)));
    mono_box(lines, None, p, cx)
}

/// A refusal of the engine in the words of a form: `names` gives each of its field names the
/// name the form has for it, and the code marks go.
pub(super) fn plain_refusal(refusal: &str, names: &[(&str, &str)]) -> String {
    let named = names.iter().find(|(key, _)| {
        refusal
            .strip_prefix('`')
            .is_some_and(|rest| rest.starts_with(&format!("{key}`")))
    });
    let text = match named {
        Some((key, name)) => refusal.replacen(&format!("`{key}`"), name, 1),
        None => refusal.to_string(),
    };
    text.replace('`', "")
}

/// The field of the engine a refusal begins with: `` `name` is empty `` gives `name`.
pub(super) fn refused_field(refusal: &str) -> Option<&str> {
    let rest = refusal.strip_prefix('`')?;
    rest.split_once('`').map(|(key, _)| key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_names_its_field_in_the_words_of_the_form() {
        let names = [("name", "The name"), ("code", "The code")];
        assert_eq!(refused_field("`name` is empty"), Some("name"));
        assert_eq!(
            refused_field("`project_id`: this project has a workspace already"),
            Some("project_id")
        );
        assert_eq!(refused_field("the team link is off"), None);
        assert_eq!(plain_refusal("`name` is empty", &names), "The name is empty");
        assert_eq!(
            plain_refusal("`code` has 6 letters and digits", &names),
            "The code has 6 letters and digits"
        );
        // A field the form has no name for loses only its marks.
        assert_eq!(
            plain_refusal("`link` is not an invite", &names),
            "link is not an invite"
        );
        assert_eq!(plain_refusal("the team link is off", &names), "the team link is off");
    }

    #[test]
    fn the_questions_say_what_goes() {
        assert!(TEAMMATE_CODE.starts_with("This is a teammate's code."));
        assert!(TEAMMATE_CODE.contains("runs that code on your computer"));
        assert!(RESET_TEXT.contains("leaves every workspace"));
        // An invite for the whole team is good for a second time: nobody has to ask for another.
        assert!(RESET_TEXT.contains("You have to join again, with a new invite or with one that is still open."));
        assert_eq!(leave_text(false), format!("{LEAVE_TEXT} {LEAVE_BACK}"));
        assert!(LEAVE_TEXT.contains("Your copies of its branches stay in their folders."));
        assert!(leave_text(false).ends_with("To come back you need an invite."));
        // The admin's leaving is for good: no invite brings anybody back. The others go on.
        assert!(leave_text(true).ends_with(LEAVE_ADMIN));
        assert!(!leave_text(true).contains("invite."));
        assert!(leave_text(true).contains("nobody can be let in or removed any more"));
        assert!(leave_text(true).contains("The others go on with the chat and the branches."));
    }
}
