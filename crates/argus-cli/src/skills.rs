//! `argus skills`: the skills on this computer, which of them fit a message, and what is done
//! with each.

use crate::control::codex_wrap::Switch;
use crate::control::daemon::Places;
use anyhow::{anyhow, Context, Result};
use argus_skills::{fitting, Patch, Registry, Skill, State};
use clap::{Args, Subcommand, ValueEnum};
use serde_json::json;
use std::collections::BTreeMap;

#[derive(Args)]
pub struct SkillsArgs {
    #[command(subcommand)]
    cmd: Option<SkillsCmd>,
    /// Print one JSON object.
    #[arg(long, global = true)]
    json: bool,
}

#[derive(Subcommand)]
enum SkillsCmd {
    /// Every skill that is found, with its source (the default).
    List,
    /// The skills Argus would name behind this message here.
    Find { message: Vec<String> },
    /// What is done with one skill: named when it fits, with every conversation, or never.
    Set { name: String, state: Given },
    /// Let Argus name the skills that fit a message, or not.
    Name { switch: Switch },
    /// Let the skills of Claude Code (~/.claude/skills) count too, or not.
    Claude { switch: Switch },
}

#[derive(Clone, Copy, ValueEnum)]
enum Given {
    Auto,
    Always,
    Off,
}

pub fn run(args: &SkillsArgs) -> Result<()> {
    let places = Places::detect().map_err(|e| anyhow!(e.error))?;
    let codex = argus_usage::codex_home();
    let home = places.home.clone();
    let registry = Registry::open(argus_skills::Places { home, codex }, &places.data);
    let here = std::env::current_dir().context("cannot read the current folder")?;
    let index = registry.index(Some(&here));
    let change = |patch: Patch| registry.change(&patch).map_err(|e| anyhow!(e));
    let said = match args.cmd.as_ref().unwrap_or(&SkillsCmd::List) {
        SkillsCmd::List => {
            let choices = registry.choices();
            if args.json {
                let all = registry.handle(None).map_err(|e| anyhow!(e))?;
                return print(&all.to_string());
            }
            let mut lines: Vec<String> = index
                .skills
                .iter()
                .map(|skill| line(skill, choices.of(&skill.name)))
                .collect();
            let on = if choices.on {
                "names those that fit a message"
            } else {
                "names none"
            };
            lines.push(format!("{} skills. Argus {on}.", index.skills.len()));
            return print(&lines.join("\n"));
        }
        SkillsCmd::Find { message } => {
            let found = fitting(&index, &registry.choices(), &message.join(" "), true);
            if args.json {
                return print(&json!({ "skills": found }).to_string());
            }
            match found.is_empty() {
                true => "No skill fits this message.".to_string(),
                false => found
                    .iter()
                    .map(|skill| line(skill, State::Auto))
                    .collect::<Vec<_>>()
                    .join("\n"),
            }
        }
        SkillsCmd::Set { name, state } => {
            if !index.skills.iter().any(|skill| skill.name == *name) {
                return Err(anyhow!("there is no skill {name} here; see  argus skills list"));
            }
            let (state, said) = match state {
                Given::Auto => (State::Auto, "is named when it fits a message"),
                Given::Always => (State::Always, "is named with every conversation"),
                Given::Off => (State::Off, "is never named"),
            };
            change(Patch {
                skills: BTreeMap::from([(name.clone(), state)]),
                ..Patch::default()
            })?;
            format!("{name} {said}.")
        }
        SkillsCmd::Name { switch } => {
            let on = matches!(switch, Switch::On);
            change(Patch {
                on: Some(on),
                ..Patch::default()
            })?;
            format!(
                "Argus names {}.",
                if on {
                    "the skills that fit a message"
                } else {
                    "no skills"
                }
            )
        }
        SkillsCmd::Claude { switch } => {
            let on = matches!(switch, Switch::On);
            change(Patch {
                claude: Some(on),
                ..Patch::default()
            })?;
            format!(
                "The skills of Claude Code {}.",
                if on { "count too" } else { "do not count" }
            )
        }
    };
    print(&if args.json {
        json!({ "message": said }).to_string()
    } else {
        said
    })
}

fn line(skill: &Skill, state: State) -> String {
    let source = json!(skill.source);
    let about: String = skill.about.chars().take(90).collect();
    let note = match state {
        State::Auto => "",
        State::Always => " [always]",
        State::Off => " [off]",
    };
    format!(
        "{}{note} ({}): {about}",
        skill.name,
        source.as_str().unwrap_or_default()
    )
}

/// A reader that stops early (`| head`) is no error.
fn print(text: &str) -> Result<()> {
    use std::io::Write;
    match writeln!(std::io::stdout(), "{text}") {
        Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => Err(e.into()),
        _ => Ok(()),
    }
}
