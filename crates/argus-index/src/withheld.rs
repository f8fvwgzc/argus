//! What of a file may be shown. What in a configuration file can be a secret goes into no graph, no
//! pack and no answer of a tool: who asks for `application.yml` has to know which keys it has, not what
//! the password is. In the settings of one installation (`.env`, `application.yml`) that is every text.
//! The names of keys, numbers, yes and no, versions and `${VARIABLES}` stay. In code and in documents
//! only what has the shape of a key of a known service is left out.
//!
//! A line stays a line, so every line number still holds. What went through here once comes out the
//! same a second time, so what an older Argus stored can go through it again.

pub(crate) mod constants;
mod names;
mod reader;
mod shapes;
#[cfg(test)]
mod tests;
mod values;

use crate::lang_of;
use reader::Reader;
use std::borrow::Cow;
use std::ops::Range;

/// Stands in the place of a value.
pub const NOT_SHOWN: &str = "<value not shown>";

/// Said once where a source with [`NOT_SHOWN`] in it is shown: who changes it needs the text itself.
pub const ABOUT_NOT_SHOWN: &str =
    "`<value not shown>` stands in the place of a value. Read the file itself before you change such a line.";

/// How the settings of a file are written.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Form {
    Yaml,
    Toml,
    Json,
    /// `NAME=value` or `name: value`, line by line: `.env`, `.properties`, `.ini`, and every file of
    /// a kind that is not known.
    Lines,
    /// `<password>value</password>`: `pom.xml`, `web.config`.
    Tags,
    /// The whole file is a secret: `id_rsa`, `.netrc`.
    Sealed,
    /// The schema of a database: `CREATE USER shop PASSWORD 'value'`, `url = "postgresql://..."`.
    Schema,
    /// Code and documents, which have no settings.
    Text,
}

impl Form {
    /// Whether every value in it has a key in front of it.
    fn has_keys(self) -> bool {
        matches!(self, Form::Yaml | Form::Toml | Form::Json)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Settings {
    form: Form,
    /// The settings of one installation (`application.yml`, `.env`): any text in it can be a secret.
    strict: bool,
    /// Its keys say nothing: what a program tells its users in one language (`"password": "Your
    /// password"`), and a schema of JSON.
    quiet: bool,
    /// Only a blank stands between a key and its value: `requirepass value` of `redis.conf`.
    bare: bool,
}

impl Settings {
    fn of(path: &str) -> Settings {
        let path = path.replace('\\', "/").to_ascii_lowercase();
        let (folders, file) = path.rsplit_once('/').unwrap_or(("", &path));
        let folders: Vec<&str> = folders.split('/').collect();
        // `application.yml.example` is written as `application.yml` is.
        let mut name = file;
        let mut is_pattern = false;
        while let Some((before, last)) = name.rsplit_once('.').filter(|(before, last)| is_copy(before, last)) {
            is_pattern |= PATTERNS.contains(&last);
            name = before;
        }
        let ending = name.rsplit_once('.').map_or("", |(_, ending)| ending);
        let is_env = ending == "env" || name.starts_with(".env.") || name == ".envrc";
        let form = match ending {
            _ if is_env => Form::Lines,
            _ if SEALED.contains(&name) || SEALED_ENDINGS.contains(&ending) => Form::Sealed,
            _ if is_lock(name) || TEXT_ENDINGS.contains(&ending) => Form::Text,
            "sql" | "prisma" | "cypher" | "cyp" | "cql" => Form::Schema,
            _ if TAG_ENDINGS.contains(&ending) => Form::Tags,
            "yaml" | "yml" => Form::Yaml,
            "toml" => Form::Toml,
            _ if JSON_ENDINGS.contains(&ending) => Form::Json,
            _ if lang_of(name).is_some() => Form::Text,
            _ => Form::Lines,
        };
        // `values.schema.json` says which values there can be, and has none.
        let is_schema = name.contains(".schema.");
        // What is in a file with settings, and in `secrets/db_password.txt`.
        let has_settings = form.has_keys() || matches!(ending, "properties" | "env" | "conf" | "ini" | "cfg");
        let is_plain = matches!(ending, "" | "txt");
        let is_secret_folder = folders.last().is_some_and(|f| SECRET_FOLDERS.contains(f)) && !is_manifest(name);
        Settings {
            form,
            strict: !is_pattern
                && !is_schema
                && (is_env
                    || has_settings && (is_of_installation(name) || is_secret_folder)
                    || is_plain && is_secret_folder),
            quiet: is_schema || is_translation(&folders, name),
            bare: matches!(ending, "conf" | "cfg" | "cnf") || matches!(name, ".htaccess" | "caddyfile"),
        }
    }
}

/// Endings of a copy of a file, and of a pattern for one, whose values are made up or left out.
const COPIES: &[&str] = &["bak", "old", "orig", "local", "disabled"];
const PATTERNS: &[&str] = &["example", "sample", "dist", "template", "tmpl", "tpl", "j2", "erb"];

fn is_copy(before: &str, last: &str) -> bool {
    !before.is_empty() && (COPIES.contains(&last) || PATTERNS.contains(&last))
}

const JSON_ENDINGS: &[&str] = &[
    "json",
    "jsonc",
    "json5",
    "jsonl",
    "ndjson",
    "ipynb",
    "har",
    "tfstate",
    "webmanifest",
    "code-workspace",
];
/// Code that Argus does not read, and pictures.
const TEXT_ENDINGS: &[&str] = &[
    "bzl", "bazel", "svg", "proto", "graphql", "graphqls", "gql", "thrift", "fbs",
];
const TAG_ENDINGS: &[&str] = &["xml", "config", "props", "targets", "csproj", "plist"];
const SEALED: &[&str] = &[
    ".netrc",
    "_netrc",
    ".pgpass",
    ".htpasswd",
    "htpasswd",
    ".git-credentials",
    ".vault-token",
    "id_rsa",
    "id_dsa",
    "id_ecdsa",
    "id_ed25519",
];
const SEALED_ENDINGS: &[&str] = &["pem", "key", "p8", "ppk"];
const SECRET_FOLDERS: &[&str] = &["secrets", ".secrets", "credentials", ".aws"];

/// `Cargo.lock`, `package-lock.json`: versions and hashes.
fn is_lock(name: &str) -> bool {
    name.ends_with(".lock") || name.ends_with("-lock.json") || name.ends_with("-lock.yaml") || name == "go.sum"
}

/// The file that says what a package is. A package that is called `secrets` has one too.
fn is_manifest(name: &str) -> bool {
    matches!(
        name,
        "cargo.toml" | "package.json" | "pyproject.toml" | "tsconfig.json" | "composer.json"
    )
}

/// The files that hold the settings of one installation, by the start of their names. `secret_scanning.yml`
/// is about something else.
fn is_of_installation(name: &str) -> bool {
    const STARTS: &[&str] = &[
        "application",
        "bootstrap",
        "appsettings",
        "local.settings",
        "secrets",
        "secret",
        "credentials",
        "credential",
        "values",
    ];
    // A chart ships its `values.yaml` for everybody. `values-prod.yaml` is of one installation.
    if matches!(name, "values.yaml" | "values.yml") {
        return false;
    }
    STARTS.iter().any(|start| {
        let rest = name.strip_prefix(start);
        rest.is_some_and(|rest| rest.starts_with(['.', '-', '_']) && !rest.contains("scan"))
    })
}

/// `locales/en.json`, `i18n/de/login.yml`, `messages/zh-Hant.json`, `messages_en.properties`.
fn is_translation(folders: &[&str], name: &str) -> bool {
    let is_language = |word: &str| {
        let (language, region) = word.split_once(['-', '_']).unwrap_or((word, "us"));
        let is_word =
            |word: &str, most| (2..=most).contains(&word.len()) && word.bytes().all(|b| b.is_ascii_alphabetic());
        is_word(language, 3) && is_word(region, 4)
    };
    let stem = name.split('.').next().unwrap_or(name);
    let holds_languages = |f: &&str| matches!(*f, "messages" | "lang" | "langs" | "language" | "languages");
    let holds_translations =
        |f: &&str| matches!(*f, "i18n" | "l10n" | "locale" | "locales" | "_locales" | "translations");
    folders.iter().any(holds_translations)
        || folders.last().is_some_and(holds_languages) && is_language(stem)
        || stem.strip_prefix("messages_").is_some_and(is_language)
        || name == "messages.properties"
}

/// The bytes of a file without what is not shown: the same bytes when that is nothing.
pub fn withhold_source<'a>(path: &str, src: &'a [u8]) -> Cow<'a, [u8]> {
    match withhold(path, &String::from_utf8_lossy(src)) {
        Cow::Borrowed(_) => Cow::Borrowed(src),
        Cow::Owned(shown) => Cow::Owned(shown.into_bytes()),
    }
}

/// The text of a file, or of a part of it, without what is not shown.
pub fn withhold<'a>(path: &str, text: &'a str) -> Cow<'a, str> {
    let mut hidden = Reader::read(text, Settings::of(path));
    hidden.retain(|range| !range.is_empty());
    if hidden.is_empty() {
        return Cow::Borrowed(text);
    }
    hidden.sort_by_key(|range| (range.start, range.end));
    let mut whole: Vec<Range<usize>> = Vec::new();
    for range in hidden {
        match whole.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => whole.push(range),
        }
    }
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for range in whole {
        out.push_str(&text[from..range.start]);
        out.push_str(NOT_SHOWN);
        // The lines that a value goes over stay, without what was in them.
        out.extend(text[range.clone()].chars().filter(|c| *c == '\n'));
        from = range.end;
    }
    out.push_str(&text[from..]);
    Cow::Owned(out)
}
