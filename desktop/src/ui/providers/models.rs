//! The models of a connection: the ones that are configured, and the list to add from.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::spinner::Spinner;
use gpui_component::tooltip::Tooltip;
use gpui_component::{Disableable as _, Sizable as _, h_flex, v_flex};

use super::ProvidersPage;
use super::page::part_head;
use super::picker::level_button;
use super::words;
use crate::api::providers::{Model, Provider, Use};
use crate::theme::{self, Palette};
use crate::ui::{icons, parts};

/// Levels offered for a model no list knows: which of them it has is not known.
const COMMON_LEVELS: [&str; 4] = ["low", "medium", "high", "xhigh"];

/// The models that can be added for a search, the one with exactly this id first, and what was
/// typed when it can be one itself.
fn offers(listed: &[Model], chosen: &[Model], query: &str) -> Vec<Model> {
    let query = query.trim();
    let wanted = query.to_lowercase();
    let is_chosen = |id: &str| chosen.iter().any(|m| m.id == id);
    let matches = |m: &&Model| m.id.to_lowercase().contains(&wanted) || m.name.to_lowercase().contains(&wanted);
    let mut out: Vec<Model> = listed
        .iter()
        .filter(|m| !is_chosen(&m.id))
        .filter(matches)
        .cloned()
        .collect();
    out.sort_by_key(|m| m.id != query);
    let is_id = !query.is_empty() && !query.starts_with('-') && !query.contains(char::is_whitespace);
    if is_id && !is_chosen(query) && listed.iter().all(|m| m.id != query) {
        out.push(Model {
            id: query.into(),
            name: query.into(),
            efforts: COMMON_LEVELS.map(String::from).into(),
            ..Default::default()
        });
    }
    out
}

/// What Enter adds. While the list is on its way, a text nothing in it matches may be a search and
/// not an id: then it is nothing.
fn on_enter(listed: &[Model], chosen: &[Model], query: &str, loading: bool) -> Option<Model> {
    let first = offers(listed, chosen, query).into_iter().next()?;
    (!loading || listed.contains(&first)).then_some(first)
}

/// The model of a row as it is chosen: the default with the level it has there, any other with the
/// level of the row. The bool says whether it is the default.
fn as_chosen(provider: &str, model: &Model, default: Option<&Use>) -> (Use, bool) {
    match default.filter(|d| d.provider == provider && d.model == model.id) {
        Some(default) => (default.clone(), true),
        None => {
            let pick = Use {
                provider: provider.into(),
                model: model.id.clone(),
                effort: model.effort.clone(),
            };
            (pick, false)
        }
    }
}

impl ProvidersPage {
    pub(super) fn models(&self, provider: &Provider, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let id = provider.id.clone();
        let add = Button::new("provider-add-model")
            .label(if self.adding { "Close the list" } else { "Add a model" })
            .small()
            .ghost()
            .flex_none()
            .rounded(theme::RADIUS_BUTTON)
            .on_click(cx.listener(move |this, _, window, cx| this.show_list(&id, window, cx)));
        let none = provider.models.is_empty().then(|| {
            let words = if provider.is_cli() {
                format!(
                    "{} uses its own setting. Add a model to choose one here.",
                    provider.name
                )
            } else {
                "No model yet. Add one to use this API.".to_string()
            };
            div().text_size(theme::CAPTION).text_color(p.dim).child(words)
        });
        let default = self.data.read(cx).default_use().cloned();
        let rows = (0..provider.models.len()).map(|ix| self.model_row(provider, ix, default.as_ref(), p));
        v_flex()
            .w_full()
            .gap(theme::XS)
            .child(part_head("Models", Some(add.into_any_element()), p))
            .children(none)
            .children(rows)
            .when(self.adding, |s| s.child(self.list(provider, p, cx)))
            .into_any_element()
    }

    /// A row whose model is the default of the whole app says so; any other can become it.
    fn model_row(&self, provider: &Provider, ix: usize, default: Option<&Use>, p: &Palette) -> AnyElement {
        let model = &provider.models[ix];
        let (pick, is_default) = as_chosen(&provider.id, model, default);
        let badge = if is_default {
            parts::badge("Default", p)
        } else {
            let (data, pick) = (self.data.clone(), pick.clone());
            let lacks = words::missing(provider);
            Button::new(("provider-model-default", ix))
                .label("Make default")
                .ghost()
                .small()
                .flex_none()
                .rounded(theme::RADIUS_BUTTON)
                .disabled(lacks.is_some())
                .when_some(lacks, |button, lacks| button.tooltip(lacks))
                .on_click(move |_, _, cx| data.update(cx, |d, cx| d.set_default(Some(pick.clone()), cx)))
                .into_any_element()
        };
        let level = (!model.efforts.is_empty() || !pick.effort.is_empty()).then(|| {
            let (data, models, pick) = (self.data.clone(), provider.models.clone(), pick.clone());
            level_button(
                format!("provider-model-level-{ix}"),
                &pick.effort.clone(),
                model.efforts.clone(),
                Anchor::TopRight,
                move |effort, _, cx| {
                    let mut models = models.clone();
                    models[ix].effort = effort.clone();
                    data.update(cx, |d, cx| {
                        d.set_models(&pick.provider, models, cx);
                        if is_default {
                            d.set_default(Some(Use { effort, ..pick.clone() }), cx);
                        }
                    });
                },
            )
        });
        let remove = {
            let (data, id, mut left) = (self.data.clone(), provider.id.clone(), provider.models.clone());
            left.remove(ix);
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                data.update(cx, |d, cx| d.set_models(&id, left.clone(), cx));
            }
        };
        let whole = model.id.clone();
        h_flex()
            .w_full()
            .min_h(px(32.))
            .gap(theme::SM)
            .child(
                div()
                    .id(("provider-model", ix))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(model.label().to_string())
                    .tooltip(move |window, cx| Tooltip::new(whole.clone()).build(window, cx)),
            )
            .child(div().flex_none().child(badge))
            .children(level)
            .child(
                parts::icon_button(("provider-model-remove", ix), icons::trash(), "Remove this model").on_click(remove),
            )
            .into_any_element()
    }

    /// Opens the list to add from, or closes it.
    fn show_list(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.adding = !self.adding;
        if self.adding {
            self.query.update(cx, |input, cx| {
                input.set_value("", window, cx);
                input.focus(window, cx);
            });
            self.data.update(cx, |d, cx| d.load_catalog(id, cx));
        }
        cx.notify();
    }

    fn add(&mut self, provider: &str, model: Model, cx: &mut Context<Self>) {
        self.adding = false;
        self.data.update(cx, |d, cx| {
            let mut models = d.provider(provider).map(|p| p.models.clone()).unwrap_or_default();
            models.push(model);
            d.set_models(provider, models, cx);
        });
        cx.notify();
    }

    /// Enter adds the first model that was found.
    pub(super) fn add_first(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let open = self
            .open
            .as_deref()
            .and_then(|id| self.data.read(cx).provider(id))
            .cloned();
        let Some(provider) = open.filter(|_| !self.query.read(cx).value().trim().is_empty()) else {
            return;
        };
        let catalog = self.data.read(cx).catalog(&provider.id);
        let (listed, loading) = catalog.map_or((&[][..], true), |c| (&c.models, c.loading));
        if let Some(first) = on_enter(listed, &provider.models, &self.query.read(cx).value(), loading) {
            self.add(&provider.id, first, cx);
        }
    }

    fn list(&self, provider: &Provider, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let catalog = self.data.read(cx).catalog(&provider.id);
        let (loading, error) = catalog.map_or((true, None), |c| (c.loading, c.error.clone()));
        let listed = catalog.map_or(&[][..], |c| &c.models);
        let offered = offers(listed, &provider.models, &self.query.read(cx).value());
        let quiet = |text: String| div().text_size(theme::CAPTION).text_color(p.dim).child(text);
        let state = if loading {
            Some(
                h_flex()
                    .gap(theme::SM)
                    .child(Spinner::new().small())
                    .child(quiet(format!("Asking {} for its models…", provider.name))),
            )
        } else if let Some(error) = error {
            let id = provider.id.clone();
            Some(
                h_flex()
                    .gap(theme::SM)
                    .child(
                        quiet(format!(
                            "The list did not load: {}. You can still type an id.",
                            error.trim_end_matches('.')
                        ))
                        .flex_1()
                        .min_w_0(),
                    )
                    .child(
                        Button::new("provider-list-retry")
                            .label("Try again")
                            .small()
                            .flex_none()
                            .rounded(theme::RADIUS_BUTTON)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.data.update(cx, |d, cx| d.load_catalog(&id, cx));
                            })),
                    ),
            )
        } else if offered.is_empty() {
            Some(h_flex().child(quiet("No other model. Type the id of one to add it.".into())))
        } else {
            None
        };
        let hover = p.hover;
        let rows = offered.into_iter().enumerate().map(|(ix, model)| {
            let (id, label) = (provider.id.clone(), model.label().to_string());
            let other = (model.id != label).then(|| model.id.clone());
            h_flex()
                .id(("provider-offer", ix))
                .w_full()
                .flex_none()
                .h(px(30.))
                .px(theme::SM)
                .gap(theme::SM)
                .rounded(theme::RADIUS_BUTTON)
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(cx.listener(move |this, _, _, cx| this.add(&id, model.clone(), cx)))
                .child(icons::dense::plus().size(px(12.)).flex_none().text_color(p.dim))
                .child(div().flex_1().min_w_0().truncate().child(label))
                .children(other.map(|id| {
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(theme::LABEL)
                        .text_color(p.dim)
                        .child(id)
                }))
        });
        v_flex()
            .w_full()
            .p(theme::SM)
            .gap(theme::SM)
            .rounded(theme::RADIUS_ROW)
            .border_1()
            .border_color(p.hairline)
            .child(Input::new(&self.query).small())
            .children(state)
            .child(
                v_flex()
                    .id(SharedString::from("provider-offers"))
                    .w_full()
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .children(rows),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str, name: &str) -> Model {
        Model {
            id: id.into(),
            name: name.into(),
            effort: "medium".into(),
            efforts: vec!["medium".into()],
        }
    }

    #[test]
    fn only_the_default_of_the_app_is_called_the_default() {
        let models = [model("opus", "Opus"), model("sonnet", "Sonnet")];
        let of = |provider: &str, model: &str, effort: &str| Use {
            provider: provider.into(),
            model: model.into(),
            effort: effort.into(),
        };
        let rows = |provider: &str, default: Option<&Use>| models.each_ref().map(|m| as_chosen(provider, m, default));
        let sonnet = of("claude", "sonnet", "max");
        assert_eq!(
            rows("claude", Some(&sonnet)),
            [(of("claude", "opus", "medium"), false), (sonnet.clone(), true)],
            "the second row is it, with the level the default picker shows"
        );
        assert!(rows("codex", Some(&sonnet)).iter().all(|(_, is_default)| !is_default));
        assert!(
            rows("claude", None).iter().all(|(_, is_default)| !is_default),
            "the first row of a provider is no default"
        );
        let own_setting = of("claude", "", "");
        assert!(
            rows("claude", Some(&own_setting))
                .iter()
                .all(|(_, is_default)| !is_default)
        );
    }

    #[test]
    fn the_list_searches_names_and_ids_and_takes_another_id() {
        let listed = [
            model("gpt-6-luna", "GPT-6-Luna"),
            model("gpt-6-sol", "GPT-6-Sol"),
            model("o9", "o9"),
        ];
        let chosen = [model("o9", "o9")];
        let ids = |query: &str| -> Vec<String> { offers(&listed, &chosen, query).into_iter().map(|m| m.id).collect() };
        assert_eq!(
            ids(""),
            ["gpt-6-luna", "gpt-6-sol"],
            "what is chosen is not offered again"
        );
        assert_eq!(ids("LUNA"), ["gpt-6-luna", "LUNA"]);
        assert_eq!(
            ids("gpt-6-luna"),
            ["gpt-6-luna"],
            "an id of the list is not offered twice"
        );
        let close = [model("gpt-6-mini", ""), model("gpt-6", "")];
        assert_eq!(offers(&close, &[], "gpt-6")[0].id, "gpt-6", "the exact one comes first");
        assert_eq!(ids(" my-model "), ["my-model"]);
        for refused in ["o9", "two words", "-c", "--model"] {
            assert!(ids(refused).is_empty(), "{refused}");
        }
        let added = |listed: &[Model], query: &str, loading| on_enter(listed, &chosen, query, loading).map(|m| m.id);
        assert_eq!(added(&[], "luna", true), None, "a search before the list is there");
        assert_eq!(added(&listed, "luna", true).as_deref(), Some("gpt-6-luna"));
        assert_eq!(added(&listed, "my-model", false).as_deref(), Some("my-model"));
        let typed = offers(&listed, &chosen, "my-model").remove(0);
        assert_eq!((typed.effort.as_str(), typed.efforts.len()), ("", COMMON_LEVELS.len()));
    }
}
