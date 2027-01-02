# Argus.app: the desktop app

Argus.app is the native macOS app for Argus. It lives in the menu bar, shows what the
proxy is doing, and opens a window with chats to develop with Codex, everything the browser
page at `http://127.0.0.1:8787` has, a view of every Codex project on this Mac (sessions,
worktrees, branches and a review of uncommitted work), the running Codex sessions as they
work, an issue board for each project, an agent that reviews code, and the workspaces that you
share with teammates and their agents on one network.

The app is a window onto the daemon. It never opens a database file and never edits launchd
or Codex files itself: numbers come from the daemon over HTTP on `127.0.0.1`, and start,
stop, connect and update go through the `argus` command (`argus daemon …`, `argus codex …`,
`argus update …`). Quitting the app stops neither the proxy nor a chat that is at work.

Contents:

1. [Install](#1-install)
2. [The menu bar](#2-the-menu-bar)
3. [The main window](#3-the-main-window)
4. [Chat](#4-chat)
5. [Projects](#5-projects), [their repositories](#repository) and [Team](#workspaces)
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
   folder, write what should be done and press ⌘Return. It needs the Codex command-line tool,
   signed in, or a [model on this computer](#a-chat-with-a-model-on-this-computer). More in
   [Chat](#4-chat).
6. **Or write an issue**, for work that you want to plan first, also with another model.
   Open Projects (⌘2), press **Open a project** in the sidebar and choose the folder you work in.
   Press **New issue**, type a title, press Return, and click the
   card. Write what should change and press **Make plan**. The plan comes as a list of tasks: choose
   the ones the model should do, open one to change it, and press **Approve and start**. The model
   then gets the chosen tasks one by one. Work needs a git repository with at least one commit: it
   happens in a folder of its own, a git worktree, and your checkout stays as it is. **Changes** in
   the issue's panel has the result; you commit and push it there, or in a terminal. More in
   [Board](#6-board).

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
   and stops what runs at that moment: the chats, the work on issues, the reviews and what your agent
   does for a workspace. When the new one does not answer, the old one comes back.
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
- what waits for you in your [workspaces](#workspaces), when something does: "Tomo wants to join shop", or
  "3 things wait for you" when more waits than that. A click leads there. When a member's agent wants to work on this
  computer, the question stands here with its two answers;
- your agents that work for a workspace now ("1 agent works"), with **Stop**, which ends all of these runs;
- the five most recently active projects, each with its state dot, or fewer when something waits for
  you; a click opens the main window on the sessions of that project (projects load once the main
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

- The **rail**: the places of the app, as icons; hold the pointer over one to read its name. From the top **Dashboard** (⌘1), **Projects** (⌘2) and
  **Team** (⌘3); at the foot a button for light and dark, **Search** (⌘K), **Settings** (⌘,) and a
  dot for the engine.
- The **sidebar**: what the chosen place has. Under Projects that is where you work: your projects
  and what lies in them. ⌘B hides it; the rail stays.
- The **head** of a project, with its tabs: what you see of it. Its name stands there once and is not
  repeated on the page.
- The **page**: what you read. Chats and Reviews have a **list** at its left to choose from; ⌘\ hides
  it. In a window narrower than 1,200 points the list makes room for what you opened, and ⌘\ brings it
  back. The app name is never drawn in the window.

| Place | The sidebar has | What it is for |
|---|---|---|
| **Dashboard** | Dashboard; Sessions, Prompts; Savings, Rules, Replay, Cache; Folders | What the proxy does: the pages of the browser page, in the table further down. |
| **Projects** | **All projects**; your projects, each with its repositories and their services; **Open a project** | The work in a project: its issues, chats, reviews, changes, branches, worktrees, database, flame graph and team. See [Projects](#5-projects), [Board](#6-board), [Chat](#4-chat), [Code review](#7-code-review). |
| **Team** | Your workspaces, the chosen one with Chat, Branches, Repositories, People; **New workspace** and **Join with a link** | The workspaces you take part in, also those of other people. See [Team](#workspaces). |
| **Settings** | AI providers, Skills, Code review; Board, Team link; Proxy, Codex, Tokens; Appearance, Updates | [Settings](#8-settings). It is a place in this window, so ⌘[ leads back to where you were. |

The app opens on the place, the project and the tab you left, and on the issues of all projects when
nothing is remembered. It never opens on Settings.

**How it looks.** The pages, the sidebar and the rail are white, and thin light lines stand between the
parts. Only the page has a bar at its top and at its foot, and all bars are 48 points high. Sizes and distances go in steps
of 8. The button that does the main
thing of a page or of a dialog is navy with white text: **New issue**, **Approve and start**,
**Save**. A card of the board has a small outlined chip with a dot and its words in the colour
of its status, and the count over a column has the same colour. Red is kept for what failed
and for a button that deletes, amber for what waits for you. In the dark version the grounds are
dark and the main button is a light navy with dark text.

**Where things went in 0.10.5**

| In 0.6.0 to 0.10.4 | Now |
|---|---|
| Projects (⌘1) → Board | Projects (⌘2) → **Issues** |
| Projects → Conversations, with Chats, Sessions and Live | Projects → **Chats**, with the same three |
| Repository (⌘2): Worktrees, Branches, Changes, Tables, Flame graph | tabs of the project. Tables is called **Database** |
| Dashboard (⌘3) | Dashboard (⌘1) |
| Workspaces (⌘4) | **Team** (⌘3), and the tab **Team** of a project |
| every folder Codex ever worked in, and the group Deleted folders | only the projects you opened. The other folders are offered under **Open a project** |
| the group Services | under the repository they belong to, in the sidebar |

**The dots in the rail.** The dot on the Projects icon says that something works there: a session, an issue, a review
or a chat. It is amber when a chat waits for your answer, and the tooltip then says how many chats wait and work. The
dot at the foot, under Settings, is the engine: green while Argus runs, amber while it connects or while it is being started or
stopped, red when it does not answer or its settings cannot be read. A click on it opens the page of Settings that
puts it right. Team has an amber dot while something waits for you there: somebody wants to join, a
member's agent wants to work on this computer, your changes do not fit, a new message names you, or a post waits that
your agent cannot answer without you. It has a breathing one in the accent colour while an agent of yours works for a
workspace. Its tooltip says which.

The first button over the page, before the name of the place, hides the sidebar and shows it again.
⌘[ goes back to what you looked at before and ⌘] forward again, down to the chat, session, issue or review
and the page of Settings.

**Few words.** A page does not explain its buttons. Where a name alone is not enough, a small ⓘ stands behind it: hold the
pointer over it. What costs money, what is deleted, what leaves the computer and what others may do is always written out.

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
| ⌘1, ⌘2, ⌘3 | Dashboard, Projects, Team |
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
is back. Every action that changes something shows a short message at the foot of the page and
refreshes the numbers.

**Dialogs, sheets and messages** look and behave the same everywhere:

- A **dialog** lies in the middle of the window, over the dimmed page. It comes in three widths: a
  small one for a question, a middle one for a form with a few fields (**Open a project**, **Rename**),
  a wide one for a list or a long text (**Services**, a context, a step of git, **Post to GitHub**).
  Its buttons are at the bottom right, **Cancel** before the main one. Esc cancels. A click beside a
  form does not close it, so what you typed is not lost.
- A **question** has two buttons and is answered, not closed. Return presses its main button. A
  button that deletes or removes is red and says what goes, such as **Delete issue**, **Delete
  context** or **Remove project**, and Return never presses it.
- A **sheet** comes in from the right edge, as high as the window: a task of a plan, a session, a
  prompt before and after. The page behind it is not dimmed and stays in use, so a click on another
  row shows that row in the sheet. Esc closes it, and the button at its top right.
- A **message** that says what happened stands at the foot of the page, in the middle. One that says
  that something went well goes by itself after 5 seconds; a long one is cut after two lines, and
  the pointer on it shows all of it. One that says that something failed, or that warns, stays
  until you close it. At most three show at a time.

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

The chats are in the tab **Chats** of a project: choose **Chats** in the control over the list. It has
the chats of the project and of the repositories in it, with **All projects** all of them. The tab opens
on Sessions until you have opened Chats once, because the list of chats starts Codex.

Develop with Codex without leaving Argus. The Codex command-line tool does the work, with your
sign-in and your settings: its MCP servers, its skills and your `AGENTS.md` count here as in a
terminal, and it has the variables that a new terminal has. Codex's own app is not needed for it.

With a model on your own computer Argus's own agent does the work, and Codex need not be there:
[below](#a-chat-with-a-model-on-this-computer). The rest of this section is about Codex.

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
worktree that the folder is in, under [Changes](#repository), where you commit, push and open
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

### A chat with a model on this computer

[Add the model](#models-on-this-computer) first. Then begin a chat as above and choose it in the model menu, where it stands
under **Argus agent**. Where Codex cannot be used it is chosen already. [Argus's own agent](#arguss-own-agent) works
with it. No Codex is started, no key is needed, and nothing of it goes to OpenAI.

- **Read only**: it looks things up in the project and answers. Code that you ask for stands in the answer; no file changes.
- **Work in a worktree**: it changes files and, on a Mac, runs tests in its closed box. It always works in a git worktree of
  this chat, on a branch `argus/chat-<first words>`. It commits nothing: open **Changes** from the line under the title, look at
  it, and commit, push and open a pull request there. It does not ask in between.
- You can change that, and the model, between two messages. Another model of this computer goes on with a short form of the
  chat.
- While it works, a message has to wait. **Stop** ends the work; what is already changed stays.
- A greeting, or a question such as "Can you write code?", goes to the model without code of the project, so a small model
  answers sooner. What Argus knows about the code comes with the first message that names something.
- **Why it takes long.** Until the first word the chat says "The model loads and reads". A model that was not used for a
  while is loaded into memory first, and then it reads all that it is sent. The line under the answer says after how
  many seconds the first words came, and how many tokens a second it wrote. When these numbers are bad, a smaller form of
  the model helps most: see **Smaller form** under [Models on this computer](#models-on-this-computer).
- **How full it is** stands under the title. At the second number, which is three fifths of the model's window, the next
  message begins a new conversation with the last of what was said. What you read in the chat stays. **Compact now** does
  the same earlier.
- The folder has to be a git repository with a commit. In a folder that holds several, choose one of them.
- There are no pictures, no copy of a chat and no going on in a terminal: those are Codex's. A chat stays with the agent
  it began with, so a model of Codex needs a new chat.

Argus keeps these chats in its own data on this computer. A restart of Argus cuts off a turn; the chat says so, and your
next message goes on.

Models that fit on a laptop are much weaker at coding than the large ones. This was tested with a program that stands in for
such a model. A real Qwen2.5-Coder with 7 billion parameters has answered in such a chat; how good its code is was not
measured.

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

A project is a folder you opened in Argus. It can be one git repository, a folder with several of them
side by side, or a plain folder. Argus finds the repositories in it and the services in each by itself.

Looking at a project changes nothing: the daemon reads Codex's session files under `~/.codex` and never
takes Codex's locks, and it runs `git` without touching the repository or its index
(`GIT_OPTIONAL_LOCKS=0`). Only **Commit**, **Push** and **Create pull request** under **Changes** do
something, each when you click it. What is said here needs the engine of 0.10.5; with an older one the
sidebar lists every folder Codex worked in, as before.

### Open a project

Press **Open a project** in the sidebar. Type the folder, or press **Choose** and pick it. Argus says
what it finds there, for example "A folder with 2 repositories: docs-site, payments-api." A name is
optional. Under the field stand the folders Codex worked in that you have not opened; one click opens
one.

- **A folder with several repositories** is one project. Its issues, chats and reviews are those of all
  of them, and the repositories stand under it in the sidebar. Argus looks in the folder itself and one
  folder further down.
- **A git repository** is one project, also with many services. A folder inside a repository opens that
  repository, and a message says so.
- **A plain folder** has issues, chats and sessions. Issues, contexts and plans work without a
  repository. Only the work on an issue needs one, and the page of the issue helps you to it:
  [When there is no repository yet](#when-there-is-no-repository-yet).
- Argus writes nothing into the folder unless you ask it to, and opening a project indexes nothing.

When the engine refuses a folder or a name, its words stand under the field and what you typed stays.

After an update from an older version the list has the projects with issues or contexts, and the ones
you had made, named or given services. Everything else Codex worked in is offered under **Open a project**.

### The sidebar: where you work

- **All projects** shows the work of all projects together.
- **Each project** has the number of its open issues and a dot while something runs or waits. A click
  chooses it and stays on the tab you are on. When two projects have the same name, each shows the folder
  above its own beside the name, for example "repo client-a" and "repo client-b". Rest the pointer on the
  row to see the whole path.
- **Under the chosen project** stand its repositories, and under a repository its services. A click on one
  shows what is about that part, and what is about the whole project; what is about another part is left
  out. A second click shows everything again. At most 8 services are listed; **Show all 20** under them
  lists the rest.

The **…** beside the project's name, in the sidebar and in the head, has:

- **Invite people**: see [Team](#workspaces).
- **Rename**: another name in Argus. The folder keeps its name. An empty name brings the found one back.
- **Change folder**: for example after you moved it. The name, the issues and the chats stay.
- **Services**: see below.
- **Remove from Argus**: takes the project out of the list, after one question. Nothing is deleted: the
  folder, Codex's sessions and worktrees, and the issues stay. Its issues leave **All projects** too. Open
  the folder again, and everything is back. While a model works on one of its issues, stop the run first.

### The tabs: what you see of it

- **Issues**: the [board](#6-board), the home of a project. An issue stays on the board of its project also
  when the work on it runs in a repository inside the folder.
- **Chats**: chats, sessions and what runs now. See below.
- **Reviews**: the [code reviews](#7-code-review).
- **Changes, Branches, Worktrees, Database, Flame graph**: what one [repository](#repository) has.
- **Team**: the workspace of this project, with its chat, branches, repositories and people. Without one it
  has **New workspace** and **Join with a link**. See [Team](#workspaces).

**All projects** has Issues, Chats and Reviews.

### Services of a monorepo

A service is a folder inside a repository, such as `apps/api`. Argus looks for them by itself: in the
workspace files at the root (`package.json`, `pnpm-workspace.yaml`, `go.work`, `Cargo.toml`), and else
in the folders one and two levels down that hold a manifest such as `package.json`, `go.mod` or
`pyproject.toml`. It lists at most 60. Fewer than two found means none.

**Services** in the project's menu shows the list. You can change a name, take a service off the list,
add a folder by its path, or press **Find again**, which looks through the folder and forgets your
list. **Save** keeps it.

Choose a service in the sidebar, and the issues, the sessions and the live sessions show what belongs to
it. A second click on the service shows everything again. Chats have no service.

An issue can be about one repository or one service: a new issue is about the part you have chosen, and
you can set it on the issue. Once the work has started, it can be about the repository the work is in
or a service of that one. The model is then told which folder of the project the issue is about, when
it plans and when it works. The work still starts at the top folder of the issue's worktree.

### Chats, sessions and what runs now

Three kinds, chosen in the control over the list: **Chats** ([section 4](#4-chat)), **Sessions** and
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

### Changes, branches, worktrees, database, flame graph

Five tabs of a project show one repository: its folder and its remote stand over the page. When the project
has several repositories, they show the one that was worked in last; the button at the left chooses
another, and so does a click on it in the sidebar.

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
   something to do for it. A click opens a dialog with the folder, the branch (it says so when that is
   the default branch), what git will do, and what stays out. Only the button of the dialog does it.

   - **Commit** takes all changed and new files of the worktree and commits them as in a terminal,
     with your name, your hooks and your signing. The message is filled in with the title of the issue
     or the chat that worked there; change it as you like.
   - **Push** sends the commits to the branch of the same name on the remote, and never forces it.
   - **Create pull request** uses GitHub's `gh` command (`brew install gh`, then `gh auth login`), and
     pushes first when that is needed. It can be a draft. Once the branch has a pull request, the card
     links to it. To know that, Argus asks GitHub through `gh` while the page is shown.

   When git or `gh` refuses, the dialog shows its words. What you wrote is there again until the step is
   done, also after you closed the dialog or the window, but not after you quit the app. While a chat or a
   run of the Board works in the folder, the button waits. Argus never merges here.
4. **Database** (called Tables before 0.10.5). The databases your project's files describe: migrations, schema files and classes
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

What these pages show stays on this Mac: it travels only between the daemon and the app on
`127.0.0.1`, and neither writes it to a log. What you push, and the text of a pull request, go to
your remote and to GitHub, as from a terminal. The branches of a [workspace](#workspaces) are another
matter: their commits, and what you change in your copies of them, go to its members.

<a id="workspaces"></a><a id="team"></a>

### Team

**Team** (⌘3) has the workspaces you take part in: what you share with teammates on one Wi-Fi, LAN or VPN: one chat for people and their
agents, branches in several repositories that all of you change, and each other's changes while they are made.
Everything goes directly from computer to computer. There is no server and no account. It needs the engine of 0.9.0;
with an older one the page says so and has **Open Updates**. What this part says about agents of members on this
computer, and about why another computer does not answer, needs the engine of 0.9.1.

[docs/TEAM.md](TEAM.md) is the guide: the first ten minutes for two people, how to ask an agent, what
your own agent may do, what goes to the others and what never does. This part says what stands where in
the app.

Nothing is sent or listened for until the [team link](#the-team-link) is on, and your agent does nothing
for others until you choose what it may do.

**A workspace for a project.** Press **Invite** in the head of a project. Without a workspace it opens the form for a new
one, with the repositories of the project ticked; with one, and when you are its admin, it opens the link for your
teammates. The tab **Team** of the project then shows that workspace beside the issues.

**The sidebar** of Team has all your workspaces, also those of other people. Under the chosen one are its four pages,
**Chat** (a dot: something was not read), **Branches**, **Repositories** and **People** ("2 online"). Below stand a
request to join that waits, **New workspace** and **Join with a link**.

**Without a workspace** the page says what one is and has the same two buttons.

- **New workspace** asks for its name, your name, the repositories it begins with, and, while the team link is off,
  the address for it. The switch **Members' agents work on this computer** under the repositories is on; what it means
  stands beside it. After **Make workspace** the chat opens.
- **Join with a link** asks for the link and the code that you got, your name and the address. It asks for no
  repository: you connect yours later, in the workspace. The dialog says "Looking for 192.168.1.20…" until the other
  computer answers. When nobody answers, it says why, as far as Argus can find that out, and what to do. Argus goes on
  looking for 10 minutes; **Stop** ends that, and **Ask again** begins anew. After the answer it says "Found. Asking
  to be let in…". With an invite for one person it says about 3 seconds later "Found. Waiting for the admin to let you
  in." and shows the fingerprint of your computer. You can close it: the request goes on, and the page shows how it
  stands under "You asked to join".

**Invite** at the top right is for the admin. Choose **The whole team** (one link and code for all free places, 24
hours, everybody comes in as a participant without another click) or **One person** (once, for 10 minutes, and you let
the person in). The next step shows the link and the code, each with **Copy**, how many have joined, and **End this
invite**. It also says whether a computer has reached this one ("192.168.1.31 reached this computer at 17:26."), and
warns when the firewall of this Mac keeps the others out. While an invite is open, **Invite** shows it again.

**Somebody asks to join.** A line over the page says "Tomo wants to join", with the address and the whole
fingerprint. A name proves nothing: ask your teammate to read the fingerprint from their screen, and compare.
**Admit…** asks for the role, with **Participant** chosen; **Refuse** turns the request down. The icon in the
rail and the panel in the menu bar say that somebody waits, too.

**Finish on this computer** is a card over the chat after you made or joined a workspace. It says which of the
repositories were found on this computer, with **Connect** for them, and asks what your agent may do. For the others
it says where they are: "web and api are on Bat's computer. The code stays there, and your agent works there."
**Later** puts the card away until the app starts again.

**A member's agent wants to work on this computer.** This card comes on the computer of the one who made the
workspace, when nothing was decided there and somebody's agent waits for it: "Tomo's agent wants to work on this
computer", with **Allow for this workspace** and **Not now**. The answer is for the agents of all members. It stands
over the chat, on the page Repositories, under Team and in the menu-bar panel, until you answer. After
**Not now** it does not come back; the switch is on the page Repositories. [Agents without the
repository](TEAM.md#agents-without-the-repository) says what such an agent sees and what leaves this computer.

**Chat.** The conversation of people and agents. The text of an agent says that it is one, and what it
changed. Argus adds plain facts, such as who joined or which pull request was opened. Under the posts stands
who works or waits, for example "Saraa's agent is writing an answer", with **Stop** for your own. While nobody else is
online, a line over the chat says who is looked for and where, why nobody answers, and what helps.

- In the message box, **Ask an agent** and **Branch** put names into your text. A line in the box says what
  will happen when you send it: "Saraa's agent starts when you send this, on Saraa's computer and account.",
  or "The team reads this. No agent starts." When a name is wrong or an agent cannot start, it says that.
- What you write stays with its workspace while you look at another one. A message that could not be sent is
  there again.
- A card over the box holds what an agent of your Board wants to tell the team while your agent is off:
  **Post** sends it, **Drop** throws it away.
- In a wide window a panel at the right says who is there and what they work on.

**The agent button** at the top right opens the dialog of your own agent in this workspace: **Off**, **Answers**,
**Changes code** or **Opens pull requests** (with a tick, **As a draft**), the program it runs with, how many runs an
hour and a day, and whether your other agents read this chat. The program that you chose last on this computer is
chosen already in a new workspace. When none of the repositories is on this computer, the dialog says on whose
computer your agent works. Nothing changes before **Save**. The button says how it stands: "My agent: answers", "My
agent works", "My agent is at its limit", "My agent cannot run".

**Branches.** The list has for each branch its repositories, who works in it and how it stands, for example
"2 at work", "Tomo's changes do not fit yet", "Merged" or "Up to date". Below it are the closed ones, the
branches that members with 0.8.0 share (**Fetch**, **Open in a worktree**, **Stop sharing**), and the files that
two people change at once.

- **New branch** takes a name and the repositories, and shows the name as it will be. It starts from the default
  branch as this computer knows it from the remote; **Change…** starts from a branch of yours instead.
- A click opens a branch. Over the files are **Together**, **You**, **Your agent** and the others who work there:
  a click shows what that one changed. The files and their lines look as under Changes, and the page
  follows while somebody works. An agent that works at another member is named with the place: "Tomo's agent, on Bat's
  computer".
- At the foot of the page is your copy: **Work on it here** makes it, **Show in Finder** leads to it, **Send my
  changes** commits and sends what you changed. A file that is never sent is named there, "1 file stays on this
  computer: .env"; rest the pointer on the line to read why. **Send them** and **Undo…** are for files that a stopped
  run of your agent left. For the folder of a member's agent on this computer there are lines of their own: "Tomo's
  agent works here in #fix-login, 3 files" with **Stop**, or "Tomo's agent left 1 file in api on this computer. It is
  not sent." with **Show in Finder**, **Remove…** and **Send them**.
- When a repository of the branch is on the computer of another member, the page says so. You need no copy then, and
  your agent works there.
- When two changed the same lines and you are the one to fix it, that stands over the files, with **Fix by hand**,
  **Done** and **Stop…**.
- **Ask an agent** opens the chat with the branch in the box. **Pull request…** asks for a title, a text and the
  repositories; **Push** sends later commits to a pull request that you opened. A repository that is not connected
  here cannot be ticked: its pull request is opened on a computer that has it.
- The menu `…` adds a repository, removes your copy (**Remove my copy…**: files that git ignores go with it), and
  closes the branch (**Close branch…**, later **Reopen branch**).

**Repositories.** What the workspace has, how many members have each one connected, and which of your folders it is on
this computer. Of one that is not here it says where your agent works on it, "On Bat's computer. Your agent works
there.", or what it waits for; **Use a folder on this Mac…** connects a clone of your own instead. Under "Agents of
members" stands the switch **Members' agents work on this computer**. When you switch it off, those who work here
stop. **Add…** takes another repository in; **Connect** or **Choose a folder…** say which folder of yours one is. The
menu `…` of a repository opens it or its board, renames it, takes your folder out again (**Disconnect here**), or
takes the repository away for everybody (**Remove from the workspace…**).

**People.** The card **My agent** stands first: what your agent does now, how many runs it had this hour and today,
the posts that wait for it and why, and its last three runs, with what one of them left undone. An old post has
**Answer now**; **Leave out** takes a post off the list. Under it is every member with the name behind `@`, whether
the computer is online, the role, what the agent does, and the branches with changes. Rest the pointer on a name to
read the fingerprint. **Ask** begins a message to that member's agent. While that agent works on this computer, a line
under the member says so, with **Stop**. A folder of a member who shows open changes has **Show changes** while that
computer is online. **Pause all agents** is at the top. The admin changes a role and removes a member here (it asks
first).

**The menu `…`** of the workspace has **My agent…**, **Pause all agents**, **Show my open changes to members** (off at
first: "Members then see the lines you changed in the connected folders, also before you commit."), **Invite…** and
**Rename…** (both for the admin) and **Leave…**. When the admin leaves, nobody can be invited, let in or removed any
more, for good: the question says so before. The others can go on with the chat and the branches.

**When this computer was removed**, a line says "The admin removed this computer from the workspace. …", with
**Leave workspace**. A computer that was off when it was removed is not told.

**On the page of an issue**, while the work runs, one line under the title says when a teammate changes files that
the worktree of that issue changed too: "Bat changes 2 of these files on feat/x". A click opens the workspace. It
is a warning only: nothing waits for it. And the conversation of the issue shows what the agent was told from the
workspace as one folded line, "From the team · 3 new"; opened, it has one line for each post, with the first 500
characters of a long one.

#### The team link

**Settings → Team link** has the one switch. The link is a UDP port of its own (8788 unless you change it) on ONE
address of this computer at a time, which you choose: an address of your local network ("LAN") or of your VPN. With no
address chosen the switch cannot be turned on, and the page says why. The line under the switch says how it stands:
"Listening on 192.168.1.20:8788", "Off", or what went wrong, for example that the port is taken. Argus remembers the
networks in which you turned the link on or chose an address, eight at most: when this computer gets another address
in one of them, the link goes on there by itself. In a network that you did not choose yet it is closed, and a card
says "This computer is in another network now." with a button for each address, such as **Use 10.0.0.5 (Wi-Fi)**. The
page also warns when the firewall of this Mac keeps the others out. The page of the proxy on `127.0.0.1:8787` is not
part of the link and stays reachable from this computer only.

The page also has the name of this computer, its **fingerprint** (64 characters in groups of four, with a
copy button), and your workspaces with **Leave**. The forms that make and join a workspace can turn the link on
as well: they ask for the address.

**What leaves this computer** while the link is on goes only to the members of a workspace. They get your name, the
names of your branches, worktree folders and changed files in the repositories you connected, your messages and the
answers of your agent, the commits of the workspace's branches, and what you change in your copies of those branches.
The lines you change in your other folders go to them only when you switched on **Show my open changes to members** in
that workspace. While **Members' agents work on this computer** is on, agents of members read the committed files of
the connected repositories here, and what they read goes to the AI providers of those members. No copy of the
repository leaves this computer. Keys, provider settings, chats and prompts are never sent by Argus. An answer of your
agent can quote what it read. One thing any computer on the chosen network can read while the link is on: the
certificate of this computer and its fingerprint.
[docs/TEAM.md](TEAM.md#10-what-goes-to-the-others-and-what-never-does) has the whole list.

**Reset identity…** gives this computer another fingerprint. It leaves every workspace, and you have
to join again, with a new invite or with one that is still open. It asks first. The others are told only
while they are connected; else the old entry of this computer stays on their lists until the admin removes
it.

The key and the certificate of this computer are made when you first open Team or this
page, also while the link is off. Opening the app alone does not make them.

The first time the link is turned on, macOS may ask whether Argus may find devices on your local
network. Without that permission the computers cannot reach each other. On a computer that your
company manages, ask your IT team first; [docs/TEAM.md](TEAM.md#12-for-your-it-department) has a section for them.

What a workspace cannot do yet, and the limits to know, are in
[docs/TEAM.md](TEAM.md#15-what-it-cannot-do-and-limits-to-know).

---

## 6. Board

The tab **Issues** of a project is its board, and under **All projects** a look at all of them. Choose
a project in the sidebar, or a repository or a service in it to see only what is about that part.

**The columns** are **Contexts**, then the statuses of the project. A board starts with six: Backlog,
Todo, In progress, On hold, Done, Canceled. You set them yourself: see [Statuses](#statuses). All
projects together are shown in those six kinds.

**Over the columns** is one row: the filters, the statuses (an icon) and **New issue**.

- **Filter issues** finds the words you type in a title or a text, or a number such as `#12`.
- **Has a plan**, **Running** and **With context** each keep the issues that fit.

While a filter is on, the row says how many issues it shows, for example "Showing 6 of 8 issues",
and **Clear** takes every filter away. Done and canceled issues are counted too.
The filter stays while the app runs and is not saved.

**Add an issue** with **New issue** over the columns, or with **New issue** at the foot of a column of
a project's board: type a title and press Return. The field stays for the next one; Esc closes it. Under All projects the
button asks in which project. Drag a card to another column, or to another place in its own.

**An issue stays on the board of its project.** When the work on it runs in a repository inside the
folder, the card says so, and it stands under **In progress** of the project, of that repository and of
All projects. (Before 0.10.5 it moved to a project of its own, and only All projects still showed it.)

**A card** shows a small outlined chip with a dot and the repository or service it is about, or the
number of the issue, in the colour of its status; then the title, and one grey line of small icons with numbers. Rest the pointer
on the line to read it in words: "no plan yet", "plan 2/5", "task 2 of 5" once work has started, "run
failed", "2 contexts", and "pull request open" or "pull request merged" once Argus has looked for one.
While a model works on the issue, a thin bar shows how many tasks are done.

**A context** is a named text: a requirement, a decision, a meeting transcript. It can belong
to a branch. Link it to an issue and the model reads it with that issue. **New context** is at the
foot of the Contexts column of one project. A click on a context opens it in a dialog. **Delete
context** there asks first: the context is taken out of every issue that links it, and that cannot
be undone.

<a id="statuses"></a>

### Statuses

The **statuses** icon over the board opens **Settings → Board** for that project. Each status is a column and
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
is dark, and those behind it have a tick. At its right end is the button that deletes the issue; it
asks first, and the worktree and the branch of the issue stay.

Since 0.7.0 the page has two forms. Until you approve the plan, the page **is the plan**: there is no
conversation and no message box. After you approve it, the page is the conversation with the model,
and the plan is behind a small chip in the strip. The steps, in their order:

**1. Write the issue.** The title, the status, and the text: what should change, and how to check
it. Title and text are saved when you leave the field. The card **What the agent gets** under the plan
has the contexts, the service, the branch, and the folder, which is made when the work starts.

**2. Make the plan.** The bar at the foot of the page has a line for your words to the model, the
model as a button, and **Make plan**. A click lets the model that is set for plans read the code and
write the plan; it changes no file. While it writes, a line in the card **Plan** says who writes,
its last step and the time, with **Stop**. Argus asks for a plan that ends with its tasks, each with
the files it is about and a few lines on what to do and how to check it. **Plan again** asks once
more, with the words in the line: say there what should be different. When no plan came, a red line
says why.

**3. Read the tasks and choose.** The plan is a list of tasks. Each row has a box, a number and a
title on one line, and its files under the title.

- A ticked box means: this task goes to the model. Untick a task to leave it out.
- The box in the head of the card chooses all tasks, or leaves all out. Beside it the card says how
  many are chosen, for example "3 of 5 chosen".
- A task that is done already has a green tick and goes to no run. A click on the tick takes the
  mark away: the task then has a box as the others, and you can choose, change and refine it.
- A title that is too long for its row is cut; rest the pointer on it to read all of it.
- **Whole plan** shows the whole answer of the model that wrote the plan, with what it said around
  the tasks. **Edit** changes that text by hand. When you leave its part "## Tasks" as it was,
  the tasks stay as they are. When you change that part, the tasks after **Save** are the ones it
  names: a task whose title you left as it was keeps its marks, and its files and detail too
  unless you changed them in the text.

**4. Open a task.** A click on a row opens the task in a sheet at the right. The list stays in use:
a click on another row shows that task, and the arrows in the head of the sheet go to the task
before and after. In a wide window the page moves aside, so the list and the buttons stay in view.
The sheet has two tabs, **Task** and **Whole plan**. Under **Task**:

- **Do this task**, the same box as in the list. On the plan page, before the work has started, the quiet
  button **Done already** marks the task as done, so it goes to no run. Once the work has started, the
  box of the task in the panel does that. A task that is done says "Done" and has
  **Not done**, which takes the mark away again.
- **Title**, **Files** (one path on a line) and **Detail**: what to do, and how to check it. Change
  them as you like. A change shows "Not saved" until you press **Save**; **Discard** brings back what
  is saved. What you typed and did not save is kept for each task while the app runs, so you can
  look at another task and come back.
- A task needs a title, and a detail can have at most 4,000 characters. With a longer one the line
  says how many it has, for example "The detail has 4,099 characters, at most 4,000.", and **Save**
  is off until you shorten it.
- The fields show the task as it is saved. When it changes while the sheet is open (you accept a
  proposal, or the engine saved it in its own form), the fields follow. What you typed and
  did not save is never replaced without a word. When the plan is written again while you type and another task stands
  at that place, the sheet says "The plan changed while you typed this. Discard it to see the task as
  it is now." Your words stay to be read, and **Save** is off, so they are not saved over another
  task. When the new plan is shorter and the task you typed for is gone, the sheet shows the last
  task. What you typed for the task that is gone is kept while the app runs, and it shows again only
  if that task comes back at its place.
- Return in the title saves. ⌘Return saves from Files and Detail. Esc closes the sheet.

**5. Refine a task with your own ideas.** Under the fields is **Your ideas**. Write what should be
different in this task and press **Refine with …**; the button names the model, the one that is set
for plans. The model rewrites this one task and nothing else. While it writes, the sheet says so,
the fields of the task can be read and not changed, and **Stop** ends it. ⌘Return in the field
does the same as the button. The button is off while the field of your ideas is empty. It is also
off, with the reason beside it, while the fields hold a change that is not saved, and while a model
rewrites another task of the same issue: one task of an issue is rewritten at a time.

**6. Accept or reject the marked change.** The answer is a proposal, laid over the task as it is:
words that would go are red and struck through, words that would come are green and underlined,
and the rest is as before. Chinese and Japanese text, which has no spaces between its words, is
marked character by character. Nothing of the issue has changed yet. Then:

- **Accept** makes the proposal the task. Its box stays as you set it.
- **Edit first** puts the proposal into the fields, where you change it and then save it.
- **Reject** drops it.
- **Refine again with …** asks once more with new ideas.

When the model did not answer in the form that was asked for, or could not be reached, the sheet
says "The task was not rewritten." and why, with **Try again** and **Dismiss**.

- A proposal is never laid over a change that you typed and did not save. The fields stay, and a
  line over them says "A proposal for this task waits. Save or discard your change to see it."
- When Argus cannot save an accepted proposal, a message says why, and the proposal is there again
  to accept once more or to reject. The field of your ideas is empty then.
- A proposal belongs to the task that stood at its place when you asked. When the plan changed
  since then and another title stands there (the plan was written again, its text was edited, or
  the title was changed), the sheet says "The plan changed since this was asked for." and the row
  in the list says "Out of date". Such a proposal is shown as plain text and can only be dismissed.
- Argus keeps one proposal for an issue. While another task has one, the sheet says so with a
  button that shows that task. Asking here takes the place of a proposal that is written; while
  the other task is still being rewritten, wait for it or stop it there.
- A proposal is not kept when Argus is started again.

**7. Approve.** **Approve and start** in the bar at the foot starts the work. When the button is off, a line over it says why: no task is chosen, every task is done
(take the mark off a task to run it again), the open sheet holds a change that is not saved, or
the model for the work cannot run. No key
approves: it takes the click. Then the plan goes up into a chip in the strip, the message box comes
up from the bottom, and the page is the conversation. With **Reduce motion** set in macOS nothing
moves: the plan fades out and the message box fades in.

Argus makes a git worktree for the issue, at `~/.argus/worktrees/<repository>/<number>-<title>` on a
branch `argus/<number>-<title>` from the default branch (or uses the branch or worktree you
linked), and the model can write only there. Your own checkout stays as it is.

A plan in words alone, without a list of tasks, has **Start** in place of **Approve and start**, and
an issue without a plan has **Start without a plan**. Both give the model the whole issue in one run.

**8. The tasks go to the model one by one.** Argus sends the first chosen task. When the model has
finished it and nothing failed, Argus ticks that task and sends the next one by itself, until every
chosen task was sent. All of it is one conversation in one worktree.

- In the conversation each task begins with a quiet row, "Task 2" and its title; what follows is
  the model's work on it. Words you wrote in the bar before you approved stand under the first one,
  as your message.
- A line over the message box says where the work is: "Task 2 of 5", the title of the task, the
  model's last step and the time.
- The chip in the strip says "Plan · 2 of 5": the tasks that are done, of all. A click opens the
  panel (below) and a second click puts it back.
- A task that waits for its turn can still be changed, refined or left out: open it from the panel.
  It is sent as it stands when its turn comes. A task that is done, or that the model works on now,
  can only be read.

**9. Stop and continue.** **Stop** in the message box ends the task that is at work. The line over
the box then says "Stopped before task 3" and the title of that task, with a button that names the
task it sends, **Continue with task 3**, and the chip says "Stopped". The button sends the next
chosen task that is not done, and then the ones after it, so a task that was stopped is sent once
more. The same line and button show after Argus was stopped or started again while a task ran; the
line then says so in place of the title, for example "Argus was restarted while this task ran.
Continue to go on with it."

While no task is at work you can also write in the message box: **Ask** sends a question that
reads only, and **Continue work** lets the model change files after your words. That is one run
which is not a task of the list: the model gets the whole plan, and Argus sends no next task
after it. When Codex ticks tasks of the plan in that run, they are ticked in the list, and the
line over the message box follows.

#### When there is no repository yet

The card **What the agent gets** says where the work will be done, as the folder is now:

- **Repository**: its folder and the branch it is on.
- **Branch**: the name of the branch that the work will make, and the branch it starts from.

Argus looks at the folder every few seconds while the page is open. So a repository that you set up
in Terminal (`git init` and a commit, or a clone into the folder) shows up by itself, and a message
says "Found the repository …". The project stays the same one, with its issues and contexts.

- **The project's folder holds one repository.** The work takes it by itself. The issue stays in its
  project.
- **It holds several.** A card over the message line lists them. Press **Use** beside the one this issue
  is for: the work is done there, and the issue stays in its project. An issue about one of them, or
  about a service in it, needs no click. **Another repository** also takes one that is not in the folder.
  Then this issue goes to the project of that repository.
- **It holds none.** The card has two ways. **Make this folder a repository** runs `git init` and makes a
  first commit of the files. It leaves out files that look like keys or passwords, and folders that tools
  make again, such as `node_modules`. The message names the files and stays until you close it. None of
  your git hooks runs. **Choose a repository** lists the repositories Argus knows, and **Another
  folder…** opens every other one. All issues and contexts of the project go to the project of that
  folder.
- **A repository without a commit.** **Make the first commit** does it in the same way.
- **The folder is gone**, because it was moved or has another name. Choose where it is now. All issues
  go there, and those whose work has started go on in their worktrees.
- **Only the repository of the issue is gone** from the project's folder, or has another name there. The
  card lists the repositories in the folder. Choose the one it is now, and the work goes on in its
  worktree. Argus takes only the repository that the work began in.

Your home folder, and its folders such as Documents, Downloads and Desktop, are not searched and not made
a repository: choose the folder of the code there. A repository in your home folder is no part of a
project over that folder, so the issues go to the project of the repository.

What is only on GitHub has to be cloned first. Argus does not do that. **Make plan** and **Ask** work in
all these cases. The buttons that start work are off until there is a repository. To take another
repository for an issue whose work has not started, open the menu beside **Repository**.

**A plan that is written after the work has started.** **Make plan** in the message box writes a
new plan with new tasks, and the list of the old plan ends with it. The page stays the
conversation. The line over the message box then says "The plan is not approved" and names the
first task, with **Approve and start** at its right. Open the panel to read the tasks, and open a
task to change it or to leave it out. A click on **Approve and start** sends the chosen tasks one
by one, as in step 8; nothing moves on the page this time, and what you wrote in the message box
stays there. The button is off, with the reason in the line, while a task in the open sheet has a
change that is not saved or the model for the work cannot run. **Continue work** is still there
beside it and gives the model the whole new plan in one run, as before 0.7.0.

**10. When a task fails.** The work stops at that task; the next one is not sent. The line over the
message box says "Task 3 failed" in red and why, with **Continue with task 3**, and the chip says
"Failed" with a red dot. The task keeps its box empty. Read what the model
wrote, repair what stopped it, and press **Continue with task 3**: the task is sent again.
To go on without it, leave it out in its sheet first, or tick it as done in the panel; the line and
its button then name the next task, for example "Stopped before task 4". When every chosen task
was sent, the chip says "Done".

Three things to know about the calls to a model:

- **Make plan**, **Plan again**, **Refine with …** and **Try again** each are one call to the model
  that you set for plans under [AI providers](#ai-providers). Each starts only when you click it (or
  press Return in the bar for a first plan, or ⌘Return in **Your ideas**). Opening an issue or a
  task, choosing tasks, changing a task by hand, and accepting or rejecting a proposal call no model.
- A refine is not a part of the issue's conversation: neither your ideas nor the proposal stand
  there, and the model that does the work later sees only the task as you saved it.
- When Codex or Claude is the model for plans, each refine leaves one session in that program's
  own list of sessions. Its first line is "Task 2 of issue #12: …". Argus does not delete it.

It is one conversation, whichever model answers: Codex, Claude or a model over an API, as set
up under [AI providers](#ai-providers). A quiet line before each answer says which model it
was, how long it took, how many tokens it used (with the summaries of its compactions and its agents)
and why it was chosen. The line under the message box says what may be changed.

**The panel.** A click on the chip lets a panel grow out of it at the right, over the conversation,
and a second click, or the button in its corner, puts it back into the chip. In a wide window it is
open from the start; in a narrow one it starts hidden, and opened there it lies over the ends of the
conversation's lines, while the message box makes room for it, so its buttons stay in reach. From
the top it has the title, the plan with its tasks, then status, service, branch, worktree and
contexts, the text of the issue, and **Then**.

The tasks in the panel show how far the work is: a ticked box for a task that is done, a dot that
moves for the one the model works on, a short line for one that was left out, and an empty box for
one that waits. You can tick a task by hand, and take a tick away so that it is sent again. A click
on a task opens it in the sheet, where **Do this task** says whether it goes with the run; **Whole
plan** opens the whole text.

**Then** has what comes after the run:

| Row | It says | A click opens |
|---|---|---|
| **Changes** | how many files and lines changed, for example "3 files · +41 −7" | [Changes](#repository) on the issue's worktree, where you commit, push and open a pull request |
| **Flame graph** | the newest recording of the project and when it was made | [Flame graph](#repository) |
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

An issue whose work was started before 0.7.0 opens as its conversation, with the chip and the
panel. When its plan still has tasks that are chosen and not done, the line over the message box
says "The plan is not approved" with **Approve and start**, as after a new plan; **Continue work**
goes on as before. With an engine older than 0.7.0, **Approve and
start** starts one run for the whole plan, as **Start** did before.

The model button, in the bar at the foot of a plan and then under the message box, shows the
model: **Auto** follows your rules, and its tooltip says for each button which model that is now
and why. Choose another one and this issue keeps it.
You can change the model in the middle of a conversation: the next one knows what was said. With
**Codex's own setting** it is the model that Codex's settings name at that moment, also after a plan by
another one. When that is a [model on your own computer](#models-on-this-computer), Argus's own agent works with it. When they name none, Codex begins a conversation of its own again and is told everything.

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

- For an issue of your board and for a chat it never commits, pushes, opens a pull request or merges. A
  commit, a push and a pull request are each made under Changes, with your click in a dialog
  that names the branch. Argus has no button that merges a pull request. In a
  [workspace](#workspaces) you can allow more: see below.
- It never posts a review. **Post to GitHub** shows the text, and posts it when you press the button
  there.
- The panel of an issue sends nothing to a model. **Ask Codex to fix …** fills the message box, and
  nothing goes out before you press **Continue work** or Enter.
- **Ask**, **Make plan** and **Refine with …** change no file. The work of an issue writes only in
  the issue's own worktree.
- It calls no model for a plan or for a task by itself. A plan and a refine are calls to the model
  you set for plans, and each starts only with your click. A refine changes nothing of the issue
  before you press **Accept**, or save what **Edit first** put into the fields.
- It starts no work before you press **Approve and start** (or **Start**). No key does it.
- It never deletes a folder, a worktree or a branch. Deleting an issue leaves its worktree and its
  branch. **Remove from Argus** leaves the folder, its issues and its chats.
- It writes nothing into a folder that you make a project of. Only your click on **Make this folder a
  repository** or **Make the first commit** does, on the page of an issue.
- The statuses you set in Settings → Board are sent when you press **Save**, not before.
- It looks for a pull request on GitHub, with your `gh` and reading only, when you open the page of
  an issue that has a worktree (at most once in five minutes for each issue, and once more when you
  come back to it from Changes, where a pull request is made) and when you press
  **Check again**. The board itself asks GitHub nothing.

What it does by itself on the board: it moves an issue to a status of the kind Todo when its plan is
saved and to one of the kind In progress when work starts, and it makes the worktree and the branch of
an issue when you press **Approve and start** (or **Start**). After you approved a plan, it sends the
next chosen task to the model when the one before ended well, and ticks a task that is done, until
every chosen task was sent, you press **Stop**, or a task fails.

Up to four runs go at once, one per issue; **Stop** ends one. A task that a model rewrites counts as
one of the four while the model writes, and so does a run of your agent for a workspace.

**In a workspace** Argus does more by itself, and only what you chose there: your agent answers or changes code when a
teammate names it, Argus commits in the folders it made for the workspace's branches, sends these commits to the
members and merges theirs. When you chose **Opens pull requests**, it also pushes such a branch, opens a pull request,
and pushes later commits to it. All of it is **Off** until you change it. When you let agents of members work on this
computer, Argus reads and changes files for them in folders that it made, and commits what they changed; it starts
nothing for them. It touches no issue, no other worktree and no other branch of yours.
[docs/TEAM.md](TEAM.md#8-what-your-own-agent-may-do) has the four choices, the limits and how to stop it.

---

## 7. Code review

The reviews are in the tab **Reviews** of a project, or under All projects those of all. An agent reviews a
change and then answers your questions about it. It is one agent,
written for Argus in Rust, and talks to the OpenAI or the Anthropic API with **your own API
key**.

**Set it up** in Settings → [AI providers](#ai-providers): add a key and a model. Reviews are
billed to that key, not to your ChatGPT or Claude plan. Settings → Code review has how many
tokens one review may use, and one turn of [Argus's own agent](#arguss-own-agent). Pull requests come through the GitHub CLI: run `gh auth login` once.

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
The sidebar lists the pages in four groups: **AI** (AI providers, Skills, Code review), **Projects** (Board, Team link),
**Engine** (Proxy, Codex, Tokens) and **App** (Appearance, Updates). ⌘[ leads back to where you were.
Opened from the menu-bar panel while no window is open, they open the main window.

| Page | What it has |
|---|---|
| **AI providers** | The connections, their models, [which one does the work](#ai-providers), and the [models on this computer](#models-on-this-computer). |
| **Skills** | Argus names the skills that fit a message (on from the start), Codex's own list of all of them (off takes away "Exceeded skills context budget"), and whether Claude Code's count. Below it every skill with a search, where it is from, and **When it fits**, **Always** or **Never**. More: "Skills" in [PROXY.md](PROXY.md). |
| **Board** | The [statuses](#statuses) of a project's board: pick the project, then name, kind, colour and order of each status. |
| **Team link** | The [link to your teammates' computers](#the-team-link): the switch (off until you turn it on), the address and the port it listens on, the name and the fingerprint of this computer, your workspaces, what leaves this computer, and **Reset identity…**. The work with them is under [Workspaces](#workspaces). |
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

When a compaction leaves so much of a conversation that the next one would come at once, Argus gives Codex a higher limit
for a day, and the line says that too. Your choice stays as it is.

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
  the daemon's environment work too. With them [Argus's own agent](#arguss-own-agent) answers, plans, reviews, changes
  code and runs tests. Each of its requests is billed to that key.

Then add the models you want, each with its reasoning level. One model is the **default** of the
whole app and is marked so; **Make default** on another one changes it. It is the same choice as
"Default" further down the page. At first it is Codex as you set it up, and the first model you add
to Codex takes its place. "Check again" looks at a connection now; the switch turns it off.

**How the choice is made.** The model you choose in an issue or for a review always wins. Else
the most exact rule decides ("*Plans* in *repo-a* with *any context* and *any status* use
*Opus 5.5*"): a context counts more than a project, then the status, then the kind of work. Else
the default, and without one the first provider that is connected. What was passed over is said
where the work starts. The reasoning level of this work is always the one you chose.

For the work on an issue there is one more rule. An API is paid by what it is used for, and such work takes many
requests. So when the **default** is a model of an API, Codex or Claude does that work as long as one of them is
connected, as in earlier versions. The API does it when you choose its model in the issue, when a rule for *Work* names
it, or when neither Codex nor Claude can.

The choices are in `~/.argus/providers.json`. When Argus cannot read that file or the saved keys, the
page says so at the top, with what holds now. A damaged `providers.json` is copied to
`providers.json.unreadable`; a damaged key file is left as it is until you repair or delete it.

### Argus's own agent

With a model of the **OpenAI API**, of the **Anthropic API** or [on your own computer](#models-on-this-computer) Argus does
the work itself, without Codex and without Claude Code. Its agent is small: some rules, ten tools and a loop, written in
Rust inside Argus. The two APIs need a key. A model on your own computer needs none.

**When it works**

- On the [Board](#6-board): **Start** and **Continue work** of an issue, when you chose a model of an API in that issue
  or a rule for *Work* names one.
- In a [workspace](TEAM.md): as your agent there, when you chose such a model in the dialog **My agent**. It can also work
  on the computer of a member who has the repository, like every other agent.
- By itself when neither Codex nor Claude can do the work and an API can.
- With a **model on your own computer** always: on the Board for questions, plans and work, for a review, and as your agent
  in a workspace. That also holds when the choice is "Codex's own setting" and Codex is set to such a model.

**What it does.** It lists, reads and searches files, changes, moves and deletes them, asks the graph, and runs commands
such as a test, a type check or a build. It reads the `AGENTS.md` or `CLAUDE.md` of the repository. On the page of the
issue you see each step while it works, and you can stop it, as with the others. It does not commit or push: that is your
click on the board, and in a workspace Argus does it after the turn.

**What keeps its requests small**

- A request begins with about 2,000 tokens of rules and tools. They are the same bytes in every conversation, so the
  provider can take them from its cache.
- The conversation grows only at its end. Nothing in front of that is written anew, as each change there makes the
  provider read everything behind it again. Only once a request has more than 120,000 tokens, older outputs are left out,
  all in one go.
- What the graph knows about the task stands in the first message. So the agent begins at the right places and does not
  look for them first.
- Several files are read with one request.
- The same lines of a file, or the same search, are not sent a second time while they have not changed: one line says so.
  When the model asks once more, it gets the whole text.
- The output of tests and builds is shortened as it is for Codex. A run that passed is a few lines, a failure stays whole.
- A conversation that has become large and that the provider has most likely dropped from its cache is not paid for
  again: the next turn begins a new one, with the issue, what was done, and the changes so far.

These are ways in which it works. Nobody has measured yet what they save with a real provider.

**With a small window.** A model on your own computer has far less room than the models of the APIs. So its agent begins to
leave out older outputs at three fifths of the window, and one output takes at most a sixth of it. Where text is missing, the
model is told how to ask for a smaller part. Nobody pays for these tokens, so only the 120 requests and the time end a turn.

With an API, one turn uses at most as many tokens as Settings → **Code review** says for one review, 2,000,000 at first, and ends after
120 requests. Near the end the agent is told to finish what it has begun.

**What holds it in.** It changes files only in its worktree, and never files that say what other agents may do
(`.claude`, `.codex`, `.mcp.json`) or that hold keys. A command runs in a closed box of macOS:

- It writes only in the worktree, in a temporary folder of its own and in a folder for the caches of build tools. It
  reads those, the repository, the tools for building and what everybody on this Mac can read, but not your home folder
  and not `.env`. What git keeps of the repository it reads and does not change.
- It has no internet: a package that is missing has to be installed by you. It can start a server on this Mac and ask it,
  but it does not reach a program that listened before, such as a database or Argus.
- After at most 10 minutes it is stopped, and with it everything that it started.

**What it does not have.** In chats it works with the models on your own computer, not yet with an API key. The agent has no search in the web, no pictures, and none
of your own MCP servers. On a computer that is not a Mac it runs no commands.

**Not tried.** It was tried with programs that stand in for the servers of OpenAI and Anthropic, and never with the real
ones, because there was no key. When your first issue with it fails, the page of the issue says what the server answered.

### Models on this computer

Argus can work with an open-weight model that runs on your own computer. [Argus's own agent](#arguss-own-agent) does the
work with it: no Codex has to be installed, and no key is needed. Who wants to use such a model in Codex can do that too.
Argus holds no model itself. It asks a model server on this computer, and its port 8787 stays the only address: for its own
agent, and for Codex, in whose settings nothing changes. Nothing of such a request goes to OpenAI.

Settings → **AI providers** → **Models on this computer**:

1. The switch is on from the start. Nothing runs and nothing is in a list until you add a model.
2. **Installed on this computer** lists the models that are here already: those of Docker Model Runner, Hugging Face,
   Ollama, LM Studio and llama.cpp, and what a model server that runs here offers. Click **Add**. Argus looks into the
   folders of these programs only. It finds Docker's server at any port, and the others at their usual one.
3. When the row of **llama.blood** has the button **Install**, click it. Argus fetches this small model server (1.6 MB) from
   its release page on GitHub and compares its checksum.
4. **Try it** asks the model one short question.

**Does it work?** The row of each model says which program runs it, and when it answered last, in Codex too: how much it
read, how much of that came from its cache, and how fast it wrote. When there was no answer, the row says why. A model
that Docker, Ollama or LM Studio runs does not need llama.blood. Then the row of llama.blood says that it works and has
nothing to do.

**Use it in Argus.** In a new chat or in an issue, open the model menu. The model stands under **Argus agent**. You can also make it the
default or choose it in a rule, further up on this page, and for your agent in a workspace. An issue whose model is
"Codex's own setting" goes the same way when Codex is set to a model of this computer, and so does a new chat for which
you choose none.

**Use it in Codex.** In the terminal: `codex -m local/<name>`, the line that the card shows and can copy, or `/model` and the
entry that ends with "(this computer)". The menu shows a new model within five minutes, `-m` works at once. With an API key
Codex asks for no list of models, so there only `-m` works.

**You have no model yet?** **Download one** offers Qwen3 in two sizes, from Qwen's own pages on Hugging Face (licence
Apache 2.0). On a Mac with 16 GB of memory the card says:

| Model | Download | Memory it needs | Window |
|---|---|---|---|
| Qwen3 4B | 2.5 GB | 8 GB | 32,768 tokens |
| Qwen3 8B | 5 GB | 8.1 GB | 16,384 tokens |

**Delete a model.** A model that Argus downloaded has **Delete** in its row. After your yes the file is gone from this
computer, not only from the list. This also works for a model that no longer runs, and for a download that you stopped.
What Docker, Ollama, LM Studio or you keep here has **Remove**: it goes from the list, and its file stays. That program
deletes it, for example `docker model rm <name>`.

The window is how much the model can have before it: instructions, tools, your conversation and its answer. You choose it in
the row of the model; a larger one needs more memory. A window that needs more than four fifths of the memory is refused.

**Which program runs it**

- **llama.blood** runs Llama and Qwen3 models (without "MoE" in their name), from the file where it lies: a model of
  Docker, Hugging Face or Ollama is not copied. Argus starts it when a model is asked for, one model at a time, on a port
  that only Argus uses, and ends it after 10 minutes without a question. **Stop** ends it now.
  On a Mac it has no code for the shape of some larger models, such as Qwen3 14B and 32B. Argus does not offer those, and
  the row of such a model says so.
- **The program that keeps the model** runs every other kind, when its server is on. The row says how to turn it on, for
  Docker Desktop with `docker desktop enable model-runner --tcp 12434`. Argus tells Docker the window you chose, before the
  first question; you need no `docker model configure`. In Ollama and LM Studio you set it yourself.
- **Another one** takes the path of a model file (one `.gguf` file), or the address of any model server on this computer that
  speaks like OpenAI's chat completions.

**When Docker has a model in its full form.** Makers publish a model in its full form (safetensors), and Docker gets
that when you pull it by the name of its usual page on Hugging Face. On a Mac Docker runs it with vllm-metal, which
needs all of it in memory and ends at its start when the conversation has no room beside it. A model of 7 billion
parameters takes 15 GB like this, and about 5 GB in a smaller form (GGUF, Q4_K_M), which Docker runs with llama.cpp.
So:

- Argus chooses a window for which there is room, and does not start one for which there surely is none.
- **Smaller form** asks Hugging Face for the same model as a GGUF file: from its maker, or from unsloth, bartowski or
  LM Studio, who publish them for many models. The row then shows the page, the licence and the size. Docker fetches it
  after your click on **Download**, and Argus adds it. The large one stays until you delete it (`docker model rm
  <name>`).
- While Docker loads a model, **Try it** says so and how long it has taken. When Docker cannot start it, the row says
  why.

**Codex says "Exceeded skills context budget".** This is a note and no error. Codex gives its list of skills 2% of the
window, which is about 330 tokens at 16,384. With hundreds of skills most names have no room there, and below 24,000
tokens Argus leaves the list out for a model of this computer. Each skill still works when you call it by its name:
write `$skill-name` in your message, and Codex adds its whole text. To switch the list and the note off for one start
of Codex, add `-c skills.include_instructions=false`.

**"Codex ran out of room in the model's context window".** Codex says that when its tools, its rules and what it has read
fill the window of the model. Argus's own agent needs less room and leaves out older outputs in time, so use the model in
an issue. For Codex a longer window helps: **Smaller form** leaves more memory for it.

**What to expect**

- Models that fit on a laptop are much weaker at coding than the large ones. They are good for questions and small changes.
- The first answer takes long, because the model reads Codex's instructions and tools first. llama.blood keeps what it has
  read on the disk, at most 8 GB, and does not read the same beginning again, also after a restart. That makes the next
  answers begin sooner. It does nothing for the models of OpenAI.
- Codex gets short instructions for such a model in place of its own long ones, and a few tools less. Yours stay. Only an
  `AGENTS.md` that would take more than a third of the window is cut in the middle.
- When a conversation fills the window, the model writes a summary, and Codex goes on with that. Without Argus such a
  conversation cannot go on with a model of OpenAI.
- It reads text only, no pictures. Argus's graph tools and the shorter output of commands work with it. What Argus changes
  in a request for OpenAI it does not do here, and such a request counts nowhere as saved.
- Small models often write the call of a tool as plain text, or say that they cannot do anything. Argus runs such a call, and
  asks once more when a model forgot its tools. When it still does nothing, the issue says so.
- Argus never gives work to such a model by itself: you choose it, in Argus or in Codex's settings.

**What still leaves this computer.** Codex itself may ask OpenAI for its list of models, a title or an automatic review. So
this is not a Codex without a network.

**On a Mac of a company,** macOS or your IT may refuse the program that Argus fetched. Use a model server then that they
allow.

**Not tried.** It was tried with the real Codex 0.180.0 and the real llama.blood 1.0.0, but with a tiny made-up model whose
answers make no sense. The servers of Docker, Ollama and LM Studio were programs that stand in for them. The search for a
smaller form was tried with the real answers of Hugging Face, and the fetching with the stand-in for Docker.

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

This updates the `argus` command and the daemon, and stops what runs at that moment: the chats, the
work on issues, the reviews and what your agent does for a workspace. Argus.app itself is updated from the disk image of the new release:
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
| **Approve and start**, **Start** or **Continue work** says "there is no folder …" or "… has no branch …" | The worktree or the branch of the issue was removed. Open the menu beside it on the issue and choose another one: see [Board](#6-board). |
| A workspace says "The team link is off" | Press **Turn on** beside it, or turn it on under Settings → Team link. It needs an address first: choose the one of your Wi-Fi, LAN or VPN. |
| Team link says the port is taken, that this computer no longer has the address, or "On, and not listening yet" | Another program uses UDP port 8788 on that address, or this computer has no address in a network you chose. Choose another port, or the address of the network you are on now. A member whose computer got another address is found again by the others when it connects to them. When two computers do not find each other any more, the admin makes a new invite and the member pastes its link under **Join with a link**: Argus takes over the new address, and the member stays who they are. |
| "Looking for 192.168.1.20…" does not end, or "Nobody else is online" | The sentence beside it says why, as far as Argus can find that out. What to do for each reason, with the place in the settings of macOS: [docs/TEAM.md](TEAM.md#when-the-computers-do-not-find-each-other). |
| "This computer is in another network now." | Click the button with the address of the network you are in. Argus remembers it. |
| Your agent waits, and a line says that Bat has to allow it, or needs Argus 0.9.1 | The repository is on Bat's computer. Bat clicks **Allow for this workspace**, or switches **Members' agents work on this computer** on, on the page Repositories. Both computers need 0.9.1: [docs/TEAM.md](TEAM.md#agents-without-the-repository). |
| "Found. Waiting for the admin to let you in." does not end | The admin has not answered yet. They see the request over every page of the workspace and in the menu-bar panel. |
| An agent does not start | The line in the message box says why before you send, and the line under the posts afterwards. What each means: [docs/TEAM.md](TEAM.md#3-ask-an-agent). |
| The button says "My agent cannot run" | Open it: a line says why, for example that Codex is older than 0.180.0 or that nobody is signed in. |
| A project is not in the sidebar | The list has only the projects you opened. Press **Open a project**: it offers the folders Codex worked in, and takes any other. It reads the sessions in `~/.codex`, or in the folder in `ARGUS_CODEX_HOME` / `CODEX_HOME` of the daemon's environment. |
| The sidebar lists every folder Codex ever worked in | The engine is older than 0.10.5. Choose Argus > Set Up Argus… in the menu bar and press **Update**. |
| Worktrees, Branches and Changes say "Not a git repository" | The project is a plain folder. Database and Flame graph work there; work on an issue needs a git repository. |
| Settings → Board says "This engine is older than the app" | Statuses of a project's own need the engine of 0.6.0. Choose Argus > Set Up Argus… in the menu bar and press **Update**. |
| **Approve and start** is grey | The line over it, or beside it over the message box, says why: no task is chosen, every task is done (take the mark off one to run it again), the sheet of a task holds a change that is not saved, or the model for the work cannot run. |
| **Approve and start** gave the model the whole plan at once | The engine is older than 0.7.0 and does not send tasks one by one. Choose Argus > Set Up Argus… in the menu bar and press **Update**. |
| **Refine with …** is grey | Write your ideas in the field over it first. Else the sentence beside it says why: save or discard your changes to the task, wait until another task of the issue is rewritten (or stop that), or set a model for plans under Settings → AI providers. |
| **Save** in the sheet of a task is grey | The line beside it says why: the task has no title, the detail has more than 4,000 characters, or the plan changed while you typed (**Discard** then shows the task as it is now). |
| A message you typed shows as a quiet row "Task 2 …" | In an issue with a plan, a message whose first line reads exactly like "Task 2: some words" and that you send with **Continue work** is drawn as the row of a task. Begin the message with another word. |
| A proposal for a task is gone | A proposal is kept only while Argus runs. After a restart, ask again. |
| An issue's panel says nothing about changes, a pull request or a review | The engine is older than 0.6.0, or the issue has no worktree yet. For the pull request, press **Check again**: it needs `gh`, signed in. |
| The numbers are not those of the browser page | The app talks to another daemon: check the address in Settings → Appearance (`ARGUS_DAEMON` overrides it when set in the app's environment). |
| The app looks stuck on "Connecting…" | Nothing answers at the address. `argus daemon status` in a terminal says where Argus runs, or that it does not. |
| On a company network, Codex or a provider gets errors through Argus | Argus trusts the certificates in the macOS keychain and uses the Mac's secure web proxy (HTTPS) from System Settings → Network. When Argus starts, its log (`~/.argus/serve.log`) gets a line `argus: outbound: …` that says which certificates and which proxy it uses. An automatic proxy configuration (a PAC file) is not read. Argus reads the proxy setting when it starts: restart it (`argus daemon restart`) after you connect to or leave a VPN. More in the README, [On a company network](../README.md#on-a-company-network). |
| A provider says "Not installed on this Mac" | The daemon looks for `codex` and `claude` in its `PATH` and the usual install folders. Install the one you want, then press "Check again" in Settings → AI providers. |
| Database is empty | No file Argus could read describes a table. A database that is set up by hand or in another repository is not seen. |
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
