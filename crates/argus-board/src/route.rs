//! Which model works on an issue: what the providers' routing is asked.

use crate::model::{Issue, Mode};
use crate::rows::Rows;
use crate::Host;
use argus_providers::{Ask, Route};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::HashMap;

/// The names of contexts and projects, for the reason a route gives. Looked up
/// only when a rule mentions one, and once per answer: the board is asked often.
pub(crate) struct Names<'a> {
    host: &'a dyn Host,
    known: RefCell<HashMap<String, Option<String>>>,
}

impl<'a> Names<'a> {
    pub(crate) fn of(host: &'a dyn Host) -> Names<'a> {
        Names {
            host,
            known: RefCell::default(),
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
    names.host.providers().route(&Ask {
        work: mode.work(),
        project: &issue.project_id,
        repository: &issue.repository,
        contexts: &issue.contexts,
        status: Some(issue.status.name()),
        own: issue.pick.as_ref(),
        name: &|id| names.name(id),
    })
}

/// The `routes` of an issue.
pub(crate) fn all(names: &Names, issue: &Issue) -> Value {
    let route = |mode| route(names, issue, mode);
    json!({ "discuss": route(Mode::Discuss), "plan": route(Mode::Plan), "work": route(Mode::Work) })
}
