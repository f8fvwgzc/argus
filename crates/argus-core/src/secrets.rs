//! Files that are likely to hold passwords or keys, by their names.
//!
//! A name can be written in several ways and still be the same file to the system: a Mac makes no
//! difference between `.ENV` and `.env`, nor between `s` and the long s of old prints. And a
//! link with a harmless name can lead to such a file. Whoever shows a file to a program or to
//! another computer asks here with the name as it was given.

use crate::inside::inside;
use std::path::Path;

/// The endings of a pattern for a file with values, which has none itself.
const PATTERNS: [&str; 4] = [".example", ".sample", ".template", ".dist"];
/// Names of files that hold passwords or keys, in small letters.
const SECRET_NAMES: [&str; 10] = [
    ".env",
    ".envrc",
    ".npmrc",
    ".netrc",
    "_netrc",
    ".pypirc",
    ".pgpass",
    ".git-credentials",
    ".htpasswd",
    ".vault-token",
];
/// What such a name begins with.
const SECRET_STARTS: [&str; 6] = [".env.", "id_rsa", "id_dsa", "id_ecdsa", "id_ed25519", "credentials"];
/// What it ends with.
const SECRET_ENDINGS: [&str; 8] = [".pem", ".key", ".p8", ".p12", ".pfx", ".ppk", ".jks", ".keystore"];
/// Files of source code, by their endings. `credentials.rs` is a part of the program.
const CODE_ENDINGS: [&str; 40] = [
    "astro", "c", "cc", "clj", "cpp", "cs", "css", "cts", "dart", "ex", "exs", "fs", "go", "h", "hpp", "html", "java",
    "js", "jsx", "kt", "lua", "m", "md", "mdx", "mjs", "mm", "mts", "php", "proto", "py", "pyi", "rb", "rs", "scala",
    "scss", "svelte", "swift", "ts", "tsx", "vue",
];

/// Signs that nobody sees. Some Macs find a file without them, so `.g<sign>it` is `.git` there.
pub fn is_unseen(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

/// The small letters of a name as the system compares them: a few letters have the same capital
/// (`s` has two).
fn folded(name: &str) -> String {
    if name.is_ascii() {
        return name.to_ascii_lowercase();
    }
    let seen: String = name.chars().filter(|c| !is_unseen(*c)).collect();
    seen.to_lowercase().to_uppercase().to_lowercase()
}

/// Whether a file of this name is likely to hold passwords or keys. `path` is where it lies in a
/// project or only its name; its folders do not count.
pub fn looks_secret(path: &str) -> bool {
    let path = path.trim_end_matches('/');
    let name = folded(path.rsplit(['/', '\\']).next().unwrap_or(path));
    if PATTERNS.iter().any(|end| name.ends_with(end)) {
        return false;
    }
    let is_code = || {
        let ending = name.rsplit_once('.').map(|(_, ending)| ending);
        ending.is_some_and(|ending| CODE_ENDINGS.contains(&ending))
    };
    SECRET_NAMES.contains(&name.as_str())
        || SECRET_STARTS.iter().any(|start| name.starts_with(start)) && !(name.starts_with("credentials") && is_code())
        || SECRET_ENDINGS.iter().any(|end| name.ends_with(end))
        || name.contains(".tfstate")
}

/// Whether `path` in `root` leads by a link, or by another way to write its name, to a file that
/// [`looks_secret`], or into the `.git` of the repository. A file that has such a name itself is
/// for [`looks_secret`].
pub fn leads_to_secret(root: &Path, path: impl AsRef<Path>) -> bool {
    let (Some(real), Ok(root)) = (inside(root, path), root.canonicalize()) else {
        return false;
    };
    let Ok(real) = real.strip_prefix(&root) else {
        return false;
    };
    let is_of_git = real
        .components()
        .any(|part| folded(&part.as_os_str().to_string_lossy()) == ".git");
    is_of_git || looks_secret(&real.to_string_lossy())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_says_whether_a_file_is_likely_to_hold_a_secret() {
        for path in [
            ".env",
            "web/.env",
            "web/.env/",
            ".env.local",
            ".ENV.Production",
            ".envrc",
            "certs/server.pem",
            "server.KEY",
            "a.p12",
            "a.pfx",
            "id_rsa",
            "id_rsa.pub",
            "ssh/id_ed25519_work",
            "release.keystore",
            "credentials",
            "credentials.json",
            "aws/credentials.csv",
            "config/credentials.yml.enc",
            ".npmrc",
            "web\\.netrc",
            ".pypirc",
            "terraform.tfstate",
            "terraform.tfstate.backup",
        ] {
            assert!(looks_secret(path), "{path}");
        }
        for path in [
            ".env.example",
            ".env.sample",
            ".env.template",
            "web/.env.dist",
            ".env.production.example",
            "credentials.json.example",
            "environment.ts",
            ".environment",
            "src/env.rs",
            "src/credentials.rs",
            "web/credentials-form.tsx",
            "keys.md",
            "monkey",
            "secrets/readme.md",
            "credentials/readme.md",
            "",
        ] {
            assert!(!looks_secret(path), "{path}");
        }
    }

    #[test]
    fn a_letter_that_is_the_same_to_the_system_hides_no_name() {
        for path in [
            "infra/prod.tf\u{17f}tate",
            "keys/id_r\u{17f}a",
            "deploy.\u{212a}ey",
            ".pgpa\u{17f}s",
            ".pgpa\u{df}",
            ".e\u{200b}nv",
        ] {
            assert!(looks_secret(path), "{path}");
        }
        for path in ["src/gr\u{fc}\u{df}e.ts", "\u{212a}elvin.md", "\u{e9}nv"] {
            assert!(!looks_secret(path), "{path}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_secret_is_one() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("shop");
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        for file in [".env", "notes.md", ".git/config"] {
            std::fs::write(root.join(file), "x").unwrap();
        }
        symlink("../.env", root.join("docs/env.md")).unwrap();
        symlink("docs/env.md", root.join("twice.md")).unwrap();
        symlink(".git/config", root.join("config.txt")).unwrap();
        symlink("../notes.md", root.join("docs/notes.md")).unwrap();
        for path in ["docs/env.md", "twice.md", "config.txt", ".env", ".git/config"] {
            assert!(leads_to_secret(&root, path), "{path}");
        }
        for path in ["docs/notes.md", "notes.md", "gone.md"] {
            assert!(!leads_to_secret(&root, path), "{path}");
        }
        assert!(leads_to_secret(&root, root.join("docs/env.md")));
    }
}
