use glam::{Mat4, Vec3, Vec4};
use serde::de::{Deserializer, SeqAccess, Visitor};
use serde::ser::{SerializeSeq, Serializer};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

use crate::i18n::{tr, Language};
use crate::render::{
    flush_text_batch, BatchRenderer, SpriteRenderer, TextLabel, TextureManager,
};
use crate::ui::file_dialog::draw_audio_note_icon_2d;

#[derive(Debug, Clone, PartialEq)]
pub struct ColorHistoryEntry {
    pub color: [f32; 6], // [r, g, b, a, emission, gloss]
    pub tex_path: Option<String>,
    pub is_tiling: bool,
    pub density: f32,
    pub reflectivity: f32,
    pub video_volume: f32,
}

impl ColorHistoryEntry {
    pub fn new(
        color: [f32; 6],
        tex_path: Option<String>,
        is_tiling: bool,
        density: f32,
        reflectivity: f32,
    ) -> Self {
        Self {
            color,
            tex_path,
            is_tiling,
            density,
            reflectivity,
            video_volume: 1.0,
        }
    }
}

impl Serialize for ColorHistoryEntry {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let has_vol = (self.video_volume - 1.0).abs() > 1e-4;
        let len = if has_vol { 11 } else { 10 };
        let mut seq = serializer.serialize_seq(Some(len))?;
        seq.serialize_element(&self.color[0])?;
        seq.serialize_element(&self.color[1])?;
        seq.serialize_element(&self.color[2])?;
        seq.serialize_element(&self.color[3])?;
        seq.serialize_element(&self.color[4])?;
        seq.serialize_element(&self.color[5])?;
        seq.serialize_element(&self.tex_path)?;
        seq.serialize_element(&self.is_tiling)?;
        seq.serialize_element(&self.density)?;
        seq.serialize_element(&self.reflectivity)?;
        if has_vol {
            seq.serialize_element(&self.video_volume)?;
        }
        seq.end()
    }
}

impl<'de> Deserialize<'de> for ColorHistoryEntry {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct ColorHistoryVisitor;

        impl<'de> Visitor<'de> for ColorHistoryVisitor {
            type Value = ColorHistoryEntry;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a flat sequence of color history attributes or nested color array")
            }

            fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
            where
                A: SeqAccess<'de>,
            {
                let first_val: Option<serde_json::Value> = seq.next_element()?;
                let first_val = match first_val {
                    Some(v) => v,
                    None => {
                        return Ok(ColorHistoryEntry::new(
                            [1.0, 1.0, 1.0, 1.0, 0.0, 0.0],
                            None,
                            false,
                            1.0,
                            0.0,
                        ))
                    }
                };

                if let Some(arr) = first_val.as_array() {
                    // Legacy nested array format [[r,g,b,a,e,g], tex, tile, dens, refl]
                    let mut col = [1.0, 1.0, 1.0, 1.0, 0.0, 0.0];
                    for (i, v) in arr.iter().enumerate().take(6) {
                        col[i] = v.as_f64().unwrap_or(col[i] as f64) as f32;
                    }
                    let tex_path: Option<String> = seq.next_element()?.flatten();
                    let is_tiling: bool = seq.next_element()?.unwrap_or(false);
                    let density: f32 = seq.next_element()?.unwrap_or(1.0);
                    let reflectivity: f32 = seq.next_element()?.unwrap_or(0.0);
                    return Ok(ColorHistoryEntry::new(col, tex_path, is_tiling, density, reflectivity));
                }

                // Flat sequence format: [r, g, b, a, emission, gloss, tex, is_tiling, density, refl]
                let r = first_val.as_f64().unwrap_or(1.0) as f32;
                let g = seq.next_element::<f32>()?.unwrap_or(1.0);
                let b = seq.next_element::<f32>()?.unwrap_or(1.0);
                let a = seq.next_element::<f32>()?.unwrap_or(1.0);
                let emission = seq.next_element::<f32>()?.unwrap_or(0.0);
                let gloss = seq.next_element::<f32>()?.unwrap_or(0.0);
                let tex_path = seq.next_element::<Option<String>>()?.flatten();
                let is_tiling = seq.next_element::<bool>()?.unwrap_or(false);
                let density = seq.next_element::<f32>()?.unwrap_or(1.0);
                let reflectivity = seq.next_element::<f32>()?.unwrap_or(0.0);
                let video_volume = seq.next_element::<f32>()?.unwrap_or(1.0).clamp(0.0, 1.0);

                while let Some(serde::de::IgnoredAny) = seq.next_element()? {}

                let mut entry = ColorHistoryEntry::new(
                    [r, g, b, a, emission, gloss],
                    tex_path,
                    is_tiling,
                    density,
                    reflectivity,
                );
                entry.video_volume = video_volume;
                Ok(entry)
            }
        }

        deserializer.deserialize_seq(ColorHistoryVisitor)
    }
}

pub struct ColorPickerSlider {
    pub val: f32,
    pub key: char,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub label: TextLabel,
}

pub struct ColorPicker {
    pub active: bool,
    pub language: Language,
    pub hsv: [f32; 3], // H (0..1), S (0..1), V (0..1)
    pub alpha: f32,
    pub emission: f32,
    pub gloss: f32,
    pub density: f32,
    pub reflectivity: f32,
    pub video_volume: f32,
    pub paint_all: bool,
    pub is_tiling_flag: bool,
    pub current_texture_path: Option<String>,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub scale: f32,
    pub history: Vec<ColorHistoryEntry>,
    pub spectrum_tex_id: u32,
    pub hue_tex_id: u32,
    pub sliders: Vec<ColorPickerSlider>,
    pub dragging_slider: Option<char>,
    pub dragging_spectrum: bool,
    pub data_string: String,
    pub data_label: TextLabel,
    pub file_label: TextLabel,
    pub full_label: TextLabel,
    pub tile_label: TextLabel,
    pub load_tex_label: TextLabel,
    pub spectrum_rect: (f32, f32, f32, f32),
    pub check_full_rect: (f32, f32, f32, f32),
    pub check_tile_rect: (f32, f32, f32, f32),
    pub tex_btn_rect: (f32, f32, f32, f32),
    pub history_rects: Vec<(f32, f32, f32, f32)>,
    pub data_rect: (f32, f32, f32, f32),
    pub typing_data: bool,
    pub history_chip_clicked: bool,
    failed_history_texs: HashSet<String>,
    session_history_backup: Option<Vec<ColorHistoryEntry>>,
    session_history_pushed: bool,
}

impl ColorPicker {
    pub fn new(win_w: f32, win_h: f32, font_size: f32) -> Self {
        let spectrum_tex_id = generate_spectrum_texture();
        let hue_tex_id = generate_hue_bar_texture();
        let mut history = Vec::with_capacity(30);
        for i in 0..30 {
            let val = 1.0 - (i as f32 / 30.0);
            history.push(ColorHistoryEntry::new([val, val, val, 1.0, 0.0, 0.0], None, false, 1.0, 0.0));
        }

        let cp_fs = font_size * 0.72;
        let slider_keys = ['H', 'S', 'V', 'A', 'E', 'G', 'D', 'M', 'L'];
        let mut sliders = Vec::new();
        for &k in &slider_keys {
            let mut lbl = TextLabel::new(cp_fs, Vec4::ONE);
            let name = match k {
                'H' => "Hue",
                'S' => "Sat",
                'V' => "Val",
                'A' => "Alpha",
                'E' => "Emit",
                'G' => "Gloss",
                'D' => "Dens",
                'M' => "Mirr",
                'L' => "Vol",
                _ => "",
            };
            lbl.set_text(name);
            sliders.push(ColorPickerSlider {
                val: if k == 'V' || k == 'A' || k == 'D' || k == 'L' { 1.0 } else { 0.0 },
                key: k,
                x: 0.0,
                y: 0.0,
                w: 0.0,
                h: 0.0,
                label: lbl,
            });
        }

        let mut data_label = TextLabel::new(cp_fs, Vec4::ONE);
        data_label.set_text("Data: 255, 255, 255, 100, 0");

        let mut file_label = TextLabel::new(cp_fs, Vec4::new(0.6, 0.6, 0.6, 1.0));
        file_label.set_text("File: No Texture");

        let mut full_label = TextLabel::new(cp_fs, Vec4::ONE);
        full_label.set_text("Full");

        let mut tile_label = TextLabel::new(cp_fs, Vec4::ONE);
        tile_label.set_text("Tile");

        let mut load_tex_label = TextLabel::new(font_size * 0.80, Vec4::ONE);
        load_tex_label.set_text("Load Texture");

        let mut cp = Self {
            active: false,
            language: Language::En,
            hsv: [0.0, 0.0, 1.0],
            alpha: 1.0,
            emission: 0.0,
            gloss: 0.0,
            density: 1.0,
            reflectivity: 0.0,
            video_volume: 1.0,
            paint_all: false,
            is_tiling_flag: false,
            current_texture_path: None,
            x: win_w - 340.0,
            y: 40.0,
            w: 320.0,
            h: 680.0,
            scale: 1.0,
            history,
            spectrum_tex_id,
            hue_tex_id,
            sliders,
            dragging_slider: None,
            dragging_spectrum: false,
            data_string: String::new(),
            data_label,
            file_label,
            full_label,
            tile_label,
            load_tex_label,
            spectrum_rect: (0.0, 0.0, 0.0, 0.0),
            check_full_rect: (0.0, 0.0, 0.0, 0.0),
            check_tile_rect: (0.0, 0.0, 0.0, 0.0),
            tex_btn_rect: (0.0, 0.0, 0.0, 0.0),
            history_rects: Vec::new(),
            data_rect: (0.0, 0.0, 0.0, 0.0),
            typing_data: false,
            history_chip_clicked: false,
            failed_history_texs: HashSet::new(),
            session_history_backup: None,
            session_history_pushed: false,
        };

        cp.update_position(win_w - 340.0, 40.0, win_h);
        cp.update_ui_from_hsv();
        cp
    }

    pub fn set_language(&mut self, lang: Language) {
        self.language = lang;
        for sl in &mut self.sliders {
            let key = match sl.key {
                'H' => "CP_HUE",
                'S' => "CP_SAT",
                'V' => "CP_VAL",
                'A' => "CP_ALPHA",
                'E' => "CP_EMIT",
                'G' => "CP_GLOSS",
                'D' => "CP_DENS",
                'M' => "CP_MIRR",
                'L' => "CP_VOL",
                _ => "",
            };
            if !key.is_empty() {
                sl.label.set_text(tr(lang, key));
            }
        }
        self.full_label.set_text(tr(lang, "CP_FULL"));
        self.tile_label.set_text(tr(lang, "CP_TILE"));
        self.load_tex_label.set_text(tr(lang, "CP_LOAD_TEX"));
        self.update_ui_from_hsv();
    }

    pub fn update_position(&mut self, x: f32, y: f32, win_h: f32) {
        let raw_scale = win_h / 810.0;
        self.scale = raw_scale.clamp(0.84, 1.50);
        let curr_w = 350.0 * self.scale;
        self.x = x.max(10.0);
        self.y = y;
        self.w = curr_w;

        let pad = 10.0 * self.scale;
        let inner_w = curr_w - 2.0 * pad;
        let spec_h = 104.0 * self.scale;

        self.spectrum_rect = (self.x + pad, self.y + pad, inner_w, spec_h);

        let slider_h = 19.0 * self.scale;
        let slider_gap = 8.0 * self.scale;
        let start_y_sliders = self.y + pad + spec_h + pad;

        for (i, sl) in self.sliders.iter_mut().enumerate() {
            let sy = start_y_sliders + i as f32 * (slider_h + slider_gap);
            sl.x = self.x + pad;
            sl.y = sy;
            sl.w = inner_w;
            sl.h = slider_h;
        }

        let last_slider_bottom = start_y_sliders + (self.sliders.len() as f32) * (slider_h + slider_gap);
        let data_h = 26.0 * self.scale;
        self.data_rect = (self.x + pad, last_slider_bottom + 2.0 * self.scale, inner_w, data_h);

        let hist_y_start = self.data_rect.1 + data_h + pad;
        let chip_gap = 4.0 * self.scale;
        let chip_w = (inner_w - (5.0 * chip_gap)) / 6.0;
        let chip_h = 16.0 * self.scale;

        self.history_rects.clear();
        for i in 0..30 {
            let row = i / 6;
            let col = i % 6;
            let rx = self.x + pad + col as f32 * (chip_w + chip_gap);
            let ry = hist_y_start + row as f32 * (chip_h + chip_gap);
            self.history_rects.push((rx, ry, chip_w, chip_h));
        }

        let last_hist_bottom = hist_y_start + 5.0 * (chip_h + chip_gap);
        let check_size = 22.0 * self.scale;
        let y_checks = last_hist_bottom + pad;
        let col_width = inner_w * 0.5;

        self.check_full_rect = (self.x + pad, y_checks, check_size, check_size);
        self.check_tile_rect = (self.x + pad + col_width, y_checks, check_size, check_size);

        let btn_h = 34.0 * self.scale;
        let btn_y = y_checks + check_size + pad * 1.1;
        self.tex_btn_rect = (self.x + pad, btn_y, inner_w, btn_h);

        self.h = (btn_y + btn_h + 32.0 * self.scale + pad) - self.y;
    }

    pub fn handle_char(&mut self, ch: char) -> bool {
        if !self.active || !self.typing_data {
            return false;
        }

        if ch.is_ascii_digit() || ch == ',' || ch == ' ' {
            self.data_string.push(ch);
            let prefix = tr(self.language, "CP_DATA");
            self.data_label.set_text(&format!("{}: {}", prefix, self.data_string));
            self.parse_data_string();
            self.preview_to_history();
            return true;
        }
        false
    }

    pub fn handle_backspace(&mut self) -> bool {
        if !self.active || !self.typing_data {
            return false;
        }

        self.data_string.pop();
        let prefix = tr(self.language, "CP_DATA");
        self.data_label.set_text(&format!("{}: {}", prefix, self.data_string));
        self.parse_data_string();
        self.preview_to_history();
        true
    }

    fn parse_data_string(&mut self) {
        let parts: Vec<i32> = self.data_string
            .split(',')
            .filter_map(|s| s.trim().parse::<i32>().ok())
            .collect();

        if parts.len() >= 3 {
            let r = (parts[0].clamp(0, 255) as f32) / 255.0;
            let g = (parts[1].clamp(0, 255) as f32) / 255.0;
            let b = (parts[2].clamp(0, 255) as f32) / 255.0;

            let (h, s, v) = rgb_to_hsv(r, g, b);
            self.hsv = [h, s, v];

            if parts.len() >= 4 { self.alpha = (parts[3].clamp(0, 100) as f32) / 100.0; }
            if parts.len() >= 5 { self.emission = (parts[4].clamp(0, 100) as f32) / 100.0; }
            if parts.len() >= 6 { self.gloss = (parts[5].clamp(0, 100) as f32) / 100.0; }
            if parts.len() >= 7 { self.density = (parts[6].clamp(0, 100) as f32) / 100.0; }
            if parts.len() >= 8 { self.reflectivity = (parts[7].clamp(0, 100) as f32) / 100.0; }

            for sl in &mut self.sliders {
                match sl.key {
                    'H' => sl.val = self.hsv[0],
                    'S' => sl.val = self.hsv[1],
                    'V' => sl.val = self.hsv[2],
                    'A' => sl.val = self.alpha,
                    'E' => sl.val = self.emission,
                    'G' => sl.val = self.gloss,
                    'D' => sl.val = self.density,
                    'M' => sl.val = self.reflectivity,
                    'L' => sl.val = self.video_volume,
                    _ => {}
                }
            }
        }
    }

    pub fn get_rgb(&self) -> (f32, f32, f32) {
        hsv_to_rgb(self.hsv[0], self.hsv[1], self.hsv[2])
    }

    pub fn get_full_data(&self) -> ([f32; 6], Option<String>, bool, f32, f32) {
        let (r, g, b) = self.get_rgb();
        (
            [r, g, b, self.alpha, self.emission, self.gloss],
            self.current_texture_path.clone(),
            self.is_tiling_flag,
            self.density,
            self.reflectivity,
        )
    }

    pub fn set_full_data(
        &mut self,
        color: [f32; 6],
        tex_path: Option<String>,
        is_tiling: bool,
        density: f32,
        reflectivity: f32,
    ) {
        let (h, s, v) = rgb_to_hsv(color[0], color[1], color[2]);
        self.hsv = [h, s, v];
        self.alpha = color[3];
        self.emission = color[4];
        self.gloss = color[5];
        self.density = density;
        self.reflectivity = reflectivity;
        self.is_tiling_flag = is_tiling;
        self.current_texture_path = tex_path;
        self.update_ui_from_hsv();
    }

    pub fn set_video_volume(&mut self, vol: f32) {
        self.video_volume = vol.clamp(0.0, 1.0);
        self.update_ui_from_hsv();
    }

    pub fn clear_failed_history_tex(&mut self, key: &str) {
        self.failed_history_texs.remove(key);
    }

    pub fn reset_brush_only(&mut self) {
        self.hsv = [0.0, 0.0, 1.0];
        self.alpha = 1.0;
        self.emission = 0.0;
        self.gloss = 0.0;
        self.density = 1.0;
        self.reflectivity = 0.0;
        self.video_volume = 1.0;
        self.paint_all = false;
        self.is_tiling_flag = false;
        self.current_texture_path = None;
        self.typing_data = false;
        self.dragging_slider = None;
        self.dragging_spectrum = false;
        self.session_history_backup = None;
        self.session_history_pushed = false;
        self.update_ui_from_hsv();
    }

    pub fn reset_to_default(&mut self) {
        self.history.clear();
        for i in 0..30 {
            let val = 1.0 - (i as f32 / 30.0);
            self.history.push(ColorHistoryEntry::new(
                [val, val, val, 1.0, 0.0, 0.0],
                None,
                false,
                1.0,
                0.0,
            ));
        }
        self.failed_history_texs.clear();
        self.reset_brush_only();
    }

    pub fn begin_session(&mut self) {
        self.session_history_backup = Some(self.history.clone());
        self.session_history_pushed = false;
    }

    pub fn preview_to_history(&mut self) {
        let (color, tex_path, is_tiling, density, reflectivity) = self.get_full_data();
        let mut entry = ColorHistoryEntry::new(color, tex_path, is_tiling, density, reflectivity);
        entry.video_volume = self.video_volume;
        if !self.session_history_pushed {
            if self.history.first() != Some(&entry) {
                self.history.insert(0, entry);
                if self.history.len() > 30 {
                    self.history.pop();
                }
                self.session_history_pushed = true;
            }
        } else if !self.history.is_empty() {
            self.history[0] = entry;
        }
    }

    pub fn commit_session(&mut self) {
        if self.session_history_pushed {
            let (color, tex_path, is_tiling, density, reflectivity) = self.get_full_data();
            let mut entry = ColorHistoryEntry::new(color, tex_path, is_tiling, density, reflectivity);
            entry.video_volume = self.video_volume;
            if !self.history.is_empty() {
                self.history[0] = entry;
            }
        } else {
            self.add_to_history();
        }
        self.session_history_backup = None;
        self.session_history_pushed = false;
    }

    pub fn rollback_session(&mut self) {
        if let Some(backup) = self.session_history_backup.take() {
            self.history = backup;
        }
        self.session_history_pushed = false;
    }

    pub fn update_ui_from_hsv(&mut self) {
        for sl in &mut self.sliders {
            match sl.key {
                'H' => sl.val = self.hsv[0],
                'S' => sl.val = self.hsv[1],
                'V' => sl.val = self.hsv[2],
                'A' => sl.val = self.alpha,
                'E' => sl.val = self.emission,
                'G' => sl.val = self.gloss,
                'D' => sl.val = self.density,
                'M' => sl.val = self.reflectivity,
                'L' => sl.val = self.video_volume,
                _ => {}
            }
        }
        let (r, g, b) = self.get_rgb();
        self.data_string = format!(
            "{}, {}, {}, {}, {}, {}, {}, {}",
            (r * 255.0) as i32,
            (g * 255.0) as i32,
            (b * 255.0) as i32,
            (self.alpha * 100.0) as i32,
            (self.emission * 100.0) as i32,
            (self.gloss * 100.0) as i32,
            (self.density * 100.0) as i32,
            (self.reflectivity * 100.0) as i32
        );
        let data_prefix = tr(self.language, "CP_DATA");
        self.data_label.set_text(&format!("{}: {}", data_prefix, self.data_string));

        let file_prefix = tr(self.language, "CP_FILE");
        if let Some(path) = &self.current_texture_path {
            let mut filename = std::path::Path::new(path)
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| path.clone());
            if filename.chars().count() > 24 {
                let tail: String = filename.chars().rev().take(21).collect::<Vec<_>>().into_iter().rev().collect();
                filename = format!("...{}", tail);
            }
            self.file_label.set_text(&format!("{}: {}", file_prefix, filename));
            self.file_label.set_color(Vec4::new(0.4, 1.0, 0.4, 1.0));
        } else {
            let no_tex = tr(self.language, "CP_NO_TEX");
            self.file_label.set_text(&format!("{}: {}", file_prefix, no_tex));
            self.file_label.set_color(Vec4::new(0.6, 0.6, 0.6, 1.0));
        }
    }

    pub fn add_to_history(&mut self) {
        let (color, tex_path, is_tiling, density, reflectivity) = self.get_full_data();
        let mut entry = ColorHistoryEntry::new(color, tex_path, is_tiling, density, reflectivity);
        entry.video_volume = self.video_volume;
        if self.history.is_empty() || self.history[0] != entry {
            self.history.insert(0, entry);
            if self.history.len() > 30 {
                self.history.pop();
            }
        }
    }

    pub fn handle_mouse_down(&mut self, mx: f32, my: f32) -> Option<bool> {
        self.history_chip_clicked = false;
        if !self.active {
            return None;
        }

        // Texture button click
        let (bx, by, bw, bh) = self.tex_btn_rect;
        if mx >= bx && mx <= bx + bw && my >= by && my <= by + bh {
            self.typing_data = false;
            return Some(true);
        }

        // Data string box click to focus typing
        let (dx, dy, dw, dh) = self.data_rect;
        if mx >= dx && mx <= dx + dw && my >= dy && my <= dy + dh {
            self.typing_data = true;
            return Some(false);
        } else {
            self.typing_data = false;
        }

        // Check full rect (включая подпись с учётом масштаба)
        let (fx, fy, fw, fh) = self.check_full_rect;
        if mx >= fx - 5.0 && mx <= fx + fw + 75.0 * self.scale && my >= fy - 5.0 && my <= fy + fh + 5.0 {
            self.paint_all = !self.paint_all;
            return Some(false);
        }

        // Check tile rect (включая подпись с учётом масштаба)
        let (tx, ty, tw, th) = self.check_tile_rect;
        if mx >= tx - 5.0 && mx <= tx + tw + 75.0 * self.scale && my >= ty - 5.0 && my <= ty + th + 5.0 {
            self.is_tiling_flag = !self.is_tiling_flag;
            self.preview_to_history();
            return Some(false);
        }

        // Spectrum rect
        let (sx, sy, sw, sh) = self.spectrum_rect;
        if mx >= sx && mx <= sx + sw && my >= sy && my <= sy + sh {
            self.dragging_spectrum = true;
            self.update_spectrum(mx, my);
            self.preview_to_history();
            return Some(false);
        }

        // Sliders
        for sl in &self.sliders {
            if mx >= sl.x && mx <= sl.x + sl.w && my >= sl.y - 4.0 && my <= sl.y + sl.h + 4.0 {
                self.dragging_slider = Some(sl.key);
                self.update_slider(sl.key, mx);
                self.preview_to_history();
                return Some(false);
            }
        }

        // History chips
        for (i, &(rx, ry, rw, rh)) in self.history_rects.iter().enumerate() {
            if i >= self.history.len() {
                break;
            }
            if mx >= rx && mx <= rx + rw && my >= ry && my <= ry + rh {
                let entry = self.history[i].clone();
                if self.session_history_pushed && i > 0 {
                    if let Some(ref backup) = self.session_history_backup {
                        self.history = backup.clone();
                    }
                    self.session_history_pushed = false;
                }
                self.video_volume = entry.video_volume;
                self.set_full_data(entry.color, entry.tex_path, entry.is_tiling, entry.density, entry.reflectivity);
                self.history_chip_clicked = true;
                return Some(false);
            }
        }

        if mx >= self.x && mx <= self.x + self.w && my >= self.y && my <= self.y + self.h {
            return Some(false);
        }

        None
    }

    pub fn handle_mouse_up(&mut self) {
        self.dragging_slider = None;
        self.dragging_spectrum = false;
    }

    pub fn handle_mouse_motion(&mut self, mx: f32, my: f32) -> bool {
        if !self.active {
            return false;
        }
        if self.dragging_spectrum {
            self.update_spectrum(mx, my);
            self.preview_to_history();
            return true;
        }
        if let Some(key) = self.dragging_slider {
            self.update_slider(key, mx);
            self.preview_to_history();
            return true;
        }
        false
    }

    fn update_spectrum(&mut self, mx: f32, my: f32) {
        let (sx, sy, sw, sh) = self.spectrum_rect;
        self.hsv[0] = ((mx - sx) / sw).clamp(0.0, 1.0);
        self.hsv[1] = (1.0 - ((my - sy) / sh)).clamp(0.0, 1.0);
        self.update_ui_from_hsv();
    }

    fn update_slider(&mut self, key: char, mx: f32) {
        for sl in &mut self.sliders {
            if sl.key == key {
                let ratio = ((mx - sl.x) / sl.w).clamp(0.0, 1.0);
                sl.val = ratio;
                match key {
                    'H' => self.hsv[0] = ratio,
                    'S' => self.hsv[1] = ratio,
                    'V' => self.hsv[2] = ratio,
                    'A' => self.alpha = ratio,
                    'E' => self.emission = ratio,
                    'G' => self.gloss = ratio,
                    'D' => self.density = ratio,
                    'M' => self.reflectivity = ratio,
                    'L' => self.video_volume = ratio,
                    _ => {}
                }
                break;
            }
        }
        self.update_ui_from_hsv();
    }

    pub fn draw_with_textures(
        &mut self,
        solid_renderer: &mut BatchRenderer,
        line_renderer: &mut BatchRenderer,
        sprite_renderer: &mut SpriteRenderer,
        proj_mat: Mat4,
        mouse_pos: (f32, f32),
        is_lmb_down: bool,
        texture_manager: &mut TextureManager,
    ) {
        if !self.active {
            return;
        }
        let (mx, my) = mouse_pos;

        // Panel background
        solid_renderer.add_quad_2d(self.x, self.y, self.w, self.h, Vec4::new(0.15, 0.15, 0.15, 0.95));

        // Spectrum box
        let (sx, sy, sw, sh) = self.spectrum_rect;
        solid_renderer.flush(Mat4::IDENTITY, proj_mat, 1.0);

        sprite_renderer.draw_ui_sprite(self.spectrum_tex_id, sx, sy, sw, sh, proj_mat, Vec4::ONE);

        // Spectrum cursor (двойная контрастная рамка для видимости на белом и чёрном)
        let cx = sx + self.hsv[0] * sw;
        let cy = sy + (1.0 - self.hsv[1]) * sh;
        let c_out = 5.5 * self.scale;
        let c_in = 4.0 * self.scale;
        let black = Vec4::new(0.0, 0.0, 0.0, 1.0);
        line_renderer.add_line(Vec3::new(cx - c_out, cy - c_out, 0.0), Vec3::new(cx + c_out, cy - c_out, 0.0), black);
        line_renderer.add_line(Vec3::new(cx + c_out, cy - c_out, 0.0), Vec3::new(cx + c_out, cy + c_out, 0.0), black);
        line_renderer.add_line(Vec3::new(cx + c_out, cy + c_out, 0.0), Vec3::new(cx - c_out, cy + c_out, 0.0), black);
        line_renderer.add_line(Vec3::new(cx - c_out, cy + c_out, 0.0), Vec3::new(cx - c_out, cy - c_out, 0.0), black);
        line_renderer.add_line(Vec3::new(cx - c_in, cy - c_in, 0.0), Vec3::new(cx + c_in, cy - c_in, 0.0), Vec4::ONE);
        line_renderer.add_line(Vec3::new(cx + c_in, cy - c_in, 0.0), Vec3::new(cx + c_in, cy + c_in, 0.0), Vec4::ONE);
        line_renderer.add_line(Vec3::new(cx + c_in, cy + c_in, 0.0), Vec3::new(cx - c_in, cy + c_in, 0.0), Vec4::ONE);
        line_renderer.add_line(Vec3::new(cx - c_in, cy + c_in, 0.0), Vec3::new(cx - c_in, cy - c_in, 0.0), Vec4::ONE);
        line_renderer.flush(Mat4::IDENTITY, proj_mat, 1.5);

        // Sliders background & fills
        let (r, g, b) = self.get_rgb();
        let mut h_rect = None;
        for sl in &self.sliders {
            if sl.key == 'H' {
                h_rect = Some((sl.x, sl.y, sl.w, sl.h));
                continue;
            }
            let bg_col = Vec4::new(0.2, 0.2, 0.2, 1.0);
            let fill_col = match sl.key {
                'S' => Vec4::new(1.0, 1.0, 1.0, 1.0),
                'V' => Vec4::new(r, g, b, 1.0),
                'A' => Vec4::new(0.8, 0.8, 0.8, 1.0),
                'E' => Vec4::new(1.0, 1.0, 0.0, 1.0),
                'G' => Vec4::new(0.8, 0.8, 1.0, 1.0),
                'D' => Vec4::new(0.4, 1.0, 1.0, 1.0),
                'M' => Vec4::new(0.9, 0.9, 0.9, 1.0),
                'L' => Vec4::new(0.45, 0.90, 0.55, 1.0),
                _ => Vec4::ONE,
            };

            solid_renderer.add_quad_2d(sl.x, sl.y, sl.w, sl.h, bg_col);
            solid_renderer.add_quad_2d(sl.x, sl.y, sl.w * sl.val, sl.h, fill_col);
        }
        solid_renderer.flush(Mat4::IDENTITY, proj_mat, 1.0);

        // Чистая радуга на полосе слайдера Hue
        if let Some((hx, hy, hw, hh)) = h_rect {
            sprite_renderer.draw_ui_sprite(self.hue_tex_id, hx, hy, hw, hh, proj_mat, Vec4::ONE);
        }

        // Ползунки слайдеров (поверх радуги и фонов)
        for sl in &self.sliders {
            let k_x = sl.x + sl.val * sl.w;
            let kw = 3.0 * self.scale;
            solid_renderer.add_quad_2d(k_x - kw, sl.y - 2.0, kw * 2.0, sl.h + 4.0, Vec4::new(0.9, 0.9, 0.9, 1.0));
        }

        // Поле ввода Data
        let (dx, dy, dw, dh) = self.data_rect;
        let data_bg = if self.typing_data {
            Vec4::new(0.25, 0.28, 0.45, 1.0)
        } else {
            Vec4::new(0.22, 0.22, 0.22, 1.0)
        };
        solid_renderer.add_quad_2d(dx, dy, dw, dh, data_bg);
        if self.typing_data {
            line_renderer.add_line(Vec3::new(dx, dy, 0.0), Vec3::new(dx + dw, dy, 0.0), Vec4::new(0.3, 0.7, 1.0, 1.0));
            line_renderer.add_line(Vec3::new(dx + dw, dy, 0.0), Vec3::new(dx + dw, dy + dh, 0.0), Vec4::new(0.3, 0.7, 1.0, 1.0));
            line_renderer.add_line(Vec3::new(dx + dw, dy + dh, 0.0), Vec3::new(dx, dy + dh, 0.0), Vec4::new(0.3, 0.7, 1.0, 1.0));
            line_renderer.add_line(Vec3::new(dx, dy + dh, 0.0), Vec3::new(dx, dy, 0.0), Vec4::new(0.3, 0.7, 1.0, 1.0));
        }

        // History chips + рамка наведения
        for (i, &(rx, ry, rw, rh)) in self.history_rects.iter().enumerate() {
            if i >= self.history.len() {
                break;
            }
            let col = self.history[i].color;
            solid_renderer.add_quad_2d(rx, ry, rw, rh, Vec4::new(col[0], col[1], col[2], col[3]));
            if mx >= rx && mx <= rx + rw && my >= ry && my <= ry + rh {
                line_renderer.add_line(Vec3::new(rx, ry, 0.0), Vec3::new(rx + rw, ry, 0.0), Vec4::ONE);
                line_renderer.add_line(Vec3::new(rx + rw, ry, 0.0), Vec3::new(rx + rw, ry + rh, 0.0), Vec4::ONE);
                line_renderer.add_line(Vec3::new(rx + rw, ry + rh, 0.0), Vec3::new(rx, ry + rh, 0.0), Vec4::ONE);
                line_renderer.add_line(Vec3::new(rx, ry + rh, 0.0), Vec3::new(rx, ry, 0.0), Vec4::ONE);
            }
        }

        // Checkboxes + подсветка при наведении
        let (fx, fy, fw, fh) = self.check_full_rect;
        let full_hovered = mx >= fx - 5.0 && mx <= fx + fw + 75.0 * self.scale && my >= fy - 5.0 && my <= fy + fh + 5.0;
        let full_border = if full_hovered { Vec4::new(0.5, 0.85, 1.0, 1.0) } else { Vec4::ONE };
        line_renderer.add_line(Vec3::new(fx, fy, 0.0), Vec3::new(fx + fw, fy, 0.0), full_border);
        line_renderer.add_line(Vec3::new(fx + fw, fy, 0.0), Vec3::new(fx + fw, fy + fh, 0.0), full_border);
        line_renderer.add_line(Vec3::new(fx + fw, fy + fh, 0.0), Vec3::new(fx, fy + fh, 0.0), full_border);
        line_renderer.add_line(Vec3::new(fx, fy + fh, 0.0), Vec3::new(fx, fy, 0.0), full_border);
        if self.paint_all {
            solid_renderer.add_quad_2d(fx + 3.0, fy + 3.0, fw - 6.0, fh - 6.0, Vec4::new(0.0, 1.0, 0.0, 1.0));
        }

        let (tx, ty, tw, th) = self.check_tile_rect;
        let tile_hovered = mx >= tx - 5.0 && mx <= tx + tw + 75.0 * self.scale && my >= ty - 5.0 && my <= ty + th + 5.0;
        let tile_border = if tile_hovered { Vec4::new(0.5, 0.85, 1.0, 1.0) } else { Vec4::ONE };
        line_renderer.add_line(Vec3::new(tx, ty, 0.0), Vec3::new(tx + tw, ty, 0.0), tile_border);
        line_renderer.add_line(Vec3::new(tx + tw, ty, 0.0), Vec3::new(tx + tw, ty + th, 0.0), tile_border);
        line_renderer.add_line(Vec3::new(tx + tw, ty + th, 0.0), Vec3::new(tx, ty + th, 0.0), tile_border);
        line_renderer.add_line(Vec3::new(tx, ty + th, 0.0), Vec3::new(tx, ty, 0.0), tile_border);
        if self.is_tiling_flag {
            solid_renderer.add_quad_2d(tx + 3.0, ty + 3.0, tw - 6.0, th - 6.0, Vec4::new(0.0, 1.0, 0.0, 1.0));
        }

        // Texture button (с подсветкой наведения/нажатия)
        let (bx, by, bw, bh) = self.tex_btn_rect;
        let tex_hovered = mx >= bx && mx <= bx + bw && my >= by && my <= by + bh;
        let (tex_bg, tex_border, tbw) = if tex_hovered && is_lmb_down {
            (Vec4::new(0.12, 0.28, 0.48, 0.95), Vec4::new(0.35, 0.75, 1.0, 1.0), 2.0)
        } else if tex_hovered {
            (Vec4::new(0.34, 0.38, 0.44, 0.95), Vec4::new(0.50, 0.80, 1.0, 0.95), 2.0)
        } else {
            (Vec4::new(0.24, 0.24, 0.27, 0.95), Vec4::new(0.40, 0.40, 0.44, 0.85), 1.0)
        };
        solid_renderer.add_quad_2d(bx, by, bw, bh, tex_border);
        solid_renderer.add_quad_2d(bx + tbw, by + tbw, bw - tbw * 2.0, bh - tbw * 2.0, tex_bg);

        solid_renderer.flush(Mat4::IDENTITY, proj_mat, 1.0);

        // Миниатюры текстур поверх ячеек недавних окрашиваний
        {
            let tm = texture_manager;
            let mut drew_audio_note = false;
            for (i, &(rx, ry, rw, rh)) in self.history_rects.iter().enumerate() {
                if i >= self.history.len() {
                    break;
                }
                let Some(ref tex_path) = self.history[i].tex_path else {
                    continue;
                };
                if tm.is_audio_texture(tex_path) {
                    if rw > 4.0 && rh > 4.0 {
                        let note_sz = (rh - 3.0).min(rw - 4.0).max(6.0);
                        draw_audio_note_icon_2d(
                            solid_renderer,
                            rx + rw * 0.5,
                            ry + rh * 0.5,
                            note_sz,
                            Vec4::new(0.25, 0.90, 1.0, 0.95),
                        );
                        drew_audio_note = true;
                    }
                    continue;
                }
                let tid_opt = if let Some(info) = tm.get_texture_info(tex_path) {
                    Some(info.id)
                } else if !self.failed_history_texs.contains(tex_path) {
                    let is_virtual = tex_path.starts_with("net_tex://")
                        || tex_path.starts_with("textures/tex_");
                    let loaded = if is_virtual {
                        None
                    } else {
                        tm.load_from_file(tex_path)
                    };
                    if loaded.is_none() && !is_virtual {
                        self.failed_history_texs.insert(tex_path.clone());
                    }
                    loaded
                } else {
                    None
                };
                if let Some(tid) = tid_opt {
                    if tid != 0 && rw > 3.0 && rh > 3.0 {
                        let c = self.history[i].color;
                        let tint = Vec4::new(c[0], c[1], c[2], 1.0);
                        sprite_renderer.vertices.clear();
                        sprite_renderer.add_ui_quad(
                            rx + 1.0,
                            ry + 1.0,
                            rw - 2.0,
                            rh - 2.0,
                            [0.0, 1.0],
                            [1.0, 0.0],
                            tint,
                        );
                        sprite_renderer.flush(Mat4::IDENTITY, proj_mat, tid, 0);
                    }
                }
            }
            if drew_audio_note {
                solid_renderer.flush(Mat4::IDENTITY, proj_mat, 1.0);
            }
        }

        line_renderer.flush(Mat4::IDENTITY, proj_mat, 2.0);

        // Labels (1 общий draw call через GlyphAtlas)
        for sl in &mut self.sliders {
            sl.label.ensure_atlas_valid();
        }
        self.data_label.ensure_atlas_valid();
        self.full_label.ensure_atlas_valid();
        self.tile_label.ensure_atlas_valid();
        self.load_tex_label.ensure_atlas_valid();
        self.file_label.ensure_atlas_valid();
        sprite_renderer.vertices.clear();
        for sl in &self.sliders {
            if sl.label.tex_id.is_some() {
                sl.label.queue_to_sprite_renderer(
                    sprite_renderer,
                    sl.x + 6.0,
                    sl.y + (sl.h - sl.label.height as f32) * 0.5,
                    sl.label.width as f32,
                    sl.label.height as f32,
                    Vec4::ONE,
                );
            }
        }

        if self.data_label.tex_id.is_some() {
            let max_w = (dw - 12.0).max(20.0);
            let lw = (self.data_label.width as f32).max(1.0);
            let lh = (self.data_label.height as f32).max(1.0);
            let ratio = if lw > max_w { max_w / lw } else { 1.0 };
            let draw_w = lw * ratio;
            let draw_h = lh * ratio;
            self.data_label.queue_to_sprite_renderer(
                sprite_renderer,
                dx + 6.0,
                dy + (dh - draw_h) * 0.5,
                draw_w,
                draw_h,
                Vec4::ONE,
            );
        }

        if self.full_label.tex_id.is_some() {
            self.full_label.queue_to_sprite_renderer(
                sprite_renderer,
                fx + fw + 6.0,
                fy,
                self.full_label.width as f32,
                self.full_label.height as f32,
                Vec4::ONE,
            );
        }
        if self.tile_label.tex_id.is_some() {
            self.tile_label.queue_to_sprite_renderer(
                sprite_renderer,
                tx + tw + 6.0,
                ty,
                self.tile_label.width as f32,
                self.tile_label.height as f32,
                Vec4::ONE,
            );
        }
        if self.load_tex_label.tex_id.is_some() {
            let ltx = bx + (bw - self.load_tex_label.width as f32) * 0.5;
            let lty = by + (bh - self.load_tex_label.height as f32) * 0.5;
            self.load_tex_label.queue_to_sprite_renderer(
                sprite_renderer,
                ltx,
                lty,
                self.load_tex_label.width as f32,
                self.load_tex_label.height as f32,
                Vec4::ONE,
            );
        }
        if self.file_label.tex_id.is_some() {
            let max_w = bw.max(20.0);
            let lw = (self.file_label.width as f32).max(1.0);
            let lh = (self.file_label.height as f32).max(1.0);
            let ratio = if lw > max_w { max_w / lw } else { 1.0 };
            self.file_label.queue_to_sprite_renderer(
                sprite_renderer,
                bx,
                by + bh + 6.0,
                lw * ratio,
                lh * ratio,
                Vec4::ONE,
            );
        }
        flush_text_batch(sprite_renderer, proj_mat);
    }
}

fn generate_spectrum_texture() -> u32 {
    let w = 300;
    let h = 150;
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

    crate::render::upload_rgba_to_gpu(w as u32, h as u32, &pixels, gl::CLAMP_TO_EDGE)
}

fn generate_hue_bar_texture() -> u32 {
    let w = 300;
    let h = 1;
    let mut pixels = vec![0u8; w * h * 4];
    for x in 0..w {
        let hue = x as f32 / w as f32;
        let (r, g, b) = hsv_to_rgb(hue, 1.0, 1.0);
        let idx = x * 4;
        pixels[idx] = (r * 255.0) as u8;
        pixels[idx + 1] = (g * 255.0) as u8;
        pixels[idx + 2] = (b * 255.0) as u8;
        pixels[idx + 3] = 255;
    }
    crate::render::upload_rgba_to_gpu(w as u32, h as u32, &pixels, gl::CLAMP_TO_EDGE)
}

pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (f32, f32, f32) {
    if s <= 0.0 {
        return (v, v, v);
    }
    let h = (h * 6.0).rem_euclid(6.0);
    let i = h.floor() as i32;
    let f = h - i as f32;
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));

    match i {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    }
}

pub fn rgb_to_hsv(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;

    let v = max;
    let s = if max > 0.0 { delta / max } else { 0.0 };

    if delta == 0.0 {
        return (0.0, s, v);
    }

    let mut h = if (r - max).abs() < 1e-6 {
        (g - b) / delta
    } else if (g - max).abs() < 1e-6 {
        2.0 + (b - r) / delta
    } else {
        4.0 + (r - g) / delta
    };

    h /= 6.0;
    if h < 0.0 {
        h += 1.0;
    }

    (h, s, v)
}