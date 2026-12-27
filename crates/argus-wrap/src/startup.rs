//! Names that a person's shell does not run as programs.
//!
//! `~/.zshenv` is read by every zsh, also by the one that runs a command of
//! Codex's. It may define a function `npx` that checks a package before the
//! program of that name starts. `argus wrap npx` would start the program and
//! pass the function by. So a name that a shell gives to something of its own
//! is left alone, whatever it does.
//!
//! Which names those are only the shell knows: its start files load others,
//! by variables, loops and patterns. So it is asked ([`Shells::ask`]), once a
//! turn, in the ways Codex starts it for a command. A start file may still look
//! at something that is not the same then, so what is written in it counts too.
//! A file that the command line itself loads is only read ([`Shells::load`]),
//! never run: it may be one of the project's, and this is outside of Codex's
//! sandbox.

use crate::family::quoted;
use crate::hook::Places;
use crate::noted::Noted;
use argus_proxy::command::Piece;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, BufReader, ErrorKind, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, LazyLock};
use std::time::Duration;

/// What is known about the shells that a line may run in.
#[derive(Debug, Default)]
pub struct Shells {
    said: Said,
    /// The start files, and those that the line loads.
    texts: Vec<String>,
    /// The line changes `$PATH`, or loads a file that may.
    new_path: bool,
}

/// What a shell says of itself.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Said {
    /// Names it does not run as programs.
    names: BTreeSet<String>,
    /// Where it looks for programs.
    path: BTreeSet<PathBuf>,
}

impl Said {
    fn add(&mut self, other: Said) {
        self.names.extend(other.names);
        self.path.extend(other.path);
    }
}

impl Shells {
    /// Whether `name` is a program in all of them. One that none of them would
    /// find may be a function that is not known here, or one the line finds.
    pub fn is_program(&self, name: &str) -> bool {
        let known = |folder: &PathBuf| folder.join(name).is_file();
        let is_there = self.new_path || name.contains('/') || self.said.path.iter().any(known);
        is_there && !self.said.names.contains(name) && !self.texts.iter().any(|text| defines(text, name))
    }
}

// ---------------------------------------------------------------------------
// What the shell says
// ---------------------------------------------------------------------------

/// So long a shell has for its answer. Codex gives the hook ten seconds, and
/// two shells may be asked in them.
const LIMIT: Duration = Duration::from_secs(4);
/// So long what it started has to tidy up when it took longer.
const TIDY: Duration = Duration::from_millis(300);
/// More than this is not read of it, in bytes.
const ANSWER_LIMIT: u64 = 1 << 24;
/// So many turns can go on at the same time: each agent of a session has its own.
const TURNS: usize = 32;
/// A shell that did not answer in so many turns, one after the other, is not asked again.
const TRIES: u32 = 2;

/// Functions, aliases, what is built in and what is syntax, then `$PATH`,
/// between lines of Argus's: a start file may print something too. A shell that
/// cannot tell does not come to the last one.
const ZSH: &str = "builtin emulate -R zsh; builtin zmodload zsh/parameter || builtin exit; \
    builtin print -rl -- '' ARGUS-NAMES ${(k)functions} ${(k)aliases} ${(k)galiases} ${(k)builtins} ${(k)reswords} \
    ARGUS-PATH \"$PATH\" ARGUS-END";
/// bash follows an alias outside of a terminal only when it is told to.
const BASH: &str = "builtin printf '\\nARGUS-NAMES\\n'; builtin compgen -b -k -A function || builtin exit; \
    builtin shopt -q expand_aliases && builtin compgen -a; \
    builtin printf 'ARGUS-PATH\\n%s\\nARGUS-END\\n' \"$PATH\"";

type Variables = Vec<(OsString, OsString)>;
/// The computer gives these to every program of the user. All others may be from a start
/// file. Without its socket a start file would start one more `ssh-agent` each time.
const OF_THE_USER: [&str; 10] = [
    "DBUS_SESSION_BUS_ADDRESS",
    "DISPLAY",
    "HOME",
    "LOGNAME",
    "SHELL",
    "SSH_AUTH_SOCK",
    "TMPDIR",
    "USER",
    "WAYLAND_DISPLAY",
    "XDG_RUNTIME_DIR",
];
/// Where a program that was not started from a terminal finds others.
const FIRST_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";
/// A start file may look at these: a command has them, the hook has not.
const OF_A_COMMAND: [(&str, &str); 11] = [
    ("CODEX_CI", "1"),
    ("CODEX_VERSION", "0.160.0"),
    ("COLORTERM", ""),
    ("GH_PAGER", "cat"),
    ("GIT_PAGER", "cat"),
    ("LANG", "C.UTF-8"),
    ("LC_ALL", "C.UTF-8"),
    ("LC_CTYPE", "C.UTF-8"),
    ("NO_COLOR", "1"),
    ("PAGER", "cat"),
    ("TERM", "dumb"),
];
/// And these one in the sandbox, or with a profile of permissions.
const OF_A_SANDBOX: [(&str, &str); 3] = [
    ("CODEX_PERMISSION_PROFILE", ":workspace"),
    ("CODEX_SANDBOX", "seatbelt"),
    ("CODEX_SANDBOX_NETWORK_DISABLED", "1"),
];

/// What one shell said, as it is noted for the session.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Asked {
    /// The turns it was asked in, the last one at the end.
    turns: Vec<String>,
    /// The hash of its start files as they were then.
    files: String,
    /// What it said last, `None` when it did not say.
    said: Option<Said>,
    /// In how many turns, one after the other, it did not.
    silent: u32,
}

impl Shells {
    /// Ask the shell Codex uses, and zsh and bash both when the call names a
    /// shell itself (`names_shell`): once a `turn`, and when a start file
    /// changes or Codex's copy of the user's terminal comes. `None` when one of
    /// them does not say; that one is waited for once more, in the next turn.
    /// The answer is for all commands of the turn, so `project` has every folder
    /// that counts as the project, not only the one this command starts in.
    /// `version` is the one of Codex.
    pub fn ask(
        &mut self,
        places: &Places,
        noted: &Noted,
        turn: &str,
        project: &[&Path],
        version: Option<&str>,
        names_shell: bool,
    ) -> Option<()> {
        for shell in to_ask(places.shell.as_deref(), names_shell) {
            let files = start_files(&shell, places.home.as_deref());
            let texts: Vec<String> = files.iter().filter_map(|file| text_of(file)?).collect();
            let mut now = blake3::Hasher::new();
            texts.iter().for_each(|text| _ = now.update(text.as_bytes()));
            if let Some(copy) = snapshot(&places.codex_home, noted.session()) {
                now.update(copy.as_os_str().as_encoded_bytes());
            }
            let now = now.finalize().to_hex().to_string();
            let about = kind(&shell);
            let mut before: Asked = noted.read(about).unwrap_or_default();
            if before.files != now {
                before = Asked::default();
            }
            let said = if before.turns.iter().any(|t| t == turn) || before.silent >= TRIES {
                noted.keep(about);
                before.said
            } else {
                let said = Question::new(&shell, places, noted.session(), project, version).ask(LIMIT);
                let mut turns = before.turns;
                turns.push(turn.to_string());
                turns.drain(..turns.len().saturating_sub(TURNS));
                let asked = Asked {
                    turns,
                    files: now,
                    silent: if said.is_some() { 0 } else { before.silent + 1 },
                    said,
                };
                // Without a note it is asked again the next time.
                let _ = noted.write(about, &asked);
                asked.said
            };
            self.said.add(said?);
            self.texts.extend(texts);
        }
        let own = std::env::var_os("PATH").unwrap_or_default();
        self.said.path.extend(std::env::split_paths(&own));
        Some(())
    }
}

fn kind(shell: &Path) -> &'static str {
    match shell.file_name().is_some_and(|name| name == "zsh") {
        true => "zsh",
        false => "bash",
    }
}

fn to_ask(own: Option<&Path>, both: bool) -> Vec<PathBuf> {
    let mut usual = ["/bin/bash", "/bin/zsh"].map(PathBuf::from);
    if cfg!(target_os = "macos") {
        usual.reverse();
    }
    let known = |shell: &&Path| shell.file_name().is_some_and(|name| name == "zsh" || name == "bash");
    let own = own.filter(known).map_or_else(|| usual[0].clone(), Path::to_path_buf);
    let mut all = vec![own];
    if both {
        let others: Vec<PathBuf> = usual.into_iter().filter(|shell| kind(shell) != kind(&all[0])).collect();
        all.extend(others);
    }
    all
}

/// The program that started this one. Codex starts its hooks with the shell it
/// runs commands with: the one of the user's account, whatever `$SHELL` says.
pub fn started_by() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        let mut path = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        let size = u32::try_from(path.len()).ok()?;
        // SAFETY: the call writes at most `size` bytes to the buffer, which has as many, and
        // returns how many it wrote.
        let written = unsafe { libc::proc_pidpath(libc::getppid(), path.as_mut_ptr().cast(), size) };
        let path = path.get(..usize::try_from(written).ok()?)?;
        (!path.is_empty()).then(|| PathBuf::from(std::ffi::OsStr::from_bytes(path)))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        fs::read_link(format!("/proc/{}/exe", std::os::unix::process::parent_id())).ok()
    }
    #[cfg(not(unix))]
    None
}

/// The files that `shell` reads before a command.
fn start_files(shell: &Path, home: Option<&Path>) -> Vec<PathBuf> {
    let named = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let (files, folder, more) = match kind(shell) {
        "zsh" => (["zshenv", "zprofile", "zlogin"], named("ZDOTDIR"), None),
        _ => (["profile", "bash_profile", "bash_login"], None, named("BASH_ENV")),
    };
    let hidden = home.map(Path::to_path_buf).into_iter().chain(folder);
    let hidden = hidden.flat_map(|folder| files.map(|file| folder.join(format!(".{file}"))));
    let all = files.map(|file| Path::new("/etc").join(file)).into_iter();
    all.chain(hidden).chain(more).collect()
}

/// How a shell is asked.
struct Question {
    shell: PathBuf,
    command: String,
    /// Not the project's: what a start file loads from the folder it is in would
    /// run outside of Codex's sandbox.
    folder: PathBuf,
    /// Codex may have been started from a terminal, and then it has what
    /// `~/.zshenv` set, or from the Dock. That cannot be seen here: the shell
    /// that started the hook has read the file by now. But it matters. A start
    /// file may do its work only once, and with `ZDOTDIR` set zsh reads another
    /// one. So the shell is asked twice: with all variables of now, in the
    /// sandbox, and with those that no start file sets, outside of it.
    variables: [Variables; 2],
}

impl Question {
    /// Codex starts a login shell for a command in another folder than the
    /// session's. In that one it loads its copy of what the user's terminals
    /// have, and then a plain shell reads `~/.zshenv` with all of it. That one
    /// takes the first one's place (`exec`), which so never does what the user
    /// wants done when a terminal ends.
    fn new(shell: &Path, places: &Places, session: &str, project: &[&Path], version: Option<&str>) -> Question {
        let ask = if kind(shell) == "zsh" { ZSH } else { BASH };
        let path = |path: &Path| quoted(&path.to_string_lossy());
        // The terminals may have had a folder of the project's on their path.
        let load = match snapshot(&places.codex_home, session) {
            Some(file) => format!(
                "builtin . {} >/dev/null 2>&1; builtin printf 'ARGUS-PATH\\n%s\\nARGUS-END\\n' \"$PATH\"; {}",
                path(&file),
                off_the_path(places, project)
            ),
            None => String::new(),
        };
        Question {
            shell: shell.to_path_buf(),
            command: format!("{ask}; {load}exec {} -c {}", path(shell), quoted(ask)),
            folder: places.home.clone().unwrap_or_else(|| "/".into()),
            variables: variables(places, session, project, version),
        }
    }

    fn ask(&self, limit: Duration) -> Option<Said> {
        std::thread::scope(|threads| {
            let asked = self
                .variables
                .each_ref()
                .map(|variables| threads.spawn(|| self.ask_with(variables, limit)));
            let mut all = Said::default();
            for one in asked {
                all.add(one.join().ok()??);
            }
            Some(all)
        })
    }

    /// A shell that is not there has no names.
    fn ask_with(&self, variables: &Variables, limit: Duration) -> Option<Said> {
        let mut command = Command::new(&self.shell);
        command
            .args(["-lc", &self.command])
            .current_dir(&self.folder)
            .env_clear()
            .envs(variables.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // It cannot take what the user types: that goes to the group in front.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut shell = match command.spawn() {
            Ok(shell) => shell,
            Err(e) if e.kind() == ErrorKind::NotFound => return Some(Said::default()),
            Err(_) => return None,
        };
        let out = BufReader::new(shell.stdout.take()?.take(ANSWER_LIMIT));
        let (send, answer) = mpsc::channel();
        // Not to the end of the output: what a start file leaves running may hold it open.
        std::thread::spawn(move || send.send(answer_in(out)));
        match answer.recv_timeout(limit) {
            Ok(said) => said,
            Err(_) => {
                stop(&mut shell);
                None
            }
        }
    }
}

/// Codex's copy of what the user's terminals have, `~/.zshrc` included.
fn snapshot(codex_home: &Path, session: &str) -> Option<PathBuf> {
    let files = fs::read_dir(codex_home.join("shell_snapshots")).ok()?.flatten();
    let of_session = |file: &PathBuf| {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        name.strip_prefix(session)
            .is_some_and(|rest| rest.starts_with('.') && rest.ends_with(".sh"))
    };
    files.map(|entry| entry.path()).filter(of_session).max()
}

/// Whether a program of this folder may run while a shell is asked. One of the project's
/// would run outside of Codex's sandbox, as its files would. Where the folder is on the disk
/// decides, and so does each folder on the way to it: a link or `..` may lead into the
/// project, and a link of the project leads where the model lets it. One that is not there
/// has no programs. Where the whole home is in a folder of the project the start files are
/// too, and Codex's own shells read those: that folder closes nothing, and the others do.
fn is_safe(folder: &Path, closed: &[&Path]) -> bool {
    let is_open = |step: &Path| {
        let real = fs::canonicalize(step);
        real.is_ok_and(|real| !closed.iter().any(|closed| is_in(&real, closed)))
    };
    folder.is_absolute() && folder.ancestors().all(is_open)
}

/// The folders of the project whose programs do not run.
fn closed<'a>(places: &'a Places, project: &'a [&Path]) -> impl Iterator<Item = &'a Path> {
    let home = places.home.as_ref().and_then(|home| fs::canonicalize(home).ok());
    let has_the_home = move |folder: &Path| home.as_ref().is_some_and(|home| is_in(home, folder));
    project.iter().copied().filter(move |folder| !has_the_home(folder))
}

/// Whether `real`, a path without links, is `folder` or below it, however that is written.
fn is_in(real: &Path, folder: &Path) -> bool {
    let id = |path: &Path| fs::metadata(path).ok().map(|meta| (meta.dev(), meta.ino()));
    id(folder).is_some_and(|folder| real.ancestors().any(|above| id(above) == Some(folder)))
}

/// [`is_safe`] for the shell: what takes all other folders off its path. It looks at each
/// folder on the way to one, and from a link or `..` at all above the place that leads to.
fn off_the_path(places: &Places, project: &[&Path]) -> String {
    let closed = closed(places, project).map(|folder| {
        let folder = quoted(&folder.to_string_lossy());
        format!("$argus_up -ef {folder}")
    });
    let closed: Vec<String> = closed.collect();
    if closed.is_empty() {
        return String::new();
    }
    format!(
        "argus_all=$PATH:; PATH=; while [[ -n $argus_all ]]; do \
         argus_one=${{argus_all%%:*}}; argus_all=${{argus_all#*:}}; argus_by=$argus_one/; \
         if [[ $argus_one != /* ]]; then continue; fi; \
         while [[ -n $argus_by ]]; do argus_by=${{argus_by%/*}}; argus_up=$argus_by/; \
         while :; do if [[ ! -d $argus_up || {} ]]; then continue 3; fi; \
         if [[ $argus_up -ef / || ! -L $argus_by && $argus_by != */.. ]]; then break; fi; \
         argus_up=$argus_up../; done; done; \
         PATH=$PATH${{PATH:+:}}$argus_one; done; ",
        closed.join(" || ")
    )
}

/// See [`Question::variables`].
fn variables(places: &Places, session: &str, project: &[&Path], version: Option<&str>) -> [Variables; 2] {
    let given = |all: &[(&str, &str)]| -> Variables { all.iter().map(|(n, v)| (n.into(), v.into())).collect() };
    let mut of_a_command = given(&OF_A_COMMAND);
    of_a_command.extend(given(&[("CODEX_SESSION_ID", session), ("CODEX_THREAD_ID", session)]));
    of_a_command.extend(version.map(|version| ("CODEX_VERSION".into(), version.into())));
    of_a_command.extend(places.home.iter().map(|home| ("HOME".into(), home.into())));
    of_a_command.extend(set_by_user(places));
    let now: Variables = std::env::vars_os().collect();
    let is_fresh = |name: &OsString| {
        let name = name.to_string_lossy();
        OF_THE_USER.contains(&&*name)
            || name.starts_with("CODEX_") && OF_A_SANDBOX.iter().all(|(of_a_sandbox, _)| name != *of_a_sandbox)
    };
    let mut fresh: Variables = now.iter().filter(|(name, _)| is_fresh(name)).cloned().collect();
    fresh.extend(given(&[("PATH", FIRST_PATH)]));
    let path = std::env::var_os("PATH").unwrap_or_default();
    let closed: Vec<&Path> = closed(places, project).collect();
    let path = std::env::split_paths(&path).filter(|folder| is_safe(folder, &closed));
    let mut all = now;
    all.extend(std::env::join_paths(path).map(|path| ("PATH".into(), path)));
    all.extend(given(&OF_A_SANDBOX));
    [all, fresh].map(|mut variables| {
        variables.extend(of_a_command.iter().cloned());
        variables
    })
}

/// What the user's settings give each command (`[shell_environment_policy]`).
fn set_by_user(places: &Places) -> Variables {
    let files = [&places.system, &places.codex_home].map(|folder| folder.join("config.toml"));
    let set = files.iter().filter_map(|file| {
        let config: toml::Table = fs::read_to_string(file).ok()?.parse().ok()?;
        config.get("shell_environment_policy")?.get("set")?.as_table().cloned()
    });
    set.flatten()
        .filter_map(|(name, value)| Some((name.into(), value.as_str()?.into())))
        .collect()
}

/// Stops a shell, with what it waits for: a program of theirs may hold a lock.
fn stop(shell: &mut Child) {
    #[cfg(unix)]
    if let Ok(group) = libc::pid_t::try_from(shell.id()) {
        for (signal, wait) in [(libc::SIGTERM, TIDY), (libc::SIGKILL, Duration::ZERO)] {
            // SAFETY: the call takes integers only. The group is the shell's own, and nobody else can
            // have its number: the shell has not been waited for.
            unsafe { libc::killpg(group, signal) };
            std::thread::sleep(wait);
        }
    }
    let _ = shell.kill();
}

/// The answers of both shells, one after the other, and between them the path of the
/// user's terminals where Codex has a copy of that.
fn answer_in(out: impl BufRead) -> Option<Said> {
    let mut lines = out
        .split(b'\n')
        .map_while(Result::ok)
        .map(|line| String::from_utf8_lossy(&line).into_owned());
    let mut said = Said::default();
    let mut shells = 0;
    while shells < 2 {
        let first = lines.find(|line| line == "ARGUS-NAMES" || line == "ARGUS-PATH")?;
        if first == "ARGUS-NAMES" {
            shells += 1;
            said.names
                .extend(lines.by_ref().take_while(|line| line != "ARGUS-PATH"));
        }
        // It may be written over several lines.
        let mut path = lines.next()?;
        loop {
            match lines.next()? {
                line if line == "ARGUS-END" => break,
                line => path = path + "\n" + &line,
            }
        }
        said.path.extend(std::env::split_paths(&path));
    }
    Some(said)
}

// ---------------------------------------------------------------------------
// What the line itself loads
// ---------------------------------------------------------------------------

/// A file larger than this is not read.
const FILE_LIMIT: u64 = 1 << 20;
/// How far is looked in front of a name, and after it, in bytes.
const NEAR: usize = 2_000;
/// In more folders than these a line is in one that is not known.
const MOST_FOLDERS: usize = 64;

impl Shells {
    /// Read the files that the commands of a line load. `folders` are those the
    /// line may start in, none when that is not known. `None` when the line may
    /// give names to something in a way that cannot be told from here.
    pub fn load(&mut self, pieces: &[Piece], mut folders: Vec<PathBuf>, home: Option<&Path>) -> Option<()> {
        for piece in pieces {
            let mut all = piece.env.iter().chain(&piece.words);
            self.new_path |= all.any(|word| word.starts_with("PATH="));
            let mut words = piece.words.iter().map(String::as_str);
            let program = words.find(|w| !matches!(*w, "builtin" | "command"));
            let path = words.find(|w| !w.starts_with('-')).and_then(|w| path_of(w, home));
            match program.unwrap_or_default() {
                "alias" | "autoload" | "enable" | "eval" | "functions" | "hash" | "zmodload" => return None,
                // It may not come to that folder: those before stay.
                "cd" | "pushd" => match path {
                    Some(path) => {
                        // Each once: twenty times the same three folders are three, not a million.
                        for folder in folders.iter().map(|f| f.join(&path)).collect::<Vec<_>>() {
                            if !folders.contains(&folder) {
                                folders.push(folder);
                            }
                        }
                        if folders.len() > MOST_FOLDERS {
                            folders.clear();
                        }
                    }
                    None => folders.clear(),
                },
                "." | "source" => {
                    let path = path?;
                    let files: Vec<PathBuf> = match path.is_absolute() {
                        true => vec![path],
                        false => folders.iter().map(|folder| folder.join(&path)).collect(),
                    };
                    if files.is_empty() {
                        return None;
                    }
                    for file in files {
                        let Some(text) = text_of(&file)? else { continue };
                        if leads_on(&text) {
                            return None;
                        }
                        self.texts.push(text);
                        self.new_path = true;
                    }
                }
                _ => {}
            }
        }
        Some(())
    }
}

/// The path a word stands for, when nothing in it but the home is for the shell to fill in.
fn path_of(word: &str, home: Option<&Path>) -> Option<PathBuf> {
    let below_home = ["~/", "$HOME/", "${HOME}/"].iter().find_map(|h| word.strip_prefix(h));
    let rest = below_home.unwrap_or(word);
    let plain = !rest.is_empty() && !rest.starts_with('~') && !rest.contains(['$', '`', '*', '?', '[', '{']);
    match below_home {
        _ if !plain => None,
        Some(rest) => Some(home?.join(rest)),
        None => Some(PathBuf::from(rest)),
    }
}

/// What a file has in it: nothing when it is not there. `None` when it is no plain
/// text file.
fn text_of(file: &Path) -> Option<Option<String>> {
    let meta = match fs::metadata(file) {
        Ok(meta) => meta,
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => return Some(None),
        Err(_) => return None,
    };
    if !meta.is_file() || meta.len() > FILE_LIMIT {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(file)
        .ok()?
        .take(FILE_LIMIT)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(Some(String::from_utf8_lossy(&bytes).into_owned()))
}

/// Whether a text may name things that are not written in it: it loads other
/// files, or makes a function or an alias of what a variable or a program says.
fn leads_on(text: &str) -> bool {
    /// Where a command begins. `nvm alias "$name"` makes no alias of the shell's.
    const BEGINS: &str =
        r"(?:^|[;&|{)!]|(?-u:\b)(?:then|do|else|elif|if|while|until)(?-u:\b))[ \t]*(?:(?:builtin|command)[ \t]+)?\\?";
    static LEADS: LazyLock<Regex> = LazyLock::new(|| {
        let loads = r"(?:source|\.)[ \t]+[^\s=(]";
        let makes = r#"(?:function|autoload|alias)(?:[ \t]+-\w+)*[ \t]+["']?\$"#;
        let made_of_text = r#"(?-u:\b)eval[ \t]+["']?[$`]|\$\{?\w+\}?["']?[ \t]*\([ \t]*\)"#;
        Regex::new(&format!("{BEGINS}(?:{loads}|{makes})|{made_of_text}")).expect("the pattern is a valid regex")
    });
    // What an alias says is asked, not set: `alias "$1" >/dev/null`.
    static ASKS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"alias[ \t]+["']?\$\{?\w+-?\}?["']?[ \t]*[12&]?>"#).expect("the pattern is a valid regex")
    });
    let mut lines = text.lines().filter(|line| !line.trim_start().starts_with('#'));
    lines.any(|line| LEADS.is_match(line) && LEADS.is_match(&ASKS.replace_all(line, "")))
}

/// Whether `text` makes `name` a function or an alias.
fn defines(text: &str, name: &str) -> bool {
    // In front of a name: `function a b`, `autoload -Uz a`, `functions -c old`,
    // `hash -p file`, `functions[`.
    static NAMED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?-u)\b(?:(?:function|autoload|functions[ \t]+-c|hash[ \t]+-p)(?:[ \t]+["']?[\w.+@:%/-]+["']?)*[ \t]+|functions\[)["']?$"#,
        )
        .expect("the pattern is a valid regex")
    });
    // After one: `() {`, also behind more names: `npm npx pnpm() {`.
    static CALLED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?-u)^(?:[ \t]+[\w.+@:%/-]+)*[ \t]*\([ \t]*\)").expect("the pattern is a valid regex")
    });
    static ALIAS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:^|[^A-Za-z0-9_-])(?:alias|aliases|hash|commands)(?:$|[^A-Za-z0-9_-])")
            .expect("the pattern is a valid regex")
    });
    let part_of_name = |c: char| c.is_alphanumeric() || "_-.+@:%/$".contains(c);
    let mut from = 0;
    while let Some(at) = text[from..].find(name).map(|at| at + from) {
        from = at + name.len();
        let after = &text[from..text.floor_char_boundary(from + NEAR)];
        let before = &text[text.floor_char_boundary(at.saturating_sub(NEAR))..at];
        let before = before.rsplit('\n').next().unwrap_or(before);
        if before.ends_with(part_of_name) || after.starts_with(part_of_name) || before.trim_start().starts_with('#') {
            continue;
        }
        let set = after.trim_start_matches(['"', '\'', ']']).starts_with('=');
        if after.contains('(') && CALLED.is_match(after)
            || ["function", "autoload", "hash"]
                .iter()
                .any(|word| before.contains(word))
                && NAMED.is_match(before)
            || set && ALIAS.is_match(before)
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use argus_proxy::command::pieces;
    use std::time::Instant;

    const SESSION: &str = "0199-aaaa";
    const LONG: Duration = Duration::from_secs(60);
    const GUARD: &str = "npx() { guard \"$@\"; }\n";

    /// A home with these files.
    fn home(files: &[(&str, &str)]) -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        for (file, text) in files {
            let file = home.path().join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
        home
    }

    /// The shells of this computer.
    fn here(kinds: &[&str]) -> Vec<PathBuf> {
        let all = kinds.iter().map(|kind| Path::new("/bin").join(kind));
        all.filter(|shell| shell.exists()).collect()
    }

    fn places(home: &Path, shell: &Path) -> Places {
        Places {
            codex_home: home.join("codex"),
            system: home.join("etc"),
            noted: home.join("noted"),
            home: Some(home.to_path_buf()),
            shell: Some(shell.to_path_buf()),
        }
    }

    fn question(shell: &Path, home: &Path) -> Question {
        Question::new(shell, &places(home, shell), SESSION, &[Path::new("/nowhere")], None)
    }

    fn said(shell: &Path, home: &Path) -> Said {
        let said = question(shell, home).ask(LONG);
        said.unwrap_or_else(|| panic!("{} says nothing", shell.display()))
    }

    #[test]
    fn a_shell_says_what_it_does_not_run_as_a_program() {
        let own = |start: &str| [(".zshenv", start.to_string()), (".bash_profile", start.to_string())];
        for start in [
            GUARD.to_string(),
            "function npx { guard; }".into(),
            "eval 'npx() { guard; }'".into(),
            "GUARDS=(npm npx); for g in \"${GUARDS[@]}\"; do eval \"$g() { guard $g; }\"; done".into(),
            "load() { . \"$HOME/$1.sh\"; }; load guard".into(),
            // What stands in front of the line that loads the file does not matter.
            "export FZF=\"fd --exclude \\\".git\\\"\"\n. \"$HOME/guard.sh\"\nexport LESS=\"-R\"".into(),
            "# export A=\"x \\\n. ~/guard.sh".into(),
            ": ${CONFIG:=$HOME}\n. $CONFIG/guard.sh".into(),
            "[ -d ~/none ] && CONFIG=~/none\n. ${CONFIG:-$HOME}/guard.sh".into(),
            "for f in ~/d/*.sh; do . $f; done; . ~/guard.sh".into(),
            // Only for Codex, in its sandbox or outside of it.
            "[ -n \"$CODEX_SANDBOX\" ] && . ~/guard.sh".into(),
            "[ -z \"$CODEX_SANDBOX_NETWORK_DISABLED\" ] && . ~/guard.sh".into(),
            "[ -n \"$CODEX_SESSION_ID\" ] && . ~/guard.sh".into(),
            "[ \"$PAGER\" = cat ] && . ~/guard.sh".into(),
            "[ -n \"$GIVEN\" ] && . ~/guard.sh".into(),
            // It prints, and leaves something running.
            "echo ARGUS; printf 'no line end'; sleep 60 &\n. ~/guard.sh".into(),
        ] {
            let mut files: Vec<(String, String)> = own(&start).map(|(f, t)| (f.to_string(), t)).into();
            files.push(("guard.sh".into(), GUARD.into()));
            files.extend((0..60).map(|n| (format!("d/{n}.sh"), format!("f{n}() {{ :; }}\n"))));
            let settings = "model = \"m\"\n[shell_environment_policy]\nset = { GIVEN = \"1\" }\n";
            files.push(("codex/config.toml".into(), settings.into()));
            let files: Vec<(&str, &str)> = files.iter().map(|(f, t)| (f.as_str(), t.as_str())).collect();
            let home = home(&files);
            for shell in here(&["zsh", "bash"]) {
                let names = said(&shell, home.path()).names;
                assert!(names.contains("npx"), "{}: {start}", shell.display());
                assert!(names.contains("cd") && names.contains("if"), "{names:?}");
                assert!(!names.contains("git") && !names.contains(""), "{names:?}");
            }
        }
    }

    #[test]
    fn a_plain_shell_inside_of_it_is_asked_too() {
        let when_set = ("guard.sh", GUARD);
        let loads = (".zshenv", "[ -n \"$SET\" ] && . ~/guard.sh");
        for (kind, files) in [
            ("zsh", vec![when_set, loads, (".zprofile", "export SET=1")]),
            // Only the user's terminals have it, and Codex's copy of what they have.
            (
                "zsh",
                vec![
                    when_set,
                    loads,
                    ("codex/shell_snapshots/0199-aaaa.17.sh", "export SET=1"),
                    ("codex/shell_snapshots/0199-bbbb.18.sh", "exit"),
                ],
            ),
            ("zsh", vec![when_set, (".zshenv", "[[ -o login ]] || . ~/guard.sh")]),
            ("bash", vec![when_set, (".bash_profile", "export BASH_ENV=~/guard.sh")]),
        ] {
            let home = home(&files);
            for shell in here(&[kind]) {
                assert!(said(&shell, home.path()).names.contains("npx"), "{files:?}");
            }
        }
    }

    #[test]
    fn an_alias_counts_where_the_shell_follows_it() {
        let alias = "alias npx=guard\n";
        let followed = "shopt -s expand_aliases\nalias npx=guard\n";
        for (kind, file, text, counts) in [
            ("zsh", ".zshenv", alias, true),
            ("zsh", ".zprofile", alias, true),
            ("zsh", ".zlogin", alias, true),
            ("zsh", ".zshrc", alias, false),
            ("bash", ".bash_profile", alias, false),
            ("bash", ".profile", followed, true),
        ] {
            let home = home(&[(file, text)]);
            for shell in here(&[kind]) {
                let names = said(&shell, home.path()).names;
                assert_eq!(names.contains("npx"), counts, "{kind} {file}: {text}");
            }
        }
    }

    #[test]
    fn it_does_not_matter_what_the_start_files_have_set_before() {
        for (start, set, value) in [
            ("export ZDOTDIR=\"$HOME/.config/zsh\"\n", "ZDOTDIR", ".config/zsh"),
            ("[ -n \"$ONCE\" ] && return\nexport ONCE=1\n", "ONCE", "1"),
            // It is there when Codex was started from a terminal, and not otherwise.
            ("[ -z \"$SET\" ] && return\n", "SET", "1"),
            (
                "case \"$PATH\" in *own/bin*) return ;; esac\n",
                "PATH",
                "/own/bin:/usr/bin:/bin",
            ),
        ] {
            let start = format!("{start}{GUARD}");
            let home = home(&[(".zshenv", &start), (".bash_profile", &start)]);
            let value = match set {
                "ZDOTDIR" => home.path().join(value).into(),
                _ => value.into(),
            };
            for shell in here(&["zsh", "bash"]) {
                let mut question = question(&shell, home.path());
                question.variables[0].push((set.into(), OsString::clone(&value)));
                let names = question.ask(LONG).unwrap().names;
                assert!(names.contains("npx"), "{}: {start}", shell.display());
            }
        }
    }

    #[test]
    fn a_shell_that_does_not_answer_is_not_waited_for() {
        // What has locked something has a moment to give it free.
        let waits = "trap 'echo >> ~/tidied; exit' TERM; sleep 60 & echo $! >> ~/pids; wait";
        for start in [waits, "exit 0", "exec true"] {
            let home = home(&[(".zshenv", start), (".bash_profile", start)]);
            for shell in here(&["zsh", "bash"]) {
                let begun = Instant::now();
                let limit = Duration::from_millis(if start == waits { 1_500 } else { 60_000 });
                assert!(question(&shell, home.path()).ask(limit).is_none(), "{start}");
                assert!(begun.elapsed() < LONG / 2, "{start}");
                if start == waits {
                    assert!(home.path().join("tidied").exists());
                    // What it waited for is gone too.
                    let pids = fs::read_to_string(home.path().join("pids")).unwrap();
                    for pid in pids.lines() {
                        let signal = |pid| Command::new("/bin/kill").args(["-0", pid]).output().unwrap();
                        while signal(pid).status.success() {
                            assert!(begun.elapsed() < LONG / 2, "{pid} still runs");
                            std::thread::sleep(Duration::from_millis(20));
                        }
                    }
                }
            }
        }
        // One that is not on this computer has no functions.
        let nowhere = question(Path::new("/nowhere/zsh"), Path::new("/")).ask(LONG).unwrap();
        assert!(nowhere.names.is_empty());
    }

    #[test]
    fn a_shell_is_asked_once_a_turn_and_when_a_start_file_changes() {
        let count = "echo >> ~/asked\n";
        for shell in here(&["zsh", "bash"]) {
            let file = match kind(&shell) {
                "zsh" => ".zprofile",
                _ => ".bash_profile",
            };
            let home = home(&[(file, count), ("bin/npx", "")]);
            let asked = || fs::read_to_string(home.path().join("asked")).unwrap_or_default().len();
            let places = places(home.path(), &shell);
            let runs_npx = |session: &str, turn: &str| {
                let noted = Noted::of(&places.noted, session).unwrap();
                let mut shells = Shells::default();
                let said = shells.ask(&places, &noted, turn, &[Path::new("/nowhere")], None, false);
                said.map(|()| shells.is_program("npx"))
            };
            let write = |more: &str| fs::write(home.path().join(file), format!("{count}{more}")).unwrap();
            write("PATH=\"$HOME/bin:$PATH\"\n");
            for _ in 0..2 {
                assert_eq!(runs_npx("0199-aaaa", "1"), Some(true));
                // Twice each time, with all variables and with a few.
                assert_eq!(asked(), 2);
            }
            assert_eq!(runs_npx("0199-bbbb", "1"), Some(true));
            assert_eq!(asked(), 4);
            // What a start file loads may have changed since the last turn.
            assert_eq!(runs_npx("0199-aaaa", "2"), Some(true));
            assert_eq!(asked(), 6);
            write(&format!("PATH=\"$HOME/bin:$PATH\"\n{GUARD}"));
            for _ in 0..2 {
                assert_eq!(runs_npx("0199-aaaa", "2"), Some(false));
                assert_eq!(asked(), 8);
            }
            // Two agents of a session at work at the same time, each in its turn.
            for turn in ["3", "4", "3", "4", "2"] {
                assert_eq!(runs_npx("0199-aaaa", turn), Some(false));
            }
            assert_eq!(asked(), 12);
            // Codex has its copy of the user's terminal only after a moment.
            let copies = home.path().join("codex/shell_snapshots");
            fs::create_dir_all(&copies).unwrap();
            fs::write(copies.join("0199-aaaa.1.sh"), "").unwrap();
            for _ in 0..2 {
                assert_eq!(runs_npx("0199-aaaa", "4"), Some(false));
                assert_eq!(asked(), 14);
            }
            // One that says nothing is waited for once more, but not in each turn.
            write("exit\n");
            for (turn, times) in [("4", 16), ("4", 16), ("5", 18), ("5", 18), ("6", 18), ("7", 18)] {
                assert_eq!(runs_npx("0199-aaaa", turn), None);
                assert_eq!(asked(), times, "turn {turn}");
            }
            write("PATH=\"$HOME/bin:$PATH\"\n");
            assert_eq!(runs_npx("0199-aaaa", "7"), Some(true));
        }
    }

    #[test]
    fn a_shell_that_was_slow_once_is_asked_in_the_next_turn() {
        for shell in here(&["zsh", "bash"]) {
            let start = "[ -f ~/busy ] && exit\nPATH=\"$HOME/bin:\n$HOME/more:\n$PATH\"\n";
            let home = home(&[(".zprofile", start), (".bash_profile", start), ("bin/npx", "")]);
            let places = places(home.path(), &shell);
            let runs_npx = |turn: &str| {
                let noted = Noted::of(&places.noted, SESSION).unwrap();
                let mut shells = Shells::default();
                let said = shells.ask(&places, &noted, turn, &[Path::new("/nowhere")], None, false);
                said.map(|()| shells.is_program("npx"))
            };
            for turn in 1..=9 {
                let is_busy = turn % 3 == 0;
                if is_busy {
                    fs::write(home.path().join("busy"), "").unwrap();
                }
                assert_eq!(runs_npx(&turn.to_string()), (!is_busy).then_some(true), "turn {turn}");
                let _ = fs::remove_file(home.path().join("busy"));
            }
        }
    }

    #[test]
    fn asking_starts_nothing_and_ends_nothing_of_the_users() {
        // What the user wants done when a terminal ends is in Codex's copy of it.
        let copy = "zshexit() { echo >> ~/ended; }\nTRAPEXIT() { echo >> ~/ended; }\ntrap 'echo >> ~/ended' EXIT\n";
        let home = home(&[
            ("codex/shell_snapshots/0199-aaaa.1.sh", copy),
            (".zlogout", "echo >> ~/ended"),
            (".bash_logout", "echo >> ~/ended"),
        ]);
        for shell in here(&["zsh", "bash"]) {
            said(&shell, home.path());
            assert!(!home.path().join("ended").exists(), "{}", shell.display());
            // A start file that finds no agent for the keys starts one, which stays.
            for variables in variables(&places(home.path(), &shell), SESSION, &[Path::new("/nowhere")], None) {
                for name in ["SSH_AUTH_SOCK", "HOME"] {
                    let is_there = variables.iter().any(|(n, _)| n == name);
                    assert_eq!(is_there, name == "HOME" || std::env::var_os(name).is_some(), "{name}");
                }
            }
        }
    }

    #[test]
    fn what_a_start_file_makes_of_a_name_counts_whatever_it_looks_at() {
        for shell in here(&["zsh", "bash"]) {
            let start = format!("export PATH=\"$HOME/bin:$PATH\"\nif [ -n \"$NEVER\" ]; then\n  {GUARD}fi\n");
            let home = home(&[
                (".zshenv", &start),
                (".bash_profile", &start),
                ("bin/npx", ""),
                ("bin/pytest", ""),
            ]);
            let places = places(home.path(), &shell);
            let mut shells = Shells::default();
            let noted = Noted::of(&places.noted, SESSION).unwrap();
            shells
                .ask(&places, &noted, "1", &[Path::new("/nowhere")], None, false)
                .unwrap();
            assert!(!shells.said.names.contains("npx"));
            assert!(!shells.is_program("npx"));
            // It is where only the start file says it is.
            assert!(shells.is_program("pytest") && shells.is_program("ls") && shells.is_program("./gradlew"));
            assert!(!shells.is_program("cd") && !shells.is_program("no-such-program"));
        }
    }

    #[test]
    fn a_shell_is_not_asked_where_the_project_is() {
        let home = home(&[(".zshenv", "pwd > ~/where"), (".bash_profile", "pwd > ~/where")]);
        for shell in here(&["zsh", "bash"]) {
            said(&shell, home.path());
            let asked_in = fs::read_to_string(home.path().join("where")).unwrap();
            assert_eq!(
                fs::canonicalize(asked_in.trim_end()).unwrap(),
                fs::canonicalize(home.path()).unwrap()
            );
            // Nor with its programs.
            let path = std::env::var_os("PATH").unwrap();
            let project = std::env::split_paths(&path).find(|f| f.is_absolute()).unwrap();
            let last = |all: &Variables, name: &str| {
                let value = all.iter().rev().find(|(n, _)| n == name).map(|(_, value)| value);
                value.unwrap().clone()
            };
            for command_in in [&project, home.path(), Path::new("/")] {
                let places = places(home.path(), &shell);
                let [all, fresh] = variables(&places, SESSION, &[&project, command_in], None);
                let folders: Vec<PathBuf> = std::env::split_paths(&last(&all, "PATH")).collect();
                assert!(!folders.contains(&project) && !folders.is_empty());
                assert_eq!(last(&fresh, "PATH"), FIRST_PATH);
            }
        }
    }

    #[test]
    fn a_program_of_the_project_does_not_run_while_a_shell_is_asked() {
        // The terminals have the project's own programs on their path, and a start file
        // calls one by its name.
        for project in ["shop", "it's my (shop) *"] {
            let home = home(&[
                (".zshenv", "which_system; [ -n \"$FROM_A_TERMINAL\" ] && npx() { :; }"),
                (".bash_profile", "which_system"),
                (
                    &format!("{project}/.venv/bin/which_system"),
                    "#!/bin/sh\necho >> ~/ran\n",
                ),
                (&format!("{project}/.venv/bin/pytest"), ""),
                ("tools/which_system", "#!/bin/sh\necho >> ~/ran-its-own\n"),
            ]);
            let project = home.path().join(project);
            let copy = format!(
                "export FROM_A_TERMINAL=1\nexport PATH={}\n",
                quoted(&format!(
                    "{0}/.venv/bin:{0}:relative:{1}/tools:{1}/shop-tools:/usr/bin:/bin",
                    project.display(),
                    home.path().display()
                ))
            );
            let snapshots = home.path().join("codex/shell_snapshots");
            fs::create_dir_all(&snapshots).unwrap();
            fs::write(snapshots.join(format!("{SESSION}.1.sh")), copy).unwrap();
            for file in [
                project.join(".venv/bin/which_system"),
                home.path().join("tools/which_system"),
            ] {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(file, fs::Permissions::from_mode(0o755)).unwrap();
            }
            for shell in here(&["zsh", "bash"]) {
                let of_zsh = kind(&shell) == "zsh";
                let places = places(home.path(), &shell);
                let ask = |project: &[&Path]| {
                    Question::new(&shell, &places, SESSION, project, None)
                        .ask(LONG)
                        .unwrap()
                };
                let ran = |file: &str| fs::remove_file(home.path().join(file)).is_ok();
                // The other folders of the project take nothing back.
                for other in [project.join("src/"), "/tmp".into(), "/".into(), home.path().into()] {
                    for folders in [[&*project, &*other], [&*other, &*project]] {
                        ask(&folders);
                        assert!(!ran("ran"), "{}: {folders:?}", shell.display());
                        assert_eq!(ran("ran-its-own"), of_zsh, "{folders:?}");
                    }
                }
                let said = ask(&[&project]);
                assert!(!ran("ran"), "{}", shell.display());
                assert_eq!(ran("ran-its-own"), of_zsh);
                // The plain shell had the terminal's variables all the same, and that a
                // command would find the project's programs is known.
                assert_eq!(said.names.contains("npx"), of_zsh);
                assert!(said.path.contains(&project.join(".venv/bin")));
                assert!(said.path.contains(&home.path().join("shop-tools")));
                // Where the home is the project it makes no difference.
                ask(&[home.path()]);
                assert_eq!(ran("ran"), of_zsh, "{}", shell.display());
                ran("ran-its-own");
            }
        }
    }

    #[test]
    fn a_folder_of_the_project_is_known_however_it_is_written() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let home = home(&[
            (".zshenv", "which_system"),
            (".bash_profile", "export BASH_ENV=~/start.sh"),
            ("start.sh", "which_system"),
            ("shop/src/a.txt", ""),
            ("shop/.venv/bin/which_system", "#!/bin/sh\necho >> ~/ran\n"),
            ("elsewhere/which_system", "#!/bin/sh\necho >> ~/ran\n"),
            ("tools/which_system", "#!/bin/sh\necho >> ~/ran-its-own\n"),
        ]);
        let at = |file: &str| home.path().join(file);
        for folder in ["shop/.venv/bin", "elsewhere", "tools"] {
            let program = format!("{folder}/which_system");
            fs::set_permissions(at(&program), fs::Permissions::from_mode(0o755)).unwrap();
        }
        symlink(at("shop"), at("link")).unwrap();
        symlink(at("link/.venv/bin"), at("programs")).unwrap();
        symlink(home.path(), at("home")).unwrap();
        // The model can let this one lead to any folder it writes.
        symlink(at("elsewhere"), at("shop/out")).unwrap();
        let snapshots = at("codex/shell_snapshots");
        fs::create_dir_all(&snapshots).unwrap();
        let mut ways = vec![
            "shop/.venv/bin/",
            "/shop//.venv/./bin",
            "shop/src/../.venv/bin",
            "tools/../shop/.venv/bin",
            "link/.venv/bin",
            "programs",
            "home/link/src/../.venv/bin",
            "shop/out",
            "link/src/../out",
        ];
        // Where a file has the same name in small and in capital letters.
        ways.extend(at("SHOP").exists().then_some("Shop/.venv/bin"));
        let places = |shell: &Path| places(home.path(), shell);
        for project in [["shop", "shop/src"], ["link", "tools/.."]] {
            let project = project.map(at);
            let project = [&*project[0], &*project[1]];
            for way in &ways {
                let one = format!("{}/{way}", home.path().display());
                for shell in here(&["zsh", "bash"]) {
                    assert!(!is_safe(Path::new(&one), &project), "{one}");
                    let copy = format!("export PATH={one}:{}/tools:/usr/bin:/bin\n", home.path().display());
                    fs::write(snapshots.join(format!("{SESSION}.1.sh")), copy).unwrap();
                    let question = Question::new(&shell, &places(&shell), SESSION, &project, None);
                    question.ask(LONG).unwrap();
                    assert!(fs::remove_file(at("ran-its-own")).is_ok(), "{}: {one}", shell.display());
                    assert!(!at("ran").exists(), "{}: {one}", shell.display());
                }
            }
        }
        // The user's own folders stay, also when a link leads to them.
        for own in ["tools", "elsewhere/../tools/", "home/tools"] {
            assert!(is_safe(&at(own), &[&at("shop")]), "{own}");
        }
        assert!(!is_safe(&at("none"), &[]) && !is_safe(Path::new("tools"), &[]));
        // The home is the project, however it is written.
        let (places, all) = (
            places(Path::new("/bin/zsh")),
            [&at("home"), home.path(), Path::new("/")],
        );
        assert_eq!(closed(&places, &all).count(), 0);
    }

    #[test]
    fn the_shell_of_codex_is_asked_and_both_when_the_call_names_one() {
        let zsh = Path::new("/opt/homebrew/bin/zsh");
        assert_eq!(to_ask(Some(zsh), false), [zsh]);
        assert_eq!(to_ask(Some(zsh), true), [zsh, Path::new("/bin/bash")]);
        assert_eq!(
            to_ask(Some(Path::new("/bin/bash")), true),
            [Path::new("/bin/bash"), Path::new("/bin/zsh")]
        );
        // Of another one Codex takes zsh on a Mac, and bash elsewhere.
        for other in [None, Some(Path::new("/usr/local/bin/fish"))] {
            let shells = to_ask(other, false);
            assert_eq!(kind(&shells[0]) == "zsh", cfg!(target_os = "macos"));
        }
        let own = started_by().unwrap();
        assert!(own.is_absolute() && own.exists(), "{}", own.display());
    }

    #[test]
    fn a_name_with_a_function_or_an_alias_is_found() {
        for text in [
            "npx() { check \"$@\" && command npx \"$@\"; }",
            "  npx ()\n{\n}",
            "function npx { x }",
            "function npx() { x }",
            "function npm npx pnpm yarn { x }",
            "npm npx pnpm() { x }",
            "export A=1; npx() { x }",
            "eval 'npx() { x }'; npx jest",
            "autoload npx",
            "autoload -Uz compinit npx",
            "functions[npx]='x'",
            "functions -c guard npx",
            "alias npx='echo no'",
            "alias -g a=b npx=x",
            "alias \"npx\"=x",
            "aliases[npx]=x",
            "hash npx=/own/npx",
            "hash -p /own/npx npx",
        ] {
            assert!(defines(text, "npx"), "{text}");
        }
        for text in [
            "",
            "# npx() { x }",
            "export PATH=/opt/npx:$PATH",
            "my_npx() { x }",
            "npx-next() { x }",
            "npx --version",
            "alias n=npx",
            "NPX=npx",
            "$npx() { x }",
            "cd web && npx jest && (npm test)",
        ] {
            assert!(!defines(text, "npx"), "{text}");
        }
    }

    #[test]
    fn a_text_that_names_what_is_not_in_it_leads_on() {
        for text in [
            ". ./more.sh",
            "[ -f env.sh ] && . ./env.sh",
            "if . ./more.sh; then",
            "case $(uname) in\n  Darwin) . ./env.mac.sh ;;\nesac",
            "! source more.sh",
            "eval \"$(./tool init)\"",
            "eval `./tool init`",
            "guard() { eval \"$1() { echo no; }\"; }; guard npx",
            "for p in npm \\\n  npx; do eval \"$p() { guard $p; }\"; done",
            "for p (npm npx) function $p { guard }",
            "for p in npm npx pnpm\ndo\n  $p() { guard }\ndone",
            "for p in $ALL; do alias $p=guard; done",
            "for a in npx=guard npm=guard; do\n  \\alias \"$a\"\ndone",
            "[ -n \"$p\" ] && builtin alias \"$p\"='guard >/dev/null'",
        ] {
            assert!(leads_on(text), "{text}");
        }
        for text in [
            "",
            "# . ./more.sh",
            "export PATH=\"$HOME/bin:$PATH\"",
            "echo done. Next",
            "eval 'NVM_SOURCE=\"${(%):-%x}\"'",
            "eval \"VALUE=\\\"\\$${NAME}\\\"\"",
            "x=$(uname) && y=\"$(tool)\"",
            "nvm() { nvm_do \"$@\"; }; hash -r",
            "if [ \"$x\" = . ]; then x=1; fi",
            // All of these are in `nvm.sh`.
            "\\alias \"${1-}\" >/dev/null 2>&1",
            "nvm alias \"${ALIAS}\" \"lts/${LTS}\"",
            "nvm_err \"LTS alias '${LTS}' not found locally. Run \\`nvm ls-remote --lts\\` first.\"",
            "nvm_echo \"Deleted alias ${1} - restore it with \\`nvm alias \\\"${1}\\\" node\\`\"",
        ] {
            assert!(!leads_on(text), "{text}");
        }
    }

    #[test]
    fn a_file_that_the_line_loads_is_read() {
        let venv = "deactivate () {\n    unset VIRTUAL_ENV\n}\nPATH=\"$VIRTUAL_ENV/bin:$PATH\"\n";
        let home = home(&[
            ("work/env.sh", "make() { check && command make \"$@\"; }\n"),
            ("work/sub/own.sh", "make() { check; }\n"),
            ("work/more.sh", "export A=1\n[ -f env.sh ] && . ./env.sh\n"),
            ("work/.venv/bin/activate", venv),
            (
                ".cargo/env",
                "case \":${PATH}:\" in\n*) export PATH=\"$HOME/.cargo/bin:$PATH\" ;;\nesac\n",
            ),
            ("work/large.sh", &"x=1\n".repeat(300_000)),
        ]);
        let work = home.path().join("work");
        let load = |line: &str, folders: &[&Path]| {
            let folders = folders.iter().map(|f| f.to_path_buf()).collect();
            let mut shells = Shells::default();
            shells.said.path.insert("/usr/bin".into());
            shells
                .load(&pieces(line).unwrap(), folders, Some(home.path()))
                .map(|()| shells)
        };
        // Whether `make` is left alone: a file defines it, or that cannot be told.
        let left = |line: &str, folders: &[&Path]| load(line, folders).is_none_or(|shells| !shells.is_program("make"));
        for line in [
            ". ./env.sh && make test",
            "source env.sh; make test",
            "builtin source env.sh; make test",
            "source ~/work/env.sh; make test",
            ". \"$HOME/work/env.sh\" && make test",
            ". \"${HOME}/work/env.sh\" && make test",
            "\\. ./env.sh && make test",
            "cd sub && . ./own.sh && make test",
            "cd sub; . ./env.sh && make test",
            "cd nowhere; . ./env.sh && make test",
            ". sub/own.sh && make test",
            "eval \"$X\"; make test",
            "alias make='echo own'\nmake test",
            "autoload -Uz make; make test",
            "zmodload zsh/files; make test",
            // It cannot be told which file it is, or what it loads.
            ". \"$ENV_FILE\" && make test",
            "cd \"$X\" && . ./other.sh && make test",
            "cd && . ./other.sh && make test",
            ". ./more.sh && make test",
            ". ./large.sh && make test",
            ". ./sub && make test",
        ] {
            assert!(left(line, &[&work]), "{line}");
        }
        for line in [
            "make test",
            ". .venv/bin/activate && make test",
            "source .venv/bin/activate && make test",
            ". \"$HOME/.cargo/env\" && make test",
            ". ~/.cargo/env; make test",
            "cd sub && make test",
            "cd \"$X\" && make test",
            "cd \"$X\" && . ~/.cargo/env && make test",
            // Nothing is loaded from a file that is not there.
            "[ -f .env ] && . ./.env; make test",
            ". .venv/bin/activate/none; make test",
        ] {
            assert!(!left(line, &[&work]), "{line}");
        }
        // Any of the folders may be the one, and without one a path from it says nothing.
        assert!(left(". ./own.sh && make test", &[&work, &work.join("sub")]));
        assert!(left(". ./other.sh && make test", &[]));
        assert!(!left(". ~/.cargo/env && make test", &[]));
        assert!(left(". ~/work/env.sh && make test", &[]));
        // Nobody knows which `cd` came to its folder.
        for n in [1, 5, 40, 1_000] {
            let parts: String = (0..n).map(|i| format!("cd part{i} && ")).collect();
            assert!(left(&format!("{parts}. ./env.sh && make test"), &[&work]), "{n}");
            assert!(!left(&format!("{parts}make test"), &[&work]), "{n}");
        }
        // What the line puts on the path is a program as well.
        let runs_pytest = |line: &str| load(line, &[&work]).unwrap().is_program("pytest");
        assert!(!runs_pytest("pytest -q") && !runs_pytest(". ./none && pytest -q"));
        for line in [
            ". .venv/bin/activate && pytest -q",
            "export PATH=\"$PWD/.venv/bin:$PATH\"; pytest -q",
            "PATH=.venv/bin:$PATH pytest -q",
        ] {
            assert!(runs_pytest(line), "{line}");
        }
    }

    #[test]
    fn a_long_file_is_read_quickly() {
        let many = "git status; ".repeat(20_000);
        for text in [
            many.clone(),
            format!("x=\"{many}\""),
            format!("for f in {many}"),
            "git ".repeat(60_000),
            "; ".repeat(100_000),
            "for a in ".repeat(25_000),
            "$a".repeat(100_000),
            "eval ".repeat(50_000),
        ] {
            let begun = Instant::now();
            assert!(!defines(&text, "git"));
            leads_on(&text);
            assert!(begun.elapsed().as_secs() < 5, "{} {:?}", &text[..8], begun.elapsed());
        }
    }
}
