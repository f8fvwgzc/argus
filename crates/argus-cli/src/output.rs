//! The output of a command, read by a program that stops early (`argus ask ... | head -1`).
//! A command ends there without a word, as others do: a shell sees that it died of SIGPIPE.
//!
//! The signal itself stays ignored, as Rust starts a program. Argus also writes to the Codex
//! it starts and to the provider, and one of those that is gone is a failure to be told of.

use anyhow::Result;
use std::io::{Error, ErrorKind};
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe, PanicHookInfo};

/// Run a command. When nobody reads its output any more it is ended, with everything it holds
/// given back first: a database that is not closed has its log to read on the next open.
pub fn until_nobody_reads(command: impl FnOnce() -> Result<()>) -> Result<()> {
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic: &PanicHookInfo| {
        if !panic.payload_as_str().is_some_and(is_print_to_nobody) {
            usual(panic);
        }
    }));
    match catch_unwind(AssertUnwindSafe(command)) {
        Ok(Err(error)) if is_broken_pipe(&error) && nobody_reads() => end(),
        Ok(result) => result,
        Err(panic)
            if panic
                .downcast_ref::<String>()
                .is_some_and(|text| is_print_to_nobody(text)) =>
        {
            end()
        }
        Err(panic) => resume_unwind(panic),
    }
}

/// What `println!` panics with.
fn is_print_to_nobody(panic: &str) -> bool {
    let why = panic.strip_prefix("failed printing to stdout: ");
    why.is_some_and(|why| why == closed().to_string())
}

fn is_broken_pipe(error: &anyhow::Error) -> bool {
    let mut causes = error.chain().filter_map(|cause| cause.downcast_ref::<Error>());
    causes.any(|cause| cause.kind() == ErrorKind::BrokenPipe)
}

#[cfg(unix)]
fn closed() -> Error {
    Error::from_raw_os_error(libc::EPIPE)
}

/// A pipe that broke can be one to a program Argus started as well.
#[cfg(unix)]
fn nobody_reads() -> bool {
    let mut stdout = libc::pollfd {
        fd: libc::STDOUT_FILENO,
        events: libc::POLLOUT,
        revents: 0,
    };
    // SAFETY: one valid entry, and poll writes to its `revents` only.
    let asked = unsafe { libc::poll(&mut stdout, 1, 0) };
    asked == 1 && stdout.revents & (libc::POLLERR | libc::POLLHUP) != 0
}

#[cfg(unix)]
fn end() -> ! {
    crate::shutdown::die_of(libc::SIGPIPE)
}

#[cfg(not(unix))]
fn closed() -> Error {
    const ERROR_NO_DATA: i32 = 232;
    Error::from_raw_os_error(ERROR_NO_DATA)
}

#[cfg(not(unix))]
fn nobody_reads() -> bool {
    true
}

#[cfg(not(unix))]
fn end() -> ! {
    std::process::exit(1)
}
