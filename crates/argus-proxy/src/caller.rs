//! Which program sent a request.
//!
//! Codex asks the user before a command may leave its sandbox, and Argus hands on the
//! answer. A command inside the sandbox reaches the addresses of this computer as
//! soon as the user gave it the network (`network_access` in Codex's settings). It
//! could answer the question about itself, start a chat that may do more, or have a
//! branch pushed. So a program that runs in a sandbox is refused what only the user
//! may ask for. Argus.app and a terminal do not run in one; the parts of a browser
//! that talk to the network do, which is why the page's own requests do not come here.
//!
//! Codex can have a proxy of its own for the network of its commands. What a command asks
//! for through it comes from Codex itself, which runs in no sandbox, so Codex is refused too.
//! For its own work it needs nothing of this.

use argus_core::process::output;
use std::net::SocketAddr;
use std::process::Command;
use std::time::Duration;

/// How long looking for the program may take; it is about 50 ms.
const LIMIT: Duration = Duration::from_secs(5);
/// How often to look. A child that a program is starting has its connections for a moment
/// too, and is gone when macOS is asked about it.
const LOOKS: usize = 5;

const UNKNOWN: &str = "Argus could not tell which program asks for this, so nothing was done. Try again.";
const CODEX: &str = "Codex may not ask for this, nor a command through its network proxy: only you may";
const SANDBOXED: &str =
    "a program that runs in a sandbox, such as a command of Codex, may not ask for this: only you may";

/// Why the program at the other end of a connection may not ask for what only the
/// user may ask for. `None` when it may, and where nobody can tell: Codex runs its
/// commands in macOS's sandbox only there.
pub fn refused(peer: Option<&SocketAddr>) -> Option<&'static str> {
    if !cfg!(target_os = "macos") || in_sandbox(std::process::id()) {
        return None;
    }
    judged(|| peer.map(programs).unwrap_or_default(), in_sandbox)
}

/// The same from the programs that `look` finds each time. `in_sandbox` says yes for one
/// that is gone as well.
fn judged(mut look: impl FnMut() -> Vec<(u32, String)>, in_sandbox: impl Fn(u32) -> bool) -> Option<&'static str> {
    let mut before = Vec::new();
    for _ in 0..LOOKS {
        let programs = look();
        if programs.iter().any(|(_, name)| is_codex(name)) {
            return Some(CODEX);
        }
        // It still has the connection, so it was not gone.
        if programs.iter().any(|(program, _)| before.contains(program)) {
            return Some(SANDBOXED);
        }
        // It waits for the answer: a connection that nobody has is one whose program did
        // not want to be seen.
        if programs.is_empty() {
            break;
        }
        before = programs.into_iter().map(|(program, _)| program).collect();
        before.retain(|program| in_sandbox(*program));
        if before.is_empty() {
            return None;
        }
    }
    Some(UNKNOWN)
}

/// Whether a program with this name is Codex: the file is called `codex`, with the kind of
/// computer behind it in some packages, or `Codex` in its app.
fn is_codex(name: &str) -> bool {
    name.to_ascii_lowercase().starts_with("codex")
}

/// The programs that have the end of a connection whose address is `peer`: the number and
/// the name of each.
fn programs(peer: &SocketAddr) -> Vec<(u32, String)> {
    let mut lsof = Command::new("/usr/sbin/lsof");
    // `-b`: a network drive that does not answer must not hold it up.
    lsof.args(["-nPb", "-w", &format!("-iTCP:{}", peer.port()), "-Fpcn"]);
    // It ends with 1 when it finds nothing.
    let listed = output(lsof, LIMIT).map(|out| out.stdout).unwrap_or_default();
    with_end(&listed, peer)
}

/// The same from what `lsof -Fpcn` printed: `p71617` and `cnode`, then for each connection of
/// that program a line like `n127.0.0.1:63141->127.0.0.1:8787`, its own end first.
fn with_end(listed: &str, peer: &SocketAddr) -> Vec<(u32, String)> {
    let end = format!("n{peer}->");
    let mut program: Option<(u32, String)> = None;
    let mut found = Vec::new();
    for line in listed.lines() {
        if let Some(id) = line.strip_prefix('p') {
            program = id.parse().ok().map(|id| (id, String::new()));
        } else if let Some(name) = line.strip_prefix('c') {
            program = program.map(|(id, _)| (id, name.to_string()));
        } else if line.starts_with(&end) {
            found.extend(program.take());
        }
    }
    found
}

/// Whether a process runs in a sandbox, or is gone.
#[cfg(target_os = "macos")]
fn in_sandbox(process: u32) -> bool {
    extern "C" {
        /// In every macOS, without a header. Without an operation it says whether
        /// the process has a sandbox at all.
        fn sandbox_check(process: libc::pid_t, operation: *const libc::c_char, filter: libc::c_int, ...)
            -> libc::c_int;
    }
    let Ok(process) = libc::pid_t::try_from(process) else {
        return true;
    };
    // SAFETY: it takes a number, no operation and no filter, and reads nothing of ours.
    unsafe { sandbox_check(process, std::ptr::null(), 0) != 0 }
}

#[cfg(not(target_os = "macos"))]
fn in_sandbox(_process: u32) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_is_the_one_whose_own_end_it_is() {
        let listed = "p36502\ncargus\nf5\nn127.0.0.1:8787->127.0.0.1:63141\np71617\nccurl\nf3\nn127.0.0.1:63141->127.0.0.1:8787\nf4\nn127.0.0.1:63141->127.0.0.1:8787\np71618\nccodex\nf3\nn127.0.0.1:63141->127.0.0.1:8787\n";
        let of = |peer: &str| with_end(listed, &peer.parse().unwrap());
        let one = |id: u32, name: &str| (id, name.to_string());
        assert_eq!(
            of("127.0.0.1:63141"),
            [one(71617, "curl"), one(71618, "codex")],
            "one that was started with it has it too"
        );
        assert_eq!(of("127.0.0.1:6314"), []);
        assert_eq!(of("127.0.0.1:8787"), [one(36502, "argus")]);
        assert_eq!(with_end("", &"[::1]:1".parse().unwrap()), []);
        for (name, codex) in [
            ("codex", true),
            ("codex-aar", true),
            ("Codex Hel", true),
            ("argus", false),
            ("nc", false),
        ] {
            assert_eq!(is_codex(name), codex, "{name}");
        }
    }

    #[test]
    fn a_child_that_is_gone_again_does_not_count() {
        // 1 to 9 run in no sandbox; the others do, or are gone.
        let judge = |looks: &[&[u32]]| {
            let mut looks = looks.iter();
            let look = || {
                let programs = looks.next().expect("it looks no more often than that").iter();
                programs.map(|program| (*program, "app".to_string())).collect()
            };
            judged(look, |program| program > 9)
        };
        assert_eq!(judge(&[&[1]]), None);
        assert_eq!(judge(&[&[1, 20], &[1]]), None);
        assert_eq!(judge(&[&[20, 1], &[1, 21], &[1, 2]]), None);
        assert_eq!(judge(&[&[20], &[20]]), Some(SANDBOXED));
        assert_eq!(judge(&[&[1, 20], &[1, 20]]), Some(SANDBOXED));
        assert_eq!(judge(&[&[20], &[21], &[22, 23], &[23]]), Some(SANDBOXED));
        // One hands it to the next and ends each time.
        assert_eq!(judge(&[&[20], &[21], &[22], &[23], &[24]]), Some(UNKNOWN));
        assert_eq!(judge(&[&[20], &[]]), Some(UNKNOWN));
        assert_eq!(judge(&[&[]]), Some(UNKNOWN));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_program_in_a_sandbox_is_refused_and_another_is_not() {
        use std::io::Read;
        if in_sandbox(std::process::id()) {
            return;
        }
        let here = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = here.local_addr().unwrap().port().to_string();
        let asks = |command: &[&str]| {
            let mut program = Command::new(command[0])
                .args(&command[1..])
                .args(["127.0.0.1", &port])
                .spawn()
                .unwrap();
            let (mut connection, peer) = here.accept().unwrap();
            let why = refused(Some(&peer));
            drop(program.kill());
            drop(program.wait());
            let _ = connection.read(&mut [0; 8]);
            why
        };
        assert_eq!(asks(&["/usr/bin/nc"]), None);
        let sandbox = [
            "/usr/bin/sandbox-exec",
            "-p",
            "(version 1)(allow default)",
            "/usr/bin/nc",
        ];
        assert!(asks(&sandbox).unwrap().contains("in a sandbox"));
        assert!(refused(None).unwrap().contains("could not tell"));
        let gone = std::net::TcpStream::connect(here.local_addr().unwrap())
            .unwrap()
            .local_addr()
            .unwrap();
        assert!(refused(Some(&gone)).unwrap().contains("could not tell"));
    }
}
