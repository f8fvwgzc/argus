//! The repository an issue will be worked on in, while it has no worktree yet: what the rows of
//! its page say, and the card that says what is missing, with a button for each way out of it.
//!
//! The engine looks at the folder each time it is asked, so a repository that the user makes in
//! a terminal is seen here with the next poll ([`Places::answered`] says so).

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _, PathPromptOptions,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::{Disableable as _, Sizable as _, h_flex, v_flex};

use super::issue::IssueView;
use crate::api::ApiError;
use crate::api::board::{self, InnerRepository, Issue, WorkPlace};
use crate::theme::{self, Palette};
use crate::ui::projects::data::Fetch;
use crate::ui::projects::style;
use crate::ui::widgets;

/// How long an engine that does not know the call is not asked again.
/// It may be updated while the page is open.
const RETRY: Duration = Duration::from_secs(15);

/// What the engine said of the issue whose page is open.
#[derive(Debug, Default)]
pub struct Places {
    issue: String,
    known: Option<Arc<WorkPlace>>,
    hash: u64,
    asking: bool,
    lacking: Option<Instant>,
}

/// What an answer brought.
#[derive(Debug, PartialEq, Eq)]
pub enum News {
    Nothing,
    Changed,
    /// Work can start now, and could not before: where.
    Found(String),
}

impl Places {
    /// What is known of an issue; `None`: nothing yet, or the engine cannot say.
    pub fn of(&self, issue: &str) -> Option<&Arc<WorkPlace>> {
        self.known.as_ref().filter(|_| self.issue == issue)
    }

    /// Whether to ask about `issue` now: the hash of the answer that is known.
    pub fn next(&mut self, issue: &str, now: Instant) -> Option<u64> {
        if self.issue != issue {
            (self.issue, self.known, self.hash, self.asking) = (issue.to_string(), None, 0, false);
        }
        if self.asking || self.lacking.is_some_and(|at| now.duration_since(at) < RETRY) {
            return None;
        }
        self.asking = true;
        Some(self.hash)
    }

    pub fn answered(&mut self, issue: &str, answer: Result<Fetch<WorkPlace>, ApiError>, now: Instant) -> News {
        // The page of another issue was opened meanwhile.
        if self.issue != issue {
            return News::Nothing;
        }
        self.asking = false;
        match answer {
            Ok(Fetch::Changed(place, hash)) => {
                let missed = self.known.as_ref().is_some_and(|old| needs(old).is_some());
                let found = repository(&place).filter(|_| missed && needs(&place).is_none());
                (self.known, self.hash, self.lacking) = (Some(place), hash, None);
                found.map_or(News::Changed, News::Found)
            }
            Ok(Fetch::Unchanged) => News::Nothing,
            Err(error) if error.is_missing_endpoint() => {
                self.lacking = Some(now);
                self.hash = 0;
                match self.known.take() {
                    Some(_) => News::Changed,
                    None => News::Nothing,
                }
            }
            // The engine is gone or the issue is: the board's own poll says so.
            Err(_) => News::Nothing,
        }
    }
}

/// The repository of the folder that the work takes by itself.
fn taken(place: &WorkPlace) -> Option<&InnerRepository> {
    let named = place.inside.iter().find(|one| one.name == place.takes);
    named.filter(|_| !place.takes.is_empty())
}

/// The folder of the repository the work will be done in; `None`: there is none yet.
pub(super) fn folder(place: &WorkPlace) -> Option<&str> {
    match (place.state.as_str(), taken(place)) {
        ("ready", _) => place.root.as_deref(),
        ("folder", Some(one)) => Some(&one.root),
        _ => None,
    }
}

/// The repository the work will be done in, with its branch: "~/src/shop, on main".
fn repository(place: &WorkPlace) -> Option<String> {
    let root = style::tilde(folder(place)?);
    let on = taken(place).map_or(&place.on, |one| &one.on);
    Some(match on.is_empty() {
        true => root,
        false => format!("{root}, on {on}"),
    })
}

/// What is missing so that work can start, and the way out that is a click.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Needs {
    pub title: &'static str,
    pub text: String,
    /// The repositories to choose from.
    pub inside: Vec<InnerRepository>,
    /// The words of the button that sets the folder up.
    pub set_up: Option<&'static str>,
}

/// What is missing so that the work on an issue can start; `None`: nothing.
pub(super) fn needs(place: &WorkPlace) -> Option<Needs> {
    let root = place.root.as_deref().map(style::tilde);
    let set_up = |words: &'static str| place.set_up.then_some(words);
    let why_not = match place.why.is_empty() || place.set_up {
        true => String::new(),
        false => format!(" Argus cannot do it in this one: {}.", place.why.trim_end_matches('.')),
    };
    let needs = |title, text, set_up| Needs {
        title,
        text,
        inside: Vec::new(),
        set_up,
    };
    Some(match place.state.as_str() {
        "folder" if taken(place).is_some() => return None,
        "folder" if !place.inside.is_empty() => Needs {
            title: "Which repository is this issue for?",
            text: format!(
                "{} holds {}. The work is done in the one you choose.",
                root.unwrap_or_default(),
                match place.inside.len() {
                    1 => "a repository".to_string(),
                    n => format!("{n} repositories"),
                }
            ),
            inside: place.inside.clone(),
            set_up: None,
        },
        "folder" => needs(
            "This project has no git repository yet",
            format!(
                "The work is done on a branch of its own, so your files stay as they are. \
                 For that it needs a repository.{why_not}"
            ),
            set_up("Make this folder a repository"),
        ),
        "empty" => needs(
            "The repository has no commit yet",
            format!("The work is done on a branch of its own, and a branch starts from a commit.{why_not}"),
            set_up("Make the first commit"),
        ),
        "gone" if place.alone => Needs {
            title: "The repository of this issue is gone",
            text: match place.inside.is_empty() {
                true => "Its folder is not there any more. Choose where it is now.",
                false => "Its folder is not there any more. If it has another name now, choose it here.",
            }
            .into(),
            inside: place.inside.clone(),
            set_up: None,
        },
        "gone" => needs(
            "The folder of this project is gone",
            match root {
                Some(root) => format!("{root} is not there any more. Choose where the files are now."),
                None => "Choose where its files are now.".into(),
            },
            None,
        ),
        "shut" => needs(
            "This folder cannot be worked in",
            format!("{}.", widgets::readable_error(&place.why).trim_end_matches('.')),
            None,
        ),
        _ => return None,
    })
}

/// Whether the page of an issue says what `place` is. Work that has begun goes on in its
/// worktree, and all that can be missing then is the folder of its repository.
pub(super) fn tells(place: &WorkPlace, has_worktree: bool) -> bool {
    !has_worktree || place.state == "gone"
}

/// Whether a folder that is chosen is taken for the whole project, with all its issues, and not
/// only for this one: its own has no repository that could be the right one for the others.
pub(super) fn for_all(place: &WorkPlace) -> bool {
    match place.state.as_str() {
        _ if place.alone => false,
        "ready" => false,
        "folder" => place.inside.len() < 2,
        _ => true,
    }
}

/// A row of the page: what is true, and a word about it in a quieter colour.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Says {
    /// A path or a branch.
    pub name: String,
    pub more: String,
}

/// The row "Repository".
pub(super) fn repository_row(place: &WorkPlace) -> Says {
    let says = |name: String, more: &str| Says {
        name,
        more: more.to_string(),
    };
    let root = place.root.as_deref().map(style::tilde).unwrap_or_default();
    let on = |on: &str| match on.is_empty() {
        true => String::new(),
        false => format!("on {on}"),
    };
    match (place.state.as_str(), taken(place)) {
        ("ready", _) => says(root, &on(&place.on)),
        ("folder", Some(one)) => says(style::tilde(&one.root), &on(&one.on)),
        ("folder", None) if !place.inside.is_empty() => says(String::new(), "Not chosen yet"),
        ("folder", None) => says(String::new(), "None yet"),
        ("empty", _) => says(root, "no commit yet"),
        ("gone", _) => says(String::new(), "Its folder is gone"),
        _ => says(root, ""),
    }
}

/// The row "Branch" of an issue that has none yet.
pub(super) fn branch_row(place: &WorkPlace) -> Says {
    let more = match (place.branch.is_empty(), place.from.is_empty()) {
        _ if place.state == "empty" => "Made once there is a commit",
        _ if needs(place).is_some() => "Made once there is a repository",
        (true, _) => "Made when work starts",
        (false, true) => "made when work starts",
        (false, false) => {
            return Says {
                name: place.branch.clone(),
                more: format!("from {}, made when work starts", place.from),
            };
        }
    };
    Says {
        name: place.branch.clone(),
        more: more.into(),
    }
}

impl IssueView {
    /// The card over the bar that starts the work, as long as there is no repository for it.
    pub(super) fn ground_card(&self, issue: &Issue, p: &Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        if issue.is_running() || !issue.is_open() {
            return None;
        }
        let data = self.data.read(cx);
        let place = data.work_place(issue)?;
        let (needs, for_all) = (needs(place)?, for_all(place));
        let busy = data.is_placing(&issue.id);
        let take = |id: SharedString, root: String, cx: &mut Context<Self>| {
            Button::new(id)
                .label("Use")
                .small()
                .rounded(theme::RADIUS_BUTTON)
                .disabled(busy)
                .on_click(cx.listener(move |this, _, _, cx| this.take_place(board::use_body(&root), cx)))
        };
        let inside = (!needs.inside.is_empty()).then(|| {
            let rows: Vec<AnyElement> =
                needs
                    .inside
                    .iter()
                    .map(|one| {
                        let button = take(format!("issue-place-{}", one.name).into(), one.root.clone(), cx);
                        h_flex()
                            .w_full()
                            .min_h(px(34.))
                            .gap(theme::SM)
                            .text_size(theme::CAPTION)
                            .child(div().min_w_0().truncate().text_color(p.ink).child(one.name.clone()))
                            .child(div().flex_1().min_w_0().truncate().text_color(p.dim).child(
                                match one.on.is_empty() {
                                    true => String::new(),
                                    false => format!("on {}", one.on),
                                },
                            ))
                            .child(button)
                            .into_any_element()
                    })
                    .collect();
            v_flex()
                .id("issue-places")
                .w_full()
                .max_h(px(170.))
                .overflow_y_scroll()
                .children(rows)
        });
        let set_up = needs.set_up.map(|words| {
            Button::new("issue-place-init")
                .label(words)
                .small()
                // One button of the page calls: "Make plan" does while there is no plan.
                .when(!issue.tasks.is_empty() || !issue.plan.is_empty(), |b| b.primary())
                .rounded(theme::RADIUS_BUTTON)
                .loading(busy)
                .disabled(busy)
                .on_click(cx.listener(|this, _, _, cx| this.take_place(board::init_body(), cx)))
        });
        let card = v_flex()
            .id("issue-ground")
            .w_full()
            .px(theme::LG)
            .py(theme::MD)
            .gap(theme::SM)
            .rounded(theme::RADIUS_CARD)
            .border_1()
            .border_color(p.hairline)
            .bg(p.surface)
            .child(
                div()
                    .text_size(theme::BODY)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.ink)
                    .child(needs.title),
            )
            .child(div().text_size(theme::CAPTION).text_color(p.dim).child(needs.text))
            .children(inside)
            .child(
                h_flex()
                    .w_full()
                    .pt(theme::XS)
                    .gap(theme::SM)
                    .children(set_up)
                    .child(self.other_place(issue, for_all, busy, cx)),
            );
        Some(card.into_any_element())
    }

    /// The button that offers the repositories Argus knows, and every other folder. `for_all`:
    /// see [`for_all`].
    fn other_place(&self, issue: &Issue, for_all: bool, busy: bool, cx: &mut Context<Self>) -> AnyElement {
        let (label, head) = match for_all {
            true => ("Choose a repository", "All issues of this project go to"),
            false => ("Another repository", "Work on this issue in"),
        };
        let projects = self.state.read(cx).projects_sorted().into_iter();
        let projects: Vec<(String, String)> = projects
            .filter(|p| !p.missing && p.key_kind == "git" && p.id != issue.works_in())
            .map(|p| (p.name.clone(), p.root.clone()))
            .collect();
        let view = cx.entity();
        Button::new("issue-place-other")
            .label(label)
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .dropdown_caret(true)
            .disabled(busy)
            .dropdown_menu(move |menu, _, _| {
                let menu = menu.scrollable(true).max_h(px(320.)).label(head);
                let menu = projects.iter().fold(menu, |menu, (name, root)| {
                    let (view, root) = (view.clone(), root.clone());
                    menu.item(PopupMenuItem::new(name.clone()).on_click(move |_, _, cx| {
                        view.update(cx, |this, cx| this.take_place(board::use_body(&root), cx));
                    }))
                });
                let menu = if projects.is_empty() { menu } else { menu.separator() };
                let view = view.clone();
                menu.item(
                    PopupMenuItem::new("Another folder…")
                        .on_click(move |_, _, cx| view.update(cx, |this, cx| this.choose_place(cx))),
                )
            })
            .into_any_element()
    }

    /// Sends what was clicked for the issue that is open.
    fn take_place(&mut self, body: serde_json::Value, cx: &mut Context<Self>) {
        let Some(id) = self.issue(cx).map(|issue| issue.id.clone()) else {
            return;
        };
        self.data.update(cx, |data, cx| data.take_place(&id, body, cx));
    }

    /// Asks for a folder and takes it for the issue that is open now.
    pub(super) fn choose_place(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.issue(cx).map(|issue| issue.id.clone()) else {
            return;
        };
        let asked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn(async move |this, cx| {
            let answer = asked.await;
            this.update(cx, |this, cx| {
                this.data.update(cx, |data, cx| match answer {
                    Ok(Ok(Some(folders))) => {
                        if let Some(folder) = folders.first().map(|folder| Path::new(folder).to_string_lossy()) {
                            data.take_place(&id, board::use_body(&folder), cx);
                        }
                    }
                    Ok(Err(error)) => data.say(error.to_string(), cx),
                    // Cancelled, or the dialog is gone without an answer.
                    Ok(Ok(None)) | Err(_) => {}
                });
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(state: &str, inside: &[&str], takes: &str) -> WorkPlace {
        let one = |name: &&str| InnerRepository {
            name: name.to_string(),
            root: format!("/work/notes/{name}"),
            on: "main".into(),
        };
        WorkPlace {
            state: state.into(),
            root: Some("/work/notes".into()),
            on: if state == "ready" { "main".into() } else { String::new() },
            inside: inside.iter().map(one).collect(),
            takes: takes.into(),
            set_up: inside.is_empty() && matches!(state, "folder" | "empty"),
            ..Default::default()
        }
    }

    fn says(name: &str, more: &str) -> Says {
        Says {
            name: name.into(),
            more: more.into(),
        }
    }

    #[test]
    fn a_repository_that_is_clear_needs_nobody() {
        let mut ready = place("ready", &[], "");
        (ready.branch, ready.from) = ("argus/3-sort".into(), "main".into());
        assert_eq!(needs(&ready), None);
        assert_eq!(repository_row(&ready), says("/work/notes", "on main"));
        assert_eq!(
            branch_row(&ready),
            says("argus/3-sort", "from main, made when work starts")
        );
        let inner = place("folder", &["shop"], "shop");
        assert_eq!(needs(&inner), None);
        assert_eq!(repository_row(&inner), says("/work/notes/shop", "on main"));
        // What an engine of another version may send.
        let unknown = place("moved", &[], "");
        assert_eq!(
            (needs(&unknown), branch_row(&unknown).more.as_str()),
            (None, "Made when work starts")
        );
    }

    #[test]
    fn what_is_missing_is_said_with_a_way_out() {
        let plain = place("folder", &[], "");
        let card = needs(&plain).unwrap();
        assert_eq!(card.title, "This project has no git repository yet");
        assert_eq!(card.set_up, Some("Make this folder a repository"));
        assert!(!card.text.contains("cannot"), "{}", card.text);
        assert_eq!(repository_row(&plain), says("", "None yet"));
        assert_eq!(branch_row(&plain), says("", "Made once there is a repository"));

        let home = WorkPlace {
            set_up: false,
            why: "this is your home folder".into(),
            ..plain
        };
        let card = needs(&home).unwrap();
        assert_eq!(card.set_up, None);
        assert!(
            card.text
                .ends_with("Argus cannot do it in this one: this is your home folder."),
            "{}",
            card.text
        );

        let several = needs(&place("folder", &["api", "web"], "")).unwrap();
        assert!(
            several.text.starts_with("/work/notes holds 2 repositories."),
            "{}",
            several.text
        );
        assert_eq!((several.inside.len(), several.set_up), (2, None));

        let empty = needs(&place("empty", &[], "")).unwrap();
        assert_eq!(empty.set_up, Some("Make the first commit"));
        assert_eq!(
            branch_row(&place("empty", &[], "")),
            says("", "Made once there is a commit")
        );
        for state in ["gone", "shut"] {
            assert_eq!(needs(&place(state, &[], "")).unwrap().set_up, None);
        }
    }

    #[test]
    fn a_folder_that_is_chosen_is_for_all_issues_unless_others_have_one_here() {
        for state in ["folder", "empty", "gone", "shut"] {
            assert!(for_all(&place(state, &[], "")), "{state}");
        }
        assert!(for_all(&place("folder", &["shop"], "shop")));
        assert!(!for_all(&place("folder", &["api", "web"], "")));
        assert!(!for_all(&place("ready", &[], "")));
    }

    #[test]
    fn a_repository_with_another_name_can_be_chosen_again() {
        let lost = WorkPlace {
            root: None,
            alone: true,
            ..place("gone", &["server", "web"], "")
        };
        assert!(tells(&lost, true) && !for_all(&lost));
        let card = needs(&lost).unwrap();
        assert_eq!(card.title, "The repository of this issue is gone");
        assert!(
            card.text.ends_with("If it has another name now, choose it here."),
            "{}",
            card.text
        );
        assert_eq!((card.inside.len(), card.set_up), (2, None));
        assert_eq!(folder(&lost), None);
        let nowhere = needs(&WorkPlace {
            inside: Vec::new(),
            ..lost
        })
        .unwrap();
        assert!(nowhere.text.ends_with("Choose where it is now."), "{}", nowhere.text);
    }

    #[test]
    fn work_that_has_begun_needs_only_the_folder_of_its_repository() {
        for state in ["ready", "folder", "empty", "gone", "shut"] {
            assert!(tells(&place(state, &[], ""), false), "{state}");
            assert_eq!(tells(&place(state, &[], ""), true), state == "gone", "{state}");
        }
    }

    #[test]
    fn a_repository_that_comes_while_the_page_is_open_is_news() {
        let (mut places, now) = (Places::default(), Instant::now());
        let changed = |place: WorkPlace, hash| Ok(Fetch::Changed(Arc::new(place), hash));
        assert_eq!(places.next("i1", now), Some(0));
        assert_eq!(places.next("i1", now), None, "one question at a time");
        let answer = changed(place("folder", &[], ""), 7);
        assert_eq!(places.answered("i1", answer, now), News::Changed);
        assert_eq!(places.next("i1", now), Some(7));
        let answer = changed(place("ready", &[], ""), 8);
        assert_eq!(
            places.answered("i1", answer, now),
            News::Found("/work/notes, on main".into())
        );
        // It was there when the page was opened: no news.
        assert_eq!(places.next("i2", now), Some(0));
        assert!(places.of("i1").is_none());
        assert_eq!(
            places.answered("i1", changed(place("folder", &[], ""), 9), now),
            News::Nothing
        );
        assert_eq!(
            places.answered("i2", changed(place("ready", &[], ""), 8), now),
            News::Changed
        );

        let missing = ApiError::Status {
            status: 400,
            message: "no such endpoint".into(),
        };
        assert_eq!(places.next("i2", now), Some(8));
        assert_eq!(places.answered("i2", Err(missing), now), News::Changed);
        assert!(places.of("i2").is_none());
        assert_eq!(places.next("i2", now), None, "an older engine is left alone");
        assert_eq!(places.next("i2", now + RETRY), Some(0));
    }
}
