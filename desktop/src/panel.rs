//! The menu-bar panel: a 360 px `WindowKind::PopUp` (a non-activating `NSPanel`) right under
//! the status item, like JetBrains Toolbox. It shows the proxy pill with Start/Stop, the
//! net tokens kept out of requests today, the chat that waits for an answer, the most recent
//! projects with state dots, "Open Argus", the update badge and a "…" menu with Quit. It closes when
//! it loses focus.
//!
//! Positioning: gpui places a window by its top-left corner relative to the top-left of the
//! display given by `display_id` (`setFrameTopLeftPoint`), so the status item's frame is
//! converted to that space in `tray.rs` ([`Anchor`]). If the item's position cannot be read the
//! status item opens its `NSMenu` instead (same commands), and users can pick the menu for
//! good with `"panel": "menu"` in `~/.argus/desktop.json`.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, DisplayId, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind, WindowOptions, div, point, px, size,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::menu::DropdownMenu as _;
use gpui_component::{Disableable as _, Icon, Root, Sizable as _, h_flex, v_flex};

use crate::api::models::SessionRow;
use crate::app::{OpenArgus, OpenSettings, Quit};
use crate::cli::DaemonAction;
use crate::log::{debug, info};
use crate::state::{AppState, Connection, SettingsPage};
use crate::theme::{self, Palette};
use crate::tray::Anchor;
use crate::ui::chats::data::ChatData;
use crate::ui::chats::words;
use crate::ui::icons;
use crate::ui::projects::style;
use crate::ui::widgets::{self, DotState};

/// Panel width.
pub const WIDTH: f32 = 360.;
/// Panel height (content is laid out to fit).
pub const HEIGHT: f32 = 380.;
/// Gap between the menu bar and the panel.
const GAP: f32 = 4.;
/// Projects listed, and how many fit under a chat that waits.
const TOP_PROJECTS: usize = 5;
const PROJECTS_UNDER_A_CHAT: usize = 3;
/// A toggle this soon after the panel closed itself is the click that closed it.
const REOPEN_GUARD: Duration = Duration::from_millis(250);

/// Open/closed bookkeeping (a gpui `Global`).
#[derive(Default)]
pub struct PanelState {
    window: Option<WindowHandle<Root>>,
    opening: bool,
    closed_at: Option<Instant>,
}

impl gpui::Global for PanelState {}

/// Opens the panel under `anchor`, or closes it if it is open.
pub fn toggle(anchor: Anchor, state: Entity<AppState>, cx: &mut App) {
    let panel = cx.default_global::<PanelState>();
    if panel.opening {
        return;
    }
    if let Some(handle) = panel.window {
        close(cx);
        debug!("panel closed by the status item {handle:?}");
        return;
    }
    if panel.closed_at.is_some_and(|at| at.elapsed() < REOPEN_GUARD) {
        // The click on the status item took focus from the panel, which closed it already.
        return;
    }
    open(anchor, state, cx);
}

/// Closes the panel if it is open.
pub fn close(cx: &mut App) {
    let panel = cx.default_global::<PanelState>();
    panel.closed_at = Some(Instant::now());
    if let Some(handle) = panel.window.take() {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
}

/// True while the panel is on screen.
pub fn is_open(cx: &App) -> bool {
    cx.try_global::<PanelState>().is_some_and(|p| p.window.is_some())
}

/// Bounds of the panel for an anchor: centred under the item, kept on the screen.
pub fn bounds_for(anchor: Anchor, display_width: Option<f32>) -> Bounds<gpui::Pixels> {
    let mut x = anchor.center_x - WIDTH / 2.;
    if let Some(width) = display_width {
        x = x.min(width - WIDTH - 8.);
    }
    let x = x.max(8.);
    Bounds {
        origin: point(px(x), px(anchor.bottom + GAP)),
        size: size(px(WIDTH), px(HEIGHT)),
    }
}

/// What Argus kept out of the requests of sessions, less what it added to them, and how many
/// sessions there are. The net can be below 0, and is then no saving.
fn net_saved<'a>(sessions: impl Iterator<Item = &'a SessionRow>) -> (i64, i64) {
    sessions.fold((0, 0), |(net, count), row| {
        (net + row.removed_tokens_sent - row.added_tokens_sent, count + 1)
    })
}

/// The net in words: the value and its label. A session counts whole, with the days before today
/// too, and the label says so.
fn saved_words(net: i64) -> (String, &'static str) {
    if net < 0 {
        (style::compact(-net), "Added in today's sessions")
    } else {
        (style::compact(net), "Saved in today's sessions")
    }
}

fn open(anchor: Anchor, state: Entity<AppState>, cx: &mut App) {
    let display_id = DisplayId::new(anchor.display_id as u64);
    let display_width = cx.find_display(display_id).map(|d| f32::from(d.bounds().size.width));
    let bounds = bounds_for(anchor, display_width);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        kind: WindowKind::PopUp,
        focus: true,
        show: true,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        display_id: Some(display_id),
        window_background: WindowBackgroundAppearance::Opaque,
        ..Default::default()
    };
    cx.default_global::<PanelState>().opening = true;
    let task = cx.open_window(options, move |window, cx| {
        window.set_native_titlebar_visibility(false);
        let view = cx.new(|cx| PanelView::new(state, window, cx));
        cx.new(|cx| Root::new(view, window, cx))
    });
    cx.spawn(async move |cx| {
        let result = task.await;
        cx.update(|cx| {
            let panel = cx.default_global::<PanelState>();
            panel.opening = false;
            match result {
                Ok(handle) => {
                    panel.window = Some(handle);
                    crate::app::chats(cx).update(cx, |chats, cx| chats.follow(cx));
                    let _ = handle.update(cx, |_, window, _| window.activate_window());
                    info!(
                        "panel opened at x {:.0}, y {:.0} ({}x{}) on display {}",
                        f32::from(bounds.origin.x),
                        f32::from(bounds.origin.y),
                        WIDTH,
                        HEIGHT,
                        anchor.display_id
                    );
                }
                Err(error) => info!("could not open the panel: {error:#}"),
            }
        });
    })
    .detach();
}

/// The panel's content.
pub struct PanelView {
    state: Entity<AppState>,
    chats: Entity<ChatData>,
    _subscriptions: Vec<Subscription>,
}

impl PanelView {
    /// Entry point (same pattern as the sections, see `ui/mod.rs`).
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let chats = crate::app::chats(cx);
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.observe(&chats, |_, _, cx| cx.notify()),
            cx.observe_window_appearance(window, |_, _, cx| theme::sync(cx)),
            cx.observe_window_activation(window, |_, window, cx| {
                if !window.is_window_active() {
                    // Lost focus: close on the next turn (not while the window is updating).
                    cx.defer(|cx| {
                        if is_open(cx) {
                            close(cx);
                            debug!("panel closed: lost focus");
                        }
                    });
                }
            }),
        ];
        Self {
            state,
            chats,
            _subscriptions: subscriptions,
        }
    }

    fn header(&self, cx: &Context<Self>) -> AnyElement {
        let p = theme::palette(cx);
        let state = self.state.read(cx);
        let (dot, text) = match state.connection {
            Connection::Connecting => (DotState::Unknown, "Connecting…"),
            Connection::Down => (DotState::Down, "Proxy not running"),
            Connection::Up => (DotState::Up, "Proxy running"),
        };
        let version = state.version().filter(|_| state.connection == Connection::Up);
        let busy = state.daemon_busy;
        let action = if state.connection == Connection::Up {
            DaemonAction::Stop
        } else {
            DaemonAction::Start
        };
        let button_state = self.state.clone();
        let mut button = Button::new("panel-proxy")
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .label(match (busy, action) {
                (Some(running), _) => running.progress(),
                (None, DaemonAction::Stop) => "Stop",
                _ => "Start",
            })
            .loading(busy.is_some())
            .disabled(busy.is_some() || state.connection == Connection::Connecting)
            .on_click(move |_, _, cx| button_state.update(cx, |s, cx| s.daemon_action(action, cx)));
        button = if action == DaemonAction::Start {
            button.primary()
        } else {
            button.ghost()
        };
        h_flex()
            .gap(theme::SM)
            .child(widgets::state_dot("panel-dot", dot, &p))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_baseline()
                    .gap(theme::ICON_GAP)
                    .child(
                        div()
                            .truncate()
                            .text_size(theme::BODY)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(text),
                    )
                    .children(version.map(|version| {
                        div()
                            .text_size(theme::LABEL)
                            .text_color(p.dim)
                            .child(format!("v{version}"))
                    })),
            )
            .child(button)
            .into_any_element()
    }

    fn today(&self, cx: &Context<Self>) -> AnyElement {
        let p = theme::palette(cx);
        let state = self.state.read(cx);
        let today = widgets::local_day(widgets::unix_now());
        let (net, sessions) = state.status.as_ref().map_or((0, 0), |s| {
            net_saved(s.foreground_sessions().filter(|row| {
                let at = if row.finished_at > 0 {
                    row.finished_at
                } else {
                    row.started_at
                };
                at > 0 && widgets::local_day(at) == today
            }))
        });
        let (saved, label) = match &state.status {
            Some(_) => saved_words(net),
            None => (widgets::UNKNOWN.to_string(), saved_words(0).1),
        };
        let stat = |value: String, label: &'static str| {
            v_flex()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(theme::TITLE)
                        .font_weight(FontWeight::SEMIBOLD)
                        .font_features(theme::tabular())
                        .child(value),
                )
                .child(div().text_size(theme::CAPTION).text_color(p.dim).child(label))
        };
        h_flex()
            .gap(px(40.))
            .child(stat(saved, label))
            .child(stat(widgets::n(sessions), "Sessions finished"))
            .into_any_element()
    }

    /// The chat that waits for an answer; several of them share the row.
    fn waiting(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let p = theme::palette(cx);
        let chats = self.chats.read(cx);
        let (id, name, does) = words::waiting(chats.open())?;
        // Its project, so that the list beside the chat has it.
        let project = chats.chat(&id).and_then(|chat| chat.project_id.clone());
        let state = self.state.clone();
        let row = Row {
            id: "panel-chat".into(),
            icon: icons::messages(),
            name,
            note: does.into(),
            dot: DotState::NeedsYou,
        };
        let row = row.build(&p, move |cx| {
            state.update(cx, |s, cx| s.open_chat(id.clone(), project.as_deref(), cx))
        });
        Some(row.into_any_element())
    }

    fn projects(&self, top: usize, cx: &Context<Self>) -> AnyElement {
        let p = theme::palette(cx);
        let state = self.state.read(cx);
        let mut list = v_flex().gap(px(1.));
        let projects = state.projects_sorted();
        if projects.is_empty() {
            let note = match state.projects_supported {
                Some(false) => "Projects need Argus 0.1 or later.",
                _ if !state.main_window_visible && state.projects.is_none() => "Open Argus to load projects.",
                _ => "No projects yet.",
            };
            list = list.child(div().text_size(theme::CAPTION).text_color(p.dim).child(note));
        }
        for project in projects.into_iter().take(top) {
            let id: SharedString = project.id.clone().into();
            let row = Row {
                id: format!("panel-project-{id}").into(),
                icon: icons::folder(),
                name: project.name.clone().into(),
                note: match project.running {
                    0 => "".into(),
                    running => format!("{running} running").into(),
                },
                dot: state.project_dot(project),
            };
            let state = self.state.clone();
            list = list.child(row.build(&p, move |cx| {
                state.update(cx, |s, cx| s.select_project_sessions(id.clone(), cx))
            }));
        }
        v_flex()
            .gap(theme::XS)
            .child(div().text_size(theme::CAPTION).text_color(p.dim).child("Projects"))
            .child(list)
            .into_any_element()
    }

    fn footer(&self, cx: &Context<Self>) -> AnyElement {
        let p = theme::palette(cx);
        let state = self.state.read(cx);
        let update = state
            .update
            .as_ref()
            .filter(|u| u.available)
            .map(|u| u.latest.clone().unwrap_or_default());
        h_flex()
            .flex_none()
            .h(theme::TITLEBAR)
            .px(theme::MD)
            .gap(theme::SM)
            .border_t_1()
            .border_color(p.hairline)
            .child(
                Button::new("panel-open")
                    .primary()
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .label("Open Argus")
                    .on_click(|_, _, cx| crate::app::open_main_window(cx)),
            )
            .children(update.map(|latest| {
                Button::new("panel-update")
                    .ghost()
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .icon(icons::download())
                    .label(if latest.is_empty() {
                        "Update".to_string()
                    } else {
                        format!("Update {latest}")
                    })
                    .on_click(|_, _, cx| {
                        crate::app::app_state(cx).update(cx, |s, cx| s.select_settings(SettingsPage::Updates, cx))
                    })
            }))
            .child(div().flex_1())
            .child(
                Button::new("panel-more")
                    .ghost()
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .icon(icons::more())
                    .dropdown_menu(|menu, _, _| {
                        menu.menu("Open Argus", Box::new(OpenArgus))
                            .menu("Settings…", Box::new(OpenSettings))
                            .separator()
                            .menu("Quit Argus", Box::new(Quit))
                    }),
            )
            .into_any_element()
    }
}

/// A row that opens its page in the main window.
struct Row {
    id: SharedString,
    icon: Icon,
    name: SharedString,
    note: SharedString,
    dot: DotState,
}

impl Row {
    fn build(self, p: &Palette, select: impl Fn(&mut App) + 'static) -> impl IntoElement {
        let (hover, dot_id) = (p.hover, SharedString::from(format!("{}-dot", self.id)));
        h_flex()
            .id(self.id)
            .gap(theme::ICON_GAP)
            .h(px(28.))
            .mx(-theme::SM)
            .px(theme::SM)
            .rounded(theme::RADIUS_ROW)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .on_click(move |_, _, cx| {
                select(cx);
                crate::app::open_main_window(cx);
            })
            .child(self.icon.size(px(14.)).flex_none().text_color(p.dim))
            .child(div().flex_1().min_w_0().truncate().child(self.name))
            .children((!self.note.is_empty()).then(|| {
                div()
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .font_features(theme::tabular())
                    .child(self.note)
            }))
            .child(widgets::state_dot(dot_id, self.dot, p))
    }
}

impl Render for PanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let header = self.header(cx);
        let today = self.today(cx);
        let waiting = self.waiting(cx);
        let top = match waiting {
            Some(_) => PROJECTS_UNDER_A_CHAT,
            None => TOP_PROJECTS,
        };
        let projects = self.projects(top, cx);
        let footer = self.footer(cx);
        v_flex()
            .size_full()
            .bg(p.window)
            .border_1()
            .border_color(p.hairline)
            .text_size(theme::MESSAGE)
            .text_color(p.ink)
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .gap(theme::XL)
                    .p(theme::LG)
                    .child(header)
                    .child(today)
                    .children(waiting)
                    .child(projects),
            )
            .child(footer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_saved_are_what_is_left_after_what_was_added() {
        let row = |removed_tokens_sent, added_tokens_sent| SessionRow {
            removed_tokens_sent,
            added_tokens_sent,
            ..Default::default()
        };
        let sessions = [row(120_000, 20_000), row(0, 1_756), row(5_000, 0)];
        assert_eq!(net_saved(sessions.iter()), (103_244, 3));
        assert_eq!(saved_words(103_244), ("103K".into(), "Saved in today's sessions"));
        // More added than removed is not a saving, and is not hidden as one of 0.
        let (net, _) = net_saved(sessions[1..2].iter());
        assert_eq!(saved_words(net), ("1.8K".into(), "Added in today's sessions"));
        assert_eq!(saved_words(0), ("0".into(), "Saved in today's sessions"));
    }

    #[test]
    fn the_panel_sits_under_the_item_and_stays_on_screen() {
        let anchor = Anchor {
            display_id: 1,
            center_x: 1000.,
            bottom: 24.,
        };
        let b = bounds_for(anchor, Some(1512.));
        assert_eq!(f32::from(b.origin.x), 1000. - WIDTH / 2.);
        assert_eq!(f32::from(b.origin.y), 24. + GAP);
        let right_edge = bounds_for(
            Anchor {
                center_x: 1500.,
                ..anchor
            },
            Some(1512.),
        );
        assert_eq!(f32::from(right_edge.origin.x), 1512. - WIDTH - 8.);
        let left_edge = bounds_for(
            Anchor {
                center_x: 10.,
                ..anchor
            },
            None,
        );
        assert_eq!(f32::from(left_edge.origin.x), 8.);
    }
}
