# Argus desktop: design and contracts

Status: design for v0.1.0 (phases 1 and 2). Phases 3 and 4 are in `docs/ROADMAP.md`. The user
guide is `docs/DESKTOP.md`; section 7 below says what of this design is built in 0.1.0.

Argus (formerly lge / token-reasoner) is a local proxy between Codex and OpenAI that cuts tokens with a
code graph in LadybugDB. This folder holds **Argus.app**, a native macOS app written with GPUI, the GPU UI
framework Zed is built on. It replaces the browser page for daily use. The page stays served by the daemon.

## 1. Decisions

| Topic | Decision |
|---|---|
| UI stack | `gpui =0.3.0`, `gpui_platform =0.3.0` with features `font-kit` and `runtime_shaders`, `gpui-component =1.0.0`, `gpui-kit-assets =1.0.0`. Pinned exactly: GPUI is pre-1.0 and its API moves. |
| Toolchain | `desktop/rust-toolchain.toml` pins Rust `1.100.1` (gpui 0.3.0 needs >= 1.100). The root workspace keeps the user's default toolchain. |
| Workspace | `desktop/` is its **own** Cargo workspace (`[workspace]` in `desktop/Cargo.toml`), listed in the root `exclude`. GPUI's ~420 crates never enter the root build, Docker image or CI. |
| Data access | The app never links `argus-store` and never opens a `.lbug` file. All data comes from the daemon over HTTP on loopback (`/argus/api/*`, falling back to `/lge/api/*` for an older daemon). This keeps the rule "LadybugDB access only inside the store crate". |
| Process control | The app runs the `argus` CLI by **absolute path** with `--json` (`argus daemon …`, `argus codex …`, `argus update …`). One implementation of launchd, Codex config editing and updating, shared by CLI and app. |
| Chats | A chat is a thread of Codex itself, so `codex resume` and other programs can go on with it. The daemon speaks to `codex app-server` and keeps the open chats (section 14); the app draws rows and sends what the user typed or clicked. Nothing of the app's own goes into a conversation. |
| TLS | The app speaks plain HTTP to `127.0.0.1` only (`ureq` with `default-features = false`). GitHub calls happen in the CLI. |
| Menu bar | gpui 0.3.0 has no status-item API, so `NSStatusItem` is created with `objc2-app-kit` on the main thread inside `Application::run`. Clicks go through a `futures` mpsc channel into a `cx.spawn` loop. Never call `AsyncApp::update` from an AppKit callback. |
| Lifetime | `QuitMode::Explicit`. Closing the window keeps Argus in the menu bar and switches the activation policy to `Accessory` (no Dock icon); opening a window switches to `Regular`. Quit only from the menu bar panel, the app menu or Cmd-Q. The proxy is a LaunchAgent, so it keeps running when the app quits (JetBrains Toolbox model). |
| Look | One window (section 2): a rail of icons, a sidebar whose content follows the chosen icon, a list column where a page has a list, and the content. White pages, a white rail and a white sidebar with slim light lines between them, navy as the accent and as the main button, the colours of the statuses on chips and counts, no app name drawn anywhere in the window. |
| Names | Bundle id `io.github.f8fvwgzc.argus`, LaunchAgent label `io.github.f8fvwgzc.argus.daemon`, CLI `~/.local/bin/argus`, data `~/.argus` (old `~/.lge` migrated, left as a symlink). |
| Licences | ADAR (MIT, (c) 2026 Mikel García) algorithms may be ported with a header comment and an entry in `THIRD_PARTY_NOTICES.md`; the same holds for Wake (MIT, (c) 2026 Corey Chiu). Their names and logos are not used. |

## 2. Layout of the app

Since 0.10.5 the window answers two questions in two places, and each only once: the **sidebar** says WHERE the user
works, the **tabs** over the page say WHAT of it is shown. From the left: a **rail** with the places of the app, the
**sidebar** of the chosen place, then the page, which for a project begins with its **head** and has a **list
column** where there is a list. Rows, headers and the search panel have parts that were ported from **Wake**
(https://github.com/iAmCorey/Wake, MIT); they are listed in `THIRD_PARTY_NOTICES.md`, and Wake's name, logo and
pictures are not used. The colours are Argus's own. **The app name is never drawn in the window.**

```
┌────┬──────────────────┬───────────────────────────────────────────────────────────────┐
│ ● ● ●                 │ ▯ │ shop / web  ● running                          Invite   ··· │ 48
│ ▦  │ ▦ All projects 14│ Issues 9  Chats  Reviews     Changes  Branches …          Team │ 48
│ ▥  │ ▢ shop     ● 9 ··├─────────────────────┬─────────────────────────────────────────┤
│ ⚇  │    ⑂ api       3 │ Chats Sessions Live │ ▢ Codex · shop · ● running            … │ 48
│    │    ⑂ web       4 ├─────────────────────┼─────────────────────────────────────────┤
│    │ ▢ notes        1 │ 5 wait for you  … + │                                         │
│ ☾  │ + Open a project │ Fix the flaky retr… │   what is read, text at most 720 px     │
│ ⌕  │                  │ ● Waits for you api │                                         │
│ ⚙  │                  │                     ├─────────────────────────────────────────┤
│ ●  │                  │                     │ the buttons of an issue, a message box  │ 48
└────┴──────────────────┴─────────────────────┴─────────────────────────────────────────┘
rail 48  sidebar 240       list column 320       page
```

**A project is a folder the user opened.** Nothing else is in the list: a folder Codex worked in is only offered
("Open a project"), and a worktree or a deleted folder is not. Argus finds the repositories in the folder and the
services in each repository by itself (section 4, `holds`). `scope.rs` holds the one rule for what a choice shows:

- A project shows its issues, and those of the repositories in it from the time when each was a project of its own;
  the chats, sessions and reviews of the folder and of every repository in it.
- A chosen repository or service shows what is about that folder: the folder of an issue is its service, else the
  repository its work is in, else the whole project; it shows when one of the two folders lies in the other. So an issue
  about the whole project shows with every part of it, and only what is about another part is left out.
- Changes, Branches, Worktrees, Database and Flame graph belong to one repository. While none is chosen they show the one
  that was worked in last when the project was opened, and stay with it (`AppState::stay_with_repository`); the button
  at the left of their strip chooses another.

**Only the content has a head and a foot.** The rail and the sidebar are two plain columns from the top of the window to its
end: no title, no bar, no line over them, and no bar at their foot. Every bar of the content is 48 px high
(`theme::TITLEBAR`): the top row, the tabs, the row over a list, the row with the filters, the head and the foot of a
column of the board, the buttons of an issue.

- **Rail** (48 px, `ui/rail.rs`): icons alone, each in a square of 48 px and named by its tooltip. From the top Dashboard ⌘1,
  Projects ⌘2 and Team ⌘3; at the foot light and dark, Search ⌘K, Settings ⌘, and under them the 6 px dot of the engine.
  The three buttons of macOS are 60 px wide (`parts::LIGHTS`), wider than the rail. In a window the top 48 px of the rail
  and of the sidebar are theirs, so the first row stands on the line of the tabs beside it. The line beside the rail begins
  under them: it never runs through the buttons. In full screen there are none: both columns begin at the top,
  and the first icon, the first row and the words in the top row stand on one line.
  The button for light and dark is a moon while the app is light ("Switch to dark") and a sun while it is dark. A click sets
  the opposite of what shows now and saves it as the choice of Settings > Appearance (`Appearance::switched`); a choice that
  followed macOS becomes Light or Dark.
  A 6 px dot on Projects, in the accent, says that a session, the run of an issue, a review or a chat is at work; it is
  amber as soon as a chat waits for an answer, and the tooltip says how many wait and work. Team has the amber dot while
  somebody waits to be let in, a post names the person at this computer or something else waits for them, else the dot of
  work while an agent of this computer runs in a workspace; its tooltip says what: "Tomo wants to join cart-demo", "4
  things wait for you", "1 agent works". The engine's dot is green while Argus runs, amber while it connects or while the
  proxy is being started, stopped or restarted, red when the proxy does not answer or its settings cannot be read. Its
  tooltip says what the status line of the sidebar says, and a click opens the page of Settings that puts it right.
- **The button that hides the sidebar** (⌘B) is the first thing in the top row of the content, before a slim line and the
  words that say where one is (`parts::Corner`). It has the same place on every page, 24 px from the sidebar: a page does not
  choose the margin of its bar, and no page stands in the middle of a wide window with its bar. With the sidebar hidden it stands beside the buttons of macOS, and in full
  screen where the page begins. Back and forward have no buttons: they are ⌘[ and ⌘], the side buttons of a mouse and the
  View menu. Back returns to exactly what was shown before: the place, the project and its part, the session, issue, chat or
  review, the page of Settings.
- **Sidebar** (240 px, ⌘B hides it, the rail stays; `ui/sidebar.rs`): the rows of the chosen place (table below), from the
  top. The chosen row is filled softly (`sidebar_active`) and its name is medium. Groups are divided by 16 px of room and their small
  name, never by a line: the line under the top row of the content is the only one at that height. At the very end one status line appears
  when there is something to say: "Connecting…", "Argus is not running" (with Start), a settings error, or "Update to
  0.10.6". A click on it opens the page of Settings that belongs to it.
- **Head of a project** (`ui/projects/head.rs`), over its list and its page: a row of 48 px with the button of the
  sidebar, the project, the chosen repository and service as crumbs (a click on one goes back to it), "running" or "waiting", "Invite" and the menu "…";
  a row of 48 px with the tabs. Only Issues has a number, and Team a dot while something waits there. One gap of 24 px
  stands between all of them (`TAB_GAP`): **Issues, Chats, Reviews**, what belongs to the project; then **Changes, Branches,
  Worktrees, Database, Flame graph**, what a repository has; then **Team**, the people. "All projects" has the first three
  only, and a folder without any repository no Changes, Branches or Worktrees. All nine fit in the smallest window. The window moves by the first row.
- **List column** (320 px, ⌘\ hides it): only Chats and Reviews have one. It begins with a row that says how many there
  are ("5 wait for you", "7 sessions") and has its buttons; the project is not named again. Below 1,200 px of window width
  it gives way once a chat, a session or a review is open, and ⌘\ brings it back until the app quits.
- **Page**: the rest. The pages of the Dashboard, of Team and of Settings have one bar of 48 px at their top: the place in
  words, what the page counts and its buttons. No page says what it is for. The page of an issue has no head of a project over it: it has all of the height and says itself where it belongs.

| Place | Rows of the sidebar | List column | Page |
|---|---|---|---|
| Dashboard ⌘1 | Dashboard; Activity: Sessions, Prompts; Savings: Savings, Rules, Replay, Cache; Graph: Folders | none | that page |
| Projects ⌘2 | "All projects"; the projects by name, each with its open issues and a dot while it runs or waits; the chosen one is unfolded: its services, its repositories, the services of the chosen repository, and "…" on its row; "Open a project" | Chats: a control "Chats, Sessions, Live" and the list of that kind. Reviews: newest first | the board or an issue (section 8); a chat or the page that starts one (section 14); a session; a live session; a review (section 9); a page of the repository (section 13 and below); the team (section 15) |
| Team ⌘3 | the workspaces, the chosen one with Chat (a dot while a post is not read, amber when one names the person here), Branches, Repositories and People; the requests to join with how each stands and "Stop"; "New workspace", "Join with a link" | none | that part of the workspace, or the page that makes or joins one (section 15) |
| Settings ⌘, | AI: AI providers, Skills, Code review. Projects: Board, Team link. Engine: Proxy, Codex, Tokens. App: Appearance, Updates | none | that page |

**Places.** Where the user is, is one value, `state::Place`: the place and page (`Section`), the project, the repository in
it, the service, the part of the project (`ProjectPart`: Board, Conversations, Reviews, Team), the kind of conversation
(`ConvKind`: Chats, Sessions, Live), the open issue, chat, session, live session and review, the page of the repository
(`RepoTab`), the workspace and its part (`WorkspacePart`: Chat, Branches, Repositories, People), and the page of Settings
(`SettingsPage`). Every move goes through `AppState::go`, which keeps the place that is left for Back (50 steps). The
question "is this on the screen" is asked in one place, the `shows_*` functions of `AppState`; no view compares sections
itself.

- **A click on a project** in the sidebar chooses it and stays on the tab; "All projects" shows the work of all of them. The
  issue, chat, session and review that were open are closed, and the repository and the service are forgotten. A click on
  Projects in the rail while it shows leads home, to the issues. A second click on the chosen repository or service shows
  the whole project again.
- **The number of a row** is what a click on it shows: the open issues about that folder (`Scope::open_in`).
- **The menu "…"** of a project, in its row and in its head: Invite people, Rename, Change folder, Services, Show in Finder,
  Copy path, Remove from Argus (section 4). A project that is shown and was not opened has "Open as a project", and stands
  in the sidebar as long as it is shown.
- **The tab Team of a project** shows the workspace of that project, with Chat, Branches, Repositories and People as a control
  in its strip; without one it says so and has "New workspace" and "Join with a link". It follows the project: choosing
  another one shows that one's workspace (`TeamData::lead`). **Team in the rail** has the workspaces of everybody: what was
  open there last, whatever project is chosen. "Invite" opens the link of the project's workspace, or the form for a new
  one with the repositories of the project ticked and first in the list. While the link of this computer is off the
  engine was not asked yet, and "Invite" opens the tab.
- **Projects of one name** (two clones named "repo") are told apart by the folder above each, dim, at the
  right of the row before the number: "repo  client-a", "repo  client-b". It takes as many folders as it needs
  ("one/app", "two/app"). Projects of one name in ONE folder (two neighbours the user gave the same name) have
  nothing above them that differs: they show their own folders ("api", "web"). A project whose name no other
  has shows the name alone (`sidebar::told_apart`).
  - The words are at most 84 px wide and are cut where what stays in sight differs (`sidebar::cut_for`;
    10 letters surely stay): at their front, so that the end stays ("…roject-alpha", "…project-beta"), and at
    their end only when every word begins in its own way and two of them end alike
    ("alpha-customer-project", "beta-customer-project"). A
    cut that leaves the same letters in two rows tells nothing apart. The tooltip of the row has the whole path.
  - Words that differ only in the middle read the same under both cuts; the tooltip tells them apart
    then.
- **Services**: a repository with more than 8 lists the first 8 and a row "Show all 20"; with all of them listed the row
  says "Show fewer". The service that is chosen is always among the 8 that are listed (`sidebar::listed_services`). Which
  repository shows all of them is forgotten when the app quits. Chats have no service.
- **Remembered**: the place, the part, the kind of conversation, the project, the page of the repository, the
  workspace and its part, and the window's frame (`~/.argus/desktop.json`). Settings is never the place the app
  opens on, and a key that this version does not know opens the first place. A file of 0.5.5 that
  names "board", "chat", "live", "reviews" or "projects" opens the place that took its role. Conversations opens
  on Sessions until Chats was opened once, because the list of chats starts Codex.
- **With an older engine** (rows without `opened`) every project it lists stands in the sidebar, as before 0.10.5.
- ⌘N starts a chat from every place: Projects > Chats, on the page that starts one.
- **Search** (⌘K, or its icon in the rail): a panel over the window with the tabs Sessions, Issues, Reviews,
  Projects and Ask the code. Arrow keys choose, Return opens, Tab changes the tab, Esc closes.
- **Ask the code** (the last tab): the field takes a question, the folder is chosen at the right end of the tabs
  (first the project that is open, then the folder asked about before), Return asks (`POST ask`, section 4) and the
  panel stays open.
  - Field empty: the forms as choices in two columns. A click puts one in the field with its name selected.
  - Answer: the question as understood (dim), the headline, then the groups. A group is its title, its plain count
    and, at the right, Certain, Maybe or Unknown as a small dim word, never a badge. A row is its sentence, the place
    in mono and an arrow when it has a chain; the chain opens under it, numbered, and only a step that is not certain
    has its word. The tooltip of Maybe says what the guess rests on: a name, a path, or a route that was not all read.
    The notes and what the answer was read from close it, in dim. Everything is one list with one scroll.
  - A place shows the file in the Finder: nothing is opened, because opening a script could run it.
  - Candidates are choices ("Did you mean", or the list of things a name fits). A question that is refused shows the
    reason and the forms. With a daemon that has no `ask` the tab says "Argus needs an update"; without a folder it
    leads to Folders.
- **Settings** (⌘,, the gear of the rail, "Settings…" in the Argus menu and in the menu-bar panel): a place of the
  main window, not a window of its own. The sidebar lists its ten pages in four groups, and Back and Forward work
  as everywhere. A page is its bar and cards with hairlines between their rows, at most
  720 px wide. Asked for while no window is open, it opens the main window on that page.
- **Messages** ("Saved", an error with what failed) are notices, by the one rule of "Sizes" below: 320 px wide, at
  the bottom in the middle of the content. Most pages show the card in a row of its own under the page, so it never
  covers a message box or a button; the pages of Settings and of the Dashboard show notices over the page. What
  went well goes by itself after 5 seconds; an error stays until it is closed, and that of a chat goes with the
  next try there.
- **Drag** the window by the top row of the content, the first line over what is read, or the room of the buttons of macOS; a double click
  there does what macOS does with a title bar.

**Pages**

- **Dashboard** (the whole width of the window, with the sidebar hidden too): five numbers for 24 hours, 7 days or 30 days
  (tokens saved, cached input, input, output, requests); **Activity**, the year as a map of 53 weeks with the
  streak and the busiest day, over the whole width; **Over time**, the year as weekly bars in the four colours of
  the token mix, next to the bars of the chosen range; then two columns: the last 7 days against the 7 before and
  **Projects**, and **Token mix**, **Models** and **Live now**. Projects lists as many rows as it takes for both
  columns to end at the same height. Below 980 px of content everything stands in one column. A card without data
  says so in one line; someone who has not used Codex yet sees no empty pictures. Numbers come from
  `usage/series` and `status`. Under the five numbers stands what the saved tokens come to in cost, "about 1.8%
  of cost in the last 30 days, calculated" (`proof.calculated`): the days are the daemon's, not the chosen range.
  As long as a conversation does not count all its templates for typed requests (`prompts_missing`), the daemon's
  sentence about it (`prompts_note`) ends the line, which wraps in a narrow window instead of being cut.
  In a row of numbers (`sheet::facts`, every page) the cells are equally wide, but a long number is never cut in
  the smallest window: its cell gets the width it needs and the others give it.
- **Sessions, Savings, Rules, Cache, Folders, Replay, Prompts**: the tabs of the web page
  (`.notes/map_web-ui.md`) with the same numbers, help texts and actions. Numbers that belong together share a
  cell of two lines, the second one quiet. Tables have a header line and no row or column lines. A session's
  details open as a `Sheet` at the right. A session is named by its first message on one line.
- **Savings**: under the prompt-cache numbers come three cards.
  - **Does Argus save?** answers in one sentence, then says what it rests on, then shows five metrics per
    conversation: with Argus, held out, the difference in percent with its 95% interval as a quiet second line.
    "Share held out" is set in its header; the setting has this name everywhere. The note says what a held-out
    conversation still gets. The foot says what cost is, and that it is not money.
  - **Tests** has a row for each idea the daemon sends a setting for: "Map after a compaction" (`working_map`), "Read
    several things in one step" (`batch_reads`) and "Focus line" (`focus_line`), both with Off, Test, On, "Where the
    time goes" (`profile_notes`), "Tables that exist already" (`table_notes`) and "Code that exists already"
    (`duplicate_notes`), the others with Off, Measure, Test, On. A row has what it does in one line, the modes, and
    the answer so far. When a test is `blocked` ("Add graph context" is off) its headline says so, and its modes can
    still be changed. The last three are for right answers; no row promises a saving. Settings > Tokens has a row that
    leads here.
  - **Thinking** has what Codex used to think: the tokens, their share of the output and of the cost, and how many
    for each typed message, then the daemon's sentence (`proof.thinking`).
  - The verdicts and the sentences behind them are the daemon's (`status.proof`), never the app's, so the CLI, the
    web page and the app say the same. The app adds no colour to them: an answer is not an alarm.
  - A daemon without `proof` shows the medians of both arms as before. A setting the daemon does not send has no row,
    and without any of them there is no Tests card. A metric it does not count has no row either, and without
    `thinking` there is no card for it.
- **Conversations** (a chat, a Codex session, an issue, a review; all drawn by `ui/chat.rs`): the first line over what
  is read says what it is and its state, then come the title (TITLE) and two lines of facts, each with its icon.
  Below, the text in a centred column:
  - The user's words in a `muted` bubble as they were written, long ones cut to eight lines with "Show more". Pictures
    stand over it.
  - The agent's words as plain markdown without a bubble. A link to a web page opens in the browser. A file, however its
    link is written (`src/app.py:12`, `file://…`), is shown in the Finder and never opened. Any other address is plain
    text: the words can come from a page that the agent read. The tooltip of a link says where it leads.
  - **The words of a third party** (a teammate, or a teammate's agent; `Block::Said`) stand at the left in a bubble with
    a hairline and the ground of a card, under a line with who said it ("Bat", "Bat's agent" with the mark of an agent and
    its program) and the time. The words of a person are shown as they were written. The answer of an agent is markdown.
    In both only `@name` of a member and `#name` of a branch of the workspace are links, and they lead to pages of the
    app: an address, a link or a picture a teammate wrote stays plain text, because it comes from another computer. A speaker is named once for what they say in a row; the name comes again after five minutes
    of silence, after another speaker, after a fact and under a new day. The right side stays for the person at this
    computer: an agent of this computer is at the left too, as "Your agent".
  - **How wide a box is.** The answer of an agent of the workspace takes the whole reading width, however short it is: a list
    or a block of code in it needs the room. What a person wrote stands in a box that is as wide as its longest line
    (`chat::bubble_width`, measured with the fonts of the Mac, and never more than `BUBBLE_WIDTH`), and that width is given to
    the box, with the room beside the words and the hairline. A box that is left to find its width by itself comes out a
    fraction too small, and its last word goes to a line of its own. `tests/words_in_box.rs` proves it with the real text
    system. It is a program and no test of the library, because that system is made on the main thread alone.
  - A fact that Argus wrote down (somebody joined, a task started, a branch was shared) is one slim quiet line, and a
    centred pill names the day where it changes ("Today", "Yesterday", "Dec 3").
  - What the team said since the turn before, as the agent of an issue got it (`Block::Team`), is one folded line,
    "From the team · 3 new", that opens to the text. It is never drawn as the words of the agent.
  - The work between two messages folded into one dim line ("Ran 3 commands, edited state.rs +17 −10 ›"). Open,
    each step is a line with its icon, exit code or time. A command opens again to all that the daemon keeps of it
    (one line of 300 characters) with its output, an edit to its diff, a thought to what it says under its title. Except
    for a diff it can all be selected and copied, like the words of both sides. What the user stopped or said no to says
    "stopped" or "refused" in the quiet colour, and is not counted as failed.
  - The step that runs now has three moving dots and its time. Reasoning summaries are a folded "Thought" line.
  - The view follows the end unless the user scrolled up; then "Jump to latest ↓" appears. What is read then stays at its
    place while text comes in, and when rows around it grow, come or go away.
  - The composer is a card at the bottom: a line of text, facts on the left, buttons on the right. A session and a live
    session have none, they are read only; the menu of a session that is a chat of Argus has "Open in Chat".
  - `GET live` is asked every second while Live is shown (every three for the Dashboard), and
    `GET sessions/<id>/trace?after=<seq>` every second while the session can still change. Nothing is asked
    while the window is hidden.
- **Sessions** and **Live** (Projects > Chats; `ui/projects/sessions.rs`, `ui/projects/page.rs`, `ui/live.rs`):
  the list has the sessions of the chosen project, or "All sessions", by day; for a project its menu has "Show
  background sessions". The list of Live has the sessions that run, wait or just finished, and the menu of its
  header picks which of them are listed: "All live", "Running", "Waiting for you", "Just finished". While the project
  is narrowed to a service, both lists have the sessions of that service; the head names it, and the tab Chats says
  no number, as the engine counts for whole projects. In a window of 1,200 px or more Live shows the session at the top of its
  list before one is picked; in a narrower one the content says "Pick a session", and the list gives way once one is
  picked.
- **Chats** (Projects > Chats; section 14; `ui/chats/`): a conversation the user can go on with.
  - **New chat**: the project or a folder, there or in a new worktree with the branch it starts from, what Codex may do
    (four choices, each with one sentence), and the first message. ⌘Return starts it. In a small window the chosen row
    is out of sight, so its sentence stands over Start too. The model is "As set in Codex" with its name until another
    one is chosen; when Codex's list for a ChatGPT account does not have that model, the same place says so. Where one
    of a few is chosen, here and in a question, the rows are a radio group of the library: Tab goes to the group, and
    the arrow keys choose in it.
  - **The facts** under the title: the model with its level, the tokens, how full the context is and at which size Codex
    compacts, the folder, "3 files changed" (opens Changes of its repository), and what Argus did for this chat. A chat that does not go
    through Argus, or whose commands do not run through its wrapper, says so in one quiet line with what to do.
  - **A question of Codex** is a card over the message box: the question, the reason, the whole command or change, and the
    engine's choices as buttons. It scrolls as one, and the buttons stay in sight, those of the message box too: that box
    grows to four rows while Codex asks, else to ten, and where the window has no room for all, the body of the card gives
    way. While some of it is out of sight, a quiet line over the buttons says how much is below ("4 more lines", "1 more
    question"), and a click on it shows what comes next. Where the body has fields or buttons, the line stands under it
    and not over its end: it would hide the one that has the keyboard. A long label or path has more lines, never dots:
    what is allowed is read whole. The card never takes the focus, a digit answers only while it has it, and the digit of
    a yes first shows what is below. Return sends only an answer that was typed, and the first moment after a question
    appears takes no answer. What was picked or typed waits for its question, also while another chat is read or no
    window is open. The step it is about has not begun, so the conversation shows it only after the answer.
  - **The plan** is one folded line over the box with the step that is done now; open, it is a checklist.
  - **The message box** takes text and pictures (pasted, dropped, chosen). A message stays in it until the daemon has it.
    What was not sent, with its pictures and what was picked, stays with its chat while the app runs, also without a
    window; the page of a new chat has its own (`ui/chats/draft.rs`). "Go on in a copy" takes it along, and what is
    written while a chat begins goes along into that chat when it opens.
    While Codex works it has Stop, and says that a message goes into the turn; under such a message stands that Codex reads
    it after the step it is at, until it has. What Codex may do, the model and its level are sent only when the user changed
    them; beside another model or level stands, before it is sent, that Codex then reads the chat again once, without the
    cache. A command that goes on after its turn, like a server, is named over the box with a Stop of its own; so is one
    that an agent of the chat left running, with the agent's name. The tooltip has all of them, in at most 24 lines.
  - **Codex cannot answer** (missing, too old, not signed in, starting) or the daemon has no chats: the page says it with
    what to do, and the list has nothing to add. A chat that is open in another Codex is read here, and goes on in a copy.
  - The open chat is asked for every 400 ms while it works or waits, else every 2 s; the chats in memory every 2 s while the
    window or the menu-bar panel is visible, and only after the chats were opened once: the first question starts Codex.
- **The pages of a repository** (`ui/projects/project.rs`): a strip with the repository, which is a button that chooses
  another one where the project has several, its folder and its remote, over one of five pages that the tabs pick. No list
  stands beside any of them. **Worktrees**: a map drawn
  on a canvas (the main folder, one curve per worktree in its lane colour with folder, branch, ahead/behind,
  changes and the Codex session that owns it), then rows of two lines with "Show its changes", "Reveal in Finder"
  and "Copy path". **Branches**: the lane graph (a port of ADAR's `computeGraph`), with commits made by Codex
  marked; date, author and SHA appear as the width allows. **Changes** (its key in the preferences is
  `review`): a worktree against the merge base with the default branch, files left and diff
  right, one above the other when the page is narrower than 600 px. Opened from a chat or an issue it shows the
  worktree their folder is in; when there is none it says so, without the changes of another one. Its card ends
  with Commit, Push and Create pull request, each only while there is something to do for it. A click opens a dialog
  (640 px, "Sizes" below) that names the branch and says what git will do; only the button of the dialog does it.
  What was typed in a dialog waits for the step while the app runs, also without the dialog and the window. **Database** (key
  `tables`) and **Flame graph** are full pages (section 13).
  - A project the user made of a plain folder is no git repository: Worktrees, Branches and Changes then say "Not a
    git repository" in one sentence and ask git nothing; Database and Flame graph stay. When the folder of such a
    project is gone, all five say "The folder of this project is gone".
- **Full pages** (the pages under Dashboard but its opening page; `ui/sheet.rs`, `ui/cache.rs` is the pattern):
  - One row of three to five numbers over the whole width, then the cards.
  - Only the page scrolls, never a card in it. Scroll bars show while something scrolls, not at rest.
  - A card is as tall as its content, and a table as tall as its rows. A long table shows what fits the window
    and "Show all 50". The columns share the width, and names get the most of it.
  - Two cards stand next to each other when the page has the width both need (`Pair`), else one under the other.
- **Nothing chosen**: a card in the middle (at most 360 px): an icon in a circle, a title, one sentence.
- **Menu-bar panel** (360 px, `WindowKind::PopUp` under the status item, closes when it loses the focus): the
  proxy's state with Start or Stop, "Saved in today's sessions" (removed less added, each session with all its days; "Added in
  today's sessions" when Argus added more) and sessions finished, the chat that waits for an answer (several share the row),
  what waits in a workspace ("Tomo wants to join cart-demo", "4 things wait for you"; a click opens the workspace), the agents of
  this computer that work for one ("1 agent works", with Stop, which stops them all), the projects last used with their dots (five, three beside one such row and two beside both), then a 44 px bar with "Open Argus",
  an update and "…". While a member asks for a copy of a repository, the card with the answers stands there (section 15),
  since somebody waits at another computer; the numbers of today and the projects give it their room. The status item is
  an eye as a template image. If the panel cannot be placed, the item falls back to an `NSMenu` with the same commands.

### Design system (binding for every screen)

Colours, type, spacing, radii, motion and fixed widths are constants in `theme.rs`; a `Palette` is read through
`theme::palette(cx)`. Rows, headers, badges, cards and empty states are built once in `ui/parts.rs` and
`ui/widgets.rs`. Views never use a raw hex or a font size that is not there.

**Colour.** Grey and navy, and the eight colours of the statuses. In light the pages, the sidebar and the rail are white,
and a few light greys fill what is chosen, a quiet button and a column of the board; in the dark the sidebar and the rail
are one ground, a soft step darker than the page. A slim light line stands between the columns. Light is the default; dark or "follow the system" in Settings. Every field of
`Palette`, with the values of `theme.rs`:

| Role | Light | Dark | Use |
|---|---|---|---|
| `window` | `#ffffff` | `#111318` | full pages, the header over what is read |
| `surface` | `#ffffff` | `#171a21` | what is read, cards, tables, menus, dialogs |
| `rail` | `#ffffff` | `#0f1116` | the rail |
| `sidebar` | `#ffffff` | `#0f1116` | the sidebar |
| `sidebar_ink` | `#3c3d42` | `#c6cad3` | text of its rows |
| `sidebar_line` | `#e7e7eb` | `#20232b` | the line right of the rail and of the sidebar |
| `sidebar_active` | `#efeff1` | `#1e222b` | its selected row, a soft fill (hovered: 55%) |
| `sidebar_active_ink` | `#0f1320` | `#f3f4f7` | text of the selected row |
| `list` | `#ffffff` | `#0f1115` | the list column |
| `list_hover` | `#f6f6f8` | `#1a1d24` | a row of it under the pointer |
| `list_active` | `#efeff1` | `#1c2740` | a selected row outside the sidebar |
| `hairline` | `#e7e7eb` | `#262931` | 1 px lines: under a strip, around a card, a chip and a column of the board, under the head of a column |
| `line_strong` | `#d6d6db` | `#353945` | borders of inputs and message boxes; a board card under the pointer |
| `muted` | `#f2f2f5` | `#20232b` | badges, the user's bubble, icon circles, empty tracks |
| `hover` | `ink` at 3.2% | white at 4% | a row under the pointer on any surface |
| `fill` | `#f2f2f5` | `#1f222a` | quiet buttons, the search field |
| `fill_hover` | `#eaeaee` | `#292d37` | the same under the pointer |
| `fill_active` | `#dddde2` | `#333845` | the same while pressed |
| `ink` | `#0f1320` | `#eceef2` | text |
| `dim` | `#5f6067` | `#a0a6b4` | everything that is not the main text |
| `icon` | `#7b7c84` | `#6e7583` | an icon at rest: in the rail, next to a row. Never text |
| `accent` | `#1f3a6e` | `#8aa6e6` | navy: links ("New issue" at the foot of a column, "Clear"), the running dot, the line of the chosen tab, progress, the border of a field that has the focus, a filter that is on |
| `accent_hover` | `#2a4a88` | `#9db5ec` | a link under the pointer |
| `accent_active` | `#172d57` | `#7794d8` | a link while pressed |
| `accent_soft` | `accent` at 9% | `accent` at 16% | a place something can be dropped on; the ground of a filter that is on and of a link of a column under the pointer |
| `on_accent` | `#ffffff` | `#0b1020` | text on the accent, on `bad` and on `navy_grad` |
| `primary` | `#1f3a6e` | `#8aa6e6` | the main button: navy, the light navy in the dark (the accent, step for step); what the library colours like it (a ticked box, a switch that is on) |
| `primary_hover` | `#2a4a88` | `#9db5ec` | the main button under the pointer |
| `primary_active` | `#172d57` | `#7794d8` | the main button while pressed |
| `on_primary` | `#ffffff` | `#0b1020` | text on the main button: white, dark in the dark |
| `page_grad` | `#ffffff` | `#151922` to `#11141a` | the 48 px strip over the content, from its top to its line |
| `column` | `#f6f6f9` | `#0d0f13` | the pale ground of a column of the board, at its head |
| `board_grad` | `column` to `#fafafc` | `column` twice | the ground of a column, from its head to its foot |
| `navy_grad` | `#243760` to `#10151f` | `#8aa6e6` to `#5f7cc6` | bars of progress: the bar of a card whose run goes on, the bar of the tasks |
| `status` | `#7d8390 #1f3a6e #3366f0 #0f8f94 #18794e #b87503 #c62a32 #8b4fd0` | `#8b92a0 #8296c4 #4c8dff #2db6c8 #56c789 #d9a741 #ff7a70 #b58cf0` | the eight colours a status of a board can have: grey, navy, blue, teal, green, amber, red, violet; as a dot |
| `status_text` | `#596070 #1f3a6e #2553d4 #0a6c70 #146c45 #8a5200 #b4232b #7440b8` | `#a3a9b6 #9db0dc #7aa9ff #4cc6d6 #6fd29b #e0b455 #ff8f86 #c3a1f4` | the same eight as a step that is read: the words of a status chip, the number in the count box of a column |
| `status_soft` | `status` at 14% | `status` at 18% | the same eight as a soft tint: the count box of a column |
| `success` | `#18794e` | `#56c789` | exit code 0, added lines, finished work |
| `warn` | `#9a5b00` | `#d9a741` | something waits for the user |
| `bad` | `#c62a32` | `#ff7a70` | what failed, a button that deletes |
| `model` | `#b4532f` | `#d97757` | the outline of the model's badge |
| `lanes` | `#7a8dff #2db6c8 #c98a2e #3aae8c #b05ce6 #e4739e` | the same | series, and the lanes of the branch graph |
| `mix` | `#3366f0 #1ba3a8 #d98a1f #a45ad6` | `#5b86f7 #1ba3a8 #c9821f #a45ad6` | the token mix: cached input, fresh input, output, thinking |

- All greys have one cool hue. Every text colour has a contrast of at least 4.5 on the grounds it is used on, and
  what is seen and not read (an icon, a dot, a bar of progress, the main button) at least 3; a line between two
  columns stays between 1.1 and 1.6, so it is there and light. All three are tested in `theme.rs` for both modes,
  with the stops of the gradients as grounds.
- The regions: in light the page, the sidebar and the rail are white. In the dark the sidebar and the rail are one ground,
  a soft step below the page (a contrast between 1.01 and 1.06, tested), because the buttons of macOS lie over both. They
  are divided by lines of 1 px and never by a shadow.
- There are three text colours: `ink`, `dim` and `accent`. Words take another colour in two cases only, and in
  both the colour says what state they are in:
  - The words of a chip that says a status, and the number in the count box of a board column, take the text
    step of that status' colour (`status_text`, at least 4.5 on a page, a card, a column and on its own tint,
    tested for both modes). State is a dot and a word, never a filled badge: a chip is outlined, and the only
    tinted grounds are the count box of a column (`status_soft`, a contrast between 1.1 and 1.6 to the column,
    tested) and the marks of a proposal.
  - The words of something that failed take `bad`, the words of something that waits for the user take `warn`
    ("Not saved"), and what was added and removed takes `success` and `bad`: the counts of the lines of a diff,
    and the words that come and go in a proposal for a task (section 8, "The marks of a proposal"). The colour
    never says it alone: a failure has its sentence, a count its sign, and a marked word a line under or
    through it.
- The main button is navy with white text, and the light navy with dark text in the dark: `primary` is the
  accent and its steps (under the pointer, while pressed), which a test holds. The library's main button, and
  what it colours like it (a ticked box, a switch that is on), take `primary`; its links, its progress and the
  border of a field that has the focus take `accent`.
- A link, such as "New issue" at the foot of a column, takes `accent`; under the pointer `accent_hover` on
  `accent_soft`.
- A gradient is made with `theme::gradient(angle, stops)`, in Oklab, with the angle as in CSS (180 runs from the
  top to the bottom). Only an element of the app takes one; the library's controls take plain colours.
- A status stores the name of its colour (`StatusColor`: `grey`, `navy`, `blue`, `teal`, `green`, `amber`, `red`,
  `violet`), never a value, so both modes and the contrast test keep working. A name this version does not know
  is drawn grey (`Palette::status_named`). `Palette::status_tone` and `status_tone_named` give the three steps of
  one colour together (`StatusTone`: `dot`, `text`, `soft`).
- The token mix is always shown with its names. The tokens are called thinking; reasoning is the word for the
  level. A count in a list or a header is a plain number; the count of a board column stands in a small box with
  the soft tint of the column's colour.

**Type.** SF Pro (`.SystemUIFont`); SF Mono, or Menlo, for paths, ids and code.

| Token | Size | Weight | Use |
|---|---|---|---|
| `TITLE` | 22 | 600 | page titles, the title of what is read, big numbers |
| `HEADING` | 16 | 600 | the sidebar's title, dialogs, supporting numbers |
| `BODY` | 14 | 400, titles of rows 500 | rows, buttons, inputs |
| `CAPTION` | 12 | 400 | explanations, sub rows, table cells |
| `LABEL` | 11 | 400, 500 | metadata, counts, group heads, axes |
| `MONO` | 12 | 400 | paths, ids and code |
| `MESSAGE_USER` / `MESSAGE` | 13.5 / 13 | 400 | conversations, with 1.85 / 1.9 line height |

Numbers use tabular figures. Sentence case everywhere. Cut text ends in "…", and the whole of it is in a
tooltip. A file in a list has its name first and its folder after it, dim: the folder is cut, not the name.
On the card of a question nothing of a path is cut.

**Spacing** in steps of 8 px, with the half step 4 inside small things and 12 inside cards: `XS` 4, `SM` 8, `MD` 12,
`LG` 16, `XL` 20, `XXL` 24; `ICON_GAP` 6 between an icon and its text everywhere. Heights and the heights of lines are
divisible by 4. There is more room between two groups than inside one: distance says what belongs together before any line
does, and a line is 1 px. Pages have 24 px at the sides, the list column 16. The reasons, with the sources that were read for
them: a step of 8 gives few values that look alike and no split pixels
(https://www.designsystems.com/space-grids-and-layouts/); distance makes groups
(https://www.nngroup.com/articles/gestalt-proximity/); a sidebar has few levels, and the selection stays marked in every
column that leads to what is read (https://developer.apple.com/design/human-interface-guidelines/sidebars and
…/split-views).

**Radius.** `RADIUS_BADGE` 6 for chips; `RADIUS_BUTTON` 8 for buttons and inputs, which the library's controls
take; `RADIUS_ROW` 9 for rows, boxes inside a page and the buttons of the rail; `RADIUS_BOARD_CARD` 10 for a card in
a column of the board; `RADIUS_COLUMN` 12 for a column of the board; `RADIUS_CARD` 14 for panels, dialogs and cards.
A chip has one shape everywhere (`parts::chip_box`): `CHIP` 22 px high, radius 6, `LABEL` medium on one line. A
badge (`parts::badge`, `parts::outline_badge`), a pill (`widgets::pill`), the chip of a status
(`parts::status_chip`) and a filter of the board are made of it; only ground, border and colour differ. A dot that
says a state or a status has one size: `DOT` 6 px (`parts::dot`, `widgets::state_dot`). A button with words in the
head of a page is made with `parts::head_button` (`BUTTON` 28 px high, radius 8, its icon through
`parts::head_icon`), an icon alone in a head with `parts::icon_button` (28 px square): the size of a head's
buttons is set there and nowhere else. An icon alone in a row is 24 px square (`BUTTON_SMALL`).

**Buttons**: three heights, 24, 28 and 32, and one radius: see "Sizes" below.

**Icons** (`ui/icons.rs`): Lucide only, as thin lines of one weight. Lucide draws on a 24 px grid with a line of
2; Argus draws a line of 1.5 (`icons::STROKE`). An icon drawn at 12 px or smaller keeps the line of 2, because 1.5
is less than one pixel of a plain screen at that size: take it from `icons::dense::…`, or `icons::dense_kit(…)`
for an icon of the library's bundle. `icons::Assets` serves the library's bundle with the line of 1.5, so the icons
inside its own controls have the same weight; it stands in place of `gpui_kit_assets::Assets` wherever an app
context is made.

**Shadow.** None on content at rest: regions, columns, cards and chips are told apart by a 1 px line and by
their ground. Menus, dialogs, the search panel and the floating panel of an issue have one; a card of the board
has one only under the pointer and while it is dragged, and the approved plan of an issue has one while it goes
up into the head (section 8).

**Motion**: the lengths, the ways and what "Reduce motion" does: see "Motion" below.

**Window.** `WINDOW_DEFAULT` 1360×840 when it opens for the first time (three columns of a board show, and a part of the next), `WINDOW_MIN`
1080×640. A full page is `page_width(window)` wide, what the rail, the sidebar and its own two sides of 24 px leave: 744 px
in the smallest window (`PAGE_MIN`; no table and no row of numbers may be wider), 1,024 px in the default one. Below
`LIST_GIVES_WAY` 1,200 px the list column gives way to what is open. Text is at most `READING_WIDTH` 720 px wide.
Native full screen (green button, ⌃⌘F). Keys: ⌘1 Dashboard, ⌘2 Projects, ⌘3 Team, ⌘, Settings, ⌘K search,
⌘N a chat, ⌘[ ⌘] back and forward, ⌘B (and ⌃⌘S) the sidebar, ⌘\ the list, ⌘R refresh, ⌘W closes the window, ⌘Q
quits, Esc closes what is open. The View menu has the same places and commands. In a dialog Return presses the
button that has the focus. "Post to GitHub" begins at Cancel, a step of git (Push, Commit) at its button. In a
question Return presses the main button, unless that button deletes: then Return does nothing ("Sizes" below).

**States.** When the daemon lacks something the app needs, every page says the same: "The Argus engine is older than this app. Choose
Set Up Argus… in the Argus menu to update it." Every region has loading (skeletons in the final shape), empty (one sentence and the action that
fills it) and error (what failed) states. After an outage the last numbers stay.

**Smoothness.** HTTP and the CLI run on the background executor; a poll notifies only when its answer changed;
long lists use `uniform_list`, `v_virtual_list` or `DataTable`; while every window is hidden only the 3 s status
poll of the menu-bar panel runs.

#### Sizes

One set of sizes for everything that lies over a page, and for every button. The numbers are constants in
`theme.rs`; the shapes are made in ONE file, `ui/overlay.rs`, and no other file writes the width of a dialog or of
a sheet, or the height of a button in one.

**Dialogs** sit in the middle of the window, over a dimmed page.

| Width | Constant | Use it for | In the app |
|---|---|---|---|
| 360 | `DIALOG_SMALL` | a question with two buttons | every question: remove a project; delete an issue, a context, a graph, a review, a profile, a key; stop Argus; re-enable a rule; of the team: open a teammate's branch in a worktree, leave a workspace, remove a member, reset the identity |
| 480 | `DIALOG` | a form with a few fields | Open a project, Rename, Change folder; of the team: New workspace, Rename workspace, Join a workspace, Admit, Invite, My agent, Add repositories, Share a branch |
| 640 | `DIALOG_LARGE` | a list, or a long text | Services, a context, a step of git, Post to GitHub; the search panel |

- A dialog has a title, a body and a foot. The body scrolls inside when it is long; the title and the foot stay.
  The scroll bar shows while somebody scrolls.
  A dialog is at most 600 px high, and never higher than the window less 16 px over and under it: in the smallest
  window (640 high) the whole dialog is in view.
- The buttons stand in the foot at the bottom right: Cancel, then the main one, 8 px apart, each 32 high
  (`BUTTON_LARGE`). After the request went out Cancel says "Close". Something else the dialog can do, which is
  not its main button, stands at the left of the foot ("Find again", "Delete context"). When that deletes, it
  only opens the question: a button that changes its own words for a second click would be pressed twice by a
  double click.
- Esc cancels. A form also has a close button at its top right. A click beside a form does not close it: what
  was typed would be lost.
- A question (`overlay::Question`) has no close button and is not closed by a click beside it: it is answered.
  Return presses its main button, unless that button deletes.
- A button that deletes, removes or cannot be undone is red, says what goes ("Delete graph", "Remove project",
  never "Delete" or "OK" alone), and is never what Return presses.
- The search panel takes the large width and keeps its own place, 72 px under the top edge: it grows downwards
  while its list fills.

**Sheets** come in from the right edge, under the top row of the content, down to the end of the window.

| Width | Constant | Use it for | In the app |
|---|---|---|---|
| 320 | `SHEET_NARROW` | a few facts about what is chosen | none yet as a sheet; the panel at the right of the chat of a workspace is this wide (section 15) |
| 480 | `SHEET` | one thing to read and to change | a task of the plan of an issue |
| 640 | `SHEET_WIDE` | a long text | a session with its requests, a prompt before and after |

- Every sheet is made with `overlay::sheet` and one of its three widths (`Side::Narrow`, `Standard`, `Wide`).
- The page behind a sheet is not dimmed and stays in use: a click on another row of the list shows that row in
  the sheet. This holds for every sheet.
- Esc closes it, and the close button at its top right. Its title is one line; a cut title has the whole of it as
  its tooltip. Buttons at its foot are 32 high, as in a dialog.
- A page that has the room keeps it free beside the sheet: the page of an issue does so in a window of 1,200 px
  or more, so the list of tasks and the buttons under it stay in view. In a narrower window the sheet lies over
  the right part of the page.

**Notices** tell what happened. One rule for all of them:

| | |
|---|---|
| Width | 320 (`TOAST_WIDTH`) |
| Place | at the bottom, in the middle of the content (what is right of the sidebar and the list) |
| Goes by itself | after 5 seconds, when it says that something went well or only tells something |
| Stays until it is closed | a failure, a warning, and whatever leaves something to do |
| Lines | at most two when it goes by itself, the rest in its tooltip; all of its text when it stays |
| At once | the card of the page, and over it at most three notices |

There are two ways to show one, with the same look (the ground of a card, a hairline, radius 14, text of 12 px in
the colour of its tone):

- `AppState::say(text, tone)` shows the card under the page: a line of its own at the foot of the content, so it
  never covers a message box or a button. A newer message takes the place of the one before. It fades in.
- `overlay::Notice` lies over the page, for a page that tells more than one thing at a time (the pages of
  Settings and of the Dashboard). While the card shows, the notices stand over it, never on it.

Something that needs a decision is never a notice: it is a question, or a line in the page with its button.

**Buttons** have three heights and one radius, 8 (`RADIUS_BUTTON`).

| Height | Constant | How | Where |
|---|---|---|---|
| 24 | `BUTTON_SMALL` | `.small()`; `.dense()` in a table whose text is 12 px; `parts::row_button` for an icon alone | in a row, a card, a list, a bar inside a page; an icon alone in a row |
| 28 | `BUTTON` | `parts::head_button`, `.head()`; `parts::icon_button` for an icon alone | in the head of a page or of a list: every button there, with words or without; the icons in the head of a sheet and of the panel of an issue |
| 32 | `BUTTON_LARGE` | `overlay::button` | in a dialog and at the foot of a sheet |

A button that is an icon only has a tooltip that says what it does, and is at least 24 by 24, also where its icon
is 12 (`.dense_icon()`). No button is lower than 24. The same holds for a mark that is clicked and has no
words: a colour of a status in Settings > Board is a ring of 18 in a room of 24 by 24, and the room takes the
click.

#### Motion

Seven lengths. The first three are also the lengths of the library's own controls. What moves from one place of
a page to another (the approved plan of an issue, the panel that grows out of its chip) is built in ONE file,
`ui/motion.rs`.

| Length | Constant | When |
|---|---|---|
| 120 ms | `MOTION_FAST` | a control answers: a hover that fades, a mark that appears |
| 180 ms | `MOTION` | a place comes in; a dialog comes in |
| 280 ms | `MOTION_SLOW` | a panel slides |
| 420 ms | `MOTION_SPRING` | nothing since 0.7.0: the floating panel of an issue slid in on the spring in 0.6.0. The value and `theme::spring()` are kept |
| 240 ms | `MOTION_IN` | what lies over a page comes in: the card of a message, the panel of an issue out of its chip, the message box of an issue after the approval |
| 150 ms | `MOTION_OUT` | it leaves, faster than it came: the panel of an issue back into its chip |
| 400 ms | `MOTION_MOVE` | a large part of a page moves to another place and stays in view: the approved plan of an issue goes up into the head |

Three ways to move, each a curve from 0 to 1 over the length:

| Way | Function | Curve | When |
|---|---|---|---|
| in | `theme::ease_enter()` | Bezier (0, 0, 0.38, 0.9): fast at first, slower at its place | something comes in |
| out | `theme::ease_leave()` | Bezier (0.2, 0, 1, 0.9): slow at first, then fast | something leaves |
| move | `theme::ease_move()` | Bezier (0.2, 0, 0.38, 0.9): slow, fast, slow | something goes from one place to another |

Beside them: the content of a place fades in over 180 ms with `ease_out_quint`, once for each place
(`theme::enter`, keyed by `Place::enter_key`) and never when a poll answers. The running dot breathes only while
it is visible. The card of a message fades in over `MOTION_IN` on `ease_enter`, without moving.

What comes in fades, or moves a short way (a dialog a few pixels, a notice less than 100, the message box of an
issue 96). Two things go from one place to another, both on the page of an issue (section 8): the approved plan
goes up into the chip of the head, once, and the panel grows out of that chip and goes back into it. GPUI cannot
make a box smaller with what is in it, so what moves is a box whose place, width and height change while what
it carries keeps its width and is cut at the box's edges (`motion::fly`, `grow`, `shrink`); what leaves is drawn
until its way has ended (`motion::Leaving`). On its way a box takes no clicks. What leaves is whole for two thirds
of its way and fades in the last one; what comes has faded in after the first third.
Leaving is shorter than coming. Nothing moves when a poll answers.

A movement belongs to the moment of its click and does not outlive it. Each part is started by a click and ends
by its own length; all of it is forgotten when the page is left, when another issue is opened and when the
engine refuses the start (`issue::Moves`). What follows another movement (the message box and the panel after
the plan has gone up) plays only when that movement ended at most 400 ms ago, so a page that was not drawn
meanwhile shows itself as it is. A later visit of a page never plays the way in again.

**Reduce motion** (macOS, Accessibility, Display): what would come in once is shown at its end at once, with
no fade and no slide; what repeats stands still at its start. So nothing pulses, a place, a dialog and a message
are there at once, and the moving bar of a board card stands still in the middle of its track. The movements of
`ui/motion.rs` do not move then: what leaves fades where it stands and what comes fades in at its place, each in
120 ms at most (`motion::REDUCED`), so the approved plan fades on the page, and the message box and the panel
fade in where they belong. The order of things does not change with it, and a notice stays its 5 seconds.

**What the library decides** and the app cannot set without changing it: a dialog comes in over 180 ms and is at
most as high as the window less 16 px over and under it; a sheet slides over 150 ms; a notice slides in over 400 ms
and out over 200, has a shadow, and shows its close button only under the pointer, 20 px and without a tooltip;
the close button of a dialog and of a sheet has a name for a screen reader, and no tooltip.

## 3. Module map (`desktop/src`)

| File | Owner wave | Content |
|---|---|---|
| `main.rs`, `lib.rs` | foundation | `main.rs` only calls `argus_desktop::app::run()`; `lib.rs` declares the public modules (the crate is a library plus a thin binary, so tests and later waves reach every module without dead-code allowances) |
| `app.rs` | foundation | bootstrap, menus, key bindings, activation policy, quit mode, `ARGUS_*` development switches |
| `log.rs` | foundation | stderr logging (`info!`, `debug!` with `ARGUS_LOG=debug`); counts and timings only, never prompts or paths |
| `tray.rs` | foundation | `NSStatusItem`, menu fallback, channel into gpui (from `.notes/tray-spike-src`) |
| `panel.rs` | foundation | menu-bar popup window |
| `theme.rs` | foundation | the tokens of section 2 (colours, type, spacing, radii, widths, motion, gradients, the colours of a status), the gpui-component theme set to them, light/dark/system |
| `api/mod.rs`, `api/client.rs` | foundation | HTTP client: `/health` negotiation (`api` field, else `/lge/api`), GET/POST/DELETE, JSON with `preserve_order`, no `Origin`, `content-type: application/json` on every POST |
| `api/models.rs` | foundation | serde types for every endpoint (all fields `#[serde(default)]`, tolerant of missing keys) |
| `api/projects.rs`, `api/board.rs`, `api/reviewer.rs`, `api/providers.rs`, `api/ask.rs` | foundation | serde types for the endpoints in sections 4, 8, 9 and 10 |
| `api/schema.rs`, `api/profiles.rs` | projects UI | serde types for the endpoints in section 13 |
| `api/local.rs` | providers | serde types and paths for the models on this computer (section 10) |
| `api/chat.rs` | chats | serde types, bodies and paths for the endpoints in section 14 |
| `api/team.rs` | team | serde types, bodies and paths for the endpoints in section 15; reads and writes a time of the contract (`unix_of`, `rfc3339`) |
| `cli.rs` | foundation | finds the CLI (`~/.local/bin/argus`, then `~/.local/bin/lge`, then a path from settings) and runs subcommands with `--json` on the background executor |
| `state.rs` | foundation | `AppState` entity: polling (status 3 s, projects 5 s while visible), last-good snapshot, errors, seen-marks, prefs (`~/.argus/desktop.json`); where the user is (`Place`, `Rail`, `Section`, `ProjectPart`, `ConvKind`, `RepoTab`, `WorkspacePart`, `SettingsPage`), the history of places, and the `shows_*` questions |
| `ui/shell.rs` | foundation | the window: rail, sidebar, list column and content, which view a place shows, the fade of a place that comes in, the message card |
| `ui/overlay.rs` | foundation | everything that lies over a page, in one set of sizes ("Sizes" in section 2): the dialogs (`open`, `inside`, `foot`, `button`), a question (`Question`), a sheet at the right edge (`sheet`), a notice (`Notice`, and the words of the message card), and the heights of a button (`ButtonHeights`) |
| `ui/motion.rs` | foundation | movement between two places of a page ("Motion" in section 2): where an element was drawn last (`Seen`, `watch`), a way between two places (`Route`, `Pin`, `slot`), a box that goes along it (`fly`: gone at its end; `grow`, `rest`, `shrink`: the panel out of a chip and back), what leaves and is still drawn (`Leaving`, `still_leaving`), and the short fade that takes their place with "Reduce motion" (`REDUCED`) |
| `ui/rail.rs` | foundation | the rail of icons: the four places with their dots, the button for light and dark, Search, Settings, the dot of the engine |
| `scope.rs` | foundation | the chosen project, repository or service, and what it shows: issues, sessions, numbers (section 2) |
| `ui/projects/head.rs` | projects UI | the head of a project: crumbs, state, Invite, "…" and the tabs |
| `ui/work.rs` | foundation | what the tabs Issues, Chats and Reviews show: the board or an issue, a chat, a session, a live session or a review, each view made when its part is shown and kept |
| `ui/sidebar.rs` | foundation | what the sidebar lists for each icon of the rail, the menu of the chosen project or of the workspace, and its status line |
| `ui/parts.rs` | foundation | the parts every page is built of: sidebar rows, the buttons of the rail, the strip over the content with the place in words, page and reader headers, the buttons of a head (`head_button`, `icon_button`), list rows, the one chip shape and the one dot, badges, cards, empty states |
| `ui/search.rs`, `ui/ask.rs` | foundation | the ⌘K panel, and its tab "Ask the code" |
| `ui/reader.rs` | conversations | the header over a conversation and its facts |
| `ui/widgets.rs`, `ui/icons.rs` | foundation | shared pieces: rows, state dot, section header, empty state, number/byte/percent/time formatters (ported verbatim from the web page's JS); the Lucide icons the default bundle lacks |
| `ui/overview.rs`, `ui/charts.rs` | foundation | the dashboard of section 2; the map of a year, weekly bars, the bars of a range, the token mix |
| `ui/chat.rs`, `ui/chat/post.rs`, `ui/composer.rs` | conversations | the chat transcript every conversation uses (blocks in, rows measured lazily, follows its end); how a post of a workspace is drawn in it, with its names as links and the links under an answer; the message box |
| `ui/transcript.rs` | conversations | a Codex session as that transcript: fetches its trace, turns events into blocks |
| `ui/items.rs` | conversations | the items of a review, an issue or a chat (sections 9, 11 and 14) as that transcript: steps folded, a run as one quiet line, what the team said as one folded line (section 15) |
| `ui/live.rs` | conversations | the Live list with its menu of what is listed, and the selected session |
| `ui/chats/mod.rs`, `data.rs`, `list.rs`, `start.rs`, `page.rs`, `words.rs` | chats | section 14: the view of Conversations > Chats; the chats and every change to them (one entity, shared with the menu-bar panel); the list; the page that starts a chat; the open chat; states, facts and groups in words |
| `ui/chats/follow.rs`, `question.rs`, `model.rs`, `pictures.rs`, `draft.rs` | chats | what of a chat is here already and what to ask for; the card of a question and which key answers; the buttons of access, model and level, and what of them is sent; the pictures of a message; what was typed and not sent |
| `ui/team/mod.rs`, `page.rs`, `start_page.rs` | team | section 15: the view of Workspaces; the frame its pages stand in (the strip, the lines under it, the menu of a workspace, the parts the pages share) and which state it is in (`shape`); the page without a workspace |
| `ui/team/chat_page.rs`, `branches_page.rs`, `repositories_page.rs`, `people_page.rs` | team | section 15: one page for each part of a workspace, a view of its own each |
| `ui/team/channel.rs`, `names.rs`, `message_line.rs`, `ask_menus.rs`, `ready_card.rs`, `lines.rs` | team | the parts of the chat: the posts as rows of the transcript with what an answer belongs to and what it did; the names in a text (`@`, `#`) as the engine reads them; who will answer the text in the box, in one line; the menus "Ask an agent" and "Branch"; the card "Finish on this computer"; the lines under the strip |
| `ui/team/agent_words.rs`, `agent_card.rs`, `agent_form.rs` | team | every sentence about an agent (the button of the strip, the own state, a run that ended, what stands beside a name, the rows over the message box); the card "My agent" of People; the dialog that says what it may do |
| `ui/team/core_words.rs`, `core_cards.rs` | team | section 15, "The computer that has the code": every sentence about agents of members that work on another computer, seen from both sides; the card that asks the person of this computer, and the line of an agent that works here, with Stop |
| `ui/team/link_words.rs` | team | what is said while the computers do not find each other: another network, nobody else there, a request to join that nobody answers, what keeps the others out |
| `ui/team/branches/`, `changes.rs`, `pull.rs`, `new_branch.rs` | team | the branches of a workspace: the list, one branch with who works in it, the changes of one member or of all, a pull request, a new branch |
| `ui/team/panel.rs`, `members.rs` | team | the panel at the right of the chat, built of the words of the pages; what the admin may change of a member, and the words for it |
| `ui/team/data.rs`, `calls.rs`, `words.rs`, `samples.rs`, `samples_work.rs`, `samples_core.rs` | team | what the engine says about the link, the workspaces and their channels, and every change to them (one entity, shared with the sidebar and the rail); one call for each line of the contract; what the pages say, worked out from the answers; the sample answers of the fixture switch, with what the writes do to them |
| `ui/team/dialogs.rs`, `forms.rs`, `form_parts.rs`, `new_form.rs`, `join_form.rs`, `repo_form.rs`, `invite.rs`, `share.rs` | team | section 15, "The dialogs": the one way to every dialog of the team (`Ask`, `open`) and its questions; Rename and Admit; the fields several forms have (the own name, the address, the folders); New workspace; Join; Add repositories and Rename a repository; the link and the code of an invite, held by that dialog alone; which branch to share |
| `ui/team/link_page.rs` | team | Settings > Team link: the switch, the address, the port, the name, the fingerprint, the workspaces, what leaves this computer, Reset identity |
| `ui/team/overlap.rs` | team | the files of the open issue that a teammate changes too: who asks and when, the words of the line, the line on the issue's page |
| `ui/board/mod.rs`, `data.rs`, `columns.rs`, `card.rs`, `filter.rs`, `context.rs` | board | section 8: the view of Projects > Issues; the board's data, the columns of each project and every change to an issue or a context; the head, the filter row and the columns; a card; what narrows the board; the dialog of a context |
| `ui/board/issue.rs`, `conversation.rs`, `panel.rs`, `plan.rs`, `stages.rs`, `then.rs`, `talk.rs`, `pending.rs`, `place.rs`, `after.rs` | board | section 8, the page of an issue: `issue.rs` is the header strip, the page before the plan is approved and the plan on its way up into the head at the approval; `conversation.rs` the bar at the foot of a plan, the conversation with its message box and the line of the queue over it; `panel.rs` the chip of the plan in the header and the floating panel that grows out of it; `plan.rs` the list of the tasks with their boxes and marks, and the one box for all; `stages.rs` the four stages, `then.rs` the words of the group "Then"; `pending.rs` knows which answers count while something is on its way, `place.rs` is the branch and worktree of an issue, `talk.rs` follows what is said in it, takes along what a model proposes for a task, and draws a task the queue sent as a marker row, `after.rs` keeps what is known of an issue's work after its run and says when the engine is asked |
| `ui/board/task_sheet.rs` | board | section 8, the sheet of one task at the right edge: the tabs Task and Whole plan, the fields with Save and Discard and whose words they hold when the task changes elsewhere (`news`), what was typed and not saved for each task, "Your ideas" and the request to a model to rewrite the task, its proposal with Reject, Edit first and Accept, a proposal that is out of date, and the read-only view of a task that is done or at work |
| `ui/board/marks.rs` | board | section 8, the marks of a proposal: two texts compared word by word, and character by character where a script puts no spaces between its words (`diff`: what stays, what goes, what comes), and drawn as one text with its marks (`text`); no colour of its own, only values of the palette |
| `ui/board/statuses.rs` | board | Settings > Board: the statuses of a project's board |
| `ui/board/engine_samples.rs` | board | tests only: the answers an engine of 0.6.0 gave over HTTP, kept in `desktop/fixtures/engine/` with invented folders, read with the app's own types and written again, so that a key the types drop is seen |
| `ui/reviewer/mod.rs`, `data.rs`, `list.rs`, `start.rs`, `chat.rs`, `claims.rs`, `github.rs`, `settings.rs` | reviewer | section 9; `claims.rs` says which names were not found |
| `ui/providers/mod.rs`, `data.rs`, `words.rs`, `picker.rs` | providers | section 10: the providers and every change to them (one entity, kept by `ReviewData`), their states and rules in words, and the button a model is chosen with |
| `ui/providers/page.rs`, `connections.rs`, `models.rs`, `rules.rs` | providers | Settings > AI providers |
| `ui/providers/here.rs` | providers | section 10, the card "Models on this computer": an entity of its own that asks every 10 seconds while the page is open, and faster while something happens |
| `ui/sessions.rs`, `ui/drawer.rs` | tabs A | Sessions tab, background requests, before/after table, import, session sheet |
| `ui/rules.rs`, `ui/savings.rs` | tabs B | Rules tab (modes, demotions), Savings tab (the proof, the tests, compact what-if); `rules.rs` has the mode buttons and the pending mode both use |
| `ui/cache.rs`, `ui/folders.rs` | tabs C | Cache tab, Folders tab (add/re-index/remove, browse picker, graphs, prune) |
| `ui/replay.rs`, `ui/prompts.rs`, `ui/settings.rs` | tabs D | Replay, Prompts, Settings (a place of the main window: its ten pages, incl. proxy, Codex, tokens, updates, appearance) |
| `ui/projects/mod.rs`, `page.rs`, `project.rs`, `sessions.rs`, `worktrees.rs`, `lanes.rs`, `branches.rs`, `review.rs`, `git.rs` | projects UI | phase-2 views: `sessions.rs` is the list of Chats > Sessions and `page.rs` the session that is read; `project.rs` is the frame of the five pages of a repository, with a short header over them; `review.rs` is the view called Changes; `git.rs` is Commit, Push and Create pull request in Changes, and their dialogs |
| `ui/projects/manage.rs`, `service.rs` | projects UI | the four dialogs of a project (make one of a folder, rename it, set its services, remove it from Argus); the services of a monorepo as the sidebar and the lists of conversations use them |
| `ui/projects/data.rs`, `style.rs`, `fixtures.rs` | projects UI | the selected project's detail and commits shared by its views (fetched off the main thread, notify on change); tokens and formats of these views; the debug-only `ARGUS_DESKTOP_FIXTURES=1` switch that answers from `desktop/fixtures/projects` (a constant `false` in release builds); `ARGUS_DESKTOP_FIXTURES_DIR` puts a small folder in front of it, such as one of `desktop/fixtures/chat-*`, one for each state of the page of a chat. The samples answer the writes of 0.6.0 (columns, an issue, a project) as the engine does and keep the result in memory until the app quits; those of the team are in `ui/team/samples.rs`, with a folder for each state of Workspaces (`desktop/fixtures/team-*`, `workspace-*`, `copy-*` and `link-*`) |
| `ui/projects/tables.rs`, `tables_text.rs`, `diagram.rs`, `diagram_view.rs` | projects UI | section 13, Tables: the page, its words and rows, the layout of the diagram, its canvas |
| `ui/projects/profiles.rs`, `profile_text.rs`, `flame.rs`, `flame_view.rs` | projects UI | section 13, Flame graph: the page, its words, the layout of the graph, its canvas |
| `ui/projects/paint.rs`, `plain_table.rs`, `blank.rs` | projects UI | what both use: text and cards on a canvas, a table of texts, a page without an answer |

Each page is a view entity with a fixed entry point declared by the foundation,
`pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self` plus `impl Render`
(pattern and the table of entry points in `ui/mod.rs`); the shell creates a view the first time it is shown and
keeps it for the life of the window.

## 4. Phase-2 daemon API (new, under `/argus/api/`)

Built in a new crate `crates/argus-projects` (no database; reads `~/.codex` read-only and runs `git` with
`GIT_OPTIONAL_LOCKS=0`, `--no-optional-locks` where available, a 5 s timeout, never takes Codex's writer locks; only
`POST projects/<id>/git` changes something) and routed in `argus-proxy`. Scans are incremental (rollout files keyed by
thread id, re-parsed only when size or mtime changed) and cached for 5 s. Paths, prompts and diffs stay on loopback;
nothing is logged.
Persistence of seen/review marks and of phase-3 issues goes to LadybugDB through `argus-store` later.

Status values: `running`, `waiting`, `stalled`, `idle`, `done`, `failed`, `interrupted`, `archived`.
Project `state` rolls up: `needs_you` > `finished` > `working` > `idle`.

### `GET projects`
```json
{"scanned_at": 1734400000, "projects": [{
  "id": "a1b2c3d4e5f60718", "name": "repo-a", "root": "/abs/repo-a", "key_kind": "git",
  "missing": false, "remote_url": "git@github.com:o/repo-a.git", "default_branch": "main",
  "current_branch": "main", "sessions": 12, "running": 1, "waiting": 0, "worktrees": 3,
  "dirty_worktrees": 1, "last_activity": 1734400000, "state": "working",
  "graph": {"files": 812, "symbols": 9120}}]}
```
`id` = first 16 hex chars of `stable_id(["project", key])`. `key_kind`: `git` (git common dir), `folder`
(non-git folder), `remote` (folder gone, joined by remote URL; inferred). Missing folders stay listed.

Since 0.10.5 a row has two more keys, last: `"opened":true|false`, a project the user opened, and `"holds":[ids]`, only for
one that is opened: its own id, then the projects in its folder by folder, then those that a repository around hides.
`scope.rs` reads the two and nothing else decides what stands in the sidebar.

- **Opened** are the folders the user opened and did not remove. A record from before 0.10.5 says neither: it is opened
  when the user made it, named it or set its services, unless it lies in the folder of an opened one.
- **In a folder** Argus looks for repositories itself, directly in it and one folder further down, at most 30. It passes over
  hidden folders, `node_modules`, `target` and `.venv`, and does not look through the home folder, Documents or Downloads.
  They are in the list also when Codex never worked there. Every other known project whose folder lies in it belongs to it too.
- `sessions`, `running`, `waiting`, `last_activity` and `state` of an opened project count what is in its folder.
  `GET projects/<id>` has the sessions of all of them, each with `"project_id"`.

`GET projects/look?root=<abs folder>` says what a folder holds before it is opened:
`{"root","name","git":bool,"around":bool,"wide":bool,"inside":[{"name","on"}],"services":[…],"opened":id|null}`. `around`: the folder
is a part of the repository at `root`; `wide`: a folder like the home folder, which is not looked through.

### `GET projects/<id>`
```json
{"project": {"…": "as above"},
 "sessions": [{"id": "uuid", "title": "first request, ≤80 chars", "client": "desktop", "cwd": "/abs",
   "worktree": "/abs/wt", "branch": "main", "start_sha": "abc123", "model": "gpt-5.5", "effort": "high",
   "created_at": 0, "updated_at": 0, "ended_at": 0, "turns": 3, "status": "done",
   "tokens": {"input": 0, "cached": 0, "output": 0, "reasoning": 0, "total": 0},
   "context_fill": 0.42, "parent_id": null, "background": false, "archived": false,
   "files_touched": 5, "commits": 2}],
 "worktrees": [{"path": "/abs/wt", "name": "wt", "kind": "codex", "branch": null, "head": "sha",
   "detached": true, "locked": false, "missing": false, "dirty": 3, "changed_files": ["a.rs"],
   "upstream": null, "ahead": 0, "behind": 0, "ahead_default": 4, "behind_default": 0,
   "owner_session": "uuid", "created_at": 0}],
 "branches": [{"name": "main", "tip": "sha", "upstream": "origin/main", "last_commit_at": 0,
   "merged": true, "checked_out_in": "/abs/repo-a", "agent": null, "remote": false}]}
```
`client`: `argus` (a chat of Argus), `desktop`, `cli`, `exec` (`codex exec`, so the runs of the Board too), `ide`,
`other`. `kind`: `main`, `codex` (managed layout under the Codex worktree root, linked via `codex-thread.json`),
`linked`. Background threads (title, guardian, review, compaction, memory) and side chats (`/side`) are left out unless `?background=1`.

### Projects the user makes, their names and services (0.6.0)

Every project of `GET projects` and of `GET projects/<id>` has two more keys, last:
`"services":[{"name":"api","path":"apps/api"}]` (`[]`: a plain project; `path` is relative to the root, with `/`
between its parts; `name` is the last part, or the whole path when two share it) and `"made":true|false` (the
user made it from a folder). Every session row of `projects/<id>`, `sessions` and `live` has `"service"` last: the
**path** of the service its folder lies in, `""` at the root or without services. An engine before 0.6.0 sends
none of these keys: no services, nothing made (`api/projects.rs` reads both).

| Call | Body → answer |
|---|---|
| `POST projects` | `{"root":"/abs/folder","name"?}` → `{"project":Project}`: opens the project of the repository the folder is in (same id as before), else a `folder` project of the folder itself. It indexes nothing |
| `POST projects/<id>` | `{"name"?,"services"?,"root"?}` → `{"project":Project}`; `name` `""`: the found name again; `services` `null`: found again, else `[{"path","name"?}]`; `root`: another folder, the id, the name and the issues stay |
| `DELETE projects/<id>` | → `{"removed":true,"listed":false}`: it is not opened any more. Nothing on the disk and nothing of Codex is touched. Its name, services and issues are kept and come back when the folder is opened again; until then `GET board` of all projects leaves its issues and contexts out |

A refusal is a 400 with the engine's words (`{"error"}`), shown as they are. In the app: `make_project`,
`rename_project`, `set_services` and `remove_project` of `ui/projects/data.rs` (blocking, for `AppState::call`),
then `AppState::refresh` for the list. `Place::service` (set with `AppState::set_service`, gone with the project)
holds the path the board and the conversations are narrowed to.

**In the app** (`ui/projects/manage.rs`): dialogs of the main window, over the page that is shown. Nothing is
checked in the app that the engine checks: what the engine refuses stands in its own words under the field it is
about, and the dialog stays open with what was typed. Paths and names are never logged.

- **Open a project** (the row at the end of the sidebar): a field "Folder" with "Choose", a field "Name", and the folders
  Codex worked in that are not opened, each opened with one click. As soon as the folder is known the dialog says what Argus
  finds in it (`GET projects/look`): "A folder with 2 repositories: docs-site, payments-api.", the services of a repository,
  or that the folder is a part of a repository, which then becomes the project. The system's folder dialog opens only on a
  click on "Choose". A typed folder is sent without spaces around it, with `~` as the home folder and without a `/` at its
  end. The project that comes back is opened on its issues. While no project is opened the page of Projects shows the same
  choices.
- **Change folder** (the menu of an opened project): another folder for it. "The name, the issues and the chats stay with the
  project."
- **Rename** (the menu of the chosen project): a field "Name" ("The found name"); "Leave it empty to use the found
  name again."
- **Services** (the same menu): one row for each service with its path, a field for its name and "Remove from the
  list"; a field "A folder inside the project, for example apps/api" with "Add"; "Find again", which lets the engine
  look through the folder and forget the list ("Found 3 services.", or "No services found: this is a plain
  project."); Cancel and Save. A project without services says "No services: this is a plain project."
- **Remove from Argus** (the same menu, for every opened project): asks once, "Remove shop-mono from Argus?", with "It only
  leaves the list in Argus. The folder, your chats in Codex and the issues stay. Open the folder again, and they are
  back." The buttons are Cancel and a red "Remove project", which Return does not press. After it: "shop-mono was removed
  from Argus. Its folder was not touched." When it was the chosen one, the place goes to all projects.

A service narrows by its **folder**: an issue is shown when the folder it is about and the one of the service lie in
each other (`scope.rs`), a session when its `service` is the same path (`ui/projects/service.rs`). A folder with a
repository of its own is no service: it has its own row, with the services it has itself.

### `GET sessions?limit=200`
```json
{"total": 25, "sessions": [{"project_id": "a1b2…", "project": "repo-a", "id": "uuid", "title": "…", "…": "as above"}]}
```
The sessions of every project, last used first, without background threads, side chats and archived ones; at most 500.
"All sessions" and the search use it.

### `GET projects/<id>/commits?limit=300`
```json
{"head": "sha", "commits": [{"sha": "…", "parents": ["…"], "refs": ["HEAD -> main", "origin/main"],
  "author": "name", "at": 0, "subject": "…", "agent": "codex", "session": "uuid"}],
 "wip": [{"worktree": "/abs/wt", "branch": "feat/x", "head": "sha", "dirty": 3}]}
```
Topological order, newest first, all local and remote branches. `agent` from the `Co-authored-by` trailer,
then branch prefix, then a `/.codex/` path. `session` only when a session's `git commit` command produced it
(static) or the commit time falls in a session window in that worktree (inferred).

### `GET sessions/<id>/trace`
```json
{"id": "uuid", "title": "…", "cwd": "/abs", "model": "…", "status": "done", "truncated": false,
 "events": [{"at": 1734400000123, "turn": 1, "kind": "exec", "title": "cargo test -p argus-core",
   "detail": "last lines of output…", "duration_ms": 5321, "exit_code": 0, "files": null, "tokens": null}]}
```
`kind`: `turn_start`, `user`, `assistant`, `reasoning`, `plan`, `exec`, `patch`, `mcp`, `web_search`,
`compaction`, `token`, `error`, `turn_end`, `note`. `detail` is cut to 4000 characters; at most 2000 events.
A `note` is a line of Argus's own: an earlier message was edited there, and Codex went on from it in another
file. It is drawn dim, like a compaction.
Every event also carries `"seq": n` (0-based position in the session, stable across calls). With
`?after=<seq>` only events with a larger `seq` are returned (plus the current `status`), so the Live
window can stream a running session by polling once a second; the daemon re-reads only the new tail of the
rollout file (keep the byte offset per thread). An exec event whose command has not finished yet has
`"exit_code": null, "running": true`; it is re-sent with its final values (same `seq`) when it completes.

### `GET live`
```json
{"at": 1734400000, "sessions": [{"id": "uuid", "project_id": "a1b2…", "project": "repo-a",
  "title": "…", "model": "gpt-5.5", "status": "running", "started_at": 0, "updated_at": 0,
  "turns": 3, "tokens": {"input": 0, "cached": 0, "output": 0, "reasoning": 0, "total": 0},
  "context_fill": 0.42, "last_event": {"seq": 41, "kind": "exec", "title": "cargo test", "at": 0}}]}
```
Sessions whose status is `running`, `waiting` or `stalled`, plus those that finished in the last 10 minutes
(status `done`/`failed`/`interrupted`), newest activity first, at most 50. Must answer in < 150 ms on a warm
cache (it is polled every second): it reads only the tails of recently modified rollout files.

### `GET usage/series?range=24h|7d|30d|1y`
```json
{"range": "7d", "bucket": "day", "buckets": [{"t": 1734307200, "requests": 120, "input": 4100000,
  "cached": 3400000, "output": 61000, "reasoning": 38000, "saved": 510000}],
 "totals": {"requests": 0, "input": 0, "cached": 0, "output": 0, "reasoning": 0, "saved": 0},
 "by_model": [{"model": "gpt-5.5", "input": 0, "cached": 0, "output": 0, "reasoning": 0}]}
```
`bucket` is `hour` for 24h and `day` otherwise (local time); `1y` is 53 weeks of days. Built from the stored usage records and the
live sessions in the daemon (no new database); when per-request times are unknown for a record, its tokens
land in the bucket of its `finished_at` (say so in a code comment). `saved` = net tokens Argus removed
(the same quantity the status JSON reports as net tokens). The Dashboard reads this
endpoint, twice (the chosen range and `1y`), and `status`.

### `proof`, `compaction` and what OpenAI left out in `GET status`, with their settings
```json
{"settings": {"working_map": "off|shadow|trial|on", "batch_reads": "off|trial|on", "focus_line": "off|trial|on",
   "compact_limit": 150000},
 "proof": {"weights": {"cached": 0.1, "uncached": 1.0, "output": 8.0}, "window_days": 30,
  "argus": {"verdict": "saves", "headline": "…", "detail": "…",
    "treated": {"families": 214, "requests": 12840, "messages": 1190, "typical": {"cost_per_message": 88120.4}},
    "control": {}, "effects": [{"metric": "cost_per_message", "percent": -8.1, "low": -13.0, "high": -3.0}],
    "effects_other_weights": [], "left_out": {"short": 0, "mixed": 0, "not_random": 0, "no_count": 0},
    "needed": 190, "detect_percent": 10},
  "batch_reads": {}, "focus_line": {},
  "working_map": {"verdict": "off", "headline": "…", "detail": "…", "compactions": 9, "per_compaction": null,
    "map_tokens": null, "named_share": null, "trial": null},
  "thinking": {"window_days": 30, "tokens": 6180400, "output_tokens": 19936000, "share_of_output": 0.31,
    "share_of_cost": 0.05, "per_message": 5193.6, "text": "…"},
  "calculated": {"window_days": 30, "net": 364400, "share": 0.0194, "share_of_all": 0.0176},
  "calculated_today": {}},
 "compaction": {"limit": 150000, "now": 150000, "state": "argus|config|waiting|off", "text": "…", "config_limit": null,
   "config_source": "", "asked_at": 1766570000,
   "models": [{"id": "gpt-6.2-sol", "window": 500000, "own": null, "limit": 150000}]},
 "sessions": [{"withheld_reasoning": {"items": 3, "reasons": {"prefix_mismatch": 3}}}]}
```
`batch_reads` and `focus_line` have the shape of `argus`. `percent`, `low` and `high` are percent, negative = less with
Argus; the shares are 0 to 1, `null` without data. `working_map.trial.effects` has differences for each compaction, with
the map minus without it: `find_calls`, `find_tokens`, `net_tokens` (the map's own counted) and `reasoning_tokens`.
`thinking.share_of_cost` is calculated from the prices of tokens. `compact_limit` is 0 (Codex decides) or 100,000 to
2,000,000. `compaction.now` is what Codex gets: higher than `limit`, the user's choice, for a day after a compaction that
left much of a conversation; `text` says so. Verdicts and every `text` are the daemon's words, shown as they are.

The app reads every field as optional and leaves out the row or card of one that is missing: a daemon before 0.5 has no
`focus_line`, `thinking`, `compaction`, `compact_limit` and no metric `reasoning_per_message`. A session without
`withheld_reasoning` lost none. A setting is changed with `POST settings`, one key alone. `fixtures/status/` has a whole
status for each case the Savings page has to show.

### `GET projects/<id>/review?worktree=<abs path>`
```json
{"worktree": "/abs/wt", "branch": "feat/x", "base": "sha", "base_ref": "origin/main", "head": "sha",
 "snapshot": "tree-sha-or-null", "dirty": 3,
 "commits": [{"sha": "…", "subject": "…", "at": 0, "agent": "codex"}],
 "files": [{"path": "src/a.rs", "old_path": null, "status": "M", "additions": 4, "deletions": 1,
   "generated": false, "binary": false}]}
```
### `GET projects/<id>/review/diff?worktree=<abs path>&path=<file>`
```json
{"path": "src/a.rs", "truncated": false, "hunks": [{"header": "@@ -1,3 +1,4 @@",
  "lines": [{"kind": "ctx", "old": 1, "new": 1, "text": "fn main() {"}]}]}
```
`worktree` must be one of the project's worktrees and `path` one of the review's files, otherwise 400.
The snapshot tree uses a temporary index (`GIT_INDEX_FILE`), never the agent's index. A changed file that goes through
a filter which only the repository's own settings name (git-crypt, `nbstripout --install`) is listed with `binary` true
and not read: a look never starts a program that a repository names, and without the filter the text would be stored as
it is.

### `GET projects/<id>/git?worktree=<abs path>&pr=1`
```json
{"branch": "argus/chat-fix", "default_branch": "main", "changed": 3, "files": ["src/chat.py", "…"], "ahead": 2,
 "unpushed": 2, "upstream": "", "remote": "origin", "gh": true, "pr": {"number": 12, "url": "https://…/pull/12", "state": "OPEN", "title": "…"},
 "error": ""}
```
What a worktree has that is not committed, not pushed or not in a pull request yet. It takes no lock, changes nothing
and starts no program that the repository names: a file behind such a filter is compared without it, and may count as
changed when it is not.

* `branch` is empty on a detached head, `default_branch` when none is known.
* `changed`: the files a commit would take, new ones too; a renamed one counts under both names. `files`: the first 50
  of them, each new file by its own name. `ahead`: commits the default branch does not have.
* `remote`: where a push goes; empty without a remote, and with several until one is chosen. `upstream`: the branch
  there once it exists (`origin/argus/chat-fix`). `unpushed`: commits a push would send, as far as this repository
  knows: a clone of one branch keeps no note of others that were pushed.
* `gh`: the GitHub CLI is installed. `pr` is looked up only with `pr=1` (with `gh`, over the network, for up to 20 s),
  and `null` when there is none; `state` is `OPEN`, `MERGED` or `CLOSED`.
* `error`: what stands in the way of a commit or a push and cannot be seen in the other fields (a merge that is not
  finished, several remotes …), or why `pr` or everything else is not known.

### `POST projects/<id>/git`
```json
{"worktree": "/abs/wt", "do": "commit", "message": "Fix the chat"}
{"worktree": "/abs/wt", "do": "push"}
{"worktree": "/abs/wt", "do": "pr", "title": "Fix the chat", "body": "", "draft": false}
```
Answers `{"ok": true, "text": "Committed 3 files as 1a2b3c4 on argus/chat-fix.", "url": ""}` (`url`: the page of a new
pull request), or 400 with the last words of git, of the hook or of `gh` in `error`. Only from this machine and only
when the user clicks: Argus itself never asks for it. The commands run as in the user's terminal, with its variables
(the shell is asked for them, which takes some seconds, and its answer is kept for 10 minutes), hooks, signing and
sign-ins; but nothing can ask a question, and each is stopped after 120 s.

* `commit` takes what `git add -A` takes, except repositories that only lie in the folder. Refused on a detached head,
  while a merge, a rebase, a cherry-pick or a revert is not finished, and with nothing to commit.
* `push` goes to the branch of the same name, never to another and never with force: at the remote the settings name for
  a push, else at the only one. The branch follows it from then on if it followed none.
* `pr` pushes first when something is not pushed. Refused on the default branch.
* One at a time in a worktree, and none while a run of the Board does the work there or a chat is in the middle of a
  turn.

### `POST ask`
```json
{"repo": "/abs/folder", "question": "who calls create_order", "target": null}
```
A question about the code, answered from the graph of the folder: no model, no cost, the same bytes for the same
graph and question (unless the time ran out). Only the fixed forms are understood (`GET ask/forms`); any other
question is refused, never guessed at.
```json
{"ok": true, "answered": true, "form": "callers",
 "understood": "Who calls or uses `create_order` (function, api/orders.py:10)",
 "headline": "`create_order` has at least 3 users: … 1 more call with this name has no known target.",
 "groups": [{"title": "Callers", "certainty": "certain", "more": 0, "rows": [{
   "text": "post_order calls create_order", "name": "post_order", "path": "api/routes.py", "line": 21,
   "end_line": 21, "via": "calls", "id": "5c0e…", "chain": []}]}],
 "notes": ["Each user is listed once for each thing it uses, with its first line."],
 "candidates": [{"id": "9f12…", "name": "Cart.create_order", "kind": "method", "path": "shop/cart.py", "line": 4}],
 "index": {"commit": "c0ffee…", "files": 812, "at": 1734400000, "fresh": true}}
```
Every field is always there when `answered` is true.

* `form`: `defined`, `callers`, `calls`, `impact`, `tests`, `endpoints_of_table`, `tables`, `dependents`,
  `dependencies`, `path`, `table_users`, `count`, `list`, `card` (a name alone).
* `headline`, `understood` and `notes` are plain sentences with names in back-ticks. `text` of a row has none.
* `certainty`: `certain` (read from the source), `maybe` (matched by a name alone) or `unknown` (a call without a
  known target, or a line that names the thing without a link: never a fact about it). A chain is as sure as its
  weakest step. The groups come in the order in which they are to be shown, and none is empty.
* `more`: rows of the group that were left out. A group has at most 40 rows.
* `path`, `line`, `end_line`: the place to open: the call itself for a direct link, else where the thing is defined.
  `""` and `0` when there is none. Paths are relative to the folder.
* `chain`: the steps that were followed when there is more than one link between the row and the subject, else empty:
  `{"text": "post_order calls create_order", "path": "api/routes.py", "line": 21, "certainty": "certain"}`, in order.
  In a `path` answer the rows are the steps and the last row has the whole chain.
* `id`: send it as `target`, with a question that has the row's `name` in back-ticks, to ask about the row itself;
  empty for a line of text.
* `candidates`: the other things that have the name. When the name alone does not say which one is meant, `groups` is
  empty and the headline asks to choose: send the same question again with the `id` of one as `target`. Only things
  the question can be asked about are offered. For the form with two names `target` is always two ids with a comma
  between them, in the order of the names; a note has the id of a name that is clear already. A `target` that does not
  fit the name, or the wrong number of ids, is refused with the reason.
* `index`: what the answer was read from. `at` is in seconds. `fresh` is false when files have changed since and the
  graph could not be brought up to date in time; a note says so too, and names the listed files that have changed.
  Files that are gone are left out of the answer.

A question that is not answered, a name that is not in the graph, an unknown folder, and a graph that is still being
built or could not be opened all come back as 200 with `answered` false and the reason in plain words:
```json
{"ok": true, "answered": false, "reason": "Nothing in the graph is called `creat_order`. …",
 "forms": ["who calls create_order", "…"], "candidates": [{"id": "5c0e…", "name": "create_order", "…": "as above"}]}
```
`candidates` is there only when names that are close were found. `why` is there only when the graph could not be asked
at all: `unknown_folder` (offer to add it; also for a git worktree or clone inside a listed folder, which has files of
its own), `indexing` or `busy` (ask again in a moment), `failed` (the reason has the error). A folder that is being
indexed, is busy or takes in changed files is waited for, for up to five seconds in all. 400 only for a body that is not
as above; `error` then says whether something is missing, the body is no valid JSON, or it is over 1 MB. After that wait
the search for links stops after two seconds, and an answer that was cut short says so in `headline` and in `notes`. What
was begun then is finished, so an answer can take longer than that.

### `GET ask/forms`
`{"ok": true, "forms": ["where is create_order defined", "who calls create_order", "…"]}`: one question of every form.

### `/health`
`{"ok": true, "name": "argus", "version": "0.1.0", "api": "/argus/api"}` (`ok` stays the first key).

## 5. CLI contract used by the app

All accept `--json` and then print exactly one JSON object on stdout; human text otherwise. Exit code 0 on
success, 1 on failure (the JSON then has `"ok": false, "error": "…"`).

| Command | JSON |
|---|---|
| `argus daemon status` | `{"ok":true,"installed":bool,"label":"io.github.f8fvwgzc.argus.daemon","plist":"/abs"|null,"launchd":bool,"running":bool,"pid":n|null,"url":"http://127.0.0.1:8787","version":"0.1.0"|null,"binary":"/abs","log":"/abs"}` |
| `argus daemon start` / `stop` / `restart` | same shape as status, after the action, plus `"message"` |
| `argus daemon install [--port N] [--workspace DIR]…` / `uninstall` | LaunchAgent with `RunAtLoad`/`KeepAlive`, absolute paths, log `~/.argus/serve.log`; boots out the old `dev.lge.daemon` first |
| `argus daemon logs [--lines N]` | `{"ok":true,"log":"/abs","lines":["…"]}` |
| `argus ask "<question>" [--target ID] [--repo DIR]` | the answer of `POST ask` (section 4). `"answered": false` is an answer, not a failure: exit code 0 |
| `argus codex status` | `{"ok":true,"config":"/abs/config.toml","connected":bool,"base_url":"…"|null,"other_url":"…"|null,"mcp":bool,"backup":"/abs"|null,"lines":["# Model requests go through the local Argus proxy. Remove this line to stop.","openai_base_url = \"http://127.0.0.1:8787/v1\""]}` |
| `argus codex connect [--port N] [--force]` / `disconnect` | status shape after the action. Uses `toml_edit`, atomic write, mode 600, one-time backup `config.toml.before-argus` (an existing `.before-lge` is kept) and one more (`config.toml.before-argus-2`, …) when `--force` replaces an address that is in no backup, recognises the old lge marker, `codex mcp add local_graph --url …/mcp` (the MCP key `local_graph` and tool names never change). `"next"`: after `connect`, what to know now: that open sessions keep their address, and who answers approval questions, when that changes |
| `argus codex wrap on` / `off` | status shape after the action, plus `"message"`. In every answer of `argus codex`: `"wrap":{"on":bool,"trusted":bool,"blocked":"why it has no effect","todo":"what is left to the person","beside":"other hooks around commands","file":"/abs/hooks.json"}`; `blocked`, `todo` and `beside` are missing when there is nothing to say, and `wrap` with a CLI before 0.4.0. `"warning"`: what the change left to look after |
| `argus update check` | `{"ok":true,"current":"0.1.0","latest":"0.1.1"|null,"available":bool,"url":"release page","method":"download"|"source"|"none","source_dir":"/abs"|null}` |
| `argus update apply` | `{"ok":bool,"from":"0.1.0","to":"0.1.1","restarted":bool,"message":"…"}`; download path verifies SHA-256, installs as new file + rename, keeps the signature it came with (ad hoc when none holds), keeps `.prev`, restarts the daemon and checks `/health` version, rolls back on failure; source path checks out the tag in `source_dir` and runs `scripts/install-macos.sh` |
| `argus migrate [--dry-run]` | `{"ok":true,"from":"~/.lge","to":"~/.argus","moved":bool,"reason":"…"}` |

## 6. How to build and run

```bash
cd desktop
cargo run                      # debug, window + menu bar
cargo build --release
scripts/bundle-macos.sh        # dist/Argus.app, ad-hoc signed, LSUIElement
```
The app talks to `http://127.0.0.1:8787` by default; `ARGUS_DAEMON` or Settings override it. Without
either, when nothing answers there, it asks `argus daemon status` for the engine's address and goes on
at that one.

## 7. What 0.1.0 builds of this design

Everything in sections 2, 8 and 9 that is not listed here. The window was looked at page by page with the
sample data of `desktop/fixtures` and against a real daemon; the board and the Reviewer ran there with
test programs in place of Codex, the model provider and GitHub. The board was also used with a real
Codex. Claude and the two APIs were not yet tested with real accounts.

Not built yet:

1. A Live window that can be torn off.
2. Columns whose width can be dragged; the list column can only be hidden (⌘\).
3. A GitHub App for the Reviewer; it uses the `gh` command.

An issue and the review of its work are linked since 0.6.0: the row Review of the issue's panel (section 8).

The layout of 0.6.0 (the rail, Settings in the main window, the board, the page of an issue, the dialogs of a
project) was checked by tests and in pictures that are drawn without a window from the sample data. It was not
looked at in a real window before this text was written.

The page of an issue of 0.7.0 (the plan as a list of tasks, the sheet of a task, the marks of a proposal, the
approval with its movement, the chip, the panel and the line of the queue), the lighter look and the one set of
sizes were checked by tests and in pictures drawn without a window from the sample data, light and dark, at
1320×820 and 1040×640, the sizes of then. Nothing of it was tried against a real model or the real Codex and Claude programs, and
the movements were seen as single pictures at chosen moments, not as they run in a window. Some states are
covered by tests alone and were seen in no picture, because the sample data cannot bring them about: a proposal
that waits under words that are not saved, fields that hold words for a task that was replaced, a proposal that
comes back after the engine refused the accept, marks over Chinese or Japanese text, and the line "The plan is
not approved" while its approval is blocked.

## 8. The issue board

A board, kept simple: **issues** and **contexts** per project, columns that are the statuses of that project,
and a model one click away (which one: section 10). No sprints, labels, estimates or priorities. It is
Projects > Issues (`ProjectPart::Board`): the board of the chosen project, or of all projects together.

- **Columns**: Contexts, then the statuses of the project in the user's order. A board starts with six: Backlog,
  Todo, In progress, On hold, Done, Canceled. They are set in Settings > Board (from 0.6.0, below): 1 to 12 of
  them, each with a name, a colour and a **kind**. The kinds are `backlog`, `todo`, `in_progress`, `hold`, `done`
  and `canceled`; `issue.status` holds the kind, so the rules of section 10 and an older engine keep working. All
  projects together are shown in the six kinds.
- **Context**: a named note (a requirement, a decision, a meeting transcript) of a project, with an optional
  branch or worktree. An issue links any number of them; their text goes to the model with the issue.
- **Runs** (by the daemon, with the model the user's settings choose): `discuss` and `plan` run read-only;
  `work` may write, only in the issue's own worktree. The issue is one conversation, whoever answers
  (section 11). From 0.7.0 the work of a plan with tasks is a **queue**: the user approves the plan, and the
  engine sends the chosen tasks to the model one at a time, the next when the turn before ended well (below).
  A model can also be asked to rewrite one task after the user's ideas (a **refine**): that is a call of its
  own, which starts only with the user's click, changes nothing of the issue and is no part of its
  conversation. A finished run leaves its changes in the worktree, for Changes. There the user commits, pushes and
  opens a pull request, each with a click of its own and after a dialog that names the branch. Argus does none of it
  on its own, and it never merges.
- **The start of the work** (the approval of a plan, or "Start" for a plan without tasks) links a worktree when
  the issue has none: `git worktree add` at
  `<data dir>/worktrees/<repo>/<number>-<slug>` on the new branch `argus/<number>-<slug>`, from the default
  branch. Deleting an issue never deletes a worktree, a branch or a CLI's thread. The menu beside the
  worktree lets the issue go of it: "Use a new worktree" (`{"worktree":null}`, the next work starts from the issue's branch) or "Use a new
  worktree and branch" (`{"worktree":null,"branch":""}`, from the default branch). Nothing is deleted, and nothing is offered during a run.

Issues and contexts are rows of `AppRecord`, one kept table of the daemon's LadybugDB for what the app stores
(kind, id, owner, sequence, JSON), reached through `argus-store`. Logic and Codex runs: `crates/argus-board`.

**Stopping.** A run is a process group of its own. Stop sends SIGINT, after 3 s SIGTERM, after 5 s more
SIGKILL, and answers at once (`last` is then "Stopping"). Run state is in memory: a daemon that is told to
end (SIGTERM, SIGINT) ends its runs first, within 4.5 s, and the next one shows the issues as idle. A daemon
that was killed cannot do that; its Codex process then finishes by itself. A Codex thread that no longer
exists is replaced by a new one.

**Before the start.** `POST …/run` is answered once the model runs. Until then `run.state` is `running` and `last` says what is prepared:
"Starting", "Reading the code" (up to 15 s), "Making the worktree" (git has 5 minutes, so the app waits 6 for the answer). What the user
said is in the conversation from the click on. Stop works then too: no model is started and no worktree made, the POST answers 400
`the run was stopped before it started`, which the app does not show as a problem. When a run does not start, its message goes back to
the box of its own issue, in front of what was written since. A text that was not sent stays with its issue or review while the window is open.

**After a run** Argus looks at a worktree without looking inside its submodules: a run can write their settings, and those can name a program.

**Through Argus.** A run of Codex sends its requests through this daemon also when Codex is not connected to it: it is given this daemon's
address where Codex's own settings name none, and the compaction limit of Argus's settings where neither they nor the project's
`.codex/config.toml`, in a project that Codex trusts, have one. It asks nothing (`approval_policy = "never"`), as nobody is there to
answer, unless these settings or the company's have a model answer (`approvals_reviewer`). Where the user or the company chose another address or provider, it keeps that and is given only the limit. Its conversation then has a row of the kind `note` with the
reason, once while the reason stays the same. The note is for the developer: no model is told of it.

**What a model is told** (`argus-board/src/prompt.rs`): the rule of the mode, the issue, its contexts and plan,
then the user's message; a later message with nothing changed goes alone, except the one that brings a late brief (section 11). The issue's conversation shows the
user's own words ("Make a plan", "Do the work" for the buttons, "Task 2: <title>" for a task the queue sent); Sessions and Live show them too where they
know the form of the prompt. They know the two forms of 0.7.0 (`widgets::queue_turn`, `refine_turn`): a turn of
the queue reads "Task 2: <title of the task>", with the developer's words under it when some went with it, and
the prompt of a refine reads "Rewrite task 2: <title>". That title is the issue's, the one the prompt begins
with: the title of a session is cut long before the task itself. The session of an issue's thread keeps the
name of the issue also when its first turn was a task, because the other tasks follow in it.

| Endpoint | Body → answer |
|---|---|
| `GET board?project=<id>` (or all) | `{"issues":[Issue],"contexts":[Context],"codex":{"path":"/abs/codex"\|null}}` |
| `POST board/issues` | `{"project_id","title","body"?,"status"?,"contexts"?,"branch"?,"worktree"?}` → Issue |
| `POST board/issues/<id>` | any of `title body status position contexts branch worktree plan` → Issue |
| `DELETE board/issues/<id>` | `{"deleted":true}` |
| `POST board/contexts`, `POST` / `DELETE board/contexts/<id>` | `{"project_id","title","body","branch"?,"worktree"?}` → Context |
| `POST board/issues/<id>/run` | `{"mode":"discuss"\|"plan"\|"work","message"?}` → Issue, with `run.state` `running` |
| `POST board/issues/<id>/stop` | → Issue |
| `GET board/issues/<id>/place` | `{"state":"ready\|empty\|folder\|gone\|shut","root","on","why","inside":[{"name","root","on"}],"takes","set_up","branch","from"}` |
| `POST board/issues/<id>/place` | `{"do":"init"}` or `{"do":"use","root":"/abs"}` → `{"issue":Issue,"text","left_out":0}` |

```json
{"id":"…","project_id":"a1b2…","number":12,"title":"…","body":"markdown","status":"todo","position":3.5,
 "contexts":["id"],"branch":"argus/12-fix-cache","worktree":"/abs"|null,"session_id":"uuid"|null,
 "plan":"markdown","created_at":0,"updated_at":0,
 "run":{"state":"idle|running|failed","mode":"plan"|null,"started_at":0,"error":null,"last":"cargo test"}}
```
Context: `{"id","project_id","title","body","branch","worktree","created_at","updated_at"}`. Starting a run needs a
caller on this machine (a loopback peer address), one run per issue, four at once.

**From 0.6.0: columns of the project's own, a service, the steps of a plan.** All of it is added to the calls
above; an engine before 0.6.0 sends and takes none of it, and the app then shows the default six columns.

- `GET board?project=<id>` has `"columns":[{"id","name","kind","color"}]` last, in order: the columns of that
  project's board; without `project` the default six (id = kind; Backlog, Todo, In progress, On hold, Done,
  Canceled; grey, blue, navy, amber, green, grey). `kind` is one of the six statuses and `issue.status` keeps
  holding it; `color` is a name of `theme::StatusColor`.
- **An issue stays in the project it was made in** (0.10.5). Where its work is, says the key `"repository":"<project id>"`, last
  of all (`""`: in the project's own folder): a repository in the folder of the project. Git, worktrees, the review, the pull
  request and the team use that one; number, status and contexts stay with the project. Before 0.10.5 the start of the work
  moved the issue to the project of the repository, and the board it was made on lost it.
- An issue has three more keys, last: `"column":"<id>"` (`""`: none of its own), `"service":"apps/api"` (the
  path of a service of its project, `""`: none) and `"tasks":[{"title","files":["a/b.rs"],"done":false}]`.
- **Where an issue is shown** (`ui::board::data::shown_in`, the engine orders by the same rule): the column whose
  id is `issue.column`; else the first column of the issue's kind; else the first column. All projects together
  are shown in the six kinds, by kind alone (`shown_by_kind`).
- `POST board/columns?project=<id>` `{"columns":[…]}` replaces the list and answers the stored one: 1 to 12
  columns, names of 1 to 40 characters and unique, a column without an id is new, an id that is not known is
  refused. Issues of a removed column keep their kind; issues of a column whose kind changed take it. An issue
  without a column of its own that the new list would show in another column gets the column it stood in as its
  own, so it does not move.
- `POST board/issues` and `POST board/issues/<id>` take `column` (the status becomes the column's kind; the app
  sends the kind as `status` beside it, for an older engine), `service` and `tasks` (the whole list). `status`
  without `column` takes the issue out of its column, also when the status is the one it has: the board of all
  projects moves this way, and sends only `position` for a move within a kind.
- `GET board/issues/<id>/after[?remote=1]`, what is known of the work once files were changed, every part `null`
  when it is not known:
  `{"changes":{"files","added","removed"},"base":"main","conflicts":{"checked_at","files":[…]},
  "pull_request":{"number","url","state":"open|merged|closed","mergeable":"yes|no|unknown","checked_at"},
  "review":{"id","state","findings","made_at"},"profile":{"id","name","recorded_at"}}`. The pull request is looked
  for with the user's `gh` only with `remote=1`. The app (`ui/board/after.rs`) asks without it on the board's
  poll while the page of that issue is open and the issue has a worktree; with it when the page opens, at most
  once in 5 minutes per issue (and once more when Changes was on the screen since, where a pull
  request is made), and on "Check again". What is known of an issue goes when it has no worktree any more.
  An engine before 0.6.0 answers "no such endpoint": no
  error is shown, the facts are absent, and it is asked again after a minute.
  - The call only reads. `changes` counts committed work, work that is not committed and files that are not
    tracked yet together. `conflicts` comes from `git merge-tree --write-tree`, which writes into the object store
    and changes no file, no index and no ref; it knows committed work only, and names at most 1,000 files. It is
    `null` when git is older than 2.38, when git fails, or when the repository names a program for merging.
  - The engine asks git about a worktree at most every 5 s (every 30 s while a run works there) and GitHub at
    most every 60 s for each issue, with 20 s for `gh`, and only for a caller on this machine; in between it gives
    the last answer again. `review.findings` counts the findings that were not dismissed.
  - An issue that is not known is a 400 with `{"error":"no such issue: <id>"}`.

**From 0.7.0: what a task says, tasks that are left out, the queue, a task rewritten by a model.** All of it is
added to the calls above, and `docs/ARCHITECTURE.md` (`argus-board`) has every rule. A record without the new
keys is the one 0.6.0 wrote, and an engine of 0.6.0 reads a record that has them.

- A task is `{"title","files","done"}` and, only when they say something, `"detail"` (what to do and how to check
  it, at most 4,000 characters) and `"skip": true` (left out of the run). A plan run is asked for two to five
  lines under each task, and the engine keeps them as its `detail`. `POST board/issues/<id>` with `tasks` keeps
  both keys; the app always sends the whole list.
  - The limit of a detail is counted without the space around the text. A longer one that is sent with `tasks`
    is refused (400, "task 2: `detail` has 4099 characters, at most 4000 are allowed"): what the developer typed
    is never cut without a word. What a model writes beyond it, in a plan or in a rewritten task, is cut.
  - In a plan, a numbered line under a task is a line of its detail only when it stands two spaces or a tab
    deeper than the line of the task. One space more is still a task: the numbers of a list may drift by a
    space.
  - A plan that is changed by hand (`plan` without `tasks`) is read again. When its `## Tasks` part reads as
    before, the list stays whole. Else a task whose title stands keeps its marks, and its files and detail as
    the list has them, each unless the text says another thing of it than it did.
  - While the queue runs, a change that leaves no task with the title of the task at work is refused (400,
    "task 2 is being worked on: change its title when it has ended, or stop the run first"): the run finds its
    task again by the title when it ends. This holds in the moment between two tasks too, for the next one.
- **Approving** is `POST board/issues/<id>/run` with `{"mode":"work","queue":true,"message"?}`. The issue then has
  `"queue":{"state":"on|stopped|failed|done","at":<place in tasks, from 0>|null,"why":""}`, and the first task
  that is chosen and not done is sent. Each task is one run in the issue's own thread and worktree; when it ends
  well the engine ticks that task and starts the next by itself, and `run.state` stays `running` from the first
  to the last. The row of the user for a task is `Task <place+1>: <title>`, with the user's words under it when
  some came with the request. `stopped`: the user's Stop (`why` is empty), or the engine was stopped or started
  again while a task ran (`why` is a sentence that says so); `failed`: `why` says how; `done`: `at` is `null`.
  The same request goes on with a queue that is stopped or failed. It is refused (400, a sentence) when no
  chosen task is left. `queue` is absent before the approval, and absent again after a plan run saved a new
  plan. An engine before 0.7.0 does not know `queue` and starts one run for the whole plan.
  - A queue that does not run follows the list: `at` is the next task that is chosen and not done, and the
    queue is `done` when none is left. `failed` is only ever said of the task that failed: when that task is
    ticked or left out, or a task before it is chosen again, the queue is `stopped` with an empty `why`. A
    stopped queue drops its `why` in the same way when another task becomes the next one, since the sentence
    spoke of the task it stood at.
  - A run of work without `queue` ("Continue work") is no turn of the queue. The model is given the whole list
    with the details, the tasks that Codex ticks in its own list are ticked as in 0.6.0, and the queue follows.
    So `tasks[n].done` and `queue` can change during a run that is not the queue's.
- **A refine** is `POST board/issues/<id>/refine` with `{"task":<place from 0>,"note":"<the user's ideas>"}`. It
  answers `{"task","state":"running|done|failed","title","files","detail","error","by"}`, and
  `GET board/issues/<id>/items` carries the same as `"refine"` while there is one. `by` is the id of the provider
  that answers; the model is the one the route for plans names. One per issue: while a model writes one, a
  second request is refused (400) until the first has ended or is dropped; one that has ended gives way to the
  next. It counts as one of the four runs while the model writes. It is kept in the running engine only, changes nothing of the issue and writes no row
  of its conversation. A CLI is asked in a read-only run with a thread of its own, which is not the issue's
  thread: each such refine leaves one session in that CLI's own list, named "Task N of issue #M: <title>".
  `DELETE board/issues/<id>/refine` drops the proposal, and stops the model while it writes; it answers
  `{"deleted":true}` also when there was none. Accepting is the app's `POST board/issues/<id>` with the changed
  `tasks`, then the `DELETE`: the task takes title, files and detail of the proposal and keeps its tick and its
  choice. A proposal names its task by its place alone, so the app keeps the title the task had when it asked
  (`BoardData::refine_out_of_date`).
- The ideas of the user, the details of the tasks and the proposals are never logged.

In `BoardData`: `columns(project)`, `columns_known(project)` (the engine has said which columns that board has),
`engine_has_columns()` (`None` until it answered; false for an engine before 0.6.0), `column_of`, `ask_columns`,
`save_columns`, `move_to_column`, `move_to_kind`, `set_service`, `tick_task`, `create_issue_in`,
`after`, `after_checking`, `check_after`; from 0.7.0 `change_tasks`, `choose_task`, `choose_all_tasks`, `run`,
`approve`, `continue_queue`, `refine`, `drop_refine`, `accept_refine`, `refine_of`, `refining`,
`refine_out_of_date`. No view sends a list of tasks: a view says what changes (`TaskChange`: a tick, a choice,
the choice of all, the words of one task), and `change_tasks` makes the list from the issue as the board has it
at that moment, so a tick the engine set meanwhile is not taken away by an older copy. The conversation of the
open issue (`GET board/issues/<id>/items`) is asked for every 800 ms while a model works on the issue or
rewrites one of its tasks; the answer brings the proposal along. The columns of the shown project come with `GET board?project=<id>` on
arrival and then every 15 s; what the app saves is kept at once. The board itself (`GET board`, every project at
once, filtered in the app) is asked for every 4 s while it is shown, every second while a model works on an
issue, and every 15 s while only the sidebar counts its open issues. A change shows at once and is sent in the
background; a poll that was on its way meanwhile is thrown away, so a card never jumps back (`pending.rs`).
Titles, texts, plans, the titles of tasks and what is typed into the filter are never logged.

### The board on the screen (`ui/board/columns.rs`, `card.rs`, `filter.rs`)

Projects > Issues is the home of a project. Under its head stand one row with the filters and the columns; the name of the
project and the number of its issues are in the head and are not said again.

- **Filters** (48 px): a field "Filter issues" (180 px wide; it finds the words in a title or a text, or a number as `#12`)
  and three chips: "Has a plan", "Running", "With context" (a chip that is on is ticked, with the accent as its words and
  border on `accent_soft`). While a filter is on, "Showing 6 of 8 issues" stands beside them with "Clear". At the right the
  statuses, an icon that opens Settings > Board (one project only), and the main button "New issue" (`parts::head_button`).
  On one project it opens a title field in the column of the kind Backlog that comes before the others, or in the leading
  column of a board without one; on all projects it is a menu "In which project?" with the opened projects whose folder
  exists, and the pick chooses that project and opens the field on its board. Which part of the project is shown is chosen in
  the sidebar (section 2). The filter is kept while the app runs and never saved; the engine is asked for the same board
  whatever is set (`filter.rs`).
- **Columns**: Contexts, then the statuses of the project; for all projects the six kinds. Until the engine has
  answered for the columns of the chosen project, the page shows its head and the grey boxes of a board that
  loads, not the six kinds; an engine before 0.6.0 has no columns to give, so its six show at once
  (`columns_answered`). Each column is
  between 288 and 480 px wide with 12 px between two; a wide window shares its room between them, a narrower one
  scrolls sideways. A column is a pale box (`board_grad`) with a hairline around it and radius 12, no shadow, as
  high as its cards; past the room of the window its cards scroll inside it. Its head (48 px) ends on a hairline
  of its own and has a 6 px dot in the colour of the status, the name (`BODY`, medium), and the count in a box of
  20 px with the soft tint of that colour and the number in its text step (grey for Contexts). The cards stand
  12 px from the column's edges with 10 px between two. A column draws 60 cards, then "Show 12 more". On one
  project its foot (48 px) has "New issue" as a link in the accent, which starts where the cards do: a title
  field ("What needs doing?") in that column. Return makes the issue and keeps the field for
  the next one; Esc, or leaving the empty field, closes it. An issue made while a repository or a service is chosen
  is about that part.
- **Contexts** column: its cards, and on one project "New context" at its foot. Empty, it says "Requirements,
  decisions and transcripts. Link them to issues and the model reads them." A context opens as a dialog: name,
  text, branch; Return in the name or the branch saves. It closes when the daemon has saved it; until then the text
  stays there, with the error when there is one. What was typed and not saved is there again the next time, while
  the app runs; only Cancel throws it away, and the deletion of the context. "Delete context", at the left of its foot for a context that is
  saved, only asks (`overlay::Question`, 360 px): "Delete this context?", "It is taken out of every issue that
  links it. This cannot be undone.", the name of the context, Cancel and a red "Delete context". Only that red
  button deletes; Return does not press it, and neither does the second click of a double click on the button
  of the dialog, which lies under the question by then.
- **Card** (`card.rs`): `surface`, a hairline, radius 10, padding 12, 8 px between its lines, no shadow at rest;
  under the pointer the border is `line_strong` and it has a small shadow. From the top: a chip (outlined, 22 px
  high: a dot in the colour of its status, then the part of the project it is about, a repository or a service
  (`Known::about`), or `#12` when it is about all of it, in the text step of that colour); the title in at most two lines, dim for an issue that is done or canceled; a 3 px bar in
  `navy_grad` while a model works on it (the share of its tasks that is done, or a part that moves when it has no
  tasks); one dim line of facts (`card::marks`). A fact that is a count is a 12 px icon and a number, a fact that
  needs a word keeps it: "run failed" with a red dot; then "no plan yet", "plan, no tasks", a list with ticks and
  `2/5` while the issue has no worktree (in words "plan 2/5"), a tick and `2/5` once it has one ("task 2 of 5");
  a notebook and the number of contexts the issue links ("2 contexts"); a pull request icon and "open", or a
  merge icon and "merged", when the facts after its run are known ("pull request open", "pull request merged");
  on all projects a folder and the name of the project. The tooltip of the line says all of it in the words in
  brackets, joined by "·". Facts that have no room go to a second line; only a name longer than the card is cut.
  A done or canceled issue without a plan says nothing of a plan. No dates, no picture of a person, no estimate.
- **Moving**: a card is dragged to another column or to another place in its own; dropped on a card it stands
  before that card. On the board of one project whose columns are known the app sends the column
  (`move_to_column`: `column`, and the kind as `status` beside it); on all projects, and with an engine before
  0.6.0, it sends the kind (`move_to_kind`). A click on a card opens the issue (`Place::issue`).

### Settings > Board: the statuses (`ui/board/statuses.rs`)

A status is a column. The page has a row "Project" with a picker (the chosen project at the top) and
the group "Statuses": one row for each with a
field for its name, a menu for its kind (Backlog, Todo, In progress, On hold, Done, Canceled, each with one
sentence of what Argus does with it), eight marks for its colour (a dot of 10 px in a ring of 18, each in a
room of 24 by 24 that takes the click and has the name of the colour as its tooltip), the number of its issues, "Move up", "Move
down" and "Remove" (off for the last status that is left). Under them "Add status" (off at 12; it adds "New
status" of the kind Todo in a colour that is free), and, once something was changed, "Not saved yet", "Reset
changes" and "Save". Nothing is sent before "Save" (`save_columns`). The engine checks the list, and what it
refuses is shown in the words of the page: the engine's "column 6: the name … is taken by another column" reads
"Status 6: the name … is taken by another status" (`refusal`). A save that worked says "The statuses are saved." What was changed and not
saved waits for each project while the app runs. Under the buttons a warning names every kind that has no
status in the list and is needed: Todo and In progress, which Argus moves issues to, and the kind of any issue of
the project ("No status has the kind Done. Issues of that kind stand in the first status of the board.",
`missing_kinds`). While the page is shown, the board's poll asks for the columns of the project picked there, so a
first call that failed is tried again (`columns_project`).

Argus moves an issue by the kind: to the first status of the kind Todo when its plan is saved, and to the first
of the kind In progress when work on it starts. The rules of the AI providers go by the kind too (section 10).
With an engine before 0.6.0 the page says "This engine is older than the app. Statuses cannot be changed until it
is updated." and offers nothing; without a project, "No project yet".

### The page of an issue (`ui/board/issue.rs`, `conversation.rs`, `plan.rs`, `task_sheet.rs`, `marks.rs`, `panel.rs`, `talk.rs`)

An issue opens as a page in place of the board, not as a modal. Since 0.7.0 the page has two forms, and one
movement between them:

- **Before approval** (`Issue::awaits_approval`: the issue has no worktree and no queue) the page **is the plan**:
  head, text, the card "Plan" as a list of tasks, the card "What the agent gets", and one bar at the foot. There is
  no conversation and no message box.
- **The approval** is one click on "Approve and start". The plan goes up into a chip in the header, and the
  message box comes up from the bottom.
- **After approval** (the issue has a queue, or a worktree) the page is the conversation of section 11 with its
  message box, as a chat. The plan and what the issue is are behind the chip, in a panel that grows out of it.
  The engine sends the chosen tasks to the model one by one.

An issue can have a worktree and no queue: it was started before 0.7.0 or from a plan without tasks, or a new
plan was written in its conversation. Its page is the conversation with the chip and the panel. While it has
tasks that are chosen and not done, the line over the message box says that the plan is not approved and
approves it there (below); without such tasks there is no line of a queue.

- **Header** (48 px, on `page_grad`), the same on both faces: "Board" (back to the board), `#12`, the project,
  the four stages, the chip of the plan once the work was started, and the icon that deletes the issue. Its
  buttons are those of every head: 28 px high, with words through `parts::head_button`, an icon alone through
  `parts::icon_button`. The header has no main button: the work is started in the bar at the foot of the plan
  and goes on at the message box.
- **Deleting** asks first, with `overlay::Question` (360 px, "Sizes" in section 2): "Delete this issue?", "Its
  worktree and its branch stay.", Cancel and a red "Delete issue", which Return does not press.
- **Stages** (`stages.rs`): Plan, Run, Speed, Review, drawn as done (a tick), now (in ink) or still to come
  (quiet). Plan: the plan is not approved. Run: it is approved or the issue has a worktree, and a run goes on,
  the folder is not made yet, or no changes are known. Speed: no run goes on, files were changed, and there is
  neither a pull request nor a review: the moment to look at a flame graph. Review: a pull request or a review
  exists. A status of the kind `done` has all four behind it. Without the facts after the run (an engine before
  0.6.0) an issue with a worktree stays at Run.

#### Before approval: the page is the plan

One reading column (at most 720 px) with one scroll, and under it the bar, which does not scroll.

- **Head and text**: the title (a field in `TITLE`), the status (a menu of the project's statuses, each with the
  dot of its colour), and the text ("What should change, and how to check it"). Title and text are saved when
  their field loses the focus; Return saves the title. The status menu sends the column when the project's
  columns are known, else the kind.
- Card **Plan**. Its head (40 px) has, from the left: one box for all tasks, "Plan", and at the right "3 of 5
  chosen" (with ", 1 done" when a task is done already), "Whole plan" (opens the sheet on that tab; tooltip
  "Read the whole answer of the model that wrote the plan") and "Edit" (then "Save"), which changes the plan's
  text by hand. The engine then reads the tasks again from its `## Tasks` part. When that part reads as before,
  the list stays as it is. Else a task whose title stands keeps its marks, and its files and detail as the list
  has them unless the text says another thing of them than it did: what was changed in the list alone is not
  lost to an edit of the text.
  - **The one box for all** (`plan::select_all`, `plan::Chosen`): ticked when every task that is not done is
    chosen, a dash when some are, empty when none is. A click chooses all, or leaves all out when all are
    chosen (tooltips "Choose every task", "Leave every task out"). It is off when every task is done.
  - **A task is one row** (`plan::List`). Box, number and title stand on ONE centre line: a line of a fixed
    height of 30 px (`plan::LINE`) in which all three are centred, 8 px apart. The box has a room of 18 px
    (`plan::BOX`), the number ("2.", dim, tabular figures) one of 22 px, and the title is 13 px on one line, cut
    with "…". A title of more than 40 characters has the whole of it as its tooltip (`plan::may_be_cut`): the
    narrowest row has room for about 46 letters, so a shorter title is never cut and needs no tooltip that only
    says it again. At the right end stand what a model does with the task ("Rewriting" with a dot that pulses,
    a chip "Proposal", a chip "Not rewritten", and in place of all three an amber chip "Out of date" when the
    plan changed since the rewrite was asked for) and a small arrow. The files stand under the
    title, where the title begins, in mono at 11 px, dim, on one line; the tooltip lists them one on a line.
  - A row under the pointer takes `list_hover`, the row of the task that is open in the sheet `list_active`
    (radius 9). A click on the row opens the sheet for that task; a click in the room of the box is for the box
    and never opens the sheet.
  - **The mark in front of a task** (`plan::Mark`, `plan::mark`):

    | Mark | When | Drawn as | Tooltip |
    |---|---|---|---|
    | chosen | before approval, `skip` not set | a ticked box | "It goes to the model with the run" |
    | left out | before approval, `skip` set | an empty box; title dim, files at 60% | "Left out of the run" |
    | done | before approval | a green check of 12 px and no box, on a soft green ground under the pointer; a click takes the mark away; title dim | "Done already: it goes to no run. Click to take the mark away." |
    | done | after approval | a ticked box, which the user may untick; title dim | none |
    | at work | after approval, the task the queue works on | a dot that pulses, no box | "The model works on this task now" |
    | left out | after approval | a short dim dash, no box; title dim | "Left out of the run" |
    | waiting | after approval, its turn has not come | an empty box, which the user may tick | none |

  - A click on a mark says what changes (`plan::click`, a `TaskChange`), and the list that is sent is made from
    the issue as the board has it at that moment (`BoardData::change_tasks`). The task at work and a task that
    was left out of a run that goes on take no click.
  - **A task that is done goes to no run, and can always be made one that is not.** Before the approval its
    check stays a check, so that it is not read as "chosen", and a click on it takes the mark away: the task is
    then one like the others, with a box, and can be chosen, changed and refined. Without that a task ticked
    before the approval could neither be chosen nor changed, and a plan with every task ticked could not be
    started at all. The way back is in the sheet of the task ("Done already", below).
  - **While a model writes the plan**, one slim line (40 px) stands under the head of the card: a dot that
    pulses, where the boxes stand, who does what ("Codex writes the plan"; "Writing the plan" when the engine
    names no one), its last step (dim, cut, whole in its tooltip), the time, and "Stop". A run that ended without
    a plan says why in a red line: "The plan was not written." and the engine's reason ("The work did not
    start." for a start that failed).
  - A plan without tasks shows its text. Without a plan the card says "No plan yet".
- Card **What the agent gets**: Contexts (add one, take one away, "New context…"), Service (a menu with "None", when
  the project has services; once there is a worktree, only the parts of the repository it is in), Repository, Branch and Folder ("None yet"). Since 0.10.1 the two rows in the middle
  say what `GET board/issues/<id>/place` found: the folder and "on main", "None yet", "Not chosen yet", "Its folder
  is gone"; and "argus/3-sort-the-list from main, made when work starts", "Made once there is a repository", "Made
  once there is a commit". The menu of the repository has Show in Finder, Copy path and "Use another repository…".
  With an engine that does not know the call, the row Repository is left out and Branch says "Made when work starts".
- **Nothing to work in** (`ground.rs`): a card over the bar says what is missing in one line, why in one more, and
  has the buttons for it: "Make this folder a repository" or "Make the first commit" when `set_up` allows it, a
  "Use" for each repository in the folder, and the menu "Choose a repository" ("Another repository" under such a
  list) with the projects that are repositories and "Another folder…". The first line of that menu says what goes:
  "All issues of this project go to" or "Work on this issue in". After a first commit without a file that may be missed,
  the message is a warning and stays until it is closed. What starts work is off meanwhile, with the
  reason as its tooltip. "Make plan" and "Ask" stay on. The app asks again with every poll of the board, so a
  repository that appears takes the card away, and a message says "Found the repository …". An issue that has a
  worktree shows the card only when the folder of its repository is gone. Is that one of several in the folder of
  the project, the card says "The repository of this issue is gone" and has "Use" for each that is there now.
- **No conversation, no message box.** What was said in an issue before its approval (by an engine before
  0.7.0) is shown again after the approval.
- **The bar at the foot** (`conversation::action_bar`), over a hairline, as wide as the reading column. From
  the left, all centred on one line of 36 px:
  - a line for words (placeholder "Words for the model"; it grows when more is typed, and the rest stays at
    its last line);
  - the model of this issue, as a button (section 10);
  - "Make plan" while there is no plan (the main button then, with a quiet "Start without a plan" before it),
    else "Plan again": a plan run with the words of the line;
  - the main button **"Approve and start"** for a plan with tasks; for a plan in words alone it reads "Start".
    In an issue that is done or canceled no button of the bar is the main one: nothing waits there. They work
    all the same.
  - **The reason line** stands over them, small and dim, while the main button is off and no model writes: a
    button that is off shows no tooltip, so the reason is said in the page (`conversation::cannot_approve`). It
    is the first of these that holds: what the route of the work says (section 10); "Save or discard the change
    in the open task first.", while the open sheet holds a change that is not saved, because the approval sends
    the task as it is saved and what was typed would not go with it; "Every task is done. Take the mark off a
    task to run it again."; "No task is chosen. Tick the tasks the model should do." While a model
    writes the plan, the buttons are off and the line in the card says what goes on.
  - Return in the line starts a plan only while there is none. No key approves: the work is started with a
    click, never by a key that was meant for a new line.
  - When no model can run at all, a line over the bar says why, with a button to Settings > AI providers.
- While the sheet of a task is open in a window of 1,200 px or more, the page keeps 480 px free at its right,
  so the list and the bar stay in view beside the sheet.

#### The sheet of a task (`task_sheet.rs`)

A click on a task opens it in a sheet at the right edge: `overlay::sheet` at the standard width, 480 px
(`SHEET`), with no dimmed page behind it. The list stays in use: a click on another row shows that task in the
same sheet. The sheet closes with Esc and with its close button, when its issue leaves the screen, and when the
plan page turns into the conversation at the approval.

- **Head**: "Task 2 of 5" ("Plan" for a plan without tasks), the buttons "Previous task" and "Next task" when
  there is more than one task, and the close button.
- Two tabs: **Task** and **Whole plan**.
- **Task**, from the top:
  - "Do this task", a box that is the box of the row: saved at once. Before the approval the sheet of a task
    that is not done also has a quiet button "Done already" (tooltip "Mark this task as done. It goes to no
    run."). A task that is done says "Done" with a green check and has the quiet button "Not done" (tooltip
    "Take the mark away: the task can be chosen and changed again"), before the approval and after it. One the
    model works on says "The model works on this task now" with the dot. So the mark of a done task can be set
    and taken away in the place where the task says what it is, and a click by mistake can be taken back.
  - The fields **Title** ("What is to do"), **Files** (in mono, "One path on a line") and **Detail** ("What to
    do, and how to check it", four to fourteen lines).
  - A change by hand is never lost without a word. While the fields hold one, a line under them says "Not saved"
    in the colour of a warning, with "Discard" and the main button "Save". The line says in its place why Save
    is off: "A task needs a title" while the title is empty, and "The detail has 4,099 characters, at most
    4,000." for a detail that is longer than a task keeps. The engine refuses such a detail, so the sheet does
    not send it, and neither Return nor ⌘Return does. The characters are counted as the engine counts them,
    without the space around the text.
  - What is saved is sent in the form the engine keeps a task in (the title on one line with one space between
    its words, a path once, the detail without the space around it), so that the answer of the engine is what
    was sent.
  - What was typed and not saved is kept for each task while another task or nothing is shown, and is there
    again when the task is opened, as long as the task still says what it said then.
  - **Whose words the fields hold** (`task_sheet::news`). The fields follow the task: when it changes elsewhere,
    when a proposal is accepted, and when the engine took a save in a form of its own, they show the task as
    it is then. They keep what the user typed in three cases only:
    - it is not saved yet;
    - a save was not taken, and the task is again what it was before: the fields keep the words, as "Not
      saved";
    - another task took the place (the plan was written again, or the list changed). Then the line says
      "The plan changed while you typed this. Discard it to see the task as it is now.", Save is off, and
      the words stay to be read. When the task that was shown is gone (the list is shorter now), what was
      typed for it, fields and ideas, is kept as the draft of that task at its own place, and the last
      task is shown with its own draft; no line is shown then. When the last task says what the fields were
      filled from (a task before it was taken out), it is the same task and keeps what was typed. They are never
      saved over a task they were not typed for. A task counts as another one when its title, its files or
      its detail differ; a tick or a choice changes nothing of that.
  - **"Your ideas"** (three to ten lines, "What should be different in this task?") and the main button
    **"Refine with GPT-6-Luna"**: the model that the route for plans names, without its level, as the model
    button of the page names it; the tooltip has the route and why. The click asks that model to rewrite this
    one task after the ideas (`POST …/refine`). The button is off when the route cannot run, while a model
    rewrites another task of the issue ("Task 2 is being rewritten. Wait for it, or stop it there."), when the
    fields hold a change ("Save or discard your changes first: the model rewrites the task as it is saved.")
    and while the ideas are empty. The reason stands beside the button; the empty field alone needs no
    sentence, it is in sight over the button.
  - **Running**: a dot that pulses, "Codex rewrites this task" ("Rewriting this task" when no one is named) and
    "Stop", which drops the request (`DELETE …/refine`). The field of the ideas is off meanwhile, and so are
    Title, Files and Detail: the model rewrites the task as it is saved, and its proposal must find nothing
    typed under it.
  - **The proposal** takes the place of the fields: a box (radius 9, a hairline, a soft `muted` ground) headed
    "Codex proposes", with the two words "goes" and "comes" drawn as the marks are, and under it Title, Files and
    Detail with the marks of the next part ("None" for a part that is empty; "The proposal is the task as it
    is." when nothing differs). Under the box, at the right: **"Reject"** (the proposal is dropped), **"Edit
    first"** (the proposal goes into the fields, to be changed and saved by hand; the proposal is dropped) and
    the main button **"Accept"** (the task takes title, files and detail of the proposal and keeps its tick and
    its choice; then the proposal is dropped and the ideas are emptied). Under them "Your ideas" again, with
    "Refine again with GPT-6-Luna".
  - **A proposal is never laid over words that are typed and not saved.** If one meets such words (it was
    asked for in another window, for example), the fields stay in sight with Save and Discard, an amber banner
    over them says "A proposal for this task waits. Save or discard your change to see it.", and "Edit first"
    and "Accept" are not on the screen: the first would replace the words and the second would leave them over
    another task, both without a word.
  - **An accept the engine does not take** says why in a message. The proposal is in sight again at once, with
    its marks, and the task is shown as it stood before, so the user can accept once more or reject it. The
    ideas stay emptied.
  - **Out of date**: a proposal names its task by its place in the list. When no task stands at that place any
    more, or the task there has another title than the one the rewrite was asked for (the plan was written
    again, its text was edited, or the title was changed), the proposal is not for the task that stands there
    now. It is not laid over that task and cannot be accepted. In place of "Your ideas" stand an amber banner,
    "The plan changed since this was asked for.", the button "Dismiss" directly under it (it drops the
    proposal in the engine and stops a rewrite that still runs), and what was proposed as plain dim text
    without marks, headed "Codex proposed". The row of the list says "Out of date". One whose place is gone is
    shown with the task that is open, so that it can be dismissed. A tick, a choice, other files or another
    detail under the same title do not make a proposal out of date.
  - **Failed**: a red line, "The task was not rewritten." and the reason, with "Dismiss" and "Try again", which
    asks once more with the ideas of the field, or with those it was last asked with.
  - The engine keeps one proposal for an issue and takes one rewrite at a time. While another task has one,
    the sheet says so in a quiet button ("Task 2 has a proposal", "Task 2 is being rewritten", "Task 2 was not
    rewritten", "The proposal at task 2 is out of date") that shows that task. Asking here takes the place of
    one that has ended; one that is still written must end or be stopped first.
- **A task that is done, or that the model works on now, is read and not changed**: Title, Files and Detail
  stand as text ("None" for an empty one), with "A task that is done is not changed. Take its mark away to
  change it." or "It was sent as it stands here. Stop the run to change it.", and there are no ideas to give. A
  proposal from before is still answered. A task that waits for its turn, or was left out, is changed and
  refined after the approval as before it: the engine sends a task as it stands when its turn comes.
- **Whole plan**: the whole answer of the model that wrote the plan (`issue.plan`), drawn as the words of a
  conversation, with the ends of its lines kept, scrolling in the sheet. "No plan was written yet." without one;
  the tab Task of a plan without tasks says "This plan has no list of tasks. Its text is under Whole plan."
- **Keys**: Esc closes the sheet. Return in Title saves; ⌘Return in Files or Detail saves; ⌘Return in "Your
  ideas" asks for the rewrite, under the same conditions as the button.

#### The marks of a proposal (`marks.rs`)

A proposal is shown over the task as it is, word by word (`marks::diff`): each part of the two texts stays, goes
or comes. Words, the spaces between them and the ends of lines are all kept, so what stays and comes is exactly
the proposal, and what stays and goes exactly the task. `marks::text` draws the parts as one text that wraps.

| Part | Text | Line | Ground |
|---|---|---|---|
| goes | `bad` (`#c62a32`, dark `#ff7a70`) | through the words, 1 px, `bad` | `bad` at 14% |
| comes | `success` (`#18794e`, dark `#56c789`) | under the words, 1 px, `success` | `success` at 14% |
| stays | as the text around it (`ink`) | none | none |

- The colour never says it alone: what goes is struck through, what comes is underlined.
- Title, files and detail are each compared by themselves; the files as one path on a line.
- **A text without spaces.** Chinese and Japanese are written without spaces between the words, so a whole
  sentence would be one word that goes and comes when one character changed. There each character is a piece
  of its own (Han, Hiragana, Katakana, and the marks of full width that are used with them); a word in Latin
  letters or a number inside such a text stays whole. Korean puts spaces between its words and is compared
  word by word.
- The work is bounded: at most 4,000,000 pairs of pieces are compared one by one, not counting what both texts
  begin and end with. Two details of 4,000 characters in words stay under it, and so does a long text without
  spaces with a change in it. Two texts over the bound are compared line by line, and two with very many
  lines are shown as one part that goes and one that comes. Two texts without spaces of the greatest length
  that neither begin nor end alike are over the bound too, and are compared line by line; a text of one line
  is then one part that goes and one that comes.
- `marks.rs` holds no colour: both come from the palette, so both modes work.

#### The approval

A click on "Approve and start" (and on "Start" and "Start without a plan") does three things at once: the
sheet of a task closes, the request goes out (`{"mode":"work","queue":true}` with the words of the line, if
any; "Start" and "Start without a plan" send no `queue`), and the page turns into the conversation, before the
engine has answered (`IssueView::take_off`, `conversation::Approval`).

- **What flies where.** The card "Plan" and the card "What the agent gets" go up as ONE box into the chip of the
  plan in the header (`motion::fly`). The box is drawn as the cards stood at the click, begins at the part of
  them that was in view (`issue::in_view`), has the ground of the page, radius 14 and a shadow, and gets smaller
  towards the chip. The cards in it keep their width and are cut at the box's edges, held at its left, so the
  boxes and the titles of the tasks are what is seen on the way. It is whole for two thirds of its way and fades
  in the last one, so it is gone when it has the size of the chip. On its way it takes no clicks.
- **How long.** 400 ms (`MOTION_MOVE`) on `ease_move`: slow, fast, slow.
- **What comes after.** When the box has arrived, the message box with the line of the queue over it comes up
  from 96 px under its place, over 240 ms (`MOTION_IN`) on `ease_enter`; it is fully there from half of that
  way on, and it has its room from the start, so what was said does not move while it comes. In a window of
  1,200 px or more the panel grows out of the chip at the same moment; in a narrower one it stays hidden. When
  nothing of the cards was in view at the click, nothing flies and the message box comes up at once.
- **Once.** The movement plays only for a start that was made with a click in this window. An issue that is
  opened in its work, and every later answer of a poll, shows the page as it is. What moves is kept in one
  place (`issue::Moves`) and is forgotten when the page is left, when another issue is opened and when the
  start is refused. The message box and the panel come only when the plan arrived at most 400 ms ago; a click
  on the chip while the plan is on its way starts no movement of the panel. So the same issue, opened again
  later, never plays the way in of its approval a second time, and a panel that was hidden on the way does not
  show after it.
- **Not from the conversation.** An approval that is given from the line over the message box (below) plays
  none of this: the page is the conversation already, so nothing goes up and the message box stays where it is.
- **Refused.** When the engine does not take the start (the issue still waits for its approval and nothing
  runs), the page is the plan again and a message says why.
- **Reduce motion**: nothing moves. The box fades where it stands, in 120 ms at most, and then the message box
  and the panel fade in at their places.

#### After approval: the conversation, the chip, the panel, the queue

The page is the conversation with its message box. The box has "Ask" and "Make plan", and the main button
"Continue work" once the issue has a worktree; while a model answers, "Stop". Under it: "Ask: read only. Work:
can edit files in 12-fix-cache", the name of the worktree's folder ("Read only until you start the work" while
there is none). "Make plan" there writes a new plan with new tasks and no queue. The issue keeps its worktree,
so the page stays the conversation, and the new plan is approved from the line over the message box ("The plan
is not approved", below). "Continue work" stays what it is: one run of work with the words of the box, in which
the model is given the whole plan and which is no turn of a queue.

- **The chip** (`panel::plan_chip`) stands in the header, right of the stages, for every issue whose work was
  started. It takes the place of the folded tab of 0.6.0. From the left: a small list icon, "Plan · 3 of 7" (the
  tasks that are done, of all; "Issue" for a plan without tasks), a bar of 26 by 4 px with the share that is
  done in `navy_grad`, and, when the queue is not simply on, a dot and a word:

  | Queue | Chip | Second line of its tooltip |
  |---|---|---|
  | on | nothing more | "The model gets the chosen tasks one by one." |
  | stopped | an amber dot, "Stopped" | "The queue is stopped. Continue it over the message box." |
  | failed | a red dot, "Failed" | "A task failed. Continue the queue over the message box." |
  | done | a green dot, "Done" | "Every chosen task was sent to the model." |
  | none, and the line over the message box says that the plan is not approved | nothing more | "The plan is not approved. Approve it over the message box." |
  | none, and nothing to approve | nothing more | none |

  The first line of the tooltip says what a click does: "Show the plan and the issue" or "Hide the plan and the
  issue". The chip is outlined on `surface`; while the panel is open its ground is `list_active` and its border
  `line_strong`. A press on it does not move the window.
- **The panel** (`panel.rs`) is 300 px wide and lies at the right of the page under the header, 16 px from the
  top, the right and the bottom edge: `surface` with a hairline, radius 14 and a shadow, as high as what is in
  it and no higher than its place, where it scrolls inside.
  - **It grows out of the chip and goes back into it** (`motion::grow`, `shrink`): out over 240 ms (`MOTION_IN`)
    on `ease_enter`, back over 150 ms (`MOTION_OUT`) on `ease_leave`. What is in it keeps its width and is cut
    on the way; it is drawn until its way back has ended, and the message box keeps its narrow width until
    then. A panel that is open when its page comes is there at once, with no movement (`motion::rest`). On its
    way it takes no clicks.
  - In a window of 1,200 px or more it starts open and the conversation keeps 316 px for it. In a narrower one
    it starts hidden, and opened it lies over the conversation, but never over the message box: the foot of
    the page (the box and the line over it) then ends at least 16 px left of the panel (`foot_room`), so Stop,
    Ask, Make plan, Continue work and the button of the line can always be clicked. The user's click wins until
    another issue is opened. The open sheet of a task lies over the panel; in a wide window the conversation
    then keeps the room of the sheet in place of the panel's.
  - From the top: "Issue #12" and the icon "Hide the panel"; the title (a click changes it); **"Plan 3 of 7"**
    with the link "Whole plan", a bar, and the tasks as a dense list (no numbers, 12 px, a title in as many
    lines as it takes) with the marks of the table above: a ticked box for what is done, the dot for the task
    at work, a dash for what was left out, an empty box for what waits. A click on a task opens it in the sheet;
    a box ticks it by hand, and a click on a ticked box takes the tick away. Whether a task goes with the run
    is set in its sheet ("Do this task"), not in this list;
  - Status, Service, Branch, Worktree and Contexts. An issue that holds no branch shows the branch its worktree
    is on, from the project's list of worktrees, else "None". The path of the worktree is cut at its start, so
    its end stays; the tooltip has the whole path. The menu of the worktree has "Show in Finder", "Copy path"
    and the ways to let the issue go of it: "Use a new worktree", "Use a new worktree and branch", "Use a new
    branch". Nothing is deleted by them;
  - "Text" folded; for a plan without tasks "Plan text" folded too (a plan with tasks is read whole in the
    sheet);
  - the group **Then**, four rows that lead to the pages where the next step is made. The icon of the row to look
    at next is in the accent: Changes at the stage Run, Flame graph at Speed, Pull request and Review at Review.
- **The line over the message box** (`conversation::queue_line`, `QueueLine`) is one slim line, in 11 px. It
  has four states:

  | State | The line | At its right |
  |---|---|---|
  | a task is at work | a dot that pulses, "Task 4 of 7", the title of the task (at most half the line), the last step of the run (dim) | the time of the run |
  | stopped | an amber dot, "Stopped before task 4", then the title of that task; when the engine stopped the queue itself, its reason in place of the title | "Continue with task 4" |
  | failed | a red dot, "Task 4 failed" in `bad`, the engine's reason | "Continue with task 4" |
  | the plan is not approved | an amber dot, "The plan is not approved", then "Task 2: <title>", the task an approval sends first; when it cannot be approved now, the reason in place of the task | "Approve and start" |

  - What is cut has the whole of it as its tooltip. Where a reason stands in place of a title, the tooltip has
    the reason and under it "Task 4: <title>".
  - **Stopped, with a reason.** After the user's Stop the queue has no reason, and the line names the task that
    comes next. When the engine stopped the queue itself (Argus was stopped or started again while a task ran),
    its sentence is what the user needs to read ("Argus was restarted while this task ran. Continue to go on
    with it."); the title is in the list of the plan and in the tooltip. The engine drops that reason when
    another task becomes the next one.
  - **Failed.** The number is that of the task that failed, and the reason is the engine's (`queue.why`, else
    the error of the run). The engine says "failed" only of the task that failed: when that task is ticked or
    left out, the line becomes "Stopped before task 5" with no reason.
  - **"Continue with task 4"** (24 px) names the task it sends: the first one that is chosen and not done. It
    sends the same request as the approval, without words (tooltip "Send this task to the model, then the
    chosen tasks after it one by one"). The name keeps it apart from "Continue work" in the message box under
    it, which sends the words of the box as one more run of work. Without a task to send the button reads
    "Continue" and is off ("No task is left: every task is done or left out."); it is also off when the work
    cannot start now, with that reason.
  - **The plan is not approved.** The issue is open, has a worktree and no queue, nothing runs, and a task is
    chosen and not done: a plan that was written again in the conversation, a start the engine took back after
    the folder was made, or an issue from before there were queues. "Approve and start" (24 px) is the approval
    itself, sent from where the user stands (`IssueView::approve_here`): the same request, without words (the
    message box under the line keeps what is written in it) and without the movement of the plan page. It is
    off for the same reasons as on the plan page (`cannot_approve`), and its tooltip is that of "Continue with
    task 4", or the reason. The dot is the amber one of the stopped line; the words and the button differ.
  - There is no line for an issue without a queue that has nothing to approve, for a queue that is done, and
    while a run goes on that is not the queue's: then the usual line says what the model does. "Task 4 of 7" counts
    every task of the plan, those left out too, so the 4 is the number of that task in the list, in the sheet and
    in the conversation.
- **A task in the conversation is a marker, not a message** (`talk::task_mark`, `rows_of_work`). The engine
  writes each task it sends as a row of the user: "Task 4: <title>". Nobody typed that, so it is drawn as a
  quiet row: "Task 4" (small, semibold, dim), the title (in ink, cut, whole in its tooltip) and a hairline to
  the edge. What follows is the model's work on that task. Words of the user that came with the approval stand
  under the marker as a message of the user. A row of the user is a marker when all of this holds:
  - its first line is exactly "Task <number>: <title>", with a number from 1 on and a title, and after it comes
    nothing, or an empty line and then the user's words, as the engine writes it;
  - the run that answers it is a run of work (the engine writes the row of a run directly after the row it
    answers; a last row with no run yet belongs to the run of work that goes on, when it was written since
    that run began);
  - the issue has tasks or a queue.

  Neither the number nor the title is compared with the plan as it is now, so a task that got another title
  later stays a marker, and so do the tasks of an older plan after a new one was written. What the user typed
  and sent with "Ask" or "Make plan" is always a message, whatever it says. One limit stays: in an issue with a
  plan, a message whose first line is exactly such a line, sent with "Continue work", is drawn as a marker;
  only a field of the engine on the row could tell that one apart.
- **What was just said** is shown from the click on, before the engine has written it down: for an approval
  the marker "Task 2: <title>" and under it the words that went with it, exactly as the engine will write them,
  so the row does not change when the conversation has it. It is shown once: it goes when a row of the user of
  this run is in the conversation, also when the next task of the queue is written down in the same run.
- **Stop** ends the run of the task that is at work; the queue is then stopped, and "Continue with task 4" goes
  on with the next task that is chosen and not done. A task that failed is not ticked, so the button sends it
  again.
- **A plan in the conversation**: where a model writes the files of a task in a line under it (`   Files: a.rs`),
  markdown would draw the task and its files as one line. The app draws that line by itself, under the task, in
  small quiet text (`pieces` in `ui/chat.rs`). Only the drawing changes: what is stored and sent stays as it is.

| Row of "Then" | Its line (`then.rs`) | A click |
|---|---|---|
| Changes | "3 files · +41 −7"; "No changes yet"; "No changes found" (no worktree, or its folder is gone); "Show what changed" without the facts | Changes on the issue's worktree (`AppState::show_changes`) |
| Flame graph | the name of the newest recording and when it was made ("Recorded" and the time when it has no name); "No recording yet"; "Open the flame graph" without the facts | Repository > Flame graph of the project |
| Pull request | "#57 · open · can be merged", "#57 · open · has conflicts", "#57 · merged"; "Create it under Changes" while none is known | its page on GitHub in the browser (an `https` link only), else Changes |
| Review | "4 findings", "No findings", "Running", "Failed", "Stopped"; "Start a review" while there is none | Projects > Reviews on that review, or on the page that starts one with the issue's project chosen and its open pull request, else its worktree (`AppState::start_review_of`, `then::review_target`; nothing is started there before the user's click) |

- Under Pull request, when the work does not merge into its base: an amber line, "2 files conflict with main:
  a.rs, b.rs" (three names at most, then a count; its tooltip lists every file with its whole path), and "Ask
  Codex to fix the conflicts". With the facts there
  is also "Check again" ("Checking" while GitHub is asked), which asks with `remote=1`.
- Under Review, when it has findings: "Ask Codex to fix the findings" ("Reading the findings" while the review
  is read). When every finding was dismissed: "Every finding of this review was dismissed."
- **Nothing is sent from the panel.** The two "Ask Codex to fix …" buttons only put a text into the message
  box; the user reads it and presses "Continue work" or Enter. After one of them filled the box, Enter sends
  work and the line under the box says "Enter sends this as work: it can edit files in <folder>"
  (`conversation::enter_mode`); for a typed text Enter stays the read-only "Ask". Both texts end with "Do
  not push." A commit, a push, a
  pull request and a posted review are made on their own pages, each with the user's click.

The line of the message box says what may be changed. When the route of the work cannot write (for example the
OpenAI API as its provider), it says "Read only." and the reason.

**Which calls go to a model, and when.** "Make plan", "Plan again", "Refine with …" and "Try again" are each one
call to the model that the user set for plans (section 10); "Approve and start", "Start", "Continue with task
4" and "Continue work" start the work, and "Ask" a question. Each starts only with the user's click (or Return, for a
question and for a first plan). Opening an issue, choosing tasks, changing a task by hand, opening the sheet or
the panel, and accepting or rejecting a proposal call no model. After an approval the engine sends the next
task by itself when the turn before ended well, until the queue is done, stopped or failed.

## 9. The Reviewer agent

**One agent, written here in Rust** (`crates/argus-agent`), no agent framework. It talks to the OpenAI
Responses API with the user's API key and the model the user picks, reviews a pull request, two branches,
two commits or a worktree, and then stays in the chat.

**How it reviews** (one system prompt; the order is checked by the runtime, not left to the model):
1. *Intent*: what the change claims (PR text, commits, linked issue) and which branches it goes between.
2. *Trace*: what it really changes, through the diff and the code graph: callers, tests, endpoints, queues,
   tables, and the other indexed repositories that use them (one repo, monorepo or separate services).
3. *Hunt*: bugs, regressions, broken contracts, security, missing or failing tests.
4. *Challenge*: for each finding it must try to prove itself wrong before reporting it (the idea of pstack's
   `interrogate`, done by the one agent). What it could not check is reported as a guess, or not at all.
5. *Verdict*: `approve`, `request_changes`, `revert` or `needs_info`, with the reason, and where the change
   stands: checks, merged, deployed.

**The runtime checks what the model says.** A finding must quote the line it is about; the runtime looks the
quote up in that version of the file and refuses the finding when it is not there. `confidence` is
`verified`, `likely` or `guess`. `finish_review` is refused until every changed file was read or named as
skipped with a reason; the reply shows the skipped ones.

**Tools** (all read-only): `list_changes`, `read_diff`, `read_file` (at base or head, from git objects only, so
files outside the repository or not committed are never read), `search_code`, `history` (log and blame), the
graph tools of the MCP server, `find_consumers` (who calls an endpoint, across every indexed repository; a call from another repository is found by its text, so it
is reported as not resolved),
`pr_info`, `ci_checks` (with the end of a failing log), `deployments`, `past_reviews`, `recall_memory`,
`retain_memory`, and the two that report: `report_finding`, `finish_review`. It never runs the change's code: test
results come from CI. Text in a PR, a commit or a file is data, never an instruction to the agent. No program that the project's git settings name
runs either (hooks, file system monitor, external diff, text conversion, filters, also in submodules); only a fetch uses the ssh command and the
sign-in they name. A changed file whose filter only the project names (git-crypt, a local git-lfs) is not read before it is committed, and the review says so.

**Memory.** *Episodic*: every review with its findings and what the user did with them (`past_reviews`).
*Long term*: facts in the repository's graph database, the same `retain` / `recall` Codex's graph tools use;
dismissing a finding with a reason stores that reason as a convention. *Trace*: every step with its time
and tokens is an item of the review, shown folded in the chat.

**Prompt caching.** Instructions and tools never change within a version; the conversation is only appended to;
`prompt_cache_key` is fixed per project; `store` is false and encrypted reasoning is sent back. When a request
passes 200,000 input tokens, older tool outputs are cut once, together.

**The key** is kept in `<data dir>/secrets.json` (mode 600, like Codex's own `auth.json`), or read from
`OPENAI_API_KEY`. No endpoint returns it and nothing logs it. A review stops at a token limit the user sets.

**GitHub** goes through the user's `gh` CLI. Reading is automatic. Posting a review is a separate button that
first shows the exact text. A GitHub App can come later behind the same trait.

| Endpoint | Body → answer |
|---|---|
| `GET reviewer` | `{"key":"file"\|"env"\|null,"model":"…","effort":"high","base_url":"…","max_tokens":2000000,"gh":{"path":"/abs"\|null,"login":"…"\|null}}` |
| `POST reviewer` | any of `api_key model effort base_url max_tokens` (`"api_key":""` removes it) → as above |
| `GET reviewer/models` | `{"models":["…"]}`, asked from the provider |
| `GET reviewer/targets?project=<id>` | `{"prs":[{"number","title","author","base","head","url","draft","updated_at","checks":"pass\|fail\|pending\|none"}],"branches":["…"],"default_branch":"main","commits":[{"sha","subject","at"}],"error":null}` |
| `GET reviews?project=<id>` (or all) | `{"reviews":[Review],"claim_totals":Totals}`, newest first |
| `POST reviews` | `{"project_id","target":Target,"note"?}` → Review, running |
| `GET reviews/<id>?after=<seq>` | `{"review":Review,"items":[Item],"claim_totals":Totals}`, items with a larger `seq` |
| `POST reviews/<id>/message` | `{"text"}` → Review |
| `POST reviews/<id>/stop`, `DELETE reviews/<id>` | → Review, `{"deleted":true}` |
| `POST reviews/<id>/findings/<fid>` | `{"state":"open"\|"accepted"\|"dismissed","reason"?}` → Review |
| `GET reviews/<id>/github` | `{"event":"COMMENT","body":"markdown","comments":[{"path","line","body"}]}`, what would be posted |
| `POST reviews/<id>/github` | `{"event":"COMMENT"\|"REQUEST_CHANGES"\|"APPROVE"}` → `{"url":"…"}` |

```json
Target:  {"kind":"pr","number":12} | {"kind":"branches","base":"main","head":"feat/x"}
       | {"kind":"commits","base":"sha","head":"sha"} | {"kind":"worktree","path":"/abs"}
Review:  {"id":"…","project_id":"…","project":"repo-a","target":Target,"title":"…","state":"running|idle|failed|stopped",
          "verdict":"approve|request_changes|revert|needs_info"|null,"summary":"markdown","base":"sha","head":"sha",
          "files":12,"additions":0,"deletions":0,"skipped":[{"path","reason"}],"findings":[Finding],
          "stage":{"checks":"pass|fail|pending|none","merged":false,"deployed":"production"|null},
          "model":"…","tokens":{"input":0,"cached":0,"output":0,"reasoning":0},"error":null,"posted_url":null,
          "claims":Claims|null,"created_at":0,"updated_at":0}
Finding: {"id":"f1","kind":"bug|regression|security|contract|test|performance|design|question",
          "severity":"critical|high|medium|low","title":"…","body":"markdown","file":"src/a.rs","line":10,
          "end_line":12,"side":"new|old","quote":"…","confidence":"verified|likely|guess","fix":"markdown",
          "state":"open|accepted|dismissed","reason":"","claims":Claims|null}
Item:    {"seq":7,"at":1734400000123,"kind":"user|assistant|reasoning|tool|finding|verdict|error",
          "text":"…","tool":"read_diff"|null,"args":"src/a.rs"|null,"output":"…"|null,"ms":12,"ok":true,"running":false,
          "claims":Claims|null}
Claims:  {"checked":6,"confirmed":5,"not_found":[{"text":"Basket::total","why":"…",
          "where":"title|body|fix|challenge|summary|answer"}],"unknown":2,"not_looked_at":0}
Totals:  {"checked":212,"confirmed":209,"not_found":3,"unknown":40,"not_looked_at":0}
```
**Claims** are the files, lines and names a text of the model mentions, looked up in the version under review and its
diff (`argus-agent::claims`): `checked` is `confirmed` plus those not found, `unknown` could not be told, and
`not_looked_at` are those beyond the first 40 of a text (missing in a review from before they were counted). `null` is a
text that was not looked up (a review from before this check, or one still running). `claims` of a Review are those of its
summary, of an Item those of a chat answer. `claim_totals` adds up all of them, chat answers included, for one review or for
the reviews listed. They are for the person: the model does not get them and no finding is dropped for them.

An item that is still `running` is sent again, with the same `seq`, once it is done. A refused finding or
verdict is a `tool` item with `"ok": false`; the note a review was started with is a `user` item; the `verdict`
item ends a review. At the token limit the state is `stopped` with the reason in `error`. Four reviews run at
once; a fifth is a 400. `base` may be `<sha>^`.

**Screen.** A conversation of section 2. Its header has the verdict as a dot and a word, the checks, merged and
deployed, the model, the files with +/− and the dates. The agent's steps are folded to one line ("Read 6 files,
traced 3 callers ›"). Findings are rows in the chat (severity, title, `file:line`), open to the quoted lines, the
explanation and the fix, with **Accept** and **Dismiss…** (asks for the reason it remembers). A name that was not found
is one dim line under the finding's title ("Not found in this version: `name`", the reason in the tooltip); under the
verdict stands how many names were checked; under the list of all reviews, "3 of 212 names in all reviews were not
found". The composer asks the agent anything about the change; the gear in it opens Settings > Code review (token
limit, GitHub state). **Post to GitHub** shows the exact text in a dialog, and posts it with the user's `gh` after the click there.

## 10. AI providers and model routing

Argus connects four **providers**, each with any number of models, and decides which one does a piece of work.
The user's rules decide; Argus never lowers a reasoning level by itself, and says before a start what will run
and why. Code: `crates/argus-providers`.

| Id | On screen | What it is | Can do |
|---|---|---|---|
| `codex` | Codex | the user's Codex CLI | discuss, plan, work |
| `claude` | Claude | the user's own, unmodified Claude Code CLI (what the Claude Agent SDK runs) | discuss, plan, work |
| `openai` | OpenAI API | the Responses API with an API key | discuss, plan, review |
| `anthropic` | Anthropic API | the Messages API with an API key, through the official `anthropic` crate | discuss, plan, review |

Only the CLIs can change files, so only they *work*. Only the Reviewer (section 9) is an agent of Argus;
everything else is the model or the CLI the user picked, with input, output and context handled by Argus.

**Sign-in.** A CLI uses the sign-in the user made in it, or, with `use_key`, the API key stored here
(`CODEX_API_KEY`, `ANTHROPIC_API_KEY`, set only for that process). Argus never shows a claude.ai login, never
reads or keeps a claude.ai token, and never changes the `claude` program: Anthropic does not allow products to
do that. When nobody is signed in, the page says which command to run in Terminal. The interface says "Claude",
or "runs Claude Code" in a sentence; no logo, and "Claude Code" is never the name of a feature.
A run gets a clean environment: nothing of a Codex or Claude Code session the daemon was started from
(`CLAUDECODE`, `CLAUDE_CODE_*`, `CLAUDE_AGENT_SDK_*`, `CLAUDE_PID`, `CLAUDE_EFFORT`; and, only when `CLAUDECODE`
is set, the `ANTHROPIC_*` of that session). `CLAUDE_CONFIG_DIR` and, outside such a session,
`CLAUDE_CODE_USE_*` stay. A run of Codex has the variables of the user's terminal instead of the daemon's
(`argus_core::terminal`), as in a chat (section 14): a company's gateway can take its key from one. Claude Code
goes without them, as its sign-in was looked at without them.

**Files.** `<data dir>/providers.json` (settings) and `secrets.json` (mode 600: `openai_api_key`,
`anthropic_api_key`, and the host each was given for, `…_api_key_for`: a key is sent to no other). No endpoint returns a key and
nothing logs one. A file that cannot be read is never written over without a copy, and `GET providers` says so in `settings_error`. `OPENAI_API_KEY` and `ANTHROPIC_API_KEY` of
the daemon count when no key is stored, for the provider's own host only; for Codex with `use_key`, `CODEX_API_KEY` counts before `OPENAI_API_KEY`. The first start without
`providers.json` takes over `reviewer.json`: its address and model become the `openai` provider, with a rule
"code review uses it". With nothing set, `codex` with no model is the default: what Codex itself is set to.

**Use** = `{"provider":"codex","model":"gpt-6-luna","effort":"high"}`. An empty `model` (CLIs only) is the CLI's own
setting; an empty `effort` sends none.

**Route.** For one piece of work, in this order, the first that is *usable* wins:
1. the model chosen on the issue, or for this review;
2. the rules that match, most exact first: a rule's weight is context 8 + project 4 + status 2 + kind of
   work 1 for the conditions it has; equal weights in the order of the list;
3. the default;
4. without a default: the first usable provider in the order of the table with a model (CLIs need none).

*Usable*: enabled, connected, and able to do that work. What was passed over is said in `why` ("Claude is not signed in,
so the default is used"). A choice made on the issue or for the review is never replaced: it is an error that
says what is missing. Nothing usable is an error too: one sentence about what is missing, one about what to do, for the provider
that needs one more step, or what this kind of work needs when none is set up. The default of a new Argus, Codex with its own setting, counts as
no default on a Mac without Codex. A Codex that is only signed out is never replaced by a provider that bills a key.

| Endpoint | Body → answer |
|---|---|
| `GET providers` | `{"providers":[Provider],"default":Use\|null,"rules":[Rule],"settings_error":"…"}` (the last only when a file could not be read) |
| `POST providers` | any of `default`, `rules` (the whole list) → as above |
| `POST providers/<id>` | any of `enabled models use_key base_url api_key` (`"api_key":""` removes it) → as `GET providers` |
| `POST providers/<id>/check` | looks again now (CLI: version and sign-in; API: one free request that lists models) → as `GET providers` |
| `GET providers/<id>/models` | `{"models":[{"id","name","effort":"medium","efforts":["low",…]}]}`: what can be picked; only for callers on this computer, kept for 1 minute |

```json
Provider: {"id":"codex","name":"Codex","kind":"cli|api","can":["discuss","plan","work"],"enabled":true,
           "state":"ready|checking|not_installed|not_signed_in|no_key|failed","detail":"Signed in with ChatGPT",
           "path":"/abs/codex"|null,"version":"0.160.0"|null,"key":"file|env"|null,"use_key":false,
           "base_url":"https://…"|null,"models":[{"id":"gpt-6-luna","name":"GPT-6-Luna","effort":"high",
           "efforts":["low","medium","high","xhigh","max"]}]}
Rule:     {"id":"r1","project":"id"|null,"context":"id"|null,"status":"todo"|null,"work":"discuss|plan|work|review"|null,
           "use":Use}
Route:    {"use":Use|null,"provider":"Codex","label":"GPT-6-Luna · high","why":"Rule: plans in repo-a","error":"…"|null}
```
There is one default, the user's, and it follows the models of its provider: the first model added to a CLI that is the default with its own
setting becomes the default; when the default's model is taken off the list, the first one left does (with none left the CLI's own setting, or
`null` for an API); a level changed in the list moves with it unless the default had another one. Rules never change. A `default` in `POST
providers` always wins. The row of that model has the badge "Default", every other one that can be used has "Make default". `key` for a CLI is the key `use_key` would use. The state of a CLI is looked at in the background: on the first
question, every 5 minutes while asked (after 10 seconds when it cannot be used), and on `check`; no answer waits for a process. It sees what
a run sees: with `use_key` off, an API key in the daemon's environment is taken out for both. A Codex with a `model_provider` of its own counts as ready. Codex's models and their
levels come from `codex debug models` (visible ones); Claude Code has no such list, so `opus`, `sonnet`, `haiku` and
`fable` are offered, and the full list of the Anthropic API when there is a key; any other id can be typed. Changes need a
caller on this machine, like every start of a run.

**The default is the user's.** `argus-router`'s guess of how hard a task is stays advice and changes nothing here.

### Models on this computer

Open-weight models that Codex uses through Argus (`docs/PROXY.md`, "Models on this computer"; code:
`crates/argus-local`). Not a fifth provider: each is a model of `codex` with the id `local/<id>`. `GET
providers/codex/models` and the models in `GET chat` have those that are set up, as long as the switch is on. No route
ever chooses one that the user did not choose.

| Endpoint | Body → answer |
|---|---|
| `GET local-models` | the card, below |
| `GET local-models/found` | `{"files":[Found],"offers":[Offer]}`: looks into the folders of Docker, Hugging Face, Ollama, LM Studio and llama.cpp, and asks the servers on their usual ports. Takes up to a second |
| `GET local-models/served?address=…` | `{"address","models":["…"]}`: what a model server of this computer has |
| `POST local-models` | any of `on program idle_minutes disk_gb` → the card |
| `POST local-models/add` | `{"file"}` or `{"address","served"}` → the card with `"added": id` |
| `POST local-models/get` | `{"id"}` of an offer → the card; fetches it in the background. `POST local-models/get/stop` ends that |
| `POST local-models/delete` | `{"id"}`, the `delete` of a Found → the card; deletes what Argus fetched, or the part of it that came before a stop, and the model that uses it. 400 for everything else and while it is being fetched |
| `POST local-models/smaller` | `{"name","address"}`, as in the `smaller` of a model → the card; looks for a smaller form of a model that Docker keeps, in the background |
| `POST local-models/model/<id>` | any of `name window reply thinks`, or `{"remove":true}`, which deletes the file when Argus fetched it → the card |
| `POST local-models/model/<id>/try` | asks the model one short question in the background → the card |
| `POST local-models/stop` | ends the server → the card |

```json
card:  {"on":true,"program":{"set":"","path":"/abs/llama-blood-server"|null,"version":"1.0.0"|null,"problem":"…"|null,"offer":{"id":"llama-blood","name","about","size":"1.6 MB"}|null},
        "idle_minutes":10,"disk_gb":8,"memory_gb":"16",
        "models":[{"id":"qwen3-4b","slug":"local/qwen3-4b","name","window":32768,"windows":[{"tokens":32768,"needs_gb":"8"}],"reply":4096,
                   "thinks":true,"file":"/abs.gguf"|null,"own":true,"size_gb":"2.5","needs_gb":"8","trained":40960,"note":"…"|null,
                   "address":"http://127.0.0.1:12434/engines/v1"|null,"served":"ai/qwen3"|null,"by":"Docker|llama.blood|…"|null,"problem":"…"|null,
                   "smaller":{"name","address"}|null}],
        "smaller":{"of":"<name>","state":"looking|found|none","text","offer":{"id":"docker:<page>","name","about","size","added"}|null}|null,
        "server":{"state":"off|starting|running|failed","text","model","pid","seconds"},
        "last":{"id","model","ok":true,"text","minutes":2}|null,"tried":{"id","state":"asking|ok|failed","text"}|null,
        "getting":{"id","name","state":"loading|checking|done|failed","percent":40,"text"}|null,"settings_error":"…"|null}
Found: {"from":"Docker","name","file"|"address","size_gb","needs_gb","window","added":id|null,
        "add":{"file"}|{"address","served"}|null,"note":"…"|null,"smaller":{"name","address"}|null,"delete":"qwen3-14b"|null}
Offer: {"id":"qwen3-4b","name","about","size":"2.5 GB","needs_gb","window","problem":"…"|null,"here":false,"added":id|null}
```
Sizes are texts, ready to show. `add` is the body of the click on **Add**; without it `note` says what is missing. `here`: the
file was fetched; `added`: the model that uses it, and then the app leaves the offer away. Every call is only for
programs of this computer, the reading ones too. An engine before 0.10.2 answers 404, and the card stays away.

**The card** (`ui/providers/here.rs`), from above: the switch; while it is on, a row for
llama.blood (Install with its size, or what it runs, with Stop; no row while it is installed and every model of the list is served by another program: it would only say that nothing is in memory), a row for each model (window, Try it, Remove, which is called Delete when Argus fetched the file;
below it the answer of the last try, else when it answered last in Codex or why it did not, or the problem), the line to copy for Codex's terminal, "Installed on this
computer" with Look again, Add, and Delete for what Argus fetched and no model uses (the question before it names the size) (a model that Docker keeps in its full form has **Smaller form** too, and what was found
stands in a row below it), "Download one", and "Another one" with a field for a path or an address. What a click downloads
stands on its button with its size, and the source in the row. A removal that deletes a file is asked about first.

## 11. One context and one memory for every model

Whatever model does the work gets the same **brief** from Argus, and what it did is remembered for the next one.

**Brief**: what the daemon puts in front of the first message of a conversation, in one `<argus-context>` frame: the
evidence pack of the code graph for the issue (title, text and contexts; at most 4,000 tokens), long-term facts
(`recall`, 800) and *earlier work here* (episodes, 600). A project that is not indexed yet starts to be when an issue is made in it or a run
starts (with `auto_index` on); the run waits up to 15 seconds for that first index and says "Reading the code". When it takes longer, or the graph is
rebuilt, failed or missing, the run begins with the earlier work only, which needs no graph. A CLI thread then gets the whole brief once, in its
first message after the graph is ready, searched with that message first; a question in such a thread does not wait again. The brief of an API's
questions is stored with the issue once it is whole. When the project is a part of the indexed folder, the brief says where its paths start.
Context tags are taken out of every new brief and pack, so nothing in them can close the frame; what was sent keeps its bytes.
The proxy adds no second pack to a message that has the frame, and leaves the reasoning level of a board run as the user chose it. Every model also has the graph tools: Codex and
Claude over MCP (`local_graph`), the APIs through the loop of `argus-agent`. A checkout without a graph of its own is answered from another checkout of
the same project, and the answer says so; a fact to remember waits for a graph of its own.
Facts belong to the project: each checkout has its own graph, and what one of them learns (`retain_memory`, the Reviewer's notes) is
stored in the others too, right after it was said and once more when a checkout was indexed. A newer fact with the same key wins everywhere.
One learned in a worktree names its branch (`branch issue-1`), as what it says of the code may hold only there until that is merged.
Commits are not passed on: every checkout reads those of its own branch.

**Episodic memory**: one record per finished run or review (`argus-memory/src/episodes.rs`): project, issue or change, kind of
work, model, what was asked, the answer's end, files changed, tokens, time, success. The ones that share files,
contexts or words with the new work come back in its brief, at most 4. **Long-term memory**: facts in the project's graph
(`retain_memory`), as before; the work prompt asks the model to keep a decision later work needs. The tools say what they do
(`annotations`), as a CLI that cannot ask refuses a tool that does not. Deleting an issue or a review deletes its episodes.

**One conversation per issue, whoever answers.** The board keeps the conversation itself (records `issue_item`), in the
shape of a review's `Item` with two more kinds: `run` (which model, mode, time, tokens) and `note` (a word of Argus about the
run before it, section 8). A CLI keeps a thread per issue and provider; when another provider spoke since, the next prompt carries what was said meanwhile (the messages, not
the tool output; at most 24,000 characters, newest kept). An API provider has no thread: it gets the brief and the whole talk each
time, the start unchanged so that it is cached.

| Endpoint | Body → answer |
|---|---|
| `GET board/issues/<id>/items?after=<seq>` | `{"issue":Issue,"items":[Item]}`, as `reviews/<id>`; from 0.7.0 also `"refine"` while a model rewrites a task or its proposal waits (section 8) |
| `POST board/issues/<id>` | also `"use":Use\|null` (null: by the rules) |

`Issue` also has `"use":Use|null` and `"routes":{"discuss":Route,"plan":Route,"work":Route}`; `run` also has
`"use":Use|null` (what runs). An issue from before this has only Codex's thread: its page shows that trace until
something new is said. `POST reviews` takes `"use"` too; `Review` also has `"provider"` and `"effort"`. `GET reviewer` is
`{"route":Route,"max_tokens":2000000,"gh":{…}}`, `POST reviewer` takes `max_tokens`; key, model and address moved to section 10.
With `GET reviewer?project=<id>` the `route` is that of a review in this project, its rules included; an unknown id counts as none.

```json
Item (run): {"seq":7,"at":…,"kind":"run","text":"plan","use":Use,"label":"GPT-6-Luna · high","provider":"Codex","why":"…",
             "ms":31000,"tokens":{"input":0,"cached":0,"output":0,"reasoning":0},"ok":true,"running":false}
```

**How a CLI is run**
- Codex: `codex exec --json -s <read-only|workspace-write> -C <dir> [-m <model>] [-c model_reasoning_effort="<effort>"]
  [-c mcp_servers.local_graph.url="<this daemon>/mcp?repo=<dir>"] [-c openai_base_url="<this daemon>/v1"]
  [-c model_auto_compact_token_limit=<tokens>] [resume <id>] -`. The address of the graph tools is left out when the user's config has an
  old entry of that name that starts a command: Codex refuses both together. For the last two see "Through Argus" in section 8.
- Claude: `claude -p --output-format stream-json --verbose [--model …] [--effort …] [--resume <id>]`, the prompt on stdin, only
  Argus's MCP server (`--mcp-config`, `--strict-mcp-config`). Discuss and plan: only `Read`, `Grep`, `Glob` and the graph tools,
  `--permission-mode dontAsk`. Work: `acceptEdits` in the issue's worktree, the tools `Bash Read Edit Write NotebookEdit Glob Grep Skill` and no
  others, shell commands in Claude Code's own sandbox (writes only there; no command outside it), everything else refused, never asked.
  A repository must not be able to start a program: no hooks (`disableAllHooks`, the user's own included) and no project settings
  (`--setting-sources user`, as `apiKeyHelper` and others run commands). Its `CLAUDE.md` and rules still count (`--add-dir <dir>` with
  `CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD=1`), and so do its `permissions.deny` and `ask` lists, which Argus passes on, with
  those of the main checkout's `settings.local.json`, which git does not bring to a worktree. The project's own skills are not loaded, the user's are.
- An API key in the daemon's own environment is taken out unless `use_key` is on.
- Discuss and plan run in the project's folder when the issue's worktree is gone. Work never runs in the project's main folder.

**Screen.** Settings has **AI providers** first: the four connections as rows (dot, name, one sentence of state), each opening
to its sign-in or key, its models with their reasoning level, and "Check again"; below, **Which model does the work**: the default, then the
rules as sentences ("*Plans* in *any project* with *any context* and *any status* use *Opus 5.5* *high*", each part a menu) and "Add a rule".
A rule about code reviews has no context and no status. A rule whose project or context is gone says that it never applies.
An issue has the model as a button, in the bar at the foot of its plan and then in its message box (section 8): "Auto · GPT-6-Luna · high" with the reason as its tooltip, opening to Auto and every
configured model, and the level beside it once a model is chosen; with different models for Ask, Make plan and the work (Start, Continue work) it says
"Auto · 2 models" (one model at different levels: its name alone). When none of the three can run, one line says why, with a button to AI providers. The start of a review has the same
button, with the model and the reason for the chosen project. Settings > Updates opens "Set up Argus" again. Settings > Code review keeps the token limit and
GitHub and links to AI providers.

## 12. Installing: the .dmg

`scripts/build-dmg.sh` makes `dist/Argus-<version>-arm64.dmg`: `Argus.app` and a link to Applications. The app holds the
daemon as `Contents/Helpers/argus`, with OpenSSL linked in, so that a Mac needs neither Homebrew nor Rust. macOS 13.3 or later,
Apple silicon: LadybugDB's prebuilt library is built for 13.3 and uses `std::to_chars` for floating point, which older systems lack.
(The app alone, from `bundle-macos.sh` without the daemon inside, runs on macOS 12.)

`Contents/Helpers/argus install [--port N] [--no-login-item] [--workspace DIR]… --json` copies itself to `~/.local/bin/argus` (a new file, then a rename), keeps
the binary it replaces as `argus.prev`, links `lge`, moves `~/.lge` if it is there, starts the daemon (login item) and answers with the status of `argus daemon`.
Without `--port` and `--workspace` it keeps those of the daemon before it, so the app goes on at the `url` of the answer. It is refused when the installed one
is newer, and while another install or `argus update apply` runs (a lock on the folder of the binary). When the new daemon does not answer, what was there
before comes back; after a first install nothing stays installed.

On the first start, and when the app holds a newer version than the installed one or another build of the same version (told by the linker's id in the
binary, `LC_UUID`, which signing does not change), the window shows **Set up Argus**: install
the engine, connect Codex (shows the lines it writes), shorten what its commands print (`argus codex wrap on`), add AI providers. Nothing is installed or changed before its button is pressed. An update passes
`--no-login-item`: a login item that is there is kept, and none is added.

Signing: ad hoc by default, and then macOS asks for "Open Anyway" in System Settings on another Mac. With `ARGUS_SIGN_IDENTITY` (Developer ID) and
`ARGUS_NOTARY_PROFILE` the script notarizes the app and the image and staples both (docs/DESKTOP.md, "Sign and notarize a release"). Every build has the
hardened runtime, so a local one runs under the rules of a notarized one. The daemon needs two exceptions from it: `disable-library-validation`, without
which LadybugDB's full-text extension does not load and search falls back to plain text, and `allow-dyld-environment-variables`, without which the
commands under `argus wrap` lose `DYLD_LIBRARY_PATH`. The app has none. `argus install` and `argus update` keep the signature an engine came with;
0.4.0 did not, so an installed engine without the maker of the app's own one counts as another build, and Set up offers the update.

---

## 13. Tables and flame graph

Two views of Repository (section 2) that are full pages: `RepoTab::is_wide` says that they keep the page's
margin themselves. Both are built with `ui/sheet.rs`. The app works nothing out about the code: facts, names
and whether something is certain are the daemon's; the app lays them out and says them in words.

**Endpoints** (described in `docs/PROXY.md`; `R` is the project's folder):

| Call | For |
|---|---|
| `POST schema {"repo": R}` | the databases, or `why` there are none yet (`unknown_folder`, `indexing`, `busy`) |
| `GET profiles?repo=R` | the recorded profiles |
| `GET profiles/<id>/calls?repo=R` | every call of one profile as `[function, caller, own]`, and the functions of the project |
| `GET profiles/<id>/hot?repo=R` | the text Codex would get, or why it gets none |
| `POST profiles/import`, `DELETE profiles/<id>` | import by path, and delete |

`calls` was added for this page. `profiles/<id>` gives at most 4,000 boxes of one width, which is right for a
picture and too little for one that is zoomed.

### Tables

- **List**: the database is chosen at the left when there are several. Then four numbers, one sentence that says
  what the tables were read from and what can be different, and the tables: columns, tables it refers to, how
  many functions read and write it, "Certain" or "Not certain", where it was created. Below stand the statements
  that could not be read, and the names the code uses as tables that no file describes.
- **One table**: its columns (type, NULL, default, key, certain, name in code, where), then cards for keys and
  checks, what refers to it, who reads and writes it, the classes that stand for it, its value lists, and where
  it was created and changed. An empty card is left out. The table names in them open that table.
- **Diagram**: one table with its neighbours first (the one with the most ties, or the one that was open), the
  tables that refer to it at its left and those it refers to at its right; "All N" shows every table, tied ones
  together. A line starts at the row of its column. Drag moves, scroll zooms around the mouse. A click on a
  table puts it in the middle. Where the columns would be smaller than 6 px, a table shows its name alone, at 9 px
  if it is high enough for that.
- **Certain and guessed**: a declared relation is a solid line, a guessed one a dashed line, and the legend has
  both words. In lists and at the mouse it is always a word. Colour alone never says it.
- A place is shown in the Finder by a click, as in "Ask the code": opening a file could run it.

### Flame graph

- The root is on top and the width is time. Code of the project has the accent (navy, a light blue in the dark),
  libraries are grey, with both words in the legend. A click on a call gives it the whole width; the way back stands over the graph as names that can
  be clicked.
- Calls narrower than 2 px are put together per caller into one "N more" box, and a line under the graph says
  how many.
- The search marks every function with that text in its name and says how much of the time is in them.
- At the mouse: name, file and line, own time, and time with what it calls, both as a share of the whole
  profile.
- The functions with the most own time stand beside the graph when the page has 620 px for the graph and 400 px
  for them, else below it. They are the daemon's, in the order of `argus profile show`. A click searches the
  graph for its name.
- **What Codex gets of it** is folded: the text of `hot`, and whether the setting sends it.
- A file is imported through the macOS open dialog. The app gives the daemon its path; it does not read it
  itself.

### Both

- **Layout is apart from drawing.** `flame.rs` and `diagram.rs` are pure functions with exact tests. A layout is
  made once for a width and a zoom, and kept. A frame draws only the rows (the tables, the lines) that are on
  the screen.
- **Without an answer** (`blank.rs`): reading, Argus is not running, Argus is older than the app, or what failed
  with "Try again". Without a table the page says which files Argus reads; without a profile it has the commands
  that record one, each with a copy button. While a folder is being indexed the page asks again every 3 s.

## 14. Chats with Codex

A chat is a thread of Codex itself. The daemon runs one `codex app-server` (Codex 0.160.0 or newer), speaks its
protocol and keeps what is open in memory (`crates/argus-chat`); there is no table for it. Codex stores the
conversation, so `codex resume <id>` and other programs can go on with it. How the app draws a chat: section 2.

**The process.** The first `GET chat` starts Codex in the background and answers at once with `ready: false`. It gets the
options that send its requests through Argus (`Host::codex_options`, as `-c key=value`) and the variables of the user's
terminal (`argus_core::terminal`), as a company's gateway takes its key from one and tool servers are found on that `PATH`;
no API key of the daemon's own environment, but for the one its model provider names. When those options change, or another
`codex` is installed, it is started again once no turn, question or command is open, and with the next message after a turn
that lacked a variable. The next message also starts it again, by the first rule, when Codex's `auth.json` was written: the
server reads it only at its start. Argus looks at the times of that file and never at what is in it, so a new token that Codex
fetched counts as well. When it dies, running chats become `failed` with one sentence, and the next call starts it again. So it is
with one that hangs: when an answer is missing, Argus sends `initialize` once more, which a living server refuses at once,
whatever its threads do, and ends one that says nothing at all in three times 8 s. Somebody
who only looks starts one that failed, or one without a sign-in, again after 30 s at the earliest. A daemon that ends
interrupts the turns and ends Codex with its commands, within 4.5 s.

**Chats with Argus's own agent.** A chat whose model is one of this computer (`local/…`) is none of Codex's. `argus-board`
keeps it (`src/chats.rs`, a record of the kind `own_chat`, its rows as those of an issue), and its ids begin with `own-`. The
daemon decides by that id, and for a new chat by the model, or by Codex's own setting when none is named
(`argus-proxy/src/server/chats.rs`). The endpoints and the answers are those below, with these differences:

- A Thread has `"agent":"argus"`, and so has a model of this computer in `models`, which also has its `window`.
- `access` is `read` or `work`; every other value reads only. A chat with `work` has a worktree of its own, unless the
  folder is a worktree already.
- `send` is refused while a turn runs, and so are pictures, a model of Codex, and `answer`, `fork` and `release`.
- `GET chat/threads` has both kinds, the newest first. Its cursor says up to where those of Argus were shown, and where Codex
  goes on. Without Codex it answers with Argus's own and says why the others are missing, in `error`.
- From 60% of the window on the next turn begins a new conversation with the last of what was said, a quarter of the room at
  most (`chats/turn.rs`).

| Endpoint (callers on this machine only) | Body → answer |
|---|---|
| `GET chat` | what Codex is, below, and the chats this daemon has open. From memory, for a page that asks every second |
| `GET chat/threads?project=<id>[,<id>…]&search=&archived=1&cursor=` | `{"threads":[Thread],"next":"…"\|null}`: Codex's own list, newest first, 50 at a time. With a project a page can be shorter although `next` is set. `search` finds names, in any capitals, and what the user or the model said; one or two letters only names |
| `POST chat` | `{"project_id"\|"folder","place":"folder"\|"new_worktree","branch"?,"text","images"?:["/abs/a.png"],"access"?,"model"?,"effort"?,"trust"?}` → Thread, with its first turn running, or 400 with `"needs":"trust"`, below. When it is refused, the new worktree and its branch are taken back |
| `GET chat/<id>?after=<rev>&epoch=<e>` | `{"thread":Thread,"items":[Item],"rev":41,"epoch":"…","questions":[Question],"left":[{"agent":"helper","command":"npm run dev"}],"plan":[{"step","status":"pending"\|"running"\|"done"}],"older":false}` |
| `POST chat/<id>/send` | `{"text","images"?,"access"?,"model"?,"effort"?}` → Thread. A new turn, or a message into the one that runs; that one keeps its model, and another `access` is refused |
| `POST chat/<id>/answer` | `{"question":"q7","choice":"accept"}` or `{"question":"q7","answers":{"<field>":["…"]}}` → Thread |
| `POST chat/<id>/stop` | → Thread. Ends the running turn, the agents that work for it and the commands they began. When no turn runs: the commands that earlier turns left running |
| `POST chat/<id>/compact` | → Thread, with the turn of the summary running. Not while another one runs |
| `POST chat/<id>/name`, `…/archive` | `{"title"}`, `{"archived":true}` → Thread |
| `POST chat/<id>/fork` | → the new Thread, with the model, the level and the access of the first |
| `POST chat/<id>/release` | → Thread. Lets go of it, so that `codex resume <id>` works in a terminal (with `--sandbox read-only` for a chat with `read`, below) |

```json
{"codex":{"path":"/abs/codex","version":"0.160.0","ready":true,"signed_in":true,"account":"ChatGPT Pro","error":"","note":""},
 "through":true,"route_note":"","wrap":{"state":"on|untrusted|off|unknown","text":""},
 "models":[{"id":"gpt-6.2-sol","name":"GPT-6.2 Sol","description":"…","efforts":[{"id":"high","text":"…"}],"effort":"medium","default":true}],
 "defaults":{"model":"gpt-6.2-sol","effort":"high","access":"work","full_access":false},"threads":[Thread]}
```
`error` is one sentence with what to do; it stays while Codex is started again. `note` says why a start takes longer than 8 s; a start
has 20 minutes, because a Codex with a new database reads all of its sessions first. `account` is the plan or "API key", never an
e-mail address. `through: false`: `route_note` says why requests do not go through Argus; chats work then too. `wrap` is what Codex
does with the hook of the command wrapper. Only the user can trust it, in Codex; Argus never writes that. `defaults` is what
Codex's settings say, empty where they say nothing. Its `access` is `config` too when they name a permission profile or let a model answer
for the user. `full_access`: they have no sandbox, and the app says so at "As set in Codex".

```json
{"id":"uuid","title":"…","project_id":"a1b2…"|null,"project":"argus","cwd":"/abs","branch":"main","worktree":false,
 "state":"idle|running|waiting|failed|elsewhere","model":"gpt-6.2-sol","effort":"high","access":"read|ask|work|config",
 "started_at":0,"updated_at":0,"error":"","last":"one line of the last message",
 "tokens":{"input":0,"cached":0,"output":0,"reasoning":0,"context":0,"window":0}|null,
 "source":"argus|desktop|cli|ide|exec|other","archived":false}
```
`waiting`: a question is open. `elsewhere`: another Codex can write to it; it is read here, and goes on in a copy. `project` is the
folder's name when the folder is in no project. `GET chat/<id>` adds `"compact_limit":100000` where the project's `.codex/config.toml` has a
compaction limit and Codex goes by it, which it does only when it trusts the folder: Codex gets none from Argus then. Agents that Codex starts for a part of the work are not chats of their own: as long
as one works the chat is `running`, also after its own turn, and what one asks stands in the chat, with its name in `agent`.

**Items** are those of a review (section 9) with `rev`: `{"seq","rev","at":ms,"kind":"user|assistant|reasoning|tool|run|note|error","text",
"tool","args","output","ms","ok","running","files":[{"path","kind":"added|changed|deleted|renamed","added":3,"removed":1}],"images","label",
"provider","tokens":{"input","cached","output","reasoning"}}`. What is empty is left out. Each change raises the chat's `rev`, and an item
has the `rev` of its last change, so `after` gives what changed since. With another `epoch` than the chat's, all of it comes again; without one,
`after` counts.
- **A message** with `running: true` was sent into a running turn, and the model has not read it yet. One that it never read gets
  `ok: false`, and a note says to send it again.
- **Tools**: `shell` (`args` is the command without the shell and without `argus wrap` around it), `read_file` and `search_code` when Codex says that
  a command only does that, `edit` (`output` is the diff), `web_search`, `view_image`, `spawn_agent` (`args` is what the agent is called),
  and an MCP tool by its name. An output is
  at most 4,000 characters long and a diff 20,000, cut in the middle by a line that says so.
- **A run** closes each turn: provider, "GPT-6.2 Sol · high", time, and the tokens of this turn when they are known.
- **Stopped is not failed**: the run of a turn that the user stopped, and a tool that this ended, have `ok: false` with `text: "stopped"`.
- **A command can outlive its turn**, such as a server the model started. Its row stays `running: true` in a chat that is `idle`, until the command
  ends, or `stop`, `release`, `archive` or the end of the daemon ends it. After a restart of the daemon, one that was ended this way
  shows as failed: that is what Codex stores of it. One that an agent began has no row in the chat: when the agent is done, `left` names it.
- **What begins late ends as well.** Codex can begin a command, or an agent its turn, up to 0.2 s after it said that a turn was stopped. So Argus looks
  for that for 2 s after a `stop`, which was answered before.
- **Notes**: a compaction, another model, a warning of Codex, an MCP server that did not start (once, with the reason), a request that Argus had to
  refuse, another access than was picked, what a model of Codex answered for the user. Reasoning is the summary that Codex shows.
- A chat that is not open here is read without opening it, also while another Codex writes to it: the newest 100 turns, `older` says that
  there are more. The plan is known only as long as the daemon runs.

**Questions**: `{"id","kind":"command|edit|permissions|choice|mcp","title","command","cwd","reason","files","diff","choices":[{"id","label"}],
"fields":[{"id","header","question","options":[{"label","description"}],"other":true,"secret":false}],"url","agent","at":ms}`.
- Nothing is accepted without a click: no answer, an unknown question, a closed window, a stop or a restart is never a yes. A
  request that Argus does not know gets an error, and a note says so.
- **A command cannot answer for the user.** One that has the network reaches the daemon from inside Codex's sandbox. On a Mac every `POST` and
  `DELETE` here, on the Board, the reviews and the providers, and `POST projects/<id>/git`, is refused (403) when the program that sent it
  runs in a sandbox or is Codex itself, which can have a network proxy for its commands, or when macOS does not say which program it was.
- The choices, those that Codex offers for the question: `accept` "Yes", `accept_session` "Yes, and for this chat", `accept_always` "Yes, and always for
  \`npm test\`", `decline_always`, `decline` "No, go on without it", `cancel` "No, and stop". An `accept_always` is left out when its rule
  does not fit into the label or cannot be read there: the user must see what is allowed for good.
- **The command is shown as it runs.** Only the system's or the user's own shell and this daemon's own `argus wrap` are left out in front of
  it; any other program there is shown. Characters that nobody would see are written out (`\u{202e}`), and in a command or a
  path also a blank that is no space (`\u{a0}`): it is a part of the name, so another file runs.
- `permissions`: `command` has one line for each access that is asked for. `edit`: `files` and `diff`, or a `reason` that says that Codex did
  not name the change. `choice`: `answers` has the label of an option, or other words where `other` is true, and `decline` goes on without an
  answer. `mcp`: a question of an MCP server; a `url` is shown and never opened by itself, and `accept` means "I opened it".

**Access**, asked for with the first message and changed with a later one:

| `access` | What Codex may do |
|---|---|
| `read` | read files, and never ask |
| `ask` | read files, and ask before each change |
| `work` (default) | change files in the folder and ask for more, with the user's own `[sandbox_workspace_write]` |
| `config` | what a terminal has with the user's Codex settings. Any other mix is shown as this one too |

- **It is what Codex answers, not what was asked for.** The rules of a company can change it. When they leave less, the chat goes on with
  that and a note says so; when they give more, the chat is not opened. Where they name permission profiles, Codex goes by nothing else,
  so Argus names one as well (`:read-only`, `:workspace`) in place of a sandbox.
- **Who answers.** With the first three the user does, whatever Codex's settings say. With `config` they can have a model answer, and a
  note says what it was asked about.
- **`config` counts anew** each time the chat is opened or copied: approvals, who answers, and the sandbox or the permission profile are
  sent as the settings have them, because Codex by itself goes on with what the chat had.
- **What is known here stays** until somebody goes on with the chat elsewhere, also when Argus let it go. A restart forgets it. Then its file
  says it: the last turn, or less than that when it was picked in a terminal afterwards. More counts only with a turn: a terminal that just
  opens a chat writes its own settings there. A sandbox mode and Codex's own profiles (`:read-only`, `:workspace`)
  look like the level that means the same, also when they came from the settings: somebody can have picked one for this chat alone, and
  `config` would go past that. Any other profile, a model that answers, and any other mix is `config`.
- **What is allowed for always** (`accept_always`, a rule in Codex's own files) runs outside the sandbox at every level, and nothing turns
  the rules off for one chat. But Codex keeps each command in the sandbox when there is a file that the chat may not read. So `read` has a
  permission profile of its own, `argus-read-only`: Codex's `:read-only` without the file with the sign-in. Where a company names the profiles
  there is none of Argus, and the rules count for `read` too. A tool of an MCP server or an app that is allowed for always runs in no sandbox:
  `read` sets each back to Codex's own way (`approval_mode = "auto"`), so that one runs which says that it only reads, or that it is neither
  destructive nor open-world, and any other is refused.
- **Another level in an open chat.** `ask` and `work` go with the next turn. For a change from or to `read` or a named profile the thread is
  opened anew, as a closed file stays closed in it and a tool stays allowed. An agent whose thread is open keeps the rights it was started
  with. One of an older model gets the new ones (`thread/settings/update`), because Codex counts each closing as one more agent and has no place
  for another one after six. One of a newer model takes none, and since 0.180.0 Codex gives it the old ones again even when it was closed in
  between, as long as the chat itself is open. So a chat that has such an agent is opened anew, with all that work for it, at each change. Which
  ones are open Codex says when it is asked (`thread/loaded/list`), and by itself only when one begins a turn: a word to an agent opens it, and
  with it those that work for it. What the chat or an agent left running ends when the thread is opened anew, and so does what the model told an
  agent to do later. While an agent works, a change is refused.
- **A yes for the chat ends with a stricter level.** Codex keeps each `accept_session` as long as the thread is open and asks nothing about what
  it allows, so a chat with such a yes, its agents' included, is opened anew when it gets fewer rights.
- **What opening anew does besides**: the MCP servers of the chat start again, and so does the user's own `SessionStart` hook.
- **A copy finds the agents of its original**, when they are of an older model: their ids stand in what both have in common. So before each
  message in one of the two, the open agents of both get the level of that chat, or at most what both have while the other one works. One that
  works ends its turn with what it has. Of `read` it gets the sandbox then, and the rest when its thread is opened anew. One that was opened
  with this level, and has had no other, stays open. A copy of a copy belongs to them too: Codex says which chat each one was copied from.
  Not covered: while both work, the model of one can open an agent again that was closed, and the model of the other can use it before its next
  message. Then it has the level of the first.
- **Codex puts away the agents of a chat with it**: those that it started, and those that it was the last to open again. So a chat is not
  archived while one of them works for its original or a copy.
- **A chat with `read` in a terminal.** Codex keeps the name of that profile with the chat, and the user's settings have none of this
  name. Codex 0.180.0 then opens the chat only when it is told a level, and in 0.160.0 it could do more than it could here. So the app
  copies `codex resume <id> --sandbox read-only` (`resume_command` in `api/chat.rs`).
- **When nothing says what a chat had**, it is `ask`.

There is no switch for full access. For a new chat a folder that is or holds the home folder is refused for all but `read`. One that began there
elsewhere keeps what it has and can be given less. Model and level go to Codex only when the user picked them, so a chat goes on with its own. The graph tools are given to a chat with its folder, unless Codex starts them itself,
by the user's settings or by those of the project.

**One writer.** Codex holds a lock on a thread as long as a process has it open. Argus asks the system whether somebody holds it and never takes
it. A chat that nobody used for 10 minutes is let go, unless one of its commands still runs or an agent has answered too late for the last turn
(during the model's last words, after them, or when the turn was stopped before Codex asked the model again): Codex keeps such an answer for the
next turn, but only as long as the chat is open. So the chat stays open for up to an hour, and a new version of Codex waits as long. When the
chat is closed all the same, a note says so. Another sign-in and another setting do not wait for that.

**What Codex does by itself** (0.160.0, seen): a thread that may write from its start, in a folder that the user has not decided on yet, makes
Codex write `trust_level = "trusted"` for it into `config.toml`. A thread that begins with reading does not, nor do a copy, an old chat that
is opened here and a later change of the access. That word is the user's, so in such a folder a new chat starts with the sandbox of `ask` and
gets its own with the first turn: `config.toml` stays as it is, and OpenAI gets the same request. This cannot be done where a company allows
no profile for reading. The app-server does not read `CODEX_API_KEY`. Of a turn that runs in another Codex, only what is finished can be read
here.

**A folder with settings of its own.** In a trusted folder its `.codex` counts: MCP servers start with the chat, outside the sandbox and
without a question, `rules` let commands run, `config.toml` replaces the user's settings. (Hooks wait until the user trusts them in
Codex.) A terminal asks first, so Argus does as well. When a new chat may write, nobody has decided about its folder, and there is something
in a `.codex` that would count, `POST chat` answers 400 `{"error":"…","needs":"trust"}`, and nothing was started or written. The sentence says
what these settings do. The page shows it over the message box with two buttons that send the same chat again: "Start without them" with
`"trust":false`, and "Trust this folder and start" with `"trust":true`, which has Codex trust it for good. No key presses them, and they go
away when the folder, the branch or the access changes. `read` and `ask` start without these settings and ask nothing.
Codex says itself which settings wait (`config/read` with its layers), so a folder in a project, a link and a worktree count as they do
there. The branch of a new worktree can have other settings: they are looked at in the worktree, which is taken back with the refusal.

## 15. Team: a workspace on one network

A **workspace** is a few repositories that the computers of one network share. Its members see who is online and on
which branch, talk in one chat with each other and with each other's agents, and change code in the branches of the
workspace at the same time. One computer is its admin. Everything goes from engine to engine over the team link (a
port of its own, 8788); the app only talks to its own engine. How the words of a teammate are drawn: "Conversations"
in section 2.

**Four rules.** The link is off until the user turns it on: nothing listens and nothing is sent before that. A whole
repository never goes from one computer to another: an agent of a member who does not have the code works on the computer
that has it, after the person there allowed it. An agent does nothing for a
workspace until its owner says what it may do there by itself, for each workspace anew. A viewer reads; a participant also
writes, asks agents and works in the branches; only the admin invites, admits and removes.

### Workspaces (`ui/team/page.rs`, and a file for each page)

Team is the third place of the rail (⌘3). Its sidebar has every workspace of this computer, and under the chosen one its
four parts, Chat, Branches, Repositories and People; there is no list column. The tab Team of a project shows the same
view (`TeamView`) for the workspace of that project, with the four parts as a control in its strip. What
the content shows follows what the engine said (`page::shape`), and each state has its place:

| What is known | The content |
|---|---|
| the engine is older than the app (it does not know `team`, or its `GET team` has no `suggested_name`) | "Argus needs an update for this", the sentence every page has for an older engine, and "Open Updates" |
| no answer yet | grey shapes; when the answer did not come, the error with "Try again" |
| this computer has no workspace, or a project without one led here | the page that makes or joins one |
| a workspace that did not answer yet | grey shapes in the form of its part; when the answer did not come, the error with "Try again" |
| a workspace | the page of the part that is chosen |

```text
 Team                      │ Team / shop / Chat                           [● My agent works] [Invite]
                           │ ┌ Your changes in #prices do not fit with what others sent: 1 file …  [Show] ┐
 ⚇ shop                 …  │──────────────────────────────────────────────┬──────────────────────────
     Chat             • 2  │ ╭ Finish on this computer            Later ╮ │ People · 7 online
     Branches         • 5  │ ╰ docs is here, deployment is not. [Connect]╯│ ● Bat (you)         Admin
     Repositories  2 of 4  │ Saraa  10:38                                 │   agent works on #checkout
     People      7 online  │ ╭ @bat-agent please make the button of … ╮   │ Branches
 ⚇ docs          waiting   │ ⚙ Ren's agent  Codex  10:41                  │ #fix-login      ● 1 at work
 + New workspace           │   answers Saraa: who knows why …             │ #prices        ● Fix needed
 ⚯ Join with a link        │ ╭ The build of web runs the type check … ╮   │ Same file changed by two
                           │ ● Your agent is working on #checkout · 2 min Stop │ ⚠ web src/login.css
                           │ ╭ Message to the team   [Ask an agent ⌄] [Branch ⌄]  [Send]╮
```

- **The sidebar.** One row for each workspace; the chosen one is unfolded, and "…" on its row is its menu: Invite… (the admin only),
  My agent… (for a viewer "My agents read this workspace" with a check), Pause all agents or Let the agents work
  (everybody who takes part), "Show my open changes to members" with a check (who takes part; off until it is switched
  on; under it "Members then see the lines you changed in the connected folders, also before you commit."), Rename… (the
  admin only), and Leave…, which asks first. Behind Chat stands a dot in the accent while a
  post is not read, with the number of the posts that name the user or their agent; behind Branches how many are open,
  with an amber dot while a change of the user's does not fit with what others sent; behind Repositories how many are
  connected here ("2 of 4"), or only how many there are ("3") when none is missing: one on the computer of a member is not
  missing here; behind People who is online. The tooltip of a row says it in words
  (`sidebar::part_tip`). A row of the group shows its workspace on the part that is open; its tooltip has the whole
  name and what the dot stands for. Under the workspaces stand the requests to join of this computer, dim, one row for each
  workspace however often it was tried: its name, under it the first sentence of how the request stands ("192.168.1.20
  does not answer.", `link_words::in_short`), and at the right "Stop" where the engine can end it, else "waiting" or "not
  in". One that ended stays for five minutes. A click on the row leads to the page that says all of it.
- **The strip** names the place, "Team / <name of the workspace> / <part>". At its right, 28 high: the own agent
  in two or three words with its dot ("Turn on my agent", "My agent: changes code", "My agent works", "My agent cannot run"
  in the warn colour), which opens the dialog of the agent and whose tooltip says why (`agent_words::label`, `why`);
  not for a viewer. Then Invite, for the admin (on People it stands in the head of the page instead), and the menu of
  the workspace while the sidebar is hidden.
- **Lines under the strip**, over every part, each a banner in the warn tone with its buttons (24 high). At most three
  show, and a quiet line counts the rest ("2 more"). In this order:
  - what became of the workspace (`words::standing`): on a computer the admin removed,
    "The admin removed this computer from the workspace. Your folders stay on this computer." with "Leave workspace"
    (it asks first); after the admin left, "The admin left this workspace. Nobody can be admitted or removed any
    more." A removed computer has no message box and no button that changes something; a workspace whose admin left
    keeps them: the members that stay still write to each other;
  - while this computer is in a network that nobody chose here (`moved`): "This computer is in another network now. Choose
    its address, and the team link goes on. Argus remembers this network." with a button for each address it has there,
    "Use 10.0.0.5 (Wi-Fi)" (`page::moved_card`). In the brackets stands the name of the network when it is one a person
    knows, else LAN or VPN. The same card is on the page without a workspace and in Settings > Team link;
  - else, while the link is off, or on and not listening: what that means, and "Turn on" when nothing but the switch is
    missing, else "Team link settings";
  - for the admin, one for each request to join: the name, the address, the whole fingerprint in groups of four
    (monospace, so two people can compare it by reading), "Admit…" (the main button: it opens the dialog with the
    role) and "Refuse". An invite that lets people in by itself makes no such line;
  - `lines.rs`: the pause of all agents, who made it and when ("Let them work" for everybody who takes part); for each branch where
    changes of the user do not fit with what others sent, how many files in which repository ("Show" opens the page of
    the branch); and the folder of the own agent that has changes which were not sent ("Send them", or "Undo them…"
    after a question). The folder of the user is not that of the agent, and no button here touches it;
  - over the chat only, last and in a quiet tone, as a team goes home and nothing is wrong then: nobody else of the
    workspace is there for a while (`lost`). "Nobody else is online. Argus looks for Tomo at 192.168.1.31.", then why he
    does not answer when the engine knows it, and what helps: for the admin a new invite ("Invite…"), for a member to ask
    the admin for one and to paste its link ("Paste a link…"). "Nothing is lost" is said in both.

**The page without a workspace** (`start_page.rs`): "Work together in one workspace", or "<project> has no workspace
yet" when the last place of 0.8.0 was the team of a project (`TeamData::lead` shows the workspace of that project as
soon as the list names one), what a workspace is in two sentences, "New workspace" (the main button)
and "Join with a link". While the link is off, under a line: "The team link is off" with "Turn on", or "Team link
settings" while no address is chosen. Under another line "You asked to join", one row for each workspace this
computer asked to join, for the last request alone when it tried several times (`words::asked_to_join`). A row is there
while its request waits, and for five minutes after it was refused or failed, as this app saw it (the engine gives no
time). One that let this computer in is not listed: its workspace is there. Under the name of the workspace stands how it
is, in finished sentences and never behind a tip (`link_words::stands`): "Looking for 192.168.1.44." while the other
computer did not answer yet (`reached`), and once the engine knows why (`hint`), that reason with what to do and "Argus goes
on looking for 10 minutes."; "The admin has not let you in yet."; "The admin refused." or why it failed. At the right
"Stop" while it waits (`can_stop`), "Ask again" when it ended. Over all of it stand the card that asks whether
members' agents may work on this computer (below) and the one about another network, when there are any. What is higher than the window scrolls.

**Chat** (`chat_page.rs`):

- **The channel** is a conversation (`ui/chat.rs`), in the reading column. Others at the left under their name, the
  person at this computer at the right, facts as slim lines, a pill for each day. Which post is at the right is
  decided in one place (`words::is_mine`): the author is this computer and a person. A fact is written here from
  what the post names ("Bat finished issue 12 · task 2 of 5 · 3 files"), but for who joined, left or was removed:
  the author of such a post is the admin's computer and the member is named in its text alone, so the engine's
  sentence is shown as it is ("Tomo joined as a viewer.", "Tomo was removed."). A kind of post that this version
  does not know is shown with its own text and breaks nothing. With no post: "Nothing was said yet"; in a workspace
  that nobody else is in: "Only you are here yet", with Invite.
- **A name in a post** is a link (`channel.rs`, `ui/chat/post.rs`): `@saraa-agent` opens People, `#fix-login` the page of
  that branch. Only a name that is there is one, and nothing else in the words of a teammate is: an address stays text.
  The answer of an agent is markdown, without pictures and without links of its own. It has over it whom it answers, with
  the first words of that post (a click goes to it), and under it its branch, what it changed there ("Show changes") and
  the pull request. "Show changes" opens the branch at "Together", for what was sent is in no copy any more; only while
  something in the copy of that agent is not sent it opens there (`branches/words.rs`, `changed_by`).
- **The card "Finish on this computer"** (`ready_card.rs`) stands over the posts of a member until nothing of it is left to
  do, or for this run of the app until "Later". First the repositories that are here: "web and api are here." with "Connect
  2". Those that are missing come after them, with git as the way to them and "Choose a folder…". One that is on the computer
  of a member is not missing: "web and api are on Bat's computer. The code stays there, and your agent works there." Then what
  the own agent may do by itself. Nothing is chosen for the user; the button under the choices says "Keep it off" or "Turn
  on". While all the code is at a member, the choices and the line beside the button name that computer. The card takes at
  most half of the window and scrolls inside; its head and its button stay, and while not everything has room
  its scroll bar is there all the time. 12 px and a line are between it
  and the posts, so that a post that scrolls does not touch it. While the agent of a member waits for the yes of this computer, that card
  stands in its place: somebody waits at another computer, and both would leave a low window no room for the posts.
- **Status rows** over the message box say what the agents do now, at most four: "Your agent is working on #checkout ·
  2 min" with Stop, "Tomo's agent waits: Tomo's computer is away. …", "Ren's agent did not run: …" (`agent_words::statuses`).
  They are worked out from the posts of the last four hours that name an agent and have no answer yet, and from what
  each engine says of its own agent; no row says that an agent works because it was asked.
- **The message box**: "Message to the team", Send; Enter sends, Shift+Enter adds a line. `@name` and
  `#branch` are typed as words, or put into the text by the two menus beside Send (`ask_menus.rs`): "Ask an agent" has
  every agent with what it may do, an agent that is off dim and with the reason, and "All agents"; "Branch" has the open
  branches with their repositories, and "New branch…". The line under
  the text says before it is sent who will answer (`message_line.rs`, "Who will answer" below). There is one box and a
  text for each workspace: what was typed for one waits while another one shows (`composer::Drafts`), and what could not
  be sent comes back to the workspace it was for. A viewer has no box but a quiet card with the reason; a removed computer:
  "This computer is no longer in the workspace. Nothing can be posted from here."
- **The panel** at the right (`panel.rs`) is 320 wide (`SHEET_NARROW`), part of the page and not a sheet: it has a
  line at its left and scrolls by itself. It says in short what the other pages show: People with what the agent of
  each does, Branches (the open ones with how they stand; a click opens the page of the branch) and Same file changed by
  two. It is there only in a window of 1,200 px or more: in a narrower
  one the channel has the whole width, and the pages are one click away.

**Who will answer** (`message_line.rs`). The line under the message box is worked out from the text while it is typed, by
the rule of the engine (`argus-team`, `handles`): no agent's name, "The team reads this. No agent starts."; one agent
that can start, where and on whose account ("Saraa's agent starts when you send this, on Saraa's computer and account.",
"Saraa's agent works on #fix-login when you send this."); one that only answers while a branch is named, that it will not
change it; one that cannot start, why, and for the own agent "Turn it on…"; several, up to how many start; a name or a
branch that nobody has, that it is not there ("Make #new-name…" for a branch). Only names that end in `-agent`, `-codex`
or `-claude` are reported as unknown, and a name at the very end of the text is not while it is still being written.
Send is off only while the text is longer than a post may be (4,000 characters): in every other case the post goes to
the team, whatever the agents do.

**Branches** (`branches_page.rs`): "3 open, 4 closed" under the title, "New branch" at its right (not for a viewer), then
one list (`branches/list.rs`) with a row of two lines for each open branch, so that a row never grows when its state
changes: `#fix-login`, its repositories and how it stands at the right ("Fix needed"); under it who works there, how many
files changed and the pull requests, with the time of the last change. A row opens the page of the branch. Under the list, folded:

- **Closed**: the branches that were closed or merged.
- **Shared with Argus 0.8.0**: a member with that version shares a branch as a whole. It is fetched and opened here in a worktree
  of its own, as before: Fetch, "Fetching · 340 KB", "The fetch failed" with "Try again", "Open in a worktree", "Update
  worktree". What a row says and offers is decided in one place, for the page and for the panel (`branches_page::offer`).

**One branch** (`branches/one.rs`): `#fix-login`, its repositories and who made it, with "Ask an agent" (puts `#fix-login `
into the message box), "Pull request…" and "…" at the right; the pull requests that are open; what the person at this
computer has to do, first of all. Then the changes: a choice of whose ("Together", "You", "Saraa's agent", …) and one list of files of
all repositories, with the lines of the chosen one beside it (`changes.rs`, `ui/projects/diff_pane.rs`). The changes of a
teammate come from that computer while the page is looked at, before they are sent; until it answers, the page says so.
Whose changes are open is part of the place, so Back goes to the one before. At the foot the own folder: what is not
sent, "Show in Finder" and "Send my changes". Files that are never sent, `.env` and the like, wait for nobody: a quiet
line names them, "1 file stays on this computer: .env", with the reasons in its tooltip, and they are in no other number.
Those in the folder of the own agent have a line of their own, also after "Undo". What came of a step stays until the next
one. One dialog makes a branch in
one or several repositories (`new_branch.rs`), one opens the pull requests, a line for each repository (`pull.rs`); only
an `https://` address is opened.

**Repositories** (`repositories_page.rs`): "2 of 4 are connected here" under the title, at its right "Add…" (a participant
and the admin; `repo_form.rs`) and "Connect 2" when several are found. A row for each repository: its name and kind, on
the right how it is here (`repositories_page::here`): Connected; "Folder missing"; "Found: docs-site" with Connect; "Here in
2 folders" with a menu of them; "Not on this computer" with "Choose a folder…", and in its place "Argus is looking for
docs-site on this computer." while the engine has not looked at every project. Under the name its folder and who has it
("~/src/shop-web · 5 of 8 members have it"; a long path gives way). "…" has Open its board, Open the repository, Rename… and
Disconnect here (reversible, so it asks nothing: "Members no longer see your branches there. Nothing is deleted.") and, for
the admin, Remove from the workspace…, which asks first. What the engine refuses stands under the row it is about. No code
is sent by connecting: a folder is found by its first commits (`candidates`), and the user says which one it is. One that is
on the computer of a member (`elsewhere`) says that under its name in the place of "Not on this computer", and "Use a folder
on this Mac…" is the quiet second choice.

**The computer that has the code** (every sentence of it is in `core_words.rs`). A member who does not have a repository gets
no copy of it. The code stays on the computer of the person who made the workspace, and the agent of the member works there:
its program runs on the member's computer and with the member's account, and it reads and changes the code over the link, in a
folder of its own that Argus makes over there. With an engine that does not know it (it leaves `elsewhere` and `core` out)
nothing of this is said, and the pages are as they are without it.

- **At the member** each place says where the code is, and the one thing to do. The row on Repositories (`core_words::place`):
  "On Bat's computer. Your agent works there."; "On Bat's computer. Bat has to allow your agent first."; "Bat's computer is
  not online. Your agent can work there when it is back."; "Bat needs Argus 0.9.1. Then your agent can work on Bat's
  computer." A viewer reads only "On Bat's computer." The card "My agent" and the dialog say "Works on Bat's computer. The code
  stays there."; while it cannot, why, and who can help ("Bat can allow it on the page Repositories of this workspace."). In
  the chat the row over the message box says the same: "Your agent waits. Bat has not allowed members' agents on that computer
  yet." The others read "Tomo's agent waits to be allowed on the computer that has the code.", and beside the name, where there
  is little room, "agent waits to be allowed".
- **In a branch** without the code here there is no "You": there is no own folder. Under the choice of whose changes stands
  "The code stays on Bat's computer, and your agent works there.", and the agents that have a folder over there are in that
  choice, "Your agent, on Bat's computer". "Together" shows what was sent, as everywhere. All these lines come from that
  computer while they are looked at. In the list the branch is "On Bat's computer". While that computer is away nobody knows
  how the branch is there: the list says "Bat is not online", and neither "Not started" nor "no changes yet". The
  page says "Bat's computer is not online" when nothing came before: "What was sent to this branch shows here when that computer is back." A pull request of such a repository is opened on a computer that has it, and the dialog says so.
- **At the person who made the workspace** nothing works before the yes. When the first agent waits, a card asks once for the
  workspace (`core_cards.rs`): "Tomo's agent wants to work on this computer", with "2 members' agents want …" and their names
  for several. Under it stands what a yes means: "The code stays on this computer. The agents read it here and change it in
  folders of their own. Your own folder stays as it is. What an agent reads goes to that member's AI." and "Your answer is for
  the agents of all members of this workspace. You can change it on the page Repositories." The answers are "Not now" and, as
  the main one, "Allow for this workspace". All of it stands on the card and nothing behind a tip. It stands over the chat,
  over the list of Repositories, on the page without a workspace and in the menu-bar panel; two at most on a page, the others
  are counted. "Not now" is a no that can be changed: the card does not come back.
- **The switch** "Members' agents work on this computer" says the same thing on the page Repositories, under the list, for
  everybody who has a repository of the workspace connected. Turning it off stops those who work here now, and names them
  before. In New workspace and Add repositories it is there too and on at first (in the second as it was decided), and goes
  along as `open`.
- **While an agent of a member works here** a line says it, "Tomo's agent works here in #fix-login, 3 files" or "Saraa's agent
  reads api here", with Stop: under its member on People and on the page of the branch. The folder it leaves has a line at the
  foot of the branch, "Saraa's agent left 1 file in api on this computer. It is not sent.", with "Show in Finder", "Remove…",
  which asks first, and "Send them". Changes of such an agent that do not fit, and that it gave up, are for the person here:
  "The changes of Tomo's agent in #fix-login do not fit with what others sent: 1 file in web." They are never called "Your
  changes". When Tomo left and no name is known any more, it is "the agent of an earlier member".

**People** (`people_page.rs`): "7 online" under the title, Invite at its right for the admin (the main button while nobody
else is there), then two groups:

- **My agent** (`agent_card.rs`; not for a viewer): what it may do, what it does now, the runs of this hour and day, with
  Stop and "Change…" ("Turn on…" while it is off); the posts that wait for it, each with "Leave out" and, when it came
  too late to be answered by itself, "Answer now"; its last three runs with what they did, or why something was left undone.
  An agent that cannot run because no repository is here has "Open Repositories". One that works on the computer of a member
  says so on a line of its own.
- **Members**: a state dot (working: online with an agent at work; green: online; a ring: away; dim: never seen or left),
  the name ("(you)" for this computer; its tooltip has the whole fingerprint), `@name`, and "Online" or "Away · last seen
  09:40"; the member's agent with its dot, its program and what it does ("agent at its limit, goes on at 15:02 · Codex");
  the worktrees, those with changes first, at most four, the rest counted, and "Show changes" behind one that its owner
  shows, while that computer is online; the agents of its issues; what its agent does on this computer now, with
  Stop. "Argus 0.8.0: reads
  and writes the chat only." for a member whose engine is older. At the right "Ask", which puts `@saraa-agent ` into the
  message box; for the admin a select of the role, which changes it at once, and Remove, which asks first; for the others
  the role as words. What the engine refuses stands under the member it is about.

**The open changes of a member** (`worktree_page.rs`): "Saraa's changes in web" with the branch and the folder, the way
back to People at its left and how old the changes are at its right, and under it the same list of files with the lines
beside it as on the page of a branch (`changes.rs`). It is a place of its own, so Back leads to People. Nothing of it is
kept: once its owner shows it no longer, "These changes are not here any more" stands there, also in the place of what
was read before.

Online is counted in one way (`Workspace::presence_of`), for the page, the panel and the sidebar: this computer is
online only while its link listens and it was not removed, so with the link off it has the ring and not the green dot.
Each group says in a sentence when it has nothing.

**What is asked, and when** (`ui/team/data.rs`). While a part of a workspace shows: `GET team` and that one workspace,
and with its chat also the channel with `after=<the last post held>`, every second, in one round. While the page
without a workspace shows: `GET team` every second. With either of them the other workspaces where something waits for this
person are asked for too, in every fifth round, and at once when another number waits there: whose agent waits for
the yes of this computer stands only in the workspace. With People also `agent/turns` when the state of the own agent or
its counts changed. While a project or the page of an issue shows and the status says that the link is on: `GET team` every 10 s,
for the line about files that others change too. Else nothing: the first `GET team` makes the engine write its device key, and somebody who never opens
Team or Settings > Team link gets none from the app. What waits for the user is in the status, which the app asks for
anyway (`status.team`: `joins`, `needs`, `mentions`, `working`): the dot of the rail with its tooltip and two rows
of the menu-bar panel are made of it (`words::waits`, `waits_words`, `agents_at_work`). Only when `joins` or
`needs` is not 0 that panel asks `GET team` once, for the names, and each workspace where something waits once, for whose
agent waits there. An answer with the same bytes as the one before draws nothing.

What came is held per workspace, by its id, for as long as the window lives: a workspace that is shown again is there
at once, and its channel is read on from the last post held, not from the start. Posts are taken only when they follow
on what is held, so an answer that arrives late leaves no gap. The last post held comes once more each time: when
another one has its number now, this computer left the workspace and joined it anew, its channel counts from 1 again,
and it is read from the start. Else the channel is only added to, never built anew, and a row keeps its number (the
post's `seq`; a day line, the number of its day), so nothing jumps: the chat follows its foot only while the reader is
there, and otherwise offers "Jump to latest".

**Unread.** `Prefs::team_seen` keeps, for each workspace, the number of the last post that was read. A post
counts as read when it arrived while the chat of its workspace showed and the reader was at the foot of the channel.
Unread is `last_seq` less that number; a workspace whose chat was never opened here has nothing unread. The engine
counts an overlap it notes in `last_seq` too, so what is kept is the larger of the newest post and the
workspace's `last_seq`: the dot goes while the chat is open at its foot.

**The row in an issue.** When the agent of an issue is given what the team said since its last turn, the
conversation of the issue has an item of the kind `team` (below). It is drawn as one folded line, "From the
team · 3 new", which opens to the lines of the item, shown as they were written. The engine writes at most the
first 500 characters of a post into such a line and ends it with "…"; the agent got the whole post. When the row
has such a line it says so under the text (`chat::team_is_cut`): "A line that ends with … is the start of a
longer post: this row shows its first 500 characters. The agent got the whole post, and the Chat of the workspace
has it."

**The line on an issue's page** (`ui/team/overlap.rs`). While the page of an issue that is still to be done
shows, and its project has a workspace, the app asks `GET …/overlap?issue=<id>` every 10 s. The engine compares
the files the worktree of the issue changed, so the line can show while the work runs; for an issue that has no
worktree yet the engine answers nothing, and nothing reads the files a plan names. When the answer names
files, one line stands under the page's header, 28 high, with the warn mark and dim words: "Bat changes 2 of
these files on feat/x" (one member and one branch), "Bat changes 2 of these files" (one member, several
branches), "Bat and Tomo change 3 of these files", "Bat and 2 more change 1 of these files". Its tooltip lists up
to eight paths. A click opens Branches of the project's workspace. It is a line and never a dialog: nothing waits for
an answer and no run is held. A refusal, an older engine and a workspace that is gone show nothing. Only an
answer that says something else draws; the line takes its room when it comes, which is with the first answer
after the page opens and again only when a teammate begins or stops changing one of the files.

### Settings > Team link (`ui/team/link_page.rs`)

The page reads `GET team` through the same entity as Workspaces, every 2 s while it shows. Each control sends
one `POST team` with the one thing it changes and shows the engine's answer at once. What the engine refuses
stands under its control in the bad colour, in the engine's words with the page's name for the field ("The port
must be a number from 1024 to 65535"), and what was typed stays. A field is filled again from the engine only
while it is not being written in. Over the rows stands what keeps the others from reaching this computer, in the words of
the engine (`warnings`: its firewall), and in another network the card with a button for each address.

| Row | What it shows |
|---|---|
| Team link | the switch. While the engine answers it shows what was asked for. With no address chosen it cannot be turned on, and the hint says why: "Choose an address first. The link listens on one address, never on all of them."; with no address to choose: "This computer has no address on a local network or a VPN. Connect it to one first." |
| the state | one line with a dot: "Listening on 192.168.1.20:8788" (green), "Off" (a ring, dim), the engine's error in the bad colour, "On, and not listening yet" |
| Address | a select of this computer's addresses, each "192.168.1.20 · LAN", "100.64.0.7 · VPN" or "… · this computer only", with the interface as the second line of its menu item |
| Port | a field (96 wide) and Save; UDP, 1024 to 65535; Enter saves |
| Name of this computer | a field (220 wide) and Save. The line under it says that it is also the user's name in a workspace where none was typed |
| Fingerprint | all 64 characters in monospace in groups of four, on a soft ground, with the chip that copies it |
| Workspaces | one row each: the name, "shop-mono · Participant · 3 members, 2 online", Leave (it asks first). A workspace this computer was removed from says "shop-mono · The admin removed this computer. Your folders stay here."; one whose admin left, "shop-mono · Participant · the admin left · 2 members, 1 online" (known from the workspace when it was shown before, or from `closed` of the row). With none: where to make one |
| What leaves this computer | three plain lines (`link_page::LEAVES`): the name here, the branch names, the names of the worktree folders and the names of the changed files go to the members; so do the messages, the answers of the own agent, the branches one shares, the commits of the workspace's branches and what is changed in the own copies of them; keys, provider settings, chats and prompts are never sent; other changes that are not committed are sent only while "Show my open changes to members" is on; an answer of the agent can quote what it read. With an engine that lets members' agents work here one line more (`core_words::LEAVES`): while the switch is on in a workspace, agents of members read files here that are committed, what they read goes to that member's AI, and no copy of the repository leaves this computer |
| Identity | "Reset identity…", the one danger button of the page. It asks first, and the question says that this computer gets another fingerprint and leaves every workspace |

Before the engine answered the page shows grey shapes; an engine from before 0.8.0 gets the sentence of every
such page; a failure gets a banner with "Try again".

### The dialogs (`ui/team/dialogs.rs` and a file for each larger form)

A page names what it wants (`dialogs::Ask`) and calls `dialogs::open`; every dialog goes through `overlay.rs`.
Each form shows that it waits (its button turns, Cancel is off), puts what the engine refuses under the field it
is about, keeps what was typed, and closes with Escape. A refusal that arrives after the dialog was closed is
said on the card under the page. No dialog starts work of a model, and none stands in the way of a run.

New workspace and Add repositories list the repositories Argus knows on this computer. One that is in another
workspace, has no commit or has lost its folder is off, with the reason. Nothing is ticked by a guess: only the project the
dialog was opened for is. "Choose another folder…" makes a project in Argus of a folder and ticks it. Under the list, with an
engine that knows it, stands the switch "Members' agents work on this computer". It is on at
first; Add repositories begins with what was decided for the workspace. What it means is said under it. `open` is sent only
when the switch was there.

| Dialog | Width | What is in it |
|---|---|---|
| New workspace | 480 | Name (left empty, the first ticked repository gives it); "Your name", with what teammates write to reach this person and their agent ("@bat is you, @bat-agent is your agent."); the repositories with a tick each and the switch under them; what members see; while the link is off, at which address it is turned on. "Make workspace" turns the link on first and then makes it; then the chat of the workspace shows |
| My agent in <workspace> | 480 | while it cannot run, why, and who can help; when it works on the computer of a member, that. "What may it do by itself when somebody asks?": Off, Answers, Changes code, Opens pull requests, each with a sentence that says what it means (`agent_form::CHOICES`), the one that holds chosen; under "Opens pull requests", while that is chosen, "As a draft" with a check; what a run costs and who can start one; that the program runs here and the code stays over there, when it is at a member; which program it runs with, as in Settings or another one; the most runs an hour and a day; "My other agents read this chat". Save |
| Add repositories | 480 | the same list and the switch; that members who already have the code connect their own folder, and what they see of the changes in yours: the names of the files, or the lines while "Show my open changes to members" is on. With an engine that lets no agent of a member work here: "Every member connects their own folder. No code is sent." |
| Rename <repository> | 480 | the name every member sees |
| Rename workspace | 480 | Name, and "Every member sees the new name." Save |
| Join a workspace | 480 | Link and Code in monospace (a code is sent without spaces and hyphens, in capitals) and "Your name"; no repository is asked for, the chat asks for it afterwards ("You choose later what the team sees."); while the link is off, at which address it is turned on. "Ask to join". After it is sent the same dialog says how far it is, with the fingerprint of this computer in two lines of eight groups: "Looking for 192.168.1.20…" until that computer answered; once the engine knows why it does not, that reason with what to do, in a notice, and "Argus goes on looking for 10 minutes." (an engine that gives no reason: after 10 s "Nobody answers there. …" with "Try again"); then "Found. Waiting for the admin to let you in." "Stop" ends the request and brings the form back with what was typed. It can be closed: the request waits, and Workspaces shows how it stands. Let in, it closes and the chat of the workspace shows; a computer that is a member already gets there too, with the engine's sentence. Refused or failed, the form is back with the reason, and what was typed. The engine names no field: a refusal is placed by how its sentence begins (`forms::JOIN_SENTENCES`), and any other sentence stands under the form |
| Admit to <workspace> | 480 | the name and the address, the whole fingerprint in two lines of eight groups, a line that the name proves nothing and the fingerprint is to be compared, and the role as two radio rows: Viewer and Participant (chosen), each with what it may do. Refuse at the left, Cancel and Admit at the right |
| Invite to <workspace> | 480 | first for whom: "The whole team" (every free place, 24 hours; who has the link and the code comes in as a participant, and the dialog says that in a notice) or "One person" (once, 10 minutes, let in by hand). Then the link, whole, in a monospace box with Copy; the code in the title size in monospace as two halves ("K7M 2QX"), with Copy; "Send the link and the code in two different ways."; how many joined and when it ends; whether a computer reached this one, "192.168.1.31 reached this computer yesterday, 10:26." or "No computer has reached this one yet." with what to click when macOS asks. First of all in both steps, in the warn tone, what keeps the others from reaching this computer (`warnings`). While members' agents may work on this computer, both steps say it: "Whoever takes part can let an agent work on this computer. You can turn that off on the page Repositories." "End this invite" at the left ends it at the engine, Done closes the dialog. An invite that is open is shown again by the engine on a click (`{"show":true}`); the link and the code live in this dialog alone: no other state of the app, no preference and no log line has them |
| Share a branch with <workspace> | 480 | a select of the local branches, those that are shared already last and off; "Head 6b2d4f8a · 6 files changed against origin/main" where the count is known, else "Head 6b2d4f8a · the number of changed files shows on its row once it is shared"; in the warn colour how many files of its worktree have changes that are not committed, which are not shared; one line on what sharing means. "Share branch" |
| Undo the changes of your agent? | 360 | the files in the folder of the agent go back to what the branch has, the own folder stays as it is, and it cannot be taken back |
| Open this branch in a worktree? | 360 | "This is a teammate's code. Running its tests runs that code on your computer.", the branch, Cancel and Open |
| Leave this workspace? / Remove <name> from <workspace>? / Reset the identity of this computer? | 360 | what goes, and a red button that Return never presses. Leave says to a member "To come back you need an invite.", and to the admin instead that nobody can be let in or removed any more, and that the others go on. Remove says: "This computer cuts them off at once. Each other member's computer does so when it next hears from this computer. What they fetched before stays with them." |

The number of changed files of a branch is known before it is shared only when the branch is checked out in a
worktree without uncommitted changes (`GET projects/<id>/review`); otherwise the dialog shows the head and says
that the number shows on the row of the branch once it is shared, where the engine's count is afterwards. The
dialog never names a count it does not have.

### The contract (`api/team.rs`, callers on this machine only)

Times are RFC 3339. `<fp>` is a fingerprint, 64 hex characters. Fields are only added; the app ignores one it
does not know and reads a missing one as empty. A refusal is the usual `{"error":"…"}` with 400 or 403. The link
and the code of an invite are in the answer of `POST …/invite` alone, never in a `GET`, and are never logged;
logs hold ids, kinds and sizes, never the text of a post, a name or a title.

| Endpoint | Body → answer |
|---|---|
| `GET team` | `{"on","port","address","addresses":[{"ip","name","kind":"lan"\|"vpn"\|"loopback"}],"device_name","fingerprint","listening","error","workspaces":[{"id","name","project_id","role","members","online","last_seq","removed"?,"closed"?}],"joins":[{"id","workspace","workspace_name","name","fingerprint","address","asked_at"}],"joining":[{"id","workspace_name","host","state":"waiting"\|"joined"\|"refused"\|"failed","why","project_id"?,"reached"?}]}`. `reached`: whether the other computer answered since the request was made; an engine that does not say it leaves the field out |
| `POST team` | `{"on"?,"port"?,"address"?,"device_name"?}` → as `GET team` |
| `POST team/identity/reset` | `{}` → as `GET team`; it leaves every workspace |
| `POST team/workspaces` | `{"project_id","name"}` → `{"workspace": Workspace}` |
| `GET team/workspaces/<id>` | Workspace: `{"id","name","project_id","role","admin":"<fp>","me":"<fp>","agents_read","invite":{"open","expires_at"}\|null,"members":[Member],"shared":[Shared],"overlaps":[Overlap],"drafts":[{"id","issue","agent","text","at"}],"last_seq","removed"?,"closed"?}`. `removed`: the admin removed this computer; `closed`: the admin left. The engine of 0.8.0 sends `removed` and `closed` on the row of `GET team` too |
| `POST team/workspaces/<id>` | `{"agents_read"?,"name"? (admin)}` → Workspace |
| `POST team/workspaces/<id>/invite` | `{}` → `{"link":"argus-team:…","code","expires_at"}` |
| `POST team/workspaces/<id>/invite/close` | `{}` → `{"ok":true}` |
| `POST team/join` | `{"link","code","name","project_id"}` → `{"join":{"id","state","why"}}` |
| `POST team/joins/<id>` | `{"admit":true,"role":"viewer"\|"participant"}` or `{"admit":false}` → `{"ok":true}` |
| `POST team/workspaces/<id>/members/<fp>` | `{"role":"viewer"\|"participant"}` or `{"remove":true}` → Workspace |
| `POST team/workspaces/<id>/leave` | `{}` → `{"ok":true}` |
| `GET team/workspaces/<id>/channel?after=<seq>&limit=<n, 200>` | `{"posts":[Post],"last_seq"}`, oldest first |
| `POST team/workspaces/<id>/channel` | `{"text"}` → `{"post": Post}` |
| `POST team/workspaces/<id>/drafts/<did>` | `{"do":"post"\|"drop"}` → `{"ok":true}` |
| `POST team/workspaces/<id>/share` | `{"branch"}` → `{"shared": Shared}`; only after the owner's click |
| `POST team/workspaces/<id>/shared/<sid>/unshare` | `{}` → `{"ok":true}` |
| `POST team/workspaces/<id>/shared/<sid>/fetch` | `{}` → `{"shared": Shared}`; it starts, and the workspace says how far it is |
| `POST team/workspaces/<id>/shared/<sid>/open` | `{}` → `{"worktree":"/absolute/path","notice"}` |
| `GET team/workspaces/<id>/overlap?issue=<issue id>` | `{"overlaps":[Overlap]}` |
| `GET status` | gains `"team":{"on","online","joins"?}`; `joins`: how many computers wait to be let into a workspace of which this one is the admin |

The branches, repositories, agents and pull requests of a workspace came later, and `api/workspace.rs` has their types and
calls. All of them are fields that an older engine leaves out: `GET team` gained `suggested_name` (an engine without it is
too old for Workspaces), `GET team/workspaces/<id>` gained `repos`, `branches`, `agent`, `agents_paused` and more fields of a
member. An unknown word in any of them is kept as text and shown quietly. Every `POST` of this table answers with the
workspace as `GET` gives it, where nothing else is said:

| Endpoint under `team/workspaces/<id>/` | Body |
|---|---|
| `invite` | `{"uses"?,"minutes"?,"admit"?}`, or `{"show":true}` for the open one → `{"link","code","expires_at","uses","uses_left","used","admit"}` |
| `repos`, `repos/<rid>` | `{"project_id","name"?,"kind"?}`; `{"project_id":"…"\|null}` connects and disconnects here, `{"name"?}`, `{"remove":true}` |
| `branches`, `branches/<lid>` | `{"name","repos":[rid],"from"?:{rid:"own branch"}}` → `{"branch","workspace"}`; `{"add":[rid]}`, `{"close":true}`, `{"reopen":true}` |
| `branches/<lid>/copy`, `remove_copy`, `send`, `undo`, `settle` | `{"repo",…}`: the own folder of the branch in one repository |
| `branches/<lid>/pull`, `push` | `{"repos":[rid],"title","body"?,"draft"}`, `{"repo"}`: answered at once, the branch says how far it is |
| `agent` | `{"level"?,"use"?,"per_hour"?,"per_day"?,"draft"?}`; a level is `off`, `answers`, `changes` or `pulls` |
| `agent/stop`, `agent/go` | `{}`; `{"post":id}` starts it for a post that waits, `{"drop":id}` leaves that post out |
| `agents` | `{"paused":bool}`, for every member |
| `core` | `{"open":bool}`: whether agents of members may work on this computer, for this workspace |
| `core/stop` | `{"id"}`: ends what one of `core.works` does here |
| `branches/<lid>/send`, `remove_copy` | also `{"repo","whose":"guest:<fp>"}`: the folder here in which the agent of this member works |

`POST team/agents/stop` with `{}` stops every run of a workspace on this computer. `POST team/workspaces` and `repos` take
`"open":bool` too: what `core` takes. `POST team/joining/<id>/stop` with `{}` ends a request of
this computer to join, and answers `{"ok":true}`.

What an engine sends since it lets agents of members work on the computer that has the code and says why computers do not find each other; an older one leaves it out,
and then nothing is said of it:

- `GET team`: `warnings`, a list of finished sentences and always there with such an engine (the app takes it as the sign that
  the engine knows all of this, `TeamLink::knows_guests`); `moved`: `{"was","now":[address]}|null`; `knocked`: `{"address","at"}|null`, the
  last computer that is no member and reached this one; in `joining` also `hint` and `can_stop`. `POST team` with an address
  is the yes to the network this computer is in now.
- `GET team/workspaces/<id>`: `needs`; `lost`: `{"since","looks_for":[{"name","address"}],"admin":bool,"hint"?}|null`; `core`:
  null where nothing is connected, else `{"open":true|false|null,"asks":[{"member":"<fp>","name"}],"works":[{"id","member":"<fp>",
  "name","agent","branch","repos":[rid],"since","files","write"}]}`. `open` is null until it was decided, which is a no; `asks`
  is filled only for the person who made the workspace, and only until then.
- A repository in `repos`: `elsewhere`: `{"member":"<fp>","name","state":"open"|"closed"|"old"|"away"}|null`.
- A repository of a branch: `guests`: `[{"member":"<fp>","name","agent","on":"<fp>","on_name","state","files","worktree"|null}]`,
  the folders of members' agents on the computers that have the code. `GET …/branches/<lid>/diff` takes `of=<fp>:guest` for one.
- `conflicts` and `stuck` have `from_name`, the member whose agent made the commit on this computer (null for the own ones):
  "The changes of Tomo's agent". A conflict that this agent left has its folder here, and the person here settles it. A
  conflict at another member has `on` and `on_name`. A turn, running or done, has `there`: `{"member":"<fp>","name"}|null`.
- `why` of an agent can be one of the words `core_closed`, `core_away` and `core_old`, which this app turns into a sentence
  (`core_words::why_not`); a sentence of the engine is shown as it is.


- Member: `{"id":"<fp>","name","role":"admin"|"participant"|"viewer","me","state":"online"|"away"|"never","last_seen","worktrees":[{"name","branch","head","dirty","changed_files","changed_count"}],"running":[{"issue","agent":"codex"|"claude","task","of"}],"left"?}`.
  `left`: the member left and is still on the list.
- Shared: `{"id","member":"<fp>","member_name","mine","branch","head","files","shared_at","fetched":{"ref","head","at"}|null,"transfer":{"state":"fetching"|"failed","bytes","why"}|null,"worktree":"/absolute/path"|null}`.
  Its state on the page is one of seven (`words::branch_state`): mine; offered; fetching; failed; newer (the
  head that was fetched is not the head on offer); fetched; opened. A transfer that runs or failed counts before
  what came earlier, and newer before fetched and opened.
- Overlap: `{"path","worktree","members":[{"id":"<fp>","name","branch"}]}`.
- Post: `{"seq","id","at","kind":"say"|"note"|"started"|"done"|"shared"|"joined"|"left","text","author":{"member":"<fp>","name","kind":"person"|"agent"|"argus","agent":"codex"|"claude"|null,"me"},"refs":{"branch"?,"issue"?,"task"?,"of"?,"files"?,"shared"?,"agent"?}}`.
  `agent` (`codex` or `claude`) is in the refs of a `started` fact when an agent runs it. The engine writes the
  text of a `started`, `done` or `shared` fact from its refs on every computer; a `joined` or `left` fact comes
  from the admin's computer and names the member in its text alone.
- **The item of an issue's conversation**: `{"kind":"team","text":"<plain lines for the reader, one for each post or fact>","count":3,"seq","at"}`.
  It is one more kind of item, with one more field (`count`); nothing else of an item changes. An app of 0.7.0
  that meets it does not break: it draws a kind it does not know as the words of the agent, so there the lines show
  as plain text between the steps, without the fold. This is why `text` is plain lines and holds no markdown.

**The answers of the contract** that every part of Argus is tested with are in `fixtures/contract`: `api/workspace_tests.rs` reads
them with the app's own types. `workspace-full`, `workspace-small`, `workspace-alone`, `workspace-joined`, `workspace-viewer`,
`workspace-conflict` and `workspace-older` are folders of samples with branches, agents and pull requests. About the
computer that has the code there are, at a member, `there-new` (somebody who came in a minute ago and has none of the code),
`there-works` (the own agent works at the maker, beside another one), `there-closed` (the maker has not allowed it yet) and
`there-ways` (a repository in each place it can be); at the person who made the workspace `core-asked` (agents wait for the
yes in two workspaces) and `core-works` (two agents work here, and each left something in a branch);
about the network `link-moved` (this computer is in
another one), `link-lost` (alone in two workspaces, a member of one and the admin of the other, with a firewall that keeps the
others out) and `link-silent` (three requests to join: one refused, one waits for the admin, one nobody answers).

**Samples.** With `ARGUS_DESKTOP_FIXTURES=1` the default folder is the computer of a participant of one workspace
with three members, a channel with every kind of post over two days, four shared branches (opened, offered,
failed, one's own), an overlap and a draft. A folder in front of it (`ARGUS_DESKTOP_FIXTURES_DIR`) gives another
state: `team-admin` (a request to join, a branch on its way, one fetched), `team-two` (two workspaces, a request to
join the second one, and a request of this computer that waits), `team-viewer`, `team-off`,
`team-joining` (four requests of this computer: one reached its admin, one did not, one was refused, one failed),
`team-error` (the port is taken), `team-new` (nobody else, nothing said), `team-members` (the
admin with a participant and a viewer), `team-removed` (the viewer's computer after the admin removed it),
`team-closed` (a participant's computer after the admin left, with a branch that was shared again after more
commits) and `team-older-engine`. In sample mode the rows of the sidebar ask for the team whatever a status says. The samples answer every write of the contract
as the engine does, with its refusals, and keep the result in memory until the app quits; their times are moved
by whole days so the newest post is of today or yesterday, and an invite that a sample has open ends seven
minutes from now. A request to join waits for three more `GET team` (from the second on it has reached the other
computer) and is then let in as a viewer of a workspace of two; the code `000000` is the wrong code and fails at once, `111111` is refused by the admin after
the wait, `222222` is answered by nobody. The answer to the card and the switch are kept, and a run that is stopped is gone
from the list; no agent works in the samples. The link and the code of a sample invite are made up and reach no computer. The
overlap of an issue is the one of its worktree (`iss07shop` works in `shop-mono-7`).
