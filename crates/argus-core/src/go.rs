//! What the indexer and the resolver both know of Go.

/// The `name` of the [`ImportSite`](crate::ImportSite) with the path a `go.mod`
/// gives its folder.
pub const MODULE: &str = "module";

/// The `name` of the one with a path that a `go.mod` or a `go.work` takes from
/// elsewhere: from the folder in `alias`, or from another repository when that is
/// empty. A line for one version only has `path@version` as its `module`.
pub const REPLACE: &str = "replace";

/// The `name` of the one with a path that a `go.mod` requires, and the version
/// in `alias`.
pub const REQUIRE: &str = "require";

/// The `name` of the one with the version of Go that a `go.mod` or a `go.work`
/// names, as its `module`.
pub const GO: &str = "go";

/// The `name` of the one with a path and a version, as `path@version`, that a
/// `go.mod` excludes from the build.
pub const EXCLUDE: &str = "exclude";

/// The `name` of the one that says a `go.mod` or a `go.work` has something that
/// `go` refuses, or that Argus does not read. `go` then builds nothing with it,
/// and neither path nor folder of it is sure. A `go.mod` that `go` refuses only
/// as the module it runs in, and reads as a module that another one requires, has
/// [`AS_MAIN`] as its `alias`; one that `go` refuses only when it runs in that
/// module without a `go.work`, [`ALONE`].
pub const UNREAD: &str = "unread";

/// The `alias` of an [`UNREAD`] site of a `go.mod` that `go` refuses only as a
/// main module.
pub const AS_MAIN: &str = "main";

/// The `alias` of an [`UNREAD`] site of a `go.mod` that `go` refuses only as the
/// one main module, without a `go.work`: it checks the `godebug` lines of no other.
pub const ALONE: &str = "alone";

/// The `name` of the one with what a Go file calls its own package. It binds
/// nothing, so its `alias` is `_`, or says in which [`CONFIGS`] `go` builds the
/// file (see [`built_alias`]). The `module` is the name of the package, empty for a
/// file without a package line.
pub const PACKAGE: &str = "package";

/// The systems for which it is asked of a Go file whether `go` builds it: those
/// that people build for most.
pub const PLATFORMS: [(&str, &str); 6] = [
    ("linux", "amd64"),
    ("linux", "arm64"),
    ("darwin", "amd64"),
    ("darwin", "arm64"),
    ("windows", "amd64"),
    ("windows", "arm64"),
];

/// The ways `go` may be set up to build: each of the [`PLATFORMS`] with cgo on,
/// then each with cgo off.
pub const CONFIGS: usize = PLATFORMS.len() * 2;

/// The platform and the cgo setting of one of the [`CONFIGS`].
pub fn config(at: usize) -> ((&'static str, &'static str), bool) {
    (PLATFORMS[at % PLATFORMS.len()], at < PLATFORMS.len())
}

/// What `go` does with a file of Go in one of the [`CONFIGS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Built {
    /// It leaves the file out, by its name or its build constraint.
    No,
    Yes,
    /// It builds it, and it uses cgo: with cgo on.
    Cgo,
    /// It reads the name of its package, but not its code: a file that uses cgo,
    /// with cgo off.
    NameOnly,
    /// Not known here: the build constraint has a tag that depends on how `go` is
    /// set up (`goexperiment.*`).
    Unknown,
    /// It refuses the file, and with it the package: a build constraint or a
    /// package line it cannot read, or cgo in a test.
    Broken,
}

impl Built {
    fn letter(self) -> char {
        match self {
            Built::No => '0',
            Built::Yes => '1',
            Built::Cgo => 'c',
            Built::NameOnly => 'n',
            Built::Unknown => 'u',
            Built::Broken => 'x',
        }
    }

    fn of(letter: char) -> Built {
        match letter {
            '0' => Built::No,
            '1' => Built::Yes,
            'c' => Built::Cgo,
            'n' => Built::NameOnly,
            'u' => Built::Unknown,
            _ => Built::Broken,
        }
    }
}

/// The `alias` of the [`PACKAGE`] site of a file: `_` when `go` builds it in all
/// [`CONFIGS`], else `built ` and a letter for each, those with cgo on first:
/// `0` left out, `1` built, `c` built with cgo, `n` only its package name, `u` not
/// known, `x` refused.
pub fn built_alias(states: [Built; CONFIGS]) -> String {
    if states.iter().all(|s| *s == Built::Yes) {
        return "_".to_string();
    }
    let letters: String = states.iter().map(|s| s.letter()).collect();
    let (on, off) = letters.split_at(PLATFORMS.len());
    format!("built {on} {off}")
}

/// What `go` does with a file in each of the [`CONFIGS`], from the `alias` of its
/// [`PACKAGE`] site.
pub fn built_states(alias: &str) -> [Built; CONFIGS] {
    let Some(letters) = alias.strip_prefix("built ") else {
        return [Built::Yes; CONFIGS];
    };
    let mut states = [Built::Broken; CONFIGS];
    for (state, c) in states.iter_mut().zip(letters.chars().filter(|c| *c != ' ')) {
        *state = Built::of(c);
    }
    states
}

/// The `name` of the one with a folder, in `alias`, that a `go.work` puts in its
/// workspace. Its `module` is the place of the line among the `use` lines, from
/// 0: `go` looks at the modules in that order. The path is the one of the
/// `go.mod` in the folder.
pub const USE: &str = "use";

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

/// The version of Go that the lists below are taken from. A `godebug` line may not
/// ask for a newer one.
pub const LISTED_GO: &str = "1.27.4";

/// The folders of the source of Go that have files of Go, one a line.
const STANDARD_PACKAGES: &str = include_str!("go_std.txt");

/// True for the path of a folder of Go 1.27 itself that has files of Go, not only
/// one that starts like those: `go` finds it there also when a module has a folder
/// for it, even when none of its files is built on this computer.
pub fn is_standard_package(path: &str) -> bool {
    !path.starts_with('#') && STANDARD_PACKAGES.lines().any(|line| line == path)
}

/// The settings that a `godebug` line may name, one a line. A removed one has the
/// old values behind it.
const GODEBUGS: &str = include_str!("go_godebug.txt");

/// True when `go` takes `key=value` in a `godebug` line, `default` aside: it knows
/// the setting, or Go removed it and `value` is not one of its old values.
pub fn godebug_fits(key: &str, value: &str) -> bool {
    let line = GODEBUGS
        .lines()
        .find(|line| !line.starts_with('#') && line.split(' ').next() == Some(key));
    line.is_some_and(|line| !line.split(' ').skip(1).any(|old| old == value))
}

/// The digits at the start of `text` and what follows, when they are a number
/// written as Go writes one: not empty, and no 0 in front of other digits.
fn number(text: &str) -> Option<(&str, &str)> {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let leading_zero = text.starts_with('0') && digits > 1;
    (digits > 0 && !leading_zero).then(|| text.split_at(digits))
}

/// True for a version of Go as a `go` line may name it: `1.22`, `1.22.3`,
/// `1.23rc1`.
pub fn is_go_version(text: &str) -> bool {
    let Some((major, rest)) = number(text) else {
        return false;
    };
    let Some((_, mut rest)) = rest.strip_prefix('.').and_then(number) else {
        return false;
    };
    if let Some(patch) = rest.strip_prefix('.') {
        match number(patch) {
            Some((_, after)) => rest = after,
            None => return false,
        }
    }
    let letters = rest.bytes().take_while(u8::is_ascii_lowercase).count();
    let pre_release = letters > 0 && number(&rest[letters..]).is_some_and(|(_, end)| end.is_empty());
    major != "0" && (rest.is_empty() || pre_release)
}

/// A version of Go in its parts, as `go` reads it to compare two. All are empty of
/// one that it cannot read.
#[derive(Default)]
struct GoVersion<'t> {
    major: &'t str,
    minor: &'t str,
    patch: &'t str,
    kind: &'t str,
    pre: &'t str,
}

impl<'t> GoVersion<'t> {
    fn of(text: &'t str) -> GoVersion<'t> {
        Self::read(text).unwrap_or_default()
    }

    fn read(text: &'t str) -> Option<GoVersion<'t>> {
        let (major, rest) = number(text)?;
        let mut v = GoVersion {
            major,
            ..GoVersion::default()
        };
        if rest.is_empty() {
            return Some(GoVersion {
                minor: "0",
                patch: "0",
                ..v
            });
        }
        let (minor, rest) = number(rest.strip_prefix('.')?)?;
        v.minor = minor;
        if rest.is_empty() {
            // Before Go 1.21, `1.20` is `1.20.0`; from then on, it is older than that.
            if compare_numbers(minor, "21").is_lt() {
                v.patch = "0";
            }
            return Some(v);
        }
        if let Some(patch) = rest.strip_prefix('.') {
            let (patch, rest) = number(patch)?;
            return rest.is_empty().then_some(GoVersion { patch, ..v });
        }
        let letters = rest.bytes().take_while(u8::is_ascii_lowercase).count();
        if letters == 0 {
            return None;
        }
        v.kind = &rest[..letters];
        let rest = &rest[letters..];
        if rest.is_empty() {
            return Some(v);
        }
        let (pre, rest) = number(rest)?;
        rest.is_empty().then_some(GoVersion { pre, ..v })
    }
}

/// Two numbers written in digits, without zeros in front.
fn compare_numbers(a: &str, b: &str) -> std::cmp::Ordering {
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

/// Two versions of Go in the order of `go`: `1.21` < `1.21rc1` < `1.21.0` <
/// `1.21.1`, and `1.20` = `1.20.0`. One that `go` cannot read is older than every
/// other.
pub fn compare_go(a: &str, b: &str) -> std::cmp::Ordering {
    let (a, b) = (GoVersion::of(a), GoVersion::of(b));
    compare_numbers(a.major, b.major)
        .then_with(|| compare_numbers(a.minor, b.minor))
        .then_with(|| compare_numbers(a.patch, b.patch))
        .then_with(|| a.kind.cmp(b.kind))
        .then_with(|| compare_numbers(a.pre, b.pre))
}

/// True for a version of Go that `go` can compare.
pub fn is_comparable_go(text: &str) -> bool {
    GoVersion::read(text).is_some()
}

/// A version of a module, read as semantic versioning reads it.
struct Semver<'t> {
    numbers: [&'t str; 3],
    pre: Option<&'t str>,
    incompatible: bool,
}

impl<'t> Semver<'t> {
    /// `v1.2.3`, `v1.2.3-pre`, `v2.0.0+incompatible`, and the short `v1` and `v1.2`.
    fn read(text: &'t str) -> Option<Semver<'t>> {
        let mut rest = text.strip_prefix('v')?;
        let mut numbers = ["0"; 3];
        let mut short = false;
        for (at, slot) in numbers.iter_mut().enumerate() {
            if at > 0 {
                match rest.strip_prefix('.') {
                    Some(after) => rest = after,
                    None if at > 0 && rest.is_empty() => {
                        short = true;
                        break;
                    }
                    None => return None,
                }
            }
            let (digits, after) = number(rest)?;
            *slot = digits;
            rest = after;
        }
        let (rest, build) = match rest.split_once('+') {
            Some((rest, build)) => (rest, Some(build)),
            None => (rest, None),
        };
        let pre = match rest.strip_prefix('-') {
            Some(pre) => Some(pre),
            None if rest.is_empty() => None,
            None => return None,
        };
        let parts_ok = |text: &str, numeric_rule: bool| {
            text.split('.').all(|part| {
                let fine = !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
                let numeric = part.bytes().all(|b| b.is_ascii_digit());
                fine && !(numeric_rule && numeric && part.len() > 1 && part.starts_with('0'))
            })
        };
        if short && (pre.is_some() || build.is_some()) {
            return None;
        }
        if !pre.is_none_or(|pre| parts_ok(pre, true)) || !build.is_none_or(|build| parts_ok(build, false)) {
            return None;
        }
        Some(Semver {
            numbers,
            pre,
            incompatible: build == Some("incompatible"),
        })
    }
}

/// A version of a module as `go` writes it: `v1.2.0` of `v1.2`, without build
/// data other than `+incompatible`. None when it is no version.
pub fn canonical_version(text: &str) -> Option<String> {
    let v = Semver::read(text)?;
    let [major, minor, patch] = v.numbers;
    let pre = v.pre.map(|pre| format!("-{pre}")).unwrap_or_default();
    let incompatible = if v.incompatible { "+incompatible" } else { "" };
    Some(format!("v{major}.{minor}.{patch}{pre}{incompatible}"))
}

/// Two versions of modules in the order of semantic versioning. None when one of
/// them is no version.
pub fn compare_versions(a: &str, b: &str) -> Option<std::cmp::Ordering> {
    use std::cmp::Ordering;
    let (a, b) = (Semver::read(a)?, Semver::read(b)?);
    let numbers = (0..3).fold(Ordering::Equal, |order, at| {
        order.then_with(|| compare_numbers(a.numbers[at], b.numbers[at]))
    });
    let pre = match (a.pre, b.pre) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(a), Some(b)) => {
            let (mut a, mut b) = (a.split('.'), b.split('.'));
            loop {
                match (a.next(), b.next()) {
                    (None, None) => break Ordering::Equal,
                    (None, Some(_)) => break Ordering::Less,
                    (Some(_), None) => break Ordering::Greater,
                    (Some(x), Some(y)) => {
                        let numeric = |p: &str| p.bytes().all(|c| c.is_ascii_digit());
                        let order = match (numeric(x), numeric(y)) {
                            (true, true) => compare_numbers(x, y),
                            (true, false) => Ordering::Less,
                            (false, true) => Ordering::Greater,
                            (false, false) => x.cmp(y),
                        };
                        if order.is_ne() {
                            break order;
                        }
                    }
                }
            }
        }
    };
    Some(numbers.then(pre))
}

/// The start of a module path and the major version that its end asks for, as
/// `go` splits them: `("example.com/lib", "/v2")` of `example.com/lib/v2`,
/// `("gopkg.in/yaml", ".v3")` of `gopkg.in/yaml.v3`, and an empty major of
/// `example.com/lib`. None of a path that `go` refuses so: one that ends in
/// `/v1`, `/v0` or `/v02`, and one of gopkg.in without `.vN`.
pub fn split_path_version(path: &str) -> Option<(&str, &str)> {
    let bytes = path.as_bytes();
    if path.starts_with("gopkg.in/") {
        let end = path.len()
            - if path.ends_with("-unstable") {
                "-unstable".len()
            } else {
                0
            };
        let digits = bytes[..end].iter().rev().take_while(|b| b.is_ascii_digit()).count();
        let i = end - digits;
        if i <= 1 || bytes[i - 1] != b'v' || bytes[i - 2] != b'.' {
            return None;
        }
        let major = &path[i - 2..];
        let fine = major.len() > 2 && (major.as_bytes()[2] != b'0' || major == ".v0");
        return fine.then(|| (&path[..i - 2], major));
    }
    let tail = bytes
        .iter()
        .rev()
        .take_while(|b| b.is_ascii_digit() || **b == b'.')
        .count();
    let i = path.len() - tail;
    if i <= 1 || i == path.len() || bytes[i - 1] != b'v' || bytes[i - 2] != b'/' {
        return Some((path, ""));
    }
    let major = &path[i - 2..];
    let bad = major.contains('.') || major.len() <= 2 || major.as_bytes()[2] == b'0' || major == "/v1";
    (!bad).then(|| (&path[..i - 2], major))
}

/// True when `version` fits the major version that a module path asks for, as
/// `go` checks it: `/v2` and `.v2` take 2.x; no major takes 0.x, 1.x and one
/// marked `+incompatible`.
pub fn fits_major(version: &str, major: &str) -> bool {
    let Some(v) = Semver::read(version) else {
        return false;
    };
    let major = major
        .strip_suffix("-unstable")
        .filter(|_| major.starts_with(".v"))
        .unwrap_or(major);
    if version.starts_with("v0.0.0-") && major == ".v1" {
        return true;
    }
    match major {
        "" => matches!(v.numbers[0], "0" | "1") || v.incompatible,
        _ => major.get(2..) == Some(v.numbers[0]),
    }
}

/// True when `version` fits the path of its module as `go` wants it.
pub fn fits_path(path: &str, version: &str) -> bool {
    split_path_version(path).is_some_and(|(_, major)| fits_major(version, major))
}

/// The names that Windows refuses for a file, which `go` refuses in a path.
const WINDOWS_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2",
    "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// True for a path that `go` takes as the path of an import, or of a module of
/// its build (`module.CheckImportPath`): parts of letters, digits and `-._~+`,
/// none empty, of dots only or ending in a dot, none a name that Windows refuses
/// or ends in `~` and digits; no `-` in front and no `/` at either end.
pub fn is_import_path_syntax(path: &str) -> bool {
    let part_fine = |part: &str| {
        let chars = |c: char| c.is_ascii_alphanumeric() || "-._~+".contains(c);
        let short = part.split('.').next().unwrap_or(part);
        let tilde = short.rfind('~').is_some_and(|at| {
            let digits = &short[at + 1..];
            !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
        });
        !part.is_empty()
            && !part.bytes().all(|b| b == b'.')
            && !part.ends_with('.')
            && part.chars().all(chars)
            && !WINDOWS_NAMES.iter().any(|bad| bad.eq_ignore_ascii_case(short))
            && !tilde
    };
    !path.is_empty() && !path.starts_with('-') && path.split('/').all(part_fine)
}

/// True for the path of an import that `go` looks up: one that
/// [`is_import_path_syntax`] takes, no name of a pattern (`all`, `std`), none that
/// the compiler keeps for itself (`go`, `type`, `C` for cgo), none with `vendor` in
/// front of a part (`go` wants it written without), and one whose start and last
/// part [`is_safe_arg`] takes.
pub fn is_import_path(path: &str) -> bool {
    let last = path.rsplit('/').next().unwrap_or(path);
    let vendored = path.starts_with("vendor/") || path.contains("/vendor/");
    !matches!(path, "std" | "cmd" | "tool" | "work" | "all" | "go" | "type" | "C")
        && !vendored
        && is_safe_arg(path)
        && is_safe_arg(last)
        && is_import_path_syntax(path)
}

/// True for a name that `go` passes to the tools it runs (`load.SafeArg`): one
/// that starts with a letter, a digit, `.`, `_`, `/` or a character that is not
/// ASCII. `go` refuses a package whose path, last part or files start otherwise.
pub fn is_safe_arg(name: &str) -> bool {
    name.bytes()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'/') || c >= 0x80)
}

/// True for the path that the `module` line of a main module may say.
pub fn is_main_module_path(path: &str) -> bool {
    !matches!(path, "go" | "toolchain") && is_safe_arg(path) && is_import_path_syntax(path)
}

/// True for an import that `go` may also find among the folders that come with
/// Go: its first part has no dot, and it is one of their packages, in any case as
/// a file system that ignores case finds it, or a folder of test data of one.
pub fn may_be_standard(path: &str) -> bool {
    let first = path.split('/').next().unwrap_or(path);
    let lower = path.to_ascii_lowercase();
    let fits = |package: &str| match lower.strip_prefix(&package.to_ascii_lowercase()) {
        Some("") => true,
        Some(rest) => rest.starts_with('/') && rest.split('/').any(|part| part == "testdata"),
        None => false,
    };
    !first.contains('.')
        && STANDARD_PACKAGES
            .lines()
            .filter(|line| !line.starts_with('#'))
            .any(fits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering::{Equal, Greater, Less};

    #[test]
    fn versions_of_go_are_in_the_order_of_go() {
        assert_eq!(compare_go("1.21", "1.21rc1"), Less);
        assert_eq!(compare_go("1.21rc1", "1.21.0"), Less);
        assert_eq!(compare_go("1.21.0", "1.21.1"), Less);
        assert_eq!(compare_go("1.22", "1.22.0"), Less);
        assert_eq!(compare_go("1.20", "1.20.0"), Equal);
        assert_eq!(compare_go("1.21beta1", "1.21rc1"), Less);
        assert_eq!(compare_go("1.9", "1.10"), Less);
        assert_eq!(compare_go("1.22.x", "1.0"), Less);
        assert_eq!(compare_go("1.18", "1.16"), Greater);
        for good in ["1.22", "1.22.0", "1.23rc1", "1.21beta2", "2.0"] {
            assert!(is_go_version(good), "{good}");
        }
        for bad in ["1.22.x", "1", "01.22", "1.022", "0.1", "1.22rc", "go1.22", "1.22 "] {
            assert!(!is_go_version(bad), "{bad}");
        }
    }

    #[test]
    fn versions_of_modules_are_read_as_go_reads_them() {
        assert_eq!(canonical_version("v1.2").as_deref(), Some("v1.2.0"));
        assert_eq!(canonical_version("v1").as_deref(), Some("v1.0.0"));
        assert_eq!(canonical_version("v1.2.3+meta").as_deref(), Some("v1.2.3"));
        assert_eq!(
            canonical_version("v2.0.0+incompatible").as_deref(),
            Some("v2.0.0+incompatible")
        );
        let pseudo = "v0.0.0-20240101000000-abcdef123456";
        assert_eq!(canonical_version(pseudo).as_deref(), Some(pseudo));
        for bad in ["1.2.3", "v1.2-pre", "v01.2.3", "v1.2.3-01", "v1.2.3-", "latest"] {
            assert_eq!(canonical_version(bad), None, "{bad}");
        }
        assert_eq!(compare_versions("v1.2.0", "v1.10.0"), Some(Less));
        assert_eq!(compare_versions("v1.2.0-rc.1", "v1.2.0"), Some(Less));
        assert_eq!(compare_versions("v1.2.0-alpha.2", "v1.2.0-alpha.10"), Some(Less));
        assert_eq!(compare_versions("v1.2.0-beta", "v1.2.0-alpha.10"), Some(Greater));
        assert_eq!(compare_versions(pseudo, "v0.0.1"), Some(Less));
        assert_eq!(compare_versions("v1.0.0", "latest"), None);
        assert!(fits_path("example.com/lib/v2", "v2.1.0"));
        assert!(!fits_path("example.com/lib/v2", "v1.1.0"));
        assert!(!fits_path("example.com/lib", "v2.1.0"));
        assert!(fits_path("example.com/lib", "v2.1.0+incompatible"));
    }

    #[test]
    fn paths_and_their_majors_are_checked_as_go_checks_them() {
        assert_eq!(
            split_path_version("example.com/lib/v2"),
            Some(("example.com/lib", "/v2"))
        );
        assert_eq!(split_path_version("example.com/lib"), Some(("example.com/lib", "")));
        assert_eq!(split_path_version("gopkg.in/yaml.v3"), Some(("gopkg.in/yaml", ".v3")));
        for bad in [
            "example.com/lib/v1",
            "example.com/lib/v0",
            "example.com/lib/v02",
            "gopkg.in/yaml",
        ] {
            assert_eq!(split_path_version(bad), None, "{bad}");
        }
        assert!(fits_path("example.com/lib/v2", "v2.0.0+incompatible"));
        assert!(fits_path("example.com/lib", "v2.0.0+incompatible"));
        assert!(fits_path("gopkg.in/yaml.v2", "v2.4.0"));
        assert!(fits_path("gopkg.in/check.v1", "v0.0.0-20161208181325-20d25e280405"));
        assert!(!fits_path("example.com/lib", "v2.0.0"));
        assert!(!fits_path("example.com/lib/v2", "v1.0.0"));
        for fine in [
            "example.com/app/store",
            "app/x+y",
            "example.com/a/.hidden",
            "my_lib/v~x",
        ] {
            assert!(is_import_path(fine), "{fine}");
        }
        for bad in [
            "example.com/app/aux",
            "example.com/con.d/x",
            "example.com/app~1",
            "a b",
            "café/x",
            "a//b",
            "a/",
            "-a",
            "a/../b",
            "a/b.",
            "a@v2",
            "all",
            "tool",
        ] {
            assert!(!is_import_path(bad), "{bad}");
        }
        assert!(!is_main_module_path("toolchain") && is_main_module_path("tool"));
        assert!(may_be_standard("Html/template") && may_be_standard("go/parser/testdata/x.go"));
        assert!(
            !may_be_standard("example.com/go") && !may_be_standard("database/models") && !may_be_standard("log/extra")
        );
        for bad in [
            "go",
            "type",
            "C",
            "example.com/vendor/lib",
            "vendor/x",
            "example.com/+gen",
            "~x/y",
            "a/-x",
        ] {
            assert!(!is_import_path(bad), "{bad}");
        }
        assert!(is_import_path("example.com/vendor") && is_import_path("example.com/x/.gen/store"));
        assert!(!is_main_module_path("~m") && !is_main_module_path("+m"));
        assert_eq!(built_states(&built_alias([Built::Yes; CONFIGS])), [Built::Yes; CONFIGS]);
        let mut some = [Built::No; CONFIGS];
        (some[0], some[1], some[3], some[6], some[7], some[8], some[11]) = (
            Built::Yes,
            Built::Cgo,
            Built::Broken,
            Built::NameOnly,
            Built::Unknown,
            Built::Yes,
            Built::Yes,
        );
        assert_eq!(
            (built_alias(some).as_str(), built_states(&built_alias(some))),
            ("built 1c0x00 nu1001", some)
        );
        assert_eq!(config(7), (("linux", "arm64"), false));
    }

    #[test]
    fn the_lists_of_go_are_there() {
        for std in ["fmt", "net/http", "log/slog", "arena", "cmd/vet", "simd"] {
            assert!(is_standard_package(std), "{std}");
        }
        assert!(!is_standard_package("log/extra"));
        assert!(godebug_fits("panicnil", "1"));
        assert!(!godebug_fits("nosuchsetting", "1"));
        // Removed: the new value is fine, an old one is refused.
        assert!(godebug_fits("asynctimerchan", "0"));
        assert!(!godebug_fits("asynctimerchan", "1") && !godebug_fits("asynctimerchan", "2"));
        assert!(!godebug_fits("x509sha1", "1"));
    }
}
