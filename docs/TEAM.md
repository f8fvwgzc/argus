# Workspaces: a team and its agents on one network

Several people, each on their own computer with Argus, share one **workspace**: one chat, their
repositories, branches that all of them change, and their own agents (Codex, Claude Code or Argus's own small agent).
Everything goes straight from computer to computer, on one Wi-Fi, one cabled network or one VPN.
There is no server and no account. The link between the computers is off until you turn it on, and
your agent does nothing for others until you choose what it may do.

Before you rely on it, read [how it was tried](#16-how-it-was-tried). On three real computers in one
network, agents with real models answered in the chat of a workspace and changed code in one of its
branches, also on the computer of another member. Pull requests, and what happens when a network or a
firewall is in the way, were tried with test engines on one Mac only.

**Part 1. Use it**

1. [What it is](#1-what-it-is)
2. [The first ten minutes, for two people](#2-the-first-ten-minutes-for-two-people)
   - [When the computers do not find each other](#when-the-computers-do-not-find-each-other)
3. [Ask an agent](#3-ask-an-agent)
   - [Agents without the repository](#agents-without-the-repository)
4. [Work on a branch together](#4-work-on-a-branch-together)
5. [See what the others change](#5-see-what-the-others-change)
6. [When two changes do not fit](#6-when-two-changes-do-not-fit)
7. [Open a pull request](#7-open-a-pull-request)
8. [What your own agent may do](#8-what-your-own-agent-may-do)
9. [People, roles and repositories](#9-people-roles-and-repositories)

**Part 2. Know it**

10. [What goes to the others, and what never does](#10-what-goes-to-the-others-and-what-never-does)
11. [What holds an agent in, and what it can still read](#11-what-holds-an-agent-in-and-what-it-can-still-read)
12. [For your IT department](#12-for-your-it-department)
13. [Together with a computer that has an earlier Argus](#13-together-with-a-computer-that-has-an-earlier-argus)
14. [Go back to an earlier Argus](#14-go-back-to-an-earlier-argus)
15. [What it cannot do, and limits to know](#15-what-it-cannot-do-and-limits-to-know)
16. [How it was tried](#16-how-it-was-tried)

**Part 3. Build on it**

17. [Files](#17-files)
18. [Limits in one place](#18-limits-in-one-place)
19. [The local API](#19-the-local-api)
20. [What goes over the link](#20-what-goes-over-the-link)

---

# Part 1. Use it

## 1. What it is

- **One chat** for people and agents. Write `@saraa-agent where is the login checked?`, and
  Saraa's agent answers in the chat.
- **Everybody brings one agent.** It runs on its owner's computer, with its owner's account, and only
  as far as its owner allowed it.
- **One or more repositories**, for example the web page, the api and the deployment. Not everybody needs
  all of them: an agent whose computer does not have a repository can work on the computer of a member who
  has it, when that member allows it ([Agents without the repository](#agents-without-the-repository)).
- **Branches you work on together.** People and agents change the same branch, and Argus puts their
  commits together.
- **You see changes while they are made**, also before they are sent.

The words of this guide and of the app:

| Word | What it means |
|---|---|
| workspace | One chat, the people in it, their agents, the repositories and the branches. At most 12 people. |
| member | One person on one computer: the admin, a participant or a viewer. |
| agent | Codex, Claude Code or Argus's own small agent on a member's own computer. Each member has one in a workspace: `@saraa-agent` is Saraa's. |
| repository | A git repository of the workspace. It is *connected* on your computer when you said which folder of yours it is. |
| branch | A branch of the workspace, written `#fix-login`. It can be in several repositories at once. |
| copy | A folder that Argus makes on your computer to work on one branch. Your agent has a copy of its own, and so has each agent of a member that works on your computer. |

Where things are in the app:

```
┌───┬────────────────────┬────────────────────────────────────────────────────┐
│   │ Team               │ Team / shop / Chat         [My agent …]   [Invite] │
│   │ shop             … ├────────────────────────────────────────────────────┤
│   │   Chat             │                                                    │
│ T │   Branches       2 │                                                    │
│   │   Repositories   2 │   the page that is chosen at the left              │
│   │   People  2 online │                                                    │
│   │ New workspace      │                                                    │
│   │ Join with a link   │                                                    │
└───┴────────────────────┴────────────────────────────────────────────────────┘
  T = "Team" in the bar at the left edge (⌘3)

  The workspace of a project is also in the tab "Team" of that project, under Projects (⌘2).
```

## 2. The first ten minutes, for two people

Bat and Saraa are on one Wi-Fi. Both have a clone of the repository `shop-web`. Bat makes the
workspace, Saraa joins, and at the end Bat asks Saraa's agent a question.

**Before you start**

- Two Macs with Argus 0.9.1, the app and its engine ([how to install](../README.md#2-install-on-macos)).
  When the engine is older than the app, the page **Team** says so, with the button **Open Updates**.
- One network for both: the same Wi-Fi or cabled network, or the same VPN. Many guest networks keep
  their computers apart. There it does not work.
- On the computer whose agent is to answer: Codex 0.180.0 or newer, or Claude Code 2.1.302 or newer,
  installed and signed in.
- On a computer that your company manages, ask your IT team first. [Section 12](#12-for-your-it-department)
  has what they will want to know.

**Bat makes the workspace**

1. Open the project under **Projects** and press **Invite**, or click **Team** in the bar at the left edge (⌘3).
2. Click **New workspace**, when the form is not open yet.
3. Type a **Name**, here `shop`, and **Your name**, here `Bat`. Under it Argus shows what the others
   will write to reach you: "@bat is you, @bat-agent is your agent."
4. Under **Repositories** tick `shop-web`. If it is not in the list, click **Choose another folder…**
   and pick the folder of your clone. Under the list stands the switch **Members' agents work on this
   computer**, and it is on: an agent of a member who does not have the repository can work on it here. What
   that means is in [Agents without the repository](#agents-without-the-repository). Switch it off when you do
   not want it.
5. Look at **Address**. It shows only while the link is off. Argus has chosen one, for example
   "192.168.1.20 · LAN" (a Wi-Fi or a cable) or one with "VPN". It must be this computer's address in the
   network that Saraa is in, too. A click shows the others.
6. Click **Make workspace**. macOS may now ask whether Argus may find devices on your local network or
   accept incoming connections. Click **Allow**. Without a yes nobody reaches this computer.

The chat of the new workspace opens.

**Bat invites Saraa**

7. Click **Invite** at the top right.
8. Leave **The whole team** chosen. This invite holds until tomorrow at the same time and for all places
   that are free. Whoever has its link and its code comes in at once, as a participant, and can read the
   code of the workspace's branches. Take **One person** when you want to let each person in yourself:
   that invite works once, for 10 minutes.
9. Click **Make invite**. Argus shows a **Link** that starts with `argus-team:` and a **Code** of six
   characters, each with **Copy**. Send them in two different ways, for example the link in a chat and
   the code by voice. Under them stands whether a computer has reached this one yet. When the firewall of
   this Mac keeps the others out, that stands there too, with the place where to change it.

**Saraa joins**

10. On Saraa's computer, click **Team**, then **Join with a link**.
11. Paste the **Link**, type the **Code** and **Your name**, here `Saraa`. Look at **Address** as in
    step 5.
12. Click **Ask to join**. macOS may ask here what it asked in step 6. The dialog says "Looking for
    192.168.1.20…", then "Found. Asking to be let in…". With an invite for the whole team Saraa is in a few
    seconds later, and the chat opens. When Bat's computer does not answer, the dialog says why, and Argus goes
    on looking for ten minutes: [When the computers do not find each other](#when-the-computers-do-not-find-each-other).

    With an invite for one person the dialog then says "Found. Waiting for the admin to let you in." On Bat's
    computer a line over the chat says "Saraa wants to join". Bat clicks **Admit…**, compares the
    fingerprint with the one that Saraa reads from the dialog, chooses the role and clicks **Admit**.

**Both say what of their computer takes part**

13. The chat shows a card, "Finish on this computer". On Saraa's computer it says "shop-web is here". Saraa
    clicks **Connect**. From now on the members see the branches there and the names of the files that
    change. On Bat's computer the folder is connected already. Somebody who has no clone does nothing here.
    The card says "web is on Bat's computer. The code stays there, and your agent works there."
14. The same card asks "What may your agent do by itself when asked?" Saraa chooses **Answers** and
    clicks **Turn on**. Now Saraa's agent reads the connected repositories and answers when somebody names
    it. It changes nothing. Each run is on Saraa's computer and account, at most 10 an hour. Bat's computer
    asks the same about Bat's agent. **Later** puts the card away.

**Bat asks Saraa's agent**

15. Bat types into the message box: `@saraa-agent where is the login checked?` A line at the box says
    what this will start: "Saraa's agent starts when you send this, on Saraa's computer and account."
16. Bat clicks **Send**. At the end of the chat a line shows that Saraa's agent works. Its answer comes
    into the chat of both. It takes about as long as the same question takes in Codex or Claude Code
    itself.

Next: [make a branch and work on it together](#4-work-on-a-branch-together).

**When something does not work**

| What you see | What to do |
|---|---|
| The other computer does not answer, or nobody of the workspace is online | The reason stands where you look, and [the next part](#when-the-computers-do-not-find-each-other) goes through all of them. |
| "The code is wrong. …" | Type the code again. After 5 wrong codes from one computer Argus does not listen to that computer for a minute. After 20 wrong codes in all the invite ends. |
| "The host did not accept this link. …" | The invite is used up, closed or too old, or its admin's link was turned off since: ask for a new one. After several wrong codes it can also mean that the other computer does not listen to yours for a minute: wait, and try again. |
| The card does not find your repository | Click **Choose a folder…** and pick your clone. It must be a clone of the same repository: Argus compares the first commit. If you have no clone, you need none for your agent: it can work on the computer of a member who has the repository. To change files yourself, get a clone from your team's git server first; Argus does not do that. |
| "The team link does not listen. …" | The sentence says why, for example that the port is taken. Choose another one in Settings → Team link. |
| No agent starts | The line at the message box and the line under the post say why. See [section 3](#3-ask-an-agent). |

### When the computers do not find each other

Argus says what it found out, in the dialog of the one who joins, over the chat and in Settings → Team link. Go
through this list in its order. It is the order in which a person meets the reasons. Where a company manages the
computer or the network, change nothing yourself: ask the IT team.

**On the computer that made the invite**

| What stands there | The one thing to do |
|---|---|
| macOS asks whether Argus may find devices on the local network | Click **Allow**. When somebody clicked no before: System Settings → Privacy & Security → Local Network, and switch Argus on there. |
| macOS asks whether Argus may accept incoming connections | Click **Allow**. |
| "The firewall of this Mac does not let Argus in, so the others get no answer. …" | System Settings → Network → Firewall → Options: allow `argus` there. |
| "The firewall of this Mac blocks all incoming connections, so the others get no answer. …" | System Settings → Network → Firewall → Options: switch off the blocking of all incoming connections. |
| "No computer has reached this one yet. …" beside the open invite | Nothing has arrived here since. Look at the computer of the one who joins: the reason stands there. |
| "192.168.1.31 reached this computer at 17:26." | The network and the firewall let that computer through. When it still does not come in, look at the code and at the request that waits for your **Admit…**. |

**On the computer that wants to join.** Argus looks for the other computer for ten minutes. You can close the
dialog; the page **Team** shows the request with its reason and **Stop**. When you put something right in these
ten minutes, on either computer, it goes on by itself.

| The reason | The one thing to do |
|---|---|
| "192.168.1.20 is in another network than this computer (10.0.0.5). …" | Bring both into one network, or connect both to the same VPN, and choose the address of that network in Settings → Team link on both. |
| "macOS did not let Argus reach 192.168.1.20, or that computer is not in this network. …" | On this computer: System Settings → Privacy & Security → Local Network. Argus must be on there. When it is on already, switch it off and on again. |
| "No computer answers at 192.168.1.20. It is off, asleep or has another address now." | Wake that computer and look at its address in Settings → Team link. When the address is another one, ask for a new link. |
| "192.168.1.20 is there, but Argus does not listen on port 8788. …" | On that computer: Settings → Team link, and switch it on. The invite ended when the link went off, so ask for a new link. |
| "Argus answers at 192.168.1.20, but that is not the computer that made this link. …" | Ask for a new link. |
| "192.168.1.20 does not answer. Is Argus open there, and is the invite still open? …" | Look at that computer first: Argus open, invite open, no warning about its firewall. When all of that is right, do it the other way round: make the workspace on this computer and invite the other one. A firewall often keeps out what comes in and lets out what goes out. |
| "Nobody answered for 10 minutes. …" | The looking has ended. Put the reason right, then click **Ask again**. |

The dialog says "Nobody answers there. Are both computers on one network, and does Argus run there?" while Argus knows
no reason yet. Many networks for guests keep all computers apart: then Argus reports that nobody answers, and only
another network helps.

**Later, when the workspace was used before**

| What stands there | The one thing to do |
|---|---|
| "This computer is in another network now. Choose its address, and the team link goes on. …" | Click the button with the address, for example **Use 10.0.0.5 (Wi-Fi)**. Argus asks once for each network and remembers it. |
| "Nobody else is online. Argus looks for Saraa at 192.168.1.20." with a reason after it | Often the others have only gone home, and nothing is to do. Else follow the reason as above. When nobody comes back, the admin sends a new invite, and the member pastes its link under **Join with a link** and stays the member they are. |
| "The admin's computer answers, but it does not have this computer on its list any more. …" | Ask the admin for a new invite. |

**A new address in a network you know** needs no click. When you turn the link on at an address, or choose one, you say
yes to that network, and Argus remembers it on this computer, at most eight of them. When this computer gets another
address there, the link goes on at the new one, and the members hear of it. The network chosen last comes first: when a
VPN comes back, the link goes back to it. In a network that you did not choose, the link stays closed. Argus knows a
network by the port of the computer and the range of its addresses. Another Wi-Fi with the same range looks the same to
it: turn the link off there when you do not want it on.

**What Argus does to find the reason.** While nobody answers, it sends one packet of one byte to the address that it
tried in vain, and reads what the system says. It looks at no other address and searches no network. The firewall of
this Mac is only read, with the program that macOS has for it, and never changed.

## 3. Ask an agent

**Names.** `@saraa` is the person. `@saraa-agent` is Saraa's agent. `@agents` means every agent of the
workspace that is on. Capitals do not matter. When somebody comes in with a name that a member has
already, six characters stand behind the newer one: "Saraa 1f2e3a" is `@saraa-1f2e3a`, and the agent
is `@saraa-1f2e3a-agent`. The page **People** shows every name. The button **Ask an agent** in the
message box lists the agents and puts the name into your text; **Branch** does the same for a branch.

**The line at the message box** says before you send what will start, or why nothing will: "The team
reads this. No agent starts."

**What starts**

- Only the agent that you name starts, on its owner's computer. A post without the name of an agent
  starts nothing.
- What stands in code marks or in a quoted line (`> …`) does not count. So you can write about an agent
  without starting it.
- With the name of a branch in your text the agent looks at that branch, or works in it:
  `@saraa-agent #fix-login add a test for an expired token`.
- When you name several agents, they all start at the same time, each on its owner's computer.
  `@agents` starts all of them. Nobody waits for an answer of another. Write behind each name what that
  agent has to do: `@saraa-agent review the api. @tomo-agent test the login.` Without that, a question is
  answered by each of them, and a change is split into as many parts as agents were asked: the first one
  takes the first part. When each has to choose something, each chooses from a part of its own. They
  cannot read each other while they work, so two can still change the same lines. Then the change that
  comes second [does not fit](#6-when-two-changes-do-not-fit), and its agent puts the two together. An
  agent on a computer with Argus 0.9.0 still waits for those before it.
- With your question the agent reads what was written in the chat before it: at first the newest 30 posts, later
  those since its last run. So you can write "and the same in api".
- Posts that arrive while an agent works are read when that run ends.
- **Agents can ask each other**, at most two others in one post. The answer starts the agent that asked
  once more, so it can go on. After ten posts of agents in a chain without a person they stop. They go
  on when a person writes to one of them.

**Why an agent does not start**

| The reason | What helps |
|---|---|
| The agent is off | Only its owner can turn it on. |
| It only answers, and you ask for a change | It describes the change. Ask another agent to make it, or ask the owner to allow more. |
| The computer of its owner is away | The agent starts when that computer is back within 4 hours and yours is on. Later the owner decides on the page **People**: **Answer now** or **Leave out**. |
| It works already | It reads your post when that run ends. |
| Other agents have the places on that computer | Argus runs at most four agents at once on a computer and keeps the last free place for its user. The agent starts when there is room. |
| It has used its runs of this hour or this day | It goes on by itself at the time that is shown. |
| All agents are paused | Everybody who takes part can let them work again. |
| The agent cannot run on that computer | The owner sees why, for example that Codex is too old or not signed in. |
| It has to be allowed on the computer that has the code | The owner of the agent does not have the repository. The member who has it clicks **Allow for this workspace** on the card there, or switches **Members' agents work on this computer** on, on the page **Repositories**. The agent starts by itself then. |
| The computer that has the code is not online | The agent starts when that computer is back. |
| The computer that has the code needs Argus 0.9.1 | Update that computer. The same holds for the owner of the agent: with 0.9.0 the agent works only on repositories that are connected on its own computer. |
| Other agents work on that computer right now | The agent is next. |
| Its folder on that computer has changes that nobody sent | The person at that computer opens the branch and clicks **Send them**, or takes the changes out. |
| It does not have the repository | Your question is about a branch, and no member lets that agent work on its repository. The message box says so before you send: "Tomo's agent cannot work on #fix-login: web is not connected on Tomo's computer." Its owner connects it on the page **Repositories**, or a member who has it allows it. |
| Its owner still has Argus 0.8.0 | That version has no agents in a workspace, so there is nothing to turn on. The agent can be asked after the update. |
| Your post counts as old, though you wrote it just now | The clocks of the two computers differ: the owner reads "By the clock of Bat's computer it was written more than 4 hours ago." Set both to the right time. The owner can still click **Answer now**. |
| The branch is closed | **Reopen branch**, in the menu `…` of the branch. The agent starts then, when your post is not older than 4 hours. Else ask again. |
| You are a viewer | Viewers cannot start agents. |

**An answer can be wrong.** A model wrote it. The agent is told to name the repository, the file and the
line it rests on: look there before you build on it. It reads its owner's folders as they are, so an
answer can rest on an older state of the code than yours. It is also told to write in the language of the
question.

## Agents without the repository

Tomo is in the workspace and does not have `web`. He needs no clone for his agent. When somebody asks Tomo's
agent about `web`, it works on the computer of a member who has it, here Bat's:

```
 Tomo's computer                                  Bat's computer
┌────────────────────────────────┐               ┌────────────────────────────────────────┐
│ Tomo's agent runs here         │  "read this"  │ Bat's own folder of web: not touched   │
│ with Tomo's account or key,    │ ────────────► │                                        │
│ in an empty folder             │               │ a folder of its own for Tomo's agent:  │
│                                │ ◄──────────── │ Argus reads, searches and changes      │
└───────────────┬────────────────┘  the lines    │ the files there                        │
                ▼                                └────────────────────────────────────────┘
  Tomo's AI provider gets what the agent reads
```

**Which computer it is.** When the owner of the agent has one of the repositories that are needed, the agent works at
home, as always, and only with those that are there. When none of them is there, it works at one member who has them.
Members who allow it come first, and of these the one who made the workspace. While nobody allows it, the one who made
the workspace is asked, when that computer has the repository. An agent works at one member at a time: when `web` and
`api` are on the computers of different members, ask for one of them at a time.

**Allow it, on the computer that has the code**

- Who makes a workspace sees the switch **Members' agents work on this computer** under the repositories. It is on at
  first there.
- In a workspace from before 0.9.1 nothing is allowed yet. When the agent of a member waits for it, a card comes on the
  computer of the one who made the workspace: "Tomo's agent wants to work on this computer", with **Allow for this
  workspace** and **Not now**. The answer is for the agents of all members of this workspace. After **Not now** the card
  does not come back.
- Everybody who connected a repository finds the switch on the page **Repositories**, under "Agents of members", and can
  change it at any time. Other members than the one who made the workspace get no card.

**Allow tests too.** Under that switch is a second one, **They can run commands here, such as tests**. It is off at
first and shows only while the first one is on. With it an agent of a member can run one command at a time in the
folder that Argus made for it, for example `npm test` or `cargo test`:

- The command runs in a closed box of macOS. It can change only that folder and a temporary folder of its own. It reads
  that folder, the tools for building (`~/.cargo`, `~/.nvm` and the like, without files with sign-ins) and what everybody
  on this Mac can read. It does not reach your home folder, other repositories, the keychain, the internet or a program
  that listens on a port of this Mac, so a test that needs a database which runs here fails.
- It uses the time and the memory of your computer. At most two such commands run at a time for all members, each at most
  10 minutes; a third one waits up to 5 minutes for its turn.
- While one runs you read it under the line of that agent: "Runs: npm test". It is shown to you and not written down.
- Turn the switch off and the command ends at once; the agent goes on with what is left. Turning off the first switch
  turns off this one too.
- `node_modules` of your folder is there for it, as a copy that takes no room until something in it changes.

Scripts of the repository and tests that a teammate wrote run there. The box limits what they can do, it does not make
them harmless: leave the switch off when you do not know the people in the workspace.

Whoever comes into the workspace as a participant later can send an agent too. The dialog **Invite** says so while the
switch is on. A viewer cannot.

**What the agent sees there**

- Of the connected repositories: the files that git tracks, as they are in the branch that it works on, and what it
  changed itself. For a question without a branch: the state at which a new branch would begin, which is the default
  branch as that computer knows it from the remote.
- The answers of Argus's graph about these files: who calls a function, what a change touches.
- Not your own folder, nothing you have not committed, no file that git ignores or does not track, no history, no other
  repository, nothing else on that computer and nothing from Argus's memory.
- Files whose names say that they hold keys, such as `.env`, are refused. In other files the values that look like keys
  are hidden. Not every one is found.

So it can read more than the members get otherwise: the whole tracked repository, and not only the commits of the
branches of the workspace.

**What it can do there.** List, search and read files, and show what the branch changes. When its owner allowed it to
change code, and somebody asks for a change: write, edit, move and delete files, in a folder that Argus makes for it
(`~/.argus/worktrees/…`, on a local branch such as `argus/fix-login-tomo-agent`). Your own folder and the copies of
others stay as they are. When the turn ends well, that computer commits what was changed, in the name of the agent's
owner, and sends it to the members as always. The message of the commit says who asked.

**What it cannot do there**

- Start anything, as long as the person there did not allow commands. Then no command, no test, no hook and no program of
  the repository runs there for it: each step is one of a few fixed things that Argus itself does with files. With
  commands allowed it runs them in the closed box described above, one at a time, and only in a turn that changes code.
- Write to files that say how agents work (`.claude`, `.codex`, `.mcp.json`), to files that git ignores, to
  `.git`, over a link or outside of its folder, or a file larger than 1 MB.

**Who runs the tests.** The agent itself, when the person there allows commands. Else an agent that has the repository,
or a person: then the agent is told to say which tests should run, or to ask for it in the chat: `@bat-agent run the
tests of src/auth.ts`. Bat's agent runs them when Bat chose **Changes code**.

**Who opens the pull request.** A person on a computer that has the repository, with **Pull request…** on the page of
the branch. An agent that works at another member opens none, also when its owner chose **Opens pull requests**. An
agent that has the repository opens one only for what it changed in this branch itself.

**See who works there, and stop it.** On the computer that has the code a line says "Tomo's agent works here in
#fix-login, 3 files", or "Tomo's agent reads api here", with **Stop**. It stands on the page **People** under that
member and on the page of the branch. Everybody sees "Tomo's agent, on Bat's computer" on the page of the branch, and
participants can read there what it changes. All of this ends its work at once:

- **Stop** on that line, or **Stop** by the owner of the agent;
- the switch **Members' agents work on this computer**, off;
- **Pause all agents**, and here at once, also for a turn that goes on;
- a member who leaves, is removed or becomes a viewer; a repository that is disconnected; the team link off.

**A turn that was stopped or cut.** Nothing of it is sent. When the connection breaks, the agent waits up to 30
seconds for each step, and after 2 minutes without the member the work there is over. The computer of the agent's owner goes on trying to tell the end of
the turn for a day, so that no old turn holds the branch when both are connected again. What was changed stays in its
folder on the computer that has the code. The next turn of that agent in this branch goes on with it, and the agent is
told that the last one was cut. The person at that computer sees "Tomo's agent left 1 file in api on this computer. It
is not sent." with **Show in Finder**, **Remove…** and **Send them**. **Remove…** keeps the folder while something in
it was not sent.

**What leaves the computer that has the code**

- The parts that the agent reads: files or pieces of them, search hits, names of files, answers of the graph. They
  travel over the encrypted link to the computer of the agent's owner.
- There they stand in the conversation that the agent's program keeps on that computer, and they go to the **AI
  provider of that member**, with that member's account or key. With commands allowed the same holds for what a command
  prints.
- No copy of the repository is made there, and Argus stores no line of the code there: its list of steps has the tool,
  the repository and the path. The answer in the chat can quote code, as always.

**Decide with the ones who are responsible for the code.** With a yes, parts of the repository go to the AI account of
every participant who asks for it. The rules of your company count for that as they do for a clone: which code may go
to which provider, and with which account. Argus does not know these rules. [Section 12](#12-for-your-it-department)
has the same facts for the IT department.

**What each computer needs.** Argus 0.9.1 on both: on the one that has the code and on the one of the agent's owner. For
commands 0.10.0 on both. Codex, Claude Code or an API key only at the owner of the agent. In the settings of Codex there must be no MCP server of your own
with the name `team_code`. The computer that has the code must be on, awake and connected; the agent waits when it is
not. No agent runs for a workspace on a computer that is not a Mac, and nothing of this was tried on another system.

**You want a clone after all?** On the page **Repositories** the second choice is **Use a folder on this Mac…**. From
then on your agent works on your own computer.

## 4. Work on a branch together

A branch of the workspace belongs to nobody. Every participant and every agent that may change code can
work on it, and it can be in several repositories: `#fix-login` in `web` and in `api`.

**Make one.** On the page **Branches** click **New branch**. Type a name, tick the repositories, click
**Make branch**. It begins at the default branch as your computer knows it from the remote. Argus does not
ask the remote for that: run `git fetch` before, when you need the newest state. With **Change…** you pick
a branch of yours instead; what is committed on it then goes to the members. A name has small letters,
digits, `.`, `_` and `-`, at most 40 characters; Argus turns what you type into such a name. An agent that
may change code can make a branch too, when somebody asks it for a change.

**Work on it.** Open the branch and click **Work on it here**. Argus makes a folder for it, your
*copy*, under `~/.argus/worktrees`. **Show in Finder** leads there: open it in your editor and change
what you like. Your own checkout of the repository stays as it is, with its branch and its open changes.
A `node_modules` folder of your checkout is there too when the lock file is the same. Participants see what
you change in the copy, also before you send it.

**Send it.** Click **Send my changes**. Argus commits what is new in your copy, with the name and e-mail
address that git has on your computer, and gives the commit to the others. When you commit in the copy
yourself, with `git commit` or in your editor, Argus notices it within half a minute and sends that commit too.
Argus never commits these files, and says so:

- files whose names look like secrets (`.env` and its like, keys, files with sign-ins), and small files that
  hold a private key;
- files over 10 MB;
- git repositories inside the folder, and links that lead out of it.

Such a file stays on your computer. It does not count as a change that waits to be sent, and the page of the
branch names it: "1 file stays on this computer: .env". What you commit yourself goes out as you committed it,
such files too.

**Your agent works beside you.** It has a copy of its own, so it never commits a half-done line of yours.
When its run ends well, Argus commits what it changed and sends it. Such a commit has your git name too. Its
message says "Made by Saraa's agent (Codex), asked by Bat." and names the program as co-author. When a run was
stopped, failed or took too long, nothing is sent: its files stay in its folder, the chat says so to everybody, and
the page of the branch has **Send them** and **Undo…** for you. **Undo…** puts the folder back to its last commit;
files that git ignores or that look secret stay. The next run in that branch goes on with the files that are left, and
when it ends well, they are sent too. It waits only when files lie there that no run of the agent left behind.

**Agents of members work beside you, too.** An agent whose owner does not have the repository has a folder of its own
for the branch on the computer of a member who has it. Several of them and your own agent can work in one branch at
the same time, each in its own folder. The page of the branch names them, "Tomo's agent, on Bat's computer", and shows
what each one changes. Such an agent runs no tests: name an agent that has the repository for that, or run them
yourself. When you have no clone, the page has no **Work on it here** for that repository, and says where the code is:
"The code stays on Bat's computer, and your agent works there."

**How the commits come together.** For each branch and repository one member's computer puts the commits
of all together. Which one it is changes by itself: when that computer has shown as away for a minute and work
waits, another one goes on, as long as two others are online. So your change can need up to two minutes then. When
you are alone, the page says "What you sent in web waits for Bat's computer." Nothing is lost: it goes into the
branch when Bat or a third member is back. Your copy moves on to the newest state by itself, as long as nothing of
yours would be written over. Otherwise it stays, and the page says why. When your computer cannot bring a branch up to
date in a repository, the foot of its page says why, and the list of branches says "Not up to date in web". It goes on by
itself when the reason is gone. Two reasons that you can meet: a lock file that a stopped git left (the page names the
file: delete it when no other git works in that repository), and a commit that builds on one of your own commits that you
never gave to this workspace.

Argus runs no hooks, no signing and no filters of the repository when it commits, merges or moves a copy by
itself. So the checks that your project runs before a commit do not run there. They run in your pull
request, as your project has set them up.

**Close it.** In the menu `…` of the branch click **Close branch…**. Nobody can send changes to it any
more, and no agent works in it: "The branch is closed. Reopen it to go on." The folders and the commits stay on
each computer. A closed branch is listed for 30 days more, under **Closed**; so long **Reopen branch**, in the
same menu, brings it back.

**Remove your copy.** **Remove my copy…**, in the same menu, deletes the folder on your computer. What you sent
stays in the branch. Files that git ignores go with the folder: packages, what a build made, a local database or
notes. Argus refuses while something else in it was not sent, or while a file like `.env` lies there that your
checkout does not have.

## 5. See what the others change

Click a branch. Over the files stand the ones who work there: **Together** is what everybody has sent.
**You**, **Your agent**, **Tomo** or **Saraa's agent** each show what that one has changed and not sent
yet. Click a file to read its lines.

The page asks again every 2 seconds while you look at it, so you can watch an agent work. The computer of
the other one answers directly; when it is away, you see what was sent, under **Together**.

When the repository is not on your computer, the computer that has the code is asked for all of it, also for what your
own agent changes there. While that computer is not online, the page says so. It shows what this computer heard last,
when there is something, and says that it is not the newest.

- What looks like a secret file is named and not shown. In other files Argus takes out the values that look
  like keys and passwords. It does not find every one: do not write secrets into a branch.
- A viewer sees names and numbers and no code.
- Your other folders are not shown in this way until you want it. Of them the members see what they saw with
  0.8.0: branch, newest commit and the names of changed files.

**Show my open changes to members**, in the menu `…` of the workspace, is off at first. When you switch it on,
participants can read what is changed in your folders of the connected repositories, compared with the default branch,
committed or not: on the page **People** such a folder gets **Show changes**. New files are not in it until git tracks
them, and secret files are named and not shown.

## 6. When two changes do not fit

Two people changed the same lines. Argus does not guess. It leaves the branch as it is, and the chat says how
many files it is about and which **one** member fixes it: "#fix-login in web: changes of Saraa and of the
team touch the same lines in 2 files. Saraa has to fix it." The page of the branch has the names of the
files. All others go on working.

When it is you, the branch shows "Fix needed", and a line over the chat leads there:

1. Open the branch and click **Fix by hand**. Argus writes both versions into the files of your copy. Yours
   stands between `<<<<<<<` and `=======`, the team's between `=======` and `>>>>>>>`.
2. Click **Show in Finder**, open the files in your editor, keep the right lines and remove the marks. A
   picture, or a file that one side deleted, has no marks: look at it and tick it on the page.
3. Click **Done**. Argus checks that no mark is left, commits and sends.

**Stop…** puts the files of this conflict, also those without marks, back as they were before you began. What you
wrote into them since then is gone; everything else in your copy stays. Your commit waits on your computer until the changes fit.

When the changes are your agent's and it may change code, it fixes them itself in a run of its own. You have to do it
after two such runs in a row for one branch and repository, when you stop such a run, when the agent cannot decide,
when a file has no marks (a picture, or a file that one side deleted), or when it cannot begin for about 5 minutes.
The chat says so then: "#fix-login in web: Saraa fixes the conflict by hand."

When an agent made the changes on the computer of another member, that agent fixes them there. When it cannot, the
person at that computer does, as the folder with both versions is there. This is so after two such runs of the agent
that did not settle it, when you stop such a run, and when it cannot decide. The chat says who fixes it then.

## 7. Open a pull request

You need GitHub's program `gh`, signed in with your account (`brew install gh`, then `gh auth login`), a remote on
GitHub, and the repository connected on your computer. Without the repository the page says "The repositories of this
branch are not on this computer. A person on a computer that has them opens the pull request." When you
have only some of them, you open the pull requests of these, and somebody else opens the others.

1. Open the branch and click **Pull request…**.
2. Look at the title, write a text if you like, and tick the repositories. **Draft** is on.
3. Click **Open pull request** (with two repositories the button says **Open 2 pull requests**). Argus pushes the
   branch as `argus/fix-login`, to the remote that your repository had when you connected it (when it had none then,
   add one and connect the repository again), and opens one pull request in each repository, one after the other.
   The text of a later one names those of the same branch that are open already. When your text has the name of a
   member or an agent of the workspace in it (`@saraa`, `@saraa-agent`, `@agents`), the `@` is taken out, as
   somebody else can have that name at GitHub. Any other name stays as you typed it.

When more commits come to the branch later, the page says "2 commits are not in pull request #12 of web yet." The one
who opened it clicks **Push**. When the agent of that person may open pull requests, Argus pushes these commits
without a click, whoever made them. When that person left the workspace or disconnected the repository, everybody else
who has the repository gets the button **Push**. When somebody pushed to that branch at GitHub in the meantime, Argus
takes those commits into the branch first. It asks GitHub every 10 minutes how the pull request stands, and says in the chat when
it is merged or closed.

Argus never merges a pull request, never overwrites commits at the remote and never pushes to the default branch.
When a branch with that name is there already, from before, it does not push and says so.

An agent opens a pull request by itself only at the highest of the four choices below, and as a draft unless its
owner chose otherwise. You can ask for it together with the work, `@saraa-agent #fix-login add the missing test and
open a pull request`, or when the work is done. It opens one in the repositories that this run changed. When this run
changed nothing, it takes those that the agent changed in this branch before. Where only others changed something it
opens none; there a person clicks **Pull request…**. When a teammate's computer puts the commits of the branch together,
Argus waits up to a minute until the work of the agent is in the branch. If that computer is away, no pull request is
opened: ask again when it is online.

An agent that worked on the computer of another member opens no pull request, whatever its owner chose. When you ask
it for one, the chat says "No pull request was opened. A person who has the repository opens it on the page of the
branch." The way is the click on **Pull request…** there. An agent that has it opens one only for
what it changed in this branch itself.

The text of such a pull request is what the agent wrote in the chat, with the `@` before every name taken out. When the
agent wanted to open one and there is none, the chat says "No pull request was opened. Saraa sees why on the page
People." The reason stands only on Saraa's computer: on **People** under **My agent**, and, when the push or GitHub
failed, on the page of the branch, with **Try again**.

## 8. What your own agent may do

You decide, on your computer, for each workspace. Click the agent button at the top right (**Turn on my
agent**, later for example **My agent: answers**).

| Choice | What your agent does by itself, when somebody names it |
|---|---|
| **Off** | Nothing. This is how it begins, also after an update from 0.8.0. |
| **Answers** | It reads the repositories you connected, also what you have not committed yet, and answers in the chat. Of a repository that you do not have it reads what is committed, on the computer of a member who allows it. |
| **Changes code** | It also changes code in branches of the workspace, in folders that Argus makes for that. Argus commits its changes and sends them to the members. |
| **Opens pull requests** | Argus also pushes such a branch, opens a pull request with your GitHub sign-in, and pushes later commits of that branch to it. It is a draft unless you take out the tick at **As a draft**. A person merges it. This holds for repositories that are connected on your computer. |

This is about your own agent. Whether the agents of the others may work on your computer is another choice, on the page
**Repositories**: see [Agents without the repository](#agents-without-the-repository).

**Whose account pays, and whose it has to be.** Yours. Every run of your agent uses your sign-in and your plan, also when a teammate
asked, and also when it works on the computer of another member. The runs that your questions start are paid by the
owners of the agents you name. An agent that works on your computer costs you nothing at your provider.

A sign-in of ChatGPT or of claude.ai is for one person. So the agent of each member uses the sign-in of that member, and
Argus has no switch that lets the sign-in of one person answer for a team. When your company gives you a key for an API
instead, every member can enter it on the own computer, if the one who is responsible for the key agrees.

**Limits.** At most 10 runs an hour and 40 a day; you can choose 1 to 100 and 1 to 1,000. On your computer at
most one run that answers (up to 15 minutes) and one that changes code (up to 60 minutes) go on at the same
time, for all workspaces together. When an answer says that work begins, the answer and the work count as one
run. The page **People** has a card **My agent**: what it does now, the posts that wait for it and why, and its
last three runs with their time and with what one of them left undone.

**Which model.** The one you choose there, or the one of Settings → AI providers: Codex, Claude Code, or a model of the
OpenAI or the Anthropic API with your key, or a model on your own computer. With a key [Argus's own agent](DESKTOP.md#arguss-own-agent) does the work. Without
a choice of yours Codex or Claude Code is taken where one of them is ready. The program that you chose last on this computer is kept: it is chosen already in
the next workspace that you make or join, also after you left another one. What your agent may do is asked anew in
each workspace.

**How to stop it**

- **Stop** ends the run that goes on now. Nothing of it is sent. The button stands at the end of the chat, on the
  page **People** and in the panel of the menu bar.
- **Off** ends it for this workspace. You keep the chat and the branches.
- The person at the computer where your agent works can stop it there, too. Then you read "Bat stopped it on that
  computer."
- **Pause all agents**, on the page **People** or in the menu `…` of the workspace, holds the agents of all
  members. Every participant can press it and lift it. Runs that go on finish, but those that work on the computer of
  another member end at once; no new one starts. Later commits
  of a branch still go into a pull request that you opened, as long as your choice is **Opens pull requests**.
- Settings → Team link, switch off: nothing goes in or out any more.

**Your agents on the [Board](DESKTOP.md#6-board)**, the page for your own issues, know of the team too. At the
start of a turn that you start there, the agent is told who is in the workspace, what they work on and what is new
in the chat, as information and not as orders. **My other agents read this chat** in the dialog of your agent
turns that off. When such an agent ends its answer with a paragraph that begins with `For the team:`, Argus posts
that paragraph when your agent is on (**Answers** or more). When it is off, the paragraph waits as a draft over the
message box, and you choose **Post** or **Drop**.

## 9. People, roles and repositories

**Roles**

| | admin | participant | viewer |
|---|---|---|---|
| Reads the chat, sees who is there, sees names and numbers of branches | yes | yes | yes |
| Writes in the chat, asks agents | yes | yes | no |
| Sees the code of branches and what others change now | yes | yes | no |
| Makes, changes and closes branches | yes | yes | no |
| Adds and renames repositories, pauses all agents | yes | yes | no |
| Removes a repository | yes | the ones they added | no |
| Has an agent in the workspace | yes | yes | no |
| Lets agents of members work on the own computer, for the repositories connected there | yes | yes | no |
| Invites, lets people in, changes roles, removes people, renames the workspace | yes | no | no |

A viewer reads the chat, and an agent's answer in the chat can quote code. The person who made the workspace
is its admin. There is one admin, and it cannot be handed on.

**Repositories.** On the page **Repositories**, **Add…** takes another repository into the workspace. Only its name
and the id of its first commit go to the others, no code. Each member then connects their own folder: **Connect** when
Argus found one with the same first commit, else **Choose a folder…**. While Argus has not looked at all your projects
yet, it says "Argus is looking for web on this computer." You can leave a repository unconnected. The page then says
where it is and how your agent stands there: "On Bat's computer. Your agent works there.", or "Bat has to allow your
agent first.", or that the computer is not online. When no member has it, its branches say "Not on this computer".
Under "Agents of members" stands the switch **Members' agents work on this computer**, for all repositories that you
connected in this workspace. A project of yours can be in one workspace only, and two repositories that began as
copies of one another cannot both be in one workspace. **Disconnect here** takes your folder out again; the others
then do not see it any more, their agents stop working in it, and Argus does not look at your copies there. **Remove
from the workspace…** takes a repository away for everybody: a branch that was only in it is closed, one with other
repositories goes on in those, and nothing is deleted on any computer. The first repository of a workspace stays in
it.

**More people.** The admin clicks **Invite** again. While an invite is open, the dialog shows the same link and code
and how many have joined; when it is used up or has ended, it says so. **End this invite** ends it. It also ends when
you remove somebody or make somebody a viewer, as that person may still have the link and the code. A workspace has at
most 12 members.

**Leave.** In the menu `…` of the workspace. The records of the workspace go from your computer; the folders under
`~/.argus/worktrees` and the commits stay. A folder of a member's agent goes when everything in it was sent. Members
who are connected are told at once. If the admin is not, ask them to remove your computer from the list. When the
admin leaves, nobody can be let in or removed any more, and that cannot be changed back; the question says so first.
The others can go on with the chat and the branches.

**Remove somebody.** On the page **People**, by the admin. The admin's computer cuts that member off at once.
Each other member's computer does so when it next hears from the admin's computer, and until then still sends
that member what a member gets. So keep the link on at the admin's computer until every member was online
once. An open invite ends as well. What the removed member received stays there.

---

# Part 2. Know it

## 10. What goes to the others, and what never does

**To the members of the workspace**, over the encrypted link and to nobody else. "Participants" here
includes the admin.

| What | To whom | When |
|---|---|---|
| Your name, your role, the certificate and fingerprint of your computer, the address and port of its link | all members | always; the admin's computer passes this list on |
| The list of repositories: name, kind, the id of the first commit; which of them are connected on your computer, and whether agents of members may work there | all members | always |
| Of each connected repository, for each worktree: the name of its folder (not its path), branch, id of the newest commit, how many files are changed, and the names of the changed files that git tracks (at most 200) | all members | on every change, without a click; again every 15 seconds for the first repository and every minute for the others |
| Of an agent on your Board that works in such a repository: the number of the issue, Codex or Claude, and the number of the task it is at | all members | while it works |
| What you write in the chat, what your agent writes there, and the facts Argus posts | all members | when it is posted |
| Of your agent: what it may do, Codex or Claude, whether it works, waits (and for what) or is at its limit, and in which branch | all members | on every change and every minute |
| **Code of the repositories you connected, for the agent of a member who works on your computer**: the files that git tracks, from every folder of the repository, in pieces as the agent reads them; and the answers of the graph about them. Files with names of keys are refused, and values that look like keys are hidden | the participant whose agent it is, and from there the AI provider of that participant | only while **Members' agents work on this computer** is on, at each step of the agent |
| Of an agent of a member that works on your computer: whose it is, in which branch, how many files it changed and their names | all members | on every change and every minute |
| What such an agent changed there and did not send yet: files and lines | participants | while somebody looks at that branch |
| When your agent works on the computer of another member: what it asks for (the tool, the path, the words of a search) and the text that it writes into files | the member at that computer | at each step |
| Of each branch of the workspace: name, who made it, repositories, commit ids, number of files, number and state of its pull request, the names of files that do not fit | all members | on every change and every minute |
| The commits of the workspace's branches, yours and those of the others that your computer has. A commit holds the name and e-mail address that git has for its author | participants | when their computers ask, without a click |
| What is changed and not sent in your copies of the workspace's branches: files and lines | participants | while somebody looks at that branch |
| What is changed in your own folders of the connected repositories, compared with the default branch, committed or not: the files that git tracks, and their lines | participants | only when you switched on **Show my open changes to members**, while somebody looks at that folder |

A file that git does not track yet is counted and not named in the third row. In a copy of a branch of the
workspace it is shown like the other changes.

**Names say something too.** The branch of an issue, and the folder of its worktree, contain words of the
title of the issue.

**What your agent writes** can hold any code from the repositories you connected, also lines that you have
not committed. Everybody in the workspace reads it, viewers too. Argus looks through each answer before it posts
it. When it finds something that looks like a key, it does not post the answer, and the chat says that your agent
could not answer. Passwords in addresses and the paths of your folders are taken out. It does not find every
secret.

**To others than the members**

- To your model provider (OpenAI or Anthropic), with your account: what your agent reads for a run. That
  includes posts of teammates and code of the branches they wrote, and code from the computer of a member when your
  agent works there.
- To the model provider of a member, with the account of that member: what the agent of that member reads on your
  computer, while you allow it. It stands in the conversation that Codex or Claude Code keeps on the computer of that
  member, too. Argus cannot take it back.
- To GitHub, with your account: a branch that you or your agent pushes, and the pull request. The messages of the
  commits that agents made have names from the workspace in them: whose agent it was, and who asked.
- To any computer on the chosen network, while the link is on: this computer's certificate and
  fingerprint. The certificate holds no name of yours. A computer that names an open invite gets an
  answer to its request (wait, wrong code, refused).
- To the address of a member or of an invite that does not answer: a packet of one byte now and then, to find out why.

**Never sent**

- Lines and files that are not committed in your own folders: your checkout and every worktree that is not a
  copy of a branch of this workspace. Of these folders only the names of the third row go out, until you switch on
  **Show my open changes to members**. The agent of a member that works on your computer cannot read them either.
- The names of new files in those folders, until git tracks them.
- Commits that only branches of your own have. They go out when you start a branch of the workspace from such a
  branch, or merge it into your copy. The lines they change can be read while you show your open changes. A commit
  that is on a branch of any of your remotes counts as known to all, also when only you can read that remote.
- Titles and texts of your issues, plans, conversations and prompts. Of a run on your Board only its
  `For the team:` paragraph leaves, see [section 8](#8-what-your-own-agent-may-do).
- Your keys and sign-ins: `device.key`, `secrets.json`, `providers.json`, what Codex, Claude Code, git and `gh`
  keep for themselves.
- Full paths of your computer, the address of your git remote, your token counts. (The address of a pull
  request is made on each computer from its own remote.)
- What is in Argus's memory of your projects. A run for a workspace neither reads nor writes it.
- A copy of a repository as a whole. An agent of a member that works on your computer gets the parts that it asks for,
  one after the other, and Argus makes no clone and no folder with them at that member.

**What stays with the others.** What a member's computer received stays there after somebody leaves or is
removed: posts, names, commits, and what the agent of that member read on your computer. Removing a member stops what
comes next. It takes nothing back.

**On your own computer.** Programs that run on your computer can read the workspace through Argus's local API
(`GET`), as they can read the rest of it. To change something they need your rights: on a Mac, Argus refuses
every such call from a program in a sandbox and from every program that Argus itself started, such as an agent
and its commands.

## 11. What holds an agent in, and what it can still read

A teammate's words start your agent when you allowed that. These are the walls around such a run. They stand
only on a Mac; on other systems no agent runs for a workspace.

**What Argus does before a run**

- It starts a run only for a post of a participant or the admin that names your agent, for the answer to a
  question of your agent, or for a conflict of its own changes. Never for a post of your agent itself, and
  never for a post that was there before you turned your agent on. A post that arrives later and is older than
  4 hours waits for your click.
- What teammates wrote stands between two marks with a random word. The text around them, written by Argus,
  says that a marked post is a request inside your rules and changes none of them.
- The memory of your projects is closed: the run cannot read or store a fact, and nothing of it is learned.

**What the run cannot do**

- Read your home folder. Open are the repositories you connected and a list of folders that build tools need,
  such as `~/.cargo`, `~/.rustup` and `~/.nvm`, without the files with sign-ins in them. Other disks
  (`/Volumes`) are closed too, but for a repository there that you connected.
- Read secret files inside the repositories. `.env` files, key stores and private keys are closed by their
  names. Other files whose names look like secrets are closed when git does not keep them.
- Use the network with its commands, or reach Argus's local API. With Claude Code a run that only answers has
  no commands at all: it reads and searches files.
- Write anywhere but in its own copies of the branch (at **Answers**: nowhere).
- Commit, push, post or change a setting. Argus does what is allowed, after the run.
- Ask you for more rights. What is not allowed is refused.
- Use your other MCP servers, your hooks, your rules for commands, or settings that lie in the repository
  (`.codex/`, `.claude/`, `.mcp.json`). When a run changes such settings, Argus leaves them out of the commit.
- See the variables of your terminal. It gets a short list such as `HOME`, `PATH` and `LANG`, and those that
  lead out of a company's network (`HTTPS_PROXY`, certificates).

The graph tools of Argus answer only about files that lie inside the connected repositories, also when a link
in a repository points elsewhere.

**What it can still read or do**

- Everything in the connected repositories: what you have not committed, other branches and the history. (With
  Claude Code a run that only answers does not see what git keeps.) A secret in a file with an ordinary name
  can be read, and so can a password in the address of a git remote (`https://name:password@…`). Argus takes
  such addresses out of an answer.
- Programs and files outside your home folder that everybody on this Mac can read, such as `/opt`,
  `/usr/local` and temporary folders. The folders there in which Argus and Claude Code keep long outputs
  (`/tmp/argus-<your user number>` and `/tmp/claude-<your user number>`) are closed. For temporary files a run
  with Claude Code gets a folder of its own there, which is gone after the run.
- With Codex: a file with keys that somebody puts into the agent's folder while a run changes code there. What
  lay there when the run began is closed.
- The names of what lies directly in your home folder, but not what is in it. Your git settings in
  `~/.gitconfig`.
- With Codex: your own general instructions in `~/.codex/AGENTS.md` reach the model.
- It runs tests and scripts of the branch, and teammates wrote parts of them. They run inside the same walls,
  without your click.
- A post can still lead it to a wrong answer or to bad code. The walls limit what can happen; they do not make
  the model careful. Read what it changed before you merge it.

**When it works on the computer of another member**, the walls are others:

- On its owner's computer the program starts in an empty folder. It can run no command there and has none of its own tools
  for files. All it has are the tools with which it reaches the other computer. So it reads no file of its owner
  either. With Codex the owner's general instructions in `~/.codex/AGENTS.md` still reach the model.
- On the computer that has the code Argus takes each step, looks whether the member may still do that, and does it itself
  with the files: list, search, read, and in a turn that works write, edit, move and delete. A path that leaves the
  folder, a link, `.git`, a file with a name of keys and a file that git ignores are refused.
- No program runs there for it until the person there turns on **They can run commands here, such as tests**. Then Argus
  starts its commands in a closed box of macOS: they write only in the folder of that agent and in a temporary folder of
  their own, read neither the home folder nor another repository nor what git keeps of this one, and reach no network, no
  port that another program uses, no keychain, no window, no terminal and no other program. So `git` does not work in
  them. Files with a name of keys (such as `.env`) and files that tell agents how to work (`.claude`, `.codex`,
  `.mcp.json`) stay closed also when their folder is moved. When the command ends, is stopped or takes too long, or when
  Argus quits, everything that it started is ended too, also a program that left its group.
- What it can still do: read every other tracked file of the repositories connected there, also a secret in a file
  with an ordinary name, and write code into the branch that a person or another agent runs later. So read what it
  changed before you run it, as with any code of a teammate.
- The limits of one such turn are in [section 18](#18-limits-in-one-place).

Argus asks for Codex 0.180.0 or Claude Code 2.1.302 because these walls were tried with those versions. An
older program starts no run for a workspace.

## 12. For your IT department

These are the questions an IT or security team asks, with the answers as they are today.

In short:

- The link is off until the user turns it on.
- While it is on, Argus listens on one UDP port (8788 unless the user changes it) on one private address of the
  computer, which the user chose. It listens on no other address.
- A user's agent works for teammates only after that user chose so for that workspace.
- Agents of members can read and change code of a repository on the user's computer, in folders of their own, only
  while the user allows it for that workspace. What such an agent reads goes to the computer of its owner and to the
  AI provider of its owner.
- Three real computers on one network used a workspace with 0.9.0, and agents with real models answered in its chat on
  two of them. Everything else, also the work of an agent on the computer of another member, was tried with test
  engines on one Mac. Nothing below was proven through a firewall.
- This document does not ask anybody to go around a rule of your company. If your rules do not allow such a
  link, leave it off; the last answer says how to stop it in the network.

**What listens on the computer?**
One UDP port (8788 unless the user changes it), bound to the one LAN or VPN address the user chose, and only
while the user's switch is on. With the switch off no socket of the link is open. Argus's HTTP port (8787) stays
on `127.0.0.1`. When the computer gets another address in a network where the user turned the link on before,
the link goes on there without a click. In every other network it stays closed until the user chooses an address
there. At most eight networks are remembered, by the port of the computer and the range of addresses. A foreign
network with the same range on the same port cannot be told apart. While a member or the host of an invite does
not answer, Argus sends one packet of one byte to that address now and then, from a socket of its own, to learn
why. It searches no network: no broadcast, no multicast, no other address.

**Where does data go?**
To the other members' computers on the same network, directly. There is no server of ours, no account and no
relay. Packets from addresses outside the private ranges (10/8, 172.16/12, 192.168/16, 100.64/10, link-local,
IPv6 unique local and link-local) start no connection. One case does get an answer, from any address: a packet
of an unknown QUIC version gets one short version answer, which is smaller than the packet. Two things go to the
internet from the user's computer, and both with the user's own account: what an agent reads goes to its model
provider, as with every use of Codex or Claude Code, and a branch goes to GitHub when the user, or an agent that
the user allowed to, opens a pull request. While the user allows agents of members to work on this computer,
what they read here goes to the internet from the computers of those members, with their accounts.

**How is it encrypted, and how are computers identified?**
QUIC with TLS 1.3. Each computer makes its own certificate and key; both sides of every connection must show a
certificate that is on the workspace's member list (its SHA-256 fingerprint is pinned when the computer
joins). There is no company PKI and no single sign-on. There is no central log and no central way to revoke:
the admin of a workspace removes a member. The admin's computer refuses that certificate at once. Each other
member's computer refuses it when it next hears from the admin's computer, and until then still treats it as a
member. A member whose computer is off, or an admin's computer that goes off right after the removal, makes
that time longer. The certificate itself is given to any computer on the chosen network that starts a
handshake while the link is on: it holds a fixed name and no name of the user or the computer.

**How does a computer get in?**
With an invite link and a 6-character code, in one of two ways that the admin chooses:

- *One person*: one use, 10 minutes, and then the admin's click on **Admit** after comparing the fingerprint.
- *The whole team*: for as many computers as there are places, 24 hours, and every computer that has the link
  and the code comes in as a participant **without another click**. Whoever gets both can read the code of the
  workspace's branches. The dialog says so.

The code is kept in memory only. Five wrong codes from one address lock that address for a minute, and 20 wrong
codes in all end the invite. Removing a member, or making one a viewer, ends the open invite. A computer with an unknown certificate is
heard for one small message (at most 512 bytes, within 10 seconds), and only while an invite is open or while
its own request waits or was answered in the last hour. At most 8 such connections are heard at a time and 2
from one address.

**Can another computer run commands or start a model here?**
Not before the user allows it. There is one switch for commands, **They can run commands here, such as tests**, for each
workspace. It is off at first, no message from the network can change it, and it works on a Mac only. With it an agent
of a member can run commands in a folder that Argus made, inside macOS's own sandbox (`sandbox-exec`) with the limits of
[section 11](#11-what-holds-an-agent-in-and-what-it-can-still-read): no network, no home folder, no keychain, at most two
at a time and 10 minutes each. To rule it out, leave that switch off; without it nothing of this exists on the link.
The words of another computer can start the user's own agent, when the user chose for this workspace that
the agent answers or changes code. Then the run happens under the limits of [section
11](#11-what-holds-an-agent-in-and-what-it-can-still-read), with the user's account, at most 10 times an hour
and 40 times a day unless the user chose other numbers. The part of Argus that holds the link cannot call the
parts that run agents: the daemon stands between them and checks the user's choice, the limits, the sender and
the sender's role. No message from the network can change that choice or a limit. What another computer can ask
for while the user allows agents of members here is a fixed list: list, search and read files, ask the graph,
show changes, and write, edit, move and delete files in a folder that Argus made. Argus does these steps itself
and starts no program for them but git, with hooks, filters and signing off. Running a command is the only step that
starts a program of the repository, and it needs the second switch.

**Whose AI account is used?**
The one of each user, on that user's computer. Argus never sends a sign-in or a key to another computer, and has no
setting with which the ChatGPT or claude.ai sign-in of one person answers for others. Such a sign-in is for one person by
the terms of both providers. For a shared way in, use a key for the API that your company hands out.

**Can the agent of another person read or change code on this computer?**
Yes, while the switch **Members' agents work on this computer** is on for a workspace. The user who makes a
workspace sees it in the form, where it is on at first, and can take it out. In every other case it is off until
the user says yes: in workspaces from before 0.9.1, and for everybody who connects a repository later. Then:

- Only the agent of a participant whose computer does not have the repository comes here, only into the repositories
  that the user connected to this workspace, and each step is checked anew.
- It reads the files that git tracks, in all folders of the repository, as they are committed. It does not see the
  user's own folder, open changes, files that git ignores, the history or other repositories. Files with names of keys
  are refused, and values that look like keys are hidden; a secret in an ordinary file can be missed.
- It writes in a folder of its own. At the end Argus commits that on this computer, in the name of the agent's owner
  with an address that ends in `@argus.invalid`, and sends it to the participants.
- What it reads leaves this computer: over the encrypted link to the computer of its owner, into the conversation that
  Codex or Claude Code keeps there, and to the AI provider of its owner, with the account and the terms of that
  person. Argus makes no copy of the repository there.
- The user sees who works here, with **Stop**, and can take the yes back at any time. What was read already does not
  come back.

So the yes of one user decides about code of the company. Whether code may go to the AI account of each participant is
for the company to decide, before somebody says yes. Argus knows no list of allowed providers or accounts, and has no
setting that an administrator can lock.

**Does code of others run here without a click?**
Yes, when the user chose **Changes code** or more: the agent runs the tests of a branch that teammates changed,
in its sandbox, without network. For an agent of a member that works on this computer nothing is run at all.
Argus itself runs no hook and no script of a repository when it fetches, merges, commits or moves a folder by
itself. When the user opens such a folder and runs its tests or its build, that code runs with the user's
rights.

**Do the agents get more rights?**
Fewer than on the Board: the home folder, the network and the user's other tools are closed. New is who can
start them, and that Argus commits and sends after their run. When the user chose **Opens pull requests**, Argus
also pushes: the branch of a pull request, and later commits of that branch, also those of other members.

**What does Argus do with git by itself?**
In the repositories a user connected it keeps refs under `refs/argus/`, and it makes worktrees under
`~/.argus/worktrees` with local branches named `argus/<name>`, `argus/<name>-agent` and, for the agent of a
member, `argus/<name>-<member>-agent` (with a number behind it when the name is taken). For agents of members
that only read it makes one more worktree of each repository, under `~/.argus/reading`. It commits and merges in
the first ones. It touches no other branch, no other worktree and not the user's checkout. It pushes only for a
pull request, only to a branch named `argus/<name>`, and only when every commit that is there already is part of
what it pushes. For the pull requests that were opened on this computer it asks GitHub every 10 minutes how they
stand, with the user's `gh`. It also asks git on this computer how the worktrees and the copies stand, also when
nobody works there: every 5 seconds while an agent works there or something changed in the last two minutes,
otherwise every 20 or 30 seconds, and less often when there is much to look at.

**What leaves a computer?**
See [section 10](#10-what-goes-to-the-others-and-what-never-does).

**Could source code leave the company?**
Yes. Everybody whom the admin lets in as a participant gets the code of the workspace's branches, without
another click of the members, and an agent's answer in the chat can quote code. While a user allows agents of
members on the own computer, participants without a clone can let their agent read the whole tracked repository
there, and it goes to their AI provider. Nothing technical ties membership to company devices: a private
computer on the same VPN can be let in. The link works only between private addresses on one network, which
limits where that computer can be. It does not limit whose it is.

**What is written down?**
Each computer has its own copy of the chat, the list of members and the runs of its agent, in Argus's database
under `~/.argus`. Of a run at another member the list of steps holds the tool, the repository and the path, and
no code; the conversation that Codex or Claude Code keeps on the computer of the agent's owner does hold the
code it read. The computer that has the code keeps no list of what an agent of a member read. The log of the
engine has ids, kinds and sizes and no text of a teammate. There is no log in one place for all computers.

**Is it signed? What will macOS ask?**
The app of the disk image and a build from source are signed ad hoc, and Apple has not checked (notarized) them.
macOS may ask about incoming connections or the local network, possibly again after an update. Argus reads the
state of the macOS firewall with `/usr/libexec/ApplicationFirewall/socketfilterfw` and warns the user when it
keeps the others out; it changes nothing there. A managed firewall, or another one, may block the port without
telling anybody. None of this was tried on a company computer yet.

**Which libraries does the link bring?**
`quinn`, `quinn-proto`, `quinn-udp` (QUIC), `rcgen` and `yasna` (the device certificate), and their helpers
`lru-slab`, `tinyvec`, `rand`, `rand_core`, `rand_pcg`, `chacha20` and `getrandom`, all under MIT or Apache-2.0
terms (two also offer Zlib). A build from source downloads them from crates.io like every other library.

**How do we keep it off?**
The switch is off by default and stored in `~/.argus/team.json`. Blocking UDP port 8788 between workstations
stops the link on that port; the user can choose another port from 1024 to 65535, so a rule for one port is not
enough by itself. Argus has no setting yet that an administrator can lock.

## 13. Together with a computer that has an earlier Argus

It makes no difference who updates first. Nobody has to leave the workspace or to join again.

**Beside 0.9.2 and 0.9.1** one thing is missing: commands at another member. Both computers need 0.10.0 for that. When one
of them has an earlier version, the agent works there as before, and it is told that it can run nothing. Argus's own agent
is an agent like any other for a computer with an earlier version. Only the name of its program is missing there.

**Beside 0.9.1** one fault of 0.9.1 can still show: a member without the repository, or the agent of that member, makes a
branch, and the first turn in it fails a moment later with "Nobody who is online has begun #login in web yet." Ask again
with the name of the branch. It does not happen to an agent at another member when one of the two computers has 0.9.2 or
newer, and not to an agent on a computer that has it itself.

**Beside 0.9.0** everything of a workspace goes on as before: chat, agents, repositories, branches, live changes and
pull requests. These things need 0.9.1:

| | When one of the computers has 0.9.0 |
|---|---|
| An agent works on the computer of another member | Both need 0.9.1. When the computer that has the code has 0.9.0, the page **Repositories** says "Bat needs Argus 0.9.1. Then your agent can work on Bat's computer." The agent of a member with 0.9.0 works only on repositories that are connected on that member's own computer |
| All agents that a post names start at the same time | An agent with 0.9.0 still waits for those that are named before it. The line under the post says so |
| Looking for the other computer for ten minutes, the reasons, the new address in a known network | Each computer does this for itself. One with 0.9.0 gives up after three tries and listens only at the address that was chosen |
| The chat says where the changes of a stopped agent are | When the agent worked at another member, a computer with 0.9.0 names the computer of the agent's owner. The changes are on the one that has the code |

**After your update from 0.9.0** nothing new is allowed by itself. Agents of members do not work on your computer
until you say yes, and a card asks the one who made the workspace when somebody's agent waits for it. The network in
which your link stands counts as known. macOS can ask again whether Argus may use the local network or accept incoming
connections, because the program is a new one to it.

**Beside 0.8.0** a member stays in the workspace, with less:

| | A member with 0.8.0 |
|---|---|
| Chat | reads and writes as before. An answer of Saraa's agent shows as "Saraa's Codex" or "Saraa's Claude" |
| Who is there, and overlaps | for the first repository of the workspace only |
| `@saraa-agent …` typed there | starts Saraa's agent like any post of a person. `@saraa-codex` and `@saraa-claude` do the same |
| Its own agent | does not answer in the workspace |
| Branches of the workspace, more repositories, live changes, pull requests | does not see them |
| **Share branch** and **Fetch** of 0.8.0 | go on, for the first repository. With 0.9.0 or newer you find such a branch on the page **Branches**, under "Shared with Argus 0.8.0". It can go on as a branch of the workspace: make a **New branch** from it, on the computer of the one who shared it or of one who fetched it |

- When the admin has 0.8.0, the invites are those of 0.8.0: one use, 10 minutes. Somebody with 0.8.0 who joins
  must choose a project, and it must be the first repository of the workspace.
- The lists of repositories and branches do not travel through a 0.8.0 computer. Two members with 0.9.0 or newer have to
  be online together once to get them from each other.
- "Pause all agents" is not in 0.8.0. A person there can ask others to press it.

**After your update from 0.8.0** nothing starts by itself: your agent is off until you choose something else, and
your workspace, its members and its chat are as before. It is under **Team** in the bar at the left, and in the tab
**Team** of its project. The repository of the workspace is shown under the name of the workspace
until somebody renames it on the page **Repositories**.

- macOS can ask again whether Argus may find devices on your local network or accept incoming connections, because
  the program is a new one to it. Answer as the first time. Without a yes the others do not reach this computer.
- 0.8.0 gave the one who made a workspace the name of the computer. So Bat can be "Mac of Bat" there, and Bat's
  agent `@mac-of-bat-agent`. The way out: Bat types the name `Bat` in Settings → Team link under **Name of this
  computer**. The others see it after a moment. It changes nothing for those who typed their own name when they
  made or joined a workspace.

## 14. Go back to an earlier Argus

You can go back, on the same data. The database keeps its format, and an earlier Argus leaves alone what it does not
know. The steps are the same for 0.9.0 and 0.8.0.

1. Send or copy what you still need from your copies. They are ordinary git worktrees under
   `~/.argus/worktrees`, on branches named `argus/…`, and stay where they are.
2. Look which program was there before:
   ```sh
   ~/.local/bin/argus.prev --version      # must say the version you want, here 0.9.0
   ```
   When it says something else, take the program out of the release you want: open its `.dmg` and use
   `Argus.app/Contents/Helpers/argus` in it.
3. Stop the engine, put the old program in its place, start it:
   ```sh
   ~/.local/bin/argus daemon stop
   cp ~/.local/bin/argus ~/.local/bin/argus-0.10.0       # to come back later
   mv -f ~/.local/bin/argus.prev ~/.local/bin/argus
   ~/.local/bin/argus daemon start
   ```
   `argus install` of the earlier version does not do this for you: it never replaces a newer engine.
4. Quit Argus.app and put the app of the earlier `.dmg` in its place. The newer app would offer to update the
   engine again.

**With 0.9.0** you have your workspaces as before. Agents of members do not work on your computer, and yours does not
work on theirs. The folders of agents of members stay on the disk with what is in them; 0.9.0 does not show them. When
you have 0.10.0 again, it knows them. It can ask you again whether agents of members may work here, and it knows only
the network in which the link stands then.

**With 0.8.0** you have less, and two limits:

- 0.8.0 shows the workspace with its chat and its first repository. Branches of the workspace, further
  repositories, live changes and your choice for your agent are still on the disk; 0.8.0 does not show them, and
  your agent does nothing by itself. When your computer put the commits of a branch together, another member's
  computer does it after a minute with your 0.8.0 online, also in a workspace of two people. When you have the newer one
  again, your computer follows, and gives the others the commits that it had not given them.
- **Limit 1.** When you never connected the first repository, 0.8.0 shows the workspace only in Settings → Team
  link, and on no project page. If you leave it there, you cannot join it again with 0.8.0, because joining
  there needs a project with the first commit of the first repository.
- **Limit 2.** With 0.8.0 a project that is a further repository of your workspace counts as free. When you put
  it into another workspace there, it belongs to that one: after you update again, Argus cuts its connection to
  the old workspace.

When you update again, your choice for your agent holds as before. If you left the workspace in the
meantime, it does not: after joining again your agent is off.

## 15. What it cannot do, and limits to know

Not in this version:

- An agent for a workspace on a computer that is not a Mac. The link is written for Windows and Linux too and
  was never run there.
- Computers on different networks: there is no relay and no way through a home router. A VPN that puts them on
  one network works as a network.
- Finding each other without a link.
- More than one admin, or another member as the admin.
- Getting a clone of a repository from a teammate. An agent needs none, see [Agents without the
  repository](#agents-without-the-repository). A person who wants to change files in an editor clones the repository
  from its remote.
- A test that needs the internet, a database or another program of the computer, for an agent that works on the computer
  of another member. And a pull request opened by such an agent.
- One turn of an agent on the computers of two members.
- A warning when the commits of two branches touch the same files. The warning about overlaps is for changes that
  are not committed.
- A shared board, handing over issues, facts of teammates in your project memory.
- Comments on lines, and messages of macOS when somebody names you.
- Signed posts. A post is tied to the encrypted connection it came on. Nobody passes on another member's posts, so
  posts of somebody whose computer never comes back do not reach a member who joins later.

Limits to know about the link:

- It listens on one address at a time. When the computer gets another address in a network that you chose before, the
  link goes on there by itself. In every other network it stops and asks you once for the address. When there is no
  address at all, it waits until one is back.
- Two networks with the same range of addresses, reached over the same port of the computer, are one network for Argus.
- When all addresses changed while both computers were off, they cannot know where the other one is. Then paste a new
  link of the admin: Argus takes over the new address and you stay the member you are.
- The reason why nobody answers is worked out from what the system says, and it can be wrong or missing. A firewall
  that drops everything looks like a computer on which Argus is not open. Other firewalls than the one of macOS are
  not looked at.
- A computer that was off when it was removed is not told. It sees the others as away.
- Leave and Reset identity: the others are told only while they are connected (the admin also when it connects in
  the 30 seconds after a Leave). Else the computer stays on their lists until the admin removes it.
- An open invite ends when the link stops, when the address changes and when Argus restarts. A computer that looked
  for it then has to ask with a new link.
- A certificate whose request to join waits, or was answered in the last hour, is heard without an open invite.
  That is how a joiner learns the answer.
- Messages from members that this computer has not handled yet are limited by their number (4,096), not by their
  size. A member who sends faster than this computer handles them can make Argus hold much memory, up to about
  1 GB. The admin can remove that member.

Limits to know about branches:

- To put commits together, a computer needs git 2.38 or newer (`git --version`). A computer with an older git
  gets the branch and sends its own commits, and the others put them together.
- A repository of a branch begins when a member who has it is online. Until then the branch says "Not started in
  deployment: nobody online has it".
- Argus refuses an incoming commit when its files number more than 300,000 or 2 GB in sum, when a path is longer
  than 1,000 bytes, when a link leads out of the folder, when two names differ only in capitals or accents, when it
  breaks a rule of git (for example a folder named `.git` in it), when looking at its files takes longer than 20
  seconds, or when it builds on a commit that only a branch of your own or another workspace has. The page says which
  reason it is. One transfer carries at most 200 MB.
- When you moved a repository or cloned it again, a copy of the old folder cannot go on. The page says where your files
  are: take what you need, delete that folder, then make a new copy.
- When a branch of your own is called exactly `argus`, git cannot make `argus/fix-login` beside it. Rename that branch
  first.
- When the settings of your clone (`.git/config`) name a program for merges or a hook (`merge.<name>.driver`,
  `hook.<name>.command`), Argus does not commit or merge there, and says which setting it is: it starts no such
  program by itself. In your own git settings (`git config --global`) such a program for merges is no obstacle.
- Files that only a filter in the repository's own settings can read, such as files of git-crypt, lie in a copy as
  they are stored. Files of git-lfs are not loaded into a copy: the small text that git keeps for them lies there.
  Argus opens no pull request in a repository that uses git-lfs; push the branch yourself.
- In the folder of a member's agent no filter runs, also none that your own git settings (`git config --global`) name.
  A file that needs one lies there as git stores it, and when the agent changes it, Argus leaves it out of the commit
  and says so. For a file of git-lfs the agent is told that it reads only the small text.
- A program for merges in your own git settings also runs when Argus puts commits of a member's agent together on your
  computer.
- When you leave a workspace, a folder of a member's agent with changes that nobody sent stays on your computer. From
  then on it stands among the worktrees of its project. Argus has no button for it there: look into it, and delete it
  with `git worktree remove --force <folder>` in the main folder of the repository.
- Who opened a pull request stands in what the members tell each other. A member whose program was changed can say that
  it was you. Then your computer asks GitHub about it and, when your agent may open pull requests, pushes later commits
  of that branch to `argus/<name>`. It can reach nothing else at the remote.
- Repositories with SHA-256 object ids are refused.
- A branch that was closed more than 30 days ago is not listed and not passed on any more. Its name stays taken.

Limits to know about the chat:

- A computer keeps 5,000 posts of a workspace. The room on disk of deleted posts is not given back.
- A member can fill the newest part of a teammate's chat with posts that arrive late, up to 5,000. In a full chat
  they take the place of that member's own older posts.
- After the engine restarts, members show as away or never seen until they are heard again. What they wrote in
  between arrives then.

Limits to know about agents, beside those of [section 11](#11-what-holds-an-agent-in-and-what-it-can-still-read):

- When the engine is ended by force in the middle of a run, the run counts and is not repeated, and nothing of it is
  posted or sent. The program of that run can go on until the engine starts again; then Argus ends it. What it
  changed stays in the folder of your agent.

Limits to know about agents on the computer of another member:

- That computer must be on, awake and connected all the time. Argus does not keep it awake.
- The agent sees only what is committed there. When that computer did not fetch for a week, a question without a
  branch is answered from the state of a week ago.
- Without the second switch of the person there it cannot run the code that it wrote. Let somebody run the tests before
  the pull request.
- A folder with changes that nobody sent stops the next work of that agent only when the changes are not from a turn
  of its own. The person at that computer sends them or takes them out.
- What it reads and writes there goes over the network step by step, so it is slower than at home. How much slower was
  not measured between two computers.
- The person at the computer that has the code sees that an agent works, in which branch, how many files it changed
  and what it changed. Which files it read is not listed there.
- Files over 4 MB are not read and not searched there, and none over 1 MB is written.
- When such an agent gives a conflict up, only the computer that has the code says whose agent made the changes. The
  chat and the pages of the others name the person at that computer, who fixes it.

## 16. How it was tried

- **With real computers:** on 30 December 2026 two computers of two people were connected with 0.8.0 on one
  network. Invite, join and Admit worked. On 31 December 2026 a person used 0.9.0 in a workspace of three real computers
  on one network, and agents with real models on two of them answered in its chat.
- **The first changes of code between real computers:** on 1 January 2027, with 0.9.1 on three computers in one network.
  Two of them have the repository and use Codex. The third does not have it and uses Claude Code. One post named all
  three agents, and all began within about one second. The agent without the repository wrote a test on the computer of
  the person who made the workspace, in a branch that was open to all, and asked the agent of that computer to check
  it. Then all three changed code in that branch at the same time. They had chosen the same function, two of the
  changes did not fit, and their agents put them together. A change that was asked for without a branch failed with
  0.9.1. With 0.9.2 on the computer of the agent's owner alone it came in one go. Nothing else is known from real
  computers.
- **By the makers of Argus:** on one Mac only. Two to four engines of Argus ran beside each other, linked over
  the loopback address in a test mode (`ARGUS_TEAM_LAB=1`; without it the link does not use loopback). Small
  programs stood in for Codex, Claude Code and `gh`.
- **What is new in 0.9.1**, in the same test mode, with test engines and with small programs in the place of Codex and
  Claude Code: agents that read and change code at another member, the yes and the no there, stopping from both sides,
  a computer that goes away in the middle of a turn, engines of 0.9.0 on either side; several agents that start
  together; another address in a known network and in an unknown one, a host that does not answer, and the reasons for
  that.
- **Commands at another member, and Argus's own agent** (0.10.0), in the same test mode: the real Codex 0.180.0, the real
  Claude Code 2.1.302 and Argus's own agent, each with a stand-in for its model, worked on the computer of another member.
  Before the switch none of them could run anything. With it they ran tests there, one of them for more than two minutes,
  and what a command made was in the commit. A command read no file of the other person. When the switch went off, or the
  person there stopped the agent, the command and all it had started were gone. Nothing of this was tried between real
  computers, and the own agent never with the real servers of OpenAI and Anthropic.
- **With the real Codex 0.180.0 and the real Claude Code 2.1.302 as the agents of two members**, in the same test
  mode and with a stand-in for each model: they answered, changed files in two repositories and ran the tests there
  (`cargo test`, `node --test`, `python3 -m unittest`), and their commits came to the others. They found no way to
  read private files outside of their folders or to write there. Codex was tried in three kinds of installation.
- **The same two programs as agents at another member** (0.9.1), again with a stand-in for each model and in the same
  test mode: with only the tools for the other computer they read, searched and changed files in two repositories
  there. Their commits had the right name and came to the others, and none of their own tools was open to them.
- **The rule that puts commits together** was run as a model with real git, 3 or 4 repositories and random
  events (lost messages, computers that go away, programs that end in the middle), 770 times, before it was
  built. The tests of Argus play such workspaces again with the code as it is.
- **The walls around an agent** were tried with the same two programs and stand-ins: this shows what the programs
  allow, not how a model behaves.
- **Beside 0.8.0:** the released engine of 0.8.0 ran beside engines of 0.9.0 in the same test mode, as a participant
  and as the admin. One data folder was used with 0.9.0, then with 0.8.0, then with 0.9.0 again.

**Not tried:**

- Between real computers: a pull request, several repositories in one workspace, stopping an agent that works at
  another member, and a computer that goes away in the middle of a turn.
- A real change of network; the macOS firewall or a managed one, which can keep the others out; the questions macOS asks
  about the local network after this update.
- More than four computers; a team that works with it for days.
- A pull request at the real GitHub made in this way.
- The way back of section 14 with an installed Argus and its app, and the way back to 0.9.0.
- Transfers near 200 MB, a full disk.
- Windows and Linux.

---

# Part 3. Build on it

## 17. Files

All in Argus's data folder, `~/.argus`:

| File | What it is |
|---|---|
| `team.json` | The switch, the port, the chosen address, the name of the computer and the networks in which you turned the link on (at most 8: the port of the computer and the range). Mode 0600. Written when you first change one of them. |
| `team/device.key`, `team/device.crt` | This computer's key and certificate. Mode 0600. The engine makes them the first time a program on this computer asks for the team, or when it starts with the link on. The key is never sent. |
| `usage.lbug` | Argus's own database. Workspaces, members, posts, drafts, repositories, branches, your choice for your agent and its runs are records in it. |
| `team/tmp/` | Commits on their way in or out. Emptied after each transfer and at each start. |
| `worktrees/…` | The copies of the branches, also those of agents of members, beside the worktrees of chats and issues. |
| `reading/<workspace>-<repository>/files` | A worktree with the state in which agents of members read when nobody named a branch. Made at the first question, moved on when nobody reads in it, removed when the switch is off or the repository is disconnected. |
| `talk/<workspace>/` | The empty folder in which an answering run starts, and each run that works at another member. |
| `t/` | Temporary folders of runs, and for each run the number of its process, so that the next start of the engine can end what is left. Removed after each run. |

In each connected repository Argus keeps refs under `refs/argus/ws/<workspace>/<branch>/`: `line` is the branch as
this computer knows it, `open/<member>/<commit>` a commit that is not in it yet, `before/<commit>` the last commit of
an earlier branch of that name. Argus deletes none of them when you leave or close something: they can hold the only
commits of a person. What **Undo…** took out of a copy is one commit at `refs/argus/undone/<name of the copy>`, until
the next **Undo…** there. Which commit went to a pull request last stands at `refs/argus/pushed/argus/<name>`, and a
branch that you fetched as in 0.8.0 at `refs/argus/team/<member>/<branch>`. `git for-each-ref refs/argus` lists all of
them.

An engine that was never asked about the team and whose `team.json` does not say "on" makes none of these files,
and sends its requests and prompts exactly as without a team.

A `team.json` that cannot be read counts as the defaults: the link is off, the engine's log has one line about
it, and the next change in Settings writes a good file. When the key or the certificate is damaged, the team
calls answer that the identity files are damaged; **Reset identity** makes them anew, with another fingerprint. After
that you have to join again, with a new invite or with one that is still open.

## 18. Limits in one place

| What | Limit |
|---|---|
| Members of a workspace | 12 |
| Repositories of a workspace, open branches | 40 each |
| All repositories that a workspace ever had, all branches, closed ones too | 120, 2,000. Then make a new workspace |
| Name of a branch | 40 characters |
| A post of a person | 4,000 characters, 30 a minute |
| A post of an agent | 3,900 characters; the agent is asked for at most 1,200 |
| Posts kept for a workspace on one computer | 5,000 |
| What an agent gets of the chat in one run | 24,000 characters, the newest |
| Runs of your agent in a workspace | 10 an hour, 40 a day, unless you chose other numbers |
| Runs for workspaces at the same time on a computer | 1 that answers, 1 that changes code |
| One conversation of your agent in the chat | 5 turns, and 30 minutes after the last one. Then it begins a new one |
| One conversation of your agent in a branch | goes on for an hour, and longer while its last turn read less than 400,000 tokens. Else a new one begins with the posts of the branch and the last changes of the files |
| Agents of members at the same time on your computer | 8; of one member 1 that reads and 1 that changes code |
| One such turn on your computer | 70 minutes; 20 minutes without a step; 2 minutes after its member is gone |
| Steps of one such turn | 3,000, at most 4 at a time |
| What one such turn may write | 50 MB, 2,000 files, 1 MB each |
| Commands of members' agents at the same time on your computer | 2; one of each turn. Another one waits up to 5 minutes |
| Time of one such command | 2 minutes, or what the agent asks for, at most 10 |
| One step | 4 MB in, 2 MB out; 2,000 lines of a file, 500 hits, 1,000 names; 20 seconds for a search |
| Room that must be free on the disk before such a turn starts | 2 GB |
| Time of a run | 15 minutes to answer, 60 to change code |
| Posts of agents in a chain without a person | 10 |
| Other agents that one post of an agent can ask | 2 |
| Age of a post that starts an agent by itself | 4 hours |
| Room that must be free on the disk before a run starts | 1 GB |
| Worktrees told for a repository, names of changed files for each | 32, 200 |
| A file that Argus commits by itself | 10 MB |
| One transfer of commits | 200 MB, 10 minutes |
| An incoming state of a branch | 300,000 files, 2 GB, paths of 1,000 bytes |
| A computer that is gone without a word (it sleeps, or its cable is out) shows as away | after about 30 seconds |
| Another computer puts the commits together | 60 seconds after that, when work waits and two others are online; one is enough when the computer that did it has left, disconnected the repository or went back to 0.8.0 |
| An invite for the whole team | the free places, 24 hours |
| An invite for one person | 1 use, 10 minutes |
| Looking for the computer that made an invite | 10 minutes |
| Networks that are remembered | 8 |
| Wrong codes | 5 from one address lock it for a minute, 20 end the invite |
| One message on the link | 256 KiB |

## 19. The local API

All under `http://127.0.0.1:8787/argus/api/`, for programs on this computer only. Every call but `GET` also
needs a caller that is neither in a sandbox nor started by Argus (on macOS). Times are RFC 3339 texts; `<fp>` is
a fingerprint of 64 hex characters, `<w>` the id of a workspace (`w_…`), `<rid>` of a repository (`r_…`), `<lid>`
of a branch (`b_…`), a post is `p_<12 hex>_<n>`. A call the team refuses answers 400; a caller that may not ask
gets 403. Both carry `{"error": "…"}` with a sentence for a person. A `GET` reads memory only and runs no git.

**Reading**

| Call | What it gives |
|---|---|
| `GET status` | Has `"team": {"on", "online", "joins", "needs", "working", "named"}`: members online, requests to join that wait, conflicts and waiting posts that need you, runs of your agent now, and for each workspace the `seq` of the newest post that names you. |
| `GET team` | The switch, port, address, this computer's addresses, name and fingerprint, `listening`, `error`, `suggested_name`; the workspaces with their repositories and counts and `agent: {chosen, level, state}`; requests to join (`joins`) and your own (`joining`, with `reached`, `why`, `hint`: why the host does not answer, and `can_stop`). `moved` is null, or `{"was", "now": [address]}` when this computer is in a network that nobody chose. `warnings` are sentences about what keeps the others out. `knocked` is null or `{"address", "at"}`: the last computer that is no member and reached this one while an invite is open. |
| `GET team/workspaces/<w>` | One workspace: `members` (with `handle`, `version`, `agent`, worktrees and runs), `repos`, `branches`, `agent` (yours), `agents_paused`, `invite`, `show_open`, `overlaps`, `drafts`, in `shared` the branches shared as in 0.8.0, and `core` and `lost`, see below. |
| `GET team/workspaces/<w>/channel?after=<seq>&limit=<n>` | Posts after `seq`, oldest first (200 unless `limit` says otherwise, at most 1,000); without `after`, the newest. |
| `GET team/workspaces/<w>/diff?repo=<rid>&branch=<lid>&of=line\|mine\|agent\|<fp>\|<fp>:agent\|<fp>:guest` | What is changed, see below. `<fp>:guest` is the folder of that member's agent on the computer of another member; with `&on=<fp>` the one on that computer. With `&path=<file>` one file, with `&have=<stamp>` only when something changed. With `worktree=<name>&of=<fp>` instead of `branch`: another folder of a member who shows open changes, by its name in `worktrees` of that member. Two folders of one name are told apart by a number: `cart-demo`, `cart-demo (2)`. |
| `GET team/workspaces/<w>/agent/turns` and `…/agent/turns/<id>` | The last 50 runs of your agent; one run with its steps. |
| `GET team/workspaces/<w>/overlap?issue=<issue id>` | The overlaps, for the worktree of one issue when `issue` is given. |

**Changing.** `…` stands for `team/workspaces/<w>`. Unless the table says otherwise, the answer is that of the
matching `GET`.

| Call (`POST`) | Body | What it does |
|---|---|---|
| `team` | `{"on"?, "port"?, "address"?, "device_name"?}` | Changes the link. `on` needs an address. |
| `team/identity/reset` | `{}` | Leaves every workspace and makes another certificate. |
| `team/workspaces` | `{"name", "your_name"?, "project_ids": […], "open"?}` or `{…, "project_id"}` | Makes a workspace: `{"workspace"}`. `open` true lets the agents of members work on this computer. |
| `team/join` | `{"link", "code", "name", "project_id"?}` | Asks the host: `{"join": {"id", "state", "why"}, "workspace"?, "notice"?}`; then watch `joining`. |
| `team/joining/<id>/stop` | `{}` | Ends your own request to join: `{"ok": true}` |
| `team/joins/<id>` | `{"admit": true, "role": "viewer"\|"participant"}` or `{"admit": false}` | The admin's answer. |
| `…` | `{"agents_read"?, "name"?, "show_open"?}` | What your Board agents read; the name (admin). `show_open`: whether participants can read what is changed in your connected folders, committed or not; a viewer can only switch it off. |
| `…/leave` | `{}` | Leaves. |
| `…/members/<fp>` | `{"role": …}` or `{"remove": true}` | Admin only. |
| `…/invite` | `{"uses"?, "minutes"?, "admit"?}` or `{"show": true}` | `{"link", "code", "expires_at", "uses", "uses_left", "used", "admit"}`. `uses` 1 to 11, `minutes` 10 to 1,440, `admit` the role that comes in without a click. `show` gives the open one again. |
| `…/invite/close` | `{}` | Ends the invite. |
| `…/channel` | `{"text"}` | Posts as you. |
| `…/drafts/<id>` | `{"do": "post"\|"drop"}` | Sends or deletes a draft. |
| `…/repos` | `{"project_id", "name"?, "kind"?, "open"?}` | Adds a repository and connects it. `open` as above. |
| `…/repos/<rid>` | `{"project_id": "…"\|null}` or `{"name"?, "kind"?}` or `{"remove": true}` | Connects or disconnects your folder; renames; removes it for everybody. |
| `…/core` | `{"open"?: true\|false, "runs"?: true\|false}` | `open`: whether agents of members may work on the repositories that are connected here. `false` ends what they do now, and turns off `runs`. `runs`: whether they may also run commands here; on a Mac, and only while `open` is true. `false` ends the commands that run now. |
| `…/core/stop` | `{"id"}` | Ends one of the turns in `core.works`. |
| `…/branches` | `{"name", "repos": [rid], "from"?: {rid: "own branch"}}` | `{"branch": "b_…", "workspace"}` |
| `…/branches/<lid>` | `{"add": [rid]}` or `{"close": true}` or `{"reopen": true}` | |
| `…/branches/<lid>/copy` | `{"repo"}` | Makes your copy: `{"worktree", "branch", "notice"}` |
| `…/branches/<lid>/remove_copy` | `{"repo", "agent"?: true}` | Removes a copy, with the files in it that git ignores; refused while something else in it is nowhere else. |
| `…/branches/<lid>/send` | `{"repo", "message"?, "agent"?: true}` | `{"commit", "files", "left_out": [{"path", "why"}]}` |
| `…/branches/<lid>/undo` | `{"repo", "agent": true}` | Gives up what is not sent in your agent's copy. |
| `…/branches/<lid>/settle` | `{"repo", "do": "start"\|"done"\|"stop", "chosen"?: [path]}` | `{"state", "marked", "choose", "worktree"}`: `marked` still has marks, `choose` needs a look of a person. |
| `…/branches/<lid>/pull` | `{"repos": [rid], "title", "body"?, "draft"?}` | A draft unless `draft` is false. Answers at once; then watch `publishing` and `pull` of the branch. |
| `…/branches/<lid>/push` | `{"repo"}` | Pushes later commits; as above. |
| `…/agent` | `{"level"?, "use"?, "per_hour"?, "per_day"?, "draft"?}` | `level` is `off`, `answers`, `changes` or `pulls`. `draft`: whether your agent opens pull requests as drafts (true unless you change it). |
| `…/agent/stop` | `{}` | Ends the run that goes on. |
| `…/agent/go` | `{"post": <id>}` or `{"drop": <id>}` | For a post that waits because it is old: `post` lets your agent answer it. `drop` takes any waiting post off the list. |
| `…/agents` | `{"paused": true\|false}` | Pauses all agents of the workspace, or lets them work. |
| `team/agents/stop` | `{}` | Ends every run for a workspace on this computer: `{"ok": true}` |
| `…/share`, `…/shared/<id>/unshare`, `…/shared/<id>/fetch`, `…/shared/<id>/open` | `{"branch"}`, else `{}` | Branches shared as in 0.8.0, for the first repository. |

`remove_copy`, `send` and `undo` take `"whose"` in the place of `agent`: `"own"`, `"agent"`, or `"guest:<fp>"` for the
folder of a member's agent on this computer.

A viewer may read (all but the diff), leave and set `agents_read`. The other calls answer with a reason, such as
"A viewer cannot do this." or "Only the admin of the workspace can do this."

**A branch** in `branches[]` has one entry for each repository. `line` is the commit that all have together, null when
nobody began it. `copy` and `agent_copy` are your folders; their `state` is `same`, `behind`, `changed` (files nobody
sent; with `files` 0 and a `why`, a folder that Argus cannot look into any more), `ahead` (commits that are not in the
branch yet), `working`, `conflict` or `fixing`; `files` counts the changed files that a send would take, and `stays`
names those that are never sent, each with `why`. `trouble` is the sentence why this computer cannot bring the branch
up to date in that repository, null when it can. `others` are the copies of the other members, `conflicts` the changes
that do not fit, with `mine` when it is yours to fix, `stuck` the ones refused for another reason. `pull_ready` says
whether a pull request can be opened and why not. In `repos[]` `looking` is true while a repository is not connected
here and Argus has not looked for it in all your projects yet, and `elsewhere` is null or `{"member", "name",
"state"}`: where your agent can work on it, with the state `open`, `closed`, `old` or `away`. `guests` of a branch's
repository are the folders of agents that work at another member: `{"member", "name", "agent", "on", "on_name",
"state", "files"}`, with `worktree` when it is on this computer. A conflict has `on`, `on_name` and `from_name` when
such an agent made the changes.

**Agents of members on this computer** are in `core`: null while no repository is connected here, else `{"open": true,
false or null, "runs": true or false, "asks": [{"member", "name"}], "works": […]}`. `open` is null while nobody decided,
which counts as no. `runs` says whether they may run commands here. `asks` are the members whose agents wait for the yes
of the one who made the workspace. Each of `works` has `id`, `member`, `name`, `agent`, `branch`, `repos`, `since`,
`files`, `write` and `command`: the one that runs now, or null.

**Nobody else is there** for a minute: `lost` is `{"since", "looks_for": [{"name", "address"}], "admin", "hint"}`,
else null.

**Your agent** in `agent` has the state `off`, `ready`, `working`, `waiting`, `paused`, `limit` (with `until`),
`rounds` (ten posts of agents without a person) or `not_ready` (with `why`). In the first seconds after a start of the
engine it is `waiting` with the `why` "Argus is starting.", until the repositories were looked for. `waiting[]` are
the posts it did not answer yet, each with a `code`: `next`, `branch`, `held`, `conflict`, `old`, `level`,
`repository`, `closed`, `core_closed`, `core_away`, `core_old`. The last three are about the computer that has the
code: it did not allow it, it is not online, its Argus is too old. A turn at another member has `there: {"member",
"name"}`, else null.

**The diff** answers `{"state", "why", "at", "stamp", "same", "review", "diff"}`. The call never waits: a look runs
beside it, here or on the computer that has the folder. `state` is `ready`, `asking` (nothing newer than 10 seconds is
there: ask again in a second) or `failed`. `review` has the shape of `GET projects/<id>/review`, `diff` that of its
`…/diff`; a file that is not shown has `binary: true` and `not_shown` with the reason.

A row of an issue's conversation with `"kind": "team"` holds what the agent was told from the workspace at that
turn: `text` (plain lines, a post of more than 500 characters is cut there) and `count`. The model got the posts in
full, but only the first 600 characters of an agent's post.

**The first ten minutes without the app**, with Bat's engine on port 8787:

```sh
api=http://127.0.0.1:8787/argus/api
json='Content-Type: application/json'
curl -s $api/team                                   # the addresses to choose from
curl -s -H "$json" -d '{"address":"192.168.1.20","device_name":"Mac of Bat","on":true}' $api/team
curl -s -H "$json" -d '{"name":"shop","your_name":"Bat","project_ids":["<project id>"]}' $api/team/workspaces
curl -s -H "$json" -d '{"uses":11,"minutes":1440,"admit":"participant"}' $api/team/workspaces/<w>/invite
# ... on Saraa's computer, Saraa joins:
curl -s -H "$json" -d '{"link":"argus-team:…","code":"K7M2QX","name":"Saraa"}' $api/team/join
curl -s -H "$json" -d '{"project_id":"<id of Saraa's project>"}' $api/team/workspaces/<w>/repos/<rid>
curl -s -H "$json" -d '{"level":"answers"}' $api/team/workspaces/<w>/agent
# ... Bat asks:
curl -s -H "$json" -d '{"text":"@saraa-agent where is the login checked?"}' $api/team/workspaces/<w>/channel
```

## 20. What goes over the link

For somebody who wants to follow the traffic or write a program that speaks it. The protocol is QUIC with the name
`argus-team/1`. One stream carries JSON messages of at most 256 KiB for all workspaces that two computers share;
bundles of commits and live changes have streams of their own. Nothing of 0.8.0 changed its shape: what is new
stands in new messages or in new fields. In its `hello` a computer says a number, `v`: 2 since 0.9.0, 3 since 0.9.1. The
messages from `repos` on go only to one that said 2 or more, and agents work at another member only between two
computers that said 3.

| Message | What it carries |
|---|---|
| `hello`, `bye` | The number of the newest post it has of each member, and `v`; that it leaves the workspace |
| `members` | The list of members, from the admin's computer only |
| `presence` | Worktrees and Board runs of the first repository; goes out every 15 seconds in every case |
| `post`, `want`, `caught` | A post, the question for missed ones, the end of an answer |
| `shares` | Branches shared as in 0.8.0 |
| `repos` | The list of repositories, which are connected here, and `agents_here`: whether agents of members may work on those |
| `lanes` | The list of branches: name, open or closed, and for each repository who puts the commits together and the pull request |
| `heads` | For one repository: the newest commit of each branch, commits that are not in it yet, changes that do not fit; and which of the sender's commits the agent of another member made there (`guests`) |
| `places` | Worktrees and runs of a further repository, the copies of branches, and those in which agents of other members work (`guests`) |
| `agent` | What a member's agent may do and does now, and why it waits |
| `rules` | Whether all agents are paused, and by whom |
| `ended` | To the member whose agent works there: that turn is over before its end, and why |

The lists of repositories and branches are kept by every member: of two entries the one with the higher number of
its change counts. `repos`, `agent`, `rules`, `lanes`, `heads` and `places` go out on every change, at `hello` and
every minute, so what was lost on the way comes again within a minute. Streams: `fetch` (a branch shared as in 0.8.0),
`lane` (commits of a branch of the workspace, as a git bundle), `changes` (the changes of a copy, also of the one of a
member's agent, or of another folder of a member who shows open changes, or the diff of one file) and `core`.

**An agent at another member** uses a stream `core` for each step. Its first message says what is wanted in `do`:
`begin` (the turn, its branch, its repositories, whether it writes; the answer has a key and what the turn finds
there), `call` (one tool, with its arguments behind it; the answer is a text), `end` (whether the turn ended well,
and the message of the commit; the answer says what was sent) or `leave` (the agent does not fix a conflict of its
changes: it is for the person there now). While the other computer works, `{"t":"wait"}` comes
from time to time. The key holds for that member and that turn only, and whether the member may still work there is
looked up at every call. The tools are `list_files`, `read_file`, `search_text`, `show_changes`, in a turn that writes
also `write_file`, `edit_file`, `delete_file` and `move_file`, and those of Argus's graph without its memory. The answer
to `begin` has `runs: true` when the person there allows commands. Then there is `run_command` as well, a `call` like the
others, for which the computer that asked waits up to 16 minutes. The
program of the agent reaches them on its own computer at `127.0.0.1`, as the MCP servers `team_code` and
`local_graph`, under an address with a random word that is gone with the run.

**Who puts the commits together.** For each branch and repository one computer, the *keeper*, takes the commits
that the others offer, merges them in the object store with `git merge-tree`, and tells the new commit. All others
follow. A commit that does not fit is told with its files and the one member who fixes it. When the keeper is not
there for 60 seconds and work waits, the online member with the lowest fingerprint that has the branch takes over.
The time in which a member was alone does not count, and nobody takes over while a newer commit of the branch is on
its way. One that is alone takes over only when the keeper takes no part any more, disconnected the repository, or is
online with an Argus that does not know branches. Each computer keeps every commit it has seen under
`refs/argus/ws/` until its own copy of the branch contains it.
