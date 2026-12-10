use glam::{Mat4, Vec3, Vec4};
use winit::keyboard::KeyCode;

use crate::i18n::{tr, Language};
use crate::render::{
    find_char_index_at_x_ex, flush_text_batch, measure_caret_x, upload_rgba_to_gpu, BatchRenderer,
    FurPattern, PlayerAppearance, PlayerModelType, PlayerProfile, SpriteRenderer, TextLabel,
};
use crate::ui::{hsv_to_rgb, rgb_to_hsv, Button, Slider};

const MUZZLE_MIN: f32 = 0.0;
const MUZZLE_MAX: f32 = 1.5;
const EARS_MIN: f32 = 0.4;
const EARS_MAX: f32 = 2.1;
const TAIL_MIN: f32 = 0.25;
const TAIL_MAX: f32 = 2.1;

#[inline]
fn real_to_pct(val: f32, min_r: f32, max_r: f32) -> f32 {
    (((val - min_r) / (max_r - min_r).max(1e-5)) * 100.0)
        .round()
        .clamp(0.0, 100.0)
}

#[inline]
fn pct_to_real(pct: f32, min_r: f32, max_r: f32) -> f32 {
    let t = (pct / 100.0).clamp(0.0, 1.0);
    (min_r + t * (max_r - min_r)).clamp(min_r, max_r)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerPart {
    Primary = 0,
    Secondary = 1,
    Accent = 2,
    Visor = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerMenuFocus {
    None,
    Nickname,
    Password,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerMenuAction {
    None,
    ProfileChanged,
    NicknameChanged,
    SaveAndBack,
}

pub struct PlayerSettingsMenu {
    pub language: Language,
    pub scale: f32,
    pub focus: PlayerMenuFocus,
    pub nickname_locked: bool,
    pub nick_cursor: usize,
    pub pass_cursor: usize,
    pub show_password: bool,
    pub masked_pass_cache: String,

    pub active_part: PlayerPart,
    pub hsv: [f32; 3],
    pub spectrum_tex_id: u32,
    pub dragging_spectrum: bool,
    pub dragging_preview: bool,
    pub last_drag_x: f32,
    pub last_drag_y: f32,
    pub preview_yaw_deg: f32,
    pub preview_pitch_deg: f32,
    pub preview_rect: (f32, f32, f32, f32),

    pub nick_rect: (f32, f32, f32, f32),
    pub pass_rect: (f32, f32, f32, f32),
    pub spectrum_rect: (f32, f32, f32, f32),
    pub part_rects: [(f32, f32, f32, f32); 4],
    pub preset_rects: [(f32, f32, f32, f32); 6],

    pub lbl_title: TextLabel,
    pub lbl_nick_cap: TextLabel,
    pub lbl_nick_val: TextLabel,
    pub lbl_pass_cap: TextLabel,
    pub lbl_pass_val: TextLabel,
    pub lbl_presets_cap: TextLabel,
    pub lbl_preview_hint: TextLabel,
    pub lbl_model_val: TextLabel,
    pub lbl_pattern_val: TextLabel,
    pub part_labels: [TextLabel; 4],

    pub model_box_rect: (f32, f32, f32, f32),
    pub pattern_box_rect: (f32, f32, f32, f32),

    pub btn_show_pass: Button,
    pub btn_model_prev: Button,
    pub btn_model_next: Button,
    pub btn_pattern_prev: Button,
    pub btn_pattern_next: Button,
    pub slider_val: Slider,
    pub slider_r: Slider,
    pub slider_g: Slider,
    pub slider_b: Slider,
    pub slider_emit: Slider,
    pub slider_muzzle: Slider,
    pub slider_ears: Slider,
    pub slider_tail: Slider,
    pub btn_rot_left: Button,
    pub btn_rot_right: Button,
    pub btn_reset: Button,
    pub btn_back: Button,
}

pub const STYLE_PRESETS: [PlayerAppearance; 6] = [
    PlayerAppearance {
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
    },
    PlayerAppearance {
        primary_color: [0.18, 0.20, 0.24, 1.0],
        secondary_color: [0.08, 0.09, 0.11, 1.0],
        accent_color: [1.0, 0.22, 0.14, 1.0],
        visor_color: [0.14, 0.04, 0.04, 1.0],
        accent_emission: 0.92,
        model_type: PlayerModelType::Robot,
        fur_pattern: FurPattern::Classic,
        muzzle_length: 0.95,
        ear_size: 1.35,
        tail_size: 1.40,
    },
    PlayerAppearance {
        primary_color: [0.16, 0.30, 0.24, 1.0],
        secondary_color: [0.10, 0.14, 0.13, 1.0],
        accent_color: [0.22, 1.0, 0.55, 1.0],
        visor_color: [0.04, 0.12, 0.08, 1.0],
        accent_emission: 0.80,
        model_type: PlayerModelType::Robot,
        fur_pattern: FurPattern::Classic,
        muzzle_length: 0.95,
        ear_size: 1.35,
        tail_size: 1.40,
    },
    PlayerAppearance {
        primary_color: [0.14, 0.15, 0.18, 1.0],
        secondary_color: [0.25, 0.22, 0.16, 1.0],
        accent_color: [1.0, 0.76, 0.18, 1.0],
        visor_color: [0.12, 0.10, 0.04, 1.0],
        accent_emission: 0.85,
        model_type: PlayerModelType::Robot,
        fur_pattern: FurPattern::Classic,
        muzzle_length: 0.95,
        ear_size: 1.35,
        tail_size: 1.40,
    },
    PlayerAppearance {
        primary_color: [0.24, 0.20, 0.34, 1.0],
        secondary_color: [0.11, 0.10, 0.16, 1.0],
        accent_color: [0.76, 0.30, 1.0, 1.0],
        visor_color: [0.08, 0.05, 0.14, 1.0],
        accent_emission: 0.95,
        model_type: PlayerModelType::Robot,
        fur_pattern: FurPattern::Classic,
        muzzle_length: 0.95,
        ear_size: 1.35,
        tail_size: 1.40,
    },
    PlayerAppearance {
        primary_color: [0.92, 0.94, 0.98, 1.0],
        secondary_color: [0.35, 0.42, 0.52, 1.0],
        accent_color: [0.25, 0.58, 1.0, 1.0],
        visor_color: [0.05, 0.12, 0.24, 1.0],
        accent_emission: 0.65,
        model_type: PlayerModelType::Robot,
        fur_pattern: FurPattern::Classic,
        muzzle_length: 0.95,
        ear_size: 1.35,
        tail_size: 1.40,
    },
];

pub const FURRY_PRESETS: [PlayerAppearance; 6] = [
    // 0: Рыжий лис
    PlayerAppearance {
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
    },
    // 1: Серый волк
    PlayerAppearance {
        primary_color: [0.45, 0.48, 0.53, 1.0],
        secondary_color: [0.84, 0.86, 0.89, 1.0],
        accent_color: [0.16, 0.17, 0.21, 1.0],
        visor_color: [0.35, 0.85, 1.0, 1.0],
        accent_emission: 0.65,
        model_type: PlayerModelType::Furry,
        fur_pattern: FurPattern::TwoTone,
        muzzle_length: 1.30,
        ear_size: 1.25,
        tail_size: 1.35,
    },
    // 2: Полосатый кот
    PlayerAppearance {
        primary_color: [0.90, 0.58, 0.28, 1.0],
        secondary_color: [0.97, 0.94, 0.86, 1.0],
        accent_color: [0.42, 0.20, 0.09, 1.0],
        visor_color: [0.25, 0.95, 0.42, 1.0],
        accent_emission: 0.50,
        model_type: PlayerModelType::Furry,
        fur_pattern: FurPattern::Striped,
        muzzle_length: 0.32,
        ear_size: 0.95,
        tail_size: 1.15,
    },
    // 3: Снежный песец
    PlayerAppearance {
        primary_color: [0.94, 0.96, 0.99, 1.0],
        secondary_color: [0.76, 0.84, 0.94, 1.0],
        accent_color: [0.32, 0.52, 0.78, 1.0],
        visor_color: [0.22, 0.78, 1.0, 1.0],
        accent_emission: 0.75,
        model_type: PlayerModelType::Furry,
        fur_pattern: FurPattern::Classic,
        muzzle_length: 0.90,
        ear_size: 1.30,
        tail_size: 1.65,
    },
    // 4: Тёмная пантера
    PlayerAppearance {
        primary_color: [0.12, 0.13, 0.17, 1.0],
        secondary_color: [0.20, 0.20, 0.30, 1.0],
        accent_color: [0.72, 0.26, 1.0, 1.0],
        visor_color: [0.85, 0.35, 1.0, 1.0],
        accent_emission: 0.95,
        model_type: PlayerModelType::Furry,
        fur_pattern: FurPattern::Solid,
        muzzle_length: 0.36,
        ear_size: 0.90,
        tail_size: 1.25,
    },
    // 5: Лесная рысь
    PlayerAppearance {
        primary_color: [0.70, 0.60, 0.48, 1.0],
        secondary_color: [0.94, 0.91, 0.85, 1.0],
        accent_color: [0.24, 0.18, 0.14, 1.0],
        visor_color: [1.0, 0.82, 0.24, 1.0],
        accent_emission: 0.60,
        model_type: PlayerModelType::Furry,
        fur_pattern: FurPattern::Striped,
        muzzle_length: 0.40,
        ear_size: 1.80,
        tail_size: 0.48,
    },
];

impl PlayerSettingsMenu {
    pub fn new(win_w: f32, win_h: f32, font_size: f32, profile: &PlayerProfile) -> Self {
        let spectrum_tex_id = generate_player_spectrum_texture();
        let fs = font_size * 0.76;
        let mut menu = Self {
            language: Language::Ru,
            scale: 1.0,
            focus: PlayerMenuFocus::None,
            nickname_locked: false,
            nick_cursor: profile.nickname.chars().count(),
            pass_cursor: profile.password.chars().count(),
            show_password: false,
            masked_pass_cache: String::new(),
            active_part: PlayerPart::Primary,
            hsv: [0.0, 0.0, 0.85],
            spectrum_tex_id,
            dragging_spectrum: false,
            dragging_preview: false,
            last_drag_x: 0.0,
            last_drag_y: 0.0,
            preview_yaw_deg: -65.0,
            preview_pitch_deg: 8.0,
            preview_rect: (0.0, 0.0, 0.0, 0.0),
            nick_rect: (0.0, 0.0, 0.0, 0.0),
            pass_rect: (0.0, 0.0, 0.0, 0.0),
            spectrum_rect: (0.0, 0.0, 0.0, 0.0),
            part_rects: [(0.0, 0.0, 0.0, 0.0); 4],
            preset_rects: [(0.0, 0.0, 0.0, 0.0); 6],
            lbl_title: TextLabel::new(font_size * 1.45, Vec4::ONE),
            lbl_nick_cap: TextLabel::new(fs, Vec4::new(0.85, 0.88, 0.94, 1.0)),
            lbl_nick_val: TextLabel::new(font_size * 0.86, Vec4::ONE),
            lbl_pass_cap: TextLabel::new(fs, Vec4::new(0.85, 0.88, 0.94, 1.0)),
            lbl_pass_val: TextLabel::new(font_size * 0.86, Vec4::ONE),
            lbl_presets_cap: TextLabel::new(fs, Vec4::new(0.85, 0.88, 0.94, 1.0)),
            lbl_preview_hint: TextLabel::new(font_size * 0.72, Vec4::new(0.75, 0.82, 0.90, 1.0)),
            lbl_model_val: TextLabel::new(fs, Vec4::ONE),
            lbl_pattern_val: TextLabel::new(fs, Vec4::ONE),
            part_labels: [
                TextLabel::new(fs, Vec4::ONE),
                TextLabel::new(fs, Vec4::ONE),
                TextLabel::new(fs, Vec4::ONE),
                TextLabel::new(fs, Vec4::ONE),
            ],
            model_box_rect: (0.0, 0.0, 0.0, 0.0),
            pattern_box_rect: (0.0, 0.0, 0.0, 0.0),
            btn_show_pass: Button::new(0.0, 0.0, 90.0, 32.0, "", fs),
            btn_model_prev: Button::new(0.0, 0.0, 38.0, 34.0, "<", fs),
            btn_model_next: Button::new(0.0, 0.0, 38.0, 34.0, ">", fs),
            btn_pattern_prev: Button::new(0.0, 0.0, 38.0, 32.0, "<", fs),
            btn_pattern_next: Button::new(0.0, 0.0, 38.0, 32.0, ">", fs),
            slider_val: Slider::new_discrete(0.0, 0.0, 260.0, 16.0, 5.0, 100.0, 85.0, Some(1.0), "%", "Brightness", fs),
            slider_r: Slider::new_discrete(0.0, 0.0, 260.0, 14.0, 0.0, 255.0, 217.0, Some(1.0), "", "R", fs),
            slider_g: Slider::new_discrete(0.0, 0.0, 260.0, 14.0, 0.0, 255.0, 222.0, Some(1.0), "", "G", fs),
            slider_b: Slider::new_discrete(0.0, 0.0, 260.0, 14.0, 0.0, 255.0, 232.0, Some(1.0), "", "B", fs),
            slider_emit: Slider::new_discrete(0.0, 0.0, 260.0, 16.0, 0.0, 150.0, 72.0, Some(1.0), "%", "Glow", fs),
            slider_muzzle: Slider::new_discrete(0.0, 0.0, 260.0, 14.0, 0.0, 100.0, real_to_pct(0.95, MUZZLE_MIN, MUZZLE_MAX), Some(1.0), "%", "Muzzle", fs),
            slider_ears: Slider::new_discrete(0.0, 0.0, 260.0, 14.0, 0.0, 100.0, real_to_pct(1.35, EARS_MIN, EARS_MAX), Some(1.0), "%", "Ears", fs),
            slider_tail: Slider::new_discrete(0.0, 0.0, 260.0, 14.0, 0.0, 100.0, real_to_pct(1.45, TAIL_MIN, TAIL_MAX), Some(1.0), "%", "Tail", fs),
            btn_rot_left: Button::new(0.0, 0.0, 44.0, 34.0, "<", fs),
            btn_rot_right: Button::new(0.0, 0.0, 44.0, 34.0, ">", fs),
            btn_reset: Button::new(0.0, 0.0, 190.0, 42.0, "", font_size),
            btn_back: Button::new(0.0, 0.0, 230.0, 42.0, "", font_size),
        };
        menu.update_layout(win_w, win_h);
        menu.sync_from_profile(profile);
        menu
    }

    pub fn set_language(&mut self, lang: Language, profile: &PlayerProfile) {
        self.language = lang;
        self.lbl_title.set_text(tr(lang, "PM_TITLE"));
        self.lbl_nick_cap.set_text(tr(lang, "PM_NICKNAME"));
        self.lbl_pass_cap.set_text(tr(lang, "PM_PASSWORD"));
        self.lbl_preview_hint.set_text(tr(lang, "PM_PREVIEW_HINT"));
        self.slider_val.label_prefix = tr(lang, "PM_VAL").to_string();
        self.slider_val.update_label();
        self.slider_muzzle.label_prefix = tr(lang, "PM_FURRY_MUZZLE").to_string();
        self.slider_ears.label_prefix = tr(lang, "PM_FURRY_EARS").to_string();
        self.slider_tail.label_prefix = tr(lang, "PM_FURRY_TAIL").to_string();
        self.btn_reset.label.set_text(tr(lang, "PM_RESET"));
        self.btn_back.label.set_text(tr(lang, "PM_SAVE_BACK"));
        self.sync_from_profile(profile);
    }

    fn sync_model_specific_labels(&mut self, app: &PlayerAppearance) {
        let lang = self.language;
        let is_furry = app.model_type == PlayerModelType::Furry;

        let model_name = match app.model_type {
            PlayerModelType::Robot => tr(lang, "PM_MODEL_ROBOT"),
            PlayerModelType::Furry => tr(lang, "PM_MODEL_FURRY"),
        };
        self.lbl_model_val
            .set_text(&format!("{}: {}", tr(lang, "PM_MODEL_LABEL"), model_name));

        let pat_name = match app.fur_pattern {
            FurPattern::Classic => tr(lang, "PM_PAT_CLASSIC"),
            FurPattern::TwoTone => tr(lang, "PM_PAT_TWOTONE"),
            FurPattern::Striped => tr(lang, "PM_PAT_STRIPED"),
            FurPattern::Solid => tr(lang, "PM_PAT_SOLID"),
        };
        self.lbl_pattern_val
            .set_text(&format!("{}: {}", tr(lang, "PM_FURRY_PATTERN"), pat_name));

        if is_furry {
            self.part_labels[0].set_text(tr(lang, "PM_FURRY_PART_PRIMARY"));
            self.part_labels[1].set_text(tr(lang, "PM_FURRY_PART_SECONDARY"));
            self.part_labels[2].set_text(tr(lang, "PM_FURRY_PART_ACCENT"));
            self.part_labels[3].set_text(tr(lang, "PM_FURRY_PART_VISOR"));
            self.lbl_presets_cap.set_text(tr(lang, "PM_FURRY_PRESETS"));
            self.slider_emit.label_prefix = tr(lang, "PM_FURRY_EMISSION").to_string();
        } else {
            self.part_labels[0].set_text(tr(lang, "PM_PART_PRIMARY"));
            self.part_labels[1].set_text(tr(lang, "PM_PART_SECONDARY"));
            self.part_labels[2].set_text(tr(lang, "PM_PART_ACCENT"));
            self.part_labels[3].set_text(tr(lang, "PM_PART_VISOR"));
            self.lbl_presets_cap.set_text(tr(lang, "PM_PRESETS"));
            self.slider_emit.label_prefix = tr(lang, "PM_EMISSION").to_string();
        }
    }

    pub fn sync_from_profile(&mut self, profile: &PlayerProfile) {
        self.nick_cursor = self.nick_cursor.min(profile.nickname.chars().count());
        self.pass_cursor = self.pass_cursor.min(profile.password.chars().count());
        self.lbl_nick_val.set_text(&profile.nickname);
        self.update_password_label(&profile.password);

        self.btn_show_pass.label.set_text(tr(
            self.language,
            if self.show_password { "PM_HIDE_PASS" } else { "PM_SHOW_PASS" },
        ));
        self.sync_model_specific_labels(&profile.appearance);

        let c = self.get_active_part_color(&profile.appearance);
        let (h, s, v) = rgb_to_hsv(c[0], c[1], c[2]);
        self.hsv = [h, s, v];
        self.slider_val.value = (v * 100.0).round().clamp(5.0, 100.0);
        self.slider_val.update_label();
        self.slider_r.value = (c[0] * 255.0).round().clamp(0.0, 255.0);
        self.slider_r.update_label();
        self.slider_g.value = (c[1] * 255.0).round().clamp(0.0, 255.0);
        self.slider_g.update_label();
        self.slider_b.value = (c[2] * 255.0).round().clamp(0.0, 255.0);
        self.slider_b.update_label();
        self.slider_emit.value = (profile.appearance.accent_emission * 100.0).round().clamp(0.0, 150.0);
        self.slider_emit.update_label();

        self.slider_muzzle.value = real_to_pct(profile.appearance.muzzle_length, MUZZLE_MIN, MUZZLE_MAX);
        self.slider_muzzle.update_label();
        self.slider_ears.value = real_to_pct(profile.appearance.ear_size, EARS_MIN, EARS_MAX);
        self.slider_ears.update_label();
        self.slider_tail.value = real_to_pct(profile.appearance.tail_size, TAIL_MIN, TAIL_MAX);
        self.slider_tail.update_label();
    }

    fn matches_palette(a: &PlayerAppearance, b: &PlayerAppearance) -> bool {
        let eq4 = |x: [f32; 4], y: [f32; 4]| {
            (0..3).all(|i| (x[i] - y[i]).abs() < 1e-3)
        };
        eq4(a.primary_color, b.primary_color)
            && eq4(a.secondary_color, b.secondary_color)
            && eq4(a.accent_color, b.accent_color)
            && eq4(a.visor_color, b.visor_color)
            && (a.accent_emission - b.accent_emission).abs() < 1e-3
    }

    pub fn switch_model_type(&mut self, profile: &mut PlayerProfile, next: bool) {
        let cur = profile.appearance.model_type;
        let target = if next { cur.next() } else { cur.prev() };
        if target == cur {
            return;
        }
        let was_stock_robot = Self::matches_palette(&profile.appearance, &STYLE_PRESETS[0]);
        let was_stock_furry = Self::matches_palette(&profile.appearance, &FURRY_PRESETS[0]);
        if target == PlayerModelType::Furry && was_stock_robot {
            profile.appearance = FURRY_PRESETS[0].clone();
        } else if target == PlayerModelType::Robot && was_stock_furry {
            profile.appearance = STYLE_PRESETS[0].clone();
        }
        profile.appearance.model_type = target;
        self.sync_from_profile(profile);
    }

    fn update_password_label(&mut self, password: &str) {
        if self.show_password {
            self.lbl_pass_val.set_text(password);
        } else {
            self.masked_pass_cache = "*".repeat(password.chars().count());
            self.lbl_pass_val.set_text(&self.masked_pass_cache);
        }
    }

    fn get_active_part_color(&self, app: &PlayerAppearance) -> [f32; 4] {
        match self.active_part {
            PlayerPart::Primary => app.primary_color,
            PlayerPart::Secondary => app.secondary_color,
            PlayerPart::Accent => app.accent_color,
            PlayerPart::Visor => app.visor_color,
        }
    }

    fn set_active_part_color(&self, app: &mut PlayerAppearance, rgb: [f32; 3]) {
        let col = [rgb[0].clamp(0.0, 1.0), rgb[1].clamp(0.0, 1.0), rgb[2].clamp(0.0, 1.0), 1.0];
        match self.active_part {
            PlayerPart::Primary => app.primary_color = col,
            PlayerPart::Secondary => app.secondary_color = col,
            PlayerPart::Accent => app.accent_color = col,
            PlayerPart::Visor => app.visor_color = col,
        }
    }

    pub fn update_layout(&mut self, win_w: f32, win_h: f32) {
        self.scale = (win_h / 860.0).clamp(0.76, 1.45);
        let sc = self.scale;
        let total_w = (1020.0 * sc).min(win_w - 60.0);
        let x0 = (win_w - total_w) * 0.5;
        let left_w = (total_w * 0.56).max(380.0);
        let right_x = x0 + left_w + 32.0 * sc;
        let right_w = (total_w - left_w - 32.0 * sc).max(240.0);

        let mut cy = 88.0 * sc;
        let field_h = 40.0 * sc;

        self.nick_rect = (x0, cy + 26.0 * sc, left_w, field_h);
        cy += 76.0 * sc;

        let show_w = 112.0 * sc;
        self.pass_rect = (x0, cy + 26.0 * sc, left_w - show_w - 8.0 * sc, field_h);
        self.btn_show_pass.x = x0 + left_w - show_w;
        self.btn_show_pass.y = cy + 26.0 * sc;
        self.btn_show_pass.w = show_w;
        self.btn_show_pass.h = field_h;
        cy += 80.0 * sc;

        // 4 part tabs
        let tab_gap = 6.0 * sc;
        let tab_w = (left_w - tab_gap * 3.0) / 4.0;
        let tab_h = 36.0 * sc;
        for i in 0..4 {
            self.part_rects[i] = (x0 + i as f32 * (tab_w + tab_gap), cy, tab_w, tab_h);
        }
        cy += tab_h + 12.0 * sc;

        let spec_h = 84.0 * sc;
        self.spectrum_rect = (x0, cy, left_w, spec_h);
        cy += spec_h + 32.0 * sc;

        let sl_gap = 46.0 * sc;
        let sl_h = 15.0 * sc;
        self.slider_val.x = x0;
        self.slider_val.y = cy;
        self.slider_val.w = left_w;
        self.slider_val.h = sl_h;
        cy += sl_gap;

        let rgb_w = (left_w - 24.0 * sc) / 3.0;
        for (i, sl) in [&mut self.slider_r, &mut self.slider_g, &mut self.slider_b]
            .into_iter()
            .enumerate()
        {
            sl.x = x0 + i as f32 * (rgb_w + 12.0 * sc);
            sl.y = cy;
            sl.w = rgb_w;
            sl.h = sl_h;
        }
        cy += sl_gap;

        self.slider_emit.x = x0;
        self.slider_emit.y = cy;
        self.slider_emit.w = left_w;
        self.slider_emit.h = sl_h;
        cy += 36.0 * sc;

        let preset_gap = 8.0 * sc;
        let preset_w = (left_w - preset_gap * 5.0) / 6.0;
        let preset_h = 28.0 * sc;
        for i in 0..6 {
            self.preset_rects[i] = (
                x0 + i as f32 * (preset_w + preset_gap),
                cy + 26.0 * sc,
                preset_w,
                preset_h,
            );
        }

        // Bottom Reset & Back buttons
        let bot_y = (win_h - 68.0 * sc).max(cy + 64.0 * sc);
        let btn_h = 48.0 * sc;
        let reset_w = 220.0 * sc;
        let back_w = 280.0 * sc;
        let cx = win_w * 0.5;
        self.btn_reset.x = cx - reset_w - 12.0 * sc;
        self.btn_reset.y = bot_y;
        self.btn_reset.w = reset_w;
        self.btn_reset.h = btn_h;

        self.btn_back.x = cx + 12.0 * sc;
        self.btn_back.y = bot_y;
        self.btn_back.w = back_w;
        self.btn_back.h = btn_h;

        // Right column: Model switcher (< Model >) + Preview box + Furry pattern/shape sliders
        let arrow_w = 38.0 * sc;
        let model_y = 88.0 * sc;
        let model_h = 34.0 * sc;
        self.btn_model_prev.x = right_x;
        self.btn_model_prev.y = model_y;
        self.btn_model_prev.w = arrow_w;
        self.btn_model_prev.h = model_h;

        self.model_box_rect = (
            right_x + arrow_w + 6.0 * sc,
            model_y,
            (right_w - (arrow_w + 6.0 * sc) * 2.0).max(80.0),
            model_h,
        );

        self.btn_model_next.x = right_x + right_w - arrow_w;
        self.btn_model_next.y = model_y;
        self.btn_model_next.w = arrow_w;
        self.btn_model_next.h = model_h;

        let prev_top = model_y + model_h + 10.0 * sc;
        let furry_panel_h = 186.0 * sc;
        let avail_prev_h = (bot_y - prev_top - furry_panel_h).max(190.0 * sc);
        let prev_h = (420.0 * sc).min(avail_prev_h);
        self.preview_rect = (right_x, prev_top, right_w, prev_h);

        self.btn_rot_left.x = right_x + 12.0 * sc;
        self.btn_rot_left.y = prev_top + prev_h - 44.0 * sc;
        self.btn_rot_left.w = 46.0 * sc;
        self.btn_rot_left.h = 34.0 * sc;

        self.btn_rot_right.x = right_x + right_w - 58.0 * sc;
        self.btn_rot_right.y = prev_top + prev_h - 44.0 * sc;
        self.btn_rot_right.w = 46.0 * sc;
        self.btn_rot_right.h = 34.0 * sc;

        // Furry pattern & shape sliders below preview
        let pat_y = prev_top + prev_h + 10.0 * sc;
        let pat_h = 32.0 * sc;
        self.btn_pattern_prev.x = right_x;
        self.btn_pattern_prev.y = pat_y;
        self.btn_pattern_prev.w = arrow_w;
        self.btn_pattern_prev.h = pat_h;

        self.pattern_box_rect = (
            right_x + arrow_w + 6.0 * sc,
            pat_y,
            (right_w - (arrow_w + 6.0 * sc) * 2.0).max(80.0),
            pat_h,
        );

        self.btn_pattern_next.x = right_x + right_w - arrow_w;
        self.btn_pattern_next.y = pat_y;
        self.btn_pattern_next.w = arrow_w;
        self.btn_pattern_next.h = pat_h;

        let f_sl_step = 44.0 * sc;
        let f_sl_y0 = pat_y + pat_h + 28.0 * sc;
        self.slider_muzzle.x = right_x;
        self.slider_muzzle.y = f_sl_y0;
        self.slider_muzzle.w = right_w;
        self.slider_muzzle.h = 14.0 * sc;

        self.slider_ears.x = right_x;
        self.slider_ears.y = f_sl_y0 + f_sl_step;
        self.slider_ears.w = right_w;
        self.slider_ears.h = 14.0 * sc;

        self.slider_tail.x = right_x;
        self.slider_tail.y = f_sl_y0 + f_sl_step * 2.0;
        self.slider_tail.w = right_w;
        self.slider_tail.h = 14.0 * sc;
    }

    #[inline]
    fn byte_idx_at_char(s: &str, char_idx: usize) -> usize {
        s.char_indices().nth(char_idx).map(|(b, _)| b).unwrap_or(s.len())
    }

    #[inline]
    fn hit(rect: (f32, f32, f32, f32), mx: f32, my: f32) -> bool {
        mx >= rect.0 && mx <= rect.0 + rect.2 && my >= rect.1 && my <= rect.1 + rect.3
    }

    pub fn handle_char(&mut self, ch: char, profile: &mut PlayerProfile) -> PlayerMenuAction {
        if ch.is_control() {
            return PlayerMenuAction::None;
        }
        match self.focus {
            PlayerMenuFocus::Nickname => {
                let b_idx = Self::byte_idx_at_char(&profile.nickname, self.nick_cursor);
                let mut cand = profile.nickname.clone();
                cand.insert(b_idx, ch);
                if crate::render::fits_in_nameplate(
                    &cand,
                    crate::render::NAMEPLATE_BASE_FONT_SIZE,
                    crate::render::NAMEPLATE_MAX_LINES,
                ) {
                    profile.nickname = cand;
                    self.nick_cursor += 1;
                    self.lbl_nick_val.set_text(&profile.nickname);
                    return PlayerMenuAction::NicknameChanged;
                }
            }
            PlayerMenuFocus::Password => {
                if profile.password.chars().count() < 48 {
                    let b_idx = Self::byte_idx_at_char(&profile.password, self.pass_cursor);
                    profile.password.insert(b_idx, ch);
                    self.pass_cursor += 1;
                    self.update_password_label(&profile.password);
                    return PlayerMenuAction::ProfileChanged;
                }
            }
            PlayerMenuFocus::None => {}
        }
        PlayerMenuAction::None
    }

    pub fn handle_backspace(&mut self, profile: &mut PlayerProfile) -> PlayerMenuAction {
        match self.focus {
            PlayerMenuFocus::Nickname if self.nick_cursor > 0 => {
                self.nick_cursor -= 1;
                let b_idx = Self::byte_idx_at_char(&profile.nickname, self.nick_cursor);
                if b_idx < profile.nickname.len() {
                    profile.nickname.remove(b_idx);
                    self.lbl_nick_val.set_text(&profile.nickname);
                    return PlayerMenuAction::NicknameChanged;
                }
            }
            PlayerMenuFocus::Password if self.pass_cursor > 0 => {
                self.pass_cursor -= 1;
                let b_idx = Self::byte_idx_at_char(&profile.password, self.pass_cursor);
                if b_idx < profile.password.len() {
                    profile.password.remove(b_idx);
                    self.update_password_label(&profile.password);
                    return PlayerMenuAction::ProfileChanged;
                }
            }
            _ => {}
        }
        PlayerMenuAction::None
    }

    pub fn handle_key(
        &mut self,
        key: KeyCode,
        is_ctrl: bool,
        profile: &mut PlayerProfile,
    ) -> (bool, PlayerMenuAction) {
        if key == KeyCode::Tab {
            if self.focus == PlayerMenuFocus::Nickname && profile.nickname.trim().is_empty() {
                profile.nickname = "Player".to_string();
                self.nick_cursor = profile.nickname.chars().count();
                self.lbl_nick_val.set_text(&profile.nickname);
            }
            self.focus = if self.nickname_locked {
                PlayerMenuFocus::Password
            } else {
                match self.focus {
                    PlayerMenuFocus::Nickname => PlayerMenuFocus::Password,
                    _ => PlayerMenuFocus::Nickname,
                }
            };
            return (true, PlayerMenuAction::None);
        }
        if key == KeyCode::Enter && self.focus != PlayerMenuFocus::None {
            let mut changed = false;
            if self.focus == PlayerMenuFocus::Nickname && profile.nickname.trim().is_empty() {
                profile.nickname = "Player".to_string();
                self.nick_cursor = profile.nickname.chars().count();
                self.lbl_nick_val.set_text(&profile.nickname);
                changed = true;
            }
            self.focus = PlayerMenuFocus::None;
            return (
                true,
                if changed {
                    PlayerMenuAction::NicknameChanged
                } else {
                    PlayerMenuAction::None
                },
            );
        }
        if self.focus == PlayerMenuFocus::None {
            return (false, PlayerMenuAction::None);
        }

        let is_nick = self.focus == PlayerMenuFocus::Nickname;
        let (text, cursor, max_len) = if is_nick {
            (&mut profile.nickname, &mut self.nick_cursor, 120usize)
        } else {
            (&mut profile.password, &mut self.pass_cursor, 48usize)
        };
        let char_len = text.chars().count();
        *cursor = (*cursor).min(char_len);

        match key {
            KeyCode::ArrowLeft => {
                *cursor = cursor.saturating_sub(1);
                (true, PlayerMenuAction::None)
            }
            KeyCode::ArrowRight => {
                *cursor = (*cursor + 1).min(char_len);
                (true, PlayerMenuAction::None)
            }
            KeyCode::Home => {
                *cursor = 0;
                (true, PlayerMenuAction::None)
            }
            KeyCode::End => {
                *cursor = char_len;
                (true, PlayerMenuAction::None)
            }
            KeyCode::Delete => {
                if *cursor < char_len {
                    let b_idx = Self::byte_idx_at_char(text, *cursor);
                    text.remove(b_idx);
                    if is_nick {
                        self.lbl_nick_val.set_text(&profile.nickname);
                        return (true, PlayerMenuAction::NicknameChanged);
                    } else {
                        self.update_password_label(&profile.password);
                        return (true, PlayerMenuAction::ProfileChanged);
                    }
                }
                (true, PlayerMenuAction::None)
            }
            KeyCode::KeyC if is_ctrl => {
                if is_nick {
                    if let Ok(mut cb) = arboard::Clipboard::new() {
                        let _ = cb.set_text(text.clone());
                    }
                }
                (true, PlayerMenuAction::None)
            }
            KeyCode::KeyV if is_ctrl => {
                if let Ok(mut cb) = arboard::Clipboard::new() {
                    if let Ok(paste) = cb.get_text() {
                        if is_nick {
                            let mut inserted = 0usize;
                            for ch in paste.chars().filter(|c| !c.is_control()) {
                                let b_idx = Self::byte_idx_at_char(text, *cursor);
                                let mut cand = text.clone();
                                cand.insert(b_idx, ch);
                                if !crate::render::fits_in_nameplate(
                                    &cand,
                                    crate::render::NAMEPLATE_BASE_FONT_SIZE,
                                    crate::render::NAMEPLATE_MAX_LINES,
                                ) {
                                    break;
                                }
                                *text = cand;
                                *cursor += 1;
                                inserted += 1;
                            }
                            if inserted > 0 {
                                self.lbl_nick_val.set_text(&profile.nickname);
                                return (true, PlayerMenuAction::NicknameChanged);
                            }
                        } else {
                            let avail = max_len.saturating_sub(char_len);
                            let clean: String = paste.chars().filter(|c| !c.is_control()).take(avail).collect();
                            if !clean.is_empty() {
                                let b_idx = Self::byte_idx_at_char(text, *cursor);
                                text.insert_str(b_idx, &clean);
                                *cursor += clean.chars().count();
                                self.update_password_label(&profile.password);
                                return (true, PlayerMenuAction::ProfileChanged);
                            }
                        }
                    }
                }
                (true, PlayerMenuAction::None)
            }
            _ => (false, PlayerMenuAction::None),
        }
    }

    pub fn handle_mouse_down(
        &mut self,
        mx: f32,
        my: f32,
        profile: &mut PlayerProfile,
    ) -> (bool, PlayerMenuAction) {
        if !self.nickname_locked && Self::hit(self.nick_rect, mx, my) {
            let was_focused = self.focus == PlayerMenuFocus::Nickname;
            self.focus = PlayerMenuFocus::Nickname;
            let scroll_x = if was_focused {
                let old_caret = if self.lbl_nick_val.text == profile.nickname {
                    self.lbl_nick_val.caret_offset_x(self.nick_cursor)
                } else {
                    measure_caret_x(
                        &profile.nickname,
                        self.lbl_nick_val.font_size,
                        self.lbl_nick_val.outline,
                        self.nick_cursor,
                    )
                };
                (old_caret - (self.nick_rect.2 - 18.0)).max(0.0)
            } else {
                0.0
            };
            let local_x = mx - (self.nick_rect.0 + 8.0 - scroll_x);
            self.nick_cursor = if self.lbl_nick_val.text == profile.nickname {
                self.lbl_nick_val.char_index_at_local_x(local_x)
            } else {
                find_char_index_at_x_ex(
                    &profile.nickname,
                    self.lbl_nick_val.font_size,
                    self.lbl_nick_val.outline,
                    local_x,
                )
            };
            return (true, PlayerMenuAction::None);
        }
        if Self::hit(self.pass_rect, mx, my) {
            if profile.nickname.trim().is_empty() {
                profile.nickname = "Player".to_string();
                self.nick_cursor = profile.nickname.chars().count();
                self.lbl_nick_val.set_text(&profile.nickname);
            }
            let was_focused = self.focus == PlayerMenuFocus::Password;
            self.focus = PlayerMenuFocus::Password;
            let disp_pass = if self.show_password {
                profile.password.clone()
            } else {
                "*".repeat(profile.password.chars().count())
            };
            let scroll_x = if was_focused {
                let old_caret = if self.lbl_pass_val.text == disp_pass {
                    self.lbl_pass_val.caret_offset_x(self.pass_cursor)
                } else {
                    measure_caret_x(
                        &disp_pass,
                        self.lbl_pass_val.font_size,
                        self.lbl_pass_val.outline,
                        self.pass_cursor,
                    )
                };
                (old_caret - (self.pass_rect.2 - 18.0)).max(0.0)
            } else {
                0.0
            };
            let local_x = mx - (self.pass_rect.0 + 8.0 - scroll_x);
            self.pass_cursor = if self.lbl_pass_val.text == disp_pass {
                self.lbl_pass_val.char_index_at_local_x(local_x)
            } else {
                find_char_index_at_x_ex(
                    &disp_pass,
                    self.lbl_pass_val.font_size,
                    self.lbl_pass_val.outline,
                    local_x,
                )
            };
            return (true, PlayerMenuAction::None);
        }
        if self.focus == PlayerMenuFocus::Nickname && profile.nickname.trim().is_empty() {
            profile.nickname = "Player".to_string();
            self.nick_cursor = profile.nickname.chars().count();
            self.lbl_nick_val.set_text(&profile.nickname);
        }
        self.focus = PlayerMenuFocus::None;

        if self.btn_show_pass.handle_mouse_down(mx, my) {
            self.show_password = !self.show_password;
            self.sync_from_profile(profile);
            return (true, PlayerMenuAction::None);
        }

        for (i, rect) in self.part_rects.iter().enumerate() {
            if Self::hit(*rect, mx, my) {
                self.active_part = match i {
                    0 => PlayerPart::Primary,
                    1 => PlayerPart::Secondary,
                    2 => PlayerPart::Accent,
                    _ => PlayerPart::Visor,
                };
                self.sync_from_profile(profile);
                return (true, PlayerMenuAction::None);
            }
        }

        if Self::hit(self.spectrum_rect, mx, my) {
            self.dragging_spectrum = true;
            self.update_spectrum(mx, my, profile);
            return (true, PlayerMenuAction::ProfileChanged);
        }

        if self.slider_val.handle_mouse_down(mx, my) {
            self.hsv[2] = (self.slider_val.value / 100.0).clamp(0.05, 1.0);
            let (r, g, b) = hsv_to_rgb(self.hsv[0], self.hsv[1], self.hsv[2]);
            self.set_active_part_color(&mut profile.appearance, [r, g, b]);
            self.sync_from_profile(profile);
            return (true, PlayerMenuAction::ProfileChanged);
        }

        let r_hit = self.slider_r.handle_mouse_down(mx, my);
        let g_hit = self.slider_g.handle_mouse_down(mx, my);
        let b_hit = self.slider_b.handle_mouse_down(mx, my);
        if r_hit || g_hit || b_hit {
            self.set_active_part_color(
                &mut profile.appearance,
                [
                    self.slider_r.value / 255.0,
                    self.slider_g.value / 255.0,
                    self.slider_b.value / 255.0,
                ],
            );
            self.sync_from_profile(profile);
            return (true, PlayerMenuAction::ProfileChanged);
        }

        if self.slider_emit.handle_mouse_down(mx, my) {
            profile.appearance.accent_emission = (self.slider_emit.value / 100.0).clamp(0.0, 1.5);
            return (true, PlayerMenuAction::ProfileChanged);
        }

        if self.btn_model_prev.handle_mouse_down(mx, my) {
            self.switch_model_type(profile, false);
            return (true, PlayerMenuAction::ProfileChanged);
        }
        if self.btn_model_next.handle_mouse_down(mx, my) {
            self.switch_model_type(profile, true);
            return (true, PlayerMenuAction::ProfileChanged);
        }

        if profile.appearance.model_type == PlayerModelType::Furry {
            if self.btn_pattern_prev.handle_mouse_down(mx, my) {
                profile.appearance.fur_pattern = profile.appearance.fur_pattern.prev();
                self.sync_from_profile(profile);
                return (true, PlayerMenuAction::ProfileChanged);
            }
            if self.btn_pattern_next.handle_mouse_down(mx, my) {
                profile.appearance.fur_pattern = profile.appearance.fur_pattern.next();
                self.sync_from_profile(profile);
                return (true, PlayerMenuAction::ProfileChanged);
            }
            if self.slider_muzzle.handle_mouse_down(mx, my) {
                profile.appearance.muzzle_length = pct_to_real(self.slider_muzzle.value, MUZZLE_MIN, MUZZLE_MAX);
                return (true, PlayerMenuAction::ProfileChanged);
            }
            if self.slider_ears.handle_mouse_down(mx, my) {
                profile.appearance.ear_size = pct_to_real(self.slider_ears.value, EARS_MIN, EARS_MAX);
                return (true, PlayerMenuAction::ProfileChanged);
            }
            if self.slider_tail.handle_mouse_down(mx, my) {
                profile.appearance.tail_size = pct_to_real(self.slider_tail.value, TAIL_MIN, TAIL_MAX);
                return (true, PlayerMenuAction::ProfileChanged);
            }
        }

        for (i, rect) in self.preset_rects.iter().enumerate() {
            if Self::hit(*rect, mx, my) {
                if profile.appearance.model_type == PlayerModelType::Furry {
                    profile.appearance = FURRY_PRESETS[i].clone();
                } else {
                    profile.appearance = STYLE_PRESETS[i].clone();
                }
                self.sync_from_profile(profile);
                return (true, PlayerMenuAction::ProfileChanged);
            }
        }

        if self.btn_rot_left.handle_mouse_down(mx, my) {
            self.preview_yaw_deg = (self.preview_yaw_deg - 30.0).rem_euclid(360.0);
            return (true, PlayerMenuAction::None);
        }
        if self.btn_rot_right.handle_mouse_down(mx, my) {
            self.preview_yaw_deg = (self.preview_yaw_deg + 30.0).rem_euclid(360.0);
            return (true, PlayerMenuAction::None);
        }
        if Self::hit(self.preview_rect, mx, my) {
            self.dragging_preview = true;
            self.last_drag_x = mx;
            self.last_drag_y = my;
            return (true, PlayerMenuAction::None);
        }

        if self.btn_reset.handle_mouse_down(mx, my) {
            profile.appearance = if profile.appearance.model_type == PlayerModelType::Furry {
                PlayerAppearance::default_furry()
            } else {
                PlayerAppearance::default()
            };
            self.sync_from_profile(profile);
            return (true, PlayerMenuAction::ProfileChanged);
        }
        if self.btn_back.handle_mouse_down(mx, my) {
            return (true, PlayerMenuAction::SaveAndBack);
        }

        (false, PlayerMenuAction::None)
    }

    pub fn handle_mouse_motion(&mut self, mx: f32, my: f32, profile: &mut PlayerProfile) -> bool {
        self.btn_show_pass.check_hover(mx, my);
        self.btn_model_prev.check_hover(mx, my);
        self.btn_model_next.check_hover(mx, my);
        self.btn_pattern_prev.check_hover(mx, my);
        self.btn_pattern_next.check_hover(mx, my);
        self.btn_rot_left.check_hover(mx, my);
        self.btn_rot_right.check_hover(mx, my);
        self.btn_reset.check_hover(mx, my);
        self.btn_back.check_hover(mx, my);

        if self.dragging_preview {
            let dx = mx - self.last_drag_x;
            let dy = my - self.last_drag_y;
            self.last_drag_x = mx;
            self.last_drag_y = my;
            self.preview_yaw_deg = (self.preview_yaw_deg + dx * 0.65).rem_euclid(360.0);
            self.preview_pitch_deg = (self.preview_pitch_deg + dy * 0.50).clamp(-45.0, 65.0);
            return false;
        }
        if self.dragging_spectrum {
            self.update_spectrum(mx, my, profile);
            return true;
        }
        if self.slider_val.handle_mouse_motion(mx, my) {
            self.hsv[2] = (self.slider_val.value / 100.0).clamp(0.05, 1.0);
            let (r, g, b) = hsv_to_rgb(self.hsv[0], self.hsv[1], self.hsv[2]);
            self.set_active_part_color(&mut profile.appearance, [r, g, b]);
            self.sync_from_profile(profile);
            return true;
        }
        let r_mv = self.slider_r.handle_mouse_motion(mx, my);
        let g_mv = self.slider_g.handle_mouse_motion(mx, my);
        let b_mv = self.slider_b.handle_mouse_motion(mx, my);
        if r_mv || g_mv || b_mv {
            self.set_active_part_color(
                &mut profile.appearance,
                [
                    self.slider_r.value / 255.0,
                    self.slider_g.value / 255.0,
                    self.slider_b.value / 255.0,
                ],
            );
            self.sync_from_profile(profile);
            return true;
        }
        if self.slider_emit.handle_mouse_motion(mx, my) {
            profile.appearance.accent_emission = (self.slider_emit.value / 100.0).clamp(0.0, 1.5);
            return true;
        }
        if profile.appearance.model_type == PlayerModelType::Furry {
            if self.slider_muzzle.handle_mouse_motion(mx, my) {
                profile.appearance.muzzle_length = pct_to_real(self.slider_muzzle.value, MUZZLE_MIN, MUZZLE_MAX);
                return true;
            }
            if self.slider_ears.handle_mouse_motion(mx, my) {
                profile.appearance.ear_size = pct_to_real(self.slider_ears.value, EARS_MIN, EARS_MAX);
                return true;
            }
            if self.slider_tail.handle_mouse_motion(mx, my) {
                profile.appearance.tail_size = pct_to_real(self.slider_tail.value, TAIL_MIN, TAIL_MAX);
                return true;
            }
        }
        false
    }

    pub fn handle_mouse_up(&mut self) {
        self.dragging_spectrum = false;
        self.dragging_preview = false;
        self.slider_val.handle_mouse_up();
        self.slider_r.handle_mouse_up();
        self.slider_g.handle_mouse_up();
        self.slider_b.handle_mouse_up();
        self.slider_emit.handle_mouse_up();
        self.slider_muzzle.handle_mouse_up();
        self.slider_ears.handle_mouse_up();
        self.slider_tail.handle_mouse_up();
        self.btn_show_pass.handle_mouse_up();
        self.btn_model_prev.handle_mouse_up();
        self.btn_model_next.handle_mouse_up();
        self.btn_pattern_prev.handle_mouse_up();
        self.btn_pattern_next.handle_mouse_up();
        self.btn_rot_left.handle_mouse_up();
        self.btn_rot_right.handle_mouse_up();
        self.btn_reset.handle_mouse_up();
        self.btn_back.handle_mouse_up();
    }

    fn update_spectrum(&mut self, mx: f32, my: f32, profile: &mut PlayerProfile) {
        let (sx, sy, sw, sh) = self.spectrum_rect;
        self.hsv[0] = ((mx - sx) / sw.max(1.0)).clamp(0.0, 1.0);
        self.hsv[1] = (1.0 - (my - sy) / sh.max(1.0)).clamp(0.0, 1.0);
        self.hsv[2] = self.hsv[2].max(0.15);
        let (r, g, b) = hsv_to_rgb(self.hsv[0], self.hsv[1], self.hsv[2]);
        self.set_active_part_color(&mut profile.appearance, [r, g, b]);
        self.sync_from_profile(profile);
    }

    pub fn draw_background_and_frames(
        &mut self,
        solid: &mut BatchRenderer,
        win_w: f32,
        win_h: f32,
        proj: Mat4,
    ) {
        solid.add_quad_2d(0.0, 0.0, win_w, win_h, Vec4::new(0.0, 0.0, 0.0, 0.80));
        let (px, py, pw, ph) = self.preview_rect;
        solid.add_quad_2d(px, py, pw, ph, Vec4::new(0.08, 0.10, 0.14, 0.72));
        solid.add_quad_2d(px, py, pw, 2.0, Vec4::new(0.25, 0.78, 1.0, 0.85));
        solid.flush(Mat4::IDENTITY, proj, 1.0);
    }

    pub fn draw_foreground(
        &mut self,
        solid: &mut BatchRenderer,
        line: &mut BatchRenderer,
        sprite: &mut SpriteRenderer,
        win_w: f32,
        win_h: f32,
        proj: Mat4,
        profile: &PlayerProfile,
        mouse_pos: (f32, f32),
    ) {
        let (mx, my) = mouse_pos;
        let sc = self.scale;

        if !self.lbl_title.glyphs.is_empty() {
            let tw = self.lbl_title.width as f32;
            let th = self.lbl_title.height as f32;
            self.lbl_title
                .draw(sprite, (win_w - tw) * 0.5, 22.0 * sc, tw, th, proj, Vec4::ONE);
        }

        // Input fields background + border
        for (idx, (rect, focused)) in [
            (self.nick_rect, self.focus == PlayerMenuFocus::Nickname),
            (self.pass_rect, self.focus == PlayerMenuFocus::Password),
        ]
        .into_iter()
        .enumerate()
        {
            let locked = idx == 0 && self.nickname_locked;
            let hovered = !locked && Self::hit(rect, mx, my);
            let border = if focused {
                Vec4::new(0.30, 0.85, 1.0, 1.0)
            } else if hovered {
                Vec4::new(0.50, 0.75, 0.95, 0.95)
            } else if locked {
                Vec4::new(0.24, 0.26, 0.31, 0.8)
            } else {
                Vec4::new(0.35, 0.38, 0.45, 0.9)
            };
            let bg = if focused {
                Vec4::new(0.11, 0.15, 0.22, 0.98)
            } else if locked {
                Vec4::new(0.10, 0.11, 0.14, 0.90)
            } else {
                Vec4::new(0.14, 0.15, 0.18, 0.95)
            };
            solid.add_quad_2d(rect.0, rect.1, rect.2, rect.3, border);
            solid.add_quad_2d(rect.0 + 2.0, rect.1 + 2.0, rect.2 - 4.0, rect.3 - 4.0, bg);
        }

        // 4 part selector tabs
        for (i, rect) in self.part_rects.iter().enumerate() {
            let active = self.active_part as usize == i;
            let hovered = Self::hit(*rect, mx, my);
            let border = if active {
                Vec4::new(0.30, 0.90, 1.0, 1.0)
            } else if hovered {
                Vec4::new(0.55, 0.82, 1.0, 0.95)
            } else {
                Vec4::new(0.34, 0.37, 0.43, 0.85)
            };
            let bg = if active {
                Vec4::new(0.16, 0.40, 0.56, 0.98)
            } else if hovered {
                Vec4::new(0.28, 0.32, 0.38, 0.96)
            } else {
                Vec4::new(0.19, 0.21, 0.25, 0.92)
            };
            solid.add_quad_2d(rect.0, rect.1, rect.2, rect.3, border);
            solid.add_quad_2d(rect.0 + 2.0, rect.1 + 2.0, rect.2 - 4.0, rect.3 - 4.0, bg);
        }

        // Model switcher center box & Furry pattern center box
        let is_furry = profile.appearance.model_type == PlayerModelType::Furry;
        let mb = self.model_box_rect;
        solid.add_quad_2d(mb.0, mb.1, mb.2, mb.3, Vec4::new(0.28, 0.50, 0.70, 0.90));
        solid.add_quad_2d(mb.0 + 1.5, mb.1 + 1.5, mb.2 - 3.0, mb.3 - 3.0, Vec4::new(0.11, 0.14, 0.19, 0.95));
        if is_furry {
            let pb = self.pattern_box_rect;
            solid.add_quad_2d(pb.0, pb.1, pb.2, pb.3, Vec4::new(0.32, 0.40, 0.50, 0.85));
            solid.add_quad_2d(pb.0 + 1.5, pb.1 + 1.5, pb.2 - 3.0, pb.3 - 3.0, Vec4::new(0.11, 0.14, 0.19, 0.95));
        }

        // Style / Species preset swatches
        let active_presets = if is_furry { &FURRY_PRESETS } else { &STYLE_PRESETS };
        for (i, rect) in self.preset_rects.iter().enumerate() {
            let app = &active_presets[i];
            let hovered = Self::hit(*rect, mx, my);
            let border = if hovered { Vec4::ONE } else { Vec4::new(0.4, 0.42, 0.48, 0.9) };
            solid.add_quad_2d(rect.0, rect.1, rect.2, rect.3, border);
            let inner_x = rect.0 + 2.0;
            let inner_y = rect.1 + 2.0;
            let inner_w = rect.2 - 4.0;
            let inner_h = rect.3 - 4.0;
            solid.add_quad_2d(inner_x, inner_y, inner_w * 0.5, inner_h, Vec4::from_array(app.primary_color));
            solid.add_quad_2d(
                inner_x + inner_w * 0.5,
                inner_y,
                inner_w * 0.25,
                inner_h,
                Vec4::from_array(app.secondary_color),
            );
            solid.add_quad_2d(
                inner_x + inner_w * 0.75,
                inner_y,
                inner_w * 0.25,
                inner_h,
                Vec4::from_array(app.accent_color),
            );
        }

        solid.flush(Mat4::IDENTITY, proj, 1.0);

        // Spectrum texture + cursor
        let (sx, sy, sw, sh) = self.spectrum_rect;
        sprite.draw_ui_sprite(self.spectrum_tex_id, sx, sy, sw, sh, proj, Vec4::ONE);
        let cx = sx + self.hsv[0] * sw;
        let cy = sy + (1.0 - self.hsv[1]) * sh;
        let cs = 5.0 * sc;
        line.add_line(Vec3::new(cx - cs, cy - cs, 0.0), Vec3::new(cx + cs, cy - cs, 0.0), Vec4::ONE);
        line.add_line(Vec3::new(cx + cs, cy - cs, 0.0), Vec3::new(cx + cs, cy + cs, 0.0), Vec4::ONE);
        line.add_line(Vec3::new(cx + cs, cy + cs, 0.0), Vec3::new(cx - cs, cy + cs, 0.0), Vec4::ONE);
        line.add_line(Vec3::new(cx - cs, cy + cs, 0.0), Vec3::new(cx - cs, cy - cs, 0.0), Vec4::ONE);
        line.flush(Mat4::IDENTITY, proj, 2.0);

        // Buttons & Sliders
        self.btn_show_pass.draw(solid, sprite, proj);
        self.btn_model_prev.draw(solid, sprite, proj);
        self.btn_model_next.draw(solid, sprite, proj);
        self.slider_val.draw(solid, sprite, proj);
        self.slider_r.draw(solid, sprite, proj);
        self.slider_g.draw(solid, sprite, proj);
        self.slider_b.draw(solid, sprite, proj);
        self.slider_emit.draw(solid, sprite, proj);
        if is_furry {
            self.btn_pattern_prev.draw(solid, sprite, proj);
            self.btn_pattern_next.draw(solid, sprite, proj);
            self.slider_muzzle.draw(solid, sprite, proj);
            self.slider_ears.draw(solid, sprite, proj);
            self.slider_tail.draw(solid, sprite, proj);
        }
        self.btn_rot_left.draw(solid, sprite, proj);
        self.btn_rot_right.draw(solid, sprite, proj);
        self.btn_reset.draw(solid, sprite, proj);
        self.btn_back.draw(solid, sprite, proj);

        // Labels
        sprite.vertices.clear();
        if !self.lbl_nick_cap.glyphs.is_empty() {
            self.lbl_nick_cap.queue_to_sprite_renderer(
                sprite,
                self.nick_rect.0,
                self.nick_rect.1 - (self.lbl_nick_cap.height as f32 + 2.0 * sc),
                self.lbl_nick_cap.width as f32,
                self.lbl_nick_cap.height as f32,
                Vec4::ONE,
            );
        }
        if !self.lbl_pass_cap.glyphs.is_empty() {
            self.lbl_pass_cap.queue_to_sprite_renderer(
                sprite,
                self.pass_rect.0,
                self.pass_rect.1 - (self.lbl_pass_cap.height as f32 + 2.0 * sc),
                self.lbl_pass_cap.width as f32,
                self.lbl_pass_cap.height as f32,
                Vec4::ONE,
            );
        }
        if !self.lbl_presets_cap.glyphs.is_empty() && !self.preset_rects.is_empty() {
            self.lbl_presets_cap.queue_to_sprite_renderer(
                sprite,
                self.preset_rects[0].0,
                self.preset_rects[0].1 - (self.lbl_presets_cap.height as f32 + 2.0 * sc),
                self.lbl_presets_cap.width as f32,
                self.lbl_presets_cap.height as f32,
                Vec4::ONE,
            );
        }
        if !self.lbl_preview_hint.glyphs.is_empty() {
            let hw = self.lbl_preview_hint.width as f32;
            self.lbl_preview_hint.queue_to_sprite_renderer(
                sprite,
                self.preview_rect.0 + (self.preview_rect.2 - hw) * 0.5,
                self.preview_rect.1 + 10.0 * sc,
                hw,
                self.lbl_preview_hint.height as f32,
                Vec4::ONE,
            );
        }
        if !self.lbl_model_val.glyphs.is_empty() {
            let r = self.model_box_rect;
            let lw = self.lbl_model_val.width as f32;
            let lh = self.lbl_model_val.height as f32;
            let ratio = ((r.2 - 12.0).max(10.0) / lw).min((r.3 - 4.0).max(10.0) / lh).min(1.0);
            let dw = lw * ratio;
            let dh = lh * ratio;
            self.lbl_model_val.queue_to_sprite_renderer(
                sprite,
                r.0 + (r.2 - dw) * 0.5,
                r.1 + (r.3 - dh) * 0.5,
                dw,
                dh,
                Vec4::ONE,
            );
        }
        if is_furry && !self.lbl_pattern_val.glyphs.is_empty() {
            let r = self.pattern_box_rect;
            let lw = self.lbl_pattern_val.width as f32;
            let lh = self.lbl_pattern_val.height as f32;
            let ratio = ((r.2 - 12.0).max(10.0) / lw).min((r.3 - 4.0).max(10.0) / lh).min(1.0);
            let dw = lw * ratio;
            let dh = lh * ratio;
            self.lbl_pattern_val.queue_to_sprite_renderer(
                sprite,
                r.0 + (r.2 - dw) * 0.5,
                r.1 + (r.3 - dh) * 0.5,
                dw,
                dh,
                Vec4::ONE,
            );
        }
        for (i, lbl) in self.part_labels.iter().enumerate() {
            if !lbl.glyphs.is_empty() {
                let r = self.part_rects[i];
                let lw = lbl.width as f32;
                let lh = lbl.height as f32;
                let ratio = ((r.2 - 8.0).max(10.0) / lw).min((r.3 - 4.0).max(10.0) / lh).min(1.0);
                let dw = lw * ratio;
                let dh = lh * ratio;
                lbl.queue_to_sprite_renderer(
                    sprite,
                    r.0 + (r.2 - dw) * 0.5,
                    r.1 + (r.3 - dh) * 0.5,
                    dw,
                    dh,
                    Vec4::ONE,
                );
            }
        }
        flush_text_batch(sprite, proj);

        // Input texts with scissor + scrolling + blinking caret
        let mut draw_input_field = |rect: (f32, f32, f32, f32),
                                    raw_text: &str,
                                    lbl: &mut TextLabel,
                                    cursor_chars: usize,
                                    is_focused: bool| {
            lbl.ensure_atlas_valid();
            let caret_x = if lbl.text == raw_text {
                lbl.caret_offset_x(cursor_chars)
            } else {
                measure_caret_x(raw_text, lbl.font_size, lbl.outline, cursor_chars)
            };
            let scroll_x = if is_focused {
                (caret_x - (rect.2 - 18.0)).max(0.0)
            } else {
                0.0
            };

            if !lbl.glyphs.is_empty() {
                let ty = rect.1 + (rect.3 - lbl.height as f32) * 0.5;
                unsafe {
                    gl::Enable(gl::SCISSOR_TEST);
                    gl::Scissor(
                        (rect.0 + 3.0).round() as i32,
                        (win_h - (rect.1 + rect.3)).max(0.0).round() as i32,
                        (rect.2 - 6.0).max(1.0).round() as i32,
                        rect.3.max(1.0).round() as i32,
                    );
                }
                lbl.draw(
                    sprite,
                    rect.0 + 8.0 - scroll_x,
                    ty,
                    lbl.width as f32,
                    lbl.height as f32,
                    proj,
                    Vec4::ONE,
                );
                unsafe {
                    gl::Disable(gl::SCISSOR_TEST);
                }
            }

            if is_focused {
                let blink_on = (std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() / 500)
                    .unwrap_or(0)
                    % 2)
                    == 0;
                if blink_on {
                    let caret_px = (rect.0 + 8.0 + caret_x - scroll_x).clamp(rect.0 + 4.0, rect.0 + rect.2 - 4.0);
                    solid.add_quad_2d(caret_px, rect.1 + 5.0, 2.0, rect.3 - 10.0, Vec4::ONE);
                    solid.flush(Mat4::IDENTITY, proj, 1.0);
                }
            }
        };

        draw_input_field(
            self.nick_rect,
            &profile.nickname,
            &mut self.lbl_nick_val,
            self.nick_cursor,
            self.focus == PlayerMenuFocus::Nickname,
        );
        let disp_pass = if self.show_password {
            profile.password.clone()
        } else {
            "*".repeat(profile.password.chars().count())
        };
        draw_input_field(
            self.pass_rect,
            &disp_pass,
            &mut self.lbl_pass_val,
            self.pass_cursor,
            self.focus == PlayerMenuFocus::Password,
        );
    }
}

impl Drop for PlayerSettingsMenu {
    fn drop(&mut self) {
        if self.spectrum_tex_id != 0 && gl::DeleteTextures::is_loaded() {
            unsafe {
                gl::DeleteTextures(1, &self.spectrum_tex_id);
            }
            self.spectrum_tex_id = 0;
        }
    }
}

fn generate_player_spectrum_texture() -> u32 {
    let w = 256;
    let h = 128;
    let mut pixels = vec![0u8; w * h * 4];
    for y in 0..h {
        let sat = 1.0 - (y as f32 / h as f32);
        for x in 0..w {
            let hue = x as f32 / w as f32;
            let (r, g, b) = hsv_to_rgb(hue, sat, 1.0);
            let idx = (y * w + x) * 4;
            pixels[idx] = (r * 255.0) as u8;
            pixels[idx + 1] = (g * 255.0) as u8;
            pixels[idx + 2] = (b * 255.0) as u8;
            pixels[idx + 3] = 255;
        }
    }
    upload_rgba_to_gpu(w as u32, h as u32, &pixels, gl::CLAMP_TO_EDGE)
}