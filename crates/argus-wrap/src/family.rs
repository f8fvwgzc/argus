//! Which commands have an output that can be shortened, and how each is read.
//!
//! The hook wraps a command only when it has a [`Family`] here, and the filter
//! is picked by it, so the two never disagree.

use argus_proxy::command::{normalise, purpose, Normalised, Purpose, Rtk, SearchArgs};
use argus_proxy::long::names_secret;
use argus_proxy::{noise, wrapped};

/// The kind of output a command prints, as far as its words say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Family {
    /// A test, lint, type-check or build run: the tool, as `argus_filter` names it.
    Check(String),
    /// A script runner (`npm test`, `make lint`): the output says what ran.
    Runner,
    /// `git log` in its long form.
    GitLog,
    /// `git status`.
    GitStatus,
    /// `git diff`, `git show`, `git log -p`, also with `--stat`.
    Patch,
    /// Matching lines of `rg`, `grep`, `git grep`, `ag`.
    Search(SearchArgs),
    /// `ls` with columns, or recursive. `dates`: the order or the options are about time.
    Listing { dates: bool },
    /// One path per line.
    Paths,
    /// `tree`.
    Tree,
    /// `ps`. `sorted`: the options say in which order.
    Processes { sorted: bool },
    /// The log of a container, a pod or a service.
    Logs,
    /// `gh run view --log`: every line with its job, its step and its time.
    RunLog,
    /// One JSON value.
    Json,
    /// A lock file read whole.
    Lockfile(String),
    /// Installs, transfers and builds that mostly print progress.
    Progress,
}

impl Family {
    /// Its command talks to something outside this folder: a server, a
    /// daemon's socket. In a sandbox such a command often has to be allowed first.
    pub fn network(&self, words: &[String]) -> bool {
        matches!(self, Family::Logs | Family::RunLog)
            || words.iter().take(3).any(|w| {
                matches!(
                    basename(w),
                    "docker" | "podman" | "kubectl" | "oc" | "gh" | "curl" | "wget" | "aws" | "gcloud" | "az" | "brew"
                )
            })
            || (matches!(self, Family::Progress) && !words.iter().any(|w| matches!(basename(w), "make" | "pre-commit")))
    }
}

/// Lock files whose content reads as a list of packages.
const LOCK_FILES: [&str; 5] = [
    "Cargo.lock",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "yarn.lock",
];

/// Script runners whose targets have names a project chose.
const RUNNERS: [&str; 8] = ["npm", "pnpm", "yarn", "bun", "make", "gmake", "just", "task"];

/// Tools without a parser of their own whose runs may print one that has, or
/// whose failures are worth finding in a long output.
const OTHER_RUNS: [(&str, &[&str]); 9] = [
    ("dotnet", &["test", "build"]),
    ("swift", &["test", "build"]),
    ("bazel", &["test", "build"]),
    ("tox", &[]),
    ("nox", &[]),
    ("rspec", &[]),
    ("phpunit", &[]),
    ("ctest", &[]),
    ("ninja", &[]),
];

/// Words in the name of a target that say it ends by itself: tests, checks,
/// builds. A name with none of them may be a server that never ends.
const ENDS: [&str; 14] = [
    "test", "spec", "lint", "check", "type", "build", "compile", "verify", "validate", "ci", "format", "fmt",
    "coverage", "e2e",
];

/// Words in the name of a target that say it does not end by itself.
const STAYS: [&str; 7] = ["dev", "start", "serve", "watch", "preview", "storybook", "studio"];

/// The last part of a path.
pub fn basename(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

/// A word as a shell takes it literally.
pub fn quoted(word: &str) -> String {
    let plain = !word.is_empty()
        && word.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-' | '=' | ':' | ',' | '@' | '+' | '%')
        });
    if plain {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

/// The words of one command as a line that reads back as those words.
pub fn line(words: &[String]) -> String {
    // The `NAME=value` words of `env A=b cmd` stay unquoted, or they would not
    // read as assignments; `quoted` leaves `=` plain, so only odd values are.
    words.iter().map(|w| quoted(w)).collect::<Vec<_>>().join(" ")
}

/// It prints until it is stopped, or waits for someone to answer.
fn never_ends(n: &Normalised) -> bool {
    let is = |names: &[&str]| names.contains(&n.program.as_str());
    let watches_with_w = is(&["kubectl", "oc", "tsc"]) || n.args.iter().any(|a| basename(a) == "tsc");
    let watches = n.args.iter().any(|a| match a.as_str() {
        "--watch" | "--watchAll" | "--watch-all" | "--follow" | "--interactive" | "--ui" | "--looponfail" => true,
        "-w" => watches_with_w,
        _ => false,
    });
    // `-f` follows a log; before `logs`, compose reads a file's name with it.
    let of_logs: &[String] = if is(&["journalctl"]) {
        &n.args
    } else if is(&["docker", "podman", "kubectl", "oc"]) {
        let at = n.args.iter().position(|a| a == "logs").unwrap_or(n.args.len());
        &n.args[at..]
    } else {
        &[]
    };
    watches || has(of_logs, &['f'], &[])
}

/// The words of `args` that are not options.
fn plain(args: &[String]) -> impl Iterator<Item = &str> {
    args.iter().map(String::as_str).filter(|a| !a.starts_with('-'))
}

/// The target a script runner is asked for ends by itself.
fn ends(target: &str) -> bool {
    let name = target.to_ascii_lowercase();
    let parts = || name.split(|c: char| !c.is_ascii_alphanumeric());
    !parts().any(|p| STAYS.contains(&p)) && ENDS.iter().any(|w| name.contains(w))
}

fn runner(n: &Normalised) -> bool {
    let words: Vec<&str> = plain(&n.args).collect();
    let targets: &[&str] = match n.program.as_str() {
        "npm" | "pnpm" | "yarn" | "bun" => match words.as_slice() {
            ["run" | "run-script", rest @ ..] => &rest[..rest.len().min(1)],
            ["test" | "t", ..] => return true,
            // `yarn lint`, `pnpm build`: the script's name alone.
            [_, ..] if matches!(n.program.as_str(), "yarn" | "pnpm") => &words[..1],
            _ => return false,
        },
        _ => &words[..],
    };
    !targets.is_empty() && targets.iter().all(|t| t.contains('=') || ends(t))
}

/// `-l`, `-la`, `-R` and the like among `ls`'s short options, or one of `long`.
fn has(args: &[String], letters: &[char], long: &[&str]) -> bool {
    args.iter().any(|a| {
        (a.starts_with('-') && !a.starts_with("--") && a[1..].contains(letters))
            || long.iter().any(|l| a == l || a.starts_with(&format!("{l}=")))
    })
}

/// Gradle and Maven run anything a build defines, servers too (`bootRun`,
/// `spring-boot:run`): only goals that end by themselves count as a check.
fn goals_end(n: &Normalised) -> bool {
    const GOALS: [&str; 7] = [
        "clean",
        "assemble",
        "package",
        "install",
        "classes",
        "jar",
        "dependencies",
    ];
    let words: Vec<&str> = plain(&n.args).collect();
    let names = || words.iter().map(|w| w.rsplit(':').next().unwrap_or(w));
    !words.is_empty() && names().all(|w| GOALS.contains(&w) || ends(w))
}

/// Whether a patch is asked for by words: its hunks then have other lines than
/// they say, and none that can be read as added or removed.
fn by_words(n: &Normalised) -> bool {
    let asks = |a: &String| a.starts_with("--word-diff") || a.starts_with("--color-words");
    n.program == "git" && n.args.iter().any(asks)
}

fn git(n: &Normalised) -> Option<Family> {
    match n.sub.as_deref()? {
        "log" => {
            // These print patches, as `-p` does. Before `log` they mean something else.
            let mut after = n.args.iter().skip_while(|a| *a != "log").skip(1);
            let patches = after.any(|a| {
                matches!(a.as_str(), "-c" | "--cc" | "--dd" | "--remerge-diff" | "--unified")
                    || ["-L", "-U", "--unified="].iter().any(|o| a.starts_with(o))
            });
            // A format of the caller's own is short already; a graph is drawn in columns.
            let own = n.args.iter().any(|a| {
                a.starts_with("--format") || a.starts_with("--pretty") || matches!(a.as_str(), "--oneline" | "--graph")
            });
            match (patches, own) {
                (true, _) => Some(Family::Patch),
                (false, true) => None,
                (false, false) => Some(Family::GitLog),
            }
        }
        "status" => Some(Family::GitStatus),
        "push" | "pull" | "fetch" | "clone" => Some(Family::Progress),
        _ => None,
    }
}

fn other(n: &Normalised) -> Option<Family> {
    let args = &n.args;
    let sub = n.sub.as_deref().unwrap_or("");
    let second = plain(args).nth(1).unwrap_or("");
    match n.program.as_str() {
        "git" => git(n),
        "ls" => has(args, &['l', 'R'], &["--recursive"]).then(|| Family::Listing {
            dates: has(
                args,
                &['t', 'c', 'u', 'T'],
                &["--sort", "--time", "--full-time", "--time-style"],
            ),
        }),
        "tree" => (!has(args, &['J', 'X', 'H'], &["--fromfile"])).then_some(Family::Tree),
        "ps" => {
            // Columns the caller chose, also without a dash: `ps axo pid,rss,command`.
            let bare = args.first().filter(|a| !a.starts_with('-')).map_or("", String::as_str);
            let own = has(args, &['o', 'O'], &["--format"]) || bare.contains(['o', 'O']);
            let sorted = has(args, &['m', 'r'], &["--sort"]) || bare.contains(['m', 'r', 'k']);
            (!own).then_some(Family::Processes { sorted })
        }
        "docker" | "podman" if sub == "logs" || (sub == "compose" && args.iter().any(|a| a == "logs")) => {
            Some(Family::Logs)
        }
        "kubectl" | "oc" if sub == "logs" => Some(Family::Logs),
        "journalctl" => Some(Family::Logs),
        "gh" if sub == "run" && second == "view" && args.iter().any(|a| a.starts_with("--log")) => Some(Family::RunLog),
        program if RUNNERS.contains(&program) && runner(n) => Some(Family::Runner),
        program
            if OTHER_RUNS
                .iter()
                .any(|(p, subs)| *p == program && (subs.is_empty() || subs.contains(&sub))) =>
        {
            Some(Family::Runner)
        }
        // What `make` runs without a name that says it ends is not known.
        "make" => None,
        _ => noise::entry(n).map(|_| Family::Progress),
    }
}

/// The family of a command, from its program and arguments. `None` when its
/// output is one Argus leaves as it is, or when it may not end by itself, asks
/// for its output whole, looks into the file with a whole one, or prints secrets.
pub fn family(words: &[String]) -> Option<Family> {
    if words
        .iter()
        .any(|word| wrapped::names_kept(word) || wrapped::names_long(word))
    {
        return None;
    }
    let text = line(words);
    let n = normalise(&text)?;
    if !n.single || n.raw || n.rtk != Rtk::No || !n.stages.is_empty() || never_ends(&n) || by_words(&n) {
        return None;
    }
    let found = match purpose(&text) {
        Purpose::Check { tool, detail: false } => {
            if matches!(tool.as_str(), "mvn" | "mvnw" | "gradle" | "gradlew") && !goals_end(&n) {
                return None;
            }
            Family::Check(tool)
        }
        Purpose::Search(args) => Family::Search(args),
        Purpose::Paths => Family::Paths,
        Purpose::Json => Family::Json,
        Purpose::Diff => Family::Patch,
        Purpose::ReadWhole { path, numbered: false } if LOCK_FILES.contains(&basename(&path)) => Family::Lockfile(path),
        Purpose::Other => other(&n)?,
        // File reads are what the model edits against: they stay whole. The
        // program's own prints were asked for, or RTK has been here.
        _ => return None,
    };
    let from_outside = matches!(found, Family::Json | Family::Logs | Family::RunLog | Family::Progress);
    (!(from_outside && words.iter().any(|word| names_secret(word)))).then_some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(command: &str) -> Option<Family> {
        let words: Vec<String> = argus_proxy::command::pieces(command)?.first()?.words.clone();
        family(&words)
    }

    #[test]
    fn commands_with_a_filter_have_a_family() {
        let check = |tool: &str| Some(Family::Check(tool.to_string()));
        for (command, want) in [
            ("cargo test -p a", check("cargo")),
            ("timeout 600 cargo clippy --all-targets", check("cargo")),
            ("npx tsc --noEmit", check("tsc")),
            ("python3 -m pytest -q tests", check("pytest")),
            ("go test ./...", check("go")),
            ("./gradlew clean :app:test", check("gradlew")),
            ("mvn -q verify", check("mvn")),
            ("npm test", Some(Family::Runner)),
            ("npm run lint", Some(Family::Runner)),
            ("pnpm build", Some(Family::Runner)),
            ("make check", Some(Family::Runner)),
            ("just test-all", Some(Family::Runner)),
            ("git log -20", Some(Family::GitLog)),
            ("git -C sub log --stat -5", Some(Family::GitLog)),
            ("git log -p -2", Some(Family::Patch)),
            ("git log -L 1,12:deploy.yml -6", Some(Family::Patch)),
            ("git log --cc -3", Some(Family::Patch)),
            ("git log -U1 -3", Some(Family::Patch)),
            ("git -c core.pager=cat log -5", Some(Family::GitLog)),
            ("git status", Some(Family::GitStatus)),
            ("git status --short", Some(Family::GitStatus)),
            ("git diff HEAD~3", Some(Family::Patch)),
            ("git show --stat HEAD", Some(Family::Patch)),
            ("ls -la src", Some(Family::Listing { dates: false })),
            ("ls -lt", Some(Family::Listing { dates: true })),
            ("ls -R", Some(Family::Listing { dates: false })),
            ("find . -name '*.rs'", Some(Family::Paths)),
            ("rg --files", Some(Family::Paths)),
            ("tree -L 3", Some(Family::Tree)),
            ("ps aux", Some(Family::Processes { sorted: false })),
            ("ps aux --sort=-%mem", Some(Family::Processes { sorted: true })),
            ("ps -A -m", Some(Family::Processes { sorted: true })),
            ("docker logs --tail 500 web", Some(Family::Logs)),
            ("docker compose -f dev.yml logs web", Some(Family::Logs)),
            ("gh run view 12 --log-failed", Some(Family::RunLog)),
            ("gh api repos/o/r/pulls", Some(Family::Json)),
            ("cat Cargo.lock", Some(Family::Lockfile("Cargo.lock".into()))),
            ("npm ci", Some(Family::Progress)),
            ("git push origin main", Some(Family::Progress)),
        ] {
            assert_eq!(of(command), want, "{command}");
        }
        assert!(matches!(of("rg -n 'fn main' src"), Some(Family::Search(_))));
        assert!(matches!(of("grep -rn unwrap crates"), Some(Family::Search(_))));
    }

    #[test]
    fn what_never_ends_or_is_read_for_editing_is_left_alone() {
        for command in [
            // Servers and watchers.
            "npm run dev",
            "npm start",
            "pnpm dev",
            "yarn start",
            "bun run dev",
            "make serve",
            "make",
            "npm run test:watch",
            "npx tsc --watch",
            "npx jest --watchAll",
            "docker logs -f web",
            "docker compose logs -f web",
            "kubectl logs -f pod/x",
            "journalctl -fu nginx",
            "cargo run",
            "cargo watch -x test",
            "./gradlew bootRun",
            "mvn spring-boot:run",
            "pnpm exec tsc -w",
            // File reads.
            "cat src/lib.rs",
            "sed -n '1,200p' src/lib.rs",
            "head -50 README.md",
            "nl -ba src/lib.rs",
            // The caller's own short forms.
            "git log --oneline -20",
            "git log --graph -5",
            "git log --format=%H",
            // A patch by words.
            "git diff --word-diff",
            "git show --word-diff=plain HEAD",
            "git log -p --color-words=. -3",
            "ls",
            "ls src",
            "ps -axo pid,rss,command",
            "ps axo pid,rss,command",
            // The program's own prints were asked for.
            "cargo test -- --nocapture",
            // Condensed already, or asked for whole.
            "rtk git status",
            "rtk proxy git log",
            // Secrets.
            "gh auth status --show-token",
            "aws secretsmanager get-secret-value --secret-id x",
            "kubectl get secret db -o json",
            "curl -H 'Authorization: Bearer x' https://example.com",
            // The whole output of a shortened one.
            "rg -n error /tmp/argus-501/3f2a9c1b04.txt",
            "grep -n error /tmp/argus-501/long-3f2a9c1b04.txt",
            // Not known.
            "node build.js",
            "echo hello",
            "env",
        ] {
            assert_eq!(of(command), None, "{command}");
        }
    }

    #[test]
    fn a_line_reads_back_as_its_words() {
        let words: Vec<String> = ["rg", "-n", "it's a \"b\" $x", "src/a b", "--glob=*.rs", ""]
            .map(String::from)
            .to_vec();
        let line = line(&words);
        assert_eq!(argus_proxy::command::pieces(&line).unwrap()[0].words, words, "{line}");
    }
}
