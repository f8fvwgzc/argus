# Saving tokens with the model and the reasoning level fixed

Decision of 2026-11-12: the Codex model and its reasoning level (high / ultra) do not
change. The saving has to come from sending and generating fewer tokens for the same
work. This file is the contract for that; it extends `docs/ARCHITECTURE.md` and wins
where the two disagree.

Since v0.0.4 the proxy has one opt-in exception, `router_apply` (off by default): it
can lower the reasoning effort of a conversation the graph bounds to one file (or one
service). With it off, everything below holds as written.

No figure in `docs/PLAN.md` is measured yet. `argus usage report` exists so that every
lever below is switched on separately and judged against a baseline.

## Where the tokens go, and what cuts them

| Cost | Why it is large today | What cuts it | Crate |
|---|---|---|---|
| Input tokens re-sent every turn | Long sessions; every exploration result stays in context | One short session per task, started from an evidence pack | argus-session |
| Exploration turns (grep, list, read whole files) | The model has to find the code before it can think about it | Evidence pack up front; MCP tools that answer with ranked snippets | argus-retrieve, argus-mcp |
| Reasoning and output tokens spent on exploration | Each exploration turn is reasoned about | Fewer turns: the first answer already has callers, callees, tests, APIs, tables, queues | argus-retrieve |
| Uncached input | The prompt start changes between sessions | Byte-identical prefix, task text last | argus-session |
| Repeated content | The same snippet is returned by several tool calls | In a Codex conversation through Argus: a snippet it has already is named in one line | argus-mcp |
| Raw lint, type and test output | Thousands of passing lines | Failures and the relevant diff hunks only | argus-filter |

The reasoning router stays, in **shadow mode**: it always computes and logs the level
it would choose, and the session runs at the user's fixed level unless
`level_mode = "routed"` is set. The shadow log shows what routing would have saved
without risking quality.

## Using LadybugDB fully (argus-store, since schema version 3)

- **Identifier-aware BM25.** `Symbol.search_text` holds the words of the name, the
  qualified name and the file path split on case, `_`, `-`, `.`, `/` and digits
  (`createOrderHandler` -> `create order handler`), plus signature and doc words. The
  FTS index covers `name`, `qualified_name`, `signature`, `doc` and `search_text`.
  Query text is split the same way before it is sent to the index.
- **Rank stored in the graph.** `Symbol.rank DOUBLE` holds a global PageRank computed in
  Rust after each resolve that changed a link (the `algo` extension does not load on
  macOS arm64, so the algorithm is ours). It is the prior for ranking and the order of the
  repo map.
- **Traversal in the database.** `reach` (bounded variable-length match with a hop
  count) and `shortest_path` (Cypher shortest path) run inside LadybugDB; mixed-direction
  impact uses one-hop `edges` calls.
- **Bulk load.** Where 2,000 or more edges of a type differ, and more than one in eight, they go
  through `COPY FROM`; everything else through prepared statements, 200 files in a transaction.
- **One process owns the file.** CLI commands open, work and close; the MCP server keeps
  the database open and does its own re-indexing.
- **Vector index.** The `vector` extension loads on this platform, but embeddings need a
  model. Not built; revisit only if the benchmark shows BM25 plus graph misses files.

Trait additions (on top of `graph_store.rs`):

```rust
/// Nodes reachable from `ids` over `types` in one direction within `depth` hops,
/// with the lowest hop count, nearest first, at most `limit`.
fn reach(&self, ids: &[String], types: &[EdgeType], dir: Direction, depth: u8, limit: usize) -> Result<Vec<(NodeRec, u8)>>;
/// A shortest path from `from` to `to` following `types` forwards, as its edges in order.
fn shortest_path(&self, from: &str, to: &str, types: &[EdgeType], max_depth: u8) -> Result<Option<Vec<EdgeRec>>>;
/// Store rank, community and degree of one ranking run. Unknown ids are skipped.
fn set_metrics(&self, metrics: &[SymbolMetrics]) -> Result<()>;
/// Symbols ordered by stored rank, highest first, optionally within one service or one community.
/// Modules, tests and placeholders excluded.
fn top_ranked(&self, service: Option<&str>, community: Option<i64>, limit: usize) -> Result<Vec<Hit>>;
/// Like `search`, restricted to one service.
fn search_in(&self, text: &str, service: Option<&str>, limit: usize) -> Result<Vec<Hit>>;
/// Every non-CONTAINS, non-unresolved edge between Symbols, for ranking: (from, to, type, confidence).
fn symbol_graph(&self) -> Result<Vec<(String, String, EdgeType, f64)>>;
```

`UsageRecord` gains `recommended_level` (what the router would have chosen) and `mode`
(`baseline`, `pack`, `pack+mcp`, ... : which levers were on), so the report can compare.

## Retrieval (argus-retrieve)

```
task text
  -> seeds: names the task writes as code (back ticks, `a_b`, `aB`, `A.b`, `a()`, a capital inside
             a sentence) and files (`cart.py`, `src/cart.py:12`), then BM25 over search_text; a plain
             word is only searched for. Of many things of a name those that other words fit, or else
             the two used most when no file and nothing else is named. What people write comes before
             what is generated or copied, never a fixture (`roles.rs`); a test that the search finds
             leads to the code it calls
  -> expand: callees (what the seed needs), callers and tests (what the change affects),
             endpoints, tables and queues, bounded by depth and node cap
  -> rank:   personalized PageRank on the expanded subgraph, restarted at the seeds,
             edge weight = confidence; mixed with BM25 score and the stored global rank
  -> tier:   1 = seeds: the whole source, or a part that says which lines are missing
             2 = what they use, the types of their signatures first: signature, doc, lines
             3 = users and tests: name and lines, one line per file
  -> budget: tiktoken count, default 6,000, filled in rank order, never exceeded
  -> pack:   compact text grouped by file, each thing said once; inferred and unresolved
             edges are marked so the model checks them
```

- The pack is plain text, not JSON, with a stable order (rank, then path, then line).
- `repo_map(store, service, budget)`: the highest-ranked symbols per file as signatures,
  a fixed-size orientation block.
- `impact`, `trace`, `dependencies` and `architecture` as in `docs/ARCHITECTURE.md`.
- Everything is deterministic for a given graph, so packs are cacheable and testable.

## MCP server (argus-mcp)

- Ten tools, one-line descriptions, compact text results. Seven answer about the code under a
  token budget (default 1,500, caller may raise it) and end with `commit <sha>`. The other three
  name no commit: `search_symbols` takes a number of hits, `recall_memory` a budget (default 800)
  and `retain_memory` a fact.
- Session dedupe: when a Codex conversation that goes through Argus already has a symbol snippet
  (same symbol id and content hash), the server says so in one line instead of repeating it. Asked
  for once more, out of a script or by another client, the snippet comes whole.
- Freshness: changed files are re-indexed before a tool answers; an answer that could not wait
  for that says so.

## Sessions and Codex CLI on macOS (argus-session, argus-cli)

- `argus init`: prints the line for `~/.codex/config.toml`, the `codex mcp add` commands
  (`--register` runs the one without the daemon) and an `AGENTS.md` block (`--write` puts it in)
  that tells Codex to ask the graph first and to read snippets, not whole files.
- `argus run "<task>"`: route (shadow), build the pack, start one Codex session with
  `STABLE_PREFIX + pack + memory + task`, run the checks, write the usage record and
  the handoff note. `level_mode = "fixed"` (default) passes no reasoning override, so
  Codex keeps the configured model and effort; `level_mode = "routed"` applies the
  router's level and escalates on failed checks.
- `argus pack "<task>"`: print the evidence pack only, for use with any agent.
- `argus usage report`: tokens per task by class, cached share, by mode, plus what the
  shadow router would have chosen.

## Long-term memory and pages (argus-memory)

Modelled on hindsight and graphiti (see `docs/PRIOR_ART.md`), without an LLM in the loop.

- **retain(text, kind, key, tags, source)**: the agent writes a fact at the end of a
  task. Entity links are found by matching identifiers, qualified names and paths in the
  text against the graph. Dedup ladder: normalized exact match, entropy gate, character-3-gram
  Jaccard >= 0.9 (exact, no MinHash), vetoed when the numbers, identifiers, acronym case
  or negations differ (the idea comes from hindsight's number/identifier guard,
  reimplemented); a repeat raises `proof_count`.
  A fact with a key supersedes current facts with the same key (`invalid_at = new.valid_at`,
  `expired_at = now`); nothing is deleted.
- **recall(query, budget)**: five arms, each a ranked id list: keyword (BM25), entity
  overlap with the code symbols the query hits, commits that the query names, recent, and
  vector when embeddings exist. The entity arm drops mass facts (more than 200 links) and
  orders the rest by `shared / sqrt(links)`, ties by newest `valid_at`, then id; the keyword
  and vector arms drop mass facts too, and `Recall::mass_skipped` counts them. In the keyword
  and the entity arm commits have places of their own, so that many of them do not keep a
  decision out. The recent arm, at half weight, only re-ranks: a fact that no other arm
  returned is withheld unless `admit_recent_only` is set (explicit recall sets it, injected
  packs do not), and `Recall::recency_only` counts the withheld facts.
  Without `admit_recent_only` a commit has to be about the query as well. Those that the
  query names, by their hash or by the `#number` in their title, come first. Of the others
  the best two are told. Each has at most 20 files, and it changed one that the query names
  or one with code that the query names, or it has two telling words of the query in its
  title and its files (words that say nothing, such as `the`, are known in English only).
  Where the query names nothing, the file of a symbol that the search found counts too, and
  when the query has only one telling word, that one is enough (beside a route, a date or a
  folder two are needed). Fused with `sum weight/(60 + rank)`; rank score
  `1 - 0.9 x rank/(n-1)` multiplied by `(1 + 0.2 (recency - 0.5))` with
  `recency = clamp(1 - days/365, 0.1, 1)` and `(1 + 0.1 (proof - 0.5))` with
  `proof = clamp(0.5 + ln(proof_count)/10, 0, 1)`. Packed to the token budget: the top
  fact is always returned, then the other commits that the query names. Up to half of the
  budget then goes to facts of a kind other than `experience` that the query itself found,
  not the recent arm alone (a commit names its files, so it matches more words than a
  decision), and the rest goes by rank. An oversized fact is skipped and packing continues.
  The answer is told in rank order.
- **Pages**: markdown views. Memory pages are seeded by tag (`component`, `concept`,
  `convention`, `decision`, `feature-work`) and rebuilt, deterministically, only when a
  newer in-scope fact exists (`last_memory_seen_at` watermark). Graph pages
  (`graph-overview`, `graph-architecture`) are rebuilt after each index run. Pages are
  exported to `.argus/pages/<slug>.md` with YAML front matter and searched by keyword;
  a search returns 280-character snippets, never a list of titles.
- **Vectors** are optional. The store keeps embeddings and answers cosine search; an
  embedder is plugged in behind a trait. Without one, recall and search use the other arms.
