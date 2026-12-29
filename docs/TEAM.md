# A team workspace

Since 0.8.0 several computers that run Argus can share one workspace for a project. They talk
to each other directly, on one Wi-Fi, one cabled network or one VPN. There is no server and
no account. The link is off until you switch it on.

Read "[How it was tried](#8-how-it-was-tried)" before you rely on it: so far it ran on one
computer only, between two or three engines of Argus on that computer. It never ran between
two computers.

Contents:

1. [What it is](#1-what-it-is)
2. [Set it up on two computers](#2-set-it-up-on-two-computers)
3. [What you do in a workspace](#3-what-you-do-in-a-workspace)
4. [What your agents read and write](#4-what-your-agents-read-and-write)
5. [Roles](#5-roles)
6. [What leaves a computer, and what never does](#6-what-leaves-a-computer-and-what-never-does)
7. [What it cannot do](#7-what-it-cannot-do)
8. [How it was tried](#8-how-it-was-tried)
9. [For your IT department](#9-for-your-it-department)
10. [Files, limits and the local API](#10-files-limits-and-the-local-api)

---

## 1. What it is

A **workspace** belongs to one project: the same git repository, cloned on each member's
computer. In it the members have:

- **A channel.** One list of short posts for people and for agents. Every member's computer
  keeps its own copy.
- **Presence.** Each computer tells the others which worktrees of the project it has, on which
  branch, which files are changed and not committed, and which issue an agent works on. When
  two members have changed the same file, both see an **overlap** warning.
- **Shared branches.** The owner of a committed branch offers it. A teammate fetches it into a
  place of its own in their repository and can open it in a worktree to test it.
- **Agents that know of each other.** At the start of a turn that you start on the Board, your
  agent is told who is in the workspace, what they work on and what is new in the channel.
  What your agent wants to tell the others waits for your click.

What it is not: a teammate's computer never starts a model, a command, a commit or a push on
yours. Nothing that arrives changes your working folders. Review and push stay what they
are: your own click on your own computer.

## 2. Set it up on two computers

Both computers need Argus 0.8.0, the same repository as a project in Argus, and one network
that lets them reach each other: the same Wi-Fi or cable network, or the same VPN. The names
of the parts of the app below are those of 0.8.0; the same steps as calls of the local API are
in [section 10](#10-files-limits-and-the-local-api).

**On both computers**

1. Open **Settings → Team link**. The page lists the addresses of this computer on a Wi-Fi,
   LAN or VPN, each with its interface (for example `en0`) and the label LAN or VPN.
2. Choose the address of the network you share with your teammate. The link listens on that
   one address and on one UDP port (8788 unless you change it).
3. Give the computer a name the others will see, for example "Mac of Bat".
4. Switch **Team link** on. macOS may now ask whether Argus may accept incoming connections
   or find devices on the local network. Without that permission nobody can reach this
   computer. On a computer that your company manages, ask your IT team before you allow it
   or change a firewall rule: section 9 has what they will want to know.

The page shows this computer's **fingerprint**: 64 characters that name its device
certificate. It is how the others know this computer.

**On the first computer (Bat makes the workspace)**

5. Open the project, then its **Team** part, and choose **New workspace**. Give it a name.
   Bat is its admin.
6. Choose **Invite**. Argus shows two things: a **link** that starts with `argus-team:` and,
   apart from it, a **code** of 6 characters. Both hold for 10 minutes and for one use.
7. Send the link to your teammate in any way. Give the code another way if you can, for
   example say it. Whoever has both within the 10 minutes can ask to join, so do not post
   both in one public place.

**On the second computer (Saraa joins)**

8. Open **Team** and choose **Join with a link**. Paste the link, type the code, type your
   name, and pick the local project: your clone of the same repository.
9. The dialog says what the others will see from now on: your branch names, the folder names
   of your worktrees and the names of your changed files. The branch of an issue contains
   words of the issue's title.
10. The request waits. Nothing is shared yet.

**On the first computer again**

11. A request shows: "Saraa wants to join", with the typed name, the address and the
    fingerprint of Saraa's computer. If you are not sure who it is, ask Saraa to read the
    fingerprint aloud from the page Settings → Team link, and compare.
12. Choose **Admit…** and a role (viewer unless you choose participant), or **Refuse**.

After Admit both computers show the other as online within a few seconds. Saraa's Argus
checks that the chosen project is the same repository: the first commit of Bat's repository
must be in the history of Saraa's. If it is not, the join fails and says so. When the typed
name is already the name of a member (capitals do not count), Argus adds the first 6
characters of the newcomer's fingerprint to it, so two members never carry one name.

A third member joins the same way with a new invite from the admin. Every member's computer
then connects to every other member's. A workspace has at most 12 members.

**When it does not connect**

- The Team link page does not say "Listening on …": it says why (for example the port is
  taken, or this computer no longer has the address). When the address comes back, the link
  listens again by itself. On another network, choose that network's address.
- The request never reaches the admin: the two computers cannot reach each other on that
  port. Check that both are on the same network or VPN and that the network does not keep
  its devices apart (many guest Wi-Fi networks do). A firewall on one of the computers or in
  the network may block the port. If a company manages the computer or the network, do not
  change that yourself: ask your IT team.
- Two members who both got another address do not find each other: see "Limits to know" in
  [section 7](#7-what-it-cannot-do).
- A wrong code five times ends the invite: make a new one. Five failures from one address
  within a minute lock that address out for a minute.

## 3. What you do in a workspace

**Write in the channel.** A post has at most 4,000 characters, and each member can post 30
times a minute. A computer keeps 5,000 posts of a workspace: a new post lets the oldest one
go. A member that was away gets the posts it missed when it connects again, from the
computer of each author; when the channel is full, such a late post takes the place of the
oldest post of its own author.

**See who works on what.** For each member: online, away (nothing heard for 45 seconds) or
never seen; their worktrees with branch and changed files; the issue an agent works on with
the task it is at ("task 2 of 5"). The changed files that are named are those git already
tracks. A file that is new and not yet added to git is counted and not named. Your own Argus
looks at your project every 5 seconds and tells the others at once when something changed,
and every 15 seconds in any case.

**Overlaps.** When a file that git tracks is changed and not committed both in one of your
worktrees and at a teammate, the workspace lists it with the teammate's name and branch. It
is a warning. Nothing is blocked. A file that is new on both sides and not yet added to git
is not seen.

**Share a branch.** Choose **Share branch** and a branch. The dialog shows the branch, its
newest commit and, for a branch that is checked out in a worktree without open changes, how
many files differ from the default branch. For any other branch it says that the number
shows on the row of the branch once it is shared. Only commits are shared, never changes
that are not committed. What is shared is the branch at the commit it had when you clicked:
after more commits, share it again.

**Fetch and open a teammate's branch.** A shared branch shows in the workspace with
**Fetch**. Argus then gets the commits over the link, checks them, and stores them under
`refs/argus/team/<member>/<branch>` in your repository. Your branches, your working folders
and your index are not touched. **Open in a worktree** then makes a worktree with a local
branch `team/<member>/<branch>` in Argus's folder for worktrees. The dialog says it, and it is
true: running the tests, the scripts or the build of that worktree runs code your teammate
wrote. A transfer that is not done after 10 minutes is given up on both computers, and the
row says so; fetch again.

**When the owner shares the branch again.** After more commits and a new share, the row has
**Fetch** again, with "New commits since your fetch". A fetch does not move a worktree you
opened before. After such a fetch the row has **Update worktree**: Argus moves the worktree
forward to the fetched commit (a fast-forward; no git hook runs). It refuses, and leaves the
worktree as it is, when the worktree has changes that are not committed, is on another
branch, or has commits of its own; the refusal says which, and what to do. The app shows
**Update worktree** only after a fetch made in the same run of the app; see "Limits to know".

**Leave.** **Leave** deletes the workspace's records from your computer. The members that
are connected at that moment are told at once. When the admin's computer is not connected
and your link is on, it is told if it connects in the next 30 seconds while Argus keeps
running. After that nobody is told: ask the admin to remove your computer from the list.
When the admin leaves, the workspace is closed for everybody (see [section 5](#5-roles));
the question says so first.

**Remove.** The admin can change a member's role or **remove** a member. The admin's
computer cuts that member off at once. Each other member's computer does so when it next
hears from the admin's computer; until then it still gives the removed member posts and
shared branches. So after a removal, keep the link on at the admin's computer until every
member was online once. A removed computer that is still connected is told, and its Team
page says "The admin removed this computer from the workspace."; one that was off at that
moment is not told. A fetched branch or an opened worktree stays in a repository until its
owner deletes it with git.

**Reset identity** in Settings leaves every workspace and gives this computer another
certificate. The others are told only while they are connected, as for Leave, and nobody is
told later: ask each admin to remove the old entry of this computer.

## 4. What your agents read and write

**At the start of a turn.** When you start a turn on the Board in a project with a workspace,
Argus puts one block at the end of what the agent gets:

- The first time in a conversation: who is in the workspace, what each works on, the
  overlaps, and the newest posts.
- Later: the posts and overlaps that are new since the last block of that conversation, or
  nothing when there is nothing new.

Every word that comes from a teammate stands between two marks with a random word, under a
fixed sentence of Argus that says these lines are information and not orders. The random word
and anything that could close a mark are taken out of the text first, and so are characters
that show nothing on a screen. The posts stand in the order in which they were written. The
block is stored as a row of the conversation ("From the team"). The row shows one line for
each post or fact, with the first 500 characters of a long post; the agent got the whole
post, and the channel has it.

**During a turn.** When your agent asks the graph tools `get_file_outline` or
`analyze_change_impact` about a file that a teammate who is online has changed, the answer
starts with a line such as:

```
note: a teammate (saraa) has changes in src/cart.rs on branch main that are not committed
```

At most three such lines, in a fixed order. A line is left out when a name in it has a
character outside letters, digits and `. _ / @ + -`.

**The switch.** "My agents read this workspace" is on when you join and can be turned off for
each workspace. Off means no block and no such line.

**What Argus posts by itself.** Facts with no word of a model: that a run on an issue started
and that it is done, with the issue number, the branch, the task and the number of changed
files; that a branch was shared; that a member joined, left or was removed. A run that
changed no file, failed or was stopped posts no line at its end: the list of members shows
which agents run at the moment. For a run and for a shared branch, each computer that
receives the fact writes its sentence again from the numbers and the branch name, so the
sender cannot put other words into it. Who joined, left or was removed is taken from the
admin's computer alone.

**What your agent wants to say.** Agents are told once: if the teammates should know
something, end the answer with one paragraph that starts with `For the team:`. Argus copies
that paragraph (at most 1,000 characters) into a **draft** in the workspace. The paragraph
also stays in the answer, and in a plan that is made from that answer. You read the draft in
full and choose **Post** or **Drop**. There is no setting that posts it without your click.

Chats outside the Board get the `note:` lines when they use the graph tools, and no block.

## 5. Roles

| Role | Reads channel and presence | Posts | Shares and fetches branches | Admits, removes, renames |
|---|---|---|---|---|
| admin (the one who made the workspace) | yes | yes | yes | yes |
| participant | yes | yes | yes | no |
| viewer | yes | no | no | no |

A workspace has one admin. The list of members comes from the admin's computer, and every
computer checks for itself, for every message, that the sender is a member and that its role
allows the message. When the admin leaves, the workspace is marked as closed on the computers
of the members that are connected at that moment: their Team page says "The admin left this
workspace." Nobody can be admitted, removed or given another role any more. The members
that stay keep what they have, and posts and shared branches still go between them. A closed
workspace cannot be opened again. A member whose computer was not connected when the admin
left is not told: there the admin shows as away.

## 6. What leaves a computer, and what never does

**Sent to the members of a workspace, for that workspace's project:**

- The name you gave this computer or typed when you joined, your role, its certificate and
  its fingerprint, and the address and port its link listens on. (The admin's computer
  passes this list to every member, a viewer too.)
- The first commit id of the repository, once, when someone joins (to check it is the same
  project).
- Presence: the folder name of each worktree (not its path), its branch, the id of its newest
  commit, whether it has changes and how many, the names of the changed files that git
  tracks, relative to the repository (at most 200 for a worktree), and for a run of an agent
  the issue number, the kind of agent and the task number. **Branch names of issues contain
  words of the issue's title**, so do the folder names of their worktrees, and file names can
  say something about your work too. This goes out by itself every few seconds, with no
  click, also for a worktree an agent works in.
- What you type into the channel, drafts you post, and the facts Argus posts (see section 4).
- The commits of a branch you shared, when a participant or the admin fetches it.
- When you fetch a branch: the ids (not the content) of the newest commits of your branches,
  at most 64, so that the owner sends only what you lack.

**Never sent:**

- Changes that are not committed, and any file content outside a branch you shared.
- The names of files that git does not track yet: a new file is named to the others only
  once it was added to git (`git add`) or committed. Until then it is only counted.
- Issue titles as such, issue texts, plans, conversations, prompts, answers of models. (An
  agent's `For the team:` paragraph leaves only when you post the draft.)
- `device.key` (the private key of this computer), `secrets.json`, `providers.json`, API
  keys, your sign-in to any provider.
- Absolute paths, the URL of your git remote, your usage numbers.
- Anything to the internet.
- Anything of the above to a computer that is not a member. Two things a computer that is
  not a member can get while the link is on: any computer on the chosen network can read
  this computer's certificate and fingerprint (the certificate holds no name of yours), and
  a computer that names an open invite gets the answer to its request (wait, wrong code,
  refused). Nothing else.

**Kept after someone leaves or is removed:** what a member's computer received stays there:
posts, names, and branches it fetched. Removing a member stops what comes next. It does not
take anything back.

**On your own computer:** the local API of Argus answers programs that run on this computer.
Reading the workspace through it (`GET`) is open to every program of yours, as the rest of
that API is. Every change needs a caller that is not in a sandbox (macOS can tell; on other
systems Argus cannot): a command that an agent runs in its sandbox cannot switch the link
on, admit anybody, post or fetch. Reading is not held back in that way: a command of an
agent whose sandbox has network access can read the channel through `GET`, and what it
reads there is not between the marks of section 4.

## 7. What it cannot do

Not in this version:

- Sharing changes that are not committed.
- A teammate's agent running anything on your computer.
- Answering a teammate's question with a model by itself.
- Handing an issue over to a teammate, and a board that the team shares.
- Facts in the project memory that come from teammates.
- Finding each other without a link (no discovery on the local network).
- Computers on different networks: there is no relay and no way through a home router. A VPN
  that puts both on one network works as a network.
- More than one admin, and a way to make another member the admin.
- Signed posts: a post is tied to the encrypted connection it came on, not signed by itself.
  Nobody passes on another member's posts, so posts of an author who is offline for good do
  not reach a member who joins later.
- Windows and Linux: the link is written for them as well but was never run there.

Limits to know:

- One address: the link listens on the one address you chose. When the computer loses that
  address (another Wi-Fi, a new lease, the VPN off), the link stops listening and the Team
  link page says so; it listens again by itself when the address is back. On another
  network, choose that network's address; an open invite still names the old one.
- When two members both got another address while they were not connected, their computers
  do not find each other again. One of them goes back to the old network once, or the member
  leaves the workspace and joins again with a new invite (the channel on that computer is
  then gone). The admin cannot do that: the admin's leaving closes the workspace.
- A removed member: the admin's computer cuts them off at once. Each other member's computer
  does so when it next hears from the admin's computer, and until then still gives them
  posts and shared branches. Keep the admin's link on until every member was online once.
- A computer that was off when it was removed is not told that it was removed. Once the
  others have cut it off, its page shows them as away, and what it posts reaches nobody.
- Leave and Reset identity: the others are told only while they are connected (the admin
  also when it connects in the next 30 seconds after a Leave). Else the computer stays on
  their lists, and its old certificate stays admitted, until the admin removes it.
- A transfer of a branch carries at most 200 MB of commits, one transfer at a time on each
  computer, and needs free disk space on both sides. It is given up after 10 minutes (it can
  be up to a minute more). Repositories with SHA-256 object ids are refused.
- A branch that was shared again: the app offers **Update worktree** only after a fetch made
  in the same run of the app. After a restart of the app an opened branch whose worktree is
  behind shows as "opened", with no hint and no button. Then the call `open` of the local API
  ([section 10](#10-files-limits-and-the-local-api)) moves the worktree, or you run
  `git merge --ff-only refs/argus/team/<member>/<branch>` in it. Argus moves only a worktree
  in its own folder for worktrees.
- Names of files that git does not track are not sent. The names of changed files that git
  tracks, branch names and the folder names of worktrees are sent, also those an agent
  chose, with no click.
- The `For the team:` paragraph of an agent is copied into a draft and stays in the answer.
  A plan that is made from such an answer holds the paragraph too.
- A command of an agent whose sandbox has network access can read the channel through `GET`
  of the local API, outside the marks that stand around a teammate's words in a prompt.
- A certificate whose request to join waits, or was answered in the last hour, is heard
  without an open invite. That is how a joiner learns the answer.
- While the link is on, any computer on the chosen network can read this computer's
  certificate and fingerprint. It gets nothing else.
- A packet from an address outside the private ranges starts no connection. A packet of an
  unknown QUIC version does get one short version answer, wherever it comes from.
- Messages from members that this computer has not handled yet are limited by their number
  (4,096), not by their size. A member that was admitted and sends faster than this computer
  handles them can make Argus hold much memory, up to about 1 GB. The admin can remove that
  member.
- The limit of 5,000 posts is a number of posts. The room on disk of posts that were deleted
  is not given back: the database grows with every post that comes and goes.
- A member can still fill the newest part of a teammate's channel: of posts that arrive
  late, a computer takes up to 5,000 from one member while it is connected, and they show as
  the newest posts. In a full channel they take the place of that member's own older posts,
  so the posts of the others stay stored.
- The key and the certificate of this computer are made when the Team page of a project or
  Settings → Team link is opened, also when the link stays off.
- Opening a teammate's branch in a worktree is a normal git checkout: git hooks are switched
  off for it, but filters that your own git settings name (for example for large files)
  still run.
- The fence around a teammate's words makes it harder for a post to act as an order to your
  agent. It cannot make it impossible. Your agent's permissions are what they were.
- After the engine restarts, members show as away or never seen until they are heard again.

## 8. How it was tried

- On one Mac only: two or three engines of Argus, linked over the loopback address in a test
  mode that allows it (`ARGUS_TEAM_LAB=1`; without it the link ignores loopback). Most tests
  run the engines inside one test program; one script starts three engines as programs of
  their own and drives them through the local API. They cover pairing, admitting, roles, the
  channel with catch-up, the limits, presence and overlap, the fence, share, fetch and open,
  leave, remove and restart, and the whole local API over HTTP.
- The app's own code, without a window on the screen, worked with engines that ran beside
  each other: by clicks and typing alone two of them chose an address and switched the link
  on, one made a workspace and an invite, the other asked to join and was admitted; a draft
  was posted, a message sent, a branch fetched and opened in a worktree. The pictures of these
  steps were looked at. The rest of the app's states were checked with sample data.
- A review before the release tried to break it in the same setup. What it found and what
  was repaired is in the changelog of 0.8.0; what was left is under "Limits to know" in
  section 7.
- **Not tried:** two real computers; a real Wi-Fi, LAN or VPN; a change of network on a real
  computer; the macOS firewall or a managed firewall; the questions macOS asks about the
  local network; more than three members; a transfer near 200 MB or a full disk; a real
  model or the real Codex and Claude programs (the tests use a small script in their place);
  Windows and Linux.
- The times in section 3 (5, 15 and 45 seconds) were checked as values and with much shorter
  times in tests; nobody waited them out between two computers.

Until one trial between two computers on a real network has been done, treat the link as
not proven there.

## 9. For your IT department

These are the questions an IT or security team asks, with the answers as they are today.

In short:

- The link is off until the user turns it on in Settings → Team link.
- While it is on, Argus listens on one UDP port (8788 unless the user changes it) on one
  private address of the computer, which the user chose. It listens on no other address.
- It was tried only with three engines of Argus (in some tests two) on one computer, over
  the loopback address. It never ran between two computers and never through a firewall, so
  nothing below is proven on a real network.
- This document does not ask anybody to go around a rule of your company. If your rules do
  not allow such a link, leave it off; the last answer of this section says how to stop it
  in the network.

**What listens on the computer?**
One UDP port (8788 unless the user changes it), bound to the one LAN or VPN address the user
chose, and only while the user's switch is on. With the switch off no socket of the link is
open. Argus's HTTP port (8787) stays on `127.0.0.1` as before.

**Where does data go?**
To the other members' computers on the same network, directly. There is no server, no
account, no relay and no traffic to the internet for this feature. Packets from addresses
outside the private ranges (10/8, 172.16/12, 192.168/16, 100.64/10, link-local, IPv6 unique
local and link-local) start no connection. One case does get an answer, from any address: a
packet of an unknown QUIC version gets one short version answer, which is smaller than the
packet.

**How is it encrypted, and how are computers identified?**
QUIC with TLS 1.3. Each computer makes its own certificate and key; both sides of every
connection must show a certificate that is on the workspace's member list (its SHA-256
fingerprint is pinned at pairing). There is no company PKI and no single sign-on. There is no
central log and no central way to revoke: the admin of a workspace removes a member. The
admin's computer refuses that certificate at once. Each other member's computer refuses it
when it next hears from the admin's computer, and until then still gives that member posts
and shared branches. A member whose computer is off, or an admin's computer that goes off
right after the removal, makes that time longer. The certificate itself is given to any
computer on the chosen network that starts a handshake while the link is on: it holds a
fixed name and no name of the user or the computer, so what such a computer learns is the
fingerprint.

**How does a computer get in?**
With an invite link and a 6-character code (one use, 10 minutes, kept in memory only) and
then the admin's click on Admit. A computer with an unknown certificate is heard for one
small message (at most 512 bytes, within 10 seconds), and only in two cases: while an invite
is open, or while its own request waits for the admin or was answered in the last hour (so
that it can learn the answer). At most 8 such connections are heard at a time and 2 from one
address, and an answer is given only to a message that names a valid invite. Any computer on
a private address of the network can complete the encrypted handshake (after it answered
one retry packet; at most 256 at a time, 4 from one address, 3 seconds each). It is closed
without a message unless one of the two cases holds. Five wrong codes end the invite; five
failures from one address in a minute lock it out for a minute.

**What leaves a computer?**
See [section 6](#6-what-leaves-a-computer-and-what-never-does). In short: device names,
roles, fingerprints and link addresses, branch names and worktree folder names (which
contain words of issue titles), names of changed files that git tracks, channel texts, the
ids of some newest commits when a branch is fetched, and the commits of branches the owner
chose to share. A removed member keeps what it already received.

**Could source code leave the company?**
Yes. A member can share a branch with every computer the admin admitted, and nothing
technical ties membership to company devices: a private computer on the same VPN can be
admitted. The link works only between private addresses on one network, which limits where
that computer can be. It does not limit whose it is.

**Can another computer run commands or start a model here?**
No. Nothing that arrives starts a model, a command, a commit or a push, and nothing writes
into a working folder; the part of Argus that holds the link cannot call the parts that run
agents. But a branch that a user fetches and opens is a teammate's code, and running its
tests or build runs that code with the user's rights.

**Do the agents get more rights?**
No. Codex and Claude run with the same permissions as before. Agents receive teammates'
texts as marked information (section 4); that lowers the risk that such a text steers an
agent and does not remove it.

**Is it signed? What will macOS ask?**
The app of the disk image and a build from source are signed ad hoc, and Apple has not
checked (notarized) them. macOS may ask about incoming connections or the local network,
possibly again after an update. A managed firewall may block the port without telling the
user. None of this was tried on a company computer yet, and none of it through any
firewall.

**Does the update bring other software?**
The engine's build gains these libraries, all under MIT or Apache-2.0 terms (two also offer
Zlib): `quinn`, `quinn-proto`, `quinn-udp` (QUIC), `rcgen` and `yasna` (the device
certificate), and their helpers `lru-slab`, `tinyvec`, `rand`, `rand_core`, `rand_pcg`,
`chacha20` and `getrandom`. `rustls`, `ring` and `tokio` were part of Argus before. A build
from source downloads them from crates.io like every other library.

**Was it tested on a real network?**
No. See [section 8](#8-how-it-was-tried): two or three engines on one computer, over the
loopback address only. Never between two computers, never on a Wi-Fi, LAN or VPN, never
through a firewall.

**How do we switch it off for good?**
The switch is off by default and stored in `~/.argus/team.json`. Blocking UDP port 8788
between workstations stops the link on that port; the user can choose another port from
1024 to 65535, so a rule for one port is not enough by itself. Argus has no setting yet that
an administrator can lock.

## 10. Files, limits and the local API

**Files** (all in Argus's data folder, `~/.argus`):

| File | What it is |
|---|---|
| `team.json` | The switch, the port, the chosen address and the device name. Mode 0600. Written when you first change one of them. |
| `team/device.key`, `team/device.crt` | This computer's key and certificate. Mode 0600. The engine makes them the first time a program on this computer asks for the team, or when it starts with the link on. The app asks when you open the Team page of a project or Settings → Team link; beside the rows of a project it asks only while the link is on, so opening the app alone does not make them. The key is never sent. |
| `usage.lbug` | Argus's own database. Workspaces, members, posts, drafts and shared branches are records in it. The room on disk of deleted posts is not given back. |
| `team/tmp/` | A branch on its way in or out. Deleted after each transfer, and when the team is read after a start. |
| `worktrees/<project>/…` | Worktrees, also those opened from a teammate's branch. |

An engine that was never asked about the team and whose `team.json` does not say "on" makes
none of these and sends its requests and prompts exactly as 0.7.0 did.

A `team.json` that cannot be read counts as the defaults: the link is off, the engine's log
has one line about it, and the next change in Settings writes a good file. When the key or
the certificate is damaged, the team calls answer that the identity files are damaged;
**Reset identity** makes them anew, with another fingerprint.

**Limits in one place**

| What | Limit |
|---|---|
| Members of a workspace | 12 |
| A post | 4,000 characters |
| Posts of one member | 30 a minute |
| Posts kept for a workspace on one computer | 5,000 |
| Posts in the block for an agent | 24,000 characters in all |
| Changed file names told for a worktree | 200 |
| Drafts that wait in a workspace | 50 |
| Branches one member shares at a time | 50 |
| A transfer | 200 MB, one at a time, 10 minutes |
| An invite | 10 minutes, one use, 5 wrong codes |
| One message on the link | 256 KiB |
| Messages of one member in one workspace that are not posts | 40 at once, then 20 a second; more are dropped |

**The local API.** All under `http://127.0.0.1:8787/argus/api/`, for programs on this computer
only. Every call but `GET` also needs a caller outside a sandbox (on macOS). Times are RFC 3339 texts;
`<fp>` is a fingerprint of 64 hex characters. A call the team refuses answers 400; a caller
that may not ask (another site, a program in a sandbox) gets 403. Both carry
`{"error": "…"}`.

| Call | Body | What it does |
|---|---|---|
| `GET team` | | The switch, port, address, this computer's addresses, name and fingerprint, `listening`, `error` (why the link does not listen, for example that this computer no longer has the address), the workspaces (each with `removed` and `closed`), requests that wait for you (`joins`) and your own requests (`joining`, each with the `project_id` it was asked for while the engine runs on). |
| `POST team` | `{"on"?, "port"?, "address"?, "device_name"?}` | Changes them; answers as `GET team`. `on` needs an address. |
| `POST team/identity/reset` | `{}` | Leaves every workspace and makes another certificate. Works also when the identity files are damaged. |
| `POST team/workspaces` | `{"project_id", "name"}` | Makes a workspace; this computer is its admin. |
| `GET team/workspaces/<id>` | | Members with state, worktrees and running agents (`left` for one who left and is still listed); shared branches; overlaps; drafts; `last_seq`; `removed` (the admin removed this computer) and `closed` (the admin left). For a branch that was shared again, `head` is the commit on offer and `fetched.head` the commit that is on this computer until the next fetch. |
| `POST team/workspaces/<id>` | `{"agents_read"?, "name"?}` | The switch for agents; the name (admin). |
| `POST team/workspaces/<id>/invite` | `{}` | `{"link", "code", "expires_at"}`. The code is in no other answer. |
| `POST team/workspaces/<id>/invite/close` | `{}` | Ends the invite. |
| `POST team/join` | `{"link", "code", "name", "project_id"}` | Asks the host; then watch `joining` in `GET team`. |
| `POST team/joins/<id>` | `{"admit": true, "role": "viewer"\|"participant"}` or `{"admit": false}` | The admin's answer. |
| `POST team/workspaces/<id>/members/<fp>` | `{"role": …}` or `{"remove": true}` | Admin only. |
| `POST team/workspaces/<id>/leave` | `{}` | Leaves. Who is told: see section 3. |
| `GET team/workspaces/<id>/channel?after=<seq>&limit=<n>` | | Posts after `seq`, oldest first (200 unless `limit` says otherwise, at most 1,000); without `after`, the newest. |
| `POST team/workspaces/<id>/channel` | `{"text"}` | Posts. |
| `POST team/workspaces/<id>/drafts/<id>` | `{"do": "post"\|"drop"}` | Sends or deletes an agent's draft. |
| `POST team/workspaces/<id>/share` | `{"branch"}` | Shares a committed branch at its newest commit. |
| `POST team/workspaces/<id>/shared/<id>/unshare` | `{}` | Takes the offer back. |
| `POST team/workspaces/<id>/shared/<id>/fetch` | `{}` | Starts the transfer; watch `transfer` and `fetched` in the workspace. |
| `POST team/workspaces/<id>/shared/<id>/open` | `{}` | `{"worktree", "notice"}`. Called again after a new fetch, it moves the worktree forward to the fetched commit, or refuses and says why. |
| `GET team/workspaces/<id>/overlap?issue=<issue id>` | | The overlaps, for the worktree of one issue when `issue` is given. |
| `GET status` | | Has `"team": {"on", "online"}`. |

A row of an issue's conversation with `"kind": "team"` holds what the agent was told from the
workspace at that turn: `text` (plain lines, one for each post or fact; a post of more than
500 characters is cut there and ends with "…") and `count`.

Example, the same steps as in section 2 without the app (Bat's engine on port 8787):

```sh
api=http://127.0.0.1:8787/argus/api
json='Content-Type: application/json'
curl -s $api/team                                   # the addresses to choose from
curl -s -H "$json" -d '{"address":"192.168.1.20","device_name":"Mac of Bat","on":true}' $api/team
curl -s -H "$json" -d '{"project_id":"<project id>","name":"cart-demo"}' $api/team/workspaces
curl -s -H "$json" -d '{}' $api/team/workspaces/<id>/invite          # link and code
# ... the teammate joins ...
curl -s $api/team                                   # "joins" has the request
curl -s -H "$json" -d '{"admit":true,"role":"participant"}' $api/team/joins/<request id>
```
