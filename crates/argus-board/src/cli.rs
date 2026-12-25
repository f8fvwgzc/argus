//! The two CLIs that can work on an issue: what a run of one is started with,
//! and where they differ.

use crate::events::Event;
use crate::model::Mode;
use crate::{claude, codex};
use argus_core::process::own_group;
use argus_core::terminal::{start_in, Variables};
use argus_providers::{Cli, ProviderId, Use};
use serde_json::Value;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The name Argus's MCP server has in a CLI, and so a part of its tools' names.
pub(crate) const GRAPH: &str = "local_graph";

/// What a run of a CLI is started with.
pub(crate) struct Start {
    pub cli: Cli,
    /// The first two numbers of its version, where that is known.
    pub version: Option<(u64, u64)>,
    /// The model and level that are passed.
    pub pick: Use,
    /// Whether they are named for this run, here or in the CLI's settings.
    pub named: bool,
    pub mode: Mode,
    /// Where it works: a worktree, or the project's folder.
    pub dir: PathBuf,
    /// The project's folder, its main checkout.
    pub project: PathBuf,
    /// Whether the project is a git repository.
    pub git: bool,
    /// The folder the repository keeps its commits in, when the run may change files.
    pub repository: Option<PathBuf>,
    /// The thread to go on with.
    pub thread: Option<String>,
    /// Where the graph tools are; `None` when the CLI is not told of them.
    pub mcp_url: Option<String>,
    /// Settings for Codex, as keys and values of its config.
    pub options: Vec<(String, Value)>,
    pub prompt: String,
}

/// Where the CLIs differ.
pub(crate) struct Dialect {
    pub args: fn(&Start) -> Vec<OsString>,
    /// What one line of output means; `dir` is the folder of the run.
    pub read: fn(&Value, &Path) -> Vec<Event>,
    /// What it says of a thread that was deleted.
    pub lost: &'static str,
    /// What it says when nobody is signed in, or the sign-in no longer holds.
    pub signed_out: &'static [&'static str],
    /// The variable with an API key, which it prefers to the sign-in.
    pub key: &'static str,
    /// The variables a run of it needs.
    pub env: &'static [(&'static str, &'static str)],
    /// Its tokens are those of the whole thread so far, not of the run.
    pub counts_thread: bool,
}

/// The one `provider` speaks, which is a CLI.
pub(crate) fn dialect(provider: ProviderId) -> &'static Dialect {
    match provider {
        ProviderId::Claude => &claude::DIALECT,
        _ => &codex::DIALECT,
    }
}

impl Start {
    /// The process, not started yet, in `terminal` or else with the variables of
    /// this process: its prompt goes to its input, and it leads a group of its
    /// own, so that a stop reaches what it started.
    pub(crate) fn command(&self, terminal: Option<&Variables>) -> Command {
        let program = &self.cli.program;
        let mut command = Command::new(program);
        // First, as it replaces variables this run may need to set.
        start_in(terminal, &mut command, program);
        let dialect = dialect(self.pick.provider);
        command
            .args((dialect.args)(self))
            .current_dir(&self.dir)
            .envs(dialect.env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        match &self.cli.key {
            Some((name, key)) => command.env(name, key.expose()),
            // One the daemon has for an API is not for a run with the sign-in.
            None => command.env_remove(dialect.key),
        };
        own_group(&mut command);
        command
    }

    /// Where the graph tools of this run are. The folder is named, as a CLI does
    /// not say which one it works in.
    pub(crate) fn graph_url(&self) -> Option<String> {
        let folder = encoded(&self.dir.to_string_lossy());
        self.mcp_url.as_ref().map(|url| format!("{url}?repo={folder}"))
    }

    /// `text` without the key this run was given: a command it runs can print it.
    pub(crate) fn redact(&self, text: &str) -> String {
        match &self.cli.key {
            Some((_, key)) => key.redact(text),
            None => text.to_string(),
        }
    }
}

/// `text` as one value of a query.
fn encoded(text: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-._~/".contains(&b);
    let one = |b: u8| match plain(b) {
        true => char::from(b).to_string(),
        false => format!("%{b:02X}"),
    };
    text.bytes().map(one).collect()
}

/// A start for the tests of the arguments.
#[cfg(test)]
pub(crate) fn example(provider: ProviderId, mode: Mode, thread: Option<&str>) -> Start {
    Start {
        cli: Cli {
            program: "/bin/cli".into(),
            key: None,
        },
        version: None,
        named: false,
        pick: Use {
            provider,
            model: String::new(),
            effort: String::new(),
        },
        mode,
        dir: "/w t".into(),
        project: "/w t".into(),
        git: true,
        repository: None,
        thread: thread.map(String::from),
        mcp_url: None,
        options: Vec::new(),
        prompt: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use argus_providers::Secret;

    #[test]
    fn the_folder_of_a_run_is_part_of_its_address() {
        let mut start = example(ProviderId::Codex, Mode::Discuss, None);
        assert_eq!(start.graph_url(), None);
        start.mcp_url = Some("http://127.0.0.1:1/mcp".into());
        start.dir = "/w t/ü&\"b\"#1".into();
        let url = "http://127.0.0.1:1/mcp?repo=/w%20t/%C3%BC%26%22b%22%231";
        assert_eq!(start.graph_url().as_deref(), Some(url));
    }

    #[test]
    fn a_key_of_the_daemon_is_not_handed_on() {
        for (provider, name) in [
            (ProviderId::Claude, "ANTHROPIC_API_KEY"),
            (ProviderId::Codex, "CODEX_API_KEY"),
        ] {
            let mut start = example(provider, Mode::Discuss, None);
            let given = |start: &Start| {
                let command = start.command(None);
                let set = command.get_envs().find(|(key, _)| *key == name);
                set.map(|(_, value)| value.map(|v| v.to_os_string()))
            };
            assert_eq!(given(&start), Some(None), "{name} is taken out");
            start.cli.key = Some((name, Secret::parse("sk-1").unwrap()));
            assert_eq!(given(&start), Some(Some("sk-1".into())));
        }
    }

    #[test]
    fn a_run_starts_as_in_the_users_terminal() {
        let mut start = example(ProviderId::Codex, Mode::Discuss, None);
        let given = |start: &Start| {
            let all = [
                ("PATH", "/opt/tools:/usr/bin"),
                ("COMPANY_KEY", "k"),
                ("CODEX_API_KEY", "theirs"),
            ];
            let terminal: Variables = all
                .iter()
                .map(|(name, value)| (name.to_string(), value.into()))
                .collect();
            let command = start.command(Some(&terminal));
            let set = command
                .get_envs()
                .filter_map(|(name, value)| Some(format!("{}={}", name.to_str()?, value?.to_str()?)));
            let mut set: Vec<String> = set.filter(|one| !one.starts_with("CODEX_HOME=")).collect();
            set.sort();
            set
        };
        let path = "PATH=/bin:/opt/tools:/usr/bin";
        // The sign-in counts here, or the key the user gave Argus: not one that lies about.
        assert_eq!(given(&start), ["COMPANY_KEY=k", path]);
        start.cli.key = Some(("CODEX_API_KEY", Secret::parse("sk-1").unwrap()));
        assert_eq!(given(&start), ["CODEX_API_KEY=sk-1", "COMPANY_KEY=k", path]);
    }
}
