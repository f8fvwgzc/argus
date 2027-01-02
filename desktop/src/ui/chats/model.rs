//! What a message is sent with: the model and its level of reasoning, as Codex offers them or this
//! computer has them, and what the agent may do. The menus say what each one means, in Codex's own words for the models.

use std::rc::Rc;

use gpui::{Anchor, AnyElement, App, IntoElement as _, SharedString, Styled as _, px};
use gpui_component::button::Button;
use gpui_component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_component::{Disableable as _, Sizable as _};

use super::words;
use crate::api::chat::{ChatModel, Defaults, Message, Thread};
use crate::theme::{self, Palette};
use crate::ui::parts;
use crate::ui::providers::picker::heading;

/// Widest label of a button.
const BUTTON: f32 = 260.;
/// The menus open upwards, over the message box.
const UPWARDS: Anchor = Anchor::BottomLeft;

/// A model with a level of reasoning.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pick {
    pub model: String,
    pub effort: String,
}

impl Pick {
    pub fn of(chat: &Thread) -> Self {
        Self {
            model: chat.model.clone(),
            effort: chat.effort.clone(),
        }
    }

    /// What Codex is set to.
    pub fn as_set(models: &[ChatModel], defaults: &Defaults) -> Self {
        let first = models.iter().find(|m| m.is_default);
        let model = match defaults.model.as_str() {
            "" => first.map_or("", |m| m.id.as_str()),
            model => model,
        };
        let own = models.iter().find(|m| m.id == model);
        Self {
            model: model.to_string(),
            effort: match defaults.effort.as_str() {
                "" => own.map_or(String::new(), |m| m.effort.clone()),
                effort => effort.to_string(),
            },
        }
    }

    /// The same level with another model, or that model's own where it does not have this one.
    fn with_model(&self, model: &ChatModel) -> Self {
        let has = model.efforts.iter().any(|e| e.id == self.effort);
        let effort = if has { &self.effort } else { &model.effort };
        Self {
            model: model.id.clone(),
            effort: effort.clone(),
        }
    }
}

/// What the user picked for the next message of a chat; `None`: it stays as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Picks {
    pub access: Option<String>,
    pub model: Option<Pick>,
}

impl Picks {
    /// A message that names only what is to be different: a model that is named again, or a level,
    /// would make Codex read the whole chat without its cache.
    pub fn message(&self, text: String, images: Vec<String>, chat: &Thread) -> Message {
        let model = self.model.as_ref().filter(|_| self.is_other_model(chat));
        let access = self.access.as_ref().filter(|access| **access != chat.access);
        Message {
            text,
            images,
            access: access.filter(|_| !chat.is_active()).cloned(),
            model: model.map(|pick| pick.model.clone()),
            effort: model.map(|pick| pick.effort.clone()).filter(|e| !e.is_empty()),
        }
    }

    /// Forgets what a message has changed.
    pub fn sent(&mut self, message: &Message) {
        if message.access.is_some() {
            self.access = None;
        }
        if message.model.is_some() {
            self.model = None;
        }
    }

    /// The next message changes the model or the level of the chat.
    pub fn is_other_model(&self, chat: &Thread) -> bool {
        !chat.is_active() && self.model.as_ref().is_some_and(|pick| *pick != Pick::of(chat))
    }
}

type OnPick = Rc<dyn Fn(Option<Pick>, &mut App)>;

/// The buttons of the model and its level.
pub struct ModelButtons<'a> {
    pub id: &'static str,
    pub models: &'a [ChatModel],
    pub chosen: Option<&'a Pick>,
    /// The model where nothing is chosen, and how that is called; a chat that has begun has its own.
    pub as_set: Option<(Pick, String)>,
    pub disabled: bool,
    /// Why there is no model of Codex.
    pub no_codex: Option<String>,
}

impl ModelButtons<'_> {
    /// `on_pick` gets the new choice, `None` for what is set in Codex.
    pub fn build(self, p: &Palette, on_pick: impl Fn(Option<Pick>, &mut App) + 'static) -> Vec<AnyElement> {
        let on_pick: OnPick = Rc::new(on_pick);
        let mut buttons = vec![self.model(p, on_pick.clone())];
        buttons.extend(self.level(p, on_pick));
        buttons
    }

    fn model(&self, p: &Palette, on_pick: OnPick) -> AnyElement {
        let label = match (self.chosen, &self.as_set) {
            (Some(pick), _) => words::model_name(self.models, &pick.model, ""),
            (None, Some((_, name))) => name.clone(),
            (None, None) => "Model".into(),
        };
        let current = self
            .chosen
            .or(self.as_set.as_ref().map(|(pick, _)| pick))
            .cloned()
            .unwrap_or_default();
        let (models, is_set, p) = (self.models.to_vec(), self.chosen.is_none(), *p);
        let as_set = self.as_set.as_ref().map(|(_, name)| name.clone());
        let no_codex = self.no_codex.clone();
        Button::new(self.id)
            .label(if label.is_empty() { "Model".into() } else { label })
            .dropdown_caret(true)
            .small()
            .max_w(px(BUTTON))
            .rounded(theme::RADIUS_BUTTON)
            .disabled(self.disabled)
            .tooltip("The model that answers")
            .dropdown_menu_with_anchor(UPWARDS, move |menu, _, _| {
                let add = |menu: PopupMenu, model: &ChatModel| {
                    let (on_pick, pick) = (on_pick.clone(), current.with_model(model));
                    let chosen = !is_set && current.model == model.id;
                    menu.item(
                        parts::menu_item(model.name.clone(), &line(&model.description), &p)
                            .checked(chosen)
                            .on_click(move |_, _, cx| {
                                // A second click on the chosen one keeps its level.
                                if !chosen {
                                    on_pick(Some(pick.clone()), cx);
                                }
                            }),
                    )
                };
                let head = |menu: PopupMenu, name: &'static str, note: Option<&'static str>| {
                    menu.item(PopupMenuItem::element(move |_, _| heading(name, note, &p)).disabled(true))
                };
                let menu = menu.scrollable(true).max_h(px(420.));
                let (own, codex): (Vec<&ChatModel>, Vec<&ChatModel>) = models.iter().partition(|m| m.is_own());
                let menu = match own.is_empty() {
                    true => menu,
                    false => own
                        .into_iter()
                        .fold(head(menu, "Argus agent", Some("On this computer")), add),
                };
                let has_codex = !codex.is_empty() || as_set.is_some() || no_codex.is_some();
                let mut menu = match has_codex && codex.len() < models.len() {
                    true => head(menu.separator(), "Codex", None),
                    false => menu,
                };
                if let Some(name) = as_set.clone() {
                    let on_pick = on_pick.clone();
                    menu = menu
                        .item(
                            parts::menu_item(name, &[], &p)
                                .checked(is_set)
                                .on_click(move |_, _, cx| on_pick(None, cx)),
                        )
                        .separator();
                }
                if let Some(why) = &no_codex {
                    menu = menu.item(parts::menu_item("Not ready", &[why.clone().into()], &p).disabled(true));
                }
                codex.into_iter().fold(menu, add)
            })
            .into_any_element()
    }

    /// Nothing while no model is chosen, or for one without levels.
    fn level(&self, p: &Palette, on_pick: OnPick) -> Option<AnyElement> {
        let pick = self.chosen?.clone();
        let model = self.models.iter().find(|m| m.id == pick.model)?.clone();
        if model.efforts.is_empty() {
            return None;
        }
        let p = *p;
        let label = match pick.effort.as_str() {
            "" => model.effort.clone(),
            effort => effort.to_string(),
        };
        Some(
            Button::new(SharedString::from(format!("{}-level", self.id)))
                .label(label)
                .dropdown_caret(true)
                .small()
                .flex_none()
                .rounded(theme::RADIUS_BUTTON)
                .disabled(self.disabled)
                .tooltip("How hard it thinks")
                .dropdown_menu_with_anchor(UPWARDS, move |menu, _, _| {
                    let menu = menu.scrollable(true).max_h(px(420.));
                    model.efforts.iter().fold(menu, |menu, effort| {
                        let (on_pick, id, model) = (on_pick.clone(), effort.id.clone(), pick.model.clone());
                        menu.item(
                            parts::menu_item(effort.id.clone(), &line(&effort.text), &p)
                                .checked(effort.id == pick.effort)
                                .on_click(move |_, _, cx| {
                                    let (model, effort) = (model.clone(), id.clone());
                                    on_pick(Some(Pick { model, effort }), cx);
                                }),
                        )
                    })
                })
                .into_any_element(),
        )
    }
}

fn line(text: &str) -> Vec<SharedString> {
    let text = text.trim();
    if text.is_empty() {
        Vec::new()
    } else {
        vec![text.to_string().into()]
    }
}

/// The button of what the agent may do; `full` as in [`words::access_text`].
pub fn access_button(
    own: bool,
    current: &str,
    full: bool,
    disabled: bool,
    p: &Palette,
    on_pick: impl Fn(&'static str, &mut App) + 'static,
) -> AnyElement {
    let (chosen, on_pick, p) = (words::access_of(own, current), Rc::new(on_pick), *p);
    Button::new("chat-access")
        .label(chosen.name)
        .dropdown_caret(true)
        .small()
        .flex_none()
        .rounded(theme::RADIUS_BUTTON)
        .disabled(disabled)
        .tooltip(format!("What {} may do", words::agent(own)))
        .dropdown_menu_with_anchor(UPWARDS, move |menu, _, _| {
            words::accesses(own).iter().fold(menu, |menu, access| {
                let on_pick = on_pick.clone();
                menu.item(
                    parts::menu_item(access.name, &[words::access_text(access, full).into()], &p)
                        .checked(access.id == chosen.id)
                        .on_click(move |_, _, cx| on_pick(access.id, cx)),
                )
            })
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::api::chat::ChatStatus;
    use crate::api::models::from_value;

    fn status() -> ChatStatus {
        from_value(&json!({"models": [
            {"id": "sol", "name": "GPT-6.2 Sol", "effort": "medium", "default": true,
             "efforts": [{"id": "medium"}, {"id": "high"}]},
            {"id": "luna", "name": "GPT-6.2 Luna", "effort": "low", "efforts": [{"id": "low"}]}]}))
    }

    fn pick(model: &str, effort: &str) -> Pick {
        Pick {
            model: model.into(),
            effort: effort.into(),
        }
    }

    fn chat() -> Thread {
        Thread {
            model: "sol".into(),
            effort: "high".into(),
            access: "work".into(),
            state: "idle".into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_message_names_only_what_is_to_be_different() {
        let chat = chat();
        let send = |picks: &Picks, chat: &Thread| json!(picks.message("Go on".into(), Vec::new(), chat));
        assert_eq!(send(&Picks::default(), &chat), json!({"text": "Go on", "images": []}));
        // Picked, and the same as before.
        let same = Picks {
            access: Some("work".into()),
            model: Some(pick("sol", "high")),
        };
        assert_eq!(send(&same, &chat), json!({"text": "Go on", "images": []}));
        assert!(!same.is_other_model(&chat));

        let other = Picks {
            access: Some("read".into()),
            model: Some(pick("sol", "medium")),
        };
        assert!(other.is_other_model(&chat));
        assert_eq!(
            send(&other, &chat),
            json!({"text": "Go on", "images": [], "access": "read", "model": "sol", "effort": "medium"})
        );
        let mut left = other.clone();
        left.sent(&other.message("Go on".into(), Vec::new(), &chat));
        assert_eq!(left, Picks::default(), "the chat has them now");
        // A turn that runs goes on with what it began with.
        let running = Thread {
            state: "running".into(),
            ..chat
        };
        assert_eq!(send(&other, &running), json!({"text": "Go on", "images": []}));
        assert!(!other.is_other_model(&running));
        let mut left = other.clone();
        left.sent(&other.message("Go on".into(), Vec::new(), &running));
        assert_eq!(left, other, "it counts for the next turn");
    }

    #[test]
    fn another_model_keeps_the_level_where_it_has_it() {
        let status = status();
        assert_eq!(pick("sol", "high").with_model(&status.models[1]), pick("luna", "low"));
        assert_eq!(
            pick("luna", "medium").with_model(&status.models[0]),
            pick("sol", "medium")
        );
        assert_eq!(Pick::default().with_model(&status.models[0]), pick("sol", "medium"));
    }

    #[test]
    fn what_codex_is_set_to_comes_before_its_own_choice() {
        let status = status();
        let set = |model: &str, effort: &str| Defaults {
            model: model.into(),
            effort: effort.into(),
            ..Default::default()
        };
        assert_eq!(Pick::as_set(&status.models, &set("", "")), pick("sol", "medium"));
        assert_eq!(Pick::as_set(&status.models, &set("", "high")), pick("sol", "high"));
        assert_eq!(Pick::as_set(&status.models, &set("luna", "")), pick("luna", "low"));
        assert_eq!(Pick::as_set(&status.models, &set("own", "")), pick("own", ""));
        assert_eq!(Pick::as_set(&[], &set("", "")), Pick::default());
    }
}
