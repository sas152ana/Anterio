use glam::{Mat4, Vec4};
use winit::keyboard::KeyCode;

use crate::controls::{is_modifier_keycode, ActionCategory, ActionId, BindKey, ControlsConfig, KeyBind};
use crate::i18n::{tr, Language};
use crate::render::{flush_text_batch, BatchRenderer, SpriteRenderer, TextLabel};
use crate::ui::{Button, Slider};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ControlsMenuAction {
    None,
    VolumeChanged(f32),
    WorldVolumeChanged(f32),
    VolumeCommitted,
    BindingChanged,
    ResetAll,
    Back,
}

struct RowLabels {
    lbl_name: TextLabel,
    lbl_ctx: TextLabel,
    lbl_key: TextLabel,
    lbl_lr: TextLabel,
    lbl_rst: TextLabel,
    lbl_clear: TextLabel,
}

pub struct ControlsSettingsMenu {
    pub language: Language,
    pub font_size: f32,
    pub win_w: f32,
    pub win_h: f32,
    pub scale: f32,

    pub active_category: ActionCategory,
    pub filtered_actions: Vec<ActionId>,
    pub scroll_offset: usize,
    pub max_visible_rows: usize,
    pub dragging_scrollbar: bool,

    pub capturing_action: Option<ActionId>,
    pending_solo_modifier: Option<KeyCode>,

    pub conflict_text: String,

    pub lbl_title: TextLabel,
    pub lbl_status: TextLabel,
    pub slider_volume: Slider,
    pub slider_world_volume: Slider,
    pub tab_buttons: Vec<(ActionCategory, Button)>,

    pub list_rect: (f32, f32, f32, f32),
    pub row_rects: Vec<(f32, f32, f32, f32)>,
    pub key_btn_rects: Vec<(f32, f32, f32, f32)>,
    pub lr_btn_rects: Vec<(f32, f32, f32, f32)>,
    pub rst_btn_rects: Vec<(f32, f32, f32, f32)>,
    pub clr_btn_rects: Vec<(f32, f32, f32, f32)>,
    row_labels: Vec<RowLabels>,

    pub btn_reset: Button,
    pub btn_back: Button,
}

impl ControlsSettingsMenu {
    pub fn new(win_w: f32, win_h: f32, font_size: f32, controls: &ControlsConfig) -> Self {
        let lang = Language::Ru;
        let sl_fs = font_size * 0.76;
        let tab_fs = font_size * 0.72;
        let bot_fs = font_size * 0.90;

        let tab_buttons = ActionCategory::TABS
            .iter()
            .map(|&cat| (cat, Button::new(0.0, 0.0, 140.0, 34.0, tr(lang, cat.i18n_key()), tab_fs)))
            .collect();

        let mut menu = Self {
            language: lang,
            font_size,
            win_w,
            win_h,
            scale: 1.0,
            active_category: ActionCategory::All,
            filtered_actions: Vec::new(),
            scroll_offset: 0,
            max_visible_rows: 8,
            dragging_scrollbar: false,
            capturing_action: None,
            pending_solo_modifier: None,
            conflict_text: String::new(),
            lbl_title: TextLabel::new(font_size * 1.45, Vec4::ONE),
            lbl_status: TextLabel::new(font_size * 0.74, Vec4::new(0.75, 0.84, 0.94, 1.0)),
            slider_volume: Slider::new_discrete(
                0.0,
                0.0,
                400.0,
                18.0,
                0.0,
                100.0,
                controls.audio_volume,
                Some(1.0),
                "%",
                tr(lang, "SOUND_VOLUME_UI"),
                sl_fs,
            ),
            slider_world_volume: Slider::new_discrete(
                0.0,
                0.0,
                400.0,
                18.0,
                0.0,
                100.0,
                controls.world_volume,
                Some(1.0),
                "%",
                tr(lang, "SOUND_VOLUME_WORLD"),
                sl_fs,
            ),
            tab_buttons,
            list_rect: (0.0, 0.0, 800.0, 400.0),
            row_rects: Vec::new(),
            key_btn_rects: Vec::new(),
            lr_btn_rects: Vec::new(),
            rst_btn_rects: Vec::new(),
            clr_btn_rects: Vec::new(),
            row_labels: Vec::new(),
            btn_reset: Button::new(0.0, 0.0, 220.0, 44.0, tr(lang, "CTRL_RESET"), bot_fs),
            btn_back: Button::new(0.0, 0.0, 220.0, 44.0, tr(lang, "CTRL_BACK"), bot_fs),
        };
        menu.set_language(lang, controls);
        menu.update_layout(win_w, win_h);
        menu
    }

    pub fn is_capturing(&self) -> bool {
        self.capturing_action.is_some()
    }

    pub fn cancel_capture(&mut self, controls: &ControlsConfig) {
        if self.capturing_action.is_some() {
            self.capturing_action = None;
            self.pending_solo_modifier = None;
            self.sync_rows(controls);
        }
    }

    pub fn set_language(&mut self, lang: Language, controls: &ControlsConfig) {
        self.language = lang;
        self.lbl_title.set_text(tr(lang, "CTRL_TITLE"));
        self.slider_volume.label_prefix = tr(lang, "SOUND_VOLUME_UI").to_string();
        self.slider_volume.update_label();
        self.slider_world_volume.label_prefix = tr(lang, "SOUND_VOLUME_WORLD").to_string();
        self.slider_world_volume.update_label();
        for (cat, btn) in &mut self.tab_buttons {
            btn.label.set_text(tr(lang, cat.i18n_key()));
        }
        self.btn_reset.label.set_text(tr(lang, "CTRL_RESET"));
        self.btn_back.label.set_text(tr(lang, "CTRL_BACK"));
        self.refresh_status_label();
        self.sync_from_config(controls);
    }

    pub fn open(&mut self, win_w: f32, win_h: f32, controls: &ControlsConfig) {
        self.capturing_action = None;
        self.pending_solo_modifier = None;
        self.conflict_text.clear();
        self.dragging_scrollbar = false;
        self.refresh_status_label();
        self.update_layout(win_w, win_h);
        self.sync_from_config(controls);
    }

    pub fn sync_from_config(&mut self, controls: &ControlsConfig) {
        self.slider_volume.value = controls.audio_volume.clamp(0.0, 100.0);
        self.slider_volume.update_label();
        self.slider_world_volume.value = controls.world_volume.clamp(0.0, 100.0);
        self.slider_world_volume.update_label();
        self.rebuild_filtered_list();
        self.sync_rows(controls);
    }

    fn rebuild_filtered_list(&mut self) {
        self.filtered_actions.clear();
        for &act in ActionId::ALL {
            if self.active_category == ActionCategory::All || act.category() == self.active_category
            {
                self.filtered_actions.push(act);
            }
        }
        let max_scroll = self
            .filtered_actions
            .len()
            .saturating_sub(self.max_visible_rows);
        if self.scroll_offset > max_scroll {
            self.scroll_offset = max_scroll;
        }
    }

    fn sync_rows(&mut self, controls: &ControlsConfig) {
        let lang = self.language;
        let fs = self.font_size;
        let n = self.filtered_actions.len();
        while self.row_labels.len() < n {
            self.row_labels.push(RowLabels {
                lbl_name: TextLabel::new(fs * 0.78, Vec4::ONE),
                lbl_ctx: TextLabel::new(fs * 0.66, Vec4::new(0.62, 0.76, 0.90, 1.0)),
                lbl_key: TextLabel::new(fs * 0.76, Vec4::ONE),
                lbl_lr: TextLabel::new(fs * 0.66, Vec4::ONE),
                lbl_rst: TextLabel::new(fs * 0.66, Vec4::ONE),
                lbl_clear: TextLabel::new(fs * 0.72, Vec4::ONE),
            });
        }
        self.row_labels.truncate(n);

        for (i, &act) in self.filtered_actions.iter().enumerate() {
            let rl = &mut self.row_labels[i];
            rl.lbl_name.set_text(tr(lang, act.i18n_name_key()));
            rl.lbl_ctx
                .set_text(&format!("[{}]", tr(lang, act.context_badge_key())));

            if self.capturing_action == Some(act) {
                rl.lbl_key
                    .set_text_and_color(tr(lang, "CTRL_PRESS_KEY"), Vec4::new(1.0, 0.85, 0.30, 1.0));
            } else {
                let key_str = controls.display_for(act, lang);
                let is_unbound = controls.get(act).is_none();
                let col = if is_unbound {
                    Vec4::new(0.65, 0.65, 0.70, 1.0)
                } else {
                    Vec4::ONE
                };
                rl.lbl_key.set_text_and_color(&key_str, col);
            }
            rl.lbl_lr.set_text(tr(lang, "CTRL_BTN_LR"));
            rl.lbl_rst.set_text(tr(lang, "CTRL_BTN_RST"));
            rl.lbl_clear.set_text("x");
        }
    }

    fn refresh_status_label(&mut self) {
        if self.conflict_text.is_empty() {
            self.lbl_status.set_text_and_color(
                tr(self.language, "CTRL_HINT_FOOTER"),
                Vec4::new(0.75, 0.84, 0.94, 1.0),
            );
        } else {
            self.lbl_status
                .set_text_and_color(&self.conflict_text, Vec4::new(1.0, 0.38, 0.35, 1.0));
        }
    }

    pub fn update_layout(&mut self, win_w: f32, win_h: f32) {
        self.win_w = win_w;
        self.win_h = win_h;
        self.scale = (win_h / 860.0).clamp(0.76, 1.45);
        let sc = self.scale;

        let pw = (1020.0 * sc).min(win_w - 48.0);
        let x0 = (win_w - pw) * 0.5;

        // Two volume sliders under title side-by-side
        let sl_gap = 18.0 * sc;
        let total_sl_w = (620.0 * sc).min(pw);
        let sl_w = (total_sl_w - sl_gap) * 0.5;
        let sl_x0 = (win_w - total_sl_w) * 0.5;
        let sl_y = 92.0 * sc;
        let sl_h = 18.0 * sc;

        self.slider_volume.x = sl_x0;
        self.slider_volume.y = sl_y;
        self.slider_volume.w = sl_w;
        self.slider_volume.h = sl_h;

        self.slider_world_volume.x = sl_x0 + sl_w + sl_gap;
        self.slider_world_volume.y = sl_y;
        self.slider_world_volume.w = sl_w;
        self.slider_world_volume.h = sl_h;

        // 2 rows x 5 category tabs
        let tab_gap = 8.0 * sc;
        let tab_w = (pw - tab_gap * 4.0) / 5.0;
        let tab_h = 34.0 * sc;
        let tab_y0 = 128.0 * sc;
        for (idx, (_, btn)) in self.tab_buttons.iter_mut().enumerate() {
            let row = idx / 5;
            let col = idx % 5;
            btn.x = x0 + col as f32 * (tab_w + tab_gap);
            btn.y = tab_y0 + row as f32 * (tab_h + 6.0 * sc);
            btn.w = tab_w;
            btn.h = tab_h;
        }

        let list_y = tab_y0 + 2.0 * (tab_h + 6.0 * sc) + 10.0 * sc;
        let bottom_reserve = 116.0 * sc;
        let row_h = 42.0 * sc;
        let row_gap = 6.0 * sc;
        self.max_visible_rows = ((win_h - list_y - bottom_reserve) / (row_h + row_gap))
            .floor()
            .clamp(4.0, 11.0) as usize;
        let list_h = self.max_visible_rows as f32 * (row_h + row_gap) - row_gap;
        self.list_rect = (x0, list_y, pw, list_h);

        let sb_pad = 14.0 * sc;
        let clr_w = 34.0 * sc;
        let rst_w = 54.0 * sc;
        let lr_w = 54.0 * sc;
        let key_w = (225.0 * sc).min(pw * 0.30);
        let btn_gap = 6.0 * sc;

        self.row_rects.clear();
        self.key_btn_rects.clear();
        self.lr_btn_rects.clear();
        self.rst_btn_rects.clear();
        self.clr_btn_rects.clear();

        for i in 0..self.max_visible_rows {
            let ry = list_y + i as f32 * (row_h + row_gap);
            let rw = pw - sb_pad;
            self.row_rects.push((x0, ry, rw, row_h));

            let right_edge = x0 + rw - 8.0 * sc;
            let clr_x = right_edge - clr_w;
            let rst_x = clr_x - btn_gap - rst_w;
            let lr_x = rst_x - btn_gap - lr_w;
            let key_x = lr_x - btn_gap - key_w;
            let bh = row_h - 8.0 * sc;
            let by = ry + 4.0 * sc;

            self.clr_btn_rects.push((clr_x, by, clr_w, bh));
            self.rst_btn_rects.push((rst_x, by, rst_w, bh));
            self.lr_btn_rects.push((lr_x, by, lr_w, bh));
            self.key_btn_rects.push((key_x, by, key_w, bh));
        }

        let max_scroll = self
            .filtered_actions
            .len()
            .saturating_sub(self.max_visible_rows);
        if self.scroll_offset > max_scroll {
            self.scroll_offset = max_scroll;
        }

        let bot_y = (win_h - 66.0 * sc).max(list_y + list_h + 36.0 * sc);
        let bw = 230.0 * sc;
        let bh = 46.0 * sc;
        let cx = win_w * 0.5;
        self.btn_reset.x = cx - bw - 14.0 * sc;
        self.btn_reset.y = bot_y;
        self.btn_reset.w = bw;
        self.btn_reset.h = bh;

        self.btn_back.x = cx + 14.0 * sc;
        self.btn_back.y = bot_y;
        self.btn_back.w = bw;
        self.btn_back.h = bh;
    }

    #[inline]
    fn hit(r: (f32, f32, f32, f32), mx: f32, my: f32) -> bool {
        mx >= r.0 && mx <= r.0 + r.2 && my >= r.1 && my <= r.1 + r.3
    }

    pub fn handle_scroll(&mut self, y_delta: f32) {
        let max_s = self
            .filtered_actions
            .len()
            .saturating_sub(self.max_visible_rows);
        if y_delta > 0.0 {
            self.scroll_offset = self
                .scroll_offset
                .saturating_sub(y_delta.ceil() as usize);
        } else if y_delta < 0.0 {
            self.scroll_offset =
                (self.scroll_offset + (-y_delta).ceil() as usize).min(max_s);
        }
    }

    pub fn handle_mouse_motion(
        &mut self,
        mx: f32,
        my: f32,
        controls: &mut ControlsConfig,
    ) -> ControlsMenuAction {
        for (_, btn) in &mut self.tab_buttons {
            btn.check_hover(mx, my);
        }
        self.btn_reset.check_hover(mx, my);
        self.btn_back.check_hover(mx, my);

        if self.dragging_scrollbar {
            self.update_scroll_from_mouse(my);
            return ControlsMenuAction::None;
        }

        if self.slider_volume.handle_mouse_motion(mx, my) {
            controls.audio_volume = self.slider_volume.value.clamp(0.0, 100.0);
            return ControlsMenuAction::VolumeChanged(controls.audio_volume);
        }
        if self.slider_world_volume.handle_mouse_motion(mx, my) {
            controls.world_volume = self.slider_world_volume.value.clamp(0.0, 100.0);
            return ControlsMenuAction::WorldVolumeChanged(controls.world_volume);
        }
        ControlsMenuAction::None
    }

    fn update_scroll_from_mouse(&mut self, my: f32) {
        let vis_cnt = self.row_rects.len().max(1);
        let total = self.filtered_actions.len();
        if total <= vis_cnt {
            self.scroll_offset = 0;
            return;
        }
        let max_s = total - vis_cnt;
        let ratio = ((my - self.list_rect.1) / self.list_rect.3.max(1.0)).clamp(0.0, 1.0);
        self.scroll_offset = (ratio * max_s as f32).round() as usize;
    }

    pub fn handle_mouse_up(&mut self) -> ControlsMenuAction {
        let was_vol_drag = self.slider_volume.dragging || self.slider_world_volume.dragging;
        self.slider_volume.handle_mouse_up();
        self.slider_world_volume.handle_mouse_up();
        self.dragging_scrollbar = false;
        self.btn_reset.handle_mouse_up();
        self.btn_back.handle_mouse_up();
        for (_, btn) in &mut self.tab_buttons {
            btn.handle_mouse_up();
        }
        if was_vol_drag {
            ControlsMenuAction::VolumeCommitted
        } else {
            ControlsMenuAction::None
        }
    }

    pub fn handle_rmb_down(&mut self, controls: &ControlsConfig) -> bool {
        if self.capturing_action.is_some() {
            self.cancel_capture(controls);
            true
        } else {
            false
        }
    }

    pub fn handle_mouse_down(
        &mut self,
        mx: f32,
        my: f32,
        controls: &mut ControlsConfig,
    ) -> ControlsMenuAction {
        if self.capturing_action.is_some() {
            // Клик мышью во время захвата отменяет захват (или переключает на другую кнопку ниже)
            let prev = self.capturing_action;
            self.cancel_capture(controls);
            let mut next_target = None;
            for vis_i in 0..self.key_btn_rects.len() {
                let item_idx = self.scroll_offset + vis_i;
                if item_idx >= self.filtered_actions.len() {
                    break;
                }
                let rect = self.key_btn_rects[vis_i];
                if Self::hit(rect, mx, my) && prev != Some(self.filtered_actions[item_idx]) {
                    next_target = Some(self.filtered_actions[item_idx]);
                    break;
                }
            }
            if let Some(target_act) = next_target {
                self.capturing_action = Some(target_act);
                self.pending_solo_modifier = None;
                self.conflict_text.clear();
                self.refresh_status_label();
                self.sync_rows(controls);
            }
            return ControlsMenuAction::None;
        }

        if self.slider_volume.handle_mouse_down(mx, my) {
            controls.audio_volume = self.slider_volume.value.clamp(0.0, 100.0);
            return ControlsMenuAction::VolumeChanged(controls.audio_volume);
        }

        if self.slider_world_volume.handle_mouse_down(mx, my) {
            controls.world_volume = self.slider_world_volume.value.clamp(0.0, 100.0);
            return ControlsMenuAction::WorldVolumeChanged(controls.world_volume);
        }

        for (cat, btn) in &mut self.tab_buttons {
            if btn.handle_mouse_down(mx, my) {
                if self.active_category != *cat {
                    self.active_category = *cat;
                    self.scroll_offset = 0;
                    self.rebuild_filtered_list();
                    self.sync_rows(controls);
                }
                return ControlsMenuAction::None;
            }
        }

        // Scrollbar drag check
        let total = self.filtered_actions.len();
        let vis_cnt = self.row_rects.len();
        if total > vis_cnt && vis_cnt > 0 {
            let sb_x = self.list_rect.0 + self.list_rect.2 - 12.0 * self.scale;
            if mx >= sb_x && mx <= self.list_rect.0 + self.list_rect.2 + 4.0
                && my >= self.list_rect.1
                && my <= self.list_rect.1 + self.list_rect.3
            {
                self.dragging_scrollbar = true;
                self.update_scroll_from_mouse(my);
                return ControlsMenuAction::None;
            }
        }

        for vis_i in 0..vis_cnt {
            let item_idx = self.scroll_offset + vis_i;
            if item_idx >= self.filtered_actions.len() {
                break;
            }
            let act = self.filtered_actions[item_idx];

            if Self::hit(self.key_btn_rects[vis_i], mx, my) {
                self.capturing_action = Some(act);
                self.pending_solo_modifier = None;
                self.conflict_text.clear();
                self.refresh_status_label();
                self.sync_rows(controls);
                return ControlsMenuAction::None;
            }

            if let Some(cur_bind) = controls.get(act) {
                if !cur_bind.has_mods()
                    && cur_bind.key.can_toggle_lr()
                    && Self::hit(self.lr_btn_rects[vis_i], mx, my)
                {
                    if controls.try_toggle_lr(act).unwrap_or(false) {
                        self.conflict_text.clear();
                        self.refresh_status_label();
                        self.sync_rows(controls);
                        return ControlsMenuAction::BindingChanged;
                    }
                }

                if cur_bind != act.default_bind() && Self::hit(self.rst_btn_rects[vis_i], mx, my) {
                    let _ = controls.try_reset_single(act);
                    self.conflict_text.clear();
                    self.refresh_status_label();
                    self.sync_rows(controls);
                    return ControlsMenuAction::BindingChanged;
                }
            } else if Self::hit(self.rst_btn_rects[vis_i], mx, my) {
                let _ = controls.try_reset_single(act);
                self.conflict_text.clear();
                self.refresh_status_label();
                self.sync_rows(controls);
                return ControlsMenuAction::BindingChanged;
            }

            if act.is_optional()
                && controls.get(act).is_some()
                && Self::hit(self.clr_btn_rects[vis_i], mx, my)
            {
                controls.clear_optional_binding(act);
                self.conflict_text.clear();
                self.refresh_status_label();
                self.sync_rows(controls);
                return ControlsMenuAction::BindingChanged;
            }
        }

        if self.btn_reset.handle_mouse_down(mx, my) {
            controls.reset_bindings_to_default();
            self.conflict_text.clear();
            self.refresh_status_label();
            self.sync_rows(controls);
            return ControlsMenuAction::ResetAll;
        }

        if self.btn_back.handle_mouse_down(mx, my) {
            return ControlsMenuAction::Back;
        }

        ControlsMenuAction::None
    }

    pub fn handle_capture_key_press(
        &mut self,
        key: KeyCode,
        ctrl: bool,
        shift: bool,
        alt: bool,
        controls: &mut ControlsConfig,
    ) -> ControlsMenuAction {
        let Some(target) = self.capturing_action else {
            return ControlsMenuAction::None;
        };

        if is_modifier_keycode(key) {
            // Запомнили одиночный модификатор: если пользователь отпустит его без другой клавиши,
            // он будет назначен как одиночная клавиша (например, LShift / RCtrl / LAlt).
            self.pending_solo_modifier = Some(key);
            return ControlsMenuAction::None;
        }

        self.pending_solo_modifier = None;
        let candidate = if target.is_solo_only() {
            KeyBind::solo(key)
        } else {
            KeyBind::chord(key, ctrl, shift, alt)
        };
        self.commit_captured_bind(target, candidate, controls)
    }

    pub fn handle_capture_key_release(
        &mut self,
        key: KeyCode,
        controls: &mut ControlsConfig,
    ) -> ControlsMenuAction {
        let Some(target) = self.capturing_action else {
            return ControlsMenuAction::None;
        };
        if self.pending_solo_modifier == Some(key) {
            self.pending_solo_modifier = None;
            let candidate = KeyBind::solo(key);
            return self.commit_captured_bind(target, candidate, controls);
        }
        ControlsMenuAction::None
    }

    fn commit_captured_bind(
        &mut self,
        target: ActionId,
        candidate: KeyBind,
        controls: &mut ControlsConfig,
    ) -> ControlsMenuAction {
        self.capturing_action = None;
        let _ = controls.try_set_binding(target, candidate);
        self.conflict_text.clear();
        self.refresh_status_label();
        self.sync_rows(controls);
        ControlsMenuAction::BindingChanged
    }

    pub fn draw(
        &mut self,
        solid: &mut BatchRenderer,
        sprite: &mut SpriteRenderer,
        win_w: f32,
        win_h: f32,
        proj: Mat4,
        controls: &ControlsConfig,
        mouse_pos: (f32, f32),
        is_lmb_down: bool,
    ) {
        let sc = self.scale;
        let (mx, my) = mouse_pos;

        solid.add_quad_2d(0.0, 0.0, win_w, win_h, Vec4::new(0.0, 0.0, 0.0, 0.82));
        solid.add_quad_2d(
            self.list_rect.0 - 8.0 * sc,
            self.list_rect.1 - 8.0 * sc,
            self.list_rect.2 + 16.0 * sc,
            self.list_rect.3 + 16.0 * sc,
            Vec4::new(0.10, 0.11, 0.15, 0.90),
        );

        // Tab backgrounds (активная вкладка подсвечена)
        for (cat, btn) in &self.tab_buttons {
            let active = *cat == self.active_category;
            let hovered = mx >= btn.x && mx <= btn.x + btn.w && my >= btn.y && my <= btn.y + btn.h;
            let border = if active {
                Vec4::new(0.30, 0.88, 1.0, 1.0)
            } else if hovered {
                Vec4::new(0.50, 0.80, 1.0, 0.95)
            } else {
                Vec4::new(0.32, 0.35, 0.40, 0.85)
            };
            let bg = if active {
                Vec4::new(0.16, 0.38, 0.54, 0.98)
            } else if hovered && is_lmb_down {
                Vec4::new(0.12, 0.28, 0.48, 0.96)
            } else if hovered {
                Vec4::new(0.28, 0.33, 0.40, 0.94)
            } else {
                Vec4::new(0.17, 0.19, 0.23, 0.90)
            };
            let bw = if active || hovered { 2.0 } else { 1.0 };
            solid.add_quad_2d(btn.x, btn.y, btn.w, btn.h, border);
            solid.add_quad_2d(btn.x + bw, btn.y + bw, btn.w - bw * 2.0, btn.h - bw * 2.0, bg);
        }

        // Rows + row buttons
        let vis_cnt = self.row_rects.len();
        for vis_i in 0..vis_cnt {
            let item_idx = self.scroll_offset + vis_i;
            if item_idx >= self.filtered_actions.len() {
                break;
            }
            let act = self.filtered_actions[item_idx];
            let (rx, ry, rw, rh) = self.row_rects[vis_i];
            let row_hov = mx >= rx && mx <= rx + rw && my >= ry && my <= ry + rh;
            let is_cap = self.capturing_action == Some(act);

            let row_bg = if is_cap {
                Vec4::new(0.18, 0.25, 0.34, 0.96)
            } else if row_hov {
                Vec4::new(0.18, 0.20, 0.25, 0.95)
            } else {
                Vec4::new(0.14, 0.15, 0.19, 0.92)
            };
            solid.add_quad_2d(rx, ry, rw, rh, Vec4::new(0.24, 0.27, 0.33, 0.85));
            solid.add_quad_2d(rx + 1.0, ry + 1.0, rw - 2.0, rh - 2.0, row_bg);

            // Key bind button
            let kb = self.key_btn_rects[vis_i];
            let kb_hov = Self::hit(kb, mx, my);
            let kb_brd = if is_cap {
                Vec4::new(1.0, 0.80, 0.25, 1.0)
            } else if kb_hov {
                Vec4::new(0.45, 0.85, 1.0, 1.0)
            } else {
                Vec4::new(0.36, 0.40, 0.48, 0.90)
            };
            let kb_bg = if is_cap {
                Vec4::new(0.32, 0.26, 0.12, 0.98)
            } else if kb_hov && is_lmb_down {
                Vec4::new(0.12, 0.28, 0.48, 0.96)
            } else if kb_hov {
                Vec4::new(0.26, 0.34, 0.44, 0.96)
            } else {
                Vec4::new(0.20, 0.23, 0.29, 0.95)
            };
            solid.add_quad_2d(kb.0, kb.1, kb.2, kb.3, kb_brd);
            solid.add_quad_2d(kb.0 + 1.5, kb.1 + 1.5, kb.2 - 3.0, kb.3 - 3.0, kb_bg);

            let cur_bind = controls.get(act);
            if let Some(b) = cur_bind {
                if !b.has_mods() && b.key.can_toggle_lr() {
                    let lr = self.lr_btn_rects[vis_i];
                    let lr_hov = Self::hit(lr, mx, my);
                    let is_any = matches!(
                        b.key,
                        BindKey::CtrlAny | BindKey::ShiftAny | BindKey::AltAny
                    );
                    let lr_bg = if lr_hov {
                        Vec4::new(0.26, 0.46, 0.64, 0.98)
                    } else if is_any {
                        Vec4::new(0.16, 0.36, 0.50, 0.95)
                    } else {
                        Vec4::new(0.20, 0.22, 0.27, 0.92)
                    };
                    solid.add_quad_2d(lr.0, lr.1, lr.2, lr.3, lr_bg);
                }
            }

            let is_modified = cur_bind != Some(act.default_bind());
            if is_modified {
                let rst = self.rst_btn_rects[vis_i];
                let r_hov = Self::hit(rst, mx, my);
                let r_bg = if r_hov {
                    Vec4::new(0.45, 0.36, 0.16, 0.98)
                } else {
                    Vec4::new(0.30, 0.25, 0.14, 0.94)
                };
                solid.add_quad_2d(rst.0, rst.1, rst.2, rst.3, r_bg);
            }

            if act.is_optional() && cur_bind.is_some() {
                let clr = self.clr_btn_rects[vis_i];
                let c_hov = Self::hit(clr, mx, my);
                let c_bg = if c_hov {
                    Vec4::new(0.60, 0.20, 0.22, 0.98)
                } else {
                    Vec4::new(0.38, 0.17, 0.19, 0.92)
                };
                solid.add_quad_2d(clr.0, clr.1, clr.2, clr.3, c_bg);
            }
        }

        // Scrollbar
        let total = self.filtered_actions.len();
        if total > vis_cnt && vis_cnt > 0 {
            let sb_x = self.list_rect.0 + self.list_rect.2 - 6.0 * sc;
            let sb_y = self.list_rect.1;
            let sb_h = self.list_rect.3;
            solid.add_quad_2d(sb_x, sb_y, 5.0 * sc, sb_h, Vec4::new(0.20, 0.22, 0.26, 0.85));
            let ratio = (vis_cnt as f32 / total as f32).clamp(0.10, 1.0);
            let th = sb_h * ratio;
            let max_s = (total - vis_cnt).max(1) as f32;
            let ty = sb_y + (sb_h - th) * (self.scroll_offset as f32 / max_s);
            solid.add_quad_2d(sb_x, ty, 5.0 * sc, th, Vec4::new(0.40, 0.82, 1.0, 0.95));
        }

        solid.flush(Mat4::IDENTITY, proj, 1.0);

        // Title + Status text + Slider + Buttons
        if !self.lbl_title.glyphs.is_empty() {
            let tw = self.lbl_title.width as f32;
            let th = self.lbl_title.height as f32;
            let r = ((win_w - 40.0).max(120.0) / tw.max(1.0)).min(1.0);
            self.lbl_title.draw(
                sprite,
                (win_w - tw * r) * 0.5,
                20.0 * sc,
                tw * r,
                th * r,
                proj,
                Vec4::ONE,
            );
        }

        self.slider_volume.draw(solid, sprite, proj);
        self.slider_world_volume.draw(solid, sprite, proj);

        if !self.lbl_status.glyphs.is_empty() {
            let sw = self.lbl_status.width as f32;
            let sh = self.lbl_status.height as f32;
            let max_w = self.list_rect.2;
            let r = (max_w / sw.max(1.0)).min(1.0);
            let sy = self.list_rect.1 + self.list_rect.3 + 12.0 * sc;
            self.lbl_status.draw(
                sprite,
                (win_w - sw * r) * 0.5,
                sy,
                sw * r,
                sh * r,
                proj,
                Vec4::ONE,
            );
        }

        self.btn_reset.draw(solid, sprite, proj);
        self.btn_back.draw(solid, sprite, proj);

        // Batch all tab labels + visible row labels
        sprite.vertices.clear();
        let queue_centered = |sprite: &mut SpriteRenderer, lbl: &TextLabel, rect: (f32, f32, f32, f32)| {
            if lbl.glyphs.is_empty() {
                return;
            }
            let lw = lbl.width as f32;
            let lh = lbl.height as f32;
            let sc_r = ((rect.2 - 8.0).max(8.0) / lw.max(1.0))
                .min((rect.3 - 4.0).max(8.0) / lh.max(1.0))
                .min(1.0);
            let dw = lw * sc_r;
            let dh = lh * sc_r;
            lbl.queue_to_sprite_renderer(
                sprite,
                rect.0 + (rect.2 - dw) * 0.5,
                rect.1 + (rect.3 - dh) * 0.5,
                dw,
                dh,
                Vec4::ONE,
            );
        };

        for (_, btn) in &self.tab_buttons {
            queue_centered(sprite, &btn.label, (btn.x, btn.y, btn.w, btn.h));
        }

        for vis_i in 0..vis_cnt {
            let item_idx = self.scroll_offset + vis_i;
            if item_idx >= self.filtered_actions.len() || item_idx >= self.row_labels.len() {
                break;
            }
            let act = self.filtered_actions[item_idx];
            let rl = &self.row_labels[item_idx];
            let (rx, ry, _, rh) = self.row_rects[vis_i];
            let kb = self.key_btn_rects[vis_i];

            let name_x = rx + 12.0 * sc;
            let avail_left = (kb.0 - name_x - 10.0 * sc).max(60.0);
            let ctx_w = if rl.lbl_ctx.glyphs.is_empty() {
                0.0
            } else {
                rl.lbl_ctx.width as f32
            };
            let ctx_reserve = if ctx_w > 0.0 {
                (ctx_w + 14.0 * sc).min(avail_left * 0.42)
            } else {
                0.0
            };
            let max_name_w = (avail_left - ctx_reserve).max(40.0);

            if !rl.lbl_name.glyphs.is_empty() {
                let nw = rl.lbl_name.width as f32;
                let nh = rl.lbl_name.height as f32;
                let nr = (max_name_w / nw.max(1.0)).min(1.0);
                let dh = nh * nr;
                rl.lbl_name.queue_to_sprite_renderer(
                    sprite,
                    name_x,
                    ry + (rh - dh) * 0.5,
                    nw * nr,
                    dh,
                    Vec4::ONE,
                );
            }
            if !rl.lbl_ctx.glyphs.is_empty() {
                let cw = rl.lbl_ctx.width as f32;
                let ch = rl.lbl_ctx.height as f32;
                let cr = ((ctx_reserve - 6.0).max(20.0) / cw.max(1.0)).min(1.0);
                let dh = ch * cr;
                rl.lbl_ctx.queue_to_sprite_renderer(
                    sprite,
                    kb.0 - cw * cr - 10.0 * sc,
                    ry + (rh - dh) * 0.5,
                    cw * cr,
                    dh,
                    Vec4::ONE,
                );
            }

            queue_centered(sprite, &rl.lbl_key, kb);

            let cur_bind = controls.get(act);
            if let Some(b) = cur_bind {
                if !b.has_mods() && b.key.can_toggle_lr() {
                    queue_centered(sprite, &rl.lbl_lr, self.lr_btn_rects[vis_i]);
                }
            }
            if cur_bind != Some(act.default_bind()) {
                queue_centered(sprite, &rl.lbl_rst, self.rst_btn_rects[vis_i]);
            }
            if act.is_optional() && cur_bind.is_some() {
                queue_centered(sprite, &rl.lbl_clear, self.clr_btn_rects[vis_i]);
            }
        }
        flush_text_batch(sprite, proj);
    }
}