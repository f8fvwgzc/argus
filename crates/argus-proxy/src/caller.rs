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
//!
//! An agent can also run with no sandbox at all. So whatever the daemon started is refused, at
//! any depth: what an agent needs of Argus is not among the things that only the user may ask
//! for. Argus.app and a terminal are started by launchd, and an update by one of them, so none
//! of these comes from the daemon. macOS says in two ways where a program comes from:
//!
//! - By its parents. When one of them ends, launchd is the parent of what it leaves behind.
//!   Such a program is still in the group and in the session that it was started in, and both
//!   lead to the daemon while the program that began them runs.
//! - By its responsible process, the one whose name macOS shows when a program asks for a
//!   right. A program has the one of its parent, and keeps it when the parent ends. A daemon
//!   that launchd started is its own.
//!
//! What nobody can tell: a daemon that was started in a terminal, or by Argus.app without a
//! launch agent, shares its responsible process with other programs. What an agent left
//! behind there, in a session of its own and with all its parents gone, looks like a program
//! of the user. And a program can have launchd or another app start one for it, with
//! `launchctl` or `open`: that one comes from there.

use argus_core::process::output_alone;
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
const STARTED: &str =
    "a program that Argus started, such as an agent or one of its commands, may not ask for this: only you may";

/// Why the program at the other end of a connection may not ask for what only the
/// user may ask for. `None` when it may, and where nobody can tell: Codex runs its
/// commands in macOS's sandbox only there.
pub fn refused(peer: Option<&SocketAddr>) -> Option<&'static str> {
    refused_by(std::process::id(), peer)
}

/// The same for the daemon with the process id `daemon`.
fn refused_by(daemon: u32, peer: Option<&SocketAddr>) -> Option<&'static str> {
    if !cfg!(target_os = "macos") || in_sandbox(std::process::id()) {
        return None;
    }
    // When the daemon has this end itself, a program that it is starting has it for a moment.
    let started =
        |programs: &[u32]| !programs.contains(&daemon) && programs.iter().any(|program| started_by(daemon, *program));
    judged(|| peer.map(programs).unwrap_or_default(), in_sandbox, started)
}

/// The same from the programs that `look` finds each time. `in_sandbox` says yes for one
/// that is gone as well; `started` says whether one of them comes from the daemon.
fn judged(
    mut look: impl FnMut() -> Vec<(u32, String)>,
    in_sandbox: impl Fn(u32) -> bool,
    started: impl Fn(&[u32]) -> bool,
) -> Option<&'static str> {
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
        // Before the other question: a program that is gone comes from nowhere.
        let ours = started(&before);
        before.retain(|program| in_sandbox(*program));
        if before.is_empty() {
            return ours.then_some(STARTED);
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
    let listed = output_alone(lsof, LIMIT).map(|out| out.stdout).unwrap_or_default();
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

/// Whether the process `daemon` started `program`, itself or through what it had started.
fn started_by(daemon: u32, program: u32) -> bool {
    if program == daemon {
        return false;
    }
    if responsible(daemon) == Some(daemon) && responsible(program) == Some(daemon) {
        return true;
    }
    let mut family = vec![program];
    let mut next = 0;
    while let Some(process) = family.get(next).copied() {
        for one in above(process) {
            if one == daemon {
                return true;
            }
            // launchd is above everything, and 0 is nobody.
            if one > 1 && !family.contains(&one) {
                family.push(one);
            }
        }
        next += 1;
    }
    false
}

/// The parent of a process, and those that began its group and its session. Their numbers go
/// to no other process while the group and the session are there. 0 for what macOS does not say.
#[cfg(target_os = "macos")]
fn above(process: u32) -> [u32; 3] {
    let Ok(id) = libc::pid_t::try_from(process) else {
        return [0; 3];
    };
    // SAFETY: an all-zero value of that plain C struct is a valid one.
    let mut about: libc::proc_bsdshortinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of_val(&about) as libc::c_int;
    // The short one: the longer is not given for a program of another user, such as `login`.
    // SAFETY: `about` is live, and the call writes at most `size` bytes to it.
    let written = unsafe { libc::proc_pidinfo(id, libc::PROC_PIDT_SHORTBSDINFO, 0, (&raw mut about).cast(), size) };
    let (parent, group) = match written == size {
        true => (about.pbsi_ppid, about.pbsi_pgid),
        false => (0, 0),
    };
    // SAFETY: it takes a number and reads nothing of ours.
    let session = unsafe { libc::getsid(id) };
    [parent, group, u32::try_from(session).unwrap_or(0)]
}

#[cfg(not(target_os = "macos"))]
fn above(_process: u32) -> [u32; 3] {
    [0; 3]
}

/// The process that macOS holds responsible for `process`.
#[cfg(target_os = "macos")]
fn responsible(process: u32) -> Option<u32> {
    type Ask = unsafe extern "C" fn(libc::pid_t) -> libc::pid_t;
    static ASK: std::sync::OnceLock<Option<Ask>> = std::sync::OnceLock::new();
    // It is in macOS without a header. Argus must start also where it is not there any more, so
    // it is looked for only now.
    let ask = ASK.get_or_init(|| {
        let name = c"responsibility_get_pid_responsible_for_pid";
        // SAFETY: `name` ends with a zero byte.
        let found = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
        // SAFETY: what has this name is a function that takes a process id and gives one.
        (!found.is_null()).then(|| unsafe { std::mem::transmute::<*mut libc::c_void, Ask>(found) })
    });
    let id = libc::pid_t::try_from(process).ok()?;
    // SAFETY: it takes a number and reads nothing of ours.
    let found = unsafe { ask.as_ref()?(id) };
    u32::try_from(found).ok().filter(|found| *found > 0)
}

#[cfg(not(target_os = "macos"))]
fn responsible(_process: u32) -> Option<u32> {
    None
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
            // 5 comes from the daemon, and so do those from 50 on.
            let ours = |programs: &[u32]| programs.iter().any(|program| *program == 5 || *program >= 50);
            judged(look, |program| program > 9, ours)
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
        // One that the daemon started.
        assert_eq!(judge(&[&[5]]), Some(STARTED));
        assert_eq!(judge(&[&[1, 5]]), Some(STARTED));
        assert_eq!(judge(&[&[20], &[5]]), Some(STARTED));
        assert_eq!(
            judge(&[&[1, 50], &[1]]),
            None,
            "it was gone, and had nothing to do with it"
        );
        assert_eq!(judge(&[&[50], &[50]]), Some(SANDBOXED));
    }

    /// What a test has started ends with it.
    #[cfg(target_os = "macos")]
    struct Started(std::process::Child, Vec<u32>);

    #[cfg(target_os = "macos")]
    impl Drop for Started {
        fn drop(&mut self) {
            for group in &self.1 {
                argus_core::process::signal_group(*group as i32, argus_core::process::Signal::Kill);
            }
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// A shell that runs `text`, in a group of its own, and the first number that it says.
    #[cfg(target_os = "macos")]
    fn shell(text: &str, own_session: bool) -> (Started, u32) {
        use std::io::BufRead;
        use std::os::unix::process::CommandExt;
        let mut command = Command::new("/bin/sh");
        command.args(["-c", text]).stdout(std::process::Stdio::piped());
        if own_session {
            // SAFETY: setsid is one of the calls that are allowed between fork and exec.
            unsafe {
                command.pre_exec(|| {
                    if libc::setsid() < 0 {
                        Err(std::io::Error::last_os_error())
                    } else {
                        Ok(())
                    }
                })
            };
        } else {
            command.process_group(0);
        }
        let mut child = command.spawn().unwrap();
        let mut line = String::new();
        let mut said = std::io::BufReader::new(child.stdout.take().unwrap());
        said.read_line(&mut line).unwrap();
        let group = child.id();
        (Started(child, vec![group]), line.trim().parse().unwrap())
    }

    /// Wait until launchd is the parent of `program`.
    #[cfg(target_os = "macos")]
    fn alone(program: u32) {
        let begun = std::time::Instant::now();
        while above(program)[0] != 1 {
            assert!(begun.elapsed() < Duration::from_secs(60), "its parent did not end");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn what_the_daemon_started_is_known_at_any_depth() {
        // A shell stands for the daemon. What it starts starts another, and so on.
        let (daemon, deep) = shell("sh -c 'sh -c \"echo \\$\\$; exec sleep 60\"; :'; :", false);
        let id = daemon.0.id();
        assert!(started_by(id, deep));
        assert!(started_by(std::process::id(), deep), "it comes from this one as well");
        let (other, _) = shell("echo 0; exec sleep 60", false);
        for no in [
            id,
            other.0.id(),
            std::process::id(),
            std::os::unix::process::parent_id(),
            1,
            0,
        ] {
            assert!(!started_by(id, no), "{no}");
        }

        // Its parent is gone, and what began its group is not. `set -m` gives each its own group.
        let text = "set -m; sh -c '(sh -c \"echo \\$\\$; exec sleep 60\" &); exec sleep 60' & wait";
        let (mut daemon, orphan) = shell(text, false);
        alone(orphan);
        let group = above(orphan)[1];
        daemon.1.push(group);
        assert!(group != daemon.0.id() && group != orphan);
        assert!(started_by(daemon.0.id(), orphan));
        assert!(!started_by(other.0.id(), orphan));

        // Nobody is left of those that started it. This process has the same responsible one, an
        // app or a job of launchd, and that stands for the daemon.
        let (mut left, orphan) = shell("sh -c 'echo $$; exec sleep 60' &", true);
        left.0.wait().unwrap();
        alone(orphan);
        assert_eq!(above(orphan)[1..], [left.0.id(); 2]);
        let top = responsible(std::process::id()).expect("macOS says it");
        assert_eq!(responsible(orphan), Some(top));
        if responsible(top) == Some(top) {
            assert!(started_by(top, orphan));
        }
        assert!(!started_by(other.0.id(), orphan));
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
        let asks = |daemon: u32, command: &[&str]| {
            let mut program = Command::new(command[0])
                .args(&command[1..])
                .args(["127.0.0.1", &port])
                .spawn()
                .unwrap();
            let (mut connection, peer) = here.accept().unwrap();
            let why = refused_by(daemon, Some(&peer));
            drop(program.kill());
            drop(program.wait());
            let _ = connection.read(&mut [0; 8]);
            why
        };
        // What this process starts comes from the daemon when this one is it.
        let (other, _) = shell("echo 0; exec sleep 60", false);
        let (this, other) = (std::process::id(), other.0.id());
        assert_eq!(asks(other, &["/usr/bin/nc"]), None);
        assert_eq!(asks(this, &["/usr/bin/nc"]), Some(STARTED));
        let sandbox = [
            "/usr/bin/sandbox-exec",
            "-p",
            "(version 1)(allow default)",
            "/usr/bin/nc",
        ];
        assert!(asks(other, &sandbox).unwrap().contains("in a sandbox"));
        assert!(asks(this, &sandbox).is_some());
        let own = std::net::TcpStream::connect(here.local_addr().unwrap()).unwrap();
        let (_connection, peer) = here.accept().unwrap();
        assert_eq!(own.local_addr().unwrap(), peer);
        assert_eq!(refused(Some(&peer)), None, "the daemon itself, as in the other tests");
        assert!(refused(None).unwrap().contains("could not tell"));
        let gone = std::net::TcpStream::connect(here.local_addr().unwrap())
            .unwrap()
            .local_addr()
            .unwrap();
        assert!(refused(Some(&gone)).unwrap().contains("could not tell"));
    }
}
