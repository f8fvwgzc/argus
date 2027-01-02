//! AI providers (DESIGN.md section 10): the connections, their models, and which one does the work.
//!
//! - `data.rs`: [`ProviderData`], the providers, the default, the rules and every change to them.
//! - `words.rs`: their states, models and rules in plain words.
//! - `picker.rs`: [`Picker`], the button a model is chosen with, wherever work starts.
//! - `page.rs`: [`ProvidersPage`], the AI providers page of Settings, with `connections.rs` (the
//!   four rows), `models.rs` (the models of one), `here.rs` (the models on this computer) and
//!   `rules.rs` ("Which model does the work").

mod connections;
pub mod data;
mod here;
mod models;
mod page;
pub(crate) mod picker;
mod rules;
pub mod words;

use gpui::{AnyElement, App, Entity, IntoElement as _, ParentElement as _, SharedString, Styled as _, div};
use gpui_component::Sizable as _;
use gpui_component::button::Button;

pub use data::ProviderData;
pub use page::ProvidersPage;
pub use picker::{Auto, Picker};

use crate::state::{AppState, SettingsPage};
use crate::theme::{self, Palette};
use crate::ui::widgets::{self, Tone};

/// The button that opens Settings > AI providers.
pub fn settings_button(id: &'static str, state: &Entity<AppState>) -> Button {
    let state = state.clone();
    Button::new(id)
        .label("AI providers")
        .small()
        .flex_none()
        .rounded(theme::RADIUS_BUTTON)
        .on_click(move |_, _, cx: &mut App| {
            state.update(cx, |s, cx| s.select_settings(SettingsPage::Providers, cx));
        })
}

/// Why no model can do the work, with the way to put it right.
pub fn blocked(id: &'static str, why: impl Into<SharedString>, state: &Entity<AppState>, p: &Palette) -> AnyElement {
    widgets::banner(Tone::Warn, p)
        .text_size(theme::CAPTION)
        .child(div().flex_1().min_w_0().child(why.into()))
        .child(settings_button(id, state))
        .into_any_element()
}
