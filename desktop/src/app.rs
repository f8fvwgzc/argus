//! App bootstrap: windows, menus, key bindings, activation policy, the status item loop.
//!
//! Lifetime: the app starts as a menu-bar app (Accessory, no Dock icon) with a status item,
//! opens the main window (switching to Regular), and keeps running when the window closes
//! (`QuitMode::Explicit`). Quit from the status item, the panel, the app menu or Cmd-Q. The
//! proxy is a LaunchAgent and keeps running after the app quits.
//!
//! Environment (for development and tests):
//! - `ARGUS_DAEMON=http://127.0.0.1:8890`: talk to another daemon (loopback only).
//! - `ARGUS_NO_WINDOW=1`: start in the menu bar only.
//! - `ARGUS_PANEL=menu`: left click opens the status menu instead of the panel.
//! - `ARGUS_DESKTOP_SELFTEST=panel`: click the status item after 3 s and log the panel bounds.
//! - `ARGUS_LOG=debug`: more logging on stderr.

use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui::{
    ActivationPolicy, App, AppContext as _, Bounds, Entity, Global, KeyBinding, Menu, MenuItem, NoAction, Pixels,
    QuitMode, TitlebarOptions, WeakEntity, WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowOptions,
    WindowingRequest, actions, point, px, size,
};
use gpui_component::{Root, TitleBar};

use crate::cli::DaemonAction;
use crate::log::{self, info};
use crate::state::{AppState, Connection, Rail, Section};
use crate::tray::{Tray, TrayCommand};
use crate::ui::chats::ChatData;
use crate::ui::reviewer::ReviewData;
use crate::ui::search::{self, SearchDown, SearchNextTab, SearchPreviousTab, SearchUp};
use crate::ui::settings::SettingsView;
use crate::ui::setup;
use crate::ui::shell::Shell;
use crate::{panel, theme};

actions!(
    argus,
    [
        Quit,
        CloseWindow,
        OpenArgus,
        OpenSettings,
        OpenSetup,
        Refresh,
        ShowOverview,
        ShowChat,
        ShowProjects,
        ShowLive,
        ShowBoard,
        ShowReviews,
        NewChat,
        ToggleSearch,
        ToggleSidebar,
        ToggleList,
        GoBack,
        GoForward,
        ToggleFullScreen
    ]
);

/// App-wide handles (a gpui `Global`).
struct Argus {
    state: Entity<AppState>,
    /// The reviews and the reviewer's settings, shown by both windows.
    reviews: Entity<ReviewData>,
    /// The chats, shown by the main window and the menu-bar panel.
    chats: Entity<ChatData>,
    main_window: Option<WindowHandle<Root>>,
    /// What the main window shows, for the menu's commands.
    shell: Option<WeakEntity<Shell>>,
    settings_window: Option<WindowHandle<Root>>,
    opening: bool,
    opening_settings: bool,
}

impl Global for Argus {}

/// Keeps the status item alive.
struct TrayGlobal(Tray);

impl Global for TrayGlobal {}

/// The shared state entity.
pub fn app_state(cx: &App) -> Entity<AppState> {
    cx.global::<Argus>().state.clone()
}

/// The shared chats.
pub fn chats(cx: &App) -> Entity<ChatData> {
    cx.global::<Argus>().chats.clone()
}

/// Opens the main window, or brings it to the front if it is open.
pub fn open_main_window(cx: &mut App) {
    // Deferred: a key or a menu command runs while its window is being updated, and a window in
    // the middle of an update looks closed.
    cx.defer(open_main_window_now);
}

fn open_main_window_now(cx: &mut App) {
    panel::close(cx);
    if let Some(handle) = cx.global::<Argus>().main_window {
        if handle.update(cx, |_, window, _| window.activate_window()).is_ok() {
            cx.activate(true);
            return;
        }
        cx.global_mut::<Argus>().main_window = None;
    }
    if cx.global::<Argus>().opening {
        return;
    }
    cx.global_mut::<Argus>().opening = true;
    // A Dock icon and the app menu while a window is open.
    cx.set_activation_policy(ActivationPolicy::Regular);

    let state = app_state(cx);
    let reviews = cx.global::<Argus>().reviews.clone();
    let bounds = saved_frame(state.read(cx).prefs.frame, cx)
        .unwrap_or_else(|| Bounds::centered(None, size(px(1180.), px(760.)), cx));
    let options = window_options("Argus", bounds, size(px(940.), px(620.)));
    let task = cx.open_window(options, move |window, cx| {
        let shell = cx.new(|cx| Shell::new(state, reviews, window, cx));
        cx.global_mut::<Argus>().shell = Some(shell.downgrade());
        cx.new(|cx| Root::new(shell, window, cx))
    });
    cx.spawn(async move |cx| {
        let result = task.await;
        cx.update(|cx| {
            cx.global_mut::<Argus>().opening = false;
            match result {
                Ok(handle) => {
                    cx.global_mut::<Argus>().main_window = Some(handle);
                    // An accessory app is not activated by opening a window.
                    cx.activate(true);
                    let _ = handle.update(cx, |_, window, _| window.activate_window());
                    app_state(cx).update(cx, |s, cx| s.set_main_window_visible(true, cx));
                    info!("main window opened");
                }
                Err(error) => info!("could not open the main window: {error:#}"),
            }
        });
    })
    .detach();
}

/// The chrome both windows have: traffic lights over the sidebar, no title bar of their own.
fn window_options(title: &'static str, bounds: Bounds<Pixels>, min: gpui::Size<Pixels>) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(min),
        titlebar: Some(TitlebarOptions {
            title: Some(title.into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(20.), px(15.))),
        }),
        window_background: WindowBackgroundAppearance::Opaque,
        focus: true,
        show: true,
        ..TitleBar::window_options()
    }
}

/// Opens the Settings window on `AppState::settings_page`, or brings it to the front. Callers go
/// through `AppState::select_settings`, which sets the page.
pub fn open_settings_window(cx: &mut App) {
    panel::close(cx);
    if let Some(handle) = cx.global::<Argus>().settings_window {
        if handle.update(cx, |_, window, _| window.activate_window()).is_ok() {
            cx.activate(true);
            return;
        }
        cx.global_mut::<Argus>().settings_window = None;
    }
    if cx.global::<Argus>().opening_settings {
        return;
    }
    cx.global_mut::<Argus>().opening_settings = true;
    cx.set_activation_policy(ActivationPolicy::Regular);
    let state = app_state(cx);
    let reviews = cx.global::<Argus>().reviews.clone();
    let bounds = Bounds::centered(None, size(px(820.), px(600.)), cx);
    let options = window_options("Settings", bounds, size(px(720.), px(520.)));
    let task = cx.open_window(options, move |window, cx| {
        let view = cx.new(|cx| SettingsView::new(state, reviews, window, cx));
        cx.new(|cx| Root::new(view, window, cx))
    });
    cx.spawn(async move |cx| {
        let result = task.await;
        cx.update(|cx| {
            cx.global_mut::<Argus>().opening_settings = false;
            match result {
                Ok(handle) => {
                    cx.global_mut::<Argus>().settings_window = Some(handle);
                    cx.activate(true);
                    let _ = handle.update(cx, |_, window, _| window.activate_window());
                    app_state(cx).update(cx, |s, cx| s.set_settings_open(true, cx));
                    info!("settings window opened");
                }
                Err(error) => info!("could not open the settings window: {error:#}"),
            }
        });
    })
    .detach();
}

/// Opens or closes the search in the main window.
pub fn toggle_search(cx: &mut App) {
    let argus = cx.global::<Argus>();
    let (Some(window), Some(shell)) = (argus.main_window, argus.shell.as_ref().and_then(WeakEntity::upgrade)) else {
        return open_main_window(cx);
    };
    // Deferred: a click in that window is still being handled.
    cx.defer(move |cx| {
        let _ = window.update(cx, |_, window, cx| {
            window.activate_window();
            shell.update(cx, |shell, cx| shell.toggle_search(window, cx));
        });
    });
}

/// The saved frame, when it still lies on a connected display.
fn saved_frame(frame: Option<[f32; 4]>, cx: &App) -> Option<Bounds<Pixels>> {
    let [x, y, w, h] = frame?;
    let bounds = Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
    cx.displays()
        .iter()
        .any(|display| display.bounds().contains(&bounds.center()))
        .then_some(bounds)
}

/// Shows what an icon of the toolbar stands for.
fn show(rail: Rail, cx: &mut App) {
    app_state(cx).update(cx, |s, cx| s.select_rail(rail, cx));
    open_main_window(cx);
}

/// Opens the main window on a section.
pub fn open_section(section: Section, cx: &mut App) {
    app_state(cx).update(cx, |s, cx| s.select_section(section, cx));
    open_main_window(cx);
}

fn handle_tray(command: TrayCommand, cx: &mut App) {
    crate::log::debug!("status item: {command:?}");
    match command {
        TrayCommand::TogglePanel(anchor) => panel::toggle(anchor, app_state(cx), cx),
        TrayCommand::OpenWindow => open_main_window(cx),
        TrayCommand::StartDaemon => app_state(cx).update(cx, |s, cx| s.daemon_action(DaemonAction::Start, cx)),
        TrayCommand::StopDaemon => app_state(cx).update(cx, |s, cx| s.daemon_action(DaemonAction::Stop, cx)),
        TrayCommand::Quit => cx.quit(),
    }
}

/// Keeps the status menu's first line and Start/Stop items in step with the state.
fn sync_tray(state: &Entity<AppState>, cx: &mut App) {
    let s = state.read(cx);
    let (running, line) = match s.connection {
        Connection::Connecting => (None, "Argus: connecting…".to_string()),
        Connection::Down => (Some(false), "Argus: proxy not running".to_string()),
        Connection::Up => (
            Some(true),
            match (
                s.version(),
                s.status.as_ref().and_then(|st| st.port().map(str::to_string)),
            ) {
                (Some(v), Some(port)) => format!("Argus: running v{v} on :{port}"),
                (Some(v), None) => format!("Argus: running v{v}"),
                _ => "Argus: running".to_string(),
            },
        ),
    };
    let menu_mode = std::env::var("ARGUS_PANEL").is_ok_and(|v| v == "menu") || s.prefs.panel.as_deref() == Some("menu");
    if let Some(tray) = cx.try_global::<TrayGlobal>() {
        tray.0.set_status(running, &line);
        tray.0.set_menu_mode(menu_mode);
    }
}

fn run_self_test(cx: &mut App) {
    cx.spawn(async move |cx| {
        cx.background_executor().timer(Duration::from_secs(3)).await;
        cx.update(|cx| match cx.try_global::<TrayGlobal>() {
            Some(tray) => {
                info!("self-test: status item anchor {:?}", tray.0.anchor());
                info!("self-test: clicking the status item");
                tray.0.click_later();
            }
            None => info!("self-test: no status item"),
        });
        cx.background_executor().timer(Duration::from_secs(2)).await;
        cx.update(|cx| {
            info!(
                "self-test: panel open: {}, {} window(s)",
                panel::is_open(cx),
                cx.windows().len()
            )
        });
    })
    .detach();
}

/// Return belongs to what has the focus in a dialog. The library takes it for the whole dialog: it would
/// say yes to a question while "Cancel" has the focus, and close a form as if it had been sent.
fn return_in_dialogs() -> KeyBinding {
    KeyBinding::new("enter", NoAction, Some("Dialog"))
}

/// What every window needs: the components, the colours and the shared state. It opens nothing and asks
/// nothing, so a page can also be drawn into a picture after it.
pub fn install(cx: &mut App) -> (Entity<AppState>, Entity<ReviewData>) {
    gpui_component::init(cx);
    // After the library's own keys: of two for the same place the later one counts.
    cx.bind_keys([return_in_dialogs()]);
    let state = cx.new(AppState::new);
    theme::init(state.read(cx).prefs.appearance, cx);
    let reviews = cx.new(|cx| ReviewData::new(state.clone(), cx));
    let chats = cx.new(|cx| ChatData::new(state.clone(), cx));
    cx.set_global(Argus {
        state: state.clone(),
        reviews: reviews.clone(),
        chats,
        main_window: None,
        shell: None,
        settings_window: None,
        opening: false,
        opening_settings: false,
    });
    (state, reviews)
}

/// Runs the app until the user quits. Call from `main`.
pub fn run() {
    log::init();
    let application = gpui_platform::application()
        .with_assets(gpui_kit_assets::Assets)
        // Start as an accessory app: only the status item shows until a window opens.
        .with_windowing(WindowingRequest::Headless)
        // Never quit because the last window closed; only on `cx.quit()`.
        .with_quit_mode(QuitMode::Explicit);

    // Dock icon click or `open -a Argus` while running with no window visible.
    application.on_reopen(|cx| {
        if cx.has_global::<Argus>() {
            open_main_window(cx);
        }
    });

    application.run(|cx: &mut App| {
        info!("launched (argus-desktop {})", env!("CARGO_PKG_VERSION"));
        let (state, _) = install(cx);

        cx.bind_keys([
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-w", CloseWindow, None),
            KeyBinding::new("cmd-r", Refresh, None),
            KeyBinding::new("cmd-,", OpenSettings, None),
            KeyBinding::new("cmd-1", ShowOverview, None),
            KeyBinding::new("cmd-2", ShowChat, None),
            KeyBinding::new("cmd-3", ShowProjects, None),
            KeyBinding::new("cmd-4", ShowLive, None),
            KeyBinding::new("cmd-5", ShowBoard, None),
            KeyBinding::new("cmd-6", ShowReviews, None),
            KeyBinding::new("cmd-n", NewChat, None),
            KeyBinding::new("cmd-k", ToggleSearch, None),
            KeyBinding::new("up", SearchUp, Some(search::KEY_CONTEXT)),
            KeyBinding::new("down", SearchDown, Some(search::KEY_CONTEXT)),
            KeyBinding::new("tab", SearchNextTab, Some(search::KEY_CONTEXT)),
            KeyBinding::new("shift-tab", SearchPreviousTab, Some(search::KEY_CONTEXT)),
            KeyBinding::new("cmd-b", ToggleSidebar, None),
            KeyBinding::new("ctrl-cmd-s", ToggleSidebar, None),
            KeyBinding::new("cmd-\\", ToggleList, None),
            KeyBinding::new("cmd-[", GoBack, None),
            KeyBinding::new("cmd-]", GoForward, None),
            KeyBinding::new("ctrl-cmd-f", ToggleFullScreen, None),
        ]);
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.on_action(|_: &OpenArgus, cx| open_main_window(cx));
        cx.on_action(|_: &OpenSettings, cx| app_state(cx).update(cx, |s, cx| s.select_settings(None, cx)));
        cx.on_action(|_: &OpenSetup, cx| setup::open(cx));
        cx.on_action(|_: &ToggleSearch, cx| toggle_search(cx));
        cx.on_action(|_: &Refresh, cx| app_state(cx).update(cx, |s, cx| s.refresh(cx)));
        cx.on_action(|_: &ShowOverview, cx| show(Rail::Overview, cx));
        cx.on_action(|_: &ShowChat, cx| show(Rail::Chat, cx));
        cx.on_action(|_: &NewChat, cx| {
            app_state(cx).update(cx, |s, cx| s.new_chat(cx));
            open_main_window(cx);
        });
        cx.on_action(|_: &ShowProjects, cx| show(Rail::Projects, cx));
        cx.on_action(|_: &ShowLive, cx| show(Rail::Live, cx));
        cx.on_action(|_: &ShowBoard, cx| show(Rail::Board, cx));
        cx.on_action(|_: &ShowReviews, cx| show(Rail::Reviews, cx));
        cx.on_action(|_: &ToggleSidebar, cx| app_state(cx).update(cx, |s, cx| s.toggle_sidebar(cx)));
        cx.on_action(|_: &ToggleList, cx| app_state(cx).update(cx, |s, cx| s.toggle_list(cx)));
        cx.on_action(|_: &GoBack, cx| app_state(cx).update(cx, |s, cx| s.go_back(cx)));
        cx.on_action(|_: &GoForward, cx| app_state(cx).update(cx, |s, cx| s.go_forward(cx)));
        // Deferred, like `open_main_window`.
        cx.on_action(|_: &ToggleFullScreen, cx| {
            cx.defer(|cx| {
                if let Some(window) = cx.global::<Argus>().main_window {
                    let _ = window.update(cx, |_, window, _| window.toggle_fullscreen());
                }
            });
        });
        cx.on_action(|_: &CloseWindow, cx| {
            cx.defer(|cx| {
                if let Some(window) = cx.active_window() {
                    let _ = window.update(cx, |_, window, _| window.remove_window());
                }
            });
        });
        cx.set_menus([
            Menu {
                name: "Argus".into(),
                items: vec![
                    MenuItem::action("Settings…", OpenSettings),
                    MenuItem::action("Set Up Argus…", OpenSetup),
                    MenuItem::separator(),
                    MenuItem::action("Quit Argus", Quit),
                ],
                disabled: false,
            },
            Menu {
                name: "File".into(),
                items: vec![MenuItem::action("New Chat", NewChat)],
                disabled: false,
            },
            Menu {
                name: "View".into(),
                items: vec![
                    MenuItem::action("Overview", ShowOverview),
                    MenuItem::action("Chat", ShowChat),
                    MenuItem::action("Projects", ShowProjects),
                    MenuItem::action("Live", ShowLive),
                    MenuItem::action("Board", ShowBoard),
                    MenuItem::action("Code review", ShowReviews),
                    MenuItem::separator(),
                    MenuItem::action("Search…", ToggleSearch),
                    MenuItem::action("Back", GoBack),
                    MenuItem::action("Forward", GoForward),
                    MenuItem::action("Show or Hide Sidebar", ToggleSidebar),
                    MenuItem::action("Show or Hide List", ToggleList),
                    MenuItem::action("Refresh", Refresh),
                    MenuItem::separator(),
                    MenuItem::action("Enter Full Screen", ToggleFullScreen),
                ],
                disabled: false,
            },
            Menu {
                name: "Window".into(),
                items: vec![MenuItem::action("Close Window", CloseWindow)],
                disabled: false,
            },
        ]);

        cx.on_window_closed(|cx, window_id| {
            let is = |handle: Option<WindowHandle<Root>>| handle.is_some_and(|h| h.window_id() == window_id);
            let argus = cx.global_mut::<Argus>();
            if is(argus.main_window) {
                (argus.main_window, argus.shell) = (None, None);
                app_state(cx).update(cx, |s, cx| s.set_main_window_visible(false, cx));
                info!("main window closed: Argus keeps running in the menu bar");
            } else if is(argus.settings_window) {
                argus.settings_window = None;
                app_state(cx).update(cx, |s, cx| s.set_settings_open(false, cx));
            } else {
                return;
            }
            let argus = cx.global::<Argus>();
            if argus.main_window.is_none() && argus.settings_window.is_none() {
                // Back to menu-bar only: no Dock icon.
                cx.set_activation_policy(ActivationPolicy::Accessory);
            }
        })
        .detach();

        cx.on_app_quit(|_| {
            info!("quitting");
            async {}
        })
        .detach();

        // Status item: AppKit callbacks only send; this task applies the commands.
        let (commands, mut command_stream) = mpsc::unbounded::<TrayCommand>();
        match Tray::install(commands) {
            Some(tray) => {
                cx.set_global(TrayGlobal(tray));
                info!("status item installed");
            }
            None => info!("status item not available on this platform"),
        }
        cx.spawn(async move |cx| {
            while let Some(command) = command_stream.next().await {
                cx.update(|cx| handle_tray(command, cx));
            }
        })
        .detach();
        sync_tray(&state, cx);
        cx.observe(&state, |state, cx| sync_tray(&state, cx)).detach();
        setup::init(&state, cx);

        if std::env::var_os("ARGUS_NO_WINDOW").is_none() {
            open_main_window(cx);
        }
        if std::env::var("ARGUS_DESKTOP_SELFTEST").is_ok_and(|v| v == "panel") {
            run_self_test(cx);
        }
    });
}

#[cfg(test)]
mod tests {
    use gpui::{KeyContext, Keymap, Keystroke};

    use super::*;

    #[test]
    fn return_in_a_dialog_is_left_to_what_has_the_focus() {
        // The library's keys, in its order: a field has its own Return, and passes it on.
        let mut keys = Keymap::new(vec![
            KeyBinding::new("escape", CloseWindow, Some("Dialog")),
            KeyBinding::new("enter", Quit, Some("Dialog")),
            KeyBinding::new("enter", Refresh, Some("Input")),
        ]);
        let does = |keys: &Keymap, key: &'static str, place: &[&str]| -> Vec<&'static str> {
            let place: Vec<_> = place.iter().map(|p| KeyContext::parse(p).unwrap()).collect();
            let (found, _) = keys.bindings_for_input(&[Keystroke::parse(key).unwrap()], &place);
            found.iter().map(|binding| binding.action().name()).collect()
        };
        assert_eq!(does(&keys, "enter", &["Dialog"]), ["argus::Quit"]);

        keys.add_bindings([return_in_dialogs()]);
        assert!(does(&keys, "enter", &["Dialog"]).is_empty());
        assert_eq!(does(&keys, "enter", &["Dialog", "Input"]), ["argus::Refresh"]);
        assert_eq!(does(&keys, "escape", &["Dialog"]), ["argus::CloseWindow"]);
        assert!(does(&keys, "enter", &[]).is_empty());
    }
}
