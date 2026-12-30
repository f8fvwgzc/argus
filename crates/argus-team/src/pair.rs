//! Pairing: how a computer that is no member yet gets in.
//!
//! The host opens an invite: a link text (the host's addresses, port and certificate
//! fingerprint, the workspace's id and name, and a 128-bit invite id) and, shown apart, a
//! 6-character code. The joiner pins the fingerprint from the link, so the code travels only
//! to the right computer and only inside the encrypted link. A right code does not admit
//! anybody: it makes a request that waits for the admin's click.
//!
//! An invite can be for several computers and stay open longer ([`Terms`]), and it can carry
//! the role its computers get. Then the click is made beforehand: the request names that
//! role, and the layer above decides it at once, in the way of the click.
//!
//! Everything here is kept in memory only. Nothing here does I/O; the clock is handed in.

use std::{
    collections::{HashMap, VecDeque},
    fmt,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    time::{Duration, Instant, SystemTime},
};

use subtle::ConstantTimeEq as _;

use crate::{
    identity::{hex, random, unhex, Fingerprint},
    wire::{GuestAnswer, GuestAsk},
};

/// What every link text starts with.
pub const PREFIX: &str = "argus-team:";
/// The characters of a code.
pub const CODE_CHARS: usize = 6;
/// How long an invite stays open unless its [`Terms`] say otherwise.
pub const INVITE_LIFE: Duration = Duration::from_secs(600);
/// This many wrong codes void an invite, from all computers together. One computer is
/// locked out long before ([`ADDRESS_FAILURES`]), so a team's typing errors do not end it.
pub const WRONG_CODES: u32 = 20;
/// This many failures from one address inside [`FAILURE_WINDOW`] lock the address.
pub const ADDRESS_FAILURES: usize = 5;
pub const FAILURE_WINDOW: Duration = Duration::from_secs(60);
/// How long a locked address gets no answer.
pub const LOCK_TIME: Duration = Duration::from_secs(60);
/// The most guests (connections with a certificate that is no member) at one time.
pub const MAX_GUESTS: usize = 8;
pub const MAX_GUESTS_PER_ADDRESS: usize = 2;
/// How long a guest has to send its one frame.
pub const GUEST_TIME: Duration = Duration::from_secs(10);
/// How long a request waits for the admin before it is dropped.
pub const REQUEST_LIFE: Duration = Duration::from_secs(3600);
/// How long a decided request stays, so the joiner can come back and learn the answer.
pub const DECIDED_LIFE: Duration = Duration::from_secs(3600);
/// The longest name of a person or a workspace, in characters.
pub const NAME_CHARS: usize = 60;

const MAX_REQUESTS: usize = 32;
const MAX_ADDRESSES: usize = 256;
const LINK_VERSION: u8 = 1;
const LINK_ADDRESSES: usize = 4;
const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const BASE32: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";

/// The 128-bit id of one invite. Whoever does not hold the link cannot guess it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct InviteId([u8; 16]);

impl InviteId {
    pub fn fresh() -> InviteId {
        InviteId(random())
    }

    pub fn hex(&self) -> String {
        hex(&self.0)
    }

    pub fn parse(text: &str) -> Option<InviteId> {
        let mut bytes = [0u8; 16];
        unhex(text, &mut bytes).then_some(InviteId(bytes))
    }

    fn same(&self, other: &InviteId) -> bool {
        bool::from(self.0.ct_eq(&other.0))
    }
}

impl fmt::Debug for InviteId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // An invite id is half of a secret: it is never printed.
        f.write_str("InviteId(..)")
    }
}

/// What a link text says.
#[derive(Clone, PartialEq, Eq)]
pub struct InviteLink {
    pub workspace_id: String,
    pub workspace_name: String,
    /// Where the host listens (1 to 4 addresses).
    pub addresses: Vec<IpAddr>,
    pub port: u16,
    /// The host's certificate fingerprint. The joiner talks to nobody else.
    pub fingerprint: Fingerprint,
    pub invite_id: InviteId,
}

impl fmt::Debug for InviteLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Ids only: the workspace's name and the invite id are not for a log.
        f.debug_struct("InviteLink")
            .field("workspace_id", &self.workspace_id)
            .field("host", &self.fingerprint)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkTextError {
    NotALink,
    Damaged,
    LaterVersion,
}

impl fmt::Display for LinkTextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            LinkTextError::NotALink => "This is not an Argus team link. It starts with argus-team:",
            LinkTextError::Damaged => "The link is damaged. Copy the whole link again.",
            LinkTextError::LaterVersion => {
                "This link was made by a later version of Argus. Update Argus on this computer."
            }
        })
    }
}

impl std::error::Error for LinkTextError {}

impl InviteLink {
    /// `argus-team:` and the base32 of the link's fields with a check sum at the end.
    pub fn to_text(&self) -> String {
        let mut bytes = vec![LINK_VERSION];
        bytes.extend_from_slice(self.fingerprint.as_bytes());
        bytes.extend_from_slice(&self.invite_id.0);
        bytes.extend_from_slice(&self.port.to_be_bytes());
        let addresses = &self.addresses[..self.addresses.len().min(LINK_ADDRESSES)];
        bytes.push(addresses.len() as u8);
        for address in addresses {
            match address {
                IpAddr::V4(v4) => {
                    bytes.push(4);
                    bytes.extend_from_slice(&v4.octets());
                }
                IpAddr::V6(v6) => {
                    bytes.push(6);
                    bytes.extend_from_slice(&v6.octets());
                }
            }
        }
        for text in [
            cut(&self.workspace_id, 64, 64),
            cut(&self.workspace_name, NAME_CHARS, 240),
        ] {
            bytes.push(text.len() as u8);
            bytes.extend_from_slice(text.as_bytes());
        }
        let sum = check_sum(&bytes);
        bytes.extend_from_slice(&sum);
        format!("{PREFIX}{}", base32(&bytes))
    }

    /// Reads a pasted link. Spaces and line breaks inside it do no harm; one wrong or
    /// missing character is found by the check sum.
    pub fn parse(text: &str) -> Result<InviteLink, LinkTextError> {
        let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        let body = match text.get(..PREFIX.len()) {
            Some(prefix) if prefix.eq_ignore_ascii_case(PREFIX) => &text[PREFIX.len()..],
            _ => return Err(LinkTextError::NotALink),
        };
        let bytes = unbase32(body).ok_or(LinkTextError::Damaged)?;
        if bytes.len() < 5 {
            return Err(LinkTextError::Damaged);
        }
        let (fields, sum) = bytes.split_at(bytes.len() - 4);
        if check_sum(fields) != sum {
            return Err(LinkTextError::Damaged);
        }
        if fields[0] != LINK_VERSION {
            return Err(LinkTextError::LaterVersion);
        }
        let mut rest = &fields[1..];
        let mut take = |n: usize| -> Result<&[u8], LinkTextError> {
            if rest.len() < n {
                return Err(LinkTextError::Damaged);
            }
            let (head, tail) = rest.split_at(n);
            rest = tail;
            Ok(head)
        };
        let fingerprint = Fingerprint::from_bytes(take(32)?.try_into().expect("32 bytes"));
        let invite_id = InviteId(take(16)?.try_into().expect("16 bytes"));
        let port = u16::from_be_bytes(take(2)?.try_into().expect("2 bytes"));
        let count = usize::from(take(1)?[0]);
        if count == 0 || count > LINK_ADDRESSES || port == 0 {
            return Err(LinkTextError::Damaged);
        }
        let mut addresses = Vec::with_capacity(count);
        for _ in 0..count {
            addresses.push(match take(1)?[0] {
                4 => {
                    let octets: [u8; 4] = take(4)?.try_into().expect("4 bytes");
                    IpAddr::V4(Ipv4Addr::from(octets))
                }
                6 => {
                    let octets: [u8; 16] = take(16)?.try_into().expect("16 bytes");
                    IpAddr::V6(Ipv6Addr::from(octets))
                }
                _ => return Err(LinkTextError::Damaged),
            });
        }
        let mut texts = Vec::with_capacity(2);
        for _ in 0..2 {
            let len = usize::from(take(1)?[0]);
            let text = std::str::from_utf8(take(len)?).map_err(|_| LinkTextError::Damaged)?;
            texts.push(text.to_string());
        }
        if !rest.is_empty() || texts[0].is_empty() {
            return Err(LinkTextError::Damaged);
        }
        let workspace_name = clean_name(&texts[1], NAME_CHARS);
        Ok(InviteLink {
            workspace_id: texts.swap_remove(0),
            workspace_name,
            addresses,
            port,
            fingerprint,
            invite_id,
        })
    }
}

/// The first `chars` characters of `text`, and never more than `bytes` bytes.
fn cut(text: &str, chars: usize, bytes: usize) -> &str {
    let mut end = 0;
    for (count, (at, c)) in text.char_indices().enumerate() {
        if count == chars || at + c.len_utf8() > bytes.min(255) {
            break;
        }
        end = at + c.len_utf8();
    }
    &text[..end]
}

fn check_sum(bytes: &[u8]) -> [u8; 4] {
    let digest = ring::digest::digest(&ring::digest::SHA256, bytes);
    digest.as_ref()[..4].try_into().expect("4 bytes")
}

fn base32(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 8 / 5 + 1);
    let (mut buffer, mut bits) = (0u32, 0u32);
    for byte in bytes {
        buffer = (buffer << 8) | u32::from(*byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(BASE32[((buffer >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(BASE32[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}

fn unbase32(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 5 / 8);
    let (mut buffer, mut bits) = (0u32, 0u32);
    for c in text.bytes() {
        let value = BASE32.iter().position(|b| *b == c.to_ascii_lowercase())? as u32;
        buffer = (buffer << 5) | value;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    // What is left over is padding: fewer than 5 bits, all zero.
    (bits < 5 && buffer & ((1 << bits) - 1) == 0).then_some(out)
}

/// A fresh code: 6 characters of Crockford base32 (no I, L, O or U), 30 random bits.
pub fn fresh_code() -> String {
    let bits = u32::from_be_bytes(random());
    (0..CODE_CHARS)
        .map(|i| CROCKFORD[((bits >> (5 * i)) & 31) as usize] as char)
        .collect()
}

/// A typed code as its 6 characters: capitals, no spaces or dashes, and the letters people
/// mix up read as the digits they stand for. `None` when it is not a code at all.
pub fn read_code(typed: &str) -> Option<[u8; CODE_CHARS]> {
    let mut code = [0u8; CODE_CHARS];
    let mut count = 0;
    for c in typed.chars() {
        let c = match c.to_ascii_uppercase() {
            ' ' | '-' => continue,
            'O' => '0',
            'I' | 'L' => '1',
            other => other,
        };
        if count == CODE_CHARS || !c.is_ascii() || !CROCKFORD.contains(&(c as u8)) {
            return None;
        }
        code[count] = c as u8;
        count += 1;
    }
    (count == CODE_CHARS).then_some(code)
}

/// A name as it is kept and shown: one line, no control characters and no characters that
/// turn the reading direction, at most `chars` characters.
pub fn clean_name(name: &str, chars: usize) -> String {
    let mut out = String::new();
    let mut gap = false;
    for c in name.chars() {
        if c.is_whitespace() || c.is_control() {
            gap = !out.is_empty();
            continue;
        }
        if is_direction_mark(c) {
            continue;
        }
        if gap {
            out.push(' ');
            gap = false;
        }
        out.push(c);
    }
    out.chars().take(chars).collect::<String>().trim_end().to_string()
}

/// Characters that change the reading direction or hide in a text.
fn is_direction_mark(c: char) -> bool {
    matches!(c,
        '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

/// What an invite allows. The default is an invite for one person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Terms {
    /// How many computers may come in with it. One that comes back does not count again.
    pub uses: u32,
    /// How long it stays open.
    pub life: Duration,
    /// The role its computers get without the admin's click, in the words of the layer
    /// above. `None`: every request waits for the admin.
    pub admit: Option<String>,
}

impl Default for Terms {
    fn default() -> Terms {
        Terms {
            uses: 1,
            life: INVITE_LIFE,
            admit: None,
        }
    }
}

/// What the host's person gets after the click on Invite.
#[derive(Clone)]
pub struct Invite {
    /// The link text.
    pub link: String,
    /// The code, to be told apart from the link.
    pub code: String,
    pub expires_at: SystemTime,
    /// See [`Terms::uses`].
    pub uses: u32,
    pub uses_left: u32,
    /// See [`Terms::admit`].
    pub admit: Option<String>,
}

impl fmt::Debug for Invite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The link and the code are never printed.
        f.debug_struct("Invite").finish_non_exhaustive()
    }
}

/// What can be told of an open invite again and again. The link and the code are given again
/// only when the host's person asks for them ([`Pairing::shown`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InviteState {
    pub expires_at: SystemTime,
    /// For how many computers it was made.
    pub uses: u32,
    /// How many more computers may come in with it.
    pub uses_left: u32,
    /// See [`Terms::admit`].
    pub admit: Option<String>,
}

/// A computer that gave the right code and waits for the admin.
#[derive(Clone, PartialEq, Eq)]
pub struct JoinRequest {
    pub id: String,
    pub workspace_id: String,
    /// The name the joiner typed. Nothing proves it.
    pub name: String,
    pub fingerprint: Fingerprint,
    /// Where the request came from.
    pub address: IpAddr,
    /// The UDP port the joiner's link listens on.
    pub port: u16,
    pub asked_at: SystemTime,
    /// The role the invite it came with lets it in with, without a click ([`Terms::admit`]).
    pub admit: Option<String>,
}

impl fmt::Debug for JoinRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Ids only: the typed name is not for a log.
        f.debug_struct("JoinRequest")
            .field("id", &self.id)
            .field("workspace_id", &self.workspace_id)
            .field("fingerprint", &self.fingerprint)
            .finish_non_exhaustive()
    }
}

/// The admin's answer to a request.
#[derive(Clone, PartialEq)]
pub enum JoinDecision {
    /// `data` goes to the joiner as it is (the layer above decides what is in it).
    Admit {
        data: serde_json::Value,
    },
    Refuse,
}

impl fmt::Debug for JoinDecision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            JoinDecision::Admit { .. } => "Admit",
            JoinDecision::Refuse => "Refuse",
        })
    }
}

struct OpenInvite {
    id: InviteId,
    code: [u8; CODE_CHARS],
    /// The code as its person reads it, and the link text.
    typed: String,
    link: String,
    workspace_id: String,
    expires: Instant,
    expires_at: SystemTime,
    wrong: u32,
    uses: u32,
    uses_left: u32,
    /// The computers that gave its code. One that comes back uses up nothing.
    used_by: Vec<Fingerprint>,
    admit: Option<String>,
}

enum RequestState {
    Waiting,
    Decided(JoinDecision),
}

struct Request {
    public: JoinRequest,
    invite: InviteId,
    state: RequestState,
    until: Instant,
}

#[derive(Default)]
struct Failures {
    recent: VecDeque<Instant>,
    locked_until: Option<Instant>,
}

/// The host's pairing state: open invites, waiting requests, and the failure counts.
#[derive(Default)]
pub struct Pairing {
    invites: Vec<OpenInvite>,
    /// Those whose last place was taken: closed for everybody. One opens again when a computer
    /// it let in goes before its time is over.
    full: Vec<OpenInvite>,
    requests: Vec<Request>,
    failures: HashMap<IpAddr, Failures>,
}

/// What the host does with a guest's frame.
pub struct Verdict {
    /// The frame to send back. `None`: send nothing and close.
    pub answer: Option<GuestAnswer>,
    /// A request that just started to wait, to be shown to the admin.
    pub request: Option<JoinRequest>,
}

impl Pairing {
    /// Opens an invite for a workspace. An older open invite of that workspace is void.
    /// Returns the invite id, the code and when it ends.
    pub fn open(&mut self, workspace_id: &str, terms: &Terms, now: Instant) -> (InviteId, String, SystemTime) {
        self.prune(now);
        self.close(workspace_id);
        let (id, code) = (InviteId::fresh(), fresh_code());
        let expires_at = SystemTime::now() + terms.life;
        self.invites.push(OpenInvite {
            id,
            code: read_code(&code).expect("a fresh code is a code"),
            workspace_id: workspace_id.to_string(),
            expires: now + terms.life,
            expires_at,
            typed: code.clone(),
            link: String::new(),
            wrong: 0,
            uses: terms.uses.max(1),
            uses_left: terms.uses.max(1),
            used_by: Vec::new(),
            admit: terms.admit.clone(),
        });
        (id, code, expires_at)
    }

    /// Keeps the link text of the invite `id`, for [`Pairing::shown`].
    pub fn note_link(&mut self, id: &InviteId, link: &str) {
        if let Some(invite) = self.invites.iter_mut().find(|invite| invite.id.same(id)) {
            invite.link = link.to_string();
        }
    }

    /// The workspace's open invite with its link and its code, for the person who made it.
    pub fn shown(&mut self, workspace_id: &str, now: Instant) -> Option<Invite> {
        self.prune(now);
        let invite = self.invites.iter().find(|invite| invite.workspace_id == workspace_id)?;
        Some(Invite {
            link: invite.link.clone(),
            code: invite.typed.clone(),
            expires_at: invite.expires_at,
            uses: invite.uses,
            uses_left: invite.uses_left,
            admit: invite.admit.clone(),
        })
    }

    /// Closes the workspace's open invite. True when there was one.
    pub fn close(&mut self, workspace_id: &str) -> bool {
        let before = self.invites.len();
        self.invites.retain(|invite| invite.workspace_id != workspace_id);
        self.full.retain(|invite| invite.workspace_id != workspace_id);
        self.invites.len() != before
    }

    /// Closes every open invite (the link went off: the address in them may not hold).
    pub fn close_all(&mut self) {
        self.invites.clear();
        self.full.clear();
    }

    /// Forgets everything about a workspace.
    pub fn drop_workspace(&mut self, workspace_id: &str) {
        self.close(workspace_id);
        self.requests
            .retain(|request| request.public.workspace_id != workspace_id);
    }

    /// Forgets the answer a computer got for a workspace: it is off the list again, by its
    /// own word or by the admin's, and a "joined" of before would lead it to a closed door.
    /// A request that still waits stays: that one is the admin's to decide. Its place in the
    /// invite is free again, also when it was the last one.
    pub fn forget_answer(&mut self, workspace_id: &str, fingerprint: &Fingerprint) {
        let let_in = |invite: &OpenInvite| invite.workspace_id == workspace_id && invite.used_by.contains(fingerprint);
        if let Some(at) = self.full.iter().position(let_in) {
            self.invites.push(self.full.remove(at));
        }
        for invite in self
            .invites
            .iter_mut()
            .filter(|invite| invite.workspace_id == workspace_id)
        {
            if invite.used_by.contains(fingerprint) {
                invite.used_by.retain(|used| used != fingerprint);
                invite.uses_left += 1;
            }
        }
        self.requests.retain(|request| {
            matches!(request.state, RequestState::Waiting)
                || request.public.workspace_id != workspace_id
                || request.public.fingerprint != *fingerprint
        });
    }

    /// How the workspace's open invite stands, if it has one.
    pub fn open_now(&mut self, workspace_id: &str, now: Instant) -> Option<InviteState> {
        self.prune(now);
        let invite = self.invites.iter().find(|invite| invite.workspace_id == workspace_id)?;
        Some(InviteState {
            expires_at: invite.expires_at,
            uses: invite.uses,
            uses_left: invite.uses_left,
            admit: invite.admit.clone(),
        })
    }

    /// True while any invite is open. Only then does a stranger get a hearing.
    pub fn any_open(&mut self, now: Instant) -> bool {
        self.prune(now);
        !self.invites.is_empty()
    }

    /// True when this certificate has a request that waits or was decided: it may come back
    /// and ask although no invite is open any more.
    pub fn knows(&mut self, fingerprint: &Fingerprint, now: Instant) -> bool {
        self.prune(now);
        self.requests
            .iter()
            .any(|request| request.public.fingerprint == *fingerprint)
    }

    /// The requests that wait for the admin, oldest first.
    pub fn waiting(&mut self, now: Instant) -> Vec<JoinRequest> {
        self.prune(now);
        self.requests
            .iter()
            .filter(|request| matches!(request.state, RequestState::Waiting))
            .map(|request| request.public.clone())
            .collect()
    }

    /// Records the admin's decision. `None` when no such request waits.
    pub fn decide(&mut self, id: &str, decision: JoinDecision, now: Instant) -> Option<JoinRequest> {
        self.prune(now);
        let request = self
            .requests
            .iter_mut()
            .find(|request| request.public.id == id && matches!(request.state, RequestState::Waiting))?;
        request.state = RequestState::Decided(decision);
        request.until = now + DECIDED_LIFE;
        Some(request.public.clone())
    }

    /// True while this address gets no answer.
    pub fn locked(&mut self, address: IpAddr, now: Instant) -> bool {
        match self.failures.get_mut(&address) {
            Some(Failures {
                locked_until: Some(until),
                ..
            }) if *until > now => true,
            Some(failures) => {
                failures.locked_until = None;
                false
            }
            None => false,
        }
    }

    /// Counts one failure of a guest at this address. The fifth inside a minute locks it.
    pub fn failure(&mut self, address: IpAddr, now: Instant) {
        if !self.failures.contains_key(&address) && self.failures.len() >= MAX_ADDRESSES {
            // Make room: first what no longer matters, then the entry heard from longest ago.
            self.failures.retain(|_, f| {
                f.locked_until.is_some_and(|until| until > now)
                    || f.recent
                        .back()
                        .is_some_and(|last| now.duration_since(*last) < FAILURE_WINDOW)
            });
            if self.failures.len() >= MAX_ADDRESSES {
                let oldest = self
                    .failures
                    .iter()
                    .min_by_key(|(_, f)| f.recent.back().copied())
                    .map(|(address, _)| *address);
                if let Some(oldest) = oldest {
                    self.failures.remove(&oldest);
                }
            }
        }
        let failures = self.failures.entry(address).or_default();
        while failures
            .recent
            .front()
            .is_some_and(|first| now.duration_since(*first) >= FAILURE_WINDOW)
        {
            failures.recent.pop_front();
        }
        failures.recent.push_back(now);
        if failures.recent.len() >= ADDRESS_FAILURES {
            failures.recent.clear();
            failures.locked_until = Some(now + LOCK_TIME);
        }
    }

    /// Judges a guest's one frame.
    ///
    /// `member` says the certificate is on the allow list already (a member that joins one
    /// more workspace): its failures are never counted against its address. A wrong code
    /// counts against the invite only when the invite id is right, so somebody without the
    /// link can neither use up an invite nor learn that one is open.
    pub fn judge(
        &mut self,
        ask: &GuestAsk,
        fingerprint: Fingerprint,
        address: IpAddr,
        member: bool,
        now: Instant,
    ) -> Verdict {
        self.prune(now);
        let nothing = |pairing: &mut Pairing| {
            if !member {
                pairing.failure(address, now);
            }
            Verdict {
                answer: None,
                request: None,
            }
        };
        let (invite_text, joining) = match ask {
            GuestAsk::Join {
                invite,
                code,
                name,
                port,
            } => (invite, Some((code, name, *port))),
            GuestAsk::Ask { invite } => (invite, None),
        };
        let Some(invite_id) = InviteId::parse(invite_text) else {
            return nothing(self);
        };

        // A computer that is known for this invite gets the state of its request, whatever
        // else it sent: it asks a second time, or the invite is used up.
        if let Some(request) = self
            .requests
            .iter()
            .find(|r| r.public.fingerprint == fingerprint && r.invite.same(&invite_id))
        {
            let answer = match &request.state {
                RequestState::Waiting => GuestAnswer::Waiting,
                RequestState::Decided(JoinDecision::Admit { data }) => GuestAnswer::Joined { data: data.clone() },
                RequestState::Decided(JoinDecision::Refuse) => GuestAnswer::Refused,
            };
            return Verdict {
                answer: Some(answer),
                request: None,
            };
        }

        let Some((code, name, port)) = joining else {
            return nothing(self);
        };
        // Every open invite is compared, so the time taken says nothing about which one fit.
        let mut found = None;
        for (index, invite) in self.invites.iter().enumerate() {
            if invite.id.same(&invite_id) {
                found = Some(index);
            }
        }
        let Some(index) = found else {
            return nothing(self);
        };

        let right = match read_code(code) {
            Some(typed) => bool::from(typed.ct_eq(&self.invites[index].code)),
            None => false,
        };
        if !right {
            self.invites[index].wrong += 1;
            let left = WRONG_CODES.saturating_sub(self.invites[index].wrong);
            if left == 0 {
                self.invites.remove(index);
            }
            if !member {
                self.failure(address, now);
            }
            return Verdict {
                answer: Some(GuestAnswer::WrongCode { left }),
                request: None,
            };
        }

        if self.requests.len() >= MAX_REQUESTS {
            self.requests.remove(0);
        }
        let invite = &mut self.invites[index];
        let public = JoinRequest {
            id: format!("j_{}", hex(&random::<8>())),
            workspace_id: invite.workspace_id.clone(),
            name: clean_name(name, NAME_CHARS),
            fingerprint,
            address,
            port,
            asked_at: SystemTime::now(),
            admit: invite.admit.clone(),
        };
        self.requests.push(Request {
            public: public.clone(),
            invite: invite.id,
            state: RequestState::Waiting,
            until: now + REQUEST_LIFE,
        });
        // One use less, whatever the admin decides. After the last one the invite is closed.
        if !invite.used_by.contains(&fingerprint) {
            invite.used_by.push(fingerprint);
            invite.uses_left -= 1;
        }
        if invite.uses_left == 0 {
            self.full.push(self.invites.remove(index));
        }
        Verdict {
            answer: Some(GuestAnswer::Waiting),
            request: Some(public),
        }
    }

    fn prune(&mut self, now: Instant) {
        // The time on the wall too: `Instant` stands still while a computer sleeps, and an
        // invite must not be open longer than its person was told.
        let clock = SystemTime::now();
        for invites in [&mut self.invites, &mut self.full] {
            invites.retain(|invite| invite.expires > now && invite.expires_at > clock);
        }
        self.requests.retain(|request| request.until > now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fingerprint(n: u8) -> Fingerprint {
        Fingerprint::from_bytes([n; 32])
    }

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    fn sample_link() -> InviteLink {
        InviteLink {
            workspace_id: "w_3f9a1c20d4".to_string(),
            workspace_name: "cart-demo".to_string(),
            addresses: vec![ip("192.168.1.20"), ip("fd00::20")],
            port: 8788,
            fingerprint: fingerprint(7),
            invite_id: InviteId([9; 16]),
        }
    }

    fn join(invite: &InviteId, code: &str) -> GuestAsk {
        GuestAsk::Join {
            invite: invite.hex(),
            code: code.to_string(),
            name: "Bat".to_string(),
            port: 8788,
        }
    }

    /// An invite for one person.
    fn open(pairing: &mut Pairing, workspace: &str, now: Instant) -> (InviteId, String, SystemTime) {
        pairing.open(workspace, &Terms::default(), now)
    }

    fn wrong_code(code: &str) -> String {
        // A code that is surely another one.
        let first = if code.starts_with('0') { '1' } else { '0' };
        format!("{first}{}", &code[1..])
    }

    #[test]
    fn the_link_text_round_trips() {
        let link = sample_link();
        let text = link.to_text();
        assert!(text.starts_with("argus-team:"));
        assert!(text[PREFIX.len()..].bytes().all(|b| BASE32.contains(&b)));
        assert_eq!(InviteLink::parse(&text).unwrap(), link);

        // Pasted with a line break, spaces and capitals.
        let (head, tail) = text.split_at(40);
        let pasted = format!("  {}\n {} ", head.to_uppercase(), tail);
        assert_eq!(InviteLink::parse(&pasted).unwrap(), link);

        // A name in another script, and one that is too long, survive as far as they fit.
        let long = InviteLink {
            workspace_name: "дэлгүүр ".repeat(30),
            ..sample_link()
        };
        let back = InviteLink::parse(&long.to_text()).unwrap();
        assert_eq!(back.workspace_name.chars().count(), NAME_CHARS);
        assert!(long.workspace_name.starts_with(&back.workspace_name));
    }

    #[test]
    fn a_damaged_link_is_refused() {
        let text = sample_link().to_text();
        // Every single wrong character is found.
        for at in PREFIX.len()..text.len() {
            let mut bytes = text.clone().into_bytes();
            bytes[at] = if bytes[at] == b'a' { b'b' } else { b'a' };
            let damaged = String::from_utf8(bytes).unwrap();
            assert_eq!(InviteLink::parse(&damaged), Err(LinkTextError::Damaged), "at {at}");
        }
        // Cut short, or with something added.
        assert_eq!(InviteLink::parse(&text[..text.len() - 3]), Err(LinkTextError::Damaged));
        assert_eq!(InviteLink::parse(&format!("{text}aa")), Err(LinkTextError::Damaged));
        assert_eq!(InviteLink::parse(&format!("{text}!")), Err(LinkTextError::Damaged));
        assert_eq!(InviteLink::parse(PREFIX), Err(LinkTextError::Damaged));
        // Not a link at all.
        assert_eq!(InviteLink::parse(""), Err(LinkTextError::NotALink));
        assert_eq!(InviteLink::parse("https://example.com/x"), Err(LinkTextError::NotALink));
        assert_eq!(InviteLink::parse(&text[PREFIX.len()..]), Err(LinkTextError::NotALink));
    }

    #[test]
    fn a_link_of_a_later_version_says_so() {
        let mut bytes = unbase32(&sample_link().to_text()[PREFIX.len()..]).unwrap();
        let fields = bytes.len() - 4;
        bytes[0] = 2;
        let sum = check_sum(&bytes[..fields]);
        bytes[fields..].copy_from_slice(&sum);
        let text = format!("{PREFIX}{}", base32(&bytes));
        assert_eq!(InviteLink::parse(&text), Err(LinkTextError::LaterVersion));
    }

    #[test]
    fn base32_reads_back_every_length() {
        for len in 0..40usize {
            let bytes: Vec<u8> = (0..len).map(|i| (i * 37 + 11) as u8).collect();
            assert_eq!(unbase32(&base32(&bytes)).unwrap(), bytes, "length {len}");
        }
        assert!(unbase32("a1").is_none());
        assert!(unbase32("ab").is_none(), "bits left over that are not zero");
    }

    #[test]
    fn a_code_is_six_plain_characters_and_forgives_typing() {
        for _ in 0..200 {
            let code = fresh_code();
            assert_eq!(code.len(), CODE_CHARS);
            assert!(code.bytes().all(|b| CROCKFORD.contains(&b)), "{code}");
            assert_eq!(read_code(&code.to_lowercase()), read_code(&code));
        }
        assert_eq!(read_code("abc-1o3"), Some(*b"ABC103"));
        assert_eq!(read_code("ABC1234"), None, "seven characters");
        assert_eq!(read_code("ab-1o3 l"), Some(*b"AB1031"));
        assert_eq!(read_code("ABC12"), None);
        assert_eq!(read_code("ABCU12"), None, "U is not in the alphabet");
        assert_eq!(read_code("АВС123"), None, "Cyrillic letters are not the Latin ones");
    }

    #[test]
    fn names_are_one_clean_line() {
        assert_eq!(clean_name("  Bat \n Tomo\t", 60), "Bat Tomo");
        assert_eq!(clean_name("Sa\u{202e}raa\u{200b}\u{0007}", 60), "Saraa");
        assert_eq!(clean_name("Томо", 60), "Томо");
        assert_eq!(clean_name("abc def", 4), "abc");
        assert_eq!(clean_name("\u{0000}\u{001b}[31m", 60), "[31m");
    }

    #[test]
    fn a_right_code_waits_for_the_admin_and_the_joiner_learns_the_answer() {
        let now = Instant::now();
        let mut pairing = Pairing::default();
        assert!(!pairing.any_open(now));
        let (invite, code, _) = open(&mut pairing, "w_1", now);
        assert!(pairing.any_open(now));
        assert!(pairing.open_now("w_1", now).is_some());

        let bat = fingerprint(1);
        let verdict = pairing.judge(&join(&invite, &code), bat, ip("192.168.1.31"), false, now);
        assert_eq!(verdict.answer, Some(GuestAnswer::Waiting));
        let request = verdict.request.unwrap();
        assert_eq!(request.name, "Bat");
        assert_eq!(request.workspace_id, "w_1");
        assert_eq!(request.fingerprint, bat);
        assert_eq!(request.address, ip("192.168.1.31"));
        assert_eq!(request.port, 8788);
        assert!(request.id.starts_with("j_"));

        // One use: the invite is gone, but this computer may come back and ask.
        assert!(!pairing.any_open(now));
        assert!(pairing.knows(&bat, now));
        assert_eq!(pairing.waiting(now), vec![request.clone()]);
        let ask = GuestAsk::Ask { invite: invite.hex() };
        let again = pairing.judge(&ask, bat, ip("192.168.1.31"), false, now);
        assert_eq!(again.answer, Some(GuestAnswer::Waiting));
        assert!(again.request.is_none());
        // The join frame sent twice (a lost answer) makes no second request.
        let twice = pairing.judge(&join(&invite, &code), bat, ip("192.168.1.31"), false, now);
        assert_eq!(twice.answer, Some(GuestAnswer::Waiting));
        assert!(twice.request.is_none());
        assert_eq!(pairing.waiting(now).len(), 1);

        // Another computer with the same link and code gets nothing: the invite is used.
        let other = pairing.judge(&join(&invite, &code), fingerprint(2), ip("192.168.1.32"), false, now);
        assert!(other.answer.is_none() && other.request.is_none());
        let other_ask = pairing.judge(&ask, fingerprint(2), ip("192.168.1.32"), false, now);
        assert!(other_ask.answer.is_none());

        // The admin admits.
        let data = json!({"workspace": "w_1", "role": "viewer"});
        let decided = pairing.decide(&request.id, JoinDecision::Admit { data: data.clone() }, now);
        assert_eq!(decided, Some(request.clone()));
        assert!(
            pairing.decide(&request.id, JoinDecision::Refuse, now).is_none(),
            "decided once"
        );
        assert!(pairing.waiting(now).is_empty());
        let later = now + Duration::from_secs(30);
        let learned = pairing.judge(&ask, bat, ip("192.168.1.31"), false, later);
        assert_eq!(learned.answer, Some(GuestAnswer::Joined { data }));

        // The answer is kept for a while, then forgotten.
        let much_later = now + DECIDED_LIFE + Duration::from_secs(1);
        assert!(!pairing.knows(&bat, much_later));
        assert!(pairing
            .judge(&ask, bat, ip("192.168.1.31"), false, much_later)
            .answer
            .is_none());
    }

    #[test]
    fn a_refusal_reaches_the_joiner() {
        let now = Instant::now();
        let mut pairing = Pairing::default();
        let (invite, code, _) = open(&mut pairing, "w_1", now);
        let request = pairing
            .judge(&join(&invite, &code), fingerprint(1), ip("10.0.0.5"), false, now)
            .request
            .unwrap();
        pairing.decide(&request.id, JoinDecision::Refuse, now).unwrap();
        let ask = GuestAsk::Ask { invite: invite.hex() };
        let answer = pairing.judge(&ask, fingerprint(1), ip("10.0.0.5"), false, now).answer;
        assert_eq!(answer, Some(GuestAnswer::Refused));
    }

    #[test]
    fn five_wrong_codes_lock_the_address_and_twenty_void_the_invite() {
        let now = Instant::now();
        let mut pairing = Pairing::default();
        let (invite, code, _) = open(&mut pairing, "w_1", now);
        let wrong = wrong_code(&code);
        let address = ip("192.168.1.66");
        for tried in 1..=ADDRESS_FAILURES as u32 {
            assert!(!pairing.locked(address, now), "before try {tried}");
            let verdict = pairing.judge(&join(&invite, &wrong), fingerprint(6), address, false, now);
            assert_eq!(
                verdict.answer,
                Some(GuestAnswer::WrongCode {
                    left: WRONG_CODES - tried
                })
            );
            assert!(verdict.request.is_none());
        }
        assert!(pairing.locked(address, now));
        assert!(
            !pairing.locked(ip("192.168.1.67"), now),
            "other addresses are not touched"
        );
        // The lock ends after a minute.
        assert!(pairing.locked(address, now + LOCK_TIME - Duration::from_secs(1)));
        assert!(!pairing.locked(address, now + LOCK_TIME));

        // One person's typing errors do not end the invite for the others.
        assert_eq!(pairing.open_now("w_1", now).unwrap().uses_left, 1);
        // Fifteen more, from other addresses: now it is void.
        for tried in 6..=WRONG_CODES {
            let address: IpAddr = Ipv4Addr::new(192, 168, 1, 100 + tried as u8).into();
            let verdict = pairing.judge(&join(&invite, &wrong), fingerprint(6), address, false, now);
            assert_eq!(
                verdict.answer,
                Some(GuestAnswer::WrongCode {
                    left: WRONG_CODES - tried
                })
            );
        }
        assert!(!pairing.any_open(now), "the invite is void");
        // The right code no longer helps, from any address.
        let late = pairing.judge(&join(&invite, &code), fingerprint(7), ip("192.168.1.67"), false, now);
        assert!(late.answer.is_none() && late.request.is_none());
    }

    #[test]
    fn an_invite_for_a_team_lets_so_many_computers_ask() {
        let now = Instant::now();
        let mut pairing = Pairing::default();
        let terms = Terms {
            uses: 2,
            life: Duration::from_secs(3600),
            admit: Some("viewer".to_string()),
        };
        let (invite, code, expires_at) = pairing.open("w_1", &terms, now);
        let stands = InviteState {
            expires_at,
            uses: 2,
            uses_left: 2,
            admit: Some("viewer".to_string()),
        };
        assert_eq!(pairing.open_now("w_1", now), Some(stands));

        let from = |n: u8| -> IpAddr { Ipv4Addr::new(192, 168, 1, n).into() };
        let first = pairing.judge(&join(&invite, &code), fingerprint(1), from(31), false, now);
        assert_eq!(first.request.unwrap().admit.as_deref(), Some("viewer"));
        assert_eq!(pairing.open_now("w_1", now).unwrap().uses_left, 1);
        // The same computer once more: no second request, and no place used up.
        let again = pairing.judge(&join(&invite, &code), fingerprint(1), from(31), false, now);
        assert_eq!(again.answer, Some(GuestAnswer::Waiting));
        assert!(again.request.is_none());
        assert_eq!(pairing.open_now("w_1", now).unwrap().uses_left, 1);

        // It stays open for its hour, longer than an invite for one person.
        let later = now + INVITE_LIFE + Duration::from_secs(1);
        let second = pairing.judge(&join(&invite, &code), fingerprint(2), from(32), false, later);
        assert!(second.request.is_some());
        assert_eq!(pairing.open_now("w_1", later), None, "the last one closed it");
        let third = pairing.judge(&join(&invite, &code), fingerprint(3), from(33), false, later);
        assert!(third.answer.is_none() && third.request.is_none());
        assert_eq!(pairing.waiting(later).len(), 2);

        // A request keeps the role of its own invite: a later invite changes nothing in it.
        let plain = open(&mut pairing, "w_1", later);
        let fourth = pairing.judge(&join(&plain.0, &plain.1), fingerprint(4), from(34), false, later);
        assert_eq!(fourth.request.unwrap().admit, None);
        let roles: Vec<Option<String>> = pairing.waiting(later).into_iter().map(|r| r.admit).collect();
        assert_eq!(roles, [Some("viewer".to_string()), Some("viewer".to_string()), None]);
    }

    #[test]
    fn an_invite_ends_by_the_clock_on_the_wall_too() {
        let now = Instant::now();
        let mut pairing = Pairing::default();
        open(&mut pairing, "w_1", now);
        // The computer slept: the wall clock went on, and the running clock stood still.
        pairing.invites[0].expires_at = SystemTime::now() - Duration::from_secs(1);
        assert!(!pairing.any_open(now));
        assert_eq!(pairing.open_now("w_1", now), None);
    }

    #[test]
    fn a_computer_that_is_off_the_list_can_ask_again() {
        let now = Instant::now();
        let mut pairing = Pairing::default();
        let terms = Terms {
            uses: 2,
            ..Terms::default()
        };
        let (invite, code, _) = pairing.open("w_1", &terms, now);
        let (bat, tomo, address) = (fingerprint(1), fingerprint(2), ip("192.168.1.31"));
        let ask = join(&invite, &code);
        let admitted = |pairing: &mut Pairing, member: Fingerprint| {
            let request = pairing.judge(&ask, member, address, false, now).request.unwrap();
            let data = json!({"w": "w_1"});
            pairing.decide(&request.id, JoinDecision::Admit { data }, now).unwrap();
        };
        admitted(&mut pairing, bat);
        let known = pairing.judge(&ask, bat, address, false, now);
        assert!(matches!(known.answer, Some(GuestAnswer::Joined { .. })));

        // Another workspace or another computer: this answer stays.
        pairing.forget_answer("w_2", &bat);
        pairing.forget_answer("w_1", &tomo);
        assert!(pairing.knows(&bat, now));
        // Off the list: the old "joined" is not told again. The invite is still open, and
        // the way back in uses up no place of the others.
        pairing.forget_answer("w_1", &bat);
        assert!(!pairing.knows(&bat, now));
        let back = pairing.judge(&ask, bat, address, false, now);
        assert_eq!(back.answer, Some(GuestAnswer::Waiting));
        assert!(back.request.is_some());
        assert_eq!(pairing.open_now("w_1", now).unwrap().uses_left, 1);

        // A request that waits is the admin's to decide and is not forgotten.
        pairing.forget_answer("w_1", &bat);
        assert_eq!(pairing.waiting(now).len(), 1);
    }

    #[test]
    fn the_last_place_of_an_invite_is_free_again_when_its_computer_goes() {
        let now = Instant::now();
        let mut pairing = Pairing::default();
        let (invite, code, _) = open(&mut pairing, "w_1", now);
        let (bat, tomo, address) = (fingerprint(1), fingerprint(2), ip("192.168.1.31"));
        let ask = join(&invite, &code);
        let request = pairing.judge(&ask, bat, address, false, now).request.unwrap();
        let data = json!({"w": "w_1"});
        pairing.decide(&request.id, JoinDecision::Admit { data }, now).unwrap();
        // Used up: it is closed, and nobody else learns that it was there.
        assert!(!pairing.any_open(now) && pairing.shown("w_1", now).is_none());
        assert_eq!(pairing.judge(&ask, tomo, address, true, now).answer, None);

        // It picked the wrong project and went: the same link lets it in again.
        pairing.forget_answer("w_1", &tomo);
        assert!(!pairing.any_open(now), "somebody else's goodbye opens nothing");
        pairing.forget_answer("w_1", &bat);
        assert_eq!(pairing.open_now("w_1", now).unwrap().uses_left, 1);
        assert!(pairing.judge(&ask, bat, address, false, now).request.is_some());
        assert!(!pairing.any_open(now));

        // Closed by the admin it stays closed.
        let request = pairing.waiting(now).remove(0);
        pairing.decide(&request.id, JoinDecision::Refuse, now).unwrap();
        pairing.close("w_1");
        pairing.forget_answer("w_1", &bat);
        assert!(!pairing.any_open(now));
        // And so it does after its time.
        let (invite, code, _) = open(&mut pairing, "w_1", now);
        pairing.judge(&join(&invite, &code), tomo, address, true, now);
        let late = now + INVITE_LIFE;
        assert!(!pairing.any_open(late));
        pairing.forget_answer("w_1", &tomo);
        assert!(!pairing.any_open(late));
    }

    #[test]
    fn a_wrong_code_counts_only_with_a_right_invite_id() {
        let now = Instant::now();
        let mut pairing = Pairing::default();
        let (invite, code, _) = open(&mut pairing, "w_1", now);
        // A neighbour without the link guesses invite ids: the invite is not used up, and
        // the answer is silence, the same as when no invite is open.
        let guess = InviteId([3; 16]);
        for n in 0..20u8 {
            let address: IpAddr = Ipv4Addr::new(192, 168, 1, 100 + n).into();
            let verdict = pairing.judge(&join(&guess, &code), fingerprint(50 + n), address, false, now);
            assert!(verdict.answer.is_none());
        }
        let odd = GuestAsk::Join {
            invite: "zz".into(),
            code: code.clone(),
            name: "x".into(),
            port: 1,
        };
        assert!(pairing
            .judge(&odd, fingerprint(9), ip("192.168.1.99"), false, now)
            .answer
            .is_none());
        assert!(pairing.any_open(now));
        let verdict = pairing.judge(&join(&invite, &code), fingerprint(1), ip("192.168.1.31"), false, now);
        assert_eq!(verdict.answer, Some(GuestAnswer::Waiting));
    }

    #[test]
    fn failures_lock_an_address_only_inside_one_minute() {
        let now = Instant::now();
        let mut pairing = Pairing::default();
        let address = ip("10.0.0.9");
        // Four failures, then a fifth more than a minute after the first: no lock.
        for n in 0..4 {
            pairing.failure(address, now + Duration::from_secs(n * 10));
        }
        pairing.failure(address, now + Duration::from_secs(61));
        assert!(!pairing.locked(address, now + Duration::from_secs(61)));
        // Three more inside the window make five.
        for n in 62..65 {
            pairing.failure(address, now + Duration::from_secs(n));
        }
        assert!(pairing.locked(address, now + Duration::from_secs(64)));
    }

    #[test]
    fn a_member_is_never_counted() {
        let now = Instant::now();
        let mut pairing = Pairing::default();
        let address = ip("192.168.1.40");
        let guess = InviteId([3; 16]);
        open(&mut pairing, "w_1", now);
        for _ in 0..30 {
            pairing.judge(&join(&guess, "AAAAAA"), fingerprint(4), address, true, now);
        }
        assert!(!pairing.locked(address, now));
        // A member's wrong codes still void the invite it has the link of.
        let (invite, code, _) = open(&mut pairing, "w_2", now);
        let wrong = wrong_code(&code);
        for _ in 0..WRONG_CODES {
            pairing.judge(&join(&invite, &wrong), fingerprint(4), address, true, now);
        }
        assert!(pairing.open_now("w_2", now).is_none());
        assert!(!pairing.locked(address, now));
    }

    #[test]
    fn an_invite_ends_after_ten_minutes_and_a_new_one_voids_the_old() {
        let now = Instant::now();
        let mut pairing = Pairing::default();
        let (old, old_code, _) = open(&mut pairing, "w_1", now);
        let (new, new_code, _) = open(&mut pairing, "w_1", now);
        assert!(pairing
            .judge(&join(&old, &old_code), fingerprint(1), ip("10.0.0.1"), false, now)
            .answer
            .is_none());

        let late = now + INVITE_LIFE;
        assert!(!pairing.any_open(late));
        assert!(pairing
            .judge(&join(&new, &new_code), fingerprint(2), ip("10.0.0.2"), false, late)
            .answer
            .is_none());

        // Closing by hand.
        let (third, third_code, _) = open(&mut pairing, "w_1", late);
        assert!(pairing.close("w_1"));
        assert!(!pairing.close("w_1"));
        assert!(pairing
            .judge(&join(&third, &third_code), fingerprint(3), ip("10.0.0.3"), false, late)
            .answer
            .is_none());
    }

    #[test]
    fn the_failure_table_stays_small() {
        let now = Instant::now();
        let mut pairing = Pairing::default();
        for n in 0..2000u32 {
            let address: IpAddr = Ipv4Addr::from(0x0a00_0000 + n).into();
            pairing.failure(address, now + Duration::from_millis(u64::from(n)));
        }
        assert!(pairing.failures.len() <= MAX_ADDRESSES);
    }

    #[test]
    fn secrets_and_names_are_not_printed() {
        let id = InviteId::fresh();
        assert!(!format!("{id:?}").contains(&id.hex()));
        assert_eq!(InviteId::parse(&id.hex()), Some(id));

        let link = sample_link();
        let printed = format!("{link:?}");
        assert!(
            !printed.contains("cart-demo") && !printed.contains(&link.invite_id.hex()),
            "{printed}"
        );

        let invite = Invite {
            link: link.to_text(),
            code: "ABC123".to_string(),
            expires_at: SystemTime::now(),
            uses: 1,
            uses_left: 1,
            admit: None,
        };
        let printed = format!("{invite:?}");
        assert!(
            !printed.contains("ABC123") && !printed.contains("argus-team:"),
            "{printed}"
        );

        let now = Instant::now();
        let mut pairing = Pairing::default();
        let (invite, code, _) = open(&mut pairing, "w_1", now);
        let ask = join(&invite, &code);
        let printed = format!("{ask:?}");
        assert!(
            !printed.contains(&code) && !printed.contains("Bat") && !printed.contains(&invite.hex()),
            "{printed}"
        );
        let request = pairing
            .judge(&ask, fingerprint(1), ip("10.0.0.1"), false, now)
            .request
            .unwrap();
        let printed = format!("{request:?}");
        assert!(printed.contains(&request.id) && !printed.contains("Bat"), "{printed}");

        let admit = JoinDecision::Admit {
            data: json!({"name": "Saraa"}),
        };
        assert_eq!(format!("{admit:?}"), "Admit");
        let joined = GuestAnswer::Joined {
            data: json!({"name": "Saraa"}),
        };
        assert!(!format!("{joined:?}").contains("Saraa"));
    }
}
