//! The prompt enhancer: the kind of task of a message the user typed is told
//! from its words (a bug, a review, a refactor, tests, a branch, a commit, a
//! correction of the agent's last attempt...), and it is placed into that
//! kind's template before it is sent: a role line, the request, the rules the
//! user stated in passing, how to go about it, and what to answer with. A
//! request of several parts also asks the model to restate it as a numbered
//! list of tasks before it starts. The request itself stays as it was typed; a
//! message of one line only loses its politeness and swearing ([`words`]).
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

use crate::is_own_prompt;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

mod templates;
mod words;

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
                "open a pull request",
                "create a pull request",
                "open a pr",
                "create a pr",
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

    /// Whether its template tells the agent to change something.
    fn orders_a_change(self) -> bool {
        !matches!(
            self,
            Kind::Correction
                | Kind::Custom
                | Kind::Security
                | Kind::Review
                | Kind::Architecture
                | Kind::Research
                | Kind::Explain
                | Kind::General
        )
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

    /// Whether `sent` is a request in the full template that goes by `label`, as it is today.
    pub(crate) fn is_full(&self, label: &str, sent: &str) -> bool {
        let own = self.custom.iter().filter(|own| own.name == label);
        let kinds = Kind::ALL.iter().filter(|kind| kind.name() == label);
        let mut full = own
            .map(|own| own.text.as_str())
            .chain(kinds.map(|kind| self.get(*kind)));
        full.any(|full| {
            let around = full.split_once(PLACEHOLDER);
            around.is_some_and(|(before, behind)| sent.starts_with(before) && sent.ends_with(behind.trim_end()))
        })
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

/// The request placed into its kind's template, or `None` when it is sent as
/// typed: empty or only polite, a slash command, pasted material longer than
/// [`MAX_CHARS`] or with a code block that is never closed, enhanced already,
/// the instructions of a run that Argus started, or a reply of a word or two ("yes", "okay
/// go on", "push it please").
pub fn enhance(request: &str, templates: &Templates) -> Option<Enhanced> {
    enhance_in(request, templates, &BTreeSet::new())
}

/// Whether something can stand behind `request`: not behind a command of Codex's, a prompt that
/// Argus wrote, or a block of code that was left open.
pub(crate) fn can_follow(request: &str) -> bool {
    !(request.is_empty() || request.starts_with('/') || is_own_prompt(request) || words::leaves_a_block_open(request))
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
        || is_own_prompt(trimmed)
        || words::leaves_a_block_open(trimmed)
    {
        return None;
    }
    let cleaned = words::clean(request);
    if words::asked_words(&cleaned).take(4).count() < 4 {
        return None;
    }
    // A correction is told from the words before they are cleaned away.
    // A template of one's own wins over a built-in kind its words match as
    // well or better.
    let (kind, label, full) = if is_correction(trimmed, words::only_asks(&cleaned)) {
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
    let rules = words::rules(&cleaned);
    if !rules.is_empty() {
        body.push_str("\n\n## Rules I stated (keep them)\n");
        body.push_str(&rules.iter().map(|r| format!("- {r}")).collect::<Vec<_>>().join("\n"));
    }
    if words::has_parts(&cleaned) && !words::only_asks(&cleaned) {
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
/// within git, the operation asked for. A question never gets a kind whose
/// template orders a change.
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
    // What is asked about says less about the question than its own words.
    let (whole, asks) = (text, words::only_asks(text));
    let text = if asks { words::first_paragraph(text) } else { text };
    let lower = text.to_lowercase();
    let tokens = tokens(&lower);
    // The verb a request opens with names the task: it counts double.
    let lead = words::asked_words(&lower).next().unwrap_or("");
    let lead = self::tokens(lead).first().copied().unwrap_or("");
    let hits = |lower: &str, tokens: &[&str], kind: Kind| {
        let words = kind.words();
        words.iter().filter(|w| matches_word(lower, tokens, w)).count()
            + usize::from(!lead.is_empty() && words.contains(&lead))
    };
    // A commit or a push that nobody asked for is not easily undone.
    let wanted = words::wanted(&lower);
    let wanted_tokens = self::tokens(&wanted);
    let commits = !asks && words::asks_for_a_commit(&lower);
    if commits && !words::orders_work(&lower) {
        // "The fix for the failing test works, commit it" is about the commit alone.
        let hits = hits(&wanted, &wanted_tokens, Kind::Git);
        return (git_operation(&wanted, &wanted_tokens), hits);
    }
    let mut best = (0usize, Kind::General);
    for kind in Kind::ALL {
        let hits = match kind {
            Kind::Git if !(is_about_git(&wanted, &wanted_tokens, lead) || commits && lead == "commit") => 0,
            Kind::Git => hits(&wanted, &wanted_tokens, kind),
            _ => hits(&lower, &tokens, kind),
        };
        if hits > best.0 {
            best = (hits, kind);
        }
    }
    if asks && words::has_an_order_below(whole) {
        // It may be more than a question.
        return (Kind::General, best.0);
    }
    if asks && best.1.orders_a_change() {
        let explain = hits(&lower, &tokens, Kind::Explain) > 0;
        return (if explain { Kind::Explain } else { Kind::General }, best.0);
    }
    if best.1 == Kind::Git {
        return (git_operation(&wanted, &wanted_tokens), best.0);
    }
    (best.1, best.0)
}

/// Whether the words of git in a request are about git. One of them alone is as often about
/// something else: "the main branch of the river", "the checkout page", "pull to refresh".
fn is_about_git(wanted: &str, tokens: &[&str], lead: &str) -> bool {
    /// These say it by themselves.
    const SURE: &[&str] = &[
        "commit message*",
        "new branch",
        "create a branch",
        "create branch",
        "checkout -b",
        "review comment*",
        "pr comment*",
        "open a pull request",
        "create a pull request",
        "open a pr",
        "create a pr",
    ];
    /// And one of these beside another word of git.
    const OF_GIT: &[&str] = &[
        "git",
        "gh",
        "commit",
        "commits",
        "rebase",
        "cherry-pick",
        "stash",
        "squash",
        "amend",
        "branch",
        "branches",
    ];
    let has = |word: &&&str| matches_word(wanted, tokens, word);
    SURE.iter().any(|word| has(&word))
        || matches!(lead, "rebase" | "cherry-pick") && tokens.contains(&lead)
        || OF_GIT.iter().any(|word| has(&word)) && Kind::Git.words().iter().filter(has).count() > 1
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
    let sync = any(&["fetch", "rebase", "sync", "from remote", "up to date", "up-to-date"])
        || any(&["pull"]) && !any(&["pull request", "pull requests"]);
    match (branch, commit, push, sync) {
        (true, false, false, false) => Kind::GitBranch,
        (false, true, false, false) => Kind::GitCommit,
        (false, false, false, true) => Kind::GitSync,
        _ => Kind::Git,
    }
}

/// Signs that the person is correcting the agent's last attempt: one strong
/// one, or two weaker ones in a message addressed to the agent ("you"). `asks`: it is a
/// question, which corrects nothing unless it is about what the agent did ("is the login still
/// broken?", "how many times does it retry?").
fn is_correction(text: &str, asks: bool) -> bool {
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
    let to_agent = tokens
        .iter()
        .any(|t| matches!(*t, "you" | "you're" | "your" | "you've"));
    if asks {
        // "Can you explain what is wrong, I don't understand it" only asks politely.
        let polite = ["can you", "could you", "would you", "will you"].iter().any(|p| has(p));
        let complains = to_agent && !polite || has("how many times do i") || has("how many times must i");
        if !complains {
            return false;
        }
    }
    if STRONG.iter().any(|p| has(p)) {
        return true;
    }
    let weak = WEAK.iter().filter(|p| has(p)).count();
    weak >= 3 || (weak >= 2 && to_agent)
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

#[cfg(test)]
mod tests;
