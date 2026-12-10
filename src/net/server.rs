use crossbeam_channel::{unbounded, Receiver, Sender};
use glam::{Quat, Vec3};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use crate::app::{apply_entity_resize, paste_clipboard_entries, ClipboardEntry};
use crate::config::MAX_OBJECT_SPHERE_DIAMETER;
use crate::io::ProjectFile;
use crate::math::{
    box_fits_in_sphere, canonical_quat, quat_is_identity, snap_bounds_to_grid_3d,
    snap_entity_nearest_vertex_to_grid, snap_points_nearest_vertex_to_grid, snap_quat_orthogonal,
    snap_vec3,
};
use crate::net::auth_store::{ServerPlayerRecord, ServerPlayersDatabase};
use crate::net::HighResTimerGuard;
use crate::net::crypto::{
    canonical_net_tex_key, derive_server_password_verifier, verify_challenge_proof,
};
use crate::config::SubspaceEnv;
use crate::net::protocol::{
    compress_payload, decode_client_msg, encode_server_msg, AuthFailureReason, ClientMsg,
    NetAppearance, NetEntity, NetSubspaceEnv, PlayerRole, RemotePlayerInfo, RemotePlayerState,
    SceneToolCommand, ServerMsg, ServerPingInfo, WorldSnapshotData, CHANNEL_RELIABLE_ORDERED,
    CHANNEL_UNRELIABLE, MAX_NET_TEXTURE_BYTES, PROTOCOL_VERSION,
};
use crate::net::eos_service::EosHostOptions;
use crate::net::transport::{ServerTransportDiag, TransportEvent, TransportServer};
use crate::render::{
    is_audio_extension, is_video_extension, PlayerAppearance, MEDIA_CHUNK_BYTES,
    MEDIA_STREAM_THRESHOLD_BYTES,
};
use crate::scene::{DoorType, Entity, EntitySnapshot, Scene, TextureUtils, UndoAction, UndoStack};
use crate::tools::{
    box_fits_max_sphere, build_convex_polyhedron_from_points, convert_portal_to_same_subspace,
    create_4d_portal_pair_with_walls_oriented, create_box_oriented, create_polyhedron,
    create_polyhedron_hole, create_room_oriented, create_wall_oriented, cube_cut_fits_max_sphere,
    delete_entities_with_portals_ex, ensure_unlinked_portal_has_partner, finalize_strip_oriented,
    ground_hole_poly_fits_max_sphere, multi_cut_fits_max_sphere, perform_cube_cut_ex_oriented,
    perform_multi_cut_ex, perform_polygon_cut_ex, perform_slice_ex, polygon_cut_fits_max_sphere,
    polyhedron_data_fits_max_sphere, portal_by_2_points_fits_max_sphere,
    punch_layers_by_ground_holes, room_fits_max_sphere, set_portal_endpoint,
    set_portal_subspace_both, split_same_subspace_portal_to_interdimensional,
    strip_fits_max_sphere, swap_portal_sides, sync_portal_partner_geometry,
    toggle_portal_bidirectional, wall_fits_max_sphere, DoorManager,
};

#[derive(Clone)]
pub struct ServerHostConfig {
    pub bind_addr: SocketAddr,
    pub eos_options: Option<EosHostOptions>,
    pub server_name: String,
    pub password_plain: String,
    pub max_players: u16,
    pub world_archive_path: Option<String>,
    pub initial_players_db: ServerPlayersDatabase,
    pub owner_nickname: String,
    pub owner_verifier: [u8; 32],
    pub owner_appearance: PlayerAppearance,
    pub owner_pos: [f32; 3],
    pub owner_yaw: f32,
    pub owner_pitch: f32,
    pub owner_subspace: u8,
    pub sun_angle_time: f32,
    pub sun_angle_tilt: f32,
    pub sun_rotation_y: f32,
    pub sun_speed: f32,
    pub creative_mode: bool,
    pub fog_distance: f32,
    pub default_thickness: f32,
}

#[derive(Clone)]
pub struct OnlinePlayer {
    pub client_id: u64,
    pub nick_key: String,
    pub info: RemotePlayerInfo,
    pub state: RemotePlayerState,
    pub personal_creative: Option<bool>,
}

struct PendingAuthClient {
    auth_nonce: [u8; 32],
    is_local: bool,
    awaiting_player_fix: Option<(String, NetAppearance)>,
    auto_rotate_attempts: u8,
}

pub enum ServerControlCmd {
    LocalClientMessage(Vec<u8>),
    RegisterHostMediaFile { tex_key: String, path: PathBuf },
    RegisterHostMediaBytes { tex_key: String, raw_bytes: Vec<u8> },
    SetSubspaceEnvsWithMask([SubspaceEnv; 10], [bool; 10]),
    SetWorldArchivePath(Option<String>),
    SyncPlayersDb(Sender<ServerPlayersDatabase>),
    Shutdown,
}

struct ServerMediaUpload {
    tmp_path: PathBuf,
    final_path: PathBuf,
    file: File,
    total_bytes: u64,
    received_bytes: u64,
    is_video: bool,
}

struct ServerMediaDownload {
    tex_key: String,
    client_id: u64,
    file: Option<BufReader<File>>,
    mem_bytes: Option<Vec<u8>>,
    total_bytes: u64,
    sent_bytes: u64,
    acked_bytes: u64,
    is_video: bool,
    started_sent: bool,
}

pub struct ServerCore {
    pub server_name: String,
    pub server_password_verifier: [u8; 32],
    pub scene: Scene,
    pub textures: HashMap<String, Vec<u8>>,
    pub media_files: HashMap<String, PathBuf>,
    pending_texture_subscribers: HashMap<String, HashSet<u64>>,
    media_uploads: HashMap<(u64, String), ServerMediaUpload>,
    media_downloads: VecDeque<ServerMediaDownload>,
    pub server_media_elapsed_sec: f64,
    last_media_clock_broadcast: Instant,
    pub door_manager: DoorManager,
    pub sun_angle_time: f32,
    pub sun_angle_tilt: f32,
    pub sun_rotation_y: f32,
    pub sun_speed: f32,
    pub subspace_envs: [SubspaceEnv; 10],
    pub subspace_envs_customized: [bool; 10],
    pub creative_mode: bool,
    pub fog_distance: f32,
    pub default_thickness: f32,
    pub spawn_pos: [f32; 3],
    pub spawn_yaw: f32,
    pub spawn_pitch: f32,
    pub spawn_subspace: u8,
    pub players_db: ServerPlayersDatabase,
    pub world_archive_path: Option<String>,
    pub last_saved_players_db: ServerPlayersDatabase,
    pub shared_players_db: Arc<RwLock<ServerPlayersDatabase>>,
    pub owner_nick_key: String,
    pub online_players: HashMap<u64, OnlinePlayer>,
    pending_auth: HashMap<u64, PendingAuthClient>,
    pub locks: HashMap<String, u64>,
    player_undos: HashMap<u64, UndoStack>,
    last_undo_merge: HashMap<u64, (&'static str, Instant)>,
    live_edit_baselines: HashMap<u64, HashMap<String, EntitySnapshot>>,
    last_sun_broadcast: Instant,
    ping_info: Arc<RwLock<ServerPingInfo>>,
}

impl ServerCore {
    pub fn new(
        cfg: &ServerHostConfig,
        initial_entities: Vec<Entity>,
        initial_textures: HashMap<String, Vec<u8>>,
        ping_info: Arc<RwLock<ServerPingInfo>>,
        shared_players_db: Arc<RwLock<ServerPlayersDatabase>>,
    ) -> Self {
        let mut scene = Scene::new();
        scene.entities = initial_entities;
        scene.active_subspace = cfg.owner_subspace.min(9);
        scene.rebuild_spatial_grid();

        let last_saved_players_db = cfg.initial_players_db.clone();
        let mut players_db = cfg.initial_players_db.clone();

        let owner_nick_clean = normalize_nick(&cfg.owner_nickname);
        let owner_key = ServerPlayersDatabase::nick_key(&owner_nick_clean);
        for (k, rec) in &mut players_db.players {
            if k != &owner_key && rec.role == PlayerRole::Owner {
                rec.role = PlayerRole::Admin;
            }
        }
        let mut owner_rec = players_db
            .players
            .get(&owner_key)
            .cloned()
            .unwrap_or(ServerPlayerRecord {
                nickname: owner_nick_clean.clone(),
                password_verifier_hex: String::new(),
                role: PlayerRole::Owner,
                last_pos: cfg.owner_pos,
                last_yaw: cfg.owner_yaw,
                last_pitch: cfg.owner_pitch,
                last_subspace: cfg.owner_subspace.min(9),
            });
        owner_rec.nickname = owner_nick_clean;
        owner_rec.role = PlayerRole::Owner;
        owner_rec.set_verifier(&cfg.owner_verifier);
        players_db.players.insert(owner_key.clone(), owner_rec);

        if let Ok(mut g) = shared_players_db.write() {
            *g = players_db.clone();
        }

        let mut init_env = SubspaceEnv {
            sun_time: cfg.sun_angle_time,
            sun_tilt: cfg.sun_angle_tilt,
            sun_rotation: cfg.sun_rotation_y,
            sun_speed: cfg.sun_speed,
        };
        init_env.clamp_fields();

        let mut core = Self {
            server_name: cfg.server_name.clone(),
            server_password_verifier: derive_server_password_verifier(&cfg.password_plain),
            scene,
            textures: initial_textures,
            media_files: HashMap::new(),
            pending_texture_subscribers: HashMap::new(),
            media_uploads: HashMap::new(),
            media_downloads: VecDeque::new(),
            server_media_elapsed_sec: 0.0,
            last_media_clock_broadcast: Instant::now(),
            door_manager: DoorManager::new(),
            sun_angle_time: cfg.sun_angle_time,
            sun_angle_tilt: cfg.sun_angle_tilt,
            sun_rotation_y: cfg.sun_rotation_y,
            sun_speed: cfg.sun_speed,
            subspace_envs: [init_env; 10],
            subspace_envs_customized: [false; 10],
            creative_mode: cfg.creative_mode,
            fog_distance: cfg.fog_distance,
            default_thickness: cfg.default_thickness,
            spawn_pos: cfg.owner_pos,
            spawn_yaw: cfg.owner_yaw,
            spawn_pitch: cfg.owner_pitch,
            spawn_subspace: cfg.owner_subspace.min(9),
            players_db,
            world_archive_path: cfg.world_archive_path.clone(),
            last_saved_players_db,
            shared_players_db,
            owner_nick_key: owner_key,
            online_players: HashMap::new(),
            pending_auth: HashMap::new(),
            locks: HashMap::new(),
            player_undos: HashMap::new(),
            last_undo_merge: HashMap::new(),
            live_edit_baselines: HashMap::new(),
            last_sun_broadcast: Instant::now(),
            ping_info,
        };
        core.save_players_db();
        core
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_headless(
        server_name: String,
        password_plain: String,
        world_archive_path: Option<String>,
        initial_players_db: ServerPlayersDatabase,
        entities: Vec<Entity>,
        textures: HashMap<String, Vec<u8>>,
        sun_angle_time: f32,
        sun_angle_tilt: f32,
        sun_rotation_y: f32,
        sun_speed: f32,
        creative_mode: bool,
        fog_distance: f32,
        default_thickness: f32,
        ping_info: Arc<RwLock<ServerPingInfo>>,
    ) -> Self {
        let mut scene = Scene::new();
        scene.entities = entities;
        scene.active_subspace = 0;
        scene.rebuild_spatial_grid();

        let last_saved_players_db = initial_players_db.clone();
        let mut players_db = initial_players_db;
        for rec in players_db.players.values_mut() {
            if rec.role == PlayerRole::Owner {
                rec.role = PlayerRole::Admin;
            }
        }
        let shared_players_db = Arc::new(RwLock::new(players_db.clone()));
        let mut init_env = SubspaceEnv {
            sun_time: sun_angle_time,
            sun_tilt: sun_angle_tilt,
            sun_rotation: sun_rotation_y,
            sun_speed,
        };
        init_env.clamp_fields();

        Self {
            server_name,
            server_password_verifier: derive_server_password_verifier(&password_plain),
            scene,
            textures,
            media_files: HashMap::new(),
            pending_texture_subscribers: HashMap::new(),
            media_uploads: HashMap::new(),
            media_downloads: VecDeque::new(),
            server_media_elapsed_sec: 0.0,
            last_media_clock_broadcast: Instant::now(),
            door_manager: DoorManager::new(),
            sun_angle_time,
            sun_angle_tilt,
            sun_rotation_y,
            sun_speed,
            subspace_envs: [init_env; 10],
            subspace_envs_customized: [false; 10],
            creative_mode,
            fog_distance,
            default_thickness,
            spawn_pos: [0.0, 1.8, 5.0],
            spawn_yaw: -90.0,
            spawn_pitch: 0.0,
            spawn_subspace: 0,
            players_db,
            world_archive_path,
            last_saved_players_db,
            shared_players_db,
            owner_nick_key: String::new(),
            online_players: HashMap::new(),
            pending_auth: HashMap::new(),
            locks: HashMap::new(),
            player_undos: HashMap::new(),
            last_undo_merge: HashMap::new(),
            live_edit_baselines: HashMap::new(),
            last_sun_broadcast: Instant::now(),
            ping_info,
        }
    }

    pub fn update_ping_snapshot(&self) {
        if let Ok(mut g) = self.ping_info.write() {
            g.players_online = self.online_players.len() as u16;
            g.creative_mode = self.creative_mode;
        }
    }

    pub fn broadcast_online(
        &self,
        except_client_id: Option<u64>,
        channel_id: u8,
        bytes: Vec<u8>,
        transport: &mut TransportServer,
    ) {
        transport.send_to_clients(self.online_players.keys(), except_client_id, channel_id, bytes);
    }

    pub fn flush_online_positions_to_db(&mut self) {
        for p in self.online_players.values() {
            if let Some(rec) = self.players_db.players.get_mut(&p.nick_key) {
                rec.last_pos = p.state.eye_pos;
                rec.last_yaw = p.state.yaw;
                rec.last_pitch = p.state.pitch;
                rec.last_subspace = p.state.subspace.min(9);
            }
        }
        if let Ok(mut g) = self.shared_players_db.write() {
            *g = self.players_db.clone();
        }
    }

    fn rollback_live_edits_for(&mut self, client_id: u64, transport: &mut TransportServer) {
        let Some(base_map) = self.live_edit_baselines.remove(&client_id) else {
            return;
        };
        let mut modified = Vec::new();
        for (uid, snap) in base_map {
            if let Some(se) = self.scene.get_entity_by_uid_mut(&uid) {
                if se.to_snapshot() != snap {
                    se.update_from_snapshot(&snap);
                    modified.push(NetEntity::from_entity(se));
                }
            }
        }
        if !modified.is_empty() {
            self.scene.rebuild_spatial_grid();
            if let Ok(b) = encode_server_msg(&ServerMsg::SceneDelta {
                author_client_id: 0,
                added: Vec::new(),
                removed_uids: Vec::new(),
                modified,
                clear_selection_for_author: false,
                sound_hint: None,
            }) {
                self.broadcast_online(None, CHANNEL_RELIABLE_ORDERED, b, transport);
            }
        }
    }

    #[allow(dead_code)]
    fn rollback_all_live_edits(&mut self, transport: &mut TransportServer) {
        let cids: Vec<u64> = self.live_edit_baselines.keys().copied().collect();
        for cid in cids {
            self.rollback_live_edits_for(cid, transport);
        }
    }

    fn stop_door_animations_for(&mut self, uids: &[String]) {
        if self.door_manager.door_animations.is_empty() || uids.is_empty() {
            return;
        }
        let set: HashSet<&str> = uids.iter().map(|s| s.as_str()).collect();
        self.door_manager
            .door_animations
            .retain(|a| !set.contains(a.ent_uid.as_str()));
        for u in uids {
            if let Some(se) = self.scene.get_entity_by_uid_mut(u) {
                se.is_animating = false;
            }
        }
    }

    pub fn save_players_db(&mut self) {
        if let Ok(mut g) = self.shared_players_db.write() {
            *g = self.players_db.clone();
        }
        if let Some(ref archive_path) = self.world_archive_path {
            if self.players_db != self.last_saved_players_db {
                if ProjectFile::update_players_in_project(archive_path, &self.players_db).is_ok() {
                    self.last_saved_players_db = self.players_db.clone();
                }
            }
        }
    }

    #[inline]
    fn player_effective_creative(&self, p: &OnlinePlayer) -> bool {
        if p.info.role.is_admin() {
            p.personal_creative.unwrap_or(self.creative_mode)
        } else {
            self.creative_mode
        }
    }

    #[inline]
    fn player_can_edit(&self, client_id: u64) -> bool {
        self.online_players
            .get(&client_id)
            .map_or(false, |p| self.player_effective_creative(p))
    }

    pub fn register_pending_client(&mut self, client_id: u64, auth_nonce: [u8; 32], is_local: bool) {
        self.pending_auth.insert(
            client_id,
            PendingAuthClient {
                auth_nonce,
                is_local,
                awaiting_player_fix: None,
                auto_rotate_attempts: 0,
            },
        );
    }

    fn ensure_all_portals_paired_and_broadcast(&mut self, transport: &mut TransportServer) {
        let unlinked_uids: Vec<String> = self
            .scene
            .entities
            .iter()
            .filter(|e| {
                e.is_portal
                    && e.portal_target_uid
                        .as_deref()
                        .map_or(true, |tu| !self.scene.entities.iter().any(|x| x.is_portal && x.uid == tu))
            })
            .map(|e| e.uid.clone())
            .collect();
        if unlinked_uids.is_empty() {
            return;
        }
        let mut added = Vec::new();
        let mut modified = Vec::new();
        for p_uid in unlinked_uids {
            if let Some(se) = self.scene.get_entity_by_uid_mut(&p_uid) {
                if se.portal_target_uid.as_deref().map_or(false, |tu| tu == p_uid) {
                    se.portal_target_uid = None;
                }
            }
            if let Some((updated_src, partner)) = ensure_unlinked_portal_has_partner(&mut self.scene, &p_uid) {
                modified.push(NetEntity::from_entity(&updated_src));
                added.push(NetEntity::from_entity(&partner));
            }
        }
        if !added.is_empty() || !modified.is_empty() {
            self.scene.undo_stack.clear();
            if let Ok(b) = encode_server_msg(&ServerMsg::SceneDelta {
                author_client_id: 0,
                added,
                removed_uids: Vec::new(),
                modified,
                clear_selection_for_author: false,
                sound_hint: None,
            }) {
                self.broadcast_online(None, CHANNEL_RELIABLE_ORDERED, b, transport);
            }
        }
    }

    pub fn on_client_disconnected(&mut self, client_id: u64, transport: &mut TransportServer) {
        self.pending_auth.remove(&client_id);
        for subs in self.pending_texture_subscribers.values_mut() {
            subs.remove(&client_id);
        }
        self.pending_texture_subscribers.retain(|_, subs| !subs.is_empty());
        self.media_downloads.retain(|d| d.client_id != client_id);
        let stale_uploads: Vec<(u64, String)> = self
            .media_uploads
            .keys()
            .filter(|(cid, _)| *cid == client_id)
            .cloned()
            .collect();
        for k in stale_uploads {
            if let Some(up) = self.media_uploads.remove(&k) {
                drop(up.file);
                let _ = std::fs::remove_file(&up.tmp_path);
            }
        }
        self.rollback_live_edits_for(client_id, transport);
        self.ensure_all_portals_paired_and_broadcast(transport);
        if let Some(removed) = self.online_players.remove(&client_id) {
            if let Some(rec) = self.players_db.players.get_mut(&removed.nick_key) {
                rec.last_pos = removed.state.eye_pos;
                rec.last_yaw = removed.state.yaw;
                rec.last_pitch = removed.state.pitch;
                rec.last_subspace = removed.state.subspace.min(9);
            }
            self.save_players_db();

            let had_locks = self.locks.values().any(|&cid| cid == client_id);
            if had_locks {
                self.locks.retain(|_, &mut cid| cid != client_id);
                let locks_vec: Vec<(String, u64)> =
                    self.locks.iter().map(|(u, &c)| (u.clone(), c)).collect();
                if let Ok(bytes) = encode_server_msg(&ServerMsg::LocksUpdated { locks: locks_vec }) {
                    self.broadcast_online(None, CHANNEL_RELIABLE_ORDERED, bytes, transport);
                }
            }
            if let Ok(bytes) = encode_server_msg(&ServerMsg::PlayerLeft {
                client_id,
                reason: "Disconnected".to_string(),
            }) {
                self.broadcast_online(Some(client_id), CHANNEL_RELIABLE_ORDERED, bytes, transport);
            }
            self.update_ping_snapshot();
            transport.sync_eos_session_meta();
        }
    }

    pub fn step_simulation(&mut self, dt: f32, transport: &mut TransportServer) {
        self.pump_media_downloads(transport);
        self.server_media_elapsed_sec += dt.max(0.0) as f64;
        let mut any_sun_moving = false;
        for env in &mut self.subspace_envs {
            if env.sun_speed.abs() > 1e-5 {
                any_sun_moving = true;
            }
            env.sun_time = (env.sun_time + env.sun_speed * dt).rem_euclid(360.0);
        }
        self.sun_angle_time = self.subspace_envs[0].sun_time;
        self.sun_angle_tilt = self.subspace_envs[0].sun_tilt;
        self.sun_rotation_y = self.subspace_envs[0].sun_rotation;
        self.sun_speed = self.subspace_envs[0].sun_speed;

        if any_sun_moving
            && !self.online_players.is_empty()
            && self.last_sun_broadcast.elapsed() >= Duration::from_secs(3)
        {
            self.last_sun_broadcast = Instant::now();
            let envs: [NetSubspaceEnv; 10] = std::array::from_fn(|i| NetSubspaceEnv::from(self.subspace_envs[i]));
            if let Ok(b) = encode_server_msg(&ServerMsg::AllSubspaceSunsUpdated { envs }) {
                self.broadcast_online(None, CHANNEL_RELIABLE_ORDERED, b, transport);
            }
        }
        if !self.online_players.is_empty()
            && self.last_media_clock_broadcast.elapsed() >= Duration::from_secs(3)
        {
            self.last_media_clock_broadcast = Instant::now();
            if let Ok(b) = encode_server_msg(&ServerMsg::MediaClockSync {
                server_elapsed_sec: self.server_media_elapsed_sec,
            }) {
                self.broadcast_online(None, CHANNEL_RELIABLE_ORDERED, b, transport);
            }
        }
        if !self.door_manager.door_animations.is_empty() {
            let pre_uids: Vec<String> = self
                .door_manager
                .door_animations
                .iter()
                .map(|a| a.ent_uid.clone())
                .collect();
            if self.door_manager.update(&mut self.scene, dt) {
                let modified: Vec<NetEntity> = pre_uids
                    .iter()
                    .filter_map(|u| self.scene.get_entity_by_uid(u))
                    .map(NetEntity::from_entity)
                    .collect();
                if !modified.is_empty() {
                    if let Ok(bytes) = encode_server_msg(&ServerMsg::SceneDelta {
                        author_client_id: 0,
                        added: Vec::new(),
                        removed_uids: Vec::new(),
                        modified,
                        clear_selection_for_author: false,
                        sound_hint: None,
                    }) {
                        self.broadcast_online(None, CHANNEL_RELIABLE_ORDERED, bytes, transport);
                    }
                }
            }
        }
    }

    pub fn broadcast_player_states(&mut self, transport: &mut TransportServer) {
        if self.online_players.is_empty() {
            return;
        }
        let states: Vec<RemotePlayerState> =
            self.online_players.values().map(|p| p.state.clone()).collect();
        let pings: Vec<(u64, u16)> = self
            .online_players
            .keys()
            .map(|&cid| (cid, transport.rtt_ms(cid)))
            .collect();
        if let Ok(bytes) = encode_server_msg(&ServerMsg::PlayerStatesBatch { states, pings }) {
            self.broadcast_online(None, CHANNEL_UNRELIABLE, bytes, transport);
        }
    }

    pub fn handle_raw_client_message(
        &mut self,
        client_id: u64,
        bytes: &[u8],
        transport: &mut TransportServer,
    ) {
        let msg = match decode_client_msg(bytes) {
            Ok(m) => m,
            Err(e) => {
                eprintln!(
                    "[NET SERVER] Failed to decode ClientMsg from client #{} ({} bytes): {}",
                    client_id,
                    bytes.len(),
                    e
                );
                if let Some(pend) = self.pending_auth.remove(&client_id) {
                    self.send_auth_reject(
                        client_id,
                        AuthFailureReason::ProtocolMismatch {
                            server_version: PROTOCOL_VERSION,
                        },
                        pend.auth_nonce,
                        false,
                        transport,
                    );
                    transport.disconnect_client(client_id);
                }
                return;
            }
        };

        if let Some(pending) = self
            .pending_auth
            .get(&client_id)
            .map(|p| (p.auth_nonce, p.is_local, p.awaiting_player_fix.clone()))
        {
            let (nonce, is_local, awaiting_fix) = pending;
            match msg {
                ClientMsg::AuthLogin {
                    protocol_version,
                    server_password_proof,
                    nickname,
                    player_password_proof,
                    initial_verifier,
                    appearance,
                } => {
                    if protocol_version != PROTOCOL_VERSION {
                        self.send_auth_reject(
                            client_id,
                            AuthFailureReason::ProtocolMismatch {
                                server_version: PROTOCOL_VERSION,
                            },
                            nonce,
                            false,
                            transport,
                        );
                        transport.disconnect_client(client_id);
                        self.pending_auth.remove(&client_id);
                        return;
                    }
                    if !is_local
                        && !verify_challenge_proof(
                            &self.server_password_verifier,
                            &nonce,
                            &server_password_proof,
                        )
                    {
                        transport.record_auth_failure(client_id);
                        self.send_auth_reject(
                            client_id,
                            AuthFailureReason::BadServerPassword,
                            nonce,
                            false,
                            transport,
                        );
                        transport.disconnect_client(client_id);
                        self.pending_auth.remove(&client_id);
                        return;
                    }

                    self.process_player_login(
                        client_id,
                        nonce,
                        is_local,
                        &nickname,
                        &player_password_proof,
                        &initial_verifier,
                        appearance,
                        transport,
                    );
                }
                ClientMsg::AutoRotatePlayerPassword {
                    old_password_proof,
                    new_verifier,
                } => {
                    if let Some((nick_key, appearance)) = awaiting_fix {
                        self.process_password_rotation(
                            client_id,
                            nonce,
                            is_local,
                            &nick_key,
                            &old_password_proof,
                            &new_verifier,
                            appearance,
                            true,
                            transport,
                        );
                    }
                }
                ClientMsg::ManualRotatePlayerPassword {
                    old_password_proof,
                    new_verifier,
                    new_nickname,
                } => {
                    if let Some((old_nick_key, appearance)) = awaiting_fix {
                        if let Some(new_nick) = new_nickname {
                            self.process_player_login(
                                client_id,
                                nonce,
                                is_local,
                                &new_nick,
                                &old_password_proof,
                                &new_verifier,
                                appearance,
                                transport,
                            );
                        } else {
                            self.process_password_rotation(
                                client_id,
                                nonce,
                                is_local,
                                &old_nick_key,
                                &old_password_proof,
                                &new_verifier,
                                appearance,
                                false,
                                transport,
                            );
                        }
                    }
                }
                _ => {}
            }
            return;
        }

        if !self.online_players.contains_key(&client_id) {
            return;
        }

        match msg {
            ClientMsg::UpdatePlayerState(mut st) => {
                if !st.eye_pos.iter().all(|v| v.is_finite())
                    || !st.feet_y.is_finite()
                    || !st.yaw.is_finite()
                    || !st.pitch.is_finite()
                    || !st.player_height.is_finite()
                    || !st.crouch_t.is_finite()
                {
                    return;
                }
                let eff_creative = self
                    .online_players
                    .get(&client_id)
                    .map_or(self.creative_mode, |p| self.player_effective_creative(p));
                st.client_id = client_id;
                st.subspace = st.subspace.min(9);
                st.player_height = st.player_height.clamp(0.5, 3.0);
                st.crouch_t = st.crouch_t.clamp(0.0, 1.0);
                st.is_creative = eff_creative;
                if let Some(p) = self.online_players.get_mut(&client_id) {
                    if st.teleport_epoch > p.state.teleport_epoch
                        || (st.teleport_epoch == p.state.teleport_epoch
                            && st.timestamp_ms >= p.state.timestamp_ms)
                    {
                        p.state = st;
                    }
                }
            }
            ClientMsg::UpdateAppearance { mut appearance } => {
                if !sanitize_net_appearance(&mut appearance) {
                    return;
                }
                if let Some(p) = self.online_players.get_mut(&client_id) {
                    p.info.appearance = appearance.clone();
                }
                if let Ok(b) = encode_server_msg(&ServerMsg::PlayerAppearanceChanged {
                    client_id,
                    appearance,
                }) {
                    self.broadcast_online(Some(client_id), CHANNEL_RELIABLE_ORDERED, b, transport);
                }
            }
            ClientMsg::SetEntityLocks {
                uids,
                replace_all,
                alt_anchor_uid,
            } => {
                if !self.player_can_edit(client_id) {
                    return;
                }
                self.handle_set_entity_locks(
                    client_id,
                    uids,
                    replace_all,
                    alt_anchor_uid,
                    transport,
                );
            }
            ClientMsg::ToolCommand(cmd) => {
                if !self.player_can_edit(client_id) {
                    self.send_reject_msg(client_id, "NET_ERR_ADVENTURE_READONLY", transport);
                    return;
                }
                self.handle_tool_command(client_id, cmd, transport);
            }
            ClientMsg::TriggerDoor {
                ent_uid,
                door_smoothness,
            } => {
                let smooth = if door_smoothness.is_finite() {
                    door_smoothness.clamp(0.0, 1.0)
                } else {
                    0.5
                };
                self.handle_trigger_door(client_id, &ent_uid, smooth, transport);
            }
            ClientMsg::RequestUndo => {
                if !self.player_can_edit(client_id) {
                    return;
                }
                self.handle_player_undo(client_id, transport);
            }
            ClientMsg::RequestRedo => {
                if !self.player_can_edit(client_id) {
                    return;
                }
                self.handle_player_redo(client_id, transport);
            }
            ClientMsg::UploadTexture { tex_key, raw_bytes } => {
                if !self.player_can_edit(client_id) {
                    return;
                }
                if raw_bytes.is_empty() || raw_bytes.len() > MAX_NET_TEXTURE_BYTES {
                    self.send_reject_msg(client_id, "ERR_TEX_LOAD", transport);
                    return;
                }
                let expected_key = canonical_net_tex_key(&raw_bytes, &tex_key);
                self.textures.insert(expected_key.clone(), raw_bytes.clone());
                if raw_bytes.len() <= MEDIA_STREAM_THRESHOLD_BYTES
                    && !is_video_extension(&expected_key)
                    && !is_audio_extension(&expected_key)
                {
                    self.pending_texture_subscribers.remove(&expected_key);
                    if let Ok(b) = encode_server_msg(&ServerMsg::TextureAvailable {
                        tex_key: expected_key,
                        raw_bytes,
                    }) {
                        self.broadcast_online(Some(client_id), CHANNEL_RELIABLE_ORDERED, b, transport);
                    }
                } else {
                    self.notify_media_ready(&expected_key, Some(client_id), transport);
                }
            }
            ClientMsg::UploadMediaStart {
                tex_key,
                total_bytes,
                is_video,
            } => {
                if !self.player_can_edit(client_id) || !tex_key.starts_with("net_tex://") {
                    return;
                }
                let already_cached_ok = self
                    .textures
                    .get(&tex_key)
                    .map_or(false, |b| b.len() as u64 == total_bytes)
                    || self.media_files.get(&tex_key).map_or(false, |p| {
                        std::fs::metadata(p).map_or(false, |m| m.is_file() && m.len() == total_bytes)
                    });
                if already_cached_ok {
                    if let Ok(b) = encode_server_msg(&ServerMsg::MediaChunkAck {
                        tex_key: tex_key.clone(),
                        received_bytes: total_bytes,
                    }) {
                        transport.send_message(client_id, CHANNEL_RELIABLE_ORDERED, b);
                    }
                    self.notify_media_ready(&tex_key, Some(client_id), transport);
                    return;
                }
                let dir = std::env::temp_dir().join("anterio_srv_media");
                let _ = std::fs::create_dir_all(&dir);
                let safe_name: String = tex_key
                    .trim_start_matches("net_tex://")
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '_')
                    .collect();
                let final_path = dir.join(&safe_name);
                let tmp_path = dir.join(format!("{}_{}_{}.tmp", safe_name, client_id, std::process::id()));
                if let Ok(file) = File::create(&tmp_path) {
                    self.media_uploads.insert(
                        (client_id, tex_key.clone()),
                        ServerMediaUpload {
                            tmp_path,
                            final_path,
                            file,
                            total_bytes,
                            received_bytes: 0,
                            is_video,
                        },
                    );
                    if let Ok(b) = encode_server_msg(&ServerMsg::MediaChunkAck {
                        tex_key,
                        received_bytes: 0,
                    }) {
                        transport.send_message(client_id, CHANNEL_RELIABLE_ORDERED, b);
                    }
                }
            }
            ClientMsg::UploadMediaChunk {
                tex_key,
                offset,
                chunk,
            } => {
                let ack_bytes = if let Some(up) = self.media_uploads.get_mut(&(client_id, tex_key.clone())) {
                    if offset == up.received_bytes && !chunk.is_empty() && chunk.len() <= 512 * 1024 {
                        if up.file.write_all(&chunk).is_ok() {
                            up.received_bytes += chunk.len() as u64;
                        }
                    }
                    Some(up.received_bytes)
                } else {
                    None
                };
                if let Some(rb) = ack_bytes {
                    if let Ok(b) = encode_server_msg(&ServerMsg::MediaChunkAck {
                        tex_key,
                        received_bytes: rb,
                    }) {
                        transport.send_message(client_id, CHANNEL_RELIABLE_ORDERED, b);
                    }
                }
            }
            ClientMsg::UploadMediaFinish { tex_key } => {
                if let Some(mut up) = self.media_uploads.remove(&(client_id, tex_key.clone())) {
                    let _ = up.file.flush();
                    drop(up.file);
                    if up.received_bytes == up.total_bytes && up.total_bytes > 0 {
                        let _ = std::fs::rename(&up.tmp_path, &up.final_path);
                        if !up.is_video
                            && !is_audio_extension(&tex_key)
                            && up.total_bytes <= 2 * 1024 * 1024
                        {
                            if let Ok(bytes) = std::fs::read(&up.final_path) {
                                self.textures.insert(tex_key.clone(), bytes);
                            }
                        }
                        self.media_files.insert(tex_key.clone(), up.final_path);
                        if let Ok(b) = encode_server_msg(&ServerMsg::MediaChunkAck {
                            tex_key: tex_key.clone(),
                            received_bytes: up.received_bytes,
                        }) {
                            transport.send_message(client_id, CHANNEL_RELIABLE_ORDERED, b);
                        }
                        self.notify_media_ready(&tex_key, Some(client_id), transport);
                    } else {
                        let _ = std::fs::remove_file(&up.tmp_path);
                    }
                }
            }
            ClientMsg::MediaChunkAck {
                tex_key,
                received_bytes,
            } => {
                for dl in &mut self.media_downloads {
                    if dl.client_id == client_id && dl.tex_key == tex_key {
                        dl.acked_bytes = dl.acked_bytes.max(received_bytes);
                    }
                }
            }
            ClientMsg::RequestTexture { tex_key } => {
                self.enqueue_media_download_for_client(client_id, &tex_key, transport);
            }
            ClientMsg::SetSelfGameMode { creative_mode } => {
                let Some(role) = self.online_players.get(&client_id).map(|p| p.info.role) else {
                    return;
                };
                if !role.is_admin() {
                    self.send_reject_msg(client_id, "NET_ERR_ADMIN_ONLY", transport);
                    return;
                }
                if let Some(p) = self.online_players.get_mut(&client_id) {
                    p.personal_creative = Some(creative_mode);
                    p.state.is_creative = creative_mode;
                }
                if !creative_mode {
                    self.rollback_live_edits_for(client_id, transport);
                    self.ensure_all_portals_paired_and_broadcast(transport);
                    let had_locks = self.locks.values().any(|&owner| owner == client_id);
                    if had_locks {
                        self.locks.retain(|_, &mut owner| owner != client_id);
                        let locks_vec: Vec<(String, u64)> =
                            self.locks.iter().map(|(u, &c)| (u.clone(), c)).collect();
                        if let Ok(b) = encode_server_msg(&ServerMsg::LocksUpdated { locks: locks_vec }) {
                            self.broadcast_online(None, CHANNEL_RELIABLE_ORDERED, b, transport);
                        }
                    }
                }
                if let Ok(b) =
                    encode_server_msg(&ServerMsg::PersonalGameModeChanged { creative_mode })
                {
                    transport.send_message(client_id, CHANNEL_RELIABLE_ORDERED, b);
                }
            }
            ClientMsg::AdminSetGameMode { creative_mode } => {
                let (role, nick) = {
                    let p = &self.online_players[&client_id];
                    (p.info.role, p.info.nickname.clone())
                };
                if !role.is_admin() {
                    self.send_reject_msg(client_id, "NET_ERR_ADMIN_ONLY", transport);
                    return;
                }
                self.set_world_game_mode_by(creative_mode, &nick, transport);
            }
            ClientMsg::AdminSetSun {
                sun_angle_time,
                sun_angle_tilt,
                sun_rotation_y,
                sun_speed,
            } => {
                if !self.online_players[&client_id].info.role.is_admin() {
                    self.send_reject_msg(client_id, "NET_ERR_ADMIN_ONLY", transport);
                    return;
                }
                if !sun_angle_time.is_finite()
                    || !sun_angle_tilt.is_finite()
                    || !sun_rotation_y.is_finite()
                    || !sun_speed.is_finite()
                {
                    return;
                }
                let mut env = SubspaceEnv {
                    sun_time: sun_angle_time,
                    sun_tilt: sun_angle_tilt,
                    sun_rotation: sun_rotation_y,
                    sun_speed,
                };
                env.clamp_fields();
                self.sun_angle_time = env.sun_time;
                self.sun_angle_tilt = env.sun_tilt;
                self.sun_rotation_y = env.sun_rotation;
                self.sun_speed = env.sun_speed;
                self.subspace_envs[0] = env;
                for s in 1..10 {
                    if !self.subspace_envs_customized[s] {
                        self.subspace_envs[s] = env;
                    }
                }
                let envs: [NetSubspaceEnv; 10] =
                    std::array::from_fn(|i| NetSubspaceEnv::from(self.subspace_envs[i]));
                if let Ok(b) = encode_server_msg(&ServerMsg::AllSubspaceSunsUpdated { envs }) {
                    self.broadcast_online(None, CHANNEL_RELIABLE_ORDERED, b, transport);
                }
            }
            ClientMsg::AdminSetSubspaceSun {
                subspace,
                sun_angle_time,
                sun_angle_tilt,
                sun_rotation_y,
                sun_speed,
            } => {
                if !self.online_players[&client_id].info.role.is_admin() {
                    self.send_reject_msg(client_id, "NET_ERR_ADMIN_ONLY", transport);
                    return;
                }
                if !sun_angle_time.is_finite()
                    || !sun_angle_tilt.is_finite()
                    || !sun_rotation_y.is_finite()
                    || !sun_speed.is_finite()
                {
                    return;
                }
                let sub = subspace.min(9);
                let mut env = SubspaceEnv {
                    sun_time: sun_angle_time,
                    sun_tilt: sun_angle_tilt,
                    sun_rotation: sun_rotation_y,
                    sun_speed,
                };
                env.clamp_fields();
                self.subspace_envs[sub as usize] = env;
                if sub == 0 {
                    self.sun_angle_time = env.sun_time;
                    self.sun_angle_tilt = env.sun_tilt;
                    self.sun_rotation_y = env.sun_rotation;
                    self.sun_speed = env.sun_speed;
                    for s in 1..10 {
                        if !self.subspace_envs_customized[s] {
                            self.subspace_envs[s] = env;
                        }
                    }
                    let envs: [NetSubspaceEnv; 10] =
                        std::array::from_fn(|i| NetSubspaceEnv::from(self.subspace_envs[i]));
                    if let Ok(b) = encode_server_msg(&ServerMsg::AllSubspaceSunsUpdated { envs }) {
                        self.broadcast_online(None, CHANNEL_RELIABLE_ORDERED, b, transport);
                    }
                } else {
                    self.subspace_envs_customized[sub as usize] = true;
                    let mask = self.subspace_customized_mask_u16();
                    if let Ok(b) = encode_server_msg(&ServerMsg::SubspaceCustomizedMask { mask }) {
                        self.broadcast_online(None, CHANNEL_RELIABLE_ORDERED, b, transport);
                    }
                    if let Ok(b) = encode_server_msg(&ServerMsg::SubspaceSunUpdated {
                        subspace: sub,
                        sun_angle_time: env.sun_time,
                        sun_angle_tilt: env.sun_tilt,
                        sun_rotation_y: env.sun_rotation,
                        sun_speed: env.sun_speed,
                    }) {
                        self.broadcast_online(None, CHANNEL_RELIABLE_ORDERED, b, transport);
                    }
                }
            }
            ClientMsg::AdminSetPlayerRole {
                target_client_id,
                make_admin,
            } => {
                if !self.online_players[&client_id].info.role.is_admin() {
                    self.send_reject_msg(client_id, "NET_ERR_ADMIN_ONLY", transport);
                    return;
                }
                let Some(target_role_cur) = self
                    .online_players
                    .get(&target_client_id)
                    .map(|p| p.info.role)
                else {
                    return;
                };
                if target_role_cur == PlayerRole::Owner {
                    self.send_reject_msg(client_id, "NET_ERR_CANT_DEMOTE_OWNER", transport);
                    return;
                }
                let new_role = if make_admin {
                    PlayerRole::Admin
                } else {
                    PlayerRole::Player
                };
                let mut sync_personal_to_world = false;
                if let Some(tp) = self.online_players.get_mut(&target_client_id) {
                    tp.info.role = new_role;
                    if !make_admin {
                        let prev_eff = tp.personal_creative.unwrap_or(self.creative_mode);
                        tp.personal_creative = None;
                        tp.state.is_creative = self.creative_mode;
                        if prev_eff != self.creative_mode {
                            sync_personal_to_world = true;
                        }
                    }
                    if let Some(rec) = self.players_db.players.get_mut(&tp.nick_key) {
                        rec.role = new_role;
                    }
                }
                self.save_players_db();
                if let Ok(b) = encode_server_msg(&ServerMsg::PlayerRoleChanged {
                    client_id: target_client_id,
                    new_role,
                }) {
                    self.broadcast_online(None, CHANNEL_RELIABLE_ORDERED, b, transport);
                }
                if sync_personal_to_world {
                    if !self.creative_mode {
                        self.rollback_live_edits_for(target_client_id, transport);
                        let had_locks = self.locks.values().any(|&owner| owner == target_client_id);
                        if had_locks {
                            self.locks.retain(|_, &mut owner| owner != target_client_id);
                            let locks_vec: Vec<(String, u64)> =
                                self.locks.iter().map(|(u, &c)| (u.clone(), c)).collect();
                            if let Ok(b) =
                                encode_server_msg(&ServerMsg::LocksUpdated { locks: locks_vec })
                            {
                                self.broadcast_online(
                                    None,
                                    CHANNEL_RELIABLE_ORDERED,
                                    b,
                                    transport,
                                );
                            }
                        }
                    }
                    if let Ok(b) = encode_server_msg(&ServerMsg::PersonalGameModeChanged {
                        creative_mode: self.creative_mode,
                    }) {
                        transport.send_message(target_client_id, CHANNEL_RELIABLE_ORDERED, b);
                    }
                }
            }
            ClientMsg::AdminKickPlayer {
                target_client_id,
                reason,
            } => {
                if !self.online_players[&client_id].info.role.is_admin() {
                    self.send_reject_msg(client_id, "NET_ERR_ADMIN_ONLY", transport);
                    return;
                }
                if target_client_id == client_id {
                    return;
                }
                if let Some(tp) = self.online_players.get(&target_client_id) {
                    if tp.info.role == PlayerRole::Owner {
                        self.send_reject_msg(client_id, "NET_ERR_CANT_DEMOTE_OWNER", transport);
                        return;
                    }
                } else {
                    return;
                }
                if let Ok(b) = encode_server_msg(&ServerMsg::Kicked { reason }) {
                    transport.send_message(target_client_id, CHANNEL_RELIABLE_ORDERED, b);
                    transport.flush();
                }
                transport.disconnect_client(target_client_id);
                self.on_client_disconnected(target_client_id, transport);
            }
            ClientMsg::ChatMessage { text } => {
                let clean: String = text
                    .trim()
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(240)
                    .collect();
                if !clean.is_empty() {
                    let sender = self.online_players[&client_id].info.nickname.clone();
                    if let Ok(b) = encode_server_msg(&ServerMsg::ChatBroadcast {
                        sender,
                        text: clean,
                    }) {
                        self.broadcast_online(None, CHANNEL_RELIABLE_ORDERED, b, transport);
                    }
                }
            }
            ClientMsg::RequestWorldResync => {
                if let Some(p) = self.online_players.get(&client_id).cloned() {
                    let snap = self.build_world_snapshot(
                        p.state.eye_pos,
                        p.state.yaw,
                        p.state.pitch,
                        p.state.subspace,
                    );
                    if let Ok(compressed_world) = compress_payload(&snap) {
                        if let Ok(b) = encode_server_msg(&ServerMsg::AuthAccepted {
                            your_client_id: client_id,
                            your_role: p.info.role,
                            compressed_world,
                            server_name: self.server_name.clone(),
                        }) {
                            transport.send_message(client_id, CHANNEL_RELIABLE_ORDERED, b);
                        }
                    }
                    let envs: [NetSubspaceEnv; 10] =
                        std::array::from_fn(|i| NetSubspaceEnv::from(self.subspace_envs[i]));
                    if let Ok(b) = encode_server_msg(&ServerMsg::AllSubspaceSunsUpdated { envs }) {
                        transport.send_message(client_id, CHANNEL_RELIABLE_ORDERED, b);
                    }
                    let mask = self.subspace_customized_mask_u16();
                    if let Ok(b) = encode_server_msg(&ServerMsg::SubspaceCustomizedMask { mask }) {
                        transport.send_message(client_id, CHANNEL_RELIABLE_ORDERED, b);
                    }
                    if let Ok(b) = encode_server_msg(&ServerMsg::MediaClockSync {
                        server_elapsed_sec: self.server_media_elapsed_sec,
                    }) {
                        transport.send_message(client_id, CHANNEL_RELIABLE_ORDERED, b);
                    }
                    if let Some(pc) = p.personal_creative {
                        if let Ok(b) = encode_server_msg(&ServerMsg::PersonalGameModeChanged {
                            creative_mode: pc,
                        }) {
                            transport.send_message(client_id, CHANNEL_RELIABLE_ORDERED, b);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn process_player_login(
        &mut self,
        client_id: u64,
        nonce: [u8; 32],
        is_local: bool,
        raw_nickname: &str,
        player_password_proof: &[u8; 32],
        initial_verifier: &[u8; 32],
        mut appearance: NetAppearance,
        transport: &mut TransportServer,
    ) {
        if !sanitize_net_appearance(&mut appearance) {
            appearance = NetAppearance::from(&PlayerAppearance::default());
        }
        let nickname = normalize_nick(raw_nickname);
        if nickname.is_empty() {
            if let Some(pend) = self.pending_auth.get_mut(&client_id) {
                pend.awaiting_player_fix = Some((String::new(), appearance));
            }
            self.send_auth_reject(
                client_id,
                AuthFailureReason::InvalidNickname,
                nonce,
                false,
                transport,
            );
            return;
        }
        let nick_key = ServerPlayersDatabase::nick_key(&nickname);

        if self
            .online_players
            .values()
            .any(|p| p.nick_key == nick_key && p.client_id != client_id)
        {
            if let Some(pend) = self.pending_auth.get_mut(&client_id) {
                pend.awaiting_player_fix = Some((nick_key, appearance));
            }
            self.send_auth_reject(
                client_id,
                AuthFailureReason::NicknameAlreadyOnline,
                nonce,
                false,
                transport,
            );
            return;
        }

        if let Some(mut rec) = self.players_db.players.get(&nick_key).cloned() {
            if let Some(stored_ver) = rec.verifier_bytes() {
                if !is_local && !verify_challenge_proof(&stored_ver, &nonce, player_password_proof) {
                    if let Some(pend) = self.pending_auth.get_mut(&client_id) {
                        pend.awaiting_player_fix = Some((nick_key, appearance));
                    }
                    self.send_auth_reject(
                        client_id,
                        AuthFailureReason::WrongPlayerPassword,
                        nonce,
                        true,
                        transport,
                    );
                    return;
                }
            } else {
                // Игрок был заранее внесён (например, назначен админом через консоль serverhost)
                // до первого входа: фиксируем его пароль при первом подключении.
                rec.nickname = nickname.clone();
                rec.set_verifier(initial_verifier);
                self.players_db.players.insert(nick_key.clone(), rec.clone());
                self.save_players_db();
            }
            let role = if !self.owner_nick_key.is_empty() && nick_key == self.owner_nick_key {
                PlayerRole::Owner
            } else if rec.role == PlayerRole::Owner {
                PlayerRole::Admin
            } else {
                rec.role
            };
            let spawn_pos = if is_local { self.spawn_pos } else { rec.last_pos };
            let spawn_yaw = if is_local { self.spawn_yaw } else { rec.last_yaw };
            let spawn_pitch = if is_local { self.spawn_pitch } else { rec.last_pitch };
            let spawn_sub = if is_local {
                self.spawn_subspace
            } else {
                rec.last_subspace.min(9)
            };
            self.accept_client_login(
                client_id,
                nick_key,
                rec.nickname,
                role,
                appearance,
                spawn_pos,
                spawn_yaw,
                spawn_pitch,
                spawn_sub,
                transport,
            );
        } else {
            let role = if is_local || nick_key == self.owner_nick_key {
                PlayerRole::Owner
            } else {
                PlayerRole::Player
            };
            let mut rec = ServerPlayerRecord {
                nickname: nickname.clone(),
                password_verifier_hex: String::new(),
                role,
                last_pos: self.spawn_pos,
                last_yaw: self.spawn_yaw,
                last_pitch: self.spawn_pitch,
                last_subspace: self.spawn_subspace,
            };
            rec.set_verifier(initial_verifier);
            self.players_db.players.insert(nick_key.clone(), rec);
            self.save_players_db();
            self.accept_client_login(
                client_id,
                nick_key,
                nickname,
                role,
                appearance,
                self.spawn_pos,
                self.spawn_yaw,
                self.spawn_pitch,
                self.spawn_subspace,
                transport,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn process_password_rotation(
        &mut self,
        client_id: u64,
        nonce: [u8; 32],
        is_local: bool,
        nick_key: &str,
        old_password_proof: &[u8; 32],
        new_verifier: &[u8; 32],
        appearance: NetAppearance,
        is_auto: bool,
        transport: &mut TransportServer,
    ) {
        let allow_more_auto = if is_auto {
            if let Some(pend) = self.pending_auth.get_mut(&client_id) {
                pend.auto_rotate_attempts = pend.auto_rotate_attempts.saturating_add(1);
                pend.auto_rotate_attempts < 16
            } else {
                false
            }
        } else {
            false
        };
        let Some(rec) = self.players_db.players.get_mut(nick_key) else {
            self.send_auth_reject(
                client_id,
                AuthFailureReason::OldPasswordDidNotMatch,
                nonce,
                false,
                transport,
            );
            return;
        };
        let stored = rec.verifier_bytes().unwrap_or([0u8; 32]);
        if !is_local && is_auto && !verify_challenge_proof(&stored, &nonce, old_password_proof) {
            self.send_auth_reject(
                client_id,
                AuthFailureReason::WrongPlayerPassword,
                nonce,
                allow_more_auto,
                transport,
            );
            return;
        }
        if !is_local && !verify_challenge_proof(&stored, &nonce, old_password_proof) {
            transport.record_auth_failure(client_id);
            self.send_auth_reject(
                client_id,
                if is_auto {
                    AuthFailureReason::WrongPlayerPassword
                } else {
                    AuthFailureReason::OldPasswordDidNotMatch
                },
                nonce,
                false,
                transport,
            );
            return;
        }
        rec.set_verifier(new_verifier);
        let role = if nick_key == self.owner_nick_key {
            PlayerRole::Owner
        } else {
            rec.role
        };
        let nick_disp = rec.nickname.clone();
        let sp = rec.last_pos;
        let sy = rec.last_yaw;
        let spt = rec.last_pitch;
        let ssub = rec.last_subspace.min(9);
        self.save_players_db();
        self.accept_client_login(
            client_id,
            nick_key.to_string(),
            nick_disp,
            role,
            appearance,
            sp,
            sy,
            spt,
            ssub,
            transport,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn accept_client_login(
        &mut self,
        client_id: u64,
        nick_key: String,
        nickname: String,
        role: PlayerRole,
        appearance: NetAppearance,
        spawn_pos: [f32; 3],
        spawn_yaw: f32,
        spawn_pitch: f32,
        spawn_sub: u8,
        transport: &mut TransportServer,
    ) {
        self.pending_auth.remove(&client_id);
        transport.clear_auth_failures(client_id);
        let (spawn_pos, spawn_yaw, spawn_pitch, spawn_sub) = if client_id == 1 && !self.owner_nick_key.is_empty() {
            (spawn_pos, spawn_yaw, spawn_pitch, spawn_sub.min(9))
        } else {
            self.find_safe_spawn(spawn_pos, spawn_yaw, spawn_pitch, spawn_sub.min(9))
        };

        let info = RemotePlayerInfo {
            client_id,
            nickname,
            role,
            appearance,
            ping_ms: transport.rtt_ms(client_id),
        };
        let state = RemotePlayerState {
            client_id,
            eye_pos: spawn_pos,
            feet_y: spawn_pos[1] - 1.8,
            yaw: spawn_yaw,
            pitch: spawn_pitch,
            player_height: 1.8,
            subspace: spawn_sub.min(9),
            is_creative: self.creative_mode,
            is_grounded: true,
            is_swimming: false,
            crouch_t: 0.0,
            lantern_active: false,
            teleport_epoch: 1,
            timestamp_ms: 0,
        };

        self.online_players.insert(
            client_id,
            OnlinePlayer {
                client_id,
                nick_key,
                info: info.clone(),
                state: state.clone(),
                personal_creative: None,
            },
        );
        self.player_undos
            .entry(client_id)
            .or_insert_with(|| UndoStack::new(100));
        self.update_ping_snapshot();
        transport.sync_eos_session_meta();

        let snap = self.build_world_snapshot(spawn_pos, spawn_yaw, spawn_pitch, spawn_sub);
        if let Ok(compressed_world) = compress_payload(&snap) {
            if client_id != 1 {
                eprintln!(
                    "[NET SERVER] AuthAccepted -> client #{} '{}' (world={} bytes, ents={})",
                    client_id,
                    info.nickname,
                    compressed_world.len(),
                    snap.entities.len()
                );
            }
            if let Ok(b) = encode_server_msg(&ServerMsg::AuthAccepted {
                your_client_id: client_id,
                your_role: role,
                compressed_world,
                server_name: self.server_name.clone(),
            }) {
                transport.send_message(client_id, CHANNEL_RELIABLE_ORDERED, b);
            }
        }

        let envs: [NetSubspaceEnv; 10] =
            std::array::from_fn(|i| NetSubspaceEnv::from(self.subspace_envs[i]));
        if let Ok(b) = encode_server_msg(&ServerMsg::AllSubspaceSunsUpdated { envs }) {
            transport.send_message(client_id, CHANNEL_RELIABLE_ORDERED, b);
        }
        let mask = self.subspace_customized_mask_u16();
        if let Ok(b) = encode_server_msg(&ServerMsg::SubspaceCustomizedMask { mask }) {
            transport.send_message(client_id, CHANNEL_RELIABLE_ORDERED, b);
        }

        if let Ok(b) = encode_server_msg(&ServerMsg::MediaClockSync {
            server_elapsed_sec: self.server_media_elapsed_sec,
        }) {
            transport.send_message(client_id, CHANNEL_RELIABLE_ORDERED, b);
        }

        if let Ok(b) = encode_server_msg(&ServerMsg::PlayerJoined(info, state)) {
            self.broadcast_online(Some(client_id), CHANNEL_RELIABLE_ORDERED, b, transport);
        }
    }

    fn build_world_snapshot(
        &self,
        spawn_pos: [f32; 3],
        spawn_yaw: f32,
        spawn_pitch: f32,
        spawn_subspace: u8,
    ) -> WorldSnapshotData {
        let mut needed_tex_keys: HashSet<String> = HashSet::new();
        let entities: Vec<NetEntity> = self
            .scene
            .entities
            .iter()
            .map(|e| {
                for t in e.faces_textures.iter().flatten() {
                    needed_tex_keys.insert(t.clone());
                }
                if let Some(ref poly) = e.poly {
                    for f in &poly.faces {
                        if let Some(ref t) = f.texture {
                            needed_tex_keys.insert(t.clone());
                        }
                    }
                }
                NetEntity::from_entity(e)
            })
            .collect();

        const MAX_INLINE_SNAPSHOT_TEX_BYTES: usize = 128 * 1024;
        const MAX_INLINE_SNAPSHOT_TOTAL_BYTES: usize = 512 * 1024;
        let mut total_inline_bytes = 0usize;
        let textures: Vec<(String, Vec<u8>)> = needed_tex_keys
            .into_iter()
            .filter_map(|k| {
                if is_video_extension(&k) || is_audio_extension(&k) {
                    return None;
                }
                let bytes = self.textures.get(&k)?;
                if bytes.len() <= MAX_INLINE_SNAPSHOT_TEX_BYTES
                    && total_inline_bytes + bytes.len() <= MAX_INLINE_SNAPSHOT_TOTAL_BYTES
                {
                    total_inline_bytes += bytes.len();
                    Some((k, bytes.clone()))
                } else {
                    None
                }
            })
            .collect();

        let players: Vec<RemotePlayerInfo> = self
            .online_players
            .values()
            .map(|p| p.info.clone())
            .collect();
        let player_states: Vec<RemotePlayerState> = self
            .online_players
            .values()
            .map(|p| p.state.clone())
            .collect();
        let locks: Vec<(String, u64)> = self
            .locks
            .iter()
            .map(|(u, &c)| (u.clone(), c))
            .collect();

        WorldSnapshotData {
            entities,
            textures,
            sun_angle_time: self.sun_angle_time,
            sun_angle_tilt: self.sun_angle_tilt,
            sun_rotation_y: self.sun_rotation_y,
            sun_speed: self.sun_speed,
            creative_mode: self.creative_mode,
            fog_distance: self.fog_distance,
            default_thickness: self.default_thickness,
            players,
            player_states,
            locks,
            spawn_pos,
            spawn_yaw,
            spawn_pitch,
            spawn_subspace: spawn_subspace.min(9),
        }
    }

    fn find_safe_spawn(
        &self,
        pos: [f32; 3],
        yaw: f32,
        pitch: f32,
        sub: u8,
    ) -> ([f32; 3], f32, f32, u8) {
        let p = Vec3::from_array(pos);
        let p_min = Vec3::new(p.x - 0.3, p.y - 1.8, p.z - 0.3);
        let p_max = Vec3::new(p.x + 0.3, p.y, p.z + 0.3);
        let eps = 0.01;
        let blocked = self.scene.entities.iter().any(|e| {
            if e.subspace != sub || e.is_hole || e.is_portal || e.density < 0.99 {
                return false;
            }
            let (b_min, b_max) = e.get_aabb();
            p_max.x > b_min.x + eps
                && p_min.x < b_max.x - eps
                && p_max.y > b_min.y + eps
                && p_min.y < b_max.y - eps
                && p_max.z > b_min.z + eps
                && p_min.z < b_max.z - eps
        });
        if blocked {
            (
                self.spawn_pos,
                self.spawn_yaw,
                self.spawn_pitch,
                self.spawn_subspace.min(9),
            )
        } else {
            (pos, yaw, pitch, sub)
        }
    }

    fn send_auth_reject(
        &self,
        client_id: u64,
        reason: AuthFailureReason,
        auth_nonce: [u8; 32],
        can_try_auto_rotate: bool,
        transport: &mut TransportServer,
    ) {
        eprintln!("[NET SERVER] AuthRejected -> client #{}: {:?}", client_id, reason);
        if let Ok(b) = encode_server_msg(&ServerMsg::AuthRejected {
            reason,
            auth_nonce,
            can_try_auto_rotate,
        }) {
            transport.send_message(client_id, CHANNEL_RELIABLE_ORDERED, b);
            transport.flush();
        }
    }

    fn send_reject_msg(
        &self,
        client_id: u64,
        message_key: &str,
        transport: &mut TransportServer,
    ) {
        if let Ok(b) = encode_server_msg(&ServerMsg::ActionRejected {
            message_key: message_key.to_string(),
        }) {
            transport.send_message(client_id, CHANNEL_RELIABLE_ORDERED, b);
        }
    }

    fn handle_set_entity_locks(
        &mut self,
        client_id: u64,
        mut uids: Vec<String>,
        replace_all: bool,
        alt_anchor_uid: Option<String>,
        transport: &mut TransportServer,
    ) {
        if let Some(ref anchor) = alt_anchor_uid {
            for e in self.scene.find_connected_entities(anchor) {
                if !uids.contains(&e.uid) {
                    uids.push(e.uid);
                }
            }
            if uids.iter().any(|u| {
                self.locks
                    .get(u)
                    .map_or(false, |&owner| owner != client_id)
            }) {
                self.send_reject_msg(client_id, "NET_ERR_LOCKED_BY_OTHER", transport);
                return;
            }
        }

        let prev_locks = self.locks.clone();
        if replace_all {
            self.locks.retain(|_, &mut owner| owner != client_id);
        }
        for u in uids {
            if self.scene.get_entity_by_uid(&u).is_some() {
                match self.locks.get(&u) {
                    Some(&owner) if owner != client_id => {}
                    _ => {
                        self.locks.insert(u, client_id);
                    }
                }
            }
        }

        if self.locks != prev_locks {
            let locks_vec: Vec<(String, u64)> =
                self.locks.iter().map(|(u, &c)| (u.clone(), c)).collect();
            if let Ok(b) = encode_server_msg(&ServerMsg::LocksUpdated { locks: locks_vec }) {
                self.broadcast_online(None, CHANNEL_RELIABLE_ORDERED, b, transport);
            }
        }
    }

    pub fn notify_media_ready(
        &mut self,
        tex_key: &str,
        author_client_id: Option<u64>,
        transport: &mut TransportServer,
    ) {
        let mut targets: HashSet<u64> = self
            .pending_texture_subscribers
            .remove(tex_key)
            .unwrap_or_default();

        let key_in_scene = self.scene.entities.iter().any(|e| {
            e.faces_textures.iter().any(|t| t.as_deref() == Some(tex_key))
                || e.poly.as_ref().map_or(false, |p| {
                    p.faces.iter().any(|f| f.texture.as_deref() == Some(tex_key))
                })
        });
        if key_in_scene {
            for &cid in self.online_players.keys() {
                targets.insert(cid);
            }
        }

        for cid in targets {
            if Some(cid) == author_client_id || !self.online_players.contains_key(&cid) {
                continue;
            }
            self.enqueue_media_download_for_client(cid, tex_key, transport);
        }
    }

    fn enqueue_media_download_for_client(
        &mut self,
        client_id: u64,
        tex_key: &str,
        transport: &mut TransportServer,
    ) {
        if self
            .media_downloads
            .iter()
            .any(|d| d.client_id == client_id && d.tex_key == tex_key)
        {
            return;
        }
        let is_stream_media = is_video_extension(tex_key) || is_audio_extension(tex_key);
        if let Some(raw_bytes) = self.textures.get(tex_key).cloned() {
            if raw_bytes.len() <= MEDIA_STREAM_THRESHOLD_BYTES && !is_stream_media {
                if let Ok(b) = encode_server_msg(&ServerMsg::TextureAvailable {
                    tex_key: tex_key.to_string(),
                    raw_bytes,
                }) {
                    transport.send_message(client_id, CHANNEL_RELIABLE_ORDERED, b);
                }
            } else {
                let total = raw_bytes.len() as u64;
                self.media_downloads.push_back(ServerMediaDownload {
                    tex_key: tex_key.to_string(),
                    client_id,
                    file: None,
                    mem_bytes: Some(raw_bytes),
                    total_bytes: total,
                    sent_bytes: 0,
                    acked_bytes: 0,
                    is_video: is_video_extension(tex_key),
                    started_sent: false,
                });
            }
            return;
        }
        if let Some(path) = self.media_files.get(tex_key).cloned() {
            if let Ok(f) = File::open(&path) {
                let total = f.metadata().map(|m| m.len()).unwrap_or(0);
                if total > 0 {
                    self.media_downloads.push_back(ServerMediaDownload {
                        tex_key: tex_key.to_string(),
                        client_id,
                        file: Some(BufReader::with_capacity(MEDIA_CHUNK_BYTES, f)),
                        mem_bytes: None,
                        total_bytes: total,
                        sent_bytes: 0,
                        acked_bytes: 0,
                        is_video: is_video_extension(tex_key),
                        started_sent: false,
                    });
                    return;
                }
            }
        }
        if tex_key.starts_with("net_tex://") {
            self.pending_texture_subscribers
                .entry(tex_key.to_string())
                .or_default()
                .insert(client_id);
        }
    }

    #[inline]
    fn subspace_customized_mask_u16(&self) -> u16 {
        let mut mask = 0u16;
        for s in 0..10 {
            if self.subspace_envs_customized[s] {
                mask |= 1u16 << s;
            }
        }
        mask
    }

    fn pump_media_downloads(&mut self, transport: &mut TransportServer) {
        let is_eos = transport.is_eos();
        let max_in_flight: u64 = (MEDIA_CHUNK_BYTES as u64) * if is_eos { 16 } else { 32 };
        let count = self.media_downloads.len();
        let mut budget_chunks = if is_eos { 8usize } else { 16usize };

        for _ in 0..count {
            if budget_chunks == 0 {
                break;
            }
            let Some(mut dl) = self.media_downloads.pop_front() else {
                break;
            };
            if !self.online_players.contains_key(&dl.client_id) {
                continue;
            }
            if !dl.started_sent {
                dl.started_sent = true;
                if let Ok(b) = encode_server_msg(&ServerMsg::MediaStreamStart {
                    tex_key: dl.tex_key.clone(),
                    total_bytes: dl.total_bytes,
                    is_video: dl.is_video,
                }) {
                    transport.send_message(dl.client_id, CHANNEL_RELIABLE_ORDERED, b);
                }
            }

            let mut finished = false;
            while budget_chunks > 0 && dl.sent_bytes.saturating_sub(dl.acked_bytes) < max_in_flight {
                if dl.sent_bytes >= dl.total_bytes {
                    if let Ok(b) = encode_server_msg(&ServerMsg::MediaStreamFinish {
                        tex_key: dl.tex_key.clone(),
                    }) {
                        transport.send_message(dl.client_id, CHANNEL_RELIABLE_ORDERED, b);
                    }
                    finished = true;
                    break;
                }
                let off = dl.sent_bytes;
                let mut chunk = Vec::new();
                if let Some(ref mem) = dl.mem_bytes {
                    let s = off as usize;
                    let e = (s + MEDIA_CHUNK_BYTES).min(mem.len());
                    if s < e {
                        chunk.extend_from_slice(&mem[s..e]);
                    }
                } else if let Some(ref mut reader) = dl.file {
                    let rem = (dl.total_bytes - off).min(MEDIA_CHUNK_BYTES as u64) as usize;
                    chunk.resize(rem, 0);
                    let mut got = 0usize;
                    while got < rem {
                        match reader.read(&mut chunk[got..]) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => got += n,
                        }
                    }
                    chunk.truncate(got);
                }
                if chunk.is_empty() {
                    if let Ok(b) = encode_server_msg(&ServerMsg::MediaStreamFinish {
                        tex_key: dl.tex_key.clone(),
                    }) {
                        transport.send_message(dl.client_id, CHANNEL_RELIABLE_ORDERED, b);
                    }
                    finished = true;
                    break;
                }
                dl.sent_bytes += chunk.len() as u64;
                if let Ok(b) = encode_server_msg(&ServerMsg::MediaStreamChunk {
                    tex_key: dl.tex_key.clone(),
                    offset: off,
                    chunk,
                }) {
                    transport.send_message(dl.client_id, CHANNEL_RELIABLE_ORDERED, b);
                }
                budget_chunks -= 1;
                if dl.sent_bytes >= dl.total_bytes {
                    if let Ok(b) = encode_server_msg(&ServerMsg::MediaStreamFinish {
                        tex_key: dl.tex_key.clone(),
                    }) {
                        transport.send_message(dl.client_id, CHANNEL_RELIABLE_ORDERED, b);
                    }
                    finished = true;
                    break;
                }
            }

            if !finished {
                self.media_downloads.push_back(dl);
            }
        }
    }

    fn check_uids_unlocked_for(&self, client_id: u64, uids: &[String]) -> bool {
        for u in uids {
            if let Some(&owner) = self.locks.get(u) {
                if owner != client_id {
                    return false;
                }
            }
        }
        true
    }

    fn handle_trigger_door(
        &mut self,
        client_id: u64,
        ent_uid: &str,
        door_smoothness: f32,
        transport: &mut TransportServer,
    ) {
        let Some(ent) = self.scene.get_entity_by_uid(ent_uid).cloned() else {
            return;
        };
        let is_door_or_part = ent.is_door
            || ent.group_id.as_ref().map_or(false, |gid| {
                self.scene.entities.iter().any(|e| {
                    e.subspace == ent.subspace && e.group_id.as_ref() == Some(gid) && e.is_door
                })
            });
        if !is_door_or_part {
            return;
        }
        let prev_len = self.door_manager.door_animations.len();
        self.door_manager.trigger_door_animation_with_smoothness(
            &mut self.scene,
            ent_uid,
            door_smoothness,
        );
        if self.door_manager.door_animations.len() > prev_len {
            let is_slide = self.door_manager.door_animations[prev_len..]
                .iter()
                .any(|a| a.door_type == DoorType::Slide);
            if let Ok(b) = encode_server_msg(&ServerMsg::DoorTriggered {
                ent_uid: ent_uid.to_string(),
                author_client_id: client_id,
                is_slide,
            }) {
                self.broadcast_online(None, CHANNEL_RELIABLE_ORDERED, b, transport);
            }
        }
    }

    fn validate_tool_command(cmd: &SceneToolCommand) -> bool {
        let f3 = |a: &[f32; 3]| a.iter().all(|v| v.is_finite());
        let f4 = |a: &[f32; 4]| a.iter().all(|v| v.is_finite());
        let f6 = |a: &[f32; 6]| a.iter().all(|v| v.is_finite());
        match cmd {
            SceneToolCommand::CreateWall {
                basis_origin,
                basis_rot,
                start,
                end,
                thickness,
                build_normal,
                color,
                density,
                reflectivity,
                ..
            } => {
                f3(basis_origin)
                    && f4(basis_rot)
                    && f3(start)
                    && f3(end)
                    && thickness.is_finite()
                    && *thickness > 0.0
                    && build_normal.as_ref().map_or(true, f3)
                    && f6(color)
                    && density.is_finite()
                    && reflectivity.is_finite()
            }
            SceneToolCommand::CreateBox {
                pos,
                scale,
                rot,
                color,
                density,
                reflectivity,
                ..
            }
            | SceneToolCommand::CreateCube {
                center: pos,
                size: scale,
                rot,
                color,
                density,
                reflectivity,
                ..
            } => {
                f3(pos)
                    && f3(scale)
                    && f4(rot)
                    && f6(color)
                    && density.is_finite()
                    && reflectivity.is_finite()
            }
            SceneToolCommand::CreateRoom {
                center,
                size,
                rot,
                thickness,
                color,
                density,
                reflectivity,
                ..
            } => {
                f3(center)
                    && f3(size)
                    && f4(rot)
                    && thickness.is_finite()
                    && *thickness > 0.0
                    && f6(color)
                    && density.is_finite()
                    && reflectivity.is_finite()
            }
            SceneToolCommand::CreateStrip {
                basis_origin,
                basis_rot,
                points,
                strip_normal,
                height,
                thickness,
                color,
                density,
                reflectivity,
                ..
            } => {
                f3(basis_origin)
                    && f4(basis_rot)
                    && points.len() <= 2048
                    && points.iter().all(f3)
                    && f3(strip_normal)
                    && height.is_finite()
                    && thickness.is_finite()
                    && f6(color)
                    && density.is_finite()
                    && reflectivity.is_finite()
            }
            SceneToolCommand::CubeCut {
                center, size, rot, ..
            } => f3(center) && f3(size) && f4(rot),
            SceneToolCommand::CreateGroundHole { center, size, .. } => f3(center) && f3(size),
            SceneToolCommand::CreatePolyhedron {
                points,
                fallback_normal,
                thickness,
                color,
                density,
                reflectivity,
                ..
            } => {
                points.len() >= 3
                    && points.len() <= 2048
                    && points.iter().all(f3)
                    && f3(fallback_normal)
                    && thickness.is_finite()
                    && *thickness > 0.0
                    && f6(color)
                    && density.is_finite()
                    && reflectivity.is_finite()
            }
            SceneToolCommand::PolygonCut { points, normal, .. } => {
                points.len() >= 3 && points.len() <= 2048 && points.iter().all(f3) && f3(normal)
            }
            SceneToolCommand::CreatePolygonGroundHole { points, .. } => {
                points.len() >= 3 && points.len() <= 2048 && points.iter().all(f3)
            }
            SceneToolCommand::FreeRotateSelection { delta_deg, .. } => delta_deg.is_finite(),
            SceneToolCommand::MultiCut { p1, p2, normal, .. } => f3(p1) && f3(p2) && f3(normal),
            SceneToolCommand::Slice {
                slice_point,
                slice_normal,
                ..
            } => f3(slice_point) && f3(slice_normal),
            SceneToolCommand::Create4DPortalPair {
                p1,
                p2,
                normal_hint,
                basis_rot,
                viewer_pos,
                ..
            } => f3(p1) && f3(p2) && f3(normal_hint) && f4(basis_rot) && f3(viewer_pos),
            SceneToolCommand::ConfigureDoor { slide_dir, .. } => f3(slide_dir),
            SceneToolCommand::MoveEntities { delta, .. } => f3(delta),
            SceneToolCommand::ResizeEntities { resize_delta, .. } => resize_delta.is_finite(),
            SceneToolCommand::ApplyEntitySnapshots { snapshots, .. } => snapshots.iter().all(|s| {
                f3(&s.pos)
                    && f3(&s.scale)
                    && s.density.is_finite()
                    && s.faces_colors.iter().all(f6)
                    && s.faces_reflectivity.iter().all(|v| v.is_finite())
                    && s.faces_uv_data
                        .iter()
                        .all(|u| u.off.iter().all(|v| v.is_finite()) && u.scl.iter().all(|v| v.is_finite()))
            }),
            SceneToolCommand::PunchLayersByHoles { hole_uids, .. } => {
                !hole_uids.is_empty() && hole_uids.len() <= 256
            }
            SceneToolCommand::PasteEntities {
                entries,
                hit_surf,
                fallback_pos,
                snap_unit,
                ..
            } => {
                entries.len() <= 2048
                    && entries.iter().all(|(ne, _, _)| f3(&ne.pos) && f3(&ne.scale) && ne.density.is_finite())
                    && hit_surf.as_ref().map_or(true, |(p, n)| f3(p) && f3(n))
                    && f3(fallback_pos)
                    && snap_unit.is_finite()
                    && *snap_unit > 0.0
            }
            _ => true,
        }
    }

    fn handle_tool_command(
        &mut self,
        client_id: u64,
        cmd: SceneToolCommand,
        transport: &mut TransportServer,
    ) {
        if !Self::validate_tool_command(&cmd) {
            return;
        }
        self.scene.undo_stack.clear();
        let mut sound_hint: Option<u8> = Some(1);
        let mut merge_kind: Option<&'static str> = None;
        let mut clear_selection = false;

        match cmd {
            SceneToolCommand::CreateWall {
                subspace,
                basis_origin,
                basis_rot,
                start,
                end,
                thickness,
                build_normal,
                color,
                texture,
                is_tiling,
                density,
                reflectivity,
            } => {
                let bo = Vec3::from_array(basis_origin);
                let bq = canonical_quat(Quat::from_array(basis_rot));
                let ls = Vec3::from_array(start);
                let le = Vec3::from_array(end);
                let ln = build_normal.map(Vec3::from_array);
                if !wall_fits_max_sphere(bo, bq, ls, le, thickness, ln) {
                    self.send_reject_msg(client_id, "NOTIF_OBJ_TOO_LARGE", transport);
                    return;
                }
                self.scene.active_subspace = subspace.min(9);
                create_wall_oriented(
                    &mut self.scene,
                    bo,
                    bq,
                    ls,
                    le,
                    thickness,
                    ln,
                    color,
                    texture,
                    is_tiling,
                    density,
                    reflectivity,
                );
            }
            SceneToolCommand::CreateBox {
                subspace,
                pos,
                scale,
                rot,
                color,
                texture,
                is_tiling,
                density,
                reflectivity,
            } => {
                let wp = Vec3::from_array(pos);
                let ws = Vec3::from_array(scale);
                let q = canonical_quat(Quat::from_array(rot));
                if !box_fits_max_sphere(wp, ws, q) {
                    self.send_reject_msg(client_id, "NOTIF_OBJ_TOO_LARGE", transport);
                    return;
                }
                self.scene.active_subspace = subspace.min(9);
                create_box_oriented(
                    &mut self.scene,
                    wp,
                    ws,
                    q,
                    color,
                    texture,
                    is_tiling,
                    density,
                    reflectivity,
                );
            }
            SceneToolCommand::CreateRoom {
                subspace,
                center,
                size,
                rot,
                thickness,
                color,
                texture,
                is_tiling,
                density,
                reflectivity,
            } => {
                let wc = Vec3::from_array(center);
                let ws = Vec3::from_array(size);
                let q = canonical_quat(Quat::from_array(rot));
                if !room_fits_max_sphere(wc, ws, q, thickness) {
                    self.send_reject_msg(client_id, "NOTIF_OBJ_TOO_LARGE", transport);
                    return;
                }
                self.scene.active_subspace = subspace.min(9);
                create_room_oriented(
                    &mut self.scene,
                    wc,
                    ws,
                    q,
                    thickness,
                    color,
                    texture,
                    is_tiling,
                    density,
                    reflectivity,
                );
            }
            SceneToolCommand::CreateStrip {
                subspace,
                basis_origin,
                basis_rot,
                points,
                strip_normal,
                height,
                thickness,
                color,
                texture,
                is_tiling,
                density,
                reflectivity,
            } => {
                let bq = canonical_quat(Quat::from_array(basis_rot));
                let pts: Vec<Vec3> = points.into_iter().map(Vec3::from_array).collect();
                let sn = Vec3::from_array(strip_normal);
                if !strip_fits_max_sphere(&pts, sn, height, thickness, quat_is_identity(bq)) {
                    self.send_reject_msg(client_id, "NOTIF_OBJ_TOO_LARGE", transport);
                    return;
                }
                self.scene.active_subspace = subspace.min(9);
                finalize_strip_oriented(
                    &mut self.scene,
                    Vec3::from_array(basis_origin),
                    bq,
                    &pts,
                    sn,
                    height,
                    thickness,
                    color,
                    texture,
                    is_tiling,
                    density,
                    reflectivity,
                );
            }
            SceneToolCommand::CreateCube {
                subspace,
                center,
                size,
                rot,
                color,
                texture,
                is_tiling,
                density,
                reflectivity,
                inherit_from_uid,
            } => {
                let wp = Vec3::from_array(center);
                let ws = Vec3::from_array(size);
                let q = canonical_quat(Quat::from_array(rot));
                if !box_fits_max_sphere(wp, ws, q) {
                    self.send_reject_msg(client_id, "NOTIF_OBJ_TOO_LARGE", transport);
                    return;
                }
                self.scene.active_subspace = subspace.min(9);
                let mut ent = if quat_is_identity(q) {
                    Entity::new(wp, ws)
                } else {
                    let cs = snap_vec3(ws, 0.01).max(Vec3::splat(0.01));
                    let mut f = Entity::new(Vec3::ZERO, cs);
                    f.pos = wp;
                    f.scale = cs;
                    f.set_rot_quat(q);
                    f
                };
                ent.subspace = subspace.min(9);
                ent.faces_colors = [color; 6];
                ent.faces_textures = [
                    texture.clone(),
                    texture.clone(),
                    texture.clone(),
                    texture.clone(),
                    texture.clone(),
                    texture,
                ];
                ent.faces_tiling = [is_tiling; 6];
                ent.density = density;
                ent.faces_reflectivity = [reflectivity; 6];
                if let Some(ref puid) = inherit_from_uid {
                    if let Some(target) = self.scene.get_entity_by_uid(puid) {
                        ent.group_id = target.group_id.clone();
                        ent.group_history = target.group_history.clone();
                    }
                }
                self.scene.add_entity(ent, true);
            }
            SceneToolCommand::CubeCut {
                subspace,
                center,
                size,
                rot,
                target_uids,
            } => {
                let c = Vec3::from_array(center);
                let s = Vec3::from_array(size);
                let q = canonical_quat(Quat::from_array(rot));
                if !cube_cut_fits_max_sphere(s) {
                    self.send_reject_msg(client_id, "NOTIF_OBJ_TOO_LARGE", transport);
                    return;
                }
                self.scene.active_subspace = subspace.min(9);
                let (c_min, c_max) = crate::math::Obb::from_pos_scale_rot(c, s, q).world_aabb();
                let uid_filter: Option<HashSet<String>> =
                    target_uids.map(|v| v.into_iter().collect());

                let mut affected_uids = Vec::new();
                for ent in &self.scene.entities {
                    if ent.subspace != self.scene.active_subspace || ent.is_hole || ent.is_portal {
                        continue;
                    }
                    if let Some(ref f) = uid_filter {
                        if !f.is_empty() && !f.contains(&ent.uid) {
                            continue;
                        }
                    }
                    let (e_min, e_max) = ent.get_aabb();
                    if c_min.x < e_max.x
                        && c_max.x > e_min.x
                        && c_min.y < e_max.y
                        && c_max.y > e_min.y
                        && c_min.z < e_max.z
                        && c_max.z > e_min.z
                    {
                        affected_uids.push(ent.uid.clone());
                    }
                }
                if !self.check_uids_unlocked_for(client_id, &affected_uids) {
                    self.send_reject_msg(client_id, "NET_ERR_LOCKED_BY_OTHER", transport);
                    return;
                }
                self.stop_door_animations_for(&affected_uids);
                perform_cube_cut_ex_oriented(&mut self.scene, c, s, q, uid_filter.as_ref());
                sound_hint = Some(2);
            }
            SceneToolCommand::CreateGroundHole {
                subspace,
                center,
                size,
            } => {
                let hc = Vec3::from_array(center);
                let hs = Vec3::from_array(size);
                let (_, clean_hs) = snap_bounds_to_grid_3d(hc, hs, 0.01);
                if !box_fits_in_sphere(clean_hs, MAX_OBJECT_SPHERE_DIAMETER) {
                    self.send_reject_msg(client_id, "NOTIF_OBJ_TOO_LARGE", transport);
                    return;
                }
                self.scene.active_subspace = subspace.min(9);
                let mut hole = Entity::new(hc, hs);
                hole.subspace = subspace.min(9);
                hole.is_hole = true;
                hole.faces_colors = [[0.0, 0.0, 0.0, 0.5, 0.0, 0.0]; 6];
                self.scene.add_entity(hole, true);
                sound_hint = Some(2);
            }
            SceneToolCommand::CreatePolyhedron {
                subspace,
                points,
                fallback_normal,
                thickness,
                color,
                texture,
                is_tiling,
                density,
                reflectivity,
            } => {
                let pts: Vec<Vec3> = points.into_iter().map(Vec3::from_array).collect();
                let fb_norm = Vec3::from_array(fallback_normal);
                if let Some((_, _, poly_data)) = build_convex_polyhedron_from_points(
                    &pts,
                    thickness,
                    fb_norm,
                    color,
                    None,
                    is_tiling,
                    reflectivity,
                ) {
                    if !polyhedron_data_fits_max_sphere(&poly_data) {
                        self.send_reject_msg(client_id, "NOTIF_OBJ_TOO_LARGE", transport);
                        return;
                    }
                }
                self.scene.active_subspace = subspace.min(9);
                create_polyhedron(
                    &mut self.scene,
                    &pts,
                    fb_norm,
                    thickness,
                    color,
                    texture,
                    is_tiling,
                    density,
                    reflectivity,
                );
            }
            SceneToolCommand::PolygonCut {
                subspace,
                points,
                normal,
                target_uids,
                alt_connected,
                anchor_uid,
            } => {
                let pts: Vec<Vec3> = points.into_iter().map(Vec3::from_array).collect();
                if !polygon_cut_fits_max_sphere(&pts) {
                    self.send_reject_msg(client_id, "NOTIF_OBJ_TOO_LARGE", transport);
                    return;
                }
                self.scene.active_subspace = subspace.min(9);
                let targets =
                    self.resolve_cut_targets(&target_uids, alt_connected, anchor_uid.as_deref());
                let t_uids: Vec<String> = targets.iter().map(|e| e.uid.clone()).collect();
                if !self.check_uids_unlocked_for(client_id, &t_uids) {
                    self.send_reject_msg(client_id, "NET_ERR_LOCKED_BY_OTHER", transport);
                    return;
                }
                self.stop_door_animations_for(&t_uids);
                perform_polygon_cut_ex(&mut self.scene, &pts, Vec3::from_array(normal), &targets);
                sound_hint = Some(2);
            }
            SceneToolCommand::CreatePolygonGroundHole { subspace, points } => {
                let pts: Vec<Vec3> = points.into_iter().map(Vec3::from_array).collect();
                if !ground_hole_poly_fits_max_sphere(&pts) {
                    self.send_reject_msg(client_id, "NOTIF_OBJ_TOO_LARGE", transport);
                    return;
                }
                self.scene.active_subspace = subspace.min(9);
                create_polyhedron_hole(&mut self.scene, &pts);
                sound_hint = Some(2);
            }
            SceneToolCommand::MultiCut {
                subspace,
                p1,
                p2,
                normal,
                target_uids,
                alt_connected,
                anchor_uid,
            } => {
                let vp1 = Vec3::from_array(p1);
                let vp2 = Vec3::from_array(p2);
                let vn = Vec3::from_array(normal);
                if !multi_cut_fits_max_sphere(vp1, vp2, vn) {
                    self.send_reject_msg(client_id, "NOTIF_OBJ_TOO_LARGE", transport);
                    return;
                }
                self.scene.active_subspace = subspace.min(9);
                let targets =
                    self.resolve_cut_targets(&target_uids, alt_connected, anchor_uid.as_deref());
                let t_uids: Vec<String> = targets.iter().map(|e| e.uid.clone()).collect();
                if !self.check_uids_unlocked_for(client_id, &t_uids) {
                    self.send_reject_msg(client_id, "NET_ERR_LOCKED_BY_OTHER", transport);
                    return;
                }
                self.stop_door_animations_for(&t_uids);
                perform_multi_cut_ex(&mut self.scene, vp1, vp2, vn, &targets);
                sound_hint = Some(2);
            }
            SceneToolCommand::Slice {
                subspace,
                slice_point,
                slice_normal,
                target_uids,
                alt_connected,
                anchor_uid,
            } => {
                self.scene.active_subspace = subspace.min(9);
                let targets =
                    self.resolve_cut_targets(&target_uids, alt_connected, anchor_uid.as_deref());
                let t_uids: Vec<String> = targets.iter().map(|e| e.uid.clone()).collect();
                if !self.check_uids_unlocked_for(client_id, &t_uids) {
                    self.send_reject_msg(client_id, "NET_ERR_LOCKED_BY_OTHER", transport);
                    return;
                }
                self.stop_door_animations_for(&t_uids);
                perform_slice_ex(
                    &mut self.scene,
                    Vec3::from_array(slice_point),
                    Vec3::from_array(slice_normal),
                    &targets,
                );
                sound_hint = Some(2);
            }
            SceneToolCommand::Create4DPortalPair {
                subspace,
                p1,
                p2,
                normal_hint,
                basis_rot,
                target_subspace,
                viewer_pos,
            } => {
                let vp1 = Vec3::from_array(p1);
                let vp2 = Vec3::from_array(p2);
                let vnh = Vec3::from_array(normal_hint);
                let bq = canonical_quat(Quat::from_array(basis_rot));
                if !portal_by_2_points_fits_max_sphere(vp1, vp2, vnh, bq) {
                    self.send_reject_msg(client_id, "NOTIF_OBJ_TOO_LARGE", transport);
                    return;
                }
                self.scene.active_subspace = subspace.min(9);
                create_4d_portal_pair_with_walls_oriented(
                    &mut self.scene,
                    vp1,
                    vp2,
                    vnh,
                    bq,
                    target_subspace,
                    Some(Vec3::from_array(viewer_pos)),
                );
            }
            SceneToolCommand::SetPortalEndpoint {
                portal_uid,
                is_from,
                new_subspace,
            } => {
                if !self.check_portal_pair_unlocked(client_id, &portal_uid) {
                    self.send_reject_msg(client_id, "NET_ERR_LOCKED_BY_OTHER", transport);
                    return;
                }
                set_portal_endpoint(&mut self.scene, &portal_uid, is_from, new_subspace);
                sound_hint = Some(0);
            }
            SceneToolCommand::SetPortalLocalSubspace {
                portal_uid,
                new_subspace,
            } => {
                if !self.check_portal_pair_unlocked(client_id, &portal_uid) {
                    self.send_reject_msg(client_id, "NET_ERR_LOCKED_BY_OTHER", transport);
                    return;
                }
                set_portal_subspace_both(&mut self.scene, &portal_uid, new_subspace);
                sound_hint = Some(0);
            }
            SceneToolCommand::ConvertPortalSameSubspace {
                portal_uid,
                same_subspace,
            } => {
                if !self.check_portal_pair_unlocked(client_id, &portal_uid) {
                    self.send_reject_msg(client_id, "NET_ERR_LOCKED_BY_OTHER", transport);
                    return;
                }
                convert_portal_to_same_subspace(&mut self.scene, &portal_uid, same_subspace);
                sound_hint = Some(4);
            }
            SceneToolCommand::SplitPortalToSubspaces { portal_uid } => {
                if !self.check_portal_pair_unlocked(client_id, &portal_uid) {
                    self.send_reject_msg(client_id, "NET_ERR_LOCKED_BY_OTHER", transport);
                    return;
                }
                split_same_subspace_portal_to_interdimensional(&mut self.scene, &portal_uid);
                sound_hint = Some(4);
            }
            SceneToolCommand::SwapPortalSides { portal_uid } => {
                if !self.check_portal_pair_unlocked(client_id, &portal_uid) {
                    self.send_reject_msg(client_id, "NET_ERR_LOCKED_BY_OTHER", transport);
                    return;
                }
                swap_portal_sides(&mut self.scene, &portal_uid);
                sound_hint = Some(0);
            }
            SceneToolCommand::TogglePortalBidirectional { portal_uid } => {
                if !self.check_portal_pair_unlocked(client_id, &portal_uid) {
                    self.send_reject_msg(client_id, "NET_ERR_LOCKED_BY_OTHER", transport);
                    return;
                }
                toggle_portal_bidirectional(&mut self.scene, &portal_uid);
                sound_hint = Some(0);
            }
            SceneToolCommand::EnsurePortalPairLinked { portal_uid } => {
                if !self.check_portal_pair_unlocked(client_id, &portal_uid) {
                    self.send_reject_msg(client_id, "NET_ERR_LOCKED_BY_OTHER", transport);
                    return;
                }
                ensure_unlinked_portal_has_partner(&mut self.scene, &portal_uid);
                sound_hint = None;
            }
            SceneToolCommand::ConfigureDoor {
                master_uid,
                door_type,
                hinge_edge,
                slide_dir,
            } => {
                let Some(master) = self.scene.get_entity_by_uid(&master_uid).cloned() else {
                    return;
                };
                let target_uids: Vec<String> = if let Some(ref gid) = master.group_id {
                    self.scene
                        .entities
                        .iter()
                        .filter(|e| e.group_id.as_ref() == Some(gid))
                        .map(|e| e.uid.clone())
                        .collect()
                } else {
                    vec![master_uid.clone()]
                };
                if !self.check_uids_unlocked_for(client_id, &target_uids) {
                    self.send_reject_msg(client_id, "NET_ERR_LOCKED_BY_OTHER", transport);
                    return;
                }
                self.stop_door_animations_for(&target_uids);
                let before_states: HashMap<_, _> = self
                    .scene
                    .entities
                    .iter()
                    .filter(|e| target_uids.contains(&e.uid))
                    .map(|e| (e.uid.clone(), e.to_snapshot()))
                    .collect();
                for uid in &target_uids {
                    if let Some(se) = self.scene.get_entity_by_uid_mut(uid) {
                        let is_sibling_door = uid != &master_uid
                            && se.is_door
                            && (se.hinge_edge != -1
                                || Vec3::from_array(se.slide_dir).length_squared() > 0.01);
                        se.is_door = true;
                        if !is_sibling_door {
                            if door_type == 1 {
                                se.door_type = DoorType::Slide;
                                se.door_open = false;
                                se.slide_dir = if uid == &master_uid {
                                    slide_dir
                                } else {
                                    [0.0, 0.0, 0.0]
                                };
                                se.hinge_edge = -1;
                            } else {
                                se.door_type = DoorType::Swing;
                                se.door_open = false;
                                se.door_angle = 0.0;
                                se.slide_dir = [0.0, 0.0, 0.0];
                                se.hinge_edge = if uid == &master_uid { hinge_edge } else { -1 };
                            }
                        }
                    }
                }
                let after_states: HashMap<_, _> = self
                    .scene
                    .entities
                    .iter()
                    .filter(|e| target_uids.contains(&e.uid))
                    .map(|e| (e.uid.clone(), e.to_snapshot()))
                    .collect();
                self.scene.push_modification(&before_states, &after_states);
                sound_hint = Some(4);
            }
            SceneToolCommand::RemoveDoor { target_uid } => {
                let Some(ent) = self.scene.get_entity_by_uid(&target_uid).cloned() else {
                    return;
                };
                let target_uids: Vec<String> = if let Some(ref gid) = ent.group_id {
                    self.scene
                        .entities
                        .iter()
                        .filter(|e| e.subspace == ent.subspace && e.group_id.as_ref() == Some(gid))
                        .map(|e| e.uid.clone())
                        .collect()
                } else {
                    vec![target_uid]
                };
                if !self.check_uids_unlocked_for(client_id, &target_uids) {
                    self.send_reject_msg(client_id, "NET_ERR_LOCKED_BY_OTHER", transport);
                    return;
                }
                self.stop_door_animations_for(&target_uids);
                let before_states: HashMap<_, _> = self
                    .scene
                    .entities
                    .iter()
                    .filter(|e| target_uids.contains(&e.uid))
                    .map(|e| (e.uid.clone(), e.to_snapshot()))
                    .collect();
                for uid in &target_uids {
                    if let Some(se) = self.scene.get_entity_by_uid_mut(uid) {
                        se.is_door = false;
                        se.hinge_edge = -1;
                        se.door_open = false;
                        se.slide_dir = [0.0, 0.0, 0.0];
                    }
                }
                let after_states: HashMap<_, _> = self
                    .scene
                    .entities
                    .iter()
                    .filter(|e| target_uids.contains(&e.uid))
                    .map(|e| (e.uid.clone(), e.to_snapshot()))
                    .collect();
                self.scene.push_modification(&before_states, &after_states);
                sound_hint = Some(3);
            }
            SceneToolCommand::FlipDoorState { target_uids } => {
                if !self.check_uids_unlocked_for(client_id, &target_uids) {
                    self.send_reject_msg(client_id, "NET_ERR_LOCKED_BY_OTHER", transport);
                    return;
                }
                self.stop_door_animations_for(&target_uids);
                let before_states: HashMap<_, _> = self
                    .scene
                    .entities
                    .iter()
                    .filter(|e| target_uids.contains(&e.uid))
                    .map(|e| (e.uid.clone(), e.to_snapshot()))
                    .collect();
                for uid in &target_uids {
                    if let Some(se) = self.scene.get_entity_by_uid_mut(uid) {
                        se.door_open = !se.door_open;
                    }
                }
                let after_states: HashMap<_, _> = self
                    .scene
                    .entities
                    .iter()
                    .filter(|e| target_uids.contains(&e.uid))
                    .map(|e| (e.uid.clone(), e.to_snapshot()))
                    .collect();
                self.scene.push_modification(&before_states, &after_states);
                sound_hint = Some(0);
            }
            SceneToolCommand::DeleteEntities {
                uids,
                keep_single_local_partner,
            } => {
                let mut check_uids = uids.clone();
                for u in &uids {
                    if let Some(ent) = self.scene.get_entity_by_uid(u) {
                        if let Some(ref pu) = ent.portal_target_uid {
                            check_uids.push(pu.clone());
                        }
                    }
                }
                if !self.check_uids_unlocked_for(client_id, &check_uids) {
                    self.send_reject_msg(client_id, "NET_ERR_LOCKED_BY_OTHER", transport);
                    return;
                }
                self.stop_door_animations_for(&check_uids);
                delete_entities_with_portals_ex(&mut self.scene, &uids, keep_single_local_partner);
                clear_selection = true;
                sound_hint = Some(3);
            }
            SceneToolCommand::MoveEntities {
                subspace,
                uids,
                delta,
                merge_kind: _,
            } => {
                if !self.check_uids_unlocked_for(client_id, &uids) {
                    self.send_reject_msg(client_id, "NET_ERR_LOCKED_BY_OTHER", transport);
                    return;
                }
                self.stop_door_animations_for(&uids);
                let sub = subspace.min(9);
                let d_vec = Vec3::from_array(delta);
                let mut before_states = HashMap::new();
                let mut after_states = HashMap::new();
                let mut portal_uids = Vec::new();
                for u in &uids {
                    if let Some(se) = self.scene.get_entity_by_uid_mut(u) {
                        if se.subspace != sub {
                            continue;
                        }
                        before_states.insert(se.uid.clone(), se.to_snapshot());
                        if se.is_hole {
                            let mut m = d_vec;
                            m.y = 0.0;
                            se.pos += m;
                            se.pos.y = 0.0;
                        } else {
                            se.pos += d_vec;
                        }
                        if se.is_poly() {
                            let q = se.rot_quat();
                            se.pos = snap_points_nearest_vertex_to_grid(se.pos, q, &se.get_local_verts(), 0.01);
                            if se.is_hole {
                                se.pos.y = 0.0;
                            }
                        } else if se.is_identity_rot() {
                            let (p, s) = snap_bounds_to_grid_3d(se.pos, se.scale, 0.01);
                            se.pos = p;
                            se.scale = s;
                            if se.is_hole {
                                se.pos.y = 0.0;
                                se.scale.y = 0.05;
                            }
                        } else {
                            let q = se.rot_quat();
                            se.pos = snap_entity_nearest_vertex_to_grid(se.pos, se.scale, q, 0.01);
                            if se.is_hole {
                                se.pos.y = 0.0;
                            }
                        }
                        after_states.insert(se.uid.clone(), se.to_snapshot());
                        if se.is_portal {
                            portal_uids.push((se.uid.clone(), se.portal_target_uid.clone()));
                        }
                    }
                }
                let uid_set: HashSet<String> = uids.iter().cloned().collect();
                for (puid, partner_opt) in portal_uids {
                    if partner_opt.as_ref().map_or(false, |pu| uid_set.contains(pu)) {
                        continue;
                    }
                    if let Some((partner, pb, pa)) =
                        sync_portal_partner_geometry(&mut self.scene, &puid)
                    {
                        before_states.insert(partner.uid.clone(), pb);
                        after_states.insert(partner.uid.clone(), pa);
                    }
                }
                self.scene.push_modification(&before_states, &after_states);
                self.scene.rebuild_spatial_grid();
                merge_kind = Some("move");
                sound_hint = None;
            }
            SceneToolCommand::ResizeEntities {
                subspace,
                uids,
                resize_axis,
                resize_delta,
                is_alt,
            } => {
                if !self.check_uids_unlocked_for(client_id, &uids) {
                    self.send_reject_msg(client_id, "NET_ERR_LOCKED_BY_OTHER", transport);
                    return;
                }
                let sub = subspace.min(9);
                for u in &uids {
                    if let Some(se) = self.scene.get_entity_by_uid(u) {
                        if se.subspace != sub {
                            continue;
                        }
                        let mut test_ent = se.clone();
                        apply_entity_resize(&mut test_ent, resize_axis.min(2), resize_delta, is_alt);
                        let old_d = se.sphere_diameter();
                        let new_d = test_ent.sphere_diameter();
                        if new_d > MAX_OBJECT_SPHERE_DIAMETER + 1e-4 && new_d > old_d + 1e-5 {
                            self.send_reject_msg(client_id, "NOTIF_OBJ_TOO_LARGE", transport);
                            return;
                        }
                    }
                }
                self.stop_door_animations_for(&uids);
                let mut before_states = HashMap::new();
                let mut after_states = HashMap::new();
                let mut portal_uids = Vec::new();
                for u in &uids {
                    if let Some(se) = self.scene.get_entity_by_uid_mut(u) {
                        if se.subspace != sub {
                            continue;
                        }
                        before_states.insert(se.uid.clone(), se.to_snapshot());
                        let old_ent = se.clone();
                        apply_entity_resize(se, resize_axis.min(2), resize_delta, is_alt);
                        TextureUtils::preserve_texture_pos(&old_ent, se);
                        after_states.insert(se.uid.clone(), se.to_snapshot());
                        if se.is_portal {
                            portal_uids.push((se.uid.clone(), se.portal_target_uid.clone()));
                        }
                    }
                }
                let uid_set: HashSet<String> = uids.iter().cloned().collect();
                for (puid, partner_opt) in portal_uids {
                    if partner_opt.as_ref().map_or(false, |pu| uid_set.contains(pu)) {
                        continue;
                    }
                    if let Some((partner, pb, pa)) =
                        sync_portal_partner_geometry(&mut self.scene, &puid)
                    {
                        before_states.insert(partner.uid.clone(), pb);
                        after_states.insert(partner.uid.clone(), pa);
                    }
                }
                self.scene.push_modification(&before_states, &after_states);
                self.scene.rebuild_spatial_grid();
                merge_kind = Some("resize");
                sound_hint = None;
            }
            SceneToolCommand::RotateSelection {
                subspace,
                uids,
                axis,
            } => {
                if !self.check_uids_unlocked_for(client_id, &uids) {
                    self.send_reject_msg(client_id, "NET_ERR_LOCKED_BY_OTHER", transport);
                    return;
                }
                self.stop_door_animations_for(&uids);
                self.apply_rotate_selection(subspace.min(9), &uids, axis.min(2));
                merge_kind = Some("rotate");
                sound_hint = None;
            }
            SceneToolCommand::FreeRotateSelection {
                subspace,
                uids,
                axis,
                delta_deg,
            } => {
                if !self.check_uids_unlocked_for(client_id, &uids) {
                    self.send_reject_msg(client_id, "NET_ERR_LOCKED_BY_OTHER", transport);
                    return;
                }
                self.stop_door_animations_for(&uids);
                self.apply_free_rotate_selection(subspace.min(9), &uids, axis.min(2), delta_deg);
                merge_kind = Some("free_rotate");
                sound_hint = None;
            }
            SceneToolCommand::MirrorSelection {
                subspace,
                uids,
                axis,
            } => {
                if !self.check_uids_unlocked_for(client_id, &uids) {
                    self.send_reject_msg(client_id, "NET_ERR_LOCKED_BY_OTHER", transport);
                    return;
                }
                self.stop_door_animations_for(&uids);
                self.apply_mirror_selection(subspace.min(9), &uids, axis.min(2));
                sound_hint = None;
            }
            SceneToolCommand::MergeSelection { uids } => {
                if !self.check_uids_unlocked_for(client_id, &uids) {
                    self.send_reject_msg(client_id, "NET_ERR_LOCKED_BY_OTHER", transport);
                    return;
                }
                self.stop_door_animations_for(&uids);
                if self.apply_merge_selection(&uids) {
                    self.send_reject_msg(client_id, "NOTIF_OBJ_TOO_LARGE", transport);
                    return;
                }
            }
            SceneToolCommand::ToggleGroup { uids } => {
                if !self.check_uids_unlocked_for(client_id, &uids) {
                    self.send_reject_msg(client_id, "NET_ERR_LOCKED_BY_OTHER", transport);
                    return;
                }
                self.apply_toggle_group(&uids);
                sound_hint = Some(0);
            }
            SceneToolCommand::ApplyEntitySnapshots {
                snapshots,
                record_undo,
            } => {
                let uids: Vec<String> = snapshots.iter().map(|s| s.uid.clone()).collect();
                if !self.check_uids_unlocked_for(client_id, &uids) {
                    self.send_reject_msg(client_id, "NET_ERR_LOCKED_BY_OTHER", transport);
                    return;
                }
                for ns in &snapshots {
                    if let Some(se) = self.scene.get_entity_by_uid(&ns.uid) {
                        let test_ent = ns.to_entity();
                        let old_d = se.sphere_diameter();
                        let new_d = test_ent.sphere_diameter();
                        if new_d > MAX_OBJECT_SPHERE_DIAMETER + 1e-4 && new_d > old_d + 1e-5 {
                            self.send_reject_msg(client_id, "NOTIF_OBJ_TOO_LARGE", transport);
                            return;
                        }
                    }
                }
                self.stop_door_animations_for(&uids);
                let saved_base = if record_undo {
                    self.live_edit_baselines.remove(&client_id)
                } else {
                    None
                };
                let mut before_states = HashMap::new();
                let mut after_states = HashMap::new();
                let mut modified_direct = Vec::new();
                let mut all_match_baseline = true;

                for ns in &snapshots {
                    if let Some(se) = self.scene.get_entity_by_uid_mut(&ns.uid) {
                        let cur_snap = se.to_snapshot();
                        let snap = ns.to_snapshot();
                        if record_undo {
                            let orig = saved_base
                                .as_ref()
                                .and_then(|m| m.get(&se.uid).cloned())
                                .unwrap_or(cur_snap);
                            before_states.insert(se.uid.clone(), orig);
                        } else {
                            let bmap = self.live_edit_baselines.entry(client_id).or_default();
                            let base_entry = bmap.entry(se.uid.clone()).or_insert_with(|| cur_snap.clone());
                            if *base_entry != snap {
                                all_match_baseline = false;
                            }
                        }
                        se.update_from_snapshot(&snap);
                        after_states.insert(se.uid.clone(), snap);
                        modified_direct.push(NetEntity::from_entity(se));
                    }
                }
                if !record_undo && all_match_baseline {
                    self.live_edit_baselines.remove(&client_id);
                }

                if record_undo {
                    self.scene.push_modification(&before_states, &after_states);
                } else if !modified_direct.is_empty() {
                    if let Ok(b) = encode_server_msg(&ServerMsg::SceneDelta {
                        author_client_id: client_id,
                        added: Vec::new(),
                        removed_uids: Vec::new(),
                        modified: modified_direct,
                        clear_selection_for_author: false,
                        sound_hint: None,
                    }) {
                        self.broadcast_online(
                            Some(client_id),
                            CHANNEL_RELIABLE_ORDERED,
                            b,
                            transport,
                        );
                    }
                    return;
                }
                sound_hint = Some(4);
            }
            SceneToolCommand::PasteEntities {
                entries,
                active_subspace,
                hit_surf,
                fallback_pos,
                snap_unit,
            } => {
                let partner_check: Vec<String> = entries
                    .iter()
                    .filter_map(|(_, _, cut_p)| cut_p.clone())
                    .collect();
                if !partner_check.is_empty()
                    && !self.check_uids_unlocked_for(client_id, &partner_check)
                {
                    self.send_reject_msg(client_id, "NET_ERR_LOCKED_BY_OTHER", transport);
                    return;
                }
                let mut clip: Vec<ClipboardEntry> = entries
                    .into_iter()
                    .map(|(ne, is_imp, cut_p)| ClipboardEntry {
                        snapshot: ne.to_snapshot(),
                        is_implicit_partner: is_imp,
                        cut_local_partner_uid: cut_p,
                    })
                    .collect();
                paste_clipboard_entries(
                    &mut self.scene,
                    &mut clip,
                    active_subspace.min(9),
                    hit_surf.map(|(p, n)| (Vec3::from_array(p), Vec3::from_array(n))),
                    Vec3::from_array(fallback_pos),
                    snap_unit,
                );
            }
            SceneToolCommand::PunchLayersByHoles {
                subspace,
                hole_uids,
            } => {
                if !self.check_uids_unlocked_for(client_id, &hole_uids) {
                    self.send_reject_msg(client_id, "NET_ERR_LOCKED_BY_OTHER", transport);
                    return;
                }
                let sub = subspace.min(9);
                self.scene.active_subspace = sub;
                let mut hole_aabbs: Vec<(Vec3, Vec3)> = Vec::new();
                for u in &hole_uids {
                    if let Some(h) = self.scene.get_entity_by_uid(u) {
                        if h.is_hole && h.subspace == sub {
                            hole_aabbs.push(h.get_aabb());
                        }
                    }
                }
                if hole_aabbs.is_empty() {
                    return;
                }
                let mut candidate_uids = Vec::new();
                for ent in &self.scene.entities {
                    if ent.subspace != sub || ent.is_hole || ent.is_portal || ent.is_animating {
                        continue;
                    }
                    let (emn, emx) = ent.get_aabb();
                    if emx.y <= -0.2005 || emn.y >= 0.2005 {
                        continue;
                    }
                    if hole_aabbs.iter().any(|(hmn, hmx)| {
                        emx.x > hmn.x + 1e-4
                            && emn.x < hmx.x - 1e-4
                            && emx.z > hmn.z + 1e-4
                            && emn.z < hmx.z - 1e-4
                    }) {
                        candidate_uids.push(ent.uid.clone());
                    }
                }
                if !self.check_uids_unlocked_for(client_id, &candidate_uids) {
                    self.send_reject_msg(client_id, "NET_ERR_LOCKED_BY_OTHER", transport);
                    return;
                }
                self.stop_door_animations_for(&candidate_uids);
                punch_layers_by_ground_holes(&mut self.scene, &hole_uids);
                sound_hint = Some(2);
            }
        }

        if let Some(action) = self.scene.undo_stack.undo_stack.pop() {
            if !action.is_empty() {
                self.commit_action_and_broadcast(
                    client_id,
                    action,
                    merge_kind,
                    clear_selection,
                    sound_hint,
                    transport,
                );
            }
        }
    }

    fn commit_action_and_broadcast(
        &mut self,
        client_id: u64,
        action: UndoAction,
        merge_kind: Option<&'static str>,
        clear_selection: bool,
        sound_hint: Option<u8>,
        transport: &mut TransportServer,
    ) {
        let added: Vec<NetEntity> = action
            .added
            .iter()
            .filter_map(|s| self.scene.get_entity_by_uid(&s.uid))
            .map(NetEntity::from_entity)
            .collect();
        let removed_uids: Vec<String> = action.removed.iter().map(|s| s.uid.clone()).collect();
        let modified: Vec<NetEntity> = action
            .modified
            .iter()
            .filter_map(|(u, _, _)| self.scene.get_entity_by_uid(u))
            .map(NetEntity::from_entity)
            .collect();

        let prev_locks = self.locks.clone();
        for r in &removed_uids {
            self.locks.remove(r);
        }
        if clear_selection {
            self.locks.retain(|_, &mut owner| owner != client_id);
        }

        let stack = self
            .player_undos
            .entry(client_id)
            .or_insert_with(|| UndoStack::new(100));
        let now = Instant::now();
        let mut merged = false;
        if let Some(mk) = merge_kind {
            if let Some(&(prev_mk, prev_t)) = self.last_undo_merge.get(&client_id) {
                if prev_mk == mk && now.duration_since(prev_t).as_millis() < 750 {
                    let after_map: HashMap<String, EntitySnapshot> = action
                        .modified
                        .iter()
                        .map(|(u, _, a)| (u.clone(), a.clone()))
                        .collect();
                    merged = stack.merge_last_modification(&after_map);
                }
            }
            self.last_undo_merge.insert(client_id, (mk, now));
        } else {
            self.last_undo_merge.remove(&client_id);
        }
        if !merged {
            stack.push(action);
        }

        if !added.is_empty() || !removed_uids.is_empty() || !modified.is_empty() {
            if let Ok(b) = encode_server_msg(&ServerMsg::SceneDelta {
                author_client_id: client_id,
                added,
                removed_uids,
                modified,
                clear_selection_for_author: clear_selection,
                sound_hint,
            }) {
                self.broadcast_online(None, CHANNEL_RELIABLE_ORDERED, b, transport);
            }
        }
        if self.locks != prev_locks {
            let locks_vec: Vec<(String, u64)> =
                self.locks.iter().map(|(u, &c)| (u.clone(), c)).collect();
            if let Ok(b) = encode_server_msg(&ServerMsg::LocksUpdated { locks: locks_vec }) {
                self.broadcast_online(None, CHANNEL_RELIABLE_ORDERED, b, transport);
            }
        }
    }

    fn handle_player_undo(&mut self, client_id: u64, transport: &mut TransportServer) {
        let Some(action) = self
            .player_undos
            .get_mut(&client_id)
            .and_then(|st| st.undo_stack.pop())
        else {
            return;
        };

        if !self.can_safely_undo(client_id, &action) {
            if let Some(st) = self.player_undos.get_mut(&client_id) {
                st.undo_stack.push(action);
            }
            self.send_reject_msg(client_id, "NET_ERR_UNDO_CONFLICT", transport);
            return;
        }

        let prev_locks = self.locks.clone();
        self.locks.retain(|_, &mut owner| owner != client_id);
        let mut added_net = Vec::new();
        let mut removed_uids = Vec::new();
        let mut modified_net = Vec::new();

        for s in &action.added {
            if let Some(pos) = self.scene.entities.iter().position(|e| e.uid == s.uid) {
                self.scene.entities.remove(pos);
                removed_uids.push(s.uid.clone());
                self.locks.remove(&s.uid);
            }
        }
        for s in &action.removed {
            let ent = Entity::from_snapshot(s);
            added_net.push(NetEntity::from_entity(&ent));
            self.scene.entities.push(ent);
        }
        for (uid, before, _) in &action.modified {
            if let Some(ent) = self.scene.get_entity_by_uid_mut(uid) {
                ent.update_from_snapshot(before);
                modified_net.push(NetEntity::from_entity(ent));
            }
        }
        self.scene.rebuild_spatial_grid();
        if let Some(st) = self.player_undos.get_mut(&client_id) {
            st.redo_stack.push(action);
        }
        self.last_undo_merge.remove(&client_id);

        if let Ok(b) = encode_server_msg(&ServerMsg::SceneDelta {
            author_client_id: client_id,
            added: added_net,
            removed_uids,
            modified: modified_net,
            clear_selection_for_author: true,
            sound_hint: Some(5),
        }) {
            self.broadcast_online(None, CHANNEL_RELIABLE_ORDERED, b, transport);
        }
        if self.locks != prev_locks {
            let locks_vec: Vec<(String, u64)> =
                self.locks.iter().map(|(u, &c)| (u.clone(), c)).collect();
            if let Ok(b) = encode_server_msg(&ServerMsg::LocksUpdated { locks: locks_vec }) {
                self.broadcast_online(None, CHANNEL_RELIABLE_ORDERED, b, transport);
            }
        }
    }

    fn handle_player_redo(&mut self, client_id: u64, transport: &mut TransportServer) {
        let Some(action) = self
            .player_undos
            .get_mut(&client_id)
            .and_then(|st| st.redo_stack.pop())
        else {
            return;
        };

        if !self.can_safely_redo(client_id, &action) {
            if let Some(st) = self.player_undos.get_mut(&client_id) {
                st.redo_stack.push(action);
            }
            self.send_reject_msg(client_id, "NET_ERR_UNDO_CONFLICT", transport);
            return;
        }

        let prev_locks = self.locks.clone();
        self.locks.retain(|_, &mut owner| owner != client_id);
        let mut added_net = Vec::new();
        let mut removed_uids = Vec::new();
        let mut modified_net = Vec::new();

        for s in &action.added {
            let ent = Entity::from_snapshot(s);
            added_net.push(NetEntity::from_entity(&ent));
            self.scene.entities.push(ent);
        }
        for s in &action.removed {
            if let Some(pos) = self.scene.entities.iter().position(|e| e.uid == s.uid) {
                self.scene.entities.remove(pos);
                removed_uids.push(s.uid.clone());
                self.locks.remove(&s.uid);
            }
        }
        for (uid, _, after) in &action.modified {
            if let Some(ent) = self.scene.get_entity_by_uid_mut(uid) {
                ent.update_from_snapshot(after);
                modified_net.push(NetEntity::from_entity(ent));
            }
        }
        self.scene.rebuild_spatial_grid();
        if let Some(st) = self.player_undos.get_mut(&client_id) {
            st.undo_stack.push(action);
        }

        if let Ok(b) = encode_server_msg(&ServerMsg::SceneDelta {
            author_client_id: client_id,
            added: added_net,
            removed_uids,
            modified: modified_net,
            clear_selection_for_author: true,
            sound_hint: Some(6),
        }) {
            self.broadcast_online(None, CHANNEL_RELIABLE_ORDERED, b, transport);
        }
        if self.locks != prev_locks {
            let locks_vec: Vec<(String, u64)> =
                self.locks.iter().map(|(u, &c)| (u.clone(), c)).collect();
            if let Ok(b) = encode_server_msg(&ServerMsg::LocksUpdated { locks: locks_vec }) {
                self.broadcast_online(None, CHANNEL_RELIABLE_ORDERED, b, transport);
            }
        }
    }

    fn can_safely_undo(&self, client_id: u64, action: &UndoAction) -> bool {
        for s in &action.added {
            if let Some(&owner) = self.locks.get(&s.uid) {
                if owner != client_id {
                    return false;
                }
            }
            let Some(cur) = self.scene.get_entity_by_uid(&s.uid) else {
                return false;
            };
            if cur.to_snapshot() != *s {
                return false;
            }
        }
        for s in &action.removed {
            if self.scene.get_entity_by_uid(&s.uid).is_some() {
                return false;
            }
        }
        for (uid, _, after) in &action.modified {
            if let Some(&owner) = self.locks.get(uid) {
                if owner != client_id {
                    return false;
                }
            }
            let Some(cur) = self.scene.get_entity_by_uid(uid) else {
                return false;
            };
            if cur.to_snapshot() != *after {
                return false;
            }
        }
        true
    }

    fn can_safely_redo(&self, client_id: u64, action: &UndoAction) -> bool {
        for s in &action.added {
            if self.scene.get_entity_by_uid(&s.uid).is_some() {
                return false;
            }
        }
        for s in &action.removed {
            if let Some(&owner) = self.locks.get(&s.uid) {
                if owner != client_id {
                    return false;
                }
            }
            let Some(cur) = self.scene.get_entity_by_uid(&s.uid) else {
                return false;
            };
            if cur.to_snapshot() != *s {
                return false;
            }
        }
        for (uid, before, _) in &action.modified {
            if let Some(&owner) = self.locks.get(uid) {
                if owner != client_id {
                    return false;
                }
            }
            let Some(cur) = self.scene.get_entity_by_uid(uid) else {
                return false;
            };
            if cur.to_snapshot() != *before {
                return false;
            }
        }
        true
    }

    fn resolve_cut_targets(
        &self,
        target_uids: &[String],
        alt_connected: bool,
        anchor_uid: Option<&str>,
    ) -> Vec<Entity> {
        let mut list = Vec::new();
        let mut seen = HashSet::new();
        if alt_connected {
            if let Some(au) = anchor_uid {
                for e in self.scene.find_connected_entities(au) {
                    if seen.insert(e.uid.clone()) {
                        list.push(e);
                    }
                }
            }
            for u in target_uids {
                for e in self.scene.find_connected_entities(u) {
                    if seen.insert(e.uid.clone()) {
                        list.push(e);
                    }
                }
            }
        } else {
            for u in target_uids {
                if let Some(e) = self.scene.get_entity_by_uid(u) {
                    if seen.insert(e.uid.clone()) {
                        list.push(e.clone());
                    }
                }
            }
        }
        list
    }

    fn check_portal_pair_unlocked(&self, client_id: u64, portal_uid: &str) -> bool {
        let mut uids = vec![portal_uid.to_string()];
        if let Some(e) = self.scene.get_entity_by_uid(portal_uid) {
            if let Some(ref pu) = e.portal_target_uid {
                uids.push(pu.clone());
            }
        }
        self.check_uids_unlocked_for(client_id, &uids)
    }

    fn apply_free_rotate_selection(
        &mut self,
        active_sub: u8,
        uids: &[String],
        axis: usize,
        delta_deg: f32,
    ) {
        if axis == 3 || axis == 4 {
            // axis 3 = reset to 0, axis 4 = snap to nearest 90
            let to_nearest_90 = axis == 4;
            let mut before_states: HashMap<String, EntitySnapshot> = HashMap::new();
            let mut after_states = HashMap::new();
            let mut to_invalidate = Vec::new();
            let mut portal_uids = Vec::new();
            for u in uids {
                if let Some(se) = self.scene.get_entity_by_uid_mut(u) {
                    if se.subspace != active_sub {
                        continue;
                    }
                    before_states.insert(se.uid.clone(), se.to_snapshot());
                    let old_ent = se.clone();
                    let new_q = if to_nearest_90 {
                        crate::math::snap_quat_to_nearest_orthogonal(se.rot_quat())
                    } else {
                        Quat::IDENTITY
                    };
                    se.set_rot_quat(new_q);
                    if se.is_poly() {
                        se.pos = snap_points_nearest_vertex_to_grid(
                            se.pos,
                            new_q,
                            &se.get_local_verts(),
                            0.01,
                        );
                    } else if new_q == Quat::IDENTITY {
                        let (cp, cs) = snap_bounds_to_grid_3d(se.pos, se.scale, 0.01);
                        se.pos = cp;
                        se.scale = cs;
                    } else {
                        se.pos = snap_entity_nearest_vertex_to_grid(se.pos, se.scale, new_q, 0.01);
                    }
                    if se.is_hole {
                        se.pos.y = 0.0;
                        se.scale.y = 0.05;
                    }
                    if se.is_portal {
                        let rel_rot = new_q * old_ent.rot_quat().inverse();
                        se.portal_normal = (rel_rot * se.portal_normal_vec3()).normalize_or_zero().to_array();
                        se.portal_up = (rel_rot * se.portal_up_vec3()).normalize_or_zero().to_array();
                        portal_uids.push((se.uid.clone(), se.portal_target_uid.clone()));
                    }
                    if se.is_axis_aligned() && !se.is_identity_rot() {
                        se.bake_orthogonal_rot_to_identity();
                    }
                    after_states.insert(se.uid.clone(), se.to_snapshot());
                    to_invalidate.push(se.clone());
                }
            }
            let uid_set: HashSet<String> = uids.iter().cloned().collect();
            for (puid, partner_opt) in portal_uids {
                if partner_opt.as_ref().map_or(false, |pu| uid_set.contains(pu)) {
                    continue;
                }
                if let Some((partner, pb, pa)) = sync_portal_partner_geometry(&mut self.scene, &puid) {
                    before_states.insert(partner.uid.clone(), pb);
                    after_states.insert(partner.uid.clone(), pa);
                }
            }
            self.scene.push_modification(&before_states, &after_states);
            self.scene.rebuild_spatial_grid();
            return;
        }

        if delta_deg.abs() < 1e-5 {
            return;
        }
        let is_local_rot = axis >= 5;
        let eff_axis = if is_local_rot { (axis - 5).min(2) } else { axis.min(2) };
        let mut min_p = Vec3::splat(f32::INFINITY);
        let mut max_p = Vec3::splat(f32::NEG_INFINITY);
        let mut sel_ents = Vec::new();
        for u in uids {
            if let Some(e) = self.scene.get_entity_by_uid(u) {
                if e.subspace == active_sub {
                    if e.is_hole {
                        let allows = if !is_local_rot {
                            eff_axis == 1
                        } else {
                            let mut la = Vec3::ZERO;
                            la[eff_axis] = 1.0;
                            (e.rot_quat() * la).y.abs() >= 0.999
                        };
                        if !allows {
                            return;
                        }
                    }
                    let (emn, emx) = e.get_aabb();
                    min_p = min_p.min(emn);
                    max_p = max_p.max(emx);
                    sel_ents.push(e.clone());
                }
            }
        }
        if sel_ents.is_empty() {
            return;
        }
        let sel_count = sel_ents.len();
        let pivot = if sel_count == 1 {
            sel_ents[0].pos
        } else {
            (min_p + max_p) * 0.5
        };
        let rep_local_q = sel_ents.last().map(|e| e.rot_quat()).unwrap_or(Quat::IDENTITY);
        let mut before_states: HashMap<String, EntitySnapshot> =
            sel_ents.iter().map(|e| (e.uid.clone(), e.to_snapshot())).collect();
        let mut portal_uids = Vec::new();
        let mut after_states = HashMap::new();
        let mut group_snap_delta: Option<Vec3> = None;

        for ent in &mut sel_ents {
            let dq = if is_local_rot {
                let mut l_axis = Vec3::ZERO;
                l_axis[eff_axis] = 1.0;
                let w_axis = (rep_local_q * l_axis).normalize_or_zero();
                Quat::from_axis_angle(w_axis, delta_deg.to_radians())
            } else {
                let mut w_axis = Vec3::ZERO;
                w_axis[eff_axis] = 1.0;
                Quat::from_axis_angle(w_axis, delta_deg.to_radians())
            };
            let new_q = snap_quat_orthogonal(dq * ent.rot_quat());
            let raw_pos = pivot + dq * (ent.pos - pivot);
            let snap_pos_for_ent = |rp: Vec3, e: &Entity| {
                if e.is_poly() {
                    snap_points_nearest_vertex_to_grid(rp, new_q, &e.get_local_verts(), 0.01)
                } else {
                    snap_entity_nearest_vertex_to_grid(rp, e.scale, new_q, 0.01)
                }
            };
            if sel_count == 1 {
                ent.pos = snap_pos_for_ent(raw_pos, ent);
            } else {
                let delta = match group_snap_delta {
                    Some(d) => d,
                    None => {
                        let snapped_p = snap_pos_for_ent(raw_pos, ent);
                        let d = snapped_p - raw_pos;
                        group_snap_delta = Some(d);
                        d
                    }
                };
                ent.pos = raw_pos + delta;
            }
            if ent.is_hole {
                ent.pos.y = 0.0;
            }
            ent.set_rot_quat(new_q);
            if ent.is_door && ent.door_type == DoorType::Slide {
                let sd = Vec3::from_array(ent.slide_dir);
                if sd.length_squared() > 1e-4 {
                    ent.slide_dir = (dq * sd).normalize_or_zero().to_array();
                }
            }
            if ent.is_portal {
                ent.portal_normal = (dq * ent.portal_normal_vec3()).normalize_or_zero().to_array();
                ent.portal_up = (dq * ent.portal_up_vec3()).normalize_or_zero().to_array();
                portal_uids.push((ent.uid.clone(), ent.portal_target_uid.clone()));
            }
            if ent.is_axis_aligned() && !ent.is_identity_rot() {
                ent.bake_orthogonal_rot_to_identity();
            }
            if let Some(se) = self.scene.get_entity_by_uid_mut(&ent.uid) {
                se.update_from_snapshot(&ent.to_snapshot());
            }
            after_states.insert(ent.uid.clone(), ent.to_snapshot());
        }

        let uid_set: HashSet<String> = sel_ents.iter().map(|e| e.uid.clone()).collect();
        for (puid, partner_opt) in portal_uids {
            if partner_opt.as_ref().map_or(false, |pu| uid_set.contains(pu)) {
                continue;
            }
            if let Some((partner, pb, pa)) = sync_portal_partner_geometry(&mut self.scene, &puid) {
                before_states.insert(partner.uid.clone(), pb);
                after_states.insert(partner.uid.clone(), pa);
            }
        }
        self.scene.push_modification(&before_states, &after_states);
        self.scene.rebuild_spatial_grid();
    }

    fn apply_rotate_selection(&mut self, active_sub: u8, uids: &[String], axis: usize) {
        let has_rot = uids.iter().any(|u| {
            self.scene
                .get_entity_by_uid(u)
                .map_or(false, |e| e.subspace == active_sub && !e.is_identity_rot())
        });
        if has_rot {
            let delta_deg = if axis == 1 { -90.0 } else { 90.0 };
            self.apply_free_rotate_selection(active_sub, uids, axis, delta_deg);
            return;
        }
        let mut min_p = Vec3::splat(f32::INFINITY);
        let mut max_p = Vec3::splat(f32::NEG_INFINITY);
        let mut has_active = false;
        let mut sel_ents = Vec::new();
        for u in uids {
            if let Some(e) = self.scene.get_entity_by_uid(u) {
                if e.subspace == active_sub {
                    if e.is_hole && axis != 1 {
                        return;
                    }
                    min_p = min_p.min(e.pos);
                    max_p = max_p.max(e.pos);
                    has_active = true;
                    sel_ents.push(e.clone());
                }
            }
        }
        if !has_active {
            return;
        }
        let pivot = crate::math::snap_vec3((min_p + max_p) * 0.5, 0.01);
        let mut before_states: HashMap<String, EntitySnapshot> =
            sel_ents.iter().map(|e| (e.uid.clone(), e.to_snapshot())).collect();

        let corners_s: [[i32; 3]; 8] = [
            [-1, 1, 1],
            [1, 1, 1],
            [1, -1, 1],
            [-1, -1, 1],
            [-1, 1, -1],
            [1, 1, -1],
            [1, -1, -1],
            [-1, -1, -1],
        ];
        let edges_idx: [(usize, usize); 12] = [
            (0, 1),
            (1, 2),
            (2, 3),
            (3, 0),
            (4, 5),
            (5, 6),
            (6, 7),
            (7, 4),
            (0, 4),
            (1, 5),
            (2, 6),
            (3, 7),
        ];

        let sel_count = sel_ents.len();
        let mut group_poly_snap_delta: Option<Vec3> = None;
        let mut portal_uids = Vec::new();
        let mut after_states = HashMap::new();
        for ent in &mut sel_ents {
            if ent.is_portal {
                let n = ent.portal_normal_vec3();
                let u = ent.portal_up_vec3();
                let rot_v = |v: Vec3, ax: usize| -> [f32; 3] {
                    if ax == 1 {
                        [v.z, v.y, -v.x]
                    } else if ax == 0 {
                        [v.x, -v.z, v.y]
                    } else {
                        [-v.y, v.x, v.z]
                    }
                };
                ent.portal_normal = rot_v(n, axis);
                ent.portal_up = rot_v(u, axis);
                portal_uids.push((ent.uid.clone(), ent.portal_target_uid.clone()));
            }
            let current_hinge_corners = if ent.is_door
                && ent.hinge_edge >= 0
                && (ent.hinge_edge as usize) < edges_idx.len()
            {
                Some(edges_idx[ent.hinge_edge as usize])
            } else {
                None
            };
            let rel_pos = ent.pos - pivot;
            let mut new_rel = rel_pos;
            let mut new_scale = ent.scale;
            let new_slide;
            if axis == 1 {
                new_rel.x = rel_pos.z;
                new_rel.z = -rel_pos.x;
                new_scale.x = ent.scale.z;
                new_scale.z = ent.scale.x;
                new_slide = [ent.slide_dir[2], ent.slide_dir[1], -ent.slide_dir[0]];
            } else if axis == 0 {
                new_rel.y = -rel_pos.z;
                new_rel.z = rel_pos.y;
                new_scale.y = ent.scale.z;
                new_scale.z = ent.scale.y;
                new_slide = [ent.slide_dir[0], -ent.slide_dir[2], ent.slide_dir[1]];
            } else {
                new_rel.x = -rel_pos.y;
                new_rel.y = rel_pos.x;
                new_scale.x = ent.scale.y;
                new_scale.y = ent.scale.x;
                new_slide = [-ent.slide_dir[1], ent.slide_dir[0], ent.slide_dir[2]];
            }
            if ent.is_poly() {
                ent.pos = pivot + new_rel;
                ent.slide_dir = new_slide;
                TextureUtils::rotate_entity_data(ent, axis, 1);
                let raw_p = ent.pos;
                if sel_count == 1 {
                    ent.pos = snap_points_nearest_vertex_to_grid(
                        raw_p,
                        ent.rot_quat(),
                        &ent.get_local_verts(),
                        0.01,
                    );
                } else {
                    let delta = match group_poly_snap_delta {
                        Some(d) => d,
                        None => {
                            let sp = snap_points_nearest_vertex_to_grid(
                                raw_p,
                                ent.rot_quat(),
                                &ent.get_local_verts(),
                                0.01,
                            );
                            let d = sp - raw_p;
                            group_poly_snap_delta = Some(d);
                            d
                        }
                    };
                    ent.pos = raw_p + delta;
                }
            } else {
                let (cp, cs) = snap_bounds_to_grid_3d(pivot + new_rel, new_scale, 0.01);
                ent.pos = cp;
                ent.scale = cs;
                ent.slide_dir = new_slide;
                TextureUtils::rotate_entity_data(ent, axis, 1);
            }

            if !ent.is_poly() {
            if let Some((c1, c2)) = current_hinge_corners {
                let transform_vec = |v: [i32; 3], ax: usize| -> [i32; 3] {
                    let mut nv = v;
                    if ax == 1 {
                        nv[0] = v[2];
                        nv[2] = -v[0];
                    } else if ax == 0 {
                        nv[1] = -v[2];
                        nv[2] = v[1];
                    } else if ax == 2 {
                        nv[0] = -v[1];
                        nv[1] = v[0];
                    }
                    nv
                };
                let nv1 = transform_vec(corners_s[c1], axis);
                let nv2 = transform_vec(corners_s[c2], axis);
                if let (Some(i1), Some(i2)) = (
                    corners_s.iter().position(|&c| c == nv1),
                    corners_s.iter().position(|&c| c == nv2),
                ) {
                    if let Some(ne) = edges_idx
                        .iter()
                        .position(|&e| e == (i1, i2) || e == (i2, i1))
                    {
                        ent.hinge_edge = ne as i32;
                    }
                }
            }
            }

            if let Some(se) = self.scene.get_entity_by_uid_mut(&ent.uid) {
                se.update_from_snapshot(&ent.to_snapshot());
            }
            after_states.insert(ent.uid.clone(), ent.to_snapshot());
        }

        let uid_set: HashSet<String> = sel_ents.iter().map(|e| e.uid.clone()).collect();
        for (puid, partner_opt) in portal_uids {
            if partner_opt.as_ref().map_or(false, |pu| uid_set.contains(pu)) {
                continue;
            }
            if let Some((partner, pb, pa)) = sync_portal_partner_geometry(&mut self.scene, &puid) {
                before_states.insert(partner.uid.clone(), pb);
                after_states.insert(partner.uid.clone(), pa);
            }
        }
        self.scene.push_modification(&before_states, &after_states);
        self.scene.rebuild_spatial_grid();
    }

    fn apply_mirror_selection(&mut self, active_sub: u8, uids: &[String], axis: usize) {
        let mut min_p = Vec3::splat(f32::INFINITY);
        let mut max_p = Vec3::splat(f32::NEG_INFINITY);
        let mut has_active = false;
        let mut sel_ents = Vec::new();
        for u in uids {
            if let Some(e) = self.scene.get_entity_by_uid(u) {
                if e.subspace == active_sub {
                    if e.is_hole {
                        return;
                    }
                    min_p = min_p.min(e.pos);
                    max_p = max_p.max(e.pos);
                    has_active = true;
                    sel_ents.push(e.clone());
                }
            }
        }
        if !has_active {
            return;
        }
        let pivot = crate::math::snap_vec3((min_p + max_p) * 0.5, 0.01);
        let mut before_states: HashMap<String, EntitySnapshot> =
            sel_ents.iter().map(|e| (e.uid.clone(), e.to_snapshot())).collect();

        let corners_s: [[i32; 3]; 8] = [
            [-1, 1, 1],
            [1, 1, 1],
            [1, -1, 1],
            [-1, -1, 1],
            [-1, 1, -1],
            [1, 1, -1],
            [1, -1, -1],
            [-1, -1, -1],
        ];
        let edges_idx: [(usize, usize); 12] = [
            (0, 1),
            (1, 2),
            (2, 3),
            (3, 0),
            (4, 5),
            (5, 6),
            (6, 7),
            (7, 4),
            (0, 4),
            (1, 5),
            (2, 6),
            (3, 7),
        ];

        let sel_count = sel_ents.len();
        let mut group_poly_snap_delta: Option<Vec3> = None;
        let mut portal_uids = Vec::new();
        let mut after_states = HashMap::new();
        for ent in &mut sel_ents {
            if ent.is_portal {
                ent.portal_normal[axis] = -ent.portal_normal[axis];
                ent.portal_up[axis] = -ent.portal_up[axis];
                portal_uids.push((ent.uid.clone(), ent.portal_target_uid.clone()));
            }
            let current_hinge_corners = if ent.is_door
                && ent.hinge_edge >= 0
                && (ent.hinge_edge as usize) < edges_idx.len()
            {
                Some(edges_idx[ent.hinge_edge as usize])
            } else {
                None
            };
            let mut new_pos = ent.pos;
            new_pos[axis] = 2.0 * pivot[axis] - ent.pos[axis];
            let is_id = ent.is_identity_rot();
            if is_id {
                if ent.is_poly() {
                    ent.pos = new_pos;
                    TextureUtils::mirror_entity_data(ent, axis);
                    let raw_p = ent.pos;
                    if sel_count == 1 {
                        ent.pos = snap_points_nearest_vertex_to_grid(
                            raw_p,
                            ent.rot_quat(),
                            &ent.get_local_verts(),
                            0.01,
                        );
                    } else {
                        let delta = match group_poly_snap_delta {
                            Some(d) => d,
                            None => {
                                let sp = snap_points_nearest_vertex_to_grid(
                                    raw_p,
                                    ent.rot_quat(),
                                    &ent.get_local_verts(),
                                    0.01,
                                );
                                let d = sp - raw_p;
                                group_poly_snap_delta = Some(d);
                                d
                            }
                        };
                        ent.pos = raw_p + delta;
                    }
                } else {
                    let (cp, cs) = snap_bounds_to_grid_3d(new_pos, ent.scale, 0.01);
                    ent.pos = cp;
                    ent.scale = cs;
                    TextureUtils::mirror_entity_data(ent, axis);
                }
            } else {
                let m = glam::Mat3::from_quat(ent.rot_quat());
                let mut cols = [m.x_axis, m.y_axis, m.z_axis];
                let mut max_c = -1.0f32;
                let mut flip_ax = 0usize;
                for (i, col) in cols.iter_mut().enumerate() {
                    if col[axis].abs() > max_c {
                        max_c = col[axis].abs();
                        flip_ax = i;
                    }
                    col[axis] = -col[axis];
                }
                cols[flip_ax] = -cols[flip_ax];
                let new_m = glam::Mat3::from_cols(cols[0], cols[1], cols[2]);
                let new_q = snap_quat_orthogonal(Quat::from_mat3(&new_m));
                ent.set_rot_quat(new_q);
                ent.pos = if ent.is_poly() {
                    new_pos
                } else {
                    snap_entity_nearest_vertex_to_grid(new_pos, ent.scale, new_q, 0.01)
                };
                TextureUtils::mirror_entity_data(ent, flip_ax);
                if ent.is_poly() {
                    let raw_p = ent.pos;
                    if sel_count == 1 {
                        ent.pos = snap_points_nearest_vertex_to_grid(
                            raw_p,
                            ent.rot_quat(),
                            &ent.get_local_verts(),
                            0.01,
                        );
                    } else {
                        let delta = match group_poly_snap_delta {
                            Some(d) => d,
                            None => {
                                let sp = snap_points_nearest_vertex_to_grid(
                                    raw_p,
                                    ent.rot_quat(),
                                    &ent.get_local_verts(),
                                    0.01,
                                );
                                let d = sp - raw_p;
                                group_poly_snap_delta = Some(d);
                                d
                            }
                        };
                        ent.pos = raw_p + delta;
                    }
                }
                if ent.is_axis_aligned() && !ent.is_identity_rot() {
                    ent.bake_orthogonal_rot_to_identity();
                }
            }
            ent.slide_dir[axis] = -ent.slide_dir[axis];

            if !ent.is_poly() {
            if let Some((c1, c2)) = current_hinge_corners {
                let mut v1 = corners_s[c1];
                let mut v2 = corners_s[c2];
                v1[axis] = -v1[axis];
                v2[axis] = -v2[axis];
                if let (Some(i1), Some(i2)) = (
                    corners_s.iter().position(|&c| c == v1),
                    corners_s.iter().position(|&c| c == v2),
                ) {
                    if let Some(ne) = edges_idx
                        .iter()
                        .position(|&e| e == (i1, i2) || e == (i2, i1))
                    {
                        ent.hinge_edge = ne as i32;
                    }
                }
            }
            }
            if let Some(se) = self.scene.get_entity_by_uid_mut(&ent.uid) {
                se.update_from_snapshot(&ent.to_snapshot());
            }
            after_states.insert(ent.uid.clone(), ent.to_snapshot());
        }

        let uid_set: HashSet<String> = sel_ents.iter().map(|e| e.uid.clone()).collect();
        for (puid, partner_opt) in portal_uids {
            if partner_opt.as_ref().map_or(false, |pu| uid_set.contains(pu)) {
                continue;
            }
            if let Some((partner, pb, pa)) = sync_portal_partner_geometry(&mut self.scene, &puid) {
                before_states.insert(partner.uid.clone(), pb);
                after_states.insert(partner.uid.clone(), pa);
            }
        }
        self.scene.push_modification(&before_states, &after_states);
        self.scene.rebuild_spatial_grid();
    }

    fn apply_merge_selection(&mut self, uids: &[String]) -> bool {
        let mut working: Vec<Entity> = uids
            .iter()
            .filter_map(|u| self.scene.get_entity_by_uid(u).cloned())
            .collect();
        if working.len() < 2 {
            return false;
        }
        let mut original_by_uid: HashMap<String, Entity> =
            working.iter().map(|e| (e.uid.clone(), e.clone())).collect();
        let mut added_final: Vec<Entity> = Vec::new();
        let mut removed_final: Vec<Entity> = Vec::new();
        let mut blocked_by_size = false;

        let mut merged_happened = true;
        while merged_happened {
            merged_happened = false;
            let count = working.len();
            if count < 2 {
                break;
            }
            'outer: for i in 0..count {
                for j in (i + 1)..count {
                    let ent1 = working[i].clone();
                    let ent2 = working[j].clone();
                    if ent1.is_hole
                        || ent2.is_hole
                        || ent1.is_portal
                        || ent2.is_portal
                        || ent1.is_poly()
                        || ent2.is_poly()
                        || ent1.subspace != ent2.subspace
                    {
                        continue;
                    }
                    let q1 = ent1.rot_quat();
                    let q2 = ent2.rot_quat();
                    if !crate::math::quat_is_identity(q1.inverse() * q2) {
                        continue;
                    }
                    let inv_q = q1.inverse();
                    let rel_pos2 = inv_q * (ent2.pos - ent1.pos);
                    let min1 = -ent1.scale * 0.5;
                    let max1 = ent1.scale * 0.5;
                    let min2 = rel_pos2 - ent2.scale * 0.5;
                    let max2 = rel_pos2 + ent2.scale * 0.5;
                    let union_min = min1.min(min2);
                    let union_max = max1.max(max2);
                    let union_size = union_max - union_min;
                    let v1 = ent1.scale.x * ent1.scale.y * ent1.scale.z;
                    let v2 = ent2.scale.x * ent2.scale.y * ent2.scale.z;
                    let union_vol = union_size.x * union_size.y * union_size.z;
                    let inter_min = min1.max(min2);
                    let inter_max = max1.min(max2);
                    let inter_size = (inter_max - inter_min).max(Vec3::ZERO);
                    let inter_vol = inter_size.x * inter_size.y * inter_size.z;
                    if (union_vol - (v1 + v2 - inter_vol)).abs() < 0.001 {
                        let local_center = (union_min + union_max) * 0.5;
                        let mut new_ent = if ent1.is_identity_rot() {
                            Entity::new(ent1.pos + local_center, union_size)
                        } else {
                            let cs = snap_vec3(union_size, 0.01).max(Vec3::splat(0.01));
                            let mut f = Entity::new(Vec3::ZERO, cs);
                            f.pos = snap_entity_nearest_vertex_to_grid(ent1.pos + q1 * local_center, cs, q1, 0.01);
                            f.scale = cs;
                            f.rot = ent1.rot;
                            f
                        };
                        if !new_ent.fits_in_max_sphere() {
                            blocked_by_size = true;
                            continue;
                        }
                        new_ent.subspace = ent1.subspace;
                        new_ent.group_id = ent1.group_id.clone();
                        new_ent.group_history = ent1.group_history.clone();
                        new_ent.faces_colors = ent1.faces_colors;
                        new_ent.faces_textures = ent1.faces_textures.clone();
                        new_ent.faces_tiling = ent1.faces_tiling;
                        new_ent.faces_uv_data = ent1.faces_uv_data.clone();
                        new_ent.faces_reflectivity = ent1.faces_reflectivity;
                        new_ent.density = ent1.density;

                        for old in [&ent1, &ent2] {
                            if let Some(orig) = original_by_uid.remove(&old.uid) {
                                removed_final.push(orig);
                            } else {
                                added_final.retain(|a| a.uid != old.uid);
                            }
                            self.scene.entities.retain(|e| e.uid != old.uid);
                            working.retain(|e| e.uid != old.uid);
                        }

                        self.scene.entities.push(new_ent.clone());
                        working.push(new_ent.clone());
                        added_final.push(new_ent);
                        merged_happened = true;
                        break 'outer;
                    }
                }
            }
        }
        if !added_final.is_empty() || !removed_final.is_empty() {
            self.scene
                .push_transaction(&added_final, &removed_final, &[]);
            self.scene.rebuild_spatial_grid();
            false
        } else {
            blocked_by_size
        }
    }

    fn apply_toggle_group(&mut self, uids: &[String]) {
        let selected: Vec<Entity> = uids
            .iter()
            .filter_map(|u| self.scene.get_entity_by_uid(u).cloned())
            .collect();
        if selected.is_empty() {
            return;
        }
        let before_states: HashMap<String, EntitySnapshot> =
            selected.iter().map(|e| (e.uid.clone(), e.to_snapshot())).collect();
        let first_grp = selected[0].group_id.clone();
        let is_single_grp = first_grp.is_some() && selected.iter().all(|e| e.group_id == first_grp);
        let should_ungroup = if let Some(ref gid) = first_grp {
            if is_single_grp {
                let all_members_count = self
                    .scene
                    .entities
                    .iter()
                    .filter(|e| e.group_id.as_ref() == Some(gid))
                    .count();
                selected.len() == all_members_count
            } else {
                false
            }
        } else {
            false
        };

        let mut after_states = HashMap::new();
        if should_ungroup {
            for ent in &selected {
                if let Some(se) = self.scene.get_entity_by_uid_mut(&ent.uid) {
                    se.group_id = se.group_history.pop();
                    after_states.insert(se.uid.clone(), se.to_snapshot());
                }
            }
        } else {
            let new_gid = uuid::Uuid::new_v4().simple().to_string();
            for ent in &selected {
                if let Some(se) = self.scene.get_entity_by_uid_mut(&ent.uid) {
                    if let Some(cur) = se.group_id.clone() {
                        se.group_history.push(cur);
                    }
                    se.group_id = Some(new_gid.clone());
                    after_states.insert(se.uid.clone(), se.to_snapshot());
                }
            }
        }
        self.scene.push_modification(&before_states, &after_states);
    }
}

impl ServerCore {
    pub fn set_world_game_mode_by(
        &mut self,
        creative_mode: bool,
        by_nickname: &str,
        transport: &mut TransportServer,
    ) {
        if self.creative_mode == creative_mode {
            return;
        }
        self.creative_mode = creative_mode;
        let mut follow_cids = Vec::new();
        let mut indep_cids = Vec::new();
        let mut disabled_cids = Vec::new();
        for (&cid, p) in &mut self.online_players {
            if !p.info.role.is_admin() {
                p.personal_creative = None;
                p.state.is_creative = creative_mode;
                follow_cids.push(cid);
                if !creative_mode {
                    disabled_cids.push(cid);
                }
            } else if p.personal_creative.is_none() {
                p.state.is_creative = creative_mode;
                follow_cids.push(cid);
                if !creative_mode {
                    disabled_cids.push(cid);
                }
            } else {
                indep_cids.push(cid);
            }
        }
        for cid in &disabled_cids {
            self.rollback_live_edits_for(*cid, transport);
        }
        if !disabled_cids.is_empty() {
            self.ensure_all_portals_paired_and_broadcast(transport);
            let disabled_set: HashSet<u64> = disabled_cids.into_iter().collect();
            let prev_len = self.locks.len();
            self.locks.retain(|_, owner| !disabled_set.contains(owner));
            if self.locks.len() != prev_len {
                let locks_vec: Vec<(String, u64)> =
                    self.locks.iter().map(|(u, &c)| (u.clone(), c)).collect();
                if let Ok(b) = encode_server_msg(&ServerMsg::LocksUpdated { locks: locks_vec }) {
                    self.broadcast_online(None, CHANNEL_RELIABLE_ORDERED, b, transport);
                }
            }
        }
        self.update_ping_snapshot();
        transport.sync_eos_session_meta();
        if !follow_cids.is_empty() {
            if let Ok(b) = encode_server_msg(&ServerMsg::GameModeChanged {
                creative_mode,
                by_nickname: by_nickname.to_string(),
            }) {
                transport.send_to_clients(follow_cids.iter(), None, CHANNEL_RELIABLE_ORDERED, b);
            }
        }
        if !indep_cids.is_empty() {
            if let Ok(b) = encode_server_msg(&ServerMsg::WorldModeUpdated {
                creative_mode,
                by_nickname: by_nickname.to_string(),
            }) {
                transport.send_to_clients(indep_cids.iter(), None, CHANNEL_RELIABLE_ORDERED, b);
            }
        }
    }

    pub fn console_set_game_mode(&mut self, creative: bool, transport: &mut TransportServer) {
        self.set_world_game_mode_by(creative, "Server", transport);
    }

    pub fn console_set_sun_in_subspace(
        &mut self,
        subspace: u8,
        sun_time: Option<f32>,
        sun_tilt: Option<f32>,
        sun_rot_y: Option<f32>,
        sun_speed: Option<f32>,
        transport: &mut TransportServer,
    ) {
        let sub = subspace.min(9);
        let env = &mut self.subspace_envs[sub as usize];
        if let Some(t) = sun_time {
            env.sun_time = t.rem_euclid(360.0);
        }
        if let Some(tl) = sun_tilt {
            env.sun_tilt = tl.clamp(-89.0, 89.0);
        }
        if let Some(r) = sun_rot_y {
            env.sun_rotation = r.rem_euclid(360.0);
        }
        if let Some(s) = sun_speed {
            env.sun_speed = s.clamp(-25.0, 25.0);
        }
        env.clamp_fields();
        let copy_env = *env;
        if sub == 0 {
            self.sun_angle_time = copy_env.sun_time;
            self.sun_angle_tilt = copy_env.sun_tilt;
            self.sun_rotation_y = copy_env.sun_rotation;
            self.sun_speed = copy_env.sun_speed;
            for s in 1..10 {
                if !self.subspace_envs_customized[s] {
                    self.subspace_envs[s] = copy_env;
                }
            }
            let envs: [NetSubspaceEnv; 10] =
                std::array::from_fn(|i| NetSubspaceEnv::from(self.subspace_envs[i]));
            if let Ok(b) = encode_server_msg(&ServerMsg::AllSubspaceSunsUpdated { envs }) {
                self.broadcast_online(None, CHANNEL_RELIABLE_ORDERED, b, transport);
            }
        } else {
            self.subspace_envs_customized[sub as usize] = true;
            let mask = self.subspace_customized_mask_u16();
            if let Ok(b) = encode_server_msg(&ServerMsg::SubspaceCustomizedMask { mask }) {
                self.broadcast_online(None, CHANNEL_RELIABLE_ORDERED, b, transport);
            }
            if let Ok(b) = encode_server_msg(&ServerMsg::SubspaceSunUpdated {
                subspace: sub,
                sun_angle_time: copy_env.sun_time,
                sun_angle_tilt: copy_env.sun_tilt,
                sun_rotation_y: copy_env.sun_rotation,
                sun_speed: copy_env.sun_speed,
            }) {
                self.broadcast_online(None, CHANNEL_RELIABLE_ORDERED, b, transport);
            }
        }
    }

    pub fn console_set_admin_by_nick(
        &mut self,
        raw_nick: &str,
        make_admin: bool,
        transport: &mut TransportServer,
    ) -> Result<String, String> {
        let nick = normalize_nick(raw_nick);
        if nick.is_empty() {
            return Err("Empty nickname".to_string());
        }
        let key = ServerPlayersDatabase::nick_key(&nick);
        let new_role = if make_admin {
            PlayerRole::Admin
        } else {
            PlayerRole::Player
        };

        if let Some(rec) = self.players_db.players.get_mut(&key) {
            rec.role = new_role;
        } else if make_admin {
            self.players_db.players.insert(
                key.clone(),
                ServerPlayerRecord {
                    nickname: nick.clone(),
                    password_verifier_hex: String::new(),
                    role: PlayerRole::Admin,
                    last_pos: self.spawn_pos,
                    last_yaw: self.spawn_yaw,
                    last_pitch: self.spawn_pitch,
                    last_subspace: self.spawn_subspace,
                },
            );
        } else {
            return Err(format!("Player '{}' not found in database", nick));
        }
        self.save_players_db();

        let mut updated_cid = None;
        let mut sync_personal_to_world = false;
        for (&cid, p) in &mut self.online_players {
            if p.nick_key == key {
                if p.info.role == PlayerRole::Owner && !make_admin {
                    return Err("Cannot demote server owner".to_string());
                }
                p.info.role = new_role;
                if !make_admin {
                    let prev_eff = p.personal_creative.unwrap_or(self.creative_mode);
                    p.personal_creative = None;
                    p.state.is_creative = self.creative_mode;
                    if prev_eff != self.creative_mode {
                        sync_personal_to_world = true;
                    }
                }
                updated_cid = Some(cid);
                break;
            }
        }
        if let Some(cid) = updated_cid {
            if let Ok(b) = encode_server_msg(&ServerMsg::PlayerRoleChanged {
                client_id: cid,
                new_role,
            }) {
                self.broadcast_online(None, CHANNEL_RELIABLE_ORDERED, b, transport);
            }
            if sync_personal_to_world {
                if !self.creative_mode {
                    self.rollback_live_edits_for(cid, transport);
                    self.ensure_all_portals_paired_and_broadcast(transport);
                    let had_locks = self.locks.values().any(|&owner| owner == cid);
                    if had_locks {
                        self.locks.retain(|_, &mut owner| owner != cid);
                        let locks_vec: Vec<(String, u64)> =
                            self.locks.iter().map(|(u, &c)| (u.clone(), c)).collect();
                        if let Ok(b) =
                            encode_server_msg(&ServerMsg::LocksUpdated { locks: locks_vec })
                        {
                            self.broadcast_online(None, CHANNEL_RELIABLE_ORDERED, b, transport);
                        }
                    }
                }
                if let Ok(b) = encode_server_msg(&ServerMsg::PersonalGameModeChanged {
                    creative_mode: self.creative_mode,
                }) {
                    transport.send_message(cid, CHANNEL_RELIABLE_ORDERED, b);
                }
            }
        }
        Ok(nick)
    }

    pub fn console_kick(
        &mut self,
        target: &str,
        reason: &str,
        transport: &mut TransportServer,
    ) -> Result<String, String> {
        let found = if let Ok(id) = target.trim().parse::<u64>() {
            self.online_players.get(&id).map(|p| (id, p.info.nickname.clone()))
        } else {
            let k = ServerPlayersDatabase::nick_key(target);
            self.online_players
                .iter()
                .find(|(_, p)| p.nick_key == k)
                .map(|(&cid, p)| (cid, p.info.nickname.clone()))
        };
        let Some((cid, nick)) = found else {
            return Err(format!("Online player '{}' not found", target));
        };
        if let Ok(b) = encode_server_msg(&ServerMsg::Kicked {
            reason: reason.to_string(),
        }) {
            transport.send_message(cid, CHANNEL_RELIABLE_ORDERED, b);
            transport.flush();
        }
        transport.disconnect_client(cid);
        self.on_client_disconnected(cid, transport);
        Ok(nick)
    }

    pub fn console_player_stats(&self, transport: &TransportServer) -> Vec<String> {
        let mut out = Vec::new();
        let mut list: Vec<&OnlinePlayer> = self.online_players.values().collect();
        list.sort_by_key(|p| p.client_id);
        for p in list {
            let role_s = match p.info.role {
                PlayerRole::Owner => "Owner",
                PlayerRole::Admin => "Admin",
                PlayerRole::Player => "Player",
            };
            let mode_s = if self.player_effective_creative(p) {
                "Creative"
            } else {
                "Adventure"
            };
            let ping = transport.rtt_ms(p.client_id);
            out.push(format!(
                "ID:{} | {} | {} | {} | Sub:#{} | Pos:({:.2}, {:.2}, {:.2}) | Ping:{}ms",
                p.client_id,
                p.info.nickname,
                role_s,
                mode_s,
                p.state.subspace,
                p.state.eye_pos[0],
                p.state.eye_pos[1],
                p.state.eye_pos[2],
                ping
            ));
        }
        out
    }

    pub fn console_update_meta(&mut self, name: Option<String>, password_plain: Option<String>) {
        if let Some(n) = name {
            self.server_name = n.clone();
            if let Ok(mut g) = self.ping_info.write() {
                g.server_name = n;
            }
        }
        if let Some(p) = password_plain {
            self.server_password_verifier = derive_server_password_verifier(&p);
            if let Ok(mut g) = self.ping_info.write() {
                g.has_password = !p.is_empty();
            }
        }
    }
}

fn sanitize_net_appearance(appearance: &mut NetAppearance) -> bool {
    for i in 0..3 {
        if !appearance.primary_color[i].is_finite()
            || !appearance.secondary_color[i].is_finite()
            || !appearance.accent_color[i].is_finite()
            || !appearance.visor_color[i].is_finite()
        {
            return false;
        }
        appearance.primary_color[i] = appearance.primary_color[i].clamp(0.0, 1.0);
        appearance.secondary_color[i] = appearance.secondary_color[i].clamp(0.0, 1.0);
        appearance.accent_color[i] = appearance.accent_color[i].clamp(0.0, 1.0);
        appearance.visor_color[i] = appearance.visor_color[i].clamp(0.0, 1.0);
    }
    appearance.primary_color[3] = 1.0;
    appearance.secondary_color[3] = 1.0;
    appearance.accent_color[3] = 1.0;
    appearance.visor_color[3] = 1.0;
    if !appearance.accent_emission.is_finite()
        || !appearance.muzzle_length.is_finite()
        || !appearance.ear_size.is_finite()
        || !appearance.tail_size.is_finite()
    {
        return false;
    }
    appearance.accent_emission = appearance.accent_emission.clamp(0.0, 1.5);
    appearance.model_type = if appearance.model_type == 1 { 1 } else { 0 };
    appearance.fur_pattern = appearance.fur_pattern.min(3);
    appearance.muzzle_length = appearance.muzzle_length.clamp(0.0, 1.5);
    appearance.ear_size = appearance.ear_size.clamp(0.4, 2.1);
    appearance.tail_size = appearance.tail_size.clamp(0.25, 2.1);
    true
}

pub fn normalize_nick(raw: &str) -> String {
    let mut clean_nick = String::new();
    for ch in raw.trim().chars().filter(|c| !c.is_control()) {
        clean_nick.push(ch);
        if !crate::render::fits_in_nameplate(
            &clean_nick,
            crate::render::NAMEPLATE_BASE_FONT_SIZE,
            crate::render::NAMEPLATE_MAX_LINES,
        ) {
            clean_nick.pop();
            break;
        }
    }
    clean_nick.trim().to_string()
}

pub struct ServerHostHandle {
    pub local_client_id: u64,
    pub bind_addr: SocketAddr,
    pub eos_room_code: Option<String>,
    pub server_name: String,
    pub owner_nickname: String,
    pub shared_players_db: Arc<RwLock<ServerPlayersDatabase>>,
    pub diag: Arc<RwLock<ServerTransportDiag>>,
    cmd_tx: Sender<ServerControlCmd>,
    local_rx: Receiver<Vec<u8>>,
    running: Arc<AtomicBool>,
    join_handle: Option<thread::JoinHandle<()>>,
}

impl ServerHostHandle {
    pub fn start_with_media(
        cfg: ServerHostConfig,
        initial_entities: Vec<Entity>,
        initial_textures: HashMap<String, Vec<u8>>,
        initial_media_files: HashMap<String, PathBuf>,
    ) -> Result<Self, String> {
        let ping_info = Arc::new(RwLock::new(ServerPingInfo {
            server_name: cfg.server_name.clone(),
            protocol_version: PROTOCOL_VERSION,
            players_online: 1,
            max_players: cfg.max_players,
            creative_mode: cfg.creative_mode,
            has_password: !cfg.password_plain.is_empty(),
            client_nonce: 0,
        }));
        let shared_players_db = Arc::new(RwLock::new(cfg.initial_players_db.clone()));

        let mut transport = if let Some(ref eos_opts) = cfg.eos_options {
            TransportServer::bind_eos(cfg.max_players, Arc::clone(&ping_info), eos_opts)?
        } else {
            TransportServer::bind(cfg.bind_addr, cfg.max_players, Arc::clone(&ping_info))?
        };
        let actual_addr = transport.local_addr().unwrap_or(cfg.bind_addr);
        let eos_room_code = transport.eos_room_code();
        let diag = Arc::clone(&transport.diag);
        let local_cid = transport.register_local_host_client();
        let mut core = ServerCore::new(
            &cfg,
            initial_entities,
            initial_textures,
            Arc::clone(&ping_info),
            Arc::clone(&shared_players_db),
        );
        core.media_files = initial_media_files;

        let (cmd_tx, cmd_rx) = unbounded::<ServerControlCmd>();
        let (local_tx, local_rx) = unbounded::<Vec<u8>>();

        let owner_appearance = NetAppearance::from(&cfg.owner_appearance);
        let owner_nick = normalize_nick(&cfg.owner_nickname);
        let owner_ver = cfg.owner_verifier;
        core.register_pending_client(local_cid, [0u8; 32], true);
        if let Ok(login_bytes) = crate::net::protocol::encode_client_msg(&ClientMsg::AuthLogin {
            protocol_version: PROTOCOL_VERSION,
            server_password_proof: [0u8; 32],
            nickname: owner_nick,
            player_password_proof: [0u8; 32],
            initial_verifier: owner_ver,
            appearance: owner_appearance,
        }) {
            core.handle_raw_client_message(local_cid, &login_bytes, &mut transport);
        }
        for m in transport.drain_to_local_client() {
            let _ = local_tx.send(m);
        }

        let running = Arc::new(AtomicBool::new(true));
        let run_clone = Arc::clone(&running);
        let owner_nickname = normalize_nick(&cfg.owner_nickname);
        let server_name = cfg.server_name.clone();

        let join_handle = thread::Builder::new()
            .name("anterio_server".to_string())
            .spawn(move || {
                let _timer_guard = HighResTimerGuard::new();
                let mut last_tick = Instant::now();
                let mut last_state_bcast = Instant::now();
                let mut connected_remote_ids: Vec<u64> = Vec::new();

                while run_clone.load(Ordering::Relaxed) {
                    while let Ok(ctrl) = cmd_rx.try_recv() {
                        match ctrl {
                            ServerControlCmd::LocalClientMessage(bytes) => {
                                transport.push_from_local_client(bytes);
                            }
                            ServerControlCmd::RegisterHostMediaFile { tex_key, path } => {
                                core.media_files.insert(tex_key.clone(), path);
                                core.notify_media_ready(&tex_key, Some(local_cid), &mut transport);
                            }
                            ServerControlCmd::RegisterHostMediaBytes { tex_key, raw_bytes } => {
                                if !raw_bytes.is_empty()
                                    && raw_bytes.len() <= MAX_NET_TEXTURE_BYTES * 32
                                {
                                    core.textures.insert(tex_key.clone(), raw_bytes);
                                    core.notify_media_ready(
                                        &tex_key,
                                        Some(local_cid),
                                        &mut transport,
                                    );
                                }
                            }
                            ServerControlCmd::SetSubspaceEnvsWithMask(mut envs, customized) => {
                                for e in &mut envs {
                                    e.clamp_fields();
                                }
                                core.subspace_envs = envs;
                                core.subspace_envs_customized = customized;
                                core.sun_angle_time = envs[0].sun_time;
                                core.sun_angle_tilt = envs[0].sun_tilt;
                                core.sun_rotation_y = envs[0].sun_rotation;
                                core.sun_speed = envs[0].sun_speed;
                                let net_envs: [NetSubspaceEnv; 10] =
                                    std::array::from_fn(|i| NetSubspaceEnv::from(envs[i]));
                                if let Ok(b) = encode_server_msg(&ServerMsg::AllSubspaceSunsUpdated {
                                    envs: net_envs,
                                }) {
                                    core.broadcast_online(
                                        None,
                                        CHANNEL_RELIABLE_ORDERED,
                                        b,
                                        &mut transport,
                                    );
                                }
                                let mask = core.subspace_customized_mask_u16();
                                if let Ok(b) = encode_server_msg(&ServerMsg::SubspaceCustomizedMask { mask }) {
                                    core.broadcast_online(
                                        None,
                                        CHANNEL_RELIABLE_ORDERED,
                                        b,
                                        &mut transport,
                                    );
                                }
                            }
                            ServerControlCmd::SetWorldArchivePath(new_path) => {
                                core.world_archive_path = new_path;
                                core.flush_online_positions_to_db();
                                core.last_saved_players_db = core.players_db.clone();
                            }
                            ServerControlCmd::SyncPlayersDb(reply) => {
                                core.flush_online_positions_to_db();
                                let _ = reply.send(core.players_db.clone());
                            }
                            ServerControlCmd::Shutdown => {
                                if let Ok(b) = encode_server_msg(&ServerMsg::ServerClosing) {
                                    core.broadcast_online(
                                        Some(local_cid),
                                        CHANNEL_RELIABLE_ORDERED,
                                        b,
                                        &mut transport,
                                    );
                                    transport.flush();
                                }
                                core.flush_online_positions_to_db();
                                core.save_players_db();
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
                                if !connected_remote_ids.contains(&client_id) {
                                    connected_remote_ids.push(client_id);
                                }
                            }
                            TransportEvent::ClientDisconnected { client_id } => {
                                connected_remote_ids.retain(|&id| id != client_id);
                                core.on_client_disconnected(client_id, &mut transport);
                            }
                        }
                    }

                    for m in transport.receive_messages(local_cid, CHANNEL_RELIABLE_ORDERED) {
                        core.handle_raw_client_message(local_cid, &m, &mut transport);
                    }
                    let remote_ids = connected_remote_ids.clone();
                    for cid in remote_ids {
                        for m in transport.receive_messages(cid, CHANNEL_RELIABLE_ORDERED) {
                            core.handle_raw_client_message(cid, &m, &mut transport);
                        }
                        for m in transport.receive_messages(cid, CHANNEL_UNRELIABLE) {
                            core.handle_raw_client_message(cid, &m, &mut transport);
                        }
                    }

                    core.step_simulation(dt, &mut transport);
                    if last_state_bcast.elapsed() >= Duration::from_millis(16) {
                        last_state_bcast = Instant::now();
                        core.broadcast_player_states(&mut transport);
                    }

                    transport.flush();
                    for m in transport.drain_to_local_client() {
                        let _ = local_tx.send(m);
                    }

                    thread::sleep(Duration::from_millis(2));
                }

                core.flush_online_positions_to_db();
                core.save_players_db();
                transport.shutdown_backend();
            })
            .map_err(|e| format!("Failed to spawn server thread: {}", e))?;

        Ok(Self {
            local_client_id: local_cid,
            owner_nickname,
            bind_addr: actual_addr,
            eos_room_code,
            server_name,
            shared_players_db,
            diag,
            cmd_tx,
            local_rx,
            running,
            join_handle: Some(join_handle),
        })
    }

    pub fn send_local_msg(&self, msg: &ClientMsg) {
        if let Ok(bytes) = crate::net::protocol::encode_client_msg(msg) {
            let _ = self.cmd_tx.send(ServerControlCmd::LocalClientMessage(bytes));
        }
    }

    pub fn register_host_media_file(&self, tex_key: String, path: PathBuf) {
        let _ = self
            .cmd_tx
            .send(ServerControlCmd::RegisterHostMediaFile { tex_key, path });
    }

    pub fn register_host_media_bytes(&self, tex_key: String, raw_bytes: Vec<u8>) {
        let _ = self
            .cmd_tx
            .send(ServerControlCmd::RegisterHostMediaBytes { tex_key, raw_bytes });
    }

    pub fn poll_local_msgs(&self) -> Vec<ServerMsg> {
        let mut out = Vec::new();
        while let Ok(bytes) = self.local_rx.try_recv() {
            if let Ok(msg) = crate::net::protocol::decode_server_msg(&bytes) {
                out.push(msg);
            }
        }
        out
    }

    pub fn snapshot_players_db(&self) -> ServerPlayersDatabase {
        if self.running.load(Ordering::Relaxed) {
            let (tx, rx) = unbounded();
            if self.cmd_tx.send(ServerControlCmd::SyncPlayersDb(tx)).is_ok() {
                if let Ok(db) = rx.recv_timeout(Duration::from_secs(1)) {
                    return db;
                }
            }
        }
        self.shared_players_db.read().unwrap().clone()
    }

    pub fn set_world_archive_path(&self, new_path: Option<String>) {
        let _ = self
            .cmd_tx
            .send(ServerControlCmd::SetWorldArchivePath(new_path));
    }

    pub fn set_subspace_envs_with_custom(&self, envs: [SubspaceEnv; 10], customized: [bool; 10]) {
        let _ = self
            .cmd_tx
            .send(ServerControlCmd::SetSubspaceEnvsWithMask(envs, customized));
    }

    pub fn diag_snapshot(&self) -> ServerTransportDiag {
        self.diag.read().unwrap().clone()
    }

    pub fn shutdown(&mut self) {
        if self.cmd_tx.send(ServerControlCmd::Shutdown).is_err() {
            self.running.store(false, Ordering::Relaxed);
        }
        if let Some(h) = self.join_handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for ServerHostHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}