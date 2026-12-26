//! Functions of Python that a worker runs: `@shared_task`, `@app.task`.
//!
//! `send_mail.delay(7)` puts a message into a queue, and a worker takes it out and calls
//! `send_mail(7)`. For who reads the code that is a call of `send_mail`, and the source
//! says so when the name in front leads to such a function.

use crate::edges::Prov;
use crate::imports::Imports;
use crate::lookup::{At, Resolver};
use crate::symbols::{one, Index, Lang, Want};
use argus_core::{fact, FactSite, SymbolRec};
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// What gives a task to a worker, or gets it ready for that (`chain(load.s(), store.si())`):
/// the words of Celery, Dramatiq, Taskiq, Procrastinate and Django.
const GIVES_AWAY: [&str; 17] = [
    "aenqueue",
    "apply",
    "apply_async",
    "chunks",
    "defer",
    "defer_async",
    "delay",
    "enqueue",
    "kiq",
    "map",
    "s",
    "send",
    "send_with_options",
    "si",
    "signature",
    "starmap",
    "subtask",
];

#[derive(Default)]
pub(crate) struct Tasks<'a> {
    functions: HashSet<&'a str>,
    /// Those that are sent by their path: `shop.tasks.send_mail`.
    by_path: BTreeSet<&'a str>,
    /// Those that have a name of their own: `@shared_task(name="orders.close")`.
    by_name: BTreeMap<&'a str, BTreeSet<&'a str>>,
}

impl<'a> Tasks<'a> {
    pub fn new(facts: &'a [FactSite]) -> Tasks<'a> {
        let mut tasks = Tasks::default();
        for f in facts.iter().filter(|f| f.kind == fact::TASK) {
            tasks.functions.insert(&f.symbol_id);
            if f.detail != fact::HAS_NAME {
                tasks.by_path.insert(&f.symbol_id);
            } else if f.literal {
                tasks.by_name.entry(&f.key).or_default().insert(&f.symbol_id);
            }
        }
        tasks
    }

    /// The task that `receiver.name()` gives to a worker: `send_mail` of
    /// `tasks.send_mail.delay()`.
    pub fn given_away(
        &self,
        resolver: &Resolver<'_, 'a>,
        at: At,
        receiver: &str,
        name: &str,
    ) -> Option<(&'a SymbolRec, Prov)> {
        if self.functions.is_empty() || !GIVES_AWAY.contains(&name) || resolver.ix.lang(at.file) != Lang::Python {
            return None;
        }
        let found = match receiver.rsplit_once('.') {
            Some((module, task)) => resolver.on_receiver(at, module, task, Want::Function, Want::CallTarget),
            None => resolver.bare(at, receiver, Want::Function),
        };
        found.filter(|(task, _)| self.functions.contains(task.id.as_str()))
    }

    /// The task that `app.send_task("shop.tasks.send_mail")` names: the one that has this
    /// name, or the one at the end of this path. The worker is often another project, whose
    /// files cannot be imported here: then the only task with this path is a guess.
    pub fn sent(&self, ix: &Index<'a>, imports: &Imports<'a>, f: &FactSite) -> Option<(&'a SymbolRec, Prov)> {
        if self.functions.is_empty() || !f.literal || ix.lang(&f.file_path) != Lang::Python {
            return None;
        }
        if let Some(ids) = self.by_name.get(f.key.as_str()) {
            return one(ids.iter().filter_map(|id| ix.sym(id)).collect()).map(|task| (task, Prov::LITERAL));
        }
        let (module, name) = f.key.rsplit_once('.')?;
        let near = imports.python_module(ix, &f.file_path, module).and_then(|module| {
            let task = one(ix.at_top(&module.file.path, name, Want::Function))?;
            self.by_path.contains(task.id.as_str()).then_some((task, module.prov))
        });
        near.or_else(|| {
            let has_path = |task: &&SymbolRec| {
                let front = task.qualified_name.strip_suffix(f.key.as_str());
                front.is_some_and(|front| front.is_empty() || front.ends_with('.'))
            };
            let tasks = self.by_path.iter().filter_map(|id| ix.sym(id));
            one(tasks.filter(has_path).collect()).map(|task| (task, Prov::INFERRED_BARE))
        })
    }
}
