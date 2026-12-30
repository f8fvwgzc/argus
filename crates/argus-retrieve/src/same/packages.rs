//! Which package a file belongs to, and whether one package can use another.
//! Read from the manifests on disk when two files are not in one package.

use argus_core::inside::read_inside;
use argus_core::lang;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

/// Manifests of a language. One that starts with a dot is the end of a name.
fn manifests(family: &str) -> &'static [&'static str] {
    match family {
        lang::RUST => &["Cargo.toml"],
        lang::TYPESCRIPT => &["package.json"],
        // A service is often only a folder with what it installs.
        lang::PYTHON => &["pyproject.toml", "setup.py", "setup.cfg", "requirements.txt", "Pipfile"],
        lang::GO => &["go.mod"],
        lang::JAVA | lang::KOTLIN | lang::SCALA | lang::GROOVY => {
            &["pom.xml", "build.gradle", "build.gradle.kts", "build.sbt"]
        }
        lang::CSHARP | lang::FSHARP => &[".csproj", ".fsproj"],
        lang::PHP => &["composer.json"],
        lang::SWIFT => &["Package.swift"],
        lang::DART => &["pubspec.yaml"],
        lang::ELIXIR => &["mix.exs"],
        // Of the others nothing is known: the repository is one package.
        _ => &[],
    }
}

/// The packages of a repository, as far as they were asked for.
pub(super) struct Packages<'a> {
    root: &'a Path,
    /// Folder of the package of a folder, by language.
    of: RefCell<HashMap<(String, &'static str), String>>,
    /// Folder and manifest of each package of a language.
    all: RefCell<HashMap<&'static str, BTreeMap<String, Manifest>>>,
    /// Folders of the packages that the one of a folder depends on, directly or
    /// through others, by language.
    used: RefCell<HashMap<(String, &'static str), BTreeSet<String>>>,
}

#[derive(Clone, Default)]
struct Manifest {
    /// Its file name.
    file: String,
    name: String,
    text: String,
    words: HashSet<String>,
}

/// The words of a manifest, so that most packages it does not name are told
/// without a search through its text.
fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    let parts = text.split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_');
    parts.map(|w| w.replace('_', "-").to_lowercase())
}

/// How two places are to each other, for the one that would use the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Way {
    SamePackage,
    /// Its package depends on that of the other, directly or through others.
    Depends,
    None,
}

fn text_inside(root: &Path, path: &Path) -> Option<String> {
    String::from_utf8(read_inside(root, path).ok()?).ok()
}

fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// The program a file of Rust belongs to when it is one of its own, which no
/// other code can import: a binary of `src/bin`, by its name, or a `main.rs`.
/// Which other files a `main.rs` declares as its modules is not known.
pub(super) fn program_of<'p>(path: &'p str, family: &str) -> Option<&'p str> {
    if family != lang::RUST {
        return None;
    }
    let bin = path
        .match_indices("src/bin/")
        .find(|(at, _)| *at == 0 || path[..*at].ends_with('/'));
    if let Some((at, mark)) = bin {
        let rest = &path[at + mark.len()..];
        let name = rest.split('/').next().unwrap_or(rest);
        let end = at + mark.len() + name.strip_suffix(".rs").unwrap_or(name).len();
        return Some(&path[..end]);
    }
    (path == "main.rs" || path.ends_with("/main.rs")).then_some(path)
}

impl<'a> Packages<'a> {
    pub fn new(root: &'a Path) -> Packages<'a> {
        Packages {
            root,
            of: RefCell::default(),
            all: RefCell::default(),
            used: RefCell::default(),
        }
    }

    fn manifest_in(&self, folder: &str, family: &str) -> Option<String> {
        let dir = self.root.join(folder);
        manifests(family).iter().find_map(|name| {
            if !name.starts_with('.') {
                return dir.join(name).is_file().then(|| name.to_string());
            }
            let mut found: Vec<String> = std::fs::read_dir(&dir)
                .ok()?
                .filter_map(|e| e.ok()?.file_name().into_string().ok())
                .filter(|n| n.ends_with(name))
                .collect();
            found.sort();
            found.into_iter().next()
        })
    }

    /// The folder of the package that `path` is in, "" for the repository.
    fn package_of(&self, path: &str, family: &'static str) -> String {
        let here = folder(path);
        let key = (here.to_string(), family);
        if let Some(known) = self.of.borrow().get(&key) {
            return known.clone();
        }
        let found = match self.manifest_in(here, family) {
            Some(_) => here.to_string(),
            None if here.is_empty() => String::new(),
            None => self.package_of(here, family),
        };
        self.of.borrow_mut().insert(key, found.clone());
        found
    }

    /// How code in `from` can use what is in `to`. `paths` are all files of the
    /// language.
    pub fn way<'p>(&self, from: &str, to: &str, family: &'static str, paths: impl Iterator<Item = &'p str>) -> Way {
        let (from, to) = (self.package_of(from, family), self.package_of(to, family));
        if from == to {
            return Way::SamePackage;
        }
        if !self.all.borrow().contains_key(family) {
            let folders: BTreeSet<String> = paths.map(|p| self.package_of(p, family)).collect();
            let all = folders
                .into_iter()
                .filter_map(|f| Some((f.clone(), self.read(&f, family)?)));
            let all = all.collect();
            self.all.borrow_mut().insert(family, all);
        }
        let key = (from, family);
        if !self.used.borrow().contains_key(&key) {
            let used = self.used_by(&key.0, family);
            self.used.borrow_mut().insert(key.clone(), used);
        }
        match self.used.borrow()[&key].contains(&to) {
            true => Way::Depends,
            false => Way::None,
        }
    }

    fn used_by(&self, package: &str, family: &str) -> BTreeSet<String> {
        let all = self.all.borrow();
        let all = &all[family];
        let mut reached = BTreeSet::from([package.to_string()]);
        let mut next = vec![package.to_string()];
        while let Some(here) = next.pop() {
            let Some(manifest) = all.get(&here) else { continue };
            // The modules of a Go workspace use each other without naming them.
            let joined = match family {
                lang::GO => self.workspace_of(&here),
                _ => Vec::new(),
            };
            for (other, of_other) in all {
                let uses = joined.contains(other) || depends_on(manifest, of_other, family);
                if !reached.contains(other) && uses {
                    reached.insert(other.clone());
                    next.push(other.clone());
                }
            }
        }
        reached
    }

    /// The folders of the modules of the nearest `go.work` at or above the module
    /// in `folder`, when it names that one.
    fn workspace_of(&self, folder: &str) -> Vec<String> {
        let mut at = folder;
        let text = loop {
            if let Some(text) = text_inside(self.root, &Path::new(at).join("go.work")) {
                break text;
            }
            if at.is_empty() {
                return Vec::new();
            }
            at = self::folder(at);
        };
        let mut used = Vec::new();
        let mut block = false;
        for line in text.lines() {
            let line = line.split("//").next().unwrap_or("").trim();
            let written = match line.strip_prefix("use") {
                Some(rest) if rest.trim() == "(" => {
                    block = true;
                    continue;
                }
                Some(rest) if rest.starts_with([' ', '\t']) => rest.trim(),
                _ if line == ")" => {
                    block = false;
                    continue;
                }
                _ if block => line,
                _ => continue,
            };
            used.extend(joined(at, written.trim_matches('"')));
        }
        match used.iter().any(|u| u == folder) {
            true => used,
            false => Vec::new(),
        }
    }

    fn read(&self, folder: &str, family: &str) -> Option<Manifest> {
        let file = self.manifest_in(folder, family)?;
        let text = text_inside(self.root, &Path::new(folder).join(&file))?;
        let of_folder = || folder.rsplit('/').next().unwrap_or("").to_string();
        let name = match file.rsplit('.').next().unwrap_or("") {
            "toml" => line_value(&text, "name", "="),
            "json" => quoted_after(&text, "\"name\""),
            "mod" => text
                .lines()
                .find_map(|l| Some(l.strip_prefix("module ")?.trim().to_string())),
            // The first one may be that of the parent.
            "xml" => {
                let own = text.split("</parent>").last().unwrap_or(&text);
                between(own, "<artifactId>", "</artifactId>")
            }
            "yaml" => line_value(&text, "name", ":"),
            "csproj" | "fsproj" => Some(file.clone()),
            _ => None,
        };
        Some(Manifest {
            name: name.unwrap_or_else(of_folder),
            file,
            words: words(&text).collect(),
            text,
        })
    }
}

/// `folder` and the relative folder written behind it, with `..` taken back. None
/// when it leads out of the repository or is absolute.
fn joined(folder: &str, written: &str) -> Option<String> {
    if written.starts_with('/') || written.is_empty() {
        return None;
    }
    let mut parts: Vec<&str> = folder.split('/').filter(|p| !p.is_empty()).collect();
    for part in written.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

fn line_value(text: &str, key: &str, sign: &str) -> Option<String> {
    let value = text
        .lines()
        .find_map(|l| l.trim().strip_prefix(key)?.trim_start().strip_prefix(sign))?;
    Some(value.trim().trim_matches(['"', '\'']).to_string())
}

fn quoted_after(text: &str, key: &str) -> Option<String> {
    let after = &text[text.find(key)? + key.len()..];
    after.split('"').nth(1).map(str::to_string)
}

fn between(text: &str, from: &str, to: &str) -> Option<String> {
    let after = &text[text.find(from)? + from.len()..];
    Some(after[..after.find(to)?].trim().to_string())
}

/// Whether a manifest names another package as one it uses.
fn depends_on(manifest: &Manifest, other: &Manifest, family: &str) -> bool {
    let (text, name) = (manifest.text.as_str(), other.name.as_str());
    if name.is_empty() || !words(name).all(|w| manifest.words.contains(&w)) {
        return false;
    }
    match family {
        // `pay-core = { path = ".." }`, `pay_core.workspace = true`,
        // `core = { package = "pay-core" }`, `[dependencies.pay-core]`
        lang::RUST => {
            let same = |written: &str| written.trim().trim_matches('"').replace('_', "-") == name.replace('_', "-");
            let mut in_dependencies = false;
            text.lines().any(|line| {
                let line = line.trim();
                if let Some(section) = line.strip_prefix('[') {
                    let section = section.trim_end_matches(']');
                    in_dependencies = section.ends_with("dependencies");
                    return section.rsplit_once("dependencies.").is_some_and(|(_, n)| same(n));
                }
                let key = line.split(['=', '.']).next().unwrap_or("");
                let renamed = line.split("package").nth(1).and_then(|r| r.split('"').nth(1));
                in_dependencies && (same(key) || renamed.is_some_and(same))
            })
        }
        lang::TYPESCRIPT | lang::PHP => {
            let key = format!("\"{name}\"");
            text.match_indices(&key)
                .any(|(at, _)| text[at + key.len()..].trim_start().starts_with(':'))
        }
        // `-e ../orders`, `orders>=1.2`
        lang::PYTHON if manifest.file == "requirements.txt" => text.lines().any(|line| {
            let line = line.trim().trim_start_matches("-e").trim();
            let written = line
                .split([' ', '<', '>', '=', '[', ';', '~', '!', '@'])
                .next()
                .unwrap_or("");
            let written = written.trim_end_matches('/').rsplit('/').next().unwrap_or("");
            written.replace('_', "-").eq_ignore_ascii_case(&name.replace('_', "-"))
        }),
        lang::PYTHON => {
            text.split(['"', '\'']).any(|part| {
                let written = part
                    .split([' ', '<', '>', '=', '[', ';', '~', '!', '@'])
                    .next()
                    .unwrap_or("");
                written.replace('_', "-").eq_ignore_ascii_case(&name.replace('_', "-")) && text.contains("dependencies")
            }) && line_value(text, "name", "=").as_deref() != Some(name)
        }
        lang::GO => text
            .lines()
            .any(|l| !l.starts_with("module ") && l.split_whitespace().any(|w| w == name)),
        lang::CSHARP | lang::FSHARP => text.contains(&format!("{name}\"")),
        lang::DART | lang::SWIFT | lang::ELIXIR => text.contains(name),
        _ => [
            format!("<artifactId>{name}</artifactId>"),
            format!(":{name}\""),
            format!(":{name}'"),
        ]
        .iter()
        .any(|w| text.contains(w)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, files: &[(&str, &str)]) {
        for (path, text) in files {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
    }

    #[test]
    fn a_package_uses_what_it_depends_on() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            &[
                ("Cargo.toml", "[workspace]\nmembers = [\"a\", \"b\", \"c\"]\n"),
                ("a/Cargo.toml", "[package]\nname = \"shop-a\"\n\n[dependencies]\nshop-b = { path = \"../b\" }\n"),
                ("b/Cargo.toml", "[package]\nname = \"shop-b\"\n\n[dependencies]\nshop_c.workspace = true\n"),
                ("c/Cargo.toml", "[package]\nname = \"shop-c\"\n"),
                ("web/one/package.json", "{ \"name\": \"one\", \"dependencies\": { \"@shop/ui\": \"1\" } }"),
                ("web/ui/package.json", "{ \"name\": \"@shop/ui\" }"),
                ("svc/pay/pom.xml", "<project><parent><artifactId>all</artifactId></parent><artifactId>pay</artifactId></project>"),
                ("svc/web/pom.xml", "<project><artifactId>web</artifactId><dependency><artifactId>pay</artifactId></dependency></project>"),
                ("net/Api/Api.csproj", "<ProjectReference Include=\"..\\Core\\Core.csproj\" />"),
                ("net/Core/Core.csproj", "<Project />"),
            ],
        );
        let packages = Packages::new(dir.path());
        let rust = ["a/src/x.rs", "b/src/y.rs", "c/src/z.rs"];
        let way = |from, to| packages.way(from, to, lang::RUST, rust.into_iter());
        assert_eq!(way("a/src/x.rs", "a/src/deep/w.rs"), Way::SamePackage);
        assert_eq!(way("a/src/x.rs", "b/src/y.rs"), Way::Depends);
        assert_eq!(way("a/src/x.rs", "c/src/z.rs"), Way::Depends);
        assert_eq!(way("c/src/z.rs", "a/src/x.rs"), Way::None);
        for (family, uses, used) in [
            (lang::TYPESCRIPT, "web/one/src/a.tsx", "web/ui/src/b.tsx"),
            (lang::JAVA, "svc/web/src/A.java", "svc/pay/src/B.java"),
            (lang::CSHARP, "net/Api/A.cs", "net/Core/B.cs"),
        ] {
            let paths = [uses, used];
            assert_eq!(
                packages.way(uses, used, family, paths.into_iter()),
                Way::Depends,
                "{family}"
            );
            assert_eq!(
                packages.way(used, uses, family, paths.into_iter()),
                Way::None,
                "{family}"
            );
        }
        // Nothing is known of the packages of C: the repository is one.
        assert_eq!(
            packages.way("a/x.c", "b/y.c", lang::C, [].into_iter()),
            Way::SamePackage
        );
    }

    #[test]
    fn the_modules_of_a_go_workspace_use_each_other() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            &[
                ("go.work", "go 1.22\n\nuse (\n\t./app // the server\n\t\"./lib\"\n)\n"),
                ("app/go.mod", "module example.com/app\n"),
                ("lib/go.mod", "module example.com/lib\n"),
                ("tools/go.mod", "module example.com/tools\n"),
            ],
        );
        let packages = Packages::new(dir.path());
        let go = ["app/a.go", "lib/l.go", "tools/t.go"];
        let way = |from, to| packages.way(from, to, lang::GO, go.into_iter());
        assert_eq!(way("app/a.go", "lib/l.go"), Way::Depends);
        assert_eq!(way("lib/l.go", "app/a.go"), Way::Depends);
        // Not one of the workspace.
        assert_eq!(way("app/a.go", "tools/t.go"), Way::None);
        assert_eq!(way("tools/t.go", "lib/l.go"), Way::None);
    }
}
