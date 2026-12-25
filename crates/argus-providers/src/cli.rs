//! The Codex CLI and Claude Code: which version it is, and whether somebody is
//! signed in. What they print may hold an email address, so nothing of it is
//! kept or shown but the version and the kind of sign-in.

use crate::model::State;
use crate::{key_variable, Cli, ProviderId};
use argus_core::process::{output, Output};
use argus_core::terminal::{self, start_in};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// For each question. They answer within a second; a first start may be slow.
const LIMIT: Duration = Duration::from_secs(20);

/// What a look at a provider found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Seen {
    /// `Ready`, `NotSignedIn` or `Failed`.
    pub state: State,
    /// One sentence for the user.
    pub detail: String,
    /// Of a CLI; `None` when it cannot even say that.
    pub version: Option<String>,
}

/// What a CLI says about its sign-in.
enum SignIn {
    /// Somebody is signed in, in these words.
    Is(String),
    Nobody,
    /// It has one that it cannot read.
    Damaged,
    /// It does not say.
    Unknown,
}

/// What to run in Terminal to sign in to a CLI.
pub fn sign_in_command(id: ProviderId) -> &'static str {
    match id {
        ProviderId::Claude => "claude auth login",
        _ => "codex login",
    }
}

/// Ask a CLI something.
pub(crate) fn ask(id: ProviderId, cli: &Cli, args: &[&str]) -> std::io::Result<Output> {
    output(command(id, cli, args), LIMIT)
}

/// The process, in the environment a run gets: a key of the daemon's own is
/// not for a run with the sign-in, so it must not count as one here.
fn command(id: ProviderId, cli: &Cli, args: &[&str]) -> Command {
    let mut command = Command::new(&cli.program);
    // Claude Code's sign-in could be another one there.
    let terminal = (id == ProviderId::Codex).then(terminal::variables).flatten();
    start_in(terminal.as_ref(), &mut command, &cli.program);
    command.args(args);
    match &cli.key {
        Some((name, key)) => command.env(name, key.expose()),
        None => command.env_remove(key_variable(id)),
    };
    command
}

/// Look at the CLI `program` of `id`: its version, then the sign-in a run
/// without a key has. `variable` reads a variable of this process.
pub(crate) fn look(id: ProviderId, program: &Path, variable: &crate::Variable) -> Seen {
    let cli = Cli {
        program: program.to_path_buf(),
        key: None,
    };
    let Some(version) = version(id, &cli) else {
        return Seen {
            state: State::Failed,
            detail: format!(
                "{} does not start. Run `{} --version` in Terminal to see why.",
                id.name(),
                id.id()
            ),
            version: None,
        };
    };
    let said = match id {
        ProviderId::Claude => ask(id, &cli, &["auth", "status"]).map(|out| claude_sign_in(&out)),
        _ => ask(id, &cli, &["login", "status"]).map(|out| codex_sign_in(&out)),
    };
    // Claude Code counts a gateway as a sign-in, Codex says "not logged in".
    let signed_in = match said.unwrap_or(SignIn::Unknown) {
        SignIn::Nobody if id == ProviderId::Codex => own_provider_of_codex(variable).map_or(SignIn::Nobody, SignIn::Is),
        said => said,
    };
    let (state, detail) = match signed_in {
        SignIn::Is(how) => (State::Ready, how),
        SignIn::Nobody => (
            State::NotSignedIn,
            format!(
                "Nobody is signed in. Run `{}` in Terminal, then check again.",
                sign_in_command(id)
            ),
        ),
        SignIn::Damaged => (
            State::Failed,
            format!(
                "{} cannot read its own sign-in. Run `{}` in Terminal, then check again.",
                id.name(),
                sign_in_command(id)
            ),
        ),
        SignIn::Unknown => (
            State::Failed,
            format!(
                "{} did not say whether somebody is signed in. Update it, then check again.",
                id.name()
            ),
        ),
    };
    Seen {
        state,
        detail,
        version: Some(version),
    }
}

/// Which version a CLI is, `None` when it cannot even say that.
pub(crate) fn version(id: ProviderId, cli: &Cli) -> Option<String> {
    let out = ask(id, cli, &["--version"]).ok()?;
    version_in(&out.stdout).filter(|_| out.ok)
}

/// `(0, 180)` of `0.180.0`: what a CLI does differently goes by these two.
pub(crate) fn major_minor(version: &str) -> Option<(u64, u64)> {
    let mut numbers = version.split('.').map(|number| number.parse().ok());
    Some((numbers.next()??, numbers.next()??))
}

/// `0.160.0` in `codex-cli 0.160.0`, `2.1.302` in `2.1.302 (Claude Code)`.
fn version_in(text: &str) -> Option<String> {
    let version = text
        .split_whitespace()
        .find(|word| word.starts_with(|c: char| c.is_ascii_digit()))?;
    Some(argus_projects::one_line(version, 40))
}

/// What `codex login status` says. That somebody is signed in, the exit code says: of a
/// key Codex 0.160 writes "Logged in using an API key", and 0.180 "API key configured".
fn codex_sign_in(out: &Output) -> SignIn {
    let said = format!("{}{}", out.stdout, out.stderr);
    if said.contains("Not logged in") {
        return SignIn::Nobody;
    }
    if !out.ok {
        return match said.contains("Error checking login status") {
            true => SignIn::Damaged,
            false => SignIn::Unknown,
        };
    }
    let how = if said.contains("ChatGPT") {
        "Signed in with ChatGPT"
    } else if said.contains("API key") {
        "Signed in with an API key"
    } else {
        "Signed in"
    };
    SignIn::Is(how.to_string())
}

/// What Codex works with when nobody is signed in: another model provider in
/// its settings.
fn own_provider_of_codex(variable: &crate::Variable) -> Option<String> {
    let set = |name: &str| variable(name).filter(|value| !value.trim().is_empty());
    let home = match set("CODEX_HOME") {
        Some(home) => PathBuf::from(home),
        None => Path::new(&set("HOME")?).join(".codex"),
    };
    let provider = argus_projects::own_model_provider(&home)?;
    Some(format!(
        "Uses the model provider {} of Codex's own settings",
        argus_projects::one_line(&provider, 60)
    ))
}

/// The same of `claude auth status`, which prints JSON.
fn claude_sign_in(out: &Output) -> SignIn {
    let said: Value = serde_json::from_str(&out.stdout).unwrap_or_default();
    let how = match said["loggedIn"].as_bool() {
        None => return SignIn::Unknown,
        Some(false) => return SignIn::Nobody,
        Some(true) => said["authMethod"].as_str().unwrap_or(""),
    };
    let how = match how {
        "claude.ai" => "Signed in with a Claude account",
        how if how.contains("api_key") => "Signed in with an API key",
        _ => "Signed in",
    };
    SignIn::Is(how.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Secret;

    #[test]
    fn a_version_is_read_by_its_first_two_numbers() {
        for (said, version) in [
            ("codex-cli 0.180.0\n", Some((0, 180))),
            ("codex-cli 0.181.0-alpha.3", Some((0, 181))),
            ("2.1.302 (Claude Code)", Some((2, 1))),
            ("codex-cli 7", None),
            ("codex", None),
        ] {
            assert_eq!(version_in(said).and_then(|v| major_minor(&v)), version, "{said}");
        }
    }

    #[test]
    fn a_cli_is_asked_with_the_key_a_run_gets_and_no_other() {
        for (id, name) in [
            (ProviderId::Claude, "ANTHROPIC_API_KEY"),
            (ProviderId::Codex, "CODEX_API_KEY"),
        ] {
            let mut cli = Cli {
                program: "/bin/cli".into(),
                key: None,
            };
            let given = |cli: &Cli| {
                let command = command(id, cli, &["--version"]);
                let set = command.get_envs().find(|(key, _)| *key == name);
                set.map(|(_, value)| value.map(|v| v.to_os_string()))
            };
            assert_eq!(given(&cli), Some(None), "{name} is taken out");
            cli.key = Some((name, Secret::parse("sk-1").unwrap()));
            assert_eq!(given(&cli), Some(Some("sk-1".into())));
        }
    }
}
