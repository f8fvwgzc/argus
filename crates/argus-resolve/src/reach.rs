//! What a name cannot mean, before it is matched by the name alone.
//!
//! A match by name asks which symbol of the repository is called `name`. Often
//! the source already says that none is meant, though it does not say what is:
//! `os.getenv()` after `import os` is a function of `os`, `new Map()` in
//! JavaScript is the built-in, and `div().relative()` in Rust calls a method,
//! not the function `relative`. Every rule here follows from how the language
//! finds a name; none looks at how likely a target is.

use crate::calls::names_owner;
use crate::lookup::{At, Resolver};
use crate::symbols::{Lang, Want};
use argus_core::{bound, kind, lang, method, SymbolRec};

/// Objects every JavaScript module has without importing them, and the names
/// they go by. Without those that code also uses for its own (`document`, `history`).
const SCRIPT_GLOBALS: &[&str] = &[
    "AbortController",
    "Array",
    "ArrayBuffer",
    "BigInt",
    "Blob",
    "Boolean",
    "Buffer",
    "Date",
    "Error",
    "FormData",
    "Headers",
    "Intl",
    "JSON",
    "Map",
    "Math",
    "Number",
    "Object",
    "Promise",
    "Proxy",
    "Reflect",
    "RegExp",
    "Request",
    "Response",
    "Set",
    "String",
    "Symbol",
    "TextDecoder",
    "TextEncoder",
    "URL",
    "URLSearchParams",
    "Uint8Array",
    "WeakMap",
    "WeakSet",
    "console",
    "fetch",
    "globalThis",
    "localStorage",
    "navigator",
    "sessionStorage",
    "structuredClone",
    "window",
];

/// True for the name of an object that every module of JavaScript has without an import, and
/// that is not a word which code uses for its own as well.
pub fn is_of_javascript(name: &str) -> bool {
    SCRIPT_GLOBALS.contains(&name)
}

/// More of them, whose names code also uses for its own: only where the module says that
/// it neither declares nor imports the name.
const SCRIPT_SURROUNDINGS: [&str; 12] = [
    "Atomics",
    "CSS",
    "Notification",
    "caches",
    "crypto",
    "customElements",
    "document",
    "history",
    "indexedDB",
    "location",
    "performance",
    "process",
];

/// Objects that the packages around Vue give to every component.
const OF_VUE: [&str; 4] = ["$i18n", "$route", "$router", "$store"];

impl<'a> Resolver<'_, 'a> {
    /// True when `name`, written at `at` behind `receiver` ("" for a bare
    /// name), is no symbol of the repository.
    ///
    /// * It comes from a module outside the repository (`os.getenv`, and `which`
    ///   after `from shutil import which`).
    /// * It is a built-in object of JavaScript, or a member of one.
    /// * It is a member of what a framework gives to a component (`Astro.redirect`).
    /// * It is a member of the standard library of Rust, by its path.
    /// * It is behind a package of Go that is none of the repository ([`crate::go`]).
    ///
    /// A bare name that a file neither defines nor imports is not one of them.
    /// It is a local variable, but as often as not one that holds the function
    /// it is named like (`helper = util.helper` in Python, `const { readFlag } =
    /// load("lib")` in JavaScript, a callback passed as `on_save=on_save`).
    pub fn leaves_repository(&self, at: At, receiver: &str, name: &str) -> bool {
        let file = at.file;
        let written = if receiver.is_empty() { name } else { receiver };
        match self.ix.lang(file) {
            Lang::Other => match self.ix.lang_name(file) {
                lang::RUST => self.is_rust_std(receiver, name),
                lang::GO => self.leaves_by_go_package(at, receiver, name),
                _ => false,
            },
            _ if self.imports.is_outside(file, self.local(at, written)) => true,
            Lang::Python => false,
            Lang::Script if self.is_of_framework(file, receiver) => true,
            Lang::Script => {
                let is_built_in = is_of_javascript(written)
                    || SCRIPT_SURROUNDINGS.contains(&receiver)
                        && self.imports.is_global(file, receiver)
                        && self.meanings.of(at, receiver) != bound::VALUE;
                is_built_in && !self.imports.binds(file, written) && !self.ix.defines(file, written)
            }
        }
    }

    /// True for an object that a component has from its framework. What the project puts
    /// into one (`Astro.locals.users`, `$refs.form`) can have any function of the project.
    fn is_of_framework(&self, file: &str, receiver: &str) -> bool {
        match self.ix.lang_name(file) {
            lang::ASTRO => {
                let mut parts = receiver.split('.');
                parts.next() == Some("Astro") && !matches!(parts.next(), Some("locals" | "props"))
            }
            lang::VUE => OF_VUE.contains(&receiver.strip_prefix("this.").unwrap_or(receiver)),
            _ => false,
        }
    }

    /// Whether a symbol can be the global of its name: only what a plain script declares
    /// at its top. `new DataView(bytes)` in a module that does not import a `DataView` is
    /// the one of the language, also beside a component that is called so.
    pub fn can_be_global(&self, s: &SymbolRec) -> bool {
        let is_module = self.imports.is_module(&s.file_path) || self.imports.is_module_of_project(&s.file_path);
        !is_module && self.ix.is_at_top(s)
    }

    /// True for something that a class of the repository holds, when the source says that
    /// the first name of the receiver is that class: `Order.objects` of Django.
    pub fn is_in_class(&self, at: At, receiver: &str) -> bool {
        let first = receiver.split_once('.').map_or("", |(first, _)| first);
        !first.is_empty()
            && self.ix.lang(at.file) != Lang::Other
            && self
                .bare(at, first, Want::Class)
                .is_some_and(|(_, prov)| prov.method == method::STATIC)
    }

    /// True for a function that stands directly in its module. It is no member of anything
    /// but the module.
    pub fn stands_alone(&self, s: &SymbolRec) -> bool {
        s.kind == kind::FUNCTION && self.ix.is_at_top(s)
    }

    /// A path into the crates that come with the compiler: `std::thread`. A module
    /// of the repository can be called `core`, and is then the one that is meant.
    /// Not for what a call returns (`std::env::args().own_method()`).
    fn is_rust_std(&self, receiver: &str, name: &str) -> bool {
        // The one function that every module of Rust knows without a `use`.
        if receiver.is_empty() {
            return name == "drop";
        }
        let path = receiver.trim_start_matches("::");
        let plain = path.chars().all(|c| c.is_alphanumeric() || c == '_' || c == ':');
        plain
            && match path.split_once("::") {
                Some(("std", _)) => true,
                Some((root @ ("core" | "alloc"), _)) => !self.imports.may_be_module(root),
                _ => false,
            }
    }

    /// True for a method that is called like a trait which the module of the code brings in
    /// from a library: `use anyhow::Context;` is there for `.context("open")`, and a method
    /// `context` of the repository needs no `use`.
    pub fn is_of_library_trait(&self, user: &SymbolRec, file: &str, receiver: &str, name: &str) -> bool {
        let is_plain = receiver.chars().all(|c| c.is_alphanumeric() || c == '_' || c == ':');
        let is_path = is_plain && (receiver.contains("::") || receiver.starts_with(char::is_uppercase));
        !receiver.is_empty()
            && !is_path
            && self.ix.lang_name(file) == lang::RUST
            && self.types.brings_in_trait_for(user, name)
    }

    /// True when `receiver.name()` in `file` cannot be a call of `target`.
    ///
    /// JavaScript: what a file exports by default has no name of its own, so
    /// `text("label").default("none")` is a method of something else.
    ///
    /// Rust and Go: a method call on a value (`div().relative()`) never reaches
    /// a free function. Rust: `Money::parse()` is a member of `Money`, so it is
    /// neither a free function nor a method another type defines, unless one of
    /// the two is an alias or a trait. `store::open()` is no method but one of a type
    /// that is written so (`u64::open()`). The call site keeps the sign between receiver
    /// and name only behind one small name, so `Money::parse()` and
    /// `Kind::Debug.parse()` are told apart by how the parts are written.
    pub fn cannot_be(&self, file: &str, receiver: &str, target: &SymbolRec) -> bool {
        if target.name == "default" && self.ix.lang(file) == Lang::Script {
            return !receiver.is_empty();
        }
        let rust = self.ix.lang_name(file) == lang::RUST;
        if !rust && self.ix.lang_name(file) != lang::GO {
            return false;
        }
        let free = target.kind == kind::FUNCTION && !takes_self(target);
        if receiver.contains(['(', '[', '?', '.', '"', '}']) {
            return free && !receiver.contains("::<");
        }
        if self.is_module(file, receiver) {
            return target.kind == kind::METHOD && !names_owner(self, receiver, target);
        }
        let upper = |part: &str| part.chars().next().is_some_and(char::is_uppercase);
        // `store.open()`, which is no `store::open()`.
        if rust && !receiver.is_empty() && !upper(receiver) && !receiver.contains("::") {
            return free;
        }
        let mut parts = receiver.rsplit("::");
        let written = parts.next().unwrap_or(receiver);
        if !rust || !upper(written) {
            return false;
        }
        if target.kind == kind::FUNCTION {
            return free && !is_type_parameter(written);
        }
        // `Kind::Debug.label()` is a call on a variant: a method of `Kind`.
        let owners: Vec<&str> = std::iter::once(written)
            .chain(parts.next().filter(|p| upper(p)))
            .collect();
        // The type of a constant (`LIMITS.allow()`) is not written.
        let constant = written.len() > 1 && !written.contains(char::is_lowercase);
        if constant || owners.iter().any(|o| is_type_parameter(o)) {
            return false;
        }
        let Some((scope, _)) = target.qualified_name.rsplit_once('.') else {
            return false;
        };
        let is_trait = |s: &&SymbolRec| s.kind == kind::INTERFACE;
        if self.ix.in_scope(&target.file_path, scope).iter().any(is_trait) {
            return false;
        }
        let owner = scope.rsplit('.').next().unwrap_or(scope);
        !owners.iter().any(|o| {
            // `use api::Client as ApiClient` is not read, but a name like that tells.
            let renamed = o.ends_with(owner) || owner.ends_with(o);
            let indirect = |s: &SymbolRec| s.kind == kind::INTERFACE || s.kind == kind::TYPE;
            renamed || self.ix.named_iter(o, Want::Any).any(indirect)
        })
    }
}

/// True for a Rust function with a `self` parameter. The methods of an `impl` for
/// something without a name (`impl KeyListExt for [Key]`) are functions of the
/// file for the indexer, and are called on a value like any method.
pub(crate) fn takes_self(target: &SymbolRec) -> bool {
    // Every `(` is looked at: `fn f<F: Fn(u8)>(self)` has one before the parameters.
    target.signature.split('(').skip(1).any(|after| {
        let first = after.split([',', ')', ':']).next().unwrap_or("");
        first.split_whitespace().last().map(|w| w.trim_start_matches('&')) == Some("self")
    })
}

/// `Self`, or one letter: any type that has the member.
fn is_type_parameter(name: &str) -> bool {
    name == "Self" || name.len() < 2
}
