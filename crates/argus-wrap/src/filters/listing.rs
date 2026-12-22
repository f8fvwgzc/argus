//! `ls -l`, `ls -R`, lists of paths, `tree` and `ps`.

use super::{by_folder, fits, LeftOut, Short};
use argus_proxy::fold::fold_paths;
use regex::Regex;
use std::collections::BTreeMap;
use std::sync::LazyLock;

/// Tokens a list may have before names are left out of it.
const LIST_TOKENS: usize = 1_500;

/// One entry of `ls -l`: type, permissions, size, date and name. A device has
/// two numbers in place of a size.
static LONG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^([-dlbcpsD])([rwxsStT-]{9})[@+.]?\s+\d+\s+\S+\s+\S+\s+(\d+(?:,\s*\d+)?|[\d.]+[BKMGTP]i?)\s+([A-Z][a-z]{2}\s+\d{1,2}\s+(?:\d{1,2}:\d{2}(?::\d{2}\s+\d{4})?|\d{4})|\d{1,2}\s+[A-Z][a-z]{2}\s+(?:\d{1,2}:\d{2}|\d{4})|\d{4}-\d{2}-\d{2}(?:\s\d{2}:\d{2}(?::\d{2}(?:\.\d+)?)?(?:\s[+-]\d{4})?)?)\s(.+)$",
    )
    .expect("the pattern is a valid regex")
});

/// `ls -l`: each entry as its name and size; `/` after a folder, `*` after a
/// program, `=` after a socket and `|` after a named pipe, as `ls -F` writes
/// them, or has written them already. With `dates`, the date as well.
pub fn long(text: &str, dates: bool) -> Option<Short> {
    let mut out = String::new();
    let mut entries = 0;
    for line in text.lines() {
        if line.is_empty() || line.starts_with("total ") {
            continue;
        }
        // The name of a folder, when several were listed; a message of ls.
        if (line.ends_with(':') || line.starts_with("ls: ")) && !LONG.is_match(line) {
            out.push_str(line);
            out.push('\n');
            continue;
        }
        let c = LONG.captures(line)?;
        let (kind, mode, size, date, name) = (&c[1], &c[2], &c[3], &c[4], &c[5]);
        entries += 1;
        if name == "." || name == ".." {
            continue;
        }
        let mark = match kind {
            "d" => "/",
            "s" => "=",
            "p" => "|",
            "-" if mode.contains(['x', 's']) => "*",
            _ => "",
        };
        out.push_str(name.strip_suffix(mark).unwrap_or(name));
        out.push_str(mark);
        if !matches!(kind, "d" | "l" | "s" | "p") {
            out.push(' ');
            out.push_str(size);
        }
        if dates {
            out.push_str("  ");
            out.push_str(date);
        }
        out.push('\n');
    }
    let left_out = if dates {
        "names, sizes and dates, without permissions and owners"
    } else {
        "names and sizes, without permissions, owners and dates"
    };
    (entries > 0).then(|| Short::new(out, left_out))
}

/// The tool's own messages in a list of paths.
fn is_message(line: &str) -> bool {
    [
        "find: ",
        "fd: ",
        "rg: ",
        "grep: ",
        "ls: ",
        "fatal: ",
        "error: ",
        "warning: ",
    ]
    .iter()
    .any(|m| line.starts_with(m))
}

fn split(path: &str) -> (String, String) {
    let end = path.trim_end_matches('/').rfind('/').map_or(0, |at| at + 1);
    (path[..end].to_string(), path[end..].to_string())
}

/// What a list with each folder written once says about itself.
const FOLDED: &str = "one line per folder: `dir/ a b` is dir/a and dir/b";

/// [`FOLDED`], for these entries. `None` when they would not read back: a name
/// with a blank is put in quotes, so one that has a quote itself cannot be told.
fn how_folded(files: &[(String, String)]) -> Option<String> {
    let any = |c: &dyn Fn(char) -> bool| files.iter().any(|(d, n)| d.contains(c) || n.contains(c));
    if any(&|c| c == '"') {
        return None;
    }
    let quoted = if any(&char::is_whitespace) {
        "; names with a blank are in quotes"
    } else {
        ""
    };
    Some(format!("{FOLDED}{quoted}"))
}

/// What the closing line says of a list of `all` paths that [`by_folder`] folded.
/// `how` its names read back matters as long as there are some.
fn folded_what(how: &str, left_out: Option<LeftOut>, all: usize) -> String {
    match left_out {
        None => how.to_string(),
        Some(l) if l.some_names => format!("{all} paths, {how}; {}", l.what),
        Some(l) => format!("{all} paths by folder, {}", l.what),
    }
}

/// The folder whose entries stand before the first heading of `ls -R`. BSD's ls
/// does not name the folder it was asked for; the first one it goes down into is
/// among its entries. `None` when it is not: then they are files that were
/// named in the command.
fn folder_above(heading: &str, entries: &[(String, String)]) -> Option<String> {
    let below = heading.trim_end_matches('/');
    let (above, name) = below.rsplit_once('/').map_or(("", below), |(a, n)| (a, n));
    let listed = entries.iter().any(|(_, entry)| entry.trim_end_matches('/') == name);
    let plain = entries
        .iter()
        .all(|(_, entry)| !entry.trim_end_matches('/').contains('/'));
    let above = above.trim_end_matches('/');
    (listed && plain).then(|| match above {
        "" if heading.starts_with('/') => "/".to_string(),
        "" => String::new(),
        above => format!("{above}/"),
    })
}

/// `ls -R`: one line per folder.
pub fn recursive(text: &str) -> Option<Short> {
    let mut dir = String::new();
    let mut files: Vec<(String, String)> = Vec::new();
    let mut messages = String::new();
    let mut headings = 0;
    let mut after_blank = true;
    for line in text.lines() {
        if line.is_empty() {
            after_blank = true;
            continue;
        }
        if is_message(line) {
            messages.push_str(line);
            messages.push('\n');
            continue;
        }
        match line.strip_suffix(':') {
            Some(name) if after_blank => {
                if headings == 0 && !files.is_empty() {
                    let above = folder_above(name, &files)?;
                    files.iter_mut().for_each(|(d, _)| d.clone_from(&above));
                }
                dir = format!("{}/", name.trim_end_matches('/'));
                headings += 1;
            }
            _ => files.push((dir.clone(), line.to_string())),
        }
        after_blank = false;
    }
    if headings < 2 {
        return None;
    }
    let how = how_folded(&files)?;
    let (list, left_out) = by_folder(&files, LIST_TOKENS);
    Some(Short::new(messages + &list, folded_what(&how, left_out, files.len())))
}

/// A list of paths, one per line: each folder written once, and of a very
/// long list only some of the names, or how many there are.
pub fn paths(text: &str) -> Option<Short> {
    // Its first line says how to read it; the closing line does that here.
    let folded = fold_paths(text);
    if let Some(folded) = folded.filter(|f| fits(f, LIST_TOKENS)) {
        let (_, list) = folded.split_once('\n')?;
        return Some(Short::new(list, FOLDED));
    }
    let (messages, list): (Vec<&str>, Vec<&str>) = text.lines().filter(|l| !l.is_empty()).partition(|l| is_message(l));
    // Something else than paths among the lines: not a list to fold.
    if list.len() < 40
        || list
            .iter()
            .any(|l| l.contains(": ") || l.starts_with(char::is_whitespace))
    {
        return None;
    }
    let files: Vec<(String, String)> = list.iter().map(|l| split(l)).collect();
    let how = how_folded(&files)?;
    let (text, left_out) = by_folder(&files, LIST_TOKENS);
    let what = folded_what(&how, left_out, files.len());
    let messages: String = messages.iter().map(|m| format!("{m}\n")).collect();
    Some(Short::new(messages + &text, what))
}

/// The depth of a line of `tree` and what is after its branches.
fn branch(line: &str) -> (usize, &str) {
    let mut rest = line;
    let mut depth = 0;
    loop {
        // Four characters per level; `tree` puts no-break spaces into them.
        let mut chars = rest.char_indices();
        let level: Vec<char> = chars
            .by_ref()
            .take(4)
            .map(|(_, c)| if c == '\u{a0}' { ' ' } else { c })
            .collect();
        let after = chars.next().map_or("", |(at, _)| &rest[at..]);
        match level.as_slice() {
            ['├' | '└' | '|' | '`', '─' | '-', '─' | '-', ' '] => return (depth + 1, after),
            ['│' | '|' | ' ', ' ', ' ', ' '] => {
                depth += 1;
                rest = after;
            }
            _ => return (depth, rest),
        }
    }
}

/// `tree`: one space per level in place of the drawn branches, and of a very
/// large one only the upper levels, with how much is below.
pub fn tree(text: &str) -> Option<Short> {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let drawn = lines.iter().filter(|l| l.contains("── ") || l.contains("-- ")).count();
    if drawn * 2 < lines.len() || drawn == 0 {
        return None;
    }
    let nodes: Vec<(usize, &str)> = lines.iter().map(|l| branch(l)).collect();
    let deepest = nodes.iter().map(|(d, _)| *d).max().unwrap_or(0);
    let render = |limit: usize| {
        let mut out = String::new();
        let mut i = 0;
        while i < nodes.len() {
            let (depth, name) = nodes[i];
            let mut end = i + 1;
            if depth == limit {
                while end < nodes.len() && nodes[end].0 > limit {
                    end += 1;
                }
            }
            out.push_str(&" ".repeat(depth));
            out.push_str(name);
            if end > i + 1 {
                out.push_str(&format!(" (+{} below)", end - i - 1));
            }
            out.push('\n');
            // A folder that could not be read is told wherever it is: it is why
            // `tree` ends with an error.
            let mut way: Vec<&str> = Vec::new();
            for (below, name) in &nodes[i + 1..end] {
                way.truncate(below - limit - 1);
                way.push(name);
                if name.contains("[error opening dir]") {
                    out.push_str(&format!("{}{}\n", " ".repeat(limit + 1), way.join("/")));
                }
            }
            i = end;
        }
        out
    };
    let whole = render(deepest);
    if fits(&whole, LIST_TOKENS) || deepest <= 1 {
        return Some(Short::new(whole, "one space per level in place of the branches"));
    }
    let limit = (1..deepest).rev().find(|l| fits(&render(*l), LIST_TOKENS)).unwrap_or(1);
    Some(Short::new(
        render(limit),
        format!("the first {limit} levels, one space per level"),
    ))
}

/// Processes shown with their command.
const PROCESSES: usize = 25;
/// Characters kept of a command.
const COMMAND: usize = 100;

/// Programs that say little without the file they run.
fn interprets(program: &str) -> bool {
    [
        "node", "python", "ruby", "java", "bun", "deno", "perl", "php", "sh", "bash", "zsh",
    ]
    .iter()
    .any(|p| program.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.') == *p)
}

/// A process's name: its program, an app's bundle, an interpreter with its file.
fn process_name(command: &str) -> String {
    if let Some(at) = command.find(".app/") {
        let start = command[..at].rfind('/').map_or(0, |i| i + 1);
        return command[start..at].to_string();
    }
    let mut words = command.split_whitespace();
    let program = words.next().unwrap_or("");
    let base = program.rsplit('/').next().unwrap_or(program).trim_start_matches('-');
    if interprets(base) {
        if let Some(file) = words.find(|w| !w.starts_with('-')) {
            return format!("{base} {}", file.rsplit('/').next().unwrap_or(file));
        }
    }
    base.to_string()
}

/// Seconds of a `TIME` column: `12:34.56`, `01:02:03`, `1-02:03:04`.
fn seconds(time: &str) -> f64 {
    let number = |s: &str| s.parse::<f64>().unwrap_or(0.0);
    let (days, rest) = time.split_once('-').map_or((0.0, time), |(d, r)| (number(d), r));
    days * 86_400.0 + rest.split(':').fold(0.0, |sum, part| sum * 60.0 + number(part))
}

/// The columns `ps` prints when it is not told which: `aux`, `-ef`, `-eF`, `ax`,
/// `-l` and none, of macOS and of Linux. Other columns were asked for one by
/// one: they are what the caller wants to see, of every process.
const HEADERS: [&str; 10] = [
    "USER PID %CPU %MEM VSZ RSS TT STAT STARTED TIME COMMAND",
    "USER PID %CPU %MEM VSZ RSS TTY STAT START TIME COMMAND",
    "UID PID PPID C STIME TTY TIME CMD",
    "UID PID PPID C SZ RSS PSR STIME TTY TIME CMD",
    "PID TTY TIME CMD",
    "PID TT STAT TIME COMMAND",
    "PID TTY STAT TIME COMMAND",
    "UID PID PPID F CPU PRI NI SZ RSS WCHAN S ADDR TTY TIME CMD",
    "F S UID PID PPID C PRI NI ADDR SZ WCHAN TTY TIME CMD",
    "F UID PID PPID PRI NI VSZ RSS WCHAN STAT TTY TIME COMMAND",
];

/// `ps`: the busiest processes with their command, and the names of all others.
/// With `sorted` the caller has chosen the order: the first ones.
pub fn processes(text: &str, sorted: bool) -> Option<Short> {
    let mut lines = text.lines();
    let header: Vec<&str> = lines.next()?.split_whitespace().collect();
    if !HEADERS.contains(&header.join(" ").as_str()) {
        return None;
    }
    let column = |names: &[&str]| header.iter().position(|h| names.contains(h));
    let pid = column(&["PID"])?;
    let command = column(&["COMMAND", "CMD", "ARGS"]).filter(|at| *at + 1 == header.len())?;
    let (cpu, memory, time) = (column(&["%CPU"]), column(&["%MEM"]), column(&["TIME"]));
    struct Row<'a> {
        pid: &'a str,
        load: Option<(&'a str, &'a str)>,
        rank: f64,
        command: &'a str,
    }
    let mut rows: Vec<Row> = Vec::new();
    for line in lines.filter(|l| !l.trim().is_empty()) {
        // The columns before the command, and the rest of the line.
        let mut rest = line.trim_start();
        let mut cells = Vec::with_capacity(command);
        for _ in 0..command {
            let end = rest.find(char::is_whitespace)?;
            cells.push(&rest[..end]);
            rest = rest[end..].trim_start();
        }
        let load = cpu.zip(memory).map(|(c, m)| (cells[c], cells[m]));
        let number = |s: &str| s.parse::<f64>().unwrap_or(0.0);
        let rank = match (load, time) {
            (Some((c, m)), _) => number(c) + number(m),
            (None, Some(t)) => seconds(cells[t]),
            (None, None) => 0.0,
        };
        rows.push(Row {
            pid: cells[pid],
            load,
            rank,
            command: rest,
        });
    }
    if rows.len() < PROCESSES {
        return None;
    }
    let all = rows.len();
    if !sorted {
        rows.sort_by(|a, b| b.rank.total_cmp(&a.rank));
    }
    let mut out = String::from(if cpu.zip(memory).is_some() {
        "PID %CPU %MEM COMMAND\n"
    } else {
        "PID COMMAND\n"
    });
    for row in &rows[..PROCESSES] {
        out.push_str(row.pid);
        if let Some((c, m)) = row.load {
            out.push_str(&format!(" {c} {m}"));
        }
        out.push(' ');
        out.extend(row.command.chars().take(COMMAND));
        if row.command.chars().count() > COMMAND {
            out.push_str("...");
        }
        out.push('\n');
    }
    let mut others: BTreeMap<String, usize> = BTreeMap::new();
    for row in &rows[PROCESSES..] {
        *others.entry(process_name(row.command)).or_default() += 1;
    }
    if !others.is_empty() {
        let names: Vec<String> = others
            .iter()
            .map(|(name, n)| if *n > 1 { format!("{name} x{n}") } else { name.clone() })
            .collect();
        out.push_str(&format!("others: {}\n", names.join(", ")));
    }
    let which = match (sorted, cpu.zip(memory)) {
        (true, _) => format!("the first {PROCESSES}"),
        (false, Some(_)) => format!("the {PROCESSES} busiest"),
        (false, None) => format!("the {PROCESSES} with the most CPU time"),
    };
    Some(Short::new(
        out,
        format!("{which} of {all} processes, the others by name"),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use argus_retrieve::budget::count;

    #[test]
    fn a_long_listing_keeps_names_and_sizes() {
        let text = "total 24\ndrwxr-xr-x  5 me  staff   160 Dec 21 10:00 .\ndrwxr-xr-x@ 9 me  staff   288 Dec 21 10:00 ..\ndrwxr-xr-x  3 me  staff    96 Dec 20  2025 src\n-rw-r--r--  1 me  staff  1234 Dec 21 10:00 a file.txt\n-rwxr-xr-x  1 me  staff  5.6K Dec 21 10:00 run.sh\nlrwxr-xr-x  1 me  staff     7 Dec 21 10:00 link -> run.sh\ncrw-rw-rw-  1 root wheel  3,   2 Dec 21 10:00 null\n";
        let short = long(text, false).unwrap();
        assert_eq!(
            short.text,
            "src/\na file.txt 1234\nrun.sh* 5.6K\nlink -> run.sh\nnull 3,   2\n"
        );
        let dated = long(text, true).unwrap();
        assert!(
            dated
                .text
                .starts_with("src/  Dec 20  2025\na file.txt 1234  Dec 21 10:00\n"),
            "{}",
            dated.text
        );
    }

    #[test]
    fn a_mark_that_ls_wrote_is_not_written_twice() {
        // `ls -lF`
        let text = "total 8\ndrwxr-xr-x  3 dev staff   96 Dec 21 10:00 src/\n-rwxr-xr-x  1 dev staff  120 Dec 21 10:00 run.sh*\n\
                    srwxr-xr-x  1 dev staff    0 Dec 21 10:00 app.sock=\nprw-r--r--  1 dev staff    0 Dec 21 10:00 pipe|\n\
                    -rw-r--r--  1 dev staff   40 Dec 21 10:00 odd*\nlrwxr-xr-x  1 dev staff    3 Dec 21 10:00 now@ -> src/\n";
        let short = long(text, false).unwrap();
        assert_eq!(
            short.text,
            "src/\nrun.sh* 120\napp.sock=\npipe|\nodd* 40\nnow@ -> src/\n"
        );
    }

    #[test]
    fn sockets_and_named_pipes_have_their_own_marks() {
        let text = "total 0\nsrwxr-xr-x  1 me  staff  0 Dec 21 10:00 app.sock\nprw-r--r--  1 me  staff  0 Dec 21 10:00 events.fifo\n";
        assert_eq!(long(text, false).unwrap().text, "app.sock=\nevents.fifo|\n");
    }

    #[test]
    fn gnu_dates_and_several_folders_are_read() {
        let text = "a:\ntotal 4\n-rw-r--r-- 1 me me 12 2026-12-21 10:00 x\n\nb:\ntotal 4\n-rw-r--r-- 1 me me 13 2026-12-21 10:00:01.000000000 +0900 y\nls: c: No such file or directory\n";
        let short = long(text, false).unwrap();
        assert_eq!(short.text, "a:\nx 12\nb:\ny 13\nls: c: No such file or directory\n");
        // A line that is no entry: the output is something else.
        assert_eq!(
            long(
                "total 4\n-rw-r--r-- 1 me me 12 2026-12-21 10:00 x\nhello there\n",
                false
            ),
            None
        );
        assert_eq!(long("", false), None);
    }

    #[test]
    fn a_recursive_listing_has_one_line_per_folder() {
        let text = "a\nb\n\n./a:\nx.rs\ny.rs\n\n./b:\nz: odd\n";
        let short = recursive(text).unwrap();
        assert_eq!(short.text, "./ a b\n./a/ x.rs y.rs\n./b/ \"z: odd\"\n");
        assert_eq!(recursive("a\nb\n"), None);
        // macOS: `ls -R web/src`, `ls -R web/src/`, `ls -R /srv`.
        for (heading, first) in [
            ("web/src/part", "web/src/ App.tsx part\n"),
            ("web/src//part", "web/src/ App.tsx part\n"),
            ("part", "./ App.tsx part\n"),
            ("/part", "/ App.tsx part\n"),
        ] {
            let text = format!("App.tsx\npart\n\n{heading}:\nx.rs\nin\n\n{heading}/in:\ny.rs\n");
            let short = recursive(&text).unwrap();
            assert!(short.text.starts_with(first), "{heading}: {}", short.text);
        }
        // `ls -R README.md web/src`: the file is not in `web/`.
        assert_eq!(recursive("README.md\n\nweb/src:\nx.rs\n\nweb/src/in:\ny.rs\n"), None);
        assert_eq!(recursive("a/x\nb\n\nb:\nx.rs\nin\n\nb/in:\ny.rs\n"), None);
    }

    #[test]
    fn paths_fold_whole_while_they_are_few() {
        let text: String = (0..60).map(|n| format!("crates/one/src/file_{n}.rs\n")).collect();
        let short = paths(&text).unwrap();
        assert!(
            short.text.starts_with("crates/one/src/ file_0.rs file_1.rs "),
            "{}",
            short.text
        );
        for n in 0..60 {
            assert!(short.text.contains(&format!("file_{n}.rs")));
        }
        assert_eq!(short.what, FOLDED);
    }

    #[test]
    fn names_with_a_blank_are_in_quotes() {
        let mut text: String = (0..45).map(|n| format!("clients/Globex/2025/call {n}.md\n")).collect();
        text.push_str("clients/New One/plan.md\n");
        let short = paths(&text).unwrap();
        assert!(
            short
                .text
                .starts_with("clients/Globex/2025/ \"call 0.md\" \"call 1.md\" "),
            "{}",
            short.text
        );
        assert!(
            short.text.ends_with("\n\"clients/New One/\" plan.md\n"),
            "{}",
            short.text
        );
        assert!(
            short.what.ends_with("; names with a blank are in quotes"),
            "{}",
            short.what
        );
        // A name with a quote of its own could not be told from that.
        text.push_str("clients/a \"b\".md\n");
        assert_eq!(paths(&text), None);
        let text = "my file\nin\n\n./in:\nan other\nz\n\n./in/z:\nq\n";
        assert_eq!(
            recursive(text).unwrap().text,
            "./ \"my file\" in\n./in/ \"an other\" z\n./in/z/ q\n"
        );
    }

    #[test]
    fn a_very_long_list_says_how_many_there_are() {
        let mut text = String::from("find: ./private: Permission denied\n");
        for d in 0..60 {
            for n in 0..40 {
                text.push_str(&format!("crates/part_{d}/src/some_long_name_{n}.rs\n"));
            }
        }
        let short = paths(&text).unwrap();
        assert!(count(&short.text) <= LIST_TOKENS + 20, "{}", count(&short.text));
        assert!(
            short
                .text
                .starts_with("find: ./private: Permission denied\ncrates/part_0/src/ "),
            "{}",
            short.text
        );
        assert_eq!(
            short.what,
            "2400 paths by folder, only the number of entries in each folder"
        );
        // Not a list of paths.
        assert_eq!(paths(&"key: value and more\n".repeat(60)), None);
    }

    #[test]
    fn a_tree_is_drawn_with_spaces() {
        let text = ".\n├── a\n│\u{a0}\u{a0} ├── b.rs\n│\u{a0}\u{a0} └── c\n│\u{a0}\u{a0}     └── d.rs\n└── e.rs\n\n2 directories, 3 files\n";
        let short = tree(text).unwrap();
        assert_eq!(
            short.text,
            ".\n a\n  b.rs\n  c\n   d.rs\n e.rs\n2 directories, 3 files\n"
        );
        let ascii = ".\n|-- a\n|   |-- b.rs\n|   `-- c.rs\n`-- e.rs\n";
        assert_eq!(tree(ascii).unwrap().text, ".\n a\n  b.rs\n  c.rs\n e.rs\n");
        assert_eq!(tree("a\nb\nc\n"), None);
    }

    #[test]
    fn a_large_tree_keeps_its_upper_levels() {
        let mut text = String::from(".\n");
        for a in 0..20 {
            text.push_str(&format!("├── part_{a}\n"));
            for b in 0..60 {
                text.push_str(&format!("│   ├── some_long_name_{b}.rs\n"));
            }
        }
        let short = tree(&text).unwrap();
        assert_eq!(short.text.lines().nth(1), Some(" part_0 (+60 below)"));
        assert_eq!(short.text.lines().count(), 21);
        assert_eq!(short.what, "the first 1 levels, one space per level");
        // What could not be read is named, wherever it is.
        let text = text.replace(
            "├── part_3\n",
            "├── part_3\n│   ├── in\n│   │   ├── a\n│   │   └── private  [error opening dir]\n",
        );
        let short = tree(&text).unwrap();
        assert!(
            short
                .text
                .contains("\n part_3 (+63 below)\n  in/private  [error opening dir]\n part_4 "),
            "{}",
            short.text
        );
    }

    #[test]
    fn processes_show_the_busiest_and_name_the_rest() {
        let mut text = String::from("USER   PID  %CPU %MEM      VSZ    RSS   TT  STAT STARTED      TIME COMMAND\n");
        for n in 0..40 {
            text.push_str(&format!(
                "me   {}   {}.0  0.1 435208 12345   ??  S    10:00AM   0:01.02 /usr/libexec/daemon_{} --flag {}\n",
                100 + n,
                n % 30,
                n % 3,
                "x".repeat(150)
            ));
        }
        text.push_str("me   900   0.0  0.0 435208 12345   ??  S    10:00AM   0:01.02 /Applications/Some App.app/Contents/MacOS/Some App --type=x\n");
        text.push_str(
            "me   901   0.0  0.0 435208 12345   ??  S    10:00AM   0:01.02 node --inspect /srv/web/server.js\n",
        );
        let short = processes(&text, false).unwrap();
        let lines: Vec<&str> = short.text.lines().collect();
        assert_eq!(lines[0], "PID %CPU %MEM COMMAND");
        assert!(
            lines[1].starts_with("129 29.0 0.1 /usr/libexec/daemon_2 --flag xxx"),
            "{}",
            lines[1]
        );
        assert!(lines[1].ends_with("..."));
        assert_eq!(lines.len(), 27);
        assert!(lines[26].starts_with("others: Some App, daemon_0 x"), "{}", lines[26]);
        assert!(lines[26].ends_with("node server.js"), "{}", lines[26]);
        assert_eq!(short.what, "the 25 busiest of 42 processes, the others by name");
        assert_eq!(processes("PID TTY TIME CMD\n1 ?? 0:00.01 zsh\n", false), None);
        // The caller's own order stays.
        let sorted = processes(&text, true).unwrap();
        assert!(
            sorted.text.lines().nth(1).unwrap().starts_with("100 0.0 0.1 /usr/"),
            "{}",
            sorted.text
        );
        assert_eq!(sorted.what, "the first 25 of 42 processes, the others by name");
        // Columns the caller chose are what they want to see.
        let own: String = (0..60).map(|n| format!("{n} {} /usr/bin/x\n", n * 100)).collect();
        assert_eq!(processes(&format!("  PID    RSS COMMAND\n{own}"), false), None);
        let times: String = (0..40)
            .map(|n| format!("me {n} 1 0 10:00AM ?? 0:{n:02}.10 /usr/bin/x_{n}\n"))
            .collect();
        let short = processes(
            &format!("  UID   PID  PPID   C STIME   TTY           TIME CMD\n{times}"),
            false,
        )
        .unwrap();
        assert!(
            short.text.starts_with("PID COMMAND\n39 /usr/bin/x_39\n"),
            "{}",
            short.text
        );
        assert_eq!(
            short.what,
            "the 25 with the most CPU time of 40 processes, the others by name"
        );
        assert_eq!(seconds("1-02:03:04"), 26.0 * 3600.0 + 184.0);
    }
}
