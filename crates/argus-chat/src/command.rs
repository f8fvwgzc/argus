//! A command as a person reads it: without what Codex and Argus put around it.
//! It is what the user says yes to, so only their very own programs are left
//! out. Any other that stands in front stays, whatever its name is.

use std::ffi::OsString;
use std::path::PathBuf;

/// Where the system and its package managers keep the shells Codex takes.
const SHELL_DIRS: [&str; 4] = ["/bin/", "/usr/bin/", "/opt/homebrew/bin/", "/usr/local/bin/"];
const SHELLS: [&str; 5] = ["sh", "bash", "zsh", "fish", "dash"];

/// The programs that may stand in front of a command without being shown.
#[derive(Debug, Default)]
pub(crate) struct Own {
    /// `/…/argus wrap `, as Argus's hook writes it: with its real path.
    wrapper: Option<String>,
    /// The user's shell.
    shell: Option<String>,
}

impl Own {
    pub(crate) fn new(argus: Option<PathBuf>, shell: Option<OsString>) -> Own {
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
    pub(crate) fn line(&self, command: &str) -> String {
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
        // What is not read here is shown as it is. The hook leaves such a line alone.
        if ["<<", "$'", "`"].iter().any(|odd| line.contains(odd)) {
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
                begins = false;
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

/// The length of `NAME=value ` at the start of `text`.
fn assignment(text: &str) -> Option<usize> {
    let end = text.find([' ', '\t'])?;
    let (name, value) = text[..end].split_once('=')?;
    let named = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    (named && value.chars().all(is_plain)).then_some(end + 1)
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
pub(crate) fn joined(words: &[&str]) -> String {
    words.iter().map(|word| quoted(word)).collect::<Vec<_>>().join(" ")
}

/// The words of a command that Codex joined to one line; `None` when a quote
/// is left open.
pub(crate) fn shell_words(text: &str) -> Option<Vec<String>> {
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

/// `text` with the characters written out that nobody sees, or that turn round
/// what stands beside them.
pub(crate) fn visible(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    let mut emoji = false;
    for c in text.chars() {
        // They make another emoji of the one before them.
        let joins = matches!(c, '\u{200d}' | '\u{fe00}'..='\u{fe0f}');
        let hidden = if joins { !emoji } else { is_hidden(c) };
        match hidden {
            true => shown.extend(c.escape_unicode()),
            false => shown.push(c),
        }
        emoji = !hidden && (joins || matches!(c, '\u{2190}'..='\u{2bff}' | '\u{1f000}'..='\u{1faff}'));
    }
    shown
}

/// The same for a command or a path. A blank that is no space is a part of a
/// name there: `./build\u{a0}clean` is another file than `./build`.
pub(crate) fn exact(name: &str) -> String {
    let mut shown = visible(name);
    let blank = |c: &char| c.is_whitespace() && !matches!(c, ' ' | '\n' | '\t');
    while let Some(c) = shown.chars().find(blank) {
        shown = shown.replace(c, &c.escape_unicode().to_string());
    }
    shown
}

/// So many empty lines, and so many blanks in a line, are shown as they are.
const EMPTY_LINES: usize = 3;
const BLANKS: usize = 100;

/// A command with words in place of a long gap: what stands behind one would be out of
/// sight, and a yes allows that too.
pub(crate) fn without_gaps(command: &str) -> String {
    let mut shown = String::with_capacity(command.len());
    let mut rest = command;
    while let Some(at) = rest.find([' ', '\t', '\n']) {
        let (before, gap) = rest.split_at(at);
        rest = gap.trim_start_matches([' ', '\t', '\n']);
        let gap = &gap[..gap.len() - rest.len()];
        shown.push_str(before);
        let empty = gap.matches('\n').count().saturating_sub(1);
        if empty > EMPTY_LINES {
            shown.push_str(&format!("\n[{empty} empty lines]\n"));
        } else if gap.len() > BLANKS {
            shown.push_str(&format!(" [{} blanks] ", gap.len()));
        } else {
            shown.push_str(gap);
        }
    }
    shown + rest
}

/// Control characters, what Unicode has as "default ignorable", and others that
/// leave no mark.
fn is_hidden(c: char) -> bool {
    match c {
        '\n' | '\t' => false,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}' => true,
        '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' => true,
        '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{feff}' | '\u{ffa0}' => true,
        '\u{fff0}'..='\u{fffb}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}' => true,
        '\u{e0000}'..='\u{e0fff}' => true,
        c => c.is_control(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own(argus: &str) -> Own {
        Own::new(Some(argus.into()), Some("/Users/me/bin/zsh".into()))
    }

    #[test]
    fn nothing_hides_behind_a_long_gap() {
        let gap = |lines: usize| format!("npm test{}rm -rf build", "\n".repeat(lines));
        assert_eq!(without_gaps(&gap(4)), gap(4), "three empty lines");
        assert_eq!(without_gaps(&gap(25)), "npm test\n[24 empty lines]\nrm -rf build");
        let blank = without_gaps(&gap(6).replace("\n\n", "\n  \t\n"));
        assert_eq!(
            blank, "npm test\n[5 empty lines]\nrm -rf build",
            "a line of blanks is empty"
        );
        let wide = |blanks: usize| format!("ls{}; rm -rf build", " ".repeat(blanks));
        assert_eq!(without_gaps(&wide(100)), wide(100));
        assert_eq!(without_gaps(&wide(400)), "ls [400 blanks] ; rm -rf build");
        for same in ["", "ls", "cat <<EOF\n  a\n\n\tb\nEOF\n"] {
            assert_eq!(without_gaps(same), same);
        }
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

    #[test]
    fn nothing_in_a_command_is_invisible() {
        assert_eq!(visible("ls\n\tä 日本"), "ls\n\tä 日本");
        assert_eq!(
            visible("a\u{202e}b\u{200b}\r\u{1b}[8m"),
            r"a\u{202e}b\u{200b}\u{d}\u{1b}[8m"
        );
        for seen in ["\u{26a0}\u{fe0f} x", "\u{1f469}\u{200d}\u{1f4bb}", "10\u{202f}MB"] {
            assert_eq!(visible(seen), seen);
        }
        let hidden = "npm\u{200d}\u{200d}\u{fe0f}\u{3164}\u{2800}\u{e0100}";
        assert_eq!(visible(hidden), r"npm\u{200d}\u{200d}\u{fe0f}\u{3164}\u{2800}\u{e0100}");
        // The shell takes the first of them for one word.
        assert_eq!(
            exact("./build\u{a0}clean a\u{3000}b\u{a0}\n"),
            "./build\\u{a0}clean a\\u{3000}b\\u{a0}\n"
        );
    }
}
