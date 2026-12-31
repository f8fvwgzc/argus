//! Whether the firewall of macOS keeps the others out, so that the host hears of it before
//! somebody waits in vain.
//!
//! The firewall is only read: with the program macOS has for it, and three of its options
//! that change nothing. That program is asked on a thread of its own, for at most [`LIMIT`]
//! at a time: when the link goes on, when an invite is made, and every few minutes while the
//! link is on. What cannot be read gives no warning. On a Mac that a company manages the
//! answer can be missing, and Argus says only what it knows.

use crate::net;
use crate::team::lock;
use std::ffi::{OsStr, OsString};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

#[cfg(target_os = "macos")]
const PROGRAM: &str = "/usr/libexec/ApplicationFirewall/socketfilterfw";
/// How long one answer of the program may take.
const LIMIT: Duration = Duration::from_secs(2);
/// More than the program ever says.
const ANSWER_BYTES: u64 = 4096;

/// Lab mode only: the program that is asked in the place of the one of macOS. Without it
/// nothing is asked in lab mode: what a test sees must not hang on the Mac it runs on.
pub const LAB_FIREWALL_ENV: &str = "ARGUS_TEAM_LAB_FIREWALL";

const BLOCKS_ARGUS: &str = "The firewall of this Mac does not let Argus in, so the others get no answer. Allow argus \
                            in System Settings, Network, Firewall, Options. On a company Mac the IT department \
                            decides.";
/// Then a list of allowed programs does not count.
const BLOCKS_ALL: &str = "The firewall of this Mac blocks all incoming connections, so the others get no answer. Turn \
                          that off in System Settings, Network, Firewall, Options. On a company Mac the IT department \
                          decides.";

/// The program that is asked. `lab`: the link is in lab mode.
pub(crate) fn program(lab: bool) -> Option<PathBuf> {
    if lab {
        return net::lab_says(LAB_FIREWALL_ENV).map(PathBuf::from);
    }
    #[cfg(target_os = "macos")]
    return Some(PathBuf::from(PROGRAM));
    #[cfg(not(target_os = "macos"))]
    None
}

/// What the firewall does, read from the answers of its program: `--getglobalstate`,
/// `--getblockall` and `--getappblocked <program>`. `None` when it lets Argus in, and when
/// an answer has other words than those that are known.
fn warning(state: &str, all: &str, argus: &str) -> Option<&'static str> {
    // "Firewall is enabled. (State = 1)". 0 is off, and 2 blocks all.
    let state = state.split("State = ").nth(1)?.chars().next()?;
    if !matches!(state, '1' | '2') {
        return None;
    }
    // The last word counts. An answer about a program has its path in it, and the name of a
    // folder can be any word.
    let ends_with = |text: &str, word: &str| {
        let text = text.trim().trim_end_matches(['.', '!']).to_ascii_lowercase();
        text.rsplit(char::is_whitespace).next() == Some(word)
    };
    if state == '2' || ends_with(all, "enabled") {
        return Some(BLOCKS_ALL);
    }
    ends_with(argus, "blocked").then_some(BLOCKS_ARGUS)
}

/// One answer of `program`. `None` when it cannot be started, fails or takes too long: then
/// it is ended.
fn ask(program: &Path, words: &[&OsStr]) -> Option<String> {
    let mut asked = Command::new(program);
    asked.args(words).stdin(Stdio::null()).stderr(Stdio::null());
    asked.stdout(Stdio::piped());
    let mut child = argus_core::process::spawn(&mut asked).ok()?;
    let until = Instant::now() + LIMIT;
    let ended = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let mut said = String::new();
    let answer = child.stdout.take()?.take(ANSWER_BYTES).read_to_string(&mut said);
    (ended && answer.is_ok()).then_some(said)
}

/// All that is asked of the firewall about the program `argus`.
fn read(program: &Path, argus: &OsStr) -> Option<&'static str> {
    let one = |option: &str| ask(program, &[OsStr::new(option)]);
    let state = one("--getglobalstate")?;
    if state.contains("State = 0") {
        return None;
    }
    let all = one("--getblockall").unwrap_or_default();
    let blocked = ask(program, &[OsStr::new("--getappblocked"), argus]).unwrap_or_default();
    warning(&state, &all, &blocked)
}

#[derive(Debug, Default)]
struct Seen {
    /// Its program is asked now.
    asking: bool,
    /// When it was asked last, and since when the link was on then.
    asked: Option<(Instant, Option<SystemTime>)>,
    warning: Option<&'static str>,
}

/// What is known of this computer's firewall.
#[derive(Debug)]
pub(crate) struct Firewall {
    program: Option<PathBuf>,
    seen: Arc<Mutex<Seen>>,
}

impl Firewall {
    /// One that asks `program`, or nothing at all.
    pub(crate) fn new(program: Option<PathBuf>) -> Firewall {
        Firewall {
            program,
            seen: Arc::default(),
        }
    }

    /// Why the others get no answer from here, as far as the firewall is the reason.
    pub(crate) fn warning(&self) -> Option<&'static str> {
        lock(&self.seen).warning
    }

    /// The link is on since `on`: ask when that is news, and again `every` so often.
    pub(crate) fn watch(&self, on: Option<SystemTime>, every: Duration) {
        let due = match &lock(&self.seen).asked {
            Some((at, then)) => *then != on || at.elapsed() >= every,
            None => true,
        };
        if on.is_some() && due {
            self.look(on);
        }
    }

    /// Ask now, on a thread of its own, unless that is done already.
    pub(crate) fn look(&self, on: Option<SystemTime>) {
        let Some(program) = self.program.clone() else {
            return;
        };
        {
            let mut seen = lock(&self.seen);
            if seen.asking {
                return;
            }
            seen.asking = true;
            seen.asked = Some((Instant::now(), on));
        }
        let thread = std::thread::Builder::new().name("argus-team-firewall".to_string());
        let started = thread.spawn({
            let seen = self.seen.clone();
            move || {
                let warning = own_program().and_then(|argus| read(&program, &argus));
                let mut seen = lock(&seen);
                (seen.asking, seen.warning) = (false, warning);
            }
        });
        if started.is_err() {
            lock(&self.seen).asking = false;
        }
    }
}

/// The program the firewall knows this one by: the file itself, not a link to it.
fn own_program() -> Option<OsString> {
    let program = std::env::current_exe().ok()?;
    Some(program.canonicalize().unwrap_or(program).into_os_string())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    const OFF: &str = "Firewall is disabled. (State = 0)\n";
    const ON: &str = "Firewall is enabled. (State = 1)\n";
    const SOME: &str = "Firewall has block all state set to disabled.\n";
    const LET_IN: &str = "Incoming connection to /Applications/argus is permitted.\n";
    const KEPT_OUT: &str = "Incoming connection to /Applications/argus is blocked.\n";

    #[test]
    fn a_warning_comes_only_when_the_firewall_surely_blocks() {
        for (state, all, argus, expected) in [
            (OFF, SOME, KEPT_OUT, None),
            (ON, SOME, LET_IN, None),
            (ON, SOME, KEPT_OUT, Some(BLOCKS_ARGUS)),
            // Then the list of programs does not count.
            (
                ON,
                "Firewall has block all state set to enabled.\n",
                LET_IN,
                Some(BLOCKS_ALL),
            ),
            (
                "Firewall is blocking all non-essential connections. (State = 2)",
                SOME,
                LET_IN,
                Some(BLOCKS_ALL),
            ),
            // The words of an earlier macOS.
            (ON, "Block all DISABLED! \n", KEPT_OUT, Some(BLOCKS_ARGUS)),
            (ON, "Block all ENABLED! \n", LET_IN, Some(BLOCKS_ALL)),
            // A folder can be called like the word that is looked for.
            (
                ON,
                SOME,
                "Incoming connection to /Users/bat/is blocked/argus is permitted.",
                None,
            ),
            // What is not understood is no reason to warn.
            ("", SOME, KEPT_OUT, None),
            ("The settings of the firewall are managed.", "", KEPT_OUT, None),
            (ON, "", "", None),
            (ON, SOME, "The application is not part of the firewall.", None),
        ] {
            assert_eq!(warning(state, all, argus), expected, "{state:?} {all:?} {argus:?}");
        }
    }

    /// A program in the place of the one of macOS. It writes down what it was asked.
    ///
    /// macOS looks at a new program before it starts the first time, and at one after the
    /// other: that can take longer than [`LIMIT`]. So it was started once here, without a word.
    fn stand_in(dir: &Path, body: &str) -> PathBuf {
        let (program, log) = (dir.join("firewall"), dir.join("log"));
        let text = format!(
            "#!/bin/sh\n[ \"$1\" ] || exit 0\necho \"$@\" >> '{}'\n{body}\n",
            log.display()
        );
        std::fs::write(&program, text).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(Command::new(&program).status().unwrap().success());
        program
    }

    fn asked(dir: &Path) -> Vec<String> {
        let log = std::fs::read_to_string(dir.join("log")).unwrap_or_default();
        log.lines().map(str::to_string).collect()
    }

    fn until(what: &str, mut holds: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !holds() {
            assert!(Instant::now() < end, "waited too long for: {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn the_program_is_asked_in_three_ways_that_change_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let answers = format!(
            "case $1 in --getglobalstate) echo '{}';; --getblockall) echo '{}';; --getappblocked) echo \"Incoming \
             connection to $2 is blocked.\";; *) echo changed;; esac",
            ON.trim(),
            SOME.trim()
        );
        let program = stand_in(dir.path(), &answers);
        assert_eq!(read(&program, OsStr::new("/a folder/argus")), Some(BLOCKS_ARGUS));
        assert_eq!(
            asked(dir.path()),
            ["--getglobalstate", "--getblockall", "--getappblocked /a folder/argus"]
        );
        // A firewall that is off is asked nothing more.
        let off = tempfile::tempdir().unwrap();
        let program = stand_in(off.path(), &format!("echo '{}'", OFF.trim()));
        assert_eq!(read(&program, OsStr::new("/argus")), None);
        assert_eq!(asked(off.path()), ["--getglobalstate"]);
        // One that is not there, and one that fails.
        assert_eq!(read(&dir.path().join("none"), OsStr::new("/argus")), None);
        let program = stand_in(off.path(), &format!("echo '{}'; exit 1", ON.trim()));
        assert_eq!(read(&program, OsStr::new("/argus")), None);
    }

    #[test]
    fn a_program_that_does_not_come_back_is_ended() {
        let dir = tempfile::tempdir().unwrap();
        let program = stand_in(dir.path(), "exec sleep 60");
        let began = Instant::now();
        assert_eq!(read(&program, OsStr::new("/argus")), None);
        assert!(
            began.elapsed() >= LIMIT && began.elapsed() < LIMIT * 5,
            "{:?}",
            began.elapsed()
        );
    }

    #[test]
    fn the_firewall_is_read_when_the_link_goes_on_and_then_only_now_and_then() {
        let dir = tempfile::tempdir().unwrap();
        let program = stand_in(dir.path(), &format!("echo '{}'", OFF.trim()));
        let firewall = Firewall::new(Some(program));
        let count = |count: usize| {
            until("the program was asked", || asked(dir.path()).len() == count);
            until("the answer is there", || !lock(&firewall.seen).asking);
        };
        let hour = Duration::from_secs(3600);
        let on = SystemTime::now();
        // Not while the link is off.
        firewall.watch(None, hour);
        assert!(lock(&firewall.seen).asked.is_none());
        firewall.watch(Some(on), hour);
        count(1);
        for _ in 0..5 {
            firewall.watch(Some(on), hour);
        }
        assert!(!lock(&firewall.seen).asking, "not again inside the time");
        // The link was bound again, an invite is made, the time is over.
        firewall.watch(Some(on + Duration::from_secs(1)), hour);
        count(2);
        firewall.look(Some(on));
        count(3);
        firewall.watch(Some(on), Duration::ZERO);
        count(4);
        assert_eq!(firewall.warning(), None);

        let nothing = Firewall::new(None);
        nothing.watch(Some(on), Duration::ZERO);
        assert!(lock(&nothing.seen).asked.is_none() && nothing.warning().is_none());
    }

    /// Reading only: the three options change nothing. What the firewall of the Mac that runs
    /// this test does is not known, but its first answer has to be one that is understood.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_words_of_this_macos_are_known() {
        let program = Path::new(PROGRAM);
        let one = |words: &[&str]| {
            let words: Vec<&OsStr> = words.iter().map(OsStr::new).collect();
            ask(program, &words).unwrap_or_default().trim().to_string()
        };
        let state = one(&["--getglobalstate"]);
        assert!(
            ["0)", "1)", "2)"]
                .iter()
                .any(|end| state.ends_with(&format!("(State = {end}"))),
            "{state}"
        );
        let all = one(&["--getblockall"]).to_lowercase();
        assert!(all.contains("enabled") || all.contains("disabled"), "{all}");
        let argus = one(&["--getappblocked", "/usr/bin/true"]);
        assert!(argus.ends_with("permitted.") || argus.ends_with("blocked."), "{argus}");
    }
}
