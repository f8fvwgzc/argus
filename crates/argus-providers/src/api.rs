//! The HTTP calls (desktop/DESIGN.md section 10). No answer holds a key.

use crate::file::Saved;
use crate::{catalog, lock, near, secrets, Kept, KeySource, List, Model, ProviderId, Providers, LIST_HOLDS};
use anyhow::{anyhow, bail, Result};
use argus_core::terminal;
use argus_projects::Call;
use serde_json::{json, Value};
use std::time::Instant;

impl Providers {
    /// True when `path` (after `/argus/api/`) is one of these calls.
    pub fn handles(path: &str) -> bool {
        path == "providers" || path.starts_with("providers/")
    }

    /// Answer one call. An error is the caller's (the daemon answers 400).
    pub fn handle(&self, call: &Call) -> Result<Value> {
        let path: Vec<&str> = call.path.trim_end_matches('/').split('/').collect();
        if call.method == "POST" {
            call.only_local()?;
        }
        match (call.method, &path[1..]) {
            ("GET", []) => {}
            ("POST", []) => self.set_choices(call.body)?,
            ("POST", [id]) => self.set_connection(known(id)?, call.body)?,
            ("POST", [id, "check"]) => self.check(known(id)?),
            ("GET", [id, "models"]) => {
                // It starts a program, or sends a request with the user's key.
                call.only_local()?;
                return Ok(json!({ "models": self.models(known(id)?)? }));
            }
            _ => bail!("no such endpoint"),
        }
        Ok(self.json())
    }

    /// `GET providers`.
    fn json(&self) -> Value {
        let kept = lock(&self.kept);
        let providers: Vec<Value> = ProviderId::ALL.iter().map(|id| self.provider(&kept, *id)).collect();
        let mut all = json!({ "providers": providers, "default": kept.saved.default, "rules": kept.saved.rules });
        all["here"] = self.here();
        let damage = kept.damage.as_ref().map(|damage| &damage.text);
        let damage: Vec<&str> = damage
            .into_iter()
            .chain(&kept.keys.damage)
            .map(String::as_str)
            .collect();
        if !damage.is_empty() {
            all["settings_error"] = json!(damage.join(" "));
        }
        all
    }

    /// The models of this computer in the form of a provider; null when none is set up. A choice
    /// of one names the provider `codex`, see `near`.
    fn here(&self) -> Value {
        let models: Vec<Model> = self.near().into_iter().map(|near| near.model).collect();
        if models.is_empty() {
            return Value::Null;
        }
        json!({
            "id": "local",
            "name": near::AGENT,
            "kind": "local",
            "can": ProviderId::Openai.can(),
            "enabled": true,
            "state": "ready",
            "detail": "Argus's own agent works with them, without Codex",
            "models": models,
        })
    }

    fn provider(&self, kept: &Kept, id: ProviderId) -> Value {
        let set = kept.saved.of(id);
        let now = self.standing(kept, id);
        json!({
            "id": id,
            "name": id.name(),
            "kind": if id.is_cli() { "cli" } else { "api" },
            "can": id.can(),
            "enabled": set.enabled,
            "state": now.state,
            "detail": now.detail,
            "path": now.program,
            "version": now.version,
            "key": now.key.map(|source| match source {
                KeySource::File => "file",
                KeySource::Env(_) => "env",
            }),
            "use_key": set.use_key,
            "base_url": (!id.is_cli()).then(|| kept.saved.base_url(id)),
            "models": set.models,
        })
    }

    fn set_choices(&self, body: &Value) -> Result<()> {
        let mut kept = lock(&self.kept);
        let mut saved = kept.saved.clone();
        saved.set_choices(body)?;
        self.save(&mut kept, saved)
    }

    /// The rules for the project `from` are for `to` now: its work went on there.
    pub fn follow_project(&self, from: &str, to: &str) -> Result<()> {
        let mut kept = lock(&self.kept);
        let mut saved = kept.saved.clone();
        let mine = saved
            .rules
            .iter_mut()
            .filter(|rule| rule.project.as_deref() == Some(from));
        let moved = mine.map(|rule| rule.project = Some(to.to_string())).count();
        match moved {
            0 => Ok(()),
            _ => self.save(&mut kept, saved),
        }
    }

    /// Write the settings, then take them over.
    fn save(&self, kept: &mut Kept, saved: Saved) -> Result<()> {
        if let Some(damage) = kept.damage.as_ref().filter(|damage| damage.only_copy) {
            bail!("nothing was saved. {}", damage.text);
        }
        saved.store(&self.data_dir)?;
        kept.saved = saved;
        kept.damage = None;
        Ok(())
    }

    fn set_connection(&self, id: ProviderId, body: &Value) -> Result<()> {
        let mut kept = lock(&self.kept);
        let mut saved = kept.saved.clone();
        let new_key = saved.set_connection(id, body)?;
        let api = id.api();
        if id.is_cli() && new_key.is_some() && !secrets::same_host(saved.base_url(api), secrets::own_url(api)) {
            bail!(
                "the saved key belongs to {}, which is set to another address",
                api.name()
            );
        }
        let url = saved.base_url(api).to_string();
        let stale = kept.keys.has(api) && kept.keys.for_address(api, &url).is_none();
        let changed = new_key.is_some() || url != kept.saved.base_url(api);
        // The settings go first: when they cannot be written, the old key stays.
        // A stop after them leaves no key with a host it was not given for, as
        // its address is stored with it.
        self.save(&mut kept, saved)?;
        if changed {
            // What was seen with the old key says nothing about the new one.
            lock(&self.looks).remove(&api);
            lock(&self.lists).clear();
        }
        if stale || new_key.is_some() {
            let key = new_key.flatten();
            secrets::store(&self.data_dir, api, key.as_ref().map(|key| (key, url.as_str())))?;
            kept.keys = secrets::Keys::load(&self.data_dir, Some(&kept.saved));
        }
        Ok(())
    }

    /// `POST providers/<id>/check`: look again now. The answer says `checking`;
    /// what was found is in the next one.
    fn check(&self, id: ProviderId) {
        lock(&self.lists).clear();
        if id == ProviderId::Codex {
            // It may have been installed since, where only the user's shell knows.
            terminal::forget();
        }
        if id.is_cli() {
            self.look_at_cli(id, true);
        } else if let Ok(api) = self.api(id) {
            self.look_at_api(id, api);
        }
    }

    /// `GET providers/<id>/models`: the one call that waits, for the CLI or the
    /// API. Callers at the same time wait for the same answer.
    fn models(&self, id: ProviderId) -> Result<Vec<Model>> {
        let asked = Instant::now();
        let slot = lock(&self.lists).entry(id).or_default().clone();
        let mut slot = lock(&slot);
        let holds = |list: &&List| list.at >= asked || (list.models.is_ok() && list.at.elapsed() < LIST_HOLDS);
        if let Some(list) = slot.as_ref().filter(holds) {
            return list.models.clone().map_err(|e| anyhow!(e));
        }
        let models = match id {
            ProviderId::Codex => self.cli(id).and_then(|cli| catalog::codex(&cli)),
            ProviderId::Claude => Ok(catalog::claude(self.api(ProviderId::Anthropic).ok().as_ref())),
            ProviderId::Openai => self.api(id).and_then(|api| catalog::openai(&api)),
            ProviderId::Anthropic => self.api(id).and_then(|api| catalog::anthropic(&api)),
        };
        *slot = Some(List {
            at: Instant::now(),
            models: models.as_ref().map(Vec::clone).map_err(|e| format!("{e:#}")),
        });
        models
    }
}

fn known(id: &str) -> Result<ProviderId> {
    ProviderId::ALL
        .into_iter()
        .find(|p| p.id() == id)
        .ok_or_else(|| anyhow!("there is no such provider"))
}
