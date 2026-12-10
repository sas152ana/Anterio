use crossbeam_channel::{unbounded, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::{CStr, CString};
use std::os::raw::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use crate::net::crypto::generate_random_u64;
use crate::net::eos_credentials::EosAppConfig;
use crate::net::eos_ffi::*;
use crate::net::protocol::PROTOCOL_VERSION;
use crate::net::HighResTimerGuard;

pub const EOS_BUCKET_ID: &str = "anterio_v1";
pub const EOS_HOST_ADDRESS_TAG: &str = "ANTERIO_P2P";
pub const EOS_SESSION_NAME: &str = "AnterioWorld";
pub const EOS_SOCKET_NAME: &str = "ANTERIO";

pub const EOS_CH_C2S: u8 = 0;
pub const EOS_CH_S2C: u8 = 1;
pub const EOS_CH_PING_REQ: u8 = 2;
pub const EOS_CH_PING_RESP: u8 = 3;
pub const EOS_CONNECTION_CLOSED_REASON_CLOSED_BY_PEER: i32 = 2;

pub const MAX_EOS_FRAME_PAYLOAD: usize = 1100;
const FRAME_SINGLE: u8 = 0x00;
const FRAME_MULTI: u8 = 0x01;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EosRoomVisibility {
    Public,
    CodeOnly,
}

impl EosRoomVisibility {
    pub fn as_attr(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::CodeOnly => "code",
        }
    }
}

#[derive(Debug, Clone)]
pub struct EosHostOptions {
    pub visibility: EosRoomVisibility,
    pub force_relays: bool,
}

impl Default for EosHostOptions {
    fn default() -> Self {
        Self {
            visibility: EosRoomVisibility::Public,
            force_relays: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct EosRoomInfo {
    pub room_code: String,
    pub host_puid: String,
    pub server_name: String,
    pub players_online: u16,
    pub max_players: u16,
    pub creative_mode: bool,
    pub has_password: bool,
    pub protocol_version: u32,
}

#[derive(Debug, Clone)]
pub enum EosAvailability {
    Connecting,
    Ready { local_puid: String, sdk_version: String },
    Unavailable(String),
}

pub fn normalize_room_code(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .take(12)
        .collect()
}

pub fn format_room_code_display(code: &str) -> String {
    let clean = normalize_room_code(code);
    if clean.len() == 7 && clean.starts_with("ANT") {
        format!("{}-{}", &clean[0..3], &clean[3..7])
    } else if clean.len() > 4 && clean.len() <= 8 {
        let mid = clean.len() / 2;
        format!("{}-{}", &clean[0..mid], &clean[mid..])
    } else {
        clean
    }
}

pub fn generate_room_code() -> String {
    const ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
    let mut r = generate_random_u64();
    let mut out = String::from("ANT");
    for _ in 0..4 {
        let idx = (r % (ALPHABET.len() as u64)) as usize;
        out.push(ALPHABET[idx] as char);
        r /= ALPHABET.len() as u64;
        if r == 0 {
            r = generate_random_u64();
        }
    }
    out
}

pub struct EosPacketFramer {
    next_msg_id: u32,
}

impl EosPacketFramer {
    pub fn new() -> Self {
        Self { next_msg_id: 1 }
    }

    pub fn fragment(&mut self, payload: &[u8]) -> Result<Vec<Vec<u8>>, String> {
        if payload.len() <= MAX_EOS_FRAME_PAYLOAD {
            let mut pkt = Vec::with_capacity(1 + payload.len());
            pkt.push(FRAME_SINGLE);
            pkt.extend_from_slice(payload);
            return Ok(vec![pkt]);
        }

        let total_parts = payload.len().div_ceil(MAX_EOS_FRAME_PAYLOAD);
        if total_parts > 255 {
            return Err(format!(
                "EOS P2P datagram too large ({} bytes, max ~280 KB)",
                payload.len()
            ));
        }

        let msg_id = self.next_msg_id;
        self.next_msg_id = self.next_msg_id.wrapping_add(1).max(1);
        let total_u8 = total_parts as u8;
        let mut out = Vec::with_capacity(total_parts);

        for (idx, chunk) in payload.chunks(MAX_EOS_FRAME_PAYLOAD).enumerate() {
            let mut pkt = Vec::with_capacity(7 + chunk.len());
            pkt.push(FRAME_MULTI);
            pkt.extend_from_slice(&msg_id.to_le_bytes());
            pkt.push(idx as u8);
            pkt.push(total_u8);
            pkt.extend_from_slice(chunk);
            debug_assert!(pkt.len() <= EOS_P2P_MAX_PACKET_SIZE);
            out.push(pkt);
        }

        Ok(out)
    }
}

struct PartialReassembly {
    total_parts: u8,
    received_count: u8,
    parts: Vec<Option<Vec<u8>>>,
    created: Instant,
}

pub struct EosPacketReassembler {
    pending: HashMap<(String, u8, u32), PartialReassembly>,
}

impl EosPacketReassembler {
    pub fn new() -> Self {
        Self {
            pending: HashMap::new(),
        }
    }

    pub fn push(&mut self, peer: &str, channel: u8, frame: &[u8]) -> Option<Vec<u8>> {
        if frame.is_empty() {
            return None;
        }
        let kind = frame[0];
        if kind == FRAME_SINGLE {
            return Some(frame[1..].to_vec());
        }
        if kind != FRAME_MULTI || frame.len() < 7 {
            return None;
        }

        let msg_id = u32::from_le_bytes(frame[1..5].try_into().unwrap());
        let part_idx = frame[5] as usize;
        let total_parts = frame[6];
        if total_parts == 0 || part_idx >= (total_parts as usize) {
            return None;
        }

        let now = Instant::now();
        if self.pending.len() >= 128 {
            self.pending
                .retain(|_, v| now.duration_since(v.created) < Duration::from_secs(5));
        }

        let key = (peer.to_string(), channel, msg_id);
        let entry = self.pending.entry(key.clone()).or_insert_with(|| PartialReassembly {
            total_parts,
            received_count: 0,
            parts: vec![None; total_parts as usize],
            created: now,
        });

        if entry.total_parts != total_parts {
            self.pending.remove(&key);
            return None;
        }

        if entry.parts[part_idx].is_none() {
            entry.parts[part_idx] = Some(frame[7..].to_vec());
            entry.received_count += 1;
        }

        if entry.received_count == entry.total_parts {
            let done = self.pending.remove(&key)?;
            let total_len: usize = done
                .parts
                .iter()
                .map(|p| p.as_ref().map_or(0, |v| v.len()))
                .sum();
            let mut full = Vec::with_capacity(total_len);
            for part_opt in done.parts {
                full.extend_from_slice(&part_opt?);
            }
            return Some(full);
        }

        None
    }

    pub fn prune_stale(&mut self) {
        let now = Instant::now();
        self.pending
            .retain(|_, v| now.duration_since(v.created) < Duration::from_secs(5));
    }

    pub fn clear_peer(&mut self, peer: &str) {
        self.pending.retain(|(p, _, _), _| p != peer);
    }

    pub fn clear_all(&mut self) {
        self.pending.clear();
    }
}

#[derive(Debug, Clone)]
pub enum EosPeerNotice {
    Packet {
        from_puid: String,
        data: Vec<u8>,
    },
    PeerClosed {
        peer_puid: String,
        reason: i32,
    },
}

enum EosCmd {
    StartHost {
        server_name: String,
        max_players: u16,
        creative_mode: bool,
        has_password: bool,
        visibility: EosRoomVisibility,
        force_relays: bool,
        server_rx_tx: Sender<EosPeerNotice>,
        reply: Sender<Result<(String, String), String>>,
    },
    UpdateHostSession {
        server_name: String,
        players_online: u16,
        max_players: u16,
        creative_mode: bool,
        has_password: bool,
    },
    StopHost,
    StartClient {
        force_relays: bool,
        client_rx_tx: Sender<EosPeerNotice>,
        reply: Sender<Result<String, String>>,
    },
    StopClient {
        host_puid: Option<String>,
        ack: Option<Sender<()>>,
    },
    ClosePeer {
        remote_puid: String,
    },
    SearchPublicRooms {
        reply: Sender<Result<Vec<EosRoomInfo>, String>>,
    },
    FindRoomByCode {
        room_code: String,
        reply: Sender<Result<EosRoomInfo, String>>,
    },
    SendPacket {
        remote_puid: String,
        channel: u8,
        data: Vec<u8>,
        reliable: bool,
    },
    RegisterPingChannel {
        nonce: u64,
        tx: Sender<(String, Vec<u8>)>,
    },
    UnregisterPingChannel {
        nonce: u64,
    },
}

struct CallbackQueues {
    login_results: VecDeque<(i32, EosProductUserId, EosContinuanceToken)>,
    create_user_results: VecDeque<(i32, EosProductUserId)>,
    device_id_results: VecDeque<i32>,
    update_session_results: VecDeque<i32>,
    destroy_session_results: VecDeque<i32>,
    search_results: VecDeque<(u64, i32)>,
    incoming_conn_requests: VecDeque<(EosProductUserId, String)>,
    conn_established: VecDeque<(EosProductUserId, String, i32, i32)>,
    conn_interrupted: VecDeque<(EosProductUserId, String)>,
    conn_closed: VecDeque<(EosProductUserId, String, i32)>,
    auth_expirations: VecDeque<()>,
}

impl CallbackQueues {
    fn new() -> Self {
        Self {
            login_results: VecDeque::new(),
            create_user_results: VecDeque::new(),
            device_id_results: VecDeque::new(),
            update_session_results: VecDeque::new(),
            destroy_session_results: VecDeque::new(),
            search_results: VecDeque::new(),
            incoming_conn_requests: VecDeque::new(),
            conn_established: VecDeque::new(),
            conn_interrupted: VecDeque::new(),
            conn_closed: VecDeque::new(),
            auth_expirations: VecDeque::new(),
        }
    }
}

struct SearchCallbackBox {
    queues: *const RefCell<CallbackQueues>,
    search_id: u64,
}

unsafe extern "system" fn eos_log_callback(msg: *const EosLogMessage) {
    if msg.is_null() {
        return;
    }
    unsafe {
        let m = &*msg;
        if m.level <= 300 && !m.message.is_null() {
            let cat = if m.category.is_null() {
                "EOS"
            } else {
                CStr::from_ptr(m.category).to_str().unwrap_or("EOS")
            };
            let txt = CStr::from_ptr(m.message).to_string_lossy();
            eprintln!("[EOS {}] {}", cat, txt);
        }
    }
}

unsafe extern "system" fn on_create_device_id(info: *const EosConnectCreateDeviceIdCallbackInfo) {
    if info.is_null() {
        return;
    }
    unsafe {
        let d = &*info;
        if !d.client_data.is_null() {
            let q = &*(d.client_data as *const RefCell<CallbackQueues>);
            q.borrow_mut().device_id_results.push_back(d.result_code);
        }
    }
}

unsafe extern "system" fn on_connect_login(info: *const EosConnectLoginCallbackInfo) {
    if info.is_null() {
        return;
    }
    unsafe {
        let d = &*info;
        if !d.client_data.is_null() {
            let q = &*(d.client_data as *const RefCell<CallbackQueues>);
            q.borrow_mut().login_results.push_back((
                d.result_code,
                d.local_user_id,
                d.continuance_token,
            ));
        }
    }
}

unsafe extern "system" fn on_connect_create_user(info: *const EosConnectCreateUserCallbackInfo) {
    if info.is_null() {
        return;
    }
    unsafe {
        let d = &*info;
        if !d.client_data.is_null() {
            let q = &*(d.client_data as *const RefCell<CallbackQueues>);
            q.borrow_mut()
                .create_user_results
                .push_back((d.result_code, d.local_user_id));
        }
    }
}

unsafe extern "system" fn on_auth_expiration(info: *const EosConnectAuthExpirationCallbackInfo) {
    if info.is_null() {
        return;
    }
    unsafe {
        let d = &*info;
        if !d.client_data.is_null() {
            let q = &*(d.client_data as *const RefCell<CallbackQueues>);
            q.borrow_mut().auth_expirations.push_back(());
        }
    }
}

unsafe extern "system" fn on_update_session(info: *const EosSessionsUpdateSessionCallbackInfo) {
    if info.is_null() {
        return;
    }
    unsafe {
        let d = &*info;
        if !d.client_data.is_null() {
            let q = &*(d.client_data as *const RefCell<CallbackQueues>);
            q.borrow_mut().update_session_results.push_back(d.result_code);
        }
    }
}

unsafe extern "system" fn on_destroy_session(info: *const EosSessionsDestroySessionCallbackInfo) {
    if info.is_null() {
        return;
    }
    unsafe {
        let d = &*info;
        if !d.client_data.is_null() {
            let q = &*(d.client_data as *const RefCell<CallbackQueues>);
            q.borrow_mut().destroy_session_results.push_back(d.result_code);
        }
    }
}

unsafe extern "system" fn on_session_search_find(info: *const EosSessionSearchFindCallbackInfo) {
    if info.is_null() {
        return;
    }
    unsafe {
        let d = &*info;
        if !d.client_data.is_null() {
            let ctx = Box::from_raw(d.client_data as *mut SearchCallbackBox);
            let q = &*ctx.queues;
            q.borrow_mut()
                .search_results
                .push_back((ctx.search_id, d.result_code));
        }
    }
}

unsafe extern "system" fn on_peer_conn_request(info: *const EosP2POnIncomingConnectionRequestInfo) {
    if info.is_null() {
        return;
    }
    unsafe {
        let d = &*info;
        if !d.client_data.is_null() && !d.socket_id.is_null() {
            let sock = (&*d.socket_id).to_string_lossy();
            let q = &*(d.client_data as *const RefCell<CallbackQueues>);
            q.borrow_mut()
                .incoming_conn_requests
                .push_back((d.remote_user_id, sock));
        }
    }
}

unsafe extern "system" fn on_peer_conn_established(
    info: *const EosP2POnPeerConnectionEstablishedInfo,
) {
    if info.is_null() {
        return;
    }
    unsafe {
        let d = &*info;
        if !d.client_data.is_null() && !d.socket_id.is_null() {
            let sock = (&*d.socket_id).to_string_lossy();
            let q = &*(d.client_data as *const RefCell<CallbackQueues>);
            q.borrow_mut().conn_established.push_back((
                d.remote_user_id,
                sock,
                d.connection_type,
                d.network_type,
            ));
        }
    }
}

unsafe extern "system" fn on_peer_conn_interrupted(
    info: *const EosP2POnPeerConnectionInterruptedInfo,
) {
    if info.is_null() {
        return;
    }
    unsafe {
        let d = &*info;
        if !d.client_data.is_null() && !d.socket_id.is_null() {
            let sock = (&*d.socket_id).to_string_lossy();
            let q = &*(d.client_data as *const RefCell<CallbackQueues>);
            q.borrow_mut()
                .conn_interrupted
                .push_back((d.remote_user_id, sock));
        }
    }
}

unsafe extern "system" fn on_peer_conn_closed(info: *const EosP2POnRemoteConnectionClosedInfo) {
    if info.is_null() {
        return;
    }
    unsafe {
        let d = &*info;
        if !d.client_data.is_null() && !d.socket_id.is_null() {
            let sock = (&*d.socket_id).to_string_lossy();
            let q = &*(d.client_data as *const RefCell<CallbackQueues>);
            q.borrow_mut()
                .conn_closed
                .push_back((d.remote_user_id, sock, d.reason));
        }
    }
}

unsafe extern "system" fn on_packet_queue_full(_info: *const EosP2POnIncomingPacketQueueFullInfo) {
    eprintln!("[EOS P2P] Warning: incoming packet queue full");
}

struct ActiveSearch {
    handle: EosHSessionSearch,
    exact_room_code: Option<String>,
    reply: Sender<Result<Vec<EosRoomInfo>, String>>,
    reply_single: Option<Sender<Result<EosRoomInfo, String>>>,
    created: Instant,
}

struct PendingHostCreate {
    room_code: String,
    reply: Sender<Result<(String, String), String>>,
}

struct HostSessionMeta {
    room_code: String,
    server_name: String,
    players_online: u16,
    max_players: u16,
    creative_mode: bool,
    has_password: bool,
    visibility: EosRoomVisibility,
}

pub struct EosService {
    cmd_tx: Sender<EosCmd>,
    status: Arc<RwLock<EosAvailability>>,
}

static EOS_SERVICE: OnceLock<EosService> = OnceLock::new();

impl EosService {
    pub fn global() -> &'static Self {
        EOS_SERVICE.get_or_init(Self::spawn)
    }

    pub fn availability(&self) -> EosAvailability {
        self.status.read().unwrap().clone()
    }

    pub fn ensure_started(&self) -> EosAvailability {
        self.availability()
    }

    fn spawn() -> Self {
        let (cmd_tx, cmd_rx) = unbounded::<EosCmd>();
        let status = Arc::new(RwLock::new(EosAvailability::Connecting));
        let status_clone = Arc::clone(&status);

        let _ = thread::Builder::new()
            .name("anterio_eos_worker".to_string())
            .spawn(move || {
                run_eos_worker(cmd_rx, status_clone);
            });

        Self { cmd_tx, status }
    }

    pub fn start_host_session(
        &self,
        server_name: String,
        max_players: u16,
        creative_mode: bool,
        has_password: bool,
        opts: &EosHostOptions,
        server_rx_tx: Sender<EosPeerNotice>,
    ) -> Result<(String, String), String> {
        let (tx, rx) = unbounded();
        self.cmd_tx
            .send(EosCmd::StartHost {
                server_name,
                max_players,
                creative_mode,
                has_password,
                visibility: opts.visibility,
                force_relays: opts.force_relays,
                server_rx_tx,
                reply: tx,
            })
            .map_err(|_| "EOS worker closed".to_string())?;
        rx.recv_timeout(Duration::from_secs(12))
            .map_err(|_| "EOS host startup timed out".to_string())?
    }

    pub fn update_host_session(
        &self,
        server_name: String,
        players_online: u16,
        max_players: u16,
        creative_mode: bool,
        has_password: bool,
    ) {
        let _ = self.cmd_tx.send(EosCmd::UpdateHostSession {
            server_name,
            players_online,
            max_players,
            creative_mode,
            has_password,
        });
    }

    pub fn stop_host_session(&self) {
        let _ = self.cmd_tx.send(EosCmd::StopHost);
    }

    pub fn start_client_p2p(
        &self,
        force_relays: bool,
        client_rx_tx: Sender<EosPeerNotice>,
    ) -> Result<String, String> {
        let (tx, rx) = unbounded();
        self.cmd_tx
            .send(EosCmd::StartClient {
                force_relays,
                client_rx_tx,
                reply: tx,
            })
            .map_err(|_| "EOS worker closed".to_string())?;
        rx.recv_timeout(Duration::from_secs(10))
            .map_err(|_| "EOS client startup timed out".to_string())?
    }

    pub fn stop_client_p2p(&self, host_puid: Option<String>) {
        let _ = self.cmd_tx.send(EosCmd::StopClient {
            host_puid,
            ack: None,
        });
    }

    pub fn stop_client_p2p_sync(&self, host_puid: Option<String>, timeout: Duration) {
        let (tx, rx) = unbounded();
        if self
            .cmd_tx
            .send(EosCmd::StopClient {
                host_puid,
                ack: Some(tx),
            })
            .is_ok()
        {
            let _ = rx.recv_timeout(timeout);
        }
    }

    pub fn close_peer_p2p(&self, remote_puid: &str) {
        let _ = self.cmd_tx.send(EosCmd::ClosePeer {
            remote_puid: remote_puid.to_string(),
        });
    }

    pub fn search_public_rooms_blocking(
        &self,
        timeout: Duration,
    ) -> Result<Vec<EosRoomInfo>, String> {
        let (tx, rx) = unbounded();
        self.cmd_tx
            .send(EosCmd::SearchPublicRooms { reply: tx })
            .map_err(|_| "EOS worker closed".to_string())?;
        rx.recv_timeout(timeout)
            .map_err(|_| "EOS room search timed out".to_string())?
    }

    pub fn find_room_by_code_blocking(
        &self,
        room_code: &str,
        timeout: Duration,
    ) -> Result<EosRoomInfo, String> {
        let always_on = AtomicBool::new(true);
        self.find_room_by_code_cancellable(room_code, timeout, &always_on)
    }

    pub fn find_room_by_code_cancellable(
        &self,
        room_code: &str,
        timeout: Duration,
        running: &AtomicBool,
    ) -> Result<EosRoomInfo, String> {
        let norm = normalize_room_code(room_code);
        if norm.is_empty() {
            return Err("Empty room code".to_string());
        }
        let deadline = Instant::now() + timeout;
        loop {
            if !running.load(Ordering::Relaxed) {
                return Err("Cancelled".to_string());
            }
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return Err("EOS room lookup timed out".to_string());
            }
            let (tx, rx) = unbounded();
            self.cmd_tx
                .send(EosCmd::FindRoomByCode {
                    room_code: norm.clone(),
                    reply: tx,
                })
                .map_err(|_| "EOS worker closed".to_string())?;

            let res = loop {
                if !running.load(Ordering::Relaxed) {
                    return Err("Cancelled".to_string());
                }
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Err("EOS room lookup timed out".to_string());
                }
                match rx.recv_timeout(left.min(Duration::from_millis(100))) {
                    Ok(r) => break r,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err("EOS room lookup timed out".to_string());
                    }
                }
            };

            match res {
                Ok(room) => return Ok(room),
                Err(ref e) if e == "Room code not found" => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left > Duration::from_millis(1500) {
                        let sleep_end = Instant::now() + Duration::from_millis(700);
                        while Instant::now() < sleep_end {
                            if !running.load(Ordering::Relaxed) {
                                return Err("Cancelled".to_string());
                            }
                            thread::sleep(Duration::from_millis(80));
                        }
                        continue;
                    }
                    return res;
                }
                Err(_) => return res,
            }
        }
    }

    pub fn send_p2p_packet(&self, remote_puid: &str, channel: u8, data: Vec<u8>, reliable: bool) {
        let _ = self.cmd_tx.send(EosCmd::SendPacket {
            remote_puid: remote_puid.to_string(),
            channel,
            data,
            reliable,
        });
    }

    pub fn register_ping_channel(&self, nonce: u64, tx: Sender<(String, Vec<u8>)>) {
        let _ = self.cmd_tx.send(EosCmd::RegisterPingChannel { nonce, tx });
    }

    pub fn unregister_ping_channel(&self, nonce: u64) {
        let _ = self.cmd_tx.send(EosCmd::UnregisterPingChannel { nonce });
    }
}

fn set_status(lock: &Arc<RwLock<EosAvailability>>, val: EosAvailability) {
    if let Ok(mut g) = lock.write() {
        *g = val;
    }
}

fn run_eos_worker(cmd_rx: Receiver<EosCmd>, status: Arc<RwLock<EosAvailability>>) {
    let _timer_guard = HighResTimerGuard::new();
    let cfg = EosAppConfig::load();
    if !cfg.is_configured() {
        set_status(
            &status,
            EosAvailability::Unavailable(
                "eos_config.json not configured (missing Product/Sandbox/Deployment/Client IDs)"
                    .to_string(),
            ),
        );
        drain_cmds_unavailable(cmd_rx, "EOS is not configured in eos_config.json");
        return;
    }

    let api = match EosApi::load() {
        Ok(a) => a,
        Err(e) => {
            set_status(&status, EosAvailability::Unavailable(e.clone()));
            drain_cmds_unavailable(cmd_rx, &e);
            return;
        }
    };

    let c_prod_name = CString::new(cfg.product_name.clone()).unwrap_or_else(|_| CString::new("Anterio").unwrap());
    let c_prod_ver = CString::new(cfg.product_version.clone()).unwrap_or_else(|_| CString::new("0.1.0").unwrap());
    let init_opts = EosInitializeOptions {
        api_version: EOS_INITIALIZE_API_LATEST,
        allocate_memory_function: std::ptr::null(),
        reallocate_memory_function: std::ptr::null(),
        release_memory_function: std::ptr::null(),
        product_name: c_prod_name.as_ptr(),
        product_version: c_prod_ver.as_ptr(),
        reserved: std::ptr::null_mut(),
        system_initialize_options: std::ptr::null_mut(),
        override_thread_affinity: std::ptr::null_mut(),
    };

    let init_rc = unsafe { (api.initialize)(&init_opts) };
    if init_rc != EOS_RESULT_SUCCESS && init_rc != EOS_RESULT_ALREADY_CONFIGURED {
        let msg = format!("EOS_Initialize failed: {}", api.result_str(init_rc));
        set_status(&status, EosAvailability::Unavailable(msg.clone()));
        drain_cmds_unavailable(cmd_rx, &msg);
        return;
    }

    unsafe {
        let _ = (api.logging_set_callback)(Some(eos_log_callback));
    }

    let c_prod_id = CString::new(cfg.product_id.as_str()).unwrap();
    let c_sandbox = CString::new(cfg.sandbox_id.as_str()).unwrap();
    let c_deploy = CString::new(cfg.deployment_id.as_str()).unwrap();
    let c_cid = CString::new(cfg.client_id.as_str()).unwrap();
    let c_csec = CString::new(cfg.client_secret.as_str()).unwrap();

    let plat_opts = EosPlatformOptions {
        api_version: EOS_PLATFORM_OPTIONS_API_LATEST,
        reserved: std::ptr::null_mut(),
        product_id: c_prod_id.as_ptr(),
        sandbox_id: c_sandbox.as_ptr(),
        client_credentials: EosPlatformClientCredentials {
            client_id: c_cid.as_ptr(),
            client_secret: c_csec.as_ptr(),
        },
        is_server: EOS_FALSE,
        encryption_key: std::ptr::null(),
        override_country_code: std::ptr::null(),
        override_locale_code: std::ptr::null(),
        deployment_id: c_deploy.as_ptr(),
        flags: EOS_PF_DISABLE_OVERLAY | EOS_PF_DISABLE_SOCIAL_OVERLAY,
        cache_directory: std::ptr::null(),
        tick_budget_in_milliseconds: 0,
        rtc_options: std::ptr::null(),
        integrated_platform_options_container_handle: std::ptr::null_mut(),
        system_specific_options: std::ptr::null(),
        task_network_timeout_seconds: std::ptr::null_mut(),
    };

    let platform = unsafe { (api.platform_create)(&plat_opts) };
    if platform.is_null() {
        let msg = "EOS_Platform_Create returned NULL (verify eos_config.json credentials)".to_string();
        set_status(&status, EosAvailability::Unavailable(msg.clone()));
        unsafe {
            let _ = (api.shutdown)();
        }
        drain_cmds_unavailable(cmd_rx, &msg);
        return;
    }

    let sdk_version = unsafe {
        let p = (api.get_version)();
        if p.is_null() {
            "unknown".to_string()
        } else {
            CStr::from_ptr(p).to_string_lossy().into_owned()
        }
    };

    let connect_h = unsafe { (api.platform_get_connect_interface)(platform) };
    let sessions_h = unsafe { (api.platform_get_sessions_interface)(platform) };
    let p2p_h = unsafe { (api.platform_get_p2p_interface)(platform) };

    let q_opts = EosP2PSetPacketQueueSizeOptions {
        api_version: EOS_P2P_SETPACKETQUEUESIZE_API_LATEST,
        incoming_packet_queue_max_size_bytes: 16 * 1024 * 1024,
        outgoing_packet_queue_max_size_bytes: 16 * 1024 * 1024,
    };
    unsafe {
        let _ = (api.p2p_set_packet_queue_size)(p2p_h, &q_opts);
    }
    apply_relay_control(&api, p2p_h, cfg.force_relays);

    let queues = Box::new(RefCell::new(CallbackQueues::new()));
    let queues_ptr: *const RefCell<CallbackQueues> = &*queues;
    let socket_id = EosP2PSocketId::from_name(EOS_SOCKET_NAME);

    let exp_opts = EosConnectAddNotifyAuthExpirationOptions {
        api_version: EOS_CONNECT_ADDNOTIFYAUTHEXPIRATION_API_LATEST,
    };
    let auth_exp_notif: EosNotificationId = unsafe {
        (api.connect_add_notify_auth_expiration)(
            connect_h,
            &exp_opts,
            queues_ptr as *mut c_void,
            on_auth_expiration,
        )
    };

    // Инициализируем анонимную Device ID авторизацию
    start_device_id_create(&api, connect_h, queues_ptr);

    let mut local_puid: EosProductUserId = std::ptr::null_mut();
    let mut local_puid_str = String::new();
    let mut auth_failed_msg: Option<String> = None;
    let mut notifications_bound = false;
    let mut notif_handles = P2pNotifHandles::default();

    let mut deferred_cmds: VecDeque<(Instant, EosCmd)> = VecDeque::new();
    let mut pending_host_create: Option<PendingHostCreate> = None;
    let mut host_meta: Option<HostSessionMeta> = None;
    let mut server_rx_tx: Option<Sender<EosPeerNotice>> = None;
    let mut client_rx_tx: Option<Sender<EosPeerNotice>> = None;
    let mut ping_waiters: HashMap<u64, Sender<(String, Vec<u8>)>> = HashMap::new();

    let mut active_searches: HashMap<u64, ActiveSearch> = HashMap::new();
    let mut next_search_id = 1u64;

    let mut framer = EosPacketFramer::new();
    let mut reassembler = EosPacketReassembler::new();
    let mut recv_scratch = vec![0u8; EOS_P2P_MAX_PACKET_SIZE + 64];
    let mut priority_out_q: VecDeque<(String, u8, Vec<u8>, bool)> = VecDeque::new();
    let mut data_out_q: VecDeque<(String, u8, Vec<u8>, bool)> = VecDeque::new();
    let mut peer_data_counts: HashMap<String, usize> = HashMap::new();
    let mut paused_peers: HashSet<String> = HashSet::new();
    let mut established_peers: HashSet<String> = HashSet::new();
    let mut p2p_backoff_until = Instant::now();
    let mut last_limit_log = Instant::now() - Duration::from_secs(10);
    let mut last_q_warn = Instant::now() - Duration::from_secs(10);

    loop {
        let mut channel_closed = false;
        loop {
            match cmd_rx.try_recv() {
                Ok(cmd) => {
                    if !local_puid.is_null() {
                        handle_eos_cmd(
                            cmd,
                            &api,
                            platform,
                            sessions_h,
                            p2p_h,
                            local_puid,
                            &local_puid_str,
                            &socket_id,
                            queues_ptr,
                            &mut pending_host_create,
                            &mut host_meta,
                            &mut server_rx_tx,
                            &mut client_rx_tx,
                            &mut active_searches,
                            &mut next_search_id,
                            &mut ping_waiters,
                            &mut framer,
                            &mut reassembler,
                            &mut priority_out_q,
                            &mut data_out_q,
                            &mut peer_data_counts,
                            &mut paused_peers,
                            &mut established_peers,
                            cfg.force_relays,
                        );
                    } else if let Some(ref err_s) = auth_failed_msg {
                        reply_cmd_error(cmd, err_s);
                    } else {
                        deferred_cmds.push_back((Instant::now(), cmd));
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    channel_closed = true;
                    break;
                }
            }
        }
        if channel_closed {
            break;
        }

        if !local_puid.is_null() {
            while let Some((_, dcmd)) = deferred_cmds.pop_front() {
                handle_eos_cmd(
                    dcmd,
                    &api,
                    platform,
                    sessions_h,
                    p2p_h,
                    local_puid,
                    &local_puid_str,
                    &socket_id,
                    queues_ptr,
                    &mut pending_host_create,
                    &mut host_meta,
                    &mut server_rx_tx,
                    &mut client_rx_tx,
                    &mut active_searches,
                    &mut next_search_id,
                    &mut ping_waiters,
                    &mut framer,
                    &mut reassembler,
                    &mut priority_out_q,
                    &mut data_out_q,
                    &mut peer_data_counts,
                    &mut paused_peers,
                    &mut established_peers,
                    cfg.force_relays,
                );
            }
            while let Some((remote_puid, ch, frame, reliable)) = priority_out_q.pop_front() {
                let _ = send_single_eos_frame(
                    &api,
                    p2p_h,
                    local_puid,
                    socket_id_ref(&socket_id),
                    &remote_puid,
                    ch,
                    &frame,
                    reliable,
                    true,
                    &mut last_limit_log,
                );
            }
            let now_send = Instant::now();
            let mut eos_out_q_bytes = 0u64;
            if let Some(get_q) = api.p2p_get_packet_queue_info {
                let q_in = EosP2PGetPacketQueueInfoOptions {
                    api_version: EOS_P2P_GETPACKETQUEUEINFO_API_LATEST,
                };
                let mut q_out = EosP2PPacketQueueInfo::default();
                if unsafe { get_q(p2p_h, &q_in, &mut q_out) } == EOS_RESULT_SUCCESS {
                    eos_out_q_bytes = q_out.outgoing_packet_queue_current_size_bytes;
                }
            }
            if eos_out_q_bytes >= 4 * 1024 * 1024
                && !data_out_q.is_empty()
                && last_q_warn.elapsed() >= Duration::from_secs(2)
            {
                last_q_warn = Instant::now();
                eprintln!(
                    "[EOS P2P] Outgoing queue backpressure: eos_out_q={} bytes, pending_frames={}",
                    eos_out_q_bytes,
                    data_out_q.len()
                );
            }
            if now_send >= p2p_backoff_until && eos_out_q_bytes < 4 * 1024 * 1024 {
                for _ in 0..96 {
                    let Some((remote_puid, ch, frame, reliable)) = data_out_q.pop_front() else {
                        break;
                    };
                    if let Some(cnt) = peer_data_counts.get_mut(&remote_puid) {
                        *cnt = cnt.saturating_sub(1);
                    }
                    if paused_peers.contains(&remote_puid) {
                        continue;
                    }
                    let rc = send_single_eos_frame(
                        &api,
                        p2p_h,
                        local_puid,
                        socket_id_ref(&socket_id),
                        &remote_puid,
                        ch,
                        &frame,
                        reliable,
                        true,
                        &mut last_limit_log,
                    );
                    if rc == EOS_RESULT_LIMIT_EXCEEDED {
                        *peer_data_counts.entry(remote_puid.clone()).or_insert(0) += 1;
                        data_out_q.push_front((remote_puid, ch, frame, reliable));
                        p2p_backoff_until = Instant::now() + Duration::from_millis(10);
                        break;
                    }
                }
            }
        } else {
            let now = Instant::now();
            while let Some((t0, _)) = deferred_cmds.front() {
                if now.duration_since(*t0) > Duration::from_secs(10) {
                    if let Some((_, expired)) = deferred_cmds.pop_front() {
                        reply_cmd_error(expired, "EOS login timed out");
                    }
                } else {
                    break;
                }
            }
        }

        unsafe {
            (api.platform_tick)(platform);
        }

        // Дренируем результаты колбэков после Tick
        let (
            dev_res,
            login_res,
            cu_res,
            upd_res,
            dst_res,
            srch_res,
            inc_req,
            est_evs,
            int_evs,
            closed_evs,
            auth_exps,
        ) = {
            let mut q = queues.borrow_mut();
            (
                q.device_id_results.drain(..).collect::<Vec<_>>(),
                q.login_results.drain(..).collect::<Vec<_>>(),
                q.create_user_results.drain(..).collect::<Vec<_>>(),
                q.update_session_results.drain(..).collect::<Vec<_>>(),
                q.destroy_session_results.drain(..).collect::<Vec<_>>(),
                q.search_results.drain(..).collect::<Vec<_>>(),
                q.incoming_conn_requests.drain(..).collect::<Vec<_>>(),
                q.conn_established.drain(..).collect::<Vec<_>>(),
                q.conn_interrupted.drain(..).collect::<Vec<_>>(),
                q.conn_closed.drain(..).collect::<Vec<_>>(),
                q.auth_expirations.drain(..).collect::<Vec<_>>(),
            )
        };

        for rc in dev_res {
            if rc == EOS_RESULT_SUCCESS || rc == EOS_RESULT_DUPLICATE_NOT_ALLOWED {
                start_connect_login(&api, connect_h, queues_ptr);
            } else {
                let err_s = format!("EOS CreateDeviceId failed: {}", api.result_str(rc));
                auth_failed_msg = Some(err_s.clone());
                set_status(&status, EosAvailability::Unavailable(err_s.clone()));
                while let Some((_, c)) = deferred_cmds.pop_front() {
                    reply_cmd_error(c, &err_s);
                }
            }
        }

        for (rc, uid, cont_tok) in login_res {
            if rc == EOS_RESULT_SUCCESS {
                if let Some(puid_str) = api.puid_to_string_opt(uid) {
                    local_puid = uid;
                    local_puid_str = puid_str.clone();
                    auth_failed_msg = None;
                    set_status(
                        &status,
                        EosAvailability::Ready {
                            local_puid: puid_str,
                            sdk_version: sdk_version.clone(),
                        },
                    );
                }
            } else if rc == EOS_RESULT_INVALID_USER && !cont_tok.is_null() {
                let cu_opts = EosConnectCreateUserOptions {
                    api_version: EOS_CONNECT_CREATEUSER_API_LATEST,
                    continuance_token: cont_tok,
                };
                unsafe {
                    (api.connect_create_user)(
                        connect_h,
                        &cu_opts,
                        queues_ptr as *mut c_void,
                        on_connect_create_user,
                    );
                }
            } else {
                let err_s = format!("EOS Login failed: {}", api.result_str(rc));
                auth_failed_msg = Some(err_s.clone());
                set_status(&status, EosAvailability::Unavailable(err_s.clone()));
                while let Some((_, c)) = deferred_cmds.pop_front() {
                    reply_cmd_error(c, &err_s);
                }
            }
        }

        for (rc, uid) in cu_res {
            if rc == EOS_RESULT_SUCCESS {
                if let Some(puid_str) = api.puid_to_string_opt(uid) {
                    local_puid = uid;
                    local_puid_str = puid_str.clone();
                    auth_failed_msg = None;
                    set_status(
                        &status,
                        EosAvailability::Ready {
                            local_puid: puid_str,
                            sdk_version: sdk_version.clone(),
                        },
                    );
                }
            } else {
                let err_s = format!("EOS CreateUser failed: {}", api.result_str(rc));
                auth_failed_msg = Some(err_s.clone());
                set_status(&status, EosAvailability::Unavailable(err_s.clone()));
                while let Some((_, c)) = deferred_cmds.pop_front() {
                    reply_cmd_error(c, &err_s);
                }
            }
        }

        if !local_puid.is_null() && !notifications_bound {
            notifications_bound = true;
            notif_handles = bind_p2p_notifications(&api, p2p_h, local_puid, &socket_id, queues_ptr);
        }

        if !auth_exps.is_empty() {
            eprintln!("[EOS] Auth expiration notice -> refreshing connect login");
            start_connect_login(&api, connect_h, queues_ptr);
        }

        for rc in upd_res {
            if let Some(pend) = pending_host_create.take() {
                if rc == EOS_RESULT_SUCCESS {
                    let _ = pend.reply.send(Ok((pend.room_code, local_puid_str.clone())));
                } else {
                    host_meta = None;
                    let _ = pend
                        .reply
                        .send(Err(format!("EOS UpdateSession failed: {}", api.result_str(rc))));
                }
            }
        }
        let _ = dst_res;

        for (sid, rc) in srch_res {
            if let Some(mut s) = active_searches.remove(&sid) {
                if rc == EOS_RESULT_SUCCESS {
                    let rooms = read_search_results(&api, s.handle);
                    if let Some(single_tx) = s.reply_single.take() {
                        let target_code = s.exact_room_code.unwrap_or_default();
                        if let Some(found) = rooms
                            .into_iter()
                            .find(|r| r.room_code == target_code || target_code.is_empty())
                        {
                            let _ = single_tx.send(Ok(found));
                        } else {
                            let _ = single_tx.send(Err("Room code not found".to_string()));
                        }
                    } else {
                        let _ = s.reply.send(Ok(rooms));
                    }
                } else {
                    let err_s = format!("EOS Search failed: {}", api.result_str(rc));
                    if let Some(single_tx) = s.reply_single.take() {
                        let _ = single_tx.send(Err(err_s));
                    } else {
                        let _ = s.reply.send(Err(err_s));
                    }
                }
                unsafe {
                    (api.session_search_release)(s.handle);
                }
            }
        }

        // Очистка зависших поисков > 12 сек
        let now = Instant::now();
        let expired_sids: Vec<u64> = active_searches
            .iter()
            .filter(|(_, s)| now.duration_since(s.created) > Duration::from_secs(12))
            .map(|(&id, _)| id)
            .collect();
        for sid in expired_sids {
            if let Some(s) = active_searches.remove(&sid) {
                unsafe {
                    (api.session_search_release)(s.handle);
                }
            }
        }

        if !local_puid.is_null() {
            for (remote_uid, sock) in inc_req {
                if sock == EOS_SOCKET_NAME && !remote_uid.is_null() {
                    let acc = EosP2PAcceptConnectionOptions {
                        api_version: EOS_P2P_ACCEPTCONNECTION_API_LATEST,
                        local_user_id: local_puid,
                        remote_user_id: remote_uid,
                        socket_id: &socket_id,
                    };
                    unsafe {
                        let _ = (api.p2p_accept_connection)(p2p_h, &acc);
                    }
                }
            }

            for (remote_uid, sock, conn_type, net_type) in est_evs {
                if sock == EOS_SOCKET_NAME {
                    if let Some(pstr) = api.puid_to_string_opt(remote_uid) {
                        paused_peers.remove(&pstr);
                        established_peers.insert(pstr.clone());
                        let net_s = match net_type {
                            1 => "Direct",
                            2 => "Relayed",
                            _ => "Unknown",
                        };
                        let kind_s = if conn_type == 1 { "Reconnect" } else { "New" };
                        eprintln!(
                            "[EOS P2P] Connection established with {} ({}, {})",
                            pstr, kind_s, net_s
                        );
                    }
                }
            }

            for (remote_uid, sock) in int_evs {
                if sock == EOS_SOCKET_NAME {
                    if let Some(pstr) = api.puid_to_string_opt(remote_uid) {
                        established_peers.remove(&pstr);
                        eprintln!("[EOS P2P] Connection interrupted for {}", pstr);
                    }
                }
            }

            for (remote_uid, sock, reason) in closed_evs {
                if sock == EOS_SOCKET_NAME {
                    if let Some(pstr) = api.puid_to_string_opt(remote_uid) {
                        established_peers.remove(&pstr);
                        if reason == EOS_CONNECTION_CLOSED_REASON_CLOSED_BY_PEER {
                            paused_peers.insert(pstr.clone());
                            data_out_q.retain(|(rp, ..)| rp != &pstr);
                            peer_data_counts.remove(&pstr);
                            reassembler.clear_peer(&pstr);
                            eprintln!(
                                "[EOS P2P] Peer {} closed connection deliberately (reason={})",
                                pstr, reason
                            );
                        } else if reason == 1 {
                            reassembler.clear_peer(&pstr);
                            eprintln!(
                                "[EOS P2P] Local P2P close event for {} (reason=1)",
                                pstr
                            );
                        } else {
                            eprintln!(
                                "[EOS P2P] Transient P2P interruption for {} (reason={}), keeping session alive for keepalive probe",
                                pstr, reason
                            );
                        }
                        if let Some(ref tx) = server_rx_tx {
                            let _ = tx.send(EosPeerNotice::PeerClosed {
                                peer_puid: pstr.clone(),
                                reason,
                            });
                        }
                        if let Some(ref tx) = client_rx_tx {
                            let _ = tx.send(EosPeerNotice::PeerClosed {
                                peer_puid: pstr,
                                reason,
                            });
                        }
                    }
                }
            }

            // Приём всех входящих P2P-пакетов
            loop {
                let sz_opts = EosP2PGetNextReceivedPacketSizeOptions {
                    api_version: EOS_P2P_GETNEXTRECEIVEDPACKETSIZE_API_LATEST,
                    local_user_id: local_puid,
                    requested_channel: std::ptr::null(),
                };
                let mut next_sz = 0u32;
                let rc_sz = unsafe {
                    (api.p2p_get_next_received_packet_size)(p2p_h, &sz_opts, &mut next_sz)
                };
                if rc_sz != EOS_RESULT_SUCCESS || next_sz == 0 {
                    break;
                }
                if (next_sz as usize) > recv_scratch.len() {
                    recv_scratch.resize(next_sz as usize, 0);
                }

                let recv_opts = EosP2PReceivePacketOptions {
                    api_version: EOS_P2P_RECEIVEPACKET_API_LATEST,
                    local_user_id: local_puid,
                    max_data_size_bytes: recv_scratch.len() as u32,
                    requested_channel: std::ptr::null(),
                };
                let mut out_peer: EosProductUserId = std::ptr::null_mut();
                let mut out_sock = EosP2PSocketId::from_name("");
                let mut out_ch = 0u8;
                let mut written = 0u32;

                let rc_recv = unsafe {
                    (api.p2p_receive_packet)(
                        p2p_h,
                        &recv_opts,
                        &mut out_peer,
                        &mut out_sock,
                        &mut out_ch,
                        recv_scratch.as_mut_ptr() as *mut c_void,
                        &mut written,
                    )
                };
                if rc_recv != EOS_RESULT_SUCCESS || written == 0 {
                    break;
                }
                if out_sock.to_string_lossy() != EOS_SOCKET_NAME {
                    continue;
                }
                let Some(peer_puid) = api.puid_to_string_opt(out_peer) else {
                    continue;
                };
                paused_peers.remove(&peer_puid);
                let slice = &recv_scratch[..written as usize];
                if let Some(full_msg) = reassembler.push(&peer_puid, out_ch, slice) {
                    match out_ch {
                        EOS_CH_C2S => {
                            if let Some(ref tx) = server_rx_tx {
                                let _ = tx.send(EosPeerNotice::Packet {
                                    from_puid: peer_puid,
                                    data: full_msg,
                                });
                            }
                        }
                        EOS_CH_S2C => {
                            if let Some(ref tx) = client_rx_tx {
                                let _ = tx.send(EosPeerNotice::Packet {
                                    from_puid: peer_puid,
                                    data: full_msg,
                                });
                            }
                        }
                        EOS_CH_PING_REQ => {
                            if let Some(ref tx) = server_rx_tx {
                                let _ = tx.send(EosPeerNotice::Packet {
                                    from_puid: peer_puid,
                                    data: full_msg,
                                });
                            }
                        }
                        EOS_CH_PING_RESP => {
                            if full_msg.len() >= 12 && &full_msg[0..4] == b"ANTP" {
                                let waiters: Vec<Sender<(String, Vec<u8>)>> =
                                    ping_waiters.values().cloned().collect();
                                for w in waiters {
                                    let _ = w.send((peer_puid.clone(), full_msg.clone()));
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            reassembler.prune_stale();
        }

        thread::sleep(Duration::from_millis(2));
    }

    notif_handles.unbind(&api, p2p_h);
    if auth_exp_notif != 0 {
        unsafe {
            (api.connect_remove_notify_auth_expiration)(connect_h, auth_exp_notif);
        }
    }
    unsafe {
        (api.platform_release)(platform);
        let _ = (api.shutdown)();
    }
}

fn drain_cmds_unavailable(cmd_rx: Receiver<EosCmd>, err: &str) {
    while let Ok(cmd) = cmd_rx.recv() {
        reply_cmd_error(cmd, err);
    }
}

fn reply_cmd_error(cmd: EosCmd, err: &str) {
    match cmd {
        EosCmd::StartHost { reply, .. } => {
            let _ = reply.send(Err(err.to_string()));
        }
        EosCmd::StartClient { reply, .. } => {
            let _ = reply.send(Err(err.to_string()));
        }
        EosCmd::StopClient { ack: Some(tx), .. } => {
            let _ = tx.send(());
        }
        EosCmd::SearchPublicRooms { reply } => {
            let _ = reply.send(Err(err.to_string()));
        }
        EosCmd::FindRoomByCode { reply, .. } => {
            let _ = reply.send(Err(err.to_string()));
        }
        _ => {}
    }
}

fn apply_relay_control(api: &EosApi, p2p_h: EosHP2P, force_relays: bool) {
    let opts = EosP2PSetRelayControlOptions {
        api_version: EOS_P2P_SETRELAYCONTROL_API_LATEST,
        relay_control: if force_relays {
            EOS_RC_FORCE_RELAYS
        } else {
            EOS_RC_ALLOW_RELAYS
        },
    };
    unsafe {
        let _ = (api.p2p_set_relay_control)(p2p_h, &opts);
    }
}

fn start_device_id_create(
    api: &EosApi,
    connect_h: EosHConnect,
    queues_ptr: *const RefCell<CallbackQueues>,
) {
    let model = if cfg!(target_os = "windows") {
        "PC Windows"
    } else if cfg!(target_os = "linux") {
        "PC Linux"
    } else {
        "PC Desktop"
    };
    let c_model = CString::new(model).unwrap();
    let opts = EosConnectCreateDeviceIdOptions {
        api_version: EOS_CONNECT_CREATEDEVICEID_API_LATEST,
        device_model: c_model.as_ptr(),
    };
    unsafe {
        (api.connect_create_device_id)(
            connect_h,
            &opts,
            queues_ptr as *mut c_void,
            on_create_device_id,
        );
    }
}

fn start_connect_login(
    api: &EosApi,
    connect_h: EosHConnect,
    queues_ptr: *const RefCell<CallbackQueues>,
) {
    let c_disp = CString::new("AnterioPlayer").unwrap();
    let creds = EosConnectCredentials {
        api_version: EOS_CONNECT_CREDENTIALS_API_LATEST,
        token: std::ptr::null(),
        cred_type: EOS_ECT_DEVICEID_ACCESS_TOKEN,
    };
    let uinfo = EosConnectUserLoginInfo {
        api_version: EOS_CONNECT_USERLOGININFO_API_LATEST,
        display_name: c_disp.as_ptr(),
        nsa_id_token: std::ptr::null(),
    };
    let opts = EosConnectLoginOptions {
        api_version: EOS_CONNECT_LOGIN_API_LATEST,
        credentials: &creds,
        user_login_info: &uinfo,
    };
    unsafe {
        (api.connect_login)(
            connect_h,
            &opts,
            queues_ptr as *mut c_void,
            on_connect_login,
        );
    }
}

#[derive(Default)]
struct P2pNotifHandles {
    req: EosNotificationId,
    est: EosNotificationId,
    int: EosNotificationId,
    cls: EosNotificationId,
    qf: EosNotificationId,
}

impl P2pNotifHandles {
    fn unbind(&self, api: &EosApi, p2p_h: EosHP2P) {
        unsafe {
            if self.req != 0 {
                (api.p2p_remove_notify_peer_connection_request)(p2p_h, self.req);
            }
            if self.est != 0 {
                (api.p2p_remove_notify_peer_connection_established)(p2p_h, self.est);
            }
            if self.int != 0 {
                (api.p2p_remove_notify_peer_connection_interrupted)(p2p_h, self.int);
            }
            if self.cls != 0 {
                (api.p2p_remove_notify_peer_connection_closed)(p2p_h, self.cls);
            }
            if self.qf != 0 {
                (api.p2p_remove_notify_incoming_packet_queue_full)(p2p_h, self.qf);
            }
        }
    }
}

fn bind_p2p_notifications(
    api: &EosApi,
    p2p_h: EosHP2P,
    local_puid: EosProductUserId,
    socket_id: &EosP2PSocketId,
    queues_ptr: *const RefCell<CallbackQueues>,
) -> P2pNotifHandles {
    let cd = queues_ptr as *mut c_void;

    let o_req = EosP2PAddNotifyPeerConnectionRequestOptions {
        api_version: EOS_P2P_ADDNOTIFYPEERCONNECTIONREQUEST_API_LATEST,
        local_user_id: local_puid,
        socket_id,
    };
    let req = unsafe {
        (api.p2p_add_notify_peer_connection_request)(p2p_h, &o_req, cd, on_peer_conn_request)
    };

    let o_est = EosP2PAddNotifyPeerConnectionEstablishedOptions {
        api_version: EOS_P2P_ADDNOTIFYPEERCONNECTIONESTABLISHED_API_LATEST,
        local_user_id: local_puid,
        socket_id,
    };
    let est = unsafe {
        (api.p2p_add_notify_peer_connection_established)(
            p2p_h,
            &o_est,
            cd,
            on_peer_conn_established,
        )
    };

    let o_int = EosP2PAddNotifyPeerConnectionInterruptedOptions {
        api_version: EOS_P2P_ADDNOTIFYPEERCONNECTIONINTERRUPTED_API_LATEST,
        local_user_id: local_puid,
        socket_id,
    };
    let int = unsafe {
        (api.p2p_add_notify_peer_connection_interrupted)(
            p2p_h,
            &o_int,
            cd,
            on_peer_conn_interrupted,
        )
    };

    let o_cls = EosP2PAddNotifyPeerConnectionClosedOptions {
        api_version: EOS_P2P_ADDNOTIFYPEERCONNECTIONCLOSED_API_LATEST,
        local_user_id: local_puid,
        socket_id,
    };
    let cls = unsafe {
        (api.p2p_add_notify_peer_connection_closed)(p2p_h, &o_cls, cd, on_peer_conn_closed)
    };

    let o_qf = EosP2PAddNotifyIncomingPacketQueueFullOptions {
        api_version: EOS_P2P_ADDNOTIFYINCOMINGPACKETQUEUEFULL_API_LATEST,
    };
    let qf = unsafe {
        (api.p2p_add_notify_incoming_packet_queue_full)(p2p_h, &o_qf, cd, on_packet_queue_full)
    };

    P2pNotifHandles {
        req,
        est,
        int,
        cls,
        qf,
    }
}

#[inline]
fn socket_id_ref(socket_id: &EosP2PSocketId) -> &EosP2PSocketId {
    socket_id
}

#[allow(clippy::too_many_arguments)]
fn send_single_eos_frame(
    api: &EosApi,
    p2p_h: EosHP2P,
    local_puid: EosProductUserId,
    socket_id: &EosP2PSocketId,
    remote_puid: &str,
    channel: u8,
    frame: &[u8],
    reliable: bool,
    allow_delayed: bool,
    last_limit_log: &mut Instant,
) -> i32 {
    let remote_uid = api.puid_from_str(remote_puid);
    if remote_uid.is_null() {
        return EOS_RESULT_INVALID_PARAMETERS;
    }
    let send_opts = EosP2PSendPacketOptions {
        api_version: EOS_P2P_SENDPACKET_API_LATEST,
        local_user_id: local_puid,
        remote_user_id: remote_uid,
        socket_id,
        channel,
        data_length_bytes: frame.len() as u32,
        data: frame.as_ptr() as *const c_void,
        allow_delayed_delivery: if allow_delayed { EOS_TRUE } else { EOS_FALSE },
        reliability: if reliable {
            EOS_PR_RELIABLE_ORDERED
        } else {
            EOS_PR_UNRELIABLE_UNORDERED
        },
        disable_auto_accept_connection: EOS_FALSE,
    };
    let rc = unsafe { (api.p2p_send_packet)(p2p_h, &send_opts) };
    if rc != EOS_RESULT_SUCCESS
        && (rc != EOS_RESULT_LIMIT_EXCEEDED || last_limit_log.elapsed() >= Duration::from_secs(1))
    {
        if rc == EOS_RESULT_LIMIT_EXCEEDED {
            *last_limit_log = Instant::now();
        }
        eprintln!(
            "[EOS P2P] SendPacket to {} (ch={}) failed: {}",
            &remote_puid[..remote_puid.len().min(10)],
            channel,
            api.result_str(rc)
        );
    }
    rc
}

#[allow(clippy::too_many_arguments)]
fn handle_eos_cmd(
    cmd: EosCmd,
    api: &EosApi,
    platform: EosHPlatform,
    sessions_h: EosHSessions,
    p2p_h: EosHP2P,
    local_puid: EosProductUserId,
    local_puid_str: &str,
    socket_id: &EosP2PSocketId,
    queues_ptr: *const RefCell<CallbackQueues>,
    pending_host_create: &mut Option<PendingHostCreate>,
    host_meta: &mut Option<HostSessionMeta>,
    server_rx_tx: &mut Option<Sender<EosPeerNotice>>,
    client_rx_tx: &mut Option<Sender<EosPeerNotice>>,
    active_searches: &mut HashMap<u64, ActiveSearch>,
    next_search_id: &mut u64,
    ping_waiters: &mut HashMap<u64, Sender<(String, Vec<u8>)>>,
    framer: &mut EosPacketFramer,
    reassembler: &mut EosPacketReassembler,
    priority_out_q: &mut VecDeque<(String, u8, Vec<u8>, bool)>,
    data_out_q: &mut VecDeque<(String, u8, Vec<u8>, bool)>,
    peer_data_counts: &mut HashMap<String, usize>,
    paused_peers: &mut HashSet<String>,
    established_peers: &mut HashSet<String>,
    default_force_relays: bool,
) {
    match cmd {
        EosCmd::StartHost {
            server_name,
            max_players,
            creative_mode,
            has_password,
            visibility,
            force_relays,
            server_rx_tx: rx_tx,
            reply,
        } => {
            unsafe {
                (*queues_ptr).borrow_mut().update_session_results.clear();
            }
            paused_peers.clear();
            established_peers.clear();
            data_out_q.clear();
            peer_data_counts.clear();
            reassembler.clear_all();
            apply_relay_control(api, p2p_h, force_relays || default_force_relays);
            if let Some(get_q) = api.p2p_get_packet_queue_info {
                let q_in = EosP2PGetPacketQueueInfoOptions {
                    api_version: EOS_P2P_GETPACKETQUEUEINFO_API_LATEST,
                };
                let mut q_out = EosP2PPacketQueueInfo::default();
                if unsafe { get_q(p2p_h, &q_in, &mut q_out) } == EOS_RESULT_SUCCESS {
                    eprintln!(
                        "[EOS P2P] Host queue ready: in={}/{} bytes, out={}/{} bytes",
                        q_out.incoming_packet_queue_current_size_bytes,
                        q_out.incoming_packet_queue_max_size_bytes,
                        q_out.outgoing_packet_queue_current_size_bytes,
                        q_out.outgoing_packet_queue_max_size_bytes
                    );
                }
            }
            *server_rx_tx = Some(rx_tx);
            let room_code = generate_room_code();
            let meta = HostSessionMeta {
                room_code: room_code.clone(),
                server_name,
                players_online: 1,
                max_players: max_players.max(1),
                creative_mode,
                has_password,
                visibility,
            };

            match create_or_update_eos_session(api, sessions_h, local_puid, &meta, true, queues_ptr) {
                Ok(()) => {
                    *host_meta = Some(meta);
                    *pending_host_create = Some(PendingHostCreate { room_code, reply });
                }
                Err(e) => {
                    *server_rx_tx = None;
                    let _ = reply.send(Err(e));
                }
            }
        }
        EosCmd::UpdateHostSession {
            server_name,
            players_online,
            max_players,
            creative_mode,
            has_password,
        } => {
            if let Some(meta) = host_meta {
                if meta.server_name == server_name
                    && meta.players_online == players_online
                    && meta.max_players == max_players
                    && meta.creative_mode == creative_mode
                    && meta.has_password == has_password
                {
                    return;
                }
                meta.server_name = server_name;
                meta.players_online = players_online;
                meta.max_players = max_players.max(1);
                meta.creative_mode = creative_mode;
                meta.has_password = has_password;
                let _ = create_or_update_eos_session(
                    api,
                    sessions_h,
                    local_puid,
                    meta,
                    false,
                    queues_ptr,
                );
            }
        }
        EosCmd::StopHost => {
            *server_rx_tx = None;
            *pending_host_create = None;
            let mut flush_log = Instant::now() - Duration::from_secs(10);
            while let Some((remote_puid, ch, frame, reliable)) = priority_out_q.pop_front() {
                let _ = send_single_eos_frame(
                    api,
                    p2p_h,
                    local_puid,
                    socket_id,
                    &remote_puid,
                    ch,
                    &frame,
                    reliable,
                    true,
                    &mut flush_log,
                );
            }
            data_out_q.clear();
            peer_data_counts.clear();
            paused_peers.clear();
            established_peers.clear();
            reassembler.clear_all();
            if host_meta.take().is_some() {
                let c_name = CString::new(EOS_SESSION_NAME).unwrap();
                let opts = EosSessionsDestroySessionOptions {
                    api_version: EOS_SESSIONS_DESTROYSESSION_API_LATEST,
                    session_name: c_name.as_ptr(),
                };
                unsafe {
                    (api.sessions_destroy_session)(
                        sessions_h,
                        &opts,
                        queues_ptr as *mut c_void,
                        on_destroy_session,
                    );
                }
            }
            let close_all = EosP2PCloseConnectionsOptions {
                api_version: EOS_P2P_CLOSECONNECTIONS_API_LATEST,
                local_user_id: local_puid,
                socket_id,
            };
            unsafe {
                let _ = (api.p2p_close_connections)(p2p_h, &close_all);
            }
        }
        EosCmd::StartClient {
            force_relays,
            client_rx_tx: rx_tx,
            reply,
        } => {
            paused_peers.clear();
            established_peers.clear();
            data_out_q.clear();
            peer_data_counts.clear();
            reassembler.clear_all();
            apply_relay_control(api, p2p_h, force_relays || default_force_relays);
            if let Some(get_q) = api.p2p_get_packet_queue_info {
                let q_in = EosP2PGetPacketQueueInfoOptions {
                    api_version: EOS_P2P_GETPACKETQUEUEINFO_API_LATEST,
                };
                let mut q_out = EosP2PPacketQueueInfo::default();
                if unsafe { get_q(p2p_h, &q_in, &mut q_out) } == EOS_RESULT_SUCCESS {
                    eprintln!(
                        "[EOS P2P] Client queue ready: in={}/{} bytes, out={}/{} bytes",
                        q_out.incoming_packet_queue_current_size_bytes,
                        q_out.incoming_packet_queue_max_size_bytes,
                        q_out.outgoing_packet_queue_current_size_bytes,
                        q_out.outgoing_packet_queue_max_size_bytes
                    );
                }
            }
            *client_rx_tx = Some(rx_tx);
            let _ = reply.send(Ok(local_puid_str.to_string()));
        }
        EosCmd::StopClient { host_puid, ack } => {
            *client_rx_tx = None;
            let mut flush_log = Instant::now() - Duration::from_secs(10);
            let had_prio = !priority_out_q.is_empty();
            while let Some((remote_puid, ch, frame, reliable)) = priority_out_q.pop_front() {
                let _ = send_single_eos_frame(
                    api,
                    p2p_h,
                    local_puid,
                    socket_id,
                    &remote_puid,
                    ch,
                    &frame,
                    reliable,
                    true,
                    &mut flush_log,
                );
            }
            if had_prio && ack.is_some() {
                unsafe {
                    (api.platform_tick)(platform);
                }
                thread::sleep(Duration::from_millis(4));
            }
            data_out_q.clear();
            peer_data_counts.clear();
            paused_peers.clear();
            established_peers.clear();
            if let Some(hp) = host_puid {
                reassembler.clear_peer(&hp);
                let remote_uid = api.puid_from_str(&hp);
                if !remote_uid.is_null() {
                    let close_opts = EosP2PCloseConnectionOptions {
                        api_version: EOS_P2P_CLOSECONNECTION_API_LATEST,
                        local_user_id: local_puid,
                        remote_user_id: remote_uid,
                        socket_id,
                    };
                    unsafe {
                        let _ = (api.p2p_close_connection)(p2p_h, &close_opts);
                    }
                    if ack.is_some() {
                        unsafe {
                            (api.platform_tick)(platform);
                        }
                        thread::sleep(Duration::from_millis(8));
                        unsafe {
                            (api.platform_tick)(platform);
                        }
                    }
                }
            } else {
                reassembler.clear_all();
            }
            if let Some(tx) = ack {
                let _ = tx.send(());
            }
        }
        EosCmd::ClosePeer { remote_puid } => {
            paused_peers.insert(remote_puid.clone());
            established_peers.remove(&remote_puid);
            reassembler.clear_peer(&remote_puid);
            priority_out_q.retain(|(rp, ..)| rp != &remote_puid);
            data_out_q.retain(|(rp, ..)| rp != &remote_puid);
            peer_data_counts.remove(&remote_puid);
            let remote_uid = api.puid_from_str(&remote_puid);
            if !remote_uid.is_null() {
                let close_opts = EosP2PCloseConnectionOptions {
                    api_version: EOS_P2P_CLOSECONNECTION_API_LATEST,
                    local_user_id: local_puid,
                    remote_user_id: remote_uid,
                    socket_id,
                };
                unsafe {
                    let _ = (api.p2p_close_connection)(p2p_h, &close_opts);
                }
            }
        }
        EosCmd::SearchPublicRooms { reply } => {
            let sid = *next_search_id;
            *next_search_id += 1;
            match start_session_search(api, sessions_h, local_puid, None, sid, queues_ptr) {
                Ok(handle) => {
                    active_searches.insert(
                        sid,
                        ActiveSearch {
                            handle,
                            exact_room_code: None,
                            reply,
                            reply_single: None,
                            created: Instant::now(),
                        },
                    );
                }
                Err(e) => {
                    let _ = reply.send(Err(e));
                }
            }
        }
        EosCmd::FindRoomByCode { room_code, reply } => {
            let sid = *next_search_id;
            *next_search_id += 1;
            let (dummy_tx, _) = unbounded();
            match start_session_search(
                api,
                sessions_h,
                local_puid,
                Some(&room_code),
                sid,
                queues_ptr,
            ) {
                Ok(handle) => {
                    active_searches.insert(
                        sid,
                        ActiveSearch {
                            handle,
                            exact_room_code: Some(room_code),
                            reply: dummy_tx,
                            reply_single: Some(reply),
                            created: Instant::now(),
                        },
                    );
                }
                Err(e) => {
                    let _ = reply.send(Err(e));
                }
            }
        }
        EosCmd::SendPacket {
            remote_puid,
            channel,
            data,
            reliable,
        } => {
            let is_high_prio = channel == EOS_CH_PING_REQ
                || channel == EOS_CH_PING_RESP
                || data.starts_with(b"ANTK")
                || data.starts_with(b"ANTH")
                || data.starts_with(b"ANTP")
                || data.starts_with(b"ANTQ");
            let peer_queued = peer_data_counts.get(&remote_puid).copied().unwrap_or(0);
            if !is_high_prio && (paused_peers.contains(&remote_puid) || peer_queued >= 8192) {
                return;
            }
            if data.starts_with(b"ANTH") || data.starts_with(b"ANTP") || data.starts_with(b"ANTK") {
                paused_peers.remove(&remote_puid);
            }
            if let Ok(frames) = framer.fragment(&data) {
                for frame in frames {
                    if is_high_prio {
                        priority_out_q.push_back((remote_puid.clone(), channel, frame, reliable));
                    } else {
                        *peer_data_counts.entry(remote_puid.clone()).or_insert(0) += 1;
                        data_out_q.push_back((remote_puid.clone(), channel, frame, reliable));
                    }
                }
            }
        }
        EosCmd::RegisterPingChannel { nonce, tx } => {
            ping_waiters.insert(nonce, tx);
        }
        EosCmd::UnregisterPingChannel { nonce } => {
            ping_waiters.remove(&nonce);
        }
    }
}

fn create_or_update_eos_session(
    api: &EosApi,
    sessions_h: EosHSessions,
    local_puid: EosProductUserId,
    meta: &HostSessionMeta,
    is_create: bool,
    queues_ptr: *const RefCell<CallbackQueues>,
) -> Result<(), String> {
    let c_sess_name = CString::new(EOS_SESSION_NAME).unwrap();
    let c_bucket = CString::new(EOS_BUCKET_ID).unwrap();
    let mut mod_h: EosHSessionModification = std::ptr::null_mut();

    let rc = if is_create {
        let opts = EosSessionsCreateSessionModificationOptions {
            api_version: EOS_SESSIONS_CREATESESSIONMODIFICATION_API_LATEST,
            session_name: c_sess_name.as_ptr(),
            bucket_id: c_bucket.as_ptr(),
            max_players: meta.max_players as u32,
            local_user_id: local_puid,
            presence_enabled: EOS_FALSE,
            session_id: std::ptr::null(),
            sanctions_enabled: EOS_FALSE,
            allowed_platform_ids: std::ptr::null(),
            allowed_platform_ids_count: 0,
        };
        unsafe { (api.sessions_create_session_modification)(sessions_h, &opts, &mut mod_h) }
    } else {
        let opts = EosSessionsUpdateSessionModificationOptions {
            api_version: EOS_SESSIONS_UPDATESESSIONMODIFICATION_API_LATEST,
            session_name: c_sess_name.as_ptr(),
        };
        unsafe { (api.sessions_update_session_modification)(sessions_h, &opts, &mut mod_h) }
    };

    if rc != EOS_RESULT_SUCCESS || mod_h.is_null() {
        return Err(format!("EOS SessionModification failed: {}", api.result_str(rc)));
    }

    if is_create {
        let c_host_tag = CString::new(EOS_HOST_ADDRESS_TAG).unwrap();
        let host_opts = EosSessionModificationSetHostAddressOptions {
            api_version: EOS_SESSIONMODIFICATION_SETHOSTADDRESS_API_LATEST,
            host_address: c_host_tag.as_ptr(),
        };
        let perm_opts = EosSessionModificationSetPermissionLevelOptions {
            api_version: EOS_SESSIONMODIFICATION_SETPERMISSIONLEVEL_API_LATEST,
            permission_level: EOS_OSPF_PUBLIC_ADVERTISED,
        };
        let jip_opts = EosSessionModificationSetJoinInProgressAllowedOptions {
            api_version: EOS_SESSIONMODIFICATION_SETJOININPROGRESSALLOWED_API_LATEST,
            allow_join_in_progress: EOS_TRUE,
        };
        let inv_opts = EosSessionModificationSetInvitesAllowedOptions {
            api_version: EOS_SESSIONMODIFICATION_SETINVITESALLOWED_API_LATEST,
            invites_allowed: EOS_FALSE,
        };
        unsafe {
            let _ = (api.session_modification_set_host_address)(mod_h, &host_opts);
            let _ = (api.session_modification_set_permission_level)(mod_h, &perm_opts);
            let _ = (api.session_modification_set_join_in_progress_allowed)(mod_h, &jip_opts);
            let _ = (api.session_modification_set_invites_allowed)(mod_h, &inv_opts);
        }
    } else {
        let max_opts = EosSessionModificationSetMaxPlayersOptions {
            api_version: EOS_SESSIONMODIFICATION_SETMAXPLAYERS_API_LATEST,
            max_players: meta.max_players as u32,
        };
        unsafe {
            let _ = (api.session_modification_set_max_players)(mod_h, &max_opts);
        }
    }

    let safe_name: String = meta
        .server_name
        .chars()
        .filter(|c| !c.is_control())
        .take(48)
        .collect();
    add_attr_str(api, mod_h, "ROOM_CODE", &meta.room_code);
    add_attr_str(api, mod_h, "VISIBILITY", meta.visibility.as_attr());
    add_attr_str(api, mod_h, "SRV_NAME", &safe_name);
    add_attr_bool(api, mod_h, "HAS_PASS", meta.has_password);
    add_attr_bool(api, mod_h, "CREATIVE", meta.creative_mode);
    add_attr_int(api, mod_h, "PLY_ON", meta.players_online as i64);
    add_attr_int(api, mod_h, "PLY_MAX", meta.max_players as i64);
    add_attr_int(api, mod_h, "PROTO_V", PROTOCOL_VERSION as i64);

    let upd_opts = EosSessionsUpdateSessionOptions {
        api_version: EOS_SESSIONS_UPDATESESSION_API_LATEST,
        session_modification_handle: mod_h,
    };
    unsafe {
        (api.sessions_update_session)(
            sessions_h,
            &upd_opts,
            queues_ptr as *mut c_void,
            on_update_session,
        );
        (api.session_modification_release)(mod_h);
    }
    Ok(())
}

fn add_attr_str(api: &EosApi, mod_h: EosHSessionModification, key: &str, val: &str) {
    let Ok(ck) = CString::new(key) else { return };
    let Ok(cv) = CString::new(val) else { return };
    let attr = EosSessionsAttributeData {
        api_version: EOS_SESSIONS_ATTRIBUTEDATA_API_LATEST,
        key: ck.as_ptr(),
        value: EosSessionAttributeValue {
            as_utf8: cv.as_ptr(),
        },
        value_type: EOS_AT_STRING,
    };
    let opts = EosSessionModificationAddAttributeOptions {
        api_version: EOS_SESSIONMODIFICATION_ADDATTRIBUTE_API_LATEST,
        session_attribute: &attr,
        advertisement_type: EOS_SAAT_ADVERTISE,
    };
    unsafe {
        let _ = (api.session_modification_add_attribute)(mod_h, &opts);
    }
}

fn add_attr_bool(api: &EosApi, mod_h: EosHSessionModification, key: &str, val: bool) {
    let Ok(ck) = CString::new(key) else { return };
    let attr = EosSessionsAttributeData {
        api_version: EOS_SESSIONS_ATTRIBUTEDATA_API_LATEST,
        key: ck.as_ptr(),
        value: EosSessionAttributeValue {
            as_bool: if val { EOS_TRUE } else { EOS_FALSE },
        },
        value_type: EOS_AT_BOOLEAN,
    };
    let opts = EosSessionModificationAddAttributeOptions {
        api_version: EOS_SESSIONMODIFICATION_ADDATTRIBUTE_API_LATEST,
        session_attribute: &attr,
        advertisement_type: EOS_SAAT_ADVERTISE,
    };
    unsafe {
        let _ = (api.session_modification_add_attribute)(mod_h, &opts);
    }
}

fn add_attr_int(api: &EosApi, mod_h: EosHSessionModification, key: &str, val: i64) {
    let Ok(ck) = CString::new(key) else { return };
    let attr = EosSessionsAttributeData {
        api_version: EOS_SESSIONS_ATTRIBUTEDATA_API_LATEST,
        key: ck.as_ptr(),
        value: EosSessionAttributeValue { as_int64: val },
        value_type: EOS_AT_INT64,
    };
    let opts = EosSessionModificationAddAttributeOptions {
        api_version: EOS_SESSIONMODIFICATION_ADDATTRIBUTE_API_LATEST,
        session_attribute: &attr,
        advertisement_type: EOS_SAAT_ADVERTISE,
    };
    unsafe {
        let _ = (api.session_modification_add_attribute)(mod_h, &opts);
    }
}

fn start_session_search(
    api: &EosApi,
    sessions_h: EosHSessions,
    local_puid: EosProductUserId,
    exact_room_code: Option<&str>,
    search_id: u64,
    queues_ptr: *const RefCell<CallbackQueues>,
) -> Result<EosHSessionSearch, String> {
    let mut search_h: EosHSessionSearch = std::ptr::null_mut();
    let max_res = if exact_room_code.is_some() {
        10
    } else {
        EOS_SESSIONS_MAX_SEARCH_RESULTS
    };
    let cr_opts = EosSessionsCreateSessionSearchOptions {
        api_version: EOS_SESSIONS_CREATESESSIONSEARCH_API_LATEST,
        max_search_results: max_res,
    };
    let rc = unsafe { (api.sessions_create_session_search)(sessions_h, &cr_opts, &mut search_h) };
    if rc != EOS_RESULT_SUCCESS || search_h.is_null() {
        return Err(format!("CreateSessionSearch failed: {}", api.result_str(rc)));
    }

    let max_opts = EosSessionSearchSetMaxResultsOptions {
        api_version: EOS_SESSIONSEARCH_SETMAXRESULTS_API_LATEST,
        max_search_results: max_res,
    };
    unsafe {
        let _ = (api.session_search_set_max_results)(search_h, &max_opts);
    }

    let c_bucket_key = CString::new("bucket").unwrap();
    let c_bucket_val = CString::new(EOS_BUCKET_ID).unwrap();
    let bucket_attr = EosSessionsAttributeData {
        api_version: EOS_SESSIONS_ATTRIBUTEDATA_API_LATEST,
        key: c_bucket_key.as_ptr(),
        value: EosSessionAttributeValue {
            as_utf8: c_bucket_val.as_ptr(),
        },
        value_type: EOS_AT_STRING,
    };
    let bucket_param = EosSessionSearchSetParameterOptions {
        api_version: EOS_SESSIONSEARCH_SETPARAMETER_API_LATEST,
        parameter: &bucket_attr,
        comparison_op: EOS_CO_EQUAL,
    };
    unsafe {
        let _ = (api.session_search_set_parameter)(search_h, &bucket_param);
    }

    if let Some(code) = exact_room_code {
        let ck = CString::new("ROOM_CODE").unwrap();
        let cv = CString::new(code).unwrap();
        let attr = EosSessionsAttributeData {
            api_version: EOS_SESSIONS_ATTRIBUTEDATA_API_LATEST,
            key: ck.as_ptr(),
            value: EosSessionAttributeValue {
                as_utf8: cv.as_ptr(),
            },
            value_type: EOS_AT_STRING,
        };
        let param = EosSessionSearchSetParameterOptions {
            api_version: EOS_SESSIONSEARCH_SETPARAMETER_API_LATEST,
            parameter: &attr,
            comparison_op: EOS_CO_EQUAL,
        };
        unsafe {
            let _ = (api.session_search_set_parameter)(search_h, &param);
        }
    } else {
        let ck = CString::new("VISIBILITY").unwrap();
        let cv = CString::new("public").unwrap();
        let attr = EosSessionsAttributeData {
            api_version: EOS_SESSIONS_ATTRIBUTEDATA_API_LATEST,
            key: ck.as_ptr(),
            value: EosSessionAttributeValue {
                as_utf8: cv.as_ptr(),
            },
            value_type: EOS_AT_STRING,
        };
        let param = EosSessionSearchSetParameterOptions {
            api_version: EOS_SESSIONSEARCH_SETPARAMETER_API_LATEST,
            parameter: &attr,
            comparison_op: EOS_CO_EQUAL,
        };
        unsafe {
            let _ = (api.session_search_set_parameter)(search_h, &param);
        }
    }

    let find_opts = EosSessionSearchFindOptions {
        api_version: EOS_SESSIONSEARCH_FIND_API_LATEST,
        local_user_id: local_puid,
    };
    let cb_box = Box::into_raw(Box::new(SearchCallbackBox {
        queues: queues_ptr,
        search_id,
    }));
    unsafe {
        (api.session_search_find)(
            search_h,
            &find_opts,
            cb_box as *mut c_void,
            on_session_search_find,
        );
    }
    Ok(search_h)
}

fn read_search_results(api: &EosApi, search_h: EosHSessionSearch) -> Vec<EosRoomInfo> {
    let cnt_opts = EosSessionSearchGetSearchResultCountOptions {
        api_version: EOS_SESSIONSEARCH_GETSEARCHRESULTCOUNT_API_LATEST,
    };
    let count = unsafe { (api.session_search_get_search_result_count)(search_h, &cnt_opts) };
    let mut rooms = Vec::with_capacity(count as usize);

    for i in 0..count {
        let copy_opts = EosSessionSearchCopySearchResultByIndexOptions {
            api_version: EOS_SESSIONSEARCH_COPYSEARCHRESULTBYINDEX_API_LATEST,
            session_index: i,
        };
        let mut details: EosHSessionDetails = std::ptr::null_mut();
        let rc = unsafe {
            (api.session_search_copy_search_result_by_index)(search_h, &copy_opts, &mut details)
        };
        if rc != EOS_RESULT_SUCCESS || details.is_null() {
            continue;
        }

        let info_opts = EosSessionDetailsCopyInfoOptions {
            api_version: EOS_SESSIONDETAILS_COPYINFO_API_LATEST,
        };
        let mut info_ptr: *mut EosSessionDetailsInfo = std::ptr::null_mut();
        let rc_info =
            unsafe { (api.session_details_copy_info)(details, &info_opts, &mut info_ptr) };
        if rc_info == EOS_RESULT_SUCCESS && !info_ptr.is_null() {
            let host_puid_opt = unsafe { api.puid_to_string_opt((*info_ptr).owner_user_id) };
            unsafe {
                (api.session_details_info_release)(info_ptr);
            }
            if let Some(host_puid) = host_puid_opt {
                let room_code = read_attr_str(api, details, "ROOM_CODE").unwrap_or_default();
                let server_name = read_attr_str(api, details, "SRV_NAME")
                    .unwrap_or_else(|| "Anterio World".to_string());
                let has_password = read_attr_bool(api, details, "HAS_PASS").unwrap_or(true);
                let creative_mode = read_attr_bool(api, details, "CREATIVE").unwrap_or(true);
                let players_online =
                    read_attr_int(api, details, "PLY_ON").unwrap_or(1).clamp(0, 999) as u16;
                let max_players =
                    read_attr_int(api, details, "PLY_MAX").unwrap_or(32).clamp(1, 999) as u16;
                let protocol_version =
                    read_attr_int(api, details, "PROTO_V").unwrap_or(1).max(1) as u32;

                if !room_code.is_empty() {
                    rooms.push(EosRoomInfo {
                        room_code,
                        host_puid,
                        server_name,
                        players_online,
                        max_players,
                        creative_mode,
                        has_password,
                        protocol_version,
                    });
                }
            }
        }
        unsafe {
            (api.session_details_release)(details);
        }
    }

    rooms
}

fn read_attr_str(api: &EosApi, details: EosHSessionDetails, key: &str) -> Option<String> {
    let ck = CString::new(key).ok()?;
    let opts = EosSessionDetailsCopySessionAttributeByKeyOptions {
        api_version: EOS_SESSIONDETAILS_COPYSESSIONATTRIBUTEBYKEY_API_LATEST,
        attr_key: ck.as_ptr(),
    };
    let mut attr_ptr: *mut EosSessionDetailsAttribute = std::ptr::null_mut();
    let rc = unsafe {
        (api.session_details_copy_session_attribute_by_key)(details, &opts, &mut attr_ptr)
    };
    if rc != EOS_RESULT_SUCCESS || attr_ptr.is_null() {
        return None;
    }
    let out = unsafe {
        let data = (*attr_ptr).data;
        if !data.is_null() && (*data).value_type == EOS_AT_STRING && !(*data).value.as_utf8.is_null()
        {
            Some(CStr::from_ptr((*data).value.as_utf8).to_string_lossy().into_owned())
        } else {
            None
        }
    };
    unsafe {
        (api.session_details_attribute_release)(attr_ptr);
    }
    out
}

fn read_attr_bool(api: &EosApi, details: EosHSessionDetails, key: &str) -> Option<bool> {
    let ck = CString::new(key).ok()?;
    let opts = EosSessionDetailsCopySessionAttributeByKeyOptions {
        api_version: EOS_SESSIONDETAILS_COPYSESSIONATTRIBUTEBYKEY_API_LATEST,
        attr_key: ck.as_ptr(),
    };
    let mut attr_ptr: *mut EosSessionDetailsAttribute = std::ptr::null_mut();
    let rc = unsafe {
        (api.session_details_copy_session_attribute_by_key)(details, &opts, &mut attr_ptr)
    };
    if rc != EOS_RESULT_SUCCESS || attr_ptr.is_null() {
        return None;
    }
    let out = unsafe {
        let data = (*attr_ptr).data;
        if !data.is_null() && (*data).value_type == EOS_AT_BOOLEAN {
            Some((*data).value.as_bool == EOS_TRUE)
        } else {
            None
        }
    };
    unsafe {
        (api.session_details_attribute_release)(attr_ptr);
    }
    out
}

fn read_attr_int(api: &EosApi, details: EosHSessionDetails, key: &str) -> Option<i64> {
    let ck = CString::new(key).ok()?;
    let opts = EosSessionDetailsCopySessionAttributeByKeyOptions {
        api_version: EOS_SESSIONDETAILS_COPYSESSIONATTRIBUTEBYKEY_API_LATEST,
        attr_key: ck.as_ptr(),
    };
    let mut attr_ptr: *mut EosSessionDetailsAttribute = std::ptr::null_mut();
    let rc = unsafe {
        (api.session_details_copy_session_attribute_by_key)(details, &opts, &mut attr_ptr)
    };
    if rc != EOS_RESULT_SUCCESS || attr_ptr.is_null() {
        return None;
    }
    let out = unsafe {
        let data = (*attr_ptr).data;
        if !data.is_null() && (*data).value_type == EOS_AT_INT64 {
            Some((*data).value.as_int64)
        } else {
            None
        }
    };
    unsafe {
        (api.session_details_attribute_release)(attr_ptr);
    }
    out
}