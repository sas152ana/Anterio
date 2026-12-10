use glam::Vec3;
use serde::{Deserialize, Serialize};

pub const WINDOW_TITLE: &str = "Anterio";
pub const DEFAULT_WINDOW_WIDTH: u32 = 1600;
pub const DEFAULT_WINDOW_HEIGHT: u32 = 900;

pub const FOV_DEGREES: f32 = 60.0;
pub const FAR_CLIP: f32 = 1000.0;

pub const COLOR_SKY: Vec3 = Vec3::new(0.529, 0.808, 0.922);
pub const COLOR_GROUND: Vec3 = Vec3::new(0.2, 0.5, 0.2);
pub const COLOR_VELOCITY_MIN: Vec3 = Vec3::new(0.0, 0.0, 0.5);
pub const COLOR_VELOCITY_MAX: Vec3 = Vec3::new(1.0, 0.7, 0.8);

pub const UV_SCALE: f32 = 0.05;
pub const CHUNK_SIZE: f32 = 10.0;
pub const MAX_MIRRORS: usize = 512;
pub const MAX_OCCLUDERS: usize = 36;
pub const MAX_ROT_OCCLUDERS: usize = 16;
pub const MAX_GLASS_OCCLUDERS: usize = 24;
pub const MAX_CAM_MEDIA: usize = 4;
pub const MAX_POINT_LIGHTS: usize = 32;
pub const MAX_AREA_LIGHTS: usize = 16;
pub const MAX_LIGHT_PORTALS: usize = 8;
pub const MAX_PORTAL_RENDER_DEPTH: u8 = 12;

pub const DEFAULT_WALL_THICKNESS: f32 = 0.1;
pub const DEFAULT_FOG_DISTANCE: f32 = 100.0;
pub const DEFAULT_SNAP_UNIT: f32 = 0.1;
pub const DEFAULT_FINE_SNAP_UNIT: f32 = 0.01;
pub const CREATIVE_SPEED_MIN: f32 = 0.5;
pub const CREATIVE_SPEED_MAX: f32 = 100.0;
pub const MAX_OBJECT_SPHERE_DIAMETER: f32 = 1000.0;

pub const GRAPHICS_SETTINGS_PATH: &str = "settings/graphics_settings.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FpsLimitMode {
    Auto,
    Unlimited,
    Fixed(u32),
}

impl Default for FpsLimitMode {
    fn default() -> Self {
        Self::Auto
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RenderResolution {
    Native,
    Cap { width: u32, height: u32 },
}

impl Default for RenderResolution {
    fn default() -> Self {
        Self::Native
    }
}

impl RenderResolution {
    pub fn compute_render_size(self, win_w: u32, win_h: u32) -> (u32, u32) {
        let ww = win_w.max(2);
        let wh = win_h.max(2);
        match self {
            Self::Native => (ww, wh),
            Self::Cap { width, height } => {
                let max_w = width.max(2);
                let max_h = height.max(2);
                if ww <= max_w && wh <= max_h {
                    return (ww, wh);
                }
                let sw = max_w as f64 / ww as f64;
                let sh = max_h as f64 / wh as f64;
                let scale = sw.min(sh).min(1.0);
                let rw = ((ww as f64 * scale).round() as u32).clamp(2, ww);
                let rh = ((wh as f64 * scale).round() as u32).clamp(2, wh);
                (rw, rh)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorDisplayInfo {
    pub current_width: u32,
    pub current_height: u32,
    pub current_refresh_hz: u32,
    pub refresh_rate_known: bool,
    pub supported_refresh_rates: Vec<u32>,
    pub supported_resolutions: Vec<(u32, u32)>,
}

impl Default for MonitorDisplayInfo {
    fn default() -> Self {
        Self {
            current_width: DEFAULT_WINDOW_WIDTH,
            current_height: DEFAULT_WINDOW_HEIGHT,
            current_refresh_hz: 60,
            refresh_rate_known: false,
            supported_refresh_rates: vec![60],
            supported_resolutions: vec![(DEFAULT_WINDOW_WIDTH, DEFAULT_WINDOW_HEIGHT)],
        }
    }
}

pub const STANDARD_FPS_OPTIONS: &[u32] = &[
    24, 30, 45, 50, 60, 75, 90, 100, 120, 144, 165, 180, 240, 360,
];

pub const STANDARD_RESOLUTIONS: &[(u32, u32)] = &[
    // 16:9
    (640, 360),
    (854, 480),
    (1024, 576),
    (1280, 720),
    (1366, 768),
    (1600, 900),
    (1920, 1080),
    (2560, 1440),
    (3200, 1800),
    (3840, 2160),
    (5120, 2880),
    (7680, 4320),
    // 16:10
    (1280, 800),
    (1440, 900),
    (1680, 1050),
    (1920, 1200),
    (2560, 1600),
    (3840, 2400),
    (5120, 3200),
    // 21:9
    (1280, 540),
    (1920, 810),
    (2560, 1080),
    (3440, 1440),
    (3840, 1600),
    (5120, 2160),
    (6880, 2880),
    (7680, 3200),
    // 32:9
    (2560, 720),
    (3840, 1080),
    (5120, 1440),
    (7680, 2160),
    // 4:3
    (640, 480),
    (800, 600),
    (1024, 768),
    (1280, 960),
    (1440, 1080),
    (1600, 1200),
    (1920, 1440),
    (2048, 1536),
    (2560, 1920),
    (2880, 2160),
    (3840, 2880),
    (5760, 4320),
    // 5:4
    (1280, 1024),
    (2560, 2048),
    // 3:4
    (480, 640),
    (600, 800),
    (768, 1024),
    (1080, 1440),
    (1200, 1600),
    (1440, 1920),
    (1920, 2560),
    (2160, 2880),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AspectGroup {
    R16x9 = 0,
    R16x10 = 1,
    R21x9 = 2,
    R32x9 = 3,
    R4x3 = 4,
    R5x4 = 5,
    R3x4 = 6,
    Other = 7,
}

pub fn classify_aspect_group(w: u32, h: u32) -> (AspectGroup, String) {
    if w == 0 || h == 0 {
        return (AspectGroup::Other, String::new());
    }
    let r = w as f32 / h as f32;
    let known: &[(f32, AspectGroup, &str)] = &[
        (16.0 / 9.0, AspectGroup::R16x9, "16:9"),
        (16.0 / 10.0, AspectGroup::R16x10, "16:10"),
        (64.0 / 27.0, AspectGroup::R21x9, "21:9"),
        (21.0 / 9.0, AspectGroup::R21x9, "21:9"),
        (32.0 / 9.0, AspectGroup::R32x9, "32:9"),
        (4.0 / 3.0, AspectGroup::R4x3, "4:3"),
        (5.0 / 4.0, AspectGroup::R5x4, "5:4"),
        (3.0 / 4.0, AspectGroup::R3x4, "3:4"),
    ];
    for &(target_r, grp, tag) in known {
        if (r - target_r).abs() / target_r < 0.032 {
            return (grp, tag.to_string());
        }
    }
    let mut a = w;
    let mut b = h;
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    let g = a.max(1);
    (AspectGroup::Other, format!("{}:{}", w / g, h / g))
}

pub fn format_resolution_option_label(w: u32, h: u32) -> String {
    let (_, aspect) = classify_aspect_group(w, h);
    let tier = match (w, h) {
        (1280, 720) => " HD",
        (1920, 1080) => " FHD",
        (2560, 1440) => " QHD",
        (3840, 2160) => " 4K",
        (5120, 2880) => " 5K",
        (7680, 4320) => " 8K",
        _ => "",
    };
    format!("{}x{} ({}{})", w, h, aspect, tier)
}

pub fn build_fps_limit_options(
    monitor: &MonitorDisplayInfo,
    current_mode: FpsLimitMode,
) -> Vec<FpsLimitMode> {
    let mut set = std::collections::BTreeSet::new();
    for &fps in STANDARD_FPS_OPTIONS {
        set.insert(fps);
    }
    if monitor.current_refresh_hz >= 15 && monitor.current_refresh_hz <= 1000 {
        set.insert(monitor.current_refresh_hz);
    }
    for &hz in &monitor.supported_refresh_rates {
        if hz >= 15 && hz <= 1000 {
            set.insert(hz);
        }
    }
    if let FpsLimitMode::Fixed(fps) = current_mode {
        set.insert(fps.clamp(15, 1000));
    }

    let mut out = Vec::with_capacity(set.len() + 2);
    out.push(FpsLimitMode::Auto);
    for hz in set {
        out.push(FpsLimitMode::Fixed(hz));
    }
    out.push(FpsLimitMode::Unlimited);
    out
}

pub fn build_render_resolution_options(
    monitor: &MonitorDisplayInfo,
    current_res: RenderResolution,
) -> Vec<RenderResolution> {
    let mut set = std::collections::BTreeSet::new();
    for &(w, h) in STANDARD_RESOLUTIONS {
        set.insert((w, h));
    }
    if monitor.current_width >= 320 && monitor.current_height >= 200 {
        set.insert((monitor.current_width, monitor.current_height));
    }
    for &(w, h) in &monitor.supported_resolutions {
        if w >= 320 && h >= 200 {
            set.insert((w, h));
        }
    }
    if let RenderResolution::Cap { width, height } = current_res {
        set.insert((width.clamp(320, 16384), height.clamp(240, 16384)));
    }

    let mut sorted: Vec<(u32, u32)> = set.into_iter().collect();
    sorted.sort_unstable_by_key(|&(w, h)| {
        let (grp, _) = classify_aspect_group(w, h);
        (grp, w as u64 * h as u64, w, h)
    });

    let mut out = Vec::with_capacity(sorted.len() + 1);
    out.push(RenderResolution::Native);
    for (w, h) in sorted {
        out.push(RenderResolution::Cap { width: w, height: h });
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphicsPreset {
    Minimum,
    Medium,
    High,
    Ultra,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GraphicsSettings {
    pub lightmap_quality: f32,        // 0..100
    pub gi_intensity: f32,            // 0..100
    pub sun_shadow_quality: f32,      // 0..100
    pub sun_shadow_softness: f32,     // 0..100
    pub stained_glass_quality: f32,   // 0..100
    pub dynamic_light_occlusion: f32, // 0..100
    pub max_mirrors: u32,             // 0..MAX_MIRRORS
    pub mirror_quality: f32,          // 20..100
    pub mirror_bounce: bool,
    pub mirror_fade: f32,             // 0..100 (% attenuation per bounce)
    pub bloom_intensity: f32,         // 0..100
    pub enable_fxaa: bool,
    pub sky_details: bool,
    pub light_worker_hz: u32,         // 10..120
    pub door_smoothness: f32,         // 0..100
    pub fog_distance: f32,            // 20..500
    pub limit_fps: bool,
    pub fps_limit_mode: FpsLimitMode,
    pub render_resolution: RenderResolution,
    pub show_fps: bool,
}

impl Default for GraphicsSettings {
    fn default() -> Self {
        Self::from_preset(GraphicsPreset::High)
    }
}

impl GraphicsSettings {
    pub fn from_preset(preset: GraphicsPreset) -> Self {
        match preset {
            GraphicsPreset::Minimum => Self {
                lightmap_quality: 0.0,
                gi_intensity: 0.0,
                sun_shadow_quality: 10.0,
                sun_shadow_softness: 0.0,
                stained_glass_quality: 0.0,
                dynamic_light_occlusion: 0.0,
                max_mirrors: 0,
                mirror_quality: 25.0,
                mirror_bounce: false,
                mirror_fade: 35.0,
                bloom_intensity: 0.0,
                enable_fxaa: false,
                sky_details: false,
                light_worker_hz: 15,
                door_smoothness: 0.0,
                fog_distance: 60.0,
                limit_fps: true,
                fps_limit_mode: FpsLimitMode::Auto,
                render_resolution: RenderResolution::Native,
                show_fps: false,
            },
            GraphicsPreset::Medium => Self {
                lightmap_quality: 35.0,
                gi_intensity: 35.0,
                sun_shadow_quality: 40.0,
                sun_shadow_softness: 35.0,
                stained_glass_quality: 35.0,
                dynamic_light_occlusion: 35.0,
                max_mirrors: 25,
                mirror_quality: 50.0,
                mirror_bounce: false,
                mirror_fade: 20.0,
                bloom_intensity: 35.0,
                enable_fxaa: true,
                sky_details: true,
                light_worker_hz: 30,
                door_smoothness: 35.0,
                fog_distance: DEFAULT_FOG_DISTANCE,
                limit_fps: true,
                fps_limit_mode: FpsLimitMode::Auto,
                render_resolution: RenderResolution::Native,
                show_fps: false,
            },
            GraphicsPreset::High => Self {
                lightmap_quality: 70.0,
                gi_intensity: 55.0,
                sun_shadow_quality: 70.0,
                sun_shadow_softness: 70.0,
                stained_glass_quality: 70.0,
                dynamic_light_occlusion: 70.0,
                max_mirrors: 60,
                mirror_quality: 75.0,
                mirror_bounce: true,
                mirror_fade: 10.0,
                bloom_intensity: 70.0,
                enable_fxaa: true,
                sky_details: true,
                light_worker_hz: 60,
                door_smoothness: 70.0,
                fog_distance: 250.0,
                limit_fps: true,
                fps_limit_mode: FpsLimitMode::Auto,
                render_resolution: RenderResolution::Native,
                show_fps: false,
            },
            GraphicsPreset::Ultra => Self {
                lightmap_quality: 100.0,
                gi_intensity: 100.0,
                sun_shadow_quality: 100.0,
                sun_shadow_softness: 100.0,
                stained_glass_quality: 100.0,
                dynamic_light_occlusion: 100.0,
                max_mirrors: 512,
                mirror_quality: 100.0,
                mirror_bounce: true,
                mirror_fade: 2.0,
                bloom_intensity: 100.0,
                enable_fxaa: true,
                sky_details: true,
                light_worker_hz: 120,
                door_smoothness: 100.0,
                fog_distance: 500.0,
                limit_fps: true,
                fps_limit_mode: FpsLimitMode::Auto,
                render_resolution: RenderResolution::Native,
                show_fps: false,
            },
        }
    }

    pub fn set_fps_limit_mode(&mut self, mode: FpsLimitMode) {
        self.fps_limit_mode = mode;
        self.limit_fps = !matches!(mode, FpsLimitMode::Unlimited);
        self.clamp_fields();
    }

    pub fn clamp_fields(&mut self) {
        self.lightmap_quality = self.lightmap_quality.clamp(0.0, 100.0);
        self.gi_intensity = self.gi_intensity.clamp(0.0, 100.0);
        self.sun_shadow_quality = self.sun_shadow_quality.clamp(0.0, 100.0);
        self.sun_shadow_softness = self.sun_shadow_softness.clamp(0.0, 100.0);
        self.stained_glass_quality = self.stained_glass_quality.clamp(0.0, 100.0);
        self.dynamic_light_occlusion = self.dynamic_light_occlusion.clamp(0.0, 100.0);
        self.max_mirrors = self.max_mirrors.min(MAX_MIRRORS as u32);
        self.mirror_quality = self.mirror_quality.clamp(20.0, 100.0);
        self.mirror_fade = self.mirror_fade.clamp(0.0, 100.0);
        self.bloom_intensity = self.bloom_intensity.clamp(0.0, 100.0);
        self.light_worker_hz = self.light_worker_hz.clamp(10, 120);
        self.door_smoothness = self.door_smoothness.clamp(0.0, 100.0);
        self.fog_distance = self.fog_distance.clamp(20.0, 500.0);
        if let FpsLimitMode::Fixed(fps) = self.fps_limit_mode {
            self.fps_limit_mode = FpsLimitMode::Fixed(fps.clamp(15, 1000));
        }
        if let RenderResolution::Cap { width, height } = self.render_resolution {
            self.render_resolution = RenderResolution::Cap {
                width: width.clamp(320, 16384),
                height: height.clamp(240, 16384),
            };
        }
        if !self.limit_fps && self.fps_limit_mode == FpsLimitMode::Auto {
            self.fps_limit_mode = FpsLimitMode::Unlimited;
        } else if self.limit_fps && self.fps_limit_mode == FpsLimitMode::Unlimited {
            self.fps_limit_mode = FpsLimitMode::Auto;
        }
    }

    pub fn bake_signature(&self) -> (i32, i32, i32) {
        (
            self.lightmap_quality.round() as i32,
            self.gi_intensity.round() as i32,
            if self.stained_glass_quality < 5.0 { 0 } else { 1 },
        )
    }

    pub fn parse_json_str(content: &str) -> Option<Self> {
        let val = serde_json::from_str::<serde_json::Value>(content).ok()?;
        let mut parsed = serde_json::from_value::<Self>(val.clone()).ok()?;
        if val.get("fps_limit_mode").is_none() {
            parsed.fps_limit_mode = if parsed.limit_fps {
                FpsLimitMode::Auto
            } else {
                FpsLimitMode::Unlimited
            };
        } else if !parsed.limit_fps && parsed.fps_limit_mode == FpsLimitMode::Auto {
            parsed.fps_limit_mode = FpsLimitMode::Unlimited;
        } else if parsed.limit_fps && parsed.fps_limit_mode == FpsLimitMode::Unlimited {
            parsed.fps_limit_mode = FpsLimitMode::Auto;
        }
        parsed.clamp_fields();
        Some(parsed)
    }

    pub fn load_from_file(path: &str) -> Self {
        if let Ok(content) = std::fs::read_to_string(path) {
            if let Some(parsed) = Self::parse_json_str(&content) {
                return parsed;
            }
        }
        if let Some(file_name) = std::path::Path::new(path).file_name() {
            if std::path::Path::new(path) != std::path::Path::new(file_name) {
                if let Ok(content) = std::fs::read_to_string(file_name) {
                    if let Some(parsed) = Self::parse_json_str(&content) {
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
        clean.clamp_fields();
        let json = serde_json::to_string_pretty(&clean).map_err(|e| e.to_string())?;
        std::fs::write(path, json).map_err(|e| e.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SubspaceEnv {
    pub sun_time: f32,
    pub sun_tilt: f32,
    pub sun_rotation: f32,
    pub sun_speed: f32,
}

impl Default for SubspaceEnv {
    fn default() -> Self {
        Self {
            sun_time: 90.0,
            sun_tilt: 20.0,
            sun_rotation: 0.0,
            sun_speed: 0.25,
        }
    }
}

impl SubspaceEnv {
    pub fn clamp_fields(&mut self) {
        if !self.sun_time.is_finite() {
            self.sun_time = 90.0;
        }
        if !self.sun_tilt.is_finite() {
            self.sun_tilt = 20.0;
        }
        if !self.sun_rotation.is_finite() {
            self.sun_rotation = 0.0;
        }
        if !self.sun_speed.is_finite() {
            self.sun_speed = 0.25;
        }
        self.sun_time = self.sun_time.rem_euclid(360.0);
        self.sun_tilt = self.sun_tilt.clamp(-89.0, 89.0);
        self.sun_rotation = self.sun_rotation.rem_euclid(360.0);
        self.sun_speed = self.sun_speed.clamp(-25.0, 25.0);
    }
}