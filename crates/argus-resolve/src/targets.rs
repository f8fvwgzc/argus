//! The symbol a fact names besides the one it belongs to: the handler of a
//! route, the router a prefix is given to, the model class of a table.

use crate::calls::bare_call;
use crate::edges::Prov;
use crate::imports::Slot;
use crate::lookup::{At, Found, Resolver};
use crate::symbols::{one, Index, Lang, Want};
use crate::written::{folder_of, ByName, Fit, Fitting, Written, ITSELF};
use argus_core::schema::{SchemaOp, SchemaSite};
use argus_core::{fact, kind, lang, FactSite, SymbolRec};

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
            if known || resolver.leaves_repository(file, written.prefix, written.name) {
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
        let found = if ITSELF.contains(&prefix) || is_go_receiver(resolver, user, file, prefix) {
            let own = resolver.own_member(user, name, Want::CallTarget);
            own.map(|s| (s, Prov::SAME_FILE)).or_else(|| {
                let inherited = resolver.inherited_member(user, name, Want::CallTarget)?;
                Some((inherited, Prov::IMPORTED))
            })
        } else if !prefix.is_empty() {
            let of_module = || {
                let symbol = in_rust_module(resolver.ix, user, file, written)?;
                Some((symbol, Prov::IMPORTED))
            };
            let on_receiver = || resolver.on_receiver(at, prefix, name, Want::Callable, Want::CallTarget);
            of_module().or_else(on_receiver)
        } else if resolver.ix.lang(file) == Lang::Other {
            bare_call(resolver, user, at, name)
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
        if resolver.leaves_repository(file, prefix, name) {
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

/// What a path of Rust names, followed from module to module and file to file as
/// the compiler does: `crate::api::books::router`, `super::db::Store::open`,
/// `books::router` of a file that has `mod books;`.
fn in_rust_module<'a>(ix: &Index<'a>, user: &SymbolRec, file: &str, written: &Written) -> Option<&'a SymbolRec> {
    if ix.lang_name(file) != lang::RUST {
        return None;
    }
    let mut module = RustModule::around(ix, user, file)?;
    let mut segments = written.prefix.split("::").peekable();
    while let Some(segment) = segments.next() {
        module = match segment {
            "self" => module,
            "super" => module.outer(ix)?,
            "crate" => module.root(ix)?,
            name => match module.inner(ix, name) {
                Some(inner) => inner,
                // The last one can be a type that has the function.
                None if segments.peek().is_none() => {
                    let member = format!("{}.{name}.{}", module.name, written.name);
                    return ix.member(&module.file, &member, Want::CallTarget);
                }
                None => return None,
            },
        };
    }
    let name = format!("{}.{}", module.name, written.name);
    ix.member(&module.file, &name, Want::CallTarget)
}

/// A module of Rust: a file, or a `mod` with braces in one.
struct RustModule {
    file: String,
    /// The qualified name of its symbol.
    name: String,
}

impl RustModule {
    fn of_file(ix: &Index, file: String) -> Option<RustModule> {
        let name = ix.module_of(&file)?.qualified_name.clone();
        Some(RustModule { file, name })
    }

    /// The first of some files that the repository has.
    fn of_first(ix: &Index, files: impl IntoIterator<Item = String>) -> Option<RustModule> {
        files.into_iter().find_map(|file| RustModule::of_file(ix, file))
    }

    /// The innermost module around a symbol of the file.
    fn around(ix: &Index, user: &SymbolRec, file: &str) -> Option<RustModule> {
        let mut module = RustModule::of_file(ix, file.to_string())?;
        let inside = user
            .qualified_name
            .strip_prefix(&format!("{}.", module.name))
            .unwrap_or("");
        for name in inside.split('.') {
            match module.inner(ix, name) {
                Some(inner) => module = inner,
                None => break,
            }
        }
        Some(module)
    }

    /// Whether it is the file itself, and not a `mod` with braces in it.
    fn is_file(&self, ix: &Index) -> bool {
        ix.module_of(&self.file).is_some_and(|m| m.qualified_name == self.name)
    }

    /// The symbol of `mod name`, as the module has it.
    fn declared<'a>(&self, ix: &Index<'a>, name: &str) -> Option<&'a SymbolRec> {
        let found = ix.in_scope(&self.file, &format!("{}.{name}", self.name));
        found.into_iter().find(|s| s.kind == kind::MODULE)
    }

    /// `mod name`, with braces or as a file.
    fn inner(&self, ix: &Index, name: &str) -> Option<RustModule> {
        let declared = self.declared(ix, name)?;
        let in_files = || {
            let (folder, stem) = cut_path(&self.file);
            let folder = match is_crate_root(&self.file) || stem == "mod" {
                true => folder.to_string(),
                false => joined(folder, stem),
            };
            let files = [format!("{name}.rs"), format!("{name}/mod.rs")];
            RustModule::of_first(ix, files.map(|f| joined(&folder, &f)))
        };
        // The resolver is not given the text of a symbol, and `mod name;` is one line.
        let can_be_file = declared.start_line == declared.end_line && self.is_file(ix);
        can_be_file.then(in_files).flatten().or_else(|| {
            Some(RustModule {
                file: self.file.clone(),
                name: declared.qualified_name.clone(),
            })
        })
    }

    /// The module that declares this one.
    fn outer(&self, ix: &Index) -> Option<RustModule> {
        if !self.is_file(ix) {
            return Some(RustModule {
                file: self.file.clone(),
                name: self.name.rsplit_once('.')?.0.to_string(),
            });
        }
        if is_crate_root(&self.file) {
            return None;
        }
        // `api` has both `api/books.rs` and `api/books/mod.rs`.
        let (folder, name) = match cut_path(&self.file) {
            (folder, "mod") => cut_path(folder),
            other => other,
        };
        let files = ["mod.rs", "lib.rs", "main.rs"].map(|f| joined(folder, f));
        let files = files.into_iter().chain([format!("{folder}.rs")]);
        let outer = files.filter_map(|file| RustModule::of_file(ix, file));
        one(outer.filter(|m| m.declared(ix, name).is_some()).collect())
    }

    fn root(self, ix: &Index) -> Option<RustModule> {
        let mut module = self;
        while !(is_crate_root(&module.file) && module.is_file(ix)) {
            module = module.outer(ix)?;
        }
        Some(module)
    }
}

/// Whether a crate begins with the file: `src/main.rs`, `src/bin/import.rs`,
/// `tests/orders.rs`.
fn is_crate_root(file: &str) -> bool {
    let (folder, stem) = cut_path(file);
    let within = folder.rsplit('/').next().unwrap_or(folder);
    let is_alone = match within {
        "bin" => true,
        // `src/tests/orders.rs` is a module of the crate.
        "tests" | "examples" | "benches" => !folder.split('/').any(|f| f == "src"),
        _ => false,
    };
    matches!(stem, "main" | "lib") || (is_alone && stem != "mod")
}

/// The folder of a file, and its name without `.rs`.
fn cut_path(file: &str) -> (&str, &str) {
    let folder = folder_of(file);
    let name = file[folder.len()..].trim_start_matches('/');
    (folder, name.strip_suffix(".rs").unwrap_or(name))
}

fn joined(folder: &str, name: &str) -> String {
    if folder.is_empty() {
        name.to_string()
    } else {
        format!("{folder}/{name}")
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
