//! Functions that the code of another file cannot call by their names.
//!
//! What a language does not let through is no candidate for a match by name, however alone
//! it is with that name: a function in another one, a function that a module of TypeScript
//! does not export ([`fact::KEPT`]), a `private` member of Java, a small letter in Go, and
//! in Rust what is not `pub` for the module of the code or stands in a crate that its own
//! does not need.

use crate::lookup::{At, Resolver};
use crate::reach::takes_self;
use crate::symbols::Index;
use crate::written::folder_of;
use argus_core::{fact, kept, kind, lang, FactSite, SymbolRec};
use std::collections::HashMap;

/// So many symbols of one name are looked at. When none of the first can be meant, one of
/// the others can.
const MOST_NAMESAKES: usize = 40;

/// What the files say of their own functions.
pub(crate) struct Kept<'a> {
    /// File -> the names in it without that of the file, and why they are kept: one of
    /// [`argus_core::kept`].
    files: HashMap<&'a str, HashMap<&'a str, &'a str>>,
}

impl<'a> Kept<'a> {
    pub fn new(facts: &'a [FactSite]) -> Kept<'a> {
        let mut files: HashMap<&str, HashMap<&str, &str>> = HashMap::new();
        for f in facts.iter().filter(|f| f.kind == fact::KEPT) {
            let names = f.target.lines().map(|name| (name, f.key.as_str()));
            files.entry(&f.file_path).or_default().extend(names);
        }
        Kept { files }
    }

    /// Why a function is kept, "" for one that is not.
    fn why(&self, ix: &Index<'a>, s: &SymbolRec) -> &'a str {
        let known = || {
            let module = &ix.module_of(&s.file_path)?.qualified_name;
            let name = s.qualified_name.strip_prefix(module.as_str())?.strip_prefix('.')?;
            self.files.get(s.file_path.as_str())?.get(name).copied()
        };
        known().unwrap_or("")
    }
}

impl<'a> Resolver<'_, 'a> {
    /// Whether all of these are out of the reach of a call `receiver.name()`.
    pub fn are_out_of_reach(
        &self,
        user: &SymbolRec,
        at: At,
        receiver: &str,
        mut namesakes: impl Iterator<Item = &'a SymbolRec>,
    ) -> bool {
        let mut first = namesakes.by_ref().take(MOST_NAMESAKES);
        first.all(|s| self.is_out_of_reach(user, at, receiver, s)) && namesakes.next().is_none()
    }

    /// Whether the code of `user` cannot call `s` by its name, as the file of `s` says it.
    fn is_out_of_reach(&self, user: &SymbolRec, at: At, receiver: &str, s: &'a SymbolRec) -> bool {
        let is_callable = matches!(s.kind.as_str(), kind::FUNCTION | kind::METHOD);
        if s.file_path == at.file || !is_callable {
            return false;
        }
        match self.ix.lang_name(&s.file_path) {
            lang::RUST => self.is_closed_in_rust(user, s),
            lang::GO => s.name.starts_with(char::is_lowercase) && folder_of(&s.file_path) != folder_of(at.file),
            lang::JAVA | lang::KOTLIN | lang::SCALA | lang::SWIFT => is_private(s),
            // The other half of a partial class.
            lang::CSHARP => is_private(s) && class_of(user) != class_of(s),
            _ => match self.kept.why(self.ix, s) {
                kept::INSIDE => true,
                // `const load = makeLoad()` gives it a name of its own.
                kept::RETURNED => !receiver.is_empty(),
                _ => false,
            },
        }
    }

    fn is_closed_in_rust(&self, user: &SymbolRec, s: &'a SymbolRec) -> bool {
        let is_given = s.signature.starts_with("pub");
        let is_open = match s.kind.as_str() {
            // A macro has rules of its own.
            _ if s.signature.starts_with("macro_rules!") => true,
            // In another function.
            kind::FUNCTION if !self.types.is_in_rust_module(s) => return true,
            // `impl KeyListExt for [Key]`, which has no name.
            kind::FUNCTION => !is_given && takes_self(s),
            // The methods of a trait are for everybody who has the trait.
            _ => !is_given && self.kept.why(self.ix, s) != kept::PRIVATE,
        };
        !is_open && !self.types.is_open_in_rust(user, s)
    }
}

/// `private static long rounded(long cents)`
fn is_private(s: &SymbolRec) -> bool {
    let before = s.signature.split(['(', '=', '{']).next().unwrap_or("");
    before
        .split_whitespace()
        .any(|word| matches!(word, "private" | "fileprivate"))
}

/// The name of the class that something stands in.
fn class_of(s: &SymbolRec) -> Option<&str> {
    let (scope, _) = s.qualified_name.rsplit_once('.')?;
    scope.rsplit('.').next()
}
