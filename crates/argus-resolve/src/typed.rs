//! What a member is called on, when the source writes its type: `repository` of
//! `repository.save(x)` is a field `OwnerRepository repository`.
//!
//! The indexer only writes down what a file says ([`fact::TYPED`],
//! [`fact::FIELD`], [`fact::RETURNS`]). Here it is followed: from the type of the
//! first name, field by field and call by call, to the member of the last type or
//! of a base that it names. A step the source does not write ends it, and the
//! call is then left to the match by name.

mod fixtures;
mod imported;
mod objects;

use crate::calls::has_implicit_this;
use crate::edges::Prov;
use crate::go::Package;
use crate::imports::Slot;
use crate::lookup::{At, Found, Resolver};
use crate::receiver::{Step, Written};
use crate::shapes::{shape_of, Shape};
use crate::symbols::{Lang, Want};
use crate::types::{is_for_any, is_trait_impl, Meant, Types};
use crate::written::{folder_of, ITSELF};
use argus_core::{bound, fact, kind, lang, CallSite, FactSite, SymbolRec};
use objects::Object;
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

/// What the member of a call with a known receiver is.
#[derive(Debug, Clone)]
pub(crate) enum Member<'a> {
    /// The member, and behind an interface the one that runs.
    Is(&'a SymbolRec, Prov, Option<(&'a SymbolRec, Prov)>),
    Several,
    /// No symbol of the repository: of a library, or generated.
    Outside,
    /// The source does not write what it is called on.
    Unwritten,
}

/// What a step of a receiver is.
#[derive(Debug, Clone)]
enum Value<'a> {
    Of(Type<'a>),
    /// A module of Python, TypeScript or JavaScript, by its file, and whether it is
    /// surely this one.
    Module(&'a str, bool),
    /// A package of Go, by its folder.
    Package(&'a str, bool),
    /// An object literal of TypeScript or JavaScript that a constant holds.
    Object(Object<'a>),
    /// `super`: the bases of this type.
    Bases(&'a SymbolRec),
    /// `Order.builder().id(1)`: the generated class that makes an object of this
    /// one. Nothing is written of it, but that `build()` gives the object.
    Builder(Type<'a>),
    Several(Vec<&'a SymbolRec>),
    /// A type that is not of the repository. Its name, as far as it is known.
    Outside(String),
    Unwritten,
}

#[derive(Debug, Clone, Copy)]
struct Type<'a> {
    symbol: &'a SymbolRec,
    /// Every step to it is written.
    sure: bool,
    wrapped: Wrapped<'a>,
}

impl<'a> Type<'a> {
    /// A value of this type, with nothing around it.
    fn plain(symbol: &'a SymbolRec, sure: bool) -> Type<'a> {
        Type {
            symbol,
            sure,
            wrapped: Wrapped::No,
        }
    }
}

/// Whether the value is still in something else: the `Result`, the `Optional` or the
/// `Task` a function returns it in, the lock a field keeps it in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wrapped<'a> {
    No,
    /// A variable holds what a function returned, and the source may have taken
    /// the value out before.
    Maybe,
    /// In these, the outermost first: `Result<Option`.
    In(&'a str),
}

impl<'a> Wrapped<'a> {
    /// What is left when one is taken off.
    fn inner(around: &'a str) -> Wrapped<'a> {
        match around.split_once('<') {
            Some((_, inner)) => Wrapped::In(inner),
            None => Wrapped::No,
        }
    }

    /// What is around the value behind `.name()` or `.name`. `None` when that gives
    /// something else than the value.
    fn behind(self, name: &str, is_call: bool) -> Option<Wrapped<'a>> {
        let Wrapped::In(around) = self else { return Some(self) };
        let outer = around.split('<').next().unwrap_or(around);
        if LOCKS.contains(&outer) {
            // `lock()` can give a `Result` of it or a `Future`, which is written
            // nowhere: what takes that off is passed over later.
            return match OPENS.contains(&name) && is_call {
                true => Some(Wrapped::inner(around)),
                false => None,
            };
        }
        if TAKES_OUT.contains(&name) {
            let waits = name == "await";
            let is_later = LATER.contains(&outer);
            return Some(if waits && !is_later {
                self
            } else {
                Wrapped::inner(around)
            });
        }
        (is_call && SAME_WRAPPER.contains(&name)).then_some(self)
    }
}

/// The type that a fact names, and where the file imports it from, when that is
/// another path: `Store` and `shop_core::store::Store`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Said<'a> {
    ty: &'a str,
    from: &'a str,
}

/// What a type has under a name.
#[derive(Clone, Copy)]
enum Hit<'a> {
    One(&'a SymbolRec, bool),
    Several,
    /// Neither the type nor a base of the repository has it.
    Nothing,
    /// A base could not be told, so it may be there.
    Unclear,
}

/// What takes the value out of its wrapper.
const TAKES_OUT: [&str; 18] = [
    "Result",
    "await",
    "expect",
    "get",
    "getOrThrow",
    "getOrNull",
    "join",
    "orElse",
    "orElseGet",
    "orElseThrow",
    "unwrap",
    "unwrap_or",
    "unwrap_or_default",
    "unwrap_or_else",
    "block",
    "GetAwaiter",
    "GetResult",
    "ConfigureAwait",
];

/// What keeps one value for several threads or users, and what opens it.
const LOCKS: [&str; 5] = ["Mutex", "OnceCell", "OnceLock", "RefCell", "RwLock"];
const OPENS: [&str; 16] = [
    "blocking_lock",
    "blocking_read",
    "blocking_write",
    "borrow",
    "borrow_mut",
    "get",
    "get_mut",
    "get_or_init",
    "into_inner",
    "lock",
    "read",
    "try_borrow",
    "try_borrow_mut",
    "try_lock",
    "try_read",
    "write",
];

/// What is waited for.
const LATER: [&str; 12] = [
    "CompletableFuture",
    "CompletionStage",
    "Coroutine",
    "Deferred",
    "Future",
    "Mono",
    "Promise",
    "PromiseLike",
    "Awaitable",
    "Task",
    "Uni",
    "ValueTask",
];

/// What a `Result` or an `Option` of Rust has that gives one of the same value.
const SAME_WRAPPER: [&str; 14] = [
    "as_deref",
    "as_deref_mut",
    "as_mut",
    "as_ref",
    "clone",
    "cloned",
    "context",
    "filter",
    "inspect",
    "map_err",
    "ok",
    "ok_or_else",
    "take",
    "with_context",
];

/// What a wrapper has itself. On a variable that may still hold one, a call of
/// these is not surely one of the value in it.
const OF_WRAPPERS: [&str; 24] = [
    "and_then", "as_ref", "cancel", "catch", "done", "filter", "finally", "flatMap", "get", "insert", "iter", "join",
    "map", "ok", "or", "orElse", "replace", "result", "set", "take", "then", "wait", "xor", "zip",
];

/// What every value of Rust has that gives the same value again: a copy, a
/// reference, the guard of a lock that the type does not name.
const SAME_VALUE: [&str; 13] = [
    "as_mut",
    "as_ref",
    "borrow",
    "borrow_mut",
    "clone",
    "cloned",
    "deref",
    "expect",
    "lock",
    "read",
    "to_owned",
    "unwrap",
    "write",
];

/// What gives the generated builder of a class.
const BUILDERS: [&str; 3] = ["builder", "newBuilder", "toBuilder"];

/// What the language has a trait for that takes the type of the argument.
const CONVERSIONS: [&str; 2] = ["from", "try_from"];

/// Types of the standard library of Rust that are made from many others.
const MADE_FROM_OTHERS: [&str; 9] = [
    "Arc", "Box", "Cow", "HashMap", "OsString", "PathBuf", "Rc", "String", "Vec",
];

/// Functions and classes of libraries that give what the repository put in somewhere else: the
/// value of a context, an object that is watched or made later, a module that a test loads.
const HANDS_ON: [&str; 15] = [
    "LocalProxy",
    "ObjectProxy",
    "SimpleLazyObject",
    "esmock",
    "getContext",
    "importFresh",
    "inject",
    "observable",
    "proxy",
    "proxyquire",
    "reactive",
    "rewire",
    "use",
    "useContext",
    "useOutletContext",
];

/// How many bases are followed, which also ends a circle of them.
const BASES: u8 = 8;
/// How many variables and functions are followed to a type.
const FOLLOWED: u8 = 6;

/// (symbol, name, line) of a use -> the type that is written for it. `None` when two are.
type ByUse<'a> = HashMap<(&'a str, &'a str, i64), Option<Said<'a>>>;

/// (language, type, its symbol, member, asked from a test) -> what is added to it.
type Added<'a> = HashMap<(&'a str, String, Option<&'a str>, String, bool), Member<'a>>;

/// (type, member) -> what the type has under that name.
type Hits<'a> = HashMap<(&'a str, String), Hit<'a>>;

/// (type, method of its interface) -> the one method that runs.
type Runs<'a> = HashMap<(&'a str, &'a str), Option<&'a SymbolRec>>;

/// What the files say about types, read once for all threads.
pub(crate) struct Stated<'a> {
    uses: ByUse<'a>,
    /// (class, field) -> its type. `None` when two are written.
    fields: HashMap<(&'a str, &'a str), Option<Said<'a>>>,
    /// Function -> the type it returns and what that is in. `None` for overloads
    /// with different ones.
    returns: HashMap<&'a str, Option<(Said<'a>, &'a str)>>,
    /// Class -> its written bases.
    bases: HashMap<&'a str, Vec<Said<'a>>>,
    /// Type -> the names of its fields and properties, with a space between, and those of
    /// them that hold no function.
    members: HashMap<&'a str, Vec<(&'a str, &'a str)>>,
    /// Type -> the embedded fields of Go: named like their type.
    embedded: HashMap<&'a str, Vec<&'a str>>,
    /// Functions written more than once under one name: which of them runs is not
    /// told by the type.
    several: HashSet<&'a str>,
    /// Base -> the types that name it, worked out when it is first asked for.
    below: OnceLock<HashMap<&'a str, Vec<&'a SymbolRec>>>,
}

impl<'a> Stated<'a> {
    pub fn new(facts: &'a [FactSite]) -> Stated<'a> {
        let mut stated = Stated {
            uses: HashMap::new(),
            fields: HashMap::new(),
            returns: HashMap::new(),
            bases: HashMap::new(),
            members: HashMap::new(),
            embedded: HashMap::new(),
            several: HashSet::new(),
            below: OnceLock::new(),
        };
        for f in facts {
            let (symbol, key, detail) = (f.symbol_id.as_str(), f.key.as_str(), f.detail.as_str());
            let said = |ty| Said { ty, from: &f.target };
            match f.kind.as_str() {
                fact::TYPED => once(&mut stated.uses, (symbol, key, f.line), said(detail)),
                fact::FIELD => {
                    once(&mut stated.fields, (symbol, key), said(detail));
                    if detail.rsplit('.').next() == Some(key) {
                        stated.embedded.entry(symbol).or_default().push(detail);
                    }
                }
                fact::RETURNS => once(&mut stated.returns, symbol, (said(key), detail)),
                fact::INHERITS | fact::IMPLEMENTS => {
                    stated.bases.entry(symbol).or_default().push(said(key));
                }
                fact::MEMBERS => stated.members.entry(symbol).or_default().push((key, &f.target)),
                fact::DEFINITIONS => {
                    stated.several.insert(symbol);
                }
                _ => {}
            }
        }
        for bases in stated.bases.values_mut() {
            bases.sort_unstable();
            bases.dedup();
        }
        for names in stated.embedded.values_mut() {
            names.sort_unstable();
            names.dedup();
        }
        stated
    }
}

/// The types of a repository, and what one thread has worked out about them so far.
pub(crate) struct Typed<'r, 'a> {
    pub resolver: &'r Resolver<'r, 'a>,
    types: &'r Types<'r, 'a>,
    stated: &'r Stated<'a>,
    based_on: RefCell<HashMap<&'a str, Vec<Meant<'a>>>>,
    /// Asked for a member that most types have from a trait (`clone`, `fmt`),
    /// [`Self::added`] reads every member of that name: once for each type.
    added: RefCell<Added<'a>>,
    /// [`Self::has`]: a type is asked for one member by many calls.
    hits: RefCell<Hits<'a>>,
    /// [`Self::runs`]: an interface can have as many classes as calls.
    runs: RefCell<Runs<'a>>,
}

impl<'r, 'a> Typed<'r, 'a> {
    pub fn new(resolver: &'r Resolver<'r, 'a>, stated: &'r Stated<'a>) -> Typed<'r, 'a> {
        Typed {
            resolver,
            types: resolver.types,
            stated,
            based_on: RefCell::default(),
            added: RefCell::default(),
            hits: RefCell::default(),
            runs: RefCell::default(),
        }
    }

    /// The member that `receiver.name()` calls, when the type of the first name of
    /// the receiver is written: a parameter, a field, a variable, or the class the
    /// code is in.
    pub fn of_value(&self, caller: &'a SymbolRec, at: At, call: &CallSite) -> Member<'a> {
        let Some(written) = Written::of(&call.receiver) else {
            return Member::Unwritten;
        };
        // `PathBuf::from(text)` is the one of the library, also where the repository
        // has an `impl From<Root> for PathBuf`.
        if CONVERSIONS.contains(&call.name.as_str())
            && MADE_FROM_OTHERS.contains(&call.receiver.as_str())
            && self.types.is_never_declared(at.file, &call.receiver)
        {
            return Member::Outside;
        }
        let is_value = written.cast.is_some()
            || written.steps.first().is_some_and(|first| {
                is_itself(first.name)
                    || is_super(first.name, self.resolver.ix.lang_name(at.file))
                    || (!first.is_call && self.stated.uses.contains_key(&(at.user, first.name, at.line)))
            });
        if !is_value {
            return Member::Unwritten;
        }
        self.member_on(caller, at, &written, &call.name)
    }

    /// The same for every other receiver the source explains: a class, a package,
    /// what a function returns, a field of a base class.
    pub fn of_name(&self, caller: &'a SymbolRec, at: At, call: &CallSite) -> Member<'a> {
        if let Some(label) = self.label_of_lambda(caller, &call.receiver) {
            return self.in_lambda(caller, at, label, &call.name);
        }
        if self.resolver.is_module(at.file, &call.receiver) {
            let path = format!("{}::{}", call.receiver.trim_end_matches("::"), call.name);
            return self.of_path(caller, at, &self.with_use(at, &path));
        }
        match Written::of(&call.receiver) {
            Some(written) => self.member_on(caller, at, &written, &call.name),
            None => Member::Unwritten,
        }
    }

    fn member_on(&self, caller: &'a SymbolRec, at: At, written: &Written, name: &str) -> Member<'a> {
        let value = self.value(caller, at, written, FOLLOWED);
        match value {
            Value::Of(ty) if CONVERSIONS.contains(&name) && self.resolver.ix.lang_name(at.file) == lang::RUST => {
                let first = written.steps.first().map_or("", |first| first.name);
                self.conversion(caller, at, (ty, first), name)
            }
            // Most that `from` takes are of the library too.
            Value::Outside(_) if CONVERSIONS.contains(&name) => Member::Outside,
            value => self.member(caller, at, value, name),
        }
    }

    /// `Order::from(row)` of Rust. Any crate can make a type from its own ones, and
    /// which of them is called is told by the argument. The one beside the call is
    /// the best guess. `alias` is what the file calls the type.
    fn conversion(&self, caller: &SymbolRec, at: At, (ty, alias): (Type<'a>, &str), name: &str) -> Member<'a> {
        let parts = self.types.parts(ty.symbol);
        let is_made = |owner: &SymbolRec, file: &str| {
            parts.iter().any(|(part, _)| part.id == owner.id)
                || (owner.name == ty.symbol.name && self.types.is_for_another(owner))
                || (owner.name == alias && file == at.file)
        };
        let named = self.resolver.ix.named_iter(name, Want::Member);
        let is_near = |s: &SymbolRec| {
            let owner = s.qualified_name.rsplit('.').nth(1);
            owner == Some(ty.symbol.name.as_str()) || owner == Some(alias)
        };
        let seen = named.filter(|s| is_near(s) && (caller.is_test || !s.is_test));
        let found: Vec<&SymbolRec> = seen
            .filter(|s| self.owner_of(s).is_some_and(|owner| is_made(owner, &s.file_path)))
            .collect();
        let here: Vec<&SymbolRec> = found.iter().copied().filter(|s| s.file_path == at.file).collect();
        match (found.as_slice(), here.as_slice()) {
            ([], _) => Member::Outside,
            ([only], _) => self.is(at, Some(ty.symbol), only, ty.sure),
            (_, [only]) => self.is(at, Some(ty.symbol), only, false),
            _ => Member::Several,
        }
    }

    /// The member `name` of the type the code is in, or of a base of it.
    pub fn of_own_type(&self, caller: &'a SymbolRec, at: At, name: &str) -> Member<'a> {
        match self.own_type(caller) {
            Some(symbol) => match self.has(symbol, name) {
                Hit::One(found, sure) => self.is(at, Some(symbol), found, sure),
                _ => Member::Unwritten,
            },
            None => Member::Unwritten,
        }
    }

    /// What a name alone means that is called in a file whose imports say it: the
    /// class that `new Owner()` makes, and a function of the same package in Go.
    /// The names of the file itself are asked before.
    pub fn of_bare_name(&self, caller: &'a SymbolRec, at: At, name: &str) -> Member<'a> {
        let ix = self.resolver.ix;
        let lang = ix.lang_name(at.file);
        if lang == lang::GO {
            let found = self.types.of_go(folder_of(at.file), "", name, Want::Callable);
            return match found.as_slice() {
                [only] if caller.is_test || !only.is_test => Member::Is(only, Prov::IMPORTED, None),
                _ => Member::Unwritten,
            };
        }
        if lang == lang::RUST {
            return self.of_rust_name(caller, at, name);
        }
        if lang != lang::CSHARP && !self.types.knows_packages(at.file) {
            return Member::Unwritten;
        }
        if name.starts_with(char::is_uppercase) {
            match self.types.named(caller, at.file, name) {
                Meant::One(class, true) => return self.made(caller, at, class, name),
                Meant::Several(_) | Meant::Unclear => return Member::Unwritten,
                // A class of a library. In Kotlin and C# a function can be called so too.
                Meant::Outside if lang == lang::JAVA => return Member::Outside,
                Meant::Outside | Meant::One(_, false) => {}
            }
        }
        self.imported(caller, at, name)
    }

    /// What a name alone calls in Rust: what a `use` in the function says, and else what
    /// its module has or brings in.
    fn of_rust_name(&self, caller: &'a SymbolRec, at: At, name: &str) -> Member<'a> {
        let meanings = self.resolver.meanings;
        match meanings.of(at, name) {
            "" => match self.resolver.in_rust_function(caller, at.file, name).as_slice() {
                [] => {}
                [only] => return Member::Is(only, Prov::SAME_FILE, None),
                _ => return Member::Unwritten,
            },
            bound::IMPORT if !meanings.path(at, name).is_empty() => {}
            // `let load = other::load;`, or two things that are called so.
            _ => return Member::Unwritten,
        }
        let path = self.with_use(at, name);
        let found = self.of_path(caller, at, &path);
        // `use crate::store::*` in the function: what that does not have is of the module
        // around it, as far as it is known what that has.
        if matches!(found, Member::Unwritten | Member::Outside) && meanings.path(at, name).ends_with("::*") {
            return match self.of_path(caller, at, name) {
                Member::Is(found, _, runs) if !self.types.is_not_at(caller, &path) => {
                    Member::Is(found, Prov::INFERRED_HIGH, runs)
                }
                found => found,
            };
        }
        found
    }

    /// The function that a path of Rust leads to: `crate::store::open`.
    fn of_path(&self, caller: &'a SymbolRec, at: At, path: &str) -> Member<'a> {
        match self.types.in_rust(caller, at.file, path, Want::Callable) {
            Meant::One(found, sure) => self.is(at, None, found, sure),
            Meant::Several(_) => Member::Several,
            Meant::Outside => Member::Outside,
            Meant::Unclear => Member::Unwritten,
        }
    }

    /// A path of Rust with what a `use` in the function itself says of its first name:
    /// `crate::store::open` for `store::open` below a `use crate::store;`.
    fn with_use<'p>(&self, at: At, path: &'p str) -> Cow<'p, str> {
        let (first, rest) = path.split_once("::").unwrap_or((path, ""));
        match (self.resolver.meanings.path(at, first), rest) {
            ("", _) => Cow::Borrowed(path),
            (from, "") => Cow::Owned(from.replace('*', first)),
            (from, rest) => Cow::Owned(format!("{from}::{rest}")),
        }
    }

    // -----------------------------------------------------------------------
    // The last step: the member
    // -----------------------------------------------------------------------

    fn member(&self, caller: &'a SymbolRec, at: At, value: Value<'a>, name: &str) -> Member<'a> {
        let ix = self.resolver.ix;
        match value {
            Value::Of(Type {
                wrapped: Wrapped::In(_),
                ..
            }) => Member::Outside,
            Value::Of(ty) => match self.has(ty.symbol, name) {
                Hit::One(found, sure) => {
                    let of_wrapper = ty.wrapped == Wrapped::Maybe && OF_WRAPPERS.contains(&name);
                    self.is(at, Some(ty.symbol), found, sure && ty.sure && !of_wrapper)
                }
                Hit::Several => Member::Several,
                Hit::Unclear => Member::Unwritten,
                // An attribute of an object can hold a function. The one of that
                // name is not said to be it, and of two it is not known which.
                Hit::Nothing if ix.lang(&ty.symbol.file_path) != Lang::Other => {
                    let named = (ty.symbol.name.as_str(), name);
                    let single = Prov::INFERRED_RECEIVER;
                    match self.resolver.anywhere(caller, at, named, Want::Member, single) {
                        Found::Ambiguous => Member::Several,
                        // `size: () => void` in `type Handlers = {...}`: somebody puts a
                        // function there, and the only one of that name is a good guess.
                        Found::Symbol(found, prov)
                            if self.is_put_into(ty.symbol, name) && self.owner_of(found).is_none() =>
                        {
                            Member::Is(found, prov, None)
                        }
                        _ => Member::Outside,
                    }
                }
                Hit::Nothing => self.added(caller, at, &ty.symbol.name, Some(ty.symbol), name),
            },
            // `super().name()` runs the method of the base itself.
            Value::Bases(of) => match self.hit_of_bases(of, name, BASES, &mut HashSet::new()) {
                Hit::One(found, sure) => self.is(at, None, found, sure),
                Hit::Several => Member::Several,
                Hit::Unclear => Member::Unwritten,
                Hit::Nothing => Member::Outside,
            },
            Value::Module(file, sure) => match self.resolver.imports.exported(ix, file, name, name, Want::Callable) {
                Some((found, prov)) => self.is(at, None, found, sure && prov == Prov::IMPORTED),
                None => match self.whole(file, sure, FOLLOWED) {
                    Some(value) => self.member(caller, at, value, name),
                    None => Member::Unwritten,
                },
            },
            Value::Object(object) => match self.function_in(object, name, FOLLOWED) {
                Some((found, sure)) => self.is(at, None, found, sure),
                None => match self.written_for(object) {
                    Some(written) => self.member(caller, at, written, name),
                    None => Member::Unwritten,
                },
            },
            Value::Package(folder, sure) => match self.types.in_go_package(folder, name, Want::Callable).as_slice() {
                [only] => self.is(at, None, only, sure),
                [] if !self.types.in_go_package(folder, name, Want::Type).is_empty() => Member::Outside,
                [] if sure => Member::Outside,
                [] => Member::Unwritten,
                _ => Member::Several,
            },
            Value::Several(types) => {
                let mut found: Vec<&SymbolRec> = Vec::new();
                for ty in types {
                    match self.has(ty, name) {
                        Hit::One(one, _) if found.iter().any(|f| f.id == one.id) => {}
                        Hit::One(one, _) => found.push(one),
                        Hit::Nothing => {}
                        Hit::Several => return Member::Several,
                        Hit::Unclear => return Member::Unwritten,
                    }
                }
                match found.as_slice() {
                    [only] => self.is(at, None, only, false),
                    [] => Member::Outside,
                    _ => Member::Several,
                }
            }
            Value::Builder(_) => Member::Outside,
            Value::Outside(ty) => self.added(caller, at, &ty, None, name),
            Value::Unwritten => self.extension(caller, at, None, name).unwrap_or(Member::Unwritten),
        }
    }

    /// Whether a type of TypeScript that objects are written for has a field of this name
    /// that can hold a function: which one is said where such an object is made.
    fn is_put_into(&self, of: &'a SymbolRec, name: &str) -> bool {
        let has = |names: &str| names.split(' ').any(|n| n == name);
        let named = self.stated.members.get(of.id.as_str()).into_iter().flatten();
        self.is_interface(of)
            && self.resolver.ix.lang(&of.file_path) == Lang::Script
            && named.into_iter().any(|(names, data)| has(names) && !has(data))
            && !self.is_an_object(of, name)
    }

    /// Whether the field is written with a class, an interface or an enum of the repository.
    fn is_an_object(&self, of: &'a SymbolRec, name: &str) -> bool {
        let Some((part, said)) = self.field(of, name, 0) else {
            return false;
        };
        let at = At {
            user: &part.id,
            file: &part.file_path,
            line: part.start_line,
        };
        let is_one = |of: &SymbolRec| matches!(of.kind.as_str(), kind::CLASS | kind::ENUM | kind::INTERFACE);
        matches!(self.of_fact(part, at, said, FOLLOWED), Value::Of(ty) if is_one(ty.symbol))
    }

    /// A member that was found on a value of the type `of`, with the one that runs
    /// when it is of an interface.
    fn is(&self, at: At, of: Option<&'a SymbolRec>, found: &'a SymbolRec, sure: bool) -> Member<'a> {
        let prov = match sure && !self.stated.several.contains(found.id.as_str()) {
            true if found.file_path == at.file => Prov::SAME_FILE,
            true => Prov::IMPORTED,
            false => Prov::INFERRED_HIGH,
        };
        let runs = of.and_then(|of| self.runs(of, found));
        Member::Is(found, prov, runs.map(|runs| (runs, Prov::INFERRED_HIGH)))
    }

    /// A member that is written outside the type: an extension of Kotlin or C#, a
    /// method that a trait of Rust gives to other types. Where no import of Kotlin
    /// leads to it, it is matched by its name, so it is a guess. No other function
    /// can be called on a known type. `symbol` is the type `ty` when it is of the
    /// repository.
    fn added(&self, caller: &SymbolRec, at: At, ty: &str, symbol: Option<&'a SymbolRec>, name: &str) -> Member<'a> {
        let ix = self.resolver.ix;
        let lang = ix.lang_name(at.file);
        if !matches!(lang, lang::KOTLIN | lang::CSHARP | lang::RUST) {
            return Member::Outside;
        }
        if let Some(found) = self.extension(caller, at, Some((ty, symbol)), name) {
            return found;
        }
        let key = (
            lang,
            ty.to_string(),
            symbol.map(|s| s.id.as_str()),
            name.to_string(),
            caller.is_test,
        );
        if let Some(known) = self.added.borrow().get(&key) {
            return known.clone();
        }
        let mut found: Vec<(&SymbolRec, &str)> = ix
            .named_iter(name, Want::Member)
            .filter(|s| ix.lang_name(&s.file_path) == lang && (caller.is_test || !s.is_test))
            .filter_map(|s| Some((s, self.extends(s, lang, ty, symbol)?)))
            .collect();
        if found.iter().any(|(_, of)| *of == ty) {
            found.retain(|(_, of)| *of == ty);
        }
        let member = match found.as_slice() {
            [] => Member::Outside,
            [(only, _)] => Member::Is(only, Prov::INFERRED_BARE, None),
            _ => Member::Several,
        };
        self.added.borrow_mut().insert(key, member.clone());
        member
    }

    /// The type that `member` is added to, when a value of the type `ty` can be one:
    /// it is that type, a base of it, or a type parameter.
    fn extends(&self, member: &'a SymbolRec, lang: &str, ty: &str, symbol: Option<&'a SymbolRec>) -> Option<&'a str> {
        if lang == lang::RUST {
            let owner = self.owner_of(member)?;
            let of_trait = owner.kind == kind::INTERFACE && self.has_trait(owner, ty);
            let of_type = owner.name == ty && self.types.is_for_another(owner);
            return (of_trait || of_type || owner.name.len() == 1 || is_for_any(owner)).then_some(owner.name.as_str());
        }
        let to = extended(member, lang)?;
        let is_parameter = member.signature.contains(&format!("<{to}")) || to.len() == 1;
        if to == ty || is_parameter {
            return Some(to);
        }
        // A type of the repository is a base only where that is written, and none of
        // a library's has one. What the types of a library have in common is not
        // known here (`List` and `IEnumerable`).
        let is_here = || self.resolver.ix.named_iter(to, Want::Type).next().is_some();
        let fits = match symbol {
            Some(symbol) => self.names_base(symbol, to, BASES, &mut HashMap::new()),
            None => !is_here(),
        };
        fits.then_some(to)
    }

    /// Whether a trait is written for a type: `impl Loads for Client`.
    fn has_trait(&self, owner: &'a SymbolRec, ty: &str) -> bool {
        let below = self.below().get(owner.id.as_str());
        below.into_iter().flatten().any(|s| s.name == ty || s.name.len() == 1)
    }

    /// Whether a type, or a base of it, names the base `name`.
    fn names_base(&self, of: &'a SymbolRec, name: &str, depth: u8, passed: &mut HashMap<&'a str, u8>) -> bool {
        // By many ways to one base: with as much depth it was looked at already, in vain.
        if passed.get(of.id.as_str()).is_some_and(|before| *before >= depth) {
            return false;
        }
        passed.insert(&of.id, depth);
        let parts = self.types.parts(of);
        let mut written = parts
            .iter()
            .flat_map(|(part, _)| self.stated.bases.get(part.id.as_str()).into_iter().flatten());
        let is_named = written.any(|base| plain(base.ty).rsplit('.').next() == Some(name));
        let mut above =
            |base: &Meant<'a>| matches!(base, Meant::One(base, _) if self.names_base(base, name, depth - 1, passed));
        is_named || (depth > 0 && self.bases_of(of).iter().any(&mut above))
    }

    /// The type a member is written in.
    fn owner_of(&self, member: &SymbolRec) -> Option<&'a SymbolRec> {
        let (scope, _) = member.qualified_name.rsplit_once('.')?;
        let found = self.resolver.ix.in_scope(&member.file_path, scope);
        found.into_iter().find(|s| Want::Type.admits(&s.kind))
    }

    /// What runs when the method of an interface is called on a value of the type
    /// `of`: the method of the one class below that type, outside the tests, that
    /// has it. A value of a class that can be made can be of that class itself,
    /// which runs the method it has from the interface.
    fn runs(&self, of: &'a SymbolRec, member: &'a SymbolRec) -> Option<&'a SymbolRec> {
        let key = (of.id.as_str(), member.id.as_str());
        if let Some(known) = self.runs.borrow().get(&key) {
            return *known;
        }
        let one = self.the_one_that_runs(of, member);
        self.runs.borrow_mut().insert(key, one);
        one
    }

    /// [`Self::runs`], worked out anew.
    fn the_one_that_runs(&self, of: &'a SymbolRec, member: &'a SymbolRec) -> Option<&'a SymbolRec> {
        let interface = self.owner_of(member).filter(|o| self.is_interface(o))?;
        if !self.is_interface(of) && !is_abstract(of) {
            return None;
        }
        match self.implementations(of, &member.name, &HashSet::new())?.as_slice() {
            [only] if !self.is_met_by_others(interface, only) => Some(only).copied().filter(|m| m.id != member.id),
            _ => None,
        }
    }

    /// Whether a class or an object that does not name the interface has the method too.
    /// Where nobody need say what he implements, it can be the one that runs.
    fn is_met_by_others(&self, interface: &SymbolRec, only: &SymbolRec) -> bool {
        let ix = self.resolver.ix;
        let is_silent = match ix.lang(&interface.file_path) {
            Lang::Python => self.says_it_is(interface, &["Protocol"]),
            Lang::Script => true,
            Lang::Other => false,
        };
        let family = ix.family(&interface.file_path);
        let is_other = |m: &&SymbolRec| m.id != only.id && !m.is_test && ix.family(&m.file_path) == family;
        let is_of_a_class = |m: &SymbolRec| self.owner_of(m).is_some_and(|owner| !self.is_interface(owner));
        is_silent
            && ix
                .named_iter(&only.name, Want::Member)
                .filter(is_other)
                .any(|m| is_of_a_class(m) || self.is_of_an_object(m))
    }

    /// Whether a function stands in an object that a constant holds.
    fn is_of_an_object(&self, member: &SymbolRec) -> bool {
        let scope = member.qualified_name.rsplit_once('.').map_or("", |(scope, _)| scope);
        let around = self.resolver.ix.in_scope(&member.file_path, scope);
        around.iter().any(|s| s.kind == kind::CONSTANT)
    }

    /// An interface, a trait, a type of TypeScript with members of its own, and in Python a
    /// class that says it is one.
    fn is_interface(&self, ty: &SymbolRec) -> bool {
        match self.resolver.ix.lang(&ty.file_path) {
            _ if ty.kind == kind::INTERFACE => true,
            Lang::Python => self.says_it_is(ty, &["ABC", "Protocol"]),
            Lang::Script => self.shape(ty).is_some(),
            Lang::Other => false,
        }
    }

    fn shape(&self, ty: &SymbolRec) -> Option<Shape> {
        shape_of(ty, self.resolver.ix.lang_name(&ty.file_path))
    }

    /// Whether a type names one of `markers` as a base.
    fn says_it_is(&self, ty: &SymbolRec, markers: &[&str]) -> bool {
        let is_marker = |base: &Said| plain(base.ty).rsplit('.').next().is_some_and(|b| markers.contains(&b));
        self.stated
            .bases
            .get(ty.id.as_str())
            .is_some_and(|bases| bases.iter().any(is_marker))
    }

    /// The methods `name` of the classes that implement an interface, one for
    /// each class. An abstract class is none, and neither is one of the tests. A
    /// class without one of its own runs the one of the interface: its body, or
    /// what C# implements under another name (`void ILoader.Fetch()`). `None` when
    /// it is not clear what a class has. `above` are the types that led here: a
    /// struct can have an interface in it that it implements itself.
    fn implementations(
        &self,
        interface: &'a SymbolRec,
        name: &str,
        above: &HashSet<&'a str>,
    ) -> Option<Vec<&'a SymbolRec>> {
        let is_one = |s: &SymbolRec| !self.is_interface(s) && !s.is_test && !is_abstract(s);
        let mut above = above.clone();
        above.insert(&interface.id);
        let kept = match self.own(interface, name).as_slice() {
            [(only, _)] => Some(*only),
            _ => None,
        };
        let (mut found, mut ids) = (Vec::new(), HashSet::new());
        let (mut left, mut seen) = (vec![interface], HashSet::from([interface.id.as_str()]));
        while let Some(of) = left.pop() {
            for below in self.below().get(of.id.as_str()).into_iter().flatten().copied() {
                if !seen.insert(below.id.as_str()) {
                    continue;
                }
                left.push(below);
                if !is_one(below) {
                    continue;
                }
                let member = match self.hit(below, name, BASES, &mut above.clone()) {
                    Hit::One(member, _) => member,
                    Hit::Nothing => match kept {
                        Some(kept) => kept,
                        None => continue,
                    },
                    Hit::Several | Hit::Unclear => return None,
                };
                // Two classes can have it from one base.
                if ids.insert(member.id.as_str()) {
                    found.push(member);
                }
            }
        }
        Some(found)
    }

    /// Base -> the types that name it.
    fn below(&self) -> &HashMap<&'a str, Vec<&'a SymbolRec>> {
        self.stated.below.get_or_init(|| {
            let mut below: HashMap<&'a str, Vec<&'a SymbolRec>> = HashMap::new();
            let mut classes: Vec<&&str> = self.stated.bases.keys().collect();
            classes.sort_unstable();
            for class in classes.into_iter().filter_map(|id| self.resolver.ix.sym(id)) {
                for base in self.bases_of(class) {
                    if let Meant::One(base, _) = base {
                        below.entry(&base.id).or_default().push(class);
                    }
                }
            }
            below
        })
    }

    // -----------------------------------------------------------------------
    // What a type has
    // -----------------------------------------------------------------------

    /// The member `name` of a type: its own, or the one of the nearest base.
    fn has(&self, of: &'a SymbolRec, name: &str) -> Hit<'a> {
        let key = (of.id.as_str(), name.to_string());
        if let Some(known) = self.hits.borrow().get(&key) {
            return *known;
        }
        let hit = self.hit(of, name, BASES, &mut HashSet::new());
        self.hits.borrow_mut().insert(key, hit);
        hit
    }

    /// [`Self::has`] on the way: `seen` are the types that led here.
    fn hit(&self, of: &'a SymbolRec, name: &str, depth: u8, seen: &mut HashSet<&'a str>) -> Hit<'a> {
        if !seen.insert(&of.id) {
            return Hit::Nothing;
        }
        match self.own(of, name).as_slice() {
            [(only, sure)] => return Hit::One(only, *sure),
            [] => {}
            _ => return Hit::Several,
        }
        let has = |part: &&SymbolRec| {
            let member = format!("{}.{name}", part.qualified_name);
            !self.resolver.ix.in_scope(&part.file_path, &member).is_empty()
        };
        if self.types.unplaced(of).iter().any(has) {
            return Hit::Unclear;
        }
        if let Some(found) = self.unlisted(of, name, seen) {
            return found;
        }
        match self.hit_of_bases(of, name, depth, seen) {
            // What the type derefs to has methods too, and which type that is is
            // not read. What every value has (`clone`) is still its own.
            Hit::Nothing if self.derefs(of) && !SAME_VALUE.contains(&name) => Hit::Unclear,
            Hit::Nothing if self.shape(of) == Some(Shape::Part) => Hit::Unclear,
            hit => hit,
        }
    }

    /// The members `name` that a type has itself, in all its parts.
    fn own(&self, of: &'a SymbolRec, name: &str) -> Vec<(&'a SymbolRec, bool)> {
        let mut own: Vec<(&SymbolRec, bool)> = Vec::new();
        if self.resolver.ix.lang_name(&of.file_path) == lang::GO {
            let methods = self.types.of_go(folder_of(&of.file_path), &of.name, name, Want::Member);
            own.extend(methods.into_iter().map(|m| (m, true)));
            return own;
        }
        let mut parts = self.types.parts(of);
        // Rust takes a method of the type itself before the one of a trait.
        parts.sort_by_key(|(part, _)| is_trait_impl(part));
        let mut of_trait = false;
        for (part, sure) in parts {
            if is_trait_impl(part) && !of_trait {
                of_trait = true;
                if !own.is_empty() {
                    break;
                }
            }
            let member = format!("{}.{name}", part.qualified_name);
            let found = self.resolver.ix.in_scope(&part.file_path, &member);
            for m in found.into_iter().filter(|s| Want::Member.admits(&s.kind)) {
                // A class and an interface that are merged have one name.
                if !own.iter().any(|(o, _)| o.id == m.id) {
                    own.push((m, sure));
                }
            }
        }
        own
    }

    /// Rust: `impl Deref for Wrapper` gives a `Wrapper` the methods of another type,
    /// and its own `deref`.
    fn derefs(&self, of: &'a SymbolRec) -> bool {
        self.resolver.ix.lang_name(&of.file_path) == lang::RUST && !self.own(of, "deref").is_empty()
    }

    /// Go and Rust: an interface names its methods in its text alone, so that what is
    /// called is the method of what implements it. In Go nothing says
    /// that a type does, but that it has all of them. `seen` are the types that led
    /// here.
    fn unlisted(&self, of: &'a SymbolRec, name: &str, seen: &HashSet<&'a str>) -> Option<Hit<'a>> {
        let lang = self.resolver.ix.lang_name(&of.file_path);
        if of.kind != kind::INTERFACE || !matches!(lang, lang::GO | lang::RUST) {
            return None;
        }
        let methods = method_names(&of.body, lang);
        if !methods.contains(&name) {
            return names_others(of, lang).then_some(Hit::Unclear);
        }
        let Some(mut found) = self.implementations(of, name, seen) else {
            return Some(Hit::Unclear);
        };
        if found.is_empty() && lang == lang::GO {
            let has_all = |owner: &'a SymbolRec| {
                let folder = folder_of(&owner.file_path);
                let has = |m: &&str| !self.types.of_go(folder, &owner.name, m, Want::Member).is_empty();
                methods.iter().all(has)
            };
            let same_lang = |s: &&SymbolRec| !s.is_test && self.resolver.ix.lang_name(&s.file_path) == lang;
            let named = self.resolver.ix.named_iter(name, Want::Member).filter(same_lang);
            found = named
                .filter(|m| m.kind == kind::METHOD)
                .filter(|m| {
                    self.declared_owner(m)
                        .is_some_and(|owner| owner.kind != kind::INTERFACE && has_all(owner))
                })
                .collect();
        }
        Some(match found.as_slice() {
            [only] => Hit::One(only, false),
            [] => Hit::Nothing,
            _ => Hit::Several,
        })
    }

    /// The type of a method; for Go also when another file declares it.
    fn declared_owner(&self, method: &'a SymbolRec) -> Option<&'a SymbolRec> {
        self.owner_of(method).or_else(|| {
            let (owner, _) = self.types.inner_name(method)?.rsplit_once('.')?;
            let folder = folder_of(&method.file_path);
            self.types.of_go(folder, "", owner, Want::Type).first().copied()
        })
    }

    fn hit_of_bases(&self, of: &'a SymbolRec, name: &str, depth: u8, seen: &mut HashSet<&'a str>) -> Hit<'a> {
        if depth == 0 {
            return Hit::Nothing;
        }
        let mut found: Vec<(&'a SymbolRec, bool)> = Vec::new();
        let mut unclear = false;
        for base in self.bases_of(of) {
            match base {
                Meant::One(base, base_sure) => match self.hit(base, name, depth - 1, seen) {
                    Hit::One(m, _) if found.iter().any(|(f, _)| f.id == m.id) => {}
                    Hit::One(m, sure) => found.push((m, sure && base_sure)),
                    Hit::Several => return Hit::Several,
                    Hit::Nothing => {}
                    Hit::Unclear => unclear = true,
                },
                Meant::Outside => {}
                Meant::Several(_) | Meant::Unclear => unclear = true,
            }
        }
        // A method of a class comes before the one an interface only names.
        if found.len() > 1 {
            let of_class = |m: &SymbolRec| self.owner_of(m).is_none_or(|o| o.kind != kind::INTERFACE);
            if found.iter().any(|(m, _)| of_class(m)) {
                found.retain(|(m, _)| of_class(m));
            }
        }
        match found.as_slice() {
            [(only, sure)] => Hit::One(only, *sure && !unclear),
            [] if unclear => Hit::Unclear,
            [] => Hit::Nothing,
            _ => Hit::Several,
        }
    }

    /// The bases a type names: what it extends, implements or embeds.
    fn bases_of(&self, of: &'a SymbolRec) -> Vec<Meant<'a>> {
        if let Some(known) = self.based_on.borrow().get(of.id.as_str()) {
            return known.clone();
        }
        let mut found = Vec::new();
        for (part, _) in self.types.parts(of) {
            for base in self.stated.bases.get(part.id.as_str()).into_iter().flatten() {
                let written = if base.from.is_empty() {
                    plain(base.ty)
                } else {
                    base.from
                };
                found.push(self.types.named(part, &part.file_path, written));
            }
            if self.resolver.ix.lang_name(&part.file_path) == lang::GO {
                for written in self.stated.embedded.get(part.id.as_str()).into_iter().flatten() {
                    found.push(self.types.named(part, &part.file_path, written));
                }
            }
        }
        self.based_on.borrow_mut().insert(&of.id, found.clone());
        found
    }

    /// The type of the field `name` of a type or of a base of it.
    fn field(&self, of: &'a SymbolRec, name: &str, depth: u8) -> Option<(&'a SymbolRec, Said<'a>)> {
        self.field_of(of, name, depth, &mut HashMap::new())
    }

    /// `known`: what was found for a type with that much depth left. Many ways can lead to one.
    fn field_of(
        &self,
        of: &'a SymbolRec,
        name: &str,
        depth: u8,
        known: &mut HashMap<(&'a str, u8), Option<(&'a SymbolRec, Said<'a>)>>,
    ) -> Option<(&'a SymbolRec, Said<'a>)> {
        for (part, _) in self.types.parts(of) {
            if let Some(written) = self.stated.fields.get(&(part.id.as_str(), name)) {
                return written.map(|w| (part, w));
            }
        }
        if depth == 0 {
            return None;
        }
        let key = (of.id.as_str(), depth);
        if let Some(found) = known.get(&key) {
            return *found;
        }
        let mut found = None;
        for base in self.bases_of(of) {
            let Meant::One(base, _) = base else { continue };
            if let Some(hit) = self.field_of(base, name, depth - 1, known) {
                if found.is_some_and(|f| f != hit) {
                    found = None;
                    break;
                }
                found = Some(hit);
            }
        }
        known.insert(key, found);
        found
    }

    // -----------------------------------------------------------------------
    // From the first name to the last type
    // -----------------------------------------------------------------------

    fn value(&self, user: &'a SymbolRec, at: At, written: &Written, left: u8) -> Value<'a> {
        if left == 0 {
            return Value::Unwritten;
        }
        let (value, next) = match written.cast {
            Some(ty) => (self.of_type(user, at.file, ty), 0),
            None => self.first(user, at, written, left),
        };
        let value = match next.checked_sub(1).and_then(|last| written.steps.get(last)) {
            Some(step) => taken_out(value, step),
            None => value,
        };
        self.behind(at, value, written.steps.get(next..).unwrap_or_default(), left)
    }

    /// The value behind some more names.
    fn behind(&self, at: At, value: Value<'a>, steps: &[Step], left: u8) -> Value<'a> {
        let mut value = value;
        for step in steps {
            value = taken_out(self.step(at, value, step, left), step);
            if matches!(value, Value::Unwritten) {
                break;
            }
        }
        value
    }

    fn of_type(&self, user: &'a SymbolRec, file: &str, written: &str) -> Value<'a> {
        match self.types.named(user, file, written) {
            Meant::One(symbol, sure) => Value::Of(Type::plain(symbol, sure)),
            Meant::Several(found) => Value::Several(found),
            Meant::Outside => self.of_library(file, written.rsplit(['.', ':']).next().unwrap_or(written)),
            Meant::Unclear => Value::Unwritten,
        }
    }

    /// Something of a library, by the name of its type or of the function that gives it. What
    /// stands for an object of the repository is not known.
    fn of_library(&self, file: &str, name: &str) -> Value<'a> {
        match self.resolver.ix.lang(file) != Lang::Other && HANDS_ON.contains(&name) {
            true => Value::Unwritten,
            false => Value::Outside(name.to_string()),
        }
    }

    /// What a type stands for as a fact has it: a name, `name()` for what that
    /// returns, `Mutex<name>` for what is in something.
    fn of_fact(&self, user: &'a SymbolRec, at: At, said: Said<'a>, left: u8) -> Value<'a> {
        if let Some((around, ty)) = said.ty.trim_end_matches('>').rsplit_once('<') {
            let value = self.of_fact(user, at, Said { ty, ..said }, left);
            return in_wrapper(value, around);
        }
        if let Some(value) = self.of_own_name(at.file, said, left) {
            return value;
        }
        if !said.ty.contains('(') {
            let written = if said.from.is_empty() { said.ty } else { said.from };
            return self.not_made_by_another(self.of_type(user, at.file, written));
        }
        let Some(written) = Written::of(said.ty) else {
            return Value::Unwritten;
        };
        // This step counts as well: two files can give a constant to each other.
        let Some(left) = left.checked_sub(1) else {
            return Value::Unwritten;
        };
        // A fact names types, functions and packages. A variable that is called
        // like one of them (`store := store.Open()`) is not meant.
        let at = At { line: 0, ..at };
        let value = match written.steps.split_first() {
            // `((Shop) _).store`: a field of a type.
            _ if written.cast.is_some() && !said.from.is_empty() => {
                let of = self.of_type(user, at.file, said.from);
                self.behind(at, of, &written.steps, left)
            }
            Some((first, behind)) if !said.from.is_empty() && left > 0 => {
                let value = match first.is_call {
                    true => match self.types.rust_function(user, at.file, said.from) {
                        Some((found, sure)) => self.returned(found, None, sure, left),
                        None => Value::Unwritten,
                    },
                    false => self.of_type(user, at.file, said.from),
                };
                self.behind(at, value, behind, left)
            }
            _ => self.value(user, at, &written, left),
        };
        match self.not_made_by_another(value) {
            Value::Of(ty) if ty.wrapped != Wrapped::No => Value::Of(Type {
                wrapped: Wrapped::Maybe,
                ..ty
            }),
            found => found,
        }
    }

    /// A fact says `New` also for what `New()` gives.
    fn not_made_by_another(&self, value: Value<'a>) -> Value<'a> {
        match value {
            Value::Of(ty) if self.makes_another(ty.symbol) => Value::Unwritten,
            found => found,
        }
    }

    /// Python: `__new__` of a class can give an object of another one, unless it
    /// says that it gives the class itself.
    fn makes_another(&self, class: &'a SymbolRec) -> bool {
        if self.resolver.ix.lang_name(&class.file_path) != lang::PYTHON {
            return false;
        }
        match self.has(class, "__new__") {
            Hit::One(new, _) => {
                let gives = self.stated.returns.get(new.id.as_str()).copied().flatten();
                !gives.is_some_and(|(said, _)| is_itself(said.ty) || said.ty == class.name)
            }
            Hit::Several => true,
            Hit::Nothing | Hit::Unclear => false,
        }
    }

    /// What the first name of a receiver is, and the step behind it.
    fn first(&self, user: &'a SymbolRec, at: At, written: &Written, left: u8) -> (Value<'a>, usize) {
        let Some(first) = written.steps.first() else {
            return (Value::Unwritten, 0);
        };
        let ix = self.resolver.ix;
        let lang = ix.lang_name(at.file);
        let is_script = ix.lang(at.file) != Lang::Other;
        if is_itself(first.name) {
            // In a function inside of a method, `this` can be anything.
            let is_hidden = self.resolver.meanings.of(at, "this") == bound::VALUE;
            let own = self.own_type(user).filter(|_| !is_hidden);
            return (own.map_or(Value::Unwritten, |own| Value::Of(Type::plain(own, true))), 1);
        }
        if is_super(first.name, lang) {
            return (self.own_type(user).map_or(Value::Unwritten, Value::Bases), 1);
        }
        if let Some(label) = first.name.strip_prefix("this@") {
            return (self.labelled(user, label).unwrap_or(Value::Unwritten), 1);
        }
        if first.is_call {
            let asked = self.asked_for(user, at, written, left);
            return asked.unwrap_or_else(|| (self.called(user, at, first, left), 1));
        }
        if let Some(state) = self.state(at, written, left) {
            return (state, 2);
        }
        if let Some(typed) = self.stated.uses.get(&(at.user, first.name, at.line)) {
            let value = typed.map_or(Value::Unwritten, |said| self.of_fact(user, at, said, left));
            return (value, 1);
        }
        let meaning = self.resolver.meanings.of(at, first.name);
        if matches!(meaning, bound::VALUE | bound::NONE | bound::SEVERAL) {
            return (Value::Unwritten, 1);
        }
        // A field of a base class. The one of the class itself is a fact of the
        // call, so that a variable of that name is not taken for it.
        if has_implicit_this(self.resolver, at.file) {
            let field = self
                .own_type(user)
                .and_then(|own| self.field(own, first.name, BASES))
                .map(|(owner, said)| self.of_field(owner, said, left));
            if let Some(value) = field {
                return (value, 1);
            }
        }
        if is_script {
            if let Some(value) = self.of_import(at.file, first.name, left) {
                return (value, 1);
            }
        }
        if lang == lang::GO {
            return match self.types.go_package(at.file, first.name) {
                Some(Package::Outside) => (Value::Outside(String::new()), 1),
                Some(package) => match package.folder() {
                    Some((folder, sure)) => (Value::Package(folder, sure), 1),
                    None => (Value::Unwritten, 1),
                },
                None => (Value::Unwritten, 1),
            };
        }
        if lang == lang::RUST {
            // `crate::store::open(path)`, up to the call.
            let called = written.steps.iter().position(|s| s.is_call);
            let path = called.and_then(|n| Some((n, written.steps.get(n)?)));
            if let Some((n, step)) = path.filter(|(_, step)| is_rust_function(step.path)) {
                let path = self.with_use(at, step.path);
                if let Some((found, sure)) = self.types.rust_function(user, at.file, &path) {
                    return (self.returned(found, None, sure, left), n + 1);
                }
            }
        }
        self.class(user, at, written)
    }

    /// A receiver that starts with the name of a class: `Owner`, `model::Owner`,
    /// `shop.model.Owner`.
    fn class(&self, user: &'a SymbolRec, at: At, written: &Written) -> (Value<'a>, usize) {
        let names = written.steps.iter().take_while(|s| !s.is_call);
        let is_class = |name: &str| name.starts_with(char::is_uppercase);
        for (n, step) in names.enumerate().take(6) {
            if !is_class(step.name) {
                continue;
            }
            let script = self.resolver.ix.lang(at.file) != Lang::Other;
            let path = match self.resolver.ix.lang_name(at.file) {
                lang::RUST => self.with_use(at, step.path),
                _ => Cow::Borrowed(step.path),
            };
            return match self.types.named(user, at.file, &path) {
                // An import of something that is no class, and a class elsewhere.
                Meant::One(_, false) if script => (Value::Unwritten, n + 1),
                Meant::One(symbol, sure) => (Value::Of(Type::plain(symbol, sure)), n + 1),
                Meant::Several(found) => (Value::Several(found), n + 1),
                // The name may be that of a constant or of a property.
                Meant::Outside if self.types.imports_by_name(at.file, step.path) => {
                    (Value::Outside(step.name.to_string()), n + 1)
                }
                // `Path::new(text)` behind a `use std::path::Path;`
                Meant::Outside if is_rust_type(step.name) && self.types.is_of_library(user, &path) => {
                    (Value::Outside(step.name.to_string()), n + 1)
                }
                Meant::Outside | Meant::Unclear => (Value::Unwritten, n + 1),
            };
        }
        (Value::Unwritten, 1)
    }

    /// What `name()` at the start of a receiver gives: the result of a function,
    /// or an object of a class.
    fn called(&self, user: &'a SymbolRec, at: At, step: &Step, left: u8) -> Value<'a> {
        let resolver = self.resolver;
        if resolver.meanings.of(at, step.name) == bound::VALUE {
            return self.given_by_variable(user, at, step.name, left);
        }
        let is_script = resolver.ix.lang(at.file) != Lang::Other;
        if is_script && resolver.imports.is_of_library(at.file, step.name) {
            return self.of_library(at.file, step.name);
        }
        // Where `OrderId` of `OrderId(7)` is imported from is said for the line of the
        // method that is called on it.
        if resolver.ix.lang_name(at.file) == lang::RUST && step.name.starts_with(char::is_uppercase) {
            if let Some(Some(said)) = self.stated.uses.get(&(at.user, step.name, at.line)).copied() {
                return self.of_fact(user, at, said, left);
            }
        }
        if has_implicit_this(resolver, at.file) {
            // The method of a class further out is called the same way.
            let mut around = self.own_type(user);
            while let Some(own) = around {
                if let Hit::One(found, sure) = self.has(own, step.name) {
                    return self.returned(found, Some(own), sure, left);
                }
                around = self.owner_of(own);
            }
        }
        let near = match resolver.ix.lang_name(at.file) {
            lang::RUST => match self.of_rust_name(user, at, step.name) {
                Member::Is(found, prov, _) => Some((found, prov)),
                // `take(&mut self.store)` gives what it is given.
                Member::Outside | Member::Several => return Value::Unwritten,
                Member::Unwritten => None,
            },
            lang::JAVA | lang::KOTLIN | lang::CSHARP => {
                resolver
                    .bare(at, step.name, Want::Callable)
                    .or_else(|| match self.imported(user, at, step.name) {
                        Member::Is(found, prov, _) => Some((found, prov)),
                        _ => None,
                    })
            }
            _ => resolver.bare(at, step.name, Want::Callable),
        };
        let found = match near {
            Some((found, prov)) => Some((found, prov.method == argus_core::method::STATIC)),
            None if resolver.ix.lang_name(at.file) == lang::GO => {
                match self
                    .types
                    .of_go(folder_of(at.file), "", step.name, Want::Callable)
                    .as_slice()
                {
                    [only] => Some((*only, true)),
                    _ => None,
                }
            }
            None => None,
        };
        if let Some((found, sure)) = found {
            return self.asked(at, found, step, sure, left);
        }
        let ty = match step.name.starts_with(char::is_uppercase) {
            true => self.of_type(user, at.file, step.name),
            false => Value::Unwritten,
        };
        if !matches!(ty, Value::Outside(_) | Value::Unwritten) {
            return ty;
        }
        match resolver.anywhere(user, at, ("", step.name), Want::Callable, Prov::INFERRED_BARE) {
            Found::Symbol(found, _) => self.returned(found, None, false, left),
            // No function of the repository: a class of a library.
            Found::External if is_script || self.types.knows_packages(at.file) => ty,
            _ => Value::Unwritten,
        }
    }

    /// What the call of a function gives: the type it returns, in what that is in, or
    /// the class itself when it is one.
    fn returned(&self, function: &'a SymbolRec, on: Option<&'a SymbolRec>, sure: bool, left: u8) -> Value<'a> {
        if Want::Type.admits(&function.kind) {
            return match self.makes_another(function) {
                true => Value::Unwritten,
                false => Value::Of(Type::plain(function, sure)),
            };
        }
        let Some(Some((written, around))) = self.stated.returns.get(function.id.as_str()).copied() else {
            return Value::Unwritten;
        };
        let itself = on.or_else(|| self.owner_of(function));
        let value = match (is_itself(written.ty), itself) {
            (true, Some(symbol)) => Value::Of(Type::plain(symbol, true)),
            (true, None) => Value::Unwritten,
            (false, _) => {
                let at = At {
                    user: &function.id,
                    file: &function.file_path,
                    line: function.start_line,
                };
                self.of_fact(function, at, written, left)
            }
        };
        let value = match value {
            // `return useContext(Cart)`: what a library hands on can be of the repository.
            Value::Outside(_) if written.ty.contains('(') => Value::Unwritten,
            value => value,
        };
        // The error beside a value of Go is not around it.
        let value = match around {
            "" | "error" => value,
            around => in_wrapper(value, around.trim_end_matches('>')),
        };
        value.on_way(sure)
    }

    fn of_field(&self, owner: &'a SymbolRec, said: Said<'a>, left: u8) -> Value<'a> {
        let at = At {
            user: &owner.id,
            file: &owner.file_path,
            line: owner.start_line,
        };
        self.of_fact(owner, at, said, left)
    }

    /// The value behind one more name.
    fn step(&self, at: At, value: Value<'a>, step: &Step, left: u8) -> Value<'a> {
        let ix = self.resolver.ix;
        match value {
            Value::Of(ty) => self.step_on(at, ty, step, left),
            Value::Bases(of) => match step.is_call {
                true => match self.hit_of_bases(of, step.name, BASES, &mut HashSet::new()) {
                    Hit::One(found, sure) => self.returned(found, Some(of), sure, left),
                    _ => Value::Unwritten,
                },
                false => match self.field(of, step.name, BASES) {
                    Some((owner, said)) => self.of_field(owner, said, left),
                    None => Value::Unwritten,
                },
            },
            Value::Module(file, sure) => {
                let imports = self.resolver.imports;
                let is_sure = |prov: Prov| sure && prov == Prov::IMPORTED;
                if let Some((found, prov)) = imports.exported(ix, file, step.name, step.name, Want::Type) {
                    return self.returned(found, None, is_sure(prov), left);
                }
                if step.is_call {
                    let found = imports.exported(ix, file, step.name, step.name, Want::Callable);
                    return match found.or_else(|| self.resolver.whole(file, step.name, Want::Callable)) {
                        Some((found, prov)) => self.asked(at, found, step, is_sure(prov), left),
                        None => Value::Unwritten,
                    };
                }
                match imports.module_path(ix, file, step.name) {
                    Some(Slot::One((file, prov))) => return Value::Module(file, is_sure(prov)),
                    Some(Slot::Ambiguous) => return Value::Unwritten,
                    None => {}
                }
                if let Some(value) = self.of_module(file, step.name, sure, left) {
                    return value;
                }
                match self.whole(file, sure, left) {
                    Some(value) => self.step(at, value, step, left),
                    None => Value::Unwritten,
                }
            }
            Value::Object(object) => self.step_in(at, object, step, left),
            Value::Package(folder, sure) => {
                let want = if step.is_call { Want::Callable } else { Want::Type };
                match self.types.in_go_package(folder, step.name, want).as_slice() {
                    [only] => self.returned(only, None, sure, left),
                    _ => Value::Unwritten,
                }
            }
            Value::Builder(made) if step.name == "build" => Value::Of(made),
            Value::Builder(_) => value,
            // `redis.Client()`: a class of a module that is not here.
            Value::Outside(_) if ix.lang(at.file) != Lang::Other && step.name.starts_with(char::is_uppercase) => {
                Value::Outside(step.name.to_string())
            }
            // What a library has is not read.
            Value::Several(_) | Value::Outside(_) | Value::Unwritten => Value::Unwritten,
        }
    }

    fn step_on(&self, at: At, ty: Type<'a>, step: &Step, left: u8) -> Value<'a> {
        let itself = Value::Of(Type {
            wrapped: Wrapped::No,
            ..ty
        });
        if let Wrapped::In(_) = ty.wrapped {
            let left = ty.wrapped.behind(step.name, step.is_call);
            return left.map_or(Value::Unwritten, |wrapped| Value::Of(Type { wrapped, ..ty }));
        }
        // `Outer.this`
        if !step.is_call && step.name == "this" {
            return itself;
        }
        let and_sure = |value: Value<'a>, sure: bool| match value {
            Value::Of(found) => Value::Of(Type {
                sure: found.sure && ty.sure && sure,
                ..found
            }),
            found => found,
        };
        if !step.is_call {
            if let Some((owner, said)) = self.field(ty.symbol, step.name, BASES) {
                return and_sure(self.of_field(owner, said, left), true);
            }
        }
        match self.has(ty.symbol, step.name) {
            Hit::One(found, sure) => return and_sure(self.returned(found, Some(ty.symbol), sure, left), true),
            Hit::Several | Hit::Unclear => return Value::Unwritten,
            Hit::Nothing => {}
        }
        // What is generated or read in another way than it is written: Lombok's
        // getter of a field, the component of a record, a getter that Kotlin reads
        // like a field.
        if self.resolver.ix.family(&ty.symbol.file_path) == "jvm" {
            if step.is_call && BUILDERS.contains(&step.name) {
                return Value::Builder(ty);
            }
            if step.is_call {
                let field = getter_of(step.name).unwrap_or(step.name.to_string());
                if let Some((owner, said)) = self.field(ty.symbol, &field, BASES) {
                    return and_sure(self.of_field(owner, said, left), true);
                }
            } else if let Hit::One(found, sure) = self.has(ty.symbol, &getter(step.name)) {
                return and_sure(self.returned(found, Some(ty.symbol), sure, left), true);
            }
        }
        let is_rust = self.resolver.ix.lang_name(at.file) == lang::RUST;
        // `store.lock().await`: whether a lock is waited for is not in its type.
        let same = is_rust && (step.name == "await" || (step.is_call && SAME_VALUE.contains(&step.name)));
        if same || (ty.wrapped == Wrapped::Maybe && TAKES_OUT.contains(&step.name)) {
            return itself;
        }
        if step.is_call {
            return Value::Unwritten;
        }
        match self.types.nested(Meant::One(ty.symbol, ty.sure), step.name) {
            Meant::One(symbol, sure) => Value::Of(Type::plain(symbol, sure)),
            // `Kind.DEBUG`: a value of an enum that has no field of that name.
            _ if ty.symbol.kind == kind::ENUM && step.name.starts_with(char::is_uppercase) => itself,
            _ => Value::Unwritten,
        }
    }

    /// The type whose members `self` and `this` name in the code of a symbol.
    fn own_type(&self, user: &'a SymbolRec) -> Option<&'a SymbolRec> {
        let ix = self.resolver.ix;
        let file = user.file_path.as_str();
        let type_at = |scope: &str| {
            ix.in_scope(file, scope)
                .into_iter()
                .find(|s| Want::Type.admits(&s.kind))
        };
        if ix.lang(file) != Lang::Other {
            // A function inside a method sees the `self` of the method.
            if Want::Type.admits(&user.kind) {
                return Some(user);
            }
            let mut scope = user.qualified_name.as_str();
            while let Some((outer, _)) = scope.rsplit_once('.') {
                if let Some(found) = type_at(outer) {
                    return Some(found);
                }
                scope = outer;
            }
            return None;
        }
        let scope = self.resolver.scope_of(user, false)?;
        type_at(&scope).or_else(|| {
            // Kotlin: `fun Order.label()` is a function of an `Order` that is elsewhere.
            if ix.lang_name(file) == lang::KOTLIN {
                return match self.types.named(user, file, extended(user, lang::KOTLIN)?) {
                    Meant::One(ty, true) => Some(ty),
                    _ => None,
                };
            }
            // Go: the type is declared in another file of the package.
            let name = scope.rsplit('.').next().unwrap_or(&scope);
            let found = self.types.of_go(folder_of(file), "", name, Want::Type);
            match found.as_slice() {
                [only] if ix.lang_name(file) == lang::GO => Some(*only),
                _ => None,
            }
        })
    }
}

/// Notes what a fact says, and that it is not known when another says otherwise.
fn once<K: std::hash::Hash + Eq, V: PartialEq>(map: &mut HashMap<K, Option<V>>, key: K, value: V) {
    map.entry(key)
        .and_modify(|seen| {
            if seen.as_ref() != Some(&value) {
                *seen = None;
            }
        })
        .or_insert(Some(value));
}

/// A value that is in something else: `Mutex` around `Option<Store>`.
fn in_wrapper<'a>(value: Value<'a>, around: &'a str) -> Value<'a> {
    match value {
        Value::Of(ty) => Value::Of(Type {
            wrapped: Wrapped::In(around),
            ..ty
        }),
        found => found,
    }
}

/// `store.find(id)?` and `(await store.later())`: one wrapper less than the call gives.
fn taken_out<'a>(value: Value<'a>, step: &Step) -> Value<'a> {
    match value {
        Value::Of(ty) if step.is_taken_out => match ty.wrapped {
            Wrapped::In(around) => Value::Of(Type {
                wrapped: Wrapped::inner(around),
                ..ty
            }),
            _ => Value::Of(ty),
        },
        found => found,
    }
}

fn is_itself(name: &str) -> bool {
    ITSELF.contains(&name) || name == "Self"
}

/// `super` of Rust is the module above, and no base.
fn is_super(name: &str, lang: &str) -> bool {
    (name == "super" && lang != lang::RUST)
        || (name == "base" && lang == lang::CSHARP)
        || (name == "parent" && lang == lang::PHP)
}

/// A base without its type arguments.
fn plain(written: &str) -> &str {
    written.split(['<', '[', '(']).next().unwrap_or(written).trim()
}

/// The field that `getOwner` and `isActive` read.
fn getter_of(method: &str) -> Option<String> {
    let name = method.strip_prefix("get").or_else(|| method.strip_prefix("is"))?;
    let first = name.chars().next().filter(|c| c.is_uppercase())?;
    Some(first.to_lowercase().chain(name.chars().skip(1)).collect())
}

/// The method that reads a field: `getOwner`.
fn getter(field: &str) -> String {
    let first = field.chars().take(1).flat_map(char::to_uppercase);
    "get".chars().chain(first).chain(field.chars().skip(1)).collect()
}

/// What type a function adds a member to, when it adds one: `Owner` of
/// `fun Owner.label()` and of `Label(this Owner owner)`.
pub(crate) fn extended<'a>(s: &'a SymbolRec, lang: &str) -> Option<&'a str> {
    let name_of = |written: &'a str| written.trim().trim_end_matches('?').rsplit('.').next();
    if lang == lang::CSHARP {
        let (_, behind) = s.signature.split_once("(this ")?;
        return name_of(plain(behind.split([' ', ',', ')']).next()?));
    }
    let (_, behind) = s.signature.split_once("fun ")?;
    let before = behind.split('(').next()?.trim_end().strip_suffix(s.name.as_str())?;
    let ty = before.trim_end().strip_suffix('.')?;
    // `fun <T> List<T>.second()`
    let ty = ty
        .strip_prefix('<')
        .map_or(ty, |t| t.split_once("> ").map_or(t, |(_, t)| t));
    name_of(plain(ty))
}

/// A class that cannot be made itself: `abstract class Store`.
fn is_abstract(class: &SymbolRec) -> bool {
    class.signature.split_whitespace().any(|word| word == "abstract")
}

/// `Path`, and neither `T`, which any type can be, nor the constant `LIMITS`.
fn is_rust_type(name: &str) -> bool {
    name.starts_with(char::is_uppercase) && name.contains(char::is_lowercase)
}

/// `store::open` and not `Store::open`.
fn is_rust_function(path: &str) -> bool {
    path.contains("::") && !path.contains(char::is_uppercase)
}

/// Whether an interface has more methods than its text names: those of another one
/// that it names, or of a part of the text that was cut off.
fn names_others(interface: &SymbolRec, lang: &str) -> bool {
    let body = interface.body.trim_end();
    let is_name = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '*');
    let is_embedded = |line: &str| !line.is_empty() && line.chars().all(is_name);
    let others = match lang {
        lang::RUST => body.split('{').next().is_some_and(|head| head.contains(':')),
        _ => body.lines().skip(1).any(|line| is_embedded(line.trim())),
    };
    others || !body.ends_with('}')
}

/// The methods that the text of an interface names.
fn method_names<'a>(body: &'a str, lang: &str) -> Vec<&'a str> {
    let inner = body.split_once('{').map_or("", |(_, inner)| inner);
    let lines = inner.lines().map(str::trim).filter(|l| !l.starts_with("//"));
    let names = lines.filter_map(|line| {
        let line = match lang {
            lang::RUST => {
                let at = line.find("fn ")?;
                &line[at + 3..]
            }
            _ => line,
        };
        let end = line.find(|c: char| !c.is_alphanumeric() && c != '_')?;
        let called = line[end..].starts_with('(') || (lang == lang::RUST && line[end..].starts_with('<'));
        (called && end > 0).then_some(&line[..end])
    });
    names.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_of_the_methods_of_an_interface_are_read_from_its_text() {
        let go =
            "type Store interface {\n\t// Load it.\n\tLoad(id int) (*Order, error)\n\tio.Closer\n\tSave(o *Order)\n}";
        assert_eq!(method_names(go, lang::GO), ["Load", "Save"]);
        let rust = "pub trait Store {\n    /// fn old()\n    fn load(&self) -> Order;\n    async fn save<T>(&self);\n}";
        assert_eq!(method_names(rust, lang::RUST), ["load", "save"]);
    }

    #[test]
    fn a_getter_and_its_field() {
        assert_eq!(getter_of("getOwner").as_deref(), Some("owner"));
        assert_eq!(getter_of("isActive").as_deref(), Some("active"));
        assert_eq!(getter_of("getaway"), None);
        assert_eq!(getter("owner"), "getOwner");
    }

    #[test]
    fn an_extension_says_what_it_extends() {
        let symbol = |name: &str, signature: &str| SymbolRec {
            name: name.into(),
            signature: signature.into(),
            ..SymbolRec::default()
        };
        for (lang, name, signature, want) in [
            (lang::KOTLIN, "label", "fun Owner.label(): String", Some("Owner")),
            (
                lang::KOTLIN,
                "second",
                "private fun <T> List<T>.second(): T",
                Some("List"),
            ),
            (lang::KOTLIN, "label", "fun shop.Owner?.label()", Some("Owner")),
            (lang::KOTLIN, "label", "fun label(owner: Owner)", None),
            (
                lang::CSHARP,
                "Label",
                "public static string Label(this Owner owner)",
                Some("Owner"),
            ),
            (lang::CSHARP, "Label", "public static string Label(Owner owner)", None),
        ] {
            let symbol = symbol(name, signature);
            assert_eq!(extended(&symbol, lang), want, "{signature}");
        }
    }
}
