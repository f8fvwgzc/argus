//! The rule ladder shared by calls and by the `inherits`, `implements` and
//! `reference` facts: the enclosing class, the same file, an import, and only
//! then the whole repository by name.
//!
//! The first three rungs follow what the source says and give `static` edges.
//! The last one matches by name alone: one candidate is `inferred`, several are
//! left unresolved, and none means the name lives outside the repository.

use crate::edges::Prov;
use crate::go::Packages;
use crate::imports::{Imports, Slot};
use crate::symbols::{one, Index, Lang, Want};
use crate::types::{Meant, Types};
use argus_core::{bound, fact, kind, lang, method, FactSite, SymbolRec};
use std::collections::HashMap;

pub(crate) enum Found<'a> {
    Symbol(&'a SymbolRec, Prov),
    /// Several candidates: stored as unresolved, never narrowed down to one.
    Ambiguous,
    /// No candidate in the repository.
    External,
    /// The repository has symbols of that name, but the name is one that says
    /// nothing about which is meant ([`crate::dropped`]): counted by name.
    Dropped,
}

/// Where a name is written.
#[derive(Clone, Copy)]
pub(crate) struct At<'u> {
    /// Id of the symbol whose code uses it.
    pub user: &'u str,
    pub file: &'u str,
    pub line: i64,
}

impl<'u> At<'u> {
    /// Where the code of `user` states the fact `f`.
    pub fn fact(user: &'u SymbolRec, f: &'u FactSite) -> At<'u> {
        At {
            user: &user.id,
            file: &f.file_path,
            line: f.line,
        }
    }
}

/// What names mean where they are used, as the indexer read it from the scopes
/// of the file ([`fact::BOUND`]). It says nothing about a name that means the one
/// symbol of the file called like it, or a name the file does not bind.
pub(crate) struct Meanings<'a> {
    by_use: HashMap<(&'a str, &'a str, i64), &'a str>,
}

impl<'a> Meanings<'a> {
    pub fn new(facts: &'a [FactSite]) -> Self {
        let mut by_use = HashMap::new();
        for f in facts.iter().filter(|f| f.kind == fact::BOUND) {
            by_use
                .entry((f.symbol_id.as_str(), f.key.as_str(), f.line))
                // One line can use a name in two ways: `load(); all.map(load => load())`.
                .and_modify(|seen| {
                    if *seen != f.detail {
                        *seen = bound::SEVERAL;
                    }
                })
                .or_insert(f.detail.as_str());
        }
        Meanings { by_use }
    }

    /// One of [`bound`], the id of a symbol, or "" when nothing was said.
    pub fn of(&self, at: At, name: &str) -> &'a str {
        self.by_use.get(&(at.user, name, at.line)).copied().unwrap_or("")
    }
}

pub(crate) struct Resolver<'r, 'a> {
    pub ix: &'r Index<'a>,
    pub imports: &'r Imports<'a>,
    /// Class id -> base names as written in its `extends` clause or base list,
    /// and the line of each.
    pub bases: &'r HashMap<&'a str, Vec<(&'a str, i64)>>,
    pub meanings: &'r Meanings<'a>,
    pub types: &'r Types<'r, 'a>,
    pub packages: &'r Packages<'a>,
}

impl<'a> Resolver<'_, 'a> {
    /// `self.name` or `this.name` inside `owner`: the member of the class that
    /// directly encloses `owner`. Outside a class `self` is an ordinary variable,
    /// so nothing is found and the caller falls back to a name match.
    pub fn own_member(&self, owner: &SymbolRec, name: &str, want: Want) -> Option<&'a SymbolRec> {
        if self.ix.lang(&owner.file_path) != Lang::Other {
            let (class, _) = owner.qualified_name.rsplit_once('.')?;
            self.ix.member(&owner.file_path, class, Want::Class)?;
            return self.ix.member(&owner.file_path, &format!("{class}.{name}"), want);
        }
        let scope = self.scope_of(owner, true)?;
        self.member_of(owner, &scope, name, want)
    }

    /// A bare `name()` in a language with an implicit `this`: the member of the
    /// type that encloses `owner`.
    pub fn implicit_member(&self, owner: &SymbolRec, name: &str, want: Want) -> Option<&'a SymbolRec> {
        let scope = self.scope_of(owner, false)?;
        self.member_of(owner, &scope, name, want)
    }

    /// A bare `name()` in a type nested in another (a Java inner class): the
    /// member of an enclosing type further out. Which one runs also depends on
    /// the bases of the inner type, which are not known, so it is a match by
    /// name, not what the source names.
    pub fn outer_member(&self, owner: &SymbolRec, name: &str, want: Want) -> Option<&'a SymbolRec> {
        let file = owner.file_path.as_str();
        let mut scope = self.scope_of(owner, false)?;
        while let Some((outer, _)) = scope.rsplit_once('.') {
            scope = outer.to_string();
            if self.ix.member(file, &scope, Want::Scope).is_some() {
                if let Some(m) = self.ix.member(file, &format!("{scope}.{name}"), want) {
                    return Some(m);
                }
            }
        }
        None
    }

    /// The qualified name of the type whose members `self` names inside `owner`,
    /// in a language read through a tags query: `owner` itself when it is a
    /// type (a call in a field initializer belongs to the class), else the type
    /// around it. A method with a written owner and no type of that name in its
    /// file (a Go method of a struct declared in another file, a C++ method
    /// defined out of line, a Lua `function Cart:total()`) has that owner as its
    /// scope. With `modules`, a module counts as the scope of its functions
    /// (Elixir `__MODULE__.f()`, Erlang `?MODULE:f()`).
    pub fn scope_of(&self, owner: &SymbolRec, modules: bool) -> Option<String> {
        let file = owner.file_path.as_str();
        let is_type = |k: &str| Want::Scope.admits(k) || (modules && k == kind::MODULE);
        if is_type(&owner.kind) {
            return Some(owner.qualified_name.clone());
        }
        let (scope, _) = owner.qualified_name.rsplit_once('.')?;
        let found = self.ix.in_scope(file, scope);
        if found.iter().any(|s| is_type(&s.kind)) {
            return Some(scope.to_string());
        }
        // A type alias of that name (Luau's `type Cart = {...}`, Go's `type
        // Cents int`) declares no members: the methods written for it are its own.
        let untyped = found.iter().all(|s| s.kind == kind::TYPE);
        (untyped && owner.kind == kind::METHOD).then(|| scope.to_string())
    }

    /// The member `name` of `scope`. Without a type symbol of that name in the
    /// file only a method counts: a function nested in `owner` is no member.
    fn member_of(&self, owner: &SymbolRec, scope: &str, name: &str, want: Want) -> Option<&'a SymbolRec> {
        let file = owner.file_path.as_str();
        let member = self.ix.member(file, &format!("{scope}.{name}"), want)?;
        let typed = !self.ix.in_scope(file, scope).is_empty();
        (typed || member.kind == kind::METHOD).then_some(member)
    }

    /// True when `owner` is a type or a member of one (a language read through
    /// a tags query).
    pub fn in_type(&self, owner: &SymbolRec) -> bool {
        self.scope_of(owner, false).is_some()
    }

    /// The bases of the type around `owner` that the source does not resolve
    /// (in another file, or not in the repository): members they define may
    /// shadow what the file defines under the same name.
    pub fn has_unknown_base(&self, owner: &SymbolRec) -> bool {
        let Some(scope) = self.scope_of(owner, false) else {
            return false;
        };
        let Some(class) = self.ix.member(&owner.file_path, &scope, Want::Scope) else {
            return false;
        };
        self.bases.get(class.id.as_str()).is_some_and(|bases| {
            bases.iter().any(|(b, line)| {
                self.bare(at_class(class, *line), b, Want::Base).is_none()
                    && !matches!(self.types.named(class, &class.file_path, b), Meant::One(_, true))
            })
        })
    }

    /// A bare `name` used by `caller`: the one symbol of the file with that name
    /// that is in scope there, at the top level or in a scope around the caller
    /// (a function in a sibling module or namespace is not).
    pub fn visible(&self, caller: &SymbolRec, file: &str, name: &str, want: Want) -> Option<&'a SymbolRec> {
        let in_scope = |s: &&'a SymbolRec| {
            let scope = s.qualified_name.rsplit_once('.').map_or("", |(scope, _)| scope);
            caller.qualified_name == scope || caller.qualified_name.starts_with(&format!("{scope}."))
        };
        one(self.ix.in_file(file, name, want).into_iter().filter(in_scope).collect())
    }

    /// `self.name` or `this.name` where the member is defined on a base class.
    /// The chain of bases is followed only through bases the source resolves
    /// (same file or import). The result is the member when exactly one is
    /// found: with several bases defining it, which one wins is the language's
    /// resolution order, and that is not guessed here.
    pub fn inherited_member(&self, owner: &SymbolRec, name: &str, want: Want) -> Option<&'a SymbolRec> {
        let scope = match self.ix.lang(&owner.file_path) {
            Lang::Other => self.scope_of(owner, false)?,
            _ => owner.qualified_name.rsplit_once('.')?.0.to_string(),
        };
        let class = self.ix.member(&owner.file_path, &scope, Want::Class)?;
        let mut found: Vec<&'a SymbolRec> = Vec::new();
        self.members_of_bases(class, name, want, 8, &mut found);
        match found.as_slice() {
            [only] => Some(only),
            _ => None,
        }
    }

    fn members_of_bases(
        &self,
        class: &'a SymbolRec,
        name: &str,
        want: Want,
        depth: u8,
        found: &mut Vec<&'a SymbolRec>,
    ) {
        // The depth bound also ends a cycle of bases.
        if depth == 0 {
            return;
        }
        let Some(bases) = self.bases.get(class.id.as_str()) else {
            return;
        };
        for (base_name, line) in bases {
            let found_base = self.bare(at_class(class, *line), base_name, Want::Class);
            let Some((base, _)) = found_base.filter(|(_, prov)| prov.method == method::STATIC) else {
                continue;
            };
            let member = format!("{}.{}", base.qualified_name, name);
            match self.ix.member(&base.file_path, &member, want) {
                Some(m) if !found.iter().any(|f| f.id == m.id) => found.push(m),
                Some(_) => {}
                None => self.members_of_bases(base, name, want, depth - 1, found),
            }
        }
    }

    /// A bare `name` used at `at`: what the scopes around it bind it to, when the
    /// indexer said so; else the one symbol of the file called like it, or what
    /// an import binds.
    pub fn bare(&self, at: At, name: &str, want: Want) -> Option<(&'a SymbolRec, Prov)> {
        let here = || self.ix.one_in_file(at.file, name, want);
        let imported = || match self.imports.name(at.file, name)? {
            Slot::One((target, original)) => self.imports.exported(self.ix, target, original, name, want),
            Slot::Ambiguous => None,
        };
        match self.meanings.of(at, name) {
            "" => match here() {
                Some(s) => Some((s, Prov::SAME_FILE)),
                None => imported().map(|s| (s, self.imports.prov(at.file, name))),
            },
            bound::VALUE | bound::NONE => None,
            bound::IMPORT => imported().map(|s| (s, self.imports.prov(at.file, name))),
            // `try: from fast import load`, `except ImportError: def load()`. With
            // only one of them in the repository that is the best guess; else there
            // are several candidates.
            bound::SEVERAL => {
                let mut either = self.ix.in_file(at.file, name, want);
                either.extend(imported());
                one(either).map(|s| (s, Prov::INFERRED_BARE))
            }
            id => self
                .ix
                .sym(id)
                .filter(|s| want.admits(&s.kind))
                .map(|s| (s, Prov::SAME_FILE)),
        }
    }

    /// `receiver.name` used at `at`, where the receiver is an imported module
    /// (`util.slugify`), a package of Go or names an imported or same-file class (`Repo().save`,
    /// `Repo.save`). A receiver that is bound by an import is resolved through
    /// that import or not at all.
    pub fn on_receiver(
        &self,
        at: At,
        receiver: &str,
        name: &str,
        in_module: Want,
        in_class: Want,
    ) -> Option<(&'a SymbolRec, Prov)> {
        let file = at.file;
        let root = receiver.split(['.', '(']).next().unwrap_or(receiver);
        let meant = self.meanings.of(at, root);
        match meant {
            // A parameter called like an imported module is not that module.
            bound::VALUE | bound::NONE | bound::SEVERAL => return None,
            "" | bound::IMPORT => {}
            id => {
                let class = self.ix.sym(id).filter(|s| Want::Class.admits(&s.kind))?;
                let member = format!("{}.{}", class.qualified_name, name);
                return self
                    .ix
                    .member(file, &member, in_class)
                    .filter(|_| receiver.trim_end_matches("()") == root)
                    .map(|s| (s, Prov::IMPORTED));
            }
        }
        if let Some(bound) = self.imports.module(file, receiver) {
            let Slot::One(target) = bound else { return None };
            return self
                .imports
                .exported(self.ix, target, name, name, in_module)
                .map(|s| (s, self.imports.prov(file, receiver)));
        }
        if let Some(found) = self.in_go_package(at, receiver, name, in_module) {
            return Some(found);
        }
        let mut class_name = receiver.trim_end_matches("()");
        // PowerShell's `[Cart]::Round()` names the class `Cart`.
        if self.ix.lang(file) == Lang::Other {
            class_name = class_name
                .strip_prefix('[')
                .and_then(|c| c.strip_suffix(']'))
                .unwrap_or(class_name);
        }
        let class = match self.imports.name(file, class_name) {
            Some(Slot::One((target, original))) => {
                self.imports
                    .exported(self.ix, target, original, class_name, Want::Class)?
            }
            Some(Slot::Ambiguous) => return None,
            None if meant == bound::IMPORT => return None,
            None => self.ix.one_in_file(file, class_name, Want::Class)?,
        };
        // What `Order()` makes in Python is what `__new__` gives, which can be another class.
        let made_by = format!("{}.__new__", class.qualified_name);
        if receiver.ends_with("()") && self.ix.member(&class.file_path, &made_by, Want::Member).is_some() {
            return None;
        }
        let member = format!("{}.{}", class.qualified_name, name);
        self.ix
            .member(&class.file_path, &member, in_class)
            .map(|s| (s, self.imports.prov(file, class_name)))
    }

    /// Repository-wide match by name alone, for `receiver.name` as `user` writes
    /// it in `file` (a bare `name` has the receiver ""). `single` is the
    /// confidence band of a lone candidate. No candidate is
    ///
    /// * a symbol the source says it does not mean ([`crate::reach`]);
    /// * a symbol of a language that cannot call into `file`'s language by name
    ///   (a Go function for a Ruby call, a JavaScript one for a Python call);
    /// * a test, unless `user` is one too. Production code does not call into
    ///   the tests; the double that a test defines under the name of the real
    ///   thing is the usual lone candidate when the real thing is a library.
    /// * a symbol of `file` itself, when the scopes around a bare name do not
    ///   reach it or bind the name to what an import brings in;
    /// * in Go, a symbol of another package than the one in front of the name; a
    ///   bare name is one of the own package, or of one that is imported with a dot.
    pub fn anywhere(
        &self,
        user: &SymbolRec,
        at: At,
        (receiver, name): (&str, &str),
        want: Want,
        single: Prov,
    ) -> Found<'a> {
        let file = at.file;
        let elsewhere = receiver.is_empty() && matches!(self.meanings.of(at, name), bound::IMPORT | bound::NONE);
        if self.leaves_repository(at, receiver, name) {
            return Found::External;
        }
        let from = self.ix.family(file);
        let go = self.ix.lang_name(file) == lang::GO;
        let reachable = |s: &&'a SymbolRec| {
            let to = self.ix.family(&s.file_path);
            (from.is_empty() || to.is_empty() || from == to)
                && (user.is_test || !s.is_test)
                && !(elsewhere && s.file_path == file)
                && (!go
                    || match receiver {
                        "" => self.packages.reaches(file, &s.file_path),
                        _ => self.go_package_reaches(at, receiver, &s.file_path),
                    })
        };
        let mut found = self.ix.named_iter(name, want).filter(reachable);
        match (found.next(), found.next()) {
            (None, _) => Found::External,
            (Some(only), None) if self.cannot_be(file, receiver, only) => Found::External,
            (Some(only), None) => Found::Symbol(only, single),
            _ => Found::Ambiguous,
        }
    }
}

/// The base list of a class, where its bases are named.
fn at_class(class: &SymbolRec, line: i64) -> At<'_> {
    At {
        user: &class.id,
        file: &class.file_path,
        line,
    }
}
