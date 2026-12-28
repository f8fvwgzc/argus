//! "Set up Argus" (DESIGN.md section 12): the page of an app from the .dmg, which brings the
//! engine (the `argus` command-line tool and proxy) and installs it. Four steps: install the
//! engine, connect Codex, shorten what its commands print, connect an AI. Only the first one is
//! needed, and nothing is installed or changed before its button is pressed.
//!
//! It opens by itself when no engine is installed or the app brings a newer one, and from the
//! app's menu. An app without the engine inside (built with bundle-macos.sh alone) has no such
//! page.

use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, Global, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, Sizable as _, h_flex, v_flex};

use crate::api::models::coerce;
use crate::api::providers::{Provider, ProvidersResponse, providers_path};
use crate::cli::{self, CliError, CodexStatus, DaemonStatus, Engine, WrapStatus};
use crate::log::info;
use crate::state::{AppState, SettingsPage};
use crate::theme::{self, Palette};
use crate::ui::parts;
use crate::ui::prompts::pre_block;
use crate::ui::settings::{REPLACE_TITLE, ask, connect_args, replace_text, wrap_args};
use crate::ui::widgets::{self, DotState, Tone};

/// A daemon that just started looks at the CLIs first; ask again after this long, this often.
const PROVIDERS_AGAIN: Duration = Duration::from_secs(1);
const PROVIDERS_TRIES: usize = 15;

struct SetupGlobal(Entity<SetupView>);

impl Global for SetupGlobal {}

/// The engine inside this app and what is installed now. Blocks.
fn find_engine() -> Option<Engine> {
    Engine::find(&std::env::current_exe().ok()?, cli::home_dir().as_deref())
}

/// Looks for the engine inside this app and opens the page when it has to be installed.
pub fn init(state: &Entity<AppState>, cx: &mut App) {
    let state = state.clone();
    cx.spawn(async move |cx| {
        let find = cx.background_spawn(async { find_engine() });
        let Some(engine) = find.await else { return };
        cx.update(|cx| {
            let open = engine.is_wanted();
            info!(
                "setup: the app brings argus {}, installed {:?}, another build: {}",
                Engine::VERSION,
                engine.installed,
                engine.other_build
            );
            let view = cx.new(|_| SetupView::new(state.clone(), engine, open));
            cx.set_global(SetupGlobal(view));
            // The window draws what is here now.
            state.update(cx, |_, cx| cx.notify());
        });
    })
    .detach();
}

/// The page while it is open, to be drawn over the main window.
pub fn opened(cx: &App) -> Option<Entity<SetupView>> {
    let view = &cx.try_global::<SetupGlobal>()?.0;
    view.read(cx).open.then(|| view.clone())
}

/// Opens the page again; an app without an engine inside says where to get one.
pub fn open(cx: &mut App) {
    match cx.try_global::<SetupGlobal>().map(|setup| setup.0.clone()) {
        Some(view) => view.update(cx, |view, cx| view.show(cx)),
        None => crate::app::app_state(cx).update(cx, |state, cx| {
            let text = "This copy of Argus brings no engine to install. Use the one from the disk image.";
            state.say(text, Tone::Neutral, cx);
        }),
    }
    crate::app::open_main_window(cx);
}

/// How a step stands: a dot with a word, what it is for now, its button, and a warning below.
#[derive(Debug, Clone, PartialEq)]
struct Step {
    dot: DotState,
    word: &'static str,
    text: String,
    button: Option<&'static str>,
    warning: Option<String>,
}

impl Step {
    fn new(dot: DotState, word: &'static str, text: impl Into<String>, button: Option<&'static str>) -> Self {
        Self {
            dot,
            word,
            text: text.into(),
            button,
            warning: None,
        }
    }

    /// A step that needs the engine first.
    fn later(text: &str) -> Self {
        Self::new(DotState::Unknown, "After the engine", text, None)
    }
}

const ENGINE_TEXT: &str = "The engine sits between Codex and its model and gives every model the graph of your code. \
                           It is copied to ~/.local/bin, and it starts when you log in.";
/// What replacing a running engine does, after "The update", "Installing it again" or "This".
pub const STOPS: &str = "pauses Codex's requests for a few seconds and stops the chats, the work on issues and the \
                     reviews that run now.";
const CODEX_TEXT: &str = "Codex's model requests then go through Argus, which shortens them and adds what the graph \
                          knows. Argus writes these lines into Codex's config.toml and keeps a backup:";
const WRAP_TEXT: &str = "Codex reads everything its commands print. Argus can run them for Codex and hand it a short \
                         version: the tests that failed, one line per commit. The whole output stays in a file Codex \
                         can open. Argus adds a hook to Codex's hooks.json for it.";
const AI_TEXT: &str = "Choose which AI discusses, plans, works and reviews: Codex, Claude, or an API with your key.";

fn engine_step(engine: &Engine, busy: bool, failed: bool) -> Step {
    let version = Engine::VERSION;
    if busy {
        return Step::new(
            DotState::Working,
            "Installing",
            "This can take a minute.",
            Some("Install"),
        );
    }
    let Some(installed) = engine.installed.as_deref() else {
        let (dot, button) = match failed {
            true => (DotState::Down, "Try again"),
            false => (DotState::NeedsYou, "Install"),
        };
        return Step::new(dot, "Not installed", ENGINE_TEXT, Some(button));
    };
    let name = match installed {
        "" => "An older Argus".to_string(),
        version => format!("Argus {version}"),
    };
    if engine.is_outdated() {
        let text = format!("{name} is installed, which is newer than the one in this app ({version}).");
        return Step::new(DotState::Up, "Installed", text, None);
    }
    let (text, dot, word, button) = if !engine.is_wanted() {
        let text = format!("{name} is installed. Installing it again {STOPS}");
        (text, DotState::Up, "Installed", "Install again")
    } else if engine.other_build && installed == version {
        let text = format!("{name} is installed, but not the build that belongs to this app. The update {STOPS}");
        (text, DotState::NeedsYou, "Update ready", "Update")
    } else {
        let text = format!("{name} is installed. The update {STOPS}");
        (text, DotState::NeedsYou, "Update ready", "Update")
    };
    match failed {
        true => Step::new(DotState::Down, "Not updated", text, Some("Try again")),
        false => Step::new(dot, word, text, Some(button)),
    }
}

/// The button of the step when another address is there: it asks first.
const REPLACE: &str = "Replace and connect…";

/// `installed`: whether Codex is on this Mac, as far as it is known. Whatever the step says,
/// it warns when the company's list of MCP servers keeps Codex from the graph tools.
fn codex_step(engine: bool, installed: Option<bool>, codex: Option<&CodexStatus>, busy: bool, failed: bool) -> Step {
    if !engine {
        return Step::later("Codex's model requests go through Argus then.");
    }
    Step {
        warning: codex.and_then(CodexStatus::mcp_blocked).map(str::to_string),
        ..codex_stands(installed, codex, busy, failed)
    }
}

/// The Connect Codex step once the engine is there.
fn codex_stands(installed: Option<bool>, codex: Option<&CodexStatus>, busy: bool, failed: bool) -> Step {
    if let Some(c) = codex {
        // Another provider or a company setting decides: no button, as connecting changes nothing.
        if let Some(why) = c.blocked() {
            let then = match c.connected {
                true => "Argus's line in Codex's config.toml has no effect. Settings > Codex can remove it.",
                false => "Connecting would change nothing, so it is not offered.",
            };
            return Step::new(DotState::Idle, "Not through Argus", format!("{why} {then}"), None);
        }
        if c.through_argus() {
            let more = c.next.as_ref().map(|more| format!(" {more}"));
            let text = format!("Codex's model requests go through Argus.{}", more.unwrap_or_default());
            return Step::new(DotState::Up, "Connected", text, None);
        }
    }
    if installed == Some(false) {
        let text = "Codex is not installed on this Mac. Once it is, connect it in Settings > Codex.";
        return Step::new(DotState::Idle, "Not installed", text, None);
    }
    let (dot, word) = match (busy, failed) {
        (true, _) => (DotState::Working, "Connecting"),
        (false, true) => (DotState::Down, "Not connected"),
        (false, false) => (DotState::Idle, "Optional"),
    };
    match codex {
        None if failed => Step::new(dot, word, CODEX_TEXT, Some("Try again")),
        None => Step::new(DotState::Unknown, "Checking", CODEX_TEXT, None),
        Some(c) => match c.other_url() {
            None => Step::new(dot, word, CODEX_TEXT, Some("Connect")),
            // Argus's own line for another port: nothing of the user's is replaced.
            Some(other) if c.other_argus => {
                let text = format!(
                    "Codex's config.toml has Argus's line for another port ({other}). Connecting points it at this \
                     port, with these lines:"
                );
                Step::new(dot, word, text, Some("Connect"))
            }
            Some(other) => {
                let back = match c.other_kept {
                    true => "Disconnecting puts it back:",
                    false => "Only the backup keeps the old line:",
                };
                let text = format!(
                    "Codex sends its model requests to {other} now. Connecting asks first, then replaces that \
                     address with these lines in Codex's config.toml and keeps a backup. {back}"
                );
                Step::new(dot, word, text, Some(REPLACE))
            }
        },
    }
}

/// The button of a hook that waits for the person's trust in Codex.
const LOOK_AGAIN: &str = "Check again";

/// `None` for a CLI that cannot shorten what commands print.
fn wrap_step(engine: bool, codex: Option<&CodexStatus>, busy: bool, failed: bool) -> Option<Step> {
    if !engine {
        return Some(Step::later(
            "What Codex's commands print gets shorter then, before Codex reads it.",
        ));
    }
    let Some(codex) = codex else {
        return Some(Step::new(DotState::Unknown, "Checking", WRAP_TEXT, None));
    };
    let WrapStatus {
        on,
        blocked,
        todo,
        beside,
        ..
    } = codex.wrap.as_ref()?;
    let mut step = match (on, blocked, todo) {
        _ if busy => Step::new(DotState::Working, "Turning on", WRAP_TEXT, Some("Turn on")),
        (true, Some(why), _) => Step::new(DotState::Idle, "On, without effect", why, None),
        (false, Some(why), _) => Step::new(DotState::Idle, "Not available", why, None),
        (true, None, Some(todo)) => Step::new(DotState::NeedsYou, "Trust it in Codex", todo, Some(LOOK_AGAIN)),
        (true, None, None) => {
            let text = "Codex reads a short version of what its commands print. Settings > Codex turns it off.";
            Step::new(DotState::Up, "On", text, None)
        }
        (false, None, _) if failed => Step::new(DotState::Down, "Not turned on", WRAP_TEXT, Some("Try again")),
        (false, None, _) => Step::new(DotState::Idle, "Optional", WRAP_TEXT, Some("Turn on")),
    };
    step.warning = beside.clone();
    Some(step)
}

fn ai_step(engine: bool, providers: &[Provider]) -> Step {
    if !engine {
        return Step::later(AI_TEXT);
    }
    let ready = providers.iter().filter(|p| p.enabled && p.state == "ready");
    let ready: Vec<&str> = ready.map(|p| p.name.as_str()).collect();
    if ready.is_empty() {
        return Step::new(DotState::Idle, "Optional", AI_TEXT, Some("Open Settings"));
    }
    let text = format!("Ready: {}. {AI_TEXT}", ready.join(", "));
    Step::new(DotState::Up, "Connected", text, Some("Open Settings"))
}

/// `argus install`, on the port of an address the user has set; else the engine knows its own.
/// An update leaves the start at login as it is: `argus install` keeps a login item that is there.
fn install_args(set_address: Option<&str>, update: bool) -> Vec<String> {
    let port = set_address.and_then(|url| url.rsplit(':').next()?.parse::<u16>().ok());
    let mut args = vec!["install".to_string()];
    if let Some(port) = port {
        args.extend(["--port".to_string(), port.to_string()]);
    }
    if update {
        args.push("--no-login-item".to_string());
    }
    args
}

/// The reason alone: the page says what was tried.
fn reason(error: &CliError) -> String {
    match error {
        CliError::Failed { message, .. } => message.clone(),
        other => other.to_string(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Busy {
    Install,
    Connect,
    Wrap,
}

/// The page.
pub struct SetupView {
    state: Entity<AppState>,
    open: bool,
    engine: Engine,
    codex: Option<CodexStatus>,
    providers: Option<Vec<Provider>>,
    busy: Option<Busy>,
    /// Why the last press of a button did not work, shown in its step.
    error: Option<(Busy, String)>,
    /// What the engine said when it was installed.
    note: Option<String>,
}

impl SetupView {
    fn new(state: Entity<AppState>, engine: Engine, open: bool) -> Self {
        Self {
            state,
            open,
            engine,
            codex: None,
            providers: None,
            busy: None,
            error: None,
            note: None,
        }
    }

    /// Opens the page with what is installed now: the app may run for weeks, and the engine is
    /// also updated in Settings and from a terminal.
    fn show(&mut self, cx: &mut Context<Self>) {
        let find = cx.background_spawn(async { find_engine() });
        cx.spawn(async move |this, cx| {
            let engine = find.await;
            this.update(cx, |this, cx| {
                // While one is being installed the page is open and says so.
                if this.busy.is_none() {
                    (this.error, this.note) = (None, None);
                    this.engine = engine.unwrap_or_else(|| this.engine.clone());
                    if !this.engine.is_wanted() {
                        this.look(cx);
                    }
                }
                this.set_open(true, cx);
            })
            .ok();
        })
        .detach();
    }

    fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.open = open;
        // The main window is drawn again with the state.
        self.state.update(cx, |_, cx| cx.notify());
    }

    /// Reads what the steps after the engine show.
    fn look(&mut self, cx: &mut Context<Self>) {
        let status = cli::spawn::<CodexStatus>(cx, None, vec!["codex".into(), "status".into()]);
        cx.spawn(async move |this, cx| {
            let status = status.await;
            this.update(cx, |this, cx| {
                match status {
                    Ok(status) => this.codex = Some(status),
                    Err(error) => this.error = Some((Busy::Connect, reason(&error))),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        let client = self.state.read(cx).client();
        cx.spawn(async move |this, cx| {
            for _ in 0..PROVIDERS_TRIES {
                let client = client.clone();
                let answer = cx
                    .background_spawn(async move { client.get::<ProvidersResponse>(providers_path()) })
                    .await;
                let found = answer.map(|a| a.providers).unwrap_or_default();
                let settled = !found.is_empty() && found.iter().all(|p| p.state != "checking");
                let shown = this.update(cx, |this, cx| {
                    this.providers = (!found.is_empty()).then_some(found);
                    cx.notify();
                });
                if settled || shown.is_err() {
                    return;
                }
                cx.background_executor().timer(PROVIDERS_AGAIN).await;
            }
        })
        .detach();
    }

    /// Runs `argus install` of this app's own engine.
    fn install(&mut self, cx: &mut Context<Self>) {
        (self.busy, self.error, self.note) = (Some(Busy::Install), None, None);
        cx.notify();
        info!("setup: installing argus {}", Engine::VERSION);
        let helper = self.engine.helper.clone();
        let set_address = self.state.read(cx).set_address();
        let args = install_args(set_address.as_deref(), self.engine.installed.is_some());
        // Also after a failure: the old one is back then, or none is installed.
        let run = cx.background_spawn(async move { (cli::run_blocking(&helper, &args), find_engine()) });
        cx.spawn(async move |this, cx| {
            let (answer, engine) = run.await;
            this.update(cx, |this, cx| {
                this.busy = None;
                this.engine = engine.unwrap_or_else(|| this.engine.clone());
                match answer.map(|value| coerce::<DaemonStatus>(&value)) {
                    Ok(status) => {
                        // It stays on the port of the one before it.
                        this.state.update(cx, |s, _| s.follow(&status.url));
                        this.note = status.message;
                        this.look(cx);
                    }
                    Err(error) => {
                        info!("setup: `argus install` failed");
                        this.error = Some((Busy::Install, reason(&error)));
                    }
                }
                this.state.update(cx, |s, cx| {
                    s.client().forget_prefix();
                    s.refresh(cx);
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The Connect button: asks first when it replaces another address, as Settings does; not
    /// for Argus's own line for another port.
    fn press_connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let codex = self.codex.as_ref().filter(|c| !c.other_argus);
        match codex.and_then(|c| Some((c.other_url()?.to_string(), c.other_kept))) {
            Some((other, kept)) => ask(
                cx.entity().downgrade(),
                window,
                cx,
                REPLACE_TITLE,
                replace_text(&other, kept),
                "Replace and connect",
                |this, _, cx| this.connect(cx),
            ),
            None => self.connect(cx),
        }
    }

    /// Runs `argus codex connect`; with `--force` when it replaces another address (asked first)
    /// or Argus's line for another port.
    fn connect(&mut self, cx: &mut Context<Self>) {
        let replace = self.codex.as_ref().and_then(CodexStatus::other_url).is_some();
        let args = {
            let status = self.state.read(cx).status.clone();
            connect_args(status.as_ref().and_then(|s| s.port()), replace)
        };
        self.change_codex(Busy::Connect, args, cx);
    }

    /// The button of the hook's step: turns it on, or looks whether it is trusted in Codex by now.
    fn press_wrap(&mut self, cx: &mut Context<Self>) {
        let wrap = self.codex.as_ref().and_then(|c| c.wrap.as_ref());
        if wrap.is_some_and(|wrap| wrap.on) {
            return self.look(cx);
        }
        self.change_codex(Busy::Wrap, wrap_args(true), cx);
    }

    /// Runs an `argus codex` command that answers with what is there then.
    fn change_codex(&mut self, busy: Busy, args: Vec<String>, cx: &mut Context<Self>) {
        (self.busy, self.error) = (Some(busy), None);
        cx.notify();
        let run = cli::spawn::<CodexStatus>(cx, None, args);
        cx.spawn(async move |this, cx| {
            let answer = run.await;
            this.update(cx, |this, cx| {
                this.busy = None;
                match answer {
                    Ok(status) => this.codex = Some(status),
                    Err(error) => this.error = Some((busy, reason(&error))),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn error_of(&self, step: Busy) -> Option<String> {
        self.error
            .as_ref()
            .filter(|(of, _)| *of == step)
            .map(|(_, why)| why.clone())
    }
}

/// A step on its card: number and title, how it stands, what it is for, and its button.
fn step_card(
    number: usize,
    title: &'static str,
    step: &Step,
    below: Vec<AnyElement>,
    button: Option<Button>,
    p: &Palette,
) -> AnyElement {
    let head = h_flex()
        .w_full()
        .gap(theme::SM)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(theme::BODY)
                .font_weight(FontWeight::SEMIBOLD)
                .child(format!("{number}. {title}")),
        )
        .child(widgets::state_dot(
            SharedString::from(format!("setup-dot-{number}")),
            step.dot,
            p,
        ))
        .child(div().text_size(theme::CAPTION).text_color(p.dim).child(step.word));
    v_flex()
        .w_full()
        .p(theme::LG)
        .gap(theme::SM)
        .child(head)
        .child(
            div()
                .text_size(theme::MESSAGE)
                .text_color(p.dim)
                .child(step.text.clone()),
        )
        .children(below)
        .children(button.map(|button| h_flex().pt(theme::XS).child(button)))
        .into_any_element()
}

impl Render for SetupView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let busy = self.busy;
        let ready = !self.engine.is_wanted();
        let install_error = self.error_of(Busy::Install);
        let engine = engine_step(&self.engine, busy == Some(Busy::Install), install_error.is_some());
        let has_codex = self
            .providers
            .as_ref()
            .and_then(|all| all.iter().find(|p| p.id == "codex"));
        let codex_error = self.error_of(Busy::Connect);
        let codex = codex_step(
            ready,
            has_codex.map(|p| p.state != "not_installed"),
            self.codex.as_ref(),
            busy == Some(Busy::Connect),
            codex_error.is_some(),
        );
        let wrap_error = self.error_of(Busy::Wrap);
        let wrap = wrap_step(
            ready,
            self.codex.as_ref(),
            busy == Some(Busy::Wrap),
            wrap_error.is_some(),
        );
        let ai = ai_step(ready, self.providers.as_deref().unwrap_or_default());

        let button = |id: &'static str, label: Option<&'static str>, main: bool| {
            label.map(|label| {
                Button::new(id)
                    .label(label)
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .when(main, |b| b.primary())
                    .disabled(busy.is_some())
            })
        };
        let install = button("setup-install", engine.button, !ready).map(|b| {
            b.loading(busy == Some(Busy::Install))
                .on_click(cx.listener(|this, _, _, cx| this.install(cx)))
        });
        let connect = button("setup-codex", codex.button, true).map(|b| {
            b.loading(busy == Some(Busy::Connect))
                .on_click(cx.listener(|this, _, window, cx| this.press_connect(window, cx)))
        });
        let wrap = wrap.map(|step| {
            let on = button("setup-wrap", step.button, step.button != Some(LOOK_AGAIN)).map(|b| {
                b.loading(busy == Some(Busy::Wrap))
                    .on_click(cx.listener(|this, _, _, cx| this.press_wrap(cx)))
            });
            (step, on)
        });
        let add_ai = button("setup-ai", ai.button, false).map(|b| {
            // Settings is a place of the window this page lies over: it gives way first.
            b.on_click(cx.listener(|this, _, _, cx| {
                this.set_open(false, cx);
                this.state
                    .update(cx, |s, cx| s.select_settings(SettingsPage::Providers, cx));
            }))
        });

        let lines = self.codex.as_ref().filter(|_| codex.button.is_some());
        let lines = lines.map(|c| pre_block(&c.lines.join("\n"), &p, cx).into_any_element());
        let codex_error = codex_error.map(|why| widgets::text_banner(Tone::Bad, why, &p));
        let mcp_blocked = codex
            .warning
            .clone()
            .map(|why| widgets::text_banner(Tone::Warn, why, &p));
        let installed = match (install_error, &self.note) {
            (Some(why), _) => Some(widgets::text_banner(Tone::Bad, why, &p)),
            (None, Some(note)) => Some(widgets::text_banner(Tone::Ok, note.clone(), &p)),
            (None, None) => None,
        };
        let mut cards = vec![
            step_card(
                1,
                "Install the engine",
                &engine,
                installed.into_iter().collect(),
                install,
                &p,
            ),
            step_card(
                2,
                "Connect Codex",
                &codex,
                lines.into_iter().chain(mcp_blocked).chain(codex_error).collect(),
                connect,
                &p,
            ),
        ];
        if let Some((step, on)) = wrap {
            let beside = step.warning.clone();
            let beside = beside.map(|text| widgets::text_banner(Tone::Warn, text, &p));
            let error = wrap_error.map(|why| widgets::text_banner(Tone::Bad, why, &p));
            let title = "Shorten what commands print";
            cards.push(step_card(
                3,
                title,
                &step,
                beside.into_iter().chain(error).collect(),
                on,
                &p,
            ));
        }
        cards.push(step_card(
            cards.len() + 1,
            "Connect your AI",
            &ai,
            Vec::new(),
            add_ai,
            &p,
        ));
        let move_first = self.engine.from_image.then(|| {
            let text = "Move Argus to Applications first, then open it from there. This copy is gone when the disk \
                        image is ejected or the Mac restarts.";
            widgets::text_banner(Tone::Warn, text, &p)
        });
        let close = Button::new("setup-close")
            .label(if ready { "Done" } else { "Not now" })
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .when(ready, |b| b.primary())
            .disabled(busy.is_some())
            .on_click(cx.listener(|this, _, _, cx| this.set_open(false, cx)));

        v_flex()
            .size_full()
            .bg(p.window)
            .text_color(p.ink)
            // The traffic lights.
            .child(div().flex_none().h(px(28.)))
            .child(parts::cover_header(
                "Set up Argus",
                "Nothing is installed or changed before you press its button",
                vec![close.into_any_element()],
                &p,
            ))
            .child(
                div().id("setup-scroll").flex_1().min_h_0().overflow_y_scroll().child(
                    v_flex()
                        .w_full()
                        .max_w(theme::READING_WIDTH)
                        .px(parts::PAGE_INSET)
                        .pb(theme::XXL)
                        .gap(theme::LG)
                        .children(move_first)
                        .children(cards.into_iter().map(|card| parts::card_rows(vec![card], &p))),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine(installed: Option<&str>) -> Engine {
        Engine {
            helper: "/x/argus".into(),
            installed: installed.map(String::from),
            other_build: false,
            from_image: false,
        }
    }

    #[test]
    fn the_engine_is_installed_updated_or_left() {
        let step = |installed, busy, failed| {
            let step = engine_step(&engine(installed), busy, failed);
            (step.word, step.button)
        };
        assert_eq!(step(None, false, false), ("Not installed", Some("Install")));
        assert_eq!(step(None, true, false), ("Installing", Some("Install")));
        assert_eq!(step(None, false, true), ("Not installed", Some("Try again")));
        assert_eq!(step(Some("0.0.21"), false, false), ("Update ready", Some("Update")));
        assert_eq!(
            step(Some(Engine::VERSION), false, false),
            ("Installed", Some("Install again"))
        );
        assert_eq!(step(Some("99.0.0"), false, false), ("Installed", None));
        // A failed update left or brought back the old one.
        assert_eq!(step(Some("0.0.21"), false, true), ("Not updated", Some("Try again")));
        assert_eq!(
            step(Some(Engine::VERSION), false, true),
            ("Not updated", Some("Try again"))
        );
        assert_eq!(step(Some("99.0.0"), false, true), ("Installed", None));
    }

    #[test]
    fn an_update_says_what_is_there_and_what_it_stops() {
        let text = |installed, other_build, failed| {
            let engine = Engine {
                other_build,
                ..engine(Some(installed))
            };
            engine_step(&engine, false, failed)
        };
        for step in [
            text("0.0.21", true, false),
            text("0.0.21", true, true),
            text(Engine::VERSION, true, false),
            text(Engine::VERSION, false, false),
        ] {
            assert!(step.text.contains(" is installed"), "{}", step.text);
            assert!(
                step.text.contains("stops the chats, the work on issues"),
                "{}",
                step.text
            );
        }
        let same_version = text(Engine::VERSION, true, false);
        assert_eq!(
            (same_version.word, same_version.button),
            ("Update ready", Some("Update"))
        );
        assert!(same_version.text.contains("not the build"), "{}", same_version.text);
    }

    #[test]
    fn codex_is_offered_only_where_it_is_installed() {
        let status = CodexStatus {
            lines: vec!["openai_base_url = \"http://127.0.0.1:8787/v1\"".into()],
            ..Default::default()
        };
        let button =
            |engine, installed, codex: &CodexStatus| codex_step(engine, installed, Some(codex), false, false).button;
        assert_eq!(button(false, None, &status), None, "the engine comes first");
        assert_eq!(button(true, Some(false), &status), None);
        assert_eq!(button(true, Some(true), &status), Some("Connect"));
        assert_eq!(button(true, None, &status), Some("Connect"), "unknown is not missing");

        let other = CodexStatus {
            other_url: Some("https://example.com/v1".into()),
            other_kept: true,
            ..status.clone()
        };
        let step = codex_step(true, Some(true), Some(&other), false, false);
        assert_eq!(step.button, Some("Replace and connect…"), "the button asks first");
        assert!(step.text.contains("https://example.com/v1"), "{}", step.text);
        assert!(
            step.text.contains("asks first") && step.text.contains("puts it back"),
            "{}",
            step.text
        );
        // A line the CLI cannot keep (a value over several lines, or an older CLI): no promise.
        let lost = CodexStatus {
            other_kept: false,
            ..other.clone()
        };
        let step = codex_step(true, Some(true), Some(&lost), false, false);
        assert_eq!(step.button, Some("Replace and connect…"));
        assert!(!step.text.contains("puts it back"), "{}", step.text);
        assert!(
            step.text.contains("Only the backup keeps the old line"),
            "{}",
            step.text
        );
        // Argus's own line for another port: no question, and no word of a company address.
        let old_port = CodexStatus {
            other_url: Some("http://127.0.0.1:8787/v1".into()),
            other_argus: true,
            ..status.clone()
        };
        let step = codex_step(true, Some(true), Some(&old_port), false, false);
        assert_eq!(step.button, Some("Connect"));
        assert!(
            step.text
                .contains("Argus's line for another port (http://127.0.0.1:8787/v1)"),
            "{}",
            step.text
        );
        assert!(!step.text.contains("puts it back"), "{}", step.text);

        let connected = CodexStatus {
            connected: true,
            ..status
        };
        let step = codex_step(true, Some(true), Some(&connected), false, false);
        assert_eq!((step.word, step.button), ("Connected", None));
        // A CLI that says so.
        let effective = CodexStatus {
            effective: Some(true),
            ..connected
        };
        let step = codex_step(true, Some(true), Some(&effective), false, false);
        assert_eq!((step.word, step.button), ("Connected", None));
        // Right after connecting it says what that changes about approval questions.
        let fresh = CodexStatus {
            next: Some("Through Argus, Codex asks you.".into()),
            ..effective
        };
        let step = codex_step(true, Some(true), Some(&fresh), false, false);
        assert_eq!(
            step.text,
            "Codex's model requests go through Argus. Through Argus, Codex asks you."
        );
    }

    #[test]
    fn a_company_provider_is_said_plainly_and_not_offered() {
        let why = "Codex uses the provider 'acme-gateway' set by your company (/etc/codex/requirements.toml), so its \
                   requests do not go through Argus.";
        let blocked = CodexStatus {
            effective: Some(false),
            blocked: Some(why.into()),
            other_url: Some("https://gateway.example.com/v1".into()),
            lines: vec!["openai_base_url = \"http://127.0.0.1:8787/v1\"".into()],
            ..Default::default()
        };
        let step = codex_step(true, Some(true), Some(&blocked), false, false);
        assert_eq!((step.word, step.button), ("Not through Argus", None));
        assert!(step.text.starts_with(why), "{}", step.text);
        assert!(step.text.ends_with("so it is not offered."), "{}", step.text);

        // Argus's line is there and does nothing: never "Connected".
        let connected = CodexStatus {
            connected: true,
            other_url: None,
            ..blocked
        };
        let step = codex_step(true, Some(true), Some(&connected), false, false);
        assert_eq!((step.word, step.button), ("Not through Argus", None));
        assert!(step.text.contains("has no effect"), "{}", step.text);
    }

    #[test]
    fn the_graph_tools_warning_goes_with_every_state_of_the_step() {
        let why = "Your company turns off every MCP server in Codex (/etc/codex/requirements.toml), so Codex does \
                   not use Argus's graph tools (local_graph).";
        let plain = CodexStatus {
            mcp_blocked: Some(why.into()),
            lines: vec!["openai_base_url = \"http://127.0.0.1:8787/v1\"".into()],
            ..Default::default()
        };
        let connected = CodexStatus {
            connected: true,
            effective: Some(true),
            ..plain.clone()
        };
        let blocked = CodexStatus {
            blocked: Some(
                "Codex uses the provider 'acme' (model_provider in config.toml), so its requests do not \
                           go through Argus."
                    .into(),
            ),
            ..plain.clone()
        };
        for (codex, word) in [
            (&plain, "Optional"),
            (&connected, "Connected"),
            (&blocked, "Not through Argus"),
        ] {
            let step = codex_step(true, Some(true), Some(codex), false, false);
            assert_eq!((step.word, step.warning.as_deref()), (word, Some(why)));
        }
        // Not before the engine, and not without the company's list.
        assert_eq!(codex_step(false, Some(true), Some(&plain), false, false).warning, None);
        let free = CodexStatus {
            mcp_blocked: None,
            ..connected
        };
        assert_eq!(codex_step(true, Some(true), Some(&free), false, false).warning, None);
    }

    #[test]
    fn the_hook_is_offered_and_then_waits_for_trust_in_codex() {
        let with = |wrap: Option<WrapStatus>| CodexStatus {
            wrap,
            ..Default::default()
        };
        let step = |wrap: WrapStatus, busy, failed| {
            let step = wrap_step(true, Some(&with(Some(wrap))), busy, failed).unwrap();
            (step.word, step.button, step.text)
        };
        let off = WrapStatus::default();
        let (word, button, text) = step(off.clone(), false, false);
        assert_eq!((word, button), ("Optional", Some("Turn on")));
        assert!(text.contains("The whole output stays in a file"), "{text}");
        assert_eq!(step(off.clone(), true, false).0, "Turning on");
        assert_eq!(step(off.clone(), false, true).1, Some("Try again"));

        let waits = WrapStatus {
            on: true,
            todo: Some("trust the one that runs \"argus hook codex\"".into()),
            ..off.clone()
        };
        let (word, button, text) = step(waits.clone(), false, false);
        assert_eq!((word, button), ("Trust it in Codex", Some("Check again")));
        assert_eq!(Some(text), waits.todo);
        let runs = WrapStatus {
            trusted: true,
            todo: None,
            ..waits.clone()
        };
        assert_eq!(step(runs.clone(), false, false).0, "On");
        let beside = WrapStatus {
            beside: Some("Codex also runs another hook before commands (guard.sh)".into()),
            ..runs.clone()
        };
        let shown = wrap_step(true, Some(&with(Some(beside.clone()))), false, false).unwrap();
        assert_eq!((shown.word, shown.warning), ("On", beside.beside));

        // A company that allows only its own hooks: said, and not offered.
        let blocked = WrapStatus {
            blocked: Some("Your company lets Codex run only its own hooks".into()),
            ..off
        };
        let (word, button, text) = step(blocked.clone(), false, false);
        assert_eq!((word, button), ("Not available", None));
        assert_eq!(Some(text), blocked.blocked);
        let useless = WrapStatus {
            blocked: blocked.blocked,
            ..runs
        };
        assert_eq!(step(useless, false, false).0, "On, without effect");

        // Not before the engine, and not from a CLI that cannot do it.
        assert_eq!(wrap_step(false, None, false, false).unwrap().button, None);
        assert_eq!(wrap_step(true, None, false, false).unwrap().word, "Checking");
        assert_eq!(wrap_step(true, Some(&with(None)), false, false), None);
    }

    #[test]
    fn replacing_says_what_is_there_and_how_it_comes_back() {
        let text = replace_text("https://gateway.example.com/v1", true);
        for words in [
            "sends its model requests to https://gateway.example.com/v1 now",
            "replaces that address",
            "keeps a backup",
            "Disconnecting puts https://gateway.example.com/v1 back",
            "the company routes Codex's requests itself",
        ] {
            assert!(text.contains(words), "{words}: {text}");
        }
    }

    #[test]
    fn the_ais_that_are_ready_are_named() {
        let provider = |name: &str, state: &str, enabled| Provider {
            name: name.into(),
            state: state.into(),
            enabled,
            ..Default::default()
        };
        let all = [
            provider("Codex", "ready", true),
            provider("Claude", "ready", false),
            provider("OpenAI API", "no_key", true),
        ];
        let step = ai_step(true, &all);
        assert!(step.text.starts_with("Ready: Codex. "), "{}", step.text);
        assert_eq!(ai_step(true, &all[2..]).word, "Optional");
        assert_eq!(ai_step(false, &all).button, None);
    }

    #[test]
    fn the_port_is_passed_on_only_when_it_was_set() {
        assert_eq!(install_args(None, false), ["install"]);
        assert_eq!(
            install_args(Some("http://127.0.0.1:8890"), false),
            ["install", "--port", "8890"]
        );
        for without in ["http://localhost", "http://[::1]", "http://127.0.0.1:99999"] {
            assert_eq!(install_args(Some(without), false), ["install"], "{without}");
        }
    }

    #[test]
    fn an_update_adds_no_login_item() {
        assert_eq!(install_args(None, true), ["install", "--no-login-item"]);
    }
}
