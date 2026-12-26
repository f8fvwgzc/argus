//! The symbol a fact names besides the one it belongs to: the handler of a
//! route, the router a prefix is given to, the model class of a table.

use crate::calls::bare_call;
use crate::edges::Prov;
use crate::imports::Slot;
use crate::lookup::{At, Found, Resolver};
use crate::symbols::{Lang, Want};
use crate::written::{folder_of, ByName, Fit, Fitting, Written, ITSELF};
use argus_core::schema::{SchemaOp, SchemaSite};
use argus_core::{fact, lang, FactSite, SymbolRec};

/// What a written name stands for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Named<T> {
    One(T, Prov),
    /// Several fit equally: none is chosen.
    Several,
    Nothing,
}

impl<T> Named<T> {
    pub fn of(fitting: Fitting<T>, prov: Prov) -> Named<T> {
        match fitting {
            Fitting::One(found) => Named::One(found, prov),
            Fitting::Several => Named::Several,
            Fitting::Nothing => Named::Nothing,
        }
    }

    pub fn or_else(self, next: impl FnOnce() -> Named<T>) -> Named<T> {
        match self {
            Named::Nothing => next(),
            found => found,
        }
    }
}

pub(crate) struct Targets<'r, 'a> {
    pub resolver: &'r Resolver<'r, 'a>,
    /// What can be called, by the names of handlers and routers.
    callable: ByName<'a, &'a SymbolRec>,
    /// Classes, by the names of model classes.
    classes: ByName<'a, &'a SymbolRec>,
}

impl<'r, 'a> Targets<'r, 'a> {
    pub fn new(resolver: &'r Resolver<'r, 'a>, facts: &'a [FactSite], sites: &'a [SchemaSite]) -> Targets<'r, 'a> {
        let modeled = sites.iter().flat_map(|site| {
            let (class, relations) = match &site.op {
                SchemaOp::CreateTable(def) => (Some(def.type_name.as_str()), &def.relations[..]),
                SchemaOp::Mixin { relations, .. } => (None, &relations[..]),
                _ => (None, &[][..]),
            };
            class.into_iter().chain(relations.iter().map(|r| r.class.as_str()))
        });
        let named = |kinds: &'static [&'static str]| {
            let asked = facts.iter().filter(move |f| kinds.contains(&f.kind.as_str()));
            asked.map(|f| f.target.as_str())
        };
        let by_class = |f: &&FactSite| f.detail == fact::BY_OBJECT || f.detail.starts_with(fact::BY_FIELDS);
        let objects = facts.iter().filter(by_class);
        let modeled = modeled.chain(objects.map(|f| f.target.as_str()));
        let ix = resolver.ix;
        Targets {
            resolver,
            callable: ByName::symbols(ix, named(&[fact::API_EXPOSE, fact::API_MOUNT]), Want::CallTarget),
            classes: ByName::symbols(ix, named(&[fact::TABLE_MODEL]).chain(modeled), Want::Base),
        }
    }

    /// The function, method or class that handles a route, when `user` writes
    /// it at `at`.
    pub fn handler(&self, user: &SymbolRec, at: At, target: &str) -> Named<&'a SymbolRec> {
        let file = at.file;
        let Some(written) = Written::of(target) else {
            return Named::Nothing;
        };
        self.callable_near(user, at, &written).or_else(|| {
            let resolver = self.resolver;
            // A member that the class or the module does not have.
            let module = resolver.imports.module(file, written.prefix);
            let known = ITSELF.contains(&written.prefix) || matches!(module, Some(Slot::One(_)));
            if known || resolver.leaves_repository(at, written.prefix, written.name) {
                return Named::Nothing;
            }
            self.callable_by_name(user, at, &written, false)
        })
    }

    /// What the source itself names: a member of the own class, something of
    /// the same file, or something that is imported.
    pub fn callable_near(&self, user: &SymbolRec, at: At, written: &Written) -> Named<&'a SymbolRec> {
        let file = at.file;
        let Written { prefix, name } = *written;
        let resolver = self.resolver;
        let of_rust = || {
            let symbol = resolver.at_rust_path(user, file, prefix, name)?;
            Some((symbol, Prov::IMPORTED))
        };
        let found = if ITSELF.contains(&prefix) || is_go_receiver(resolver, user, file, prefix) {
            let own = resolver.own_member(user, name, Want::CallTarget);
            own.map(|s| (s, Prov::SAME_FILE)).or_else(|| {
                let inherited = resolver.inherited_member(user, name, Want::CallTarget)?;
                Some((inherited, Prov::IMPORTED))
            })
        } else if !prefix.is_empty() {
            let on_receiver = || resolver.on_receiver(at, prefix, name, Want::Callable, Want::CallTarget);
            of_rust().or_else(on_receiver)
        } else if resolver.ix.lang(file) == Lang::Other {
            bare_call(resolver, user, at, name).or_else(of_rust)
        } else {
            resolver.bare(at, name, Want::Callable)
        };
        found.map_or(Named::Nothing, |(symbol, prov)| Named::One(symbol, prov))
    }

    /// What fits by name alone. `only_members`: nothing but a member of the type
    /// that is written in front.
    pub fn callable_by_name(
        &self,
        user: &SymbolRec,
        at: At,
        written: &Written,
        only_members: bool,
    ) -> Named<&'a SymbolRec> {
        let file = at.file;
        let ix = self.resolver.ix;
        let (family, is_test, name) = (ix.family(file), user.is_test, written.name);
        let guess = Prov::INFERRED_BARE;
        if is_go_receiver(self.resolver, user, file, written.prefix) {
            // The methods of a type of Go can be in any file of its folder.
            let own_type = user.qualified_name.rsplit('.').nth(1).unwrap_or("");
            let key = format!("{}:{own_type}", folder_of(file));
            let found = self.callable.fitting(name, Fit::OfTypeInFolder, &key, family, is_test);
            return Named::of(found, guess);
        }
        let by = |fit| self.callable.qualified(written, fit, family, is_test);
        let of_type = Named::of(by(Fit::OfType), guess);
        if only_members {
            return of_type;
        }
        if written.prefix.is_empty() {
            // The nearer one, when the whole repository has several.
            return match self.callable.fitting(name, Fit::Anywhere, "", family, is_test) {
                Fitting::Several => {
                    let key = folder_of(file);
                    let near = self.callable.fitting(name, Fit::InFolder, key, family, is_test);
                    Named::of(near, guess).or_else(|| Named::Several)
                }
                found => Named::of(found, guess),
            };
        }
        of_type
            .or_else(|| Named::of(by(Fit::InPlace), guess))
            .or_else(|| Named::of(by(Fit::MemberInPlace), Prov::INFERRED_RECEIVER))
            .or_else(|| {
                let single = Prov::INFERRED_RECEIVER;
                let receiver = (written.prefix, name);
                match self.resolver.anywhere(user, at, receiver, Want::CallTarget, single) {
                    Found::Symbol(symbol, prov) => Named::One(symbol, prov),
                    Found::Ambiguous => Named::Several,
                    Found::External | Found::Dropped => Named::Nothing,
                }
            })
    }

    /// The class a fact about a table names.
    pub fn class(&self, user: &SymbolRec, at: At, target: &str) -> Named<&'a SymbolRec> {
        let file = at.file;
        let Some(written) = Written::of(target) else {
            return Named::Nothing;
        };
        let Written { prefix, name } = written;
        let resolver = self.resolver;
        let near = match prefix {
            "" => resolver.bare(at, name, Want::Base),
            _ => resolver.on_receiver(at, prefix, name, Want::Base, Want::Base),
        };
        if let Some((class, prov)) = near {
            return Named::One(class, prov);
        }
        if resolver.leaves_repository(at, prefix, name) {
            return Named::Nothing;
        }
        let (family, is_test) = (resolver.ix.family(file), user.is_test);
        let guess = Prov::INFERRED_BARE;
        Named::of(self.classes.qualified(&written, Fit::InPlace, family, is_test), guess).or_else(|| {
            let key = folder_of(file);
            match self.classes.fitting(name, Fit::Anywhere, "", family, is_test) {
                Fitting::Several => {
                    let near = self.classes.fitting(name, Fit::InFolder, key, family, is_test);
                    Named::of(near, guess).or_else(|| Named::Several)
                }
                found => Named::of(found, guess),
            }
        })
    }
}

/// Whether `prefix` is what a method of Go calls the value it belongs to:
/// the `h` of `func (h *Handler) Register(r Router)`.
fn is_go_receiver(resolver: &Resolver, user: &SymbolRec, file: &str, prefix: &str) -> bool {
    let receiver = || {
        let rest = user.signature.strip_prefix("func (")?;
        rest.split(|c: char| c.is_whitespace() || c == ')').next()
    };
    !prefix.is_empty() && resolver.ix.lang_name(file) == lang::GO && receiver() == Some(prefix)
}
