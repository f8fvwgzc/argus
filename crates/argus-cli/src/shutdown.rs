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
    let daemon = daemon.clone();
    on_signal(asked, move |signal| {
        // Whatever goes wrong there, this process was asked to end.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| daemon.end_runs()));
        die_of(signal)
    })
    .context("cannot listen for signals")
}

/// Call `then` with the first of the signals `asked` that comes, in a thread of its own.
#[cfg(unix)]
fn on_signal(asked: Vec<i32>, then: impl FnOnce(i32) + Send + 'static) -> std::io::Result<()> {
    let mut heard = listen(&asked)?;
    let thread = std::thread::Builder::new().name("argus-shutdown".into());
    thread.spawn(move || {
        let by_default = ByDefault(asked);
        then(next(&by_default.0, &mut heard));
    })?;
    Ok(())
}

/// The signals that came, and a socket that says when one did.
#[cfg(unix)]
type Heard = signal_hook::iterator::backend::SignalDelivery<
    std::os::unix::net::UnixStream,
    signal_hook::iterator::exfiltrator::SignalOnly,
>;

#[cfg(unix)]
fn listen(asked: &[i32]) -> std::io::Result<Heard> {
    let (read, write) = std::os::unix::net::UnixStream::pair()?;
    Heard::with_pipe(read, write, Default::default(), asked)
}

/// The next signal. `signal_hook`'s own way to wait panics when the socket gives an error, and
/// macOS can take a socket at any time (see `argus_core::process::spawn`). So it is renewed
/// then. What came is not kept in the socket: no signal is lost.
#[cfg(unix)]
fn next(asked: &[i32], heard: &mut Heard) -> i32 {
    use std::io::{ErrorKind, Read};
    loop {
        let told = heard.get_read_mut().read(&mut [0]);
        if let Some(signal) = heard.pending().next() {
            return signal;
        }
        match told {
            Ok(1..) => continue,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            _ => {}
        }
        match listen(asked) {
            // Both hear for a moment. What came before the new one did is in the old one.
            Ok(new) => {
                if let Some(signal) = std::mem::replace(heard, new).pending().next() {
                    return signal;
                }
            }
            // Too many files are open, for example.
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(100)),
        }
    }
}

/// When the thread that waits ends for any other reason, these signals end the process again
/// as if there was no handler.
#[cfg(unix)]
struct ByDefault(Vec<i32>);

#[cfg(unix)]
impl Drop for ByDefault {
    fn drop(&mut self) {
        for signal in &self.0 {
            // SAFETY: the default action is no code of this process.
            unsafe { libc::signal(*signal, libc::SIG_DFL) };
        }
    }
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    const SOON: Duration = Duration::from_secs(20);

    /// Send `signal` to this process.
    fn send(signal: i32) {
        // SAFETY: kill only sends a signal, for which the test has a handler.
        assert_eq!(unsafe { libc::kill(libc::getpid(), signal) }, 0);
    }

    fn has_handler(signal: i32) -> bool {
        // SAFETY: as in `is_ignored`.
        let mut now: libc::sigaction = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { libc::sigaction(signal, std::ptr::null(), &mut now) }, 0);
        now.sa_sigaction != libc::SIG_DFL
    }

    #[test]
    fn a_socket_that_fails_does_not_end_the_wait_and_loses_no_signal() {
        let asked = [libc::SIGUSR1];
        // One that is at its end, as macOS leaves it: every wait at it returns at once.
        let broken = || {
            let heard = listen(&asked).unwrap();
            heard.get_read().shutdown(std::net::Shutdown::Both).unwrap();
            heard
        };
        // The signal came before it failed.
        let mut heard = broken();
        send(libc::SIGUSR1);
        assert_eq!(next(&asked, &mut heard), libc::SIGUSR1);
        // It comes after.
        let (told, came) = channel();
        let mut heard = broken();
        std::thread::spawn(move || told.send(next(&asked, &mut heard)));
        std::thread::sleep(Duration::from_millis(100));
        assert!(came.try_recv().is_err(), "no signal came yet");
        send(libc::SIGUSR1);
        assert_eq!(came.recv_timeout(SOON).unwrap(), libc::SIGUSR1);
    }

    #[test]
    fn a_panic_of_the_thread_gives_the_signal_its_own_action_back() {
        let (told, came) = channel::<()>();
        on_signal(vec![libc::SIGUSR2], move |_| {
            // Sent when everything else of the thread has ended.
            let _told = told;
            panic!("what is done on a signal can go wrong");
        })
        .unwrap();
        assert!(has_handler(libc::SIGUSR2));
        send(libc::SIGUSR2);
        assert!(came.recv_timeout(SOON).is_err());
        let began = std::time::Instant::now();
        while has_handler(libc::SIGUSR2) {
            assert!(began.elapsed() < SOON, "the process could not be ended by it");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
