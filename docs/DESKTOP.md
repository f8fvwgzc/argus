# Argus.app: the desktop app

Argus.app is the native macOS app for Argus. It lives in the menu bar, shows what the
proxy is doing, and opens a window with everything the browser page at
`http://127.0.0.1:8787` has, plus a view of every Codex project on this Mac (sessions,
worktrees, branches and a review of uncommitted work), the running Codex sessions as they
work, an issue board for each project, and an agent that reviews code.

The app is a window onto the daemon. It never opens a database file and never edits launchd
or Codex files itself: numbers come from the daemon over HTTP on `127.0.0.1`, and start,
stop, connect and update go through the `argus` command (`argus daemon …`, `argus codex …`,
`argus update …`). Quitting the app does not stop the proxy.

Contents:

1. [Install](#1-install)
2. [The menu bar](#2-the-menu-bar)
3. [The main window](#3-the-main-window)
4. [Projects](#4-projects)
5. [Board](#5-board)
6. [Code review](#6-code-review)
7. [Settings](#7-settings) and [AI providers](#ai-providers)
8. [Updates](#8-updates)
9. [Troubleshooting](#9-troubleshooting)
10. [For developers](#10-for-developers)

---

## 1. Install

### From the download to the first issue

1. **Download** `Argus-<version>-arm64.dmg` from the
   [releases](https://github.com/f8fvwgzc/argus/releases), open it, drag Argus to Applications
   and eject the image.
2. **Open Argus.** macOS refuses the first start ("Apple could not verify…"), because Apple has not
   checked this app. Choose **Done**, go to System Settings → Privacy & Security, scroll down to the
   message about Argus, click **Open Anyway** and confirm. Older versions of macOS, and Macs that a
   company manages: see [Gatekeeper](#gatekeeper-says-the-app-cannot-be-opened).
3. **Set up Argus** opens by itself. Press **Install** in the first step and wait until it says
   "Installed". Press **Connect** in the second step when Codex's own requests should go through
   Argus too. The board and the reviews work without it. **Turn on** in the third step gives Codex a
   short version of what its commands print.
4. **Connect the AI.** Press **Open Settings** in the last step and open a row. Codex and Claude
   are ready when you are signed in to them on this Mac; OpenAI API and Anthropic API need a key.
   Press **Add a model**, choose one, and press **Make default** on the one that should do the
   work. More in [AI providers](#ai-providers).
5. **Write the first issue.** Press **Done** on the set-up page, open the Board (⌘4) and choose a
   project on the left. A folder Codex never worked in appears once you add it under Overview →
   Folders. Press **+** in Todo, type a title, Enter, and click the card. Write what should change,
   then ask about it, press **Make plan**, or press **Start work**. Work needs a git repository with
   at least one commit: it happens in a folder of its own, a git worktree, and your checkout stays as
   it is. **Show the changes** has the result, and committing it is up to you.

### From the disk image (recommended)

Requirements: macOS 13.3 or later on Apple silicon.

Open `Argus-<version>-arm64.dmg` of a release, drag Argus to Applications, eject the image and
open Argus from Applications. A release that is not notarized by Apple is refused the first time:
see [Gatekeeper](#gatekeeper-says-the-app-cannot-be-opened) below.

The app brings the `argus` command and shows **Set up Argus** when none is installed, an older
one, or another build of the same version. Each step has a button, and nothing is installed or
changed before you press it:

1. **Install the engine**: copies `argus` to `~/.local/bin`, starts it and has it start at login.
   An update leaves the start at login as you have it, pauses Codex's requests for a few seconds
   and stops the work on issues and the reviews that run at that moment. When the new one does not
   answer, the old one comes back.
2. **Connect Codex** (optional): shows the lines it writes into Codex's `config.toml`, and keeps
   a backup of the file. It is not offered when Codex is not installed. When `config.toml`
   already sends Codex to another address, such as a company gateway, the button reads **Replace
   and connect…** and asks first: the question says what is there now, that it is replaced, that
   disconnecting puts it back (or, for a value over several lines, that only the backup keeps
   it), and that a company address usually means the company routes Codex itself. Argus's own
   line for another port is not asked about: **Connect** points it at this port. When Codex uses
   another provider, or your company manages its settings (`/etc/codex`, or managed preferences
   from its device management), the step says so in plain words and offers no button: the line
   would have no effect. When the company's list of approved MCP servers leaves out
   `local_graph`, or allows it only at another address, the step says that Codex does not use the
   graph tools.
3. **Shorten what commands print** (optional): **Turn on** adds Argus's hook to Codex's
   `hooks.json`, so that Codex reads a short version of what its commands print
   ([what that is](../README.md#shorter-command-output-argus-codex-wrap-on)). Codex runs a new hook
   only after you trust it there, and the step says how; **Check again** looks whether you have.
   When your company allows only its own hooks, the step says so and has no button.
4. **Connect your AI** (optional): opens the AI providers in Settings.

**Not now** closes the page; **Argus > Set Up Argus…** in the menu bar opens it again. If it says
"Move Argus to Applications first", the app was started from the disk image or from Downloads.

### From the checkout

Requirements: macOS 13.3 or later, and what [the README](../README.md#2-install-on-macos) lists for
a build from source. The app needs the `argus` command at `~/.local/bin/argus` for start, stop,
Codex and updates; everything else works with any running daemon.

```bash
cd ~/argus
scripts/install-macos.sh --desktop                 # with your usual flags, e.g. --connect-codex --autostart
open ~/Applications/Argus.app
```

`--desktop` installs the Rust version the app pins (`desktop/rust-toolchain.toml`) with
rustup, makes a release build of `desktop/` (the first one takes a few minutes), and puts
the bundle at `~/Applications/Argus.app`. Running the installer again replaces it; if the
app is running, quit it from the menu bar and open it again.

### Build it yourself

```bash
cd desktop
scripts/bundle-macos.sh        # release build -> desktop/dist/Argus.app (ad-hoc signed)
../scripts/build-dmg.sh        # the disk image, with the argus command in the app -> dist/
```

### Start at login

The proxy starts at login when it was installed by the app or with `--autostart` (or Settings → Proxy →
"Start Argus when you log in"). The app itself is not a login item; to have the menu-bar icon
after every login, add Argus.app in System Settings → General → Login Items.

### Remove it

Quit it (menu bar → Quit Argus) and move `Argus.app` to the Trash. Its preferences are one
file, `~/.argus/desktop.json`. `scripts/install-macos.sh --uninstall` leaves the app where it
is and says so. The app does not remove the `argus` command: see
[Uninstall](../README.md#8-uninstall) in the README.

---

## 2. The menu bar

Argus shows an eye icon in the menu bar. It is a template image, so it follows the menu
bar's light or dark look. There is no Dock icon while only the menu-bar item is open.

**Left click** opens the panel under the icon (360 px wide):

- the proxy's state ("Proxy running · v0.1.0" or "Proxy not running") with Start or Stop;
- "Saved in today's sessions": the tokens Argus kept out of the sessions with a request today,
  less those it added to them. A session counts whole, with the days before today too. When Argus
  added more than it kept out, the label says "Added in today's sessions". Next to it, the sessions
  finished today;
- the five most recently active projects, each with its state dot; a click opens the main
  window on that project (projects load once the main window has been opened);
- **Open Argus**, an "Update <version>" row when a newer release exists, and a "…" menu with
  Settings and Quit.

The panel closes when you click elsewhere.

**Right click or Control-click** opens a plain menu instead: the status line, Start or Stop
proxy, Open Argus, Quit Argus. If you prefer the menu on a left click too, choose it in
Settings → Appearance ("Clicking the menu-bar icon opens"). The app also falls back to the menu
when it cannot tell where the icon is (for example while the menu bar is hidden).

**State dots** are the same in the sidebar and the panel:

| Dot | Meaning |
|---|---|
| accent, breathing | a Codex session of the project is working |
| warning colour | a session waits for you (an approval or an answer) |
| accent, solid | a session finished since you last opened the project |
| hollow ring | idle |

The proxy's own dot is green while it runs and red while it does not answer.

**Quitting.** Closing the main window (⌘W) keeps Argus in the menu bar and removes the Dock
icon. Quit from the panel's "…" menu, the right-click menu, or ⌘Q while the window is in
front. The proxy keeps running after the app quits: it is a separate process (a LaunchAgent
when it starts at login).

---

## 3. The main window

The window has three parts. The **sidebar** on the left lists what belongs to the section you
are in; the icons at its bottom (rest the pointer on one to see its name) switch the section
and with it the list: the pages of the Overview, your projects, the running sessions, the
boards, the reviews. The gear opens Settings in a window of its own. The **list** beside it has
the sessions or reviews of what you chose; a click on the chosen project shows everything
again. The **page** on the right is what you read. The app name is never drawn in the window.
The layout follows [Wake](https://github.com/iAmCorey/Wake); a dark version is in
Settings → Appearance.

Next to the traffic lights are three buttons: hide or show the sidebar, and `‹` `›`, which go
back to what you looked at before and forward again, down to the session, issue or review.
They stay there while the sidebar is hidden.

**Search** (⌘K) finds sessions, issues, reviews and projects by name. Its last tab, **Ask the
code**, answers questions about the code of one folder from the graph, without a model:

- Choose the folder at the right, type a question and press Return. While the field is empty, the
  questions that can be asked are listed; a click puts one in the field with the name selected, so
  you only type yours.
- The answer is one or two sentences and, under them, the places with file and line. Each group says
  **Certain** (read from the source), **Maybe** (matched by its name alone) or **Unknown** (the graph
  has no link; a place to look at, not a fact).
- A row with an arrow follows from several links: click it to see them in order. A click on a file
  shows it in the Finder.
- When a name fits several things, choose the one you mean. A question that fits none of the forms
  is not answered.

More: [ONTOLOGY.md](ONTOLOGY.md).

| Key | Action |
|---|---|
| ⌘1 … ⌘5 | Overview, Projects, Live, Board, Code review |
| ⌘K | search, and ask the code |
| ⌘[ and ⌘] | back and forward (also the side buttons of a mouse) |
| ⌘B | hide or show the sidebar |
| ⌘\ | hide or show the list |
| ⌃⌘F | full screen |
| ⌘R | refresh now (the app polls the status every 3 s anyway) |
| ⌘, | Settings |
| ⌘W | close the window (Argus stays in the menu bar) |
| ⌘Q | quit the app (the proxy keeps running) |

When the proxy does not answer, a line above the icons says "Argus is not running" with a
**Start** button (it runs `argus daemon start`). The numbers stay at the last answer until it
is back. Every action that changes something shows a short message under the page and refreshes the
numbers.

The pages under Overview are the browser page's tabs, with the same numbers, help texts
and actions, after a dashboard of the app's own:

| Page | What it shows and does |
|---|---|
| **Dashboard** | For the last 24 hours, 7 days or 30 days: tokens saved, cached input, input, output and requests. Under them, what the saved tokens come to in cost ("about 1.8% of cost in the last 30 days, calculated"): a calculation over 30 days, whatever range you chose, and not a measurement. As long as some conversations were recorded by an older version, the same line says how many of them do not count all templates for your requests, so that the real saving is smaller. Then a map of the last year day by day, tokens week by week and in the chosen range, the last 7 days against the 7 before, where the tokens went (cached input, fresh input, output, reasoning), your projects, the models, and what runs now. |
| **Sessions** | Sessions through the proxy, Codex's background requests, and the before-and-after table. A click on a row opens the session panel with every field and the request trace. **Import past Codex sessions** reads Codex's own session files. |
| **Savings** | The prompt-cache numbers. **Does Argus save?**: the setting **Share held out**, the answer in one sentence, what it rests on, and four measures per conversation with Argus and held out. **Tests**: ideas that may help, each with its switch and its answer so far: **Map after a compaction**, **Read several things in one step**, **Where the time goes**, **Tables that exist already** and **Code that exists already**. Measure counts and sends nothing; Test gives the idea to half of the cases, by a coin; all need "Add graph context" in Settings. An idea your Argus does not have yet has no row. Then the conversations whose cache broke, and "What if Codex compacted sooner?" (computed when you open it). How to read the answers: "Does Argus save?" in [PROXY.md](PROXY.md). |
| **Rules** | The twelve rules with their mode (`off`, `shadow`, `on`), what each removed and would remove, and its health. A rule the daemon moved to shadow by itself shows why, with a Re-enable button that asks first. |
| **Cache** | The fixed prefix of every request (instructions and tool groups, with the config entry that turns each off) and the tools Codex never called since the daemon started. |
| **Folders** | The folders in the graph with their state, Re-index and Remove; add a folder by path or with Browse; the graph folders on disk with their size, Delete for unlisted ones, and the automatic clean-up after N days. |
| **Replay** | Replays your past Codex sessions through every rule and shows what each rule would have removed, per command family. |
| **Prompts** | Prompts as Argus sent them, next to what you typed; a click shows both in full with copy buttons. With rewriting off in Settings, the page says so and still lists the rewrites made before. |

**Live** shows the Codex sessions that run, wait for you or just finished, in every project.
The selected one reads like a chat while it works: your request, Codex's messages, and the
commands and edits between them folded into one line that opens. It is read-only.

---

## 4. Projects

Projects needs a daemon of version 0.1.0 or later (with an older one the page says how to
update it). The daemon reads Codex's session files under `~/.codex` read-only and runs `git`
read-only (`GIT_OPTIONAL_LOCKS=0`); it never takes Codex's locks and never changes a
repository or its index.

**What a project is.** Sessions are grouped by git repository (all worktrees of one
repository are one project), else by folder. A folder that no longer exists stays listed,
dimmed, below the folders that exist (Codex `exec` runs in temporary folders end up there);
if it had a git remote it is joined to the project with the same remote. "All sessions" lists
the sessions of every project.

Selecting a project lists its sessions and shows its page: name, folder, remote, default
branch, graph size, last activity, and five tabs (Worktrees, Branches, Review, Tables, Flame
graph). The last two use the width of the list too; it comes back with the other tabs.

1. **Sessions**, in the list. The Codex sessions of the project, newest first: title, client
   (desktop, CLI, exec, IDE), branch, and the state or the day of the last update. The "…" menu
   of the list can add Codex's own background threads (titles, reviews, compaction). A click
   opens the session as a chat: your requests, Codex's messages, and between them the commands
   with exit codes and durations, patches with their files, tool and web calls. A running
   session is followed every second while it is open.
2. **Worktrees.** A map of the main checkout and every worktree branching off it, and one
   row per worktree: folder, lock, "● N changed" (uncommitted files), branch or detached
   HEAD, ahead and behind its upstream and the default branch, and the Codex session that
   owns it (Codex-managed worktrees). Actions: **Review its work**, **Reveal in Finder**,
   **Copy path**.
3. **Branches.** The commit graph of all local and remote branches (up to 300 commits) with
   ref pills, a "WIP" row for each worktree with uncommitted changes, and a chip on commits
   made by Codex; the chip opens the session that made it. A commit is linked to a session
   for certain when the session's own `git commit` printed it, and as a guess (marked so) when
   exactly one session of that worktree was active at the time.
4. **Review.** Pick a worktree: Argus compares it with the merge base of the default branch,
   including uncommitted work (read through a temporary index, never the agent's own). You
   get the commits, the changed files with +/− counts (generated files folded), and a diff per
   file. Tick files as viewed; a file that changes again shows as unviewed. The marks are kept
   in `~/.argus/desktop.json`.
5. **Tables.** The databases your project's files describe: migrations, schema files and classes
   that stand for tables. Argus does not open a database, so the real one can be different; a
   table or column that is not certain says so. The list shows each table with what it refers to
   and how many functions read and write it. A click opens one: columns with type and default,
   keys, where it was created and changed, its classes, and the code that uses it. **Diagram**
   draws the foreign keys, first one table with its neighbours, with **All** every table. A solid line
   is declared, a dashed one is guessed. Drag to move, scroll to zoom. A click on a file shows it in
   the Finder.
6. **Flame graph.** Where the time of a recorded run went. Argus starts no profiler: record a
   run with one of your language (the empty page has the commands for Node, Go, Rust, C, C++ and
   Python), then press **Import a file…**. Blue is the code of the project, grey is libraries
   and the system. A click on a call gives it the whole width, and the names over the graph lead back.
   Type a name to mark it. The list has the functions with the most own time and says
   whether one changed since the recording. One recording is one run: measure again after a
   change.

Paths, prompts and diffs stay on this Mac: they travel only between the daemon and the app on
`127.0.0.1`, and neither writes them to a log.

---

## 5. Board

One board per project, and "All projects" for a look at all of them. The columns are
**Contexts, Backlog, Todo, In progress, Hold, Canceled, Done**. Choose a project on the left,
press **+** in a column, type a title, Enter. Drag a card to move it.

**A context** is a named text: a requirement, a decision, a meeting transcript. It can belong
to a branch. Link it to an issue and the model reads it with that issue.

**An issue** opens as a page: what it is on the left, the conversation about it on the right.
It is one conversation, whichever model answers: Codex, Claude or a model over an API, as set
up under [AI providers](#ai-providers). A quiet line before each answer says which model it
was, how long it took, how many tokens it used and why it was chosen. Three buttons:

- **Ask** sends your question. The model reads the code and answers; it can change nothing.
- **Make plan** lets it write the issue's plan, also without changing anything. You can
  edit the plan.
- **Start work** lets it do the work; only Codex and Claude can. Argus first makes a git worktree for the issue, at
  `~/.argus/worktrees/<repository>/<number>-<title>` on a new branch
  `argus/<number>-<title>` from the default branch (or uses the branch or worktree you linked),
  and the model can write only there. Your own checkout stays as it is. Afterwards the button
  says **Continue work**.

The button under the message box shows the model: **Auto** follows your rules, and its tooltip
says for each button which model that is now and why. Choose another one and this issue keeps it.
You can change the model in the middle of a conversation: the next one knows what was said.

Before the model begins, the issue says what is prepared: "Reading the code" (only the first time,
for up to 15 seconds) and "Making the worktree". **Stop** works then too, and puts your message back
into the box of this issue. What you write and do not send stays with its issue while you look at others.

Argus never commits, merges or pushes for you. **Show the changes** opens the worktree in the
project's Review. Up to four runs go at once, one per issue; Stop ends one. Deleting an issue
leaves its worktree and its branch alone.

**To start over**, or when you removed the folder, open the "…" next to the worktree:

- **Use a new worktree**: the next work starts from the issue's branch in a new folder.
- **Use a new worktree and branch**: the next work starts from the default branch. Choose this one
  when the branch is gone as well.

Neither deletes the old folder or branch. Once an issue has no worktree, the "…" next to its branch
has **Use a new branch**.

**What every model knows.** Whichever model does the next step, it starts from the same brief: the
code that matters for the issue, from Argus's graph, the facts kept from earlier sessions, and what
was done before in the same files or contexts. What it did is remembered for the next one, whether
that is Codex, Claude or a model over an API. A finished code review is remembered the same way.

When nothing can run, the page says why and opens AI providers. Issues, contexts and
conversations are kept in the daemon's database in `~/.argus`.

---

## 6. Code review

An agent that reviews a change and then answers your questions about it. It is one agent,
written for Argus in Rust, and talks to the OpenAI or the Anthropic API with **your own API
key**.

**Set it up** in Settings → [AI providers](#ai-providers): add a key and a model. Reviews are
billed to that key, not to your ChatGPT or Claude plan. Settings → Code review has how many
tokens one review may use. Pull requests come through the GitHub CLI: run `gh auth login` once.

**Start a review** with "New review": pick the project, then a pull request, two branches, two
commits, or the work in a worktree. You can add a hint for the agent and choose another model
for this review.

**What it does.** It reads what the change claims, then the change itself, and follows it
through the code graph: callers, tests, endpoints, queues, tables, and the other indexed
projects that use them, so a monorepo and separate repositories both work. It looks for bugs,
regressions, broken contracts, security problems and missing or failing tests, and tries to
prove each finding wrong before it reports it. Argus checks the agent too: a finding must
quote the line it is about, and is refused when that line is not in the file. The end is a
verdict: approve, changes needed, revert, or more information needed, with where the change
stands: checks, merged, deployed.

It reads and never runs the change's code; test results come from the project's CI. Code of
the project it reads goes to the API address you set.

**Findings** open to the quoted line, the reason and a fix. **Accept** one, or **Dismiss…** it
with a reason: the agent remembers the reason for the next reviews of that project. Ask
anything in the box below.

**Names that are not there.** Argus looks up the files, lines and names a finding mentions, in the
version under review. One that is nowhere is named in a quiet line under the finding: "Not found in
this version". Under the verdict stands how many were checked, and under the list of all reviews how
many were not found in total. It is a hint for you: the agent is not told, and a finding may name
something because it is missing.

**Post…** shows the exact text first and posts it under your GitHub name only when
you press Post.

---

## 7. Settings

The gear, ⌘, and **Argus > Settings…** open them, at first on AI providers. A window that is already
open stays on its page.

| Group | What it has |
|---|---|
| **AI providers** | The connections, their models, and [which one does the work](#ai-providers). |
| **Proxy** | Running or not, version, address and process; Start, Restart, Stop (asks first); "Start Argus when you log in" (installs or removes the LaunchAgent `io.github.f8fvwgzc.argus.daemon`; turning it off asks first); the program, log file and the last 200 lines of the log. |
| **Codex** | Whether Codex sends its requests through Argus; Connect, or "Connect anyway" when `config.toml` points somewhere else (asks first, and Disconnect puts that address back when it fits in one line); Connect without a question when it is Argus's own line for another port; Disconnect (asks first); the config file, model address, graph tools and backup file; the exact lines Argus writes, with a copy button; and how to connect by hand. When Codex uses another provider or your company's settings decide where its requests go, it says "Not through Argus" with the reason and offers no Connect (only Disconnect, when Argus's line is there and does nothing). A company list of MCP servers without `local_graph`, or with it only at another address, is shown too. The switch "Shorten what commands print" is `argus codex wrap on` and `off`; under it are how many outputs were shortened and by how much, and what is left to do when Codex has not run the hook yet. Disconnect takes the hook out too. |
| **Code review** | Which model reviews now and why, the token limit of the [review agent](#6-code-review), and whether the GitHub CLI is signed in. |
| **Tokens** | The page's four switches (add graph context, rewrite each request you type with the prompt templates, shorten tool outputs, index a git repository the first time Codex works in it), the per-conversation pack budget, the way to the tests on the Savings page, and when the router may lower the reasoning effort (`router_apply`, off by default). |
| **Appearance** | System, Light or Dark (light is the default). Also the app's own settings: the daemon address (local addresses only, used from the next start), the path of the `argus` command if it is not at `~/.local/bin/argus`, and what a left click on the menu-bar icon opens (panel or menu). |
| **Updates** | Installed and latest version, Check now, Update now (asks first), the release page, and how an update would be installed. |

Proxy, Codex and Updates run the `argus` command. If it is missing or older than 0.1.0, these
groups say so and their buttons are disabled; everything else keeps working.

The app's own preferences are in `~/.argus/desktop.json` (`~/.lge/desktop.json` until the
data folder has moved from its name before 0.1.0; the move takes the file along).

### AI providers

Settings → **AI providers** has the models Argus can use and which one does the work.

**Connect one.** Open its row:

- **Codex** and **Claude** are the command-line tools on your Mac, with the sign-in you made in
  them. When nobody is signed in, the row has the command to run in Terminal. Argus never asks
  for your Claude account. "Use the OpenAI (or Anthropic) API key" runs them with the key
  instead, billed to it.
- **OpenAI API** and **Anthropic API** need a key. It is saved in `~/.argus/secrets.json`,
  readable only by you, and is shown nowhere again; `OPENAI_API_KEY` and `ANTHROPIC_API_KEY` in
  the daemon's environment work too. They can answer, plan and review code, but not change files.

Then add the models you want, each with its reasoning level. One model is the **default** of the
whole app and is marked so; **Make default** on another one changes it. It is the same choice as
"Default" further down the page. At first it is Codex as you set it up, and the first model you add
to Codex takes its place. "Check again" looks at a connection now; the switch turns it off.

**How the choice is made.** The model you choose in an issue or for a review always wins. Else
the most exact rule decides ("*Plans* in *repo-a* with *any context* and *any status* use
*Opus 5.5*"): a context counts more than a project, then the status, then the kind of work. Else
the default, and without one the first provider that is connected. What was passed over is said
where the work starts. The reasoning level of this work is always the one you chose.

The choices are in `~/.argus/providers.json`. When Argus cannot read that file or the saved keys, the
page says so at the top, with what holds now. A damaged `providers.json` is copied to
`providers.json.unreadable`; a damaged key file is left as it is until you repair or delete it.

---

## 8. Updates

The app runs `argus update check` 5 s after it starts and every 6 hours after that. When a
newer release exists, the window shows an arrow above the gear, and the panel "Update <version>". **Update now** in
Settings → Updates runs `argus update apply`:

- with a published release, it downloads the command-line archive, checks its SHA-256,
  installs the new `argus` (the old one stays as `argus.prev`), restarts the daemon and
  checks that the new version answers, and rolls back if it does not;
- without one, it builds the release tag in the checkout you installed from, and refuses
  when that checkout has local changes.

This updates the `argus` command and the daemon, and stops the work on issues and the reviews
that run at that moment. Argus.app itself is updated from the disk image of the new release:
quit Argus, drag the new one to Applications over the old one and open it. When it brings a newer
`argus`, it shows **Set up Argus**: press **Update**. From a checkout, run
`scripts/install-macos.sh --desktop` again.

---

## 9. Troubleshooting

### Gatekeeper says the app cannot be opened

The app of a disk image that is signed ad hoc and not notarized is blocked by macOS at the first
start ("Apple could not verify 'Argus' is free of malware" or "cannot be opened because the
developer cannot be verified"). Only do this for a disk image you downloaded from the project's
own release page.

- macOS 14 and earlier: Control-click (right-click) Argus.app in Finder, choose **Open**, then
  **Open** again in the dialog. macOS remembers the choice.
- macOS 15 and later: try to open it once, then go to System Settings → Privacy & Security,
  scroll to the message about Argus, click **Open Anyway** and confirm with the password you log in
  with. The button is there for about an hour after the try.
- On a Mac that your company manages, the button may be missing, or pressing it may be against the
  company's rules. Ask its IT to allow Argus; they can compare the file with the `SHA256SUMS` of the
  release.

An app you built on your own Mac (`--desktop` or `bundle-macos.sh`) is not quarantined and
opens directly. A company's Mac can have rules for programs that are built on it, too.

### Other problems

| Symptom | Cause and fix |
|---|---|
| No eye icon in the menu bar | The menu bar is full (on a Mac with a notch, icons past it are hidden). Quit an item or use a menu-bar manager. `open -a Argus` still opens the main window. |
| The panel opens in an odd place or not at all | Choose "menu" in Settings → Appearance ("Clicking the menu-bar icon opens"). Right-click always opens the menu. |
| "Argus is not running." and Start does nothing | The `argus` command was not found or failed: the message line says which. Choose Argus > Set Up Argus… in the menu bar (an app from the disk image), run `scripts/install-macos.sh`, or set the command's path in Settings → Appearance. `argus daemon status` in a terminal shows the same facts. |
| Settings says "The installed argus tool is too old" | `~/.local/bin/argus` (or `lge`) is from before 0.1.0, which has no `daemon`, `codex` or `update` commands. Install the current version: Argus > Set Up Argus… in the menu bar, or `scripts/install-macos.sh`. |
| "The Argus engine is older than this app" | The daemon that answers is older than the app, and a restart alone does not change that. With an app from the disk image, choose Argus > Set Up Argus… in the menu bar and press **Update** (or **Install again**). From a checkout, run `scripts/install-macos.sh` again. |
| Start work says "there is no folder …" or "… has no branch …" | The worktree or the branch of the issue was removed. Open the "…" next to it and choose a new one: see [Board](#5-board). |
| Projects is empty | The daemon found no Codex sessions. It reads `~/.codex`, or the folder in `ARGUS_CODEX_HOME` / `CODEX_HOME` of the daemon's environment. |
| The numbers are not those of the browser page | The app talks to another daemon: check the address in Settings → Appearance (`ARGUS_DAEMON` overrides it when set in the app's environment). |
| The app looks stuck on "Connecting…" | Nothing answers at the address. `argus daemon status` in a terminal says where Argus runs, or that it does not. |
| On a company network, Codex or a provider gets errors through Argus | Argus trusts the certificates in the macOS keychain and uses the Mac's secure web proxy (HTTPS) from System Settings → Network. When Argus starts, its log (`~/.argus/serve.log`) gets a line `argus: outbound: …` that says which certificates and which proxy it uses. An automatic proxy configuration (a PAC file) is not read. Argus reads the proxy setting when it starts: restart it (`argus daemon restart`) after you connect to or leave a VPN. More in the README, [On a company network](../README.md#on-a-company-network). |
| A provider says "Not installed on this Mac" | The daemon looks for `codex` and `claude` in its `PATH` and the usual install folders. Install the one you want, then press "Check again" in Settings → AI providers. |
| Tables is empty | No file Argus could read describes a table. A database that is set up by hand or in another repository is not seen. |
| A profile shows much "Library or system" and little of your code | It was recorded in another folder, or without names and lines. Record it in the project's folder; for Rust, C and C++ build with debug information. |
| Code review lists no pull requests | `gh` is missing or signed out, or the project has no GitHub remote: the page says which. `gh auth login`, then refresh. Branches, commits and worktrees work without it. |
| Set up Argus says "port 8787 is in use by another program" | Quit the program it names and press **Try again**. To keep both, give Argus another address in Settings → Appearance, start the app again and install: Argus then uses that port. |
| Set up Argus says "another install or update of Argus is running" | One was started in Settings or in a terminal. Wait until it is done, then press **Try again**. |
| Something else | Start the app from a terminal to see its log: `ARGUS_LOG=debug /Applications/Argus.app/Contents/MacOS/Argus` (`~/Applications` when you built it). The log has counts and timings only, never prompts or paths. To reset the app's preferences, quit it and delete `~/.argus/desktop.json`. |

---

## 10. For developers

The app's source is `desktop/`, its own Cargo workspace pinned to Rust 1.100.1, so GPUI's
crates never enter the root build. The design and the API contracts are in
[desktop/DESIGN.md](../desktop/DESIGN.md); build notes in
[desktop/README.md](../desktop/README.md).

```bash
cd desktop
cargo run                                          # talks to http://127.0.0.1:8787
HOME=$(mktemp -d) ARGUS_DAEMON=http://127.0.0.1:8890 target/debug/argus-desktop   # another daemon, fresh preferences
cargo test && cargo clippy --all-targets -- -D warnings
```

`ARGUS_DESKTOP_FIXTURES=1` (debug builds only) answers every Projects call from
`desktop/fixtures/projects/*.json`, so the project views can be worked on without a daemon
that has the endpoints; release builds ignore it. `ARGUS_DESKTOP_SELFTEST=projects` opens the
most recent project and walks through its views, logging one line per view.

### Sign and notarize a release

A Mac opens a downloaded app without a detour only when Apple has checked ("notarized") it. Only a
member of the Apple Developer Program can have that done, and three steps are theirs alone. Do them
on the Mac that builds the releases: the certificate and the sign-in stay in its keychain.

1. Join the [Apple Developer Program](https://developer.apple.com/programs/enroll/) (99 USD a year).
   The signature names the account, and everyone who has the app can read it there: the legal name
   of a person, or the name of an organization, which has to be a legal entity with a D-U-N-S
   number.
2. Make a **Developer ID Application** certificate. In an organization its Account Holder does this.
   - In Xcode: Settings → Apple Accounts (Accounts in older versions), add the account, choose the
     team, then **Manage Certificates** → **+** → **Developer ID Application**.
   - Or on the [developer site](https://developer.apple.com/help/account/certificates/create-developer-id-certificates/):
     choose **G2 Sub-CA** if it asks who shall issue it, and open the downloaded file, so that it
     goes into the keychain.

   `security find-identity -v -p codesigning` must list it then. The ten characters in brackets after
   the name are the team ID. If it is not in the list, Apple's own certificate that issued it may be
   missing, which Xcode brings along: install "Developer ID - G2" from
   [Apple's page](https://www.apple.com/certificateauthority/). Keep a backup of the certificate and
   its key: Keychain Access exports both as one `.p12` file with a password.
3. Save a sign-in for Apple's notary service in the keychain:

   ```bash
   xcrun notarytool store-credentials argus
   ```

   It asks for an API key first, which is another way to sign in: press Return. Then it asks for the
   email address of the account, for an
   [app-specific password](https://support.apple.com/en-us/102654), which is not the password of the
   account, and for the team ID.

Every release is then built like this:

```bash
ARGUS_SIGN_IDENTITY="Developer ID Application" ARGUS_NOTARY_PROFILE=argus \
  scripts/release-macos.sh v<version> --no-upload
```

It looks at the certificate and the sign-in before the long build, signs the engine, the app and the
image, sends the app and then the image to Apple, attaches the ticket that Apple gives for each, and
ends with an error if macOS would still refuse either. The first time, macOS asks whether `codesign`
may use the key: type the password you log in to this Mac with and choose **Always Allow**.

Apple usually answers within minutes, but it can take a day or two over the first files of an
account. After an hour without an answer the script ends and says so. The same line with `--resume`
then goes on from there, also after a broken connection or Control-C.

The files are then in `target/release-files/v<version>/`. Upload exactly these to the release on
GitHub, which must exist:

```bash
scripts/release-macos.sh v<version> --upload-only
```

Without `--upload-only` it would build again, and without the two variables the new image would be
one that other Macs refuse.

A certificate that has run out does not stop the apps it signed, but the next release needs a new
one. A certificate that Apple revokes does stop them.
