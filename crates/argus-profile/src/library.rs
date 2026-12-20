//! What code of others is called in a text: always with its module
//! (`subprocess.run`, `express.handle`, `strings.Compare`), because `run` alone
//! says nothing.

use crate::names::{self, language, Language};
use crate::profile::Frame;

/// Longest name that is shown, in characters.
const LONGEST: usize = 64;

/// Folders that hold code of others wherever they are.
const FOLDERS: &[&str] = &[
    "node_modules",
    "bower_components",
    "site-packages",
    "dist-packages",
    ".venv",
    "venv",
    ".tox",
    "vendor",
    ".cargo",
    ".rustup",
    "rustlib",
];

/// True for a path inside such a folder.
pub(crate) fn in_library_folder(path: &str) -> bool {
    path.split('/')
        .rev()
        .skip(1)
        .any(|part| FOLDERS.contains(&part) || is_python_folder(part))
        || path.starts_with("/rustc/")
}

/// The sources of Rust's standard library, as the compiler and as rustup place them.
pub(crate) fn of_rust(path: &str) -> bool {
    path.starts_with("/rustc/") || path.contains("/rustlib/src/rust/")
}

/// `python3.12`, the folder of Python's own library.
fn is_python_folder(part: &str) -> bool {
    part.strip_prefix("python")
        .is_some_and(|v| v.contains('.') && v.bytes().all(|b| b.is_ascii_digit() || b == b'.'))
}

/// The name of a function that is not of the repository.
pub(crate) fn name(frame: &Frame) -> String {
    let full = full_name(frame);
    if full.chars().count() <= LONGEST {
        return full;
    }
    let cut: String = full.chars().take(LONGEST - 1).collect();
    format!("{cut}\u{2026}")
}

fn full_name(frame: &Frame) -> String {
    let name = frame.name.as_str();
    if let Some(rust) =
        names::rust(name).filter(|_| frame.file.as_deref().is_none_or(|f| language(f) == Language::Rust))
    {
        let short = names::short_rust(&rust);
        if !short.is_empty() {
            return short;
        }
    }
    let Some(file) = frame.file.as_deref() else {
        return match frame.library.as_deref().map(library_stem) {
            Some(library) if !library.is_empty() && !name.starts_with("0x") => format!("{library}.{name}"),
            _ => without_arguments(name).to_string(),
        };
    };
    if let Some(module) = file.strip_prefix("<frozen ").and_then(|f| f.strip_suffix('>')) {
        return joined(module, python_name(name));
    }
    if file.starts_with("node:") {
        return joined(file, name);
    }
    let path = file.replace('\\', "/");
    match language(&path) {
        Language::Python => joined(&python_module(&path), python_name(name)),
        Language::JavaScript => joined(&package(&path).unwrap_or_else(|| stem(&path)), name),
        Language::Go => {
            let parsed = names::parse(Language::Go, name);
            let mut parts = parsed.parts;
            if let Some(package) = parts.first_mut() {
                *package = package.rsplit('/').next().unwrap_or_default().to_string();
            }
            parts.join(".")
        }
        _ => without_arguments(name).to_string(),
    }
}

fn joined(module: &str, name: &str) -> String {
    match (module.is_empty(), name.is_empty()) {
        (true, _) => name.to_string(),
        (_, true) => module.to_string(),
        _ => format!("{module}.{name}"),
    }
}

/// `Path.read_text`; the top level of a module has no name of its own.
fn python_name(name: &str) -> &str {
    if name == "<module>" {
        ""
    } else {
        name.split(".<locals>").next().unwrap_or(name)
    }
}

/// `.../python3.12/json/decoder.py` -> `json.decoder`
fn python_module(path: &str) -> String {
    let parts: Vec<&str> = path
        .split('/')
        .filter(|p| !p.is_empty() && *p != "lib-dynload")
        .collect();
    let root = parts
        .iter()
        .rposition(|p| matches!(*p, "site-packages" | "dist-packages") || is_python_folder(p));
    let from = match root {
        Some(at) => at + 1,
        None if path.starts_with('/') || path.contains(':') => parts.len().saturating_sub(1),
        // py-spy shortens paths to what Python imports from.
        None => 0,
    };
    let module = parts.get(from..).unwrap_or_default().join(".");
    let module = module.strip_suffix(".py").unwrap_or(&module);
    module.strip_suffix(".__init__").unwrap_or(module).to_string()
}

/// `.../node_modules/@acme/http/lib/x.js` -> `@acme/http`
fn package(path: &str) -> Option<String> {
    let (_, rest) = path.rsplit_once("node_modules/")?;
    let mut parts = rest.split('/').filter(|p| !p.is_empty());
    let first = parts.next()?;
    Some(match parts.next() {
        Some(second) if first.starts_with('@') => format!("{first}/{second}"),
        _ => first.to_string(),
    })
}

/// The name of a file without folders and ending.
fn stem(path: &str) -> String {
    let file = path
        .split(['?', '#'])
        .next()
        .unwrap_or(path)
        .rsplit('/')
        .next()
        .unwrap_or_default();
    file.split('.').next().unwrap_or(file).to_string()
}

/// `/usr/lib/libsystem_malloc.dylib` -> `libsystem_malloc`
fn library_stem(library: &str) -> &str {
    let file = library.rsplit(['/', '\\']).next().unwrap_or(library);
    let end = [".so", ".dylib", ".dll", ".exe", ".pyd"]
        .iter()
        .filter_map(|e| file.find(e))
        .min();
    &file[..end.unwrap_or(file.len())]
}

fn without_arguments(name: &str) -> &str {
    let end = name
        .char_indices()
        .skip(1)
        .find(|(_, c)| *c == '(')
        .map_or(name.len(), |(i, _)| i);
    &name[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_code_keeps_its_module() {
        let frame = |name: &str, file: &str| {
            super::name(&Frame {
                file: Some(file.to_string()).filter(|f| !f.is_empty()),
                ..Frame::named(name)
            })
        };
        let cases = [
            ("run", "/opt/python/lib/python3.12/subprocess.py", "subprocess.run"),
            (
                "JSONDecoder.decode",
                "/usr/lib/python3.12/json/decoder.py",
                "json.decoder.JSONDecoder.decode",
            ),
            (
                "get",
                "/srv/shop/.venv/lib/python3.12/site-packages/requests/api.py",
                "requests.api.get",
            ),
            ("<module>", "/usr/lib/python3.12/json/__init__.py", "json"),
            ("send", "requests/adapters.py", "requests.adapters.send"),
            (
                "_find_and_load",
                "<frozen importlib._bootstrap>",
                "importlib._bootstrap._find_and_load",
            ),
            (
                "handle",
                "file:///srv/shop/node_modules/express/lib/router/index.js",
                "express.handle",
            ),
            ("send", "/srv/shop/node_modules/@acme/http/index.js", "@acme/http.send"),
            ("readFileSync", "node:fs", "node:fs.readFileSync"),
            (
                "strings.Compare",
                "/usr/local/go/src/strings/compare.go",
                "strings.Compare",
            ),
            (
                "github.com/acme/web.(*Server).Serve",
                "/go/pkg/mod/github.com/acme/web@v1.2.0/server.go",
                "web.Server.Serve",
            ),
            ("(garbage collector)", "", "(garbage collector)"),
            ("core::ptr::drop_in_place::<shop::Cart>", "", "ptr::drop_in_place"),
            ("std::vector<int>::push_back(int const&)", "", "vector::push_back"),
            ("java.util.HashMap.get", "", "java.util.HashMap.get"),
        ];
        for (name, file, expected) in cases {
            assert_eq!(frame(name, file), expected, "{name} {file}");
        }
        let native = Frame {
            library: Some("/usr/lib/system/libsystem_malloc.dylib".into()),
            ..Frame::named("free")
        };
        assert_eq!(super::name(&native), "libsystem_malloc.free");
        assert_eq!(frame(&"x".repeat(500), "").chars().count(), LONGEST);
    }

    #[test]
    fn folders_of_libraries() {
        for path in [
            "node_modules/a/b.js",
            "/x/lib/python3.12/json.py",
            "web/vendor/a.go",
            "/rustc/abc/library/core/src/ptr.rs",
        ] {
            assert!(in_library_folder(path), "{path}");
        }
        for path in ["src/vendor.js", "src/a.js", "pythonic/a.py", "vendor"] {
            assert!(!in_library_folder(path), "{path}");
        }
    }
}
