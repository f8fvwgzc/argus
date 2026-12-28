//! Project view, Worktrees: ADAR-style two-line rows.
//!
//! - Line 1: folder, lock when locked, then "folder missing", "● N changed" or "clean".
//! - Line 2: branch (or "detached HEAD" at a sha), ahead/behind its upstream and the default
//!   branch, and the owning Codex session as a chip with its live dot (click opens its transcript).
//! - Actions: Show its changes (switches to Changes on that worktree), Reveal in Finder, Copy path.
//!
//! Spec: DESIGN.md §2 and §4, `.notes/research_adar.md` §3 (worktree row, context menu).

use std::path::Path;
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, BorderStyle, Bounds, ClipboardItem, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, PathBuilder, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, canvas, div, point, px, quad, size,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::skeleton::Skeleton;
use gpui_component::tooltip::Tooltip;
use gpui_component::{Disableable as _, Icon, IconName, h_flex, v_flex};

use super::data::ProjectData;
use super::lanes;
use super::style::{self, icons, sp};
use crate::api::projects::{ProjectDetail, Worktree};
use crate::log::info;
use crate::state::{AppState, RepoTab};
use crate::theme::{self, Palette};
use crate::ui::overlay::ButtonHeights as _;
use crate::ui::widgets::{self, Tone};

/// Height of a map node.
const MAP_NODE: f32 = 46.;
/// Space between map nodes.
const MAP_GAP: f32 = 8.;
/// Width of the curves between the main checkout and the nodes.
const MAP_CURVES: f32 = 56.;
/// Narrower than this the map scrolls sideways.
const MAP_WIDTH: f32 = 500.;
/// Most worktrees drawn in the map (all are in the list).
const MAP_MAX: usize = 12;

/// Worktrees view.
pub struct WorktreesView {
    state: Entity<AppState>,
    data: Entity<ProjectData>,
    logged_from: Option<Arc<ProjectDetail>>,
    _subscriptions: Vec<Subscription>,
}

impl WorktreesView {
    /// With the project view's shared data.
    pub fn new(state: Entity<AppState>, data: Entity<ProjectData>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.observe(&data, |_, _, cx| cx.notify())];
        Self {
            state,
            data,
            logged_from: None,
            _subscriptions: subscriptions,
        }
    }

    fn review(&mut self, path: String, cx: &mut Context<Self>) {
        self.data.update(cx, |d, cx| d.set_review_worktree(Some(path), cx));
        self.state.update(cx, |s, cx| s.set_repo_tab(RepoTab::Changes, cx));
    }

    fn copy_path(&mut self, path: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(path));
        self.state.update(cx, |s, cx| s.say("Path copied.", Tone::Ok, cx));
    }

    fn open_owner(&mut self, session: String, cx: &mut Context<Self>) {
        self.data.update(cx, |d, cx| d.open_session(session.into(), cx));
    }

    fn render_row(
        &self,
        ix: usize,
        wt: &Worktree,
        detail: &ProjectDetail,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let path = wt.path.clone();
        let default_branch = detail
            .project
            .default_branch
            .clone()
            .filter(|b| !b.is_empty())
            .unwrap_or_else(|| "the default branch".into());

        // Line 1: folder, lock, state.
        let state_part: AnyElement = if wt.missing {
            div()
                .text_size(theme::LABEL)
                .text_color(p.warn)
                .child("folder missing")
                .into_any_element()
        } else if wt.dirty > 0 {
            let files = wt.changed_files.join("\n");
            let more = (wt.dirty as usize).saturating_sub(wt.changed_files.len());
            let tip = if more > 0 {
                format!("{files}\n{more} more")
            } else {
                files
            };
            h_flex()
                .id(("wt-dirty", ix))
                .gap(sp::S2)
                .text_size(theme::LABEL)
                .text_color(p.warn)
                .when(!tip.is_empty(), |s| {
                    s.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                })
                .child(div().size(style::DOT).rounded_full().bg(p.warn))
                .child(format!("{} changed", wt.dirty))
                .into_any_element()
        } else {
            div()
                .text_size(theme::LABEL)
                .text_color(p.dim)
                .child("clean")
                .into_any_element()
        };
        let kind = match wt.kind.as_str() {
            "main" => Some("main folder"),
            "codex" => Some("Codex"),
            _ => None,
        };
        let line1 = h_flex()
            .gap(sp::S3)
            .min_w_0()
            .child(
                Icon::new(if wt.kind == "main" {
                    IconName::FolderOpen
                } else {
                    IconName::Folder
                })
                .size(style::ICON)
                .text_color(p.dim),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(if wt.name.is_empty() {
                        style::base_name(&wt.path).to_string()
                    } else {
                        wt.name.clone()
                    }),
            )
            .when(wt.locked, |s| {
                s.child(
                    div()
                        .id(("wt-lock", ix))
                        .tooltip(|window, cx| Tooltip::new("Locked").build(window, cx))
                        .child(icons::dense::lock().size(style::ICON_DENSE).text_color(p.dim)),
                )
            })
            .when_some(kind, |s, kind| s.child(style::chip(kind, p.dim)))
            .child(state_part);

        // Line 2: branch, ahead/behind, owner.
        let branch_text = branch_label(wt);
        let mut sync: Vec<String> = Vec::new();
        if let Some(upstream) = wt.upstream.as_ref().filter(|u| !u.is_empty()) {
            sync.push(format!("↑{} ↓{} {upstream}", wt.ahead, wt.behind));
        }
        if wt.kind != "main" || wt.ahead_default > 0 || wt.behind_default > 0 {
            sync.push(format!(
                "↑{} ↓{} vs {default_branch}",
                wt.ahead_default, wt.behind_default
            ));
        }
        let owner = wt
            .owner_session
            .clone()
            .filter(|s| !s.is_empty())
            .map(|session| self.owner_chip("wt-owner", ix, session, p, cx));
        let line2 = h_flex()
            .flex_wrap()
            .gap_x(sp::S4)
            .gap_y(sp::S1)
            .min_w_0()
            .text_size(theme::LABEL)
            .child(
                h_flex()
                    .gap(sp::S2)
                    .min_w_0()
                    .text_color(p.dim)
                    .child(icons::dense::git_branch().size(style::ICON_DENSE))
                    .child(div().min_w_0().truncate().child(branch_text)),
            )
            .when(!sync.is_empty(), |s| {
                s.child(
                    div()
                        .flex_none()
                        .text_color(p.dim)
                        .font_features(theme::tabular())
                        .child(sync.join(" · ")),
                )
            })
            .children(owner);

        let missing = wt.missing;
        let review_path = path.clone();
        let reveal_path = path.clone();
        let copy = path.clone();
        let actions = h_flex()
            .flex_none()
            .gap(sp::S2)
            .child(
                Button::new(("wt-review", ix))
                    .icon(icons::dense::file_diff())
                    .ghost()
                    .dense_icon()
                    .disabled(missing)
                    .tooltip("Show its changes")
                    .on_click(cx.listener(move |this, _, _, cx| this.review(review_path.clone(), cx))),
            )
            .child(
                Button::new(("wt-reveal", ix))
                    .icon(icons::dense_kit(IconName::ExternalLink))
                    .ghost()
                    .dense_icon()
                    .disabled(missing)
                    .tooltip("Reveal in Finder")
                    .on_click(move |_, _, cx| cx.reveal_path(Path::new(&reveal_path))),
            )
            .child(
                Button::new(("wt-copy", ix))
                    .icon(icons::dense_kit(IconName::Copy))
                    .ghost()
                    .dense_icon()
                    .tooltip("Copy path")
                    .on_click(cx.listener(move |this, _, _, cx| this.copy_path(copy.clone(), cx))),
            );

        let tip = style::tilde(&wt.path);
        let hover = p.hover;
        h_flex()
            .id(("wt-row", ix))
            .w_full()
            .min_h(style::WORKTREE_ROW)
            .gap(sp::S5)
            .px(sp::S5)
            .py(sp::S3)
            .border_b_1()
            .border_color(p.hairline)
            .hover(move |s| s.bg(hover))
            .when(missing, |s| s.opacity(0.6))
            .child(
                v_flex()
                    .id(("wt-text", ix))
                    .flex_1()
                    .min_w_0()
                    .gap(sp::S1)
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .child(line1)
                    .child(line2),
            )
            .child(actions)
            .into_any_element()
    }

    /// The owning Codex session on the map: its live dot, the title on hover.
    fn owner_dot(&self, ix: usize, session: String, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let (title, status) = self.owner(&session, cx);
        let hover = p.hover;
        h_flex()
            .id(("wt-node-owner", ix))
            .flex_none()
            .size(px(24.))
            .justify_center()
            .rounded(theme::RADIUS_BUTTON)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .tooltip(move |window, cx| Tooltip::new(SharedString::from(format!("Open “{title}”"))).build(window, cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.open_owner(session.clone(), cx)
            }))
            .child(style::dot(
                SharedString::from(format!("wt-node-owner-dot-{ix}")),
                style::session_live(&status).0,
                style::DOT,
                p,
            ))
            .into_any_element()
    }

    /// Title and status of a session that works in a worktree.
    fn owner(&self, session: &str, cx: &Context<Self>) -> (String, String) {
        self.data
            .read(cx)
            .session(session)
            .map(|s| (widgets::task_name(&s.title), s.status.clone()))
            .unwrap_or_else(|| ("Codex session".into(), String::new()))
    }

    /// The owning Codex session as a chip with its live dot; a click opens its transcript.
    fn owner_chip(
        &self,
        id: &'static str,
        ix: usize,
        session: String,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (title, status) = self.owner(&session, cx);
        let live = style::session_live(&status).0;
        let hover = p.hover;
        h_flex()
            .id((id, ix))
            .flex_shrink(1.)
            .min_w_0()
            .max_w(px(300.))
            .gap(sp::S2)
            .px(sp::S3)
            .rounded_full()
            .border_1()
            .border_color(p.hairline)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .tooltip(|window, cx| Tooltip::new("Open the session").build(window, cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.open_owner(session.clone(), cx)
            }))
            .child(style::dot(
                SharedString::from(format!("{id}-dot-{ix}")),
                live,
                style::DOT,
                p,
            ))
            .child(div().min_w_0().truncate().text_size(theme::LABEL).child(title))
            .into_any_element()
    }

    fn select_for_review(&mut self, path: String, cx: &mut Context<Self>) {
        self.data.update(cx, |d, cx| d.set_review_worktree(Some(path), cx));
    }

    /// The map: the main checkout on the left, one branch-off curve per worktree in its lane
    /// colour to a node (folder, branch, ahead/behind the default branch, changes, owner).
    /// A click selects the worktree for Changes.
    fn render_map(&self, detail: &ProjectDetail, p: &Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let others: Vec<(usize, &Worktree)> = detail
            .worktrees
            .iter()
            .enumerate()
            .filter(|(_, w)| w.kind != "main")
            .collect();
        if others.is_empty() {
            return None;
        }
        let main = detail.worktrees.iter().find(|w| w.kind == "main");
        let shown = others.len().min(MAP_MAX);
        let height = shown as f32 * MAP_NODE + shown.saturating_sub(1) as f32 * MAP_GAP;
        let selected = self.data.read(cx).review_worktree.clone();
        let lanes_c = p.lanes;
        let missing: Vec<bool> = others.iter().take(shown).map(|(_, w)| w.missing).collect();
        let curves = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let x0 = bounds.origin.x;
                let x1 = bounds.origin.x + bounds.size.width;
                let y0 = bounds.origin.y + bounds.size.height / 2.;
                let bend = bounds.size.width / 2.;
                for (i, missing) in missing.iter().enumerate() {
                    let y = bounds.origin.y + px(i as f32 * (MAP_NODE + MAP_GAP) + MAP_NODE / 2.);
                    let mut builder = PathBuilder::stroke(px(1.5));
                    if *missing {
                        builder = builder.dash_array(&[lanes::DASH, lanes::DASH]);
                    }
                    builder.move_to(point(x0, y0));
                    builder.cubic_bezier_to(point(x1, y), point(x0 + bend, y0), point(x1 - bend, y));
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, lanes_c[(i + 1) % lanes_c.len()]);
                    }
                }
                let r = px(4.);
                window.paint_quad(quad(
                    Bounds::new(point(x0 - r, y0 - r), size(r * 2., r * 2.)),
                    r,
                    lanes_c[0],
                    px(0.),
                    gpui::transparent_black(),
                    BorderStyle::Solid,
                ));
            },
        )
        .flex_none()
        .w(px(MAP_CURVES))
        .h(px(height));

        let root_name = main
            .map(|m| {
                if m.name.is_empty() {
                    style::base_name(&m.path).to_string()
                } else {
                    m.name.clone()
                }
            })
            .unwrap_or_else(|| detail.project.name.clone());
        let root_branch = detail
            .project
            .default_branch
            .clone()
            .filter(|b| !b.is_empty())
            .or_else(|| main.and_then(|m| m.branch.clone()))
            .unwrap_or_else(|| "default branch".into());
        let root_sha = main.map(|m| style::short_sha(&m.head).to_string()).unwrap_or_default();
        let root = v_flex()
            .flex_none()
            .w(px(160.))
            .gap(sp::S1)
            .p(sp::S4)
            .rounded(style::RADIUS_CONTROL)
            .border_1()
            .border_color(style::alpha(lanes_c[0], 0.6))
            .bg(p.surface)
            .child(
                h_flex()
                    .gap(sp::S3)
                    .min_w_0()
                    .child(Icon::new(IconName::FolderOpen).size(style::ICON).text_color(p.dim))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(root_name),
                    ),
            )
            .child(
                h_flex()
                    .gap(sp::S2)
                    .min_w_0()
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .child(icons::dense::git_branch().size(style::ICON_DENSE))
                    .child(div().min_w_0().truncate().child(root_branch))
                    .when(!root_sha.is_empty(), |s| {
                        s.child(
                            div()
                                .flex_none()
                                .font_family(theme::mono(cx))
                                .text_color(p.dim)
                                .child(root_sha),
                        )
                    }),
            );

        let mut nodes: Vec<AnyElement> = Vec::with_capacity(shown);
        for (i, (ix, wt)) in others.iter().take(shown).enumerate() {
            let ix = *ix;
            let color = lanes_c[(i + 1) % lanes_c.len()];
            let is_selected = selected.as_deref() == Some(wt.path.as_str());
            let path = wt.path.clone();
            let state_part = if wt.missing {
                div().text_color(p.warn).child("folder missing").into_any_element()
            } else if wt.dirty > 0 {
                h_flex()
                    .gap(sp::S2)
                    .text_color(p.warn)
                    .child(div().size(style::DOT).rounded_full().bg(p.warn))
                    .child(format!("{} changed", wt.dirty))
                    .into_any_element()
            } else {
                div().text_color(p.dim).child("clean").into_any_element()
            };
            let owner = wt
                .owner_session
                .clone()
                .filter(|s| !s.is_empty())
                .map(|session| self.owner_dot(ix, session, p, cx));
            let (hover, accent, accent_soft) = (p.hover, p.accent, p.accent_soft);
            nodes.push(
                h_flex()
                    .id(("wt-node", ix))
                    .h(px(MAP_NODE))
                    .w_full()
                    .max_w(px(520.))
                    .gap(sp::S4)
                    .pl(sp::S3)
                    .pr(sp::S4)
                    .rounded(style::RADIUS_CONTROL)
                    .border_1()
                    .border_color(if is_selected { accent } else { style::alpha(color, 0.45) })
                    .bg(if is_selected { accent_soft } else { p.surface })
                    .when(wt.missing, |s| s.opacity(0.55))
                    .when(!wt.missing, |s| {
                        s.cursor_pointer()
                            .when(!is_selected, |s| s.hover(move |s| s.bg(hover)))
                            .tooltip(|window, cx| Tooltip::new("Select for Changes").build(window, cx))
                            .on_click(cx.listener(move |this, _, _, cx| this.select_for_review(path.clone(), cx)))
                    })
                    .child(
                        div()
                            .flex_none()
                            .w(px(3.))
                            .h(px(MAP_NODE - 16.))
                            .rounded_full()
                            .bg(color),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                h_flex()
                                    .gap(sp::S3)
                                    .min_w_0()
                                    .child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(
                                        if wt.name.is_empty() {
                                            style::base_name(&wt.path).to_string()
                                        } else {
                                            wt.name.clone()
                                        },
                                    ))
                                    .child(div().flex_none().text_size(theme::LABEL).child(state_part)),
                            )
                            .child(
                                h_flex()
                                    .gap(sp::S3)
                                    .min_w_0()
                                    .text_size(theme::LABEL)
                                    .child(div().min_w_0().truncate().text_color(p.dim).child(branch_label(wt)))
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_color(p.dim)
                                            .font_features(theme::tabular())
                                            .child(format!("↑{} ↓{}", wt.ahead_default, wt.behind_default)),
                                    ),
                            ),
                    )
                    .children(owner)
                    .into_any_element(),
            );
        }
        let more = others.len() - shown;
        Some(
            widgets::card(p)
                .id("wt-map")
                .w_full()
                .overflow_x_scroll()
                .child(
                    h_flex()
                        .min_w(px(MAP_WIDTH))
                        .items_center()
                        .child(root)
                        .child(curves)
                        .child(v_flex().flex_1().min_w_0().gap(px(MAP_GAP)).children(nodes)),
                )
                .when(more > 0, |s| {
                    s.child(
                        div()
                            .pt(sp::S3)
                            .text_size(theme::LABEL)
                            .text_color(p.dim)
                            .child(format!("{more} more worktrees in the list below")),
                    )
                })
                .into_any_element(),
        )
    }
}

/// Branch name, or "detached HEAD at <sha>".
fn branch_label(wt: &Worktree) -> String {
    match (&wt.branch, wt.detached) {
        (Some(branch), false) if !branch.is_empty() => branch.clone(),
        _ if !wt.head.is_empty() => format!("detached HEAD at {}", style::short_sha(&wt.head)),
        _ => "detached HEAD".into(),
    }
}

impl Render for WorktreesView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let (detail, error, first) = {
            let data = self.data.read(cx);
            (
                data.detail.value.clone(),
                data.detail.error.clone(),
                data.detail.value.is_none(),
            )
        };
        let Some(detail) = detail else {
            if let Some(error) = error.filter(|_| first) {
                return widgets::empty_state(IconName::CircleAlert, "Worktrees did not load", error.to_string(), &p);
            }
            return widgets::pane(&p)
                .children((0..4).map(|_| {
                    v_flex()
                        .gap(sp::S2)
                        .p(sp::S5)
                        .border_b_1()
                        .border_color(p.hairline)
                        .child(Skeleton::new().w(px(220.)).max_w_full().h(px(12.)))
                        .child(Skeleton::new().w(px(320.)).max_w_full().h(px(10.)))
                }))
                .into_any_element();
        };
        if self.logged_from.as_ref().is_none_or(|l| !Arc::ptr_eq(l, &detail)) {
            if self.logged_from.is_none() {
                info!("projects: worktrees view built, {} worktrees", detail.worktrees.len());
            }
            self.logged_from = Some(detail.clone());
        }
        if detail.worktrees.is_empty() {
            let text = if detail.project.key_kind == "git" {
                "Git lists no worktrees for this project."
            } else {
                "This project is not a git repository, so it has no worktrees."
            };
            return widgets::empty_state(IconName::Folder, "No worktrees", text, &p);
        }
        let dirty = detail.worktrees.iter().filter(|w| w.dirty > 0).count();
        let missing = detail.worktrees.iter().filter(|w| w.missing).count();
        let mut summary = widgets::counted(detail.worktrees.len(), "worktree");
        if dirty > 0 {
            summary.push_str(&format!(" · {dirty} with changes"));
        }
        if missing > 0 {
            summary.push_str(&format!(" · {missing} missing"));
        }
        let map = self.render_map(&detail, &p, cx);
        let rows: Vec<AnyElement> = detail
            .worktrees
            .iter()
            .enumerate()
            .map(|(ix, wt)| self.render_row(ix, wt, &detail, &p, cx))
            .collect();
        v_flex()
            .size_full()
            .gap(sp::S4)
            .child(
                div()
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .font_features(theme::tabular())
                    .child(summary),
            )
            .child(
                div()
                    .id("worktrees-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(
                        v_flex()
                            .gap(sp::S5)
                            .children(map)
                            .child(widgets::pane(&p).child(v_flex().children(rows))),
                    ),
            )
            .when(error.is_some(), |s| s.opacity(0.8))
            .into_any_element()
    }
}
