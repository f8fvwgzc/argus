//! Project view, Branches: the lane graph (layout in `lanes.rs`), ref pills, dashed WIP rows for
//! dirty worktrees, agent chips on Codex commits; virtualised (`uniform_list`, 32 px rows).
//!
//! Each row's graph cell is a `canvas` that paints that row's edges (one path per colour and
//! dash style, so a row is a handful of paths) and its node: a ring for a commit, a filled dot
//! for a merge, a halo for HEAD and the selected row, a dashed ring for WIP.
//!
//! Spec: DESIGN.md §2 and §4 (`GET projects/<id>/commits`), `.notes/research_adar.md` §3.

use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, BorderStyle, Bounds, Context, Entity, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, PathBuilder, Pixels, Render, StatefulInteractiveElement as _, Styled as _, Subscription,
    UniformListScrollHandle, Window, canvas, div, point, px, quad, size, uniform_list,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::skeleton::Skeleton;
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, h_flex, v_flex};

use super::data::ProjectData;
use super::lanes::{self, Edge, EdgeKind, GraphRow, RowKind};
use super::style::{self, icons, sp};
use crate::api::projects::{CommitsResponse, ProjectDetail};
use crate::log::info;
use crate::theme::{self, Palette};
use crate::ui::widgets;

/// Most lanes drawn; wider rows are clipped (very rare: 16 parallel lines).
const MAX_LANES: usize = 16;
/// Space left of the first lane.
const GRAPH_PAD: Pixels = px(6.);
/// What the word over the graph needs, however few lanes there are.
const GRAPH_LEAST: Pixels = px(52.);
/// Height of the names over the columns.
const HEADER: Pixels = px(28.);
/// Stroke of lane lines.
const STROKE: Pixels = px(1.5);
/// Ring stroke of a commit.
const RING: Pixels = px(2.);
/// Fixed columns: refs, author, date, sha.
const REFS_WIDTH: f32 = 170.;
const REFS_NARROW: f32 = 112.;
const AUTHOR_WIDTH: f32 = 130.;
const DATE_WIDTH: f32 = 104.;
const SHA_WIDTH: f32 = 80.;
/// Ref pills shown before "+N".
const MAX_PILLS: usize = 2;

/// The columns that fit; the message keeps the room of the ones left out.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Columns {
    refs: f32,
    author: bool,
    date: bool,
    sha: bool,
}

impl Columns {
    fn fitting(width: f32) -> Self {
        Self {
            refs: if width < 520. { REFS_NARROW } else { REFS_WIDTH },
            author: width >= 720.,
            date: width >= 520.,
            sha: width >= 860.,
        }
    }
}

/// A ref decoration of a commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefKind {
    /// A local branch; `head` when HEAD points at it.
    Local {
        head: bool,
    },
    Remote,
    Tag,
    /// Detached HEAD.
    Head,
}

/// Parses git's `%D` decorations (`HEAD -> main`, `origin/main`, `tag: v1`, `HEAD`).
pub fn parse_refs(refs: &[String], remotes: &HashSet<String>) -> Vec<(RefKind, String)> {
    let mut out = Vec::with_capacity(refs.len());
    for raw in refs {
        let raw = raw.trim();
        if raw.is_empty() {
            continue;
        }
        if let Some(branch) = raw.strip_prefix("HEAD -> ") {
            out.push((RefKind::Local { head: true }, branch.to_string()));
        } else if raw == "HEAD" {
            out.push((RefKind::Head, "HEAD".into()));
        } else if let Some(tag) = raw.strip_prefix("tag: ") {
            out.push((RefKind::Tag, tag.to_string()));
        } else if remotes.contains(raw) || raw.starts_with("origin/") || raw.starts_with("upstream/") {
            if !raw.ends_with("/HEAD") {
                out.push((RefKind::Remote, raw.to_string()));
            }
        } else {
            out.push((RefKind::Local { head: false }, raw.to_string()));
        }
    }
    // HEAD's branch first, then local, then remote and tags.
    out.sort_by_key(|(kind, _)| match kind {
        RefKind::Local { head: true } | RefKind::Head => 0,
        RefKind::Local { head: false } => 1,
        RefKind::Remote => 2,
        RefKind::Tag => 3,
    });
    out
}

/// The laid-out graph of one commits answer.
struct Graph {
    rows: Rc<Vec<GraphRow>>,
    lanes: usize,
    remotes: HashSet<String>,
    /// Local branches checked out in a worktree other than the main folder.
    elsewhere: HashSet<String>,
}

/// Colours a row's paint needs (copied, `Palette` is `Copy`).
#[derive(Clone, Copy)]
struct Ink {
    lanes: [Hsla; 6],
    fill: Hsla,
}

/// Branches view.
pub struct BranchesView {
    data: Entity<ProjectData>,
    scroll: UniformListScrollHandle,
    graph: Option<Graph>,
    built_from: Option<Arc<CommitsResponse>>,
    detail_from: Option<Arc<ProjectDetail>>,
    selected: Option<usize>,
    logged: bool,
    _subscriptions: Vec<Subscription>,
}

impl BranchesView {
    /// With the project view's shared data.
    pub fn new(data: Entity<ProjectData>, cx: &mut Context<Self>) -> Self {
        data.update(cx, |d, cx| d.want_commits(cx));
        let subscriptions = vec![cx.observe(&data, |this, _, cx| {
            this.rebuild(cx);
            cx.notify();
        })];
        let mut view = Self {
            data,
            scroll: UniformListScrollHandle::new(),
            graph: None,
            built_from: None,
            detail_from: None,
            selected: None,
            logged: false,
            _subscriptions: subscriptions,
        };
        view.rebuild(cx);
        view
    }

    /// Lays the graph out again only when the commits (or the detail) answer changed.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let (commits, detail) = {
            let data = self.data.read(cx);
            (data.commits.value.clone(), data.detail.value.clone())
        };
        let same_commits = match (&commits, &self.built_from) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        let same_detail = match (&detail, &self.detail_from) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if same_commits && same_detail {
            return;
        }
        if !same_commits {
            self.selected = None;
        }
        self.built_from = commits.clone();
        self.detail_from = detail.clone();
        self.graph = commits.map(|c| {
            let rows = lanes::compute_graph_with_wip(&c.commits, &c.wip);
            let lanes = lanes::max_width(&rows).min(MAX_LANES);
            let root = detail.as_ref().map(|d| d.project.root.clone()).unwrap_or_default();
            let branches = detail.as_ref().map(|d| d.branches.as_slice()).unwrap_or(&[]);
            let remotes = branches.iter().filter(|b| b.remote).map(|b| b.name.clone()).collect();
            let elsewhere = branches
                .iter()
                .filter(|b| !b.remote)
                .filter(|b| b.checked_out_in.as_ref().is_some_and(|w| !w.is_empty() && *w != root))
                .map(|b| b.name.clone())
                .collect();
            if !self.logged {
                self.logged = true;
                info!(
                    "projects: branches view built, {} commits, {} WIP rows, {lanes} lanes",
                    c.commits.len(),
                    c.wip.len()
                );
            }
            Graph {
                rows: Rc::new(rows),
                lanes,
                remotes,
                elsewhere,
            }
        });
    }

    fn graph_width(&self) -> Pixels {
        let lanes = self.graph.as_ref().map_or(1, |g| g.lanes);
        (GRAPH_PAD * 2. + lanes::LANE_WIDTH * lanes as f32).max(GRAPH_LEAST)
    }

    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.selected = if self.selected == Some(ix) { None } else { Some(ix) };
        cx.notify();
    }

    fn open_session(&mut self, session: String, cx: &mut Context<Self>) {
        self.data.update(cx, |d, cx| d.open_session(session.into(), cx));
    }

    fn render_rows(&mut self, range: Range<usize>, columns: Columns, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = theme::palette(cx);
        let (Some(commits), Some(graph)) = (self.built_from.clone(), self.graph.as_ref()) else {
            return Vec::new();
        };
        let rows = graph.rows.clone();
        let now = widgets::unix_now();
        let graph_width = self.graph_width();
        range
            .filter_map(|ix| rows.get(ix).map(|row| (ix, row)))
            .map(|(ix, row)| self.render_row(ix, row, &commits, (graph_width, columns), now, &p, cx))
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_row(
        &self,
        ix: usize,
        row: &GraphRow,
        commits: &CommitsResponse,
        (graph_width, columns): (Pixels, Columns),
        now: i64,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.selected == Some(ix);
        let lane_color = p.lanes[row.color % p.lanes.len()];
        let ink = Ink {
            lanes: p.lanes,
            fill: p.surface,
        };
        let (refs_cell, message, author, date, sha, head): (AnyElement, AnyElement, String, String, String, bool) =
            match row.kind {
                RowKind::Commit(ci) => {
                    let commit = &commits.commits[ci];
                    let head = !commits.head.is_empty() && commit.sha == commits.head;
                    let graph = self.graph.as_ref();
                    let pills = graph.map_or_else(Vec::new, |g| parse_refs(&commit.refs, &g.remotes));
                    let elsewhere = graph.map(|g| &g.elsewhere);
                    let refs_cell = ref_pills(ix, &pills, elsewhere, lane_color, p);
                    let session = commit.session.clone().filter(|s| !s.is_empty());
                    let made = made_in(commit.session_method.as_deref());
                    let agent = commit.agent.clone().filter(|a| !a.is_empty());
                    let merge = commit.parents.len() > 1;
                    let message = h_flex()
                        .gap(sp::S3)
                        .min_w_0()
                        .when_some(agent, |s, agent| {
                            let chip = style::agent_chip(&agent, p);
                            match session {
                                Some(session) => s.child(
                                    div()
                                        .id(("commit-agent", ix))
                                        .flex_none()
                                        .cursor_pointer()
                                        .tooltip(move |window, cx| Tooltip::new(made).build(window, cx))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.open_session(session.clone(), cx)
                                        }))
                                        .child(chip),
                                ),
                                None => s.child(chip),
                            }
                        })
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .when(merge, |s| s.text_color(p.dim))
                                .when(head, |s| s.font_weight(FontWeight::MEDIUM))
                                .child(commit.subject.clone()),
                        )
                        .into_any_element();
                    (
                        refs_cell,
                        message,
                        commit.author.clone(),
                        style::short_date(commit.at, now),
                        style::short_sha(&commit.sha).to_string(),
                        head,
                    )
                }
                RowKind::Wip(wi) => {
                    let wip = &commits.wip[wi];
                    let name = style::base_name(&wip.worktree).to_string();
                    let label = wip.branch.clone().filter(|b| !b.is_empty()).unwrap_or(name.clone());
                    let refs_cell = h_flex()
                        .gap(sp::S2)
                        .child(
                            h_flex()
                                .gap(sp::S1)
                                .px(sp::S3)
                                .rounded_full()
                                .border_1()
                                .border_dashed()
                                .border_color(style::alpha(lane_color, 0.7))
                                .text_size(theme::LABEL)
                                .text_color(lane_color)
                                .min_w_0()
                                .child(icons::dense_kit(IconName::Folder).size(style::ICON_DENSE))
                                .child(div().min_w_0().truncate().child(label)),
                        )
                        .into_any_element();
                    let message = h_flex()
                        .gap(sp::S3)
                        .min_w_0()
                        .text_color(p.dim)
                        .child(div().flex_none().font_family(theme::mono(cx)).child("// WIP"))
                        .child(div().min_w_0().truncate().child(format!(
                            "{} uncommitted {} in {name}",
                            wip.dirty,
                            if wip.dirty == 1 { "change" } else { "changes" }
                        )))
                        .into_any_element();
                    (refs_cell, message, String::new(), String::new(), String::new(), false)
                }
            };

        let row_for_paint = row.clone();
        let halo = head || selected;
        let graph_cell = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| paint_row(bounds, &row_for_paint, ink, halo, window),
        )
        .flex_none()
        .w(graph_width)
        .h(lanes::ROW_HEIGHT);

        let (hover, accent_soft) = (p.hover, p.accent_soft);
        h_flex()
            .id(("graph-row", ix))
            .w_full()
            .h(lanes::ROW_HEIGHT)
            .pr(sp::S5)
            .gap(sp::S4)
            .cursor_pointer()
            .when(selected, |s| s.bg(accent_soft))
            .when(!selected, |s| s.hover(move |s| s.bg(hover)))
            .on_click(cx.listener(move |this, _, _, cx| this.select(ix, cx)))
            .child(
                div()
                    .flex_none()
                    .w(px(columns.refs))
                    .pl(sp::S5)
                    .overflow_hidden()
                    .child(refs_cell),
            )
            .child(graph_cell)
            .child(div().flex_1().min_w_0().child(message))
            .when(columns.author, |s| {
                s.child(
                    div()
                        .flex_none()
                        .w(px(AUTHOR_WIDTH))
                        .truncate()
                        .text_color(p.dim)
                        .child(author),
                )
            })
            .when(columns.date, |s| {
                s.child(
                    div()
                        .flex_none()
                        .w(px(DATE_WIDTH))
                        .truncate()
                        .text_size(theme::LABEL)
                        .text_color(p.dim)
                        .font_features(theme::tabular())
                        .child(date),
                )
            })
            .when(columns.sha, |s| {
                s.child(
                    div()
                        .flex_none()
                        .w(px(SHA_WIDTH))
                        .font_family(theme::mono(cx))
                        .text_size(theme::LABEL)
                        .text_color(p.dim)
                        .child(sha),
                )
            })
            .into_any_element()
    }
}

/// What the chip of a commit says, by how its session was found.
fn made_in(method: Option<&str>) -> &'static str {
    match method {
        Some("inferred") => "Perhaps made in a Codex session, the only one at work there at that time: open it",
        _ => "Made in a Codex session: open it",
    }
}

fn ref_pills(
    ix: usize,
    pills: &[(RefKind, String)],
    elsewhere: Option<&HashSet<String>>,
    lane_color: Hsla,
    p: &Palette,
) -> AnyElement {
    if pills.is_empty() {
        return div().into_any_element();
    }
    let all = pills
        .iter()
        .map(|(kind, name)| match kind {
            RefKind::Tag => format!("tag {name}"),
            RefKind::Local { head: true } => format!("{name} (HEAD)"),
            _ => name.clone(),
        })
        .collect::<Vec<_>>()
        .join("\n");
    let more = pills.len().saturating_sub(MAX_PILLS);
    h_flex()
        .id(("refs", ix))
        .gap(sp::S2)
        .min_w_0()
        .tooltip(move |window, cx| Tooltip::new(all.clone()).build(window, cx))
        .children(pills.iter().take(MAX_PILLS).map(|(kind, name)| {
            let (color, border, icon): (Hsla, Hsla, Option<Icon>) = match kind {
                RefKind::Local { .. } => (p.ink, style::alpha(lane_color, 0.8), Some(icons::dense::git_branch())),
                RefKind::Head => (p.ink, style::alpha(lane_color, 0.8), None),
                RefKind::Remote => (p.dim, p.hairline, None),
                RefKind::Tag => (p.dim, p.hairline, Some(icons::dense_kit(IconName::Asterisk))),
            };
            let head = matches!(kind, RefKind::Local { head: true } | RefKind::Head);
            let checked_out_elsewhere =
                matches!(kind, RefKind::Local { .. }) && elsewhere.is_some_and(|set| set.contains(name));
            h_flex()
                .flex_shrink(1.)
                .min_w_0()
                .gap(sp::S1)
                .px(sp::S3)
                .rounded_full()
                .border_1()
                .border_color(border)
                .when(head, |s| s.bg(style::alpha(lane_color, 0.14)))
                .text_size(theme::LABEL)
                .text_color(color)
                .when(head, |s| s.font_weight(FontWeight::SEMIBOLD))
                .when_some(icon, |s, icon| s.child(icon.size(style::ICON_DENSE).text_color(p.dim)))
                .child(div().min_w_0().truncate().child(name.clone()))
                .when(checked_out_elsewhere, |s| {
                    s.child(
                        icons::dense_kit(IconName::Folder)
                            .size(style::ICON_DENSE)
                            .text_color(p.dim),
                    )
                })
        }))
        .when(more > 0, |s| {
            s.child(
                div()
                    .flex_none()
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .child(format!("+{more}")),
            )
        })
        .into_any_element()
}

/// Paints one row of the graph: edges grouped into one path per (colour, dash) and the node.
fn paint_row(bounds: Bounds<Pixels>, row: &GraphRow, ink: Ink, halo: bool, window: &mut Window) {
    let lane_x = |lane: usize| bounds.origin.x + GRAPH_PAD + lanes::LANE_WIDTH * (lane as f32 + 0.5);
    let top = bounds.origin.y;
    let mid = top + lanes::ROW_HEIGHT / 2.;
    let bottom = top + lanes::ROW_HEIGHT;
    let half = lanes::ROW_HEIGHT / 4.;
    let visible = |edge: &Edge| edge.from < MAX_LANES && edge.to < MAX_LANES;

    let mut groups: Vec<((usize, bool), PathBuilder)> = Vec::new();
    for edge in row.edges.iter().filter(|e| visible(e)) {
        let key = (edge.color, edge.dashed);
        let builder = match groups.iter().position(|(k, _)| *k == key) {
            Some(at) => &mut groups[at].1,
            None => {
                let mut builder = PathBuilder::stroke(STROKE);
                if edge.dashed {
                    builder = builder.dash_array(&[lanes::DASH, lanes::DASH]);
                }
                groups.push((key, builder));
                &mut groups.last_mut().expect("just pushed").1
            }
        };
        let (from, to) = (lane_x(edge.from), lane_x(edge.to));
        match edge.kind {
            EdgeKind::Pass => {
                builder.move_to(point(from, top));
                builder.line_to(point(to, bottom));
            }
            EdgeKind::In if edge.from == edge.to => {
                builder.move_to(point(from, top));
                builder.line_to(point(to, mid));
            }
            EdgeKind::In => {
                builder.move_to(point(from, top));
                builder.cubic_bezier_to(point(to, mid), point(from, top + half), point(to, mid - half));
            }
            EdgeKind::Out if edge.from == edge.to => {
                builder.move_to(point(from, mid));
                builder.line_to(point(to, bottom));
            }
            EdgeKind::Out => {
                builder.move_to(point(from, mid));
                builder.cubic_bezier_to(point(to, bottom), point(from, mid + half), point(to, bottom - half));
            }
        }
    }
    for ((color, _), builder) in groups {
        if let Ok(path) = builder.build() {
            window.paint_path(path, ink.lanes[color % ink.lanes.len()]);
        }
    }

    if row.lane >= MAX_LANES {
        return;
    }
    let color = ink.lanes[row.color % ink.lanes.len()];
    let center = point(lane_x(row.lane), mid);
    let circle = |r: Pixels| Bounds::new(point(center.x - r, center.y - r), size(r * 2., r * 2.));
    if halo {
        let r = lanes::HALO_RADIUS;
        window.paint_quad(quad(
            circle(r),
            r,
            style::alpha(color, 0.18),
            px(0.),
            gpui::transparent_black(),
            BorderStyle::Solid,
        ));
    }
    match row.kind {
        RowKind::Wip(_) => {
            let r = lanes::COMMIT_RADIUS;
            window.paint_quad(quad(circle(r), r, ink.fill, RING, color, BorderStyle::Dashed));
        }
        RowKind::Commit(_) if row.merge => {
            let r = lanes::MERGE_RADIUS;
            window.paint_quad(quad(circle(r), r, color, px(0.), color, BorderStyle::Solid));
        }
        RowKind::Commit(_) => {
            let r = lanes::COMMIT_RADIUS;
            window.paint_quad(quad(circle(r), r, ink.fill, RING, color, BorderStyle::Solid));
        }
    }
}

fn header_row(graph_width: Pixels, columns: Columns, p: &Palette) -> AnyElement {
    let label = |text: &'static str| div().truncate().child(text);
    h_flex()
        .w_full()
        .flex_none()
        .h(HEADER)
        .pr(sp::S5)
        .gap(sp::S4)
        .border_b_1()
        .border_color(p.hairline)
        .text_size(theme::LABEL)
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.dim)
        .child(label("Branch / tag").flex_none().w(px(columns.refs)).pl(sp::S5))
        .child(label("Graph").flex_none().w(graph_width).pl(GRAPH_PAD))
        .child(label("Message").flex_1().min_w_0())
        .when(columns.author, |s| {
            s.child(label("Author").flex_none().w(px(AUTHOR_WIDTH)))
        })
        .when(columns.date, |s| s.child(label("Date").flex_none().w(px(DATE_WIDTH))))
        .when(columns.sha, |s| s.child(label("SHA").flex_none().w(px(SHA_WIDTH))))
        .into_any_element()
}

impl Render for BranchesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let columns = Columns::fitting(style::page_width(window, cx));
        let error = self.data.read(cx).commits.error.clone();
        let Some(commits) = self.built_from.clone() else {
            if let Some(error) = error {
                return widgets::empty_state(IconName::CircleAlert, "The history did not load", error.to_string(), &p);
            }
            return widgets::pane(&p)
                .children((0..9).map(|i| {
                    h_flex()
                        .h(lanes::ROW_HEIGHT)
                        .gap(sp::S4)
                        .px(sp::S5)
                        .child(Skeleton::new().w(px(90.)).h(px(10.)))
                        .child(Skeleton::new().size(px(11.)).rounded_full())
                        .child(Skeleton::new().w(px(200. + 50. * (i % 3) as f32)).h(px(10.)))
                }))
                .into_any_element();
        };
        let count = self.graph.as_ref().map_or(0, |g| g.rows.len());
        if count == 0 {
            return widgets::empty_state(
                IconName::Inbox,
                "No commits",
                "This project has no git history yet, or it is not a git repository.",
                &p,
            );
        }
        let branches = self
            .detail_from
            .as_ref()
            .map_or(0, |d| d.branches.iter().filter(|b| !b.remote).count());
        let mut summary = vec![widgets::counted(commits.commits.len(), "commit")];
        if branches > 0 {
            summary.push(widgets::counted(branches, "local branch"));
        }
        if !commits.wip.is_empty() {
            summary.push(format!(
                "{} with uncommitted work",
                widgets::counted(commits.wip.len(), "worktree")
            ));
        }
        if commits.commits.len() >= super::data::COMMITS_LIMIT {
            summary.push(format!("newest {}", super::data::COMMITS_LIMIT));
        }
        let graph_width = self.graph_width();
        let list = uniform_list(
            "branches-graph",
            count,
            cx.processor(move |this, range: Range<usize>, _window, cx| this.render_rows(range, columns, cx)),
        )
        .track_scroll(&self.scroll)
        .size_full();
        v_flex()
            .size_full()
            .gap(sp::S4)
            .child(
                div()
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .font_features(theme::tabular())
                    .child(summary.join(" · ")),
            )
            .child(
                // As tall as its rows, until the window ends.
                widgets::pane(&p)
                    .flex_shrink(1.)
                    .flex_basis(HEADER + lanes::ROW_HEIGHT * count as f32 + px(2.))
                    .min_h_0()
                    .when(error.is_some(), |s| s.opacity(0.7))
                    .child(header_row(graph_width, columns, &p))
                    .child(
                        div()
                            .id("branches-scroll")
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(list)
                            .vertical_scrollbar(&self.scroll),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_that_was_not_seen_to_commit_is_told_as_a_guess() {
        assert!(made_in(Some("static")).starts_with("Made in"));
        assert!(made_in(Some("inferred")).starts_with("Perhaps made in"));
    }

    #[test]
    fn the_message_keeps_room_at_every_width() {
        for width in [332., 519., 520., 632., 719., 720., 859., 860., 1200.] {
            let c = Columns::fitting(width);
            let shown = [(c.author, AUTHOR_WIDTH), (c.date, DATE_WIDTH), (c.sha, SHA_WIDTH)];
            let fixed: f32 = shown.iter().filter(|(on, _)| *on).map(|(_, w)| w + 8.).sum();
            // Three lanes, the two gaps around the graph and the padding at the end.
            let message = width - c.refs - fixed - 66. - 16. - 12.;
            assert!(message >= 120., "{width}: {message}");
        }
    }

    #[test]
    fn refs_are_told_apart() {
        let remotes: HashSet<String> = ["mine/feature".to_string()].into_iter().collect();
        let refs: Vec<String> = [
            "origin/main",
            "tag: v1.0",
            "HEAD -> main",
            "feat/x",
            "mine/feature",
            "origin/HEAD",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let parsed = parse_refs(&refs, &remotes);
        assert_eq!(
            parsed,
            vec![
                (RefKind::Local { head: true }, "main".into()),
                (RefKind::Local { head: false }, "feat/x".into()),
                (RefKind::Remote, "origin/main".into()),
                (RefKind::Remote, "mine/feature".into()),
                (RefKind::Tag, "v1.0".into()),
            ]
        );
        assert_eq!(
            parse_refs(&["HEAD".to_string()], &HashSet::new()),
            vec![(RefKind::Head, "HEAD".into())]
        );
    }
}
