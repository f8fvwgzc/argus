//! Settings, AI providers page: the connections and which model does the work.

use std::sync::Arc;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Subscription, Window, div,
};
use gpui_component::button::Button;
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{Sizable as _, h_flex, v_flex};

use super::ProviderData;
use super::data::News;
use super::here::Here;
use crate::api::providers::ProvidersResponse;
use crate::state::{AppState, SettingsPage};
use crate::theme::{self, Palette};
use crate::ui::overlay::Notice;
use crate::ui::widgets::{self, Tone};

/// The AI providers page of Settings. One connection is open at a time: the fields are its.
pub struct ProvidersPage {
    pub(super) state: Entity<AppState>,
    pub(super) data: Entity<ProviderData>,
    /// The id of the open connection.
    pub(super) open: Option<String>,
    /// Masked, and emptied as soon as the daemon has the key.
    pub(super) key: Entity<InputState>,
    pub(super) address: Entity<InputState>,
    /// What was put into the address field; another text in it is an edit that is not saved.
    address_shown: SharedString,
    /// The list of models to add from is open, with what is searched in it.
    pub(super) adding: bool,
    pub(super) query: Entity<InputState>,
    /// The models that run on this computer.
    here: Entity<Here>,
    _subscriptions: Vec<Subscription>,
}

impl ProvidersPage {
    pub fn new(
        state: Entity<AppState>,
        data: Entity<ProviderData>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let key = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("Paste an API key"));
        let address = cx.new(|cx| InputState::new(window, cx).placeholder("https://"));
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Search, or type the id of another model"));
        let here = cx.new(|cx| Here::new(state.clone(), window, cx));
        let enter = |save: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            move |this: &mut Self,
                  _: &Entity<InputState>,
                  event: &InputEvent,
                  window: &mut Window,
                  cx: &mut Context<Self>| match event {
                InputEvent::PressEnter { .. } => save(this, window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }
        };
        let subscriptions = vec![
            // The names of the projects.
            cx.observe_in(&state, window, |this, state, window, cx| {
                // A key that was typed and not saved does not wait in the field: it goes when the
                // user leaves this page, for another page of Settings or for any other place.
                if state.read(cx).place.settings_page() != Some(SettingsPage::Providers) {
                    this.clear_key(window, cx);
                }
                cx.notify();
            }),
            cx.observe_in(&data, window, |this, _, window, cx| {
                this.show_address(window, cx);
                cx.notify();
            }),
            cx.subscribe_in(&data, window, |this, _, news: &News, window, cx| {
                this.hear(news, window, cx)
            }),
            cx.subscribe_in(&key, window, enter(Self::save_key)),
            cx.subscribe_in(&address, window, enter(Self::save_address)),
            cx.subscribe_in(&query, window, enter(Self::add_first)),
        ];
        Self {
            state,
            data,
            open: None,
            key,
            address,
            address_shown: SharedString::default(),
            adding: false,
            query,
            here,
            _subscriptions: subscriptions,
        }
    }

    /// Opens a connection, or closes it when it is open.
    pub(super) fn toggle(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open = (self.open.as_deref() != Some(id)).then(|| id.to_string());
        self.adding = false;
        self.clear_key(window, cx);
        self.settle_address(window, cx);
        cx.notify();
    }

    /// How a change ended. What was typed stays until the daemon has it.
    fn hear(&mut self, news: &News, window: &mut Window, cx: &mut Context<Self>) {
        match news {
            News::KeyStored(id) if self.open.as_ref() == Some(id) => self.clear_key(window, cx),
            News::AddressStored(id) if self.open.as_ref() == Some(id) => self.settle_address(window, cx),
            News::KeyStored(_) | News::AddressStored(_) => {}
            News::Refused(why) => Notice::failed(why.clone()).show(window, cx),
        }
    }

    fn clear_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.key.read(cx).value().is_empty() {
            self.key.update(cx, |input, cx| input.set_value("", window, cx));
        }
    }

    /// The address in the field when it is not the one the daemon has. An empty one counts: the
    /// daemon refuses it, and no key goes to an address that is not shown.
    pub(super) fn new_address(&self, cx: &Context<Self>) -> Option<String> {
        let typed = self.address.read(cx).value();
        (typed != self.address_shown).then(|| typed.trim().to_string())
    }

    /// Shows the address the daemon has, except over one that is not saved yet.
    fn show_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.address.read(cx).value() == self.address_shown {
            self.settle_address(window, cx);
        }
    }

    fn settle_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.open.as_deref().and_then(|id| self.data.read(cx).provider(id));
        self.address_shown = open.and_then(|p| p.base_url.clone()).unwrap_or_default().into();
        if self.address.read(cx).value() != self.address_shown {
            let address = self.address_shown.clone();
            self.address
                .update(cx, |input, cx| input.set_value(address, window, cx));
        }
    }

    /// What is shown before the first answer, and when there is none.
    fn nothing_yet(&self, p: &Palette, cx: &Context<Self>) -> AnyElement {
        match &self.data.read(cx).error {
            None => div()
                .text_color(p.dim)
                .child("Asking Argus for the providers…")
                .into_any_element(),
            Some(error) => widgets::banner(Tone::Bad, p)
                .text_size(theme::CAPTION)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(format!("The providers did not load: {error}")),
                )
                .child(
                    Button::new("providers-retry")
                        .label("Try again")
                        .small()
                        .flex_none()
                        .rounded(theme::RADIUS_BUTTON)
                        .on_click(cx.listener(|this, _, _, cx| this.data.update(cx, |d, cx| d.reload(cx)))),
                )
                .into_any_element(),
        }
    }
}

/// The name of a part of an opened connection, with what belongs on its right.
pub(super) fn part_head(name: &'static str, right: Option<AnyElement>, p: &Palette) -> AnyElement {
    h_flex()
        .w_full()
        .min_h(gpui::px(28.))
        .gap(theme::SM)
        .child(
            div()
                .flex_1()
                .text_size(theme::CAPTION)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(p.dim)
                .child(name),
        )
        .children(right)
        .into_any_element()
}

impl Render for ProvidersPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let Some(all): Option<Arc<ProvidersResponse>> = self.data.read(cx).all.clone() else {
            return self.nothing_yet(&p, cx);
        };
        let damage = all.settings_error.clone().map(|text| {
            widgets::banner(Tone::Warn, &p)
                .text_size(theme::CAPTION)
                .child(div().flex_1().min_w_0().child(text))
        });
        v_flex()
            .w_full()
            .gap(theme::XL)
            .children(damage)
            .child(self.connections(&all.providers, &p, cx))
            .child(self.here.clone())
            .child(self.choices(&all, &p, cx))
            .into_any_element()
    }
}
