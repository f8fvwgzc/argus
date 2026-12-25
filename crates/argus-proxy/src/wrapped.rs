//! The line `argus wrap` ends a shortened output with: written where the
//! command runs, read by the proxy.
//!
//! `argus wrap COMMAND` runs a command and prints its output shorter, before
//! Codex sees it. Its last line says what was done and where the whole output
//! is kept. The proxy finds that line in what Codex sends: such an output gets
//! no lossy rule on top, and the tokens it did without are counted from it.

use crate::command::{basename, pieces, programs, Piece};
use argus_core::names;
use argus_retrieve::budget::count;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::LazyLock;

/// Codex cuts an output of more than about this many tokens in the middle, unless its setting or
/// the model's entry in its list says otherwise ([`crate::codex_limit`]).
pub const CODEX_CUT: usize = 10_000;

/// How many tokens of what a call prints Codex passes on
/// (codex-rs/core/src/tools/context.rs and code_mode/mod.rs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cut {
    /// Of each command's output.
    pub each: usize,
    /// Of everything the call printed.
    pub all: usize,
}

impl Cut {
    /// That of a call with these arguments, with Codex's `limit` for the model: it may ask for
    /// less, never for more. `max_tokens` is what `wait` calls it, which goes on with a script.
    pub fn of_call(arguments: &Value, limit: usize) -> Cut {
        let asked = ["max_output_tokens", "max_tokens"].into_iter();
        let asked = asked.filter_map(|key| usize::try_from(arguments[key].as_u64()?).ok());
        let tokens = asked.min().unwrap_or(CODEX_CUT).min(limit);
        Cut {
            each: tokens,
            all: tokens,
        }
    }

    /// That of a code-mode script. Its commands are cut only when it asks for
    /// it (of several numbers the smallest is taken here), and all it prints
    /// at what its first line asks for. Codex's history cuts that once more, at
    /// a fifth above its `limit` for the model.
    pub fn of_script(script: &str, limit: usize) -> Cut {
        let most = limit.saturating_add(limit / 5);
        if !script.contains("max_output_tokens") {
            return Cut {
                each: usize::MAX,
                all: CODEX_CUT.min(most),
            };
        }
        static ASKED: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r#"max_output_tokens["']?\s*:\s*(\d[\d_]{0,11})"#).expect("the pattern is a valid regex")
        });
        let smallest = |text: &str| {
            let numbers = ASKED.captures_iter(text);
            numbers.filter_map(|c| c[1].replace('_', "").parse().ok()).min()
        };
        let first = script.split('\n').next().unwrap_or_default();
        let (options, commands) = if first.trim_start().starts_with("// @exec:") {
            (first, &script[first.len()..])
        } else {
            ("", script)
        };
        Cut {
            each: smallest(commands).unwrap_or(usize::MAX),
            all: smallest(options).unwrap_or(CODEX_CUT).min(most),
        }
    }
}

/// Where an output with no file to keep it in can be had whole.
const NO_FILE: &str = "run it again with ARGUS_RAW=1 in front";

/// What one shortened output says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    /// Tokens printed, this line included.
    pub shown: usize,
    /// Tokens of the command's whole output.
    pub whole: usize,
}

/// The closing line of an output shortened as `what` says: the tokens printed
/// and those of the whole output, and the file that keeps it whole.
pub fn line(what: &str, shown: usize, whole: usize, file: Option<&str>) -> String {
    format!(
        "{} {}; {shown} of {whole} tokens shown, whole output: {}",
        names::note(),
        what.trim_end_matches(['.', ';', ' ']),
        file.unwrap_or(NO_FILE)
    )
}

/// An output shortened to `text` as it goes out, with the closing [`line`], and
/// its tokens.
pub fn closed(text: &str, what: &str, whole: usize, file: Option<&str>) -> (String, usize) {
    let mut out = text.trim_end().to_string();
    if !out.is_empty() {
        out.push('\n');
    }
    let shown = count(&out);
    // The line says how long the output is, itself included: its own length
    // does not change with the number in it by more than a token or two.
    let shown = shown + count(&line(what, shown, whole, file)) + 1;
    out.push_str(&line(what, shown, whole, file));
    out.push('\n');
    (out, shown)
}

/// The marks in `text`: one for each wrapped command whose output it holds. A
/// script may print several, plain or inside JSON. Each starts a line, so the
/// source or the search result that quotes one has none.
pub fn marks(text: &str) -> Vec<Mark> {
    // Most outputs have none: the fixed words are looked for first.
    if !text.contains(" tokens shown, whole output: ") {
        return Vec::new();
    }
    static LINE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:^|\n|[^\\]\\n)argus: [^\n]*?; (\d{1,12}) of (\d{1,12}) tokens shown, whole output: \S")
            .expect("the pattern is a valid regex")
    });
    LINE.captures_iter(text)
        .filter_map(|c| {
            let (shown, whole) = (c[1].parse().ok()?, c[2].parse().ok()?);
            // The wrapper never prints more than the command did.
            (shown < whole).then_some(Mark { shown, whole })
        })
        .collect()
}

/// The texts in the output of a call as Codex sends it: one, or parts with one
/// each.
pub fn texts(output: &Value) -> impl Iterator<Item = &str> {
    let parts = output.as_array().into_iter().flatten();
    output
        .as_str()
        .into_iter()
        .chain(parts.filter_map(|part| part["text"].as_str()))
}

/// `argus wrap` has shortened this output, or a part of it.
pub fn is_wrapped(text: &str) -> bool {
    !marks(text).is_empty()
}

/// Whether `text` names a file `argus wrap` keeps a whole output in.
pub fn names_kept(text: &str) -> bool {
    static FILE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"/argus-\d+/(?:run-[0-9-]+|[0-9a-f]{10})\.txt\b").expect("the pattern is a valid regex")
    });
    text.contains("/argus-") && FILE.is_match(text)
}

/// Whether `text` names a file the proxy keeps an output in that its rule
/// `long_output` cut. No other file is called so: the name is enough without its folder.
pub fn names_long(text: &str) -> bool {
    static FILE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:^|[^\w-])long-[0-9a-f]{10}\.txt\b").expect("the pattern is a valid regex"));
    text.contains("long-") && FILE.is_match(text)
}

/// Whether `text` names the files with whole outputs all together: `/tmp/argus-501/*.txt`.
fn names_all(text: &str) -> bool {
    static FILES: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"/argus-\d+/(?:long-|run-)?[0-9a-f]*\*").expect("the pattern is a valid regex"));
    text.contains("/argus-") && FILES.is_match(text)
}

/// [`names_kept`] for a command line or a script, which can also go to the folder first.
pub fn mentions_kept(text: &str) -> bool {
    static THERE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r#"/argus-\d+/?["']?\s*(?:&&|;|\n)"#,
            r#"[\s\S]*[\s"'=/](?:run-[0-9-]+|[0-9a-f]{10})\.txt\b"#
        ))
        .expect("the pattern is a valid regex")
    });
    names_kept(text) || names_all(text) || (text.contains("/argus-") && THERE.is_match(text))
}

/// [`names_long`] for a command line or a script.
pub fn mentions_long(text: &str) -> bool {
    names_long(text) || names_all(text)
}

/// Whether `command` reads a file `argus wrap` keeps a whole output in: Codex
/// wanted more of the output than it was shown. Not when it only names it, in a text it
/// prints or for a program that shows nothing of what is in a file.
pub fn opens_kept(command: &str) -> bool {
    opens(command, mentions_kept)
}

/// The same for a file of `long_output`.
pub fn opens_long(command: &str) -> bool {
    opens(command, mentions_long)
}

/// In doubt it does: a reader who is shown the same lines of such a file once more has
/// to take them for all there are.
fn opens(command: &str, names: fn(&str) -> bool) -> bool {
    const NO_READERS: [&str; 15] = [
        "cd", "cp", "echo", "export", "file", "git", "ln", "ls", "mkdir", "mv", "printf", "rm", "stat", "touch", "wc",
    ];
    if !names(command) {
        return false;
    }
    let shows = |program: &String| !NO_READERS.contains(&basename(program));
    let pieces = pieces(command).unwrap_or_default();
    let has_it = |piece: &&Piece| piece.words.iter().skip(1).any(|word| names(word));
    let given: Vec<&Piece> = pieces.iter().filter(has_it).collect();
    if given.is_empty() {
        // It is in a variable, a loop, a redirection, or named after a `cd`.
        return programs(command).is_none_or(|programs| programs.iter().any(shows));
    }
    given.iter().any(|piece| shows(&piece.words[0])) || pieces.iter().any(|piece| basename(&piece.words[0]) == "xargs")
}

/// What `argus wrap` did in a conversation, each output counted once.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Counts {
    /// Commands whose output came shortened.
    pub commands: u64,
    /// Tokens of their outputs without `argus wrap`. Codex cuts a long output
    /// itself, so none counts for more than it would have passed on ([`Cut`]).
    pub tokens_before: u64,
    pub tokens_after: u64,
    /// Calls that read the file with a whole output.
    pub opened: u64,
}

impl Counts {
    /// Those of one call: the marks in its output, the tokens of that output as
    /// it came, and where Codex cuts it. What else the call printed fills the
    /// same room: a saving counts only as far as Codex would have passed on more.
    pub fn of(marks: &[Mark], present: usize, cut: Cut) -> Counts {
        let passed_on = |tokens: usize| tokens.min(cut.each).min(cut.all);
        let (mut commands, mut shown, mut whole) = (0, 0usize, 0usize);
        for mark in marks {
            let (short, long) = (passed_on(mark.shown), passed_on(mark.whole));
            // It says that more was printed than there is beside the others: the
            // call printed a piece of that output, as it would have done of the
            // whole one.
            if shown.saturating_add(short) <= present {
                commands += 1;
                shown = shown.saturating_add(short);
                whole = whole.saturating_add(long);
            }
        }
        let without = present.saturating_add(whole - shown).min(cut.all);
        let removed = without.saturating_sub(present) as u64;
        let tokens_after = shown.min(cut.all) as u64;
        Counts {
            commands,
            tokens_before: tokens_after + removed,
            tokens_after,
            opened: 0,
        }
    }

    /// Tokens the outputs came without.
    pub fn removed(&self) -> u64 {
        self.tokens_before.saturating_sub(self.tokens_after)
    }

    pub fn plus(&self, other: &Counts) -> Counts {
        Counts {
            commands: self.commands + other.commands,
            tokens_before: self.tokens_before + other.tokens_before,
            tokens_after: self.tokens_after + other.tokens_after,
            opened: self.opened + other.opened,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_is_read_back() {
        let text = format!(
            "6dab0229 one\n{}\n",
            line("one line per commit", 1850, 6607, Some("/tmp/argus-501/3f2a9c1b04.txt"))
        );
        assert!(text.ends_with(
            "argus: one line per commit; 1850 of 6607 tokens shown, whole output: /tmp/argus-501/3f2a9c1b04.txt\n"
        ));
        assert_eq!(
            marks(&text),
            [Mark {
                shown: 1850,
                whole: 6607
            }]
        );
        let kept_nowhere = line("passing tests left out.", 20, 4911, None);
        assert_eq!(
            kept_nowhere,
            "argus: passing tests left out; 20 of 4911 tokens shown, whole output: run it again with ARGUS_RAW=1 in front"
        );
        assert_eq!(marks(&kept_nowhere).len(), 1);
    }

    #[test]
    fn a_script_may_print_several_also_as_json() {
        let one = line("a", 10, 100, Some("/tmp/argus-1/a.txt"));
        let two = line("b; and c", 20, 200, Some("/tmp/argus-1/b.txt"));
        let plain = format!("--- first\nx\n{one}\n--- second\ny\n{two}\n");
        assert_eq!(marks(&plain).iter().map(|m| m.whole).collect::<Vec<_>>(), [100, 200]);
        let json = serde_json::json!({ "output": format!("x\n{one}\n"), "exit_code": 0 }).to_string();
        assert_eq!(marks(&json).len(), 1);
        let both = serde_json::json!([format!("x\n{one}\n"), format!("y\n{two}\n")]).to_string();
        assert_eq!(marks(&both).iter().map(|m| m.shown).collect::<Vec<_>>(), [10, 20]);
    }

    #[test]
    fn no_output_counts_for_more_than_codex_passes_on() {
        let file = Some("/tmp/argus-501/3f2a9c1b04.txt");
        let text = format!(
            "x\n{}\ny\n{}\n",
            line("a", 700, 6600, file),
            line("b", 2700, 61_766, file)
        );
        let of = |cut, present| {
            let counts = Counts::of(&marks(&text), present, cut);
            (counts.commands, counts.tokens_before, counts.tokens_after)
        };
        let script = |script: &str| Cut::of_script(script, CODEX_CUT);
        // A script's commands are not cut one by one, but all it prints is.
        assert_eq!(of(script("text(r.output)"), 3_400), (2, 10_000, 3_400));
        let less = script("{cmd, max_output_tokens: 2000}");
        assert_eq!(of(less, 2_700), (2, 4_000, 2_700));
        // The rest of what it prints fills the same room.
        assert_eq!(of(script("text(r.output)"), 9_000), (2, 4_400, 3_400));
        assert_eq!(of(script("text(r.output)"), 12_300), (2, 3_400, 3_400));
        // Only the end of the second is there: it would be so without the wrapper.
        assert_eq!(of(script("text(r.output.slice(-900))"), 1_000), (1, 6_600, 700));
        assert_eq!(of(script("text(r.output.slice(-900))"), 250), (0, 0, 0));

        let one = Counts::of(&marks(&text), 3_400, Cut::of_call(&Value::Null, CODEX_CUT));
        assert_eq!((one.removed(), one.opened), (6_600, 0));
        let both = one.plus(&Counts {
            opened: 1,
            ..Counts::of(&marks(&line("c", 10, 300, None)), 10, script(""))
        });
        assert_eq!((both.commands, both.tokens_before, both.opened), (3, 10_300, 1));
        assert_eq!(Counts::of(&marks("plain text"), 3, script("")), Counts::default());
    }

    #[test]
    fn where_codex_cuts_is_read_from_the_call() {
        for (arguments, limit, tokens) in [
            (serde_json::json!({ "cmd": "ls" }), CODEX_CUT, 10_000),
            (
                serde_json::json!({ "cmd": "ls", "max_output_tokens": 2000 }),
                CODEX_CUT,
                2_000,
            ),
            (serde_json::json!({ "max_output_tokens": 50_000 }), CODEX_CUT, 10_000),
            (
                serde_json::json!({ "cell_id": "1", "max_tokens": 1000 }),
                CODEX_CUT,
                1_000,
            ),
            (serde_json::json!({ "cmd": "ls" }), 2_500, 2_500),
            // More only when it asks for it.
            (serde_json::json!({ "cmd": "ls" }), 30_000, 10_000),
            (serde_json::json!({ "max_output_tokens": 50_000 }), 30_000, 30_000),
        ] {
            let cut = Cut::of_call(&arguments, limit);
            assert_eq!((cut.each, cut.all), (tokens, tokens), "{arguments}, {limit}");
        }
        for (script, each, all) in [
            (
                "const r = await tools.exec_command({cmd: 'ls'}); text(r.output);",
                usize::MAX,
                10_000,
            ),
            (
                "tools.exec_command({cmd, max_output_tokens: 6_000}); f({\"max_output_tokens\":12000})",
                6_000,
                10_000,
            ),
            (
                "// @exec: {\"yield_time_ms\": 10, \"max_output_tokens\": 20000}\nf({cmd, max_output_tokens: 4000})",
                4_000,
                // What Codex's history keeps of it.
                12_000,
            ),
            ("// @exec: {\"max_output_tokens\": 1000}\ntext(1)", usize::MAX, 1_000),
            ("f({cmd, max_output_tokens: limit})", usize::MAX, 10_000),
        ] {
            assert_eq!(Cut::of_script(script, CODEX_CUT), Cut { each, all }, "{script}");
        }
        assert_eq!(Cut::of_script("text(1)", 2_500).all, 3_000);
    }

    #[test]
    fn an_output_may_be_a_text_or_parts() {
        let one = format!("x\n{}\n", line("a", 10, 100, None));
        let marks_in = |output: &Value| texts(output).flat_map(marks).count();
        assert_eq!(marks_in(&serde_json::json!(one)), 1);
        let parts = serde_json::json!([
            { "type": "input_text", "text": "Script completed\n" },
            { "type": "input_text", "text": one },
            { "type": "input_image", "image_url": "data:" },
            { "type": "input_text", "text": one },
        ]);
        assert_eq!(marks_in(&parts), 2);
        assert_eq!(marks_in(&Value::Null), 0);
    }

    #[test]
    fn a_kept_file_is_known_by_its_name_in_whatever_way_it_is_read() {
        let of_both = [
            (
                "3f2a9c1b04.txt",
                opens_kept as fn(&str) -> bool,
                opens_long as fn(&str) -> bool,
            ),
            ("run-54349-943774.txt", opens_kept, opens_long),
            ("long-3f2a9c1b04.txt", opens_long, opens_kept),
        ];
        for (file, opens, others) in of_both {
            for command in [
                "sed -n 1,80p /tmp/argus-501/FILE",
                "rg -n error '/var/tmp/argus-501/FILE' | head",
                "cd /srv && /bin/cat /tmp/argus-501/FILE",
                "F=/tmp/argus-501/FILE\nwc -l \"$F\"\nsed -n '1,700p' \"$F\"",
                "for f in /tmp/argus-501/FILE; do sed -n '1,700p' \"$f\"; done",
                "sed -n '1,700p' < /tmp/argus-501/FILE",
                "bash -lc \"sed -n '1,700p' /tmp/argus-501/FILE\"",
                "python3 -c \"print(open('/tmp/argus-501/FILE').read())\"",
                "python3 - <<'PY'\nprint(open('/tmp/argus-501/FILE').read())\nPY",
                "cd /tmp/argus-501 && cat FILE",
                "cd '/tmp/argus-501/'; tail -n 40 FILE",
                "echo /tmp/argus-501/FILE | xargs cat",
                "if [ -s /tmp/argus-501/FILE ]; then cat /tmp/argus-501/FILE; fi",
            ] {
                let command = command.replace("FILE", file);
                assert!(opens(&command), "{command}");
                assert!(!others(&command), "{command}");
            }
            for command in [
                "ls /tmp/argus-501",
                "cat /tmp/argus-501.txt",
                "cat crates/argus-wrap/notes.txt",
                // Named, or done away with, and not read.
                "rm /tmp/argus-501/FILE",
                "F=/tmp/argus-501/FILE; wc -l \"$F\"; ls -l \"$F\"",
                "cd /tmp/argus-501 && rm FILE",
                "printf 'whole output: /tmp/argus-501/FILE' >> notes.md",
                "git commit -m 'see /tmp/argus-501/FILE'",
            ] {
                let command = command.replace("FILE", file);
                assert!(!opens(&command), "{command}");
            }
        }
        // All of them at once.
        for command in ["cat /tmp/argus-501/long-*.txt", "tail -n 50 /tmp/argus-501/*"] {
            assert!(opens_long(command) && !names_long(command), "{command}");
        }
        assert!(opens_kept("cat /tmp/argus-501/3f*.txt"));
        for command in [
            "cat /tmp/argus-e2e/3f2a9c1b04.txt",
            "cat 3f2a9c1b04.txt",
            "cat docs/very-long-3f2a9c1b04.txt",
            "cat notes/long-list.txt",
        ] {
            assert!(!opens_kept(command) && !opens_long(command), "{command}");
        }
        assert!(names_kept("text(await read('/tmp/argus-501/3f2a9c1b04.txt'))"));
        // Codex can be in the folder already.
        assert!(opens_long("cat long-3f2a9c1b04.txt") && !opens_kept("cat long-3f2a9c1b04.txt"));
    }

    #[test]
    fn other_text_has_no_mark() {
        for text in [
            "",
            "argus: 60 of 300 matching lines shown, from 12 of 80 files. Narrow the pattern",
            "1850 of 6607 tokens shown, whole output: /tmp/x",
            "argus: one line per commit; 6607 of 1850 tokens shown, whole output: /tmp/x",
            "argus: one line per commit; many of 1850 tokens shown, whole output: /tmp/x",
            // Quoted: in a search result, in source, in a saved conversation.
            "notes.md:4:argus: one line per commit; 40 of 6607 tokens shown, whole output: /tmp/x",
            "    \"argus: one line per commit; 40 of 6607 tokens shown, whole output: /tmp/x\",",
            r#"{"output":"{\"text\":\"a\\nargus: one; 40 of 6607 tokens shown, whole output: /tmp/x\"}"}"#,
        ] {
            assert!(marks(text).is_empty(), "{text}");
        }
    }
}
