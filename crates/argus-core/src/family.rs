//! A child process with everything it started: whether it ended, and ending all
//! of it.

use crate::process::{output, signal_group, Signal};
use std::collections::BTreeSet;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

/// Whether `child` has ended. It is not reaped yet, so its process id, which
/// is also its group's, cannot become another process's before the last signal.
pub fn has_exited(child: &mut Child) -> bool {
    #[cfg(unix)]
    {
        // SAFETY: an all-zero siginfo_t is a valid value of that plain C struct.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let options = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
        // SAFETY: `info` is a live siginfo_t that waitid may write to.
        let result = unsafe { libc::waitid(libc::P_PID, child.id() as libc::id_t, &mut info, options) };
        // SAFETY: waitid returned 0, so it filled `info` in, or left it zero
        // when the child still runs.
        result != 0 || unsafe { info.si_pid() } != 0
    }
    #[cfg(not(unix))]
    {
        !matches!(child.try_wait(), Ok(None))
    }
}

/// The process groups of a child and everything below it. Codex starts each
/// command in a session of its own, which a signal to its group misses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Family {
    groups: BTreeSet<i32>,
}

struct Process {
    pid: i32,
    parent: i32,
    group: i32,
    /// Ended, and only waiting to be reaped.
    zombie: bool,
}

/// Every process of this machine; `None` when `ps` cannot say.
fn processes() -> Option<Vec<Process>> {
    let mut ps = Command::new("ps");
    ps.args(["-axo", "pid=,ppid=,pgid=,stat="]).env("LC_ALL", "C");
    let out = output(ps, Duration::from_secs(2)).ok().filter(|o| o.ok)?;
    Some(out.stdout.lines().filter_map(parse_process).collect())
}

fn parse_process(line: &str) -> Option<Process> {
    let mut words = line.split_whitespace();
    let mut number = || words.next()?.parse::<i32>().ok();
    let (pid, parent, group) = (number()?, number()?, number()?);
    Some(Process {
        pid,
        parent,
        group,
        zombie: words.next().is_some_and(|s| s.starts_with('Z')),
    })
}

/// The groups of `leader` and all its descendants in `all`.
fn groups_below(leader: i32, all: &[Process]) -> BTreeSet<i32> {
    let mut members = BTreeSet::from([leader]);
    loop {
        let before = members.len();
        for p in all {
            if members.contains(&p.parent) {
                members.insert(p.pid);
            }
        }
        if members.len() == before {
            break;
        }
    }
    let mut groups: BTreeSet<i32> = all
        .iter()
        .filter(|p| members.contains(&p.pid))
        .map(|p| p.group)
        .collect();
    groups.insert(leader);
    groups
}

impl Family {
    /// The family of `child`, which leads its group, as it is now: take it
    /// before the first signal, an orphan no longer shows where it came from.
    pub fn of(child: &Child) -> Family {
        let leader = i32::try_from(child.id()).unwrap_or(0);
        Family {
            groups: groups_below(leader, &processes().unwrap_or_default()),
        }
    }

    /// Add what `child` started since. Only for a child that still runs: from
    /// an ended one nothing leads to what it left behind.
    pub fn update(&mut self, child: &Child) {
        self.groups.extend(Family::of(child).groups);
    }

    pub fn signal(&self, signal: Signal) {
        for group in &self.groups {
            signal_group(*group, signal);
        }
    }

    /// Whether any of it still runs; true when that cannot be told.
    pub fn lives(&self) -> bool {
        processes().is_none_or(|all| all.iter().any(|p| !p.zombie && self.groups.contains(&p.group)))
    }
}

/// How long each step of an [`Ending`] may take before the next, harder one.
#[derive(Clone, Copy)]
pub struct Patience {
    interrupt: Duration,
    term: Duration,
}

/// The steps of a stop somebody asked for.
pub const ASKED: Patience = Patience {
    interrupt: Duration::from_secs(3),
    term: Duration::from_secs(5),
};
/// The steps when the daemon itself is ending. launchd kills a job 5 s after it
/// asked it to end, so all of it has to fit in the 4.5 s the daemon waits.
pub const CLOSING: Patience = Patience {
    interrupt: Duration::from_secs(2),
    term: Duration::from_millis(1_500),
};

/// A child being ended, in three steps: it is asked, then SIGTERM, then SIGKILL.
pub struct Ending {
    family: Family,
    step: Signal,
    since: Instant,
    pub patience: Patience,
}

impl Ending {
    /// Interrupt a CLI as Ctrl-C does. Both end their own commands then and
    /// close the turn in the thread; a SIGTERM, which `codex exec` does not
    /// handle, leaves a turn that looks like it never ended.
    pub fn begin(child: &Child, patience: Patience) -> Ending {
        let ending = Ending::of(child, patience);
        signal_group(i32::try_from(child.id()).unwrap_or(0), Signal::Interrupt);
        ending
    }

    /// For a child the caller asks in its own way right after this, such as by
    /// closing its input.
    pub fn of(child: &Child, patience: Patience) -> Ending {
        Ending {
            family: Family::of(child),
            step: Signal::Interrupt,
            since: Instant::now(),
            patience,
        }
    }

    /// Take the next step when it is due. True once nothing of the child is left.
    pub fn is_over(&mut self, child: &mut Child) -> bool {
        let exited = has_exited(child);
        if exited && (self.step == Signal::Kill || !self.family.lives()) {
            return true;
        }
        let waited = self.since.elapsed();
        let next = match self.step {
            // The CLI is gone and left something: no reason to wait longer.
            Signal::Interrupt if exited || waited >= self.patience.interrupt => Signal::Term,
            Signal::Term if waited >= self.patience.term => Signal::Kill,
            _ => return false,
        };
        if !exited {
            self.family.update(child);
        }
        self.family.signal(next);
        if next == Signal::Kill {
            let _ = child.kill();
        }
        self.step = next;
        self.since = Instant::now();
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_family_is_found_across_sessions() {
        let all: Vec<Process> = [
            "  1     0     1 Ss",
            " 10     1    10 S",  // Codex
            " 11    10    10 S",  // an MCP server in its group
            " 12    10    12 Ss", // a command in its own session
            " 13    12    13 R",  // what that command started
            " 20     1    20 S",  // somebody else's
            " 21    20    21 Z+",
            "garbage",
        ]
        .iter()
        .filter_map(|l| parse_process(l))
        .collect();
        assert_eq!(all.len(), 7);
        assert!(all[6].zombie && !all[5].zombie);
        assert_eq!(groups_below(10, &all), BTreeSet::from([10, 12, 13]));
        assert_eq!(groups_below(99, &all), BTreeSet::from([99]));
    }

    #[cfg(unix)]
    #[test]
    fn an_ended_child_is_seen_before_it_is_reaped() {
        let mut child = Command::new("sh").args(["-c", "exit 3"]).spawn().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !has_exited(&mut child) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(has_exited(&mut child), "still there to be asked again");
        assert_eq!(child.wait().unwrap().code(), Some(3));
        let mut running = Command::new("sleep").arg("30").spawn().unwrap();
        assert!(!has_exited(&mut running));
        running.kill().unwrap();
        running.wait().unwrap();
    }
}
