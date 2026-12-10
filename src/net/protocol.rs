use bincode::{Decode, Encode};
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{Read, Write};

use crate::render::{FurPattern, PlayerAppearance, PlayerModelType};
use crate::scene::{DoorType, Entity, EntitySnapshot, PolyFace, PolyhedronData, UvData};

pub const PROTOCOL_VERSION: u32 = 5;
pub const DEFAULT_SERVER_PORT: u16 = 27015;
pub const DEFAULT_MAX_PLAYERS: u16 = 32;
pub const MAX_NET_TEXTURE_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_PACKET_BYTES: usize = 32 * 1024 * 1024;

pub const CHANNEL_RELIABLE_ORDERED: u8 = 0;
pub const CHANNEL_UNRELIABLE: u8 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Encode, Decode)]
pub enum PlayerRole {
    Owner,
    Admin,
    Player,
}

impl PlayerRole {
    #[inline]
    pub fn is_admin(self) -> bool {
        matches!(self, PlayerRole::Owner | PlayerRole::Admin)
    }
}

#[derive(Debug, Clone, Encode, Decode, PartialEq)]
pub struct NetUvData {
    pub off: [f32; 2],
    pub scl: [f32; 2],
    pub rot: i32,
    pub angle: f32,
    pub fliph: bool,
    pub flipv: bool,
}

impl From<&UvData> for NetUvData {
    fn from(u: &UvData) -> Self {
        Self {
            off: u.off,
            scl: u.scl,
            rot: u.rot,
            angle: u.angle,
            fliph: u.fliph,
            flipv: u.flipv,
        }
    }
}

impl From<&NetUvData> for UvData {
    fn from(u: &NetUvData) -> Self {
        Self {
            off: u.off,
            scl: u.scl,
            rot: u.rot,
            angle: u.angle,
            fliph: u.fliph,
            flipv: u.flipv,
        }
    }
}

#[derive(Debug, Clone, Encode, Decode, PartialEq)]
pub struct NetPolyFace {
    pub indices: Vec<u16>,
    pub normal: [f32; 3],
    pub color: [f32; 6],
    pub texture: Option<String>,
    pub uv_data: NetUvData,
    pub tiling: bool,
    pub reflectivity: f32,
    pub uv_origin: [f32; 3],
    pub uv_u: [f32; 3],
    pub uv_v: [f32; 3],
}

#[derive(Debug, Clone, Encode, Decode, PartialEq)]
pub struct NetPolyhedronData {
    pub verts: Vec<[f32; 3]>,
    pub faces: Vec<NetPolyFace>,
}

impl From<&PolyhedronData> for NetPolyhedronData {
    fn from(p: &PolyhedronData) -> Self {
        Self {
            verts: p.verts.clone(),
            faces: p
                .faces
                .iter()
                .map(|f| NetPolyFace {
                    indices: f.indices.clone(),
                    normal: f.normal,
                    color: f.color,
                    texture: f.texture.clone(),
                    uv_data: NetUvData::from(&f.uv_data),
                    tiling: f.tiling,
                    reflectivity: f.reflectivity,
                    uv_origin: f.uv_origin,
                    uv_u: f.uv_u,
                    uv_v: f.uv_v,
                })
                .collect(),
        }
    }
}

impl From<&NetPolyhedronData> for PolyhedronData {
    fn from(p: &NetPolyhedronData) -> Self {
        Self {
            verts: p.verts.clone(),
            faces: p
                .faces
                .iter()
                .map(|f| PolyFace {
                    indices: f.indices.clone(),
                    normal: f.normal,
                    color: f.color,
                    texture: f.texture.clone(),
                    uv_data: UvData::from(&f.uv_data),
                    tiling: f.tiling,
                    reflectivity: f.reflectivity,
                    uv_origin: f.uv_origin,
                    uv_u: f.uv_u,
                    uv_v: f.uv_v,
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Encode, Decode, PartialEq)]
pub struct NetEntity {
    pub uid: String,
    pub pos: [f32; 3],
    pub scale: [f32; 3],
    pub rot: [f32; 4],
    pub subspace: u8,
    pub group_id: Option<String>,
    pub group_history: Vec<String>,
    pub faces_colors: [[f32; 6]; 6],
    pub faces_textures: [Option<String>; 6],
    pub faces_uv_data: [NetUvData; 6],
    pub faces_tiling: [bool; 6],
    pub faces_reflectivity: [f32; 6],
    pub density: f32,
    pub is_door: bool,
    pub door_type: u8,
    pub door_open: bool,
    pub hinge_edge: i32,
    pub slide_dir: [f32; 3],
    pub is_hole: bool,
    pub is_portal: bool,
    pub portal_target_subspace: u8,
    pub portal_target_uid: Option<String>,
    pub portal_normal: [f32; 3],
    pub portal_up: [f32; 3],
    pub portal_bidirectional: bool,
    pub portal_is_primary: bool,
    pub video_volume: f32,
    pub poly: Option<NetPolyhedronData>,
}

impl NetEntity {
    pub fn from_entity(e: &Entity) -> Self {
        Self {
            uid: e.uid.clone(),
            pos: e.pos.to_array(),
            scale: e.scale.to_array(),
            rot: e.rot,
            subspace: e.subspace.min(9),
            group_id: e.group_id.clone(),
            group_history: e.group_history.clone(),
            faces_colors: e.faces_colors,
            faces_textures: e.faces_textures.clone(),
            faces_uv_data: std::array::from_fn(|i| NetUvData::from(&e.faces_uv_data[i])),
            faces_tiling: e.faces_tiling,
            faces_reflectivity: e.faces_reflectivity,
            density: e.density,
            is_door: e.is_door,
            door_type: match e.door_type {
                DoorType::Swing => 0,
                DoorType::Slide => 1,
            },
            door_open: e.door_open,
            hinge_edge: e.hinge_edge,
            slide_dir: e.slide_dir,
            is_hole: e.is_hole,
            is_portal: e.is_portal,
            portal_target_subspace: e.portal_target_subspace.min(9),
            portal_target_uid: e.portal_target_uid.clone(),
            portal_normal: e.portal_normal,
            portal_up: e.portal_up,
            portal_bidirectional: e.portal_bidirectional,
            portal_is_primary: e.portal_is_primary,
            video_volume: e.video_volume.clamp(0.0, 1.0),
            poly: e.poly.as_ref().map(NetPolyhedronData::from),
        }
    }

    pub fn to_entity(&self) -> Entity {
        let mut e = Entity::new(Vec3::from_array(self.pos), Vec3::from_array(self.scale));
        e.uid = self.uid.clone();
        e.pos = Vec3::from_array(self.pos);
        e.scale = Vec3::from_array(self.scale);
        e.rot = crate::math::canonical_quat(glam::Quat::from_array(self.rot)).to_array();
        e.subspace = self.subspace.min(9);
        e.group_id = self.group_id.clone();
        e.group_history = self.group_history.clone();
        e.faces_colors = self.faces_colors;
        e.faces_textures = self.faces_textures.clone();
        e.faces_uv_data = std::array::from_fn(|i| UvData::from(&self.faces_uv_data[i]));
        e.faces_tiling = self.faces_tiling;
        e.faces_reflectivity = self.faces_reflectivity;
        e.density = self.density;
        e.is_door = self.is_door;
        e.door_type = if self.door_type == 1 {
            DoorType::Slide
        } else {
            DoorType::Swing
        };
        e.door_open = self.door_open;
        e.hinge_edge = self.hinge_edge;
        e.slide_dir = self.slide_dir;
        e.is_hole = self.is_hole;
        e.is_portal = self.is_portal;
        e.portal_target_subspace = self.portal_target_subspace.min(9);
        e.portal_target_uid = self.portal_target_uid.clone();
        e.portal_normal = self.portal_normal;
        e.portal_up = self.portal_up;
        e.portal_bidirectional = self.portal_bidirectional;
        e.portal_is_primary = self.portal_is_primary;
        e.video_volume = if self.video_volume.is_finite() {
            self.video_volume.clamp(0.0, 1.0)
        } else {
            1.0
        };
        e.poly = self.poly.as_ref().map(PolyhedronData::from);
        e
    }

    pub fn to_snapshot(&self) -> EntitySnapshot {
        self.to_entity().to_snapshot()
    }
}

#[derive(Debug, Clone, Encode, Decode)]
pub struct NetAppearance {
    pub primary_color: [f32; 4],
    pub secondary_color: [f32; 4],
    pub accent_color: [f32; 4],
    pub visor_color: [f32; 4],
    pub accent_emission: f32,
    pub model_type: u8,
    pub fur_pattern: u8,
    pub muzzle_length: f32,
    pub ear_size: f32,
    pub tail_size: f32,
}

impl From<&PlayerAppearance> for NetAppearance {
    fn from(a: &PlayerAppearance) -> Self {
        Self {
            primary_color: a.primary_color,
            secondary_color: a.secondary_color,
            accent_color: a.accent_color,
            visor_color: a.visor_color,
            accent_emission: a.accent_emission,
            model_type: a.model_type.as_u8(),
            fur_pattern: a.fur_pattern.as_u8(),
            muzzle_length: a.muzzle_length,
            ear_size: a.ear_size,
            tail_size: a.tail_size,
        }
    }
}

impl From<&NetAppearance> for PlayerAppearance {
    fn from(a: &NetAppearance) -> Self {
        Self {
            primary_color: a.primary_color,
            secondary_color: a.secondary_color,
            accent_color: a.accent_color,
            visor_color: a.visor_color,
            accent_emission: a.accent_emission.clamp(0.0, 1.5),
            model_type: PlayerModelType::from_u8(a.model_type),
            fur_pattern: FurPattern::from_u8(a.fur_pattern),
            muzzle_length: a.muzzle_length.clamp(0.0, 1.5),
            ear_size: a.ear_size.clamp(0.4, 2.1),
            tail_size: a.tail_size.clamp(0.25, 2.1),
        }
    }
}

#[derive(Debug, Clone, Encode, Decode)]
pub struct RemotePlayerState {
    pub client_id: u64,
    pub eye_pos: [f32; 3],
    pub feet_y: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub player_height: f32,
    pub subspace: u8,
    pub is_creative: bool,
    pub is_grounded: bool,
    pub is_swimming: bool,
    pub crouch_t: f32,
    pub lantern_active: bool,
    pub teleport_epoch: u32,
    pub timestamp_ms: u64,
}

#[derive(Debug, Clone, Encode, Decode)]
pub struct RemotePlayerInfo {
    pub client_id: u64,
    pub nickname: String,
    pub role: PlayerRole,
    pub appearance: NetAppearance,
    pub ping_ms: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize, Encode, Decode)]
pub struct ServerPingInfo {
    pub server_name: String,
    pub protocol_version: u32,
    pub players_online: u16,
    pub max_players: u16,
    pub creative_mode: bool,
    pub has_password: bool,
    pub client_nonce: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Encode, Decode)]
pub struct NetSubspaceEnv {
    pub sun_angle_time: f32,
    pub sun_angle_tilt: f32,
    pub sun_rotation_y: f32,
    pub sun_speed: f32,
}

impl From<crate::config::SubspaceEnv> for NetSubspaceEnv {
    fn from(e: crate::config::SubspaceEnv) -> Self {
        Self {
            sun_angle_time: e.sun_time,
            sun_angle_tilt: e.sun_tilt,
            sun_rotation_y: e.sun_rotation,
            sun_speed: e.sun_speed,
        }
    }
}

impl From<NetSubspaceEnv> for crate::config::SubspaceEnv {
    fn from(e: NetSubspaceEnv) -> Self {
        let mut s = Self {
            sun_time: e.sun_angle_time,
            sun_tilt: e.sun_angle_tilt,
            sun_rotation: e.sun_rotation_y,
            sun_speed: e.sun_speed,
        };
        s.clamp_fields();
        s
    }
}

#[derive(Debug, Clone, Encode, Decode)]
pub struct WorldSnapshotData {
    pub entities: Vec<NetEntity>,
    pub textures: Vec<(String, Vec<u8>)>,
    pub sun_angle_time: f32,
    pub sun_angle_tilt: f32,
    pub sun_rotation_y: f32,
    pub sun_speed: f32,
    pub creative_mode: bool,
    pub fog_distance: f32,
    pub default_thickness: f32,
    pub players: Vec<RemotePlayerInfo>,
    pub player_states: Vec<RemotePlayerState>,
    pub locks: Vec<(String, u64)>,
    pub spawn_pos: [f32; 3],
    pub spawn_yaw: f32,
    pub spawn_pitch: f32,
    pub spawn_subspace: u8,
}

#[derive(Debug, Clone, Encode, Decode)]
pub enum AuthFailureReason {
    BadServerPassword,
    ProtocolMismatch { server_version: u32 },
    ServerFull,
    NicknameAlreadyOnline,
    WrongPlayerPassword,
    OldPasswordDidNotMatch,
    InvalidNickname,
}

#[derive(Debug, Clone, Encode, Decode)]
pub enum SceneToolCommand {
    CreateWall {
        subspace: u8,
        basis_origin: [f32; 3],
        basis_rot: [f32; 4],
        start: [f32; 3],
        end: [f32; 3],
        thickness: f32,
        build_normal: Option<[f32; 3]>,
        color: [f32; 6],
        texture: Option<String>,
        is_tiling: bool,
        density: f32,
        reflectivity: f32,
    },
    CreateBox {
        subspace: u8,
        pos: [f32; 3],
        scale: [f32; 3],
        rot: [f32; 4],
        color: [f32; 6],
        texture: Option<String>,
        is_tiling: bool,
        density: f32,
        reflectivity: f32,
    },
    CreateRoom {
        subspace: u8,
        center: [f32; 3],
        size: [f32; 3],
        rot: [f32; 4],
        thickness: f32,
        color: [f32; 6],
        texture: Option<String>,
        is_tiling: bool,
        density: f32,
        reflectivity: f32,
    },
    CreateStrip {
        subspace: u8,
        basis_origin: [f32; 3],
        basis_rot: [f32; 4],
        points: Vec<[f32; 3]>,
        strip_normal: [f32; 3],
        height: f32,
        thickness: f32,
        color: [f32; 6],
        texture: Option<String>,
        is_tiling: bool,
        density: f32,
        reflectivity: f32,
    },
    CreateCube {
        subspace: u8,
        center: [f32; 3],
        size: [f32; 3],
        rot: [f32; 4],
        color: [f32; 6],
        texture: Option<String>,
        is_tiling: bool,
        density: f32,
        reflectivity: f32,
        inherit_from_uid: Option<String>,
    },
    CubeCut {
        subspace: u8,
        center: [f32; 3],
        size: [f32; 3],
        rot: [f32; 4],
        target_uids: Option<Vec<String>>,
    },
    CreateGroundHole {
        subspace: u8,
        center: [f32; 3],
        size: [f32; 3],
    },
    CreatePolyhedron {
        subspace: u8,
        points: Vec<[f32; 3]>,
        fallback_normal: [f32; 3],
        thickness: f32,
        color: [f32; 6],
        texture: Option<String>,
        is_tiling: bool,
        density: f32,
        reflectivity: f32,
    },
    PolygonCut {
        subspace: u8,
        points: Vec<[f32; 3]>,
        normal: [f32; 3],
        target_uids: Vec<String>,
        alt_connected: bool,
        anchor_uid: Option<String>,
    },
    CreatePolygonGroundHole {
        subspace: u8,
        points: Vec<[f32; 3]>,
    },
    MultiCut {
        subspace: u8,
        p1: [f32; 3],
        p2: [f32; 3],
        normal: [f32; 3],
        target_uids: Vec<String>,
        alt_connected: bool,
        anchor_uid: Option<String>,
    },
    Slice {
        subspace: u8,
        slice_point: [f32; 3],
        slice_normal: [f32; 3],
        target_uids: Vec<String>,
        alt_connected: bool,
        anchor_uid: Option<String>,
    },
    Create4DPortalPair {
        subspace: u8,
        p1: [f32; 3],
        p2: [f32; 3],
        normal_hint: [f32; 3],
        basis_rot: [f32; 4],
        target_subspace: u8,
        viewer_pos: [f32; 3],
    },
    SetPortalEndpoint {
        portal_uid: String,
        is_from: bool,
        new_subspace: u8,
    },
    SetPortalLocalSubspace {
        portal_uid: String,
        new_subspace: u8,
    },
    ConvertPortalSameSubspace {
        portal_uid: String,
        same_subspace: u8,
    },
    SplitPortalToSubspaces {
        portal_uid: String,
    },
    SwapPortalSides {
        portal_uid: String,
    },
    TogglePortalBidirectional {
        portal_uid: String,
    },
    EnsurePortalPairLinked {
        portal_uid: String,
    },
    ConfigureDoor {
        master_uid: String,
        door_type: u8,
        hinge_edge: i32,
        slide_dir: [f32; 3],
    },
    RemoveDoor {
        target_uid: String,
    },
    FlipDoorState {
        target_uids: Vec<String>,
    },
    DeleteEntities {
        uids: Vec<String>,
        keep_single_local_partner: bool,
    },
    MoveEntities {
        subspace: u8,
        uids: Vec<String>,
        delta: [f32; 3],
        merge_kind: Option<String>,
    },
    ResizeEntities {
        subspace: u8,
        uids: Vec<String>,
        resize_axis: usize,
        resize_delta: f32,
        is_alt: bool,
    },
    RotateSelection {
        subspace: u8,
        uids: Vec<String>,
        axis: usize,
    },
    FreeRotateSelection {
        subspace: u8,
        uids: Vec<String>,
        axis: usize,
        delta_deg: f32,
    },
    MirrorSelection {
        subspace: u8,
        uids: Vec<String>,
        axis: usize,
    },
    MergeSelection {
        uids: Vec<String>,
    },
    ToggleGroup {
        uids: Vec<String>,
    },
    ApplyEntitySnapshots {
        snapshots: Vec<NetEntity>,
        record_undo: bool,
    },
    PasteEntities {
        entries: Vec<(NetEntity, bool, Option<String>)>,
        active_subspace: u8,
        hit_surf: Option<([f32; 3], [f32; 3])>,
        fallback_pos: [f32; 3],
        snap_unit: f32,
    },
    PunchLayersByHoles {
        subspace: u8,
        hole_uids: Vec<String>,
    },
}

#[derive(Debug, Clone, Encode, Decode)]
pub enum ClientMsg {
    AuthLogin {
        protocol_version: u32,
        server_password_proof: [u8; 32],
        nickname: String,
        player_password_proof: [u8; 32],
        initial_verifier: [u8; 32],
        appearance: NetAppearance,
    },
    AutoRotatePlayerPassword {
        old_password_proof: [u8; 32],
        new_verifier: [u8; 32],
    },
    ManualRotatePlayerPassword {
        old_password_proof: [u8; 32],
        new_verifier: [u8; 32],
        new_nickname: Option<String>,
    },
    UpdatePlayerState(RemotePlayerState),
    UpdateAppearance {
        appearance: NetAppearance,
    },
    SetEntityLocks {
        uids: Vec<String>,
        replace_all: bool,
        alt_anchor_uid: Option<String>,
    },
    ToolCommand(SceneToolCommand),
    TriggerDoor {
        ent_uid: String,
        door_smoothness: f32,
    },
    RequestUndo,
    RequestRedo,
    UploadTexture {
        tex_key: String,
        raw_bytes: Vec<u8>,
    },
    UploadMediaStart {
        tex_key: String,
        total_bytes: u64,
        is_video: bool,
    },
    UploadMediaChunk {
        tex_key: String,
        offset: u64,
        chunk: Vec<u8>,
    },
    UploadMediaFinish {
        tex_key: String,
    },
    MediaChunkAck {
        tex_key: String,
        received_bytes: u64,
    },
    RequestTexture {
        tex_key: String,
    },
    AdminSetGameMode {
        creative_mode: bool,
    },
    AdminSetSun {
        sun_angle_time: f32,
        sun_angle_tilt: f32,
        sun_rotation_y: f32,
        sun_speed: f32,
    },
    AdminSetSubspaceSun {
        subspace: u8,
        sun_angle_time: f32,
        sun_angle_tilt: f32,
        sun_rotation_y: f32,
        sun_speed: f32,
    },
    AdminSetPlayerRole {
        target_client_id: u64,
        make_admin: bool,
    },
    AdminKickPlayer {
        target_client_id: u64,
        reason: String,
    },
    ChatMessage {
        text: String,
    },
    RequestWorldResync,
    SetSelfGameMode {
        creative_mode: bool,
    },
}

#[derive(Debug, Clone, Encode, Decode)]
pub enum ServerMsg {
    AuthAccepted {
        your_client_id: u64,
        your_role: PlayerRole,
        compressed_world: Vec<u8>,
        server_name: String,
    },
    AuthRejected {
        reason: AuthFailureReason,
        auth_nonce: [u8; 32],
        can_try_auto_rotate: bool,
    },
    SceneDelta {
        author_client_id: u64,
        added: Vec<NetEntity>,
        removed_uids: Vec<String>,
        modified: Vec<NetEntity>,
        clear_selection_for_author: bool,
        sound_hint: Option<u8>,
    },
    LocksUpdated {
        locks: Vec<(String, u64)>,
    },
    DoorTriggered {
        ent_uid: String,
        author_client_id: u64,
        is_slide: bool,
    },
    PlayerJoined(RemotePlayerInfo, RemotePlayerState),
    PlayerLeft {
        client_id: u64,
        reason: String,
    },
    PlayerRoleChanged {
        client_id: u64,
        new_role: PlayerRole,
    },
    PlayerAppearanceChanged {
        client_id: u64,
        appearance: NetAppearance,
    },
    PlayerStatesBatch {
        states: Vec<RemotePlayerState>,
        pings: Vec<(u64, u16)>,
    },
    GameModeChanged {
        creative_mode: bool,
        by_nickname: String,
    },
    SunUpdated {
        sun_angle_time: f32,
        sun_angle_tilt: f32,
        sun_rotation_y: f32,
        sun_speed: f32,
    },
    SubspaceSunUpdated {
        subspace: u8,
        sun_angle_time: f32,
        sun_angle_tilt: f32,
        sun_rotation_y: f32,
        sun_speed: f32,
    },
    AllSubspaceSunsUpdated {
        envs: [NetSubspaceEnv; 10],
    },
    SubspaceCustomizedMask {
        mask: u16,
    },
    TextureAvailable {
        tex_key: String,
        raw_bytes: Vec<u8>,
    },
    MediaChunkAck {
        tex_key: String,
        received_bytes: u64,
    },
    MediaStreamStart {
        tex_key: String,
        total_bytes: u64,
        is_video: bool,
    },
    MediaStreamChunk {
        tex_key: String,
        offset: u64,
        chunk: Vec<u8>,
    },
    MediaStreamFinish {
        tex_key: String,
    },
    ActionRejected {
        message_key: String,
    },
    ChatBroadcast {
        sender: String,
        text: String,
    },
    Kicked {
        reason: String,
    },
    ServerClosing,
    PersonalGameModeChanged {
        creative_mode: bool,
    },
    WorldModeUpdated {
        creative_mode: bool,
        by_nickname: String,
    },
    MediaClockSync {
        server_elapsed_sec: f64,
    },
}

pub fn encode_client_msg(msg: &ClientMsg) -> Result<Vec<u8>, String> {
    bincode::encode_to_vec(msg, bincode::config::standard()).map_err(|e| e.to_string())
}

pub fn decode_client_msg(bytes: &[u8]) -> Result<ClientMsg, String> {
    let cfg = bincode::config::standard().with_limit::<MAX_PACKET_BYTES>();
    bincode::decode_from_slice(bytes, cfg)
        .map(|(v, _)| v)
        .map_err(|e| e.to_string())
}

pub fn encode_server_msg(msg: &ServerMsg) -> Result<Vec<u8>, String> {
    bincode::encode_to_vec(msg, bincode::config::standard()).map_err(|e| e.to_string())
}

pub fn decode_server_msg(bytes: &[u8]) -> Result<ServerMsg, String> {
    let cfg = bincode::config::standard().with_limit::<MAX_PACKET_BYTES>();
    bincode::decode_from_slice(bytes, cfg)
        .map(|(v, _)| v)
        .map_err(|e| e.to_string())
}

pub fn compress_payload<T: Encode>(val: &T) -> Result<Vec<u8>, String> {
    let raw = bincode::encode_to_vec(val, bincode::config::standard()).map_err(|e| e.to_string())?;
    let mut enc = ZlibEncoder::new(Vec::with_capacity(raw.len() / 2), Compression::fast());
    enc.write_all(&raw).map_err(|e| e.to_string())?;
    enc.finish().map_err(|e| e.to_string())
}

pub fn decompress_payload<T: Decode<()>>(compressed: &[u8]) -> Result<T, String> {
    let dec = ZlibDecoder::new(compressed);
    let mut raw = Vec::new();
    dec.take(MAX_PACKET_BYTES as u64 + 1)
        .read_to_end(&mut raw)
        .map_err(|e| e.to_string())?;
    if raw.len() > MAX_PACKET_BYTES {
        return Err("Decompressed payload exceeds size limit".to_string());
    }
    let cfg = bincode::config::standard().with_limit::<MAX_PACKET_BYTES>();
    bincode::decode_from_slice(&raw, cfg)
        .map(|(v, _)| v)
        .map_err(|e| e.to_string())
}

#[allow(dead_code)]
pub fn remap_entity_textures_to_net(
    ent: &mut NetEntity,
    path_to_net_key: &HashMap<String, String>,
) {
    for tex_opt in &mut ent.faces_textures {
        if let Some(t) = tex_opt {
            if let Some(mapped) = path_to_net_key.get(t) {
                *t = mapped.clone();
            }
        }
    }
    if let Some(ref mut poly) = ent.poly {
        for f in &mut poly.faces {
            if let Some(ref mut t) = f.texture {
                if let Some(mapped) = path_to_net_key.get(t) {
                    *t = mapped.clone();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_net_entity_bincode_and_compression() {
        let mut e = Entity::new(Vec3::new(1.5, 2.0, -3.5), Vec3::new(2.0, 3.0, 0.1));
        e.subspace = 4;
        e.faces_colors[2] = [0.2, 0.5, 0.8, 0.75, 0.9, 0.4];
        e.faces_tiling[2] = true;
        e.faces_uv_data[2].angle = 37.5;
        e.faces_textures[0] = Some("net_tex://abc123.png".to_string());
        e.is_portal = true;
        e.portal_target_subspace = 7;

        let net = NetEntity::from_entity(&e);
        let snap = WorldSnapshotData {
            entities: vec![net.clone()],
            textures: vec![("net_tex://abc123.png".to_string(), vec![1, 2, 3, 4])],
            sun_angle_time: 120.0,
            sun_angle_tilt: 20.0,
            sun_rotation_y: 45.0,
            sun_speed: 0.25,
            creative_mode: true,
            fog_distance: 100.0,
            default_thickness: 0.1,
            players: Vec::new(),
            player_states: Vec::new(),
            locks: Vec::new(),
            spawn_pos: [0.0, 1.8, 5.0],
            spawn_yaw: -90.0,
            spawn_pitch: 0.0,
            spawn_subspace: 0,
        };

        let compressed = compress_payload(&snap).unwrap();
        let decoded: WorldSnapshotData = decompress_payload(&compressed).unwrap();
        assert_eq!(decoded.entities.len(), 1);
        assert_eq!(decoded.entities[0], net);
        let back = decoded.entities[0].to_entity();
        assert_eq!(back.uid, e.uid);
        assert_eq!(back.subspace, 4);
        assert!((back.faces_uv_data[2].angle - 37.5).abs() < 1e-5);
        assert!(back.is_portal);
    }

    #[test]
    fn test_net_appearance_furry_roundtrip() {
        let mut app = PlayerAppearance::default_furry();
        app.fur_pattern = FurPattern::Striped;
        app.muzzle_length = 0.25;
        app.ear_size = 1.25;
        app.tail_size = 0.45;
        let net = NetAppearance::from(&app);
        let back = PlayerAppearance::from(&net);
        assert_eq!(back, app);
    }
}