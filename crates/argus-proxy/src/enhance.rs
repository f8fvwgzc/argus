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
//! goes; Argus writes its defaults there once and reads whatever the person
//! made of them since.
//!
//! An enhanced message is decided once, when it is new, and sent with the
//! same bytes on every later request of its conversation (the session ledger
//! keeps it), so the prompt cache is never broken by a template edited later.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

mod templates;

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
    Azure,
    Kubernetes,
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
    Issues,
    Feature,
    Explain,
    General,
    /// A template of the person's own, from `<prompts>/custom/<name>.md`.
    Custom,
}

impl Kind {
    pub const ALL: [Kind; 26] = [
        Kind::Correction,
        Kind::Git,
        Kind::GitBranch,
        Kind::GitCommit,
        Kind::GitSync,
        Kind::GitReview,
        Kind::GitComment,
        Kind::Azure,
        Kind::Kubernetes,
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
        Kind::Issues,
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
            Kind::Azure => "azure",
            Kind::Kubernetes => "kubernetes",
            Kind::Issues => "issues",
            Kind::Custom => "custom",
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
                "docker",
                "dockerfile",
                "terraform",
                "deploy*",
                "ci/cd",
                "pipeline",
                "github actions",
                "infra*",
                "cloud",
                "cloudformation",
                "pulumi",
            ],
            Kind::Azure => &[
                "azure",
                "az",
                "aks",
                "application gateway",
                "app gateway",
                "appgw",
                "waf",
                "redis",
                "azure cache",
                "key vault",
                "keyvault",
                "managed identity",
                "acr",
                "front door",
                "nsg",
                "vnet",
                "private endpoint*",
                "entra",
                "bicep",
                "arm template",
                "resource group",
                "app service",
                "cosmos*",
                "service bus",
                "event hub*",
                "log analytics",
                "azure monitor",
                "storage account",
            ],
            Kind::Kubernetes => &[
                "kubectl",
                "kubernetes",
                "k8s",
                "helm",
                "pod",
                "pods",
                "deployment",
                "deployments",
                "crashloop*",
                "ingress",
                "namespace",
                "namespaces",
                "configmap",
                "configmaps",
                "statefulset",
                "daemonset",
                "hpa",
                "rollout",
                "manifest",
                "manifests",
                "kustomize",
                "imagepullbackoff",
                "oomkilled",
                "cluster",
                "service account",
                "replicaset",
            ],
            Kind::Issues => &[
                "linear",
                "jira",
                "issues",
                "ticket",
                "tickets",
                "estimate",
                "estimates",
                "estimation",
                "story point*",
                "backlog",
                "sprint",
                "epic",
                "epics",
                "roadmap",
                "milestone",
                "milestones",
                "acceptance criteria",
                "user story",
                "user stories",
                "break down",
                "breakdown",
                "linear issue",
                "jira issue",
                "create an issue",
                "create issue",
                "new issue",
                "open an issue",
                "github issue",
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
            | Kind::Custom
            | Kind::GitBranch
            | Kind::GitCommit
            | Kind::GitSync
            | Kind::GitReview
            | Kind::GitComment
            | Kind::General => &[],
        }
    }

    /// The template Argus writes when none is there.
    pub fn default_template(self) -> &'static str {
        templates::full(self)
    }

    /// The kind in words, for the short form.
    pub fn label(self) -> String {
        self.name().replace('_', " ")
    }
}

/// The templates in use, by kind.
#[derive(Debug, Clone, PartialEq)]
pub struct Templates {
    by_kind: BTreeMap<Kind, String>,
    /// The person's own templates, by file name.
    custom: Vec<CustomTemplate>,
}

/// A template of the person's own: `<prompts>/custom/<name>.md`, whose first
/// line names the words that choose it (`keywords: a, b, c`) and whose rest
/// is the template, with `{request}` where the request goes.
#[derive(Debug, Clone, PartialEq)]
pub struct CustomTemplate {
    pub name: String,
    pub keywords: Vec<String>,
    pub text: String,
}

/// Where the person's own templates live, under the prompts folder.
pub const CUSTOM_DIR: &str = "custom";

/// What Argus writes once into [`CUSTOM_DIR`] to show how a template of one's
/// own is made (its extension keeps it from being read as one).
const CUSTOM_EXAMPLE: &str = "keywords: billing, invoice, stripe
You are a senior engineer who knows this product's billing service.

## Request
{request}

## Context
- Describe the parts of your system this kind of request touches: services, folders, conventions.

## Output format
- What you expect back, with fixed headings.

## Principles
- The rules you always want kept.
";

impl Default for Templates {
    fn default() -> Self {
        Templates {
            by_kind: Kind::ALL
                .iter()
                .map(|k| (*k, k.default_template().to_string()))
                .collect(),
            custom: Vec::new(),
        }
    }
}

impl Templates {
    /// The templates under `dir` (`<kind>.md`), each one missing or without
    /// `{request}` replaced by Argus's default.
    pub fn load(dir: &Path) -> Templates {
        let mut t = Templates::default();
        for kind in Kind::ALL {
            if let Ok(text) = std::fs::read_to_string(dir.join(format!("{}.md", kind.name()))) {
                if text.contains(PLACEHOLDER) {
                    t.by_kind.insert(kind, text);
                }
            }
        }
        let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(dir.join(CUSTOM_DIR))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "md"))
            .collect();
        files.sort();
        for path in files {
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let (first, rest) = text.split_once('\n').unwrap_or((text.as_str(), ""));
            let Some(words) = first
                .trim()
                .strip_prefix("keywords:")
                .or_else(|| first.trim().strip_prefix("Keywords:"))
            else {
                continue;
            };
            let keywords: Vec<String> = words
                .split(',')
                .map(|w| w.trim().to_lowercase())
                .filter(|w| !w.is_empty())
                .collect();
            if keywords.is_empty() || !rest.contains(PLACEHOLDER) {
                continue;
            }
            let name = path
                .file_stem()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            t.custom.push(CustomTemplate {
                name,
                keywords,
                text: rest.trim_start_matches('\n').to_string(),
            });
        }
        t
    }

    /// The person's own templates.
    pub fn custom(&self) -> &[CustomTemplate] {
        &self.custom
    }

    /// Write Argus's default template for every kind that has no file under
    /// `dir` yet, or whose file still holds a default Argus wrote before (it
    /// is upgraded); a file the person edited is never touched. The hashes
    /// of the defaults written are kept in `<dir>/.argus-defaults` (read from
    /// `<dir>/.lge-defaults` when only that exists, which is then removed).
    pub fn write_defaults(dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir.join(CUSTOM_DIR))?;
        let example = dir.join(CUSTOM_DIR).join("example.md.example");
        if !example.exists() {
            std::fs::write(example, CUSTOM_EXAMPLE)?;
        }
        let record_path = dir.join(DEFAULTS_RECORD);
        let legacy_path = dir.join(LEGACY_DEFAULTS_RECORD);
        let read_from = if record_path.exists() {
            &record_path
        } else {
            &legacy_path
        };
        let mut record: BTreeMap<String, u64> = std::fs::read_to_string(read_from)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let (k, h) = l.split_once(' ')?;
                Some((k.to_string(), u64::from_str_radix(h.trim(), 16).ok()?))
            })
            .collect();
        for kind in Kind::ALL {
            let path = dir.join(format!("{}.md", kind.name()));
            let new = kind.default_template();
            let write = match std::fs::read_to_string(&path) {
                Err(_) => true,
                Ok(text) if text == new => false,
                Ok(text) => {
                    let h = fnv(&text);
                    record.get(kind.name()) == Some(&h) || PREVIOUS_DEFAULTS.contains(&h)
                }
            };
            if write {
                std::fs::write(&path, new)?;
            }
            if std::fs::read_to_string(&path).is_ok_and(|t| t == new) {
                record.insert(kind.name().to_string(), fnv(new));
            }
        }
        let text: String = record.iter().map(|(k, h)| format!("{k} {h:016x}\n")).collect();
        std::fs::write(&record_path, text)?;
        if legacy_path.exists() {
            let _ = std::fs::remove_file(&legacy_path);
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

/// Where the hashes of the defaults Argus wrote are kept.
pub const DEFAULTS_RECORD: &str = ".argus-defaults";
/// The same record as written before the rename.
pub const LEGACY_DEFAULTS_RECORD: &str = ".lge-defaults";

/// FNV-1a hashes of the default templates of earlier versions (0.0.14), so a
/// file that still holds one is upgraded.
const PREVIOUS_DEFAULTS: &[u64] = &[
    0x0eef5b636826bb8a,
    0x854a4eae61acee1f,
    0xd48985e288562ebd,
    0xbd06c34f4ead3154,
    0x950a0d5228f1b3b7,
    0x3fee9b4597383222,
    0xdd61618a9a1ebacd,
    0x5f34c4a6bec1ec97,
    0x67980fa22a6d0cbf,
    0x703cc11de8381931,
    0x47c66d2074af7274,
    0x11e3eb42e343614a,
    0x3ce9e53e07a8af44,
    0x7894e2d8e6f3c503,
    0xf2bd53290ee95d21,
    0xb63bdf492205c091,
    0x84048fb2c473ee11,
    0xebd4588ebef113ce,
    0x103e611dd4d0e93b,
    0x0d9fa3c5850f4b5e,
    0xf231e0206f3efba0,
    0x5f14fae7e39f9cf6,
    0xc6ebefe1ac09a810,
];

fn fnv(text: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// An enhanced request and the kind it was taken for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Enhanced {
    pub kind: Kind,
    /// The template's name: the kind's, or a template of one's own.
    pub label: String,
    pub text: String,
    /// Sent in the short form: the conversation already has this kind's
    /// full template.
    pub short: bool,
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
/// longer than [`MAX_CHARS`], enhanced already, the instructions of a board
/// run, or only a word or two with nothing to clean.
pub fn enhance(request: &str, templates: &Templates) -> Option<Enhanced> {
    enhance_in(request, templates, &BTreeSet::new())
}

/// [`enhance`] in a conversation that already received the full template of
/// the kinds in `sent` (by name): a request of such a kind gets the short
/// form, the role and the request with a pointer to the method and format
/// given before.
pub fn enhance_in(request: &str, templates: &Templates, sent: &BTreeSet<String>) -> Option<Enhanced> {
    let trimmed = request.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('/')
        || trimmed.chars().count() > MAX_CHARS
        || templates_mark(trimmed, templates)
        || argus_board::is_board_prompt(trimmed)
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
            label: Kind::General.name().to_string(),
            text: cleaned,
            short: false,
        });
    }
    // A correction is told from the words before they are cleaned away.
    // A template of one's own wins over a built-in kind its words match as
    // well or better.
    let (kind, label, full) = if is_correction(trimmed) {
        let k = Kind::Correction;
        (k, k.name().to_string(), templates.get(k).to_string())
    } else {
        let (k, hits) = classify_scored(&cleaned);
        match best_custom(&cleaned, templates).filter(|(_, h)| *h >= hits.max(1)) {
            Some((c, _)) => (Kind::Custom, c.name.clone(), c.text.clone()),
            None => (k, k.name().to_string(), templates.get(k).to_string()),
        }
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
    let short = kind != Kind::General && sent.contains(&label);
    let text = if short {
        short_form(&full, &label, &body)
    } else {
        full.replacen(PLACEHOLDER, &body, 1)
    };
    Some(Enhanced {
        kind,
        label,
        text: text.trim_end().to_string(),
        short,
    })
}

/// A template's role paragraph (what comes before its first `## ` heading,
/// when the request is not in it), the request, and a pointer to the method
/// and format the conversation already has.
fn short_form(full: &str, label: &str, body: &str) -> String {
    let role = full
        .split("\n## ")
        .next()
        .filter(|r| !r.contains(PLACEHOLDER) && !r.trim_start().starts_with("## "))
        .map(str::trim)
        .unwrap_or("");
    let lead = if role.is_empty() {
        String::new()
    } else {
        format!("{role}\n\n")
    };
    format!(
        "{lead}## Request\n{body}\n\nUse the same method, output format and principles as the earlier {} request in this conversation.",
        label.replace('_', " ")
    )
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

/// The kind of task the request asks for: the kind whose words it uses most
/// (the word it opens with counted twice), an earlier kind in [`Kind::ALL`]
/// on a tie, [`Kind::General`] when none;
/// within git, the operation asked for.
pub fn classify(text: &str) -> Kind {
    classify_scored(text).0
}

/// The person's own template whose keywords the request uses most, and how
/// many it uses.
fn best_custom<'a>(text: &str, templates: &'a Templates) -> Option<(&'a CustomTemplate, usize)> {
    let lower = text.to_lowercase();
    let tokens = tokens(&lower);
    templates
        .custom
        .iter()
        .map(|c| {
            let hits = c.keywords.iter().filter(|w| matches_word(&lower, &tokens, w)).count();
            (c, hits)
        })
        .filter(|(_, h)| *h > 0)
        .fold(None, |best: Option<(&CustomTemplate, usize)>, (c, h)| match best {
            Some((_, b)) if b >= h => best,
            _ => Some((c, h)),
        })
}

/// [`classify`], with how many of the kind's words the request uses.
fn classify_scored(text: &str) -> (Kind, usize) {
    let lower = text.to_lowercase();
    let tokens = tokens(&lower);
    // The verb a request opens with names the task: it counts double.
    let lead = tokens.first().copied().unwrap_or("");
    let mut best = (0usize, Kind::General);
    for kind in Kind::ALL {
        let words = kind.words();
        let hits = words.iter().filter(|w| matches_word(&lower, &tokens, w)).count()
            + usize::from(!lead.is_empty() && words.contains(&lead));
        if hits > best.0 {
            best = (hits, kind);
        }
    }
    if best.1 == Kind::Git {
        return (git_operation(&lower, &tokens), best.0);
    }
    (best.1, best.0)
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
