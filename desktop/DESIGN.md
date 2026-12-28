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
| Look | One window (section 2): a rail of icons, a sidebar whose content follows the chosen icon, a list column where a page has a list, and the content. White pages, cool grey for the rail and the sidebar, navy as the accent, a main button in the colour of the text, no app name drawn anywhere in the window. |
| Names | Bundle id `io.github.f8fvwgzc.argus`, LaunchAgent label `io.github.f8fvwgzc.argus.daemon`, CLI `~/.local/bin/argus`, data `~/.argus` (old `~/.lge` migrated, left as a symlink). |
| Licences | ADAR (MIT, (c) 2026 Mikel García) algorithms may be ported with a header comment and an entry in `THIRD_PARTY_NOTICES.md`; the same holds for Wake (MIT, (c) 2026 Corey Chiu). Their names and logos are not used. |

## 2. Layout of the app

Since 0.6.0 the window has one layout for every place: a **rail** of icons at the left edge, the **sidebar** of
the chosen icon next to it, a **list column** where a page has a list, and the **content**. Rows, headers and the
search panel have parts that were ported from **Wake** (https://github.com/iAmCorey/Wake, MIT); they are listed in
`THIRD_PARTY_NOTICES.md`, and Wake's name, logo and pictures are not used. The colours are Argus's own. Two
older wishes stay: **icons with a tooltip choose what the sidebar lists**, and **the app name is never drawn in
the window**.

```
┌────┬───────────────┬──────────────────────┬─────────────────────────────────────────┐
│● ● ●  ▯ ‹ ›        │ Chats Sessions Live  │ ▢ Session · ● running              ⟳  … │
│ ▣  │ argus-demo  … │ argus-demo        …  │ Group the trace events                  │
│ ⑂  │ ▥ Board     7 │ 9 sessions           │ main · 12 minutes                       │
│ ▦  │ ▭ Conversat… 2│ Today ────────────── ├─────────────────────────────────────────┤
│    │ ◉ Reviews   3 │ Group the trace ev…  │                                         │
│    │ ⌄ Projects    │ ▢ main     ● running │      what is read, text at most 720 px  │
│    │   All projects│ Add a retry budget…  │                                         │
│ ⌕  │   argus-demo  │ ▢ main     ● waiting │                                         │
│ ◎  │   payments    │                      │                                         │
│ ●  │ + New project │                      │                                         │
└────┴───────────────┴──────────────────────┴─────────────────────────────────────────┘
 rail  sidebar 224     list column 336        content
 52
```

- **Rail** (52 px, `ui/rail.rs`): icons, each with a tooltip that names the place and its key. From the top
  Projects ⌘1, Repository ⌘2 and Dashboard ⌘3; at the foot the button for light and dark, Search ⌘K, Settings ⌘,
  and a 7 px dot for the engine. The button for light and dark is a moon while the app is light ("Switch to
  dark") and a sun while it is dark ("Switch to light"). A click sets the opposite of what shows now and saves
  it as the choice of Settings > Appearance (`Appearance::switched`); a choice that followed macOS becomes Light
  or Dark.
  Its top 44 px are empty: the traffic lights are there. A button is 34 px; the chosen one stands on `surface`
  with a `hairline` ring. A 6 px dot on Projects, in the accent, says that a session, the run of an issue, a
  review or a chat is at work; it is amber as soon as a chat waits for an answer, and the tooltip says how many
  chats wait and work. The engine's dot is green while Argus runs, amber while it connects or while the proxy is
  being started, stopped or restarted, red when the proxy does not answer or its settings cannot be read. Its tooltip says
  what the status line of the sidebar says, and a click opens the page of Settings that puts it right.
- **Window buttons**, right of the traffic lights: hide or show the sidebar (⌘B), back and forward (⌘[ ⌘]). Back
  returns to exactly what was shown before: the icon, the project and its part, the session, issue, chat or
  review, the page of Settings. The tooltip names the place. The shell draws them once, over the sidebar's top;
  with the sidebar hidden they stay where they are, over the column that is then next to the rail.
- **Sidebar** (224 px, ⌘B hides it, the rail stays; `ui/sidebar.rs`): a 44 px strip that the window buttons lie
  over, a title (HEADING), then the rows and groups of the chosen icon (table below). At its foot one status line
  appears when there is something to say: "Connecting…", "Argus is not running" (with Start), a settings error, or
  "Update to 0.6.1". A click on it opens the page of Settings that belongs to it.
- **List column** (336 px, ⌘\ hides it): only Projects > Conversations and Projects > Reviews have one. Below
  1,200 px of window width it gives way once a chat, a session or a review is open, and ⌘\ brings it back until
  the app quits.
- **Content**: the rest. The board, the pages of the Dashboard and the pages of Settings have a 44 px strip at
  their top with the place in words, the name of the icon and then the page ("Projects / Board"), on a soft
  gradient (`page_grad`) that ends on a line; the window moves by it. The page of an issue has its header in that
  strip, and a view of the repository names its place in the opening line of its header ("Repository /
  Worktrees"). One light line stands between the rail, the sidebar, the list column and the content.

| Icon | Title of the sidebar | Rows | Groups | List column | Content |
|---|---|---|---|---|---|
| Projects ⌘1 | the chosen project, or "All projects" | Board (open issues), Conversations ("2 live": sessions that run or wait), Reviews (their number) | Services (only for a project that has them); Projects ("All projects", then every project with its number of sessions and a dot while it runs or waits); "New project"; Deleted folders | Conversations: a control "Chats, Sessions, Live" and the list of that kind. Reviews: the reviews, newest first. Board: none | the board or an issue (section 8); a chat or the page that starts one (section 14); a session; a live session as it happens; a review's chat or the page that starts one (section 9) |
| Repository ⌘2 | the chosen project, or "Repository" | Worktrees (their number), Branches, Changes, Tables, Flame graph | Projects (every project with its number of worktrees); "New project"; Deleted folders | none | that view of the chosen project's repository; "Pick a project" while none is chosen |
| Dashboard ⌘3 | "Dashboard" | Dashboard | Activity: Sessions, Prompts. Savings: Savings, Rules, Replay, Cache. Graph: Folders | none | that page |
| Settings ⌘, | "Settings" | none | AI: AI providers, Code review. Projects: Board. Engine: Proxy, Codex, Tokens. App: Appearance, Updates | none | that page |

**Places.** Where the user is, is one value, `state::Place`: the icon and page (`Section`), the project, the part
of Projects (`ProjectPart`: Board, Conversations, Reviews), the kind of conversation (`ConvKind`: Chats, Sessions,
Live), the open issue, chat, session, live session and review, the view of the repository (`RepoTab`), the service
the project is narrowed to, and the page of Settings (`SettingsPage`). Every move goes through `AppState::go`, which
keeps the place that is left for Back (50 steps). The question "is this on the screen" is asked in one place, the
`shows_*` functions of `AppState`; no view compares sections itself.

- **One project for two icons.** The project chosen under Projects is the one chosen under Repository. A click on
  a project in the sidebar chooses it and stays on the page; "All projects" (under Projects only) shows everything
  again. Choosing another project closes the issue, chat, session and review that were open and forgets the
  service. The menu "…" behind the title has Rename, Services and, for a project the user made, Remove from
  Argus (section 4).
- **Services** (the group under Projects): "All services", then one row for each service of the chosen project with
  its open issues and its path as the tooltip. A click narrows the board, the sessions and the live sessions to
  that service (`Place::service`, the service's path); a second click on it shows all again. Chats have no service.
- **Remembered**: the icon, the part, the kind of conversation, the project, the view of the repository and the
  window's frame (`~/.argus/desktop.json`). Settings is never the place the app opens on. A file of 0.5.5 that
  names "board", "chat", "live", "reviews" or "projects" opens the place that took its role. Conversations opens
  on Sessions until Chats was opened once, because the list of chats starts Codex.
- ⌘N starts a chat from every place: Projects > Conversations > Chats, on the page that starts one.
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
  main window, not a window of its own. The sidebar lists its eight pages in four groups, and Back and Forward work
  as everywhere. A page is the strip, a title, one sentence, and cards with hairlines between their rows, at most
  720 px wide. Asked for while no window is open, it opens the main window on that page.
- **Messages** ("Saved", an error with what failed) are a small card in a row of its own under the page, so it never covers a message
  box or a button. An error stays until it is closed; that of a chat goes with the next try there. The pages of
  Settings show a notification of the library instead.
- **Drag** the window by the strip over a page, a page's header or the first line over what is read; a double click
  there does what macOS does with a title bar.

**Pages**

- **Dashboard** (at most 1400 px wide, centred beyond that): five numbers for 24 hours, 7 days or 30 days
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
- **Sessions** and **Live** (Projects > Conversations; `ui/projects/sessions.rs`, `ui/projects/page.rs`, `ui/live.rs`):
  the list has the sessions of the chosen project, or "All sessions", by day; for a project its menu has "Show
  background sessions". The list of Live has the sessions that run, wait or just finished, and the menu of its
  header picks which of them are listed: "All live", "Running", "Waiting for you", "Just finished". While the project
  is narrowed to a service, both lists have the sessions of that service, and a quiet line under the head says
  "Only sessions of api" with "Show all". In a window of 1,200 px or more Live shows the session at the top of its
  list before one is picked; in a narrower one the content says "Pick a session", and the list gives way once one is
  picked.
- **Chats** (Projects > Conversations > Chats; section 14; `ui/chats/`): a conversation the user can go on with.
  - **New chat**: the project or a folder, there or in a new worktree with the branch it starts from, what Codex may do
    (four choices, each with one sentence), and the first message. ⌘Return starts it. In a small window the chosen row
    is out of sight, so its sentence stands over Start too. The model is "As set in Codex" with its name until another
    one is chosen; when Codex's list for a ChatGPT account does not have that model, the same place says so. Where one
    of a few is chosen, here and in a question, the rows are a radio group of the library: Tab goes to the group, and
    the arrow keys choose in it.
  - **The facts** under the title: the model with its level, the tokens, how full the context is and at which size Codex
    compacts, the folder, "3 files changed" (opens Repository > Changes), and what Argus did for this chat. A chat that does not go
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
- **Repository** (`ui/projects/project.rs`): a short header (the project's name, its state, where it is) over one
  of five views, which the rows of the sidebar pick. No list stands beside any of them. **Worktrees**: a map drawn
  on a canvas (the main folder, one curve per worktree in its lane colour with folder, branch, ahead/behind,
  changes and the Codex session that owns it), then rows of two lines with "Show its changes", "Reveal in Finder"
  and "Copy path". **Branches**: the lane graph (a port of ADAR's `computeGraph`), with commits made by Codex
  marked; date, author and SHA appear as the width allows. **Changes** (the Review tab of 0.5.5; its key in the
  preferences is still `review`): a worktree against the merge base with the default branch, files left and diff
  right, one above the other when the page is narrower than 600 px. Opened from a chat or an issue it shows the
  worktree their folder is in; when there is none it says so, without the changes of another one. Its card ends
  with Commit, Push and Create pull request, each only while there is something to do for it. A click opens a sheet
  that names the branch and says what git will do; only the button of the sheet does it. What was typed in a sheet
  waits for the step while the app runs, also without the sheet and the window. **Tables** and **Flame graph** are
  full pages (section 13).
  - A project the user made of a plain folder is no git repository: Worktrees, Branches and Changes then say "Not a
    git repository" in one sentence and ask git nothing; Tables and Flame graph stay. When the folder of such a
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
  the projects last used with their dots, then a 44 px bar with "Open Argus",
  an update and "…". The status item is an eye as a template image. If the panel cannot be placed, the item falls back to an `NSMenu` with the same commands.

### Design system (binding for every screen)

Colours, type, spacing, radii, motion and fixed widths are constants in `theme.rs`; a `Palette` is read through
`theme::palette(cx)`. Rows, headers, badges, cards and empty states are built once in `ui/parts.rs` and
`ui/widgets.rs`. Views never use a raw hex or a font size that is not there.

**Colour.** Grey, black and navy. White pages, a sidebar and a list one soft step below them, the rail one step
further, a light line between the columns. Light is the default; dark or "follow the system" in Settings. Every
field of `Palette`, with the values of `theme.rs`:

| Role | Light | Dark | Use |
|---|---|---|---|
| `window` | `#ffffff` | `#111318` | full pages, the header over what is read |
| `surface` | `#ffffff` | `#171a21` | what is read, cards, tables, menus, dialogs |
| `rail` | `#f1f2f5` | `#090a0d` | the rail |
| `sidebar` | `#f6f7f9` | `#0c0e12` | the sidebar |
| `sidebar_ink` | `#3a3f4b` | `#c6cad3` | text of its rows |
| `sidebar_line` | `#e4e6eb` | `#20232b` | the line right of the rail and of the sidebar |
| `sidebar_active` | `#e7e9ee` | `#232733` | its selected row (hovered: 55%) |
| `sidebar_active_ink` | `#0f1320` | `#f3f4f7` | text of the selected row |
| `list` | `#fafafb` | `#0f1115` | the list column |
| `list_hover` | `#f0f1f4` | `#1a1d24` | a row of it under the pointer |
| `list_active` | `#e6eaf3` | `#1c2740` | a selected row outside the sidebar |
| `hairline` | `#e7e8ec` | `#262931` | 1 px lines |
| `line_strong` | `#d9dce3` | `#353945` | borders of inputs and message boxes; a board card under the pointer |
| `muted` | `#eff0f3` | `#20232b` | badges, the user's bubble, icon circles, empty tracks |
| `hover` | `ink` at 3.5% | white at 4% | a row under the pointer on any surface |
| `fill` | `#eff0f3` | `#1f222a` | quiet buttons, the search field |
| `fill_hover` | `#e5e7ec` | `#292d37` | the same under the pointer; the count of a board column |
| `fill_active` | `#d9dce3` | `#333845` | the same while pressed |
| `ink` | `#0f1320` | `#eceef2` | text |
| `dim` | `#5b6170` | `#a0a6b4` | everything that is not the main text |
| `icon` | `#808591` | `#6e7583` | an icon at rest: in the rail, next to a row. Never text |
| `accent` | `#1f3a6e` | `#8aa6e6` | navy: links, the running dot, the line of the chosen tab, progress, the border of a field that has the focus |
| `accent_hover` | `#2a4a88` | `#9db5ec` | a link under the pointer |
| `accent_active` | `#172d57` | `#7794d8` | a link while pressed |
| `accent_soft` | `accent` at 9% | `accent` at 16% | a place something can be dropped on |
| `on_accent` | `#ffffff` | `#0b1020` | text on the accent, on `bad` and on `navy_grad` |
| `primary` | `#0f1320` | `#eceef2` | the main button: black, white in the dark; what the library colours like it (a ticked box, a switch that is on) |
| `primary_hover` | `#232838` | `#ffffff` | the main button under the pointer |
| `primary_active` | `#000000` | `#d9dce3` | the main button while pressed |
| `on_primary` | `#ffffff` | `#0b1020` | text on the main button |
| `page_grad` | `#ffffff` to `#f5f6f9` | `#151922` to `#11141a` | the 44 px strip over the content, from its top to its line |
| `board_grad` | `#f4f5f8` to `#eceef3` | `#12151b` to `#0d0f13` | a column of the board, from its top to its foot |
| `navy_grad` | `#243760` to `#10151f` | `#8aa6e6` to `#5f7cc6` | bars of progress: the bar of a card whose run goes on, the bar of the tasks |
| `status` | `#7d8390 #1f3a6e #3366f0 #0f8f94 #18794e #b87503 #c62a32 #8b4fd0` | `#8b92a0 #8296c4 #4c8dff #2db6c8 #56c789 #d9a741 #ff7a70 #b58cf0` | the eight colours a status of a board can have: grey, navy, blue, teal, green, amber, red, violet |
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
- There are three text colours: `ink`, `dim` and `accent`. State is a dot and a word, never a filled badge.
- The main button is black (white in the dark) and the accent is navy. The library's main button, and what it
  colours like it (a ticked box, a switch that is on), take `primary`; its links, its progress and the border of a
  field that has the focus take `accent`.
- A gradient is made with `theme::gradient(angle, stops)`, in Oklab, with the angle as in CSS (180 runs from the
  top to the bottom). Only an element of the app takes one; the library's controls take plain colours.
- A status stores the name of its colour (`StatusColor`: `grey`, `navy`, `blue`, `teal`, `green`, `amber`, `red`,
  `violet`), never a value, so both modes and the contrast test keep working. A name this version does not know
  is drawn grey (`Palette::status_named`).
- The token mix is always shown with its names. The tokens are called thinking; reasoning is the word for the
  level. A count in a list or a header is a plain number; the count of a board column stands in a small box.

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

**Spacing** on a 4 px grid: `XS` 4, `SM` 8, `MD` 12, `LG` 16, `XL` 20, `XXL` 24; `ICON_GAP` 6 between an icon
and its text everywhere. Pages have 24 px at the sides, the list column 16.

**Radius.** `RADIUS_BADGE` 6 for badges; `RADIUS_BUTTON` 8 for buttons and inputs, which the library's controls
take; `RADIUS_ROW` 9 for rows, boxes inside a page and the buttons of the rail; `RADIUS_BOARD_CARD` 10 for a card in
a column of the board; `RADIUS_CARD` 14 for panels, dialogs, cards and the columns of a board.

**Buttons**: 24 px high in rows and headers, 32 in dialogs and Settings.

**Icons** (`ui/icons.rs`): Lucide only, as thin lines of one weight. Lucide draws on a 24 px grid with a line of
2; Argus draws a line of 1.5 (`icons::STROKE`). An icon drawn at 12 px or smaller keeps the line of 2, because 1.5
is less than one pixel of a plain screen at that size: take it from `icons::dense::…`, or `icons::dense_kit(…)`
for an icon of the library's bundle. `icons::Assets` serves the library's bundle with the line of 1.5, so the icons
inside its own controls have the same weight; it stands in place of `gpui_kit_assets::Assets` wherever an app
context is made.

**Shadow.** None on content at rest. Menus, dialogs, the search panel and the floating panel of an issue have
one; a card of the board has one only under the pointer.

**Motion.** Three lengths, set on the library's theme too: `MOTION_FAST` 120 ms when a control answers (a hover
that fades, a mark that appears), `MOTION` 180 ms when a place comes in, `MOTION_SLOW` 280 ms when a panel slides.
The content fades in over 180 ms with `ease_out_quint`, once for each place (`theme::enter`, keyed by
`Place::enter_key`) and never when a poll answers. The floating panel of an issue slides in over `MOTION_SPRING`
420 ms on `theme::spring()`, `1 − e^(−6.5t)·cos(8t)`: fast at the start, about a tenth past its place, then at
rest. The running dot breathes only while it is visible. With macOS Reduce motion nothing pulses, what would
fade in is shown at once, and the moving bar of a board card stands still in the middle of its track.

**Window.** `WINDOW_DEFAULT` 1320×820 when it opens for the first time, `WINDOW_MIN` 1040×640. A full page is
`page_width(window)` wide, what the rail, the sidebar and its own two sides of 24 px leave: 716 px in the smallest
window (`PAGE_MIN`; no table and no row of numbers may be wider), 996 px in the default one. Below
`LIST_GIVES_WAY` 1,200 px the list column gives way to what is open. Text is at most `READING_WIDTH` 720 px wide.
Native full screen (green button, ⌃⌘F). Keys: ⌘1 Projects, ⌘2 Repository, ⌘3 Dashboard, ⌘, Settings, ⌘K search,
⌘N a chat, ⌘[ ⌘] back and forward, ⌘B (and ⌃⌘S) the sidebar, ⌘\ the list, ⌘R refresh, ⌘W closes the window, ⌘Q
quits, Esc closes what is open. The View menu has the same places and commands. In a dialog Return presses the
button that has the focus and no other. A question ("Delete this issue?") and "Post to GitHub" begin at Cancel,
the Push sheet at its button.

**States.** When the daemon lacks something the app needs, every page says the same: "The Argus engine is older than this app. Choose
Set Up Argus… in the Argus menu to update it." Every region has loading (skeletons in the final shape), empty (one sentence and the action that
fills it) and error (what failed) states. After an outage the last numbers stay.

**Smoothness.** HTTP and the CLI run on the background executor; a poll notifies only when its answer changed;
long lists use `uniform_list`, `v_virtual_list` or `DataTable`; while every window is hidden only the 3 s status
poll of the menu-bar panel runs.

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
| `api/chat.rs` | chats | serde types, bodies and paths for the endpoints in section 14 |
| `cli.rs` | foundation | finds the CLI (`~/.local/bin/argus`, then `~/.local/bin/lge`, then a path from settings) and runs subcommands with `--json` on the background executor |
| `state.rs` | foundation | `AppState` entity: polling (status 3 s, projects 5 s while visible), last-good snapshot, errors, seen-marks, prefs (`~/.argus/desktop.json`); where the user is (`Place`, `Rail`, `Section`, `ProjectPart`, `ConvKind`, `RepoTab`, `SettingsPage`), the history of places, and the `shows_*` questions |
| `ui/shell.rs` | foundation | the window: rail, sidebar, list column and content, the window buttons, which view a place shows, the fade of a place that comes in, the message card |
| `ui/rail.rs` | foundation | the rail of icons: the three places, the button for light and dark, Search, Settings, the dot of the engine |
| `ui/work.rs` | foundation | what the Projects icon shows: the board or an issue, a chat, a session, a live session or a review, each view made when its part is shown and kept |
| `ui/sidebar.rs` | foundation | what the sidebar lists for each icon of the rail, the menu of the chosen project, and its status line |
| `ui/parts.rs` | foundation | the parts every page is built of: sidebar rows, the buttons of the rail, the strip over the content with the place in words, page and reader headers, list rows, badges, cards, dialogs, empty states |
| `ui/search.rs`, `ui/ask.rs` | foundation | the ⌘K panel, and its tab "Ask the code" |
| `ui/reader.rs` | conversations | the header over a conversation and its facts |
| `ui/widgets.rs`, `ui/icons.rs` | foundation | shared pieces: rows, state dot, section header, empty state, number/byte/percent/time formatters (ported verbatim from the web page's JS); the Lucide icons the default bundle lacks |
| `ui/overview.rs`, `ui/charts.rs` | foundation | the dashboard of section 2; the map of a year, weekly bars, the bars of a range, the token mix |
| `ui/chat.rs`, `ui/composer.rs` | conversations | the chat transcript every conversation uses (blocks in, rows measured lazily, follows its end) and the message box |
| `ui/transcript.rs` | conversations | a Codex session as that transcript: fetches its trace, turns events into blocks |
| `ui/items.rs` | conversations | the items of a review, an issue or a chat (sections 9, 11 and 14) as that transcript: steps folded, a run as one quiet line |
| `ui/live.rs` | conversations | the Live list with its menu of what is listed, and the selected session |
| `ui/chats/mod.rs`, `data.rs`, `list.rs`, `start.rs`, `page.rs`, `words.rs` | chats | section 14: the view of Conversations > Chats; the chats and every change to them (one entity, shared with the menu-bar panel); the list; the page that starts a chat; the open chat; states, facts and groups in words |
| `ui/chats/follow.rs`, `question.rs`, `model.rs`, `pictures.rs`, `draft.rs` | chats | what of a chat is here already and what to ask for; the card of a question and which key answers; the buttons of access, model and level, and what of them is sent; the pictures of a message; what was typed and not sent |
| `ui/board/mod.rs`, `data.rs`, `columns.rs`, `card.rs`, `filter.rs`, `context.rs` | board | section 8: the view of Projects > Board; the board's data, the columns of each project and every change to an issue or a context; the head, the filter row and the columns; a card; what narrows the board; the dialog of a context |
| `ui/board/issue.rs`, `conversation.rs`, `panel.rs`, `plan.rs`, `stages.rs`, `then.rs`, `talk.rs`, `pending.rs`, `place.rs`, `after.rs` | board | section 8, the page of an issue: `issue.rs` is the header strip and the page while the issue is planned, `conversation.rs` the conversation with its message box, `panel.rs` the floating panel of an issue that is worked on, `plan.rs` the tasks with their tick boxes, `stages.rs` the four stages, `then.rs` the words of the group "Then"; `pending.rs` knows which answers count while something is on its way, `place.rs` is the branch and worktree of an issue, `talk.rs` follows what is said in it, `after.rs` keeps what is known of an issue's work after its run and says when the engine is asked |
| `ui/board/statuses.rs` | board | Settings > Board: the statuses of a project's board |
| `ui/board/engine_samples.rs` | board | tests only: the answers an engine of 0.6.0 gave over HTTP, kept in `desktop/fixtures/engine/` with invented folders, read with the app's own types and written again, so that a key the types drop is seen |
| `ui/reviewer/mod.rs`, `data.rs`, `list.rs`, `start.rs`, `chat.rs`, `claims.rs`, `github.rs`, `settings.rs` | reviewer | section 9; `claims.rs` says which names were not found |
| `ui/providers/mod.rs`, `data.rs`, `words.rs`, `picker.rs` | providers | section 10: the providers and every change to them (one entity, kept by `ReviewData`), their states and rules in words, and the button a model is chosen with |
| `ui/providers/page.rs`, `connections.rs`, `models.rs`, `rules.rs` | providers | Settings > AI providers |
| `ui/sessions.rs`, `ui/drawer.rs` | tabs A | Sessions tab, background requests, before/after table, import, session sheet |
| `ui/rules.rs`, `ui/savings.rs` | tabs B | Rules tab (modes, demotions), Savings tab (the proof, the tests, compact what-if); `rules.rs` has the mode buttons and the pending mode both use |
| `ui/cache.rs`, `ui/folders.rs` | tabs C | Cache tab, Folders tab (add/re-index/remove, browse picker, graphs, prune) |
| `ui/replay.rs`, `ui/prompts.rs`, `ui/settings.rs` | tabs D | Replay, Prompts, Settings (a place of the main window: its eight pages, incl. proxy, Codex, tokens, updates, appearance) |
| `ui/projects/mod.rs`, `page.rs`, `project.rs`, `sessions.rs`, `worktrees.rs`, `lanes.rs`, `branches.rs`, `review.rs`, `git.rs` | projects UI | phase-2 views: `sessions.rs` is the list of Conversations > Sessions and `page.rs` the session that is read; `project.rs` is the Repository icon, a short header over one of its five views; `review.rs` is the view called Changes; `git.rs` is Commit, Push and Create pull request in Changes, and their sheets |
| `ui/projects/manage.rs`, `service.rs` | projects UI | the four dialogs of a project (make one of a folder, rename it, set its services, remove it from Argus); the services of a monorepo as the sidebar and the lists of conversations use them |
| `ui/projects/data.rs`, `style.rs`, `fixtures.rs` | projects UI | the selected project's detail and commits shared by its views (fetched off the main thread, notify on change); tokens and formats of these views; the debug-only `ARGUS_DESKTOP_FIXTURES=1` switch that answers from `desktop/fixtures/projects` (a constant `false` in release builds); `ARGUS_DESKTOP_FIXTURES_DIR` puts a small folder in front of it, such as one of `desktop/fixtures/chat-*`, one for each state of the page of a chat. The samples answer the writes of 0.6.0 (columns, an issue, a project) as the engine does and keep the result in memory until the app quits |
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
| `POST projects` | `{"root":"/abs/folder","name"?}` → `{"project":Project}`: the project of the repository the folder is in (same id as before), else a `folder` project of the folder itself. It indexes nothing |
| `POST projects/<id>` | `{"name"?,"services"?}` → `{"project":Project}`; `name` `""`: the found name again; `services` `null`: found again, else `[{"path","name"?}]` |
| `DELETE projects/<id>` | → `{"removed":true,"listed":false}`; `listed` true: Codex worked there or Argus has a graph, so it stays in the list under its found name. Never a folder |

A refusal is a 400 with the engine's words (`{"error"}`), shown as they are. In the app: `make_project`,
`rename_project`, `set_services` and `remove_project` of `ui/projects/data.rs` (blocking, for `AppState::call`),
then `AppState::refresh` for the list. `Place::service` (set with `AppState::set_service`, gone with the project)
holds the path the board and the conversations are narrowed to.

**In the app** (`ui/projects/manage.rs`): four dialogs of the main window, over the page that is shown. Nothing is
checked in the app that the engine checks: what the engine refuses stands in its own words under the field it is
about, and the dialog stays open with what was typed. Paths and names are never logged.

- **New project** (the row "New project" under the Projects group of the sidebar): a field "Folder" with "Choose",
  and a field "Name" ("Optional. Without one, the folder's name."). The system's folder dialog opens only on a click
  on "Choose". A typed folder is sent without spaces around it, with `~` as the home folder and without a `/` at
  its end. Under the fields: "A git repository is one project, also with many services. A plain folder becomes a
  project of its own. Argus writes nothing into the folder." "Make project" sends it, and the project that comes
  back is opened on its board. For a folder inside a repository the answer is the project of that repository, and a message
  says "This folder is part of the repository shop-mono. Its project is shown."
- **Rename** (the menu of the chosen project): a field "Name" ("The found name"); "Leave it empty to use the found
  name again."
- **Services** (the same menu): one row for each service with its path, a field for its name and "Remove from the
  list"; a field "A folder inside the project, for example apps/api" with "Add"; "Find again", which lets the engine
  look through the folder and forget the list ("Found 3 services.", or "No services found: this is a plain
  project."); Cancel and Save. A project without services says "No services: this is a plain project."
- **Remove from Argus** (the same menu, only for a project with `made`): asks once, "Remove shop-mono from Argus?",
  with "The folder, its issues and its chats stay. A project that Codex worked in stays listed." The keyboard
  starts at Cancel. After it: "shop-mono was removed from Argus. Its folder was not touched.", or "shop-mono stays
  listed: Codex worked in its folder, or Argus has a graph of it." When the removed project was the chosen one and
  is gone from the list, the place goes to all projects.

A service narrows by its **path** (`ui/projects/service.rs`): an issue is shown when `issue.service` is that path,
a session when its `service` is. The lists of Sessions and Live say "Only sessions of api" with "Show all". The
board has the same choice in its filter row (section 8).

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
 "compaction": {"limit": 150000, "state": "argus|config|waiting|off", "text": "…", "config_limit": null,
   "config_source": "", "asked_at": 1766570000,
   "models": [{"id": "gpt-6.2-sol", "window": 500000, "own": null, "limit": 150000}]},
 "sessions": [{"withheld_reasoning": {"items": 3, "reasons": {"prefix_mismatch": 3}}}]}
```
`batch_reads` and `focus_line` have the shape of `argus`. `percent`, `low` and `high` are percent, negative = less with
Argus; the shares are 0 to 1, `null` without data. `working_map.trial.effects` has differences for each compaction, with
the map minus without it: `find_calls`, `find_tokens`, `net_tokens` (the map's own counted) and `reasoning_tokens`.
`thinking.share_of_cost` is calculated from the prices of tokens. `compact_limit` is 0 (Codex decides) or 100,000 to
2,000,000. Verdicts and every `text` are the daemon's words, shown as they are.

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

## 8. The issue board

A board, kept simple: **issues** and **contexts** per project, columns that are the statuses of that project,
and a model one click away (which one: section 10). No sprints, labels, estimates or priorities. It is
Projects > Board (`ProjectPart::Board`): the board of the chosen project, or of all projects together.

- **Columns**: Contexts, then the statuses of the project in the user's order. A board starts with six: Backlog,
  Todo, In progress, On hold, Done, Canceled. They are set in Settings > Board (from 0.6.0, below): 1 to 12 of
  them, each with a name, a colour and a **kind**. The kinds are `backlog`, `todo`, `in_progress`, `hold`, `done`
  and `canceled`; `issue.status` holds the kind, so the rules of section 10 and an older engine keep working. All
  projects together are shown in the six kinds.
- **Context**: a named note (a requirement, a decision, a meeting transcript) of a project, with an optional
  branch or worktree. An issue links any number of them; their text goes to the model with the issue.
- **Runs** (by the daemon, with the model the user's settings choose): `discuss` and `plan` run read-only;
  `work` may write, only in the issue's own worktree. The issue is one conversation, whoever answers
  (section 11). A finished run leaves its changes in the worktree, for Repository > Changes. There the user commits, pushes and
  opens a pull request, each with a click of its own and after a sheet that names the branch. Argus does none of it
  on its own, and it never merges.
- **Start** links a worktree when the issue has none: `git worktree add` at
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
user's own words ("Make a plan", "Do the work" for the buttons); Sessions and Live show them too where they
know the form of the prompt.

| Endpoint | Body → answer |
|---|---|
| `GET board?project=<id>` (or all) | `{"issues":[Issue],"contexts":[Context],"codex":{"path":"/abs/codex"\|null}}` |
| `POST board/issues` | `{"project_id","title","body"?,"status"?,"contexts"?,"branch"?,"worktree"?}` → Issue |
| `POST board/issues/<id>` | any of `title body status position contexts branch worktree plan` → Issue |
| `DELETE board/issues/<id>` | `{"deleted":true}` |
| `POST board/contexts`, `POST` / `DELETE board/contexts/<id>` | `{"project_id","title","body","branch"?,"worktree"?}` → Context |
| `POST board/issues/<id>/run` | `{"mode":"discuss"\|"plan"\|"work","message"?}` → Issue, with `run.state` `running` |
| `POST board/issues/<id>/stop` | → Issue |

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
  once in 5 minutes per issue (and once more when Repository > Changes was on the screen since, where a pull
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

In `BoardData`: `columns(project)`, `columns_known(project)` (the engine has said which columns that board has),
`engine_has_columns()` (`None` until it answered; false for an engine before 0.6.0), `column_of`, `ask_columns`,
`save_columns`, `move_to_column`, `move_to_kind`, `set_service`, `set_tasks`, `tick_task`, `create_issue_in`,
`after`, `after_checking`, `check_after`. The columns of the shown project come with `GET board?project=<id>` on
arrival and then every 15 s; what the app saves is kept at once. The board itself (`GET board`, every project at
once, filtered in the app) is asked for every 4 s while it is shown, every second while a model works on an
issue, and every 15 s while only the sidebar counts its open issues. A change shows at once and is sent in the
background; a poll that was on its way meanwhile is thrown away, so a card never jumps back (`pending.rs`).
Titles, texts, plans, the titles of tasks and what is typed into the filter are never logged.

### The board on the screen (`ui/board/columns.rs`, `card.rs`, `filter.rs`)

Projects > Board is the place the app opens on. From the top: the strip ("Projects / Board"), a head row, a row
of filters, the columns.

- **Head** (56 px): the name of the board once (the project's name, or "All projects"), "7 open issues", and at
  the right "Statuses" and the main button "New issue". "Statuses" is there for one project and opens
  Settings > Board. On one project "New issue" opens a title field in the column of the kind Backlog that comes
  before the others, or in the leading column of a board without one; on all projects it is a menu "In which
  project?" with the projects whose folder exists, and the pick chooses that project and opens the field on its
  board. On all projects the count ends with "· choose a project to add contexts".
- **Filters** (40 px): a field "Filter issues" (120 to 240 px wide; it finds the words in a title or a text, or a
  number as `#12`), a menu "Service" when the project has services or one is set ("All services", then each; its
  label is then "Service: api"), and three chips: "Has a plan", "Running", "With context". While a filter is on,
  the right end says "Showing 6 of 8 issues" with "Clear", which takes every filter away, the service too. Both
  numbers are counted over the cards the columns hold, done and canceled ones too, so they are not the "open
  issues" of the head. The service is `Place::service`, the same one the sidebar's Services
  rows set. The filter is kept while the app runs and never saved; the engine is asked for the same board
  whatever is set (`filter.rs`).
- **Columns**: Contexts, then the statuses of the project; for all projects the six kinds. Until the engine has
  answered for the columns of the chosen project, the page shows its head and the grey boxes of a board that
  loads, not the six kinds; an engine before 0.6.0 has no columns to give, so its six show at once
  (`columns_answered`). Each column is
  between 192 and 320 px wide with 8 px between two; a wide window shares its room between them, a narrower one
  scrolls sideways. A column is a box on `board_grad` with a hairline and radius 14, as high as its cards; past the
  room of the window its cards scroll inside it. Its head (40 px) has a 6 px dot in the colour of the status, the
  name, and the count in a small box. A column draws 60 cards, then "Show 12 more". On one project its foot has
  "New issue": a title field ("What needs doing?") in that column. Return makes the issue and keeps the field for
  the next one; Esc, or leaving the empty field, closes it. An issue made while the board is narrowed to a service
  gets that service.
- **Contexts** column: its cards, and on one project "New context" at its foot. Empty, it says "Requirements,
  decisions and transcripts. Link them to issues and the model reads them." A context opens as a dialog: name,
  text, branch; Return in the name or the branch saves. It closes when the daemon has saved it; until then the text
  stays there, with the error when there is one. What was typed and not saved is there again the next time, while
  the app runs; only Cancel throws it away.
- **Card** (`card.rs`): `surface`, a hairline, radius 10, padding 10; under the pointer the border is `line_strong`
  and it has a small shadow. From the top: a badge (a dot in the colour of its status, then the name of its
  service, or `#12` without one); the title in at most two lines, dim for an issue that is done or canceled; a
  3 px bar in `navy_grad` while a model works on it (the share of its tasks that is done, or a part that moves
  when it has no tasks); one dim line of facts joined by "·". The facts: "run failed" with a red dot; then "no
  plan yet", "plan, no tasks", "plan 2/5" while the issue has no worktree, "task 2 of 5" once it has one; "pull
  request open" or "pull request merged" when the facts after its run are known; on all projects the name of the
  project. A done or canceled issue without a plan says nothing of a plan. No dates, no picture of a person, no
  estimate.
- **Moving**: a card is dragged to another column or to another place in its own; dropped on a card it stands
  before that card. On the board of one project whose columns are known the app sends the column
  (`move_to_column`: `column`, and the kind as `status` beside it); on all projects, and with an engine before
  0.6.0, it sends the kind (`move_to_kind`). A click on a card opens the issue (`Place::issue`).

### Settings > Board: the statuses (`ui/board/statuses.rs`)

A status is a column. The page has a row "Project" with a picker ("The board whose statuses are set here.", the
chosen project at the top), the sentence "Each status has a kind that Argus uses for its own moves. Issues of a
removed status go to the first status of the same kind. When no status of that kind is left, they stand in
the first status of the board and keep their kind.", and the group "Statuses": one row for each with a
field for its name, a menu for its kind (Backlog, Todo, In progress, On hold, Done, Canceled, each with one
sentence of what Argus does with it), eight dots for its colour, the number of its issues, "Move up", "Move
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
is updated." and offers nothing; without a project, "No project yet. Open a folder as a project; its board starts
with six statuses, which are set here."

### The page of an issue (`ui/board/issue.rs`, `conversation.rs`, `panel.rs`)

An issue opens as a page in place of the board, not as a modal. It has two phases on one conversation
(section 11): **planned** while the issue has no worktree, **worked on** once it has one.

- **Header** (44 px, on `page_grad`), the same in both phases: "Board" (back to the board), `#12`, the project,
  the four stages, and at the right the main button and the icon that deletes the issue ("Delete this issue?",
  "Its worktree and its branch stay."). The main button is there while the issue is planned: "Start", or a quiet
  "Start again" when its status is of the kind `done`. While it cannot start it is off and its tooltip says why:
  "It is answering. Wait for the answer, or stop it.", or what the route of the work says (section 10).
- **Stages** (`stages.rs`): Plan, Run, Speed, Review, drawn as done (a tick), now (in ink) or still to come
  (quiet). Plan: no worktree. Run: it has one, and a run goes on or no changes are known. Speed: no run goes on,
  files were changed, and there is neither a pull request nor a review: the moment to look at a flame graph.
  Review: a pull request or a review exists. A status of the kind `done` has all four behind it. Without the
  facts after the run (an engine before 0.6.0) an issue with a worktree stays at Run.
- **Planned**: one reading column with one scroll; the head of the page is the row at the top of the
  conversation's list. The title (a field), the status (a menu of the project's statuses), the text ("What should
  change, and how to check it"), then two cards and the conversation.
  - Card **Plan**: "2 of 5" and "Edit" (then "Save") in its head; the tasks, numbered, each with a tick box and
    its files in mono; "Plan text" folded under them. A plan without tasks shows its text. Without a plan: "No
    plan yet. Talk it through first, or let it write one." and "Make plan". "Edit" changes the plan's text;
    the engine then reads the tasks again from its `## Tasks` part and keeps the mark of a task whose title
    stands. A tick sends the whole list of tasks with that one tick changed (`plan.rs`, `set_tasks`).
  - Card **What Codex gets**: Contexts (add one, take one away, "New context…"), Service (a menu with "None",
    when the project has services), Branch ("Made when work starts" while there is none), and Folder ("None
    yet").
  - The message box ("Ask about this issue") has "Ask" and "Make plan"; under it "Read only until you start the
    work", and "Read only" for an issue that is done or canceled.
  - While nothing was said yet, a line under the cards invites: "Talk this issue through with Codex" and how it
    goes. A done or canceled issue says "This issue is done" (or "… is canceled") and "Nothing was said in its
    conversation. You can still ask about it."
  - Title, text and plan are saved when their field loses the focus. The status menu sends the column when the
    project's columns are known, else the kind.
- **Worked on**: the page is the conversation with its message box, as a chat. The box has "Ask", "Make plan"
  and the main button "Continue work"; while a model answers, "Stop". Under it: "Ask: read only. Work: can edit
  files in 12-fix-cache", the name of the worktree's folder. What the issue is lives in the floating panel.
- **A plan in the conversation**: where a model writes the files of a task in a line under it (`   Files: a.rs`),
  markdown would draw the task and its files as one line. The app draws that line by itself, under the task, in
  small quiet text (`pieces` in `ui/chat.rs`). Only the drawing changes: what is stored and sent stays as it is.
- **Panel** (`panel.rs`): 300 px wide at the right of the page, 16 px from its top, right and bottom edge,
  `surface` with a hairline, radius 14 and a shadow. Folded it is a tab at the top right, 30 px high, with "2 of
  5" or "Issue" (tooltip "Show the issue"). In a window of 1,200 px or more it starts open and the conversation
  keeps 316 px for it; in a narrower one it starts folded, and opened it lies over the conversation, but never
  over the message box: the foot of the page (the box and the line over it that says what the model does) then
  ends at least 16 px left of the panel (`foot_room`), so Stop, Ask, Make plan and Continue work can always be clicked.
  The user's click wins until another issue is opened. When the work starts while the page is open, it slides in once from
  40 px below, over 420 ms on the spring of section 2. From the top:
  - "Issue #12" and the button that folds it; the title (a click changes it);
  - Status, Service, Branch, Worktree and Contexts. An issue that holds no branch shows the branch its worktree
    is on, from the project's list of worktrees, else "None". The path of the worktree is cut at its start, so
    its end stays; the tooltip has the whole path. The menu of the worktree has "Show in Finder", "Copy path"
    and the ways to let the issue go of it: "Use a new worktree", "Use a new worktree and branch", "Use a new
    branch". Nothing is deleted by them;
  - "Text" folded, and "Plan text" folded when there is one;
  - "Tasks 2 of 5" with a bar and the tick boxes, when the plan has tasks;
  - the group **Then**, four rows that lead to the pages where the next step is made. The icon of the row to look
    at next is in the accent: Changes at the stage Run, Flame graph at Speed, Pull request and Review at Review.

| Row of "Then" | Its line (`then.rs`) | A click |
|---|---|---|
| Changes | "3 files · +41 −7"; "No changes yet"; "No changes found" (no worktree, or its folder is gone); "Show what changed" without the facts | Repository > Changes on the issue's worktree (`AppState::show_changes`) |
| Flame graph | the name of the newest recording and when it was made ("Recorded" and the time when it has no name); "No recording yet"; "Open the flame graph" without the facts | Repository > Flame graph of the project |
| Pull request | "#57 · open · can be merged", "#57 · open · has conflicts", "#57 · merged"; "Create it under Changes" while none is known | its page on GitHub in the browser (an `https` link only), else Repository > Changes |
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
| `GET board/issues/<id>/items?after=<seq>` | `{"issue":Issue,"items":[Item]}`, as `reviews/<id>` |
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
An issue's composer has the model as a button, "Auto · GPT-6-Luna · high" with the reason as its tooltip, opening to Auto and every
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

| Endpoint (callers on this machine only) | Body → answer |
|---|---|
| `GET chat` | what Codex is, below, and the chats this daemon has open. From memory, for a page that asks every second |
| `GET chat/threads?project=<id>&search=&archived=1&cursor=` | `{"threads":[Thread],"next":"…"\|null}`: Codex's own list, newest first, 50 at a time. With a project a page can be shorter although `next` is set. `search` finds names, in any capitals, and what the user or the model said; one or two letters only names |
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
