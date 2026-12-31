//! What somebody changes right now, on a branch in all its repositories or in one worktree: one
//! list of files with the lines of the chosen one ([`DiffPane`]), asked for again while the page is
//! looked at.
//!
//! - Every repository is asked for alone ([`Known`]), and gives the stamp of what it has back: an
//!   answer without changes brings nothing and moves nothing.
//! - The changes of a teammate come from that computer. Until it answered, the engine says so,
//!   and what is known from before is shown.
//! - Nothing is asked for while the page is not on the screen: another page is, or the window is
//!   closed.
//! - The lines of the open file are asked for again with every asking for the files of its
//!   repository ([`Lines`]): the engine answers with its last look, and that one can be from before
//!   the change the list told of. Only one asking for them is on its way.

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Subscription, Task, Window, div, px,
};
use gpui_component::button::Button;
use gpui_component::skeleton::Skeleton;
use gpui_component::{h_flex, v_flex};

use super::calls;
use super::dialogs::plain_refusal;
use super::page::sentence;
use crate::api::projects::Review;
use crate::api::team::unix_of;
use crate::api::workspace::{Changes, Of, Where};
use crate::state::{self, AppState, WorkspacePart};
use crate::theme::{self, Palette};
use crate::ui::overlay::ButtonHeights as _;
use crate::ui::projects::diff_pane::{DiffEvent, DiffPane, Group, split_key};

/// The beat of the page.
const BEAT: Duration = Duration::from_secs(1);
/// After so many beats the same is asked for again; sooner while another computer is asked, later
/// when it failed.
const AGAIN: u64 = 2;
const WAITS: u64 = 1;
const FAILED: u64 = 5;

/// Whose changes are shown, and where they are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub workspace: String,
    pub at: Where,
    pub of: Of,
}

impl Target {
    /// Its page is the place that is shown.
    fn is_open(&self, place: &state::Place) -> bool {
        match &self.at {
            Where::Branch(id) => place.open_branch() == Some(id),
            Where::Worktree(name) => {
                let open = place.open_worktree();
                open.is_some_and(|open| open.name == *name && self.of == Of::Member(open.member.clone()))
            }
        }
    }

    /// The page it is on.
    fn part(&self) -> WorkspacePart {
        match self.at {
            Where::Branch(_) => WorkspacePart::Branches,
            Where::Worktree(_) => WorkspacePart::People,
        }
    }
}

/// What is known of the changes in one repository.
#[derive(Debug, Default)]
struct Place {
    repo: String,
    name: SharedString,
    review: Option<Arc<Review>>,
    /// Goes back to the engine: it answers in full only when it has something else.
    stamp: Option<String>,
    at: Option<i64>,
    /// Another computer was asked and did not answer yet.
    asking: bool,
    /// What is known came along with "asking", from before the page was opened.
    old: bool,
    /// Why nothing newer could be read.
    why: Option<String>,
    /// An answer is on its way.
    asked: bool,
    /// The beat it is asked for next.
    due: u64,
}

/// What is known of the changes of a person, in every repository that is asked for.
#[derive(Debug, Default)]
pub struct Known {
    places: Vec<Place>,
    beat: u64,
}

/// What the page shows of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum View {
    /// There is no repository to ask for.
    Nothing,
    /// No answer yet; `true`: another computer is asked.
    Waits(bool),
    /// None could be read.
    Failed(String),
    Files,
}

impl Known {
    /// The repositories to ask for, each with its name, in the order they are shown. What is known
    /// of one that stays is kept. Returns whether what is shown changes.
    fn follow(&mut self, repos: &[(String, String)]) -> bool {
        let same = self.places.len() == repos.len()
            && self
                .places
                .iter()
                .zip(repos)
                .all(|(place, (repo, name))| place.repo == *repo && place.name.as_ref() == name);
        if same {
            return false;
        }
        let mut known = std::mem::take(&mut self.places);
        let place = |(repo, name): &(String, String)| {
            let kept = known.iter().position(|place| place.repo == *repo);
            let mut place = kept.map(|at| known.swap_remove(at)).unwrap_or_default();
            (place.repo, place.name) = (repo.clone(), name.clone().into());
            place
        };
        self.places = repos.iter().map(place).collect();
        true
    }

    /// The next beat: which repositories are asked for now, each with the stamp of what is held.
    fn beat(&mut self) -> Vec<(String, Option<String>)> {
        self.beat += 1;
        let now = self.beat;
        let due = self.places.iter_mut().filter(|place| !place.asked && place.due <= now);
        due.map(|place| {
            place.asked = true;
            (place.repo.clone(), place.stamp.clone())
        })
        .collect()
    }

    /// Asks for everything with the next beat.
    fn hurry(&mut self) {
        self.places.iter_mut().for_each(|place| place.due = 0);
    }

    /// The lines of a file of `repo` are still to come: it is asked again with the next beat.
    fn soon(&mut self, repo: &str) {
        let next = self.beat + WAITS;
        if let Some(place) = self.places.iter_mut().find(|place| place.repo == repo) {
            place.due = place.due.min(next);
        }
    }

    /// Takes an answer. Returns whether the files are others now.
    fn take(&mut self, repo: &str, answer: Result<Changes, String>) -> bool {
        let now = self.beat;
        let Some(place) = self.places.iter_mut().find(|place| place.repo == repo) else {
            return false;
        };
        place.asked = false;
        let mut found = false;
        let answer = match answer {
            Ok(answer) if answer.failed() => {
                // What the engine still has from before: better than nothing on a page just opened.
                if let Some(review) = answer.review.filter(|_| place.review.is_none()) {
                    (place.review, place.stamp) = (Some(Arc::new(review)), answer.stamp);
                    found = true;
                }
                Err(answer.why.unwrap_or_default())
            }
            other => other,
        };
        let answer = match answer {
            Ok(answer) => answer,
            Err(why) => {
                // What was read before stays, and the page says that it is not the newest.
                let why = plain_refusal(why.trim(), &[]);
                place.why = Some(match why.is_empty() {
                    true => "The changes could not be read.".into(),
                    false => why,
                });
                (place.asking, place.due) = (false, now + FAILED);
                return found;
            }
        };
        (place.asking, place.why) = (answer.is_asking(), None);
        place.due = now + if place.asking { WAITS } else { AGAIN };
        if let Some(at) = answer.at.as_deref().and_then(unix_of) {
            place.at = Some(at);
        }
        let was_old = place.old;
        place.old = place.asking && (was_old || place.review.is_none());
        // The page has to know it: from now on what changes is news.
        let counts = was_old && !place.old;
        if answer.same {
            // Nothing is held that could be the same: ask for all of it.
            if place.review.is_none() {
                (place.stamp, place.due) = (None, now);
                return false;
            }
            return counts;
        }
        let Some(review) = answer.review else { return false };
        // The stamp tells an edit that leaves the numbers of lines as they were.
        let other = place.stamp != answer.stamp || place.review.as_deref() != Some(&review);
        place.stamp = answer.stamp;
        if other {
            place.review = Some(Arc::new(review));
        }
        other || counts
    }

    /// The files of every repository that answered.
    fn groups(&self) -> Vec<Group> {
        let group = |place: &Place| {
            Some(Group {
                key: place.repo.clone(),
                name: place.name.clone(),
                review: place.review.clone()?,
                old: place.old,
            })
        };
        self.places.iter().filter_map(group).collect()
    }

    /// The files are shown when every repository answered, or after the first beat: else those of
    /// a repository that is quicker would stand there alone for a moment, with another file open.
    pub fn view(&self) -> View {
        if self.places.is_empty() {
            return View::Nothing;
        }
        let answered = |place: &Place| place.review.is_some() || place.why.is_some() || place.asking;
        if self.places.iter().any(|place| place.review.is_some()) {
            return match self.beat > 1 || self.places.iter().all(answered) {
                true => View::Files,
                false => View::Waits(false),
            };
        }
        match self
            .places
            .iter()
            .map(|place| place.why.as_ref())
            .collect::<Option<Vec<_>>>()
        {
            Some(whys) => View::Failed(whys[0].clone()),
            None => View::Waits(self.places.iter().any(|place| place.asking)),
        }
    }

    /// The repositories whose files are missing or old while those of others are shown, with why;
    /// none: they are still asked for.
    pub fn late(&self) -> Vec<(SharedString, Option<String>)> {
        if self.view() != View::Files {
            return Vec::new();
        }
        let late = self
            .places
            .iter()
            .filter(|place| place.why.is_some() || place.review.is_none());
        late.map(|place| (place.name.clone(), place.why.clone())).collect()
    }

    /// What stands in the place of the files while no file is known and not every repository
    /// answered: that there are no changes would be said too early. `asking`: what is said while
    /// they are asked.
    pub fn not_known_yet(&self, asking: &str) -> Option<String> {
        let empty = |place: &Place| place.review.as_ref().is_none_or(|review| review.files.is_empty());
        let is_open = |place: &&Place| place.review.is_none() || place.why.is_some() || place.old;
        let open: Vec<&Place> = self.places.iter().filter(is_open).collect();
        if open.is_empty() || !self.places.iter().all(empty) {
            return None;
        }
        // Why it failed, and the way to ask again, stand over the files.
        let failed: Vec<&str> = open
            .iter()
            .filter(|p| p.why.is_some())
            .map(|p| p.name.as_ref())
            .collect();
        Some(match failed.len() == open.len() {
            true => format!("The changes in {} did not load", failed.join(", ")),
            false => asking.to_string(),
        })
    }

    /// Files are listed, and one of these is not among them.
    pub fn lacks_one_of(&self, files: &[String]) -> bool {
        let reviews = self.places.iter().filter_map(|place| place.review.as_ref());
        let listed: Vec<_> = reviews.flat_map(|review| &review.files).collect();
        let is_listed = |name: &String| {
            let mut listed = listed.iter();
            listed.any(|file| file.path == *name || file.old_path.as_ref() == Some(name))
        };
        !listed.is_empty() && !files.iter().all(is_listed)
    }

    /// Since when the oldest of the answers holds.
    pub fn at(&self) -> Option<i64> {
        self.places.iter().filter_map(|place| place.at).min()
    }
}

/// What is said while there are no files to show.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Said {
    /// While nothing was changed: a title and a sentence.
    pub nothing: (String, String),
    /// While another computer is asked: "Asking Saraa's computer…".
    pub asking: String,
    /// In the place of an error, while the only computer that has them is away: a title and a
    /// sentence.
    pub away: Option<(String, String)>,
}

/// The lines of the open file: which are asked for, and which are shown.
#[derive(Debug, Default)]
struct Lines {
    /// The file whose lines are on their way.
    asked: Option<String>,
    /// They were wanted once more in the meantime: the list of files changed.
    again: bool,
    /// The file of the last answer, and the stamp of its lines that are shown; without a stamp
    /// none came.
    held: Option<(String, Option<String>)>,
}

impl Lines {
    /// The pane wants all lines of a file. Returns whether to ask now.
    fn want(&mut self, file: &str) -> bool {
        if self.asked.as_deref() == Some(file) {
            self.again = true;
            return false;
        }
        (self.asked, self.again) = (Some(file.to_string()), false);
        true
    }

    /// The files are looked at again, so the lines of the open one are too. Returns the stamp to
    /// ask with; `None` when nothing is to be asked.
    fn look(&mut self, file: &str) -> Option<Option<String>> {
        let (held, stamp) = self.held.as_ref().filter(|_| self.asked.is_none())?;
        let stamp = (held == file).then(|| stamp.clone())?;
        self.asked = Some(file.to_string());
        Some(stamp)
    }

    /// Takes note of an answer about `file`. `None`: another one is looked at now. Else whether to
    /// ask for all of it at once.
    fn take(&mut self, file: &str, answer: &Result<Changes, String>) -> Option<bool> {
        if self.asked.as_deref() != Some(file) {
            return None;
        }
        self.asked = None;
        match answer {
            Ok(answer) if answer.same => {}
            Ok(answer) if !answer.failed() && answer.diff.is_some() => {
                self.held = Some((file.to_string(), answer.stamp.clone()));
            }
            _ => self.held = Some((file.to_string(), None)),
        }
        Some(std::mem::take(&mut self.again))
    }
}

/// The changes of a person, as they are now.
pub struct ChangesView {
    state: Entity<AppState>,
    target: Option<Target>,
    known: Known,
    said: Said,
    pane: Entity<DiffPane>,
    lines: Lines,
    /// Counts the targets: an answer about the one before is left out.
    round: u64,
    poll: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl ChangesView {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let pane = cx.new(|cx| DiffPane::new(state.clone(), cx).live());
        let subscriptions = vec![
            cx.observe(&state, |this, _, cx| this.watch(cx)),
            cx.subscribe(&pane, |this, _, event: &DiffEvent, cx| {
                let DiffEvent::Wanted(file) = event;
                this.wanted(file.clone(), cx);
            }),
        ];
        Self {
            state,
            target: None,
            known: Known::default(),
            said: Said::default(),
            pane,
            lines: Lines::default(),
            round: 0,
            poll: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn known(&self) -> &Known {
        &self.known
    }

    /// Shows the changes of `target` in these repositories, each with its name. The same target
    /// again changes only what is said and which repositories there are.
    pub fn show(&mut self, target: Target, repos: &[(String, String)], said: Said, cx: &mut Context<Self>) {
        if self.said != said {
            let (title, text) = said.nothing.clone();
            self.pane.update(cx, |pane, _| pane.set_empty(title, text));
            self.said = said;
            cx.notify();
        }
        if self.target.as_ref() != Some(&target) {
            self.target = Some(target);
            self.round += 1;
            self.known = Known::default();
            self.lines = Lines::default();
            self.pane.update(cx, |pane, cx| pane.clear(cx));
            // The first beat is now, not when the one of the target before is over.
            self.poll = None;
        }
        if self.known.follow(repos) {
            self.fill(cx);
        }
        self.watch(cx);
    }

    /// Shows nothing and asks for nothing more: what was shown may not be seen any longer.
    pub fn leave(&mut self, cx: &mut Context<Self>) {
        if self.target.take().is_some() {
            self.round += 1;
            (self.known, self.lines, self.poll) = (Known::default(), Lines::default(), None);
            self.pane.update(cx, |pane, cx| pane.clear(cx));
            cx.notify();
        }
    }

    /// The room the page has for the files and the lines.
    pub fn set_width(&mut self, width: f32, cx: &mut Context<Self>) {
        self.pane.update(cx, |pane, _| pane.set_width(width));
    }

    /// Asks again for what failed.
    pub fn again(&mut self, cx: &mut Context<Self>) {
        self.known.hurry();
        self.beat(cx);
    }

    /// The page of the target is on the screen.
    fn seen(&self, cx: &Context<Self>) -> bool {
        let state = self.state.read(cx);
        let target = self.target.as_ref();
        target.is_some_and(|target| state.shows_workspace_part(target.part()) && target.is_open(&state.place))
    }

    /// Begins to ask when the page comes on the screen, and ends when it goes.
    fn watch(&mut self, cx: &mut Context<Self>) {
        match (self.seen(cx), self.poll.is_some()) {
            (true, false) => {
                self.known.hurry();
                self.poll = Some(cx.spawn(async move |weak, cx| {
                    while weak.update(cx, |this, cx| this.beat(cx)).is_ok() {
                        cx.background_executor().timer(BEAT).await;
                    }
                }));
            }
            (false, true) => self.poll = None,
            _ => {}
        }
    }

    fn beat(&mut self, cx: &mut Context<Self>) {
        let before = self.known.view();
        for (repo, have) in self.known.beat() {
            let open = self.pane.read(cx).read().map(String::from);
            let open = open.filter(|file| split_key(file).is_some_and(|(of, _)| of == repo));
            if let Some(file) = open
                && let Some(held) = self.lines.look(&file)
            {
                self.ask_lines(file, held, cx);
            }
            self.ask(repo, have, cx);
        }
        if self.known.view() != before {
            self.fill(cx);
        }
        // How long ago it was changes with every beat.
        cx.notify();
    }

    fn ask(&mut self, repo: String, have: Option<String>, cx: &mut Context<Self>) {
        let Some(Target { workspace, at, of }) = self.target.clone() else {
            return;
        };
        let (round, asked) = (self.round, repo.clone());
        let task = self.state.read(cx).call(cx, move |client| {
            calls::changes(client, &workspace, &asked, &at, &of, None, have.as_deref())
        });
        cx.spawn(async move |weak, cx| {
            let answer = task.await.map_err(|error| error.to_string());
            weak.update(cx, |this, cx| {
                if this.round == round {
                    let before = this.known.view();
                    if this.known.take(&repo, answer) || this.known.view() != before {
                        this.fill(cx);
                    }
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Hands the files to the pane, which asks for the lines of the chosen one.
    fn fill(&mut self, cx: &mut Context<Self>) {
        let shown = self.known.view() == View::Files;
        let groups = if shown { self.known.groups() } else { Vec::new() };
        if groups.is_empty() {
            return self.pane.update(cx, |pane, cx| pane.clear(cx));
        }
        self.pane.update(cx, |pane, cx| pane.set_groups(groups, cx));
    }

    fn wanted(&mut self, file: String, cx: &mut Context<Self>) {
        if self.lines.want(&file) {
            self.ask_lines(file, None, cx);
        }
    }

    fn ask_lines(&mut self, file: String, have: Option<String>, cx: &mut Context<Self>) {
        let Some(Target { workspace, at, of }) = self.target.clone() else {
            return;
        };
        let Some((repo, path)) = split_key(&file).map(|(repo, path)| (repo.to_string(), path.to_string())) else {
            return;
        };
        let round = self.round;
        let task = self.state.read(cx).call(cx, move |client| {
            calls::changes(client, &workspace, &repo, &at, &of, Some(&path), have.as_deref())
        });
        cx.spawn(async move |weak, cx| {
            let answer = task.await.map_err(|error| error.to_string());
            weak.update(cx, |this, cx| {
                // Another person or another file is looked at.
                if this.round != round {
                    return;
                }
                let Some(again) = this.lines.take(&file, &answer) else {
                    return;
                };
                if let Some((repo, _)) = split_key(&file).filter(|_| answer.as_ref().is_ok_and(Changes::is_asking)) {
                    this.known.soon(repo);
                }
                this.pane.update(cx, |pane, cx| match answer {
                    Ok(answer) if answer.failed() && answer.diff.is_none() => {
                        pane.set_diff_error(&file, plain_refusal(&answer.why.unwrap_or_default(), &[]), cx);
                    }
                    Ok(Changes { diff: Some(diff), .. }) => pane.set_diff(&file, &diff, cx),
                    Ok(_) => {}
                    Err(why) => pane.set_diff_error(&file, plain_refusal(&why, &[]), cx),
                });
                if again && this.pane.read(cx).file() == Some(file.as_str()) && this.seen(cx) {
                    this.wanted(file, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// A small button that asks again.
    fn retry(&self, cx: &mut Context<Self>) -> AnyElement {
        Button::new("team-changes-again")
            .label("Try again")
            .dense()
            .rounded(theme::RADIUS_BUTTON)
            .on_click(cx.listener(|this, _, _, cx| this.again(cx)))
            .into_any_element()
    }

    /// The lines over the files: the repositories whose changes are missing or old.
    fn notes(&self, p: &Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let late = self.known.late();
        let line = |(name, why): (SharedString, Option<String>)| {
            let (text, again) = match why {
                Some(why) => (format!("{name}: {why}"), Some(self.retry(cx))),
                None => (format!("{name}: {}", self.said.asking), None),
            };
            h_flex()
                .w_full()
                .gap(theme::SM)
                .text_size(theme::CAPTION)
                .text_color(p.dim)
                .child(div().min_w_0().child(text))
                .children(again.map(|again| div().flex_none().child(again)))
                .into_any_element()
        };
        late.into_iter().map(line).collect()
    }
}

impl Render for ChangesView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        match self.known.view() {
            View::Nothing => {
                let (title, text) = self.said.nothing.clone();
                sentence(title, text.into(), None, &p)
            }
            View::Waits(true) => sentence(self.said.asking.clone(), SharedString::default(), None, &p),
            View::Waits(false) => v_flex()
                .size_full()
                .gap(theme::SM)
                .children([220., 300., 180.].map(|width| Skeleton::new().w(px(width)).h(px(12.))))
                .into_any_element(),
            View::Failed(why) => match self.said.away.clone() {
                // It is asked again by itself.
                Some((title, text)) => sentence(title, text.into(), None, &p),
                None => sentence("The changes did not load", why.into(), Some(self.retry(cx)), &p),
            },
            View::Files => {
                let notes = self.notes(&p, cx);
                let files = match self.known.not_known_yet(&self.said.asking) {
                    Some(text) => sentence(text, SharedString::default(), None, &p),
                    None => self.pane.clone().into_any_element(),
                };
                v_flex()
                    .size_full()
                    .gap(theme::SM)
                    .children(notes)
                    .child(div().w_full().flex_1().min_h_0().child(files))
                    .into_any_element()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::projects::{FileDiff, ReviewFile};

    fn repos(ids: &[&str]) -> Vec<(String, String)> {
        ids.iter()
            .map(|id| (id.to_string(), id.trim_start_matches("r_").to_string()))
            .collect()
    }

    fn review(additions: i64) -> Review {
        Review {
            files: vec![ReviewFile {
                path: "src/a.rs".into(),
                status: "M".into(),
                additions,
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    fn ready(stamp: &str, additions: i64) -> Result<Changes, String> {
        Ok(Changes {
            state: "ready".into(),
            at: Some("2026-12-30T14:21:03Z".into()),
            stamp: Some(stamp.into()),
            review: Some(review(additions)),
            ..Default::default()
        })
    }

    fn answer(state: &str) -> Result<Changes, String> {
        Ok(Changes {
            state: state.into(),
            why: (state == "failed").then(|| "Saraa's computer is away.".into()),
            ..Default::default()
        })
    }

    fn same() -> Result<Changes, String> {
        Ok(Changes {
            state: "ready".into(),
            same: true,
            stamp: Some("a".into()),
            ..Default::default()
        })
    }

    fn known(ids: &[&str]) -> Known {
        let mut known = Known::default();
        assert!(known.follow(&repos(ids)));
        known
    }

    fn asked(known: &mut Known) -> Vec<(String, Option<String>)> {
        known.beat()
    }

    #[test]
    fn each_repository_is_asked_for_alone_and_again_every_two_beats() {
        let mut known = known(&["r_web", "r_api"]);
        assert_eq!(asked(&mut known), [("r_web".into(), None), ("r_api".into(), None)]);
        assert_eq!(known.view(), View::Waits(false));
        // While an answer is on its way nothing more is asked for, however long it takes.
        assert!(asked(&mut known).is_empty());
        assert!(known.take("r_web", ready("a", 1)));
        assert_eq!((known.view(), known.groups().len()), (View::Files, 1));
        assert_eq!(known.late(), [("api".into(), None)], "the other one is still to come");
        assert!(asked(&mut known).is_empty(), "one beat later");
        // What is held goes back as its stamp.
        assert_eq!(asked(&mut known), [("r_web".into(), Some("a".into()))]);
        // The lines of one of its files are still to come: the next beat, not the one after it.
        known.take("r_web", same());
        known.soon("r_web");
        assert_eq!(asked(&mut known).len(), 1);
    }

    #[test]
    fn the_quicker_repository_waits_a_moment_for_the_others() {
        let mut known = known(&["r_web", "r_api"]);
        asked(&mut known);
        known.take("r_api", ready("a", 1));
        assert_eq!(known.view(), View::Waits(false), "its files would stand there alone");
        known.take("r_web", ready("b", 1));
        assert_eq!(known.view(), View::Files);
        // Not longer than a beat, and not for another computer.
        let mut known = self::known(&["r_web", "r_api"]);
        asked(&mut known);
        known.take("r_api", ready("a", 1));
        asked(&mut known);
        assert_eq!(known.view(), View::Files);
        let mut known = self::known(&["r_web", "r_api"]);
        asked(&mut known);
        known.take("r_api", ready("a", 1));
        known.take("r_web", answer("asking"));
        assert_eq!(known.view(), View::Files);
    }

    #[test]
    fn nobody_is_said_to_have_no_changes_before_every_repository_answered() {
        const ASKING: &str = "Asking Saraa's computer…";
        let none = |stamp: &str, state: &str| {
            Ok(Changes {
                state: state.into(),
                review: Some(Review::default()),
                ..ready(stamp, 0).unwrap()
            })
        };
        let mut known = known(&["r_web", "r_api"]);
        asked(&mut known);
        known.take("r_api", none("a", "ready"));
        known.take("r_web", answer("asking"));
        assert_eq!(known.view(), View::Files);
        assert_eq!(known.not_known_yet(ASKING).as_deref(), Some(ASKING));
        // It could not be read: that is no answer either.
        known.take("r_web", answer("failed"));
        assert_eq!(
            known.not_known_yet(ASKING).as_deref(),
            Some("The changes in web did not load")
        );
        // What it had before the page was opened is not what it has now.
        known.take("r_web", none("b", "asking"));
        assert_eq!(known.not_known_yet(ASKING).as_deref(), Some(ASKING));
        known.take("r_web", none("b", "ready"));
        assert_eq!(known.not_known_yet(ASKING), None, "both said that there are none");
        // A file that is known is shown, whatever the other repository says.
        known.take("r_api", ready("c", 1));
        known.take("r_web", answer("failed"));
        assert_eq!(known.not_known_yet(ASKING), None);
    }

    #[test]
    fn a_file_that_is_counted_and_not_listed_is_noticed() {
        let names = |names: &[&str]| -> Vec<String> { names.iter().map(|name| name.to_string()).collect() };
        let mut known = known(&["r_web"]);
        asked(&mut known);
        // Nothing is listed: the page has a sentence of its own for that.
        assert!(!known.lacks_one_of(&names(&["notes.md"])));
        known.take("r_web", ready("a", 1));
        let listed = known.groups()[0].review.files[0].path.clone();
        assert!(!known.lacks_one_of(&names(&[&listed])));
        assert!(
            !known.lacks_one_of(&[]),
            "what was committed is not counted, and is listed"
        );
        assert!(known.lacks_one_of(&names(&[&listed, "notes.md"])));
    }

    #[test]
    fn an_answer_without_changes_moves_nothing() {
        let mut known = known(&["r_web"]);
        asked(&mut known);
        assert!(known.take("r_web", ready("a", 1)));
        assert!(!known.take("r_web", same()));
        // An engine that answers all of it again says nothing new either.
        assert!(!known.take("r_web", ready("a", 1)));
        assert_eq!(known.groups()[0].review.files[0].additions, 1);
        // Another text with as many lines: the stamp says it.
        assert!(known.take("r_web", ready("b", 1)));
        assert!(known.at().is_some());
        // "The same" of something that is not held: all of it is asked for.
        let mut known = self::known(&["r_web"]);
        known.places[0].stamp = Some("a".into());
        assert!(!known.take("r_web", same()));
        assert_eq!(known.beat()[0].1, None);
    }

    #[test]
    fn another_computer_is_asked_again_soon_and_what_was_known_stays() {
        let mut known = known(&["r_web"]);
        asked(&mut known);
        assert!(!known.take("r_web", answer("asking")));
        assert_eq!(known.view(), View::Waits(true));
        assert_eq!(asked(&mut known).len(), 1, "with the next beat");
        // The answer of before comes along with "asking".
        let mut before = ready("a", 1).unwrap();
        before.state = "asking".into();
        assert!(known.take("r_web", Ok(before)));
        assert_eq!(known.view(), View::Files);
    }

    #[test]
    fn what_was_known_before_the_page_was_opened_is_no_news() {
        let mut before = ready("a", 1).unwrap();
        before.state = "asking".into();
        let mut known = known(&["r_web"]);
        asked(&mut known);
        known.take("r_web", Ok(before.clone()));
        assert!(known.groups()[0].old);
        // The computer answers that nothing changed: from now on a change is news.
        assert!(known.take("r_web", same()));
        assert!(!known.groups()[0].old);
        // Later it is asked again: what stands there was seen here.
        known.take("r_web", Ok(before.clone()));
        assert!(!known.groups()[0].old);
        // It answers with other files.
        let mut known = self::known(&["r_web"]);
        asked(&mut known);
        known.take("r_web", Ok(before));
        assert!(known.take("r_web", ready("b", 2)) && !known.groups()[0].old);
        // A first answer that is ready is what the person sees first.
        let mut known = self::known(&["r_web"]);
        asked(&mut known);
        known.take("r_web", ready("a", 1));
        assert!(!known.groups()[0].old);
    }

    #[test]
    fn what_the_engine_still_has_is_shown_when_the_other_computer_is_away() {
        let mut known = known(&["r_web"]);
        asked(&mut known);
        let failed = Changes {
            why: Some("The connection to Saraa was lost.".into()),
            ..ready("a", 1).unwrap()
        };
        let failed = |additions| {
            Ok(Changes {
                state: "failed".into(),
                review: Some(review(additions)),
                ..failed.clone()
            })
        };
        assert!(known.take("r_web", failed(1)), "the page was empty before");
        assert_eq!(known.view(), View::Files);
        assert_eq!(known.groups()[0].review.files[0].additions, 1);
        // The page says that it is not the newest, and since when is not claimed.
        let why = Some("The connection to Saraa was lost.".to_string());
        assert_eq!(known.late(), [("web".into(), why)]);
        assert_eq!(known.at(), None);
        // What the page has already is not older than that.
        assert!(!known.take("r_web", failed(2)));
        assert_eq!(known.groups()[0].review.files[0].additions, 1);
        known.take("r_web", ready("b", 3));
        assert_eq!(known.groups()[0].review.files[0].additions, 3);
        assert_eq!(known.late(), []);
    }

    #[test]
    fn what_was_read_stays_when_the_next_answer_fails() {
        let mut known = known(&["r_web", "r_api"]);
        asked(&mut known);
        known.take("r_web", ready("a", 1));
        known.take("r_api", answer("failed"));
        assert_eq!(known.late(), [("api".into(), Some("Saraa's computer is away.".into()))]);
        known.take("r_web", Err("the engine does not answer".into()));
        assert_eq!(known.view(), View::Files, "the files of before are still there");
        assert_eq!(known.late().len(), 2);
        // Not asked for with every beat, but at once when a person wants it.
        assert!(asked(&mut known).is_empty() && asked(&mut known).is_empty());
        known.hurry();
        assert_eq!(asked(&mut known).len(), 2);
        // It works again: nothing is said about it any more.
        known.take("r_api", ready("b", 2));
        known.take("r_web", same());
        assert!(known.late().is_empty());

        let mut known = self::known(&["r_web"]);
        asked(&mut known);
        known.take("r_web", Err(" ".into()));
        assert_eq!(known.view(), View::Failed("The changes could not be read.".into()));
    }

    fn lines(stamp: &str) -> Result<Changes, String> {
        Ok(Changes {
            state: "ready".into(),
            stamp: Some(stamp.into()),
            diff: Some(FileDiff::default()),
            ..Default::default()
        })
    }

    #[test]
    fn the_lines_of_the_open_file_are_looked_at_again_with_its_files() {
        let mut held = Lines::default();
        assert_eq!(held.look("r_web/a.rs"), None, "nobody wanted them yet");
        assert!(held.want("r_web/a.rs"));
        assert_eq!(held.look("r_web/a.rs"), None, "they are on their way");
        // The engine gives its last look, from before the change that the list told of.
        assert_eq!(held.take("r_web/a.rs", &lines("old")), Some(false));
        assert_eq!(held.look("r_web/a.rs"), Some(Some("old".into())));
        assert_eq!(held.take("r_web/a.rs", &lines("new")), Some(false));
        assert_eq!(held.look("r_web/a.rs"), Some(Some("new".into())));
        assert_eq!(held.take("r_web/a.rs", &same()), Some(false));
        assert_eq!(held.look("r_web/a.rs"), Some(Some("new".into())), "they are still held");
        // A newer list came while they were on their way.
        assert!(!held.want("r_web/a.rs"));
        assert_eq!(held.take("r_web/a.rs", &same()), Some(true));
    }

    #[test]
    fn lines_that_did_not_come_are_asked_for_in_full_and_another_file_goes_first() {
        let mut held = Lines::default();
        held.want("r_web/a.rs");
        for answer in [answer("failed"), answer("asking"), Err("no".into())] {
            assert_eq!(held.take("r_web/a.rs", &answer), Some(false));
            assert_eq!(held.look("r_web/a.rs"), Some(None));
        }
        assert!(held.want("r_web/b.rs"));
        assert_eq!(
            held.take("r_web/a.rs", &lines("a")),
            None,
            "it is not looked at any more"
        );
        assert_eq!(held.take("r_web/b.rs", &lines("b")), Some(false));
        assert_eq!(held.look("r_web/a.rs"), None, "the pane wants them itself");
        // Back to the first one: its lines are not there any more, so it is asked for in full.
        assert!(held.want("r_web/a.rs"));
    }

    #[test]
    fn a_repository_that_comes_later_does_not_take_the_others_away() {
        let mut known = known(&["r_web"]);
        asked(&mut known);
        known.take("r_web", ready("a", 1));
        assert!(!known.follow(&repos(&["r_web"])), "nothing is another");
        assert!(known.follow(&repos(&["r_api", "r_web"])));
        assert_eq!(known.groups().len(), 1);
        assert_eq!(
            known.places[1].stamp.as_deref(),
            Some("a"),
            "it is not asked for in full again"
        );
        // An answer about one that is gone is left out.
        assert!(known.follow(&repos(&["r_api"])));
        assert!(!known.take("r_web", ready("b", 2)));
        assert_eq!(known.view(), View::Waits(false));
        assert!(known.follow(&[]));
        assert_eq!(known.view(), View::Nothing);
    }
}
