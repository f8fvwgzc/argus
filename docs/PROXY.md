# The proxy: Argus between the agent and the model

```
Codex desktop app / Codex CLI  ->  argus on 127.0.0.1:8787  ->  OpenAI
```

`argus serve` is one local process (or one container) that is:

- a **proxy** for the provider's Responses API: it forwards every request, shortens
  what it understands, and relays the streamed answer as it is (see "Failing open" for the two
  things it may add);
- the **owner of the graphs**: one database per folder you add, kept fresh;
- the **graph tools** for the agent, over MCP on HTTP (`/mcp`);
- a **page** (`/`) that shows input, cached, output and thinking tokens per session,
  what each rule did, the packs, Codex's background requests, the cache monitor, the
  fixed prefix, whether Argus saves (as far as your own conversations prove it), what
  thinking costs, the tests and the folders in the graph.
  `argus report` prints the same page as plain text (`--redact` to share it, `--json` for
  the status JSON).

The model is whatever the agent asked for. So is the reasoning level, unless
`router_apply` is switched on (off by default; see "Lowering the reasoning effort").

## Lowering the reasoning effort

`router_apply` lets the router's recommendation change `reasoning.effort` in the request:

| Value | What is applied |
|---|---|
| `off` (default) | Nothing. The recommendation is logged on the page and in the usage record |
| `low-only` | `low` when the task's change impact stays in one file |
| `low-and-medium` | Also `medium` when it stays in one service |

- The effort is only ever lowered: a request already at the target or below it, one that
  names no effort, or one with an effort this version does not know is left alone, and
  the conversation is marked as not applied.
- It is decided once, on the conversation's genuine first request, from the router's
  result for the first typed message (its first 4,000 characters of what the user asked: see "What the user asked" below), and needs the graph
  ready at that moment. A genuine first request carries no earlier turn: no reasoning,
  tool call or tool output, assistant message, compaction item or item reference, no
  second typed message, no compaction summary or turn-aborted notice, no
  `previous_response_id`, and it is not the request for a compaction's summary. What the
  desktop app or an editor adds to a message by itself is no earlier turn. A
  conversation Argus first meets midway (a resumed or forked thread, one started before Argus
  was connected, a lost record) keeps the client's effort for good; its reason says "not
  applied: the conversation was already under way when Argus first saw it".
- The decision is stored at once, before the answer, and every later request of the
  conversation, the request for a compaction's summary included, gets the same effort,
  even if the setting changes or the daemon restarts, so the prompt cache is never broken
  by it.
- Newer versions of Codex send a level you change as an item of its own behind your message
  (`configuration_update`), and leave `reasoning.effort` at the value the conversation began with.
  Such a level is your choice: a first request that has one is not lowered. A conversation lowered
  before keeps its `reasoning.effort`, because a change of it would cost the cache, and your new
  level counts from its message on. The status has the level that counts (`effort` of the session).
- Held-out conversations and Codex's background requests (and background sessions) are
  never changed, and neither are runs of the issue board: their level is the one chosen on
  the issue or in a rule. The recommendation is still logged. The holdout arm measures the rules, the packs and, with `router_apply` on,
  the effort together; `argus ab` measures those and the prompt enhancer. Neither isolates
  the effort.
- If the provider refuses a request sent at the lowered effort (400, 413, 422), the first
  one or a later one (for example after the thread moved to a model that does not take
  that effort), it is sent again with the client's effort, and the conversation keeps the
  client's effort from then on, stored at once. That costs one uncached request.
- The page marks an applied session with "router: low (applied)", and `serve.log` has a
  `router applied` line with the effort before and after. The usage record's `level` is
  the applied level (`top` = the client's effort kept).

There is no automatic retry at a higher effort: the proxy cannot tell whether a task
succeeded. `argus run` in routed mode does retry after failed local checks.

## What it changes in a request

Only two kinds of item in the conversation, and nothing else in the body:

- **a tool output**, which a rule may replace (below);
- **a message the user typed**. The request in it is put into its template by the prompt
  enhancer (`~/.argus/prompts`), word for word; only one of a single line loses a "please" or a
  "thanks" around it, and swearing. A question ("should I commit this?", "why does the test fail?")
  gets no template that orders a change; a request in the form of one ("can you fix it?", "can we
  remove it?") does. The templates of Argus have Codex commit and push only what the request says.
  "Rules I stated" in a template repeats what you forbade in the first paragraph ("never touch the
  API"); what stands below it is often pasted. And one context item may be added after the
  message: the evidence pack for it, in `<argus_context>` tags, when it names a symbol, is
  clearly about one, or makes something that the project may have already. Small talk gets
  no pack, and Codex's background requests get neither a template nor a new pack (see
  "Codex's background requests"). When a pack is added, how large it is and how long it
  stays: "Packs: when they are added and how long they stay".

A typed request is enhanced once, in the request that brings it: while it is the newest
message and the model has answered nothing after it, and while the setting
`enhance_prompts` ("Rewrite each request you type") is on, as it is by default. Every later
request of the conversation sends the same text, the request for a compaction's summary and
the ones after a restart included, whatever the setting says by then: switched off, it only
stops new messages from being rewritten. A request Argus first meets with an answer after it went out as it
was typed, and stays so. The short form of a template, which points back at the method and
format given before, is used only while the message with the full template is still in the
history; a request that went out in the short form and is typed again once that message is
gone gets the full one while the setting is on. With it off, that request goes again in the
short form it went out with.

### Copies of a conversation

A fork, a side chat or a thread under a new id starts with the history of another
conversation. The provider has that history cached as Argus sent it for the parent: with its
shortened outputs, packs and enhanced requests. So when the first request of a
conversation already has a history, Argus looks among the conversations it has in memory for
the one whose last request starts with the most of the same items, and takes over its
decisions: the shared items go out with the same bytes, and the cache serves them. They
must share something that no other conversation has, such as a tool call or the model's reasoning:
the same first words, and the same short answer to them, make no copy. For the thread that Codex
names, the first words are enough. The `id` of an item does not count: Codex gives the first
items of a copy new ones, and the model never sees them. `serve.log` has a line for it (`argus:
conversation 1a2b3c4d is a copy of 5e6f7a8b: its first 120 items go out as they did there`).
Nothing is counted twice, and what the parent did after the copy was made is not taken over.
While the parent is in a request of its own, the copy waits for it (35 seconds at most).

When Argus restarted since the parent's last request, the parent's history was compacted since,
or the copy has more in front of what you type in it, as a side chat has, it goes by the name
Codex gives: a fork says which thread it was made of, and a sub-agent which one started it. What
was decided for the parent is known by the text of each item, from memory or else from its
record, so the items of the copy still go out as they did there (`argus: conversation 1a2b3c4d
is a copy of 5e6f7a8b, as Codex says`). Two things cannot be found again: where a note of a
conversation from before 0.5.0 stood, and a pack that went with a compaction of the parent.

A copy is put in its parent's arm of the holdout, since what Argus changed in the parent is
in its history; with `holdout_share` at 0 again, a copy of a held-out conversation is an
ordinary one. A background session of Codex is never a parent. A history without a parent goes
out exactly as Codex sends it.

What you type behind such a history is new to the provider: it is rewritten and gets its pack like
any other message. Up to version 0.5.0 the first message typed in a copy got no pack.

Never touched: the system prompt, tool definitions, reasoning items, tool calls (code-mode
scripts included), patches, and what the desktop app or an editor adds to a message by itself
(newer versions of Codex send that as a `function_call_output` without a `call_id`). A diff and
a read of a line range that does not start at the top come without what stands further up in the
request already (`repeat_pointer`, `repeat_lines`), and are otherwise as they were. An output
the proxy cannot classify with certainty loses no more than that, what `inert` takes out, and
the middle of a very long one (`long_output`). A request in which nothing was replaced or added
is forwarded as the exact bytes that came in.

### The rules for tool outputs

| Rule | What it does | Default | Its `argus:` line | How to get the content back |
|---|---|---|---|---|
| `check` | A test, lint, type-check or build run (pytest, cargo `test`/`build`/`check`/`clippy`/`nextest`, jest, vitest, tsc, eslint, pyright, mypy, ruff, flake8, go `test`/`build`/`vet`, golangci-lint `run`, Maven, Gradle, gcc, clang) becomes every failure the tool listed, every warning grouped by rule with all its locations, or one line when it passed (see "When a pass is stated"). Lines that no parser reads, such as what a test printed or why one was skipped, follow under `also printed:`, all of them up to 4,000 bytes (3,000 for one of several steps); of more only those that look like an error or a warning, what stands around the errors, and the last ones. When no command names the tool, lines of the rest that say something failed or are unlike all the others stand above them, in up to 250 tokens. Hundreds of failures keep their files, lines and rules; their messages are cut to fit 12,000 bytes, and a line says so. Left as it is when the command asks for more than a result (`--nocapture`, coverage, benchmarks, durations, a list of tests) | on | ``argus: output of `cargo` reduced to its result and its 3 warnings (every location listed). Running the same command again before changing anything prints it whole.`` | Run the same command again before changing anything |
| `search_cap` | An `rg`, `grep`, `git grep` or `ag` search (alone, or piped only into `head`, `tail`, `sort`, `uniq`, `grep` or `rg`) with 40 or more matching lines that make up at least half of its non-blank lines is capped. First come the files with a line that defines what was looked for (a function, type, table or constant whose whole name the pattern matches), then the files the task is about (those that the packs before it in the request name), then those with the most matches; tests, fixtures and generated files last. Shown are the lines that define it and 3 others per file, 25 in all, more per file when few files have matches; when more lines than that define it, up to 60 of these. A search with matches in one or two files only was narrowed down already: it is capped from 60 on, at 60. When Argus does not know what was looked for, it caps from 60 matching lines on, 6 per file and 60 in all. For a pattern that most of the lines do not have, the files the task is about come first; for a script it cannot read, those with the most matches, whatever the packs name. Lines that are not matches stay where they are | on | `path: (+4 more matching lines in this file)` after a capped file, and a closing line: ``argus: 25 of 412 matching lines shown, from 9 of 37 files. Not shown: a.py (12), b.py (3), ... Narrow the pattern or search one file to see the rest, or run the same search again before changing anything to see it whole.`` Every file left out is named with its count while the list fits in about 1,000 tokens, then `, and k more files (m matching lines; rg -l with the same pattern lists them)` | Narrow the pattern, search one file, or run the same search again before changing anything |
| `repeat_pointer` | The same output of 2,000 bytes or more a second time, while the first copy, sent whole, is still in the request, becomes one line. Never a pointer to a shortened copy | on | ``argus: identical to the output of run 2 of `cargo test` earlier in this conversation (304 lines, first line: "running 12 tests"); it is not repeated here.`` | The first copy is in the conversation; once it is gone (after a compaction) the item is decided again |
| `repeat_lines` | Lines a command prints that stand in an earlier output of the request already, whole and in the same order, become one line that names the place: 20 lines or more in a row, of 400 tokens or more. What is new goes out whole: of a file read again after an edit, the changed part. It does not need to know the command, so it holds for a script the proxy cannot read, for a diff and for a read further down as well. Only for an output that no other rule made shorter, and never a place where the lines are left out themselves. What another tool than a command gave stays as it is | on | ``argus: 125 lines of this output are left out here, because they stand unchanged further up, in the output of `cat src/pack.rs`: from "use std::fs;" to "}".`` (`in an earlier output` when the command is not known) | The lines are in the conversation; once they are gone (after a compaction) the output has them again. Or run the same again before changing anything |
| `skeleton` | A read of a whole indexed file (`cat`, `cat -n`, `nl -ba`, or a range from line 1): definitions the task is not about keep their signature and first docstring line; each body of 8 or more lines is replaced by a marker. Only when the file inside the repository is exactly what was indexed and the output is exactly its lines from the top | shadow | `# argus: shortened view of svc/orders.py (lines 1-120): 2 definition(s) this task does not involve are reduced to their signature.` and ``# argus: 31 lines of function `create_order` left out; read them with: sed -n '5,35p' svc/orders.py`` | The `sed -n` in the marker; once a file's skeleton was sent, every later read of it is sent whole |
| `inert` | Escape codes removed, carriage-return redraws applied, trailing blanks trimmed, and runs of 3 or more identical lines of 8 or more characters collapsed. Runs first, on every output except reads, diffs and JSON | on | `argus: the line above repeats 41 more times` | Nothing is lost: the line and its count are there |
| `path_fold` | A list of 40 or more plain paths (`rg --files`, `rg -l`, `grep -l`, `git ls-files`, `git ls-tree --name-only`, `fd`, `find` without `-exec`, `-printf`, `-print0`, ...) writes each run of files in one folder as `dir/ a b c`, in the original order. Sent only when unfolding it gives back the input byte for byte | on | `argus: paths grouped by folder; a line "dir/ a b" stands for dir/a and dir/b.` | Nothing is lost |
| `json_minify` | One whole JSON object or array of at most 8 MB loses the whitespace outside its strings; keys, values, number spellings, escapes and key order stay byte for byte. For commands that print JSON (`gh api`, `curl`, `jq`, `kubectl -o json`, `aws`, `--json`, `--format json`, ...) and for tools that are neither a shell nor a file reader | on | none | Nothing is lost |
| `line_clip` | A numbered search match (`path:line:text`, or rg's heading layout) whose text is over 500 characters keeps 300 characters from 100 before the pattern's first match (from the start when the pattern does not match) | shadow | `...[argus: +4210 chars; whole line: sed -n '17p' dist/app.js]` | The `sed -n` in the marker |
| `noise` | Progress lines of a command that exited with code 0, from a table of entries: installs (npm, pnpm, yarn, bun, pip, uv, poetry, bundle, composer, brew, `cargo fetch`/`update`/`install`), `git push`/`pull`/`fetch`/`clone`, the hints of a long `git status`, wget, `docker build`/`pull`, make, `terraform plan`, pre-commit. A line that mentions an error, a warning, a failure, a deprecation, a vulnerability, security, a denial, a conflict, a fatal condition or a URL is always kept, and so is a `remote:` line that is not git's own progress counter. There is never a cap on lines | shadow | ``argus: 214 progress lines of `npm install` left out (exit code 0).`` | Run the same command again before changing anything |
| `lockfile` | A whole read of `Cargo.lock`, `package-lock.json`, `npm-shrinkwrap.json`, `pnpm-lock.yaml` or `yarn.lock` becomes its sorted `name@version` list | shadow | ``argus: Cargo.lock shown as its package list (60 packages, name@version, sorted); hashes, sources and dependency lists are left out. Find an entry with: rg -n -A4 'name = "NAME"' Cargo.lock`` | The `rg` in the marker, or a range read |
| `long_output` | An output of more than 4,000 tokens that no rule for its command could read, when it is what a program says while it runs (a build, tests, a server's log, progress, a table): its first lines (about 600 tokens), its last (about 1,000) and, of those between them, up to 900 tokens, in this order: what failed, with the lines after it that say why; other errors; the start of another part and totals; lines unlike all the others (a `UU` among hundreds of ` M`, `0/1` among `1/1`, `v1.3.9` among `v1.4.2`); warnings. Where many lines have a word for an error, as `timeout 5 s` on each, those unlike the others come first. What says something new comes first, and a test that passed is no error, whatever it is called. Of a long stack the start, the end and what caused it stay. Equal lines in a row are counted, and a very long line is cut in its middle. Source code, configuration, documents, patches, lists of commits and JSON stay whole, also when a script prints them, and so does an output of which it is not clear what it is. Of a command that prints files (`cat`, `sed`, `git show`, also in a container or over `ssh`) only a plain log is cut | on | `argus: lines 26-411 left out (386 lines)` for each gap, which also says how many of them look like an error or a warning (not when most lines only have a word for one), and a closing line, which ends with `some of those unlike the rest` where there was no room for all of them: `argus: the first and the last lines of a long output, and those in between that look like an error, a warning or a total, or are unlike the rest; 2481 of 14212 tokens shown, whole output: /tmp/argus-501/long-3f2a9c1b04.txt` | Read the file or search in it, or run the same again before changing anything |
| `rerun_delta` | What a diff against the latest copy of the same command sent whole in the request would save. Measured only, never sent | measured | none (never sent) | - |
| `read_delta` | What a diff against an earlier whole read covering the same lines would save: a read inside an earlier one is compared with its own lines of it, so a narrower re-read after an edit counts. Measured only, never sent | measured | none (never sent) | - |

Every result except those of `repeat_pointer` and `repeat_lines` is sent only when the output
had at least 400 tokens and the result is at most 70% of it. Which rules run depends on what
the command was for:

| Command | Rules, in order |
|---|---|
| A check run (above) | `inert`, `check`. With a flag that asks for the program's own prints (`--nocapture`, `pytest -s`, `mvn -X`, `gradle --info`, ...) only `inert`; with a fix flag (`--fix`, `--write`, `fmt`, `format`) it is read as any other command |
| A search | `inert`, `line_clip`, `search_cap` |
| A path list | `inert`, `path_fold` |
| JSON | `json_minify` |
| A whole read of a lock file | `lockfile` |
| Another whole read, or a read from line 1 | `skeleton` (when the repository has a graph) |
| A read further down, a diff | none |
| `rtk <cmd>`, or output with RTK's markers; output that `argus wrap` shortened | `inert` only |
| `ARGUS_RAW=1` anywhere in the call | none |
| Any other command | `inert`, then `check` judged by the content; if the output is not a check run, `noise` when the exit code is known to be 0, and `long_output` when nothing made it shorter |
| No known command (a script the proxy cannot read, the rest of a command that ran on) | escape codes and carriage returns only, `check` by content, `search_cap` for numbered matches only, and `long_output` when nothing made it shorter |
| Another tool, such as one of an MCP server | escape codes and carriage returns only, and `json_minify` unless its name looks like a file reader. Nothing is left out, since nothing could bring it back; only a tool that is given a command (`command`, `cmd`) is read like the row above |

An output still sent whole after its rules may then become a repeat pointer. If it does not,
`repeat_lines` looks at what commands printed, but not at what `rtk` or `argus wrap` made
shorter. For what goes out whole then, the measured deltas are counted.

A command is read after dropping leading statements that print nothing (`cd DIR`,
`export A=b`, `A=b`, `set -euo pipefail`) and wrappers that do not change what is printed
(`A=b`, `env`, `rtk proxy`, `git -C dir`). Only a command that is then one producer,
piped at most into a few display filters, gets a purpose; anything else (two
statements joined by `&&`, a substitution, a subshell, a redirection to a file) is
"any other command".

## When a pass is stated

A check run is replaced by one `ok` line only when all of these hold:

- the tool's own closing line is in the output (`12 passed`, `test result: ok.`,
  `BUILD SUCCESS`) and nothing but the tool's epilogue follows it: output that continues
  (`cargo run`, `pytest && script`) or was cut (`| head`) is sent as it is;
- the process is not still running;
- its exit code, when known, is 0;
- the shell did not hide the status: a pipe without `set -o pipefail`, a final
  `|| true`, any `||`, or statements joined by `;` or a line break make the reported
  status someone else's, so such a run is never called passed;
- no line says the run failed: cargo's `error: 2 targets failed`, `error: test failed`,
  `error: could not compile`, go's bare `FAIL` or `--- FAIL:`, make's `*** ... Error 1`,
  `npm ERR!`, `ELIFECYCLE`, yarn's `error Command failed`, Gradle's `BUILD FAILED`,
  Maven's `BUILD FAILURE`;
- the tool did not count failures that no parser read (`1 failed` with no failure
  found);
- the command runs the tool itself, or behind a launcher (`npx`, `python -m`, `uv run`,
  `timeout 600`, ...), and passes its output on whole (`| cat` at most). `cargo` is a check
  only for `test`, `build`, `check`, `clippy` and `nextest`, `go` for `test`, `build` and
  `vet`, `golangci-lint` for `run`.

A run with failures is reduced to its failures and warnings even when its status is
hidden. A non-zero exit with no failure found is sent as it is: Argus does not know why it
failed. When no exit code is known (a code-mode part that printed only the output, a tool
that is not a shell), a run can be called passed only by its closing line and the other
checks above.

## Getting back what was left out

Every `argus:` line names a way back (the table above). `long_output` keeps the whole output in a
file. Two other ways work for any command the proxy can read:

- **Run the same command again with nothing changed in between.** When an earlier call
  in the conversation ran the same normalised command, its output was shortened by a
  lossy rule, and no call that may have changed files lies between them, the new output
  is sent whole. A change is any shell command that is not read-only, `apply_patch`, a
  code-mode script that may write, and any tool except Argus's own graph tools and Codex's
  `update_plan`, `view_image`, `list_mcp_resources`, `list_mcp_resource_templates`,
  `read_mcp_resource` and `tool_search`. A third identical run points at the second, which
  was sent whole. A re-run after an edit is shortened again: it checks the change.
- **`ARGUS_RAW=1 <command>`** is never shortened, nor is what it prints later (`write_stdin`,
  `wait`). It holds wherever these words stand in a call: in a chain, in a line given to
  `bash -lc`, in a script, also in one the proxy cannot read. Codex matches its saved approvals
  against the start of a command, so a command that starts with `ARGUS_RAW=1` may not match an
  approval saved for the command alone and may ask again.

The first way needs a command the proxy knows. Where it judges an output by its content alone (a
script it cannot read, the rest of a command that ran on), the `argus:` line names the second. What
`long_output` cut or `repeat_lines` left out is an exception: the same script again, word for word and
with nothing changed in between, is sent whole as well.

**The file of `long_output`.** The whole output is written to `/tmp/argus-<uid>/long-<hash>.txt`
before the shorter one goes out, and the closing line names it. Only you can open the folder. A file
goes two days after it was last used, as those of `argus wrap` do (see "The closing line and the
file"); while the conversation goes on, one that was cleared away is written again. What a call reads
in such a file, also in one of `argus wrap` and in whatever way it does (`sed`, `cat`, a variable, a
loop, Python), is never shortened. When Codex had already cut the
output itself, the file has what was left, and the line says so: `(what Codex left of it)`.

There is no file, and nothing is cut, when the call names a secret (a word with `token`,
`password`, `passwd`, `secret`, `credential`, `auth`, `apikey`, `api_key` or `api-key` in it), in
shadow and in a held-out conversation. Where a file cannot be written, and where Codex could not read it, the output is cut
and the closing line says to run it again with `ARGUS_RAW=1` in front. Codex could not read it when
Argus runs in a container or listens for other machines too, and when Codex has other computers to run
commands on (`environments.toml`).

## Packs: when they are added and how long they stay

A pack is one context item, a user message in `<argus_context>` tags placed right after the
typed message it is for: what the code graph says about the message (its conclusions
first, then the places to start from) and, when they fit, up to about 300 tokens of
remembered facts (decisions, conventions, and at most two commits that the message is
about, beside those that it names). Codex re-sends it on every later request, so a pack
costs its tokens once per request after it, and a long conversation pays for its packs
hundreds of times. The rules below bound that cost.

The graph is that of the folder in Argus that holds the request's working folder: the
`<cwd>` of Codex's environment context, read only from a message part that opens with
`<environment_context>`. A `<cwd>` quoted in a typed message or in pasted output never
decides it. When a conversation goes on in another folder (`/cd`, or `codex exec -C <folder>` before
`resume`), the graph from then on is that of the new one.

### When a pack is added

Decided once, the first time a typed message is seen in the conversation. A pack is added
only when all of these hold (in brackets, what the page counts when that check fails):

- "Add graph context" (`inject_context`) is on, and the request is neither one of Codex's
  background requests nor the request for a compaction's summary (see "Codex's background
  requests");
- a graph of the repository Codex works in is ready; a message first seen while none is
  gets no pack, for good;
- the message has no Argus context of its own: the first message of a run on the issue
  board brings its brief (`brief.rs`: the code the issue is about, remembered facts and
  earlier runs) in the same `<argus_context>` frame. Nothing inside a brief can end that
  frame: a tag of that name in a fact or a title loses its `<`;
- it is not a turn that your agent does for a team's workspace (see "Turns for a workspace");
- the message is at most 8,000 bytes, and fewer than 6 packs stand before it in the
  request ("at the limit"): one that a compaction took away makes room for another;
- the message writes the name of a symbol as code (`check()`, `next_status`, "the Button"; the
  plain word "check" is none, and a name that more than four symbols have only counts when another
  word tells which), names a table ("the webhooks table", and not one on a page), or is clearly
  about a symbol that the search finds: two of its words stand in the name or the path of that
  symbol, or three in all that the index has of it (its signature and its comments too). Words are
  compared by their stem (`renewed`, `renewal`). Words that say nothing about code (`the`,
  `please`) or only what is to be done (`fix`, `add`) do not count, and the words of a name that is
  written out speak for no other symbol. A message about something new has another way to a pack,
  see below;
- it is not a copy of a message typed earlier in the same request;
- the packs present before it in the request do not already give all the starting points
  that it is about ("already known");
- those packs leave at least 300 tokens of `pack_conversation_budget` (3,000 by default)
  ("no room", `over_budget`);
- for a follow-up (any pack after the conversation's first pack or brief), one of its starting points
  is in a file that nothing before the message in the request named: no tool call's
  arguments, no tool output as it was sent, no pack. A file counts as named when its
  whole path relative to the repository root appears, not as part of a longer name
  ("already known");
- the pack fits in its size, at least without remembered facts and, when it does not with
  its 4 starting points, with 2 or with 1 of them; a follow-up built with fewer must
  still start in a file nothing before the message named ("no room" when the room left
  in the budget was the limit, "too large", `too_large`, when a follow-up's 600 tokens
  was).

A message about something new has no starting point: "create a table for the fines of a
member". When one of the checks above finds none, or only known ones, the pack says what the
project has already and nothing else (`## Already there`; other packs have it as a section, when
there is something to say). For a message about data these are the tables whose names are closest to
it, at most three, or only the ones it names, with their columns and their place. When it is about a
table or a query and names no table, the names of the others can follow (at most 60). For a message
that makes something, these are the shared functions and components it names and, when it is about a
page, the components that the pages of the package use most. What a pack before it in the request has
told is not told again; when nothing is left there is no pack. The limits of size and number are the
same.

Its size: the code-graph part is built to at most `context_budget` (1,500 by default), or
600 when its starting points are all in one file that nothing outside it uses. The frame
(the `<argus_context>` tags and their opening lines) and room for 300 tokens of remembered
facts come on top. The fact that fits the message best is taken whole, also when it alone is
longer. The whole item is at most the room the packs before it leave in
`pack_conversation_budget` and, for a follow-up, at most 600. Remembered facts are left
out first when they do not fit. A pack opens with "# Context for the message above": the
message is the item right before it and is not repeated (a conversation of an older
version keeps its packs opening with the message, `# Context for: <message>`).

In a held-out conversation a pack is decided the same way and counted as one it would
have added, and never added; such packs take no room in the budget.

### How long a pack stays

A pack is sent again, with the same bytes and at the same place, on every later request
while the history keeps its prefix up to its message, whatever the settings say by then.
It is retired, no longer inserted for the rest of the conversation, when

- the client changed an item at or before its message since the previous request (the
  cache monitor's client break: a compaction, an edit, a rollback), or
- after a restart, the hash of the client's items up to its message is not the one the
  pack was last inserted with (the history changed while the daemon was down),

unless its message is the newest typed message of the request and the pack still fits in
`pack_conversation_budget` with the packs before it.

Codex's compacted history (codex-rs/core/src/compact.rs: the user messages it keeps, the
initial context before the last of them, its summary) differs from there on where something is
missing, so a compaction retires the pack of every message behind that. The pack of the first message
can stay when all before it does. An edit of the last message, a rollback of the
last turns or a rewritten late output changes the history only from there: the packs of
earlier messages keep being sent. Codex's compaction summary (it opens with "Another
language model started to solve this problem") is not a typed message: it gets no pack
and is never the newest message.

A retired pack, or one whose message left the history, no longer counts as giving its
starting points, so a later message about the same code may get a pack again.

### Why this keeps the prompt cache

- A message's pack is decided once, from the items before it in the request (the packs
  present, the room they leave, the files named) and the conversation's packs so far,
  then stored and replayed before the settings are read: a changed
  `pack_conversation_budget`, `context_budget` or `inject_context` applies only to
  messages seen afterwards.
- A pack is retired only at or after the item where the client itself changed its
  history. The provider's cache cannot match from there on anyway, so leaving the pack
  out costs no cached token, and every item before it, packs included, keeps its bytes.
  The newest message's pack, which may stay, is at or after that item too. The cache
  monitor counts such a request as the client's break; any change Argus made before the
  client's break is counted as Argus's (a bug).
- After a restart, the ledger (see "Why the prompt cache keeps working") gives each pack
  that is still inserted its exact text, the packs retired, and a hash of the client's
  items up to each message, so the daemon sends the same packs and retires the same ones
  as if it had kept running, whatever changed in the graph since (a commit, an edit, a
  new fact). A pack of an older version's ledger, which keeps no text, is built again
  from the graph to the size and starting points it had, and its text is kept from then
  on. If that graph is still being indexed, the conversation's first request after the
  restart waits for it (up to 10 seconds, once), a background request too (a session an
  older version recorded as an ordinary one had packs; waiting adds no folder); a request
  sent without it leaves the pack out without deciding it again, so the pack comes back
  once the graph is ready.
- The 6 packs are counted in the request itself, so they are the same after a restart.
  The packs a held-out conversation would have added count the same way while the daemon
  runs; after a restart it only knows that there were some, and its next one is a
  follow-up.

The page and the status count, over the sessions not held out and per session, the packs
added (also from the ledger, so a session of v0.0.2, which had no counts, is counted),
not added as already known, not added for lack of room (`over_budget`), not added as too
large for a follow-up (`too_large`; records written before this version count those
under `over_budget`), and retired after the history was rewritten (a compaction, an
edit, a rollback), and apart what held-out sessions would have added. The tokens of packs
present in the requests, of the notes, of the brief of a board run and of the templates for your requests are the session's "Added"; their total over those sessions
(`tokens_sent`, every version) comes with how much of it is in sessions whose packs no
count covers (`tokens_sent_uncounted`: no pack count and no pack in the ledger, recorded
before v0.0.2), how much in Codex's background sessions (`tokens_sent_background`), and
the start of the earliest of them (`since`). A session recorded by v0.0.2 has its packs
counted as added, from its ledger, and never as already known, no room or too large.

## Recorded profiles: where the time goes

A profiler writes down what a program was doing, some hundred times a second. The usual picture
of it is a flame graph. Argus can keep such a recording, tie its functions to the code graph and,
when you ask Codex to make something faster, tell it which functions held the time. This is there
for right answers (change the function that costs the time, not the one that looks slow). No
saving of tokens is claimed for it, and none is measured.

### Record and import

Argus never starts a program to record it. You record, with the profiler of your language, and
give Argus the file:

| Language | Record | File |
|---|---|---|
| Node, Deno, Chrome | `node --cpu-prof app.js` | `*.cpuprofile` |
| Go | `go test -cpuprofile cpu.out -bench .` | pprof |
| Rust, C, C++ | `samply record --save-only --unstable-presymbolicate -o run.json.gz target/release/app` (built with `debug = true`) | `run.json.gz`; samply writes the names beside it, in `run.json.syms.json`, and Argus reads them from there |
| Python | `py-spy record --format speedscope -o run.speedscope.json -- python app.py`, or `--format raw` | speedscope, or folded stacks |
| Others | anything that writes folded stacks (`a;b;c 12` per line), speedscope, pprof or the format of the Firefox Profiler, plain or gzip | |

```bash
argus profile import run.cpuprofile --title "import of 10,000 orders"
argus profile list                # the profiles of this folder
argus profile show [ID] [--json]  # the text Codex would get, or why it would get none
argus profile delete ID
```

The folder is the git repository of the current directory; `--path DIR` names another one. The
commands need the running daemon: it reads the file and keeps the profile. `import` prints how much
of the time is in the code of the folder and how much of that could be tied to a function. A name
that fits several functions is tied to none. A function without a name counts for the function, the
class or the constant it is written in (`export const list = withUser(async () => ...)`), else for
its file. An `ID` can be shortened to its start.

A file has at most 64 MB, also when it is unpacked. Many formats do not say when they were recorded
(folded stacks, speedscope, a `.cpuprofile`); then the time the file was last written is taken, and
the list and the text say so.

### What Codex gets, and when

The setting is `profile_notes`: `off`, `shadow` (the default), `trial` or `on`. In `shadow` the text
is worked out and counted, and the request goes out byte for byte as without it. `trial` sends it to
half of the messages, by a coin. The text has at most 400 tokens: up to five functions with file,
lines, their share of the time, the hottest line and the function that calls them, and the source of
the first one when it is short. The time of library code a function calls itself is counted with that
function.

It is sent only when all of this holds (in brackets, what is counted when it does not):

- the newest typed message is about speed, memory or the cost of running (English words only, no
  model: "too slow", "reduce memory usage", but not "a quick fix" or "the profile of a user"). Other
  messages are not looked at;
- "Add graph context" is on, the folder has a graph, and it is no background request of Codex, as for
  every pack;
- the folder has a profile (`no_profile`) that is at most 30 days old (`too_old`) and has at least 200
  samples (`few_samples`);
- some of the time is in the folder's own code (`no_own_code`), at most 30% of all has no function name
  (`no_names`), at least half of the own time is tied to functions of the graph (`not_tied`), and one of
  them holds at least 3% of all (`all_small`);
- the text of the functions that hold at least half of that time is the one that was measured. When
  more than half of it is known to have changed, that is said (`changed`); when the files were only
  written after the recording, as a checkout does, it is not known (`written_since`). A function that
  changed since is named as changed or left out, never given as if it were the measured one;
- it was not told before in this conversation, unless a compaction took that away (`said_before`);
- it fits into 400 tokens (`too_long`), and there is room for it, by the rules for packs: at most 6 in a
  conversation, within `pack_conversation_budget` (`limit`, `no_room`). It comes out of the pack's own
  budget and stands before the code the pack shows; when the message names no code it goes alone;
- it was ready within 50 ms (`slow`), and nothing failed (`failed`).

With several profiles the newest recording that holds is used. Like a pack, the text is decided once
and then repeated byte for byte: after a restart, after the profile is deleted and after the code
changed. A held-out conversation never gets it, and it is counted there.

The counts are in the Tests pane of the page, in `argus report` and in `profile_notes` of the status:
messages about speed, how many got the text or would have got it, its tokens, the reasons for
silence, and the time the reads took. A text that would have been sent is counted once in a
conversation, also after a restart. Runs of `argus ab` are not in them.

What it cannot know: it is one recording of one run, on the computer and with the input of that run.
The text says so, and asks to measure again with the same command after a change. Sampling misses
short calls, and waiting (a database, the network) is in the recording only when the profiler
records waiting.

## What the project has already

Codex sometimes adds a table that is nearly one the database has, or writes a function that is in the
project already. Argus can say so right after it happened, when the next step is still open. These are
facts with their places. Whether the new thing is needed is left to Codex, and no saving is claimed.

**Nothing of this is sent as installed.** Both settings are `shadow`: every text is worked out and
counted, and the request goes out byte for byte as without it.

| Setting | What is said | When |
|---|---|---|
| `table_notes` | The old tables closest to a new one: up to three, each with its columns, file and line | In the request that brings the output of the edit that added the table, or the first one after it that finds the graph up to date |
| `table_notes` | The names of all tables of the database, at most 60 | The first time Codex reads a file the database is read from: a migration, a schema file or a model class. Once in a conversation, and not when it has read all tables |
| `duplicate_notes` | Two functions with the same code, with both places and how many files use the old one | Behind the first output after the edit that is not another edit, when both are still there. So a function that is moved in two patches is not told |

```text
<argus_context>
From Argus, not the user. The edit of db/migrations/0004_logins.sql adds the table login_events. The existing table closest to it, by name and columns:
- door_events(id, account_id, actor, action, payload, created_at) db/migrations/0002_doors.sql:1
If it already holds this, extend it (a column, a kind) and take the new table out. If not, go on.
</argus_context>
```

**How close a table is.** By the words of its name and of its columns, and nothing else: no model is
asked and no row is read. A word counts more the fewer tables have it. Columns that nearly every table
has (`id`, `created_at`, ...) do not count. An old table is only named when it has a word of the new
name, or a whole column of the new table that is not a key of another table (`account_id`). A shared
key alone, or a word that is only part of a column, names no table. In 24 notes of the migrations of
real projects this left out 20 of the 55 tables they named, and 7 notes named no table any more. In
each of those 20 the two tables held different things; that is a reading, not a measure. The list
is an order and no verdict, and it says no more than that. In 49 cases of the study behind it, where
a table was written a second time under another name, the right old table was the first in 35 and
among the first three in 46. That was measured before the bound above and not again. The cases were
written for that study, so this is no measure of how often Codex does it.

**What is the same code.** The pairs that `argus same` calls "has the same code as": word for word, but
for the names of variables, with the same literals, and without the pairs it leaves out (tests, copied
folders, a comment that says it is a copy; see `docs/ONTOLOGY.md`). Pairs that are nearly the same are
counted as `only_alike` and never sent. In a project of a handful of functions a copy of under 30 words
is not found, because no word in it is rare there.

**What is a new table.** One that the schema has after the edit and that no file described before in
this conversation. It does not matter how it is written: SQL, a Prisma model, an SQLAlchemy or JPA
class (see `docs/ONTOLOGY.md` for what is read). It is compared with the tables of its own database. A
class that no migration has yet is compared with the tables of the classes around it. A table that
somebody else added, a new name for an old table, and a class whose migration came first are not told.

**What is not seen.** A second table with other words for the same thing. A function that does the same
in another way: the code has to be the same apart from the names of local variables. Functions that a
command wrote into a file and not a patch, because nothing says which of them were there before. And
the first request after Argus was restarted: there is nothing to compare with yet.

**Limits.** At most 220 tokens a note with two tables or functions in it, three notes of these in a
conversation, and 50 ms for a request that may send one. A table that does not fit or is not ready by
then is not said later. Functions are compared after the new table was told, as that can take all of
the time: a pair that is found too late is told with the next request, and a comparison that was not
done in 20 seconds, as the first one in a big project can be, is asked for again with the next
requests, five times in all.

**Beside the requests.** The daemon reads the schema of a project and compares the functions on
threads of its own, one piece after the other for each project, and the requests of all
conversations in the project share what was read. A request only takes what is ready. One whose note
may be sent waits for it at most 50 ms. For the functions that is only a request whose last output
is no edit, as a pair is told only there: a request that brings an edit, or one that ends with a
message of the user, does not wait for them. One whose note is not sent (`shadow`, a held-out
conversation, "Add graph context" off) does not wait at all. Whether a table came in time
is decided the same way in both: when the schema was there more than 50 ms after the conversation
first asked for it, the table is `slow`. What was worked out while
the project was indexed again is thrown away and worked out again. The detail of each count says how
long a request waited at most. Without the daemon (a test, a program that uses the library) the work
is done on the request's own thread, within the same 50 ms.

So in `shadow` a new table or function is counted once the work for the newest index is done, and
every edit starts that work again. In a small made-up project, with 0.6 seconds between requests,
that was the request after the one that brought the edit. In a project of 1,004 files, where each
edit was followed by an index of about 7 seconds, a new table was counted 5 requests after its edit
and a copied function 12 requests after it; in another conversation of 14 requests the function was
not counted at all. So for a conversation that edits often, or ends soon after an edit, the
`shadow` counts are lower than what `on` would send.

**What it costs also in `shadow`.** Nothing at the provider, and no time of a request. On this
computer: after the first patch in a project Argus reads its code files once, beside the conversation
and with half of the cores, and keeps their functions in memory until it has read four other projects
or stops. On a busy Mac that took 13 seconds and about 21 MB for 7,000 code files. `off` stops all of
it.

**The place.** The note is a message of its own behind the tool output, with the role `developer`: in the
middle of a turn a message of the user would open the next one. Like every note it is decided once and
then goes out with the same bytes, after a restart, another setting or another graph too, until Codex
rewrites its history. Held-out conversations, Codex's background requests and a conversation with "Add
graph context" off never get one. When the provider refuses a request with a new note, the request goes
out as Codex sent it, and the note is gone for good.

**What is counted**, also when nothing is sent (Tests pane, `argus report`, `table_notes` and
`duplicate_notes` of the status): what was found, the notes with their tokens, the reasons for saying
nothing, the time it took and the longest a request waited for it. And, as of the last request that
took a new state of the graph (in the daemon a request takes the look at the functions told before
from the work beside it, so that can be the state one request earlier): whether
the new table or function is gone again, whether the new function calls the old one, whether one of
the old tables has other columns, and whether Codex had read one of the old places before. That says
what the code looked like, not why. Only two groups can show whether a note changes anything: `trial`
sends it to half of the conversations, by a coin that copies and sub-agents share, and counts the
outcomes of both sides apart (`outcomes.sent`, `outcomes.not_sent`).

The reasons: `nothing_near` (no old table has a word in common), `no_table_before`, `renamed`,
`not_in_an_edit` (no patch or command of Codex wrote it), `unread` (its file could not be read whole),
`only_alike` (functions that are alike and not the same: counted, never sent), `gone_before_told`, `all_read`, `too_many` (more than two at once),
`too_long`, `limit`, `no_place` (no tool output to stand behind), `slow`, `failed`.

## Codex's background requests

Codex makes requests that no one works in: the approval reviewer, `/review`, task titles
and recaps, memory consolidation, and an app's own prompt in a copy of a conversation (as for
what you may ask next). Argus takes a request for one when

- its `x-openai-subagent` header (or the same key of the body's `client_metadata`) names
  a sub-agent other than `collab_spawn`: Codex sends `review`, `memory_consolidation`,
  and `guardian` for the approval reviewer (an empty value is labelled `subagent`). A
  spawned agent, `collab_spawn`, does real work and is a conversation like any other. Only what
  another agent wrote to it goes out as it is: the templates are for what a person types;
- the `thread_source` of its turn metadata (`client_metadata["x-codex-turn-metadata"]`
  or the `x-codex-turn-metadata` header, JSON) is `thread_title` (the TUI's task title,
  label `title`), `system` (the TUI's recap, label `recap`), `thread_sample` or
  `composer_predictions` (an app's prompt in a copy, label `sample`: the history goes out with the
  bytes of the conversation it copies), `guardian_review` (label `guardian`) or
  `memory_consolidation`;
- its model is `codex-auto-review` (any case), the reviewer's default model (label
  `guardian`);
- the `request_kind` of its turn metadata is `memory`: with Codex's setting `memories` on, Codex reads
  an earlier conversation for its memories under the thread that is open at that time. The request is
  counted as `memory_consolidation`, apart from that thread. (Up to version 0.5.0 it made a background
  session of a new conversation when it came before that one's first request.); or
- its instructions, or one of its messages up to and including the first one the user
  typed, open with one of Codex's own prompts: the desktop app's title prompt ("You are a
  helpful assistant. You will be presented with a user prompt, and your job is to provide
  a short title for a task ...", label `title`), the approval reviewer's ("The following
  is the Codex agent history whose request action you are assessing.", label `guardian`)
  or a memory consolidation's ("Consolidate the supplied rollout summaries into
  `memory_summary.md`", label `memory_consolidation`).

Such a request gets no new pack, and so no remembered facts; in a conversation that had
packs before, those are sent again. The rules for tool output apply as usual, its usage
is recorded, it is counted under its label with its input tokens, and its `serve.log`
line ends with `(background: <label>)`. It never adds a folder to the graph, never
refreshes a folder's index or history, and never changes the folder the graph tools
answer for; the graph of a folder already added is read as for any request.

A conversation whose first request is a background one is a background session (record
mode `proxy-background`, with its label): it is never held out, none of its requests gets
a pack, the router's recommendation is not worked out for it, and it is left out of the
holdout comparison, of "Before and after" and of the long-session note. The page tags it
in the session table and counts background sessions, requests and the input tokens of
those requests by label. A stored session with no label (one recorded by a version that
did not tell background requests apart) is a background session when its first typed
message as stored (200 characters) opens with one of Codex's prompts above, or its model
is `codex-auto-review` and it counted no background request by label. The model stored is
the last request's: from v0.0.3 on, a session someone works in counts the requests it
sent to the reviewer and is not taken for one, but a record of an earlier version counted
none, so such a session whose last request went to the reviewer is counted as the
reviewer's. The page counts these sessions so at once, their stored requests and input
under their label, without writing anything. On its next request, if any, a session
told by its first message is stored so, packs or not (packs decided before are sent
again), and its stored requests and input stay counted under its label. One told only by
its model, or only by the headers of a later request, is stored so only when that
request is a background one and the session never had a pack. Otherwise it keeps its arm
and the page counts it as an ordinary session from then on: its model is now that
request's, or that request was counted by label.

"Import past Codex sessions" leaves the same threads out of "Before and after": a rollout
whose first `session_meta` names such a `thread_source`, a sub-agent source other than
`thread_spawn` (`review`, `compact`, `memory_consolidation`, `guardian`, ...), or an
internal source. It reads `rollout-*.jsonl` and the `rollout-*.jsonl.zst` files Codex keeps
older sessions in (decompressed in memory), and reports how many it left out and how many
it could not read (a damaged file, a `.zst` that does not decompress). A session that an import of before
counted otherwise, because it went on since then, say, gets the new numbers. One that went through Argus
keeps those of its requests.

Codex's compactions are not background requests: codex-rs maps a `compact` sub-agent, but
no request sends one. Codex asks for a compaction's summary within the conversation
itself, with `request_kind` `compaction` in the turn metadata. That request gets no new
pack (packs decided before are sent again) and is counted under the label `compaction`
with its input tokens: it re-sends the whole history, though it never forms a session of
its own (the page shows "–" for its sessions). The conversation stays what it was, and an
effort `router_apply` lowered holds for it as for every request of the conversation.

## What the user asked

Codex and its IDE integration put context in front of what you type: the open files and
the selection under `# Context from my IDE setup:`, referenced chats, and (in the desktop
app) mentioned files. The part you typed follows the line `## My request for Codex:`.
When a typed message starts with a `#` heading and has such a line, Argus reads what comes
after the first one for the task shown on the page, for the router, and for a new
decision about a pack (starting points, the size check, the words of the conversation). A
message that does not start with a `#` heading, or has no such line, is read whole, as
before; a message with nothing after the line (attachments only) is not the task, and the
next typed message is. The pack is still named in the ledger by the whole message, so a
pack decided from the whole message before this version is sent again as it was, and a
conversation with no cache key and no thread header keeps its key (from the first 200
characters of the whole message). The layout of the desktop app's file preamble is not
public: until one is known, a message without the line is read whole.

Codex marks more messages as yours than the ones you type: a goal (`/goal`), a task that you
scheduled in the desktop app, and your answer to a question that the model asked while it works.
It writes a frame of its own around those, which the models know. The enhancer leaves them as
Codex wrote them. A pack goes by the goal or the task alone, and an answer gets none. The same holds
for `/init`, whose text is all Codex's own, for a plan that you accept in Plan mode, and for a prompt
of `codex exec` with a text piped into it, which Codex puts between `<stdin>` and `</stdin>` below the
prompt. Up to version 0.5.0 they were rewritten like a typed message; one that was sent so stays so.

What you type in Codex's Plan mode goes out as typed too, and it still gets its pack. The model
changes nothing there, and Codex sets the order and the form of a plan; the templates ask for a
change and a report of it. For the same reason a conversation that begins in Plan mode has no focus
line, in either half of its test.

### Turns for a workspace

A teammate's post can start a turn of your agent (`docs/TEAM.md`). Others wrote a part of its prompt, and others
read its answer. So the proxy adds nothing that this computer knows: no pack, no template, no note, no focus or
batch line and no recorded profile. What was added to a request before stays, byte for byte. Tool outputs are
shortened in it as in every conversation, and its tokens are counted like those of others. Such a turn is no part
of the A/B comparison, and its reasoning effort is not lowered.

What the graph knows about the question is in the prompt already: the agent of the workspace asks for it, and
only the code is in it, neither remembered facts nor earlier work. A run in a branch gets nothing of a repository
that it has a copy of: the graph is that of your own checkout, and the branch can have other code. Its graph tools have an address of their own,
see "Run it".

## Long sessions

The page shows each session's requests and its input tokens per request (its input
tokens over its requests); a session recorded before v0.0.2 stored no request count and
shows "–" for both. The table lists the newest 50 sessions that are not Codex's background
ones and the newest 10 background ones, so hundreds of approval reviews cannot push a long
session out of it. Under it, a note names every stored session (not only those of the
table), background ones and those of an `argus ab` run left out, with at least 50 requests and more
than 150,000 input tokens per request on average, the latest first, each with when its
last request was recorded: every request of such a session re-sends that many tokens. The
status gives the same list (`long_sessions`, with `started_at` and `finished_at`).

It is a report only; what to do is your choice. Two things make each request smaller: a new
session per task, and a lower limit for the compaction.

## The compaction limit

When the context of a conversation reaches a limit, Codex compacts it: the model writes a summary,
and the conversation goes on from that and the messages Codex kept. Until then every request sends
the whole context again. Codex's own limit is 90% of the model's context window: 244,800 tokens of a
window of 272,000, which most models have, and 450,000 of the 500,000 that GPT-6.2 Sol, GPT-6.1 Sol
and GPT-6.1 Terra have in newer versions of Codex. `compact_limit` (150,000 unless you change it) sets
a lower one, and writes nothing into Codex's configuration.

**How Codex gets it.** With a ChatGPT sign-in Codex asks for its list of models through Argus
(`GET /v1/models`), when it starts, then every four and a half minutes, and when an answer of the
provider names another list than the one it has. Each model in the list
can have a limit, `auto_compact_token_limit`. Argus writes the number there on the way back:

- only where the list has none, and only when it is below 90% of the model's window, where Codex
  compacts anyway;
- never for `codex-auto-review`, Codex's approval reviewer: Codex keeps a limit of yours away from it
  as well;
- and changes nothing else. Every other byte of the list stays as it came, and so do the headers
  (`ETag` and `X-Models-Etag` among them) except for the length.

A list that Argus cannot read goes through byte for byte: one that is compressed, broken or larger
than 8 MiB, and the other kind of list that an API key gets.

**When you change it.** Argus remembers which limit the Codex of each conversation has. When that is
another one, the next answer in the conversation carries `x-models-etag: argus-<limit>` in place of the
provider's own: Codex takes that as a new list, asks for it, and has the new limit from your next
message on. Nothing else in the answer changes. That is done once, and up to three times when Codex does
not ask for the list. A conversation that was open when Argus started is told once as well.

**What counts in the end** (Codex 0.160.0 and 0.180.0):

- `model_auto_compact_token_limit` in a settings file of Codex wins over the list. Argus reads your
  `config.toml`, `/etc/codex/config.toml` and the files a company manages, and the page says which of
  them has a limit. It does not name one in a project's own `.codex/config.toml`, in a profile
  (`<name>.config.toml`) or after `-c`; these win too.
- No limit is higher than 90% of the model's window, or of `model_context_window` where you set that.
- Codex finds a model's entry by the start of its name: `gpt-6-luna` also counts for
  `gpt-6-luna-2026-12-01` and `openai/gpt-6-luna`. A model without an entry, such as one you wrote into
  `config.toml` before your account has it, gets no limit from Argus;
  `model_auto_compact_token_limit` in `~/.codex/config.toml` counts for it too. The status says so when a
  conversation of the last day used such a model.
- A list that your company keeps itself (`model_catalog_url` of a provider) comes through Argus only when
  that address is Argus's own. From anywhere else its models get no limit from Argus. The line in
  `config.toml` counts for them as well.
- Codex keeps the list for five minutes on the disk. A `codex exec` that starts within that time after a
  change can still run with the limit from before. The next one has the new one.
- The terminal app of Codex works through a server that it keeps in the background. When that one is
  older than the connection to Argus, Codex 0.160.0 asks OpenAI itself for the list and never gets a
  limit from Argus. `codex app-server daemon restart` starts it anew.
- Codex 0.160.0 compares the limit with what the conversation has so far. Newer versions (seen in
  0.180.0) count the message that waits too, so the summary can come one message earlier.
- With an API key Codex behind Argus does not fetch this list: it knows only the models that are built
  into it, and one that is newer than your Codex is missing in its picker. Write
  `model_auto_compact_token_limit = 150000` into `~/.codex/config.toml` yourself then.
- A Codex that Argus starts itself, for an issue or a chat, gets the limit along with its other
  settings, also with an API key, when Codex is not connected and when it is set to another address or
  provider, unless one of the files that Argus reads has one, or the project's own `.codex/config.toml`
  in a project that Codex trusts: it leaves the settings of any other out. There it wins over one that
  the list has for a model.

**What a lower limit costs.** Codex works from its summary after a compaction, not from the whole
history, so it may have to read files again. Each compaction is one more request over the whole
context, and what follows it is new to the provider's cache. Argus then retires the packs of older
messages (see "How long a pack stays"). "What if Codex compacted sooner?" estimates both sides for
your own past sessions.

**When a compaction leaves much.** Beside the summary Codex keeps up to 64,000 tokens of your own messages, and its
instructions and tools come on top. When that is close to the limit already, the next compaction comes after a few
requests, and then the next: each costs a summary, and everything behind it is written to the provider's cache anew. So
Argus looks at the first request after each compaction. When that one has more than three fifths of the limit, Codex gets
a higher one: five thirds of what was left, rounded up to 10,000. 100,000 tokens left make a limit of 170,000. It holds
for a day after the last such compaction, or until Argus starts again, and for all conversations, as Codex has one limit
for each model. `compact_limit` stays what you set. The log has a line with the numbers, and `compaction` in the status
has `limit` (yours) and `now` (what Codex gets).

**It is not part of the comparison.** Codex has one list for all conversations, so the limit holds in
those that are held out as well, and in both arms of `argus ab`. No number of either shows what the
limit does.

The status says how it stands (`compaction`):

| `state` | Meaning |
|---|---|
| `argus` | Codex has the limit that is set here. `text` also says where it does not count: a model with a limit of its own, or one without an entry |
| `config` | A settings file of Codex has a limit of its own, which wins, also over a `compact_limit` of 0; `config_limit` and `config_source` say which |
| `waiting` | Codex does not have the limit yet: it has not asked for its list since Argus started or since the limit was changed. Or it cannot have it: Codex is not connected, works with an API key now, Argus could not read the list, or no model in it takes the limit. `text` says which |
| `off` | `compact_limit` is 0 |

`models` is the last list Codex asked for: per model its window, the limit the list itself had
(`own`) and the one Codex got (`limit`). `asked_at` is when that was. Both are empty after a restart of
Argus, and once Codex works with an API key. (When it had a provider of your own before that, they stay
until Argus restarts.)

## Models on this computer

A request whose `model` begins with `local/` is for an open-weight model on this computer
([how to set one up](DESKTOP.md#models-on-this-computer)). Argus answers it itself (crate `argus-local`): it asks a model
server here with OpenAI's older chat completions, and writes the answer as the Responses API does. Codex 0.180.0 cannot use
such a server directly: it refuses `wire_api = "chat"`. Argus is no model server itself.

Two ask for them: **Argus's own agent**, which does the work on issues, in chats and in workspaces with such a model, and Codex, for who
wants it. The agent asks at the same address with the header `X-Argus-Agent: 1`: then no skill is named and no graph call is
awaited, as its turn has both.

**Nothing of it goes to the provider.** That holds for every path, and for a model that was removed meanwhile, whose
request gets an error with what to do. Only programs of this computer may ask, with the checks of
[the page's API](#the-pages-api). The address of a model server is taken only when it is one of this computer
(`127.0.0.1`, `localhost`, `[::1]`).

**How Codex learns of them.** Argus puts an entry for each at the end of Codex's list of models: its name with "(this
computer)", two levels (Low answers at once, Medium thinks first, where the model can), its window, and the length at which
Codex compacts. Everything in front of that stays as it came. Codex asks for the list every four and a half minutes, and at once
when it used a model that it had no entry for (`codex -m local/<name>` right after you added one): the answer makes it ask.
The lists in Argus's chats and on its Board have a new model at once.

**What the model server gets**

- Codex's long instructions are replaced by short ones. Yours, and those of a plan or an `AGENTS.md`, stay.
- The tools as functions: the shell, `apply_patch` with its format explained, your MCP servers. Left out are the web
  search, pictures, and tools for the windows of Codex's terminal. Where the window is small and the tools would take more
  than a quarter of it, the shell and `apply_patch` go first, then the graph's search.
- When the request is longer than the window, the oldest outputs of tools are cut in the middle first, then old messages,
  and your newest words last; a note says where something is missing. An `AGENTS.md` has at most a third of the room from
  the beginning, and what Codex keeps of your messages beside a summary a quarter. When the server still says that it is
  too long, Codex is told that the context is full, and compacts.
- Codex compacts at four fifths of the window. What no compaction takes away (tools, rules, your words) can be near that in
  a small window, and Codex would compact after each step. So it is told a lower total until a compaction can win a quarter
  of the window.
- A summary is asked for with the same beginning as the request before it, so the server has read that already. A model that
  goes on with the work instead is asked once more without tools. Codex gets the summary as a compaction of its own, which
  begins with `argus-local-1:` inside. When you go on with another model, Argus sends that as a plain message: OpenAI
  cannot read it, and never gets it in Argus's form.

**What comes back** goes to Codex piece by piece: text, thinking, and each call of a tool once it is whole. A call of a tool
that does not exist, or with broken arguments, goes to Codex too, and Codex answers the model with the error. A patch
gets its first and last line where the model left them away. A call that the model wrote as text, in `<tool_call>` or as a
block of JSON with the name of a tool that it has, becomes a real call, and that text is not shown. An answer that begins
with "as a language model I cannot …" or the like, although there are tools, is not passed on: the model is asked once
more, with a note behind your words that the tools are its own. "I cannot write code" is treated the same way, with a note
that it can. Only an answer that may begin so waits for its first 240 characters; any other is passed on at once. This is
done for Codex and for Argus's own agent. While the model is silent Argus sends something every 15
seconds, or Codex would give up; after 15 minutes without a word of the server Argus gives up.

**What Argus leaves alone.** Such a request is not rewritten by the rules of this document, has no pack and no template,
is not recorded, and no saving is counted for it. Argus's estimates of costs leave these conversations out. The graph tools
(MCP) and `argus wrap` work as with every model.

**llama.blood** is started for a model file with a free port of 127.0.0.1, one conversation at a time, and its cache of
prompts in `~/.argus/local-cache` (at most 8 GB, readable only by you). It holds the text of your conversations with these
models in the form of numbers: delete the folder when you do not want that. Argus ends the server after 10 minutes without
a question, when another model is asked for, and when Argus itself ends. One that a crash left behind is ended at the next
start, after a look that it is that program.

**Files** in `~/.argus`: `local-models.json` (what you set), `local-server.json` (the server that runs), `tools/` and `models/`
(what Argus fetched), `local-cache/`. The log has the name of the model, times and numbers of tokens, and no text.

**Docker.** A server is Docker's when its address has `/engines/`, or when it answers `GET /models` with Docker's list,
whatever its port. Argus keeps the address `<root>/engines/v1` and sends the window to `POST /engines/_configure`
before the first request, and again when Docker forgot it. On a Mac it looks for the port with `lsof`, among the
programs of Docker only, and asks each of up to 8 ports `GET /models`. What a model in its full form needs is read from
its `config.json` in `~/.docker/models`: its weights, the window, and 0.6 GB to work in, compared with about two thirds
of the memory. Above that it is not started. `POST /models/create` lets Docker fetch a smaller form, and only one that
the card has shown.

## Skills

Codex puts a list of all skills into every conversation: `- name: about (file: …)` in a developer message. The list has a
budget, `[skills] max_context_tokens`, which is 2% of the model's window and at most 10,000 tokens (Codex 0.180.0). When
it is used up, Codex leaves out what the skills are for, then whole skills, and shows "Exceeded skills context budget".
What is left is a list of names.

**What Argus does.** It reads the same skills and names those that fit a typed message, at most three, behind it:

```
<skills_that_may_fit>
Skills on this computer that may fit this request. Does one fit? Then read its file before you start, and follow it. Else go on without them.
- pdf: Read, fill, merge and split PDF files (file: /Users/sam/.agents/skills/pdf/SKILL.md)
</skills_that_may_fit>
```

- **Which fit** is counted from words, without a model: words of the message that are in a skill's name or description, rare
  ones more than common ones. A skill has to win clearly, or none is named. It is a guess, and a wrong one costs its line.
- **Once per message.** What was decided goes out with the same bytes in every later request, so the provider's cache
  holds. A skill that the conversation knows already, from Codex's list or from an earlier message, is not named again.
- **Messages that are left alone:** commands (`/…`), what Codex or another agent writes by itself, and a turn for a team
  workspace. Held-out conversations get the line like the others, so a comparison does not show what it does.
- **A model on this computer** gets the same block. Codex's own list is not in its window when that is under 24,000 tokens.
- **Work on an issue** gets them too. Argus's own small agent and the API providers cannot open files outside of the
  repository, so they get the text of the best one, up to 12,000 bytes.

**Where skills are read:** `.agents/skills` from the folder up to the top of the repository, `~/.agents/skills`,
`~/.codex/skills`, `/etc/codex/skills`, and the plugins that are on in `config.toml`. `~/.claude/skills` only when you
switch it on: those are written for Claude Code. A skill that `[[skills.config]]` switches off is not there, and one that
may only be called by its name is never named by Argus. Argus never changes a skill.

**Codex's own list** goes with `argus codex skills off` or the switch in Settings → Skills: two lines in `config.toml`,
`[skills]` and `include_instructions = false`. `argus codex skills on` takes them out again, and so does
`argus codex disconnect`. Codex itself still knows every skill: `$name` works. It counts in new conversations.

`skills.json` in `~/.argus` holds what you chose: on or off, Claude Code's or not, and per skill `always` (at most five, with
the first message of each conversation) or `off`. The log does not say which skills were named.

## Code mode

Current models run tools from a JavaScript script (a `custom_tool_call` named `exec`).
Its result is a status part (`Script completed`, wall time) followed by one `input_text`
part per `text()` call; the script is only read, and the status part, the number of
parts and every part that is not text stay as they are.

- **One command.** When the script calls `tools.exec_command` exactly once, outside any
  loop or function, with a `cmd` written as a plain string, the printed text is treated
  as the output of that command, as if it had been run directly.
- **Several commands.** Accepted only when every call has a literal `cmd` and runs once
  at the top level, each as `const|let|var NAME = await tools.exec_command({...})` or in
  one top-level `const [a, b] = await Promise.all([tools.exec_command({...}), ...])`;
  every `text(...)` is a top-level statement that prints `NAME.output` or
  `(await tools.exec_command({...})).output`; each command is printed exactly once; and
  nothing else calls `tools.`, uses `console`, or uses the names bound to the results.
  Part k is then the output of the command the k-th `text()` call prints, but only when
  the number of text parts equals the number of `text()` calls. Codex merges every part
  into one under a truncation warning when the output is over its budget, and a script
  error adds a part; in either case the parts are judged by content alone.
- **Exec results printed as JSON lines.** A script that prints a whole exec result gets
  a line such as `{"chunk_id":"..","wall_time_seconds":0.4,"exit_code":1,"output":".."}`.
  A line is read only when it is one JSON object with a string `output`, an `exit_code`
  or a `chunk_id`, and no key other than Codex's exec-result keys (`chunk_id`,
  `wall_time_seconds`, `exit_code`, `session_id`, `original_token_count`, `output`). Its
  output is decided on its own (by the script's command when it runs one, by content
  otherwise) and spliced back between the line's original bytes, and only when encoding
  the decoded output again gives back the exact bytes; a line cut short or not exact stays
  as it is. The exit code comes from the line, and a `session_id` without an exit code
  means the process is still running. Parts of a script with several commands are not
  read this way: they print `.output`, not whole results.
- **Anything else** (a computed command, a loop, a script the proxy cannot read) is
  judged by the content of its output alone, which only cleans escape codes, shortens
  recognised check runs and long lists of numbered search matches (`path:line:text`, or
  rg's heading layout); a line that merely starts with `name:` (YAML keys, test ids,
  `host:port`) is never taken for a match there. A long output that is none of these is
  cut by `long_output`, and lines that stand further up already are left out by `repeat_lines`,
  but not when the script calls a tool that is no command, such as one of an MCP server: what a
  tool answers stays whole. What `wait` and `write_stdin` bring is judged by the call that started
  the command, and stays whole when that call is no longer in the conversation.

## RTK

[RTK](https://github.com/rtk-ai/rtk) condenses command output before the agent sees it.
Argus never shortens an output twice:

- `rtk proxy <cmd>` and `rtk bypass <cmd>` print the raw output: read as `<cmd>`.
- `rtk <cmd>` has been condensed by RTK: only `inert` applies.
- Output that carries RTK's markers (`rtk recall <hex>`, `[rtk:`, `lines omitted by rtk`,
  `[full output: `, `full output in recall file]`, `[full diff: rtk `) also gets only
  `inert`, and is counted as condensed upstream. A file read or a diff that merely
  contains these words is still treated as a read or a diff.

## Commands shortened before Codex reads them (`argus wrap`)

The rules above change what Codex sends. `argus codex wrap on` also changes what Codex reads in the
first place: Codex runs `argus wrap git log -20` instead of `git log -20`. This reaches what the
rules cannot: commands in code-mode scripts the proxy cannot read, outputs from 200 tokens up
(the rules need 400), and long outputs before Codex cuts their middle out.

### How it gets in front of a command

The hook (`argus hook codex`, a `PreToolUse` hook in `$CODEX_HOME/hooks.json`) is started by Codex
before each shell command and gets the command line. It answers with the same line with
`argus wrap` in front of the commands it knows, or with nothing, and then Codex runs the line as it
is. It takes about 15 ms. Whatever goes wrong in it, the command runs unchanged. Codex applies its
sandbox and its approvals to the changed line, and shows it: `argus wrap git log -20`, no longer as a
search or a listing. The model gets only the output. Other hooks before a command
(`PreToolUse`) get the line as the model wrote it, those after it (`PostToolUse`) and
`PermissionRequest` hooks the changed one; `argus codex status` names those in your own Codex
settings, not those in the `.codex` folder of a project.

A line is left alone:

- when a rule may be about any command in it, or about `argus` itself: rules in `$CODEX_HOME/rules`,
  `/etc/codex/rules` and a project's `.codex/rules`, and what a company requires
  (`requirements.toml`, managed preferences). A rule looks at the first words of a command, and those
  would be others. A rule file with more in it than plain rules may be about every command. Codex
  reads its rules once, when a session starts; so Argus notes those it finds at each command
  (`codex-sessions` in the data folder, for 60 days), and a rule that is gone from
  the disk still counts;
- when the approval policy is not `on-request` or `never`;
- when Codex asks to run it outside the sandbox, with more permissions, or in a terminal (in a
  script `argus wrap` sees the terminal itself, and changes nothing);
- when Codex may run commands on another computer (`environments.toml`, `CODEX_EXEC_SERVER_URL`), or
  says that this one runs there, as newer versions do;
- when the program's name is a function, an alias or built in, in the shell Codex starts. Argus asks
  that shell: once a turn, and again when one of its start files (`~/.zshenv`, `~/.zprofile`,
  `~/.bash_profile`, ...) has changed or Codex has noted what your terminals have
  (`shell_snapshots`). It starts it as Codex does for a command, as a login shell and then as a plain
  one, with what Codex noted and with the variables of a command (`CODEX_SANDBOX`,
  `[shell_environment_policy] set`, ...). It does so twice at the same time, with all variables of
  that moment and with a few of yours (`HOME`, `USER`, ...), since a start file may do less when the
  others are set. This takes a few milliseconds more than your start files take. Without an answer
  after 4 seconds nothing is wrapped in that turn. The next turn asks once more, and after a second
  time Argus waits until a start file changes. zsh and bash are both asked when the call names a
  shell. A function or an alias that stands in a start file itself counts whenever it is set. The
  shell is asked in your home folder, never in the project's, and without the project's folders in
  `$PATH`: what a start file loads or runs from there would be outside of Codex's sandbox. The
  project's are the folder the session began in, the one Codex works in and the one the command
  starts in, also where a link or `..` in `$PATH` leads there. So what yours load from elsewhere for
  one folder only is not seen;
- when the line itself gives a name to something else (`alias`, `eval`), or loads a file (`. ./env.sh`)
  that does so for the program, or that Argus cannot follow. Such a file is read, never run;
- for `docker`, `kubectl`, `gh` and others that talk to a server or a daemon, where Codex may have to
  ask you first: not with full access, nor in a session that began with `codex exec` and in its agents,
  where nobody is asked. One that you began in the terminal counts as such also when `codex exec resume`
  goes on with it;
- for a command in a pipe, a loop, a substitution, a subshell or the background, or whose output
  goes to a file, and in a line with a here-document (`<<EOF`);
- in a code-mode script that does anything with an output but print it;
- with `ARGUS_RAW=1` in front, or in Codex's environment: `ARGUS_RAW=1 codex --no-daemon` is a
  session without the wrapper. `--no-daemon` belongs to it: without it the terminal app of Codex
  works through a server in the background, which has the environment of the `codex` that
  started it, for all later sessions too;
- when Codex keeps no file of the session, since then nobody can tell the policy;
- when `~/.zshenv` prints something: Codex then cannot read what the hook answers;
- once the hook is turned off, also in a session that still starts it.

### What the output becomes

| Command | Codex reads |
|---|---|
| Tests, linters, type checks, builds (also `npm test`, `make check`, ...) | what the `check` rule makes of it: the failures and warnings the tool listed and what else was printed, or the result. `npm test`, `make check` and the like can run several programs, so of the lines the result has no room for, those that say something failed or are unlike all the others stand below `also printed, unlike the rest:`, in up to 250 tokens. When nobody can read what `npm test`, `make check` and the like printed, more than 4,000 tokens of it are cut as the proxy's rule `long_output` does it. So is any other failed run in which nobody can read what failed, once it is longer than Codex would show; where that rule would leave it whole, the lines around the errors and the end stay, and where no line looks like an error, it is cut all the same. When not all errors fit, a few test failures come before hundreds of a linter's remarks, and the closing line says that only some are there |
| `git log` | one line per commit: name, day, author when there are several, subject. Up to 5 commits keep their messages; of more, `[+N lines]` stands for each message. With patches it is read as `git diff` is |
| `git status` | without git's hints; 30 or more files by folder |
| `git diff`, `git show`, `git log -p` | the patches, without those of lock files, built, generated and deleted files. When the rest is over 8,000 tokens, more files are left out, or all but the first part of one. Each is named with what happened to it (new, renamed, a changed mode, binary, in conflict), its size and its lines in the kept file. A diff by words (`--word-diff`) stays as it is |
| `ls -l`, `ls -R` | names and sizes (and dates when the options ask for them), or one line per folder; a name with a blank in it is in quotes |
| `find`, `rg --files`, `fd`, `git ls-files` | one line per folder; over 1,500 tokens only some names of each, or how many there are |
| `rg`, `grep`, `git grep` | nothing changes for a direct call, where `search_cap` puts the files of your task first; in a script, or when Codex would cut the output, the matches are capped the same way |
| `tree` | a space per level in place of the drawn branches; a very large one only to some depth |
| `ps` | with its usual columns: the 25 busiest processes (or the first 25 when it was told how to sort them), and the names of the others |
| `docker logs`, `kubectl logs`, `journalctl` | of more than 7 entries that differ only in time and numbers the first two, the last, and how many there were. An entry is a line with the indented ones below it, or a whole stack trace. A number with few different values, such as a status or an exit code, makes another kind of entry. Errors are alike only when they differ in nothing but the time they were written at. What is still more than Codex shows is cut like a long output (`long_output`): its start, its end, and what went wrong in between |
| `gh run view --log` | each job and step named once, without the times, and entries alike counted within each step; what is still too much is cut as the logs above are |
| JSON (`gh api`, `--json`, ...) | without the whitespace |
| `cat` of a lock file | its packages, `name@version` |
| `docker build`, `terraform plan`, `pre-commit` | without progress lines, when it went well |

In Codex's sandbox Apple's `git`, `make` and `python3` may first print some lines about a cache file
they cannot write. They are left out of an output that is shortened, and its closing line then says
so; in a log, and in what `grep` or `rg` found, they stay.

An output under 200 tokens stays as it is, and so does one whose short form would be more than 70%
of it, one that does not read as expected, and one that takes more than 10 seconds to shorten. When
Codex would cut such an output, it is at least printed as a terminal shows it, with repeated lines
counted, if that is so much shorter. File reads other than of a whole lock file are never
shortened: Codex edits against them. Installs, `git push` and the like are not wrapped: a company may
have put a check of its own in front of `npm` or `pip`, and a push may ask for a password. A command
that reads a file with a whole output is not wrapped either.

A command that takes long says so after 8, 25 and 55 seconds and then every minute, with its last
line, so Codex sees that it is alive; sooner when Codex said that it looks sooner (`yield_time_ms`).

### The closing line and the file

A shortened output ends with a line like this:

    argus: commits as name, day and subject; [+N lines] is a message left out; 710 of 6607 tokens shown, whole output: /tmp/argus-501/3f2a9c1b04.txt

Of an output over 16 MB Argus looks only at the beginning and the end. The line between the two says how
much is left out, and that nobody searched that for errors.

The file has the output byte for byte, of a very large one the first 64 MB, and then the line says so.
It is in `/tmp/argus-<uid>`, or in `$TMPDIR` when the sandbox closes `/tmp`; only the user can open the
folder. A file goes two days after it was last used, the oldest first when they are more than 512 MB
together; those of the proxy's rule `long_output`, whose names start with `long-`, are in the same
folder and count with them. In a sandbox that can write nowhere there is no file, and the line says to
run the command with `ARGUS_RAW=1` in front. A command that fetches something and names a password, a
token or another secret is never wrapped, so its output is not kept.

### How it is counted

The proxy reads the closing line of each output when it first sees it. "Shortened before Codex" (page,
`argus report`, Settings of the app) counts the outputs, their tokens before and after, and how often
Codex opened a kept file. What counts as "before" is what Codex would have shown: at most the
`max_output_tokens` it asked for, and never more than its own limit (`tool_output_token_limit` in
`config.toml`, else the number for the model in its list of models, 10,000 for most). What a fork or a
sub-agent starts with is not counted again. "Kept out of requests", the app's
"Tokens saved" and "Calculated, not measured" include these tokens on every request that would have
carried them. The table of the rules does not: its rows are the proxy's own rules.

## Rule modes and shadow

Every rule runs in one of three modes, set per rule on the page or in `daemon.json`
(`rules`):

- **off**: not run.
- **shadow**: run, and what it would have sent is counted (items, tokens before and
  after, and whether its follow-up calls recovered the content); the original is sent.
- **on**: its result is sent.

A mode applies to items seen from then on; an item already sent keeps its bytes. The
master switch "Apply the rules to tool output" (`shorten_outputs`) off means new items get
no rule at all, not even in shadow. `rerun_delta` and `read_delta` are measure-only: `on`
is treated as `shadow`. The lossy rules are `check`, `search_cap`, `skeleton`,
`line_clip`, `noise`, `lockfile`, `long_output` and `repeat_lines` (what it leaves out is in the
request, but Codex may still ask for it again); `inert`, `path_fold`, `json_minify` and
`repeat_pointer` are lossless. In shadow `long_output` writes no file.

In shadow or on, the skeleton rule also records, for every eligible read of an indexed
file of 16 KB to 2 MB, its cohort (language and size band: 16-64K, 64-256K, 256K-1M,
1-2M), what a skeleton would save, and whether the file was patched within the next 5
calls. In shadow a file counts once, as in `on`, where its next read is sent whole: a
re-read of the same file (identical or another window from line 1) adds nothing to the
shadow total or the cohort, so the total says what `on` would save. Only a restart can
count a file again. Nothing promotes a rule by itself: you switch a rule to `on` after reviewing its
counts.

## Recovery rate and demotion

For each item a lossy or measure-only rule changed (or, in shadow, would have changed),
Argus watches the next calls in the same conversation, read from the history each request
carries: 3 calls, 5 for a skeleton. The item is judged once that many calls exist. It
counts as recovered when one of those calls:

- runs its producer again (program and arguments, or for `long_output` and `repeat_lines` the
  same script) with no change in between; an `ARGUS_RAW=1` re-run counts even after a change;
- reads the file that has the whole output, or searches in it;
- reads a range one of its markers named (`sed -n 'A,Bp' file`; a whole read of that file
  covers it), or with no change in between lines of a file that `repeat_lines` left out;
- searches or reads a file its note listed as left out;
- for a skeleton, patches the file that was read.

Every 50 recorded responses the daemon adds up each rule over the stored sessions of the
last 30 days (each session counted for a rule only when it started at or after the rule's
`rule_since`). A rule set to `on` with at least **200** judged items and a recovery rate
above **15%** is demoted: it runs in `shadow` for new items, items already sent keep their
bytes, the reason (`recovery 18.5% over 214 items since 2026-11-02`) is saved in
`daemon.json` (`demoted`) and logged. A rule with at least 200 judged items and a rate
below **5%** is shown as healthy. "Re-enable" on the page removes the demotion and sets
`rule_since` to now, so earlier items no longer count. These numbers are fixed in code
(`crates/argus-proxy/src/rules.rs`: `FOLLOW_UP_CALLS`, `SKELETON_FOLLOW_UP_CALLS`,
`MIN_JUDGED`, `DEMOTE_ABOVE`, `HEALTHY_BELOW`) and were set before any data.

If `daemon.json` cannot be read, the daemon starts from the default settings (rules at
their default modes, not all in shadow), keeps the list of folders when it can still be
read, copies the file to `daemon.json.unreadable`, logs a warning and shows it on the
page. The file's settings are left as written until settings are saved from the page.

## Measurements added in v0.0.6 (counts only, nothing is changed)

- **Scripts Argus could not read.** An output of a code-mode script that Argus cannot split
  per command (a loop over a command array, outputs joined in one `text(...)`, computed
  `cmd` or `workdir`, an `apply_patch` and an `exec` in one script) is judged by its
  content only. The page counts those outputs of 400 tokens or more (smaller ones could
  never be shortened), once each, and shows their tokens and share of tool output ("Scripts
  Argus could not read"). Restoring an item from the ledger or a later request counts
  nothing again. The count does not enter any rule's items or "Removed from tool output".
  The scripts are still not read; of their outputs `long_output` cuts the long ones that are
  what a program says while it runs, and `repeat_lines` leaves out what stands further up already.
- **The approval reviewer (guardian).** The page says its sessions are reviewer threads (one
  per fork or replaced trunk), not approvals, and its requests include resampled denials and
  retries, and shows parents, threads, single-request threads and requests per parent. For
  each guardian request Argus also compares, per item (instructions, tools, each input item),
  its start with the previous request of the same parent and sets that against the
  provider's cached tokens: "shareable but not cached" is an upper bound, split by overlap,
  gap over 300 s, same or different cache key, same or new thread, and whether Argus changed
  bytes. Memory keeps only hashes and token estimates for the last request of up to 64
  parents, each dropped after an hour. No text is stored and no request changes.
- **Packs.** The packs line also counts typed messages that got no pack because 6 stood
  before them in the request, and typed messages first seen while their folder had no graph
  yet (no pack, for good). Versions before 0.5.0 also counted packs that a compaction had
  taken away: the line says how many messages got none only because of those. The folder
  list shows how long its last index took.
- **Graphs on disk.** Each graph folder records the project folder it was built for
  (`root.txt`). The page and `argus graphs` list every graph with its size and whether its
  folder is listed; removing a folder from the list says how big its graph is and where.
  Nothing deletes a graph by itself: `argus graphs --delete <name> --yes` (or the page's
  button) does, after you confirm, and refuses a graph of a listed folder.
- **The background table** shows cached and uncached input per label (a "-" for sessions
  recorded without it), and the compaction row shows "-" instead of 0 when none of its
  requests counted input.
- **A comparison** shows "–" for a value nobody has yet, not 0.
- **The Configuration entry column** of the fixed-prefix table carries advice for the
  groups Codex has a switch for (all sub-agent tools: `[agents] enabled = false`;
  `request_user_input`; an MCP server or the plugin that declares it). Keys were checked
  against Codex 0.160.0 and 0.180.0 and may differ in other versions; a tool with no known switch has an
  empty cell. Argus never writes the file.
- **Task labels.** On the page, a mention link such as `[$name](path)` shows as `$name`.
  Image and audio label lines of an attachment are left out of the text the task and the
  pack are read from. What is stored and sent does not change.
- **Slow status.** A status call over 200 ms logs `status_ms` and the record count in
  `serve.log`, to measure before the page's reads are cached.

## Holdout

"Share held out" on the page (`holdout_share`, 0 by default, from 0 to 1) holds out a share of
new conversations. A held-out conversation goes out without Argus's shortened outputs, packs and
notes: every rule runs in shadow, and packs and maps are decided and counted but not added. It
still gets two things from Argus: the requests you type are put into their templates, as in every
other conversation, while "Rewrite each request you type" is on, and `argus wrap` shortens what its
commands print. So the comparison does not show what the templates cost, nor what the wrapper saves.
A conversation is assigned once, when it is first seen,
from the first 16 hex characters of the hash of its `prompt_cache_key` (which Codex
shares between a parent and its sub-agents); a share of 1 holds out every conversation. A
copy of a conversation goes into its parent's arm (see "Copies of a conversation").
A sub-agent always follows its parent: it takes the arm, the share and the groups for "Focus line"
and "Read several things in one step" that the parent started with, also when you changed the
settings in between or set the share to 0. Only when Argus does not know the parent does the
sub-agent get a place of its own.
The arm is stored with the session (`proxy` or `proxy-holdout`), with the share that was set when
the conversation started (`share`), and kept across restarts.
A background session (see "Codex's background requests") is never held out and is left
out of the comparison. So is a run of the issue board: it has its brief in either arm.
`argus wrap` works in both arms, since it runs before a request is made: the comparison shows what
the proxy saves, not what the wrapper does. `argus ab` runs its half without Argus with
`ARGUS_RAW=1`, so there the wrapper counts as part of Argus.

The two arms are compared under "Does Argus save?" (next section), over the conversations
of the last 30 days that were placed in an arm at random: those that started while the
share held out was above 0 (stored as `randomized`). One that started while the share was 0,
or was stored before Argus recorded this, is left out. A held-out conversation gives up
whatever the rules would have saved in it. The arms differ in the rules, the packs, the
notes below when they are sent and, with `router_apply` on, the effort, so the difference is
that of all of it together. It does not include the templates for your requests, which both arms
have (or neither, with "Rewrite each request you type" off), so no comparison on this page sees
what they cost or bring. The calculated saving counts their tokens (see below), and `argus ab`
measures them: its off arm goes without them.

The status JSON still has `holdout` for apps from before that section: per-session medians
of input, cached, uncached, output and reasoning tokens, model requests and tokens not
sent, with the difference (proxy less holdout) and its 95% bootstrap interval, once both arms
have 30 sessions, and what was left out (`left_out`, `left_out_note`). A short question
counts in them as much as a day of work, and every copy of a conversation counts as one of
its own, which is why the page no longer shows them.

`argus ab` names its arm in the settings (`ab_arm`, `on` or `off`, never read back from
`daemon.json`, so a restart ends it). A conversation that starts while it is set keeps it:
it is listed in the session table, and left out of the cards (sessions, tokens, tool
output removed and packs added; `saved` in the status), the long-session note and the
proxy's row of "Before and after", which shows it on a row of its own. Runs recorded
before Argus tagged them cannot be told apart.

## Does Argus save?

The first card of the page's Savings tab, the first section of `argus report`, and `proof` in
the status JSON. It answers one question four times: for Argus as a whole, for the map
after a compaction, and for the two lines behind your first message ("Read several things in
one step" and "Focus line"). Each time a coin decides who gets the thing, and those who got it
are compared with those who did not. The answer is one sentence (`headline`) with its numbers
(`detail`), and a word (`verdict`).

### What is compared

- **A conversation** is counted once, with its copies and sub-agents (a "family"): they share
  the coin, so counting them one by one would pretend to more evidence than there is.
- **Only like with like.** A conversation is compared only with conversations on the same
  model, over the last 30 days. For Argus as a whole they must also have started under the same
  share held out: when you change the share, the conversations from before and after the change are
  compared apart and the results are averaged. Otherwise a busier week would look like an effect of
  Argus. The tests of the two lines do not need this, because their coins are always one half.
- **Every conversation counts for the cost per message and the requests per message**, however
  short it is. Something that saves requests makes conversations shorter, so leaving the short
  ones out would hide just that saving.
- **The two numbers per request need at least 10 requests.** A shorter conversation says little
  about them. When the two groups do not have about the same part of such short conversations,
  the numbers per request compare unlike things: then they decide nothing, the table shows no
  difference for them, and the sentence says so.
- **Left out**, with the number of each: conversations the coin did not place (runs of the issue
  board and of `argus ab` are among them), those that were partly in each arm, those without a
  count of requests or tokens, those on a model that has no conversation in the other group,
  those that started at a share held out with no conversation on the same model in the other group
  (counted apart: this happens after you change the share), and those recorded by Argus 0.1.0 or
  older. These old records do not say which sub-agents and copies belong to a conversation, and
  counting them one by one would make the answer look surer than it is. So for up to 30 days after
  the update from 0.1.0 there can be fewer conversations than you expect. Codex's background
  requests are not part of it at all.
- **Cost** is counted in tokens, weighed in the way the provider bills them: an input token from
  the cache counts 0.1, any other input token 1, an output token 8. It is a relative number, not
  money. The same result with other weights (0.05, 1 and 5, the price ratios of GPT-6.1 and later)
  is shown beside it: a result that holds only with one set of weights is a result about the
  prices.

Five measures: cost per message you type, cost per request, requests per message, tokens of
tool output per request, and thinking tokens per message. A message that Codex hands to a sub-agent
is not one you typed and is not counted as one. The first measure is the one that counts. A request
can get cheaper while Codex needs more of them for the same work, and only the cost per message sees
both. It also moves the most from one conversation to the next, so it needs the most conversations.
Thinking never decides an answer: it is billed as output, so it is a part of the cost already. Only
conversations in which Codex thought at all have a number for it.

The count of the messages you typed, and of the tokens their templates added, can be a little low
after a restart of the daemon. Argus then has no earlier request to compare the first one with, and
counts a message in it only when it is the last thing there and its words are new to the
conversation. So three kinds are missed: a message with the same words as an earlier one that is
still in the conversation ("continue"), one with the same words as an earlier one that a compaction
took away, and one that the model has answered already while Argus was not running. This is the same
in both groups.

### How to read it

| `verdict` | What it means |
|---|---|
| `off` | Nothing to compare: no conversation is held out, or the test is not running |
| `blocked` | Only for the tests: one is chosen, but nothing can be sent because "Add graph context" is off, or, for the two lines, because "Rewrite each request you type" is off. The headline names the switch. Switch it on, and it starts. When there are numbers from before, the answer stays and the detail says that nothing is sent now |
| `not_enough` | Fewer than 10 conversations (or compactions) in a group with a partner on the same model. No difference is given. The table can show the typical values of both groups by then, but so few conversations prove nothing. Where it can be worked out, the sentence says about how many are needed to see a change of 10% in the cost per message and, while there are too few, how many more with at least 10 requests for the cost per request |
| `saves`, `costs` | The whole 95% interval of the cost per message is on one side of 0. For the map: the whole interval of its net number is (see "The window after a compaction") |
| `saves_per_request`, `costs_per_request` | Only for Argus as a whole: the cost per request is settled, and the number of requests for the same work is not, which can turn the result around. It needs a 99% interval on one side of 0, because it is the second look at the same data. When only the 95% interval is, the answer is `unclear` and says that it points that way but may be chance |
| `unclear` | There are numbers, and the interval holds 0: it may save, cost or do nothing |

For the two lines only the cost per message decides. "Read several things in one step" asks for fewer
and bigger steps, so each request is expected to cost more, and that alone is no bad sign. With the
focus line the work may end sooner. Then there are fewer requests to share what the first ones cost,
which read everything at the full price, and each looks dearer too.

Read the interval, not the number in front of it. "8% less (between 3% and 13%)" says that the
saving is probably somewhere between 3% and 13%. The differences are ratios of typical
conversations (geometric means), so one very long conversation does not decide the result. The
interval comes from 2,000 resamples with a fixed seed, made a little wider for small groups.

### Calculated, not measured

The last line of the card needs no held-out conversation. It takes the tokens the rules removed
and the tokens Argus added (packs, notes and the templates for your requests), counts each token
as 1 the first time it is sent and as 0.1 on every later request, and sets the difference against
the cost of the conversations (`calculated` over 30 days, `calculated_today` for the conversations
worked in today, each with all its days). The line says which part the templates added
(`prompts_once`, `prompts_later`). A template can also make a message shorter; then that part is
below 0. The share over all conversations also counts what the templates added in the held-out
ones.

It is there from the first day, and it leaves out:

- the templates in conversations that Argus 0.1.0 or older recorded, or that began with it: it did
  not count them. As long as there is one such conversation in the 30 days, the page, the report
  and the app say how many there are, for example "27 of 28 conversations do not count all
  templates for your requests yet, so the real saving is smaller" (`prompts_missing` of
  `conversations`, and the sentence in `prompts_note`). So this can stay for up to 30 days after
  the update. A sub-agent or a copy that 0.1.0 recorded counts as a conversation of its own here;
- requests whose answer broke off, as when you type on while Codex answers: the provider says only at
  the end of an answer what the request used. So neither what such a request cost nor what Argus took
  out of it and added to it is counted, and what was new in it counts as new in the next one;
- cold caches: after a break the provider reads everything at the full price again;
- compactions: with a compaction limit, a conversation with shorter outputs fills up again to
  the same limit. It then holds more work, not less input, so shorter outputs save less input
  than the calculation says;
- what Codex does: a command run again because its output was shortened, or a search it did not
  need because of a pack. Only the comparison of the two arms sees that.

When the measured and the calculated number disagree, believe the measured one.

### Thinking

"Thinking" on the same tab says in a few sentences how much Codex thought in the last 30 days
(`proof.thinking`; the app and `argus report` show the same text): the tokens, how many that is for
each message you typed, their share of everything Codex wrote, their share of the cost, and whether
Argus changes them.

- **The tokens are counted.** The provider reports them with every answer (`reasoning_tokens`), as a
  part of the output tokens. They are those of all conversations through Argus, held-out ones too,
  with their sub-agents and copies. Codex's background requests and runs of `argus ab` are left out.
- **The share of the cost is calculated.** Each thinking token counts once, at the price of output,
  against the cost of the same conversations. The price ratios are those of each session's model, from
  OpenAI's public price list of December 2026:

  | Model | Input from the cache | Other input | Output |
  |---|---|---|---|
  | GPT-6.1 and the GPT-6 models after it | 0.05 | 1 | 5 |
  | GPT-6 | 0.1 | 1 | 5 |
  | GPT-5.4, GPT-5.5, GPT-5.6 | 0.1 | 1 | 6 |
  | older ones, and a model Argus does not know | 0.1 | 1 | 8 |

  Three things are not in it: one model costs more for each token than another, a request of more
  than 272,000 input tokens costs more with an API key, and earlier thinking that a later request
  carries along is billed again, as input.
- **Whether Argus changes it is measured**, or not known. It is the fifth measure of the comparison
  with the held-out conversations. With no conversation held out, the text says that nobody measures
  it.

Thinking can be a large part of what Codex writes and still a small part of the cost, because every
request sends the whole conversation again: what Codex reads costs more than what it writes. The text
gives that share too.

The tests say what they do to thinking as well. That of the focus line has it in its sentence and its
table. That of the map compares the thinking in the up to 20 requests after a compaction
(`reasoning_tokens` in `working_map.trial.effects`), over compactions recorded since v0.5.0.

A session's row shows its thinking tokens with their share of its output. "OpenAI left out earlier
thinking 3 times" in it means that the model did not get that much of its earlier thinking back and may
have thought about the same things again (see "Withheld reasoning"). What is left out only because a
new turn began is normal and is not in the row's number. A click on the row shows all the reasons.

### The three tests

Three ideas that may save more. None is proven. As installed, two of them are tested on your own work:
about half of the compactions are followed by the map, and about half of the new conversations get the
focus line.

| | Map after a compaction | Focus line | Read several things in one step |
|---|---|---|---|
| Setting | `working_map`: `off`, `shadow`, `trial` (the default), `on` | `focus_line`: `off`, `trial` (the default), `on` | `batch_reads`: `off` (the default), `trial`, `on` |
| What is sent | Where the work stood: the files that were changed and read, and what was made in them. At most 500 tokens. See "What the map names" | One line of at most 60 tokens: "Go by what the tools have shown: once the place to change is known, change it, and leave a settled question settled unless something new speaks against it. Check again only what has changed since." | One line of at most 80 tokens that asks Codex to put related read-only commands into one step. It is the same idea as the line of `argus init --batch`, in other words: a result of one is not a result of the other |
| Where | Right behind Codex's summary | Right behind the first message you type, and again behind each summary | The same place, in one note with the focus line |
| `off` | Nothing is built, counted or sent | Nothing is sent | Nothing is sent |
| `shadow` | The map is built, and what Codex looks up again is counted; nothing is sent | - | - |
| `trial` | A coin for every compaction in every conversation: half of them get the map | A coin for every new conversation, shared with its copies and sub-agents: half of them get the line | The same, with a coin of its own |
| `on` | After every compaction with a map | In every new conversation | In every new conversation |
| Compared | The tokens Codex spends to find things again, the number of those calls, and its thinking, in the next 20 requests | The five measures above | The five measures above |

**What the map names.** A compaction takes away what Codex read and wrote, and leaves a summary, which
rarely has places in it. Without them Codex searches again, or makes a second time what is there
already. So the map names, the best first:

1. the files that were changed since the summary before, then those that were changed earlier in the
   conversation, the newest first, each with the components, functions, types and tables that were made
   or changed in it and their lines;
2. the last two check commands;
3. the files that Codex read most, with the places it read;
4. who uses what is named, and its tests.

```text
- db/schema.ts (changed): table refunds 3, table order_items 8
- db/models.py (changed): Refund (table refund_rows) 7-13
- web/CartSheet.tsx (changed): CartSheet 3-9, CartLine 11-13; used by web/Page.tsx
- orders_api/routes.py: create_order 10-15; tests: orders_api/tests/test_routes.py
Last checks run: `pytest orders_api/tests -q`
```

It has at most 16 files, one line for each, only relations the graph knows for certain, and no file
contents. What was made or changed is told from the lines that Codex's patches added and that stand in
the file now: a patch that failed, or that was undone, changed nothing. A file that is newer than
the graph says so and has no line numbers. The map says that it is not complete, and asks Codex to
search for what is not in it. It has the role `developer`, because a message of the user behind the
summary would look like something you typed. A map that an older version sent keeps its role and its
bytes.

Some things it does not know by name. A file that a shell command wrote (`sed -i`, `cat > file`) is
named like one that was read.

**The window after a compaction.** In the 20 requests after a compaction Argus counts the
reads of files that Codex had read since the summary before or changed at any time of the
conversation, and the searches and lists of paths, from the tool outputs as they came, before any
rule, and the tokens of the requests, thinking apart. A compaction that comes sooner ends the
window. When a conversation ends before its 20 requests, its window counts after a day without a
request; until then it is open and the sentence says how many are. No window is dropped for being
short: work that ends early may be just what a good map does. A compaction is not in the test when it
came before the test, was in a held-out conversation, or had no map; when none is in it yet, the
sentence says so. This is counted in every mode but
`off`, and in held-out conversations too, so "Measure" already says how much there is to save, and
how many of the known files that Codex read again the map names.

The test is about finding things again, not about cost as a whole. One net number decides it: the
tokens Codex spends less to find things again, with the tokens of the map itself counted
(`net_tokens`, "The map's own tokens counted" in the table). The map `saves` when the whole
interval of that number is below 0, and `costs` when all of it is above 0. So a map that spares
fewer tokens than it adds costs, even when Codex finds things faster with it.

**Check commands** are named only when they are plainly harmless. One is left out when it sets a
variable (apart from a few such as `RUST_LOG` or `CI`), holds a word such as key, token or pass, a
long random word, a `$`, an address, an absolute path or a path out of the repository. In doubt it
is left out.

**Who never gets a note**, whatever the settings say: a held-out conversation, Codex's background
requests, a run of the issue board (no line), and any conversation while "Add graph context" is
off (so also the off arm of `argus ab`). The two lines also need the prompt enhancer on
(`enhance_prompts`), and one does not go into a conversation whose instructions have it already, or
that Argus did not see from its start. A folder without a graph gets no map. A map has 200 ms: what is
not ready by then is left out, and when the rest says too little there is no map. When the daemon was
restarted and the first request after it brings a compaction, Argus cannot tell whether that summary
is new: there is no map and no window for it.

**Prompt cache.** A note is decided once, in the request that brings the item it stands behind,
where the provider has nothing cached yet. It then goes out byte for byte on every later
request, after a restart of the daemon and a change of the settings too, until Codex rewrites
its history. If a note cannot be made, the request goes out without it.

### Its limits

- **Looking many times.** The 95% interval is meant for one look. If you look every day and
  stop the first time it excludes 0, you will be wrong more often than 1 time in 20. Decide
  before you start when you will look (the number of conversations needed is a good point),
  and treat an early answer as a hint.
- **Two intervals, one sentence.** For Argus as a whole the sentence takes the cost per message
  and, when that is not settled, the cost per request. Two chances to be wrong are more than one, so
  the second one has to be surer (99%). It is still the weaker answer: look for it to hold as more
  conversations come in.
- **Nobody checks the work.** It compares what conversations cost, not how good the result was. For
  that, use `argus ab` with a check for each task.
- **Your work in these 30 days.** The answer is about the conversations in it. Other work, another
  model or another version of Codex can give another one.
- **The limit of 10 requests** looks at something Argus itself can change: something that saves
  requests can push a conversation just below it. That is why only the numbers per request have it,
  and why they decide nothing when the two groups differ in it.
- **The templates for your requests** are in both groups, or in neither when "Rewrite each request
  you type" is off. If they make Codex work better or worse, no number here shows it. Only `argus ab`
  does.
- **Tests at the same time.** The coins are independent, so the tests can run together; each
  is then measured with the others in half of both groups. All of them are part of "Argus" in the
  first comparison.
- **The holdout costs.** Held-out conversations go without whatever Argus saves. A share of 0.2
  is a fair start; a share of 0.5 gives an answer with the fewest conversations. You can change
  it at any time, but then each share needs conversations of its own in both groups.

## Cache monitor and fixed prefix

For each conversation Argus keeps, in memory, a hash per input item as Codex sent it and as
Argus forwarded it. On each request it compares them with the previous request's: the
first item Codex changed is a **client break** (a compaction, an edit of the history);
before it, an item Codex left alone but Argus forwarded differently is a **break caused by
Argus**, which is a bug: it is logged (`argus: cache break caused by Argus at item 12
(conversation 1a2b3c4d)`) and counted. Each break is counted under what changed at that
item, with the input tokens the provider did not read from its cache in that request: a
compaction, an image, a typed message, Codex's own context (instructions, environment), a
tool output, a tool call, reasoning, an assistant message. The page, the status
(`monitor.causes`) and `argus report` list them; breaks counted before v0.0.21 have no
cause. The first request of a conversation that started with a history (a copy) has no
request before it to compare with, so a miss there is no break: its input and how much of
it was cached are shown apart (`monitor.copies`), by whether Argus had in memory a parent
whose shared items it had changed. A **cold restart** is a response to a request sent more
than 5 minutes after the previous response of the conversation ended (the time the model
and the tools took is not idle time), after a request of at least 4,096 input tokens,
that read less than half of that input from the cache; the uncached tokens are counted.

The **fixed prefix** is what Codex sends at the start of every request: its base
instructions (the `instructions` field, or the developer message that opens the input, as
current Codex sends them) and its tool definitions (`tools`, and the tools of
`additional_tools` input items). They are counted in tokens once per distinct version,
and the tools are grouped as Codex names them: its own tools as built-in, an MCP server's
tools (`mcp__server__` namespaces, or flat `mcp__server__tool` names) by server. Tools
never called since the daemon started are listed with their tokens and, for an MCP server,
the `[mcp_servers.<name>]` entry of `~/.codex/config.toml` that defines them. A tool
called from inside an `exec` script (code mode: `tools.name(...)`) counts as called, by
the name Codex gives it there (the bare name, `namespace__name`, or the namespace and the
name joined when the namespace ends with `_` or the name starts with `_`); a name in a
comment or a string counts too. This is a
report only: Argus never changes tool definitions or your configuration.

The page also shows, per session, the tokens not sent: over every request whose usage is
known, the tokens before less the tokens after of each replaced item present in it, next
to the tokens of Argus's own packs present in it, and the net of the two.

### Withheld reasoning

Codex sends the model's earlier reasoning back with each request, encrypted. The provider leaves an
item of it out when it does not fit the request any more, and says so at the end of the answer
(`input_transformations`). Argus counts these items per conversation by the reason given
(`withheld_reasoning` of the session), each one once, although every later answer names it again:

- `turn_boundary` is normal: the model uses only the reasoning of the current turn;
- `model_mismatch` follows a change of the model;
- `prefix_mismatch` says that something before the reasoning was changed, by Codex or by Argus. In a
  conversation that Argus rewrites, that is logged as a warning, with how often each of the two has
  changed what was sent before; it should never be Argus.

## Retry after a rejected request

When the provider answers 400, 413 or 422 to a body Argus changed, and the request made new
changes (a replaced output, a pointer, a pack or an enhanced request first decided in it) or went out at a
reasoning effort `router_apply` lowered, before anything is relayed, argus:

1. reads at most 64 KB of the error body and logs only its status, error type and code;
2. makes the request's new decisions "send as is" for the rest of the conversation, and
   gives the conversation the client's effort from then on when Argus had lowered it;
   decisions from earlier requests stay, so the cached prefix survives. Where a new output has
   the same text as an earlier one that went out shorter, only the new one goes out whole;
3. sends the request once more: rewritten with the older decisions, or the client's own
   bytes and headers when nothing is changed any more, or when the conversation went on before
   the refusal came (you stopped the turn and typed on): the next request has gone out with
   those decisions, so they stay as they are;
4. relays that answer and counts the retry.

429 and 5xx answers are never retried, and nothing is retried after a byte was relayed.

## Why the prompt cache keeps working

The agent resends the whole conversation on every turn, and the provider bills the
unchanged start of it at the cached rate. A proxy that rewrote an old item differently
on a later turn would turn cached tokens into full-price tokens and raise the cost.

So every decision is made once and remembered for the conversation: the first time an
item is seen it is rewritten (or left alone), and on every later turn the same item
gets the same bytes. The remembered decision is looked up before the settings are read,
so switching a rule or the master switch changes only items seen afterwards. A pointer
or a re-run sent whole depends only on earlier items of the same request, which never
change. Of an output that `repeat_lines` was on for, only that is remembered: which lines are
left out follows from the output and from the items before it, and from nothing else. So its
bytes are the same as long as those are, and where Codex removed the earlier copy the lines are
there again. Context is inserted at the same place with the same text, and a typed message
first seen while no graph is ready gets no pack, for good. A pack is left out only at or
after the item where the client itself changed its history, where the cache cannot match
anyway (see "Packs: when they are added and how long they stay"). Tests (`the cached
prefix must not change`, `turning_shortening_off_mid_conversation_keeps_past_items`,
`after_a_compaction_older_packs_are_retired_and_every_other_byte_replays`,
`an_edit_a_rollback_or_a_rewrite_late_in_the_history_keeps_every_byte_before_it`) hold
this, and the cache monitor checks it on every request.

The decisions are kept in memory, and each conversation's record keeps a ledger of
them: for each item, the first 12 hex characters of its hash and the rules whose
result was sent (`repeat_lines` also where it found nothing to leave out; for a typed message,
whether a pack was added, the size it was built to fit in, its starting points when fewer than 4,
the pack's text while it is inserted, a hash of the client's items up to the message when the
pack was last inserted, and whether it was retired; and the text an enhanced request was sent with). After the daemon restarts, an item the ledger names is decided
again with exactly those rules, whatever the settings say by then, and is not counted
again; a pack is sent with its stored text. The result is the same unless what an item
is built from changed in between (the file for a skeleton, or the folder of the conversation;
for a pack of a ledger that
keeps no text, its files, the remembered facts, the indexed commit and
`context_budget`); then that conversation pays one uncached turn. A ledger written by
v0.0.2 still loads: its packs are built again without a size cap, as they were then, a
copy of an earlier message keeps getting its text's pack, and a ledger of v0.0.4 or
older keeps its packs opening with the message.

## Failing open

If the body cannot be read, parsed or rewritten, for any reason, the original bytes are
forwarded with the original headers. The response is relayed as it arrives; the proxy
only reads out of the stream what was used and which reasoning was withheld. It changes Codex's list
of models and one header after a change of the limit (see "The compaction limit"). And while the
provider says nothing for half a second, for example while the model thinks, it puts an empty comment
(`:`) between two events of the stream, which readers of such a stream pass over: only by writing
can Argus tell that Codex is gone. It then ends the request to the provider at once, so a request that
you stop does not think on. If the provider cannot be reached,
the client gets a 502 with a message that names the proxy. If the provider's answer breaks off, the
client's breaks off at once too, so that Codex asks again and does not wait for the rest.

## What is stored

In the usage log (`usage.lbug` in the data directory), one record per conversation:

- token counts (input, cached, output, reasoning), the model name, the first typed
  message cut to 200 characters, the router's recommendation, the tokens of Argus's packs,
  timestamps, and the arm (`proxy`, `proxy-holdout`, or `proxy-background` for Codex's
  background requests);
- per-rule counts: items, tokens before and after, the same in shadow, judged and
  recovered items, the skeleton cohorts (language and size band), and how many outputs
  arrived condensed by RTK;
- the reasoning effort of the last request, and the reasoning the provider withheld: per reason a hash
  of each item's id, so that none is counted twice;
- monitor counts: cache breaks and the item index of the first one Argus caused, retries,
  cold restarts and their tokens, packs a held-out conversation would have added, packs
  added, not added as already known, for lack of room or as too large, and retired,
  what `argus wrap` had shortened (outputs, tokens before and after, files opened),
  model requests, the background label, background requests and their input tokens by
  label, whether the session was placed in an arm at random, the `argus ab` arm, and the
  decision ledger above (hash prefixes, rule ids, pack sizes and starting points, for each
  pack a hash of the client's items up to its message, and the text of each pack Argus
  added that is still inserted: Argus's own text built from the graph, which in a
  conversation of v0.0.4 or older opens with the typed message; no tool output);
- in the same ledger, the text of each note Argus added (the map after a compaction, the
  focus line, the batch line, and what stands behind a tool output). A map names files, symbols, tables
  and lines, and up to two check commands you or Codex ran, each cut to 100 characters. For the maps
  after later compactions the place behind a summary also has, with a map and without, the files the
  conversation had changed by then: at most 40 paths, each with up to 8 names of what was made or
  changed there;
- for `table_notes` and `duplicate_notes`: the counts, and for each note, sent or not, the names of the
  tables or the ids of the functions it was about and what became of them;
- for "Does Argus save?": which conversation a copy or a sub-agent belongs to, the number of
  messages you typed (0 for a sub-agent), the share held out when it started, the tokens the
  templates added to your messages, the coins of the focus line and of the batch line, and for each of
  the last 100 compactions the counts of its window
  (requests, calls and tokens; no file name and no text);
- in the same ledger, the whole text of each enhanced request as it was sent, with what
  was typed in it, so that a restart sends the same bytes; a copy of a conversation keeps
  those of the history it shares;
- two token totals: tokens not sent and tokens added, summed over every request whose usage is known;
- the counts of `profile_notes` (messages, tokens, reasons, microseconds).

In the same file, for each profile you import, two records of together at most 2 MB: the title, the
name of the file (without its folder), its format, when it was recorded and imported, the
functions with their shares, paths inside the repository and lines, the text of the hottest lines
(at most 300 characters each), the source of the first function when it is short, a hash of each
function, and the tree of calls for the flame graph. When that is more than 2 MB, the smallest calls
are joined under their caller, and the profile says how many. The newest 20 of a folder are kept,
under the path of that folder, as the projects and the graphs are. Not stored: the file itself, any
other absolute path (a path is cut to its last part), the arguments and environment of the program,
the name of the computer, and the title inside the file, which is often the command line. A name is
taken as the program gives it, so a program that puts a secret into the name of a function puts it
into the profile.

In `graphs` in the data directory, one database for each folder that Argus indexes. It has the code
graph (names, signatures, comments, places, links, and the text of each function, each class and each
section of a document, cut at 4,000 bytes) and the memory (the facts that were stored, and of a commit
its date, the first line of its message and the files it changed). The pages of the memory are
Markdown files beside it. The graph that `argus index` makes in a terminal is in the folder `.argus`
of the repository. `argus run` keeps the task and the last message of its session there too, each cut
short.

In `daemon.json`: the folders and the settings below, including demotions and their
dates; `daemon.json.unreadable` only when the file could not be read. In `serve.log`: one
line per model request without any content (sizes, status, usage, and the label of a
background request), and lines for cache breaks Argus caused, retries (status, error type
and code) and demotions.

Kept in memory only, never written: the request traces (below), the item hashes of the
cache monitor, the tool list of the fixed-prefix report, and the results of replaying
past sessions. "Replay past sessions" on the page and `argus usage discover` read
`~/.codex` and store nothing; `argus usage discover --retain`, only when asked, stores command
corrections seen at least twice as convention facts, of each program and subcommand (`cargo test`) only
the most frequent one, in the same memory as `argus memory retain`
(``Use `right` instead of `wrong` (class; seen N times).``, commands cut to 200
characters, from sessions that worked inside the repository).

With a team workspace the same database has its members, posts, drafts, repositories and branches, what you
allowed your agent there, and its runs: when, for which posts, how it ended and the tokens, not what it was told.
The files of the link are listed in `docs/TEAM.md`, 17.

The whole text of an output that `long_output` cut is kept for two days in a file only you can open,
see "Getting back what was left out"; with the rule `off` or in `shadow` new ones are not. With `argus
codex wrap on`, the whole output of a shortened command is kept the same way, see "The closing line and the
file". `codex-sessions` in the data folder has the command rules that each Codex
session has had and the names of the functions and aliases of its shell, for 60 days after its last
command.

Codex reads a picture from its file. One that you paste into a chat in Argus.app becomes a file in
`~/Library/Caches/io.github.f8fvwgzc.argus/pictures`; when you paste another one, those older than 30
days are deleted.

Nothing else of a conversation is written to disk by the proxy. Codex's credentials are passed through and
never stored or logged. `argus ab` writes its own files in its work dir; see `docs/AB.md`.

## The page's API

| Endpoint | What it does |
|---|---|
| `GET /argus/api/status` | Settings, folders, `saved` (what the conversations live in this daemon saved, each change counted once, with `since`, the unix time the daemon started), `wrapped` (what `argus wrap` shortened, over every stored session: `commands`, `tokens_before`, `tokens_after`, and `opened`, how often Codex opened a whole output), `compaction` (the limit at which Codex compacts, see "The compaction limit"), sessions (the newest 50 ordinary and 10 background ones; with their background label, `argus ab` arm, requests and mean input per request, null when unknown, pack counts, the reasoning effort of the last request, `effort`, and the reasoning the provider withheld, `withheld_reasoning`, when there is any), rules with their counts and rates, cohorts, `proof` (what Argus and its tests save, and what thinking costs, see "Does Argus save?"; made at most every 30 seconds, and at once after a change of the settings or with a new conversation), `holdout` (the medians per session, for older apps), `whatif_available` (whether "What if Codex compacted sooner?" may have something to show), cache monitor, fixed prefix, unused tools, packs (over the sessions not held out, with what held-out ones would have added, and the tokens sent split into those of sessions whose packs no count covers and those of background sessions), background requests by label (with their input tokens), long sessions (with when each ran), and `team` (the link's switch, `on`; how many teammates are connected, `online`; how many people wait to be let in, `joins`; how many other things wait for you, `needs`; how many runs for workspaces go on, `working`; and by workspace the newest post that names you, `named`) |
| `POST /argus/api/settings` | Changes only the keys the JSON body names. `clear_demotion: "<rule>"` re-enables a demoted rule; `demoted` and `rule_since` in a body are ignored; an unknown rule id is ignored, an unknown mode is an error. `ab_arm` (`"on"`, `"off"` or `""`) is set by `argus ab`. Saving clears an unreadable-file warning |
| `POST /argus/api/discover` | Replays the Codex sessions of the last 30 days through every rule, in memory |
| `GET /argus/api/sessions/<thread-id>/requests` | The traces of one conversation, oldest first: per request its status, whether it was retried, the usage, the tokens Argus added and removed, and its three largest new tool outputs (command cut to 120 characters, tokens, whether Argus shortened it; no output text). Keyed by Codex's `thread-id` header, else the `prompt_cache_key`; the last 500 requests of the last 200 conversations, in memory |
| `POST /argus/api/import-history` | Reads the token counts of past Codex sessions, leaving out Codex's background threads |
| `POST /argus/api/memory` | What `argus memory` asks: `{"repo", "tool", "arguments"}` with the tool `retain` (`text`, `kind`, `key`, `tags`), `recall` (`query`, `budget`), `page` (`slug`) or, without arguments, `pages`. It answers with `text` and `note`, what the command prints on stdout and stderr, or with `why` and `reason`. A stored fact goes to every worktree of the repository that Argus has a graph of |
| `GET /argus/api/browse` | Folders under a path, for the folder picker |
| `GET /argus/api/profiles?repo=<folder>` | The profiles of a folder, the newest recording first; without `repo` those of every folder. Each with its `id`, `repo`, title, format, times, samples, the share of the time in the folder's own code (`own_share`), how much of that is tied to functions (`tied_share`), and notes |
| `GET /argus/api/profiles/<id>?width=1200` | The flame graph: `boxes` (at most 4,000, the widest; each with the index of its function, `depth`, `x`, `width` in the units of `width`, own and total weight and the box it stands on), `functions` (name, where the code is from, path and line), and `symbols`, the measured functions compared with the code of now (`change`: `same`, `maybe`, `changed`, `gone` or `unknown`). `repo` names another checkout of the same project to compare with |
| `GET /argus/api/profiles/<id>/calls` | Every kept call, for a page that lays them out itself and zooms: `calls`, each `[function, caller, own weight]` with the callers first and the root as its own caller, and `functions` and `symbols` as above |
| `GET /argus/api/profiles/<id>/hot`, `GET /argus/api/profiles/hot?repo=<folder>` | `text`, the very text Codex gets, and its `tokens`; or `reason`, one sentence, and `reason_key`. Without an id: what a message about speed would get in this folder now |
| `POST /argus/api/profiles/import` | `{"path", "repo", "title"}`: reads the file at the absolute `path` on this computer. `repo` must be a git repository or a folder Argus has a graph of. Only from this computer |
| `DELETE /argus/api/profiles/<id>` | Deletes a profile. Only from this computer |
| `POST`/`DELETE /argus/api/repos` | Adds or removes a folder |
| `/argus/api/local-models`, `/argus/api/local-models/…` | The models on this computer: what is set up, what was found, adding, trying and removing one, and fetching the program or a model: `desktop/DESIGN.md`, 10. Only from this computer, the reading calls too |
| `GET /argus/api/skills`, `POST /argus/api/skills` | The [skills](#skills) of this computer with `name`, `about`, `path`, `source` and `state`, and `on`, `claude`, `codex_list`. A POST changes what its body names: `{"on": true, "claude": false, "skills": {"pdf": "always"}}`. Only from this computer |
| `/argus/api/team`, `/argus/api/team/…` | The team link, its workspaces, their chats, repositories and branches, and your agent in them: `docs/TEAM.md`, 19. Only from this computer, the reading calls too |

A request whose `Host` is not a loopback name or the configured host is refused, and so
is one that a page of another site sends (its `Origin` is not this computer, or the browser
says `Sec-Fetch-Site: cross-site`) and a POST that is not `application/json`. The same holds
for `/mcp`; only where the daemon listens for other machines too (a container) does `/mcp`
take any `Host`. Codex and Claude Code send no `Origin`.

On a Mac, a program that runs in a sandbox is refused what only the user may ask for: every request to
the chats, the Board, the workspaces, the reviews and the AI providers that does more than read,
`POST projects/<id>/git`, and making, naming or forgetting a project (`POST projects`, `PATCH` and
`DELETE projects/<id>`). Codex runs its commands in a sandbox, and one that has the network could
otherwise answer the question about itself. Codex itself is refused the same: when its network proxy
is on, the request of a command comes from there. So is every program that this daemon started, itself
or through another one: an agent can run with no sandbox at all. It gets 403 with a sentence that says
why. Argus asks macOS which program has the other end of the connection and where that program comes
from; when that cannot be told, the request is refused too.

Three ways around this stay. Another proxy on this Mac hides who asks: do not let Codex's commands use
one that reaches this address. A program can have macOS start another one for it (`open`, `launchctl`),
and that one does not come from the daemon. And with a daemon that you started in a terminal, a program
that an agent left behind there, all its parents gone, looks like one of yours; the installed Argus is started by
macOS and does not have this. On Linux, where Argus.app does not run, nothing looks at this.

## Run it

Directly:

    Argus serve                       # 127.0.0.1:8787, data in ~/.argus

In Docker (the same layout as a Headroom container):

    export ARGUS_WORKSPACE=$HOME/code # the folder that holds your repositories
    docker compose up -d --build
    open http://127.0.0.1:8787

The workspace is mounted read-only at the same path it has on the host, so the paths
the agent reports are the paths the daemon reads. `~/.codex` is mounted read-only for
the "import past sessions" and "replay past sessions" buttons. Graphs and the usage
log live in the `lge-data` volume (its name from before the rename, kept so an update finds them).

## Connect Codex

Add one line to `~/.codex/config.toml`. The CLI and the desktop app read the same file,
and your ChatGPT or API-key login stays as it is:

```toml
openai_base_url = "http://127.0.0.1:8787/v1"
```

Remove the line to stop using the proxy.

How this works with Codex 0.160 to 0.180 (from its source, and tried):

- Codex first tries a WebSocket to the provider. The proxy answers `426`, and Codex uses
  HTTP streaming for the rest of the session. A plain HTTP request is what the proxy can
  read and rewrite. Codex's log then has a line such as `failed to connect to Responses WebSocket`, and
  `codex doctor` calls the connection "degraded". Both are harmless here.
- With a ChatGPT login Codex sends `chatgpt-account-id`; the proxy forwards those requests
  to `https://chatgpt.com/backend-api/codex`, and API-key requests to
  `https://api.openai.com/v1`. These credentials pass through and are never stored.
- Some company workspaces of ChatGPT have an address of their own, for data that has to stay in one
  region. Codex sends its requests there only when no other address is set, so not through Argus. If
  your workspace is one of those, `ARGUS_UPSTREAM_CHATGPT=<address>` in the daemon's environment names it,
  but a header that Codex would add (`x-openai-account-routing-override`) is still missing. Ask your IT
  before you connect Codex there.
- With a ChatGPT login Codex compresses request bodies with zstd; the proxy decodes them
  and forwards plain JSON.
- If you set `HTTP_PROXY` or `ALL_PROXY` in your shell, add `127.0.0.1` to `NO_PROXY`, or
  Codex sends the local requests to that proxy.
- Newer versions of Codex (seen in 0.180.0) let an automatic reviewer answer approval questions by
  default, but only when Codex talks to OpenAI directly. Through Argus, Codex asks you. To have the
  reviewer here too, choose `/permissions` and then "Approve for me", which counts for that session, or
  put `approvals_reviewer = "auto_review"` at the top of `~/.codex/config.toml` for all of them.
  `codex exec` has nobody to ask, so it refuses what needs more rights: for one run,
  `codex exec --approvals-reviewer auto-review` has the reviewer decide (in 0.160.0
  `codex exec --approve-for-me`). Argus never writes that setting.
- If the daemon is stopped while the line is set, Codex keeps retrying. Start the daemon or
  remove the line.
- A session of Codex keeps the address it began with. After connecting or disconnecting, type `/new`
  in one that is open, or quit it and go on with `codex resume`. A new terminal has the new address at
  once, also when the server that the terminal app of Codex keeps in the background is older than the
  change.

Optional, for the graph tools:

    codex mcp add local_graph --url http://127.0.0.1:8787/mcp

`/mcp` answers from the graph of the folder that the conversation which asks works in. Codex says with
every call which conversation that is, so two that work in two projects at the same time each get
the answers of their own. A call that names a file by its absolute path is about the project of that
file. For a client that does not say who asks, it is the folder of the newest conversation.

A conversation can also work in a folder that holds several projects. Then the answer is about the
project that it last named a file of, or else about the one last worked in, and begins with a line that
says which, and how to ask about another. A fact is kept for the first of these two only.

Argus may also not know where a conversation works: its requests go to another provider, say, and it is
in no git repository. Then the graph says that it has no answer, until the conversation names a file by
its absolute path. With only one project in Argus, that one answers, and the line says so. The graph has
no answer either in a folder that Argus does not index by itself (outside of a git repository, or with
`auto_index` off).

`/mcp?repo=<folder>` (percent-encoded) answers for that folder, or for the indexed folder
that holds it. The issue board names the folder of its run this way. A checkout that is not
indexed yet is indexed then (with `auto_index` on) when it belongs to a project Argus shows
or was made for an issue; any other folder is not. Until its graph is ready, a tool is
answered from another checkout of the same project, and the answer says so; with no such
graph it says that the folder is still being indexed. A graph of another project is never
used, and a fact to remember always waits for the folder's own graph. The list of the tools does
not wait: Codex leaves out a server that has not named its tools one second after a turn began.

A turn for a workspace can have several repositories: `/mcp?repo=<folder>&also=<folder>&also=<folder>&memory=off`.
A call that names a file by its full path is about the folder that holds it; any other call is about `repo`, and
its answer begins with a `note:` that says so when there is more than one folder. With `memory=off` the tools
`recall_memory` and `retain_memory` are neither listed nor answered, and `analyze_change_impact` leaves out files
whose names say that they hold secrets.

An answer, or the source of a function, that the same conversation already got and that did
not change is answered with one line that says so. This needs to know that the first answer
is still there: after a compaction or a rollback, after a restart of the daemon, for a call
out of a code-mode script and for a client other than Codex, every answer is whole.

A request of Codex in a git repository that `auto_index` adds waits for its first index up
to 10 seconds, so that a small repository has its graph from the first message on. A request
in a checkout of its own inside a folder on the list (a worktree in a folder of the main
checkout) does not wait: it goes without a graph, and the requests after its index is ready
have it. Notes about tables and code start from then on.

## Settings

On the page, or `daemon.json` in the data directory. Every key may be missing: it then
takes its default, so a file written by v0.0.1 or v0.0.2 still loads.

| Key | On the page | Default | Meaning |
|---|---|---|---|
| `inject_context` | Add graph context | `true` | The evidence pack after a typed message about the code; never for Codex's background requests |
| `shorten_outputs` | Apply the rules to tool output | `true` | The master switch of every rule; off, new items get no rule, not even in shadow |
| `rules` | The rules table | `check`, `search_cap`, `repeat_pointer`, `inert`, `path_fold`, `json_minify`, `long_output`, `repeat_lines`: `"on"`; `skeleton`, `line_clip`, `noise`, `lockfile`: `"shadow"`; `rerun_delta`, `read_delta`: `"shadow"` (measure only) | The mode of each rule: `"off"`, `"shadow"` or `"on"` |
| `shorten_reads` | - | `false` | The older name of the skeleton switch: always `rules.skeleton == "on"`. In a file without `rules.skeleton`, `true` means `on` and `false` means `shadow` |
| `context_budget` | - | `1500` | Tokens of code in one pack; a message about one file that nothing else uses gets at most 600. The frame and room for 300 tokens of remembered facts come on top |
| `pack_conversation_budget` | Tokens of graph context in one request | `3000` | Tokens of the packs present in one request together, each whole (frame and remembered facts included). A new pack is built to fit in the room the packs before it leave and is not added with less than 300 tokens of room, so a value under 300 adds no pack; a follow-up pack is at most 600. Packs already sent keep their bytes |
| `auto_index` | Index a git repository the first time | `true` | A git repository inside the workspace is indexed the first time the agent works in it in a conversation someone works in: never for one of Codex's background requests, and never a folder Codex keeps for itself (a `.git` with Codex's `codex-baseline-version` marker, or any folder inside `<CODEX_HOME>` such as `memories`, `memories_v2`, `.tmp/plugins` and `vendor_imports/skills`, except `<CODEX_HOME>/worktrees`, where the desktop app checks out your own repositories), which is not indexed even when added on the page and is dropped from the saved list when the daemon starts |
| `holdout_share` | Does Argus save?, Share held out | `0` | The share of new conversations that go out without Argus's shortened outputs, packs and notes, from 0 to 1; any other value is 0. See "Holdout" |
| `working_map` | Tests, Map after a compaction | `"trial"` | `"off"`, `"shadow"` (Measure: counted, not sent), `"trial"` (Test: sent after half of the compactions) or `"on"`; any other value is refused. Before 0.5.0 the default was `"shadow"`: a file of then that has it takes the new default at the first start, once. See "The three tests" |
| `profile_notes` | Tests, Where the time goes | `"shadow"` | `"off"`, `"shadow"` (Measure: counted, not sent), `"trial"` (Test: sent to half of the messages about speed) or `"on"`; any other value is refused. See "Recorded profiles" |
| `table_notes` | Tests, Tables that exist already | `"shadow"` | `"off"`, `"shadow"` (Measure: counted, not sent), `"trial"` (Test: sent in half of the conversations) or `"on"`; any other value is refused. See "What the project has already" |
| `duplicate_notes` | Tests, Code that exists already | `"shadow"` | As `table_notes`, for functions with the same code |
| `enhance_prompts` | Rewrite each request you type with the prompt templates | `true` | The prompt enhancer. Off, a new typed message is sent as it was typed; one rewritten before is sent again with the same bytes, so the cache is not broken, and a message sent as typed stays so when the switch is on again. The focus line and the batch line need it on. `argus ab` sets it for its arms (off in the arm with Argus off) and puts yours back at the end |
| `batch_reads` | Tests, Read several things in one step | `"off"` | `"off"`, `"trial"` (Test: sent in half of the new conversations) or `"on"`; any other value is refused, except `"shadow"`, which is `"off"`: there is nothing to count without sending the line. See "The three tests" |
| `focus_line` | Tests, Focus line | `"trial"` | As `batch_reads`, for the line that asks Codex to go by what the tools have shown |
| `compact_limit` | Codex compacts at | `150000` | The tokens at which Codex compacts a conversation: from 100000 to 2000000, or `0` to leave it to Codex; any other value is refused. See "The compaction limit" |
| `router_apply` | Lower the reasoning effort when the router recommends it | `"off"` | `"off"`, `"low-only"` or `"low-and-medium"`; any other value is refused. See "Lowering the reasoning effort" |
| `ab_arm` | - | `""` | The arm of a running `argus ab` (`"on"` or `"off"`); set by `argus ab` and never read from the file. See "Holdout" |
| `demoted` | The rule's status | `{}` | Rules the recovery check moved to shadow, with the reason. Written by the daemon |
| `rule_since` | - | `{}` | Per rule, the time from which its recovery rate counts. Set by "Re-enable" |

## What is not verified

- Argus is tested with Codex 0.160.0 and 0.180.0 and a stand-in for the model: the terminal app,
  `codex exec`, Argus's chats and Board, agents, reviews and goals, and an update from one version to
  the other. Nothing of it was run against OpenAI's models or in the Codex desktop app, and the versions
  between are known from their source and release notes.
- `argus wrap` is tested with the app server of Codex 0.160.0 and 0.180.0 (what the Codex desktop app runs
  underneath) against a stand-in for the model: approvals, sandboxes, rules, scripts and long
  runs. The desktop app's page for trusting a hook, and older versions of Codex, are not. What it
  saves on whole sessions is not measured.

- The proxy is tested against a stand-in provider over real sockets, and with real
  Codex 0.160 sessions for the v0.0.1 behaviour. The several-command code-mode layout,
  the JSON exec lines, the place of the base instructions and the MCP tool names are
  built from Codex's source; they need a real Codex 0.160 capture.
- The compaction limit is tried with Codex 0.160.0 and 0.180.0 and a stand-in for OpenAI: Codex compacts at the
  limit that only Argus set, and at its own when `config.toml` has one. OpenAI's real list for a ChatGPT
  sign-in arrives in a form Argus can read (seen in December 2026); `compaction` says so when it does not.
  No real conversation was watched up to its limit. What the limit saves is not measured.
- Models on this computer are tried with Codex 0.180.0 (terminal, `codex exec`, Argus's chats), the real llama.blood 1.0.0
  and a tiny made-up model, and with a program that stands in for a model server. Which answers a real model gives, and the
  servers of Docker, Ollama and LM Studio, are not. That the higher limit after a compaction saves something is a
  calculation.
- A reasoning level that is changed inside a conversation, and reasoning that the provider withheld,
  are read as OpenAI's documentation and the source of Codex 0.180.0 describe them, and tried with a
  stand-in only.
- No saving has been measured. The page shows real token counts per session and what
  each rule removed; the holdout arm (the templates for your requests are in both arms) and `argus ab` are how a
  difference is measured, of all of it together. The map after a compaction, the focus line and
  the batch line are unmeasured until their tests have run. The statistics of "Does Argus save?" are
  checked on simulated conversations with a known effect, not on real ones.
- How much `long_output` saves in whole conversations, and how often Codex then reads the file, is
  not measured. What it cuts is told from the text alone, so it can take a list or a table for what a
  program says while it runs; the file has it whole.
- Nor is it measured how much `repeat_lines` saves in whole conversations, and how often Codex
  then asks for the lines once more.
- The order of `search_cap` (what defines the searched name first, 25 lines) was chosen by a
  calculation over 707 searches for one name in open-source projects. The order before it left the
  defining line out in about a third of them. Whether Codex then searches less often is not measured.
- The rules in shadow (`skeleton`, `line_clip`, `noise`, `lockfile`) are measured, not
  sent, until their counts and recovery rates have been reviewed.
- The terse-replies skill and the batch line of `argus init` are unmeasured until
  `argus ab --variant terse` and `--variant batch` (or, for the line, the test on the page)
  measure them.
- What thinking costs is calculated from the tokens and the price list, not read from a bill. Whether
  Argus, the focus line or the map changes how much Codex thinks is unmeasured until their
  comparisons have enough conversations.
- Background requests are told apart by what Codex's source sends (the sub-agent header
  and `client_metadata`, the turn metadata's `thread_source` and `request_kind`, the
  reviewer's model, a rollout's `session_meta` source) and by the prompts of the desktop
  app's titles, the approval reviewer and memory consolidation, whose wording Codex may
  change between versions; the compacted history that retires packs, and what makes a
  request a conversation's genuine first one, are built as Codex's source builds them.
  None of it is checked against a real Codex capture yet. What the pack budget, the
  follow-up rules and the retirement save is unmeasured until the holdout arm or
  `argus ab` measures it.


## What if Codex compacted sooner? (an estimate)

`argus usage compact-whatif [--days 30] [--limits 100000,120000,150000,200000] [--session <id-prefix>]
[--rework-tokens <n>] [--json] [--explain]` and the collapsed block on the page's Sessions tab
(`GET /argus/api/compact-whatif`, read only, cached in memory for ten minutes and made again when a
rollout changes, never computed inside the status call) replay the long sessions (at least 50
requests and more than 60,000 input tokens each on average, background threads left out) of
Codex's own session files at other values of `model_auto_compact_token_limit`. The page shows the
block as soon as a session that went through Argus is that long, also when none is long enough for
the long-session note (150,000).

How: the per-request series comes from the rollouts (`token_usage_record` lines, or `token_count`
events in older files; a compaction request is the response named by a `compacted` line's
`compaction_response_id`, never guessed from its neighbours). Codex compacts before the request
that follows a response whose total (input plus output) reaches the limit (at most 90% of the
model's window, 95% of it being the hard cap). The replay keeps each request's output and the
growth of its history as they were, restarts the history at the size the session itself shows
(or a rule gives), and counts the cost in uncached input tokens, by the public price ratios of the
session's model: a cached token counts 0.05 or 0.1, an output token 5, 6 or 8 (`weights` of each
session in the JSON; the table is in `crates/argus-usage/src/prices.rs`).

After a compaction Codex reads files again that it had read before. The replay takes this
re-reading out where the session had it (in the 20 requests after each of its compactions) and adds
it after every compaction of the replay: what the session recorded, when the two compact at the same
place, and else the mean over the session's compactions, request by request. So a lower limit
pays for the reading it causes, and a higher one is spared it. A session that never compacted shows
no re-reading, and then nothing is added. `--rework-tokens <n>` takes the place of that mean: n
tokens, all at once, right after the first request that follows the compaction. What the session
itself read again is still taken out where it was. The count of what was read again is approximate.

The replay is first run at the session's own limit and shown next to the measured totals, with its
error; every change is against that run, not against the measured totals. A candidate that would
compact every few requests is marked thrash and shows no saving.

The limit is read from `config.toml` (read only), else inferred from the totals before the
compactions seen (approximate: within about one growth step, possibly low by tokens Codex counts
that the last response did not report), else the default. A session whose own error is over 10%,
whose limit is only assumed or with under 200 requests is marked low confidence. It is exact on
a clean synthetic series and within 5% on a noisy one. Codex would work from a summary after each
compaction, which cannot be modelled: the figure is an estimate and Argus never writes your
configuration. `--explain` says what each rollout held (compacted lines, events, usage records).
A session is matched to a stored session by id; when there is no match the page says so.

## What if Argus trimmed old tool outputs? (an estimate)

`argus usage trim-whatif [--days 30] [--session <id-prefix>] [--json]` and `GET /argus/api/trim-whatif`
(read only, cached in memory for ten minutes like the compaction what-if) replay the same long
sessions under a "checkpoint trim": once a request's input reaches a threshold T, every tool output
(`function_call_output`, `custom_tool_call_output`) at least S tokens large from a user turn at least
K turns back becomes a 20-token stub, if that removes at least R tokens. The prompt cache keeps the
prefix up to the first changed byte, so the request after each checkpoint pays uncached only from the
first trimmed output to the end of its shortened cached prefix (an output's place is estimated from
the request before it; after a compaction it is unknown and the whole prefix is charged); every
later request saves the trimmed tokens at the cached price (the same price ratios as above); a later call with the same command or file as a trimmed output counts as a recovery
and adds that output uncached. A compaction (or input falling below half) empties the history.
Policies: T 100k/150k, K 2/4, S 500/2000, R 20k. An estimate from a replay, not a measured saving;
quality effects are not measured, and Argus does not trim anything today.
