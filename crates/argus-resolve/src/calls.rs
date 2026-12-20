//! Call resolution: every call site becomes a `CALLS` edge with its provenance,
//! an unresolved edge to a placeholder, or a counted external call.

use crate::dropped::{in_family, Dropped};
use crate::edges::{edge, Evidence, Output, Prov};
use crate::lookup::{At, Found, Resolver};
use crate::symbols::{Lang, Want};
use argus_core::{bound, kind, lang, CallSite, EdgeType, SymbolRec};

pub(crate) fn resolve(resolver: &Resolver, calls: &[CallSite], out: &mut Output) {
    for call in calls {
        let Some(caller) = resolver.ix.sym(&call.caller_id) else {
            continue;
        };
        // A call is written in its caller's file; a site without a path says nothing else.
        let file = if call.file_path.is_empty() {
            caller.file_path.as_str()
        } else {
            call.file_path.as_str()
        };
        let evidence = Evidence::line(file, call.line);
        match find(resolver, caller, call, file) {
            Found::Symbol(callee, prov) => {
                out.add_edge(edge(&caller.id, &callee.id, EdgeType::Calls, prov, evidence));
            }
            Found::Ambiguous => out.add_unresolved_symbol(&caller.id, &call.name, EdgeType::Calls, evidence),
            Found::External => out.stats.calls_external += 1,
            Found::Dropped => out.stats.drop_call(&call.name),
        }
    }
}

fn find<'a>(resolver: &Resolver<'_, 'a>, caller: &SymbolRec, call: &CallSite, file: &str) -> Found<'a> {
    let (name, receiver) = (call.name.as_str(), call.receiver.as_str());
    let bare = receiver.is_empty();
    let at = At {
        user: &caller.id,
        file,
        line: call.line,
    };
    let other = resolver.ix.lang(file) == Lang::Other;
    let near = if receiver == "self" {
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
        return Found::External;
    } else if bare && other {
        bare_call(resolver, caller, at, name)
    } else if bare {
        resolver.bare(at, name, Want::Callable)
    } else {
        resolver.on_receiver(at, receiver, name, Want::Callable, Want::CallTarget)
    };
    if let Some((callee, prov)) = near {
        return Found::Symbol(callee, prov);
    }
    // Nothing in the source says which symbol is meant: match by name alone.
    if !bare {
        return on_unknown(resolver, caller, call, at, Prov::INFERRED_RECEIVER);
    }
    let found = resolver.anywhere(caller, at, ("", name), Want::Callable, Prov::INFERRED_BARE);
    // Inside a type of a language with an implicit `this`, a bare name can be a
    // method inherited from a class of another file, or the other half of a
    // partial class: matched by name like `this.name()` would be.
    if matches!(found, Found::External) && other && has_implicit_this(resolver, file) && resolver.in_type(caller) {
        return on_unknown(resolver, caller, call, at, Prov::INFERRED_BARE);
    }
    if !matches!(found, Found::External) && is_short_local(resolver, file, name) {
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
        && resolver.ix.in_file(file, name, Want::Any).is_empty()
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
fn names_owner(resolver: &Resolver<'_, '_>, receiver: &str, member: &SymbolRec) -> bool {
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

fn has_implicit_this(resolver: &Resolver, file: &str) -> bool {
    IMPLICIT_THIS.contains(&resolver.ix.lang_name(file))
}

/// A bare `name()` in a language read through a tags query. With an implicit
/// `this`, a member of the enclosing type (or of a base the source resolves)
/// is what the source names; then the one function or class of the file in
/// scope at the call.
pub(crate) fn bare_call<'a>(
    resolver: &Resolver<'_, 'a>,
    caller: &SymbolRec,
    at: At,
    name: &str,
) -> Option<(&'a SymbolRec, Prov)> {
    // Rust's `use other::load;` inside a function or a module, or `let load =
    // other::load;`: it is not the one the file has around it.
    if resolver.meanings.of(at, name) == bound::IMPORT {
        return None;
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
    let callee = resolver.visible(caller, at.file, name, Want::Callable)?;
    // A base the source does not resolve may define `name`, and its member
    // comes before a function of the file (C++ looks in the class first).
    if implicit && callee.kind == kind::FUNCTION && resolver.has_unknown_base(caller) {
        return None;
    }
    Some((callee, Prov::SAME_FILE))
}
