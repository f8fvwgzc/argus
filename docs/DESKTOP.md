# Argus.app: the desktop app

Argus.app is the native macOS app for Argus. It lives in the menu bar, shows what the
proxy is doing, and opens a window with chats to develop with Codex, everything the browser
page at `http://127.0.0.1:8787` has, a view of every Codex project on this Mac (sessions,
worktrees, branches and a review of uncommitted work), the running Codex sessions as they
work, an issue board for each project, and an agent that reviews code.

The app is a window onto the daemon. It never opens a database file and never edits launchd
or Codex files itself: numbers come from the daemon over HTTP on `127.0.0.1`, and start,
stop, connect and update go through the `argus` command (`argus daemon …`, `argus codex …`,
`argus update …`). Quitting the app stops neither the proxy nor a chat that is at work.

Contents:

1. [Install](#1-install)
2. [The menu bar](#2-the-menu-bar)
3. [The main window](#3-the-main-window)
4. [Chat](#chat)
5. [Projects](#5-projects) and [Repository](#repository)
6. [Board](#6-board)
7. [Code review](#7-code-review)
8. [Settings](#8-settings) and [AI providers](#ai-providers)
9. [Updates](#9-updates)
10. [Troubleshooting](#10-troubleshooting)
11. [For developers](#11-for-developers)

---

## 1. Install

### From the download to the first chat

1. **Download** `Argus-<version>-arm64.dmg` from the
   [releases](https://github.com/f8fvwgzc/argus/releases), open it, drag Argus to Applications
   and eject the image.
2. **Open Argus.** macOS refuses the first start ("Apple could not verify…"), because Apple has not
   checked this app. Choose **Done**, go to System Settings → Privacy & Security, scroll down to the
   message about Argus, click **Open Anyway** and confirm. Older versions of macOS, and Macs that a
   company manages: see [Gatekeeper](#gatekeeper-says-the-app-cannot-be-opened).
3. **Set up Argus** opens by itself. Press **Install** in the first step and wait until it says
   "Installed". Press **Connect** in the second step when Codex in a terminal and in other apps
   should go through Argus too. The chats, the board and the reviews work without it. **Turn on** in
   the third step gives Codex a short version of what its commands print.
4. **Connect the AI.** Press **Open Settings** in the last step and open a row. Codex and Claude
   are ready when you are signed in to them on this Mac; OpenAI API and Anthropic API need a key.
   Press **Add a model**, choose one, and press **Make default** on the one that should do the
   work. More in [AI providers](#ai-providers).
5. **Start the first chat.** Press **Done** on the set-up page, then ⌘N. Choose the project or a
   folder, write what Codex should do and press ⌘Return. It needs the Codex command-line tool,
   signed in. More in [Chat](#chat).
6. **Or write an issue**, for work that you want to discuss and plan first, also with another model.
   Open Projects (⌘1) and choose a project in the sidebar. A folder Codex never worked in becomes a
   project with **New project** there. Press **New issue**, type a title, press Return, and click the
   card. Write what should change, then ask about it, press **Make plan**, or press **Start**. Work
   needs a git repository with at least one commit: it happens in a folder of its own, a git
   worktree, and your checkout stays as it is. **Changes** in the issue's panel has the result; you
   commit and push it there, or in a terminal. More in [Board](#6-board).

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
   and stops the chats, the work on issues and the reviews that run at that moment. When the new one
   does not answer, the old one comes back.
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
- a chat that waits for your answer, when there is one (chats load once you have opened the chats); a
  click opens it;
- the five most recently active projects, or three under a chat that waits, each with its state
  dot; a click opens the main window on the sessions of that project (projects load once the main
  window has been opened);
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
| warning colour | a session or a chat waits for you (an approval or an answer) |
| accent, solid | a session finished since you last opened the project |
| hollow ring | idle |

The proxy's own dot is green while it runs and red while it does not answer.

**Quitting.** Closing the main window (⌘W) keeps Argus in the menu bar and removes the Dock
icon. Quit from the panel's "…" menu, the right-click menu, or ⌘Q while the window is in
front. The proxy keeps running after the app quits: it is a separate process (a LaunchAgent
when it starts at login).

---

## 3. The main window

Everything is in one window. It has four parts, from the left:

- The **rail**: a narrow strip of icons. Rest the pointer on one to see its name and its key. From
  the top **Projects** (⌘1), **Repository** (⌘2) and **Dashboard** (⌘3); at the foot a button for
  light and dark, **Search** (⌘K), **Settings** (⌘,) and a dot for the engine.
- The **sidebar**: what the chosen icon has. ⌘B hides it; the rail stays.
- The **list**: the chats, sessions or reviews to choose from. It is there under Projects, for
  Conversations and for Reviews. ⌘\ hides it. In a window narrower than 1,200 points it makes room
  for what you opened, and ⌘\ brings it back.
- The **content**: what you read. The top of a page such as the board says where you are, for
  example "Projects / Board". The app name is never drawn in the window.

| Icon | The sidebar has | What it is for |
|---|---|---|
| **Projects** | Board, Conversations, Reviews; the services of the project, when it has any; your projects; **New project** | The work in one project, or in all of them: its issues, its chats and sessions, its code reviews. See [Projects](#5-projects), [Board](#6-board), [Chat](#chat), [Code review](#7-code-review). |
| **Repository** | Worktrees, Branches, Changes, Tables, Flame graph; your projects | The git repository of the same project. See [Repository](#repository). |
| **Dashboard** | Dashboard; Sessions, Prompts; Savings, Rules, Replay, Cache; Folders | What the proxy does: the pages of the browser page, in the table further down. |
| **Settings** | AI providers, Code review; Board; Proxy, Codex, Tokens; Appearance, Updates | [Settings](#8-settings). It is a place in this window, so `‹` leads back to where you were. |

The project you choose in the sidebar is the same one under Projects and under Repository. Under
Projects, **All projects** shows the work of all of them together. The app opens on the icon, the
project and the part you left, and on the board of all projects when nothing is remembered. It never
opens on Settings.

**Where things went in 0.6.0**

| In 0.5.5 | Now |
|---|---|
| Overview (⌘1) | Dashboard (⌘3) |
| Chat (⌘2) | Projects → Conversations → **Chats** |
| Projects (⌘3): the sessions of a project | Projects → Conversations → **Sessions** |
| Projects: the tabs Worktrees, Branches, Review, Tables, Flame graph | Repository (⌘2). Review is called **Changes** |
| Live (⌘4) | Projects → Conversations → **Live** |
| Board (⌘5) | Projects → **Board** |
| Code review (⌘6) | Projects → **Reviews** |
| Settings, in a window of its own | Settings, in the main window (⌘, or the gear in the rail) |

**The dots in the rail.** The dot on the Projects icon says that something works there: a session, an
issue, a review or a chat. It is amber when a chat waits for your answer, and the tooltip then says how
many chats wait and work. The dot at the foot is the engine: green while Argus runs, amber while it
connects or while it is being started or stopped, red when it does not answer or its settings cannot be
read. A click on it opens the page of Settings that puts it right.

Next to the traffic lights are three buttons: hide or show the sidebar, and `‹` `›`, which go
back to what you looked at before and forward again, down to the chat, session, issue or review
and the page of Settings. They stay there while the sidebar is hidden.

**Light and dark.** The moon in the rail switches the window to dark, and the sun switches it back
to light. The click is saved, and Settings → Appearance shows it. To follow macOS again, choose
System there.

**Search** (⌘K) finds sessions, issues, reviews and projects by name. Its last tab, **Ask the
code**, answers questions about the code of one folder from the graph, without a model:

- Choose the folder at the right, type a question and press Return. While the field is empty, the
  questions that can be asked are listed; a click puts one in the field with the name selected, so
  you only type yours.
- The answer is one or two sentences and, under them, the places with file and line. Each group says
  **Certain** (read from the source), **Maybe** (a guess, most often matched by its name alone; hold
  the pointer over the word to read why) or **Unknown** (the graph has no link; a place to look at,
  not a fact).
- A row with an arrow follows from several links: click it to see them in order. A click on a file
  shows it in the Finder.
- When a name fits several things, choose the one you mean. A question that fits none of the forms
  is not answered.

More: [ONTOLOGY.md](ONTOLOGY.md).

| Key | Action |
|---|---|
| ⌘1, ⌘2, ⌘3 | Projects, Repository, Dashboard |
| ⌘, | Settings |
| ⌘N | start a chat |
| ⌘K | search, and ask the code |
| ⌘[ and ⌘] | back and forward (also the side buttons of a mouse) |
| ⌘B | hide or show the sidebar |
| ⌘\ | hide or show the list |
| ⌃⌘F | full screen |
| ⌘R | refresh now (the app polls the status every 3 s anyway) |
| ⌘W | close the window (Argus stays in the menu bar) |
| ⌘Q | quit the app (the proxy keeps running) |

When the proxy does not answer, a line at the foot of the sidebar says "Argus is not running" with a
**Start** button (it runs `argus daemon start`), and the engine's dot in the rail is red. The numbers stay at the last answer until it
is back. Every action that changes something shows a short message under the page and refreshes the
numbers.

The pages under **Dashboard** are the browser page's tabs, with the same numbers, help texts
and actions, after a dashboard of the app's own. The sidebar groups them: Dashboard; Activity
(Sessions, Prompts); Savings (Savings, Rules, Replay, Cache); Graph (Folders).

| Page | What it shows and does |
|---|---|
| **Dashboard** | For the last 24 hours, 7 days or 30 days: tokens saved, cached input, input, output and requests. Under them, what the saved tokens come to in cost ("about 1.8% of cost in the last 30 days, calculated"): a calculation over 30 days, whatever range you chose, and not a measurement. As long as some conversations were recorded by an older version, the same line says how many of them do not count all templates for your requests, so that the real saving is smaller. Then a map of the last year day by day, tokens week by week and in the chosen range, the last 7 days against the 7 before, where the tokens went (cached input, fresh input, output, thinking), your projects, the models, and what runs now. |
| **Sessions** | Sessions through the proxy, Codex's background requests, and the before-and-after table. Under the output stands how much of it was thinking. A click on a row opens the session panel with every field and the request trace. When OpenAI did not give the model all of its earlier thinking back, the panel says how often and why; the model then has to think again about what is missing. **Import past Codex sessions** reads Codex's own session files. |
| **Savings** | The prompt-cache numbers. **Does Argus save?**: the setting **Share held out**, the answer in one sentence, what it rests on, and five measures per conversation with Argus and held out: cost, requests and thinking for each message you type, cost and tool output for each request. **Tests**: ideas that may help, each with its switch and its answer so far: **Map after a compaction**, **Read several things in one step**, **Focus line**, **Where the time goes**, **Tables that exist already** and **Code that exists already**. Measure counts and sends nothing; Test gives the idea to half of the cases, by a coin; all need "Add graph context" in Settings, and the two lines, which ask Codex to read several things in one step and to go by what its tools have shown, also "Rewrite each request you type". An idea your Argus does not have yet has no row. **Thinking**: the tokens Codex used to think in the last 30 days, for each message you typed, and their share of the output and of the cost (that one is calculated). Then the conversations whose cache broke, and "What if Codex compacted sooner?" (computed when you open it). How to read the answers: "Does Argus save?" in [PROXY.md](PROXY.md). |
| **Rules** | The fourteen shortening rules by name (rest the pointer on one to read what it does), with their mode (`off`, `shadow`, `on`), what each removed and would remove, and its health. A rule the daemon moved to shadow by itself shows why, with a Re-enable button that asks first. |
| **Cache** | The fixed prefix of every request (instructions and tool groups, with the config entry that turns each off) and the tools Codex never called since the daemon started. |
| **Folders** | The folders in the graph with their state, Re-index and Remove; add a folder by path or with Browse; the graph folders on disk with their size, Delete for unlisted ones, and the automatic clean-up after N days. |
| **Replay** | Replays your past Codex sessions through every rule and shows what each rule would have removed, per command family. |
| **Prompts** | Prompts as Argus sent them, next to what you typed; a click shows both in full with copy buttons. With rewriting off in Settings, the page says so and still lists the rewrites made before. |

---

<a id="chat"></a>

## 4. Chat

The chats are under **Projects → Conversations**: choose **Chats** in the control over the list. With
a project chosen the list has its chats, with **All projects** all of them. Conversations opens on
Sessions until you have opened Chats once, because the list of chats starts Codex.

Develop with Codex without leaving Argus. The Codex command-line tool does the work, with your
sign-in and your settings: its MCP servers, its skills and your `AGENTS.md` count here as in a
terminal, and it has the variables that a new terminal has. Codex's own app is not needed for it.

It needs the engine of Argus 0.5.0 or later (with an older one the page says how to update it) and
Codex 0.160.0 or later (`npm install -g @openai/codex`), signed in with `codex login`. When you sign in
there with another account, the next message uses it, as soon as nothing runs in your chats. A chat goes
through Argus also when you have not connected Codex, so shorter outputs, places from the code graph
and the limit under [Codex compacts at](#codex-compacts-at) work in it too. Only when Codex's settings
name another address, such as a company gateway, does it keep that one. The page then says that Argus
cannot help.

**Begin one** with ⌘N, from any place, or with **+** over the list of chats. You can do it without the mouse: Tab goes to the next part, and
the arrow keys choose in it.

- **Ask Codex in** is where it works: a project, or any other folder. In your home folder itself a new
  chat may only read. One that you began there in a terminal keeps the rights it has, and you can give
  it fewer.
- Write what you want. Pictures can be pasted, dropped or chosen (PNG, JPEG, GIF, WebP). Here Return adds
  a line and ⌘Return starts the chat. In an open chat Return sends your message and ⇧Return adds a line.
- **Where it works**: in the folder, or in a new git worktree, where other work in the folder goes on
  undisturbed. The worktree is made at `~/.argus/worktrees/<repository>/chat-<first words>`, on a new
  branch `argus/chat-<first words>` that starts from the branch you choose.
- **What it may do**: **Read only** (it changes nothing and never asks), **Ask before changes** (what
  you allowed for always runs without asking), **Work in the folder**, or **As set in Codex**, which
  is what Codex does in a terminal with its own settings. With **Work in the folder** Codex changes
  files there and runs commands in its sandbox: they can read all files, and write only in the folder
  and in the temporary folders. It asks before anything that needs more. This is chosen at first,
  unless Codex's own settings name a sandbox, approvals or a permission profile: then it is the choice
  that fits those, which can be full access without a question. Argus has no switch for full access:
  who wants that sets it in Codex. When the rules of your company allow less than you picked, the chat
  says what it has instead. What you chose stands once more over **Start**.
- The model and its reasoning level are the ones set in Codex, unless you choose others. They stay
  until you change them, which you can do between two messages. Codex then reads the chat again once
  without the prompt cache, which costs more the longer the chat is.
- You can also change what it may do between two messages, for its agents too. A command that the
  chat or an agent left running can end with that. Fewer rights also take back what you allowed for the
  rest of the chat. When the chat has agents, or you allowed something so, Codex opens it anew: its MCP
  servers and your own hooks for the start of a session run again, and an agent forgets what Codex told
  it to do later.

**While Codex works** you can read along: its answers, and between them the commands, searches and
edits folded into one line that opens. An edit shows its lines, and a plan shows how far it got. A link
in an answer opens a web page in your browser and shows a file in the Finder; it never opens a file or
another app. A message you send now goes into the work under way: Codex reads it after the step it is
at, and a line under it says so until then. What Codex may do stays the same until the work is done. **Stop** ends that work; what is already changed stays. A command that
goes on after the answer, such as a server that Codex or one of its agents started, is named over the
message box with a **Stop** of its own. A chat goes on while you look at something else, and also when you close the
window or quit the app. What you typed and did not send waits in its chat until you quit the app, with
its pictures and what you chose for it.

**When Codex asks for something**, a card over the message box shows the whole command, or the files
it wants to change. A long one scrolls: a line over the answers then says how much more there is, for
example "4 more lines", and a click on it shows the next part. You can say yes, yes for the rest of the
chat, yes always for commands that begin the same way (the button shows the rule, and Codex keeps it
among its own), no, or no and stop. A command that you allow for always then runs in every chat, and in
a terminal, without a question and outside the sandbox. In a chat with **Read only** it stays in the
sandbox, unless your company names the permission profiles that Codex can use. A tool that you allowed
for always is refused in every chat with **Read only**, unless its server says that it only reads, or
that it only adds something and reaches nothing outside.

Codex can also ask you something, with answers to choose from (Tab and the arrow keys do it too) or a
field to type in. Nothing counts as a yes by accident: it takes a click, or the number of the answer
while the card has the focus. While there is more to read, the number of a yes shows it first. Return
sends only an answer that you typed. An answer you began stays in the card until you send it, also when
you read another chat or close the window. A chat that waits for you is marked in the list, on the
Projects icon of the rail and in the menu-bar panel.

Codex can give parts of the work to agents. What an agent asks comes up in the same card, which says
which agent it is. The chat is at work until the last one is done, and **Stop** ends them too.

**Under the title** are the model, the tokens with the share of thinking, and how full the chat is:
at the second number in "82K of 150K" Codex summarizes the conversation and goes on from the summary.
Then the folder, and what Argus did for this chat. **3 files changed** opens the changes of the
worktree that the folder is in, under Repository → [Changes](#repository), where you commit, push and open
a pull request. When that worktree is gone, Changes says so and does not show another one.

**Go on another day.** The list has the chats that wait for you, those at work, and then all others by
day, also the ones you began with Codex in a terminal or an editor. The search over it finds a chat by
its name and by what you or Codex said in it; one or two letters are looked for in the names only. Open one and write. Only one Codex
at a time can have a chat open. When it is another one, the page says so and offers to go on in a copy.
The "…" menu of a chat can rename and archive it (the list's own menu shows the archive), show its folder
and copy its id, and has:

- **Go on in a copy**: a second chat that starts with everything said so far. What you typed and did
  not send goes along.
- **Continue in Terminal**: Argus lets go of the chat and copies the command that opens it there,
  `codex resume <id>`. For a chat with **Read only** it is `codex resume <id> --sandbox read-only`, so
  that it stays that way. Argus also lets go by itself after ten quiet minutes, unless a command of the
  chat still runs, or one of its agents answered too late for the last turn: Codex reads that while it
  works on your next message, and Argus waits an hour for it. For a chat that another Codex has
  open, the entry only copies the command. A newer Codex (seen in 0.180.0) does not open a chat with **Read only** from its own
  list of sessions or with `codex resume <id>` alone. It says "Could not load saved permission profile
  `argus-read-only`", because the profile that Argus gave the chat is not in your Codex settings. The
  command that Argus copies opens it.
- **Compact now**: Codex summarizes the conversation before it has to.

An update or a restart of Argus stops a chat that is at work. Write to it, and it goes on.

**Good to know**

- The app adds nothing to what you write. What Argus shortens and adds is the same as in every other
  conversation that goes through it: [PROXY.md](PROXY.md#what-it-changes-in-a-request).
- Only you can say yes. A command that Codex runs in its sandbox can reach Argus when you gave it the
  network. Argus then refuses it everything that you do in a chat, on the Board, in a code review and
  with the git buttons. Only with **As set in Codex** can a model of Codex answer for you, when
  Codex's settings say so (`approvals_reviewer`). A line in the chat then says what it allowed or
  refused.
- A project can bring its own settings for Codex, in a folder `.codex`: programs that start with each
  chat, commands that run without a question, another sandbox. They count when you trust the project.
  When you have not decided about it yet, a chat that may change files does not start at once. The page
  says what these settings do, and you choose: **Start without them**, or **Trust this folder and
  start**, which lets them count in Codex itself as well. Until you decide, **Read only** and **Ask
  before changes** leave them out.
- A chat in a project that is new to Codex does not make Codex trust it. That stays your decision, here
  or in a terminal. One exception: where the rules of your company leave Codex no way to begin with
  reading, it trusts a project that brings no such settings as soon as you start a chat there.
- Codex runs Argus's hook, which shortens what its commands print, only after you trust it. Until then
  the page says how. When a hook of your own does not let a message or a command through, the chat says so
  in the hook's words.
- What the model thought is in a chat only when Codex's settings ask for a summary of it, with
  `model_reasoning_summary = "auto"` at the top of `~/.codex/config.toml`. Codex's terminal app asks for
  one by itself (seen in 0.180.0); Argus does not, because OpenAI does not say what that costs.
- Update Codex when no chat and no issue is at work: Codex can fail to run a command when its program is
  replaced under it. Argus takes the new version as soon as nothing runs any more, and says so until then.
- A command that the sandbox refuses at once is not in the chat, because Codex does not report it.
- What you type is a message, also when it starts with a slash. **Compact now** is in the "…" menu.
- Chats use Codex's app server, which OpenAI still calls experimental. They were tested with Codex
  0.160.0 and 0.180.0 and a stand-in for the model. A newer Codex can change something there before Argus knows
  it. Codex in a terminal works through Argus either way.

**What Codex's own app has and Argus does not**, by OpenAI's documentation of December 2026:

- a built-in browser, where you comment on a page and Codex checks its own work, and the control of
  other apps and of your own browser (Computer Use);
- scheduled tasks, cloud tasks, and control from a phone;
- moving a chat from its worktree to your checkout, and setup scripts for new worktrees;
- comments on the lines of a diff, and staging or reverting single parts of it;
- a terminal in the window, voice, a small window that stays on top, and previews of files such as PDFs;
- notifications of macOS when a chat waits or is done, commands with a slash such as `/review`, and
  menus that find files (`@`) and skills (`$`) while you type.

You can use both: they read the same Codex settings.

---

## 5. Projects

A project is a folder with code. Argus lists the folders Codex worked in by itself, and you can make
a project of any other folder. The **Projects** icon (⌘1) has the work in a project: its
[board](#6-board), its conversations and its [code reviews](#7-code-review). The **Repository** icon
(⌘2) has the git side of the same project.

Projects needs a daemon of version 0.1.0 or later (with an older one the page says how to
update it); making a project, its name and its services need 0.6.0. Looking at a project changes
nothing: the daemon reads Codex's session files under `~/.codex` and never takes Codex's locks, and it
runs `git` without touching the repository or its index (`GIT_OPTIONAL_LOCKS=0`). Only **Commit**,
**Push** and **Create pull request** under Repository → Changes do something, each when you click it.

**What a project is.** Sessions are grouped by git repository (all worktrees of one
repository are one project), else by folder. A folder that no longer exists stays listed under
**Deleted folders**, a group at the end of the sidebar that is folded until you open it (Codex `exec`
runs in temporary folders end up there); if it had a git remote it is joined to the project with the
same remote.

**The sidebar under Projects.** At the top is the name of the chosen project, or "All projects". Then:

- **Board**, with the number of open issues;
- **Conversations**, with "2 live" when sessions run or wait;
- **Reviews**, with their number;
- **Services**, when the chosen project has any;
- **Projects**: "All projects", then every project with the number of its sessions and a dot while one
  runs or waits. A click chooses the project and stays on the page you are on;
- **New project**.

### Make a project

Press **New project** in the sidebar. Type the folder, or press **Choose** and pick it; a name is
optional. Then press **Make project**. Its board opens.

- A git repository is one project, also with many services.
- A folder inside a repository gives the project of that repository, and a message says so.
- A plain folder becomes a project of its own. It has a board, chats and sessions; Worktrees, Branches
  and Changes say "Not a git repository", and work on an issue needs a git repository.
- Argus writes nothing into the folder, and making a project indexes nothing.

When the engine refuses a folder or a name, its words stand under the field and what you typed stays.

The **…** beside the project's name has:

- **Rename**: another name in Argus. The folder keeps its name. An empty name brings the found one back.
- **Services**: see below.
- **Remove from Argus**, for a project you made. It asks once. The folder, its issues and its chats
  stay. A project that Codex worked in, or that Argus has a graph of, stays listed under its found name.

### Services of a monorepo

A service is a folder inside the project, such as `apps/api`. Argus looks for them by itself: in the
workspace files at the root (`package.json`, `pnpm-workspace.yaml`, `go.work`, `Cargo.toml`), and else
in the folders one and two levels down that hold a manifest such as `package.json`, `go.mod` or
`pyproject.toml`. It lists at most 60. Fewer than two found means none: a plain project.

**Services** in the project's menu shows the list. You can change a name, take a service off the list,
add a folder by its path, or press **Find again**, which looks through the folder and forgets your
list. **Save** keeps it.

A project with services has a group **Services** in the sidebar and a menu **Service** on its board.
Choose one, and the board, the sessions and the live sessions show what belongs to it; the lists then
say "Only sessions of api" with **Show all**. Click the service again, or **All services**, to see
everything. Chats have no service.

An issue can be about one service: set it on the issue. The model is then told which folder of the
project the issue is about, when it plans and when it works. The work still starts at the top folder of
the issue's worktree.

### Conversations

Three kinds, chosen in the control over the list: **Chats** ([section 4](#chat)), **Sessions** and
**Live**.

- **Sessions.** The Codex sessions of the project, or of all projects, newest first and by day: title,
  where it was started (Argus, the Codex app, a terminal, `codex exec`, an editor: rest the pointer on
  the icon), branch, and the state or the day of the last update. The "…" menu of the list can add
  Codex's own background threads (titles, reviews, compaction) and side chats (`/side`). A click opens
  the session to read: your requests, Codex's messages, and between them the commands with exit codes
  and durations, patches with their files, tool and web calls. When you edited an earlier message, what
  was said before that stays, and a line says where Codex went on. A running session is followed every
  second while it is open. To write in one, open it under Chats; a chat of Argus has **Open in Chat**
  in its "…" menu.
- **Live.** The Codex sessions that run, wait for you or just finished, of the chosen project or of
  all. The menu in the head of the
  list picks which of them are listed: all, those that run, those that wait for you, those that just
  finished. The selected one reads like a chat while it works: your request, Codex's messages, and the
  commands and edits between them folded into one line that opens. It is read-only. When it is a chat
  of Argus, **Open in Chat** in its "…" menu leads to where you can answer Codex and go on.

<a id="repository"></a>

### Repository

The **Repository** icon (⌘2) shows the repository of the chosen project: its name, its folder and its
remote, over one of five views that the sidebar picks.

1. **Worktrees.** A map of the main checkout and every worktree branching off it, and one
   row per worktree: folder, lock, "● N changed" (uncommitted files), branch or detached
   HEAD, ahead and behind its upstream and the default branch, and the Codex session that
   owns it (Codex-managed worktrees). Actions: **Show its changes**, **Reveal in Finder**,
   **Copy path**.
2. **Branches.** The commit graph of all local and remote branches (up to 300 commits) with
   ref pills, a "WIP" row for each worktree with uncommitted changes, and a chip on commits
   made by Codex; the chip opens the session that made it. A commit is linked to a session
   for certain when the session's own `git commit` printed it, and as a guess when exactly one
   session of that worktree was active at the time. Then the chip's tooltip says "Perhaps".
3. **Changes** (called Review before 0.6.0). Pick a worktree: Argus compares it with the merge base
   of the default branch, including uncommitted work (read through a temporary index, never the
   agent's own). You get the commits, the changed files with +/− counts (generated files folded),
   and a diff per file. Tick files as viewed; a file that changes again shows as unviewed. The marks
   are kept in `~/.argus/desktop.json`.

   At the end of the card are **Commit**, **Push** and **Create pull request**, each as long as there is
   something to do for it. A click opens a sheet with the folder, the branch (it says so when that is
   the default branch), what git will do, and what stays out. Only the button of the sheet does it.

   - **Commit** takes all changed and new files of the worktree and commits them as in a terminal,
     with your name, your hooks and your signing. The message is filled in with the title of the issue
     or the chat that worked there; change it as you like.
   - **Push** sends the commits to the branch of the same name on the remote, and never forces it.
   - **Create pull request** uses GitHub's `gh` command (`brew install gh`, then `gh auth login`), and
     pushes first when that is needed. It can be a draft. Once the branch has a pull request, the card
     links to it. To know that, Argus asks GitHub through `gh` while the page is shown.

   When git or `gh` refuses, the sheet shows its words. What you wrote is there again until the step is
   done, also after you closed the sheet or the window, but not after you quit the app. While a chat or a
   run of the Board works in the folder, the button waits. Argus never merges.
4. **Tables.** The databases your project's files describe: migrations, schema files and classes
   that stand for tables. Argus does not open a database, so the real one can be different; a
   table or column that is not certain says so. The list shows each table with what it refers to
   and how many functions read and write it. A click opens one: columns with type and default,
   keys, where it was created and changed, its classes, and the code that uses it. **Diagram**
   draws the foreign keys, first one table with its neighbours, with **All** every table. A solid line
   is declared, a dashed one is guessed. Drag to move, scroll to zoom. A click on a file shows it in
   the Finder.
5. **Flame graph.** Where the time of a recorded run went. Argus starts no profiler: record a
   run with one of your language (the empty page has the commands for Node, Go, Rust, C, C++ and
   Python), then press **Import a file…**. Navy is the code of the project (a light blue in the dark
   version), grey is libraries and the system. A click on a call gives it the whole width, and the
   names over the graph lead back. Type a name to mark it. The list has the functions with the most
   own time and says whether one changed since the recording. One recording is one run: measure again
   after a change.

Paths, prompts and diffs stay on this Mac: they travel only between the daemon and the app on
`127.0.0.1`, and neither writes them to a log. What you push, and the text of a pull request, go to
your remote and to GitHub, as from a terminal.

---

## 6. Board

**Projects → Board** is one board per project, and under **All projects** a look at all of them. Choose
a project in the sidebar.

**The columns** are **Contexts**, then the statuses of the project. A board starts with six: Backlog,
Todo, In progress, On hold, Done, Canceled. You set them yourself: see [Statuses](#statuses). All
projects together are shown in those six kinds.

**Over the columns** are the name of the board, the number of open issues, **Statuses** and **New
issue**, and under them a row of filters:

- **Filter issues** finds the words you type in a title or a text, or a number such as `#12`.
- **Service**, for a project with services, shows the issues of one of them.
- **Has a plan**, **Running** and **With context** each keep the issues that fit.

While a filter is on, the row says how many issues it shows, for example "Showing 6 of 8 issues",
and **Clear** takes every filter away. Done and canceled issues are counted too.
The filter stays while the app runs and is not saved.

**Add an issue** with **New issue** over the columns, or with **New issue** at the foot of a column of
a project's board: type a title and press Return. The field stays for the next one; Esc closes it. Under All projects the
button asks in which project. Drag a card to another column, or to another place in its own.

**A card** shows the status as a coloured dot with the service or the number of the issue, the title,
and one grey line: "no plan yet", "plan 2/5", "task 2 of 5" once work has started, "run failed", and
"pull request open" or "pull request merged" once Argus has looked for one. While a model works on the
issue, a thin bar shows how many tasks are done.

**A context** is a named text: a requirement, a decision, a meeting transcript. It can belong
to a branch. Link it to an issue and the model reads it with that issue. **New context** is at the
foot of the Contexts column of one project.

<a id="statuses"></a>

### Statuses

**Statuses** over the board opens **Settings → Board** for that project. Each status is a column and
has a name, a colour and a **kind**. You can rename one, change its kind and colour, move it up or down,
remove it, and add one, up to twelve. Nothing changes before you press **Save**; **Reset changes**
brings back what is saved.

The kind is what Argus goes by, whatever the status is called:

| Kind | What Argus does with it |
|---|---|
| Backlog | Not planned yet. An issue from **New issue** over the board starts here. |
| Todo | Planned. An issue in the backlog moves here when its plan is saved. |
| In progress | Started. An issue moves here when work on it starts. |
| On hold | Waiting for something. |
| Done | Finished. It no longer counts as open. |
| Canceled | Given up. It no longer counts as open. |

With several statuses of one kind, Argus moves an issue to the one that comes before the others. The
issues of a status you remove go to the status of the same kind that comes before the others, and to
the leading status of the board when none of that kind is left; Settings → Board then says which
kind has no status. An issue that has no status of its own yet (every issue from 0.5.5) stays in the
status it stood in when you add, sort or change statuses. The rules under
[AI providers](#ai-providers) go by the kind too. Statuses need the engine of 0.6.0; with an older
one the page says so.

### An issue, from the plan to the work

A click on a card opens the issue as a page. The strip over it has **Board** (the way back), the
number, the project, and four stages: **Plan**, **Run**, **Speed**, **Review**. The one the issue is at
is dark, and those behind it have a tick.

It is one conversation, whichever model answers: Codex, Claude or a model over an API, as set
up under [AI providers](#ai-providers). A quiet line before each answer says which model it
was, how long it took, how many tokens it used (with the summaries of its compactions and its agents)
and why it was chosen.

**1. Plan.** While no work has started, the page is one column to read and write:

- the title, the status, and the text: what should change, and how to check it;
- the card **Plan**. **Make plan** lets a model write it, without changing a file. Argus asks for a
  plan that ends with its tasks, each with the files it is about. You can tick a task, and **Edit**
  changes the plan's text. After **Save** the tasks are the ones its part "## Tasks" names: a task
  whose title you left as it was keeps its tick;
- the card **What Codex gets**: the contexts, the service, the branch, and the folder, which is made
  when the work starts;
- the conversation, and the message box with **Ask** and **Make plan**. **Ask** sends your question:
  the model reads the code and answers, and can change nothing.

Title, text and plan are saved when you leave the field.

**2. Start.** **Start** in the strip lets the model do the work; only Codex and Claude can. Argus
makes a git worktree for the issue, at `~/.argus/worktrees/<repository>/<number>-<title>` on a
branch `argus/<number>-<title>` from the default branch (or uses the branch or worktree you
linked), and the model can write only there. Your own checkout stays as it is. When the button is grey,
its tooltip says why. On an issue that is done it reads **Start again**.

**3. The chat.** From then on the page is the conversation, like a chat. The message box has **Ask**,
**Make plan** and **Continue work**, and **Stop** while a model answers. The line under it says what
may be changed. The model gets the tasks of the plan. Codex marks the ones it has done, when its own
list of steps has as many entries as the plan; a mark is never taken away by it.

**4. The panel.** What the issue is stands in a panel at the right, over the conversation: title,
status, service, branch, worktree, contexts, the text, the plan and the tasks with their tick boxes.
The button in its corner folds it to a small tab; in a narrow window it starts folded. Opened there, it
lies over the ends of the conversation's lines, and the message box makes room for it, so its buttons
stay in reach. Under the tasks is **Then**, with what comes after the run:

| Row | It says | A click opens |
|---|---|---|
| **Changes** | how many files and lines changed, for example "3 files · +41 −7" | Repository → [Changes](#repository) on the issue's worktree, where you commit, push and open a pull request |
| **Flame graph** | the newest recording of the project and when it was made | Repository → Flame graph |
| **Pull request** | its number and state, and whether it can be merged; "Create it under Changes" while there is none | the pull request on GitHub, or Changes |
| **Review** | "4 findings", "No findings", "Running"; "Start a review" while there is none | that [code review](#7-code-review), or the page that starts one, on the issue's project and with its open pull request chosen, else its worktree |

- When the branch does not merge into its base, a line names the files that conflict (rest the
  pointer on it for their whole paths), and **Ask Codex to fix the conflicts** puts a request into
  the message box.
- When a review has findings, **Ask Codex to fix the findings** puts them into the message box.
- Both only fill the box. You read the text, change it if you like, and press **Continue work** or
  the Enter key: after one of these two the line under the box says "Enter sends this as work", and
  Enter starts the work. For a text you typed yourself, Enter asks a question that reads only. Both
  texts end with "Do not push."
- **Check again** asks GitHub about the pull request now.

The button under the message box shows the model: **Auto** follows your rules, and its tooltip
says for each button which model that is now and why. Choose another one and this issue keeps it.
You can change the model in the middle of a conversation: the next one knows what was said. With
**Codex's own setting** it is the model that Codex's settings name at that moment, also after a plan by
another one. When they name none, Codex begins a conversation of its own again and is told everything.

Before the model begins, the issue says what is prepared: "Reading the code" (only the first time,
for up to 15 seconds) and "Making the worktree". **Stop** works then too, and puts your message back
into the box of this issue. What you write and do not send stays with its issue while you look at others.

Codex works through Argus here also when you have not connected it. When Codex's settings name another
address, it keeps that one, and the conversation says so once.

For the work Codex runs as `codex exec` does in a terminal, without questions. Codex 0.160 trusts
the project from then on, and the project's own settings for Codex, in `.codex`, count; a
[chat](#4-chat) asks you before that. Newer versions (0.169 and later) leave them out until you trust the
project, in a chat or in a terminal, and the conversation says so. What Codex itself warns about stands there
too, each thing once.

**To start over**, or when you removed the folder, open the menu beside the worktree in the panel:

- **Use a new worktree**: the next work starts from the issue's branch in a new folder.
- **Use a new worktree and branch**: the next work starts from the default branch. Choose this one
  when the branch is gone as well.

Neither deletes the old folder or branch. Once an issue has no worktree, the menu beside its branch
has **Use a new branch**.

**What every model knows.** Whichever model does the next step, it starts from the same brief: the
code that matters for the issue, from Argus's graph, the facts kept from earlier sessions, and what
was done before in the same files or contexts. What it did is remembered for the next one, whether
that is Codex, Claude or a model over an API. A finished code review is remembered the same way.

When nothing can run, the page says why and opens AI providers. Issues, contexts and
conversations are kept in the daemon's database in `~/.argus`.

### What Argus never does by itself

- It never commits, pushes, opens a pull request or merges. A commit, a push and a pull request are
  each made under Repository → Changes, with your click in a sheet that names the branch. Argus has
  no button that merges.
- It never posts a review. **Post to GitHub** shows the text, and posts it when you press the button
  there.
- The panel of an issue sends nothing to a model. **Ask Codex to fix …** fills the message box, and
  nothing goes out before you press **Continue work** or Enter.
- **Ask** and **Make plan** change no file. The work of an issue writes only in the issue's own
  worktree.
- It never deletes a folder, a worktree or a branch. Deleting an issue leaves its worktree and its
  branch. **Remove from Argus** leaves the folder, its issues and its chats.
- It writes nothing into a folder that you make a project of.
- The statuses you set in Settings → Board are sent when you press **Save**, not before.
- It looks for a pull request on GitHub, with your `gh` and reading only, when you open the page of
  an issue that has a worktree (at most once in five minutes for each issue, and once more when you
  come back to it from Repository → Changes, where a pull request is made) and when you press
  **Check again**. The board itself asks GitHub nothing.

What it does by itself on the board: it moves an issue to a status of the kind Todo when its plan is
saved and to one of the kind In progress when work starts, and it makes the worktree and the branch of
an issue when you press **Start**.

Up to four runs go at once, one per issue; **Stop** ends one.

---

## 7. Code review

The reviews are under **Projects → Reviews**: of the chosen project, or of all. An agent reviews a
change and then answers your questions about it. It is one agent,
written for Argus in Rust, and talks to the OpenAI or the Anthropic API with **your own API
key**.

**Set it up** in Settings → [AI providers](#ai-providers): add a key and a model. Reviews are
billed to that key, not to your ChatGPT or Claude plan. Settings → Code review has how many
tokens one review may use. Pull requests come through the GitHub CLI: run `gh auth login` once.

**Start a review** with **+** over the list ("New review"), or from the row **Review** in the panel
of an issue, which chooses the issue's project and its open pull request or its worktree for you:
pick the project, then a pull request, two branches, two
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

**Post to GitHub** shows the exact text in a dialog and posts it under your GitHub name when you
press the button there, not before.

---

## 8. Settings

Settings are a place of the main window, not a window of their own. The gear in the rail, ⌘, and
**Argus > Settings…** open them on the page you left there, and on AI providers when there is none.
The sidebar lists the pages in four groups: **AI** (AI providers, Code review), **Projects** (Board),
**Engine** (Proxy, Codex, Tokens) and **App** (Appearance, Updates). `‹` leads back to where you were.
Opened from the menu-bar panel while no window is open, they open the main window.

| Page | What it has |
|---|---|
| **AI providers** | The connections, their models, and [which one does the work](#ai-providers). |
| **Board** | The [statuses](#statuses) of a project's board: pick the project, then name, kind, colour and order of each status. |
| **Proxy** | Running or not, version, address and process; Start, Restart, Stop (asks first); "Start Argus when you log in" (installs or removes the LaunchAgent `io.github.f8fvwgzc.argus.daemon`; turning it off asks first); the program, log file and the last 200 lines of the log. |
| **Codex** | Whether Codex sends its requests through Argus; Connect, or "Connect anyway" when `config.toml` points somewhere else (asks first, and Disconnect puts that address back when it fits in one line); Connect without a question when it is Argus's own line for another port; Disconnect (asks first); the config file, model address, graph tools and backup file; the exact lines Argus writes, with a copy button; and how to connect by hand. When Codex uses another provider or your company's settings decide where its requests go, it says "Not through Argus" with the reason and offers no Connect (only Disconnect, when Argus's line is there and does nothing). A company list of MCP servers without `local_graph`, or with it only at another address, is shown too. The switch "Shorten what commands print" is `argus codex wrap on` and `off`; under it are how many outputs were shortened and by how much, and what is left to do when Codex has not run the hook yet. Disconnect takes the hook out too. |
| **Code review** | Which model reviews now and why, the token limit of the [review agent](#7-code-review), and whether the GitHub CLI is signed in. |
| **Tokens** | The page's four switches (add graph context, rewrite each request you type with the prompt templates, shorten tool outputs, index a git repository the first time Codex works in it), the length at which [Codex compacts](#codex-compacts-at), the per-conversation pack budget, the way to the tests on the Savings page, and when the router may lower the reasoning effort (`router_apply`, off by default). |
| **Appearance** | System, Light or Dark (light is the default). Also the app's own settings: the daemon address (local addresses only, used from the next start), the path of the `argus` command if it is not at `~/.local/bin/argus`, and what a left click on the menu-bar icon opens (panel or menu). |
| **Updates** | Installed and latest version, Check now, Update now (asks first), the release page, and how an update would be installed. |

Proxy, Codex and Updates run the `argus` command. If it is missing or older than 0.1.0, these
pages say so and their buttons are disabled; everything else keeps working.

The app's own preferences are in `~/.argus/desktop.json` (`~/.lge/desktop.json` until the
data folder has moved from its name before 0.1.0; the move takes the file along).

### Codex compacts at

Every request sends the whole conversation again, so a long one gets expensive. At this length Codex
writes a summary and goes on from that. Too low a length makes it read files again. Choose it in
Settings → **Tokens**: 150,000 tokens at first, or 120,000, 200,000, 250,000, or **Leave it to Codex**.
A conversation that is open learns of a change with the next answer it gets, and the new length counts
from your message after that. (The terminal app of Codex 0.160.0 needs `codex app-server daemon restart` when
it ran before you connected it.) Codex takes it only with a ChatGPT login; with an API key the limit holds
in Argus's chats and on the Board. The line under it says what holds now: a limit in your own
`~/.codex/config.toml`, or one that your company sets, wins.

That 150,000 is a good length is calculated from prices and from what sessions had to read again, not
measured. More: [The compaction limit](PROXY.md#the-compaction-limit).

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

## 9. Updates

The app runs `argus update check` 5 s after it starts and every 6 hours after that. When a
newer release exists, the foot of the sidebar says "Update to <version>" (a click opens Settings → Updates), and the panel "Update <version>". **Update now** in
Settings → Updates runs `argus update apply`:

- with a published release, it downloads the command-line archive, checks its SHA-256,
  installs the new `argus` (the old one stays as `argus.prev`), restarts the daemon and
  checks that the new version answers, and rolls back if it does not;
- without one, it builds the release tag in the checkout you installed from, and refuses
  when that checkout has local changes.

This updates the `argus` command and the daemon, and stops the chats, the work on issues and the
reviews that run at that moment. Argus.app itself is updated from the disk image of the new release:
quit Argus, drag the new one to Applications over the old one and open it. When it brings a newer
`argus`, it shows **Set up Argus**: press **Update**. From a checkout, run
`scripts/install-macos.sh --desktop` again.

---

## 10. Troubleshooting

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
| Chat says "Codex is not ready" | The sentence below it says why: the Codex command-line tool is missing or older than 0.160.0 (`npm install -g @openai/codex@latest`), or nobody is signed in to it (`codex login` in a terminal). Then press **Try again**. |
| "Codex cannot read its own sign-in" | The file in which Codex keeps your sign-in is damaged. Run `codex login` in a terminal, then press **Check again** or **Try again**. |
| Argus uses another Codex than your terminal | With several installed in the usual folders (`~/.local/bin`, Homebrew, npm under nvm, …), Argus takes the one that a new terminal finds. One that only your shell knows (fnm, asdf, mise, pnpm) is taken when none lies there: remove the other one. When you chose another default while Argus runs (`nvm alias default`, for example), run `argus daemon restart`. A Codex that you install where none was before is found within a minute, or at once with **Check again** in Settings. |
| A chat says "Missing environment variable" | Codex's settings take a key from a variable that is not set. Argus reads the variables that a new terminal has: set it in the start file of your shell, such as `~/.zshrc`, not only in one terminal. Then send the message again. |
| A chat says "The MCP server … did not start" | Codex goes on without the tools of that server, and the sentence says why. Often its program is not on the `PATH` of a new terminal, or nobody is signed in to it (`codex mcp login <name>`). A server that is slow to start gets more time with `startup_timeout_sec` in Codex's settings. |
| "This chat is open in another Codex" | Codex has it open in a terminal, in an editor or in its own app, and only one can write in it. Close it there, or press **Go on in a copy**. After a terminal is closed, Codex keeps the chat for about a minute more. When it was closed while Codex waited for your answer, Codex keeps the chat until it has one: **Continue in Terminal** in the "…" menu copies the command that brings the question back. |
| **Create pull request** is grey | Its tooltip says why: GitHub's `gh` command is missing (`brew install gh`) or signed out (`gh auth login`), or GitHub did not answer. ⌘R asks again. |
| A commit or a push "took longer than 120 s and was stopped" | A hook that runs for long, or a signing key that asks for its password, needs a terminal: do that step there. |
| **Start** or **Continue work** says "there is no folder …" or "… has no branch …" | The worktree or the branch of the issue was removed. Open the menu beside it on the issue and choose another one: see [Board](#6-board). |
| No project is listed | The daemon found no Codex sessions. It reads `~/.codex`, or the folder in `ARGUS_CODEX_HOME` / `CODEX_HOME` of the daemon's environment. **New project** in the sidebar makes a project of any folder. |
| Worktrees, Branches and Changes say "Not a git repository" | The project is a plain folder that you made a project. Tables and Flame graph work there; work on an issue needs a git repository. |
| Settings → Board says "This engine is older than the app" | Statuses of a project's own need the engine of 0.6.0. Choose Argus > Set Up Argus… in the menu bar and press **Update**. |
| An issue's panel says nothing about changes, a pull request or a review | The engine is older than 0.6.0, or the issue has no worktree yet. For the pull request, press **Check again**: it needs `gh`, signed in. |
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

## 11. For developers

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

`ARGUS_DESKTOP_FIXTURES=1` (debug builds only) answers the calls of the chats, the projects, the board
and the code reviews from `desktop/fixtures/projects/*.json`, so these views can be worked on without a
daemon that has the endpoints; release builds ignore it. `ARGUS_DESKTOP_FIXTURES_DIR` names another
folder of samples. Setting the statuses of a board, making and changing an issue, and making, changing
and removing a project are answered as the engine answers them and kept in memory until the app quits;
no file is written, and every other change is refused. `ARGUS_DESKTOP_SELFTEST=projects` opens the most recent project
and walks through its views, logging one line per view.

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
