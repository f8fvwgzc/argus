//! Which folder of the repository an import path of Go stands for, in files that no
//! `go.mod` covers ([`crate::go`] reads it where there is one).
//!
//! Where a module starts is then told by the imports: the path that most of them
//! have in front of a folder that is there is the one of the module. A package of a
//! library can be called like a folder (`redis`), and must not be taken for it.

use crate::go::Package;
use argus_core::go::is_standard;
use std::collections::{BTreeMap, BTreeSet};

/// Imports that end in folders of the repository, of which each alone can be chance.
const ENOUGH: usize = 2;

#[derive(Default)]
pub(crate) struct Modules<'a> {
    /// Every folder with files of Go, by its last part.
    folders: BTreeMap<&'a str, Vec<&'a str>>,
    /// The folder a module is in -> its path.
    paths: BTreeMap<&'a str, &'a str>,
}

/// How many parts two paths have in common at their end.
fn shared(path: &str, folder: &str) -> usize {
    let pairs = path.rsplit('/').zip(folder.rsplit('/'));
    pairs.take_while(|(a, b)| a == b && !a.is_empty()).count()
}

/// A path without its last parts; "" when nothing is left.
fn without(path: &str, parts: usize) -> &str {
    let mut left = path;
    for _ in 0..parts {
        left = left.rsplit_once('/').map_or("", |(before, _)| before);
    }
    left
}

fn first(path: &str) -> &str {
    path.split('/').next().unwrap_or(path)
}

fn last(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn is_in(path: &str, folder: &str) -> bool {
    folder.is_empty()
        || path
            .strip_prefix(folder)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

impl<'a> Modules<'a> {
    pub fn new(all: &BTreeSet<&'a str>, imported: &BTreeSet<&'a str>) -> Modules<'a> {
        let mut folders: BTreeMap<&'a str, Vec<&'a str>> = BTreeMap::new();
        for folder in all.iter().copied() {
            folders.entry(last(folder)).or_default().push(folder);
        }
        // (folder of the module, its path) -> the folders that are imported so.
        let mut seen: BTreeMap<(&'a str, &'a str), BTreeSet<&'a str>> = BTreeMap::new();
        for path in imported.iter().copied().filter(|path| !is_standard(path)) {
            for folder in folders.get(last(path)).into_iter().flatten().copied() {
                let parts = shared(path, folder);
                let module = (without(folder, parts), without(path, parts));
                seen.entry(module).or_default().insert(folder);
            }
        }
        let mut best: BTreeMap<&'a str, Vec<(&'a str, usize)>> = BTreeMap::new();
        for ((root, path), found) in seen {
            // A path without a host can only be one of the repository.
            let is_local = !path.is_empty() && !first(path).contains('.');
            if is_local || found.len() >= ENOUGH {
                best.entry(root).or_default().push((path, found.len()));
            }
        }
        let paths = best.into_iter().filter_map(|(root, mut all)| {
            all.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
            match all[..] {
                [(path, _)] => Some((root, path)),
                [(path, most), (_, next), ..] if most > next => Some((root, path)),
                _ => None,
            }
        });
        Modules {
            paths: paths.collect(),
            folders,
        }
    }

    /// The folder an import path stands for, and whether that is sure.
    pub fn folder(&self, path: &'a str) -> Package<'a> {
        if is_standard(path) {
            return Package::Outside;
        }
        let around = self.paths.iter().filter(|(_, module)| is_in(path, module));
        if let Some((root, module)) = around.max_by_key(|(_, module)| module.len()) {
            let inner = path[module.len()..].trim_start_matches('/');
            let parts = [*root, inner].into_iter().filter(|p| !p.is_empty());
            let folder = parts.collect::<Vec<_>>().join("/");
            let mut called = self.folders.get(last(&folder)).into_iter().flatten();
            return match called.find(|f| **f == folder) {
                Some(folder) => Package::Folder {
                    path: folder,
                    sure: true,
                },
                None => Package::Outside,
            };
        }
        // No module that is known. What is in one is only imported by its path.
        let is_known = |folder: &str| self.paths.keys().any(|root| is_in(folder, root));
        let near = self.folders.get(last(path)).into_iter().flatten();
        let near = near.filter(|f| !is_known(f)).map(|f| (shared(path, f), *f));
        let mut near: Vec<(usize, &'a str)> = near.collect();
        let most = near.iter().map(|(parts, _)| *parts).max();
        near.retain(|(parts, _)| Some(*parts) == most);
        match near.as_slice() {
            // Files at the top of the repository: their package can have any name.
            [] if self.paths.is_empty() && self.folders.contains_key("") => Package::Unknown(path),
            [] => Package::Outside,
            // More than one part in common is hardly chance.
            [(parts, folder)] if *parts >= ENOUGH => Package::Folder {
                path: folder,
                sure: true,
            },
            [(_, folder)] => Package::Guessed(folder),
            _ => Package::Unknown(path),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn modules<'a>(folders: &[&'a str], imported: &[&'a str]) -> Modules<'a> {
        Modules::new(&folders.iter().copied().collect(), &imported.iter().copied().collect())
    }

    #[test]
    fn the_path_of_a_module_is_what_its_imports_have_in_front() {
        let folders = ["", "store", "web/api", "redis"];
        let imported = [
            "example.com/shop/store",
            "example.com/shop/web/api",
            "github.com/go-redis/redis",
            "net/http",
        ];
        let m = modules(&folders, &imported);
        assert_eq!(
            m.folder("example.com/shop/store"),
            Package::Folder {
                path: "store",
                sure: true
            }
        );
        assert_eq!(
            m.folder("example.com/shop/web/api"),
            Package::Folder {
                path: "web/api",
                sure: true
            }
        );
        assert_eq!(m.folder("example.com/shop"), Package::Folder { path: "", sure: true });
        // It is called like a folder, and is not one.
        assert_eq!(m.folder("github.com/go-redis/redis"), Package::Outside);
        assert_eq!(m.folder("example.com/shop/missing"), Package::Outside);
        assert_eq!(m.folder("example.com/shopping/store"), Package::Outside);
        assert_eq!(m.folder("example.org/other/web/api"), Package::Outside);
    }

    #[test]
    fn a_module_can_be_in_a_folder_of_the_repository() {
        let folders = ["backend", "backend/store", "backend/web"];
        let m = modules(&folders, &["shop/store", "shop/web"]);
        assert_eq!(
            m.folder("shop/web"),
            Package::Folder {
                path: "backend/web",
                sure: true
            }
        );
        assert_eq!(
            m.folder("shop"),
            Package::Folder {
                path: "backend",
                sure: true
            }
        );
    }

    #[test]
    fn the_standard_library_is_no_folder() {
        let m = modules(&["http", "shop/log"], &["net/http", "log"]);
        for path in ["net/http", "log", "log/slog", "encoding/json"] {
            assert_eq!(m.folder(path), Package::Outside, "{path}");
        }
    }

    #[test]
    fn one_import_alone_is_a_guess() {
        let m = modules(&["pkg/redis"], &["github.com/go-redis/redis"]);
        assert_eq!(m.folder("github.com/go-redis/redis"), Package::Guessed("pkg/redis"));
        let two = modules(&["a/redis", "b/redis"], &["github.com/go-redis/redis"]);
        assert_eq!(
            two.folder("github.com/go-redis/redis"),
            Package::Unknown("github.com/go-redis/redis")
        );
        // As with one folder of two parts, which is hardly chance.
        let m = modules(&["pkg/store"], &["example.com/shop/pkg/store"]);
        assert_eq!(
            m.folder("example.com/shop/pkg/store"),
            Package::Folder {
                path: "pkg/store",
                sure: true
            }
        );
    }
}
