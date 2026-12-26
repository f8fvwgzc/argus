//! Which file of the repository a Python module name stands for.
//!
//! Python looks for `import a.b` in the folder of the script that runs, in the
//! folders it is told about, and in what is installed. Which folders those are is
//! not in the source, so a file is taken by how its path ends (`svc/a/b.py`), and
//! only when the folder it would have to be started from can be one of them.

use crate::edges::Prov;
use crate::imports::Module;
use crate::python_names::submodule;
use crate::symbols::{one, Index, Lang, Want};
use crate::written::folder_of;
use argus_core::FileRec;
use std::collections::{HashMap, HashSet};

/// Dotted module suffix -> Python files. `svc/app/tasks.py` answers to
/// `svc.app.tasks`, `app.tasks` and `tasks`.
#[derive(Default)]
pub(crate) struct PythonModules<'a> {
    by_suffix: HashMap<String, Vec<Answer<'a>>>,
    /// The folders with an `__init__.py`.
    packages: HashSet<&'a str>,
    /// The folders that are built and installed as a project of Python.
    projects: HashSet<&'a str>,
    /// The folders and files that are in no package, by their names without an
    /// extension: what a first part of a module can be.
    outermost: HashSet<String>,
}

#[derive(Clone, Copy)]
struct Answer<'a> {
    file: &'a FileRec,
    /// The folder that Python has to look in to find the file by this name.
    from: &'a str,
}

impl<'a> PythonModules<'a> {
    pub fn new(ix: &Index<'a>) -> Self {
        let mut modules = PythonModules::default();
        for file in ix.files() {
            let folder = folder_of(&file.path);
            match file.path.rsplit('/').next() {
                Some("__init__.py") => modules.packages.insert(folder),
                Some("pyproject.toml" | "setup.py" | "setup.cfg") => modules.projects.insert(folder),
                _ => false,
            };
        }
        for file in ix.files() {
            let is_python = Lang::of(file) == Lang::Python;
            let trimmed = file.path.trim_end_matches(".py").trim_end_matches("/__init__");
            let mut start = 0;
            while start <= trimmed.len() {
                let from = file.path[..start].trim_end_matches('/');
                if is_python {
                    let name = trimmed[start..].replace('/', ".");
                    modules.by_suffix.entry(name).or_default().push(Answer { file, from });
                }
                let part = trimmed[start..].split('/').next().unwrap_or("");
                if !modules.packages.contains(from) {
                    let stem = part.split('.').next().unwrap_or(part);
                    modules.outermost.insert(stem.replace('-', "_"));
                }
                start += part.len() + 1;
            }
        }
        modules
    }

    /// The file a module name stands for, seen from `importer`. A relative
    /// import is a path from the importer's package; one with more dots than
    /// the importer has directories leaves the indexed root and names no file.
    /// An absolute import is looked up by suffix. When several files answer, only one is
    /// taken whose folder the importer can see, or which is installed; of several such, the
    /// one in the importer's own top-level directory; and otherwise none.
    pub fn find(&self, ix: &Index<'a>, importer: &str, module: &str) -> Option<Module<'a>> {
        if module.is_empty() {
            return None;
        }
        if module.starts_with('.') {
            return relative(ix, importer, module).map(Module::sure);
        }
        let of_python = is_of_python(module);
        let named = self.by_suffix.get(module)?;
        let mut fitting: Vec<Answer> = named
            .iter()
            .copied()
            .filter(|answer| answer.file.path != importer)
            .filter(|answer| match of_python {
                // Only a file beside the script comes before Python's own.
                true => answer.from == folder_of(importer) && !self.packages.contains(answer.from),
                false => self.can_look_in(answer.from, importer),
            })
            .collect();
        let is_installed = |answer: &Answer| self.is_installed(answer.from) && is_in_package(answer.file, answer.from);
        if named.len() > 1 {
            fitting.retain(|answer| is_installed(answer) || is_seen(answer.from, importer));
        }
        if fitting.len() > 1 {
            let top = importer.split('/').next();
            fitting.retain(|answer| answer.file.path.split('/').next() == top);
        }
        let answer = one(fitting)?;
        let Answer { file, from } = answer;
        // Nothing but this file fits: Python looks in the folder it is in, or it is
        // installed under its name. A script in a package can also mean something that is
        // installed: `import redis` beside `redis.py`.
        let is_on_the_path = !self.packages.contains(from) || is_source(from);
        let is_beside = is_in(importer, from) && (is_on_the_path || module == CONFTEST);
        let is_sure = !of_python && (is_beside || (is_on_the_path && is_installed(&answer)));
        let found = Module::sure(file);
        Some(if is_sure { found } else { found.on(Prov::INFERRED_BARE) })
    }

    /// Nobody can import a file of a package by its bare name, but a script that
    /// is started inside the package. Of a package that is installed none is.
    fn can_look_in(&self, folder: &str, importer: &str) -> bool {
        // `src` often has an `__init__.py` and is on the path all the same.
        if !self.packages.contains(folder) || is_source(folder) {
            return true;
        }
        let (mut package, mut outer) = (folder, folder);
        while !outer.is_empty() && self.packages.contains(outer) {
            (package, outer) = (outer, folder_of(outer));
        }
        let name = package.rsplit('/').next().unwrap_or(package);
        match self.is_installed(outer) {
            // `python benchmarks/report.py` looks in the folder of the script alone.
            true => folder == folder_of(importer) && STAYS_OUT.contains(&name),
            false => is_in(importer, folder),
        }
    }

    /// A project installs the packages beside its `pyproject.toml`, or the ones in
    /// `src` next to it.
    fn is_installed(&self, folder: &str) -> bool {
        self.projects.contains(folder) || (is_source(folder) && self.projects.contains(folder_of(folder)))
    }

    /// True when what is imported (a module, and the name that is taken from it or "") cannot
    /// be of the repository: it comes with Python and no file beside `importer` hides it, or
    /// the package it would be in is here without it (what is made at a build: `from
    /// shop._core import scan`), or nothing here has the name of its first part. A package
    /// that is installed under another name than its directory is here: a file answers to the
    /// rest, and has `name`.
    pub fn lacks(&self, ix: &Index<'a>, importer: &str, (module, name): (&str, &str)) -> bool {
        // The name can be a module too, also in a folder without an `__init__.py`.
        let below = submodule(module, name);
        let is_here = |module: &str| self.find(ix, importer, module).is_some();
        if is_here(module) || is_here(&below) {
            return false;
        }
        let (root, rest) = module.split_once('.').unwrap_or((module, ""));
        if root.is_empty() {
            return true;
        }
        // The indexed root is itself a package, whose name it does not say.
        let nameless = self.packages.contains("");
        // What a file imports is not known yet, and a package often only hands on.
        let has_it = |answer: &Answer<'a>| {
            let path = answer.file.path.as_str();
            name.is_empty() || path.ends_with("/__init__.py") || !ix.at_top(path, name, Want::Nameable).is_empty()
        };
        let is_renamed = || self.by_suffix.get(rest).is_some_and(|files| files.iter().any(has_it));
        let is_unknown = || !nameless && !self.outermost.contains(root);
        let is_made = || {
            let is_some_file = |module: &str| self.by_suffix.contains_key(module);
            let package = module.rsplit_once('.').map(|(package, _)| package);
            !is_some_file(module) && !is_some_file(&below) && package.is_some_and(is_here)
        };
        is_of_python(module) || ((is_unknown() || is_made()) && !is_renamed())
    }
}

/// No library has a module of this name.
const CONFTEST: &str = "conftest";

/// Whether the file at `path` is `module` for a script that is started in a folder that the
/// importer is in.
pub(crate) fn is_near(importer: &str, path: &str, module: &str) -> bool {
    let trimmed = path.trim_end_matches(".py").trim_end_matches("/__init__");
    let from = trimmed.len().checked_sub(module.len()).and_then(|end| path.get(..end));
    from.is_some_and(|from| is_in(importer, from.trim_end_matches('/')))
}

fn relative<'a>(ix: &Index<'a>, importer: &str, module: &str) -> Option<&'a FileRec> {
    let dots = module.chars().take_while(|c| *c == '.').count();
    let rest = &module[dots..];
    let mut dir: Vec<&str> = importer.split('/').collect();
    dir.pop();
    for _ in 1..dots {
        dir.pop()?;
    }
    let mut base = dir.join("/");
    if !rest.is_empty() {
        if !base.is_empty() {
            base.push('/');
        }
        base.push_str(&rest.replace('.', "/"));
    }
    // Python looks for the package before the module of the same name.
    [format!("{base}/__init__.py"), format!("{base}.py")]
        .iter()
        .find_map(|cand| ix.file(cand))
}

fn is_in(path: &str, folder: &str) -> bool {
    folder.is_empty() || path.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'))
}

fn is_source(folder: &str) -> bool {
    folder == "src" || folder.ends_with("/src")
}

/// The importer is in this folder or below it, or the folder is the `src` beside
/// one of those.
fn is_seen(folder: &str, importer: &str) -> bool {
    is_in(importer, folder) || (is_source(folder) && is_in(importer, folder_of(folder)))
}

/// True when a folder is between `from` and the file: `import app` then finds a
/// package, and not a script that lies around.
fn is_in_package(file: &FileRec, from: &str) -> bool {
    folder_of(&file.path) != from
}

/// Folders that setuptools does not install beside the package of a project: what
/// is in them is started from there.
const STAYS_OUT: &[&str] = &[
    "benchmark",
    "benchmarks",
    "bin",
    "build",
    "ci",
    "doc",
    "docs",
    "example",
    "examples",
    "exercise",
    "exercises",
    "python",
    "scripts",
    "tasks",
    "test",
    "tests",
    "tools",
    "unit_test",
    "unit_tests",
    "util",
    "utils",
];

/// True for a module that comes with Python. Of a module that has no parts
/// (`platform`), no part is one: `platform.models` is somebody else's.
pub fn is_of_python(module: &str) -> bool {
    let (root, rest) = module.split_once('.').unwrap_or((module, ""));
    match rest {
        "" => COMES_WITH_PYTHON.binary_search(&root).is_ok(),
        _ => HAS_PARTS.binary_search(&root).is_ok(),
    }
}

/// The modules that come with Python 3, and the ones that did for long and whose
/// names nobody takes for something else.
#[rustfmt::skip]
const COMES_WITH_PYTHON: &[&str] = &[
    "__future__", "__main__", "abc", "aifc", "argparse", "array", "ast", "asynchat", "asyncio", "asyncore", "atexit", "audioop", "base64",
    "bdb", "binascii", "bisect", "builtins", "bz2", "cProfile", "calendar", "cgi", "cgitb", "cmath", "cmd", "code",
    "codecs", "codeop", "collections", "colorsys", "compileall", "concurrent", "configparser", "contextlib",
    "contextvars", "copy", "copyreg", "csv", "ctypes", "curses", "dataclasses", "datetime", "dbm", "decimal",
    "difflib", "dis", "distutils", "doctest", "email", "encodings", "ensurepip", "enum", "errno", "faulthandler",
    "fcntl", "filecmp", "fileinput", "fnmatch", "fractions", "ftplib", "functools", "gc", "genericpath", "getopt",
    "getpass", "gettext", "glob", "graphlib", "grp", "gzip", "hashlib", "heapq", "hmac", "html", "http", "imaplib",
    "imghdr", "imp", "importlib", "inspect", "io", "ipaddress", "itertools", "json", "keyword", "lib2to3",
    "linecache", "locale", "logging", "lzma", "mailbox", "mailcap", "marshal", "math", "mimetypes", "mmap",
    "modulefinder", "msilib", "msvcrt", "multiprocessing", "netrc", "nntplib", "nt", "ntpath", "nturl2path",
    "numbers", "opcode", "operator", "optparse", "os", "ossaudiodev", "pathlib", "pdb", "pickle", "pickletools",
    "pkgutil", "platform", "plistlib", "poplib", "posix", "posixpath", "pprint", "profile", "pstats", "pty", "pwd",
    "py_compile", "pyclbr", "pydoc", "pydoc_data", "pyexpat", "queue", "quopri", "random", "re", "readline",
    "reprlib", "resource", "rlcompleter", "runpy", "sched", "secrets", "select", "selectors", "shelve", "shlex",
    "shutil", "signal", "site", "smtpd", "smtplib", "sndhdr", "socket", "socketserver", "spwd", "sqlite3",
    "sre_compile", "sre_constants", "sre_parse", "ssl", "stat", "statistics", "string", "stringprep", "struct",
    "subprocess", "sunau", "symtable", "sys", "sysconfig", "syslog", "tabnanny", "tarfile", "telnetlib", "tempfile",
    "termios", "textwrap", "threading", "time", "timeit", "tkinter", "token", "tokenize", "tomllib", "trace",
    "traceback", "tracemalloc", "tty", "turtle", "types", "typing", "unicodedata", "unittest", "urllib", "uuid",
    "venv", "warnings", "wave", "weakref", "webbrowser", "winreg", "winsound", "wsgiref", "xdrlib", "xml", "xmlrpc",
    "zipapp", "zipfile", "zipimport", "zlib", "zoneinfo",
];

/// The ones of them that have modules of their own.
#[rustfmt::skip]
const HAS_PARTS: &[&str] = &[
    "asyncio", "collections", "concurrent", "ctypes", "curses", "dbm", "distutils", "email", "encodings", "html",
    "http", "importlib", "json", "lib2to3", "logging", "multiprocessing", "os", "pydoc_data", "re", "sqlite3",
    "sysconfig", "tkinter", "unittest", "urllib", "venv", "wsgiref", "xml", "xmlrpc", "zipfile", "zoneinfo",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_modules_of_python_are_found_by_their_whole_name() {
        for list in [COMES_WITH_PYTHON, HAS_PARTS] {
            assert!(
                list.windows(2).all(|pair| pair[0] < pair[1]),
                "a search needs the order"
            );
        }
        assert!(HAS_PARTS.iter().all(|name| is_of_python(name)));
        for (module, wanted) in [
            ("types", true),
            ("os.path", true),
            ("json.decoder", true),
            ("platform", true),
            ("platform.models", false),
            ("typesafe", false),
            ("orders", false),
            ("", false),
        ] {
            assert_eq!(is_of_python(module), wanted, "{module}");
        }
    }
}
