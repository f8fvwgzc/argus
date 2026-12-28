//! The floating panel of an issue that is worked on: what the issue is, beside its conversation.
//!
//! It lies at the right of the page, [`WIDTH`] wide and [`EDGE`] from the edges, over the
//! conversation. From the top: the title, the facts (status, service, branch, worktree,
//! contexts), the text (folded), the tasks with their tick boxes, and the group "Then": Changes,
//! Flame graph, Pull request, Review (`then.rs` has their words).
//!
//! - **Folded** it is a small tab with the count of the tasks. In a window narrower than
//!   [`WIDE`] it starts folded and lies over the conversation when it is opened; from that width
//!   on it starts open and the conversation keeps [`ROOM`] for it. The user's click wins until
//!   another issue is opened.
//! - **The message box is never under it.** Where the open panel lies over the conversation,
//!   the foot of the page (the message box and the line over it) ends [`EDGE`] left of the
//!   panel ([`foot_room`]): Stop, Ask, Make plan and Continue work can always be clicked.
//! - **It slides in** from below, once, when the work starts while the page is open.
//! - **Nothing is sent from here.** The rows of "Then" lead to the pages where a commit, a push,
//!   a pull request or a review is made; "Ask Codex to fix …" only fills the message box.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Animation, AnimationExt as _, AnyElement, AppContext as _, Context, Div, FontWeight, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Pixels, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, div, px, relative,
};
use gpui_component::input::Input;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, h_flex, v_flex};

use super::issue::IssueView;
use super::stages::{self, Stage};
use super::{place, plan, then};
use crate::api::board::{After, Issue};
use crate::api::reviewer::{ReviewDetail, review_path};
use crate::state::{ProjectPart, RepoTab};
use crate::theme::{self, Palette};
use crate::ui::projects::data::get;
use crate::ui::widgets::{self, Tone};
use crate::ui::{composer, icons, parts};

/// The width of the panel.
pub const WIDTH: Pixels = px(300.);
/// Its distance from the edges of the page.
pub const EDGE: Pixels = px(16.);
/// The room the conversation keeps at its right for the open panel: the panel and its distance
/// from the edge. The inset of the conversation itself is the gap between the two.
pub const ROOM: Pixels = px(316.);
/// From this width of the window on, the panel starts open and the conversation keeps room for
/// it: where the list column gives way too.
pub const WIDE: f32 = theme::LIST_GIVES_WAY;
/// How far below its place the panel begins to slide in.
const SLIDE: f32 = 40.;
/// The width of the names of the facts.
const LABELS: f32 = 64.;

/// The panel is open: as the user chose, else as the width of the window says.
pub fn is_open(choice: Option<bool>, window: f32) -> bool {
    choice.unwrap_or(window >= WIDE)
}

/// The conversation keeps room for the panel: it is open, and the window is wide. In a narrow
/// window the open panel lies over the conversation.
pub fn keeps_room(open: bool, window: f32) -> bool {
    open && window >= WIDE
}

/// The room the foot of the conversation (the message box, and the line over it that says what
/// the model does) keeps at its right, besides its own inset: none when the panel is folded,
/// and none in a wide window, where the whole conversation keeps [`ROOM`]. Where the open panel
/// lies over the conversation, the foot ends [`EDGE`] left of it: the buttons of the box are
/// never under the panel.
pub fn foot_room(open: bool, window: f32) -> Pixels {
    if open && !keeps_room(open, window) {
        ROOM + EDGE - parts::PAGE_INSET
    } else {
        px(0.)
    }
}

/// The panel slides in: the work of the issue has just started, on the page that showed it as
/// planned. `had`: whether the issue had a worktree when the page last looked; `None` when it
/// has just been opened, and an issue that is opened in its work shows the panel at once.
pub fn slides_in(had: Option<bool>, has: bool) -> bool {
    had == Some(false) && has
}

/// What the folded tab says: the count of the tasks, or what it opens.
pub fn tab_label(tasks: (usize, usize)) -> String {
    plan::count(tasks).unwrap_or_else(|| "Issue".into())
}

/// A row of the group "Then": what it is, what is known of it, and a mark when it is the next
/// thing to look at.
fn then_row(id: &'static str, icon: Icon, name: &'static str, line: String, next: bool, p: &Palette) -> Stateful<Div> {
    let hover = p.list_hover;
    h_flex()
        .id(id)
        .w_full()
        .items_start()
        .gap(theme::SM)
        .px(theme::SM)
        .py(theme::ICON_GAP)
        .rounded(theme::RADIUS_ROW)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(
            div()
                .flex_none()
                .pt(px(1.))
                .text_color(if next { p.accent } else { p.dim })
                .child(icon.size(px(14.))),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(1.))
                .child(
                    div()
                        .text_size(theme::CAPTION)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.ink)
                        .child(name),
                )
                .child(
                    div()
                        .w_full()
                        .text_size(theme::LABEL)
                        .text_color(p.dim)
                        .font_features(theme::tabular())
                        .child(line),
                ),
        )
        .child(
            div()
                .flex_none()
                .pt(px(3.))
                .text_color(p.dim)
                .child(icons::dense::chevron_right().size(px(11.))),
        )
}

/// A few words that are clicked, under a row of "Then".
fn link(id: &'static str, text: &'static str, p: &Palette) -> Stateful<Div> {
    let hover = p.accent_hover;
    div()
        .id(id)
        .flex_none()
        .text_size(theme::LABEL)
        .text_color(p.accent)
        .cursor_pointer()
        .hover(move |s| s.text_color(hover))
        .child(text)
}

/// What stands under a row of "Then", in line with its words.
fn under_row() -> Div {
    v_flex().w_full().pl(px(30.)).pr(theme::SM).pb(theme::XS).gap(theme::XS)
}

/// The name of a part of the panel.
fn part(name: impl Into<SharedString>, p: &Palette) -> Div {
    div()
        .text_size(theme::CAPTION)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.ink)
        .child(name.into())
}

impl IssueView {
    /// Puts a text into the message box, under what is written there, and the cursor behind it.
    /// Nothing is sent.
    fn put_in_box(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let written = composer::text(&self.message, cx);
        let text = match written.is_empty() {
            true => text,
            false => format!("{written}\n\n{text}"),
        };
        composer::put(&self.message, text, window, cx);
        // What the links write asks for changes: Enter sends it as work.
        self.for_work = true;
        self.message.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// "Ask Codex to fix the conflicts": the base and the files, into the message box.
    fn fill_conflicts(&mut self, after: &After, window: &mut Window, cx: &mut Context<Self>) {
        let Some(conflicts) = after.conflicts.as_ref().filter(|c| !c.files.is_empty()) else {
            return;
        };
        self.put_in_box(then::conflicts_text(&after.base, &conflicts.files), window, cx);
    }

    /// "Ask Codex to fix the findings": reads the review and puts its findings, each with file
    /// and line, into the message box.
    fn fill_findings(&mut self, review: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (client, path) = (self.state.read(cx).client(), review_path(review));
        let asked = cx.background_spawn(async move { get::<ReviewDetail>(&client, &path) });
        let issue = self.shown.clone();
        self.filling = Some(cx.spawn_in(window, async move |this, cx| {
            let answer = asked.await;
            this.update_in(cx, |this, window, cx| {
                this.filling = None;
                if this.shown != issue {
                    return;
                }
                let said = match answer.map(|detail| then::findings_text(&detail.review.findings)) {
                    Ok(Some(text)) => return this.put_in_box(text, window, cx),
                    Ok(None) => ("Every finding of this review was dismissed.".to_string(), Tone::Neutral),
                    Err(error) => (error.to_string(), Tone::Bad),
                };
                this.state.update(cx, |s, cx| s.say(said.0, said.1, cx));
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// The folded panel: a small tab at the place of its upper right corner.
    pub(super) fn tab(&self, issue: &Issue, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let ink = p.ink;
        h_flex()
            .id("issue-panel-tab")
            .absolute()
            .top(EDGE)
            .right(EDGE)
            .h(px(30.))
            .px(px(10.))
            .gap(theme::ICON_GAP)
            .rounded(theme::RADIUS_ROW)
            .bg(p.surface)
            .border_1()
            .border_color(p.line_strong)
            .shadow_sm()
            .occlude()
            .cursor_pointer()
            .text_size(theme::LABEL)
            .text_color(p.dim)
            .font_features(theme::tabular())
            .hover(move |s| s.text_color(ink))
            .tooltip(widgets::wide_tip("Show the issue"))
            .child(icons::dense::panel_right().size(px(12.)))
            .child(tab_label(issue.tasks_done()))
            .on_click(cx.listener(|this, _, _, cx| {
                this.panel_choice = Some(true);
                // It slid in once; opened by hand it is there at once.
                this.slides = None;
                cx.notify();
            }))
            .into_any_element()
    }

    /// The title in the panel: its words, and after a click the field it is changed in.
    fn panel_title(&self, issue: &Issue, cx: &mut Context<Self>) -> AnyElement {
        if self.editing_title {
            return div()
                .w_full()
                .font_weight(FontWeight::SEMIBOLD)
                .child(
                    Input::new(&self.title)
                        .appearance(false)
                        .px_0()
                        .text_size(theme::HEADING),
                )
                .into_any_element();
        }
        div()
            .id("issue-panel-title")
            .w_full()
            .text_size(theme::HEADING)
            .line_height(relative(1.3))
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_text()
            .tooltip(widgets::wide_tip("Click to change the title"))
            .child(issue.title.clone())
            .on_click(cx.listener(|this, _, window, cx| {
                this.editing_title = true;
                this.title.update(cx, |input, cx| input.focus(window, cx));
                cx.notify();
            }))
            .into_any_element()
    }

    /// Status, service, branch, worktree and contexts.
    fn panel_facts(&self, issue: &Issue, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let left = |button: AnyElement| h_flex().child(button).into_any_element();
        let (branch, worktree) = place::facts(issue, self.worktree_branch(issue, cx), &self.data, p, cx);
        let mut rows = vec![("Status", left(self.status_button(issue, p, cx)))];
        if let Some(service) = self.service_button(issue, cx) {
            rows.push(("Service", left(service)));
        }
        rows.push(("Branch", branch));
        rows.push(("Worktree", worktree));
        rows.push(("Contexts", self.contexts(issue, p, cx)));
        v_flex()
            .w_full()
            .children(
                rows.into_iter()
                    .map(|(label, value)| Self::fact(label, value, LABELS, p)),
            )
            .into_any_element()
    }

    /// Something of the panel that is folded away: its name, and under it what it holds.
    /// `inside`: what it holds, when it is open.
    fn panel_fold(
        &self,
        id: &'static str,
        name: &'static str,
        toggle: fn(&mut Self),
        inside: Option<AnyElement>,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let head = parts::fold_head(id, name, "", inside.is_some(), p)
            .px_0()
            .py(theme::XS)
            .on_click(cx.listener(move |this, _, _, cx| {
                toggle(this);
                cx.notify();
            }));
        v_flex()
            .w_full()
            .child(head)
            .children(inside.map(|inside| div().w_full().pt(theme::XS).child(inside)))
            .into_any_element()
    }

    /// "Tasks 3 of 7", how far they are, and the list with its tick boxes.
    fn panel_tasks(&self, issue: &Issue, p: &Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let done = issue.tasks_done();
        let count = plan::count(done)?;
        let head = h_flex().w_full().gap(theme::SM).child(part("Tasks", p)).child(
            div()
                .text_size(theme::LABEL)
                .text_color(p.dim)
                .font_features(theme::tabular())
                .child(count),
        );
        Some(
            v_flex()
                .w_full()
                .gap(theme::SM)
                .child(head)
                .child(plan::bar(plan::share(done), p))
                .child(plan::list(issue, &self.data, true, p, cx))
                .into_any_element(),
        )
    }

    /// The group "Then": Changes, Flame graph, Pull request, Review. Each row says what is
    /// known and leads to its page. `after`: what the engine knows; `None` from one before 0.6.0.
    fn panel_then(&self, issue: &Issue, after: Option<&After>, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let now = stages::stage(issue, after);
        let (project, worktree) = (SharedString::from(issue.project_id.clone()), issue.worktree.clone());

        let to_changes = || {
            let (state, project, worktree) = (self.state.clone(), project.clone(), worktree.clone());
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                state.update(cx, |s, cx| s.show_changes(project.clone(), worktree.clone(), cx));
            }
        };
        let changes = then_row(
            "issue-then-changes",
            icons::file_diff(),
            "Changes",
            then::changes_line(after),
            now == Stage::Run,
            p,
        )
        .on_click(to_changes());

        let flame = then_row(
            "issue-then-flame",
            icons::flame(),
            "Flame graph",
            then::flame_line(after, widgets::unix_now()),
            now == Stage::Speed,
            p,
        )
        .on_click({
            let (state, project) = (self.state.clone(), project.clone());
            move |_, _, cx| {
                state.update(cx, |s, cx| {
                    s.go(
                        |place| {
                            place.choose_project(Some(project.clone()));
                            place.show_repo(RepoTab::Flame);
                        },
                        cx,
                    )
                });
            }
        });

        let found = after.and_then(|after| after.pull_request.as_ref());
        let pull = then_row(
            "issue-then-pull",
            icons::pull_request(),
            "Pull request",
            then::pull_line(after),
            now == Stage::Review && found.is_some(),
            p,
        );
        let pull = match found
            .map(|pull| pull.url.clone())
            .filter(|url| url.starts_with("https://"))
        {
            Some(url) => pull.on_click(move |_, _, cx| cx.open_url(&url)),
            None => pull.on_click(to_changes()),
        };
        // GitHub is asked again only by this click, and nothing is known to an older engine.
        // "Checking" also while nothing is known yet: the first question waits for GitHub.
        let checking = self.data.read(cx).after_checking(&issue.id);
        let check = then::check_line(after.is_some(), checking).map(|word| {
            let (data, id) = (self.data.clone(), issue.id.clone());
            match checking {
                true => div()
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .child(word)
                    .into_any_element(),
                false => link("issue-then-check", word, p)
                    .on_click(move |_, _, cx| data.update(cx, |data, cx| data.check_after(&id, cx)))
                    .into_any_element(),
            }
        });
        let conflicts = after.and_then(|after| Some((then::conflicts_line(after)?, after.clone())));
        let conflicts = conflicts.map(|(line, after)| {
            v_flex()
                .w_full()
                .gap(theme::XS)
                .child(
                    div()
                        .id("issue-then-conflicts")
                        .w_full()
                        .text_size(theme::LABEL)
                        .text_color(p.warn)
                        // The line names files; which of two with the same name is in the tip.
                        .when_some(then::conflicts_paths(&after), |line, paths| {
                            line.tooltip(widgets::wide_tip(paths))
                        })
                        .child(line),
                )
                .child(
                    h_flex().child(
                        link("issue-then-fix-conflicts", "Ask Codex to fix the conflicts", p)
                            .on_click(cx.listener(move |this, _, window, cx| this.fill_conflicts(&after, window, cx))),
                    ),
                )
        });
        let under_pull = under_row()
            .children(conflicts)
            .children(check.map(|check| h_flex().child(check)));

        let review = after.and_then(|after| after.review.as_ref());
        let review_row = then_row(
            "issue-then-review",
            icons::search(),
            "Review",
            then::review_line(after),
            now == Stage::Review && review.is_some(),
            p,
        )
        .on_click({
            let (state, project, id) = (self.state.clone(), project.clone(), review.map(|r| r.id.clone()));
            let (pull_request, worktree) = then::review_target(after, issue.worktree.as_deref());
            move |_, _, cx| {
                state.update(cx, |s, cx| match id.clone() {
                    Some(id) => s.go(
                        |place| {
                            place.hold(Some(&project));
                            place.show_part(ProjectPart::Reviews);
                            place.review = Some(SharedString::from(id));
                        },
                        cx,
                    ),
                    // Without a review: the page that starts one, on this issue's project and
                    // with its pull request or worktree chosen.
                    None => s.start_review_of(project.clone(), pull_request, worktree.clone(), cx),
                });
            }
        });
        let findings = review.filter(|review| review.findings > 0).map(|review| {
            let id = review.id.clone();
            let reading = self.filling.is_some();
            under_row().child(
                h_flex().child(match reading {
                    true => div()
                        .text_size(theme::LABEL)
                        .text_color(p.dim)
                        .child("Reading the findings")
                        .into_any_element(),
                    false => link("issue-then-fix-findings", "Ask Codex to fix the findings", p)
                        .on_click(cx.listener(move |this, _, window, cx| this.fill_findings(&id, window, cx)))
                        .into_any_element(),
                }),
            )
        });

        v_flex()
            .w_full()
            .gap(px(2.))
            .child(div().pb(theme::XS).child(part("Then", p)))
            // The rows reach a little past the words over them, so their own words stand in line.
            .child(
                v_flex()
                    .mx(-theme::SM)
                    .gap(px(2.))
                    .child(changes)
                    .child(flame)
                    .child(pull)
                    .child(under_pull)
                    .child(review_row)
                    .children(findings),
            )
            .into_any_element()
    }

    /// The open panel.
    pub(super) fn panel(
        &self,
        issue: &Issue,
        after: Option<&After>,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let line = || div().w_full().h(px(1.)).flex_none().bg(p.hairline);
        let head = h_flex()
            .w_full()
            .gap(theme::SM)
            .text_size(theme::LABEL)
            .text_color(p.dim)
            .child(
                div()
                    .flex_1()
                    .font_features(theme::tabular())
                    .child(format!("Issue #{}", issue.number)),
            )
            .child(
                parts::icon_button("issue-panel-fold", icons::panel_right(), "Fold the panel").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.panel_choice = Some(false);
                        this.slides = None;
                        cx.notify();
                    },
                )),
            );
        let text = self.panel_fold(
            "issue-panel-text",
            "Text",
            |this| this.text_open = !this.text_open,
            self.text_open.then(|| {
                div()
                    .w_full()
                    .text_size(theme::CAPTION)
                    .child(composer::text_area(&self.body))
                    .into_any_element()
            }),
            p,
            cx,
        );
        let plan_text = (!issue.plan.is_empty()).then(|| {
            self.panel_fold(
                "issue-panel-plan",
                "Plan text",
                |this| this.plan_open = !this.plan_open,
                self.plan_open.then(|| self.plan_words()),
                p,
                cx,
            )
        });
        let tasks = self.panel_tasks(issue, p, cx);
        let body = v_flex()
            .w_full()
            .pl(theme::LG)
            .pr(theme::LG)
            .pt(theme::MD)
            .pb(theme::LG)
            .gap(theme::MD)
            .child(
                v_flex()
                    .w_full()
                    .gap(theme::XS)
                    .child(head)
                    .child(self.panel_title(issue, cx)),
            )
            .child(self.panel_facts(issue, p, cx))
            .child(line())
            .child(v_flex().w_full().child(text).children(plan_text))
            .children(tasks.map(|tasks| v_flex().w_full().gap(theme::MD).child(line()).child(tasks)))
            .child(line())
            .child(self.panel_then(issue, after, p, cx));
        let panel = v_flex()
            .id("issue-panel")
            .w_full()
            .max_h_full()
            .min_h_0()
            .rounded(theme::RADIUS_CARD)
            .bg(p.surface)
            .border_1()
            .border_color(p.hairline)
            .shadow_lg()
            .overflow_hidden()
            .occlude()
            .child(div().flex_shrink(1.).min_h_0().overflow_y_scrollbar().child(body));
        let holder = v_flex()
            .absolute()
            .top(EDGE)
            .right(EDGE)
            .bottom(EDGE)
            .w(WIDTH)
            .child(panel);
        // The work has just started on this page: what the issue is comes up from below, once.
        match self.slides.clone().filter(|id| Some(id) == self.shown.as_ref()) {
            Some(id) => holder
                .with_animation(
                    SharedString::from(format!("issue-panel-slide-{id}")),
                    Animation::new(theme::MOTION_SPRING).with_easing(theme::spring()),
                    |holder, at| holder.top(EDGE + px(SLIDE * (1. - at))).opacity(at.clamp(0., 1.)),
                )
                .into_any_element(),
            None => holder.into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_starts_folded_in_a_narrow_window_and_open_in_a_wide_one() {
        assert!(!is_open(None, theme::WINDOW_MIN.0), "1,040: folded");
        assert!(!is_open(None, 1199.));
        assert!(is_open(None, 1200.));
        assert!(is_open(None, theme::WINDOW_DEFAULT.0), "1,320: open");
        // The user's click wins at every width.
        assert!(is_open(Some(true), theme::WINDOW_MIN.0));
        assert!(!is_open(Some(false), theme::WINDOW_DEFAULT.0));
    }

    #[test]
    fn the_conversation_keeps_room_only_for_an_open_panel_in_a_wide_window() {
        assert!(keeps_room(true, 1200.));
        assert!(keeps_room(true, theme::WINDOW_DEFAULT.0));
        // Opened in a narrow window it lies over the conversation.
        assert!(!keeps_room(true, 1199.));
        assert!(!keeps_room(true, theme::WINDOW_MIN.0));
        // Folded it needs none.
        assert!(!keeps_room(false, theme::WINDOW_DEFAULT.0));
        assert!(!keeps_room(false, theme::WINDOW_MIN.0));
    }

    #[test]
    fn the_room_is_the_panel_and_its_edge_and_a_conversation_still_fits_beside_it() {
        assert_eq!(ROOM, WIDTH + EDGE);
        assert_eq!((WIDTH, EDGE), (px(300.), px(16.)));
        // The narrowest window that keeps room, with the sidebar shown: what is left for the
        // conversation is still a column to read.
        let content = px(WIDE) - theme::RAIL_WIDTH - theme::SIDEBAR_WIDTH;
        assert!(content - ROOM >= px(560.), "{:?}", content - ROOM);
    }

    /// Where the message box stands in the page of an issue, from the left edge of the page:
    /// its left and its right end. `sidebar`: the sidebar is shown.
    fn message_box(window: f32, sidebar: bool, open: bool) -> (Pixels, Pixels) {
        let side = if sidebar { theme::SIDEBAR_WIDTH } else { px(0.) };
        let page = px(window) - theme::RAIL_WIDTH - side;
        // The conversation, then its foot, then the reading column in the foot's inset.
        let row = if keeps_room(open, window) { page - ROOM } else { page };
        let foot = row - foot_room(open, window);
        let width = (foot - parts::PAGE_INSET * 2.).min(theme::READING_WIDTH);
        let left = (foot - width) / 2.;
        (left, left + width)
    }

    #[test]
    fn the_message_box_ends_left_of_the_open_panel_at_every_width() {
        // The room is the panel, its distance from the edge, and the same distance again
        // between the box and the panel; the inset of the foot is a part of it.
        assert_eq!(foot_room(true, theme::WINDOW_MIN.0), px(308.));
        assert_eq!(foot_room(true, 1199.), px(308.));
        for window in [theme::WINDOW_MIN.0, 1100., 1199., 1200., theme::WINDOW_DEFAULT.0, 1800.] {
            for sidebar in [true, false] {
                let page = px(window) - theme::RAIL_WIDTH - if sidebar { theme::SIDEBAR_WIDTH } else { px(0.) };
                let panel_left = page - EDGE - WIDTH;
                let (left, right) = message_box(window, sidebar, true);
                assert!(
                    right + EDGE <= panel_left,
                    "{window} {sidebar}: {right:?} {panel_left:?}"
                );
                assert!(right - left >= px(400.), "{window} {sidebar}: a box to write in");
                // Folded, the box has the whole width of the page, as before.
                assert_eq!(foot_room(false, window), px(0.));
                let (left, right) = message_box(window, sidebar, false);
                assert_eq!(left + right, page, "centred in the page");
                assert_eq!(right - left, (page - parts::PAGE_INSET * 2.).min(theme::READING_WIDTH));
            }
        }
        // The smallest window with the sidebar: the box ends exactly one edge left of the panel.
        let (left, right) = message_box(theme::WINDOW_MIN.0, true, true);
        assert_eq!((left, right), (px(24.), px(432.)));
        assert_eq!(right + EDGE, px(764.) - EDGE - WIDTH);
    }

    #[test]
    fn nothing_moves_in_a_wide_window() {
        // The conversation keeps the room there; the foot adds none to it.
        for window in [1200., theme::WINDOW_DEFAULT.0, 1800.] {
            assert_eq!(foot_room(true, window), px(0.));
            assert_eq!(foot_room(false, window), px(0.));
        }
        // 1,320 with the sidebar: 1,044 of page, 728 of conversation, a box of 680.
        assert_eq!(message_box(theme::WINDOW_DEFAULT.0, true, true), (px(24.), px(704.)));
    }

    #[test]
    fn the_panel_slides_in_only_when_the_work_starts_on_the_open_page() {
        assert!(slides_in(Some(false), true), "planned a moment ago, worked on now");
        assert!(!slides_in(None, true), "opened in its work");
        assert!(!slides_in(Some(true), true), "worked on before");
        assert!(!slides_in(Some(false), false), "still planned");
        assert!(!slides_in(Some(true), false), "the worktree is gone");
    }

    #[test]
    fn the_folded_tab_counts_the_tasks() {
        assert_eq!(tab_label((3, 7)), "3 of 7");
        assert_eq!(tab_label((0, 4)), "0 of 4");
        assert_eq!(tab_label((0, 0)), "Issue", "a plan without tasks, or an older engine");
    }
}
