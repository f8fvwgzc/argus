//! The providers' data: `GET providers`, the list of models of each provider, and every change.
//!
//! A change shows at once and is sent in the background; the daemon's answer replaces it. An API
//! key is only ever handed on to the daemon: it is never kept here and never logged.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use gpui::{AppContext as _, Context, Entity, EventEmitter, SharedString, Subscription, Task};
use serde_json::{Value, json};

use crate::api::board::{BoardResponse, board_path};
use crate::api::providers::{
    Model, ModelsResponse, Provider, ProvidersResponse, Rule, Use, check_path, models_path, provider_path,
    providers_path,
};
use crate::api::{ApiError, Client};
use crate::state::{AppState, SettingsPage};
use crate::ui::projects::data::{Fetch, Remote, fetch, get_slow, load, post};

/// How often the providers are asked for while a page shows them, and while one is looked at.
const EVERY: Duration = Duration::from_secs(10);
const EVERY_CHECKING: Duration = Duration::from_millis(800);

/// What can be picked at a provider.
#[derive(Default)]
pub struct Catalog {
    pub models: Vec<Model>,
    pub error: Option<SharedString>,
    pub loading: bool,
}

/// The connections, the default and the rules.
pub struct ProviderData {
    state: Entity<AppState>,
    pub all: Option<Arc<ProvidersResponse>>,
    pub error: Option<SharedString>,
    /// The contexts a rule can name; asked for when the page opens.
    pub board: Remote<BoardResponse>,
    catalogs: HashMap<String, Catalog>,
    page_shown: bool,
    hash: u64,
    /// Raised by every change; an answer asked for before it is stale.
    changes: u64,
    sending: usize,
    poll: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

/// How a change ended, for the page that asked for it.
pub enum News {
    /// The daemon has the new key of the connection with this id.
    KeyStored(String),
    /// The same of a new address.
    AddressStored(String),
    /// The daemon did not take a change, and why.
    Refused(SharedString),
}

impl EventEmitter<News> for ProviderData {}

/// What stores a key, or removes it when it is empty, with the address it is for when that is new
/// too: in one request, so that a key is never tried at the address before.
fn key_patch(key: &str, address: Option<&str>) -> Value {
    let mut patch = json!({ "api_key": key });
    if let Some(address) = address {
        patch["base_url"] = address.into();
    }
    patch
}

impl ProviderData {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.observe(&state, |this, _, cx| this.follow(cx))];
        let mut data = Self {
            state,
            all: None,
            error: None,
            board: Remote::default(),
            catalogs: HashMap::new(),
            page_shown: false,
            hash: 0,
            changes: 0,
            sending: 0,
            poll: None,
            _subscriptions: subscriptions,
        };
        data.follow(cx);
        data
    }

    // ---------------------------------------------------------------- reads

    /// In the order they are tried.
    pub fn list(&self) -> &[Provider] {
        self.all.as_ref().map_or(&[], |a| &a.providers)
    }

    pub fn provider(&self, id: &str) -> Option<&Provider> {
        self.list().iter().find(|p| p.id == id)
    }

    pub fn rules(&self) -> &[Rule] {
        self.all.as_ref().map_or(&[], |a| &a.rules)
    }

    /// What does the work no rule names; `None`: the first provider that is connected.
    pub fn default_use(&self) -> Option<&Use> {
        self.all.as_ref().and_then(|a| a.default.as_ref())
    }

    pub fn catalog(&self, id: &str) -> Option<&Catalog> {
        self.catalogs.get(id)
    }

    // ---------------------------------------------------------------- polling

    /// Asks while a page is shown that names a model.
    fn wanted(&self, cx: &Context<Self>) -> bool {
        let state = self.state.read(cx);
        let settings = matches!(
            state.settings_shown(),
            Some(SettingsPage::Providers | SettingsPage::Review)
        );
        settings || state.shows_board() || state.shows_reviews()
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let page_shown = state.settings_shown() == Some(SettingsPage::Providers);
        let client = state.client();
        if page_shown && !self.page_shown {
            load(self, cx, client, board_path().into(), |d| &mut d.board, |_, _| {});
        }
        self.page_shown = page_shown;
        if !self.wanted(cx) {
            self.poll = None;
        } else if self.poll.is_none() {
            self.reload(cx);
        }
    }

    /// Asks again now.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let client = self.state.read(cx).client();
        self.poll = Some(cx.spawn(async move |weak, cx| {
            loop {
                let Ok((previous, changes)) = weak.read_with(cx, |this, _| (this.hash, this.changes)) else {
                    return;
                };
                let client = client.clone();
                let answer = cx
                    .background_spawn(async move { fetch::<ProvidersResponse>(&client, providers_path(), previous) })
                    .await;
                let next = weak.update(cx, |this, cx| {
                    this.apply(answer, changes, cx);
                    if !this.wanted(cx) {
                        this.poll = None;
                        return None;
                    }
                    let checking = this.list().iter().any(|p| p.state == "checking");
                    Some(if checking { EVERY_CHECKING } else { EVERY })
                });
                let Ok(Some(wait)) = next else { return };
                cx.background_executor().timer(wait).await;
            }
        }));
    }

    fn apply(&mut self, answer: Result<Fetch<ProvidersResponse>, ApiError>, changes: u64, cx: &mut Context<Self>) {
        if self.sending > 0 || changes != self.changes {
            return;
        }
        match answer {
            Ok(Fetch::Changed(all, hash)) => {
                let all = Arc::new(Arc::unwrap_or_clone(all).with_here());
                (self.all, self.hash, self.error) = (Some(all), hash, None);
                cx.notify();
            }
            Ok(Fetch::Unchanged) => {
                if self.error.take().is_some() {
                    cx.notify();
                }
            }
            Err(error) => {
                let text: SharedString = error.to_string().into();
                if self.error.as_ref() != Some(&text) {
                    self.error = Some(text);
                    cx.notify();
                }
            }
        }
    }

    // ---------------------------------------------------------------- changes

    /// Sends a change; every one of them is answered with all there is.
    fn send(
        &mut self,
        path: String,
        body: Value,
        done: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.changes += 1;
        self.sending += 1;
        let task = self
            .state
            .read(cx)
            .call(cx, move |c: &Client| post::<ProvidersResponse>(c, &path, &body));
        cx.spawn(async move |weak, cx| {
            let answer = task.await;
            weak.update(cx, |this, cx| {
                this.sending -= 1;
                // Whatever the daemon has now replaces what was shown on trust.
                this.hash = 0;
                match answer {
                    Ok(all) => {
                        if this.sending == 0 {
                            this.all = Some(Arc::new(all.with_here()));
                        }
                        done(this, cx);
                    }
                    Err(error) => cx.emit(News::Refused(error.to_string().into())),
                }
                this.reload(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Changes what is shown in place.
    fn edit(&mut self, change: impl FnOnce(&mut ProvidersResponse)) {
        if let Some(all) = &mut self.all {
            change(Arc::make_mut(all));
        }
    }

    /// Changes a connection: `shown` edits it at once, `patch` is what is sent.
    fn set(&mut self, id: &str, patch: Value, shown: impl FnOnce(&mut Provider), cx: &mut Context<Self>) {
        self.edit(|all| {
            if let Some(provider) = all.providers.iter_mut().find(|p| p.id == id) {
                shown(provider);
            }
        });
        self.send(provider_path(id), patch, |_, _| {}, cx);
    }

    pub fn set_enabled(&mut self, id: &str, on: bool, cx: &mut Context<Self>) {
        self.set(id, json!({ "enabled": on }), |p| p.enabled = on, cx);
    }

    /// Lets a CLI use the API key instead of its own sign-in.
    pub fn set_use_key(&mut self, id: &str, on: bool, cx: &mut Context<Self>) {
        self.set(id, json!({ "use_key": on }), |p| p.use_key = on, cx);
    }

    pub fn set_models(&mut self, id: &str, models: Vec<Model>, cx: &mut Context<Self>) {
        self.set(id, json!({ "models": models }), |p| p.models = models, cx);
    }

    /// Stores a new key, with the address it is for when that is new too, and tries it right away.
    pub fn set_key(&mut self, id: &str, key: &str, address: Option<&str>, cx: &mut Context<Self>) {
        let (id, moved) = (id.to_string(), address.is_some());
        self.send(
            provider_path(&id),
            key_patch(key, address),
            move |this, cx| {
                this.catalogs.clear();
                this.check(&id, cx);
                if moved {
                    cx.emit(News::AddressStored(id.clone()));
                }
                cx.emit(News::KeyStored(id));
            },
            cx,
        );
    }

    pub fn remove_key(&mut self, id: &str, cx: &mut Context<Self>) {
        self.send(
            provider_path(id),
            key_patch("", None),
            |this, _| this.catalogs.clear(),
            cx,
        );
    }

    pub fn set_address(&mut self, id: &str, address: &str, cx: &mut Context<Self>) {
        let id = id.to_string();
        self.send(
            provider_path(&id),
            json!({ "base_url": address }),
            |this, cx| {
                this.catalogs.clear();
                cx.emit(News::AddressStored(id));
            },
            cx,
        );
    }

    /// Looks at a connection again now.
    pub fn check(&mut self, id: &str, cx: &mut Context<Self>) {
        self.send(check_path(id), json!({}), |_, _| {}, cx);
    }

    /// The choice for work no rule names; `None`: the first provider that is connected.
    pub fn set_default(&mut self, pick: Option<Use>, cx: &mut Context<Self>) {
        let body = json!({ "default": pick });
        self.edit(|all| all.default = pick);
        self.send(providers_path().into(), body, |_, _| {}, cx);
    }

    /// Changes the list of rules, which is always sent whole.
    pub fn edit_rules(&mut self, change: impl FnOnce(&mut Vec<Rule>), cx: &mut Context<Self>) {
        self.edit(|all| change(&mut all.rules));
        let body = json!({ "rules": self.rules() });
        self.send(providers_path().into(), body, |_, _| {}, cx);
    }

    /// Asks what can be picked at a provider. The daemon asks the CLI or the API, which can take
    /// seconds.
    pub fn load_catalog(&mut self, id: &str, cx: &mut Context<Self>) {
        let catalog = self.catalogs.entry(id.to_string()).or_default();
        if catalog.loading {
            return;
        }
        (catalog.loading, catalog.error) = (true, None);
        let path = models_path(id);
        let task = self
            .state
            .read(cx)
            .call(cx, move |c| get_slow::<ModelsResponse>(c, &path));
        let id = id.to_string();
        cx.spawn(async move |weak, cx| {
            let answer = task.await;
            weak.update(cx, |this, cx| {
                let catalog = this.catalogs.entry(id).or_default();
                catalog.loading = false;
                match answer {
                    Ok(answer) => catalog.models = answer.models,
                    Err(error) => catalog.error = Some(error.to_string().into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_goes_with_the_address_it_is_for() {
        assert_eq!(key_patch("k", None), json!({ "api_key": "k" }));
        assert_eq!(
            key_patch("k", Some("https://gateway.test/v1")),
            json!({ "api_key": "k", "base_url": "https://gateway.test/v1" })
        );
    }
}
