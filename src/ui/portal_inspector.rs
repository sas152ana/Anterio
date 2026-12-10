use glam::{Mat4, Vec4};

use crate::i18n::{tr, Language};
use crate::render::{flush_text_batch, BatchRenderer, SpriteRenderer, TextLabel};
use crate::scene::Entity;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortalInspectorAction {
    None,
    SelectEndpoints(u8, u8),
    SelectLocalSubspace(u8),
    ConfirmSameSubspace(u8),
    SplitToSubspaces,
    SwapSides,
    ToggleBidirectional,
    Close,
}

pub struct PortalInspector {
    pub active: bool,
    pub portal_uid: String,
    pub portal_uids: Vec<String>,
    pub from_subspace: u8,
    pub to_subspace: u8,
    pub draft_from: u8,
    pub draft_to: u8,
    pub is_local_mode: bool,
    pub pending_same_sub: Option<(u8, bool)>,
    pub bidirectional: bool,
    pub language: Language,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub scale: f32,
    pub win_w: f32,
    pub win_h: f32,

    pub lbl_title: TextLabel,
    pub lbl_from: TextLabel,
    pub lbl_to: TextLabel,
    pub lbl_warn: TextLabel,
    pub from_btn_labels: Vec<TextLabel>,
    pub to_btn_labels: Vec<TextLabel>,
    pub lbl_btn_apply: TextLabel,
    pub lbl_btn_split: TextLabel,
    pub lbl_btn_swap: TextLabel,
    pub lbl_btn_bidir: TextLabel,
    pub lbl_btn_close: TextLabel,

    pub from_btn_rects: [(f32, f32, f32, f32); 10],
    pub to_btn_rects: [(f32, f32, f32, f32); 10],
    pub warn_rect: (f32, f32, f32, f32),
    pub btn_apply_rect: (f32, f32, f32, f32),
    pub btn_split_rect: (f32, f32, f32, f32),
    pub btn_swap_rect: (f32, f32, f32, f32),
    pub btn_bidir_rect: (f32, f32, f32, f32),
    pub btn_close_rect: (f32, f32, f32, f32),
}

impl PortalInspector {
    pub fn new(win_w: f32, win_h: f32, font_size: f32) -> Self {
        let btn_fs = font_size * 0.78;
        let mut from_btn_labels = Vec::with_capacity(10);
        let mut to_btn_labels = Vec::with_capacity(10);
        for i in 0..10 {
            let mut l1 = TextLabel::new(btn_fs, Vec4::ONE);
            l1.set_text(&format!("{}", i));
            from_btn_labels.push(l1);

            let mut l2 = TextLabel::new(btn_fs, Vec4::ONE);
            l2.set_text(&format!("{}", i));
            to_btn_labels.push(l2);
        }

        let mut lbl_btn_close = TextLabel::new(btn_fs, Vec4::ONE);
        lbl_btn_close.set_text("X");

        let mut pi = Self {
            active: false,
            portal_uid: String::new(),
            portal_uids: Vec::new(),
            from_subspace: 0,
            to_subspace: 1,
            draft_from: 0,
            draft_to: 1,
            is_local_mode: false,
            pending_same_sub: None,
            bidirectional: false,
            language: Language::Ru,
            x: win_w - 380.0,
            y: 40.0,
            w: 360.0,
            h: 380.0,
            scale: 1.0,
            win_w,
            win_h,
            lbl_title: TextLabel::new(font_size * 0.88, Vec4::ONE),
            lbl_from: TextLabel::new(btn_fs, Vec4::new(0.45, 0.82, 1.0, 1.0)),
            lbl_to: TextLabel::new(btn_fs, Vec4::new(1.0, 0.72, 0.35, 1.0)),
            lbl_warn: TextLabel::new(font_size * 0.70, Vec4::new(1.0, 0.82, 0.28, 1.0)),
            from_btn_labels,
            to_btn_labels,
            lbl_btn_apply: TextLabel::new(btn_fs, Vec4::ONE),
            lbl_btn_split: TextLabel::new(btn_fs, Vec4::ONE),
            lbl_btn_swap: TextLabel::new(btn_fs, Vec4::ONE),
            lbl_btn_bidir: TextLabel::new(btn_fs, Vec4::ONE),
            lbl_btn_close,
            from_btn_rects: [(0.0, 0.0, 0.0, 0.0); 10],
            to_btn_rects: [(0.0, 0.0, 0.0, 0.0); 10],
            warn_rect: (0.0, 0.0, 0.0, 0.0),
            btn_apply_rect: (0.0, 0.0, 0.0, 0.0),
            btn_split_rect: (0.0, 0.0, 0.0, 0.0),
            btn_swap_rect: (0.0, 0.0, 0.0, 0.0),
            btn_bidir_rect: (0.0, 0.0, 0.0, 0.0),
            btn_close_rect: (0.0, 0.0, 0.0, 0.0),
        };
        pi.update_layout(win_w, win_h);
        pi.refresh_texts();
        pi
    }

    pub fn set_language(&mut self, lang: Language) {
        self.language = lang;
        self.refresh_texts();
    }

    pub fn open_for_portals(
        &mut self,
        portals: &[Entity],
        all_entities: &[Entity],
        win_w: f32,
        win_h: f32,
    ) {
        let Some(first) = portals.first() else {
            return;
        };
        self.active = true;
        self.pending_same_sub = None;
        self.sync_from_portal(first, all_entities);
        let mut unique_uids: Vec<String> = Vec::with_capacity(portals.len());
        for p in portals {
            let partner_opt = p
                .portal_target_uid
                .as_deref()
                .and_then(|t_uid| all_entities.iter().find(|e| e.is_portal && e.uid == t_uid));
            let canonical_uid = if let Some(partner) = partner_opt {
                if p.portal_is_primary || !partner.portal_is_primary {
                    p.uid.clone()
                } else {
                    partner.uid.clone()
                }
            } else {
                p.uid.clone()
            };
            if !unique_uids.contains(&canonical_uid) {
                unique_uids.push(canonical_uid);
            }
        }
        if unique_uids.is_empty() {
            unique_uids.push(self.portal_uid.clone());
        }
        self.portal_uids = unique_uids;
        self.draft_from = self.from_subspace;
        self.draft_to = self.to_subspace;
        self.refresh_texts();
        self.update_layout(win_w, win_h);
    }

    pub fn sync_from_portal(&mut self, portal: &Entity, all_entities: &[Entity]) {
        let prev_from = self.from_subspace;
        let prev_to = self.to_subspace;
        let partner_opt = portal
            .portal_target_uid
            .as_deref()
            .and_then(|t_uid| all_entities.iter().find(|e| e.is_portal && e.uid == t_uid));

        if let Some(partner) = partner_opt {
            if portal.portal_is_primary || !partner.portal_is_primary {
                self.portal_uid = portal.uid.clone();
                self.from_subspace = portal.subspace.min(9);
                self.to_subspace = partner.subspace.min(9);
            } else {
                self.portal_uid = partner.uid.clone();
                self.from_subspace = partner.subspace.min(9);
                self.to_subspace = portal.subspace.min(9);
            }
        } else {
            self.portal_uid = portal.uid.clone();
            self.from_subspace = portal.subspace.min(9);
            self.to_subspace = portal.portal_target_subspace.min(9);
        }
        self.is_local_mode = self.from_subspace == self.to_subspace;
        if self.is_local_mode
            || self.pending_same_sub.is_none()
            || prev_from != self.from_subspace
            || prev_to != self.to_subspace
        {
            self.pending_same_sub = None;
            self.draft_from = self.from_subspace;
            self.draft_to = self.to_subspace;
        }
        self.bidirectional = portal.portal_bidirectional;
        self.refresh_texts();
        self.update_layout(self.win_w, self.win_h);
    }

    pub fn refresh_texts(&mut self) {
        let lang = self.language;
        if self.portal_uids.len() > 1 {
            self.lbl_title
                .set_text(&format!("{} ({})", tr(lang, "PI_TITLE"), self.portal_uids.len()));
        } else {
            self.lbl_title.set_text(tr(lang, "PI_TITLE"));
        }
        if self.is_local_mode {
            self.lbl_from
                .set_text(&format!("{}: #{}", tr(lang, "PI_LOCAL_SUB"), self.from_subspace));
            self.lbl_btn_swap.set_text(tr(lang, "PI_BTN_SWAP"));
        } else {
            let disp_from = if self.pending_same_sub.is_some() {
                self.draft_from
            } else {
                self.from_subspace
            };
            let disp_to = if self.pending_same_sub.is_some() {
                self.draft_to
            } else {
                self.to_subspace
            };
            self.lbl_from
                .set_text(&format!("{}: #{}", tr(lang, "PI_FROM"), disp_from));
            self.lbl_to
                .set_text(&format!("{}: #{}", tr(lang, "PI_TO"), disp_to));
            self.lbl_btn_swap.set_text(&format!(
                "{} ({} <-> {})",
                tr(lang, "PI_BTN_SWAP"),
                disp_from,
                disp_to
            ));
        }

        if let Some((sub, _)) = self.pending_same_sub {
            self.lbl_warn
                .set_text(&tr(lang, "PI_WARN_SAME_SUB").replace("{id}", &sub.to_string()));
        }
        self.lbl_btn_apply.set_text(tr(lang, "PI_BTN_APPLY"));
        self.lbl_btn_split.set_text(tr(lang, "PI_BTN_SPLIT"));

        let state_txt = if self.bidirectional {
            tr(lang, "STATE_ON")
        } else {
            tr(lang, "STATE_OFF")
        };
        self.lbl_btn_bidir
            .set_text(&format!("{}: {}", tr(lang, "PI_BTN_BIDIR"), state_txt));
    }

    pub fn update_layout(&mut self, win_w: f32, win_h: f32) {
        self.win_w = win_w.max(320.0);
        self.win_h = win_h.max(240.0);
        self.scale = (win_h / 760.0).clamp(0.90, 1.55);
        let pad = 14.0 * self.scale;
        self.w = 370.0 * self.scale;
        self.x = (win_w - self.w - 20.0).max(10.0);
        self.y = 40.0;

        let inner_w = self.w - 2.0 * pad;
        let close_sz = 28.0 * self.scale;
        self.btn_close_rect = (
            self.x + self.w - pad - close_sz,
            self.y + 10.0 * self.scale,
            close_sz,
            close_sz,
        );

        let cell_gap = 4.0 * self.scale;
        let cell_w = (inner_w - 9.0 * cell_gap) / 10.0;
        let cell_h = 32.0 * self.scale;
        let btn_h = 36.0 * self.scale;

        let mut cy = self.y + 48.0 * self.scale;
        cy += 26.0 * self.scale;
        for i in 0..10 {
            self.from_btn_rects[i] = (
                self.x + pad + i as f32 * (cell_w + cell_gap),
                cy,
                cell_w,
                cell_h,
            );
        }
        cy += cell_h + 14.0 * self.scale;

        if !self.is_local_mode {
            cy += 26.0 * self.scale;
            for i in 0..10 {
                self.to_btn_rects[i] = (
                    self.x + pad + i as f32 * (cell_w + cell_gap),
                    cy,
                    cell_w,
                    cell_h,
                );
            }
            cy += cell_h + 14.0 * self.scale;

            if self.pending_same_sub.is_some() {
                let warn_h = 26.0 * self.scale;
                self.warn_rect = (self.x + pad, cy, inner_w, warn_h);
                cy += warn_h + 6.0 * self.scale;
                self.btn_apply_rect = (self.x + pad, cy, inner_w, btn_h);
                cy += btn_h + 10.0 * self.scale;
            } else {
                self.warn_rect = (0.0, 0.0, 0.0, 0.0);
                self.btn_apply_rect = (0.0, 0.0, 0.0, 0.0);
            }
        } else {
            self.to_btn_rects = [(0.0, 0.0, 0.0, 0.0); 10];
            self.warn_rect = (0.0, 0.0, 0.0, 0.0);
            self.btn_apply_rect = (0.0, 0.0, 0.0, 0.0);
        }

        self.btn_swap_rect = (self.x + pad, cy, inner_w, btn_h);
        cy += btn_h + 8.0 * self.scale;

        self.btn_bidir_rect = (self.x + pad, cy, inner_w, btn_h);
        cy += btn_h + 8.0 * self.scale;

        if self.is_local_mode {
            self.btn_split_rect = (self.x + pad, cy, inner_w, btn_h);
            cy += btn_h + pad;
        } else {
            self.btn_split_rect = (0.0, 0.0, 0.0, 0.0);
            cy += pad - 8.0 * self.scale;
        }

        self.h = cy - self.y;
    }

    #[inline]
    fn hit(rect: (f32, f32, f32, f32), mx: f32, my: f32) -> bool {
        rect.2 > 0.0 && rect.3 > 0.0 && mx >= rect.0 && mx <= rect.0 + rect.2 && my >= rect.1 && my <= rect.1 + rect.3
    }

    pub fn handle_mouse_down(&mut self, mx: f32, my: f32) -> Option<PortalInspectorAction> {
        if !self.active {
            return None;
        }
        if mx < self.x || mx > self.x + self.w || my < self.y || my > self.y + self.h {
            return None;
        }

        if Self::hit(self.btn_close_rect, mx, my) {
            self.pending_same_sub = None;
            return Some(PortalInspectorAction::Close);
        }

        if self.is_local_mode {
            for i in 0..10 {
                if Self::hit(self.from_btn_rects[i], mx, my) {
                    return Some(PortalInspectorAction::SelectLocalSubspace(i as u8));
                }
            }
            if Self::hit(self.btn_split_rect, mx, my) {
                return Some(PortalInspectorAction::SplitToSubspaces);
            }
            if Self::hit(self.btn_swap_rect, mx, my) {
                return Some(PortalInspectorAction::SwapSides);
            }
            if Self::hit(self.btn_bidir_rect, mx, my) {
                return Some(PortalInspectorAction::ToggleBidirectional);
            }
            return Some(PortalInspectorAction::None);
        }

        if let Some((sub, _)) = self.pending_same_sub {
            if Self::hit(self.btn_apply_rect, mx, my) {
                return Some(PortalInspectorAction::ConfirmSameSubspace(sub));
            }
        }

        for i in 0..10 {
            let sub = i as u8;
            if Self::hit(self.from_btn_rects[i], mx, my) {
                self.draft_from = sub;
                if self.draft_from == self.draft_to {
                    self.pending_same_sub = Some((sub, true));
                    self.refresh_texts();
                    self.update_layout(self.win_w, self.win_h);
                    return Some(PortalInspectorAction::None);
                }
                self.pending_same_sub = None;
                if self.draft_from == self.from_subspace && self.draft_to == self.to_subspace {
                    self.refresh_texts();
                    self.update_layout(self.win_w, self.win_h);
                    return Some(PortalInspectorAction::None);
                }
                return Some(PortalInspectorAction::SelectEndpoints(
                    self.draft_from,
                    self.draft_to,
                ));
            }
            if Self::hit(self.to_btn_rects[i], mx, my) {
                self.draft_to = sub;
                if self.draft_from == self.draft_to {
                    self.pending_same_sub = Some((sub, false));
                    self.refresh_texts();
                    self.update_layout(self.win_w, self.win_h);
                    return Some(PortalInspectorAction::None);
                }
                self.pending_same_sub = None;
                if self.draft_from == self.from_subspace && self.draft_to == self.to_subspace {
                    self.refresh_texts();
                    self.update_layout(self.win_w, self.win_h);
                    return Some(PortalInspectorAction::None);
                }
                return Some(PortalInspectorAction::SelectEndpoints(
                    self.draft_from,
                    self.draft_to,
                ));
            }
        }

        if Self::hit(self.btn_swap_rect, mx, my) {
            self.pending_same_sub = None;
            self.draft_from = self.from_subspace;
            self.draft_to = self.to_subspace;
            return Some(PortalInspectorAction::SwapSides);
        }
        if Self::hit(self.btn_bidir_rect, mx, my) {
            return Some(PortalInspectorAction::ToggleBidirectional);
        }
        Some(PortalInspectorAction::None)
    }

    pub fn draw(
        &mut self,
        solid: &mut BatchRenderer,
        sprite: &mut SpriteRenderer,
        proj: Mat4,
        mouse_pos: (f32, f32),
        is_lmb_down: bool,
    ) {
        if !self.active {
            return;
        }
        let (mx, my) = mouse_pos;
        let pad = 14.0 * self.scale;

        solid.add_quad_2d(self.x, self.y, self.w, self.h, Vec4::new(0.11, 0.13, 0.17, 0.96));
        solid.add_quad_2d(self.x, self.y, self.w * 0.5, 2.0, Vec4::new(0.18, 0.65, 1.0, 0.95));
        solid.add_quad_2d(self.x + self.w * 0.5, self.y, self.w * 0.5, 2.0, Vec4::new(1.0, 0.55, 0.12, 0.95));

        let draw_btn = |solid: &mut BatchRenderer,
                        rect: (f32, f32, f32, f32),
                        active: bool,
                        base_col: Vec4,
                        active_col: Vec4,
                        active_border: Vec4| {
            let hovered = Self::hit(rect, mx, my);
            let border = if active {
                active_border
            } else if hovered {
                Vec4::new(0.65, 0.84, 1.0, 0.95)
            } else {
                Vec4::new(0.32, 0.35, 0.42, 0.85)
            };
            let bg = if active {
                active_col
            } else if hovered && is_lmb_down {
                Vec4::new(0.14, 0.25, 0.38, 0.96)
            } else if hovered {
                Vec4::new(
                    (base_col.x + 0.12).min(1.0),
                    (base_col.y + 0.14).min(1.0),
                    (base_col.z + 0.16).min(1.0),
                    0.98,
                )
            } else {
                base_col
            };
            let bw = if active || hovered { 2.0 } else { 1.0 };
            solid.add_quad_2d(rect.0, rect.1, rect.2, rect.3, border);
            solid.add_quad_2d(rect.0 + bw, rect.1 + bw, rect.2 - bw * 2.0, rect.3 - bw * 2.0, bg);
        };

        let blue_bg = Vec4::new(0.12, 0.44, 0.86, 0.98);
        let blue_border = Vec4::new(0.35, 0.82, 1.0, 1.0);
        let orange_bg = Vec4::new(0.86, 0.42, 0.08, 0.98);
        let orange_border = Vec4::new(1.0, 0.72, 0.28, 1.0);
        let amber_bg = Vec4::new(0.76, 0.50, 0.10, 0.98);
        let amber_border = Vec4::new(1.0, 0.85, 0.30, 1.0);
        let neutral = Vec4::new(0.19, 0.21, 0.26, 0.95);

        for i in 0..10 {
            let sub = i as u8;
            let from_active = if self.is_local_mode {
                self.from_subspace == sub
            } else {
                self.draft_from == sub
            };
            let (f_bg, f_brd) = if !self.is_local_mode && self.pending_same_sub == Some((sub, true)) {
                (amber_bg, amber_border)
            } else {
                (blue_bg, blue_border)
            };
            draw_btn(solid, self.from_btn_rects[i], from_active, neutral, f_bg, f_brd);

            if !self.is_local_mode {
                let to_active = self.draft_to == sub;
                let (t_bg, t_brd) = if self.pending_same_sub == Some((sub, false)) {
                    (amber_bg, amber_border)
                } else {
                    (orange_bg, orange_border)
                };
                draw_btn(solid, self.to_btn_rects[i], to_active, neutral, t_bg, t_brd);
            }
        }

        if !self.is_local_mode && self.pending_same_sub.is_some() {
            solid.add_quad_2d(
                self.warn_rect.0,
                self.warn_rect.1,
                self.warn_rect.2,
                self.warn_rect.3,
                Vec4::new(0.32, 0.22, 0.06, 0.92),
            );
            draw_btn(
                solid,
                self.btn_apply_rect,
                true,
                amber_bg,
                Vec4::new(0.18, 0.56, 0.36, 0.98),
                Vec4::new(0.40, 0.96, 0.65, 1.0),
            );
        }

        draw_btn(
            solid,
            self.btn_swap_rect,
            false,
            Vec4::new(0.22, 0.26, 0.34, 0.96),
            Vec4::new(0.22, 0.26, 0.34, 0.96),
            blue_border,
        );
        draw_btn(
            solid,
            self.btn_bidir_rect,
            self.bidirectional,
            neutral,
            Vec4::new(0.16, 0.48, 0.36, 0.98),
            Vec4::new(0.35, 0.95, 0.65, 1.0),
        );
        if self.is_local_mode {
            draw_btn(
                solid,
                self.btn_split_rect,
                false,
                Vec4::new(0.25, 0.28, 0.44, 0.96),
                Vec4::new(0.25, 0.28, 0.44, 0.96),
                blue_border,
            );
        }
        draw_btn(
            solid,
            self.btn_close_rect,
            false,
            Vec4::new(0.28, 0.20, 0.22, 0.95),
            Vec4::new(0.28, 0.20, 0.22, 0.95),
            Vec4::ONE,
        );
        solid.flush(Mat4::IDENTITY, proj, 1.0);

        sprite.vertices.clear();
        let queue_centered = |sprite: &mut SpriteRenderer, lbl: &TextLabel, rect: (f32, f32, f32, f32), tint: Vec4| {
            if lbl.tex_id.is_none() || lbl.width == 0 || lbl.height == 0 || rect.2 <= 0.0 || rect.3 <= 0.0 {
                return;
            }
            let lw = lbl.width as f32;
            let lh = lbl.height as f32;
            let sc = ((rect.2 - 6.0).max(8.0) / lw).min((rect.3 - 4.0).max(8.0) / lh).min(1.0);
            let dw = lw * sc;
            let dh = lh * sc;
            lbl.queue_to_sprite_renderer(
                sprite,
                rect.0 + (rect.2 - dw) * 0.5,
                rect.1 + (rect.3 - dh) * 0.5,
                dw,
                dh,
                tint,
            );
        };

        if self.lbl_title.tex_id.is_some() {
            let max_tw = (self.btn_close_rect.0 - (self.x + pad) - 8.0).max(40.0);
            let lw = self.lbl_title.width as f32;
            let lh = self.lbl_title.height as f32;
            let sc = (max_tw / lw.max(1.0)).min(1.0);
            self.lbl_title.queue_to_sprite_renderer(
                sprite,
                self.x + pad,
                self.y + 10.0 * self.scale,
                lw * sc,
                lh * sc,
                Vec4::ONE,
            );
        }
        queue_centered(sprite, &self.lbl_btn_close, self.btn_close_rect, Vec4::ONE);

        if self.lbl_from.tex_id.is_some() {
            let lw = self.lbl_from.width as f32;
            let lh = self.lbl_from.height as f32;
            let sc = ((self.w - pad * 2.0) / lw.max(1.0)).min(1.0);
            self.lbl_from.queue_to_sprite_renderer(
                sprite,
                self.x + pad,
                self.from_btn_rects[0].1 - (lh * sc + 4.0 * self.scale),
                lw * sc,
                lh * sc,
                Vec4::ONE,
            );
        }
        if !self.is_local_mode && self.lbl_to.tex_id.is_some() {
            let lw = self.lbl_to.width as f32;
            let lh = self.lbl_to.height as f32;
            let sc = ((self.w - pad * 2.0) / lw.max(1.0)).min(1.0);
            self.lbl_to.queue_to_sprite_renderer(
                sprite,
                self.x + pad,
                self.to_btn_rects[0].1 - (lh * sc + 4.0 * self.scale),
                lw * sc,
                lh * sc,
                Vec4::ONE,
            );
        }

        for i in 0..10 {
            queue_centered(sprite, &self.from_btn_labels[i], self.from_btn_rects[i], Vec4::ONE);
            if !self.is_local_mode {
                queue_centered(sprite, &self.to_btn_labels[i], self.to_btn_rects[i], Vec4::ONE);
            }
        }
        if !self.is_local_mode && self.pending_same_sub.is_some() {
            queue_centered(sprite, &self.lbl_warn, self.warn_rect, Vec4::ONE);
            queue_centered(sprite, &self.lbl_btn_apply, self.btn_apply_rect, Vec4::ONE);
        }
        queue_centered(sprite, &self.lbl_btn_swap, self.btn_swap_rect, Vec4::ONE);
        queue_centered(sprite, &self.lbl_btn_bidir, self.btn_bidir_rect, Vec4::ONE);
        if self.is_local_mode {
            queue_centered(sprite, &self.lbl_btn_split, self.btn_split_rect, Vec4::ONE);
        }

        flush_text_batch(sprite, proj);
    }
}