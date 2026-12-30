//! The symbols of the graph, ready to be asked for a line or a name, and the
//! source files behind them.

use crate::names::{language, Language};
use argus_core::inside::{open_inside, read_inside};
use argus_core::{content_hash, kind, SymbolRec};
use serde::Deserialize;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};

/// Largest source file that is read for a line or a hash.
const MAX_SOURCE: u64 = 8 << 20;

/// Hash of the text of a symbol as its file holds it now: its lines, without the
/// line ends. `None` when the file cannot be read or no longer has those lines.
///
/// `SymbolRec::body` is cut at 4,000 bytes and cannot tell a change behind that.
pub fn text_hash(root: &Path, symbol: &SymbolRec) -> Option<String> {
    Sources::new(root).hash(symbol)
}

/// [`text_hash`] for many symbols: each file is read once, so the answers are
/// those of the moment it was first asked for.
pub fn text_hashes(root: &Path) -> impl Fn(&SymbolRec) -> Option<String> {
    let sources = RefCell::new(Sources::new(root));
    move |symbol| sources.borrow_mut().hash(symbol)
}

/// Source files under one folder, each read once.
pub(crate) struct Sources {
    root: PathBuf,
    files: HashMap<String, Option<Vec<String>>>,
}

impl Sources {
    pub fn new(root: &Path) -> Sources {
        Sources {
            root: root.canonicalize().unwrap_or_else(|_| root.to_path_buf()),
            files: HashMap::new(),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The lines of a file, or `None`: too large, not text, or outside the folder through a link.
    pub fn lines(&mut self, path: &str) -> Option<&[String]> {
        if !self.files.contains_key(path) {
            let lines = self.load(path);
            self.files.insert(path.to_string(), lines);
        }
        self.files.get(path)?.as_deref()
    }

    fn load(&self, path: &str) -> Option<Vec<String>> {
        let mut file = open_inside(&self.root, path).ok()?;
        if !file.metadata().is_ok_and(|m| m.len() <= MAX_SOURCE) {
            return None;
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).ok()?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        Some(text.lines().map(str::to_string).collect())
    }

    pub fn line(&mut self, path: &str, number: i64) -> Option<&str> {
        let at = usize::try_from(number).ok()?.checked_sub(1)?;
        self.lines(path)?.get(at).map(String::as_str)
    }

    /// The lines `first..=last`, or `None` when the file is shorter.
    pub fn part(&mut self, path: &str, first: i64, last: i64) -> Option<&[String]> {
        let (first, last) = (
            usize::try_from(first).ok()?.checked_sub(1)?,
            usize::try_from(last).ok()?,
        );
        self.lines(path)?.get(first..last)
    }

    /// See [`text_hash`]. The text of a module is its whole file: some parsers
    /// count the empty line behind the last line end as its last line.
    pub fn hash(&mut self, symbol: &SymbolRec) -> Option<String> {
        let lines = match symbol.kind == kind::MODULE {
            true => self.lines(&symbol.file_path)?,
            false => self.part(&symbol.file_path, symbol.start_line, symbol.end_line)?,
        };
        Some(content_hash(lines.join("\n").as_bytes()))
    }

    /// When the file was last written, in milliseconds since 1970.
    pub fn written_at(&self, path: &str) -> Option<i64> {
        let time = self.root.join(path).metadata().ok()?.modified().ok()?;
        let since = time.duration_since(std::time::UNIX_EPOCH).ok()?;
        i64::try_from(since.as_millis()).ok()
    }
}

/// The functions of one file, by line.
#[derive(Default)]
struct FileSymbols {
    /// Functions and methods, by first line, the longer one first.
    callables: Vec<u32>,
    /// For each of them, the place in `callables` of the one it is written in.
    outer: Vec<Option<u32>>,
    types: Vec<u32>,
    constants: Vec<u32>,
    module: Option<u32>,
}

/// The symbols of a repository.
pub(crate) struct Code<'a> {
    pub symbols: &'a [SymbolRec],
    files: BTreeMap<&'a str, FileSymbols>,
    by_name: HashMap<&'a str, Vec<u32>>,
    /// Types by their name.
    types: HashMap<&'a str, Vec<u32>>,
    /// Files by their own name, without folders.
    by_file_name: HashMap<&'a str, Vec<&'a str>>,
    /// Crate name to the folder its modules are in and its first file.
    crates: HashMap<String, Vec<CrateRoot>>,
    /// Module path of each `go.mod` and its folder, the longest path first.
    go_modules: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CrateRoot {
    /// With a slash at the end, or "".
    folder: String,
    file: String,
    /// Folder of the `Cargo.toml`, with a slash at the end, or "".
    package: String,
}

pub(crate) fn is_callable(symbol: &SymbolRec) -> bool {
    symbol.kind == kind::FUNCTION || symbol.kind == kind::METHOD
}

fn is_type(symbol: &SymbolRec) -> bool {
    [kind::CLASS, kind::ENUM, kind::TYPE, kind::INTERFACE].contains(&symbol.kind.as_str())
}

/// True for the symbol of a Rust `impl` block whose type is defined in another file.
fn is_block(symbol: &SymbolRec) -> bool {
    let mut words = symbol
        .body
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty());
    language(&symbol.file_path) == Language::Rust && words.find(|w| *w != "unsafe") == Some("impl")
}

/// `type Rows = Vec<Row>;` and `type Item = u8;` in a block: names for a type, and none of their own.
fn is_alias(symbol: &SymbolRec) -> bool {
    symbol.kind == kind::TYPE && language(&symbol.file_path) == Language::Rust
}

impl<'a> Code<'a> {
    pub fn new(symbols: &'a [SymbolRec], root: &Path) -> Code<'a> {
        let mut code = Code {
            symbols,
            files: BTreeMap::new(),
            by_name: HashMap::new(),
            types: HashMap::new(),
            by_file_name: HashMap::new(),
            crates: HashMap::new(),
            go_modules: Vec::new(),
        };
        for (i, s) in symbols.iter().enumerate() {
            let i = i as u32;
            let file = code.files.entry(s.file_path.as_str()).or_default();
            if is_callable(s) {
                file.callables.push(i);
                code.by_name.entry(&s.name).or_default().push(i);
            } else if is_type(s) {
                file.types.push(i);
                if !is_block(s) && !is_alias(s) {
                    code.types.entry(&s.name).or_default().push(i);
                }
            } else if s.kind == kind::CONSTANT {
                file.constants.push(i);
            } else if s.kind == kind::MODULE {
                // The module of the file itself has the shortest name of those in it.
                let length = |m: u32| symbols[m as usize].qualified_name.len();
                if file.module.is_none_or(|m| s.qualified_name.len() < length(m)) {
                    file.module = Some(i);
                }
            }
        }
        for (path, file) in &mut code.files {
            let range = |i: u32| (symbols[i as usize].start_line, symbols[i as usize].end_line);
            file.callables.sort_by_key(|i| (range(*i).0, -range(*i).1));
            let mut open: Vec<u32> = Vec::new();
            for (at, i) in file.callables.iter().enumerate() {
                while open
                    .last()
                    .is_some_and(|o| range(file.callables[*o as usize]).1 < range(*i).1)
                {
                    open.pop();
                }
                file.outer.push(open.last().copied());
                open.push(at as u32);
            }
            code.by_file_name
                .entry(path.rsplit('/').next().unwrap_or(path))
                .or_default()
                .push(path);
        }
        code.read_manifests(root);
        code
    }

    pub fn symbol(&self, i: u32) -> &'a SymbolRec {
        &self.symbols[i as usize]
    }

    pub fn has_file(&self, path: &str) -> bool {
        self.files.contains_key(path)
    }

    pub fn module(&self, path: &str) -> Option<u32> {
        self.files.get(path)?.module
    }

    pub fn files(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.files.keys().copied()
    }

    /// Files of the graph whose path is `path` or ends with it.
    pub fn files_ending(&self, path: &str) -> Vec<&'a str> {
        let name = path.rsplit('/').next().unwrap_or(path);
        let candidates = self.by_file_name.get(name).map_or(&[][..], Vec::as_slice);
        let ends = |f: &&str| {
            f.strip_suffix(path)
                .is_some_and(|before| before.is_empty() || before.ends_with('/'))
        };
        candidates.iter().copied().filter(|f| ends(f)).collect()
    }

    /// The functions around a line, the innermost first.
    pub fn around(&self, path: &str, line: i64) -> Vec<u32> {
        let Some(file) = self.files.get(path) else {
            return Vec::new();
        };
        let after = file.callables.partition_point(|i| self.symbol(*i).start_line <= line);
        let mut at = after.checked_sub(1).map(|i| i as u32);
        let mut out = Vec::new();
        while let Some(i) = at {
            let symbol = file.callables[i as usize];
            if self.symbol(symbol).end_line >= line {
                out.push(symbol);
            }
            at = file.outer[i as usize];
        }
        out
    }

    /// The innermost type around a line, with this name.
    pub fn type_around(&self, path: &str, line: i64, name: &str) -> Option<u32> {
        let types = self.files.get(path)?.types.iter().copied();
        types
            .filter(|i| self.symbol(*i).name == name)
            .filter(|i| self.symbol(*i).start_line <= line && line <= self.symbol(*i).end_line)
            .min_by_key(|i| self.symbol(*i).end_line - self.symbol(*i).start_line)
    }

    /// What code outside of every function belongs to: the class or the constant whose
    /// text holds the line (`export const list = withUser(async () => { ... })`), or the
    /// file.
    pub fn holder(&self, path: &str, line: i64) -> Option<u32> {
        let file = self.files.get(path)?;
        let is_class = |i: &&u32| self.symbol(**i).kind == kind::CLASS;
        let holders = file.types.iter().filter(is_class).chain(&file.constants).copied();
        holders
            .filter(|i| self.symbol(*i).start_line < line && line < self.symbol(*i).end_line)
            .min_by_key(|i| self.symbol(*i).end_line - self.symbol(*i).start_line)
            .or(file.module)
    }

    /// The constants that begin or end at a line.
    pub fn constants_at(&self, path: &str, line: i64) -> Vec<u32> {
        let constants = self.files.get(path).map_or(&[][..], |file| &file.constants);
        let is_at = |i: &u32| [self.symbol(*i).start_line, self.symbol(*i).end_line].contains(&line);
        constants.iter().copied().filter(is_at).collect()
    }

    /// The functions and methods of a file that have this name.
    pub fn named_in(&self, path: &str, name: &str) -> Vec<u32> {
        self.named(name).filter(|i| self.symbol(*i).file_path == path).collect()
    }

    pub fn named(&self, name: &str) -> impl Iterator<Item = u32> + '_ {
        self.by_name.get(name).into_iter().flatten().copied()
    }

    pub fn types_named(&self, name: &str) -> &[u32] {
        self.types.get(name).map_or(&[], Vec::as_slice)
    }

    // -- Rust ---------------------------------------------------------------

    pub fn is_crate(&self, name: &str) -> bool {
        self.crates.contains_key(name)
    }

    /// True when a file belongs to the package of a crate.
    pub fn in_crate(&self, name: &str, path: &str) -> bool {
        self.crates
            .get(name)
            .into_iter()
            .flatten()
            .any(|c| path.starts_with(&c.package))
    }

    /// The files a module path can be in, each with the modules that are then
    /// written inside the file. `modules` does not include the crate.
    pub fn module_files(&self, krate: &str, modules: &[String]) -> Vec<(String, usize)> {
        let mut out: Vec<(String, usize)> = Vec::new();
        for root in self.crates.get(krate).into_iter().flatten() {
            for deep in (0..=modules.len()).rev() {
                let path = modules[..deep].join("/");
                let candidates = if deep == 0 {
                    vec![root.file.clone()]
                } else {
                    vec![
                        format!("{}{path}.rs", root.folder),
                        format!("{}{path}/mod.rs", root.folder),
                    ]
                };
                let found: Vec<String> = candidates.into_iter().filter(|c| self.has_file(c)).collect();
                if !found.is_empty() {
                    out.extend(found.into_iter().map(|f| (f, deep)));
                    break;
                }
            }
        }
        out.sort();
        out.dedup();
        out
    }

    // -- Go -----------------------------------------------------------------

    /// The folder of a package of this repository, with a slash at the end, or "" for the root.
    pub fn go_folder(&self, package: &str) -> Option<String> {
        self.go_modules.iter().find_map(|(module, folder)| {
            let rest = package.strip_prefix(module.as_str())?;
            match rest.strip_prefix('/') {
                Some(rest) => Some(format!("{folder}{rest}/")),
                None => rest.is_empty().then(|| folder.clone()),
            }
        })
    }

    /// Reads the names of crates and Go modules from the folders that hold such files.
    fn read_manifests(&mut self, root: &Path) {
        let mut seen: HashSet<String> = HashSet::new();
        let files: Vec<&str> = self.files.keys().copied().collect();
        for path in files {
            let manifest = match language(path) {
                Language::Rust => "Cargo.toml",
                Language::Go => "go.mod",
                _ => continue,
            };
            let mut folder = path;
            while let Some(at) = folder.rfind('/').or((!folder.is_empty()).then_some(0)) {
                folder = &folder[..at];
                let folder = if folder.is_empty() {
                    String::new()
                } else {
                    format!("{folder}/")
                };
                let file = format!("{folder}{manifest}");
                if !seen.insert(file.clone()) {
                    break;
                }
                let text = read_inside(root, &file).ok().and_then(|b| String::from_utf8(b).ok());
                let Some(text) = text else { continue };
                if manifest == "Cargo.toml" {
                    self.add_crates(&folder, &text);
                } else if let Some(module) = go_module(&text) {
                    self.go_modules.push((module, folder));
                }
            }
        }
        self.go_modules.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then(a.cmp(b)));
    }

    /// The crates of one package: library, programs, examples, tests and benches.
    fn add_crates(&mut self, folder: &str, text: &str) {
        let Ok(manifest) = toml::from_str::<Manifest>(text) else {
            return;
        };
        let Some(package) = manifest.package else { return };
        let library = manifest.lib.unwrap_or_default();
        let library_name = library.name.unwrap_or_else(|| package.name.clone());
        let mut found: Vec<(String, String)> = vec![
            (library_name, library.path.unwrap_or("src/lib.rs".into())),
            (package.name, "src/main.rs".into()),
        ];
        let targets = [
            (manifest.bin, "src/bin"),
            (manifest.example, "examples"),
            (manifest.test, "tests"),
            (manifest.bench, "benches"),
        ];
        for (targets, place) in targets {
            for target in targets {
                let Some(name) = target.name else { continue };
                match target.path {
                    Some(path) => found.push((name, path)),
                    None if place == "src/bin" => found.push((name, "src/main.rs".into())),
                    None => {}
                }
            }
            // A file in these folders is a crate of its own, with or without an entry.
            let start = format!("{folder}{place}/");
            for file in self
                .files
                .range(start.as_str()..)
                .map(|(f, _)| *f)
                .take_while(|f| f.starts_with(&start))
            {
                let rest = &file[start.len()..];
                let name = rest
                    .strip_suffix("/main.rs")
                    .or(rest.strip_suffix(".rs"))
                    .filter(|n| !n.contains('/'));
                if let Some(name) = name {
                    found.push((name.to_string(), format!("{place}/{rest}")));
                }
            }
        }
        for (name, path) in found {
            let file = format!("{folder}{path}");
            if !self.files.contains_key(file.as_str()) {
                continue;
            }
            let root = CrateRoot {
                folder: file[..file.rfind('/').map_or(0, |i| i + 1)].to_string(),
                file,
                package: folder.to_string(),
            };
            let roots = self.crates.entry(name.replace('-', "_")).or_default();
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
    }
}

#[derive(Deserialize)]
struct Manifest {
    package: Option<Package>,
    lib: Option<Target>,
    #[serde(default)]
    bin: Vec<Target>,
    #[serde(default)]
    example: Vec<Target>,
    #[serde(default)]
    test: Vec<Target>,
    #[serde(default)]
    bench: Vec<Target>,
}

#[derive(Deserialize)]
struct Package {
    name: String,
}

#[derive(Default, Deserialize)]
struct Target {
    name: Option<String>,
    path: Option<String>,
}

/// The path in `module example.com/shop` of a `go.mod`.
fn go_module(text: &str) -> Option<String> {
    let line = text
        .lines()
        .find_map(|l| l.trim().strip_prefix("module "))
        .map(|l| l.split("//").next().unwrap_or(l))?;
    Some(line.trim().trim_matches('"').to_string()).filter(|m| !m.is_empty())
}

/// How many functions of each name a source text defines, as far as the words
/// show. The graph keeps one symbol for definitions that share a qualified name
/// (a getter and its setter, overloads, code for two systems), so a higher number
/// than it has symbols means that one of them may be meant that it does not hold.
/// Comments count too, and calls in very long lines, which only makes it more careful.
pub(crate) fn definitions(lines: &[String], language: Language) -> HashMap<String, usize> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let mut counts: HashMap<String, usize> = HashMap::new();
    for (i, line) in lines.iter().enumerate() {
        let mut keyword = "";
        let mut rest = line.as_str();
        let mut member = false;
        let packed = line.len() > 5000;
        while let Some(start) = rest.find(is_word) {
            let end = rest[start..].find(|c| !is_word(c)).map_or(rest.len(), |n| start + n);
            let (word, after) = (&rest[start..end], &rest[end..]);
            // `fn *total`: only spaces and signs may stand between the two.
            member = if start == 0 {
                member
            } else {
                rest[..start].trim_end().ends_with('.')
            };
            let defines = match language {
                Language::Python => keyword == "def",
                Language::Go => {
                    keyword == "func" || rest[..start].trim_end().ends_with(')') && line.starts_with("func")
                }
                Language::Rust => keyword == "fn" && has_body(after, &lines[i + 1..], true),
                Language::JavaScript | Language::Other => match keyword {
                    "def" | "fun" | "func" | "function" | "sub" => true,
                    "new" | "return" | "await" | "throw" | "else" => false,
                    _ => {
                        !member
                            && after.trim_start().starts_with('(')
                            && (packed || has_body(after, &lines[i + 1..], false))
                    }
                },
            };
            if defines {
                *counts.entry(word.to_string()).or_default() += 1;
            }
            (keyword, rest) = (word, after);
        }
    }
    counts
}

/// True when a list of arguments and then `{` follow a function's name, and not
/// `;` as behind a call or a declaration. `any_lines`: whatever stands between
/// the two may take several lines (the bounds of a Rust function).
pub(crate) fn has_body(after: &str, next: &[String], any_lines: bool) -> bool {
    let mut depth = 0i32;
    let mut closed = false;
    for line in std::iter::once(after).chain(next.iter().map(String::as_str)).take(40) {
        if closed && !any_lines {
            let goes_on = ["{", "throws", "where", ":", "const", "noexcept", "->"]
                .iter()
                .any(|w| line.trim_start().starts_with(w));
            if !goes_on {
                return false;
            }
        }
        for c in line.chars() {
            match c {
                '(' | '[' => depth += 1,
                ')' | ']' => {
                    depth -= 1;
                    if depth < 0 {
                        return false;
                    }
                    closed |= depth == 0;
                }
                '{' if depth == 0 => return closed,
                ';' | '}' if depth == 0 => return false,
                _ => {}
            }
        }
    }
    false
}

/// True when the text holds the name as a word of its own.
pub(crate) fn has_word(text: &str, name: &str) -> bool {
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '$');
    !name.is_empty()
        && text
            .match_indices(name)
            .any(|(at, _)| !word(text[..at].chars().next_back()) && !word(text[at + name.len()..].chars().next()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn symbol(path: &str, name: &str, kind: &str, lines: (i64, i64)) -> SymbolRec {
        SymbolRec {
            id: format!("{path}:{name}:{}", lines.0),
            name: name.rsplit('.').next().unwrap().into(),
            qualified_name: name.into(),
            kind: kind.into(),
            file_path: path.into(),
            start_line: lines.0,
            end_line: lines.1,
            ..SymbolRec::default()
        }
    }

    #[test]
    fn functions_around_a_line() {
        let symbols = [
            symbol("a.py", "a", "module", (1, 40)),
            symbol("a.py", "a.one", "function", (2, 9)),
            symbol("a.py", "a.one.inner", "function", (4, 6)),
            symbol("a.py", "a.two", "function", (9, 20)),
            symbol("b.py", "b.two", "function", (1, 99)),
        ];
        let code = Code::new(&symbols, Path::new("/nowhere"));
        let around = |line: i64| {
            code.around("a.py", line)
                .iter()
                .map(|i| code.symbol(*i).name.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(around(1), Vec::<&str>::new());
        assert_eq!(around(3), ["one"]);
        assert_eq!(around(5), ["inner", "one"]);
        assert_eq!(around(7), ["one"]);
        assert_eq!(around(9), ["two"]);
        assert_eq!(around(21), Vec::<&str>::new());
        assert_eq!(code.around("c.py", 3), Vec::<u32>::new());
    }

    #[test]
    fn definitions_in_the_text() {
        let count = |language, name: &str, text: &str| {
            definitions(&text.lines().map(str::to_string).collect::<Vec<_>>(), language)
                .get(name)
                .copied()
                .unwrap_or(0)
        };
        let python = "@property\ndef size(self):\n    return self.size\n@size.setter\ndef size(self, v): pass\ndef sizes(): pass\n";
        assert_eq!(count(Language::Python, "size", python), 2);
        let rust = "trait A { fn from(v: [u8; 4]) -> Self; }\nimpl A for X { fn from(v: [u8; 4]) -> X { X } }\nimpl A for Y {\n    fn from(v: [u8; 4]) -> Y\n    where\n        Y: Copy,\n    {\n        from(v)\n    }\n}\n";
        assert_eq!(count(Language::Rust, "from", rust), 2);
        let java = "class Cart {\n  int total() { return total(1); }\n  int total(int x) throws Bad {\n    int y = total(x) + this.total(x);\n    if (total(x) > 1) { total(2); }\n    return new total(x) {};\n  }\n  abstract int total(long x);\n}\n";
        assert_eq!(count(Language::Other, "total", java), 2);
        let javascript = "class A {\n  get size() { return 1 }\n  set size(v) { this.v = v }\n}\nconst x = size(1)\nfunction f() {}\n";
        assert_eq!(count(Language::JavaScript, "size", javascript), 2);
        let go = "func init() {\n}\nfunc init() {\n}\nfunc (c *Cart) Find(key string) int {\n\treturn c.Find(key)\n}\n";
        assert_eq!(
            (count(Language::Go, "init", go), count(Language::Go, "Find", go)),
            (2, 1)
        );
        // A file packed into one line: each call counts, since looking further would take too long.
        let packed = format!("{}total(1)", "x;".repeat(4000));
        assert_eq!(count(Language::JavaScript, "total", &packed), 1);
    }

    #[test]
    fn crates_and_modules() {
        let dir = tempfile::tempdir().unwrap();
        let write = |path: &str, text: &str| {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n");
        write("crates/shop-core/Cargo.toml", "[package]\nname = \"shop-core\"\nversion.workspace = true\n[[bin]]\nname = \"pay\"\npath = \"tools/pay.rs\"\n");
        write(
            "server/go.mod",
            "// comment\nmodule example.com/shop // why\n\ngo 1.27\n",
        );
        let files = [
            "crates/shop-core/src/lib.rs",
            "crates/shop-core/src/main.rs",
            "crates/shop-core/src/cart.rs",
            "crates/shop-core/src/cart/price.rs",
            "crates/shop-core/src/tax/mod.rs",
            "crates/shop-core/src/bin/import.rs",
            "crates/shop-core/tools/pay.rs",
            "crates/shop-core/tests/flow.rs",
            "server/internal/cart/cart.go",
        ];
        let symbols: Vec<SymbolRec> = files.iter().map(|f| symbol(f, f, "module", (1, 9))).collect();
        let code = Code::new(&symbols, dir.path());
        let files_of = |krate: &str, modules: &[&str]| {
            code.module_files(krate, &modules.iter().map(|m| m.to_string()).collect::<Vec<_>>())
        };
        let at = |file: &str, deep: usize| (format!("crates/shop-core/{file}"), deep);
        assert_eq!(files_of("shop_core", &[]), [at("src/lib.rs", 0), at("src/main.rs", 0)]);
        assert_eq!(files_of("shop_core", &["cart", "price"]), [at("src/cart/price.rs", 2)]);
        assert_eq!(files_of("shop_core", &["cart", "tests"]), [at("src/cart.rs", 1)]);
        assert_eq!(files_of("shop_core", &["tax"]), [at("src/tax/mod.rs", 1)]);
        assert_eq!(files_of("import", &[]), [at("src/bin/import.rs", 0)]);
        assert_eq!(files_of("pay", &[]), [at("tools/pay.rs", 0)]);
        assert_eq!(files_of("flow", &[]), [at("tests/flow.rs", 0)]);
        assert!(!code.is_crate("core") && code.in_crate("pay", "crates/shop-core/src/cart.rs"));
        assert_eq!(
            code.go_folder("example.com/shop/internal/cart").as_deref(),
            Some("server/internal/cart/")
        );
        assert_eq!(code.go_folder("example.com/shop").as_deref(), Some("server/"));
        assert_eq!(code.go_folder("example.com/shopping"), None);
    }

    #[test]
    fn the_hash_covers_the_whole_text() {
        let dir = tempfile::tempdir().unwrap();
        let body = |last: &str| format!("def total():\n{}    return {last}\n", "    x = 1\n".repeat(2000));
        std::fs::write(dir.path().join("a.py"), body("1")).unwrap();
        let s = symbol("a.py", "a.total", "function", (1, 2002));
        let before = text_hash(dir.path(), &s).unwrap();
        std::fs::write(dir.path().join("a.py"), body("2")).unwrap();
        assert_ne!(text_hash(dir.path(), &s).unwrap(), before);
        std::fs::write(dir.path().join("a.py"), body("1").replace('\n', "\r\n")).unwrap();
        assert_eq!(text_hash(dir.path(), &s).unwrap(), before);
        assert!(text_hash(dir.path(), &symbol("a.py", "a.total", "function", (1, 2003))).is_none());
        assert!(text_hash(dir.path(), &symbol("../../etc/hosts", "a", "function", (1, 1))).is_none());
        assert!(text_hash(dir.path(), &symbol("a.py", "a", "function", (0, 1))).is_none());
        assert!(text_hash(dir.path(), &symbol("a.py", "a", "function", (5, 2))).is_none());
    }
}
