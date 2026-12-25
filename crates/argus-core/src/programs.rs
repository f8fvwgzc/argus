//! Programs the user installed (`codex`, `claude`, `gh`): where they are, and
//! the PATH and the environment a child needs to run them.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Where `name` is for this process (see [`find_program_in`]).
pub fn find_program(name: &str) -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    find_program_in(name, std::env::var_os("PATH").as_deref(), home.as_deref())
}

/// Where the Codex CLI is. pnpm and some version managers of Node (fnm, mise, asdf) put it
/// where only the user's shell knows, which is asked when it is nowhere else.
pub fn find_codex() -> Option<PathBuf> {
    find_program("codex").or_else(|| {
        let all = crate::terminal::variables()?;
        let path = all.iter().find(|one| one.0 == "PATH")?;
        find_program_in("codex", Some(&path.1), None)
    })
}

/// `name` on `path`, else in the folders package managers put programs in. An app started
/// from Finder gets only the system folders on PATH, and Codex usually lives elsewhere
/// (Homebrew, npm under nvm, `~/.local/bin`).
pub fn find_program_in(name: &str, path: Option<&OsStr>, home: Option<&Path>) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = path.map(|p| std::env::split_paths(p).collect()).unwrap_or_default();
    if let Some(home) = home {
        dirs.push(home.join(".local/bin"));
    }
    dirs.push(PathBuf::from("/opt/homebrew/bin"));
    dirs.push(PathBuf::from("/usr/local/bin"));
    if let Some(home) = home {
        // npm under nvm: the newest Node first.
        let mut nodes: Vec<PathBuf> = std::fs::read_dir(home.join(".nvm/versions/node"))
            .map(|d| d.flatten().map(|e| e.path().join("bin")).collect())
            .unwrap_or_default();
        nodes.sort();
        dirs.extend(nodes.into_iter().rev());
        dirs.push(home.join(".volta/bin"));
        dirs.push(home.join(".bun/bin"));
        dirs.push(home.join(".npm-global/bin"));
    }
    dirs.into_iter()
        .filter(|d| !d.as_os_str().is_empty())
        .map(|d| d.join(name))
        .find(|p| is_executable(p))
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
