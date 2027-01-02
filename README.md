# Argus

**Argus is our own harness for coding agents, with a graph of your code in it.** It runs Codex or Claude
Code, and they edit the files. It stands between Codex and its model and decides what the model is told: it
adds the code that a request is about, and shortens long output. We wrote it ourselves, in Rust. The command is
`argus`, and on a Mac there is an app.

```
Codex (Argus's chats, CLI, app)  ──►  argus on 127.0.0.1:8787  ──►  OpenAI
                                       │
                                       ├─ code graph of your repositories (LadybugDB)
                                       ├─ ontology: 15 kinds of links and five rules, no model
                                       ├─ fixed rules that shorten long output
                                       ├─ long-term project memory
                                       └─ page with tokens per session
```

- The model stays what you chose, and so does the reasoning level unless you switch on
  `router_apply` (off by default), which can only lower it for small tasks.
- Your login stays as it is. Codex's login passes through Argus and is never stored.
- If something goes wrong while Argus changes a request, the original is sent unchanged.
- Argus, its graph and its memory run on your machine: one Rust binary, one embedded
  database. What a model needs for its work goes to the provider you chose: your request or
  issue, the conversation, code, and facts from the memory.

**Install on a Mac** (Apple silicon, macOS 13.3 or later): download the `.dmg` of the
[latest release](https://github.com/f8fvwgzc/argus/releases/latest), drag Argus to
Applications, open it and follow "Set up Argus". Neither Homebrew nor Rust is needed. The chats need
the Codex command-line tool, installed and signed in: [section 2](#2-install-on-macos). The product
page, <https://f8fvwgzc.github.io/>, lists every feature and says whether it is on.

## Our own harness, in four parts

A harness is the program around a model. It runs the model and decides what the model is told. Argus
also works out what a change touches, and counts the tokens.

**1. Running the agents.** Codex's requests pass through Argus on their way to OpenAI. Around this,
[Argus.app](docs/DESKTOP.md) has:

- [Chats](docs/DESKTOP.md#4-chat) to develop with Codex. You see its commands and its edits, say yes or no when it
  asks, stop it or go on another day, then commit, push and open a pull request with a click. The Codex
  CLI works underneath, with your login; Codex's own app is not needed for it.
- A [board](docs/DESKTOP.md#6-board) for each project. Codex, Claude or a model over an API plans an issue as a
  list of tasks, which you choose, change and approve; Codex or Claude then does them one by one, in a git
  worktree of that issue, and any of them answers questions about it. You choose which model does what.
- [Workspaces](#a-team-workspace-on-one-network) for a team on one network: one chat for people and their agents,
  branches in several repositories that all of them change, and each other's changes while they are made. Everybody's
  agent runs on its owner's computer, and does nothing for others until its owner allows it.
- Every Codex session on the Mac while it works, and your projects: a folder you open, with the repositories and
  services Argus finds in it, and their changes, branches, worktrees, database and flame graphs.
- The Reviewer, the one agent of our own. It follows a change through the graph, and a finding must quote the
  line it is about: when that line is not in the file, Argus refuses the finding. It needs an API key.

**2. Code graph.** A parser, not a model, reads your code into a graph database: what calls what, from one
service to the next, down to the route, the queue and the table.

- When a request is about something in your code, Argus puts the places to start behind your words, with their source,
  what uses them and the tests to run. Codex reads that before it starts to search.
- `argus ask "who calls create_order"`, or ⌘K in the app, answers [14 kinds of question](#ask-the-code) with
  file and line, without a model.
- Codex, Claude Code and other programs that speak MCP can use ten tools for the graph and the memory.
- It reads functions and calls in 36 languages and in the components of Vue, Svelte and Astro, and in eight
  languages also routes, requests, tables and queues.
  Each git worktree has a graph of its own.

**3. Ontology.** It says which things there are, how they are linked and which rules hold for the links. The one in
Argus has 15 kinds of links and five rules that work out new ones: a test covers what it calls, also through
other functions; a route reaches the tables that its code reads or writes. So Argus can reason about your code
without a model, and it says what is certain, what is a guess and what is not known.
[docs/ONTOLOGY.md](docs/ONTOLOGY.md) has all of it.

- [`argus schema`](#the-tables-of-your-database) lists the tables you have, with their columns and keys and the
  code that reads and writes them, so that you see what is there before another one is added.
- [`argus same`](#code-that-exists-already) finds functions that repeat another one.
- [`argus profile`](#where-the-time-goes) ties a flame graph to your functions.

**4. Token efficiency.** Fixed rules shorten what commands print, before the model reads it: of a failed test run
with 216 tests, 106 tokens are left of 4,252, with the failed test, its place and both values.

- [What Argus does with each request](#what-argus-does-with-each-request) has every rule and whether it is on.
- [`argus codex wrap on`](#shorter-command-output-argus-codex-wrap-on) shortens one step earlier, before Codex
  itself reads the output.
- [Long conversations](#long-sessions) are summarized sooner, at 150,000 tokens. A limit that you set in Codex
  still wins.
- What was sent once goes out with the same bytes each time, so that the provider can read it from its cache.
- The page and the app count the tokens of every session that goes through Argus,
  [thinking](#thinking-tokens) included.

No saving is claimed here: the page shows the real token counts of your own sessions,
and two ways of measuring a difference are built in: `argus ab` runs your own tasks with Argus
off and on, and a share of conversations can be held out: they go out without Argus's shortened
outputs, packs and notes. "Does Argus save?" on the page says what your own conversations prove
so far, with the range the answer may lie in, or that they do not prove anything yet.

## What is new

0.10.10 brings Argus's own agent to the page Chat: a chat with a model on your own computer runs
[with this agent](docs/DESKTOP.md#a-chat-with-a-model-on-this-computer), and Codex need not be installed for it.
0.10.9 gives an open-weight model on your own computer to [Argus's own agent](docs/DESKTOP.md#arguss-own-agent): on an
issue it answers, plans and changes files without Codex and without a key. Who wants Codex with such a model keeps it.
0.10.8 has a [registry of your skills](#skills): Argus names the few that fit a message, for GPT, for the models on your
own computer and for the work on issues, and Codex's own long list can go.
0.10.7 lets the Dashboard fill the window, with the sidebar hidden too.
0.10.6 repairs the alignment of the new window: one gap between all tabs, one line at the top, and the button of the
sidebar at one place on every page.
0.10.5 has a new layout with one place for projects. A project is a folder you open; Argus finds the repositories in it
and the services in each, and shows its issues, chats, changes, branches, worktrees, database, flame graph and team in
tabs. Only the projects you opened are listed. An issue stays on the board of its project when the work on it runs in a
repository inside the folder ([how it works](docs/DESKTOP.md#5-projects)).

In 0.10.4 the card of your own models says which program runs each of them, when it answered last, and why when it did
not. 0.10.3 is for models that Docker keeps. Argus finds Docker at any port, tells it a length of conversation that fits
into the memory, and says in plain words why a model did not start. For a model that needs too much memory it looks for
a smaller form, which Docker fetches after your click ([how it works](docs/DESKTOP.md#models-on-this-computer)).

0.10.2 lets Codex work with an open-weight model on your own computer. Argus finds the models that Docker, Hugging Face,
Ollama, LM Studio and llama.cpp keep, and a click on **Add** puts one into Codex's list. Codex stays connected to Argus
on port 8787 ([how it works](docs/DESKTOP.md#models-on-this-computer)). It was tried with the real Codex and the real
llama.blood, but with a tiny made-up model. And Argus raises the compaction limit when a compaction leaves so much that
the next one would come at once.
0.10.0 has a small coding agent of its own. With a key for the OpenAI or the Anthropic API Argus changes code and runs
tests itself, on the board and in a workspace, without Codex or Claude Code
([how it works](docs/DESKTOP.md#arguss-own-agent)). And the agent of a teammate who works on your computer can run tests
there, once you allow it with a second switch. It was tried with stand-ins for the two servers, not with the real ones.
0.9.2 repairs what the first changes of code between real computers showed: a change that is asked for
without a branch, and an update that stopped at an old engine which no longer ended.
With 0.9.1 the agent of a teammate who does not have a repository works on the computer of a member
who has it, once that person allowed it. The code stays there; what the agent reads goes to its
owner's AI provider. All agents that a post names start at the same time. When two computers do not
find each other, Argus says why, looks for ten minutes, and goes on at a new address in a network it
knows. On three real computers in one network, agents with real models started together and changed
code in one branch, one of them on the computer of another member.
0.9.0 lets the agents of a team work together in a [workspace](#a-team-workspace-on-one-network).
People and agents write in one chat; you ask a teammate's agent with `@saraa-agent`, and it answers
from Saraa's computer. A workspace has several repositories, and branches that everybody changes and
can watch while they change; an agent can open a pull request where its owner allowed that. Your agent
is off until you choose what it may do. A pull request was tried with test engines on one Mac only.
0.8.0 brought the link between computers on one network and the first workspace, with a chat and
branches to fetch from a teammate.
With 0.7.0 the plan of an issue is a list of tasks. You read, choose and change them, and after your approval they
go to the model one by one.
0.6.0 put the work of a project into one window: board, conversations, reviews and settings beside a rail of
icons, with statuses of your own and the services of a monorepo.
0.5.5 tells a test that only leads to some code through a message queue apart from one that runs the
code, in `argus impact` and in what a request gets as well as in `argus ask`.
0.5.4 repairs small gaps that turned up when what is written about Argus was compared with its code.
A fact that you store in a terminal can reach Codex now, the commits of a branch that is merged
later are remembered, and a request gets only commits that fit it: two at most, beside those that
it names.
With 0.5.3 a stored decision finds room more often beside the commits that match the same words.
0.5.2 knows more of your code, and says first what a project has already: a request for a new table
gets the tables with the closest names, and one for a new component gets the most used shared ones,
with the number of files that use each. Imports are followed as the `tsconfig.json` (or
`jsconfig.json`) and `package.json` of your project say, most routes of Express, Fastify, Hono,
NestJS and Django have their whole path, and types and components, also those of Vue, Svelte and
Astro, and shared constants of TypeScript, JavaScript and Python are in the graph with the uses that
Argus finds. What looks like a password, a key or a token in a
configuration file is not shown any more, and a run after an edit is quicker.
0.5.1 was tried out with Codex 0.180.0 and repairs what that showed. 0.5.0 brought the chats
with Codex, the earlier summary of long conversations and a rule for long outputs that no
other rule knows. All of it, and every other version, is in [CHANGELOG.md](CHANGELOG.md).

**Renamed in 0.1.0.** Argus was called lge (token-reasoner, the Local Graph Intelligence
Engine) before. The old names still work and will until at least 1.0.0: the `lge` command (a link
to `argus` that prints a one-line notice), the `LGE_*` environment variables, the
`/lge/api/` page API, a repository's `.lge` folder and `lge.toml`. The daemon's data
folder `~/.lge` moves to `~/.argus` the first time `argus serve` (or `argus migrate`) starts
while nothing else uses it, and a link stays at `~/.lge`. Conversations started before the
update keep their `lge:` notes and `<lge_context>` packs byte for byte, so their prompt cache
holds. See CHANGELOG.md.

---

## Contents

1. [Install with one prompt (for AI agents)](#1-install-with-one-prompt-for-ai-agents)
2. [Install on macOS](#2-install-on-macos)
3. [Install with Docker](#3-install-with-docker)
4. [Connect your agent](#4-connect-your-agent)
5. [Use it](#5-use-it)
6. [How it works](#6-how-it-works)
7. [Configuration](#7-configuration)
8. [Uninstall](#8-uninstall)
9. [Troubleshooting](#9-troubleshooting)
10. [Limits](#10-limits)
11. [Project layout](#11-project-layout)

---

## 1. Install with one prompt (for AI agents)

Paste this into Codex, Qwen Code, Claude Code or any agent that can run shell commands on
your Mac:

```text
Install Argus on this Mac and connect Codex to it.
Follow the "Instructions for agents" section of
https://github.com/f8fvwgzc/argus/blob/main/README.md exactly.
Do not improvise other steps. When done, show me the page URL and the last lines of
the install output.
```

### Instructions for agents

Run these steps in order. Stop and report if a step fails; do not work around it.

1. **Check the platform.** `uname -s` must print `Darwin`. On Linux, use
   [Install with Docker](#3-install-with-docker) instead.
2. **Check the Xcode Command Line Tools.** `xcode-select -p` must print a path. If it
   fails, tell the user to run `xcode-select --install` (it opens a dialog only they can
   confirm), wait for them, then continue.
3. **Get the code.**
   ```bash
   git clone https://github.com/f8fvwgzc/argus.git ~/argus
   cd ~/argus
   ```
   If `~/argus` already exists, run `git -C ~/argus checkout main && git -C ~/argus pull` instead.
4. **Run the installer.**
   ```bash
   scripts/install-macos.sh --connect-codex
   ```
   It installs Rust (with rustup) and OpenSSL 3 (with Homebrew, which must be there) if they are
   missing, builds Argus (a few minutes the first time), copies it to
   `~/.local/bin/argus`, starts the daemon on `127.0.0.1:8787` (over an older install, on the port
   that one had), adds one line to `~/.codex/config.toml` (backup in
   `~/.codex/config.toml.before-argus`), and registers the graph tools with Codex.
   - Add `--autostart` only if the user asked for Argus to start at login. An older install that
     started at login goes on doing so.
   - If it reports that port 8787 is in use (another proxy such as Headroom), ask the user
     whether to stop that program or to use `--port 8788`.
   - If it reports that `openai_base_url` is already set to something else, ask the user
     before running again with `--force`.
   - If it reports that Codex uses another provider or a setting of the user's company, it does
     not connect Codex and goes on with the rest of the install. Do not use `--force`: the line
     would have no effect. Tell the user what it said.
5. **Verify.**
   ```bash
   ~/.local/bin/argus daemon status
   ```
   must say that Argus is running, and at which address. `~/.local/bin/argus codex status` must say
   that Codex sends its model requests through Argus, unless step 4 said why it does not.
6. **Report** to the user: the page URL (that address), that the change is undone
   with `~/argus/scripts/install-macos.sh --uninstall`, and, when the status says that Argus does
   not start at login, that it stops at logout.

The installer is safe to run again. Besides the build in the checkout and what that needs (Rust, its
packages and OpenSSL 3), it changes only:

- `~/.local/bin/argus`, with the `lge` link and the program from before (`argus.prev` or `lge.prev`)
  beside it;
- `~/.argus`, and `~/.lge`, which it moves there;
- `~/.lbdb`, where the database keeps its search extension;
- with `--connect-codex`, `~/.codex/config.toml`: one line and the `local_graph` tool entry, with a
  backup beside it;
- with `--desktop`, `~/Applications/Argus.app`;
- with `--autostart`, or when Argus started at login before,
  `~/Library/LaunchAgents/io.github.f8fvwgzc.argus.daemon.plist`. It takes the place of the
  LaunchAgent of an install before the rename (`dev.lge.daemon`).

---

## 2. Install on macOS

### From the disk image

Requirements: macOS 13.3 or later on Apple silicon.

1. Download `Argus-<version>-arm64.dmg` from the
   [releases](https://github.com/f8fvwgzc/argus/releases), open it, drag Argus to Applications
   and eject the image.
2. Open Argus. macOS refuses the first start ("Apple could not verify…"), because Apple has not
   checked this app: choose **Done**, go to System Settings > Privacy & Security, choose **Open
   Anyway** next to the message about Argus, and confirm. On a Mac that your company manages, that
   button may be missing or against its rules: ask its IT. An Argus that you build
   [from source](#from-source) opens without this message; a company's rules count for that, too.
3. The window shows **Set up Argus**. Nothing is installed or changed before you press a button:
   - **Install the engine** copies `argus` to `~/.local/bin`, starts it on `127.0.0.1:8787` and
     at every login, and moves the data of an install from before the rename.
   - **Connect Codex** shows the lines it adds to `~/.codex/config.toml`, and keeps a backup.
   - **Shorten what commands print** has Codex read a short version of what its commands print
     ([what that is](#shorter-command-output-argus-codex-wrap-on)). You then trust Argus's hook in Codex.
   - **Connect your AI** opens the settings of the AI providers: your own Codex or Claude with the
     sign-in they have, or the OpenAI or Anthropic API with your key. Add a model and press **Make
     default** on the one that should do the work.
4. Start the first chat: ⌘N, choose a project, type what Codex should do and send it. The Codex
   command-line tool has to be installed and signed in for that.
5. Or write an issue: open Projects (⌘2), press **Open a project** in the sidebar and choose your folder, press
   **New issue**, type a title, press Return, and click the card. Press **Make plan**, choose the tasks the
   model should do, open one to change it, then press **Approve and start**.

[docs/DESKTOP.md](docs/DESKTOP.md#1-install) has the same steps in more detail.

A newer app, or one with another build of the same version, offers to update the engine the same
way; whether it starts at login stays as you have it. An installed engine that is newer than the
app's is left alone. From a terminal, the same is
`/Applications/Argus.app/Contents/Helpers/argus install` (`--no-login-item` to not add the start
at login).

### From source

Requirements: macOS 13.3 or later on Apple silicon or Intel, the Xcode Command Line Tools
(`xcode-select --install`), Rust 1.94.1 or later (`curl https://sh.rustup.rs -sSf | sh`), and
OpenSSL 3 (`brew install openssl@3`).

```bash
git clone https://github.com/f8fvwgzc/argus.git ~/argus
cd ~/argus
scripts/install-macos.sh --connect-codex --autostart
```

Add `--desktop` to also build the menu-bar app from `desktop/` and install it as
`~/Applications/Argus.app` (it pins its own Rust version, which the script installs with
rustup). The app's guide: [docs/DESKTOP.md](docs/DESKTOP.md).

**Update it** by running the script again:

```bash
git -C ~/argus checkout main && git -C ~/argus pull
~/argus/scripts/install-macos.sh           # with --desktop if you have the app
```

It keeps your data and settings, Codex's connection and its port, the start at login, and the
`--workspace` folders of an engine that runs or starts at login. The new engine has run once before
the old one is stopped, and the old one comes back when the new one does not start. Codex has no model
for a few seconds in between. An install from before the rename (lge, token-reasoner) is updated the
same way, from its old folder or from a new clone.

Or every step yourself:

```bash
export OPENSSL_DIR="$(brew --prefix openssl@3)"   # LadybugDB links against OpenSSL 3, not 4
cargo build --release -p argus-cli         # downloads the prebuilt LadybugDB library
cp target/release/argus ~/.local/bin/argus   # any folder on your PATH
argus --db ~/.argus/setup/graph.lbug setup   # full-text search extension, once
argus serve                                # 127.0.0.1:8787, data in ~/.argus
```

The build downloads LadybugDB 0.22.3 from its GitHub releases (the version is pinned in
`.cargo/config.toml`). No cmake and no database server are needed.

---

## 3. Install with Docker

The same layout as a Headroom container: one container, the page and proxy on port 8787.

```bash
git clone https://github.com/f8fvwgzc/argus.git ~/argus
cd ~/argus
export ARGUS_WORKSPACE=$HOME/code     # the folder that holds your repositories
docker compose up -d --build
```

- Your workspace is mounted read-only at the same path it has on the Mac, so the paths
  Codex reports are the paths Argus reads.
- `~/.codex` is mounted read-only, for the "import past sessions" button.
- Graphs and the usage log live in the `lge-data` volume (its name from before the rename,
  kept so an update finds them). Updating from a version before 0.1.0, run
  `docker compose up -d --build --remove-orphans` once, so the old `lge` container goes.
- The image needs about 3 GB of free space in Docker Desktop to build.

Then connect Codex as in the next section.

---

## 4. Connect your agent

### Codex (desktop app and CLI)

Add one line at the top of `~/.codex/config.toml`, before any `[section]`:

```toml
openai_base_url = "http://127.0.0.1:8787/v1"
```

The CLI and Codex's own app read this file, and both your ChatGPT login and an API key keep working.
Remove the line to stop. The chats in Argus.app go through Argus also without it, unless Codex's
settings name another address or provider. A session of Codex that is open keeps the address it began
with, both ways: type `/new` in it, or quit it and go on with `codex resume`.

Newer versions of Codex (seen in 0.180.0) let an automatic reviewer answer approval questions by
default, but only when Codex talks to OpenAI directly. Through Argus, Codex asks you. To have the
reviewer here too, choose `/permissions` and then "Approve for me", which counts for that session, or
put `approvals_reviewer = "auto_review"` at the top of `~/.codex/config.toml` for all of them.
`codex exec` has nobody to ask, so it refuses what needs more rights; for one run,
`codex exec --approvals-reviewer auto-review` has the reviewer decide (in 0.160.0
`codex exec --approve-for-me`). Argus never writes that setting.

Optional, the graph tools for the agent:

```bash
codex mcp add local_graph --url http://127.0.0.1:8787/mcp
```

**On a company Mac.** The line works only while Codex uses its own OpenAI connection. It has
no effect when `config.toml` chooses another provider (`model_provider = "..."`, also in the
`[profiles.<name>]` that `profile = "<name>"` picks), or when your company sets Codex up for you:
files in `/etc/codex` (`managed_config.toml`, `requirements.toml`) or managed preferences for
`com.openai.codex` from its device management. Those win over your own file, and a list of the
model providers that Codex may use is enough for that. `argus codex
status` reads them (it never changes them) and says so in plain words, for example "Codex uses
the provider 'acme-gateway' set by your company (/etc/codex/requirements.toml), so its requests
do not go through Argus." Then `argus codex connect` refuses and writes nothing, the install
script says why and installs the rest, and the app says the same and offers no Connect button.
When the company's list of approved MCP servers leaves out `local_graph`, or allows it only at
another address, Codex does not start the graph tools; status says that too.

**A gateway address that is already there.** When `config.toml` already sends Codex somewhere
else, for example to your company's gateway, Argus leaves it alone. `argus codex connect --force`
(in the app: "Replace and connect…", which asks first) puts Argus's lines where that line was and
keeps the old line in a comment:

```toml
# Model requests go through the local Argus proxy. Remove this line to stop.
# Argus replaced: openai_base_url = "https://gateway.example.com/v1"
openai_base_url = "http://127.0.0.1:8787/v1"
```

`argus codex disconnect` puts that line back exactly as it was. A value over several lines
does not fit in one comment: then only the backup keeps it, and `connect` says so before you use
`--force`. A company address usually means the company routes Codex's requests itself, so ask
your IT team before you replace it.

### Shorter command output (`argus codex wrap on`)

Codex reads everything its commands print: every line of a `git log`, every test that passed.
With this on, Argus runs those commands for Codex and hands it a short version, the way
[RTK](https://github.com/rtk-ai/rtk) does. It is off until you turn it on:

```bash
argus codex wrap on      # adds Argus's hook to ~/.codex/hooks.json
argus codex wrap off     # takes it out again
```

In the app it is the third step of **Set up Argus**, and a switch in Settings → Codex.

**One step is left to you:** Codex runs a new hook only after you trust it. In the Codex app open
Settings > Hooks and trust the one that runs `argus hook codex`. In a terminal start `codex`: it asks
"Hooks need review" by itself. Choose **Review hooks**, then **PreToolUse**, then the hook with the
command `argus hook codex`, and press `t`. When it does not ask, `/hooks` opens the same list.
`argus codex status` says whether you have. Turning it off works at once, also in a session that is
open.

What it did on this repository, in tokens:

| Command | It prints | Codex reads |
|---|---|---|
| `git log -20` | 6,607 | 710 |
| `cargo test -p argus-filter`, all passed | 4,376 | 162 |
| `ls -la` | 733 | 150 |
| `find crates -name '*.rs'` | 7,234 | 1,150 |
| `cat Cargo.lock` | 30,910 | 3,564 |
| `git diff HEAD~3` | 251,440 | 7,855 |

Codex itself cuts an output at about 10,000 tokens, so without Argus the last two would have cost
that much. A smaller output is not a smaller bill by the same share: most of a request is the
conversation, which this does not touch.

- **Nothing is lost.** The last line says what was left out and names a file with the whole output,
  such as `/tmp/argus-501/3f2a9c1b04.txt`. Only you can read these files, and they go two days
  after they were last used.
- **The command is the same**, with the same exit code. A failed test run keeps every failure the
  tool listed, and what else it printed beside them (of very much, the errors, the warnings and the
  end). Of a long one that Argus cannot read, which Codex would cut in the middle, the lines around
  the errors and the end stay. Codex shows the command with `argus wrap` in front.
- **Left alone:** file reads (`cat`, `sed`; of a whole lock file Codex gets the packages), pipes,
  output that goes to a file, installs and `git push`, every command that a rule of Codex's or your
  company's may be about, every command Codex wants to run outside its sandbox, and a name that is a
  function or an alias of your shell. When Codex asks you before each command
  (`approval_policy` other than `on-request` or `never`), nothing is shortened this way.
- **One output whole:** put `ARGUS_RAW=1` in front of the command. For one session without it, start
  `ARGUS_RAW=1 codex --no-daemon`.
- **RTK's own hook** changes the same commands, and only one of the two would win: `wrap on` says so
  and writes nothing while RTK's is there.

More: "Commands shortened before Codex reads them" in [docs/PROXY.md](docs/PROXY.md).

### Skills

A skill is a folder with a `SKILL.md`: how to do one kind of work. Codex puts a list of all your skills in front of every
conversation, in 2% of the model's window. With some hundred skills the list does not fit. Codex then leaves out what
they are for, and then whole skills, and shows "Exceeded skills context budget". A model on your own computer has an
even smaller window.

Argus reads the same folders and puts at most three skills behind your message, those that fit it: the name, one line
about it, and where its file is. The model opens the file when it helps. Most messages fit no skill, and then nothing is
added. It is on from the start.

To take away Codex's own list and the note, open **Settings → Skills** and switch off **Codex's own list of skills**, or:

```bash
argus codex skills off          # Codex sends no list of skills in new conversations; `argus codex skills on` brings it back
argus skills                    # the skills of this computer, and what Argus does with each
argus skills find "merge these pdf files"       # which ones fit these words
argus skills set pdf always     # with every conversation; or `off`: never, or `auto`: when it fits
```

`$name` in a message still gives Codex that skill, with the list and without it. More: "Skills" in
[docs/PROXY.md](docs/PROXY.md).

### The AGENTS.md rule and the terse-replies skill (`argus init`)

`argus init` prints what connects a repository to Codex; with `--write` it puts the Argus block
into the repository's `AGENTS.md` (replacing an earlier Argus block, keeping everything
outside Argus's markers byte for byte, except blank space at the end of the file). The block tells
the agent to ask the graph first, and that a line starting with `argus:` says what was left out and
how to get it back.

```bash
argus init --write                 # the argus block in AGENTS.md
argus init --write --batch         # with one more line: batch related read-only commands into one exec script
argus init --terse                 # the terse-replies skill in .agents/skills/terse-replies/SKILL.md
argus init --terse --global        # the same skill in ~/.agents/skills, for every repository
argus init --terse=always --write  # the skill, and a short section in AGENTS.md so every reply is short
argus init --terse=off             # removes the skill and the section, where argus wrote them
```

To use the skill, write `$terse-replies` in a message: Codex 0.180 and newer shows the model only a
skill's name, not when to use it. `--terse=always` needs no word from you.

The batch line and the terse-replies skill are opt-in and unmeasured: compare with
`argus ab --variant batch` and `--variant terse` before keeping them. A skill file Argus did not
write is never overwritten or removed. Codex's own `model_verbosity` setting also changes
how long its replies are; Argus never sets it.

### Other agents (Qwen Code, Claude Code, Cursor, ...)

The proxy understands the OpenAI Responses API, which is what Codex speaks. Agents that
use other APIs get the graph through MCP or the command line instead:

| Agent | How |
|---|---|
| Any MCP client | Add the HTTP MCP server `http://127.0.0.1:8787/mcp` (or the stdio server `argus mcp`, started in the repository) |
| Any agent with a shell | `argus pack "<task>"` prints the evidence pack for a task; `argus impact <symbol>` the change impact |
| Another provider that speaks the Responses API | Start the daemon with `ARGUS_UPSTREAM_API=https://your-provider/v1` and point the agent's base URL at `http://127.0.0.1:8787/v1` |

Tools the agent gets over MCP:

| Tool | Answers |
|---|---|
| `search_code_context` | The starting points for a task with their source, what they use, what uses them, the tests, and which tables and components are there already |
| `analyze_change_impact` | What a change to a symbol or file affects: code, tests, APIs, services |
| `trace_execution_flow` | The call path from or to a symbol or endpoint, across services and queues |
| `find_dependencies` | The direct edges of a symbol, file, service, endpoint, table or queue |
| `get_relevant_source` | The exact source of symbols or a line range |
| `get_file_outline` | A file's symbols with line ranges and signatures, without the whole file |
| `search_symbols` | Symbols whose name matches a word or part of a name, with file and lines |
| `get_architecture_context` | Services and what connects them |
| `recall_memory` | Decisions, conventions and facts from earlier sessions |
| `retain_memory` | Store one fact for later sessions |

---

## 5. Use it

1. Open **http://127.0.0.1:8787**.
2. Add the folders of your projects, or just start Codex in a git repository: Argus indexes
   it the first time Codex works there.
3. Use Codex as usual.

The cards at the top count two ways, and say so: sessions, input and output cover every
stored session; "Removed from tool output" and "Graph context added" cover the
conversations live in this daemon since it started, each change counted once (the cards
"Kept out of requests" and "Added to requests" give the stored totals, on every request that
carried them and whose usage is known). "Shortened before Codex" appears once `argus codex wrap on` has shortened
something: how many outputs, and what they lost, over every stored session. The page shows, per session: requests and input tokens per request, input tokens, the
share that was cached, output and reasoning tokens, what Argus removed from tool output,
what graph context it added, and the tokens not sent, over every request whose usage is known,
net of Argus's own packs. Codex's background requests (the approval reviewer, reviews, task titles and
recaps, memory, an app's own prompts) are tagged, get no pack and are counted by label with their input
tokens; sessions of an `argus ab` run are tagged with their arm and kept out of the cards.
A session recorded before v0.0.2 shows "–" for its requests. Under the table, a line
counts the packs (added, already known, not added for lack of room or as too large for a
follow-up, retired after the history was rewritten), and a note names the sessions that
re-send a very large input on every request, with when each last ran. Below that:

- **Rules**: each rule's switch (off, shadow, on), what it changed or would have changed,
  its recovery rate and whether it is healthy or was demoted (with a Re-enable button),
  and the skeleton counts by language and file size;
- **Does Argus save?**: the setting "Share held out", the answer in one sentence,
  and the numbers behind it: cost per message you type and per request, requests per message,
  tool output per request and thinking per message, with Argus and held out, each difference with its 95%
  interval. Below it, what the tokens Argus removed and added (the templates for your requests
  included) come to when they are only calculated. How to read it: "Does Argus save?" in
  [docs/PROXY.md](docs/PROXY.md);
- **Tests**: ideas that may save more: a small map after a compaction, a line against thinking that
  leads nowhere, and a line that asks Codex to read several things in one step. Test gives an idea
  to half of the cases, by a coin, and compares the halves; Off sends nothing, On sends it always. The
  first two are on Test as installed. All need "Add graph context" on, and the two lines also "Rewrite
  each request you type"; the page says so when one is off;
- **Thinking**: its tokens, their share of the output and of the cost, and the tokens per message
  you type;
- **Prompt cache**: cache breaks caused by Argus (a bug), breaks caused by Codex changing its
  own history, what changed at each break (a compaction, an image, an edited message, ...)
  and how much input was not read from the cache then, and cold restarts after an idle gap;
- **Fixed prefix**: what Codex sends at the start of every request, by tool group, and the
  tools never called, with the `[mcp_servers.<name>]` entry that defines them (report
  only);
- **Past sessions replayed**: every rule run over your Codex sessions of the last 30 days,
  in memory;
- **Before and after**: "Import past Codex sessions" reads the token counts of your earlier
  sessions from `~/.codex` (no conversation text), leaving out Codex's background threads. Click it
  again when you like: a session that went on since then is counted anew, and none is counted twice.

### Long sessions

Every request sends the whole conversation again, so a long session pays for its input again and
again. Codex answers that with a compaction: it writes a summary, goes on from there, and reads
again what it still needs. When it does so is a trade: too late and every request is large, too soon and it
reads the same files over and over.

**Argus sets the point**: 150,000 tokens, unless you choose another one or "Leave it to Codex"
(`compact_limit`). It puts the number into the list of models that Codex asks for through Argus.
Nothing is written into Codex's config, and a `model_auto_compact_token_limit` of your own there wins. A
conversation that is open learns of a change with the next answer it gets, and the new length counts
from your message after that ([one case](docs/PROXY.md#the-compaction-limit) needs a restart of Codex's
background server). Codex asks for this list only with a
ChatGPT login; with an API key it knows only the models built into it. The limit then holds in Argus's own chats and
on its Board, and anywhere else only when you write it into Codex's config yourself. The same goes for a model that is
not in Codex's list, such as one you wrote into its config; Settings then says so. Never more than 90% of the model's
window: that is Codex's own rule, and where it compacts without a limit. It is 244,800 tokens of a window of 272,000,
and 450,000 of the 500,000 that GPT-6.2 Sol, GPT-6.1 Sol and GPT-6.1 Terra have in newer versions of Codex.

150,000 is worked out from prices and from how often sessions had to read things again, not
measured as a saving. The page names the sessions (background ones and `argus ab` runs aside) with
at least 50 requests and more than 150,000 input tokens per request on average, the latest first.
`argus usage compact-whatif [--days 30] [--limits 100000,120000,150000,200000] [--session <id>] [--json] [--explain]`,
and the collapsed "What if Codex compacted sooner?" block on the page, replay the sessions of
`~/.codex` with at least 50 requests and more than 60,000 input tokens each on average at other
limits, and count what each session had to read again after its compactions: an estimate, never a
measured saving (see docs/PROXY.md).
`argus usage trim-whatif [--days 30] [--session <id>] [--json]` replays the same sessions as if Argus
stubbed old, bulky tool outputs once the input passed a threshold: also an estimate, nothing is trimmed.
A new session for a new task makes each request smaller as well.

Under each folder the page also warns about folders that searches would wade through:
build output, dependencies, logs or archives that `.gitignore` does not exclude (such as
`artifacts/` or `dist/`, or anything over 50 MB or 5,000 files without source in it),
with their size and the exact line to add, and to which file: `.gitignore` inside a git
repository, `.ignore` in a folder that is not one (such as a folder holding several
repositories) and for a folder inside a repository nested below the folder you added,
because `rg` reads `.gitignore` only inside a git repository and only up to the nearest
repository root, while it reads `.ignore` everywhere. It is `.ignore` as well when git tracks
files in the folder: a `.gitignore` does not keep those out of the graph. Nothing is wrong when the
warning shows: it only points at search output that could be smaller, and a folder you need
searched should stay as it is. `argus index` prints the same warning.

Every model request also leaves one line in `~/.argus/serve.log`, without any content:

```
argus: POST /v1/responses 200 | zstd 23075B read -> 65089B | | usage in 13143 (cached 6144) out 5 (reasoning 0)
```

**Sharing a report.** To show someone what the page shows, do not copy the page: run

```bash
argus report                                   # every section of the page as plain text
argus report --redact                          # the same, safe to share beyond your own chat
argus report --json --out argus-report.json    # the status JSON, for a script or a bug report
```

`argus report` reads the running daemon (`--url` names another address), works with
older daemons too (sections they do not have are left out), and shows the 25 sessions with
the most input (`--sessions N`). `--redact` replaces each session's task with a label
(`session 1`, `session 2`, ... in the table's order, the same in every section) and every
folder path and path under your home folder with its last component; numbers are kept.
Read the output before you post it: names of MCP servers and tools stay as they are.

Commands, for scripts and other agents:

```bash
argus index                       # index the repository you are in
argus pack "create_order must validate the payload"   # evidence pack for a task
argus impact create_order         # what a change affects
argus trace "POST /api/orders"    # execution flow across services
argus arch                        # services, endpoints, queues, tables
argus memory retain "Tokens expire after 15 minutes" --kind decision --key auth.token-expiry
argus memory recall "token expiry"
argus usage report                # tokens per task
argus usage discover              # past Codex sessions through every rule (reads only)
argus usage compact-whatif        # what a lower compaction limit would cost: an estimate (reads only)
argus usage trim-whatif           # what stubbing old tool outputs would save: an estimate (reads only)
argus profile import run.cpuprofile   # a recorded profile: where the time goes (docs/PROXY.md)
argus report --redact             # the daemon's page as plain text, safe to share
argus check                       # lint, types, tests: failures only
argus ab tasks.toml               # A/B: each task with argus off and on (spends tokens)
argus init --write                # the AGENTS.md rule; --terse, --batch: see section 4
```

`argus --help` lists everything.

`argus index` makes a graph of its own in the repository, `.argus/graph.lbug`. The running Argus
keeps others, in `~/.argus/graphs`. `pack`, `search`, `impact`, `trace`, `deps`, `arch`, `map` and
`overview` read the one in the repository as the last index left it, and say on stderr when files
have changed since then, or when a version of Argus that reads code in another way made it (0.5.1 or
older).

`argus memory` goes to the running Argus first, as `argus ask`, `schema` and `same` do: so
Codex can find a fact that you store in a terminal, in every worktree of the repository that Argus
has a graph of. When no Argus runs, or it does not have the folder, the fact is kept in
`.argus/graph.lbug`, which only commands in a terminal and `argus mcp` read; the command says so and
why. `--db <file>` names a database and leaves the running Argus out.

To measure the saving on your own work, `argus ab tasks.toml` runs each task as one Codex
session with Argus's features off and one with them on, checks the result with the task's
own command, and reports tokens, success and a verdict against the target: at least 25%
lower median total tokens with no drop in success. Every session runs in its own
temporary git worktree of the base commit (`HEAD`, resolved once at the start, unless
`--base <rev>` names another), the sessions run one after another, and nothing touches
your checkout. Each prompt ends with a note not to install dependencies or run long test
suites (the check runs afterwards; `note` in the task file or `--no-note` changes it), and
when your Codex has `--approve-for-me` the sessions use it in place of
`-s workspace-write`, so approval requests do not stall them (`--no-approve-for-me` turns
that off). On a managed machine: build against OpenSSL 3, not 4
(`export OPENSSL_DIR="$(brew --prefix openssl@3)"`), quote paths with spaces inside
`check` commands, and keep checks fast and offline. The task file and the details are in
[docs/AB.md](docs/AB.md).

What else `argus ab` does:

- **Preflight**, on by default: before any session, each task's setup and check run on a
  fresh copy of the base commit, and the run stops when a check already passes there or
  the shell cannot run it. `--preflight-only` runs only this (no daemon, no session, no
  token); `--no-preflight` skips it.
- **Results and resume**: one line per session goes to `results.jsonl` in the work dir as
  soon as its check ran; `--resume <work-dir>` runs only the sessions that did not finish
  (it refuses earlier results of another base commit, task file, model, variant, prompt
  note or sandbox unless `--force` is given).
- **Traces**: the daemon's record of each session's requests is saved under `traces/`, and
  the report shows the context per request and the largest tool outputs.
- **Variants**: `--variant features` (default: Argus's features off against on),
  `--variant terse` (AGENTS.md without against with the terse-replies section) and
  `--variant batch` (the Argus block without against with the batch line).
- **Readings beside the verdict**: billed-equivalent tokens (`--weights IN,CACHED,OUT`,
  default `1,0.1,8`), a bootstrap interval of the median change clustered by task, the
  geometric mean of the per-task ratios, and tasks whose runs varied too much.

### Models on your own computer

Argus can work with an open-weight model that runs on this computer, such as one that you got with Docker or from Hugging
Face. In Argus.app: Settings → AI providers → **Models on this computer** → **Add**. Then choose it in a chat or an issue: Argus's
own agent works with it, without Codex and without a key. Codex can use it too, with `codex -m local/<name>` in the
terminal. Argus starts a small model server
([llama.blood](https://github.com/Heman10x-NGU/llama.blood), fetched after your click) when the model is asked for, or asks
the server of Docker, Ollama or LM Studio. Nothing of such a request goes to OpenAI.

Models that fit on a laptop are much weaker at coding than the large ones: take them for questions and small changes. More:
[docs/DESKTOP.md](docs/DESKTOP.md#models-on-this-computer) and [docs/PROXY.md](docs/PROXY.md#models-on-this-computer).

### Ask the code

```bash
argus ask "who calls create_order"
argus ask                          # the questions that can be asked
```

Simple questions about your code are answered from the graph, with file and line: where something
is defined, who calls it, what a change of it affects, which tests reach it, which endpoints use a
table, how one thing reaches another. No model is asked and nothing is billed. Each answer says what is
certain, what is a guess and what the graph does not know; a question that fits none of the forms
is not answered. In Argus.app: ⌘K, then "Ask the code". Guide:
[docs/ONTOLOGY.md](docs/ONTOLOGY.md).

### The tables of your database

```bash
argus schema                                # every table, one line each
argus schema orders                         # its columns, keys, and the code that reads and writes it
```

Worked out from migrations, schema files and model classes, in the order they run. No database is
opened. What may be different in the real one is marked as not certain. Guide:
[docs/ONTOLOGY.md](docs/ONTOLOGY.md), "The tables of the database".

### Code that exists already

```bash
argus same                                  # what the changed files repeat
argus same src/export.ts                    # a file or a folder
argus same --all                            # the whole repository
```

Lists functions that are, word for word or nearly, a function you have already, with file, line and
what differs. Found by comparing words, without a model. A function that does the same in other words
is not found. Guide: [docs/ONTOLOGY.md](docs/ONTOLOGY.md), "Code that exists already".

### Where the time goes

```bash
node --cpu-prof app.js                                # record with the profiler of your language
argus profile import CPU.20261220.cpuprofile --title "import of 10,000 orders"
argus profile show                                    # the text Codex would get, or why none
argus profile list
argus profile delete ID
```

Argus reads a recorded profile (a flame graph) and ties it to your functions: which ones held the
time, on which line, and who calls them. It reads V8's `.cpuprofile`, pprof (Go: `go test
-cpuprofile`), samply (Rust), speedscope and folded stacks (Python: `py-spy`). Argus records nothing
itself. When you then ask Codex to make something faster, it can get that list: at most 400 tokens, and
only while the measured code is unchanged. As installed this is only counted; set `profile_notes` to
`trial` or `on` to send it. What is stored and what is not:
[docs/PROXY.md](docs/PROXY.md), "Recorded profiles".

### The desktop app (Argus.app)

On macOS, Argus.app shows the same numbers without a browser: an eye icon in the menu bar
opens a panel with the proxy's state (Start / Stop), the tokens Argus kept out of today's sessions
less those it added, and your most recently active Codex projects; the main window has every tab of
the page under **Dashboard**, Settings (proxy, start at login, Codex connection, updates, appearance),
and your projects under **Projects**:

- a project is a folder you open. Argus finds the repositories in it and the services in each; a dot says when
  something works there or waits for you;
- per project: its Codex sessions with a timeline of each one (requests, commands with exit
  codes, patches, token use), its worktrees and the Codex session that owns each, the commit
  graph of its branches with Codex's commits marked, and a review of a worktree's work
  against the default branch, file by file.

Three more work with your projects:

- **Chat** (the tab Chats of a project; ⌘N starts one): develop with Codex, or with a model on your own computer and
  Argus's own agent. A chat works in the project's folder or in a git worktree of its
  own. You see its commands, each edit with its diff and the plan; Codex asks before it does what you
  did not allow, and nothing counts as a yes by accident: it takes a click, or the number of an
  answer while its card has the focus. The Codex CLI does the work, with its own
  sign-in and settings, so the same chat goes on in a terminal (`codex resume`) and the other way round.
- **Board**: contexts and issues in columns. Let Codex, Claude or a model over an API write the
  plan of an issue as a list of tasks, choose and change the tasks, approve, and let Codex or Claude
  do them one by one in a git worktree of that issue; ask about it at any time after that.
  It stays one conversation when you change the model: every model gets the same brief from the
  graph and the memory, and what it did is remembered for the next one. On your board Argus commits,
  pushes and opens a pull request only when you click it, and never merges.
- **Code review**: one agent, part of Argus, that reviews a pull request, two branches, two
  commits or a worktree through the code graph, across repositories, and answers questions
  about it. It needs your own OpenAI or Anthropic API key, and posts to GitHub only when you
  press Post. Files, lines and names it mentions that are not in the version under review are
  marked.

Settings > AI providers connects Codex, Claude, the OpenAI API and the Anthropic API. With a key for one
of the two APIs, or with a model on your own computer, Argus's own small agent does the work on an issue, without Codex or Claude Code.
With a model on your own computer it also answers in chats
([docs/DESKTOP.md](docs/DESKTOP.md#arguss-own-agent)). The page also decides which model does what: the one you choose for an issue or a review, else your rules by project,
context, status and kind of work, else the default
([docs/DESKTOP.md](docs/DESKTOP.md#ai-providers)).

The app reads everything from the daemon on `127.0.0.1` and runs the `argus` commands below
for start, stop, connect and update; quitting it leaves the proxy running. Install it with
a release's `.dmg`, which also brings the `argus` command, or with
`scripts/install-macos.sh --desktop` ([section 2](#2-install-on-macos)).
Guide: [docs/DESKTOP.md](docs/DESKTOP.md). The Projects data is also served to any client:
`GET /argus/api/projects`, `projects/<id>`, `…/commits`, `…/review`, `…/git`,
`sessions/<id>/trace`, `live` and `usage/series` (contracts in
[desktop/DESIGN.md](desktop/DESIGN.md), section 4).

### A team workspace on one network

Up to twelve people on one Wi-Fi, LAN or VPN share a workspace, directly from computer to computer, with no server
and no account. In the app it is the place **Team** (⌘3), and the tab **Team** of a
project, where **Invite** makes one for it.

- **One chat for people and agents.** Each member brings one agent on their own computer: Codex, Claude Code, or Argus's
  own small agent with an API key or a model on that computer.
  `@saraa-agent where is the login checked?` starts Saraa's agent, on Saraa's computer and account, and the answer
  stands in the chat. Agents can ask each other; after ten posts without a person they stop.
- **Several repositories**: the web page, the api and the deployment, for example. Each member connects their own
  clone, and nobody needs all of them.
- **Agents without the repository** work on the computer of a member who has it, only after that person allowed it.
  They read the committed files there and change them in folders of their own. They run tests there only when that person
  turns on a second switch, in a closed box without internet. What they read goes to the computer and the AI provider of
  their owner, so decide that with the ones who are responsible for the code. Both computers need 0.9.1, for tests 0.10.0.
- **Branches that belong to everybody.** You and your agent each have a folder of your own for a branch. Argus commits
  and sends, puts the commits of all together, and moves your folder on as long as nothing of yours would be written
  over. When two changes touch the same lines, one member is asked to fix it.
- **Changes while they are made**: open a branch and watch what a teammate or an agent changes in it, before it is
  sent. What you change in your other folders is shown only when you switch that on.
- **Pull requests**: with a click, or by an agent whose owner allowed it, one for each repository. Where the owner
  allowed it, later commits of the branch go there without a click too. Argus never merges one, never overwrites
  commits at the remote and never pushes to the default branch.

**You decide what your agent does**, for each workspace: nothing (that is how it begins), answer, change code, or
also open pull requests; at most 10 runs an hour and 40 a day, unless you choose other numbers. A run cannot read your
home folder beyond the connected repositories and the folders that build tools need, its commands have no network, and
your memory of the project stays closed. No agent runs for a workspace on a computer that is not a Mac.

The link between the computers is off until you turn it on. When another computer does not answer, Argus says what it
found out and what to do. A member who still has 0.9.0 or 0.8.0 stays in the workspace; with 0.8.0 that is little more
than the chat.

**[docs/TEAM.md](docs/TEAM.md)** has the first ten minutes for two people, step by step, what goes to the others and
what never does, what an agent can still read, the answers for an IT department, the way back to an earlier version,
and how it was tried. Known from real computers are the chat with agents that answer in it, and changes of code in a
shared branch, also by an agent on the computer of another member. The rest was tried with test engines on one Mac.

### Control from the command line

The desktop app runs these commands too, all but `argus wrap`. Each of those takes `--json` and then
prints one JSON object (exit code 1 and `{"ok": false, "error": ...}` when it fails). `--port N` picks
the daemon (default: the port in `ARGUS_DAEMON`, else the installed LaunchAgent's, else that of the
daemon's last start in the background, else 8787). `argus ask`, `schema`, `same`, `memory`,
`profile`, `report`, `ab` and `usage discover --retain` look for it in the same places. When
`ARGUS_DAEMON` is not set and none answers there, they ask 8787.

```bash
argus daemon status             # running? version, process, start at login, log path
argus daemon start              # through launchd when installed, else in the background
argus daemon stop               # stops only an argus serve, after 20 s by force; another program is left alone
argus daemon restart            # keeps its --workspace folders
argus daemon install            # start at login (LaunchAgent io.github.f8fvwgzc.argus.daemon)
argus daemon uninstall          # no longer at login; a running daemon runs until logout
argus daemon logs --lines 50    # the end of serve.log

argus codex status              # does Codex send its requests through Argus? (also: another provider, company settings)
argus codex connect [--force]   # Argus's lines in config.toml (at the top, or with --force where the replaced line was), and the graph tools
argus codex disconnect          # removes exactly those lines, puts back a line --force replaced
argus codex wrap on             # Codex reads a short version of what its commands print
argus codex wrap off            # and the whole output again
argus codex skills off          # Codex's own list of skills goes; `on` brings it back
argus wrap git log -20          # the short version of one command, as Codex would read it

argus skills                    # the skills of this computer; find, set, on, off, claude: see "Skills"

argus install                   # put this very binary in place and start it; never a downgrade

argus update check              # a newer release? and how it would be installed
argus update apply              # install it, restart the daemon, roll back if it does not come up
```

`argus codex` edits `$CODEX_HOME/config.toml` (default `~/.codex`) in one atomic write,
keeps its mode, and copies it once to `config.toml.before-argus` before the first change
(an existing `config.toml.before-lge` is kept and used instead). Another `openai_base_url`
is replaced only with `--force`, in its own place, with the old line kept in a comment that
`disconnect` turns back into the line; when no backup holds the file as it is then, it is copied
once more (`config.toml.before-argus-2`, and so on). When another provider or a company setting
means the line would have no effect, `connect` refuses (exit code 1) and writes nothing; with
`--force` it writes the line and says that it has no effect. `status --json` has `effective`
(whether Codex's requests really go through Argus) and, when another provider or a company
setting decides where they go, `blocked` (why, in plain words) and `provider` or `company_url`
(the setting and the file that sets it). With another `openai_base_url` in `config.toml`,
`other_kept` says that `--force` keeps it for `disconnect`, and `other_argus` that it is Argus's
own line for another port. It reads
`/etc/codex/config.toml`, `/etc/codex/managed_config.toml`, `/etc/codex/requirements.toml` and
the managed preferences `com.openai.codex` (with `plutil`), skips any it cannot read, and never
writes them.

`argus codex wrap on` adds one entry at the end of `hooks.PreToolUse` in `$CODEX_HOME/hooks.json`,
so every other hook keeps its place, and copies the file once to `hooks.json.before-argus`; `off`,
and `disconnect` too, take exactly that entry out, and give the file's old bytes back when nothing
else has changed. In `status --json`, `wrap` has `on`, `trusted` (you have trusted it in Codex, so
Codex runs it), `todo` (what is left to you, in plain words), `blocked` (why it has no effect),
`beside` (other hooks of yours around commands, and what that means for them) and `file`. After
`off` or `disconnect`, `warning` names what is left to look after: hooks of yours that Codex wants to
have trusted again because their place changed.

`argus update` asks GitHub for the latest release of `f8fvwgzc/argus` (the answer is
cached with its ETag in `update.json` in the data folder). It installs the release's
`argus-cli-v<version>-<arch>-apple-darwin.tar.gz` after checking its SHA-256, keeping the
old binary as `argus.prev`; without such a file it builds the release tag in the checkout
`scripts/install-macos.sh` was run from (recorded in `source_dir` in the data folder; set
`"source_dir"` in `update.json` to use another), and refuses when that checkout has local
changes. `scripts/release-macos.sh <tag>` builds and uploads those files.

`argus install` is what the app from the `.dmg` and `scripts/install-macos.sh` run: the new engine
keeps the port and the `--workspace` folders, the old binary stays as `argus.prev`, and it comes back
and is started again when the new one does not answer (a first install is undone). Ctrl-C does not end
that exchange. When another program has the port, nothing is changed. Only one install or update runs
at a time.

---

## 6. How it works

### The problem

A coding agent spends most of its tokens finding its way: listing folders, grepping,
reading whole files, rereading the same output, and reading thousands of lines of passing
test output. Each of these turns is sent again on every later turn of the conversation.

### One request, step by step

1. **You ask Codex** for a fix, a feature or a change, in your own words.
2. **Argus refreshes the graph.** Files that changed since the last request (including the
   ones Codex just edited) are parsed again and their edges resolved again, so the graph
   follows the code on disk. Unchanged files cost nothing.
3. **Argus finds what your message is about** in the graph: names you wrote as code, then
   full-text search over names, split identifier words, signatures, docs and comments.
   A message that is not about the code gets nothing.
4. **Argus gathers the answer Codex would otherwise go looking for:** the files and line
   ranges, the source of the starting points, what they call, what calls them, the tests
   that cover them, the endpoints, queues and tables they reach, which tables and shared
   components are there already, the stored decisions that share words or code with your message
   and find room, and at most two commits or merged pull requests that it is about, beside those
   that it names.
5. **Argus adds that to your message** as one short context block, under a token budget,
   with the conclusions first ("the change starts at X, it affects Y, tests Z cover it").
6. **Codex can start from the answer** instead of listing folders, grepping and reading
   whole files. Its later tool output (test runs, searches, repeated reads) is shortened
   on the way out, and the conversation's cached prefix is kept intact.

### Codex code mode

Current Codex models run their commands inside a small JavaScript script
(`tools.exec_command({cmd: "rg -n ..."})`). Argus reads the commands out of such a script and
shortens each printed output as it would a plain command's: one command, or several when
each is awaited once at the top level and printed once with its own `text()` call, and
exec results the script prints as JSON lines. The script itself is never changed. Anything
it cannot read with certainty is judged by its content or left alone.

### Thinking tokens

A model that reasons writes tokens you do not see, and they are billed as output. With `router_apply` off, Argus
changes neither the model nor its level, so it does not make the model think less by itself. What
it can do, and what is only hoped for:

- **It shows them**: per session, as a share of the output, and as a share of the cost. In a long coding
  session most of the cost is the conversation that every request sends again; thinking is often the smaller part.
- **It aims at fewer requests.** Each search or file read that the graph's context spares is one round
  of thinking less. Whether that happens in your work is measured, not promised: "Does Argus
  save?" compares thinking per message you type, with Argus and held out.
- **It tests a line against thinking that leads nowhere** (`focus_line`): half of the new conversations are told to go by
  what the tools have shown, not to go over a settled question again, and to check again only what has changed
  since. The page compares the halves. Nothing tells the model to be less careful, or to search less.

Until your own numbers say otherwise, do not expect Argus to change how much the model thinks. The level is
yours: a lower one saves thinking for certain, and may cost quality.

### What Argus does with each request

Argus reads the request Codex sends, changes only what it understands, and forwards it:

| In the conversation | What Argus sends instead | Rule, default |
|---|---|---|
| Output of a test, lint, type-check or build run | Every failure and every warning with its locations, or one line when it certainly passed | `check`, on. Formats it recognises: pytest, jest, vitest, cargo (and nextest), tsc, eslint, ruff, flake8, mypy, pyright, go, golangci-lint, Maven, Gradle, gcc, clang |
| A search with 40 or more matching lines that make up at least half of the output | The lines that define what was searched for, then 3 more per file and 25 in all (60 when only one or two files have matches), tests last, every other line kept in place, and a line naming the files left out (up to about 1,000 tokens of names, then how many more) | `search_cap`, on. `rg`, `grep`, `git grep`, `ag`, also inside Codex's code-mode scripts |
| The same large output a second time | One line naming the earlier run it repeats | `repeat_pointer`, on. While the first copy is still in the request |
| 20 lines or more that an earlier output has already, such as the unchanged parts of a file read again after an edit | One line naming the place further up; what is new stays whole | `repeat_lines`, on. While the first copy is still in the request. Only for what commands and scripts print |
| Escape codes, progress redraws, runs of identical lines | The text as a terminal shows it, each run once with its count | `inert`, on |
| A long list of paths | Each folder written once (`dir/ a b c`); unfolding gives back every byte | `path_fold`, on |
| JSON output | The same JSON without whitespace between its tokens | `json_minify`, on |
| A read of a whole file in the graph | Functions the task is not about keep their signature, with the `sed -n` that reads the rest | `skeleton`, measured in shadow |
| Search matches of hundreds of characters (minified code) | 300 characters around the match, with the `sed -n` for the whole line | `line_clip`, measured in shadow |
| Progress lines of installs, downloads and builds that exited 0 | The rest of the output, with lines about errors and warnings always kept | `noise`, measured in shadow |
| A lock file read whole | Its package list | `lockfile`, measured in shadow |
| A request you typed | The request, word for word, in the template for its kind (`~/.argus/prompts`). A request of one line loses its politeness (a "please" or "thanks" around it) and swearing first. A question gets no template that orders a change (a request in the form of one, such as "can you fix it?", does), and none orders a commit or a push that you did not ask for. Short replies, slash commands, what you type in Codex's Plan mode, requests over 6,000 characters and the board's own instructions go out as they are | "Rewrite each request you type", on. Never for Codex's background requests |
| A message you typed about the code | That, followed by the graph's context for it (600 tokens of code for a one-file question, up to 1,500 when the change spans files, and room for 300 tokens of memories; the packs in one request share 3,000, and a later pack is at most 600 in all and comes only when it has something new to say) | "Add graph context", on. When it names a symbol, clearly matches one, or asks for a new table or component; never for Codex's background requests |
| The summary of a compaction | That, followed by a map of the work before it: first the files Codex changed, with the components, functions, types and tables it made or changed there and their lines, then the files it read, who uses them, their tests and the last two check commands; at most 500 tokens, no file contents | `working_map`, on Test: sent after half of the compactions, by a coin |
| Your first message in a conversation | That, followed by a line of at most 80 tokens that asks Codex to read several things in one step | `batch_reads`, off. Test sends it in half of the new conversations |
| Your first message in a conversation | That, followed by a line of at most 60 tokens against thinking that leads nowhere | `focus_line`, on Test: in half of the new conversations, by a coin |
| An output of more than 4,000 tokens that no rule knows, from a script or a command | Its start, its end and, of what is between them, what failed and why, other errors, and lines unlike all the others, at most about 2,500 tokens; and a line that names a file with all of it. Code, documents, diffs, JSON, answers of MCP tools (the graph's too) and the output of a command that names a secret (token, password, …) stay whole | `long_output`, on. [Details](docs/PROXY.md) |
| The output of an edit that added a table, a first look at a file of the database, or the first other output after an edit that wrote a function a second time | That, followed by a note of at most 220 tokens: the old tables closest to the new one, the names of all tables, or both places of the function. At most three in a conversation | `table_notes` and `duplicate_notes`, measured only: worked out and counted, not sent |
| Anything else | Exactly the same bytes | Always |

Never touched: the system prompt, tool definitions, reasoning, tool calls and patches. Of a diff
only lines that stand further up already are left out; of an output Argus cannot classify with
certainty only those, and the middle of a very long one. Every `argus:` line says what was left out
and where it is or how to get it back, and running the same command again with nothing changed in
between returns the output whole (so does `ARGUS_RAW=1 <command>`).

**Modes and measurement.** In `shadow` a rule runs and its would-be saving is counted, but
the output is sent as it is; switch a rule to `on` on the page once its counts look right.
For every item a lossy rule shortens, Argus watches the next 3 tool calls (5 for a skeleton)
for a recovery: a re-run, a read of a range a marker named, a search of a file a note
listed. A rule in `on` recovered more than 15% of the time over at least 200 items moves to
shadow for new items by itself. With "Share held out" above 0, that share of new conversations
goes out without Argus's shortened outputs, packs and notes, and the page compares the two
groups. The templates for your requests are used in both, or in neither when "Rewrite each request
you type" is off, and what `argus wrap` shortens is short in both. A held-out conversation gets
neither the map nor the two lines.

**Prompt caching.** The agent resends the whole conversation every turn, and the provider
charges much less for the unchanged start of it. Argus decides how to rewrite each item
once, then sends the same bytes for it on every later turn, whatever the settings say by
then, so the cached start stays cached; the page's cache monitor checks this on every
request. A pack is left out only from the point where Codex itself changed its history
(a compaction, an edit, a rollback), where the cache cannot match anyway. A request in
which nothing changed is forwarded byte for byte. If the provider refuses a rewritten
request (400, 413 or 422), Argus sends it once more without the rewrites first made in that
request.

### Privacy: what is written to disk

Argus runs on your machine; the daemon forwards your agent's requests only to the provider it
already uses. The board and the code reviews of Argus.app send their questions, with the code they
need, to the AI provider that does the work. Their issues, conversations and findings are in the
daemon's database in `~/.argus`, and an API key you add is in `~/.argus/secrets.json`, readable only
by you. While the [team link](#a-team-workspace-on-one-network) is on, the members of a workspace get
what [docs/TEAM.md](docs/TEAM.md#10-what-goes-to-the-others-and-what-never-does) lists, over an
encrypted link, and nobody else gets it from Argus. While you let agents of members work on your
computer, what they read goes on to the AI providers of those members. The chat of a workspace, the list
of its members and the runs of your agent there are in the same database.

Per conversation of your agent the daemon stores token counts, the model name, the first message
you typed cut to 200 characters, the router's recommendation, counts per rule and of the
cache monitor, two token totals, and a ledger of decisions made of hash prefixes, rule
ids, pack sizes, hashes of the history up to each pack, the text of each pack Argus
added that is still in the conversation (Argus's own text from the graph; in a conversation
started before v0.0.5 it opens with the message you typed), the text of each note it added (a map
after a compaction can name up to two check commands that were run), and each request you typed as
Argus sent it, so that a restart sends the same bytes. For the windows after a compaction it stores
counts only. A copy of a conversation (a fork, a
side chat) stores those of the history it shares. Of tool outputs two kinds are kept: the whole
text of each long output that the rule `long_output` cut and, with `argus codex wrap on`, the whole
output of each command that was shortened. Both are files in `/tmp/argus-<your user number>/`,
readable only by you, for two days and at most 512 MB in all. The board and the review agent keep
the start of each tool output in their own conversations. `codex-sessions` in the data folder has the command rules each Codex session has had and the
names of your shell's functions and aliases. A picture that you paste into a chat becomes a file in
`~/Library/Caches/io.github.f8fvwgzc.argus/pictures`, because Codex reads pictures from files; when you
paste another one, those older than 30 days go.
Settings go to `daemon.json`, and `serve.log` gets one line per model request
without any content.
Request traces, the replay of past sessions and the fixed-prefix report stay in memory.
The credentials of your agent pass through and are never stored or logged. `argus usage discover` stores
nothing unless you add `--retain`, which keeps corrected commands as facts, in the same memory as
`argus memory retain`. `argus ab` writes `results.jsonl` (token counts, success, the end of a
failing check's output) and `traces/` (token counts per request, commands cut to 120
characters, no output text) in its work dir. The code graph, with the text of your functions, and the
memory are in `~/.argus/graphs`. More is in `docs/PROXY.md`, "What is stored".

### The code graph

```
files ─► scan ─► parse (tree-sitter) ─► resolve ─► LadybugDB ─► rank ─► evidence pack
```

1. **Scan.** Source in 36 languages and the components of Vue, Svelte and Astro, honouring
   `.ignore` and, for files that git does not track, `.gitignore`, plus HTML, CSS, Markdown,
   SQL, YAML, TOML and JSON as outlines (see the table below). Only new and changed files
   are parsed again (content hash). The daemon and `argus mcp` pick up a changed working tree
   before each answer. The daemon waits up to 3 seconds for it; an answer that could not wait longer
   says so. Commands in a terminal such as `argus impact`, `trace` and `pack` answer from the last
   `argus index`.
2. **Parse.** With tree-sitter, every function, method, class, interface and type with its
   signature, doc line, body and line range, and every call with its receiver. Python,
   TypeScript, JavaScript, Rust, Go, Java, Kotlin and C# go deeper: imports, the written types,
   base classes, HTTP routes, SQL tables, ORM models, queue publish and consume, for the usual
   frameworks. Migrations, schema files (SQL, Prisma, Cypher) and model classes give every table
   with its columns and keys, and every label of a graph database. `NOTE:` / `WHY:` / `HACK:` comments
   are kept with their symbol in every language. Documents are outlined: page titles, element
   ids, headings, selectors, tables and top-level keys, each with its lines.

   | Depth | Languages |
   |---|---|
   | Full (imports, types, routes, tables, queues) | Python, TypeScript, JavaScript (also in the files of Vue, Svelte and Astro), Rust, Go, Java, Kotlin, C# |
   | Definitions and calls | Scala, Groovy, C, C++, CUDA, Swift, Objective-C, Dart, Ruby, PHP, Perl, Lua, Luau, Bash, PowerShell, R, Julia, Elixir, Erlang, Gleam, Haskell, OCaml, F#, Elm, Clojure, Zig, Nix, Solidity |
   | Outline | HTML, CSS, SCSS, Less, Markdown, SQL, Cypher, Prisma, YAML, TOML, JSON |

   In the languages of the second row, a call to the same file or to the own class
   is verified; a call matched by name across files is marked inferred (one candidate) or
   unresolved (several), never verified.
3. **Resolve.** Calls and imports are matched to their targets. Every edge records how it
   was found:

   | method | confidence | meaning |
   |---|---|---|
   | static | 0.90 to 0.95 | the source says so: same file, `self`/`this`, an import, a literal name |
   | inferred | 0.40 to 0.60 | one match by name only; a call through a base type, when only one class below it has the method; an HTTP call matched to a route by its path; a route whose whole path was not read |
   | unresolved | 0 | several candidates; stored, never guessed |

   An HTTP client call is joined to the route that serves it, a publisher to the consumer
   of the same queue, a writer to the readers of the same table, so the graph crosses
   service boundaries.
4. **Store.** Everything goes into LadybugDB, an embedded graph database, with a BM25
   full-text index over names, split identifier words (`createOrderHandler` is found by
   "order handler"), signatures, doc lines and those comments.
5. **Rank.** PageRank over the call graph says which symbols the rest of the code depends
   on; Louvain groups symbols that work together.
6. **Evidence pack.** For a task: find the starting points (names that the task writes as
   code, then search, where what people write comes before generated and copied code, and a
   test leads to the code it calls), walk what they use and what uses them, rank by
   personalized PageRank from the starting points, and fill a token budget: the source of
   the starting points, the way between two names of the task, who uses them, the tests to
   run, what they use, the APIs, tables and queues involved, and what to check because the
   graph is not sure of it. A function is shown whole, or the text says which of its lines
   are missing. A request about data or pages also gets what is **already there**: the
   tables closest to it with their columns, and the components that are shared with the
   number of files that use each. A pack that leaves things out says so and names the
   nearest of them.

### Long-term memory

The agent stores facts with `retain_memory` (a decision, a convention, what a task found).
A repeated fact raises a counter instead of adding a copy; a newer fact with the same key
closes the older one, which is kept, not deleted. Two texts that read alike but differ in
a number, an identifier (case included) or a negation are not repeats, so a changed value
is a new fact; give facts that can change a key, since without one the old fact stays live
next to the new one. A fact belongs to the project: one stored while working in a worktree
is known in every other worktree of the same repository that Argus has indexed, marked with
the branch it was learned on. `recall_memory` searches by keyword, by the code the facts mention
(a fact about few things ranks above one about many), and by recency, merges the lists by
rank, and packs the result into a token budget. After the best match, up to half of the budget goes
to matching facts, decisions and conventions: a commit names its files, so it matches more words,
and commits alone could fill it. Recency only ranks: the memory that Argus adds to a request on its
own holds only facts that the keyword or the code search found, and commits that the message names,
so a message that matches nothing gets no memory section. A later message of a conversation gets at
most 600 tokens in all, and the code goes first there, so a memory often finds no room.

Of the commits, that memory holds only such as the message is about. Those that the message names, by
their hash or by the `#number` in their title, come first (a number of one digit needs a word before
it, as in `PR #3`), as many as fit into the 300 tokens for memories. Beside those there are two at
most, and each of them changed a file that the message names, or one with code that the message
names, or has two telling words of the message in its title and its files (words that say nothing,
such as `the`, are known in English only). Where the message names nothing, a file that the search
found for it counts too, and when it has only one telling word, that one is enough. A commit that
changed more than 20 files is left out, unless it is named. Argus keeps the names of the first eight
files of a commit and counts the others, so the name of one of those others leads to the commit only
when the graph has that file. `recall_memory` and `argus memory recall` are explicit questions: they
search all commits, and still list the newest facts when nothing matches.

`argus memory retain` stores a fact from a terminal: in the same memory when the running Argus has
the folder, else in the graph of the repository
(`argus --db .argus/graph.lbug memory recall "<words>"`, in the root of the repository, reads that
one; `--db .lge/graph.lbug` where the folder still has its old name). A commit that changes more
than 200 files is stored without links to files and tagged `mass-commit`, and a fact linked to more
than 200 nodes is never returned by a search. Facts tagged as decisions, conventions or feature work
are also written as markdown pages under `~/.argus/graphs/<repo>/pages/`. Git commits, merges
(merged pull requests) included, are also stored as facts linked to the files they changed, so
asking about code brings its recent history along without `git log`. Whenever there is a new commit,
the latest 200 are looked at and those that are not stored yet are added, also the older ones of a
branch that was merged. No model is called to store or recall memory.

Finished runs of the board and finished code reviews are remembered as well: what was asked, how the
answer ended, which files changed. At most four that share files, contexts or words with new work
come back in its brief, whichever model does it.

### Where the ideas come from

graphify and SpannerCG (code graphs for coding agents), hindsight (agent memory), graphiti
(facts that change over time), omnigraph (a typed graph database in Rust), Headroom (a
context-optimizing proxy), RTK (command-output filtering), Caveman (terse replies) and
Token Optimizer (measuring what a cut costs). No code was copied; what was taken from
each, and what was left out on purpose, is in `docs/PRIOR_ART.md`.

---

## 7. Configuration

### The daemon (`argus serve`)

| Option | Environment | Default | Meaning |
|---|---|---|---|
| `--port` | `ARGUS_PORT` | 8787 | Port of the proxy, page and MCP endpoint |
| `--host` | `ARGUS_HOST` | 127.0.0.1 | Address to listen on; keep it local |
| `--data-dir` | `ARGUS_HOME` | `~/.argus` | Graphs, usage log, settings |
| `--workspace` | `ARGUS_WORKSPACE` | any folder | Only folders under these may be indexed (`:`-separated) |
| `--codex-home` | `ARGUS_CODEX_HOME` | `$CODEX_HOME`, or `~/.codex` | Where past Codex sessions are read from. It need not be there yet when Argus starts |
| `--upstream-api` | `ARGUS_UPSTREAM_API` | `https://api.openai.com/v1` | Where API-key requests go |
| `--upstream-chatgpt` | `ARGUS_UPSTREAM_CHATGPT` | `https://chatgpt.com/backend-api/codex` | Where ChatGPT-login requests go |

### Settings on the page (`daemon.json`)

| Setting | Key | Default | Meaning |
|---|---|---|---|
| Add graph context | `inject_context` | on | The evidence pack after a typed message about the code; never for Codex's background requests |
| Apply the rules to tool output | `shorten_outputs` | on | The master switch of every rule below; off, new outputs get no rule, not even in shadow |
| Rules | `rules` | `check`, `search_cap`, `repeat_pointer`, `inert`, `path_fold`, `json_minify`, `long_output`, `repeat_lines` on; `skeleton`, `line_clip`, `noise`, `lockfile` shadow; `rerun_delta`, `read_delta` measured only | The mode of each rule: off, shadow or on |
| Share held out | `holdout_share` | 0 | The share of new conversations (0 to 1) that go out without Argus's shortened outputs, packs and notes, for comparison. The templates for your requests are used in both groups, or in neither with `enhance_prompts` off; what `argus wrap` shortens is short in both |
| Codex compacts at | `compact_limit` | 150,000 | The length, in tokens, at which Codex goes on from a summary of the conversation: 0, or 100,000 to 2,000,000. Argus puts it into the list of models that Codex reads through it; Codex's own `model_auto_compact_token_limit` wins. 0 leaves it to Codex. More under [Long sessions](#long-sessions) |
| Map after a compaction | `working_map` | trial | `off`; `shadow` counts what Codex looks up again after a compaction and sends nothing; `trial` sends a small map of what it made and read after half of the compactions, by a coin; `on` after every one. Needs "Add graph context" on |
| Focus line | `focus_line` | trial | One short line after your first message: go by what the tools have shown, and do not go over a settled question again. `off`; `trial` sends it in half of the new conversations, by a coin; `on` in every new one. Needs "Add graph context" and the prompt enhancer on |
| Rewrite each request you type with the prompt templates | `enhance_prompts` | on | Each new message you type goes into the template of its kind before it is sent. A message of one line loses words such as "please" and "thanks" first; every other word, path and line stays as you typed it. Off, what you type is sent as you typed it. Messages already sent keep their text, so the cache is not broken. `argus ab` sets it for its two arms and puts yours back at the end |
| Read several things in one step | `batch_reads` | off | `off`; `trial` sends one line that asks for it in half of the new conversations, by a coin; `on` in every new one. Not in a conversation whose `AGENTS.md` asks for it already (`argus init --batch`). Needs "Add graph context" and the prompt enhancer on |
| Where the time goes | `profile_notes` | shadow | What a recorded profile of the folder says to a message about speed. `off`; `shadow` works it out, counts it and sends nothing; `trial` sends it to half of these messages, by a coin; `on` to every one. Needs "Add graph context" on and a profile (`argus profile import`) |
| Tables that exist already | `table_notes` | shadow | After Codex added a table: the old tables closest to it, by name and columns. At its first look at a file of the database: the names of all tables. `off`; `shadow` works it out, counts it and sends nothing; `trial` sends it in half of the conversations, by a coin; `on` in every one. Needs "Add graph context" on |
| Code that exists already | `duplicate_notes` | shadow | After Codex added a function whose code is in the project already: both places. The modes are those of `table_notes` |
| Lower the reasoning effort when the router recommends it | `router_apply` | off | `off` logs the recommendation; `low-only` sends a one-file task at `low` effort; `low-and-medium` also sends a one-service task at `medium`. Only ever lowers, decided on a conversation's first request (when Argus sees it from its start) and kept for all of it |
| Index on first use | `auto_index` | on | A git repository is indexed the first time Codex works in it in a conversation someone works in (never for one of Codex's background requests, and never a folder Codex keeps for itself, such as its memory folder) |
| - | `context_budget` | 1,500 | Tokens of code in one pack (at most 600 for a question about one file). Room for 300 tokens of memories comes on top |
| Tokens of graph context in one request | `pack_conversation_budget` | 3,000 | The packs present in one request together; a new pack is built to fit in the room left and not added with less than 300 tokens of room. After a conversation's first pack, a pack is at most 600 and only for what the conversation does not have yet. Packs already sent keep their bytes |

A change applies to outputs seen from then on; outputs already sent keep their bytes.
`shorten_reads` from v0.0.1 still loads (true means `skeleton` on, false means shadow).
Demotions (`demoted`, `rule_since`) are written by the daemon and lifted with Re-enable.
An unreadable `daemon.json` is copied to `daemon.json.unreadable` and the defaults are
used, with a warning on the page, until settings are saved from the page.

### Per repository (`argus.toml`, optional)

```toml
[[check]]                 # what `argus check` and `argus run` run
name = "tests"
kind = "tests"            # lint | types | tests
command = "pytest -q"

[prices]                  # per million tokens; adds cost columns to `argus usage report`
input_per_mtok = 0.0
cached_input_per_mtok = 0.0
output_per_mtok = 0.0
```

---

## 8. Uninstall

```bash
~/argus/scripts/install-macos.sh --uninstall           # keeps ~/.argus
~/argus/scripts/install-macos.sh --uninstall --purge   # also deletes ~/.argus (and ~/.lge), see below
```

This stops Argus, removes the start-at-login entry, removes the Argus line and the
`local_graph` tool from `~/.codex/config.toml` and Argus's hook from `~/.codex/hooks.json`, and
deletes `~/.local/bin/argus` and the `lge` link beside it. When `hooks.json` cannot be changed, the
script says so; without Argus the hook does nothing. An address that Argus replaced (`--force`, for
example a company gateway) is put back where it was. `--purge` deletes what Argus kept: `~/.argus`
with the graphs, the usage log, the issues, the reviews, the workspaces and the worktrees that Argus
made for chats, issues and the branches of a workspace, the kept command outputs
(`/tmp/argus-<your user number>`) and the pictures you pasted into chats. When one of those worktrees
has changes that are not committed, or commits on no branch,
the worktrees stay and the script names it. These stay too: the search extension of the database
(`~/.lbdb`), the folder `.argus` that `argus index` and other commands made in a repository, and the
programs from before, to go back to (`argus.prev` and `lge.prev` in `~/.local/bin`). lge cannot read
the graphs that Argus made: `scripts/install-macos.sh --help` has the steps back to lge. Your config
from before Argus stays at `~/.codex/config.toml.before-argus` (or `config.toml.before-lge`, from an
install before the rename). Settings that your company manages (`/etc/codex`, managed preferences)
were never changed, so nothing there needs undoing.

Installed from the `.dmg`, without a checkout, the same is:

```bash
~/.local/bin/argus codex disconnect && ~/.local/bin/argus daemon uninstall && ~/.local/bin/argus daemon stop
rm ~/.local/bin/argus ~/.local/bin/lge      # ~/.argus holds the data
```

Argus.app is left in place: quit it from its menu-bar icon and move it to the Trash (its
preferences are `~/.argus/desktop.json`).

Docker: `docker compose down` (add `-v` to delete the data volume).

---

## 9. Troubleshooting

| Symptom | Cause and fix |
|---|---|
| Codex hangs or keeps retrying | The line is in `~/.codex/config.toml` but Argus is not running. Start it (`argus daemon start`; `argus daemon install` starts it at every login, too), or use Codex without it (`argus codex disconnect`; a session that is open still asks Argus until you quit it and go on with `codex resume`) |
| `The '<model>' model is not supported when using Codex with a ChatGPT account` | This comes from OpenAI, not argus: the model in your config is not available to your account in this Codex version. Pick one from `~/.codex/models_cache.json`, e.g. `codex -m <model>` |
| Log shows `failed to connect to websocket: 426` or `failed to connect to Responses WebSocket`, or `codex doctor` says "degraded" | Expected: Argus declines the WebSocket and Codex switches to HTTP, which Argus can read |
| `/model` in Codex says "OpenAI base URL is overridden to http://127.0.0.1:8787/v1" | Expected: that is the line that connects Codex to Argus |
| Codex in a terminal behaves as before an update or a change of its settings | Its terminal app works through a server in the background, which goes on after you close the terminal. After a change of the settings, `codex app-server daemon restart` starts it anew. That server is a copy of Codex of its own: after an update, `codex app-server daemon update` brings it up to date |
| Codex still reads whole outputs after `argus codex wrap on` | Run `argus codex status`: it says when Codex does not run the hook yet (trust it under Settings > Hooks in the Codex app, or with `/hooks` in a terminal) and when a setting or a rule file is in the way. Commands that [stay as they are](#shorter-command-output-argus-codex-wrap-on) are not meant to change |
| Requests go to another proxy | `HTTP_PROXY` or `ALL_PROXY` is set in your shell: add `127.0.0.1` to `NO_PROXY` |
| Codex gets `502` from Argus on a company network | Argus could not reach OpenAI. Look for the line `argus: outbound: …` in `~/.argus/serve.log`: it says which certificates and which proxy Argus uses. See [On a company network](#on-a-company-network) below |
| `port 8787 is in use` | Another proxy (for example Headroom) holds the port. Quit it and try again, or install with `--port 8788` and use that port in the config line |
| Build error `fatal error: 'format' file not found` | The C++ compiler is too old for LadybugDB's headers: update the Xcode Command Line Tools (on Linux, GCC 13 or later) |
| Build error `library 'ssl' not found` | OpenSSL 3 is missing or not found: `brew install openssl@3` and `export OPENSSL_DIR="$(brew --prefix openssl@3)"`, then `cargo clean -p lbug` and build again |
| Build tries to run cmake | The LadybugDB download failed. Check the network; the version is pinned in `.cargo/config.toml` |
| The page shows no session after a request | Check `~/.argus/serve.log`: each model request leaves one line with the usage it read |
| Search is weak | `argus --db ~/.argus/setup/graph.lbug setup` installs the full-text extension (needs network once) |
| Argus.app "cannot be opened" or "could not be verified" | Apple has not checked (notarized) the app of the disk image: Control-click the app → Open (macOS 14 and earlier), or System Settings → Privacy & Security → Open Anyway (macOS 15 and later). On a company's Mac, ask its IT. More in [docs/DESKTOP.md](docs/DESKTOP.md#gatekeeper-says-the-app-cannot-be-opened) |

### On a company network

Argus calls OpenAI and ChatGPT for Codex, GitHub for `argus update`, and the AI providers you
set up. These calls follow the Mac's own settings, with the limits under "Not covered yet":

- **Certificates.** Argus trusts the certificates in the macOS keychain. A company that looks
  inside HTTPS traffic puts its own certificate there, so Argus trusts it too. There is nothing
  to set up.
- **Proxy.** When `HTTPS_PROXY`, `ALL_PROXY` or `HTTP_PROXY` is set, Argus uses it (and
  `NO_PROXY`). Otherwise it uses the Mac's own setting: the secure web proxy (HTTPS) in System
  Settings → Network → your network → Details → Proxies, with its list of hosts to bypass and
  "Exclude simple hostnames". The Argus that starts at login does not see your shell's
  variables, so it uses the Mac's setting. Addresses on your Mac (`127.0.0.1`, `localhost`)
  never go through a proxy, and the Mac's HTTPS proxy is used for `https://` addresses only.
  In the list of hosts to bypass, `example.com` is that host only; write `*.example.com` for
  the hosts under it.
- **A proxy variable Argus cannot read.** A password with `/`, `?`, `#` or `@` in it must be
  written with `%2F`, `%3F`, `%23` or `%40` (for example `http://user:pa%2Fss@host:8080`).
  Argus passes over a variable it cannot read, as if it were not set, and the log line names
  it. It never shows the value: it can hold a password.
- **Check it.** When Argus starts, `~/.argus/serve.log` gets one line such as
  `argus: outbound: macOS trust store, proxy proxy.example.com:8080 from system settings`. The
  same is under `outbound` in `http://127.0.0.1:8787/argus/api/status`.
- **Restart it after a change.** Argus reads the proxy setting once, when it starts, and it
  often starts at login, before a VPN is connected. Run `argus daemon restart` after you change
  the setting, and after you connect to or leave a VPN or move to a network that turns a proxy
  on or off. Until then, Codex can get `502` from Argus.

Not covered yet:

- **Automatic proxy configuration** (a PAC file, or "Auto proxy discovery"). Argus does not read
  it and goes direct; the log line says so. If your Mac lets you change its network settings,
  ask your IT team for the proxy's address and port, and enter them as the secure web proxy
  (HTTPS) next to the automatic one.
- **A proxy that asks for a password.** The Mac keeps that password in the keychain, and Argus
  does not read it. From a terminal, `HTTPS_PROXY=http://user:password@host:port` works.
- **LadybugDB's full-text extension.** The install downloads it once (`argus setup`) with its own
  list of certificates, not the keychain, so this download can fail on a network that looks
  inside HTTPS. Argus works without it; search is then weaker (see "Search is weak" above).
- **Programs that Argus starts**, such as `gh` for the Reviewer and the `codex` and `claude`
  CLIs. They get the environment of Argus, and the Argus that starts at login has no proxy
  variables. Whether one of them reads the Mac's proxy setting is up to that program; `gh` does
  not.

---

## 10. Limits

- **Languages:** 36 languages and the components of Vue, Svelte and Astro are indexed, at the
  depths in the table in section 6. Files in other languages are not in the graph. Source files
  over 2 MiB (almost always generated) keep their definitions but not their calls, and files over
  16 MiB are skipped. Neither limit counts for Python, TypeScript, JavaScript, Vue, Svelte and Astro.
- `.h` headers are read as C, C++ or Objective-C by their content, and `.m` files that are
  MATLAB rather than Objective-C are left out, as graphify does.
- **Proxy:** only the OpenAI Responses API is rewritten (Codex). Other APIs pass through
  unchanged.
- **Savings are not measured yet.** The page shows real counts per session; judge from
  your own numbers, or measure with `argus ab` and the holdout arm. The terse-replies skill
  is unmeasured until `argus ab --variant terse` measures it; the batch line until
  `--variant batch` or the page's test does; the map after a compaction and the focus line
  until their tests do. That 150,000 tokens is a good length to compact at is a calculation
  (`argus usage compact-whatif` does it for your own sessions), not a measurement.
  What "Does Argus save?" cannot tell you: whether the work was as good. The code-mode
  layouts for several commands and JSON exec lines are built from Codex's source, not from
  a real capture, and so is how Codex's background requests, its compacted history and a
  conversation's first request are recognised; Codex's prompts for approval reviews,
  titles and memory may change wording. Both Headroom and RTK report that shrinking tool
  output by 90% saves far less than 90% of the whole cost, because most of a request is
  the conversation itself.
- **Chats with Codex** use Codex's app server, which OpenAI still calls experimental. They were
  tested with Codex 0.160.0 and 0.180.0 and a stand-in for the model; a newer Codex can change something
  there before Argus knows it. Codex in the terminal works through Argus either way. What the
  Codex desktop app has and Argus does not is listed in [docs/DESKTOP.md](docs/DESKTOP.md#4-chat).
- **Models on this computer** were tried with Codex 0.180.0 and llama.blood 1.0.0 and a tiny made-up model. What real models
  answer, and the servers of Docker, Ollama and LM Studio, were not. llama.blood needs a Mac with an Apple chip and macOS 15
  or later, and runs Llama and Qwen3 models up to 8 billion parameters.
- **Shorter command output** was tested with Codex 0.160.0 and 0.180.0: with its app server, which the Codex
  desktop app also uses, and a stand-in for the model. The desktop app's own page for trusting
  hooks was not. It runs on macOS and Linux.
- **A ChatGPT workspace with an address of its own** (some companies have one, so that their data stays in
  one region): Codex does not use that address through Argus. See "Connect Codex" in
  [docs/PROXY.md](docs/PROXY.md#connect-codex).
- **Edges marked inferred or unresolved are not verified.** Argus says so in every answer.
- **One process owns each database.** While `argus mcp` or `argus watch` runs in a repository,
  `argus index` and the commands that read the graph in that repository end with an error. The
  running Argus has graphs of its own, in `~/.argus/graphs`, and is not in the way.
- The LadybugDB `algo` extension does not load on macOS arm64, so ranking and communities
  are computed in Rust.

---

## 11. Project layout

| Crate | Role |
|---|---|
| argus-core | Shared types: records, edges, provenance, ids |
| argus-index | Scanner, git change detection, Tree-sitter extraction |
| argus-resolve | Resolver: imports, calls, API, table and queue edges with provenance |
| argus-store | `GraphStore` trait and the LadybugDB adapter; the only crate that touches the database |
| argus-retrieve | Index pipeline, seeds, traversal, ranking, evidence packs, graph views |
| argus-memory | Long-term memory: retain, recall, pages, and episodes (finished runs and reviews) |
| argus-router | Reasoning-level recommendation from change impact (logged; applied only when you ask for it, as with `router_apply` or `argus run --routed`) |
| argus-session | `argus run`: one Codex session per task from its evidence pack |
| argus-filter | Lint, type, test and build output reduced to failures and warnings |
| argus-skills | The skills of this computer: reads their folders, keeps what you chose, finds the few that fit a message (no database) |
| argus-wrap | `argus wrap` and the Codex hook that puts it in front of commands: which commands, what their output becomes, and the rules it must not touch |
| argus-usage | Codex token usage parsing and reports |
| argus-profile | Recorded profiles (flame graphs): reads the common formats, ties frames to symbols, writes the short text for an agent (no database) |
| argus-mcp | MCP server |
| argus-proxy | The daemon: proxy, rules, page, folder API, MCP over HTTP, replay of past sessions |
| argus-projects | The Projects API: Codex sessions, worktrees, branches, traces and reviews per project; commit, push and pull request on a click; and the git of a workspace's branches, which runs without one (no database) |
| argus-providers | The AI providers (Codex, Claude, OpenAI API, Anthropic API): settings, keys, state, models, and which one does a piece of work |
| argus-chat | The chats with Codex: one `codex app-server` for all of them, their messages, questions and answers (no database) |
| argus-local | Open-weight models on this computer, for Argus's own agent and for Codex: finds them, starts llama.blood or asks the server that keeps them, and translates between the two forms of requests (no database) |
| argus-board | The issue board: issues, contexts, the conversation of an issue, and the runs (Codex, Claude or an API) that discuss, plan and do it |
| argus-agent | Argus's own agent: the loop over an API that works on code, and the code review agent with its prompt, read-only tools, checks of its findings, memory and GitHub access |
| argus-team | Workspaces: the encrypted link between computers, members, chat, repositories, and the branches that several computers change (knows neither the board nor a model) |
| argus-mate | Your own agent in a workspace: when it may start, its limits, what it is told and what becomes of its answer (knows neither the team nor the board) |
| argus-bench | Benchmark runner, `argus ab`, and the AGENTS.md texts `argus init` writes |
| argus-cli | The `argus` binary, including `argus daemon`, `argus codex`, `argus update` and `argus migrate` |

`desktop/` is Argus.app, a separate Cargo workspace (GPUI, pinned to its own Rust version)
that talks to the daemon over HTTP only.

Development:

```bash
cargo build
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

`scripts/build-dmg.sh` makes `dist/Argus-<version>-arm64.dmg` (no Xcode needed). It is signed ad
hoc, so another Mac refuses it at first; a member of the Apple Developer Program can have it signed
and notarized: [Sign and notarize a release](docs/DESKTOP.md#sign-and-notarize-a-release).

Release: `scripts/release-macos.sh v<version>` builds the `.dmg`, the `argus` archive and
`SHA256SUMS`, and uploads them to an existing GitHub release. `--no-upload` only builds them;
`--upload-only` uploads the files of the last build as they are. Every build gives new
checksums, so use these two when a checksum is already written somewhere, and for a notarized image:
another build without the two variables of that section would replace it by one that is not.

More: `docs/PROXY.md` (the proxy in detail), `docs/ARCHITECTURE.md` (what each crate
promises), `docs/ONTOLOGY.md` (questions, derived facts and checked claims),
`docs/CONTEXT_GRAPH.md` (ideas for using fewer tokens at a fixed model and
reasoning level, not measured), `docs/PRIOR_ART.md` (what came from which project), `docs/PLAN.md` (the plan),
`docs/DESKTOP.md` (Argus.app), `docs/TEAM.md` (workspaces for a team and its agents),
`docs/ROADMAP.md` (phases 3 and 4: boards, AI-DLC, Codex skills, graph upgrades and the graph view),
`desktop/DESIGN.md` (the app's design and API contracts).

## License

MIT. See `LICENSE`.
