//! What several of these tests need.

use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

/// What `command` says as a program of the user. The daemon runs in the process of the test, and
/// what the daemon started may not ask for everything: so a shell starts it, and ends before.
pub fn by_the_user(command: &[&str]) -> String {
    const LATER: &str = "(while kill -0 $$ 2>/dev/null; do sleep 0.05; done; exec \"$@\") &";
    let mut shell = Command::new("/bin/sh");
    shell.args(["-c", LATER, "sh"]).args(command);
    let mut shell = shell.process_group(0).stdout(Stdio::piped()).spawn().unwrap();
    shell.wait().unwrap();
    let mut said = String::new();
    shell.stdout.take().unwrap().read_to_string(&mut said).unwrap();
    said
}
