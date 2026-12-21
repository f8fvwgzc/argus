//! What the Tables and the Flame graph pages show while there is nothing else to show: what is missing, and
//! what to do about it.

use gpui::{AnyElement, App, ClickEvent, IntoElement as _, SharedString, Window};
use gpui_component::button::Button;
use gpui_component::spinner::Spinner;
use gpui_component::{Icon, Sizable as _, Size};

use crate::api::OLDER_ENGINE;
use crate::theme::{self, Palette};
use crate::ui::parts;

/// A page without an answer.
#[derive(Debug, Clone, PartialEq)]
pub enum Blank {
    Loading,
    /// Argus does not answer. Its line in the sidebar has the button that starts it.
    Stopped,
    /// The Argus that runs does not know the question.
    Older,
    Failed(SharedString),
}

impl Blank {
    /// Why there is no answer. `up`: Argus answers other questions.
    pub fn of(up: bool, error: Option<&SharedString>) -> Self {
        match error {
            _ if !up => Self::Stopped,
            None => Self::Loading,
            Some(error) if error.contains(OLDER_ENGINE) => Self::Older,
            Some(error) => Self::Failed(error.clone()),
        }
    }

    /// Title and sentence; `what` is what the page reads: "the tables".
    pub fn words(&self, what: &str) -> (String, SharedString) {
        match self {
            Self::Loading => (format!("Reading {what}…"), "".into()),
            Self::Stopped => (
                "Argus is not running".into(),
                format!("Start it at the bottom of the sidebar to see {what} of this project.").into(),
            ),
            Self::Older => ("This page needs a newer Argus".into(), OLDER_ENGINE.into()),
            Self::Failed(why) => (format!("Argus could not read {what}"), why.clone()),
        }
    }

    pub fn show(
        &self,
        what: &str,
        icon: Icon,
        again: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        p: &Palette,
    ) -> AnyElement {
        let (title, text) = self.words(what);
        let action = match self {
            Self::Loading => Spinner::new().with_size(Size::Small).color(p.dim).into_any_element(),
            Self::Stopped | Self::Older => return parts::empty_card(icon, title, text, None, p),
            Self::Failed(_) => Button::new("ask-again")
                .label("Try again")
                .small()
                .rounded(theme::RADIUS_BUTTON)
                .on_click(again)
                .into_any_element(),
        };
        parts::empty_card(icon, title, text, Some(action), p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_says_what_is_missing() {
        let of = |up, error: Option<&str>| Blank::of(up, error.map(|e| e.to_string().into()).as_ref());
        assert_eq!(of(true, None), Blank::Loading);
        assert_eq!(of(false, None), Blank::Stopped);
        assert_eq!(of(false, Some("Argus is not running.")), Blank::Stopped);
        assert_eq!(of(true, Some(OLDER_ENGINE)), Blank::Older);
        assert_eq!(of(true, Some("a broken file")), Blank::Failed("a broken file".into()));
        let (title, text) = Blank::Stopped.words("the tables");
        assert_eq!(title, "Argus is not running");
        assert_eq!(
            text,
            "Start it at the bottom of the sidebar to see the tables of this project."
        );
        assert_eq!(Blank::Older.words("the tables").1, OLDER_ENGINE);
        assert_eq!(
            Blank::Failed("why".into()).words("the profiles").0,
            "Argus could not read the profiles"
        );
    }
}
