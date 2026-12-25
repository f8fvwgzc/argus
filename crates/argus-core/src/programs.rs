//! Programs the user installed (`codex`, `claude`, `gh`): where they are, and
//! the PATH and the environment a child needs to run them.

use crate::terminal;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Where `name` is for this process (see [`find_program_in`]).
pub fn find_program(name: &str) -> Option<PathBuf> {
    find_program_in(name, std::env::var_os("PATH").as_deref(), home().as_deref())
}

/// Where the Codex CLI is: the one that the user's terminal finds, as it is updated there.
pub fn find_codex() -> Option<PathBuf> {
    let (path, home) = (std::env::var_os("PATH"), home());
    let find =
        |terminal: fn() -> Option<OsString>| find_as_in_terminal("codex", path.as_deref(), home.as_deref(), terminal);
    // It may have been installed since the shell was asked.
    find(terminal::path).or_else(|| find(terminal::path_now))
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// `name` on `path`, else in the folders package managers put programs in. An app started
/// from Finder gets only the system folders on PATH, and Codex usually lives elsewhere
/// (Homebrew, npm under nvm, `~/.local/bin`).
pub fn find_program_in(name: &str, path: Option<&OsStr>, home: Option<&Path>) -> Option<PathBuf> {
    let dirs = path.into_iter().flat_map(std::env::split_paths);
    all_in(dirs.chain(usual_folders(home)), name).next()
}

/// The same, but when several of those folders have one, each Node its own say, the first
/// on the PATH of the user's `terminal` counts. It is asked for that only then, and when
/// none has one: pnpm and some version managers of Node (fnm, mise, asdf) put programs
/// where only the user's shell knows.
fn find_as_in_terminal(
    name: &str,
    path: Option<&OsStr>,
    home: Option<&Path>,
    terminal: impl FnOnce() -> Option<OsString>,
) -> Option<PathBuf> {
    if let Some(program) = find_on(path, name) {
        return Some(program);
    }
    let usual: Vec<PathBuf> = all_in(usual_folders(home).into_iter(), name).collect();
    let file = |program: &PathBuf| program.canonicalize().ok();
    if usual
        .first()
        .is_some_and(|first| usual.iter().all(|other| file(other) == file(first)))
    {
        return usual.into_iter().next();
    }
    // fnm gives every new shell a folder of its own, which leads to the same one.
    let real = |folder: PathBuf| folder.canonicalize().unwrap_or(folder);
    let path = terminal();
    let mut in_terminal = all_in(path.iter().flat_map(std::env::split_paths).map(real), name);
    in_terminal.next().or_else(|| usual.into_iter().next())
}

fn find_on(path: Option<&OsStr>, name: &str) -> Option<PathBuf> {
    all_in(path.into_iter().flat_map(std::env::split_paths), name).next()
}

/// The folders package managers put programs in.
fn usual_folders(home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(home) = home {
        dirs.push(home.join(".local/bin"));
    }
    dirs.push(PathBuf::from("/opt/homebrew/bin"));
    dirs.push(PathBuf::from("/usr/local/bin"));
    if let Some(home) = home {
        // npm under nvm: the newest Node first.
        let mut nodes: Vec<PathBuf> = std::fs::read_dir(home.join(".nvm/versions/node"))
            .map(|d| d.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        nodes.sort_by_key(|node| node_version(node));
        dirs.extend(nodes.into_iter().rev().map(|node| node.join("bin")));
        dirs.push(home.join(".volta/bin"));
        dirs.push(home.join(".bun/bin"));
        dirs.push(home.join(".npm-global/bin"));
    }
    dirs
}

/// Every program `name` in `dirs`, in that order.
fn all_in<'a>(dirs: impl Iterator<Item = PathBuf> + 'a, name: &'a str) -> impl Iterator<Item = PathBuf> + 'a {
    dirs.filter(|dir| !dir.as_os_str().is_empty())
        .map(move |dir| dir.join(name))
        .filter(|program| is_executable(program))
}

/// The numbers of a folder like `v22.12.0`.
fn node_version(folder: &Path) -> Vec<u64> {
    let name = folder.file_name().unwrap_or_default().to_string_lossy();
    let numbers = name.trim_start_matches('v').split('.');
    numbers.map_while(|number| number.parse().ok()).collect()
}

/// What another file in the place of this one does not share with it, nor the same one after
/// it was written. Package managers give a new program the size and the time of the old one.
pub fn identity(file: &Path) -> Option<(u64, i64)> {
    let file = std::fs::metadata(file).ok()?;
    #[cfg(unix)]
    let identity = {
        use std::os::unix::fs::MetadataExt;
        (file.ino(), file.ctime() * 1_000_000_000 + file.ctime_nsec())
    };
    #[cfg(not(unix))]
    let identity = (file.len(), 0);
    Some(identity)
}

/// Whether `program` only starts the real one, as those of Volta, mise and pnpm do: such a file
/// can stay the same when Codex is updated. What npm and Homebrew install lies in a folder that
/// is named after Codex.
pub fn is_starter(program: &Path) -> bool {
    is_starter_in(program, home().as_deref())
}

fn is_starter_in(program: &Path, home: Option<&Path>) -> bool {
    let file = program.canonicalize().unwrap_or_else(|_| program.to_path_buf());
    let folder = file.parent().unwrap_or(Path::new(""));
    // The user can be called so as well.
    let home = home.and_then(|home| home.canonicalize().ok());
    let below = home.and_then(|home| folder.strip_prefix(home).ok()).unwrap_or(folder);
    let mut names = below.components().map(|part| part.as_os_str().to_string_lossy());
    !names.any(|name| name.contains("codex"))
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// The PATH for a child that runs `program`: its own folder first, then this
/// process's PATH. Codex from npm is a script that starts `node` from PATH, and
/// a daemon started by launchd has only the system folders there.
pub fn path_for(program: &Path) -> OsString {
    path_with(program, std::env::var_os("PATH").unwrap_or_default())
}

/// The folder of `program`, then those of `path`.
pub(crate) fn path_with(program: &Path, path: OsString) -> OsString {
    let mut dirs: Vec<PathBuf> = program.parent().map(Path::to_path_buf).into_iter().collect();
    // An empty one stands for the folder the child runs in.
    if !path.is_empty() {
        dirs.extend(std::env::split_paths(&path));
    }
    std::env::join_paths(dirs).unwrap_or(path)
}

/// What a git hook sets: it must not lead a child to that repository.
const GIT_VARIABLES: [&str; 4] = ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR"];
/// What Codex and Claude Code set for the programs they start, by name and by
/// the start of the name. The user's own settings (`CODEX_HOME`,
/// `CLAUDE_CONFIG_DIR`) are not among them.
const SESSION_VARIABLES: [&str; 9] = [
    "CLAUDECODE",
    "CLAUDE_PID",
    "CLAUDE_EFFORT",
    "CODEX_SESSION_ID",
    "CODEX_THREAD_ID",
    "CODEX_TOOL_CALL_ID",
    "CODEX_PERMISSION_PROFILE",
    "CODEX_VERSION",
    "CODEX_CI",
];
const SESSION_PREFIXES: [&str; 4] = ["CLAUDE_CODE_", "CLAUDE_AGENT_SDK_", "CODEX_SANDBOX", "CODEX_INTERNAL_"];

/// Take out of `command`'s environment what belongs to the git hook or the
/// Codex or Claude Code session this process was started from: a child must not
/// take itself for a part of it, nor use its account. Call it before setting
/// the variables the child needs, as it may remove one of the same name.
pub fn clean_env(command: &mut Command) {
    for name in left_over(std::env::vars_os().map(|(name, _)| name)) {
        command.env_remove(name);
    }
}

/// Those of `names` that [`clean_env`] removes.
fn left_over(names: impl Iterator<Item = OsString>) -> Vec<OsString> {
    let names: Vec<OsString> = names.collect();
    let in_claude_code = names.iter().any(|n| n == "CLAUDECODE");
    let unwanted = |name: &OsString| {
        let name = name.to_string_lossy();
        // A cloud the user chose, unless it was that session's choice; the same
        // goes for the address and the key of the API.
        if name.starts_with("CLAUDE_CODE_USE_") || name.starts_with("ANTHROPIC_") {
            return in_claude_code;
        }
        GIT_VARIABLES.contains(&&*name)
            || SESSION_VARIABLES.contains(&&*name)
            || SESSION_PREFIXES.iter().any(|p| name.starts_with(p))
    };
    names.into_iter().filter(unwanted).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn removed(names: &[&str]) -> Vec<String> {
        let left = left_over(names.iter().map(OsString::from));
        left.into_iter().map(|n| n.into_string().unwrap()).collect()
    }

    #[cfg(unix)]
    #[test]
    fn of_several_programs_the_terminals_counts() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let temp = tempfile::tempdir().unwrap();
        let home = &temp.path().canonicalize().unwrap();
        let make = |folder: &str| {
            let folder = home.join(folder);
            std::fs::create_dir_all(&folder).unwrap();
            let program = folder.join("codex-test-x");
            std::fs::write(&program, "").unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
            program
        };
        let path = |folders: &[&str]| std::env::join_paths(folders.iter().map(|folder| home.join(folder))).unwrap();
        let find = |own: &str, terminal: Option<OsString>| {
            find_as_in_terminal("codex-test-x", Some(&path(&[own])), Some(home), || terminal)
        };
        let unasked = || find_as_in_terminal("codex-test-x", Some(&path(&["none"])), Some(home), || panic!("asked"));
        assert_eq!(find("none", None), None);

        // Where only the shell knows; each new one has another link to the same folder.
        let far = make("fnm/v24.1.0/bin");
        symlink(home.join("fnm/v24.1.0"), home.join("shell-1")).unwrap();
        assert_eq!(find("none", Some(path(&["none", "shell-1/bin"]))), Some(far));

        let old = make(".nvm/versions/node/v9.11.2/bin");
        assert_eq!(unasked(), Some(old.clone()), "the only one");
        std::fs::create_dir_all(home.join(".local/bin")).unwrap();
        let link = home.join(".local/bin/codex-test-x");
        symlink(&old, &link).unwrap();
        assert_eq!(unasked(), Some(link.clone()), "it leads to the same file");
        std::fs::remove_file(link).unwrap();

        let new = make(".nvm/versions/node/v22.12.0/bin");
        assert_eq!(find("none", None), Some(new.clone()), "the shell does not say");
        let terminal = path(&[".nvm/versions/node/v9.11.2/bin", ".nvm/versions/node/v22.12.0/bin"]);
        assert_eq!(find("none", Some(terminal)), Some(old));
        assert_eq!(find("none", Some(path(&["none"]))), Some(new), "not on its PATH");
        // What this process has on its own PATH comes before all.
        let own = make("own");
        assert_eq!(find("own", None), Some(own));
    }

    #[cfg(unix)]
    #[test]
    fn a_program_that_starts_another_is_told_from_it() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let make = |file: &str| {
            let file = root.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, "").unwrap();
            file
        };
        std::fs::create_dir_all(root.join("bin")).unwrap();
        for (real, name, starts) in [
            ("lib/node_modules/@openai/codex/bin/codex.js", "npm", false),
            ("Caskroom/codex/0.180.0/codex-aarch64-apple-darwin", "brew", false),
            ("volta/bin/volta-shim", "volta", true),
            ("pnpm/codex", "pnpm", true),
        ] {
            let link = root.join("bin").join(name);
            symlink(make(real), &link).unwrap();
            assert_eq!(is_starter(&link), starts, "{name}");
        }
        let shim = make("codexfan/.volta/bin/volta-shim");
        assert!(is_starter_in(&shim, Some(&root.join("codexfan"))));
        assert!(!is_starter_in(&shim, None));
    }

    #[test]
    fn nothing_of_a_session_reaches_a_child() {
        let own = [
            "PATH",
            "CODEX_HOME",
            "CODEX_API_KEY",
            "CLAUDE_CONFIG_DIR",
            "OPENAI_API_KEY",
            "GIT_EDITOR",
        ];
        assert!(removed(&own).is_empty());
        let sessions = [
            "GIT_DIR",
            "GIT_INDEX_FILE",
            "CODEX_SESSION_ID",
            "CODEX_THREAD_ID",
            "CODEX_TOOL_CALL_ID",
            "CODEX_PERMISSION_PROFILE",
            "CODEX_VERSION",
            "CODEX_SANDBOX_NETWORK_DISABLED",
            "CLAUDE_CODE_SESSION_ID",
            "CLAUDE_AGENT_SDK_VERSION",
            "CLAUDE_PID",
            "CLAUDE_EFFORT",
        ];
        assert_eq!(removed(&sessions), sessions);
    }

    #[test]
    fn the_api_and_the_cloud_stay_unless_a_session_set_them() {
        let chosen = ["ANTHROPIC_API_KEY", "ANTHROPIC_BASE_URL", "CLAUDE_CODE_USE_BEDROCK"];
        assert!(removed(&chosen).is_empty());
        let inside = [&["CLAUDECODE"], &chosen[..]].concat();
        assert_eq!(removed(&inside), inside);
    }
}
