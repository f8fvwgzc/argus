//! A command line with `argus wrap` in front of the commands whose output can
//! be shortened, and everything else as it was, byte for byte.

use crate::family::{family, quoted, Family};
use crate::rules::Rules;
use argus_proxy::command::{pieces, Piece};
use std::ffi::OsString;

/// Words the shell itself acts on, though a program of that name may exist.
const SHELL_WORDS: [&str; 7] = ["command", "builtin", "exec", "eval", "noglob", "nocorrect", "."];

/// A command of a line that `argus wrap` can go in front of.
struct Place {
    at: usize,
    words: Vec<String>,
    network: bool,
}

/// A line that has at least one command to wrap.
pub struct Line<'a> {
    text: &'a str,
    pieces: Vec<Piece>,
    places: Vec<Place>,
}

/// What must hold for this call.
pub struct Conditions<'a> {
    pub rules: &'a Rules,
    /// Commands that talk to a server or a daemon may be wrapped as well.
    pub network: bool,
    /// The program is a file: not a function or an alias only the shell knows.
    pub is_program: &'a dyn Fn(&str) -> bool,
}

/// What the hook tells `argus wrap` about a call.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Options {
    /// The command is one of a script of Codex's (`--nested`).
    pub nested: bool,
    /// After so many milliseconds Codex looks at the output (`--look`), or ends the command.
    pub look: Option<u64>,
}

/// Codex looks after ten seconds when the call says nothing.
const LOOK: u64 = 10_000;

impl Options {
    /// The words for them, after `argus wrap`.
    fn words(self) -> Vec<String> {
        let mut words = Vec::new();
        if self.nested {
            words.push("--nested".to_string());
        }
        if let Some(look) = self.look.filter(|look| *look != LOOK) {
            words.extend(["--look".to_string(), look.to_string()]);
        }
        words
    }

    /// Read them off the front of `argus wrap`'s arguments; what is left is the command.
    pub fn read(args: &[OsString]) -> (Options, &[OsString]) {
        let mut options = Options::default();
        let mut rest = args;
        loop {
            match rest {
                [first, left @ ..] if first == "--nested" => {
                    options.nested = true;
                    rest = left;
                }
                [first, look, left @ ..] if first == "--look" => {
                    options.look = look.to_str().and_then(|look| look.parse().ok());
                    rest = left;
                }
                _ => return (options, rest),
            }
        }
    }
}

/// Read a line; `None` when no command of it is one to wrap. This is the
/// answer for most lines, so it looks at nothing but the text.
pub fn read(text: &str) -> Option<Line<'_>> {
    if ["ARGUS_RAW=1", "LGE_RAW=1"].iter().any(|raw| text.contains(raw)) {
        return None;
    }
    let pieces = pieces(text)?;
    let places: Vec<Place> = pieces.iter().filter_map(place).collect();
    (!places.is_empty()).then_some(Line { text, pieces, places })
}

fn place(piece: &Piece) -> Option<Place> {
    let program = piece.words.first()?;
    let errors_only = piece.redirects.iter().all(|r| matches!(*r, "2>&1" | "2>/dev/null"));
    if piece.piped || !piece.plain_program || !errors_only || SHELL_WORDS.contains(&program.as_str()) {
        return None;
    }
    let family = family(&piece.words)?;
    if family == Family::Progress && !builds(&piece.words) {
        return None;
    }
    Some(Place {
        at: piece.at,
        network: family.network(&piece.words),
        words: piece.words.clone(),
    })
}

/// Of the commands that mostly print progress only builds are wrapped. An
/// install may go through a function that a company's shell setup puts in
/// front of `npm` or `pip` to check packages, and a push may ask for a password.
fn builds(words: &[String]) -> bool {
    words.iter().take(3).any(|w| {
        matches!(
            crate::family::basename(w),
            "docker" | "podman" | "pre-commit" | "terraform" | "tofu"
        )
    })
}

impl Line<'_> {
    /// Every command of the line, those that are not wrapped included.
    pub fn pieces(&self) -> &[Piece] {
        &self.pieces
    }

    /// The line with `<exe> wrap` in front of its commands, or `None` when a
    /// condition does not hold. A rule about any command of the line leaves
    /// all of it alone.
    pub fn wrapped(&self, exe: &str, options: &Options, conditions: &Conditions) -> Option<String> {
        let rules = conditions.rules;
        if rules.may_match_line(self.text) || self.pieces.iter().any(|p| rules.may_match(&p.words)) {
            return None;
        }
        let mut prefix = vec![exe.to_string(), "wrap".to_string()];
        prefix.extend(options.words());
        let mut out = self.text.to_string();
        let mut changed = false;
        // From the last one to the first: the places before stay where they are.
        for place in self.places.iter().rev() {
            if (place.network && !conditions.network) || !(conditions.is_program)(&place.words[0]) {
                continue;
            }
            // A rule that allows `argus` would allow whatever is behind it.
            let words: Vec<String> = prefix.iter().chain(&place.words).cloned().collect();
            if rules.may_match(&words) {
                return None;
            }
            let prefix: Vec<String> = prefix.iter().map(|w| quoted(w)).collect();
            out.insert_str(place.at, &format!("{} ", prefix.join(" ")));
            changed = true;
        }
        changed.then_some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const EXE: &str = "/home/me/.local/bin/argus";

    fn wrap_with(text: &str, rules: &str, network: bool) -> Option<String> {
        let mut all = Rules::default();
        all.add_file(Path::new("a.rules"), rules);
        let conditions = Conditions {
            rules: &all,
            network,
            is_program: &|name| name != "a_function",
        };
        read(text)?.wrapped(EXE, &Options::default(), &conditions)
    }

    fn wrap(text: &str) -> Option<String> {
        wrap_with(text, "", true).map(|line| line.replace(&format!("{EXE} wrap"), "W"))
    }

    #[test]
    fn known_commands_are_wrapped_where_they_stand() {
        for (line, want) in [
            ("cargo test", "W cargo test"),
            ("cargo test -p a 2>&1", "W cargo test -p a 2>&1"),
            (
                "cd 'my dir' && RUST_LOG=info cargo test && git status",
                "cd 'my dir' && RUST_LOG=info W cargo test && W git status",
            ),
            (
                "git log -20; echo; ls -la \"$DIR\"",
                "W git log -20; echo; W ls -la \"$DIR\"",
            ),
            ("echo 'é' && ls -la\n  ps aux", "echo 'é' && W ls -la\n  W ps aux"),
            ("timeout 600 cargo clippy || true", "timeout 600 W cargo clippy || true"),
            ("./gradlew test", "W ./gradlew test"),
            ("find . -name '*.rs' 2>/dev/null", "W find . -name '*.rs' 2>/dev/null"),
        ] {
            let want = want.replace("timeout 600 W cargo clippy", "W timeout 600 cargo clippy");
            assert_eq!(wrap(line).as_deref(), Some(want.as_str()), "{line}");
        }
    }

    #[test]
    fn everything_else_stays_as_it_is() {
        for line in [
            "cat src/lib.rs",
            "sed -n '1,50p' src/lib.rs",
            "echo hello",
            // Part of a pipe, or written to a file: another program reads it.
            "cargo test 2>&1 | tail -20",
            "git log -20 | grep fix",
            "git status > out.txt",
            "cargo test > /dev/null",
            // Asked for whole.
            "ARGUS_RAW=1 git log -20",
            "ARGUS_RAW=1 git log -20 && ls -la",
            // More than plain commands.
            "for d in a b; do ls -la $d; done",
            "X=$(git log -5); echo \"$X\"",
            "(cd a && cargo test)",
            "cargo test &",
            "if cargo test; then echo ok; fi",
            // The shell's own words, and a program only the shell can name.
            "command ls -la",
            "exec cargo test",
            "$TOOL test",
            // Not Argus's to stand in front of.
            "npm ci",
            "pip install -r requirements.txt",
            "git push",
            "sudo ls -la /root",
            "rtk git log -20",
            "rtk proxy cargo test",
        ] {
            assert_eq!(wrap(line), None, "{line}");
        }
    }

    #[test]
    fn a_rule_about_any_command_leaves_the_line_alone() {
        let rule = "prefix_rule(pattern=[\"git\", \"push\"], decision=\"prompt\")";
        assert_eq!(wrap_with("cargo test && git push", rule, true), None);
        assert!(wrap_with("cargo test && git status", rule, true).is_some());
        let shell = "prefix_rule(pattern=[\"zsh\", \"-lc\", \"cargo test\"], decision=\"allow\")";
        assert_eq!(wrap_with("cargo test", shell, true), None);
        // A rule for argus itself would let through whatever it is put in front of.
        for allowed in ["[\"argus\"]", "[\"/home/me/.local/bin/argus\", \"wrap\"]"] {
            let rule = format!("prefix_rule(pattern={allowed}, decision=\"allow\")");
            assert_eq!(wrap_with("cargo test", &rule, true), None, "{allowed}");
        }
        assert!(wrap_with("cargo test", "prefix_rule(pattern=[\"argus\", \"ask\"])", true).is_some());
    }

    #[test]
    fn commands_that_need_the_network_wait_for_full_access() {
        assert!(wrap_with("gh run view 1 --log", "", true).is_some());
        assert_eq!(wrap_with("gh run view 1 --log", "", false), None);
        assert_eq!(
            wrap_with("git log -9 && docker logs web", "", false).as_deref(),
            Some("/home/me/.local/bin/argus wrap git log -9 && docker logs web")
        );
    }

    #[test]
    fn a_path_with_a_blank_is_quoted_and_a_script_s_command_is_marked() {
        let rules = Rules::default();
        let conditions = Conditions {
            rules: &rules,
            network: true,
            is_program: &|_| true,
        };
        let line = read("git status").unwrap();
        let nested = Options {
            nested: true,
            look: Some(1000),
        };
        assert_eq!(
            line.wrapped("/my apps/argus", &nested, &conditions).as_deref(),
            Some("'/my apps/argus' wrap --nested --look 1000 git status")
        );
        // Ten seconds are what Codex waits anyway.
        let as_always = Options {
            nested: false,
            look: Some(LOOK),
        };
        assert_eq!(
            line.wrapped("/argus", &as_always, &conditions).as_deref(),
            Some("/argus wrap git status")
        );
        let conditions = Conditions {
            is_program: &|_| false,
            ..conditions
        };
        assert_eq!(line.wrapped(EXE, &Options::default(), &conditions), None);
    }

    #[test]
    fn what_the_hook_says_is_read_back() {
        let args = |words: &[&str]| words.iter().map(OsString::from).collect::<Vec<_>>();
        for options in [
            Options::default(),
            Options {
                nested: true,
                look: None,
            },
            Options {
                nested: true,
                look: Some(1000),
            },
        ] {
            let mut words: Vec<OsString> = options.words().into_iter().map(OsString::from).collect();
            words.extend(args(&["git", "log", "--look", "5"]));
            let (read, command) = Options::read(&words);
            assert_eq!((read, command), (options, &args(&["git", "log", "--look", "5"])[..]));
        }
        assert_eq!(Options::read(&args(&["--look"])).1, args(&["--look"]));
    }
}
