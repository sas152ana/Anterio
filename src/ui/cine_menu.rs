use glam::{Mat4, Vec4};
use std::time::Instant;

use crate::camera::CameraManager;
use crate::i18n::{tr, Language};
use crate::render::{flush_text_batch, BatchRenderer, SpriteRenderer, TextLabel};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CineCamMenuAction {
    None,
    Select(usize),
    ConfirmSelect(usize),
    Add,
    Delete(usize),
    CloseOk,
}

struct RowLabels {
    title: TextLabel,
    del: TextLabel,
}

pub struct CineCamMenu {
    pub active: bool,
    pub language: Language,
    pub font_size: f32,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub scale: f32,
    pub scroll_offset: usize,
    pub max_visible_rows: usize,
    pub active_slot: usize,
    pub total_paths: usize,

    pub lbl_title: TextLabel,
    pub lbl_btn_add: TextLabel,
    pub lbl_btn_ok: TextLabel,
    row_labels: Vec<RowLabels>,

    pub btn_add_rect: (f32, f32, f32, f32),
    pub btn_ok_rect: (f32, f32, f32, f32),
    pub list_rect: (f32, f32, f32, f32),
    pub row_rects: Vec<(f32, f32, f32, f32)>,
    pub del_rects: Vec<(f32, f32, f32, f32)>,

    last_click_time: Instant,
    last_click_idx: Option<usize>,
}

impl CineCamMenu {
    pub fn new(win_w: f32, win_h: f32, font_size: f32) -> Self {
        let mut menu = Self {
            active: false,
            language: Language::Ru,
            font_size,
            x: 0.0,
            y: 0.0,
            w: 440.0,
            h: 480.0,
            scale: 1.0,
            scroll_offset: 0,
            max_visible_rows: 8,
            active_slot: 0,
            total_paths: 1,
            lbl_title: TextLabel::new(font_size * 0.95, Vec4::new(0.45, 0.92, 1.0, 1.0)),
            lbl_btn_add: TextLabel::new(font_size * 0.85, Vec4::ONE),
            lbl_btn_ok: TextLabel::new(font_size * 0.9, Vec4::ONE),
            row_labels: Vec::new(),
            btn_add_rect: (0.0, 0.0, 0.0, 0.0),
            btn_ok_rect: (0.0, 0.0, 0.0, 0.0),
            list_rect: (0.0, 0.0, 0.0, 0.0),
            row_rects: Vec::new(),
            del_rects: Vec::new(),
            last_click_time: Instant::now(),
            last_click_idx: None,
        };
        menu.update_layout(win_w, win_h);
        menu.refresh_static_texts();
        menu
    }

    pub fn set_language(&mut self, lang: Language, manager: &CameraManager) {
        self.language = lang;
        self.refresh_static_texts();
        self.sync_from_manager(manager);
    }

    fn refresh_static_texts(&mut self) {
        self.lbl_btn_add.set_text(tr(self.language, "CINE_MENU_ADD"));
        self.lbl_btn_ok.set_text(tr(self.language, "CINE_MENU_OK"));
        self.lbl_title.set_text(&format!(
            "{} ({})",
            tr(self.language, "CINE_MENU_TITLE"),
            self.total_paths
        ));
    }

    pub fn open(&mut self, manager: &CameraManager, win_w: f32, win_h: f32) {
        self.active = true;
        self.update_layout(win_w, win_h);
        self.sync_from_manager(manager);
        self.ensure_active_visible();
    }

    pub fn close(&mut self) {
        self.active = false;
    }

    pub fn sync_from_manager(&mut self, manager: &CameraManager) {
        self.active_slot = manager.active_slot;
        self.total_paths = manager.paths.len();
        self.lbl_title.set_text(&format!(
            "{} ({})",
            tr(self.language, "CINE_MENU_TITLE"),
            self.total_paths
        ));

        let max_scroll = self.total_paths.saturating_sub(self.max_visible_rows);
        if self.scroll_offset > max_scroll {
            self.scroll_offset = max_scroll;
        }

        while self.row_labels.len() < manager.paths.len() {
            let mut del_lbl = TextLabel::new(self.font_size * 0.8, Vec4::ONE);
            del_lbl.set_text("X");
            self.row_labels.push(RowLabels {
                title: TextLabel::new(self.font_size * 0.82, Vec4::ONE),
                del: del_lbl,
            });
        }
        self.row_labels.truncate(manager.paths.len());

        let cam_tmpl = tr(self.language, "CINE_MENU_CAM_ITEM");
        let empty_s = tr(self.language, "CINE_MENU_EMPTY");
        let keys_s = tr(self.language, "CINE_MENU_KEYS");
        let sec_s = tr(self.language, "CAM_SEC");
        let loop_s = tr(self.language, "CAM_LOOP");

        for (i, path) in manager.paths.iter().enumerate() {
            let base_name = if path.name.trim().is_empty() {
                cam_tmpl.replace("{id}", &(i + 1).to_string())
            } else {
                path.name.clone()
            };
            let summary = if path.keyframes.is_empty() {
                format!("{}  —  {}", base_name, empty_s)
            } else {
                let dur = path.get_total_duration();
                let mut s = format!(
                    "{}  —  {} {} | {:.1}{}",
                    base_name,
                    path.keyframes.len(),
                    keys_s,
                    dur,
                    sec_s
                );
                if path.is_looped {
                    s.push_str(&format!(" | {}", loop_s));
                }
                s
            };
            self.row_labels[i].title.set_text(&summary);
        }
    }

    pub fn ensure_active_visible(&mut self) {
        if self.active_slot < self.scroll_offset {
            self.scroll_offset = self.active_slot;
        } else if self.active_slot >= self.scroll_offset + self.max_visible_rows {
            self.scroll_offset = self.active_slot + 1 - self.max_visible_rows;
        }
    }

    pub fn update_layout(&mut self, win_w: f32, win_h: f32) {
        self.scale = (win_h / 760.0).clamp(0.85, 1.45);
        self.w = (560.0 * self.scale).min(win_w - 40.0);
        let pad = 16.0 * self.scale;
        let header_h = 48.0 * self.scale;
        let row_h = 42.0 * self.scale;
        let row_gap = 6.0 * self.scale;
        self.max_visible_rows = 8;
        let list_h = self.max_visible_rows as f32 * (row_h + row_gap) - row_gap;
        let footer_h = 44.0 * self.scale;

        self.h = (pad + header_h + list_h + pad + footer_h + pad).min(win_h - 40.0);
        self.x = (win_w - self.w) * 0.5;
        self.y = (win_h - self.h) * 0.5;

        let inner_w = self.w - 2.0 * pad;
        let add_w = 215.0 * self.scale;
        let add_h = 34.0 * self.scale;
        self.btn_add_rect = (
            self.x + self.w - pad - add_w,
            self.y + pad,
            add_w,
            add_h,
        );

        let list_y = self.y + pad + header_h;
        let actual_list_h = (self.h - pad * 3.0 - header_h - footer_h).max(row_h);
        self.list_rect = (self.x + pad, list_y, inner_w, actual_list_h);

        self.row_rects.clear();
        self.del_rects.clear();
        let sb_pad = 10.0 * self.scale;
        let del_w = 30.0 * self.scale;
        for i in 0..self.max_visible_rows {
            let ry = list_y + i as f32 * (row_h + row_gap);
            if ry + row_h > list_y + actual_list_h + 1.0 {
                break;
            }
            let rw = inner_w - sb_pad - del_w - 6.0 * self.scale;
            self.row_rects.push((self.x + pad, ry, rw, row_h));
            self.del_rects
                .push((self.x + pad + rw + 6.0 * self.scale, ry, del_w, row_h));
        }

        let ok_w = 150.0 * self.scale;
        let ok_h = 36.0 * self.scale;
        self.btn_ok_rect = (
            self.x + (self.w - ok_w) * 0.5,
            self.y + self.h - pad - ok_h,
            ok_w,
            ok_h,
        );
    }

    #[inline]
    fn hit(rect: (f32, f32, f32, f32), mx: f32, my: f32) -> bool {
        mx >= rect.0 && mx <= rect.0 + rect.2 && my >= rect.1 && my <= rect.1 + rect.3
    }

    pub fn handle_scroll(&mut self, y_delta: f32) {
        if !self.active {
            return;
        }
        let visible_cnt = self.row_rects.len().max(1);
        let max_scroll = self.total_paths.saturating_sub(visible_cnt);
        if y_delta > 0.0 {
            self.scroll_offset = self.scroll_offset.saturating_sub(y_delta.ceil() as usize);
        } else if y_delta < 0.0 {
            self.scroll_offset = (self.scroll_offset + (-y_delta).ceil() as usize).min(max_scroll);
        }
    }

    pub fn handle_mouse_down(&mut self, mx: f32, my: f32) -> Option<CineCamMenuAction> {
        if !self.active {
            return None;
        }
        if mx < self.x || mx > self.x + self.w || my < self.y || my > self.y + self.h {
            return None;
        }

        if Self::hit(self.btn_add_rect, mx, my) {
            return Some(CineCamMenuAction::Add);
        }
        if Self::hit(self.btn_ok_rect, mx, my) {
            return Some(CineCamMenuAction::CloseOk);
        }

        for i in 0..self.row_rects.len() {
            let item_idx = self.scroll_offset + i;
            if item_idx >= self.total_paths {
                break;
            }
            if Self::hit(self.del_rects[i], mx, my) {
                return Some(CineCamMenuAction::Delete(item_idx));
            }
            if Self::hit(self.row_rects[i], mx, my) {
                let now = Instant::now();
                let is_double = self.last_click_idx == Some(item_idx)
                    && now.duration_since(self.last_click_time).as_millis() < 380;
                self.last_click_time = now;
                self.last_click_idx = Some(item_idx);
                return Some(if is_double {
                    CineCamMenuAction::ConfirmSelect(item_idx)
                } else {
                    CineCamMenuAction::Select(item_idx)
                });
            }
        }

        Some(CineCamMenuAction::None)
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
        if !self.active {
            return;
        }
        let (mx, my) = mouse_pos;
        let pad = 16.0 * self.scale;

        // Backdrop + panel
        solid.add_quad_2d(0.0, 0.0, win_w, win_h, Vec4::new(0.0, 0.0, 0.0, 0.45));
        solid.add_quad_2d(self.x, self.y, self.w, self.h, Vec4::new(0.13, 0.15, 0.19, 0.96));
        solid.add_quad_2d(self.x, self.y, self.w, 2.0, Vec4::new(0.30, 0.85, 1.0, 0.95));

        let draw_btn = |solid: &mut BatchRenderer,
                        rect: (f32, f32, f32, f32),
                        active: bool,
                        base_bg: Vec4,
                        active_bg: Vec4| {
            let hovered = Self::hit(rect, mx, my);
            let border = if active {
                Vec4::new(0.30, 0.90, 1.0, 1.0)
            } else if hovered {
                Vec4::new(0.55, 0.85, 1.0, 0.95)
            } else {
                Vec4::new(0.34, 0.37, 0.44, 0.85)
            };
            let bg = if hovered && is_lmb_down {
                Vec4::new(0.12, 0.28, 0.48, 0.96)
            } else if active {
                if hovered {
                    Vec4::new(
                        (active_bg.x + 0.08).min(1.0),
                        (active_bg.y + 0.08).min(1.0),
                        (active_bg.z + 0.08).min(1.0),
                        0.98,
                    )
                } else {
                    active_bg
                }
            } else if hovered {
                Vec4::new(
                    (base_bg.x + 0.12).min(1.0),
                    (base_bg.y + 0.14).min(1.0),
                    (base_bg.z + 0.18).min(1.0),
                    0.98,
                )
            } else {
                base_bg
            };
            let bw = if active || hovered { 2.0 } else { 1.0 };
            solid.add_quad_2d(rect.0, rect.1, rect.2, rect.3, border);
            solid.add_quad_2d(
                rect.0 + bw,
                rect.1 + bw,
                rect.2 - bw * 2.0,
                rect.3 - bw * 2.0,
                bg,
            );
        };

        draw_btn(
            solid,
            self.btn_add_rect,
            false,
            Vec4::new(0.16, 0.44, 0.36, 0.95),
            Vec4::new(0.16, 0.44, 0.36, 0.95),
        );
        draw_btn(
            solid,
            self.btn_ok_rect,
            false,
            Vec4::new(0.20, 0.45, 0.65, 0.95),
            Vec4::new(0.20, 0.45, 0.65, 0.95),
        );

        let visible_cnt = self.row_rects.len();
        for i in 0..visible_cnt {
            let item_idx = self.scroll_offset + i;
            if item_idx >= self.total_paths {
                break;
            }
            let is_active = item_idx == self.active_slot;
            draw_btn(
                solid,
                self.row_rects[i],
                is_active,
                Vec4::new(0.19, 0.21, 0.25, 0.95),
                Vec4::new(0.15, 0.38, 0.56, 0.98),
            );
            draw_btn(
                solid,
                self.del_rects[i],
                false,
                Vec4::new(0.42, 0.18, 0.19, 0.92),
                Vec4::new(0.42, 0.18, 0.19, 0.92),
            );
        }

        // Scrollbar track & thumb when list exceeds visible area
        if self.total_paths > visible_cnt && visible_cnt > 0 {
            let sb_x = self.list_rect.0 + self.list_rect.2 - 5.0 * self.scale;
            let sb_y = self.list_rect.1;
            let sb_h = self.list_rect.3;
            solid.add_quad_2d(sb_x, sb_y, 4.0 * self.scale, sb_h, Vec4::new(0.22, 0.24, 0.28, 0.8));
            let thumb_ratio = (visible_cnt as f32 / self.total_paths as f32).clamp(0.15, 1.0);
            let thumb_h = sb_h * thumb_ratio;
            let max_scroll = (self.total_paths - visible_cnt).max(1) as f32;
            let thumb_y = sb_y + (sb_h - thumb_h) * (self.scroll_offset as f32 / max_scroll);
            solid.add_quad_2d(sb_x, thumb_y, 4.0 * self.scale, thumb_h, Vec4::new(0.40, 0.80, 1.0, 0.9));
        }

        solid.flush(Mat4::IDENTITY, proj, 1.0);

        // Text labels
        sprite.vertices.clear();
        if self.lbl_title.tex_id.is_some() {
            let ty = self.btn_add_rect.1 + (self.btn_add_rect.3 - self.lbl_title.height as f32) * 0.5;
            self.lbl_title.queue_to_sprite_renderer(
                sprite,
                self.x + pad,
                ty,
                self.lbl_title.width as f32,
                self.lbl_title.height as f32,
                Vec4::ONE,
            );
        }

        let queue_centered = |sprite: &mut SpriteRenderer, lbl: &TextLabel, rect: (f32, f32, f32, f32)| {
            if lbl.tex_id.is_none() || lbl.width == 0 || lbl.height == 0 {
                return;
            }
            let lw = lbl.width as f32;
            let lh = lbl.height as f32;
            let sc = ((rect.2 - 12.0).max(10.0) / lw)
                .min((rect.3 - 4.0).max(10.0) / lh)
                .min(1.0);
            let dw = lw * sc;
            let dh = lh * sc;
            lbl.queue_to_sprite_renderer(
                sprite,
                rect.0 + (rect.2 - dw) * 0.5,
                rect.1 + (rect.3 - dh) * 0.5,
                dw,
                dh,
                Vec4::ONE,
            );
        };

        queue_centered(sprite, &self.lbl_btn_add, self.btn_add_rect);
        queue_centered(sprite, &self.lbl_btn_ok, self.btn_ok_rect);

        for i in 0..visible_cnt {
            let item_idx = self.scroll_offset + i;
            if item_idx >= self.row_labels.len() {
                break;
            }
            let r_rect = self.row_rects[i];
            let d_rect = self.del_rects[i];
            let row = &self.row_labels[item_idx];
            if row.title.tex_id.is_some() && row.title.width > 0 && row.title.height > 0 {
                let lw = row.title.width as f32;
                let lh = row.title.height as f32;
                let sc = ((r_rect.2 - 16.0).max(20.0) / lw)
                    .min((r_rect.3 - 4.0).max(10.0) / lh)
                    .min(1.0);
                let dw = lw * sc;
                let dh = lh * sc;
                row.title.queue_to_sprite_renderer(
                    sprite,
                    r_rect.0 + 10.0 * self.scale,
                    r_rect.1 + (r_rect.3 - dh) * 0.5,
                    dw,
                    dh,
                    Vec4::ONE,
                );
            }
            queue_centered(sprite, &row.del, d_rect);
        }

        flush_text_batch(sprite, proj);
    }
}