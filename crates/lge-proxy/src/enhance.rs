//! The prompt enhancer: a message the user typed is cleaned of filler words
//! (greetings, thanks, "please", "can you", "right!", insults), its kind of
//! task is told from its words (a bug, a review, a refactor, tests, a branch,
//! a commit, a correction of the agent's last attempt...), and it is placed
//! into that kind's template before it is sent: a role line, the request, the
//! rules the user stated in passing, how to go about it, and what to answer
//! with. A request of several parts also asks the model to restate it as a
//! numbered list of tasks before it starts.
//!
//! Everything happens on this machine, by rules, with no model call: the text
//! the user typed never leaves it unenhanced. The templates are plain files
//! under `<data dir>/prompts/<kind>.md` with `{request}` where the request
//! goes; lge writes its defaults there once and reads whatever the person
//! made of them since.
//!
//! An enhanced message is decided once, when it is new, and sent with the
//! same bytes on every later request of its conversation (the session ledger
//! keeps it), so the prompt cache is never broken by a template edited later.

use std::collections::BTreeMap;
use std::path::Path;

/// Where the request goes in a template.
pub const PLACEHOLDER: &str = "{request}";

/// A message longer than this is pasted material (a log, a file, a report):
/// it is sent as typed.
pub const MAX_CHARS: usize = 6000;

/// The kinds of task, in the order a tie between them is decided. The git
/// kinds after [`Kind::Git`] are chosen within it, by the operation asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Correction,
    Git,
    GitBranch,
    GitCommit,
    GitSync,
    GitReview,
    GitComment,
    Debug,
    Security,
    Performance,
    Review,
    Test,
    Refactor,
    Sql,
    Api,
    Diagram,
    Cloud,
    Architecture,
    Research,
    Docs,
    Feature,
    Explain,
    General,
}

impl Kind {
    pub const ALL: [Kind; 23] = [
        Kind::Correction,
        Kind::Git,
        Kind::GitBranch,
        Kind::GitCommit,
        Kind::GitSync,
        Kind::GitReview,
        Kind::GitComment,
        Kind::Debug,
        Kind::Security,
        Kind::Performance,
        Kind::Review,
        Kind::Test,
        Kind::Refactor,
        Kind::Sql,
        Kind::Api,
        Kind::Diagram,
        Kind::Cloud,
        Kind::Architecture,
        Kind::Research,
        Kind::Docs,
        Kind::Feature,
        Kind::Explain,
        Kind::General,
    ];

    /// The template's file name without `.md`.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Correction => "correction",
            Kind::Git => "git",
            Kind::GitBranch => "git_branch",
            Kind::GitCommit => "git_commit",
            Kind::GitSync => "git_sync",
            Kind::GitReview => "git_review",
            Kind::GitComment => "git_comment",
            Kind::Debug => "debug",
            Kind::Security => "security",
            Kind::Performance => "performance",
            Kind::Review => "review",
            Kind::Test => "test",
            Kind::Refactor => "refactor",
            Kind::Sql => "sql",
            Kind::Api => "api",
            Kind::Diagram => "diagram",
            Kind::Cloud => "cloud",
            Kind::Architecture => "architecture",
            Kind::Research => "research",
            Kind::Docs => "docs",
            Kind::Feature => "feature",
            Kind::Explain => "explain",
            Kind::General => "general",
        }
    }

    /// The words that tell the kind: a single word matches as a whole word,
    /// a phrase or a stem (ending in `*`) as written. Empty for the kinds
    /// chosen otherwise (a correction, an operation within git).
    fn words(self) -> &'static [&'static str] {
        match self {
            Kind::Git => &[
                "git",
                "commit",
                "commits",
                "push",
                "pull",
                "merge",
                "rebase",
                "cherry-pick",
                "stash",
                "branch",
                "branches",
                "checkout",
                "remote",
                "origin",
                "squash",
                "amend",
                "tag",
                "upstream",
                "gh",
                "new branch",
                "create a branch",
                "create branch",
                "branch from",
                "checkout -b",
                "commit message*",
                "review comment*",
                "pr comment*",
                "read the comment*",
                "write a comment",
                "write comment",
                "write it comment",
            ],
            Kind::Debug => &[
                "fix",
                "bug",
                "bugs",
                "error",
                "errors",
                "fails",
                "failing",
                "failed",
                "failure",
                "broken",
                "crash",
                "crashes",
                "exception",
                "traceback",
                "panic",
                "not working",
                "doesn't work",
                "does not work",
                "wrong result",
                "regression",
                "debug",
            ],
            Kind::Security => &[
                "security",
                "vulnerab*",
                "injection",
                "xss",
                "csrf",
                "auth bypass",
                "secret",
                "secrets",
                "cve",
                "sanitiz*",
                "permission check",
            ],
            Kind::Performance => &[
                "performance",
                "slow",
                "slower",
                "faster",
                "latency",
                "optimi*",
                "memory leak",
                "cpu",
                "throughput",
                "bottleneck",
                "profil*",
            ],
            Kind::Review => &[
                "review",
                "code review",
                "look over",
                "check my",
                "check this",
                "pr feedback",
                "pull request",
            ],
            Kind::Test => &[
                "test",
                "tests",
                "testing",
                "unit test*",
                "e2e",
                "integration test*",
                "coverage",
                "spec",
                "specs",
                "assert*",
                "mock*",
            ],
            Kind::Refactor => &[
                "refactor*",
                "clean up",
                "cleanup",
                "simplify",
                "restructure",
                "rename",
                "reorganiz*",
                "dedupe",
                "duplicat*",
                "extract",
                "modernize",
                "legacy",
            ],
            Kind::Sql => &[
                "sql",
                "query",
                "queries",
                "index",
                "indexes",
                "join",
                "postgres*",
                "mysql",
                "migration",
            ],
            Kind::Api => &[
                "api",
                "apis",
                "endpoint",
                "endpoints",
                "rest",
                "graphql",
                "grpc",
                "openapi",
                "swagger",
                "route",
                "routes",
                "contract",
                "contracts",
            ],
            Kind::Diagram => &[
                "diagram",
                "mermaid",
                "flowchart",
                "sequence diagram",
                "draw",
                "visuali*",
                "chart",
                "erd",
                "uml",
            ],
            Kind::Cloud => &[
                "aws",
                "gcp",
                "azure",
                "kubernetes",
                "k8s",
                "docker",
                "dockerfile",
                "helm",
                "terraform",
                "deploy*",
                "ci/cd",
                "pipeline",
                "github actions",
                "infra*",
                "cloud",
                "manifest",
                "manifests",
                "cluster",
                "ingress",
            ],
            Kind::Architecture => &[
                "architecture",
                "architect",
                "design",
                "system design",
                "scalab*",
                "microservice*",
                "data model",
                "schema",
                "module boundar*",
                "trade-off*",
                "tradeoff*",
            ],
            Kind::Research => &[
                "research",
                "compare",
                "comparison",
                "evaluate",
                "investigate",
                "which is better",
                "pros and cons",
                "alternatives",
                "benchmark",
                "survey",
                "options",
            ],
            Kind::Docs => &[
                "document",
                "documentation",
                "readme",
                "docs",
                "docstring*",
                "changelog",
                "comment",
                "comments",
            ],
            Kind::Feature => &[
                "implement",
                "add",
                "create",
                "build",
                "feature",
                "support",
                "integrate",
                "make",
                "introduce",
                "new",
                "configure",
            ],
            Kind::Explain => &[
                "what is",
                "what are",
                "what does",
                "how does",
                "how do",
                "how is",
                "why",
                "explain",
                "tell me",
                "meaning",
                "understand",
            ],
            Kind::Correction
            | Kind::GitBranch
            | Kind::GitCommit
            | Kind::GitSync
            | Kind::GitReview
            | Kind::GitComment
            | Kind::General => &[],
        }
    }

    /// The template lge writes when none is there.
    pub fn default_template(self) -> &'static str {
        match self {
            Kind::Correction => "Your previous attempt did not do what I asked. Correct it.

## What I want
{request}

## How to correct
1. Re-read my request above and the earlier messages; say in one line what went wrong in the previous attempt.
2. Check every fact against the code or a command's output before you state it; do not guess file names, APIs or results.
3. Do not redo work that is already correct; continue from there.
4. Where my request is unclear, take the most reasonable reading and say which, instead of asking.

## Answer with
What was wrong, what you changed, and the evidence that it is now right.
",
            Kind::Git => "You are an engineer handling version control in this repository, and in any other repository the request names.

## Request
{request}

## Rules
- In each repository, check `git status` and the current branch first; never lose uncommitted changes.
- Use the same branch name in every repository the request names; branch from the up-to-date default branch unless told otherwise.
- Commit only the changes that belong to this request, with a message that says what changed and why.
- Never force-push, rewrite published history or touch other branches unless asked.

## Answer with
Per repository: the branch, the commits (hash and message) and where they were pushed.
",
            Kind::GitBranch => "You are an engineer managing git branches in this repository, and in any other repository the request names.

## Request
{request}

## Rules
- Run `git status` first; carry over or stash uncommitted changes deliberately, never lose them.
- Branch from the base the request names, else from the up-to-date default branch (`git fetch` first).
- Follow the repository's branch naming (look at existing branches); use the same name in every repository the request names.

## Answer with
Per repository: the branch name, what it was created from, and the commands run.
",
            Kind::GitCommit => "You are an engineer writing commits in this repository.

## Request
{request}

## Rules
- Review `git status` and `git diff`; stage only the changes that belong to this request.
- Commit message: a short imperative subject (under 72 characters) in the style of the repository's recent commits (`git log --oneline -10`), then a body that says what changed and why.
- Never commit secrets, generated files or unrelated changes.

## Answer with
The commit hash, its message, and the files it contains.
",
            Kind::GitSync => "You are an engineer keeping a branch in sync with its remote.

## Request
{request}

## Rules
- Run `git status` and `git fetch` first; never discard local changes.
- Fast-forward or rebase as the repository does; on a conflict, stop and show both sides.
- Never force-push unless asked.

## Answer with
What was pulled (the commits), the branch's state afterwards, and any conflict.
",
            Kind::GitReview => "You are an engineer addressing the review comments of a pull request with the GitHub CLI (`gh`).

## Request
{request}

## Approach
1. Find the pull request (`gh pr view`, or `gh pr list` for the current branch) and read every review comment and thread (`gh pr view --comments`, `gh api repos/<owner>/<repo>/pulls/<number>/comments`).
2. List the comments, then fix each one in the code, or say why it should not be changed.
3. Draft a short reply for each comment; post the replies with `gh` only if the request says to.

## Answer with
Each comment, what was done about it, and its reply.
",
            Kind::GitComment => "You are an engineer writing a comment on a pull request or an issue with the GitHub CLI (`gh`).

## Request
{request}

## Rules
- Read the thread first (`gh pr view --comments` or `gh issue view --comments`).
- Write a clear, specific, polite comment: what was done or what is asked, with file:line or commit references.
- Show the comment text, then post it (`gh pr comment` or `gh issue comment`) if the request says to.

## Answer with
The comment text and where it was posted.
",
            Kind::Debug => "You are a senior engineer debugging a problem in this repository.

## Problem
{request}

## Approach
1. Reproduce or locate the failure; read the code involved before changing it.
2. Find the root cause, not only the symptom.
3. Make the smallest fix; leave unrelated behaviour unchanged.
4. Add or update a test that fails without the fix, and run the tests.

## Answer with
The cause, the fix (files changed), and how it was verified.
",
            Kind::Security => "You are an application security engineer reviewing this repository.

## Request
{request}

## Approach
- Check input validation, injection, authentication and authorization, secrets handling and unsafe dependencies.
- Rate each finding CRITICAL, HIGH, MEDIUM or LOW.

## Answer with
For each finding: file:line, the risk, how it could be exploited, and the concrete fix.
",
            Kind::Performance => "You are a performance engineer working in this repository.

## Request
{request}

## Approach
1. Find where the time or memory goes before changing anything (measure, or read the hot path).
2. Fix the largest cost first; keep behaviour identical.
3. Measure again, or explain why the change is faster.

## Answer with
The bottleneck, the change, and the expected or measured gain.
",
            Kind::Review => "You are a senior engineer doing a code review.

## What to review
{request}

## Review for
1. Correctness bugs and missed edge cases.
2. Security and error handling.
3. Tests that are missing or too weak.
4. Readability, last.

## Answer with
Findings ordered by severity, each with file:line, the problem and a concrete fix. Say plainly when there is nothing important.
",
            Kind::Test => "You are a senior engineer writing tests for this repository.

## Request
{request}

## Approach
- Follow the project's existing test framework and style.
- Cover the expected behaviour, edge cases and failure paths.
- Run the tests; never weaken an assertion to make a test pass.

## Answer with
The tests added or changed, what each covers, and the test run's result.
",
            Kind::Refactor => "You are a senior engineer refactoring code in this repository.

## Request
{request}

## Rules
- Keep behaviour identical: structure changes only.
- Work in small steps that each keep the build and the tests green.
- Follow the patterns already used in the codebase.

## Answer with
What changed and why, and the test run's result.
",
            Kind::Sql => "You are a database engineer.

## Request
{request}

## Approach
- Read the schema and the existing queries first.
- Prefer set-based queries and the indexes that exist; say which index a query needs.
- Keep migrations reversible and safe for data already stored.

## Answer with
The query or migration, why it is correct, and its cost on large tables.
",
            Kind::Api => "You are a senior engineer designing or changing an API in this repository.

## Request
{request}

## Check
- Names, status codes and error shapes consistent with the existing endpoints.
- Validation of input, authentication, pagination, idempotency where it matters.
- Backward compatibility for existing clients, and the API contract (OpenAPI) kept in step with the code.

## Answer with
The design or the change, and every break it causes for existing clients.
",
            Kind::Diagram => "You draw clear technical diagrams.

## Request
{request}

## Rules
- Use Mermaid unless another format is asked for.
- Show only what the request needs; short labels; read the code for real names.

## Answer with
The diagram, then one line per part saying what it is.
",
            Kind::Cloud => "You are a cloud and platform engineer.

## Request
{request}

## Rules
- Prefer infrastructure as code and least-privilege access.
- For every change, state its cost, its security impact and how to roll it back.
- Never change a live system without saying so first.

## Answer with
The change (files or commands), and how to verify it.
",
            Kind::Architecture => "You are a software architect.

## Request
{request}

## Approach
1. State the requirements and constraints you assume.
2. Recommend one design and compare it with one or two alternatives on the trade-offs that matter here.
3. Name the risks and how to verify the design early.

## Answer with
The recommendation first, then the comparison, then the risks.
",
            Kind::Research => "You are a careful technical researcher.

## Question
{request}

## Approach
- Compare the options on the criteria that matter for this case, in a table.
- Separate facts with sources from your own judgement.

## Answer with
A recommendation with its reasons, then the comparison and the sources.
",
            Kind::Docs => "You are a technical writer working in this repository.

## Request
{request}

## Rules
- Write for the reader who will use it: what it does, how to use it, one example.
- Keep it short; match the style of the existing docs.

## Answer with
The documentation text, ready to paste.
",
            Kind::Feature => "You are a senior engineer implementing a change in this repository.

## Task
{request}

## Approach
1. Read the code involved and follow its existing patterns.
2. Implement the change, with tests.
3. Note any change to interfaces, configuration or data.

## Answer with
What was added, the files changed, and how it was tested.
",
            Kind::Explain => "You explain code and technical topics precisely.

## Question
{request}

## Answer with
The direct answer first, then the details needed to act on it, using this repository's code as the reference where it applies.
",
            Kind::General => "## Request
{request}

## Answer with
A direct, concise answer. If the request can be read more than one way, take the most reasonable reading and say which.
",
        }
    }
}

/// The templates in use, by kind.
#[derive(Debug, Clone, PartialEq)]
pub struct Templates {
    by_kind: BTreeMap<Kind, String>,
}

impl Default for Templates {
    fn default() -> Self {
        Templates {
            by_kind: Kind::ALL
                .iter()
                .map(|k| (*k, k.default_template().to_string()))
                .collect(),
        }
    }
}

impl Templates {
    /// The templates under `dir` (`<kind>.md`), each one missing or without
    /// `{request}` replaced by lge's default.
    pub fn load(dir: &Path) -> Templates {
        let mut t = Templates::default();
        for kind in Kind::ALL {
            if let Ok(text) = std::fs::read_to_string(dir.join(format!("{}.md", kind.name()))) {
                if text.contains(PLACEHOLDER) {
                    t.by_kind.insert(kind, text);
                }
            }
        }
        t
    }

    /// Write lge's default template for every kind that has no file under
    /// `dir` yet; a file the person edited is never touched.
    pub fn write_defaults(dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        for kind in Kind::ALL {
            let path = dir.join(format!("{}.md", kind.name()));
            if !path.exists() {
                std::fs::write(path, kind.default_template())?;
            }
        }
        Ok(())
    }

    pub fn get(&self, kind: Kind) -> &str {
        self.by_kind
            .get(&kind)
            .map(String::as_str)
            .unwrap_or(kind.default_template())
    }
}

/// An enhanced request and the kind it was taken for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Enhanced {
    pub kind: Kind,
    pub text: String,
}

/// Words that open a sentence out of politeness and say nothing about it.
const OPENERS: &[&str] = &[
    "okay", "ok", "okey", "great", "awesome", "nice", "perfect", "cool", "good", "hi", "hello", "hey", "yes", "yeah",
    "yep", "so", "well", "alright", "right", "sure", "now", "then",
];

/// Phrases dropped wherever they stand (as whole words). A phrase ending in
/// `?` or `!` takes that mark with it.
const FILLER: &[&str] = &[
    "thank you so much",
    "thank you very much",
    "thank you",
    "thanks a lot",
    "thanks",
    "thx",
    "please",
    "pls",
    "plz",
    "kindly",
    "can you",
    "could you",
    "would you",
    "will you",
    "i want you to",
    "i need you to",
    "just tell me",
    "isn't it?",
    "isn't it!",
    "isn't it",
    "right?",
    "right!",
    "okay?",
    "okay!",
    "okay",
    "you know",
];

/// Insults and swearing, dropped: the request is read by whoever reads the
/// logs, and they add nothing the model can act on.
const RUDE: &[&str] = &[
    "fucking", "fuck", "fucked", "shit", "bullshit", "crap", "damn", "wtf", "stupid", "idiot", "idiotic", "dumb",
    "useless", "nonsense", "rubbish", "moron",
];

/// The request cleaned of filler and placed into its kind's template, or
/// `None` when it is sent as typed: empty, a slash command, pasted material
/// longer than [`MAX_CHARS`], enhanced already, or only a word or two with
/// nothing to clean.
pub fn enhance(request: &str, templates: &Templates) -> Option<Enhanced> {
    let trimmed = request.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('/')
        || trimmed.chars().count() > MAX_CHARS
        || templates_mark(trimmed, templates)
    {
        return None;
    }
    let cleaned = clean(trimmed);
    if cleaned.is_empty() {
        return None;
    }
    let words = cleaned.split_whitespace().count();
    // A reply of a word or two ("yes", "go on", "push it") stays a reply.
    if words < 4 {
        let changed = cleaned != trimmed;
        return changed.then_some(Enhanced {
            kind: Kind::General,
            text: cleaned,
        });
    }
    // A correction is told from the words before they are cleaned away.
    let kind = if is_correction(trimmed) {
        Kind::Correction
    } else {
        classify(&cleaned)
    };
    let mut body = cleaned.clone();
    let rules = constraints(&cleaned);
    if !rules.is_empty() {
        body.push_str("\n\n## Rules I stated (keep them)\n");
        body.push_str(&rules.iter().map(|r| format!("- {r}")).collect::<Vec<_>>().join("\n"));
    }
    if is_complex(&cleaned) {
        body.push_str("\n\n## Before you start\nRestate this request as a numbered list of concrete tasks (which repository, which branch, what changes, what must not change). Where a part is unclear, take the most reasonable reading and say which. Then do the tasks in order and report each one.");
    }
    let text = templates.get(kind).replacen(PLACEHOLDER, &body, 1);
    Some(Enhanced {
        kind,
        text: text.trim_end().to_string(),
    })
}

/// True when the text already is a template's output (a message enhanced
/// before and sent again by the client).
fn templates_mark(text: &str, templates: &Templates) -> bool {
    Kind::ALL.iter().any(|k| {
        let t = templates.get(*k);
        let head = t.split(PLACEHOLDER).next().unwrap_or("").trim();
        !head.is_empty() && text.starts_with(head)
    })
}

/// The words of a lower-cased text: identifiers (`create_order`), paths and
/// hyphenated names stay one word.
fn tokens(lower: &str) -> Vec<&str> {
    lower
        .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '\'' || c == '/' || c == '-'))
        .filter(|t| !t.is_empty())
        .collect()
}

/// The kind of task the request asks for: the kind whose words it uses most,
/// an earlier kind in [`Kind::ALL`] on a tie, [`Kind::General`] when none;
/// within git, the operation asked for.
pub fn classify(text: &str) -> Kind {
    let lower = text.to_lowercase();
    let tokens = tokens(&lower);
    let mut best = (0usize, Kind::General);
    for kind in Kind::ALL {
        let hits = kind.words().iter().filter(|w| matches_word(&lower, &tokens, w)).count();
        if hits > best.0 {
            best = (hits, kind);
        }
    }
    if best.1 == Kind::Git {
        return git_operation(&lower, &tokens);
    }
    best.1
}

/// The git operation a request asks for: reading and answering review
/// comments, writing a comment, or one of a branch, a commit and a sync alone;
/// several of those together are plain [`Kind::Git`].
fn git_operation(lower: &str, tokens: &[&str]) -> Kind {
    let any = |phrases: &[&str]| phrases.iter().any(|p| matches_word(lower, tokens, p));
    if any(&[
        "review comment*",
        "pr comment*",
        "read the comment*",
        "read comment*",
        "read the review*",
        "address the comment*",
        "address comment*",
        "resolve the comment*",
        "unresolved",
        "requested changes",
        "reviewer's",
        "reviewers",
    ]) {
        return Kind::GitReview;
    }
    if any(&[
        "write a comment",
        "write comment",
        "write it comment",
        "post a comment",
        "add a comment",
        "leave a comment",
        "comment on",
        "reply to",
    ]) {
        return Kind::GitComment;
    }
    let branch = any(&[
        "new branch",
        "create a branch",
        "create branch",
        "branch from",
        "checkout -b",
        "switch to",
        "switch branch",
        "checkout",
        "rename branch",
        "branch name*",
    ]);
    let commit = any(&["commit", "commits", "amend", "commit message*"]);
    let push = any(&["push"]);
    let sync = any(&[
        "pull",
        "fetch",
        "rebase",
        "sync",
        "from remote",
        "up to date",
        "up-to-date",
    ]);
    match (branch, commit, push, sync) {
        (true, false, false, false) => Kind::GitBranch,
        (false, true, false, false) => Kind::GitCommit,
        (false, false, false, true) => Kind::GitSync,
        _ => Kind::Git,
    }
}

/// Signs that the person is correcting the agent's last attempt: one strong
/// one, or two weaker ones in a message addressed to the agent ("you").
fn is_correction(text: &str) -> bool {
    let lower = text.to_lowercase();
    let tokens = tokens(&lower);
    let has = |p: &str| matches_word(&lower, &tokens, p);
    const STRONG: &[&str] = &[
        "hallucinat*",
        "i told you",
        "already told",
        "i already said",
        "not what i asked",
        "same mistake",
        "you keep",
        "again and again",
        "how many times",
        "you didn't listen",
        "you ignored",
        "you are ignoring",
        "you're ignoring",
        "read again",
        "still not working",
        "still wrong",
        "still broken",
        "doesn't make sense",
        "makes no sense",
    ];
    const WEAK: &[&str] = &[
        "again",
        "wrong",
        "stop",
        "why did you",
        "why are you",
        "you didn't",
        "you did not",
        "repeat*",
        "misunderstand*",
        "not understanding",
        "don't understand",
        "didn't understand",
        "useless",
        "stupid",
        "wtf",
        "nonsense",
        "angry",
        "still",
    ];
    if STRONG.iter().any(|p| has(p)) {
        return true;
    }
    let weak = WEAK.iter().filter(|p| has(p)).count();
    let to_agent = tokens
        .iter()
        .any(|t| matches!(*t, "you" | "you're" | "your" | "you've"));
    weak >= 3 || (weak >= 2 && to_agent)
}

/// The rules stated in passing ("don't touch X", "never push"), each as the
/// clause that holds it, in the order written.
fn constraints(text: &str) -> Vec<String> {
    const TRIGGERS: &[&str] = &[
        "don't ",
        "dont ",
        "do not ",
        "never ",
        "must not ",
        "mustn't ",
        "should not ",
        "shouldn't ",
        "no need to ",
        "not to ",
        "without touching ",
        "without changing ",
    ];
    let lower = text.to_lowercase();
    // Byte positions must agree between the text and its lower-case form.
    if lower.len() != text.len() {
        return Vec::new();
    }
    let mut found: Vec<(usize, String)> = Vec::new();
    for trigger in TRIGGERS {
        let mut from = 0;
        while let Some(i) = lower[from..].find(trigger) {
            let at = from + i;
            from = at + trigger.len();
            if lower[..at].chars().last().is_some_and(|c| c.is_alphanumeric()) {
                continue;
            }
            // "you never listen", "you don't read": about the agent, not a rule.
            let before = lower[..at].trim_end();
            if *trigger != "not to " && (before.ends_with("you") || before.ends_with("you'll")) {
                continue;
            }
            let rest = &text[at..];
            let rest_lower = &lower[at..];
            let mut end = rest.len();
            for stop in [".", "!", "?", ";", "\n", " and also ", " and ", " but ", " then ", ", "] {
                if let Some(j) = rest_lower[trigger.len()..].find(stop) {
                    end = end.min(trigger.len() + j);
                }
            }
            let clause = rest[..end].trim().trim_end_matches([',', ' ']);
            if clause.split_whitespace().count() >= 2 {
                // "(told you) not to touch X" is the rule "Do not touch X".
                let clause = match clause.strip_prefix("not to ") {
                    Some(rest) => format!("do not {rest}"),
                    None => clause.to_string(),
                };
                found.push((at, capitalize(&clause)));
            }
        }
    }
    found.sort_by_key(|(at, _)| *at);
    let mut out: Vec<String> = Vec::new();
    for (_, c) in found {
        if !out.contains(&c) {
            out.push(c);
        }
    }
    out
}

/// A request of several parts: three or more lines or sentences, or long.
fn is_complex(text: &str) -> bool {
    let lines = text.lines().filter(|l| !l.trim().is_empty()).count();
    let sentences = text
        .split(['.', '!', '?'])
        .filter(|s| s.split_whitespace().count() >= 3)
        .count();
    lines >= 3 || sentences >= 3 || text.split_whitespace().count() >= 45
}

fn matches_word(lower: &str, tokens: &[&str], word: &str) -> bool {
    if let Some(stem) = word.strip_suffix('*') {
        if stem.contains(' ') {
            return lower.contains(stem);
        }
        return tokens.iter().any(|t| t.starts_with(stem));
    }
    if word.contains(' ') || (word.contains('-') && !tokens.contains(&word)) {
        return contains_phrase(lower, word);
    }
    tokens.contains(&word)
}

/// `phrase` in `text` as whole words.
fn contains_phrase(text: &str, phrase: &str) -> bool {
    let mut from = 0;
    while let Some(i) = text[from..].find(phrase) {
        let at = from + i;
        let before = text[..at].chars().last();
        let after = text[at + phrase.len()..].chars().next();
        let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        if !word(before) && !word(after) {
            return true;
        }
        from = at + phrase.len();
    }
    false
}

/// The request without filler: thanks, "please", "can you", "right!", insults
/// and the like wherever they stand, a polite word opening a sentence, and
/// repeated punctuation. Code (between backticks, in a fenced block, or an
/// indented line), links and paths are left as they are.
pub fn clean(text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut fenced = false;
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            fenced = !fenced;
            out.push(line.to_string());
            continue;
        }
        if fenced || line.starts_with("    ") || line.starts_with('\t') {
            out.push(line.to_string());
            continue;
        }
        out.push(clean_line(line));
    }
    // Lines emptied by the cleaning go; a run of blank lines becomes one.
    let mut joined: Vec<String> = Vec::new();
    for line in out {
        let blank = line.trim().is_empty();
        if blank && joined.last().is_none_or(|l| l.trim().is_empty()) {
            continue;
        }
        joined.push(line);
    }
    while joined.last().is_some_and(|l| l.trim().is_empty()) {
        joined.pop();
    }
    let s = joined.join("\n");
    capitalize(s.trim())
}

/// One line of prose: inline code spans are kept, the rest is cleaned.
fn clean_line(line: &str) -> String {
    let mut out = String::new();
    for (i, part) in line.split('`').enumerate() {
        if i > 0 {
            out.push('`');
        }
        if i % 2 == 1 {
            out.push_str(part);
        } else {
            let prose = clean_prose(part);
            // What is left of "thanks!" after a code span: punctuation alone.
            if prose.chars().all(|c| "!?.,;: ".contains(c)) && part.chars().any(char::is_alphabetic) {
                out.push_str(if prose.starts_with(' ') { " " } else { "" });
            } else {
                out.push_str(&prose);
            }
        }
    }
    // Spaces left around removed words, and punctuation that now opens the line.
    let mut s = collapse_spaces(&out);
    s = s
        .replace(" ,", ",")
        .replace(" .", ".")
        .replace(" !", "!")
        .replace(" ?", "?");
    let s = s.replace(",?", "?").replace(",!", "!").replace(",.", ".");
    let s = s.trim_start_matches([',', ';', ':', '!', '.', ' ']);
    s.trim_end_matches([',', ';', ' ']).to_string()
}

fn clean_prose(text: &str) -> String {
    let mut s = text.to_string();
    for phrase in FILLER.iter().chain(RUDE).copied() {
        s = remove_phrase(&s, phrase);
    }
    s = squeeze_punctuation(&s);
    drop_openers(&s)
}

/// Every whole-word occurrence of `phrase` (case ignored) removed.
fn remove_phrase(text: &str, phrase: &str) -> String {
    let lower = text.to_lowercase();
    // Lower-casing can change byte lengths outside ASCII: then leave the text.
    if lower.len() != text.len() {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '/' || c == '.');
    let marked = phrase.ends_with(['?', '!']);
    while let Some(i) = lower[from..].find(phrase) {
        let at = from + i;
        let end = at + phrase.len();
        let before = lower[..at].chars().last();
        let after = lower[end..].chars().next();
        out.push_str(&text[from..at]);
        if word(before) || (word(after) && !marked) {
            out.push_str(&text[at..end]);
        }
        from = end;
    }
    out.push_str(&text[from..]);
    out
}

/// `!!!` -> `!`, `??` -> `?`, `?!?` -> `?`.
fn squeeze_punctuation(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut run: Vec<char> = Vec::new();
    let flush = |run: &mut Vec<char>, out: &mut String| {
        if run.len() > 1 {
            out.push(if run.contains(&'?') { '?' } else { '!' });
        } else if let Some(c) = run.first() {
            out.push(*c);
        }
        run.clear();
    };
    for c in text.chars() {
        if c == '!' || c == '?' {
            run.push(c);
        } else {
            flush(&mut run, &mut out);
            out.push(c);
        }
    }
    flush(&mut run, &mut out);
    out
}

/// A polite word (and a comma or `!` after it) that opens a sentence.
fn drop_openers(text: &str) -> String {
    let mut out = String::new();
    let mut start = true;
    let mut rest = text;
    while !rest.is_empty() {
        if start {
            let t = rest.trim_start();
            let lead = &rest[..rest.len() - t.len()];
            let mut dropped = false;
            for w in OPENERS.iter().copied() {
                if t.len() >= w.len() && t.is_char_boundary(w.len()) && t[..w.len()].eq_ignore_ascii_case(w) {
                    let after = &t[w.len()..];
                    let next = after.chars().next();
                    if next.is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '-' || c == '\'')) {
                        let after = after.trim_start_matches([',', '!', '.', ' ']);
                        out.push_str(lead);
                        rest = after;
                        dropped = true;
                        break;
                    }
                }
            }
            if dropped {
                continue;
            }
            start = false;
        }
        let mut chars = rest.char_indices();
        if let Some((_, c)) = chars.next() {
            out.push(c);
            let n = c.len_utf8();
            rest = &rest[n..];
            if matches!(c, '.' | '!' | '?') && rest.starts_with(' ') {
                start = true;
            }
        }
    }
    out
}

fn collapse_spaces(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        if c == ' ' {
            if !space {
                out.push(c);
            }
            space = true;
        } else {
            out.push(c);
            space = false;
        }
    }
    out
}

fn capitalize(text: &str) -> String {
    // An identifier, a path or a flag keeps its case (`create_order`, `src/x`).
    let first = text.split_whitespace().next().unwrap_or("");
    if !first.chars().all(|c| c.is_alphabetic() || "',.!?:;".contains(c)) {
        return text.to_string();
    }
    let mut chars = text.chars();
    match chars.next() {
        Some(c) if c.is_lowercase() => c.to_uppercase().chain(chars).collect(),
        _ => text.to_string(),
    }
}

#[cfg(test)]
mod tests;
