//! The models that run on this computer: the program that runs them, the ones that are set up, the
//! ones other programs have installed, and the ones a click fetches.

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Subscription, Task, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::switch::Switch;
use gpui_component::{Disableable as _, Sizable as _, h_flex, v_flex};
use serde_json::{Value, json};

use super::page::part_head;
use crate::api::ApiError;
use crate::api::local::{
    Found, Getting, Installed, Last, LocalModel, LocalModels, Offer, Served, Smaller, local_call, local_model_path,
    local_path, served_path,
};
use crate::state::{AppState, SettingsPage};
use crate::theme::{self, Palette};
use crate::ui::projects::data::{Fetch, fetch, get_slow, post};
use crate::ui::prompts::{copy_chip, rich_text};
use crate::ui::settings::{group, setting_row};
use crate::ui::widgets::{self, Tone};
use crate::ui::{icons, overlay};

/// How often the engine is asked while the page shows, and while something goes on.
const EVERY: Duration = Duration::from_secs(10);
const EVERY_BUSY: Duration = Duration::from_millis(700);

pub struct Here {
    state: Entity<AppState>,
    all: Option<Arc<LocalModels>>,
    found: Option<Found>,
    /// Argus looks for installed models now.
    looking: bool,
    /// The engine is from before these models: there is no card.
    older: bool,
    /// What did not work last.
    refused: Option<SharedString>,
    /// A path or an address, and what the server there has.
    typed: Entity<InputState>,
    served: Option<Served>,
    shown: bool,
    hash: u64,
    changes: u64,
    sending: usize,
    poll: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Here {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let typed =
            cx.new(|cx| InputState::new(window, cx).placeholder("~/models/model.gguf or http://127.0.0.1:1234"));
        let subscriptions = vec![
            cx.observe(&state, |this, _, cx| this.follow(cx)),
            cx.subscribe_in(&typed, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.add_typed(window, cx),
                InputEvent::Change => {
                    this.served = None;
                    cx.notify();
                }
                _ => {}
            }),
        ];
        let mut here = Self {
            state,
            all: None,
            found: None,
            looking: false,
            older: false,
            refused: None,
            typed,
            served: None,
            shown: false,
            hash: 0,
            changes: 0,
            sending: 0,
            poll: None,
            _subscriptions: subscriptions,
        };
        here.follow(cx);
        here
    }

    // ---------------------------------------------------------------- asking

    fn follow(&mut self, cx: &mut Context<Self>) {
        let shown = self.state.read(cx).settings_shown() == Some(SettingsPage::Providers);
        if shown && !self.shown {
            self.refused = None;
            self.look(cx);
        }
        self.shown = shown;
        if !shown {
            self.poll = None;
        } else if self.poll.is_none() {
            self.reload(cx);
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let client = self.state.read(cx).client();
        self.poll = Some(cx.spawn(async move |weak, cx| {
            loop {
                let Ok((previous, changes)) = weak.read_with(cx, |this, _| (this.hash, this.changes)) else {
                    return;
                };
                let client = client.clone();
                let answer = cx
                    .background_spawn(async move { fetch::<LocalModels>(&client, local_path(), previous) })
                    .await;
                let next = weak.update(cx, |this, cx| {
                    this.apply(answer, changes, cx);
                    if !this.shown || this.older {
                        this.poll = None;
                        return None;
                    }
                    let busy = this.all.as_ref().is_some_and(|all| all.is_busy());
                    Some(if busy { EVERY_BUSY } else { EVERY })
                });
                let Ok(Some(wait)) = next else { return };
                cx.background_executor().timer(wait).await;
            }
        }));
    }

    fn apply(&mut self, answer: Result<Fetch<LocalModels>, ApiError>, changes: u64, cx: &mut Context<Self>) {
        if self.sending > 0 || changes != self.changes {
            return;
        }
        match answer {
            Ok(Fetch::Changed(all, hash)) => {
                self.hash = hash;
                self.take(all, cx);
            }
            Ok(Fetch::Unchanged) => {}
            Err(ApiError::Status { status: 404, .. }) => {
                self.older = true;
                cx.notify();
            }
            // The page says already that the engine does not answer.
            Err(_) => {}
        }
    }

    fn take(&mut self, all: Arc<LocalModels>, cx: &mut Context<Self>) {
        let goes_on = |all: &LocalModels| all.getting.as_ref().is_some_and(Getting::goes_on);
        // What was fetched is a model now.
        let ended = self.all.as_deref().is_some_and(goes_on) && !goes_on(&all);
        self.all = Some(all);
        if ended {
            self.look(cx);
        }
        cx.notify();
    }

    /// Looks for models that other programs have installed.
    fn look(&mut self, cx: &mut Context<Self>) {
        if self.looking {
            return;
        }
        self.looking = true;
        let task = self
            .state
            .read(cx)
            .call(cx, |client| get_slow::<Found>(client, &local_call("found")));
        cx.spawn(async move |weak, cx| {
            let found = task.await;
            weak.update(cx, |this, cx| {
                this.looking = false;
                if let Ok(found) = found {
                    this.found = Some(found);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    // ---------------------------------------------------------------- changes

    /// Sends a change, which is answered with all there is.
    fn send(&mut self, path: String, body: Value, cx: &mut Context<Self>) {
        self.changes += 1;
        self.sending += 1;
        self.refused = None;
        let task = self
            .state
            .read(cx)
            .call(cx, move |client| post::<LocalModels>(client, &path, &body));
        cx.spawn(async move |weak, cx| {
            let answer = task.await;
            weak.update(cx, |this, cx| {
                this.sending -= 1;
                this.hash = 0;
                match answer {
                    Ok(all) => {
                        this.take(Arc::new(all), cx);
                        this.look(cx);
                    }
                    Err(error) => this.refused = Some(error.to_string().into()),
                }
                this.reload(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Adds the file whose path was typed, or asks the server at the typed address what it has.
    fn add_typed(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let typed = self.typed.read(cx).value().trim().to_string();
        if typed.is_empty() {
            return;
        }
        if !is_address(&typed) {
            return self.send(local_call("add"), json!({ "file": typed }), cx);
        }
        self.refused = None;
        let task = self
            .state
            .read(cx)
            .call(cx, move |client| get_slow::<Served>(client, &served_path(&typed)));
        cx.spawn(async move |weak, cx| {
            let answer = task.await;
            weak.update(cx, |this, cx| {
                match answer {
                    Ok(served) => this.served = Some(served),
                    Err(error) => this.refused = Some(error.to_string().into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn remove(&self, model: &LocalModel, window: &mut Window, cx: &mut Context<Self>) {
        let (here, path) = (cx.entity(), local_model_path(&model.id));
        let offers = self.found.iter().flat_map(|found| &found.offers);
        let again = offers.into_iter().any(|offer| offer.added.as_ref() == Some(&model.id));
        let (verb, about) = match model.own {
            true => ("Delete", deletes(model.size_gb.as_deref(), again)),
            false => (
                "Remove",
                "Argus and Codex can no longer use it. Its file stays where it is.".to_string(),
            ),
        };
        overlay::Question::new(format!("{verb} {}?", model.name))
            .text(about)
            .deletes(verb)
            .ask(window, cx, move |_, cx| {
                here.update(cx, |this, cx| this.send(path.clone(), json!({ "remove": true }), cx));
            });
    }

    /// Deletes what Argus downloaded as `id` and no model uses.
    fn delete(&self, it: &Installed, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let here = cx.entity();
        let offers = self.found.iter().flat_map(|found| &found.offers);
        let again = offers.into_iter().any(|offer| offer.id == id);
        overlay::Question::new(format!("Delete {}?", it.name))
            .text(deletes(it.size_gb.as_deref(), again))
            .deletes("Delete")
            .ask(window, cx, move |_, cx| {
                here.update(cx, |this, cx| this.send(local_call("delete"), json!({ "id": id }), cx));
            });
    }

    // ---------------------------------------------------------------- what is shown

    fn button(&self, id: String, label: impl Into<SharedString>) -> Button {
        Button::new(SharedString::from(id))
            .label(label)
            .small()
            .flex_none()
            .rounded(theme::RADIUS_BUTTON)
            .disabled(self.sending > 0)
    }

    /// The button that sends `body` to `local-models/<what>`.
    fn sends(
        &self,
        id: String,
        label: impl Into<SharedString>,
        what: &'static str,
        body: Value,
        cx: &Context<Self>,
    ) -> Button {
        self.button(id, label)
            .on_click(cx.listener(move |this, _, _, cx| this.send(local_call(what), body.clone(), cx)))
    }

    fn program(&self, all: &LocalModels, p: &Palette, cx: &Context<Self>) -> AnyElement {
        if let Some(offer) = &all.program.offer {
            let elsewhere = !all.models.is_empty() && all.models.iter().all(|model| model.address.is_some());
            let about = format!(
                "{} {}, {}.",
                match elsewhere {
                    true => "Your models do not need it: it is only for Llama and Qwen3 files.",
                    false => "Runs Llama and Qwen3 files on this computer.",
                },
                offer.size,
                offer.about.trim_end_matches('.')
            );
            return self.to_get(offer, "Install".into(), about, all, p, cx);
        }
        let running = matches!(all.server.state.as_str(), "starting" | "running");
        let stop = running.then(|| self.sends("local-stop".into(), "Stop", "stop", json!({}), cx));
        let text = all.program.problem.clone().unwrap_or_else(|| all.server.text.clone());
        let name = match &all.program.version {
            Some(version) => format!("llama.blood {version}"),
            None => "llama.blood".to_string(),
        };
        setting_row(name, Some(text.into()), div().children(stop).into_any_element(), p)
    }

    /// What a click fetches, or how far it is.
    fn to_get(
        &self,
        offer: &Offer,
        label: SharedString,
        about: String,
        all: &LocalModels,
        p: &Palette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let getting = all.getting.as_ref();
        let (now, other) = (
            getting.filter(|it| it.id == offer.id),
            getting.is_some_and(|it| it.goes_on() && it.id != offer.id),
        );
        let (line, control, below) = match now {
            Some(it) if it.goes_on() => (
                fetched(it),
                Some(self.sends("local-get-stop".into(), "Stop", "get/stop", json!({}), cx)),
                None,
            ),
            _ => (
                about,
                offer.problem.is_none().then(|| {
                    self.sends(
                        format!("local-get-{}", offer.id),
                        label,
                        "get",
                        json!({ "id": offer.id }),
                        cx,
                    )
                    .disabled(other || self.sending > 0)
                }),
                now.filter(|it| it.state == "failed")
                    .map(|it| it.text.clone())
                    .or_else(|| offer.problem.clone()),
            ),
        };
        row(
            &offer.name,
            line,
            control.map(IntoElement::into_any_element).into_iter().collect(),
            below,
            p,
        )
    }

    /// Looks for a smaller form of a model that Docker keeps in its full form.
    fn look_smaller(&self, of: Option<&Value>, all: &LocalModels, cx: &Context<Self>) -> Option<AnyElement> {
        let of = of?;
        let looked = all.smaller_of(of);
        // What was found has a row of its own.
        if looked.is_some_and(|it| it.offer.is_some()) {
            return None;
        }
        let name = of["name"].as_str().unwrap_or_default();
        let button = self
            .sends(
                format!("local-smaller-{name}"),
                "Smaller form",
                "smaller",
                of.clone(),
                cx,
            )
            .tooltip("Look for a form of this model that takes less memory")
            .loading(looked.is_some_and(Smaller::goes_on))
            .disabled(self.sending > 0 || all.smaller.as_ref().is_some_and(Smaller::goes_on));
        Some(button.into_any_element())
    }

    /// The smaller form that was found, which Docker fetches after a click, or why there is none.
    fn smaller(&self, of: Option<&Value>, all: &LocalModels, p: &Palette, cx: &Context<Self>) -> Option<AnyElement> {
        let looked = all.smaller_of(of?)?;
        let Some(offer) = &looked.offer else {
            let text = div().text_size(theme::CAPTION).text_color(p.dim);
            return Some(text.child(looked.text.clone()).into_any_element());
        };
        if offer.added.is_some() {
            return None;
        }
        let about = format!("{}. Docker fetches it and runs it.", offer.about.trim_end_matches('.'));
        let label = format!("Download {}", offer.size);
        Some(self.to_get(offer, label.into(), about, all, p, cx))
    }

    fn model(&self, model: &LocalModel, all: &LocalModels, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let path = local_model_path(&model.id);
        let here = cx.entity().downgrade();
        let (windows, current) = (model.windows.clone(), model.window);
        let window = self
            .button(
                format!("local-window-{}", model.id),
                format!("{} tokens", thousands(current)),
            )
            .dropdown_caret(true)
            .tooltip("How long a conversation with it can be")
            .dropdown_menu({
                let path = path.clone();
                move |menu, _, _| {
                    windows.iter().cloned().fold(menu, |menu, size| {
                        let (here, path) = (here.clone(), path.clone());
                        menu.item(
                            PopupMenuItem::new(size_words(size.tokens, size.needs_gb.as_deref()))
                                .checked(size.tokens == current)
                                .on_click(move |_, _, cx| {
                                    let body = json!({ "window": size.tokens });
                                    here.update(cx, |this, cx| this.send(path.clone(), body, cx)).ok();
                                }),
                        )
                    })
                }
            });
        let tried = all.tried.as_ref().filter(|tried| tried.id == model.id);
        let asking = tried.is_some_and(|tried| tried.state == "asking");
        let ask = self
            .button(format!("local-try-{}", model.id), "Try it")
            .loading(asking)
            .on_click(cx.listener(move |this, _, _, cx| this.send(format!("{path}/try"), json!({}), cx)));
        let remove = self
            .button(
                format!("local-remove-{}", model.id),
                if model.own { "Delete" } else { "Remove" },
            )
            .ghost()
            .on_click({
                let model = model.clone();
                cx.listener(move |this, _, window, cx| this.remove(&model, window, cx))
            });
        let below = match tried {
            _ if model.problem.is_some() => model.problem.clone(),
            Some(tried) if asking && !tried.text.is_empty() => Some(tried.text.clone()),
            Some(_) if asking && all.server.state == "starting" => Some(all.server.text.clone()),
            Some(_) if asking => Some("It reads the question.".to_string()),
            Some(tried) if tried.state == "ok" => Some(format!("It answered: {}", tried.text)),
            Some(tried) => Some(tried.text.clone()),
            None => {
                let last = all.last.as_ref().filter(|last| last.id == model.id);
                // Why it gave no answer has the advice in it already.
                let note = model.note.clone().filter(|_| last.is_none_or(|last| last.ok));
                let lines: Vec<String> = last.map(last_line).into_iter().chain(note).collect();
                (!lines.is_empty()).then(|| lines.join(" "))
            }
        };
        let smaller = self.look_smaller(model.smaller.as_ref(), all, cx);
        let controls = smaller.into_iter().chain([
            window.into_any_element(),
            ask.into_any_element(),
            remove.into_any_element(),
        ]);
        row(&model.name, model_line(model), controls.collect(), below, p)
    }

    fn installed(&self, ix: usize, it: &Installed, all: &LocalModels, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let control = match (&it.added, &it.add) {
            (Some(_), _) => Some(
                div()
                    .text_size(theme::CAPTION)
                    .text_color(p.dim)
                    .child("Added")
                    .into_any_element(),
            ),
            (None, Some(add)) => Some(
                self.sends(format!("local-add-{ix}"), "Add", "add", add.clone(), cx)
                    .into_any_element(),
            ),
            (None, None) => None,
        };
        let delete = it.delete.clone().filter(|_| it.added.is_none()).map(|id| {
            let it = it.clone();
            self.button(format!("local-delete-{ix}"), "Delete")
                .ghost()
                .on_click(cx.listener(move |this, _, window, cx| this.delete(&it, id.clone(), window, cx)))
                .into_any_element()
        });
        // One that was added has the button in its own row above.
        let smaller = it.smaller.as_ref().filter(|_| it.added.is_none());
        let smaller = self.look_smaller(smaller, all, cx);
        row(
            &it.name,
            installed_line(it),
            smaller.into_iter().chain(control).chain(delete).collect(),
            it.note.clone(),
            p,
        )
    }

    /// Where a path or an address goes, with the models of the server that was asked.
    fn other(&self, p: &Palette, cx: &Context<Self>) -> Vec<AnyElement> {
        let typed = self.typed.read(cx).value();
        let typed = typed.trim();
        let label = if is_address(typed) { "Look there" } else { "Add" };
        let field = v_flex()
            .w_full()
            .gap(theme::XS)
            .child(div().child("Another one"))
            .child(
                div()
                    .text_size(theme::CAPTION)
                    .text_color(p.dim)
                    .child("The path of a GGUF file, or the address of a server on this computer."),
            )
            .child(
                h_flex()
                    .w_full()
                    .pt(theme::XS)
                    .gap(theme::SM)
                    .child(div().flex_1().min_w_0().child(Input::new(&self.typed).small()))
                    .child(
                        self.button("local-typed".into(), label)
                            .disabled(typed.is_empty() || self.sending > 0)
                            .on_click(cx.listener(|this, _, window, cx| this.add_typed(window, cx))),
                    ),
            )
            .into_any_element();
        let served = self.served.iter().flat_map(|served| {
            let none = served
                .models
                .is_empty()
                .then(|| row(&served.address, "This server has no model.".into(), Vec::new(), None, p));
            let models = served.models.iter().enumerate().map(|(ix, name)| {
                let add = json!({ "address": served.address, "served": name });
                let add = self.sends(format!("local-served-{ix}"), "Add", "add", add, cx);
                row(
                    name,
                    format!("Runs at {}", bare(&served.address)),
                    vec![add.into_any_element()],
                    None,
                    p,
                )
            });
            none.into_iter().chain(models).collect::<Vec<_>>()
        });
        std::iter::once(field).chain(served).collect()
    }

    /// How a model is used: by Argus's own agent, and in Codex by who wants that.
    fn how(&self, model: &LocalModel, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let command = format!("codex -m {}", model.slug);
        let words = [
            (
                "In an issue, choose it in the model menu: Argus's own agent works with it. In Codex: ".to_string(),
                false,
            ),
            ("/model".to_string(), true),
            (" or:".to_string(), false),
        ];
        v_flex()
            .w_full()
            .gap(theme::SM)
            .child(
                h_flex()
                    .gap(theme::ICON_GAP)
                    .text_size(theme::CAPTION)
                    .child(rich_text(&words, p.ink, cx))
                    .child(crate::ui::parts::about("about-local", format!("{LATER} {HONEST}"), p)),
            )
            .child(
                h_flex()
                    .w_full()
                    .px(theme::MD)
                    .py(theme::XS)
                    .gap(theme::SM)
                    .rounded(theme::RADIUS_ROW)
                    .bg(p.muted)
                    .child(widgets::mono(command.clone(), cx).flex_1().min_w_0().truncate())
                    .child(copy_chip("local-command", &command)),
            )
            .into_any_element()
    }
}

/// Codex asks for the list of models from time to time.
const LATER: &str = "A new model is in that menu after five minutes at most; the command works at once.";
/// What nobody should find out after an afternoon of work.
const HONEST: &str = "Models that fit on a laptop are much weaker at coding than the large ones. They are good for \
                      questions and small changes.";

impl Render for Here {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let Some(all) = self.all.clone().filter(|_| !self.older) else {
            return div().into_any_element();
        };
        let on = Switch::new("local-on")
            .small()
            .checked(all.on)
            .accessibility_label("Use models on this computer")
            .on_click(cx.listener(|this, on: &bool, _, cx| {
                if let Some(all) = &mut this.all {
                    Arc::make_mut(all).on = *on;
                }
                this.send(local_path().into(), json!({ "on": on }), cx);
            }));
        let mut rows = vec![setting_row(
            "Use models on this computer",
            None,
            on.into_any_element(),
            &p,
        )];
        let wrong = [all.settings_error.clone().map(SharedString::from), self.refused.clone()];
        rows.extend(wrong.into_iter().flatten().map(|text| {
            widgets::banner(Tone::Warn, &p)
                .text_size(theme::CAPTION)
                .child(div().flex_1().min_w_0().child(text))
                .into_any_element()
        }));
        if all.on {
            if !not_needed(&all) {
                rows.push(self.program(&all, &p, cx));
            }
            for model in &all.models {
                rows.push(self.model(model, &all, &p, cx));
                rows.extend(self.smaller(model.smaller.as_ref(), &all, &p, cx));
            }
            rows.extend(all.models.first().map(|model| self.how(model, &p, cx)));
            let again = Button::new("local-look")
                .label("Look again")
                .icon(icons::dense::refresh().size(px(12.)))
                .ghost()
                .small()
                .rounded(theme::RADIUS_BUTTON)
                .loading(self.looking)
                .on_click(cx.listener(|this, _, _, cx| this.look(cx)))
                .into_any_element();
            rows.push(part_head("Installed on this computer", Some(again), &p));
            let files = self.found.as_ref().map_or(&[][..], |found| &found.files);
            if files.is_empty() && self.found.is_some() {
                rows.push(
                    div()
                        .text_size(theme::CAPTION)
                        .text_color(p.dim)
                        .child("None found in Docker, Hugging Face's folder, Ollama, LM Studio or llama.cpp.")
                        .into_any_element(),
                );
            }
            for (ix, it) in files.iter().enumerate() {
                rows.push(self.installed(ix, it, &all, &p, cx));
                let smaller = it.smaller.as_ref().filter(|_| it.added.is_none());
                rows.extend(self.smaller(smaller, &all, &p, cx));
            }
            let offers = self.found.iter().flat_map(|found| &found.offers);
            let offers: Vec<&Offer> = offers.filter(|offer| offer.added.is_none()).collect();
            if !offers.is_empty() {
                rows.push(part_head("Download one", None, &p));
            }
            rows.extend(offers.into_iter().map(|offer| {
                let label = if offer.here {
                    "Add".into()
                } else {
                    format!("Download {}", offer.size)
                };
                self.to_get(offer, label.into(), offer_line(offer), &all, &p, cx)
            }));
            rows.extend(self.other(&p, cx));
        }
        group(Some("Models on this computer"), rows, &p)
    }
}

/// A name with a line about it, what can be done on its right, and what there is to know below.
fn row(name: &str, line: String, controls: Vec<AnyElement>, below: Option<String>, p: &Palette) -> AnyElement {
    let small = |text: String| {
        div()
            .text_size(theme::CAPTION)
            .text_color(p.dim)
            .child(text.replace('`', ""))
    };
    v_flex()
        .w_full()
        .gap(theme::XS)
        .child(
            h_flex()
                .w_full()
                .min_h(px(28.))
                .gap(theme::LG)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(div().font_weight(FontWeight::MEDIUM).truncate().child(name.to_string()))
                        .child(small(line)),
                )
                .child(h_flex().flex_none().gap(theme::SM).children(controls)),
        )
        .children(below.filter(|text| !text.is_empty()).map(small))
        .into_any_element()
}

/// Something that a server is asked at, and not a file.
fn is_address(typed: &str) -> bool {
    typed.starts_with("http://") || typed.starts_with("https://")
}

/// An address without what every one of them has.
fn bare(address: &str) -> &str {
    let address = address.trim_start_matches("http://").trim_end_matches('/');
    address.trim_end_matches("/v1").trim_end_matches("/engines")
}

/// `32k` for 32,768.
fn thousands(tokens: u32) -> String {
    match tokens % 1024 {
        0 => format!("{}k", tokens / 1024),
        _ => widgets::n(tokens),
    }
}

/// `32k tokens, 8 GB of memory`.
fn size_words(tokens: u32, needs_gb: Option<&str>) -> String {
    let tokens = format!("{} tokens", thousands(tokens));
    match needs_gb {
        Some(gb) => format!("{tokens}, {gb} GB of memory"),
        None => tokens,
    }
}

fn model_line(model: &LocalModel) -> String {
    let runs = match (&model.by, &model.address) {
        (Some(by), Some(address)) => Some(format!("{by} runs it at {}", bare(address))),
        (None, Some(address)) => Some(format!("runs at {}", bare(address))),
        (Some(by), None) => Some(format!("{by} runs it")),
        (None, None) => None,
    };
    let needs = model.needs_gb.as_ref().map(|gb| format!("{gb} GB of memory"));
    let parts = std::iter::once(model.slug.clone()).chain(runs).chain(needs);
    parts.collect::<Vec<_>>().join(" · ")
}

/// When a model answered last, in Codex or here, or why it did not.
fn last_line(last: &Last) -> String {
    let ago = match last.minutes {
        0 => "just now".to_string(),
        1 => "a minute ago".to_string(),
        minutes if minutes < 60 => format!("{minutes} minutes ago"),
        minutes if minutes < 120 => "an hour ago".to_string(),
        minutes => format!("{} hours ago", minutes / 60),
    };
    match last.ok {
        true => format!("It works: it answered {ago}. {}", last.text),
        false => format!("It gave no answer {ago}. {}", last.text),
    }
}

fn installed_line(it: &Installed) -> String {
    let size = it.size_gb.as_ref().map(|gb| format!("{gb} GB"));
    let needs = it.needs_gb.as_ref().map(|gb| format!("needs {gb} GB of memory"));
    let at = it.address.as_ref().map(|address| format!("runs at {}", bare(address)));
    let parts = std::iter::once(it.from.clone()).chain(size).chain(needs).chain(at);
    parts.collect::<Vec<_>>().join(" · ")
}

/// What a click on Delete does, for a file of `size` gigabytes.
fn deletes(size: Option<&str>, again: bool) -> String {
    let size = size.map_or_else(String::new, |gb| format!(" ({gb} GB)"));
    let again = if again { " You can download it again here." } else { "" };
    format!("Its file{size} is deleted from this computer.{again}")
}

fn offer_line(offer: &Offer) -> String {
    match &offer.needs_gb {
        Some(gb) => format!("{} · needs {gb} GB of memory", offer.about),
        None => offer.about.clone(),
    }
}

/// How far a download is.
fn fetched(it: &Getting) -> String {
    match it.state.as_str() {
        "checking" => "Downloaded. Argus checks that the file is the right one.".into(),
        _ => format!("Downloading: {} %, {}", it.percent, it.text),
    }
}

/// llama.blood is installed and has nothing to do: every model of the list is served by another
/// program. Its row would only say that no model is in memory, which reads like a fault.
fn not_needed(all: &LocalModels) -> bool {
    let program = &all.program;
    let idle = !matches!(all.server.state.as_str(), "starting" | "running");
    let elsewhere = !all.models.is_empty() && all.models.iter().all(|model| model.address.is_some());
    program.offer.is_none() && program.problem.is_none() && idle && elsewhere
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_without_work_has_no_row() {
        let served = LocalModel {
            address: Some("http://127.0.0.1:12434/engines/v1".into()),
            ..Default::default()
        };
        let mut all = LocalModels {
            models: vec![served],
            ..Default::default()
        };
        assert!(not_needed(&all));
        // It runs, it has a problem, or it is not installed: then there is something to say or do.
        all.server.state = "running".into();
        assert!(!not_needed(&all));
        all.server.state = "stopped".into();
        all.program.problem = Some("It does not start.".into());
        assert!(!not_needed(&all));
        all.program.problem = None;
        all.program.offer = Some(Offer::default());
        assert!(!not_needed(&all));
        all.program.offer = None;
        // A file of the list needs it, and so does a list that is empty still.
        all.models.push(LocalModel::default());
        assert!(!not_needed(&all));
        all.models.clear();
        assert!(!not_needed(&all));
    }

    #[test]
    fn a_question_before_deleting_says_what_goes() {
        assert_eq!(
            deletes(Some("9"), false),
            "Its file (9 GB) is deleted from this computer."
        );
        assert_eq!(
            deletes(None, true),
            "Its file is deleted from this computer. You can download it again here."
        );
    }

    #[test]
    fn a_model_is_told_in_few_words() {
        assert_eq!(thousands(32_768), "32k");
        assert_eq!(size_words(65_536, Some("12.6")), "64k tokens, 12.6 GB of memory");
        assert_eq!(size_words(1_000, None), "1,000 tokens");
        let served = LocalModel {
            slug: "local/gemma3".into(),
            address: Some("http://127.0.0.1:12434/engines/v1".into()),
            needs_gb: None,
            ..Default::default()
        };
        assert_eq!(model_line(&served), "local/gemma3 · runs at 127.0.0.1:12434");
        let file = LocalModel {
            slug: "local/qwen3-4b".into(),
            by: Some("llama.blood".into()),
            ..Default::default()
        };
        assert_eq!(model_line(&file), "local/qwen3-4b · llama.blood runs it");
        let needs = LocalModel {
            needs_gb: Some("16.5".into()),
            by: Some("Docker".into()),
            ..served
        };
        assert_eq!(
            model_line(&needs),
            "local/gemma3 · Docker runs it at 127.0.0.1:12434 · 16.5 GB of memory"
        );
        let docker = Installed {
            from: "Docker".into(),
            size_gb: Some("2.5".into()),
            needs_gb: Some("8".into()),
            ..Default::default()
        };
        assert_eq!(installed_line(&docker), "Docker · 2.5 GB · needs 8 GB of memory");
        assert!(is_address("http://localhost:1234") && !is_address("~/models/a.gguf"));
    }

    #[test]
    fn the_last_answer_says_when_it_was() {
        let it = |minutes, ok| Last {
            minutes,
            ok,
            text: "Read 900 tokens in 1.2 s.".into(),
            ..Default::default()
        };
        assert_eq!(
            last_line(&it(0, true)),
            "It works: it answered just now. Read 900 tokens in 1.2 s."
        );
        assert!(last_line(&it(1, true)).contains("answered a minute ago."));
        assert!(last_line(&it(2, true)).contains("answered 2 minutes ago."));
        assert!(last_line(&it(61, true)).contains("answered an hour ago."));
        assert!(last_line(&it(125, false)).starts_with("It gave no answer 2 hours ago. Read"));
    }

    #[test]
    fn a_download_says_how_far_it_is() {
        let it = |state: &str| Getting {
            state: state.into(),
            percent: 40,
            text: "1 GB of 2.5 GB".into(),
            ..Default::default()
        };
        assert_eq!(fetched(&it("loading")), "Downloading: 40 %, 1 GB of 2.5 GB");
        assert!(fetched(&it("checking")).contains("checks"));
    }
}
