//! The four connections: a row each, opening to its sign-in or its key, its address and its models.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::switch::Switch;
use gpui_component::{Disableable as _, Sizable as _, h_flex, v_flex};

use super::{ProvidersPage, words};
use crate::api::providers::Provider;
use crate::theme::{self, Palette};
use crate::ui::projects::style;
use crate::ui::prompts::{copy_chip, rich_text};
use crate::ui::settings::{group, setting_row};
use crate::ui::{icons, overlay, widgets};

/// What differs between the two companies.
struct Company {
    /// The program, the company's page that says how to install it, and the Homebrew command.
    cli: &'static str,
    install_page: &'static str,
    brew: &'static str,
    /// What to run to sign in (the daemon names the same command), and what comes after it.
    sign_in: &'static str,
    then: &'static str,
    /// The API: its name in a sentence, where its keys come from, its variable.
    api: &'static str,
    keys: &'static str,
    variable: &'static str,
}

/// What an API can do besides talking, below its key.
const OWN_AGENT: &str = "With this API, Argus's own agent can change files and run tests, without Codex or Claude Code. \
                         Each of its requests is billed to this key.";

const OPENAI: Company = Company {
    cli: "Codex",
    install_page: "https://developers.openai.com/codex/cli",
    brew: "brew install --cask codex",
    sign_in: "codex login",
    then: " in Terminal, then check again.",
    api: "OpenAI",
    keys: "platform.openai.com",
    variable: "OPENAI_API_KEY",
};
const ANTHROPIC: Company = Company {
    cli: "Claude Code",
    install_page: "https://code.claude.com/docs/en/setup",
    brew: "brew install --cask claude-code",
    sign_in: "claude auth login",
    then: " in Terminal, then check again. Argus never asks for your Claude account.",
    api: "Anthropic",
    keys: "platform.claude.com",
    variable: "ANTHROPIC_API_KEY",
};

fn company(provider: &Provider) -> &'static Company {
    match provider.id.as_str() {
        "claude" | "anthropic" => &ANTHROPIC,
        _ => &OPENAI,
    }
}

impl ProvidersPage {
    pub(super) fn connections(&self, providers: &[Provider], p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        // The models of this computer have a card of their own below, with its switch.
        let rows = providers.iter().filter(|provider| !provider.is_here()).map(|provider| {
            let open = self.open.as_ref() == Some(&provider.id);
            v_flex()
                .w_full()
                .gap(theme::LG)
                .child(self.head(provider, open, p, cx))
                .when(open, |s| s.child(self.opened(provider, p, cx)))
                .into_any_element()
        });
        group(Some("Connections"), rows.collect(), p)
    }

    fn head(&self, provider: &Provider, open: bool, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let id = provider.id.clone();
        let chevron = if open {
            icons::dense::chevron_down()
        } else {
            icons::dense::chevron_right()
        };
        let toggle = Switch::new(SharedString::from(format!("provider-on-{id}")))
            .small()
            .checked(provider.enabled)
            .accessibility_label(format!("Use {}", provider.name))
            .on_click(cx.listener({
                let id = id.clone();
                move |this, on: &bool, _, cx| this.data.update(cx, |d, cx| d.set_enabled(&id, *on, cx))
            }));
        h_flex()
            .w_full()
            .gap(theme::LG)
            .child(
                h_flex()
                    .id(SharedString::from(format!("provider-{id}")))
                    .flex_1()
                    .min_w_0()
                    .gap(theme::MD)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| this.toggle(&id, window, cx)))
                    .child(chevron.size(px(12.)).flex_none().text_color(p.dim))
                    .child(widgets::state_dot(
                        SharedString::from(format!("provider-dot-{}", provider.id)),
                        words::dot(provider),
                        p,
                    ))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(div().font_weight(FontWeight::MEDIUM).child(provider.name.clone()))
                            .child(
                                div()
                                    .text_size(theme::CAPTION)
                                    .text_color(p.dim)
                                    .child(words::line(provider)),
                            ),
                    ),
            )
            .child(div().flex_none().child(toggle))
            .into_any_element()
    }

    fn opened(&self, provider: &Provider, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let about = if provider.is_cli() {
            self.program(provider, p, cx)
        } else {
            // The address first: a key is tried there as soon as it is saved.
            let works = provider.can("work").then(|| {
                div()
                    .w_full()
                    .text_size(theme::CAPTION)
                    .text_color(p.dim)
                    .child(OWN_AGENT)
                    .into_any_element()
            });
            let fields = [self.address_field(provider, p, cx), self.key_field(provider, p, cx)];
            fields.into_iter().chain(works).collect()
        };
        let id = provider.id.clone();
        let check = Button::new("provider-check")
            .label("Check again")
            .icon(icons::dense::refresh().size(px(12.)))
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .loading(provider.state == "checking")
            .on_click(cx.listener(move |this, _, _, cx| this.data.update(cx, |d, cx| d.check(&id, cx))));
        v_flex()
            .w_full()
            // In line with the name.
            .pl(px(24.))
            .pb(theme::XS)
            .gap(theme::LG)
            .children(about)
            .child(self.models(provider, p, cx))
            .child(h_flex().child(check))
            .into_any_element()
    }

    // ---------------------------------------------------------------- a program

    fn program(&self, provider: &Provider, p: &Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let company = company(provider);
        let mut out = Vec::new();
        match provider.state.as_str() {
            "not_installed" => out.extend([
                setting_row(
                    format!("Install {}", company.cli),
                    Some(format!("{} says how. Then check again.", company.api).into()),
                    Button::new("provider-install")
                        .label("Open the install page")
                        .small()
                        .rounded(theme::RADIUS_BUTTON)
                        .on_click(move |_, _, cx| cx.open_url(company.install_page))
                        .into_any_element(),
                    p,
                ),
                command(
                    vec![("With Homebrew you can also run ".to_string(), false)],
                    company.brew,
                    " in Terminal.",
                    p,
                    cx,
                ),
            ]),
            "not_signed_in" => out.push(command(
                vec![("Run ".to_string(), false)],
                company.sign_in,
                company.then,
                p,
                cx,
            )),
            _ => {}
        }
        if let Some(path) = provider.path.as_deref().filter(|path| !path.is_empty()) {
            out.push(widgets::kv_row(
                "Program",
                widgets::mono(style::tilde(path), cx).truncate().into_any_element(),
                p,
            ));
        }
        let hint = match (provider.key.as_deref(), provider.use_key) {
            (None, _) => format!("Add a key under {} API first.", company.api),
            (Some(_), true) => "Runs use the key instead of the sign-in and are billed to it.".into(),
            (Some(_), false) => "Instead of the sign-in. Runs are then billed to the key.".into(),
        };
        let id = provider.id.clone();
        let switch = Switch::new("provider-use-key")
            .small()
            .checked(provider.use_key)
            // One that is on can always be turned off.
            .disabled(provider.key.is_none() && !provider.use_key)
            .on_click(cx.listener(move |this, on: &bool, _, cx| {
                this.data.update(cx, |d, cx| d.set_use_key(&id, *on, cx));
            }));
        out.push(setting_row(
            format!("Use the {} API key", company.api),
            Some(hint.into()),
            switch.into_any_element(),
            p,
        ));
        out
    }

    // ---------------------------------------------------------------- an API

    fn key_field(&self, provider: &Provider, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let company = company(provider);
        let hint = match provider.key.as_deref() {
            Some("env") => format!(
                "From the environment ({}). A key saved here is used instead.",
                company.variable
            ),
            Some(_) => "Saved on this Mac. Type another one to replace it.".into(),
            None => format!(
                "From {}. It stays on this Mac and is sent to the API only.",
                company.keys
            ),
        };
        let remove = (provider.key.as_deref() == Some("file")).then(|| {
            let (id, name) = (provider.id.clone(), provider.name.clone());
            Button::new("provider-key-remove")
                .label("Remove")
                .ghost()
                .small()
                .flex_none()
                .rounded(theme::RADIUS_BUTTON)
                .on_click(cx.listener(move |this, _, window, cx| this.remove_key(&id, &name, window, cx)))
        });
        field(
            "API key",
            hint,
            h_flex()
                .gap(theme::SM)
                .child(div().flex_1().min_w_0().child(Input::new(&self.key).small()))
                .child(save_button("provider-key-save", Self::save_key, cx))
                .children(remove)
                .into_any_element(),
            p,
        )
    }

    fn address_field(&self, _: &Provider, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        field(
            "Address",
            "Change it for a gateway that speaks the same API. A saved key is removed when the host changes.".into(),
            h_flex()
                .gap(theme::SM)
                .child(div().flex_1().min_w_0().child(Input::new(&self.address).small()))
                .child(save_button("provider-address-save", Self::save_address, cx))
                .into_any_element(),
            p,
        )
    }

    /// Hands the key to the daemon, with the address when that is not saved yet: it is the one the
    /// key is for.
    pub(super) fn save_key(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let key = self.key.read(cx).value().trim().to_string();
        let Some(id) = self.open.clone().filter(|_| !key.is_empty()) else {
            return;
        };
        let address = self.new_address(cx);
        // Another key can have other models.
        self.adding = false;
        self.data
            .update(cx, |d, cx| d.set_key(&id, &key, address.as_deref(), cx));
    }

    pub(super) fn save_address(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let address = self.address.read(cx).value().trim().to_string();
        let Some(id) = self.open.clone().filter(|_| !address.is_empty()) else {
            return;
        };
        self.adding = false;
        self.data.update(cx, |d, cx| d.set_address(&id, &address, cx));
    }

    fn remove_key(&self, id: &str, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (data, id) = (self.data.clone(), id.to_string());
        overlay::Question::new(format!("Remove the key of {name}?"))
            .text("Argus deletes its copy on this Mac. What uses this key stops working until you add one.")
            .deletes("Remove key")
            .ask(window, cx, move |_, cx| data.update(cx, |d, cx| d.remove_key(&id, cx)));
    }
}

fn save_button(
    id: &'static str,
    save: fn(&mut ProvidersPage, &mut Window, &mut Context<ProvidersPage>),
    cx: &Context<ProvidersPage>,
) -> Button {
    Button::new(id)
        .label("Save")
        .small()
        .flex_none()
        .rounded(theme::RADIUS_BUTTON)
        .on_click(cx.listener(move |this, _, window, cx| save(this, window, cx)))
}

/// A field under its name and what it is for: a key or an address needs the whole width.
fn field(label: &'static str, hint: String, input: AnyElement, p: &Palette) -> AnyElement {
    v_flex()
        .w_full()
        .gap(theme::XS)
        .child(div().child(label))
        .child(div().text_size(theme::CAPTION).text_color(p.dim).child(hint))
        .child(div().w_full().pt(theme::XS).child(input))
        .into_any_element()
}

/// A sentence around a command to run, and the command on its own with a copy button.
fn command(
    before: Vec<(String, bool)>,
    command: &'static str,
    after: &str,
    p: &Palette,
    cx: &Context<ProvidersPage>,
) -> AnyElement {
    let mut words = before;
    words.extend([(command.to_string(), true), (after.to_string(), false)]);
    v_flex()
        .w_full()
        .gap(theme::SM)
        .child(div().text_size(theme::CAPTION).child(rich_text(&words, p.ink, cx)))
        .child(
            h_flex()
                .w_full()
                .px(theme::MD)
                .py(theme::XS)
                .gap(theme::SM)
                .rounded(theme::RADIUS_ROW)
                .bg(p.muted)
                .child(widgets::mono(command, cx).flex_1().min_w_0().truncate())
                .child(copy_chip("provider-command", command)),
        )
        .into_any_element()
}
