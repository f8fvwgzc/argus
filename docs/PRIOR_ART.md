# Prior art: what Argus takes from other open-source projects

Studied from shallow clones kept outside this repository (`../references/`): the four
context and memory projects below on 2026-11-15, Headroom and RTK for the proxy, and
Caveman and Token Optimizer (with RTK again) for v0.0.2 on 2026-11-16. On 2026-11-22
hindsight was read again for the memory techniques listed in the dated sections at the
end, and one idea (inject nothing when the evidence is weak) is credited to memorilla
(Apache-2.0), which is not among those clones and was taken as an outcome only. No code
was copied from any of them; the mechanisms below are reimplemented in Rust, in Argus's own
code and words, on LadybugDB. None of the first four can be used as a dependency: they
need a Python runtime, PostgreSQL or another storage engine, which the project rules
exclude.

| Project | Licence | What it is | Fit for Argus |
|---|---|---|---|
| [graphify](https://github.com/Graphify-Labs/graphify) | Apache-2.0 | Folder of code and documents -> knowledge graph that coding assistants query before reading files | Closest to the goal: a context graph for a coding agent |
| [hindsight](https://github.com/vectorize-io/hindsight) | MIT | Agent long-term memory: retain, recall, reflect, on PostgreSQL + pgvector | Best memory design; has a subset that needs no LLM |
| [graphiti](https://github.com/getzep/graphiti) | Apache-2.0 | Temporal knowledge graph for agent memory | Best model of facts that change; ingestion needs 2+ LLM calls per item |
| [omnigraph](https://github.com/modernrelay/omnigraph) | MIT | Typed graph database on Lance with branches and merges | A database, not a context builder; strong engineering practices |

## Which one is the best context graph

graphify, for this goal. It is the only one built to answer a coding agent's question
from a graph of the code instead of from the files, and it ships the Codex integration
(an `AGENTS.md` rule) that makes the agent ask the graph first.

Its limits, which Argus must not repeat:

- An answer carries names and line numbers only, so the agent still opens the files.
  Argus answers with signatures, doc lines and bodies under a token budget.
- Seeds are lexical only. Argus adds identifier splitting, exact and prefix matches, graph
  expansion and (optionally) vectors, fused by rank.
- A call with several candidate targets is resolved by path proximity or dropped. Argus
  stores it as `unresolved` and never picks.
- "71.5x fewer tokens" divides the size of the corpus by the size of the answer. It does
  not measure what an agent spends. Argus measures Codex's own token counts per task.
- One JSON file loaded whole into memory. Argus keeps the graph in LadybugDB.

## Mechanisms adopted

### Code context graph

| Mechanism | From | In Argus |
|---|---|---|
| Seed-first answer under a budget; seeds are never cut; a truncated answer says which budget returns everything | graphify | `argus-retrieve` pack and every MCP tool |
| At most 3 seeds within 20% of the best score, one per name; tests and docs weighted 0.3 unless the task names them | graphify | `argus-retrieve::seeds` |
| Hub cut-off: a non-seed node with degree >= max(50, 99th percentile) is shown but not expanded | graphify | `argus-retrieve::expand` |
| Communities, cohesion, most-connected symbols, an orientation report the agent can read once | graphify | `argus-retrieve::report`, stored as pages |
| Rationale comments (`NOTE:`, `WHY:`, `HACK:`, `TODO:`) kept with the symbol | graphify | `rationale` facts, shown in packs |
| `AGENTS.md` rule: ask the graph before the first grep or file read; read only located lines; repeat the rule in sub-agent prompts | graphify | `argus init` |
| Rank fusion `score = sum of 1 / (60 + rank)` over several ranked lists, ties broken by id | hindsight, omnigraph | `argus-retrieve::fusion` |
| Graph expansion as one more ranked list; proximity to the seeds raises a hit | graphiti | personalized PageRank from the seeds |
| Drop near-duplicate snippets before they cost tokens (maximal marginal relevance) | graphiti | `argus-retrieve::fusion::mmr` |
| Results bounded by a byte or token cap, with a "narrow it" notice instead of silent truncation | omnigraph | MCP layer |
| A checked-in table of tokens per tool per scenario; a change fails the tests | omnigraph | `argus-bench` golden file |
| Tool instructions compiled into the binary and pinned to the tool list by a test | omnigraph | `argus-mcp` |

### Long-term memory

| Mechanism | From | In Argus |
|---|---|---|
| Memory units of kinds world, experience, decision, convention, observation, with tags and links to the code entities they mention | hindsight | `Memory` nodes, `MENTIONS` edges to Symbol, File, Service |
| Facts written by the agent itself; no extraction model in the loop | hindsight ("chunks" mode) | `retain` |
| Supersede, never delete: `valid_at`, `invalid_at`, `expired_at`; a new fact with the same key closes the old one; reads skip expired facts | graphiti | `argus-memory::retain` |
| Dedup ladder: normalized exact match, entropy gate, character-3-gram Jaccard >= 0.9 (exact, no MinHash); a repeat raises the proof count | graphiti, hindsight | `argus-memory::dedup` |
| Guard before the ladder: facts that differ in a number, an identifier (with its case) or a negation are different facts, whatever the similarity (2026-11-22) | hindsight (the principle; its check is a model call, Argus's is a word list) | `argus-memory::dedup::guard_agrees` |
| Recall in parallel arms: keyword, entity overlap, recent, optional vector; fused by rank | hindsight | `argus-memory::recall` |
| Entity arm ordered by `shared / sqrt(links)`, so a fact about few things beats one about many (2026-11-22; before, by shared nodes alone, newest first) | hindsight (inverse square root of a node's degree) | `argus-memory::recall::damped` |
| Recency re-ranks a fact another arm found and never admits one: injected packs withhold a fact only the recent arm returned (2026-11-22) | hindsight (recency is a multiplier), memorilla (outcome only: inject nothing on weak evidence) | `argus-memory::recall`, `RecallOptions::admit_recent_only`, `Recall::recency_only` |
| A commit that changes more than 200 files is stored without links and tagged `mass-commit`; a fact with more than 200 links is never returned by the keyword, entity or vector arm (2026-11-22) | Argus's own | `argus-memory::history`, `argus-memory::recall` (`MASS_FILES`, `MASS_LINKS`) |
| Boosts: recency `clamp(1 - days/365, 0.1, 1)` and proof count, each a few percent | hindsight | `argus-memory::recall` |
| Token packing in rank order: an oversized fact is skipped and packing continues; the top fact is always returned | hindsight | shared budget code |
| After the best match, up to half of the room goes to facts, decisions and conventions, before commits and other work that was done (2026-12-27) | Argus's own | `argus-memory::recall` (`packed`) |
| Added to a request without being asked for: the commits that it names, and at most two others, which changed a file that it names (or, when it names nothing, one that the search found) or share two telling words with it (2026-12-27) | Argus's own | `argus-memory::unasked` |
| Pages: markdown views over tagged facts with a watermark; rebuilt only when a newer in-scope fact exists | hindsight | `Page` nodes, exported to `.argus/pages/*.md` |
| Routing by tag: component, concept, convention, decision, feature-work | hindsight | seeded pages |
| Search-first injection: return ranked 280-character snippets, never a list of titles | hindsight | `recall` and `search_pages` tools |

### The proxy

Studied later, for `argus serve` (see `docs/PROXY.md`): [headroom](https://github.com/chopratejas/headroom)
(Apache-2.0), a context-optimizing proxy, and [rtk](https://github.com/rtk-ai/rtk), a
command-output condenser (Apache-2.0 at the root; its `engine` and `proxy` directories
are BUSL-1.1, so only ideas were taken). The request format was checked against the
[Codex](https://github.com/openai/codex) source (Apache-2.0).

| Mechanism | From | In Argus |
|---|---|---|
| Decide each rewrite once and replay the same bytes on later turns, so the provider's prefix cache keeps hitting | headroom | `argus-proxy::session` |
| Forward a body that was not changed as the exact bytes that came; relay the response stream as bytes and parse it only for usage | headroom | `argus-proxy::server` |
| Point a repeated output to its first copy | headroom | `argus-proxy::responses` |
| Leave file reads alone by default; outlining a read is opt-in | headroom, rtk | the `skeleton` rule: off in v0.0.1, measured in `shadow` (never sent) from v0.0.2 until you switch it on |
| Test, lint and type-check runs reduced to failures and summary | rtk, headroom | `argus-filter` through the proxy |
| Never send a result that is not smaller; never summarise an unknown format | rtk (`never_worse`), headroom | `argus-proxy::shorten` |
| No truncation notice without a way back: each marker names the exact command that returns what was left out | rtk | skeleton and search markers |
| Count a saving once per conversation, not once per request | headroom | the page's "removed" figure |
| Fail open | both | the proxy forwards the original on any error |

Both projects report that the saving on whole requests is far below the saving on the
compressed parts (rtk: "a 90% cut in command output is not a 90% cut in cost";
headroom: 0% on plain source files, and a net loss when small results are compressed).
Argus's page therefore shows provider-reported tokens per session next to what was removed.

## v0.0.2: three token-cutting tools

Studied on 2026-11-16 for v0.0.2: what each tool cuts, how it measures, and which of
its ideas fit Argus's rules (never change the model, the reasoning level, the system prompt,
tool definitions, tool calls or patches; decide each item once; fail open; never
summarise a format Argus does not recognise).

| Project | Licence | What Argus takes |
|---|---|---|
| [RTK](https://github.com/rtk-ai/rtk) (rtk-ai/rtk v0.49.0) | Apache-2.0 at the root (the CLI in `src/`, `text/`); its `engine/` and `proxy/` directories are BUSL-1.1 | Ideas only, reimplemented in Argus's own code: per-command output parsers, line filters and command recognition from the Apache-2.0 part; normalisation, shadow rules, lock-file lists, JSON minifying and the proxy's markers from the BUSL part, as ideas only. No code, regex list or filter table was copied |
| [Caveman](https://github.com/JuliusBrussee/caveman) (Julius Brussee) | Apache-2.0 | Ideas only: terse replies, frozen decisions, a prefix tripwire, resending a refused request, code-mode result unwrapping. "Caveman" is a trademark, so Argus's skill is called terse-replies and no Argus feature or file uses the name |
| [Token Optimizer](https://github.com/alexgreensh/token-optimizer) (Alex Greenshpun) | PolyForm Noncommercial 1.0.0 | Ideas only: recovery rates with thresholds fixed in advance, a holdout arm, skeleton cohorts, fixed-prefix and cache-break attribution, deltas for re-runs. No code, regex lists, tables, prompts or wording |

| Mechanism | From | In Argus |
|---|---|---|
| A pass is stated only when the tool's own closing line ends the output and one producer printed it; a failure is never hidden | RTK (never hide a failure, bypass), Token Optimizer (one producer must remain), Caveman (fail closed) | `argus-filter::filter_for_proxy` (closed, trailing, unparsed), `argus-proxy::shorten::check_run` |
| Warnings grouped by rule with every location | RTK (clippy grouped by rule) | `argus-filter::format::group_by_rule` |
| Failure parsers for go test, go build, go vet, golangci-lint, Maven, Gradle, gcc and clang; cargo suites and nextest | RTK's per-command filters, rebuilt as parsers that never drop a failure | `argus-filter::parse::{go, golangci, maven, gradle, cc, rust}` |
| Lossless clean-up: escape codes, carriage-return redraws, trailing blanks, runs of identical lines | RTK (its proxy's default normalisation), Caveman (terminal and repetition clean-up) | `argus-filter::{normalize_terminal, collapse_repeats}`, rule `inert` |
| Path lists written with each folder once, sent only when unfolding gives the input back | RTK (folding by folder), Token Optimizer (recount against the input) | `argus-proxy::fold`, rule `path_fold` |
| JSON without whitespace outside strings, byte-exact otherwise | RTK (JSON minifying) | `shorten::minify_json`, rule `json_minify` |
| Long search lines clipped around the match, with the exact command for the whole line | RTK (match window in its search filter) | `shorten::clip_match_lines`, rule `line_clip` |
| A capped search names every file it left out | Token Optimizer (every name kept after a cap), RTK (count of files left out) | `shorten::cap_search` |
| A repeat pointer names the run it repeats and quotes its first line | RTK (its proxy's marker names a block by its first lines) | `responses::pointer_text` |
| Progress lines of installs, transfers and builds dropped by a table, with lines that mention errors always kept and no line cap | RTK (declarative line filters, install and build filters), Token Optimizer (build-output collapse that keeps error lines) | `argus-proxy::noise`, rule `noise` |
| A lock file shown as its package list | RTK (lock-file method) | `argus-proxy::lockfile`, rule `lockfile` |
| Deltas for a re-run and a re-read, measured only | Token Optimizer (cross-turn deltas) | `argus-proxy::delta`, rules `rerun_delta`, `read_delta` |
| Skeleton reads counted by language and size band | Token Optimizer (first-read cohorts) | `rules::cohort_key`, the page's cohort table |
| RTK's output recognised and never shortened twice; `rtk proxy` read as the command | RTK (its proxy skips blocks it stamped; its bypass) | `command::normalise`, `shorten::condensed_upstream` |
| Harmless leading statements dropped before a command is classified | Token Optimizer (post-run command classifier), RTK (its interop and bypass rules) | `command::normalise` |
| A re-run with nothing changed in between returns the output whole | Token Optimizer (a repeat with no edit between is deliberate), RTK (no cut without a way back) | `responses::Known::recovery` |
| A mode per rule: off, shadow, on | RTK (shadow rules), Caveman (record mode), Token Optimizer (opportunity tier) | `argus-proxy::rules`, `session::Chain` |
| Recovery within the next calls, thresholds fixed before any data, automatic demotion | Token Optimizer | `session::judge`, `server::check_rules` |
| A holdout arm compared with a bootstrap interval | Token Optimizer | `server::in_holdout`, `argus_usage::proof` (and `compare_arms`, for older apps) |
| Cache breaks caused by the proxy told apart from the client's | Caveman (prefix tripwire), Token Optimizer (cache-break attribution) | `session::compare_prefix` |
| The fixed prefix per request and the tools never called; cold restarts | Token Optimizer (fixed-overhead audit, unused servers, cache drops) | `server::tool_defs`, `server::Conv::observe_response` |
| Earlier items keep their bytes whatever the settings say now | Caveman (frozen substitutions) | `session::Session::replay`, looked up first |
| A refused request sent once more without the new rewrites | Caveman (resends the original); Argus reverts only the request's new decisions | `server::Daemon::proxy`, `session::Session::revert_new` |
| Code-mode results: several commands, exec results printed as JSON | Caveman (code-mode result unwrapping), checked against Codex's source | `command::script_plan`, `responses::unframe` |
| Past sessions replayed through the rules; commands corrected after a usage error | RTK (`discover`, and `learn` with a window of 3 calls), Token Optimizer (reads Codex rollouts) | `argus-proxy::discover`, `argus usage discover` |
| A terse-replies skill and AGENTS.md section | Caveman (terse reply rules), RTK (terse directive); written in Argus's own words | `argus_bench::agents`, `argus init --terse` |
| A hook puts a wrapper in front of the commands the agent runs, and the agent reads a short output (since v0.4.0) | RTK (`rtk init --codex`, `rtk hook codex`) | `argus-wrap`, `argus codex wrap on` |
| The whole output of a shortened command is kept in a file the closing line names | RTK (its tee files and `rtk recall`) | `argus-wrap::keep` |
| One line per commit, listings without permissions and owners, paths by folder, processes by load, log lines alike counted | RTK's per-command filters; the forms and the code are Argus's own | `argus-wrap::filters` |
| AGENTS.md lines on condensed output and on batching read-only commands | RTK (awareness note), Caveman (tool-run rule) | `argus_bench::agents`, `argus init`, `argus init --batch` |

### Deliberately not adopted from these three

- Rewriting commands through a Codex hook, until v0.4.0: it can break Codex's saved approvals,
  and the proxy already sees every output. Since then it is there, off by default, because the
  proxy cannot tell which commands some scripts run. A command that a rule may be about is left
  alone, so approvals hold, and nothing runs twice.
- A retrieve tool answered inside the proxy: it changes tool definitions and calls, and
  would make the proxy edit the response stream.
- Pointers for written file bodies, truncated tool-call arguments: Argus never touches tool
  calls or patches.
- Model routing, cheaper models for reads, effort hints, output caps: each changes the
  model or the reasoning, or cuts answers.
- Setting `model_verbosity` or prompt-cache retention in flight: body fields outside Argus's
  forward-as-is contract; `argus init` only mentions `model_verbosity` as your choice.
- Compacting `git diff` and `git show`: the model writes patches from diffs. `argus wrap` leaves
  out whole files of a patch that Codex would cut in the middle, and names each.
- Head and tail caps on unknown output, log-template merging, folding library stack
  frames: they summarise formats Argus does not recognise.
- An in-memory store of originals with a recall tool: needed only for caps Argus does not
  adopt, and it would add a tool to the cached tool list.
- Diffs or structure maps in place of a re-read: the model re-reads after a patch to get
  the exact text; v0.0.2 only measures `read_delta`.
- Cohorts that switch skeletons on by themselves: promoting a lossy rule automatically is
  not safe; you switch it on.
- Re-encoding JSON arrays as tables, truncating cells: changes what the model reads, or
  loses values.
- Top-N lint lists, head-biased line caps, first-N stack frames, tree depth cuts, row caps
  on listings, shortened paths: each can drop a finding or make a path unopenable.
- Eliding base64, slimming HTML and Markdown bodies, compacting `env`, `psql`, `git log`
  and branch lists: rare in coding sessions, or lossy without a way back. (`argus wrap` has the way
  back, and shortens `git log`.)
- Parsers for JUnit XML or JSON test reports: agents write them to files; JSON printed to
  stdout still gets `json_minify`.
- Attributing `write_stdin` polls to their command: a poll is a fragment of the run.
- A re-orientation item after a compaction as a default: it may repeat Codex's own summary.
  Since the release after 0.1.0 there is an answer to give by measuring: `working_map`
  counts what Codex looks up again after a compaction, and a map of files and lines, which a
  summary rarely has, is sent after half of the compactions, as a test (the default since 0.5.0;
  `shadow` only counts). See "Does Argus save?" in `docs/PROXY.md`.
- Re-deciding old items once the cache is cold: a wrong guess bills the whole prefix
  uncached.
- A terse or scope sentence added every turn, nudges based on context fill: they change
  behaviour every turn and add input; only the opt-in skill ships, measured with
  `argus ab --variant terse`.
- Quiet-flag advice and "no commentary" in the default AGENTS.md block: unmeasured, and
  every line costs prefix tokens; the commentary rule is in the opt-in skill.
- Thrash notes, quality warnings, a quality score: they write into outputs the model
  trusts; the page shows raw signals instead.
- Shrinking Argus's own packs as the context fills, rewording Argus's own short texts: too
  small a gain.
- Keep-warm pings, cache warming, injecting `prompt_cache_key`: spend tokens on a guess,
  or Codex sends its own key.
- Shrinking other servers' tool schemas: tool definitions start the cached prefix; Argus
  only reports their cost.
- Rewriting AGENTS.md or memory files with a model: spends tokens and sends files to a
  provider.
- Replies in classical Chinese: the tokeniser erases the saving.
- Invariant markers and rarity guards for lossy collapses: they only serve collapses Argus
  does not adopt.
- Writing rewrite decisions to disk with their content: against Argus's storage rule; the
  ledger keeps only hash prefixes and rule ids.
- Pinning a block after repeated retrieves: re-rendering a past item breaks the cache.
- Refusing identical repeated MCP calls: a proxy cannot refuse a tool call; identical
  outputs already become pointers.
- Image downscaling, text rendered as images, secret redaction: Argus never changes
  non-text parts, and redaction is a privacy matter, not a token one.
- Waste coaches, fleet audits, compaction advice, a second memory store: they count
  savings with fixed guesses, or duplicate `argus-memory`.

## 2026-11-22: a guard on the dedup ladder

- **Number, identifier and negation guard** (hindsight, MIT): its consolidation sends a
  near-duplicate observation to a model that must keep it apart when a number, a
  negation or an entity differs. Argus adopts the principle without a model, in its own
  words: before the ladder runs, the numbers, identifiers (names
  with `_`, `/` or an inner dot, camelCase, acronyms, compared with their case) and
  negations of the two raw texts are compared, and any difference means a different
  fact. This keeps "timeout 15 seconds" and "timeout 45 seconds" from being folded
  together, so a fact with the same key supersedes the old one instead. No code was
  copied; the tokenising rules and the word list are Argus's own. No tokens are added.

## 2026-11-22: recency re-ranks, it never admits

- **Recency is a boost, not a way in** (hindsight, MIT): there, recency multiplies the
  score of a fact that retrieval already found; it is not a retrieval arm. Argus kept its
  recent arm (it still gives rank to a fact another arm returned) but a fact only that
  arm returned is no longer admitted into an injected pack; explicit recall still lists
  it. Reimplemented in Argus's own code; nothing was copied.
- **Inject nothing when the evidence is weak** (memorilla, Apache-2.0): taken as an
  outcome only, not as an algorithm. Argus does not add a score threshold: no constant is
  chosen without data. `Recall::recency_only` counts what the floor withheld so a later
  benchmark can say whether a keyword floor is needed.

## 2026-11-22: mass commits and hub damping

- **Degree damping on the entity arm** (hindsight, MIT): its entity resolution weights a
  shared neighbour by the inverse square root of its degree, so hubs do not drown out
  specific links. Argus applies the idea in its own words, on a different object and on
  what the store exposes cheaply, a fact's own link count: facts that mention the query's code are ordered by
  `shared / sqrt(links)`, ties by newest then id. A fact about two things that both
  matter beats one about forty that touches one of them. Damping a node that many facts
  mention is a separate, later item. No code was copied.
- **No links for a mass commit, and no admission** (Argus's own, after measuring one
  initial commit that wrote thousands of `MENTIONS` edges): a commit that changes more
  than 200 files is stored without links and tagged `mass-commit`; the fact text still
  names eight files and counts the rest. Rows stored earlier are handled at read time:
  a fact with more than 200 links is never returned by the keyword, entity or vector
  arm. Nothing is migrated, and no edge is invented or rewritten. No tokens are added;
  the change removes a fact that matched every query about a file.

## 2026-11-29: Gortex (Apache-2.0), read for token techniques

[Gortex](https://github.com/zzet/gortex) is a code-intelligence MCP server with Codex
hooks. Its savings come from agents calling graph tools instead of reading whole files,
plus a tab-separated wire format for its own tool responses (GCX1, about 27% smaller than
JSON).

- **Adopted, as a measurement first: re-reads after a compaction.** Gortex briefs the
  agent once a compaction has happened (its SessionStart hook with source `compact`),
  because a compacted agent re-reads what it lost. Argus now counts that cost from the
  rollouts: `argus usage trim-whatif` reports the outputs of file reads, in the first 20
  requests after a compaction, of files read before it, and their cost-weighted tokens.
  The proxy now counts the same in every conversation that passes through it
  (`working_map`), and builds the note of the working set: since 0.5.0 a coin gives it to half of
  the compactions and the page compares the halves; before, only in a test the user started. Whether it pays for itself is not measured
  yet. No code was copied.
- **Adopted: what a session received, kept per session.** Gortex scopes every ledger to
  an MCP session. Argus's daemon now issues `Mcp-Session-Id` and keeps the source it sent
  per session (before, one record was shared by every client of a folder). Since 0.5.0 this
  goes by the Codex thread that a call names, and only as long as nothing leaves the
  conversation: after a compaction, a step back or a restart, for a call out of a script and
  for any client that does not say who asks, every answer is whole.
- **Adopted: conditional answers** (Gortex's ETag and `if_none_match`). A repeated call
  whose answer did not change gets a one-line pointer to the earlier call. Argus needs no
  argument for it: the server remembers the answer's hash, and a third ask sends the
  answer whole, since the client evidently lost it.
- **Adopted: once per session** (Gortex credits a file's source once per session). A
  search's starting symbol whose source the session already has unchanged gets a pointer,
  and the budget goes to new code.
- **Adopted: tiered dropping** (Gortex drops low-signal rows first under a budget). Argus's
  dependency lists put verified edges before inferred and unresolved ones.
- **Not adopted:** the hooks that deny grep and file reads (they need Codex hooks and
  edits to Codex's configuration, which Argus never makes); enriching grep hits with
  symbols (adds tokens); a compact tool surface (Argus publishes 8 tools, about 870
  tokens, cached); GCX1 for tool outputs in the proxy (JSON tool outputs are rare in
  real Codex sessions: 2 in 30 days on one heavy user's machine).

## 2026-12-20: onto-intelli, ideas for correct answers

onto-intelli (MIT, by the author of Argus) is an ontology engine for companies: a vocabulary, rules
that derive facts, and answers that can be checked. It was read together with published work
on code graphs for agents, to find out what helps a coding agent. The published figures were
read on the papers' own pages and not repeated. What was built is described in
[ONTOLOGY.md](ONTOLOGY.md). No code was copied, and it is not a dependency.

What the study found:

- **The graph had to be repaired first.** 74 of 180 calls that were matched by name alone were
  wrong (41%); after the repair it was 13 of 180 (7.2%). Of 75 that were read from the source none
  was wrong, but that sample was too small: a review found bare names that were linked past a
  parameter or an import, and that is repaired too. Rules over wrong links only spread them.
- **It is about correct answers, not tokens.** By estimate all of it together is below 1% of
  cost, and Argus shows no saving for it.
- **Checks without a model are the best-supported idea.** In two small published studies every
  name such a checker called wrong was wrong, and it found 73% to 90% of the wrong ones
  ([1](https://arxiv.org/html/2601.19106), [2](https://arxiv.org/html/2604.20202)).
- **More context in every prompt is the clearest negative result.** In one study with Codex,
  files that describe the repository raised the cost by 34% to 50% with no reliable gain
  ([3](https://arxiv.org/html/2602.11988)).

| Idea | In Argus |
|---|---|
| Answer simple questions from the graph, without a model | `argus-retrieve::ask`, `argus ask`, "Ask the code" in the app; 14 fixed forms, and any other question is refused |
| A vocabulary as data, and rules that derive facts | `argus-retrieve::ontology`: 14 relations, 5 rules |
| Every derived fact carries its premises and can be checked | `Derived` and `check`; every chain is looked up again before it is shown |
| Check the claims of a model | `argus-agent::claims`: files, lines and names in a review, against the version under review |
| Say what is not known (Argus's own) | *certain*, *maybe* and *unknown* in groups of their own, and "at least" |

**Not built:** the whole engine or a language for rules (its vocabulary has no rules for code);
stored derived facts; the proxy answering in the model's place; new MCP tools; an ontology or
a map of the repository in every prompt; "nothing calls this" and lists of unused code (3% to 40%
of the calls have no known target); sending claims back to the model by itself; a "tokens saved"
number from an assumed constant.

## 2026-12-26: SpannerCG (MIT), read in full for correct links

[SpannerCG](https://github.com/cloudspannerecosystem/spannercg) (MIT, Google; it builds on codegraph by
Colby Mchenry) puts a code graph for coding agents into Cloud Spanner or SQLite, so that a team can share
one. Version 0.1.19 (commit `74ada9f`) was read completely and set beside Argus's code, file by file.
Nothing of it was run, and its own figures are not repeated here. No code was copied: each idea below was
checked on test projects first and then written for Argus's reader, resolver and database.

What the comparison found: Argus missed links that a TypeScript project of today depends on. An import by
an alias, a component made by a call, a type that is only named in a signature: none of them was in the
graph, so "who uses Button" had no answer in a project with `@/components/ui/button`.

| Idea | There | In Argus |
|---|---|---|
| Imports go by the project's own settings: `paths`, workspaces, `exports` | `src/resolution/path-aliases.ts`, `workspace-packages.ts` | `argus-resolve::script_modules`; what the settings do not say stays a guess |
| A name from a package that is installed, or a global, is none of the repository | `src/resolution/import-resolver.ts` | `script_modules`, `argus-resolve::typed` |
| A component made by a call (`forwardRef`, `memo`) is a function, and an element in JSX calls it | `src/extraction/tree-sitter.ts`, `src/resolution/callback-synthesizer.ts` | `argus-index::typescript::{constants, calls}` |
| A type in a signature is a use of it | `src/extraction/tree-sitter.ts` | `argus-index::typescript::uses`, `names`, `type_uses`; `REFERENCES` |
| Constants are symbols | `src/extraction/tree-sitter.ts` | the kind `constant`, only for what other files can import or what a call makes |
| A call on an imported object or instance goes to its method | `src/resolution/import-resolver.ts` | `argus-resolve::typed::objects`; certain only when the constant is set once |
| The functions in a store are symbols, and what a hook takes out of the store leads to them | `src/extraction/tree-sitter.ts`, `src/resolution/callback-synthesizer.ts` | `argus-index::typescript::stores`, `argus-resolve::typed::objects`; for zustand, Pinia, Redux Toolkit and tRPC, by the file's import |
| A file of Vue, Svelte or Astro is a component, and its markup uses others: `<base-button>`, Nuxt's names from folders, `load` of SvelteKit | `src/extraction/{vue,svelte,astro}-extractor.ts`, `src/resolution/callback-synthesizer.ts` | `argus-index::markup` puts the code of the markup beside the script, so that the reader of TypeScript reads both; `argus-resolve::known_names`: what is known without an import stays a guess |
| A path of Rust leads to the item of its module | `src/resolution/import-resolver.ts` | `argus-index::names::rust_uses`, `argus-resolve::rust_modules`; through `use`, renames, `*`, `pub use` and the crates of a workspace too |
| Names that a Python package hands on | `src/resolution/import-resolver.ts` | `argus-resolve::python_names`, any number of files deep |
| A function that Java, Kotlin or C# imports is found by its import | `src/resolution/import-resolver.ts` | `argus-resolve::typed::imported`; a guess where something else can have one of that name |
| Django's `urls.py` and the REST framework's routers | `src/resolution/frameworks/python.ts` | `argus-index::python::django`, `argus-resolve::python_views`; with the prefix of every `include` |
| A handler that is written in its route | `src/resolution/frameworks/express.ts` | a symbol of its own (`argus-index::typescript::routers`), and the prefixes of routers in other files |
| A field name leads to the type that has it | `src/extraction/tree-sitter.ts`, `src/context/index.ts` | one fact for each type (`argus-index::members`), no node for each field |
| Every definition of an overloaded function is shown | `src/mcp/tools.ts` | `argus-retrieve::definitions`; up to three, the others are named |
| Generated files are searched last | `src/extraction/generated-detection.ts` | `argus-index::role`: also copied, minified and example files |
| Secrets in configuration files are not shown | `src/mcp/tools.ts`, `src/resolution/frameworks/java.ts` | `argus-index::withheld`: of what looks like a secret the line stays and the value goes; also for constants at the top of a file of Python, TypeScript or JavaScript |
| The whole comment of a function is searched | `src/db/schema.sql` | `argus-index::prose`; the text is kept as stems |
| A prompt gets context only when it is about the code | `src/index.ts`, `src/context/index.ts` | `argus-retrieve::said`: two words of the request in a name and its path, or three in all |
| Whole functions by rank, each thing once, one line for what a change affects | `src/mcp/tools.ts` | `argus-retrieve::pack` |
| The way between two names of a question | `src/mcp/tools.ts` | `argus-retrieve::pack::way`; each step with its place, a guess marked as one |
| The impact of a class starts at its members too, and that of a file at its importers | `src/graph/traversal.ts`, `src/mcp/tools.ts` | `argus-retrieve::traverse` |
| A call through a base class or an interface reaches the methods that may run | `src/resolution/callback-synthesizer.ts` | `argus-retrieve::may_run`: worked out when it is asked and told as "may run", in Python, TypeScript, Java, Kotlin and C#; no link is stored for it |
| A type fits an interface without naming it | `src/resolution/callback-synthesizer.ts` (Go) | `argus-retrieve::may_run::fits`: for a class of TypeScript and for a `Protocol` of Python, told as "may run" |
| A name that several things have gets an answer for each, and a hit says how much it is used | `src/mcp/tools.ts` | `argus-mcp::namesakes`, `argus-retrieve::users` |
| The first line of a server's instructions carries what matters | `src/mcp/server-instructions.ts` | `argus-mcp`: the call to begin with, in the 250 characters that Codex shows |
| A file that changed is never cut at old line numbers | `src/mcp/tools.ts` | `argus-retrieve::file_now` reads it again |
| After an edit only the links that differ are written | `src/index.ts` | `argus-store::resolved` |

Found on the way, with nothing like it there: the section "Already there" of a pack (the tables and shared
components a project has, before a request adds one more), Prisma clients under any name, queries on an
imported table of Drizzle, Celery's `.delay`, a request that goes through a client, an address or a helper of
another file, the fixtures of pytest, names that a Python package loads when they are asked for, a test that
leads to what it calls, the tests behind a fixture or a helper, and a guess that says what it rests on.

Not adopted: Spanner and SQLite (the database stays LadybugDB), links from a compiler or from SCIP (Argus
runs no outside analyzer), one graph on a server for a whole team, one tool in place of ten, a number in
front of every source line, a watcher on the files and hooks in git (Argus looks when it is asked), and the
limit of 1 MB for a file.

## Deliberately not adopted

- LLM extraction, contradiction and consolidation calls (graphiti, hindsight): they spend
  the tokens this project exists to save. The agent writes its own facts at the end of a
  task; consolidation is deterministic. An LLM pass can be added later as an explicit,
  off-by-default command.
- Cross-encoder reranking (hindsight, graphiti): needs a second local model.
- Lance storage, branches and merges (omnigraph): the database stays LadybugDB. Re-index
  after a branch switch is incremental by content hash.
- Picking one of several call candidates by path proximity (graphify): it would store a
  guess.
