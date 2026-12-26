//! What a constant of a module holds: `client` of `client.load()`, when `export const
//! client = new ApiClient()` stands in the file that it is imported from, and `api` with
//! `const api = { load() {} }`.
//!
//! What a function of the module hands back is known in the same way: `useCart()` with
//! `return { add }`.
//!
//! The indexer notes that with the module ([`argus_core::fact::FIELD`]). A name is
//! followed through the files that hand it on, as that of a function is.
//!
//! A store of zustand is such a function, too, and gives the part of what it has that it is
//! asked for: `useCart((s) => s.addItem)`.

use super::fixtures::CALLED;
use super::{Member, Said, Type, Typed, Value, FOLLOWED};
use crate::edges::Prov;
use crate::imports::{Slot, DEFAULT};
use crate::lookup::At;
use crate::receiver::{Step, Written};
use crate::symbols::Want;
use argus_core::{method, store, SymbolRec};
use std::borrow::Cow;

/// An object literal that a constant of a module holds, or that a function hands back.
#[derive(Debug, Clone, Copy)]
pub(super) struct Object<'a> {
    module: &'a SymbolRec,
    /// Where it stands there: `api`, or `api.orders` for the one in that, and `useCart()`.
    place: &'a str,
    /// The type that is written for it, or "".
    ty: &'a str,
    /// Every step to it is written.
    sure: bool,
}

impl<'a> Value<'a> {
    /// The same, when the way to it is only `sure` to lead there or not.
    pub(super) fn on_way(self, sure: bool) -> Value<'a> {
        match self {
            Value::Of(ty) => Value::Of(Type {
                sure: ty.sure && sure,
                ..ty
            }),
            Value::Module(file, is_sure) => Value::Module(file, is_sure && sure),
            Value::Object(object) => Value::Object(Object {
                sure: object.sure && sure,
                ..object
            }),
            other => other,
        }
    }
}

impl<'a> Typed<'_, 'a> {
    /// What a fact says that is about the names of its own file: `{api}Api` is the object
    /// literal that the constant `api` holds, with the type that is written for it, and
    /// `=orders` what the name `orders` stands for there.
    pub(super) fn of_own_name(&self, file: &str, said: Said<'a>, left: u8) -> Option<Value<'a>> {
        if let Some(name) = said.ty.strip_prefix('=') {
            return Some(self.named_here(file, name, left).unwrap_or(Value::Unwritten));
        }
        let (place, ty) = said.ty.strip_prefix('{')?.split_once('}')?;
        let module = self.resolver.ix.module_of(file)?;
        Some(Value::Object(Object {
            module,
            place,
            ty,
            sure: true,
        }))
    }

    /// The class or the module that a name of a file stands for, or what another file
    /// holds under it.
    fn named_here(&self, file: &str, name: &str, left: u8) -> Option<Value<'a>> {
        let (ix, imports) = (self.resolver.ix, self.resolver.imports);
        match imports.exported(ix, file, name, name, Want::Type) {
            Some((class, prov)) => Some(Value::Of(Type::plain(class, prov == Prov::IMPORTED))),
            None => self.of_import(file, name, left),
        }
    }

    /// What the name is that an import of a file binds, when it is no class and no
    /// function: a module, something of a library, or what another file holds.
    pub(super) fn of_import(&self, file: &str, name: &str, left: u8) -> Option<Value<'a>> {
        let (ix, imports) = (self.resolver.ix, self.resolver.imports);
        match imports.module_path(ix, file, name) {
            Some(Slot::One((file, prov))) => return Some(Value::Module(file, prov == Prov::IMPORTED)),
            Some(Slot::Ambiguous) => return Some(Value::Unwritten),
            None => {}
        }
        if imports.is_of_library(file, name) {
            return Some(Value::Outside(name.to_string()));
        }
        let Slot::One((from, original)) = imports.name(file, name)? else {
            return None;
        };
        self.of_module(from, original, imports.prov(file, name) == Prov::IMPORTED, left)
    }

    /// What the module in `file` holds under `name`, itself or from a file that it hands
    /// on. `sure` says whether the way to that module is.
    pub(super) fn of_module(&self, file: &str, name: &str, sure: bool, left: u8) -> Option<Value<'a>> {
        let ix = self.resolver.ix;
        let left = left.checked_sub(1)?;
        let has_it = |file: &str, name: &str| {
            !ix.at_top(file, name, Want::Nameable).is_empty() || self.constant(file, name).is_some()
        };
        let (file, name, prov) = self.resolver.imports.origin_of(file, name, &has_it)?;
        let (module, said) = self.constant(file, name)?;
        let value = said.map_or(Value::Unwritten, |said| self.of_field(module, said, left));
        Some(value.on_way(sure && prov == Prov::IMPORTED))
    }

    /// The function `name` in an object that a file exports: `create` with
    /// `export const actions = { create }`.
    pub fn exported_in(&self, file: &str, object: &str, name: &str) -> Option<(&'a SymbolRec, Prov)> {
        let Value::Object(object) = self.of_module(file, object, true, FOLLOWED)? else {
            return None;
        };
        let (found, sure) = self.function_in(object, name, FOLLOWED)?;
        Some((found, if sure { Prov::IMPORTED } else { Prov::INFERRED_HIGH }))
    }

    /// What `require` gives of a module as it is: `module.exports = new Orders()`, or the
    /// class itself of `module.exports = Orders`.
    pub(super) fn whole(&self, file: &str, sure: bool, left: u8) -> Option<Value<'a>> {
        let class = self.resolver.imports.whole(self.resolver.ix, file, Want::Class);
        if let Some((class, way)) = class {
            return Some(Value::Of(Type::plain(class, sure && way == Prov::IMPORTED)));
        }
        let value = self.of_module(file, DEFAULT, sure, left)?;
        (!matches!(value, Value::Module(..))).then_some(value)
    }

    /// What a module says that it holds under a name. `None` inside when it says two things.
    fn constant(&self, file: &str, name: &str) -> Option<(&'a SymbolRec, Option<Said<'a>>)> {
        let module = self.resolver.ix.module_of(file)?;
        let of = |name: &str| self.stated.fields.get(&(module.id.as_str(), name)).copied();
        // `module.exports = { client }`
        let said = of(name).or_else(|| of(&format!("{DEFAULT}.{name}")))?;
        Some((module, said))
    }

    /// What an object literal says that it holds under a name.
    fn held_in(&self, object: Object<'a>, name: &str) -> Option<Option<Said<'a>>> {
        let key = format!("{}.{name}", object.place);
        self.stated
            .fields
            .get(&(object.module.id.as_str(), key.as_str()))
            .copied()
    }

    /// The function `name` of an object literal, and whether it surely is this one: it is
    /// written there, it is one of the file or an import that is put in it, or it is one of
    /// what another function hands back.
    pub(super) fn function_in(&self, object: Object<'a>, name: &str, left: u8) -> Option<(&'a SymbolRec, bool)> {
        let ix = self.resolver.ix;
        let file = object.module.file_path.as_str();
        if let Some(said) = self.held_in(object, name) {
            let said = said?.ty;
            let (found, sure) = match said.strip_prefix('=') {
                Some(other) => self.function_at(file, other)?,
                None => self.function_behind(object.module, said, left)?,
            };
            return Some((found, object.sure && sure));
        }
        // A function that is written in what another one hands back is no symbol.
        if object.place.contains('(') {
            return None;
        }
        // The functions in `export default { in: { load() {} } }` have no `default` in their names.
        let whole = format!("{DEFAULT}.");
        let place = object.place.strip_prefix(&whole).unwrap_or(object.place);
        let member = format!("{}.{place}.{name}", object.module.qualified_name);
        Some((ix.member(file, &member, Want::Member)?, object.sure))
    }

    /// The function that a file says to stand in what another one hands back:
    /// `useCart().clear` with `const { clear } = useCart(); return { clear }`.
    fn function_behind(&self, module: &'a SymbolRec, said: &str, left: u8) -> Option<(&'a SymbolRec, bool)> {
        let left = left.checked_sub(1)?;
        // Without a call it is the name of a type: `common.Config`.
        let (holder, name) = holder_of(said).filter(|_| said.contains('('))?;
        let at = At {
            user: &module.id,
            file: &module.file_path,
            line: 0,
        };
        match self.value(module, at, &Written::of(&holder)?, left) {
            Value::Object(object) => self.function_in(object, name, left),
            _ => None,
        }
    }

    /// The function that stands at a place of a file, and whether it surely is this one:
    /// `load` is what the file says that is, `useCart.add` a function in another.
    fn function_at(&self, file: &str, place: &str) -> Option<(&'a SymbolRec, bool)> {
        let ix = self.resolver.ix;
        if place.contains('.') {
            let whole = format!("{}.{place}", ix.module_of(file)?.qualified_name);
            return Some((ix.member(file, &whole, Want::Callable)?, true));
        }
        let (found, prov) = self.resolver.imports.exported(ix, file, place, place, Want::Callable)?;
        Some((found, prov == Prov::IMPORTED))
    }

    /// The function that a variable holds which is called, as the file says it: `add` of
    /// `const { add } = useCart()`.
    pub fn of_variable(&self, caller: &'a SymbolRec, at: At, name: &str) -> Member<'a> {
        let called = format!("{name}()");
        let Some(Some(said)) = self.stated.uses.get(&(at.user, called.as_str(), at.line)) else {
            return Member::Unwritten;
        };
        match self.at_place(caller, at, said.ty) {
            // `handler(order)` with `handler: Handler`, which is no class.
            Member::Outside | Member::Several if said.ty.ends_with(CALLED) => Member::Unwritten,
            found => found,
        }
    }

    /// The function that stands at a place, as the file of `caller` says it: `useCart().add`,
    /// `=useCart.add` for one of the file itself.
    pub fn at_place(&self, caller: &'a SymbolRec, at: At, place: &str) -> Member<'a> {
        if let Some(place) = place.strip_prefix('=') {
            return match self.function_at(at.file, place) {
                Some((found, sure)) => self.is(at, None, found, sure),
                None => Member::Unwritten,
            };
        }
        if let Some(function) = self.handed_out(caller, place) {
            return self.is(at, None, function, true);
        }
        let Some((holder, name)) = holder_of(place) else {
            return Member::Unwritten;
        };
        // The fact names functions and classes, and no variable that is called like one.
        let at = At { line: 0, ..at };
        match Written::of(&holder) {
            Some(holder) => self.member_on(caller, at, &holder, name),
            None => Member::Unwritten,
        }
    }

    /// What a variable gives that is called in front of a member, as the file says which
    /// function it holds: `get` in `create((set, get) => ({ reset: () => get().clear() }))`.
    pub(super) fn given_by_variable(&self, user: &'a SymbolRec, at: At, name: &str, left: u8) -> Value<'a> {
        let name = format!("{name}()");
        let Some(Some(said)) = self.stated.uses.get(&(at.user, name.as_str(), at.line)) else {
            return Value::Unwritten;
        };
        let called = format!("{}()", said.ty);
        // The fact names functions and classes, and no variable that is called like one.
        let at = At { line: 0, ..at };
        Written::of(&called).map_or(Value::Unwritten, |called| self.value(user, at, &called, left - 1))
    }

    /// `useCart.getState()`: all that a store of zustand has.
    pub(super) fn state(&self, at: At, written: &Written, left: u8) -> Option<Value<'a>> {
        let [name, state, ..] = written.steps.as_slice() else {
            return None;
        };
        if !state.is_call || state.name != "getState" {
            return None;
        }
        let (constant, prov) = self.resolver.bare(at, name.name, Want::Value)?;
        let is_sure = prov.method == method::STATIC;
        self.is_of_zustand(constant)
            .then(|| self.returned(constant, None, is_sure, left))
    }

    fn is_of_zustand(&self, constant: &SymbolRec) -> bool {
        self.resolver.ix.store(constant) == Some(store::ZUSTAND)
    }

    /// What a call of a function gives. A store of zustand gives the part that it is asked
    /// for, and a fact says `useCart(.items)` for `useCart((s) => s.items)`. Any other
    /// function gives what it gives.
    pub(super) fn asked(&self, at: At, function: &'a SymbolRec, step: &Step, sure: bool, left: u8) -> Value<'a> {
        let whole = self.returned(function, None, sure, left);
        if !self.is_of_zustand(function) {
            return whole;
        }
        // Only a fact, which has no line, tells what is asked for, and only of a hook.
        if at.line != 0 || !store::is_hook(step.name) {
            return Value::Unwritten;
        }
        if step.given.is_empty() {
            return whole;
        }
        match step.given.strip_prefix('.').and_then(Written::of) {
            Some(part) => self.behind(at, whole, &part.steps, left),
            None => Value::Unwritten,
        }
    }

    /// The type that is written for an object literal, which can have more than what is
    /// seen in it: `const api: Api = { ...base, load() {} }`.
    pub(super) fn written_for(&self, object: Object<'a>) -> Option<Value<'a>> {
        (!object.ty.is_empty()).then(|| {
            self.of_type(object.module, &object.module.file_path, object.ty)
                .on_way(object.sure)
        })
    }

    /// The value behind a name of an object literal.
    pub(super) fn step_in(&self, at: At, object: Object<'a>, step: &Step, left: u8) -> Value<'a> {
        if step.is_call {
            if let Some((found, sure)) = self.function_in(object, step.name, left) {
                return self.asked(at, found, step, sure, left);
            }
        } else if let Some(said) = self.held_in(object, step.name) {
            let value = said.map_or(Value::Unwritten, |said| self.of_field(object.module, said, left));
            return value.on_way(object.sure);
        }
        match self.written_for(object) {
            Some(written) => self.step(at, written, step, left),
            None => Value::Unwritten,
        }
    }
}

/// What a function stands in, and its name there: `useCart()` and `add` for `useCart().add`.
/// The part of a store that a hook is asked for is one of the state, which only a store has:
/// `useCart(.add)` stands for `useCart.getState().add`.
fn holder_of(place: &str) -> Option<(Cow<'_, str>, &str)> {
    let Some((hook, part)) = place.strip_suffix(')').and_then(|asked| asked.split_once("(.")) else {
        let (holder, name) = place.rsplit_once('.')?;
        return Some((Cow::from(holder), name));
    };
    let (around, name) = part.rsplit_once('.').unwrap_or(("", part));
    let joint = if around.is_empty() { "" } else { "." };
    Some((Cow::from(format!("{hook}.getState(){joint}{around}")), name))
}
