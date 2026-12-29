//! A shared workspace per project between Argus computers on one network.
//!
//! Nothing here starts a model run, writes into a working tree or pushes: what comes from
//! another computer is stored and shown, and code lands only in refs of its own.
//!
//! # The link (the lower layer)
//!
//! The modules below are the link between computers. They know members only as certificate
//! fingerprints and frames only as JSON values: nothing in them knows what a workspace holds.
//!
//! - [`identity`]: this computer's key and certificate (`<data dir>/team/device.key` and
//!   `device.crt`, mode 0600) and its [`Fingerprint`], the SHA-256 of the certificate.
//! - [`config`]: `<data dir>/team.json` (mode 0600): on, port, address, device name.
//! - [`net`]: the addresses of this computer, each labelled `lan`, `vpn` or `loopback`, and
//!   which source addresses count as private.
//! - [`wire`]: frames (a 4-byte length and JSON, at most 256 KiB) and the stream kinds.
//! - [`pair`]: the invite link text, the 6-character code, join requests and lockout.
//! - [`link`]: the QUIC endpoint on its own thread, and the calls the layer above uses.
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
//! | [`Link::set_workspace`], [`Link::drop_workspace`] | Set the allow list of one workspace. The link allows the union of all lists. |
//! | [`Link::send`] | One frame to a connected member (at most 256 KiB). |
//! | [`Link::open_stream`] | A two-way byte stream to a member, opened with a header frame. The other side gets [`Event::Stream`]. |
//! | [`Link::open_invite`], [`Link::close_invite`], [`Link::invite`] | The host's invite: link text and code, one use, 10 minutes, memory only. |
//! | [`Link::join_requests`], [`Link::decide_join`] | Requests that passed the code and wait for the admin. |
//! | [`Link::join`], [`Link::joins`], [`Link::forget_join`] | The joiner's side: ask the host, then learn `waiting`, `joined` or `refused`. |
//!
//! ## Pairing, step by step
//!
//! 1. Host, on the admin's click: [`Link::open_invite`] gives the link text and the code.
//! 2. Joiner: [`InviteLink::parse`] the pasted text, then [`Link::join`] with the typed code
//!    and name. The joiner's link dials the host, talks to nobody but the certificate the
//!    link names, and sends one small frame.
//! 3. Host: a right code uses the invite up and gives [`Event::JoinRequest`]. Nobody is a
//!    member yet. The joiner gets [`Event::JoinResult`] with [`JoinState::Waiting`] and
//!    asks again every few seconds.
//! 4. Host, on the admin's click: [`Link::set_workspace`] with the new fingerprint, then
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
//! - A source address that is not private gets no answer at all.
//! - A certificate that is no member is heard only while an invite is open or its own
//!   request waits: one frame of at most 512 bytes inside 10 seconds, at most 8 such guests
//!   and 2 per address. Five failures from one address inside a minute lock that address
//!   for a minute. Members are never counted.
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
//! - [`Link::start`], [`Link::stop`] and [`Link::open_stream`] wait (for the thread, or up
//!   to 15 seconds for the stream). The other calls only take a lock.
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
//! | Call | What it does |
//! |---|---|
//! | [`Team::handles`], [`Team::handle`] | The local API under `team` (the app's contract). Local callers only. |
//! | [`Team::status`] | `"team"` of `GET status`: `{"on", "online"}`. |
//! | [`Team::team_block`] | The fenced TEAM block for a turn the user started, or `None`. |
//! | [`Team::note_lines`] | At most 3 `note:` lines for a tool result about one file. |
//! | [`Team::run_event`] | A run started, did a task or ended: facts go out, an agent's note becomes a draft. |
//! | [`Team::close`] | Stop the link and the worker, for a daemon about to exit. |
//!
//! The daemon implements [`Host`]: the store, the data folder, the clock, the projects and
//! what is true on this computer for a project ([`Local`]; [`worktrees_of`] fills the
//! worktrees). The board's types are not known here: the daemon translates between its
//! `TeamAsk` / `TeamBlock` / `TeamEvent` and [`Ask`] / [`Block`] / [`RunEvent`].
//!
//! What holds, whatever a teammate's computer sends:
//!
//! - A message does nothing unless its sender is a member of the workspace it names and
//!   its role allows that message. The member list is taken from the admin's fingerprint
//!   only. A post's author is the certificate of the connection it came on.
//! - A message can end in three places: this crate's records, its memory, and the link.
//!   Nothing here starts a model or a command of the user, and the crate does not depend
//!   on the board, the chat, the agent or the providers.
//! - Code leaves only as a bundle of a branch in the owner's own list of shared branches,
//!   at the commit it was shared at, to a participant or the admin. Code arrives only by
//!   the user's click on Fetch, into `refs/argus/team/<member>/<branch>`. A worktree for
//!   it is made, or moved forward to what was fetched, only by the user's click on Open.
//! - A fact of Argus (`started`, `done`, `shared`) is written again on receipt from the
//!   numbers and names it points to: no word its sender chose is kept.
//! - The names of files git does not track yet never leave this computer: presence
//!   counts them and names only changed files that git tracks.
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
//!   listening is in `GET team` under `error`.
//! - `last_seq` of a workspace counts posts and overlaps that are new. [`Block::seq`] is
//!   that number; hand it back as [`Ask::last_seq`] for the next turn of the conversation.
//! - With the switch off, [`Team::team_block`] is `None`, [`Team::note_lines`] is empty
//!   and [`Team::run_event`] does nothing.

mod act;
mod api;
pub mod config;
pub mod fence;
pub mod host;
pub mod identity;
pub mod link;
pub mod net;
pub mod pair;
pub mod proto;
pub mod records;
pub mod repo;
pub mod team;
pub mod text;
mod transfer;
pub mod wire;

#[cfg(test)]
mod tests;

pub use config::TeamConfig;
pub use host::{Agent, Ask, Block, Host, Local, Run, RunEvent, Running, Worktree};
pub use identity::{Fingerprint, Identity};
pub use link::{
    ByteReader, ByteWriter, Event, Events, JoinState, JoinStatus, Link, LinkError, LinkStatus, Member, Options,
    PeerStatus, Stream,
};
pub use net::{Address, AddressKind};
pub use pair::{Invite, InviteLink, JoinDecision, JoinRequest};
pub use repo::worktrees_of;
pub use team::{Pace, Team, TeamOptions};
