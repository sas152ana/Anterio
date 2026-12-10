use glam::{Mat4, Vec4};

use crate::render::{BatchRenderer, BatchVertex, SpriteRenderer, TextLabel};

pub struct Button {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub label: TextLabel,
    pub hovered: bool,
    pub pressed: bool,
}

impl Button {
    pub fn new(x: f32, y: f32, w: f32, h: f32, text: &str, font_size: f32) -> Self {
        let mut label = TextLabel::new(font_size, Vec4::ONE);
        label.set_text(text);
        Self {
            x,
            y,
            w,
            h,
            label,
            hovered: false,
            pressed: false,
        }
    }

    pub fn set_font_size(&mut self, font_size: f32) {
        self.label.set_font_size(font_size);
    }

    pub fn check_hover(&mut self, mx: f32, my: f32) -> bool {
        self.hovered = mx >= self.x && mx <= self.x + self.w && my >= self.y && my <= self.y + self.h;
        if !self.hovered {
            self.pressed = false;
        }
        self.hovered
    }

    pub fn handle_mouse_down(&mut self, mx: f32, my: f32) -> bool {
        if self.check_hover(mx, my) {
            self.pressed = true;
            true
        } else {
            self.pressed = false;
            false
        }
    }

    pub fn handle_mouse_up(&mut self) -> bool {
        let was_pressed = self.pressed && self.hovered;
        self.pressed = false;
        was_pressed
    }

    pub fn draw(
        &mut self,
        solid_renderer: &mut BatchRenderer,
        sprite_renderer: &mut SpriteRenderer,
        proj_mat: Mat4,
    ) {
        // Фоновый цвет кнопки в зависимости от состояния
        let (bg_col, border_col) = if self.pressed {
            (
                Vec4::new(0.12, 0.28, 0.48, 0.95), // Нажата: сочный темный сине-серый
                Vec4::new(0.35, 0.75, 1.0, 1.0),   // Яркая рамка
            )
        } else if self.hovered {
            (
                Vec4::new(0.30, 0.35, 0.42, 0.92), // Наведена: заметно светлее и насыщеннее
                Vec4::new(0.50, 0.80, 1.0, 0.95),  // Голубая подсветка рамки
            )
        } else {
            (
                Vec4::new(0.18, 0.18, 0.20, 0.85), // Обычное состояние
                Vec4::new(0.35, 0.35, 0.38, 0.80), // Нейтральная рамка
            )
        };

        // Рисуем рамку и внутреннее тело кнопки
        let border_thickness = if self.hovered || self.pressed { 2.0 } else { 1.0 };
        solid_renderer.add_quad_2d(self.x, self.y, self.w, self.h, border_col);
        solid_renderer.add_quad_2d(
            self.x + border_thickness,
            self.y + border_thickness,
            self.w - border_thickness * 2.0,
            self.h - border_thickness * 2.0,
            bg_col,
        );
        solid_renderer.flush(Mat4::IDENTITY, proj_mat, 1.0);

        self.label.ensure_atlas_valid();
        if self.label.tex_id.is_some() {
            let offset = if self.pressed { 1.5 } else { 0.0 };
            let lw = (self.label.width as f32).max(1.0);
            let lh = (self.label.height as f32).max(1.0);
            let max_w = (self.w - 14.0).max(10.0);
            let max_h = (self.h - 4.0).max(10.0);
            let scale = (max_w / lw).min(max_h / lh).min(1.0);
            let draw_w = lw * scale;
            let draw_h = lh * scale;
            let tx = self.x + (self.w - draw_w) * 0.5 + offset;
            let ty = self.y + (self.h - draw_h) * 0.5 + offset;
            let text_color = if self.hovered || self.pressed {
                Vec4::new(1.0, 1.0, 1.0, 1.0)
            } else {
                Vec4::new(0.9, 0.9, 0.9, 1.0)
            };

            self.label.draw(
                sprite_renderer,
                tx,
                ty,
                draw_w,
                draw_h,
                proj_mat,
                text_color,
            );
        }
    }
}

pub struct Slider {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub min_val: f32,
    pub max_val: f32,
    pub value: f32,
    pub step: Option<f32>,
    pub suffix: String,
    pub label_prefix: String,
    pub label: TextLabel,
    pub dragging: bool,
    pub hovered: bool,
}

impl Slider {
    pub fn new(
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        min_val: f32,
        max_val: f32,
        initial: f32,
        label_prefix: &str,
        font_size: f32,
    ) -> Self {
        let mut s = Self {
            x,
            y,
            w,
            h,
            min_val,
            max_val,
            value: initial,
            step: None,
            suffix: String::new(),
            label_prefix: label_prefix.to_string(),
            label: TextLabel::new(font_size, Vec4::ONE),
            dragging: false,
            hovered: false,
        };
        s.update_label();
        s
    }

    pub fn new_discrete(
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        min_val: f32,
        max_val: f32,
        initial: f32,
        step: Option<f32>,
        suffix: &str,
        label_prefix: &str,
        font_size: f32,
    ) -> Self {
        let mut s = Self {
            x,
            y,
            w,
            h,
            min_val,
            max_val,
            value: initial,
            step,
            suffix: suffix.to_string(),
            label_prefix: label_prefix.to_string(),
            label: TextLabel::new(font_size, Vec4::ONE),
            dragging: false,
            hovered: false,
        };
        s.update_label();
        s
    }

    pub fn set_font_size(&mut self, font_size: f32) {
        self.label.set_font_size(font_size);
    }

    pub fn update_label(&mut self) {
        let val_str = if let Some(st) = self.step {
            if st >= 1.0 - 1e-4 {
                format!("{}{}", self.value.round() as i32, self.suffix)
            } else {
                format!("{:.2}{}", self.value, self.suffix)
            }
        } else if self.max_val < 10.0 {
            format!("{:.2}{}", self.value, self.suffix)
        } else {
            format!("{}{}", self.value.round() as i32, self.suffix)
        };
        self.label.set_text(&format!("{}: {}", self.label_prefix, val_str));
    }

    pub fn handle_mouse_down(&mut self, mx: f32, my: f32) -> bool {
        if mx >= self.x && mx <= self.x + self.w && my >= self.y - 10.0 && my <= self.y + self.h + 10.0 {
            self.dragging = true;
            self.update_value(mx);
            true
        } else {
            false
        }
    }

    pub fn handle_mouse_up(&mut self) {
        self.dragging = false;
    }

    pub fn handle_mouse_motion(&mut self, mx: f32, my: f32) -> bool {
        self.hovered = mx >= self.x && mx <= self.x + self.w && my >= self.y && my <= self.y + self.h;
        if self.dragging {
            self.update_value(mx);
            true
        } else {
            false
        }
    }

    fn update_value(&mut self, mx: f32) {
        let ratio = ((mx - self.x) / self.w.max(1.0)).clamp(0.0, 1.0);
        let mut v = self.min_val + (self.max_val - self.min_val) * ratio;
        if let Some(st) = self.step {
            if st > 0.0 {
                v = (v / st).round() * st;
                v = v.clamp(self.min_val, self.max_val);
            }
        }
        self.value = v;
        self.update_label();
    }

    pub fn draw(
        &mut self,
        solid_renderer: &mut BatchRenderer,
        sprite_renderer: &mut SpriteRenderer,
        proj_mat: Mat4,
    ) {
        solid_renderer.add_quad_2d(self.x, self.y, self.w, self.h, Vec4::new(0.3, 0.3, 0.3, 1.0));

        let ratio = (self.value - self.min_val) / (self.max_val - self.min_val);
        let kx = self.x + ratio * self.w - 5.0;
        let k_col = if self.hovered || self.dragging {
            Vec4::new(0.8, 0.8, 0.9, 1.0)
        } else {
            Vec4::new(0.6, 0.6, 0.7, 1.0)
        };
        solid_renderer.add_quad_2d(kx, self.y - 2.0, 10.0, self.h + 4.0, k_col);
        solid_renderer.flush(Mat4::IDENTITY, proj_mat, 1.0);

        self.label.ensure_atlas_valid();
        if self.label.tex_id.is_some() {
            let lw = (self.label.width as f32).max(1.0);
            let lh = (self.label.height as f32).max(1.0);
            let max_w = (self.w + 30.0).max(60.0);
            let scale = (max_w / lw).min(1.0);
            let dw = lw * scale;
            let dh = lh * scale;
            let tx = self.x + (self.w - dw) * 0.5;
            let ty = self.y - dh - 4.0;
            self.label.draw(
                sprite_renderer,
                tx,
                ty,
                dw,
                dh,
                proj_mat,
                Vec4::ONE,
            );
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectorEvent {
    None,
    Changed(usize),
    ToggledOpen(bool),
    UiClick,
}

pub struct DropdownSelector {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub title_label: TextLabel,
    pub value_label: TextLabel,
    pub prev_label: TextLabel,
    pub next_label: TextLabel,
    pub options: Vec<String>,
    pub option_labels: Vec<TextLabel>,
    pub selected_idx: usize,
    pub is_open: bool,
    pub scroll_offset: usize,
    pub max_visible: usize,
    pub hovered_part: i32,
    pub hovered_item: Option<usize>,
    pub dragging_scrollbar: bool,
    pub font_size: f32,
}

impl DropdownSelector {
    pub fn new(
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        title: &str,
        font_size: f32,
    ) -> Self {
        let mut title_label = TextLabel::new(font_size, Vec4::ONE);
        title_label.set_text(title);
        let value_label = TextLabel::new(font_size, Vec4::ONE);
        let mut prev_label = TextLabel::new(font_size, Vec4::ONE);
        prev_label.set_text("<");
        let mut next_label = TextLabel::new(font_size, Vec4::ONE);
        next_label.set_text(">");

        Self {
            x,
            y,
            w,
            h,
            title_label,
            value_label,
            prev_label,
            next_label,
            options: Vec::new(),
            option_labels: Vec::new(),
            selected_idx: 0,
            is_open: false,
            scroll_offset: 0,
            max_visible: 10,
            hovered_part: 0,
            hovered_item: None,
            dragging_scrollbar: false,
            font_size,
        }
    }

    pub fn set_font_size(&mut self, font_size: f32) {
        if (self.font_size - font_size).abs() < 0.05 {
            return;
        }
        self.font_size = font_size;
        self.title_label.set_font_size(font_size);
        let item_fs = (font_size * 0.92).max(10.0);
        self.value_label.set_font_size(item_fs);
        self.prev_label.set_font_size(item_fs);
        self.next_label.set_font_size(item_fs);
        for lbl in &mut self.option_labels {
            lbl.set_font_size(item_fs);
        }
    }

    pub fn set_title(&mut self, title: &str) {
        self.title_label.set_text(title);
    }

    pub fn set_options(&mut self, options: Vec<String>, selected_idx: usize) {
        let same_opts = self.options == options;
        let sel = if options.is_empty() {
            0
        } else {
            selected_idx.min(options.len() - 1)
        };
        if !same_opts {
            self.options = options;
            let item_fs = (self.font_size * 0.92).max(10.0);
            self.option_labels.clear();
            self.option_labels.reserve(self.options.len());
            for opt in &self.options {
                let mut lbl = TextLabel::new(item_fs, Vec4::ONE);
                lbl.set_text(opt);
                self.option_labels.push(lbl);
            }
            self.scroll_offset = 0;
        }
        self.selected_idx = sel;
        self.update_value_label();
    }

    fn update_value_label(&mut self) {
        if let Some(txt) = self.options.get(self.selected_idx) {
            self.value_label.set_text(txt);
        } else {
            self.value_label.set_text("-");
        }
    }

    pub fn close(&mut self) {
        self.is_open = false;
        self.dragging_scrollbar = false;
        self.hovered_item = None;
    }

    #[inline]
    fn side_btn_w(&self) -> f32 {
        self.h.clamp(22.0, 36.0).min((self.w * 0.22).max(16.0))
    }

    pub fn contains_point(&self, mx: f32, my: f32) -> bool {
        mx >= self.x && mx <= self.x + self.w && my >= self.y && my <= self.y + self.h
    }

    fn compute_popup_layout(&self, win_h: f32) -> (f32, f32, f32, f32, usize, f32) {
        let item_h = (self.h * 0.96).clamp(22.0, 40.0);
        let pad = 4.0;
        let space_above = (self.y - 16.0).max(item_h + pad * 2.0);
        let space_below = (win_h - (self.y + self.h) - 16.0).max(item_h + pad * 2.0);
        let max_fit_above = ((space_above - pad * 2.0) / item_h).floor().max(1.0) as usize;
        let max_fit_below = ((space_below - pad * 2.0) / item_h).floor().max(1.0) as usize;

        let total = self.options.len().max(1);
        let want_vis = total.min(self.max_visible).max(1);
        let open_above = max_fit_above >= want_vis || max_fit_above >= max_fit_below;
        let vis_count = if open_above {
            want_vis.min(max_fit_above).max(1)
        } else {
            want_vis.min(max_fit_below).max(1)
        };
        let ph = vis_count as f32 * item_h + pad * 2.0;
        let py = if open_above {
            (self.y - ph - 4.0).max(8.0)
        } else {
            (self.y + self.h + 4.0).min((win_h - ph - 8.0).max(8.0))
        };
        (self.x, py, self.w, ph, vis_count, item_h)
    }

    fn clamped_scroll(&self, vis_count: usize) -> usize {
        let max_scroll = self.options.len().saturating_sub(vis_count);
        self.scroll_offset.min(max_scroll)
    }

    fn ensure_selected_visible(&mut self, win_h: f32) {
        let (_, _, _, _, vis_count, _) = self.compute_popup_layout(win_h);
        if self.options.len() <= vis_count {
            self.scroll_offset = 0;
            return;
        }
        let half = vis_count / 2;
        let max_scroll = self.options.len().saturating_sub(vis_count);
        self.scroll_offset = self.selected_idx.saturating_sub(half).min(max_scroll);
    }

    fn step_selection(&mut self, delta: isize) -> usize {
        if self.options.is_empty() {
            return 0;
        }
        let len = self.options.len() as isize;
        let next = ((self.selected_idx as isize + delta).rem_euclid(len)) as usize;
        self.selected_idx = next;
        self.update_value_label();
        next
    }

    pub fn handle_mouse_motion(&mut self, mx: f32, my: f32, win_h: f32) -> bool {
        let mut changed = false;
        let bw = self.side_btn_w();
        let new_part = if self.contains_point(mx, my) {
            if mx < self.x + bw {
                1
            } else if mx > self.x + self.w - bw {
                3
            } else {
                2
            }
        } else {
            0
        };
        if new_part != self.hovered_part {
            self.hovered_part = new_part;
            changed = true;
        }

        if self.is_open && !self.options.is_empty() {
            let (px, py, pw, ph, vis_count, item_h) = self.compute_popup_layout(win_h);
            let pad = 4.0;
            let has_sb = self.options.len() > vis_count;
            let max_scroll = self.options.len().saturating_sub(vis_count);
            if self.dragging_scrollbar && max_scroll > 0 {
                let track_y = py + pad;
                let track_h = (ph - pad * 2.0).max(10.0);
                let thumb_h = ((vis_count as f32 / self.options.len() as f32) * track_h).clamp(18.0, track_h);
                let usable = (track_h - thumb_h).max(1.0);
                let ratio = ((my - track_y - thumb_h * 0.5) / usable).clamp(0.0, 1.0);
                self.scroll_offset = (ratio * max_scroll as f32).round() as usize;
                return true;
            }
            let scroll = self.clamped_scroll(vis_count);
            self.scroll_offset = scroll;
            let content_right = if has_sb { px + pw - 14.0 } else { px + pw };
            let new_item = if mx >= px && mx <= content_right && my >= py + pad && my < py + ph - pad {
                let rel = ((my - (py + pad)) / item_h).floor() as usize;
                let idx = scroll + rel;
                if idx < self.options.len() {
                    Some(idx)
                } else {
                    None
                }
            } else {
                None
            };
            if new_item != self.hovered_item {
                self.hovered_item = new_item;
                changed = true;
            }
        } else if self.hovered_item.is_some() {
            self.hovered_item = None;
            changed = true;
        }

        changed
    }

    pub fn handle_mouse_down(&mut self, mx: f32, my: f32, win_h: f32) -> SelectorEvent {
        if self.options.is_empty() {
            return SelectorEvent::None;
        }
        let bw = self.side_btn_w();

        if self.is_open {
            let (px, py, pw, ph, vis_count, item_h) = self.compute_popup_layout(win_h);
            let pad = 4.0;
            let has_sb = self.options.len() > vis_count;
            let max_scroll = self.options.len().saturating_sub(vis_count);
            let scroll = self.clamped_scroll(vis_count);
            self.scroll_offset = scroll;

            if mx >= px && mx <= px + pw && my >= py && my <= py + ph {
                if has_sb && mx >= px + pw - 14.0 {
                    self.dragging_scrollbar = true;
                    let track_y = py + pad;
                    let track_h = (ph - pad * 2.0).max(10.0);
                    let thumb_h = ((vis_count as f32 / self.options.len() as f32) * track_h).clamp(18.0, track_h);
                    let usable = (track_h - thumb_h).max(1.0);
                    let ratio = ((my - track_y - thumb_h * 0.5) / usable).clamp(0.0, 1.0);
                    self.scroll_offset = (ratio * max_scroll as f32).round() as usize;
                    return SelectorEvent::UiClick;
                }
                if my >= py + pad && my < py + ph - pad {
                    let rel = ((my - (py + pad)) / item_h).floor() as usize;
                    let idx = scroll + rel;
                    if idx < self.options.len() {
                        self.selected_idx = idx;
                        self.update_value_label();
                        self.close();
                        return SelectorEvent::Changed(idx);
                    }
                }
                return SelectorEvent::UiClick;
            }

            if self.contains_point(mx, my) {
                if mx < self.x + bw {
                    let idx = self.step_selection(-1);
                    self.ensure_selected_visible(win_h);
                    return SelectorEvent::Changed(idx);
                } else if mx > self.x + self.w - bw {
                    let idx = self.step_selection(1);
                    self.ensure_selected_visible(win_h);
                    return SelectorEvent::Changed(idx);
                } else {
                    self.close();
                    return SelectorEvent::ToggledOpen(false);
                }
            }

            self.close();
            return SelectorEvent::ToggledOpen(false);
        }

        if !self.contains_point(mx, my) {
            return SelectorEvent::None;
        }
        if mx < self.x + bw {
            let idx = self.step_selection(-1);
            return SelectorEvent::Changed(idx);
        }
        if mx > self.x + self.w - bw {
            let idx = self.step_selection(1);
            return SelectorEvent::Changed(idx);
        }

        self.is_open = true;
        self.ensure_selected_visible(win_h);
        SelectorEvent::ToggledOpen(true)
    }

    pub fn handle_mouse_up(&mut self) {
        self.dragging_scrollbar = false;
    }

    pub fn handle_scroll(&mut self, mx: f32, my: f32, y_delta: f32, win_h: f32) -> SelectorEvent {
        if self.options.is_empty() || y_delta.abs() < 0.01 {
            return SelectorEvent::None;
        }
        if self.is_open {
            let (_, _, _, _, vis_count, _) = self.compute_popup_layout(win_h);
            let max_scroll = self.options.len().saturating_sub(vis_count);
            if max_scroll > 0 {
                let steps = (y_delta.abs().ceil() as usize).clamp(1, 3);
                if y_delta > 0.0 {
                    self.scroll_offset = self.scroll_offset.saturating_sub(steps);
                } else {
                    self.scroll_offset = (self.scroll_offset + steps).min(max_scroll);
                }
                let _ = self.handle_mouse_motion(mx, my, win_h);
            }
            return SelectorEvent::UiClick;
        }
        if self.contains_point(mx, my) {
            let delta = if y_delta > 0.0 { -1 } else { 1 };
            let idx = self.step_selection(delta);
            return SelectorEvent::Changed(idx);
        }
        SelectorEvent::None
    }

    pub fn draw_base(
        &mut self,
        solid_renderer: &mut BatchRenderer,
        sprite_renderer: &mut SpriteRenderer,
        proj_mat: Mat4,
    ) {
        let bw = self.side_btn_w();
        let border_col = if self.is_open || self.hovered_part != 0 {
            Vec4::new(0.45, 0.78, 1.0, 0.96)
        } else {
            Vec4::new(0.35, 0.35, 0.38, 0.85)
        };
        let bt = if self.is_open || self.hovered_part != 0 { 2.0 } else { 1.0 };
        solid_renderer.add_quad_2d(self.x, self.y, self.w, self.h, border_col);
        solid_renderer.add_quad_2d(
            self.x + bt,
            self.y + bt,
            (self.w - bt * 2.0).max(1.0),
            (self.h - bt * 2.0).max(1.0),
            Vec4::new(0.16, 0.17, 0.21, 0.92),
        );

        let left_col = if self.hovered_part == 1 {
            Vec4::new(0.28, 0.38, 0.52, 0.96)
        } else {
            Vec4::new(0.21, 0.23, 0.28, 0.94)
        };
        let center_col = if self.is_open {
            Vec4::new(0.16, 0.30, 0.46, 0.96)
        } else if self.hovered_part == 2 {
            Vec4::new(0.24, 0.28, 0.35, 0.95)
        } else {
            Vec4::new(0.17, 0.18, 0.22, 0.92)
        };
        let right_col = if self.hovered_part == 3 {
            Vec4::new(0.28, 0.38, 0.52, 0.96)
        } else {
            Vec4::new(0.21, 0.23, 0.28, 0.94)
        };

        solid_renderer.add_quad_2d(
            self.x + bt,
            self.y + bt,
            (bw - bt).max(1.0),
            (self.h - bt * 2.0).max(1.0),
            left_col,
        );
        solid_renderer.add_quad_2d(
            self.x + bw + 1.0,
            self.y + bt,
            (self.w - bw * 2.0 - 2.0).max(1.0),
            (self.h - bt * 2.0).max(1.0),
            center_col,
        );
        solid_renderer.add_quad_2d(
            self.x + self.w - bw,
            self.y + bt,
            (bw - bt).max(1.0),
            (self.h - bt * 2.0).max(1.0),
            right_col,
        );

        // Маленький индикатор открытия выпадающего списка справа в центральной области
        let tri_sz = (self.h * 0.22).clamp(4.0, 7.0);
        let tri_cx = self.x + self.w - bw - tri_sz * 1.9;
        let tri_cy = self.y + self.h * 0.5;
        let tri_c = [0.85, 0.92, 1.0, 0.9];
        let (p0, p1, p2) = if self.is_open {
            (
                [tri_cx, tri_cy - tri_sz * 0.55, 0.0],
                [tri_cx - tri_sz * 0.75, tri_cy + tri_sz * 0.45, 0.0],
                [tri_cx + tri_sz * 0.75, tri_cy + tri_sz * 0.45, 0.0],
            )
        } else {
            (
                [tri_cx - tri_sz * 0.75, tri_cy - tri_sz * 0.45, 0.0],
                [tri_cx + tri_sz * 0.75, tri_cy - tri_sz * 0.45, 0.0],
                [tri_cx, tri_cy + tri_sz * 0.55, 0.0],
            )
        };
        solid_renderer.vertices.push(BatchVertex { pos: p0, color: tri_c });
        solid_renderer.vertices.push(BatchVertex { pos: p1, color: tri_c });
        solid_renderer.vertices.push(BatchVertex { pos: p2, color: tri_c });

        solid_renderer.flush(Mat4::IDENTITY, proj_mat, 1.0);

        // Заголовок сверху (в стиле Slider)
        self.title_label.ensure_atlas_valid();
        if self.title_label.tex_id.is_some() {
            let lw = (self.title_label.width as f32).max(1.0);
            let lh = (self.title_label.height as f32).max(1.0);
            let max_w = (self.w + 30.0).max(60.0);
            let sc = (max_w / lw).min(1.0);
            let dw = lw * sc;
            let dh = lh * sc;
            let tx = self.x + (self.w - dw) * 0.5;
            let ty = self.y - dh - 4.0;
            self.title_label
                .draw(sprite_renderer, tx, ty, dw, dh, proj_mat, Vec4::ONE);
        }

        // Текст "<" и ">"
        for (lbl, bx) in [(&mut self.prev_label, self.x), (&mut self.next_label, self.x + self.w - bw)] {
            lbl.ensure_atlas_valid();
            if lbl.tex_id.is_some() {
                let lw = (lbl.width as f32).max(1.0);
                let lh = (lbl.height as f32).max(1.0);
                let sc = ((bw - 4.0).max(4.0) / lw).min((self.h - 4.0).max(4.0) / lh).min(1.0);
                let dw = lw * sc;
                let dh = lh * sc;
                lbl.draw(
                    sprite_renderer,
                    bx + (bw - dw) * 0.5,
                    self.y + (self.h - dh) * 0.5,
                    dw,
                    dh,
                    proj_mat,
                    Vec4::ONE,
                );
            }
        }

        // Текущее значение в центре
        self.value_label.ensure_atlas_valid();
        if self.value_label.tex_id.is_some() {
            let lw = (self.value_label.width as f32).max(1.0);
            let lh = (self.value_label.height as f32).max(1.0);
            let max_cw = (self.w - bw * 2.0 - tri_sz * 3.5 - 10.0).max(16.0);
            let max_ch = (self.h - 4.0).max(8.0);
            let sc = (max_cw / lw).min(max_ch / lh).min(1.0);
            let dw = lw * sc;
            let dh = lh * sc;
            let tx = self.x + bw + (max_cw - dw) * 0.5 + 4.0;
            let ty = self.y + (self.h - dh) * 0.5;
            self.value_label
                .draw(sprite_renderer, tx, ty, dw, dh, proj_mat, Vec4::ONE);
        }
    }

    pub fn draw_popup(
        &mut self,
        solid_renderer: &mut BatchRenderer,
        sprite_renderer: &mut SpriteRenderer,
        proj_mat: Mat4,
        win_h: f32,
    ) {
        if !self.is_open || self.options.is_empty() {
            return;
        }
        let (px, py, pw, ph, vis_count, item_h) = self.compute_popup_layout(win_h);
        let pad = 4.0;
        let has_sb = self.options.len() > vis_count;
        let scroll = self.clamped_scroll(vis_count);
        self.scroll_offset = scroll;
        let content_w = if has_sb { pw - 16.0 } else { pw - 4.0 };

        // Рамка и фон выпадающего списка
        solid_renderer.add_quad_2d(px, py, pw, ph, Vec4::new(0.42, 0.78, 1.0, 0.98));
        solid_renderer.add_quad_2d(
            px + 2.0,
            py + 2.0,
            (pw - 4.0).max(1.0),
            (ph - 4.0).max(1.0),
            Vec4::new(0.10, 0.11, 0.15, 0.98),
        );

        let end_idx = (scroll + vis_count).min(self.options.len());
        for (row_i, idx) in (scroll..end_idx).enumerate() {
            let iy = py + pad + row_i as f32 * item_h;
            let is_sel = idx == self.selected_idx;
            let is_hov = self.hovered_item == Some(idx);
            let row_col = if is_sel && is_hov {
                Vec4::new(0.22, 0.48, 0.72, 0.98)
            } else if is_sel {
                Vec4::new(0.17, 0.39, 0.60, 0.98)
            } else if is_hov {
                Vec4::new(0.24, 0.28, 0.36, 0.98)
            } else if row_i % 2 == 0 {
                Vec4::new(0.13, 0.14, 0.19, 0.98)
            } else {
                Vec4::new(0.11, 0.12, 0.16, 0.98)
            };
            solid_renderer.add_quad_2d(px + 2.0, iy, content_w, (item_h - 1.0).max(1.0), row_col);
        }

        if has_sb {
            let sb_x = px + pw - 12.0;
            let track_y = py + pad;
            let track_h = (ph - pad * 2.0).max(10.0);
            solid_renderer.add_quad_2d(sb_x, track_y, 8.0, track_h, Vec4::new(0.18, 0.20, 0.26, 0.95));
            let max_scroll = self.options.len().saturating_sub(vis_count).max(1);
            let thumb_h = ((vis_count as f32 / self.options.len() as f32) * track_h).clamp(18.0, track_h);
            let usable = (track_h - thumb_h).max(0.0);
            let thumb_y = track_y + (scroll as f32 / max_scroll as f32) * usable;
            let thumb_col = if self.dragging_scrollbar {
                Vec4::new(0.55, 0.85, 1.0, 1.0)
            } else {
                Vec4::new(0.40, 0.64, 0.88, 0.95)
            };
            solid_renderer.add_quad_2d(sb_x, thumb_y, 8.0, thumb_h, thumb_col);
        }
        solid_renderer.flush(Mat4::IDENTITY, proj_mat, 1.0);

        for (row_i, idx) in (scroll..end_idx).enumerate() {
            let iy = py + pad + row_i as f32 * item_h;
            let is_sel = idx == self.selected_idx;
            if let Some(lbl) = self.option_labels.get_mut(idx) {
                lbl.ensure_atlas_valid();
                if lbl.tex_id.is_some() {
                    let lw = (lbl.width as f32).max(1.0);
                    let lh = (lbl.height as f32).max(1.0);
                    let max_lw = (content_w - 14.0).max(12.0);
                    let max_lh = (item_h - 4.0).max(8.0);
                    let sc = (max_lw / lw).min(max_lh / lh).min(1.0);
                    let dw = lw * sc;
                    let dh = lh * sc;
                    let tx = px + 10.0;
                    let ty = iy + (item_h - dh) * 0.5;
                    let tcol = if is_sel {
                        Vec4::new(1.0, 1.0, 1.0, 1.0)
                    } else {
                        Vec4::new(0.90, 0.92, 0.96, 1.0)
                    };
                    lbl.draw(sprite_renderer, tx, ty, dw, dh, proj_mat, tcol);
                }
            }
        }
    }
}

pub fn ui_anim_time_sec() -> f32 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_secs_f32()
}

pub fn draw_spinner_2d(
    solid: &mut BatchRenderer,
    cx: f32,
    cy: f32,
    radius: f32,
    thickness: f32,
    time_sec: f32,
    color: Vec4,
) {
    let r_out = radius.max(3.0);
    let r_in = (r_out - thickness.max(1.2)).max(1.0);

    let bg_segs = 28usize;
    let bg_col = [color.x * 0.35, color.y * 0.35, color.z * 0.35, color.w * 0.28];
    for i in 0..bg_segs {
        let a0 = (i as f32 / bg_segs as f32) * std::f32::consts::TAU;
        let a1 = ((i + 1) as f32 / bg_segs as f32) * std::f32::consts::TAU;
        let (s0, c0) = a0.sin_cos();
        let (s1, c1) = a1.sin_cos();
        let p00 = [cx + c0 * r_in, cy + s0 * r_in, 0.0];
        let p01 = [cx + c0 * r_out, cy + s0 * r_out, 0.0];
        let p10 = [cx + c1 * r_in, cy + s1 * r_in, 0.0];
        let p11 = [cx + c1 * r_out, cy + s1 * r_out, 0.0];
        solid.vertices.push(BatchVertex { pos: p00, color: bg_col });
        solid.vertices.push(BatchVertex { pos: p01, color: bg_col });
        solid.vertices.push(BatchVertex { pos: p11, color: bg_col });
        solid.vertices.push(BatchVertex { pos: p00, color: bg_col });
        solid.vertices.push(BatchVertex { pos: p11, color: bg_col });
        solid.vertices.push(BatchVertex { pos: p10, color: bg_col });
    }

    let arc_segs = 24usize;
    let base_angle = time_sec * 4.8;
    let arc_span = 2.6 + 1.1 * (time_sec * 2.4).sin();
    let tail_angle = base_angle - arc_span;

    for i in 0..arc_segs {
        let t0 = i as f32 / arc_segs as f32;
        let t1 = (i + 1) as f32 / arc_segs as f32;
        let a0 = tail_angle + t0 * arc_span;
        let a1 = tail_angle + t1 * arc_span;
        let (s0, c0) = a0.sin_cos();
        let (s1, c1) = a1.sin_cos();
        let alpha0 = (0.12 + 0.88 * t0 * t0) * color.w;
        let alpha1 = (0.12 + 0.88 * t1 * t1) * color.w;
        let col0 = [color.x, color.y, color.z, alpha0];
        let col1 = [color.x, color.y, color.z, alpha1];
        let p00 = [cx + c0 * r_in, cy + s0 * r_in, 0.0];
        let p01 = [cx + c0 * r_out, cy + s0 * r_out, 0.0];
        let p10 = [cx + c1 * r_in, cy + s1 * r_in, 0.0];
        let p11 = [cx + c1 * r_out, cy + s1 * r_out, 0.0];
        solid.vertices.push(BatchVertex { pos: p00, color: col0 });
        solid.vertices.push(BatchVertex { pos: p01, color: col0 });
        solid.vertices.push(BatchVertex { pos: p11, color: col1 });
        solid.vertices.push(BatchVertex { pos: p00, color: col0 });
        solid.vertices.push(BatchVertex { pos: p11, color: col1 });
        solid.vertices.push(BatchVertex { pos: p10, color: col1 });
    }
}

pub fn draw_progress_bar_2d(
    solid: &mut BatchRenderer,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    fraction: Option<f32>,
    time_sec: f32,
    fill_color: Vec4,
) {
    let bw = 1.5;
    solid.add_quad_2d(x, y, w, h, Vec4::new(0.28, 0.34, 0.44, 0.92));
    solid.add_quad_2d(
        x + bw,
        y + bw,
        (w - bw * 2.0).max(1.0),
        (h - bw * 2.0).max(1.0),
        Vec4::new(0.08, 0.10, 0.14, 0.98),
    );

    let ix = x + bw;
    let iy = y + bw;
    let iw = (w - bw * 2.0).max(0.0);
    let ih = (h - bw * 2.0).max(0.0);
    if iw <= 1.0 || ih <= 1.0 {
        return;
    }

    if let Some(frac) = fraction {
        let f = frac.clamp(0.0, 1.0);
        let fw = iw * f;
        if fw > 0.5 {
            solid.add_quad_2d(ix, iy, fw, ih, fill_color);
            solid.add_quad_2d(
                ix,
                iy,
                fw,
                (ih * 0.35).max(2.0),
                Vec4::new(
                    (fill_color.x + 0.22).min(1.0),
                    (fill_color.y + 0.22).min(1.0),
                    (fill_color.z + 0.22).min(1.0),
                    fill_color.w * 0.55,
                ),
            );
            let shimmer_w = (iw * 0.14).min(fw);
            let shimmer_pos = ((time_sec * 1.15).fract() * (fw + shimmer_w)) - shimmer_w;
            let sx = ix + shimmer_pos.max(0.0);
            let sw = ((ix + shimmer_pos + shimmer_w).min(ix + fw) - sx).max(0.0);
            if sw > 1.0 {
                solid.add_quad_2d(sx, iy, sw, ih, Vec4::new(1.0, 1.0, 1.0, 0.16));
            }
        }
    } else {
        let bar_w = iw * 0.28;
        let travel = (iw - bar_w).max(0.0);
        let t = 0.5 - 0.5 * (time_sec * 2.6).cos();
        solid.add_quad_2d(ix + travel * t, iy, bar_w, ih, fill_color);
    }
}

fn glyph_5x7_rows(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        '2' => [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111],
        '3' => [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110],
        '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        '6' => [0b01110, 0b10000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
        '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001, 0b01110],
        '%' => [0b11001, 0b11010, 0b00010, 0b00100, 0b01000, 0b01011, 0b10011],
        '.' => [0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b01100, 0b01100],
        'A' => [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'D' => [0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110],
        'E' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111],
        'G' => [0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01111],
        'I' => [0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        'L' => [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111],
        'N' => [0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001],
        'O' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'R' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001],
        'T' => [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
        _ => [0; 7],
    }
}

pub fn draw_vector_text_2d(
    solid: &mut BatchRenderer,
    cx: f32,
    cy: f32,
    char_h: f32,
    text: &str,
    color: Vec4,
) {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return;
    }
    let px = (char_h / 7.0).max(1.0);
    let char_w = px * 5.0;
    let gap = px * 1.6;
    let total_w = chars.len() as f32 * char_w + (chars.len().saturating_sub(1)) as f32 * gap;
    let start_x = cx - total_w * 0.5;
    let start_y = cy - char_h * 0.5;

    for (ci, ch) in chars.into_iter().enumerate() {
        let rows = glyph_5x7_rows(ch);
        let gx = start_x + ci as f32 * (char_w + gap);
        for (ry, &bits) in rows.iter().enumerate() {
            for rx in 0..5usize {
                if ((bits >> (4 - rx)) & 1) != 0 {
                    solid.add_quad_2d(
                        gx + rx as f32 * px,
                        start_y + ry as f32 * px,
                        px,
                        px,
                        color,
                    );
                }
            }
        }
    }
}