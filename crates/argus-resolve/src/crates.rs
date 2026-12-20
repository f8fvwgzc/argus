//! The crates of Rust in the repository, and where a module of one is written.

use crate::symbols::Index;
use crate::written::folder_of;
use argus_core::{kind, SymbolRec};
use std::collections::{BTreeSet, HashMap};

/// Where a piece of code is: the folder of its crate, and the modules around it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Place<'s> {
    pub folder: &'s str,
    pub modules: Vec<&'s str>,
    /// How many of these `crate` stands for: a file of the tests is a crate of its own.
    pub root: usize,
}

/// What the first name of a path stands for.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Crate<'a> {
    In(&'a str),
    /// Two crates are called so.
    Several,
    /// None that a `Cargo.toml` names.
    Unknown,
}

#[derive(Default)]
pub(crate) struct Crates<'a> {
    /// Name -> the folder of its `Cargo.toml`. `None` for a name that two have.
    by_name: HashMap<String, Option<&'a str>>,
    folders: BTreeSet<&'a str>,
    /// The folders with a `main.rs`.
    mains: BTreeSet<&'a str>,
}

/// The folders beside `src` in which every file is a crate, and every folder that has
/// a `main.rs`.
const OF_OWN_CRATES: [&str; 3] = ["tests", "examples", "benches"];

/// A name as code writes it: `shop_core` of `shop-core`.
fn in_code(name: &str) -> String {
    name.replace('-', "_")
}

/// The `name` that a section of a `Cargo.toml` gives.
fn name_in(section: &str) -> Option<&str> {
    let named = |line: &'_ str| -> Option<(usize, usize)> {
        let value = line.trim_start().strip_prefix("name")?.trim_start().strip_prefix('=')?;
        let start = value.find('"')? + 1;
        let len = value[start..].find('"')?;
        let at = line.len() - value.len() + start;
        Some((at, at + len))
    };
    section
        .lines()
        .find_map(|line| named(line).map(|(from, to)| &line[from..to]))
}

impl<'a> Crates<'a> {
    pub fn new(ix: &Index<'a>) -> Crates<'a> {
        let mains = ix.files().filter(|f| f.path.ends_with("/main.rs"));
        let mut crates = Crates {
            mains: mains.map(|f| folder_of(&f.path)).collect(),
            ..Crates::default()
        };
        let mut sections: Vec<&'a SymbolRec> = ix
            .symbols()
            .filter(|s| s.kind == kind::SECTION && matches!(s.name.as_str(), "package" | "lib"))
            .filter(|s| s.file_path.ends_with("Cargo.toml"))
            .collect();
        sections.sort_by_key(|s| (&s.file_path, &s.name));
        let mut names: HashMap<&'a str, &'a str> = HashMap::new();
        for s in sections {
            crates.folders.insert(folder_of(&s.file_path));
            if let Some(name) = name_in(&s.body) {
                // `[lib]` comes first, and says more than `[package]`.
                names.entry(folder_of(&s.file_path)).or_insert(name);
            }
        }
        for (folder, name) in names {
            let of_name = crates.by_name.entry(in_code(name));
            of_name.and_modify(|seen| *seen = None).or_insert(Some(folder));
        }
        crates
    }

    /// The crate that code calls `name`. Without any `Cargo.toml`, the folder of the
    /// files `among` that is called so.
    pub fn named(&self, name: &str, among: &[&'a SymbolRec]) -> Crate<'a> {
        if let Some(found) = self.by_name.get(&in_code(name)) {
            return found.map_or(Crate::Several, Crate::In);
        }
        if !self.by_name.is_empty() {
            return Crate::Unknown;
        }
        let folders = among.iter().map(|s| self.folder(&s.file_path));
        let is_called = |folder: &&str| in_code(folder.rsplit('/').next().unwrap_or("")) == in_code(name);
        let found: BTreeSet<&str> = folders.filter(is_called).collect();
        match found.into_iter().collect::<Vec<_>>()[..] {
            [] => Crate::Unknown,
            [only] => Crate::In(only),
            _ => Crate::Several,
        }
    }

    /// The folder of the crate that a file belongs to.
    pub fn folder<'p>(&self, path: &'p str) -> &'p str {
        let mut folder = folder_of(path);
        while !folder.is_empty() && !self.folders.contains(folder) {
            folder = folder_of(folder);
        }
        if self.folders.contains(folder) {
            return folder;
        }
        match path.rfind("/src/") {
            Some(at) => &path[..at],
            None if path.starts_with("src/") => "",
            None => folder_of(path),
        }
    }

    /// Where the file at `path` is.
    pub fn place<'p>(&self, path: &'p str) -> Place<'p> {
        let folder = self.folder(path);
        let inner = path[folder.len()..].trim_start_matches('/');
        let in_src = inner.strip_prefix("src/");
        let mut modules: Vec<&str> = in_src.unwrap_or(inner).trim_end_matches(".rs").split('/').collect();
        if matches!(modules.last(), Some(&("mod" | "lib" | "main"))) {
            modules.pop();
        }
        let mut root = 0;
        let mut parts = inner.split('/');
        let kind = parts.next().filter(|first| OF_OWN_CRATES.contains(first));
        if let (None, Some(kind), Some(second)) = (in_src, kind, parts.next()) {
            let below = path.len() - inner.len() + kind.len() + 1 + second.len();
            if parts.next().is_none() {
                modules.truncate(1);
            }
            root = 1 + usize::from(self.mains.contains(&path[..below]));
        }
        Place { folder, modules, root }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_a_module_of_its_crate() {
        let mut crates = Crates::default();
        let place = |crates: &Crates, path: &str| {
            let found = crates.place(path);
            (found.folder.to_string(), found.modules.join("::"))
        };
        let is = |folder: &str, modules: &str| (folder.to_string(), modules.to_string());
        assert_eq!(place(&crates, "src/lib.rs"), is("", ""));
        assert_eq!(place(&crates, "core/src/store/mod.rs"), is("core", "store"));
        assert_eq!(place(&crates, "core/src/store/load.rs"), is("core", "store::load"));
        // A crate whose files are not in `src`, and the tests of one.
        crates.folders.extend(["core", "tools/make"]);
        assert_eq!(place(&crates, "tools/make/run.rs"), is("tools/make", "run"));
        assert_eq!(place(&crates, "core/tests/shared/mod.rs"), is("core", "tests::shared"));
        // Each file of the tests is a crate, and each folder with a `main.rs`.
        crates.mains.insert("core/tests/big");
        for (path, modules, root) in [
            ("core/tests/all.rs", "tests", 1),
            ("core/tests/shared/mod.rs", "tests::shared", 1),
            ("core/tests/big/main.rs", "tests::big", 2),
            ("core/tests/big/one.rs", "tests::big::one", 2),
            ("core/src/tests/one.rs", "tests::one", 0),
        ] {
            assert_eq!(place(&crates, path), is("core", modules), "{path}");
            assert_eq!(crates.place(path).root, root, "{path}");
        }
    }

    #[test]
    fn the_name_of_a_crate_is_the_one_its_code_uses() {
        let text = "[package]\nversion = \"1\"\nname = \"shop-core\"\n";
        assert_eq!(name_in(text), Some("shop-core"));
        assert_eq!(name_in("[package]\nname.workspace = true\n"), None);
    }
}
