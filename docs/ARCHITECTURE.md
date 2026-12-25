# Architecture and crate contracts

This file is the working contract for the code. `docs/PLAN.md` is the product plan;
this file says how the plan is cut into crates and what each crate promises the others.
The shared types live in `crates/argus-core/src/lib.rs` and the storage trait in
`crates/argus-store/src/graph_store.rs`. Read both before changing anything.

## Rules that never bend

1. **LadybugDB only.** No SQLite, no other database, no Python runtime, no external
   analyzer (LSP, SCIP, CodeQL).
2. **All database access is inside `argus-store`.** No other crate depends on or imports
   `lbug`. Other crates use the `GraphStore` trait.
3. **Every edge keeps its provenance**: `method` is `static`, `inferred` or `unresolved`,
   with a confidence, an evidence file and a line range. A guess is never stored as
   `static`. A call with several candidate targets is stored as `unresolved` (edge to a
   placeholder node, confidence 0); it is never resolved by picking one.
4. Results are snippets and line ranges, not whole files.
5. Tool and prompt text that goes to the model stays short and byte-stable.

## Crates and dependency order

```
argus-core      types, ids, vocabulary                         (no deps on other argus crates)
argus-index     scan, hash, git, tree-sitter extraction        -> core
argus-resolve   pure resolver: ResolveInput -> Resolved        -> core
argus-store     GraphStore trait + LadybugDB adapter           -> core
argus-usage     Codex usage parsing and reports                -> core
argus-profile   recorded profiles: read, tie to symbols, text  -> core
argus-filter    local checks and output reduction              (standalone)
argus-retrieve  index pipeline, traversal, evidence packs      -> core, index, resolve, store
argus-router    reasoning router v0 and v1                     -> core, store, retrieve
argus-session   prompt builder and session runner              -> core, store, retrieve, router, usage, filter
argus-mcp       rmcp stdio server, six tools, watcher          -> core, store, retrieve
argus-bench     benchmark runner, argus ab, AGENTS.md texts       -> core, store, retrieve, router, session, usage
argus-memory    long-term memory: retain, recall, pages, episodes -> core, store, retrieve, index
argus-projects  Codex sessions, worktrees, traces, git steps   -> core, usage
argus-providers AI providers: settings, keys, models, routes     -> core, projects
argus-board     issue board and its runs on every provider       -> core, store, projects, providers, memory
argus-agent     Reviewer agent and the loop for an API provider  -> core, store, projects, providers, memory
argus-chat      chats with Codex through its own server          -> core, projects
argus-proxy     daemon: proxy, rules, usage page, MCP over HTTP  -> core, store, retrieve, index, filter, mcp, memory, usage, router, projects, providers, board, agent, chat, profile
argus-wrap      `argus wrap` and the Codex hook                  -> core, filter, retrieve, proxy
argus-cli       the `argus` binary                               -> everything
```

## Data flow of one index run

```
scan(root) -> hash -> parse_file -> store.insert_parsed          (per changed file)
store.load_resolve_input -> argus_resolve::resolve -> store.replace_edges   (once per run)
```

Resolution is always repository-wide and always rebuilt from the staged call, import, fact
and schema sites, so an incremental run and a full run give the same graph.

## argus-index

```rust
pub struct ScannedFile { pub rel_path: String, pub abs_path: PathBuf, pub service: String, pub lang: &'static str }
pub fn lang_of(path: &str) -> Option<&'static str>;          // by extension
pub fn scan(root: &Path, service_depth: usize) -> Result<Vec<ScannedFile>>;
pub fn hash_file(path: &Path) -> Result<(Vec<u8>, String)>;
pub fn parse_file(rel_path: &str, service: &str, src: &[u8], hash: &str) -> Result<Option<ParsedFile>>; // None: unsupported
pub fn parse_python(rel_path: &str, service: &str, src: &[u8], hash: &str) -> Result<ParsedFile>;
pub fn parse_typescript(rel_path: &str, service: &str, src: &[u8], hash: &str) -> Result<ParsedFile>;   // .ts .tsx .js .jsx .mjs .cjs
pub fn parse_many(files: &[ScannedFile]) -> Vec<(String, Result<ParsedFile>)>;   // rayon; reads, hashes and parses
pub mod git {
    pub fn head_commit(root: &Path) -> Option<String>;                 // None outside a git repository
    pub fn changed_files(root: &Path) -> Result<Vec<String>>;          // modified, added, deleted and untracked paths, relative to root
}
pub mod facts { pub fn sql_tables(sql: &str) -> Vec<(String, bool)>; } // (table, is_write) for SELECT/INSERT/UPDATE/DELETE/JOIN
```

- `scan` honours `.gitignore` and also skips `node_modules`, `dist`, `build`, `.venv`,
  `venv`, `__pycache__`, `*.d.ts` and `*.min.js`. Languages: `.py` is python; `.ts`,
  `.tsx` are typescript; `.js`, `.jsx`, `.mjs`, `.cjs` are javascript.
- When the root is a checkout, another checkout inside it (a worktree, a clone) is left out; a
  submodule stays (`checkout.rs`). The service of files at the top is called like the folder of the
  main checkout, so a worktree has the ids of the checkout it belongs to.
- Qualified names. Python: dotted module path (`work_svc.service.TaskService.create_task`).
  TypeScript/JavaScript: the file path without extension, with `/` replaced by `.`,
  then the symbol path (`web_gateway.src.routes.getOrderHandler`, `notifier.src.audit.AuditLog.recordDelivery`).
  A file named `index.*` drops the `index` segment, like `__init__.py`.
- Every file gets a `module` symbol. Symbol ids use `argus_core::symbol_id`.
- `SymbolRec.body` holds the definition's source text, cut at 4,000 bytes on a char
  boundary. Empty for modules.
- `is_test`: Python as today; TS/JS when the file is `*.test.*`, `*.spec.*` or under
  `__tests__/` or `tests/`, or the call is inside `describe`/`it`/`test` (the arrow
  function passed to `it("name", ...)` becomes a function symbol named after the test).
- Call sites: `receiver` is `""` for a bare call, `"self"` for `self`, `cls` and `this`,
  otherwise the receiver text cut at 80 chars. `new Foo()` is a bare call to `Foo`;
  `new Foo().bar()` has receiver `Foo()`.
- Import sites: see the doc comment on `ImportSite`. `require("./x")` and
  `import x = require("./x")` are namespace imports (`name = "*"`).
  `export { a } from "./b"` is recorded as an import of `a` (re-exports are followed one
  step by the resolver). Go: every import is a site, and so are the `module` and `replace` lines of a
  `go.mod` (`go.rs`).
- Fact sites (`argus_core::fact`). `literal` is true only when the key is a plain string
  literal with no interpolation.
  - `api_expose`: Flask `@app.route("/x", methods=[...])`, `@bp.get("/x")`; FastAPI
    `@app.get("/x")`, `@router.post("/x")` (with the prefixes that the router has in the same
    file: its own, and those of `include_router`, `register_blueprint`, `mount` and `Mount`);
    `add_api_route`, and `Route("/x", handler)` of Starlette; Express
    `app.get("/x", handler)`, `router.post("/x", mw, handler)` (the fact belongs to the
    handler symbol when it is a named function in the file or an import, otherwise to
    the enclosing symbol); NestJS `@Controller("prefix")` with `@Get(":id")` and friends.
  - `api_mount`, `api_router` (Python: `python/routers.rs`): a router of another file or one that a
    function makes gets a prefix (detail `replaces`: in place of its own), or a function is given a
    router (detail `given`); on which router something is registered (`books` a variable, `create()`
    made by a function, `add_routes(app)` given to one, `Books().router` held by a class) and whether
    that serves anything by itself (`literal`); and what a router is for the routes that other files
    register on it: its prefix there, and what they can mount.
  - `api_by_folder`: a method that a file answers because of its folder (Next.js, SvelteKit;
    `typescript/folders.rs`). The key is the way of the framework (`argus_core::folders`), not the
    path: that needs the project around it. On the exported function; `target` names one that is
    imported (`list`, `books.list`). `literal = false` for each name that is only given to a wrapper:
    a function of the file, or an imported name, of which the resolver sees whether it is a function.
    A constant that answers (`export const POST = withAuth(...)`) is a symbol of kind `function`; a
    value that can be no function (a text, a number, an object) answers nothing.
  - `web_project`: what a `package.json` or a settings file says about such a project: that it
    depends on the framework, the `basePath`, other endings of route files (`argus_core::project`).
  - `api_call`: `requests.get/post/...`, `httpx.get/...`, `session.get/...` when the
    first argument looks like a URL or path; `fetch(url, { method })`,
    `axios.get/post/...`, `axios({ url, method })`, `http.get`. The key is the URL as
    written; for a template or concatenation, write the pieces with `${}` holes
    (`${BASE}/orders/${id}`) and set `literal = false`. Also the key of `useSWR("/orders", fetcher)`,
    with `literal = false`: the fetcher sends the request.
  - `db_read` / `db_write`: table names from SQL in string literals (`SELECT ... FROM t`,
    `JOIN t`, `INSERT INTO t`, `UPDATE t`, `DELETE FROM t`), via `facts::sql_tables`.
    Prisma `prisma.order.findMany()` reads `order`; `create/update/delete/upsert` write it
    (`literal = false`, because the table name is derived from the property). A string counts
    when it gets to a call that runs SQL (`run.rs`), not when it is only data. A call on an object
    (`owners.save(owner)`, `Plant.objects.filter()`, `session.add(x)`, `select(Leaf.id)`,
    `leaf.state = "old"` on a loaded row, `Repository<Leaf>`) has
    `detail = "by_object"`, no key, and the class of the object as its `target`; `literal` says
    whether the source writes what the object is. The table is the one of that class.
    Where the fact holds only when a file describes the table, `detail` says so
    (`argus_core::described`): a word that a helper turns into a name, and SQL in small letters
    that nobody is seen to run.
  - `table_model`: SQLAlchemy `__tablename__ = "orders"`, Django `db_table = "orders"`,
    TypeORM `@Entity("orders")`, on the class symbol.
  - `queue_publish` / `queue_consume`: pika `basic_publish(exchange=..., routing_key=...)`
    (queue name = routing key when the exchange is `""`, kind `queue`; otherwise the
    exchange, kind `exchange`), `basic_consume(queue=...)`; kombu/celery
    `@app.task(name=...)` is a consumer and `send_task("name")` a publisher; amqplib
    `channel.sendToQueue("q", ...)`, `channel.publish("ex", "key", ...)`,
    `channel.consume("q", handler)` (the fact belongs to the handler when it is a named
    function); NestJS `@EventPattern("x")`, `@MessagePattern("x")` consume and
    `client.emit("x")`, `client.send("x")` publish (kind `topic`).
  - `inherits` / `implements`: class bases, `extends` and `implements`.
  - `reference`: an identifier that names a function or class and is passed as an
    argument or used as a decorator without being called.
  - `default_export`: on the symbol a TS/JS file exports as default
    (`export default function f`, `export default class C`, `export default f;`).
  - `bound`: what a name means on one line of a symbol, where it is not simply the one
    function or class of the file called like it (`names.rs`): a parameter or another local
    value, an import, one of several, nothing of the file, or the id of the symbol meant. In
    Python, TypeScript and JavaScript the scopes of the language decide. In the languages of
    `names/blocks.rs` only bare calls are looked at, and a file is read a second time for it
    only when a called name is also written where it is no call.
  - `typed` / `field` / `returns`: the type that the source writes for what a member is called
    on. Java, Kotlin, C#, Go, Python, TypeScript/JavaScript and Rust (`receivers/`, `names/`).
    `typed` is on the calling symbol and the line of the call: the first name of the receiver,
    and its type (`OwnerMapper`) or what gives it (`Store::open()`). `field` is on a class,
    `returns` on a function, with the wrappers around the type (`Result`, `Promise`). None is
    written for a type that no repository has (numbers, text, lists), for a variable that is
    set to two types, or where no call asks for it. **They are for the resolver alone**:
    no edge, no search, no pack and no text has them (`argus-retrieve/tests/resolver_facts.rs`).
  - For SQL, `literal` describes the table name: a table written out in a template
    string or f-string that interpolates only values is still `literal = true`.

## argus-resolve

```rust
pub fn resolve(input: &ResolveInput) -> Resolved;   // pure and deterministic; output sorted
```

- **Imports.** Python rules are the ones in the original `Store::rebuild_edges`
  (dotted suffix lookup, relative imports), in `python_modules.rs`. A file is found by its last
  name only from a folder that can be on Python's path, and of several files that fit only one
  whose root folder the importer is in, a `src` beside it, or an installed project of the same
  service. It is certain when nothing else can be meant, and a guess otherwise. A module of the
  standard library is a file of the repository only beside the script, and one that can only be
  installed is none. TS/JS: a relative
  specifier is tried as written, then with `.ts .tsx .js .jsx .mjs .cjs`, then as a
  directory with `index.*`; a bare specifier is external. A resolved import gives an
  `IMPORTS` edge File -> File, `static`, confidence 0.90.
- **Calls on a value of a written type** (`typed.rs`, `types.rs`). `mapper.map(x)` with
  `private final OwnerMapper mapper` goes to the `map` of `OwnerMapper`, before any name is
  matched. The type of the first name is followed field by field and call by call
  (`self.store.open()?.load()`), then to the member of the last type or of a base of it.
  - `static` (0.90, in the same file 0.95) only when the type is written and each step is
    found without a guess: the file itself, its package or namespace, an import, a path.
  - `inferred` (0.50) when a type was found only because one class of the repository is called
    so, or through a step that is not read (a `pub use` of Rust).
  - The method of an interface or a trait gets the link, and a second one, `inferred`, goes to the
    method that runs when exactly one class outside of the tests implements it. Only for a value
    whose type is the interface or an abstract class, and only from the classes below that type:
    a value of a class that can be made runs what that class has, and `super` has no second link.
    A Python `Protocol` and an interface of TypeScript need no class to name them, so when another
    class outside the tests has a method of that name, there is no second link.
  - Two types fit -> `unresolved`. A type of a library -> external: such a call is no longer
    given to a function of the repository that has the same name.
  - A known type without the member: in Kotlin, C# and Rust it can be added from outside (an
    extension, a trait for any type), matched by name -> `inferred`. In Python, TypeScript and
    JavaScript an attribute can hold a function: external, or `unresolved` when the repository
    has two or more functions of that name.
  - Rust: the method of the type itself comes before the one of a trait. `PathBuf::from(x)` and
    the other conversions of a type the repository only gives traits to are the library's.
  - The answers for a type and a name are kept for the run (`Typed::has`, `Typed::added`): many
    calls ask the same, and a name such as `fmt` has thousands of members.
  - Which type a name means is the rule of each language: packages and imports (JVM),
    namespaces and `global using` (C#), folders and the module path of `go.mod` (`go.rs`;
    guessed from the imports by `go_modules.rs` only where no `go.mod` covers the file),
    crates and modules (`crates.rs`, with the names in `Cargo.toml`), imports (Python,
    TypeScript, with the names in `package.json`).
- **Other calls.** `self` receiver -> method of the same class (static 0.95); bare name -> the
  callable of the same file that is in reach there (static 0.95) or imported name (static
  0.90), as a `bound` fact says, and without one the only callable of the file with that
  name. A parameter or another local value is no static call, unless the file says which
  function a variable holds (`read = load`, `_, load = make()`); an import takes only what
  stands at the top of its module; receiver that is an imported module -> callable in that module
  (static 0.90); receiver that names an imported or same-file class (`Repo()`, `Repo`) ->
  its method (static 0.90). Otherwise repository-wide by name: one candidate -> `inferred`
  (0.50 bare, 0.40 with a receiver); several -> `unresolved` to the placeholder
  `unresolved_id(name)`; none, or a too-common method name on a receiver -> external
  (counted, not stored). In Go a bare name is looked for in the same folder and in packages
  imported with a dot only, and `tax.Rate()` in the one folder the import of `tax` leads to
  (`go.rs`, static 0.90; into another module of the repository without a `replace` `inferred`
  0.40). A package that is none of the repository is external. `go.rs` is the one place that
  says which folder an import is; the calls on a value of a written type ask it too. A TS
  default import resolves to the target file's default export when the indexer marked one,
  otherwise to the callable with the alias name.
- **Facts.**
  - `api_expose` -> ApiEndpoint node (`endpoint_id(method, route)`, name `"GET /orders/{}"`,
    service of the handler) and `EXPOSES_API`; `static` 0.90 if literal, else `inferred` 0.50.
  - `api_mount` -> no edge of its own: the routes of the router it names get its prefix
    (`mounts.rs`), from the innermost router outwards. A file with several routers says on which
    one a route or a mount is registered (`api_router`); without that it is a guess. So is a route
    on a router that serves nothing by itself and that nobody is seen to mount.
  - `api_documented` -> the same for a route that stands above its handler, under the prefixes of
    the `api_mount` facts that name the handler. Named by none while others of the service are:
    nothing. A router that is not found: the path as written, `inferred`. Paths of Rust are followed
    through the `mod` declarations to the file (`targets.rs`), and are `static` then. In Python, with
    the router as target: the route that it has too when another file mounts that router itself.
  - `api_by_folder` -> the same for a route that the folders make (`folders.rs`), when
    `web_project` facts or an import say that the folder is in a project of the framework;
    otherwise nothing. The rest of a path is `{...}` (`argus_core::REST`) and matches one segment
    or more. Two projects that serve the same method and route have an endpoint each
    (`endpoint_id_in`); all other ids stay `endpoint_id`. Facts with `literal = false` of one export
    count only when they name one function between them.
  - `api_call` -> match the normalized path against exposed endpoints segment by
    segment (`{}` in the declaration matches any segment; methods must agree unless
    either is `ANY`). What stands in front of the path (`routes.rs`, `Front`) says whose endpoints
    count. Nothing: those of the program the call is written in (the nearest `package.json` or
    project around a script), and in a program that goes by folders and has none, not those of
    another such program. `${basePath}`: the same, with the base path of the settings in front; any
    other hole: both readings, open when both fit. A host of the internet: no `{...}`, and the
    others stay open. A route with `{...}` counts only when no other fits, and within one program
    that goes by folders the closest route does (a written segment before `{}` before `{...}`).
    One endpoint -> `CALLS_API`, always `inferred` (0.60 when the call
    is literal, else 0.50): a URL path is a name match, not proof. Several ->
    `unresolved` edge to a placeholder ApiEndpoint (`unresolved:GET /x`, kind
    `unresolved`). None -> external, counted under `"CALLS_API/external"`, not stored. A
    route that only a test registers is left out for a caller that is no test; when it stands in
    for a host on the internet, the edge is `unresolved`.
  - `db_read` / `db_write` -> DbTable node and `READS_FROM` / `WRITES_TO`; `static` 0.90
    if literal, else `inferred` 0.50. The table is looked for among those the files describe
    (`tables.rs`, `near.rs`): first those of the same service, then those of a service that
    holds nothing but a database (`shared.rs`), then all others, which are at most `inferred`,
    as is one of several. A schema in front of the name must fit (`auth.users` is not
    `public.users`). What no file describes gets a node for its name, with an empty `kind`.
    A fact `by_object` takes the table of its class, also through a repository class that names
    it; without a class that has a table there is no edge.
    With `counts_if_described` the use is `inferred`, and left out (external) when no file
    describes the table. With `sure_if_described` (Python: a call named as one of a database library,
    `cur.execute`, in a file that imports none) it is `static` only when a file describes the table.
  - `table_model` -> the class gets `READS_FROM` and `WRITES_TO` to its table (`static`
    0.90). Any symbol with a stored `CALLS` or `REFERENCES` edge to that class gets
    `READS_FROM` the table as `inferred` 0.50 (read or write is not known).
  - `queue_publish` / `queue_consume` -> Queue node and `PUBLISHES` / `CONSUMES`; `static`
    0.90 if literal, else `inferred` 0.50.
  - `inherits` / `implements` / `reference` -> in Java, Kotlin, C# and Rust the base of a class
    is looked for by the same rules as a written type. Else looked up like a bare call but against
    classes and interfaces (any symbol for `reference`): same file `static` 0.95,
    imported `static` 0.90, single repository-wide match `inferred` 0.50, several
    `unresolved` (not stored for `reference`), none external.
- **Databases** (`schema.rs` and its folder). `schema(files, sites)` replays what the migrations,
  schema files and model classes say into `Resolved.schema`: which files belong to one database and
  in which order they run (`order.rs`), what each statement changes (`replay.rs`), which schema file
  describes the database of the migrations next to it (`beside.rs`), which migrations belong to the
  classes of another service (`apart.rs`, by the imports of `env.py`, or as a guess by the names
  alone; never when the columns differ), and which class stands for which table (`models.rs`). Each
  table is a DbTable node, `kind` is the id of its database. A foreign key is `REFERS_TO`: to a table of
  its database, or else of the same service. The key of a class may also lead to a database the services
  share, as a guess. `no_tables` says why a name the code uses is none: a view, renamed, dropped, or made
  only by a file nobody runs.
- **Derived edges.**
  - `TESTED_BY` symbol -> test, for every stored non-unresolved `CALLS` edge from a test
    symbol to a non-test symbol, with the call's provenance.
  - `DEPENDS_ON` service A -> service B (A != B) when A has a non-unresolved `CALLS`,
    `IMPORTS`, `INHERITS`, `IMPLEMENTS` or `REFERENCES` edge into B; when A calls an
    endpoint B exposes; when A consumes a queue B publishes; when A reads a table B
    writes. Provenance is that of the strongest underlying edge, but through a table at most
    `inferred` 0.60: two services can each have a table of that name.
- One edge per (from, to, type): the highest confidence wins. Self edges are dropped.
- `stats` counts stored edges by `"TYPE/method"` plus `calls_external` and `imports_external`.
  `calls_dropped` says by name which of the external calls were left out only because their
  name says too little.
- **What is never matched by a name alone** (`dropped.rs`, `reach.rs`): a name under four
  letters, a name that classes of every kind have (`get`, `run`) and a member of the language's
  standard library, on an object of unknown type (`dropped_name(lang, name)` is the rule, for
  answers too); Python and JavaScript/TypeScript with each other; a test symbol from production
  code; a name the source shows to be something else (a built-in object, a function of an
  imported library).

## argus-store

`LadybugStore` implements `GraphStore` (`pub type Store = LadybugStore` is kept).
`LadybugStore::open(path)` creates the schema, records `schema_version` and tries
`LOAD fts`. Schema version 2 follows `docs/PLAN.md` section 4 with these additions:
`File` and `Symbol` keep `service` and `file_path` columns for cheap lookups; staging
tables `CallSite`, `ImportSite`, `FactSite` and `SchemaSite` hold what the indexer extracted;
`UsageRecord` and `HandoffNote` hold the usage log; timestamps are INT64 unix seconds.
Every relationship table except CONTAINS has the columns
`confidence DOUBLE, method STRING, evidence_file STRING, start_line INT64, end_line INT64, commit STRING, created_at INT64`.
A database that never holds a graph, such as the usage log, keeps version 3
(`Store::open_records`), because none of its tables changed since and 0.1.0 refuses a higher one.
An older schema version is migrated by dropping and recreating the graph tables (they
are rebuilt by the next `argus index`); usage and handoff tables are kept. A kept table
that gained columns after its first release gets them added (`ADDED_COLUMNS`), and rows
written before read the default: v0.0.2 added `UsageRecord.rule_stats` and `monitor`
(JSON strings of counts, written by the proxy), `removed_tokens_sent` and
`added_tokens_sent`. Schema version 4 holds the databases the files describe
(`argus_core::schema::Schema`, `databases.rs`): `SchemaSite` has one row for each statement or
model class, with its operation as JSON, and `FactSite.target` the column a fact is about.
`DbTable` gained `database` (the id of its database, "" for a table only code names; a node
lookup gives it as `kind`), `def` (the table as JSON, "" when no file describes it) and
`comment`. `DbSchema` has one row for each database: its name, its source, the order of its
tables, its enums and what could not be read. `replace_edges` writes them from
`Resolved.schema` and `GraphStore::schema()` reads the same value back. A table or database
that did not change keeps its row, because LadybugDB does not use the place of a deleted row
again. `GraphStore::get_usage(id)` reads one record, which the proxy uses to
continue a conversation's counters after a restart.

`Store::open` refuses a database with a higher version than it knows. 0.1.0 does so too: it writes
into no graph of version 4, and the graphs it makes itself have version 3, so each is made again
as a whole when a later Argus opens it, whatever the record of the rules in it says.
`Store::open_records` is for a database that never holds a graph, the usage log: it keeps version 3,
so the daemon of 0.1.0 starts when an update is taken back.

`GraphStore::copy_code` (`copy.rs`) writes the graph to a new file for another checkout of the same
repository, also while it is open and being read. The write lock is held and the log written back
while `/bin/cp` copies the file (a clone on macOS): a process that closes any handle of
the file itself loses its lock. The copy has no usage, notes, facts, pages, commits and runs, and
says that its last run did not finish, so the index run behind it makes every edge again.
`argus_retrieve::start_from_copy` decides when that is worth it.

## argus-usage

Parses Codex token usage (`codex exec --json` event stream and `rollout-*.jsonl` session
files) into `TokenUsage { input_tokens, cached_input_tokens, reasoning_tokens, output_tokens }`,
builds `UsageRecord`s, and aggregates them into a report: per level and overall, tasks,
attempts, escalations, success rate, tokens by class, cached share of input, and cost
from a configurable price table. No database access; callers persist through `GraphStore`.

It also reads what replaying a session needs: `rollout_items` (tool calls and their
outputs), `rollout_files` (the session files of the last days, archived ones included),
`rollout_requests` and `rollout_cwd`. `compare_arms` compares the proxy's two arms
(`proxy`, `proxy-holdout`) by per-session medians with `bootstrap_median_diff` (95%
interval, 2,000 resamples, xorshift64* with a fixed seed), and only from 30 sessions per
arm (`MIN_ARM_SESSIONS`); `bootstrap_interval` is the same resampling for any statistic,
which `argus ab` uses for its interval clustered by task. `proof.rs` answers "Does Argus save?"
from the stored records, without a database: it compares conversations (with their copies and
sub-agents) that a coin put into two groups, within the same model and the same share held out,
measures what Codex looks up again after a compaction (`working_map`), does the same for the lines
that are tested (`focus_line`, `batch_reads`), says what thinking costs (`thinking`) and adds up what
Argus removed and added (`calculated`). `prices.rs` has what a cached and an output token cost against a
new one, by model, for the thinking and the what-if tables. `proof.rs` also writes the sentences of every answer, so the page, the
app and `argus report` say the same. `compare_arms` is kept for the status of older apps. Sessions
of Codex's background requests (`proxy-background`) are in neither arm, and `background_session` and
`background_thread_source` tell such threads apart in rollouts and turn metadata.

## argus-filter

Runs the configured or auto-detected lint, type and test commands for a repository and
reduces their output to failures: file, line, rule or test name, message, and a short
excerpt. Adds the `git diff` hunks of the files named in failures. Reports raw and
filtered sizes so the saving can be measured. Never drops a failing test.

- Parsers, one per tool (`parse/`): pytest, cargo (rustc, clippy, libtest and nextest,
  suites counted), jest, vitest, tsc, eslint, pyright, mypy, ruff and flake8, and since
  v0.0.2 go (`go.rs`: go test text and `-json`, go build, go vet, panics), golangci-lint
  (`golangci.rs`), Maven (`maven.rs`), Gradle (`gradle.rs`, Kotlin diagnostics included)
  and gcc/clang (`cc.rs`, linker errors included; last when the tool is not known,
  because its diagnostic line is the most generic). When the tool is not known, every
  parser runs and their failures are merged; a parser that owns a file type (C sources,
  JVM sources) drops the generic readers' duplicates of its lines.
- `filter_for_proxy(tool, text, opts) -> ProxyFiltered`: the proxy's entry. Beside the
  failures and the text it says whether a parser recognised the output, whether the
  tool's own closing line is in it (`closed`), whether anything but the tool's epilogue
  follows that line (`trailing`), and how many failures the tool counted or a line said it
  had that no parser read (`unparsed`). With `keep_warnings`, warnings are kept, grouped by
  rule with every location (`format::group_by_rule`), and never capped. `argus check`
  (`filter_output`, `filter_with`) is unchanged by these: its output stays byte-identical.
- `normalize_terminal` (escape codes removed, carriage-return redraws applied, trailing
  blanks trimmed), `strip_ansi`, and `collapse_repeats` (`repeat.rs`: a run of 3 or more
  identical lines of 8 or more characters becomes the line and
  `argus: the line above repeats N more times`). Each is idempotent and returns the input
  itself when nothing changes.

## argus-retrieve

- `index_repo(store, root, opts) -> IndexReport` and `reindex_stale(store, root) -> usize`
  (the pipeline above; the only place that calls both the indexer and the resolver).
- `impact(store, ids, opts) -> Impact`: who is affected by a change, walking dependency
  edges backwards (`EdgeType::from_depends_on_to`), bounded by depth and node cap, with
  the path provenance (lowest confidence and weakest method on the path).
- `trace(store, id, direction, depth) -> Trace`: call paths with line references.
- `dependencies(store, id) -> Deps`: upstream and downstream edges with provenance.
- `evidence_pack(store, task, opts) -> EvidencePack`: seeds (BM25 plus exact and prefix
  name matches), expansion, ordering (score, hops, confidence), compression (signature
  and doc first, bodies for the top symbols, merged line ranges), token budget
  (tiktoken-rs, default 6,000).
- `architecture(store, service) -> Architecture`: services, their dependencies, APIs,
  queues and tables.
- `near_tables.rs`: pure functions over two states of the stored schema: the tables that are new
  (`added`), the old ones each is compared with (`old_tables`), and those in the order of how much
  of the rare words of name and columns they share (`closest`). An order and no verdict.
- `ontology.rs`: the vocabulary (`RELATIONS`: what each edge type connects and how to say it)
  and the rules that derive facts (`RULES`). A `Derived` carries its premises and is certain
  only when every one is `static` and the code on both sides of a table surely means the same
  one (`Tables::same_for`, the one place that decides it); `check(fact, store)` looks each of them
  up again. Nothing derived is stored.
- `ask(store, question, opts) -> Answer` (`ask.rs`, `ask/`): a question of a fixed form,
  answered from the graph without a model: certain, maybe and unknown rows in groups of their own, each with its place
  and its chain. A question that fits no form is refused with the list of forms. Same graph,
  same question, same bytes. `names.rs` says what a name can stand for. Guide:
  [ONTOLOGY.md](ONTOLOGY.md).
- `same::same_code(store, root, files, opts)` (`same.rs`, `same/`): functions of some files that
  repeat one of another file. It reads the functions from disk with `argus_index::wording` (a
  function as a row of words, with the variables told apart from names from outside) and keeps them
  in the memory of the process, by the content hash the graph has for each file. Without
  enough time it answers `None` and reads on, so that the next call is quick. No table was added
  for it. `now` gives a found pair with the lines of today, or nothing when it is gone: the proxy asks
  before it tells one. `nearest` gives the closest old functions for the Reviewer, however far they
  are, and `nearest_tables` the closest old tables, in the order of `near_tables::closest`.

## argus-memory

`recall(store, query, opts, embedder) -> Recall` fuses the keyword, entity, recent and
optional vector arms by rank. The recent arm only re-ranks: a fact that no
query-dependent arm returned is withheld unless `RecallOptions::admit_recent_only` is set
(explicit recall by a person or the agent sets it; injected packs do not), and
`Recall::recency_only` counts those facts in both modes. A fact linked to more than
`MASS_LINKS` (200) nodes is never returned by the keyword, entity or vector arm
(`Recall::mass_skipped` counts them), and the entity arm orders facts by
`shared / sqrt(links)`. `ingest_commits` stores a commit that changes more than
`MASS_FILES` (200) files with no links and the tag `mass-commit`.

`retain(store, input, now) -> Retained` folds a repeat into the stored fact only when
`dedup::same_fact` holds: after a guard that compares numbers, identifiers (with their
case) and negations, the texts normalize equally or reach a character-3-gram Jaccard of
0.9. The id of a new fact is built from its exact text. Nothing in `argus-memory` calls a
model.

An `Episode` says what a run or a review was about and how it ended; later briefs show the
ones that share files, contexts or rare words. A project keeps its newest ones, and
`forget_episodes(store, project_id, of)` removes those of an issue or a review that is
deleted.

## argus-providers

The four AI providers (`desktop/DESIGN.md` section 10): which one can be used now, which
model does what, and the API keys.

| Module | Role |
|---|---|
| `file.rs`, `secrets.rs` | `providers.json` and `secrets.json`. A key is kept with the address it was given for and goes to no other. A file that cannot be read is said on the page and never written over without a copy |
| `cli.rs` | Finds `codex` and `claude` and asks each whether it is signed in. A Codex with `CODEX_API_KEY` or a model provider of its own needs no sign-in |
| `model.rs`, `route.rs`, `talk.rs` | The words of the contract, which model does a piece of work and why, what a talk over an API is asked with and what is heard of it |
| `catalog.rs`, `api.rs` | The models of a provider, the endpoints, and why a provider cannot be reached, in plain words |
| `outbound.rs` | The one client for calls that leave this computer: the proxy's upstream, `argus update`, the providers. It trusts the system's certificates (the macOS keychain) and uses the proxy of `argus_core::outbound`: a variable, else the Mac's setting (`scutil --proxy`), never for a local address. A test checks that no other file makes a client for the internet |

What a CLI said holds for 5 minutes when it can be used and for 10 seconds when it cannot,
so a sign-in is seen soon.

## argus-router

`route(store, task, cfg) -> Route`. v1 uses `argus_retrieve::impact` from the BM25 seeds:
one file -> low, several files in one service -> medium, more than one service -> top.
Safety rule: unresolved edges or low-confidence (inferred) paths around the seeds raise
the level by one. No seeds -> top. `Level::escalate` gives the retry level.

## argus-session

Builds the prompt as `STABLE_PREFIX` (a versioned constant, byte-identical across
sessions) + evidence pack + latest handoff note + task, starts one session per task at
the routed level (Codex by default, behind a `SessionRunner` trait; `--dry-run` prints
the prompt and command), runs the local checks, retries one level higher on failure,
writes a `UsageRecord` per attempt and a `HandoffNote` at the end.

## argus-mcp

rmcp stdio server exposing `search_code_context`, `trace_execution_flow`,
`analyze_change_impact`, `find_dependencies`, `get_relevant_source` and
`get_architecture_context`. Every result carries the indexed commit. Before answering,
files that changed since they were indexed are re-indexed. The server process owns all
writes, including the file watcher.

## argus-board

The issues of a project, their contexts, and the runs of a model on them
(`desktop/DESIGN.md` sections 8, 10 and 11). What it needs of the daemon comes through its
`Host` trait; its records are `AppRecord`s of `argus-store`.

| Module | Role |
|---|---|
| `lib.rs`, `model.rs`, `rows.rs` | The endpoints, the checks of what they are given, the records |
| `route.rs`, `start.rs`, `prompt.rs` | Which model does a run, what it is told (brief, issue, what was said since with another provider) and where it works |
| `cli.rs`, `codex.rs`, `claude.rs`, `events.rs` | How each CLI is called, and its output lines read as one kind of event |
| `run.rs`, `follow.rs`, `ask.rs` | The runs that are going on and their stop (a CLI's process with its family: `family.rs` of `argus-core`), following a CLI's run, asking an API through `Host::ask` |
| `steps.rs`, `talk.rs`, `job.rs` | The run as rows of the issue's conversation, and what is kept at its end: the answer, the plan, the thread, the episode |

A conversation has one row per message, reasoning, tool call and run, written when it is
done; `after=<seq>` gives the rows behind it and the earlier ones that changed since.

## argus-agent

The Reviewer (`desktop/DESIGN.md` section 9). `claims.rs` looks up the files, lines and names
that a finding, a summary or a chat answer mentions, in the version under review and its diff,
without the graph and without a model. The result is stored with the review and shown to the
person. The model never hears of it, and no finding is dropped for it. Names past the first 40 of a
text are counted as `not_looked_at`.

`repeats.rs` asks the host for what a folder had already that comes closest to the functions and tables
a change adds (`Host::nearby`), and puts those that stand in the version under review into the
first message, as candidates to judge. Without a graph, or when it fails, the review starts without.

## argus-chat

Chats with Codex (`desktop/DESIGN.md` section 14): one `codex app-server` for the daemon, and what is known of
each chat, in memory. What it needs of the daemon comes through its `Host` trait.

| Module | Role |
|---|---|
| `lib.rs` | `Host`, `Chats` with its endpoints, and which chat hears what Codex says by itself |
| `server.rs` | The process: lines of JSON to and from it, a time limit for every request, whether it is there at all when an answer is missing, its end |
| `codex.rs` | Which process there is: when one is started, again or not, and what it says of itself (sign-in, models, settings, the hook) |
| `api.rs` | The endpoints. What changes a chat goes one after the other; no lock is held while Codex is asked |
| `thread.rs`, `items.rs` | The state of a chat, and Codex's items as rows |
| `questions.rs`, `command.rs` | What Codex asks, with the answer it gets for each choice; a command as the user may trust it |
| `access.rs` | What Codex may do: a level of Argus in the words of Codex, with the user's settings and a company's rules; the level that Codex's answer stands for; and what settings in a folder would do that nobody has decided about |
| `stored.rs` | What is read of a chat that is not open here, and whether another Codex has it open |

An event of a process that was replaced does not count any more. A turn that was started, a message into a turn and its
end can cross on the way: the row of a message is found by the id it was sent with, and a turn that Codex says is over is over.
An agent has a thread of its own, which Codex names only in an item of the thread it works for, at times after its first turn has
begun. So every thread with a turn is kept, and that item says whose it is.

## argus-proxy

The daemon (`server.rs`) and the decisions it makes on each Responses request.

| Module | Role |
|---|---|
| `server.rs` | HTTP: the proxy, the page and its API, MCP over HTTP. Settings and `daemon.json`, conversations and their usage records (restored after a restart), the holdout bucket, the retry after a refused request, cold restarts, the periodic recovery check and demotion, the fixed-prefix tool registry, request traces in memory |
| `responses.rs` | One request body: the history of tool calls (shell, code-mode script, patch, other tool; whether each may change files), the frames around an output (`Exit code:`, `Wall time ... Output:`, a JSON object, exec results as JSON lines), and `transform`, which rewrites tool outputs and adds packs in conversation order |
| `models.rs` | Codex's list of models on its way back: `with_limit` writes the compaction limit into the bytes of the list where a model takes it, `status` says how it stands and in which words |
| `session.rs` | What one conversation remembers: each item's decision, replayed first; the rule chain for a new item; follow-up judging (`judge`); the cache-break comparison (`compare_prefix`); the ledger of hash prefixes and rule ids, and the text of each pack still inserted, kept with the record; `begin_request` and `revert_new` for the retry; `shadow_decide` for replays |
| `notes.rs` | The three notes Argus can add besides packs, with their settings (`working_map`, `focus_line`, `batch_reads`): the map of the work, right behind the summary of a compaction, and two lines behind the first message, which come again behind each summary. Each is decided once, at its anchor, and replayed from the ledger. Also the windows: what Codex reads and searches again in the 20 requests after a compaction, and how much it thinks, with and without a map |
| `notes/behind.rs` | The notes behind a tool output (`table_notes`, `duplicate_notes`): the old tables closest to one an edit just added, the names of all tables at the first look at a database, and functions written twice. What is new is told by comparing the schema after the last index run with the one before it; nothing is read while the run id of the graph stays the same. Also what became of it (`Told`), looked at again with every new state of the graph. |
| `notes/made.rs` | What the patches of a conversation made or changed, for the map: the names the graph has at the lines they added, and the tables of a file, whether SQL, a model class or a migration makes them |
| `notes/beside.rs` | The slow part of the notes behind a tool output, worked out beside the requests: a request takes only what is ready |
| `profiles.rs` | Recorded profiles a person imported: reading the file, what is taken out of it before it is stored (folders, arguments, the computer), the two records of a profile and their limits, the boxes of the flame graph, and what Codex is told about where the time goes, or why nothing (`Why`). The heads are in memory, so a request never waits for the usage store. `session.rs` decides whether a message hears of it (`profile_notes`) and puts it into the message's pack |
| `caller.rs` | Which program sent a request. What has a model work, answers its question, changes a repository or spends money is refused to a program that runs in macOS's sandbox, and to Codex itself, whose network proxy passes on what a command asks for: a command of Codex reaches the daemon when the user gave it the network, and must not say yes to itself |
| `brief.rs` | What a run on an issue is told first: evidence pack, remembered facts and earlier runs, in the frame of a pack, which nothing inside it can end; a message that holds that frame gets no pack, and the next one at most a follow-up |
| `rules.rs` | The fourteen rule ids, their kinds (lossy, lossless, measure-only), modes and defaults, per-rule and per-cohort counters, and the fixed thresholds (`FOLLOW_UP_CALLS` 3, `SKELETON_FOLLOW_UP_CALLS` 5, `MIN_JUDGED` 200, `DEMOTE_ABOVE` 0.15, `HEALTHY_BELOW` 0.05) |
| `command.rs` | What a shell command was for (`purpose`): normalisation (leading statements that print nothing, wrappers, `ARGUS_RAW=1` wherever it stands, `rtk`), whether it is one producer and whether its exit status is masked, subcommand allowlists, read forms, read-only commands, patch paths; `script_plan` for code-mode scripts with one or several commands |
| `shorten.rs` | The pure shorteners: skeleton, search cap, `check_run` (the pass rules), long-line clip, `inert`, `terminal_only`, `minify_json`, RTK marker detection, `worth_it` (at least 400 tokens, at most 70% after) |
| `fold.rs` | Path lists folded by folder and unfolded again; a fold is sent only when unfolding gives back the input |
| `noise.rs` | The table of progress lines per command, with the lines that are always kept |
| `long.rs` | The rule for a long output that no other rule reads: what a program says while it runs is cut to its beginning, its end and, of what is between them, the failures with what follows them, errors, totals and the lines unlike all others; source, documents, patches and JSON stay whole |
| `entries.rs` | What a program prints as entries: a line with the ones that belong below it, where and when it was written, and whether it says that something went wrong |
| `keep.rs` | The file that has the whole of an output that was cut, in a folder only its user can open; it goes after two days |
| `wrapped.rs` | Outputs that `argus wrap` shortened before Codex read them: their closing line (`line`, `marks`), how much of an output Codex passes on (`Cut`), and the counts of a conversation (`Counts`). No lossy rule touches such an output |
| `lockfile.rs` | Package lists of Cargo, npm, pnpm and yarn lock files |
| `above.rs` | The rule `repeat_lines`: what commands printed so far in a request, as far as it is shown there (`Above`), the longest runs of lines of a new output that stand in it, and the line that names their place. Pure: what it makes of a text follows from the text and what stands before it |
| `delta.rs` | Argus's own Myers line diff; `rerun_delta` and `read_delta`, measured only |
| `discover.rs` | Replays past Codex sessions through `shadow_decide`, in memory: totals per rule and command family, code-mode scripts, requests per session, commands corrected after a usage error |

### How one tool output is decided

For each tool output of a request, in conversation order:

1. **Replay.** An item decided before in this conversation gets the same bytes again,
   whatever the settings say now (a pointer only while its target is still in the
   request; otherwise it is decided again). This happens before any setting is read.
2. **Ledger.** After a daemon restart, an item the stored ledger names is decided again
   with exactly the rules it got then, and is not counted, watched or reverted again.
3. **Master switch and raw.** With "Apply the rules" off, or for `ARGUS_RAW=1`, the item is
   sent as it is. So is what a raw command prints later: `history` keeps the session and cell
   numbers of those that ran on (`RunOn`).
4. **Re-run recovery.** When an earlier call in the request ran the same normalised
   command, its output was shortened by a lossy rule, and no call that may change files
   lies between them, the item is sent whole.
5. **The rule chain for its purpose** (see `docs/PROXY.md`): the `inert` pre-pass for
   everything but reads, diffs and JSON, then `check`, or `line_clip` and `search_cap`, or
   `path_fold`, `json_minify`, `lockfile`, `skeleton`, or for any other command `check` by
   content (not for one that only shows files, whatever they hold), `noise` after an exit code
   of 0, and `long_output` when nothing made it shorter. Each `on` rule's result is the next
   one's input; a `shadow` rule is counted and changes nothing. The final text is sent only when
   it is worth it, else `inert` alone when that is worth it, else the original. An output
   with no known command goes through the content-only chain instead (escape codes,
   `check` by content, numbered `search_cap`, `json_minify` for tools that are not shells
   or file readers, `long_output` for what commands printed).
6. **Repeat pointer.** An output still sent whole (a re-run recovery too), of 2,000 bytes
   or more, identical to a copy sent whole earlier in the request, becomes a pointer to
   that copy.
7. **Lines that stand further up.** An output of commands still sent whole, that is no re-run
   recovery, is marked as one for `repeat_lines`. Which lines are left out is worked out again
   wherever it stands, also when it is replayed (`without_repeats`), from the items before it:
   that is the same in every later request, and different only where the client changed its
   history.
8. **Measured deltas.** For an output still sent whole, what `rerun_delta` or
   `read_delta` would save is counted.
9. **Commit.** The decision is cached for the conversation, recorded in the ledger,
   counted once per rule, and a lossy or measure-only rule's item is watched for its
   follow-up calls.

Typed messages are handled in the same pass, in conversation order: each gets its pack or
none, decided once (also when no graph is ready) and replayed after. After the pass,
`judge` looks at the pending items whose window of later calls is complete, and
`compare_prefix` compares the request's item hashes with the previous request's.

## argus-wrap

`argus wrap COMMAND` runs a command and prints its output shorter. `argus hook codex` is Codex's
`PreToolUse` hook, which puts `argus wrap` in front of the commands Codex runs. Neither needs the
daemon.

| Module | Role |
|---|---|
| `hook.rs` | One question of Codex's: where the command is from (its call in the session file), whether the session lets Argus start (sandbox, approval policy), which rules hold in this folder, and the answer |
| `rules.rs` | Codex's command rules, the user's, the project's and the company's, as far as they say which commands to leave alone, with those each session has had |
| `startup.rs` | The names that the shell does not run as programs, but as functions, aliases or what is built in: such a name is not wrapped. The shell is asked once a turn, and says where it finds programs as well; a file that the command line itself loads is read, never run |
| `noted.rs` | What the hook notes for the next command of a session: its rules, and what its shell said |
| `rewrite.rs` | A command line with `argus wrap` in front of the commands it can go in front of, and everything else byte for byte |
| `family.rs` | Which commands have an output that can be shortened (`Family`). The hook and the filters both ask it, so they never disagree |
| `run.rs` | Runs the command: its exit code, its signals, how much of the output is held in memory, a word now and then while it takes long |
| `filters/` | What each kind of output becomes, and whether that is worth it (at least 200 tokens before, at most 70% after). What a filter does not understand it shows, or it leaves the whole output as it is |

What the crate promises:

- **Silence is the safe answer.** What the hook cannot read, find or be certain of leaves the
  command as it is: exit code 0 and nothing printed. Exit code 2 would make Codex refuse the
  command, so the hook's line in `hooks.json` turns every failure into 0.
- **A rule is never bypassed.** Codex matches its rules against the command it is about to run, and
  a wrapped command would no longer match. So a command that a rule may match stays as it is,
  whatever the rule decides, and where a rule cannot be read, more is left alone, never less. Codex
  keeps the rules a session began with, so a rule counts for the whole session once it was found.
- **The command is the same.** Folder, environment, input, exit code and signals are its own. Only
  what is printed of it changes, and what is left out is in the file the closing line names.
- **The same output gives the same bytes**, the closing line and the file's name too, so the prompt
  cache holds.

`examples/replay.rs` prints what the filters make of recorded outputs, for comparing two versions.

## argus-bench

The benchmark runner, and `argus ab` (`ab.rs`, `ab/`): arms and variants (`arm_settings`,
`variant_agents`), the preflight (`ab/preflight.rs`), `results.jsonl` and resume
(`ab/results.rs`), the daemon's traces (`ab/trace.rs`), and the report with its verdict,
billed-equivalent tokens, clustered bootstrap interval, geometric mean and noise
(`ab/report.rs`). `agents.rs` holds the AGENTS.md block, the batch line, the
terse-replies section and skill, and the editors that put them between Argus's markers;
`argus init` and the A/B variants write the same bytes from it.

## Fixtures

- `tests/fixtures/services/`: the original Python fixture. Do not change it; existing
  tests assert its exact shape.
- `tests/fixtures/polyglot/`: Python and TypeScript services that exercise every edge
  type and every provenance. The names below are fixed so the two halves connect:
  - `orders_api/` (Python, FastAPI style): `routes.py` exposes `POST /orders`
    (`create_order`) and `GET /orders/{order_id}` (`get_order`); `repo.py` runs
    `INSERT INTO orders` and `SELECT ... FROM orders`; `events.py` publishes to the queue
    `order.created` with pika; `models.py` has a SQLAlchemy model `Customer` with
    `__tablename__ = "customers"`; `tests/test_routes.py` tests `create_order`.
  - `web_gateway/` (TypeScript, Express style): `src/routes.ts` exposes
    `GET /api/orders/:id` (`getOrderHandler`) and `POST /api/orders` (`createOrderHandler`);
    `src/ordersClient.ts` calls `axios.post("http://orders-api/orders", body)` (literal)
    and ``axios.get(`${ORDERS_URL}/orders/${id}`)`` (template); `src/views.ts` exports
    `render`.
  - `notifier/` (TypeScript, amqplib style): `src/consumer.ts` consumes `order.created`
    in `handleOrderCreated`, which calls `sendEmail` imported from `./mailer`, reads
    `SELECT email FROM customers`, calls `audit.recordDelivery(...)` on an untyped
    parameter (inferred: `recordDelivery` is defined once, in `src/audit.ts`) and
    `tpl.render(...)` on an untyped parameter (unresolved: `render` exists in
    `web_gateway/src/views.ts` and `notifier/src/templates.ts`); `src/mailer.ts` has
    `class SmtpMailer extends BaseMailer implements Mailer`; `src/consumer.test.ts`
    tests `handleOrderCreated`.
