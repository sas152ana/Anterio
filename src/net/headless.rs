use crossbeam_channel::{unbounded, Sender};
use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use crate::camera::{CameraManager, CineCamData};
use crate::io::ProjectFile;
use std::path::PathBuf;

use crate::net::address::{detect_local_lan_ip, fetch_public_ip_blocking};
use crate::net::auth_store::{ServerPlayerRecord, ServerPlayersDatabase};
use crate::net::eos_service::{
    format_room_code_display, EosAvailability, EosHostOptions, EosRoomVisibility, EosService,
};
use crate::config::SubspaceEnv;
use crate::net::protocol::{
    encode_server_msg, PlayerRole, ServerMsg, ServerPingInfo,
    CHANNEL_RELIABLE_ORDERED, CHANNEL_UNRELIABLE, DEFAULT_MAX_PLAYERS, DEFAULT_SERVER_PORT,
    PROTOCOL_VERSION,
};
use crate::net::server::{normalize_nick, ServerCore};
use crate::net::transport::{TransportEvent, TransportServer};
use crate::net::HighResTimerGuard;
use crate::render::{is_audio_extension, is_video_extension, TextureManager};
use crate::scene::{Entity, Scene};

#[derive(Clone)]
pub struct HeadlessConfig {
    pub server_name: String,
    pub password: String,
    pub port: u16,
    pub is_wan: bool,
    pub is_eos: bool,
    pub eos_public: bool,
    pub eos_force_relays: bool,
    pub max_players: u16,
    pub world_path: Option<String>,
    pub sun_angle_time: f32,
    pub sun_angle_tilt: f32,
    pub sun_rotation_y: f32,
    pub sun_speed: f32,
    pub creative_mode: bool,
    pub fog_distance: f32,
    pub default_thickness: f32,
}

impl Default for HeadlessConfig {
    fn default() -> Self {
        Self {
            server_name: "Anterio Dedicated Server".to_string(),
            password: String::new(),
            port: DEFAULT_SERVER_PORT,
            is_wan: true,
            is_eos: false,
            eos_public: true,
            eos_force_relays: false,
            max_players: DEFAULT_MAX_PLAYERS,
            world_path: None,
            sun_angle_time: 90.0,
            sun_angle_tilt: 20.0,
            sun_rotation_y: 0.0,
            sun_speed: 0.25,
            creative_mode: true,
            fog_distance: 100.0,
            default_thickness: 0.1,
        }
    }
}

enum HeadlessCmd {
    SetMode(bool),
    SetSun {
        subspace: u8,
        time: Option<f32>,
        tilt: Option<f32>,
        rot: Option<f32>,
        speed: Option<f32>,
    },
    SetAdmin {
        nick: String,
        make_admin: bool,
        reply: Sender<Result<String, String>>,
    },
    Kick {
        target: String,
        reason: String,
        reply: Sender<Result<String, String>>,
    },
    Say(String),
    QueryPlayers(Sender<(Vec<String>, [SubspaceEnv; 10], [bool; 10], bool, usize)>),
    SaveWorld {
        path: String,
        cine_data: CineCamData,
        reply: Sender<Result<(), String>>,
    },
    UpdateMeta {
        name: Option<String>,
        password: Option<String>,
    },
    Shutdown(
        Sender<(
            Vec<Entity>,
            HashMap<String, Vec<u8>>,
            HashMap<String, PathBuf>,
            ServerPlayersDatabase,
            [SubspaceEnv; 10],
            [bool; 10],
            bool,
        )>,
    ),
}

struct RunningHeadlessHandle {
    bind_addr: SocketAddr,
    eos_room_code: Option<String>,
    cmd_tx: Sender<HeadlessCmd>,
    running: Arc<AtomicBool>,
    join_handle: Option<thread::JoinHandle<()>>,
}

pub struct HeadlessServerApp {
    pub cfg: HeadlessConfig,
    pub subspace_envs: [SubspaceEnv; 10],
    pub subspace_envs_customized: [bool; 10],
    pub active_sun_subspace: u8,
    pub entities: Vec<Entity>,
    pub textures: HashMap<String, Vec<u8>>,
    pub media_files: HashMap<String, PathBuf>,
    pub players_db: ServerPlayersDatabase,
    pub cine_cam: CameraManager,
    pub lan_ip: String,
    pub wan_ip: Option<String>,
    active_run: Option<RunningHeadlessHandle>,
}

impl HeadlessServerApp {
    pub fn new() -> Self {
        let def_cfg = HeadlessConfig::default();
        let def_env = SubspaceEnv {
            sun_time: def_cfg.sun_angle_time,
            sun_tilt: def_cfg.sun_angle_tilt,
            sun_rotation: def_cfg.sun_rotation_y,
            sun_speed: def_cfg.sun_speed,
        };
        Self {
            cfg: def_cfg,
            subspace_envs: [def_env; 10],
            subspace_envs_customized: [false; 10],
            active_sun_subspace: 0,
            entities: Vec::new(),
            textures: HashMap::new(),
            media_files: HashMap::new(),
            players_db: ServerPlayersDatabase::default(),
            cine_cam: CameraManager::new(),
            lan_ip: detect_local_lan_ip(),
            wan_ip: fetch_public_ip_blocking(),
            active_run: None,
        }
    }

    pub fn is_running(&self) -> bool {
        self.active_run.is_some()
    }

    pub fn load_world(&mut self, path: &str) -> Result<usize, String> {
        if self.is_running() {
            return Err("Stop the server first ('stop') before loading another world".to_string());
        }
        let mut scene = Scene::new();
        let mut cine = CameraManager::new();
        let (data, textures, media_files) =
            ProjectFile::load_project_headless_raw(path, &mut scene, &mut cine)?;

        self.entities = scene.entities;
        self.textures = textures;
        self.media_files = media_files;
        self.players_db = data.server_players.unwrap_or_default();
        self.cine_cam = cine;
        self.cfg.world_path = Some(path.to_string());
        let mut base_env = SubspaceEnv {
            sun_time: data.environment.sun_time,
            sun_tilt: data.environment.sun_tilt.unwrap_or(20.0),
            sun_rotation: data.environment.sun_rotation,
            sun_speed: data.environment.sun_speed,
        };
        base_env.clamp_fields();
        self.subspace_envs = [base_env; 10];
        self.subspace_envs_customized = [false; 10];
        if let Some(ref list) = data.environment.subspace_envs {
            for (i, env) in list.iter().take(10).enumerate() {
                let mut e = *env;
                e.clamp_fields();
                self.subspace_envs[i] = e;
            }
            if let Some(cust) = data.environment.subspace_envs_customized {
                self.subspace_envs_customized = cust;
            } else {
                let ref0 = self.subspace_envs[0];
                for s in 1..10 {
                    let es = self.subspace_envs[s];
                    let dt = (es.sun_time - ref0.sun_time).abs();
                    let dt_wrap = dt.min(360.0 - dt);
                    if dt_wrap > 0.5
                        || (es.sun_tilt - ref0.sun_tilt).abs() > 0.1
                        || (es.sun_rotation - ref0.sun_rotation).abs() > 0.1
                        || (es.sun_speed - ref0.sun_speed).abs() > 0.005
                    {
                        self.subspace_envs_customized[s] = true;
                    }
                }
            }
        }
        self.cfg.sun_angle_time = self.subspace_envs[0].sun_time;
        self.cfg.sun_angle_tilt = self.subspace_envs[0].sun_tilt;
        self.cfg.sun_rotation_y = self.subspace_envs[0].sun_rotation;
        self.cfg.sun_speed = self.subspace_envs[0].sun_speed;
        self.cfg.creative_mode = data.player.creative_mode;
        self.cfg.fog_distance = data.settings.fog_distance;
        self.cfg.default_thickness = data.settings.default_thickness;
        Ok(self.entities.len())
    }

    pub fn save_world(&mut self, out_path: Option<&str>) -> Result<String, String> {
        let raw_target = out_path
            .map(|s| s.to_string())
            .or_else(|| self.cfg.world_path.clone())
            .unwrap_or_else(|| "headless_world.ant".to_string());
        let target_path = ProjectFile::normalize_save_path(&raw_target);

        if let Some(ref run) = self.active_run {
            let (tx, rx) = unbounded();
            run.cmd_tx
                .send(HeadlessCmd::SaveWorld {
                    path: target_path.clone(),
                    cine_data: self.cine_cam.to_data(),
                    reply: tx,
                })
                .map_err(|e| e.to_string())?;
            rx.recv_timeout(Duration::from_secs(10))
                .map_err(|e| format!("Save timeout: {}", e))??;
            self.cfg.world_path = Some(target_path.clone());
            Ok(target_path)
        } else {
            save_snapshot_to_disk(
                &target_path,
                &self.entities,
                &self.textures,
                &self.media_files,
                &self.players_db,
                &self.cfg,
                &self.subspace_envs,
                self.subspace_envs_customized,
                &self.cine_cam,
            )?;
            self.cfg.world_path = Some(target_path.clone());
            Ok(target_path)
        }
    }

    pub fn start_server(&mut self) -> Result<SocketAddr, String> {
        if self.is_running() {
            return Err("Server is already running".to_string());
        }
        if self.cfg.server_name.trim().is_empty() {
            return Err("Server name cannot be empty (use: name <text>)".to_string());
        }
        if self.cfg.password.is_empty() {
            return Err("Server password is required (use: password <pass>)".to_string());
        }
        if !self.cfg.is_eos && self.cfg.port < 1024 {
            return Err("Port must be in range 1024..65535".to_string());
        }

        let bind_ip = if self.cfg.is_wan {
            "0.0.0.0"
        } else {
            self.lan_ip.as_str()
        };
        let bind_addr: SocketAddr = format!("{}:{}", bind_ip, self.cfg.port)
            .parse()
            .or_else(|_| format!("0.0.0.0:{}", self.cfg.port).parse())
            .map_err(|e| format!("Invalid bind address: {}", e))?;

        let ping_info = Arc::new(RwLock::new(ServerPingInfo {
            server_name: self.cfg.server_name.clone(),
            protocol_version: PROTOCOL_VERSION,
            players_online: 0,
            max_players: self.cfg.max_players,
            creative_mode: self.cfg.creative_mode,
            has_password: true,
            client_nonce: 0,
        }));

        let mut transport = if self.cfg.is_eos {
            let eos_opts = EosHostOptions {
                visibility: if self.cfg.eos_public {
                    EosRoomVisibility::Public
                } else {
                    EosRoomVisibility::CodeOnly
                },
                force_relays: self.cfg.eos_force_relays,
            };
            TransportServer::bind_eos(self.cfg.max_players, Arc::clone(&ping_info), &eos_opts)?
        } else {
            TransportServer::bind(bind_addr, self.cfg.max_players, Arc::clone(&ping_info))?
        };
        let actual_addr = transport.local_addr().unwrap_or(bind_addr);
        let eos_room_code = transport.eos_room_code();

        let mut core = ServerCore::new_headless(
            self.cfg.server_name.clone(),
            self.cfg.password.clone(),
            self.cfg.world_path.clone(),
            self.players_db.clone(),
            self.entities.clone(),
            self.textures.clone(),
            self.cfg.sun_angle_time,
            self.cfg.sun_angle_tilt,
            self.cfg.sun_rotation_y,
            self.cfg.sun_speed,
            self.cfg.creative_mode,
            self.cfg.fog_distance,
            self.cfg.default_thickness,
            ping_info,
        );
        core.media_files = self.media_files.clone();
        core.subspace_envs = self.subspace_envs;
        core.subspace_envs_customized = self.subspace_envs_customized;
        core.sun_angle_time = self.subspace_envs[0].sun_time;
        core.sun_angle_tilt = self.subspace_envs[0].sun_tilt;
        core.sun_rotation_y = self.subspace_envs[0].sun_rotation;
        core.sun_speed = self.subspace_envs[0].sun_speed;

        let (cmd_tx, cmd_rx) = unbounded::<HeadlessCmd>();
        let running = Arc::new(AtomicBool::new(true));
        let run_clone = Arc::clone(&running);
        let cfg_snapshot = self.cfg.clone();

        let join_handle = thread::Builder::new()
            .name("anterio_headless_server".to_string())
            .spawn(move || {
                let _timer_guard = HighResTimerGuard::new();
                let mut last_tick = Instant::now();
                let mut last_bcast = Instant::now();
                let mut connected_ids: Vec<u64> = Vec::new();

                while run_clone.load(Ordering::Relaxed) {
                    while let Ok(cmd) = cmd_rx.try_recv() {
                        match cmd {
                            HeadlessCmd::SetMode(creative) => {
                                core.console_set_game_mode(creative, &mut transport);
                            }
                            HeadlessCmd::SetSun {
                                subspace,
                                time,
                                tilt,
                                rot,
                                speed,
                            } => {
                                core.console_set_sun_in_subspace(
                                    subspace,
                                    time,
                                    tilt,
                                    rot,
                                    speed,
                                    &mut transport,
                                );
                            }
                            HeadlessCmd::SetAdmin {
                                nick,
                                make_admin,
                                reply,
                            } => {
                                let res =
                                    core.console_set_admin_by_nick(&nick, make_admin, &mut transport);
                                let _ = reply.send(res);
                            }
                            HeadlessCmd::Kick {
                                target,
                                reason,
                                reply,
                            } => {
                                let res = core.console_kick(&target, &reason, &mut transport);
                                let _ = reply.send(res);
                            }
                            HeadlessCmd::Say(text) => {
                                if let Ok(b) = encode_server_msg(&ServerMsg::ChatBroadcast {
                                    sender: "[Server]".to_string(),
                                    text,
                                }) {
                                    core.broadcast_online(
                                        None,
                                        CHANNEL_RELIABLE_ORDERED,
                                        b,
                                        &mut transport,
                                    );
                                }
                            }
                            HeadlessCmd::QueryPlayers(reply) => {
                                let stats = core.console_player_stats(&transport);
                                let _ = reply.send((
                                    stats,
                                    core.subspace_envs,
                                    core.subspace_envs_customized,
                                    core.creative_mode,
                                    core.scene.entities.len(),
                                ));
                            }
                            HeadlessCmd::SaveWorld {
                                path,
                                cine_data,
                                reply,
                            } => {
                                let mut snap_cfg = cfg_snapshot.clone();
                                snap_cfg.sun_angle_time = core.subspace_envs[0].sun_time;
                                snap_cfg.sun_angle_tilt = core.subspace_envs[0].sun_tilt;
                                snap_cfg.sun_rotation_y = core.subspace_envs[0].sun_rotation;
                                snap_cfg.sun_speed = core.subspace_envs[0].sun_speed;
                                snap_cfg.creative_mode = core.creative_mode;
                                core.flush_online_positions_to_db();
                                let mut cine_cam = CameraManager::new();
                                cine_cam.from_data(cine_data);
                                let res = save_snapshot_to_disk(
                                    &path,
                                    &core.scene.entities,
                                    &core.textures,
                                    &core.media_files,
                                    &core.players_db,
                                    &snap_cfg,
                                    &core.subspace_envs,
                                    core.subspace_envs_customized,
                                    &cine_cam,
                                );
                                if res.is_ok() {
                                    core.world_archive_path = Some(path.clone());
                                    core.last_saved_players_db = core.players_db.clone();
                                }
                                let _ = reply.send(res);
                            }
                            HeadlessCmd::UpdateMeta { name, password } => {
                                core.console_update_meta(name, password);
                                transport.sync_eos_session_meta();
                            }
                            HeadlessCmd::Shutdown(reply) => {
                                if let Ok(b) = encode_server_msg(&ServerMsg::ServerClosing) {
                                    core.broadcast_online(
                                        None,
                                        CHANNEL_RELIABLE_ORDERED,
                                        b,
                                        &mut transport,
                                    );
                                    transport.flush();
                                }
                                core.flush_online_positions_to_db();
                                core.save_players_db();
                                let _ = reply.send((
                                    core.scene.entities.clone(),
                                    core.textures.clone(),
                                    core.media_files.clone(),
                                    core.players_db.clone(),
                                    core.subspace_envs,
                                    core.subspace_envs_customized,
                                    core.creative_mode,
                                ));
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

                    for ev in transport.poll(Duration::from_secs_f32(dt)) {
                        match ev {
                            TransportEvent::ClientConnected {
                                client_id,
                                auth_nonce,
                                is_local,
                            } => {
                                core.register_pending_client(client_id, auth_nonce, is_local);
                                if !connected_ids.contains(&client_id) {
                                    connected_ids.push(client_id);
                                }
                            }
                            TransportEvent::ClientDisconnected { client_id } => {
                                connected_ids.retain(|&id| id != client_id);
                                core.on_client_disconnected(client_id, &mut transport);
                            }
                        }
                    }

                    let ids_snap = connected_ids.clone();
                    for cid in ids_snap {
                        for m in transport.receive_messages(cid, CHANNEL_RELIABLE_ORDERED) {
                            core.handle_raw_client_message(cid, &m, &mut transport);
                        }
                        for m in transport.receive_messages(cid, CHANNEL_UNRELIABLE) {
                            core.handle_raw_client_message(cid, &m, &mut transport);
                        }
                    }

                    core.step_simulation(dt, &mut transport);
                    if last_bcast.elapsed() >= Duration::from_millis(16) {
                        last_bcast = Instant::now();
                        core.broadcast_player_states(&mut transport);
                    }
                    transport.flush();
                    thread::sleep(Duration::from_millis(2));
                }
                transport.shutdown_backend();
            })
            .map_err(|e| format!("Failed to spawn headless server thread: {}", e))?;

        self.active_run = Some(RunningHeadlessHandle {
            bind_addr: actual_addr,
            eos_room_code,
            cmd_tx,
            running,
            join_handle: Some(join_handle),
        });
        Ok(actual_addr)
    }

    pub fn stop_server(&mut self) -> Result<(), String> {
        let Some(mut run) = self.active_run.take() else {
            return Err("Server is not running".to_string());
        };
        let (tx, rx) = unbounded();
        let _ = run.cmd_tx.send(HeadlessCmd::Shutdown(tx));
        if let Ok((ents, texs, media, pdb, sub_envs, sub_cust, creative)) =
            rx.recv_timeout(Duration::from_secs(3))
        {
            self.entities = ents;
            self.textures = texs;
            self.media_files = media;
            self.players_db = pdb;
            self.subspace_envs = sub_envs;
            self.subspace_envs_customized = sub_cust;
            self.cfg.sun_angle_time = sub_envs[0].sun_time;
            self.cfg.sun_angle_tilt = sub_envs[0].sun_tilt;
            self.cfg.sun_rotation_y = sub_envs[0].sun_rotation;
            self.cfg.sun_speed = sub_envs[0].sun_speed;
            self.cfg.creative_mode = creative;
        }
        run.running.store(false, Ordering::Relaxed);
        if let Some(h) = run.join_handle.take() {
            let _ = h.join();
        }
        Ok(())
    }

    pub fn process_command(&mut self, raw_line: &str) -> (Vec<String>, bool) {
        let line = raw_line.trim();
        if line.is_empty() {
            return (Vec::new(), false);
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let cmd = parts.next().unwrap_or("").to_lowercase();
        let rest = parts.next().unwrap_or("").trim();
        let mut out = Vec::new();

        match cmd.as_str() {
            "help" | "?" => {
                out.extend(headless_help_lines());
            }
            "status" | "info" => {
                if let Some(ref run) = self.active_run {
                    let (tx, rx) = unbounded();
                    let _ = run.cmd_tx.send(HeadlessCmd::QueryPlayers(tx));
                    if let Ok((players, sub_envs, sub_cust, creative, ent_cnt)) =
                        rx.recv_timeout(Duration::from_secs(1))
                    {
                        self.subspace_envs = sub_envs;
                        self.subspace_envs_customized = sub_cust;
                        let s_idx = (self.active_sun_subspace as usize).min(9);
                        let st = sub_envs[s_idx].sun_time;
                        let stl = sub_envs[s_idx].sun_tilt;
                        let sr = sub_envs[s_idx].sun_rotation;
                        let ss = sub_envs[s_idx].sun_speed;
                        self.cfg.sun_angle_time = sub_envs[0].sun_time;
                        self.cfg.sun_angle_tilt = sub_envs[0].sun_tilt;
                        self.cfg.sun_rotation_y = sub_envs[0].sun_rotation;
                        self.cfg.sun_speed = sub_envs[0].sun_speed;
                        self.cfg.creative_mode = creative;
                        if let Some(ref code) = run.eos_room_code {
                            out.push(format!(
                                "Status: RUNNING via EPIC EOS P2P | Room Code: {} | Visibility: {} | Relay: {}",
                                format_room_code_display(code),
                                if self.cfg.eos_public { "public" } else { "code_only" },
                                if self.cfg.eos_force_relays { "force" } else { "allow" }
                            ));
                        } else {
                            out.push(format!(
                                "Status: RUNNING on {} (LAN: {}, WAN: {})",
                                run.bind_addr,
                                self.lan_ip,
                                self.wan_ip.as_deref().unwrap_or("unknown")
                            ));
                        }
                        out.push(format!(
                            "Name: '{}' | Password: {} | Mode: {} | Entities: {}",
                            self.cfg.server_name,
                            if self.cfg.password.is_empty() { "NOT SET" } else { "SET" },
                            if creative { "Creative" } else { "Adventure" },
                            ent_cnt
                        ));
                        out.push(format!(
                            "Sun [#{}]: Time={:.1} deg | Tilt={:.1} deg | RotY={:.1} deg | Speed={:.2} | Online: {}/{}",
                            self.active_sun_subspace, st, stl, sr, ss, players.len(), self.cfg.max_players
                        ));
                    }
                } else {
                    let bind_desc = if self.cfg.is_eos {
                        format!(
                            "EPIC EOS P2P (visibility={}, relay={})",
                            if self.cfg.eos_public { "public" } else { "code" },
                            if self.cfg.eos_force_relays { "force" } else { "allow" }
                        )
                    } else {
                        format!(
                            "{}:{}",
                            if self.cfg.is_wan { "0.0.0.0" } else { &self.lan_ip },
                            self.cfg.port
                        )
                    };
                    out.push(format!(
                        "Status: STOPPED | LAN: {} | WAN: {} | Bind: {}",
                        self.lan_ip,
                        self.wan_ip.as_deref().unwrap_or("unknown"),
                        bind_desc
                    ));
                    if self.cfg.is_eos {
                        let eos_st = match EosService::global().availability() {
                            EosAvailability::Connecting => "Connecting...".to_string(),
                            EosAvailability::Ready { local_puid, sdk_version } => {
                                format!("Ready (SDK {}, PUID {})", sdk_version, local_puid)
                            }
                            EosAvailability::Unavailable(e) => format!("Unavailable ({})", e),
                        };
                        out.push(format!("EOS Status: {}", eos_st));
                    }
                    out.push(format!(
                        "Name: '{}' | Password: {} | Mode: {} | Entities: {}",
                        self.cfg.server_name,
                        if self.cfg.password.is_empty() { "NOT SET" } else { "SET" },
                        if self.cfg.creative_mode { "Creative" } else { "Adventure" },
                        self.entities.len()
                    ));
                    let s_idx = (self.active_sun_subspace as usize).min(9);
                    let se = self.subspace_envs[s_idx];
                    out.push(format!(
                        "Sun [#{}]: Time={:.1} deg | Tilt={:.1} deg | RotY={:.1} deg | Speed={:.2}",
                        self.active_sun_subspace, se.sun_time, se.sun_tilt, se.sun_rotation, se.sun_speed
                    ));
                }
            }
            "name" => {
                if rest.is_empty() {
                    out.push("Usage: name <server_name>".to_string());
                } else {
                    self.cfg.server_name = rest.to_string();
                    if let Some(ref run) = self.active_run {
                        let _ = run.cmd_tx.send(HeadlessCmd::UpdateMeta {
                            name: Some(rest.to_string()),
                            password: None,
                        });
                    }
                    out.push(format!("Server name set to '{}'", self.cfg.server_name));
                }
            }
            "password" | "pass" => {
                if rest.is_empty() {
                    out.push("Usage: password <password>".to_string());
                } else {
                    self.cfg.password = rest.to_string();
                    if let Some(ref run) = self.active_run {
                        let _ = run.cmd_tx.send(HeadlessCmd::UpdateMeta {
                            name: None,
                            password: Some(rest.to_string()),
                        });
                    }
                    out.push("Server password updated.".to_string());
                }
            }
            "port" => {
                if self.is_running() {
                    out.push("Stop the server first ('stop') to change port.".to_string());
                } else if let Ok(p) = rest.parse::<u16>() {
                    if p >= 1024 {
                        self.cfg.port = p;
                        out.push(format!("Port set to {}", p));
                    } else {
                        out.push("Port must be between 1024 and 65535.".to_string());
                    }
                } else {
                    out.push("Usage: port <1024..65535>".to_string());
                }
            }
            "bind" => {
                if self.is_running() {
                    out.push("Stop the server first ('stop') to change bind mode.".to_string());
                } else {
                    match rest.to_lowercase().as_str() {
                        "wan" | "public" | "internet" => {
                            self.cfg.is_eos = false;
                            self.cfg.is_wan = true;
                            out.push("Bind mode: WAN (0.0.0.0)".to_string());
                        }
                        "lan" | "local" => {
                            self.cfg.is_eos = false;
                            self.cfg.is_wan = false;
                            out.push(format!("Bind mode: LAN ({})", self.lan_ip));
                        }
                        "eos" | "epic" | "relay" => {
                            self.cfg.is_eos = true;
                            let _ = EosService::global().ensure_started();
                            out.push("Bind mode: EPIC EOS P2P / Relay (no port forwarding needed)".to_string());
                        }
                        _ => out.push("Usage: bind <lan|wan|eos>".to_string()),
                    }
                }
            }
            "eos" => {
                if self.is_running() {
                    out.push("Stop the server first ('stop') to change EOS options.".to_string());
                } else {
                    let sub_l = rest.to_lowercase();
                    match sub_l.as_str() {
                        "public" => {
                            self.cfg.eos_public = true;
                            out.push("EOS room visibility: PUBLIC (listed in room browser)".to_string());
                        }
                        "code" | "private" | "code_only" => {
                            self.cfg.eos_public = false;
                            out.push("EOS room visibility: CODE ONLY (hidden from browser)".to_string());
                        }
                        "relay allow" | "allow" => {
                            self.cfg.eos_force_relays = false;
                            out.push("EOS relay mode: AllowRelays (direct NAT punch + fallback relay)".to_string());
                        }
                        "relay force" | "force" => {
                            self.cfg.eos_force_relays = true;
                            out.push("EOS relay mode: ForceRelays (hide host IP via Epic relay)".to_string());
                        }
                        _ => out.push("Usage: eos <public|code|relay allow|relay force>".to_string()),
                    }
                }
            }
            "maxplayers" => {
                if self.is_running() {
                    out.push("Stop the server first ('stop') to change maxplayers.".to_string());
                } else if let Ok(m) = rest.parse::<u16>() {
                    self.cfg.max_players = m.clamp(1, 256);
                    out.push(format!("Max players set to {}", self.cfg.max_players));
                } else {
                    out.push("Usage: maxplayers <1..256>".to_string());
                }
            }
            "load" => {
                if rest.is_empty() {
                    out.push("Usage: load <path/to/world.ant>".to_string());
                } else {
                    match self.load_world(rest) {
                        Ok(cnt) => out.push(format!("Loaded world '{}' ({} entities)", rest, cnt)),
                        Err(e) => out.push(format!("Load error: {}", e)),
                    }
                }
            }
            "save" => {
                let p = if rest.is_empty() { None } else { Some(rest) };
                match self.save_world(p) {
                    Ok(saved_p) => out.push(format!("World saved to '{}'", saved_p)),
                    Err(e) => out.push(format!("Save error: {}", e)),
                }
            }
            "new" | "clear" => {
                if self.is_running() {
                    out.push("Stop the server first ('stop') to reset the world.".to_string());
                } else {
                    self.entities.clear();
                    self.textures.clear();
                    self.media_files.clear();
                    self.subspace_envs_customized = [false; 10];
                    self.players_db = ServerPlayersDatabase::default();
                    self.cine_cam = CameraManager::new();
                    self.cfg.world_path = None;
                    out.push("World cleared.".to_string());
                }
            }
            "mode" => {
                let creative = match rest.to_lowercase().as_str() {
                    "creative" | "c" | "1" => Some(true),
                    "adventure" | "a" | "0" => Some(false),
                    _ => None,
                };
                if let Some(c) = creative {
                    self.cfg.creative_mode = c;
                    if let Some(ref run) = self.active_run {
                        let _ = run.cmd_tx.send(HeadlessCmd::SetMode(c));
                    }
                    out.push(format!(
                        "Game mode set to {}",
                        if c { "CREATIVE" } else { "ADVENTURE" }
                    ));
                } else {
                    out.push("Usage: mode <creative|adventure>".to_string());
                }
            }
            "fog" => {
                if self.is_running() {
                    out.push("Stop the server first ('stop') to change default fog distance.".to_string());
                } else if let Ok(f) = rest.parse::<f32>() {
                    self.cfg.fog_distance = f.clamp(20.0, 500.0);
                    out.push(format!("Default fog distance set to {:.1}m", self.cfg.fog_distance));
                } else {
                    out.push("Usage: fog <20..500>".to_string());
                }
            }
            "thickness" => {
                if self.is_running() {
                    out.push("Stop the server first ('stop') to change default wall thickness.".to_string());
                } else if let Ok(th) = rest.parse::<f32>() {
                    self.cfg.default_thickness = th.clamp(0.01, 1.0);
                    out.push(format!("Default wall thickness set to {:.2}m", self.cfg.default_thickness));
                } else {
                    out.push("Usage: thickness <0.01..1.0>".to_string());
                }
            }
            "sub" | "subspace" => {
                if let Ok(s) = rest.parse::<u8>() {
                    if s <= 9 {
                        self.active_sun_subspace = s;
                        let e = self.subspace_envs[s as usize];
                        out.push(format!(
                            "Active sun subspace set to #{} (time={:.1}, rot={:.1}, speed={:.2}, tilt={:.1})",
                            s, e.sun_time, e.sun_rotation, e.sun_speed, e.sun_tilt
                        ));
                    } else {
                        out.push("Subspace must be 0..9".to_string());
                    }
                } else {
                    out.push("Usage: sub <0..9>".to_string());
                }
            }
            "tilt" => {
                let (sub, val_str) = parse_opt_sub_prefix(rest, self.active_sun_subspace);
                if let Ok(tl) = val_str.parse::<f32>() {
                    let clamped = tl.clamp(-89.0, 89.0);
                    self.subspace_envs[sub as usize].sun_tilt = clamped;
                    if sub == 0 {
                        self.cfg.sun_angle_tilt = clamped;
                        for s in 1..10 {
                            if !self.subspace_envs_customized[s] {
                                self.subspace_envs[s].sun_tilt = clamped;
                            }
                        }
                    } else {
                        self.subspace_envs_customized[sub as usize] = true;
                    }
                    if let Some(ref run) = self.active_run {
                        let _ = run.cmd_tx.send(HeadlessCmd::SetSun {
                            subspace: sub,
                            time: None,
                            tilt: Some(clamped),
                            rot: None,
                            speed: None,
                        });
                    }
                    out.push(format!("Sun [#{}] tilt set to {:.1} deg", sub, clamped));
                } else {
                    out.push("Usage: tilt [@sub] <-89..89>".to_string());
                }
            }
            "time" => {
                let (sub, val_str) = parse_opt_sub_prefix(rest, self.active_sun_subspace);
                if let Ok(t) = val_str.parse::<f32>() {
                    let wrapped = t.rem_euclid(360.0);
                    self.subspace_envs[sub as usize].sun_time = wrapped;
                    if sub == 0 {
                        self.cfg.sun_angle_time = wrapped;
                        for s in 1..10 {
                            if !self.subspace_envs_customized[s] {
                                self.subspace_envs[s].sun_time = wrapped;
                            }
                        }
                    } else {
                        self.subspace_envs_customized[sub as usize] = true;
                    }
                    if let Some(ref run) = self.active_run {
                        let _ = run.cmd_tx.send(HeadlessCmd::SetSun {
                            subspace: sub,
                            time: Some(wrapped),
                            tilt: None,
                            rot: None,
                            speed: None,
                        });
                    }
                    out.push(format!("Sun [#{}] time set to {:.1} deg", sub, wrapped));
                } else {
                    out.push("Usage: time [@sub] <degrees 0..360> (e.g. 90=noon, 180=sunset, 270=night)".to_string());
                }
            }
            "speed" => {
                let (sub, val_str) = parse_opt_sub_prefix(rest, self.active_sun_subspace);
                if let Ok(s) = val_str.parse::<f32>() {
                    let clamped = s.clamp(-25.0, 25.0);
                    self.subspace_envs[sub as usize].sun_speed = clamped;
                    if sub == 0 {
                        self.cfg.sun_speed = clamped;
                        for idx in 1..10 {
                            if !self.subspace_envs_customized[idx] {
                                self.subspace_envs[idx].sun_speed = clamped;
                            }
                        }
                    } else {
                        self.subspace_envs_customized[sub as usize] = true;
                    }
                    if let Some(ref run) = self.active_run {
                        let _ = run.cmd_tx.send(HeadlessCmd::SetSun {
                            subspace: sub,
                            time: None,
                            tilt: None,
                            rot: None,
                            speed: Some(clamped),
                        });
                    }
                    out.push(format!("Sun [#{}] speed set to {:.2}", sub, clamped));
                } else {
                    out.push("Usage: speed [@sub] <-25..25> (0=freeze, 0.25=standard)".to_string());
                }
            }
            "sun" => {
                let (sub, nums_str) = parse_opt_sub_prefix(rest, self.active_sun_subspace);
                let nums: Vec<f32> = nums_str
                    .split_whitespace()
                    .filter_map(|s| s.parse::<f32>().ok())
                    .collect();
                if nums.is_empty() {
                    out.push("Usage: sun [@sub] <time_deg> [rot_y_deg] [speed] [tilt_deg]".to_string());
                } else {
                    let t = nums.first().copied();
                    let r = nums.get(1).copied();
                    let s = nums.get(2).copied();
                    let tl = nums.get(3).copied();
                    let env = &mut self.subspace_envs[sub as usize];
                    if let Some(tv) = t {
                        env.sun_time = tv.rem_euclid(360.0);
                    }
                    if let Some(rv) = r {
                        env.sun_rotation = rv.rem_euclid(360.0);
                    }
                    if let Some(sv) = s {
                        env.sun_speed = sv.clamp(-25.0, 25.0);
                    }
                    if let Some(tlv) = tl {
                        env.sun_tilt = tlv.clamp(-89.0, 89.0);
                    }
                    let e_snap = *env;
                    if sub == 0 {
                        self.cfg.sun_angle_time = e_snap.sun_time;
                        self.cfg.sun_rotation_y = e_snap.sun_rotation;
                        self.cfg.sun_speed = e_snap.sun_speed;
                        self.cfg.sun_angle_tilt = e_snap.sun_tilt;
                        for idx in 1..10 {
                            if !self.subspace_envs_customized[idx] {
                                self.subspace_envs[idx] = e_snap;
                            }
                        }
                    } else {
                        self.subspace_envs_customized[sub as usize] = true;
                    }
                    if let Some(ref run) = self.active_run {
                        let _ = run.cmd_tx.send(HeadlessCmd::SetSun {
                            subspace: sub,
                            time: t,
                            tilt: tl,
                            rot: r,
                            speed: s,
                        });
                    }
                    out.push(format!(
                        "Sun [#{}] updated: time={:.1} deg, rot={:.1} deg, speed={:.2}, tilt={:.1} deg",
                        sub, e_snap.sun_time, e_snap.sun_rotation, e_snap.sun_speed, e_snap.sun_tilt
                    ));
                }
            }
            "admin" => {
                let mut sub_parts = rest.splitn(2, char::is_whitespace);
                let sub = sub_parts.next().unwrap_or("").to_lowercase();
                let arg = sub_parts.next().unwrap_or("").trim();
                match sub.as_str() {
                    "add" if !arg.is_empty() => {
                        if let Some(ref run) = self.active_run {
                            let (tx, rx) = unbounded();
                            let _ = run.cmd_tx.send(HeadlessCmd::SetAdmin {
                                nick: arg.to_string(),
                                make_admin: true,
                                reply: tx,
                            });
                            match rx.recv_timeout(Duration::from_secs(2)) {
                                Ok(Ok(nick)) => {
                                    out.push(format!("Granted admin rights to '{}'", nick));
                                }
                                Ok(Err(e)) => out.push(format!("Error: {}", e)),
                                Err(_) => out.push("Server did not respond.".to_string()),
                            }
                        } else {
                            let nick = normalize_nick(arg);
                            let key = ServerPlayersDatabase::nick_key(&nick);
                            if let Some(rec) = self.players_db.players.get_mut(&key) {
                                rec.role = PlayerRole::Admin;
                            } else {
                                self.players_db.players.insert(
                                    key,
                                    ServerPlayerRecord {
                                        nickname: nick.clone(),
                                        password_verifier_hex: String::new(),
                                        role: PlayerRole::Admin,
                                        last_pos: [0.0, 1.8, 5.0],
                                        last_yaw: -90.0,
                                        last_pitch: 0.0,
                                        last_subspace: 0,
                                    },
                                );
                            }
                            if let Some(ref wp) = self.cfg.world_path {
                                let _ = ProjectFile::update_players_in_project(wp, &self.players_db);
                            }
                            out.push(format!("Pre-registered '{}' as Admin in world database", nick));
                        }
                    }
                    "remove" | "del" if !arg.is_empty() => {
                        if let Some(ref run) = self.active_run {
                            let (tx, rx) = unbounded();
                            let _ = run.cmd_tx.send(HeadlessCmd::SetAdmin {
                                nick: arg.to_string(),
                                make_admin: false,
                                reply: tx,
                            });
                            match rx.recv_timeout(Duration::from_secs(2)) {
                                Ok(Ok(nick)) => {
                                    out.push(format!("Removed admin rights from '{}'", nick));
                                }
                                Ok(Err(e)) => out.push(format!("Error: {}", e)),
                                Err(_) => out.push("Server did not respond.".to_string()),
                            }
                        } else {
                            let nick = normalize_nick(arg);
                            let key = ServerPlayersDatabase::nick_key(&nick);
                            if let Some(rec) = self.players_db.players.get_mut(&key) {
                                rec.role = PlayerRole::Player;
                                if let Some(ref wp) = self.cfg.world_path {
                                    let _ = ProjectFile::update_players_in_project(
                                        wp,
                                        &self.players_db,
                                    );
                                }
                                out.push(format!("Removed admin rights from '{}'", nick));
                            } else {
                                out.push(format!("Player '{}' not found in world database", nick));
                            }
                        }
                    }
                    "list" => {
                        let admins: Vec<String> = self
                            .players_db
                            .players
                            .values()
                            .filter(|r| r.role.is_admin())
                            .map(|r| {
                                let pw = if r.password_verifier_hex.is_empty() {
                                    "pending first join"
                                } else {
                                    "password locked"
                                };
                                format!("{} ({})", r.nickname, pw)
                            })
                            .collect();
                        if admins.is_empty() {
                            out.push("No admins registered.".to_string());
                        } else {
                            out.push(format!("Admins: {}", admins.join(", ")));
                        }
                    }
                    _ => out.push("Usage: admin <add|remove|list> [nickname]".to_string()),
                }
            }
            "players" | "list" => {
                if let Some(ref run) = self.active_run {
                    let (tx, rx) = unbounded();
                    let _ = run.cmd_tx.send(HeadlessCmd::QueryPlayers(tx));
                    if let Ok((players, ..)) = rx.recv_timeout(Duration::from_secs(2)) {
                        if players.is_empty() {
                            out.push("No players currently connected.".to_string());
                        } else {
                            out.push(format!("Connected players ({}):", players.len()));
                            out.extend(players);
                        }
                    }
                } else {
                    out.push("Server is stopped (0 players).".to_string());
                }
            }
            "kick" => {
                let mut k_parts = rest.splitn(2, char::is_whitespace);
                let target = k_parts.next().unwrap_or("").trim();
                let reason = k_parts.next().unwrap_or("Kicked by server console").trim();
                if target.is_empty() {
                    out.push("Usage: kick <nickname_or_id> [reason]".to_string());
                } else if let Some(ref run) = self.active_run {
                    let (tx, rx) = unbounded();
                    let _ = run.cmd_tx.send(HeadlessCmd::Kick {
                        target: target.to_string(),
                        reason: reason.to_string(),
                        reply: tx,
                    });
                    match rx.recv_timeout(Duration::from_secs(2)) {
                        Ok(Ok(nick)) => out.push(format!("Kicked '{}'", nick)),
                        Ok(Err(e)) => out.push(format!("Error: {}", e)),
                        Err(_) => out.push("Server did not respond.".to_string()),
                    }
                } else {
                    out.push("Server is not running.".to_string());
                }
            }
            "say" => {
                if rest.is_empty() {
                    out.push("Usage: say <message>".to_string());
                } else if let Some(ref run) = self.active_run {
                    let _ = run.cmd_tx.send(HeadlessCmd::Say(rest.to_string()));
                    out.push(format!("[Server]: {}", rest));
                } else {
                    out.push("Server is not running.".to_string());
                }
            }
            "start" => match self.start_server() {
                Ok(addr) => {
                    if let Some(ref run) = self.active_run {
                        if let Some(ref code) = run.eos_room_code {
                            out.push(format!(
                                "Server STARTED via EPIC EOS P2P! Room Code: {}",
                                format_room_code_display(code)
                            ));
                            out.push(format!(
                                "Visibility: {} | Relay: {}",
                                if self.cfg.eos_public { "Public" } else { "Code Only" },
                                if self.cfg.eos_force_relays { "ForceRelays" } else { "AllowRelays" }
                            ));
                        } else {
                            out.push(format!("Server STARTED on {}", addr));
                            out.push(format!(
                                "LAN: {}:{} | WAN: {}:{}",
                                self.lan_ip,
                                self.cfg.port,
                                self.wan_ip.as_deref().unwrap_or("unknown"),
                                self.cfg.port
                            ));
                        }
                    }
                }
                Err(e) => out.push(format!("Failed to start: {}", e)),
            },
            "stop" => match self.stop_server() {
                Ok(()) => out.push("Server STOPPED.".to_string()),
                Err(e) => out.push(format!("Stop info: {}", e)),
            },
            "exit" | "quit" => {
                if self.is_running() {
                    let _ = self.stop_server();
                }
                out.push("Shutting down Anterio dedicated server.".to_string());
                return (out, true);
            }
            _ => {
                out.push(format!("Unknown command '{}'. Type 'help' for commands.", cmd));
            }
        }

        (out, false)
    }
}

fn parse_opt_sub_prefix(rest: &str, default_sub: u8) -> (u8, &str) {
    let trimmed = rest.trim();
    if let Some(after_at) = trimmed.strip_prefix('@') {
        let mut sp = after_at.splitn(2, char::is_whitespace);
        if let Some(num_s) = sp.next() {
            if let Ok(sub) = num_s.parse::<u8>() {
                if sub <= 9 {
                    return (sub, sp.next().unwrap_or("").trim());
                }
            }
        }
    }
    (default_sub.min(9), trimmed)
}

#[allow(clippy::too_many_arguments)]
fn save_snapshot_to_disk(
    path: &str,
    entities: &[Entity],
    textures: &HashMap<String, Vec<u8>>,
    media_files: &HashMap<String, PathBuf>,
    players_db: &ServerPlayersDatabase,
    cfg: &HeadlessConfig,
    subspace_envs: &[SubspaceEnv; 10],
    subspace_envs_customized: [bool; 10],
    cine_cam: &CameraManager,
) -> Result<(), String> {
    let mut scene = Scene::new();
    scene.entities = entities.to_vec();
    let mut tex_mgr = TextureManager::new();
    for (k, bytes) in textures {
        tex_mgr.register_raw_data(k, bytes.clone());
    }
    for (k, fpath) in media_files {
        if is_video_extension(k) {
            tex_mgr.register_video_file(k, fpath.clone());
        } else if is_audio_extension(k) {
            tex_mgr.register_audio_file(k, fpath.clone());
        } else if !textures.contains_key(k) {
            if let Ok(bytes) = std::fs::read(fpath) {
                tex_mgr.register_raw_data(k, bytes);
            }
        }
    }
    ProjectFile::save_project_with_subspaces_ex(
        path,
        &mut scene,
        glam::Vec3::new(0.0, 1.8, 5.0),
        -90.0,
        0.0,
        cfg.creative_mode,
        5.0,
        15.0,
        *subspace_envs,
        subspace_envs_customized,
        cfg.default_thickness,
        cfg.fog_distance,
        true,
        cine_cam,
        &[],
        &tex_mgr,
        Some(players_db),
        None,
    )
}

pub fn headless_help_lines() -> Vec<String> {
    vec![
        "=== Anterio Dedicated Server Commands (serverhost) ===".to_string(),
        "  help / ?                              - Show this command list".to_string(),
        "  status / info                         - Show server status, IPs, mode, sun & online".to_string(),
        "  name <server_name>                    - Set server display name".to_string(),
        "  password <pass>                       - Set required server password".to_string(),
        "  port <1024..65535>                    - Set UDP port (when stopped)".to_string(),
        "  bind <lan|wan|eos>                    - Bind to LAN, WAN or Epic Games Relay (when stopped)".to_string(),
        "  eos <public|code|relay allow|force>   - Configure Epic EOS room visibility & relay mode".to_string(),
        "  maxplayers <1..256>                   - Set player limit (when stopped)".to_string(),
        "  load <path.ant/.json>                 - Load world from file (when stopped)".to_string(),
        "  save [path.ant/.json]                 - Save current world & player DB to file".to_string(),
        "  new / clear                           - Reset to empty world (when stopped)".to_string(),
        "  mode <creative|adventure>             - Switch world mode (live or stopped)".to_string(),
        "  fog <20..500>                         - Set default fog distance (when stopped)".to_string(),
        "  thickness <0.01..1.0>                 - Set default wall thickness (when stopped)".to_string(),
        "  sub <0..9>                            - Select active subspace for sun commands".to_string(),
        "  time [@sub] <0..360>                  - Set sun time angle in degrees".to_string(),
        "  tilt [@sub] <-89..89>                 - Set sun orbit tilt angle in degrees".to_string(),
        "  speed [@sub] <-25..25>                - Set sun speed (0=freeze, 0.25=std)".to_string(),
        "  sun [@sub] <time> [rot] [spd] [tilt]  - Set sun time, rotation, speed and tilt".to_string(),
        "  admin add <nickname>                  - Grant admin rights (works before first join)".to_string(),
        "  admin remove <nickname>               - Revoke admin rights".to_string(),
        "  admin list                            - List registered admins".to_string(),
        "  players / list                        - List connected players with stats".to_string(),
        "  kick <nick_or_id> [reason]            - Kick a connected player".to_string(),
        "  say <message>                         - Broadcast chat message".to_string(),
        "  start                                 - Start server".to_string(),
        "  stop                                  - Stop server".to_string(),
        "  exit / quit                           - Stop server and exit".to_string(),
    ]
}

pub fn run_headless_cli(args: &[String]) {
    println!("=====================================================");
    println!("  ANTERIO HEADLESS SERVER (serverhost mode)");
    println!("=====================================================");

    let mut app = HeadlessServerApp::new();
    let mut autostart = false;

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--world" if i + 1 < args.len() => {
                i += 1;
                match app.load_world(&args[i]) {
                    Ok(c) => println!("Loaded world '{}' ({} entities)", args[i], c),
                    Err(e) => eprintln!("Failed to load world '{}': {}", args[i], e),
                }
            }
            "--name" if i + 1 < args.len() => {
                i += 1;
                app.cfg.server_name = args[i].clone();
            }
            "--password" | "--pass" if i + 1 < args.len() => {
                i += 1;
                app.cfg.password = args[i].clone();
            }
            "--port" if i + 1 < args.len() => {
                i += 1;
                if let Ok(p) = args[i].parse::<u16>() {
                    if p >= 1024 {
                        app.cfg.port = p;
                    }
                }
            }
            "--lan" => {
                app.cfg.is_eos = false;
                app.cfg.is_wan = false;
            }
            "--wan" => {
                app.cfg.is_eos = false;
                app.cfg.is_wan = true;
            }
            "--eos" => {
                app.cfg.is_eos = true;
                let _ = EosService::global().ensure_started();
            }
            "--eos-code" => {
                app.cfg.is_eos = true;
                app.cfg.eos_public = false;
            }
            "--eos-public" => {
                app.cfg.is_eos = true;
                app.cfg.eos_public = true;
            }
            "--force-relays" => {
                app.cfg.eos_force_relays = true;
            }
            "--maxplayers" if i + 1 < args.len() => {
                i += 1;
                if let Ok(m) = args[i].parse::<u16>() {
                    app.cfg.max_players = m.clamp(1, 256);
                }
            }
            "--mode" if i + 1 < args.len() => {
                i += 1;
                app.cfg.creative_mode = !matches!(args[i].to_lowercase().as_str(), "adventure" | "a");
            }
            "--autostart" => autostart = true,
            _ => {}
        }
        i += 1;
    }

    for line in headless_help_lines() {
        println!("{}", line);
    }
    println!();
    let (status_lines, _) = app.process_command("status");
    for line in status_lines {
        println!("{}", line);
    }

    if autostart {
        let (start_lines, _) = app.process_command("start");
        for line in start_lines {
            println!("{}", line);
        }
    }

    let stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut line_buf = String::new();
    let mut reader = stdin.lock();

    loop {
        print!("> ");
        let _ = stdout.flush();
        line_buf.clear();
        match reader.read_line(&mut line_buf) {
            Ok(0) => {
                if app.is_running() {
                    let _ = app.stop_server();
                }
                break;
            }
            Ok(_) => {
                let (out, should_exit) = app.process_command(&line_buf);
                for l in out {
                    println!("{}", l);
                }
                if should_exit {
                    break;
                }
            }
            Err(e) => {
                eprintln!("Console read error: {}", e);
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::client::{MultiplayerSession, NetClientEvent};
    use crate::net::crypto::{derive_server_password_verifier, generate_random_u64};
    use crate::render::PlayerProfile;

    #[test]
    fn test_headless_server_commands_and_preadmin_flow() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "anterio_headless_test_{}",
            generate_random_u64()
        ));
        let _ = std::fs::create_dir_all(&tmp_dir);
        let world_path = tmp_dir.join("test_world.ant");

        let mut app = HeadlessServerApp::new();
        app.cfg.is_wan = false;
        app.lan_ip = "127.0.0.1".to_string();

        // Без пароля старт должен вернуть ошибку
        let (out, exit) = app.process_command("start");
        assert!(!exit);
        assert!(out[0].contains("password"));

        app.process_command("name Headless Box");
        app.process_command("password srvpass");
        app.process_command("port 0"); // отказ < 1024
        assert_eq!(app.cfg.port, DEFAULT_SERVER_PORT);

        let rnd_port = 31000 + (generate_random_u64() % 10000) as u16;
        app.process_command(&format!("port {}", rnd_port));
        app.process_command("time 145");
        app.process_command("speed 1.5");
        app.process_command("mode adventure");
        // Заранее назначаем админом Vasya до его первого входа
        let (adm_out, _) = app.process_command("admin add Vasya");
        assert!(adm_out[0].contains("Vasya"));

        let (st_out, _) = app.process_command("start");
        assert!(st_out[0].contains("STARTED"));
        assert!(app.is_running());

        // Подключается Vasya со своим паролем -> получает пред-назначенную роль Admin!
        let mut prof1 = PlayerProfile::default();
        prof1.nickname = "Vasya".to_string();
        prof1.password = "vasya_pass".to_string();
        let mut sess1 = MultiplayerSession::connect_remote(
            format!("127.0.0.1:{}", rnd_port),
            derive_server_password_verifier("srvpass"),
            prof1,
            Vec::new(),
        );

        let mut connected_role = None;
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(3) {
            for ev in sess1.poll_events() {
                if let NetClientEvent::Connected {
                    your_role,
                    snapshot,
                    ..
                } = ev
                {
                    connected_role = Some(your_role);
                    assert!(!snapshot.creative_mode);
                    assert!((snapshot.sun_angle_time - 145.0).abs() < 1.0);
                    assert!((snapshot.sun_speed - 1.5).abs() < 0.01);
                }
            }
            if connected_role.is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(connected_role, Some(PlayerRole::Admin));

        // Проверка статистики игроков в консоли
        let (p_out, _) = app.process_command("players");
        assert!(p_out.iter().any(|l| l.contains("Vasya") && l.contains("Admin")));

        // Второй пользователь с тем же ником Vasya, но другим паролем должен получить отказ
        sess1.shutdown();
        thread::sleep(Duration::from_millis(80));

        let mut prof2 = PlayerProfile::default();
        prof2.nickname = "Vasya".to_string();
        prof2.password = "wrong_pass".to_string();
        let mut sess2 = MultiplayerSession::connect_remote(
            format!("127.0.0.1:{}", rnd_port),
            derive_server_password_verifier("srvpass"),
            prof2,
            Vec::new(),
        );
        let mut rejected = false;
        let t1 = Instant::now();
        while t1.elapsed() < Duration::from_secs(3) {
            for ev in sess2.poll_events() {
                if let NetClientEvent::NeedPasswordResolution { reason, .. } = ev {
                    assert!(
                        matches!(
                            reason,
                            crate::net::protocol::AuthFailureReason::WrongPlayerPassword
                        ),
                        "Expected WrongPlayerPassword after Vasya disconnected, got {:?}",
                        reason
                    );
                    rejected = true;
                }
            }
            if rejected {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(rejected);
        sess2.shutdown();

        // Сохраняем мир с работающего сервера: база игроков должна быть ВНУТРИ .ant, а не рядом!
        let (save_out, _) = app.process_command(&format!("save {}", world_path.to_string_lossy()));
        assert!(save_out[0].contains("saved"));
        assert!(world_path.exists());
        assert!(!tmp_dir.join("test_world.ant.players.json").exists());
        assert!(!tmp_dir.join("server_players.json").exists());

        let (exit_out, should_exit) = app.process_command("exit");
        assert!(should_exit);
        assert!(exit_out[0].contains("Shutting down"));
        assert!(!app.is_running());

        // Загружаем .ant заново в чистый HeadlessServerApp -> пред-назначенный админ Vasya внутри!
        let mut app2 = HeadlessServerApp::new();
        app2.load_world(&world_path.to_string_lossy()).unwrap();
        let vasya_rec = app2.players_db.players.get("vasya").unwrap();
        assert_eq!(vasya_rec.role, PlayerRole::Admin);
        assert!(vasya_rec.verifier_bytes().is_some());

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    fn is_effective_creative(sess: &MultiplayerSession) -> bool {
        match sess {
            MultiplayerSession::Remote(r) => {
                if r.my_role.is_admin() {
                    r.my_creative_mode
                } else {
                    r.world_creative_mode
                }
            }
            MultiplayerSession::Host(_) => false,
        }
    }

    #[test]
    fn test_headless_mode_admin_isolation_and_media_save() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "anterio_headless_mode_media_{}",
            generate_random_u64()
        ));
        let _ = std::fs::create_dir_all(&tmp_dir);
        let world_path = tmp_dir.join("mode_media_world.ant");

        let mut app = HeadlessServerApp::new();
        app.cfg.is_wan = false;
        app.lan_ip = "127.0.0.1".to_string();
        let rnd_port = 32000 + (generate_random_u64() % 10000) as u16;
        app.process_command(&format!("port {}", rnd_port));
        app.process_command("name Headless Full");
        app.process_command("password srvpass");
        app.process_command("mode adventure");
        app.process_command("admin add AdminUser");
        app.process_command("sun @2 150 45 0.5 15");
        let (st_out, _) = app.process_command("start");
        assert!(st_out[0].contains("STARTED"));

        let mut prof_admin = PlayerProfile::default();
        prof_admin.nickname = "AdminUser".to_string();
        prof_admin.password = "adm_p".to_string();
        let mut sess_admin = MultiplayerSession::connect_remote(
            format!("127.0.0.1:{}", rnd_port),
            derive_server_password_verifier("srvpass"),
            prof_admin,
            Vec::new(),
        );

        let mut prof_user = PlayerProfile::default();
        prof_user.nickname = "GuestUser".to_string();
        prof_user.password = "usr_p".to_string();
        let mut sess_user = MultiplayerSession::connect_remote(
            format!("127.0.0.1:{}", rnd_port),
            derive_server_password_verifier("srvpass"),
            prof_user,
            Vec::new(),
        );

        let mut admin_ok = false;
        let mut user_ok = false;
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(4) && !(admin_ok && user_ok) {
            for ev in sess_admin.poll_events() {
                if let NetClientEvent::Connected { your_role, .. } = ev {
                    assert_eq!(your_role, PlayerRole::Admin);
                    admin_ok = true;
                }
            }
            for ev in sess_user.poll_events() {
                if let NetClientEvent::Connected { your_role, .. } = ev {
                    assert_eq!(your_role, PlayerRole::Player);
                    user_ok = true;
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(admin_ok && user_ok);
        assert!(!is_effective_creative(&sess_user));

        // Админ включает себе личный Creative при мире в Adventure
        sess_admin.send_reliable(&crate::net::protocol::ClientMsg::SetSelfGameMode {
            creative_mode: true,
        });
        let t1 = Instant::now();
        while t1.elapsed() < Duration::from_secs(3) && !is_effective_creative(&sess_admin) {
            let _ = sess_admin.poll_events();
            thread::sleep(Duration::from_millis(10));
        }
        assert!(is_effective_creative(&sess_admin));

        // Консоль переводит мир в Creative -> обычный игрок тоже переходит в Creative
        app.process_command("mode creative");
        let t2 = Instant::now();
        while t2.elapsed() < Duration::from_secs(3) && !is_effective_creative(&sess_user) {
            let _ = sess_user.poll_events();
            let _ = sess_admin.poll_events();
            thread::sleep(Duration::from_millis(10));
        }
        assert!(is_effective_creative(&sess_user));
        assert!(is_effective_creative(&sess_admin));

        // Консоль переводит мир обратно в Adventure -> обычный игрок возвращается в Adventure,
        // а админ сохраняет свой личный Creative
        app.process_command("mode adventure");
        let t3 = Instant::now();
        while t3.elapsed() < Duration::from_secs(3) && is_effective_creative(&sess_user) {
            let _ = sess_user.poll_events();
            let _ = sess_admin.poll_events();
            thread::sleep(Duration::from_millis(10));
        }
        assert!(!is_effective_creative(&sess_user));
        assert!(is_effective_creative(&sess_admin));

        // Консоль снимает админку с онлайн AdminUser -> у него сбрасывается личный Creative
        let (rem_out, _) = app.process_command("admin remove AdminUser");
        assert!(rem_out[0].contains("Removed"));
        let t4 = Instant::now();
        while t4.elapsed() < Duration::from_secs(3) && is_effective_creative(&sess_admin) {
            let _ = sess_admin.poll_events();
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(sess_admin.my_role(), PlayerRole::Player);
        assert!(!is_effective_creative(&sess_admin));

        // Обычный игрок загружает видео на сервер и создаёт экран -> при save видео сохраняется внутрь .ant
        let vid_bytes = b"HEADLESS_MP4_PAYLOAD".to_vec();
        let vid_tmp = tmp_dir.join("clip.mp4");
        std::fs::write(&vid_tmp, &vid_bytes).unwrap();
        let vid_key = crate::render::hash_file_net_tex_key(&vid_tmp).unwrap();

        app.process_command("mode creative");
        let t5 = Instant::now();
        while t5.elapsed() < Duration::from_secs(3) && !is_effective_creative(&sess_user) {
            let _ = sess_user.poll_events();
            thread::sleep(Duration::from_millis(10));
        }
        sess_user.send_reliable(&crate::net::protocol::ClientMsg::UploadMediaStart {
            tex_key: vid_key.clone(),
            total_bytes: vid_bytes.len() as u64,
            is_video: true,
        });
        sess_user.send_reliable(&crate::net::protocol::ClientMsg::UploadMediaChunk {
            tex_key: vid_key.clone(),
            offset: 0,
            chunk: vid_bytes.clone(),
        });
        sess_user.send_reliable(&crate::net::protocol::ClientMsg::UploadMediaFinish {
            tex_key: vid_key.clone(),
        });
        sess_user.send_reliable(&crate::net::protocol::ClientMsg::ToolCommand(
            crate::net::protocol::SceneToolCommand::CreateBox {
                subspace: 0,
                pos: [0.0, 1.0, 0.0],
                scale: [2.0, 2.0, 0.2],
                rot: [0.0, 0.0, 0.0, 1.0],
                color: [1.0; 6],
                texture: Some(vid_key.clone()),
                is_tiling: false,
                density: 1.0,
                reflectivity: 0.0,
            },
        ));
        let t6 = Instant::now();
        let mut box_added = false;
        while t6.elapsed() < Duration::from_secs(3) && !box_added {
            for ev in sess_user.poll_events() {
                if let NetClientEvent::ServerMessage(ServerMsg::SceneDelta { added, .. }) = ev {
                    if !added.is_empty() {
                        box_added = true;
                    }
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(box_added);

        let (sv_out, _) = app.process_command(&format!("save {}", world_path.to_string_lossy()));
        assert!(sv_out[0].contains("saved"));
        sess_user.shutdown();
        sess_admin.shutdown();
        let _ = app.stop_server();

        let mut app_reloaded = HeadlessServerApp::new();
        let cnt = app_reloaded.load_world(&world_path.to_string_lossy()).unwrap();
        assert_eq!(cnt, 1);
        assert!(app_reloaded.subspace_envs_customized[2]);
        assert!((app_reloaded.subspace_envs[2].sun_time - 150.0).abs() < 0.5);
        assert!(
            !app_reloaded.media_files.is_empty(),
            "Uploaded video file on headless server must be preserved inside saved .ant"
        );

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}