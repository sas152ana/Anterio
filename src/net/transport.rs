use bincode::{Decode, Encode};
use crossbeam_channel::{unbounded, Receiver};
use renet::{ChannelConfig, ClientId, ConnectionConfig, RenetClient, RenetServer, SendType, ServerEvent};
use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use crate::net::address::parse_and_resolve_server_addr;
use crate::net::crypto::{generate_random_32, generate_random_u64, EphemeralKeyPair, SessionCipher};
use crate::net::eos_service::{
    EosHostOptions, EosPeerNotice, EosRoomInfo, EosService, EOS_CH_C2S, EOS_CH_PING_REQ,
    EOS_CH_PING_RESP, EOS_CH_S2C, EOS_CONNECTION_CLOSED_REASON_CLOSED_BY_PEER,
};
use crate::net::protocol::{
    ServerPingInfo, CHANNEL_RELIABLE_ORDERED, CHANNEL_UNRELIABLE, DEFAULT_SERVER_PORT,
    MAX_NET_TEXTURE_BYTES, MAX_PACKET_BYTES, PROTOCOL_VERSION,
};

const MAGIC_PING: &[u8; 4] = b"ANTP";
const MAGIC_HANDSHAKE: &[u8; 4] = b"ANTH";
const MAGIC_DATA: &[u8; 4] = b"ANTD";
const MAGIC_REJECT: &[u8; 4] = b"ANTX";
const MAGIC_KEEPALIVE: &[u8; 4] = b"ANTK";
const MAGIC_DISCONNECT: &[u8; 4] = b"ANTQ";

const HEARTBEAT_INTERVAL: Duration = Duration::from_millis(1500);
const CONNECTION_TIMEOUT_UDP: Duration = Duration::from_secs(12);
const CONNECTION_TIMEOUT_EOS: Duration = Duration::from_secs(28);

#[cfg(target_os = "windows")]
fn set_udp_socket_buffers(socket: &UdpSocket, size_bytes: i32) {
    use std::os::windows::io::AsRawSocket;
    use std::sync::OnceLock;
    struct Ws2(
        #[allow(dead_code)] libloading::Library,
        unsafe extern "system" fn(usize, i32, i32, *const i8, i32) -> i32,
    );
    unsafe impl Send for Ws2 {}
    unsafe impl Sync for Ws2 {}
    static WS2: OnceLock<Option<Ws2>> = OnceLock::new();
    if let Some(ws) = WS2
        .get_or_init(|| unsafe {
            let lib = libloading::Library::new("ws2_32.dll").ok()?;
            let f = *lib
                .get::<unsafe extern "system" fn(usize, i32, i32, *const i8, i32) -> i32>(
                    b"setsockopt\0",
                )
                .ok()?;
            Some(Ws2(lib, f))
        })
        .as_ref()
    {
        let raw = socket.as_raw_socket() as usize;
        const SOL_SOCKET: i32 = 0xFFFF;
        const SO_SNDBUF: i32 = 0x1001;
        const SO_RCVBUF: i32 = 0x1002;
        unsafe {
            let _ = (ws.1)(
                raw,
                SOL_SOCKET,
                SO_SNDBUF,
                &size_bytes as *const i32 as *const i8,
                4,
            );
            let _ = (ws.1)(
                raw,
                SOL_SOCKET,
                SO_RCVBUF,
                &size_bytes as *const i32 as *const i8,
                4,
            );
        }
    }
}

#[cfg(unix)]
fn set_udp_socket_buffers(socket: &UdpSocket, size_bytes: i32) {
    use std::os::unix::io::AsRawFd;
    unsafe extern "C" {
        fn setsockopt(
            fd: i32,
            level: i32,
            optname: i32,
            optval: *const std::ffi::c_void,
            optlen: u32,
        ) -> i32;
    }
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd"
    ))]
    const SOL_SOCKET: i32 = 0xffff;
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd"
    )))]
    const SOL_SOCKET: i32 = 1;
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd"
    ))]
    const SO_SNDBUF: i32 = 0x1001;
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd"
    )))]
    const SO_SNDBUF: i32 = 7;
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd"
    ))]
    const SO_RCVBUF: i32 = 0x1002;
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd"
    )))]
    const SO_RCVBUF: i32 = 8;

    let fd = socket.as_raw_fd();
    unsafe {
        let _ = setsockopt(
            fd,
            SOL_SOCKET,
            SO_SNDBUF,
            &size_bytes as *const i32 as *const std::ffi::c_void,
            4,
        );
        let _ = setsockopt(
            fd,
            SOL_SOCKET,
            SO_RCVBUF,
            &size_bytes as *const i32 as *const std::ffi::c_void,
            4,
        );
    }
}

#[derive(Debug, Clone, Encode, Decode)]
enum HandshakePacket {
    ClientHello {
        protocol_version: u32,
        client_pub: [u8; 32],
        client_salt: u64,
    },
    ServerChallenge {
        server_pub: [u8; 32],
        server_nonce: [u8; 32],
        assigned_client_id: u64,
    },
    ClientReady {
        encrypted_ack: Vec<u8>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode)]
pub enum TransportRejectReason {
    ProtocolMismatch(u32),
    ServerFull,
    RateLimited,
    BadHandshake,
}

#[derive(Debug, Clone)]
pub enum TransportEvent {
    ClientConnected {
        client_id: u64,
        auth_nonce: [u8; 32],
        is_local: bool,
    },
    ClientDisconnected {
        client_id: u64,
    },
}

pub fn build_connection_config() -> ConnectionConfig {
    let reliable_bytes = (MAX_NET_TEXTURE_BYTES + 8 * 1024 * 1024).min(MAX_PACKET_BYTES);
    let channels = vec![
        ChannelConfig {
            channel_id: CHANNEL_RELIABLE_ORDERED,
            max_memory_usage_bytes: reliable_bytes,
            send_type: SendType::ReliableOrdered {
                resend_time: Duration::from_millis(200),
            },
        },
        ChannelConfig {
            channel_id: CHANNEL_UNRELIABLE,
            max_memory_usage_bytes: 2 * 1024 * 1024,
            send_type: SendType::Unreliable,
        },
    ];
    ConnectionConfig {
        available_bytes_per_tick: 512 * 1024,
        server_channels_config: channels.clone(),
        client_channels_config: channels,
    }
}

pub fn build_eos_connection_config() -> ConnectionConfig {
    let reliable_bytes = (MAX_NET_TEXTURE_BYTES + 8 * 1024 * 1024).min(MAX_PACKET_BYTES);
    let channels = vec![
        ChannelConfig {
            channel_id: CHANNEL_RELIABLE_ORDERED,
            max_memory_usage_bytes: reliable_bytes,
            send_type: SendType::ReliableOrdered {
                resend_time: Duration::from_millis(450),
            },
        },
        ChannelConfig {
            channel_id: CHANNEL_UNRELIABLE,
            max_memory_usage_bytes: 2 * 1024 * 1024,
            send_type: SendType::Unreliable,
        },
    ];
    ConnectionConfig {
        available_bytes_per_tick: 64 * 1024,
        server_channels_config: channels.clone(),
        client_channels_config: channels,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PeerEndpoint {
    Udp(SocketAddr),
    Eos(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum RateLimitKey {
    Ip(IpAddr),
    Puid(String),
}

impl PeerEndpoint {
    fn rate_limit_key(&self) -> RateLimitKey {
        match self {
            PeerEndpoint::Udp(sa) => RateLimitKey::Ip(sa.ip()),
            PeerEndpoint::Eos(puid) => RateLimitKey::Puid(puid.clone()),
        }
    }
}

struct PendingHandshake {
    client_id: ClientId,
    client_pub: [u8; 32],
    server_pub: [u8; 32],
    server_nonce: [u8; 32],
    cipher: SessionCipher,
    created: Instant,
}

struct ConnectedClient {
    endpoint: PeerEndpoint,
    cipher: SessionCipher,
    last_heard: Instant,
    last_keepalive_sent: Instant,
}

enum ServerBackend {
    Udp {
        socket: UdpSocket,
        recv_buf: Vec<u8>,
    },
    Eos {
        rx: Receiver<EosPeerNotice>,
        room_code: String,
    },
}

#[derive(Debug, Clone, Default)]
pub struct ServerTransportDiag {
    pub bind_addr: String,
    pub is_eos: bool,
    pub udp_rx_packets: u64,
    pub hello_packets: u64,
    pub ping_packets: u64,
    pub last_remote_peer: Option<String>,
    pub last_rx_at: Option<Instant>,
    pub last_event_note: String,
}

pub struct TransportServer {
    backend: ServerBackend,
    renet: RenetServer,
    ping_info: Arc<RwLock<ServerPingInfo>>,
    pub diag: Arc<RwLock<ServerTransportDiag>>,
    max_clients: usize,
    next_client_id: u64,
    pending: HashMap<PeerEndpoint, PendingHandshake>,
    clients: HashMap<ClientId, ConnectedClient>,
    endpoint_to_id: HashMap<PeerEndpoint, ClientId>,
    local_client_id: Option<ClientId>,
    local_client_rx_queue: Vec<Vec<u8>>,
    local_server_rx_queue: Vec<Vec<u8>>,
    failed_attempts: HashMap<RateLimitKey, (u32, Instant)>,
    backend_shut_down: bool,
}

impl TransportServer {
    pub fn bind(
        bind_addr: SocketAddr,
        max_clients: u16,
        ping_info: Arc<RwLock<ServerPingInfo>>,
    ) -> Result<Self, String> {
        let socket = UdpSocket::bind(bind_addr).map_err(|e| format!("Bind UDP {}: {}", bind_addr, e))?;
        set_udp_socket_buffers(&socket, 2 * 1024 * 1024);
        socket
            .set_nonblocking(true)
            .map_err(|e| format!("Failed set_nonblocking: {}", e))?;
        let actual_str = socket
            .local_addr()
            .map(|a| a.to_string())
            .unwrap_or_else(|_| bind_addr.to_string());
        eprintln!("[NET SERVER] UDP socket bound on {}", actual_str);
        let diag = Arc::new(RwLock::new(ServerTransportDiag {
            bind_addr: actual_str,
            is_eos: false,
            ..Default::default()
        }));
        Ok(Self {
            backend: ServerBackend::Udp {
                socket,
                recv_buf: vec![0u8; 65535],
            },
            renet: RenetServer::new(build_connection_config()),
            ping_info,
            diag,
            max_clients: max_clients.max(1) as usize,
            next_client_id: 2,
            pending: HashMap::new(),
            clients: HashMap::new(),
            endpoint_to_id: HashMap::new(),
            local_client_id: None,
            local_client_rx_queue: Vec::new(),
            local_server_rx_queue: Vec::new(),
            failed_attempts: HashMap::new(),
            backend_shut_down: false,
        })
    }

    pub fn bind_eos(
        max_clients: u16,
        ping_info: Arc<RwLock<ServerPingInfo>>,
        eos_opts: &EosHostOptions,
    ) -> Result<Self, String> {
        let info = ping_info.read().unwrap().clone();
        let (rx_tx, rx) = unbounded();
        let (room_code, _local_puid) = EosService::global().start_host_session(
            info.server_name,
            max_clients,
            info.creative_mode,
            info.has_password,
            eos_opts,
            rx_tx,
        )?;
        eprintln!("[NET SERVER] EOS P2P session active (room_code={})", room_code);
        let diag = Arc::new(RwLock::new(ServerTransportDiag {
            bind_addr: format!("EOS:{}", room_code),
            is_eos: true,
            ..Default::default()
        }));
        Ok(Self {
            backend: ServerBackend::Eos {
                rx,
                room_code,
            },
            renet: RenetServer::new(build_eos_connection_config()),
            ping_info,
            diag,
            max_clients: max_clients.max(1) as usize,
            next_client_id: 2,
            pending: HashMap::new(),
            clients: HashMap::new(),
            endpoint_to_id: HashMap::new(),
            local_client_id: None,
            local_client_rx_queue: Vec::new(),
            local_server_rx_queue: Vec::new(),
            failed_attempts: HashMap::new(),
            backend_shut_down: false,
        })
    }

    pub fn local_addr(&self) -> Result<SocketAddr, String> {
        match &self.backend {
            ServerBackend::Udp { socket, .. } => socket.local_addr().map_err(|e| e.to_string()),
            ServerBackend::Eos { .. } => Ok(SocketAddr::from(([0, 0, 0, 0], 0))),
        }
    }

    pub fn eos_room_code(&self) -> Option<String> {
        match &self.backend {
            ServerBackend::Eos { room_code, .. } => Some(room_code.clone()),
            ServerBackend::Udp { .. } => None,
        }
    }

    pub fn is_eos(&self) -> bool {
        matches!(self.backend, ServerBackend::Eos { .. })
    }

    pub fn sync_eos_session_meta(&self) {
        if self.is_eos() {
            let info = self.ping_info.read().unwrap().clone();
            EosService::global().update_host_session(
                info.server_name,
                info.players_online,
                info.max_players,
                info.creative_mode,
                info.has_password,
            );
        }
    }

    pub fn shutdown_backend(&mut self) {
        if !self.backend_shut_down {
            self.backend_shut_down = true;
            if self.is_eos() {
                EosService::global().stop_host_session();
            }
        }
    }

    pub fn register_local_host_client(&mut self) -> u64 {
        let cid = 1u64;
        self.local_client_id = Some(cid);
        cid
    }

    pub fn push_from_local_client(&mut self, bytes: Vec<u8>) {
        self.local_server_rx_queue.push(bytes);
    }

    pub fn drain_to_local_client(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.local_client_rx_queue)
    }

    pub fn record_auth_failure(&mut self, client_id: u64) {
        if let Some(c) = self.clients.get(&client_id) {
            let key = c.endpoint.rate_limit_key();
            let entry = self.failed_attempts.entry(key).or_insert((0, Instant::now()));
            if entry.1.elapsed() > Duration::from_secs(60) {
                *entry = (1, Instant::now());
            } else {
                entry.0 = entry.0.saturating_add(1);
                entry.1 = Instant::now();
            }
        }
    }

    pub fn clear_auth_failures(&mut self, client_id: u64) {
        if let Some(c) = self.clients.get(&client_id) {
            self.failed_attempts.remove(&c.endpoint.rate_limit_key());
        }
    }

    fn is_rate_limited(&self, key: &RateLimitKey) -> bool {
        if let Some(&(count, last)) = self.failed_attempts.get(key) {
            if count >= 6 && last.elapsed() < Duration::from_secs(12) {
                return true;
            }
        }
        false
    }

    fn send_raw_to(&self, endpoint: &PeerEndpoint, pkt: &[u8], eos_ch: u8) {
        match (&self.backend, endpoint) {
            (ServerBackend::Udp { socket, .. }, PeerEndpoint::Udp(addr)) => {
                let _ = socket.send_to(pkt, addr);
            }
            (ServerBackend::Eos { .. }, PeerEndpoint::Eos(puid)) => {
                EosService::global().send_p2p_packet(puid, eos_ch, pkt.to_vec(), false);
            }
            _ => {}
        }
    }

    fn send_reject(&self, endpoint: &PeerEndpoint, reason: TransportRejectReason) {
        if let Ok(encoded) = bincode::encode_to_vec(&reason, bincode::config::standard()) {
            let mut pkt = Vec::with_capacity(4 + encoded.len());
            pkt.extend_from_slice(MAGIC_REJECT);
            pkt.extend_from_slice(&encoded);
            self.send_raw_to(endpoint, &pkt, EOS_CH_S2C);
        }
    }

    fn handle_datagram(
        &mut self,
        endpoint: PeerEndpoint,
        raw_pkt: &[u8],
        now: Instant,
        events: &mut Vec<TransportEvent>,
    ) {
        if raw_pkt.len() < 4 {
            return;
        }
        let ep_label = match &endpoint {
            PeerEndpoint::Udp(sa) => sa.to_string(),
            PeerEndpoint::Eos(puid) => format!("EOS:{}", &puid[..puid.len().min(8)]),
        };
        if let Ok(mut d) = self.diag.write() {
            d.udp_rx_packets += 1;
            d.last_remote_peer = Some(ep_label.clone());
            d.last_rx_at = Some(now);
        }

        let magic = &raw_pkt[0..4];
        let payload = &raw_pkt[4..];

        if magic == MAGIC_PING {
            if payload.len() == 8 {
                if let Ok(mut d) = self.diag.write() {
                    d.ping_packets += 1;
                    d.last_event_note = format!("PING <- {}", ep_label);
                }
                eprintln!("[NET SERVER] PING <- {}", ep_label);
                let client_nonce = u64::from_le_bytes(payload.try_into().unwrap());
                let mut info = self.ping_info.read().unwrap().clone();
                info.client_nonce = client_nonce;
                if let Ok(enc) = bincode::encode_to_vec(&info, bincode::config::standard()) {
                    let mut out = Vec::with_capacity(4 + enc.len());
                    out.extend_from_slice(MAGIC_PING);
                    out.extend_from_slice(&enc);
                    self.send_raw_to(&endpoint, &out, EOS_CH_PING_RESP);
                }
            }
            return;
        }

        if magic == MAGIC_HANDSHAKE {
            let cfg = bincode::config::standard().with_limit::<4096>();
            let Ok((pkt, _)) = bincode::decode_from_slice::<HandshakePacket, _>(payload, cfg) else {
                return;
            };
            match pkt {
                HandshakePacket::ClientHello {
                    protocol_version,
                    client_pub,
                    client_salt: _,
                } => {
                    if let Ok(mut d) = self.diag.write() {
                        d.hello_packets += 1;
                        d.last_event_note = format!("ClientHello <- {}", ep_label);
                    }
                    eprintln!(
                        "[NET SERVER] ClientHello <- {} (proto={})",
                        ep_label, protocol_version
                    );
                    if self.is_rate_limited(&endpoint.rate_limit_key()) {
                        self.send_reject(&endpoint, TransportRejectReason::RateLimited);
                        return;
                    }
                    if protocol_version != PROTOCOL_VERSION {
                        self.send_reject(
                            &endpoint,
                            TransportRejectReason::ProtocolMismatch(PROTOCOL_VERSION),
                        );
                        return;
                    }
                    if let Some(existing_pend) = self.pending.get(&endpoint) {
                        if existing_pend.client_pub == client_pub
                            && now.duration_since(existing_pend.created) < Duration::from_secs(5)
                        {
                            let challenge = HandshakePacket::ServerChallenge {
                                server_pub: existing_pend.server_pub,
                                server_nonce: existing_pend.server_nonce,
                                assigned_client_id: existing_pend.client_id,
                            };
                            if let Ok(enc) =
                                bincode::encode_to_vec(&challenge, bincode::config::standard())
                            {
                                let mut out = Vec::with_capacity(4 + enc.len());
                                out.extend_from_slice(MAGIC_HANDSHAKE);
                                out.extend_from_slice(&enc);
                                self.send_raw_to(&endpoint, &out, EOS_CH_S2C);
                            }
                            return;
                        }
                    }
                    let active_total =
                        self.clients.len() + if self.local_client_id.is_some() { 1 } else { 0 };
                    if active_total >= self.max_clients && !self.endpoint_to_id.contains_key(&endpoint)
                    {
                        self.send_reject(&endpoint, TransportRejectReason::ServerFull);
                        return;
                    }
                    if let Some(existing_id) = self.endpoint_to_id.remove(&endpoint) {
                        if self.clients.remove(&existing_id).is_some() {
                            if !events.iter().any(|e| matches!(e, TransportEvent::ClientDisconnected { client_id } if *client_id == existing_id)) {
                                events.push(TransportEvent::ClientDisconnected {
                                    client_id: existing_id,
                                });
                            }
                        }
                        self.renet.remove_connection(existing_id);
                    }

                    let kp = EphemeralKeyPair::generate();
                    let server_nonce = generate_random_32();
                    let (tx_k, rx_k) = kp.derive_session_keys(&client_pub, &server_nonce, true);
                    let cid = self.next_client_id;
                    self.next_client_id += 1;

                    let challenge = HandshakePacket::ServerChallenge {
                        server_pub: kp.public,
                        server_nonce,
                        assigned_client_id: cid,
                    };
                    if let Ok(enc) = bincode::encode_to_vec(&challenge, bincode::config::standard())
                    {
                        let mut out = Vec::with_capacity(4 + enc.len());
                        out.extend_from_slice(MAGIC_HANDSHAKE);
                        out.extend_from_slice(&enc);
                        self.send_raw_to(&endpoint, &out, EOS_CH_S2C);
                        self.pending.insert(
                            endpoint,
                            PendingHandshake {
                                client_id: cid,
                                client_pub,
                                server_pub: kp.public,
                                server_nonce,
                                cipher: SessionCipher::new(tx_k, rx_k, true),
                                created: Instant::now(),
                            },
                        );
                    }
                }
                HandshakePacket::ClientReady { encrypted_ack } => {
                    if let Some(mut pend) = self.pending.remove(&endpoint) {
                        if let Ok(pt) = pend.cipher.decrypt(&encrypted_ack) {
                            if pt == pend.server_nonce {
                                let cid = pend.client_id;
                                let auth_nonce = pend.server_nonce;
                                let mut client = ConnectedClient {
                                    endpoint: endpoint.clone(),
                                    cipher: pend.cipher,
                                    last_heard: now,
                                    last_keepalive_sent: now,
                                };
                                if let Ok(enc) = client.cipher.encrypt(b"PONG") {
                                    let mut out = Vec::with_capacity(4 + enc.len());
                                    out.extend_from_slice(MAGIC_KEEPALIVE);
                                    out.extend_from_slice(&enc);
                                    self.send_raw_to(&endpoint, &out, EOS_CH_S2C);
                                }
                                eprintln!(
                                    "[NET SERVER] Handshake complete: client_id={} ({})",
                                    cid, ep_label
                                );
                                if let Ok(mut d) = self.diag.write() {
                                    d.last_event_note = format!("Connected #{} <- {}", cid, ep_label);
                                }
                                self.clients.insert(cid, client);
                                self.endpoint_to_id.insert(endpoint, cid);
                                self.renet.add_connection(cid);
                                events.push(TransportEvent::ClientConnected {
                                    client_id: cid,
                                    auth_nonce,
                                    is_local: false,
                                });
                            } else {
                                self.send_reject(&endpoint, TransportRejectReason::BadHandshake);
                            }
                        } else {
                            self.send_reject(&endpoint, TransportRejectReason::BadHandshake);
                        }
                    } else if let Some(&cid) = self.endpoint_to_id.get(&endpoint) {
                        if let Some(client) = self.clients.get_mut(&cid) {
                            if let Ok(enc) = client.cipher.encrypt(b"PONG") {
                                let mut out = Vec::with_capacity(4 + enc.len());
                                out.extend_from_slice(MAGIC_KEEPALIVE);
                                out.extend_from_slice(&enc);
                                let ep_clone = client.endpoint.clone();
                                self.send_raw_to(&ep_clone, &out, EOS_CH_S2C);
                            }
                        }
                    }
                }
                HandshakePacket::ServerChallenge { .. } => {}
            }
            return;
        }

        if magic == MAGIC_DATA {
            if let Some(&cid) = self.endpoint_to_id.get(&endpoint) {
                if let Some(client) = self.clients.get_mut(&cid) {
                    if let Ok(plain) = client.cipher.decrypt(payload) {
                        client.last_heard = now;
                        let _ = self.renet.process_packet_from(&plain, cid);
                    }
                }
            }
            return;
        }

        if magic == MAGIC_KEEPALIVE {
            if let Some(&cid) = self.endpoint_to_id.get(&endpoint) {
                let pong_out = if let Some(client) = self.clients.get_mut(&cid) {
                    if let Ok(plain) = client.cipher.decrypt(payload) {
                        client.last_heard = now;
                        if plain == b"PING" {
                            if let Ok(enc) = client.cipher.encrypt(b"PONG") {
                                let mut out = Vec::with_capacity(4 + enc.len());
                                out.extend_from_slice(MAGIC_KEEPALIVE);
                                out.extend_from_slice(&enc);
                                client.last_keepalive_sent = now;
                                Some((client.endpoint.clone(), out))
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some((ep, out)) = pong_out {
                    self.send_raw_to(&ep, &out, EOS_CH_S2C);
                }
            }
            return;
        }

        if magic == MAGIC_DISCONNECT {
            if let Some(&cid) = self.endpoint_to_id.get(&endpoint) {
                let valid_bye = if let Some(client) = self.clients.get_mut(&cid) {
                    client
                        .cipher
                        .decrypt(payload)
                        .map_or(false, |pt| pt == b"QUIT")
                } else {
                    false
                };
                if valid_bye {
                    if self.clients.remove(&cid).is_some() {
                        if !events.iter().any(|e| matches!(e, TransportEvent::ClientDisconnected { client_id } if *client_id == cid)) {
                            events.push(TransportEvent::ClientDisconnected { client_id: cid });
                        }
                    }
                    self.endpoint_to_id.remove(&endpoint);
                    self.renet.remove_connection(cid);
                }
            }
        }
    }

    pub fn poll(&mut self, dt: Duration) -> Vec<TransportEvent> {
        let mut events = Vec::new();
        let now = Instant::now();
        self.pending
            .retain(|_, p| now.duration_since(p.created) < Duration::from_secs(10));
        self.failed_attempts
            .retain(|_, (_, t)| now.duration_since(*t) < Duration::from_secs(90));

        enum IncomingItem {
            Datagram(PeerEndpoint, Vec<u8>),
            PeerClosed(PeerEndpoint, i32),
        }
        let mut incoming: Vec<IncomingItem> = Vec::new();

        match &mut self.backend {
            ServerBackend::Udp { socket, recv_buf } => {
                let mut reset_guard = 0u32;
                loop {
                    match socket.recv_from(recv_buf) {
                        Ok((len, addr)) => {
                            incoming.push(IncomingItem::Datagram(
                                PeerEndpoint::Udp(addr),
                                recv_buf[..len].to_vec(),
                            ));
                        }
                        Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                        Err(e) if e.kind() == ErrorKind::ConnectionReset && reset_guard < 8 => {
                            reset_guard += 1;
                            continue;
                        }
                        Err(_) => break,
                    }
                }
            }
            ServerBackend::Eos { rx, .. } => {
                while let Ok(notice) = rx.try_recv() {
                    match notice {
                        EosPeerNotice::Packet { from_puid, data } => {
                            incoming.push(IncomingItem::Datagram(PeerEndpoint::Eos(from_puid), data));
                        }
                        EosPeerNotice::PeerClosed { peer_puid, reason } => {
                            incoming.push(IncomingItem::PeerClosed(PeerEndpoint::Eos(peer_puid), reason));
                        }
                    }
                }
            }
        }

        for item in incoming {
            match item {
                IncomingItem::Datagram(ep, data) => {
                    self.handle_datagram(ep, &data, now, &mut events);
                }
                IncomingItem::PeerClosed(ep, reason) => {
                    if let Some(&cid) = self.endpoint_to_id.get(&ep) {
                        if reason == EOS_CONNECTION_CLOSED_REASON_CLOSED_BY_PEER {
                            eprintln!(
                                "[NET SERVER] EOS PeerClosed for client #{} (closed by peer), disconnecting",
                                cid
                            );
                            self.clients.remove(&cid);
                            self.endpoint_to_id.remove(&ep);
                            self.renet.remove_connection(cid);
                            if !events.iter().any(|e| matches!(e, TransportEvent::ClientDisconnected { client_id } if *client_id == cid)) {
                                events.push(TransportEvent::ClientDisconnected { client_id: cid });
                            }
                        } else {
                            eprintln!(
                                "[NET SERVER] EOS PeerClosed for client #{} (reason={}), sending keepalive probe",
                                cid, reason
                            );
                            let probe_pkt = if let Some(c) = self.clients.get_mut(&cid) {
                                c.cipher.encrypt(b"PING").ok().map(|enc| {
                                    let mut out = Vec::with_capacity(4 + enc.len());
                                    out.extend_from_slice(MAGIC_KEEPALIVE);
                                    out.extend_from_slice(&enc);
                                    c.last_keepalive_sent = now;
                                    out
                                })
                            } else {
                                None
                            };
                            if let Some(out) = probe_pkt {
                                self.send_raw_to(&ep, &out, EOS_CH_S2C);
                            }
                        }
                    }
                }
            }
        }

        let conn_timeout = if self.is_eos() {
            CONNECTION_TIMEOUT_EOS
        } else {
            CONNECTION_TIMEOUT_UDP
        };
        let mut timed_out_ids = Vec::new();
        let mut ka_sends = Vec::new();
        for (&cid, c) in &mut self.clients {
            if now.duration_since(c.last_heard) > conn_timeout {
                timed_out_ids.push(cid);
            } else if now.duration_since(c.last_keepalive_sent) > HEARTBEAT_INTERVAL {
                if let Ok(enc) = c.cipher.encrypt(b"PING") {
                    let mut out = Vec::with_capacity(4 + enc.len());
                    out.extend_from_slice(MAGIC_KEEPALIVE);
                    out.extend_from_slice(&enc);
                    ka_sends.push((c.endpoint.clone(), out));
                    c.last_keepalive_sent = now;
                }
            }
        }
        for (ep, out) in ka_sends {
            self.send_raw_to(&ep, &out, EOS_CH_S2C);
        }
        for cid in timed_out_ids {
            if let Some(mut c) = self.clients.remove(&cid) {
                self.endpoint_to_id.remove(&c.endpoint);
                if let Ok(enc) = c.cipher.encrypt(b"QUIT") {
                    let mut out = Vec::with_capacity(4 + enc.len());
                    out.extend_from_slice(MAGIC_DISCONNECT);
                    out.extend_from_slice(&enc);
                    self.send_raw_to(&c.endpoint, &out, EOS_CH_S2C);
                }
                if let PeerEndpoint::Eos(ref puid) = c.endpoint {
                    EosService::global().close_peer_p2p(puid);
                }
                if !events.iter().any(|e| matches!(e, TransportEvent::ClientDisconnected { client_id } if *client_id == cid)) {
                    events.push(TransportEvent::ClientDisconnected { client_id: cid });
                }
            }
            self.renet.remove_connection(cid);
        }

        self.renet.update(dt);
        for cid in self.renet.disconnections_id() {
            if let Some(mut c) = self.clients.remove(&cid) {
                self.endpoint_to_id.remove(&c.endpoint);
                if let Ok(enc) = c.cipher.encrypt(b"QUIT") {
                    let mut out = Vec::with_capacity(4 + enc.len());
                    out.extend_from_slice(MAGIC_DISCONNECT);
                    out.extend_from_slice(&enc);
                    self.send_raw_to(&c.endpoint, &out, EOS_CH_S2C);
                }
                if let PeerEndpoint::Eos(ref puid) = c.endpoint {
                    EosService::global().close_peer_p2p(puid);
                }
                if !events.iter().any(|e| matches!(e, TransportEvent::ClientDisconnected { client_id } if *client_id == cid)) {
                    events.push(TransportEvent::ClientDisconnected { client_id: cid });
                }
            }
            self.renet.remove_connection(cid);
        }

        while let Some(ev) = self.renet.get_event() {
            match ev {
                ServerEvent::ClientConnected { .. } => {}
                ServerEvent::ClientDisconnected { client_id, .. } => {
                    if let Some(c) = self.clients.remove(&client_id) {
                        self.endpoint_to_id.remove(&c.endpoint);
                        if let PeerEndpoint::Eos(ref puid) = c.endpoint {
                            EosService::global().close_peer_p2p(puid);
                        }
                    }
                    if !events.iter().any(|e| matches!(e, TransportEvent::ClientDisconnected { client_id: id } if *id == client_id)) {
                        events.push(TransportEvent::ClientDisconnected { client_id });
                    }
                }
            }
        }

        events
    }

    pub fn send_message(&mut self, client_id: u64, channel_id: u8, bytes: Vec<u8>) {
        if self.local_client_id == Some(client_id) {
            self.local_client_rx_queue.push(bytes);
            return;
        }
        if self.renet.is_connected(client_id) {
            self.renet.send_message(client_id, channel_id, bytes);
        }
    }

    pub fn send_to_clients<'a, I>(
        &mut self,
        client_ids: I,
        except_client_id: Option<u64>,
        channel_id: u8,
        bytes: Vec<u8>,
    ) where
        I: IntoIterator<Item = &'a u64>,
    {
        for &cid in client_ids {
            if except_client_id == Some(cid) {
                continue;
            }
            if self.local_client_id == Some(cid) {
                self.local_client_rx_queue.push(bytes.clone());
            } else if self.renet.is_connected(cid) {
                self.renet.send_message(cid, channel_id, bytes.clone());
            }
        }
    }

    pub fn receive_messages(&mut self, client_id: u64, channel_id: u8) -> Vec<Vec<u8>> {
        if self.local_client_id == Some(client_id) {
            if channel_id == CHANNEL_RELIABLE_ORDERED {
                return std::mem::take(&mut self.local_server_rx_queue);
            }
            return Vec::new();
        }
        let mut out = Vec::new();
        while let Some(msg) = self.renet.receive_message(client_id, channel_id) {
            out.push(msg.to_vec());
        }
        out
    }

    pub fn flush(&mut self) {
        let ids: Vec<u64> = self.clients.keys().copied().collect();
        let mut out_pkts: Vec<(PeerEndpoint, Vec<u8>)> = Vec::new();
        for cid in ids {
            if let Ok(pkts) = self.renet.get_packets_to_send(cid) {
                if let Some(c) = self.clients.get_mut(&cid) {
                    for p in pkts {
                        if let Ok(enc) = c.cipher.encrypt(&p) {
                            let mut out = Vec::with_capacity(4 + enc.len());
                            out.extend_from_slice(MAGIC_DATA);
                            out.extend_from_slice(&enc);
                            out_pkts.push((c.endpoint.clone(), out));
                        }
                    }
                }
            }
        }
        for (ep, pkt) in out_pkts {
            self.send_raw_to(&ep, &pkt, EOS_CH_S2C);
        }
    }

    pub fn disconnect_client(&mut self, client_id: u64) {
        if self.local_client_id == Some(client_id) {
            self.local_client_id = None;
            return;
        }
        if let Some(mut c) = self.clients.remove(&client_id) {
            self.endpoint_to_id.remove(&c.endpoint);
            for _ in 0..2 {
                if let Ok(enc) = c.cipher.encrypt(b"QUIT") {
                    let mut out = Vec::with_capacity(4 + enc.len());
                    out.extend_from_slice(MAGIC_DISCONNECT);
                    out.extend_from_slice(&enc);
                    self.send_raw_to(&c.endpoint, &out, EOS_CH_S2C);
                }
            }
            if let PeerEndpoint::Eos(ref puid) = c.endpoint {
                EosService::global().close_peer_p2p(puid);
            }
        }
        self.renet.disconnect(client_id);
        self.renet.remove_connection(client_id);
    }

    pub fn rtt_ms(&self, client_id: u64) -> u16 {
        if self.local_client_id == Some(client_id) {
            return 0;
        }
        (self.renet.rtt(client_id) * 1000.0).round().clamp(0.0, 9999.0) as u16
    }
}

impl Drop for TransportServer {
    fn drop(&mut self) {
        self.shutdown_backend();
    }
}

pub enum ClientTransportState {
    Connecting,
    Connected,
    Disconnected(String),
}

enum ClientBackend {
    Udp {
        socket: UdpSocket,
        server_addr: SocketAddr,
        recv_buf: Vec<u8>,
    },
    Eos {
        rx: Receiver<EosPeerNotice>,
        host_puid: String,
    },
}

pub struct TransportClient {
    backend: ClientBackend,
    renet: RenetClient,
    keypair: EphemeralKeyPair,
    cipher: Option<SessionCipher>,
    pub server_nonce: Option<[u8; 32]>,
    pub assigned_client_id: Option<u64>,
    pub state: ClientTransportState,
    last_hello_sent: Instant,
    last_ready_sent: Instant,
    cached_ready_packet: Option<Vec<u8>>,
    handshake_confirmed: bool,
    last_heard: Instant,
    last_keepalive_sent: Instant,
    connect_started: Instant,
    eos_stopped: bool,
    hello_sent_count: u32,
    ready_sent_count: u32,
    rx_packets_count: u64,
    icmp_unreachable_count: u32,
    local_udp_addr: Option<SocketAddr>,
    last_socket_err: Option<String>,
}

impl TransportClient {
    pub fn connect(server_addr: SocketAddr) -> Result<Self, String> {
        let bind_addr = if server_addr.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        };
        let socket = UdpSocket::bind(bind_addr).map_err(|e| format!("UDP bind failed: {}", e))?;
        set_udp_socket_buffers(&socket, 2 * 1024 * 1024);
        socket
            .set_nonblocking(true)
            .map_err(|e| format!("UDP nonblocking failed: {}", e))?;
        socket
            .connect(server_addr)
            .map_err(|e| format!("UDP connect failed: {}", e))?;
        let local_udp_addr = socket.local_addr().ok();
        eprintln!(
            "[NET CLIENT] Connecting via UDP to {} (local socket: {:?})",
            server_addr, local_udp_addr
        );

        let mut renet = RenetClient::new(build_connection_config());
        renet.set_connecting();

        let now = Instant::now();
        let keypair = EphemeralKeyPair::generate();
        let mut tc = Self {
            backend: ClientBackend::Udp {
                socket,
                server_addr,
                recv_buf: vec![0u8; 65535],
            },
            renet,
            keypair,
            cipher: None,
            server_nonce: None,
            assigned_client_id: None,
            state: ClientTransportState::Connecting,
            last_hello_sent: now - Duration::from_secs(5),
            last_ready_sent: now,
            cached_ready_packet: None,
            handshake_confirmed: false,
            last_heard: now,
            last_keepalive_sent: now,
            connect_started: now,
            eos_stopped: true,
            hello_sent_count: 0,
            ready_sent_count: 0,
            rx_packets_count: 0,
            icmp_unreachable_count: 0,
            local_udp_addr,
            last_socket_err: None,
        };
        tc.send_hello();
        Ok(tc)
    }

    pub fn connect_eos(host_puid: String, force_relays: bool) -> Result<Self, String> {
        let (rx_tx, rx) = unbounded();
        let local_puid = EosService::global().start_client_p2p(force_relays, rx_tx)?;
        eprintln!(
            "[NET CLIENT] Connecting via EOS P2P to host={} (local={}, force_relays={})",
            host_puid, local_puid, force_relays
        );

        let mut renet = RenetClient::new(build_eos_connection_config());
        renet.set_connecting();

        let now = Instant::now();
        let keypair = EphemeralKeyPair::generate();
        let mut tc = Self {
            backend: ClientBackend::Eos { rx, host_puid },
            renet,
            keypair,
            cipher: None,
            server_nonce: None,
            assigned_client_id: None,
            state: ClientTransportState::Connecting,
            last_hello_sent: now - Duration::from_secs(5),
            last_ready_sent: now,
            cached_ready_packet: None,
            handshake_confirmed: false,
            last_heard: now,
            last_keepalive_sent: now,
            connect_started: now,
            eos_stopped: false,
            hello_sent_count: 0,
            ready_sent_count: 0,
            rx_packets_count: 0,
            icmp_unreachable_count: 0,
            local_udp_addr: None,
            last_socket_err: None,
        };
        tc.send_hello();
        Ok(tc)
    }

    fn send_raw(&self, pkt: &[u8]) {
        match &self.backend {
            ClientBackend::Udp { socket, .. } => {
                let _ = socket.send(pkt);
            }
            ClientBackend::Eos { host_puid, .. } => {
                EosService::global().send_p2p_packet(host_puid, EOS_CH_C2S, pkt.to_vec(), false);
            }
        }
    }

    fn send_hello(&mut self) {
        let hello = HandshakePacket::ClientHello {
            protocol_version: PROTOCOL_VERSION,
            client_pub: self.keypair.public,
            client_salt: generate_random_u64(),
        };
        if let Ok(enc) = bincode::encode_to_vec(&hello, bincode::config::standard()) {
            let mut out = Vec::with_capacity(4 + enc.len());
            out.extend_from_slice(MAGIC_HANDSHAKE);
            out.extend_from_slice(&enc);
            self.send_raw(&out);
            self.hello_sent_count = self.hello_sent_count.saturating_add(1);
            self.last_hello_sent = Instant::now();
        }
    }

    fn format_timeout_diag(&self, lost_after_connect: bool) -> String {
        match &self.backend {
            ClientBackend::Udp { server_addr, .. } => {
                let loc = self
                    .local_udp_addr
                    .map(|a| a.to_string())
                    .unwrap_or_else(|| "0.0.0.0:0".to_string());
                if lost_after_connect {
                    format!("DIAG_UDP_LOST|{}|{}", server_addr, self.rx_packets_count)
                } else if self.cipher.is_some() && !self.handshake_confirmed {
                    format!(
                        "DIAG_UDP_READY_LOST|{}|{}|{}",
                        server_addr, loc, self.ready_sent_count
                    )
                } else if self.icmp_unreachable_count > 0 {
                    format!(
                        "DIAG_UDP_ICMP|{}|{}|{}|{}",
                        server_addr, loc, self.hello_sent_count, self.icmp_unreachable_count
                    )
                } else {
                    format!(
                        "DIAG_UDP_NO_REPLY|{}|{}|{}|{}",
                        server_addr,
                        loc,
                        self.hello_sent_count,
                        server_addr.port()
                    )
                }
            }
            ClientBackend::Eos { host_puid, .. } => {
                let short_puid = &host_puid[..host_puid.len().min(12)];
                if lost_after_connect {
                    format!("DIAG_EOS_LOST|{}|{}", short_puid, self.rx_packets_count)
                } else {
                    format!(
                        "DIAG_EOS_TIMEOUT|{}|{}|{}",
                        short_puid, self.hello_sent_count, self.rx_packets_count
                    )
                }
            }
        }
    }

    fn handle_datagram(&mut self, raw_pkt: &[u8], now: Instant) -> bool {
        if raw_pkt.len() < 4 {
            return true;
        }
        self.rx_packets_count += 1;
        let magic = &raw_pkt[0..4];
        let payload = &raw_pkt[4..];

        if magic == MAGIC_REJECT {
            let cfg = bincode::config::standard().with_limit::<1024>();
            if let Ok((reason, _)) =
                bincode::decode_from_slice::<TransportRejectReason, _>(payload, cfg)
            {
                let msg = match reason {
                    TransportRejectReason::ProtocolMismatch(sv) => {
                        format!("Protocol version mismatch (server v{})", sv)
                    }
                    TransportRejectReason::ServerFull => "Server is full".to_string(),
                    TransportRejectReason::RateLimited => {
                        "Too many failed attempts, try again shortly".to_string()
                    }
                    TransportRejectReason::BadHandshake => {
                        "Handshake verification failed".to_string()
                    }
                };
                self.state = ClientTransportState::Disconnected(msg);
                return false;
            }
        } else if magic == MAGIC_HANDSHAKE {
            if self.cipher.is_some() {
                return true;
            }
            let cfg = bincode::config::standard().with_limit::<4096>();
            if let Ok((
                HandshakePacket::ServerChallenge {
                    server_pub,
                    server_nonce,
                    assigned_client_id,
                },
                _,
            )) = bincode::decode_from_slice(payload, cfg)
            {
                let (tx_k, rx_k) =
                    self.keypair
                        .derive_session_keys(&server_pub, &server_nonce, false);
                let mut cipher = SessionCipher::new(tx_k, rx_k, false);
                if let Ok(encrypted_ack) = cipher.encrypt(&server_nonce) {
                    let ready = HandshakePacket::ClientReady { encrypted_ack };
                    if let Ok(enc) = bincode::encode_to_vec(&ready, bincode::config::standard()) {
                        let mut out = Vec::with_capacity(4 + enc.len());
                        out.extend_from_slice(MAGIC_HANDSHAKE);
                        out.extend_from_slice(&enc);
                        self.send_raw(&out);
                        self.ready_sent_count = self.ready_sent_count.saturating_add(1);
                        self.cached_ready_packet = Some(out);
                        self.last_ready_sent = now;
                    }
                }
                eprintln!(
                    "[NET CLIENT] ServerChallenge received (assigned_id={}), ClientReady sent",
                    assigned_client_id
                );
                self.cipher = Some(cipher);
                self.server_nonce = Some(server_nonce);
                self.assigned_client_id = Some(assigned_client_id);
                self.last_heard = now;
                self.last_keepalive_sent = now;
                self.renet.set_connected();
                self.state = ClientTransportState::Connected;
            }
        } else if magic == MAGIC_DATA {
            if let Some(ref mut cipher) = self.cipher {
                if let Ok(plain) = cipher.decrypt(payload) {
                    self.last_heard = now;
                    if !self.handshake_confirmed {
                        eprintln!("[NET CLIENT] Transport confirmed by server (DATA)");
                    }
                    self.handshake_confirmed = true;
                    self.cached_ready_packet = None;
                    self.renet.process_packet(&plain);
                }
            }
        } else if magic == MAGIC_KEEPALIVE {
            let mut pong_to_send = None;
            if let Some(ref mut cipher) = self.cipher {
                if let Ok(plain) = cipher.decrypt(payload) {
                    self.last_heard = now;
                    if !self.handshake_confirmed {
                        eprintln!("[NET CLIENT] Transport confirmed by server (KEEPALIVE)");
                    }
                    self.handshake_confirmed = true;
                    self.cached_ready_packet = None;
                    if plain == b"PING" {
                        if let Ok(enc) = cipher.encrypt(b"PONG") {
                            let mut out = Vec::with_capacity(4 + enc.len());
                            out.extend_from_slice(MAGIC_KEEPALIVE);
                            out.extend_from_slice(&enc);
                            self.last_keepalive_sent = now;
                            pong_to_send = Some(out);
                        }
                    }
                }
            }
            if let Some(out) = pong_to_send {
                self.send_raw(&out);
            }
        } else if magic == MAGIC_DISCONNECT {
            if let Some(ref mut cipher) = self.cipher {
                if let Ok(pt) = cipher.decrypt(payload) {
                    if pt == b"QUIT" {
                        self.state =
                            ClientTransportState::Disconnected("Disconnected by server".to_string());
                        return false;
                    }
                }
            }
        }
        true
    }

    pub fn poll(&mut self, dt: Duration) {
        if matches!(self.state, ClientTransportState::Disconnected(_)) {
            return;
        }
        let now = Instant::now();
        let connect_timeout = match &self.backend {
            ClientBackend::Udp { .. } => Duration::from_secs(8),
            ClientBackend::Eos { .. } => Duration::from_secs(25),
        };
        let conn_timeout = match &self.backend {
            ClientBackend::Udp { .. } => CONNECTION_TIMEOUT_UDP,
            ClientBackend::Eos { .. } => CONNECTION_TIMEOUT_EOS,
        };

        if matches!(self.state, ClientTransportState::Connecting) {
            if now.duration_since(self.connect_started) > connect_timeout {
                let diag = self.format_timeout_diag(false);
                eprintln!("[NET CLIENT] Connect timeout: {}", diag);
                self.state = ClientTransportState::Disconnected(diag);
                return;
            }
            if self.cipher.is_none()
                && now.duration_since(self.last_hello_sent) > Duration::from_millis(400)
            {
                self.send_hello();
            }
        } else if matches!(self.state, ClientTransportState::Connected) && !self.handshake_confirmed {
            if now.duration_since(self.connect_started) > connect_timeout {
                let diag = self.format_timeout_diag(false);
                eprintln!("[NET CLIENT] Handshake confirm timeout: {}", diag);
                self.state = ClientTransportState::Disconnected(diag);
                return;
            }
            if now.duration_since(self.last_ready_sent) > Duration::from_millis(300) {
                if let Some(pkt) = self.cached_ready_packet.clone() {
                    self.send_raw(&pkt);
                    self.ready_sent_count = self.ready_sent_count.saturating_add(1);
                    self.last_ready_sent = now;
                }
            }
        }

        let mut incoming_pkts: Vec<Vec<u8>> = Vec::new();
        let mut peer_closed_reason: Option<i32> = None;

        match &mut self.backend {
            ClientBackend::Udp {
                socket, recv_buf, ..
            } => loop {
                match socket.recv(recv_buf) {
                    Ok(len) => incoming_pkts.push(recv_buf[..len].to_vec()),
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == ErrorKind::ConnectionReset => {
                        self.icmp_unreachable_count =
                            self.icmp_unreachable_count.saturating_add(1);
                        self.last_socket_err = Some(e.to_string());
                        break;
                    }
                    Err(e) => {
                        self.last_socket_err = Some(e.to_string());
                        break;
                    }
                }
            },
            ClientBackend::Eos { rx, host_puid } => {
                while let Ok(notice) = rx.try_recv() {
                    match notice {
                        EosPeerNotice::Packet { from_puid, data } => {
                            if &from_puid == host_puid {
                                incoming_pkts.push(data);
                            }
                        }
                        EosPeerNotice::PeerClosed { peer_puid, reason } => {
                            if &peer_puid == host_puid {
                                peer_closed_reason = Some(reason);
                            }
                        }
                    }
                }
            }
        }

        for pkt in incoming_pkts {
            if !self.handle_datagram(&pkt, now) {
                return;
            }
        }
        if let Some(reason) = peer_closed_reason {
            if reason == EOS_CONNECTION_CLOSED_REASON_CLOSED_BY_PEER {
                eprintln!("[NET CLIENT] EOS P2P closed deliberately by host");
                self.state = ClientTransportState::Disconnected(
                    "P2P connection closed by host".to_string(),
                );
                return;
            }
            eprintln!(
                "[NET CLIENT] EOS PeerClosed from host (reason={}), probing to recover",
                reason
            );
            if matches!(self.state, ClientTransportState::Connecting) && self.cipher.is_none() {
                self.send_hello();
            } else if let Some(pkt) = self.cached_ready_packet.clone() {
                self.send_raw(&pkt);
            } else {
                let ka_pkt = self.cipher.as_mut().and_then(|cipher| {
                    cipher.encrypt(b"PING").ok().map(|enc| {
                        let mut out = Vec::with_capacity(4 + enc.len());
                        out.extend_from_slice(MAGIC_KEEPALIVE);
                        out.extend_from_slice(&enc);
                        out
                    })
                });
                if let Some(out) = ka_pkt {
                    self.send_raw(&out);
                    self.last_keepalive_sent = now;
                }
            }
        }

        if matches!(self.state, ClientTransportState::Connected) {
            if self.handshake_confirmed && now.duration_since(self.last_heard) > conn_timeout
            {
                let diag = self.format_timeout_diag(true);
                eprintln!("[NET CLIENT] Connection lost: {}", diag);
                self.state = ClientTransportState::Disconnected(diag);
                return;
            }
            if self.handshake_confirmed
                && now.duration_since(self.last_keepalive_sent) > HEARTBEAT_INTERVAL
            {
                let ka_pkt = self.cipher.as_mut().and_then(|cipher| {
                    cipher.encrypt(b"PING").ok().map(|enc| {
                        let mut out = Vec::with_capacity(4 + enc.len());
                        out.extend_from_slice(MAGIC_KEEPALIVE);
                        out.extend_from_slice(&enc);
                        out
                    })
                });
                if let Some(out) = ka_pkt {
                    self.send_raw(&out);
                    self.last_keepalive_sent = now;
                }
            }
            self.renet.update(dt);
            if self.renet.is_disconnected() {
                let reason = self
                    .renet
                    .disconnect_reason()
                    .map(|r| format!("{:?}", r))
                    .unwrap_or_else(|| "Disconnected from server".to_string());
                self.state = ClientTransportState::Disconnected(reason);
            }
        }
    }

    pub fn send_message(&mut self, channel_id: u8, bytes: Vec<u8>) {
        if self.renet.is_connected() {
            self.renet.send_message(channel_id, bytes);
        }
    }

    pub fn receive_messages(&mut self, channel_id: u8) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        while let Some(msg) = self.renet.receive_message(channel_id) {
            out.push(msg.to_vec());
        }
        out
    }

    pub fn flush(&mut self) {
        let mut pkts_out: Vec<Vec<u8>> = Vec::new();
        if let Some(ref mut cipher) = self.cipher {
            for p in self.renet.get_packets_to_send() {
                if let Ok(enc) = cipher.encrypt(&p) {
                    let mut out = Vec::with_capacity(4 + enc.len());
                    out.extend_from_slice(MAGIC_DATA);
                    out.extend_from_slice(&enc);
                    pkts_out.push(out);
                }
            }
        }
        for out in pkts_out {
            self.send_raw(&out);
        }
    }

    pub fn disconnect(&mut self) {
        let bye = self
            .cipher
            .as_mut()
            .and_then(|cipher| cipher.encrypt(b"QUIT").ok())
            .map(|enc| {
                let mut out = Vec::with_capacity(4 + enc.len());
                out.extend_from_slice(MAGIC_DISCONNECT);
                out.extend_from_slice(&enc);
                out
            });
        if let Some(out) = bye {
            for _ in 0..3 {
                self.send_raw(&out);
            }
        }
        if !self.eos_stopped {
            self.eos_stopped = true;
            if let ClientBackend::Eos { ref host_puid, .. } = self.backend {
                EosService::global()
                    .stop_client_p2p_sync(Some(host_puid.clone()), Duration::from_millis(180));
            }
        }
        self.renet.disconnect();
        self.state = ClientTransportState::Disconnected("Closed by client".to_string());
    }

    pub fn rtt_ms(&self) -> u16 {
        (self.renet.rtt() * 1000.0).round().clamp(0.0, 9999.0) as u16
    }
}

impl Drop for TransportClient {
    fn drop(&mut self) {
        if !self.eos_stopped {
            self.eos_stopped = true;
            if let ClientBackend::Eos { ref host_puid, .. } = self.backend {
                EosService::global().stop_client_p2p(Some(host_puid.clone()));
            }
        }
    }
}

pub fn ping_eos_room_blocking(
    room_code: &str,
    timeout: Duration,
) -> Result<(EosRoomInfo, u16), String> {
    let svc = EosService::global();
    let room = svc.find_room_by_code_blocking(room_code, timeout)?;
    let nonce = generate_random_u64();
    let (tx, rx) = unbounded();
    svc.register_ping_channel(nonce, tx);

    let mut pkt = [0u8; 12];
    pkt[0..4].copy_from_slice(MAGIC_PING);
    pkt[4..12].copy_from_slice(&nonce.to_le_bytes());

    let t0 = Instant::now();
    svc.send_p2p_packet(&room.host_puid, EOS_CH_PING_REQ, pkt.to_vec(), false);

    let wait_dur = timeout.min(Duration::from_millis(1800));
    let deadline = Instant::now() + wait_dur;
    while Instant::now() < deadline {
        let rem = deadline.saturating_duration_since(Instant::now());
        if let Ok((from_puid, resp)) = rx.recv_timeout(rem) {
            if from_puid == room.host_puid && resp.len() > 4 && &resp[0..4] == MAGIC_PING {
                let cfg = bincode::config::standard().with_limit::<2048>();
                if let Ok((info, _)) =
                    bincode::decode_from_slice::<ServerPingInfo, _>(&resp[4..], cfg)
                {
                    if info.client_nonce == nonce {
                        let rtt_ms =
                            (t0.elapsed().as_secs_f32() * 1000.0).round().clamp(1.0, 9999.0) as u16;
                        svc.unregister_ping_channel(nonce);
                        return Ok((room, rtt_ms));
                    }
                }
            }
        } else {
            break;
        }
    }
    svc.unregister_ping_channel(nonce);
    // Сессия в EOS найдена, даже если P2P-пинг ещё прогревается
    Ok((room, 0))
}

pub fn ping_server_blocking(addr_input: &str, timeout: Duration) -> Result<(ServerPingInfo, u16), String> {
    let addrs = parse_and_resolve_server_addr(addr_input, DEFAULT_SERVER_PORT)?;
    let target = addrs[0];
    let bind_addr = if target.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    };
    let sock = UdpSocket::bind(bind_addr).map_err(|e| e.to_string())?;
    let _ = sock.set_read_timeout(Some(timeout));
    let _ = sock.set_write_timeout(Some(timeout));

    let nonce = generate_random_u64();
    let mut pkt = [0u8; 12];
    pkt[0..4].copy_from_slice(MAGIC_PING);
    pkt[4..12].copy_from_slice(&nonce.to_le_bytes());

    let t0 = Instant::now();
    sock.send_to(&pkt, target).map_err(|e| e.to_string())?;

    let mut buf = [0u8; 2048];
    let (len, _) = sock.recv_from(&mut buf).map_err(|e| {
        eprintln!("[NET PING] {} ({}) failed: {}", addr_input, target, e);
        e.to_string()
    })?;
    if len < 5 || &buf[0..4] != MAGIC_PING {
        return Err("Invalid ping response".to_string());
    }
    let cfg = bincode::config::standard().with_limit::<2048>();
    let (info, _) = bincode::decode_from_slice::<ServerPingInfo, _>(&buf[4..len], cfg)
        .map_err(|e| e.to_string())?;
    if info.client_nonce != nonce {
        return Err("Mismatched ping nonce".to_string());
    }
    let rtt_ms = (t0.elapsed().as_secs_f32() * 1000.0).round().clamp(1.0, 9999.0) as u16;
    Ok((info, rtt_ms))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ping_and_encrypted_renet_handshake() {
        let ping_info = Arc::new(RwLock::new(ServerPingInfo {
            server_name: "Anterio Test World".to_string(),
            protocol_version: PROTOCOL_VERSION,
            players_online: 1,
            max_players: 16,
            creative_mode: true,
            has_password: true,
            client_nonce: 0,
        }));
        let mut srv = TransportServer::bind("127.0.0.1:0".parse().unwrap(), 16, ping_info).unwrap();
        let addr = srv.local_addr().unwrap();

        let srv_handle = std::thread::spawn(move || {
            let start = Instant::now();
            let mut connected_cid = None;
            let mut got_hello = false;
            while start.elapsed() < Duration::from_secs(3) {
                for ev in srv.poll(Duration::from_millis(10)) {
                    if let TransportEvent::ClientConnected { client_id, .. } = ev {
                        connected_cid = Some(client_id);
                    }
                }
                if let Some(cid) = connected_cid {
                    for msg in srv.receive_messages(cid, CHANNEL_RELIABLE_ORDERED) {
                        if msg == b"ping_payload" {
                            srv.send_message(cid, CHANNEL_RELIABLE_ORDERED, b"pong_payload".to_vec());
                            got_hello = true;
                        }
                    }
                }
                srv.flush();
                if got_hello {
                    std::thread::sleep(Duration::from_millis(50));
                    srv.flush();
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            got_hello
        });

        let (p_info, rtt) =
            ping_server_blocking(&addr.to_string(), Duration::from_millis(800)).unwrap();
        assert_eq!(p_info.server_name, "Anterio Test World");
        assert!(rtt >= 1);

        let mut cli = TransportClient::connect(addr).unwrap();
        let start = Instant::now();
        let mut sent = false;
        let mut received_pong = false;
        while start.elapsed() < Duration::from_secs(3) {
            cli.poll(Duration::from_millis(10));
            if matches!(cli.state, ClientTransportState::Connected) {
                if !sent {
                    cli.send_message(CHANNEL_RELIABLE_ORDERED, b"ping_payload".to_vec());
                    sent = true;
                }
                for m in cli.receive_messages(CHANNEL_RELIABLE_ORDERED) {
                    if m == b"pong_payload" {
                        received_pong = true;
                    }
                }
            }
            cli.flush();
            if received_pong {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        assert!(received_pong);
        assert!(srv_handle.join().unwrap());
    }
}