//! What of an answer may be posted. A model wrote it, for people and agents on other
//! computers, and nobody reads it before it goes out. So it is looked through: nothing that
//! looks like a key leaves, no password in an address, and no folder of this computer.

use crate::ending::bare;
use std::path::{Path, PathBuf};

/// The longest text the agent posts, in characters: an older Argus drops what is longer
/// than 4,000.
pub(crate) const POST_CHARS: usize = 3_900;
/// So much of it is left for the line Argus writes below what the agent said.
const OWN_LINE: usize = 200;
/// The longest last line that is kept whole when a text is cut, in characters.
const LAST_LINE: usize = 400;
/// The longest title of a commit, in characters.
const TITLE_CHARS: usize = 70;
/// Stands where a text was cut.
const LEFT_OUT: &str = "\n\n[…]\n\n";

/// A folder on this computer, by the name of its repository in the workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Known {
    pub repo: String,
    pub path: PathBuf,
}

/// The text holds something that looks like a key. It is not posted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HoldsKey;

/// `answer` as it is posted. `withhold` takes out of a text what looks like a key.
pub(crate) fn checked(
    answer: &str,
    known: &[Known],
    home: Option<&Path>,
    withhold: &dyn Fn(&str) -> String,
) -> Result<String, HoldsKey> {
    let text = clean(answer);
    // Before anything is changed or cut: half a key is a key too.
    if withhold(&text) != text {
        return Err(HoldsKey);
    }
    let text = without_passwords(&text);
    let text = without_folders(&text, known, home);
    Ok(cut(&text, POST_CHARS - OWN_LINE))
}

/// No control characters but the line break, and no empty lines at the ends.
fn clean(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\t', "    ");
    let text: String = text.chars().filter(|c| *c == '\n' || !c.is_control()).collect();
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    lines.join("\n").trim_matches('\n').to_string()
}

/// `https://bat:secret@host` without what stands in front of the host.
fn without_passwords(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let (before, after) = rest.split_at(at + 3);
        out.push_str(before);
        let end = after.find(|c: char| c.is_whitespace() || "/?#\"'`<>()[]|\\".contains(c));
        let end = end.unwrap_or(after.len());
        // A password can hold a sign that ends an address elsewhere: up to the last `@` in
        // front of the next blank.
        let word = after.find(char::is_whitespace).unwrap_or(after.len());
        let host = match after[..end].rfind('@') {
            Some(sign) if after[..sign].contains(':') => Some(sign),
            Some(_) => None,
            None => after[..word]
                .rfind('@')
                .filter(|sign| after[..*sign].contains(':') && !after[..*sign].contains("://"))
                .filter(|sign| !is_port(&after[..end]) && *sign > end),
        };
        rest = match host {
            Some(sign) => {
                out.push('…');
                &after[sign..]
            }
            None => after,
        };
    }
    out.push_str(rest);
    out
}

/// `db:5432`: behind the colon is no password.
fn is_port(host: &str) -> bool {
    let port = host.rsplit_once(':').map_or("", |(_, port)| port);
    !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit())
}

/// The folders of this computer as the names of their repositories: `/Users/bat/code/api/src/auth.ts:42`
/// is `api src/auth.ts:42` for everybody. What else is below the home folder begins with `~`.
fn without_folders(text: &str, known: &[Known], home: Option<&Path>) -> String {
    let mut folders: Vec<(String, &str)> = Vec::new();
    for folder in known {
        let real = folder.path.canonicalize().ok();
        for path in [Some(&folder.path), real.as_ref()].into_iter().flatten() {
            let path = path.to_string_lossy().trim_end_matches('/').to_string();
            if path.len() > 1 && !folders.iter().any(|(there, _)| *there == path) {
                folders.push((path, &folder.repo));
            }
        }
    }
    // A copy can lie in a folder that is known too: the longest one is meant.
    folders.sort_by_key(|(path, _)| std::cmp::Reverse(path.len()));
    let mut out = without_links(text, &folders);
    for (path, repo) in &folders {
        out = named(&out, path, repo);
    }
    if let Some(home) = home.map(|home| home.to_string_lossy().trim_end_matches('/').to_string()) {
        if home.len() > 1 {
            out = replaced(&out, &home, |_| "~".to_string());
        }
    }
    out
}

/// `[auth.ts](/Users/bat/code/api/src/auth.ts:42)`, as Codex writes a file, as `` `api src/auth.ts:42` ``.
/// A link into another folder keeps its words only, a link into the web stays.
fn without_links(text: &str, folders: &[(String, &str)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(middle) = rest.find("](") {
        let (before, after) = rest.split_at(middle);
        let target = &after[2..];
        let end = match target.strip_prefix('<') {
            Some(inner) => inner.find(">)").map(|end| (1, end + 1, end + 3)),
            None => target
                .find([')', '\n'])
                .filter(|end| target[*end..].starts_with(')'))
                .map(|end| (0, end, end + 1)),
        };
        let open = opening(before);
        let (Some((from, to, behind)), Some(open)) = (end, open) else {
            out.push_str(&rest[..middle + 2]);
            rest = &rest[middle + 2..];
            continue;
        };
        let path = target[from..to].strip_prefix("file://").unwrap_or(&target[from..to]);
        if !path.starts_with('/') {
            out.push_str(&rest[..middle + 2 + behind]);
        } else {
            out.push_str(&before[..open]);
            let inside = folders.iter().find_map(|(folder, repo)| {
                let rest = path.strip_prefix(folder.as_str())?;
                (rest.is_empty() || rest.starts_with('/')).then(|| in_repo(repo, rest))
            });
            match inside {
                Some(name) => out.push_str(&format!("`{name}`")),
                None => out.push_str(&before[open + 1..]),
            }
        }
        rest = &rest[middle + 2 + behind..];
    }
    out.push_str(rest);
    out
}

/// Where the bracket opens that ends behind `before`.
fn opening(before: &str) -> Option<usize> {
    let mut depth = 0;
    for (at, c) in before.char_indices().rev() {
        match c {
            ']' => depth += 1,
            '[' if depth == 0 => return Some(at),
            '[' => depth -= 1,
            '\n' => return None,
            _ => {}
        }
    }
    None
}

/// A path behind the folder of a repository, as everybody can read it: `api src/auth.ts:42`.
fn in_repo(repo: &str, rest: &str) -> String {
    let rest = rest.trim_start_matches('/');
    // `#L42` and `#L42-L50` are lines too.
    let rest = match rest.split_once("#L") {
        Some((path, lines)) if lines.starts_with(|c: char| c.is_ascii_digit()) => {
            format!("{path}:{}", lines.replace('L', ""))
        }
        _ => rest.to_string(),
    };
    match rest.is_empty() {
        true => repo.to_string(),
        false => format!("{repo} {rest}"),
    }
}

/// Every path below `folder` by the name of the repository, set as code where it is not.
fn named(text: &str, folder: &str, repo: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    while let Some(at) = find_folder(text, folder, last) {
        let from = match text[last..at].ends_with("file://") {
            true => at - "file://".len(),
            false => at,
        };
        out.push_str(&text[last..from]);
        let behind = &text[at + folder.len()..];
        let end = behind.find(ends_path).unwrap_or(behind.len());
        let path = behind[..end].trim_end_matches(['.', ':', ',']);
        let name = in_repo(repo, path);
        match in_code(text, from) {
            true => out.push_str(&name),
            false => out.push_str(&format!("`{name}`")),
        }
        last = at + folder.len() + path.len();
    }
    out.push_str(&text[last..]);
    out
}

fn ends_path(c: char) -> bool {
    c.is_whitespace() || "`\"'()[]<>{}|;*,".contains(c)
}

/// Whether the place `at` stands between backticks: in its line, or in a block of code.
fn in_code(text: &str, at: usize) -> bool {
    let before = &text[..at];
    let line = before.rsplit('\n').next().unwrap_or(before);
    let fences = before
        .lines()
        .filter(|line| line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~"));
    fences.count() % 2 == 1 || line.matches('`').count() % 2 == 1
}

/// Where `folder` stands in `text` from `from` on, as a whole name.
fn find_folder(text: &str, folder: &str, from: usize) -> Option<usize> {
    let mut start = from;
    while let Some(found) = text[start..].find(folder) {
        let at = start + found;
        let before = text[..at].chars().next_back();
        let behind = text[at + folder.len()..].chars().next();
        let is_start =
            text[..at].ends_with("file://") || before.is_none_or(|c| !(c.is_alphanumeric() || "/._-~".contains(c)));
        let is_end = behind.is_none_or(|c| c == '/' || c == ':' || ends_path(c) || c == '.');
        if is_start && is_end {
            return Some(at);
        }
        start = at + folder.len();
    }
    None
}

fn replaced(text: &str, folder: &str, with: impl Fn(&str) -> String) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    while let Some(at) = find_folder(text, folder, last) {
        out.push_str(&text[last..at]);
        out.push_str(&with(folder));
        last = at + folder.len();
    }
    out.push_str(&text[last..]);
    out
}

/// `text` in at most `most` characters. What is taken away is its middle: the last line can
/// be one that Argus reads.
pub(crate) fn cut(text: &str, most: usize) -> String {
    if text.chars().count() <= most {
        return text.to_string();
    }
    let last = text.trim_end().rsplit('\n').next().unwrap_or("").trim();
    let last = match last.chars().count() <= LAST_LINE.min(most / 2) {
        true => last,
        false => "",
    };
    let room = most - last.chars().count() - LEFT_OUT.chars().count();
    let mut head: String = text.chars().take(room).collect();
    // At the end of a line, when that is not far away.
    if let Some(end) = head.rfind('\n').filter(|end| *end > head.len() / 2) {
        head.truncate(end);
    }
    // A block of code that stays open would take the last line in.
    let fences = head.lines().filter(|line| line.trim_start().starts_with("```")).count();
    if fences % 2 == 1 {
        let open = head.rfind("```").unwrap_or(head.len());
        head.truncate(open);
    }
    format!("{}{LEFT_OUT}{last}", head.trim_end()).trim_end().to_string()
}

/// The title of a commit: the first line of an answer, without what only changes its look.
/// `None` when it says nothing.
pub(crate) fn title(answer: &str) -> Option<String> {
    let first = answer.lines().map(str::trim).find(|line| !line.is_empty())?;
    let line = bare(first.trim_start_matches('#').trim_start());
    // Whom it is said to is no part of what was done.
    let mut line = line.as_str();
    while let Some((name, rest)) = line.split_once(char::is_whitespace).filter(|_| line.starts_with('@')) {
        line = match name.ends_with(|c: char| c.is_alphanumeric() || ",:".contains(c)) {
            true => rest.trim_start(),
            false => break,
        };
    }
    let line = line.trim_end_matches(['.', ':']).trim();
    let is_wish = crate::ending::read(line) != crate::ending::Ending::default();
    if is_wish || !line.contains(char::is_alphanumeric) {
        return None;
    }
    if line.chars().count() <= TITLE_CHARS {
        return Some(line.to_string());
    }
    let short: String = line.chars().take(TITLE_CHARS - 1).collect();
    // Between two words, when there are words.
    let short = match short.rfind(' ').filter(|end| *end > short.len() / 2) {
        Some(end) => &short[..end],
        None => &short,
    };
    Some(format!("{}…", short.trim_end()))
}

/// `@saraa-agent` as `saraa-agent`. For text that goes to a place like GitHub, where somebody
/// else has that name and would be written to. In code it says something else, and stays.
pub(crate) fn without_mentions(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let before = text[..at].chars().next_back();
        let is_name = chars
            .peek()
            .is_some_and(|(_, next)| next.is_alphanumeric() || *next == '_');
        let is_word = before.is_some_and(|c| c.is_alphanumeric() || "_.-/".contains(c));
        if c != '@' || !is_name || is_word || in_code(text, at) {
            out.push(c);
        }
    }
    out
}

/// An answer as the text of a pull request. Its title stands above it there already, and the
/// line that asked for it is for the chat.
pub(crate) fn body(answer: &str, title: &str) -> String {
    let mut lines: Vec<&str> = answer.trim().lines().collect();
    if lines
        .last()
        .is_some_and(|line| crate::ending::read(line).wish.is_some())
    {
        lines.pop();
    }
    let plain = |line: &str| {
        let line = bare(line.trim().trim_start_matches('#').trim_start());
        line.trim_end_matches(['.', ':']).to_lowercase()
    };
    if lines.first().is_some_and(|first| plain(first) == plain(title)) {
        lines.remove(0);
    }
    without_mentions(lines.join("\n").trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known() -> Vec<Known> {
        [
            ("api", "/Users/bat/code/api"),
            ("web", "/Users/bat/code/web"),
            ("web", "/Users/bat/.argus/worktrees/web/fix-login-agent"),
        ]
        .map(|(repo, path)| Known {
            repo: repo.into(),
            path: path.into(),
        })
        .to_vec()
    }

    #[test]
    fn nobody_elsewhere_is_written_to() {
        for (text, there) in [
            (
                "@saraa-agent the endpoint is ready, @bat.",
                "saraa-agent the endpoint is ready, bat.",
            ),
            (
                "Ask (@bat-agent) or bat@example.com.",
                "Ask (bat-agent) or bat@example.com.",
            ),
            (
                "It needs `@types/node`.\n```python\n@app.route(\"/\")\n```\n@bat",
                "It needs `@types/node`.\n```python\n@app.route(\"/\")\n```\nbat",
            ),
            ("At 5 @ 3, see web/@scope/x", "At 5 @ 3, see web/@scope/x"),
        ] {
            assert_eq!(without_mentions(text), there);
        }
    }

    #[test]
    fn the_text_of_a_pull_request_does_not_repeat_its_title() {
        for (answer, text) in [
            (
                "Add the login.\n\nThe token is sent again.\n\nPull request: Add the login",
                "The token is sent again.",
            ),
            (
                "**Add the login**\nIt is tested.\n\n`Pull request: Add the login`",
                "It is tested.",
            ),
            (
                "Add the login endpoint.\n\nPull request: Add the login",
                "Add the login endpoint.",
            ),
            ("Pull request: Add the login", ""),
            ("It is tested.", "It is tested."),
        ] {
            assert_eq!(body(answer, "Add the login"), text);
        }
    }

    fn post(answer: &str) -> String {
        let home = Path::new("/Users/bat");
        checked(answer, &known(), Some(home), &|text| text.to_string()).unwrap()
    }

    #[test]
    fn a_file_is_named_so_that_everybody_finds_it() {
        for (answer, posted) in [
            (
                "The cookie is set in [auth.ts](/Users/bat/code/api/src/auth.ts:42).",
                "The cookie is set in `api src/auth.ts:42`.",
            ),
            (
                "[`auth.ts`](/Users/bat/code/api/src/auth.ts#L42-L50) does it",
                "`api src/auth.ts:42-50` does it",
            ),
            (
                "[a b.ts](</Users/bat/code/api/src/a b.ts:1>) and [x](file:///Users/bat/code/web/x.ts)",
                "`api src/a b.ts:1` and `web x.ts`",
            ),
            (
                "See /Users/bat/code/api/src/auth.ts:42, please.",
                "See `api src/auth.ts:42`, please.",
            ),
            ("See `/Users/bat/code/api/src/auth.ts:42`.", "See `api src/auth.ts:42`."),
            ("It is in /Users/bat/code/api.", "It is in `api`."),
            (
                "/Users/bat/.argus/worktrees/web/fix-login-agent/src/login.tsx changed",
                "`web src/login.tsx` changed",
            ),
            (
                "```\ncd /Users/bat/code/api && npm test\n```",
                "```\ncd api && npm test\n```",
            ),
            // What is not in a repository of the workspace.
            (
                "[notes](/Users/bat/notes/plan.md) and /Users/bat/other/x.rs",
                "notes and ~/other/x.rs",
            ),
            // Another folder whose name only begins like it.
            ("/Users/bat/code/api-old/a.ts", "~/code/api-old/a.ts"),
            ("/Users/batman/x", "/Users/batman/x"),
            // The web stays, and so does what is relative.
            (
                "[docs](https://example.com/Users/bat) `api src/auth.ts:42`",
                "[docs](https://example.com/Users/bat) `api src/auth.ts:42`",
            ),
            ("an [open bracket](and no end", "an [open bracket](and no end"),
            ("a](b)", "a](b)"),
        ] {
            assert_eq!(post(answer), posted, "{answer:?}");
        }
    }

    #[test]
    fn an_address_loses_its_password() {
        for (answer, posted) in [
            ("postgres://shop:hunter2@db:5432/shop", "postgres://…@db:5432/shop"),
            (
                "`https://bat:tok@example.com/x` and http://a:b@c",
                "`https://…@example.com/x` and http://…@c",
            ),
            ("redis://:p/w@cache:6379", "redis://…@cache:6379"),
            // No password in these.
            ("https://example.com/@bat", "https://example.com/@bat"),
            ("http://db:5432/x@y", "http://db:5432/x@y"),
            ("ssh://git@example.com/x.git", "ssh://git@example.com/x.git"),
            ("mail bat@example.com", "mail bat@example.com"),
            ("a :// b", "a :// b"),
        ] {
            assert_eq!(post(answer), posted, "{answer:?}");
        }
    }

    #[test]
    fn a_text_with_a_key_is_not_posted() {
        let withhold = |text: &str| text.replace("sk-live-1", "<value not shown>");
        let look = |answer: &str| checked(answer, &known(), None, &withhold);
        assert_eq!(look("The key is sk-live-1."), Err(HoldsKey));
        // Also behind the place where a text is cut.
        let long = format!("{}\nsk-live-1", "a line of text\n".repeat(600));
        assert_eq!(look(&long), Err(HoldsKey));
        assert_eq!(look("No key here.").as_deref(), Ok("No key here."));
    }

    #[test]
    fn a_long_answer_loses_its_middle_and_keeps_its_last_line() {
        let long = format!("Begins.\n{}\nWork on: #login in api", "a line of text\n".repeat(600));
        let posted = post(&long);
        assert!(posted.chars().count() <= POST_CHARS - OWN_LINE);
        assert!(posted.starts_with("Begins.\na line of text\n"));
        assert!(
            posted.ends_with("a line of text\n\n[…]\n\nWork on: #login in api"),
            "{posted}"
        );
        assert!(crate::ending::goes_to_work(&posted));
        // One long line, in letters of more than one byte.
        let posted = post(&"ログ".repeat(4_000));
        assert!(posted.chars().count() <= POST_CHARS - OWN_LINE);
        assert!(posted.ends_with("[…]"));
        // A block of code does not swallow the last line.
        let code = format!("```\n{}```\nDone.", "let a = 1;\n".repeat(600));
        let posted = post(&code);
        assert_eq!(posted.matches("```").count() % 2, 0);
        assert!(posted.ends_with("Done."));
        let short = "Two lines.\n\nWork on: #login";
        assert_eq!(post(short), short);
    }

    #[test]
    fn what_cannot_be_seen_does_not_go_out() {
        assert_eq!(post("\n\r\none\r\n\u{1b}[31mtwo\u{7}  \n\n"), "one\n[31mtwo");
    }

    #[test]
    fn a_commit_has_the_first_line_as_its_title() {
        for (answer, line) in [
            ("Add the login endpoint\n\nThe rest.", Some("Add the login endpoint")),
            ("\n**Added the login.**\n", Some("Added the login")),
            ("## `login` works now:", Some("login works now")),
            ("NOTHING TO ADD", None),
            ("Pull request: Login", None),
            ("---\n", None),
            ("", None),
        ] {
            assert_eq!(title(answer).as_deref(), line, "{answer:?}");
        }
        let long = title(&"many words in a row ".repeat(9)).unwrap();
        assert!(long.chars().count() <= TITLE_CHARS && long.ends_with("row…") || long.ends_with('…'));
        assert_eq!(title(&"x".repeat(200)).unwrap().chars().count(), TITLE_CHARS);
    }
}
