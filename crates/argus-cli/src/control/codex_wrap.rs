//! `argus codex wrap on|off`: Argus's hook in Codex's `hooks.json`, which puts `argus wrap` in front
//! of the commands Codex runs (crates/argus-wrap). How the entry goes in and out without moving
//! another hook is in [`super::codex_hooks`].
//!
//! The file as it was before is kept as `hooks.json.before-argus` while Argus's hook is in, and
//! `off` gives its bytes back when it still holds the same hooks. A file that was not there goes.
//!
//! Codex runs a new hook only after a person has trusted it in Codex. Argus never does that for
//! them: it reads in Codex's config.toml whether they have, and says what is left to do.

use super::codex::{last_set, Codex, CodexPaths, Kind, Layer};
use super::codex_hooks::{self as hooks, Around, Trust};
use super::host::write_atomic;
use super::{Failure, Outcome};
use argus_core::names::BIN;
use argus_wrap::hook::{Places, Required};
use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};
use toml_edit::{Item, Table, TableLike};

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Switch {
    On,
    Off,
}

/// Whether the commands Codex runs go through `argus wrap`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct WrapStatus {
    /// Argus's hook is in Codex's hooks.json, and the program it starts is there.
    pub on: bool,
    /// The person has trusted it in Codex, so Codex runs it.
    pub trusted: bool,
    /// Why commands stay as they are although the hook is there, or would be, in plain words.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked: Option<String>,
    /// What the person still has to do in Codex before the hook runs, in plain words.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub todo: Option<String>,
    /// Hooks of the person's that see or change commands too, and what that means for them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub beside: Option<String>,
    /// Codex's hooks.json.
    pub file: String,
}

/// What was done, for the person.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Done {
    said: String,
    /// What they have to look after.
    pub(super) warning: Option<String>,
}

impl Done {
    pub(super) fn said(said: impl Into<String>) -> Done {
        Done {
            said: said.into(),
            warning: None,
        }
    }

    pub(super) fn text(&self) -> String {
        match &self.warning {
            _ if self.said.is_empty() => self.warning.clone().unwrap_or_default(),
            Some(warning) => format!("{}. {warning}", self.said.trim_end_matches('.')),
            None => self.said.clone(),
        }
    }
}

/// What a person has to do before Codex runs the hook. Where Codex asks for it is in its own guide
/// (learn.chatgpt.com/docs/hooks) and, for the terminal, on its start screen.
fn todo(trust: Trust) -> Option<String> {
    let why = match trust {
        Trust::Given => return None,
        Trust::Missing => "One step is left to you: Codex runs a new hook only after you trust it.",
        Trust::ForAnother => "Argus's hook is not the one you trusted in Codex before, so Codex does not run it.",
        Trust::SwitchedOff => {
            return Some(
                "Argus's hook is switched off in Codex. In a terminal start codex and type /hooks, or open Settings > \
                 Hooks in the Codex app. Then switch on the one that runs \"argus hook codex\"."
                    .to_string(),
            );
        }
    };
    Some(format!(
        "{why} Start codex in a terminal. When it asks \"Hooks need review\", choose Review hooks, then PreToolUse, \
         then the hook with the command \"argus hook codex\", and press t. When it does not ask, type /hooks. In the \
         Codex app that is under Settings > Hooks."
    ))
}

/// The tables of a list, written as `[[name]]` or in one line.
fn tables(list: Option<&Item>) -> Vec<&dyn TableLike> {
    match list {
        Some(Item::ArrayOfTables(all)) => all.iter().map(|table| table as &dyn TableLike).collect(),
        Some(Item::Value(toml_edit::Value::Array(all))) => {
            let all = all.iter().filter_map(|value| value.as_inline_table());
            all.map(|table| table as &dyn TableLike).collect()
        }
        _ => Vec::new(),
    }
}

/// The groups of hooks in config.toml, where Codex takes them too, each with its event.
fn groups_in(config: &Table) -> Vec<(&str, &dyn TableLike)> {
    let events = config.get("hooks").and_then(|hooks| hooks.as_table_like());
    let events = events.into_iter().flat_map(|events| events.iter());
    let groups = events.map(|(event, list)| (event, tables(Some(list))));
    groups
        .flat_map(|(event, list)| list.into_iter().map(move |group| (event, group)))
        .collect()
}

fn rtk_in(config: &Table) -> bool {
    let hooks = groups_in(config)
        .into_iter()
        .flat_map(|(_, group)| tables(group.get("hooks")));
    let mut lines = hooks.filter_map(|hook| hook.get("command").and_then(|line| line.as_str()));
    lines.any(hooks::is_rtk)
}

/// The hooks around commands in config.toml.
fn around_in(config: &Table) -> Vec<Around> {
    let mut found = Vec::new();
    for (event, group) in groups_in(config) {
        let text = |table: &dyn TableLike, key: &str| Some(table.get(key)?.as_str()?.to_string());
        if !hooks::AROUND.contains(&event) || !hooks::is_for_commands(text(group, "matcher").as_deref()) {
            continue;
        }
        found.extend(tables(group.get("hooks")).into_iter().map(|hook| Around {
            event: event.to_string(),
            what: text(hook, "command").or(text(hook, "type")).unwrap_or_default(),
        }));
    }
    found.retain(|hook| !hooks::is_ours(&hook.what));
    found
}

/// What other hooks around commands mean beside Argus's, for the person: Codex gives each hook
/// before a command the command as the model wrote it, and takes the change of the one that ends
/// last (codex-rs/hooks/src/events/pre_tool_use.rs).
fn beside(others: &[Around]) -> Option<String> {
    let named = |wanted: &dyn Fn(&str) -> bool| {
        let names: Vec<&str> = others
            .iter()
            .filter(|h| wanted(&h.event))
            .map(|h| h.what.as_str())
            .collect();
        let more = names.len().saturating_sub(2);
        let first = names.iter().take(2).copied().collect::<Vec<_>>().join(", ");
        match (names.is_empty(), more) {
            (true, _) => None,
            (_, 0) => Some(first),
            _ => Some(format!("{first} and {more} more")),
        }
    };
    let before = named(&|event| event == hooks::AROUND[0]).map(|names| {
        format!(
            "Codex also runs another hook before commands ({names}). It can refuse a command as before. But if it \
             changes one that Argus shortens too, only one of the two changes counts."
        )
    });
    let after = named(&|event| event != hooks::AROUND[0]).map(|names| {
        format!("Hooks that look at commands later ({names}) get \"argus wrap git log\" where Codex wrote \"git log\".")
    });
    let said: Vec<String> = before.into_iter().chain(after).collect();
    (!said.is_empty()).then(|| said.join(" "))
}

/// The setting that turns Codex's hooks off, when one does: what a company requires wins over the
/// settings files.
fn hooks_off<'a>(layers: &'a [Layer], requirements: &'a [Layer]) -> Option<(&'a bool, &'a Layer)> {
    let set = |all: &'a [Layer]| last_set(all, |says| says.hooks.as_ref());
    set(requirements).or_else(|| set(layers)).filter(|(on, _)| !**on)
}

impl Codex<'_> {
    fn hooks_fail(&self, why: impl std::fmt::Display) -> Failure {
        Failure::new(format!("{}: {why}", self.paths.hooks.display()))
    }

    fn hooks_text(&self) -> Outcome<String> {
        match std::fs::read_to_string(&self.paths.hooks) {
            Ok(text) => Ok(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(e) => Err(self.hooks_fail(format!("cannot read it: {e}"))),
        }
    }

    /// Where the hook looks for the rules of Codex and of a company, and for the user's shell.
    pub fn hook_places(&self) -> Places {
        let folder = |file: &Path| file.parent().map(Path::to_path_buf).unwrap_or_default();
        Places {
            codex_home: folder(&self.paths.hooks),
            system: folder(&self.company.requirements),
            noted: self.noted.clone(),
            home: std::env::home_dir(),
            shell: argus_wrap::startup::started_by(),
        }
    }

    /// Whether Argus's hook is in hooks.json.
    pub fn has_hook(&self) -> bool {
        let text = std::fs::read_to_string(&self.paths.hooks).unwrap_or_default();
        hooks::parse(&text).is_ok_and(|file| hooks::entry(&file).is_some())
    }

    /// Why Codex runs no hook of a person's: the company's doing.
    fn company_blocks(&self, layers: &[Layer], requirements: &[Layer], managed: &[Required]) -> Option<String> {
        if self.hook_places().only_managed_hooks(managed.to_vec()) {
            return Some(
                "Your company lets Codex run only its own hooks (allow_managed_hooks_only), so Argus cannot shorten \
                 what commands print before Codex reads it."
                    .to_string(),
            );
        }
        let (_, layer) = hooks_off(layers, requirements).filter(|(_, layer)| layer.kind == Kind::Company)?;
        Some(format!(
            "Your company turns hooks off in Codex ([features] hooks = false in {}), so Argus cannot shorten what \
             commands print before Codex reads it.",
            layer.source
        ))
    }

    /// RTK's hook, where it is: Argus's does not go beside it.
    fn rtk_blocks(&self, config: &Table, file: &Value) -> Option<String> {
        let path = match rtk_in(config) {
            true => &self.paths.config,
            false => hooks::lines(file)
                .into_iter()
                .any(hooks::is_rtk)
                .then_some(&self.paths.hooks)?,
        };
        Some(format!(
            "RTK's hook is set up in Codex ({}). Both change the same commands, and only one of them would win. To use \
             Argus's, remove RTK's first:  rtk init -g --codex --uninstall",
            path.display()
        ))
    }

    /// Why no command is wrapped whatever hooks.json says.
    fn settings_block(&self, layers: &[Layer], requirements: &[Layer]) -> Option<String> {
        if let Some((_, layer)) = hooks_off(layers, requirements) {
            return Some(format!(
                "Hooks are turned off in Codex ([features] hooks = false in {}), so it does not run Argus's.",
                layer.source
            ));
        }
        let (_, layer) = last_set(layers, |says| says.asks_first.as_ref()).filter(|(asks, _)| **asks)?;
        Some(format!(
            "Codex asks you before commands (approval_policy in {}), and then Argus leaves them as they are.",
            layer.source
        ))
    }

    /// Why Argus leaves every command as it is, also when Codex runs its hook.
    fn hands_off(&self, managed: Vec<Required>) -> Option<String> {
        let places = self.hook_places();
        if let Some(file) = places.environments() {
            return Some(format!(
                "Codex may run commands on another computer ({}), where there is no Argus, so Argus leaves them as \
                 they are.",
                file.display()
            ));
        }
        let file = places.unread_rules(managed)?;
        Some(format!(
            "Argus cannot tell which commands the rules in {file} are for, so it leaves every command as it is."
        ))
    }

    /// `config` is the text of config.toml.
    pub(super) fn wrap_status(&self, config: &str, layers: &[Layer], requirements: &[Layer]) -> WrapStatus {
        let config = toml_edit::Document::parse(config).map(|doc| doc.as_table().clone());
        let config = config.unwrap_or_default();
        let text = self.hooks_text().unwrap_or_default();
        let file = hooks::parse(&text).unwrap_or_default();
        let entry = hooks::entry(&file).filter(|entry| entry.program.is_relative() || entry.program.is_file());
        let trust = entry.map(|entry| hooks::trust(&config, &self.paths.hooks, &entry));
        // Also of a hook that is trusted: the file may have changed since.
        let unread = || {
            let why = hooks::refused(&text)?;
            Some(format!(
                "Codex cannot read {}, so it runs no hook in it: {why}.",
                self.paths.hooks.display()
            ))
        };
        let managed = self.managed_requirements();
        let blocked = self
            .company_blocks(layers, requirements, &managed)
            .or_else(|| self.rtk_blocks(&config, &file))
            .or_else(|| self.settings_block(layers, requirements))
            .or_else(unread)
            .or_else(|| self.hands_off(managed));
        let others: Vec<Around> = hooks::others(&file).into_iter().chain(around_in(&config)).collect();
        WrapStatus {
            on: trust.is_some(),
            trusted: trust == Some(Trust::Given),
            todo: trust.filter(|_| blocked.is_none()).and_then(todo),
            beside: beside(&others).filter(|_| trust.is_some() && blocked.is_none()),
            blocked,
            file: self.paths.hooks.to_string_lossy().to_string(),
        }
    }

    /// Put the hook in; what to tell the person. Refused, with nothing written, when RTK's hook is
    /// there or the company lets Codex run no hook of a person's.
    pub(super) fn wrap_on(&self, config: &str) -> Outcome<Done> {
        if !cfg!(unix) {
            return Err(Failure::new("argus wrap runs on macOS and Linux only"));
        }
        let text = self.hooks_text()?;
        let file = hooks::parse(&text).map_err(|e| self.hooks_fail(e))?;
        let doc = toml_edit::Document::parse(config).map(|doc| doc.as_table().clone());
        let doc = doc.unwrap_or_default();
        let (layers, requirements) = self.layers(config);
        let refused = self.company_blocks(&layers, &requirements, &self.managed_requirements());
        if let Some(why) = refused.or_else(|| self.rtk_blocks(&doc, &file)) {
            let end = if why.ends_with('.') { "" } else { "." };
            return Err(Failure::new(format!("{why}{end} Nothing was written.")));
        }
        let new = hooks::with_entry(&text, &self.program).map_err(|e| self.hooks_fail(e))?;
        if let Some(new) = &new {
            if hooks::entry(&file).is_none() {
                self.back_up_hooks()?;
            }
            self.write_hooks(new)?;
        }
        let mut said = match new {
            Some(_) => {
                "Argus's hook is in Codex now: what the commands Codex runs print gets shorter before Codex reads it"
            }
            None => "Codex has Argus's hook already",
        }
        .to_string();
        let status = self.wrap_status(config, &layers, &requirements);
        match (&status.blocked, &status.todo) {
            (Some(why), _) => said.push_str(&format!(". But not yet: {why}")),
            (None, Some(todo)) => said.push_str(&format!(". {todo}")),
            (None, None) => {}
        }
        if new.is_some() && !groups_in(&doc).is_empty() && hooks::same(&text, "") {
            said.push_str(
                " Codex will say that it finds hooks in two files now, hooks.json and config.toml: that is harmless.",
            );
        }
        Ok(Done {
            said,
            warning: status.beside,
        })
    }

    /// Keep hooks.json as it is before Argus's hook goes in. A copy from an earlier time goes.
    fn back_up_hooks(&self) -> Outcome<()> {
        let kept = &self.paths.hooks_backup;
        let done = match self.paths.hooks.exists() {
            true => std::fs::copy(&self.paths.hooks, kept).map(|_| ()),
            false if kept.exists() => std::fs::remove_file(kept),
            false => Ok(()),
        };
        done.map_err(|e| self.hooks_fail(format!("cannot back it up to {}: {e}", kept.display())))
    }

    /// Take the hook out; what to tell the person, or `None` when it was not there.
    pub(super) fn wrap_off(&self) -> Outcome<Option<Done>> {
        let text = self.hooks_text()?;
        let Some((left, moved)) = hooks::without_entry(&text).map_err(|e| self.hooks_fail(e))? else {
            return Ok(None);
        };
        let before = std::fs::read_to_string(&self.paths.hooks_backup).ok();
        let before = before.filter(|before| hooks::same(before, &left));
        let is_link = std::fs::symlink_metadata(&self.paths.hooks).is_ok_and(|m| m.is_symlink());
        if before.is_none() && hooks::same(&left, "") && !is_link {
            std::fs::remove_file(&self.paths.hooks).map_err(|e| self.hooks_fail(format!("cannot remove it: {e}")))?;
        } else {
            self.write_hooks(before.as_deref().unwrap_or(&left))?;
        }
        let _ = std::fs::remove_file(&self.paths.hooks_backup);
        Ok(Some(Done {
            said: "Argus's hook is out of Codex: it reads what its commands print as they print it".to_string(),
            warning: moved.then(|| {
                "Hooks of yours stood behind it in the same group. They have another place now, and Codex does not \
                 run them until you trust them again: in the Codex app Settings > Hooks, in a terminal /hooks"
                    .to_string()
            }),
        }))
    }

    /// The hook goes with disconnecting; what to tell the person.
    pub(super) fn wrap_off_too(&self) -> Option<Done> {
        self.wrap_off().unwrap_or_else(|e| {
            let text = std::fs::read_to_string(&self.paths.hooks);
            let there = text.map_or(true, |text| text.contains(BIN) && text.contains("hook codex"));
            (self.paths.hooks.is_file() && there).then(|| Done {
                said: String::new(),
                warning: Some(format!("Argus's hook stays in Codex: {}", e.error)),
            })
        })
    }

    fn write_hooks(&self, text: &str) -> Outcome<()> {
        write_atomic(&self.paths.hooks, text, 0o600).map_err(|e| self.hooks_fail(format!("cannot write it: {e}")))
    }

    /// The requirements in the managed preferences, for the hook: all of them, and it says so when
    /// there are some that cannot be read.
    pub fn managed_requirements(&self) -> Vec<Required> {
        self.preferences("requirements_toml_base64")
            .into_iter()
            .map(|text| text.map_or(Required::Unreadable, Required::Toml))
            .collect()
    }
}

/// The `argus` that Codex starts: the installed one, else this one.
pub fn program(home: &Path, this: &Path) -> PathBuf {
    let installed = home.join(".local/bin").join(BIN);
    match installed.is_file() {
        true => installed,
        false => this.to_path_buf(),
    }
}

impl CodexPaths {
    /// hooks.json and its backup in Codex's folder.
    pub(super) fn hooks_in(codex_home: &Path) -> (PathBuf, PathBuf) {
        (
            codex_home.join("hooks.json"),
            codex_home.join("hooks.json.before-argus"),
        )
    }
}

/// For a person, one line of `argus codex status`.
pub fn render(wrap: &WrapStatus) -> String {
    let as_it_is = "Commands: Codex reads what they print as it is";
    match (wrap.on, &wrap.blocked, &wrap.todo) {
        (true, Some(why), _) => format!(
            "Commands: Argus's hook is in {}, but it has no effect. {why}",
            wrap.file
        ),
        (true, None, Some(todo)) => format!("Commands: Codex does not run Argus's hook yet. {todo}"),
        (true, None, None) => {
            let beside = wrap.beside.as_ref().map(|says| format!(". {says}")).unwrap_or_default();
            format!("Commands: Argus shortens what they print before Codex reads it (argus codex wrap off){beside}")
        }
        (false, Some(why), _) => format!("{as_it_is}. {why}"),
        (false, None, _) => format!("{as_it_is} (argus codex wrap on makes it shorter)"),
    }
}

#[cfg(test)]
mod tests {
    use super::super::codex::{self, CompanyPaths};
    use super::super::host::fake::FakeHost;
    use super::hooks::command_line;
    use super::*;
    use serde_json::json;

    /// Codex in a home of the test's own, on a made-up machine, with a program for the hook.
    fn codex<'a>(host: &'a FakeHost, home: &Path) -> Codex<'a> {
        let program = home.join("argus");
        std::fs::write(&program, "").unwrap();
        Codex {
            host,
            paths: CodexPaths::new(home),
            company: CompanyPaths::at(&home.join("machine"), Some("dev")),
            port: 8787,
            program,
            noted: home.join("argus/codex-sessions"),
        }
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap_or_default()
    }

    /// What Codex writes when the person trusts Argus's hook on its screen.
    fn trust_it(home: &Path, more: &str) {
        let path = home.join("hooks.json");
        let entry = hooks::entry(&hooks::parse(&read(&path)).unwrap()).unwrap();
        let (g, h) = entry.place;
        let config = format!(
            "[hooks.state.\"{}:pre_tool_use:{g}:{h}\"]\ntrusted_hash = \"{}\"\n{more}",
            path.display(),
            entry.hash
        );
        std::fs::write(home.join("config.toml"), config).unwrap();
    }

    fn guard() -> Value {
        json!({ "matcher": "Bash", "hooks": [{ "type": "command", "command": "guard.sh" }] })
    }

    #[test]
    fn on_waits_for_the_person_and_off_leaves_nothing() {
        let (host, home) = (FakeHost::new(), tempfile::tempdir().unwrap());
        let codex = codex(&host, home.path());
        let hooks = home.path().join("hooks.json");
        assert_eq!(
            codex.status().unwrap().wrap,
            WrapStatus {
                file: hooks.to_string_lossy().to_string(),
                ..WrapStatus::default()
            }
        );
        let status = codex.wrap(Switch::On).unwrap();
        assert!(status.wrap.on && !status.wrap.trusted && status.wrap.blocked.is_none());
        let said = status.message.unwrap();
        assert!(said.contains("Settings > Hooks") && said.contains("/hooks"), "{said}");
        assert!(said.ends_with(&status.wrap.todo.unwrap()));
        assert!(codex::render(&codex.status().unwrap()).contains("does not run Argus's hook yet"));

        trust_it(home.path(), "");
        let status = codex.status().unwrap();
        assert!(status.wrap.trusted && status.wrap.todo.is_none());
        assert!(codex::render(&status).contains("Argus shortens what they print"));
        let again = codex.wrap(Switch::On).unwrap();
        assert_eq!(again.message.as_deref(), Some("Codex has Argus's hook already"));

        let status = codex.wrap(Switch::Off).unwrap();
        assert!(!status.wrap.on && !status.wrap.trusted && status.warning.is_none());
        assert!(!hooks.exists());
        // Turned on once more, Codex still trusts it: nothing is left to do.
        let status = codex.wrap(Switch::On).unwrap();
        assert!(status.wrap.trusted);
        assert!(!status.message.unwrap().contains("One step is left"));
        let gone = codex.disconnect().unwrap();
        assert!(gone.message.unwrap().contains("hook is out of Codex"));
        assert!(!hooks.exists());
        let nothing = codex.wrap(Switch::Off).unwrap();
        assert_eq!(nothing.message.as_deref(), Some("Codex does not have Argus's hook"));
    }

    #[test]
    fn what_codex_does_with_the_hook_is_told() {
        let (host, home) = (FakeHost::new(), tempfile::tempdir().unwrap());
        let codex = codex(&host, home.path());
        let hooks = home.path().join("hooks.json");
        let wrap = || codex.status().unwrap().wrap;
        std::fs::write(&hooks, json!({"hooks": {"PreToolUse": [guard()]}}).to_string()).unwrap();
        codex.wrap(Switch::On).unwrap();
        trust_it(home.path(), "enabled = false\n");
        let off = wrap().todo.unwrap();
        assert!(
            off.contains("switched off in Codex") && off.contains("switch on the one"),
            "{off}"
        );
        trust_it(home.path(), "");
        assert!(wrap().trusted);
        let with = read(&hooks);

        // The hook in front of it went: another place, which nobody has trusted.
        let mut file = hooks::parse(&with).unwrap();
        file["hooks"]["PreToolUse"].as_array_mut().unwrap().remove(0);
        std::fs::write(&hooks, file.to_string()).unwrap();
        assert!(wrap().todo.unwrap().contains("only after you trust it"));

        // Its line changed since.
        std::fs::write(&hooks, with.replace("\"timeout\":10", "\"timeout\":30")).unwrap();
        assert!(wrap().todo.unwrap().contains("not the one you trusted"));

        // A hook of RTK's came later, and a key Codex does not take.
        std::fs::write(&hooks, with.replace("guard.sh", "rtk hook codex")).unwrap();
        assert!(wrap().blocked.unwrap().contains("RTK's hook is set up in Codex"));
        let mut file = hooks::parse(&with.replace("\"timeout\":10", "\"timeout\":20")).unwrap();
        file["version"] = json!(1);
        std::fs::write(&hooks, file.to_string()).unwrap();
        let why = wrap().blocked.unwrap();
        assert!(
            why.contains("cannot read") && why.contains("unknown field `version`"),
            "{why}"
        );

        // The program is not there: nothing is shortened, and `on` writes the right one.
        std::fs::write(&hooks, with.replace("/argus hook", "/gone/argus hook")).unwrap();
        assert!(!wrap().on);
        assert!(codex.wrap(Switch::On).unwrap().wrap.trusted);
        assert_eq!(read(&hooks), with);
    }

    #[test]
    fn a_file_with_other_hooks_comes_back_byte_for_byte() {
        let (host, home) = (FakeHost::new(), tempfile::tempdir().unwrap());
        let codex = codex(&host, home.path());
        let hooks = home.path().join("hooks.json");
        let backup = home.path().join("hooks.json.before-argus");
        let guard =
            "{ \"hooks\": {\"PreToolUse\": [\n {\"hooks\":[{\"type\":\"command\",\"command\":\"check.sh\"}]} ]}}";
        // A copy from another time is of no use.
        std::fs::write(&backup, "{\"description\": \"old\"}").unwrap();
        for before in [
            guard,
            "{}",
            "",
            "{\"description\": \"mine\", \"hooks\": {\"Stop\": []}}\n",
        ] {
            std::fs::write(&hooks, before).unwrap();
            codex.wrap(Switch::On).unwrap();
            assert!(read(&hooks).contains("argus"));
            assert_eq!(read(&backup), before);
            codex.wrap(Switch::Off).unwrap();
            assert!(hooks.exists() && !backup.exists());
            assert_eq!(read(&hooks), before);
        }

        // Changed while Argus's hook was in it: the change stays.
        std::fs::write(&hooks, guard).unwrap();
        codex.wrap(Switch::On).unwrap();
        std::fs::write(&hooks, read(&hooks).replace("check.sh", "other.sh")).unwrap();
        codex.wrap(Switch::Off).unwrap();
        assert_eq!(read(&hooks), guard.replace("check.sh", "other.sh"));
        assert!(!backup.exists());
    }

    #[test]
    fn a_hook_that_gets_another_place_is_said() {
        let (host, home) = (FakeHost::new(), tempfile::tempdir().unwrap());
        let codex = codex(&host, home.path());
        let hooks = home.path().join("hooks.json");
        codex.wrap(Switch::On).unwrap();
        let change = |by: &dyn Fn(&mut Value)| {
            let mut file = hooks::parse(&read(&hooks)).unwrap();
            by(&mut file["hooks"]["PreToolUse"]);
            std::fs::write(&hooks, file.to_string()).unwrap();
        };
        // One in a group of its own keeps its place.
        change(&|groups| groups.as_array_mut().unwrap().push(guard()));
        let status = codex.wrap(Switch::Off).unwrap();
        assert_eq!(status.warning, None);
        assert_eq!(
            hooks::parse(&read(&hooks)).unwrap(),
            json!({"hooks": {"PreToolUse": [{"hooks": []}, guard()]}})
        );
        // One behind Argus's in its own group cannot.
        codex.wrap(Switch::On).unwrap();
        let own = guard()["hooks"][0].clone();
        change(&|groups| groups[0]["hooks"].as_array_mut().unwrap().push(own.clone()));
        let status = codex.disconnect().unwrap();
        let warning = status.warning.unwrap();
        assert!(warning.contains("until you trust them again"), "{warning}");
        assert!(status.message.unwrap().ends_with(&warning));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_stays_a_link() {
        let (host, home) = (FakeHost::new(), tempfile::tempdir().unwrap());
        let codex = codex(&host, home.path());
        let hooks = home.path().join("hooks.json");
        let kept = home.path().join("dotfiles.json");
        let link = || {
            std::os::unix::fs::symlink(&kept, &hooks).unwrap();
        };
        std::fs::write(&kept, "{\"hooks\": {}}").unwrap();
        link();
        codex.wrap(Switch::On).unwrap();
        assert!(read(&kept).contains("argus"));
        codex.wrap(Switch::Off).unwrap();
        assert!(hooks.is_symlink());
        assert_eq!(read(&kept), "{\"hooks\": {}}");

        // Moved there, and linked, while Argus's hook was in.
        std::fs::remove_file(&hooks).unwrap();
        codex.wrap(Switch::On).unwrap();
        std::fs::rename(&hooks, &kept).unwrap();
        link();
        codex.wrap(Switch::Off).unwrap();
        assert!(hooks.is_symlink() && hooks::same(&read(&kept), ""));
    }

    #[test]
    fn a_config_that_cannot_be_read_does_not_keep_the_hook_in() {
        let (host, home) = (FakeHost::new(), tempfile::tempdir().unwrap());
        let codex = codex(&host, home.path());
        let (hooks, config) = (home.path().join("hooks.json"), home.path().join("config.toml"));
        std::fs::write(&config, "model = \n").unwrap();
        let failure = codex.wrap(Switch::On).unwrap_err();
        assert!(failure.error.contains("not valid TOML") && !hooks.exists());
        for off in [
            |codex: &Codex| codex.wrap(Switch::Off),
            |codex: &Codex| codex.disconnect(),
        ] {
            std::fs::write(&config, "").unwrap();
            codex.wrap(Switch::On).unwrap();
            std::fs::write(&config, "model = \n").unwrap();
            let why = off(&codex).unwrap_err().error;
            assert!(
                why.contains("hook is out of Codex") && why.contains("not valid TOML"),
                "{why}"
            );
            assert!(!hooks.exists());
        }

        // A hooks.json that cannot be read: whether Argus's hook is in it can still be seen.
        std::fs::write(&config, "").unwrap();
        for (text, stays) in [("{ // mine\n}", false), ("{\"a\": \"/x/argus hook codex\",", true)] {
            std::fs::write(&hooks, text).unwrap();
            let status = codex.disconnect().unwrap();
            let warned = status.warning.is_some_and(|w| w.contains("hook stays in Codex"));
            assert_eq!(warned, stays, "{text}");
            assert_eq!(read(&hooks), text);
        }
        std::fs::remove_file(&hooks).unwrap();
        std::fs::create_dir(&hooks).unwrap();
        assert_eq!(codex.disconnect().unwrap().warning, None);
    }

    #[test]
    fn hooks_that_see_commands_too_are_named() {
        let on = |config: &str, file: &str| {
            let (host, home) = (FakeHost::new(), tempfile::tempdir().unwrap());
            std::fs::write(home.path().join("config.toml"), config).unwrap();
            std::fs::write(home.path().join("hooks.json"), file).unwrap();
            codex(&host, home.path()).wrap(Switch::On).unwrap()
        };
        let status = on("", &json!({"hooks": {"PreToolUse": [guard()]}}).to_string());
        let warning = status.warning.unwrap();
        assert!(warning.contains("another hook before commands (guard.sh)"), "{warning}");
        assert!(!warning.contains("later") && status.message.unwrap().ends_with(&warning));
        assert_eq!(status.wrap.beside, Some(warning));

        let config =
            "[[hooks.PostToolUse]]\nmatcher = \"Bash|Edit\"\nhooks = [{ type = \"command\", command = \"log.sh\" }]\n";
        let warning = on(config, "").warning.unwrap();
        assert!(
            warning.starts_with("Hooks that look at commands later (log.sh)"),
            "{warning}"
        );
        let many = json!({"hooks": {"PreToolUse": [
            {"matcher": "^(Bash|Edit)$", "hooks": [{"type": "command", "command": "a.sh"}, {"type": "prompt"}]},
            {"hooks": [{"type": "command", "command": "c.sh"}]},
        ]}});
        let warning = on("", &many.to_string()).warning.unwrap();
        assert!(warning.contains("(a.sh, prompt and 1 more)"), "{warning}");

        // For another tool, at another time, or Argus's own.
        for (config, file) in [
            (
                "",
                r#"{"hooks":{"PreToolUse":[{"matcher":"Edit|Write","hooks":[{"type":"command","command":"a"}]}]}}"#,
            ),
            (
                "",
                r#"{"hooks":{"PreToolUse":[{"matcher":"^BashX$","hooks":[{"type":"command","command":"a"}]}]}}"#,
            ),
            (
                "",
                r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"a"}]}]}}"#,
            ),
            (
                "[[hooks.Stop]]\nhooks = [{ type = \"command\", command = \"a\" }]\n",
                "",
            ),
            ("", ""),
        ] {
            let status = on(config, file);
            assert_eq!((status.warning, status.wrap.beside), (None, None), "{config}{file}");
        }
    }

    #[test]
    fn what_makes_argus_leave_every_command_alone_is_told() {
        let (host, home) = (FakeHost::new(), tempfile::tempdir().unwrap());
        let codex = codex(&host, home.path());
        codex.wrap(Switch::On).unwrap();
        trust_it(home.path(), "");
        let wrap = || codex.status().unwrap().wrap;
        assert!(wrap().trusted && wrap().blocked.is_none());
        let rules = home.path().join("rules/mine.rules");
        std::fs::create_dir_all(rules.parent().unwrap()).unwrap();
        std::fs::write(
            &rules,
            "prefix_rule(pattern=[\"git\", \"push\"], decision=\"prompt\")\n",
        )
        .unwrap();
        assert_eq!(wrap().blocked, None);
        std::fs::write(&rules, "for tool in [\"git\"]:\n    prefix_rule(pattern=[tool])\n").unwrap();
        let why = wrap().blocked.unwrap();
        assert!(
            why.contains("rules/mine.rules are for, so it leaves every command"),
            "{why}"
        );
        std::fs::remove_file(&rules).unwrap();
        std::fs::write(home.path().join("environments.toml"), "").unwrap();
        let why = wrap().blocked.unwrap();
        assert!(
            why.contains("on another computer") && why.contains("environments.toml"),
            "{why}"
        );
    }

    #[test]
    fn the_hook_does_nothing_once_it_is_turned_off() {
        let (host, home) = (FakeHost::new(), tempfile::tempdir().unwrap());
        let codex = codex(&host, home.path());
        assert!(!codex.has_hook());
        codex.wrap(Switch::On).unwrap();
        assert!(codex.has_hook());
        codex.wrap(Switch::Off).unwrap();
        assert!(!codex.has_hook());
        std::fs::write(home.path().join("hooks.json"), "{ not JSON").unwrap();
        assert!(!codex.has_hook());
    }

    #[test]
    fn hooks_in_two_files_are_said_to_be_harmless() {
        let says = |config: &str, file: &str| {
            let (host, home) = (FakeHost::new(), tempfile::tempdir().unwrap());
            std::fs::write(home.path().join("config.toml"), config).unwrap();
            std::fs::write(home.path().join("hooks.json"), file).unwrap();
            let status = codex(&host, home.path()).wrap(Switch::On).unwrap();
            status.message.unwrap().contains("in two files now")
        };
        let own = "[[hooks.Stop]]\n[[hooks.Stop.hooks]]\ntype = \"command\"\ncommand = \"say done\"\n";
        assert!(says(own, "{}"));
        // It says so already, or has no reason to.
        assert!(!says(own, &json!({"hooks": {"PreToolUse": [guard()]}}).to_string()));
        assert!(!says("[hooks.state.\"x:stop:0:0\"]\nenabled = false\n", ""));
    }

    #[test]
    fn it_does_not_go_beside_rtk_or_against_a_company() {
        let rtk =
            r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"rtk hook codex"}]}]}}"#;
        let in_config = "[[hooks.PreToolUse]]\nmatcher = \"Bash\"\n[[hooks.PreToolUse.hooks]]\ntype = \"command\"\n\
                         command = \"/opt/homebrew/bin/rtk hook codex\"\n";
        for (file, text, why) in [
            ("hooks.json", rtk, "RTK's hook"),
            ("config.toml", in_config, "RTK's hook"),
            (
                "config.toml",
                "hooks.PreToolUse = [{ hooks = [{ type = \"command\", command = \"rtk hook codex\" }] }]\n",
                "RTK's hook",
            ),
            (
                "machine/etc/codex/requirements.toml",
                "allow_managed_hooks_only = true\n",
                "only its own hooks",
            ),
            (
                "machine/etc/codex/requirements.toml",
                "[features]\nhooks = false\n",
                "Your company turns hooks off",
            ),
            (
                "machine/etc/codex/requirements.toml",
                "feature_requirements = { codex_hooks = false }\n",
                "Your company turns hooks off",
            ),
            (
                "machine/etc/codex/managed_config.toml",
                "[features]\nhooks = false\n",
                "Your company turns hooks off",
            ),
            ("hooks.json", "{", "not valid JSON"),
        ] {
            let (host, home) = (FakeHost::new(), tempfile::tempdir().unwrap());
            let path = home.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
            let failure = codex(&host, home.path()).wrap(Switch::On).unwrap_err();
            assert!(failure.error.contains(why), "{file}: {}", failure.error);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
            assert!(!read(&home.path().join("hooks.json")).contains("argus"), "{file}");
        }
    }

    #[test]
    fn a_setting_of_codex_that_stops_the_hook_is_named() {
        for (config, why) in [
            ("approval_policy = \"untrusted\"\n", "asks you before commands"),
            ("[approval_policy.granular]\nrules = true\n", "asks you before commands"),
            ("[features]\nhooks = false\n", "Hooks are turned off"),
            ("[features]\ncodex_hooks = false\n", "Hooks are turned off"),
        ] {
            let (host, home) = (FakeHost::new(), tempfile::tempdir().unwrap());
            std::fs::write(home.path().join("config.toml"), config).unwrap();
            let status = codex(&host, home.path()).wrap(Switch::On).unwrap();
            assert!(status.wrap.on, "{config}");
            assert!(status.wrap.blocked.as_deref().unwrap().contains(why), "{config}");
            assert!(status.message.unwrap().contains("But not yet"), "{config}");
        }
        for config in [
            "",
            "approval_policy = \"on-request\"\n",
            // An older name of the same to Codex.
            "approval_policy = \"on-failure\"\n",
            "approval_policy = \"never\"\n[features]\nhooks = true\ncodex_hooks = false\n",
            "model = \"gpt-5.5\" # was: rtk hook codex\n",
        ] {
            let (host, home) = (FakeHost::new(), tempfile::tempdir().unwrap());
            std::fs::write(home.path().join("config.toml"), config).unwrap();
            assert_eq!(
                codex(&host, home.path()).status().unwrap().wrap.blocked,
                None,
                "{config}"
            );
        }
    }

    #[test]
    fn a_file_codex_cannot_read_is_said_also_when_the_hook_was_trusted() {
        let (host, home) = (FakeHost::new(), tempfile::tempdir().unwrap());
        let codex = codex(&host, home.path());
        let path = home.path().join("hooks.json");
        codex.wrap(Switch::On).unwrap();
        trust_it(home.path(), "");
        let good = read(&path);
        assert_eq!(codex.status().unwrap().wrap.blocked, None);
        // The place of the hook, and with it the trust, stays in each of these.
        for (bad, why) in [
            (
                good.replacen('{', "{\"$schema\": \"x\", ", 1),
                "unknown field `$schema`",
            ),
            (
                good.replacen(
                    "\"PreToolUse\"",
                    "\"Stop\": [{\"hooks\": [{\"type\": \"http\"}]}], \"PreToolUse\"",
                    1,
                ),
                "unknown variant `http`",
            ),
        ] {
            std::fs::write(&path, bad).unwrap();
            let status = codex.status().unwrap();
            let said = status.wrap.blocked.clone().unwrap_or_default();
            assert!(status.wrap.on && status.wrap.trusted, "{said}");
            assert!(said.contains(why) && said.contains("hooks.json"), "{said}");
            assert!(codex::render(&status).contains("it has no effect"), "{said}");
        }
        std::fs::write(&path, &good).unwrap();
        assert_eq!(codex.status().unwrap().wrap.blocked, None);
    }

    #[test]
    fn the_setting_that_wins_decides() {
        let status = |files: &[(&str, &str)]| {
            let (host, home) = (FakeHost::new(), tempfile::tempdir().unwrap());
            for (file, text) in files {
                let path = home.path().join(file);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            let status = codex(&host, home.path()).status().unwrap();
            status.wrap.blocked
        };
        let (off, on) = ("[features]\nhooks = false\n", "[features]\nhooks = true\n");
        let required = "machine/etc/codex/requirements.toml";
        // The company requires them: the person's own switch does nothing.
        assert_eq!(status(&[("config.toml", off), (required, on)]), None);
        // The person's file wins over the one for the whole machine.
        let machine = "machine/etc/codex/config.toml";
        assert_eq!(status(&[(machine, off), ("config.toml", on)]), None);
        let why = status(&[(machine, off)]).unwrap();
        assert!(
            why.starts_with("Hooks are turned off in Codex") && why.contains("etc/codex/config.toml"),
            "{why}"
        );
        let asks = "approval_policy = \"untrusted\"\n";
        let why = status(&[("machine/etc/codex/managed_config.toml", asks)]).unwrap();
        assert!(why.contains("managed_config.toml"), "{why}");
        assert_eq!(
            status(&[(machine, asks), ("config.toml", "approval_policy = \"never\"\n")]),
            None
        );
    }

    #[test]
    fn the_status_says_why_it_cannot_be_turned_on() {
        let (host, home) = (FakeHost::new(), tempfile::tempdir().unwrap());
        let required = home.path().join("machine/etc/codex/requirements.toml");
        std::fs::create_dir_all(required.parent().unwrap()).unwrap();
        let says = |text: &str| {
            std::fs::write(&required, text).unwrap();
            codex::render(&codex(&host, home.path()).status().unwrap())
        };
        assert!(says("# allow_managed_hooks_only = true\n").contains("argus codex wrap on makes it shorter"));
        let locked = says("allow_managed_hooks_only = true # ours\n");
        assert!(
            locked.contains("Codex reads what they print as it is. Your company"),
            "{locked}"
        );
        assert!(!locked.contains("wrap on"));
    }

    #[cfg(unix)]
    #[test]
    fn a_hook_that_fails_says_nothing_to_codex() {
        let tmp = tempfile::tempdir().unwrap();
        let run = |program: &Path| {
            let out = std::process::Command::new("/bin/sh")
                .args(["-c", &command_line(program)])
                .output()
                .unwrap();
            (out.status.code(), out.stdout, out.stderr)
        };
        let nothing = (Some(0), Vec::new(), Vec::new());
        // Argus was removed, or is one that does not know the hook.
        assert_eq!(run(&tmp.path().join("missing/argus")), nothing);
        let old = tmp.path().join("argus");
        std::fs::write(&old, "#!/bin/sh\necho 'error: unrecognized subcommand' >&2\nexit 2\n").unwrap();
        std::process::Command::new("/bin/chmod")
            .arg("755")
            .arg(&old)
            .status()
            .unwrap();
        assert_eq!(run(&old), nothing);
    }
}
