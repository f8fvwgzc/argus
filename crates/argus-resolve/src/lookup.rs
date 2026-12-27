//! The rule ladder shared by calls and by the `inherits`, `implements` and
//! `reference` facts: the enclosing class, the same file, an import, and only
//! then the whole repository by name.
//!
//! The first three rungs follow what the source says and give `static` edges.
//! The last one matches by name alone: one candidate is `inferred`, several are
//! left unresolved, and none means the name lives outside the repository.

use crate::edges::Prov;
use crate::go::Packages;
use crate::imports::{is_written_import, Imports, Slot};
use crate::kept::Kept;
use crate::python_fixtures::Fixtures;
use crate::python_tasks::Tasks;
use crate::symbols::{one, Index, Lang, Want};
use crate::types::{Meant, Types};
use argus_core::{bound, fact, kind, lang, method, store, FactSite, SymbolRec};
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
    /// (user, name, line) -> the meaning, and the path of Rust that goes with it.
    by_use: HashMap<(&'a str, &'a str, i64), (&'a str, &'a str)>,
}

impl<'a> Meanings<'a> {
    pub fn new(facts: &'a [FactSite]) -> Self {
        let mut by_use = HashMap::new();
        for f in facts.iter().filter(|f| f.kind == fact::BOUND) {
            let said = (f.detail.as_str(), f.target.as_str());
            by_use
                .entry((f.symbol_id.as_str(), f.key.as_str(), f.line))
                // One line can use a name in two ways: `load(); all.map(load => load())`.
                .and_modify(|seen| {
                    if *seen != said {
                        *seen = (bound::SEVERAL, "");
                    }
                })
                .or_insert(said);
        }
        Meanings { by_use }
    }

    fn said(&self, at: At, name: &str) -> (&'a str, &'a str) {
        self.by_use.get(&(at.user, name, at.line)).copied().unwrap_or_default()
    }

    /// One of [`bound`], the id of a symbol, or "" when nothing was said.
    pub fn of(&self, at: At, name: &str) -> &'a str {
        self.said(at, name).0
    }

    /// True for a name that can be no function of the code: the markup of a component gives it
    /// a value, or it is a function that the language hands over.
    pub fn is_no_symbol(&self, at: At, name: &str) -> bool {
        matches!(
            self.said(at, name),
            (bound::VALUE, bound::IN_MARKUP | bound::OF_PROMISE)
        )
    }

    /// The path that a `use` of Rust in the function itself gives a name; "" for none.
    pub fn path(&self, at: At, name: &str) -> &'a str {
        self.said(at, name).1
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
    pub tasks: &'r Tasks<'a>,
    pub fixtures: &'r Fixtures<'a>,
    pub kept: &'r Kept<'a>,
}

impl<'a> Resolver<'_, 'a> {
    /// `self.name` or `this.name` inside `owner`: the member of the class that
    /// directly encloses `owner`, or of the store of Pinia, which calls its actions and
    /// getters on itself, or of the component of Vue that the file is. Elsewhere `self` is
    /// an ordinary variable, so nothing is found and the caller falls back to a name match.
    pub fn own_member(&self, owner: &SymbolRec, name: &str, want: Want) -> Option<&'a SymbolRec> {
        if self.ix.lang(&owner.file_path) != Lang::Other {
            let (file, (around, _)) = (&owner.file_path, owner.qualified_name.rsplit_once('.')?);
            let is_class = self.ix.member(file, around, Want::Class).is_some();
            let around = match is_class || self.is_of_pinia(file, around) {
                true => around,
                false => self.component_around(owner)?,
            };
            return self.ix.member(file, &format!("{around}.{name}"), want);
        }
        let scope = self.scope_of(owner, true)?;
        self.member_of(owner, &scope, name, want)
    }

    /// The component of a file of Vue that `owner` is, or is written in: the functions of
    /// `methods` and the hooks stand directly in it, what `watch` runs further inside.
    fn component_around<'u>(&self, owner: &'u SymbolRec) -> Option<&'u str> {
        if self.ix.lang_name(&owner.file_path) != lang::VUE {
            return None;
        }
        let further = |place: &&'u str| place.rsplit_once('.').map(|(around, _)| around);
        let mut places = std::iter::successors(Some(owner.qualified_name.as_str()), further);
        places.find(|place| {
            let found = self.ix.member(&owner.file_path, place, Want::Function);
            found.is_some_and(|s| self.ix.store(s) == Some(store::COMPONENT))
        })
    }

    /// Whether what stands there in a file is a store of Pinia: `src.cart.useCart`.
    fn is_of_pinia(&self, file: &str, place: &str) -> bool {
        let found = self.ix.member(file, place, Want::Value);
        found.is_some_and(|constant| self.ix.store(constant) == Some(store::PINIA))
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
        self.members_of_bases(class, name, want, 8, &mut found, &mut HashMap::new());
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
        passed: &mut HashMap<&'a str, u8>,
    ) {
        // The depth bound also ends a cycle of bases.
        if depth == 0 {
            return;
        }
        // Several bases can lead to one class by many ways: once is enough, unless there is more
        // depth left than before.
        let before = passed.entry(class.id.as_str()).or_default();
        if *before >= depth {
            return;
        }
        *before = depth;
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
                None => self.members_of_bases(base, name, want, depth - 1, found, passed),
            }
        }
    }

    /// A bare `name` used at `at`: what the scopes around it bind it to, when the
    /// indexer said so; else the one symbol of the file called like it, or what
    /// an import binds.
    pub fn bare(&self, at: At, name: &str, want: Want) -> Option<(&'a SymbolRec, Prov)> {
        let here = || self.ix.one_in_file(at.file, name, want);
        let local = self.local(at, name);
        let imported = || match self.imports.name(at.file, local) {
            Some(Slot::One((target, original))) => {
                let found = self.imports.exported(self.ix, target, original, name, want);
                found
                    .map(|(s, prov)| (s, prov.weaker(self.imports.prov(at.file, local))))
                    .or_else(|| self.whole(at.file, name, want))
            }
            Some(Slot::Ambiguous) => None,
            None => self
                .whole(at.file, name, want)
                .or_else(|| self.known(at.file, name, want)),
        };
        match self.meanings.of(at, name) {
            "" => match here() {
                Some(s) => Some((s, Prov::SAME_FILE)),
                None => imported(),
            },
            bound::VALUE | bound::NONE => None,
            bound::IMPORT => imported(),
            // `try: from fast import load`, `except ImportError: def load()`. With
            // only one of them in the repository that is the best guess; else there
            // are several candidates.
            bound::SEVERAL => {
                let mut either = self.ix.in_file(at.file, name, want);
                either.extend(imported().map(|(s, _)| s));
                one(either).map(|s| (s, Prov::INFERRED_BARE))
            }
            id => self
                .ix
                .sym(id)
                .filter(|s| want.admits(&s.kind))
                .map(|s| (s, Prov::SAME_FILE)),
        }
    }

    /// What a name of a file is that stands for a module which is one thing: `open()` with
    /// `const open = require("./open")` and `module.exports = open` there. Also a name under
    /// which a file hands such a module on.
    pub fn whole(&self, file: &str, name: &str, want: Want) -> Option<(&'a SymbolRec, Prov)> {
        let Slot::One((from, prov)) = self.imports.module(file, name)? else {
            return None;
        };
        let (found, way) = self.imports.whole(self.ix, from, want)?;
        Some((found, prov.weaker(way)))
    }

    /// The name under which [`Imports`] has the import that binds `name` at this place:
    /// another one where a file of Python imports the name in more than one way.
    pub fn local<'n>(&self, at: At, name: &'n str) -> &'n str
    where
        'a: 'n,
    {
        let import = self.meanings.path(at, name);
        match is_written_import(import) && self.imports.binds(at.file, import) {
            true => import,
            false => name,
        }
    }

    /// What a file means with a name that needs no import there ([`crate::known_names`]).
    fn known(&self, file: &str, name: &str, want: Want) -> Option<(&'a SymbolRec, Prov)> {
        let found = self.imports.known(self.ix, file, name);
        found.filter(|(s, _)| want.admits(&s.kind))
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
        if let Some(bound) = self.imports.module(file, self.local(at, receiver)) {
            let Slot::One((target, of_module)) = bound else {
                return None;
            };
            let found = self.imports.exported(self.ix, target, name, name, in_module);
            let found = found.or_else(|| self.whole(target, name, in_module));
            return found.map(|(s, prov)| (s, prov.weaker(of_module)));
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
        let local = self.local(at, class_name);
        let (class, of_class) = match self.imports.name(file, local) {
            Some(Slot::One((target, original))) => {
                self.imports
                    .exported(self.ix, target, original, class_name, Want::Class)?
            }
            Some(Slot::Ambiguous) => return None,
            None if meant == bound::IMPORT => return None,
            None => (self.ix.one_in_file(file, class_name, Want::Class)?, Prov::IMPORTED),
        };
        // What `Order()` makes in Python is what `__new__` gives, which can be another class.
        let made_by = format!("{}.__new__", class.qualified_name);
        if receiver.ends_with("()") && self.ix.member(&class.file_path, &made_by, Want::Member).is_some() {
            return None;
        }
        let member = format!("{}.{}", class.qualified_name, name);
        self.ix
            .member(&class.file_path, &member, in_class)
            .map(|s| (s, of_class.weaker(self.imports.prov(file, local))))
    }

    /// Repository-wide match by name alone, for `receiver.name` as `user` writes
    /// it in `file` (a bare `name` has the receiver ""). `single` is the
    /// confidence band of a lone candidate. No candidate is
    ///
    /// * a symbol the source says it does not mean ([`crate::reach`]);
    /// * a function that the code of `user` cannot call by its name, when that is so for
    ///   all of them ([`crate::kept`]);
    /// * a fixture of pytest, which nobody calls ([`crate::python_fixtures`]);
    /// * a symbol of a language that cannot call into `file`'s language by name
    ///   (a Go function for a Ruby call, a JavaScript one for a Python call);
    /// * a test, unless `user` is one too. Production code does not call into
    ///   the tests; the double that a test defines under the name of the real
    ///   thing is the usual lone candidate when the real thing is a library.
    /// * a symbol of `file` itself, when the scopes around a bare name do not
    ///   reach it or bind the name to what an import brings in;
    /// * for a name that a file of Python imports, a symbol that does not stand at the top
    ///   of its file, because nobody can import it by its name, and any at all when it is a
    ///   module (`import orders`);
    /// * for a global of TypeScript or JavaScript, a symbol of a module or one that is
    ///   nested in another ([`crate::reach`]);
    /// * any at all for a name that a tool adds to a file of Vue: most of them are of a
    ///   library, and where the others stand is known ([`crate::known_names`]);
    /// * a function that stands alone, when they all are and the receiver is something
    ///   that a class holds (`Order.objects.create()`);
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
        let is_added = || receiver.is_empty() && self.imports.is_added(file, name);
        if self.leaves_repository(at, receiver, name) || (lang::is_component(self.ix.lang_name(file)) && is_added()) {
            return Found::External;
        }
        let is_python = self.ix.lang(file) == Lang::Python;
        // What is called, or is the base of a class, is no module.
        let is_module = || {
            self.imports
                .is_python_module(file, self.local(at, name), want != Want::Any)
        };
        if is_python && receiver.is_empty() && is_module() {
            return Found::External;
        }
        let from = self.ix.family(file);
        let go = self.ix.lang_name(file) == lang::GO;
        let is_imported = || elsewhere || (receiver.is_empty() && self.imports.binds(file, name));
        let from_a_top = is_python && is_imported();
        let is_global = receiver.is_empty() && self.imports.is_global(file, name);
        let reachable = |s: &&'a SymbolRec| {
            let to = self.ix.family(&s.file_path);
            (from.is_empty() || to.is_empty() || from == to)
                && (user.is_test || !s.is_test)
                && !self.fixtures.is_one(s)
                && !(elsewhere && s.file_path == file)
                && (!from_a_top || self.ix.is_at_top(s))
                && (!is_global || self.can_be_global(s))
                && (!go
                    || match receiver {
                        "" => self.packages.reaches(file, &s.file_path),
                        _ => self.go_package_reaches(at, receiver, &s.file_path),
                    })
        };
        let candidates = || self.ix.named_iter(name, want).filter(reachable);
        if self.is_in_class(at, receiver) && candidates().all(|s| self.stands_alone(s)) {
            return Found::External;
        }
        let mut found = candidates();
        match (found.next(), found.next()) {
            (None, _) => Found::External,
            (Some(only), None) if self.cannot_be(file, receiver, only) => Found::External,
            _ if self.are_out_of_reach(user, at, receiver, candidates()) => Found::External,
            _ if self.is_of_library_trait(user, file, receiver, name) => Found::External,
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
