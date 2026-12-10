use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::render::Vertex;

pub const PLAYER_PROFILE_PATH: &str = "settings/player_profile.json";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum PlayerModelType {
    #[default]
    Robot = 0,
    Furry = 1,
}

impl PlayerModelType {
    pub const ALL: [PlayerModelType; 2] = [PlayerModelType::Robot, PlayerModelType::Furry];

    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Furry,
            _ => Self::Robot,
        }
    }

    pub fn as_u8(self) -> u8 {
        self as u8
    }

    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|&m| m == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    pub fn prev(self) -> Self {
        let idx = Self::ALL.iter().position(|&m| m == self).unwrap_or(0);
        Self::ALL[(idx + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum FurPattern {
    #[default]
    Classic = 0,
    TwoTone = 1,
    Striped = 2,
    Solid = 3,
}

impl FurPattern {
    pub const ALL: [FurPattern; 4] = [
        FurPattern::Classic,
        FurPattern::TwoTone,
        FurPattern::Striped,
        FurPattern::Solid,
    ];

    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::TwoTone,
            2 => Self::Striped,
            3 => Self::Solid,
            _ => Self::Classic,
        }
    }

    pub fn as_u8(self) -> u8 {
        self as u8
    }

    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|&p| p == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    pub fn prev(self) -> Self {
        let idx = Self::ALL.iter().position(|&p| p == self).unwrap_or(0);
        Self::ALL[(idx + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PlayerAppearance {
    pub primary_color: [f32; 4],
    pub secondary_color: [f32; 4],
    pub accent_color: [f32; 4],
    pub visor_color: [f32; 4],
    pub accent_emission: f32,
    pub model_type: PlayerModelType,
    pub fur_pattern: FurPattern,
    pub muzzle_length: f32,
    pub ear_size: f32,
    pub tail_size: f32,
}

impl Default for PlayerAppearance {
    fn default() -> Self {
        Self {
            primary_color: [0.85, 0.87, 0.91, 1.0],
            secondary_color: [0.16, 0.18, 0.22, 1.0],
            accent_color: [0.16, 0.84, 1.0, 1.0],
            visor_color: [0.06, 0.09, 0.14, 1.0],
            accent_emission: 0.72,
            model_type: PlayerModelType::Robot,
            fur_pattern: FurPattern::Classic,
            muzzle_length: 0.95,
            ear_size: 1.35,
            tail_size: 1.40,
        }
    }
}

impl PlayerAppearance {
    pub fn default_furry() -> Self {
        Self {
            primary_color: [0.86, 0.34, 0.10, 1.0],
            secondary_color: [0.96, 0.92, 0.85, 1.0],
            accent_color: [0.16, 0.11, 0.09, 1.0],
            visor_color: [1.0, 0.68, 0.14, 1.0],
            accent_emission: 0.55,
            model_type: PlayerModelType::Furry,
            fur_pattern: FurPattern::Classic,
            muzzle_length: 0.95,
            ear_size: 1.35,
            tail_size: 1.45,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PlayerProfile {
    pub nickname: String,
    pub password: String,
    pub appearance: PlayerAppearance,
}

impl Default for PlayerProfile {
    fn default() -> Self {
        Self {
            nickname: "Player".to_string(),
            password: String::new(),
            appearance: PlayerAppearance::default(),
        }
    }
}

impl PlayerProfile {
    pub fn current_verifier(&self) -> [u8; 32] {
        crate::net::crypto::derive_player_password_verifier(&self.password)
    }

    pub fn clamp_valid(&mut self) {
        let mut clean_nick = String::new();
        for ch in self.nickname.trim().chars().filter(|c| !c.is_control()) {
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
        self.nickname = clean_nick.trim().to_string();
        if self.nickname.is_empty() {
            self.nickname = "Player".to_string();
        }
        self.password = self
            .password
            .chars()
            .filter(|c| !c.is_control())
            .take(48)
            .collect();
        for i in 0..3 {
            self.appearance.primary_color[i] = self.appearance.primary_color[i].clamp(0.0, 1.0);
            self.appearance.secondary_color[i] = self.appearance.secondary_color[i].clamp(0.0, 1.0);
            self.appearance.accent_color[i] = self.appearance.accent_color[i].clamp(0.0, 1.0);
            self.appearance.visor_color[i] = self.appearance.visor_color[i].clamp(0.0, 1.0);
        }
        self.appearance.primary_color[3] = 1.0;
        self.appearance.secondary_color[3] = 1.0;
        self.appearance.accent_color[3] = 1.0;
        self.appearance.visor_color[3] = 1.0;
        if !self.appearance.accent_emission.is_finite() {
            self.appearance.accent_emission = 0.72;
        }
        self.appearance.accent_emission = self.appearance.accent_emission.clamp(0.0, 1.5);
        if !self.appearance.muzzle_length.is_finite() {
            self.appearance.muzzle_length = 0.95;
        }
        self.appearance.muzzle_length = self.appearance.muzzle_length.clamp(0.0, 1.5);
        if !self.appearance.ear_size.is_finite() {
            self.appearance.ear_size = 1.35;
        }
        self.appearance.ear_size = self.appearance.ear_size.clamp(0.4, 2.1);
        if !self.appearance.tail_size.is_finite() {
            self.appearance.tail_size = 1.40;
        }
        self.appearance.tail_size = self.appearance.tail_size.clamp(0.25, 2.1);
    }

    pub fn load_from_file(path: &str) -> Self {
        if let Ok(content) = std::fs::read_to_string(path) {
            if let Ok(mut parsed) = serde_json::from_str::<Self>(&content) {
                parsed.clamp_valid();
                return parsed;
            }
        }
        if let Some(file_name) = std::path::Path::new(path).file_name() {
            if std::path::Path::new(path) != std::path::Path::new(file_name) {
                if let Ok(content) = std::fs::read_to_string(file_name) {
                    if let Ok(mut parsed) = serde_json::from_str::<Self>(&content) {
                        parsed.clamp_valid();
                        return parsed;
                    }
                }
            }
        }
        Self::default()
    }

    pub fn save_to_file(&self, path: &str) -> Result<(), String> {
        if let Some(parent) = std::path::Path::new(path).parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        let mut clean = self.clone();
        clean.clamp_valid();
        let json = serde_json::to_string_pretty(&clean).map_err(|e| e.to_string())?;
        std::fs::write(path, json).map_err(|e| e.to_string())
    }
}

#[derive(Debug, Clone)]
pub struct PlayerRenderState {
    pub eye_pos: Vec3,
    pub feet_y: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub appearance: PlayerAppearance,
}

#[derive(Debug, Clone)]
pub struct PlayerAnimState {
    pub body_yaw: f32,
    pub walk_phase: f32,
    pub tail_phase: f32,
    pub walk_dir: f32,
    pub strafe_blend: f32,
    pub move_blend: f32,
    pub air_blend: f32,
    pub swim_blend: f32,
    pub crouch_blend: f32,
    pub lantern_blend: f32,
    pub idle_time: f32,
    pub prev_pos: Vec3,
    pub initialized: bool,
}

impl PlayerAnimState {
    pub fn new() -> Self {
        Self {
            body_yaw: -90.0,
            walk_phase: 0.0,
            tail_phase: 0.0,
            walk_dir: 1.0,
            strafe_blend: 0.0,
            move_blend: 0.0,
            air_blend: 0.0,
            swim_blend: 0.0,
            crouch_blend: 0.0,
            lantern_blend: 0.0,
            idle_time: 0.0,
            prev_pos: Vec3::ZERO,
            initialized: false,
        }
    }

    pub fn reset(&mut self, pos: Vec3, yaw: f32) {
        self.body_yaw = yaw;
        self.walk_phase = 0.0;
        self.tail_phase = 0.0;
        self.walk_dir = 1.0;
        self.strafe_blend = 0.0;
        self.move_blend = 0.0;
        self.air_blend = 0.0;
        self.swim_blend = 0.0;
        self.crouch_blend = 0.0;
        self.lantern_blend = 0.0;
        self.idle_time = 0.0;
        self.prev_pos = pos;
        self.initialized = true;
    }

    pub fn on_teleport(&mut self, new_pos: Vec3, new_body_yaw: f32) {
        if !self.initialized {
            self.reset(new_pos, new_body_yaw);
            return;
        }
        self.prev_pos = new_pos;
        self.body_yaw = new_body_yaw;
    }

    pub fn update(
        &mut self,
        eye_pos: Vec3,
        yaw: f32,
        is_grounded: bool,
        is_creative: bool,
        is_swimming: bool,
        crouch_t: f32,
        lantern_active: bool,
        dt: f32,
    ) {
        if !self.initialized {
            self.reset(eye_pos, yaw);
            return;
        }
        let safe_dt = dt.clamp(0.0001, 0.1);
        self.idle_time += safe_dt;

        let horiz_disp = Vec3::new(eye_pos.x - self.prev_pos.x, 0.0, eye_pos.z - self.prev_pos.z);
        let horiz_vel = horiz_disp / safe_dt;
        let horiz_speed = horiz_vel.length();
        self.prev_pos = eye_pos;

        let yaw_rad = yaw.to_radians();
        let look_fwd = Vec3::new(yaw_rad.cos(), 0.0, yaw_rad.sin()).normalize_or_zero();
        let look_rgt = Vec3::new(-yaw_rad.sin(), 0.0, yaw_rad.cos()).normalize_or_zero();
        let fwd_vel = horiz_vel.dot(look_fwd);
        let rgt_vel = horiz_vel.dot(look_rgt);

        let target_dir = if fwd_vel < -0.15 { -1.0 } else { 1.0 };
        self.walk_dir += (target_dir - self.walk_dir) * (14.0 * safe_dt).min(1.0);
        let target_strafe = (rgt_vel / 4.2).clamp(-1.0, 1.0);
        self.strafe_blend += (target_strafe - self.strafe_blend) * (10.0 * safe_dt).min(1.0);

        let target_move = (horiz_speed / 4.2).clamp(0.0, 1.35);
        self.move_blend += (target_move - self.move_blend) * (10.0 * safe_dt).min(1.0);

        if horiz_speed > 0.15 && (is_grounded || is_swimming) {
            let dir_sign = if fwd_vel < -0.15 { -1.0 } else { 1.0 };
            self.walk_phase = (self.walk_phase + dir_sign * horiz_speed * 2.35 * safe_dt)
                .rem_euclid(std::f32::consts::TAU);
        } else if is_swimming {
            self.walk_phase = (self.walk_phase + 2.2 * safe_dt).rem_euclid(std::f32::consts::TAU);
        }

        let tail_speed = 2.7 + 1.6 * self.move_blend.min(1.5);
        self.tail_phase = (self.tail_phase + tail_speed * safe_dt).rem_euclid(std::f32::consts::TAU);

        let target_air = if is_creative || (!is_grounded && !is_swimming) {
            1.0
        } else {
            0.0
        };
        let target_swim = if !is_creative && is_swimming { 1.0 } else { 0.0 };
        let target_lantern = if !is_creative && lantern_active { 1.0 } else { 0.0 };

        self.air_blend += (target_air - self.air_blend) * (8.0 * safe_dt).min(1.0);
        self.swim_blend += (target_swim - self.swim_blend) * (7.0 * safe_dt).min(1.0);
        self.crouch_blend += (crouch_t.clamp(0.0, 1.0) - self.crouch_blend) * (12.0 * safe_dt).min(1.0);
        self.lantern_blend += (target_lantern - self.lantern_blend) * (10.0 * safe_dt).min(1.0);

        // Плавный доворот торса за взглядом: голова поворачивается свободно до ±34°, при ходьбе корпус выравнивается
        let mut yaw_diff = (yaw - self.body_yaw + 180.0).rem_euclid(360.0) - 180.0;
        let max_neck_turn = 34.0 * (1.0 - 0.82 * self.move_blend.min(1.0));
        if yaw_diff > max_neck_turn {
            self.body_yaw += yaw_diff - max_neck_turn;
            yaw_diff = max_neck_turn;
        } else if yaw_diff < -max_neck_turn {
            self.body_yaw += yaw_diff + max_neck_turn;
            yaw_diff = -max_neck_turn;
        }
        let follow_speed = if horiz_speed > 0.25 || is_creative || is_swimming {
            9.0
        } else {
            3.2
        };
        self.body_yaw += yaw_diff * (follow_speed * safe_dt).min(1.0);
    }
}

pub struct PlayerModelBuilder;

impl PlayerModelBuilder {
    #[inline]
    fn push_oriented_tri(
        verts: &mut Vec<Vertex>,
        p0: Vec3,
        mut p1: Vec3,
        mut p2: Vec3,
        outward_hint: Vec3,
        color: [f32; 4],
        emission: f32,
        gloss: f32,
        reflect: f32,
    ) {
        let mut n = (p1 - p0).cross(p2 - p0).normalize_or_zero();
        if n.length_squared() < 1e-6 {
            return;
        }
        if n.dot(outward_hint) < 0.0 {
            std::mem::swap(&mut p1, &mut p2);
            n = -n;
        }
        let n_arr = n.to_array();
        verts.push(Vertex::new(p0.to_array(), color, n_arr, [0.5, 0.5], emission, gloss, reflect));
        verts.push(Vertex::new(p1.to_array(), color, n_arr, [0.5, 0.5], emission, gloss, reflect));
        verts.push(Vertex::new(p2.to_array(), color, n_arr, [0.5, 0.5], emission, gloss, reflect));
    }

    #[inline]
    fn push_oriented_quad(
        verts: &mut Vec<Vertex>,
        p0: Vec3,
        p1: Vec3,
        p2: Vec3,
        p3: Vec3,
        outward_hint: Vec3,
        color: [f32; 4],
        emission: f32,
        gloss: f32,
        reflect: f32,
    ) {
        Self::push_oriented_tri(verts, p0, p1, p2, outward_hint, color, emission, gloss, reflect);
        Self::push_oriented_tri(verts, p0, p2, p3, outward_hint, color, emission, gloss, reflect);
    }

    /// Строит восьмигранную скошенную/сужающуюся призму вдоль локальной оси `axis_y` от `base` к `tip`.
    /// Идеально вписывается в архитектурно-абстрактный стиль Anterio (плоские фаски + чёткие грани).
    #[allow(clippy::too_many_arguments)]
    fn add_chamfered_prism(
        verts: &mut Vec<Vertex>,
        base: Vec3,
        tip: Vec3,
        axis_x: Vec3,
        axis_z: Vec3,
        rx0: f32,
        rz0: f32,
        rx1: f32,
        rz1: f32,
        chamfer: f32,
        color: [f32; 4],
        emission: f32,
        gloss: f32,
        reflect: f32,
    ) {
        let up_dir = (tip - base).normalize_or_zero();
        if up_dir.length_squared() < 1e-6 {
            return;
        }
        let c = chamfer.clamp(0.05, 0.45);
        let oct = |rx: f32, rz: f32| -> [(f32, f32); 8] {
            let ix = rx * (1.0 - c);
            let iz = rz * (1.0 - c);
            [
                (ix, rz),
                (rx, iz),
                (rx, -iz),
                (ix, -rz),
                (-ix, -rz),
                (-rx, -iz),
                (-rx, iz),
                (-ix, rz),
            ]
        };
        let b_pts = oct(rx0, rz0);
        let t_pts = oct(rx1, rz1);

        let mut bot = [Vec3::ZERO; 8];
        let mut top = [Vec3::ZERO; 8];
        for i in 0..8 {
            bot[i] = base + axis_x * b_pts[i].0 + axis_z * b_pts[i].1;
            top[i] = tip + axis_x * t_pts[i].0 + axis_z * t_pts[i].1;
        }

        let mid = (base + tip) * 0.5;
        for i in 0..8 {
            let j = (i + 1) & 7;
            let face_center = (bot[i] + bot[j] + top[j] + top[i]) * 0.25;
            let outward = (face_center - mid).normalize_or_zero();
            Self::push_oriented_quad(
                verts,
                bot[i],
                bot[j],
                top[j],
                top[i],
                outward,
                color,
                emission,
                gloss,
                reflect,
            );
        }

        // Верхняя и нижняя крышки
        for i in 1..7 {
            Self::push_oriented_tri(verts, top[0], top[i], top[i + 1], up_dir, color, emission, gloss, reflect);
            Self::push_oriented_tri(verts, bot[0], bot[i + 1], bot[i], -up_dir, color, emission, gloss, reflect);
        }
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn push_smooth_tri(
        verts: &mut Vec<Vertex>,
        p0: Vec3,
        mut p1: Vec3,
        mut p2: Vec3,
        n0: Vec3,
        mut n1: Vec3,
        mut n2: Vec3,
        outward_hint: Vec3,
        color: [f32; 4],
        emission: f32,
        gloss: f32,
        reflect: f32,
    ) {
        let face_n = (p1 - p0).cross(p2 - p0);
        if face_n.length_squared() < 1e-14 {
            return;
        }
        if face_n.dot(outward_hint) < 0.0 {
            std::mem::swap(&mut p1, &mut p2);
            std::mem::swap(&mut n1, &mut n2);
        }
        let fix_n = |n: Vec3| -> [f32; 3] {
            let u = n.normalize_or_zero();
            if u.length_squared() < 1e-4 {
                let fn_u = face_n.normalize_or_zero();
                if fn_u.length_squared() < 1e-4 {
                    outward_hint.normalize_or_zero().to_array()
                } else {
                    fn_u.to_array()
                }
            } else {
                u.to_array()
            }
        };
        verts.push(Vertex::new(p0.to_array(), color, fix_n(n0), [0.5, 0.5], emission, gloss, reflect));
        verts.push(Vertex::new(p1.to_array(), color, fix_n(n1), [0.5, 0.5], emission, gloss, reflect));
        verts.push(Vertex::new(p2.to_array(), color, fix_n(n2), [0.5, 0.5], emission, gloss, reflect));
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn push_smooth_quad(
        verts: &mut Vec<Vertex>,
        p0: Vec3,
        p1: Vec3,
        p2: Vec3,
        p3: Vec3,
        n0: Vec3,
        n1: Vec3,
        n2: Vec3,
        n3: Vec3,
        outward_hint: Vec3,
        color: [f32; 4],
        emission: f32,
        gloss: f32,
        reflect: f32,
    ) {
        Self::push_smooth_tri(verts, p0, p1, p2, n0, n1, n2, outward_hint, color, emission, gloss, reflect);
        Self::push_smooth_tri(verts, p0, p2, p3, n0, n2, n3, outward_hint, color, emission, gloss, reflect);
    }

    /// Строит плавный многосегментный органический лофт с параллельным переносом базиса по кривой.
    /// Каждое кольцо ориентируется строго по локальной касательной, а нормали и ориентация граней
    /// рассчитываются относительно центра каждого сегмента — исключая выворачивание на изгибах.
    #[allow(clippy::too_many_arguments)]
    fn add_smooth_loft(
        verts: &mut Vec<Vertex>,
        rings: &[(Vec3, f32, f32, [f32; 4])],
        axis_x: Vec3,
        axis_z: Vec3,
        sides: usize,
        cap_bot: bool,
        cap_top: bool,
        emission: f32,
        gloss: f32,
        reflect: f32,
    ) {
        if rings.len() < 2 || sides < 6 {
            return;
        }
        let r_cnt = rings.len();
        let mut pts = vec![Vec3::ZERO; r_cnt * sides];
        let mut norms = vec![Vec3::ZERO; r_cnt * sides];

        let mut cur_x = axis_x.normalize_or_zero();
        let mut cur_z = axis_z.normalize_or_zero();
        if cur_x.length_squared() < 1e-4 {
            cur_x = Vec3::X;
        }
        if cur_z.length_squared() < 1e-4 {
            cur_z = Vec3::Z;
        }

        for (r, &(center, rx, rz, _)) in rings.iter().enumerate() {
            let tang = if r == 0 {
                (rings[1].0 - rings[0].0).normalize_or_zero()
            } else if r == r_cnt - 1 {
                (rings[r].0 - rings[r - 1].0).normalize_or_zero()
            } else {
                (rings[r + 1].0 - rings[r - 1].0).normalize_or_zero()
            };
            if tang.length_squared() > 1e-5 {
                let px = (cur_x - tang * cur_x.dot(tang)).normalize_or_zero();
                if px.length_squared() > 1e-4 {
                    cur_x = px;
                    let mut nz = tang.cross(cur_x).normalize_or_zero();
                    if nz.dot(cur_z) < 0.0 {
                        nz = -nz;
                    }
                    cur_z = nz;
                } else {
                    let pz = (cur_z - tang * cur_z.dot(tang)).normalize_or_zero();
                    if pz.length_squared() > 1e-4 {
                        cur_z = pz;
                        let mut nx = cur_z.cross(tang).normalize_or_zero();
                        if nx.dot(cur_x) < 0.0 {
                            nx = -nx;
                        }
                        cur_x = nx;
                    }
                }
            }
            for s in 0..sides {
                let phi = (s as f32 / sides as f32) * std::f32::consts::TAU;
                let (sp, cp) = phi.sin_cos();
                pts[r * sides + s] = center + cur_x * (sp * rx) + cur_z * (cp * rz);
            }
        }

        for r in 0..(r_cnt - 1) {
            let seg_center = (rings[r].0 + rings[r + 1].0) * 0.5;
            for s in 0..sides {
                let s_next = (s + 1) % sides;
                let i00 = r * sides + s;
                let i10 = r * sides + s_next;
                let i11 = (r + 1) * sides + s_next;
                let i01 = (r + 1) * sides + s;

                let p00 = pts[i00];
                let p10 = pts[i10];
                let p11 = pts[i11];
                let p01 = pts[i01];
                let q_center = (p00 + p10 + p11 + p01) * 0.25;
                let outward = q_center - seg_center;
                let mut fn_v = (p10 - p00).cross(p01 - p00);
                if fn_v.length_squared() < 1e-14 {
                    fn_v = (p11 - p10).cross(p01 - p10);
                }
                if fn_v.dot(outward) < 0.0 {
                    fn_v = -fn_v;
                }
                let fn_u = fn_v.normalize_or_zero();
                norms[i00] += fn_u;
                norms[i10] += fn_u;
                norms[i11] += fn_u;
                norms[i01] += fn_u;
            }
        }

        for r in 0..r_cnt {
            let rc = rings[r].0;
            for s in 0..sides {
                let idx = r * sides + s;
                let n = norms[idx].normalize_or_zero();
                norms[idx] = if n.length_squared() < 1e-4 {
                    (pts[idx] - rc).normalize_or_zero()
                } else {
                    n
                };
            }
        }

        for r in 0..(r_cnt - 1) {
            let col = rings[r].3;
            let seg_center = (rings[r].0 + rings[r + 1].0) * 0.5;
            for s in 0..sides {
                let s_next = (s + 1) % sides;
                let i00 = r * sides + s;
                let i10 = r * sides + s_next;
                let i11 = (r + 1) * sides + s_next;
                let i01 = (r + 1) * sides + s;
                let q_center = (pts[i00] + pts[i10] + pts[i11] + pts[i01]) * 0.25;
                let outward = (q_center - seg_center).normalize_or_zero();
                Self::push_smooth_quad(
                    verts,
                    pts[i00],
                    pts[i10],
                    pts[i11],
                    pts[i01],
                    norms[i00],
                    norms[i10],
                    norms[i11],
                    norms[i01],
                    outward,
                    col,
                    emission,
                    gloss,
                    reflect,
                );
            }
        }

        let top_dir = (rings[r_cnt - 1].0 - rings[r_cnt - 2].0).normalize_or_zero();
        if cap_top && top_dir.length_squared() > 1e-4 {
            let top_r = r_cnt - 1;
            let (tc, rx, rz, t_col) = rings[top_r];
            let smooth_tip = rx < 0.015 && rz < 0.015;
            for s in 0..sides {
                let s_next = (s + 1) % sides;
                let i1 = top_r * sides + s;
                let i2 = top_r * sides + s_next;
                let (n1, n2) = if smooth_tip {
                    (
                        (norms[i1] * 0.55 + top_dir * 0.45).normalize_or_zero(),
                        (norms[i2] * 0.55 + top_dir * 0.45).normalize_or_zero(),
                    )
                } else {
                    (top_dir, top_dir)
                };
                Self::push_smooth_tri(
                    verts,
                    tc,
                    pts[i1],
                    pts[i2],
                    top_dir,
                    n1,
                    n2,
                    top_dir,
                    t_col,
                    emission,
                    gloss,
                    reflect,
                );
            }
        }
        let bot_dir = (rings[0].0 - rings[1].0).normalize_or_zero();
        if cap_bot && bot_dir.length_squared() > 1e-4 {
            let (bc, rx, rz, b_col) = rings[0];
            let smooth_tip = rx < 0.015 && rz < 0.015;
            for s in 0..sides {
                let s_next = (s + 1) % sides;
                let i1 = s_next;
                let i2 = s;
                let (n1, n2) = if smooth_tip {
                    (
                        (norms[i1] * 0.55 + bot_dir * 0.45).normalize_or_zero(),
                        (norms[i2] * 0.55 + bot_dir * 0.45).normalize_or_zero(),
                    )
                } else {
                    (bot_dir, bot_dir)
                };
                Self::push_smooth_tri(
                    verts,
                    bc,
                    pts[i1],
                    pts[i2],
                    bot_dir,
                    n1,
                    n2,
                    bot_dir,
                    b_col,
                    emission,
                    gloss,
                    reflect,
                );
            }
        }
    }

    /// Строит гладкую овальную/миндалевидную линзу для слоёв больших живых глаз.
    #[allow(clippy::too_many_arguments)]
    fn add_oval_disc(
        verts: &mut Vec<Vertex>,
        center: Vec3,
        ax_x: Vec3,
        ax_y: Vec3,
        ax_n: Vec3,
        rx: f32,
        ry: f32,
        thickness: f32,
        sides: usize,
        color: [f32; 4],
        emission: f32,
        gloss: f32,
        reflect: f32,
    ) {
        if rx < 1e-4 || ry < 1e-4 || sides < 6 {
            return;
        }
        let front_c = center + ax_n * thickness;
        let mut f_pts = Vec::with_capacity(sides);
        let mut b_pts = Vec::with_capacity(sides);
        for s in 0..sides {
            let phi = (s as f32 / sides as f32) * std::f32::consts::TAU;
            let (sp, cp) = phi.sin_cos();
            let off = ax_x * (sp * rx) + ax_y * (cp * ry);
            f_pts.push(front_c + off);
            b_pts.push(center + off);
        }
        for s in 0..sides {
            let s_next = (s + 1) % sides;
            Self::push_smooth_tri(
                verts,
                front_c,
                f_pts[s],
                f_pts[s_next],
                ax_n,
                ax_n,
                ax_n,
                ax_n,
                color,
                emission,
                gloss,
                reflect,
            );
            let rim_out = ((f_pts[s] + f_pts[s_next]) * 0.5 - center).normalize_or_zero();
            Self::push_oriented_quad(
                verts,
                b_pts[s],
                b_pts[s_next],
                f_pts[s_next],
                f_pts[s],
                rim_out,
                color,
                emission,
                gloss,
                reflect,
            );
        }
    }

    /// Строит ориентированный параллелепипед для акцентных вставок и визорных панелей.
    #[allow(clippy::too_many_arguments)]
    fn add_oriented_box(
        verts: &mut Vec<Vertex>,
        center: Vec3,
        ax_x: Vec3,
        ax_y: Vec3,
        ax_z: Vec3,
        half_ext: Vec3,
        color: [f32; 4],
        emission: f32,
        gloss: f32,
        reflect: f32,
    ) {
        let hx = ax_x * half_ext.x;
        let hy = ax_y * half_ext.y;
        let hz = ax_z * half_ext.z;

        let p000 = center - hx - hy - hz;
        let p100 = center + hx - hy - hz;
        let p110 = center + hx + hy - hz;
        let p010 = center - hx + hy - hz;
        let p001 = center - hx - hy + hz;
        let p101 = center + hx - hy + hz;
        let p111 = center + hx + hy + hz;
        let p011 = center - hx + hy + hz;

        Self::push_oriented_quad(verts, p001, p101, p111, p011, ax_z, color, emission, gloss, reflect);
        Self::push_oriented_quad(verts, p100, p000, p010, p110, -ax_z, color, emission, gloss, reflect);
        Self::push_oriented_quad(verts, p101, p100, p110, p111, ax_x, color, emission, gloss, reflect);
        Self::push_oriented_quad(verts, p000, p001, p011, p010, -ax_x, color, emission, gloss, reflect);
        Self::push_oriented_quad(verts, p011, p111, p110, p010, ax_y, color, emission, gloss, reflect);
        Self::push_oriented_quad(verts, p000, p100, p101, p001, -ax_y, color, emission, gloss, reflect);
    }

    #[inline]
    fn compute_torso_frame(
        state: &PlayerRenderState,
        anim: &PlayerAnimState,
    ) -> (
        Vec3,
        f32,
        Vec3,
        Vec3,
        Vec3,
        Vec3,
        Vec3,
        Vec3,
        Vec3,
        Vec3,
        Vec3,
        f32,
    ) {
        let body_yaw_rad = anim.body_yaw.to_radians();
        let body_fwd_flat = Vec3::new(body_yaw_rad.cos(), 0.0, body_yaw_rad.sin()).normalize();
        let body_rgt_flat = Vec3::new(-body_yaw_rad.sin(), 0.0, body_yaw_rad.cos()).normalize();

        let head_yaw_rad = state.yaw.to_radians();
        let head_pitch_rad = state.pitch.clamp(-89.0, 89.0).to_radians();
        let head_fwd = Vec3::new(
            head_yaw_rad.cos() * head_pitch_rad.cos(),
            head_pitch_rad.sin(),
            head_yaw_rad.sin() * head_pitch_rad.cos(),
        )
        .normalize();
        let head_rgt = Vec3::new(-head_yaw_rad.sin(), 0.0, head_yaw_rad.cos()).normalize();
        let head_up = head_rgt.cross(head_fwd).normalize();

        let feet_y = state.feet_y;
        let bob = (anim.walk_phase * 2.0).sin().abs() * 0.022 * anim.move_blend * (1.0 - anim.air_blend);
        let idle_breath = (anim.idle_time * 2.1).sin() * 0.006;

        let air_lean = 0.16 * anim.air_blend * anim.move_blend * anim.walk_dir;
        let torso_lean_rad = (0.46 * anim.crouch_blend + air_lean + 0.62 * anim.swim_blend)
            .clamp(-0.22, 0.85);
        let (lean_s, lean_c) = torso_lean_rad.sin_cos();
        let torso_up = (Vec3::Y * lean_c + body_fwd_flat * lean_s).normalize();
        let torso_fwd = (body_fwd_flat * lean_c - Vec3::Y * lean_s).normalize();
        let torso_rgt = body_rgt_flat;

        if state.appearance.model_type == PlayerModelType::Furry {
            // Шейный шарнир не зависит от наклона головы pitch; при pitch=0 глаза совпадают с state.eye_pos.y
            let head_pivot_y = (state.eye_pos.y - 0.135).max(feet_y + 0.56);
            let shoulder_top = Vec3::new(
                state.eye_pos.x,
                head_pivot_y - 0.055 + bob + idle_breath,
                state.eye_pos.z,
            ) - body_fwd_flat * (0.018 + 0.022 * anim.crouch_blend);
            let torso_len = (0.66 - 0.09 * anim.crouch_blend).clamp(0.50, 0.68);
            let pelvis_pos = shoulder_top - torso_up * torso_len;

            return (
                pelvis_pos,
                torso_len,
                torso_rgt,
                torso_up,
                torso_fwd,
                shoulder_top,
                body_rgt_flat,
                body_fwd_flat,
                head_rgt,
                head_up,
                head_fwd,
                head_pivot_y + bob * 0.5,
            );
        }

        let max_head_half_y = head_up.y.abs() * 0.115 + head_fwd.y.abs() * 0.122;
        let crown_y = state.eye_pos.y - 0.01;
        let head_mid_y = (crown_y - max_head_half_y).max(feet_y + 0.66);
        let head_base_y = (head_mid_y - max_head_half_y).max(feet_y + 0.55);

        let shoulder_top = Vec3::new(
            state.eye_pos.x,
            head_base_y - 0.052 + bob + idle_breath,
            state.eye_pos.z,
        ) - body_fwd_flat * (0.015 + 0.02 * anim.crouch_blend);

        let torso_len = (0.58 - 0.07 * anim.crouch_blend).clamp(0.46, 0.60);
        let pelvis_pos = shoulder_top - torso_up * torso_len;

        (
            pelvis_pos,
            torso_len,
            torso_rgt,
            torso_up,
            torso_fwd,
            shoulder_top,
            body_rgt_flat,
            body_fwd_flat,
            head_rgt,
            head_up,
            head_fwd,
            head_mid_y + bob * 0.5,
        )
    }

    fn build_nameplate_quads(
        state: &PlayerRenderState,
        anim: &PlayerAnimState,
        plate_w: f32,
        plate_h: f32,
    ) -> Vec<Vertex> {
        let (pelvis_pos, torso_len, torso_rgt, torso_up, torso_fwd, ..) =
            Self::compute_torso_frame(state, anim);

        let hw = plate_w * 0.5;
        let hh = plate_h * 0.5;

        let plate_y = pelvis_pos + torso_up * (torso_len * 0.78);
        let col = [1.0, 1.0, 1.0, 1.0];
        let emit = 0.26;
        let gloss = 0.15;

        let mut verts = Vec::with_capacity(12);
        let mut push_plate = |center: Vec3, right_text: Vec3, normal: Vec3| {
            let bl = (center - right_text * hw - torso_up * hh).to_array();
            let br = (center + right_text * hw - torso_up * hh).to_array();
            let tr = (center + right_text * hw + torso_up * hh).to_array();
            let tl = (center - right_text * hw + torso_up * hh).to_array();
            let n = normal.to_array();

            verts.push(Vertex::new(bl, col, n, [0.004, 0.996], emit, gloss, 0.0));
            verts.push(Vertex::new(br, col, n, [0.996, 0.996], emit, gloss, 0.0));
            verts.push(Vertex::new(tr, col, n, [0.996, 0.004], emit, gloss, 0.0));

            verts.push(Vertex::new(bl, col, n, [0.004, 0.996], emit, gloss, 0.0));
            verts.push(Vertex::new(tr, col, n, [0.996, 0.004], emit, gloss, 0.0));
            verts.push(Vertex::new(tl, col, n, [0.004, 0.004], emit, gloss, 0.0));
        };

        // Табличка на груди (читается спереди слева направо вдоль -torso_rgt)
        push_plate(plate_y + torso_fwd * 0.120, -torso_rgt, torso_fwd);
        // Табличка на спине (читается со спины слева направо вдоль +torso_rgt)
        push_plate(plate_y - torso_fwd * 0.116, torso_rgt, -torso_fwd);

        verts
    }

    /// Строит плашки ника с фиксированным масштабом пиксель-к-метру,
    /// сохраняя увеличенный размер шрифта постоянным от 1 до 4 строчек.
    pub fn build_nameplate_vertices_sized(
        state: &PlayerRenderState,
        anim: &PlayerAnimState,
        badge_w_px: u32,
        badge_h_px: u32,
    ) -> Vec<Vertex> {
        const MAX_PLATE_W: f32 = 0.260;
        const MAX_PLATE_H: f32 = 0.195;
        const REF_W_PX: f32 = 252.0;
        let m_per_px = MAX_PLATE_W / REF_W_PX;
        let mut plate_w = (badge_w_px.max(1) as f32 * m_per_px).max(0.08);
        let mut plate_h = (badge_h_px.max(1) as f32 * m_per_px).max(0.040);
        let fit_scale = (MAX_PLATE_W / plate_w).min(MAX_PLATE_H / plate_h).min(1.0);
        plate_w *= fit_scale;
        plate_h *= fit_scale;
        Self::build_nameplate_quads(state, anim, plate_w, plate_h)
    }

    pub fn build_vertices(state: &PlayerRenderState, anim: &PlayerAnimState) -> Vec<Vertex> {
        match state.appearance.model_type {
            PlayerModelType::Robot => Self::build_robot_vertices(state, anim),
            PlayerModelType::Furry => Self::build_furry_vertices(state, anim),
        }
    }

    fn build_robot_vertices(state: &PlayerRenderState, anim: &PlayerAnimState) -> Vec<Vertex> {
        let mut verts = Vec::with_capacity(1400);
        let app = &state.appearance;

        let primary = app.primary_color;
        let secondary = app.secondary_color;
        let accent = app.accent_color;
        let visor = app.visor_color;
        let emit = app.accent_emission.clamp(0.0, 1.5);

        let feet_y = state.feet_y;
        let feet_origin = Vec3::new(state.eye_pos.x, feet_y, state.eye_pos.z);

        let (
            pelvis_pos,
            torso_len,
            torso_rgt,
            torso_up,
            torso_fwd,
            shoulder_top,
            body_rgt_flat,
            body_fwd_flat,
            head_rgt,
            head_up,
            head_fwd,
            head_center_y,
        ) = Self::compute_torso_frame(state, anim);

        // 2. Голова (скульптурная гранёная призма, ориентированная по направлению взгляда игрока)
        let head_center = Vec3::new(state.eye_pos.x, head_center_y, state.eye_pos.z)
            - head_fwd * 0.018;
        let head_bot = head_center - head_up * 0.115;
        let head_top = head_center + head_up * 0.115;

        Self::add_chamfered_prism(
            &mut verts,
            head_bot,
            head_top,
            head_rgt,
            head_fwd,
            0.095,
            0.105,
            0.108,
            0.118,
            0.30,
            primary,
            0.0,
            0.35,
            0.0,
        );

        // Тёмный затылочный и теменной акцентный гребень
        Self::add_oriented_box(
            &mut verts,
            head_center - head_fwd * 0.072 + head_up * 0.015,
            head_rgt,
            head_up,
            head_fwd,
            Vec3::new(0.032, 0.075, 0.048),
            secondary,
            0.0,
            0.55,
            0.0,
        );
        Self::add_oriented_box(
            &mut verts,
            head_center - head_fwd * 0.118 - head_up * 0.005,
            head_rgt,
            head_up,
            head_fwd,
            Vec3::new(0.016, 0.042, 0.008),
            accent,
            emit,
            0.4,
            0.0,
        );

        // Передний панорамный глянцевый визор + светящаяся оптическая полоса внутри
        let visor_center = head_center + head_fwd * 0.088 + head_up * 0.006;
        Self::add_oriented_box(
            &mut verts,
            visor_center,
            head_rgt,
            head_up,
            head_fwd,
            Vec3::new(0.086, 0.036, 0.034),
            visor,
            0.0,
            0.95,
            0.22,
        );
        // Светящаяся горизонтальная щель/импульс в визоре
        Self::add_oriented_box(
            &mut verts,
            visor_center + head_fwd * 0.035,
            head_rgt,
            head_up,
            head_fwd,
            Vec3::new(0.068, 0.010, 0.005),
            accent,
            (emit + 0.18).min(1.0),
            0.3,
            0.0,
        );
        // Боковые сенсорные накладки на голове
        for sgn in [-1.0f32, 1.0] {
            Self::add_oriented_box(
                &mut verts,
                head_center + head_rgt * (sgn * 0.104) - head_up * 0.005,
                head_rgt,
                head_up,
                head_fwd,
                Vec3::new(0.010, 0.034, 0.048),
                secondary,
                0.0,
                0.55,
                0.0,
            );
            Self::add_oriented_box(
                &mut verts,
                head_center + head_rgt * (sgn * 0.114) - head_up * 0.005,
                head_rgt,
                head_up,
                head_fwd,
                Vec3::new(0.004, 0.014, 0.032),
                accent,
                emit,
                0.3,
                0.0,
            );
        }

        // 3. Парящий шейный стержень-узел с кольцом акцента
        let neck_bot = shoulder_top + torso_up * 0.01;
        let neck_top = head_bot - Vec3::Y * 0.008;
        if (neck_top - neck_bot).length_squared() > 1e-5 {
            Self::add_chamfered_prism(
                &mut verts,
                neck_bot,
                neck_top,
                torso_rgt,
                torso_fwd,
                0.045,
                0.045,
                0.042,
                0.042,
                0.32,
                secondary,
                0.0,
                0.55,
                0.0,
            );
            let neck_mid = (neck_bot + neck_top) * 0.5;
            Self::add_chamfered_prism(
                &mut verts,
                neck_mid - Vec3::Y * 0.009,
                neck_mid + Vec3::Y * 0.009,
                torso_rgt,
                torso_fwd,
                0.051,
                0.051,
                0.051,
                0.051,
                0.32,
                accent,
                emit,
                0.3,
                0.0,
            );
        }

        // 4. Торс: нижний тёмный корсет + верхняя светлая архитектурная броня-мантия + кастомные вставки
        let waist_pos = pelvis_pos + torso_up * (torso_len * 0.42);
        // Таз/нижняя часть
        Self::add_chamfered_prism(
            &mut verts,
            pelvis_pos,
            waist_pos,
            torso_rgt,
            torso_fwd,
            0.132,
            0.092,
            0.118,
            0.084,
            0.30,
            secondary,
            0.0,
            0.50,
            0.0,
        );
        // Верхний монолит груди и плеч
        Self::add_chamfered_prism(
            &mut verts,
            waist_pos - torso_up * 0.01,
            shoulder_top,
            torso_rgt,
            torso_fwd,
            0.128,
            0.090,
            0.175,
            0.106,
            0.28,
            primary,
            0.0,
            0.38,
            0.0,
        );

        // Передняя нагрудная вставка (эмблема чуть ниже 4-строчной таблички ника)
        let chest_center = pelvis_pos + torso_up * (torso_len * 0.37) + torso_fwd * 0.100;
        Self::add_oriented_box(
            &mut verts,
            chest_center,
            torso_rgt,
            torso_up,
            torso_fwd,
            Vec3::new(0.056, 0.052, 0.012),
            secondary,
            0.0,
            0.60,
            0.0,
        );
        Self::add_oriented_box(
            &mut verts,
            chest_center + torso_fwd * 0.012,
            torso_rgt,
            torso_up,
            torso_fwd,
            Vec3::new(0.015, 0.042, 0.006),
            accent,
            emit,
            0.3,
            0.0,
        );
        // Две диагональные ветви V-акцента на груди
        for sgn in [-1.0f32, 1.0] {
            let wing_ax_x = (torso_rgt * 0.82 + torso_up * (sgn * 0.57)).normalize();
            let wing_ax_y = torso_fwd.cross(wing_ax_x).normalize();
            Self::add_oriented_box(
                &mut verts,
                chest_center + torso_fwd * 0.010 + torso_rgt * (sgn * 0.046) + torso_up * 0.016,
                wing_ax_x,
                wing_ax_y,
                torso_fwd,
                Vec3::new(0.040, 0.009, 0.005),
                accent,
                emit,
                0.3,
                0.0,
            );
        }

        // Спинная вставка вдоль позвоночника (ниже 4-строчной лопаточной таблички с ником)
        let back_center = pelvis_pos + torso_up * (torso_len * 0.33) - torso_fwd * 0.098;
        Self::add_oriented_box(
            &mut verts,
            back_center,
            torso_rgt,
            torso_up,
            torso_fwd,
            Vec3::new(0.030, torso_len * 0.15, 0.012),
            secondary,
            0.0,
            0.55,
            0.0,
        );
        Self::add_oriented_box(
            &mut verts,
            back_center - torso_fwd * 0.011,
            torso_rgt,
            torso_up,
            torso_fwd,
            Vec3::new(0.010, torso_len * 0.13, 0.006),
            accent,
            emit,
            0.3,
            0.0,
        );

        // 5. Руки (плечо + локоть + предплечье с акцентной вставкой + режим фонарика на правой руке)
        let arm_swing_amp = (0.58 * anim.move_blend * (1.0 - anim.swim_blend)
            + 0.85 * anim.swim_blend)
            .clamp(0.0, 0.95);

        for (side_idx, sgn) in [-1.0f32, 1.0].iter().enumerate() {
            let is_right = side_idx == 1;
            let phase = anim.walk_phase + if is_right { 0.0 } else { std::f32::consts::PI };

            // Плечевой сустав с лёгким абстрактным зазором от корпуса
            let shoulder_pos = shoulder_top - torso_up * 0.065 + torso_rgt * (*sgn * 0.205);

            let mut swing_fwd = phase.sin() * arm_swing_amp * (1.0 - 0.65 * anim.air_blend);
            let mut out_flare = 0.045 + 0.12 * anim.air_blend + 0.16 * anim.swim_blend;
            let mut elbow_bend = 0.20 + 0.25 * anim.move_blend + 0.28 * anim.crouch_blend;

            if is_right && anim.lantern_blend > 0.01 {
                let lb = anim.lantern_blend;
                swing_fwd = swing_fwd * (1.0 - lb) + 0.85 * lb;
                elbow_bend = elbow_bend * (1.0 - lb) + 0.65 * lb;
                out_flare = out_flare * (1.0 - lb) + 0.02 * lb;
            }

            let upper_dir = (-torso_up * (1.0 - 0.3 * anim.swim_blend)
                + torso_fwd * swing_fwd
                + torso_rgt * (*sgn * out_flare))
                .normalize();
            let upper_len = 0.27;
            let elbow_pos = shoulder_pos + upper_dir * upper_len;

            let arm_rgt = (torso_fwd.cross(upper_dir)).normalize_or_zero();
            let arm_rgt = if arm_rgt.length_squared() < 1e-4 { torso_rgt } else { arm_rgt };
            let arm_fwd = upper_dir.cross(arm_rgt).normalize();

            Self::add_chamfered_prism(
                &mut verts,
                shoulder_pos,
                elbow_pos,
                arm_rgt,
                arm_fwd,
                0.040,
                0.044,
                0.034,
                0.036,
                0.30,
                primary,
                0.0,
                0.35,
                0.0,
            );

            // Локтевой сустав
            Self::add_chamfered_prism(
                &mut verts,
                elbow_pos - upper_dir * 0.015,
                elbow_pos + upper_dir * 0.025,
                arm_rgt,
                arm_fwd,
                0.034,
                0.034,
                0.034,
                0.034,
                0.32,
                secondary,
                0.0,
                0.55,
                0.0,
            );

            let fore_dir = (upper_dir + torso_fwd * elbow_bend).normalize();
            let fore_len = 0.26;
            let wrist_pos = elbow_pos + fore_dir * fore_len;
            let f_rgt = (torso_fwd.cross(fore_dir)).normalize_or_zero();
            let f_rgt = if f_rgt.length_squared() < 1e-4 { torso_rgt } else { f_rgt };
            let f_fwd = fore_dir.cross(f_rgt).normalize();

            // Предплечье (тёмная база + акцентная вставка на наружной грани)
            Self::add_chamfered_prism(
                &mut verts,
                elbow_pos + fore_dir * 0.02,
                wrist_pos,
                f_rgt,
                f_fwd,
                0.035,
                0.038,
                0.027,
                0.030,
                0.28,
                secondary,
                0.0,
                0.50,
                0.0,
            );
            // Внешняя цветная светящаяся полоса на предплечье
            let fore_mid = (elbow_pos + wrist_pos) * 0.5;
            Self::add_oriented_box(
                &mut verts,
                fore_mid + torso_rgt * (*sgn * 0.031),
                torso_rgt,
                fore_dir,
                f_fwd,
                Vec3::new(0.005, 0.075, 0.009),
                accent,
                emit,
                0.3,
                0.0,
            );

            // Излучатель фонаря на правой руке, когда включен фонарик
            if is_right && anim.lantern_blend > 0.15 {
                let glow_col = [1.0, 0.94, 0.78, 1.0];
                Self::add_chamfered_prism(
                    &mut verts,
                    wrist_pos,
                    wrist_pos + fore_dir * 0.045,
                    f_rgt,
                    f_fwd,
                    0.026,
                    0.026,
                    0.018,
                    0.018,
                    0.32,
                    glow_col,
                    0.95 * anim.lantern_blend,
                    0.4,
                    0.0,
                );
            }
        }

        // 6. Ноги (2-костная кинематика IK: ступни гарантированно стоят на полу при стоянии, ходьбе вперёд/назад, стрейфе и приседе)
        let thigh_len = 0.42f32;
        let shin_len = 0.41f32;
        let strafe_mag = anim.strafe_blend.abs().min(1.0);
        let fwd_scale = (1.0 - 0.55 * strafe_mag).max(0.25);
        let stride_len = 0.28 * anim.move_blend * fwd_scale * (1.0 - 0.5 * anim.crouch_blend);
        let strafe_stride = 0.16 * anim.strafe_blend * (1.0 - 0.4 * anim.crouch_blend);
        let step_lift = 0.13 * anim.move_blend;

        for (side_idx, sgn) in [-1.0f32, 1.0].iter().enumerate() {
            let phase = anim.walk_phase + if side_idx == 0 { 0.0 } else { std::f32::consts::PI };
            let hip_pos = pelvis_pos + torso_rgt * (*sgn * 0.098);

            // В приседе — устойчивая спортивная разножка (левая чуть вперёд, правая чуть назад) и чуть шире стойка
            let crouch_stance_fwd = if side_idx == 0 { 0.06 } else { -0.10 } * anim.crouch_blend * (1.0 - 0.65 * anim.move_blend.min(1.0));
            let crouch_stance_lat = *sgn * (0.102 + 0.024 * anim.crouch_blend) + phase.sin() * strafe_stride;

            let ground_ankle_pos = {
                let stride_off = phase.sin() * stride_len + crouch_stance_fwd;
                let lift_off = phase.cos().max(0.0) * step_lift;
                Vec3::new(
                    feet_origin.x,
                    feet_y + 0.055 + lift_off,
                    feet_origin.z,
                ) + body_rgt_flat * crouch_stance_lat
                    + body_fwd_flat * stride_off
            };

            let air_or_swim = anim.air_blend.max(anim.swim_blend);
            let air_kick = if anim.swim_blend > 0.1 {
                phase.sin() * 0.25 * anim.swim_blend
            } else {
                phase.sin() * 0.12 * anim.move_blend
            };
            let air_ankle_pos = hip_pos
                - Vec3::Y * (0.68 - 0.18 * anim.swim_blend)
                + body_fwd_flat * (air_kick - 0.10 * anim.air_blend - 0.45 * anim.swim_blend);

            let ankle_pos = ground_ankle_pos.lerp(air_ankle_pos, air_or_swim);

            let diff = ankle_pos - hip_pos;
            let raw_dist = diff.length().max(0.05);
            let max_reach = thigh_len + shin_len - 0.004;
            let d = raw_dist.clamp(0.05, max_reach);
            let dir = diff / raw_dist;

            // Вектор изгиба колена вперёд и при приседании — естественно чуть в стороны (без позы "на стуле")
            let raw_knee_aim = (body_fwd_flat + body_rgt_flat * (*sgn * (0.08 + 0.42 * anim.crouch_blend))).normalize();
            let mut bend_dir = raw_knee_aim - dir * raw_knee_aim.dot(dir);
            if bend_dir.length_squared() < 1e-5 {
                bend_dir = Vec3::Y;
            } else {
                bend_dir = bend_dir.normalize();
            }

            let cos_a = ((thigh_len * thigh_len + d * d - shin_len * shin_len)
                / (2.0 * thigh_len * d))
                .clamp(-1.0, 1.0);
            let sin_a = (1.0 - cos_a * cos_a).max(0.0).sqrt();

            let knee_pos = hip_pos + dir * (thigh_len * cos_a) + bend_dir * (thigh_len * sin_a);

            // Бедро
            let t_dir = (knee_pos - hip_pos).normalize_or_zero();
            let t_rgt = body_rgt_flat;
            let t_fwd = t_dir.cross(t_rgt).normalize_or_zero();
            Self::add_chamfered_prism(
                &mut verts,
                knee_pos,
                hip_pos,
                t_rgt,
                t_fwd,
                0.046,
                0.052,
                0.062,
                0.068,
                0.30,
                primary,
                0.0,
                0.35,
                0.0,
            );

            // Колено
            Self::add_chamfered_prism(
                &mut verts,
                knee_pos - Vec3::Y * 0.025,
                knee_pos + Vec3::Y * 0.025,
                body_rgt_flat,
                body_fwd_flat,
                0.042,
                0.048,
                0.042,
                0.048,
                0.32,
                secondary,
                0.0,
                0.55,
                0.0,
            );

            // Голень
            let s_dir = (ankle_pos - knee_pos).normalize_or_zero();
            let s_fwd = s_dir.cross(body_rgt_flat).normalize_or_zero();
            Self::add_chamfered_prism(
                &mut verts,
                ankle_pos,
                knee_pos,
                body_rgt_flat,
                s_fwd,
                0.034,
                0.038,
                0.046,
                0.050,
                0.30,
                secondary,
                0.0,
                0.50,
                0.0,
            );

            // Боковая полоса кастомного цвета на голени
            let shin_mid = (ankle_pos + knee_pos) * 0.5;
            Self::add_oriented_box(
                &mut verts,
                shin_mid + body_rgt_flat * (*sgn * 0.040),
                body_rgt_flat,
                s_dir,
                s_fwd,
                Vec3::new(0.005, 0.11, 0.011),
                accent,
                emit,
                0.3,
                0.0,
            );

            // Ступня (ровно от ankle_pos вниз на 0.055 до feet_y, подошва касается пола!)
            let foot_bot = ankle_pos - Vec3::Y * 0.055 + body_fwd_flat * 0.035;
            let foot_top = ankle_pos - Vec3::Y * 0.004 + body_fwd_flat * 0.025;
            Self::add_chamfered_prism(
                &mut verts,
                foot_bot,
                foot_top,
                body_rgt_flat,
                body_fwd_flat,
                0.048,
                0.095,
                0.040,
                0.072,
                0.26,
                primary,
                0.0,
                0.40,
                0.0,
            );
        }

        verts
    }

    fn build_furry_vertices(state: &PlayerRenderState, anim: &PlayerAnimState) -> Vec<Vertex> {
        let mut verts = Vec::with_capacity(4200);
        let app = &state.appearance;

        let fur = app.primary_color;
        let belly = app.secondary_color;
        let marking = app.accent_color;
        let eye_col = app.visor_color;
        let eye_emit = app.accent_emission.clamp(0.0, 1.5);
        let pattern = app.fur_pattern;
        let muzzle_t = app.muzzle_length.clamp(0.0, 1.5);
        let ear_sc = app.ear_size.clamp(0.4, 2.1);
        let tail_sc = app.tail_size.clamp(0.25, 2.1);

        let feet_y = state.feet_y;
        let feet_origin = Vec3::new(state.eye_pos.x, feet_y, state.eye_pos.z);

        let (
            pelvis_pos,
            torso_len,
            torso_rgt,
            torso_up,
            torso_fwd,
            shoulder_top,
            body_rgt_flat,
            body_fwd_flat,
            head_rgt,
            head_up,
            head_fwd,
            head_center_y,
        ) = Self::compute_torso_frame(state, anim);

        let has_light_front = !matches!(pattern, FurPattern::Solid);
        let front_fur = if has_light_front { belly } else { fur };
        let paw_col = match pattern {
            FurPattern::Classic | FurPattern::TwoTone => marking,
            FurPattern::Striped | FurPattern::Solid => fur,
        };

        // 1. Крупная (+25%) скульптурная голова, вращающаяся строго вокруг шейного шарнира head_pivot,
        // с глазами на фактической высоте камеры state.eye_pos.y
        const HS: f32 = 1.24;
        let head_pivot = Vec3::new(state.eye_pos.x, head_center_y, state.eye_pos.z)
            - body_fwd_flat * (0.018 + 0.020 * anim.crouch_blend);
        let skull_center = head_pivot + head_up * 0.112 + head_fwd * 0.016;

        // (y_off, z_off, rx, rz_front, rz_back) — пропорционально увеличено на ~24%, затылок и макушка плавные
        let skull_profile: [(f32, f32, f32, f32, f32); 7] = [
            (-0.102, -0.008, 0.066, 0.064, 0.068),
            (-0.068, -0.002, 0.105, 0.095, 0.100),
            (-0.026, 0.005, 0.128, 0.106, 0.114),
            (0.016, 0.002, 0.115, 0.100, 0.108),
            (0.052, -0.008, 0.088, 0.084, 0.094),
            (0.076, -0.015, 0.054, 0.054, 0.062),
            (0.086, -0.018, 0.018, 0.018, 0.020),
        ];

        const H_SIDES: usize = 16;
        const H_RINGS: usize = 7;
        let mut h_pts = [Vec3::ZERO; H_RINGS * H_SIDES];
        let mut h_norms = [Vec3::ZERO; H_RINGS * H_SIDES];

        for (r, &(y_off, z_off, rx, rz_f, rz_b)) in skull_profile.iter().enumerate() {
            for s in 0..H_SIDES {
                let phi = (s as f32 / H_SIDES as f32) * std::f32::consts::TAU;
                let (sp, cp) = phi.sin_cos();
                let rz = if cp >= 0.0 { rz_f } else { rz_b };
                let front_pinch = if r >= 3 && cp > 0.0 { 1.0 - 0.10 * cp } else { 1.0 };
                h_pts[r * H_SIDES + s] = skull_center
                    + head_up * y_off
                    + head_fwd * (z_off + cp * rz)
                    + head_rgt * (sp * rx * front_pinch);
            }
        }

        for r in 0..(H_RINGS - 1) {
            for s in 0..H_SIDES {
                let s_next = (s + 1) % H_SIDES;
                let i00 = r * H_SIDES + s;
                let i10 = r * H_SIDES + s_next;
                let i11 = (r + 1) * H_SIDES + s_next;
                let i01 = (r + 1) * H_SIDES + s;

                let p00 = h_pts[i00];
                let p10 = h_pts[i10];
                let p11 = h_pts[i11];
                let p01 = h_pts[i01];
                let qc = (p00 + p10 + p11 + p01) * 0.25;
                let out = qc - skull_center;
                let mut fn_v = (p10 - p00).cross(p01 - p00);
                if fn_v.length_squared() < 1e-9 {
                    fn_v = (p11 - p10).cross(p01 - p10);
                }
                if fn_v.dot(out) < 0.0 {
                    fn_v = -fn_v;
                }
                let fn_u = fn_v.normalize_or_zero();
                h_norms[i00] += fn_u;
                h_norms[i10] += fn_u;
                h_norms[i11] += fn_u;
                h_norms[i01] += fn_u;
            }
        }
        for i in 0..h_norms.len() {
            let n = h_norms[i].normalize_or_zero();
            h_norms[i] = if n.length_squared() < 1e-4 {
                (h_pts[i] - skull_center).normalize_or_zero()
            } else {
                n
            };
        }

        for r in 0..(H_RINGS - 1) {
            for s in 0..H_SIDES {
                let s_next = (s + 1) % H_SIDES;
                let i00 = r * H_SIDES + s;
                let i10 = r * H_SIDES + s_next;
                let i11 = (r + 1) * H_SIDES + s_next;
                let i01 = (r + 1) * H_SIDES + s;
                let qc = (h_pts[i00] + h_pts[i10] + h_pts[i11] + h_pts[i01]) * 0.25;
                let out = (qc - skull_center).normalize_or_zero();

                let mid_phi = ((s as f32 + 0.5) / H_SIDES as f32) * std::f32::consts::TAU;
                let cos_f = mid_phi.cos();
                let q_col = if has_light_front && ((r == 0 && cos_f > -0.35) || (r == 1 && cos_f > 0.05)) {
                    front_fur
                } else {
                    fur
                };

                Self::push_smooth_quad(
                    &mut verts,
                    h_pts[i00],
                    h_pts[i10],
                    h_pts[i11],
                    h_pts[i01],
                    h_norms[i00],
                    h_norms[i10],
                    h_norms[i11],
                    h_norms[i01],
                    out,
                    q_col,
                    0.0,
                    0.18,
                    0.0,
                );
            }
        }

        let crown_apex = skull_center + head_up * 0.090 - head_fwd * 0.018;
        for s in 0..H_SIDES {
            let s_next = (s + 1) % H_SIDES;
            let i0 = (H_RINGS - 1) * H_SIDES + s;
            let i1 = (H_RINGS - 1) * H_SIDES + s_next;
            Self::push_smooth_tri(
                &mut verts,
                crown_apex,
                h_pts[i0],
                h_pts[i1],
                head_up,
                h_norms[i0],
                h_norms[i1],
                head_up,
                fur,
                0.0,
                0.18,
                0.0,
            );
        }
        let chin_apex = skull_center - head_up * 0.106 - head_fwd * 0.008;
        for s in 0..H_SIDES {
            let s_next = (s + 1) % H_SIDES;
            Self::push_smooth_tri(
                &mut verts,
                chin_apex,
                h_pts[s_next],
                h_pts[s],
                -head_up,
                h_norms[s_next],
                h_norms[s],
                -head_up,
                front_fur,
                0.0,
                0.18,
                0.0,
            );
        }

        // Выразительный тройной пышный чубчик на лбу между ушами
        for &(side_off, fwd_off, up_rise, len_fwd, w_base) in &[
            (0.0f32, 0.004f32, 0.034f32, 0.074f32, 0.032f32),
            (-0.022, 0.008, 0.024, 0.056, 0.022),
            (0.022, 0.008, 0.024, 0.056, 0.022),
        ] {
            let tuft_b = skull_center + head_up * 0.068 + head_fwd * fwd_off + head_rgt * side_off;
            let tuft_m = tuft_b + head_up * (up_rise * 0.85) + head_fwd * (len_fwd * 0.55) + head_rgt * (side_off * 0.35);
            let tuft_t = tuft_b + head_up * up_rise + head_fwd * len_fwd + head_rgt * (side_off * 0.70);
            let ft_dir = (tuft_t - tuft_b).normalize_or_zero();
            let ft_z = ft_dir.cross(head_rgt).normalize_or_zero();
            Self::add_smooth_loft(
                &mut verts,
                &[
                    (tuft_b, w_base, w_base * 0.48, fur),
                    (tuft_m, w_base * 0.68, w_base * 0.36, fur),
                    (tuft_t, 0.003, 0.002, fur),
                ],
                head_rgt,
                ft_z,
                8,
                false,
                true,
                0.0,
                0.18,
                0.0,
            );
        }

        // Мягкие двойные кисточки меха на щёчках
        for sgn in [-1.0f32, 1.0] {
            for (k_off_y, k_off_z, k_len, k_r) in [(-0.032f32, 0.012f32, 0.050f32, 0.026f32), (-0.054, -0.002, 0.042, 0.020)] {
                let tuft_base = skull_center + head_rgt * (sgn * 0.098) + head_up * k_off_y + head_fwd * k_off_z;
                let tuft_tip = tuft_base + head_rgt * (sgn * k_len) - head_up * 0.014 - head_fwd * 0.024;
                let t_dir = (tuft_tip - tuft_base).normalize_or_zero();
                let mut t_ax_z = t_dir.cross(head_up).normalize_or_zero();
                if t_ax_z.length_squared() < 1e-4 {
                    t_ax_z = head_fwd;
                }
                let t_ax_x = t_ax_z.cross(t_dir).normalize_or_zero();
                Self::add_smooth_loft(
                    &mut verts,
                    &[
                        (tuft_base, k_r, k_r * 0.9, front_fur),
                        (tuft_base.lerp(tuft_tip, 0.55), k_r * 0.65, k_r * 0.60, front_fur),
                        (tuft_tip, 0.004, 0.004, front_fur),
                    ],
                    t_ax_x,
                    t_ax_z,
                    8,
                    false,
                    true,
                    0.0,
                    0.16,
                    0.0,
                );
            }
        }

        // 1.2. Мордочка (стандарт ~0.95 как прошлый максимум, предел 1.5 в 1.5 раза длиннее; нос без Z-fighting!)
        let muzzle_len = 0.028 + muzzle_t * 0.088;
        let m_base = skull_center + head_fwd * (0.062 * HS) - head_up * 0.020;
        let m_tip = m_base + head_fwd * muzzle_len - head_up * (0.008 + 0.005 * muzzle_t);
        let m_dir = (m_tip - m_base).normalize_or_zero();
        let m_ax_x = head_rgt;
        let m_ax_y = m_dir.cross(m_ax_x).normalize_or_zero();

        let m_rx0 = (0.056 - muzzle_t * 0.005).max(0.036);
        let m_ry0 = (0.033 - muzzle_t * 0.002).max(0.022);
        let m_rx1 = (0.026 - muzzle_t * 0.004).max(0.016);
        let m_ry1 = (0.019 - muzzle_t * 0.003).max(0.012);

        Self::add_smooth_loft(
            &mut verts,
            &[
                (m_base, m_rx0, m_ry0, fur),
                (m_base.lerp(m_tip, 0.35), m_rx0 * 0.85, m_ry0 * 0.88, fur),
                (m_base.lerp(m_tip, 0.72), m_rx1 * 1.18, m_ry1 * 1.15, fur),
                (m_base.lerp(m_tip, 0.96), m_rx1 * 0.92, m_ry1 * 0.92, fur),
                (m_tip, 0.012, 0.009, fur),
            ],
            m_ax_x,
            m_ax_y,
            12,
            false,
            false,
            0.0,
            0.20,
            0.0,
        );

        let jaw_base = m_base - head_up * 0.020;
        let jaw_tip = m_tip - head_up * 0.014 - head_fwd * (muzzle_len * 0.14);
        let j_dir = (jaw_tip - jaw_base).normalize_or_zero();
        if j_dir.length_squared() > 1e-4 {
            let j_ax_y = j_dir.cross(head_rgt).normalize_or_zero();
            Self::add_smooth_loft(
                &mut verts,
                &[
                    (jaw_base, m_rx0 * 0.86, 0.019, front_fur),
                    (jaw_base.lerp(jaw_tip, 0.55), m_rx0 * 0.66, 0.014, front_fur),
                    (jaw_tip, m_rx1 * 0.72, 0.009, front_fur),
                ],
                head_rgt,
                j_ax_y,
                10,
                false,
                true,
                0.0,
                0.18,
                0.0,
            );
        }

        for sgn in [-1.0f32, 1.0] {
            let pad_c = m_base.lerp(m_tip, 0.60)
                + head_rgt * (sgn * (0.017 - muzzle_t * 0.002).max(0.010))
                - head_up * 0.009;
            Self::add_smooth_loft(
                &mut verts,
                &[
                    (pad_c - head_fwd * (muzzle_len * 0.22), 0.015, 0.012, front_fur),
                    (pad_c, (0.021 - muzzle_t * 0.002).max(0.013), 0.015, front_fur),
                    (pad_c + head_fwd * (muzzle_len * 0.22), 0.009, 0.008, front_fur),
                ],
                head_rgt,
                head_up,
                10,
                true,
                true,
                0.0,
                0.16,
                0.0,
            );
        }

        // Носик плавно сужается в скруглённый сатиновый купол (без плоской 10-угольной площадки-блика на кончике!)
        let nose_back = m_tip - head_fwd * 0.002 + head_up * 0.002;
        let nose_mid = m_tip + head_fwd * 0.005 + head_up * 0.003;
        let nose_dome = m_tip + head_fwd * 0.011 + head_up * 0.002;
        let nose_tip = m_tip + head_fwd * 0.015 + head_up * 0.001;
        Self::add_smooth_loft(
            &mut verts,
            &[
                (nose_back, 0.015, 0.011, marking),
                (nose_mid, 0.016, 0.012, marking),
                (nose_dome, 0.010, 0.008, marking),
                (nose_tip, 0.0015, 0.0012, marking),
            ],
            head_rgt,
            head_up,
            10,
            true,
            true,
            0.0,
            0.42,
            0.0,
        );

        // 1.3. Живые выразительные гармоничные глаза (естественная миндалевидная форма без анимешности)
        let dark_lash = [0.05, 0.05, 0.07, 1.0];
        let sclera_col = [0.97, 0.98, 1.0, 1.0];
        let iris_bright = [
            (eye_col[0] * 1.15 + 0.08).clamp(0.0, 1.0),
            (eye_col[1] * 1.15 + 0.08).clamp(0.0, 1.0),
            (eye_col[2] * 1.15 + 0.08).clamp(0.0, 1.0),
            1.0,
        ];
        let catchlight_col = [1.0, 1.0, 1.0, 1.0];
        let catchlight_emit = (0.22 + eye_emit * 0.35).min(0.70);

        for sgn in [-1.0f32, 1.0] {
            let eye_rgt = (head_rgt * 0.84 - head_fwd * (sgn * 0.54)).normalize();
            let eye_up = (head_up * 0.98 + eye_rgt * (sgn * 0.14)).normalize();
            let eye_fwd = eye_up.cross(eye_rgt).normalize();
            let eye_center = skull_center + head_fwd * (0.071 * HS) + head_rgt * (sgn * (0.046 * HS)) + head_up * 0.010;

            if pattern == FurPattern::TwoTone {
                Self::add_oval_disc(
                    &mut verts,
                    eye_center - eye_fwd * 0.003,
                    eye_rgt,
                    eye_up,
                    eye_fwd,
                    0.036,
                    0.034,
                    0.004,
                    12,
                    marking,
                    0.0,
                    0.22,
                    0.0,
                );
            }

            Self::add_oval_disc(
                &mut verts,
                eye_center + eye_up * 0.001 + eye_rgt * (sgn * 0.001) - eye_fwd * 0.001,
                eye_rgt,
                eye_up,
                eye_fwd,
                0.0335,
                0.0305,
                0.0050,
                14,
                dark_lash,
                0.0,
                0.35,
                0.0,
            );

            Self::add_oval_disc(
                &mut verts,
                eye_center + eye_fwd * 0.0025,
                eye_rgt,
                eye_up,
                eye_fwd,
                0.0295,
                0.0265,
                0.0038,
                14,
                sclera_col,
                0.04,
                0.65,
                0.0,
            );

            let iris_c = eye_center - eye_rgt * (sgn * 0.0018) + eye_fwd * 0.0050;
            Self::add_oval_disc(
                &mut verts,
                iris_c,
                eye_rgt,
                eye_up,
                eye_fwd,
                0.0210,
                0.0215,
                0.0028,
                14,
                eye_col,
                eye_emit * 0.85,
                0.85,
                0.06,
            );
            Self::add_oval_disc(
                &mut verts,
                iris_c - eye_up * 0.0030 + eye_fwd * 0.0016,
                eye_rgt,
                eye_up,
                eye_fwd,
                0.0150,
                0.0125,
                0.0020,
                12,
                iris_bright,
                (eye_emit * 0.95).min(1.05),
                0.88,
                0.08,
            );

            let pupil_rx = 0.0090 + (1.5 - muzzle_t).max(0.0) * 0.0014;
            Self::add_oval_disc(
                &mut verts,
                iris_c + eye_fwd * 0.0036,
                eye_rgt,
                eye_up,
                eye_fwd,
                pupil_rx,
                0.0135,
                0.0018,
                12,
                [0.03, 0.03, 0.05, 1.0],
                0.0,
                0.96,
                0.0,
            );

            // Одиночный компактный естественный световой блик на роговице без анимешных искр и двойных кругов
            Self::add_oval_disc(
                &mut verts,
                iris_c - eye_rgt * (sgn * 0.0048) + eye_up * 0.0062 + eye_fwd * 0.0052,
                eye_rgt,
                eye_up,
                eye_fwd,
                0.0032,
                0.0034,
                0.0014,
                10,
                catchlight_col,
                catchlight_emit,
                0.95,
                0.0,
            );

            Self::add_oriented_box(
                &mut verts,
                eye_center + eye_up * 0.033 - eye_rgt * (sgn * 0.002) + eye_fwd * 0.001,
                eye_rgt,
                eye_up,
                eye_fwd,
                Vec3::new(0.024, 0.0038, 0.008),
                marking,
                0.0,
                0.25,
                0.0,
            );
        }

        if pattern == FurPattern::Striped {
            for off_x in [-0.028f32, 0.0, 0.028] {
                Self::add_oriented_box(
                    &mut verts,
                    skull_center + head_up * 0.076 + head_rgt * off_x + head_fwd * 0.024,
                    head_rgt,
                    head_up,
                    head_fwd,
                    Vec3::new(0.006, 0.006, 0.034),
                    marking,
                    0.0,
                    0.22,
                    0.0,
                );
            }
        }

        // 1.4. Сглаженные уши (стандарт 1.35, макс 2.1 ~ в 1.5 раза больше, высота под потолок приседа)
        for sgn in [-1.0f32, 1.0] {
            let ear_base = skull_center + head_up * 0.056 + head_rgt * (sgn * 0.068) - head_fwd * 0.012;
            let up_rise = (0.020 + 0.046 * ear_sc).min(0.104);
            let out_flare = sgn * (0.016 + 0.052 * ear_sc);
            let back_sweep = -(0.008 + 0.020 * ear_sc).min(0.048);
            let ear_tip = ear_base + head_up * up_rise + head_rgt * out_flare + head_fwd * back_sweep;
            let ear_low = ear_base.lerp(ear_tip, 0.28) + head_rgt * (sgn * 0.005);
            let ear_mid = ear_base.lerp(ear_tip, 0.68);

            let e_dir = (ear_tip - ear_base).normalize_or_zero();
            let e_ax_x = head_fwd.cross(e_dir).normalize_or_zero();
            let e_ax_z = e_dir.cross(e_ax_x).normalize_or_zero();

            let ear_w0 = 0.034 * (0.65 + 0.35 * ear_sc).min(1.45);
            let ear_t0 = 0.019 * (0.76 + 0.24 * ear_sc).min(1.35);
            let tip_col = if matches!(pattern, FurPattern::Classic | FurPattern::Striped | FurPattern::Solid) {
                marking
            } else {
                fur
            };

            Self::add_smooth_loft(
                &mut verts,
                &[
                    (ear_base, ear_w0 * 0.92, ear_t0, fur),
                    (ear_low, ear_w0 * 1.04, ear_t0 * 0.92, fur),
                    (ear_mid, ear_w0 * 0.50, ear_t0 * 0.54, tip_col),
                    (ear_tip, 0.006, 0.004, tip_col),
                ],
                e_ax_x,
                e_ax_z,
                10,
                false,
                true,
                0.0,
                0.18,
                0.0,
            );

            let inner_col = if pattern == FurPattern::Solid { belly } else { front_fur };
            let in_base = ear_base + e_ax_z * (ear_t0 * 0.56);
            let in_low = ear_low + e_ax_z * (ear_t0 * 0.56);
            let in_tip = ear_base.lerp(ear_tip, 0.78) + e_ax_z * (ear_t0 * 0.32);
            Self::add_smooth_loft(
                &mut verts,
                &[
                    (in_base, ear_w0 * 0.55, ear_t0 * 0.38, inner_col),
                    (in_low, ear_w0 * 0.62, ear_t0 * 0.36, inner_col),
                    (in_tip, 0.006, 0.004, inner_col),
                ],
                e_ax_x,
                e_ax_z,
                8,
                false,
                true,
                0.0,
                0.15,
                0.0,
            );
        }

        // 2. Короткая герметичная шея проходит строго через шейный шарнир head_pivot внутрь груди и внутрь черепа
        let neck_bot = shoulder_top - torso_up * 0.014;
        let neck_mid = head_pivot;
        let neck_top = skull_center - head_up * 0.042;
        if (neck_top - neck_bot).length_squared() > 1e-5 {
            Self::add_smooth_loft(
                &mut verts,
                &[
                    (neck_bot, 0.072, 0.066, fur),
                    (neck_mid, 0.058, 0.056, fur),
                    (neck_top, 0.054, 0.052, fur),
                ],
                torso_rgt,
                torso_fwd,
                12,
                true,
                true,
                0.0,
                0.18,
                0.0,
            );
        }

        // 3. Торс со скруглённым тазом и плавными наклонными плечами (без плоского столика сверху и резкой полки таза!)
        let pelvis_bot = pelvis_pos - torso_up * 0.068;
        let pelvis_mid = pelvis_pos - torso_up * 0.022;
        let waist_pos = pelvis_pos + torso_up * (torso_len * 0.42);
        let chest_upper = shoulder_top - torso_up * 0.032;
        let collar_mid = shoulder_top + torso_up * 0.006;
        let collar_top = shoulder_top + torso_up * 0.028;
        Self::add_smooth_loft(
            &mut verts,
            &[
                (pelvis_bot, 0.072, 0.062, fur),
                (pelvis_mid, 0.126, 0.086, fur),
                (pelvis_pos + torso_up * 0.030, 0.124, 0.088, fur),
                (pelvis_pos.lerp(waist_pos, 0.55), 0.110, 0.078, fur),
                (waist_pos, 0.100, 0.072, fur),
                (waist_pos.lerp(chest_upper, 0.55), 0.130, 0.086, fur),
                (chest_upper, 0.144, 0.090, fur),
                (collar_mid, 0.104, 0.074, fur),
                (collar_top, 0.064, 0.058, fur),
            ],
            torso_rgt,
            torso_fwd,
            14,
            true,
            true,
            0.0,
            0.18,
            0.0,
        );

        // Светлое брюшко и воротник/грудка
        if has_light_front {
            let belly_bot = pelvis_pos + torso_up * (torso_len * 0.04) + torso_fwd * 0.066;
            let belly_mid = pelvis_pos + torso_up * (torso_len * 0.36) + torso_fwd * 0.074;
            let belly_top = pelvis_pos + torso_up * (torso_len * 0.64) + torso_fwd * 0.072;
            let ruff_top = shoulder_top - torso_up * 0.012 + torso_fwd * 0.060;
            Self::add_smooth_loft(
                &mut verts,
                &[
                    (belly_bot, 0.056, 0.022, belly),
                    (belly_mid, 0.066, 0.024, belly),
                    (belly_top, 0.070, 0.024, belly),
                    (ruff_top, 0.048, 0.018, belly),
                ],
                torso_rgt,
                torso_fwd,
                10,
                true,
                true,
                0.0,
                0.15,
                0.0,
            );
        }

        if pattern == FurPattern::Striped {
            for sgn in [-1.0f32, 1.0] {
                for row in [0.30f32, 0.48] {
                    Self::add_oriented_box(
                        &mut verts,
                        pelvis_pos + torso_up * (torso_len * row) + torso_rgt * (sgn * 0.112),
                        torso_rgt,
                        torso_up,
                        torso_fwd,
                        Vec3::new(0.008, 0.018, 0.056),
                        marking,
                        0.0,
                        0.22,
                        0.0,
                    );
                }
            }
        } else if pattern == FurPattern::Solid {
            let chest_emblem = pelvis_pos + torso_up * (torso_len * 0.42) + torso_fwd * 0.086;
            Self::add_oriented_box(
                &mut verts,
                chest_emblem,
                torso_rgt,
                torso_up,
                torso_fwd,
                Vec3::new(0.022, 0.044, 0.008),
                marking,
                eye_emit * 0.65,
                0.35,
                0.0,
            );
        }

        // 4. Анимированный сглаженный пушистый хвост (стандарт 1.45, предел 2.1 — ~1.5x больше!)
        let t_p0 = pelvis_pos + torso_up * 0.055 - torso_fwd * 0.078;
        let wag_amp = 0.045 + 0.055 * anim.move_blend.min(1.0);
        let side_curl = 0.055 * tail_sc;
        let sway = anim.tail_phase.sin() * wag_amp * tail_sc + side_curl;
        let lift = 0.07 * anim.move_blend.min(1.0) + 0.13 * anim.air_blend + 0.05 * anim.swim_blend;

        let t_len = 0.14 + 0.25 * tail_sc;
        let t_rad = 0.032 + 0.034 * tail_sc;
        let t_p1 = t_p0
            - torso_fwd * (t_len * 0.28)
            - torso_up * (0.04 - lift * 0.18)
            + torso_rgt * (sway * 0.25);
        let t_p2 = t_p1
            - torso_fwd * (t_len * 0.32)
            + torso_up * (0.05 + lift * 0.38)
            + torso_rgt * (sway * 0.58);
        let t_p3 = t_p2
            - torso_fwd * (t_len * 0.24)
            + torso_up * (0.07 + lift * 0.32)
            + torso_rgt * (sway * 0.85);
        let t_p4 = t_p3
            - torso_fwd * (t_len * 0.16)
            + torso_up * (0.06 + lift * 0.24)
            + torso_rgt * sway;

        let tail_c1 = fur;
        let tail_c2 = match pattern {
            FurPattern::Striped => marking,
            _ => fur,
        };
        let tail_c3 = match pattern {
            FurPattern::Classic | FurPattern::Striped => belly,
            FurPattern::TwoTone => marking,
            FurPattern::Solid => fur,
        };
        let tail_t0 = (t_p1 - t_p0).normalize_or_zero();
        let tail_z0 = tail_t0.cross(torso_rgt).normalize_or_zero();
        Self::add_smooth_loft(
            &mut verts,
            &[
                (t_p0, 0.030, 0.028, tail_c1),
                (t_p1, t_rad * 0.72, t_rad * 0.68, tail_c1),
                (t_p2, t_rad, t_rad * 0.94, tail_c2),
                (t_p3, t_rad * 0.76, t_rad * 0.72, tail_c3),
                (t_p4, 0.006, 0.006, tail_c3),
            ],
            torso_rgt,
            tail_z0,
            12,
            true,
            true,
            0.0,
            0.15,
            0.0,
        );

        // 5. Плавные руки и сглаженные плечевые суставы (дельтовидный мост внутрь груди без отрывистых углов!)
        let arm_swing_amp = (0.58 * anim.move_blend * (1.0 - anim.swim_blend)
            + 0.85 * anim.swim_blend)
            .clamp(0.0, 0.95);

        for (side_idx, sgn) in [-1.0f32, 1.0].iter().enumerate() {
            let is_right = side_idx == 1;
            let phase = anim.walk_phase + if is_right { 0.0 } else { std::f32::consts::PI };

            let arm_socket = shoulder_top - torso_up * 0.048 + torso_rgt * (*sgn * 0.118);
            let shoulder_pos = shoulder_top - torso_up * 0.062 + torso_rgt * (*sgn * 0.162);

            let mut swing_fwd = phase.sin() * arm_swing_amp * (1.0 - 0.65 * anim.air_blend);
            let mut out_flare = 0.045 + 0.12 * anim.air_blend + 0.16 * anim.swim_blend;
            let mut elbow_bend = 0.20 + 0.25 * anim.move_blend + 0.28 * anim.crouch_blend;

            if is_right && anim.lantern_blend > 0.01 {
                let lb = anim.lantern_blend;
                swing_fwd = swing_fwd * (1.0 - lb) + 0.85 * lb;
                elbow_bend = elbow_bend * (1.0 - lb) + 0.65 * lb;
                out_flare = out_flare * (1.0 - lb) + 0.02 * lb;
            }

            let upper_dir = (-torso_up * (1.0 - 0.3 * anim.swim_blend)
                + torso_fwd * swing_fwd
                + torso_rgt * (*sgn * out_flare))
                .normalize();
            let upper_len = 0.265;
            let elbow_pos = shoulder_pos + upper_dir * upper_len;

            let arm_rgt = (torso_fwd.cross(upper_dir)).normalize_or_zero();
            let arm_rgt = if arm_rgt.length_squared() < 1e-4 { torso_rgt } else { arm_rgt };
            let arm_fwd = upper_dir.cross(arm_rgt).normalize();

            // Плавное плечо как единый изогнутый лофт из глубины груди до локтя (без пересекающихся зубцов)
            let mid_arm_col = if pattern == FurPattern::Striped { marking } else { fur };
            let sh_curve = arm_socket.lerp(shoulder_pos, 0.65) + torso_up * 0.008;
            let sh_drop = shoulder_pos + upper_dir * 0.035;
            Self::add_smooth_loft(
                &mut verts,
                &[
                    (arm_socket, 0.042, 0.044, fur),
                    (sh_curve, 0.040, 0.042, fur),
                    (sh_drop, 0.037, 0.039, fur),
                    (shoulder_pos.lerp(elbow_pos, 0.45), 0.034, 0.036, mid_arm_col),
                    (shoulder_pos.lerp(elbow_pos, 0.58), 0.033, 0.035, fur),
                    (elbow_pos, 0.030, 0.032, fur),
                ],
                torso_up,
                arm_fwd,
                10,
                true,
                true,
                0.0,
                0.18,
                0.0,
            );

            let fore_dir = (upper_dir + torso_fwd * elbow_bend).normalize();
            let fore_len = 0.24;
            let wrist_pos = elbow_pos + fore_dir * fore_len;
            let f_rgt = (torso_fwd.cross(fore_dir)).normalize_or_zero();
            let f_rgt = if f_rgt.length_squared() < 1e-4 { torso_rgt } else { f_rgt };
            let f_fwd = fore_dir.cross(f_rgt).normalize();

            let forearm_col = match pattern {
                FurPattern::Classic => marking,
                _ => fur,
            };
            let cuff_col = if matches!(pattern, FurPattern::Solid | FurPattern::Striped) {
                marking
            } else {
                forearm_col
            };
            Self::add_smooth_loft(
                &mut verts,
                &[
                    (elbow_pos - fore_dir * 0.016, 0.026, 0.028, forearm_col),
                    (elbow_pos, 0.032, 0.034, forearm_col),
                    (elbow_pos.lerp(wrist_pos, 0.72), 0.027, 0.029, cuff_col),
                    (wrist_pos, 0.025, 0.027, forearm_col),
                ],
                f_rgt,
                f_fwd,
                10,
                true,
                true,
                0.0,
                0.20,
                0.0,
            );

            // Мягкая лапка на конце руки
            let paw_tip = wrist_pos + fore_dir * 0.052;
            Self::add_smooth_loft(
                &mut verts,
                &[
                    (wrist_pos, 0.027, 0.030, paw_col),
                    (wrist_pos.lerp(paw_tip, 0.60), 0.026, 0.028, paw_col),
                    (paw_tip, 0.014, 0.016, paw_col),
                ],
                f_rgt,
                f_fwd,
                10,
                true,
                true,
                0.0,
                0.20,
                0.0,
            );

            if is_right && anim.lantern_blend > 0.15 {
                let glow_col = [1.0, 0.94, 0.78, 1.0];
                Self::add_smooth_loft(
                    &mut verts,
                    &[
                        (paw_tip - fore_dir * 0.01, 0.021, 0.021, glow_col),
                        (paw_tip + fore_dir * 0.032, 0.012, 0.012, glow_col),
                    ],
                    f_rgt,
                    f_fwd,
                    10,
                    true,
                    true,
                    0.95 * anim.lantern_blend,
                    0.4,
                    0.0,
                );
            }
        }

        // 6. Плавные ноги и лапы (та же 2-костная IK кинематика, округлые тазобедренные суставы, стопы на feet_y!)
        let thigh_len = 0.42f32;
        let shin_len = 0.41f32;
        let strafe_mag = anim.strafe_blend.abs().min(1.0);
        let fwd_scale = (1.0 - 0.55 * strafe_mag).max(0.25);
        let stride_len = 0.28 * anim.move_blend * fwd_scale * (1.0 - 0.5 * anim.crouch_blend);
        let strafe_stride = 0.16 * anim.strafe_blend * (1.0 - 0.4 * anim.crouch_blend);
        let step_lift = 0.13 * anim.move_blend;

        for (side_idx, sgn) in [-1.0f32, 1.0].iter().enumerate() {
            let phase = anim.walk_phase + if side_idx == 0 { 0.0 } else { std::f32::consts::PI };
            let hip_pos = pelvis_pos + torso_rgt * (*sgn * 0.086);

            let crouch_stance_fwd = if side_idx == 0 { 0.06 } else { -0.10 }
                * anim.crouch_blend
                * (1.0 - 0.65 * anim.move_blend.min(1.0));
            let crouch_stance_lat = *sgn * (0.092 + 0.024 * anim.crouch_blend) + phase.sin() * strafe_stride;

            let ground_ankle_pos = {
                let stride_off = phase.sin() * stride_len + crouch_stance_fwd;
                let lift_off = phase.cos().max(0.0) * step_lift;
                Vec3::new(feet_origin.x, feet_y + 0.055 + lift_off, feet_origin.z)
                    + body_rgt_flat * crouch_stance_lat
                    + body_fwd_flat * stride_off
            };

            let air_or_swim = anim.air_blend.max(anim.swim_blend);
            let air_kick = if anim.swim_blend > 0.1 {
                phase.sin() * 0.25 * anim.swim_blend
            } else {
                phase.sin() * 0.12 * anim.move_blend
            };
            let air_ankle_pos = hip_pos
                - Vec3::Y * (0.68 - 0.18 * anim.swim_blend)
                + body_fwd_flat * (air_kick - 0.10 * anim.air_blend - 0.45 * anim.swim_blend);

            let ankle_pos = ground_ankle_pos.lerp(air_ankle_pos, air_or_swim);

            let diff = ankle_pos - hip_pos;
            let raw_dist = diff.length().max(0.05);
            let max_reach = thigh_len + shin_len - 0.004;
            let d = raw_dist.clamp(0.05, max_reach);
            let dir = diff / raw_dist;

            let raw_knee_aim = (body_fwd_flat + body_rgt_flat * (*sgn * (0.08 + 0.42 * anim.crouch_blend))).normalize();
            let mut bend_dir = raw_knee_aim - dir * raw_knee_aim.dot(dir);
            if bend_dir.length_squared() < 1e-5 {
                bend_dir = Vec3::Y;
            } else {
                bend_dir = bend_dir.normalize();
            }

            let cos_a = ((thigh_len * thigh_len + d * d - shin_len * shin_len) / (2.0 * thigh_len * d))
                .clamp(-1.0, 1.0);
            let sin_a = (1.0 - cos_a * cos_a).max(0.0).sqrt();

            let knee_pos = hip_pos + dir * (thigh_len * cos_a) + bend_dir * (thigh_len * sin_a);

            // Сглаженное бедро с мягким шаровым верхом, уходящим в закруглённый таз
            let t_dir = (knee_pos - hip_pos).normalize_or_zero();
            let t_rgt = body_rgt_flat;
            let t_fwd = t_dir.cross(t_rgt).normalize_or_zero();
            let thigh_mid_col = if pattern == FurPattern::Striped { marking } else { fur };
            Self::add_smooth_loft(
                &mut verts,
                &[
                    (knee_pos, 0.043, 0.047, fur),
                    (knee_pos.lerp(hip_pos, 0.44), 0.055, 0.060, thigh_mid_col),
                    (knee_pos.lerp(hip_pos, 0.56), 0.057, 0.062, fur),
                    (hip_pos - t_dir * 0.012, 0.062, 0.066, fur),
                    (hip_pos - t_dir * 0.046, 0.042, 0.046, fur),
                ],
                t_rgt,
                t_fwd,
                10,
                true,
                true,
                0.0,
                0.18,
                0.0,
            );

            // Сглаженная голень со скруглённым коленом
            let s_dir = (ankle_pos - knee_pos).normalize_or_zero();
            let s_fwd = s_dir.cross(body_rgt_flat).normalize_or_zero();
            let shin_col = match pattern {
                FurPattern::Classic => marking,
                _ => fur,
            };
            let ankle_band_col = if matches!(pattern, FurPattern::Solid | FurPattern::Striped) {
                marking
            } else {
                shin_col
            };
            Self::add_smooth_loft(
                &mut verts,
                &[
                    (ankle_pos, 0.032, 0.035, shin_col),
                    (ankle_pos.lerp(knee_pos, 0.25), 0.036, 0.040, ankle_band_col),
                    (ankle_pos.lerp(knee_pos, 0.55), 0.041, 0.045, shin_col),
                    (knee_pos, 0.043, 0.047, shin_col),
                    (knee_pos - s_dir * 0.022, 0.034, 0.038, shin_col),
                ],
                body_rgt_flat,
                s_fwd,
                10,
                true,
                true,
                0.0,
                0.20,
                0.0,
            );

            // Мягкая стопа-лапа (ровно от ankle_pos вниз на 0.055 до feet_y)
            let foot_bot = ankle_pos - Vec3::Y * 0.055 + body_fwd_flat * 0.034;
            let foot_mid = ankle_pos - Vec3::Y * 0.030 + body_fwd_flat * 0.030;
            let foot_top = ankle_pos - Vec3::Y * 0.004 + body_fwd_flat * 0.022;
            Self::add_smooth_loft(
                &mut verts,
                &[
                    (foot_bot, 0.046, 0.090, paw_col),
                    (foot_mid, 0.044, 0.084, paw_col),
                    (foot_top, 0.034, 0.058, paw_col),
                ],
                body_rgt_flat,
                body_fwd_flat,
                10,
                true,
                true,
                0.0,
                0.22,
                0.0,
            );
        }

        verts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_furry_small_tip_caps_not_dropped() {
        let mut nose_verts = Vec::new();
        PlayerModelBuilder::add_smooth_loft(
            &mut nose_verts,
            &[
                (Vec3::ZERO, 0.015, 0.011, [1.0; 4]),
                (Vec3::new(0.0, 0.0, 0.005), 0.016, 0.012, [1.0; 4]),
                (Vec3::new(0.0, 0.0, 0.011), 0.010, 0.008, [1.0; 4]),
                (Vec3::new(0.0, 0.0, 0.015), 0.0015, 0.0012, [1.0; 4]),
            ],
            Vec3::X,
            Vec3::Y,
            10,
            true,
            true,
            0.0,
            0.42,
            0.0,
        );
        assert_eq!(nose_verts.len(), 3 * 10 * 6 + 10 * 3 + 10 * 3);

        let mut tail_verts = Vec::new();
        PlayerModelBuilder::add_smooth_loft(
            &mut tail_verts,
            &[
                (Vec3::ZERO, 0.030, 0.028, [1.0; 4]),
                (Vec3::new(0.0, 0.0, -0.10), 0.055, 0.050, [1.0; 4]),
                (Vec3::new(0.0, 0.05, -0.20), 0.080, 0.075, [1.0; 4]),
                (Vec3::new(0.0, 0.12, -0.28), 0.060, 0.058, [1.0; 4]),
                (Vec3::new(0.0, 0.18, -0.34), 0.006, 0.006, [1.0; 4]),
            ],
            Vec3::X,
            Vec3::Y,
            12,
            true,
            true,
            0.0,
            0.15,
            0.0,
        );
        assert_eq!(tail_verts.len(), 4 * 12 * 6 + 12 * 3 + 12 * 3);
    }
}