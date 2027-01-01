//! Commands of Argus's own agent, in walls: the sandbox of macOS.
//!
//! Which command it is comes from a model, and a part of what the model has read was written by
//! others. So a command writes only in the copies of its turn and in a folder for its temporary
//! files. Of the user's files it reads these copies and the tools, as every turn for a workspace
//! does (`visit::closed`). It reaches no network, no program that runs already and no service of
//! the system, and when it is over nothing of it goes on.
//!
//! What a command leaves behind can be a trap for the next one and for Argus itself, which works
//! without walls. So none can move or remove the folders in which it may write, and put a link
//! there that leads to the user's files.
//!
//! Tests start servers of their own and ask them, so the addresses of this computer itself are
//! open, but for the ports on which something listens before the command begins: among those are
//! databases, and Argus.

use crate::visit::{closed_to, system_temp, variables, Folders, Noted, OwnTemp};
use crate::Host;
use argus_core::process::{own_group, signal_group, spawn, Signal};
use argus_projects::commit::FOR_AGENTS;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

/// The ports of Argus itself. They are closed also in the moment in which nobody listens there.
const OWN_PORTS: [u16; 2] = [8787, 8788];
/// The folder in the data folder with what tools keep from one command to the next.
const CACHES: &str = "caches";
/// Such a folder goes when nothing used it for so long.
const CACHE_OLD: Duration = Duration::from_secs(7 * 24 * 3_600);
/// What is kept of an output: its beginning and its end.
const FIRST: usize = 512 << 10;
const LAST: usize = 2 << 20;
/// A command is stopped when the disk has less room than this.
const ROOM: u64 = 1 << 30;
/// How often it is looked after a command.
const TICK: Duration = Duration::from_millis(20);
/// How long one that was asked to end may take, and its output once it is gone.
const GRACE: Duration = Duration::from_secs(2);
/// How long the programs of a command are looked for when it is over. One that starts others
/// without end is not always found at once.
const HUNT: Duration = Duration::from_secs(10);
/// A service that does not exist. Only the walls of one command let a program ask for it under the
/// name of that command, and by this its programs are known.
const SERVICE: &str = "argus.walls.";
/// The files for what somebody types and a program shows: all that is said in a terminal.
const TERMINALS: &str = "^/dev/(tty|pty|cu[.])";

static RUNNING: Mutex<Running> = Mutex::new(Running {
    groups: BTreeMap::new(),
    closed: BTreeSet::new(),
});

/// The commands that run now.
struct Running {
    /// By the mark of each command its place, which is [`place_of`] its data folder, and its group.
    groups: BTreeMap<String, (String, i32)>,
    /// The places in which no other command begins.
    closed: BTreeSet<String>,
}

fn running() -> MutexGuard<'static, Running> {
    RUNNING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// End every command of the daemon on this data folder and let no other begin there, for one that
/// is about to exit: nobody would end them after it.
pub fn end_commands(data_dir: &Path) {
    let place = place_of(data_dir);
    let groups: Vec<i32> = {
        let mut running = running();
        running.closed.insert(place.clone());
        let here = running.groups.values().filter(|(at, _)| *at == place);
        here.map(|(_, group)| *group).collect()
    };
    for group in groups {
        signal_group(group, Signal::Kill);
    }
    end_inside(&place);
}

/// End what is left of the commands of a daemon on this data folder that was killed, for one that
/// starts there.
pub(crate) fn end_left(data_dir: &Path) {
    let place = place_of(data_dir);
    running().closed.remove(&place);
    end_inside(&place);
}

/// The mark that every command of a daemon on this data folder has beside its own.
fn place_of(data_dir: &Path) -> String {
    let real = data_dir.canonicalize().unwrap_or_else(|_| data_dir.to_path_buf());
    format!("in.{}", argus_core::stable_id(&[&real.to_string_lossy()]))
}

/// What tests and builds go by: nobody sits here, nothing can be fetched, and caches have a place
/// where they can be written.
const SET: [(&str, &str); 11] = [
    ("CARGO_NET_OFFLINE", "true"),
    ("CARGO_TERM_COLOR", "never"),
    ("CI", "1"),
    ("GIT_OPTIONAL_LOCKS", "0"),
    ("GIT_PAGER", "cat"),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GOPROXY", "off"),
    ("NO_COLOR", "1"),
    ("PAGER", "cat"),
    ("TERM", "dumb"),
    ("npm_config_update_notifier", "false"),
];

/// How a command ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RanEnd {
    /// By itself.
    Ended,
    TimedOut,
    Stopped,
    /// It was stopped as the disk was almost full.
    DiskFull,
}

/// What came of a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WallRun {
    pub end: RanEnd,
    /// `None` when a signal ended it.
    pub code: Option<i32>,
    /// What it printed, both of its outputs in the order in which they came. Of a very long one
    /// the beginning and the end.
    pub output: String,
    /// Bytes that are not in it.
    pub left_out: u64,
    pub took: Duration,
}

/// The walls around the commands of one turn. The temporary files go with them.
pub struct Walls {
    /// The rules but for the ports.
    rules: String,
    variables: Vec<(String, OsString)>,
    temp: OwnTemp,
    ports: Vec<u16>,
    data_dir: PathBuf,
    place: String,
}

impl Walls {
    /// For a turn that works in the folder `dir`, can read the folders `read` too and changes
    /// files in those of `write`. `ports`: where this Argus listens. `guest`: it is a turn of the
    /// agent of another person, which reads the files of its copy and no more of the repository.
    /// An error is a sentence for the agent and the user.
    pub fn new(
        host: &dyn Host,
        dir: &Path,
        read: &[PathBuf],
        write: &[PathBuf],
        ports: &[u16],
        guest: bool,
    ) -> Result<Walls, String> {
        if !cfg!(target_os = "macos") {
            return Err("Commands can be run only on macOS.".to_string());
        }
        let data = host.data_dir();
        let folders = Folders::new(dir, read, write).map_err(|not| not.why)?;
        let (mut closed, git) = closed_to(host, &folders, &[]).map_err(|not| not.why)?;
        if guest {
            // What git keeps has each file of each commit, also one with keys that is closed in the
            // copy, and the address of the repository with the password in it. Beside it are the
            // person's own files.
            closed.open.retain(|open| !git.contains(open));
            let beside = |git: &PathBuf| match git.ends_with(".git") {
                true => git.parent().map(Path::to_path_buf),
                false => Some(git.clone()),
            };
            closed.places.extend(git.iter().filter_map(beside));
        }
        let temp = OwnTemp::make(&data).map_err(|not| not.why)?;
        let cache = cache_of(&data, &folders.dir).map_err(|error| format!("Argus could not make a folder: {error}"))?;
        let system = system_temp();
        for place in [Some(PathBuf::from("/private/tmp")), system.clone()]
            .into_iter()
            .flatten()
        {
            if !closed.places.iter().any(|before| place.starts_with(before)) {
                closed.places.push(place);
            }
        }
        closed.open.extend([temp.real(), cache.clone()]);
        let mut writes = folders.write.clone();
        writes.extend([temp.real(), cache.clone()]);
        folders
            .all()
            .into_iter()
            .for_each(|folder| closed.close_secrets(folder, false));
        // A folder with such a file in it can be moved to each place in which a command writes.
        closed.close_keys(&temp.real());
        closed.close_keys(&cache);
        let rules = Rules {
            places: &closed.places,
            open: &closed.open,
            files: &closed.files,
            named: &closed.named,
            write: &writes,
            keep: &kept(&folders.write, &git),
        };
        let mut env: Vec<(String, OsString)> = variables(&[])
            .into_iter()
            .filter(|(name, _)| !name.to_ascii_lowercase().ends_with("_proxy"))
            .collect();
        let mut set = |name: &str, value: OsString| {
            env.retain(|(other, _)| other != name);
            env.push((name.to_string(), value));
        };
        if let Some(home) = host.home() {
            set("HOME", home.into());
        }
        set("TMPDIR", temp.real().into());
        // Where Apple's git and compilers are. Without it they look for each other at every first
        // call, which takes seconds and fails in here.
        if let Some(tools) = apple_tools() {
            set("DEVELOPER_DIR", tools);
            let known = system.map(|system| system.join("xcrun_db"));
            let _ = known.map(|known| std::fs::copy(known, temp.real().join("xcrun_db")));
        }
        SET.iter().for_each(|(name, value)| set(name, value.into()));
        for (name, folder) in [
            ("GOCACHE", "go-build"),
            ("PIP_CACHE_DIR", "pip"),
            ("XDG_CACHE_HOME", "other"),
            ("npm_config_cache", "npm"),
        ] {
            set(name, cache.join(folder).into());
        }
        Ok(Walls {
            rules: rules.text()?,
            variables: env,
            temp,
            ports: ports.iter().chain(&OWN_PORTS).copied().collect(),
            place: place_of(&data),
            data_dir: data,
        })
    }

    /// Run `command` in the folder `dir` of the turn, `limit` at most, and end it once `stop` is
    /// set. An error when it could not be started.
    pub fn run(&self, dir: &Path, command: &str, limit: Duration, stop: &AtomicBool) -> Result<WallRun, String> {
        let failed = |error: std::io::Error| format!("The command could not be started: {error}");
        let mark = argus_core::stable_id(&[&format!("{:?} {:?}", self.temp.real(), SystemTime::now())]);
        let taken = listened().ok_or(
            "Argus could not see which ports of this computer are in use, so it did not run the command. Try again.",
        )?;
        let rules = format!(
            "{}{}(allow mach-lookup (global-name \"{SERVICE}{mark}\") (global-name \"{SERVICE}{}\"))\n",
            self.rules,
            ports(&self.ports, &taken),
            self.place
        );
        let (reader, writer) = std::io::pipe().map_err(failed)?;
        let child = {
            let mut shell = Command::new("/usr/bin/sandbox-exec");
            shell
                .args(["-p", &rules, "/bin/bash", "-c", command])
                .current_dir(dir)
                .env_clear();
            shell.envs(self.variables.iter().map(|(name, value)| (name, value)));
            shell.env("PWD", dir);
            let other = writer.try_clone().map_err(failed)?;
            shell.stdin(Stdio::null()).stdout(writer).stderr(other);
            own_group(&mut shell);
            let mut running = running();
            if running.closed.contains(&self.place) {
                return Err("Argus is closing.".to_string());
            }
            let child = spawn(&mut shell);
            if let Ok(child) = &child {
                let group = i32::try_from(child.id()).unwrap_or(0);
                running.groups.insert(mark.clone(), (self.place.clone(), group));
            }
            child
        };
        let mut child = child.map_err(failed)?;
        // For a daemon after this one, should this one end first.
        let _noted = Noted::of(&self.data_dir, child.id());
        let output = Output::of(reader);
        let (began, group) = (Instant::now(), i32::try_from(child.id()).unwrap_or(0));
        let (mut end, mut looked) = (RanEnd::Ended, Instant::now());
        let status: Option<ExitStatus> = loop {
            match child.try_wait() {
                Ok(None) => {}
                Ok(status) => break status,
                Err(_) => break None,
            }
            let is_full = looked.elapsed() > Duration::from_secs(1) && {
                looked = Instant::now();
                free(dir).is_some_and(|free| free < ROOM)
            };
            let why = match () {
                () if stop.load(Ordering::SeqCst) => Some(RanEnd::Stopped),
                () if began.elapsed() >= limit => Some(RanEnd::TimedOut),
                () if is_full => Some(RanEnd::DiskFull),
                () => None,
            };
            if let Some(why) = why {
                end = why;
                signal_group(group, Signal::Term);
                let until = Instant::now() + GRACE;
                while Instant::now() < until && matches!(child.try_wait(), Ok(None)) {
                    std::thread::sleep(TICK);
                }
                // It can have left the group that it began in, and nobody waits for that one then.
                signal_group(group, Signal::Kill);
                let _ = child.kill();
                end_inside(&mark);
                break child.wait().ok();
            }
            std::thread::sleep(TICK);
        };
        let took = began.elapsed();
        // What it left running in its group, and what took itself out of that.
        signal_group(group, Signal::Kill);
        end_inside(&mark);
        running().groups.remove(&mark);
        let (output, left_out) = output.text();
        Ok(WallRun {
            end,
            code: status.filter(|_| end == RanEnd::Ended).and_then(|status| status.code()),
            output,
            left_out,
            took,
        })
    }
}

/// The folder with Apple's tools for developers that the user chose.
fn apple_tools() -> Option<OsString> {
    let own = std::env::var_os("DEVELOPER_DIR").filter(|own| !own.is_empty());
    own.or_else(|| {
        let mut select = Command::new("/usr/bin/xcode-select");
        select.arg("-p");
        let said = argus_core::process::output(select, Duration::from_secs(5)).ok()?;
        let folder = said.stdout.trim();
        (said.ok && folder.starts_with('/')).then(|| folder.into())
    })
}

/// Remove what tools kept for folders that nobody works in any more.
pub(crate) fn clear_caches(data_dir: &Path) {
    let all = std::fs::read_dir(data_dir.join(CACHES));
    for cache in all.into_iter().flatten().flatten() {
        let used = cache.metadata().and_then(|about| about.modified()).ok();
        if used
            .and_then(|used| used.elapsed().ok())
            .is_some_and(|since| since > CACHE_OLD)
        {
            let _ = std::fs::remove_dir_all(cache.path());
        }
    }
}

/// The folder in which tools keep something for the commands in `dir`. Its time says when it was
/// used last.
fn cache_of(data_dir: &Path, dir: &Path) -> std::io::Result<PathBuf> {
    let id = argus_core::stable_id(&[&dir.to_string_lossy()]);
    let cache = data_dir.join(CACHES).join(id);
    // Argus makes a folder here and nothing else. A link would open what it leads to.
    if std::fs::symlink_metadata(&cache).is_ok_and(|there| !there.is_dir()) {
        std::fs::remove_file(&cache)?;
    }
    std::fs::create_dir_all(&cache)?;
    std::fs::File::open(&cache)?.set_modified(SystemTime::now())?;
    cache.canonicalize()
}

/// What no command may write in the folders `write`: the file that says where the repository is.
fn kept(write: &[PathBuf], git: &[PathBuf]) -> Vec<PathBuf> {
    let files = write.iter().map(|folder| folder.join(".git"));
    files.chain(git.iter().cloned()).collect()
}

/// What the rules are about. No path in it goes through a link.
struct Rules<'a> {
    places: &'a [PathBuf],
    open: &'a [PathBuf],
    files: &'a [PathBuf],
    named: &'a [(PathBuf, &'static str)],
    write: &'a [PathBuf],
    /// Not to be written, though they are in a folder of `write`.
    keep: &'a [PathBuf],
}

impl Rules<'_> {
    /// For `sandbox-exec`. Of two rules that fit the later one counts.
    fn text(&self) -> Result<String, String> {
        let each = |kind: &str, paths: &mut dyn Iterator<Item = &Path>| -> Result<String, String> {
            let each = paths.map(|path| Ok(format!(" ({kind} {})", quoted(path)?)));
            each.collect()
        };
        let all = |paths: &[PathBuf]| each("subpath", &mut paths.iter().map(PathBuf::as_path));
        let mut rules = String::from(
            "(version 1)
(deny default)
(allow process-fork process-exec*)
(deny process-info*)
(allow process-info* signal (target same-sandbox))
(allow sysctl-read)
(deny sysctl-read (sysctl-name-prefix \"kern.procargs\"))
(allow ipc-posix-sem)
(allow mach-lookup (global-name \"com.apple.system.opendirectoryd.libinfo\"))
(allow file-read*)
",
        );
        let mut rule = |allow: bool, what: &str, which: String| {
            if !which.is_empty() {
                let word = if allow { "allow" } else { "deny" };
                rules += &format!("({word} {what}{which})\n");
            }
        };
        rule(false, "file-read*", all(self.places)?);
        // On the way to something open each folder is looked at, not what is in it.
        let above: BTreeSet<&Path> = self.open.iter().flat_map(|open| open.ancestors().skip(1)).collect();
        rule(true, "file-read-metadata", each("literal", &mut above.into_iter())?);
        rule(true, "file-read*", all(self.open)?);
        rule(true, "file-write* file-clone file-link", all(self.write)?);
        // Not the folders themselves: Argus and the next command look for them by their paths.
        let themselves = each("literal", &mut self.write.iter().map(PathBuf::as_path))?;
        rule(false, "file-write-unlink", themselves);
        let devices = ["/dev/null", "/dev/zero", "/dev/dtracehelper"].map(|device| format!(" (literal \"{device}\")"));
        rule(true, "file-write-data file-ioctl", devices.concat());
        rule(
            false,
            "file-read* file-write* file-ioctl",
            format!(" (regex #\"{TERMINALS}\")"),
        );
        let named = self.named.iter().map(|(folder, name)| {
            let name = expression(Path::new(&name.replace('*', "\0"))).replace('\0', "[^/]*");
            format!(" (regex #\"^{}/(.*/)?{name}(/|$)\")", expression(folder))
        });
        rule(
            false,
            "file-read* file-write*",
            format!("{}{}", all(self.files)?, named.collect::<String>()),
        );
        rule(false, "file-write*", all(self.keep)?);
        // What other agents may do here and what is started for them only a person changes. Made in
        // another folder it could be moved here.
        let for_agents = self.write.iter().flat_map(|folder| {
            let folder = expression(folder);
            FOR_AGENTS.map(|name| format!(" (regex #\"^{folder}/(.*/)?{}(/|$)\")", any_case(name)))
        });
        rule(false, "file-write*", for_agents.collect());
        let sockets = all(self.write)?;
        rule(
            true,
            "network-bind network-inbound",
            format!(" (local unix-socket{sockets}) (local ip \"localhost:*\")"),
        );
        rule(true, "network-outbound", format!(" (remote unix-socket{sockets})"));
        Ok(rules)
    }
}

/// The rules for the addresses of this computer itself. Told by `ip` in place of `tcp4` and
/// `tcp6`, no single port can be closed any more.
///
/// A command does not listen on a port that is taken either. Beside a service that listens for
/// every address it could, for one address of them, and would be asked in the place of it.
fn ports(own: &[u16], taken: &[u16]) -> String {
    let closed: BTreeSet<u16> = own.iter().chain(taken).copied().collect();
    let each = |side: &str| -> String { closed.iter().map(|port| format!(" ({side} ip \"*:{port}\")")).collect() };
    let (to, at) = (each("remote"), each("local"));
    format!(
        "(allow network-outbound (remote tcp4 \"localhost:*\") (remote tcp6 \"localhost:*\"))\n\
         (deny network-outbound{to})\n(deny network-bind network-inbound{at})\n"
    )
}

/// The ports of this computer on which something listens now. `None` when nobody says it.
fn listened() -> Option<Vec<u16>> {
    let mut netstat = Command::new("/usr/sbin/netstat");
    netstat.args(["-anp", "tcp"]);
    let said = argus_core::process::output(netstat, Duration::from_secs(10)).ok()?;
    // Its second line names the columns, also when there is not one connection.
    if !said.ok || !said.stdout.contains("Local Address") {
        return None;
    }
    let said = said.stdout;
    let port = |line: &str| {
        let mut words = line.split_whitespace();
        let address = words.nth(3)?;
        words
            .any(|word| word == "LISTEN")
            .then(|| address.rsplit_once('.'))??
            .1
            .parse()
            .ok()
    };
    Some(said.lines().filter_map(port).collect())
}

/// A path as a text of the rules. One with a sign that nobody sees could end the text.
fn quoted(path: &Path) -> Result<String, String> {
    let text = path.to_str().filter(|text| !text.chars().any(char::is_control));
    let text = text.ok_or("A file of yours has a name that Argus cannot read, so it cannot be closed to commands.")?;
    Ok(format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\"")))
}

/// A path in a pattern of the rules. A quote would end it, so any sign fits there.
fn expression(path: &Path) -> String {
    let mut out = String::new();
    for sign in path.to_string_lossy().chars() {
        match sign {
            '"' => out.push('.'),
            '.' | '+' | '*' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '^' | '$' | '|' | '\\' => {
                out.push('\\');
                out.push(sign);
            }
            sign => out.push(sign),
        }
    }
    out
}

/// A name in a pattern, in capitals or not: for most Macs that is the same file. Two letters have
/// a third sign that such a Mac takes for them.
fn any_case(name: &str) -> String {
    let sign = |sign: char| match sign.to_ascii_lowercase() {
        's' => "(s|S|\u{17f})".to_string(),
        'k' => "(k|K|\u{212a})".to_string(),
        small if small.is_ascii_alphabetic() => format!("[{small}{}]", small.to_ascii_uppercase()),
        _ => expression(Path::new(&sign.to_string())),
    };
    name.chars().map(sign).collect()
}

/// What a command prints, read beside it.
struct Output(Receiver<(Vec<u8>, Vec<u8>, u64)>);

impl Output {
    fn of(mut pipe: impl Read + Send + 'static) -> Output {
        let (done, ended) = channel();
        std::thread::spawn(move || {
            let (mut first, mut last, mut left_out) = (Vec::new(), Vec::new(), 0u64);
            let mut part = vec![0; 64 << 10];
            // To its end, also when no more is kept: a command must not wait for a reader.
            while let Ok(n @ 1..) = pipe.read(&mut part) {
                let room = (FIRST - first.len()).min(n);
                first.extend_from_slice(&part[..room]);
                last.extend_from_slice(&part[room..n]);
                if last.len() > 2 * LAST {
                    let over = last.len() - LAST;
                    last.drain(..over);
                    left_out += over as u64;
                }
            }
            let over = last.len().saturating_sub(LAST);
            last.drain(..over);
            let _ = done.send((first, last, left_out + over as u64));
        });
        Output(ended)
    }

    /// The text, and how many bytes of the middle are not in it.
    fn text(self) -> (String, u64) {
        let (mut first, last, left_out) = self.0.recv_timeout(GRACE).unwrap_or_default();
        if left_out > 0 {
            first.extend_from_slice(format!("\n[… {left_out} bytes left out …]\n").as_bytes());
        }
        first.extend_from_slice(&last);
        (String::from_utf8_lossy(&first).into_owned(), left_out)
    }
}

/// End every program in the walls of the command `mark`, also one that took itself out of the
/// group of the command.
#[cfg(target_os = "macos")]
fn end_inside(mark: &str) {
    type Check = unsafe extern "C" fn(libc::pid_t, *const libc::c_char, libc::c_int, ...) -> libc::c_int;
    /// The name of a service follows, and nothing is written to the log of the system.
    const GLOBAL_NAME: libc::c_int = 2 | 0x4000_0000;
    // SAFETY: the name ends with NUL. The function is in the library that every program here has.
    let check = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"sandbox_check".as_ptr()) };
    let (Ok(own), false) = (std::ffi::CString::new(format!("{SERVICE}{mark}")), check.is_null()) else {
        return;
    };
    // SAFETY: this is how the function is declared: a process, an operation, a kind, and what it asks.
    let check: Check = unsafe { std::mem::transmute(check) };
    let may = |id: libc::pid_t, name: &std::ffi::CStr| {
        // SAFETY: both texts end with NUL and live through the call.
        unsafe { check(id, c"mach-lookup".as_ptr(), GLOBAL_NAME, name.as_ptr()) == 0 }
    };
    let mut ids = vec![0 as libc::pid_t; 16_384];
    // Who is not inside never comes in. So after the first time only new programs are asked, and
    // one that ends as soon as it has started another is met before it does that again.
    let mut others = HashSet::new();
    let (until, mut nobody) = (Instant::now() + HUNT, 0);
    // One that was just about to start another is ended before that one is seen.
    while nobody < 3 && Instant::now() < until {
        nobody += 1;
        let size = std::mem::size_of_val(&ids[..]) as libc::c_int;
        // SAFETY: the list has room for `size` bytes, and no more are written.
        let filled = unsafe { libc::proc_listallpids(ids.as_mut_ptr().cast(), size) };
        for id in &ids[..usize::try_from(filled).unwrap_or(0).min(ids.len())] {
            // A program without walls may ask for everything.
            if *id <= 1 || others.contains(id) {
                continue;
            }
            if !may(*id, &own) || may(*id, c"argus.walls.none") {
                others.insert(*id);
                continue;
            }
            // SAFETY: kill takes two numbers and touches no memory of this process.
            unsafe { libc::kill(*id, libc::SIGKILL) };
            nobody = 0;
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn end_inside(_mark: &str) {}

/// The bytes that are free where `at` is.
fn free(at: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let at = std::ffi::CString::new(at.as_os_str().as_bytes()).ok()?;
    // SAFETY: an all-zero value of that plain C struct is a valid one.
    let mut about: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: the path ends with NUL, and `about` is live.
    let done = unsafe { libc::statvfs(at.as_ptr(), &mut about) };
    #[allow(clippy::unnecessary_cast)]
    let free = about.f_bavail as u64 * about.f_frsize as u64;
    (done == 0).then_some(free)
}
