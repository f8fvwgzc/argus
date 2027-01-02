//! The services of a project: the folders a monorepo is made of.
//!
//! [`find`] looks in this order and takes the first that gives two or more:
//! the workspace files at the root (`package.json` `workspaces`,
//! `pnpm-workspace.yaml` `packages`, `go.work` `use`, `Cargo.toml`
//! `[workspace] members`, all four together), then the folders one and two
//! levels down that hold a manifest. Fewer than two is none: a plain project.
//!
//! Only those four files are read, each up to 1 MiB; of everything else only
//! names are looked at. A link is taken only when what it names is inside the
//! root. A folder with a repository of its own is no service ([`is_apart`]): it
//! is listed beside them, with the services it has itself. At most [`FOLDERS_MAX`] folders are looked at and at most
//! [`ENTRIES_MAX`] directory entries are read for one project, so a huge
//! folder costs a bounded time; what lies beyond is not found.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

/// A service: a folder of the project, relative to its root with `/` between
/// its parts, and the name it is shown by.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Service {
    pub name: String,
    pub path: String,
}

/// Services a project lists at most.
pub const SERVICES_MAX: usize = 60;
/// Folders looked at for one project at most (is it a folder inside the root,
/// does it hold a manifest).
pub const FOLDERS_MAX: usize = 2_000;
/// Directory entries read for one project at most.
pub const ENTRIES_MAX: usize = 20_000;
/// A workspace file larger than this is not read.
const FILE_MAX: u64 = 1 << 20;

/// A folder that holds one of these is a package of some kind.
const MANIFESTS: [&str; 8] = [
    "package.json",
    "go.mod",
    "Cargo.toml",
    "pyproject.toml",
    "requirements.txt",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
];

/// Folders the manifest scan does not look into, beside hidden ones.
const SKIPPED: [&str; 5] = ["node_modules", "target", "dist", "build", "vendor"];

/// How much may be looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Limits {
    pub folders: usize,
    pub entries: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            folders: FOLDERS_MAX,
            entries: ENTRIES_MAX,
        }
    }
}

/// The services of the project at `root`; none for a plain project or a
/// folder that is gone.
pub(crate) fn find(root: &Path) -> Vec<Service> {
    find_within(root, Limits::default()).0
}

/// [`find`] under `limits`, and what was looked at: (folders, entries).
pub(crate) fn find_within(root: &Path, limits: Limits) -> (Vec<Service>, (usize, usize)) {
    let Ok(root) = root.canonicalize() else {
        return (Vec::new(), (0, 0));
    };
    let mut look = Look {
        root,
        limits,
        folders: 0,
        entries: 0,
    };
    let mut paths = look.members();
    paths.retain(|path| !is_apart(&look.root, path));
    if paths.len() < 2 {
        paths = look.scan();
    }
    let looked = (look.folders, look.entries);
    if paths.len() < 2 {
        return (Vec::new(), looked);
    }
    (named(paths.into_iter().take(SERVICES_MAX).collect()), looked)
}

/// Whether the folder `rel` in the project at `root` is another repository, or lies in one. In
/// a repository only another clone is one: what has its `.git` elsewhere is a part of it.
pub(crate) fn is_apart(root: &Path, rel: &str) -> bool {
    let is_one = root.join(".git").exists();
    let mut folder = root.to_path_buf();
    rel.split('/').any(|name| {
        folder.push(name);
        let git = folder.join(".git");
        if is_one {
            git.is_dir()
        } else {
            git.exists()
        }
    })
}

/// Name each path by its last part, or by the whole path when two share it.
pub(crate) fn named(paths: Vec<String>) -> Vec<Service> {
    let last = |path: &str| path.rsplit('/').next().unwrap_or(path).to_string();
    let mut times: HashMap<String, usize> = HashMap::new();
    for path in &paths {
        *times.entry(last(path)).or_default() += 1;
    }
    paths
        .into_iter()
        .map(|path| {
            let short = last(&path);
            let name = if times[&short] > 1 { path.clone() } else { short };
            Service { name, path }
        })
        .collect()
}

/// A folder inside a project as its parts: relative, no `.` or `..`, no empty
/// part, no backslash or control character. A leading `./` and a trailing `/`
/// are dropped. `None` for the root itself and for anything else.
pub(crate) fn parts(path: &str) -> Option<Vec<&str>> {
    let mut path = path.trim();
    while let Some(rest) = path.strip_prefix("./") {
        path = rest;
    }
    let path = path.trim_end_matches('/');
    if path.is_empty() || path.starts_with('/') || path.contains(|c: char| c.is_control() || c == '\\') {
        return None;
    }
    let parts: Vec<&str> = path.split('/').collect();
    parts
        .iter()
        .all(|part| !matches!(*part, "" | "." | ".."))
        .then_some(parts)
}

/// The path of the service that holds the folder `rel` (relative to the
/// root): the deepest one when services lie in each other, "" when none does.
pub(crate) fn holding(services: &[Service], rel: &Path) -> String {
    let rel: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    services
        .iter()
        .filter(|s| {
            let of: Vec<&str> = s.path.split('/').collect();
            of.len() <= rel.len() && of.iter().zip(&rel).all(|(a, b)| a == b)
        })
        .max_by_key(|s| s.path.len())
        .map(|s| s.path.clone())
        .unwrap_or_default()
}

/// `name` against one part of a pattern, where `*` stands for any text.
fn part_matches(pattern: &str, name: &str) -> bool {
    let pieces: Vec<&str> = pattern.split('*').collect();
    let [first, middle @ .., last] = &pieces[..] else {
        return pattern == name;
    };
    let Some(mut rest) = name.strip_prefix(first) else {
        return false;
    };
    for piece in middle {
        match rest.find(piece) {
            Some(at) => rest = &rest[at + piece.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

/// True when `pattern` (a path that is left out) covers `path` or a folder
/// above it. `**` stands for no part or for any number of them: at the end it
/// covers everything from there on, before other parts (`**/test/**`) only the
/// paths that have those parts.
fn left_out(pattern: &[&str], path: &str) -> bool {
    let of: Vec<&str> = path.split('/').collect();
    covers(pattern, &of)
}

fn covers(pattern: &[&str], of: &[&str]) -> bool {
    match pattern.split_first() {
        None => true,
        Some((&"**", rest)) => rest.is_empty() || (0..=of.len()).any(|skip| covers(rest, &of[skip..])),
        Some((part, rest)) => of.first().is_some_and(|name| part_matches(part, name)) && covers(rest, &of[1..]),
    }
}

/// What stands between quotes, or the text up to a comment.
fn unquoted(text: &str) -> &str {
    let text = text.trim();
    for quote in ['\'', '"'] {
        if let Some(rest) = text.strip_prefix(quote) {
            return rest.split(quote).next().unwrap_or(rest);
        }
    }
    let text = text.split(" #").next().unwrap_or(text);
    text.trim().trim_end_matches(',').trim()
}

/// `workspaces` of a package.json: a list, or an object with `packages`.
fn package_json(text: &str) -> Vec<String> {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let spaces = &v["workspaces"];
    let list = spaces.as_array().or_else(|| spaces["packages"].as_array());
    let texts = list.into_iter().flatten().filter_map(Value::as_str);
    texts.map(String::from).collect()
}

/// `packages` of a pnpm-workspace.yaml: a block list or `[a, b]` on the line.
fn pnpm_workspace(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut inside = false;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("packages:") {
            let rest = rest.trim();
            inside = !rest.starts_with('[');
            if let Some(list) = rest.strip_prefix('[') {
                let list = list.split(']').next().unwrap_or(list);
                out.extend(list.split(',').map(unquoted).map(String::from));
            }
            continue;
        }
        let item = line.trim();
        if !inside || item.is_empty() || item.starts_with('#') {
            continue;
        }
        match item.strip_prefix('-') {
            Some(rest) => out.push(unquoted(rest).to_string()),
            // The next key ends the list.
            None => inside = line.starts_with([' ', '\t']),
        }
    }
    out.retain(|p| !p.is_empty());
    out
}

/// The `use` folders of a go.work: `use ./a` or a block in round brackets.
fn go_work(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut inside = false;
    for line in text.lines() {
        let line = line.split("//").next().unwrap_or(line).trim();
        if inside {
            match line {
                ")" => inside = false,
                "" => {}
                _ => out.push(unquoted(line).to_string()),
            }
            continue;
        }
        let Some(rest) = line.strip_prefix("use") else {
            continue;
        };
        if !rest.starts_with([' ', '\t', '(']) {
            continue;
        }
        match rest.trim() {
            "(" => inside = true,
            one if !one.starts_with('(') => out.push(unquoted(one).to_string()),
            _ => {}
        }
    }
    out.retain(|p| !p.is_empty());
    out
}

/// `[workspace] members` of a Cargo.toml, and what `exclude` leaves out with
/// a `!` before it.
fn cargo_toml(text: &str) -> Vec<String> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Workspace {
        members: Vec<String>,
        exclude: Vec<String>,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Manifest {
        workspace: Option<Workspace>,
    }
    let Some(w) = toml::from_str::<Manifest>(text).ok().and_then(|m| m.workspace) else {
        return Vec::new();
    };
    let exclude = w.exclude.into_iter().map(|p| format!("!{p}"));
    w.members.into_iter().chain(exclude).collect()
}

/// Reads the patterns out of the text of a workspace file.
type Reader = fn(&str) -> Vec<String>;

/// One search under a root, with what it has looked at so far.
struct Look {
    /// The root with links resolved.
    root: PathBuf,
    limits: Limits,
    folders: usize,
    entries: usize,
}

impl Look {
    fn at(&self, rel: &str) -> PathBuf {
        if rel.is_empty() {
            self.root.clone()
        } else {
            self.root.join(rel)
        }
    }

    /// Count one more folder that is looked at; false when no more may be.
    fn take(&mut self) -> bool {
        if self.folders >= self.limits.folders {
            return false;
        }
        self.folders += 1;
        true
    }

    /// True when `path` is a folder and, with links resolved, inside the root.
    fn stays_inside(&self, path: &Path) -> bool {
        path.canonicalize()
            .is_ok_and(|p| p.is_dir() && p.starts_with(&self.root))
    }

    /// True when `rel` names a folder inside the root.
    fn is_folder(&mut self, rel: &str) -> bool {
        self.take() && self.stays_inside(&self.at(rel))
    }

    fn has_manifest(&mut self, rel: &str) -> bool {
        let dir = self.at(rel);
        self.take() && MANIFESTS.iter().any(|m| dir.join(m).is_file())
    }

    /// The text of the file `name` at the root: a file inside the root of at
    /// most [`FILE_MAX`] bytes.
    fn read(&self, name: &str) -> Option<String> {
        let path = self.root.join(name).canonicalize().ok()?;
        let meta = std::fs::metadata(&path).ok()?;
        if !path.starts_with(&self.root) || !meta.is_file() || meta.len() > FILE_MAX {
            return None;
        }
        std::fs::read_to_string(path).ok()
    }

    /// The folders in `rel` by name, in order. Hidden ones and those `skip`
    /// names are left out; a link counts when it stays inside the root.
    fn folders_in(&mut self, rel: &str, skip: &[&str]) -> Vec<String> {
        if self.entries >= self.limits.entries {
            return Vec::new();
        }
        let Ok(read) = std::fs::read_dir(self.at(rel)) else {
            return Vec::new();
        };
        let mut names = Vec::new();
        for entry in read {
            if self.entries >= self.limits.entries {
                break;
            }
            self.entries += 1;
            let Ok(entry) = entry else { continue };
            let Some(name) = entry.file_name().to_str().map(String::from) else {
                continue;
            };
            if name.starts_with('.') || skip.contains(&name.as_str()) {
                continue;
            }
            let folder = match entry.file_type() {
                Ok(kind) if kind.is_symlink() => self.stays_inside(&entry.path()),
                Ok(kind) => kind.is_dir(),
                Err(_) => false,
            };
            if folder {
                names.push(name);
            }
        }
        names.sort();
        names
    }

    /// The folders the workspace files at the root name.
    fn members(&mut self) -> BTreeSet<String> {
        let readers: [(&str, Reader); 4] = [
            ("package.json", package_json),
            ("pnpm-workspace.yaml", pnpm_workspace),
            ("go.work", go_work),
            ("Cargo.toml", cargo_toml),
        ];
        let mut patterns = Vec::new();
        for (file, reader) in readers {
            if let Some(text) = self.read(file) {
                patterns.extend(reader(&text));
            }
        }
        let mut found = BTreeSet::new();
        for pattern in patterns.iter().filter(|p| !p.starts_with('!')) {
            self.expand(pattern, &mut found);
        }
        for pattern in patterns.iter().filter_map(|p| p.strip_prefix('!')) {
            if let Some(pattern) = parts(pattern) {
                found.retain(|path| !left_out(&pattern, path));
            }
        }
        found
    }

    /// Add the folders `pattern` names: a path, or a path with `*` in one of
    /// its parts, which is every folder there that holds a manifest. A
    /// pattern with `*` in two parts, or with `?`, `[` or `{`, names nothing.
    fn expand(&mut self, pattern: &str, found: &mut BTreeSet<String>) {
        let Some(parts) = parts(pattern) else {
            return;
        };
        if parts.iter().any(|p| p.contains(['?', '[', '{'])) {
            return;
        }
        let wild: Vec<usize> = (0..parts.len()).filter(|i| parts[*i].contains('*')).collect();
        match wild[..] {
            [] => {
                let rel = parts.join("/");
                if self.is_folder(&rel) {
                    found.insert(rel);
                }
            }
            [at] => {
                let before = parts[..at].join("/");
                if !before.is_empty() && !self.is_folder(&before) {
                    return;
                }
                for name in self.folders_in(&before, &["node_modules"]) {
                    if !part_matches(parts[at], &name) {
                        continue;
                    }
                    let rel: Vec<&str> = parts[..at]
                        .iter()
                        .copied()
                        .chain([name.as_str()])
                        .chain(parts[at + 1..].iter().copied())
                        .collect();
                    let rel = rel.join("/");
                    if (at + 1 == parts.len() || self.is_folder(&rel)) && self.has_manifest(&rel) {
                        found.insert(rel);
                    }
                }
            }
            _ => {}
        }
    }

    /// The folders one and two levels down that hold a manifest. A folder
    /// that holds one is not looked into.
    fn scan(&mut self) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        for top in self.folders_in("", &SKIPPED) {
            if self.folders >= self.limits.folders {
                break;
            }
            if is_apart(&self.root, &top) {
                continue;
            }
            if self.has_manifest(&top) {
                found.insert(top);
                continue;
            }
            for sub in self.folders_in(&top, &SKIPPED) {
                let rel = format!("{top}/{sub}");
                if !is_apart(&self.root, &rel) && self.has_manifest(&rel) {
                    found.insert(rel);
                }
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_stars_at_the_start_of_an_exclusion_do_not_cover_everything() {
        let parts = |pattern: &'static str| pattern.split('/').collect::<Vec<_>>();
        // `!**/test/**`, as workspaces of pnpm have it: only what has a part `test`.
        let test = parts("**/test/**");
        assert!(!left_out(&test, "packages/a"));
        assert!(!left_out(&test, "docs"));
        assert!(left_out(&test, "packages/test"));
        assert!(left_out(&test, "test"));
        assert!(left_out(&test, "packages/a/test/fixtures"));
        // At the end the two stars cover all under the folder, and the folder itself.
        assert!(left_out(&parts("apps/**"), "apps/old"));
        assert!(left_out(&parts("apps/**"), "apps"));
        assert!(!left_out(&parts("apps/**"), "libs/a"));
        // A plain path covers itself and what is under it, as before.
        assert!(left_out(&parts("apps/old"), "apps/old"));
        assert!(left_out(&parts("apps/old"), "apps/old/inner"));
        assert!(!left_out(&parts("apps/old"), "apps/new"));
        assert!(left_out(&parts("apps/o*"), "apps/old"));
    }
    use std::fs;

    /// A folder with `files` (path, content) under a temporary folder.
    fn tree(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (path, text) in files {
            let file = dir.path().join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
        dir
    }

    fn found(dir: &tempfile::TempDir) -> Vec<(String, String)> {
        find(dir.path()).into_iter().map(|s| (s.name, s.path)).collect()
    }

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter().map(|(n, p)| (n.to_string(), p.to_string())).collect()
    }

    #[test]
    fn package_json_workspaces_as_a_list_and_as_an_object() {
        let list = tree(&[
            ("package.json", r#"{"name":"shop","workspaces":["apps/*","tools/cli"]}"#),
            ("apps/web/package.json", "{}"),
            ("apps/api/package.json", "{}"),
            // No manifest: a star does not name it.
            ("apps/notes/readme.md", ""),
            ("apps/node_modules/x/package.json", "{}"),
            ("apps/.cache/package.json", "{}"),
            // Named by its path: it needs no manifest.
            ("tools/cli/main.js", ""),
            // Not in the list.
            ("docs/package.json", "{}"),
        ]);
        assert_eq!(
            found(&list),
            pairs(&[("api", "apps/api"), ("web", "apps/web"), ("cli", "tools/cli")])
        );
        let object = tree(&[
            (
                "package.json",
                r#"{"workspaces":{"packages":["packages/*"],"nohoist":["**/x"]}}"#,
            ),
            ("packages/a/package.json", "{}"),
            ("packages/b/package.json", "{}"),
        ]);
        assert_eq!(found(&object), pairs(&[("a", "packages/a"), ("b", "packages/b")]));
    }

    #[test]
    fn pnpm_workspace_block_and_inline_and_what_it_leaves_out() {
        let block = tree(&[
            (
                "pnpm-workspace.yaml",
                "# the packages\npackages:\n  - 'apps/*'\n  - \"libs/**\"  # every one\n  - tools\n  - '!apps/old'\ncatalog:\n  - nothing\n",
            ),
            ("apps/web/package.json", "{}"),
            ("apps/old/package.json", "{}"),
            ("libs/ui/package.json", "{}"),
            ("tools/x.js", ""),
            ("nothing/package.json", "{}"),
        ]);
        assert_eq!(
            found(&block),
            pairs(&[("web", "apps/web"), ("ui", "libs/ui"), ("tools", "tools")])
        );
        let inline = tree(&[
            ("pnpm-workspace.yaml", "packages: ['a', \"b\"]\n"),
            ("a/x", ""),
            ("b/x", ""),
        ]);
        assert_eq!(found(&inline), pairs(&[("a", "a"), ("b", "b")]));
    }

    #[test]
    fn go_work_use_lines_and_blocks() {
        let dir = tree(&[
            (
                "go.work",
                "go 1.22\n\nuse ./gateway\nuse (\n\t./services/orders // the orders\n\t\"./services/users\"\n\t../outside\n)\nreplace example.com/x => ./x\n",
            ),
            ("gateway/go.mod", ""),
            ("services/orders/go.mod", ""),
            ("services/users/go.mod", ""),
            ("x/go.mod", ""),
        ]);
        assert_eq!(
            found(&dir),
            pairs(&[
                ("gateway", "gateway"),
                ("orders", "services/orders"),
                ("users", "services/users")
            ])
        );
    }

    #[test]
    fn cargo_workspace_members_with_a_star_and_exclude() {
        let dir = tree(&[
            (
                "Cargo.toml",
                "[package]\nname = \"root\"\n\n[workspace]\nmembers = [\".\", \"crates/*\", \"xtask\"]\nexclude = [\"crates/old\"]\n",
            ),
            ("crates/core/Cargo.toml", ""),
            ("crates/store/Cargo.toml", ""),
            ("crates/old/Cargo.toml", ""),
            ("crates/notes/readme.md", ""),
            ("xtask/Cargo.toml", ""),
        ]);
        assert_eq!(
            found(&dir),
            pairs(&[("core", "crates/core"), ("store", "crates/store"), ("xtask", "xtask")])
        );
    }

    #[test]
    fn a_star_in_a_name_and_patterns_that_name_nothing() {
        let dir = tree(&[
            (
                "package.json",
                r#"{"workspaces":["svc-*","apps/*/client","a/*/b/*","pkg?","/abs","../up","x\\y"]}"#,
            ),
            ("svc-a/package.json", "{}"),
            ("svc-b/package.json", "{}"),
            ("other/package.json", "{}"),
            ("apps/shop/client/package.json", "{}"),
            ("apps/blog/server/package.json", "{}"),
            ("a/1/b/2/package.json", "{}"),
        ]);
        assert_eq!(
            found(&dir),
            pairs(&[("client", "apps/shop/client"), ("svc-a", "svc-a"), ("svc-b", "svc-b")])
        );
        assert!(part_matches("*", "x") && part_matches("**", "x") && part_matches("a*c", "abc"));
        assert!(part_matches("a*b*c", "a1b2c") && !part_matches("a*b*c", "a1c") && !part_matches("svc-*", "svc"));
        assert!(part_matches("plain", "plain") && !part_matches("plain", "plainer"));
    }

    #[test]
    fn the_workspace_files_are_read_together() {
        let dir = tree(&[
            ("package.json", r#"{"workspaces":["web"]}"#),
            ("Cargo.toml", "[workspace]\nmembers = [\"engine\"]\n"),
            ("web/package.json", "{}"),
            ("engine/Cargo.toml", ""),
            // The scan is not asked: the files gave two.
            ("docs/package.json", "{}"),
        ]);
        assert_eq!(found(&dir), pairs(&[("engine", "engine"), ("web", "web")]));
    }

    #[test]
    fn the_scan_takes_manifest_folders_one_and_two_levels_down() {
        let dir = tree(&[
            ("api/go.mod", ""),
            ("api/internal/tool/go.mod", ""),
            ("web/package.json", "{}"),
            ("services/billing/pyproject.toml", ""),
            ("services/mail/requirements.txt", ""),
            ("services/java/pom.xml", ""),
            ("android/app/build.gradle", ""),
            ("android/lib/build.gradle.kts", ""),
            ("rust/Cargo.toml", ""),
            // Three levels down, a file at the root, and folders that are skipped.
            ("deep/a/b/package.json", "{}"),
            ("readme.md", ""),
            ("node_modules/left-pad/package.json", "{}"),
            ("target/debug/Cargo.toml", ""),
            ("dist/package.json", "{}"),
            ("build/package.json", "{}"),
            ("vendor/lib/go.mod", ""),
            (".venv/pyproject.toml", ""),
            (".hidden/package.json", "{}"),
            ("services/node_modules/package.json", "{}"),
            ("services/.cache/package.json", "{}"),
        ]);
        assert_eq!(
            found(&dir),
            pairs(&[
                ("app", "android/app"),
                ("lib", "android/lib"),
                ("api", "api"),
                ("rust", "rust"),
                ("billing", "services/billing"),
                ("java", "services/java"),
                ("mail", "services/mail"),
                ("web", "web"),
            ])
        );
    }

    #[test]
    fn one_workspace_member_is_not_enough_and_the_scan_decides() {
        let dir = tree(&[
            ("package.json", r#"{"workspaces":["web"]}"#),
            ("web/package.json", "{}"),
            ("api/go.mod", ""),
        ]);
        assert_eq!(found(&dir), pairs(&[("api", "api"), ("web", "web")]));
    }

    #[test]
    fn a_root_with_one_manifest_is_a_plain_project() {
        let alone = tree(&[
            ("package.json", "{\"name\":\"x\"}"),
            ("src/index.js", ""),
            ("readme.md", ""),
        ]);
        assert_eq!(found(&alone), Vec::new());
        // One folder with a manifest beside the root's is still not two.
        let one = tree(&[("Cargo.toml", "[package]\nname=\"x\"\n"), ("fuzz/Cargo.toml", "")]);
        assert_eq!(found(&one), Vec::new());
        assert_eq!(find(Path::new("/nonexistent/argus/no-such-folder")), Vec::new());
    }

    #[test]
    fn two_with_the_same_last_name_are_named_by_their_paths() {
        let dir = tree(&[
            ("apps/api/package.json", "{}"),
            ("services/api/go.mod", ""),
            ("services/mail/go.mod", ""),
        ]);
        assert_eq!(
            found(&dir),
            pairs(&[
                ("apps/api", "apps/api"),
                ("services/api", "services/api"),
                ("mail", "services/mail")
            ])
        );
    }

    #[test]
    fn at_most_sixty_services() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..70 {
            let folder = dir.path().join(format!("svc-{i:02}"));
            fs::create_dir(&folder).unwrap();
            fs::write(folder.join("go.mod"), "").unwrap();
        }
        let all = find(dir.path());
        assert_eq!(all.len(), SERVICES_MAX);
        assert_eq!((all[0].path.as_str(), all[59].path.as_str()), ("svc-00", "svc-59"));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_that_leaves_the_root_is_not_followed() {
        use std::os::unix::fs::symlink;
        let outside = tree(&[
            ("pkg/package.json", "{}"),
            ("many/one/package.json", "{}"),
            ("many/two/package.json", "{}"),
        ]);
        let dir = tree(&[
            ("api/go.mod", ""),
            ("web/package.json", "{}"),
            ("real/inner/go.mod", ""),
        ]);
        let root = dir.path();
        // To a package outside, to a folder of packages outside, and to one inside.
        symlink(outside.path().join("pkg"), root.join("linked")).unwrap();
        symlink(outside.path().join("many"), root.join("group")).unwrap();
        symlink(root.join("real/inner"), root.join("inner")).unwrap();
        assert_eq!(
            found(&dir),
            pairs(&[
                ("api", "api"),
                ("inner", "inner"),
                ("real/inner", "real/inner"),
                ("web", "web")
            ])
        );

        // The same for what a workspace file names, and for the file itself.
        let ws = tree(&[("a/package.json", "{}"), ("b/package.json", "{}")]);
        symlink(outside.path().join("pkg"), ws.path().join("c")).unwrap();
        symlink(outside.path().join("many"), ws.path().join("stolen")).unwrap();
        fs::write(
            ws.path().join("package.json"),
            r#"{"workspaces":["a","b","c","stolen/*","stolen/one"]}"#,
        )
        .unwrap();
        assert_eq!(found(&ws), pairs(&[("a", "a"), ("b", "b")]));
        // A workspace file that is a link to one outside is not read: its two
        // folders are there, and still only the scan speaks.
        let names = tree(&[("package.json", r#"{"workspaces":["only/a","only/b"]}"#)]);
        let file = tree(&[
            ("only/a/x", ""),
            ("only/b/x", ""),
            ("one/go.mod", ""),
            ("two/go.mod", ""),
        ]);
        symlink(names.path().join("package.json"), file.path().join("package.json")).unwrap();
        assert_eq!(found(&file), pairs(&[("one", "one"), ("two", "two")]));
    }

    #[test]
    fn a_repository_in_the_folder_is_none_of_its_services() {
        let dir = tree(&[
            ("api/.git/HEAD", ""),
            ("api/go.mod", ""),
            ("web/.git/HEAD", ""),
            ("web/client/package.json", "{}"),
            ("web/server/go.mod", ""),
            ("group/ui/.git/HEAD", ""),
            ("group/ui/package.json", "{}"),
            ("group/docs/package.json", "{}"),
            ("tools/go.mod", ""),
        ]);
        let own = pairs(&[("docs", "group/docs"), ("tools", "tools")]);
        assert_eq!(found(&dir), own);
        // Nor is one that a workspace file of the folder names.
        let named = r#"{"workspaces":["api","web/client","group/*","tools"]}"#;
        fs::write(dir.path().join("package.json"), named).unwrap();
        assert_eq!(found(&dir), own);

        // A submodule has its `.git` elsewhere and is a part of the repository; a clone is not.
        let one = tree(&[
            (".git/HEAD", ""),
            ("api/.git", "gitdir: ../.git/modules/api\n"),
            ("api/go.mod", ""),
            ("clone/.git/HEAD", ""),
            ("clone/go.mod", ""),
            ("web/package.json", "{}"),
        ]);
        assert_eq!(found(&one), pairs(&[("api", "api"), ("web", "web")]));
    }

    #[test]
    fn a_huge_folder_is_looked_at_up_to_the_bound() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..40 {
            let top = dir.path().join(format!("group-{i:02}"));
            for j in 0..10 {
                let sub = top.join(format!("s{j}"));
                fs::create_dir_all(&sub).unwrap();
                fs::write(sub.join("go.mod"), "").unwrap();
                fs::write(top.join(format!("file-{j}")), "").unwrap();
            }
        }
        // All of it: 40 + 400 folders, 40 + 40 * 20 entries.
        let (all, looked) = find_within(dir.path(), Limits::default());
        assert_eq!((all.len(), looked), (SERVICES_MAX, (440, 840)));
        // Under a bound it stops there, with what it found so far.
        let small = Limits {
            folders: 25,
            entries: 100,
        };
        let (some, looked) = find_within(dir.path(), small);
        assert!(looked.0 <= 25 && looked.1 <= 100, "{looked:?}");
        assert!(some.len() < SERVICES_MAX && some.iter().all(|s| s.path.starts_with("group-")));
        // What one project may cost at most.
        assert_eq!((FOLDERS_MAX, ENTRIES_MAX), (2_000, 20_000));
    }

    #[test]
    fn parts_of_a_folder_inside_a_project() {
        assert_eq!(parts("./apps/api/"), Some(vec!["apps", "api"]));
        assert_eq!(parts("  web "), Some(vec!["web"]));
        for bad in ["", ".", "./", "/abs", "a//b", "a/../b", "..", "a/./b", "a\\b", "a\nb"] {
            assert_eq!(parts(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_service_that_holds_a_folder() {
        let services = named(vec!["apps".into(), "apps/api".into(), "web".into()]);
        let of = |rel: &str| holding(&services, Path::new(rel));
        assert_eq!(of("apps/api/src"), "apps/api");
        assert_eq!(of("apps/api"), "apps/api");
        assert_eq!(of("apps/apiary"), "apps");
        assert_eq!(of("web"), "web");
        assert_eq!(of("webs"), "");
        assert_eq!(of(""), "");
        assert_eq!(of("docs"), "");
    }
}
