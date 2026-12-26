//! What a test gets from a fixture of pytest ([`crate::python_fixtures`]). A fact says
//! `@order()` for it, and `@make_order().__call__` for the function that the fixture hands out.

use super::{At, Typed, Value, Written};
use crate::python_fixtures::is_of_library;
use crate::symbols::Lang;
use argus_core::{method, SymbolRec};

/// The method of an object of Python that a call of it runs.
pub(super) const CALLED: &str = ".__call__";

impl<'a> Typed<'_, 'a> {
    /// What stands at the start of `written` when that is a fixture which the code of `user`
    /// asks for, and how many steps that are.
    pub(super) fn asked_for(
        &self,
        user: &'a SymbolRec,
        at: At,
        written: &Written,
        left: u8,
    ) -> Option<(Value<'a>, usize)> {
        let name = written.steps.first()?.name.strip_prefix('@')?;
        let resolver = self.resolver;
        if resolver.ix.lang(at.file) != Lang::Python {
            return None;
        }
        let Some((fixture, prov)) = resolver.fixtures.of(resolver, user, name) else {
            return Some(match is_of_library(name) {
                true => (Value::Outside(name.to_string()), 1),
                false => (Value::Unwritten, 1),
            });
        };
        let sure = prov.method == method::STATIC;
        let is_called = |step: &&super::Step| step.is_call && CALLED.ends_with(step.name);
        let function = written.steps.get(1).filter(is_called).and_then(|_| {
            let fixtures = resolver.fixtures;
            fixtures.handed_out(resolver.ix, fixture)
        });
        Some(match function {
            Some(function) => (self.returned(function, None, sure, left), 2),
            None => (self.returned(fixture, None, sure, left), 1),
        })
    }

    /// The function at `@make_order().__call__`.
    pub(super) fn handed_out(&self, user: &'a SymbolRec, place: &str) -> Option<&'a SymbolRec> {
        let name = place.strip_prefix('@')?.strip_suffix(CALLED)?.strip_suffix("()")?;
        let (fixture, _) = self.resolver.fixtures.of(self.resolver, user, name)?;
        self.resolver.fixtures.handed_out(self.resolver.ix, fixture)
    }
}
