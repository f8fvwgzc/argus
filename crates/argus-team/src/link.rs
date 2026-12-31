//! The link: one QUIC endpoint on one UDP port, on a thread of its own.
//!
//! - Bound to the one address the user chose, only between [`Link::start`] and [`Link::stop`].
//! - TLS 1.3 with the ring provider named on both sides. Both sides present their device
//!   certificate. The TLS layer checks only that the other side holds the key of the
//!   certificate it shows; who that certificate is, is decided here, by fingerprint.
//! - A packet from a source that is not private is ignored before the handshake.
//! - A certificate on the allow list is a member: it gets a stream of frames each way and
//!   may open byte streams. Any other certificate is a guest: it is heard only while an
//!   invite is open (or its own request waits), for one frame of at most 512 bytes.
//! - Every member is dialled at its known addresses, again every 10 seconds while it is
//!   away. When two connections to one member exist, the one dialled by the computer with
//!   the lower fingerprint stays.
//! - A member counts as connected only after its first frame arrived.
//! - A host that does not answer a join is looked for during ten minutes, and the join says
//!   what is found out about the reason (see `probe.rs`).

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fmt,
    future::Future,
    io,
    net::{IpAddr, SocketAddr},
    panic::AssertUnwindSafe,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::SeqCst},
        mpsc as std_mpsc, Arc, Mutex, MutexGuard, PoisonError,
    },
    task::Poll,
    thread,
    time::{Duration, Instant, SystemTime},
};

use quinn::{
    crypto::rustls::{QuicClientConfig, QuicServerConfig},
    Connection, ConnectionError, Endpoint, RecvStream, SendStream, VarInt,
};
use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider},
    pki_types::{CertificateDer, ServerName, UnixTime},
    server::danger::{ClientCertVerified, ClientCertVerifier},
    DigitallySignedStruct, DistinguishedName, SignatureScheme,
};
use serde::Serialize;
use serde_json::Value;
use tokio::sync::{mpsc, oneshot, Notify};

use crate::{
    config,
    identity::{self, hex, provider, random, Fingerprint, Identity},
    net::{self, Address},
    pair::{self, Invite, InviteLink, InviteState, JoinDecision, JoinRequest, Pairing, Terms},
    probe::{self, Found, Who, Word},
    wire::{self, GuestAnswer, GuestAsk, Hello, WireError},
};

/// The protocol name both sides must offer.
pub const ALPN: &[u8] = b"argus-team/1";

/// How long a handshake, a first stream or a first frame may take.
const FIRST_TIME: Duration = Duration::from_secs(10);
/// How long one frame may take to leave.
const WRITE_TIME: Duration = Duration::from_secs(30);
/// How often a side that works on its answer says so on a byte stream
/// ([`ByteWriter::while_working`]): well inside the [`Options::stall`] of the other side.
pub const WAIT_EVERY: Duration = Duration::from_secs(15);
/// How long a handshake from an address that answered may take on the listening side.
const HANDSHAKE_TIME: Duration = Duration::from_secs(3);
/// Connections whose certificate is not read yet.
const MAX_UNKNOWN: usize = 256;
const MAX_UNKNOWN_PER_ADDRESS: usize = 4;
/// Frames that wait to leave for one member: at most this many, and at most this many bytes.
const QUEUE_FRAMES: usize = 1024;
const QUEUE_BYTES: usize = 16 * 1024 * 1024;
/// Events the layer above has not read yet. Over this, members' frames wait in the network.
const EVENT_BACKLOG: usize = 4096;
/// Byte streams one member may have open towards this computer.
const MEMBER_STREAMS: u32 = 8;
const CHUNK: usize = 64 * 1024;
const MAX_JOINS: usize = 16;
const DIAL_ADDRESSES: usize = 4;
/// How long the joiner keeps asking for the admin's answer.
const JOIN_WAIT: Duration = pair::REQUEST_LIFE;
/// What the check of a certificate says to one that is not the expected one.
const NOT_PINNED: &str = "not the pinned device certificate";

const CLOSE_OFF: u32 = 0;
const CLOSE_NOT_KNOWN: u32 = 1;
const CLOSE_DUPLICATE: u32 = 2;
const CLOSE_REMOVED: u32 = 3;
const CLOSE_PROTOCOL: u32 = 4;
const CLOSE_TOO_LARGE: u32 = 5;
const CLOSE_DONE: u32 = 6;
const CLOSE_STALLED: u32 = 7;
const STREAM_CANCEL: u32 = 1;

fn code(value: u32) -> VarInt {
    VarInt::from_u32(value)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Times and switches of the link. The defaults are the ones the product uses.
#[derive(Clone, Debug)]
pub struct Options {
    /// Lab mode: loopback counts as private and port 0 may be bound. Read from
    /// `ARGUS_TEAM_LAB=1` by default.
    pub lab: bool,
    /// How long to wait before a member that is away is dialled again.
    pub redial: Duration,
    pub keep_alive: Duration,
    /// A connection with no packet for this long is over.
    pub idle: Duration,
    /// How long one dial to one address may take.
    pub dial_time: Duration,
    /// Two computers that dial each other at the same time do it within this time. A
    /// connection that is there for longer is given up when its member comes with a new one.
    pub both_dial: Duration,
    /// How often the joiner asks the host whether the admin decided.
    pub join_poll: Duration,
    /// How long a join looks for a host that does not answer. A person can turn on a switch
    /// or allow something in a firewall in this time, on one computer or the other.
    pub look_for: Duration,
    /// How long a byte stream may stand still before it is given up.
    pub stall: Duration,
    /// Lab mode only: the file that says which addresses this computer has
    /// ([`net::LAB_ADDRESSES_ENV`]).
    pub addresses: Option<PathBuf>,
    /// Tests only: ignore loopback sources although lab mode is on.
    #[cfg(test)]
    pub(crate) deaf_to_loopback: bool,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            lab: net::lab_mode(),
            redial: Duration::from_secs(10),
            keep_alive: Duration::from_secs(10),
            idle: Duration::from_secs(30),
            dial_time: Duration::from_secs(4),
            both_dial: Duration::from_secs(5),
            join_poll: Duration::from_secs(3),
            look_for: net::hurried(Duration::from_secs(600)),
            stall: Duration::from_secs(60),
            addresses: net::lab_says(net::LAB_ADDRESSES_ENV).map(PathBuf::from),
            #[cfg(test)]
            deaf_to_loopback: false,
        }
    }
}

impl Options {
    fn hears(&self, source: IpAddr) -> bool {
        #[cfg(test)]
        if self.deaf_to_loopback && net::plain(source).is_loopback() {
            return false;
        }
        net::is_private_source(source, self.lab)
    }

    /// The addresses of this computer the link may bind to.
    fn addresses(&self) -> Vec<Address> {
        match &self.addresses {
            Some(file) if self.lab => net::addresses_in(file),
            _ => net::addresses(self.lab),
        }
    }
}

/// One entry of a workspace's allow list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub fingerprint: Fingerprint,
    /// Where to dial it. May be empty: then only the member can dial.
    pub addresses: Vec<SocketAddr>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkError {
    /// The link is off.
    Off,
    /// The link is on already.
    Running,
    /// The member has no connection whose first frame arrived.
    NotConnected,
    /// The frame is over 256 KiB.
    TooLarge,
    /// Too much waits already. Try again later.
    Busy,
    /// The address or port may not be bound. The text is for the person.
    Address(String),
    /// The port could not be opened. The text is for the person.
    Bind(String),
    /// The call makes no sense as asked. The text is for the person.
    Refused(String),
    /// No request, join or member with this id.
    Unknown,
}

impl fmt::Display for LinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LinkError::Off => f.write_str("The team link is off."),
            LinkError::Running => f.write_str("The team link is on already."),
            LinkError::NotConnected => f.write_str("This member is not connected."),
            LinkError::TooLarge => f.write_str("This is too large to send in one piece."),
            LinkError::Busy => f.write_str("The team link is busy. Try again in a moment."),
            LinkError::Address(text) | LinkError::Bind(text) | LinkError::Refused(text) => f.write_str(text),
            LinkError::Unknown => f.write_str("There is no such request."),
        }
    }
}

impl std::error::Error for LinkError {}

/// What the link tells the layer above.
pub enum Event {
    /// The member's first frame arrived: it is connected. `address` is where to dial it
    /// (the address it came from and the port its link listens on).
    MemberConnected { member: Fingerprint, address: SocketAddr },
    /// The member's connection is over. Only after a `MemberConnected`. No frame of that
    /// connection comes after this.
    MemberGone { member: Fingerprint, why: &'static str },
    /// One frame from a connected member.
    Frame { from: Fingerprint, frame: Value },
    /// A connected member opened a byte stream. Dropping `stream` refuses it.
    Stream {
        from: Fingerprint,
        header: Value,
        stream: Stream,
    },
    /// A computer gave the right code and waits for the admin ([`Link::decide_join`]).
    JoinRequest(JoinRequest),
    /// News about a join this computer started ([`Link::join`]).
    JoinResult { id: String, state: JoinState },
    /// The link is no longer bound. `error` says why when nobody asked for it.
    Stopped { error: Option<String> },
}

impl fmt::Debug for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Kinds and ids only: a frame's contents are never printed.
        match self {
            Event::MemberConnected { member, address } => {
                write!(f, "MemberConnected({member}, {address})")
            }
            Event::MemberGone { member, why } => write!(f, "MemberGone({member}, {why})"),
            Event::Frame { from, .. } => write!(f, "Frame({from})"),
            Event::Stream { from, .. } => write!(f, "Stream({from})"),
            Event::JoinRequest(request) => write!(f, "JoinRequest({})", request.id),
            Event::JoinResult { id, state } => write!(f, "JoinResult({id}, {})", state.word()),
            Event::Stopped { error } => write!(f, "Stopped(error: {})", error.is_some()),
        }
    }
}

/// The reading end of the link's events.
pub struct Events {
    rx: std_mpsc::Receiver<Event>,
    backlog: Arc<AtomicUsize>,
}

impl Events {
    /// Waits for the next event. `None` when the [`Link`] is gone.
    pub fn recv(&self) -> Option<Event> {
        self.took(self.rx.recv().ok())
    }

    pub fn recv_timeout(&self, wait: Duration) -> Option<Event> {
        self.took(self.rx.recv_timeout(wait).ok())
    }

    pub fn try_recv(&self) -> Option<Event> {
        self.took(self.rx.try_recv().ok())
    }

    fn took(&self, event: Option<Event>) -> Option<Event> {
        if event.is_some() {
            self.backlog.fetch_sub(1, SeqCst);
        }
        event
    }
}

struct Outbox {
    tx: std_mpsc::Sender<Event>,
    backlog: Arc<AtomicUsize>,
}

impl Outbox {
    fn emit(&self, event: Event) {
        self.backlog.fetch_add(1, SeqCst);
        if self.tx.send(event).is_err() {
            self.backlog.fetch_sub(1, SeqCst);
        }
    }
}

/// How a join this computer started stands.
#[derive(Clone, PartialEq)]
pub enum JoinState {
    /// Asking the host, or the host said: the admin has not decided yet.
    Waiting,
    /// Admitted. `data` is what the host's layer above handed over.
    Joined {
        data: Value,
    },
    Refused,
    Failed {
        why: String,
    },
}

impl fmt::Debug for JoinState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The word only: what the host handed over is not printed.
        f.write_str(self.word())
    }
}

impl JoinState {
    /// `waiting`, `joined`, `refused` or `failed`.
    pub fn word(&self) -> &'static str {
        match self {
            JoinState::Waiting => "waiting",
            JoinState::Joined { .. } => "joined",
            JoinState::Refused => "refused",
            JoinState::Failed { .. } => "failed",
        }
    }
}

#[derive(Clone, Debug)]
pub struct JoinStatus {
    pub id: String,
    /// What the pasted link said: the host and the workspace.
    pub link: InviteLink,
    pub state: JoinState,
    pub started_at: SystemTime,
    /// Whether the host answered since the join was started. Until then this computer still
    /// looks for it; afterwards it is the admin who is waited for.
    pub reached: bool,
    /// Why the host does not answer, as far as that can be found out: for the person. Only
    /// while the join waits and the last try to reach the host failed.
    pub hint: Option<String>,
}

#[derive(Clone, Debug)]
pub struct PeerStatus {
    pub member: Fingerprint,
    /// Where it is: its address and the port its link listens on.
    pub address: SocketAddr,
    /// True once its first frame arrived.
    pub connected: bool,
    /// True when this computer dialled.
    pub outgoing: bool,
    pub since: SystemTime,
}

/// The last computer that is no member and reached this one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Knocked {
    pub address: IpAddr,
    pub at: SystemTime,
}

#[derive(Clone, Debug)]
pub struct LinkStatus {
    /// True while the UDP port is bound and the link thread lives.
    pub listening: bool,
    pub bound: Option<SocketAddr>,
    /// Since when it listens there.
    pub since: Option<SystemTime>,
    /// Why the link is not listening although it should: a port that could not be opened,
    /// or the link thread's death.
    pub error: Option<String>,
    pub fingerprint: Fingerprint,
    pub peers: Vec<PeerStatus>,
    /// Guests that are being heard right now.
    pub guests: usize,
    /// In memory only: gone when Argus ends.
    pub knocked: Option<Knocked>,
}

struct Peer {
    id: u64,
    member: Fingerprint,
    conn: Connection,
    outgoing: bool,
    address: SocketAddr,
    since: SystemTime,
    /// The same by a clock that nobody sets.
    made: Instant,
    /// The port the member's link listens on, from its hello.
    port: AtomicU32,
    connected: AtomicBool,
    queue: mpsc::Sender<Vec<u8>>,
    /// The bytes in `queue`.
    queued: AtomicUsize,
    why: Mutex<Option<&'static str>>,
}

impl Peer {
    /// Closes the connection and keeps the reason for the `MemberGone` event. A connection
    /// that is over already keeps the reason it ended with.
    fn close(&self, close: u32, why: &'static str) {
        if self.conn.close_reason().is_none() {
            lock(&self.why).get_or_insert(why);
            self.conn.close(code(close), b"");
        }
    }

    fn dial_address(&self) -> SocketAddr {
        match self.port.load(SeqCst) {
            0 => self.address,
            port => SocketAddr::new(self.address.ip(), port as u16),
        }
    }
}

struct Running {
    id: u64,
    cmd: mpsc::UnboundedSender<Cmd>,
    thread: Option<thread::JoinHandle<()>>,
    bound: SocketAddr,
    since: SystemTime,
    kick: Arc<Notify>,
}

struct JoinEntry {
    status: JoinStatus,
    /// What was typed. Empty when it did its work: then the admin is waited for.
    code: String,
    name: String,
    /// Wakes the task that asks for this join when the join is taken off the list.
    over: Arc<Notify>,
}

impl JoinEntry {
    fn waits(&self) -> bool {
        self.status.state == JoinState::Waiting
    }
}

struct State {
    identity: Arc<Identity>,
    running: Option<Running>,
    runs: u64,
    error: Option<String>,
    workspaces: BTreeMap<String, Vec<Member>>,
    pairing: Pairing,
    peers: HashMap<Fingerprint, Arc<Peer>>,
    peer_ids: u64,
    dialing: HashSet<Fingerprint>,
    /// See [`Link::take_not_known`].
    not_known_by: HashSet<Fingerprint>,
    guests: Vec<IpAddr>,
    unknown: Vec<IpAddr>,
    knocked: Option<Knocked>,
    /// Where a member was dialled last and another computer's Argus answered.
    strangers: HashSet<SocketAddr>,
    joins: Vec<JoinEntry>,
    /// The link thread ends because the link is bound somewhere else at once: the joins that
    /// wait go on there.
    joins_go_on: bool,
}

impl State {
    fn allowed(&self, fingerprint: &Fingerprint) -> bool {
        self.workspaces
            .values()
            .any(|members| members.iter().any(|m| m.fingerprint == *fingerprint))
    }

    /// The join with this id, as long as it has no end yet.
    fn waiting_join(&mut self, id: &str) -> Option<&mut JoinEntry> {
        let mut all = self.joins.iter_mut();
        all.find(|entry| entry.status.id == id && entry.waits())
    }

    /// Takes joins off the list, and their tasks end at once.
    fn drop_joins(&mut self, gone: impl Fn(&JoinStatus) -> bool) -> bool {
        let before = self.joins.len();
        self.joins.retain(|entry| {
            let gone = gone(&entry.status);
            if gone {
                entry.over.notify_one();
            }
            !gone
        });
        self.joins.len() != before
    }
}

struct Shared {
    options: Options,
    out: Outbox,
    state: Mutex<State>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// Cuts every connection whose member is on no allow list any more.
    fn enforce(&self, state: &mut State) {
        let cut: Vec<Arc<Peer>> = state
            .peers
            .values()
            .filter(|peer| !state.allowed(&peer.member))
            .cloned()
            .collect();
        for peer in cut {
            state.peers.remove(&peer.member);
            peer.close(CLOSE_REMOVED, "removed here");
            if peer.connected.swap(false, SeqCst) {
                self.out.emit(Event::MemberGone {
                    member: peer.member,
                    why: "removed here",
                });
            }
        }
    }

    /// The link goes off: every member's connection is closed and said to be gone.
    fn drop_peers(&self) {
        let mut state = self.lock();
        let peers: Vec<Arc<Peer>> = state.peers.drain().map(|(_, peer)| peer).collect();
        for peer in peers {
            peer.close(CLOSE_OFF, "the link went off");
            if peer.connected.swap(false, SeqCst) {
                self.out.emit(Event::MemberGone {
                    member: peer.member,
                    why: "the link went off",
                });
            }
        }
    }

    /// The host of this join answered: the computer with the link's certificate is there.
    /// False when nobody waits for that any more.
    fn reached(&self, id: &str) -> bool {
        let mut state = self.lock();
        let Some(entry) = state.waiting_join(id) else {
            return false;
        };
        (entry.status.reached, entry.status.hint) = (true, None);
        true
    }

    /// Nobody answered this join: what is known of the reason.
    fn hint(&self, id: &str, hint: Option<&str>) {
        if let Some(entry) = self.lock().waiting_join(id) {
            entry.status.hint = hint.map(str::to_string);
        }
    }

    /// The link is off: a join that waits hears nothing more.
    fn end_joins(&self, state: &mut State) {
        for entry in state.joins.iter_mut().filter(|entry| entry.waits()) {
            let failed = JoinState::Failed {
                why: "The team link went off.".to_string(),
            };
            (entry.status.state, entry.status.hint) = (failed.clone(), None);
            entry.code.clear();
            self.out.emit(Event::JoinResult {
                id: entry.status.id.clone(),
                state: failed,
            });
        }
    }

    fn set_join(&self, id: &str, state: JoinState) {
        let mut guard = self.lock();
        if let Some(entry) = guard.joins.iter_mut().find(|entry| entry.status.id == id) {
            if entry.status.state != state {
                (entry.status.state, entry.status.hint) = (state.clone(), None);
                entry.code.clear();
                self.out.emit(Event::JoinResult {
                    id: id.to_string(),
                    state,
                });
            }
        }
    }
}

enum Cmd {
    Stop,
    Died(String),
    OpenStream {
        to: Fingerprint,
        header: Vec<u8>,
        reply: std_mpsc::Sender<Result<Stream, LinkError>>,
    },
    Join(String),
    #[cfg(test)]
    Panic,
}

/// The team link of this computer. One per engine; it lives as long as the engine and is
/// bound only between [`Link::start`] and [`Link::stop`].
pub struct Link {
    shared: Arc<Shared>,
    /// Start, stop and rebind one at a time.
    life: Mutex<()>,
}

impl Link {
    /// A link that is off. Events come through the second value.
    pub fn new(identity: Identity, options: Options) -> (Link, Events) {
        let (tx, rx) = std_mpsc::channel();
        let backlog = Arc::new(AtomicUsize::new(0));
        let shared = Arc::new(Shared {
            options,
            out: Outbox {
                tx,
                backlog: backlog.clone(),
            },
            state: Mutex::new(State {
                identity: Arc::new(identity),
                running: None,
                runs: 0,
                error: None,
                workspaces: BTreeMap::new(),
                pairing: Pairing::default(),
                peers: HashMap::new(),
                peer_ids: 0,
                dialing: HashSet::new(),
                not_known_by: HashSet::new(),
                guests: Vec::new(),
                unknown: Vec::new(),
                knocked: None,
                strangers: HashSet::new(),
                joins: Vec::new(),
                joins_go_on: false,
            }),
        });
        (
            Link {
                shared,
                life: Mutex::new(()),
            },
            Events { rx, backlog },
        )
    }

    pub fn fingerprint(&self) -> Fingerprint {
        self.shared.lock().identity.fingerprint()
    }

    /// True in lab mode (tests on one computer).
    pub fn lab(&self) -> bool {
        self.shared.options.lab
    }

    /// The addresses of this computer the link may bind to.
    pub fn addresses(&self) -> Vec<Address> {
        self.shared.options.addresses()
    }

    /// Takes another identity (after a reset). Only while the link is off. Every allow
    /// list, invite, request and join is forgotten: to the others this is a stranger now.
    pub fn set_identity(&self, identity: Identity) -> Result<(), LinkError> {
        let _life = lock(&self.life);
        let mut state = self.shared.lock();
        if state.running.is_some() {
            return Err(LinkError::Running);
        }
        state.identity = Arc::new(identity);
        state.workspaces.clear();
        state.pairing = Pairing::default();
        state.joins.clear();
        state.not_known_by.clear();
        state.knocked = None;
        Ok(())
    }

    /// Binds the one UDP port on the one address and starts the link thread. Returns the
    /// bound address. The address must be a private one of this computer (or loopback in
    /// lab mode), never "every address". Every member is dialled at once.
    pub fn start(&self, bind: SocketAddr) -> Result<SocketAddr, LinkError> {
        let _life = lock(&self.life);
        self.open(bind)
    }

    /// [`Link::start`], for a caller that holds `life`.
    fn open(&self, bind: SocketAddr) -> Result<SocketAddr, LinkError> {
        let lab = self.shared.options.lab;
        if !net::may_bind(bind.ip(), lab) {
            let text =
                "The team link binds only to one private address of this computer: Wi-Fi, LAN or VPN.".to_string();
            self.shared.lock().error = Some(text.clone());
            return Err(LinkError::Address(text));
        }
        if !(lab && bind.port() == 0) {
            if let Err(error) = config::check_port(bind.port()) {
                let text = error.to_string();
                self.shared.lock().error = Some(text.clone());
                return Err(LinkError::Address(text));
            }
        }
        let (dead, identity, run) = {
            let mut state = self.shared.lock();
            let alive = state
                .running
                .as_ref()
                .is_some_and(|r| r.thread.as_ref().is_some_and(|t| !t.is_finished()));
            if alive {
                return Err(LinkError::Running);
            }
            state.runs += 1;
            (state.running.take(), state.identity.clone(), state.runs)
        };
        if let Some(thread) = dead.and_then(|mut running| running.thread.take()) {
            let _ = thread.join();
        }

        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (ready_tx, ready_rx) = std_mpsc::channel();
        let kick = Arc::new(Notify::new());
        let seed = Seed {
            shared: self.shared.clone(),
            identity,
            bind,
            run,
            cmd: cmd_tx.clone(),
            kick: kick.clone(),
        };
        let thread = thread::Builder::new()
            .name("argus-team".to_string())
            .spawn(move || thread_main(seed, cmd_rx, ready_tx))
            .map_err(|error| LinkError::Bind(format!("The link thread could not start: {error}")))?;
        let outcome = match ready_rx.recv_timeout(Duration::from_secs(10)) {
            Ok(outcome) => outcome,
            Err(_) => Err("The link thread did not start.".to_string()),
        };
        let mut state = self.shared.lock();
        match outcome {
            Ok(bound) => {
                state.error = None;
                // What was found out from another address does not hold here.
                state.strangers.clear();
                for entry in state.joins.iter_mut().filter(|entry| entry.waits()) {
                    entry.status.hint = None;
                    let _ = cmd_tx.send(Cmd::Join(entry.status.id.clone()));
                }
                state.running = Some(Running {
                    id: run,
                    cmd: cmd_tx,
                    thread: Some(thread),
                    bound,
                    since: SystemTime::now(),
                    kick,
                });
                Ok(bound)
            }
            Err(text) => {
                state.error = Some(text.clone());
                drop(state);
                let _ = cmd_tx.send(Cmd::Stop);
                let _ = thread.join();
                Err(LinkError::Bind(text))
            }
        }
    }

    /// Binds the link at another address or port. The connections end and are made again from
    /// there. A join that waits goes on from there too: its person was perhaps told to choose
    /// another address. When nothing can be bound there the link is off.
    pub fn rebind(&self, bind: SocketAddr) -> Result<SocketAddr, LinkError> {
        let _life = lock(&self.life);
        self.halt(true);
        let bound = self.open(bind);
        if bound.is_err() {
            self.shared.end_joins(&mut self.shared.lock());
        }
        bound
    }

    /// Closes every connection and the port. Nothing is bound afterwards.
    pub fn stop(&self) {
        let _life = lock(&self.life);
        self.halt(false);
    }

    /// [`Link::stop`], for a caller that holds `life`.
    fn halt(&self, joins_go_on: bool) {
        let running = {
            let mut state = self.shared.lock();
            let running = state.running.take();
            state.joins_go_on = joins_go_on && running.is_some();
            running
        };
        if let Some(mut running) = running {
            let _ = running.cmd.send(Cmd::Stop);
            if let Some(thread) = running.thread.take() {
                let _ = thread.join();
            }
        }
        let mut state = self.shared.lock();
        state.joins_go_on = false;
        // Off because the user said so: an older error no longer holds.
        state.error = None;
    }

    pub fn status(&self) -> LinkStatus {
        let state = self.shared.lock();
        let alive = state
            .running
            .as_ref()
            .is_some_and(|r| r.thread.as_ref().is_some_and(|t| !t.is_finished()));
        let mut error = state.error.clone();
        if state.running.is_some() && !alive && error.is_none() {
            error = Some("The link thread stopped.".to_string());
        }
        let mut peers: Vec<PeerStatus> = state
            .peers
            .values()
            .map(|peer| PeerStatus {
                member: peer.member,
                address: peer.dial_address(),
                connected: peer.connected.load(SeqCst),
                outgoing: peer.outgoing,
                since: peer.since,
            })
            .collect();
        peers.sort_by_key(|peer| peer.member);
        LinkStatus {
            listening: alive,
            bound: state.running.as_ref().filter(|_| alive).map(|r| r.bound),
            since: state.running.as_ref().filter(|_| alive).map(|r| r.since),
            error,
            fingerprint: state.identity.fingerprint(),
            peers,
            guests: state.guests.len(),
            knocked: state.knocked.clone(),
        }
    }

    /// Sets the allow list of one workspace. The link admits the union of all workspaces'
    /// lists. A connected member that is on no list after this call is cut off before the
    /// call returns, and a later connection of it is closed unheard.
    pub fn set_workspace(&self, workspace_id: &str, members: Vec<Member>) {
        let mut state = self.shared.lock();
        state.workspaces.insert(workspace_id.to_string(), members);
        self.shared.enforce(&mut state);
        if let Some(running) = &state.running {
            running.kick.notify_one();
        }
    }

    /// Forgets a workspace: its allow list, its open invite and its waiting requests.
    pub fn drop_workspace(&self, workspace_id: &str) {
        let mut state = self.shared.lock();
        state.workspaces.remove(workspace_id);
        state.pairing.drop_workspace(workspace_id);
        self.shared.enforce(&mut state);
    }

    /// Sends one frame to a connected member. Frames to one member arrive in the order
    /// they were sent while its connection lives; a frame on a connection that breaks is
    /// lost, and the layer above catches up by its own sequence numbers.
    pub fn send<T: Serialize>(&self, to: &Fingerprint, frame: &T) -> Result<(), LinkError> {
        let bytes = wire::encode(frame).map_err(|_| LinkError::TooLarge)?;
        self.send_bytes(to, bytes)
    }

    fn send_bytes(&self, to: &Fingerprint, bytes: Vec<u8>) -> Result<(), LinkError> {
        let state = self.shared.lock();
        if state.running.is_none() {
            return Err(LinkError::Off);
        }
        let peer = state
            .peers
            .get(to)
            .filter(|peer| peer.connected.load(SeqCst))
            .ok_or(LinkError::NotConnected)?;
        let size = bytes.len();
        if peer.queued.fetch_add(size, SeqCst) + size > QUEUE_BYTES {
            peer.queued.fetch_sub(size, SeqCst);
            return Err(LinkError::Busy);
        }
        peer.queue.try_send(bytes).map_err(|error| {
            peer.queued.fetch_sub(size, SeqCst);
            match error {
                mpsc::error::TrySendError::Full(_) => LinkError::Busy,
                mpsc::error::TrySendError::Closed(_) => LinkError::NotConnected,
            }
        })
    }

    /// Opens a two-way byte stream to a connected member. `header` (at most 256 KiB) says
    /// what the stream is for; the other side gets it in [`Event::Stream`]. Blocks for up
    /// to 15 seconds. Call it from a plain thread.
    pub fn open_stream<T: Serialize>(&self, to: &Fingerprint, header: &T) -> Result<Stream, LinkError> {
        let header = wire::encode(header).map_err(|_| LinkError::TooLarge)?;
        let (reply, answer) = std_mpsc::channel();
        {
            let state = self.shared.lock();
            let running = state.running.as_ref().ok_or(LinkError::Off)?;
            running
                .cmd
                .send(Cmd::OpenStream { to: *to, header, reply })
                .map_err(|_| LinkError::Off)?;
        }
        answer
            .recv_timeout(Duration::from_secs(15))
            .map_err(|_| LinkError::Busy)?
    }

    /// Opens an invite for a workspace: the link text and the code. An older open invite
    /// of the workspace is void. One use, 10 minutes, memory only. The link names the one
    /// address the link is bound to.
    pub fn open_invite(&self, workspace_id: &str, workspace_name: &str) -> Result<Invite, LinkError> {
        self.open_invite_with(workspace_id, workspace_name, &Terms::default())
    }

    /// [`Link::open_invite`] for more than one computer, for longer, or with the role its
    /// computers get. The link itself lets nobody in: a request that names a role is
    /// decided by the layer above when it hears of it.
    pub fn open_invite_with(
        &self,
        workspace_id: &str,
        workspace_name: &str,
        terms: &Terms,
    ) -> Result<Invite, LinkError> {
        let mut state = self.shared.lock();
        let bound = state.running.as_ref().map(|r| r.bound).ok_or(LinkError::Off)?;
        if workspace_id.is_empty() || workspace_id.len() > 64 {
            return Err(LinkError::Refused("A workspace id has 1 to 64 characters.".to_string()));
        }
        let fingerprint = state.identity.fingerprint();
        let (invite_id, code, expires_at) = state.pairing.open(workspace_id, terms, Instant::now());
        let link = InviteLink {
            workspace_id: workspace_id.to_string(),
            workspace_name: pair::clean_name(workspace_name, pair::NAME_CHARS),
            addresses: vec![bound.ip()],
            port: bound.port(),
            fingerprint,
            invite_id,
        };
        let link = link.to_text();
        state.pairing.note_link(&invite_id, &link);
        Ok(Invite {
            link,
            code,
            expires_at,
            uses: terms.uses,
            uses_left: terms.uses,
            admit: terms.admit.clone(),
        })
    }

    /// The workspace's open invite with its link and its code once more, for the person who
    /// made it. `None` when none is open.
    pub fn shown_invite(&self, workspace_id: &str) -> Option<Invite> {
        self.shared.lock().pairing.shown(workspace_id, Instant::now())
    }

    /// Closes the workspace's open invite. True when one was open.
    pub fn close_invite(&self, workspace_id: &str) -> bool {
        self.shared.lock().pairing.close(workspace_id)
    }

    /// How the workspace's open invite stands, or `None` when none is open. The link text
    /// and the code are not given out again.
    pub fn invite(&self, workspace_id: &str) -> Option<InviteState> {
        self.shared.lock().pairing.open_now(workspace_id, Instant::now())
    }

    /// A member is off a workspace's list: the answer its request once got no longer holds,
    /// and it can ask again.
    pub fn forget_answer(&self, workspace_id: &str, member: &Fingerprint) {
        self.shared.lock().pairing.forget_answer(workspace_id, member);
    }

    /// The members whose computers answered a dial since this was last asked, and said that
    /// they do not know this one: they have it on none of their lists. While that is so they
    /// say it again at each dial.
    pub fn take_not_known(&self) -> Vec<Fingerprint> {
        self.shared.lock().not_known_by.drain().collect()
    }

    /// The requests that wait for the admin, oldest first.
    pub fn join_requests(&self) -> Vec<JoinRequest> {
        self.shared.lock().pairing.waiting(Instant::now())
    }

    /// Records the admin's decision. The joiner learns it the next time it asks (it asks
    /// every few seconds). To admit: first put the request's fingerprint on the workspace's
    /// allow list with [`Link::set_workspace`], then call this.
    pub fn decide_join(&self, id: &str, decision: JoinDecision) -> Result<JoinRequest, LinkError> {
        if let JoinDecision::Admit { data } = &decision {
            let answer = GuestAnswer::Joined { data: data.clone() };
            wire::encode_within(&answer, wire::MAX_ANSWER).map_err(|_| LinkError::TooLarge)?;
        }
        self.shared
            .lock()
            .pairing
            .decide(id, decision, Instant::now())
            .ok_or(LinkError::Unknown)
    }

    /// Starts to join the workspace of a pasted link. The link must be on. Returns the
    /// join's id; how it goes on comes as [`Event::JoinResult`] and through [`Link::joins`].
    ///
    /// An older join to the same workspace of the same host ends without a word and leaves
    /// the list, unless it was let in: the person pasted the link again, or a newer one.
    pub fn join(&self, link: &InviteLink, code: &str, name: &str) -> Result<String, LinkError> {
        let refused = |text: &str| Err(LinkError::Refused(text.to_string()));
        if pair::read_code(code).is_none() {
            return refused("The code has 6 letters and digits.");
        }
        let name = pair::clean_name(name, pair::NAME_CHARS);
        if name.is_empty() {
            return refused("Type a name the others will see.");
        }
        if !link.addresses.iter().any(|ip| self.shared.options.hears(*ip)) {
            return refused("This link points outside your network. Both computers must be on one Wi-Fi, LAN or VPN.");
        }
        let mut state = self.shared.lock();
        if link.fingerprint == state.identity.fingerprint() {
            return refused("This link was made on this computer.");
        }
        if state.running.is_none() {
            return Err(LinkError::Off);
        }
        let same = |old: &InviteLink| {
            (old.fingerprint, old.workspace_id.as_str()) == (link.fingerprint, link.workspace_id.as_str())
        };
        state.drop_joins(|join| same(&join.link) && !matches!(join.state, JoinState::Joined { .. }));
        if state.joins.len() >= MAX_JOINS {
            match state.joins.iter().position(|entry| !entry.waits()) {
                Some(done) => drop(state.joins.remove(done)),
                None => return Err(LinkError::Busy),
            }
        }
        let id = format!("n_{}", hex(&random::<8>()));
        state.joins.push(JoinEntry {
            status: JoinStatus {
                id: id.clone(),
                link: link.clone(),
                state: JoinState::Waiting,
                started_at: SystemTime::now(),
                reached: false,
                hint: None,
            },
            code: code.to_string(),
            name,
            over: Arc::new(Notify::new()),
        });
        let running = state.running.as_ref().ok_or(LinkError::Off)?;
        running.cmd.send(Cmd::Join(id.clone())).map_err(|_| LinkError::Off)?;
        Ok(id)
    }

    /// The joins this computer started, oldest first.
    pub fn joins(&self) -> Vec<JoinStatus> {
        self.shared
            .lock()
            .joins
            .iter()
            .map(|entry| entry.status.clone())
            .collect()
    }

    /// Drops a join from the list. One that still waits stops asking at once. One that was
    /// let in stays: the host has this computer on its list by then. False when nothing was
    /// dropped.
    pub fn forget_join(&self, id: &str) -> bool {
        let mut state = self.shared.lock();
        state.drop_joins(|join| join.id == id && !matches!(join.state, JoinState::Joined { .. }))
    }

    /// A join that was let in, and whose workspace the layer above could not take: it failed
    /// after all, and a link that is pasted again takes its place.
    pub(crate) fn fail_join(&self, id: &str, why: &str) {
        let mut state = self.shared.lock();
        if let Some(entry) = state.joins.iter_mut().find(|entry| entry.status.id == id) {
            entry.status.state = JoinState::Failed { why: why.to_string() };
        }
    }

    /// Whether the Argus of another computer answered at `address` when a member was looked
    /// for there last.
    pub(crate) fn is_stranger(&self, address: &SocketAddr) -> bool {
        self.shared.lock().strangers.contains(address)
    }

    #[cfg(test)]
    fn send_raw(&self, to: &Fingerprint, bytes: Vec<u8>) -> Result<(), LinkError> {
        self.send_bytes(to, bytes)
    }

    #[cfg(test)]
    fn kill_thread(&self) {
        let state = self.shared.lock();
        let _ = state.running.as_ref().unwrap().cmd.send(Cmd::Panic);
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.stop();
    }
}

// ---------------------------------------------------------------------------------------
// The link thread
// ---------------------------------------------------------------------------------------

struct Seed {
    shared: Arc<Shared>,
    identity: Arc<Identity>,
    bind: SocketAddr,
    run: u64,
    cmd: mpsc::UnboundedSender<Cmd>,
    kick: Arc<Notify>,
}

/// What every task of the link thread holds.
#[derive(Clone)]
struct Ctx {
    shared: Arc<Shared>,
    identity: Arc<Identity>,
    endpoint: Endpoint,
    bound: SocketAddr,
    transport: Arc<quinn::TransportConfig>,
    cmd: mpsc::UnboundedSender<Cmd>,
}

/// The body of the thread `argus-team`. Whatever ends it, an error or a panic, is caught
/// here and written where [`Link::status`] reads it.
fn thread_main(
    seed: Seed,
    commands: mpsc::UnboundedReceiver<Cmd>,
    ready: std_mpsc::Sender<Result<SocketAddr, String>>,
) {
    let (shared, run) = (seed.shared.clone(), seed.run);
    let ended = std::panic::catch_unwind(AssertUnwindSafe(
        move || match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(runtime) => runtime.block_on(run_link(seed, commands, ready)),
            Err(error) => {
                let _ = ready.send(Err(format!("The link thread could not start: {error}")));
                End::NeverBound
            }
        },
    ));
    let error = match ended {
        // `start` already told its caller why; there is nothing to clean up.
        Ok(End::NeverBound) => return,
        Ok(End::Stopped) => None,
        Ok(End::Died(text)) => Some(text),
        Err(panic) => {
            let text = panic
                .downcast_ref::<&str>()
                .map(|text| text.to_string())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown reason".to_string());
            Some(format!("The link thread stopped: {text}"))
        }
    };

    shared.drop_peers();
    let mut state = shared.lock();
    state.dialing.clear();
    state.guests.clear();
    state.unknown.clear();
    state.pairing.close_all();
    if !state.joins_go_on {
        shared.end_joins(&mut state);
    }
    if state.running.as_ref().is_some_and(|running| running.id == run) {
        // Nobody asked for this end (`stop` takes `running` first): the thread ended by
        // itself. The error below is what `status` shows from now on.
        state.running = None;
    }
    if error.is_some() {
        state.error = error.clone();
    }
    shared.out.emit(Event::Stopped { error });
}

/// How the link thread ended.
enum End {
    /// The port could not be opened. `start` has the reason.
    NeverBound,
    /// `stop` was called.
    Stopped,
    /// Nobody asked for it.
    Died(String),
}

async fn run_link(
    seed: Seed,
    mut commands: mpsc::UnboundedReceiver<Cmd>,
    ready: std_mpsc::Sender<Result<SocketAddr, String>>,
) -> End {
    let opened =
        transport(&seed.shared.options).and_then(|transport| Ok((open_endpoint(&seed, transport.clone())?, transport)));
    let ((endpoint, bound), transport) = match opened {
        Ok(opened) => opened,
        Err(text) => {
            let _ = ready.send(Err(text));
            return End::NeverBound;
        }
    };
    let ctx = Ctx {
        shared: seed.shared.clone(),
        identity: seed.identity.clone(),
        endpoint: endpoint.clone(),
        bound,
        transport,
        cmd: seed.cmd.clone(),
    };
    let _ = ready.send(Ok(bound));
    tokio::spawn(accept_loop(ctx.clone()));
    tokio::spawn(dial_loop(ctx.clone(), seed.kick.clone()));

    let result = loop {
        match commands.recv().await {
            None | Some(Cmd::Stop) => break End::Stopped,
            Some(Cmd::Died(text)) => break End::Died(text),
            Some(Cmd::OpenStream { to, header, reply }) => {
                tokio::spawn(open_stream(ctx.clone(), to, header, reply));
            }
            Some(Cmd::Join(id)) => {
                tokio::spawn(join_host(ctx.clone(), id));
            }
            #[cfg(test)]
            Some(Cmd::Panic) => panic!("asked to by a test"),
        }
    };
    ctx.shared.drop_peers();
    endpoint.close(code(CLOSE_OFF), b"");
    let _ = tokio::time::timeout(Duration::from_millis(500), endpoint.wait_idle()).await;
    result
}

fn open_endpoint(seed: &Seed, transport: Arc<quinn::TransportConfig>) -> Result<(Endpoint, SocketAddr), String> {
    let could_not = |error: &dyn fmt::Display| {
        format!(
            "Could not open UDP port {} on {}: {error}",
            seed.bind.port(),
            seed.bind.ip()
        )
    };
    let server = server_config(&seed.identity, transport)?;
    let socket = std::net::UdpSocket::bind(seed.bind).map_err(|error| could_not(&error))?;
    socket.set_nonblocking(true).map_err(|error| could_not(&error))?;
    let bound = socket.local_addr().map_err(|error| could_not(&error))?;
    let endpoint = Endpoint::new(
        quinn::EndpointConfig::default(),
        Some(server),
        socket,
        Arc::new(quinn::TokioRuntime),
    )
    .map_err(|error| could_not(&error))?;
    Ok((endpoint, bound))
}

fn transport(options: &Options) -> Result<Arc<quinn::TransportConfig>, String> {
    let idle =
        quinn::IdleTimeout::try_from(options.idle).map_err(|_| "The idle time of the link is too long.".to_string())?;
    let mut transport = quinn::TransportConfig::default();
    transport
        .keep_alive_interval(Some(options.keep_alive))
        .max_idle_timeout(Some(idle))
        // What the other side may open towards this one: its one stream of frames, and a
        // few byte streams (a guest uses one of them for its one question).
        .max_concurrent_uni_streams(code(1))
        .max_concurrent_bidi_streams(code(MEMBER_STREAMS))
        .datagram_receive_buffer_size(None);
    Ok(Arc::new(transport))
}

fn server_config(identity: &Identity, transport: Arc<quinn::TransportConfig>) -> Result<quinn::ServerConfig, String> {
    let bad = |error: &dyn fmt::Display| format!("The device identity cannot be used: {error}");
    let mut tls = rustls::ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|error| bad(&error))?
        .with_client_cert_verifier(Arc::new(AnyDevice { provider: provider() }))
        .with_single_cert(vec![identity.certificate()], identity.key())
        .map_err(|error| bad(&error))?;
    tls.alpn_protocols = vec![ALPN.to_vec()];
    let crypto = QuicServerConfig::try_from(tls).map_err(|error| bad(&error))?;
    let mut server = quinn::ServerConfig::with_crypto(Arc::new(crypto));
    server.transport_config(transport);
    // A connection stays at the address it came from; a member that moves dials again.
    server.migration(false);
    Ok(server)
}

fn client_config(
    identity: &Identity,
    expected: Fingerprint,
    transport: Arc<quinn::TransportConfig>,
) -> Result<quinn::ClientConfig, String> {
    let bad = |error: &dyn fmt::Display| format!("The device identity cannot be used: {error}");
    let mut tls = rustls::ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|error| bad(&error))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pinned {
            expected,
            provider: provider(),
        }))
        .with_client_auth_cert(vec![identity.certificate()], identity.key())
        .map_err(|error| bad(&error))?;
    tls.alpn_protocols = vec![ALPN.to_vec()];
    let crypto = QuicClientConfig::try_from(tls).map_err(|error| bad(&error))?;
    let mut client = quinn::ClientConfig::new(Arc::new(crypto));
    client.transport_config(transport);
    Ok(client)
}

/// The listening side's check of the certificate a dialler shows.
///
/// Any one self-made certificate passes here, and the handshake still proves that the
/// dialler holds its key. Whether that certificate is a member, a guest or nobody is
/// decided after the handshake, by its fingerprint.
#[derive(Debug)]
struct AnyDevice {
    provider: Arc<CryptoProvider>,
}

impl ClientCertVerifier for AnyDevice {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        if !intermediates.is_empty() || end_entity.len() > 4096 {
            return Err(rustls::Error::General("not a device certificate".to_string()));
        }
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

/// The dialling side's check: the certificate must be the one whose fingerprint was pinned
/// (from the invite link, or from the member list). A dial to anybody else ends inside the
/// handshake, before a byte of ours is sent. The fingerprint is checked once more after it.
#[derive(Debug)]
struct Pinned {
    expected: Fingerprint,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if Fingerprint::of(end_entity) == self.expected {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(NOT_PINNED.to_string()))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

fn peer_fingerprint(conn: &Connection) -> Option<Fingerprint> {
    let certificates = conn.peer_identity()?.downcast::<Vec<CertificateDer<'static>>>().ok()?;
    Some(Fingerprint::of(certificates.first()?.as_ref()))
}

enum Either<A, B> {
    A(A),
    B(B),
}

/// Whichever of the two is done first; `a` wins a tie. The other one is dropped.
async fn race<A: Future, B: Future>(a: A, b: B) -> Either<A::Output, B::Output> {
    let mut a = std::pin::pin!(a);
    let mut b = std::pin::pin!(b);
    std::future::poll_fn(|cx| {
        if let Poll::Ready(value) = a.as_mut().poll(cx) {
            return Poll::Ready(Either::A(value));
        }
        if let Poll::Ready(value) = b.as_mut().poll(cx) {
            return Poll::Ready(Either::B(value));
        }
        Poll::Pending
    })
    .await
}

/// One place in a list with a cap: connections not yet known, or guests being heard.
struct Slot {
    shared: Arc<Shared>,
    guest: bool,
    ip: IpAddr,
}

impl Slot {
    fn take(shared: &Arc<Shared>, guest: bool, ip: IpAddr) -> Option<Slot> {
        let mut state = shared.lock();
        let (list, total, each) = if guest {
            (&mut state.guests, pair::MAX_GUESTS, pair::MAX_GUESTS_PER_ADDRESS)
        } else {
            (&mut state.unknown, MAX_UNKNOWN, MAX_UNKNOWN_PER_ADDRESS)
        };
        if list.len() >= total || list.iter().filter(|held| **held == ip).count() >= each {
            return None;
        }
        list.push(ip);
        Some(Slot {
            shared: shared.clone(),
            guest,
            ip,
        })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        let list = if self.guest {
            &mut state.guests
        } else {
            &mut state.unknown
        };
        if let Some(at) = list.iter().position(|held| *held == self.ip) {
            list.swap_remove(at);
        }
    }
}

struct DialGuard {
    shared: Arc<Shared>,
    member: Fingerprint,
}

impl Drop for DialGuard {
    fn drop(&mut self) {
        self.shared.lock().dialing.remove(&self.member);
    }
}

async fn accept_loop(ctx: Ctx) {
    while let Some(incoming) = ctx.endpoint.accept().await {
        let ip = net::plain(incoming.remote_address().ip());
        // Not from a private network: no answer from here, not even a refusal. (A packet of an
        // unknown QUIC version is answered by the library before it comes here.)
        if !ctx.shared.options.hears(ip) {
            incoming.ignore();
            continue;
        }
        // A handshake place is given only to an address that answered: the first packet's
        // source is whatever its sender wrote, so it gets a retry packet and nothing else.
        if !incoming.remote_address_validated() {
            let _ = incoming.retry();
            continue;
        }
        let Some(slot) = Slot::take(&ctx.shared, false, ip) else {
            incoming.ignore();
            continue;
        };
        tokio::spawn(incoming_connection(ctx.clone(), incoming, ip, slot));
    }
    let _ = ctx.cmd.send(Cmd::Died("The link's socket closed.".to_string()));
}

async fn incoming_connection(ctx: Ctx, incoming: quinn::Incoming, ip: IpAddr, slot: Slot) {
    let Ok(connecting) = incoming.accept() else { return };
    let Ok(Ok(conn)) = tokio::time::timeout(HANDSHAKE_TIME, connecting).await else {
        return;
    };
    let fingerprint = peer_fingerprint(&conn);
    drop(slot);
    let Some(fingerprint) = fingerprint.filter(|f| *f != ctx.identity.fingerprint()) else {
        conn.close(code(CLOSE_NOT_KNOWN), b"");
        return;
    };
    let member = {
        let mut state = ctx.shared.lock();
        let member = state.allowed(&fingerprint);
        if !member {
            // Whatever becomes of it: the way from there to here is open.
            let at = SystemTime::now();
            state.knocked = Some(Knocked { address: ip, at });
        }
        member
    };
    if member {
        member_arrives(ctx, conn, fingerprint, ip).await;
    } else {
        guest_arrives(ctx, conn, fingerprint, ip).await;
    }
}

/// A certificate that is no member. It is heard only while an invite is open or its own
/// request waits, only when its address is not locked and a guest's place is free: then for
/// one frame of at most 512 bytes inside 10 seconds.
async fn guest_arrives(ctx: Ctx, conn: Connection, fingerprint: Fingerprint, ip: IpAddr) {
    let heard = {
        let mut state = ctx.shared.lock();
        let now = Instant::now();
        (state.pairing.any_open(now) || state.pairing.knows(&fingerprint, now)) && !state.pairing.locked(ip, now)
    };
    let slot = if heard { Slot::take(&ctx.shared, true, ip) } else { None };
    let Some(_slot) = slot else {
        conn.close(code(CLOSE_NOT_KNOWN), b"");
        return;
    };
    enum First {
        Frames,
        Guest(SendStream, GuestAsk),
    }
    let first = tokio::time::timeout(pair::GUEST_TIME, async {
        match race(conn.accept_uni(), conn.accept_bi()).await {
            Either::A(Ok(_)) => Some(First::Frames),
            Either::B(Ok((send, mut recv))) => {
                let ask = read_guest_ask(&mut recv).await?;
                Some(First::Guest(send, ask))
            }
            _ => None,
        }
    })
    .await
    .ok()
    .flatten();
    match first {
        Some(First::Guest(send, ask)) => answer_guest(&ctx, &conn, send, &ask, fingerprint, ip, false).await,
        // It speaks as a member: it was one, and has not heard that it is off the list. That
        // is no try to guess a code, and it dials every few seconds. Counted as failures,
        // these dials would lock out the link its person pastes to come back.
        Some(First::Frames) => conn.close(code(CLOSE_NOT_KNOWN), b""),
        None => {
            ctx.shared.lock().pairing.failure(ip, Instant::now());
            conn.close(code(CLOSE_PROTOCOL), b"");
        }
    }
}

async fn read_guest_ask(recv: &mut RecvStream) -> Option<GuestAsk> {
    let mut kind = [0u8; 1];
    recv.read_exact(&mut kind).await.ok()?;
    if kind[0] != wire::KIND_GUEST {
        return None;
    }
    wire::read_as(recv, wire::MAX_GUEST_FRAME).await.ok()?
}

async fn answer_guest(
    ctx: &Ctx,
    conn: &Connection,
    mut send: SendStream,
    ask: &GuestAsk,
    fingerprint: Fingerprint,
    ip: IpAddr,
    member: bool,
) {
    let answer = {
        let mut state = ctx.shared.lock();
        let verdict = state.pairing.judge(ask, fingerprint, ip, member, Instant::now());
        if let Some(request) = verdict.request {
            ctx.shared.out.emit(Event::JoinRequest(request));
        }
        verdict.answer
    };
    let bytes = answer.and_then(|answer| wire::encode_within(&answer, wire::MAX_ANSWER).ok());
    if let Some(bytes) = bytes {
        let _ = tokio::time::timeout(Duration::from_secs(5), async {
            send.write_all(&bytes).await.ok()?;
            send.finish().ok()?;
            // The guest closes when it has read the answer.
            conn.closed().await;
            Some(())
        })
        .await;
    }
    conn.close(code(CLOSE_DONE), b"");
}

/// A member dialled. Its first stream says what it wants: its stream of frames, or (to join
/// one more workspace of this host) a guest's question.
async fn member_arrives(ctx: Ctx, conn: Connection, fingerprint: Fingerprint, ip: IpAddr) {
    enum First {
        Frames(RecvStream),
        Guest(SendStream, GuestAsk),
    }
    let first = tokio::time::timeout(FIRST_TIME, async {
        match race(conn.accept_uni(), conn.accept_bi()).await {
            Either::A(Ok(mut recv)) => {
                let mut kind = [0u8; 1];
                recv.read_exact(&mut kind).await.ok()?;
                (kind[0] == wire::KIND_FRAMES).then_some(First::Frames(recv))
            }
            Either::B(Ok((send, mut recv))) => {
                let ask = read_guest_ask(&mut recv).await?;
                Some(First::Guest(send, ask))
            }
            _ => None,
        }
    })
    .await
    .ok()
    .flatten();
    match first {
        Some(First::Frames(recv)) => member_connection(ctx, conn, fingerprint, false, Some(recv), None).await,
        Some(First::Guest(send, ask)) => answer_guest(&ctx, &conn, send, &ask, fingerprint, ip, true).await,
        None => conn.close(code(CLOSE_PROTOCOL), b""),
    }
}

/// Of two connections to one member, the one dialled by the computer with the lower
/// fingerprint stays. Both computers hold the same two fingerprints, so both keep the
/// same connection. Two connections dialled by the same side: the later one stays (the
/// dialler gave the older one up).
fn keeps_old(me: Fingerprint, member: Fingerprint, old_outgoing: bool, new_outgoing: bool) -> bool {
    let dialler = |outgoing: bool| if outgoing { me } else { member };
    old_outgoing != new_outgoing && dialler(old_outgoing) < dialler(new_outgoing)
}

/// Makes this connection the member's one connection, or closes it.
fn adopt(
    ctx: &Ctx,
    conn: &Connection,
    member: Fingerprint,
    outgoing: bool,
) -> Option<(Arc<Peer>, mpsc::Receiver<Vec<u8>>)> {
    let mut state = ctx.shared.lock();
    if !state.allowed(&member) {
        conn.close(code(CLOSE_NOT_KNOWN), b"");
        return None;
    }
    if let Some(old) = state.peers.get(&member).cloned() {
        let old_lives = old.conn.close_reason().is_none();
        // Nobody dials a member it has a connection to. So the member of an older one does not
        // have it any more: its Argus was killed and is there again. Until the idle time is
        // over the dead connection looks alive here, and it may not keep the new one out.
        let is_young = old.made.elapsed() < ctx.shared.options.both_dial;
        let me = ctx.identity.fingerprint();
        if old_lives && is_young && keeps_old(me, member, old.outgoing, outgoing) {
            conn.close(code(CLOSE_DUPLICATE), b"");
            return None;
        }
        state.peers.remove(&member);
        old.close(CLOSE_DUPLICATE, "another connection took over");
        if old.connected.swap(false, SeqCst) {
            ctx.shared.out.emit(Event::MemberGone {
                member,
                why: "another connection took over",
            });
        }
    }
    state.peer_ids += 1;
    let (queue, queued) = mpsc::channel(QUEUE_FRAMES);
    let peer = Arc::new(Peer {
        id: state.peer_ids,
        member,
        conn: conn.clone(),
        outgoing,
        address: SocketAddr::new(net::plain(conn.remote_address().ip()), conn.remote_address().port()),
        since: SystemTime::now(),
        made: Instant::now(),
        port: AtomicU32::new(0),
        connected: AtomicBool::new(false),
        queue,
        queued: AtomicUsize::new(0),
        why: Mutex::new(None),
    });
    state.peers.insert(member, peer.clone());
    Some((peer, queued))
}

/// Runs one member connection until it is over.
async fn member_connection(
    ctx: Ctx,
    conn: Connection,
    member: Fingerprint,
    outgoing: bool,
    first: Option<RecvStream>,
    dialing: Option<DialGuard>,
) {
    let adopted = adopt(&ctx, &conn, member, outgoing);
    drop(dialing);
    let Some((peer, queued)) = adopted else { return };
    tokio::spawn(write_frames(ctx.clone(), peer.clone(), queued));
    tokio::spawn(read_frames(ctx.clone(), peer.clone(), first));
    tokio::spawn(accept_streams(ctx.clone(), peer.clone()));
    let error = conn.closed().await;

    let mut state = ctx.shared.lock();
    if state.peers.get(&member).is_some_and(|current| current.id == peer.id) {
        state.peers.remove(&member);
    }
    if peer.connected.swap(false, SeqCst) {
        let why = lock(&peer.why).unwrap_or_else(|| why_closed(&error));
        ctx.shared.out.emit(Event::MemberGone { member, why });
    } else if outgoing && not_known(&error) {
        state.not_known_by.insert(member);
    }
}

/// Whether the other side closed because it does not know this computer.
fn not_known(error: &ConnectionError) -> bool {
    match error {
        ConnectionError::ApplicationClosed(close) => close.error_code == code(CLOSE_NOT_KNOWN),
        _ => false,
    }
}

fn why_closed(error: &ConnectionError) -> &'static str {
    match error {
        ConnectionError::ApplicationClosed(close) => match u32::try_from(close.error_code.into_inner()) {
            Ok(CLOSE_OFF) => "the other side turned its link off",
            Ok(CLOSE_NOT_KNOWN) => "the other side does not know this computer",
            Ok(CLOSE_DUPLICATE) => "another connection took over",
            Ok(CLOSE_REMOVED) => "removed by the other side",
            Ok(CLOSE_TOO_LARGE) => "a frame was over the limit",
            _ => "closed by the other side",
        },
        ConnectionError::TimedOut => "no answer",
        ConnectionError::LocallyClosed => "closed here",
        _ => "the connection was lost",
    }
}

/// This side's stream of frames: the hello, then what [`Link::send`] queues.
async fn write_frames(ctx: Ctx, peer: Arc<Peer>, mut queued: mpsc::Receiver<Vec<u8>>) {
    let hello = Hello {
        v: wire::VERSION,
        port: ctx.bound.port(),
    };
    let opened = tokio::time::timeout(WRITE_TIME, async {
        let hello = wire::encode_within(&hello, wire::MAX_HELLO).ok()?;
        let mut send = peer.conn.open_uni().await.ok()?;
        send.write_all(&[wire::KIND_FRAMES]).await.ok()?;
        send.write_all(&hello).await.ok()?;
        Some(send)
    })
    .await
    .ok()
    .flatten();
    let Some(mut send) = opened else {
        peer.close(CLOSE_PROTOCOL, "the connection was lost");
        return;
    };
    loop {
        let bytes = match race(queued.recv(), peer.conn.closed()).await {
            Either::A(Some(bytes)) => bytes,
            _ => return,
        };
        peer.queued.fetch_sub(bytes.len(), SeqCst);
        match tokio::time::timeout(WRITE_TIME, send.write_all(&bytes)).await {
            Ok(Ok(())) => {}
            _ => {
                peer.close(CLOSE_STALLED, "the other side took no data");
                return;
            }
        }
    }
}

/// The member's stream of frames: its hello makes it connected, then every frame is an event.
async fn read_frames(ctx: Ctx, peer: Arc<Peer>, first: Option<RecvStream>) {
    let shared = &ctx.shared;
    let opened = tokio::time::timeout(FIRST_TIME, async {
        let mut recv = match first {
            Some(recv) => recv,
            None => {
                let mut recv = peer.conn.accept_uni().await.ok()?;
                let mut kind = [0u8; 1];
                recv.read_exact(&mut kind).await.ok()?;
                if kind[0] != wire::KIND_FRAMES {
                    return None;
                }
                recv
            }
        };
        let hello: Hello = wire::read_as(&mut recv, wire::MAX_HELLO).await.ok()??;
        Some((recv, hello))
    })
    .await
    .ok()
    .flatten();
    let Some((mut recv, hello)) = opened else {
        peer.close(CLOSE_PROTOCOL, "the other side said nothing");
        return;
    };
    if hello.v != wire::VERSION {
        peer.close(CLOSE_PROTOCOL, "the other side runs another version of Argus");
        return;
    }
    {
        let mut state = shared.lock();
        if !state
            .peers
            .get(&peer.member)
            .is_some_and(|current| current.id == peer.id)
        {
            return;
        }
        state.not_known_by.remove(&peer.member);
        peer.port.store(u32::from(hello.port), SeqCst);
        peer.connected.store(true, SeqCst);
        shared.out.emit(Event::MemberConnected {
            member: peer.member,
            address: peer.dial_address(),
        });
    }
    loop {
        let body = match wire::read_frame(&mut recv, wire::MAX_FRAME).await {
            Ok(Some(body)) => body,
            Ok(None) => return peer.close(CLOSE_DONE, "closed by the other side"),
            Err(WireError::TooLarge { .. }) => return peer.close(CLOSE_TOO_LARGE, "a frame was over the limit"),
            Err(_) => return peer.close(CLOSE_PROTOCOL, "the connection was lost"),
        };
        let Ok(frame) = serde_json::from_slice::<Value>(&body) else {
            return peer.close(CLOSE_PROTOCOL, "a frame was not readable");
        };
        if !room_for_an_event(shared, &peer).await {
            return;
        }
        let _state = shared.lock();
        if !peer.connected.load(SeqCst) {
            return;
        }
        shared.out.emit(Event::Frame {
            from: peer.member,
            frame,
        });
    }
}

/// Waits while the layer above is behind with its reading, so this member's next frames
/// and streams wait in the network and not in memory. False when the connection ended.
async fn room_for_an_event(shared: &Shared, peer: &Peer) -> bool {
    while shared.out.backlog.load(SeqCst) >= EVENT_BACKLOG {
        if peer.conn.close_reason().is_some() {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    true
}

/// Byte streams the member opens: one kind byte, a header frame, then the stream is the
/// layer above's.
async fn accept_streams(ctx: Ctx, peer: Arc<Peer>) {
    while let Ok((mut send, mut recv)) = peer.conn.accept_bi().await {
        let (ctx, peer) = (ctx.clone(), peer.clone());
        tokio::spawn(async move {
            let header = tokio::time::timeout(FIRST_TIME, async {
                let mut kind = [0u8; 1];
                recv.read_exact(&mut kind).await.ok()?;
                if kind[0] != wire::KIND_STREAM {
                    return None;
                }
                wire::read_as::<_, Value>(&mut recv, wire::MAX_FRAME).await.ok()?
            })
            .await
            .ok()
            .flatten();
            let Some(header) = header else {
                let _ = send.reset(code(STREAM_CANCEL));
                let _ = recv.stop(code(STREAM_CANCEL));
                return;
            };
            if !room_for_an_event(&ctx.shared, &peer).await {
                return;
            }
            let stream = Stream::start(send, recv, ctx.shared.options.stall);
            let _state = ctx.shared.lock();
            if peer.connected.load(SeqCst) {
                ctx.shared.out.emit(Event::Stream {
                    from: peer.member,
                    header,
                    stream,
                });
            }
        });
    }
}

/// What a dial came to.
enum Dialled {
    /// The computer with the expected certificate answered.
    Here(Connection),
    /// An Argus is at this address, and it is another computer than the one that is meant.
    Stranger(SocketAddr),
    Nobody,
}

/// Dials the first of the addresses that answers with the expected certificate.
async fn dial(ctx: &Ctx, targets: &[SocketAddr], expected: Fingerprint) -> Dialled {
    let Ok(config) = client_config(&ctx.identity, expected, ctx.transport.clone()) else {
        return Dialled::Nobody;
    };
    let usable = targets.iter().filter(|target| {
        target.port() != 0
            && **target != ctx.bound
            && target.is_ipv4() == ctx.bound.is_ipv4()
            && ctx.shared.options.hears(target.ip())
    });
    // An address that was another computer's yesterday can be this one's own today.
    let mut dialled = match targets.contains(&ctx.bound) {
        true => Dialled::Stranger(ctx.bound),
        false => Dialled::Nobody,
    };
    for target in usable.take(DIAL_ADDRESSES) {
        let Ok(connecting) = ctx.endpoint.connect_with(config.clone(), *target, identity::CERT_NAME) else {
            continue;
        };
        match tokio::time::timeout(ctx.shared.options.dial_time, connecting).await {
            Ok(Ok(conn)) if peer_fingerprint(&conn) == Some(expected) => return Dialled::Here(conn),
            Ok(Ok(conn)) => conn.close(code(CLOSE_NOT_KNOWN), b""),
            Ok(Err(ConnectionError::TransportError(error))) if error.reason.contains(NOT_PINNED) => {
                dialled = Dialled::Stranger(*target);
            }
            _ => {}
        }
    }
    dialled
}

/// Dials every member that has no connection: at once when the allow list changes, and
/// again every `redial` while it stays away.
async fn dial_loop(ctx: Ctx, kick: Arc<Notify>) {
    let me = ctx.identity.fingerprint();
    let mut not_before: HashMap<Fingerprint, Instant> = HashMap::new();
    loop {
        let now = Instant::now();
        let due: Vec<Member> = {
            let mut state = ctx.shared.lock();
            let mut all: BTreeMap<Fingerprint, Member> = BTreeMap::new();
            for member in state.workspaces.values().flatten() {
                all.entry(member.fingerprint)
                    .and_modify(|known| {
                        for address in &member.addresses {
                            if !known.addresses.contains(address) {
                                known.addresses.push(*address);
                            }
                        }
                    })
                    .or_insert_with(|| member.clone());
            }
            not_before.retain(|member, _| all.contains_key(member));
            let due: Vec<Member> = all
                .into_values()
                .filter(|member| {
                    member.fingerprint != me
                        && !member.addresses.is_empty()
                        && !state.peers.contains_key(&member.fingerprint)
                        && !state.dialing.contains(&member.fingerprint)
                        && not_before.get(&member.fingerprint).is_none_or(|at| *at <= now)
                })
                .collect();
            for member in &due {
                state.dialing.insert(member.fingerprint);
            }
            due
        };
        for member in due {
            not_before.insert(member.fingerprint, now + ctx.shared.options.redial);
            let guard = DialGuard {
                shared: ctx.shared.clone(),
                member: member.fingerprint,
            };
            let ctx = ctx.clone();
            tokio::spawn(async move {
                let dialled = dial(&ctx, &member.addresses, member.fingerprint).await;
                {
                    let mut state = ctx.shared.lock();
                    state.strangers.retain(|at| !member.addresses.contains(at));
                    if let Dialled::Stranger(at) = dialled {
                        state.strangers.insert(at);
                    }
                }
                if let Dialled::Here(conn) = dialled {
                    member_connection(ctx, conn, member.fingerprint, true, None, Some(guard)).await;
                }
            });
        }
        let tick = Duration::from_millis(250).min(ctx.shared.options.redial);
        if tokio::time::timeout(tick, kick.notified()).await.is_ok() {
            not_before.clear();
        }
    }
}

/// The joiner's side of pairing: look for the host, ask it, then keep asking until the admin
/// decided.
async fn join_host(ctx: Ctx, id: String) {
    let shared = &ctx.shared;
    let entry = {
        let state = shared.lock();
        let entry = state.joins.iter().find(|entry| entry.status.id == id);
        entry.map(|entry| {
            let typed = (entry.code.clone(), entry.name.clone());
            (entry.status.link.clone(), typed, entry.over.clone())
        })
    };
    let Some((link, (code_typed, name), over)) = entry else {
        return;
    };
    let fail = |why: &str| shared.set_join(&id, JoinState::Failed { why: why.to_string() });
    let heard = link.addresses.iter().filter(|ip| shared.options.hears(**ip));
    let targets: Vec<SocketAddr> = heard.map(|ip| SocketAddr::new(*ip, link.port)).collect();
    let Some(first) = targets.first().copied() else {
        return fail("This link points outside your network. Both computers must be on one Wi-Fi, LAN or VPN.");
    };
    let invite = link.invite_id.hex();
    // Without its code the join was heard already, and only the link was bound again since.
    let mut waiting = code_typed.is_empty();
    let mut ask = match waiting {
        true => GuestAsk::Ask { invite: invite.clone() },
        false => GuestAsk::Join {
            invite: invite.clone(),
            code: code_typed,
            name,
            port: ctx.bound.port(),
        },
    };
    let began = Instant::now();
    let (mut silences, mut word) = (0u32, Word::default());
    while shared.lock().waiting_join(&id).is_some() {
        let Either::B(dialled) = race(over.notified(), dial(&ctx, &targets, link.fingerprint)).await else {
            return;
        };
        let mut missed = (first, None);
        let answer = match dialled {
            Dialled::Here(conn) if shared.reached(&id) => {
                word = Word::default();
                Some(ask_host(&conn, &ask).await)
            }
            // Stopped, or pasted again, a moment ago. The code that was typed here may be a
            // wrong one that the person has put right since: it is not sent any more.
            Dialled::Here(conn) => return conn.close(code(CLOSE_DONE), b""),
            Dialled::Stranger(at) => {
                missed = (at, Some(Found::Stranger));
                None
            }
            Dialled::Nobody => None,
        };
        match answer {
            Some(Some(GuestAnswer::Waiting)) => {
                silences = 0;
                if !waiting {
                    waiting = true;
                    // The code did its work. From now on only the invite id is sent.
                    ask = GuestAsk::Ask { invite: invite.clone() };
                    let mut state = shared.lock();
                    if let Some(entry) = state.joins.iter_mut().find(|entry| entry.status.id == id) {
                        entry.code.clear();
                        shared.out.emit(Event::JoinResult {
                            id: id.clone(),
                            state: JoinState::Waiting,
                        });
                    }
                }
            }
            Some(Some(GuestAnswer::Joined { data })) => return shared.set_join(&id, JoinState::Joined { data }),
            Some(Some(GuestAnswer::Refused)) => return shared.set_join(&id, JoinState::Refused),
            Some(Some(GuestAnswer::WrongCode { left })) => {
                // The tries are counted for everybody who has the link: a high number says
                // nothing to the one who typed.
                return fail(&match left {
                    0 => "The code is wrong, and this invite is now void. Ask for another invite.".to_string(),
                    1 => "The code is wrong. One more try is left.".to_string(),
                    2..=4 => format!("The code is wrong. {left} more tries are left."),
                    _ => "The code is wrong. Look at it again and try once more.".to_string(),
                });
            }
            // The host may be busy for a moment: a request that waits is given up only
            // after three visits in a row without an answer.
            Some(None) if waiting => {
                silences += 1;
                if silences >= 3 {
                    return fail("The host no longer has this request. Ask for another invite.");
                }
            }
            Some(None) => {
                return fail(
                    "The host did not accept this link. The invite may be used up, closed or too old. After several wrong tries the host also stays silent for a minute.",
                );
            }
            None => {
                let (at, found) = missed;
                if let Some((found, own)) = look_why(&ctx, at, found).await {
                    word.heard(found, &own, at, Who::Host);
                }
                shared.hint(&id, word.text());
                if !waiting && began.elapsed() >= shared.options.look_for {
                    let time = how_long(shared.options.look_for);
                    let why = format!("Nobody answered for {time}. {}", word.text().unwrap_or_default());
                    return fail(why.trim());
                }
            }
        }
        if waiting && began.elapsed() >= JOIN_WAIT {
            return fail("The admin did not answer in time. Ask for another invite.");
        }
        let pause = tokio::time::sleep(shared.options.join_poll);
        if let Either::A(()) = race(over.notified(), pause).await {
            return;
        }
    }
}

/// Why nobody answered at `at`: one look on a thread of its own, unless that was `found` out
/// already. With it comes the address of this computer it was seen from.
async fn look_why(ctx: &Ctx, at: SocketAddr, found: Option<Found>) -> Option<(Found, Address)> {
    let (tell, told) = oneshot::channel();
    let (options, own) = (ctx.shared.options.clone(), ctx.bound.ip());
    let thread = thread::Builder::new().name("argus-team-probe".to_string());
    let looked = thread.spawn(move || {
        let own = probe::own_address(own, &options.addresses());
        let _ = tell.send((found.unwrap_or_else(|| probe::look(own.ip, at)), own));
    });
    looked.ok()?;
    told.await.ok()
}

/// A time in words: whole minutes, or seconds when it is short.
fn how_long(time: Duration) -> String {
    match time.as_secs() {
        seconds if seconds >= 120 => format!("{} minutes", seconds / 60),
        seconds => format!("{seconds} seconds"),
    }
}

/// One question to the host on a connection of its own, and the one answer.
async fn ask_host(conn: &Connection, ask: &GuestAsk) -> Option<GuestAnswer> {
    let answer = tokio::time::timeout(pair::GUEST_TIME, async {
        let bytes = wire::encode_within(ask, wire::MAX_GUEST_FRAME).ok()?;
        let (mut send, mut recv) = conn.open_bi().await.ok()?;
        send.write_all(&[wire::KIND_GUEST]).await.ok()?;
        send.write_all(&bytes).await.ok()?;
        send.finish().ok()?;
        wire::read_as::<_, GuestAnswer>(&mut recv, wire::MAX_ANSWER)
            .await
            .ok()?
    })
    .await
    .ok()
    .flatten();
    conn.close(code(CLOSE_DONE), b"");
    answer
}

async fn open_stream(ctx: Ctx, to: Fingerprint, header: Vec<u8>, reply: std_mpsc::Sender<Result<Stream, LinkError>>) {
    let peer = ctx
        .shared
        .lock()
        .peers
        .get(&to)
        .filter(|p| p.connected.load(SeqCst))
        .cloned();
    let Some(peer) = peer else {
        let _ = reply.send(Err(LinkError::NotConnected));
        return;
    };
    let opened = tokio::time::timeout(FIRST_TIME, async {
        let (mut send, recv) = peer.conn.open_bi().await.ok()?;
        send.write_all(&[wire::KIND_STREAM]).await.ok()?;
        send.write_all(&header).await.ok()?;
        Some((send, recv))
    })
    .await;
    let _ = reply.send(match opened {
        Ok(Some((send, recv))) => Ok(Stream::start(send, recv, ctx.shared.options.stall)),
        Ok(None) => Err(LinkError::NotConnected),
        Err(_) => Err(LinkError::Busy),
    });
}

// ---------------------------------------------------------------------------------------
// Byte streams
// ---------------------------------------------------------------------------------------

/// A two-way byte stream with one member, for what does not fit a frame (a git bundle).
///
/// Both halves block: use them on a plain thread, never inside an async runtime. Dropping
/// the writer without [`ByteWriter::finish`] tells the other side the data is not whole.
pub struct Stream {
    pub reader: ByteReader,
    pub writer: ByteWriter,
}

impl Stream {
    /// Must be called on the link thread: it starts the two tasks that move the bytes.
    fn start(send: SendStream, recv: RecvStream, stall: Duration) -> Stream {
        let control = Arc::new(Control {
            stall,
            stopped: AtomicBool::new(false),
            wake_in: Notify::new(),
            wake_out: Notify::new(),
            error: Mutex::new(None),
        });
        let (down, from_peer) = mpsc::channel(8);
        let (to_peer, up) = mpsc::channel(8);
        tokio::spawn(pump_in(recv, down, control.clone()));
        tokio::spawn(pump_out(send, up, control.clone()));
        Stream {
            reader: ByteReader {
                from_peer,
                chunk: Vec::new(),
                at: 0,
                ended: false,
                control: control.clone(),
            },
            writer: ByteWriter { to_peer, control },
        }
    }

    /// Ends both directions at once. The other side sees an error, not a clean end.
    pub fn close(self) {
        self.reader.control.stop();
    }
}

struct Control {
    /// How long the stream may stand still.
    stall: Duration,
    stopped: AtomicBool,
    wake_in: Notify,
    wake_out: Notify,
    error: Mutex<Option<String>>,
}

impl Control {
    fn stop(&self) {
        self.stopped.store(true, SeqCst);
        self.wake_in.notify_one();
        self.wake_out.notify_one();
    }

    fn fail(&self, text: &str) {
        lock(&self.error).get_or_insert_with(|| text.to_string());
    }

    fn broken(&self) -> io::Error {
        let text = lock(&self.error)
            .clone()
            .unwrap_or_else(|| "the stream is closed".to_string());
        io::Error::new(io::ErrorKind::BrokenPipe, text)
    }
}

enum Down {
    Chunk(Vec<u8>),
    End,
    Failed(String),
}

enum Up {
    Chunk(Vec<u8>),
    Finish(std_mpsc::Sender<Result<(), String>>),
}

/// The reading half of a [`Stream`]. Reads block until bytes arrive, the other side
/// finishes (a clean end), or the stream breaks (an error). A stream that stands still
/// for a minute breaks: for an answer that can take longer see [`ByteReader::read_answer`].
pub struct ByteReader {
    from_peer: mpsc::Receiver<Down>,
    chunk: Vec<u8>,
    at: usize,
    ended: bool,
    control: Arc<Control>,
}

impl io::Read for ByteReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        loop {
            // A stream that was closed gives nothing more, not even what had arrived.
            if self.control.stopped.load(SeqCst) {
                return Err(self.control.broken());
            }
            if self.at < self.chunk.len() {
                let n = out.len().min(self.chunk.len() - self.at);
                out[..n].copy_from_slice(&self.chunk[self.at..self.at + n]);
                self.at += n;
                return Ok(n);
            }
            if self.ended {
                return Ok(0);
            }
            match self.from_peer.blocking_recv() {
                Some(Down::Chunk(chunk)) => {
                    self.chunk = chunk;
                    self.at = 0;
                }
                Some(Down::End) => self.ended = true,
                Some(Down::Failed(text)) => {
                    self.control.fail(&text);
                    self.control.stop();
                    return Err(self.control.broken());
                }
                None => {
                    self.control.fail("the link closed the stream");
                    return Err(self.control.broken());
                }
            }
        }
    }
}

impl ByteReader {
    /// Reads one frame (a 4-byte length and JSON, at most 256 KiB). `None` at a clean end
    /// before a frame. A frame over the limit closes the whole stream, both directions.
    pub fn read_frame(&mut self) -> io::Result<Option<Value>> {
        use io::Read as _;
        let mut head = [0u8; 4];
        let mut have = 0;
        while have < head.len() {
            match self.read(&mut head[have..])? {
                0 if have == 0 => return Ok(None),
                0 => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, WireError::Cut)),
                n => have += n,
            }
        }
        let size = match wire::body_len(head, wire::MAX_FRAME) {
            Ok(size) => size,
            Err(error) => {
                self.control.fail("a frame was over the limit");
                self.control.stop();
                return Err(io::Error::new(io::ErrorKind::InvalidData, error));
            }
        };
        let mut body = vec![0u8; size];
        self.read_exact(&mut body)?;
        serde_json::from_slice(&body)
            .map(Some)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, WireError::NotJson))
    }

    /// Reads the answer of a side that may work on it for longer than a stream may stand
    /// still: the next frame that does not only say "wait" ([`ByteWriter::while_working`]).
    /// That side sends such frames only when this one said before that it knows them. After
    /// `limit` without the answer the stream is closed and the error is `TimedOut`.
    pub fn read_answer(&mut self, limit: Duration) -> io::Result<Option<Value>> {
        let started = Instant::now();
        loop {
            let frame = self.read_frame()?;
            if !frame.as_ref().is_some_and(says_wait) {
                return Ok(frame);
            }
            if started.elapsed() > limit {
                self.control.fail("the answer took too long");
                self.control.stop();
                return Err(io::Error::new(io::ErrorKind::TimedOut, self.control.broken()));
            }
        }
    }
}

/// Whether a frame is the one of [`ByteWriter::while_working`].
fn says_wait(frame: &Value) -> bool {
    frame.get("t").and_then(Value::as_str) == Some("wait")
}

/// The writing half of a [`Stream`]. Writes block while the other side is slow.
pub struct ByteWriter {
    to_peer: mpsc::Sender<Up>,
    control: Arc<Control>,
}

impl io::Write for ByteWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        if self.control.stopped.load(SeqCst) {
            return Err(self.control.broken());
        }
        let n = bytes.len().min(CHUNK);
        self.to_peer
            .blocking_send(Up::Chunk(bytes[..n].to_vec()))
            .map_err(|_| self.control.broken())?;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl ByteWriter {
    /// Writes one frame (at most 256 KiB).
    pub fn write_frame<T: Serialize>(&mut self, value: &T) -> io::Result<()> {
        use io::Write as _;
        let bytes = wire::encode(value).map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        self.write_all(&bytes)
    }

    /// Does `work` while the other side waits for what comes out of it. A reader gives up a
    /// stream that stands still for a minute, so with `tell` the other side gets a small
    /// frame, `{"t":"wait"}`, each time that much has passed, until the work is done. It
    /// must have said before that it knows these frames: it reads with
    /// [`ByteReader::read_answer`]. With `None` nothing is sent.
    ///
    /// The work is done on the calling thread, to its end, also when the other side is gone.
    pub fn while_working<T>(&mut self, tell: Option<Duration>, work: impl FnOnce() -> T) -> T {
        let Some(every) = tell else {
            return work();
        };
        thread::scope(|scope| {
            let (working, over) = std_mpsc::channel::<()>();
            let telling = move || {
                // The channel closes when the work is done, or when it panicked.
                while over.recv_timeout(every) == Err(std_mpsc::RecvTimeoutError::Timeout) {
                    if self.write_frame(&serde_json::json!({ "t": "wait" })).is_err() {
                        return;
                    }
                }
            };
            // Without a thread nothing is told, and the work is done all the same.
            let _ = thread::Builder::new()
                .name("argus-team-wait".to_string())
                .spawn_scoped(scope, telling);
            let done = work();
            drop(working);
            done
        })
    }

    /// Ends the stream cleanly and waits until the other side has everything.
    pub fn finish(self) -> io::Result<()> {
        let (reply, done) = std_mpsc::channel();
        self.to_peer
            .blocking_send(Up::Finish(reply))
            .map_err(|_| self.control.broken())?;
        match done.recv_timeout(self.control.stall + Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(text)) => {
                self.control.fail(&text);
                Err(self.control.broken())
            }
            Err(_) => Err(self.control.broken()),
        }
    }
}

async fn pump_in(mut recv: RecvStream, down: mpsc::Sender<Down>, control: Arc<Control>) {
    loop {
        if control.stopped.load(SeqCst) {
            let _ = recv.stop(code(STREAM_CANCEL));
            return;
        }
        let step = race(
            race(control.wake_in.notified(), down.closed()),
            tokio::time::timeout(control.stall, recv.read_chunk(CHUNK, true)),
        )
        .await;
        let (message, last) = match step {
            Either::A(_) => {
                let _ = recv.stop(code(STREAM_CANCEL));
                return;
            }
            Either::B(Ok(Ok(Some(chunk)))) => (Down::Chunk(chunk.bytes.to_vec()), false),
            Either::B(Ok(Ok(None))) => (Down::End, true),
            Either::B(Ok(Err(error))) => (
                Down::Failed(format!("the other side broke the stream off: {error}")),
                true,
            ),
            Either::B(Err(_)) => {
                let _ = recv.stop(code(STREAM_CANCEL));
                (Down::Failed("no data for a minute".to_string()), true)
            }
        };
        match race(control.wake_in.notified(), down.send(message)).await {
            Either::B(Ok(())) if !last => {}
            Either::B(Ok(())) => return,
            _ => {
                let _ = recv.stop(code(STREAM_CANCEL));
                return;
            }
        }
    }
}

async fn pump_out(mut send: SendStream, mut up: mpsc::Receiver<Up>, control: Arc<Control>) {
    loop {
        if control.stopped.load(SeqCst) {
            let _ = send.reset(code(STREAM_CANCEL));
            return;
        }
        let message = match race(control.wake_out.notified(), up.recv()).await {
            Either::B(Some(message)) => message,
            // Stopped, or the writer was dropped without `finish`: not a clean end.
            _ => {
                let _ = send.reset(code(STREAM_CANCEL));
                return;
            }
        };
        match message {
            Up::Chunk(bytes) => {
                let wrote = race(
                    control.wake_out.notified(),
                    tokio::time::timeout(control.stall, send.write_all(&bytes)),
                )
                .await;
                match wrote {
                    Either::B(Ok(Ok(()))) => continue,
                    Either::A(()) => {}
                    Either::B(Ok(Err(_))) => control.fail("the other side closed the stream"),
                    Either::B(Err(_)) => control.fail("the other side took no data for a minute"),
                }
                control.stopped.store(true, SeqCst);
                let _ = send.reset(code(STREAM_CANCEL));
                return;
            }
            Up::Finish(reply) => {
                let done = match send.finish() {
                    Err(_) => Err("the stream is closed".to_string()),
                    Ok(()) => match tokio::time::timeout(control.stall, send.stopped()).await {
                        Ok(Ok(None)) => Ok(()),
                        Ok(Ok(Some(_))) => Err("the other side stopped reading".to_string()),
                        Ok(Err(_)) => Err("the connection was lost".to_string()),
                        Err(_) => Err("the other side took no data for a minute".to_string()),
                    },
                };
                let _ = reply.send(done);
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pair::InviteId;
    use serde_json::json;
    use std::io::{Read as _, Write as _};

    fn lab() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| std::env::set_var(net::LAB_ENV, "1"));
    }

    /// The product's rules with shorter waits, so a test takes a second and not a minute.
    fn fast() -> Options {
        lab();
        Options {
            redial: Duration::from_millis(300),
            join_poll: Duration::from_millis(100),
            dial_time: Duration::from_secs(2),
            ..Options::default()
        }
    }

    struct Node {
        link: Link,
        events: Events,
        me: Fingerprint,
        at: SocketAddr,
        _dir: tempfile::TempDir,
    }

    fn node_with(options: Options) -> Node {
        let dir = tempfile::tempdir().unwrap();
        let identity = Identity::load_or_make(dir.path()).unwrap();
        let me = identity.fingerprint();
        let (link, events) = Link::new(identity, options);
        let at = link.start("127.0.0.1:0".parse().unwrap()).unwrap();
        Node {
            link,
            events,
            me,
            at,
            _dir: dir,
        }
    }

    fn node() -> Node {
        node_with(fast())
    }

    impl Node {
        fn as_member(&self) -> Member {
            Member {
                fingerprint: self.me,
                addresses: vec![self.at],
            }
        }

        /// The first event `pick` takes, inside 5 seconds.
        fn wait<T>(&self, what: &str, mut pick: impl FnMut(Event) -> Option<T>) -> T {
            let end = Instant::now() + Duration::from_secs(5);
            loop {
                let left = end.saturating_duration_since(Instant::now());
                match self.events.recv_timeout(left) {
                    Some(event) => {
                        if let Some(value) = pick(event) {
                            return value;
                        }
                    }
                    None => panic!("{what}: not seen in 5 seconds"),
                }
            }
        }

        fn wait_connected(&self, member: Fingerprint) {
            self.wait("member connected", |event| {
                matches!(event, Event::MemberConnected { member: m, .. } if m == member).then_some(())
            });
        }

        fn wait_gone(&self, member: Fingerprint) -> &'static str {
            self.wait("member gone", |event| match event {
                Event::MemberGone { member: m, why } if m == member => Some(why),
                _ => None,
            })
        }

        fn wait_frame(&self, from: Fingerprint, frame: &Value) {
            self.wait("a frame", |event| {
                matches!(event, Event::Frame { from: f, frame: v } if f == from && v == *frame).then_some(())
            });
        }

        /// Watches for `time`: no event that `bad` names may come.
        fn quiet(&self, time: Duration, what: &str, bad: impl Fn(&Event) -> bool) {
            let end = Instant::now() + time;
            while let Some(event) = self.events.recv_timeout(end.saturating_duration_since(Instant::now())) {
                assert!(!bad(&event), "{what}: {event:?}");
            }
        }

        fn drain(&self) {
            while self.events.try_recv().is_some() {}
        }
    }

    fn until(what: &str, mut done: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < end, "{what}: not true after 5 seconds");
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Puts each on the other's allow list and waits until one connection stands.
    fn connect(a: &Node, b: &Node) {
        a.link.set_workspace("w_1", vec![b.as_member()]);
        b.link.set_workspace("w_1", vec![a.as_member()]);
        a.wait_connected(b.me);
        b.wait_connected(a.me);
        // Both may have dialled at the same moment; give the rule time to drop one.
        thread::sleep(Duration::from_millis(300));
        until("one connection on each side", || {
            let (pa, pb) = (a.link.status().peers, b.link.status().peers);
            pa.len() == 1 && pb.len() == 1 && pa[0].connected && pb[0].connected && pa[0].outgoing != pb[0].outgoing
        });
        a.drain();
        b.drain();
    }

    /// Sends until the frame arrives (a connection may be replaced under a first try).
    fn deliver(from: &Node, to: &Node, frame: Value) {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            let sent = from.link.send(&to.me, &frame).is_ok();
            let wait_end = Instant::now() + Duration::from_millis(300);
            if sent {
                while let Some(event) = to
                    .events
                    .recv_timeout(wait_end.saturating_duration_since(Instant::now()))
                {
                    if matches!(event, Event::Frame { from: f, frame: v } if f == from.me && v == frame) {
                        return;
                    }
                }
            }
            assert!(Instant::now() < end, "the frame did not arrive in 5 seconds");
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn other_code(code: &str) -> String {
        let first = if code.starts_with('0') { '1' } else { '0' };
        format!("{first}{}", &code[1..])
    }

    fn join_fails(node: &Node, link: &InviteLink, code: &str) -> String {
        node.link.join(link, code, "Bat").unwrap();
        node.wait("the join to fail", |event| match event {
            Event::JoinResult {
                state: JoinState::Failed { why },
                ..
            } => Some(why),
            _ => None,
        })
    }

    /// A program that speaks the protocol by hand, with a certificate nobody knows.
    struct Raw {
        runtime: tokio::runtime::Runtime,
        endpoint: Endpoint,
        identity: Identity,
    }

    impl Raw {
        fn new() -> Raw {
            lab();
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let endpoint = {
                let _inside = runtime.enter();
                Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap()
            };
            Raw {
                runtime,
                endpoint,
                identity: Identity::make().unwrap(),
            }
        }

        /// The handshake only, with the host's certificate pinned to `expected`.
        fn connect(&self, to: SocketAddr, expected: Fingerprint) -> Result<Connection, String> {
            let config = client_config(&self.identity, expected, transport(&Options::default()).unwrap()).unwrap();
            self.runtime.block_on(async {
                let connecting = self
                    .endpoint
                    .connect_with(config, to, identity::CERT_NAME)
                    .map_err(|error| error.to_string())?;
                match tokio::time::timeout(Duration::from_secs(1), connecting).await {
                    Ok(Ok(conn)) => Ok(conn),
                    Ok(Err(error)) => Err(error.to_string()),
                    Err(_) => Err("timed out".to_string()),
                }
            })
        }

        fn run<F: Future>(&self, future: F) -> F::Output {
            self.runtime.block_on(future)
        }

        /// How the host closed the connection, if it did inside 2 seconds.
        fn closed_with(&self, conn: &Connection) -> Option<u32> {
            match self.run(async { tokio::time::timeout(Duration::from_secs(2), conn.closed()).await }) {
                Ok(ConnectionError::ApplicationClosed(close)) => u32::try_from(close.error_code.into_inner()).ok(),
                _ => None,
            }
        }
    }

    #[test]
    fn the_link_can_be_shared_between_threads() {
        fn shared<T: Send + Sync>() {}
        fn moved<T: Send>() {}
        shared::<Link>();
        moved::<Events>();
        moved::<Event>();
        moved::<Stream>();
    }

    #[test]
    fn nothing_is_bound_while_off() {
        let (link, events) = Link::new(Identity::make().unwrap(), fast());
        let status = link.status();
        assert!(!status.listening);
        assert_eq!(status.bound, None);
        assert_eq!(status.error, None);
        let somebody = Identity::make().unwrap().fingerprint();
        assert_eq!(link.send(&somebody, &json!({})), Err(LinkError::Off));
        assert!(matches!(link.open_stream(&somebody, &json!({})), Err(LinkError::Off)));
        assert!(matches!(link.open_invite("w_1", "cart-demo"), Err(LinkError::Off)));

        // A port that is free: while the link is off, anybody can take it.
        let port = std::net::UdpSocket::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let at: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
        drop(std::net::UdpSocket::bind(at).unwrap());

        // On: the link holds exactly that address and port.
        assert_eq!(link.start(at), Ok(at));
        let status = link.status();
        assert!(status.listening);
        assert_eq!(status.bound, Some(at));
        assert!(std::net::UdpSocket::bind(at).is_err(), "the link holds the port");
        assert_eq!(link.start(at), Err(LinkError::Running));

        // Off again: the port is free the moment `stop` returns.
        link.stop();
        assert!(!link.status().listening);
        assert_eq!(link.status().bound, None);
        let other = std::net::UdpSocket::bind(at).unwrap();
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(1)),
            Some(Event::Stopped { error: None })
        ));

        // A port another program holds: `start` says so, and `status` keeps the text.
        let refused = link.start(at);
        assert!(
            matches!(&refused, Err(LinkError::Bind(text)) if text.contains(&port.to_string())),
            "{refused:?}"
        );
        assert!(!link.status().listening);
        assert!(link.status().error.is_some());
        assert!(events.try_recv().is_none(), "a start that failed is no stop");
        drop(other);
        assert_eq!(link.start(at), Ok(at));
        assert_eq!(link.status().error, None);
    }

    #[test]
    fn only_one_private_address_of_this_computer_can_be_bound() {
        let (link, _events) = Link::new(Identity::make().unwrap(), fast());
        for bad in [
            "0.0.0.0:8788",
            "[::]:8788",
            "8.8.8.8:8788",
            "127.0.0.1:80",
            "127.0.0.1:8787",
        ] {
            let refused = link.start(bad.parse().unwrap());
            assert!(matches!(refused, Err(LinkError::Address(_))), "{bad}: {refused:?}");
        }
        // A private address that no interface of this computer has.
        let refused = link.start("10.255.254.253:45000".parse().unwrap());
        assert!(matches!(refused, Err(LinkError::Bind(_))), "{refused:?}");
        assert!(!link.status().listening);

        // Outside lab mode loopback is not private, and port 0 is not a port.
        let (plain, _events) = Link::new(Identity::make().unwrap(), Options { lab: false, ..fast() });
        for bad in ["127.0.0.1:8788", "[::1]:8788", "10.1.2.3:0"] {
            let refused = plain.start(bad.parse().unwrap());
            assert!(matches!(refused, Err(LinkError::Address(_))), "{bad}: {refused:?}");
        }
        assert!(plain.addresses().iter().all(|address| !address.ip.is_loopback()));
    }

    #[test]
    fn two_computers_pair_through_an_invite_and_talk_both_ways() {
        let (host, guest) = (node(), node());
        let invite = host.link.open_invite("w_1", "cart-demo").unwrap();
        assert!(host.link.invite("w_1").is_some());
        assert_eq!(invite.code.len(), 6);

        // What the joiner reads from the pasted text.
        let link = InviteLink::parse(&invite.link).unwrap();
        assert_eq!(link.fingerprint, host.me);
        assert_eq!(link.addresses, vec![host.at.ip()]);
        assert_eq!(link.port, host.at.port());
        assert_eq!(
            (link.workspace_id.as_str(), link.workspace_name.as_str()),
            ("w_1", "cart-demo")
        );

        // The joiner types the code (in small letters) and a name.
        let join = guest.link.join(&link, &invite.code.to_lowercase(), "Bat").unwrap();
        let request = host.wait("the join request", |event| match event {
            Event::JoinRequest(request) => Some(request),
            _ => None,
        });
        assert_eq!(request.name, "Bat");
        assert_eq!(request.workspace_id, "w_1");
        assert_eq!(request.fingerprint, guest.me);
        assert_eq!(SocketAddr::new(request.address, request.port), guest.at);
        assert_eq!(host.link.join_requests(), vec![request.clone()]);
        assert!(host.link.invite("w_1").is_none(), "one use");

        // A right code admits nobody: the joiner waits, and the host has no member.
        guest.wait("the word that it waits", |event| {
            matches!(
                event,
                Event::JoinResult {
                    state: JoinState::Waiting,
                    ..
                }
            )
            .then_some(())
        });
        assert_eq!(guest.link.joins()[0].state, JoinState::Waiting);
        assert_eq!(guest.link.joins()[0].link, link);
        assert!(host.link.status().peers.is_empty());

        // The admin admits: first the allow list, then the answer.
        host.link.set_workspace(
            "w_1",
            vec![Member {
                fingerprint: request.fingerprint,
                addresses: vec![SocketAddr::new(request.address, request.port)],
            }],
        );
        let data = json!({"workspace": "w_1", "role": "viewer"});
        let decided = host
            .link
            .decide_join(&request.id, JoinDecision::Admit { data: data.clone() });
        assert_eq!(decided, Ok(request.clone()));
        assert!(host.link.join_requests().is_empty());

        // The joiner comes back and learns it.
        let handed = guest.wait("the word that it joined", |event| match event {
            Event::JoinResult {
                id,
                state: JoinState::Joined { data },
            } if id == join => Some(data),
            _ => None,
        });
        assert_eq!(handed, data);
        assert_eq!(guest.link.joins()[0].state.word(), "joined");

        // Its layer above puts the host on its allow list; then both are connected.
        guest.link.set_workspace(
            "w_1",
            vec![Member {
                fingerprint: link.fingerprint,
                addresses: link
                    .addresses
                    .iter()
                    .map(|ip| SocketAddr::new(*ip, link.port))
                    .collect(),
            }],
        );
        host.wait_connected(guest.me);
        guest.wait_connected(host.me);
        deliver(&host, &guest, json!({"t": "say", "text": "hello Bat"}));
        deliver(&guest, &host, json!({"t": "say", "text": "hello"}));
    }

    /// The state of one join of `node`, as long as it is on the list.
    fn join_of(node: &Node, id: &str) -> Option<JoinStatus> {
        node.link.joins().into_iter().find(|join| join.id == id)
    }

    /// Something between a guest and a host that lets nothing through until it is opened, like
    /// a firewall. A guest that asks there hears nothing.
    struct Wall {
        at: SocketAddr,
        open: Arc<AtomicBool>,
        over: Arc<AtomicBool>,
        threads: Vec<thread::JoinHandle<()>>,
    }

    impl Wall {
        fn before(host: &Node) -> Wall {
            let socket = || {
                let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
                socket.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
                Arc::new(socket)
            };
            let (outside, inside) = (socket(), socket());
            let (open, over) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
            let guest: Arc<Mutex<Option<SocketAddr>>> = Arc::default();
            let carry = |from: Arc<std::net::UdpSocket>, to: Arc<std::net::UdpSocket>, target: Option<SocketAddr>| {
                let (open, over, guest) = (open.clone(), over.clone(), guest.clone());
                thread::spawn(move || {
                    let mut packet = [0u8; 2048];
                    while !over.load(SeqCst) {
                        let Ok((size, sender)) = from.recv_from(&mut packet) else {
                            continue;
                        };
                        if target.is_some() {
                            *lock(&guest) = Some(sender);
                        }
                        let target = target.or(*lock(&guest));
                        if let Some(target) = target.filter(|_| open.load(SeqCst)) {
                            let _ = to.send_to(&packet[..size], target);
                        }
                    }
                })
            };
            let threads = vec![
                carry(outside.clone(), inside.clone(), Some(host.at)),
                carry(inside, outside.clone(), None),
            ];
            Wall {
                at: outside.local_addr().unwrap(),
                open,
                over,
                threads,
            }
        }

        /// The link of `invite`, with the way through this wall.
        fn link(&self, invite: &Invite) -> InviteLink {
            InviteLink {
                port: self.at.port(),
                ..InviteLink::parse(&invite.link).unwrap()
            }
        }
    }

    impl Drop for Wall {
        fn drop(&mut self) {
            self.over.store(true, SeqCst);
            for thread in self.threads.drain(..) {
                let _ = thread.join();
            }
        }
    }

    /// A guest that is told soon that nobody answers.
    fn impatient() -> Options {
        Options {
            dial_time: Duration::from_millis(300),
            ..fast()
        }
    }

    #[test]
    fn a_join_says_whether_the_host_was_reached() {
        let (host, guest) = (node(), node_with(impatient()));
        let invite = host.link.open_invite("w_1", "cart-demo").unwrap();
        let link = InviteLink::parse(&invite.link).unwrap();

        // A port where nobody answers, in the link of another workspace.
        let silent = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let nowhere = InviteLink {
            workspace_id: "w_2".to_string(),
            port: silent.local_addr().unwrap().port(),
            ..link.clone()
        };
        let lost = guest.link.join(&nowhere, &invite.code, "Bat").unwrap();
        let first = join_of(&guest, &lost).unwrap();
        assert_eq!((first.reached, first.hint), (false, None), "nothing is known yet");

        let id = guest.link.join(&link, &invite.code, "Bat").unwrap();
        until("the host has the request", || !host.link.join_requests().is_empty());
        until("the host was reached", || join_of(&guest, &id).unwrap().reached);
        let asked = join_of(&guest, &id).unwrap();
        assert_eq!(
            (asked.state, asked.hint),
            (JoinState::Waiting, None),
            "its admin is waited for"
        );
        assert!(!join_of(&guest, &lost).unwrap().reached, "each join has its own");
    }

    #[test]
    fn a_join_looks_for_its_host_until_the_way_is_open_and_says_why_nobody_answers() {
        let (host, guest) = (node(), node_with(impatient()));
        let invite = host.link.open_invite("w_1", "cart-demo").unwrap();
        let wall = Wall::before(&host);
        let id = guest.link.join(&wall.link(&invite), &invite.code, "Bat").unwrap();
        until("it says why", || join_of(&guest, &id).unwrap().hint.is_some());
        let hint = join_of(&guest, &id).unwrap().hint.unwrap();
        assert!(
            hint.starts_with("127.0.0.1 does not answer. Is Argus open there"),
            "{hint}"
        );
        // More tries than it took to give up before. The host heard none of them.
        thread::sleep(Duration::from_secs(4));
        let still = join_of(&guest, &id).unwrap();
        assert_eq!((still.state, still.reached), (JoinState::Waiting, false));
        assert_eq!(host.link.status().knocked, None);

        // Somebody lets Argus through there. Nothing is pasted again.
        wall.open.store(true, SeqCst);
        until("the host has the request", || !host.link.join_requests().is_empty());
        until("the reason is gone", || {
            let join = join_of(&guest, &id).unwrap();
            (join.reached, join.hint) == (true, None)
        });
        let knocked = host.link.status().knocked.unwrap();
        assert!(knocked.address.is_loopback() && knocked.at.elapsed().unwrap() < Duration::from_secs(60));
    }

    #[test]
    fn a_join_that_finds_nobody_ends_when_its_time_is_over() {
        let guest = node_with(Options {
            look_for: Duration::from_secs(2),
            ..impatient()
        });
        // A port nobody has: the system says so.
        let port = {
            let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
            socket.local_addr().unwrap().port()
        };
        let link = InviteLink {
            workspace_id: "w_1".to_string(),
            workspace_name: "cart-demo".to_string(),
            addresses: vec!["127.0.0.1".parse().unwrap()],
            port,
            fingerprint: Identity::make().unwrap().fingerprint(),
            invite_id: InviteId::fresh(),
        };
        let closed = format!(
            "127.0.0.1 is there, but Argus does not listen on port {port}. Turn the team link on there: Settings, \
             Team link."
        );
        let began = Instant::now();
        let id = guest.link.join(&link, "ABC123", "Bat").unwrap();
        until("it says why", || {
            join_of(&guest, &id).unwrap().hint.as_deref() == Some(closed.as_str())
        });
        until("it ends", || join_of(&guest, &id).unwrap().state != JoinState::Waiting);
        assert!(began.elapsed() >= Duration::from_secs(2));
        let end = join_of(&guest, &id).unwrap();
        let why = format!("Nobody answered for 2 seconds. {closed}");
        assert_eq!(
            (end.state, end.reached, end.hint),
            (JoinState::Failed { why }, false, None)
        );
        assert_eq!(how_long(Duration::from_secs(600)), "10 minutes");
    }

    #[test]
    fn a_join_that_is_stopped_asks_nobody_any_more() {
        let (host, guest) = (node(), node_with(impatient()));
        let invite = host.link.open_invite("w_1", "cart-demo").unwrap();
        let wall = Wall::before(&host);
        let id = guest.link.join(&wall.link(&invite), &invite.code, "Bat").unwrap();
        until("it says why", || join_of(&guest, &id).unwrap().hint.is_some());
        assert!(guest.link.forget_join(&id));
        assert!(guest.link.joins().is_empty() && !guest.link.forget_join(&id));
        wall.open.store(true, SeqCst);
        host.quiet(Duration::from_millis(1_200), "the host must hear nothing", |_| true);
        assert_eq!((host.link.status().knocked, host.link.join_requests().len()), (None, 0));
        guest.quiet(Duration::from_millis(10), "no word about it", |event| {
            matches!(event, Event::JoinResult { .. })
        });
    }

    #[test]
    fn a_link_that_is_pasted_again_takes_the_place_of_the_first() {
        let (host, guest) = (node(), node_with(impatient()));
        let invite = host.link.open_invite("w_1", "cart-demo").unwrap();
        let wall = Wall::before(&host);
        let link = wall.link(&invite);
        let other = InviteLink {
            workspace_id: "w_2".to_string(),
            ..link.clone()
        };
        let beside = guest.link.join(&other, &invite.code, "Bat").unwrap();
        // The first time with a mistake in the code.
        let wrong = guest.link.join(&link, &other_code(&invite.code), "Bat").unwrap();
        until("it says why", || join_of(&guest, &wrong).unwrap().hint.is_some());
        let right = guest.link.join(&link, &invite.code, "Bat").unwrap();
        let ids = |node: &Node| {
            node.link
                .joins()
                .into_iter()
                .map(|join| join.id)
                .collect::<Vec<String>>()
        };
        assert_eq!(
            ids(&guest),
            [beside.clone(), right.clone()],
            "one for each host and workspace"
        );
        assert!(guest.link.forget_join(&beside));

        // The host never sees the code that was put right.
        wall.open.store(true, SeqCst);
        until("the host has the request", || !host.link.join_requests().is_empty());
        until("the guest knows", || join_of(&guest, &right).unwrap().reached);
        guest.quiet(Duration::from_millis(300), "nobody typed a wrong code", |event| {
            matches!(
                event,
                Event::JoinResult {
                    state: JoinState::Failed { .. },
                    ..
                }
            )
        });
        assert_eq!(host.link.join_requests().len(), 1);

        // One that was let in is no try any more: the workspace is on its way.
        let request = host.link.join_requests().remove(0);
        let admit = JoinDecision::Admit { data: json!({}) };
        host.link.decide_join(&request.id, admit).unwrap();
        until("it was let in", || {
            join_of(&guest, &right).unwrap().state.word() == "joined"
        });
        assert!(!guest.link.forget_join(&right));
        let once_more = guest.link.join(&link, &invite.code, "Bat").unwrap();
        assert_eq!(ids(&guest), [right, once_more]);
    }

    #[test]
    fn a_join_goes_on_when_the_link_is_bound_somewhere_else() {
        let (host, guest) = (node(), node_with(impatient()));
        let invite = host.link.open_invite("w_1", "cart-demo").unwrap();
        let wall = Wall::before(&host);
        let id = guest.link.join(&wall.link(&invite), &invite.code, "Bat").unwrap();
        until("it says why", || join_of(&guest, &id).unwrap().hint.is_some());

        // The person was told to choose another address, and did.
        let other = guest.link.rebind("127.0.0.1:0".parse().unwrap()).unwrap();
        assert_ne!(other, guest.at);
        let moved = join_of(&guest, &id).unwrap();
        assert_eq!((moved.state, moved.hint), (JoinState::Waiting, None));
        wall.open.store(true, SeqCst);
        until("the host has the request", || !host.link.join_requests().is_empty());
        assert_eq!(host.link.join_requests()[0].port, other.port());

        // Once more while the admin is waited for: the code is not needed any more.
        until("the host was reached", || join_of(&guest, &id).unwrap().reached);
        guest.link.rebind("127.0.0.1:0".parse().unwrap()).unwrap();
        thread::sleep(Duration::from_millis(500));
        assert_eq!(host.link.join_requests().len(), 1);
        let request = host.link.join_requests().remove(0);
        let admit = JoinDecision::Admit { data: json!({}) };
        host.link.decide_join(&request.id, admit).unwrap();
        until("it was let in", || {
            join_of(&guest, &id).unwrap().state.word() == "joined"
        });

        // Where nothing can be bound the link is off, and what waited hears of it.
        let link = InviteLink {
            workspace_id: "w_2".to_string(),
            ..wall.link(&invite)
        };
        let ends = guest.link.join(&link, "ABC123", "Bat").unwrap();
        let nowhere = guest.link.rebind("10.255.254.253:45000".parse().unwrap());
        assert!(matches!(nowhere, Err(LinkError::Bind(_))), "{nowhere:?}");
        let why = "The team link went off.".to_string();
        assert_eq!(join_of(&guest, &ends).unwrap().state, JoinState::Failed { why });
        assert!(!guest.link.status().listening && guest.link.status().error.is_some());
    }

    #[test]
    fn a_link_that_goes_off_ends_the_joins_that_wait() {
        let (host, guest) = (node(), node_with(impatient()));
        let invite = host.link.open_invite("w_1", "cart-demo").unwrap();
        let wall = Wall::before(&host);
        let id = guest.link.join(&wall.link(&invite), &invite.code, "Bat").unwrap();
        until("it says why", || join_of(&guest, &id).unwrap().hint.is_some());
        let began = Instant::now();
        guest.link.stop();
        assert!(began.elapsed() < Duration::from_secs(2), "nothing is waited for");
        let end = join_of(&guest, &id).unwrap();
        let why = "The team link went off.".to_string();
        assert_eq!((end.state, end.hint), (JoinState::Failed { why }, None));
        // On again: what ended does not begin by itself.
        guest.link.start(guest.at).unwrap();
        wall.open.store(true, SeqCst);
        host.quiet(Duration::from_millis(1_000), "the host must hear nothing", |_| true);
    }

    #[test]
    fn another_argus_at_an_address_is_told_from_nobody() {
        let (host, guest) = (node(), node_with(impatient()));
        // The address belonged to the computer that made the link. Now another one has it.
        let gone = Identity::make().unwrap().fingerprint();
        let link = InviteLink {
            workspace_id: "w_1".to_string(),
            workspace_name: "cart-demo".to_string(),
            addresses: vec![host.at.ip()],
            port: host.at.port(),
            fingerprint: gone,
            invite_id: InviteId::fresh(),
        };
        let id = guest.link.join(&link, "ABC123", "Bat").unwrap();
        until("it says why", || join_of(&guest, &id).unwrap().hint.is_some());
        let join = join_of(&guest, &id).unwrap();
        let hint = join.hint.unwrap();
        assert!(
            hint.starts_with("Argus answers at 127.0.0.1, but that is not the computer"),
            "{hint}"
        );
        assert_eq!((join.state, join.reached), (JoinState::Waiting, false));
        assert_eq!(host.link.status().knocked, None, "it did not come in");

        // The same for a member that is looked for there.
        let at_host = |fingerprint: Fingerprint| Member {
            fingerprint,
            addresses: vec![host.at],
        };
        guest.link.set_workspace("w_1", vec![at_host(gone)]);
        until("another computer is there", || guest.link.is_stranger(&host.at));
        host.link.set_workspace("w_1", vec![guest.as_member()]);
        guest.link.set_workspace("w_1", vec![at_host(host.me)]);
        until("it is the member itself", || !guest.link.is_stranger(&host.at));
    }

    #[test]
    fn a_link_that_is_bound_somewhere_else_dials_everybody_at_once() {
        // Nobody would be dialled again inside the time of this test.
        let slow = || Options {
            redial: Duration::from_secs(300),
            ..fast()
        };
        let (a, b) = (node_with(slow()), node_with(slow()));
        connect(&a, &b);
        let before = a.link.status().since.unwrap();
        let at = a.link.rebind("127.0.0.1:0".parse().unwrap()).unwrap();
        assert_eq!((a.link.status().bound, a.link.status().error), (Some(at), None));
        assert!(a.link.status().since.unwrap() > before);
        b.wait_gone(a.me);
        a.wait_connected(b.me);
        b.wait_connected(a.me);
        assert_eq!(b.link.status().peers[0].address, at, "the new address is known there");
        // A member is not one of those who knock.
        assert_eq!((a.link.status().knocked, b.link.status().knocked), (None, None));
        a.link.stop();
        assert_eq!(a.link.status().since, None);
    }

    #[test]
    fn a_computer_that_does_not_know_a_member_says_so_and_does_not_lock_it_out() {
        let (host, guest) = (node(), node());
        // The guest was a member once. The host has nobody on its lists.
        guest.link.set_workspace("w_1", vec![host.as_member()]);
        let heard = |count: usize| {
            for _ in 0..count {
                until("the word of the host", || guest.link.take_not_known() == [host.me]);
            }
        };
        heard(1);

        // The same while strangers are heard. More of these dials than an address may fail,
        // and the invite still lets the guest ask.
        let invite = host.link.open_invite("w_1", "cart-demo").unwrap();
        heard(pair::ADDRESS_FAILURES + 1);
        let link = InviteLink::parse(&invite.link).unwrap();
        guest.link.join(&link, &invite.code, "Bat").unwrap();
        until("the host has the request", || !host.link.join_requests().is_empty());
        assert_eq!(host.link.join_requests()[0].fingerprint, guest.me);

        // Once it is on the list the two connect, and the word is over.
        host.link.set_workspace("w_1", vec![guest.as_member()]);
        guest.wait_connected(host.me);
        assert_eq!(guest.link.take_not_known(), []);
    }

    #[test]
    fn a_refusal_reaches_the_joiner() {
        let (host, guest) = (node(), node());
        let invite = host.link.open_invite("w_1", "cart-demo").unwrap();
        let link = InviteLink::parse(&invite.link).unwrap();
        let join = guest.link.join(&link, &invite.code, "Tomo").unwrap();
        let request = host.wait("the join request", |event| match event {
            Event::JoinRequest(request) => Some(request),
            _ => None,
        });
        host.link.decide_join(&request.id, JoinDecision::Refuse).unwrap();
        guest.wait("the refusal", |event| {
            matches!(
                event,
                Event::JoinResult {
                    state: JoinState::Refused,
                    ..
                }
            )
            .then_some(())
        });
        assert_eq!(guest.link.joins()[0].state, JoinState::Refused);
        assert_eq!(
            host.link.decide_join(&request.id, JoinDecision::Refuse),
            Err(LinkError::Unknown)
        );
        assert!(host.link.status().peers.is_empty());
        assert!(guest.link.forget_join(&join));
        assert!(guest.link.joins().is_empty());

        // What the person typed is checked before anything is sent.
        assert!(matches!(
            guest.link.join(&link, "12345", "Tomo"),
            Err(LinkError::Refused(_))
        ));
        assert!(matches!(
            guest.link.join(&link, "ABC123", " \n "),
            Err(LinkError::Refused(_))
        ));
        let outside = InviteLink {
            addresses: vec!["8.8.8.8".parse().unwrap()],
            ..link.clone()
        };
        assert!(matches!(
            guest.link.join(&outside, "ABC123", "Tomo"),
            Err(LinkError::Refused(_))
        ));
        let own = InviteLink {
            fingerprint: guest.me,
            ..link
        };
        assert!(matches!(
            guest.link.join(&own, "ABC123", "Tomo"),
            Err(LinkError::Refused(_))
        ));
    }

    #[test]
    fn a_member_can_join_one_more_workspace_of_the_same_host() {
        let (host, member) = (node(), node());
        connect(&host, &member);
        let invite = host.link.open_invite("w_2", "cart-demo two").unwrap();
        let link = InviteLink::parse(&invite.link).unwrap();
        member.link.join(&link, &invite.code, "Saraa").unwrap();
        let request = host.wait("the join request", |event| match event {
            Event::JoinRequest(request) => Some(request),
            _ => None,
        });
        assert_eq!((request.workspace_id.as_str(), request.fingerprint), ("w_2", member.me));
        host.link
            .decide_join(
                &request.id,
                JoinDecision::Admit {
                    data: json!({"role": "participant"}),
                },
            )
            .unwrap();
        member.wait("the word that it joined", |event| {
            matches!(
                event,
                Event::JoinResult {
                    state: JoinState::Joined { .. },
                    ..
                }
            )
            .then_some(())
        });
        // The connection it had is the connection it has.
        let peers = host.link.status().peers;
        assert_eq!(peers.len(), 1);
        assert!(peers[0].connected);
        deliver(&host, &member, json!({"n": 1}));
    }

    #[test]
    fn a_wrong_fingerprint_is_refused() {
        let (a, b) = (node(), node());
        let wrong = Identity::make().unwrap().fingerprint();

        // By hand: the same dial ends inside the handshake with the wrong fingerprint.
        let raw = Raw::new();
        assert!(raw.connect(a.at, wrong).is_err());
        assert!(raw.connect(a.at, a.me).is_ok());

        // In the product: b was told that another certificate lives at a's address.
        b.link.set_workspace(
            "w_1",
            vec![Member {
                fingerprint: wrong,
                addresses: vec![a.at],
            }],
        );
        b.quiet(Duration::from_millis(900), "b must not connect", |event| {
            matches!(event, Event::MemberConnected { .. })
        });
        assert!(b.link.status().peers.is_empty());
        assert!(a.link.status().peers.is_empty());
        assert_eq!(b.link.send(&wrong, &json!({})), Err(LinkError::NotConnected));
        a.quiet(Duration::from_millis(50), "a must hear nothing", |_| true);
    }

    #[test]
    fn a_stranger_with_no_invite_gets_nothing() {
        let host = node();
        let raw = Raw::new();

        // The handshake ends (the host cannot know the certificate before it), then the
        // host closes without having sent or read a frame.
        let conn = raw.connect(host.at, host.me).unwrap();
        assert_eq!(raw.closed_with(&conn), Some(CLOSE_NOT_KNOWN));

        // Acting like a member: its hello is not answered.
        let conn = raw.connect(host.at, host.me).unwrap();
        let answered = raw.run(async {
            let hello = wire::encode(&Hello {
                v: wire::VERSION,
                port: 9,
            })
            .unwrap();
            let mut send = conn.open_uni().await.ok()?;
            send.write_all(&[wire::KIND_FRAMES]).await.ok()?;
            send.write_all(&hello).await.ok()?;
            let mut recv = tokio::time::timeout(Duration::from_secs(1), conn.accept_uni())
                .await
                .ok()?
                .ok()?;
            let mut byte = [0u8; 1];
            recv.read_exact(&mut byte).await.ok()?;
            Some(byte[0])
        });
        assert_eq!(answered, None);

        // Acting like a joiner with an invite id nobody gave out: no answer.
        let conn = raw.connect(host.at, host.me).unwrap();
        let ask = GuestAsk::Join {
            invite: InviteId::fresh().hex(),
            code: "ABC123".to_string(),
            name: "Tomo".to_string(),
            port: 9,
        };
        assert_eq!(raw.run(ask_host(&conn, &ask)), None);

        // The same through the product: the join fails.
        let stranger = node();
        let link = InviteLink {
            workspace_id: "w_1".to_string(),
            workspace_name: "cart-demo".to_string(),
            addresses: vec![host.at.ip()],
            port: host.at.port(),
            fingerprint: host.me,
            invite_id: InviteId::fresh(),
        };
        let why = join_fails(&stranger, &link, "ABC123");
        assert!(why.contains("did not accept"), "{why}");

        // Nothing of all this reached the layer above, and nothing was counted as a guest.
        host.quiet(Duration::from_millis(200), "the host must hear nothing", |_| true);
        let status = host.link.status();
        assert_eq!((status.guests, status.peers.len()), (0, 0));
        assert!(host.link.join_requests().is_empty());
    }

    #[test]
    fn a_source_that_is_not_private_is_ignored_before_the_handshake() {
        let host = node_with(Options {
            deaf_to_loopback: true,
            ..fast()
        });
        let raw = Raw::new();
        let started = Instant::now();
        // No answer at all, not even a refusal: the dial runs into its own time limit.
        assert_eq!(raw.connect(host.at, host.me).unwrap_err(), "timed out");
        assert!(started.elapsed() >= Duration::from_secs(1));
        host.quiet(Duration::from_millis(50), "the host must hear nothing", |_| true);

        // The same dial to a host that hears loopback is answered at once.
        let hearing = node();
        let started = Instant::now();
        assert!(raw.connect(hearing.at, hearing.me).is_ok());
        assert!(started.elapsed() < Duration::from_millis(900));
    }

    #[test]
    fn guests_are_few_and_get_one_small_frame() {
        let host = node();
        let raw = Raw::new();
        host.link.open_invite("w_1", "cart-demo").unwrap();

        // Two guests from one address are heard; the third is closed at once.
        let first = raw.connect(host.at, host.me).unwrap();
        let second = raw.connect(host.at, host.me).unwrap();
        until("two guests", || host.link.status().guests == 2);
        let third = raw.connect(host.at, host.me).unwrap();
        assert_eq!(raw.closed_with(&third), Some(CLOSE_NOT_KNOWN));
        assert_eq!(host.link.status().guests, 2);
        assert!(first.close_reason().is_none() && second.close_reason().is_none());

        // A frame of 513 bytes: no answer, and the connection is over.
        let answer = raw.run(async {
            let (mut send, mut recv) = first.open_bi().await.ok()?;
            send.write_all(&[wire::KIND_GUEST]).await.ok()?;
            send.write_all(&513u32.to_be_bytes()).await.ok()?;
            send.write_all(&[b' '; 513]).await.ok()?;
            wire::read_frame(&mut recv, wire::MAX_ANSWER).await.ok()?
        });
        assert_eq!(answer, None);
        assert_eq!(raw.closed_with(&first), Some(CLOSE_PROTOCOL));

        // A stream of a kind that is not a guest's: the same.
        let answer = raw.run(async {
            let (mut send, mut recv) = second.open_bi().await.ok()?;
            send.write_all(&[wire::KIND_STREAM]).await.ok()?;
            send.write_all(&wire::encode(&json!({"t": "fetch"})).unwrap())
                .await
                .ok()?;
            wire::read_frame(&mut recv, wire::MAX_ANSWER).await.ok()?
        });
        assert_eq!(answer, None);
        assert_eq!(raw.closed_with(&second), Some(CLOSE_PROTOCOL));

        until("no guest", || host.link.status().guests == 0);
        host.quiet(Duration::from_millis(100), "the host must hear nothing", |_| true);
        assert!(host.link.invite("w_1").is_some(), "none of this used the invite up");
    }

    #[test]
    fn five_wrong_codes_lock_the_address_and_the_invite_stays_open() {
        let (host, guest) = (node(), node());
        let invite = host.link.open_invite("w_1", "cart-demo").unwrap();
        let link = InviteLink::parse(&invite.link).unwrap();
        let wrong = other_code(&invite.code);
        for _ in 0..pair::ADDRESS_FAILURES {
            let why = join_fails(&guest, &link, &wrong);
            assert!(why.contains("code is wrong"), "{why}");
        }
        assert!(host.link.invite("w_1").is_some(), "the invite stays for the others");

        // The address is locked: now even the right code gets no answer.
        let why = join_fails(&guest, &link, &invite.code);
        assert!(why.contains("did not accept"), "{why}");
        assert!(host.link.invite("w_1").is_some());

        // Nor does a fresh invite with its right code, and it is not used up by the try.
        let fresh = host.link.open_invite("w_1", "cart-demo").unwrap();
        let fresh_link = InviteLink::parse(&fresh.link).unwrap();
        let why = join_fails(&guest, &fresh_link, &fresh.code);
        assert!(why.contains("did not accept"), "{why}");
        assert!(host.link.invite("w_1").is_some());
        assert!(host.link.join_requests().is_empty());
        host.quiet(Duration::from_millis(100), "no request may reach the admin", |_| true);

        // A member at the locked address is not touched: members are never counted.
        connect(&host, &guest);
        deliver(&guest, &host, json!({"n": 1}));
    }

    /// Passes the packets on between `to` and whoever dials it, until it is cut.
    struct Cable {
        at: SocketAddr,
        is_cut: Arc<AtomicBool>,
    }

    impl Cable {
        fn to(to: SocketAddr) -> Cable {
            let socket = || {
                let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
                socket.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
                Arc::new(socket)
            };
            let (front, back) = (socket(), socket());
            let is_cut = Arc::new(AtomicBool::new(false));
            let dialler: Arc<Mutex<Option<SocketAddr>>> = Arc::default();
            let cable = Cable {
                at: front.local_addr().unwrap(),
                is_cut: is_cut.clone(),
            };
            for (from, out, inwards) in [(front.clone(), back.clone(), true), (back, front, false)] {
                let (is_cut, dialler) = (is_cut.clone(), dialler.clone());
                thread::spawn(move || {
                    let mut packet = [0u8; 65_536];
                    while !is_cut.load(SeqCst) {
                        let Ok((len, sender)) = from.recv_from(&mut packet) else {
                            continue;
                        };
                        if inwards {
                            *lock(&dialler) = Some(sender);
                        }
                        let target = if inwards { Some(to) } else { *lock(&dialler) };
                        if let Some(target) = target {
                            let _ = out.send_to(&packet[..len], target);
                        }
                    }
                });
            }
            cable
        }
    }

    #[test]
    fn a_member_that_was_killed_and_is_there_again_is_heard_at_once() {
        let options = || Options {
            both_dial: Duration::from_millis(300),
            ..fast()
        };
        // The connection of the lower fingerprint is the one that both sides would keep: here
        // the one that `a` has to the killed Argus.
        let mut nodes = [node_with(options()), node_with(options())];
        nodes.sort_by_key(|node| node.me);
        let [a, b] = nodes;
        let cable = Cable::to(b.at);
        let member = |of: &Node, addresses: Vec<SocketAddr>| Member {
            fingerprint: of.me,
            addresses,
        };
        a.link.set_workspace("w_1", vec![member(&b, vec![cable.at])]);
        b.link.set_workspace("w_1", vec![member(&a, Vec::new())]);
        a.wait_connected(b.me);
        b.wait_connected(a.me);
        assert!(a.link.status().peers[0].outgoing);
        thread::sleep(options().both_dial);

        // It says no goodbye. The same computer comes again, with the same identity.
        cable.is_cut.store(true, SeqCst);
        let (link, events) = Link::new(Identity::load_or_make(b._dir.path()).unwrap(), options());
        let at = link.start("127.0.0.1:0".parse().unwrap()).unwrap();
        let again = Node {
            link,
            events,
            me: b.me,
            at,
            _dir: tempfile::tempdir().unwrap(),
        };
        again.link.set_workspace("w_1", vec![a.as_member()]);
        again.wait_connected(a.me);
        deliver(&a, &again, json!({"written": "in the meantime"}));
        deliver(&again, &a, json!({"answer": 1}));
    }

    #[test]
    fn of_two_connections_to_one_member_both_sides_keep_the_same_one() {
        let low = Fingerprint::from_bytes([1; 32]);
        let high = Fingerprint::from_bytes([2; 32]);
        // The two connections: one dialled by `low`, one by `high`. Whatever order they
        // arrive in, both sides keep the one `low` dialled.
        assert!(
            keeps_old(low, high, true, false),
            "low has its own dial, high's arrives"
        );
        assert!(
            !keeps_old(low, high, false, true),
            "low has high's, its own dial is done"
        );
        assert!(
            keeps_old(high, low, false, true),
            "high has low's, its own dial is done"
        );
        assert!(
            !keeps_old(high, low, true, false),
            "high has its own dial, low's arrives"
        );
        // Twice from the same side: the later one.
        assert!(!keeps_old(low, high, true, true));
        assert!(!keeps_old(low, high, false, false));

        let (a, b) = (node(), node());
        connect(&a, &b);
        let (pa, pb) = (a.link.status().peers, b.link.status().peers);
        assert_eq!((pa.len(), pb.len()), (1, 1));
        assert_ne!(
            pa[0].outgoing, pb[0].outgoing,
            "the same connection, seen from its two ends"
        );
        assert_eq!((pa[0].member, pa[0].address), (b.me, b.at));
        assert_eq!((pb[0].member, pb[0].address), (a.me, a.at));
        deliver(&a, &b, json!({"from": "a"}));
        deliver(&b, &a, json!({"from": "b"}));
        // Frames keep their order.
        for n in 0..50 {
            a.link.send(&b.me, &json!({"n": n})).unwrap();
        }
        for n in 0..50 {
            b.wait_frame(a.me, &json!({"n": n}));
        }
    }

    #[test]
    fn a_removed_member_is_cut_off_at_once_and_cannot_come_back() {
        let (a, b) = (node(), node());
        connect(&a, &b);
        a.link.send(&b.me, &json!({"n": 1})).unwrap();
        b.wait_frame(a.me, &json!({"n": 1}));

        a.link.set_workspace("w_1", vec![]);
        // At once: true when the call has returned.
        assert!(a.link.status().peers.is_empty());
        assert_eq!(a.link.send(&b.me, &json!({})), Err(LinkError::NotConnected));
        assert!(matches!(
            a.link.open_stream(&b.me, &json!({})),
            Err(LinkError::NotConnected)
        ));
        let told = a.events.try_recv();
        assert!(
            matches!(told, Some(Event::MemberGone { member, why: "removed here" }) if member == b.me),
            "{told:?}"
        );
        assert_eq!(b.wait_gone(a.me), "removed by the other side");

        // b still has a on its list and dials again and again (every 300 ms in this test).
        // Each dial is closed unheard: b never counts as connected, a hears nothing.
        b.quiet(Duration::from_millis(1200), "b must not come back", |event| {
            matches!(event, Event::MemberConnected { .. } | Event::Frame { .. })
        });
        a.quiet(Duration::from_millis(50), "a must hear nothing", |_| true);
        assert!(a.link.status().peers.is_empty());
        assert!(b.link.status().peers.iter().all(|peer| !peer.connected));
        assert_eq!(b.link.send(&a.me, &json!({})), Err(LinkError::NotConnected));
    }

    #[test]
    fn a_frame_over_the_limit_closes_the_stream() {
        let (a, b) = (node(), node());
        connect(&a, &b);

        // The sender does not make such a frame.
        let big = json!({"text": "x".repeat(wire::MAX_FRAME)});
        assert_eq!(a.link.send(&b.me, &big), Err(LinkError::TooLarge));
        assert!(matches!(a.link.open_stream(&b.me, &big), Err(LinkError::TooLarge)));

        // A byte stream. Its header is fine; then comes the head of a frame of 300 KiB.
        let mut ours = a.link.open_stream(&b.me, &json!({"t": "bundle"})).unwrap();
        let mut theirs = b.wait("the stream", |event| match event {
            Event::Stream { from, header, stream } if from == a.me && header == json!({"t": "bundle"}) => Some(stream),
            _ => None,
        });
        ours.writer.write_all(&(300u32 * 1024).to_be_bytes()).unwrap();
        ours.writer.write_all(&[b'x'; 1000]).unwrap();
        let refused = theirs.reader.read_frame().unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::InvalidData);
        // The stream is closed, both directions, for both sides.
        assert!(theirs.reader.read(&mut [0u8; 8]).is_err());
        assert!(theirs.writer.write_all(b"more").is_err());
        until("the sender's writes fail", || {
            ours.writer.write_all(&[0u8; 4096]).is_err()
        });
        assert!(ours.reader.read(&mut [0u8; 8]).is_err());
        // Only the stream: the member's connection goes on.
        a.link.send(&b.me, &json!({"n": 2})).unwrap();
        b.wait_frame(a.me, &json!({"n": 2}));

        // On the member's stream of frames there is nothing to go on with after such a
        // frame: the connection is closed, and both sides know why.
        let mut raw = (300u32 * 1024).to_be_bytes().to_vec();
        raw.extend_from_slice(&[b'x'; 64]);
        a.link.send_raw(&b.me, raw).unwrap();
        assert_eq!(b.wait_gone(a.me), "a frame was over the limit");
        assert_eq!(a.wait_gone(b.me), "a frame was over the limit");
    }

    #[test]
    fn one_mebibyte_over_a_stream_arrives_whole() {
        let (a, b) = (node(), node());
        connect(&a, &b);
        let data: Vec<u8> = (0..1024 * 1024u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
            .collect();

        // b asks; a answers on the same stream with a frame and then the bytes.
        let mut asked = b
            .link
            .open_stream(&a.me, &json!({"t": "fetch", "shared": "s_1"}))
            .unwrap();
        let (header, served) = a.wait("the stream", |event| match event {
            Event::Stream { from, header, stream } if from == b.me => Some((header, stream)),
            _ => None,
        });
        assert_eq!(header, json!({"t": "fetch", "shared": "s_1"}));
        let payload = data.clone();
        let server = thread::spawn(move || -> io::Result<()> {
            let Stream {
                reader: _reader,
                mut writer,
            } = served;
            writer.write_frame(&json!({"ok": true, "size": payload.len()}))?;
            writer.write_all(&payload)?;
            writer.finish()
        });
        assert_eq!(
            asked.reader.read_frame().unwrap(),
            Some(json!({"ok": true, "size": 1024 * 1024}))
        );
        let mut got = Vec::new();
        asked.reader.read_to_end(&mut got).unwrap();
        assert_eq!(got.len(), data.len());
        assert!(got == data, "the bytes differ");
        server.join().unwrap().unwrap();
        assert_eq!(asked.reader.read_frame().unwrap(), None, "a clean end");

        // A writer that is dropped before `finish` is not a clean end: half a bundle must
        // never look like a whole one.
        let mut asked = b
            .link
            .open_stream(&a.me, &json!({"t": "fetch", "shared": "s_2"}))
            .unwrap();
        let served = a.wait("the stream", |event| match event {
            Event::Stream { stream, .. } => Some(stream),
            _ => None,
        });
        thread::spawn(move || {
            let mut served = served;
            served.writer.write_all(&[7u8; 5000]).unwrap();
        })
        .join()
        .unwrap();
        assert!(asked.reader.read_to_end(&mut Vec::new()).is_err());
    }

    #[test]
    fn an_answer_that_takes_longer_than_a_stream_may_stand_still_arrives() {
        let hasty = || {
            node_with(Options {
                stall: Duration::from_secs(1),
                ..fast()
            })
        };
        let (a, b) = (hasty(), hasty());
        connect(&a, &b);
        let every = Duration::from_millis(100);
        // b asks; a works on the answer for so long, and says so when it may.
        let ask = |tell: Option<Duration>, works: Duration| {
            let asked = b.link.open_stream(&a.me, &json!({"t": "long"})).unwrap();
            let mut served = a.wait("the stream", |event| match event {
                Event::Stream { stream, .. } => Some(stream),
                _ => None,
            });
            let server = thread::spawn(move || {
                let mut made = Vec::new();
                let answer = served.writer.while_working(tell, || {
                    thread::sleep(works);
                    // What it borrows is there again when the work is done.
                    made.push(7);
                    json!({"ok": true, "t": "answer"})
                });
                assert_eq!(made, [7]);
                served.writer.write_frame(&answer).and_then(|()| served.writer.finish())
            });
            (asked, server)
        };
        let answer = Some(json!({"ok": true, "t": "answer"}));
        let (long, enough) = (Duration::from_millis(2_200), Duration::from_secs(20));

        let (mut asked, server) = ask(Some(every), long);
        assert_eq!(asked.reader.read_answer(enough).unwrap(), answer);
        assert_eq!(asked.reader.read_answer(enough).unwrap(), None, "a clean end");
        server.join().unwrap().unwrap();

        // Without a word the stream is given up. A short answer needs none.
        let (mut asked, server) = ask(None, long);
        let why = asked.reader.read_answer(enough).unwrap_err();
        assert_eq!(why.kind(), io::ErrorKind::BrokenPipe);
        assert!(server.join().unwrap().is_err());
        let (mut asked, server) = ask(None, Duration::ZERO);
        assert_eq!(asked.reader.read_frame().unwrap(), answer);
        server.join().unwrap().unwrap();

        // A side that says "wait" for ever does not hold the asker for ever.
        let (mut asked, server) = ask(Some(every), long);
        let why = asked.reader.read_answer(Duration::from_millis(500)).unwrap_err();
        assert_eq!(why.kind(), io::ErrorKind::TimedOut);
        assert!(server.join().unwrap().is_err(), "the stream is closed for both");
    }

    #[test]
    fn turning_the_link_off_tells_both_sides() {
        let (a, b) = (node(), node());
        connect(&a, &b);
        a.link.stop();
        assert_eq!(a.wait_gone(b.me), "the link went off");
        a.wait("stopped", |event| {
            matches!(event, Event::Stopped { error: None }).then_some(())
        });
        assert_eq!(b.wait_gone(a.me), "the other side turned its link off");
        assert!(a.link.status().peers.is_empty());
        assert_eq!(a.link.send(&b.me, &json!({})), Err(LinkError::Off));

        // On again: b's next dial finds it.
        a.link.start(a.at).unwrap();
        a.wait_connected(b.me);
        b.wait_connected(a.me);
    }

    #[test]
    fn the_death_of_the_link_thread_shows_in_status() {
        let a = node();
        assert!(a.link.status().listening);
        a.link.kill_thread();
        let error = a.wait("the stop", |event| match event {
            Event::Stopped { error } => Some(error),
            _ => None,
        });
        assert!(error.is_some_and(|text| text.starts_with("The link thread stopped")));
        let status = a.link.status();
        assert!(!status.listening);
        assert_eq!(status.bound, None);
        assert!(status
            .error
            .is_some_and(|text| text.starts_with("The link thread stopped")));
        assert_eq!(a.link.send(&a.me, &json!({})), Err(LinkError::Off));

        // The port is free again, and a new start clears the error.
        assert_eq!(a.link.start(a.at), Ok(a.at));
        let status = a.link.status();
        assert!(status.listening && status.error.is_none());
    }

    #[test]
    fn a_new_identity_is_taken_only_while_off_and_forgets_everything() {
        let a = node();
        a.link.set_workspace(
            "w_1",
            vec![Member {
                fingerprint: Fingerprint::from_bytes([5; 32]),
                addresses: vec![],
            }],
        );
        let fresh = Identity::make().unwrap();
        assert_eq!(a.link.set_identity(fresh.clone()), Err(LinkError::Running));
        a.link.stop();
        assert_eq!(a.link.set_identity(fresh.clone()), Ok(()));
        assert_eq!(a.link.fingerprint(), fresh.fingerprint());
        assert_eq!(a.link.status().fingerprint, fresh.fingerprint());
        assert!(!a.link.shared.lock().allowed(&Fingerprint::from_bytes([5; 32])));
    }
}
