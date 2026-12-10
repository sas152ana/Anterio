use crossbeam_channel::{unbounded, Receiver, Sender};
use glam::Vec3;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crate::math::{lerp, lerp_angle};
use crate::net::address::parse_and_resolve_server_addr;
use crate::net::auth_store::ServerPlayersDatabase;
use crate::net::crypto::{compute_challenge_proof, derive_player_password_verifier};
use crate::net::eos_credentials::EosAppConfig;
use crate::net::eos_service::EosService;
use crate::net::protocol::{
    decode_server_msg, decompress_payload, encode_client_msg, AuthFailureReason, ClientMsg,
    NetAppearance, PlayerRole, RemotePlayerInfo, RemotePlayerState, ServerMsg, WorldSnapshotData,
    CHANNEL_RELIABLE_ORDERED, CHANNEL_UNRELIABLE, DEFAULT_SERVER_PORT, PROTOCOL_VERSION,
};
use crate::net::server::ServerHostHandle;
use crate::net::transport::{ClientTransportState, TransportClient};
use crate::net::HighResTimerGuard;

#[derive(Debug, Clone)]
pub enum ConnectTarget {
    DirectUdp(String),
    EosRoomCode(String),
    EosDirectPuid { host_puid: String },
}
use crate::render::{PlayerAnimState, PlayerAppearance, PlayerProfile, PlayerRenderState};

#[derive(Debug, Clone)]
pub enum NetClientEvent {
    Connecting,
    Connected {
        accepted_nickname: String,
        updated_password: Option<String>,
        your_client_id: u64,
        your_role: PlayerRole,
        server_name: String,
        snapshot: WorldSnapshotData,
    },
    NeedPasswordResolution {
        reason: AuthFailureReason,
        auth_nonce: [u8; 32],
    },
    ServerMessage(ServerMsg),
    Disconnected(String),
}

enum ClientThreadCmd {
    SendReliable(Vec<u8>),
    SendUnreliable(Vec<u8>),
    SubmitManualPasswordFix {
        old_password: String,
        new_password: String,
        new_nickname: Option<String>,
        auth_nonce: [u8; 32],
    },
    SubmitNewNickname {
        new_nickname: String,
        auth_nonce: [u8; 32],
    },
    Disconnect,
}

pub struct RemotePlayerInterpolator {
    pub info: RemotePlayerInfo,
    snapshots: VecDeque<(f64, RemotePlayerState)>,
    pub latest_state: RemotePlayerState,
    pub anim: PlayerAnimState,
    last_teleport_epoch: u32,
    last_received_ts_ms: u64,
    playback_time_s: f64,
    avg_interval_s: f64,
    last_packet_arrival: Option<Instant>,
    clock_initialized: bool,
}

impl RemotePlayerInterpolator {
    pub fn new(info: RemotePlayerInfo, initial: RemotePlayerState) -> Self {
        let mut anim = PlayerAnimState::new();
        anim.reset(Vec3::from_array(initial.eye_pos), initial.yaw);
        let ts_s = initial.timestamp_ms as f64 * 0.001;
        let mut snapshots = VecDeque::with_capacity(24);
        snapshots.push_back((ts_s, initial.clone()));
        Self {
            info,
            snapshots,
            last_teleport_epoch: initial.teleport_epoch,
            last_received_ts_ms: initial.timestamp_ms,
            playback_time_s: ts_s,
            avg_interval_s: 0.018,
            last_packet_arrival: None,
            clock_initialized: initial.timestamp_ms > 0,
            latest_state: initial,
            anim,
        }
    }

    pub fn push_snapshot(&mut self, st: RemotePlayerState) {
        if st.teleport_epoch != self.last_teleport_epoch
            || st.subspace != self.latest_state.subspace
        {
            self.snapshots.clear();
            let yaw_delta = (st.yaw - self.latest_state.yaw + 180.0).rem_euclid(360.0) - 180.0;
            let new_body_yaw = self.anim.body_yaw + yaw_delta;
            self.anim.on_teleport(Vec3::from_array(st.eye_pos), new_body_yaw);
            self.last_teleport_epoch = st.teleport_epoch;
            self.last_received_ts_ms = 0;
            self.last_packet_arrival = None;
            self.clock_initialized = false;
        }
        if self.clock_initialized && st.timestamp_ms <= self.last_received_ts_ms {
            return;
        }

        let now = Instant::now();
        if let Some(prev_arr) = self.last_packet_arrival {
            let dt_arr = (now - prev_arr).as_secs_f64();
            if dt_arr > 0.001 && dt_arr < 0.25 {
                self.avg_interval_s = self.avg_interval_s * 0.85 + dt_arr * 0.15;
            }
        }
        self.last_packet_arrival = Some(now);
        self.last_received_ts_ms = st.timestamp_ms;

        let ts_s = st.timestamp_ms as f64 * 0.001;
        self.snapshots.push_back((ts_s, st.clone()));
        while self.snapshots.len() > 24 {
            self.snapshots.pop_front();
        }
        self.latest_state = st;
        if !self.clock_initialized {
            self.playback_time_s = ts_s;
            self.clock_initialized = true;
        }
    }

    #[inline]
    fn lerp_state(s0: &RemotePlayerState, s1: &RemotePlayerState, u: f32) -> RemotePlayerState {
        let p0 = Vec3::from_array(s0.eye_pos);
        let p1 = Vec3::from_array(s1.eye_pos);
        let p = p0.lerp(p1, u);
        RemotePlayerState {
            client_id: s1.client_id,
            eye_pos: p.to_array(),
            feet_y: lerp(s0.feet_y, s1.feet_y, u),
            yaw: lerp_angle(s0.yaw, s1.yaw, u),
            pitch: lerp(s0.pitch, s1.pitch, u),
            player_height: lerp(s0.player_height, s1.player_height, u),
            subspace: s1.subspace,
            is_creative: s1.is_creative,
            is_grounded: s1.is_grounded,
            is_swimming: s1.is_swimming,
            crouch_t: lerp(s0.crouch_t, s1.crouch_t, u),
            lantern_active: s1.lantern_active,
            teleport_epoch: s1.teleport_epoch,
            timestamp_ms: s1.timestamp_ms,
        }
    }

    #[inline]
    fn extrapolate_state(s0: &RemotePlayerState, s1: &RemotePlayerState, u: f32) -> RemotePlayerState {
        let p0 = Vec3::from_array(s0.eye_pos);
        let p1 = Vec3::from_array(s1.eye_pos);
        let delta = p1 - p0;
        let span_s = ((s1.timestamp_ms.saturating_sub(s0.timestamp_ms)) as f32 * 0.001).max(0.004);
        let speed = delta.length() / span_s;
        if speed > 30.0 {
            return s1.clone();
        }
        let p = p0 + delta * u;
        let fy = s0.feet_y + (s1.feet_y - s0.feet_y) * u;
        RemotePlayerState {
            client_id: s1.client_id,
            eye_pos: p.to_array(),
            feet_y: fy,
            yaw: s1.yaw,
            pitch: s1.pitch,
            player_height: s1.player_height,
            subspace: s1.subspace,
            is_creative: s1.is_creative,
            is_grounded: s1.is_grounded,
            is_swimming: s1.is_swimming,
            crouch_t: s1.crouch_t,
            lantern_active: s1.lantern_active,
            teleport_epoch: s1.teleport_epoch,
            timestamp_ms: s1.timestamp_ms,
        }
    }

    pub fn sample_and_update_anim(&mut self, dt: f32) -> PlayerRenderState {
        let safe_dt = dt.clamp(0.0001, 0.1);
        let st = if self.snapshots.len() >= 2 {
            let latest_ts = self.snapshots.back().unwrap().0;
            let target_delay = (self.avg_interval_s * 2.2).clamp(0.036, 0.110);
            let desired_time = latest_ts - target_delay;
            let drift = desired_time - self.playback_time_s;

            if drift.abs() > 0.28 {
                self.playback_time_s = desired_time;
            } else {
                let rate = (1.0 + drift * 3.5).clamp(0.82, 1.22);
                self.playback_time_s += (safe_dt as f64) * rate;
            }

            while self.snapshots.len() > 2 && self.snapshots[1].0 < self.playback_time_s - 0.15 {
                self.snapshots.pop_front();
            }

            let first_ts = self.snapshots.front().unwrap().0;
            if self.playback_time_s <= first_ts {
                self.snapshots.front().unwrap().1.clone()
            } else if self.playback_time_s <= latest_ts {
                let mut res = self.snapshots.back().unwrap().1.clone();
                for i in 0..(self.snapshots.len() - 1) {
                    let (t0, ref s0) = self.snapshots[i];
                    let (t1, ref s1) = self.snapshots[i + 1];
                    if t0 <= self.playback_time_s && self.playback_time_s <= t1 {
                        let span = (t1 - t0).max(0.0001);
                        let u = ((self.playback_time_s - t0) / span).clamp(0.0, 1.0) as f32;
                        res = Self::lerp_state(s0, s1, u);
                        break;
                    }
                }
                res
            } else {
                let n = self.snapshots.len();
                let (t0, ref s0) = self.snapshots[n - 2];
                let (t1, ref s1) = self.snapshots[n - 1];
                let span = (t1 - t0).max(0.004);
                let extra = (self.playback_time_s - t1).min(0.085);
                let eff_extra = extra * (1.0 - 0.5 * (extra / 0.085));
                let u = (1.0 + (eff_extra / span) as f32).min(2.5);
                Self::extrapolate_state(s0, s1, u)
            }
        } else if let Some((ts, s)) = self.snapshots.back() {
            self.playback_time_s = *ts;
            s.clone()
        } else {
            self.latest_state.clone()
        };

        let eye_pos = Vec3::from_array(st.eye_pos);
        self.anim.update(
            eye_pos,
            st.yaw,
            st.is_grounded,
            st.is_creative,
            st.is_swimming,
            st.crouch_t,
            st.lantern_active,
            safe_dt,
        );

        PlayerRenderState {
            eye_pos,
            feet_y: st.feet_y,
            yaw: st.yaw,
            pitch: st.pitch,
            appearance: PlayerAppearance::from(&self.info.appearance),
        }
    }
}

pub struct RemoteSessionState {
    cmd_tx: Sender<ClientThreadCmd>,
    ev_rx: Receiver<NetClientEvent>,
    running: Arc<AtomicBool>,
    ping_ms: Arc<AtomicU16>,
    join_handle: Option<thread::JoinHandle<()>>,
    pub my_client_id: u64,
    pub my_role: PlayerRole,
    pub server_name: String,
    pub my_creative_mode: bool,
    pub world_creative_mode: bool,
}

pub enum MultiplayerSession {
    Host(ServerHostHandle),
    Remote(RemoteSessionState),
}

impl MultiplayerSession {
    pub fn from_host(host: ServerHostHandle) -> Self {
        Self::Host(host)
    }

    pub fn connect_remote(
        address: String,
        server_password_verifier: [u8; 32],
        profile: PlayerProfile,
        auto_rotate_candidates: Vec<[u8; 32]>,
    ) -> Self {
        Self::connect_remote_target(
            ConnectTarget::DirectUdp(address),
            server_password_verifier,
            profile,
            auto_rotate_candidates,
        )
    }

    pub fn connect_remote_target(
        target: ConnectTarget,
        server_password_verifier: [u8; 32],
        profile: PlayerProfile,
        mut auto_rotate_candidates: Vec<[u8; 32]>,
    ) -> Self {
        let (cmd_tx, cmd_rx) = unbounded::<ClientThreadCmd>();
        let (ev_tx, ev_rx) = unbounded::<NetClientEvent>();
        let running = Arc::new(AtomicBool::new(true));
        let run_clone = Arc::clone(&running);
        let ping_ms = Arc::new(AtomicU16::new(0));
        let ping_clone = Arc::clone(&ping_ms);

        let join_handle = thread::Builder::new()
            .name("anterio_net_client".to_string())
            .spawn(move || {
                let _timer_guard = HighResTimerGuard::new();
                let _ = ev_tx.send(NetClientEvent::Connecting);

                let client_res = match target {
                    ConnectTarget::DirectUdp(address) => {
                        match parse_and_resolve_server_addr(&address, DEFAULT_SERVER_PORT) {
                            Ok(a) if !a.is_empty() => TransportClient::connect(a[0]),
                            Ok(_) => Err("No resolved IP address".to_string()),
                            Err(e) => Err(e),
                        }
                    }
                    ConnectTarget::EosRoomCode(room_code) => {
                        let force_relays = EosAppConfig::load().force_relays;
                        match EosService::global().find_room_by_code_cancellable(
                            &room_code,
                            Duration::from_secs(10),
                            &run_clone,
                        ) {
                            Ok(room) => {
                                if !run_clone.load(Ordering::Relaxed) {
                                    return;
                                }
                                TransportClient::connect_eos(room.host_puid, force_relays)
                            }
                            Err(e) => Err(e),
                        }
                    }
                    ConnectTarget::EosDirectPuid { host_puid } => {
                        let force_relays = EosAppConfig::load().force_relays;
                        TransportClient::connect_eos(host_puid, force_relays)
                    }
                };
                if !run_clone.load(Ordering::Relaxed) {
                    return;
                }

                let mut client = match client_res {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = ev_tx.send(NetClientEvent::Disconnected(e));
                        return;
                    }
                };

                let mut auth_sent = false;
                let mut auth_accepted_seen = false;
                let mut active_nickname = profile.nickname.clone();
                let mut confirmed_player_ver = profile.current_verifier();
                let mut pending_new_password: Option<(String, [u8; 32])> = None;
                auto_rotate_candidates.retain(|c| c != &confirmed_player_ver);
                let mut auto_idx = 0usize;
                let mut last_tick = Instant::now();

                while run_clone.load(Ordering::Relaxed) {
                    while let Ok(cmd) = cmd_rx.try_recv() {
                        match cmd {
                            ClientThreadCmd::SendReliable(bytes) => {
                                client.send_message(CHANNEL_RELIABLE_ORDERED, bytes);
                            }
                            ClientThreadCmd::SendUnreliable(bytes) => {
                                client.send_message(CHANNEL_UNRELIABLE, bytes);
                            }
                            ClientThreadCmd::SubmitManualPasswordFix {
                                old_password,
                                new_password,
                                new_nickname,
                                auth_nonce,
                            } => {
                                let old_ver = derive_player_password_verifier(&old_password);
                                let new_ver = derive_player_password_verifier(&new_password);
                                pending_new_password = if new_nickname.is_none() {
                                    Some((new_password.clone(), new_ver))
                                } else {
                                    None
                                };
                                let proof = compute_challenge_proof(&old_ver, &auth_nonce);
                                let msg = ClientMsg::ManualRotatePlayerPassword {
                                    old_password_proof: proof,
                                    new_verifier: new_ver,
                                    new_nickname,
                                };
                                if let Ok(b) = encode_client_msg(&msg) {
                                    client.send_message(CHANNEL_RELIABLE_ORDERED, b);
                                }
                            }
                            ClientThreadCmd::SubmitNewNickname {
                                new_nickname,
                                auth_nonce,
                            } => {
                                pending_new_password = None;
                                active_nickname = new_nickname.clone();
                                let proof =
                                    compute_challenge_proof(&confirmed_player_ver, &auth_nonce);
                                let msg = ClientMsg::ManualRotatePlayerPassword {
                                    old_password_proof: proof,
                                    new_verifier: confirmed_player_ver,
                                    new_nickname: Some(new_nickname),
                                };
                                if let Ok(b) = encode_client_msg(&msg) {
                                    client.send_message(CHANNEL_RELIABLE_ORDERED, b);
                                }
                            }
                            ClientThreadCmd::Disconnect => {
                                client.disconnect();
                                run_clone.store(false, Ordering::Relaxed);
                                break;
                            }
                        }
                    }
                    if !run_clone.load(Ordering::Relaxed) {
                        break;
                    }

                    let now = Instant::now();
                    let dt = (now - last_tick).as_secs_f32().min(0.1);
                    last_tick = now;

                    client.poll(Duration::from_secs_f32(dt));

                    if matches!(
                        client.state,
                        ClientTransportState::Connected | ClientTransportState::Disconnected(_)
                    ) {
                        if matches!(client.state, ClientTransportState::Connected) && !auth_sent {
                            if let Some(nonce) = client.server_nonce {
                                let srv_proof = compute_challenge_proof(
                                    &server_password_verifier,
                                    &nonce,
                                );
                                let ply_proof =
                                    compute_challenge_proof(&confirmed_player_ver, &nonce);
                                let login = ClientMsg::AuthLogin {
                                    protocol_version: PROTOCOL_VERSION,
                                    server_password_proof: srv_proof,
                                    nickname: profile.nickname.clone(),
                                    player_password_proof: ply_proof,
                                    initial_verifier: confirmed_player_ver,
                                    appearance: NetAppearance::from(&profile.appearance),
                                };
                                if let Ok(b) = encode_client_msg(&login) {
                                    eprintln!(
                                        "[NET CLIENT] Sending AuthLogin as '{}' (proto={})",
                                        profile.nickname, PROTOCOL_VERSION
                                    );
                                    client.send_message(CHANNEL_RELIABLE_ORDERED, b);
                                    auth_sent = true;
                                }
                            }
                        }

                        for raw in client.receive_messages(CHANNEL_RELIABLE_ORDERED) {
                            match decode_server_msg(&raw) {
                                Ok(msg) => match msg {
                                    ServerMsg::AuthAccepted {
                                        your_client_id,
                                        your_role,
                                        compressed_world,
                                        server_name,
                                    } => {
                                        eprintln!(
                                            "[NET CLIENT] AuthAccepted (id={}, world={} bytes)",
                                            your_client_id,
                                            compressed_world.len()
                                        );
                                        match decompress_payload::<WorldSnapshotData>(
                                            &compressed_world,
                                        ) {
                                            Ok(snapshot) => {
                                                auth_accepted_seen = true;
                                                let updated_password = if let Some((np, nver)) =
                                                    pending_new_password.take()
                                                {
                                                    confirmed_player_ver = nver;
                                                    Some(np)
                                                } else {
                                                    None
                                                };
                                                let _ = ev_tx.send(NetClientEvent::Connected {
                                                    accepted_nickname: active_nickname.clone(),
                                                    updated_password,
                                                    your_client_id,
                                                    your_role,
                                                    server_name,
                                                    snapshot,
                                                });
                                            }
                                            Err(e) => {
                                                let _ = ev_tx.send(NetClientEvent::Disconnected(
                                                    format!("World decode failed: {}", e),
                                                ));
                                                client.disconnect();
                                                return;
                                            }
                                        }
                                    }
                                    ServerMsg::AuthRejected {
                                        reason,
                                        auth_nonce,
                                        can_try_auto_rotate,
                                    } => {
                                        if matches!(
                                            reason,
                                            AuthFailureReason::OldPasswordDidNotMatch
                                        ) {
                                            pending_new_password = None;
                                        }
                                        if matches!(reason, AuthFailureReason::WrongPlayerPassword)
                                            && can_try_auto_rotate
                                            && auto_idx < auto_rotate_candidates.len()
                                        {
                                            let old_ver = auto_rotate_candidates[auto_idx];
                                            auto_idx += 1;
                                            let old_proof =
                                                compute_challenge_proof(&old_ver, &auth_nonce);
                                            let rot = ClientMsg::AutoRotatePlayerPassword {
                                                old_password_proof: old_proof,
                                                new_verifier: confirmed_player_ver,
                                            };
                                            if let Ok(b) = encode_client_msg(&rot) {
                                                client.send_message(CHANNEL_RELIABLE_ORDERED, b);
                                            }
                                        } else if matches!(
                                            reason,
                                            AuthFailureReason::WrongPlayerPassword
                                                | AuthFailureReason::OldPasswordDidNotMatch
                                                | AuthFailureReason::NicknameAlreadyOnline
                                                | AuthFailureReason::InvalidNickname
                                        ) {
                                            let _ =
                                                ev_tx.send(NetClientEvent::NeedPasswordResolution {
                                                    reason,
                                                    auth_nonce,
                                                });
                                        } else {
                                            let err_msg = match reason {
                                                AuthFailureReason::BadServerPassword => {
                                                    "Wrong server password".to_string()
                                                }
                                                AuthFailureReason::ProtocolMismatch {
                                                    server_version,
                                                } => {
                                                    format!(
                                                        "Protocol mismatch (server v{})",
                                                        server_version
                                                    )
                                                }
                                                AuthFailureReason::ServerFull => {
                                                    "Server is full".to_string()
                                                }
                                                _ => "Authentication rejected".to_string(),
                                            };
                                            let _ = ev_tx
                                                .send(NetClientEvent::Disconnected(err_msg));
                                            client.disconnect();
                                            return;
                                        }
                                    }
                                    ServerMsg::ServerClosing => {
                                        let _ = ev_tx.send(NetClientEvent::Disconnected(
                                            "Server closed by host".to_string(),
                                        ));
                                        client.disconnect();
                                        return;
                                    }
                                    ServerMsg::Kicked { reason } => {
                                        let msg = if reason.is_empty() {
                                            "Kicked from server".to_string()
                                        } else {
                                            format!("Kicked: {}", reason)
                                        };
                                        let _ = ev_tx.send(NetClientEvent::Disconnected(msg));
                                        client.disconnect();
                                        return;
                                    }
                                    other => {
                                        let _ =
                                            ev_tx.send(NetClientEvent::ServerMessage(other));
                                    }
                                },
                                Err(e) => {
                                    eprintln!(
                                        "[NET CLIENT] Failed to decode ServerMsg ({} bytes): {}",
                                        raw.len(),
                                        e
                                    );
                                    if !auth_accepted_seen {
                                        let _ = ev_tx.send(NetClientEvent::Disconnected(format!(
                                            "Protocol mismatch or invalid server packet: {}",
                                            e
                                        )));
                                        client.disconnect();
                                        return;
                                    }
                                }
                            }
                        }

                        for raw in client.receive_messages(CHANNEL_UNRELIABLE) {
                            if let Ok(msg) = decode_server_msg(&raw) {
                                let _ = ev_tx.send(NetClientEvent::ServerMessage(msg));
                            }
                        }
                    }

                    if matches!(client.state, ClientTransportState::Connected) {
                        let rtt = client.rtt_ms();
                        if rtt > 0 {
                            ping_clone.store(rtt, Ordering::Relaxed);
                        }
                    }

                    if let ClientTransportState::Disconnected(reason) = &client.state {
                        let _ = ev_tx.send(NetClientEvent::Disconnected(reason.clone()));
                        return;
                    }

                    client.flush();
                    thread::sleep(Duration::from_millis(2));
                }

                if !matches!(client.state, ClientTransportState::Disconnected(_)) {
                    client.disconnect();
                }
            })
            .ok();

        Self::Remote(RemoteSessionState {
            cmd_tx,
            ev_rx,
            running,
            ping_ms,
            join_handle,
            my_client_id: 0,
            my_role: PlayerRole::Player,
            server_name: String::new(),
            my_creative_mode: false,
            world_creative_mode: false,
        })
    }

    pub fn is_host(&self) -> bool {
        matches!(self, Self::Host(_))
    }

    pub fn my_client_id(&self) -> u64 {
        match self {
            Self::Host(h) => h.local_client_id,
            Self::Remote(r) => r.my_client_id,
        }
    }

    pub fn my_role(&self) -> PlayerRole {
        match self {
            Self::Host(_) => PlayerRole::Owner,
            Self::Remote(r) => r.my_role,
        }
    }

    pub fn my_ping_ms(&self) -> u16 {
        match self {
            Self::Host(_) => 0,
            Self::Remote(r) => r.ping_ms.load(Ordering::Relaxed),
        }
    }

    pub fn set_identity(&mut self, client_id: u64, role: PlayerRole, srv_name: String) {
        if let Self::Remote(r) = self {
            r.my_client_id = client_id;
            r.my_role = role;
            r.server_name = srv_name;
        }
    }

    pub fn set_my_role(&mut self, role: PlayerRole) {
        if let Self::Remote(r) = self {
            r.my_role = role;
        }
    }

    pub fn server_name(&self) -> &str {
        match self {
            Self::Host(h) => &h.server_name,
            Self::Remote(r) => &r.server_name,
        }
    }

    pub fn send_reliable(&self, msg: &ClientMsg) {
        match self {
            Self::Host(h) => h.send_local_msg(msg),
            Self::Remote(r) => {
                if let Ok(b) = encode_client_msg(msg) {
                    let _ = r.cmd_tx.send(ClientThreadCmd::SendReliable(b));
                }
            }
        }
    }

    pub fn send_unreliable(&self, msg: &ClientMsg) {
        match self {
            Self::Host(h) => h.send_local_msg(msg),
            Self::Remote(r) => {
                if let Ok(b) = encode_client_msg(msg) {
                    let _ = r.cmd_tx.send(ClientThreadCmd::SendUnreliable(b));
                }
            }
        }
    }

    pub fn submit_manual_password_fix(
        &self,
        old_password: String,
        new_password: String,
        new_nickname: Option<String>,
        auth_nonce: [u8; 32],
    ) {
        if let Self::Remote(r) = self {
            let _ = r.cmd_tx.send(ClientThreadCmd::SubmitManualPasswordFix {
                old_password,
                new_password,
                new_nickname,
                auth_nonce,
            });
        }
    }

    pub fn submit_new_nickname(&self, new_nickname: String, auth_nonce: [u8; 32]) {
        if let Self::Remote(r) = self {
            let _ = r.cmd_tx.send(ClientThreadCmd::SubmitNewNickname {
                new_nickname,
                auth_nonce,
            });
        }
    }

    pub fn poll_events(&mut self) -> Vec<NetClientEvent> {
        let mut out = Vec::new();
        match self {
            Self::Host(h) => {
                for msg in h.poll_local_msgs() {
                    if let ServerMsg::AuthAccepted {
                        your_client_id,
                        your_role,
                        compressed_world,
                        server_name,
                    } = msg
                    {
                        if let Ok(snapshot) =
                            decompress_payload::<WorldSnapshotData>(&compressed_world)
                        {
                            let is_creative = snapshot.creative_mode;
                            out.push(NetClientEvent::Connected {
                                accepted_nickname: h.owner_nickname.clone(),
                                updated_password: None,
                                your_client_id,
                                your_role,
                                server_name,
                                snapshot,
                            });
                            let _ = is_creative;
                        }
                    } else {
                        out.push(NetClientEvent::ServerMessage(msg));
                    }
                }
            }
            Self::Remote(r) => {
                while let Ok(ev) = r.ev_rx.try_recv() {
                    match &ev {
                        NetClientEvent::Connected {
                            your_client_id,
                            your_role,
                            server_name,
                            snapshot,
                            ..
                        } => {
                            r.my_client_id = *your_client_id;
                            r.my_role = *your_role;
                            r.server_name = server_name.clone();
                            r.world_creative_mode = snapshot.creative_mode;
                            r.my_creative_mode = snapshot.creative_mode;
                        }
                        NetClientEvent::ServerMessage(ServerMsg::WorldModeUpdated {
                            creative_mode,
                            ..
                        }) => {
                            r.world_creative_mode = *creative_mode;
                        }
                        NetClientEvent::ServerMessage(ServerMsg::GameModeChanged {
                            creative_mode,
                            ..
                        }) => {
                            r.world_creative_mode = *creative_mode;
                            r.my_creative_mode = *creative_mode;
                        }
                        NetClientEvent::ServerMessage(ServerMsg::PersonalGameModeChanged {
                            creative_mode,
                        }) => {
                            r.my_creative_mode = *creative_mode;
                        }
                        NetClientEvent::ServerMessage(ServerMsg::PlayerRoleChanged {
                            client_id,
                            new_role,
                        }) if *client_id == r.my_client_id => {
                            r.my_role = *new_role;
                            if !new_role.is_admin() {
                                r.my_creative_mode = r.world_creative_mode;
                            }
                        }
                        NetClientEvent::ServerMessage(ServerMsg::PlayerStatesBatch {
                            pings,
                            ..
                        }) => {
                            if r.ping_ms.load(Ordering::Relaxed) == 0 {
                                if let Some(&(_, p)) =
                                    pings.iter().find(|&&(cid, _)| cid == r.my_client_id)
                                {
                                    if p > 0 {
                                        r.ping_ms.store(p, Ordering::Relaxed);
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                    out.push(ev);
                }
            }
        }
        out
    }

    pub fn snapshot_host_players_db(&self) -> Option<ServerPlayersDatabase> {
        match self {
            Self::Host(h) => Some(h.snapshot_players_db()),
            Self::Remote(_) => None,
        }
    }

    pub fn set_host_world_archive_path(&self, new_path: Option<String>) {
        if let Self::Host(h) = self {
            h.set_world_archive_path(new_path);
        }
    }

    pub fn shutdown(&mut self) {
        match self {
            Self::Host(h) => h.shutdown(),
            Self::Remote(r) => {
                r.running.store(false, Ordering::Relaxed);
                let _ = r.cmd_tx.send(ClientThreadCmd::Disconnect);
                if let Some(h) = r.join_handle.take() {
                    let _ = h.join();
                }
            }
        }
    }
}

impl Drop for MultiplayerSession {
    fn drop(&mut self) {
        self.shutdown();
    }
}