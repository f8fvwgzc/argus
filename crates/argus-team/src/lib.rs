//! A shared workspace between Argus computers on one network: people, their agents, and the
//! repositories they work on together.
//!
//! Nothing here starts a model run or changes a folder a person works in: what comes from
//! another computer is stored and shown, and code lands only in refs of its own and in the
//! copies Argus made for the branches of a workspace. When the user of this computer allowed
//! it, the agent of a member reads and changes files here too, one call after the other, and
//! only in such copies and in a folder Argus made to read in.
//!
//! # The link (the lower layer)
//!
//! The modules below are the link between computers. They know members only as certificate
//! fingerprints and frames only as JSON values: nothing in them knows what a workspace holds.
//!
//! - [`identity`]: this computer's key and certificate (`<data dir>/team/device.key` and
//!   `device.crt`, mode 0600) and its [`Fingerprint`], the SHA-256 of the certificate.
//! - [`config`]: `<data dir>/team.json` (mode 0600): on, port, address, device name, and the
//!   networks the user turned the link on in.
//! - [`net`]: the addresses of this computer with their networks, each labelled `lan`, `vpn` or
//!   `loopback`, and which source addresses count as private.
//! - [`wire`]: frames (a 4-byte length and JSON, at most 256 KiB) and the stream kinds.
//! - [`pair`]: the invite link text, the 6-character code, join requests and lockout.
//! - [`link`]: the QUIC endpoint on its own thread, and the calls the layer above uses.
//! - `probe.rs`: why nobody answers at an address, as a sentence for the person.
//!
//! ## How the layer above uses it
//!
//! ```no_run
//! use argus_team::{Identity, Link, Member, Options, Event, JoinDecision};
//! # fn main() -> anyhow::Result<()> {
//! # let data_dir = std::path::Path::new("/tmp/argus-data");
//! let identity = Identity::load_or_make(data_dir)?;
//! let (link, events) = Link::new(identity, Options::default());
//!
//! // Nothing is bound until `start`. The address must be one of this computer's private ones.
//! link.start("192.168.1.20:8788".parse()?)?;
//!
//! // The allow list, per workspace. A member that is in no list is cut off at once.
//! link.set_workspace("w_1", vec![Member {
//!     fingerprint: "ab".repeat(32).parse()?,
//!     addresses: vec!["192.168.1.31:8788".parse()?],
//! }]);
//!
//! // Events come through one channel. Read them on a thread of your own.
//! while let Some(event) = events.recv() {
//!     match event {
//!         Event::MemberConnected { member, .. } => {
//!             link.send(&member, &serde_json::json!({"t": "hello"}))?;
//!         }
//!         Event::Frame { from, frame } => { let _ = (from, frame); }
//!         Event::Stream { from, header, stream } => { let _ = (from, header, stream); }
//!         Event::MemberGone { .. } => {}
//!         Event::JoinRequest(request) => {
//!             // Shown to the admin. After the click: put the fingerprint on the allow
//!             // list with `set_workspace`, then answer.
//!             link.decide_join(&request.id, JoinDecision::Refuse)?;
//!         }
//!         Event::JoinResult { .. } => {}
//!         Event::Stopped { .. } => break,
//!     }
//! }
//! # Ok(()) }
//! ```
//!
//! The calls of [`Link`]:
//!
//! | Call | What it does |
//! |---|---|
//! | [`Link::start`], [`Link::stop`], [`Link::status`] | Bind the one UDP port, close it, and say what is true now (the link thread's own death included). |
//! | [`Link::rebind`] | Bind it at another address. Every member is dialled from there at once, and joins that wait go on. |
//! | [`Link::set_workspace`], [`Link::drop_workspace`] | Set the allow list of one workspace. The link allows the union of all lists. |
//! | [`Link::send`] | One frame to a connected member (at most 256 KiB). |
//! | [`Link::open_stream`] | A two-way byte stream to a member, opened with a header frame. The other side gets [`Event::Stream`]. |
//! | [`Link::open_invite`], [`Link::open_invite_with`], [`Link::shown_invite`], [`Link::close_invite`], [`Link::invite`] | The host's invite: link text and code, for one computer and 10 minutes or as [`pair::Terms`] say. In memory only. |
//! | [`Link::join_requests`], [`Link::decide_join`] | Requests that passed the code and wait for the admin. |
//! | [`Link::join`], [`Link::joins`], [`Link::forget_join`] | The joiner's side: look for the host, ask it, then learn `waiting`, `joined` or `refused`; and stop that. |
//!
//! ## Pairing, step by step
//!
//! 1. Host, on the admin's click: [`Link::open_invite`] gives the link text and the code.
//! 2. Joiner: [`InviteLink::parse`] the pasted text, then [`Link::join`] with the typed code
//!    and name. The joiner's link dials the host, talks to nobody but the certificate the
//!    link names, and sends one small frame. A host that does not answer is looked for during
//!    ten minutes, and [`JoinStatus::hint`] says why it does not, as far as that can be known.
//! 3. Host: a right code takes a place of the invite and gives [`Event::JoinRequest`]. Nobody
//!    is a member yet. The joiner gets [`Event::JoinResult`] with [`JoinState::Waiting`] and
//!    asks again every few seconds. The place is free again when that computer goes.
//! 4. Host, on the admin's click, or at once for an invite that the admin made so
//!    ([`pair::Terms`]): [`Link::set_workspace`] with the new fingerprint, then
//!    [`Link::decide_join`] with `Admit { data }` (or `Refuse`). `data` is yours: put in it
//!    what the joiner needs to set the workspace up.
//! 5. Joiner: [`Event::JoinResult`] with [`JoinState::Joined`] and that `data`. Its layer
//!    above calls [`Link::set_workspace`] with the host as a member ([`JoinStatus::link`]
//!    has the host's fingerprint, addresses and port). Then both sides get
//!    [`Event::MemberConnected`].
//!
//! ## What the link promises
//!
//! - Nothing is bound while it is off, and only the one chosen address while it is on.
//! - Nobody is searched for. A packet goes only to the address in a pasted link or to one of a
//!   member: no broadcast, no multicast, no walk through a network.
//! - A source address that is not private starts no connection. Only a packet of an unknown
//!   QUIC version gets an answer, wherever it comes from: the versions this side speaks.
//! - A certificate that is no member is heard only while an invite is open, or while its own
//!   request waits or was answered in the last hour: one frame of at most 512 bytes inside
//!   10 seconds, at most 8 such guests and 2 per address. Five failures from one address
//!   inside a minute lock that address for a minute. Members are never counted.
//! - For one member: `MemberConnected`, then its frames in order, then `MemberGone`. No
//!   frame of a connection comes after its `MemberGone`.
//! - A frame over 256 KiB is never delivered: the connection that sent it is closed.
//! - Nothing is written to a log here. The `Debug` texts of this layer's types hold ids and
//!   kinds only.
//!
//! Traps:
//!
//! - [`ByteReader`] and [`ByteWriter`] block. Use them on a plain thread, never inside an
//!   async runtime.
//! - A member counts as connected only after its first frame arrived ([`Event::MemberConnected`]).
//!   [`Link::send`] to a member that is not connected is an error, not a queue.
//! - A frame on a connection that breaks is lost. Catch up by sequence numbers.
//! - `MemberGone` and `MemberConnected` for one member can follow each other closely when
//!   both sides dialled at the same moment and one connection gave way to the other.
//! - [`Link::start`], [`Link::rebind`], [`Link::stop`] and [`Link::open_stream`] wait (for the
//!   thread, or up to 15 seconds for the stream). The other calls only take a lock.
//! - The link checks who may connect. What a member may do in a workspace (its role, and whether
//!   it belongs to the workspace a frame names) is for the layer above to check on every frame.

//!
//! # The workspace (the upper layer)
//!
//! [`Team`] is what the daemon holds: one per daemon, made with [`Team::new`] (nothing is
//! bound, no thread runs) and started with [`Team::start`]. It owns the [`Link`], reads its
//! events on one worker thread, keeps the workspaces in the daemon's database through
//! `argus_store::GraphStore`, and answers the local API.
//!
//! A second thread, the looker, asks git and the daemon what the worktrees hold, which
//! project here stands for a repository and how the folders stand. The worker, the answers
//! of the API and the messages to the others only read what it found: none of them ever
//! waits for a program with the workspaces locked.
//!
//! | File | What is in it |
//! |---|---|
//! | `team.rs` | The state, what comes and goes with a connection, and which message may do what. |
//! | `posts.rs` | The channel: sending, taking, asking for what was missed, the sentences of facts. |
//! | `repos.rs` | The repositories of a workspace, and which project stands for each here. |
//! | `lanes.rs`, `rule.rs`, `streams.rs`, `changes.rs` | The branches of a workspace: the list, the rule for their commits, how these travel, and what the others change now. |
//! | `handles.rs` | The names after `@` and `#`, and which of them count in a post. |
//! | `agents.rs`, `block.rs` | What the crate that runs this computer's agent gets and gives. |
//! | `look.rs`, `overlap.rs` | The looker, and the files that both sides change now. |
//! | `core.rs`, `there.rs` | The agents of members at work here, and work on a repository that is not here, at a member who has it. |
//! | `transfer.rs`, `repo.rs` | Fetching a branch a teammate shared, and all reading with git. |
//! | `act.rs`, `api.rs` | What the user's clicks do, and the answers. |
//! | `probe.rs`, `firewall.rs` | Why nobody is there: a look at the member that is looked for, and whether the firewall of this Mac keeps the others out. |
//! | `proto.rs`, `records.rs` | The messages and the records. |
//!
//! | Call | What it does |
//! |---|---|
//! | [`Team::handles`], [`Team::handle`] | The local API under `team` (the app's contract). Local callers only. |
//! | [`Team::status`] | `"team"` of `GET status`: whether the link is on, who is there, and what waits for the user. |
//! | [`Team::team_block`] | The fenced TEAM block for a turn the user started, or `None`. |
//! | [`Team::note_lines`] | At most 3 `note:` lines for a tool result about one file. |
//! | [`Team::run_event`] | A run started, did a task or ended: facts go out, an agent's note becomes a draft. |
//! | [`Team::agent_spaces`], [`Team::agent_space`], [`Team::agent_posts`] | What happens in the workspaces, for the agent of this computer's user. |
//! | [`Team::agent_block`] | The same as text for one of its turns, between two marks. |
//! | [`Team::agent_post`], [`Team::agent_ended_early`] | What it says, and that it could not. |
//! | [`Team::agent_told`], [`Team::all_paused`] | What the others see of it, and whether somebody paused all agents. |
//! | [`Team::close`] | Stop the link and the threads, for a daemon about to exit. |
//!
//! The daemon implements [`Host`]: the store, the data folder, the clock, the projects and
//! what is true on this computer for a project ([`Local`]; [`worktrees_of`] fills the
//! worktrees). The board's types are not known here: the daemon translates between its
//! `TeamAsk` / `TeamBlock` / `TeamEvent` and [`Ask`] / [`Block`] / [`RunEvent`].
//!
//! ## Beside an earlier Argus
//!
//! A computer says in its `hello` of a workspace which messages it knows ([`proto::KNOWS`]).
//! Since [`proto::LANES`] these are all of them, and only the work of agents at another member
//! needs more.
//! One that does not say it gets the first eight kinds and nothing else, and what those hold
//! did not change: the chat, the first repository's worktrees and runs, shared branches. The
//! link's own `hello` stays as it is, because an earlier program closes a connection with
//! another one. New record kinds hang on a workspace's life ([`records::WorkspaceRec::life`]):
//! a program that does not know them forgets a workspace without them, and then they must not
//! come back with the next workspace of that id.
//!
//! What holds, whatever a teammate's computer sends:
//!
//! - A message does nothing unless its sender is a member of the workspace it names and
//!   its role allows that message. The member list is taken from the admin's fingerprint
//!   only. A post's author is the certificate of the connection it came on.
//! - A message can end in four places: this crate's records, its memory, the link, and the
//!   refs and copies of a workspace's branches.
//!   Nothing here starts a model or a command of the user, and the crate does not depend
//!   on the board, the chat, the agent or the providers. Which posts name the agent of this
//!   computer's user is said here; whether it does anything is decided where it runs, from
//!   what its owner chose there. No message changes that choice, a limit or a path.
//! - A branch a member shares by hand leaves only as a bundle from the owner's own list, at
//!   the commit it was shared at, to a participant or the admin. It arrives only by the
//!   user's click on Fetch, into `refs/argus/team/<member>/<branch>`. A worktree for it is
//!   made, or moved forward to what was fetched, only by the user's click on Open.
//! - The branches of a workspace move by themselves between those who take part, in refs
//!   and copies of their own (`lanes.rs`). A viewer gets their names and numbers.
//! - A repository is known by its first commit. A project here stands for one only by a
//!   click, and nobody is told where it is or where its remote is.
//! - A fact of Argus is written again on receipt from the numbers and names it points to:
//!   no word its sender chose is kept.
//! - Of the folders a person works in, the names of files git does not track yet never leave
//!   this computer: presence counts them and names only changed files that git tracks. In a
//!   copy of a workspace's branch new files are shown to those who take part, like the other
//!   changes there (`changes.rs`).
//! - The agent of a member reads and changes files here only when the user of this computer said
//!   yes, in the tracked files of a connected repository, in folders Argus made for it, and each
//!   call is asked anew (`core.rs`). Nothing it sends is started here.
//! - A teammate's text reaches a model only through [`fence`], and the fields of a
//!   `note:` line only when each is plain ([`text::field_ok`]).
//! - Nothing of a post, a name or a code is written to a log.
//!
//! Traps for the daemon:
//!
//! - [`Team::handle`] takes the host as `&Arc<dyn Host>`: the first call starts the worker
//!   with it, if [`Team::start`] was not called before. Call [`Team::start`] at boot, so
//!   that a link that is switched on listens without waiting for the app.
//! - The link is started again by the worker when it stopped by itself; why it is not
//!   listening is in `GET team` under `error`. When its address is gone, it goes on at the
//!   address this computer has now in a network the user turned it on in. In any other network
//!   it stays closed until the user chooses an address there (`moved`).
//! - `last_seq` of a workspace counts posts and overlaps that are new. [`Block::seq`] is
//!   that number; hand it back as [`Ask::last_seq`] for the next turn of the conversation.
//! - With the switch off, [`Team::team_block`] is `None`, [`Team::note_lines`] is empty
//!   and [`Team::run_event`] does nothing.

mod act;
pub mod agents;
mod api;
pub mod block;
mod changes;
pub mod config;
mod core;
pub mod fence;
mod firewall;
mod handles;
pub mod host;
pub mod identity;
pub mod lanes;
pub mod link;
mod look;
pub mod net;
mod overlap;
pub mod pair;
mod posts;
mod probe;
pub mod proto;
pub mod records;
pub mod repo;
pub mod repos;
mod rule;
mod streams;
pub mod team;
pub mod text;
pub mod there;
mod transfer;
pub mod wire;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_lanes;

pub use config::TeamConfig;
pub use host::{Agent, Ask, Block, CommandHere, Host, Local, Run, RunEvent, Running, Worktree};
pub use identity::{Fingerprint, Identity};
pub use link::{
    ByteReader, ByteWriter, Event, Events, JoinState, JoinStatus, Knocked, Link, LinkError, LinkStatus, Member,
    Options, PeerStatus, Stream,
};
pub use look::FolderSeen;
pub use net::{Address, AddressKind};
pub use pair::{Invite, InviteLink, JoinDecision, JoinRequest};
pub use repo::worktrees_of;
pub use team::{Pace, Team, TeamOptions};
