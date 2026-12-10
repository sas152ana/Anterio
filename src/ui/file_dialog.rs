use crossbeam_channel::{bounded, Receiver, Sender};
use glam::{Mat4, Vec4};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use winit::keyboard::KeyCode;

use crate::io::ProjectFile;
use crate::render::{
    decode_audio_to_pcm_file, decode_image_bytes_with_hint, flush_text_batch,
    grab_first_video_frame_rgba, is_audio_extension, is_gif_extension, is_image_extension,
    is_supported_media_extension, is_video_extension, probe_audio_duration_sec,
    upload_rgba_to_gpu_linear, AnimatedTexture, BatchRenderer, BatchVertex, SpriteRenderer,
    TextLabel, VideoTexture,
};

pub const FILE_DIALOG_SETTINGS_PATH: &str = "settings/file_dialog_settings.json";
pub const FILE_DIALOG_LEGACY_SETTINGS_PATH: &str = "file_dialog_settings.json";

pub const COL_NAME: usize = 0;
pub const COL_DATE: usize = 1;
pub const COL_TYPE: usize = 2;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileDialogSettings {
    #[serde(default = "default_view_mode")]
    pub view_mode: String,
    #[serde(default = "default_col_widths")]
    pub col_widths: [f32; 4],
    #[serde(default = "default_col_order")]
    pub col_order: [usize; 4],
    #[serde(default)]
    pub user_has_resized_cols: bool,
    #[serde(default = "default_sort_by")]
    pub sort_by: String,
    #[serde(default)]
    pub sort_reverse: bool,
    #[serde(default)]
    pub last_list_w: f32,
}

fn default_view_mode() -> String {
    "list".to_string()
}

fn default_col_widths() -> [f32; 4] {
    [280.0, 160.0, 95.0, 105.0]
}

fn default_col_order() -> [usize; 4] {
    [0, 1, 2, 3]
}

fn default_sort_by() -> String {
    "name".to_string()
}

impl Default for FileDialogSettings {
    fn default() -> Self {
        Self {
            view_mode: default_view_mode(),
            col_widths: default_col_widths(),
            col_order: default_col_order(),
            user_has_resized_cols: false,
            sort_by: default_sort_by(),
            sort_reverse: false,
            last_list_w: 0.0,
        }
    }
}

impl FileDialogSettings {
    pub fn load_from_file(path: &str) -> Self {
        let load_path = if Path::new(path).exists() {
            Some(path)
        } else if Path::new(FILE_DIALOG_LEGACY_SETTINGS_PATH).exists() {
            Some(FILE_DIALOG_LEGACY_SETTINGS_PATH)
        } else {
            None
        };

        if let Some(p) = load_path {
            if let Ok(data) = std::fs::read_to_string(p) {
                if let Ok(mut settings) = serde_json::from_str::<Self>(&data) {
                    settings.sanitize();
                    return settings;
                }
            }
        }
        Self::default()
    }

    pub fn save_to_file(&self, path: &str) -> Result<(), String> {
        if let Some(parent) = Path::new(path).parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(path, json).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn sanitize(&mut self) {
        if self.view_mode != "list" && self.view_mode != "grid" {
            self.view_mode = "list".to_string();
        }
        let mut seen = [false; 4];
        let mut valid_order = true;
        for &idx in &self.col_order {
            if idx >= 4 || seen[idx] {
                valid_order = false;
                break;
            }
            seen[idx] = true;
        }
        if !valid_order {
            self.col_order = default_col_order();
        }
        for (col_id, w) in self.col_widths.iter_mut().enumerate() {
            let min_w = if col_id == COL_NAME { 80.0 } else { 45.0 };
            if !w.is_finite() || *w < min_w {
                *w = default_col_widths()[col_id];
            }
        }
        if !["name", "date", "type", "size"].contains(&self.sort_by.as_str()) {
            self.sort_by = "name".to_string();
        }
        if !self.last_list_w.is_finite() || self.last_list_w < 0.0 {
            self.last_list_w = 0.0;
        }
    }
}

#[derive(Debug, Clone)]
pub struct FileEntry {
    pub name: String,
    pub is_dir: bool,
    pub file_type: String,
    pub size: u64,
    pub mtime: u64,
}

use std::time::Instant;
use crate::i18n::{tr, Language};

struct ThumbJob {
    epoch: u64,
    name: String,
    path: PathBuf,
}

struct ThumbResult {
    epoch: u64,
    name: String,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

pub struct FileDialog {
    pub active: bool,
    pub mode: String, // "load" or "save"
    pub current_path: PathBuf,
    pub history: Vec<PathBuf>,
    pub history_index: usize,
    pub file_list: Vec<FileEntry>,
    pub sidebar_items: Vec<(String, PathBuf, bool)>,
    pub sidebar_labels: Vec<TextLabel>,
    pub sidebar_scroll_offset: usize,
    sidebar_raw_texts: Vec<String>,
    pub scroll_offset: usize,
    pub selected_index: Option<usize>,
    pub filename_input: String,
    pub edit_cursor: usize,
    pub input_focused: bool,
    pub path_input: String,
    pub path_cursor: usize,
    pub path_focused: bool,
    pub is_exporting: bool,
    pub is_render: bool,
    pub is_texture_load: bool,
    pub export_formats: [&'static str; 3],
    pub current_fmt_idx: usize,
    pub rect: (f32, f32, f32, f32), // x, y, w, h
    pub view_mode: String,          // "list" or "grid"
    pub sort_by: String,            // "name", "date", "size"
    pub sort_reverse: bool,
    pub font_size: f32,
    pub language: Language,
    pub filename_label: TextLabel,
    pub path_label: TextLabel,
    pub item_labels: Vec<(TextLabel, Option<TextLabel>, Option<TextLabel>, Option<TextLabel>)>,
    pub btn_back_label: TextLabel,
    pub btn_forward_label: TextLabel,
    pub btn_up_label: TextLabel,
    pub btn_view_label: TextLabel,
    pub header_name_label: TextLabel,
    pub header_date_label: TextLabel,
    pub header_type_label: TextLabel,
    pub header_size_label: TextLabel,
    pub col_widths: [f32; 4], // Name, Date, Type, Size
    pub col_order: [usize; 4],
    pub user_has_resized_cols: bool,
    pub scroll_x: f32,
    pub resizing_col: Option<usize>,
    pub resize_drag_start_x: f32,
    pub resize_orig_width: f32,
    pub hovered_col_divider: Option<usize>,
    pub dragging_col_header: Option<usize>,
    pub header_drag_start_x: f32,
    pub header_drag_curr_x: f32,
    pub is_header_dragging: bool,
    pub last_list_w: f32,
    pub btn_ok_label: TextLabel,
    pub btn_cancel_label: TextLabel,
    pub btn_fmt_label: TextLabel,
    pub last_click_time: Instant,
    pub last_click_index: Option<usize>,
    pub clicked_ui: bool,

    dir_gen: Arc<AtomicU64>,
    thumb_req_tx: Option<Sender<ThumbJob>>,
    thumb_res_rx: Option<Receiver<ThumbResult>>,
    thumb_cache: HashMap<String, (u32, u32, u32)>,
    thumb_queued: HashSet<String>,
    preview_label: TextLabel,
    preview_no_lbl: TextLabel,
    preview_info_lbl: TextLabel,
    preview_tex: Option<(u32, u32, u32)>,
    preview_gif: Option<AnimatedTexture>,
    preview_video: Option<VideoTexture>,
    preview_is_audio: bool,
    preview_audio_format: String,
    preview_audio_duration: Option<f32>,
    pub preview_audio_pcm: Option<PathBuf>,
    preview_audio_rx: Option<Receiver<(PathBuf, Option<PathBuf>, Option<f32>)>>,
    preview_file_path: Option<PathBuf>,
}

impl FileDialog {
    pub fn new(font_size: f32) -> Self {
        let current_path = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let language = Language::Ru;
        let settings = FileDialogSettings::load_from_file(FILE_DIALOG_SETTINGS_PATH);

        let mut btn_back = TextLabel::new(font_size * 0.85, Vec4::ONE);
        btn_back.set_text("<");
        let mut btn_forward = TextLabel::new(font_size * 0.85, Vec4::ONE);
        btn_forward.set_text(">");
        let mut btn_up = TextLabel::new(font_size * 0.85, Vec4::ONE);
        btn_up.set_text("^");
        let mut btn_view = TextLabel::new(font_size * 0.76, Vec4::ONE);
        btn_view.set_text(tr(language, "FD_VIEW"));

        let mut header_name = TextLabel::new(font_size * 0.74, Vec4::new(0.9, 0.9, 0.9, 1.0));
        header_name.set_text(tr(language, "FD_NAME"));
        let mut header_date = TextLabel::new(font_size * 0.74, Vec4::new(0.9, 0.9, 0.9, 1.0));
        header_date.set_text(tr(language, "FD_DATE"));
        let mut header_type = TextLabel::new(font_size * 0.74, Vec4::new(0.9, 0.9, 0.9, 1.0));
        header_type.set_text(tr(language, "FD_TYPE"));
        let mut header_size = TextLabel::new(font_size * 0.74, Vec4::new(0.9, 0.9, 0.9, 1.0));
        header_size.set_text(tr(language, "FD_SIZE"));

        let mut btn_ok = TextLabel::new(font_size * 0.80, Vec4::ONE);
        btn_ok.set_text(tr(language, "FD_OK"));
        let mut btn_cancel = TextLabel::new(font_size * 0.80, Vec4::ONE);
        btn_cancel.set_text(tr(language, "FD_CANCEL"));
        let mut btn_fmt = TextLabel::new(font_size * 0.76, Vec4::ONE);
        btn_fmt.set_text(&format!("{}: GLB", tr(language, "FD_FMT")));

        let mut preview_label = TextLabel::new(font_size * 0.68, Vec4::new(0.75, 0.85, 0.96, 1.0));
        preview_label.set_text(tr(language, "FD_PREVIEW"));
        let mut preview_no_lbl = TextLabel::new(font_size * 0.66, Vec4::new(0.58, 0.62, 0.68, 1.0));
        preview_no_lbl.set_text(tr(language, "FD_NO_PREVIEW"));
        let preview_info_lbl = TextLabel::new(font_size * 0.64, Vec4::new(0.70, 0.88, 1.0, 1.0));

        let mut fd = Self {
            active: false,
            mode: "save".to_string(),
            current_path: current_path.clone(),
            history: vec![current_path.clone()],
            history_index: 0,
            file_list: Vec::new(),
            sidebar_items: Vec::new(),
            sidebar_labels: Vec::new(),
            sidebar_scroll_offset: 0,
            sidebar_raw_texts: Vec::new(),
            scroll_offset: 0,
            selected_index: None,
            filename_input: "new_file.ant".to_string(),
            edit_cursor: 12,
            input_focused: true,
            path_input: current_path.to_string_lossy().to_string(),
            path_cursor: 0,
            path_focused: false,
            is_exporting: false,
            is_render: false,
            is_texture_load: false,
            export_formats: ["GLB", "OBJ", "STL"],
            current_fmt_idx: 0,
            rect: (100.0, 80.0, 900.0, 600.0),
            view_mode: settings.view_mode,
            sort_by: settings.sort_by,
            sort_reverse: settings.sort_reverse,
            font_size,
            language,
            filename_label: TextLabel::new(font_size * 0.85, Vec4::ONE),
            path_label: TextLabel::new(font_size * 0.78, Vec4::new(0.9, 0.9, 0.9, 1.0)),
            item_labels: Vec::new(),
            col_widths: settings.col_widths,
            col_order: settings.col_order,
            user_has_resized_cols: settings.user_has_resized_cols,
            scroll_x: 0.0,
            resizing_col: None,
            resize_drag_start_x: 0.0,
            resize_orig_width: 0.0,
            hovered_col_divider: None,
            dragging_col_header: None,
            header_drag_start_x: 0.0,
            header_drag_curr_x: 0.0,
            is_header_dragging: false,
            last_list_w: settings.last_list_w,
            btn_back_label: btn_back,
            btn_forward_label: btn_forward,
            btn_up_label: btn_up,
            btn_view_label: btn_view,
            header_name_label: header_name,
            header_date_label: header_date,
            header_type_label: header_type,
            header_size_label: header_size,
            btn_ok_label: btn_ok,
            btn_cancel_label: btn_cancel,
            btn_fmt_label: btn_fmt,
            last_click_time: Instant::now(),
            last_click_index: None,
            clicked_ui: false,
            dir_gen: Arc::new(AtomicU64::new(1)),
            thumb_req_tx: None,
            thumb_res_rx: None,
            thumb_cache: HashMap::new(),
            thumb_queued: HashSet::new(),
            preview_label,
            preview_no_lbl,
            preview_info_lbl,
            preview_tex: None,
            preview_gif: None,
            preview_video: None,
            preview_is_audio: false,
            preview_audio_format: String::new(),
            preview_audio_duration: None,
            preview_audio_pcm: None,
            preview_audio_rx: None,
            preview_file_path: None,
        };

        fd.regenerate_sidebar();
        fd.refresh_items(font_size);
        fd
    }

    pub fn set_language(&mut self, lang: Language) {
        self.language = lang;
        self.btn_view_label.set_text(tr(lang, "FD_VIEW"));
        self.header_name_label.set_text(tr(lang, "FD_NAME"));
        self.header_date_label.set_text(tr(lang, "FD_DATE"));
        self.header_type_label.set_text(tr(lang, "FD_TYPE"));
        self.header_size_label.set_text(tr(lang, "FD_SIZE"));
        self.btn_ok_label.set_text(tr(lang, "FD_OK"));
        self.btn_cancel_label.set_text(tr(lang, "FD_CANCEL"));
        self.btn_fmt_label.set_text(&format!("{}: {}", tr(lang, "FD_FMT"), self.export_formats[self.current_fmt_idx]));
        self.preview_label.set_text(tr(lang, "FD_PREVIEW"));
        self.preview_no_lbl.set_text(tr(lang, "FD_NO_PREVIEW"));
        self.regenerate_sidebar();
    }

    pub fn save_settings(&self) {
        let settings = FileDialogSettings {
            view_mode: self.view_mode.clone(),
            col_widths: self.col_widths,
            col_order: self.col_order,
            user_has_resized_cols: self.user_has_resized_cols,
            sort_by: self.sort_by.clone(),
            sort_reverse: self.sort_reverse,
            last_list_w: self.last_list_w,
        };
        let _ = settings.save_to_file(FILE_DIALOG_SETTINGS_PATH);
    }

    pub fn update_rect(&mut self, win_w: f32, win_h: f32) {
        let scale = (win_h / 900.0).min(win_w / 1200.0).clamp(0.70, 1.8);
        let fs = (22.0 * scale).clamp(14.0, 32.0);
        self.font_size = fs;

        let max_rw = (win_w - 32.0).max(200.0);
        let min_rw = max_rw.min(500.0);
        let rw = (win_w * 0.82).min((win_h * 1.65).max(720.0)).clamp(min_rw, max_rw);

        let max_rh = (win_h - 32.0).max(180.0);
        let min_rh = max_rh.min(380.0);
        let rh = (win_h * 0.80).clamp(min_rh, max_rh);
        let rx = (win_w - rw) * 0.5;
        let ry = (win_h - rh) * 0.5;
        self.rect = (rx, ry, rw, rh);

        self.btn_back_label.set_font_size(fs * 0.85);
        self.btn_forward_label.set_font_size(fs * 0.85);
        self.btn_up_label.set_font_size(fs * 0.85);
        self.btn_view_label.set_font_size(fs * 0.76);
        self.header_name_label.set_font_size(fs * 0.74);
        self.header_date_label.set_font_size(fs * 0.74);
        self.header_type_label.set_font_size(fs * 0.74);
        self.header_size_label.set_font_size(fs * 0.74);
        self.btn_ok_label.set_font_size(fs * 0.80);
        self.btn_cancel_label.set_font_size(fs * 0.80);
        self.btn_fmt_label.set_font_size(fs * 0.76);
        self.path_label.set_font_size(fs * 0.78);
        self.filename_label.set_font_size(fs * 0.85);
        self.preview_label.set_font_size(fs * 0.68);
        self.preview_no_lbl.set_font_size(fs * 0.66);
        self.preview_info_lbl.set_font_size(fs * 0.64);
        for lbl in &mut self.sidebar_labels {
            lbl.set_font_size(fs * 0.74);
        }
        self.refresh_sidebar_labels_truncation();
        let vis_cnt = self.sidebar_visible_count();
        let max_sb_scroll = self.sidebar_items.len().saturating_sub(vis_cnt);
        self.sidebar_scroll_offset = self.sidebar_scroll_offset.min(max_sb_scroll);

        let sb_w = 195.0;
        let list_w = (rw - sb_w).max(100.0);
        if self.resizing_col.is_none() {
            if self.last_list_w > 0.0 && (self.last_list_w - list_w).abs() > 1.0 {
                let ratio = list_w / self.last_list_w;
                for w in &mut self.col_widths {
                    *w = (*w * ratio).max(45.0);
                }
                let new_total: f32 = self.col_widths.iter().sum();
                if new_total > list_w + 30.0 {
                    let clamp_ratio = (list_w + 30.0) / new_total;
                    for w in &mut self.col_widths {
                        *w = (*w * clamp_ratio).max(45.0);
                    }
                }
            } else if !self.user_has_resized_cols {
                let other_cols = self.col_widths[1] + self.col_widths[2] + self.col_widths[3];
                self.col_widths[0] = (list_w - other_cols).max(160.0);
            }
        }
        self.last_list_w = list_w;
        let max_scroll_x = (self.col_widths.iter().sum::<f32>() - list_w + 30.0).max(0.0);
        self.scroll_x = self.scroll_x.clamp(0.0, max_scroll_x);

        self.update_all_item_labels_truncation();
    }

    pub fn update_all_item_labels_truncation(&mut self) {
        if self.file_list.is_empty() || self.item_labels.len() != self.file_list.len() {
            return;
        }
        let fs = self.font_size;
        let name_fs = fs * 0.78;
        let meta_fs = fs * 0.70;

        for (name_lbl, d_opt, t_opt, s_opt) in &mut self.item_labels {
            name_lbl.set_font_size(name_fs);
            if let Some(d) = d_opt { d.set_font_size(meta_fs); }
            if let Some(t) = t_opt { t.set_font_size(meta_fs); }
            if let Some(s) = s_opt { s.set_font_size(meta_fs); }
        }

        let col_w0 = self.col_widths[0];
        let col_w1 = self.col_widths[1];
        let col_w2 = self.col_widths[2];
        let col_w3 = self.col_widths[3];

        let name_max_w = (col_w0 - 34.0).max(10.0);
        let date_max_w = (col_w1 - 14.0).max(10.0);
        let type_max_w = (col_w2 - 14.0).max(10.0);
        let size_max_w = (col_w3 - 14.0).max(10.0);

        let hdr_fs = fs * 0.74;
        self.header_name_label.set_font_size(hdr_fs);
        self.header_date_label.set_font_size(hdr_fs);
        self.header_type_label.set_font_size(hdr_fs);
        self.header_size_label.set_font_size(hdr_fs);

        self.header_name_label.set_text(&fit_text_to_width(tr(self.language, "FD_NAME"), (col_w0 - 14.0).max(10.0), hdr_fs));
        self.header_date_label.set_text(&fit_text_to_width(tr(self.language, "FD_DATE"), (col_w1 - 14.0).max(10.0), hdr_fs));
        self.header_type_label.set_text(&fit_text_to_width(tr(self.language, "FD_TYPE"), (col_w2 - 14.0).max(10.0), hdr_fs));
        self.header_size_label.set_text(&fit_text_to_width(tr(self.language, "FD_SIZE"), (col_w3 - 14.0).max(10.0), hdr_fs));

        if self.view_mode == "grid" {
            for (idx, item) in self.file_list.iter().enumerate() {
                let disp_name = fit_text_to_width(&item.name, 96.0, name_fs);
                self.item_labels[idx].0.set_text(&disp_name);
            }
        } else {
            for (idx, item) in self.file_list.iter().enumerate() {
                let disp_name = fit_text_to_width(&item.name, name_max_w, name_fs);
                self.item_labels[idx].0.set_text(&disp_name);

                let raw_date = format_date(item.mtime);
                let disp_date = fit_text_to_width(&raw_date, date_max_w, meta_fs);
                if let Some(ref mut d_lbl) = self.item_labels[idx].1 {
                    d_lbl.set_text(&disp_date);
                }

                let disp_type = fit_text_to_width(&item.file_type, type_max_w, meta_fs);
                if let Some(ref mut t_lbl) = self.item_labels[idx].2 {
                    t_lbl.set_text(&disp_type);
                }

                let raw_size = if item.is_dir {
                    String::new()
                } else {
                    format_size(item.size)
                };
                let disp_size = fit_text_to_width(&raw_size, size_max_w, meta_fs);
                if let Some(ref mut s_lbl) = self.item_labels[idx].3 {
                    s_lbl.set_text(&disp_size);
                }
            }
        }
    }

    pub fn sidebar_layout(&self) -> (f32, f32, f32, f32, f32) {
        let (_, ry, _, rh) = self.rect;
        let sb_w = 195.0;
        let footer_y = ry + rh - 58.0;
        let preview_h = if rh >= 420.0 { 138.0 } else { 0.0 };
        let preview_y = footer_y - preview_h - 8.0;
        let lbl_gap = (self.preview_label.height as f32)
            .max(self.font_size * 0.90)
            .max(20.0)
            + 8.0;
        let sb_bottom = if preview_h > 0.0 {
            preview_y - lbl_gap
        } else {
            footer_y - 2.0
        };
        let avail_h = (sb_bottom - (ry + 48.0)).max(24.0);
        let cnt = self.sidebar_items.len().max(1) as f32;
        let sb_item_h = (avail_h / cnt).clamp(24.0, 30.0).min(avail_h);
        (sb_w, sb_item_h, sb_bottom, preview_y, preview_h)
    }

    pub fn sidebar_visible_count(&self) -> usize {
        let (_, ry, _, _) = self.rect;
        let (_, sb_item_h, sb_bottom, _, _) = self.sidebar_layout();
        let avail_h = (sb_bottom - (ry + 48.0)).max(0.0);
        ((avail_h + 0.01) / sb_item_h.max(1.0))
            .floor()
            .max(1.0) as usize
    }

    fn refresh_sidebar_labels_truncation(&mut self) {
        let lbl_fs = self.font_size * 0.74;
        let max_w = 195.0 - 26.0;
        for (idx, lbl) in self.sidebar_labels.iter_mut().enumerate() {
            if let Some(raw) = self.sidebar_raw_texts.get(idx) {
                let fitted = fit_text_to_width(raw, max_w, lbl_fs);
                lbl.set_text(&fitted);
            }
        }
    }

    pub fn regenerate_sidebar(&mut self) {
        self.sidebar_items.clear();
        self.sidebar_labels.clear();
        self.sidebar_raw_texts.clear();

        let mut item_exists: Vec<bool> = Vec::new();
        if let Some(home) = dirs_home() {
            self.sidebar_items.push(("FD_HOME".to_string(), home.clone(), true));
            item_exists.push(home.is_dir());

            let xdg_map = read_linux_xdg_user_dirs(&home);
            for (key, xdg_key, default_name) in [
                ("FD_DESKTOP", "XDG_DESKTOP_DIR", "Desktop"),
                ("FD_DOCS", "XDG_DOCUMENTS_DIR", "Documents"),
                ("FD_DOWN", "XDG_DOWNLOAD_DIR", "Downloads"),
                ("FD_PICTURES", "XDG_PICTURES_DIR", "Pictures"),
                ("FD_VIDEOS", "XDG_VIDEOS_DIR", "Videos"),
                ("FD_MUSIC", "XDG_MUSIC_DIR", "Music"),
            ] {
                let (resolved, exists) =
                    resolve_user_folder_with_map(&home, xdg_key, default_name, &xdg_map);
                self.sidebar_items.push((key.to_string(), resolved, true));
                item_exists.push(exists);
            }
        }

        #[cfg(target_os = "windows")]
        {
            for p in win_paths::list_logical_drives() {
                let label = p.to_string_lossy().to_string();
                let ok = p.exists();
                self.sidebar_items.push((label, p, false));
                item_exists.push(ok);
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            self.sidebar_items
                .push(("/".to_string(), PathBuf::from("/"), false));
            item_exists.push(true);

            let home_opt = dirs_home();
            for (label, path) in collect_unix_volumes(home_opt.as_deref()) {
                self.sidebar_items.push((label, path, false));
                item_exists.push(true);
            }
        }

        let lbl_fs = self.font_size * 0.74;
        for (idx, (name_key, _, is_special)) in self.sidebar_items.iter().enumerate() {
            let raw_text = tr(self.language, name_key).to_string();
            let exists = item_exists.get(idx).copied().unwrap_or(true);
            let color = if *is_special {
                if exists {
                    Vec4::new(0.4, 0.75, 1.0, 1.0)
                } else {
                    Vec4::new(0.42, 0.46, 0.52, 0.75)
                }
            } else {
                Vec4::new(0.85, 0.85, 0.85, 1.0)
            };
            let lbl = TextLabel::new(lbl_fs, color);
            self.sidebar_raw_texts.push(raw_text);
            self.sidebar_labels.push(lbl);
        }
        self.refresh_sidebar_labels_truncation();

        let vis_cnt = self.sidebar_visible_count();
        let max_sb_scroll = self.sidebar_items.len().saturating_sub(vis_cnt);
        self.sidebar_scroll_offset = self.sidebar_scroll_offset.min(max_sb_scroll);
    }

    fn clear_thumb_cache(&mut self) {
        if gl::DeleteTextures::is_loaded() {
            let ids: Vec<u32> = self.thumb_cache.values().map(|v| v.0).filter(|&id| id != 0).collect();
            if !ids.is_empty() {
                unsafe {
                    gl::DeleteTextures(ids.len() as i32, ids.as_ptr());
                }
            }
        }
        self.thumb_cache.clear();
        self.thumb_queued.clear();
    }

    pub fn clear_preview(&mut self) {
        self.preview_file_path = None;
        self.preview_video = None;
        self.preview_is_audio = false;
        self.preview_audio_format.clear();
        self.preview_audio_duration = None;
        self.preview_audio_pcm = None;
        self.preview_audio_rx = None;
        if let Some((tid, _, _)) = self.preview_tex.take() {
            if tid != 0 && gl::DeleteTextures::is_loaded() {
                unsafe {
                    gl::DeleteTextures(1, &tid);
                }
            }
        }
        if let Some(gif) = self.preview_gif.take() {
            if gif.tex_id != 0 && gl::DeleteTextures::is_loaded() {
                unsafe {
                    gl::DeleteTextures(1, &gif.tex_id);
                }
            }
        }
    }

    fn ensure_thumb_worker(&mut self) {
        if self.thumb_req_tx.is_some() || !gl::GenTextures::is_loaded() {
            return;
        }
        let (req_tx, req_rx) = bounded::<ThumbJob>(512);
        let (res_tx, res_rx) = bounded::<ThumbResult>(256);
        let gen_arc = Arc::clone(&self.dir_gen);

        let _ = std::thread::Builder::new()
            .name("anterio_fd_thumbs".to_string())
            .spawn(move || {
                while let Ok(job) = req_rx.recv() {
                    if job.epoch != gen_arc.load(Ordering::Relaxed) {
                        continue;
                    }
                    let name_l = job.name.to_lowercase();
                    let decoded: Option<(u32, u32, Vec<u8>)> = if is_video_extension(&name_l) {
                        grab_first_video_frame_rgba(&job.path, 96).map(|(w, h, mut raw)| {
                            if let Some(img) = image::RgbaImage::from_raw(w, h, std::mem::take(&mut raw)) {
                                let flipped = image::imageops::flip_vertical(&img);
                                (w, h, flipped.into_raw())
                            } else {
                                (w, h, raw)
                            }
                        })
                    } else if name_l.ends_with(".ant") || name_l.ends_with(".zip") {
                        ProjectFile::extract_preview_jpg(&job.path.to_string_lossy()).and_then(|bytes| {
                            let img = image::load_from_memory(&bytes).ok()?;
                            let th = img.thumbnail(96, 96).to_rgba8();
                            Some((th.width(), th.height(), th.into_raw()))
                        })
                    } else if is_image_extension(&name_l) {
                        std::fs::metadata(&job.path)
                            .ok()
                            .filter(|m| m.len() <= 64 * 1024 * 1024)
                            .and_then(|_| {
                                let bytes = std::fs::read(&job.path).ok()?;
                                let img =
                                    decode_image_bytes_with_hint(&job.path.to_string_lossy(), &bytes)
                                        .ok()?;
                                let th = img.thumbnail(96, 96).to_rgba8();
                                Some((th.width(), th.height(), th.into_raw()))
                            })
                    } else {
                        None
                    };

                    if job.epoch != gen_arc.load(Ordering::Relaxed) {
                        continue;
                    }
                    if let Some((width, height, rgba)) = decoded {
                        let _ = res_tx.try_send(ThumbResult {
                            epoch: job.epoch,
                            name: job.name,
                            width,
                            height,
                            rgba,
                        });
                    }
                }
            });

        self.thumb_req_tx = Some(req_tx);
        self.thumb_res_rx = Some(res_rx);
    }

    fn queue_thumbnails_for_current_dir(&mut self) {
        self.queue_visible_and_pending_thumbnails();
    }

    fn queue_visible_and_pending_thumbnails(&mut self) {
        self.ensure_thumb_worker();
        let Some(ref tx) = self.thumb_req_tx else {
            return;
        };
        if self.thumb_queued.len() >= self.file_list.len() {
            return;
        }
        let epoch = self.dir_gen.load(Ordering::Relaxed);
        let len = self.file_list.len();
        let vis_start = self.scroll_offset.saturating_sub(16);
        let vis_end = (self.scroll_offset + 120).min(len);

        // 1. Приоритетно ставим в очередь видимую область вокруг текущего скролла
        for idx in vis_start..vis_end {
            let entry = &self.file_list[idx];
            if entry.is_dir || self.thumb_queued.contains(&entry.name) {
                if entry.is_dir {
                    self.thumb_queued.insert(entry.name.clone());
                }
                continue;
            }
            if is_audio_extension(&entry.name) {
                self.thumb_queued.insert(entry.name.clone());
                continue;
            }
            if tx
                .try_send(ThumbJob {
                    epoch,
                    name: entry.name.clone(),
                    path: self.current_path.join(&entry.name),
                })
                .is_ok()
            {
                self.thumb_queued.insert(entry.name.clone());
            } else {
                return;
            }
        }

        // 2. Постепенно догружаем остальные файлы каталога без ограничения в 160 штук
        if tx.len() < 128 {
            let mut sent_extra = 0usize;
            for entry in &self.file_list {
                if sent_extra >= 32 {
                    break;
                }
                if self.thumb_queued.contains(&entry.name) {
                    continue;
                }
                if entry.is_dir || is_audio_extension(&entry.name) {
                    self.thumb_queued.insert(entry.name.clone());
                    continue;
                }
                if tx
                    .try_send(ThumbJob {
                        epoch,
                        name: entry.name.clone(),
                        path: self.current_path.join(&entry.name),
                    })
                    .is_ok()
                {
                    self.thumb_queued.insert(entry.name.clone());
                    sent_extra += 1;
                } else {
                    break;
                }
            }
        }
    }

    pub fn update(&mut self, dt: f32) {
        if !self.active {
            return;
        }
        if let Some(ref mut gif) = self.preview_gif {
            gif.update(dt);
        }
        if let Some(ref mut vid) = self.preview_video {
            vid.update(dt);
        }
        let got_audio = if let Some(ref rx) = self.preview_audio_rx {
            rx.try_recv().ok()
        } else {
            None
        };
        if let Some((path, pcm_opt, dur_opt)) = got_audio {
            if self.preview_file_path.as_ref() == Some(&path) && self.preview_is_audio {
                self.preview_audio_pcm = pcm_opt;
                if dur_opt.is_some() {
                    self.preview_audio_duration = dur_opt;
                }
                self.refresh_preview_audio_info_label();
            }
            self.preview_audio_rx = None;
        }
    }

    fn refresh_preview_audio_info_label(&mut self) {
        let mut txt = if self.preview_audio_format.is_empty() {
            tr(self.language, "FD_AUDIO_PREVIEW").to_string()
        } else {
            self.preview_audio_format.clone()
        };
        if let Some(d) = self.preview_audio_duration {
            let total_s = d.round().max(0.0) as u32;
            let mins = total_s / 60;
            let secs = total_s % 60;
            txt.push_str(&format!(" • {}:{:02}", mins, secs));
        }
        self.preview_info_lbl.set_text(&txt);
    }

    fn load_preview_for_entry(&mut self, path: PathBuf) {
        if self.preview_file_path.as_ref() == Some(&path) {
            return;
        }
        self.clear_preview();
        self.preview_file_path = Some(path.clone());
        let path_str = path.to_string_lossy().to_string();
        let lower = path_str.to_lowercase();

        if is_audio_extension(&lower) {
            self.preview_is_audio = true;
            self.preview_audio_format = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_uppercase())
                .unwrap_or_else(|| tr(self.language, "FD_AUDIO_PREVIEW").to_string());
            self.refresh_preview_audio_info_label();
            let (tx, rx) = bounded(1);
            self.preview_audio_rx = Some(rx);
            let src = path.clone();
            let _ = std::thread::Builder::new()
                .name("anterio_fd_audio_prev".to_string())
                .spawn(move || {
                    let dur_hint = probe_audio_duration_sec(&src);
                    let cache_dir = std::env::temp_dir().join("anterio_fd_audio_preview");
                    let _ = std::fs::create_dir_all(&cache_dir);
                    let pcm_path = cache_dir.join(format!("fd_prev_{}.pcm", std::process::id()));
                    match decode_audio_to_pcm_file(&src, &pcm_path) {
                        Ok(dur) => {
                            let _ = tx.send((src, Some(pcm_path), dur_hint.or(Some(dur))));
                        }
                        Err(_) => {
                            let _ = tx.send((src, None, dur_hint));
                        }
                    }
                });
            return;
        }

        if !gl::GenTextures::is_loaded() {
            return;
        }

        if is_video_extension(&lower) {
            if let Some(vt) = VideoTexture::start(path, 320, false, gl::CLAMP_TO_EDGE) {
                self.preview_video = Some(vt);
            }
            return;
        }

        if lower.ends_with(".ant") || lower.ends_with(".zip") {
            if let Some(bytes) = ProjectFile::extract_preview_jpg(&path_str) {
                if let Ok(img) = image::load_from_memory(&bytes) {
                    let scaled = img.thumbnail(360, 360).to_rgba8();
                    let (w, h) = scaled.dimensions();
                    let tid = upload_rgba_to_gpu_linear(w, h, scaled.as_raw(), gl::CLAMP_TO_EDGE);
                    self.preview_tex = Some((tid, w, h));
                }
            }
            return;
        }

        if is_image_extension(&lower) {
            if std::fs::metadata(&path).map_or(false, |m| m.len() <= 96 * 1024 * 1024) {
                if let Ok(bytes) = std::fs::read(&path) {
                    let looks_like_gif = is_gif_extension(&lower)
                        || bytes.starts_with(b"GIF87a")
                        || bytes.starts_with(b"GIF89a");
                    if looks_like_gif && bytes.len() <= 64 * 1024 * 1024 {
                        use image::AnimationDecoder;
                        if let Ok(dec) = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(&bytes)) {
                            if let Ok(frames) = dec.into_frames().collect_frames() {
                                if !frames.is_empty() {
                                    let mut anim_frames = Vec::with_capacity(frames.len());
                                    let mut tw = 0u32;
                                    let mut th = 0u32;
                                    for f in frames {
                                        let (num, denom) = f.delay().numer_denom_ms();
                                        let d_ms = if denom > 0 { (num / denom).max(20) } else { 80 };
                                        let dyn_img = image::DynamicImage::ImageRgba8(f.into_buffer());
                                        let resized = if dyn_img.width().max(dyn_img.height()) > 320 {
                                            dyn_img.resize(320, 320, image::imageops::FilterType::Triangle).to_rgba8()
                                        } else {
                                            dyn_img.to_rgba8()
                                        };
                                        tw = resized.width();
                                        th = resized.height();
                                        anim_frames.push((resized.into_raw(), d_ms));
                                    }
                                    if tw > 0 && th > 0 && !anim_frames.is_empty() {
                                        let tid = upload_rgba_to_gpu_linear(tw, th, &anim_frames[0].0, gl::CLAMP_TO_EDGE);
                                        if anim_frames.len() > 1 {
                                            self.preview_gif = Some(AnimatedTexture {
                                                tex_id: tid,
                                                width: tw,
                                                height: th,
                                                frames: anim_frames,
                                                current_frame: 0,
                                                timer: 0.0,
                                            });
                                        } else {
                                            self.preview_tex = Some((tid, tw, th));
                                        }
                                        return;
                                    }
                                }
                            }
                        }
                    }

                    if let Ok(img) = decode_image_bytes_with_hint(&path_str, &bytes) {
                        let scaled = img.thumbnail(360, 360).to_rgba8();
                        let (w, h) = scaled.dimensions();
                        let tid = upload_rgba_to_gpu_linear(w, h, scaled.as_raw(), gl::CLAMP_TO_EDGE);
                        self.preview_tex = Some((tid, w, h));
                    }
                }
            }
        }
    }

    pub fn refresh_items(&mut self, font_size: f32) {
        self.dir_gen.fetch_add(1, Ordering::Relaxed);
        self.clear_thumb_cache();
        self.clear_preview();
        if let Some(ref rx) = self.thumb_res_rx {
            while rx.try_recv().is_ok() {}
        }
        self.file_list.clear();
        self.item_labels.clear();
        self.selected_index = None;
        self.scroll_offset = 0;

        let p_str = self.current_path.to_string_lossy().to_string();
        let max_path_chars = ((self.rect.2 - 190.0) / (font_size * 0.5).max(6.0)).max(20.0) as usize;
        let disp_path = if p_str.chars().count() > max_path_chars {
            let tail: String = p_str.chars().rev().take(max_path_chars - 3).collect::<Vec<_>>().into_iter().rev().collect();
            format!("...{}", tail)
        } else {
            p_str
        };
        self.path_label.set_text(&disp_path);

        if let Ok(entries) = std::fs::read_dir(&self.current_path) {
            for entry in entries.flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with('.') || name.starts_with('$') {
                    continue;
                }
                let is_dir = path.is_dir();
                if !is_dir {
                    let ext = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
                    if self.is_texture_load {
                        if !is_supported_media_extension(&name) {
                            continue;
                        }
                    } else if self.is_exporting {
                        if !["glb", "obj", "stl"].contains(&ext.as_str()) {
                            continue;
                        }
                    } else if self.is_render {
                        if ext != "mp4" {
                            continue;
                        }
                    } else {
                        if !["ant", "zip", "json"].contains(&ext.as_str()) {
                            continue;
                        }
                    }
                }

                let (size, mtime) = if let Ok(meta) = path.metadata() {
                    let sz = if is_dir { 0 } else { meta.len() };
                    let mt = meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    (sz, mt)
                } else {
                    (0, 0)
                };

                let file_type = if is_dir {
                    tr(self.language, "FD_TYPE_DIR").to_string()
                } else {
                    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
                    if ext.is_empty() {
                        tr(self.language, "FD_TYPE_FILE").to_string()
                    } else {
                        ext.to_uppercase()
                    }
                };

                self.file_list.push(FileEntry {
                    name,
                    is_dir,
                    file_type,
                    size,
                    mtime,
                });
            }
        }

        self.sort_items();

        for item in &self.file_list {
            let mut name_lbl = TextLabel::new(font_size * 0.78, Vec4::ONE);
            name_lbl.set_text(&item.name);

            let mut date_lbl = TextLabel::new(font_size * 0.70, Vec4::new(0.75, 0.75, 0.75, 1.0));
            date_lbl.set_text(&format_date(item.mtime));

            let mut type_lbl = TextLabel::new(font_size * 0.70, Vec4::new(0.75, 0.75, 0.75, 1.0));
            type_lbl.set_text(&item.file_type);

            let size_str = if item.is_dir {
                String::new()
            } else {
                format_size(item.size)
            };
            let mut size_lbl = TextLabel::new(font_size * 0.70, Vec4::new(0.75, 0.75, 0.75, 1.0));
            size_lbl.set_text(&size_str);

            self.item_labels.push((name_lbl, Some(date_lbl), Some(type_lbl), Some(size_lbl)));
        }
        self.update_all_item_labels_truncation();
        self.queue_thumbnails_for_current_dir();
    }

    pub fn sort_items(&mut self) {
        let sort_by = self.sort_by.clone();
        let reverse = self.sort_reverse;

        self.file_list.sort_by(|a, b| {
            if a.is_dir != b.is_dir {
                return b.is_dir.cmp(&a.is_dir); // Dirs first
            }
            let ord = match sort_by.as_str() {
                "size" => a.size.cmp(&b.size),
                "date" => a.mtime.cmp(&b.mtime),
                "type" => a.file_type.to_lowercase().cmp(&b.file_type.to_lowercase()),
                _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            };
            if reverse {
                ord.reverse()
            } else {
                ord
            }
        });
    }

    pub fn open(&mut self, mode: &str, is_export: bool, is_render: bool, font_size: f32) {
        self.active = true;
        self.mode = mode.to_string();
        self.is_exporting = is_export;
        self.is_render = is_render;
        self.is_texture_load = false;
        self.last_click_index = None;
        if mode == "load" {
            self.filename_input.clear();
        } else if is_export {
            let ext = self.export_formats[self.current_fmt_idx].to_lowercase();
            self.filename_input = format!("export.{}", ext);
            self.btn_fmt_label.set_text(&format!("{}: {}", tr(self.language, "FD_FMT"), self.export_formats[self.current_fmt_idx]));
        } else if is_render {
            self.filename_input = "cinematic.mp4".to_string();
        } else {
            self.filename_input = "new_file.ant".to_string();
        }
        self.edit_cursor = self.filename_input.chars().count();
        self.input_focused = true;
        self.path_focused = false;
        self.filename_label.set_text(&self.filename_input);
        self.regenerate_sidebar();
        self.refresh_items(font_size);
    }

    fn byte_idx_at_char(s: &str, char_idx: usize) -> usize {
        s.char_indices().nth(char_idx).map(|(b, _)| b).unwrap_or(s.len())
    }

    pub fn handle_char(&mut self, ch: char) {
        if !self.active || ch.is_control() {
            return;
        }
        if self.path_focused {
            let b_idx = Self::byte_idx_at_char(&self.path_input, self.path_cursor);
            self.path_input.insert(b_idx, ch);
            self.path_cursor += 1;
            self.path_label.set_text(&self.path_input);
        } else if self.input_focused && self.mode == "save" {
            let b_idx = Self::byte_idx_at_char(&self.filename_input, self.edit_cursor);
            self.filename_input.insert(b_idx, ch);
            self.edit_cursor += 1;
            self.filename_label.set_text(&self.filename_input);
        }
    }

    pub fn handle_backspace(&mut self) {
        if !self.active {
            return;
        }
        if self.path_focused {
            if self.path_cursor > 0 {
                self.path_cursor -= 1;
                let b_idx = Self::byte_idx_at_char(&self.path_input, self.path_cursor);
                if b_idx < self.path_input.len() {
                    self.path_input.remove(b_idx);
                    self.path_label.set_text(&self.path_input);
                }
            }
        } else if self.input_focused && self.mode == "save" {
            if self.edit_cursor > 0 {
                self.edit_cursor -= 1;
                let b_idx = Self::byte_idx_at_char(&self.filename_input, self.edit_cursor);
                if b_idx < self.filename_input.len() {
                    self.filename_input.remove(b_idx);
                    self.filename_label.set_text(&self.filename_input);
                }
            }
        }
    }

    pub fn handle_key(&mut self, key: KeyCode, is_ctrl: bool, font_size: f32) -> bool {
        if !self.active {
            return false;
        }

        if key == KeyCode::Enter && self.path_focused {
            let target = expand_tilde_path(&self.path_input);
            if target.is_dir() {
                self.change_path(target, font_size);
                self.path_focused = false;
                self.input_focused = true;
            }
            return true;
        }

        let (text, cursor, editable) = if self.path_focused {
            (&mut self.path_input, &mut self.path_cursor, true)
        } else if self.input_focused {
            (&mut self.filename_input, &mut self.edit_cursor, self.mode == "save")
        } else {
            return false;
        };

        let char_len = text.chars().count();
        *cursor = (*cursor).min(char_len);

        match key {
            KeyCode::ArrowLeft => {
                *cursor = cursor.saturating_sub(1);
                return true;
            }
            KeyCode::ArrowRight => {
                *cursor = (*cursor + 1).min(char_len);
                return true;
            }
            KeyCode::Home => {
                *cursor = 0;
                return true;
            }
            KeyCode::End => {
                *cursor = char_len;
                return true;
            }
            KeyCode::Delete if editable => {
                if *cursor < char_len {
                    let b_idx = Self::byte_idx_at_char(text, *cursor);
                    text.remove(b_idx);
                }
                if self.path_focused {
                    self.path_label.set_text(&self.path_input);
                } else {
                    self.filename_label.set_text(&self.filename_input);
                }
                return true;
            }
            KeyCode::KeyC if is_ctrl => {
                if let Ok(mut cb) = arboard::Clipboard::new() {
                    let _ = cb.set_text(text.clone());
                }
                return true;
            }
            KeyCode::KeyV if is_ctrl && editable => {
                if let Ok(mut cb) = arboard::Clipboard::new() {
                    if let Ok(paste) = cb.get_text() {
                        let clean: String = paste.chars().filter(|c| !c.is_control()).collect();
                        let b_idx = Self::byte_idx_at_char(text, *cursor);
                        text.insert_str(b_idx, &clean);
                        *cursor += clean.chars().count();
                        if self.path_focused {
                            self.path_label.set_text(&self.path_input);
                        } else {
                            self.filename_label.set_text(&self.filename_input);
                        }
                    }
                }
                return true;
            }
            _ => false,
        }
    }

    pub fn open_for_texture(&mut self, font_size: f32) {
        self.active = true;
        self.mode = "load".to_string();
        self.is_exporting = false;
        self.is_render = false;
        self.is_texture_load = true;
        self.last_click_index = None;
        self.filename_input.clear();
        self.edit_cursor = 0;
        self.input_focused = true;
        self.path_focused = false;
        self.filename_label.set_text(&self.filename_input);
        self.regenerate_sidebar();
        self.refresh_items(font_size);
    }

    pub fn close(&mut self) {
        self.active = false;
        self.clear_preview();
    }

    pub fn ensure_labels_atlas_valid(&mut self) {
        let (_, _, rw, rh) = self.rect;
        let sb_w = 185.0;
        let item_h = 30.0;
        let list_w = rw - sb_w;
        let header_h = if self.view_mode == "list" { 28.0 } else { 0.0 };
        let max_items = ((rh - 102.0 - header_h) / item_h).max(0.0) as usize;
        let cols_grid = (list_w / 108.0).floor().max(1.0) as usize;
        let rows_grid = ((rh - 90.0) / 110.0).floor().max(1.0) as usize;

        for _pass in 0..2 {
            let epoch_before = TextLabel::current_atlas_epoch();

            self.btn_back_label.ensure_atlas_valid();
            self.btn_forward_label.ensure_atlas_valid();
            self.btn_up_label.ensure_atlas_valid();
            self.btn_view_label.ensure_atlas_valid();
            self.header_name_label.ensure_atlas_valid();
            self.header_date_label.ensure_atlas_valid();
            self.header_type_label.ensure_atlas_valid();
            self.header_size_label.ensure_atlas_valid();
            self.btn_ok_label.ensure_atlas_valid();
            self.btn_cancel_label.ensure_atlas_valid();
            self.btn_fmt_label.ensure_atlas_valid();
            self.path_label.ensure_atlas_valid();
            self.filename_label.ensure_atlas_valid();
            self.preview_label.ensure_atlas_valid();
            self.preview_no_lbl.ensure_atlas_valid();
            self.preview_info_lbl.ensure_atlas_valid();

            for lbl in &mut self.sidebar_labels {
                lbl.ensure_atlas_valid();
            }

            if self.view_mode == "list" {
                for i in 0..max_items {
                    let idx = self.scroll_offset + i;
                    if idx >= self.item_labels.len() {
                        break;
                    }
                    let (ref mut name_lbl, ref mut date_lbl, ref mut type_lbl, ref mut size_lbl) = self.item_labels[idx];
                    name_lbl.ensure_atlas_valid();
                    if let Some(d) = date_lbl {
                        d.ensure_atlas_valid();
                    }
                    if let Some(t) = type_lbl {
                        t.ensure_atlas_valid();
                    }
                    if let Some(s) = size_lbl {
                        s.ensure_atlas_valid();
                    }
                }
            } else {
                let start_idx = (self.scroll_offset / cols_grid) * cols_grid;
                let visible_grid = cols_grid * rows_grid;
                for i in 0..visible_grid {
                    let idx = start_idx + i;
                    if idx >= self.item_labels.len() {
                        break;
                    }
                    self.item_labels[idx].0.ensure_atlas_valid();
                }
            }

            if TextLabel::current_atlas_epoch() == epoch_before {
                break;
            }
        }
    }

    pub fn handle_scroll(&mut self, y_delta: f32) {
        if !self.active {
            return;
        }
        let sb_w = 185.0;
        let list_w = self.rect.2 - sb_w;
        if self.view_mode == "list" {
            let max_items = ((self.rect.3 - 102.0 - 28.0) / 30.0).max(1.0) as usize;
            let max_scroll = self.file_list.len().saturating_sub(max_items);
            if y_delta > 0.0 {
                self.scroll_offset = self.scroll_offset.saturating_sub(y_delta.ceil() as usize);
            } else if y_delta < 0.0 {
                self.scroll_offset = (self.scroll_offset + (-y_delta).ceil() as usize).min(max_scroll);
            }
        } else {
            let cols = (list_w / 108.0).floor().max(1.0) as usize;
            let rows = ((self.rect.3 - 90.0) / 110.0).floor().max(1.0) as usize;
            let total_rows = (self.file_list.len() + cols - 1) / cols;
            let max_scroll = total_rows.saturating_sub(rows) * cols;
            if y_delta > 0.0 {
                self.scroll_offset = self.scroll_offset.saturating_sub(cols);
            } else if y_delta < 0.0 {
                self.scroll_offset = (self.scroll_offset + cols).min(max_scroll);
            }
        }
        self.queue_visible_and_pending_thumbnails();
    }

    pub fn handle_mouse_wheel_ex(&mut self, x_delta: f32, y_delta: f32, is_shift: bool, mouse_pos: (f32, f32)) {
        if !self.active {
            return;
        }
        let (mx, my) = mouse_pos;
        let (rx, ry, rw, _) = self.rect;
        let (sb_w, _, sb_bottom, _, _) = self.sidebar_layout();
        let over_sidebar = mx >= rx && mx <= rx + sb_w && my >= ry + 44.0 && my <= sb_bottom;
        if over_sidebar {
            let vis_cnt = self.sidebar_visible_count();
            let max_sb_scroll = self.sidebar_items.len().saturating_sub(vis_cnt);
            if y_delta > 0.0 {
                self.sidebar_scroll_offset = self
                    .sidebar_scroll_offset
                    .saturating_sub(y_delta.ceil() as usize);
            } else if y_delta < 0.0 {
                self.sidebar_scroll_offset = (self.sidebar_scroll_offset
                    + (-y_delta).ceil() as usize)
                    .min(max_sb_scroll);
            }
            return;
        }
        let list_x = rx + sb_w;
        let list_w = (rw - sb_w).max(100.0);
        let header_y = ry + 44.0;
        let header_h = 28.0;

        let total_cols_w: f32 = self.col_widths.iter().sum();
        let max_scroll_x = (total_cols_w - list_w + 30.0).max(0.0);

        let over_header = mx >= list_x && mx <= list_x + list_w && my >= header_y && my <= header_y + header_h;
        let want_horiz = x_delta.abs() > 0.01 || is_shift || over_header;

        if self.view_mode == "list" && want_horiz && max_scroll_x > 0.0 {
            let h_step = if x_delta.abs() > 0.01 {
                x_delta * 30.0
            } else {
                -y_delta * 40.0
            };
            self.scroll_x = (self.scroll_x + h_step).clamp(0.0, max_scroll_x);
            return;
        }

        self.handle_scroll(y_delta);
    }

    pub fn enter_selected_item(&mut self, font_size: f32) -> Option<PathBuf> {
        if let Some(idx) = self.selected_index {
            if idx < self.file_list.len() {
                let entry = &self.file_list[idx];
                if entry.is_dir {
                    let new_p = self.current_path.join(&entry.name);
                    self.change_path(new_p, font_size);
                    return None;
                } else {
                    self.filename_input = entry.name.clone();
                    self.edit_cursor = self.filename_input.chars().count();
                    self.filename_label.set_text(&self.filename_input);
                    return self.confirm();
                }
            }
        }
        None
    }

    pub fn change_path(&mut self, new_p: PathBuf, font_size: f32) {
        if new_p.is_dir() {
            self.current_path = new_p.clone();
            if self.history_index < self.history.len() - 1 {
                self.history.truncate(self.history_index + 1);
            }
            self.history.push(new_p);
            self.history_index = self.history.len() - 1;
            self.refresh_items(font_size);
        }
    }

    pub fn go_back(&mut self, font_size: f32) {
        if self.history_index > 0 {
            self.history_index -= 1;
            self.current_path = self.history[self.history_index].clone();
            self.refresh_items(font_size);
        }
    }

    pub fn go_forward(&mut self, font_size: f32) {
        if self.history_index < self.history.len() - 1 {
            self.history_index += 1;
            self.current_path = self.history[self.history_index].clone();
            self.refresh_items(font_size);
        }
    }

    pub fn go_up(&mut self, font_size: f32) {
        if let Some(parent) = self.current_path.parent() {
            let p = parent.to_path_buf();
            self.change_path(p, font_size);
        }
    }

    pub fn confirm(&mut self) -> Option<PathBuf> {
        if self.filename_input.is_empty() {
            return None;
        }
        let mut full = self.current_path.join(&self.filename_input);
        if self.mode == "save" {
            if self.is_render {
                if !full.to_string_lossy().to_lowercase().ends_with(".mp4") {
                    full.set_extension("mp4");
                }
            } else if self.is_exporting {
                let ext = self.export_formats[self.current_fmt_idx].to_lowercase();
                if full.extension().is_none() {
                    full.set_extension(ext);
                }
            } else {
                let ext = full.extension().unwrap_or_default().to_string_lossy().to_lowercase();
                if ext != "ant" && ext != "zip" && ext != "json" {
                    full.set_extension("ant");
                }
            }
        } else if self.mode == "load" && !full.is_file() {
            return None;
        }

        self.active = false;
        Some(full)
    }

    pub fn handle_mouse_down(&mut self, mx: f32, my: f32, font_size: f32) -> Option<PathBuf> {
        self.clicked_ui = false;
        if !self.active {
            return None;
        }
        let (rx, ry, rw, rh) = self.rect;
        if mx < rx || mx > rx + rw || my < ry || my > ry + rh {
            return None;
        }

        // Top bar buttons: Back, Forward, Up, Path Box, View
        let top_btn_y = ry + 8.0;
        let btn_sz = 28.0;
        let view_btn_w = 74.0;
        let path_x = rx + 118.0;
        let path_w = (rw - 212.0).max(80.0);

        if my >= top_btn_y && my <= top_btn_y + btn_sz {
            if mx >= rx + 10.0 && mx <= rx + 10.0 + btn_sz {
                self.path_focused = false;
                self.clicked_ui = true;
                self.go_back(font_size);
                return None;
            }
            if mx >= rx + 44.0 && mx <= rx + 44.0 + btn_sz {
                self.path_focused = false;
                self.clicked_ui = true;
                self.go_forward(font_size);
                return None;
            }
            if mx >= rx + 78.0 && mx <= rx + 78.0 + btn_sz {
                self.path_focused = false;
                self.clicked_ui = true;
                self.go_up(font_size);
                return None;
            }
            if mx >= path_x && mx <= path_x + path_w {
                self.clicked_ui = true;
                let was_focused = self.path_focused;
                self.path_focused = true;
                self.input_focused = false;
                if !was_focused {
                    self.path_input = self.current_path.to_string_lossy().to_string();
                    self.path_label.set_text(&self.path_input);
                    let full_end_x = self.path_label.caret_offset_x(self.path_input.chars().count());
                    if full_end_x <= (path_w - 20.0) {
                        let local_x = mx - (path_x + 8.0);
                        self.path_cursor = self.path_label.char_index_at_local_x(local_x);
                    } else {
                        self.path_cursor = self.path_input.chars().count();
                    }
                } else {
                    let old_caret = if self.path_label.text == self.path_input {
                        self.path_label.caret_offset_x(self.path_cursor)
                    } else {
                        crate::render::measure_caret_x(
                            &self.path_input,
                            self.path_label.font_size,
                            self.path_label.outline,
                            self.path_cursor,
                        )
                    };
                    let path_scroll_x = (old_caret - (path_w - 20.0)).max(0.0);
                    let local_x = mx - (path_x + 8.0 - path_scroll_x);
                    self.path_cursor = if self.path_label.text == self.path_input {
                        self.path_label.char_index_at_local_x(local_x)
                    } else {
                        crate::render::find_char_index_at_x_ex(
                            &self.path_input,
                            self.path_label.font_size,
                            self.path_label.outline,
                            local_x,
                        )
                    };
                }
                return None;
            }
            if mx >= rx + rw - view_btn_w - 10.0 && mx <= rx + rw - 10.0 {
                self.path_focused = false;
                self.clicked_ui = true;
                self.view_mode = if self.view_mode == "list" { "grid".to_string() } else { "list".to_string() };
                self.save_settings();
                self.refresh_items(font_size);
                return None;
            }
        }

        if self.path_focused {
            self.path_focused = false;
            self.refresh_items(font_size);
        }

        // Sidebar items (над областью живого предпросмотра в левом нижнем углу)
        let item_h = 30.0;
        let (sb_w, sb_item_h, sb_bottom, _preview_y, _preview_h) = self.sidebar_layout();
        let sb_vis_cnt = self.sidebar_visible_count();
        if mx >= rx && mx <= rx + sb_w && my >= ry + 44.0 && my <= sb_bottom {
            let rel_idx = ((my - (ry + 48.0)).max(0.0) / sb_item_h) as usize;
            let sy = ry + 48.0 + rel_idx as f32 * sb_item_h;
            let idx = self.sidebar_scroll_offset + rel_idx;
            if rel_idx < sb_vis_cnt && sy + sb_item_h <= sb_bottom + 0.5 && idx < self.sidebar_items.len() {
                self.clicked_ui = true;
                let target = self.sidebar_items[idx].1.clone();
                self.change_path(target, font_size);
                return None;
            }
        }

        // Header column sort click & resize drag in list mode (Name, Date, Type, Size)
        let header_y = ry + 44.0;
        let header_h = if self.view_mode == "list" { 28.0 } else { 0.0 };
        let list_x = rx + sb_w;
        let list_w = rw - sb_w;
        if self.view_mode == "list" && my >= header_y && my <= header_y + header_h && mx >= list_x && mx <= list_x + list_w {
            self.clicked_ui = true;
            // 1. Проверка попадания на разделитель колонок (перетаскивание ширины для всех 4 колонок)
            let mut cur_x = list_x - self.scroll_x;
            for slot in 0..4 {
                cur_x += self.col_widths[self.col_order[slot]];
                if (mx - cur_x).abs() <= 6.0 {
                    self.user_has_resized_cols = true;
                    self.resizing_col = Some(slot);
                    self.resize_drag_start_x = mx;
                    self.resize_orig_width = self.col_widths[self.col_order[slot]];
                    return None;
                }
            }

            // 2. Клик по шапке для перемещения колонок местами (reorder) или сортировки
            let mut click_slot = None;
            let mut col_left = list_x - self.scroll_x;
            for slot in 0..4 {
                let w = self.col_widths[self.col_order[slot]];
                if mx >= col_left && mx < col_left + w {
                    click_slot = Some(slot);
                    break;
                }
                col_left += w;
            }

            if let Some(slot) = click_slot {
                self.dragging_col_header = Some(slot);
                self.header_drag_start_x = mx;
                self.header_drag_curr_x = mx;
                self.is_header_dragging = false;
            }
            return None;
        }

        // Main file list / grid
        let list_y = ry + 44.0 + header_h;
        let list_h = rh - 102.0 - header_h;
        if mx >= list_x && mx <= list_x + list_w && my >= list_y && my <= list_y + list_h {
            let clicked_idx = if self.view_mode == "list" {
                self.scroll_offset + ((my - list_y) / item_h) as usize
            } else {
                let item_w_grid = 108.0f32;
                let item_h_grid = 110.0f32;
                let cols = (list_w / item_w_grid).floor().max(1.0) as usize;
                let col = ((mx - list_x) / item_w_grid) as usize;
                let row = ((my - list_y) / item_h_grid) as usize;
                if col < cols {
                    let start_idx = (self.scroll_offset / cols) * cols;
                    start_idx + row * cols + col
                } else {
                    usize::MAX
                }
            };

            if clicked_idx < self.file_list.len() {
                self.clicked_ui = true;
                let now = Instant::now();
                let is_double_click = self.last_click_index == Some(clicked_idx)
                    && now.duration_since(self.last_click_time).as_millis() < 400;
                self.last_click_time = now;
                self.last_click_index = Some(clicked_idx);

                self.selected_index = Some(clicked_idx);
                let entry = &self.file_list[clicked_idx];
                let entry_is_dir = entry.is_dir;
                let entry_name = entry.name.clone();
                if entry_is_dir {
                    self.input_focused = false;
                    self.clear_preview();
                } else {
                    self.filename_input = entry_name.clone();
                    self.edit_cursor = self.filename_input.chars().count();
                    self.input_focused = true;
                    self.filename_label.set_text(&self.filename_input);
                    self.load_preview_for_entry(self.current_path.join(&entry_name));
                }

                if is_double_click {
                    return self.enter_selected_item(font_size);
                }
            }
            return None;
        }

        // Bottom footer buttons & input box
        let footer_y = ry + rh - 58.0;
        let btn_w = 96.0;
        let btn_h = 36.0;
        let ok_x = rx + rw - btn_w - 10.0;
        let cancel_x = ok_x - btn_w - 10.0;
        let fmt_w = 122.0;
        let fmt_x = cancel_x - fmt_w - 10.0;
        let inp_x = rx + sb_w + 10.0;
        let inp_w = if self.mode == "save" && self.is_exporting {
            fmt_x - inp_x - 10.0
        } else {
            cancel_x - inp_x - 10.0
        };
        if mx >= inp_x && mx <= inp_x + inp_w && my >= footer_y + 11.0 && my <= footer_y + 47.0 {
            self.clicked_ui = true;
            let was_focused = self.input_focused;
            self.input_focused = true;
            self.path_focused = false;
            self.selected_index = None;
            let inp_scroll_x = if was_focused {
                let old_caret = if self.filename_label.text == self.filename_input {
                    self.filename_label.caret_offset_x(self.edit_cursor)
                } else {
                    crate::render::measure_caret_x(
                        &self.filename_input,
                        self.filename_label.font_size,
                        self.filename_label.outline,
                        self.edit_cursor,
                    )
                };
                (old_caret - (inp_w - 24.0)).max(0.0)
            } else {
                0.0
            };
            let local_x = mx - (inp_x + 10.0 - inp_scroll_x);
            self.edit_cursor = if self.filename_label.text == self.filename_input {
                self.filename_label.char_index_at_local_x(local_x)
            } else {
                crate::render::find_char_index_at_x_ex(
                    &self.filename_input,
                    self.filename_label.font_size,
                    self.filename_label.outline,
                    local_x,
                )
            };
            return None;
        }

        if my >= footer_y + 11.0 && my <= footer_y + 11.0 + btn_h {
            if mx >= ok_x && mx <= ok_x + btn_w {
                self.clicked_ui = true;
                return self.confirm();
            }
            if mx >= cancel_x && mx <= cancel_x + btn_w {
                self.clicked_ui = true;
                self.close();
                return None;
            }
            if self.mode == "save" && self.is_exporting {
                if mx >= fmt_x && mx <= fmt_x + fmt_w {
                    self.clicked_ui = true;
                    self.current_fmt_idx = (self.current_fmt_idx + 1) % self.export_formats.len();
                    let ext = self.export_formats[self.current_fmt_idx].to_lowercase();
                    self.btn_fmt_label.set_text(&format!("{}: {}", tr(self.language, "FD_FMT"), self.export_formats[self.current_fmt_idx]));
                    let stem = Path::new(&self.filename_input)
                        .file_stem()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_else(|| "export".to_string());
                    self.filename_input = format!("{}.{}", stem, ext);
                    self.edit_cursor = self.filename_input.chars().count();
                    self.filename_label.set_text(&self.filename_input);
                    return None;
                }
            }
        }

        None
    }

    pub fn handle_mouse_motion(&mut self, mx: f32, my: f32) {
        if !self.active {
            return;
        }
        if let Some(slot_idx) = self.resizing_col {
            self.user_has_resized_cols = true;
            let delta = mx - self.resize_drag_start_x;
            let col_id = self.col_order[slot_idx];
            let min_w = if col_id == COL_NAME { 80.0 } else { 45.0 };
            self.col_widths[col_id] = (self.resize_orig_width + delta).max(min_w);
            let total_w: f32 = self.col_widths.iter().sum();
            let sb_w = 195.0;
            let list_w = (self.rect.2 - sb_w).max(100.0);
            let max_scroll = (total_w - list_w + 30.0).max(0.0);
            self.scroll_x = self.scroll_x.clamp(0.0, max_scroll);
            self.update_all_item_labels_truncation();
            return;
        }

        if let Some(drag_slot) = self.dragging_col_header {
            self.header_drag_curr_x = mx;
            if (mx - self.header_drag_start_x).abs() > 6.0 {
                self.is_header_dragging = true;
            }
            if self.is_header_dragging {
                let (rx, _, _, _) = self.rect;
                let sb_w = 195.0;
                let list_x = rx + sb_w;
                let mut cur_left = list_x - self.scroll_x;
                for target_slot in 0..4 {
                    let w = self.col_widths[self.col_order[target_slot]];
                    if mx >= cur_left && mx < cur_left + w {
                        if target_slot != drag_slot {
                            let moving_col = self.col_order[drag_slot];
                            if drag_slot < target_slot {
                                for s in drag_slot..target_slot {
                                    self.col_order[s] = self.col_order[s + 1];
                                }
                            } else {
                                for s in (target_slot..drag_slot).rev() {
                                    self.col_order[s + 1] = self.col_order[s];
                                }
                            }
                            self.col_order[target_slot] = moving_col;
                            self.dragging_col_header = Some(target_slot);
                            self.update_all_item_labels_truncation();
                        }
                        break;
                    }
                    cur_left += w;
                }
                return;
            }
        }

        // Проверяем наведение на разделители колонок в списке
        let (rx, ry, rw, _) = self.rect;
        let sb_w = 195.0;
        let list_x = rx + sb_w;
        let list_w = rw - sb_w;
        let header_y = ry + 44.0;
        let header_h = 28.0;

        self.hovered_col_divider = None;
        if self.view_mode == "list" && my >= header_y && my <= header_y + header_h && mx >= list_x && mx <= list_x + list_w {
            let mut cur_x = list_x - self.scroll_x;
            for slot in 0..4 {
                cur_x += self.col_widths[self.col_order[slot]];
                if (mx - cur_x).abs() <= 5.0 {
                    self.hovered_col_divider = Some(slot);
                    break;
                }
            }
        }
    }

    pub fn handle_mouse_up(&mut self) {
        let mut needs_save = false;
        if let Some(slot) = self.dragging_col_header.take() {
            if !self.is_header_dragging {
                let col_id = self.col_order[slot];
                let col_name = match col_id {
                    COL_NAME => "name",
                    COL_DATE => "date",
                    COL_TYPE => "type",
                    _ => "size",
                };
                if self.sort_by == col_name {
                    self.sort_reverse = !self.sort_reverse;
                } else {
                    self.sort_by = col_name.to_string();
                    self.sort_reverse = false;
                }
                self.refresh_items(self.font_size);
            }
            needs_save = true;
            self.is_header_dragging = false;
        }
        if self.resizing_col.take().is_some() {
            needs_save = true;
        }
        if needs_save {
            self.save_settings();
        }
    }

    pub fn draw(
        &mut self,
        solid_renderer: &mut BatchRenderer,
        sprite_renderer: &mut SpriteRenderer,
        win_w: f32,
        win_h: f32,
        proj_mat: Mat4,
        mouse_pos: (f32, f32),
        is_lmb_down: bool,
    ) {
        if !self.active {
            return;
        }

        let (mx, my) = mouse_pos;
        let draw_btn_box = |solid: &mut BatchRenderer, x: f32, y: f32, w: f32, h: f32, base_bg: Vec4| {
            let hovered = mx >= x && mx <= x + w && my >= y && my <= y + h;
            let (bg, border, bw) = if hovered && is_lmb_down {
                (
                    Vec4::new(0.12, 0.28, 0.48, 0.95),
                    Vec4::new(0.35, 0.75, 1.0, 1.0),
                    2.0,
                )
            } else if hovered {
                (
                    Vec4::new((base_bg.x + 0.14).min(1.0), (base_bg.y + 0.16).min(1.0), (base_bg.z + 0.20).min(1.0), 0.98),
                    Vec4::new(0.50, 0.80, 1.0, 0.95),
                    2.0,
                )
            } else {
                (base_bg, Vec4::new(0.40, 0.40, 0.44, 0.85), 1.0)
            };
            solid.add_quad_2d(x, y, w, h, border);
            solid.add_quad_2d(x + bw, y + bw, w - bw * 2.0, h - bw * 2.0, bg);
        };

        // Fullscreen backdrop
        solid_renderer.add_quad_2d(0.0, 0.0, win_w, win_h, Vec4::new(0.0, 0.0, 0.0, 0.6));

        let (rx, ry, rw, rh) = self.rect;
        // Dialog window
        solid_renderer.add_quad_2d(rx, ry, rw, rh, Vec4::new(0.2, 0.2, 0.2, 1.0));
        // Top toolbar
        solid_renderer.add_quad_2d(rx, ry, rw, 44.0, Vec4::new(0.25, 0.25, 0.25, 1.0));

        // Buttons < > ^
        let btn_y = ry + 8.0;
        let btn_sz = 28.0;
        let nav_bg = Vec4::new(0.30, 0.30, 0.33, 1.0);
        draw_btn_box(solid_renderer, rx + 10.0, btn_y, btn_sz, btn_sz, nav_bg);
        draw_btn_box(solid_renderer, rx + 44.0, btn_y, btn_sz, btn_sz, nav_bg);
        draw_btn_box(solid_renderer, rx + 78.0, btn_y, btn_sz, btn_sz, nav_bg);

        // View mode toggle button <View>
        let view_btn_w = 74.0;
        let view_btn_x = rx + rw - view_btn_w - 10.0;
        draw_btn_box(solid_renderer, view_btn_x, btn_y, view_btn_w, btn_sz, nav_bg);

        // Path address box
        let path_x = rx + 118.0;
        let path_w = (rw - 212.0).max(80.0);
        let path_hovered = mx >= path_x && mx <= path_x + path_w && my >= btn_y && my <= btn_y + btn_sz;
        let path_bg = if self.path_focused {
            Vec4::new(0.08, 0.12, 0.18, 1.0)
        } else if path_hovered {
            Vec4::new(0.16, 0.18, 0.22, 1.0)
        } else {
            Vec4::new(0.12, 0.12, 0.12, 1.0)
        };
        solid_renderer.add_quad_2d(path_x, btn_y, path_w, btn_sz, path_bg);

        if self.thumb_queued.len() < self.file_list.len() {
            self.queue_visible_and_pending_thumbnails();
        }
        // Загрузка готовых миниатюр из фонового потока (до 6 за кадр)
        let cur_gen = self.dir_gen.load(Ordering::Relaxed);
        let mut new_thumbs = Vec::new();
        if let Some(ref rx_res) = self.thumb_res_rx {
            for _ in 0..6 {
                match rx_res.try_recv() {
                    Ok(res) if res.epoch == cur_gen => {
                        new_thumbs.push(res);
                    }
                    Ok(_) => continue,
                    Err(_) => break,
                }
            }
        }
        for res in new_thumbs {
            let tid = upload_rgba_to_gpu_linear(res.width, res.height, &res.rgba, gl::CLAMP_TO_EDGE);
            self.thumb_cache.insert(res.name, (tid, res.width, res.height));
        }

        // Sidebar + подсветка активного и наведённого пути + зона живого предпросмотра в левом нижнем углу
        let item_h = 30.0;
        let footer_y = ry + rh - 58.0;
        let (sb_w, sb_item_h, sb_bottom, preview_y, preview_h) = self.sidebar_layout();
        solid_renderer.add_quad_2d(rx, ry + 44.0, sb_w, rh - 102.0, Vec4::new(0.16, 0.16, 0.16, 1.0));
        let mut best_sb_match: Option<(usize, usize)> = None;
        for (i, (_, item_p, _)) in self.sidebar_items.iter().enumerate() {
            if self.current_path.starts_with(item_p) {
                let len = item_p.to_string_lossy().len();
                if best_sb_match.map_or(true, |(_, best_len)| len > best_len) {
                    best_sb_match = Some((i, len));
                }
            }
        }
        let sb_vis_cnt = self.sidebar_visible_count();
        let active_sb = best_sb_match.map(|(i, _)| i);
        for (vis_i, i) in (self.sidebar_scroll_offset..self.sidebar_items.len())
            .take(sb_vis_cnt)
            .enumerate()
        {
            let sy = ry + 48.0 + vis_i as f32 * sb_item_h;
            let hovered = mx >= rx && mx <= rx + sb_w - 5.0 && my >= sy && my < sy + sb_item_h;
            if active_sb == Some(i) {
                let col = if hovered {
                    Vec4::new(0.32, 0.44, 0.58, 1.0)
                } else {
                    Vec4::new(0.26, 0.36, 0.48, 1.0)
                };
                solid_renderer.add_quad_2d(rx, sy, sb_w, sb_item_h, col);
            } else if hovered {
                solid_renderer.add_quad_2d(rx, sy, sb_w, sb_item_h, Vec4::new(0.24, 0.27, 0.33, 1.0));
            }
        }
        if self.sidebar_items.len() > sb_vis_cnt && sb_vis_cnt > 0 {
            let track_y = ry + 48.0;
            let track_h = (sb_bottom - track_y).max(10.0);
            let total_f = self.sidebar_items.len() as f32;
            let thumb_h = ((sb_vis_cnt as f32 / total_f) * track_h).clamp(14.0, track_h);
            let max_off = (self.sidebar_items.len() - sb_vis_cnt).max(1) as f32;
            let frac = (self.sidebar_scroll_offset as f32 / max_off).clamp(0.0, 1.0);
            let thumb_y = track_y + frac * (track_h - thumb_h);
            solid_renderer.add_quad_2d(rx + sb_w - 4.0, track_y, 3.0, track_h, Vec4::new(0.11, 0.12, 0.14, 0.7));
            solid_renderer.add_quad_2d(rx + sb_w - 4.0, thumb_y, 3.0, thumb_h, Vec4::new(0.45, 0.58, 0.72, 0.9));
        }
        if preview_h > 0.0 {
            solid_renderer.add_quad_2d(
                rx + 6.0,
                sb_bottom + 1.0,
                sb_w - 12.0,
                1.0,
                Vec4::new(0.28, 0.31, 0.36, 0.85),
            );
        }
        if preview_h > 0.0 {
            solid_renderer.add_quad_2d(rx + 6.0, preview_y - 2.0, sb_w - 12.0, preview_h + 4.0, Vec4::new(0.26, 0.30, 0.36, 0.9));
            solid_renderer.add_quad_2d(rx + 8.0, preview_y, sb_w - 16.0, preview_h, Vec4::new(0.09, 0.10, 0.12, 1.0));
        }

        let list_x = rx + sb_w;
        let list_w = rw - sb_w;
        let header_y = ry + 44.0;
        let header_h = if self.view_mode == "list" { 28.0 } else { 0.0 };
        let file_row_y = header_y + header_h;
        let max_items = ((rh - 102.0 - header_h) / item_h) as usize;
        let item_w_grid = 108.0f32;
        let item_h_grid = 110.0f32;
        let cols_grid = (list_w / item_w_grid).floor().max(1.0) as usize;
        let rows_grid = ((rh - 90.0) / item_h_grid).floor().max(1.0) as usize;

        let mut thumbs_to_draw: Vec<(u32, f32, f32, f32, f32)> = Vec::new();
        if self.view_mode == "list" {
            solid_renderer.add_quad_2d(list_x, header_y, list_w, header_h, Vec4::new(0.28, 0.28, 0.28, 1.0));

            let mut col_x = list_x - self.scroll_x;
            let col_names = ["name", "date", "type", "size"];
            for slot in 0..4 {
                let col_idx = self.col_order[slot];
                let w = self.col_widths[col_idx];
                let cx = col_x;
                let cw = w;
                let hovered_hdr = mx >= cx && mx < cx + cw && my >= header_y && my < header_y + header_h;
                let is_dragged = self.is_header_dragging && self.dragging_col_header == Some(slot);
                if is_dragged {
                    solid_renderer.add_quad_2d(cx.max(list_x), header_y, cw.min(list_x + list_w - cx).max(0.0), header_h, Vec4::new(0.20, 0.45, 0.70, 0.95));
                } else if hovered_hdr {
                    solid_renderer.add_quad_2d(cx.max(list_x), header_y, cw.min(list_x + list_w - cx).max(0.0), header_h, Vec4::new(0.36, 0.38, 0.42, 1.0));
                }
                if self.sort_by == col_names[col_idx] {
                    let bar_y = if self.sort_reverse { header_y } else { header_y + header_h - 2.0 };
                    let bx = (cx + 4.0).max(list_x);
                    let bw = (cw - 8.0).min(list_x + list_w - bx).max(0.0);
                    if bw > 2.0 {
                        solid_renderer.add_quad_2d(bx, bar_y, bw, 2.0, Vec4::new(0.95, 0.85, 0.25, 1.0));
                    }
                }
                // Разделитель между колонками (для слотов 0..3 и подсветка 3)
                let is_hov = self.hovered_col_divider == Some(slot) || self.resizing_col == Some(slot);
                if slot < 3 || is_hov {
                    let div_x = cx + cw;
                    let div_col = if is_hov {
                        Vec4::new(0.4, 0.8, 1.0, 1.0)
                    } else {
                        Vec4::new(0.40, 0.42, 0.46, 0.85)
                    };
                    let div_w = if is_hov { 2.0 } else { 1.0 };
                    solid_renderer.add_quad_2d(div_x - div_w * 0.5, header_y + 3.0, div_w, header_h - 6.0, div_col);
                }
                col_x += cw;
            }

            let name_slot = self.col_order.iter().position(|&c| c == COL_NAME).unwrap_or(0);
            let mut name_col_left = list_x - self.scroll_x;
            for s in 0..name_slot {
                name_col_left += self.col_widths[self.col_order[s]];
            }

            for i in 0..max_items {
                let idx = self.scroll_offset + i;
                if idx >= self.file_list.len() {
                    break;
                }
                let iy = file_row_y + i as f32 * item_h;
                let row_hovered = mx >= list_x && mx <= list_x + list_w && my >= iy && my < iy + item_h;
                if self.selected_index == Some(idx) {
                    solid_renderer.add_quad_2d(list_x, iy, list_w, item_h, Vec4::new(0.0, 0.4, 0.8, 0.8));
                } else if row_hovered {
                    solid_renderer.add_quad_2d(list_x, iy, list_w, item_h, Vec4::new(0.27, 0.31, 0.38, 0.8));
                }

                let icon_x = (name_col_left + 6.0).max(list_x - 30.0);
                if !self.file_list[idx].is_dir {
                    if let Some(&(tid, tw, th)) = self.thumb_cache.get(&self.file_list[idx].name) {
                        let box_s = 22.0f32;
                        let asp = tw as f32 / th.max(1) as f32;
                        let (dw, dh) = if asp >= 1.0 { (box_s, box_s / asp) } else { (box_s * asp, box_s) };
                        thumbs_to_draw.push((tid, icon_x - 2.0 + (box_s - dw) * 0.5, iy + (item_h - dh) * 0.5, dw, dh));
                        continue;
                    }
                    if is_audio_extension(&self.file_list[idx].name) {
                        draw_audio_note_icon_2d(
                            solid_renderer,
                            icon_x + 9.0,
                            iy + item_h * 0.5,
                            18.0,
                            Vec4::new(0.32, 0.85, 1.0, 1.0),
                        );
                        continue;
                    }
                }
                draw_file_icon_2d(solid_renderer, icon_x, iy + (item_h - 18.0) * 0.5, 18.0, self.file_list[idx].is_dir);
            }
        } else {
            let start_idx = (self.scroll_offset / cols_grid) * cols_grid;
            let visible_grid = cols_grid * rows_grid;
            for i in 0..visible_grid {
                let idx = start_idx + i;
                if idx >= self.file_list.len() {
                    break;
                }
                let row = i / cols_grid;
                let col = i % cols_grid;
                let ix = list_x + col as f32 * item_w_grid;
                let iy = file_row_y + row as f32 * item_h_grid;
                let cell_hovered = mx >= ix + 4.0 && mx <= ix + item_w_grid - 4.0 && my >= iy + 4.0 && my <= iy + item_h_grid - 4.0;
                if self.selected_index == Some(idx) {
                    solid_renderer.add_quad_2d(ix + 4.0, iy + 4.0, item_w_grid - 8.0, item_h_grid - 8.0, Vec4::new(0.0, 0.4, 0.8, 0.5));
                } else if cell_hovered {
                    solid_renderer.add_quad_2d(ix + 4.0, iy + 4.0, item_w_grid - 8.0, item_h_grid - 8.0, Vec4::new(0.28, 0.33, 0.40, 0.65));
                }
                if !self.file_list[idx].is_dir {
                    if let Some(&(tid, tw, th)) = self.thumb_cache.get(&self.file_list[idx].name) {
                        let box_s = 56.0f32;
                        let asp = tw as f32 / th.max(1) as f32;
                        let (dw, dh) = if asp >= 1.0 { (box_s, box_s / asp) } else { (box_s * asp, box_s) };
                        thumbs_to_draw.push((
                            tid,
                            ix + (item_w_grid - dw) * 0.5,
                            iy + 8.0 + (box_s - dh) * 0.5,
                            dw,
                            dh,
                        ));
                        continue;
                    }
                    if is_audio_extension(&self.file_list[idx].name) {
                        solid_renderer.add_quad_2d(
                            ix + (item_w_grid - 52.0) * 0.5,
                            iy + 10.0,
                            52.0,
                            52.0,
                            Vec4::new(0.14, 0.22, 0.30, 0.92),
                        );
                        draw_audio_note_icon_2d(
                            solid_renderer,
                            ix + item_w_grid * 0.5,
                            iy + 36.0,
                            40.0,
                            Vec4::new(0.38, 0.88, 1.0, 1.0),
                        );
                        continue;
                    }
                }
                let icon_sz = 48.0;
                draw_file_icon_2d(
                    solid_renderer,
                    ix + (item_w_grid - icon_sz) * 0.5,
                    iy + 12.0,
                    icon_sz,
                    self.file_list[idx].is_dir,
                );
            }
        }

        // Footer
        solid_renderer.add_quad_2d(rx, footer_y, rw, 58.0, Vec4::new(0.25, 0.25, 0.25, 1.0));

        // Buttons: Cancel, OK, Format (с подсветкой наведения и рамкой)
        let btn_w = 96.0;
        let btn_h = 36.0;
        let ok_x = rx + rw - btn_w - 10.0;
        let cancel_x = ok_x - btn_w - 10.0;
        let fmt_w = 122.0;
        let fmt_x = cancel_x - fmt_w - 10.0;

        draw_btn_box(solid_renderer, cancel_x, footer_y + 11.0, btn_w, btn_h, Vec4::new(0.30, 0.30, 0.33, 1.0));
        draw_btn_box(solid_renderer, ok_x, footer_y + 11.0, btn_w, btn_h, Vec4::new(0.20, 0.48, 0.68, 1.0));
        if self.mode == "save" && self.is_exporting {
            draw_btn_box(solid_renderer, fmt_x, footer_y + 11.0, fmt_w, btn_h, Vec4::new(0.26, 0.40, 0.52, 1.0));
        }

        // Крупная векторная нота в зоне предпросмотра для аудиофайлов
        if preview_h > 0.0 && self.preview_is_audio {
            let note_cx = rx + sb_w * 0.5;
            let note_cy = preview_y + preview_h * 0.42;
            draw_audio_note_icon_2d(
                solid_renderer,
                note_cx + 1.5,
                note_cy + 1.5,
                68.0,
                Vec4::new(0.0, 0.0, 0.0, 0.55),
            );
            draw_audio_note_icon_2d(
                solid_renderer,
                note_cx,
                note_cy,
                64.0,
                Vec4::new(0.36, 0.88, 1.0, 1.0),
            );
        }

        // Input filename box
        let inp_x = rx + sb_w + 10.0;
        let inp_w = if self.mode == "save" && self.is_exporting {
            fmt_x - inp_x - 10.0
        } else {
            cancel_x - inp_x - 10.0
        };
        let inp_bg = if self.input_focused { Vec4::new(0.08, 0.10, 0.14, 1.0) } else { Vec4::new(0.12, 0.12, 0.12, 1.0) };
        solid_renderer.add_quad_2d(inp_x, footer_y + 11.0, inp_w, btn_h, inp_bg);

        solid_renderer.flush(Mat4::IDENTITY, proj_mat, 1.0);

        // Отрисовка миниатюр файлов (список и сетка)
        for (tid, tx, ty, tw, th) in thumbs_to_draw {
            sprite_renderer.draw_ui_sprite(tid, tx, ty, tw, th, proj_mat, Vec4::ONE);
        }

        // Отрисовка живого предпросмотра (картинка / GIF / видео / превью .ant) в левом нижнем углу
        let mut has_live_preview = false;
        if preview_h > 0.0 {
            let box_x = rx + 8.0;
            let box_y = preview_y;
            let box_w = sb_w - 16.0;
            let box_h = preview_h;
            let draw_fitted = |sr: &mut SpriteRenderer, tid: u32, w: u32, h: u32, flip_v: bool| {
                let asp = w as f32 / h.max(1) as f32;
                let box_asp = box_w / box_h.max(1.0);
                let (dw, dh) = if asp > box_asp {
                    (box_w, box_w / asp)
                } else {
                    (box_h * asp, box_h)
                };
                let dx = box_x + (box_w - dw) * 0.5;
                let dy = box_y + (box_h - dh) * 0.5;
                sr.vertices.clear();
                if flip_v {
                    sr.add_ui_quad(dx, dy, dw, dh, [0.0, 1.0], [1.0, 0.0], Vec4::ONE);
                } else {
                    sr.add_ui_quad(dx, dy, dw, dh, [0.0, 0.0], [1.0, 1.0], Vec4::ONE);
                }
                sr.flush(Mat4::IDENTITY, proj_mat, tid, 0);
            };
            if let Some(ref vid) = self.preview_video {
                draw_fitted(sprite_renderer, vid.tex_id, vid.width, vid.height, true);
                has_live_preview = true;
            } else if let Some(ref gif) = self.preview_gif {
                draw_fitted(sprite_renderer, gif.tex_id, gif.width, gif.height, false);
                has_live_preview = true;
            } else if let Some((tid, pw, ph)) = self.preview_tex {
                draw_fitted(sprite_renderer, tid, pw, ph, false);
                has_live_preview = true;
            } else if self.preview_is_audio {
                has_live_preview = true;
            }
        }

        // --- Render text labels on top of buttons and panels (батчинг через GlyphAtlas) ---
        self.ensure_labels_atlas_valid();
        sprite_renderer.vertices.clear();

        // Toolbar buttons labels: < > ^ View
        if self.btn_back_label.tex_id.is_some() {
            let bx = rx + 10.0 + (btn_sz - self.btn_back_label.width as f32) * 0.5;
            let by = btn_y + (btn_sz - self.btn_back_label.height as f32) * 0.5;
            self.btn_back_label.queue_to_sprite_renderer(sprite_renderer, bx, by, self.btn_back_label.width as f32, self.btn_back_label.height as f32, Vec4::ONE);
        }
        if self.btn_forward_label.tex_id.is_some() {
            let fx = rx + 44.0 + (btn_sz - self.btn_forward_label.width as f32) * 0.5;
            let fy = btn_y + (btn_sz - self.btn_forward_label.height as f32) * 0.5;
            self.btn_forward_label.queue_to_sprite_renderer(sprite_renderer, fx, fy, self.btn_forward_label.width as f32, self.btn_forward_label.height as f32, Vec4::ONE);
        }
        if self.btn_up_label.tex_id.is_some() {
            let ux = rx + 78.0 + (btn_sz - self.btn_up_label.width as f32) * 0.5;
            let uy = btn_y + (btn_sz - self.btn_up_label.height as f32) * 0.5;
            self.btn_up_label.queue_to_sprite_renderer(sprite_renderer, ux, uy, self.btn_up_label.width as f32, self.btn_up_label.height as f32, Vec4::ONE);
        }
        if self.btn_view_label.tex_id.is_some() {
            let vx = view_btn_x + (view_btn_w - self.btn_view_label.width as f32) * 0.5;
            let vy = btn_y + (btn_sz - self.btn_view_label.height as f32) * 0.5;
            self.btn_view_label.queue_to_sprite_renderer(sprite_renderer, vx, vy, self.btn_view_label.width as f32, self.btn_view_label.height as f32, Vec4::ONE);
        }

        // Sidebar items (со строгим аппаратным SCISSOR_TEST, чтобы текст не заходил на зону предпросмотра)
        flush_text_batch(sprite_renderer, proj_mat);
        unsafe {
            gl::Enable(gl::SCISSOR_TEST);
            gl::Scissor(
                rx.round() as i32,
                (win_h - sb_bottom).max(0.0).round() as i32,
                sb_w.max(1.0).round() as i32,
                (sb_bottom - (ry + 44.0)).max(1.0).round() as i32,
            );
        }
        for (vis_i, i) in (self.sidebar_scroll_offset..self.sidebar_labels.len())
            .take(sb_vis_cnt)
            .enumerate()
        {
            let sy = ry + 48.0 + vis_i as f32 * sb_item_h;
            let lbl = &self.sidebar_labels[i];
            if lbl.tex_id.is_some() {
                let lw = lbl.width as f32;
                let lh = lbl.height as f32;
                let sc = ((sb_w - 24.0) / lw.max(1.0))
                    .min((sb_item_h - 4.0) / lh.max(1.0))
                    .min(1.0);
                let dw = lw * sc;
                let dh = lh * sc;
                let ty = sy + (sb_item_h - dh) * 0.5;
                lbl.queue_to_sprite_renderer(sprite_renderer, rx + 12.0, ty, dw, dh, Vec4::ONE);
            }
        }
        flush_text_batch(sprite_renderer, proj_mat);
        unsafe {
            gl::Disable(gl::SCISSOR_TEST);
        }

        if preview_h > 0.0 {
            if self.preview_label.tex_id.is_some() {
                let p_lh = (self.preview_label.height as f32).max(16.0);
                let p_lw = self.preview_label.width as f32;
                let p_sc = ((sb_w - 20.0) / p_lw.max(1.0)).min(1.0);
                let py_title = (preview_y - p_lh * p_sc - 4.0).max(sb_bottom + 3.0);
                self.preview_label.queue_to_sprite_renderer(
                    sprite_renderer,
                    rx + 10.0,
                    py_title,
                    p_lw * p_sc,
                    p_lh * p_sc,
                    Vec4::ONE,
                );
            }
            if self.preview_is_audio && self.preview_info_lbl.tex_id.is_some() {
                let iw = self.preview_info_lbl.width as f32;
                let ih = self.preview_info_lbl.height as f32;
                let ratio = ((sb_w - 24.0) / iw.max(1.0)).min(1.0);
                self.preview_info_lbl.queue_to_sprite_renderer(
                    sprite_renderer,
                    rx + 8.0 + ((sb_w - 16.0) - iw * ratio) * 0.5,
                    preview_y + preview_h - ih * ratio - 10.0,
                    iw * ratio,
                    ih * ratio,
                    Vec4::ONE,
                );
            } else if !has_live_preview && self.preview_no_lbl.tex_id.is_some() {
                let nw = self.preview_no_lbl.width as f32;
                let nh = self.preview_no_lbl.height as f32;
                let ratio = ((sb_w - 24.0) / nw.max(1.0)).min(1.0);
                self.preview_no_lbl.queue_to_sprite_renderer(
                    sprite_renderer,
                    rx + 8.0 + ((sb_w - 16.0) - nw * ratio) * 0.5,
                    preview_y + (preview_h - nh * ratio) * 0.5,
                    nw * ratio,
                    nh * ratio,
                    Vec4::ONE,
                );
            }
        }

        // Отрисовка списка файлов и заголовков с аппаратным отсечением по области таблицы
        flush_text_batch(sprite_renderer, proj_mat);
        unsafe {
            gl::Enable(gl::SCISSOR_TEST);
            gl::Scissor(
                list_x.round() as i32,
                (win_h - footer_y).max(0.0).round() as i32,
                list_w.round() as i32,
                (footer_y - header_y).max(1.0).round() as i32,
            );
        }

        if self.view_mode == "list" {
            let sc_x = self.scroll_x;
            let mut slot_x = [0.0f32; 4];
            let mut cur_x = list_x - sc_x;
            for slot in 0..4 {
                slot_x[slot] = cur_x;
                cur_x += self.col_widths[self.col_order[slot]];
            }

            let hdr_ty = header_y + (header_h - self.header_name_label.height as f32) * 0.5;

            for slot in 0..4 {
                let col_id = self.col_order[slot];
                let sx = slot_x[slot] + 8.0;
                let hdr_lbl = match col_id {
                    COL_NAME => &self.header_name_label,
                    COL_DATE => &self.header_date_label,
                    COL_TYPE => &self.header_type_label,
                    _ => &self.header_size_label,
                };
                if hdr_lbl.tex_id.is_some() {
                    hdr_lbl.queue_to_sprite_renderer(sprite_renderer, sx, hdr_ty, hdr_lbl.width as f32, hdr_lbl.height as f32, Vec4::ONE);
                }
            }

            for i in 0..max_items {
                let idx = self.scroll_offset + i;
                if idx >= self.item_labels.len() {
                    break;
                }
                let iy = file_row_y + i as f32 * item_h;
                let (name_lbl, date_lbl, type_lbl, size_lbl) = &self.item_labels[idx];

                for slot in 0..4 {
                    let col_id = self.col_order[slot];
                    let sx = slot_x[slot];
                    match col_id {
                        COL_NAME => {
                            let name_ty = iy + (item_h - name_lbl.height as f32) * 0.5;
                            if name_lbl.tex_id.is_some() {
                                name_lbl.queue_to_sprite_renderer(sprite_renderer, sx + 28.0, name_ty, name_lbl.width as f32, name_lbl.height as f32, Vec4::ONE);
                            }
                        }
                        COL_DATE => {
                            if let Some(date_lbl) = date_lbl {
                                let date_ty = iy + (item_h - date_lbl.height as f32) * 0.5;
                                if date_lbl.tex_id.is_some() {
                                    date_lbl.queue_to_sprite_renderer(sprite_renderer, sx + 8.0, date_ty, date_lbl.width as f32, date_lbl.height as f32, Vec4::ONE);
                                }
                            }
                        }
                        COL_TYPE => {
                            if let Some(type_lbl) = type_lbl {
                                let type_ty = iy + (item_h - type_lbl.height as f32) * 0.5;
                                if type_lbl.tex_id.is_some() {
                                    type_lbl.queue_to_sprite_renderer(sprite_renderer, sx + 8.0, type_ty, type_lbl.width as f32, type_lbl.height as f32, Vec4::ONE);
                                }
                            }
                        }
                        _ => {
                            if let Some(size_lbl) = size_lbl {
                                let size_ty = iy + (item_h - size_lbl.height as f32) * 0.5;
                                if size_lbl.tex_id.is_some() {
                                    size_lbl.queue_to_sprite_renderer(sprite_renderer, sx + 8.0, size_ty, size_lbl.width as f32, size_lbl.height as f32, Vec4::ONE);
                                }
                            }
                        }
                    }
                }
            }
        } else {
            let start_idx = (self.scroll_offset / cols_grid) * cols_grid;
            let visible_grid = cols_grid * rows_grid;
            for i in 0..visible_grid {
                let idx = start_idx + i;
                if idx >= self.item_labels.len() {
                    break;
                }
                let row = i / cols_grid;
                let col = i % cols_grid;
                let ix = list_x + col as f32 * item_w_grid;
                let iy = file_row_y + row as f32 * item_h_grid;
                let (name_lbl, _, _, _) = &self.item_labels[idx];
                if name_lbl.tex_id.is_some() {
                    let tx = ix + (item_w_grid - name_lbl.width as f32) * 0.5;
                    name_lbl.queue_to_sprite_renderer(sprite_renderer, tx, iy + 68.0, name_lbl.width as f32, name_lbl.height as f32, Vec4::ONE);
                }
            }
        }

        flush_text_batch(sprite_renderer, proj_mat);
        unsafe {
            gl::Disable(gl::SCISSOR_TEST);
        }

        // Footer buttons: Cancel, OK, Format
        if self.btn_cancel_label.tex_id.is_some() {
            let lw = self.btn_cancel_label.width as f32;
            let lh = self.btn_cancel_label.height as f32;
            let sc = ((btn_w - 10.0) / lw.max(1.0)).min((btn_h - 6.0) / lh.max(1.0)).min(1.0);
            let dw = lw * sc;
            let dh = lh * sc;
            let cx = cancel_x + (btn_w - dw) * 0.5;
            let cy = footer_y + 11.0 + (btn_h - dh) * 0.5;
            self.btn_cancel_label.queue_to_sprite_renderer(sprite_renderer, cx, cy, dw, dh, Vec4::ONE);
        }
        if self.btn_ok_label.tex_id.is_some() {
            let lw = self.btn_ok_label.width as f32;
            let lh = self.btn_ok_label.height as f32;
            let sc = ((btn_w - 10.0) / lw.max(1.0)).min((btn_h - 6.0) / lh.max(1.0)).min(1.0);
            let dw = lw * sc;
            let dh = lh * sc;
            let ox = ok_x + (btn_w - dw) * 0.5;
            let oy = footer_y + 11.0 + (btn_h - dh) * 0.5;
            self.btn_ok_label.queue_to_sprite_renderer(sprite_renderer, ox, oy, dw, dh, Vec4::ONE);
        }
        if self.mode == "save" && self.is_exporting {
            if self.btn_fmt_label.tex_id.is_some() {
                let lw = self.btn_fmt_label.width as f32;
                let lh = self.btn_fmt_label.height as f32;
                let sc = ((fmt_w - 10.0) / lw.max(1.0)).min((btn_h - 6.0) / lh.max(1.0)).min(1.0);
                let dw = lw * sc;
                let dh = lh * sc;
                let fx = fmt_x + (fmt_w - dw) * 0.5;
                let fy = footer_y + 11.0 + (btn_h - dh) * 0.5;
                self.btn_fmt_label.queue_to_sprite_renderer(sprite_renderer, fx, fy, dw, dh, Vec4::ONE);
            }
        }

        flush_text_batch(sprite_renderer, proj_mat);

        let path_caret_x = if self.path_focused {
            if self.path_label.text == self.path_input {
                self.path_label.caret_offset_x(self.path_cursor)
            } else {
                crate::render::measure_caret_x(
                    &self.path_input,
                    self.path_label.font_size,
                    self.path_label.outline,
                    self.path_cursor,
                )
            }
        } else {
            0.0
        };
        let path_scroll_x = if self.path_focused {
            (path_caret_x - (path_w - 20.0)).max(0.0)
        } else {
            0.0
        };
        if self.path_label.tex_id.is_some() {
            let py = btn_y + (btn_sz - self.path_label.height as f32) * 0.5;
            unsafe {
                gl::Enable(gl::SCISSOR_TEST);
                gl::Scissor(
                    path_x.round() as i32,
                    (win_h - (btn_y + btn_sz)).max(0.0).round() as i32,
                    path_w.max(1.0).round() as i32,
                    btn_sz.max(1.0).round() as i32,
                );
            }
            self.path_label.draw(sprite_renderer, path_x + 8.0 - path_scroll_x, py, self.path_label.width as f32, self.path_label.height as f32, proj_mat, Vec4::ONE);
            unsafe {
                gl::Disable(gl::SCISSOR_TEST);
            }
        }

        // Input filename label + курсоры ввода (со скроллом и точным позиционированием)
        let inp_caret_x = if self.input_focused {
            if self.filename_label.text == self.filename_input {
                self.filename_label.caret_offset_x(self.edit_cursor)
            } else {
                crate::render::measure_caret_x(
                    &self.filename_input,
                    self.filename_label.font_size,
                    self.filename_label.outline,
                    self.edit_cursor,
                )
            }
        } else {
            0.0
        };
        let inp_scroll_x = if self.input_focused {
            (inp_caret_x - (inp_w - 24.0)).max(0.0)
        } else {
            0.0
        };
        if self.filename_label.tex_id.is_some() {
            let fy = footer_y + 11.0 + (btn_h - self.filename_label.height as f32) * 0.5;
            unsafe {
                gl::Enable(gl::SCISSOR_TEST);
                gl::Scissor(
                    inp_x.round() as i32,
                    (win_h - (footer_y + 11.0 + btn_h)).max(0.0).round() as i32,
                    inp_w.max(1.0).round() as i32,
                    btn_h.round() as i32,
                );
            }
            self.filename_label.draw(sprite_renderer, inp_x + 10.0 - inp_scroll_x, fy, self.filename_label.width as f32, self.filename_label.height as f32, proj_mat, Vec4::ONE);
            unsafe {
                gl::Disable(gl::SCISSOR_TEST);
            }
        }

        let blink_on = (std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() / 500)
            .unwrap_or(0) % 2) == 0;
        if blink_on {
            if self.input_focused {
                let cx = (inp_x + 10.0 + inp_caret_x - inp_scroll_x).clamp(inp_x + 4.0, inp_x + inp_w - 4.0);
                solid_renderer.add_quad_2d(cx, footer_y + 15.0, 2.0, btn_h - 8.0, Vec4::ONE);
                solid_renderer.flush(Mat4::IDENTITY, proj_mat, 1.0);
            } else if self.path_focused {
                let cx = (path_x + 8.0 + path_caret_x - path_scroll_x).clamp(path_x + 4.0, path_x + path_w - 4.0);
                solid_renderer.add_quad_2d(cx, btn_y + 4.0, 2.0, btn_sz - 8.0, Vec4::ONE);
                solid_renderer.flush(Mat4::IDENTITY, proj_mat, 1.0);
            }
        }
    }
}

impl Drop for FileDialog {
    fn drop(&mut self) {
        self.save_settings();
        self.clear_thumb_cache();
        self.clear_preview();
    }
}

pub fn draw_audio_note_icon_2d(solid: &mut BatchRenderer, cx: f32, cy: f32, sz: f32, col: Vec4) {
    let c = col.to_array();
    let mut push_tri = |x0: f32, y0: f32, x1: f32, y1: f32, x2: f32, y2: f32| {
        solid.vertices.push(BatchVertex {
            pos: [cx + x0 * sz, cy + y0 * sz, 0.0],
            color: c,
        });
        solid.vertices.push(BatchVertex {
            pos: [cx + x1 * sz, cy + y1 * sz, 0.0],
            color: c,
        });
        solid.vertices.push(BatchVertex {
            pos: [cx + x2 * sz, cy + y2 * sz, 0.0],
            color: c,
        });
    };

    // Две наклонные овальные головки нот (в 2D ось Y направлена вниз)
    let draw_oval = |push_tri: &mut dyn FnMut(f32, f32, f32, f32, f32, f32), hx: f32, hy: f32| {
        let rx = 0.14f32;
        let ry = 0.10f32;
        let ang = -0.35f32;
        let (sa, ca) = ang.sin_cos();
        let segs = 12usize;
        for i in 0..segs {
            let a0 = (i as f32 / segs as f32) * std::f32::consts::TAU;
            let a1 = ((i + 1) as f32 / segs as f32) * std::f32::consts::TAU;
            let px0 = a0.cos() * rx;
            let py0 = a0.sin() * ry;
            let px1 = a1.cos() * rx;
            let py1 = a1.sin() * ry;
            let rx0 = hx + px0 * ca - py0 * sa;
            let ry0 = hy + px0 * sa + py0 * ca;
            let rx1 = hx + px1 * ca - py1 * sa;
            let ry1 = hy + px1 * sa + py1 * ca;
            push_tri(hx, hy, rx0, ry0, rx1, ry1);
        }
    };
    draw_oval(&mut push_tri, -0.24, 0.28);
    draw_oval(&mut push_tri, 0.22, 0.22);

    // Левый штиль
    push_tri(-0.15, -0.32, -0.09, -0.32, -0.09, 0.28);
    push_tri(-0.15, -0.32, -0.09, 0.28, -0.15, 0.28);

    // Правый штиль
    push_tri(0.31, -0.42, 0.37, -0.42, 0.37, 0.22);
    push_tri(0.31, -0.42, 0.37, 0.22, 0.31, 0.22);

    // Наклонное верхнее ребро-перекладина
    push_tri(-0.15, -0.34, 0.37, -0.44, 0.37, -0.33);
    push_tri(-0.15, -0.34, 0.37, -0.33, -0.15, -0.23);
}

fn draw_file_icon_2d(solid: &mut BatchRenderer, x: f32, y: f32, sz: f32, is_dir: bool) {
    if is_dir {
        solid.add_quad_2d(x, y + sz * 0.15, sz * 0.42, sz * 0.18, Vec4::new(0.85, 0.65, 0.15, 1.0));
        solid.add_quad_2d(x, y + sz * 0.28, sz, sz * 0.65, Vec4::new(0.95, 0.75, 0.22, 1.0));
    } else {
        solid.add_quad_2d(x + sz * 0.18, y + sz * 0.05, sz * 0.64, sz * 0.90, Vec4::new(0.92, 0.92, 0.94, 1.0));
        solid.add_quad_2d(x + sz * 0.28, y + sz * 0.28, sz * 0.44, sz * 0.08, Vec4::new(0.5, 0.5, 0.55, 1.0));
        solid.add_quad_2d(x + sz * 0.28, y + sz * 0.46, sz * 0.44, sz * 0.08, Vec4::new(0.5, 0.5, 0.55, 1.0));
        solid.add_quad_2d(x + sz * 0.28, y + sz * 0.64, sz * 0.44, sz * 0.08, Vec4::new(0.5, 0.5, 0.55, 1.0));
    }
}

fn dirs_home() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        if let Ok(p) = std::env::var("USERPROFILE") {
            let pb = PathBuf::from(p);
            if !pb.as_os_str().is_empty() {
                return Some(pb);
            }
        }
        if let (Ok(drv), Ok(path)) = (std::env::var("HOMEDRIVE"), std::env::var("HOMEPATH")) {
            let pb = PathBuf::from(format!("{}{}", drv, path));
            if !pb.as_os_str().is_empty() {
                return Some(pb);
            }
        }
        None
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::env::var("HOME")
            .ok()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    }
}

#[allow(dead_code)]
pub fn expand_tilde_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        return dirs_home().unwrap_or_else(|| PathBuf::from(trimmed));
    }
    if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
    {
        if let Some(home) = dirs_home() {
            return home.join(rest);
        }
    }
    PathBuf::from(trimmed)
}

#[allow(dead_code)]
fn unescape_xdg_value(raw: &str) -> String {
    let mut s = raw.trim();
    if s.len() >= 2 && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\''))) {
        s = &s[1..s.len() - 1];
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(next_ch) = chars.next() {
                out.push(next_ch);
            }
        } else {
            out.push(ch);
        }
    }
    out
}

#[allow(dead_code)]
fn expand_xdg_dir_value(raw_val: &str, home: &Path) -> Option<PathBuf> {
    let unescaped = unescape_xdg_value(raw_val);
    let trimmed = unescaped.trim().trim_end_matches(['/', '\\']);
    if trimmed.is_empty()
        || trimmed == "$HOME"
        || trimmed == "${HOME}"
        || trimmed == "~"
    {
        return None;
    }
    if let Some(rest) = trimmed
        .strip_prefix("$HOME/")
        .or_else(|| trimmed.strip_prefix("${HOME}/"))
        .or_else(|| trimmed.strip_prefix("~/"))
    {
        if rest.is_empty() {
            return None;
        }
        return Some(home.join(rest));
    }
    let pb = PathBuf::from(trimmed);
    if pb == home {
        None
    } else {
        Some(pb)
    }
}

#[allow(dead_code)]
pub fn parse_xdg_user_dirs_str(content: &str, home: &Path) -> HashMap<String, PathBuf> {
    let mut map = HashMap::new();
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(eq_pos) = line.find('=') {
            let key = line[..eq_pos].trim();
            if !key.starts_with("XDG_") || !key.ends_with("_DIR") {
                continue;
            }
            let rhs = line[eq_pos + 1..].trim();
            if let Some(path) = expand_xdg_dir_value(rhs, home) {
                map.insert(key.to_string(), path);
            }
        }
    }
    map
}

#[allow(dead_code)]
fn read_linux_xdg_user_dirs(home: &Path) -> HashMap<String, PathBuf> {
    #[cfg(not(target_os = "windows"))]
    {
        let cfg_path = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
            .join("user-dirs.dirs");
        if let Ok(content) = std::fs::read_to_string(&cfg_path) {
            return parse_xdg_user_dirs_str(&content, home);
        }
    }
    #[cfg(target_os = "windows")]
    let _ = home;
    HashMap::new()
}

#[allow(dead_code)]
pub fn decode_proc_mounts_escape(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 3 < bytes.len() {
            let d0 = bytes[i + 1];
            let d1 = bytes[i + 2];
            let d2 = bytes[i + 3];
            if (b'0'..=b'7').contains(&d0)
                && (b'0'..=b'7').contains(&d1)
                && (b'0'..=b'7').contains(&d2)
            {
                let val = ((d0 - b'0') << 6) | ((d1 - b'0') << 3) | (d2 - b'0');
                out.push(val);
                i += 4;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

#[allow(dead_code)]
pub fn parse_linux_mounts_str(content: &str, home: Option<&Path>) -> Vec<(String, PathBuf)> {
    let mut volumes: Vec<(String, PathBuf)> = Vec::new();
    let mut seen_paths: HashSet<PathBuf> = HashSet::new();

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(device) = parts.next() else { continue };
        let Some(raw_mount) = parts.next() else { continue };
        let Some(fstype) = parts.next() else { continue };

        if matches!(
            fstype,
            "proc"
                | "sysfs"
                | "tmpfs"
                | "devtmpfs"
                | "devpts"
                | "cgroup"
                | "cgroup2"
                | "pstore"
                | "bpf"
                | "tracefs"
                | "debugfs"
                | "securityfs"
                | "configfs"
                | "fusectl"
                | "hugetlbfs"
                | "mqueue"
                | "autofs"
                | "overlay"
                | "squashfs"
                | "rpc_pipefs"
                | "nfsd"
                | "binfmt_misc"
                | "efivarfs"
                | "ramfs"
                | "nsfs"
                | "fuse.portal"
                | "fuse.gvfsd-fuse"
                | "fuse.lxcfs"
                | "devfs"
                | "fdescfs"
        ) {
            continue;
        }

        let mount_str = decode_proc_mounts_escape(raw_mount);
        if mount_str == "/" || mount_str == "/home" {
            continue;
        }
        let mount_path = PathBuf::from(&mount_str);
        if let Some(h) = home {
            if mount_path == h || h.starts_with(&mount_path) {
                continue;
            }
        }

        let is_system_dir = [
            "/proc",
            "/sys",
            "/dev",
            "/boot",
            "/snap",
            "/var",
            "/usr",
            "/etc",
            "/tmp",
            "/lib",
            "/opt",
            "/srv",
            "/root",
            "/lost+found",
        ]
        .iter()
        .any(|&prefix| mount_str == prefix || mount_str.starts_with(&format!("{}/", prefix)));
        if is_system_dir {
            continue;
        }
        if mount_str.starts_with("/run") && !mount_str.starts_with("/run/media/") {
            continue;
        }

        let is_mount_root = mount_str.starts_with("/media/")
            || mount_str.starts_with("/run/media/")
            || mount_str.starts_with("/mnt/");
        let is_net_or_ext_fs = matches!(
            fstype,
            "cifs"
                | "smb3"
                | "nfs"
                | "nfs4"
                | "sshfs"
                | "9p"
                | "drvfs"
                | "fuse.sshfs"
                | "fuse.rclone"
                | "fuseblk"
                | "exfat"
                | "vfat"
                | "ntfs"
                | "ntfs3"
        );
        let is_block_dev = device.starts_with("/dev/sd")
            || device.starts_with("/dev/nvme")
            || device.starts_with("/dev/mmcblk")
            || device.starts_with("/dev/vd")
            || device.starts_with("/dev/hd")
            || device.starts_with("/dev/mapper/");

        if !is_mount_root && !is_net_or_ext_fs && !is_block_dev {
            continue;
        }
        if !seen_paths.insert(mount_path.clone()) {
            continue;
        }

        let label = format_unix_volume_label(&mount_str, &mount_path);
        volumes.push((label, mount_path));
    }

    volumes
}

#[allow(dead_code)]
fn format_unix_volume_label(mount_str: &str, mount_path: &Path) -> String {
    if let Some(rest) = mount_str.strip_prefix("/mnt/") {
        if !rest.is_empty() && !rest.contains('/') {
            return format!("mnt: {}", rest);
        }
    }
    mount_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| mount_str.to_string())
}

#[cfg(not(target_os = "windows"))]
fn collect_unix_volumes(home: Option<&Path>) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();

    #[cfg(target_os = "linux")]
    {
        if let Ok(mounts_txt) = std::fs::read_to_string("/proc/mounts") {
            for (label, path) in parse_linux_mounts_str(&mounts_txt, home) {
                if path.is_dir() && seen.insert(path.clone()) {
                    out.push((label, path));
                }
            }
        }

        let user = std::env::var("USER")
            .or_else(|_| std::env::var("LOGNAME"))
            .ok()
            .filter(|s| !s.is_empty());
        let mut scan_roots: Vec<PathBuf> = Vec::new();
        if let Some(ref u) = user {
            scan_roots.push(PathBuf::from("/media").join(u));
            scan_roots.push(PathBuf::from("/run/media").join(u));
        }
        scan_roots.push(PathBuf::from("/media"));
        scan_roots.push(PathBuf::from("/mnt"));

        for root in scan_roots {
            if let Ok(entries) = std::fs::read_dir(&root) {
                let mut sub_dirs: Vec<PathBuf> = entries
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_dir())
                    .collect();
                sub_dirs.sort();
                for p in sub_dirs {
                    if let Some(ref u) = user {
                        if root == Path::new("/media") && p.file_name().and_then(|n| n.to_str()) == Some(u.as_str()) {
                            continue;
                        }
                    }
                    if seen.insert(p.clone()) {
                        let s = p.to_string_lossy().to_string();
                        let label = format_unix_volume_label(&s, &p);
                        out.push((label, p));
                    }
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        let _ = home;
        if let Ok(entries) = std::fs::read_dir("/Volumes") {
            let mut sub_dirs: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            sub_dirs.sort();
            for p in sub_dirs {
                if std::fs::canonicalize(&p).ok().as_deref() == Some(Path::new("/")) {
                    continue;
                }
                if seen.insert(p.clone()) {
                    let s = p.to_string_lossy().to_string();
                    let label = format_unix_volume_label(&s, &p);
                    out.push((label, p));
                }
            }
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let _ = (home, &mut seen);

    out
}

#[cfg(target_os = "windows")]
mod win_paths {
    use std::ffi::{c_void, OsString};
    use std::os::windows::ffi::OsStringExt;
    use std::path::{Path, PathBuf};
    use std::sync::OnceLock;

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct WinGuid {
        pub data1: u32,
        pub data2: u16,
        pub data3: u16,
        pub data4: [u8; 8],
    }

    const FOLDERID_DESKTOP: WinGuid = WinGuid {
        data1: 0xB4BFCC3A,
        data2: 0xDB2C,
        data3: 0x424C,
        data4: [0xB0, 0x29, 0x7F, 0xE9, 0x9A, 0x87, 0xC6, 0x41],
    };
    const FOLDERID_DOCUMENTS: WinGuid = WinGuid {
        data1: 0xFDD39AD0,
        data2: 0x238F,
        data3: 0x46AF,
        data4: [0xAD, 0xB4, 0x6C, 0x85, 0x48, 0x03, 0x69, 0xC7],
    };
    const FOLDERID_DOWNLOADS: WinGuid = WinGuid {
        data1: 0x374DE290,
        data2: 0x123F,
        data3: 0x4565,
        data4: [0x91, 0x64, 0x39, 0xC4, 0x92, 0x5E, 0x46, 0x7B],
    };
    const FOLDERID_PICTURES: WinGuid = WinGuid {
        data1: 0x33E28130,
        data2: 0x4E1E,
        data3: 0x4676,
        data4: [0x83, 0x5A, 0x98, 0x39, 0x5C, 0x3B, 0xC3, 0xBB],
    };
    const FOLDERID_VIDEOS: WinGuid = WinGuid {
        data1: 0x18989B1D,
        data2: 0x99B5,
        data3: 0x455B,
        data4: [0x84, 0x1C, 0xAB, 0x7C, 0x74, 0xE4, 0xDD, 0xFC],
    };
    const FOLDERID_MUSIC: WinGuid = WinGuid {
        data1: 0x4BD8D571,
        data2: 0x6D19,
        data3: 0x48D3,
        data4: [0xBE, 0x97, 0x42, 0x22, 0x20, 0x08, 0x0E, 0x43],
    };

    struct ShellApi {
        _shell32: libloading::Library,
        _ole32: libloading::Library,
        sh_get_known_folder_path:
            unsafe extern "system" fn(*const WinGuid, u32, *mut c_void, *mut *mut u16) -> i32,
        co_task_mem_free: unsafe extern "system" fn(*mut c_void),
    }

    unsafe impl Send for ShellApi {}
    unsafe impl Sync for ShellApi {}

    static SHELL_API: OnceLock<Option<ShellApi>> = OnceLock::new();

    fn get_shell_api() -> Option<&'static ShellApi> {
        SHELL_API
            .get_or_init(|| unsafe {
                let shell32 = libloading::Library::new("shell32.dll").ok()?;
                let ole32 = libloading::Library::new("ole32.dll").ok()?;
                let sh_fn = *shell32
                    .get::<unsafe extern "system" fn(
                        *const WinGuid,
                        u32,
                        *mut c_void,
                        *mut *mut u16,
                    ) -> i32>(b"SHGetKnownFolderPath\0")
                    .ok()?;
                let free_fn = *ole32
                    .get::<unsafe extern "system" fn(*mut c_void)>(b"CoTaskMemFree\0")
                    .ok()?;
                Some(ShellApi {
                    _shell32: shell32,
                    _ole32: ole32,
                    sh_get_known_folder_path: sh_fn,
                    co_task_mem_free: free_fn,
                })
            })
            .as_ref()
    }

    pub fn known_folder_for_xdg(xdg_key: &str) -> Option<PathBuf> {
        let guid = match xdg_key {
            "XDG_DESKTOP_DIR" => &FOLDERID_DESKTOP,
            "XDG_DOCUMENTS_DIR" => &FOLDERID_DOCUMENTS,
            "XDG_DOWNLOAD_DIR" => &FOLDERID_DOWNLOADS,
            "XDG_PICTURES_DIR" => &FOLDERID_PICTURES,
            "XDG_VIDEOS_DIR" => &FOLDERID_VIDEOS,
            "XDG_MUSIC_DIR" => &FOLDERID_MUSIC,
            _ => return None,
        };
        let api = get_shell_api()?;
        unsafe {
            let mut ptr: *mut u16 = std::ptr::null_mut();
            let hr = (api.sh_get_known_folder_path)(
                guid as *const WinGuid,
                0,
                std::ptr::null_mut(),
                &mut ptr,
            );
            if !ptr.is_null() {
                let res = if hr == 0 {
                    let mut len = 0usize;
                    while *ptr.add(len) != 0 {
                        len += 1;
                    }
                    let slice = std::slice::from_raw_parts(ptr, len);
                    let p = PathBuf::from(OsString::from_wide(slice));
                    if !p.as_os_str().is_empty() {
                        Some(p)
                    } else {
                        None
                    }
                } else {
                    None
                };
                (api.co_task_mem_free)(ptr as *mut c_void);
                return res;
            }
        }
        None
    }

    struct K32DrivesHolder(
        #[allow(dead_code)] libloading::Library,
        unsafe extern "system" fn() -> u32,
    );
    unsafe impl Send for K32DrivesHolder {}
    unsafe impl Sync for K32DrivesHolder {}

    static K32_DRIVES: OnceLock<Option<K32DrivesHolder>> = OnceLock::new();

    pub fn list_logical_drives() -> Vec<PathBuf> {
        let holder = K32_DRIVES.get_or_init(|| unsafe {
            let k32 = libloading::Library::new("kernel32.dll").ok()?;
            let func = *k32
                .get::<unsafe extern "system" fn() -> u32>(b"GetLogicalDrives\0")
                .ok()?;
            Some(K32DrivesHolder(k32, func))
        });

        let mask = holder.as_ref().map(|h| unsafe { (h.1)() }).unwrap_or(0);
        let mut out = Vec::new();
        for i in 0..26u8 {
            if mask != 0 && ((mask >> i) & 1) == 0 {
                continue;
            }
            let drive_letter = format!("{}:\\", (b'A' + i) as char);
            let p = PathBuf::from(&drive_letter);
            if Path::new(&drive_letter).exists() {
                out.push(p);
            }
        }
        out
    }
}

pub fn resolve_user_folder_with_map(
    home: &Path,
    xdg_key: &str,
    default_name: &str,
    xdg_map: &HashMap<String, PathBuf>,
) -> (PathBuf, bool) {
    let std_path = home.join(default_name);

    #[cfg(target_os = "windows")]
    {
        let _ = xdg_map;
        if let Some(known) = win_paths::known_folder_for_xdg(xdg_key) {
            if known.is_dir() {
                return (known, true);
            }
        }
        if std_path.is_dir() {
            return (std_path, true);
        }
        let onedrive_path = home.join("OneDrive").join(default_name);
        if onedrive_path.is_dir() {
            return (onedrive_path, true);
        }
        (std_path, false)
    }

    #[cfg(not(target_os = "windows"))]
    {
        if let Some(env_val) = std::env::var_os(xdg_key) {
            let s = env_val.to_string_lossy();
            if let Some(p) = expand_xdg_dir_value(&s, home) {
                if p.is_dir() {
                    return (p, true);
                }
            }
        }
        if let Some(xdg_path) = xdg_map.get(xdg_key) {
            if xdg_path.is_dir() {
                return (xdg_path.clone(), true);
            }
        }
        if std_path.is_dir() {
            return (std_path, true);
        }
        if let Some(xdg_path) = xdg_map.get(xdg_key) {
            return (xdg_path.clone(), false);
        }
        (std_path, false)
    }
}

#[allow(dead_code)]
fn resolve_user_folder(home: &Path, xdg_key: &str, default_name: &str) -> PathBuf {
    let xdg_map = read_linux_xdg_user_dirs(home);
    resolve_user_folder_with_map(home, xdg_key, default_name, &xdg_map).0
}

pub fn format_size(size: u64) -> String {
    let mut s = size as f64;
    for u in &["B", "KB", "MB", "GB"] {
        if s < 1024.0 {
            return format!("{:.1} {}", s, u);
        }
        s /= 1024.0;
    }
    format!("{:.1} TB", s)
}

pub fn format_date(timestamp: u64) -> String {
    let secs = timestamp as i64;
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| "".to_string())
}

pub fn fit_text_to_width(text: &str, max_w: f32, font_size: f32) -> String {
    if max_w <= 6.0 || text.is_empty() {
        return String::new();
    }
    let q_fs = crate::render::quantize_atlas_font_size(font_size);
    let (full_w, _) = crate::render::measure_text(text, q_fs);
    if full_w <= max_w {
        return text.to_string();
    }

    let (dot_w, _) = crate::render::measure_text("...", q_fs);
    if max_w <= dot_w {
        return "...".to_string();
    }

    let avail_for_chars = max_w - dot_w;
    let chars: Vec<char> = text.chars().collect();
    let mut low = 0usize;
    let mut high = chars.len();
    let mut best_len = 0usize;

    while low <= high {
        let mid = (low + high) / 2;
        let prefix: String = chars[..mid].iter().collect();
        let (pw, _) = crate::render::measure_text(&prefix, q_fs);
        if pw <= avail_for_chars {
            best_len = mid;
            low = mid + 1;
        } else if mid == 0 {
            break;
        } else {
            high = mid - 1;
        }
    }

    if best_len == 0 {
        "...".to_string()
    } else {
        let prefix: String = chars[..best_len].iter().collect();
        format!("{}...", prefix)
    }
}