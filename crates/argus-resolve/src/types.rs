//! Which type of the repository a written name means, by the rules of the
//! language it is written in: what is around it, the imports of its file, its
//! package or namespace.
//!
//! What an import of Java, Kotlin, C#, Go or Rust says is told by its
//! [`ImportSite`](argus_core::ImportSite); without any, the name alone is left,
//! and one type of that name in the whole repository is a guess. Which folder an
//! import of Go stands for is asked of [`crate::go`], and where a path of Rust
//! leads of [`crate::rust_modules`].

use crate::crates::{Crate, Crates, Place};
use crate::edges::Prov;
use crate::facts::is_inside;
use crate::go::{Package, Packages};
use crate::imports::{Imports, Slot};
use crate::rust_modules::Modules;
use crate::shapes::shape_of;
use crate::symbols::{Index, Lang, Want};
use crate::typed::extended;
use crate::written::folder_of;
use argus_core::{fact, kind, lang, FactSite, ImportSite, ResolveInput, SymbolRec};
use std::collections::{BTreeSet, HashMap, HashSet};

/// What a name of a type stands for.
#[derive(Debug, Clone)]
pub(crate) enum Meant<'a> {
    /// A type of the repository, and whether the source leads to it without a guess.
    One(&'a SymbolRec, bool),
    Several(Vec<&'a SymbolRec>),
    /// No type of the repository.
    Outside,
    /// The source names something that is not read here.
    Unclear,
}

impl<'a> Meant<'a> {
    fn of(found: Vec<&'a SymbolRec>, sure: bool) -> Meant<'a> {
        match found.as_slice() {
            [] => Meant::Outside,
            [only] => Meant::One(only, sure),
            _ => Meant::Several(found),
        }
    }

    fn or_else(self, next: impl FnOnce() -> Meant<'a>) -> Meant<'a> {
        match self {
            Meant::Outside => next(),
            found => found,
        }
    }
}

pub(crate) struct Types<'r, 'a> {
    ix: &'r Index<'a>,
    imports: &'r Imports<'a>,
    /// The package a file says it is in.
    packages: HashMap<&'a str, &'a str>,
    /// (file, name there) -> the package or path it is imported from, and its name in it.
    named: HashMap<(&'a str, &'a str), Vec<(&'a str, &'a str)>>,
    /// File -> the packages and classes it can name everything of, and whether that is
    /// said of the functions of a class (`import static shop.Money.*;`).
    wild: HashMap<&'a str, Vec<(&'a str, bool)>>,
    /// Those of them that stand in a namespace of C#, which come before what stands in the
    /// namespaces around that.
    wild_inside: HashMap<&'a str, Vec<&'a str>>,
    /// The same for every file in a folder (`global using Shop.Models;`).
    wild_below: Vec<(&'a str, &'a str, bool)>,
    /// The names that every file in a folder has for a type, with the namespace and the
    /// name of the type (`global using Order = Shop.Models.Order;`).
    named_below: Vec<(&'a str, &'a str, (&'a str, &'a str))>,
    /// (family, whole name) -> the types, for the languages that have whole names.
    by_full_name: HashMap<(&'a str, String), Vec<&'a SymbolRec>>,
    /// (package, name) -> the functions of Kotlin that stand in no type.
    functions: HashMap<(&'a str, &'a str), Vec<&'a SymbolRec>>,
    /// The id of a class of Java, Kotlin or C# -> what it extends, as far as that is here.
    extended: HashMap<&'a str, Vec<&'a SymbolRec>>,
    /// The packages of Java and Kotlin that have a file here.
    known_packages: HashSet<&'a str>,
    /// The types, functions and methods of Go, whose files of one folder are one
    /// package: (folder, name of the type or "", name).
    by_folder: HashMap<(&'a str, &'a str, &'a str), Vec<&'a SymbolRec>>,
    /// The folder each import of Go stands for.
    go: &'r Packages<'a>,
    crates: Crates<'a>,
    rust: Modules<'a>,
    /// The type that an `impl` block of Rust is of which has a symbol of its own, where
    /// its file says it: `use super::Session;` above an `impl Session`. For a type that
    /// a macro makes that is the block beside the macro.
    of_block: HashMap<&'a str, &'a SymbolRec>,
    /// The same the other way round.
    blocks: HashMap<&'a str, Vec<&'a SymbolRec>>,
}

impl<'r, 'a> Types<'r, 'a> {
    pub fn new(
        ix: &'r Index<'a>,
        imports: &'r Imports<'a>,
        go: &'r Packages<'a>,
        input: &'a ResolveInput,
    ) -> Types<'r, 'a> {
        let mut sites: Vec<_> = input.imports.iter().collect();
        sites.sort_by_key(|s| (&s.file_path, &s.module, &s.name, &s.alias));
        sites.dedup_by_key(|s| (&s.file_path, &s.module, &s.name, &s.alias));
        let (of_rust, sites): (Vec<_>, Vec<_>) = sites
            .into_iter()
            .partition(|s| ix.lang_name(&s.file_path) == lang::RUST);
        let crates = Crates::new(ix, &input.facts);
        let mut types = Types {
            ix,
            imports,
            packages: HashMap::new(),
            named: HashMap::new(),
            wild: HashMap::new(),
            wild_inside: HashMap::new(),
            wild_below: Vec::new(),
            named_below: Vec::new(),
            by_full_name: HashMap::new(),
            functions: HashMap::new(),
            extended: HashMap::new(),
            known_packages: HashSet::new(),
            by_folder: HashMap::new(),
            go,
            rust: Modules::new(ix, &crates, &of_rust),
            crates,
            of_block: HashMap::new(),
            blocks: HashMap::new(),
        };
        // Those of Go, of `go.mod` and of `go.work` are read in [`crate::go`].
        let is_go = |path: &str| matches!(ix.lang_name(path), lang::GO | "go.mod" | "go.work");
        let of_types = |s: &&ImportSite| ix.lang(&s.file_path) == Lang::Other && !is_go(&s.file_path);
        for site in sites.into_iter().filter(of_types) {
            let file = site.file_path.as_str();
            match (site.name.as_str(), site.alias.as_str()) {
                ("", "") => {
                    types.packages.insert(file, &site.module);
                    types.known_packages.insert(&site.module);
                }
                ("*", "global") => types.wild_below.push((folder_of(file), &site.module, false)),
                ("*", "global static") => types.wild_below.push((folder_of(file), &site.module, true)),
                ("*", alias) => {
                    let of_file = types.wild.entry(file).or_default();
                    of_file.push((&site.module, alias == "static"));
                    if alias == "namespace" {
                        types.wild_inside.entry(file).or_default().push(&site.module);
                    }
                }
                (name, alias) => match alias.strip_prefix("global using ") {
                    Some(alias) => types
                        .named_below
                        .push((folder_of(file), alias.trim_start(), (&site.module, name))),
                    None => {
                        let of_name = types.named.entry((file, alias)).or_default();
                        of_name.push((&site.module, name));
                    }
                },
            }
        }
        let mut symbols: Vec<&'a SymbolRec> = ix.symbols().collect();
        symbols.sort_by(|a, b| a.id.cmp(&b.id));
        for s in symbols {
            types.note(s);
            if ix.lang_name(&s.file_path) == lang::RUST && is_impl(s) {
                types.note_block(s);
            }
        }
        types.extended = types.bases(&input.facts);
        types
    }

    /// What the classes of Java, Kotlin and C# extend, where the source leads to a type that
    /// is here. The name of a base is read where the class stands, and not in its body.
    fn bases(&self, facts: &'a [FactSite]) -> HashMap<&'a str, Vec<&'a SymbolRec>> {
        let has_nested = |file: &str| matches!(self.ix.lang_name(file), lang::JAVA | lang::KOTLIN | lang::CSHARP);
        let mut found: HashMap<&'a str, Vec<&'a SymbolRec>> = HashMap::new();
        for f in facts
            .iter()
            .filter(|f| f.kind == fact::INHERITS && has_nested(&f.file_path))
        {
            let file = f.file_path.as_str();
            let Some(class) = self.ix.sym(&f.symbol_id) else {
                continue;
            };
            let outer = class.qualified_name.rsplit_once('.').map_or("", |(outer, _)| outer);
            // A namespace of C# is no symbol.
            let around = self.ix.in_scope(file, outer).first().copied().unwrap_or(class);
            let written = f.key.split('<').next().unwrap_or(&f.key);
            if let Meant::One(base, true) = self.named(around, file, written) {
                found.entry(class.id.as_str()).or_default().push(base);
            }
        }
        for bases in found.values_mut() {
            bases.sort_by(|a, b| a.id.cmp(&b.id));
            bases.dedup_by(|a, b| a.id == b.id);
        }
        found
    }

    /// The types `name` that the `classes` have from what they extend, the nearest ones. They
    /// hide those of the package. Nothing is said of a base that is not here.
    fn inherited(&self, mut classes: Vec<&'a SymbolRec>, name: &str) -> Vec<&'a SymbolRec> {
        let mut seen = HashSet::new();
        let mut found = Vec::new();
        while let Some(class) = classes.pop() {
            if seen.len() >= MOST_BASES || !seen.insert(class.id.as_str()) {
                continue;
            }
            let bases = self.extended.get(class.id.as_str()).map_or(&[][..], Vec::as_slice);
            // `class Page extends Base implements Part` names the `Part` around it.
            if bases.iter().any(|base| base.name == name) {
                continue;
            }
            for base in bases {
                let mut own = self.types_at(&base.file_path, &format!("{}.{name}", base.qualified_name));
                own.retain(|s| self.is_handed_down(s, base));
                match own.is_empty() {
                    true => classes.push(base),
                    false => found.extend(own),
                }
            }
        }
        self.one_of_each(found)
    }

    /// Whether a class that extends `base` has the type `s` that stands in it.
    fn is_handed_down(&self, s: &SymbolRec, base: &SymbolRec) -> bool {
        let says = |word: &str| s.signature.split_whitespace().any(|w| w == word);
        let of_class = base.kind != kind::INTERFACE;
        match self.ix.lang_name(&s.file_path) {
            lang::CSHARP => of_class && ["public", "protected", "internal"].into_iter().any(says),
            lang::KOTLIN => of_class && !says("private"),
            _ => !says("private"),
        }
    }

    /// Notes which type an `impl` block of Rust is of.
    fn note_block(&mut self, block: &'a SymbolRec) {
        let Some(path) = self.rust.path_in_module(block) else {
            return;
        };
        match self.in_rust(block, &block.file_path, &path, Want::Type) {
            Meant::One(ty, true) if ty.kind != kind::TYPE => {
                self.of_block.insert(&block.id, ty);
                self.blocks.entry(&ty.id).or_default().push(block);
            }
            _ => {}
        }
    }

    /// The type of Rust that a symbol is, or that it is a block of. `None` when it is not
    /// said which.
    fn type_of(&self, s: &'a SymbolRec) -> Option<&'a SymbolRec> {
        match is_impl(s) {
            true => self.of_block.get(s.id.as_str()).copied(),
            false => Some(s),
        }
    }

    fn note(&mut self, s: &'a SymbolRec) {
        let file = s.file_path.as_str();
        let Some(inner) = self.inner_name(s) else { return };
        match self.ix.lang_name(file) {
            lang::GO => {
                let owner = inner.rsplit_once('.').map_or("", |(owner, _)| owner);
                self.by_folder
                    .entry((folder_of(file), owner, &s.name))
                    .or_default()
                    .push(s);
            }
            lang::CSHARP if Want::Type.admits(&s.kind) => {
                self.by_full_name
                    .entry(("csharp", inner.to_string()))
                    .or_default()
                    .push(s);
            }
            _ if Want::Type.admits(&s.kind) => {
                if let Some(package) = self.packages.get(file) {
                    let family = self.ix.family(file);
                    self.by_full_name
                        .entry((family, joined(package, inner)))
                        .or_default()
                        .push(s);
                }
            }
            lang::KOTLIN if is_free(s, inner) => {
                if let Some(package) = self.packages.get(file) {
                    self.functions.entry((package, &s.name)).or_default().push(s);
                }
            }
            _ => {}
        }
    }

    /// The name of a symbol inside its file: `Shop.Models.Order`, `Outer.Inner`.
    /// `None` for the module of the file.
    pub fn inner_name<'s>(&self, s: &'s SymbolRec) -> Option<&'s str> {
        let module = self.ix.module_of(&s.file_path)?;
        s.qualified_name.strip_prefix(&module.qualified_name)?.strip_prefix('.')
    }

    /// The name of a type with its namespace or package, when it is known.
    fn full_name(&self, s: &'a SymbolRec) -> Option<String> {
        let inner = self.inner_name(s)?;
        match self.ix.lang_name(&s.file_path) {
            lang::CSHARP => Some(inner.to_string()),
            _ => Some(joined(self.packages.get(s.file_path.as_str())?, inner)),
        }
    }

    /// The type that `written` means in the code of `user` in `file`. An alias is
    /// followed to what it stands for.
    pub fn named(&self, user: &'a SymbolRec, file: &str, written: &str) -> Meant<'a> {
        let (mut user, mut file, mut written) = (user, file, written.trim());
        let mut certain = true;
        // An alias of an alias is the most that real code has.
        for _ in 0..4 {
            let found = self.without_alias(user, file, written);
            let Meant::One(only, sure) = found else { return found };
            certain &= sure;
            let lang = self.ix.lang_name(&only.file_path);
            // The type of a function in C#, `delegate Order Finder(int id);`, is one of its own.
            let is_own = lang == lang::CSHARP || (lang == lang::GO && !is_go_alias(only));
            if only.kind != kind::TYPE || is_own || shape_of(only, lang).is_some() {
                return Meant::One(only, certain);
            }
            let Some(next) = alias_of(only, lang).filter(|next| *next != written || only.file_path != file) else {
                return Meant::Unclear;
            };
            (user, file, written) = (only, &only.file_path, next);
        }
        Meant::Unclear
    }

    /// The type that `written` itself is the name of. When that is an alias, it is
    /// the alias.
    pub fn without_alias(&self, user: &'a SymbolRec, file: &str, written: &str) -> Meant<'a> {
        if written.is_empty() {
            return Meant::Unclear;
        }
        match (self.ix.lang(file), self.ix.lang_name(file)) {
            (Lang::Other, lang::GO) => self.in_go(file, written),
            (Lang::Other, lang::RUST) => self.rust_type(user, file, written),
            (Lang::Other, lang::CSHARP) => self.in_csharp(user, file, written),
            (Lang::Other, _) if self.packages.contains_key(file) => self.in_jvm(user, file, written),
            (Lang::Other, _) => {
                let (first, rest) = split(written);
                let near = self.around(user, file, first).or_else(|| self.in_folder(file, first));
                self.nested(near, rest)
                    .or_else(|| self.anywhere(user, file, last_part(written)))
            }
            _ => self.in_script(user, file, written),
        }
    }

    /// A type named in the scopes around the code: in its class or in what that extends, in
    /// the class around that, and at last at the top of its file.
    fn around(&self, user: &SymbolRec, file: &str, name: &str) -> Meant<'a> {
        if user.file_path != file {
            return Meant::of(self.one_of_each(self.ix.at_top(file, name, Want::Type)), true);
        }
        let mut scope = user.qualified_name.as_str();
        loop {
            let mut found = self.types_at(file, &format!("{scope}.{name}"));
            if found.is_empty() && !self.extended.is_empty() {
                found = self.inherited(self.types_at(file, scope), name);
            }
            if !found.is_empty() {
                return Meant::of(found, true);
            }
            match scope.rsplit_once('.') {
                Some((outer, _)) => scope = outer,
                None => return Meant::Outside,
            }
        }
    }

    fn types_at(&self, file: &str, qualified_name: &str) -> Vec<&'a SymbolRec> {
        let mut found = self.ix.in_scope(file, qualified_name);
        found.retain(|s| Want::Type.admits(&s.kind));
        self.one_of_each(found)
    }

    /// True when the package of the file is read, so that a type no import and no
    /// package of it has is none of the repository.
    pub fn knows_packages(&self, file: &str) -> bool {
        self.packages.contains_key(file)
    }

    /// True when an import of the file binds the first part of a name.
    pub fn imports_by_name(&self, file: &str, written: &str) -> bool {
        let first = split(written).0;
        self.named.contains_key(&(file, first)) || self.go_package(file, first).is_some()
    }

    /// What a name stands for that `using Order = Shop.Models.Order;` gives a type of C#, in
    /// the file itself or for every file of its project.
    fn second_names(&self, file: &str, name: &str) -> Vec<(&'a str, &'a str)> {
        let below = self.named_below.iter();
        let below = below.filter(|(folder, alias, _)| *alias == name && is_below(file, folder));
        let of_file = self.named.get(&(file, name)).cloned();
        of_file.unwrap_or_else(|| below.map(|(.., meant)| *meant).collect())
    }

    /// The packages and classes that a file can name everything of, and whether that is
    /// said of the functions of a class.
    fn everything<'t>(&'t self, file: &'t str) -> impl Iterator<Item = (&'a str, bool)> + 't {
        let below = self.wild_below.iter().filter(|(folder, ..)| is_below(file, folder));
        let of_file = self.wild.get(file).into_iter().flatten().copied();
        of_file.chain(below.map(|(_, place, is_static)| (*place, *is_static)))
    }

    /// Where a file of Java, Kotlin or C# has a function from that it calls by its name
    /// alone, the nearest places first: what an import says of the name, for which the
    /// flag is true, in Kotlin the package of the file, and what the file imports
    /// everything of. Each is the whole name of a package or a class, with the name there.
    pub fn places<'n>(&self, file: &str, name: &'n str) -> [(bool, Vec<(&'n str, &'n str)>); 3]
    where
        'a: 'n,
    {
        let is_kotlin = self.ix.lang_name(file) == lang::KOTLIN;
        let named = self.named.get(&(file, name)).cloned().unwrap_or_default();
        let package = self.packages.get(file).filter(|_| is_kotlin);
        let everything = self.everything(file).filter(|(_, is_static)| is_kotlin || *is_static);
        [
            (true, named),
            (false, package.map(|package| (*package, name)).into_iter().collect()),
            (false, everything.map(|(place, _)| (place, name)).collect()),
        ]
    }

    /// The class with a whole name: `shop.util.Money`.
    pub fn with_name(&self, file: &str, name: &str) -> Meant<'a> {
        self.with_full_name(self.ix.family(file), name.to_string(), file)
    }

    /// Whether a file of the repository is in this package of Java or Kotlin.
    pub fn is_package(&self, name: &str) -> bool {
        self.known_packages.contains(name)
    }

    /// The function of Kotlin with this package and name that stands in no type, of those
    /// that `fit`. Where another module has one too, it is a guess.
    pub fn function(
        &self,
        file: &str,
        (package, name): (&str, &str),
        fits: impl Fn(&'a SymbolRec) -> bool,
    ) -> Meant<'a> {
        let found = self.functions.get(&(package, name)).into_iter().flatten().copied();
        let found: Vec<&SymbolRec> = found.filter(|s| fits(s)).collect();
        let is_only = found.len() == 1;
        match self.pick(found, file) {
            Meant::One(function, is_sure) => Meant::One(function, is_sure && is_only),
            meant => meant,
        }
    }

    /// A type in another one: `Inner` of `Outer.Inner`.
    pub fn nested(&self, outer: Meant<'a>, rest: &str) -> Meant<'a> {
        let mut found = outer;
        for part in rest.split('.').filter(|p| !p.is_empty()) {
            let Meant::One(outer, sure) = found else { return found };
            let inner = self.types_at(&outer.file_path, &format!("{}.{part}", outer.qualified_name));
            found = Meant::of(inner, sure);
        }
        found
    }

    /// Where the package is not read, the folder is most often the package.
    fn in_folder(&self, file: &str, name: &str) -> Meant<'a> {
        if self.ix.family(file) != "jvm" {
            return Meant::Outside;
        }
        let near = |s: &&SymbolRec| {
            folder_of(&s.file_path) == folder_of(file) && !self.inner_name(s).unwrap_or(".").contains('.')
        };
        let found = self.ix.named_iter(name, Want::Type).filter(near).collect();
        Meant::of(self.one_of_each(found), false)
    }

    /// One type of that name in the whole repository is a guess. None of another module of
    /// TypeScript or JavaScript: it would be imported, and `Node` is one of the browser.
    fn anywhere(&self, user: &SymbolRec, file: &str, name: &str) -> Meant<'a> {
        let family = self.ix.family(file);
        let is_module = self.imports.is_module(file);
        let mut found: Vec<&SymbolRec> = self
            .ix
            .named_iter(name, Want::Type)
            .filter(|s| self.ix.family(&s.file_path) == family && (user.is_test || !s.is_test))
            .filter(|s| !(is_module && self.imports.is_module(&s.file_path)))
            .collect();
        if found.iter().any(|s| !is_impl(s)) {
            found.retain(|s| !is_impl(s));
        }
        Meant::of(self.one_of_each(found), false)
    }

    /// The symbols that are one type are counted as one: the parts of a class that
    /// is written in several places, an interface that is merged with a class.
    fn one_of_each(&self, found: Vec<&'a SymbolRec>) -> Vec<&'a SymbolRec> {
        let order = |s: &SymbolRec| match s.kind.as_str() {
            kind::CLASS => 0,
            kind::ENUM => 1,
            kind::INTERFACE => 2,
            _ => 3,
        };
        let mut sorted = found;
        sorted.sort_by(|a, b| (order(a), &a.id).cmp(&(order(b), &b.id)));
        let mut each: Vec<&'a SymbolRec> = Vec::new();
        // A thousand files can have a type of one name, and each use asks for all of them.
        let mut places = HashSet::new();
        let mut parts = HashSet::new();
        for s in sorted {
            let place = (s.file_path.as_str(), s.qualified_name.as_str());
            let part = is_partial(s).then(|| self.full_name(s)).flatten();
            if places.contains(&place) || part.as_ref().is_some_and(|full| parts.contains(full)) {
                continue;
            }
            places.insert(place);
            parts.extend(part);
            each.push(s);
        }
        each
    }

    /// Of types with one whole name, which two modules of a repository can have,
    /// the one of the module of `file`.
    fn pick(&self, found: Vec<&'a SymbolRec>, file: &str) -> Meant<'a> {
        let found = self.one_of_each(found);
        if found.len() < 2 {
            return Meant::of(found, true);
        }
        let module = |path: &str| match path.find("src/") {
            Some(at) if at == 0 || path[..at].ends_with('/') => path[..at].to_string(),
            _ => folder_of(path).to_string(),
        };
        let own: Vec<&SymbolRec> = found
            .iter()
            .copied()
            .filter(|s| module(&s.file_path) == module(file))
            .collect();
        match own.as_slice() {
            [only] => Meant::One(only, true),
            _ => Meant::Several(found),
        }
    }

    fn with_full_name(&self, family: &'a str, full: String, file: &str) -> Meant<'a> {
        match self.by_full_name.get(&(family, full)) {
            Some(found) => self.pick(found.clone(), file),
            None => Meant::Outside,
        }
    }

    /// Java and Kotlin: the classes around the code, an import of the name, the
    /// package of the file, the packages it imports everything of. A name none of
    /// them has is one of `java.lang` or of a library.
    fn in_jvm(&self, user: &'a SymbolRec, file: &str, written: &str) -> Meant<'a> {
        let family = self.ix.family(file);
        let (first, rest) = split(written);
        let around = self.around(user, file, first);
        if !matches!(around, Meant::Outside) {
            return self.nested(around, rest);
        }
        // Nothing else can have a name that is imported.
        match self.named.get(&(file, first)).map(Vec::as_slice) {
            Some([(package, name)]) => {
                return self.nested(self.with_full_name(family, joined(package, name), file), rest);
            }
            Some(_) => return Meant::Unclear,
            None => {}
        }
        let package = self.packages.get(file).copied().unwrap_or("");
        let near = self.with_full_name(family, joined(package, first), file).or_else(|| {
            let of = |(package, _): (&str, bool)| self.by_full_name.get(&(family, joined(package, first)));
            let found = self.everything(file).filter_map(of).flatten().copied().collect();
            self.pick(found, file)
        });
        // `org.shop.Owner`, written with its package.
        self.nested(near, rest)
            .or_else(|| self.with_full_name(family, written.to_string(), file))
    }

    /// C#: the class and the namespaces around the code, then the `using` lines.
    /// A project file can name more namespaces, so that the one type of that name
    /// in the repository is still a guess when none of these has it.
    fn in_csharp(&self, user: &'a SymbolRec, file: &str, written: &str) -> Meant<'a> {
        let full = |name: String| self.with_full_name("csharp", name, file);
        let (first, rest) = split(written);
        let inner = self.inner_name(user).unwrap_or("");
        let (module, _) = user.qualified_name.split_at(user.qualified_name.len() - inner.len());
        let mut scope = inner;
        let has = |namespace: &&str| self.by_full_name.contains_key(&("csharp", joined(namespace, written)));
        // Whether a class around the code, and then a namespace around that, has been asked.
        let (mut in_class, mut in_namespace) = (false, false);
        loop {
            let found = full(joined(scope, written));
            if !matches!(found, Meant::Outside) {
                // `namespace Shop.Web { using Shop.Models; .. }` asks that before `Shop`.
                let inside = self.wild_inside.get(file).into_iter().flatten();
                return match in_namespace && inside.into_iter().any(has) {
                    true => Meant::Unclear,
                    false => found,
                };
            }
            let classes = match user.file_path == file {
                true => self.types_at(file, &format!("{module}{scope}")),
                false => Vec::new(),
            };
            let is_class = !classes.is_empty();
            let inherited = self.inherited(classes, first);
            if !inherited.is_empty() {
                return self.nested(Meant::of(inherited, true), rest);
            }
            in_namespace = in_class && !is_class;
            in_class |= is_class;
            match scope.rsplit_once('.') {
                Some((outer, _)) => scope = outer,
                None if scope.is_empty() => break,
                None => scope = "",
            }
        }
        if let [(namespace, name)] = self.second_names(file, first)[..] {
            let renamed = joined(&joined(namespace, name), rest);
            return full(renamed);
        }
        let used: BTreeSet<&str> = self.everything(file).map(|(namespace, _)| namespace).collect();
        let of = |namespace: &&str| self.by_full_name.get(&("csharp", joined(namespace, written)));
        let found = used.iter().filter_map(of).flatten().copied().collect();
        self.pick(found, file).or_else(|| {
            let found = self.anywhere(user, file, last_part(written));
            match found {
                // `Other.Order` is no `Shop.Order`.
                Meant::One(only, _) if !rest.is_empty() => {
                    let whole = self.full_name(only).unwrap_or_default();
                    let fits = whole == written || whole.ends_with(&format!(".{written}"));
                    if fits {
                        found
                    } else {
                        Meant::Outside
                    }
                }
                found => found,
            }
        })
    }

    /// Go: the folder of the file is its package, and another package is named
    /// in front of the type. Which folder that is, [`crate::go`] says.
    fn in_go(&self, file: &str, written: &str) -> Meant<'a> {
        let in_package = |found, sure| Meant::of(self.one_of_each(found), sure);
        match written.rsplit_once('.') {
            // `net/http.Client`: the path of a package of the standard library.
            Some((package, _)) if package.contains('/') => Meant::Outside,
            Some((package, name)) => match self.go_package(file, package) {
                Some(Package::Outside) => Meant::Outside,
                Some(package) => match package.folder() {
                    Some((folder, sure)) => in_package(self.in_go_package(folder, name, Want::Type), sure),
                    None => Meant::Unclear,
                },
                None => Meant::Unclear,
            },
            None => in_package(self.of_go(folder_of(file), "", written, Want::Type), true).or_else(|| {
                // A dot import brings the names of another package in.
                for package in self.go.dotted(file) {
                    let Some((folder, _)) = package.folder() else { continue };
                    let found = in_package(self.in_go_package(folder, written, Want::Type), true);
                    if let Meant::One(..) | Meant::Several(_) = found {
                        return found;
                    }
                }
                Meant::Outside
            }),
        }
    }

    /// What a package of Go has: a type or a function for the owner "", else the
    /// methods of the type `owner`.
    pub fn of_go(&self, folder: &str, owner: &str, name: &str, want: Want) -> Vec<&'a SymbolRec> {
        let found = self.by_folder.get(&(folder, owner, name)).into_iter().flatten();
        found.copied().filter(|s| want.admits(&s.kind)).collect()
    }

    /// The package that a Go file calls `name` ([`crate::go`]). None when the file
    /// imports nothing under that name.
    pub fn go_package(&self, file: &str, name: &str) -> Option<Package<'a>> {
        self.go.named(file, name)
    }

    /// What the package of Go in `folder` has under `name` for other folders.
    pub fn in_go_package(&self, folder: &str, name: &str, want: Want) -> Vec<&'a SymbolRec> {
        self.go.defined(self.ix, folder, name, want).collect()
    }

    /// Rust: the function and the module around the code, what a `use` brings in, and
    /// else the one type of that name.
    fn rust_type(&self, user: &'a SymbolRec, file: &str, written: &str) -> Meant<'a> {
        let is_name = !written.contains("::");
        let near = match is_name {
            true => self.around(user, file, written),
            false => Meant::Outside,
        };
        // The `T` of `impl<T: Shows> Label for T` is another one than that of a function, and
        // an `impl Store` is no `Store`: the module can have that from another one.
        let is_type = |s: &SymbolRec| self.rust.are_together(user, s) && !is_impl(s);
        if matches!(&near, Meant::One(s, _) if is_type(s)) {
            return near;
        }
        match self.in_rust(user, file, written, Want::Type) {
            Meant::Unclear if is_name => match near {
                // A module does not see what is around it, but `Self` in `impl super::Store` is
                // the type of that block.
                Meant::One(s, _) => Meant::One(s, is_impl(s) && is_inside(user, s)),
                near => near.or_else(|| self.anywhere(user, file, written)),
            },
            found => found,
        }
    }

    /// What a name or a path of Rust stands for: what it leads to from module to module,
    /// and where a step of that is not known, what fits it by the folders of the files.
    pub fn in_rust(&self, user: &SymbolRec, file: &str, written: &str, want: Want) -> Meant<'a> {
        let followed = self.rust.follow(self.ix, &self.crates, user, written, want);
        let is_known = followed.is_some();
        if let Some(found) = followed.filter(|found| !matches!(found, Meant::Unclear)) {
            return found;
        }
        let (first, rest) = written.split_once("::").unwrap_or((written, ""));
        let path = match (self.rust.used(user, first), rest) {
            (None, _) => written.to_string(),
            (Some(path), "") => path,
            (Some(path), rest) => format!("{path}::{rest}"),
        };
        // Of a module that is known and does not have a function, no folder says more.
        if !path.contains("::") || (is_known && want != Want::Type) {
            return Meant::Unclear;
        }
        match self.by_rust_place(user, file, &path, want) {
            Meant::One(s, sure) => Meant::One(s, sure && !is_known),
            found => found,
        }
    }

    /// The function that a path of Rust names, and whether it says so without a guess.
    pub fn rust_function(&self, user: &SymbolRec, file: &str, path: &str) -> Option<(&'a SymbolRec, bool)> {
        match self.in_rust(user, file, path, Want::Callable) {
            Meant::One(found, sure) => Some((found, sure)),
            _ => None,
        }
    }

    /// Whether a symbol of Rust stands in a module, and in no function or type there.
    pub fn is_in_rust_module(&self, symbol: &SymbolRec) -> bool {
        self.rust.is_in_module(symbol)
    }

    /// Whether the code of `user` can reach a function or a method of Rust in another file:
    /// its crate needs the one of that, and a `pub` lets it through, for a method also the
    /// type that it is of.
    pub fn is_open_in_rust(&self, user: &SymbolRec, s: &'a SymbolRec) -> bool {
        let (scope, _) = s.qualified_name.rsplit_once('.').unwrap_or_default();
        let around = self.ix.in_scope(&s.file_path, scope).into_iter();
        let mut types = around
            .filter(|s| Want::Type.admits(&s.kind))
            .filter_map(|s| self.type_of(s));
        self.rust.are_connected(&self.crates, user, s)
            && self.rust.sees(user, s, &s.signature)
            && types.all(|ty| self.rust.sees(user, ty, &ty.signature))
    }

    /// Whether the module of the code brings in a trait of a library that is called like a
    /// method: `Context` for `.context("open")`.
    pub fn brings_in_trait_for(&self, user: &SymbolRec, method: &str) -> bool {
        let capital = |part: &str| {
            let mut letters = part.chars();
            letters
                .next()
                .into_iter()
                .flat_map(char::to_uppercase)
                .chain(letters)
                .collect::<String>()
        };
        let name: String = method.split('_').map(capital).collect();
        self.rust.brings_in_from_library(self.ix, &self.crates, user, &name)
    }

    /// Whether a path of Rust leads to something of a library, as a `use` or the path says.
    pub fn is_of_library(&self, user: &SymbolRec, path: &str) -> bool {
        let found = self.rust.follow(self.ix, &self.crates, user, path, Want::Type);
        matches!(found, Some(Meant::Outside))
    }

    /// Whether a path of Rust can be followed to a module that does not have its last name.
    pub fn is_not_at(&self, user: &SymbolRec, path: &str) -> bool {
        let found = self.rust.follow(self.ix, &self.crates, user, path, Want::Callable);
        matches!(found, Some(Meant::Unclear))
    }

    /// What a path of Rust names by the folders of the files: in the module it says, or
    /// where that hands it on from (`pub use store::Store`), which is a guess.
    fn by_rust_place(&self, user: &SymbolRec, file: &str, path: &str, want: Want) -> Meant<'a> {
        let mut parts: Vec<&str> = path.split("::").collect();
        let name = parts.pop().unwrap_or("");
        let found = match want {
            Want::Type => match self.anywhere(user, file, name) {
                Meant::One(only, _) => vec![only],
                Meant::Several(found) => found,
                Meant::Outside => Vec::new(),
                Meant::Unclear => return Meant::Unclear,
            },
            _ => {
                let in_module = |s: &&SymbolRec| s.kind == kind::FUNCTION && self.is_in_rust_module(s);
                let all = self.ix.named_iter(name, want).filter(in_module);
                all.filter(|s| user.is_test || !s.is_test).collect()
            }
        };
        let is_type = want == Want::Type;
        if found.is_empty() {
            return match is_type {
                true => self.not_found_at(&parts),
                false => Meant::Unclear,
            };
        }
        let mut own = self.rust_place(user);
        let mut parts = parts.into_iter().peekable();
        let (folder, modules) = match parts.next() {
            None => return Meant::of(found, false),
            Some("crate") => {
                own.modules.truncate(own.root);
                (own.folder, own.modules)
            }
            Some("self") => (own.folder, own.modules),
            Some("super") => {
                own.modules.pop();
                while parts.next_if_eq(&"super").is_some() {
                    own.modules.pop();
                }
                (own.folder, own.modules)
            }
            Some(name) => match self.crates.named(name, &found) {
                Crate::In(folder) => (folder, Vec::new()),
                Crate::Several => return Meant::of(found, false),
                Crate::Unknown => {
                    return match self.behind_unknown(name, parts.collect(), found) {
                        // A function can still be matched by its name.
                        Meant::Outside if !is_type => Meant::Unclear,
                        found => found,
                    };
                }
            },
        };
        let modules: Vec<&str> = modules.into_iter().chain(parts).collect();
        let places = found.iter().map(|s| (*s, self.rust_place(s)));
        let here: Vec<_> = places.filter(|(_, place)| place.folder == folder).collect();
        let at = |fits: &dyn Fn(&[&str]) -> bool| -> Vec<&'a SymbolRec> {
            let found = here.iter().filter(|(_, place)| fits(&place.modules));
            found.map(|(s, _)| *s).collect()
        };
        let mut exact = at(&|place| place == modules);
        if exact.iter().any(|s| s.file_path == file) {
            exact.retain(|s| s.file_path == file);
        }
        if !exact.is_empty() {
            return Meant::of(exact, true);
        }
        for near in [at(&|place| place.starts_with(&modules)), at(&|_| is_type)] {
            if !near.is_empty() {
                // The tests in a file can import its own type from where it is handed on.
                let is_here = is_type && near.iter().all(|s| s.file_path == file);
                return Meant::of(near, is_here);
            }
        }
        match is_type {
            // The crate hands on what another one has.
            true => Meant::of(found, false),
            false => Meant::Unclear,
        }
    }

    /// A path to no type of its name. In a crate of the repository the name can be one
    /// that a macro makes, or one that a module hands on under another (`pub use x::Real
    /// as Shown`) where that is not followed: so it is not said to be a library's.
    fn not_found_at(&self, modules: &[&str]) -> Meant<'a> {
        match modules.first() {
            Some(&("crate" | "self" | "super")) => Meant::Unclear,
            Some(first) if self.crates.named(first, &[]) != Crate::Unknown => Meant::Unclear,
            _ => Meant::Outside,
        }
    }

    /// A path that starts with the name of no crate that is here: a library, or a
    /// module that something brings in without naming it (`use super::*`).
    fn behind_unknown(&self, first: &str, rest: Vec<&str>, found: Vec<&'a SymbolRec>) -> Meant<'a> {
        let modules: Vec<&str> = std::iter::once(first).chain(rest).collect();
        let is_there = |s: &&SymbolRec| self.rust_place(s).modules.ends_with(&modules);
        Meant::of(found.into_iter().filter(is_there).collect(), false)
    }

    /// The crate and the modules around a symbol of Rust.
    fn rust_place<'s>(&self, s: &'s SymbolRec) -> Place<'s> {
        let mut place = self.crates.place(&s.file_path);
        let Some(inner) = self.inner_name(s) else { return place };
        let file = &s.qualified_name[..s.qualified_name.len() - inner.len()];
        // Up to the first type or function that is around it.
        let mut scope = file.trim_end_matches('.').to_string();
        for part in inner.split('.') {
            scope = format!("{scope}.{part}");
            let is_module = |s: &&SymbolRec| s.kind == kind::MODULE;
            if !self.ix.in_scope(&s.file_path, &scope).iter().any(is_module) {
                break;
            }
            place.modules.push(part);
        }
        place
    }

    /// Python, TypeScript and JavaScript: the file, then its imports. Only a name that
    /// the file says nothing of is matched by the name.
    fn in_script(&self, user: &'a SymbolRec, file: &str, written: &str) -> Meant<'a> {
        let (ix, imports) = (self.ix, self.imports);
        let is_here = |file: &str, name: &str| !ix.at_top(file, name, Want::Type).is_empty();
        let is_sure = |prov: Prov| prov == Prov::IMPORTED;
        let from = |file: &'a str, name: &'a str, alias: &str, of_import: Prov| {
            if let Some((found, prov)) = imports.exported(ix, file, name, alias, Want::Type) {
                return Meant::One(found, is_sure(prov.weaker(of_import)));
            }
            let Some((file, name, prov)) = imports.origin_of(file, name, &is_here) else {
                return Meant::Unclear;
            };
            match self.one_of_each(ix.at_top(file, name, Want::Type)) {
                found if found.is_empty() => Meant::Unclear,
                found => Meant::of(found, is_sure(prov.weaker(of_import))),
            }
        };
        if let Some((module, name)) = written.rsplit_once('.') {
            return match imports.module_path(ix, file, imports.of_types(&user.id, module)) {
                Some(Slot::One((target, of_module))) => {
                    let found = self.one_of_each(ix.at_top(target, name, Want::Type));
                    match found.as_slice() {
                        [] => imports
                            .exported(ix, target, name, name, Want::Type)
                            .map_or(Meant::Unclear, |(s, prov)| {
                                Meant::One(s, is_sure(prov.weaker(of_module)))
                            }),
                        _ => Meant::of(found, is_sure(of_module)),
                    }
                }
                Some(Slot::Ambiguous) => Meant::Unclear,
                None if imports.is_of_library(file, module) => Meant::Outside,
                None => match self.in_script(user, file, module) {
                    Meant::One(outer, sure) => self.nested(Meant::One(outer, sure), name),
                    _ => Meant::Unclear,
                },
            };
        }
        // What the function imports itself hides the class of the file.
        let local = imports.of_types(&user.id, written);
        let here = self.one_of_each(ix.at_top(file, local, Want::Type));
        if !here.is_empty() {
            // `except ImportError: class Store`: the one that is imported can be meant too.
            return Meant::of(here, !imports.is_several(file, written));
        }
        match imports.name(file, local) {
            Some(Slot::One((target, name))) => {
                let prov = imports.prov(file, local);
                // `Order = JSONDecoder` at the top of the file too: which one holds is not known.
                let is_open = local == written && imports.is_several(file, written);
                let prov = if is_open {
                    prov.weaker(Prov::INFERRED_BARE)
                } else {
                    prov
                };
                return from(target, name, written, prov);
            }
            Some(Slot::Ambiguous) => return Meant::Unclear,
            None => {}
        }
        if imports.is_of_library(file, local) {
            return Meant::Outside;
        }
        // A module, or an import that leads to no file that is here.
        if imports.binds(file, local) || imports.module(file, local).is_some() {
            return Meant::Unclear;
        }
        self.around(user, file, written)
            .or_else(|| self.anywhere(user, file, written))
    }

    /// Whether an `impl` gives its methods to a type that its own crate does not
    /// define: one of another crate that is called so. Where it says of which, it is one
    /// of the [`Self::parts`] of that.
    pub fn is_for_another(&self, s: &'a SymbolRec) -> bool {
        is_impl(s) && !self.is_placed(s) && self.called_as(s).into_iter().all(is_impl)
    }

    /// Whether an `impl` block says that it is of a type which stands somewhere else.
    fn is_placed(&self, block: &'a SymbolRec) -> bool {
        self.type_of(block).is_some_and(|ty| ty.id != block.id)
    }

    /// Whether the repository only gives traits to a type of Rust that is called so,
    /// and has none of its own.
    pub fn is_never_declared(&self, file: &str, name: &str) -> bool {
        self.ix.lang_name(file) == lang::RUST && self.ix.named_iter(name, Want::Type).all(is_trait_impl)
    }

    /// The blocks that add members to a type of this name, when it is not said to
    /// which of several: two modules of a crate of Rust can each have a `Store`.
    pub fn unplaced(&self, of: &'a SymbolRec) -> Vec<&'a SymbolRec> {
        if self.ix.lang_name(&of.file_path) != lang::RUST {
            return Vec::new();
        }
        let placed = self.parts_of_rust(of);
        let mut others = self.unsaid(of);
        others.retain(|s| s.id != of.id && !placed.iter().any(|(p, _)| p.id == s.id));
        others
    }

    /// The blocks in the crate of `of` that are of a type of its name and do not say of
    /// which. When that is not known of `of` itself, each can be of the same.
    fn unsaid(&self, of: &'a SymbolRec) -> Vec<&'a SymbolRec> {
        let is_open = self.type_of(of).is_none();
        let mut found = self.called_as(of);
        found.retain(|s| is_impl(s) && (is_open || !self.is_placed(s)));
        found
    }

    /// The types of the crate that have the name of `of`, and the blocks for them.
    fn called_as(&self, of: &SymbolRec) -> Vec<&'a SymbolRec> {
        let in_crate = |s: &&SymbolRec| self.crates.folder(&s.file_path) == self.crates.folder(&of.file_path);
        self.ix.named_iter(&of.name, Want::Type).filter(in_crate).collect()
    }

    fn parts_of_rust(&self, of: &'a SymbolRec) -> Vec<(&'a SymbolRec, bool)> {
        let mut types = self.called_as(of);
        types.retain(|s| self.type_of(s).is_some_and(|ty| ty.id == s.id));
        // An `impl Store` is in the crate that defines `Store`.
        let near = match types.as_slice() {
            [only] => Some(*only),
            _ => None,
        };
        let said = self.type_of(of);
        let ty = said.or(near).unwrap_or(of);
        let is_sure = said.is_some() || (near.is_some() && !is_trait_impl(of));
        let mut parts = vec![(ty, is_sure)];
        let blocks = self.blocks.get(ty.id.as_str()).into_iter().flatten();
        parts.extend(blocks.map(|s| (*s, is_sure)));
        if types.is_empty() || near.is_some_and(|near| near.id == ty.id) {
            let by_name = |s: &SymbolRec| is_sure && near.is_some() && !is_trait_impl(s);
            parts.extend(self.unsaid(of).into_iter().map(|s| (s, by_name(s))));
        }
        let mut seen = HashSet::from([of.id.as_str()]);
        parts.retain(|(s, _)| seen.insert(&s.id));
        parts
    }

    /// The places a type is written in: the parts of a class of C#, the `impl`
    /// blocks of a type of Rust in other files. Each with whether the source says
    /// that it is of this type.
    pub fn parts(&self, of: &'a SymbolRec) -> Vec<(&'a SymbolRec, bool)> {
        let mut parts = vec![(of, true)];
        match self.ix.lang_name(&of.file_path) {
            lang::CSHARP if is_partial(of) => {
                let full = self.full_name(of).unwrap_or_default();
                let same = self.by_full_name.get(&("csharp", full)).into_iter().flatten();
                parts.extend(same.filter(|s| s.id != of.id && is_partial(s)).map(|s| (*s, true)));
            }
            lang::RUST => parts.extend(self.parts_of_rust(of)),
            // An interface and a class of one name and one file are merged.
            _ => {
                let same = self.ix.in_scope(&of.file_path, &of.qualified_name);
                let others = same.into_iter().filter(|s| s.id != of.id && Want::Type.admits(&s.kind));
                parts.extend(others.map(|s| (s, true)));
            }
        }
        parts
    }
}

fn joined(scope: &str, name: &str) -> String {
    match (scope, name) {
        ("", name) => name.to_string(),
        (scope, "") => scope.to_string(),
        _ => format!("{scope}.{name}"),
    }
}

/// The first part of a name, and the rest of it.
fn split(written: &str) -> (&str, &str) {
    written.split_once('.').unwrap_or((written, ""))
}

fn last_part(written: &str) -> &str {
    written.rsplit(['.', ':']).next().unwrap_or(written)
}

fn is_below(file: &str, folder: &str) -> bool {
    folder.is_empty() || file.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'))
}

/// True for a block that adds members to a type that its file does not define.
pub(crate) fn is_impl(s: &SymbolRec) -> bool {
    s.signature.starts_with("impl") || s.signature.starts_with("unsafe impl")
}

pub(crate) fn is_trait_impl(s: &SymbolRec) -> bool {
    is_impl(s) && s.signature.contains(" for ")
}

/// `impl<T: Display> Label for T`: the name is that of no type, but stands for every one.
pub(crate) fn is_for_any(s: &SymbolRec) -> bool {
    let Some((_, list)) = s.signature.split_once("impl<") else {
        return false;
    };
    // `impl<F: Fn(u32) -> u32> Label for F`
    let list = list.replace("->", "");
    let mut depth = 1;
    let end = list.find(|c: char| {
        depth += i32::from(c == '<') - i32::from(c == '>');
        depth == 0
    });
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let named = list[..end.unwrap_or(list.len())].split(',').map(str::trim_start);
    named
        .map(|one| one.split(|c| !is_word(c)).next())
        .any(|name| name == Some(s.name.as_str()))
}

/// Whether a function of Kotlin stands in no type: `slug`, and `String.shorten` of `fun
/// String.shorten()`, which is called like one of `String`.
fn is_free(s: &SymbolRec, inner: &str) -> bool {
    let outer = inner.strip_suffix(s.name.as_str()).unwrap_or(inner);
    let is_function = matches!(s.kind.as_str(), kind::FUNCTION | kind::METHOD);
    let is_added = || extended(s, lang::KOTLIN).is_some_and(|to| outer.strip_suffix('.') == Some(to));
    is_function && (outer.is_empty() || is_added())
}

fn is_partial(s: &SymbolRec) -> bool {
    s.signature.split_whitespace().any(|word| word == "partial")
}

/// The most classes that are looked at for a type that one of them inherits.
const MOST_BASES: usize = 64;

/// `type Store = data.Store`, where `type Store data.Store` makes a type of its own
/// that has its own methods.
fn is_go_alias(s: &SymbolRec) -> bool {
    let declared = s.body.trim_start().trim_start_matches("type ").trim_start();
    let behind = declared.strip_prefix(s.name.as_str()).unwrap_or("");
    behind.trim_start().starts_with('=')
}

/// What TypeScript makes a new type with. Its members are those of the type in it,
/// or some of them, or others.
const MAKES_TYPES: [&str; 11] = [
    "Awaited",
    "Exclude",
    "Extract",
    "InstanceType",
    "NonNullable",
    "Omit",
    "Partial",
    "Pick",
    "Readonly",
    "Required",
    "ReturnType",
];

/// What an alias stands for: `GraphStore` of `type Store = GraphStore;`. `None`
/// when that is more than a name.
fn alias_of<'a>(s: &'a SymbolRec, lang: &str) -> Option<&'a str> {
    let (_, behind) = s.body.split_once('=')?;
    let written = behind.split([';', '\n']).next().unwrap_or(behind).trim();
    let written = match lang {
        lang::GO => written.trim_start_matches('*'),
        _ => written,
    };
    let (name, behind) = written.split_at(written.find('<').unwrap_or(written.len()));
    let name = name.trim_end_matches('?').trim();
    let is_name = name
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | ':'));
    let is_whole = behind.is_empty() || behind.ends_with('>');
    (is_name && is_whole && !name.is_empty() && !MAKES_TYPES.contains(&name)).then_some(name)
}
