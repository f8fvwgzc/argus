# Changelog

## v0.10.12 (2027-01-02)

**Fixed: Argus offered Qwen3 14B, and llama.blood could not start it**

- **Download one** had Qwen3 14B (9 GB). llama.blood 1.0.0 has code for five shapes of attention on a Mac, and the one of
  this model is not among them. After the download it ended with "Function attn_prefix_b1_r5_d128 was not found in the
  library". Argus now offers Qwen3 4B and 8B.
- Argus looks at the shape of every model file on your computer, and at the way it splits text, before it chooses
  llama.blood for it. The row of a model that llama.blood cannot run says so, and why.
- When such a model is asked anyway, the message says what is wrong and what to do, and not the name of a missing function.
- You have Qwen3 14B already? **Delete** in its row, see below. llama.blood stays as it is.

**New: Delete for the models that Argus downloaded**

- In Settings, AI providers, the row of such a model has **Delete**. It says how large the file is, asks once, and deletes
  it from your computer. Before, the button was called **Remove**, and only its question said that the file goes too.
- It is also there under **Installed on this computer**, for a downloaded model that is not in use and for a download that
  you stopped.
- Files that Docker, Ollama, LM Studio or you keep are not deleted by Argus. Their rows keep **Remove**, which takes the
  model out of the list only.

Tested: 2,694 tests of the engine and 1,070 of the app. The real llama.blood 1.0.0 was started with tiny made-up models in
nine shapes: those of Qwen3 1.7B, 4B and 8B answered, those of 14B and 32B ended as the whole model does. Argus with that
program said why the shape of 14B does not start, and deleted a downloaded file, a part of one, and nothing else. Not tried:
the real Qwen3 8B.

## v0.10.11 (2027-01-02)

**Fixed: a small model answered "I cannot write code", and needed minutes for a small question**

- In a chat with **Read only**, the rules for a model on your own computer said only what it may not do. A small model took
  that as "I cannot generate or write code". Now they say that it writes code into its answer, and that only the files of
  the project stay as they are. To let it change files, choose **Work in a worktree**.
- A model that still says it cannot write code, or that it is only a language model, is told that it can, and asked once
  more. This works for Argus's own agent too. Before, it worked only for Codex.
- A message that names nothing, such as "Can you write a code?" or a greeting, goes to such a model without code of the
  project. Argus used to look up the words "write" and "code" in the project and send what it found. The code comes with
  the first message that is about something.
- In a project that was just opened, such a message no longer waits for the first reading of the code. That took up to 15
  seconds. A question about the code still waits, 15 seconds at most, because the model then finds the place at once.
- The first words of an answer are shown at once when they cannot become such a refusal. Before, a local model had to
  write 240 characters first.

**New: you see what takes the time**

- Until the first word, the chat says **The model loads and reads**. Under each answer stands after how many seconds the
  first words came and how many tokens a second the model wrote.

**Tested**: 2,693 tests of the engine and 1,069 of the app. Argus ran with a program that stands in for a small model, and
without Codex. In Argus's own repository, "Can you write a code?" now sends 5,015 characters in a chat with Read only, and
8,070 in one that works in a worktree, where it sent 13,461 before. Right after the project was opened, the request goes
out after 1 second instead of 15.8. A real Qwen2.5-Coder with 7 billion parameters has answered in a chat of 0.10.10. How
many seconds such a model saves with this version was not measured.

## v0.10.10 (2027-01-02)

**New: a chat with a model on your own computer runs with Argus's own agent, without Codex and without a key**

- In the model menu of a new chat, the models on your computer stand first, under **Argus agent**. Before, a chat with such
  a model went to the Codex program and could end with "Codex ran out of room in the model's context window".
- Codex need not be installed for these chats. Without it the page Chat used to be closed.
- With **Read only** the agent reads the project and answers. With **Work in a worktree** it changes files, always in a
  git worktree of this chat, never in the project's own folder. You look at the changes in **Changes** and commit there.
- When a chat has filled three fifths of the model's window, the next message goes with a short form of the conversation,
  and the chat says so. **Compact now** in the "…" menu does that earlier.
- These chats stand in one list with those of Codex, with the same search, names and archive. After a restart of Argus
  they are there, and a turn that was cut off says so.
- **The chats with Codex stay as they are**, with the models of Codex. A chat keeps the agent it began with. In the
  terminal `codex -m local/<name>` works as before.

**Changed**

- A new chat for which you choose no model, when Codex is set to a model on this computer, goes to Argus's own agent too.

**Tested**: 2,687 tests of the engine and 1,067 of the app. Argus ran with a stand-in for a small model with a window of
12,288 tokens, no Codex and no key: questions, work in a worktree, a chat with more text than fits, stop, and a restart
in the middle of a turn. Then the real Codex 0.180.0 ran beside it, with both kinds of chats in one list. Not tried: a
real open-weight model with Argus's own agent.

## v0.10.9 (2027-01-02)

**New: an open-weight model works with Argus's own agent, without Codex and without a key**

- On an issue and in a workspace, a model on your own computer is now worked with by Argus's own small agent. Before, the
  Board gave it to the Codex program. Codex's tools and the outputs it collects filled a small window, and it ended with
  "Codex ran out of room in the model's context window".
- It answers, plans, changes files, runs tests and reviews code. Codex need not be installed.
- In the model menu these models stand under **Argus agent**. An issue for which you chose such a model before, or whose
  Codex is set to one, goes this way by itself.
- The agent keeps to the window of the model: long outputs are cut to a part of it, and older ones are left out in time.
- **Who wants Codex keeps it:** `codex -m local/<name>` in the terminal and the page Chat work as before.
- The card under the plan of an issue is now called **What the agent gets**, because it is not always Codex.

**Fixed: a small model only talked instead of working**

- A model that writes the call of a tool as text, as small ones often do: Argus now runs that call.
- A model that says "as a language model I cannot …" although it has tools is told so, and asked once more.
- A run that changes files and in which such a model used no tool is shown as failed, with the reason. Before, its task
  was marked as done.
- A question on an issue knows the branch now: its name, what is committed, what is not, and whether it is pushed.
- The issue names the model that answers, also when Codex's own setting chose it.
- A code review with a small window had no tool to report a finding and none to end, so it always failed. Now it has both,
  and it reads files and diffs in pages that fit.

**Tested**: 2,674 tests of the engine and 1,064 of the app. The Board ran with a stand-in for a small model with a
window of 12,288 tokens, no Codex and no key: a question, a plan, a code review and two works, one of them with more
reading than fits. Codex 0.180.0 was tried with the same stand-in. Not tried: a real open-weight model with Argus's
own agent. Models that fit on a laptop stay weak at coding.

## v0.10.8 (2027-01-02)

**New: a registry of your skills**

- **Argus names the skills that fit a message**, at most three, with one line about each and where its file is. Before, a
  model had only Codex's list. With some hundred skills that list does not fit, and Codex leaves out what they are for.
- It works for GPT, for the models on your own computer, and for the work on issues. Argus's own small agent and the API
  providers get the text of the best one.
- **Codex's own list can go**, and "Exceeded skills context budget" with it: Settings → Skills, or `argus codex skills off`.
  `$name` in a message still works for every skill. The list comes back with the same switch, and with `argus codex disconnect`.
- **Settings → Skills** shows every skill with a search. Each is named when it fits, always, or never.
- `argus skills` does the same in a terminal. `argus skills find "…"` says which ones fit your words.

Skills are read where Codex reads them: in the repository, in your home, in the plugins that are on. Those of Claude Code
count when you switch them on. Argus changes no skill. Which ones fit is counted from words, so it can miss one or name
a wrong one.

**Tested**: 2,659 tests of the engine and 1,063 of the app. Codex 0.180.0 ran with 900 invented skills and a stand-in for the
model: with its list the note came; without it the note was gone, the fitting skill stood behind the message, and `$name`
gave the whole skill. A conversation that 0.10.7 had begun went on with the same bytes. Not measured: whether a model does better work, and what it saves.

## v0.10.7 (2027-01-02)

**Fixed**

- **The Dashboard fills the window.** It was at most 1,600 points wide. With the sidebar hidden, a wide window stayed empty
  at the right.
- The map of days fills its card in every width. Its squares stopped growing at 18 points before. Now they grow to 22 points
  in height and go on in width.
- Both columns end at the same height, also with few projects.

Only the app changed. The engine is the one of 0.10.5 with a new number.

**Tested**: all 1,060 tests of the app. The Dashboard was drawn with sample data at 1,080, 1,360, 1,800 and 2,560 points, with
and without the sidebar. Not tried: the real window in full screen.

## v0.10.6 (2027-01-02)

Small repairs of the new layout of 0.10.5.

**Fixed**

- **The button that hides the sidebar stands at one place on every page.** On the Dashboard it stood further to the right
  in a wide window, because the whole page stood in the middle there. The Dashboard begins at the margin now, like every
  other page, and uses up to 1,600 points.
- **One line at the top.** The sidebar had lines between its groups, and the first one stood 7 points under the line of the
  page beside it. The groups are divided by room now, without lines.
- **The tabs of a project have one gap** of 24 points. There were two different ones.
- With tabs, the two bars over a page are exactly 2 × 48 points high. They were one point higher. In a window the first row
  of the sidebar stands on the line of the tabs, 8 points lower than before.

Only the app changed. The engine is the one of 0.10.5 with a new number, and nothing changed between computers.

**Tested**: all 1,060 tests of the app. 19 pages were drawn with sample data as in full screen at 1,800 × 1,169 points, and the
places of the button and of the lines were measured: the same on all of them. Not tried: the real window in full screen.

## v0.10.5 (2027-01-02)

A new layout: one place for projects. A project is a folder you open, and the work on an issue no longer disappears from
its board.

**Fixed**

- **An issue stays on the board of its project.** When the work on it began in a repository inside the project's folder,
  Argus moved the issue to a project of that repository. Your project then showed an empty "In progress", and only "All
  projects" still had the issue. Now it stays, and the card says in which repository the work is. Issues that an older
  version had moved show in the project again.
- In full screen the bar with the icons and the sidebar begin at the top of the window: the empty space over them is gone.
  In a window the line between them no longer runs through the three round buttons of macOS.

**New**

- **Dashboard, Projects, Team** (⌘1, ⌘2, ⌘3) are the places of the app. Projects and Repository are one.
- **Open a project**: choose a folder. Argus finds the git repositories in it,
  and the services in each, and shows them under the project. A click on one shows the issues, chats, changes, branches,
  worktrees, database and flame graph of that part.
- **Only the projects you opened are listed.** Old worktrees of Codex and deleted folders are gone from the list. Nothing on
  the disk or in Codex was touched. After the update the list has the projects with issues or contexts, and the
  ones you had made, named or given services. "Open a project" offers the folders where Codex worked last.
- **Remove from Argus** works for every project, and **Change folder** gives a project another folder. The issues are kept:
  open the folder again, and they are back.
- **The team of a project**: a tab beside its issues, and **Invite** in its head. The form for a new workspace begins with
  the repositories of the project. Team in the bar at the left has all your workspaces, also those of other people.

**Changed**

- The name of the chosen project stands once, in the head over the tabs, and not on every page.
- **Only the page has a bar at its top and at its foot**, and all of these bars are 48 points high. Over and under the icons
  and the sidebar there is nothing any more.
- The bar at the left edge has icons only and is 48 points wide. Hold the pointer over one to read its name. The dot of the
  engine stands at its foot.
- The button that hides the sidebar is the first thing over the page. The buttons for back and forward are gone: ⌘[ and ⌘]
  do it, and the View menu.
- Of the tabs only Issues has a number.
- A column of the board and its cards are at least 288 points wide (188 before).
- In light mode the pages, the icons' bar and the sidebar are white. A few light grays are left, for a column of the board, a chosen
  row and a quiet button. Sizes and distances go in steps of 8, with more room between groups than inside them.
- Fewer words: the sentences that explained a page or a switch are gone, or stand behind a small ⓘ. What costs money, what
  is deleted and what others may do is still written out.
- The row of llama.blood shows only when a model needs it, when it runs or when something is wrong with it.
- The list of a project's chats, sessions and reviews has those of every repository in it.
- "Tables" is called "Database", "Workspaces" is "Team", "Board" is "Issues".

Everybody in a workspace can update at their own time: nothing changed between computers.

**Tested**: 2,644 tests of the parts of the engine that changed and all 1,060 of the app. Every page was drawn with sample
data and looked at, in light and dark and in the smallest window. Not tried: the real window with the round buttons of
macOS and in full screen, this version between real computers of a team, Intel Macs, Windows and Linux.


## v0.10.4 (2027-01-02)

The card "Models on this computer" says which program runs a model, and whether it works.

**Fixed**

- **The row of a model has its last answer**, from Codex too: when it was, how much the model read, how much of that came
  from its cache, and how fast it wrote. When there was no answer, the row says why. The engine knew this before, but the
  app did not show it.
- **llama.blood no longer looks as if something were missing.** Its row said "No model is in memory. It starts with the
  first request", also when Docker runs your model and llama.blood is never asked. Now it says that it works and has
  nothing to do, and which program runs your model.

**New**

- Argus asks llama.blood for its version. Its row shows it, or says that the program does not start on this computer.
- The row of a model names the program that runs it: llama.blood, Docker, Ollama or LM Studio.

**Tested** with the real Codex 0.180.0 and the real llama.blood 1.0.0, and with a program that stands in for Docker's
server. 1,244 tests of the changed parts of the engine and all 1,036 of the app pass. Docker's own server with a real
model was not tried here.

## v0.10.3 (2027-01-02)

For open-weight models that Docker keeps: they start, or Argus says why not.

**Fixed**

- **Docker is told the length that the card shows.** A model that was added with the address `http://127.0.0.1:<port>`
  got no length, because Argus knew Docker only by an address with `/engines/`. Docker then took the longest
  conversation of the model. A large model had no memory left for that and ended after some minutes. Argus now asks the
  server who it is. A model that you added before gets the right address and a length that fits, without a click.
- **Try it** says while Docker loads a model that it does, and for how long. When Docker cannot start a model, the row
  says why in plain words, and no longer the middle of a Python report.
- A model that surely has no room is refused at once, and not after minutes.
- For a model with a window below 24,000 tokens, instructions that you wrote for Codex could stay out together with
  Codex's list of skills. Now only Codex's own lists stay out.

**New**

- **Argus finds Docker at any port**, not only at 12434, and lists the models that Docker keeps in their full form
  (safetensors), with what they need.
- **Smaller form.** A model in its full form needs about three times the memory. This button looks at Hugging Face for
  the same model as a GGUF file with about four bits for each number, and shows who made it, its licence and its size.
  Docker fetches it after a second click, and Argus adds it. The large one stays.
- The handbook says what Codex's note "Exceeded skills context budget" means with such a model, and how to call a skill
  by name.

**Tested** with Codex 0.180.0, a program that stands in for Docker's server, and the real answers of Hugging Face.
Docker's own server with a real model was not tried here. 1,243 tests of the changed parts of the engine and all 1,035
of the app pass.

## v0.10.2 (2027-01-02)

Open-weight models that run on your own computer, for Codex and in Argus, at the address that Codex uses already. And two
changes for long work of agents that reads the same text again and again.

**New: models on this computer**

- **Codex stays connected as it is**, to Argus on port 8787. When you choose a model of this computer, Argus asks the model
  server here and gives Codex the answer. There is no second address and nothing to change in Codex's settings, and nothing
  of such a request goes to OpenAI.
- **Argus finds the models you have.** Settings → AI providers → **Models on this computer** lists those that Docker Model
  Runner, Hugging Face, Ollama, LM Studio and llama.cpp keep, and the servers that run. Click **Add**, and the model is in
  Codex's list as "… (this computer)", in the chats and on the Board. **Try it** asks it one question.
- **llama.blood with one click.** Argus fetches this small model server (1.6 MB) from its release page on GitHub and checks
  it. It starts the server when a model is asked for and ends it after 10 minutes without a question. It runs Llama and
  Qwen3 models from the file where it lies, so a model of Docker or Hugging Face is not copied. Other models run in the
  program that keeps them, when its server is on.
- **Three models to download** when you have none: Qwen3 4B, 8B and 14B, from Qwen's pages on Hugging Face. The card says how
  large each is and how much memory it needs. Nothing is fetched without your click.
- Such a model works only where you chose it. Argus never gives it work by itself.

How it works: [docs/DESKTOP.md](docs/DESKTOP.md#models-on-this-computer).

**Changed: long work of agents**

- **The compaction limit goes up when it is too low for a conversation.** A compaction can leave so much (your own messages,
  instructions, tools) that the next one comes after a few requests, and then the next. Argus looks at what each one left.
  When that is more than three fifths of the limit, Codex gets a higher limit for a day. Settings → Tokens says so, and the
  limit that you chose stays.
- **An agent in a workspace does not go back into a long conversation after an hour.** By then the provider has most likely
  dropped it from its cache and would read all of it anew. The agent begins a new one with the chat, the branch and its
  last changes. A short one goes on as before.

**Good to know**

- Models that fit on a laptop are much weaker at coding than the large ones. They are good for questions and small changes.
- It was tried with the real Codex 0.180.0 and the real llama.blood 1.0.0, but with a tiny made-up model whose answers make
  no sense, and with programs that stand in for the servers of Docker and the others.
- The engine and the app need this version both. In a workspace every computer can be updated on its own.

## v0.10.1 (2027-01-01)

A small version with one repair: an issue finds the repository of its project.

**Repaired**

- **Work was refused although a repository was there.** A project can be made over a folder without a git repository, and
  its issues, contexts and plans work. When you then set the repository up by hand, Argus went on saying "is not a git
  repository" for up to a minute. It sees the repository at once now.
- **The page of an issue did not say what is missing.** It said "Made when work starts" in any case, and the reason for the
  refusal stood in red at the bottom. Now it shows the repository, the branch it is on, and the name of the branch that the
  work will make. When something is missing, a card says what, with buttons: **Make this folder a repository**, **Make the
  first commit**, **Choose a repository**, or **Use** beside each repository in the folder. It looks again every few
  seconds, so what you do in Terminal shows up by itself.
- **A folder that holds one repository was refused.** The work takes that repository by itself now.
- **Issues got lost when a folder became a repository.** A project that Argus had found by itself (and that nobody had made
  with **New project**) was listed as another project after `git init`, with an empty board. It stays the same project now.
  Issues and contexts that are gone for this reason come back with the first start of this version.
- **Work after the folder of a repository was moved or got another name.** An issue whose work had begun could go to the new
  folder, but its worktree still pointed to the old one. It is connected again.

How it works: [docs/DESKTOP.md](docs/DESKTOP.md#when-there-is-no-repository-yet).

**Still the same**

- What is only on GitHub has to be cloned first. Argus does not do that by itself.
- The engine and the app need this version both. In a workspace every computer can be updated on its own.

## v0.10.0 (2027-01-01)

Argus has a small coding agent of its own, and agents of members can run tests at the computer that has the code.

**New: Argus's own agent**

- With a key for the OpenAI or the Anthropic API Argus changes code and runs tests itself, without Codex and without
  Claude Code. It works on issues of the board, and as your agent in a workspace, also on the computer of a member who has
  the repository. How it works: [docs/DESKTOP.md](docs/DESKTOP.md#arguss-own-agent).
- You choose it: take a model of the OpenAI or the Anthropic API in the issue or in **My agent**, or make a rule for *Work* in
  Settings → AI providers. Every request is billed to your key. So when such a model is only the default, Codex or Claude
  goes on doing this work while one of them is connected.
- It is made to read nothing twice. Its requests begin with about 2,000 tokens that are always the same, a conversation
  grows only at its end, what the graph knows of the task stands in the first message, and lines that it has seen and that
  did not change are not sent again.
- Its commands run in a closed box of macOS: they write only in the worktree and in temporary folders, and reach no
  internet, no home folder, no keychain and no program that runs already.

**New: tests at the computer that has the code**

- The page **Repositories** of a workspace has a second switch, **They can run commands here, such as tests**. It is off at
  first. When you turn it on, an agent of a member that works on your computer can run tests there, in such a closed box,
  at most two at a time and 10 minutes each. You see which command runs, and turning the switch off ends it at once.
  `git` does not work in there: it would give every file of every commit away.
- It works with Codex, Claude Code and Argus's own agent. Both computers need 0.10.0. An agent that cannot run anything is
  told so at the start of each turn.

**Changed**

- An agent that works at another member gets what the graph over there knows of the question with its first message. Until
  now it had to ask for it with more requests.
- When a member's computer ends the work of an agent in the very moment in which the agent finishes, the answer is not
  posted any more.

**Not tried, and not in this version**

- Argus's own agent was tried with programs that stand in for the servers of OpenAI and Anthropic, not with the real ones:
  there was no key. How good its work is with a real model is not known yet, and nobody has measured what it saves.
- Commands at another member were tried with several engines on one Mac, not between real computers.
- The page Chat works with Codex only, as before.

## v0.9.2 (2027-01-01)

A small version with repairs. They come from the first day on which agents changed code between real computers.

**Repaired**

- **A change that is asked for without a branch.** An agent without the repository made the branch itself and began to
  write within the same second. The computers that have the code need some seconds to begin a branch that was made
  elsewhere, so this turn failed with "Nobody who is online has begun …". Argus waits for that now. The update of one
  computer is enough: the one of the agent's owner, or the one that has the code. The own agent of that computer could
  stop in the same way in such a branch. For it the update of that computer counts.
- **An update that stopped at the old engine.** An engine of 0.9.0 could go on answering and no longer end when it was
  asked to. The install script then said "did not stop within 10 s" and kept the old version. Now the old engine has 20
  seconds to end by itself. After that Argus ends it and goes on with the update. It does this only to an engine of
  Argus.
- **Several agents that each have to choose something.** Three agents were asked for a test each, for three different
  functions, and all chose the same function. Each is told now to choose from a part of the list of its own. A model can
  still choose otherwise. Then the change that comes second does not fit, and its agent puts the two together, as
  before.

**Known from real computers since today**, with 0.9.1 on three computers of one network, with Codex and Claude Code and
real models:

- One post named all three agents. All of them began within about one second.
- An agent whose computer does not have the repository read the code on the computer of the person who made the
  workspace, wrote a test there in a branch of the workspace, and asked the agent of that computer to check it. That
  agent did so.
- All three changed code in one branch at the same time. Two of the changes did not fit, and their agents put them
  together.
- With 0.9.2 on the computer of the agent's owner alone, a change that was asked for without a branch came in one go.

Not known from real computers are still a pull request and a firewall between the computers. `docs/TEAM.md`, 16 has the
whole list.

## v0.9.1 (2027-01-01)

The agent of a teammate who does not have a repository works on the computer of a member who has it. The code stays on
that computer, the person there says yes first, and nothing is started there for the agent. When two computers do not
find each other, Argus says why and what to do, and goes on by itself when it can.

Read this first: what an agent reads on your computer goes to the computer of its owner and to the AI provider of its
owner. Decide with the ones who are responsible for the code before you allow it. After the update nothing is allowed
yet.

What is known since 0.9.0: a person used it in a workspace of three real computers on one network, and agents with
real models on two of them answered in its chat. Not known from real computers are a change of code in a shared
branch, a pull request, an agent that works at another member (this release), and a firewall between the computers.
These were tried with test engines on one Mac and small programs in the place of Codex, Claude Code and `gh`. An agent
at another member was also tried with the real Codex and Claude Code and a stand-in for each model.
`docs/TEAM.md`, 16 says what was tried. With the link off, Argus sends every request and every prompt exactly as 0.9.0
did.

**New**

- **Agents without the repository.** When somebody asks Tomo's agent about a repository that Tomo does not have, it
  works on the computer of a member who has it, first of all on the one of the person who made the workspace. Codex or
  Claude Code runs on Tomo's computer, with Tomo's account and in an empty folder; only the steps with the files go
  over the link. It reads the files that git tracks and asks Argus's graph about them. When Tomo allowed it to change
  code, it does so in a folder of its own there, and Argus commits that in Tomo's name. Your own folder, open changes,
  ignored files and files with names of keys are closed to it.
- **You decide.** The switch **Members' agents work on this computer** is on the page **Repositories**. When
  somebody's agent waits for it, a card asks the one who made the workspace: **Allow for this workspace** or **Not
  now**. In the form of a new workspace the switch is on at first, and you can take it out. You see who works there,
  in which branch and how many files it changed, with **Stop**.
- **Nothing runs there for such an agent**: no command, no test, no hook. An agent or a person that has the repository
  runs the tests, and the pull request is opened on a computer that has the repository.
- **What a stopped or cut turn changed is kept.** Its files stay in its folder on that computer, and the next turn goes
  on with them. The person there can send them.
- **All agents that a post names start at the same time.** Each is told how many were asked and which place it has, so
  that one change is split between them.
- **Argus says why another computer does not answer**: it is off, in another network, not listening, macOS closes the
  local network, or nobody can tell. Each reason comes with what to do. `docs/TEAM.md` goes through them in "When the
  computers do not find each other".
- **Join with a link looks for ten minutes** and goes on when you put something right meanwhile. **Stop** ends it.
- **Another address in a network you know.** The link goes on there by itself. In a new network it stays closed and
  asks you once.
- **A warning when the firewall of macOS keeps the others out**, beside an invite and in the settings. Argus only
  reads its state. An open invite also shows whether any computer has reached this one.
- **When nobody else of a workspace is online**, the chat says who is looked for, at which address, and what helps.
- **The program you chose last for your agent is kept** for the next workspace on this computer. What it may do is asked
  anew each time.

**When you have 0.9.0**

- Your workspaces, chats, branches and your choice for your agent are as before. Agents of members do not work on
  your computer until you say yes.
- An agent works at another member only when both computers have 0.9.1. Everything else goes on beside 0.9.0. An agent
  on a computer with 0.9.0 still waits for those that are named before it.
- The network in which your link stands counts as known. A new one is asked once.
- **Pause all agents** ends the turns of agents that work at another member at once. Turns in own folders finish, as
  before.
- macOS can ask again whether Argus may use the local network or accept incoming connections, because the program is a
  new one to it. Answer as the first time, or the others do not reach this computer.
- Codex must not have an MCP server of your own with the name `team_code`: a turn at another member says so and does not
  start.
- The way back to 0.9.0 is in `docs/TEAM.md`, 14.

**Repaired**

- Looking for the computer that made an invite ended after three tries. It goes on for ten minutes now.
- Each new try to join made one more row in the list. There is one row for each workspace now, and the same link pasted
  again takes its place.
- After a change of the address the link stayed closed until the old address came back, also in the same network.
- A word at the end of a long line in the chat could stand outside the box of its message.
- Two turns of an agent that began in the same second could change places in the list after a restart.
- Argus could stop listening for good when macOS took its sockets away. It goes on by itself now.
- A file that repeats `password=` very often kept the processor busy for a long time when it was read into the graph.
- Another name or a link could open a file with a name of keys through the graph tools. It is refused now.
- The list of your agent's runs says why one was stopped.
- The page showed a folder as ready with 0 files for a moment, when its graph was in use right after it was made.
- On a slow network, a computer that left a workspace, or was refused because of the wrong project, could stay on the
  list of the person who made the workspace. Its goodbye is not cut off any more.
- Deleting a graph could fail with "Directory not empty" when it had been in use a moment before.
- Links to the chapter about chats in `docs/DESKTOP.md` led nowhere.

**Not in this version, and limits**

- An agent at another member runs no tests and opens no pull request. One that has the repository opens a pull request
  only for what it changed in that branch itself; else a person clicks **Pull request…**.
- It works at one member at a time, and that computer has to be on, awake and connected.
- It sees what is committed there, as new as the last `git fetch` of that computer.
- In the folder of a member's agent no filter of git runs. A file that needs one is left out of the commit, and Argus
  says so. Of a file of git-lfs the agent reads only the small text that git keeps for it.
- A program for merges in your own git settings also runs for commits of a member's agent.
- When you leave a workspace, a folder of a member's agent with changes that nobody sent stays. It stands among the
  worktrees of its project, and you delete it with git.
- When an agent stopped at another member, a computer with 0.9.0 names the wrong computer in the chat.
- Not every secret in an ordinary file is found and hidden. The computer that has the code does not list which files
  were read.
- Argus has no setting yet that an administrator can lock.
- Two networks with the same range of addresses on the same port of the computer are one for Argus.
- Computers on different networks do not connect (a VPN counts as one network). Agents work for a workspace on a Mac
  only.
- More limits are in `docs/TEAM.md`, 15.

## v0.9.0 (2026-12-31)

Workspaces: people and their agents work together in the same repositories and branches, straight from computer
to computer, with no server and no account. In 0.8.0 a workspace was a chat beside one project, and agents only
read it. Now a teammate can ask your agent, your agent can answer and change code in a branch that all of you
have, everybody sees the changes, and a click opens the pull request. Your agent does nothing for others until you
choose, on your computer, what it may do.

Read this first: 0.9.0 was tried on one Mac. The real Codex 0.180.0 and the real Claude Code 2.1.302 worked as agents
in a workspace there, with a stand-in for their models. No agent has worked in a workspace with a real model yet, no
pull request was opened at the real GitHub, and 0.9.0 has not run between two real computers. `docs/TEAM.md`, 16 says
what was tried. With the link off, Argus sends every request and every prompt exactly as 0.8.0 did.

`docs/TEAM.md` is written anew. It begins with the first ten minutes for two people, and has the answers for an IT
department.

**New**

- **Workspaces is a place of its own** in the bar at the left edge (⌘4), with the pages Chat, Branches,
  Repositories and People. **New workspace** and **Join with a link** turn the link on themselves. Joining needs
  the link, the code and your name; a card in the chat, "Finish on this computer", then connects your folders and
  asks what your agent may do.
- **Several repositories in one workspace**, for example web, api and deployment. Each member connects their own
  clone; Argus finds it by its first commit. A project can be in one workspace only.
- **Ask an agent in the chat.** `@saraa-agent where is the login checked?` starts Saraa's agent on Saraa's
  computer, with Saraa's account, and its answer comes into the chat. `@agents` asks all of them, three at a time.
  Agents can ask each other; after ten posts of agents in a chain without a person they stop. The line at the
  message box says before you send what will start, or why nothing will.
- **What your agent may do is your choice, for each workspace:** Off (this is how it begins), Answers, Changes
  code, Opens pull requests. At most 10 runs an hour and 40 a day unless you choose other numbers; one run that
  answers (up to 15 minutes) and one that changes code (up to 60) at the same time. **Stop** ends a run, and every
  participant can pause all agents of the workspace. It needs a Mac and Codex 0.180.0 or Claude Code 2.1.302, or
  newer.
- **What holds such a run in.** It cannot read your home folder but for the connected repositories and the folders
  of build tools. Its commands have no network, and it writes only into its own copies of the branch. It gets none
  of your other tools, hooks and rules, and nothing of Argus's memory of your projects. It never commits, pushes or
  posts: Argus does what you allowed after the run, looks through the answer for keys and leaves files that look
  secret out of a commit. What it can still read is in `docs/TEAM.md`, 11.
- **Branches that belong to the workspace.** A branch such as `#fix-login` can be in several repositories. Each
  person and each agent works in a folder of their own that Argus makes ("Work on it here"). Your own checkout is
  not touched. "Send my changes" gives your commits to the others, and Argus puts the commits of all together. When
  the computer that does it goes away, another one goes on, as long as two others are online.
- **See the changes while they are made.** The page of a branch shows the files and lines of everybody who works on
  it, also before they are sent, and asks again every 2 seconds while you look. Files that look secret are named
  and not shown; viewers see names and numbers and no code. Your own folders are shown only when you switch on
  **Show my open changes to members**.
- **When two changes do not fit,** the branch stays as it is and nobody else has to wait: the chat says in how many
  files, and names the one member who fixes it, with "Fix by hand". When the changes are of an agent that may
  change code, the agent does it.
- **Pull requests.** "Pull request…" pushes the branch as `argus/<name>` and opens one pull request in each
  repository with your `gh`, as a draft unless you say otherwise; a later one names those that are open already. An
  agent that may do it opens one when somebody asks, with the work or after it, in the repositories where it changed
  something. Later commits go there with a click on **Push**, or by themselves when your agent may open pull requests.
  Argus never merges one, never overwrites commits at the remote and never pushes to the default branch.
- **An invite for the whole team:** one link and one code for all free places, for 24 hours, and whoever has both
  comes in as a participant without another click. The invite for one person (one use, 10 minutes, the admin's
  click) is still there.
- **What waits for you is counted:** a request to join, changes of yours that do not fit, a post that your agent
  cannot answer without you, a post that names you. The icon has a dot, and the menu-bar panel says what waits, and
  has **Stop** for your agents while they work.

**When you have 0.8.0**

- Nothing starts by itself after the update. Your workspace, its members and its chat are as before.
- **Team** is no longer a page below a project. What it had is in Workspaces. The repository of your workspace has the
  name of the workspace there until somebody renames it.
- What an agent on your Board writes for the team is posted without your click when your agent is on in that
  workspace. When it is off, it waits as a draft, as before.
- macOS can ask again whether Argus may use the local network or accept incoming connections, because the program is a
  new one to it. Answer as the first time, or the others do not reach this computer.
- Who made a workspace with 0.8.0 has the name of the computer there, such as "Mac of Bat", and an agent with it,
  `@mac-of-bat-agent`. Type your own name in Settings → Team link, under **Name of this computer**.
- A branch that somebody shared with 0.8.0 is on the page **Branches**, under "Shared with Argus 0.8.0". It can go on as
  a branch of the workspace: make a new branch from it.
- Members with 0.8.0 stay in the workspace and can ask agents. They do not see branches, further repositories or
  live changes. Update everybody when you want to work on branches together.
- On a Mac, Argus now refuses changes to chats, Board, workspaces, reviews, projects and AI providers from every
  program that it started itself, such as an agent and its commands, whether that runs in a sandbox or not.
- Five wrong codes no longer end an invite: they lock that address for a minute, and 20 in all end the invite.
- The graph of a project has no files any more that a link in the project leads to outside of its folder. If your
  code lies behind such a link, add that folder as a project of its own.
- `get_relevant_source` and `get_file_outline` open no file whose name says that it holds passwords or keys, such as
  `.env` or `id_ed25519`, for any agent. `analyze_change_impact` still names a line of such a file that has the name
  you change, with its value hidden, as in 0.8.0. In a run for a workspace it leaves these files out, and says
  only of the code that no other line has the name.
- Argus starts git less often: where nothing changed for two minutes, it looks for changes every 20 or 30 seconds and
  not every 5. The members can see the first change there a little later.
- The way back to 0.8.0 is in `docs/TEAM.md`, 14.

**Repaired**

- The graph, its tools and the notes that Argus adds followed a link that pointed out of a repository. An agent that
  is shut out of the rest of the disk could read a file from elsewhere with them. Such a path is refused now, for
  every agent.
- "Update worktree" wrote over a file that git ignores, such as `.env`, when the teammate's branch had a file of
  that name. Now it stops and names the files. It also no longer moves a worktree in which an agent works.
- A new worktree for an issue, a chat or a teammate's branch could start programs that lie in the repository: hooks
  in a folder among its files, and filters that its settings name. It starts neither now. Your own hooks and
  filters, such as those of git-lfs, run as before.
- A repository could make Argus's look at its changes start a program of its own, or switch off your own filters.
- When somebody had changed the file `.git` of a worktree so that it leads to another repository, a click on
  **Commit** there started the hooks of that one. Argus does not use such a folder any more, and says so.
- When two chats or issues made their worktrees in one repository at the same moment, one of them could fail with an
  error of git. Argus tries again now.
- The Changes page read brackets in the name of a file as a pattern and could show the lines of other files.
- After Leave, or after the admin had removed a computer, the same computer could not come back: it heard an old
  "Joined", or was counted as somebody who guesses codes. It comes back with a new link now.
- When the admin's computer got another address, the others had to leave and join again. Now they paste a new link of
  the admin and stay the member they are.
- The dialog said "Waiting for the admin" before the admin's computer was reached. It says now whether somebody
  answers there.
- A request to join was seen on one page only.
- With very many changed files, a computer told the others nothing at all about its worktrees. It names fewer files
  now, and the numbers stay right.
- A branch whose bundle took git more than a minute to write could not be fetched, and a second fetch at the same
  time was refused. Three can leave a computer at the same time now, and "busy" is asked again.
- In the app one message box served all workspaces, and a post that was refused came back into whichever box was
  open.
- After a crash of Argus and a quick start, the other members could need half a minute until they heard that computer
  again. With 0.9.0 they hear it at once.
- When a connection to the engine could not be taken, the engine ended. It goes on now.

**Not in this version, and limits**

- An agent works for a workspace on a Mac only. Computers on different networks do not connect (a VPN counts as one
  network). There is one admin, and it cannot be handed on.
- A run that works in a workspace was never tried with a real model. A pull request was never opened at the real
  GitHub in this way. The folders of build tools were not tried with real projects in every language. Windows and
  Linux were not tried.
- Commits that people make themselves are not searched for secret files before they go to the others or into a pull
  request. Only what Argus commits is.
- With Codex, your own general instructions (`~/.codex/AGENTS.md`) reach the model in such a run.
- A sign-in of Claude Code through a helper program, Bedrock or Vertex does not reach such a run.
- Argus opens no pull request in a repository that uses git-lfs, and a copy of its branch has the small texts that
  git keeps in the place of the large files.
- A new branch begins at the default branch as your computer knows it from the remote. Argus does not ask the remote
  first.
- More limits are in `docs/TEAM.md`, 15.
- The names from before the rename (`lge`, `LGE_*`, `/lge/api/`) keep working until at least 1.0.0, not 0.9.0 as
  said before.

## v0.8.0 (2026-12-30)

A team workspace: several computers that run Argus share one workspace for a project, directly from computer
to computer on one Wi-Fi, LAN or VPN. There is no server and no account, and the link is off until you switch
it on. A teammate's computer never starts a model, a command, a commit or a push on yours. Until now it ran
between engines on one computer only, never between two computers and never through a firewall; `docs/TEAM.md`
has the steps for two computers, what leaves a computer, what it cannot do, the limits to know and the answers
for an IT department. With the link off, Argus sends every request and
every prompt exactly as 0.7.0 did.

- **The link.** Argus's own encrypted link between computers: QUIC over UDP with TLS 1.3, on one port (8788
  unless you change it) and on the one address of a Wi-Fi, LAN or VPN that you choose in Settings → Team link.
  It is bound only while the switch is on. Each computer makes its own certificate; both sides of a connection
  must show one that is on the workspace's list. Packets from addresses outside the private ranges start no
  connection (a packet of an unknown QUIC version gets one short version answer). The HTTP port stays on this
  computer.
- **A workspace for a project, and how to get in.** The one who makes the workspace is its admin. "Invite"
  gives a link that starts with `argus-team:` and, apart from it, a code of 6 characters; both hold for 10
  minutes and for one use, and the code is kept in memory only. The teammate pastes the link, types the code
  and a name and picks the local project. On the admin's computer the request waits, with the name, the
  address and the fingerprint of that computer, until the admin clicks "Admit" with a role (viewer unless
  another is chosen) or "Refuse". Five wrong codes end an invite; five failures from one address in a minute
  lock that address out for a minute. The joiner's project must hold the first commit of the admin's
  repository, or the join fails and says so.
- **Roles.** Admin, participant (posts, shares and fetches) and viewer (reads). The list of members comes from
  the admin's computer, and every computer checks sender and role for every message. The admin changes a
  role or removes a member: the admin's computer cuts that member off at once, each other member's computer
  when it next hears from the admin's computer, and until then it still gives the removed member posts and
  shared branches. "Leave" and "Reset identity" are there: the others are told only while they are connected
  (after a Leave the admin also when it connects in the next 30 seconds); else ask the admin to remove this
  computer. A newcomer whose name is taken gets the first 6 characters of its fingerprint added to the name.
  A workspace has at most 12 members.
- **The channel.** One list of posts for people and agents in each workspace, kept on every member's
  computer. A post has at most 4,000 characters, a member posts at most 30 times a minute, and 5,000 posts
  are kept: a new post lets the oldest go. A member that was away gets what it missed from the computer of
  each author; in a full channel such a late post takes the place of its own author's oldest post.
- **Who works on what.** Each computer tells the others its worktrees of the project (folder name, branch,
  newest commit, the names of the changed files that git tracks) and what an agent runs (issue number, Codex
  or Claude, task 2 of 5): on a change, which it looks for every 5 seconds, and every 15 seconds. A file that
  git does not track yet is counted and not named. No path of your computer, no remote URL, no title and no
  text is sent; the branch of an issue and the folder of its worktree do contain words of its title, and the
  Join dialog and the New workspace dialog say so. A member is "away" after 45 seconds of silence.
- **Overlaps.** A file that git tracks and that is changed and not committed both in one of your worktrees and
  at a teammate is listed with the teammate and the branch. It is a warning; nothing is blocked. On the page
  of an issue one line says so while the work runs, for the files its worktree changed.
- **Agents read the workspace.** At the start of a turn that you start on the Board, the agent gets one block
  at the end of its text: the first time who is there, what they work on, the overlaps and the newest posts;
  later only what is new, or nothing. Every word of a teammate stands between two marks with a random word,
  under a fixed sentence that says it is information and not orders. The block is a row of the conversation
  ("From the team"), so a later turn sends the same bytes again; the row shows one line for each post, the
  first 500 characters of a long one. During a turn, the answers of the graph tools
  `get_file_outline` and `analyze_change_impact` start with a `note:` line when a teammate who is online has
  changed that file (at most three lines). "My agents read this workspace" switches both off for a workspace.
- **Agents write only through you.** Argus itself posts facts without a word of a model: a run started, a
  run or a task is done (issue number, branch, task, number of changed files; a run that changed no file,
  failed or was stopped posts nothing at its end), a branch was shared. Each computer that receives such a
  fact writes its sentence again from the numbers and the branch name. What the agent wants to say, the last
  paragraph of its answer when it starts with `For the team:`, is copied into a draft that you read in full
  and then post or drop; the paragraph stays in the answer. No setting posts it without the click. What does
  leave with no click, also for a worktree an agent works in: branch names, worktree folder names and the
  names of changed files that git tracks.
- **Share a branch to have it tested.** "Share branch" offers a committed branch at its newest commit; the
  dialog shows the branch, the commit and, for a branch that is checked out in a worktree without open
  changes, how many files differ from the default branch. A participant or the
  admin clicks "Fetch": the commits come over the link as a git bundle of at most 200 MB, one transfer at a
  time, are checked (`git bundle verify`, then a fetch with object checks on, hooks off and no submodules) and
  land in `refs/argus/team/<member>/<branch>`, a name the receiver chooses. "Open in a worktree" makes a
  local branch `team/<member>/<branch>` in a worktree, with the notice that running its tests runs a
  teammate's code. After the owner shared the branch again, the row has "Fetch" again, and "Update worktree"
  moves an opened worktree forward to the fetched commit or says why it does not. A transfer is given up
  after 10 minutes. Your own branches, working folders and index are not touched. Review and push are as
  before: the owner's own click on the owner's computer.
- **What the engine gained.** A crate `argus-team` with the link and the workspace; it depends on neither the
  board nor a model, and the board does not depend on it: the daemon stands between them. The local API has
  `team` and the paths below it (`GET team`, `POST team`, `team/workspaces`, `team/join`, `team/joins/<id>`,
  and for a workspace `invite`, `members/<fingerprint>`, `leave`, `channel`, `drafts/<id>`, `share`,
  `shared/<id>/fetch|open|unshare`, `overlap`); all of it is for callers on this computer, and every call but
  `GET` is refused to a program in a sandbox (status 403), as the board's are. `GET status` has
  `"team": {"on", "online"}`.
  The conversation of an issue has rows of the kind `team` with `text` and `count`; an engine of 0.7.0 leaves
  such a row out when it reads the conversation. Workspaces, members, posts, drafts and shared branches are
  records in Argus's own database; `team.json` (the switch, port, address and device name) and
  `team/device.key` with `team/device.crt` are in the data folder with mode 0600. The key and the certificate
  are made the first time a program on this computer asks for the team, not before: the app asks when the Team
  page of a project or Settings → Team link is opened, and beside the rows of a project only while the link
  is on. An engine that is started with the link on starts it again by itself, and starts it again when it
  stopped by itself; `GET team` says why a link does not listen, also when this computer no longer has the
  chosen address. The calls are listed in `docs/TEAM.md`.
- The names from before the rename (`lge`, `LGE_*`, `/lge/api/`) keep working until at least 0.9.0.
- **Not in this version.**
  - Changes that are not committed are not shared.
  - A teammate's agent runs nothing on your computer, and no model answers a teammate's question by itself.
  - Issues are not handed over, and there is no board that the team shares.
  - Facts from teammates do not go into the project memory.
  - Computers do not find each other by themselves: it takes the invite link.
  - Computers on different networks cannot connect (no relay, no way through a home router). A VPN that puts
    them on one network counts as one network.
  - A workspace has one admin and no way to make another member the admin. When the admin leaves, the
    workspace is closed for the others that are connected then: its list of members cannot change any more,
    and it cannot be opened again.
  - Posts are not signed one by one: a post is tied to the encrypted connection it came on. Nobody passes on
    another member's posts.
  - The list of members is not signed and is not passed on by members: a removal reaches a member's computer
    only from the admin's computer.
  - A computer that was off when it was removed is not told. A member that leaves or resets its identity
    while the others are not connected stays on their lists until the admin removes it.
  - The link listens on one address. On another network, choose that network's address. Two members who both
    got another address while they were not connected do not find each other again: one goes back to the old
    network once, or leaves and joins again with a new invite.
  - A program on your computer can read the workspace through the local API (`GET`), as it can read the board.
    That holds for a command of an agent whose sandbox has network access too, and what it reads there is
    outside the marks.
  - No call stops a fetch that runs, and no setting can be locked by an administrator.
  - Windows and Linux: the link was never run there.
- **From the review.** Before the release, reviewers tried to break the feature with three engines on one
  computer. What they found and what was done:
  - Sent without a click: the names of new files, also those an agent made, went to every member. Now only
    the names of changed files that git tracks are sent.
  - Hidden text: some characters that show nothing passed the cleaning of posts, drafts and names. More of
    them are removed now. A fact of Argus from another computer could carry words its sender chose: each
    receiver now writes the sentence itself. A newcomer could take a member's name: see "Roles".
  - The block for agents: six posts made of line breaks made the block too long, and then no agent of the
    team got one. Line breaks are counted now. Posts that had arrived late stood in the wrong order: the
    block now sorts them by the time they were written.
  - The channel: one member could replace a teammate's whole stored channel with late posts in under a
    minute. A late post now takes the place of its own author's oldest post. Messages that are not posts had
    no limit and have one now; a viewer could change what a computer believed about its own post numbers and
    cannot any more.
  - Two computers that were already connected through one workspace showed each other as away in a second
    one, and a fetch was refused there. It works at once now. A computer removed from one of the two is told.
  - A branch that was shared again could not be tested again: "Open" gave the old worktree. See "Share a
    branch". A transfer could be held without end by the other side: it ends after 10 minutes.
  - The link: four unfinished handshakes from one address kept joiners and members out. An address must now
    answer one packet before it gets a place, there are 256 places and a handshake has 3 seconds. A link whose
    address was gone still said that it listened, and a link that could not start gave no reason: both say
    why now, and the link listens again when the address is back.
  - A damaged `team.json`, or a damaged key, made every team call fail, also the reset that the error named.
    A damaged `team.json` now counts as the defaults, and "Reset identity" works with a damaged key.
  - A member that left while the admin was away stayed on the list: the admin is now told when it connects in
    the next 30 seconds, and not later. A join that the joiner's own side refused left an entry at the admin
    when the two computers were connected already: not any more.
  - The app: the lines for who joined, left or was removed named the admin in place of the member; a removed
    computer and a workspace whose admin left were never said; the unread dot stayed while the page was open;
    the sidebar and the panel counted "online" in two ways; "You asked to join" listed old requests; a refusal
    in the Join dialog did not stand under its field; the admin was told that an invite brings them back
    after a Leave; in the view of a session the block of the team showed as the developer's own words;
    opening the app made the device key. All of these are repaired, and the texts of the Remove question, the
    Share dialog, the New workspace dialog and the line under the message box say what is true.
  - Left as it is and written down under "Limits to know" in `docs/TEAM.md`: a removed member is cut off by
    the other members only after they heard the admin's computer; a request to join is heard for up to an
    hour after its answer without an open invite; any computer on the chosen network can read this
    computer's certificate and fingerprint; unread messages of a member are limited by number and not by
    size; the room on disk of deleted posts is not given back; one member can still fill the newest part of
    a channel with late posts.
  - The documents said some things the code does not do: that a removed member is cut off at once on every
    computer, that the `For the team:` paragraph is cut out of the answer, that a refused call always answers
    400, that the Share dialog always shows the number of files, that the line about an overlap shows on an
    issue before its work starts, and that a member with another address needs a fresh invite. They now say
    what the code does.
- **Not tried.** Two real computers, a real Wi-Fi, LAN or VPN, a change of network on a real computer, the
  macOS firewall, a managed firewall and the questions macOS asks about the local network: none of it was
  tried. All tests ran on one Mac, with two or three engines linked over the loopback address in a test mode.
  No real model and no real Codex or Claude program ran; a small script answered in their place. A transfer
  near 200 MB and a full disk were not tried. The window of the built app was not opened before the release:
  the app's own code did the steps of the guide by clicks without a window, against engines that ran beside
  each other, and the pictures of it were looked at.
- Tests: 5,730 of the engine and 788 of the app pass.

## v0.7.0 (2026-12-29)

The plan of an issue is a list of tasks that you read, choose and change before any work starts, and the work
then goes task by task. The window is lighter, and dialogs, sheets and messages have one set of sizes. Issues,
plans and conversations stay where they are stored. An app of 0.7.0 with an older engine starts one run for the
whole plan, as 0.6.0 did.

- **Before you approve, the page of an issue is its plan.** The page has the title, the text, the plan and what
  the model gets. It has no conversation and no message box until the work starts. A bar at the foot has a line
  for your words to the model, the model as a button, "Make plan" (then "Plan again") and the main button
  "Approve and start". While that button is off, a line over it says why.
- **The plan is a list of tasks.** Each task is one row with a box, a number and its title on one line, and its
  files under the title. A ticked task goes to the model; an unticked one is left out. One box in the head of
  the card chooses all or none, and the card counts them ("3 of 5 chosen"). A task that is done has a green tick
  and goes to no run. Before you approve, a click on the tick takes the mark away, so the task can be chosen and
  changed again; "Done already" in its sheet sets the mark again.
  A model that writes a plan is asked for a few lines under each task on what to do and how to check it.
- **A task opens in a sheet.** A click on a row opens the task at the right edge, and the list stays in use. The
  sheet has the tabs "Task" and "Whole plan". Title, files and detail are fields; a change shows "Not saved" with
  "Save" and "Discard", and what was typed is kept for each task while the app runs. A detail of more than 4,000
  characters typed in the sheet is not saved: the sheet says how many characters it has, and "Save" is off. When
  the task changes while the sheet is open, the fields follow, but never over words you typed: when the plan was
  written again under them, the sheet says so and does not save them over another task. "Whole plan" shows the
  whole answer of the model that wrote the plan. A task that is done, or that the model works on, is read only;
  "Not done" in the sheet takes the mark of a done task away.
- **Refine a task with your own ideas.** Under the fields is "Your ideas" and a button "Refine with" and the name
  of the model that is set for plans. The model rewrites that one task, one task of an issue at a time; while it
  writes, the fields of the task are read only. Its answer is a proposal, laid over the task word by word, and
  character by character for Chinese and Japanese: what would go is red and struck through, what would come is
  green and underlined. "Accept" makes it the task, "Edit first" puts it into the fields, "Reject" drops it. A
  proposal is never laid over a change that is not saved. When the plan changed since you asked and another
  title stands at the place of the task, the proposal is shown as out of date and can only be dismissed. When
  Argus cannot save an accepted proposal, the proposal is in sight again. A rewrite that failed says why, with
  "Try again" and "Dismiss".
- **When a model is called.** A plan and a refine are calls to the model you set for plans, and each starts only
  with your click. A refine changes nothing of the issue before you accept it, and it is no part of the issue's
  conversation. When Codex or Claude is that model, each refine leaves one session in that program's own list.
- **Approve and start.** One click starts the work; no key does. The plan goes up into a chip in the strip over
  the page (400 ms), then the message box comes up from the bottom (240 ms), and the page is the conversation.
  "Approve and start" is off while no task is chosen, while every task is done and while the open sheet holds a
  change that is not saved; a line says which.
- **A plan written after the work has started** is approved from the conversation. The line over the message
  box says "The plan is not approved" and names the first task, with "Approve and start" at its right. Nothing
  moves on the page then. The same line shows for an issue from before 0.7.0 that still has tasks to do.
- **The tasks go to the model one by one.** Argus sends the next chosen task when the one before ended well, and
  ticks a task that is done. In the conversation each task begins with a quiet row, "Task 2" and its title. A line
  over the message box says "Task 2 of 5" with the title and the last step; after "Stop" it says "Stopped before
  task 3", after a failure "Task 3 failed" and why. Each has a button that names the task it sends, "Continue
  with task 3": the next chosen task that is not done, and then the ones after it. When Argus itself stopped the
  list (for example it was stopped or started again while a task ran, or four runs were going when the next
  task was due), the line says that reason in place of the title. A
  task that waits for its turn can still be changed, refined or left out. A message you type and send as a
  question stays a message, also when it begins like the row of a task.
- **The chip and the panel.** The chip in the strip says "Plan · 2 of 5", and "Stopped", "Failed" or "Done" with a
  dot when the list is not simply at work. A click lets the panel of the issue grow out of the chip, and a second
  click puts it back. The panel has the plan with its tasks at the top: a ticked box for what is done, a dot for
  the task at work, a short line for what was left out. The tab that the panel folded to in 0.6.0 is gone, and so
  is "Start" in the strip.
- **Colours.** The rail and the sidebar are close to white, with thin light lines between the parts. The main
  button is navy with white text (it was black in 0.6.0), and a light navy in the dark version. A card of the board has an
  outlined chip with a dot and its words in the colour of its status, and the count over a column has that
  colour. The line of a card shows its counts as small icons with numbers, and its tooltip says them in
  words.
- **The sidebar.** Under Projects the projects stand before the services. At most 8 services are listed, then
  "Show all 20" lists the rest. Which groups are folded is remembered. Two projects of the same name each show the
  folder above their own, and their own folders when they lie in the same one.
- **One set of sizes.** A dialog is 360, 480 or 640 points wide: a question, a form, a list or a long text. A
  sheet is 320, 480 or 640 wide. A message at the foot of a page is 320 wide; it goes after 5 seconds when it
  says that something went well, and stays until it is closed when something failed. A button is 24 points high
  in a row, 28 in the head of a page and 32 in a dialog. A question that deletes has a red button that says what
  goes, such as "Delete issue" or "Delete context", and Return does not press it. A colour of a status in
  Settings → Board takes a click in a room of 24 by 24.
- **Reduce motion.** With that setting of macOS the plan, the message box and the panel do not move: what leaves
  fades where it stands and what comes fades in at its place.
- **What the engine gained.** A task has `detail` (at most 4,000 characters) and `skip` (left out of the run)
  beside `title`, `files` and `done`. A longer detail that is sent with the tasks is refused with a sentence;
  what a model writes beyond the limit, in a plan or in a rewritten task, is cut. In a plan, a numbered line
  under a task is a line of its detail only when it stands two spaces or a tab deeper than the task.
  `POST board/issues/<id>/run` with `{"mode":"work","queue":true}` approves a
  plan and goes on with one that was stopped or failed; the issue then has `queue` with its state (`on`,
  `stopped`, `failed`, `done`), the place of the task and the reason. `POST board/issues/<id>/refine` with the
  place of a task and the ideas asks for a rewrite, `DELETE board/issues/<id>/refine` drops it or stops it, and
  `GET board/issues/<id>/items` carries `"refine"` while there is one. A refine counts as one of the four runs
  while the model writes. A list of tasks that does not run follows the tasks: it names "failed" only of the
  task that failed, and drops the reason of a stop when another task becomes the next one. A run of work that
  is not a task of the list ("Continue work") gets the whole list and ticks what Codex ticked. While a task is
  worked on, a change that takes its title away is refused. A plan text that is edited by hand keeps what was
  changed in the list alone. A record without the added keys is the one 0.6.0 wrote, and an engine of 0.6.0 reads a
  record that has them; it drops them when it writes that issue again. The calls are described in
  `docs/ARCHITECTURE.md` and `desktop/DESIGN.md`.
- **Not in this version.**
  - A plan that is written after the work has started has no page of its own. It is approved from the line over
    the message box; its tasks are read in the panel and chosen in their sheets, and nothing moves at that
    approval.
  - Tasks are not added, removed or sorted in the list. Before the work starts that goes through the text of
    the plan ("Edit" in the card), as in 0.6.0. After the work has started the text of the plan cannot be
    edited: only "Make plan" in the message box writes a new plan, and its tasks need a new approval. The marks and the details of the tasks go when a model writes the
    plan again.
  - There is one proposal for an issue at a time, and it is kept only while the engine runs.
  - A refine through Codex or Claude leaves a session in that program's own list; Argus does not remove it. In
    Sessions it is named "Rewrite task 2:" with the title of the issue, not of the task.
  - In a window narrower than 1,200 points the sheet of a task lies over the right part of the list and of the
    bar at the foot; at the smallest width that includes "Approve and start".
  - What moves is cut at its edges on the way, not drawn smaller.
- **From the review.** AI reviewers read the code of this version. All 27 things they found were repaired, or
  are named here; two were repaired in part. What stays, and what you can notice:
  - With an engine of 0.6.0, which keeps no detail, a detail typed in the sheet stays "Not saved" after "Save",
    and no line says why.
  - When long folder names of projects of one name differ only in the middle, two rows of the sidebar can show
    the same cut words; the tooltip of the row has the whole path.
  - In an issue with a plan, a message whose first line reads exactly like "Task 2: some words", sent with
    "Continue work", is drawn as the quiet row of a task.
  - After an "Accept" that could not be saved, the proposal is back, but the field "Your ideas" is empty.
  - When a plan is written again with fewer tasks while the sheet shows a task that is gone, the sheet shows
    the last task, and what you typed for the task that is gone leaves the screen. It is kept while the app
    runs and shows again only if that task comes back at its place.
  - When a model writes a new plan without tasks after tasks were sent, the quiet rows of the old tasks are
    drawn as messages.
  - Three saves of one task that are sent before the first is answered, with more typed after the last, can
    end in "The plan changed while you typed this."; then only "Discard" works.
  - A proposal whose task got another title while the app was closed is not seen as out of date.
  - In a narrow window with the panel open, a long reason in the line over the message box is cut early; its
    tooltip has all of it.
- **Not tried.** Nothing of this version was run against a real model or the real Codex and Claude programs: the
  engine was tested with small test programs that answer in their place. The window was checked in pictures
  drawn from sample data, light and dark, not in a real window, and the movements were seen as single pictures
  at chosen moments. Some states were checked by tests alone and seen in no picture, among them a proposal that
  waits under words that are not saved, a refused accept, and marks over Chinese or Japanese text.
- Tests: 5,583 of the engine and 709 of the app pass.

## v0.6.0 (2026-12-28)

The window of the app is laid out again, and the work of a project is in one place. Issues, chats, reviews and
settings stay where they are stored. An app of 0.6.0 with an older engine shows the six statuses a board had, and
Settings → Board says that the engine has to be updated.

- **One window with a rail of icons.** At the left edge are three icons, Projects (⌘1), Repository (⌘2) and
  Dashboard (⌘3), and at the foot a button for light and dark, Search (⌘K), Settings (⌘,) and a dot for the
  engine. The moon switches to dark and the sun back to light, and Settings → Appearance shows it. The sidebar
  next to them
  lists what the chosen icon has. ⌘B hides the sidebar and the rail stays. A list column stands beside
  Conversations and Reviews; ⌘\ hides it, and in a window narrower than 1,200 points it makes room for what is
  open. The top of a page such as the board says where you are, for example "Projects / Board". A window without
  a remembered size opens at 1320×820, and the smallest is 1040×640.
- **What moved where.** Live, Board, Code review and Chat are under Projects: Projects → Board, Projects →
  Conversations (with the kinds Chats, Sessions and Live in a control over the list) and Projects → Reviews. The
  tabs of a project are under Repository: Worktrees, Branches, Changes (the Review tab of 0.5.5), Tables and Flame
  graph. Overview is called Dashboard, and its pages are grouped in the sidebar. The project that you choose is the
  same under Projects and Repository. The keys ⌘4, ⌘5 and ⌘6 are gone. The app opens on the place that took the
  role of the one you left in 0.5.5.
- **Settings are in the main window.** The gear, ⌘, and "Settings…" in the menus open a place of the main window
  with eight pages in four groups: AI providers and Code review; Board; Proxy, Codex and Tokens; Appearance and
  Updates. Back leads to where you were. There is no Settings window any more.
- **Colours and shapes.** White pages, cool grey for the sidebar and the rail, navy for links, running dots and
  progress, and a main button that is black (white in the dark version). Icons are drawn with a thinner line, and
  corners are rounder. A place that comes in fades in; with Reduce motion of macOS it is shown at once.
- **The statuses of a board are yours.** Settings → Board, or "Statuses" over a board, lists the statuses of a
  project: 1 to 12, each with a name, one of eight colours and a kind (Backlog, Todo, In progress, On hold, Done,
  Canceled). Argus moves an issue by the kind, and the rules of the AI providers go by it, so a status can have
  any name. Nothing is sent before Save. A board starts with the six statuses it had, now in the order Backlog,
  Todo, In progress, On hold, Done, Canceled.
- **The board.** Over the columns are the name of the board, the open issues, "Statuses" and "New issue", and a
  row of filters: words of a title or a text, one service, "Has a plan", "Running" and "With context". A column is
  as high as its cards and has "New issue" at its foot. A card shows the status as a coloured dot, the service or
  the number, the title, a thin bar while a model works on it, and one line such as "plan 2/5", "task 2 of 5", "run
  failed" or "pull request open".
- **An issue from the plan to the work.** While an issue is planned, its page is one column: title, text, the plan
  with its tasks and their files, what the model gets (contexts, service, branch), and the conversation. "Start" in
  the strip begins the work ("Start work" before). From then on the page is the conversation, and what the issue is
  stands in a panel at the right that can be folded. The strip names four stages: Plan, Run, Speed, Review.
- **Tasks of a plan.** A plan that a model writes ends with numbered tasks, each with the files it is about. They
  are shown with tick boxes on the page and on the panel, and a card counts them. The model that does the work gets
  them, and Codex marks those it has done when its own list of steps has as many entries.
- **After the run.** The panel has a group "Then" with four rows: Changes (files and lines changed), Flame graph
  (the newest recording), Pull request (number, state, whether it can be merged) and Review (its findings). Each
  leads to its page. When the branch does not merge into its base, the files that conflict are named. "Ask Codex
  to fix the conflicts" and "Ask Codex to fix the findings" put a text into the message box; you send it. Argus
  commits, pushes, opens a pull request and posts a review where you click for it, as before. It does none of it
  by itself, and it never merges.
- **Projects you make.** "New project" in the sidebar makes a project of a folder: a git repository, or a plain
  folder. A folder inside a repository gives the project of that repository. Argus writes nothing into the folder.
  The menu of a project renames it in Argus and, for one you made, removes it from Argus; the folder, its issues
  and its chats stay.
- **Services of a monorepo.** Argus finds the folders a repository is made of, from `package.json`,
  `pnpm-workspace.yaml`, `go.work` and `Cargo.toml` at the root, or from the folders one and two levels down that
  hold a manifest. You can change the list. The sidebar and the board can be narrowed to one service, which also
  narrows the lists of Sessions and Live. An issue can be about one service, and the model is then told which
  folder that is.
- **What the engine gained.** A board has columns of the project's own (`GET board?project=<id>` sends them,
  `PUT` or `POST board/columns?project=<id>` sets them). An issue has `column`, `service` and `tasks`.
  `GET board/issues/<id>/after` says what the work has come to: the changes against the base, conflicts (tried
  with `git merge-tree`, which changes no file), the pull request (looked for with your `gh` when the call asks
  with `remote=1`, and not otherwise), the newest review and the newest flame-graph recording. `POST projects`,
  `PATCH projects/<id>` and `DELETE projects/<id>` make, change and forget a project; every project has
  `services` and `made`, and every session row has `service`. The calls are described in `docs/ARCHITECTURE.md`
  and `desktop/DESIGN.md`.
- **Not in this version.**
  - The tasks of a plan can be ticked in the app, and changed through the plan's text: "Edit" changes the text,
    and after "Save" the tasks are the ones its part "## Tasks" names (a task whose title stands keeps its tick).
    There is no editor for single tasks and no dragging. The marks of the old tasks go when a model writes the
    plan again.
  - The page of an issue shows the plan as tasks and text. It draws no diagram of a plan.
  - The card "What Codex gets" shows the contexts, the service, the branch and the folder. It does not list the
    files and facts that Argus's graph adds to a request.
  - The typeface is the system's, as in 0.5.5: Argus downloads no font.
  - Codex marks tasks while it works; Claude does not, so with Claude you tick them.
  - A run still starts at the top folder of the issue's worktree, also for an issue that is about one service, and
    the service of an issue is not checked against the list of the project.
  - The filters of the board do not narrow the contexts.
  - Conflicts are looked for in committed work, not in work that is not committed, and at most 1,000 files are
    named. A card says "pull request open" once the page of its issue was opened, not before.
  - The header of an issue has no main button once the work has started; "Continue work" is at the message box.
    In a narrow window the opened panel lies over the ends of the conversation's lines; the message box makes
    room for it, so its buttons stay in reach.
  - A project made of a plain folder does not take over the repositories inside it, and a made project cannot be
    moved to another folder. Work on an issue needs a git repository: "Start" in a project that is a plain
    folder is refused, and the refusal names the repositories the folder holds, each of which is a project of
    its own. The sidebar has no way to remove a project that you did not make.
  - Going back to 0.5.5: it reads what 0.6.0 stored. An issue that 0.5.5 then writes (a move, an edit, a run)
    loses its tasks, its service and its own status; the plan's text, the kind and the statuses of the board
    stay.
  - A Live window of its own, columns whose width can be dragged, and a GitHub App for the reviews are still not
    built.
  - The layout was checked by tests, in pictures that the app's own code draws from sample data without a
    window, and against a test engine. The app was also started in a real window with sample data, and its log
    shows no fault; nobody looked at that window or clicked in it before the release. The work on an issue was
    not tried with the real Codex or a real model, and the real `gh` was not run. That Codex marks the tasks
    rests on names read in the Codex program, not on a stream that was seen.
- 5,543 tests of the engine and 590 of the app pass.

## v0.5.5 (2026-12-28)

0.5.4 began to tell a test that only sends a message into a queue apart from a test that runs the code behind it. Some
shapes were still told wrong. This version repairs them. Nothing else changes, and no graph is made again.

- **A test that the runner gets by name is a test again.** Where a test function takes the message itself and is
  handed over by name (`test("mails an order", mailsAnOrder)` of node:test, ava or vitest, a list for
  `pytest.mark.parametrize`, a method of a test class that another class extends), 0.5.4 took it for a helper and left
  it out, so that sometimes no test was named at all. Test code that takes the message is a helper only where
  something starts it: a test, a fixture, a set-up function of Python (`setUp`, `setup_module` and the like), other
  test code that calls it, or a queue that calls it back.
- **A helper called `test…` is no test behind a message.** Around a message, 0.5.4 counted a Python function whose
  name begins with `test` as a test also where it is a helper that the tests call, in `tests/helpers.py` or
  `conftest.py`, and listed it before the real tests. Such a function is now a test only in a file where a runner
  looks for tests: `test_*.py`, `*_test.py`, `*_tests.py`, `test.py` and `tests.py`. One that nobody calls is still
  counted, whatever its file.
- **Top-level code that calls a test and then runs the code covers it.** 0.5.4 could leave out such a `main` or
  script, so a certain way by calls was lost. Only a `main` that does nothing but run the tests of its file is left
  out.
- **`argus impact` tells tests as a pack does.** It looked for tests further away only when its walk had met no test
  at all, so one test that merely takes what the code sends hid the tests that lead to it. Now a test that the walk
  met only through a message is counted in a line of its own and no longer stands under "Tests to run", tests that run
  the code further away are named beside it, and near linked tests that the line does not name have a list of their
  own. The impact tool that Codex calls says the same. The title of `argus impact --why` counts the steps of the way
  that it shows.
- **A pack and an impact say what `argus ask` says in more cases.** A test whose way leads over something that waits
  for a message (its own callback, a worker loop), a test that sends the message and only names the code, and a test
  that sends the message and shares only a table with the code are told as linked through a message, not as covering
  the code. A test that calls a handler itself, uses a constant or hands a helper that calls the code to a thread
  still covers it. This has a price. The graph cannot tell a test that only names the code from one that hands the
  code itself to a thread, a wrapper or a runner (`Thread(target=work)`, `withRetry(sendMail)({})`). When such a test
  also sends the message, a pack and an impact now tell it as linked through a message, as `argus ask` does, though it
  may run the code; 0.5.4 said "covered" there. The test is still named, among the linked ones.
- **"Tests to run" in what a request gets** lists the tests behind a message and not the fixture beside them, in at
  most three files. The sentence above them has the full number.
- Not told right yet: a fake worker in the tests that is only handed over by name in `beforeAll(startWorker)` of
  JavaScript or TypeScript is named as a test by `argus ask`; where a test sends the message that it takes, 0.5.4 left
  it out as a helper. Where a test hands a helper to a thread or a runner and also sends the message, an impact, and
  in one shape a pack, can tell the test as linked through a message and list the helper under "Tests to run". Where a
  test hands the code to a thread, a wrapper or a runner and sends no message, a pack and an impact say "covered" and
  `argus ask` lists it as test code that names the code. Without a message on the way, a pack and an impact still
  count every Python function called `test…`. A pack walks two steps and an impact three: a linked test one step
  further is counted by the impact only, and the pack's number has no "at least" for it. Where a pack or an impact met
  a test that runs the code, it does not look for linked tests further away; `argus ask` names them. An impact can say
  "0 test(s)" and below it "The walk stopped at N tests": these N are the linked ones. With a message on the way only
  Python, TypeScript and JavaScript were looked at.
- 5,471 tests of the engine and 441 of the app pass.

## v0.5.4 (2026-12-27)

- **Argus no longer ends when a file takes a name from itself.** 0.5.2 and 0.5.3 ended while they read some ordinary
  projects. One is a React project with `src/axios.ts` (`import axios from "axios"`, then `axios.create(…)`) whose
  `tsconfig.json` or `jsconfig.json` sets `baseUrl` to `./src`: the name `axios` then leads to the file itself. The
  same holds for `src/firebase/app.js`, for two Python modules that take a value from each other, and for two files
  whose exported values are made of each other. `argus index` ended with a stack overflow. The engine reads the
  projects of its list inside itself, also each time it starts, so it ended again at every start, and Codex reached no
  model through it. 0.5.1 and older do not have this fault.
- **A request about some tests no longer hangs.** In 0.5.2 and 0.5.3 Argus could go round in a circle for ever. That
  happened when a request started at a test that writes to a table or a queue and also uses a helper in the test code
  that reads it, and another test uses that helper too. The request never reached the model, and the next ones about
  the same project waited behind it until Argus was started again. `argus pack` did not end either. In one large
  Python project it was so for 2 of 1,258 names in its tests that were tried. Now it is so for none of them.
- **A text that is put together in many steps no longer stops the reading.** For a function that builds a text in
  eleven or more conditional steps (`if (filter.status) sql += …`) and hands it to a function of the project, 0.5.2
  and 0.5.3 took minutes, and with fourteen steps they did not finish. The graph stayed old meanwhile, and one
  processor core was busy. Now such a file is read at once.
- **A request about a name that index files hand on is answered quickly.** In a library of 40 components whose index
  files say `export * from …`, `argus pack` about a component that the pages import under another name took 23 seconds
  in 0.5.2 and 0.5.3, and in the engine the other requests of the project waited behind such a request. Now it takes
  one second and adds the same text.
- **Three kinds of files that stopped every version so far are read.** A Kotlin file that ends in an annotation
  without a line break was never finished, nor was a Perl file whose last line has no line break behind something that
  the parser takes for the start of a here-document (`1<<FLAG` is enough). A Ruby file with more than 255 characters
  right behind `<<` ended the program.
- **One slow answer no longer holds up everything else.** While the graph of one project was busy with a question, or
  while the status was asked, the requests of all projects could wait. Now a request waits five seconds at most for a
  busy graph and then goes out without code from the graph, and the status and the other projects go on meanwhile.
  While a graph is made again only a typed request waits for it, half a minute at most; one that brings the output of
  a tool goes out at once. A file that takes longer than half a minute to parse is kept as a file, without its
  functions. More waits have an end now: for a named pipe in the project, for a link in Codex's folder of past
  sessions that leads back up, for a program that a helper leaves running, and for a Codex that takes long to start
  for a chat (25 seconds). The time that Argus takes to add code to one request still has no limit of its own.
- **A fact that you store with `argus memory retain` can reach Codex.** The command kept it in the repository, in
  `.argus/graph.lbug`. Only commands in a terminal and `argus mcp` read that database, the running Argus does not, so
  it added the fact to no request, and nothing said so. Now `argus memory retain`, `recall`, `pages` and `page` go to
  the running Argus first, as `argus ask` does, and a fact comes back like one that Codex stored, in every worktree of
  the repository that Argus has a graph of. When no Argus runs, or it does not have the folder, the fact is kept in
  the repository as before, and the command says so and why. What you stored before is still there:
  `argus --db .argus/graph.lbug memory recall "<words>"`, in the root of the repository, shows it
  (`--db .lge/graph.lbug` where the folder still has its old name). Store it again to give it to Codex. The corrected
  commands that `argus usage discover --retain` stores go the same way. When no database can be opened for a fact,
  the command says that it is not stored, and why, and `recall`, `pages` and `page` no longer make an empty graph
  where there is none. When one key is stored twice in one checkout within a second, the newer fact is the one that
  counts, in every checkout.
- **A request gets only commits that fit it.** Every commit has the word "changed", so a request with a word like
  "change" got as many commits as there was room for. "Change the text of the pickup mail" got one about that mail and
  three about other things. Now a commit is added only when it changed a file that the request names, or one with code
  that the request names, or when two telling words of the request are in its title and its files. Where the request
  names nothing, a file that the search found for it counts too, and when it has only one telling word, that one is
  enough. There are two at most, and none that changed more than 20 files. This was tried with 471 requests made from
  the titles of real commits of three open-source projects: the commits added to them took 41% less room. A stored
  commit of at most 20 files had changed a file that was needed for 373 of the requests; 216 of these got such a
  one, against 227 before. `recall_memory` and `argus memory recall` still search all commits.
- **A commit that a request names comes first.** The search does not know numbers, so "Does `connect` still work after
  #45?" mostly got other commits. Now the stored commit with that hash, or with that number in its title, comes first,
  beside the two others and whatever its size. A number of one digit needs a word before it, as in "PR #3". Argus adds
  commits only together with code, so a request that names a commit and no code still gets none. A later message of a
  conversation gets at most 600 tokens in all, and the code goes first there, so a commit often finds no room, also
  one that is named. `recall_memory` and `argus memory recall "What did #45 change?"` find it too.
- **Many commits no longer keep another fact out of the search.** A decision that shares a word with the request is
  found also when a hundred commits share more.
- **A file with a line number leads to that file.** `days.ts:3`, `src/cart.py:12:5` or `cart.ts#L3`, as an editor or
  an error message writes it, was not read as the name of a file, so the work could start in another one.
- **The commits of a branch that is merged later are remembered.** Argus reads the latest 200 commits, the newest
  first, and stopped at the first one that it knew. A branch often has commits that are older than that one, and those
  were left out. Now each of the 200 is looked at when there is a new commit. A newest commit that is empty, or that
  changed nothing in the folder, is no longer a reason to read all of them again at each request of Codex.
- **Codex may come after Argus.** Without a `~/.codex` when Argus started, the projects stayed empty and past sessions
  could not be read until Argus was started again. Now the folder is found as soon as it is there.
- **A test that only sends a message is not said to cover what takes it.** `argus ask "which tests cover sendEmail"`,
  and "Covered by" in the text that Argus adds to a request, counted a test of another service that ends when it has
  put a message into a queue. The code behind the message often runs in another program, and not in that test. Such
  tests are now told on their own, with a sentence that says how they are linked. Where `argus impact` met no test on
  its way, it names them in a line of their own and does not count them among the tests to run, and the JSON of `argus
  pack` has them as `tests_by_message`. A test that also gets there without a message is told by that way. A Python
  task that a worker runs (Celery's `.delay()` and `send_task`, Dramatiq's `.send()` and the like) still counts as
  called, so a test that starts one is said to cover it. Some rarer shapes are not told right yet, for example a test
  function that takes the message itself and is handed to the test runner by name: it is told as a helper.
- **A command says when it answers from an old graph.** `argus pack`, `search`, `impact`, `trace`, `deps`, `arch`,
  `map` and `overview` read the graph in the repository as the last `argus index` left it. When files have changed
  since then, or when a version of Argus that reads code in another way made the graph (0.5.1 or older), a line on
  stderr says so below the answer.
- **More commands find an Argus that is not on port 8787.** `argus ask`, `schema`, `same`, `profile`, `report` and
  `ab` asked port 8787 unless `ARGUS_DAEMON` named another address. Now they, `memory` and `usage discover --retain`
  look where `argus daemon` looks: in the login item, else at the port of its last start in the background. When no
  Argus answers there, they ask port 8787 as before. `report` and `ab` say within a few seconds when none answers.
- **A command says what keeps it from Argus, and what to do then.** A wrong port or host in `ARGUS_DAEMON` or `--url`
  ended a command with a crash, and an address with `/v1` behind the port, as Codex has it, made it say that no Argus
  runs. Now it says how the address must be. When Argus refuses a question, its reason is told; before, the command
  said that Argus has no graph of the folder. In a sandbox, such as the one in which Codex runs its commands, nothing
  is said any more of starting an Argus that may well run. `argus profile list` gives up after one minute, not ten.
- **What is written about Argus was compared with the code.** Some sentences of the README, the documents, this file
  and the release notes promised more than Argus does. They are corrected, also in the parts about 0.5.2 and 0.5.3.

## v0.5.3 (2026-12-27)

- **A stored decision that matches a request finds room more often, also beside many commits.** A request has room
  for 300 tokens of memories. A commit names its files, so it matches many words, and three commits could take all of
  that room and leave out the one decision that the request was about. Now the best match goes in first, then the
  facts, decisions and conventions that match, up to half of the room, and then the rest by rank as before. The same
  holds for `recall_memory`, for `argus memory recall` and for the text of an issue.

## v0.5.2 (2026-12-27)

Argus knows more of your code, and says first what a project has already. SpannerCG, Google's open-source code
graph, was read in full and set beside Argus. What was better there is here now, written anew for Argus
([docs/PRIOR_ART.md](docs/PRIOR_ART.md)). After the update the graph of each project is made again once, by itself.

- **What a project has already is said first.** A request for a new table gets a short section "Already there" with
  the tables whose names are closest to it and their columns, and one for a new component gets the most used shared
  components, each with the number of files that use it. A request that names one of them gets that one, a
  table with the code that writes and reads it. Nothing is told twice in a conversation.
- **"Who uses Button" has an answer in a project of today**
  - Imports are followed as the settings of the project say: `@/components/ui/button`, `paths` and `baseUrl` of a
    `tsconfig.json` or `jsconfig.json`, the packages of a workspace, `exports` of a `package.json`, and any number of
    files that hand a name on, also under another one (`export { BaseButton as Button }`).
    `const open = require("./open")` leads to the function or class that the file hands out.
  - Components and hooks that a call makes are in the graph (`forwardRef`, `memo`, `styled`, lazy pages), and so are
    the constants that other files import. A component in JSX counts as a call of it, and a type that is written
    counts as a use of it. `type Store = { save(): void }` counts like an interface.
  - A call on an object that another file makes is found: `client.listOrders()` after
    `export const client = new ApiClient()`, `const { addItem } = useCart()`, and in Python `service.create()` after
    `service = OrderService()`. A function needs no written return type for that when all its `return`s give the same.
  - A name that only another file gives a thing leads to the thing itself: ask who uses `Button` where a file has
    `export { BaseButton as Button }`, and the answer is about `BaseButton` and says so. The same goes for
    `import { open as openShelf }` and for `Config = Provider` in Python. The tools and the added code know it too.
  - A function in a store has a name of its own: `useCart.addItem` in a store of zustand or Pinia, a reducer or an
    endpoint of Redux Toolkit, a procedure of a tRPC router. `useCart((s) => s.addItem)`, `useCart.getState()`,
    `cartSlice.actions` and `useGetOrderQuery` lead to it.
- **Vue, Svelte and Astro.** A `.vue`, `.svelte` or `.astro` file is a component in the graph: its script, its
  functions, and what its markup calls and shows. Components that a Vue app registers, and those and the functions
  that Nuxt knows by their folders, are found without an import, as a maybe. A page of SvelteKit leads to `load` and
  to the actions beside it. A component is found by its tag too (`base-button`).
- **Servers and databases**
  - Express, Fastify, Hono, Koa, Elysia and NestJS: most routes have their whole path, also when another file mounts
    the router, so requests in the code find them. In ASP.NET, Ktor, Spring and JAX-RS the usual ways to give a
    function a group of routes are followed too; a prefix for the whole application (`@ApplicationPath`, Spring's
    `context-path`) is not read. A function that is written in its route has a name of its own (`GET_orders_id`). A
    route whose router is nowhere seen in an application is marked as a maybe.
  - Requests to an endpoint are found in the ways web apps write them: through a client of another file
    (`export const api = axios.create({ baseURL: "/api" })`), an address that a constant or a small function has
    (`ORDERS`, `orderUrl(id)`), or a function that sends every request (`send("/orders", { method: "POST" })`).
    Generated clients, `useFetch`, `EventSource` and `sendBeacon` are read, and in Python `httpx.Client(base_url=...)`
    and a `BASE` of another file. A test that asks its own program (`request(app).get("/orders")`, `app.inject(...)`)
    counts too, and a mock of msw no longer does. A link by a path stays a maybe, as before.
  - Django: `urls.py` with every `include`, views, and the routers of the REST framework.
  - A Prisma client is known under any name (`db`, `ctx.db`, `tx`), a query on an imported table of Drizzle is
    certain, and a message through a BullMQ queue of another file leads to that queue.
  - Two services that answer the same path have an endpoint each. When several schemas have a table of one name, the
    one of the code that a file imports comes first, and only a table that no other place has is certain.
- **Python**
  - `from package import Name` is followed when the package loads the name only when it is asked for
    (`__getattr__`), when it is installed from another project of the repository, and when a file beside the
    importing one has the name. A name from a compiled module, or from one that the package does not have, is no
    longer guessed.
  - pytest: a test leads to the fixtures it asks for, in its class, its file, or a `conftest.py` above. The parameter
    has the type of what the fixture gives, so `order.close()` in a test leads to `Order.close`.
  - Names that a package hands on in its `__init__.py`, the classes in annotations and in `Depends(...)`, functions
    and methods that are handed on (`serializer_class = OrderSerializer`, `Thread(target=worker.loop)`), a variable
    that holds a method, constants, and the task behind Celery's `.delay()`, `.apply_async()` and `send_task`.
- **Rust**: a path is followed from module to module, as the compiler does it: through `use` (renamed, with `*`, or
  in a function), `pub use`, the files behind `mod`, and into the other crates of a workspace. Most calls that were
  matched by name alone are certain now: in one project of 7,903 files 202,796 calls are certain (93,411 before) and
  19,009 are guesses (114,336 before). A type with `impl` blocks in several files is one thing in every answer.
- **Types are uses in Rust, Go, Java, Kotlin and C# too**: a type that a parameter, a result or a field has, also
  inside of `List<Order>`, `Option<Order>` or `[]Order`, and also by a second name (`typealias`, `type X = Y`,
  `global using`). And a function that Java or Kotlin imports by its name, or that `using static` of C# brings in,
  is found by that import.
- **Fewer wrong links.** A match by name alone leaves out what the code cannot call: a function inside another one,
  a private one of another file, one of a crate that is not needed. A bare global such as `DataView`, a member of an
  object of the language or the browser (`crypto.randomUUID()`), a name from a package that `package.json` names, or
  a method called straight on an object that a library made (`lock.locked()`) is no longer linked to something of
  the project that has the same name. A parameter or a local function that is called behind a colon or below a
  comment is told from a function of that name in Rust, Go, C, C++, C#, Kotlin, Swift, Scala, Dart, Lua and Zig too.
  Of 260 certain links from ten projects that were looked up one by one in the source none was wrong. Of 120 that
  are a maybe 15 were; before the last repairs it was 32 of 120.
- **"What breaks if this class changes" counts the users of its methods**, and for a file those who import it. A
  class whose methods were used everywhere could be shown with "0 affected". Where more is known than was followed the
  number says "at least". The tests to run are tests: for a fixture, a helper or a fake those that use it are listed,
  and when none is near, the nearest are named with the number of steps. Who makes an object uses its constructor.
- **The added code is easier to use**
  - It begins with what a change affects and which tests cover it, and shows whole functions before parts of many.
    Of a function that is too long it says which lines are missing. What found no room is counted, and the first of
    it is named with its place.
  - A request that names two functions or classes as code gets the way between them, step by step, when the graph
    knows a short one. One that asks for the way is told when there is none.
  - A file or a table that is named leads. Of a name that many things have the code starts at those that another
    word of the request fits, or else at the most used, and says how many there are. A type of Rust or C# that is
    written in many files counts as one, and the code starts at the place that fits the request.
  - Up to three definitions of an overloaded function are shown, up to five by `get_relevant_source`, and the others
    are named.
  - Code is added when a message is about the code. Words count in all their forms (renewed, renewal), a plain word
    is not taken for the name of a function (write `filter` or `filter()` for that), and "yes, go on with the next
    step" gets nothing.
  - The search reads the whole comment of a function, not only its first line, and a test that fits the request leads
    to the code it calls. It finds tables, queues and services as well.
  - Of a part that very many places use, such as a common button, five are listed and the others counted.
  - Argus no longer says that nothing uses a function when it only knows of no user. It says so, and names the files
    in which the name also stands, or who may run it through its base type. A function that only tests use is told
    as that, and how many of the users rest on a guess is said.
  - "Add a test for `x`" starts at `x` and not at a helper of the tests, and `/health`, `--json` or a product that a
    sentence names is not taken for a function of that name.
  - The same request on the same graph gives the same text, also on a busy computer.
- **The tools answer in one call where two or three were needed**
  - A name that several things have gets an answer for each of up to three. Of more, up to twelve get a line with who
    uses them, the most used first. Code comes before a heading or a key of that name, and a table or a queue comes
    before both. Tables of one name in several schemas are told as one, with the place of each. Calls of the name
    whose target is not known are counted once.
  - Each search hit says who uses it: "used by 14 files and by tests in 3 files".
  - In Python, TypeScript, Java, Kotlin and C# a call through a base class or an interface is told:
    `provider.refund()` may run the `refund` of each class that has it, in TypeScript also of an object that is
    written for the interface (`const stripe: Provider = { refund() {} }`). In TypeScript and Python a class counts
    too that fits an interface or a `Protocol` without naming it. It is marked as "may run" and never counted as
    certain.
  - Dependencies tell first who uses a thing, and of a table who reads and who writes it. The overview gives each of
    its parts a share, so that the tables are always in it.
  - Where nothing uses a symbol, the lines of templates and configuration files that name it are shown.
  - Codex shows its model only the start of what a set of tools says about itself. The first line now says which tool
    to call first, and no answer is larger than what Codex passes on.
- **`argus ask`**
  - "Which tests cover X" follows fixtures: a test covers what its fixture calls, and a fixture that runs by itself is
    told with the tests it runs for. Test code that names a thing without calling it is listed on its own.
  - A name that is mistyped gets the ones that are close, also a table, a queue or an endpoint, and the examples have
    names of your project.
  - A line that has a link is not told a second time as a line without one. After `export { Card as Tile }` the answer
    about `Card` says that `Tile` is another name of it.
  - What JavaScript itself has (`Promise.resolve()`, `JSON.parse()`, the `resolve` of a `new Promise`) and a word in a
    quoted sentence are no longer listed as a possible use of something of the project.
  - Constants can be asked for (`list constants`), and "which tests cover orderSchema" gives the tests of the code
    that uses it.
- **A guess says what it rests on**: a name, a base type, the path of a request, or a route that was not all read.
  Before, every guess was called "matched by name only".
- **A field, a member of an enum or a column leads to the type or table that has it.** `where is totalCents` names
  the type, with the line. A Python property is shown as one, and Argus says that it does not know who reads it.
- **What people write comes before what a program wrote.** Generated, copied and minified files are known as such
  and come behind it. Helpers in `tests/`, `__tests__/`, `__mocks__/` and `__fixtures__/`, and each `conftest.py`,
  count as test code, and so do those in an `e2e/` that is not below `src/`, `lib/`, `app/`, `pages/` or `routes/`.
- **What looks like a secret in settings is not shown any more**: passwords, keys and tokens in `.env`, YAML, TOML,
  JSON and other configuration files, and private keys. In the settings of one installation (`.env`,
  `application.yml`, `appsettings.json`) every text goes, also the name of a host. In lists, outlines and packs it
  goes for constants at the top of a Python, TypeScript or JavaScript file whose name says so; what a class or a
  function holds is code and is shown as it stands. The names of the keys stay, and a line stays a line. An answer
  that leaves something out says so. This goes by names and shapes, so it can miss one.
- **Source and outlines are cut at the lines a file has at that moment**, also when it changed a second ago. What is
  gone is said to be gone.
- **A file that git tracks is in the graph also when a `.gitignore` names it**, such as `lib/` in a web app with the
  Python template. What was left out for another reason stays out: folders called `node_modules`, `dist`, `build`,
  `venv`, `.venv` or `__pycache__`, hidden ones, and for code of Go or Rust `vendor` and `target`. An `.ignore` still
  hides every file.
- **The graph follows an edit sooner, and is made more safely**
  - After an edit only what differs is written. On two real projects a run after one edit took less than half of the
    time (0.6 and not 1.4 seconds, 1.8 and not 4.3) and about 60% of the memory, and the graph file no longer grows
    with the edits. The first run takes about as long as before. Files are read on all cores but two.
  - A run that was stopped at any moment is mended when the graph is opened again, and nothing that Argus remembers of
    the project is lost. So are graphs that an earlier version left broken in this way.
  - On a disk that is nearly full a run says how much room it needs, and does not begin. An update there no longer
    loses links, and Argus goes on answering and works again when there is room.
  - A zero byte in a file no longer makes every later run fail, and an interface with thousands of classes no longer
    makes a run take minutes.
- **Smaller things**
  - A folder that Argus may not open no longer stops the index: `argus index` names it. A `CLAUDE.md` that is a link
    to `AGENTS.md` counts once. After a folder got another name, the services in the graph are the right ones.
  - Changes in git submodules are seen at once, and so are files put in place with an old time, a changed file behind
    a link, and a `go.work` or `go.mod` that a `.gitignore` names.
  - `argus same` compares functions in `.vue`, `.svelte` and `.astro` files too, and `argus profile` finds those of
    `.astro` files. A function written inside of a constant counts for that constant in a flame graph.
  - The block that `argus init` writes into `AGENTS.md` also asks Codex to look what is there before it adds a
    component, a table, a type or a helper.
  - The overview names the new commit after a commit that changes no file, and equal search hits always come in the
    same order.
  - Of a commit that was only made at the time of a session the app says "Perhaps made in a Codex session".
  - The check for a new version goes on when GitHub's limit for requests is used up.

## v0.5.1 (2026-12-25)

Argus with Codex 0.180.0, the newest version: tried out with the real program, and repaired where something was
wrong. Much of it was wrong with 0.160.0 too.

- **An agent keeps to what its chat may do now.** With Codex 0.180.0, an agent that a chat had started under
  "Work in the folder" could go on writing files without a question after you had changed the chat to "Ask
  before changes". Another choice now counts for the chat's agents too, from your next message on, and fewer
  rights also end each "Yes, and for this chat". For that Argus closes such a chat and opens it again, which
  takes about a second and ends the commands that it left running.
- **What you type goes out as you typed it.** The step that drops filler words also damaged messages:
  `run ./deploy.sh` became `run./deploy.sh`, pasted YAML lost its indentation, and "remove the useless imports"
  lost a word. Now only a request of a single line loses its politeness ("please", ", thanks") and swearing.
  "Rules I stated" repeats what you forbid in the first paragraph, and nothing of a text pasted below it. What a
  conversation has sent already is sent again as it was.
- **A question is answered.** One that only mentioned a commit or a push could get a template that told Codex to
  commit and push. A question ("should I commit this?", "why does the test fail?") now gets no template that
  orders a change; a request in the form of one ("can you fix it?", "can we remove it?") still does. None has
  Codex commit or push what you did not ask for, and "the tests pass, commit it" is about the commit, not about
  the tests. The templates in `~/.argus/prompts` that you did not change are renewed.
- **What Codex itself writes stays as Codex wrote it**: `/init` (Argus took it for a git task and told Codex to
  commit and push), a plan that you accept, the goal of `/goal`, a scheduled task, your answer to a question of
  the model, a text piped into `codex exec`, and what one agent tells another. What you type in Plan mode is no
  longer turned into an order to change code.
- **The graph tools answer from the project that asks.** With two projects open at the same time, a search
  could be answered from the other one. Argus now goes by the conversation, also after you moved to another
  folder (`/cd`, or `codex exec -C <folder> resume`). Where it cannot be sure, the answer says which project it
  is about. Several calls at once are all answered at once; some had to wait for up to three minutes.
- **A command that you allowed and that runs on**, such as a development server, was shown as failed in the
  chat and ended without a word after ten minutes. It is now shown as running, with its Stop.
- **When you stop Codex, or write while the model thinks, the thinking ends at OpenAI too.** Argus noticed only
  with the next word of the answer that nobody was waiting any more.
- **A changed compaction limit reaches the conversations that are open**, with the next answer that each one
  gets. A Codex that ran before you connected it did not learn of it at all. (With Codex 0.160.0 that is still so
  for its terminal app, until you run `codex app-server daemon restart`.) The map also comes when Codex summarized
  twice in a row, and a chat names the right number when the limit is above 90% of the model's window.
- **The Board**
  - With Codex 0.180.0 the first work on an issue began without Argus's graph tools: Codex waits one second
    for them, and they were named only once the new worktree was indexed.
  - "Codex's own setting" is the model that your settings name now. With Codex 0.178 or later, an issue stayed
    with the model chosen for an earlier step, such as a dear one for the plan, and did not say so.
  - The tokens of a run include the summaries of its compactions and its agents, and a run that was stopped or
    failed has a number too.
  - A second question about an issue goes out as you asked it.
  - The conversation says when the project's own settings for Codex do not count because nobody trusted the
    project yet, and it shows Codex's warnings (each once), its agents, and what was searched for on the web.
  - Clear words when the conversation of an issue is open in another Codex, when Codex's sign-in is damaged,
    and when Codex was ended from outside.
- **Chats**
  - "No, and stop" stops Codex also when an MCP server had asked.
  - The search finds a chat by what you or Codex said in it, and capitals do not matter.
  - A chat in your home folder can be given fewer rights.
  - A hook that does not let a message or a command through is named, with its reason. So is the reason of
    Codex's own reviewer, also for an agent.
  - A slow tool of an MCP server is not shown as failed while it still works.
  - What you type first in a copy of a conversation gets its places from the graph.
- **Projects**
  - A session keeps its past when you edit an earlier message: a line shows where Codex went on. Before, only
    the part after the edit was shown.
  - Copies and edited conversations count what they used themselves. "Import past Codex sessions" counted the
    beginning again for each. Import once more, and the numbers from before are corrected. It counts the
    sessions that you archived too.
  - Commands are shown without Argus's own words around them, and sessions typed in a terminal are called
    "Terminal" again.
- **Who answers Codex's questions.** Behind Argus, newer versions of Codex ask you, where a model would answer
  when Codex talks to OpenAI directly. The way back was described wrongly: "Approve for me" in `/permissions`
  counts for that one session. For all of them it is the line `approvals_reviewer = "auto_review"` at the top of
  `~/.codex/config.toml`, for one run `codex exec --approvals-reviewer auto-review` (in 0.160.0
  `codex exec --approve-for-me`). Argus never writes that line.
- **With Codex's memories switched on** (they are off by default), a new chat could go without any help from
  Argus for its whole life, because Codex reads an older conversation under the new one's name.
- **The cache holds in one more case**: when Argus ends or restarts while the model thinks.
- **Shorter output**: long logs of `docker`, `kubectl` and `journalctl` that have an id in every line are cut
  too and keep their errors; `docker`, `kubectl`, `curl`, `gh` and `terraform` are shortened in your own
  `codex exec` again, and in its agents; the note on code that exists already also reads a patch that the model
  writes in a script.
- **With several Codex installed in the usual folders**, Argus takes the one that a new terminal finds. One that
  you install where none was before is found within a minute. An update is noticed behind Volta, mise and pnpm too,
  within five minutes; a chat says when an update waits for running work.
- In `argus run` the model is told at once that it gets no more rights, as nobody is there to say yes. The check
  of `hooks.json` knows what 0.180.0 added. The Cache page and `argus report` say how to switch off two new tools
  that cost tokens.
- Argus answers Codex's question how to sign in to the graph tools (`/.well-known/…`) itself. It went to OpenAI.

**Not tried**: the Codex desktop app with this version, and OpenAI itself, as the tests ran against a stand-in.
In a company's ChatGPT workspace that has an address of its own, Codex does not use that address through Argus;
see "Limits" in the [README](README.md#10-limits).

## v0.5.0 (2026-12-25)

Develop with Codex in Argus.app itself, and let Argus decide when a long conversation is summarized.

- **Chats with Codex** (⌘2 in the app). Choose a project, say what to do, and watch Codex work: its commands,
  each edit with its diff, the plan, a summary of its thinking. When it needs something you did not allow, it
  asks and waits, also when one of its agents asks, and nothing counts as a yes by accident. You can send a
  message into work under way, stop it, go on another day, go on in a copy, and work in a git worktree of its
  own. The Codex CLI (0.160.0 or newer) does the work with its own sign-in and settings, so the same chat goes
  on in a terminal (`codex resume`) and the other way round. Every request goes through Argus, also when Codex's
  config does not name it, unless Codex's settings name another address, such as a company gateway.
- **What Codex may do in a chat** is one of four: "Read only", "Ask before changes", "Work in the folder", or
  what Codex's own settings say. When you allow a command for always, Codex runs it in every chat outside its
  sandbox; "Read only" keeps it in there all the same, and of the tools you allowed for always it runs only
  those that say that they only read, or that they only add something and reach nothing outside. Another choice
  counts from the next message on, for the agents of the chat too. When the rules of your company allow less
  than you picked, the chat says so. A project can bring settings of its own for Codex in `.codex`: programs
  that start with each chat, commands that run without a question. When you have not decided about it yet, a
  chat that may change files says what these settings do and waits for your choice: "Start without them", or
  "Trust this folder and start". No chat makes Codex trust a project by itself. On a Mac where your company sets
  what Codex may use, "Read only" and this last point can be different: [DESKTOP.md](docs/DESKTOP.md#4-chat)
  says how.
- **Commit, push and open a pull request** from a project's Review page, on your click and never without it.
  Argus still never merges and never forces a push. A commit takes what `git add -A` takes.
- **Only you can say yes.** A command that Codex runs in its sandbox reaches Argus when you gave it the network.
  On a Mac, Argus now refuses such a program the chats, the Board, the code reviews, the AI providers and the
  git buttons, so that it cannot answer the question about itself. Before, the Board, the reviews and the
  providers could be reached that way.
- **Argus sets the point at which Codex summarizes** a long conversation: 150,000 tokens. It puts the number
  into the list of models that Codex asks for through Argus; nothing is written into Codex's config, and a
  `model_auto_compact_token_limit` of yours still wins, there and in the `.codex/config.toml` of a project that
  Codex trusts. Another number, or "Leave it to Codex", is in Settings. With an API key Codex does not ask for
  that list, and a model that is not in it cannot get the limit this way: then it holds in Argus's own chats and
  issues, and elsewhere only from Codex's config. The number is worked out from prices and from how often
  sessions read things again; it is not a measured saving.
- **Long outputs that no rule knows are cut once** (`long_output`): more than 4,000 tokens that a program says
  while it works become about 2,500: the start, the end and, as far as there is room, what failed and why, other
  errors, and lines unlike all the others. All of it stays in a file that the last line names. Code, documents,
  diffs, JSON and the output of a command that names a secret (token, password, …) stay whole, and most long
  outputs are one of those: of 1,200 real ones from the work on Argus itself the rule cut one.
- **A document or log is no longer taken for a test run** because the result of one stands in it, when Codex
  reads it with `cat`, `sed`, `head`, `tail` or `less`. Argus could cut it to that result. A long plain log can
  still be cut by the rule above, with all of it in a file. What was cut before the update is sent again as it
  was, so no cache is lost.
- **What stands in the conversation already is not sent a second time** (`repeat_lines`): 20 or more lines in a
  row (at least 400 tokens of them) that an earlier output of the same request shows whole become one line that
  names the place. When a file is read again after an edit, only the changed part goes out. The same command
  again, or `ARGUS_RAW=1`, gives all of it, and after a compaction nothing points at what is gone.
- **Search results** put the lines that define what was searched for first and tests last, and are capped
  sooner: 3 other matches per file and 25 in all, from 40 matching lines on. A search with matches in one or two
  files only gets 60 lines, all for these files. The files left out are still named, up to about 1,000 tokens of
  names; then come their number and the command that lists them. When Argus cannot tell what was searched for,
  the cap stays as it was: 6 per file, 60 in all.
- **The map after a compaction** names what was made: the components, functions, types and tables of the files
  that Codex changed, with their lines, also those of earlier windows of the same conversation, then the files
  it read, who uses them, and their tests. At most 500 tokens. It is there so that Codex goes on with what
  exists instead of searching for it or writing it a second time. It goes to half of the compactions, by a coin,
  so that the page can say what it did. It was only counted before.
- **Thinking is shown**: its tokens, its share of the output and of the cost, and per message you type, and the
  comparison with held-out conversations has it as a fifth measure. A line that asks Codex to go by what its
  tools have shown, and not to go over a settled question again, goes to half of the new conversations as a
  test. Whether it helps is not known yet; that is why it is a test.
- **When OpenAI leaves out earlier thinking** because something before it changed, Argus counts it and says so.
- A conversation gets graph context again after a compaction. Six packs were the limit, and those that a
  compaction had taken away still counted.
- **A copy of a conversation keeps the provider's cache again** (a fork, an agent that starts with the history).
  Codex 0.160 gives the first items of a copy new ids, and Argus took it for another conversation: the copy went
  out as Codex has it, without what Argus had changed, and was read again as new from there on. It is also
  recognized when Argus restarted in between. In a chat that began with an older version, one cache miss stays.
- **The cache holds in two more cases.** What went out once now goes out the same after OpenAI refused a request
  that you had stopped while your next message was under way already, and after a restart of Argus when the
  answer before it broke off.
- The tokens that Argus says it kept out of requests count only for requests that OpenAI answered in full. An
  answer that breaks off, as when you stop Codex, says nothing about its input, so the share that Argus says it
  saved came out a little too high.
- After a compaction the graph tools give an answer whole again, instead of pointing at one that is gone.
- With Codex 0.165 or later, the first message of a chat got nothing from Argus, no template and no places from
  the graph, when a level of reasoning was picked for that chat. Codex sends such a level as an item of its own
  behind the message, and Argus took it for an earlier turn. A changed level is counted right too.
- The what-if tables weigh tokens with the price ratios of each session's own model. From GPT-6.1 on a cached
  token costs a twentieth of a new one, not a tenth.
- When an answer from OpenAI breaks off in the middle, Codex learns it at once and tries again. It used to wait
  for the rest until its own limit of five minutes.
- The names from before the rename (`lge`, `LGE_*`, `/lge/api/`) keep working until at least 0.7.0.
- Issues on the Board go through Argus also when Codex is not connected, unless Codex's settings name another
  address. They start also in a project whose own `.codex/config.toml` starts Argus's graph tools as a program:
  Codex refused that.
- Codex on the Board starts with the variables of your terminal, as in a chat: a company's gateway can take its
  key from one of them. Argus also finds a Codex that only your shell knows, from fnm, mise, asdf or pnpm.
- A project's Review page showed a file that was only taken out of git (`git rm --cached`) as changed instead of
  deleted, and a new file in a folder whose name differs from git's only in upper and lower case as in a folder
  of its own.
- When a test run fails in a form that `argus wrap` cannot read, a long output is cut like other long ones, and
  what looks like the reason of the failure stays in it. Before, a very long one was cut to the lines around
  words such as "error" and to its end, and the reason could be missing. A failure that Argus cannot read beside
  one that it can, such as a merge conflict after a type error, is shown too, also when the proxy and not `argus
  wrap` shortens the output.
- Before `argus wrap` runs a command, Argus asks your shell what your start files do with it. A program of the
  project could run at that moment, outside of Codex's sandbox, when `$PATH` led to its folder through a link or
  `..`. Argus now takes the project's folders off `$PATH` for this question, however they are written there.
- In a question of the app, such as "Delete this issue?", Return presses the button that has the focus, at first
  Cancel. It said yes also when Cancel had it. In "Post to GitHub", Return closed the window as if the review
  had been posted, but nothing was posted.
- What you write in a context of the Board stays until it is saved, you cancel it or you quit the app. It was
  gone when the engine could not save it, or when the dialog was closed.
- "Show the changes" of an issue on the Board opens the worktree of that issue. It opened the first one with
  changes, which could be another.
- **Newer versions of Codex.** Argus was compared with the public source of Codex 0.180.0; it was run with
  0.160.0. With the newer ones: a sign-in with an API key is seen; issues on the Board do not ask, as nobody is
  there to answer; a list of model providers that your company allows is respected, and when Argus is not in it,
  Argus says that Codex's requests do not go through Argus; what the Codex app or an editor adds to a message by
  itself is no longer cut as if a tool had said it; when Argus asks your shell (see above), no program of the
  project runs, also when a command starts in another folder than the chat; `argus wrap` leaves alone what runs
  on another computer; side chats (`/side`) are not among the sessions of a project; and an issue that failed
  says why, not what Codex warned of. These versions let a model answer Codex's questions by default when they
  talk to OpenAI directly. Behind Argus they ask you, and `argus codex connect` says so when it connects Codex.
- A link in an answer opens only web pages. One that names a file shows it in the Finder and never opens it,
  because opening a script could run it. What you read stays in its place while an answer grows.
- `scripts/install-macos.sh --uninstall --purge` keeps `~/.argus/worktrees` while work in it is not committed,
  and says so. It deleted that work before.

**What is different after the update.** Three things now send something new or change when Codex summarizes: the
limit of 150,000 tokens, the map (half of the compactions) and the line about thinking (half of the new
conversations). The limit is in Settings ("Leave it to Codex"), the other two are under Savings > Tests ("Off").
While a project's Review page is shown, `gh`, where you have it, asks GitHub for the branch's pull request. A
picture you paste into a chat is kept in `~/Library/Caches/io.github.f8fvwgzc.argus`; when you paste another
one, those older than 30 days are deleted. The keys in the app moved by one: Chat is ⌘2, Projects ⌘3, Live ⌘4,
Board ⌘5, Code review ⌘6.

**What nobody has measured yet:** what the limit, the two new rules and the new order of search results save in
live work, and whether Codex works as well with them. Worked out on 62 past Codex sessions of one Mac, all rules
together would have taken out 12% of what commands and tools gave Codex, about half of it by what is new here.
That is not 12% of the cost: most of the cost is history that is sent again.

## v0.4.1 (2026-12-24)

Argus takes the place of an older install, one of lge too, and keeps its port and its start at login.
Argus.app finds an engine on another port by itself.

- **An engine on another port than 8787 is found.** Without `--port` and `ARGUS_DAEMON`, `argus daemon`,
  `argus codex`, `argus install` and `argus update` go to the port of the daemon's last start, and
  Argus.app looks there by itself when nothing answers on 8787. Until now they knew another port only
  when Argus starts at login. An engine that somebody started in a terminal (`argus serve --port N`) is
  not found this way: give the commands `--port N`.
- **The install script takes over from what was there.** `scripts/install-macos.sh`, run again or over
  an install from before the rename (lge), stays on the port that Codex's config names or the daemon
  ran on last, and keeps the start at login, and the `--workspace` folders of an engine that runs or
  starts at login. It went back to port 8787, let an Argus that does not start at login index any
  folder again, and took lge's start at login away: Codex then had no model on the other port, or after
  the next login. `--workspace /` allows any folder again.
- The script no longer puts an older Argus over a newer one, and it keeps the program from before as
  `argus.prev`. When Argus moves to another port and nothing answers on the old one any more,
  `--connect-codex` points Codex to the new port without `--force`.
- **A failed update from a checkout brings the old engine back.** The script lets the engine it built
  do the exchange (`argus install`, as the app does): it runs once before the old one stops, it notices
  a port that another program has before anything changes, Ctrl-C does not end it halfway, and the old
  engine comes back when the new one does not start. In between Codex has no model: for a few seconds,
  or for about half a minute when the new engine does not answer.
- **Set up Argus is as careful**, because it runs the same `argus install`. The old engine now also comes
  back when macOS does not take the start at login, and with exactly the folders it had, and one that
  needs a moment to end is waited for.
- `argus install` and `argus update` keep `--workspace` folders with a space or an umlaut in their name,
  and `argus install` takes `--workspace`. The old engine still does the update to this version when you
  choose **Update now** or run `argus update apply`. Unless Argus starts at login, it does not pass on
  such names whole, and it looks for the engine only on port 8787. In these cases install the new app,
  whose Set up Argus updates the engine, or run `scripts/install-macos.sh` from a pulled checkout.
- `scripts/install-macos.sh --uninstall` says so when Codex's config still names the port of the engine
  that is gone, and it also stops one that was started by its name in a terminal.
- In the app, the Overview asks for its numbers again as soon as the engine is back. The pictures of the
  year could be missing for up to five minutes.
- **The stricter rules Apple asks for** (the hardened runtime) hold for every Argus.app now, so that
  they are tried before Apple checks one. Search keeps its full-text index under them, and the commands
  that `argus wrap` runs keep `DYLD_LIBRARY_PATH`.
- **`argus update` keeps the signature** the new engine came with. It put an anonymous one in its
  place, and a company's rule that knows Argus by its maker would no longer have fit. The update from
  0.4.0 is still made by the old engine: the app of a signed release notices that, and Set up Argus
  offers its own engine.
- **The start at login says that it belongs to Argus.app**, so that Login Items in System Settings can
  show Argus instead of the name of whoever signed it. macOS goes by it once a Developer ID has signed
  both. The entry is written when Set up Argus installs the engine or the start at login is switched
  on, not by **Update now**.
- **The release scripts can have Apple check the disk image.** Another Mac refuses Argus at first
  ("Apple could not verify…"), because Apple has not checked it. For a member of the Apple Developer
  Program the scripts could sign everything and send the image to Apple already. Now the app gets an
  answer of its own, the certificate is looked at before the long build, the result is checked as macOS
  will, and `--resume` goes on when Apple takes its time. So far this was tried only with a stand-in for
  Apple's service. [How](docs/DESKTOP.md#sign-and-notarize-a-release). Until a release says that Apple
  has checked it, Argus still needs **Open Anyway** once.
- The docs say what to do when a company's Mac refuses Argus: ask its IT.

## v0.4.0 (2026-12-23)

Codex reads a short version of what its commands print, the way RTK does it, from inside Argus.

- **`argus codex wrap on`** (in the app: the third step of Set up, or Settings > Codex) adds a hook to
  Codex's `hooks.json`. From then on Codex runs `argus wrap git log -20` where it would have run
  `git log -20`, and reads 710 tokens instead of 6,607. Test, lint and build runs, `git log`, `git
  status`, `git diff`, `ls -l`, `find`, `tree`, `ps`, container logs, JSON and lock files become
  shorter; the failures and warnings that Argus reads in a tool's output all stay. It also reaches
  the commands in code-mode scripts that the proxy cannot read. It is off until you turn it on, and
  `argus codex wrap off` or `argus codex disconnect` takes the hook out again, at once also for a
  session that is open.
- **One step is left to you.** Codex runs a new hook only after you trust it: Settings > Hooks in the
  Codex app, `/hooks` in a terminal. `argus codex status`, Set up and Settings say so until you have,
  and they name the file when a setting of yours or your company's keeps the hook from working.
- **Nothing is lost.** The last line of a shortened output names a file with all of it, readable only
  by you, for two days. The exit code is the command's own. `ARGUS_RAW=1` in front of a command asks
  for all of it, and `ARGUS_RAW=1 codex --no-daemon` starts a session without the wrapper.
- **Your rules hold.** A command that a rule of Codex's or your company's may be about, or that Codex
  wants to run outside its sandbox, is left as it is, and so is every command when Codex asks before
  each. File reads, pipes, installs and pushes are never touched, nor is a name that is a function or
  an alias of your shell. Other hooks of yours keep their place, and Codex keeps trusting them.
- **It is counted.** "Shortened before Codex" on the page and in `argus report`, the switch in the app,
  "Kept out of requests" and the app's "Tokens saved" have what it took out, measured against what
  Codex would have shown of each output.
- **`ARGUS_RAW=1` holds wherever it stands in a command**, also for those the proxy shortens as
  before: in a chain, in a line given to `bash -lc`, in a script that Argus cannot read, and for what
  the command prints after Codex's first look. A shortened output whose command Argus does not know
  now names this way back; the one it named, running the command again, did not work there.
- **Nothing is left out of what other tools give Codex**, such as those of an MCP server. Argus could
  shorten a long list of matches or a test run in it, and there was no way to ask for the rest.
- **Shortened test runs say more**, also those the proxy shortens as before. Lines that Argus does not
  read, such as what a test printed or why one was skipped, follow under `also printed:`. A Go test is
  named with its package, since two packages may have a test of the same name; Go's data races and
  time-outs, a crash under `go test -json`, and a pytest run that was stopped are failures, as they
  should have been. Runs that ask for coverage, benchmarks, durations or a list of tests are left
  whole, and so are a lock file with merge conflicts and what the steps of a `docker build` print.
- **Once, after the update:** a conversation that is open then and has a shortened test run in it, or
  a shortened list of matches from a script or another tool, is read again by the model without its
  cache, because these texts are new. After that the cache holds as before.
- **In the app** a long warning in Settings > Codex goes on in the next line instead of out of its box.
- **Uninstalling** says when Argus's hook could not be taken out of Codex, and `--purge` also deletes
  the kept outputs.
- The names from before the rename (`lge`, `LGE_*`, `/lge/api/`) keep working until at least 0.5.0.

## v0.3.3 (2026-12-22)

Argus on a company Mac: its calls get through a company network, connecting Codex says plainly
when it has no effect and gives back what it replaced, and rewriting what you type can be
switched off.

- **Company networks.** Every call Argus makes to the internet (Codex's requests to OpenAI, the
  update check, the model lists, the board and the Reviewer) trusts the certificates in the
  macOS keychain, also those a company adds for its own network, and goes through the Mac's
  HTTPS proxy setting when no proxy variable is set. Calls to the Mac itself never go through a
  proxy. `serve.log` and `argus status` say which certificates and which proxy are used; a
  password in a proxy address is never shown. Not read yet: PAC files and a proxy password kept
  in the Mac's settings. Restart Argus after the proxy setting changes, also after joining or
  leaving a VPN.
- **Codex says when Argus's line has no effect.** When Codex uses another provider than OpenAI's
  own (`model_provider` in `config.toml`, a profile, or settings a company puts in `/etc/codex`
  or in the Mac's managed preferences), its requests do not go through Argus. `argus codex
  status`, Set up and Settings now say so, and name where it is set, instead of "Connected".
  Connect then refuses unless you give `--force`. A company list of allowed MCP servers without
  `local_graph` is named too.
- **A replaced address comes back.** Set up asks before it replaces another `openai_base_url`,
  such as a company gateway. Connect keeps the replaced line in Argus's own lines, and
  disconnect puts it back as it was. The install script goes on when Codex's settings keep it
  from connecting. Connect from the app now registers the graph tools also when Codex was
  installed with npm (Homebrew or nvm): Argus runs it with its own folder first on PATH.
- **Rewriting what you type is a switch.** Settings has "Rewrite each request you type", on as
  before. Off, what you type is sent as you typed it; messages rewritten before keep their text,
  so the prompt cache stays whole. The test of reading several things in one step needs it on
  and says so.

## v0.3.2 (2026-12-21)

Argus now reads graph databases the way it reads SQL ones, and keeps what pgvector adds to
Postgres. A label of Neo4j, Memgraph, Kuzu or LadybugDB is the table `:Person`, a relationship
type the table `[:ACTED_IN]`, so `argus schema` and `argus ask` tell which labels there are and
which functions read and write them, before a coding agent makes one that is there already.

- **Files of Cypher are read.** `.cypher`, `.cyp`, and `.cql` when its text is Cypher (a Cassandra
  `.cql` stays as it was) are outlined, one section per statement, and are migrations or a whole
  schema by their names, as files of SQL are. Constraints, indexes (range, text, point, full-text,
  vector, with their settings), seed data in `CREATE` and `MERGE`, and Kuzu and LadybugDB
  `CREATE NODE TABLE` and `CREATE REL TABLE` describe the labels, their properties and keys, and the
  labels each relationship type joins. A data query with `$parameters` in such a file is no part of
  the schema.
- **Cypher in code links a function to the labels it reads and writes,** where the code gives it to
  the driver of a graph database: Python (neo4j, neomodel, py2neo, gqlalchemy, mgclient, kuzu,
  LadybugDB, FalkorDB, LangChain's `Neo4jGraph`), TypeScript and JavaScript (neo4j-driver,
  nest-neo4j, kuzu, LadybugDB, falkordb), Go (neo4j-go-driver, go-kuzu, go-ladybug), Rust (neo4rs,
  kuzu, lbug), Java and Kotlin (the Neo4j driver, also async and reactive, `Neo4jClient`,
  `Neo4jTemplate`, OGM's `Session`, `@Query`) and C# (Neo4j.Driver, Neo4jClient). A label in
  `CREATE` or `MERGE`, or on a variable that `SET`, `REMOVE` or `DELETE` changes, is written (also
  one that `WHERE n:L` asks of it), and variables follow Cypher's scopes. SQL beside it stays SQL;
  a sentence, a string no driver gets, and a label the program puts in give nothing.
- **Graph model classes are labels.** neomodel (also `DjangoNode`) and gqlalchemy classes in Python,
  Spring Data Neo4j (`@Node`, `@Relationship`, `@RelationshipProperties`) and Neo4j-OGM classes in
  Java and Kotlin are read with their properties, keys and relationships. `Person.nodes.get(...)`
  reads `:Person`, `Movie(...).save()` writes `:Movie`, and a Neo4j repository reads and writes the
  label of its class (before, a `CrudRepository` of a `@Node` class named a table that did not
  exist).
- **pgvector and the details of an index.** `argus schema` lists the extensions a database installs
  (`CREATE EXTENSION`, also in a string a migration runs, Prisma's `extensions`, Django's
  `VectorExtension()` and `CreateExtension`, node-pg-migrate's `pgm.createExtension`) and, for each
  index, its method, the operator class of each column and its settings
  (`using hnsw (vector_cosine_ops) with m = 16, ef_construction = 64`), from SQL and from Prisma,
  Drizzle, SQLAlchemy, Alembic, Django and sea-orm. Vector columns have their PostgreSQL types
  (`vector(1536)`, `halfvec`, `sparsevec`, `bit`) in SQLAlchemy (also Alembic's `alter_column`),
  SQLModel, Django, sea-orm and Hibernate (`@JdbcTypeCode(SqlTypes.VECTOR)` with
  `@Array(length = n)`). Two indexes on the same columns with another method or operator class are
  two.
- A Neo4j index statement in a driver string (`CREATE INDEX ON :User(name)`) is no longer read as
  SQL.
- Not read yet: Gremlin, ArangoDB, Apache AGE's `cypher()` inside SQL, GraphQL schemas, Redis,
  MongoDB and vector databases.
- Every graph is read again once, because the rules changed.

## v0.3.1 (2026-12-21)

Argus now reads `go.work`, so a call into another module of a Go workspace is certain again. The
modules that are built together, and the folder of each import, are worked out as `go` does it,
and where `go` would refuse to build, nothing there is called certain. This also changes a few
answers in Go repositories without a `go.work`, listed below.

- **Go workspaces: `go.work` is read.** The modules that `go` builds together are worked out as
  `go` does it in the folder of a file's module: the nearest `go.work` at or above that folder
  joins the modules that its `use` lines name, when it names this one. A call into one of them is
  certain again, where 0.3.0 made it a *maybe*. The `replace` lines are taken in `go`'s order:
  those of the `go.work` first, then those of its modules in the order of the `use` lines, the last
  module with a line winning, and of each file a line for the selected version before one for
  every version. Where `go` refuses to build a module (the nearest `go.work` does not name it,
  names a folder twice, one that is no module of the repository or two modules with one path,
  replaces one of its own modules at every version, says an older Go than one of them, has a line
  that `go` refuses, or its modules take one path from two places), no call in that module is
  certain.
- **`go.mod` and `go.work` are read as `go` reads them.** Words, quotes, comments and blocks follow
  `go`'s own rules, so a file that `go` refuses is no longer half read. Three kinds of refusal are
  told apart: of every module; only of a module that `go` runs in; and a `godebug` setting, which
  `go` checks only without a `go.work` (the settings, and those that Go removed, are the ones of
  Go 1.27.4). Versions of Go are compared as `go` compares them, so `1.22` is older than `1.22.0`.
- **Go, also without a `go.work`, now follows `go` more closely.** Each of these makes a call a
  *maybe* or no link where 0.3.0 made it certain, because `go` would not build it that way: a
  package that two modules of the build hold; a folder below the module that has a `go.mod` of
  its own; a `replace` line whose folder has no `go.mod`; a `replace` line for a path that the
  module does not require; a `replace` line for one version when that version is not the one
  selected; a module that requires one path in two versions or excludes the version it requires;
  a module taken from the repository that needs a newer Go, or a newer version of something the
  module requires (`go` asks to update `go.mod` first); a `go.mod` without a `module` line or with
  two; an import path with `..` in it; and a package with `internal` in its path, imported from
  outside the folder in front of `internal`. The version that `go` selects is now worked out from
  what the modules of the repository require. Below Go 1.17 a path that a module of the build
  requires is in the build too, as in `go`. A module's own path goes before a `replace` line for
  that path, as in `go`. The list of standard packages is the full one of Go 1.27.4.
- **More of `go`'s own checks.** A call is no longer certain where `go` refuses: a folder whose
  files `go` builds on none or only some of Linux, macOS and Windows (build constraints and file
  names are read; `//go:build ignore` beside a package is fine), or whose files name two
  packages; a file whose name starts with `_`; an import path with a name Windows keeps (`aux`),
  `~1`, a space or `all`; an import that may also be a folder of Go itself in another case; a
  `Go.mod` written in another case; a requirement whose version does not fit `/vN` or gopkg.in
  `.vN` (now read right: `gopkg.in/yaml.v3`, `+incompatible`); a `toolchain` or `go` line that
  `go` would rewrite; a module or `tool` path `go` refuses; one folder for two paths; and lines of
  two workspace modules that take any required version from two places. What a main module
  excludes is dropped from every `go.mod` of the build, and a newer Go of a module taken from the
  repository matters only from Go 1.21 on. A `go.mod` or `go.work` that a `.gitignore` leaves out
  is read, as `go` reads it.
- **Build constraints, cgo and file names as `go` reads them.** The `//go:build` and `// +build`
  lines are read with `go`'s own parser, its errors and limits included, and a package is checked
  with cgo on and off. A package needs to be importable only where `go` builds the file that
  imports it, so a call from Linux-only code into a Linux-only package is certain. Where `go`
  refuses the package (a constraint it cannot read, two `//go:build` lines, a file without a
  package line, a test that uses cgo, a file name that starts with a sign, a test package with
  another name, C or C++ code beside it where no file uses cgo) nothing in it is certain; a
  `goexperiment` tag makes a file not certain.
- **The head of every Go file as `go` reads it.** `go` reads the package line and the imports of
  every file before its name or build constraint, and refuses the package on every system for a
  file it cannot read there. That head is now read with a port of `go`'s own reader and parser: a
  NUL byte, bytes that are no UTF-8, a mark of the byte order further in, a form feed, a bad
  escape, an import path `go` refuses, a `;` in front of the package line or no package line at
  all make nothing in the package certain, whatever the file's name says. So do a file marked
  `//go:binary-only-package`, a `#cgo` line `go` cannot read (with cgo on or off, where the line
  counts), and two file names that differ only in case. Where cgo is on, `#cgo` flags other than
  a few common ones, and folders that `${SRCDIR}` names, make a file not certain, as `go` checks
  them when it builds. A file that embeds files is not certain where it is built. A `//go:build`
  tag beyond ASCII is not certain (`go` takes letters and digits of any language, and `²` and `Ⅻ`
  are none). A file of the package `documentation` no longer counts as a cgo test. Objective-C
  (`.m`) is treated like C, and with cgo off C, C++ and Objective-C code beside a package no
  longer makes it uncertain: `go` drops it there.
- **The workspace graph as `go` loads it.** A workspace loads the selected version of a module
  again where one of its modules requires an older one, and reads the `go.mod` of each version
  that the selected one requires, until nothing new is reached. Versions that only such a load
  reaches now count.
- **`gopkg.in` versions in the old `-gopkgin-` form**, which `go` reads differently in a module it
  runs in than in one that another requires, are refused where they could differ.
- **More of `go`'s refusals.** Import paths in a `vendor` folder, paths with a part that starts
  with a sign, and `go`, `type` and `C` are no folders. A `retract` line, or a module on the right
  of a `replace` line, whose version does not fit its path; a requirement of `go` or `toolchain`
  (only without a `go.work`); and a `go.mod` or `go.work` in UTF-16 are refused as `go` refuses
  them. In a workspace, folders
  of `go.mod` lines are written from the `go.work` before they are compared, versions that a
  dependency requires are checked for two places too, and a module of the graph in a folder
  outside of the repository makes nothing certain (also below Go 1.17 alone). A workspace module
  may exclude what it requires.
- **The same code across Go workspace modules.** The check for code that exists already counts
  the modules of one `go.work` as able to use each other, as they can without a `require` line.
- `go.work.sum` is a lock file in reviews, like `go.sum`.
- Every graph is read again once, because the rules changed.

## v0.3.0 (2026-12-21)

Argus can now notice when Codex adds a table or writes a function that the project has already,
and the app shows the tables and a flame graph of a project. These notes are only counted as
installed (`shadow`): nothing new is sent to the model unless you turn them on. The Reviewer
agent does get the closest tables and functions there were for what a change adds. No saving of
tokens is claimed for this version. On the 22 projects that were held back while the rules were
written, the numbers are those of 0.2.0 with one call more found as certain: 881 of 1,138 calls
are found, 696 of them as certain, and 2 lead to a wrong function.

- **Fewer certain links where other code may run.** A function written more than once under one
  name (Java and C# overloads, several `impl From` in Rust, `cfg` variants) is now a *maybe*, since
  which one runs is not worked out. Inside Kotlin's `apply`, `with` and `run`, a bare name or `this`
  is no longer taken for the enclosing class. In Python a function's `->` type is used only when its
  decorators are known to keep the result, an assignment in `__init__` of another class wins over
  the class's annotation, and a class with its own `__new__` gives no link. A type parameter of a Go
  method's receiver hides a package type of the same name. A class that keeps an interface's default
  method counts as an implementation, so a call behind an interface with two implementations is not
  said to run one of them. A value of a class that can be made runs what that class has: a second
  link to a subclass comes only from an interface or an abstract type, and a `super` call gets none.
- **Rust calls through `super::`, a renamed re-export and `Deref` are linked again.** `super::` is a
  module, not a base class. A name that a crate re-exports under another name (`pub use X as Y`)
  and a method missing on a type with `Deref` are a *maybe* by name, as before 0.2.0, instead of
  being counted as a call into a library.
- **The calls of a large repository are worked out faster.** The resolver asks once what a type has
  under a name. On the largest repository checked (Rust) it takes about 4 s instead of 11 s; the
  links are the same byte for byte.
- **Notes do not hold up a request.** The schema of a project and the comparison of functions, for
  the notes about tables and code, are worked out beside the requests. A request takes what is
  ready. One whose note may be sent waits for it at most 50 ms, as before. A request that brings an
  edit, or ends with a message of the user, does not wait for the functions at all, as a copied
  function is told only behind a later output. In a small made-up project, with `duplicate_notes`
  on, the request that brought such an edit took a median of 57.7 ms longer than with it off; now
  2.9 ms (8 runs each), and the note still goes out with the next request. A request whose note is
  not sent (`shadow`, as installed) does not wait at all. So in `shadow` a new table or function is
  counted when the work for the newest index is done: in a small project with the request after
  the edit; in a project of 1,004 files whose index takes about 7 seconds after each edit, 5 to 12
  requests later, or not before the conversation ends. The `shadow` counts are lower there than
  what `on` would send. The detail of the counts says how long a request waited at most. A note
  that is sent keeps its bytes as before.
- **A note about tables names fewer of them.** An old table is only named when it has a word of the
  new table's name, or a whole column of it that is not a key (`account_id`). A shared key alone
  named tables that hold quite different things. In the migrations of a few real projects this
  left out 20 of 55 tables, and 7 of 24 notes named none. The note stays in `shadow`.
- **A new worktree inside a checkout does not hold up the first request.** That request goes
  without a graph, and the requests after the worktree's first index have it. Before, it waited
  for that index up to 10 seconds. A graph tool call still waits.
- **Notes about code written twice say only what is so.** A function that an edit only exports,
  renames or retypes is not new. When one change writes both functions, the note says that both are
  new and does not tell Codex to keep either. Files of a worktree inside the checkout and files that
  git ignores are not compared. Python services with their own `requirements.txt`, helpers for
  tests, files whose first comment says they are generated or a copy, and functions of a Rust
  program in `src/bin/` are left out or said to be apart. Code that differs only in nesting, in
  which quote it uses or in its decorators is no longer "the same code". "Used by" also counts the
  files that perhaps use it, and a type named with its package is the same type as without it.
- **Notes stay as they were sent.** A note whose answer never ended, because the daemon stopped,
  goes out again with the same bytes after the restart. A table whose name holds line breaks is
  still one line of the note, also when the break is Unicode's line or paragraph separator, and a
  file or function whose name holds such a break is left out of the map after a compaction. A
  table of a second database is new even when the first one has a table of that name.
- **Answers say why there is none.** `argus schema`, `argus same` and `argus ask` say when the
  daemon cannot be reached from a sandbox (as when Codex runs them), and not that the folder has no
  graph. A listed folder that was deleted or moved is said to be gone, in the app too. The text of
  an older profile names the newer one that a message about speed gets instead. Rank and community
  of a function that lost all its links go back to none.
- **Find repeated code**: `argus same` lists functions of the changed files that are, word for word
  or nearly, a function the repository has, with file, line and what differs. `argus same PATH` does it for
  a file or a folder, `argus same --all` for the whole repository, and programs use
  `POST /argus/api/same`. The answer says what was compared and how many pairs were left out for which
  reason. No model is asked, and the command sends nothing to Codex. It finds copies; a function that
  does the same in other words is not found, and neither is a short one in a project of a few functions.
- **The Reviewer gets candidates for repeated code**: for each function and table that a change adds, the
  three closest ones there were, with file and line. They are given to be judged and not as findings.
  This makes the first message of a review longer, by at most 14 KB. Whether it leads to better
  findings is not measured.
- **Tables that exist already** (`table_notes`, "shadow" by default). When Codex has just added a
  table, in a migration, a schema file or a model class of any stack Argus reads, Argus works out
  which old tables are closest to it by the words of names and columns. With "Test" or "On" it names
  them, with their columns and places, right behind the edit. At the first look at a file of the
  database it names all tables. By default this is only counted and nothing is sent. The list is an
  order and no verdict: it does not say that two tables hold the same.
- **Code that exists already** (`duplicate_notes`, "shadow" by default). The same for a function that a
  patch wrote a second time: both places, once the edit is done. A function that is moved in two
  patches is not told, one that is only alike is counted and never sent. For this Argus reads the code
  files of a project once after Codex's first patch there, beside the conversation, also while nothing
  is sent: 13 seconds for 7,000 files on a busy Mac. "Off" stops that.
- Both count what became of it, sent or not: whether the new table or function is gone by the last
  request, whether it calls the old one, whether an old table was changed. That says what happened and
  not why, and no effect is claimed yet. At most 220 tokens a note and three notes in a conversation.
- **Tables and a flame graph in the app.** A project has two more tabs. **Tables** shows the databases
  its files describe: the tables, one table with its columns, keys, classes and the code that reads and
  writes it, and a diagram of the foreign keys, solid where declared and dashed where guessed. It shows what
  the files say; it opens no database and changes nothing. **Flame graph** imports a profile you recorded
  and shows where the time went, with zoom, search and the functions with the most own time. It does not
  start a profiler, and it does not compare two runs. Both need an Argus of this version; with an older one
  the page says so. New endpoint: `GET /argus/api/profiles/<id>/calls`.
- The app's Savings page has the switches for "Where the time goes", "Tables that exist already" and "Code that
  exists already" under Tests, each as soon as Argus sends its setting, with what was counted so far.
- When a review is checked, the line about names that are not in the version under review now also
  says how many names were not looked at, when a text has more than the 40 that are checked: under
  the finding, under the verdict and in the total.
- **A worktree has a graph of its own.** The files of a git worktree or a clone inside an indexed
  checkout are no longer in the graph of that checkout, where every name was there twice. A Codex
  session in it gets its own graph, as in any other repository. A submodule still belongs to the
  checkout around it. In the proxy, the graph of a new worktree starts from a copy of the main
  checkout's when fewer than a quarter of the files differ, and is the same as a first index. On the
  source of Codex (7,903 files, 60 of them different) that took 12 to 14 seconds in place of 47 to
  54, each measured three times on a Mac that was building other programs meanwhile. `argus index` in a
  worktree reads every file the first time, as before.
- **Go calls follow the imports.** With a `go.mod`, a call through a package of the same repository
  is certain, and a call through a package of the standard library or of another repository
  (`httptest.NewServer`) is no longer linked to a function of that name in your code. `replace`
  with a folder, renamed, dot and blank imports are read; `go.work` is not, so a call into another
  module of a Go workspace is a *maybe* (0.2.0 guessed it as certain). In one repository of 666
  Go files 1,173 calls became certain and 253 wrong guesses went away; that was measured before
  this work was joined with 0.2.0.
- The type of a value that Go code names after a package (`store.Store`), and so a call on that
  value, is looked up in the folder that `go.mod` gives the import, also through a `replace` line.
  0.2.0 guessed that folder from the imports; it still does where no `go.mod` covers the file.
  Every graph is read again once, because the rules changed.
- `argus ask ... | head -1` ends quietly. Before, a command whose output was closed early ended with
  an error message of Rust.

## v0.2.0 (2026-12-21)

Argus can now say whether it saves on your own conversations, and can test two ideas that may
save more. Nothing new is sent to the model by default: you start a test yourself. No saving
of either idea is measured yet.

- **Does Argus save?** (the page's Savings tab, `argus report`, `proof` in the status JSON)
  compares the conversations with Argus with the held-out ones: cost per message you type, cost
  per request, requests per message and tool output per request, each difference with its 95%
  interval, and one sentence that says what is proven and what is not. A conversation counts
  once with its copies and sub-agents, and only against conversations on the same model that
  started under the same share held out. Short conversations count too; only the two numbers per
  request need at least 10 requests. Before there are 10 conversations in each group it gives no
  difference, and when it can tell, it says about how many are needed. Conversations recorded by
  0.1.0 or older are left out: they do not say which sub-agents belong together. It replaces the
  medians per session on the page; the status still has `holdout` for older apps.
- The setting behind it is called "Share held out" everywhere (`holdout_share`, as before). A
  held-out conversation goes out without Argus's shortened outputs, packs and notes. The templates
  for your requests are used in both groups.
- The same card says what Argus removed and added in the last 30 days, weighed as the provider
  bills cached and other tokens. That is calculated, not measured, and the card says what it
  leaves out.
- **The templates for your requests are counted.** Argus puts what you type into a template, and
  those tokens were in no number before. They are now in what Argus added: per session, in the
  totals, in the calculated saving and in the app. So a net number can be lower than before, and
  it is the more honest one. Conversations that an older version recorded or began do not count
  them all. As long as there is one of these in the last 30 days, the page, the report and the app
  say how many, and that the real saving is smaller. The card "Packs sent" is now "Added to
  requests".
- **Map after a compaction** (`working_map`, "Measure" by default). After Codex shortens a
  conversation, Argus counts which files Codex reads again and what it searches for in the next
  20 requests. With "Test", half of the compactions get a map of the files worked on before (at
  most 10 files and 500 tokens, from the graph, no file contents) right behind Codex's
  summary, and the page compares the two halves. The map saves only when it spares more tokens than
  it adds itself. With "Measure" the map is built and counted and nothing is sent.
- **Read several things in one step** (`batch_reads`, off by default). With "Test", half of the
  new conversations get one line after the first message that asks Codex to put related reads
  into one step. It is the same idea as the line of `argus init --batch`, in other words, and a
  conversation that has that one gets no second.
- Both notes are decided once, go out with the same bytes on every later request, also after a
  restart of the daemon, and are never sent to a held-out conversation, to one of Codex's
  background requests, or with "Add graph context" off. A test that is chosen while that setting
  is off says that nothing is sent.
- `argus usage compact-whatif` and the block on the page count what Codex reads again after a
  compaction, as each session itself shows it (`--rework-tokens` sets a number instead), look at
  sessions from 60,000 input tokens per request on average (before: 150,000), and try a limit of
  120,000 too. `argus usage trim-whatif` looks at the same sessions. The page shows the block as
  soon as there is such a session.
- The app's panel says "Saved in today's sessions": a session counts whole, also with what it
  saved on the days before. A long number in a row of numbers, such as "Tokens not cached", is no
  longer cut in a small window.
- Going back to 0.1.0 is possible, and costs one cache miss for each open conversation that has a
  note (a map or the line): 0.1.0 does not know the note and sends the conversation without it.
  The usage log keeps the form that 0.1.0 reads. The graphs do not: 0.1.0 needs them made again.

Answers from the graph are more often right, and they say how sure they are. This is for correct
answers; it is no promise of fewer tokens. Guide: `docs/ONTOLOGY.md`.

- **Ask the code**: `argus ask "who calls create_order"`, and a tab in the app's ⌘K panel. Questions
  of 14 fixed forms are answered from the graph with file and line, without a model. What is certain,
  what is a guess and what is not known stand apart, a fact that follows from several links shows
  them, and a question that fits no form is not answered. A git worktree or a clone inside an
  indexed checkout is never answered for from that checkout's graph. New endpoints:
  `POST /argus/api/ask` and `GET /argus/api/ask/forms`.
- A call to Argus's own API with a body that is too long (over 1 MB) or no valid JSON is refused with
  that reason. Before, it was read as an empty one.
- **Fewer wrong links in the graph.** Of the calls matched by name alone, 7.2% are wrong in a sample
  of 180 read one by one (before: 41%). Python and JavaScript no longer call each other by name,
  production code no longer "calls" a test, names of a language's standard library are not matched on
  an object of unknown type, and a help text is no longer read as SQL. A parameter, a local
  variable or an import is no longer taken for a function of the same name elsewhere in the file.
  Two services that name the same table are linked by a guess, not a certain link, unless one
  imports the other. A Python module is not taken from a copy in another folder, and
  `import platform` is not a `platform.py` somewhere in the repository.
- **Calls on an object lead to the right class**, in Java, Kotlin, C#, Go, Python, TypeScript,
  JavaScript and Rust. Where the source writes the type (`private final OwnerMapper mapper`, a
  parameter, a variable, what a function returns), `mapper.map(x)` goes to the `map` of that class,
  also when ten classes have one. Before, it was a guess by name or had no known target. A call on an
  object of a library is no longer taken for a function of yours with the same name. Behind an
  interface with one implementation, the one that runs is named too, as a *maybe*.
  Checked on 22 projects that were not looked at while the rules were written, against a list of
  1,138 calls made by reading their code: 881 are found (before: 726), 695 of them as certain
  (before: 430); of 418 calls on an object, 266 (before: 178). 2 lead to a wrong function (before: 4), and 36 of 390 calls into a
  library are still linked to a function of the repository (before: 46).
  The types themselves are for this only: they are in no search, no pack and nothing that is sent.
- Java, Kotlin, C# and Rust: which class extends or implements which is in the graph, with the
  class of the right package when two have the same name.
- **Every table of the database is in the graph**, with its columns, keys, checks, indexes and the
  code that reads and writes it: `argus schema`, `argus schema orders`, and `POST /argus/api/schema`.
  It is worked out from migrations, schema files and model classes, in the order they run: SQL,
  Prisma, Alembic, Django, SQLAlchemy, Knex, Sequelize, TypeORM, Drizzle, JPA, Exposed, Entity
  Framework Core, GORM, diesel, sea-orm and more. No database is opened. What may be different in the
  real one is marked, and what could not be read is named. A view, and a table that was renamed or
  dropped, is named as that, and a class with columns its table does not have is reported.
- **Calls on repositories and models count as reads and writes**: `owners.save(owner)`,
  `Plant.objects.filter()`, `session.add(order)`, `this.leaves.find()`, `knex("boats").insert()`.
  SQL that is only data, such as a text in a test, is no certain use of a table any more, and a
  Python module of the standard library is no longer taken for a file of the same name.
- Argus starts again after it was stopped in the middle of a write. When the end of its usage log
  cannot be read, it keeps a copy of that log as `usage.lbug.wal.damaged`, goes on with what was
  written before, and says so.
- **Rust, Go, Java, Kotlin and C# have routes, tables and queues too**, for the usual frameworks, so
  questions about endpoints and data are answered there as well.
- A table keeps its schema: `auth.users` and `public.users` are two tables. A table that only another
  service describes is linked by a guess, also when it is the only one of that name.
- The first `argus index` after the update reads every file again, once. With many files it takes as
  long as the first one did. `argus index --force` does that at any time.
- **More of who uses a table in Rust projects.** SQL that is given to a function of the project itself
  (`db.execute("INSERT INTO books ...")`) is read too, as a *maybe*, also inside `println!` and other
  macros. It is certain only when that function is in the same file and hands it to a known database
  crate. SQL for a crate that Argus does not know is a *maybe* too. Table names that go through a
  helper (`self.table("books")`), a loop over a written list, the fields of a struct that holds the
  names (`tables.books`) or a function that returns the query are a *maybe*, and only for a table that
  a file describes. SQL that a macro of the file writes is read. A schema that the file spells out is put
  in front of the table (`auth.users`), and one that is put in when the program runs no longer hides
  the table behind it.
- **The same in Python projects.** Table names that go through a helper (`f"UPDATE {table('books')}
  ..."`, also with `.format` and `%`), a variable, a field, a constant of a class or a loop over a
  written list are read, as a *maybe* and only for a table that a file describes. SQL that a function of
  another file gets (`execute_with_retry(conn, "...")`) is read as a *maybe*. In a file that imports no
  database library, `cur.execute("...")` is certain only when a file describes the table. The text of a log line or an error message is no use of a table.
- **SQLAlchemy says more about its tables**: `select(Order.id)` and `select(func.max(Order.total))` read
  the table of `Order`. Which class an object has is also known when a session loads it
  (`await db.get(Order, key)`, `(await db.scalars(select(Order))).all()`), so `db.delete(order)` is a
  write, as a *maybe*, and so is a new value of a loaded object (`order.state = "closed"`).
- **Classes and migrations in two folders are one database**, when Alembic's `env.py` imports the classes;
  when only the names of the tables agree, it is a *maybe*. Before, each table was there twice and every
  use was a *maybe*. Two services whose tables have other columns, or that make their tables themselves,
  stay two.
- **Routes of FastAPI, Starlette and Flask have their whole path**: with the prefix of `include_router`,
  `register_blueprint`, `app.mount` and `Mount`, through several files, also when a module takes the
  router of another one under a name of its own (`router = agents.router`). Before, only the prefix that
  a router has itself was read, and a path without the other ones was called certain. The path of an
  `APIRouter` or a `Blueprint` that nothing is seen to put into an application is a *maybe* now. Routes
  in `Route(...)` and `add_api_route(...)` are new. A route that only a test registers no longer counts
  as the one that the program calls.
- `CREATE TABLE` in a Python or TypeScript string that is only compared, printed or the message of an
  error no longer makes a table.
- **Tables behind the fields of a model.** In Go, a query of GORM that loads related rows
  (`Preload("Author.Person")`, `Joins("Author")`, `Association("Tags")`) uses their tables too, with
  the table between them, also when the models are in another package. In C#, so does a query of
  Entity Framework (`Include(o => o.Lines).ThenInclude(l => l.Product)`,
  `Where(o => o.Buyer.Name == name)`, `Entry(order).Collection(o => o.Lines).Load()`).
- **Users and roles of ASP.NET Core Identity.** `IdentityDbContext<AppUser>` has their tables, and
  `UserManager<AppUser>`, `SignInManager<AppUser>` and `RoleManager<AppRole>` read and write them.
- **Repositories of a project that lies in the packages of Spring itself**
  (`org.springframework.samples`) are no longer taken for classes of the library.
- **Routes of Next.js and SvelteKit** are found: `app/**/route.ts`, `pages/api/**` and
  `+server.ts`, with the path the folders make, in every project of a monorepo, and the requests
  that go to them. A folder `app` of another program gives none. When two projects have the same
  route, a request goes to the one it is written in. `docs/ONTOLOGY.md` says what is not read
  (rewrites, middleware, server actions, pages).
- **Requests to another host** are no longer shown as requests to the repository's own endpoint. A
  request to `https://api.example.com/v1/models` is listed as open when a route has the same path,
  in every language. The address in `useSWR("/api/books", fetcher)` counts as a request, as a
  *maybe*. An answer about the callers of an endpoint says which requests are not read.
- `argus ask "who calls POST /orders"` also finds an endpoint for any method, and "which endpoints
  use X" says that X handles the endpoint, not the other way round.
- **Routes of utoipa-axum** are found when the handlers are in other files than the router, with all
  prefixes. A documented handler that no router names is no longer listed as a route. Paths of Rust
  modules (`api::books::router`) are followed to their file, so more routes of axum, actix-web and
  rocket have their prefix and are certain. A route whose router cannot be followed, or that nobody
  calls, is a *maybe*.
- **Where the time goes** (`argus profile import`, `profile_notes`, "shadow" by default): a recorded
  profile is tied to your functions, and Codex can get the list when you ask it to make something
  faster. By default this is only counted and nothing is sent.
- **Reviews are checked.** Argus looks up the files, lines and names that a finding, a summary or an
  answer mentions. What is not in the version under review is marked, with a total over all reviews.
  Only you see it: the model is not told, and no finding is dropped.
- `argus impact` and `argus trace` take `--why NAME` and show the links that lead to that result. The
  impact of a table now names the code that writes it too, and calls that carry a name but have no
  known target are counted. The lists are grouped by file and shorter.

## v0.1.0 (2026-12-19)

lge (token-reasoner, the Local Graph Intelligence Engine) is now **Argus**. The command
is `argus`, the crates are `argus-*`, and the repository is github.com/f8fvwgzc/argus.
Nothing needs to change on your side: every old name keeps working until at least 0.4.0.

- The command: `argus`. The installer keeps the `lge` binary it finds as
  `~/.local/bin/lge.prev` (to go back to), puts a link `~/.local/bin/lge -> argus`, and
  Docker images have `/usr/local/bin/lge`; started as `lge`, it prints a one-line notice on
  stderr and runs as usual (stdout stays clean for `lge mcp`).
- Environment: `ARGUS_HOST`, `ARGUS_PORT`, `ARGUS_HOME`, `ARGUS_WORKSPACE`,
  `ARGUS_CODEX_HOME`, `ARGUS_UPSTREAM_API`, `ARGUS_UPSTREAM_CHATGPT` and `ARGUS_DAEMON`. Each
  `LGE_*` name is still read when the new one is not set, with one warning on stderr.
- The data folder: `~/.argus`. `argus serve` moves `~/.lge` there on start, in one rename of
  the whole folder (every database with its write-ahead log), and leaves a link `~/.lge ->
  .argus`, so old paths (an old LaunchAgent's log, scripts, the old uninstaller) keep
  working. Nothing is copied and deleted. The move is refused, and the daemon serves from
  `~/.lge` as it is, while a daemon answers at the address, while `lsof` lists another
  process with a file there open, or while another move runs (`~/.argus.migrating`). A
  data folder given with `--data-dir`, `ARGUS_HOME` or `LGE_HOME` (Docker's `/data`) is never
  moved. `argus migrate [--dry-run] [--json]` does the same on demand. Other commands read
  `~/.argus`, or `~/.lge` until it moved. The prompt templates' record of defaults is now
  `prompts/.argus-defaults` (an `.lge-defaults` is read and renamed).
- A repository's folder: `.argus` (graph and pages). An existing `.lge` is used while no
  `.argus` exists, with a hint to `git mv .lge .argus`; it is never moved for you. The
  config file: `argus.toml`, and `lge.toml` while no `argus.toml` exists.
- The page and its API: `/argus/api/`. `/lge/api/` answers the same. An unknown path under
  either is a 400 "no such endpoint", never sent on to the provider. `/health` now says
  `{"ok":true,"name":"argus","version":...,"api":"/argus/api"}`; `argus report` and `argus ab`
  ask it which prefix to use, and use `/lge/api/` with a daemon from before the rename.
- JSON fields with the old name in them have neutral names, read under the old ones too:
  `proxy_breaks` and `first_proxy_break_item` (prefix counters), `proxy_added_tokens` and
  `proxy_removed_tokens` (traces, A/B results), `proxy_changed_bytes` and
  `proxy_unchanged_bytes` (guardian splits). The status JSON and the traces carry both the
  old and the new keys for this release.
  The causes of cache breaks that v0.0.21 stored as `lge: ...` are read and
  counted as `argus: ...`.
- What the model sees: notes in shortened outputs now start with `argus:` and packs are
  framed by `<argus_context>`, in conversations that start after the update. A
  conversation started before keeps `lge:` and `<lge_context>` byte for byte, after a
  restart too, so its prompt cache holds: its ledger records which name it started with.
  Both are recognised wherever they are read. `ARGUS_RAW=1` asks for an output whole, and
  `LGE_RAW=1` still does.
- AGENTS.md and the terse-replies skill: written with `argus` markers (`<!-- argus:start -->`,
  `argus:terse-replies`); a block or skill written under the old markers is recognised and
  replaced in place by `argus init`, and removed by `argus init --terse=off`. The AGENTS.md
  block and the skill are 2 tokens longer.
- MCP: the server key stays `local_graph` and the ten tool names stay as they were, so no
  conversation's tools change; the server now names itself `argus`.
- Memory: a fact belongs to the project. What is stored from one worktree is known in every
  other checkout of the same repository, with the branch it was learned on; before, it stayed
  in the graph of that worktree.
- MCP: each tool now says what it does (`annotations`: nine only read, `retain_memory` adds
  to Argus's own memory). Without that, `codex exec` refused all ten, as nobody is there to
  be asked.
- macOS install: the LaunchAgent is `io.github.f8fvwgzc.argus.daemon` (the old
  `dev.lge.daemon` is booted out and removed), with absolute paths and its log in
  `~/.argus/serve.log`. The Codex config comment says Argus (the old comment is recognised
  when disconnecting), and a new backup is `config.toml.before-argus`; an existing
  `config.toml.before-lge` is kept and used instead.
- Docker: the image runs `argus serve` with `ARGUS_*` variables. The compose service is
  `argus`; the data volume keeps its name (`<project>_lge-data`). Run
  `docker compose up -d --build --remove-orphans` once to replace the old `lge` container.
- A/B work folders are `argus-ab-*`; clean-up also removes copies named `lge-ab-*`.
- The workspace is not published to crates.io (`publish = false`), and the `desktop/`
  folder is outside the workspace.

Also new in 0.1.0:

- **Argus.app, the desktop app** (`desktop/`, a separate Cargo workspace on GPUI pinned to
  its own Rust version; guide in docs/DESKTOP.md). A menu-bar eye icon opens a panel with the
  proxy's state and Start / Stop, the tokens kept out of requests today, the most recently
  active projects and an update badge; right-click opens a menu with the same commands. The main
  window looks and works like [Wake](https://github.com/iAmCorey/Wake) (MIT, see
  THIRD_PARTY_NOTICES.md), with colours of its own: a sidebar whose icons change what it
  lists, a list beside it, the page, buttons to hide the sidebar and to go back and forward,
  ⌘K search and Settings in a window of its own, light or dark. It has a dashboard
  (tokens saved, cached input, reasoning share, token mix, a year day by day), every tab of the
  page (Sessions with the session panel and request trace, Savings, Rules, Cache, Folders,
  Replay, Prompts) with the same numbers, texts and actions, every running Codex session as a
  chat that grows while it works (Live), the projects with their sessions, worktrees, branches
  and review, and Settings: proxy start / stop / restart, start at login, the log, Codex
  connect and disconnect with the exact lines written, the page's request switches,
  updates, appearance, and the app's own daemon address and command path. The app reads
  everything from the daemon over HTTP on 127.0.0.1 and runs the `argus` commands below; it
  never opens a database file and keeps running in the menu bar when its window closes.
  `scripts/install-macos.sh --desktop` builds it into `~/Applications/Argus.app`;
  `desktop/scripts/bundle-macos.sh` makes an ad-hoc signed bundle.
- **Projects API** (new crate `argus-projects`, no database): the daemon reads Codex's
  session files under `~/.codex` read-only and runs `git` read-only
  (`GIT_OPTIONAL_LOCKS=0`, a 5 s limit, never Codex's locks or the agent's index), and
  serves `projects`, `projects/<id>` (sessions, worktrees, branches; background threads with
  `?background=1`), `projects/<id>/commits`, `sessions` (of every project),
  `sessions/<id>/trace` (with `?after=` for streaming), `live`, `usage/series` (24 hours, 7 or
  30 days, a year), `projects/<id>/review` and `…/review/diff` under both
  API prefixes. Sessions are grouped by git repository, else folder; a folder that no longer
  exists stays listed, joined to its repository by remote URL when it had one (marked
  inferred). A commit is linked to a session as `static` when the session's own
  `git commit` printed it and as `inferred` when exactly one session of that worktree was
  active at the time. The agent attribution and the work review are ported from ADAR (MIT;
  see THIRD_PARTY_NOTICES.md). Rollouts are re-read only when they grow, from the last
  offset; unknown ids, worktrees outside the project and files outside the review are a
  400.
- **Issue board** (new crate `argus-board`; `board`, `board/issues`, `board/contexts`): per
  project, the columns Contexts, Backlog, Todo, In progress, Hold, Canceled and Done. An issue
  links contexts (requirements, decisions, transcripts), a branch and a worktree, and is one
  conversation with the AI the user's rules choose (AI providers, below): Ask and Make plan run
  read-only, Start work (Codex or Claude) may write, only in the issue's own git worktree on a
  branch `argus/<number>-<title>`. Argus never commits, merges or pushes. One run per issue,
  four at once; a daemon that ends stops its runs first. Starting one needs a caller on this
  machine. While a run is prepared the issue says what is done ("Reading the code", "Making the
  worktree"); Stop works then too and gives the message back. An issue can let go of its worktree,
  with or without its branch, so that work starts in a new one; nothing is deleted.
- **Code review agent** (new crate `argus-agent`; `reviewer`, `reviews`): one agent written
  here, no agent framework, on the OpenAI or the Anthropic API with the user's own key and
  model. It reviews a pull request, two branches, two commits or a worktree with 22 tools, none of
  which changes the code: the diff, files and history from git objects, the code graph, callers of an endpoint in
  other indexed repositories, CI checks and deployments through `gh`. The runtime refuses a
  finding whose quoted line is not in the file, and a verdict while a changed file is neither
  read nor named as skipped. It remembers past reviews and the reasons findings were dismissed
  with. Instructions and tools stay the same bytes so the prompt cache holds; a review stops at
  a token limit. The key is stored with mode 600 and is never returned or logged. Posting to
  GitHub is a button of its own that shows the exact text first.
- **AI providers** (new crate `argus-providers`; `providers`, `providers/<id>`): the user's own
  Codex CLI and Claude Code, the OpenAI API and the Anthropic API (through the official
  `anthropic` crate), each with any number of models. The user's rules, by project, context,
  status and kind of work, then the default decide which model does a piece of work, and the
  answer says why. One model is the default of the whole app and is marked so. When the saved
  settings or keys cannot be read, the page says it, and a copy of the settings is kept. The
  settings are in `providers.json`, the keys in `secrets.json` (mode 600); no answer holds a key,
  and a key goes to the host it was given for only. The first start takes over the model and address
  of `reviewer.json`, where only the token limit stays; `reviewer/models` is gone. Building needs
  Rust 1.94.1 now.
- **One memory for every model.** Whichever AI takes the next step of an issue gets the same
  brief: the graph's evidence for the task, the long-term facts and what was done before. What
  it did is remembered afterwards, and an issue stays one conversation when the AI changes: a quiet
  line before every answer names the model. A project that has no graph yet is read first, which a
  run waits for up to 15 seconds.
- **A disk image for macOS.** `scripts/build-dmg.sh` makes `Argus-<version>-arm64.dmg` with the
  app and the daemon inside, OpenSSL included, for macOS 13.3 or later on Apple silicon: no
  Homebrew and no Rust. The app shows **Set up Argus** when no engine is installed or it brings
  a newer one or another build of the same version. An update adds no start at login. Signed ad
  hoc, or with a Developer ID and notarized when the script is given both.
- `argus install [--port N] [--no-login-item] [--json]`: puts the binary it is run from in place
  as `~/.local/bin/argus`, links `lge`, moves `~/.lge` and starts the daemon. It refuses to
  replace a newer one, keeps `argus.prev`, and goes back to it when the new one does not answer;
  a first install that does not start is undone. One install or `argus update apply` runs at a
  time.
- A daemon started by `argus daemon start` from inside a Claude Code or Codex session no longer
  inherits that session's environment.
- `argus daemon restart` ends the old process before it starts the new one (SIGTERM, up to
  10 s; it is only killed when it does not go).
- `argus serve` reads `$CODEX_HOME` too, like every other command; before, only `~/.codex` or
  `--codex-home` counted, and projects and past usage stayed empty with Codex elsewhere.
- While a folder is being indexed, `retain_memory` is refused there instead of saving the fact
  in another folder's graph.
- **Control from the command line**, each with `--json` (one JSON object, exit code 1 and
  `"ok": false` on failure), shared by the app and scripts:
  - `argus daemon status|start|stop|restart|install|uninstall|logs`: the LaunchAgent
    `io.github.f8fvwgzc.argus.daemon` (absolute paths, `RunAtLoad`, `KeepAlive`; the old
    `dev.lge.daemon` is removed first); `stop` ends only an argus serve found on the port;
    `restart` keeps the running daemon's `--workspace` folders.
  - `argus codex status|connect [--force]|disconnect`: edits only the `openai_base_url` line
    of `$CODEX_HOME/config.toml` and the marker above it (atomic write, mode kept, a
    one-time backup, and one more when `--force` replaces an address that is in none), registers or removes the graph tools (`codex mcp add|remove
    local_graph`), and restores the file byte for byte on disconnect.
  - `argus update check|apply`: asks GitHub for the latest release (cached with its ETag);
    installs the release's archive after checking its SHA-256, keeps `argus.prev`, restarts
    the daemon, confirms the version and rolls back on failure; without a release archive it
    builds the tag in the checkout the installer ran from, and refuses local changes.
  - `scripts/install-macos.sh` now uses these commands, takes `--workspace` more than once,
    and records its checkout for `argus update`.
- **Release script**: `scripts/release-macos.sh v<version>` builds the `.dmg`, the `argus`
  archive with the same binary (`argus-cli-v<version>-<arch>-apple-darwin.tar.gz`, so `argus
  update` works without Homebrew too) and `SHA256SUMS`, with this Mac's home folder mapped to
  `~` in the binaries, and uploads them to an existing GitHub release (`--no-upload` builds
  only).
- docs/ROADMAP.md: phases 3 and 4 (a kanban board per project fed by requirements and
  transcripts that Codex refines into issues and tasks, the AI-DLC mapping, a Codex skills
  pack, graph engine upgrades and the graph view).

## v0.0.21 (2026-12-19)

Fewer tokens paid twice: requests that missed the provider's prompt cache because of lge,
and a folder whose index failed for good.

- Fix: an enhanced request often did not go out. Since v0.0.14 lge sent Codex's own bytes
  unless it had also shortened an output or added a pack in the same request, so a
  conversation's first request went out as typed while the Prompts tab showed it as
  enhanced, and a held-out conversation never sent one. Once an output was shortened, the
  enhanced text went out after all, the start of the conversation changed and the provider
  read it again without its cache. Every typed request now goes out enhanced, from the
  first time on and with the same bytes after, in held-out conversations too.
  Conversations of older versions keep what was really sent (one that was compacted
  right before the update may read its history once without the cache).
- Fix: the request for a compaction's summary sent the typed requests as typed again. In a
  conversation whose enhanced requests had gone out, that largest request of all read the
  history without the cache.
- Fix: a request typed in a conversation lge first met midway was sent as typed and
  enhanced one request later, which broke the cache there.
- New: a copy of a conversation (a fork, a side chat, a thread under a new id) starts with
  the bytes lge sent for its parent, so the provider's cache serves their common history.
  Until now a copy went out as Codex has it and missed the cache from the first item lge
  had changed in the parent. With a holdout, a copy is in the arm of its parent.
- Fix: the short form of a template ("the method given before") is used only while the
  full one is still in the conversation's history.
- Fix: the lge off arm of `lge ab` sends the requests as typed. Since v0.0.14 both arms
  had the prompt enhancer, so a run did not measure it.
- Fix: a request the provider refused is sent again without the requests enhanced in it.
- New: every cache break is counted under what changed (a compaction, an image, a typed
  message, Codex's context, a tool output, reasoning, ...) with the input that was not
  read from the cache in that request: on the page, in the status and in `lge report`.
  They also show how much of the first request of a copy came from the cache, which is
  not a break and was not visible before.
- Fix: a folder could fail for good with "FTS index 'sym_fts' is inconsistent ... Drop and
  recreate the FTS index". It happened when lge was stopped (a crash, `kill`, a restart)
  before LadybugDB had written its log back: the symbols of the log came back without
  their entries in the search index, were not found by a search, and could not be deleted
  any more. lge now writes the log back after every index run, builds the search index
  again when it opens a graph that was not closed, and repairs a graph that is already
  broken, once, when it opens it. No folder has to be removed and added again.
- Faster: an index run after many changed files deletes them in batches: 300 changed files
  of 2,083 took 3.1 seconds instead of 7.8. Names that stay unresolved keep their row
  instead of being written again on every run, which made a graph grow with every edit.

## v0.0.20 (2026-12-17)

A graph tool call now always comes back with an answer, and quickly. Calls to
`analyze_change_impact` and `search_code_context` were still shown as failed in Codex
after v0.0.19, most of all on a large folder that holds several repositories.

- Fix: a folder that is not a git repository itself (a folder of several repositories)
  was indexed again on every graph tool call: each call read and hashed every file
  (seconds on a large folder), inside the lock all calls of the folder share, so four
  calls sent together ran four checks one after another. The check now compares the
  size and modification time of the files and opens none; an unchanged folder is not
  indexed again. The interval between checks is counted from the end of a check. For
  the context lge adds to a request, a check that took long is repeated less often; a
  graph tool call always looks at the folder again after a quarter of a second.
- Fix: after one changed file the next call waited for the whole index run (the edges
  of the whole graph are resolved again: 15 seconds and more on a large graph), and the
  calls and requests behind it waited too, up to Codex's time limit for a tool. The
  daemon now runs that index beside the calls. A call waits for it at most 3 seconds,
  then answers from the graph as it was, with a first line that says the index is being
  brought up to date. While that run writes the changed files and their edges, the
  graph is not whole: `analyze_change_impact`, `find_dependencies` and
  `trace_execution_flow` then say to ask again in a few seconds instead of an answer
  that could say nothing depends on the code just edited, the other tools say in their
  first line what can be missing, and a request waits for the graph (up to 30 seconds)
  before lge adds context from it. On a graph of 198,000 symbols, four calls sent together right
  after a change came back in 4 to 7 seconds instead of 14 to 20, and in 1 to 2.5
  seconds with nothing changed instead of 2 to 8.5.
- Fix: a wrong name for the one thing a tool needs failed the call ("`target` is
  required"). The tools now accept the names the other tools use for it (`query` for
  `question`; `file`, `path`, `symbol`, `name` for `target`; and so on), a list or a
  number where one name is expected, several names in one string, the arguments sent as
  a JSON string or wrapped once more, one bare string, and a tool name with the
  server's name in front (`local_graph.search_code_context`). A call that still does not
  say what it is about is answered with what the tool needs, the argument names the
  call carried and one call that works, instead of an error. `retain_memory` is the
  exception, because it writes: it stores only what is given as `text` (or `fact`,
  `content`, `memory`, `statement`, `note`), and only under its own name.
- Names are found the way a model writes them: `create_order()`, back-ticks, `def
  create_order(`, `path:12`, `path:10-20`, `path#L10`, `path::name`, `Type.method`,
  backslashes, doubled slashes, a folder (the symbols of its first 30 files; a larger
  folder is said in the first line). The part in front of a name is never dropped
  without a word: `Type#name` is that type's method, and a file that does not exist in
  front of a name several things have is answered with those things. A file name that
  several files have is answered with those files instead of "nothing in the graph is
  called". `get_relevant_source` reads the line range written after a path or given as
  `lines`.
- `trace_execution_flow` on a service or a table is answered (it failed before), and
  `direction` understands `up`, `callers`, `incoming`, `down`, `callees` and `both`;
  before, any word but `upstream` traced downstream without saying so. `budget`,
  `limit` and `max_depth` given as text are used; before, they were dropped.
- A `service` the graph does not have is said in the first line and the call is
  answered for the whole graph; before, the answer looked like an empty graph.
- A question longer than 1,500 characters is searched by its first 1,500, the answer's
  first line no longer repeats a long question, and the search that is used when the
  full-text index has no hit looks for the first 12 words only. A pasted page as the
  question took up to 48 seconds before.
- A database error or a file that cannot be read inside a tool is now an answer that
  says so (with the reason in the daemon's log); a panic inside a tool is an answered
  error with a log line, not a closed connection. A folder still being indexed, one
  that could not be indexed, no indexed folder, and a graph kept busy by other calls
  for 20 seconds are answers too. Only a tool name that does not exist is an error.
- The status page no longer holds up every graph tool message and request while a call
  uses a folder's graph (it kept the list of folders locked while it waited for the
  graph); it shows the last counts instead.
- A call that names a file by its absolute path is answered from the folder that
  holds it. The session's later calls go by the working folder of the newest
  conversation again, and by the folder it last named only while no conversation has
  said where it works.
- A folder indexed when the daemon starts or when it is added: a file saved while that
  index ran is indexed by the first check after it (the folder is looked at before the
  index reads it, not after).
- An answer the client never received (it had gone before the answer was ready) is no
  longer remembered: the same call again gets the whole answer, not "same answer as
  call N".
- The list of a folder's files that file names are looked up in is kept for 20
  seconds instead of read from disk for every call, and the search for lines that name
  a file stops after 1.5 seconds.
- The daemon's log says more: a failed call with the names and types of its arguments
  (never their values), a call over 5 seconds with how long it waited for the folder's
  graph, and a call whose client had gone. `/lge/api/status` lists the last 30 graph
  tool calls with their time and outcome under `graph_calls`.
- The tool schemas no longer forbid extra arguments, `resources/templates/list` and
  `logging/setLevel` are answered, and a response message from the client is ignored.

## v0.0.19 (2026-12-15)

- Fix: the graph tools named files relative to the folder they index, while Codex names
  them relative to where it works (a sub-folder of that folder, or another one), so
  `src/modules/work/dao.py`, `svc/src/main.py`-style paths and bare file names were
  "not a file" and the calls failed. A file is now found relative to the folder the
  session works in (the daemon tells the tools), then relative to the indexed folder,
  then as the one file whose path ends with what was named (one under the session's
  folder first; several candidates are listed). Files on disk that the graph does not
  hold (Dockerfiles, `.env.example`, compose and JSON files) are found too, without
  `.git`, dependency and build folders.
- `analyze_change_impact` on a file nothing in the code depends on (a configuration file,
  a Dockerfile, a document) adds the lines that name it (a Makefile, compose, CI,
  manifests), and a file lge does not parse at all gets that answer instead of "nothing
  in the graph is called". `get_file_outline` answers a file it cannot find instead of
  failing.

## v0.0.18 (2026-12-15)

- A Codex worktree task (`~/.codex/worktrees/<task>/`, holding several checkouts) or a
  small workspace folder of repositories, which is not a repository itself, now gets one
  graph of all its checkouts, on the branches checked out there, the first time Codex
  works in it. Before, only a folder inside a git repository got a graph, so a session in
  such a folder had none and the graph tools answered from another checkout (another
  branch), where the names Codex asked about were not found. A folder right under the
  home folder, or one with more than 10 repositories or 100 entries, is never indexed this
  way (a Codex worktree task always is).
- While a folder's first index is still running, a graph tool call waits up to 45 seconds,
  then answers from the graph of the folder answered from last, and says so, instead of
  failing.
- `analyze_change_impact`, `find_dependencies` and `trace_execution_flow` answer a name
  that is not in the graph with similar names instead of failing the call, and take a file
  by its absolute path or a path from another checkout.

## v0.0.17 (2026-12-15)

- Prompt templates for Azure (the `az` CLI, AKS, Application Gateway v2 and its WAF,
  Azure Cache for Redis, Key Vault, managed identity, private endpoints: context first,
  read before change, a narrow WAF exclusion before disabling a rule, every change as an
  exact command with its rollback), Kubernetes (`kubectl` and `helm`: target context,
  events and logs, the change in the repository's manifests or values, a dry run, the
  rollout watched) and issues (Linear, Jira or GitHub: items small enough for one pull
  request, acceptance criteria, estimates with their assumptions). Kubernetes words no
  longer count for the generic cloud template.
- Templates of your own: `~/.lge/prompts/custom/<name>.md`, first line `keywords: a, b, c`,
  then the template with `{request}`. One is chosen when its keywords match the request as
  well as or better than a built-in kind; it stays on your machine. lge writes
  `custom/example.md.example` once to show the format.
- Graph tools: `get_relevant_source` no longer fails a whole call over one thing. It
  takes an absolute path, or a path from another checkout or a parent folder (the longest
  tail that is a file under the repository), `path` or `file_path`, `line`, `start` and
  `end`; `symbols` may be one name; a name not in the graph gets a line with similar names
  while the others are answered; a range past the end of a file is clamped; a path outside
  the repository is refused in the answer, not as an error.
- New graph tools: `get_file_outline` (a file's symbols with line ranges and signatures,
  instead of reading the whole file) and `search_symbols` (names that match a word or part
  of a name, with file and lines). The tool list sent with every session grows by about 150
  tokens.

## v0.0.16 (2026-12-15)

- Fix: a conversation lge first meets with history already in it (a copy of another
  conversation, a side chat, a resumed thread lge has no record of) got packs and output
  rewrites inside that history, so the provider's cached copy of the original no longer
  matched. The holdout showed it: such one-request sessions were 0 to 30% cached
  through lge and 98% held out (median uncached input 91,101 against 1,785 tokens). That
  history now goes exactly as the client sent it, as in a held-out conversation: no pack,
  the rules in shadow, no prompt rewrite. The decisions are recorded, so later requests
  send those items unchanged too; tool outputs and messages that come after are handled
  as usual.

## v0.0.15 (2026-12-15)

- The prompt templates are full prompts now, one for each of the 23 kinds: an expert role,
  your request, a numbered method, an output format with fixed headings (for a bug: root
  cause, fix, verification, risks; for a review: findings by severity, each with
  file:line and a fix, then a verdict; for review comments: a table of comment, asked
  for, done, reply), and principles (never guess, never weaken a test, never force-push
  unless asked...). Their shape follows common prompt-engineering practice; the wording
  is lge's own.
- A kind's full template is sent once per conversation; a later request of the same kind
  gets a short form (the role, the request, and "use the same method, output format and
  principles as the earlier request"), so a long conversation does not pay for the same
  template again on every request. Which kinds a conversation received is kept with it.
- The verb a request starts with counts double when its kind is told ("review ... for
  bugs" is a review, "explain why ... fails" an explanation).
- Template files lge wrote and nobody edited (0.0.14's included) are upgraded to the new
  defaults when lge starts; a file you edited is kept as it is.

## v0.0.14 (2026-12-15)

- New: the prompt enhancer. Every request you type in Codex is rewritten on this machine
  before it is sent: filler is dropped (thanks, please, "can you", "okay", "isn't it?",
  repeated `!!`, "right!", a closing "okay", insults and swearing), the kind of task is
  told from its words, and the request is placed into that kind's template: a role line,
  the request, how to go about it, and what to answer with. The kinds: git, split by
  operation (a new branch or a checkout, a commit message, a pull or sync, reading and
  answering a pull request's review comments with `gh`, writing a comment with `gh`, or
  several of those at once), correction (when you tell the agent it repeated work,
  made things up or misread you: it is asked to say what went wrong, check facts against
  the code and not redo correct work), debug, security, performance, review, test,
  refactor, sql, api, diagram, cloud, architecture, research, docs, feature, explain and
  general.
- Rules you state in passing ("don't touch X", "told you not to push") are listed in their
  own section of the prompt, and a request of several parts (three lines or sentences, or
  long) asks the model to restate it as a numbered list of tasks (repository, branch,
  what changes, what must not) before it starts. No model is called and
  nothing leaves the machine for it. Code in backticks or fenced blocks, indented lines,
  links and paths are kept as typed; replies of a word or two, slash commands and pasted
  material over 6,000 characters are not put into a template. In a message the IDE
  prefixes with context, only the part after `## My request for Codex:` is rewritten.
- The templates are files: `~/.lge/prompts/<kind>.md`, with `{request}` where the request
  goes. lge writes its defaults once and reads your edits within 10 seconds.
- A request is rewritten once, when it is new, and sent with the same bytes on every later
  request of its conversation (kept with the conversation, through restarts too), so it
  never breaks the prompt cache. A message lge first meets in a history it did not see
  start is sent as it is. Codex's own background requests (auto-review, titles, memory)
  and compaction summaries are never rewritten.
- The page has a Prompts tab: each rewrite with its kind, what you typed and what was
  sent (both in full in the drawer). `lge report --redact` hides both texts.

## v0.0.13 (2026-12-15)

- Fix: the graph tools (`local_graph`) answered for the folder of the newest request
  whose graph was ready, so in VS Code or a new worktree they answered from another
  checkout (the symbols were not found) or failed with "no indexed repository yet".
  They now answer for the folder of the newest conversation someone works in, and a call
  whose folder is still being indexed waits for it (up to 45 seconds) instead of failing.
- Every graph tool call that fails, or takes more than 10 seconds, is written to
  `~/.lge/serve.log` with the tool, the folder and the reason.
- The page says "lge is not running" when it cannot reach the daemon, instead of
  showing the last numbers as if nothing happened. The page's layout keeps its panes at
  full height when a banner shows.

## v0.0.12 (2026-11-30)

- Fix: `lge report --redact` kept folder names: a path became its last component, which
  is the project's own name, and graph folder names (`<name>-<hash>`) were not touched.
  Every folder name is now `folder N`, the same in every section, in graph folder names
  too (`folder 1-008fd02f`, including names with spaces), and a bulky folder inside a
  repository keeps only its last component.
- Unused graphs can be deleted every day: `prune_graphs_days` (Folders tab, or
  `POST /lge/api/settings`), 0 = never, the default. A graph is unused when no listed
  folder uses it and it was not written for that many days, or its folder no longer
  exists. A listed folder's graph is never deleted. The Folders tab also has a "Delete
  unused now" button (`POST /lge/api/graphs/prune` with `days`), which asks first. A
  graph also holds the facts learned in its folder; they are deleted with it.

## v0.0.11 (2026-11-29)

Token techniques from Gortex (Apache-2.0) for lge's MCP tools, in lge's own Rust, and a new page.

- Fix: over HTTP the daemon keeps one MCP server per folder for every Codex session, and
  what it had sent ("source already shown above in this session") was shared by all of
  them, so one session could be told it already had source only another one received.
  The daemon now gives each MCP client a session (`Mcp-Session-Id`, issued with the
  answer to `initialize`) and remembers what each one received apart. A client without a
  session id is answered in full, with nothing remembered.
- The same tool call with the same answer as earlier in the session gets a one-line
  pointer to that call (`Same answer as call N of this session`) instead of the answer.
  Asked once more, the answer is sent whole: the client no longer has it (after a
  compaction, say). Storing a fact is never deduplicated.
- `search_code_context` gives a one-line pointer for a starting symbol whose source the
  session already received unchanged, so its budget goes to code the session has not
  seen. A source pointed to once is sent whole the next time it is asked for, by either
  tool.
- `find_dependencies` lists verified edges first, then inferred, then unresolved, so a
  list cut for the budget drops what is least sure.
- The page is one screen, full width: the numbers in a strip at the top, six tabs
  (Sessions, Rules, Savings, Cache, Folders, Replay) whose tables scroll inside their own
  panes with fixed headers, a drawer with every figure of a session (click its row),
  and Connect Codex and Settings as dialogs. On a narrow window the panes stack and the
  page scrolls.
- `lge usage trim-whatif` (and `GET /lge/api/trim-whatif`) now also reports **re-reads
  after compaction**: outputs of file reads, in the first 20 requests after a compaction,
  of files read before it, with their cost-weighted tokens (sent once uncached, then
  cached on every later request until the next compaction) and their share of the
  session's cost. A lower `model_auto_compact_token_limit` means more compactions and
  more of these; the figure says whether a post-compaction note of the working set is
  worth building. The idea comes from Gortex (Apache-2.0); see docs/PRIOR_ART.md.

## v0.0.10 (2026-11-28)

- Fix: `scripts/install-macos.sh` could leave an updated lge that macOS kills on start
  (`Killed: 9`, then "lge did not start"). It copied the new binary over the old one, and
  on Apple Silicon the kernel then checks the new code against the old file's cached
  signature. The script now copies to a new file, signs it ad hoc, and renames it into
  place.

## v0.0.9 (2026-11-28)

A week of real use showed that re-reading long cached histories is most of Codex's cost,
and reasoning a small part. This release adds a read-only estimate of one way lge could
shorten those histories itself. Nothing in what lge sends changes.

- New `lge usage trim-whatif [--days 30] [--session <id>] [--json]` and
  `GET /lge/api/trim-whatif`: replays the long sessions of `~/.codex` as if lge had replaced
  old, bulky tool outputs with a short stub once a conversation's input passed a threshold
  (one cache miss per checkpoint, from the first trimmed output on, a smaller cached
  history after it, recoveries counted
  when a later call runs the same command or reads the same file). It is an estimate from a
  replay, not a measured saving, and the quality effect of trimming is not measured. It
  reads only; lge does not trim anything.

## v0.0.8 (2026-11-28)

A week of real use showed folders that failed to open once many Codex worktrees had
graphs, and a page that had to be copied by hand to share. This release fixes the first
and adds `lge report` for the second. lge still never changes the model, the system
prompt, tool definitions, reasoning items, tool calls, patches or diffs, never raises the
reasoning effort, and never edits Codex's configuration.

### Graphs fail to open once a dozen are open

- Each graph now reserves at most 64 GiB of address space (`lge_store::MAX_DB_SIZE`)
  instead of LadybugDB's default of 8 TiB. On a Mac, the default let only about a
  dozen databases be open in one process; the daemon keeps one graph open per folder,
  Codex worktrees included, so after that every further folder failed with
  `cannot open the database ... Mmap for size 8796093022208 failed`. A week of real use
  showed six folders failed this way. A test opens 40 graphs in one process; with the
  old setting the 15th failed. Graphs written before this change open as they are: the
  ceiling is a reservation, not a file format, and a large repository's graph is a few
  GB.

### Sharing the page

- `lge report`: the daemon's page as plain text, to share in place of copying the page by
  hand. It reads `GET /lge/api/status` from the running daemon (`--url`, default
  `http://127.0.0.1:8787`) and prints every section in the page's order, with numbers
  formatted as the page does: version and uptime, the cards, the folders (with the error of
  a failed folder and the warnings on bulky folders), the sessions with the most input
  (`--sessions N`, default 25, and how many were left out), the long-session note, the
  packs, the background requests, the rules, the holdout, the prompt cache, the fixed
  prefix, the unused tools, before and after, and the settings. When the daemon answers
  `GET /lge/api/compact-whatif` (v0.0.6 and later), its summary is printed too.
  Everything is read from the JSON as it comes, so the status of an older daemon (v0.0.4,
  with fewer fields) renders as well: a missing field or section is left out, never shown
  as `null`. `--redact` replaces each task with a stable label (`session 1`, `session 2`,
  ... in the table's order, the same in every section) and every folder path and path under
  the home folder with its last component, in error texts and warnings too; numbers are
  kept. `--json` prints the status JSON (with the what-if under `compact_whatif`), and
  `--out <file>` writes to a file. If no daemon answers, it says so and names the address.
  The HTTP client is the one `lge ab` already uses; `libc` (already in the tree) gives the
  local time on Unix.

## v0.0.7 (2026-11-22)

Three changes to long-term memory (`lge-memory`), all deterministic: no model call, no
tokens added, and none changes what is already stored or what a session ledger holds.
They reimplement, in lge's own code on LadybugDB, ideas read from memorilla (Apache-2.0)
and Hindsight (MIT); see `docs/PRIOR_ART.md`. Nothing here has been run against real Codex
sessions; the figures below come from synthetic fixtures and are not a saving.

### Memory

- **Relevance floor on injected memory.** The recent arm of `recall` only re-ranks now: a
  fact that no query-dependent arm (keyword, entity, vector) returned is withheld, so a
  message with no hit packs no memory section instead of the newest facts (a study of
  real use saw 8 facts and 748 tokens for such a message). Explicit recall, the
  `recall_memory` MCP tool and `lge memory recall`, keeps the old behaviour
  (`RecallOptions::admit_recent_only`, off by default, set by those two). The packs of
  `lge-proxy` and `lge-session` take the default. `Recall` reports `recency_only`, the
  number of facts withheld, in both modes, so old and new can be compared from one call.
  No score or weight changed; only new messages are affected, packs already in the
  session ledger replay as they were.
  The floor gates recency only: a message that shares an ordinary word with the stored
  facts (such as "change" or "tests" against commit facts) still admits them through the
  keyword arm, and `recency_only` does not count those. Keyword precision is not changed.
  Measured on a synthetic corpus of 12 commit facts and one convention: a query matching
  nothing recalls 0 facts and 0 tokens by default and 8 facts and 160 tokens with
  `admit_recent_only` (the old result); a query matching one fact returns that fact and
  counts 12 withheld; a fact found by both the keyword and recent arms ranks above one
  found by keyword alone; two identical calls give identical text. The tests assert the
  counts, not the token figures. Not verified: the 748-token figure on real data, and how
  often real messages match nothing.
- **Mass commits.** A commit that changes more than 200 files (an initial import, a tree
  rename) is stored without file links and tagged `mass-commit` (after `commit` and, for a
  merge, `merge`); before, the study saw 7,903 `MENTIONS` edges from one commit, which
  made it match nearly every query about code. In `recall`, a fact linked to more than
  200 nodes is never returned by the keyword, entity or vector arm, which also covers rows
  stored earlier with no migration. `Recall` reports `mass_skipped`, each such fact
  counted once. The entity arm now fetches wider, drops mass facts and orders the rest by
  shared nodes over the square root of the fact's own link count (hindsight's hub damping
  idea; ties by newest `valid_at`, then id); before, it ordered by shared nodes alone, then
  newest. The docs that described a `tanh(0.5 x shared)` score were stale and are
  corrected: no such score was ever in the code. The keyword
  arm fetches wider than its cut so mass facts do not take the slots of real hits. The
  recent arm is unchanged, so explicit recall can still list a mass commit as the newest
  fact. The 200-file count is every file the commit changed, indexed or not; exactly 200
  files keeps its links.
  Measured on a synthetic repository of 210 files in one commit: it is stored with 0
  links (210 `MENTIONS` edges before). For a query naming one file that a real fact is
  linked to, default recall returned that one fact (25 tokens) and explicit recall
  returned it and the mass commit (126 tokens); a legacy row linked to 210 files, stored
  directly, stayed out of default recall with `mass_skipped` 1. Entity ordering is
  byte-stable over repeated calls. Not verified: the time `get` takes on a very large
  stored mass row (it re-checks every link; a store change is left for later), and damping
  of a file that many facts mention.
- **Dedup guard.** `retain` no longer folds a fact into an older one when the two differ
  in a number, an identifier (with its case, for example `TLS` against `tls`) or a
  negation, even if the texts are 90% alike. A changed value, such as a timeout
  from 15 to 45 seconds, is now a new fact, and with the same key it supersedes the old
  one, so the fact in the memory slot is the current one. Without a key nothing links
  the two, so the old fact stays live next to the new one; pass a key for facts that can
  change. A fact's id is now built from its exact text, so two facts the guard keeps
  apart never share an id. Facts already stored are not touched.
  Measured on three pairs whose character-3-gram Jaccard is above the 0.9 threshold
  (15 against 45 seconds, 0.94; 900 against 600, 0.94; "memo 1" against "memo 2",
  0.98), which the old ladder merged: the unit tests assert both the similarity and that
  `same_fact` is false. The similarity figures come from a separate recomputation of the
  formula, not from the Rust function. Three retains with one key and values 1, 2, 3 give
  stored, superseded, superseded, leave one live fact and no `proof_count` of 4. Repeats
  that differ only in case, spacing or a final full stop still merge. Not verified: the
  negation word list (eight English words and `n't`) and the identifier rules were chosen
  by reading, not tuned on real facts; a false veto stores a near copy instead of
  counting a repeat.
## v0.0.6 (2026-11-20)

Two days of real use showed numbers that mixed scopes, a few measurements that were wrong
or missing, and a task label that was only Codex's context. This release fixes those and
adds measurements; the opt-in rules that change a request stay as they were. lge still
never changes the model, the system prompt, tool definitions, reasoning items, tool calls,
patches or diffs, never raises the reasoning effort (and lowers it only with
`router_apply` on), and never edits Codex's configuration. No saving is measured yet.

### What lge reads as your request

- When a typed message starts with a `#` heading and has a line `## My request for
  Codex:`, the task on the page, the router and a new pack decision use what follows the
  first such line. A message without the heading, or without the line, is read whole. A
  message with nothing after the line (attachments only) is not the task.
- Image and audio label lines (`<image name=...>`, `</image>`, `<audio...`) are left out of
  that text.
- The pack's name in the ledger, the typed-message dedupe and the key of a conversation
  without a cache key still use the whole message, so earlier items are sent again as they
  were, a restart included, and lge breaks stay 0.
- On the page a mention link `[$name](path)` shows as `$name`.

### The page's numbers

- **`read_delta` (measure only).** A narrower re-read after an edit is compared with its
  own lines of the earlier read. Before, it was compared with the whole earlier read and
  never measured, so the shadow count was too low.
- **Skeleton shadow.** A file counts once, as in `on`, where its next read is sent whole.
  Re-reads that a `repeat_pointer` replaces, or another window of the file, no longer add
  to "would save". A restart can count a file once more.
- **"Never called" tools.** A tool called from inside an `exec` script (`tools.name(...)`)
  counts as called. A name in a comment or string counts too.
- **Long sessions and the table.** Rows are built for every stored session. The long-session
  note and the per-conversation cache table read all of them; the session table lists the
  newest 50 ordinary sessions and the newest 10 background ones. Before, hundreds of
  background sessions pushed a long session out.
- **Cards.** "Removed from tool output" and "Graph context added" say they count the
  conversations live in this daemon since it started, each change once. New cards "Kept out
  of requests" and "Packs sent" give the stored totals. `status.saved.since` is new.
- **Cold restarts.** The gap is the time between the previous response's end and the new
  request's arrival, so the time the model and tools took is not idle time.
- **Background table.** Cached and uncached input by label; "-" where a record has none; the
  compaction row shows "-" instead of 0 when no request counted input.
- **Holdout.** An arm with no sessions shows "-", not medians of 0.

### Folders

- Any git folder inside Codex's home is Codex's own and is never indexed, except inside
  `<home>/worktrees`. The marker check and the memory-folder check stay.
- Each graph records its folder (`root.txt`). The page and `lge graphs` list graphs with
  size and state; removing a folder from the list says its graph's size and path;
  `lge graphs --delete <name> --yes` or the page deletes one after confirmation and refuses
  a listed folder's graph. Nothing deletes one by itself.
- The folder list shows each index's last duration.
- `import-history` also reads `rollout-*.jsonl.zst`; a file that does not decompress counts
  as unreadable.

### New measurements (nothing changes in a request)

- **Scripts lge could not read:** outputs of 400 tokens or more of code-mode scripts that
  lge cannot split per command, counted once each, with their tokens and share.
- **Approval reviewer:** sessions are shown as reviewer threads with parents, single-request
  threads and requests per parent; for each request the shared start with the previous
  request of its parent (per item, estimated) is set against the cached tokens, split by
  cause. Only hashes and counts are kept.
- **Packs:** typed messages that met the 6-pack limit, with those a live-only count would
  have added, and typed messages first seen with no graph yet.
- **Configuration entry** advice for sub-agent tools, `request_user_input` and MCP servers
  or their plugin; lge writes nothing.
- A `status_ms` line in `serve.log` when the status call takes over 200 ms.

### What if Codex compacted sooner? (an estimate)

- New `lge usage compact-whatif [--days 30] [--limits ...] [--session <id>]
  [--rework-tokens 0] [--json] [--explain]`, `GET /lge/api/compact-whatif` and a collapsed
  block on the page under the long-session note. It reads the long sessions in
  `~/.codex/sessions` (the usage records and compaction markers Codex wrote) and replays
  them at other limits next to a run at the session's own limit, with its error. A limit
  that would compact every few requests is marked thrash. It writes nothing and changes no
  request.

### Not verified

- The layout of Codex desktop's file preamble is not public; only a message with the
  `## My request for Codex:` line is cut. A real capture is needed.
- The compaction estimate is checked against synthetic rollouts only (exact on a clean
  series, within 5% on a noisy one); it has not run against the real Codex rollouts, and a
  session is matched to a stored one by id only.
- The guardian measure uses item-level estimates; it says what is shareable, not that a
  routing change would recover it.
- Configuration keys were checked against Codex 0.160.0 only; the narrower multi-agent v2
  keys are left out.
- Scripts lge could not read are counted, not read; whether reading them pays is open.
- Records from before v0.0.5 have no input by label or cached counts; the page shows
  "-" or a partial note.
- None of this has run in a browser or against a real Codex yet.

## v0.0.5 (2026-11-18)

The first full day of real use showed page numbers that mixed versions and kinds of
session, Codex's background requests indexing Codex's own folders, follow-up packs that
could almost never be built, and gaps in the opt-in effort lowering of v0.0.4. This
release fixes them. lge still never changes the model, the system prompt, tool
definitions, reasoning items, tool calls, patches or diffs, never raises the reasoning
effort (and lowers it only with `router_apply` on), and never edits Codex's
configuration. No saving is measured yet.

### The page's numbers

- **Background sessions of older versions.** A stored session without a background label
  whose first typed message (as stored, 200 characters) opens with one of Codex's own
  prompts (the approval reviewer's, the desktop app's title prompt, a memory
  consolidation's), or whose model is `codex-auto-review` while it counted no background
  request, is counted as a background session: out of the cards, the holdout comparison,
  "Before and after" and the long-session note, and in the background table with its
  stored requests and input. The page works this out each time it reads the records and
  writes nothing; the session's next request, if any, stores it so when its first message
  tells it. Before, such sessions stayed ordinary ones for good: lge reclassified a
  session only on a new request, and only when it never had a pack.
- **Unknown request counts.** A session recorded before v0.0.2 stored no request count.
  The table shows "–" for its requests and input per request instead of 0, and the
  holdout comparison leaves it out instead of counting 0 requests, which made the
  median 0.
- **The holdout comparison compares like with like.** Only sessions placed in an arm at
  random are compared: those that started while the holdout share was above 0 (stored as
  `randomized`). Sessions that started while it was 0, or before this version, are left
  out, and the page says how many and why. It also says that the arms differ in
  everything lge changes (rules, packs and, with `router_apply` on, the effort).
- **`lge ab` runs apart.** `lge ab` names its arm in the daemon's settings (`ab_arm`,
  never read back from `daemon.json`), and the conversations started while it is set keep
  it. They are listed in the session table ("lge ab arm on" or "off") and left out of the
  cards, the long-session note and the proxy's row of "Before and after", which counts
  them on a row of their own. Before, the sessions of both arms, the one with lge switched
  off included, counted as sessions through the proxy. Runs recorded before this version
  cannot be told apart.
- **The packs line.** "Not added for the conversation budget" is split in two: no room
  left in the budget (`over_budget`) and larger than a follow-up may be (`too_large`,
  new). "Retired" says what retires a pack: a rewrite of the history (a compaction, an
  edit, a rollback). Packs added are also counted from each session's ledger, so the
  packs of v0.0.2 sessions, which kept no counts, are counted. The token total says since
  when it counts, how much of it is in sessions recorded before v0.0.2 whose packs no
  count covers, and how much in Codex's background sessions.
- **Compactions.** The background table counts the input tokens of each request by label
  (new column "Input tokens of these requests"). The `compaction` row shows "–" for
  sessions instead of 0, since its requests belong to their conversation, and its input
  tokens: each such request re-sends the whole history. Before, it read as costing
  nothing.
- **The long-session note** lists the latest session first, says when each one's last
  request was recorded, and leaves out the sessions of an `lge ab` run.
- The "Sessions" card says what it covers.

### Folders and Codex's background requests

- Codex's background requests never add a folder to the graph (indexing on first use),
  never refresh a folder's index or commit history, and never change the folder the graph
  tools answer for when a call names none. Before, a memory consolidation, which runs in
  Codex's memory folder (a git repository), added that folder, and the graph tools then
  answered for it.
- A git folder Codex keeps for itself is never indexed, even when added on the page: one
  whose `.git` holds Codex's `codex-baseline-version` marker, or `<CODEX_HOME>/memories`
  and `memories_v2`. One saved by an earlier version is dropped from the list when the
  daemon starts, with a `left out` line in `serve.log`.
- The folder a request works in is read only from Codex's environment context, never from
  a `<cwd>` quoted in a typed message or pasted output.
- The page's "Indexing <folder> …" note under the folder list becomes "<name> is
  indexed: N files, M symbols." (or says why it failed) once the folder is done. Before,
  it stayed.
- The warning about folders that searches would read names `.ignore`, not `.gitignore`,
  for a folder inside a git repository nested below the folder you added: `rg` reads
  `.gitignore` only up to the nearest repository root.

### Packs

- **A follow-up can be built.** A follow-up pack may be 600 tokens, often less than a
  pack with 4 starting points needs. A pack too large with 4 is now built with 2, then
  with 1, and kept when it still starts in a file nothing before the message named.
  Before, most follow-ups in a real repository were dropped and counted as over budget.
- **A pack no longer repeats the message.** It opens with "# Context for the message
  above", since it comes right after the message. Before, it repeated the whole typed
  message, which took room from the pack and was re-sent on every later request.
  Conversations started before this version keep their packs as they were.
- **The same bytes after a restart, whatever changed.** The ledger keeps the text of each
  pack still inserted, so a restarted daemon sends it as it was, even after a commit, an
  edit or a new remembered fact. Before, the pack was built again from the current graph
  and could differ: a cache miss caused by lge that the cache monitor could not see. A
  pack of an older ledger is built again once, and its text is kept from then on.
- **A restart while a folder is indexed again.** When a pack decided before the restart
  has to be built again and its folder is still being indexed, the conversation's first
  request after the restart waits for it, up to 10 seconds, once. A request sent without
  the graph leaves the pack out without deciding it again, so it comes back once the
  graph is ready. Before, it stayed out until the next restart.
- **The pack limit survives a restart.** Every pack a conversation added before a
  restart, retired ones included, counts toward its 6, and in a held-out conversation the
  packs it would have added still make the next one a follow-up.

### Lowering the reasoning effort (`router_apply`, off by default)

- Applied only when lge sees a conversation from its genuine first request, one that
  carries no earlier turn (no reasoning, tool call or output, assistant message,
  compaction, second typed message or `previous_response_id`). A conversation lge first
  meets midway (resumed, forked, started before lge was connected) keeps your effort, and
  its reason says so.
- The router reads the first 4,000 characters of the first typed message, not 200, so a
  task whose wider scope is named after its first sentences is routed by all of it.
- The decision is stored at once, before the answer: a restart before the first usage
  keeps it.
- The request for a compaction's summary gets the same effort as every other request of
  its conversation.
- When the provider refuses (400, 413, 422) any request sent at the lowered effort, not
  only the first, it is sent again at your effort, and the conversation keeps your effort
  from then on. Before, a later refusal, for example after a switch to a model that does
  not take that effort, made every later request of the conversation fail.
- The page's setting shows the saved value again when a change could not be saved.
- The docs no longer say that the holdout arm measures the effort: the holdout arm and
  `lge ab` measure all of lge's changes together (rules, packs and the effort), and
  `lge ab` keeps `router_apply` as it is in both arms.

### What is stored

- The usage record also keeps the text of each pack lge added that is still inserted
  (lge's own text built from the graph; in a conversation started before this version it
  opens with the typed message), a pack's starting points when fewer than 4, whether the
  session was placed in an arm at random, its `lge ab` arm, the input tokens of background
  requests by label, and the follow-ups not added as too large. Records of earlier
  versions still load.

### Not verified

- Codex's prompts for the approval reviewer, task titles and memory consolidation are
  matched by their opening words, which Codex may change. What makes a request a
  conversation's genuine first one is built from Codex's source; neither is checked
  against a real Codex capture yet.
- Records written before this version count the follow-ups that were too large under "no
  room".
- A record of a version before v0.0.3 counted no request sent to the approval reviewer,
  so a session someone worked in whose last request went to the reviewer is counted as
  the reviewer's until its next request.
- The long-session note still reads only the 50 newest sessions of the table.
- Other git folders Codex keeps under its home (such as plugin clones) are not
  recognised; they are indexed only when a conversation someone works in runs there.
- What the smaller follow-ups, the shorter pack heading and the lowered effort save is
  unmeasured. The holdout comparison needs a holdout share above 0, and 30 sessions in
  each arm from then on.
- The page's changes are tested against its script and the status, not in a browser, and
  neither the effort lowering of v0.0.4 nor these fixes have run against a real Codex yet.

## v0.0.4 (2026-11-18)

The router's recommendation can now lower the reasoning effort, if you switch it on.
Off by default: lge still never changes the model, the system prompt, tool definitions,
reasoning items, tool calls, patches or diffs, and never edits Codex's configuration.
No saving or quality effect is measured yet.

### The router can lower the reasoning effort (opt-in)

- New setting `router_apply` (page: "Lower the reasoning effort when the router
  recommends it"; `daemon.json`): `off` (default), `low-only` or `low-and-medium`.
  `low-only` sends a conversation at `low` effort when the change impact of its first
  typed message stays in one file; `low-and-medium` also sends `medium` when it stays in
  one service.
- Only ever lowers `reasoning.effort`. A request already at or below the target, one
  without an effort, or one with an effort this version does not know is left alone.
- Decided once, on the conversation's first request, and kept for every request of the
  conversation: a later change of the setting or a daemon restart does not change it,
  so the prompt cache is never broken by it. A restored conversation is not routed
  again.
- Held-out conversations, Codex's background requests and background sessions are never
  changed. The holdout arm and `lge ab` measure the effort together with the rest of
  lge's changes, not on its own.
- When the provider refuses the first request (400, 413, 422), it is sent again with the
  client's effort, and the conversation keeps it.
- The page marks applied sessions ("router: low (applied)"), the status has
  `applied_level` per session, the usage record's `level` is the applied level, and
  `serve.log` has a `router applied` line.

### Tests

- The A/B preflight test accepts dash's wording (`not found`) for a missing command as
  well as bash's (`command not found`), so it passes where `/bin/sh` is dash.
- The test of a copy folder that cannot be removed is skipped when the user can delete
  read-only folders (root, as in many CI containers).

### Not verified

- What lowering the effort saves, and what it costs in task success, is unmeasured. Run
  `lge ab` or a holdout share with `router_apply` on before relying on it; both measure
  all of lge's changes together, the effort included.
- Whether every model accepts `low` and `medium` is not checked; a refusal falls back to
  the client's effort for that conversation.

## v0.0.3 (2026-11-17)

Packs cost less in long conversations, and Codex's background requests no longer get
them. lge still never changes the model, the reasoning level, the system prompt, tool
definitions, reasoning items, tool calls, patches or diffs, and never edits Codex's
configuration. No saving is measured yet: the holdout arm and `lge ab` measure it.

### Packs in long conversations

A pack is re-sent on every later request, so its cost grows with the conversation. For a
typed message seen for the first time:

- **One budget per request.** The packs present in one request are at most
  `pack_conversation_budget` tokens together (new setting, 3,000 by default, on the page
  and in `daemon.json`), counted over the whole pack, frame and remembered facts
  included. A new pack is built to fit in the room left, remembered facts dropped first;
  with less than 300 tokens of room it is not added.
- **Small follow-ups.** After a conversation's first pack, a pack is at most 600 tokens.
- **Only something new.** A follow-up is added only when one of its starting points is in
  a file that no tool call, tool output or pack before the message in the request named
  (its whole repository-relative path). A message whose starting points are all in packs
  already present gets none, and so does a copy of a message typed earlier in the same
  request.
- **Retired after a compaction.** When the client changes its history at or before a
  message (a compaction, an edit, a rollback), that message's pack is no longer inserted,
  unless it is the newest typed message's and still fits the budget. A retired pack stays
  out for good. Items before the client's change keep every byte, so an edit or rollback
  of the last turn keeps the packs of earlier messages; a compaction, which rewrites the
  history from its first item, retires every older pack. The cache monitor counts it as
  the client's break.
- **Same bytes after a restart.** The ledger keeps each pack's size, which packs were
  retired, and a hash of the client's items up to each message (hashes only), so a
  restarted daemon rebuilds the same packs and retires the same ones, a compaction made
  while it was down included. A ledger from v0.0.2 still loads; its conversations keep
  their packs as before.
- Codex's compaction summary is no longer taken for a message the user typed.

### Codex's background requests

- Requests of the approval reviewer, `/review`, task titles and recaps, and memory
  consolidation are told apart by the `x-openai-subagent` header or `client_metadata`
  (any sub-agent except a spawned agent, `collab_spawn`), the turn metadata's
  `thread_source`, the `codex-auto-review` model, or the desktop app's title prompt.
- They get no new pack. Their outputs are shortened as before, their usage is recorded
  under their label, and their `serve.log` line names it.
- A conversation that starts with one is a background session (`proxy-background`): never
  held out, no pack, no router call, tagged on the page, and left out of the holdout
  comparison, "Before and after" and the long-session note. The page counts background
  sessions and requests by label.
- "Import past Codex sessions" leaves out Codex's background threads, read from each
  rollout's `session_meta`, and says how many.
- The request for a compaction's summary (turn metadata `request_kind` `compaction`) gets
  no new pack and is counted under `compaction`; its conversation stays what it was.

### Counters and long sessions

- The page and the status count packs added, not added as already known, not added for
  the budget, and retired, per session and over the sessions not held out (what
  held-out sessions would have added is shown apart). The counts survive a restart.
- Each session shows its mean input tokens per request. A note names the sessions of 50
  or more requests over 150,000 input tokens per request and says what makes requests
  smaller: a new session per task, or a lower `model_auto_compact_token_limit` in
  Codex's config, at the cost of Codex working from a summary. A report only; the
  choice is yours.

### Fixes

- The page's folder picker starts at the home folder when nothing is typed (and no
  workspace limit is set), accepts `~/`, and shows the nearest existing folder with a
  note when the typed one was deleted or moved. Before, it showed an empty list.
- A folder added to lge and later deleted or moved shows as `missing` with a hint to
  remove it, instead of `ready` with its old counts.
- The warning about folders that searches would read names `.ignore` instead of
  `.gitignore` when the folder is not a git repository: `rg` does not read `.gitignore`
  there, so the old advice quieted the warning without changing any search.

### Not verified

- Background requests and the compacted history are recognised as Codex's source builds
  them (codex-rs), and the title request by the desktop app's prompt, whose wording may
  change; none of it is checked against a real Codex capture yet.
- What the pack budget, the follow-up rules and the retirement save is unmeasured until
  the holdout arm or `lge ab` measures it.

## v0.0.2 (2026-11-16)

lge still never changes the model, the reasoning level, the system prompt, tool
definitions, reasoning items, tool calls, patches or diffs. No saving is claimed: the page
shows each session's numbers, and `lge ab` and the holdout arm measure the difference.

### Fixes

- **A pass is stated only when it is certain.** A test, lint or build run becomes one
  `ok` line only when the tool's own closing line ends the output, the process is not
  still running, its exit code is 0 or unknown, the shell did not hide the status (a pipe
  without `pipefail`, `|| true`, `||`, `;`), no line says the run failed (cargo's
  `error: 1 target failed`, go's `FAIL`, `make: *** ... Error 1`, `BUILD FAILED`, ...), and
  the command is one producer. `cargo` counts as a check only for `test`, `build`,
  `check`, `clippy` and `nextest`; `go` for `test`, `build` and `vet`; `golangci-lint` for
  `run`. v0.0.1 could send a `cargo run` that panicked after a warning, or
  `pytest && script`, as `ok`.
- **Warnings are listed with every location**, grouped by rule, instead of
  `ok: N warnings`.
- **Changing a setting no longer re-decides items already sent.** Each item's decision
  is replayed before the settings are read, so switching a rule (on the page, or `lge ab`
  switching arms while another session runs) keeps the prompt cache.
- **A conversation's usage record survives a daemon restart.** Its counters continue,
  its holdout arm is kept, and a ledger of hash prefixes and rule ids (no content) makes
  the items decided before the restart get the same rules again without being counted
  twice.
- The page's API refuses requests whose `Host` or `Origin` is not the daemon's own, and
  POST requests that are not JSON.

### Shortening

Each rule has a mode (`off`, `shadow`, `on`); see `docs/PROXY.md` for the full table.

| Rule | Default | What is new |
|---|---|---|
| `check` | on | Parsers for go test (text and `-json`), go build, go vet, golangci-lint, Maven, Gradle, gcc and clang, and cargo nextest. Every failed Gradle task and Maven goal is kept |
| `search_cap` | on | The closing line names every file left out with its number of matches (up to about 1,000 tokens), then how many more |
| `repeat_pointer` | on | Names the run it repeats (run 2 of `cargo test`) and quotes its first line |
| `inert` | on | New, lossless: escape codes, carriage-return redraws, trailing blanks, runs of 3 or more identical lines |
| `path_fold` | on | New, lossless: path lists written with each folder once, sent only when unfolding gives back the input byte for byte |
| `json_minify` | on | New, lossless: whitespace outside strings removed from JSON outputs |
| `skeleton` | shadow | Was off: now measured on every eligible read of an indexed file, by language and size |
| `line_clip` | shadow | New: search matches over 500 characters clipped around the match |
| `noise` | shadow | New: progress lines of installs, transfers and builds that exited 0 |
| `lockfile` | shadow | New: a lock file read whole shown as its package list |
| `rerun_delta`, `read_delta` | measured only | New: what a diff against an earlier copy would save; never sent |

Running the same command again with nothing changed in between returns its output whole.

### Measuring

- A switch per rule on the page and in `daemon.json` (`rules`); `shadow` counts what a
  rule would save and sends the original.
- A recovery tripwire: a rule in `on` whose outputs are followed by a recovery (a re-run,
  a read of a range a marker named, ...) more than 15% of the time over at least 200
  judged outputs moves to `shadow` for new items by itself. The thresholds are fixed in
  code.
- A holdout arm (`holdout_share`, default 0): a share of new conversations runs every
  rule in shadow, and the page compares the two arms with bootstrap intervals.
- A cache monitor: cache breaks caused by lge (a bug) told apart from Codex changing its
  own history, and cold restarts after an idle gap.
- The fixed prefix per request by tool group, and the tools never called (report only).
- The tokens not sent, summed over every request, net of lge's own packs.
- `lge usage discover` and the page's "Replay past sessions": past Codex sessions run
  through every rule, in memory.
- Request traces in memory, for `lge ab`.

### Codex

- Code-mode scripts with several commands: each printed part is matched to its command
  when the script's shape makes that certain.
- Exec results a script prints as JSON lines: each line's output is decided on its own
  and spliced back with every other byte of the line kept.
- RTK interop: `rtk proxy`/`rtk bypass` are read as the command they run; output RTK
  condensed gets only the lossless clean-up.
- A rewritten request the provider refuses with 400, 413 or 422 is sent once more
  without the rewrites first made in it.
- The fixed-prefix report reads the base instructions from the opening developer message
  and the tools from `additional_tools` items, as Codex's source sends them, and groups MCP
  tools as Codex names them.

### Tools

- `lge init --terse[=on|always|off] [--global]`: an opt-in terse-replies Codex skill,
  and with `always` a short AGENTS.md section. Never on by default.
- `lge init`: the AGENTS.md block gains a line on condensed output; `--batch` adds an
  opt-in line on batching read-only commands.
- `lge ab`: `--variant features|terse|batch`; a preflight before any session
  (`--no-preflight`, `--preflight-only`); `results.jsonl` and `--resume`; the daemon's
  traces per session; `--weights` for billed-equivalent tokens; a bootstrap interval
  clustered by task, the geometric mean of the per-task ratios, and noisy tasks flagged.
- `lge usage discover [--days N] [--json] [--retain]`.

### Not verified

- The multi-command and JSON-line layouts of code mode are built from Codex's source, not
  from a real Codex 0.160 capture.
- No saving is measured yet. The terse and batch lines are unmeasured until
  `lge ab --variant` measures them.

## v0.0.1 (2026-11-15)

First release of token-reasoner (`lge`): a local code graph that sits between Codex and
OpenAI and sends the model less text for the same work, at the same model and reasoning
level.

- **Proxy** (`lge serve`, 127.0.0.1:8787): one line in `~/.codex/config.toml`
  (`openai_base_url`) routes Codex through lge. Adds the graph's context to a message about
  the code, with the conclusions first; shortens test, lint and type-check output to
  failures; caps long searches; points repeated output to its first copy; keeps the prompt
  cache intact; fails open. A page shows input, cached, output and reasoning tokens per
  session.
- **Code graph** on LadybugDB (embedded): 36 languages through tree-sitter (Python,
  TypeScript and JavaScript with imports, routes, tables and queues; 33 more with
  definitions and calls), plus outlines of HTML, CSS, Markdown, SQL, YAML, TOML and JSON.
  Every edge records whether it is verified, inferred or unresolved. Changed files are
  re-indexed before each request.
- **Memory**: decisions and conventions stored by the agent, and every commit and merged
  pull request, recalled with the code they concern.
- **Graph tools** over MCP (HTTP and stdio): search, change impact, execution flow,
  dependencies, exact source, architecture, recall, retain.
- **Install**: `scripts/install-macos.sh` (Rust, OpenSSL 3, build, daemon, Codex
  connection, optional start at login), or Docker.

Tested with real Codex sessions on macOS (codex-cli 0.160.0, ChatGPT login). Token savings
are not measured across a body of work yet; the page shows each session's numbers.
