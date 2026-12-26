//! Call resolution: every call site becomes a `CALLS` edge with its provenance,
//! an unresolved edge to a placeholder, or a counted external call.

use crate::dropped::{in_family, Dropped};
use crate::edges::{edge, Evidence, Output, Prov};
use crate::facts::is_inside;
use crate::lookup::{At, Found, Resolver};
use crate::schema::makes_tables;
use crate::symbols::{Lang, Want};
use crate::typed::{Member, Typed};
use argus_core::{bound, kind, lang, CallSite, EdgeType, SymbolRec};
use std::collections::HashSet;

/// What a call means, and behind the method of an interface the one that runs.
pub(crate) type Called<'a> = (Found<'a>, Option<(&'a SymbolRec, Prov)>);

/// What the other rules ask of the calls, which are gone by then.
#[derive(Default)]
pub(crate) struct Remembered {
    /// Every name that is called.
    pub names: HashSet<String>,
    /// Files that make the tables of their classes themselves.
    pub making_tables: HashSet<String>,
}

impl Remembered {
    pub fn add(&mut self, call: CallSite) {
        if makes_tables(&call) {
            self.making_tables.insert(call.file_path);
        }
        self.names.insert(call.name);
    }

    pub fn merge(&mut self, other: Remembered) {
        self.names.extend(other.names);
        self.making_tables.extend(other.making_tables);
    }
}

pub(crate) fn resolve(typed: &Typed, call: &CallSite, out: &mut Output) {
    let Some(caller) = typed.resolver.ix.sym(&call.caller_id) else {
        return;
    };
    // A call is written in its caller's file; a site without a path says nothing else.
    let file = if call.file_path.is_empty() {
        caller.file_path.as_str()
    } else {
        call.file_path.as_str()
    };
    let evidence = Evidence::line(file, call.line);
    if let Some((constant, prov)) = constant_in_front(typed.resolver, caller, call, file) {
        out.add_reference(
            edge(&caller.id, &constant.id, EdgeType::References, prov, evidence),
            false,
        );
    }
    let (found, runs) = find(typed, caller, call, file);
    if let Some((callee, prov)) = runs {
        out.add_edge(edge(&caller.id, &callee.id, EdgeType::Calls, prov, evidence));
    }
    if let Some((named, prov)) = named_in_front(typed.resolver, caller, call, file, &found) {
        let named = edge(&caller.id, &named.id, EdgeType::References, prov, evidence);
        // What is done with the table of a model has facts of its own.
        out.add_reference(named, true);
    }
    match found {
        Found::Symbol(callee, prov) => {
            out.add_edge(edge(&caller.id, &callee.id, EdgeType::Calls, prov, evidence));
        }
        Found::Ambiguous => out.add_unresolved_symbol(&caller.id, &call.name, EdgeType::Calls, evidence),
        Found::External => out.stats.calls_external += 1,
        Found::Dropped => out.stats.drop_call(&call.name),
    }
}

/// `orderSchema.parse(body)` uses `orderSchema`, whatever `parse` is. So does
/// `useCart.setState({})` with a store, which is a function that is not called there.
fn constant_in_front<'a>(
    resolver: &Resolver<'_, 'a>,
    caller: &SymbolRec,
    call: &CallSite,
    file: &str,
) -> Option<(&'a SymbolRec, Prov)> {
    let first = call.receiver.split(['.', '(', ':']).next().unwrap_or("");
    if first.is_empty() || first == "self" {
        return None;
    }
    let at = At {
        user: &caller.id,
        file,
        line: call.line,
    };
    let (found, prov) = resolver.bare(at, first, Want::Value)?;
    let is_called = call.receiver[first.len()..].starts_with('(');
    let is_store = !is_called && resolver.ix.store(found).is_some() && !is_inside(caller, found);
    ((found.kind == kind::CONSTANT || is_store) && found.id != caller.id).then_some((found, prov))
}

fn find<'a>(typed: &Typed<'_, 'a>, caller: &'a SymbolRec, call: &CallSite, file: &str) -> Called<'a> {
    said(typed, caller, call, file).unwrap_or_else(|| {
        // Nothing in the source says which symbol is meant: match by name alone.
        let (user, line) = (caller.id.as_str(), call.line);
        let is_other = typed.resolver.ix.lang(file) == Lang::Other;
        let implicit = call.receiver.is_empty() && is_other && has_implicit_this(typed.resolver, file);
        let found = by_name(typed.resolver, caller, call, At { user, file, line }, implicit);
        (found, None)
    })
}

/// What the source says that a call means. `None` when it leaves that open.
pub(crate) fn said<'a>(
    typed: &Typed<'_, 'a>,
    caller: &'a SymbolRec,
    call: &CallSite,
    file: &str,
) -> Option<Called<'a>> {
    let resolver = typed.resolver;
    let (name, receiver) = (call.name.as_str(), call.receiver.as_str());
    let bare = receiver.is_empty();
    let at = At {
        user: &caller.id,
        file,
        line: call.line,
    };
    let other = resolver.ix.lang(file) == Lang::Other;
    if let Some((task, prov)) = resolver.tasks.given_away(resolver, at, receiver, name) {
        return Some((Found::Symbol(task, prov), None));
    }
    // A type that is written for the value comes before everything its name could
    // mean otherwise. The module of `store::open()` is not the variable `store`.
    if !bare && receiver != "self" && !resolver.is_module(file, receiver) {
        if let Some(known) = known(resolver, at, call, typed.of_value(caller, at, call)) {
            return Some(known);
        }
    }
    // In a function inside of a method, `this` can be anything.
    let is_other_this = receiver == "self" && resolver.meanings.of(at, "this") == bound::VALUE;
    let near = if is_other_this {
        None
    } else if receiver == "self" {
        resolver
            .own_member(caller, name, Want::CallTarget)
            .map(|callee| (callee, Prov::SAME_FILE))
            // Not on the class itself: a method a base class defines.
            .or_else(|| {
                resolver
                    .inherited_member(caller, name, Want::CallTarget)
                    .map(|callee| (callee, Prov::IMPORTED))
            })
    } else if other && is_local_value(resolver, at, call) {
        // A closure or a parameter. What it holds is not written here, and it is
        // not the function of that name, which it hides.
        return Some((Found::External, None));
    } else if bare && other {
        // In `fun Order.taxed()` of Kotlin what an order has comes before what the file has.
        bare_call(resolver, caller, at, name).filter(|_| !typed.is_of_receiver(caller, at, name))
    } else if bare {
        resolver.bare(at, name, Want::Callable)
    } else if resolver.ix.lang_name(file) == lang::RUST {
        // A type of that name in the file can be one of a module that the code does not see.
        None
    } else {
        resolver.on_receiver(at, receiver, name, Want::Callable, Want::CallTarget)
    };
    if let Some((callee, prov)) = near {
        return Some((Found::Symbol(callee, prov), None));
    }
    if is_other_this {
        return None;
    }
    let implicit = bare && other && has_implicit_this(resolver, file);
    if receiver == "self" || implicit {
        // A member of a base class in another file.
        if let Member::Is(callee, prov, runs) = typed.of_own_type(caller, at, name) {
            return Some((Found::Symbol(callee, prov), runs));
        }
    } else if !bare {
        if let Some(known) = known(resolver, at, call, typed.of_name(caller, at, call)) {
            return Some(known);
        }
    }
    if !bare {
        return None;
    }
    let member = match other {
        true => typed.of_bare_name(caller, at, name),
        false => match typed.of_variable(caller, at, name) {
            // What a fixture gives is none that only has the name of the parameter.
            Member::Unwritten if resolver.is_asked(caller, at, name) => Member::Outside,
            found => found,
        },
    };
    known(resolver, at, call, member)
}

/// What the type of the receiver says. `None` when the source does not write it.
fn known<'a>(resolver: &Resolver<'_, 'a>, at: At, call: &CallSite, member: Member<'a>) -> Option<Called<'a>> {
    Some(match member {
        Member::Is(callee, prov, runs) => (Found::Symbol(callee, prov), runs),
        // Two types of one name: a name that many have would only fill the graph
        // with placeholders.
        Member::Several if in_family(resolver.ix.family(at.file), &call.name).is_some() => (Found::Dropped, None),
        Member::Several => (Found::Ambiguous, None),
        Member::Outside => (Found::External, None),
        Member::Unwritten => return None,
    })
}

/// `OrderOut.model_validate(row)`, `Order.objects.filter(id=1)` and
/// `get_settings.cache_clear()` in Python: the source names a class or a function of the
/// repository, also where a library defines what is called. A member of the class that is
/// called says it already.
fn named_in_front<'a>(
    resolver: &Resolver<'_, 'a>,
    caller: &SymbolRec,
    call: &CallSite,
    file: &str,
    found: &Found,
) -> Option<(&'a SymbolRec, Prov)> {
    if call.receiver.is_empty() || call.receiver == "self" || resolver.ix.lang(file) != Lang::Python {
        return None;
    }
    let at = At {
        user: &caller.id,
        file,
        line: call.line,
    };
    let mut parts = call.receiver.split('.');
    let first = parts.next()?;
    let named = resolver
        .bare(at, first, Want::Class)
        .or_else(|| resolver.bare(at, first, Want::Function))
        // `models.Order.objects.filter(id=1)`, `limits.WRITERS.get(kind)`
        .or_else(|| resolver.on_receiver(at, first, parts.next()?, Want::Value, Want::Class));
    let is_called = |named: &SymbolRec| match found {
        Found::Symbol(callee, _) => callee.id == named.id || is_inside(callee, named),
        _ => false,
    };
    named.filter(|(named, _)| !is_inside(caller, named) && !is_called(named))
}

fn by_name<'a>(
    resolver: &Resolver<'_, 'a>,
    caller: &SymbolRec,
    call: &CallSite,
    at: At,
    implicit_this: bool,
) -> Found<'a> {
    let name = call.name.as_str();
    if !call.receiver.is_empty() {
        return on_unknown(resolver, caller, call, at, Prov::INFERRED_RECEIVER);
    }
    if resolver.meanings.is_no_symbol(at, name) {
        return Found::External;
    }
    let found = resolver.anywhere(caller, at, ("", name), Want::Callable, Prov::INFERRED_BARE);
    // Inside a type of a language with an implicit `this`, a bare name can be a
    // method inherited from a class of another file, or the other half of a
    // partial class: matched by name like `this.name()` would be.
    if matches!(found, Found::External) && implicit_this && resolver.in_type(caller) {
        return on_unknown(resolver, caller, call, at, Prov::INFERRED_BARE);
    }
    if !matches!(found, Found::External) && is_short_local(resolver, at.file, name) {
        return Found::Dropped;
    }
    found
}

/// A call of a closure, a parameter or another local value, in a language read
/// through a tags query. In a Kotlin lambda a bare call has the receiver
/// `this@apply`.
fn is_local_value(resolver: &Resolver, at: At, call: &CallSite) -> bool {
    let bare = call.receiver.is_empty() || call.receiver.starts_with("this@");
    bare && resolver.meanings.of(at, &call.name) == bound::VALUE
}

/// A bare name under four letters that a TypeScript or JavaScript file neither
/// defines nor imports: the `t` of `const t = useTranslations()`, the `fn` of
/// `(fn) => fn()`. Not every local variable is called after the function it
/// holds, and one with a name that short hardly ever is. In Python such calls
/// are too few to say so.
fn is_short_local(resolver: &Resolver, file: &str, name: &str) -> bool {
    resolver.ix.lang(file) == Lang::Script
        && in_family(resolver.ix.family(file), name) == Some(Dropped::Short)
        && !resolver.imports.binds(file, name)
        && !resolver.ix.defines(file, name)
}

/// A member called on an object whose type is not known. A name that objects of
/// every kind have says nothing about which symbol is meant ([`in_family`]),
/// unless the receiver is written as the type or the module that defines it
/// (`Money::from_str(text)`).
fn on_unknown<'a>(resolver: &Resolver<'_, 'a>, caller: &SymbolRec, call: &CallSite, at: At, single: Prov) -> Found<'a> {
    let found = resolver.anywhere(caller, at, (&call.receiver, &call.name), Want::Member, single);
    match (in_family(resolver.ix.family(at.file), &call.name), &found) {
        (None, _) | (_, Found::External) => found,
        (Some(Dropped::Standard), Found::Symbol(only, _)) if names_owner(resolver, &call.receiver, only) => found,
        _ => Found::Dropped,
    }
}

/// Whether a receiver is the name of what defines `member`, as a path or alone:
/// the type of a method (`Money`, `crate::money::Money`), and in Rust the module
/// of a function (`user_dirs::current_dir()`), which no import of it would say.
pub(crate) fn names_owner(resolver: &Resolver<'_, '_>, receiver: &str, member: &SymbolRec) -> bool {
    let receiver = receiver.trim_end_matches("::");
    let written = receiver.rsplit(['.', ':']).next().unwrap_or(receiver);
    let owner = member.qualified_name.rsplit('.').nth(1);
    let owned = match member.kind.as_str() {
        kind::METHOD => true,
        kind::FUNCTION => resolver.ix.family(&member.file_path) == "rust",
        _ => false,
    };
    owned && owner == Some(written)
}

/// Languages in which `f()` inside a method can call a method of its class
/// with no receiver written. In Python, TypeScript, JavaScript, Rust, Go, Lua
/// and the others a bare name never reaches a method. R counts for its
/// reference classes, whose methods call each other by name.
const IMPLICIT_THIS: [&str; 12] = [
    lang::JAVA,
    lang::KOTLIN,
    lang::SCALA,
    lang::GROOVY,
    lang::CSHARP,
    lang::CPP,
    lang::CUDA,
    lang::SWIFT,
    lang::DART,
    lang::RUBY,
    lang::SOLIDITY,
    lang::R,
];

pub(crate) fn has_implicit_this(resolver: &Resolver, file: &str) -> bool {
    IMPLICIT_THIS.contains(&resolver.ix.lang_name(file))
}

/// A bare `name()` in a language read through a tags query. With an implicit
/// `this`, a member of the enclosing type (or of a base the source resolves)
/// is what the source names; then the one function or class of the file in
/// scope at the call. For Rust see [`Resolver::in_rust_file`].
pub(crate) fn bare_call<'a>(
    resolver: &Resolver<'_, 'a>,
    caller: &SymbolRec,
    at: At,
    name: &str,
) -> Option<(&'a SymbolRec, Prov)> {
    // Rust's `use other::load;` inside a function, or `let load = other::load;`: it is
    // not the one the file has around it.
    if resolver.meanings.of(at, name) == bound::IMPORT {
        return None;
    }
    if resolver.ix.lang_name(at.file) == lang::RUST {
        let found = resolver.in_rust_file(caller, at.file, name)?;
        return Some((found, Prov::SAME_FILE));
    }
    // In a language where a method calls its siblings without `this`, a
    // member of the enclosing class comes before anything else in the file.
    let implicit = has_implicit_this(resolver, at.file);
    if implicit {
        if let Some(callee) = resolver.implicit_member(caller, name, Want::CallTarget) {
            return Some((callee, Prov::SAME_FILE));
        }
        if let Some(callee) = resolver.inherited_member(caller, name, Want::CallTarget) {
            return Some((callee, Prov::IMPORTED));
        }
        if let Some(callee) = resolver.outer_member(caller, name, Want::CallTarget) {
            return Some((callee, Prov::INFERRED_BARE));
        }
    }
    let Some(callee) = resolver.visible(caller, at.file, name, Want::Callable) else {
        return resolver.in_go_dot_import(at, name, Want::Callable);
    };
    // A base the source does not resolve may define `name`, and its member
    // comes before a function of the file (C++ looks in the class first).
    // In Kotlin a function that is imported by its name comes before it too.
    let is_imported = || resolver.stands_alone(callee) && resolver.types.imports_by_name(at.file, name);
    if implicit && callee.kind == kind::FUNCTION && (resolver.has_unknown_base(caller) || is_imported()) {
        return None;
    }
    Some((callee, Prov::SAME_FILE))
}
