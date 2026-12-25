//! A command as a person reads it: without what Codex and Argus put around it.
//! It can be what the user says yes to, so only their very own programs are left
//! out. Any other that stands in front stays, whatever its name is.

use std::ffi::OsString;
use std::path::PathBuf;

/// Where the system and its package managers keep the shells Codex takes.
const SHELL_DIRS: [&str; 4] = ["/bin/", "/usr/bin/", "/opt/homebrew/bin/", "/usr/local/bin/"];
const SHELLS: [&str; 5] = ["sh", "bash", "zsh", "fish", "dash"];

/// The programs that may stand in front of a command without being shown.
#[derive(Debug, Default)]
pub struct Own {
    /// `/…/argus wrap `, as Argus's hook writes it: with its real path.
    wrapper: Option<String>,
    /// The user's shell.
    shell: Option<String>,
}

impl Own {
    /// Those of this program, when it is the one whose hook wraps commands.
    pub fn of_this_program() -> Own {
        Own::new(std::env::current_exe().ok(), std::env::var_os("SHELL"))
    }

    pub fn new(argus: Option<PathBuf>, shell: Option<OsString>) -> Own {
        let argus = argus.map(|path| path.canonicalize().unwrap_or(path));
        let argus = argus.filter(|path| path.is_absolute());
        let shell = shell.and_then(|shell| shell.into_string().ok());
        Own {
            wrapper: argus.and_then(|path| Some(format!("{} wrap ", quoted(path.to_str()?)))),
            shell: shell.filter(|shell| shell.starts_with('/')),
        }
    }

    /// The command as the model wrote it. Codex runs each in the user's shell, and
    /// Argus's hook puts `argus wrap` in front of some.
    pub fn line(&self, command: &str) -> String {
        let words = shell_words(command).unwrap_or_default();
        match words.as_slice() {
            [shell, option, line] if self.is_shell(shell) && matches!(option.as_str(), "-lc" | "-c") => {
                self.unwrapped(line)
            }
            _ => self.unwrapped(command),
        }
    }

    fn is_shell(&self, program: &str) -> bool {
        let names = SHELL_DIRS.iter().filter_map(|dir| program.strip_prefix(dir));
        names.into_iter().any(|name| SHELLS.contains(&name)) || self.shell.as_deref() == Some(program)
    }

    /// `line` without the wrapper where a command begins with it. Anywhere else it
    /// is a word like others, such as a file to delete.
    fn unwrapped(&self, line: &str) -> String {
        let Some(wrapper) = self.wrapper.as_deref().filter(|wrapper| line.contains(wrapper)) else {
            return line.to_string();
        };
        // What is not read here is shown as it is.
        if ["<<", "$'", "`", "=("].iter().any(|odd| line.contains(odd)) {
            return line.to_string();
        }
        let mut kept = String::with_capacity(line.len());
        let mut rest = line;
        let mut quote = None;
        let mut begins = true;
        let mut before = ' ';
        while let Some(c) = rest.chars().next() {
            if begins && quote.is_none() {
                if let Some(left) = rest.strip_prefix(wrapper) {
                    rest = without_options(left);
                    begins = false;
                    continue;
                }
            }
            let taken = match (quote, c) {
                (None, _) if begins && assignment(rest).is_some() => assignment(rest).unwrap_or(1),
                // A comment: a quote in it opens nothing.
                (None, '#') if matches!(before, ' ' | '\t' | '\n' | ';' | '&' | '|' | '(') => {
                    let comment = rest.find('\n').unwrap_or(rest.len());
                    kept.push_str(&rest[..comment]);
                    rest = &rest[comment..];
                    before = ' ';
                    continue;
                }
                (None | Some('"'), '\\') => rest.chars().take(2).map(char::len_utf8).sum(),
                _ => c.len_utf8(),
            };
            if taken == c.len_utf8() {
                quote = match quote {
                    None => Some(c).filter(|c| matches!(c, '\'' | '"')),
                    Some(open) => Some(open).filter(|open| *open != c),
                };
                // `>&` and `>|` write to the file that comes next.
                let redirects = matches!(before, '>' | '<') && matches!(c, '&' | '|');
                begins = match c {
                    ' ' | '\t' => begins,
                    ';' | '&' | '|' | '(' | '\n' => !redirects,
                    _ => false,
                };
            } else if c == '\\' {
                // At the end of a line it only says that the next one belongs to it.
                begins &= rest.starts_with("\\\n");
            }
            kept.push_str(&rest[..taken]);
            before = c;
            rest = &rest[taken..];
        }
        match quote {
            None => kept,
            Some(_) => line.to_string(),
        }
    }
}

/// What is left of `argus wrap`'s arguments behind its own options (`argus-wrap`,
/// `Options`).
fn without_options(mut rest: &str) -> &str {
    loop {
        let look = rest.strip_prefix("--look ").and_then(|look| look.split_once(' '));
        let look = look.filter(|(ms, _)| !ms.is_empty() && ms.bytes().all(|b| b.is_ascii_digit()));
        match (rest.strip_prefix("--nested "), look) {
            (Some(left), _) | (None, Some((_, left))) => rest = left,
            (None, None) => return rest,
        }
    }
}

/// The length of `NAME=value ` at the start of `text`, when nothing runs for its value.
fn assignment(text: &str) -> Option<usize> {
    let (name, value) = text.split_once('=')?;
    let named = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    let mut quote = None;
    for (at, c) in value.char_indices().filter(|_| named) {
        match (quote, c) {
            (Some(open), _) if open == c => quote = None,
            (Some('\''), _) => {}
            (_, '$') if is_a_variable(&value[at + 1..]) => {}
            (_, '$' | '\\') => return None,
            (Some(_), _) | (None, '{' | '}') => {}
            (None, '\'' | '"') => quote = Some(c),
            (None, ' ' | '\t') => return Some(name.len() + 1 + at + 1),
            (None, _) if !is_plain(c) => return None,
            (None, _) => {}
        }
    }
    None
}

/// Whether what stands behind a `$` is only the name of a variable: `$NAME` or `${NAME}`. In
/// `${NAME:-a b}` and in `$'a\' b'` a space does not end the value.
fn is_a_variable(behind: &str) -> bool {
    let inside = behind.strip_prefix('{');
    let name = inside.unwrap_or(behind);
    let rest = name.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || c == '_');
    rest.len() < name.len() && (inside.is_none() || rest.starts_with('}'))
}

/// A character that a shell takes as it is.
fn is_plain(c: char) -> bool {
    c.is_ascii_alphanumeric() || "._/-=:,@+%".contains(c)
}

/// A word as a shell takes it literally.
fn quoted(word: &str) -> String {
    match !word.is_empty() && word.chars().all(is_plain) {
        true => word.to_string(),
        false => format!("'{}'", word.replace('\'', r"'\''")),
    }
}

/// The words of a command as a line that reads back as those words.
pub fn joined(words: &[&str]) -> String {
    words.iter().map(|word| quoted(word)).collect::<Vec<_>>().join(" ")
}

/// The words of a command that Codex joined to one line; `None` when a quote
/// is left open.
pub fn shell_words(text: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' | '\n' => words.extend(word.take()),
            '\'' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => word.push(c),
                    }
                }
            }
            '"' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => match chars.next()? {
                            c @ ('"' | '\\' | '$' | '`') => word.push(c),
                            c => word.extend(['\\', c]),
                        },
                        c => word.push(c),
                    }
                }
            }
            '\\' => word.get_or_insert_default().push(chars.next()?),
            c => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    Some(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own(argus: &str) -> Own {
        Own::new(Some(argus.into()), Some("/Users/me/bin/zsh".into()))
    }

    #[test]
    fn a_command_shows_as_the_model_wrote_it() {
        let own = own("/Users/me/.local/bin/argus");
        for (joined, line) in [
            ("/bin/zsh -lc 'pytest -v'", "pytest -v"),
            (r#"/opt/homebrew/bin/bash -lc "echo 'a' \"\$HOME\"""#, r#"echo 'a' "$HOME""#),
            (r"/bin/sh -c 'echo '\''it'\'''", "echo 'it'"),
            ("/Users/me/bin/zsh -lc ls", "ls"),
            // Not a shell of Codex's, or not joined by it.
            ("git -c x=y status", "git -c x=y status"),
            ("/bin/zsh -lc 'open", "/bin/zsh -lc 'open"),
            (
                "/bin/zsh -lc '/Users/me/.local/bin/argus wrap --nested --look 25000 pytest -v'",
                "pytest -v",
            ),
            (
                "/bin/zsh -lc 'cd \"a;b\" && A=1 /Users/me/.local/bin/argus wrap git log 2>&1;/Users/me/.local/bin/argus wrap --look 5 ls\n /Users/me/.local/bin/argus wrap ps'",
                "cd \"a;b\" && A=1 git log 2>&1;ls\n ps",
            ),
            (
                "/bin/zsh -lc 'cd web && \\\n  /Users/me/.local/bin/argus wrap ls'",
                "cd web && \\\n  ls",
            ),
            (
                "NOTE=\"a b\" DIR=$PWD/src TO='c d' X=${Y} /Users/me/.local/bin/argus wrap pytest -v",
                "NOTE=\"a b\" DIR=$PWD/src TO='c d' X=${Y} pytest -v",
            ),
            (
                "# don't run the slow ones\n/Users/me/.local/bin/argus wrap pytest # it's odd",
                "# don't run the slow ones\npytest # it's odd",
            ),
            // What the model typed itself stays.
            ("/bin/zsh -lc 'argus wrap ls'", "argus wrap ls"),
            ("", ""),
        ] {
            assert_eq!(own.line(joined), line, "{joined}");
        }
        let spaced = Own::new(Some("/my apps/argus".into()), None);
        assert_eq!(spaced.line(r#"/bin/zsh -lc "'/my apps/argus' wrap ls -a""#), "ls -a");
    }

    #[test]
    fn another_program_in_front_is_never_hidden() {
        let own = own("/Users/me/.local/bin/argus");
        for command in [
            // The names are right, the files are not.
            "/bin/zsh -lc '/w/argus wrap ls'",
            "/bin/zsh -lc 'w/Users/me/.local/bin/argus wrap ls'",
            "/bin/zsh -lc '/w/Users/me/.local/bin/argus wrap ls'",
        ] {
            let inner = command.trim_start_matches("/bin/zsh -lc ").trim_matches('\'');
            assert_eq!(own.line(command), inner);
        }
        for command in [
            "/w/.x/bash -lc ls",
            "bash -lc ls",
            "./zsh -c ls",
            "/usr/local/bin/../../../w/zsh -lc ls",
            "/bin/crash -lc ls",
            "/opt/homebrew/bin/python3 -c 1",
        ] {
            assert_eq!(own.line(command), command);
        }
    }

    #[test]
    fn a_file_that_a_command_changes_is_never_hidden() {
        let own = own("/b/argus");
        for line in [
            "rm /b/argus wrap x",
            "echo bad >& /b/argus wrap x",
            "echo bad >| /b/argus wrap x",
            "echo bad >/b/argus wrap x",
            "1=x /b/argus wrap x",
            "A=$(rm) /b/argus wrap x",
            "A=\"$(rm)\" /b/argus wrap x",
            "A=a;rm /b/argus wrap x",
            "A=\"a rm /b/argus wrap x",
            "A=${x:- /b/argus wrap z}; rm $A",
            "A=\"${x:- /b/argus wrap z}\"; rm $A",
            r"A=$'x\' /b/argus wrap z'; rm $A",
            "files=( /b/argus wrap x ); rm \"${files[@]}\"",
            "files=(\n/b/argus wrap x\n)",
            "rm a#b /b/argus wrap x",
            "rm x \\\n/b/argus wrap x",
            "rm # not\\\n x /b/argus wrap x",
            r"echo \; /b/argus wrap x",
            "echo '; /b/argus wrap x'",
            r#"echo "; /b/argus wrap x""#,
            "echo $'\\'' ; /b/argus wrap x",
            "echo `x` ; /b/argus wrap x",
            "cat > a.sh <<E\n/b/argus wrap x\nE",
            "/b/argus wrap ls 'open",
            "/b/argus wrapped ls",
        ] {
            assert_eq!(own.line(line), line);
        }
        // Only what it does itself is left out, and only once.
        assert_eq!(own.line("/b/argus wrap /b/argus wrap ls"), "/b/argus wrap ls");
        assert_eq!(own.line("/b/argus wrap --look x ls"), "--look x ls");
        assert_eq!(own.line("/b/argus wrap --raw ls"), "--raw ls");
        assert_eq!(Own::default().line("/bin/sh -c '/b/argus wrap ls'"), "/b/argus wrap ls");
    }

    #[test]
    fn a_word_is_joined_so_that_it_reads_back() {
        for words in [vec!["npm", "test"], vec!["sh", "-c", "rm -rf 'a b'"], vec!["", "é"]] {
            assert_eq!(shell_words(&joined(&words)).unwrap(), words);
        }
        assert_eq!(joined(&["npm", "run", "a b"]), "npm run 'a b'");
    }
}
