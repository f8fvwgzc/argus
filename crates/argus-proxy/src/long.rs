//! The rule for a long output that no other rule reads: its first lines, its
//! last lines and, between them, those that look like an error, a warning or a
//! total, or are unlike the rest. A line stands for each gap and says which lines
//! it had.
//!
//! Only what a program says while it runs is cut. What a command was asked to
//! show is what the model works from: source, configuration, documents,
//! patches and JSON stay whole, and so does an output of which it is not clear
//! what it is. `argus wrap` uses the same function for a runner whose output no
//! parser reads.
//!
//! After a restart an output that was cut is cut again, without asking anew
//! whether it is one to cut. So that question may get other answers in a later
//! version, but what is shown of an output may not: a conversation's later requests
//! have to begin with the same bytes. A new form of it needs a bit of its own in the
//! stored decisions, as [`crate::session`] has one for the file.

use crate::entries::{has_failed, is_frame, is_wrong, Entries, Line, TIME, VARIES};
use crate::responses::{nested_tool_names, SHELL_TOOLS};
use crate::shorten::is_note;
use crate::wrapped;
use argus_core::names;
use argus_retrieve::budget::count;
use regex::{Match, Regex};
use std::borrow::Cow;
use std::cell::LazyCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::LazyLock;

/// An output of at most this many tokens is not cut.
pub const MIN_TOKENS: usize = 4_000;
/// Tokens shown at most of its start, of its end, and of what stands out between
/// them. The end has the result, so it gets more than the start. Room that nothing
/// stands out for stays unused: every later request pays for it again.
const HEAD: usize = 600;
const TAIL: usize = 1_000;
const MIDDLE: usize = 900;
/// Of the middle: what failed and errors that say something new, then what divides
/// the output into parts, then totals, then lines unlike the rest. What is left goes to
/// warnings and further errors.
const ERRORS: usize = 600;
const PARTS: usize = 150;
const TOTALS: usize = 150;
const UNLIKE: usize = 250;

/// Characters shown of one line: all of the longest of these with which the
/// whole output fits, or else the last.
const LINE: [usize; 4] = [8_000, 4_000, 2_000, 800];
/// Those of a line beside the result of a check.
const ODD_LINE: usize = 240;
/// Lines shown of an entry that is longer: a stack says what went wrong at its
/// start or at its end.
const ENTRY: usize = 12;
/// Lines shown beside the first of one that has no room for so many.
const BRIEF: usize = 4;
/// Lines shown after what failed: there it says what was expected, and what came.
const FOLLOWS: usize = 8;
/// Tokens of the line that stands for a gap. A gap of no more is shown instead.
const GAP: usize = 16;

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("the pattern is a valid regex")
}

// ---------------------------------------------------------------------------
// What the command says
// ---------------------------------------------------------------------------

/// What the text of a call says about the output it can have.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Words {
    /// It prints a file, or asks git for one.
    pub reads: bool,
    /// It asks git for its commits: they can have a time, as the lines of a log do.
    pub commits: bool,
    /// It names a secret: its output is not kept in a file.
    pub secret: bool,
}

impl Words {
    /// Those of a command line.
    pub fn of_command(line: &str) -> Words {
        Words {
            reads: READS.is_match(line),
            commits: COMMITS.is_match(line),
            secret: names_secret(line),
        }
    }

    /// Those of the text of a call: command lines, or a code-mode script, in which
    /// they stand somewhere. `None` when a tool that is no command may have
    /// answered: what such a tool gives stays whole.
    pub(crate) fn of_call(text: &str) -> Option<Words> {
        if !only_commands(text) {
            return None;
        }
        // The names of a script's arguments (`max_output_tokens`) say nothing of its commands.
        let said = Words::of_command(&LIMITS.replace_all(text, ""));
        Some(Words {
            // What it goes on with was started by a command that is not in it.
            reads: said.reads || FILE_CALLS.is_match(text) || text.contains("write_stdin"),
            ..said
        })
    }
}

/// Whether commands gave all there is of an answer: the text of the call names no other
/// tool.
pub(crate) fn only_commands(text: &str) -> bool {
    let of_commands = |name: &String| SHELL_TOOLS.contains(&name.as_str()) || SILENT_TOOLS.contains(&name.as_str());
    !text.contains("mcp__") && nested_tool_names(text).iter().all(of_commands)
}

/// The text of a call without what asks for its output whole: two calls that
/// asked for the same have the same.
pub(crate) fn asked_for(text: &str) -> String {
    static RAW: LazyLock<Regex> = LazyLock::new(|| regex(r"\b(?:ARGUS|LGE)_RAW=1\s+"));
    RAW.replace_all(text, "").trim().to_string()
}

/// Tools of Codex a script calls that are no commands and answer with a few words.
const SILENT_TOOLS: [&str; 3] = ["write_stdin", "apply_patch", "update_plan"];

/// A program that prints a file, where a command starts: not one that gets the
/// output of another (`make | tail -50`).
static READS: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r#"(?:^|[\n;({'"`]|&&|\|\||(?:\b(?:do|then|else|time|sudo|xargs(?: -\S+)*|rtk|proxy)|-exec)\s)\s*(?:\w+=\S*\s+)*"#,
        r"(?:(?:\S*/)?(?:cat|bat|head|tail|nl|sed|awk|gawk|less|more|xxd|hexdump|jq|yq)\s",
        r"|git\s(?:\s*-\S+\s+(?:[^\s-]\S*\s+)?)*\s*(?:show|diff|cat-file|blame|annotate|stash\s+show)\b)",
        r"|\bgit\s[^|;&\n]*\blog\s[^|;&\n]*(?:-p|--patch|-u)\b",
        // In a container or on another computer.
        r"|\b(?:docker|podman|nerdctl|kubectl|oc|ssh|vagrant|adb|wsl)\s[^|;&\n]*[\s'\x22](?:\S*/)?(?:cat|bat|head|tail|nl|sed|awk|gawk|less|more|xxd|hexdump|jq|yq)\s",
        "|",
        "read_text|read_to_string|readlines|readFile|File\\.read|\\bopen\\(|\\.read\\(",
    ))
});

static COMMITS: LazyLock<Regex> =
    LazyLock::new(|| regex(r"\bgit\s+(?:-\S+\s+(?:[^\s-]\S*\s+)?)*(?:log|reflog|shortlog|rev-list)\b"));

/// How many tokens a script asks for.
static LIMITS: LazyLock<Regex> = LazyLock::new(|| regex(r"\bmax_(?:output_)?tokens\b"));

/// What reads a file in the code of a script.
static FILE_CALLS: LazyLock<Regex> = LazyLock::new(|| regex(r"\bread_?(?:text_?)?file(?:_?sync)?\b|\breadFile"));

/// Whether a word of a command says that its output holds a secret. It would be
/// kept in a file, and it is not Argus's to keep.
pub fn names_secret(word: &str) -> bool {
    #[rustfmt::skip]
    const SECRETS: [&str; 9] = [
        "secret", "token", "password", "passwd", "credential", "auth", "apikey", "api_key", "api-key",
    ];
    let word = word.to_ascii_lowercase();
    SECRETS.iter().any(|name| word.contains(name))
}

// ---------------------------------------------------------------------------
// What the output is
// ---------------------------------------------------------------------------

/// What a line is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Nothing, or a rule across the page.
    Blank,
    /// It has a time or a level, or belongs to a stack or to the message of a compiler.
    Log,
    /// One of many that are alike: progress, a row of a table, a name in a list.
    Alike,
    /// A line of a file: source, configuration, markup.
    Code,
    /// A sentence, or a part of a document.
    Prose,
    Unknown,
}

/// A rule across the page, also the one below the head of a table, or the number
/// of a line with nothing on it.
static RULE: LazyLock<Regex> = LazyLock::new(|| regex(r"^(?:[\s\-=_*~#+|:.\u{2500}-\u{257f}]*|\s*\d+\s*[:|]?\s*)$"));

/// A level in front of what is said, or the name of one with a value.
static LEVEL: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"^\W*(?:\[[^\]]*\]\s*)*(?:TRACE|DEBUG|INFO|NOTICE|WARN|WARNING|ERR|ERROR|FATAL|CRITICAL|SEVERE)\b\s*[^\s(=]",
        r"|^\s*(?i:error|warning|note|info|debug|hint|help|fatal|notice)(?:\[\w+\]|\([\w/@-]+\)|\s[A-Z]{1,4}\d+)?:\s",
        r"|^\s*\[(?i:trace|debug|info|notice|success|warn|warning|error|fatal)\]",
        r"|^(?:npm|yarn|pnpm) (?:warn|error|notice|info|ERR!|WARN)\b",
        r#"|\b(?:level|lvl|severity)"?\s?[=:]\s?"?[A-Za-z]"#,
    ))
});

/// What a compiler or a linter says of a place: `a.c:3:5: error: …`, `a.ts(3,5): error …`,
/// `  --> src/a.rs:3:5`, `  3:5  error  …`.
static OF_A_PLACE: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"^\s*\S+?[:(]\d+(?:[:,]\d+)?\)?:?\s(?:-\s)?(?:fatal |internal )?",
        r"(?:error|warning|note|info|remark|\w*(?:Error|Warning|Exception)|[A-Z]{1,4}\d{2,5})\b",
        r"|^\S+?:\d+:\d+: \S",
        r"|^\s*-->\s\S+:\d+",
        r"|^\s+\d+:\d+\s+(?:error|warning)\s",
        r"|^\s*=\s(?:note|help):",
        r"|^(?:make(?:\[\d+\])?|\S*(?:ld|cc|gcc|clang|rustc|collect2)): ",
    ))
});

/// What a test runner says of one test. Its name says nothing, and it is another one on
/// every line.
static OF_A_TEST: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"^\s*(?:=== (?:RUN|PAUSE|CONT|NAME)\s|--- (?:PASS|FAIL|SKIP): |\[ (?:RUN|      OK|  FAILED|  PASSED|  SKIPPED) +\] )",
        r"|^\s*(?:[\u{2713}\u{2714}\u{221a}\u{2705}\u{2715}\u{2716}\u{2717}\u{2718}\u{274c}]\s|\* test .*\(\d[\d.]*ms\))",
        r"|^\S+::\S.* (?:PASSED|FAILED|SKIPPED|XFAIL|XPASS|ERROR)\b",
    ))
});

/// The margin of an excerpt, and the marks under the place it is about: `   |     ^^^^`.
static MARGIN: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s+\|(?:\s.*[^|\s])?\s*$|^\s*[\^~]+(?:\s|$)"));
/// A line of an excerpt: `12 |     let x = 5;`, `> 12 |   expect(x)`.
static EXCERPT: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s*>?\s*\d+\s*\|"));
/// So many lines before and after a margin can be of its excerpt.
const EXCERPTS: usize = 8;

/// Where a line of a file comes from: what a search puts in front of it.
static OF_A_FILE: LazyLock<Regex> = LazyLock::new(|| regex(r"^[\w@.+~/\\-]+\.\w{1,10}[:-]\d+[:-]"));
/// Its number alone, as `cat -n`, `grep -n` and `nl -s' | '` write it.
static NUMBERED: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s*\d+(?:\s*[:|]|[-\s])\s?"));

fn without_number(line: &str) -> &str {
    NUMBERED.find(line).map_or(line, |number| &line[number.end()..])
}

/// How a line of source, of configuration, of markup or of JSON looks.
static CODE: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        // What it ends with, a comment aside.
        r"(?:[{;(\[\\]|=>|&&|\|\||[\])}],|\):)$|[{;(\[,]\s+(?://|/\*|#)\s",
        r"|^[\s)\]}>,;]+$",
        // Comments, attributes, preprocessor.
        r#"|^\s*(?://|/\*|\*/|\*\s|\*$|#\[|#!|#\s|<!--|--\s|"""|''')"#,
        r"|^\s*(?:@\w+(?:\(|$|\s)|#\s*(?:include|define|if|ifdef|ifndef|endif|pragma|else|undef|import)\b)",
        // Definitions.
        r"|^\s*(?:(?:pub(?:\([\w:\s]+\))?|export|default|async|unsafe|extern|abstract|public|private|protected|internal|static|final|override|virtual|inline|const|readonly|declare|sealed|suspend)\s+)*",
        r"(?:fn|func|function|def|struct|enum|trait|impl|interface|namespace|let|var|const|typedef|template|macro_rules!)\s*[\w{*\x22'(<&$@.\[]",
        r"|^\s*(?:export\s+)?(?:default\s+)?(?:abstract\s+|public\s+|final\s+)*class\s+\w+\s*(?:[:({<]|$|extends|implements)",
        r"|^\s*(?:export\s+|pub\s+)?type\s+\w+(?:<[^>]*>)?\s*(?:=|struct|interface|func)",
        r"|^\s*(?:pub\s+)?(?:use\s+[\w$]+(?:::|\\)|mod\s+\w+;)",
        r#"|^\s*(?:import\s+(?:[\w.*$]+$|[\w*${"'(].*(?:\bfrom\b|\bas\b|["';,)}]))|from\s+[\w.]+\s+import\b|package\s+[\w.]+;?$)"#,
        // Statements.
        r"|^\s*(?:(?:if|elif|for|while|except|with|case|async for|async with)\b.*:|(?:else|try|finally|do|then|default)\s*[:{]?$)",
        r"|^\s*(?:(?:\}\s*)?(?:else\s+)?(?:if|for|while|switch|catch)\s*\(|return\b|raise\s|yield\s|await\s|assert\s|throw\s)",
        r"|^\s*(?:break|continue|pass|end|fi|done|esac)$",
        r"|^\s*(?:echo\s|set\s-|export\s+\w+=)",
        // An assignment, a setting, a part of an object or of a list.
        r#"|^\s*[\w$.\[\]"'*&@-]+(?:\s*:\s*[\w<>\[\],.| &'?]+)?\s+(?:[-+*/|&^%.?]{0,2}=|:=|<-)\s+\S"#,
        r"|^[A-Za-z_][\w.-]*=\S*$",
        r#"|^\s*["'][^"']*["']\s*:\s*\S|^\s*["'][^"']*["'],?$|^\s*[\w$.-]+\??\s*:\s+\S.*,$|^\s*[\w$.*&-]+(?:\([^)]*\))?,$"#,
        r#"|^\s*(?:-\s+)?["']?[\w$./@-]+["']?:(?:\s+\S.*)?$"#,
        // A call, and the next one of a chain.
        r"|^\s*\.(?:\w+\(|await\b)|^\s*[\w$.]+(?:::[\w$]+)*!?\(.*\)$",
        // Markup, SQL, a Dockerfile.
        r"|^\s*</?[A-Za-z][\w:.-]*(?:\s[^<>]*)?/?>",
        r"|^\s*(?:SELECT|INSERT INTO|DELETE FROM|FROM|WHERE|(?:LEFT |RIGHT |INNER |OUTER |CROSS )?JOIN|GROUP BY|ORDER BY|VALUES|RUN|COPY|ADD|ENV|ARG|WORKDIR|CMD|ENTRYPOINT|EXPOSE)\s+\S",
        r"|^\s*(?:CREATE|ALTER|DROP|UPDATE)\s+\S+\s+\S",
        // Who wrote a line, and when.
        r"|^\^?[0-9a-f]{7,40}\s.*\(.*\d{4}-\d{2}-\d{2}.*\d+\)",
    ))
});

/// One JSON value on a line of its own.
static JSON_LINE: LazyLock<Regex> = LazyLock::new(|| regex(r#"^\s*(?:\{\s*"|\[\s*["{\[]).*[}\]]\s*$"#));

/// A part of a document that is no sentence: a heading, a fence, a link.
static DOCUMENT: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s*(?:#{1,6}\s|```|~~~|!?\[[^\]]+\]\()"));
/// What stands in front of an item of a list, or of a quoted line.
static BULLET: LazyLock<Regex> = LazyLock::new(|| regex(r"^\s*(?:[-*+>\u{2022}]|\d+[.)])\s+"));

/// A patch, also one in the graph of a log.
static PATCH: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"(?m)^[\s|*\\/]*(?:diff --git |@@@? -\d+(?:,\d+)? [-+]\d+|\*\*\* (?:Begin Patch|Update File|Add File))")
});

/// A line of more characters says by itself what it is.
const HUGE: usize = 2_000;

/// A letter or a sign of a script that has no blanks between the words: Thai, Lao, Burmese,
/// Khmer, Japanese and Chinese.
fn is_unspaced(c: char) -> bool {
    matches!(c,
        '\u{e00}'..='\u{eff}' | '\u{1000}'..='\u{109f}' | '\u{1780}'..='\u{17ff}'
        | '\u{3001}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}'
        | '\u{ff01}'..='\u{ff60}' | '\u{20000}'..='\u{3ffff}')
}

/// Whether most of the words are ones of a language, and there are as many as in a sentence.
fn is_sentence(text: &str) -> bool {
    if text.chars().filter(|c| is_unspaced(*c)).nth(9).is_some() {
        return true;
    }
    let (mut all, mut plain) = (0, 0);
    for word in text.split_whitespace() {
        all += 1;
        let word = word.trim_matches(|c: char| !c.is_alphanumeric());
        plain += usize::from(!word.is_empty() && word.chars().all(|c| c.is_alphabetic() || c == '\'' || c == '-'));
    }
    all >= 7 && plain * 4 >= all * 3
}

/// What one line of thousands of characters is: data, when it is nothing that is read.
fn kind_of_huge(line: &str) -> Kind {
    let line = line.trim();
    let next = line.chars().skip(1).find(|c| !c.is_whitespace()).unwrap_or(' ');
    let json = (line.starts_with('{') && matches!(next, '"' | '}'))
        || (line.starts_with('[') && (matches!(next, '"' | '{' | '[' | ']' | '-') || next.is_ascii_digit()));
    let signs = line.bytes().filter(|b| b";{}=()<>".contains(b)).count();
    if json || line.starts_with('<') || signs * 50 >= line.len() {
        Kind::Code
    } else if is_sentence(line) {
        Kind::Prose
    } else {
        Kind::Alike
    }
}

/// A line of `git log` or `git reflog`: the name of a commit comes first.
fn is_commit(line: &str) -> bool {
    let line = line.trim_start_matches(|c: char| c.is_whitespace() || "*|/\\_".contains(c));
    let ends = |c: char| c.is_whitespace() || matches!(c, '|' | ',' | ';');
    let name = line.split(ends).next().unwrap_or_default().as_bytes();
    (7..=40).contains(&name.len())
        && name.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        && name.iter().any(u8::is_ascii_digit)
        && name.iter().any(u8::is_ascii_alphabetic)
}

/// What a line is by itself.
fn kind_of(line: &str, read: &Line) -> Kind {
    // Whatever it is, it is so from its start on.
    let start = &line[..line.floor_char_boundary(400)];
    if RULE.is_match(start) && line.len() == start.len() {
        return Kind::Blank;
    }
    let said = &read.body[..read.body.floor_char_boundary(400)];
    let of_a_run = [&LEVEL, &OF_A_PLACE, &OF_A_TEST, &MARGIN];
    if read.logged || of_a_run.iter().any(|form| form.is_match(said)) {
        return Kind::Log;
    }
    if OF_A_FILE.is_match(start) {
        return Kind::Code;
    }
    let text = without_number(line);
    if text.len() > HUGE {
        return kind_of_huge(text);
    }
    // A date alone is one of a release, a row or a commit.
    let is_time = |time: Match| time.start() < 60 && time.as_str().contains(':');
    let has_time = || TIME.find_iter(start).any(is_time);
    // Each entry of a log can be JSON. Without a time it is a record.
    if JSON_LINE.is_match(text) {
        return if has_time() { Kind::Log } else { Kind::Code };
    }
    if CODE.is_match(text) || is_commit(text) {
        Kind::Code
    } else if has_time() {
        Kind::Log
    } else if DOCUMENT.is_match(text)
        || is_sentence(text)
        || (BULLET.is_match(text) && text.split_whitespace().count() > 4)
    {
        Kind::Prose
    } else {
        Kind::Unknown
    }
}

/// So many lines alike, and this share of all, say that they are what a program prints.
const ALIKE: usize = 5;
const ALIKE_SHARE: usize = 20;

/// A line with its words, numbers and columns as signs, when it has columns:
/// a row of a table has the same as the others.
fn columns(line: &str) -> Option<String> {
    let mut out = String::with_capacity(32);
    let mut columns = 0;
    let mut chars = line.trim().chars().peekable();
    while let Some(c) = chars.next() {
        let sign = match c {
            _ if c.is_whitespace() => {
                let wide = c == '\t' || chars.peek().is_some_and(|c| c.is_whitespace());
                while chars.next_if(|c| c.is_whitespace()).is_some() {}
                if !wide {
                    continue;
                }
                columns += 1;
                '\t'
            }
            '|' | '\u{2502}' => {
                columns += 1;
                '|'
            }
            ',' if chars.peek().is_some_and(|c| !c.is_whitespace()) => {
                columns += 1;
                ','
            }
            _ if c.is_alphanumeric() => {
                let mut letters = c.is_alphabetic();
                while let Some(next) = chars.next_if(|c| c.is_alphanumeric() || "_-./:@%$".contains(*c)) {
                    letters |= next.is_alphabetic();
                }
                if letters {
                    'w'
                } else {
                    '0'
                }
            }
            _ => c,
        };
        // Several words are one name.
        if !(sign == 'w' && out.ends_with('w')) {
            out.push(sign);
        }
    }
    (columns >= 2).then_some(out)
}

/// The first `most` words of a line, when they are words.
fn first_words(line: &str, most: usize) -> Option<String> {
    let line = BULLET.find(line).map_or(line, |bullet| &line[bullet.end()..]);
    let words: Vec<&str> = line.split_whitespace().take(most).collect();
    let said = words.len() == most && words[0].chars().filter(|c| c.is_alphabetic()).count() > 1;
    said.then(|| VARIES.replace_all(&words.join(" "), "0").into_owned())
}

/// A name alone on its line, or in a tree.
fn is_listed(line: &str) -> bool {
    let name = line.trim_start_matches(|c: char| c.is_whitespace() || ('\u{2500}'..='\u{257f}').contains(&c));
    let branch = &line[..line.len() - name.len()];
    (branch.contains(['\u{251c}', '\u{2514}']) && !name.is_empty())
        || (name.len() > 2
            && name.chars().any(char::is_alphabetic)
            // What is written without blanks is a name when it looks like a file's.
            && (name.contains(['/', '.']) || !name.chars().any(is_unspaced))
            && !name.contains(|c: char| c.is_whitespace() || "(){}[];=<>\"'`,".contains(c)))
}

/// How many of the lines a function gives the same text for.
fn counted<'a>(lines: impl Iterator<Item = &'a str>, of: impl Fn(&str) -> Option<String>) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for text in lines.filter_map(of) {
        *counts.entry(text).or_insert(0) += 1;
    }
    counts
}

/// What each line is, read with those around it.
fn kinds(entries: &Entries, lines: &[&str]) -> Vec<Kind> {
    let mut kinds: Vec<Kind> = lines
        .iter()
        .zip(&entries.lines)
        .map(|(line, read)| kind_of(line, read))
        .collect();
    // What belongs to a line with a time, and all of a stack.
    for entry in entries.all().into_iter().filter(|entry| entry.len() > 1) {
        if entries.lines[entry.start].logged || entries.is_stack(&entry) {
            kinds[entry].fill(Kind::Log);
        }
    }
    // The excerpts of a compiler: the code it says something about, up to its margin.
    for at in (0..lines.len()).filter(|at| MARGIN.is_match(lines[*at])) {
        let before = (0..at)
            .rev()
            .take(EXCERPTS)
            .take_while(|near| EXCERPT.is_match(lines[*near]));
        let after = (at + 1..lines.len())
            .take(EXCERPTS)
            .take_while(|near| EXCERPT.is_match(lines[*near]));
        for near in before.chain(after).chain(at.checked_sub(1)) {
            kinds[near] = Kind::Log;
        }
    }
    // Lines alike.
    let open = |kind: &Kind| matches!(kind, Kind::Unknown | Kind::Prose);
    let unread = || {
        lines
            .iter()
            .zip(&kinds)
            .filter(|(_, kind)| open(kind))
            .map(|(line, _)| *line)
    };
    let masked = |line: &str| Some(VARIES.replace_all(line.trim(), "0").into_owned());
    let of_two = |line: &str| first_words(line, 2);
    let of_one = |line: &str| first_words(line, 1);
    let (same, rows) = (counted(unread(), masked), counted(unread(), columns));
    let (twos, ones) = (counted(unread(), of_two), counted(unread(), of_one));
    let said = kinds.iter().filter(|kind| **kind != Kind::Blank).count();
    let enough = (said / ALIKE_SHARE).max(ALIKE);
    let many = |counts: &HashMap<String, usize>, text: Option<String>| {
        text.is_some_and(|text| counts.get(&text).is_some_and(|n| *n >= enough))
    };
    for (line, kind) in lines.iter().zip(&mut kinds) {
        let alike = match kind {
            Kind::Unknown => {
                is_listed(without_number(line))
                    || many(&same, masked(line))
                    || many(&rows, columns(line))
                    || many(&ones, of_one(line))
            }
            Kind::Prose => many(&same, masked(line)) || many(&twos, of_two(line)),
            _ => false,
        };
        if alike {
            *kind = Kind::Alike;
        }
    }
    kinds
}

/// Lines in which a part of a file is looked for, and how many of them make it one.
const BLOCK: usize = 10;
const OF_BLOCK: usize = 5;

/// Whether the output is what a program says while it runs, and nothing it was
/// asked to show. `false` also when that is not clear. `seen`: the lines that are
/// shown in any case, as they are.
fn is_said(text: &str, lines: &[&str], kinds: &[Kind], words: Words, seen: &[bool]) -> bool {
    let start = text.trim_start();
    let markup = ["<?xml", "<!DOCTYPE", "<!doctype", "<html", "<svg"];
    let json = start.starts_with(['{', '[']) && serde_json::from_str::<serde::de::IgnoredAny>(start).is_ok();
    // `argus wrap` names its file also in an output that it left whole.
    if words.commits
        || json
        || markup.iter().any(|m| start.starts_with(m))
        || PATCH.is_match(text)
        || wrapped::names_kept(text)
    {
        return false;
    }
    // A huge line counts for as many as it is long.
    let said = (0..lines.len()).filter(|at| kinds[*at] != Kind::Blank);
    let said: Vec<usize> = said
        .flat_map(|at| std::iter::repeat_n(at, 1 + lines[at].len() / HUGE))
        .collect();
    let of = |kind: Kind| said.iter().filter(|at| kinds[**at] == kind).count();
    let (log, alike) = (of(Kind::Log), of(Kind::Alike));
    // One command can print a log and a part of a file. What is seen of it is not lost:
    // the summary at the end of a run looks like a file of settings.
    let has_block = |is_file: fn(Kind) -> bool| {
        let of_file = |block: &[usize]| block.iter().filter(|at| is_file(kinds[**at])).count();
        said.windows(BLOCK)
            .any(|block| of_file(block) >= OF_BLOCK && block.iter().any(|at| !seen[*at]))
    };
    if words.reads {
        return log > 0 && log * 5 >= said.len() * 4 && !has_block(|kind| kind != Kind::Log);
    }
    let (code, prose) = (of(Kind::Code), of(Kind::Prose));
    // Files without a line of code are documents and data: with fewer lines that speak
    // for a program, what has none is one's output as well.
    let share = if code * 50 <= said.len() { 5 } else { 2 };
    (log + alike) * share >= said.len()
        && code * 4 < said.len()
        && prose * 5 < said.len()
        && !has_block(|kind| matches!(kind, Kind::Code | Kind::Prose))
}

// ---------------------------------------------------------------------------
// What is shown
// ---------------------------------------------------------------------------

/// What an entry between the start and the end is shown for, the first first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    /// Codex says that it cut the output.
    Note,
    /// A test, a step or a program failed.
    Failure,
    /// It has a word for an error: a test that went well can have it in its name.
    Error,
    /// It says that another part begins: `=== build ===`, `$ make`.
    Part,
    Total,
    Warning,
}

/// What only names something: an option, a file, its path.
static NAMES: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r#"(^|[\s"'`(=])(?:--?[A-Za-z][\w=./,:-]*|[\w@.+~-]*(?:/[\w@.+~-]*)+|[\w-]+(?:\.[\w-]+)*\.[a-z][a-z0-9]{0,4}\b)"#,
    )
});

/// A test, or a step, that went well or only begins, whatever it is called.
static WENT_WELL: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"^\s*(?:[\w@./:#-]+:\s+)?(?:(?:--- )?PASS(?:ED)?\b|ok\b|\(pass\)\s|Passed\s\S.*\[[^\]]+\]\s*$)",
        r"|(?:\bok|\bOK|\bPASS(?:ED)?|\.\s+Passed|' passed)[\s|]*(?:(?:in\s+)?[\d.]+\s*m?s(?:ec)?)?\s*(?:\([^)]*\)|\[[^\]]*\])?\.?\s*$",
        r"|^\s*(?:=== (?:RUN|PAUSE|CONT|NAME)\b|\[ (?:RUN|      OK)\s+\]|\[INFO\] Running\s|Start\s+\d+: |\* test .*\(\d[\d.]*ms\))|^Test (?:Case|Suite) .* started",
    ))
});

/// The marks runners set in front of a test that went well, and of one that failed.
const WELL: [char; 4] = ['\u{2713}', '\u{2714}', '\u{221a}', '\u{2705}'];
const NOT_WELL: [char; 6] = ['\u{2715}', '\u{2716}', '\u{2717}', '\u{2718}', '\u{274c}', '\u{d7}'];

/// Whether the test of a line went well, by the first mark near its start. Something can
/// stand in front of it: `web:test:     \u{2713} adds the total (3 ms)`.
fn mark(body: &str) -> Option<bool> {
    let mut before = ' ';
    for (at, c) in body.char_indices().take(100) {
        // Between words or numbers this one says `times`: `1920 \u{d7} 1080`, `speed: \u{d7}2`.
        let is_mark = || {
            let (front, behind) = (body[..at].trim_end(), &body[at + c.len_utf8()..]);
            let begins = |c: char| "|:]>-*.\u{2026}".contains(c) || ('\u{2500}'..='\u{257f}').contains(&c);
            let is_first = front.is_empty() || front.ends_with(begins);
            c != '\u{d7}' || behind.trim().is_empty() || is_first && !behind.starts_with(|c: char| c.is_ascii_digit())
        };
        let is_one = WELL.contains(&c) || NOT_WELL.contains(&c);
        if is_one && (before.is_whitespace() || "|:".contains(before)) && is_mark() {
            return Some(WELL.contains(&c));
        }
        before = c;
    }
    None
}

/// What can tell of an error in words that also mean something else.
static MAY_BE_WRONG: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)\bnot found\b|\bno such\b|\bcould(?: no|n')t\b|\bcan't\b|\bno route\b|\bunreachable\b|\bgiv(?:ing|en) up\b|\bgave up\b|\breset by\b|\bbroken pipe\b|\bcrash(?:ed|es)?\b|\bcorrupt(?:ed)?\b|\binvalid\b|\bunexpected\b|\bunauthorized\b|\bforbidden\b|\bmismatch\b|\bmissing\b|\bdeadlock\b|\bdumped\b",
    )
});

static WARNS: LazyLock<Regex> =
    LazyLock::new(|| regex(r#"(?i)\bwarn(?:ings?)?\b|\bWRN\b|\w*Warning\b|"level":\s?40\b"#));

/// The level of a line is a warning: it has not only a word for one.
static HAS_WARNED: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"^\W*(?:\[[^\]]*\]\s*)*(?:WARN|WARNING|WRN)\b|^\s*\[?(?i:warn|warning)(?:\]|:\s)",
        r#"|\b(?i:level|lvl|severity)"?\s?[=:]\s?"?(?:(?i:warn)|40\b)"#,
    ))
});

static PART: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"^\s*(?:={2,}|-{2,}|#{2,}|\*{2,}|>{1,3}|\$|\+|::group::|\u{2500}{2,})\s?[^\s\-=*#].*[A-Za-z]|^(?i:step|stage|phase)\s+\d",
    )
});

/// A server answered with an error.
static SERVER_ERROR: LazyLock<Regex> =
    LazyLock::new(|| regex(r#"(?i)(?:HTTP/\d(?:\.\d)?"?\s|\bstatus(?:_?code)?"?\s?[=:]\s?)5\d\d\b"#));

static TOTAL: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)\b(?:totals?|summary|overall|in all|sum|average|mean|median|results?)\b.*\d",
        r"|\b\d[\d,.]*\s+(?:passed|failed|errors?|warnings?|skipped|succeeded|tests?|problems?)\b",
        r"|^\W*(?:done|finished|completed|succeeded)\b",
    ))
});

/// More lines than this that divide an output, or tell a total, say nothing of it by that.
const FEW: usize = 40;
const LONGEST_PART: usize = 160;

/// What a line stands out for.
fn rank_of(line: &str, body: &str) -> Option<Rank> {
    if is_note(line) {
        return Some(Rank::Note);
    }
    let body = &body[..body.floor_char_boundary(HUGE)];
    let mark = mark(body);
    if mark == Some(false) {
        return Some(Rank::Failure);
    }
    if mark.is_none() && !WENT_WELL.is_match(body) {
        if has_failed(body) {
            return Some(Rank::Failure);
        }
        let said = NAMES.replace_all(body, "$1");
        if SERVER_ERROR.is_match(body) {
            return Some(Rank::Error);
        }
        if is_wrong(&said, body) {
            let more = WARNS.replace_all(&said, "");
            return Some(if is_wrong(&more, body) {
                Rank::Error
            } else {
                Rank::Warning
            });
        }
        if MAY_BE_WRONG.is_match(&said) {
            return Some(Rank::Warning);
        }
    }
    if body.len() <= LONGEST_PART && PART.is_match(body) && !RULE.is_match(body) {
        return Some(Rank::Part);
    }
    (body.len() <= LONGEST_PART && TOTAL.is_match(body)).then_some(Rank::Total)
}

/// The words of a line that are compared with those of the others.
const FIRST_WORDS: usize = 6;
const LAST_WORDS: usize = 2;
/// Fewer lines have no rest that one could be unlike.
const REST: usize = 40;
/// Where more different words are rare, they are names or amounts and tell nothing.
const RARE_WORDS: usize = 12;

/// What a word says beside that of another line: a plain word and a short number say
/// what they are; a name, a path and an amount are all the same.
fn plain(word: &str) -> &str {
    let core = word.trim_matches(|c: char| !c.is_alphanumeric());
    let is_word = word.len() <= 24 && core.chars().all(|c| c.is_alphabetic() || c == '-');
    let is_number = core.len() <= 3 && core.chars().all(|c| c.is_ascii_digit());
    if is_word || is_number {
        word
    } else {
        "a name"
    }
}

/// The same of a word with a short value in it, which says what that is: `0/1`, `rc=1`,
/// `ok:false`. Its name can be another one on each line.
fn valued(word: &str) -> &str {
    let core = word.trim_matches(|c: char| !c.is_alphanumeric());
    let is_word = |part: &str| (1..=24).contains(&part.len()) && part.chars().all(|c| c.is_alphabetic() || c == '-');
    let is_number = |part: &str| (1..=3).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit());
    let is_share = |part: &str| (part.split_once('/')).is_some_and(|(n, all)| is_number(n) && is_number(all));
    let Some((name, value)) = core.split_once(['=', ':']) else {
        return if is_share(core) { core } else { plain(word) };
    };
    let value = value.trim_matches(['"', '\'']);
    // `12:30` is a time.
    let is_name = name.starts_with(char::is_alphabetic);
    if is_word(value) || is_name && (is_number(value) || is_share(value)) {
        &core[name.len()..]
    } else {
        plain(word)
    }
}

/// A way to read a word for that: [`plain`], [`valued`] or as it is.
type Reading = fn(&str) -> &str;

/// Which of the entries are unlike the rest, the rarest first: `UU a.py` among hundreds of
/// `M  b.py`, `deleting c.db` among names of files, `0/1` among `1/1`. It is so when nearly
/// all of the others have one of a few words at a place where this one has another.
fn unlike(entries: &Entries, all: &[Range<usize>]) -> Vec<usize> {
    let said = all.iter().map(|entry| entries.lines[entry.start].body).enumerate();
    let said: Vec<(usize, &str)> = said.filter(|(_, body)| !body.trim().is_empty()).collect();
    if said.len() < REST {
        return Vec::new();
    }
    let few = said.len() / 20;
    let mut rarest: HashMap<usize, usize> = HashMap::new();
    for place in 0..FIRST_WORDS + LAST_WORDS {
        let words = said.iter().map(|(at, body)| {
            let mut words = body.split_whitespace();
            let word = match place.checked_sub(FIRST_WORDS) {
                None => words.nth(place),
                Some(from_end) => words.nth_back(from_end),
            };
            (*at, word.unwrap_or_default())
        });
        let words: Vec<(usize, &str)> = words.collect();
        // The values on their own: where they differ on all lines, the words still tell. And
        // names as they are, where nearly all lines have the same: `v1.3.9` among `v1.4.2`.
        let ways: [(Reading, usize); 3] = [(plain, usize::MAX), (valued, usize::MAX), (|word| word, 1)];
        for (says, most_usual) in ways {
            let words: Vec<(usize, &str)> = words.iter().map(|(at, word)| (*at, says(word))).collect();
            let mut counts: HashMap<&str, usize> = HashMap::new();
            words.iter().for_each(|(_, word)| *counts.entry(word).or_default() += 1);
            let (usual, rare): (Vec<usize>, Vec<usize>) = counts.values().partition(|n| **n > few);
            let is_usual = usual.len() <= most_usual && usual.iter().sum::<usize>() * 10 >= said.len() * 9;
            if !is_usual || rare.len() > RARE_WORDS {
                continue;
            }
            for (at, word) in words {
                let n = counts[word];
                if n <= few {
                    rarest.entry(at).and_modify(|least| *least = n.min(*least)).or_insert(n);
                }
            }
        }
    }
    let mut out: Vec<(usize, usize)> = rarest.into_iter().map(|(at, n)| (n, at)).collect();
    out.sort_unstable();
    out.into_iter().map(|(_, at)| at).collect()
}

/// Of the lines that are not in `shown`, those that say something of their own: they are
/// unlike all the others, or one failed. In at most [`UNLIKE`] tokens, each text once.
pub(crate) fn odd_ones(lines: &[&str], shown: &str) -> String {
    let entries = Entries::read(lines);
    let each: Vec<Range<usize>> = (0..lines.len()).map(|at| at..at + 1).collect();
    let failed = |at: &usize| rank_of(lines[*at], entries.lines[*at].body) == Some(Rank::Failure);
    let mut room = UNLIKE;
    let mut said = HashSet::new();
    let mut odd = Vec::new();
    for at in unlike(&entries, &each)
        .into_iter()
        .chain((0..lines.len()).filter(failed))
    {
        // A long line is shown by its start.
        let start = &lines[at][..lines[at].floor_char_boundary(100)];
        if shown.contains(start) || !said.insert(lines[at]) {
            continue;
        }
        let line = cut_line(lines[at], ODD_LINE);
        let Some(left) = room.checked_sub(count(&line) + 1) else {
            break;
        };
        room = left;
        odd.push((at, line));
    }
    odd.sort_unstable();
    odd.into_iter().map(|(_, line)| format!("{line}\n")).collect()
}

/// A line of at most about `most` characters: a longer one is cut in its middle.
fn cut_line(line: &str, most: usize) -> Cow<'_, str> {
    if line.len() <= most {
        return line.into();
    }
    let chars = line.chars().count();
    // The note in place of a few characters would be longer.
    if chars <= most + most / 8 {
        return line.into();
    }
    let (first, last) = (most - most / 3, most / 3);
    let at = |n: usize| line.char_indices().nth(n).map_or(line.len(), |(at, _)| at);
    let (note, left_out) = (names::note(), chars - first - last);
    let (start, end) = (&line[..at(first)], &line[at(chars - last)..]);
    format!("{start}[{note} {left_out} characters left out]{end}").into()
}

/// The lines of an output and which of them are shown.
struct Page<'a> {
    lines: &'a [&'a str],
    shown: Vec<bool>,
    /// Characters shown of a line.
    most: usize,
}

impl Page<'_> {
    /// Tokens one more shown line takes.
    fn cost(&self, at: usize) -> usize {
        let line = self.lines[at];
        let same = |k: &usize| self.shown[*k] && self.lines[*k] == line;
        let before = (0..at).rev().take(2).take_while(same).count();
        let beside = before + (at + 1..self.lines.len()).take(2).take_while(same).count();
        let cost = || count(&cut_line(line, self.most)) + 1;
        // From the third on they are told in one line: `argus_filter::collapse_repeats`.
        match line.trim().chars().nth(7) {
            Some(_) if beside > 1 => 0,
            Some(_) if beside == 1 => cost().min(GAP),
            _ => cost(),
        }
    }

    /// Tokens of the gaps these lines, in order, would add: one for each run of them
    /// that touches neither a shown line nor an end of the output.
    fn gaps(&self, lines: &[usize]) -> usize {
        let shown = |at: usize| self.shown.get(at).copied().unwrap_or(true);
        let runs = lines.chunk_by(|a, b| a + 1 == *b);
        let alone = runs.filter(|run| run[0] > 0 && !shown(run[0] - 1) && !shown(run[run.len() - 1] + 1));
        alone.count() * GAP
    }

    /// Show these lines if there is room for them.
    fn show(&mut self, lines: &[usize], room: &mut usize) -> bool {
        let new: Vec<usize> = lines.iter().copied().filter(|at| !self.shown[*at]).collect();
        let mut cost = self.gaps(&new);
        for at in &new {
            cost += self.cost(*at);
            self.shown[*at] = true;
        }
        let fits = cost <= *room;
        if fits {
            *room -= cost;
        } else {
            new.into_iter().for_each(|at| self.shown[at] = false);
        }
        fits
    }

    /// Show the start and the end, of each one line at least, however long; and which
    /// lines are in between.
    fn show_ends(&mut self) -> Range<usize> {
        let (mut start, mut room) = (0, HEAD.max(self.cost(0)));
        while start < self.lines.len() && self.show(&[start], &mut room) {
            start += 1;
        }
        let mut end = self.lines.len();
        room = TAIL.max(self.cost(end - 1));
        while end > start && self.show(&[end - 1], &mut room) {
            end -= 1;
        }
        start..end
    }

    /// The lines that are shown as they are.
    fn seen(&self) -> Vec<bool> {
        let whole = |line: &str| matches!(cut_line(line, self.most), Cow::Borrowed(_));
        self.lines
            .iter()
            .zip(&self.shown)
            .map(|(line, shown)| *shown && whole(line))
            .collect()
    }

    /// The runs of lines that are all shown or all left out.
    fn runs(&self) -> Vec<Range<usize>> {
        let mut runs: Vec<Range<usize>> = Vec::new();
        for at in 0..self.lines.len() {
            match runs.last_mut() {
                Some(run) if self.shown[run.start] == self.shown[at] => run.end = at + 1,
                _ => runs.push(at..at + 1),
            }
        }
        runs
    }

    /// Show the gaps that are as short as the line that would stand for them, and one
    /// line alone also when it is a little longer.
    fn close_gaps(&mut self) {
        for run in self.runs() {
            // No line takes less than one token.
            if !self.shown[run.start] && run.len() <= GAP {
                let mut room = if run.len() == 1 { 3 * GAP } else { GAP };
                self.show(&run.collect::<Vec<_>>(), &mut room);
            }
        }
    }

    /// The text: `wrong` says of each line whether it starts an entry that looks
    /// like an error or a warning.
    fn text(&self, wrong: &[bool]) -> String {
        let note = names::note();
        let mut out = String::new();
        for run in self.runs() {
            if self.shown[run.start] {
                let lines = self.lines[run].join("\n");
                for line in argus_filter::collapse_repeats(&lines).split('\n') {
                    out.push_str(&cut_line(line, self.most));
                    out.push('\n');
                }
                continue;
            }
            let more = match wrong[run.clone()].iter().filter(|wrong| **wrong).count() {
                0 => String::new(),
                1 => ", 1 of them looks like an error or a warning".to_string(),
                n => format!(", {n} of them look like errors or warnings"),
            };
            out.push_str(&match (run.start + 1, run.end) {
                (first, last) if first == last => format!("{note} line {first} left out\n"),
                (first, last) => format!("{note} lines {first}-{last} left out ({} lines{more})\n", run.len()),
            });
        }
        out
    }
}

/// The lines shown of an entry: all of them, or of a long one its start, its end
/// and some in between.
fn lines_of(entry: &Range<usize>, lines: &[&str], entries: &Entries) -> Vec<usize> {
    if entry.len() <= ENTRY {
        return entry.clone().collect();
    }
    let third = ENTRY / 3;
    let (start, end) = (entry.start + third, entry.end - third);
    let stack = entries.is_stack(entry);
    let first = &entries.lines[entry.start];
    // A line that says what went wrong, not only where.
    let says = |at: &usize| {
        let line = &entries.lines[*at];
        let is_error = || {
            let rank = rank_of(lines[*at], line.body);
            matches!(rank, Some(Rank::Failure | Rank::Error | Rank::Note))
        };
        let in_stack = stack && line.indent <= first.indent && !line.is_blank();
        !is_frame(line.body) && (in_stack || is_error())
    };
    let mut between: Vec<usize> = (start..end).filter(says).collect();
    match between.last() {
        // One caused the other, and what caused them all is the first or the last,
        // which is shown with what comes after it.
        Some(&last) => {
            if between.len() > third {
                between.drain(third / 2..between.len() - third / 2);
            }
            between.extend((last + 1..end).take(third - between.len()));
        }
        None if stack => between.extend((start..end).take(third)),
        None => {}
    }
    (entry.start..start).chain(between).chain(end..entry.end).collect()
}

/// What is shown of an entry that has no room: its first line, those that say what
/// went wrong and not only where, and in the end only the first and the last of these.
fn brief(entry: &Range<usize>, lines: &[&str], entries: &Entries) -> [Vec<usize>; 3] {
    let says = |at: &usize| {
        let body = entries.lines[*at].body;
        !is_frame(body) && matches!(rank_of(lines[*at], body), Some(Rank::Failure | Rank::Error))
    };
    let mut all: Vec<usize> = (entry.start + 1..entry.end).filter(says).collect();
    if all.len() > BRIEF {
        all.drain(1..all.len() + 1 - BRIEF);
    }
    let last = all.last().copied();
    let first = std::iter::once(entry.start);
    [
        first.clone().chain(all).collect(),
        first.clone().chain(last).collect(),
        first.collect(),
    ]
}

/// What a long output says at its start, at its end, and where something went
/// wrong or is summed up; and what that is, for the closing line. `None` when it
/// is not long, or not one to cut. `words` is `None` for an output that was cut
/// before. The numbers of the lines left out are those of `text`. The same text
/// always gives the same.
pub fn shorten(text: &str, words: Option<Words>) -> Option<(String, &'static str)> {
    // Hardly a token is longer than 40 bytes.
    let is_long = || text.len() > MIN_TOKENS && (text.len() > MIN_TOKENS * 40 || count(text) > MIN_TOKENS);
    if words.is_some() && !is_long() {
        return None;
    }
    // Leaves every line in its place.
    let clean = argus_filter::normalize_terminal(text);
    let mut lines: Vec<&str> = clean.split('\n').collect();
    if lines.last().is_some_and(|last| last.is_empty()) {
        lines.pop();
    }
    if lines.is_empty() {
        return None;
    }
    let entries = Entries::read(&lines);
    let nothing_wrong = vec![false; lines.len()];
    let mut page = Page {
        lines: &lines,
        shown: nothing_wrong.clone(),
        most: LINE[LINE.len() - 1],
    };
    let between = page.show_ends();
    if words.is_some_and(|words| !is_said(&clean, &lines, &kinds(&entries, &lines), words, &page.seen())) {
        return None;
    }
    // All of the lines, when only a few are what makes it long.
    for most in LINE {
        let mut page = Page {
            lines: &lines,
            shown: nothing_wrong.clone(),
            most,
        };
        let mut room = HEAD + MIDDLE + TAIL;
        if (0..lines.len()).all(|at| page.show(&[at], &mut room)) {
            let cut = lines.iter().any(|line| matches!(cut_line(line, most), Cow::Owned(_)));
            let what = if cut {
                "the start and the end of every very long line"
            } else {
                "every line, those that repeat counted"
            };
            return Some((page.text(&nothing_wrong), what));
        }
    }

    // What stands out in between, by its rank and in its order.
    let mut wrong = nothing_wrong;
    let mut found: Vec<(Rank, usize)> = Vec::new();
    // Many lines indented below one are a list, not what that one says.
    let is_list = |entry: &Range<usize>| entry.len() > ENTRY && !entries.is_stack(entry);
    let one_by_one = |entry: Range<usize>| match is_list(&entry) {
        true => entry.map(|at| at..at + 1).collect(),
        false => vec![entry],
    };
    let all: Vec<Range<usize>> = entries.all().into_iter().flat_map(one_by_one).collect();
    let mut others: HashSet<usize> = HashSet::new();
    for (n, entry) in all.iter().cloned().enumerate() {
        if entry.end <= between.start || entry.start >= between.end {
            continue;
        }
        let ranks = entry.clone().map(|at| rank_of(lines[at], entries.lines[at].body));
        let Some(mut rank) = ranks.flatten().min() else {
            others.insert(n);
            continue;
        };
        if rank == Rank::Error && entry.len() > 1 && entries.is_stack(&entry) {
            rank = Rank::Failure;
        }
        wrong[entry.start] = matches!(rank, Rank::Failure | Rank::Error | Rank::Warning);
        found.push((rank, n));
    }
    // `step 3 of 900: …` on each line divides nothing, but one of them can be unlike the rest.
    for many in [Rank::Part, Rank::Total] {
        if found.iter().filter(|(rank, _)| *rank == many).count() > FEW {
            others.extend(found.extract_if(.., |(rank, _)| *rank == many).map(|(_, n)| n));
        }
    }
    let of = |rank: Rank| found.iter().filter(move |(r, _)| *r == rank).map(|(_, n)| &all[*n]);
    // Where many have a word for an error, most can say that all is well, each of another
    // name: `GET /a 200 (timeout 5 s)`. Then those unlike them tell what went wrong.
    let is_marked = |rank: &Rank| matches!(rank, Rank::Failure | Rank::Error | Rank::Warning);
    let mut ranks: Vec<(Rank, usize)> = found.iter().filter(|(rank, _)| is_marked(rank)).copied().collect();
    ranks.sort_unstable();
    let marked: Vec<Range<usize>> = ranks.iter().map(|(_, n)| all[*n].clone()).collect();
    let odd_ones = unlike(&entries, &marked).into_iter().map(|n| (ranks[n].0, &marked[n]));
    let mut odd_ones: Vec<(Rank, &Range<usize>)> = odd_ones.collect();
    odd_ones.sort_by_key(|(rank, _)| *rank);
    let by_word = ranks.iter().filter(|(rank, _)| *rank != Rank::Failure).count();
    let says = |n: &&usize| !entries.lines[all[**n].start].is_blank();
    let on_most = by_word >= REST && by_word * 2 > found.len() + others.iter().filter(says).count();
    if on_most {
        for ((rank, _), entry) in ranks.iter().zip(&marked) {
            wrong[entry.start] = *rank == Rank::Failure || HAS_WARNED.is_match(entries.lines[entry.start].body);
        }
        odd_ones.iter().for_each(|(_, entry)| wrong[entry.start] = true);
    }
    let shown_of = |entry: &Range<usize>| lines_of(entry, &lines, &entries);
    // What a line says but for its numbers, and the first word of it.
    let masked = |at: usize| VARIES.replace_all(entries.lines[at].body.trim(), "0").into_owned();
    let begins = |at: usize| {
        let is_word = |word: &&str| word.chars().filter(|c| c.is_alphabetic()).count() > 1;
        let word = entries.lines[at].body.split_whitespace().take(3).find(is_word);
        word.map(|word| VARIES.replace_all(word, "0").into_owned())
    };
    // How many lines say it. What stands below a failure is not counted: where many
    // tests fail, each has the same words there.
    let usual = LazyCell::new(|| {
        let mut below = vec![false; lines.len()];
        for entry in of(Rank::Failure) {
            below[entry.start..lines.len().min(entry.end + FOLLOWS)].fill(true);
        }
        let counted: Vec<usize> = (0..lines.len()).filter(|at| !below[*at]).collect();
        let mut counts: HashMap<String, usize> = HashMap::new();
        for at in &counted {
            let of_all = masked(*at);
            let first = begins(*at).filter(|first| *first != of_all);
            for text in first.into_iter().chain([of_all]) {
                *counts.entry(text).or_default() += 1;
            }
        }
        counts.retain(|text, n| !text.is_empty() && *n >= ALIKE.max(counted.len() / ALIKE_SHARE));
        counts
    });
    // Up to the next test, or the next line of a log or of a progress.
    let follows = |entry: &Range<usize>| {
        let first = &entries.lines[entry.start];
        let is_next = |at: &usize| {
            let (line, body) = (&entries.lines[*at], entries.lines[*at].body);
            // Where each line has a time, one with a level of its own is another entry.
            line.source != first.source
                || (line.timed && (!first.timed || LEVEL.is_match(body)))
                || mark(body).is_some()
                || WENT_WELL.is_match(body)
                || usual.contains_key(&masked(*at))
                || begins(*at).is_some_and(|word| usual.contains_key(&word))
        };
        let mut after: Vec<usize> = (entry.end..lines.len())
            .take(FOLLOWS)
            .take_while(|at| !is_next(at))
            .collect();
        while after.pop_if(|at| entries.lines[*at].is_blank()).is_some() {}
        after
    };
    let mut room = MIDDLE;
    for note in of(Rank::Note) {
        page.show(&shown_of(note), &mut room);
    }
    // First those that say something the ones before did not. A traceback says it at its end.
    let said = |entry: &Range<usize>| format!("{}\n{}", masked(entry.start), masked(entry.end - 1));
    let mut told: HashSet<String> = HashSet::new();
    let mut new_ones =
        |rank: Rank| -> Vec<&Range<usize>> { of(rank).filter(|entry| told.insert(said(entry))).collect() };
    let mut share = ERRORS.min(room);
    let before = share;
    let show_all_or_brief = |page: &mut Page, entry: &Range<usize>, share: &mut usize| {
        page.show(&shown_of(entry), share)
            || (entry.len() > 1 && brief(entry, &lines, &entries).iter().any(|few| page.show(few, share)))
    };
    // The first failure with what follows it, then the others, a crash before what is said
    // in one line and that before what many lines say, then what follows those.
    let mut failures = new_ones(Rank::Failure);
    let errors = new_ones(Rank::Error);
    // Where most lines have a word for an error, the first of them need not be one.
    if failures.is_empty() && !(on_most && !odd_ones.is_empty()) {
        failures.extend(errors.first());
    }
    let place = failures.len().min(1);
    let mut seen: HashSet<String> = HashSet::new();
    let odd = odd_ones.iter().filter(|(rank, _)| on_most || *rank != Rank::Warning);
    let odd = odd.map(|(_, entry)| *entry).filter(|entry| seen.insert(said(entry)));
    failures.splice(place..place, odd);
    if let Some(others) = failures.get_mut(1..) {
        others.sort_by_key(|entry| !entries.is_stack(entry));
    }
    for (n, entry) in failures.iter().enumerate() {
        if show_all_or_brief(&mut page, entry, &mut share) && n == 0 {
            page.show(&follows(entry), &mut share);
        }
    }
    for entry in failures.iter().skip(1) {
        if page.shown[entry.start] {
            page.show(&follows(entry), &mut share);
        }
    }
    for entry in errors {
        show_all_or_brief(&mut page, entry, &mut share);
    }
    room -= before - share;
    let odd = unlike(&entries, &all).into_iter().filter(|n| others.contains(n));
    let odd: Vec<&Range<usize>> = odd.map(|n| &all[n]).collect();
    let (parts, totals): (Vec<_>, Vec<_>) = (of(Rank::Part).collect(), of(Rank::Total).collect());
    for (entries, most) in [(&parts, PARTS), (&totals, TOTALS), (&odd, UNLIKE)] {
        let mut share = most.min(room);
        let before = share;
        for entry in entries {
            page.show(&shown_of(entry), &mut share);
        }
        room -= before - share;
    }
    let odd_ones = odd_ones.into_iter().map(|(_, entry)| entry);
    for entry in odd_ones.chain(new_ones(Rank::Warning)).chain(&marked) {
        page.show(&shown_of(entry), &mut room);
    }
    page.close_gaps();
    for (at, wrong) in wrong.iter_mut().enumerate() {
        *wrong &= !page.shown[at];
    }
    // Of errors and warnings the line of each gap says how many it has.
    let what = if odd.iter().all(|entry| page.shown[entry.start]) {
        "the first and the last lines of a long output, and those in between that look like an error, a warning or a total, or are unlike the rest"
    } else {
        "the first and the last lines of a long output, those in between that look like an error, a warning or a total, and some of those unlike the rest"
    };
    Some((page.text(&wrong), what))
}

/// What Codex writes into an output that it cut itself.
static CUT_BY_CODEX: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?m)^Warning: truncated output \(original token count: \d+\)|\u{2026}\d+ (?:tokens|chars) truncated\u{2026}",
    )
});

/// [`shorten`] with the closing line, which says where the whole output is: in the
/// file that `keep` puts it into, or had by running the command again. One that names
/// a secret is in no file, and stays whole.
pub(crate) fn closed(text: &str, words: Option<Words>, keep: impl FnOnce(&str) -> Option<PathBuf>) -> Option<String> {
    if words.is_some_and(|words| words.secret) {
        return None;
    }
    let (short, what) = shorten(text, words)?;
    let file = keep(text).map(|path| match CUT_BY_CODEX.is_match(text) {
        true => format!("{} (what Codex left of it)", path.display()),
        false => path.display().to_string(),
    });
    Some(wrapped::closed(&short, what, count(text), file.as_deref()).0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Those of a command that says nothing of its output.
    const PLAIN: Option<Words> = Some(Words {
        reads: false,
        commits: false,
        secret: false,
    });

    fn cut(text: &str) -> String {
        let (short, _) = shorten(text, PLAIN).unwrap_or_else(|| panic!("stays whole: {text:.300}"));
        agrees(text, &short);
        assert!(count(&short) <= HEAD + MIDDLE + TAIL + 200, "{} tokens", count(&short));
        assert_eq!(shorten(text, PLAIN).unwrap().0, short, "the same every time");
        assert_eq!(shorten(text, None).unwrap().0, short, "also when it was decided before");
        assert_eq!(shorten(&short, PLAIN), None, "not cut again");
        short
    }

    fn stays_whole(text: &str) {
        assert!(count(text) > MIN_TOKENS, "{} tokens are no long output", count(text));
        assert_eq!(shorten(text, PLAIN), None);
    }

    /// Walks through a shortened output: every line is the next one of the whole
    /// output, and every line in place of others says which ones they are.
    fn agrees(whole: &str, short: &str) {
        static GAP: LazyLock<Regex> = LazyLock::new(|| {
            regex(r"^argus: lines? (\d+)(?:-(\d+))? left out(?: \((\d+) lines(?:, \d+ of them looks? like .*)?\))?$")
        });
        static REPEATS: LazyLock<Regex> = LazyLock::new(|| regex(r"^argus: the line above repeats (\d+) more times$"));
        static PIECE: LazyLock<Regex> = LazyLock::new(|| regex(r"^(?s)(.*)\[argus: (\d+) characters left out\](.*)$"));
        let clean = argus_filter::normalize_terminal(whole);
        let lines: Vec<&str> = clean.lines().collect();
        let number = |text: &str| text.parse::<usize>().unwrap();
        let mut at = 0;
        for line in short.lines() {
            if let Some(gap) = GAP.captures(line) {
                let first = number(&gap[1]);
                let last = gap.get(2).map_or(first, |last| number(last.as_str()));
                assert_eq!(first, at + 1, "{line}");
                assert_eq!(gap.get(3).map_or(1, |n| number(n.as_str())), last + 1 - first, "{line}");
                at = last;
            } else if let Some(more) = REPEATS.captures(line) {
                for _ in 0..number(&more[1]) {
                    assert_eq!(lines[at], lines[at - 1]);
                    at += 1;
                }
            } else if let Some(piece) = PIECE.captures(line) {
                assert!(lines[at].starts_with(&piece[1]) && lines[at].ends_with(&piece[3]));
                let shown = piece[1].chars().count() + piece[3].chars().count();
                assert_eq!(lines[at].chars().count(), shown + number(&piece[2]));
                at += 1;
            } else {
                assert_eq!(line, lines[at], "line {}", at + 1);
                at += 1;
            }
        }
        assert_eq!(at, lines.len(), "all of the lines are told of");
    }

    fn numbered(lines: Range<usize>, line: impl Fn(usize) -> String) -> String {
        lines.map(|n| line(n) + "\n").collect()
    }

    /// The build of a tool that nothing in Argus reads.
    fn build_log() -> String {
        let step = |n: usize| {
            format!(
                "[{n}/900] Packing panel_{n}.bin from {} parts ({} ms)",
                n % 17 + 2,
                n * 7 % 900
            )
        };
        format!(
            "Loading the plan from plant.toml\nUsing 8 workers\n{}error: panel_412 does not fit: 3 parts are left over\n    in shelf 11, row 4\n{}warning: panel_655 has no label\n{}Packed 899 of 900 panels in 41.2 s\nBuild failed: 1 error, 1 warning\n",
            numbered(1..412, step),
            numbered(412..655, step),
            numbered(655..901, step)
        )
    }

    fn server_log() -> String {
        numbered(0..1000, |n| {
            let time = format!("2026-03-04T10:{:02}:{:02}.{:03}Z", n / 60 % 60, n % 60, n % 1000);
            match n {
                350 => format!(
                    "{time} ERROR orders: could not settle invoice 8812\n  at settle (/srv/app/billing.js:41:9)\n  at run (/srv/app/queue.js:12:3)"
                ),
                500..=560 => format!("{time} WARN  db: pool is at its limit, waited {n} ms"),
                _ => format!("{time} INFO  http: GET /orders/{n} 200 in {} ms", n % 90),
            }
        })
    }

    fn table() -> String {
        let row = |n: usize| {
            format!(
                "{n:>5}  customer_{n:<6}  {:>10}.{:02}  2026-03-{:02}  paid",
                n * 37,
                n % 100,
                n % 28 + 1
            )
        };
        format!(
            "   id  customer             total  date        state\n-----  ---------------  ----------  ----------  -----\n{}(500 rows)\n",
            numbered(1..501, row)
        )
    }

    const TRACE: &str = "Traceback (most recent call last):\n  File \"/srv/app/load.py\", line 88, in <module>\n    main()\n  File \"/srv/app/load.py\", line 71, in main\n    write(batch)\n  File \"/srv/app/store.py\", line 19, in write\n    raise StoreError(f\"shelf {shelf} is full\")\nstore.StoreError: shelf 11 is full\n";

    fn with_a_traceback() -> String {
        let batch = |n: usize| format!("batch {n}: 128 rows written to the warehouse");
        numbered(1..400, batch) + TRACE + &numbered(400..800, batch) + "799 batches written, 1 lost\n"
    }

    /// 240,000 bytes in one line.
    fn huge_line() -> String {
        let line: String = (0..40_000).map(|n| format!(" p{n:04x}")).collect();
        format!("loading\n{line}\ndone\n")
    }

    fn waiting() -> String {
        "waiting for the lock of shelf 11 to be free again\n".repeat(900) + "got it\n"
    }

    /// The build log as Codex sends it when it is over its budget.
    fn cut_by_codex() -> String {
        let text = build_log();
        let middle = text.find("[300/900]").unwrap()..text.find("[600/900]").unwrap();
        format!(
            "Warning: truncated output (original token count: 24011)\nTotal output lines: 907\n\n{}[3\u{2026}9120 tokens truncated\u{2026}ms)\n{}",
            &text[..middle.start],
            &text[middle.end..]
        )
    }

    /// Tests of which one failed, among others with an error in their names.
    fn of_a_runner() -> String {
        let well = |n: usize| format!("\u{2713} {} ({} ms)", called(n), n % 90);
        let failed = "\u{2715} refund total (3 ms)\n  Expected: 12.30\n  Received: 12.31\n";
        numbered(1..600, well) + failed + &numbered(600..900, well)
    }

    /// The log of a server with a long stack, which says at its end what caused it.
    fn with_a_cause() -> String {
        let line = |n: usize| format!("10:{:02}:{:02} INFO  GET /orders/{n} 200", n / 60 % 60, n % 60);
        let frame = |n: usize| format!("\tat org.shop.step{n}.Handler.run(Handler.java:{n})");
        [
            numbered(1..400, line),
            "10:06:40 ERROR could not start\norg.shop.StartFailed: orders\n".to_string(),
            numbered(1..30, frame),
            "Caused by: org.postgres.Refused: no column total_cents\n".to_string(),
            numbered(30..50, frame),
            numbered(400..800, line),
        ]
        .concat()
    }

    /// The files of a merge: two of them were changed on both sides.
    fn of_a_merge() -> String {
        let state = |n: usize| if n % 300 == 299 { "UU" } else { " M" };
        numbered(1..800, |n| format!("{} services/step{}/file{n}.py", state(n), n % 10))
    }

    /// What was done on many machines, with words for an error in each line. One was not
    /// reached.
    fn of_many_machines() -> String {
        let done = |n: usize| format!("{} : ok=12 changed=3 unreachable=0 failed=0", name(n));
        let not_reached = "stamp-refund : ok=2 changed=0 unreachable=1 failed=0\n";
        numbered(1..400, done) + not_reached + &numbered(400..800, done)
    }

    /// What runs in a cluster. One of them is not ready, which only its share says.
    fn of_a_cluster() -> String {
        let runs = |n: usize| format!("shop-{:x}   1/1   Running   0   {}d", n * 7_919 + 65_537, n % 40 + 1);
        numbered(1..400, runs) + "shop-1f3a9   0/1   Running   0   3d\n" + &numbered(400..800, runs)
    }

    /// A conversation that goes on after an update sends what it sent before: the
    /// provider has that in its cache. Never change these: what is new gets a bit of
    /// its own in the stored decisions.
    #[test]
    fn what_is_shown_is_the_same_in_every_version() {
        let hash = |text: String| {
            let sent = closed(&text, None, |_| None).unwrap();
            blake3::hash(sent.as_bytes()).to_hex()[..10].to_string()
        };
        let all = [
            build_log(),
            server_log(),
            table(),
            with_a_traceback(),
            huge_line(),
            waiting(),
            cut_by_codex(),
            of_a_runner(),
            with_a_cause(),
            of_a_merge(),
            of_many_machines(),
            of_a_cluster(),
        ];
        if let Some(dir) = std::env::var_os("ARGUS_SAMPLES") {
            for (n, text) in all.iter().enumerate() {
                std::fs::write(
                    PathBuf::from(&dir).join(format!("{n}.txt")),
                    closed(text, None, |_| None).unwrap(),
                )
                .unwrap();
            }
        }
        assert_eq!(
            all.map(hash),
            [
                "2b56f94df8",
                "a940a34c5d",
                "e5aebc1958",
                "398af6c372",
                "193cd90cf2",
                "9c2d06da31",
                "9dcfffbcc9",
                "06ea83abef",
                "debf25c5b5",
                "233bd88cbb",
                "72c7e3a84c",
                "067e81d35b"
            ]
        );
    }

    #[test]
    fn a_build_log_keeps_its_start_its_end_and_what_went_wrong() {
        let text = build_log();
        let short = cut(&text);
        assert!(short.starts_with("Loading the plan from plant.toml\nUsing 8 workers\n[1/900] Packing"));
        assert!(short.ends_with("Packed 899 of 900 panels in 41.2 s\nBuild failed: 1 error, 1 warning\n"));
        assert!(short
            .contains("\nerror: panel_412 does not fit: 3 parts are left over\n    in shelf 11, row 4\nargus: lines "));
        assert!(short.contains("\nwarning: panel_655 has no label\n"));
        // It is not said that something went wrong where nothing did.
        assert!(!short.contains("of them look"), "{short}");
        // A shorter one is not touched.
        assert_eq!(shorten(&numbered(1..60, |n| format!("Packing panel {n}")), PLAIN), None);
        assert_eq!(shorten("", PLAIN), None);
    }

    #[test]
    fn the_log_of_a_server_keeps_each_kind_of_error() {
        let short = cut(&server_log());
        assert!(short
            .contains("ERROR orders: could not settle invoice 8812\n  at settle (/srv/app/billing.js:41:9)\n  at run"));
        assert!(short.contains("WARN  db: pool is at its limit, waited 500 ms"));
        // Of sixty warnings alike some are shown; the gap says how many are in it.
        assert!(short.contains("look like errors or warnings)"), "{short}");
        assert!(short.contains("GET /orders/0 200") && short.contains("GET /orders/999 200"));
    }

    #[test]
    fn a_table_keeps_its_head_and_its_end() {
        let short = cut(&table());
        assert!(short.starts_with("   id  customer             total  date        state\n-----"));
        assert!(short.contains("\n    1  customer_1 ") && short.contains("\n  500  customer_500 "));
        assert!(short.ends_with("(500 rows)\n"));
    }

    #[test]
    fn a_traceback_in_the_middle_is_shown() {
        let short = cut(&with_a_traceback());
        assert!(short.contains(TRACE), "{short}");
        assert!(short.ends_with("799 batches written, 1 lost\n"));
    }

    /// A name of its own in letters: names that differ in their numbers count as the same.
    fn name(n: usize) -> String {
        let words = [
            "shelf", "invoice", "order", "label", "panel", "price", "ledger", "queue", "crate", "stamp",
        ];
        format!("{}-{}-{}", words[n % 10], words[n / 10 % 10], words[n / 100 % 10])
    }

    /// What a test is called: one in eight has a word for an error in its name.
    fn called(n: usize) -> String {
        let does = [
            "adds the",
            "keeps the",
            "returns an error without the",
            "sorts the",
            "rounds the",
            "sends the",
            "fails on an unknown",
            "drops the",
        ][n % 8];
        let words = [
            "shelf", "invoice", "order", "label", "panel", "price", "ledger", "queue", "rate",
        ];
        format!("{} {does} {} {n}", words[n % 9], words[(n * 7 + 3) % 9])
    }

    #[test]
    fn the_test_that_failed_is_shown_whatever_the_others_are_called() {
        let snake = |n: usize| called(n).replace(' ', "_");
        let why = "      Expected: 12.30\n      Received: 12.31";
        // Each line of a test that went well, and those of the one that did not.
        type Line = Box<dyn Fn(usize) -> String>;
        let runs: [(&str, Line, String); 16] = [
            (
                "bun",
                Box::new(|n| format!("(pass) shop > {} [0.{:02}ms]", called(n), n % 90)),
                format!("37 |   const refund = settle(order);\nerror: expect(received).toBe(expected)\n{why}\n(fail) refund > refund total [0.31ms]\n"),
            ),
            (
                "dotnet",
                Box::new(move |n| format!("  Passed Shop.Tests.{} [{} ms]", snake(n), n % 90)),
                format!("  Failed Shop.Tests.Refund_total [3 ms]\n  Error Message:\n{why}\n"),
            ),
            (
                "robot",
                Box::new(|n| format!("{:<68}  | PASS |\n{}", called(n), "-".repeat(78))),
                format!("{:<68}  | FAIL |\n{why}\n{}\n", "Refund total", "-".repeat(78)),
            ),
            (
                "ctest",
                Box::new(move |n| {
                    let name = snake(n);
                    format!("        Start {n:3}: {name}\n{n:3}/900 Test #{n}: {name:.<50}   Passed    0.{:02} sec", n % 90)
                }),
                format!("        Start 600: refund_total\n600/900 Test #600: refund_total ....................***Failed    0.02 sec\n{why}\n"),
            ),
            (
                "turbo",
                Box::new(|n| format!("web:test:     \u{2713} {} ({} ms)", called(n), n % 90)),
                format!("web:test:     \u{2715} refund total (3 ms)\nweb:test: {why}\n"),
            ),
            (
                "mix",
                Box::new(|n| format!("  * test {} ({}.{}ms) [L#{n}]", called(n), n % 9, n % 10)),
                format!("  * test refund total (3.1ms) [L#41]\n\n  1) test refund total (Shop.RefundTest)\n{why}\n"),
            ),
            (
                "go",
                Box::new(move |n| {
                    let name = snake(n);
                    format!("=== RUN   Test{name}\n--- PASS: Test{name} (0.{:02}s)", n % 90)
                }),
                format!("=== RUN   TestRefundTotal\n    refund_test.go:41: refund total\n{why}\n--- FAIL: TestRefundTotal (0.00s)\n"),
            ),
            (
                "nextest",
                Box::new(move |n| format!("        PASS [   0.0{:02}s] shop::orders {}", n % 90, snake(n))),
                format!("        FAIL [   0.012s] shop::refund refund_total\n{why}\n"),
            ),
            (
                "cargo",
                Box::new(move |n| format!("test orders::{} ... ok", snake(n))),
                format!("test refund::refund_total ... FAILED\n{why}\n"),
            ),
            (
                "pytest",
                Box::new(move |n| format!("tests/test_orders.py::test_{} PASSED [{:3}%]", snake(n), n / 9)),
                format!("tests/test_refund.py::test_refund_total FAILED [ 66%]\n{why}\n"),
            ),
            (
                "tap",
                Box::new(|n| format!("ok {n} - {}", called(n))),
                format!("not ok 600 - refund total\n{why}\n"),
            ),
            (
                "gtest",
                Box::new(move |n| {
                    let name = snake(n);
                    format!("[ RUN      ] Shop.{name}\n[       OK ] Shop.{name} ({} ms)", n % 90)
                }),
                format!("[ RUN      ] Shop.refund_total\nrefund_test.cc:41: Failure\n{why}\n[  FAILED  ] Shop.refund_total (0 ms)\n"),
            ),
            (
                "xcodebuild",
                Box::new(move |n| {
                    let name = snake(n);
                    format!("Test Case '-[Shop {name}]' started.\nTest Case '-[Shop {name}]' passed (0.0{:02} seconds).", n % 90)
                }),
                format!("Test Case '-[Shop refund_total]' started.\n/w/Refund.swift:41: error: -[Shop refund_total] :\n{why}\nTest Case '-[Shop refund_total]' failed (0.012 seconds).\n"),
            ),
            (
                "surefire",
                Box::new(move |n| {
                    let name = snake(n);
                    format!("[INFO] Running shop.{name}\n[INFO] Tests run: 3, Failures: 0, Errors: 0, Skipped: 0, Time elapsed: 0.0{:02} s - in shop.{name}", n % 90)
                }),
                format!("[INFO] Running shop.RefundTest\n[ERROR] Tests run: 3, Failures: 1, Errors: 0, Skipped: 0, Time elapsed: 0.012 s <<< FAILURE! - in shop.RefundTest\n[ERROR] refundTotal  Time elapsed: 0.002 s  <<< FAILURE!\n{why}\n"),
            ),
            (
                "playwright",
                Box::new(|n| format!("  \u{2713}  {n} [chromium] \u{203a} shop.spec.ts:{n}:3 \u{203a} {} (1.{}s)", called(n), n % 9)),
                format!("  \u{2718}  600 [chromium] \u{203a} refund.spec.ts:41:3 \u{203a} refund total (1.2s)\n{why}\n"),
            ),
            (
                "tox",
                Box::new(|n| format!("test_{n} ({}) ... ok", called(n))),
                format!("test_refund_total (shop.tests.RefundTest) ... FAIL\n{why}\n"),
            ),
        ];
        for (name, well, failed) in runs {
            for at in [420, 600, 840] {
                let text = format!(
                    "Starting\n{}{failed}{}899 went well, 1 did not\n",
                    numbered(1..at, &well),
                    numbered(at..900, &well)
                );
                assert!(shorten(&text, PLAIN).is_some(), "{name}, {at}: stays whole");
                let short = cut(&text);
                let mut named = failed.lines().filter(|line| line.to_lowercase().contains("refund"));
                let head = named.next_back().unwrap();
                assert!(short.contains(head), "{name}, {at}: {short}");
                assert!(short.contains("Received: 12.31"), "{name}, {at}: {short}");
            }
        }
    }

    #[test]
    fn how_a_program_ended_is_shown() {
        let at = |n: usize| format!("10:{:02}:{:02}", n / 60 % 60, n % 60);
        let compose = |n: usize| format!("api-1  | 2026-03-04T{}Z INFO  GET /orders/{n} 200 {} ms", at(n), n % 90);
        let journal = |n: usize| format!("Mar 04 {} box shop[812]: GET /orders/{n} 200 {} ms", at(n), n % 90);
        let nginx = "web-1  | 2026/03/04 10:06:40 [emerg] 1#1: host not found in upstream \"payments\" in /etc/nginx/conf.d/default.conf:12\nweb-1 exited with code 1\n";
        let killed = "Mar 04 10:06:40 box shop[812]: payments: no route to host, giving up after 5 tries\nMar 04 10:06:40 box systemd[1]: shop.service: Main process exited, code=dumped, status=11/SEGV\n";
        let text = |line: &dyn Fn(usize) -> String, middle: &str| {
            format!(
                "Attaching\n{}{middle}{}",
                numbered(1..400, line),
                numbered(400..800, line)
            )
        };
        for (text, middle) in [(text(&compose, nginx), nginx), (text(&journal, killed), killed)] {
            let short = cut(&text);
            for line in middle.lines() {
                assert!(short.contains(line), "{line}\n{short}");
            }
        }
        // One that ended well is not among the errors.
        let well = text(&compose, "web-1 exited with code 0\n");
        assert!(!cut(&well).contains("look like errors"));
    }

    #[test]
    fn a_line_unlike_the_rest_is_shown() {
        let words = [
            "shelf", "invoice", "order", "label", "panel", "price", "ledger", "queue",
        ];
        let file = |n: usize| format!("services/{}/file{n}.py", words[n % 7]);
        let hex = |n: usize| format!("{:x}", n * 7_919 + 65_537);
        let runs: [(&dyn Fn(usize) -> String, &str); 15] = [
            // Files that two branches changed, and one that is gone.
            (&|n| format!(" M {}", file(n)), "UU services/order/total.py"),
            (&|n| format!("M\t{}", file(n)), "D\tservices/order/total.py"),
            (
                &|n| format!("Auto-merging {}", file(n)),
                "CONFLICT (content): Merge in services/order/total.py",
            ),
            // What a copy would delete.
            (&|n| file(n), "deleting production.sqlite"),
            // A state in the middle of a table, and one at its end.
            (
                &|n| format!("shop-{}   1/1   Running   0   {n}d", hex(n)),
                "shop-1f3a9   1/1   Pending   0   3d",
            ),
            (
                &|n| format!("{n:>5}  customer_{n:<6}  {}.20  paid", n * 37),
                "  412  customer_412     15244.20  disputed",
            ),
            // One answer among a thousand of a server.
            (
                &|n| format!("10.0.0.7 - \"GET /orders/{n} HTTP/1.1\" 200 {}", n * 13),
                "10.0.0.7 - \"GET /orders/8812 HTTP/1.1\" 404 12",
            ),
            // A value alone says it: a share, and one with its name in front.
            (
                &|n| format!("shop-{}   1/1   Running   0   {n}d", hex(n)),
                "shop-1f3a9   0/1   Running   0   3d",
            ),
            (
                &|n| format!("{} rc=0 after {n} ms", file(n)),
                "services/order/refund.py rc=1 after 12 ms",
            ),
            (
                &|n| format!("shelf {} in-step:true at {n}", hex(n)),
                "shelf 1f3a9 in-step:false at 12",
            ),
            (
                &|n| format!("{n} step{}=\"on\" for {n} s", n % 90),
                "412 step41=\"off\" for 12 s",
            ),
            (
                &|n| format!("rolled out {} replicas=3/3 in {n} s", hex(n)),
                "rolled out 1f3a9 replicas=1/3 in 12 s",
            ),
            // Or a name, where the others all have the same.
            (
                &|n| format!("node-{}   v1.4.2   Ready   {n}d", hex(n)),
                "node-1f3a9   v1.3.9   Ready   12d",
            ),
            (
                &|n| format!("{}.{}   active+clean   {n}", n % 7, hex(n)),
                "3.1f3a9   active+clean+inconsistent   12",
            ),
            (
                &|n| format!("disk {} in_sync after {n} ms", hex(n)),
                "disk 1f3a9 out_of_sync after 12 ms",
            ),
        ];
        for (line, odd) in runs {
            for at in [300, 500, 800] {
                let text = format!("{}{odd}\n{}", numbered(1..at, line), numbered(at..1_100, line));
                let short = cut(&text);
                assert!(short.contains(odd), "{odd}, {at}: {short}");
            }
        }
        // One of many steps, with what it says below.
        let odd = "step 450 of 900: tide at noon ... not the same\n      wanted 4.10\n      have   4.70\n      tide.lua line 17\n";
        let well = |n: usize| format!("step {n} of 900: {} ... fine", called(n));
        let short = cut(&format!(
            "{}{odd}{}899 fine, 1 not the same\n",
            numbered(1..450, well),
            numbered(451..900, well)
        ));
        assert!(short.contains(odd), "{short}");
        // Of many there is room for a few, and the closing line says so.
        let pods = |n: usize| {
            let ready = usize::from(!n.is_multiple_of(40));
            format!("shop-{}   {ready}/1   Running   0   {n}d", hex(n))
        };
        let (short, what) = shorten(&numbered(1..1_100, pods), PLAIN).unwrap();
        assert!((4..27).contains(&short.matches("   0/1   ").count()), "{short}");
        assert!(what.ends_with("some of those unlike the rest"), "{what}");
        // In an output of which every line begins in its own way nothing is.
        let entries = |text: &str| {
            let lines: Vec<&str> = text.lines().collect();
            let entries = Entries::read(&lines);
            unlike(&entries, &entries.all()).len()
        };
        let own = numbered(0..500, |n| format!("{} {} {}", hex(n), called(n), words[n % 8]));
        assert_eq!(entries(&own), 0);
        assert_eq!(entries(&numbered(0..500, |n| format!("Packing panel {n}"))), 0);
    }

    #[test]
    fn a_line_told_three_times_takes_the_room_of_one() {
        // Where there is no room for the first of them, there is none for the last.
        let line = |n: usize| {
            let of = (0..60).map(|k| name(n * 7 + k)).collect::<Vec<_>>().join(" ");
            let line = format!("ERROR {} waits for {of}\n", name(n));
            line.repeat(3)
        };
        cut(&(0..300).map(line).collect::<String>());
    }

    #[test]
    fn an_error_is_shown_where_other_lines_only_have_a_word_for_one() {
        let runs: [(&dyn Fn(usize) -> String, &str); 4] = [
            (
                &|n| format!("No syntax errors detected in src/{}.php", name(n)),
                "PHP Parse error:  syntax error, unexpected token \";\" in src/refund.php on line 41",
            ),
            (
                &|n| format!("GET /shelves/{} 200 in {n} ms (timeout 5 s)", name(n)),
                "packages/refund: 3 type errors",
            ),
            (
                &|n| format!("sized {}.png to 640 \u{d7} 480", name(n)),
                "Error: the format of this image is not supported",
            ),
            // But for its numbers it reads as the others do.
            (
                &|n| format!("web-{n} : ok=12 changed=3 unreachable=0 failed=0"),
                "web-412 : ok=12 changed=3 unreachable=1 failed=0",
            ),
        ];
        for (line, odd) in runs {
            for (at, share) in [(300, 1), (800, 1), (500, 3)] {
                let line = |n: usize| match n % share {
                    0 => line(n),
                    _ => format!("Packing panel {n}"),
                };
                let short = cut(&format!(
                    "{}{odd}\n{}",
                    numbered(1..at, line),
                    numbered(at..1_100, line)
                ));
                assert!(short.contains(odd), "{odd}, {at}: {short}");
                // A word that is on each line says of none that something went wrong.
                assert!(share > 1 || !short.contains("look like errors"), "{short}");
            }
        }
        // Tests that failed and lines with the level of a warning are counted, however many
        // they are.
        let counted: [&dyn Fn(usize) -> String; 2] = [&|n| format!("\u{2715} {} ({n} ms)", name(n)), &|n| {
            format!("WARN {} took {n} ms", name(n))
        }];
        for line in counted {
            let short = cut(&numbered(1..1_100, line));
            assert!(short.contains("look like errors"), "{short}");
        }
        let rank = |line: &str| rank_of(line, line);
        for well in [
            "No syntax errors detected in a.php",
            "apps/shop: No ESLint warnings or errors",
            "a.epub: no errors or warnings",
            "GET /orders/12: no error, 3 rows",
            "self-test 4 completed without error at 12:00",
            "built a.ts without type errors",
            "no error - going on",
            "sized a.png to 640 \u{d7} 480",
            "speed: \u{d7}2",
        ] {
            assert_eq!(rank(well), None, "{well}");
        }
        for wrong in [
            "worker 0 upload failed",
            "GPU 0 allocation failed",
            "shard 0 has errors",
            "release 2.0 build failed",
            "part 0 upload failed, 3 left",
            "pool 0 connection failures: 12",
            "worker 0 error: peer reset",
            "there is no error handler for this parcel",
            "it goes on without error handling",
            "no answer: error 500",
            "No of errors: 12",
            "No of failures   3",
            "no matching errors file",
        ] {
            assert_eq!(rank(wrong), Some(Rank::Error), "{wrong}");
        }
        // The levels in the logs of Node.
        let log = |level: u8| format!("{{\"level\":{level},\"time\":1766600000123,\"msg\":\"order 8812\"}}");
        assert_eq!(rank(&log(30)), None);
        assert_eq!(rank(&log(40)), Some(Rank::Warning));
        assert_eq!(rank(&log(50)), Some(Rank::Failure));
        for failed in [
            "\u{d7} adds the total",
            "web |  \u{d7} adds the total",
            "\u{2502}  \u{251c}\u{2500} \u{d7} adds the total",
            "- \u{d7} 2 parts make a whole",
            "adds the total ....... \u{d7}",
            "lint \u{d7}",
        ] {
            assert_eq!(rank(failed), Some(Rank::Failure), "{failed}");
        }
    }

    #[test]
    fn a_long_stack_keeps_what_caused_it() {
        let frames = |lines: Range<usize>, frame: &dyn Fn(usize) -> String| numbered(lines, frame);
        let java =
            |n: usize| format!("\tat org.shop.proxy{n}.Handler.invoke(Handler.java:{n}) ~[shop-6.1.4.jar:6.1.4]");
        let python =
            |n: usize| format!("  File \"/srv/shop/step{n}.py\", line {n}, in run\n    return self.next(order)");
        let node = |n: usize| format!("    at Step{n}.run (/srv/shop/node_modules/step{n}/index.js:{n}:9)");
        let net = |n: usize| format!("   at Shop.Step{n}.Run(Order order) in /srv/shop/Step{n}.cs:line {n}");
        let cause = "column o.total_cents of table orders is not there";
        let stacks = [
            format!(
                "org.shop.StartFailed: could not start\n{}Caused by: org.shop.NoRepository: 'orders'\n{}\t... 28 common frames omitted\nCaused by: org.postgres.Refused: {cause}\n{}\t... 41 common frames omitted\n",
                frames(1..35, &java),
                frames(50..62, &java),
                frames(70..78, &java)
            ),
            format!(
                "Traceback (most recent call last):\n{}postgres.NoColumn: {cause}\n\nThe above exception was the direct cause of the following exception:\n\nTraceback (most recent call last):\n{}shop.OrderFailed: order 8812 could not be settled\n",
                frames(1..13, &python),
                frames(20..30, &python)
            ),
            format!(
                "Error: order 8812 could not be settled\n{}    at main (/srv/shop/main.js:12:3) {{\n  [cause]: Error: {cause}\n{}}}\n",
                frames(1..12, &node),
                frames(20..33, &|n| format!("  {}", node(n)))
            ),
            format!(
                "Unhandled exception. System.InvalidOperationException: order 8812 could not be settled\n ---> Postgres.Exception (0x80004005): 42703: {cause}\n{}   --- End of inner exception stack trace ---\n{}",
                frames(1..11, &net),
                frames(20..30, &net)
            ),
        ];
        let step = |n: usize| format!("[{n}/900] Packing panel_{n}.bin ({} ms)", n * 7 % 900);
        for stack in stacks {
            let text = format!("{}{stack}{}", numbered(1..400, step), numbered(400..900, step));
            let short = cut(&text);
            assert!(short.contains(cause), "{short}");
            assert!(short.contains(stack.lines().next().unwrap()), "{short}");
        }
    }

    #[test]
    fn a_stack_with_no_room_for_it_says_at_least_what_went_wrong() {
        let modules = "/srv/shop/node_modules/.pnpm/next@15.1.0_@babel+core@7.26.0_react-dom@19.0.0_react@19.0.0__react@19.0.0/node_modules/next/dist/compiled/next-server";
        let frame =
            |n: usize| format!("    at async Step{n}.handleRequest ({modules}/app-page.runtime.dev.js:{n}:97{n})");
        let error = "PostgresError: column \"total_cents\" of relation \"orders\" does not exist";
        let cause = "  [cause]: Error: the migration 0042_totals has not run";
        let stack = format!(
            "{error}\n{}{cause}\n{}",
            numbered(10..30, frame),
            numbered(30..50, frame)
        );
        let line = |n: usize| format!(" GET /orders/{n} 200 in {} ms", n % 90);
        // Also after some that are short.
        for before in [0, 8] {
            let short_ones = numbered(0..before, |n| {
                format!("Error: label {n} has no printer\n    at print (/srv/shop/print.js:{n}:1)")
            });
            let text = format!(
                "{}{short_ones}{}{stack}{}",
                numbered(1..200, line),
                numbered(200..300, line),
                numbered(300..600, line)
            );
            let short = cut(&text);
            assert!(short.contains(error) && short.contains(cause), "{before}: {short}");
        }
    }

    #[test]
    fn a_list_below_a_heading_is_read_line_by_line() {
        type Line<'a> = &'a dyn Fn(usize) -> String;
        let lists: [(&str, Line, Line); 3] = [
            (
                "Checking 440 files",
                &|n| format!("  ok    data/panel_{n}.bin: {} parts", n % 17 + 2),
                &|n| format!("  FAIL  data/panel_{n}.bin: {} parts are left over", n % 5 + 1),
            ),
            (
                "Loading fixtures",
                &|n| format!("\tLoaded fixture orders_{n}.json ({} rows)", n * 7 % 90),
                &|n| format!("\tERROR fixture orders_{n}.json has no rows"),
            ),
            (
                "Orders",
                &|n| format!("    \u{2713} settles order {n} ({} ms)", n % 90),
                &|n| format!("    \u{2717} settles order {n} twice"),
            ),
        ];
        for (heading, well, failed) in lists {
            let is_bad = |n: usize| n % 55 == 30;
            let line = |n: usize| if is_bad(n) { failed(n) } else { well(n) };
            let short = cut(&format!("{heading}\n{}Done, 8 are bad\n", numbered(0..440, line)));
            for n in (0..440).filter(|n| is_bad(*n)) {
                assert!(short.contains(&failed(n)), "{heading}, {n}: {short}");
            }
        }
    }

    /// `gh run view --log` has the job, the step and a time in front of each line.
    #[test]
    fn a_log_of_a_job_shows_the_test_that_failed_and_why() {
        let in_a_job = |text: &str| {
            let line = |(n, line): (usize, &str)| {
                format!(
                    "test (20.x)\tRun npm test\t2026-03-04T10:{:02}:{:02}.1234567Z {line}\n",
                    n / 60 % 60,
                    n % 60
                )
            };
            text.lines().enumerate().map(line).collect::<String>()
        };
        let failed = "FAIL src/refund.test.js\n  \u{25cf} refund \u{203a} rounds the total\n\n    expect(received).toBe(expected)\n\n    Expected: 12.30\n    Received: 12.31\n\n      at Object.toBe (src/refund.test.js:41:23)\n";
        let well = |n: usize| format!("PASS src/{}.test.js ({} ms)", called(n).replace(' ', "_"), n % 90);
        let text = in_a_job(&format!(
            "{}{failed}{}Tests: 1 failed, 899 passed\n",
            numbered(0..300, well),
            numbered(300..500, well)
        ));
        let short = cut(&text);
        for line in [
            "FAIL src/refund.test.js",
            "rounds the total",
            "Expected: 12.30",
            "Received: 12.31",
            "refund.test.js:41:23",
        ] {
            assert!(short.contains(line), "{line}: {short}");
        }
    }

    #[test]
    fn what_a_check_says_below_its_line_is_shown() {
        let step = |n: usize| {
            let dots = ".".repeat(12 + n % 20);
            format!(
                "        Start {n:>3}: {name}\n{n:>3}/170 Test #{n}: {name} {dots}   Passed    0.02 sec",
                name = called(n).replace(' ', "_")
            )
        };
        let failed = "        Start 112: refund_test\n112/170 Test #112: refund_test ...............***Failed    0.03 sec\n[ RUN      ] Refund.Total\n/w/refund_test.cpp:41: Failure\nExpected equality of these values:\n  total(12)\n    Which is: 12.31\n  12.30\n[  FAILED  ] Refund.Total (0 ms)\n";
        let text = format!(
            "Test project /w/build\n{}{failed}{}\n99% tests passed, 1 tests failed out of 170\n",
            numbered(1..112, step),
            numbered(113..171, step)
        );
        let short = cut(&text);
        for line in failed.lines().skip(1) {
            assert!(short.contains(line), "{line}: {short}");
        }
    }

    #[test]
    fn a_date_alone_makes_no_log() {
        let reads = Some(Words {
            reads: true,
            ..Words::default()
        });
        let day = |n: usize| format!("2026-{:02}-{:02}", n % 12 + 1, n % 28 + 1);
        let files: [&dyn Fn(usize) -> String; 4] = [
            &|n| format!("{n},{},customer_{n},{}.50,paid", day(n), n * 37),
            &|n| format!("| {} | customer {n} | {}.50 | paid |", day(n), n * 37),
            &|n| format!("{} release 0.{n}.0 of the shop, with {} changes", day(n), n % 17),
            &|n| format!("- {}: moved shelf {n} to row {}", day(n), n % 9),
        ];
        for line in files {
            assert_eq!(shorten(&numbered(0..500, line), reads), None, "{}", line(1));
        }
        // With a time of day it is one, whoever printed it.
        let log = |n: usize| {
            format!(
                "{} 10:{:02}:{:02} GET /orders/{n} 200",
                day(n / 90),
                n / 60 % 60,
                n % 60
            )
        };
        let syslog = |n: usize| {
            format!(
                "Dec 24 10:{:02}:{:02} web1 shop[7]: GET /orders/{n} 200",
                n / 60 % 60,
                n % 60
            )
        };
        assert!(shorten(&numbered(0..500, log), reads).is_some());
        assert!(shorten(&numbered(0..500, syslog), reads).is_some());
    }

    #[test]
    fn a_list_of_commits_stays_whole() {
        let name = |n: usize| blake3::hash(&n.to_le_bytes()).to_hex()[..9].to_string();
        let time = |n: usize| format!("2026-03-{:02} 10:{:02}:{:02} +0900", n % 28 + 1, n / 60 % 60, n % 60);
        let says = |n: usize| format!("{} is no longer lost", called(n));
        stays_whole(&numbered(0..400, |n| format!("{} {} {}", name(n), time(n), says(n))));
        stays_whole(&numbered(0..400, |n| {
            format!("| * {}|{}|{}", name(n), time(n), says(n))
        }));
        // Where the time comes first, only the command says what it is.
        let text = numbered(0..400, |n| format!("{} {}", time(n), says(n)));
        cut(&text);
        for command in [
            "git log --format='%ai %s'",
            "git -C repo --no-pager log -400 --format='%ai %s' | cat",
            "cd repo && git reflog --date=iso",
        ] {
            assert_eq!(shorten(&text, Some(Words::of_command(command))), None, "{command}");
        }
        assert!(!Words::of_command("git commit -m 'Show the log'").commits);
    }

    #[test]
    fn a_document_without_blanks_stays_whole() {
        // Japanese, Chinese and Thai have none between the words.
        let ja = |n: usize| {
            let (what, how) = (
                ["棚", "箱", "商品", "注文", "伝票", "倉庫", "荷物"],
                [
                    "左から順に並べる",
                    "必ず確認する",
                    "先に登録する",
                    "担当者が保管する",
                    "一度だけ印刷する",
                ],
            );
            format!(
                "{}の{}は{}。ただし{}が{n}件を超えるときは、この限りではない。",
                what[n % 7],
                what[n / 7 % 7],
                how[n % 5],
                what[n / 3 % 7]
            )
        };
        let zh = |n: usize| {
            let (what, how) = (
                ["货架", "箱子", "商品", "订单", "发票", "仓库", "包裹"],
                [
                    "从左边开始摆放",
                    "必须先检查",
                    "应当先登记",
                    "由负责人保管",
                    "只打印一次",
                ],
            );
            format!(
                "{}里的{}{}，如果{}超过{n}个，则需要通知管理员。",
                what[n % 7],
                what[n / 7 % 7],
                how[n % 5],
                what[n / 3 % 7]
            )
        };
        let th = |n: usize| {
            let (what, how) = (
                ["ชั้นวาง", "กล่อง", "สินค้า", "คำสั่งซื้อ", "ใบแจ้งหนี้", "คลังสินค้า", "พัสดุ"],
                [
                    "เรียงจากซ้ายไปขวา",
                    "ต้องตรวจสอบก่อน",
                    "ลงทะเบียนก่อน",
                    "ให้ผู้รับผิดชอบเก็บไว้",
                    "พิมพ์เพียงครั้งเดียว",
                ],
            );
            format!(
                "{}ของ{}{} ถ้า{}มีมากกว่า{n}รายการให้แจ้งผู้ดูแล",
                what[n % 7],
                what[n / 7 % 7],
                how[n % 5],
                what[n / 3 % 7]
            )
        };
        let texts: [&dyn Fn(usize) -> String; 3] = [&ja, &zh, &th];
        for text in texts {
            stays_whole(&numbered(1..250, text));
        }
        // Names of files are none, and with a time of day it is a log.
        cut(&numbered(0..500, |n| format!("請求書/{n}/注文_{n}.pdf")));
        cut(&numbered(0..500, |n| {
            format!("10:{:02}:{:02} 注文{n}を保存しました。", n / 60 % 60, n % 60)
        }));
    }

    #[test]
    fn a_run_that_closes_with_a_summary_is_cut() {
        // It looks like a file of settings, but it is shown in any case.
        let end = "web:test: Tests:       1 failed, 899 passed, 900 total\nweb:test: ERROR: command finished with error: command (/srv/web) npm run test exited (1)\n\n Tasks:    1 successful, 2 total\nCached:    0 cached, 2 total\n  Time:    4.1s\nFailed:    web#test\n";
        let failed = "web:test:     \u{2715} refund total (3 ms)\nweb:test:\nweb:test:     Expected: 12.30\nweb:test:     Received: 12.31\n";
        let well = |n: usize| format!("web:test:     \u{2713} {} ({} ms)", called(n), n % 90);
        let short = cut(&(numbered(1..600, well) + failed + &numbered(600..900, well) + end));
        assert!(short.contains(failed) && short.ends_with(end), "{short}");
    }

    #[test]
    fn a_file_between_two_logs_stays_whole() {
        let log = |from: usize| {
            numbered(from..from + 400, |n| {
                format!(
                    "2026-03-04T10:{:02}:{:02}Z INFO  GET /orders/{n} 200 in {} ms",
                    n / 60 % 60,
                    n % 60,
                    n % 90
                )
            })
        };
        let reads = Some(Words {
            reads: true,
            ..Words::default()
        });
        let sql = numbered(1..41, |n| {
            format!("ALTER TABLE orders_{n}\n    ADD COLUMN total_{n} numeric(12, 2) NOT NULL DEFAULT 0;")
        });
        let notes = numbered(1..30, |n| {
            format!("The shelf with the number {n} is filled from the left, and its label says who did it last.")
        });
        let config = numbered(1..30, |n| format!("max_connections_{n}: {}", n * 10));
        for file in [&sql, &notes, &config] {
            let text = format!("{}{file}{}", log(1), log(500));
            assert_eq!(shorten(&text, reads), None, "{file}");
        }
        assert!(shorten(&(log(1) + &log(500)), reads).is_some());
    }

    #[test]
    fn files_a_script_prints_stay_whole() {
        let rust = |file: usize| {
            numbered(0..60, |n| {
                format!(
                    "/// Settles invoice {n}.\npub fn settle_{file}_{n}(order: &Order) -> Result<Money> {{\n    let total = order.lines.iter().map(|line| line.price).sum();\n    Ok(total)\n}}\n"
                )
            })
        };
        let three = (1..4).map(|file| format!("=== src/billing_{file}.rs ===\n{}", rust(file)));
        stays_whole(&three.collect::<String>());
        let python = numbered(0..220, |n| {
            format!("def total_{n}(order):\n    \"\"\"The sum of the lines.\"\"\"\n    return sum(line.price for line in order.lines)\n")
        });
        stays_whole(&python);
        // Also with a number in front of each line, and behind a program's own lines.
        let lines: Vec<&str> = python.lines().collect();
        stays_whole(&numbered(0..lines.len(), |n| format!("{:>6}\t{}", n + 1, lines[n])));
        stays_whole(&(numbered(0..300, |n| format!("[{n}/300] checked item_{n}")) + &python));
        let yaml = numbered(0..400, |n| {
            format!("  - name: shelf-{n}\n    rows: {n}\n    label: \"Shelf {n}\"")
        });
        stays_whole(&format!("shelves:\n{yaml}"));
        // Argus's own source and one of its documents.
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        for file in [
            "src/responses.rs",
            "src/long.rs",
            "../../docs/PROXY.md",
            "../../Cargo.lock",
        ] {
            stays_whole(&std::fs::read_to_string(folder.join(file)).unwrap());
        }
    }

    #[test]
    fn patches_and_json_stay_whole() {
        let change = numbered(0..250, |n| {
            format!("-    let price_{n} = old({n});\n+    let price_{n} = new({n});")
        });
        let patch =
            format!("diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,250 +1,250 @@\n{change}");
        stays_whole(&patch);
        // Behind so much of a program that the patch is the smaller part.
        let steps = numbered(0..900, |n| format!("[{n}/900] checked item_{n} in {n} ms"));
        stays_whole(&(steps.clone() + &patch));
        let rows = (0..600).map(|n| serde_json::json!({ "id": n, "name": format!("shelf {n}"), "full": n % 3 == 0 }));
        let rows = serde_json::Value::from_iter(rows);
        stays_whole(&rows.to_string());
        stays_whole(&serde_json::to_string_pretty(&rows).unwrap());
        let lines = rows.as_array().unwrap().iter().map(|row| format!("{row}\n"));
        stays_whole(&lines.collect::<String>());
    }

    #[test]
    fn a_huge_line_is_cut_in_its_middle() {
        let short = cut(&huge_line());
        assert!(short.starts_with("loading\n p0000 p0001") && short.ends_with(" p9c3f\ndone\n"));
        assert_eq!(short.lines().count(), 3);
        assert!(short.contains(" characters left out]"));
        // With no end of the line, and with characters of several bytes.
        cut(&"\u{2588}\u{2591}p1 \u{fc}".repeat(20_000));
        // A page of a program for the browser, all in one line, is source.
        stays_whole(&"function a(b){return b.c(d=>{e(d);f[g]=h});}".repeat(400));
    }

    #[test]
    fn carriage_returns_colours_and_broken_characters_do_no_harm() {
        let text = build_log().replace('\n', "\r\n");
        let short = cut(&text);
        assert!(short.contains("error: panel_412 does not fit: 3 parts are left over\n"));
        let coloured = build_log().replace("error:", "\u{1b}[31merror:\u{1b}[0m");
        assert!(cut(&coloured).contains("error: panel_412"));
        let mut bytes = build_log().into_bytes();
        for at in (40..bytes.len()).step_by(997) {
            bytes[at] = 0xff;
        }
        let broken = String::from_utf8_lossy(&bytes);
        assert!(broken.contains('\u{fffd}'));
        cut(&broken);
    }

    #[test]
    fn repeated_lines_are_counted() {
        let text = waiting();
        let (short, what) = shorten(&text, PLAIN).unwrap();
        agrees(&text, &short);
        assert_eq!(what, "every line, those that repeat counted");
        assert_eq!(short.lines().count(), 3);
    }

    #[test]
    fn what_codex_cut_itself_says_so() {
        let (text, left) = (build_log(), cut_by_codex());
        let short = cut(&left);
        assert!(short.starts_with("Warning: truncated output (original token count: 24011)\nTotal output lines: 907\n"));
        assert!(short.contains("[3\u{2026}9120 tokens truncated\u{2026}ms)\n"));
        let place = |_: &str| Some(PathBuf::from("/tmp/argus-501/long-3f2a9c1b04.txt"));
        let line = |text: &str, keep: fn(&str) -> Option<PathBuf>| {
            let closed = closed(text, PLAIN, keep).unwrap();
            closed.lines().last().unwrap().to_string()
        };
        assert!(
            line(&left, place).ends_with("whole output: /tmp/argus-501/long-3f2a9c1b04.txt (what Codex left of it)")
        );
        assert!(line(&text, place).ends_with("whole output: /tmp/argus-501/long-3f2a9c1b04.txt"));
        assert!(line(&text, |_| None).ends_with("whole output: run it again with ARGUS_RAW=1 in front"));
        // The numbers in it are those of the text it closes.
        let short = closed(&text, PLAIN, place).unwrap();
        let marks = wrapped::marks(&short);
        assert_eq!((marks[0].whole, marks.len()), (count(&text), 1));
        assert!(marks[0].shown.abs_diff(count(&short)) <= 2);
        // Nothing of a secret is written down.
        let secret = Words {
            secret: true,
            ..Words::default()
        };
        assert_eq!(closed(&text, Some(secret), |_| panic!("kept")), None);
    }

    #[test]
    fn what_argus_wrap_printed_stays_whole() {
        let text = build_log() + "argus: the whole output is in /tmp/argus-501/3f2a9c1b04.txt\n";
        stays_whole(&text);
    }

    #[test]
    fn a_command_says_whether_it_reads_a_file() {
        for line in [
            "cat src/a.rs",
            "cd crates && sed -n 1,80p src/a.rs",
            "for f in a b; do cat $f; done",
            "find . -name '*.md' -exec cat {} +",
            "python3 -c \"print(open('a').read_text())\"",
            "python3 -c \"print(open('a.sln').read())\"",
            "ruby -e 'puts IO.read(\"a\")'",
            "git -C repo show HEAD:a.rs",
            "git log --stat -p",
            "git diff --cached",
            "jq . a.json",
            "docker exec -it web cat /etc/app.conf",
            "kubectl -n shop exec web-0 -- /bin/cat /etc/app.conf",
            "ssh stage 'sed -n 1,80p shop/app.py'",
        ] {
            assert!(Words::of_command(line).reads, "{line}");
        }
        for line in [
            "make 2>&1 | tail -50",
            "npm run build",
            "cargo run | head -5",
            "git log --oneline",
            "docker compose logs web --tail 250",
            "docker logs web 2>&1 | tail -50",
            "ls -la",
            "./concat all",
        ] {
            assert!(!Words::of_command(line).reads, "{line}");
        }
        for script in [
            "text((await tools.exec_command({cmd: 'cat a.rs'})).output)",
            "for (const f of files) text((await tools.exec_command({cmd: `sed -n 1,200p ${f}`})).output)",
            "text(await fs.readFile('a.rs', 'utf8'))",
        ] {
            assert!(Words::of_call(script).unwrap().reads, "{script}");
        }
        let build =
            "const r = await tools.exec_command({cmd: './plant build', max_output_tokens: 4000}); text(r.output)";
        assert_eq!(Words::of_call(build), PLAIN);
        // It goes on with a command that may be any.
        assert!(
            Words::of_call("text((await tools.write_stdin({session_id: 3})).output)")
                .unwrap()
                .reads
        );
        // The same but for the wish to have it whole.
        let raw = build.replace("./plant", "ARGUS_RAW=1 ./plant");
        assert_eq!(asked_for(&raw), asked_for(build));
        assert_ne!(asked_for(&build.replace("./plant", "./shelf")), asked_for(build));
    }

    #[test]
    fn what_another_tool_answers_is_not_what_a_command_says() {
        for script in [
            "text(await tools.mcp__crm__list_orders({}))",
            "const t = tools['mcp__crm__list_orders']; text(await t({}))",
            "const r = await tools.exec_command({cmd: './plant build'}); text(r.output); text(await tools.web_search({q: 'x'}))",
        ] {
            assert_eq!(Words::of_call(script), None, "{script}");
        }
        let edits = "await tools.apply_patch(patch); text((await tools.exec_command({cmd: './plant build'})).output)";
        assert_eq!(Words::of_call(edits), PLAIN);
    }

    #[test]
    fn a_command_that_names_a_secret_is_known() {
        for line in [
            "printenv GITHUB_TOKEN",
            "API_KEY=x ./release.sh",
            "./release.sh --api-key x",
            "./login --password x",
            "curl -H 'Authorization: x' host",
            "cat auth.json",
            "vault read secret/db",
        ] {
            assert!(Words::of_command(line).secret, "{line}");
        }
        assert!(!Words::of_command("./plant build --release").secret);
        let script = "text((await tools.exec_command({cmd: 'printenv API_TOKEN'})).output)";
        assert!(Words::of_call(script).unwrap().secret);
    }

    #[test]
    fn a_program_that_reads_files_is_cut_only_for_a_clear_log() {
        let reads = Some(Words {
            reads: true,
            ..Words::default()
        });
        assert_eq!(shorten(&build_log(), reads), None);
        let log = numbered(0..900, |n| {
            format!("2026-03-04 10:00:{:02} INFO request {n} served", n % 60)
        });
        assert!(shorten(&log, reads).is_some());
    }
}
