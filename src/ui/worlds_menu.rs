use glam::{Mat4, Vec4};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::Path;
use winit::keyboard::KeyCode;

use crate::i18n::{tr, Language};
use crate::io::ProjectFile;
use crate::render::{flush_text_batch, measure_text, BatchRenderer, SpriteRenderer, TextLabel};
use crate::ui::net_widgets::TextInputBox;
use crate::ui::widgets::Button;

pub const RECENT_WORLDS_PATH: &str = "settings/recent_worlds.json";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecentWorldEntry {
    pub path: String,
    pub last_opened: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RecentWorldsStore {
    pub worlds: Vec<RecentWorldEntry>,
    #[serde(default)]
    pub seeded_default_worlds: Vec<String>,
}

mod embedded_default_world {
    include!(concat!(env!("OUT_DIR"), "/embedded_default_world.rs"));
}

pub fn embedded_default_world_name() -> &'static str {
    embedded_default_world::EMBEDDED_DEFAULT_WORLD_NAME
}

pub fn embedded_default_world_bytes() -> &'static [u8] {
    embedded_default_world::EMBEDDED_DEFAULT_WORLD_BYTES
}

pub fn seed_default_worlds(settings_path: &str, worlds_dir: &Path) -> bool {
    seed_default_world_from_bytes(
        settings_path,
        worlds_dir,
        embedded_default_world_name(),
        embedded_default_world_bytes(),
    )
}

pub fn seed_default_world_from_bytes(
    settings_path: &str,
    worlds_dir: &Path,
    world_filename: &str,
    bytes: &[u8],
) -> bool {
    if bytes.is_empty() || world_filename.trim().is_empty() {
        return false;
    }

    let mut store = RecentWorldsStore::load_from_file(settings_path);
    if store
        .seeded_default_worlds
        .iter()
        .any(|s| s.eq_ignore_ascii_case(world_filename))
    {
        return false;
    }

    if std::fs::create_dir_all(worlds_dir).is_err() {
        return false;
    }

    let target_path = worlds_dir.join(world_filename);
    if !target_path.exists() {
        let tmp_path = worlds_dir.join(format!(
            ".{}.{}.{}.tmp",
            world_filename,
            std::process::id(),
            crate::net::crypto::generate_random_u64()
        ));
        if std::fs::write(&tmp_path, bytes).is_err() {
            let _ = std::fs::remove_file(&tmp_path);
            return false;
        }
        if std::fs::rename(&tmp_path, &target_path).is_err() {
            let _ = std::fs::remove_file(&tmp_path);
            return false;
        }
    }

    let abs_str = target_path
        .canonicalize()
        .unwrap_or_else(|_| target_path.clone())
        .to_string_lossy()
        .to_string();
    let norm_abs = abs_str.replace('\\', "/").to_lowercase();
    if !store
        .worlds
        .iter()
        .any(|w| w.path.replace('\\', "/").to_lowercase() == norm_abs)
    {
        store.touch(&abs_str);
    }
    store.seeded_default_worlds.push(world_filename.to_string());

    if store.save_to_file(settings_path).is_err() {
        return false;
    }
    true
}

impl RecentWorldsStore {
    pub fn load_from_file(path: &str) -> Self {
        let read_store = |p: &str| -> Option<Self> {
            let txt = std::fs::read_to_string(p).ok()?;
            let mut store: Self = serde_json::from_str(&txt).ok()?;
            store.worlds.retain(|w| !w.path.trim().is_empty());
            Some(store)
        };

        if let Some(store) = read_store(path) {
            return store;
        }
        if let Some(file_name) = Path::new(path).file_name() {
            if Path::new(path) != Path::new(file_name) {
                if let Some(file_str) = file_name.to_str() {
                    if let Some(store) = read_store(file_str) {
                        return store;
                    }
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
        std::fs::write(path, json).map_err(|e| e.to_string())
    }

    pub fn touch(&mut self, world_path: &str) {
        let clean = world_path.trim().to_string();
        if clean.is_empty() {
            return;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let norm_new = clean.replace('\\', "/").to_lowercase();
        self.worlds
            .retain(|w| w.path.replace('\\', "/").to_lowercase() != norm_new);
        self.worlds.insert(
            0,
            RecentWorldEntry {
                path: clean,
                last_opened: now,
            },
        );
        self.worlds.truncate(40);
    }

    pub fn remove(&mut self, world_path: &str) {
        let norm = world_path.replace('\\', "/").to_lowercase();
        self.worlds
            .retain(|w| w.path.replace('\\', "/").to_lowercase() != norm);
    }

    pub fn rename(&mut self, old_path: &str, new_path: &str) {
        let norm_old = old_path.replace('\\', "/").to_lowercase();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        for w in &mut self.worlds {
            if w.path.replace('\\', "/").to_lowercase() == norm_old {
                w.path = new_path.to_string();
                w.last_opened = now;
            }
        }
    }
}

#[derive(Debug, Clone)]
pub enum WorldsMenuAction {
    None,
    CreateNew { name: String },
    OpenExplorer,
    PlayWorld { path: String },
    ClearPreview { path: String },
    RenameWorld { old_path: String, new_name: String },
    RemoveRecent { path: String },
    DeleteWorldFile { path: String },
    Back,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum WorldsModalMode {
    None,
    Rename { old_path: String },
    ConfirmDelete { path: String, display_name: String },
}

use std::time::Instant;

pub struct WorldsMenu {
    pub language: Language,
    pub font_size: f32,
    pub scale: f32,
    pub store: RecentWorldsStore,
    pub scroll_offset: usize,
    pub selected_index: Option<usize>,
    pub last_click_time: Instant,
    pub last_click_index: Option<usize>,
    pub error_text: String,

    pub lbl_title: TextLabel,
    pub lbl_empty: TextLabel,
    pub lbl_no_prev: TextLabel,
    pub lbl_error: TextLabel,
    pub input_new_name: TextInputBox,
    pub btn_create: Button,
    pub btn_browse: Button,
    pub btn_back: Button,

    modal: WorldsModalMode,
    pub modal_title: TextLabel,
    pub modal_msg: TextLabel,
    pub input_rename: TextInputBox,
    pub btn_modal_ok: Button,
    pub btn_modal_cancel: Button,

    preview_cache: HashMap<String, Option<(u32, u32, u32)>>,
    card_labels: Vec<(TextLabel, TextLabel)>,
    pub list_rect: (f32, f32, f32, f32),
    pub card_h: f32,
    pub card_gap: f32,

    btn_txt_play: TextLabel,
    btn_txt_clr_prev: TextLabel,
    btn_txt_rename: TextLabel,
    btn_txt_hide: TextLabel,
    btn_txt_del: TextLabel,
}

impl WorldsMenu {
    pub fn new(win_w: f32, win_h: f32, font_size: f32) -> Self {
        let fs = font_size * 0.78;
        let btn_fs = font_size * 0.66;
        let store = RecentWorldsStore::load_from_file(RECENT_WORLDS_PATH);
        let mut m = Self {
            language: Language::Ru,
            font_size,
            scale: 1.0,
            store,
            scroll_offset: 0,
            selected_index: None,
            last_click_time: Instant::now(),
            last_click_index: None,
            error_text: String::new(),
            lbl_title: TextLabel::new(font_size * 1.45, Vec4::ONE),
            lbl_empty: TextLabel::new(font_size * 0.80, Vec4::new(0.75, 0.78, 0.85, 1.0)),
            lbl_no_prev: TextLabel::new(font_size * 0.62, Vec4::new(0.65, 0.68, 0.75, 1.0)),
            lbl_error: TextLabel::new(font_size * 0.72, Vec4::new(1.0, 0.45, 0.40, 1.0)),
            input_new_name: TextInputBox::new("", font_size, false, 64),
            btn_create: Button::new(0.0, 0.0, 210.0, 42.0, "", fs),
            btn_browse: Button::new(0.0, 0.0, 210.0, 42.0, "", fs),
            btn_back: Button::new(0.0, 0.0, 200.0, 44.0, "", fs),
            modal: WorldsModalMode::None,
            modal_title: TextLabel::new(font_size * 1.05, Vec4::new(0.45, 0.90, 1.0, 1.0)),
            modal_msg: TextLabel::new(font_size * 0.76, Vec4::new(1.0, 0.80, 0.45, 1.0)),
            input_rename: TextInputBox::new("", font_size, false, 64),
            btn_modal_ok: Button::new(0.0, 0.0, 170.0, 40.0, "", fs),
            btn_modal_cancel: Button::new(0.0, 0.0, 170.0, 40.0, "", fs),
            preview_cache: HashMap::new(),
            card_labels: Vec::new(),
            list_rect: (100.0, 170.0, 800.0, 440.0),
            card_h: 112.0,
            card_gap: 12.0,
            btn_txt_play: TextLabel::new(btn_fs, Vec4::ONE),
            btn_txt_clr_prev: TextLabel::new(btn_fs, Vec4::ONE),
            btn_txt_rename: TextLabel::new(btn_fs, Vec4::ONE),
            btn_txt_hide: TextLabel::new(btn_fs, Vec4::ONE),
            btn_txt_del: TextLabel::new(btn_fs, Vec4::ONE),
        };
        m.set_language(Language::Ru);
        m.update_layout(win_w, win_h);
        m
    }

    pub fn set_language(&mut self, lang: Language) {
        self.language = lang;
        self.lbl_title.set_text(tr(lang, "WORLDS_TITLE"));
        self.lbl_empty.set_text(tr(lang, "WORLDS_EMPTY"));
        self.lbl_no_prev.set_text(tr(lang, "WORLDS_NO_PREVIEW"));
        self.input_new_name.set_caption(tr(lang, "WORLDS_NEW_NAME"));
        self.btn_create.label.set_text(tr(lang, "WORLDS_CREATE"));
        self.btn_browse.label.set_text(tr(lang, "WORLDS_BROWSE"));
        self.btn_back.label.set_text(tr(lang, "WORLDS_BACK"));
        self.btn_txt_play.set_text(tr(lang, "WORLDS_PLAY"));
        self.btn_txt_clr_prev.set_text(tr(lang, "WORLDS_CLR_PREV"));
        self.btn_txt_rename.set_text(tr(lang, "WORLDS_RENAME"));
        self.btn_txt_hide.set_text(tr(lang, "WORLDS_HIDE"));
        self.btn_txt_del.set_text(tr(lang, "WORLDS_DEL_FILE"));
        self.btn_modal_cancel.label.set_text(tr(lang, "CANCEL"));
    }

    pub fn open(&mut self, win_w: f32, win_h: f32) {
        self.store = RecentWorldsStore::load_from_file(RECENT_WORLDS_PATH);
        self.store.worlds.retain(|w| Path::new(&w.path).is_file());
        let _ = self.store.save_to_file(RECENT_WORLDS_PATH);
        self.scroll_offset = 0;
        self.selected_index = if self.store.worlds.is_empty() { None } else { Some(0) };
        self.last_click_index = None;
        self.modal = WorldsModalMode::None;
        self.error_text.clear();
        self.lbl_error.set_text("");
        self.input_new_name.set_text("");
        self.input_new_name.focused = false;
        self.input_rename.focused = false;
        self.invalidate_all_previews();
        self.rebuild_card_labels();
        self.update_layout(win_w, win_h);
    }

    pub fn invalidate_preview(&mut self, path: &str) {
        if let Some(Some((tid, _, _))) = self.preview_cache.remove(path) {
            if tid != 0 && gl::DeleteTextures::is_loaded() {
                unsafe {
                    gl::DeleteTextures(1, &tid);
                }
            }
        }
    }

    pub fn invalidate_all_previews(&mut self) {
        if gl::DeleteTextures::is_loaded() {
            let ids: Vec<u32> = self
                .preview_cache
                .values()
                .filter_map(|opt| opt.map(|(id, _, _)| id))
                .filter(|&id| id != 0)
                .collect();
            if !ids.is_empty() {
                unsafe {
                    gl::DeleteTextures(ids.len() as i32, ids.as_ptr());
                }
            }
        }
        self.preview_cache.clear();
    }

    pub fn rebuild_card_labels(&mut self) {
        self.card_labels.clear();
        let fs_name = self.font_size * 0.88;
        let fs_meta = self.font_size * 0.64;
        for w in &self.store.worlds {
            let p = Path::new(&w.path);
            let stem = p
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(&w.path);
            let mut l_name = TextLabel::new(fs_name, Vec4::ONE);
            l_name.set_text(stem);

            let meta_sz = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
            let size_s = crate::ui::file_dialog::format_size(meta_sz);
            let date_s = crate::ui::file_dialog::format_date(w.last_opened);
            let meta_line = format!("{}  |  {}  |  {}", size_s, date_s, w.path);
            let mut l_meta = TextLabel::new(fs_meta, Vec4::new(0.70, 0.74, 0.80, 1.0));
            l_meta.set_text(&meta_line);
            self.card_labels.push((l_name, l_meta));
        }
    }

    fn ensure_preview_texture(&mut self, path: &str) -> Option<(u32, u32, u32)> {
        if let Some(cached) = self.preview_cache.get(path) {
            return *cached;
        }
        if !gl::GenTextures::is_loaded() {
            self.preview_cache.insert(path.to_string(), None);
            return None;
        }
        let loaded = ProjectFile::extract_preview_jpg(path).and_then(|bytes| {
            let img = image::load_from_memory(&bytes).ok()?;
            let rgba = img.to_rgba8();
            let (w, h) = rgba.dimensions();
            let mut tid = 0u32;
            unsafe {
                gl::GenTextures(1, &mut tid);
                gl::BindTexture(gl::TEXTURE_2D, tid);
                gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MIN_FILTER, gl::LINEAR as i32);
                gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_MAG_FILTER, gl::LINEAR as i32);
                gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_S, gl::CLAMP_TO_EDGE as i32);
                gl::TexParameteri(gl::TEXTURE_2D, gl::TEXTURE_WRAP_T, gl::CLAMP_TO_EDGE as i32);
                gl::TexImage2D(
                    gl::TEXTURE_2D,
                    0,
                    gl::RGBA as i32,
                    w as i32,
                    h as i32,
                    0,
                    gl::RGBA,
                    gl::UNSIGNED_BYTE,
                    rgba.as_raw().as_ptr() as *const c_void,
                );
                gl::BindTexture(gl::TEXTURE_2D, 0);
            }
            Some((tid, w, h))
        });
        self.preview_cache.insert(path.to_string(), loaded);
        loaded
    }

    pub fn has_text_focus(&self) -> bool {
        self.input_new_name.focused || self.input_rename.focused
    }

    pub fn update_layout(&mut self, win_w: f32, win_h: f32) {
        self.scale = (win_h / 860.0).min(win_w / 1180.0).clamp(0.58, 1.45);
        let sc = self.scale;
        let panel_w = (980.0 * sc).min(win_w - 40.0).max(520.0);
        let x0 = (win_w - panel_w) * 0.5;

        self.lbl_title.set_font_size((36.0 * sc).clamp(18.0, 54.0));
        let top_y = (26.0 * sc).max(14.0);
        let title_h = (self.lbl_title.height as f32).max(32.0 * sc);

        let bar_y = top_y + title_h + 28.0 * sc;
        let bar_h = 40.0 * sc;
        let browse_w = 210.0 * sc;
        let create_w = 220.0 * sc;
        let gap = 12.0 * sc;
        let inp_w = (panel_w - browse_w - create_w - gap * 2.0).max(160.0);

        self.input_new_name.rect = (x0, bar_y, inp_w, bar_h);
        self.btn_create.x = x0 + inp_w + gap;
        self.btn_create.y = bar_y;
        self.btn_create.w = create_w;
        self.btn_create.h = bar_h;
        self.btn_create.set_font_size((18.0 * sc).clamp(11.0, 26.0));

        self.btn_browse.x = self.btn_create.x + create_w + gap;
        self.btn_browse.y = bar_y;
        self.btn_browse.w = browse_w;
        self.btn_browse.h = bar_h;
        self.btn_browse.set_font_size((18.0 * sc).clamp(11.0, 26.0));

        let bot_h = 44.0 * sc;
        let bot_y = win_h - bot_h - 22.0 * sc;
        self.btn_back.w = 220.0 * sc;
        self.btn_back.h = bot_h;
        self.btn_back.x = (win_w - self.btn_back.w) * 0.5;
        self.btn_back.y = bot_y;
        self.btn_back.set_font_size((19.0 * sc).clamp(12.0, 28.0));

        let list_y = bar_y + bar_h + 16.0 * sc;
        let list_h = (bot_y - list_y - 26.0 * sc).max(160.0);
        self.list_rect = (x0, list_y, panel_w, list_h);
        self.card_h = (114.0 * sc).clamp(76.0, 155.0);
        self.card_gap = 10.0 * sc;

        // Modal layout
        let mw = (500.0 * sc).min(win_w - 40.0);
        let mh = 220.0 * sc;
        let mx = (win_w - mw) * 0.5;
        let my = (win_h - mh) * 0.5;
        self.input_rename.rect = (mx + 22.0 * sc, my + 86.0 * sc, mw - 44.0 * sc, 40.0 * sc);
        let bw = (mw - 56.0 * sc) * 0.5;
        self.btn_modal_ok.x = mx + 22.0 * sc;
        self.btn_modal_ok.y = my + mh - 58.0 * sc;
        self.btn_modal_ok.w = bw;
        self.btn_modal_ok.h = 40.0 * sc;
        self.btn_modal_ok.set_font_size((18.0 * sc).clamp(11.0, 26.0));

        self.btn_modal_cancel.x = mx + 34.0 * sc + bw;
        self.btn_modal_cancel.y = my + mh - 58.0 * sc;
        self.btn_modal_cancel.w = bw;
        self.btn_modal_cancel.h = 40.0 * sc;
        self.btn_modal_cancel.set_font_size((18.0 * sc).clamp(11.0, 26.0));
    }

    fn visible_card_count(&self) -> usize {
        let step = self.card_h + self.card_gap;
        ((self.list_rect.3 / step).floor() as usize).max(1)
    }

    fn card_button_rects(&self, card_x: f32, card_y: f32, card_w: f32, card_h: f32) -> [(f32, f32, f32, f32); 5] {
        let sc = self.scale;
        let pad = 10.0 * sc;
        let btn_h = (28.0 * sc).clamp(20.0, 38.0);
        let gap = 6.0 * sc;
        let play_w = (94.0 * sc).clamp(62.0, 128.0);
        let act_w = (108.0 * sc).clamp(68.0, 146.0);
        let right_edge = card_x + card_w - pad;

        let r_play = (right_edge - play_w - act_w - gap, card_y + pad, play_w, btn_h);
        let r_clr = (right_edge - act_w, card_y + pad, act_w, btn_h);

        let row2_y = card_y + card_h - pad - btn_h;
        let sm_w = (92.0 * sc).clamp(60.0, 125.0);
        let r_del = (right_edge - sm_w, row2_y, sm_w, btn_h);
        let r_hide = (r_del.0 - gap - sm_w, row2_y, sm_w, btn_h);
        let r_ren = (r_hide.0 - gap - sm_w, row2_y, sm_w, btn_h);
        [r_play, r_clr, r_ren, r_hide, r_del]
    }

    pub fn handle_scroll(&mut self, y_delta: f32) {
        if self.modal != WorldsModalMode::None {
            return;
        }
        let vis = self.visible_card_count();
        let max_scroll = self.store.worlds.len().saturating_sub(vis);
        if y_delta > 0.0 {
            self.scroll_offset = self.scroll_offset.saturating_sub(1);
        } else if y_delta < 0.0 {
            self.scroll_offset = (self.scroll_offset + 1).min(max_scroll);
        }
    }

    pub fn handle_char(&mut self, ch: char) -> bool {
        if self.modal != WorldsModalMode::None {
            if matches!(self.modal, WorldsModalMode::Rename { .. }) {
                return self.input_rename.handle_char(ch);
            }
            return false;
        }
        self.input_new_name.handle_char(ch)
    }

    pub fn handle_backspace(&mut self) -> bool {
        if self.modal != WorldsModalMode::None {
            if matches!(self.modal, WorldsModalMode::Rename { .. }) {
                return self.input_rename.handle_backspace();
            }
            return false;
        }
        self.input_new_name.handle_backspace()
    }

    pub fn handle_key(&mut self, key: KeyCode, is_ctrl: bool) -> WorldsMenuAction {
        if let WorldsModalMode::Rename { ref old_path } = self.modal.clone() {
            if key == KeyCode::Escape {
                self.modal = WorldsModalMode::None;
                self.input_rename.focused = false;
                return WorldsMenuAction::None;
            }
            if key == KeyCode::Enter {
                let new_name = self.input_rename.text.trim().to_string();
                if !new_name.is_empty() {
                    self.modal = WorldsModalMode::None;
                    self.input_rename.focused = false;
                    return WorldsMenuAction::RenameWorld {
                        old_path: old_path.clone(),
                        new_name,
                    };
                }
                return WorldsMenuAction::None;
            }
            self.input_rename.handle_key(key, is_ctrl);
            return WorldsMenuAction::None;
        }
        if let WorldsModalMode::ConfirmDelete { ref path, .. } = self.modal.clone() {
            if key == KeyCode::Escape {
                self.modal = WorldsModalMode::None;
                return WorldsMenuAction::None;
            }
            if key == KeyCode::Enter {
                let p = path.clone();
                self.modal = WorldsModalMode::None;
                return WorldsMenuAction::DeleteWorldFile { path: p };
            }
            return WorldsMenuAction::None;
        }

        if key == KeyCode::Escape {
            return WorldsMenuAction::Back;
        }

        if key == KeyCode::Enter || key == KeyCode::NumpadEnter {
            if self.input_new_name.focused {
                let name = self.input_new_name.text.trim().to_string();
                self.input_new_name.focused = false;
                return WorldsMenuAction::CreateNew { name };
            }
            if let Some(idx) = self.selected_index {
                if idx < self.store.worlds.len() {
                    return WorldsMenuAction::PlayWorld {
                        path: self.store.worlds[idx].path.clone(),
                    };
                }
            }
            return WorldsMenuAction::None;
        }

        if (key == KeyCode::ArrowDown || key == KeyCode::ArrowUp) && !self.input_new_name.focused {
            if !self.store.worlds.is_empty() {
                let cur = self.selected_index.unwrap_or(0);
                let next = if key == KeyCode::ArrowDown {
                    (cur + 1).min(self.store.worlds.len() - 1)
                } else {
                    cur.saturating_sub(1)
                };
                self.selected_index = Some(next);
                let vis = self.visible_card_count();
                if next >= self.scroll_offset + vis {
                    self.scroll_offset = next + 1 - vis;
                } else if next < self.scroll_offset {
                    self.scroll_offset = next;
                }
            }
            return WorldsMenuAction::None;
        }

        self.input_new_name.handle_key(key, is_ctrl);
        WorldsMenuAction::None
    }

    pub fn handle_mouse_motion(&mut self, mx: f32, my: f32) {
        if self.modal != WorldsModalMode::None {
            self.btn_modal_ok.check_hover(mx, my);
            self.btn_modal_cancel.check_hover(mx, my);
            return;
        }
        self.btn_create.check_hover(mx, my);
        self.btn_browse.check_hover(mx, my);
        self.btn_back.check_hover(mx, my);
    }

    pub fn handle_mouse_up(&mut self) {
        self.btn_create.handle_mouse_up();
        self.btn_browse.handle_mouse_up();
        self.btn_back.handle_mouse_up();
        self.btn_modal_ok.handle_mouse_up();
        self.btn_modal_cancel.handle_mouse_up();
    }

    pub fn handle_mouse_down(&mut self, mx: f32, my: f32) -> WorldsMenuAction {
        if let WorldsModalMode::Rename { ref old_path } = self.modal.clone() {
            if self.input_rename.handle_mouse_down(mx, my) {
                return WorldsMenuAction::None;
            }
            if self.btn_modal_ok.handle_mouse_down(mx, my) {
                let new_name = self.input_rename.text.trim().to_string();
                if !new_name.is_empty() {
                    self.modal = WorldsModalMode::None;
                    self.input_rename.focused = false;
                    return WorldsMenuAction::RenameWorld {
                        old_path: old_path.clone(),
                        new_name,
                    };
                }
                return WorldsMenuAction::None;
            }
            if self.btn_modal_cancel.handle_mouse_down(mx, my) {
                self.modal = WorldsModalMode::None;
                self.input_rename.focused = false;
                return WorldsMenuAction::None;
            }
            return WorldsMenuAction::None;
        }

        if let WorldsModalMode::ConfirmDelete { ref path, .. } = self.modal.clone() {
            if self.btn_modal_ok.handle_mouse_down(mx, my) {
                let p = path.clone();
                self.modal = WorldsModalMode::None;
                return WorldsMenuAction::DeleteWorldFile { path: p };
            }
            if self.btn_modal_cancel.handle_mouse_down(mx, my) {
                self.modal = WorldsModalMode::None;
                return WorldsMenuAction::None;
            }
            return WorldsMenuAction::None;
        }

        if self.input_new_name.handle_mouse_down(mx, my) {
            return WorldsMenuAction::None;
        }
        if self.btn_create.handle_mouse_down(mx, my) {
            let name = self.input_new_name.text.trim().to_string();
            return WorldsMenuAction::CreateNew { name };
        }
        if self.btn_browse.handle_mouse_down(mx, my) {
            return WorldsMenuAction::OpenExplorer;
        }
        if self.btn_back.handle_mouse_down(mx, my) {
            return WorldsMenuAction::Back;
        }

        let (lx, ly, lw, lh) = self.list_rect;
        if mx >= lx && mx <= lx + lw && my >= ly && my <= ly + lh {
            let vis = self.visible_card_count();
            let step = self.card_h + self.card_gap;
            for i in 0..vis {
                let idx = self.scroll_offset + i;
                if idx >= self.store.worlds.len() {
                    break;
                }
                let cy = ly + i as f32 * step;
                if my < cy || my > cy + self.card_h {
                    continue;
                }
                let w_path = self.store.worlds[idx].path.clone();
                let rects = self.card_button_rects(lx, cy, lw, self.card_h);
                let hit = |r: (f32, f32, f32, f32)| -> bool {
                    mx >= r.0 && mx <= r.0 + r.2 && my >= r.1 && my <= r.1 + r.3
                };
                if hit(rects[0]) {
                    return WorldsMenuAction::PlayWorld { path: w_path };
                }
                if hit(rects[1]) {
                    return WorldsMenuAction::ClearPreview { path: w_path };
                }
                if hit(rects[2]) {
                    let stem = Path::new(&w_path)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_string();
                    self.modal = WorldsModalMode::Rename { old_path: w_path };
                    self.modal_title.set_text(tr(self.language, "WORLDS_RENAME_TITLE"));
                    self.btn_modal_ok.label.set_text(tr(self.language, "WORLDS_APPLY"));
                    self.input_rename.set_caption(tr(self.language, "WORLDS_NEW_NAME"));
                    self.input_rename.set_text(&stem);
                    self.input_rename.focused = true;
                    return WorldsMenuAction::None;
                }
                if hit(rects[3]) {
                    return WorldsMenuAction::RemoveRecent { path: w_path };
                }
                if hit(rects[4]) {
                    let stem = Path::new(&w_path)
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&w_path)
                        .to_string();
                    self.modal = WorldsModalMode::ConfirmDelete {
                        path: w_path,
                        display_name: stem.clone(),
                    };
                    self.modal_title.set_text(tr(self.language, "WORLDS_DELETE_TITLE"));
                    self.modal_msg
                        .set_text(&tr(self.language, "WORLDS_DELETE_MSG").replace("{name}", &stem));
                    self.btn_modal_ok.label.set_text(tr(self.language, "WORLDS_CONFIRM_DEL"));
                    return WorldsMenuAction::None;
                }
                // Клик по самой карточке (вне функциональных кнопок):
                // выделяет карточку, а при двойном клике (< 400 мс) запускает мир
                let now = Instant::now();
                let is_double_click = self.last_click_index == Some(idx)
                    && now.duration_since(self.last_click_time).as_millis() < 400;
                self.last_click_time = now;
                self.last_click_index = Some(idx);
                self.selected_index = Some(idx);

                if is_double_click {
                    return WorldsMenuAction::PlayWorld { path: w_path };
                }
            }
        }
        WorldsMenuAction::None
    }

    pub fn draw(
        &mut self,
        solid: &mut BatchRenderer,
        sprite: &mut SpriteRenderer,
        win_w: f32,
        win_h: f32,
        proj: Mat4,
        mouse_pos: (f32, f32),
        is_lmb_down: bool,
    ) {
        let sc = self.scale;
        let (mx, my) = mouse_pos;
        solid.add_quad_2d(0.0, 0.0, win_w, win_h, Vec4::new(0.06, 0.07, 0.10, 0.94));
        self.input_new_name.draw_box_bg(solid, mouse_pos);
        solid.flush(Mat4::IDENTITY, proj, 1.0);

        self.lbl_title.ensure_atlas_valid();
        if !self.lbl_title.glyphs.is_empty() {
            let tw = self.lbl_title.width as f32;
            self.lbl_title.draw(
                sprite,
                (win_w - tw) * 0.5,
                (26.0 * sc).max(14.0),
                tw,
                self.lbl_title.height as f32,
                proj,
                Vec4::ONE,
            );
        }

        self.input_new_name.draw_text_and_caret(solid, sprite, win_h, proj);
        self.btn_create.draw(solid, sprite, proj);
        self.btn_browse.draw(solid, sprite, proj);

        let (lx, ly, lw, lh) = self.list_rect;
        solid.add_quad_2d(lx, ly, lw, lh, Vec4::new(0.10, 0.12, 0.16, 0.92));
        solid.flush(Mat4::IDENTITY, proj, 1.0);

        let vis = self.visible_card_count();
        let step = self.card_h + self.card_gap;
        if self.store.worlds.is_empty() {
            self.lbl_empty.ensure_atlas_valid();
            if !self.lbl_empty.glyphs.is_empty() {
                let tw = self.lbl_empty.width as f32;
                let th = self.lbl_empty.height as f32;
                let ratio = ((lw - 40.0) / tw.max(1.0)).min(1.0);
                self.lbl_empty.draw(
                    sprite,
                    lx + (lw - tw * ratio) * 0.5,
                    ly + (lh - th * ratio) * 0.5,
                    tw * ratio,
                    th * ratio,
                    proj,
                    Vec4::ONE,
                );
            }
        } else {
            let mut previews_to_draw: Vec<(u32, f32, f32, f32, f32)> = Vec::new();
            let mut no_prev_boxes: Vec<(f32, f32, f32, f32)> = Vec::new();
            let mut card_btn_draws: Vec<(usize, [(f32, f32, f32, f32); 5])> = Vec::new();

            for i in 0..vis {
                let idx = self.scroll_offset + i;
                if idx >= self.store.worlds.len() {
                    break;
                }
                let cy = ly + i as f32 * step;
                if cy + self.card_h > ly + lh + 2.0 {
                    break;
                }
                let w_path = self.store.worlds[idx].path.clone();
                let card_hovered = mx >= lx && mx <= lx + lw && my >= cy && my <= cy + self.card_h;
                let is_selected = self.selected_index == Some(idx);
                let card_bg = if is_selected {
                    if card_hovered {
                        Vec4::new(0.22, 0.28, 0.38, 0.98)
                    } else {
                        Vec4::new(0.18, 0.24, 0.32, 0.98)
                    }
                } else if card_hovered {
                    Vec4::new(0.17, 0.20, 0.27, 0.98)
                } else {
                    Vec4::new(0.14, 0.16, 0.21, 0.96)
                };
                let border_col = if is_selected {
                    Vec4::new(0.35, 0.75, 1.0, 1.0)
                } else {
                    Vec4::new(0.28, 0.34, 0.44, 0.85)
                };
                solid.add_quad_2d(lx + 4.0, cy, lw - 8.0, self.card_h, border_col);
                solid.add_quad_2d(lx + 5.0, cy + 1.0, lw - 10.0, self.card_h - 2.0, card_bg);

                let pad = 8.0 * sc;
                let th_h = self.card_h - pad * 2.0;
                let th_w = th_h * 1.65;
                let th_x = lx + pad + 4.0;
                let th_y = cy + pad;
                solid.add_quad_2d(th_x, th_y, th_w, th_h, Vec4::new(0.08, 0.09, 0.12, 1.0));

                if let Some((tid, pw, ph)) = self.ensure_preview_texture(&w_path) {
                    let aspect = pw as f32 / ph.max(1) as f32;
                    let box_asp = th_w / th_h.max(1.0);
                    let (dw, dh) = if aspect > box_asp {
                        (th_w, th_w / aspect)
                    } else {
                        (th_h * aspect, th_h)
                    };
                    previews_to_draw.push((tid, th_x + (th_w - dw) * 0.5, th_y + (th_h - dh) * 0.5, dw, dh));
                } else {
                    no_prev_boxes.push((th_x, th_y, th_w, th_h));
                }

                let rects = self.card_button_rects(lx, cy, lw, self.card_h);
                let colors = [
                    Vec4::new(0.18, 0.48, 0.72, 0.95),
                    Vec4::new(0.26, 0.30, 0.38, 0.95),
                    Vec4::new(0.26, 0.34, 0.44, 0.95),
                    Vec4::new(0.32, 0.28, 0.24, 0.95),
                    Vec4::new(0.55, 0.20, 0.20, 0.95),
                ];
                for (bi, &r) in rects.iter().enumerate() {
                    let hov = mx >= r.0 && mx <= r.0 + r.2 && my >= r.1 && my <= r.1 + r.3;
                    let bg = if hov && is_lmb_down {
                        Vec4::new(0.10, 0.25, 0.42, 0.98)
                    } else if hov {
                        Vec4::new(
                            (colors[bi].x + 0.14).min(1.0),
                            (colors[bi].y + 0.14).min(1.0),
                            (colors[bi].z + 0.14).min(1.0),
                            1.0,
                        )
                    } else {
                        colors[bi]
                    };
                    let bdr = if hov {
                        Vec4::new(0.55, 0.85, 1.0, 1.0)
                    } else {
                        Vec4::new(0.42, 0.46, 0.54, 0.85)
                    };
                    solid.add_quad_2d(r.0, r.1, r.2, r.3, bdr);
                    solid.add_quad_2d(r.0 + 1.0, r.1 + 1.0, r.2 - 2.0, r.3 - 2.0, bg);
                }
                card_btn_draws.push((idx, rects));
            }
            solid.flush(Mat4::IDENTITY, proj, 1.0);

            for (tid, x, y, w, h) in previews_to_draw {
                sprite.draw_ui_sprite(tid, x, y, w, h, proj, Vec4::ONE);
            }

            self.lbl_no_prev.ensure_atlas_valid();
            self.btn_txt_play.ensure_atlas_valid();
            self.btn_txt_clr_prev.ensure_atlas_valid();
            self.btn_txt_rename.ensure_atlas_valid();
            self.btn_txt_hide.ensure_atlas_valid();
            self.btn_txt_del.ensure_atlas_valid();

            sprite.vertices.clear();
            for (bx, by, bw, bh) in no_prev_boxes {
                if !self.lbl_no_prev.glyphs.is_empty() {
                    let lw_t = self.lbl_no_prev.width as f32;
                    let lh_t = self.lbl_no_prev.height as f32;
                    let ratio = ((bw - 10.0) / lw_t.max(1.0)).min(1.0);
                    self.lbl_no_prev.queue_to_sprite_renderer(
                        sprite,
                        bx + (bw - lw_t * ratio) * 0.5,
                        by + (bh - lh_t * ratio) * 0.5,
                        lw_t * ratio,
                        lh_t * ratio,
                        Vec4::ONE,
                    );
                }
            }

            for (i, &(idx, rects)) in card_btn_draws.iter().enumerate() {
                let cy = ly + i as f32 * step;
                let pad = 8.0 * sc;
                let th_h = self.card_h - pad * 2.0;
                let th_w = th_h * 1.65;
                let text_x = lx + pad + th_w + 18.0 * sc;
                let text_max_w = (rects[0].0 - text_x - 14.0 * sc).max(80.0);

                if let Some((l_name, l_meta)) = self.card_labels.get_mut(idx) {
                    l_name.ensure_atlas_valid();
                    l_meta.ensure_atlas_valid();
                    if !l_name.glyphs.is_empty() {
                        let tw = l_name.width as f32;
                        let th = l_name.height as f32;
                        let ratio = (text_max_w / tw.max(1.0)).min(1.0);
                        l_name.queue_to_sprite_renderer(
                            sprite,
                            text_x,
                            cy + 18.0 * sc,
                            tw * ratio,
                            th * ratio,
                            Vec4::ONE,
                        );
                    }
                    if !l_meta.glyphs.is_empty() {
                        let tw = l_meta.width as f32;
                        let th = l_meta.height as f32;
                        let ratio = (text_max_w / tw.max(1.0)).min(1.0);
                        l_meta.queue_to_sprite_renderer(
                            sprite,
                            text_x,
                            cy + 56.0 * sc,
                            tw * ratio,
                            th * ratio,
                            Vec4::ONE,
                        );
                    }
                }

                let lbls = [
                    &self.btn_txt_play,
                    &self.btn_txt_clr_prev,
                    &self.btn_txt_rename,
                    &self.btn_txt_hide,
                    &self.btn_txt_del,
                ];
                for (bi, lbl) in lbls.iter().enumerate() {
                    if !lbl.glyphs.is_empty() {
                        let r = rects[bi];
                        let tw = lbl.width as f32;
                        let th = lbl.height as f32;
                        let ratio = ((r.2 - 8.0) / tw.max(1.0)).min((r.3 - 4.0) / th.max(1.0)).min(1.0);
                        let dw = tw * ratio;
                        let dh = th * ratio;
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
            }
            flush_text_batch(sprite, proj);
        }

        if !self.error_text.is_empty() {
            self.lbl_error.ensure_atlas_valid();
            if !self.lbl_error.glyphs.is_empty() {
                let tw = self.lbl_error.width as f32;
                self.lbl_error.draw(
                    sprite,
                    (win_w - tw) * 0.5,
                    self.btn_back.y - 24.0 * sc,
                    tw,
                    self.lbl_error.height as f32,
                    proj,
                    Vec4::ONE,
                );
            }
        }

        self.btn_back.draw(solid, sprite, proj);

        if self.modal != WorldsModalMode::None {
            let mw = (500.0 * sc).min(win_w - 40.0);
            let mh = 220.0 * sc;
            let mx = (win_w - mw) * 0.5;
            let my = (win_h - mh) * 0.5;
            solid.add_quad_2d(0.0, 0.0, win_w, win_h, Vec4::new(0.0, 0.0, 0.0, 0.65));
            solid.add_quad_2d(mx, my, mw, mh, Vec4::new(0.12, 0.14, 0.19, 0.98));
            solid.add_quad_2d(mx, my, mw, 3.0, Vec4::new(0.30, 0.85, 1.0, 1.0));
            if matches!(self.modal, WorldsModalMode::Rename { .. }) {
                self.input_rename.draw_box_bg(solid, mouse_pos);
            }
            solid.flush(Mat4::IDENTITY, proj, 1.0);

            self.modal_title.ensure_atlas_valid();
            if !self.modal_title.glyphs.is_empty() {
                let tw = self.modal_title.width as f32;
                self.modal_title.draw(
                    sprite,
                    mx + (mw - tw) * 0.5,
                    my + 18.0 * sc,
                    tw,
                    self.modal_title.height as f32,
                    proj,
                    Vec4::ONE,
                );
            }
            if matches!(self.modal, WorldsModalMode::Rename { .. }) {
                self.input_rename.draw_text_and_caret(solid, sprite, win_h, proj);
            } else {
                self.modal_msg.ensure_atlas_valid();
                if !self.modal_msg.glyphs.is_empty() {
                    let tw = self.modal_msg.width as f32;
                    let ratio = ((mw - 36.0 * sc) / tw.max(1.0)).min(1.0);
                    let dw = tw * ratio;
                    let dh = self.modal_msg.height as f32 * ratio;
                    self.modal_msg.draw(
                        sprite,
                        mx + (mw - dw) * 0.5,
                        my + 86.0 * sc,
                        dw,
                        dh,
                        proj,
                        Vec4::ONE,
                    );
                }
            }
            let _ = measure_text("", 14.0);
            self.btn_modal_ok.draw(solid, sprite, proj);
            self.btn_modal_cancel.draw(solid, sprite, proj);
        }
    }
}

impl Drop for WorldsMenu {
    fn drop(&mut self) {
        self.invalidate_all_previews();
    }
}