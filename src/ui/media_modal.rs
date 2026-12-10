use crossbeam_channel::{bounded, Receiver};
use glam::{Mat4, Vec4};
use std::path::PathBuf;
use winit::keyboard::KeyCode;

use crate::i18n::{tr, Language};
use crate::render::{
    compress_media_file_with_progress, flush_text_batch, measure_text, BatchRenderer,
    MediaCompressHandle, MediaKind, SpriteRenderer, TextLabel,
};
use crate::ui::file_dialog::format_size;
use crate::ui::widgets::{draw_progress_bar_2d, draw_spinner_2d, ui_anim_time_sec, Button};

#[derive(Clone)]
pub enum MediaCompressAction {
    None,
    FinishedCompressed { compressed_path: PathBuf },
    LoadOriginal { path: PathBuf },
    MoveToBackground {
        handle: MediaCompressHandle,
        rx: Receiver<Result<PathBuf, String>>,
        src_path: PathBuf,
    },
    CompressError,
    Cancelled,
}

pub struct MediaCompressModal {
    pub active: bool,
    pub language: Language,
    pub font_size: f32,
    pub scale: f32,
    pub pending_path: Option<PathBuf>,
    pub is_compressing: bool,
    compress_rx: Option<Receiver<Result<PathBuf, String>>>,
    compress_handle: Option<MediaCompressHandle>,

    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,

    pub lbl_title: TextLabel,
    raw_message: String,
    message_lines: Vec<TextLabel>,
    pub lbl_status: TextLabel,
    pub btn_compress: Button,
    pub btn_raw: Button,
    pub btn_bg: Button,
    pub btn_cancel: Button,
}

impl MediaCompressModal {
    pub fn new(win_w: f32, win_h: f32, font_size: f32) -> Self {
        let fs = font_size * 0.78;
        let mut m = Self {
            active: false,
            language: Language::Ru,
            font_size,
            scale: 1.0,
            pending_path: None,
            is_compressing: false,
            compress_rx: None,
            compress_handle: None,
            x: 0.0,
            y: 0.0,
            w: 580.0,
            h: 290.0,
            lbl_title: TextLabel::new(font_size * 1.10, Vec4::new(1.0, 0.78, 0.25, 1.0)),
            raw_message: String::new(),
            message_lines: Vec::new(),
            lbl_status: TextLabel::new(font_size * 0.80, Vec4::new(0.45, 0.90, 1.0, 1.0)),
            btn_compress: Button::new(0.0, 0.0, 260.0, 42.0, "", fs),
            btn_raw: Button::new(0.0, 0.0, 260.0, 42.0, "", fs),
            btn_bg: Button::new(0.0, 0.0, 220.0, 40.0, "", fs),
            btn_cancel: Button::new(0.0, 0.0, 260.0, 40.0, "", fs),
        };
        m.set_language(Language::Ru);
        m.update_layout(win_w, win_h);
        m
    }

    pub fn set_language(&mut self, lang: Language) {
        self.language = lang;
        self.lbl_title.set_text(tr(lang, "MC_TITLE"));
        self.lbl_status.set_text(tr(lang, "MC_COMPRESSING"));
        self.btn_compress.label.set_text(tr(lang, "MC_BTN_COMPRESS"));
        self.btn_raw.label.set_text(tr(lang, "MC_BTN_RAW"));
        self.btn_bg.label.set_text(tr(lang, "MC_BTN_BG"));
        self.btn_cancel.label.set_text(tr(lang, "CANCEL"));
    }

    pub fn open(
        &mut self,
        path: PathBuf,
        size_bytes: u64,
        threshold_bytes: u64,
        _kind: MediaKind,
        win_w: f32,
        win_h: f32,
    ) {
        if let Some(h) = self.compress_handle.take() {
            h.cancel();
        }
        self.active = true;
        self.is_compressing = false;
        self.compress_rx = None;
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("media")
            .to_string();
        self.pending_path = Some(path);
        self.raw_message = tr(self.language, "MC_MSG_FMT")
            .replace("{name}", &name)
            .replace("{size}", &format_size(size_bytes))
            .replace("{limit}", &format_size(threshold_bytes));
        self.update_layout(win_w, win_h);
    }

    pub fn close(&mut self) {
        self.active = false;
        self.is_compressing = false;
        self.compress_rx = None;
        self.compress_handle = None;
        self.pending_path = None;
    }

    fn rebuild_message_lines(&mut self) {
        let sc = self.scale;
        let max_w = (self.w - 44.0 * sc).max(200.0);
        let fs = self.font_size * 0.74;
        let mut lines = Vec::new();
        let mut cur = String::new();
        for word in self.raw_message.split_whitespace() {
            let cand = if cur.is_empty() {
                word.to_string()
            } else {
                format!("{} {}", cur, word)
            };
            let (cw, _) = measure_text(&cand, fs);
            if cw <= max_w || cur.is_empty() {
                cur = cand;
            } else {
                lines.push(std::mem::take(&mut cur));
                cur = word.to_string();
            }
        }
        if !cur.is_empty() {
            lines.push(cur);
        }
        while self.message_lines.len() < lines.len() {
            self.message_lines
                .push(TextLabel::new(fs, Vec4::new(0.92, 0.94, 0.98, 1.0)));
        }
        self.message_lines.truncate(lines.len());
        for (i, l) in lines.iter().enumerate() {
            self.message_lines[i].set_text(l);
        }
    }

    pub fn update_layout(&mut self, win_w: f32, win_h: f32) {
        self.scale = (win_h / 820.0).clamp(0.75, 1.45);
        let sc = self.scale;
        self.w = (600.0 * sc).min(win_w - 40.0);
        self.rebuild_message_lines();
        let msg_h = (self.message_lines.len().max(2) as f32) * (24.0 * sc);
        self.h = if self.is_compressing {
            218.0 * sc + msg_h
        } else {
            195.0 * sc + msg_h
        };
        self.x = (win_w - self.w) * 0.5;
        self.y = (win_h - self.h) * 0.5;

        let pad = 22.0 * sc;
        let iw = self.w - pad * 2.0;
        let half = (iw - 12.0 * sc) * 0.5;
        let row1_y = self.y + self.h - 108.0 * sc;
        let row2_y = self.y + self.h - 56.0 * sc;

        self.btn_compress.x = self.x + pad;
        self.btn_compress.y = row1_y;
        self.btn_compress.w = half;
        self.btn_compress.h = 42.0 * sc;
        self.btn_compress.set_font_size((17.0 * sc).clamp(11.0, 24.0));

        self.btn_raw.x = self.x + pad + half + 12.0 * sc;
        self.btn_raw.y = row1_y;
        self.btn_raw.w = half;
        self.btn_raw.h = 42.0 * sc;
        self.btn_raw.set_font_size((17.0 * sc).clamp(11.0, 24.0));

        if self.is_compressing {
            self.btn_bg.x = self.x + pad;
            self.btn_bg.y = row2_y;
            self.btn_bg.w = half;
            self.btn_bg.h = 40.0 * sc;
            self.btn_bg.set_font_size((17.0 * sc).clamp(11.0, 24.0));

            self.btn_cancel.x = self.x + pad + half + 12.0 * sc;
            self.btn_cancel.y = row2_y;
            self.btn_cancel.w = half;
            self.btn_cancel.h = 40.0 * sc;
            self.btn_cancel.set_font_size((17.0 * sc).clamp(11.0, 24.0));
        } else {
            self.btn_cancel.x = self.x + (self.w - 200.0 * sc) * 0.5;
            self.btn_cancel.y = row2_y;
            self.btn_cancel.w = 200.0 * sc;
            self.btn_cancel.h = 38.0 * sc;
            self.btn_cancel.set_font_size((17.0 * sc).clamp(11.0, 24.0));
        }
    }

    fn start_compression(&mut self) {
        if self.is_compressing {
            return;
        }
        let Some(src) = self.pending_path.clone() else {
            return;
        };
        let (tx, rx) = bounded(1);
        let handle = MediaCompressHandle::new();
        let h_thread = handle.clone();
        self.is_compressing = true;
        self.compress_rx = Some(rx);
        self.compress_handle = Some(handle);
        self.update_layout(self.x * 2.0 + self.w, self.y * 2.0 + self.h);
        std::thread::Builder::new()
            .name("anterio_media_compress".to_string())
            .spawn(move || {
                let res = compress_media_file_with_progress(&src, Some(&h_thread));
                let _ = tx.send(res);
            })
            .ok();
    }

    pub fn poll(&mut self) -> MediaCompressAction {
        if !self.active || !self.is_compressing {
            return MediaCompressAction::None;
        }
        if let Some(ref rx) = self.compress_rx {
            if let Ok(res) = rx.try_recv() {
                let was_cancelled = self
                    .compress_handle
                    .as_ref()
                    .map_or(false, |h| h.is_cancelled());
                self.close();
                if was_cancelled {
                    return MediaCompressAction::Cancelled;
                }
                return match res {
                    Ok(compressed_path) => {
                        MediaCompressAction::FinishedCompressed { compressed_path }
                    }
                    Err(e) => {
                        eprintln!("Media compression error: {e}");
                        MediaCompressAction::CompressError
                    }
                };
            }
        }
        MediaCompressAction::None
    }

    pub fn handle_key(&mut self, key: KeyCode) -> MediaCompressAction {
        if !self.active {
            return MediaCompressAction::None;
        }
        if key == KeyCode::Escape {
            if let Some(h) = self.compress_handle.take() {
                h.cancel();
            }
            self.close();
            return MediaCompressAction::Cancelled;
        }
        if !self.is_compressing && key == KeyCode::Enter {
            self.start_compression();
        }
        MediaCompressAction::None
    }

    pub fn handle_mouse_motion(&mut self, mx: f32, my: f32) {
        if !self.active {
            return;
        }
        if self.is_compressing {
            self.btn_bg.check_hover(mx, my);
            self.btn_cancel.check_hover(mx, my);
        } else {
            self.btn_compress.check_hover(mx, my);
            self.btn_raw.check_hover(mx, my);
            self.btn_cancel.check_hover(mx, my);
        }
    }

    pub fn handle_mouse_up(&mut self) {
        self.btn_compress.handle_mouse_up();
        self.btn_raw.handle_mouse_up();
        self.btn_bg.handle_mouse_up();
        self.btn_cancel.handle_mouse_up();
    }

    pub fn handle_mouse_down(&mut self, mx: f32, my: f32) -> MediaCompressAction {
        if !self.active {
            return MediaCompressAction::None;
        }
        if self.is_compressing {
            if self.btn_bg.handle_mouse_down(mx, my) {
                if let (Some(handle), Some(rx), Some(src_path)) = (
                    self.compress_handle.take(),
                    self.compress_rx.take(),
                    self.pending_path.take(),
                ) {
                    self.close();
                    return MediaCompressAction::MoveToBackground {
                        handle,
                        rx,
                        src_path,
                    };
                }
            }
            if self.btn_cancel.handle_mouse_down(mx, my) {
                if let Some(h) = self.compress_handle.take() {
                    h.cancel();
                }
                self.close();
                return MediaCompressAction::Cancelled;
            }
            return MediaCompressAction::None;
        }
        if self.btn_compress.handle_mouse_down(mx, my) {
            self.start_compression();
            return MediaCompressAction::None;
        }
        if self.btn_raw.handle_mouse_down(mx, my) {
            if let Some(p) = self.pending_path.clone() {
                self.close();
                return MediaCompressAction::LoadOriginal { path: p };
            }
        }
        if self.btn_cancel.handle_mouse_down(mx, my) {
            self.close();
            return MediaCompressAction::Cancelled;
        }
        MediaCompressAction::None
    }

    pub fn draw(
        &mut self,
        solid: &mut BatchRenderer,
        sprite: &mut SpriteRenderer,
        win_w: f32,
        win_h: f32,
        proj: Mat4,
    ) {
        if !self.active {
            return;
        }
        let sc = self.scale;
        let t_now = ui_anim_time_sec();
        solid.add_quad_2d(0.0, 0.0, win_w, win_h, Vec4::new(0.0, 0.0, 0.0, 0.72));
        solid.add_quad_2d(self.x, self.y, self.w, self.h, Vec4::new(0.12, 0.14, 0.19, 0.98));
        solid.add_quad_2d(self.x, self.y, self.w, 3.0, Vec4::new(1.0, 0.75, 0.20, 1.0));

        let prog_frac = self.compress_handle.as_ref().and_then(|h| h.progress());
        let bar_y = self.y + self.h - 90.0 * sc;
        let status_y = self.y + self.h - 126.0 * sc;
        if self.is_compressing {
            let pad = 22.0 * sc;
            draw_progress_bar_2d(
                solid,
                self.x + pad,
                bar_y,
                self.w - pad * 2.0,
                18.0 * sc,
                prog_frac,
                t_now,
                Vec4::new(0.26, 0.78, 1.0, 1.0),
            );
            let status_txt = if let Some(f) = prog_frac {
                let pct = (f * 100.0).round() as u32;
                tr(self.language, "MC_COMPRESSING_PCT").replace("{pct}", &pct.to_string())
            } else {
                tr(self.language, "MC_COMPRESSING").to_string()
            };
            if self.lbl_status.text != status_txt {
                self.lbl_status.set_text(&status_txt);
            }
            self.lbl_status.ensure_atlas_valid();
            let tw = self.lbl_status.width as f32;
            let spin_r = 10.0 * sc;
            let spin_cx = self.x + (self.w - tw) * 0.5 - spin_r - 10.0 * sc;
            let spin_cy = status_y + (self.lbl_status.height as f32).max(16.0 * sc) * 0.5;
            draw_spinner_2d(
                solid,
                spin_cx.max(self.x + 28.0 * sc),
                spin_cy,
                spin_r,
                2.8 * sc,
                t_now,
                Vec4::new(0.35, 0.88, 1.0, 1.0),
            );
        }

        solid.flush(Mat4::IDENTITY, proj, 1.0);

        self.lbl_title.ensure_atlas_valid();
        if !self.lbl_title.glyphs.is_empty() {
            let tw = self.lbl_title.width as f32;
            self.lbl_title.draw(
                sprite,
                self.x + (self.w - tw) * 0.5,
                self.y + 18.0 * sc,
                tw,
                self.lbl_title.height as f32,
                proj,
                Vec4::ONE,
            );
        }

        sprite.vertices.clear();
        let mut cy = self.y + 60.0 * sc;
        let max_w = self.w - 40.0 * sc;
        for l in &mut self.message_lines {
            l.ensure_atlas_valid();
            if !l.glyphs.is_empty() {
                let lw = l.width as f32;
                let lh = l.height as f32;
                let ratio = (max_w / lw.max(1.0)).min(1.0);
                l.queue_to_sprite_renderer(
                    sprite,
                    self.x + (self.w - lw * ratio) * 0.5,
                    cy,
                    lw * ratio,
                    lh * ratio,
                    Vec4::ONE,
                );
            }
            cy += 24.0 * sc;
        }
        flush_text_batch(sprite, proj);

        if self.is_compressing {
            self.lbl_status.ensure_atlas_valid();
            if !self.lbl_status.glyphs.is_empty() {
                let tw = self.lbl_status.width as f32;
                self.lbl_status.draw(
                    sprite,
                    self.x + (self.w - tw) * 0.5 + 8.0 * sc,
                    status_y,
                    tw,
                    self.lbl_status.height as f32,
                    proj,
                    Vec4::ONE,
                );
            }
            self.btn_bg.draw(solid, sprite, proj);
            self.btn_cancel.draw(solid, sprite, proj);
        } else {
            self.btn_compress.draw(solid, sprite, proj);
            self.btn_raw.draw(solid, sprite, proj);
            self.btn_cancel.draw(solid, sprite, proj);
        }
    }
}