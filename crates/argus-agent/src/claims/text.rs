//! What a text states about the code, as far as it is clear without
//! understanding the text: a file, a line of a file, and the name of something
//! in the code. Everything that could mean something else is left out.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

/// The texts of one finding, or a summary, or an answer.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Text<'a> {
    /// What the person knows it as: `title`, `body`, `fix`, `challenge`, `summary`, `answer`.
    pub part: &'static str,
    pub text: &'a str,
}

/// What is claimed to be there.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum What {
    /// A file by its path or the end of it, and the last line named. Line 0 is
    /// one that no file has, and so is the largest number there is.
    Place { path: String, line: Option<usize> },
    /// A name with what it belongs to: `Basket::total` is `["Basket", "total"]`.
    /// A name on something that is not told (`.total()`) has "" before it.
    Name(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Claim {
    /// As the text has it.
    pub text: String,
    pub part: &'static str,
    pub what: What,
    /// The sentence proposes something new, says that it is missing, or calls
    /// it a thing of the system or of a database: that it is nowhere says nothing.
    pub open: bool,
}

/// Characters of a claim that are kept; a longer one is no name.
const LONGEST: usize = 160;

/// File name endings that make a word a file.
const ENDINGS: &str = "rs py pyi ts tsx js jsx mjs cjs mts cts go java kt kts scala swift c cc cpp cxx h hh hpp cs rb php \
    ex exs erl hs ml lua dart vue svelte astro css scss sass less html htm md mdx rst adoc txt json jsonc json5 jsonl toml \
    yaml yml xml ini cfg conf sql sh bash zsh fish ps1 bat proto graphql gql prisma tf hcl nix gradle properties lock csv \
    tsv ipynb snap svg png jpg gif ico tmpl tpl j2 hbs ejs erb";
/// Files that have no ending. Their names are words too: one counts with a
/// folder before it or a line after it.
const BARE_FILES: [&str; 9] = [
    "Makefile",
    "Dockerfile",
    "Justfile",
    "justfile",
    "Jenkinsfile",
    "Gemfile",
    "Rakefile",
    "Procfile",
    "LICENSE",
];
/// Products that are called like a file.
const PRODUCTS: [&str; 12] = [
    "Node.js",
    "node.js",
    "Next.js",
    "Nuxt.js",
    "Vue.js",
    "React.js",
    "Express.js",
    "Nest.js",
    "D3.js",
    "Three.js",
    "Chart.js",
    "Deno.js",
];
/// Names nobody means, alone or at the start of a name: `foo_bar`, `yourToken`.
const STAND_INS: [&str; 6] = ["foo", "bar", "baz", "qux", "your", "my"];
/// Files and folders nobody means. `user.name` and `file_path` are real names.
const EXAMPLE_FILES: [&str; 7] = ["example", "sample", "some", "xxx", "file", "filename", "name"];
const DOMAINS: [&str; 8] = ["com", "org", "net", "io", "dev", "ai", "app", "local"];

/// Words of a sentence that speaks of what could be, not of what is.
const PROPOSES: &str = "add adding create creating introduce introducing define defining extract extracting implement \
    implementing propose proposing suggest suggesting recommend consider could should would might must need needs rename \
    renaming instead better rather eg example examples hypothetical imagine";
/// First words of a sentence that tells somebody to do something. Not "read"
/// and "test": "Read `a_b`" is what the agent did, and "Test `a_b`" is one.
const TELLS: &str =
    "use wrap replace call return pass check guard keep set make move change switch prefer try put write \
    split convert validate handle catch cover assert avoid drop let give";
/// Word groups that say something is not there, near it on either side.
const ABSENT: [&str; 16] = [
    " no such ",
    " not exist",
    " doesn t exist",
    " don t exist",
    " exists ",
    " nonexistent ",
    " undefined ",
    " undeclared ",
    " not defined ",
    " not declared ",
    " not found ",
    " never defined ",
    " missing ",
    " absent ",
    " nowhere ",
    " unknown ",
];
/// The same, of what comes after them: "`a_b` lacks a guard" says that `a_b` is there.
const ABSENT_AFTER: [&str; 5] = [" there is no ", " there are no ", " lacks ", " lack ", " neither "];
/// The same, of what comes before them: "`a_b` was replaced by a guard".
const GONE: [&str; 8] = [
    " was replaced ",
    " is replaced ",
    " was removed ",
    " is removed ",
    " was renamed ",
    " is renamed ",
    " is gone ",
    " used to be ",
];
/// Words that say it of the very next thing: "without a `LICENSE.txt`", but not
/// "without calling `a_b`". Between them may only be one of `LINKS`.
const NONE_OF: &str = "without no neither";
const LINKS: &str = "a an any the its their or and nor either";

/// Words that say the thing next to them is none of the project.
const OUTSIDE: [&str; 13] = [
    " syscall ",
    " syscalls ",
    " system call ",
    " system calls ",
    " errno ",
    " ioctl ",
    " sysctl ",
    " libc ",
    " glibc ",
    " posix ",
    " win32 ",
    " pragma ",
    " standard library ",
];
/// Databases, and what they have that a text can name.
const DATABASES: &str = "postgres postgresql mysql mariadb sqlite duckdb redis";
const OF_DATABASES: &str = "setting settings function functions parameter option pragma lock type extension operator";
/// Systems. A name like `MAX_SIZE` in a sentence about one can be its constant.
const SYSTEMS: &str = "syscall syscalls errno posix libc glibc kernel linux windows win32 unix macos darwin bsd";
/// With one of these, "system" is one as well: "a constant of the system".
const OF_SYSTEMS: &str = "call calls constant constants flag flags signal signals";

fn listed(list: &str, word: &str) -> bool {
    list.split_ascii_whitespace().any(|w| w == word)
}

/// The text without its code blocks, in paragraphs and list items, each on one
/// line; and the code blocks.
fn blocks(text: &str) -> (Vec<String>, String) {
    let (mut blocks, mut code) = (vec![String::new()], String::new());
    let mut fence: Option<&str> = None;
    for line in text.lines() {
        let line = line.trim();
        if let Some(mark) = fence {
            match line.starts_with(mark) {
                true => fence = None,
                false => {
                    code.push_str(line);
                    code.push('\n');
                }
            }
            continue;
        }
        let numbered = line.trim_start_matches(|c: char| c.is_ascii_digit());
        let item = line.starts_with(['-', '*', '+', '#', '>', '|'])
            || (numbered.len() < line.len() && numbered.starts_with([')', '.']));
        if let Some(mark) = ["```", "~~~"].into_iter().find(|m| line.starts_with(m)) {
            fence = Some(mark);
            blocks.push(String::new());
            continue;
        }
        if line.is_empty() || item {
            blocks.push(String::new());
        }
        if let Some(block) = blocks.last_mut() {
            block.push_str(line);
            block.push(' ');
        }
    }
    blocks.retain(|b| !b.trim().is_empty());
    (blocks, code)
}

/// The code blocks of a text. What is written there is a proposal.
pub(super) fn code_blocks(text: &str) -> String {
    blocks(text).1
}

/// A block in pieces: plain text, and what stands in backticks (`true`).
fn pieces(block: &str) -> Vec<(bool, &str)> {
    // The runs of backticks. A run is closed by the next one of its length.
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for (at, _) in block.match_indices('`') {
        match runs.last_mut() {
            Some((start, len)) if *start + *len == at => *len += 1,
            _ => runs.push((at, 1)),
        }
    }
    let mut next: HashMap<usize, usize> = HashMap::new();
    let mut closed_by: Vec<Option<usize>> = runs
        .iter()
        .enumerate()
        .rev()
        .map(|(i, run)| next.insert(run.1, i))
        .collect();
    closed_by.reverse();
    let mut pieces = Vec::new();
    let (mut from, mut run) = (0, 0);
    while run < runs.len() {
        let Some(close) = closed_by[run] else {
            run += 1;
            continue;
        };
        let ((open, len), (end, _)) = (runs[run], runs[close]);
        pieces.push((false, &block[from..open]));
        pieces.push((true, &block[open + len..end]));
        (from, run) = (end + len, close + 1);
    }
    pieces.push((false, &block[from..]));
    pieces
}

/// What stands for a claim among the words of its sentence: a file called
/// `add.rs` proposes nothing.
const CLAIM: &str = "`";
/// How near to a claim the words must be that say it is not there.
const BEFORE: usize = 4;
const AFTER: usize = 5;

/// The words of a sentence, small and without marks, and the claims in it.
#[derive(Default)]
struct Sentence {
    words: Vec<String>,
    /// Each claim with its place among the words.
    claims: Vec<(Claim, usize)>,
}

/// True for the name of a constant: `O_NOFOLLOW`.
fn is_constant(what: &What) -> bool {
    let What::Name(parts) = what else { return false };
    let last = parts.last().map_or("", String::as_str);
    last.contains('_') && !last.contains(|c: char| c.is_ascii_lowercase())
}

impl Sentence {
    fn say(&mut self, plain: &str) {
        let words = plain.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty());
        self.words.extend(words.map(str::to_lowercase));
    }

    /// Something that is claimed, or that only stands in backticks.
    fn name(&mut self, claim: Option<Claim>) {
        self.claims.extend(claim.map(|c| (c, self.words.len())));
        self.words.push(CLAIM.to_string());
    }

    fn has(&self, list: &str) -> bool {
        self.words.iter().any(|w| listed(list, w))
    }

    /// The whole sentence proposes something.
    fn proposes(&self) -> bool {
        self.has(PROPOSES)
            || self.words.first().is_some_and(|w| listed(TELLS, w))
            || self.words.windows(2).any(|w| w[0] == "e" && w[1] == "g")
    }

    /// The sentence says that the claim at `at` is not there: "there is no
    /// `a_b`", but not "`a_b` is slow and has no test".
    fn denies(&self, at: usize) -> bool {
        let before = format!(" {} ", self.words[at.saturating_sub(BEFORE)..at].join(" "));
        let after = format!(" {} ", self.after(at).join(" "));
        let near = format!("{before}{}", &after[1..]);
        let reached = self.words[..at]
            .iter()
            .rev()
            .take(BEFORE)
            .find(|w| *w != CLAIM && !listed(LINKS, w));
        ABSENT.iter().any(|group| near.contains(group))
            || ABSENT_AFTER.iter().any(|group| before.contains(group))
            || GONE.iter().any(|group| after.contains(group))
            || reached.is_some_and(|w| listed(NONE_OF, w))
            // "`a_b` is neither here nor there", "and `c_d` neither".
            || self.after(at).iter().any(|w| w == "neither")
    }

    /// The words next to the claim at `at` say that it is none of the project.
    fn is_outside(&self, at: usize) -> bool {
        let near = &self.words[at.saturating_sub(BEFORE)..(at + AFTER + 1).min(self.words.len())];
        let text = format!(" {} ", near.join(" "));
        let any = |list: &str| near.iter().any(|w| listed(list, w));
        OUTSIDE.iter().any(|group| text.contains(group)) || (any(DATABASES) && any(OF_DATABASES))
    }

    fn after(&self, at: usize) -> &[String] {
        &self.words[at..(at + AFTER + 1).min(self.words.len())]
    }

    /// The sentence is over. What it says as a whole is worked out once, for
    /// all its claims.
    fn close(&mut self, found: &mut Found) {
        let claims = std::mem::take(&mut self.claims);
        let proposes = !claims.is_empty() && self.proposes();
        let system = !claims.is_empty() && (self.has(SYSTEMS) || (self.has("system") && self.has(OF_SYSTEMS)));
        for (mut claim, at) in claims {
            // Only a claim that is kept is worth the look around it.
            let Some(place) = found.place(&claim) else { continue };
            claim.open = proposes || (system && is_constant(&claim.what)) || self.denies(at) || self.is_outside(at);
            found.keep(claim, place);
        }
        self.words.clear();
    }
}

/// The claims of a text, each once, up to a bound.
struct Found {
    claims: Vec<Claim>,
    at: HashMap<What, usize>,
    most: usize,
    beyond: HashSet<What>,
}

impl Found {
    /// Where this claim belongs: its place, or that of the same one before it.
    fn place(&mut self, claim: &Claim) -> Option<usize> {
        match self.at.get(&claim.what) {
            Some(same) => Some(*same),
            None if self.claims.len() < self.most => Some(self.claims.len()),
            None => {
                self.beyond.insert(claim.what.clone());
                None
            }
        }
    }

    fn keep(&mut self, claim: Claim, place: usize) {
        match self.claims.get_mut(place) {
            Some(same) => same.open |= claim.open,
            None => {
                self.at.insert(claim.what.clone(), place);
                self.claims.push(claim);
            }
        }
    }
}

/// Where the first sentence of `text` ends: after its mark, before a space.
fn sentence_end(text: &str) -> Option<usize> {
    text.char_indices().find_map(|(i, c)| {
        let next = text[i + c.len_utf8()..].chars().next();
        let short = ["e.g", "i.e", "vs", "cf", "etc"].iter().any(|s| text[..i].ends_with(s));
        (matches!(c, '.' | '!' | '?') && next.is_some_and(char::is_whitespace) && !short).then_some(i + 1)
    })
}

/// The first `most` clear claims of a text, each once, in its order, and what the
/// text claims beyond those. The rest of the text is still read for what it says
/// about the first ones, until `until`; what comes after that is in neither.
pub(super) fn claims(text: &Text, most: usize, until: Instant) -> (Vec<Claim>, HashSet<What>) {
    let mut found = Found {
        claims: Vec::new(),
        at: HashMap::new(),
        most,
        beyond: HashSet::new(),
    };
    for block in blocks(text.text).0 {
        let mut now = Sentence::default();
        for (code, piece) in pieces(&block) {
            if Instant::now() >= until {
                return (found.claims, found.beyond);
            }
            if code {
                let what = place(piece, true).or_else(|| name(piece));
                now.name(what.map(|what| claim(text, piece, what)));
                continue;
            }
            let mut rest = piece;
            while !rest.is_empty() {
                let end = sentence_end(rest);
                let (sentence, later) = rest.split_at(end.unwrap_or(rest.len()));
                for word in sentence.split_whitespace() {
                    match place(word, false) {
                        Some(what) => now.name(Some(claim(text, trim(word), what))),
                        None => now.say(word),
                    }
                }
                if end.is_some() {
                    now.close(&mut found);
                }
                rest = later;
            }
        }
        now.close(&mut found);
    }
    (found.claims, found.beyond)
}

fn claim(text: &Text, as_written: &str, what: What) -> Claim {
    Claim {
        text: as_written.trim().to_string(),
        part: text.part,
        what,
        open: false,
    }
}

/// A word of plain text without the marks around it.
fn trim(word: &str) -> &str {
    word.trim_start_matches(|c: char| "()[]{}<>\"'*,;:!?|".contains(c))
        .trim_end_matches(|c: char| "()[]{}<>\"'*,;:!?|.".contains(c))
}

/// `src/pay.rs`, `src/pay.rs:12`, `pay.rs:12-20`, `src/pay.rs#L12`. A file
/// without a folder is one in backticks only, or with a line.
fn place(word: &str, code: bool) -> Option<What> {
    let word = if code { word.trim() } else { trim(word) };
    let cut = word.find(':').or_else(|| word.find("#L")).unwrap_or(word.len());
    let (path, rest) = word.split_at(cut);
    if path.len() > LONGEST {
        return None;
    }
    let line = line_of(rest)?;
    let path = path.strip_prefix("./").unwrap_or(path);
    is_path(path, code, line.is_some()).then(|| What::Place {
        path: path.to_string(),
        line,
    })
}

/// The last line `:12`, `:12-20`, `:12:5` (a column) or `#L12-L20` names;
/// `None` inside when it names none, and outside when this is something else.
fn line_of(rest: &str) -> Option<Option<usize>> {
    if rest.is_empty() || rest.starts_with("::") {
        return Some(None);
    }
    let numbers = rest.trim_start_matches(':').trim_start_matches("#L");
    let digits = |s: &str| s.len() - s.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    // A number that does not fit is larger than any file.
    let number = |s: &str| match digits(s) {
        0 => None,
        end => Some(s[..end].parse().unwrap_or(usize::MAX)),
    };
    let first: usize = number(numbers)?;
    let rest = &numbers[digits(numbers)..];
    if !rest
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '-' | '\u{2013}' | 'L' | ':' | ','))
    {
        return None;
    }
    let to = rest
        .strip_prefix(['-', '\u{2013}'])
        .map(|to| to.trim_start_matches('L'));
    let last = to.and_then(number).unwrap_or(first);
    // Lines are counted from 1: from 0 is wrong, wherever it ends.
    Some(Some(if first == 0 { 0 } else { last.max(first) }))
}

/// True for the path of a file inside a repository. A name without a folder
/// will do in backticks (`code`), or with a line.
fn is_path(path: &str, code: bool, line: bool) -> bool {
    // Folders like `(shop)/[id]` are cut off from their words only by backticks.
    let allowed = |c: char| c.is_ascii_alphanumeric() || "_.@+-/".contains(c) || (code && "[]$()".contains(c));
    if path.starts_with(['/', '$', '-', '@', '(', '['])
        || path.contains("..")
        || !path.chars().all(allowed)
        || PRODUCTS.contains(&path)
    {
        return false;
    }
    let parts: Vec<&str> = path.split('/').collect();
    if parts.iter().any(|p| p.is_empty() || p.trim_matches('.').is_empty()) {
        return false;
    }
    // `example.com/a.js`, `Node.js/Express.js`.
    if parts.len() > 1 && parts[0].trim_start_matches('.').contains('.') {
        return false;
    }
    let file = parts[parts.len() - 1];
    let is_file = match file.rsplit_once('.') {
        Some((stem, ending)) => !stem.is_empty() && listed(ENDINGS, ending) && !is_example(stem),
        None => parts.len() > 1 && BARE_FILES.contains(&file),
    };
    let alone = code || line || parts.len() > 1;
    is_file && alone && !path.contains("path/to/") && !is_example(parts[0]) && !is_variable(parts[0])
}

/// True for `foo`, `my_table`, `yourToken`: an example of a name.
fn stands_in(name: &str) -> bool {
    let end = name
        .char_indices()
        .find(|(i, c)| *i > 0 && (matches!(c, '_' | '-' | '.') || c.is_ascii_digit() || c.is_ascii_uppercase()))
        .map_or(name.len(), |(i, _)| i);
    STAND_INS.contains(&name[..end].to_ascii_lowercase().as_str())
}

/// True for an example of a file or a folder: also `file1` and `YYYY-MM-DD`.
fn is_example(name: &str) -> bool {
    let word = name.trim_end_matches(|c: char| c.is_ascii_digit()).to_ascii_lowercase();
    stands_in(name) || EXAMPLE_FILES.contains(&word.as_str()) || name.contains("YYYY")
}

/// True for a folder that is the value of a variable: `CODEX_HOME/a.toml`.
fn is_variable(folder: &str) -> bool {
    folder.contains('_')
        && folder
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

/// True for a letter case that only names of code have: `getUser`, `TaskList`.
fn inner_capital(name: &str) -> bool {
    name.as_bytes()
        .windows(2)
        .any(|w| w[0].is_ascii_lowercase() && w[1].is_ascii_uppercase())
}

/// A code name, alone in its backticks: `total(…)`, `Basket::total`,
/// `self.total`, `get_user`, `getUser`. A plain word is none, and neither is an
/// expression.
fn name(span: &str) -> Option<What> {
    let span = span.trim();
    if span.len() > LONGEST || PRODUCTS.contains(&span) {
        return None;
    }
    let mut rest = span.strip_prefix(['&', '@', '$']).unwrap_or(span);
    let mut parts: Vec<String> = Vec::new();
    if let Some(on_something) = rest.strip_prefix('.') {
        parts.push(String::new());
        rest = on_something;
    }
    loop {
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        let part = &rest[..end];
        if part.is_empty() || part.starts_with(|c: char| c.is_ascii_digit()) {
            return None;
        }
        parts.push(part.to_string());
        rest = &rest[end..];
        match ["::", "?.", "->", ".", "#"].iter().find_map(|s| rest.strip_prefix(s)) {
            Some(next) => rest = next,
            None => break,
        }
    }
    let called = is_call(rest)?;
    let last = parts.last()?;
    // `ARGUS_` and `__init__`: the start of names, and a name of the language.
    if last.ends_with('_') || parts.iter().any(|p| stands_in(p)) {
        return None;
    }
    let small = |p: &String| p.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    if !called && parts.iter().all(small) && DOMAINS.contains(&last.as_str()) {
        return None;
    }
    (called || parts.len() > 1 || last.trim_start_matches('_').contains('_') || inner_capital(last))
        .then_some(What::Name(parts))
}

/// Whether what follows a name calls it: `()`, `(a, b)?`, `!`, `!(…)`; `None`
/// when it is something else, or goes on after the call.
fn is_call(rest: &str) -> Option<bool> {
    let rest = rest.trim_end_matches(['?', ';']);
    let macro_call = rest.strip_prefix('!');
    let rest = macro_call.unwrap_or(rest);
    if rest.is_empty() {
        return Some(macro_call.is_some());
    }
    let mut depth = 0usize;
    for (i, c) in rest.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.checked_sub(1)?,
            _ => {}
        }
        if depth == 0 {
            return (c == ')' && i + 1 == rest.len()).then_some(true);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str) -> Vec<Claim> {
        let soon = Instant::now() + std::time::Duration::from_secs(60);
        claims(&Text { part: "body", text }, 40, soon).0
    }

    fn texts(text: &str) -> Vec<String> {
        found(text).into_iter().map(|c| c.text).collect()
    }

    fn place_of(text: &str) -> Option<(String, Option<usize>)> {
        match found(text).pop()?.what {
            What::Place { path, line } => Some((path, line)),
            What::Name(_) => None,
        }
    }

    #[test]
    fn files_and_lines() {
        let at = |path: &str, line| Some((path.to_string(), line));
        assert_eq!(place_of("see src/pay.rs, please"), at("src/pay.rs", None));
        assert_eq!(place_of("(src/pay.rs:12)."), at("src/pay.rs", Some(12)));
        assert_eq!(place_of("`./src/pay.rs:12-20`"), at("src/pay.rs", Some(20)));
        assert_eq!(place_of("pay.rs:12:5: oh"), at("pay.rs", Some(12)));
        assert_eq!(place_of("src/pay.rs#L9-L11"), at("src/pay.rs", Some(11)));
        assert_eq!(place_of("`pay.rs`"), at("pay.rs", None));
        assert_eq!(place_of("`tests/test_pay.py::TestPay`"), at("tests/test_pay.py", None));
        assert_eq!(
            place_of("`app/(shop)/[id]/page.tsx`"),
            at("app/(shop)/[id]/page.tsx", None)
        );
        assert_eq!(place_of("**docker/Dockerfile**"), at("docker/Dockerfile", None));
        for nothing in [
            "pay.rs is a file without its folder",
            "Node.js/Express.js or `Node.js`",
            "and/or, input/output, feat/x, GET /orders/{id}",
            "https://example.com/a/b.js and example.com/b.js",
            "/etc/app.conf, ~/.codex/config.toml, $HOME/a.sh, ../a/b.rs",
            "src/**/*.rs and src/{a,b}.rs",
            "path/to/file.rs and `foo.rs`",
            "localhost:8080, 12:30",
            "@scope/pkg/index.js",
            "version 1.2/3.4",
            "`2026/YYYY-MM-DD.yaml`, `query_..._what.md`, `notes/file1.md`",
            "`CODEX_HOME/log/a.json`, `my-app/src/main.rs`",
            "[a link](docs/pay.md)",
        ] {
            assert_eq!(texts(nothing), Vec::<String>::new(), "{nothing}");
        }
    }

    #[test]
    fn names_stand_alone_in_backticks() {
        for (text, parts) in [
            ("`total(&[])`", vec!["total"]),
            ("`Basket::total`", vec!["Basket", "total"]),
            ("`self.total_sum(a, (b, c))?`", vec!["self", "total_sum"]),
            ("`get_user`", vec!["get_user"]),
            ("`getUser`", vec!["getUser"]),
            ("`.unwrap_or(0)`", vec!["", "unwrap_or"]),
            ("`@login_required`", vec!["login_required"]),
            ("`println!(\"a\")`", vec!["println"]),
            ("``user?.name``", vec!["user", "name"]),
            ("`MAX_SIZE`", vec!["MAX_SIZE"]),
            ("`file_path`", vec!["file_path"]),
        ] {
            let parts = parts.into_iter().map(str::to_string).collect();
            assert_eq!(found(text).pop().map(|c| c.what), Some(What::Name(parts)), "{text}");
        }
        for nothing in [
            "get_user without backticks",
            "`total` is a word",
            "`items[0]`, `a + b_c`, `let first_item = 1`, `foo_bar`, `your_token`",
            "`items.iter().sum()` and `f(a)(b)`",
            "`--some-flag`, `cargo test`, `ARGUS_`, `__init__`, `api.openai.com`",
            "`1.5` `v1.2.3`",
            "``` `a_b` ```",
        ] {
            assert_eq!(texts(nothing), Vec::<String>::new(), "{nothing}");
        }
    }

    #[test]
    fn code_blocks_are_left_out_and_a_claim_counts_once() {
        let text =
            "`a_total()` breaks.\n\n```rust\nlet x = `b_total`; src/b.rs\n```\n- `a_total()` again\nand `c_total`";
        assert_eq!(texts(text), ["a_total()", "c_total"]);
        assert_eq!(code_blocks(text), "let x = `b_total`; src/b.rs\n");
        // An open block goes to the end, and a lonely backtick opens nothing.
        assert_eq!(texts("`a_b` ` c_d\n```\n`e_f`"), ["a_b"]);
    }

    #[test]
    fn a_sentence_tells_what_is_from_what_could_be() {
        let open = |text: &str| found(text).into_iter().map(|c| c.open).collect::<Vec<_>>();
        assert_eq!(
            open("`a_b` panics. Add `c_d` before it. Then `e_f` runs."),
            [false, true, false]
        );
        assert_eq!(open("Use `a_b` here"), [true]);
        assert_eq!(open("Callers use `a_b`, e.g. `c_d`."), [true, true]);
        assert_eq!(open("The change adds `a_b`."), [false]);
        assert_eq!(open("There is no `a_b` in\nsrc/c.rs."), [true, false]);
        assert_eq!(open("`a_b` is the only caller of it, and there is no guard."), [false]);
        assert_eq!(open("The file `src/add.rs` calls `a_b`"), [false, false]);
        assert_eq!(open("`a_b` does not exist. `c_d` does not check it."), [true, false]);
        assert_eq!(
            open("`a_b` was replaced by it. The check was removed from `c_d`."),
            [true, false]
        );
        // Said once as a fact and once as a wish: it may be a wish.
        assert_eq!(open("`a_b` is slow. It should call `a_b` once."), [true]);
    }
}
