//! Codex's command rules, as far as they say which commands to leave alone.
//!
//! A rule names the first words of a command and allows it, forbids it or
//! asks for it: `prefix_rule(pattern=["git", "push"], decision="prompt")`.
//! Codex looks at the command it is about to run, so `argus wrap git push`
//! would not match a rule for `git push`. A command that any rule may match is
//! therefore never wrapped, whatever the rule decides. A file with more than
//! plain rules in it (a loop, a string put together) may be about any command:
//! while there is one, nothing is wrapped.
//!
//! Codex reads its rules once, when a session starts, and follows them to its
//! end, whatever becomes of the files: a `git checkout` may take a project's
//! rules away, a turn may run in another folder. So the hook writes down the
//! rules it finds at every command ([`Rules::with_noted`]), and a rule once
//! found counts for the rest of the session.

use crate::family::basename;
use crate::noted::Noted;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

/// The words of a rule: for each place in the command its alternatives.
type Pattern = Vec<Vec<String>>;

/// The rules of the user, the project and the company.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rules {
    patterns: BTreeSet<Pattern>,
    /// A place for rules that cannot be read as plain ones: any command may have one there.
    unread: Option<String>,
}

/// Shells: a rule for one is about a whole line.
const SHELLS: [&str; 5] = ["bash", "zsh", "sh", "dash", "fish"];

impl Rules {
    /// Every `*.rules` file of a folder. A folder that does not exist has none.
    pub fn add_folder(&mut self, folder: &Path) {
        let entries = match fs::read_dir(folder) {
            Ok(entries) => entries,
            Err(e) if e.kind() == ErrorKind::NotFound => return,
            Err(_) => return self.cannot_tell(folder.display()),
        };
        for entry in entries.flatten() {
            let file = entry.path();
            if file.extension().is_some_and(|e| e == "rules") {
                match fs::read_to_string(&file) {
                    Ok(text) => self.add_file(&file, &text),
                    Err(_) => self.cannot_tell(file.display()),
                }
            }
        }
    }

    /// The text of one rule file: Starlark, almost always only calls of `prefix_rule`.
    pub fn add_file(&mut self, file: &Path, text: &str) {
        match tokens(text).and_then(|toks| statements(&toks)) {
            Some(patterns) => self.patterns.extend(patterns),
            None => self.cannot_tell(file.display()),
        }
    }

    /// The rules in a company's requirements, `[rules] prefix_rules = [...]` in
    /// TOML.
    pub fn add_requirements(&mut self, text: &str) {
        let Ok(toml) = text.parse::<toml::Table>() else {
            return self.cannot_tell(REQUIRED);
        };
        let Some(rules) = toml.get("rules") else {
            return;
        };
        let patterns: Option<Vec<Pattern>> = rules.get("prefix_rules").map_or(Some(Vec::new()), |list| {
            list.as_array()?.iter().map(requirement).collect()
        });
        match patterns {
            Some(patterns) => self.patterns.extend(patterns),
            None => self.cannot_tell(REQUIRED),
        }
    }

    /// Requirements a company's server sent, as Codex keeps them: JSON with
    /// TOML texts somewhere in it.
    pub fn add_cache(&mut self, text: &str) {
        let Ok(json) = serde_json::from_str::<serde_json::Value>(text) else {
            return self.cannot_tell(REQUIRED);
        };
        self.add_texts(&json);
    }

    fn add_texts(&mut self, json: &serde_json::Value) {
        match json {
            serde_json::Value::String(text) if text.contains("prefix_rules") => {
                self.add_requirements(text);
            }
            serde_json::Value::Array(items) => items.iter().for_each(|v| self.add_texts(v)),
            serde_json::Value::Object(map) => {
                // The same rules written as JSON: a form this reader does not know.
                if map.contains_key("prefix_rules") {
                    self.cannot_tell(REQUIRED);
                }
                map.values().for_each(|v| self.add_texts(v));
            }
            _ => {}
        }
    }

    /// `place` may say which commands need care, and cannot be read.
    pub fn cannot_tell(&mut self, place: impl ToString) {
        self.unread.get_or_insert_with(|| place.to_string());
    }

    /// The place that may have a rule about any command, when there is one.
    pub fn unread(&self) -> Option<&str> {
        self.unread.as_deref()
    }

    /// These rules and those of `other`.
    pub fn add(&mut self, other: Rules) {
        self.patterns.extend(other.patterns);
        self.unread = self.unread.take().or(other.unread);
    }

    /// These rules and all noted before in this session, written down again
    /// when there are new ones. `None` when that is not possible: a rule could
    /// be lost then.
    pub fn with_noted(self, noted: &Noted) -> Option<Rules> {
        let before: Rules = noted.read(NOTED)?;
        let mut all = before.clone();
        all.add(self);
        if all != before {
            noted.write(NOTED, &all).ok()?;
        } else if all != Rules::default() {
            noted.keep(NOTED);
        }
        Some(all)
    }

    /// Whether a rule may be about this command.
    pub fn may_match(&self, words: &[String]) -> bool {
        words.is_empty() || self.unread.is_some() || self.patterns.iter().any(|p| matches(p, words))
    }

    /// Whether a rule may be about the whole line: `["zsh", "-lc", "..."]`.
    pub fn may_match_line(&self, line: &str) -> bool {
        self.unread.is_some()
            || self.patterns.iter().any(|pattern| {
                let shell = pattern
                    .first()
                    .is_some_and(|first| first.iter().any(|w| SHELLS.contains(&&*basename(w).to_lowercase())));
                // `["bash"]` and `["bash", "-lc"]` are about every line.
                shell
                    && pattern
                        .get(2)
                        .is_none_or(|text| text.iter().any(|t| t.trim() == line.trim()))
            })
    }
}

/// What a session's note of its rules is called.
const NOTED: &str = "rules";

/// What [`Rules::unread`] calls the requirements of a company.
const REQUIRED: &str = "the requirements your company sets for Codex";

/// Letters of either case count as the same: some rules are matched so.
fn matches(pattern: &Pattern, words: &[String]) -> bool {
    pattern.len() <= words.len()
        && pattern.iter().zip(words).enumerate().all(|(i, (alternatives, word))| {
            alternatives.iter().any(|a| {
                let same = |x: &str, y: &str| x.to_lowercase() == y.to_lowercase();
                same(a, word) || (i == 0 && same(basename(a), basename(word)))
            })
        })
}

/// One rule of a requirements file: `{ pattern = [{ token = "rm" }, { any_of = ["-r", "-f"] }] }`.
fn requirement(rule: &toml::Value) -> Option<Pattern> {
    let words = |v: &toml::Value| -> Option<Vec<String>> {
        let text = |v: &toml::Value| v.as_str().map(String::from);
        match (v.get("token"), v.get("any_of")) {
            (Some(one), None) => Some(vec![text(one)?]),
            (None, Some(several)) => several.as_array()?.iter().map(text).collect(),
            _ => None,
        }
    };
    let pattern: Pattern = rule
        .get("pattern")?
        .as_array()?
        .iter()
        .map(words)
        .collect::<Option<_>>()?;
    (!pattern.is_empty()).then_some(pattern)
}

// ---------------------------------------------------------------------------
// Rule files
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    Str(String),
    /// A name, a number, or one character of punctuation.
    Other(String),
}

/// The tokens of a Starlark file, without comments. `None` for a string that
/// does not end or an escape this reader does not know.
fn tokens(text: &str) -> Option<Vec<Tok>> {
    let s: Vec<char> = text.chars().collect();
    let mut out: Vec<Tok> = Vec::new();
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        if c.is_whitespace() {
            i += 1;
        } else if c == '#' {
            while i < s.len() && s[i] != '\n' {
                i += 1;
            }
        } else if c == '"' || c == '\'' {
            let raw = matches!(out.last(), Some(Tok::Other(w)) if w == "r") && i > 0 && s[i - 1] == 'r';
            if raw {
                out.pop();
            }
            out.push(Tok::Str(string(&s, &mut i, raw)?));
        } else if c.is_alphanumeric() || c == '_' {
            let from = i;
            while i < s.len() && (s[i].is_alphanumeric() || s[i] == '_') {
                i += 1;
            }
            out.push(Tok::Other(s[from..i].iter().collect()));
        } else {
            out.push(Tok::Other(c.to_string()));
            i += 1;
        }
    }
    Some(out)
}

/// The string literal whose opening quote is at `s[*i]`.
fn string(s: &[char], i: &mut usize, raw: bool) -> Option<String> {
    let quote = s[*i];
    let triple = s.get(*i + 1) == Some(&quote) && s.get(*i + 2) == Some(&quote);
    let ends = |at: usize| (0..if triple { 3 } else { 1 }).all(|k| s.get(at + k) == Some(&quote));
    *i += if triple { 3 } else { 1 };
    let mut out = String::new();
    loop {
        if ends(*i) {
            *i += if triple { 3 } else { 1 };
            return Some(out);
        }
        let c = *s.get(*i)?;
        *i += 1;
        match c {
            '\n' if !triple => return None,
            '\\' if raw => {
                out.push(c);
                out.push(*s.get(*i)?);
                *i += 1;
            }
            '\\' => {
                let escaped = *s.get(*i)?;
                *i += 1;
                match escaped {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    '\\' | '\'' | '"' => out.push(escaped),
                    '\n' => {}
                    _ => return None,
                }
            }
            c => out.push(c),
        }
    }
}

/// The patterns of a file that has only calls with literal arguments. `None`
/// for anything else: a variable, a loop, a string put together.
fn statements(toks: &[Tok]) -> Option<Vec<Pattern>> {
    let is = |k: usize, text: &str| matches!(toks.get(k), Some(Tok::Other(w)) if w == text);
    let mut out = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        if is(i, ";") {
            i += 1;
            continue;
        }
        let rule = is(i, "prefix_rule");
        // Rules about hosts, and the places programs are at.
        let other = is(i, "network_rule") || is(i, "host_executable");
        if !(rule || other) || !is(i + 1, "(") {
            return None;
        }
        i += 2;
        let mut pattern = None;
        let mut first = true;
        while !is(i, ")") {
            let named = matches!(toks.get(i), Some(Tok::Other(w)) if w.starts_with(|c: char| c.is_alphabetic()))
                && is(i + 1, "=");
            let is_pattern = if named { is(i, "pattern") } else { first };
            if named {
                i += 2;
            }
            let value = value(toks, &mut i, 0)?;
            if is_pattern {
                pattern = Some(value);
            }
            first = false;
            if is(i, ",") {
                i += 1;
            } else if !is(i, ")") {
                return None;
            }
        }
        i += 1;
        if rule {
            let Value::List(words) = pattern? else { return None };
            let words = words.into_iter().map(|w| match w {
                Value::Str(word) => Some(vec![word]),
                Value::List(words) => words
                    .into_iter()
                    .map(|w| match w {
                        Value::Str(word) => Some(word),
                        _ => None,
                    })
                    .collect(),
                Value::Word => None,
            });
            let pattern: Pattern = words.collect::<Option<_>>()?;
            if pattern.is_empty() {
                return None;
            }
            out.push(pattern);
        }
    }
    Some(out)
}

enum Value {
    Str(String),
    List(Vec<Value>),
    /// `True`, `False`, `None`, a number.
    Word,
}

/// The literal at `toks[*i]`: a string, a list of literals, or a plain word.
fn value(toks: &[Tok], i: &mut usize, depth: usize) -> Option<Value> {
    let tok = toks.get(*i)?;
    *i += 1;
    match tok {
        Tok::Str(s) => Some(Value::Str(s.clone())),
        Tok::Other(w) if w == "[" && depth < 4 => {
            let mut items = Vec::new();
            loop {
                if matches!(toks.get(*i), Some(Tok::Other(w)) if w == "]") {
                    *i += 1;
                    return Some(Value::List(items));
                }
                items.push(value(toks, i, depth + 1)?);
                match toks.get(*i) {
                    Some(Tok::Other(w)) if w == "," => *i += 1,
                    Some(Tok::Other(w)) if w == "]" => {}
                    _ => return None,
                }
            }
        }
        Tok::Other(w) if matches!(w.as_str(), "True" | "False" | "None") => Some(Value::Word),
        Tok::Other(w) if w.bytes().all(|b| b.is_ascii_digit()) => Some(Value::Word),
        Tok::Other(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<String> {
        line.split(' ').map(String::from).collect()
    }

    fn from(text: &str) -> Rules {
        let mut rules = Rules::default();
        rules.add_file(Path::new("/codex/rules/a.rules"), text);
        rules
    }

    #[test]
    fn a_rule_is_about_the_commands_that_start_like_it() {
        let rules = from(
            r#"
            # Saved by Codex.
            prefix_rule(pattern=["cargo", "test"], decision="allow")
            prefix_rule(pattern = ["git", ["push", "fetch"]], decision = "prompt", justification = "a, b)",
                        match = [["git", "push", "origin"], "git fetch"], not_match = ["git log"],)
            prefix_rule(["/usr/bin/make"], "forbidden", canonical_matching=True)
            network_rule(host="example.com", protocol="https", decision="allow")
            host_executable(name="git", paths=["/usr/bin/git"])
            "#,
        );
        for line in [
            "cargo test -p a",
            "git push",
            "/opt/bin/git fetch origin",
            "make check",
            "MAKE",
            "cargo TEST",
        ] {
            assert!(rules.may_match(&words(line)), "{line}");
        }
        for line in ["cargo clippy", "cargo", "git log", "npm test"] {
            assert!(!rules.may_match(&words(line)), "{line}");
        }
        assert!(!rules.may_match_line("cargo clippy"));
    }

    #[test]
    fn a_file_with_more_than_rules_may_be_about_any_command() {
        for text in [
            "TOOLS = [\"cargo\", 'npm']\nfor t in TOOLS:\n    prefix_rule(pattern=[t, \"test\"], decision=\"prompt\")\n",
            "prefix_rule(pattern=[\"gi\" + \"t\"], decision=\"prompt\")",
            "prefix_rule(pattern=\"git log\".split(), decision=\"forbidden\")",
            "prefix_rule(pattern=[\"%st\" % \"gi\", \"log\"], decision=\"forbidden\")",
            "def deny(line):\n    prefix_rule(pattern=line.split(\" \"), decision=\"forbidden\")\n\ndeny(\"git log\")",
            "[prefix_rule(pattern=c.split(), decision=\"forbidden\") for c in [\"git log\"]]",
            "for sh in [\"/bin/zsh\"]:\n    prefix_rule(pattern=[sh, \"-lc\", \"git log -20\"], decision=\"forbidden\")",
            "prefix_rule(**{\"pattern\": [\"git\"], \"decision\": \"forbidden\"})",
            "p = prefix_rule\np(pattern=[\"git\"], decision=\"forbidden\")",
            "X = 1",
            "prefix_rule(decision=\"prompt\")",
            "prefix_rule(pattern=[\"cargo",
            "prefix_rule(pattern=[\"\\q\"])",
        ] {
            let rules = from(text);
            assert_eq!(rules.unread(), Some("/codex/rules/a.rules"), "{text}");
            assert!(rules.may_match(&words("git log")) && rules.may_match_line("git log"), "{text}");
        }
        let none = from("# nothing yet\n");
        assert!(!none.may_match(&words("git log")) && !none.may_match_line("git log") && none.unread().is_none());
    }

    #[test]
    fn a_rule_once_found_counts_for_the_rest_of_the_session() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("noted");
        let session = |id: &str| Noted::of(&folder, id).unwrap();
        let first = session("0199-aaaa");
        // Without a rule there is nothing to write down.
        assert_eq!(Rules::default().with_noted(&first), Some(Rules::default()));
        assert!(!folder.exists());
        let npm = from("prefix_rule(pattern=[\"npm\", \"test\"], decision=\"forbidden\")");
        assert_eq!(npm.clone().with_noted(&first), Some(npm.clone()));
        // The file is gone after a `git checkout`; Codex still follows it.
        assert_eq!(Rules::default().with_noted(&first), Some(npm.clone()));
        let git = from("prefix_rule(pattern=[\"git\"], decision=\"prompt\")");
        let both = git.clone().with_noted(&first).unwrap();
        assert!(both.may_match(&words("npm test")) && both.may_match(&words("git log")));
        assert_eq!(
            from("X = 1").with_noted(&first).unwrap().unread(),
            Some("/codex/rules/a.rules")
        );
        assert!(Rules::default().with_noted(&first).unwrap().unread().is_some());
        // Another session began without them.
        assert_eq!(git.clone().with_noted(&session("0199-bbbb")), Some(git));
        assert_eq!(
            std::fs::read_dir(&folder).unwrap().count(),
            2,
            "nothing else is left there"
        );
    }

    #[test]
    fn rules_that_cannot_be_written_down_or_read_stop_everything() {
        let tmp = tempfile::tempdir().unwrap();
        let rules = || from("prefix_rule(pattern=[\"npm\"])");
        std::fs::write(tmp.path().join("file"), "").unwrap();
        let nowhere = Noted::of(&tmp.path().join("file/below"), "0199-aaaa").unwrap();
        assert_eq!(rules().with_noted(&nowhere), None);
        std::fs::write(tmp.path().join("0199-cccc.rules.json"), "not rules").unwrap();
        assert_eq!(rules().with_noted(&Noted::of(tmp.path(), "0199-cccc").unwrap()), None);
    }

    #[test]
    fn a_rule_for_a_shell_is_about_whole_lines() {
        let rules = from(r#"prefix_rule(pattern=["/bin/zsh", "-lc", "git log -5 && ls"], decision="allow")"#);
        assert!(rules.may_match_line("git log -5 && ls"));
        assert!(!rules.may_match_line("git log -6 && ls"));
        assert!(from(r#"prefix_rule(pattern=["bash", "-lc"])"#).may_match_line("ls -la"));
        assert!(from(r#"prefix_rule(pattern=[["bash", "zsh"]])"#).may_match_line("ls -la"));
    }

    #[test]
    fn strings_are_read_as_starlark_reads_them() {
        let read = |text: &str| tokens(text).unwrap();
        assert_eq!(read(r#"'a\'b' # "c"#), [Tok::Str("a'b".into())]);
        assert_eq!(read(r#"r"\d" "#), [Tok::Str("\\d".into())]);
        assert_eq!(read("\"\"\"a \"b\"\nc\"\"\""), [Tok::Str("a \"b\"\nc".into())]);
        assert_eq!(tokens("'a\nb'"), None);
    }

    #[test]
    fn a_company_s_requirements_are_read() {
        let mut rules = Rules::default();
        rules.add_requirements(
            "allowed_approval_policies = [\"on-request\"]\n[rules]\nprefix_rules = [\n  { pattern = [{ token = \"git\" }, { any_of = [\"push\", \"commit\"] }], decision = \"prompt\" },\n]\n",
        );
        assert!(rules.may_match(&words("git commit -m x")) && !rules.may_match(&words("git log")));
        // Without rules nothing is left alone for them.
        let mut none = Rules::default();
        none.add_requirements("allowed_sandbox_modes = [\"read-only\"]");
        assert!(!none.may_match(&words("git commit")));
        // Rules in a form that is not known, or no TOML: everything is.
        for text in [
            "[rules]\nprefix_rules = [{ pattern = [\"git\"] }]",
            "[rules]\nprefix_rules = \"x\"",
            "= =",
        ] {
            let mut rules = Rules::default();
            rules.add_requirements(text);
            assert!(rules.may_match(&words("ls")), "{text}");
        }
    }

    #[test]
    fn requirements_a_server_sent_are_found_in_the_cache() {
        let toml = "[rules]\nprefix_rules = [{ pattern = [{ token = \"npm\" }], decision = \"forbidden\" }]";
        let cache = serde_json::json!({"version": 1, "signed_payload": {"bundle": {"requirements_toml": {"enterprise_managed": [{"id": "a", "contents": toml}]}}}});
        let mut rules = Rules::default();
        rules.add_cache(&cache.to_string());
        assert!(rules.may_match(&words("npm test")) && !rules.may_match(&words("cargo test")));
        let mut rules = Rules::default();
        rules.add_cache("{\"config\": \"model = 'x'\"}");
        assert!(!rules.may_match(&words("npm test")));
        for text in ["not json", "{\"rules\": {\"prefix_rules\": []}}"] {
            let mut rules = Rules::default();
            rules.add_cache(text);
            assert!(rules.may_match(&words("npm test")), "{text}");
        }
    }

    #[test]
    fn a_folder_of_rules() {
        let tmp = tempfile::tempdir().unwrap();
        let mut rules = Rules::default();
        rules.add_folder(&tmp.path().join("missing"));
        assert!(!rules.may_match(&words("npm test")));
        std::fs::write(tmp.path().join("default.rules"), "prefix_rule(pattern=[\"npm\"])").unwrap();
        std::fs::write(tmp.path().join("notes.txt"), "prefix_rule(pattern=[\"cargo\"])").unwrap();
        rules.add_folder(tmp.path());
        assert!(rules.may_match(&words("npm test")) && !rules.may_match(&words("cargo test")));
        // A folder that is a file: something is there, and it cannot be read.
        rules.add_folder(&tmp.path().join("notes.txt"));
        assert!(rules.may_match(&words("cargo test")));
    }
}
