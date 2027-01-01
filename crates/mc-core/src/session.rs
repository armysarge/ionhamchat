//! One MCH/1 application session over an established ARQ link.
//!
//! The session is a single task: it reads the data stream, drains operator
//! commands and modem signals, and writes frames in priority order
//! (protocol/receipts, then chat, then file chunks). File chunks are paced by
//! airtime (M4 C4): about 12 s of file data in the modem queue at the rate
//! `BUFFER` is seen to drain, so chat is not stuck behind a large backlog.

use crate::crypto::keys::PrivateKey;
use crate::crypto::link::{self, Handshake, SealKeys, Sealer};
use crate::crypto::sign::{self, SignatureCheck};
use crate::files::pace::Pacer;
use crate::files::{display_name, publish, sanitize_name, unpack_zstd, Prepared, UnpackError};
use mc_storage::{Direction, OutState, Store, Stored, TransferRow, TransferState};
use mch_protocol::payload::*;
use mch_protocol::plan::{self, Answer, Proposal};
use mch_protocol::signed::link_message;
use mch_protocol::{encode, Decoder, Frame, FrameType, ObjectId, ProtocolError};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};
use ts_rs::TS;

pub mod relay;
pub(crate) mod resume;

/// What is known about the link's encryption, with the operator's switch.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum LinkState {
    /// The switch is off: a link like any other.
    #[default]
    Plain,
    /// The switch is on and Mercury has not yet said: held.
    Unknown,
    Encrypted,
    /// The switch is on and the link is in the clear: held.
    HeldClear,
    /// In the clear, and the operator chose to send on it.
    ReleasedClear,
}

impl LinkState {
    /// Nothing of the operator's may be written to the link.
    pub fn holds(self) -> bool {
        matches!(self, LinkState::Unknown | LinkState::HeldClear)
    }
}

/// Why a link with the switch on came up in the clear, when the app does the
/// encrypting and so knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum HoldReason {
    /// This station holds no key for the other one, or has no usable key.
    NoKey,
    /// The other station did not offer it: an older version, encryption off,
    /// or no key of ours.
    NotOffered,
}

/// Frames that carry what the operator wrote or shares, and so wait on a held
/// link. The handshake, receipts, refusals and cancellations do not.
fn operator_content(t: FrameType) -> bool {
    matches!(
        t,
        FrameType::Chat
            | FrameType::FileOffer
            | FrameType::FileAccept
            | FrameType::FileResumeAt
            | FrameType::QsyPropose
            | FrameType::QsyAnswer
            | FrameType::InfoResponse
            | FrameType::Typing
            | FrameType::Reaction
            | FrameType::Away
            | FrameType::RelayMessage
            | FrameType::PlanPropose
            | FrameType::PlanAnswer
    )
}

pub const APP_NAME: &str = "IonHamChat";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug)]
pub struct SessionConfig {
    pub local_call: String,
    pub peer_call: String,
    pub generation: u64,
    /// The receive folder: published files land here (FIL-04).
    pub files_dir: PathBuf,
    /// Where incoming wire bytes wait (the station's `tmp/`).
    pub tmp_dir: PathBuf,
    /// The largest incoming file, as it lands on disk.
    pub max_file: u64,
    pub chunk: u32,
    pub auto_accept_files: bool,
    /// An unanswered offer is declined `timeout` after this (03: 2 min).
    pub offer_timeout: Duration,
    pub free_space: crate::station::FreeSpace,
    pub hello_timeout: Duration,
    /// The bandwidth's nominal throughput in bytes per second, until the
    /// drain rate is measured (M4 C4).
    pub nominal_bps: f64,
    /// The MCH/1 minor this side announces (`MINOR`; lower only to act as an older peer).
    pub proto_minor: u8,
    /// The capabilities this side announces (`default_capabilities()`).
    pub capabilities: Vec<String>,
    /// This side placed the call (an answering station never marks a ping).
    pub outgoing: bool,
    /// A ping (chat extras): our HELLO lists `PING_MARK` besides `capabilities`.
    pub ping: bool,
    /// Where the link starts: `Plain`, or held until Mercury says.
    pub link: LinkState,
    /// How long Mercury has to say whether the link is encrypted. After that
    /// the link counts as in the clear (still held), so the operator can choose.
    pub link_line_wait: Duration,
    /// This station's key when it signs, and the key held for the peer.
    pub signing: LinkSigning,
    /// Whether and for whom this station passes messages on.
    pub relay: relay::RelaySource,
    /// Encrypt this link in the app, if the peer offers it too: the switch is
    /// on, the modem has no encryption of its own and both keys are held.
    pub seal: Option<SealKeys>,
    /// Why it cannot be offered, for a link that starts `HeldClear`.
    pub hold_reason: Option<HoldReason>,
}

/// A link's signing (sign/1): this station's key when "Sign my messages" is
/// on, and the trusted key held for the peer's callsign, if any.
#[derive(Clone, Default)]
pub struct LinkSigning {
    pub key: Option<PrivateKey>,
    pub peer_key: Option<[u8; 32]>,
}

/// Never the key's bytes: whether it is set, and the peer key's fingerprint.
impl std::fmt::Debug for LinkSigning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinkSigning")
            .field("key", &if self.key.is_some() { "<set>" } else { "<none>" })
            .field("peer_key", &self.peer_key.as_ref().map(crate::crypto::keys::fingerprint))
            .finish()
    }
}

/// This computer's clock as the wire has it.
pub(crate) fn unix_now() -> u32 {
    chrono::Utc::now().timestamp().clamp(0, u32::MAX.into()) as u32
}

/// After DISCONNECTED, the data port is read until quiet this long...
const AFTER_DISCONNECT_QUIET: Duration = Duration::from_millis(200);
/// ...and for no longer than this.
const AFTER_DISCONNECT_MAX: Duration = Duration::from_secs(2);

/// Mercury sends its `ENCRYPTED LINK` / `UNENCRYPTED LINK` line right after `CONNECTED`.
pub const LINK_LINE_WAIT: Duration = Duration::from_secs(15);

/// What this version announces in HELLO: chat, files (`file/2`, M4 C1), QSY
/// and info (M3c B1), the chat extras (minor 3), signed links (minor 4;
/// every station lists it, because checking is always on), relay (minor 5;
/// every station can receive a relayed message, only some pass them on) and
/// planned contacts (minor 7). The old `file`
/// is not announced: no build before M4 could accept a file.
pub fn default_capabilities() -> Vec<String> {
    [
        "chat",
        mch_protocol::CAP_FILE,
        mch_protocol::CAP_QSY,
        mch_protocol::CAP_INFO,
        mch_protocol::CAP_EXTRAS,
        mch_protocol::CAP_SIGN,
        mch_protocol::CAP_RELAY,
        mch_protocol::CAP_PLAN,
    ]
    .iter()
    .map(|c| c.to_string())
    .collect()
}

/// A minor-1 message to or from the peer; each goes on the wire only when
/// its capability was negotiated (M3c B1). The id is the proposal or request
/// id (`ObjectId::ZERO` for an unsolicited info response).
#[derive(Debug, Clone, PartialEq)]
pub enum PeerMsg {
    QsyPropose(ObjectId, QsyPropose),
    QsyAnswer(ObjectId, QsyAnswer),
    InfoRequest(ObjectId, InfoRequest),
    /// Boxed: a station share is large next to the other messages.
    InfoResponse(ObjectId, Box<InfoResponse>),
    /// The chat extras (minor 3, `extras/1`): the peer started writing.
    Typing,
    /// A reaction to the message with this id (`None` takes it back).
    Reaction(ObjectId, Reaction),
    /// The answering station's away message.
    Away(Away),
    /// Planned contacts (minor 7, `plan/1`); the id is the plan's.
    PlanPropose(ObjectId, Proposal),
    PlanAnswer(ObjectId, Answer),
    PlanCancel(ObjectId),
}

impl PeerMsg {
    pub fn ftype(&self) -> FrameType {
        match self {
            PeerMsg::QsyPropose(..) => FrameType::QsyPropose,
            PeerMsg::QsyAnswer(..) => FrameType::QsyAnswer,
            PeerMsg::InfoRequest(..) => FrameType::InfoRequest,
            PeerMsg::InfoResponse(..) => FrameType::InfoResponse,
            PeerMsg::Typing => FrameType::Typing,
            PeerMsg::Reaction(..) => FrameType::Reaction,
            PeerMsg::Away(..) => FrameType::Away,
            PeerMsg::PlanPropose(..) => FrameType::PlanPropose,
            PeerMsg::PlanAnswer(..) => FrameType::PlanAnswer,
            PeerMsg::PlanCancel(..) => FrameType::PlanCancel,
        }
    }

    /// What it is, for the operator.
    pub fn what(&self) -> &'static str {
        match self {
            PeerMsg::QsyPropose(..) => "QSY proposal",
            PeerMsg::QsyAnswer(..) => "QSY answer",
            PeerMsg::InfoRequest(..) => "information request",
            PeerMsg::InfoResponse(..) => "information",
            PeerMsg::Typing => "typing notice",
            PeerMsg::Reaction(..) => "reaction",
            PeerMsg::Away(..) => "away message",
            PeerMsg::PlanPropose(..) => "planned contact",
            PeerMsg::PlanAnswer(..) => "answer to a planned contact",
            PeerMsg::PlanCancel(..) => "cancelled contact",
        }
    }

    pub fn to_frame(&self) -> Result<Frame, ProtocolError> {
        match self {
            PeerMsg::QsyPropose(id, p) => p.to_frame(*id),
            PeerMsg::QsyAnswer(id, a) => a.to_frame(*id),
            PeerMsg::InfoRequest(id, r) => r.to_frame(*id),
            PeerMsg::InfoResponse(id, r) => r.to_frame(*id),
            PeerMsg::Typing => Ok(typing_frame()),
            PeerMsg::Reaction(id, r) => r.to_frame(*id),
            PeerMsg::Away(a) => a.to_frame(),
            PeerMsg::PlanPropose(id, p) => p.to_frame(*id),
            PeerMsg::PlanAnswer(id, a) => Ok(a.to_frame(*id)),
            PeerMsg::PlanCancel(id) => Ok(Frame::empty(FrameType::PlanCancel, *id)),
        }
    }

    /// The message a minor-1 frame carries; `None` for any other type.
    pub fn from_frame(f: &Frame) -> Option<Result<PeerMsg, ProtocolError>> {
        Some(match f.ftype {
            FrameType::QsyPropose => QsyPropose::from_frame(f).map(|p| PeerMsg::QsyPropose(f.id, p)),
            FrameType::QsyAnswer => QsyAnswer::from_frame(f).map(|a| PeerMsg::QsyAnswer(f.id, a)),
            FrameType::InfoRequest => InfoRequest::from_frame(f).map(|r| PeerMsg::InfoRequest(f.id, r)),
            FrameType::InfoResponse => InfoResponse::from_frame(f).map(|r| PeerMsg::InfoResponse(f.id, Box::new(r))),
            FrameType::Typing => Ok(PeerMsg::Typing),
            FrameType::Reaction => Reaction::from_frame(f).map(|r| PeerMsg::Reaction(f.id, r)),
            FrameType::Away => Away::from_frame(f).map(PeerMsg::Away),
            FrameType::PlanPropose => Proposal::from_frame(f).map(|p| PeerMsg::PlanPropose(f.id, p)),
            FrameType::PlanAnswer => Answer::from_frame(f).map(|a| PeerMsg::PlanAnswer(f.id, a)),
            FrameType::PlanCancel => Ok(PeerMsg::PlanCancel(f.id)),
            _ => return None,
        })
    }
}

#[derive(Debug)]
pub enum SessionCommand {
    /// Send (or, with an existing `id`, deliberately retry) a chat message.
    SendChat {
        id: ObjectId,
        text: String,
    },
    /// Offer a prepared file (M4 C2); `id` is the transfer id on the wire.
    SendFile {
        id: ObjectId,
        prepared: Prepared,
    },
    /// Give an incoming offer one more window (once).
    ExtendFile {
        id: ObjectId,
    },
    AcceptFile {
        id: ObjectId,
    },
    RejectFile {
        id: ObjectId,
    },
    CancelFile {
        id: ObjectId,
    },
    /// A minor-1 message; refused (`PeerSendRefused`) when not negotiated.
    Peer(PeerMsg),
    /// The operator chose to send on this link though it is in the clear.
    SendUnencrypted,
    /// The link is about to be disconnected: every file on it, either way,
    /// is cancelled the usual way, so neither side is left with part of one
    /// (audit L2). [`SessionEvent::FilesEnded`] answers once the cancels
    /// have been written.
    EndFiles,
    /// A message to go through a relay was added or approved.
    RelayCheck,
}

/// Inputs from the control plane.
#[derive(Debug, Clone, PartialEq)]
pub enum ModemSignal {
    Buffer(u64),
    Disconnected,
    ControlLost,
    /// `ENCRYPTED LINK` (true) or `UNENCRYPTED LINK`.
    LinkSecurity(bool),
}

#[derive(Debug, Clone, PartialEq)]
pub enum SessionEvent {
    /// `minor` is the peer's; `caps` are ours ∩ the peer's.
    Negotiated {
        peer_app: String,
        peer_version: String,
        minor: u8,
        chunk: u32,
        caps: Vec<String>,
        /// The peer's HELLO `max_file`: the largest file it takes.
        max_file: u64,
        /// The link is a ping (chat extras): a report only, no QSO.
        ping: bool,
        /// The peer passes messages on (`RELAY_ON_MARK` in its HELLO).
        relays: bool,
    },
    ChatSubmitted {
        id: ObjectId,
        at: Instant,
    },
    ChatReceived {
        id: ObjectId,
        text: String,
        duplicate: bool,
    },
    ChatDelivered {
        id: ObjectId,
        at: Instant,
    },
    FileOffered {
        id: ObjectId,
        name: String,
        size: u64,
        wire_size: u64,
        encoding: Option<Encoding>,
    },
    /// The answer to [`SessionCommand::EndFiles`]: no file is moving and
    /// any cancel has been written to the modem.
    FilesEnded,
    /// Cancelled by the operator here (`by_peer` false) or by the peer.
    FileCancelled {
        id: ObjectId,
        by_peer: bool,
    },
    FilePaused {
        id: ObjectId,
    },
    FileSending {
        id: ObjectId,
        sha256: String,
    },
    FileProgress {
        id: ObjectId,
        bytes: u64,
        total: u64,
    },
    FileDelivered {
        id: ObjectId,
    },
    FileReceived {
        id: ObjectId,
        path: PathBuf,
        sha256: String,
    },
    FileRejected {
        id: ObjectId,
        reason: String,
    },
    FileFailed {
        id: ObjectId,
        reason: String,
    },
    PeerError {
        code: String,
        text: String,
    },
    /// A minor-1 message from the peer.
    Peer(PeerMsg),
    /// The link's state: once when the session starts, then on each change.
    Security(LinkState),
    /// Why the link is in the clear, just before the state that says so.
    HoldReason(HoldReason),
    /// The peer's link signature (sign/1), checked against the key held.
    LinkSigned(SignatureCheck),
    /// Relayed messages (relay/1).
    Relay(relay::RelayEvent),
    /// A minor-1 send that never went on the wire.
    PeerSendRefused {
        what: &'static str,
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum SessionEnd {
    Disconnected,
    ControlLost,
    DataLost,
    Protocol(String),
    HelloTimeout,
    CommandsClosed,
    /// Host-side sockets were dropped deliberately (lab fault injection).
    LocalDrop,
}

struct OutFile {
    id: ObjectId,
    prepared: Prepared,
    /// Wire bytes.
    size: u64,
    chunk: usize,
    sent: u64,
    file: Option<tokio::fs::File>,
    state: OutFileState,
    resumed: bool,
}

#[derive(PartialEq, Debug)]
enum OutFileState {
    Offered,
    Sending,
    AwaitingReceipt,
}

struct InFile {
    id: ObjectId,
    name: String,
    /// The file as it lands on disk.
    size: u64,
    wire_size: u64,
    encoding: Option<Encoding>,
    sha256: String,
    /// Wire bytes so far.
    received: u64,
    /// The wire bytes (`tmp_dir`), then the decoded file (`files_dir/.partial`).
    wire: PathBuf,
    out: PathBuf,
    file: Option<tokio::fs::File>,
    accepted: bool,
    deadline: tokio::time::Instant,
    extended: bool,
    /// FILE_END is in; decoding and the hash check run on a blocking task.
    verifying: bool,
    /// The peer cancelled while verifying: discard what the check returns.
    cancelled: bool,
}

/// How long after a write a BUFFER report is trusted to include it.
const REPORT_SETTLE: Duration = Duration::from_millis(250);
/// Safety margin on top of the file and its wire bytes (M4 C3).
const DISK_MARGIN: u64 = 1 << 20;
/// The largest file IonHamChat handles (owner, 24 Nov: no 1 MiB product cap;
/// each receiver sets its own limit). A memory guard, not an airtime rule:
/// files are prepared and compressed in memory. 256 MiB is about a month on
/// air at 100 B/s.
pub const MAX_FILE_CEILING: u64 = 256 << 20;

type Verdict = Result<(), (String, String)>;

pub struct Session<'a> {
    cfg: SessionConfig,
    store: &'a mut Store,
    events: mpsc::UnboundedSender<SessionEvent>,
    decoder: Decoder,
    nonce: ObjectId,
    /// The peer's HELLO nonce: half of what a link signature covers.
    peer_nonce: Option<ObjectId>,
    /// One LINK_SIGNATURE per link.
    link_signature_seen: bool,
    peer_hello_seen: bool,
    /// The link is a ping: we marked it, or the caller did (chat extras).
    ping: bool,
    ack_seen: bool,
    peer_max_chunk: u32,
    peer_info: Option<(String, String, u8)>,
    /// Ours ∩ the peer's, once its HELLO is in.
    caps: Vec<String>,
    q_proto: VecDeque<Frame>,
    q_chat: VecDeque<(ObjectId, Frame)>,
    link: LinkState,
    /// Mercury never said whether the link is encrypted: it is held as clear,
    /// and a line that comes late still settles it.
    link_timed_out: bool,
    /// Frames waiting for a link their content may go on.
    held: VecDeque<Frame>,
    pending_user: VecDeque<SessionCommand>,
    /// `EndFiles` was handled: `FilesEnded` goes once the queue is written.
    files_ended_owed: bool,
    resume_checked: bool,
    /// Set when ABORT goes to the modem: nothing more is written to the
    /// data port, even mid-batch, so no queued chat or file bytes follow
    /// it (audit M12). See [`Session::halt_flag`].
    halted: Arc<AtomicBool>,
    out_file: Option<OutFile>,
    queued_files: VecDeque<(ObjectId, Prepared)>,
    in_file: Option<InFile>,
    /// Outgoing files cancelled after FILE_END went out, with their wire
    /// size: the peer may have saved one before the cancel reached it, and
    /// its receipt then wins.
    cancelled_after_end: VecDeque<(ObjectId, u64)>,
    peer_max_file: u64,
    verify: Option<(ObjectId, oneshot::Receiver<Verdict>)>,
    pacer: Pacer,
    modem_reported: u64,
    written_since_report: u64,
    /// When we last wrote to the data stream: a BUFFER report soon after may
    /// not include it yet (the modem has not read it).
    last_write: Option<std::time::Instant>,
    relay: relay::RelaySide,
    /// The HELLO payload we sent: both are mixed into the link's keys.
    own_hello: Vec<u8>,
    /// Both stations listed seal/1: nothing but the greeting may go, or be
    /// taken, until the link is encrypted.
    sealing: bool,
    handshake: Option<Handshake>,
    /// The encrypted link. Set, what arrives is opened with it.
    sealer: Option<Sealer>,
    /// What we write is encrypted. The answering station's own LINK_KEY still
    /// goes before that.
    tx_sealed: bool,
}

fn proto_err(e: impl std::fmt::Display) -> SessionEnd {
    SessionEnd::Protocol(e.to_string())
}

/// A session whose future was dropped before `run` could clean up (the
/// sockets were dropped, or the station stopped mid-session) still removes
/// the files it holds: nothing waits in tmp/ or `.partial` until the next
/// station selection (audit 2 L6). After `run` these are already taken.
impl Drop for Session<'_> {
    fn drop(&mut self) {
        if let Some(of) = self.out_file.take() {
            let _ = std::fs::remove_file(&of.prepared.path);
        }
        for (_, p) in self.queued_files.drain(..) {
            let _ = std::fs::remove_file(&p.path);
        }
        if let Some(inf) = self.in_file.take() {
            drop(inf.file);
            let _ = std::fs::remove_file(&inf.wire);
            // A check still running writes `out` on its own thread: that
            // stray `.part` goes at the next station selection, as before.
            let _ = std::fs::remove_file(&inf.out);
        }
    }
}

impl<'a> Session<'a> {
    pub fn new(cfg: SessionConfig, store: &'a mut Store, events: mpsc::UnboundedSender<SessionEvent>) -> Self {
        let pacer = Pacer::new(cfg.nominal_bps, cfg.chunk as usize);
        let link = cfg.link;
        let ping = cfg.ping;
        Session {
            link,
            link_timed_out: false,
            held: VecDeque::new(),
            cfg,
            store,
            events,
            decoder: Decoder::new(),
            nonce: ObjectId::random(),
            peer_nonce: None,
            link_signature_seen: false,
            peer_hello_seen: false,
            ping,
            ack_seen: false,
            peer_max_chunk: 0,
            peer_info: None,
            caps: Vec::new(),
            q_proto: VecDeque::new(),
            q_chat: VecDeque::new(),
            pending_user: VecDeque::new(),
            out_file: None,
            queued_files: VecDeque::new(),
            files_ended_owed: false,
            resume_checked: false,
            halted: Arc::new(AtomicBool::new(false)),
            in_file: None,
            cancelled_after_end: VecDeque::new(),
            peer_max_file: 0,
            verify: None,
            pacer,
            modem_reported: 0,
            written_since_report: 0,
            last_write: None,
            relay: Default::default(),
            own_hello: Vec::new(),
            sealing: false,
            handshake: None,
            sealer: None,
            tx_sealed: false,
        }
    }

    /// Whether a frame of this type may cross: minor-0 types always, minor-1
    /// types only with their capability in the negotiated set.
    fn negotiated(&self, t: FrameType) -> bool {
        t.capability().is_none_or(|c| self.caps.iter().any(|n| n == c))
    }

    fn ready(&self) -> bool {
        self.peer_hello_seen && self.ack_seen && (!self.sealing || self.sealer.is_some())
    }

    /// Emit `Negotiated` once both our HELLO was acknowledged and the peer's
    /// HELLO was accepted; user traffic flows only from this point.
    fn maybe_ready(&mut self) {
        if self.ready() {
            if let Some((app, ver, minor)) = self.peer_info.take() {
                self.queue_link_signature();
                self.relay_started();
                let chunk = self.agreed_chunk();
                let caps = self.caps.clone();
                let max_file = self.peer_max_file;
                let ping = self.ping;
                self.emit(SessionEvent::Negotiated {
                    peer_app: app,
                    peer_version: ver,
                    minor,
                    chunk,
                    caps,
                    max_file,
                    ping,
                    relays: self.relay.peer_relays,
                });
            }
        }
    }

    fn emit(&self, e: SessionEvent) {
        let _ = self.events.send(e);
    }

    /// Once, when the link is negotiated: sign it if this station signs and
    /// the peer listed sign/1.
    fn queue_link_signature(&mut self) {
        // An encrypted link was made with both station keys: it already
        // shows who is at each end.
        if self.sealing {
            return;
        }
        let (Some(key), Some(peer_nonce)) = (self.cfg.signing.key.as_ref(), self.peer_nonce) else { return };
        if !self.caps.iter().any(|c| c == mch_protocol::CAP_SIGN) {
            // Said, so "Sign my messages" on does not look like a signed link (audit 2 L4).
            let reason = format!("link not signed: {} does not sign links", self.cfg.peer_call);
            self.emit(SessionEvent::PeerSendRefused { what: "link signature", reason });
            return;
        }
        let m = link_message(&peer_nonce, &self.nonce, &self.cfg.local_call, &self.cfg.peer_call);
        self.q_proto.push_back(link_signature_frame(&sign::sign(key, &[&m])));
    }

    /// The peer's LINK_SIGNATURE: what it signed is our nonce and its own,
    /// its callsign and ours.
    fn on_link_signature(&mut self, f: &Frame) -> Result<(), SessionEnd> {
        if self.link_signature_seen {
            return Err(SessionEnd::Protocol("duplicate LINK_SIGNATURE".into()));
        }
        self.link_signature_seen = true;
        let sig = link_signature(f).map_err(proto_err)?;
        let Some(peer_nonce) = self.peer_nonce else {
            return Err(SessionEnd::Protocol("LINK_SIGNATURE before HELLO".into()));
        };
        let m = link_message(&self.nonce, &peer_nonce, &self.cfg.peer_call, &self.cfg.local_call);
        let check = sign::check(self.cfg.signing.peer_key.as_ref(), &[&m], &sig);
        self.relay.peer_verified = matches!(check, SignatureCheck::Verified { .. });
        self.emit(SessionEvent::LinkSigned(check));
        Ok(())
    }

    /// Both HELLOs are known and both list seal/1. The caller starts.
    fn start_sealing(&mut self, peer_hello: &[u8]) -> Result<(), SessionEnd> {
        let Some(keys) = self.cfg.seal.as_ref() else { return Ok(()) };
        if !self.caps.iter().any(|c| c == mch_protocol::CAP_SEAL) {
            self.emit(SessionEvent::HoldReason(HoldReason::NotOffered));
            self.set_link(LinkState::HeldClear);
            return Ok(());
        }
        self.sealing = true;
        let (us, them) = (self.cfg.local_call.as_str(), self.cfg.peer_call.as_str());
        let caller = self.cfg.outgoing;
        let prologue = if caller {
            link::prologue(us, &self.own_hello, them, peer_hello)
        } else {
            link::prologue(them, peer_hello, us, &self.own_hello)
        };
        let mut hs = Handshake::new(keys, &prologue, caller).map_err(proto_err)?;
        if caller {
            let message = hs.write().map_err(proto_err)?;
            self.q_proto.push_back(link_key_frame(&message));
        }
        self.handshake = Some(hs);
        Ok(())
    }

    /// The peer's message of the key exchange. It fails unless each station
    /// holds the key the other trusts and both saw the same HELLOs.
    fn on_link_key(&mut self, f: &Frame) -> Result<(), SessionEnd> {
        let Some(mut hs) = self.handshake.take() else {
            return Err(SessionEnd::Protocol("LINK_KEY out of turn".into()));
        };
        if let Err(e) = hs.read(&f.payload) {
            self.key_mismatch();
            self.send_error("keys", "the station keys do not match");
            return Err(proto_err(e));
        }
        if !self.cfg.outgoing {
            self.q_proto.push_back(link_key_frame(&hs.write().map_err(proto_err)?));
        }
        self.sealer = Some(hs.finish().map_err(proto_err)?);
        // The answering station's own LINK_KEY goes first (`write_frame`).
        self.tx_sealed = self.cfg.outgoing;
        self.relay.peer_verified = true;
        self.set_link(LinkState::Encrypted);
        self.maybe_ready();
        Ok(())
    }

    /// Said to the operator; the link then ends. Never the clear instead.
    fn key_mismatch(&self) {
        let reason = format!(
            "link with {} ended: encryption is on at both stations, but their keys do not match",
            self.cfg.peer_call
        );
        self.emit(SessionEvent::PeerSendRefused { what: "link encryption", reason });
    }

    fn agreed_chunk(&self) -> u32 {
        self.cfg.chunk.min(self.peer_max_chunk.max(1)).min(mch_protocol::MAX_CHUNK_DATA as u32)
    }

    /// Set it and the session writes nothing more to the data port (M12).
    pub fn halt_flag(&self) -> Arc<AtomicBool> {
        self.halted.clone()
    }

    /// Run until the link ends. The data stream stays owned by the caller.
    pub async fn run<S>(
        mut self,
        data: &mut S,
        cmds: &mut mpsc::Receiver<SessionCommand>,
        modem: &mut mpsc::Receiver<ModemSignal>,
    ) -> SessionEnd
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        let end = self.run_inner(data, cmds, modem).await;
        // Truthful states on any ending: nothing in flight is "delivered".
        let _ = self.store.mark_in_flight_uncertain();
        let resumable = self.can_resume()
            && !self.halted.load(Ordering::SeqCst)
            && matches!(
                end,
                SessionEnd::Disconnected | SessionEnd::ControlLost | SessionEnd::DataLost | SessionEnd::LocalDrop
            );
        self.interrupt_files(resumable).await;
        let _ = self.store.log_event("session", &format!("gen {} ended: {end:?}", self.cfg.generation));
        end
    }

    async fn run_inner<S>(
        &mut self,
        data: &mut S,
        cmds: &mut mpsc::Receiver<SessionCommand>,
        modem: &mut mpsc::Receiver<ModemSignal>,
    ) -> SessionEnd
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        let hello = Hello {
            app: APP_NAME.into(),
            app_version: APP_VERSION.into(),
            proto_minor: self.cfg.proto_minor,
            nonce: self.nonce.to_hex(),
            callsign: self.cfg.local_call.clone(),
            capabilities: {
                let mut caps = self.cfg.capabilities.clone();
                if self.cfg.ping {
                    caps.push(mch_protocol::PING_MARK.into());
                }
                if self.cfg.relay.policy().on && caps.iter().any(|c| c == mch_protocol::CAP_RELAY) {
                    caps.push(mch_protocol::RELAY_ON_MARK.into());
                }
                caps
            },
            max_frame: mch_protocol::MAX_PAYLOAD as u32,
            max_file: self.cfg.max_file,
            max_chunk: self.cfg.chunk,
        };
        match hello.to_frame() {
            Ok(f) => {
                self.own_hello = f.payload.clone();
                self.q_proto.push_back(f)
            }
            Err(e) => return proto_err(e),
        }
        if let Some(why) = self.cfg.hold_reason {
            self.emit(SessionEvent::HoldReason(why));
        }
        self.emit(SessionEvent::Security(self.link));
        let hello_deadline = tokio::time::Instant::now() + self.cfg.hello_timeout;
        let link_deadline = tokio::time::Instant::now() + self.cfg.link_line_wait;
        let mut buf = vec![0u8; 8192];
        let mut cmds_open = true;

        loop {
            // 1. Flush everything that may be written now, highest priority first.
            if let Err(e) = self.flush(data).await {
                return e;
            }
            if std::mem::take(&mut self.files_ended_owed) {
                self.emit(SessionEvent::FilesEnded);
            }

            // 2. Wait for input.
            let ready = self.ready();
            // The app's own key exchange has the HELLO deadline instead.
            let link_open = self.link == LinkState::Unknown && self.cfg.seal.is_none();
            let offer_deadline = self.in_file.as_ref().filter(|i| !i.accepted).map(|i| i.deadline);
            let offer_wait = async move {
                match offer_deadline {
                    Some(d) => tokio::time::sleep_until(d).await,
                    None => std::future::pending::<()>().await,
                }
            };
            let verify = &mut self.verify;
            let verified = async move {
                match verify.as_mut() {
                    Some((_, rx)) => rx.await.unwrap_or(Err(("verify".into(), "the check stopped".into()))),
                    None => std::future::pending().await,
                }
            };
            let hello_wait = async move {
                if ready {
                    std::future::pending::<()>().await
                } else {
                    tokio::time::sleep_until(hello_deadline).await
                }
            };
            let link_wait = async move {
                if link_open {
                    tokio::time::sleep_until(link_deadline).await
                } else {
                    std::future::pending::<()>().await
                }
            };
            tokio::select! {
                biased;
                () = link_wait => {
                    self.link_timed_out = true;
                    self.set_link(LinkState::HeldClear);
                }
                sig = modem.recv() => match sig {
                    Some(ModemSignal::Buffer(n)) => {
                        // A rise is our bytes reaching the modem's queue: they
                        // are no longer in flight. A report may lag our writes
                        // (sent before the modem read them), so only one well
                        // after the last write clears what is in flight.
                        if n > self.modem_reported {
                            self.written_since_report = self.written_since_report.saturating_sub(n - self.modem_reported);
                        }
                        self.modem_reported = n;
                        if self.last_write.is_none_or(|t| t.elapsed() >= REPORT_SETTLE) {
                            self.written_since_report = 0;
                        }
                        self.pacer.observe_buffer(n, std::time::Instant::now());
                    }
                    Some(ModemSignal::Disconnected) => {
                        // DISCONNECTED comes on the control port; the peer's
                        // last frames (a file's cancel, say) may already be
                        // waiting on the data port. Read them first.
                        self.read_what_arrived(data, &mut buf).await;
                        return SessionEnd::Disconnected;
                    }
                    // The modem's word counts only when the modem encrypts.
                    Some(ModemSignal::LinkSecurity(_)) if self.cfg.seal.is_some() || self.cfg.hold_reason.is_some() => {}
                    Some(ModemSignal::LinkSecurity(encrypted)) => {
                        // Only an open question is answered: with the switch
                        // off there is none.
                        if self.link == LinkState::Unknown || (self.link == LinkState::HeldClear && self.link_timed_out) {
                            self.link_timed_out = false;
                            self.set_link(if encrypted { LinkState::Encrypted } else { LinkState::HeldClear });
                        } else if self.link == LinkState::ReleasedClear && self.link_timed_out && encrypted {
                            // The late answer, after the operator chose the clear:
                            // Mercury encrypts after all, shown as it is (audit 2 L7).
                            self.link_timed_out = false;
                            self.set_link(LinkState::Encrypted);
                        }
                    }
                    Some(ModemSignal::ControlLost) | None => return SessionEnd::ControlLost,
                },
                r = data.read(&mut buf) => match r {
                    Ok(0) | Err(_) => return SessionEnd::DataLost,
                    Ok(n) => {
                        if let Err((e, say)) = self.receive(&buf[..n]).await {
                            if say {
                                let _ = self.flush(data).await;
                            }
                            return e;
                        }
                    }
                },
                c = cmds.recv(), if cmds_open => match c {
                    // Before the HELLO exchange no file can be on the link.
                    Some(SessionCommand::EndFiles) if !self.ready() => self.emit(SessionEvent::FilesEnded),
                    Some(c) => if self.ready() { self.on_command(c).await } else { self.pending_user.push_back(c) },
                    None => { cmds_open = false; }
                },
                _ = hello_wait => return SessionEnd::HelloTimeout,
                _ = offer_wait => self.offer_expired().await,
                v = verified => {
                    if let Some((id, _)) = self.verify.take() {
                        self.on_verified(id, v).await;
                    }
                },
                // Re-check pacing periodically when a file is waiting for room.
                _ = tokio::time::sleep(Duration::from_millis(250)), if self.out_file.as_ref().is_some_and(|f| f.state == OutFileState::Sending) => {}
            }
        }
    }

    /// After DISCONNECTED: handle the frames already on the data port, until
    /// it has been quiet for `AFTER_DISCONNECT_QUIET` (at most
    /// `AFTER_DISCONNECT_MAX`). Nothing is written: the link is gone.
    async fn read_what_arrived<S: AsyncRead + Unpin>(&mut self, data: &mut S, buf: &mut [u8]) {
        let end = tokio::time::Instant::now() + AFTER_DISCONNECT_MAX;
        loop {
            let quiet = (tokio::time::Instant::now() + AFTER_DISCONNECT_QUIET).min(end);
            match tokio::time::timeout_at(quiet, data.read(buf)).await {
                Ok(Ok(n)) if n > 0 => {
                    if self.receive(&buf[..n]).await.is_err() {
                        return;
                    }
                }
                _ => return,
            }
        }
    }

    /// Bytes off the data stream: opened if the link is encrypted, then
    /// handled frame by frame. An error's flag: the peer is told why, by a
    /// frame now queued.
    async fn receive(&mut self, bytes: &[u8]) -> Result<(), (SessionEnd, bool)> {
        match self.sealer.as_mut() {
            Some(s) => s.push(bytes),
            None => self.decoder.push(bytes),
        }
        loop {
            match self.decoder.next_frame() {
                Ok(Some(f)) => {
                    let key = f.ftype == FrameType::LinkKey;
                    if let Err(e) = self.on_frame(f).await {
                        return Err((e, key));
                    }
                    if key {
                        // Whatever follows the key exchange is encrypted.
                        let rest = self.decoder.take_rest();
                        if let Some(s) = self.sealer.as_mut() {
                            s.push(&rest);
                        }
                    }
                    continue;
                }
                Ok(None) => {}
                Err(e) => {
                    self.send_error("protocol", &e.to_string());
                    return Err((proto_err(e), true));
                }
            }
            // No whole frame is left: open the next record, if there is one.
            match self.sealer.as_mut().map(Sealer::open) {
                Some(Ok(Some(plain))) => self.decoder.push(&plain),
                Some(Err(e)) => return Err((proto_err(e), false)),
                Some(Ok(None)) | None => return Ok(()),
            }
        }
    }

    fn set_link(&mut self, link: LinkState) {
        self.link = link;
        if !link.holds() {
            // "Is typing" from the hold is stale now (audit 2 L1).
            self.held.retain(|f| f.ftype != FrameType::Typing);
            // Ahead of anything queued since, in the order they were made.
            while let Some(f) = self.held.pop_back() {
                self.q_proto.push_front(f);
            }
        }
        self.emit(SessionEvent::Security(link));
    }

    /// Write the protocol queue, setting operator content aside on a held link.
    async fn flush_proto<S: AsyncWrite + Unpin>(&mut self, data: &mut S) -> Result<(), SessionEnd> {
        while let Some(mut f) = self.q_proto.pop_front() {
            if self.link.holds() && operator_content(f.ftype) {
                self.held.push_back(f);
            } else {
                plan::stamp(&mut f, unix_now());
                self.write_frame(data, &f).await?;
            }
        }
        Ok(())
    }

    /// Drop a held frame that has not gone out; true if there was one.
    fn unhold(&mut self, id: ObjectId, t: FrameType) -> bool {
        let before = self.held.len();
        self.held.retain(|f| !(f.id == id && f.ftype == t));
        self.held.len() != before
    }

    fn send_error(&mut self, code: &str, text: &str) {
        if let Ok(f) = Reason::new(code, text).to_frame(FrameType::Error, ObjectId::ZERO) {
            self.q_proto.push_back(f);
        }
    }

    async fn write_frame<S: AsyncWrite + Unpin>(&mut self, data: &mut S, f: &Frame) -> Result<(), SessionEnd> {
        if self.halted.load(Ordering::SeqCst) {
            return Ok(());
        }
        let mut bytes = encode(f).map_err(proto_err)?;
        if let Some(sealer) = self.sealer.as_mut().filter(|_| self.tx_sealed) {
            bytes = sealer.seal(&bytes).map_err(proto_err)?;
        } else if self.sealing
            && !matches!(f.ftype, FrameType::Hello | FrameType::HelloAck | FrameType::LinkKey | FrameType::Error)
        {
            // Never reached: the queue holds nothing else until the link is
            // encrypted. If it ever were, the link ends rather than leak.
            return Err(SessionEnd::Protocol(format!("{:?} would have gone in the clear", f.ftype)));
        }
        if f.ftype == FrameType::LinkKey && self.sealer.is_some() {
            self.tx_sealed = true;
        }
        data.write_all(&bytes).await.map_err(|_| SessionEnd::DataLost)?;
        self.written_since_report += bytes.len() as u64;
        self.last_write = Some(std::time::Instant::now());
        Ok(())
    }

    async fn flush<S: AsyncWrite + Unpin>(&mut self, data: &mut S) -> Result<(), SessionEnd> {
        if self.halted.load(Ordering::SeqCst) {
            return Ok(());
        }
        self.flush_proto(data).await?;
        if !self.ready() {
            return Ok(());
        }
        if !self.resume_checked && !self.link.holds() {
            self.resume_checked = true;
            self.resume_outgoing().await;
            self.flush_proto(data).await?;
        }
        while let Some(c) = self.pending_user.pop_front() {
            self.on_command(c).await;
            self.flush_proto(data).await?;
        }
        // On a held link chat stays queued, and no file bytes move.
        if self.link.holds() {
            return Ok(());
        }
        while let Some((id, f)) = self.q_chat.pop_front() {
            // ABORT came during the last write: nothing more is written, so
            // this one stays queued for a later link (audit 2 L3).
            if self.halted.load(Ordering::SeqCst) {
                self.q_chat.push_front((id, f));
                break;
            }
            let peer = self.cfg.peer_call.clone();
            let _ = self.store.set_out_state(&peer, &id.0, OutState::Submitting, Some(self.cfg.generation));
            self.write_frame(data, &f).await?;
            let _ = self.store.set_out_state(&peer, &id.0, OutState::AwaitingReceipt, None);
            self.emit(SessionEvent::ChatSubmitted { id, at: Instant::now() });
        }
        self.flush_relay(data).await?;
        // File chunks only while the queue holds under ~12 s of airtime (M4
        // C4), and only when no chat/protocol frame is waiting.
        loop {
            // ABORT came during the last write: the rest was not sent.
            if self.halted.load(Ordering::SeqCst) {
                break;
            }
            let est = self.modem_reported + self.written_since_report;
            let Some(of) = self.out_file.as_mut() else { break };
            if of.state != OutFileState::Sending || !self.pacer.may_send(est) {
                break;
            }
            let id = of.id;
            if of.sent >= of.size {
                of.state = OutFileState::AwaitingReceipt;
                let sent = of.sent;
                let f = Frame::empty(FrameType::FileEnd, id);
                self.write_frame(data, &f).await?;
                let _ = self.store.transfer_set_state(Direction::Out, &id.0, TransferState::Sending, sent, None);
                break;
            }
            let want = (of.size - of.sent).min(self.pacer.chunk_size().min(of.chunk) as u64) as usize;
            let mut chunk = vec![0u8; want];
            let file = of.file.as_mut().expect("open while sending");
            if file.read_exact(&mut chunk).await.is_err() {
                let id = of.id;
                self.fail_out_file(id, "local file read failed");
                self.start_next_file().await;
                break;
            }
            let offset = of.sent;
            of.sent += want as u64;
            let (sent, size) = (of.sent, of.size);
            let f = chunk_frame(id, offset, &chunk).map_err(proto_err)?;
            self.write_frame(data, &f).await?;
            self.emit(SessionEvent::FileProgress { id, bytes: sent, total: size });
        }
        Ok(())
    }

    fn fail_out_file(&mut self, id: ObjectId, reason: &str) {
        if let Ok(f) = Reason::new("sender_error", reason).to_frame(FrameType::FileCancel, id) {
            self.q_proto.push_back(f);
        }
        if let Some(of) = self.out_file.take() {
            let _ = self.store.transfer_set_state(Direction::Out, &id.0, TransferState::Failed, of.sent, Some(reason));
            let _ = std::fs::remove_file(&of.prepared.path);
        }
        self.emit(SessionEvent::FileFailed { id, reason: reason.into() });
    }

    /// The outgoing transfer ended (receipt, reject, cancel): its prepared
    /// file goes, and the next one is offered.
    async fn end_out_file(&mut self, state: TransferState, reason: Option<&str>) {
        if let Some(of) = self.out_file.take() {
            let _ = self.store.transfer_set_state(Direction::Out, &of.id.0, state, of.sent, reason);
            let _ = tokio::fs::remove_file(&of.prepared.path).await;
        }
        self.start_next_file().await;
    }

    async fn on_command(&mut self, c: SessionCommand) {
        match c {
            SessionCommand::SendChat { id, text } => {
                let peer = self.cfg.peer_call.clone();
                if self.store.out_state(&peer, &id.0).ok().flatten().is_none()
                    && self.store.insert_outgoing(&peer, &id.0, &text).is_err()
                {
                    return;
                }
                match chat_frame(id, &text) {
                    Ok(f) => self.q_chat.push_back((id, f)),
                    Err(_) => {
                        let _ = self.store.set_out_state(&peer, &id.0, OutState::Failed, None);
                    }
                }
            }
            SessionCommand::SendFile { id, prepared } => {
                let refusal = if !self.negotiated(FrameType::FileOffer) {
                    Some("not supported by this station")
                } else if prepared.size > MAX_FILE_CEILING
                    || (self.peer_max_file > 0 && prepared.size > self.peer_max_file)
                {
                    Some("too large")
                } else {
                    None
                };
                if let Some(reason) = refusal {
                    let _ = tokio::fs::remove_file(&prepared.path).await;
                    self.emit(SessionEvent::FileRejected { id, reason: reason.into() });
                    return;
                }
                self.queued_files.push_back((id, prepared));
                self.start_next_file().await;
            }
            SessionCommand::AcceptFile { id } => self.accept_in_file(id).await,
            SessionCommand::RejectFile { id } => self.reject_in_file(id, "declined").await,
            SessionCommand::ExtendFile { id } => {
                let window = self.cfg.offer_timeout;
                if let Some(inf) = self.in_file.as_mut().filter(|i| i.id == id && !i.accepted && !i.extended) {
                    inf.extended = true;
                    inf.deadline += window;
                }
            }
            SessionCommand::CancelFile { id } => {
                let cancel = || Reason::new("user", "cancelled").to_frame(FrameType::FileCancel, id).ok();
                if let Some(of) = self.out_file.as_ref().filter(|f| f.id == id) {
                    if of.state == OutFileState::AwaitingReceipt {
                        if self.cancelled_after_end.len() >= 8 {
                            self.cancelled_after_end.pop_front();
                        }
                        self.cancelled_after_end.push_back((id, of.sent));
                    }
                    // An offer still held was never seen: nothing to cancel there.
                    if let Some(f) = cancel().filter(|_| !self.unhold(id, FrameType::FileOffer)) {
                        self.q_proto.push_back(f);
                    }
                    self.end_out_file(TransferState::Cancelled, Some("user")).await;
                    self.emit(SessionEvent::FileCancelled { id, by_peer: false });
                } else if let Some(i) = self.queued_files.iter().position(|(q, _)| *q == id) {
                    if let Some((_, p)) = self.queued_files.remove(i) {
                        let _ = tokio::fs::remove_file(&p.path).await;
                    }
                    self.emit(SessionEvent::FileCancelled { id, by_peer: false });
                } else if self.in_file.as_ref().is_some_and(|i| i.id == id) {
                    if let Some(f) = cancel() {
                        self.q_proto.push_back(f);
                    }
                    self.cancel_in_file(id, false).await;
                }
            }
            SessionCommand::EndFiles => {
                let mut ids: Vec<ObjectId> = self.queued_files.iter().map(|(id, _)| *id).collect();
                ids.extend(self.out_file.as_ref().map(|f| f.id));
                ids.extend(self.in_file.as_ref().map(|f| f.id));
                for id in ids {
                    Box::pin(self.on_command(SessionCommand::CancelFile { id })).await;
                }
                self.relay.stopped = true;
                self.files_ended_owed = true;
            }
            SessionCommand::RelayCheck => self.relay.check = true,
            SessionCommand::SendUnencrypted => {
                if self.link == LinkState::HeldClear {
                    self.set_link(LinkState::ReleasedClear);
                }
            }
            SessionCommand::Peer(m) => {
                let what = m.what();
                if !self.negotiated(m.ftype()) {
                    let reason = "not supported by this station".to_string();
                    self.emit(SessionEvent::PeerSendRefused { what, reason });
                    return;
                }
                match m.to_frame() {
                    Ok(f) => self.q_proto.push_back(f),
                    Err(e) => self.emit(SessionEvent::PeerSendRefused { what, reason: e.to_string() }),
                }
            }
        }
    }

    /// Offer the next queued file, unless one is going either way: one
    /// transfer at a time per session (M4 C2).
    async fn start_next_file(&mut self) {
        if self.out_file.is_some() || self.in_file.is_some() {
            return;
        }
        let Some((id, p)) = self.queued_files.pop_front() else { return };
        let offer = FileOffer {
            name: p.name.clone(),
            size: p.size,
            sha256: p.sha256.clone(),
            mime: p.mime.clone(),
            encoding: p.encoding,
            wire_size: p.wire_size,
        };
        let frame = match offer.to_frame(id) {
            Ok(f) => f,
            Err(e) => {
                let _ = tokio::fs::remove_file(&p.path).await;
                self.emit(SessionEvent::FileFailed { id, reason: format!("the offer is invalid: {e}") });
                return;
            }
        };
        let row = TransferRow {
            id: id.0,
            direction: Direction::Out,
            peer: self.cfg.peer_call.clone(),
            session_id: None,
            original_name: p.name.clone(),
            saved_name: None,
            size: p.size,
            wire_size: p.wire_size,
            sha256: p.sha256.clone(),
            encoding: p.encoding.map(|_| "zstd".to_string()),
            state: TransferState::Offered,
            bytes_done: 0,
            reason: None,
            created_utc: String::new(),
            updated_utc: String::new(),
            saved_path: None,
        };
        let _ = self.store.transfer_upsert(&row);
        self.q_proto.push_back(frame);
        let sha256 = p.sha256.clone();
        let size = p.wire_size;
        let resumed = p.path == resume::path(&self.cfg.tmp_dir, Direction::Out, id);
        self.out_file = Some(OutFile {
            id,
            prepared: p,
            size,
            chunk: 0,
            sent: 0,
            file: None,
            state: OutFileState::Offered,
            resumed,
        });
        self.emit(SessionEvent::FileSending { id, sha256 });
    }

    async fn on_frame(&mut self, f: Frame) -> Result<(), SessionEnd> {
        let peer = self.cfg.peer_call.clone();
        match f.ftype {
            FrameType::Hello => {
                if self.peer_hello_seen {
                    return Err(SessionEnd::Protocol("duplicate HELLO".into()));
                }
                let h = Hello::from_frame(&f).map_err(proto_err)?;
                if !h.callsign.eq_ignore_ascii_case(&self.cfg.peer_call) {
                    self.send_error("identity", "HELLO callsign does not match CONNECTED endpoint");
                    return Err(SessionEnd::Protocol(format!(
                        "peer HELLO callsign {} != CONNECTED peer {}",
                        h.callsign, self.cfg.peer_call
                    )));
                }
                if h.capabilities.iter().any(|c| c == mch_protocol::PING_MARK) {
                    if self.cfg.outgoing {
                        return Err(SessionEnd::Protocol("ping marker from the answering station".into()));
                    }
                    self.ping = true;
                }
                self.relay.peer_relays = h.capabilities.iter().any(|c| c == mch_protocol::RELAY_ON_MARK);
                self.peer_hello_seen = true;
                self.peer_nonce = ObjectId::from_hex(&h.nonce);
                self.peer_max_chunk = h.max_chunk;
                self.peer_max_file = h.max_file;
                let caps: Vec<String> =
                    self.cfg.capabilities.iter().filter(|c| h.capabilities.contains(c)).cloned().collect();
                self.caps = caps.clone();
                let minor = self.cfg.proto_minor.min(h.proto_minor);
                let ack = HelloAck { nonce: h.nonce.clone(), major: 1, minor, capabilities: caps };
                let frame = if self.caps.iter().any(|c| c == mch_protocol::CAP_COMPACT_HELLO_ACK) {
                    ack.to_compact_frame()
                } else {
                    ack.to_frame()
                };
                self.q_proto.push_back(frame.map_err(proto_err)?);
                let chunk = self.agreed_chunk();
                self.decoder.set_chunk_limit(chunk as usize);
                self.peer_info = Some((h.app, h.app_version, h.proto_minor));
                self.start_sealing(&f.payload)?;
                self.maybe_ready();
            }
            FrameType::HelloAck => {
                let a = if f.payload.len() == HelloAck::COMPACT_LEN
                    && self.caps.iter().any(|c| c == mch_protocol::CAP_COMPACT_HELLO_ACK)
                {
                    HelloAck::from_compact_frame(&f)
                } else {
                    HelloAck::from_frame(&f)
                }
                .map_err(proto_err)?;
                if a.nonce != self.nonce.to_hex() || a.major != 1 {
                    return Err(SessionEnd::Protocol("HELLO_ACK nonce/version mismatch".into()));
                }
                self.ack_seen = true;
                self.maybe_ready();
            }
            FrameType::LinkKey => self.on_link_key(&f)?,
            // The answering station could not take our key.
            FrameType::Error if self.sealing && Reason::from_frame(&f).is_ok_and(|r| r.code == "keys") => {
                self.key_mismatch();
                return Err(proto_err(link::LinkCryptoError::Handshake));
            }
            _ if !self.ready() => {
                return Err(SessionEnd::Protocol(format!("{:?} before negotiation completed", f.ftype)));
            }
            FrameType::Chat => {
                let text = chat_text(&f).map_err(proto_err)?;
                // Durable store (with dedup key) strictly before the receipt.
                let stored = self
                    .store
                    .store_incoming_chat(&peer, &f.id.0, &text, self.cfg.generation)
                    .map_err(|e| SessionEnd::Protocol(format!("storage failed, no receipt: {e}")))?;
                self.q_proto.push_back(Frame::empty(FrameType::ChatReceipt, f.id));
                self.emit(SessionEvent::ChatReceived { id: f.id, text, duplicate: stored == Stored::Duplicate });
            }
            FrameType::ChatReceipt => {
                if self.store.out_state(&peer, &f.id.0).ok().flatten().is_some() {
                    let _ = self.store.set_out_state(&peer, &f.id.0, OutState::Delivered, None);
                    self.emit(SessionEvent::ChatDelivered { id: f.id, at: Instant::now() });
                } else {
                    let _ = self.store.log_event("protocol", &format!("receipt for unknown message {}", f.id));
                }
            }
            // Files need file/2 (M4 C1); without it the frame ends the session.
            FrameType::FileOffer
            | FrameType::FileAccept
            | FrameType::FileResumeAt
            | FrameType::FileReject
            | FrameType::FileChunk
            | FrameType::FileEnd
            | FrameType::FileReceipt
            | FrameType::FileCancel
                if !self.negotiated(f.ftype) =>
            {
                return Err(SessionEnd::Protocol(format!("{:?} frame without its negotiated capability", f.ftype)));
            }
            FrameType::FileOffer => self.on_offer(&f).await?,
            FrameType::FileAccept => {
                let accept = FileAccept::from_frame(&f).map_err(proto_err)?;
                self.accept_outgoing(f.id, accept.chunk, 0, false).await?;
            }
            FrameType::FileResumeAt => {
                let accept = FileResumeAt::from_frame(&f).map_err(proto_err)?;
                self.accept_outgoing(f.id, accept.chunk, accept.offset, true).await?;
            }
            FrameType::FileReject => {
                let r = Reason::from_frame(&f).map_err(proto_err)?;
                let paused = r.code == "busy" && self.pause_resumed_offer(f.id).await;
                if paused {
                    self.emit(SessionEvent::FilePaused { id: f.id });
                } else if self.out_file.as_ref().is_some_and(|o| o.id == f.id) {
                    self.end_out_file(TransferState::Rejected, Some(&r.code)).await;
                    self.emit(SessionEvent::FileRejected { id: f.id, reason: r.code.clone() });
                }
            }
            FrameType::FileReceipt => {
                if self.out_file.as_ref().is_some_and(|o| {
                    o.id == f.id
                        && (o.state == OutFileState::AwaitingReceipt || o.resumed && o.state == OutFileState::Offered)
                }) {
                    if let Some(of) = self.out_file.as_mut() {
                        of.sent = of.size;
                    }
                    self.end_out_file(TransferState::Complete, None).await;
                    self.emit(SessionEvent::FileDelivered { id: f.id });
                } else if let Some(i) = self.cancelled_after_end.iter().position(|(c, _)| *c == f.id) {
                    // Our cancel came too late: the peer has the file.
                    let (_, sent) = self.cancelled_after_end.remove(i).expect("found");
                    let _ = self.store.transfer_set_state(Direction::Out, &f.id.0, TransferState::Complete, sent, None);
                    self.emit(SessionEvent::FileDelivered { id: f.id });
                } else {
                    let _ = self.store.log_event("protocol", &format!("unexpected FILE_RECEIPT {}", f.id));
                }
            }
            FrameType::FileChunk => self.on_chunk(&f).await?,
            FrameType::FileEnd => self.on_file_end(f.id).await?,
            FrameType::FileCancel => {
                let r = Reason::from_frame(&f).map_err(proto_err)?;
                if self.in_file.as_ref().is_some_and(|i| i.id == f.id) {
                    self.cancel_in_file(f.id, true).await;
                } else if self.out_file.as_ref().is_some_and(|o| o.id == f.id) {
                    if r.code == "user" {
                        self.end_out_file(TransferState::Cancelled, Some("user")).await;
                        self.emit(SessionEvent::FileCancelled { id: f.id, by_peer: true });
                    } else {
                        let reason = format!("receiver: {}: {}", r.code, r.text);
                        self.end_out_file(TransferState::Failed, Some(&r.code)).await;
                        self.emit(SessionEvent::FileFailed { id: f.id, reason });
                    }
                }
            }
            FrameType::LinkSignature if !self.negotiated(f.ftype) => {
                return Err(SessionEnd::Protocol(format!("{:?} frame without its negotiated capability", f.ftype)));
            }
            FrameType::LinkSignature => self.on_link_signature(&f)?,
            FrameType::RelayMessage | FrameType::RelayAnswer | FrameType::RelayStatus if !self.negotiated(f.ftype) => {
                return Err(SessionEnd::Protocol(format!("{:?} frame without its negotiated capability", f.ftype)));
            }
            FrameType::RelayMessage => self.on_relay_message(&f)?,
            FrameType::RelayAnswer => self.on_relay_answer(&f)?,
            FrameType::RelayStatus => self.on_relay_status(&f)?,
            FrameType::Error => {
                let r = Reason::from_frame(&f).map_err(proto_err)?;
                self.emit(SessionEvent::PeerError { code: r.code, text: r.text });
            }
            // A minor-1, minor-3 or minor-7 type without its negotiated capability ends the session (B1).
            FrameType::QsyPropose
            | FrameType::QsyAnswer
            | FrameType::InfoRequest
            | FrameType::InfoResponse
            | FrameType::Typing
            | FrameType::Reaction
            | FrameType::Away
            | FrameType::PlanPropose
            | FrameType::PlanAnswer
            | FrameType::PlanCancel => {
                if !self.negotiated(f.ftype) {
                    return Err(SessionEnd::Protocol(format!("{:?} frame without its negotiated capability", f.ftype)));
                }
                if let Some(m) = PeerMsg::from_frame(&f) {
                    self.emit(SessionEvent::Peer(m.map_err(proto_err)?));
                }
            }
        }
        Ok(())
    }

    async fn on_offer(&mut self, f: &Frame) -> Result<(), SessionEnd> {
        let mut o = FileOffer::from_frame(f).map_err(proto_err)?;
        o.name = display_name(&o.name);
        if self.can_resume() && self.resume_incoming(f.id, &o).await {
            return Ok(());
        }
        // A transfer id we already hold (from any station, either way) is
        // refused, and its record is left alone: ids travel in the clear and
        // could be reused, and one of our own sends must never be touched.
        let held = [Direction::In, Direction::Out]
            .into_iter()
            .any(|dir| self.store.transfer(dir, &f.id.0).ok().flatten().is_some());
        if held {
            self.send_reject(f.id, "duplicate");
            let _ = self.store.log_event("file", &format!("offer reuses transfer id {}", f.id));
            return Ok(());
        }
        let row = TransferRow {
            id: f.id.0,
            direction: Direction::In,
            peer: self.cfg.peer_call.clone(),
            session_id: None,
            original_name: o.name.clone(),
            saved_name: None,
            size: o.size,
            wire_size: o.wire_size,
            sha256: o.sha256.clone(),
            encoding: o.encoding.map(|_| "zstd".to_string()),
            state: TransferState::Offered,
            bytes_done: 0,
            reason: None,
            created_utc: String::new(),
            updated_utc: String::new(),
            saved_path: None,
        };
        let _ = self.store.transfer_upsert(&row);
        // Refused before the operator sees it (M4 C3).
        let free = self.cfg.free_space.of(&self.cfg.files_dir);
        // One transfer at a time. Offers that crossed on the air: the larger
        // transfer id goes, on both sides, and the other is refused as busy.
        let ours_goes = self.out_file.as_ref().is_some_and(|o| o.state != OutFileState::Offered || o.id.0 > f.id.0);
        let refusal = if self.in_file.is_some() || ours_goes {
            Some("busy")
        } else if o.size == 0 {
            Some("empty") // not "too large" (audit 2 L5)
        } else if o.size > self.cfg.max_file.min(MAX_FILE_CEILING) {
            Some("too large")
        } else if !self.cfg.files_dir.is_dir() {
            Some("no folder")
        } else if !can_write(&self.cfg.files_dir.join(".partial"), f.id) {
            Some("write failed")
        } else if free.map_or(true, |n| n < o.size.saturating_add(o.wire_size).saturating_add(DISK_MARGIN)) {
            Some("no space")
        } else {
            None
        };
        if let Some(code) = refusal {
            self.send_reject(f.id, code);
            let _ = self.store.transfer_set_state(Direction::In, &f.id.0, TransferState::Rejected, 0, Some(code));
            let _ = self.store.transfers_prune_refused(REFUSED_OFFERS_KEPT);
            // The operator here sees what was declined for them, and why.
            self.emit(SessionEvent::FileRejected { id: f.id, reason: code.into() });
            return Ok(());
        }
        self.in_file = Some(InFile {
            id: f.id,
            name: o.name.clone(),
            size: o.size,
            wire_size: o.wire_size,
            encoding: o.encoding,
            sha256: o.sha256,
            received: 0,
            wire: self.cfg.tmp_dir.join(format!("{}.wire", f.id)),
            out: self.cfg.files_dir.join(".partial").join(format!("{}.part", f.id)),
            file: None,
            accepted: false,
            deadline: tokio::time::Instant::now() + self.cfg.offer_timeout,
            extended: false,
            verifying: false,
            cancelled: false,
        });
        self.emit(SessionEvent::FileOffered {
            id: f.id,
            name: o.name,
            size: o.size,
            wire_size: o.wire_size,
            encoding: o.encoding,
        });
        if self.cfg.auto_accept_files {
            self.accept_in_file(f.id).await;
        }
        Ok(())
    }

    fn send_reject(&mut self, id: ObjectId, code: &str) {
        if let Ok(fr) = Reason::new(code, code).to_frame(FrameType::FileReject, id) {
            self.q_proto.push_back(fr);
        }
    }

    async fn accept_in_file(&mut self, id: ObjectId) {
        let chunk = self.agreed_chunk();
        let tmp = self.cfg.tmp_dir.clone();
        let Some(inf) = self.in_file.as_mut().filter(|i| i.id == id && !i.accepted) else { return };
        let opened = async {
            tokio::fs::create_dir_all(&tmp).await?;
            tokio::fs::OpenOptions::new().write(true).create_new(true).open(&inf.wire).await
        }
        .await;
        match opened {
            Ok(file) => {
                inf.file = Some(file);
                inf.accepted = true;
                if let Ok(fr) = (FileAccept { chunk }).to_frame(id) {
                    self.q_proto.push_back(fr);
                }
                let _ = self.store.transfer_set_state(Direction::In, &id.0, TransferState::Receiving, 0, None);
            }
            Err(e) => {
                tracing::warn!("cannot create the file's temp file: {e}");
                // Recorded apart from an offer refused as "write failed":
                // this one was accepted, so its record is never pruned.
                self.reject_in_file_as(id, "write failed", "accept failed").await;
            }
        }
    }

    /// Our operator declined, the window ran out, or the file can't be stored.
    async fn reject_in_file(&mut self, id: ObjectId, code: &str) {
        self.reject_in_file_as(id, code, code).await;
    }

    /// [`Self::reject_in_file`], with `detail` kept in this station's record.
    async fn reject_in_file_as(&mut self, id: ObjectId, code: &str, detail: &str) {
        if let Some(inf) = self.in_file.take_if(|i| i.id == id && !i.verifying) {
            drop(inf.file);
            let _ = tokio::fs::remove_file(&inf.wire).await;
            self.send_reject(id, code);
            let _ = self.store.transfer_set_state(Direction::In, &id.0, TransferState::Rejected, 0, Some(detail));
            self.emit(SessionEvent::FileRejected { id, reason: code.into() });
        }
        self.start_next_file().await;
    }

    async fn offer_expired(&mut self) {
        let now = tokio::time::Instant::now();
        if let Some(id) = self.in_file.as_ref().filter(|i| !i.accepted && now >= i.deadline).map(|i| i.id) {
            self.reject_in_file(id, "timeout").await;
        }
    }

    /// Cancelled here or by the peer. While the check runs, its result is
    /// discarded when it returns: nothing is published, no receipt (M4).
    async fn cancel_in_file(&mut self, id: ObjectId, by_peer: bool) {
        self.unhold(id, FrameType::FileAccept);
        self.unhold(id, FrameType::FileResumeAt);
        let Some(inf) = self.in_file.as_mut().filter(|i| i.id == id) else { return };
        let received = inf.received;
        if inf.verifying {
            inf.cancelled = true;
        } else if let Some(inf) = self.in_file.take() {
            drop(inf.file);
            let _ = tokio::fs::remove_file(&inf.wire).await;
            let _ = tokio::fs::remove_file(&inf.out).await;
        }
        let code = if by_peer { "peer" } else { "user" };
        let _ = self.store.transfer_set_state(Direction::In, &id.0, TransferState::Cancelled, received, Some(code));
        self.emit(SessionEvent::FileCancelled { id, by_peer });
        self.start_next_file().await;
    }

    async fn abort_in_file(&mut self, id: ObjectId, code: &str, why: &str) {
        if let Some(inf) = self.in_file.take() {
            drop(inf.file);
            let _ = tokio::fs::remove_file(&inf.wire).await;
            let _ = tokio::fs::remove_file(&inf.out).await;
            let _ =
                self.store.transfer_set_state(Direction::In, &id.0, TransferState::Failed, inf.received, Some(code));
        }
        if let Ok(fr) = Reason::new(code, why).to_frame(FrameType::FileCancel, id) {
            self.q_proto.push_back(fr);
        }
        self.emit(SessionEvent::FileFailed { id, reason: format!("{code}: {why}") });
        self.start_next_file().await;
    }

    async fn on_chunk(&mut self, f: &Frame) -> Result<(), SessionEnd> {
        let (off, bytes) = parse_chunk(f).map_err(proto_err)?;
        let Some(inf) = self.in_file.as_mut().filter(|i| i.id == f.id && i.accepted && !i.verifying) else {
            // Chunks already queued in the modem after a cancel are discarded.
            let _ = self.store.log_event("file", &format!("discarded chunk for inactive transfer {}", f.id));
            return Ok(());
        };
        if off != inf.received || inf.received + bytes.len() as u64 > inf.wire_size {
            let why =
                format!("offset {off} len {} at received {} wire size {}", bytes.len(), inf.received, inf.wire_size);
            self.abort_in_file(f.id, "bad_offset", &why).await;
            return Ok(());
        }
        let file = inf.file.as_mut().unwrap();
        if file.write_all(bytes).await.is_err() {
            self.abort_in_file(f.id, "disk", "write failed").await;
            return Ok(());
        }
        inf.received += bytes.len() as u64;
        let (received, total) = (inf.received, inf.wire_size);
        self.emit(SessionEvent::FileProgress { id: f.id, bytes: received, total });
        Ok(())
    }

    /// All wire bytes are in: decode and check them off the session task.
    async fn on_file_end(&mut self, id: ObjectId) -> Result<(), SessionEnd> {
        let Some(inf) = self.in_file.as_mut().filter(|i| i.id == id && i.accepted && !i.verifying) else {
            return Ok(());
        };
        let flushed = match inf.file.take() {
            Some(file) => file.sync_all().await,
            None => Ok(()),
        };
        let (received, wire_size) = (inf.received, inf.wire_size);
        if flushed.is_err() {
            self.abort_in_file(id, "disk", "fsync failed").await;
            return Ok(());
        }
        if received != wire_size {
            self.abort_in_file(id, "short", &format!("received {received} of {wire_size}")).await;
            return Ok(());
        }
        inf.verifying = true;
        let (wire, out, encoding, size, sha) =
            (inf.wire.clone(), inf.out.clone(), inf.encoding, inf.size, inf.sha256.clone());
        let _ = self.store.transfer_set_state(Direction::In, &id.0, TransferState::Verifying, received, None);
        let (tx, rx) = oneshot::channel();
        tokio::task::spawn_blocking(move || {
            let _ = tx.send(verify_file(&wire, &out, encoding, size, &sha));
        });
        self.verify = Some((id, rx));
        Ok(())
    }

    /// The check is back: publish, store completion, and only then
    /// FILE_RECEIPT. Then a waiting outgoing file may go.
    async fn on_verified(&mut self, id: ObjectId, verdict: Verdict) {
        self.publish_verified(id, verdict).await;
        self.start_next_file().await;
    }

    /// All of it came, but it could not be kept: recorded, and the sender,
    /// which waits for a receipt, is told.
    fn not_received(&mut self, id: ObjectId, received: u64, code: &str, why: &str) {
        let _ = self.store.transfer_set_state(Direction::In, &id.0, TransferState::Failed, received, Some(code));
        if let Ok(fr) = Reason::new(code, why).to_frame(FrameType::FileCancel, id) {
            self.q_proto.push_back(fr);
        }
        self.emit(SessionEvent::FileFailed { id, reason: format!("{code}: {why}") });
    }

    async fn publish_verified(&mut self, id: ObjectId, verdict: Verdict) {
        let Some(inf) = self.in_file.take_if(|i| i.id == id) else { return };
        let _ = tokio::fs::remove_file(&inf.wire).await;
        if inf.cancelled {
            let _ = tokio::fs::remove_file(&inf.out).await;
            return;
        }
        if let Err((code, why)) = verdict {
            let _ = tokio::fs::remove_file(&inf.out).await;
            self.not_received(id, inf.received, &code, &why);
            return;
        }
        let (part, dir, name) = (inf.out.clone(), self.cfg.files_dir.clone(), sanitize_name(&inf.name));
        let published = tokio::task::spawn_blocking(move || publish(&part, &dir, &name))
            .await
            .unwrap_or_else(|e| Err(std::io::Error::other(e)));
        let target = match published {
            Ok(target) => target,
            Err(e) => {
                let _ = tokio::fs::remove_file(&inf.out).await;
                self.not_received(id, inf.received, "write failed", &e.to_string());
                return;
            }
        };
        // The rename itself on disk too, before completion is recorded.
        #[cfg(unix)]
        if let Ok(d) = std::fs::File::open(&self.cfg.files_dir) {
            let _ = d.sync_all();
        }
        let saved = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let path_s = target.to_string_lossy().into_owned();
        // Completion is stored before FILE_RECEIPT is sent (FIL-03).
        if let Err(e) = self.store.transfer_complete(Direction::In, &id.0, Some((&saved, &path_s))) {
            let _ = tokio::fs::remove_file(&target).await;
            self.not_received(id, inf.received, "write failed", &e.to_string());
            return;
        }
        self.q_proto.push_back(Frame::empty(FrameType::FileReceipt, id));
        self.emit(SessionEvent::FileReceived { id, path: target, sha256: inf.sha256 });
    }
}

/// How many automatically refused offers stay listed: the sender chooses how
/// many it makes.
const REFUSED_OFFERS_KEPT: u32 = 20;

/// Whether a file can be created in `dir` (made if missing): checked at the
/// offer, so an unwritable folder is found before any airtime is spent.
fn can_write(dir: &Path, id: ObjectId) -> bool {
    let probe = dir.join(format!("{id}.probe"));
    let ok = std::fs::create_dir_all(dir).is_ok()
        && std::fs::OpenOptions::new().write(true).create_new(true).open(&probe).is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

/// Decode (zstd) or copy the wire bytes to `out`, then check the length and
/// SHA-256 the offer declared. Blocking.
fn verify_file(wire: &Path, out: &Path, encoding: Option<Encoding>, size: u64, sha: &str) -> Verdict {
    use std::io::Read;
    let disk = |e: std::io::Error| ("disk".to_string(), e.to_string());
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).map_err(disk)?;
    }
    match encoding {
        Some(Encoding::Zstd) => unpack_zstd(wire, out, size).map_err(|e| match e {
            UnpackError::TooLong => ("too_long".to_string(), e.to_string()),
            UnpackError::Corrupt(_) => ("corrupt".to_string(), e.to_string()),
            UnpackError::Io(_) => ("disk".to_string(), e.to_string()),
        })?,
        None => {
            std::fs::copy(wire, out).map_err(disk)?;
            // On disk before the receipt, as the zstd path is (a power cut
            // must not leave a "complete" file empty).
            std::fs::OpenOptions::new().write(true).open(out).and_then(|f| f.sync_all()).map_err(disk)?;
        }
    }
    let mut f = std::fs::File::open(out).map_err(disk)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut len = 0u64;
    loop {
        let n = f.read(&mut buf).map_err(disk)?;
        if n == 0 {
            break;
        }
        len += n as u64;
        h.update(&buf[..n]);
    }
    if len != size {
        return Err(("short".into(), format!("decoded {len} of {size}")));
    }
    let got = hex::encode(h.finalize());
    if got != sha {
        return Err(("hash_mismatch".into(), format!("declared {sha} got {got}")));
    }
    Ok(())
}

impl From<ProtocolError> for SessionEnd {
    fn from(e: ProtocolError) -> Self {
        SessionEnd::Protocol(e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    fn cfg(dir: &Path) -> SessionConfig {
        SessionConfig {
            local_call: "ZS6ABC".into(),
            peer_call: "SIM1".into(),
            generation: 1,
            files_dir: dir.join("files"),
            tmp_dir: dir.join("tmp"),
            max_file: 1 << 20,
            chunk: 1024,
            auto_accept_files: false,
            offer_timeout: Duration::from_secs(120),
            free_space: crate::station::FreeSpace::fixed(1 << 30),
            hello_timeout: Duration::from_secs(30),
            nominal_bps: 115.0,
            proto_minor: mch_protocol::MINOR,
            capabilities: default_capabilities(),
            outgoing: true,
            ping: false,
            link: LinkState::Plain,
            link_line_wait: LINK_LINE_WAIT,
            signing: LinkSigning::default(),
            relay: Default::default(),
            seal: None,
            hold_reason: None,
        }
    }

    #[tokio::test]
    async fn compact_hello_ack_is_used_only_with_a_peer_that_advertises_it() {
        let dir = tempfile::tempdir().unwrap();
        let compact = mch_protocol::CAP_COMPACT_HELLO_ACK.to_string();
        for peer_supports_compact in [false, true] {
            let mut store = Store::open_in_memory().unwrap();
            let mut c = cfg(dir.path());
            c.capabilities.push(compact.clone());
            let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
            let mut session = Session::new(c, &mut store, ev_tx);
            let mut capabilities = vec![mch_protocol::CAP_FILE.into()];
            if peer_supports_compact {
                capabilities.push(compact.clone());
            }
            let hello = Hello {
                app: "IonHamChat".into(),
                app_version: "0".into(),
                proto_minor: mch_protocol::MINOR,
                nonce: ObjectId([2; 16]).to_hex(),
                callsign: "SIM1".into(),
                capabilities,
                max_frame: mch_protocol::MAX_PAYLOAD as u32,
                max_file: 1 << 20,
                max_chunk: 1024,
            };
            session.on_frame(hello.to_frame().unwrap()).await.unwrap();
            let reply = session.q_proto.pop_front().unwrap();
            let ack = if peer_supports_compact {
                assert_eq!(reply.payload.len(), 18);
                HelloAck::from_compact_frame(&reply).unwrap()
            } else {
                let ack = HelloAck::from_frame(&reply).unwrap();
                assert_eq!(ack.capabilities, vec![mch_protocol::CAP_FILE]);
                ack
            };
            assert_eq!(ack.nonce, hello.nonce);
            let nonce = if peer_supports_compact { ObjectId([7; 16]) } else { session.nonce };
            let mut peer_ack = HelloAck { nonce: nonce.to_hex(), ..ack };
            let compact_frame = peer_ack.to_compact_frame().unwrap();
            assert!(session.on_frame(compact_frame).await.is_err(), "invalid or unnegotiated acknowledgement");
            peer_ack.nonce = session.nonce.to_hex();
            let frame = if peer_supports_compact { peer_ack.to_compact_frame() } else { peer_ack.to_frame() };
            session.on_frame(frame.unwrap()).await.unwrap();
            assert!(session.ready());
            assert!(session.negotiated(FrameType::FileOffer));
        }
    }

    #[tokio::test]
    async fn resume_requires_matching_peer_and_content_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = cfg(dir.path());
        let id = ObjectId([1; 16]);
        let wire = resume::path(&cfg.tmp_dir, Direction::In, id);
        std::fs::create_dir_all(wire.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&cfg.files_dir).unwrap();
        std::fs::write(&wire, b"part").unwrap();
        let mut store = Store::open_in_memory().unwrap();
        let mut offer = FileOffer {
            name: "example.txt".into(),
            size: 8,
            wire_size: 8,
            sha256: "a".repeat(64),
            mime: None,
            encoding: None,
        };
        store
            .transfer_upsert(&TransferRow {
                id: id.0,
                direction: Direction::In,
                peer: cfg.peer_call.clone(),
                session_id: None,
                original_name: offer.name.clone(),
                saved_name: None,
                size: 8,
                wire_size: 8,
                sha256: offer.sha256.clone(),
                encoding: None,
                state: TransferState::Interrupted,
                bytes_done: 4,
                reason: Some(resume::PAUSED.into()),
                created_utc: String::new(),
                updated_utc: String::new(),
                saved_path: None,
            })
            .unwrap();
        let (events, _) = mpsc::unbounded_channel();
        let mut session = Session::new(cfg, &mut store, events);
        session.cfg.peer_call = "ANOTHER".into();
        assert!(!session.resume_incoming(id, &offer).await);
        session.cfg.peer_call = "SIM1".into();
        offer.sha256 = "b".repeat(64);
        assert!(!session.resume_incoming(id, &offer).await);
        assert_eq!(std::fs::read(&wire).unwrap(), b"part");
        offer.sha256 = "a".repeat(64);
        assert!(session.resume_incoming(id, &offer).await);
        assert_eq!(FileResumeAt::from_frame(session.q_proto.back().unwrap()).unwrap().offset, 4);
    }

    /// Bytes the session writes to the data port within `wait`, with the
    /// halt flag set first or not, and a chat message asked for.
    async fn written(halt: bool, wait: Duration) -> usize {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open_in_memory().unwrap();
        let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
        let session = Session::new(cfg(dir.path()), &mut store, ev_tx);
        session.halt_flag().store(halt, Ordering::SeqCst);
        let (mut ours, mut theirs) = tokio::io::duplex(64 * 1024);
        let (cmd_tx, mut cmd_rx) = mpsc::channel(8);
        let (_sig_tx, mut sig_rx) = mpsc::channel(8);
        cmd_tx.send(SessionCommand::SendChat { id: ObjectId([7; 16]), text: "hi".into() }).await.unwrap();
        let reader = async {
            let mut buf = vec![0u8; 4096];
            let mut n = 0;
            let end = tokio::time::Instant::now() + wait;
            while let Ok(Ok(k)) = tokio::time::timeout_at(end, theirs.read(&mut buf)).await {
                if k == 0 {
                    break;
                }
                n += k;
            }
            n
        };
        tokio::select! {
            n = reader => n,
            _ = session.run(&mut ours, &mut cmd_rx, &mut sig_rx) => panic!("the session ended early"),
        }
    }

    /// Audit 2 L7: Mercury's LINK line came late, after the operator chose
    /// to send in the clear. It says encrypted: the link is shown as it is.
    #[tokio::test]
    async fn a_late_encrypted_line_after_a_release_is_shown() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open_in_memory().unwrap();
        let mut c = cfg(dir.path());
        c.link = LinkState::Unknown;
        c.link_line_wait = Duration::from_millis(100);
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
        let mut session = Session::new(c, &mut store, ev_tx);
        session.nonce = ObjectId([1; 16]);
        let (mut ours, mut theirs) = tokio::io::duplex(64 * 1024);
        {
            use tokio::io::AsyncWriteExt;
            let hello = Hello {
                app: "IonHamChat".into(),
                app_version: "0".into(),
                proto_minor: mch_protocol::MINOR,
                nonce: ObjectId([2; 16]).to_hex(),
                callsign: "SIM1".into(),
                capabilities: default_capabilities(),
                max_frame: mch_protocol::MAX_PAYLOAD as u32,
                max_file: 1 << 20,
                max_chunk: 1024,
            };
            let ack = HelloAck {
                nonce: ObjectId([1; 16]).to_hex(),
                major: 1,
                minor: mch_protocol::MINOR,
                capabilities: default_capabilities(),
            };
            for f in [hello.to_frame().unwrap(), ack.to_frame().unwrap()] {
                theirs.write_all(&encode(&f).unwrap()).await.unwrap();
            }
        }
        let (cmd_tx, mut cmd_rx) = mpsc::channel(8);
        let (sig_tx, mut sig_rx) = mpsc::channel(8);
        let security = |ev_rx: &mut mpsc::UnboundedReceiver<SessionEvent>| {
            let mut seen = Vec::new();
            while let Ok(e) = ev_rx.try_recv() {
                if let SessionEvent::Security(l) = e {
                    seen.push(l);
                }
            }
            seen
        };
        let driver = async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(security(&mut ev_rx).last(), Some(&LinkState::HeldClear), "held after the wait");
            cmd_tx.send(SessionCommand::SendUnencrypted).await.unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert_eq!(security(&mut ev_rx).last(), Some(&LinkState::ReleasedClear));
            sig_tx.send(ModemSignal::LinkSecurity(true)).await.unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert_eq!(security(&mut ev_rx).last(), Some(&LinkState::Encrypted), "the late line was ignored");
        };
        tokio::select! {
            () = driver => {}
            _ = session.run(&mut ours, &mut cmd_rx, &mut sig_rx) => panic!("the session ended early"),
        }
    }

    /// Audit 2 L3: a chat frame after an ABORT is not written, so it stays
    /// queued (to go on a later link), never "awaiting receipt".
    #[tokio::test]
    async fn chat_not_written_after_a_halt_stays_queued() {
        use tokio::io::AsyncWriteExt;
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open_in_memory().unwrap();
        let c = cfg(dir.path());
        let peer = c.peer_call.clone();
        let (first, second) = (ObjectId([7; 16]), ObjectId([8; 16]));
        store.insert_outgoing(&peer, &first.0, &"x".repeat(200)).unwrap();
        store.insert_outgoing(&peer, &second.0, "second").unwrap();
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
        let mut session = Session::new(c, &mut store, ev_tx);
        session.nonce = ObjectId([1; 16]);
        let halt = session.halt_flag();
        // A pipe so small that a chat frame's write waits for the reader.
        let (mut ours, theirs) = tokio::io::duplex(16);
        let (mut rd, mut wr) = tokio::io::split(theirs);
        let hello = Hello {
            app: "IonHamChat".into(),
            app_version: "0".into(),
            proto_minor: mch_protocol::MINOR,
            nonce: ObjectId([2; 16]).to_hex(),
            callsign: "SIM1".into(),
            capabilities: default_capabilities(),
            max_frame: mch_protocol::MAX_PAYLOAD as u32,
            max_file: 1 << 20,
            max_chunk: 1024,
        };
        let ack = HelloAck {
            nonce: ObjectId([1; 16]).to_hex(),
            major: 1,
            minor: mch_protocol::MINOR,
            capabilities: default_capabilities(),
        };
        let (cmd_tx, mut cmd_rx) = mpsc::channel(8);
        let (_sig_tx, mut sig_rx) = mpsc::channel(8);
        cmd_tx.send(SessionCommand::SendChat { id: first, text: "x".repeat(200) }).await.unwrap();
        cmd_tx.send(SessionCommand::SendChat { id: second, text: "second".into() }).await.unwrap();
        let peer_side = async {
            let writer = async {
                for f in [hello.to_frame().unwrap(), ack.to_frame().unwrap()] {
                    wr.write_all(&encode(&f).unwrap()).await.unwrap();
                }
            };
            let mut buf = vec![0u8; 4096];
            // Read the handshake until the session says it is negotiated.
            let handshake = async {
                loop {
                    tokio::select! {
                        ev = ev_rx.recv() => if matches!(ev, Some(SessionEvent::Negotiated { .. })) { break },
                        _ = rd.read(&mut buf) => {}
                    }
                }
            };
            tokio::join!(writer, handshake);
            // The first chat frame is now stuck in the pipe: ABORT, then let it through.
            tokio::time::sleep(Duration::from_millis(200)).await;
            halt.store(true, Ordering::SeqCst);
            let end = tokio::time::Instant::now() + Duration::from_millis(500);
            while let Ok(Ok(k)) = tokio::time::timeout_at(end, rd.read(&mut buf)).await {
                if k == 0 {
                    break;
                }
            }
        };
        tokio::select! {
            () = peer_side => {}
            _ = session.run(&mut ours, &mut cmd_rx, &mut sig_rx) => panic!("the session ended early"),
        }
        assert_eq!(store.out_state(&peer, &second.0).unwrap(), Some(OutState::Queued));
    }

    /// Audit 2 L6: a session whose future is dropped before its own cleanup
    /// (the sockets were dropped) still removes the files it was holding.
    #[test]
    fn a_dropped_session_removes_its_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open_in_memory().unwrap();
        let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
        let prepared = dir.path().join("queued.prep");
        std::fs::write(&prepared, b"bytes").unwrap();
        let mut session = Session::new(cfg(dir.path()), &mut store, ev_tx);
        session.queued_files.push_back((
            ObjectId([3; 16]),
            crate::files::Prepared {
                path: prepared.clone(),
                name: "a.txt".into(),
                size: 5,
                sha256: String::new(),
                wire_size: 5,
                encoding: None,
                shrunk: false,
                keeps_metadata: false,
                mime: None,
            },
        ));
        drop(session);
        assert!(!prepared.exists(), "the prepared file was left in tmp");
    }

    /// The peer's last frames are on the data port and DISCONNECTED is
    /// already waiting (the select prefers it): they are still handled. A
    /// file's cancel sent just before the link ends must not be lost.
    #[tokio::test]
    async fn frames_waiting_when_disconnected_comes_are_still_read() {
        use tokio::io::AsyncWriteExt;
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open_in_memory().unwrap();
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
        let mut session = Session::new(cfg(dir.path()), &mut store, ev_tx);
        session.nonce = ObjectId([1; 16]);
        let (mut ours, mut theirs) = tokio::io::duplex(64 * 1024);
        let hello = Hello {
            app: "IonHamChat".into(),
            app_version: "0".into(),
            proto_minor: mch_protocol::MINOR,
            nonce: ObjectId([2; 16]).to_hex(),
            callsign: "SIM1".into(),
            capabilities: default_capabilities(),
            max_frame: mch_protocol::MAX_PAYLOAD as u32,
            max_file: 1 << 20,
            max_chunk: 1024,
        };
        let ack = HelloAck {
            nonce: ObjectId([1; 16]).to_hex(),
            major: 1,
            minor: mch_protocol::MINOR,
            capabilities: default_capabilities(),
        };
        for f in [hello.to_frame().unwrap(), ack.to_frame().unwrap()] {
            theirs.write_all(&encode(&f).unwrap()).await.unwrap();
        }
        let (_cmd_tx, mut cmd_rx) = mpsc::channel(8);
        let (sig_tx, mut sig_rx) = mpsc::channel(8);
        sig_tx.send(ModemSignal::Disconnected).await.unwrap();
        let end = tokio::time::timeout(Duration::from_secs(5), session.run(&mut ours, &mut cmd_rx, &mut sig_rx))
            .await
            .expect("the session ends");
        assert_eq!(end, SessionEnd::Disconnected);
        let mut negotiated = false;
        while let Ok(ev) = ev_rx.try_recv() {
            negotiated |= matches!(ev, SessionEvent::Negotiated { .. });
        }
        assert!(negotiated, "the HELLO and HELLO_ACK already on the data port were handled");
    }

    /// Audit M12: once ABORT goes to the modem, nothing more is written.
    #[tokio::test]
    async fn a_halted_session_writes_nothing_to_the_data_port() {
        assert!(written(false, Duration::from_millis(500)).await > 0, "HELLO goes out when not halted");
        assert_eq!(written(true, Duration::from_millis(500)).await, 0);
    }
}
