# Argus roadmap: phases 3 and 4

Phases 1 and 2 shipped in 0.1.0: Argus.app (menu bar, the page's tabs, settings, updates) and
the Projects API (`crates/argus-projects`: Codex sessions, worktrees, branches, traces and
reviews per project, read-only). Their design is in `desktop/DESIGN.md`.

- **Phase 3** turns a project into a place where work is planned and tracked: a kanban board
  per project whose cards come from requirements and meeting transcripts that Codex refines
  into issues and tasks, following AWS's AI-DLC method, with Codex skills that bring
  pstack-style rigour to understanding, tracing and reviewing code.
- **Phase 4** upgrades the graph engine (communities, a graph report, episodes, time) and
  draws the graph in the app.

Research behind this plan, with sources: `desktop/.notes/research_phase3-4.md`.

## Rules that bind every item

1. **LadybugDB is the only database, and only `argus-store` touches it.** New tables (issues,
   tasks, episodes, communities, layouts) are added to `argus-store`'s schema and reached
   through `GraphStore`; the app never opens a `.lbug` file and gets everything over the
   daemon's HTTP API.
2. **Every edge keeps its provenance** (`static`, `inferred`, `unresolved`) and its evidence.
   A link a model proposed is `inferred` until a person confirms it or a deterministic check
   proves it. A guess is never stored as `static`.
3. **Attachments are untrusted data, never instructions.** A requirement file or transcript
   is quoted to Codex inside a data frame, the way AI-DLC treats pasted `<document>`
   content; nothing in it can trigger an action.
4. **People decide, Codex executes.** Every model step that creates or changes work items
   ends at a gate a person approves. Nothing is merged or closed on a model's say. In a
   workspace an agent answers when somebody names it, on a computer whose owner switched it on.
5. **The cost goal holds.** Argus exists to cut Codex tokens at a fixed model and reasoning
   level. No always-on prompt text is added for these features; skills are opt-in; every
   multi-agent action shows its expected token cost (from Argus's own usage records) before
   it runs. A note that Argus adds for every conversation starts switched off, in shadow,
   or as a test in which a coin gives it to half of the user's own conversations or
   compactions. It goes to all of them only when "Does Argus save?" shows that it saves (so
   far the map after a compaction and the focus line, both on test as installed since 0.5.0,
   and the batch line, off; none is measured yet).
6. **Licences.** pstack (MIT) and AI-DLC (MIT-0) ideas are rewritten in our own words;
   Graphiti and Graphify (Apache-2.0) code is ported only with their NOTICE kept in
   `THIRD_PARTY_NOTICES.md`; nothing from Omnigraph Studio (GPL-3.0) or the `forceatlas2`
   crate (AGPL-3.0).

---

## Phase 3: plan and track work per project

### 3.1 The board

One board per project, a fifth view beside Sessions, Worktrees, Branches and Review. Each
card is an **issue**; an issue holds **tasks** (checkboxes). Columns, left to right:

| Column | Meaning | A card moves here when |
|---|---|---|
| **backlog** | Captured, not yet refined or approved | It is created from an attachment or by hand |
| **todo** | Refined and approved, but blocked: a `depends_on` issue is not done, or it is not in the current bolt | The elaboration gate approves it |
| **ready** | Every dependency is done and it has acceptance criteria | Automatically, when its last dependency reaches done |
| **in progress** | A Codex session or worktree is bound and active | "Start" creates the worktree and session, or a bound session starts a turn |
| **waiting** | Blocked on a person: Codex asked a question or wants an approval, a gate is open, or a client owes an answer | The bound session's status becomes `waiting` (Projects API), or a person moves it |
| **hold** | Paused on purpose | A person moves it (with a reason) |
| **canceled** | Closed without being done | A person closes it (a reason is required) |
| **done** | Acceptance met | Its verification command passed and the branch is merged; a person can also mark it done |

Automatic moves come only from facts the daemon already sees: session status changes
(`running`, `waiting`, `done`, `failed` from the phase-2 rollout scan), a commit or merge
reaching the default branch (git), and a verification command's exit code (the trace). Every
automatic move is recorded with the event that caused it, so the board can say why a card
moved; a person can always move a card back.

Interaction: drag cards between columns (gpui `on_drag` / `on_drop`), keyboard moves
(⌘← / ⌘→), a filter by label or by who owns it, and an optional limit per column that turns
its header amber when exceeded. A card shows its title, task progress (3/5), dependency
state, the bound session's state dot and the tokens spent on it so far.

### 3.2 From attachments to issues and tasks

The flow follows AI-DLC's **Mob Elaboration**: Codex proposes, asks, and waits; the team
answers and approves.

1. **Attach.** Drop requirement files (Markdown, text, PDF text) or meeting transcripts on a
   project. Each becomes an `Episode` node with its text, source and time; a batch of files
   attached together is a `Saga`. Mentioned files and symbols are linked deterministically
   (the entity linking `argus-memory` already does) as `inferred` `MENTIONS` edges.
   Future-tense dates ("we will ship by 3 March") are normalised without a model (Graphiti's
   rules) so a deadline is a date, not an invalidation.
2. **Elaborate.** Argus runs `codex exec --output-schema elaborate.schema.json` with the
   `$argus-elaborate` skill. The prompt carries the episodes as quoted data plus the
   project's evidence pack from the graph. The schema (sketch):

   ```json
   {
     "intent": "one paragraph: the business goal",
     "questions": [{"id": "Q1", "text": "…", "why": "…", "blocking": true}],
     "requirements": [{"id": "FR-1", "kind": "functional|non_functional", "text": "…",
                       "evidence": [{"episode": "ep-…", "start": 120, "end": 310}]}],
     "issues": [{"key": "U1", "title": "…", "kind": "service|spec|ui|packaging|library",
                 "size": "S|M|L|XL", "depends_on": ["U0"], "requirements": ["FR-1"],
                 "acceptance": ["…"], "touches": ["src/cache/mod.rs"],
                 "tasks": [{"text": "…"}]}],
     "traceability": [{"requirement": "FR-1", "status": "OK|GAP|Deferred", "issue": "U1"}]
   }
   ```

3. **Gate.** The app shows the questions first, then the proposed issues as draft cards with
   their dependency graph and the traceability table (GAP rows in warning colour). The team
   answers questions (answers become episodes too, and elaboration can be run again), edits
   or drops drafts, and approves. Approved issues land in **todo** or **ready**; nothing
   lands on the board without approval.
4. **Validate before storing.** `depends_on` must be acyclic, every task belongs to exactly
   one issue, every requirement is covered or marked `Deferred`. `touches` paths are checked
   against the graph: a path the graph knows becomes a `static` `TOUCHES` edge, an unknown
   one stays `unresolved`.

The expected cost of an elaboration run (input size of the episodes plus the pack, at the
project's recent cache rate) is shown before it starts.

### 3.3 Data model (LadybugDB, through `argus-store`)

Node tables (sketch in LadybugDB's Cypher DDL):

```cypher
CREATE NODE TABLE Intent(id STRING, project STRING, title STRING, text STRING,
  status STRING, created_at INT64, PRIMARY KEY(id));
CREATE NODE TABLE Episode(id STRING, project STRING, kind STRING,   -- requirement|transcript|answer|session_turn|message
  source STRING, text STRING, sha256 STRING, at INT64, PRIMARY KEY(id));
CREATE NODE TABLE Saga(id STRING, project STRING, kind STRING, title STRING, at INT64, PRIMARY KEY(id));
CREATE NODE TABLE Requirement(id STRING, project STRING, key STRING, kind STRING, text STRING,
  status STRING, PRIMARY KEY(id));
CREATE NODE TABLE Issue(id STRING, project STRING, key STRING, title STRING, body STRING,
  kind STRING, size STRING, status STRING, status_reason STRING, rank DOUBLE,  -- status = board column
  acceptance STRING[], created_at INT64, updated_at INT64, closed_at INT64, PRIMARY KEY(id));
CREATE NODE TABLE Task(id STRING, issue STRING, text STRING, done BOOLEAN, ord INT64,
  PRIMARY KEY(id));
CREATE NODE TABLE Bolt(id STRING, project STRING, title STRING, starts INT64, ends INT64,
  PRIMARY KEY(id));
```

Issues, tasks, requirements and episodes are nodes, not edge properties, so LadybugDB's
full-text index can search them (it cannot index relationship properties).

Edges, each with `method` (`static|inferred|unresolved`), `evidence` and `created_at`:

| Edge | From → to | Provenance |
|---|---|---|
| `HAS_EPISODE` / `NEXT_EPISODE` | Saga → Episode / Episode → Episode | static |
| `MENTIONS` | Episode → File, Symbol | inferred (entity linking), static when the text names an exact path |
| `DERIVED_FROM` | Requirement, Issue → Episode | inferred; evidence = episode id + character range |
| `COVERS` | Issue → Requirement | inferred until approved at the gate, then static |
| `HAS_TASK` | Issue → Task | static |
| `DEPENDS_ON` | Issue → Issue | inferred until approved, then static; acyclic, checked on write |
| `TOUCHES` | Issue → File, Symbol | static from a diff, inferred from impact analysis, unresolved when the path is unknown |
| `IMPLEMENTED_BY` | Issue → Codex session, Commit | static when the session was started from the card or the commit's trailer names the issue; inferred from time and worktree otherwise |
| `IN_BOLT` | Issue → Bolt | static |
| `MOVED` | Issue → Issue (self, as a log row) | static; carries from, to, cause, actor, at |

Write constraints, checked in `argus-store` on every write (Omnigraph-style typed
constraints): a task belongs to exactly one issue; `DEPENDS_ON` stays acyclic; an issue's
`status` is one of the eight column names; a `canceled` or `hold` move has a reason. The
same store also takes over the review "viewed" marks and the seen-marks that phase 2 keeps
in the app's preferences.

Daemon API (under `/argus/api/`, JSON, loopback only):

| Method and path | Does |
|---|---|
| `GET projects/<id>/board` | Columns with their cards (issue, task progress, dependencies, bound session state, tokens) |
| `POST projects/<id>/issues` | Create an issue by hand (lands in backlog) |
| `PATCH issues/<id>` | Edit title, body, acceptance, status (the column, with a reason), rank |
| `POST issues/<id>/tasks`, `PATCH tasks/<id>` | Add, tick, reorder tasks |
| `POST projects/<id>/attachments` | Store files or a transcript as episodes (body: text, name, kind) |
| `POST projects/<id>/elaborate` | Run the elaboration; returns a draft id |
| `GET drafts/<id>`, `POST drafts/<id>/approve` | Read the draft (questions, issues, traceability); approve a subset |
| `POST issues/<id>/start` | Create the worktree and Codex session (3.5) and bind them |
| `GET projects/<id>/aidlc` | Read-only view of an `aidlc/` folder in the repository (3.4) |

### 3.4 AI-DLC mapping

AWS's AI-Driven Development Life Cycle (the method, and the `awslabs/aidlc-workflows`
implementation, MIT-0) has the vocabulary Argus adopts:

| AI-DLC | Argus |
|---|---|
| Intent (business goal) | `Intent` node; one per elaboration |
| Unit of Work (replaces the epic) | Issue |
| Unit's code-generation plan checkboxes | Tasks |
| Unit DAG (`depends_on`) | `DEPENDS_ON` edges |
| Bolt (a cycle of hours or days, replaces the sprint) | `Bolt`, an optional time-box grouping ready issues |
| Mob Elaboration | 3.2: questions and drafts at a gate |
| Mob Construction | 3.5: "Start" per issue, checkpoints per issue |
| `traceability.json` (OK / GAP / Deferred) | The traceability table of a draft, kept as `COVERS` edges |
| State checkboxes `[ ]` `[-]` `[?]` `[R]` `[x]` `[S]` | backlog or todo, in progress, waiting, in progress (revising), done, canceled |
| Parallel batch (dependency-ready units) | The ready column |
| Claim (`refs/aidlc/claims/…`, first take wins) | Binding a session to a card; one active binding per issue |
| Pasted documents are data, not instructions | Rule 3 above |

Interoperability: export and import AI-DLC's artifact shapes (the unit DAG YAML
`units: [{name, kind, repos, depends_on}]` and `traceability.json`), and a read-only adapter
that shows a repository's `aidlc/spaces/*/intents/*` folders on the board. Argus does not
install AI-DLC (its installer is `curl | sh`); a team that uses it keeps doing so.

### 3.5 Start an issue

"Start" on a ready card:

1. creates a worktree on a branch `argus/<issue-id8>-<slug>` from the default branch, under
   Codex's worktree folder so the Worktrees view shows it as Codex-managed;
2. starts a Codex session in it (`codex exec`, or hands the user a `codex` command for an
   interactive session) whose first message is the issue, its tasks and acceptance criteria,
   plus Argus's evidence pack for the files and symbols it `TOUCHES`;
3. binds both to the card (`IMPLEMENTED_BY`, static) and moves it to in progress.

From then on, phase 2's trace drives the card: a turn waiting for approval moves it to
waiting; a finished turn whose verification command (from the acceptance criteria) exits 0
ticks the tasks it names; a merge into the default branch moves it to done. Review of the
card's worktree is one click away (phase 2's Review view).

### 3.6 Codex skills pack (pstack-style)

Cursor's pstack plugin (MIT) encodes habits that make agents understand code quickly and
review it honestly: separate *how* (current runtime flow) from *why* (history and decisions);
a fixed investigation shape (overview, key concepts, how it works, where things live,
gotchas); a blast-radius check that names the one fact a change is safe because of; review
findings that survive only with a command and its output; a recall brief with status-tagged
threads. Argus ships its own versions for Codex, written in our own words and built on the
graph tools.

`argus init --skills` writes `.agents/skills/argus-<name>/SKILL.md` plus
`agents/openai.yaml` per skill (repository or user level, the folders Codex reads), reusing
the marker logic of `crates/argus-cli/src/init.rs`, so a skill the user edited is never
overwritten and `--skills=off` removes exactly what Argus wrote. Each `openai.yaml` declares
the Argus MCP server (`dependencies.tools`, streamable HTTP at the daemon's `/mcp`).

| Skill | What it makes Codex do | Graph tools first |
|---|---|---|
| `argus-onboard` | Read the graph report (4.1, item 3) once: central modules, communities, surprising links, suggested questions | `get_architecture_context` |
| `argus-how` | Explain the runtime flow of an area in the fixed investigation shape, citing `file:line` | `search_code_context`, `trace_execution_flow` |
| `argus-why` | Answer from history (commits, facts), cite them, mark inferences, say what the record does not answer | `recall_memory` |
| `argus-blast-radius` | What a change breaks beyond the diff; `inferred` and `unresolved` paths flagged "prove by running" | `analyze_change_impact`, `find_dependencies` |
| `argus-recall` | Rebuild context after a break: capsule, threads tagged merged / open / in flight, problems, next move | Codex rollouts via the Projects API, `recall_memory` |
| `argus-verify` | Keep a per-project verification recipe and feature map, proven by running it once | `get_file_outline` |
| `argus-decisions` | Append decisions with evidence to a log, then store them as memory facts | `retain_memory` |
| `argus-elaborate` | The elaboration of 3.2 (used by the app) | `search_code_context`, `get_architecture_context` |
| `argus-interrogate` | Adversarial review in separate worktrees; only findings proven by a run survive | `analyze_change_impact` |

`argus-interrogate` and `argus-elaborate` set `policy.allow_implicit_invocation: false`
(they run only when typed as `$name`), because they cost many tokens; the app shows their
expected cost before running them. No principles index goes into AGENTS.md: it would be sent
on every request.

The same methods also become prompt-template kinds of the enhancer
(`crates/argus-proxy/src/enhance.rs`: `how`, `why`, `blast_radius`, `recall`, `verify`), for
users who type a plain request. Templates stay byte-stable and are chosen once per
conversation, so the prompt cache is unaffected.

### Phase 3 milestones

| # | Milestone | Done when |
|---|---|---|
| M3.1 | Work-item schema in `argus-store` with write constraints, and the board API | Unit tests for every constraint (cycle refused, orphan task refused, reasonless cancel refused); `GET board` on a fixture project |
| M3.2 | Board view in Argus.app (columns, drag and keyboard moves, card details) | Smooth with 500 cards (virtualised columns); moves persist across a daemon restart |
| M3.3 | Attachments as episodes, entity linking, date normalisation | A transcript with a file name and a deadline yields `MENTIONS` (inferred) and a dated episode; the text never reaches a prompt unframed |
| M3.4 | Elaboration with `--output-schema`, the draft gate, traceability | On a sample requirements file: questions shown, drafts approved in part, GAP rows listed; nothing stored before approval |
| M3.5 | Start issue: worktree, session, binding, automatic moves | A started card moves to in progress, to waiting on an approval request, to done after merge, each with its cause recorded |
| M3.6 | `argus init --skills` with the nine skills, and the enhancer kinds | Skills written, recognised, updated and removed without touching user edits; byte-stable templates (test) |
| M3.7 | AI-DLC import, export and read-only adapter | Round trip of a unit DAG and `traceability.json` through a board |

---

## Phase 4: graph engine and graph view

### 4.1 Engine upgrades, in priority order

Every algorithm stays a pure Rust function in `argus-retrieve::algo` (LadybugDB's `algo`
extension does not load on macOS arm64): data comes in through `GraphStore` (for example
`symbol_graph()`), results go back through `argus-store`, and everything computed is
`inferred` with the algorithm and commit as its evidence.

1. **Leiden communities with a hierarchy.** Replace plain Louvain (`algo::louvain`) with
   Leiden (Traag, Waltman and van Eck 2019): local moving, refinement into well-connected
   sub-communities (θ = 0.01, fixed-seed xorshift for determinism), aggregation on the
   refined partition, repeated for levels. Add Graphify's rules: re-split a community larger
   than 25% of the graph (with at least 10 nodes) or with cohesion under 0.05 (at least 50
   nodes); name a community after its highest-degree member, without a model. Store
   `Community` nodes and `HAS_MEMBER` edges (Community → Symbol, Community → Community) with
   `method = inferred`, `evidence = "algo:leiden@<commit>"`. The hierarchy gives the graph
   view its zoom levels.
2. **Incremental community upkeep.** Between full runs, a new node joins the most common
   community among its neighbours (Graphiti's rule); a full Leiden run happens when more
   than about 10% of nodes changed (threshold to tune on real repositories).
3. **Graph report.** Per index run: central nodes (top degree, file hubs excluded),
   surprising connections (cross-community edges ranked unresolved, then inferred, then
   static), import cycles (Tarjan's strongly connected components, cycles enumerated up to
   length 5), suggested questions, and a diff against the previous run. Exposed as an MCP
   tool, a page in the app, and the input of `argus-onboard`.
4. **Episodes and sagas** (shared with 3.2): Codex session turns become `Episode` nodes too,
   so facts, issues and tasks keep their source episodes and character ranges as evidence.
   This is the provenance backbone of phase 3.
5. **Time on architecture edges.** `DEPENDS_ON`, API, table and queue edges are closed with
   `expired_at` and `invalid_from_commit` instead of being dropped by `replace_edges`. That
   answers "when did this dependency appear", allows a graph diff per commit, and lets the
   graph view step through history. Memory facts get the future-tense date rules.
6. **MinHash-LSH candidates for deduplication**: 32 permutations in bands of 4, in front of
   the existing Jaccard ≥ 0.9 check with its number and identifier guard; for facts,
   requirements and issues, so the dedup stays fast on thousands of items.
7. **More rank-fusion arms**, keeping RRF's k = 60: `episode_mentions` (files and symbols
   read in recent Codex rollouts, which `argus-usage` already parses) and a breadth-first arm
   from the seeds.
8. **Per-worktree graphs and a semantic branch diff.** Each worktree gets its own graph,
   indexed incrementally by content hash. The Review view then shows symbols and edges a
   branch adds or removes and the communities it touches; two branches touching the same
   communities get a merge-order warning on the Worktrees map.
9. **Typed write constraints** for every new table (as in 3.3), checked in `argus-store`.
10. **Embeddings, only if measured to help.** An embedder with an HNSW index through the
    vector extension, added only if the benchmark shows BM25 plus graph missing files
    (`docs/CONTEXT_GRAPH.md` already says so).

Each item lands with a benchmark on the repositories `argus ab` uses: index time, pack
precision, and tokens per task at a fixed model and reasoning level. An upgrade that does not
help on those numbers is not switched on by default.

### 4.2 Graph view in the app

**Layout: a new crate `argus-layout`.** Pure Rust, no GPUI and no database, so it is unit
tested and runs either in the daemon or on an app background thread.

- ForceAtlas2 written from the paper (Jacomy et al. 2014): degree-weighted repulsion, LinLog
  attraction, gravity, adaptive per-node speed, Barnes-Hut quadtree (θ about 1.0 to 1.2).
  Positions as `f32` arrays, the quadtree in an arena, forces in parallel with rayon.
- Deterministic: initial positions placed by community, fixed seed.
- Incremental: existing nodes pinned, a new node placed at its neighbours' centroid, about
  50 local iterations.
- Layered DAG layout (rust-sugiyama, MIT) for call paths and the issue dependency graph.
- `fjadra` (MIT/Apache-2.0, a d3-force port) is the fallback if our FA2 underperforms.

**Data.** A daemon endpoint
`GET /argus/api/graph/view?root=&level=community|symbol|ego&focus=&limit=` returns nodes
`{id, name, kind, community, rank, degree, x, y}` and edges `{from, to, type, method,
weight}`. Positions are stored by `argus-store` in a `Layout` table keyed by (graph, commit,
level), so the view opens instantly and only changed nodes are laid out again.

**Levels of detail.**

1. The community map (about 200 nodes; edge weight = edges between two communities): the
   default view.
2. A community opened: its symbols.
3. An ego graph: the top results of personalised PageRank around the selected symbol.

**Rendering in GPUI** (one `canvas`, not one element per node):

- Prepaint: camera transform, culling through a spatial index (rstar), level-of-detail pick,
  label choice.
- Paint, in three layers: edges, nodes as rounded quads (instanced and cheap), labels.
- Edges batched into about six paths per frame by style, never one path per edge: solid for
  `static`, dashed for `inferred`, dotted for `unresolved`, each with a highlighted variant.
  Provenance is visible at a glance.
- One hitbox for the canvas and our own spatial picking; hover and click select, a side panel
  (virtualised list) shows the selected node's details and evidence.
- Labels only for the highest-ranked visible nodes (at most about 200), with shaped lines
  cached per label.
- The camera moves on springs; while a layout runs, positions stream in every ~16 ms with
  `request_animation_frame`; nothing animates when idle, and Reduce motion is honoured.

**Performance budget** (estimates to measure): 10k nodes and 30k edges at 60 fps on an
M-series Mac, at most about 5k visible edge segments per frame (edges under 2 px skipped,
aggregated when zoomed out), and a layout of 10k nodes settling in the background within a
few seconds in a release build. A `#[gpui::bench]` target holds the budget.

**Where it shows.** A Graph view per project (community map), the ego graph from any symbol
in a trace or review, the issue dependency graph on the board, and the community overlap of
two branches on the Worktrees map.

### Phase 4 milestones

| # | Milestone | Done when |
|---|---|---|
| M4.1 | Leiden with hierarchy, split rules and labels; Community nodes stored | Deterministic across runs; partitions at least as cohesive as Louvain's on the benchmark repositories |
| M4.2 | Incremental upkeep and the graph report (MCP tool and page) | Report under 1 s on a 10k-symbol graph; `argus-onboard` uses it |
| M4.3 | Time on architecture edges and the per-commit graph diff | "When did this dependency appear" answered from the store; no edge dropped silently |
| M4.4 | MinHash-LSH dedup and the new RRF arms | Same dedup results as today on the test corpus, faster on 10k items; pack precision not worse |
| M4.5 | Per-worktree graphs, semantic branch diff, merge-order warnings | Review shows added and removed symbols for a branch; overlapping branches flagged |
| M4.6 | `argus-layout` and the `graph/view` endpoint with the Layout table | Deterministic layouts in unit tests; a warm view opens in under 200 ms |
| M4.7 | GPUI graph canvas with three levels of detail | The bench target holds 60 fps at 10k nodes; provenance styles visible; keyboard and pointer navigation |

---

## Not planned

- A model writing graph edges as facts: extraction stays deterministic (Tree-sitter and the
  resolver); a model's suggestions stay `inferred` until confirmed.
- A second database, a vector service or Lance storage.
- Cross-vendor review panels: Codex is OpenAI-only; panels use the same model with
  different briefs.
- Argus sending prompts into a running interactive Codex session: it starts new sessions
  (3.5) and reads existing ones; it does not type into them.

## Open questions

- Where boards of folders that are not git repositories live (today a non-git folder is a
  project too).
- Whether issues sync with GitHub issues (and which side owns a field) or stay local.
- How much of an elaboration run's input can share a cached prefix across runs, to keep
  repeated runs cheap.
