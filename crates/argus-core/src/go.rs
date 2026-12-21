//! What the indexer and the resolver both know of Go.

/// The `name` of the [`ImportSite`](crate::ImportSite) with the path a `go.mod`
/// gives its folder.
pub const MODULE: &str = "module";

/// The `name` of the one with a path that a `go.mod` takes from elsewhere: from
/// the folder in `alias`, or from another repository when that is empty.
pub const REPLACE: &str = "replace";

/// The `name` of the one with what a Go file calls its own package. It binds
/// nothing, so its `alias` is `_`.
pub const PACKAGE: &str = "package";

/// The first parts of the paths of the standard library. A project may have a
/// module name without a dot too (`shop/users`), so the dot does not tell.
const STANDARD: &[&str] = &[
    "archive",
    "bufio",
    "builtin",
    "bytes",
    "cmp",
    "compress",
    "container",
    "context",
    "crypto",
    "database",
    "debug",
    "embed",
    "encoding",
    "errors",
    "expvar",
    "flag",
    "fmt",
    "go",
    "hash",
    "html",
    "image",
    "index",
    "internal",
    "io",
    "iter",
    "log",
    "maps",
    "math",
    "mime",
    "net",
    "os",
    "path",
    "plugin",
    "reflect",
    "regexp",
    "runtime",
    "slices",
    "sort",
    "strconv",
    "strings",
    "structs",
    "sync",
    "syscall",
    "testing",
    "text",
    "time",
    "unicode",
    "unique",
    "unsafe",
    "weak",
];

/// True for the path of a package that comes with Go, as long as no module of the
/// repository is called like it.
pub fn is_standard(path: &str) -> bool {
    STANDARD.contains(&path.split('/').next().unwrap_or(path))
}
