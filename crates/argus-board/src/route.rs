//! Which model works on an issue: what the providers' routing is asked.

use crate::model::{Issue, Mode};
use crate::rows::Rows;
use crate::Host;
use argus_providers::{Ask, Route};
use serde_json::{json, Value};
use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;

/// The names of contexts and projects, for the reason a route gives. Looked up
/// only when a rule mentions one, and once per answer: the board is asked often.
pub(crate) struct Names<'a> {
    host: &'a dyn Host,
    known: RefCell<HashMap<String, Option<String>>>,
    /// The model that Codex's own settings name.
    codex: OnceCell<Option<String>>,
}

impl<'a> Names<'a> {
    pub(crate) fn of(host: &'a dyn Host) -> Names<'a> {
        Names {
            host,
            known: RefCell::default(),
            codex: OnceCell::new(),
        }
    }

    fn name(&self, id: &str) -> Option<String> {
        if let Some(name) = self.known.borrow().get(id) {
            return name.clone();
        }
        let name = match Rows(self.host.store()).context(id) {
            Ok(context) => Some(context.title),
            Err(_) => self.host.projects().into_iter().find(|p| p.id == id).map(|p| p.name),
        };
        self.known.borrow_mut().insert(id.to_string(), name.clone());
        name
    }
}

/// Who does `mode` on the issue as it is now, and why.
pub(crate) fn route(names: &Names, issue: &Issue, mode: Mode) -> Route {
    let ask = Ask {
        work: mode.work(),
        project: &issue.project_id,
        repository: &issue.repository,
        contexts: &issue.contexts,
        status: Some(issue.status.name()),
        own: issue.pick.as_ref(),
        name: &|id| names.name(id),
    };
    let set = || argus_projects::own_model(&names.host.codex_home(), None).0;
    let providers = names.host.providers();
    providers.route_past_codex(&ask, || names.codex.get_or_init(set).clone())
}

/// The `routes` of an issue.
pub(crate) fn all(names: &Names, issue: &Issue) -> Value {
    let route = |mode| route(names, issue, mode);
    json!({ "discuss": route(Mode::Discuss), "plan": route(Mode::Plan), "work": route(Mode::Work) })
}
