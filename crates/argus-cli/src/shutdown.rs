//! `argus serve` when it is asked to end (SIGTERM from launchd or `argus daemon stop`,
//! SIGINT from Ctrl-C): the Codex runs of the issue board end with it. They are in process
//! groups of their own, so nothing else would stop them, and a run nobody follows could go on
//! changing files.
//!
//! Everything else stays as it was without a handler. The daemon goes on serving while the runs
//! end, which Codex needs as its own requests pass through it, and then dies of the same signal:
//! no destructor runs and the databases are left to their log, as before.

use anyhow::Result;
use argus_proxy::server::Daemon;
use std::sync::Arc;

/// Wait for SIGTERM and SIGINT in a thread of its own.
#[cfg(unix)]
pub fn end_runs_on_signal(daemon: &Arc<Daemon>) -> Result<()> {
    use anyhow::Context;
    use signal_hook::consts::{SIGINT, SIGTERM};

    // A script that starts `argus serve &` has the shell ignore SIGINT for it, so that Ctrl-C
    // ends the script's other commands only. A handler would undo that.
    let asked: Vec<i32> = [SIGTERM, SIGINT].into_iter().filter(|s| !is_ignored(*s)).collect();
    let mut signals = signal_hook::iterator::Signals::new(asked).context("cannot listen for signals")?;
    let daemon = daemon.clone();
    std::thread::Builder::new()
        .name("argus-shutdown".into())
        .spawn(move || {
            if let Some(signal) = signals.forever().next() {
                daemon.end_runs();
                die_of(signal);
            }
        })
        .context("cannot listen for signals")?;
    Ok(())
}

#[cfg(not(unix))]
pub fn end_runs_on_signal(_daemon: &Arc<Daemon>) -> Result<()> {
    Ok(())
}

#[cfg(unix)]
fn is_ignored(signal: i32) -> bool {
    // SAFETY: an all-zero sigaction is a valid value of that plain C struct.
    let mut now: libc::sigaction = unsafe { std::mem::zeroed() };
    // SAFETY: with no new action given this only writes the current one to `now`.
    let read = unsafe { libc::sigaction(signal, std::ptr::null(), &mut now) } == 0;
    read && now.sa_sigaction == libc::SIG_IGN
}

/// End this process by `signal`, as if it had no handler, so that launchd and a shell see why.
#[cfg(unix)]
pub fn die_of(signal: i32) -> ! {
    // SAFETY: the default action is no code of this process, and neither call touches its
    // memory. `_exit` is reached where the signal does not end it: as process 1 of a container.
    unsafe {
        libc::signal(signal, libc::SIG_DFL);
        libc::raise(signal);
        libc::_exit(128 + signal)
    }
}
