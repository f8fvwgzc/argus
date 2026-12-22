//! `argus wrap` and `argus hook`: what Codex starts in front of the commands it runs
//! (crates/argus-wrap).

use crate::control::{codex::Codex, daemon};
use clap::{Args, Subcommand};
use std::ffi::OsString;
use std::io::Read;

#[derive(Args)]
pub struct WrapArgs {
    /// The command and its arguments. ARGUS_RAW=1 in its environment prints its output whole.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true, required = true)]
    command: Vec<OsString>,
}

#[derive(Args)]
pub struct HookArgs {
    #[command(subcommand)]
    cmd: HookCmd,
}

#[derive(Subcommand)]
enum HookCmd {
    /// Codex's PreToolUse hook: reads the call on standard input and answers with the command
    /// to run. Codex starts it; `argus codex wrap on` sets it up.
    Codex,
}

/// `argus wrap COMMAND` and `argus hook codex`, before anything else is done: they run in front of
/// every command of Codex's, and what a command prints must not get a line of Argus's own start.
/// Returns the exit code, or `None` for any other command line.
pub fn before_anything(args: impl Iterator<Item = OsString>) -> Option<i32> {
    let args: Vec<OsString> = args.skip(1).collect();
    let (first, rest) = args.split_first()?;
    let next = rest.first()?.to_string_lossy();
    match first.to_str()? {
        "wrap" if !next.starts_with('-') || next == "--nested" || next == "--look" => Some(wrap(rest)),
        "hook" if next == "codex" && rest.len() == 1 => Some(hook()),
        _ => None,
    }
}

/// The same after clap has read the line (`argus --repo DIR wrap COMMAND`).
pub fn run(args: &WrapArgs) -> ! {
    std::process::exit(wrap(&args.command))
}

pub fn run_hook(args: &HookArgs) -> ! {
    match args.cmd {
        HookCmd::Codex => std::process::exit(hook()),
    }
}

#[cfg(unix)]
fn wrap(command: &[OsString]) -> i32 {
    argus_wrap::run::main(command)
}

#[cfg(not(unix))]
fn wrap(_: &[OsString]) -> i32 {
    eprintln!("argus wrap runs on macOS and Linux only");
    2
}

/// Whatever goes wrong here leaves Codex's command as it is: nothing is printed.
fn hook() -> i32 {
    let mut input = String::new();
    let read = std::io::stdin().take(64 << 20).read_to_string(&mut input);
    let (Ok(_), Ok(here)) = (read, daemon::Places::detect()) else {
        return 0;
    };
    // `ARGUS_RAW=1 codex --no-daemon` is a session without it.
    if argus_wrap::asked_raw() {
        return 0;
    }
    let codex = Codex::here(&here, daemon::DEFAULT_PORT);
    // A session that was open at `argus codex wrap off` goes on to start the hook.
    if !codex.has_hook() {
        return 0;
    }
    let program = here.binary.to_string_lossy();
    let managed = || codex.managed_requirements();
    if let Some(answer) = argus_wrap::hook::answer(&input, &program, &codex.hook_places(), &managed) {
        println!("{answer}");
    }
    0
}
