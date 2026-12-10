use glam::{Mat4, Vec4};
use winit::keyboard::KeyCode;

use crate::i18n::{tr, Language};
use crate::net::AuthFailureReason;
use crate::render::{
    find_char_index_at_x_ex, flush_text_batch, measure_caret_x, measure_text, BatchRenderer,
    SpriteRenderer, TextLabel,
};
use crate::ui::widgets::{draw_spinner_2d, ui_anim_time_sec};
use crate::ui::Button;

pub struct TextInputBox {
    pub rect: (f32, f32, f32, f32),
    pub text: String,
    pub cursor: usize,
    pub focused: bool,
    pub masked: bool,
    pub digits_only: bool,
    pub max_chars: usize,
    pub caption: String,
    lbl_caption: TextLabel,
    lbl_value: TextLabel,
    masked_cache: String,
}

impl TextInputBox {
    pub fn new(caption: &str, font_size: f32, masked: bool, max_chars: usize) -> Self {
        let mut lbl_caption = TextLabel::new(font_size * 0.74, Vec4::new(0.84, 0.88, 0.94, 1.0));
        lbl_caption.set_text(caption);
        Self {
            rect: (0.0, 0.0, 260.0, 38.0),
            text: String::new(),
            cursor: 0,
            focused: false,
            masked,
            digits_only: false,
            max_chars,
            caption: caption.to_string(),
            lbl_caption,
            lbl_value: TextLabel::new(font_size * 0.84, Vec4::ONE),
            masked_cache: String::new(),
        }
    }

    pub fn set_caption(&mut self, caption: &str) {
        self.caption = caption.to_string();
        self.lbl_caption.set_text(caption);
    }

    pub fn set_text(&mut self, text: &str) {
        self.text = text
            .chars()
            .filter(|c| !c.is_control() && (!self.digits_only || c.is_ascii_digit()))
            .take(self.max_chars)
            .collect();
        self.cursor = self.text.chars().count();
        self.refresh_label();
    }

    pub fn set_masked(&mut self, masked: bool) {
        self.masked = masked;
        self.refresh_label();
    }

    fn refresh_label(&mut self) {
        if self.masked {
            self.masked_cache = "*".repeat(self.text.chars().count());
            self.lbl_value.set_text(&self.masked_cache);
        } else {
            self.lbl_value.set_text(&self.text);
        }
    }

    #[inline]
    fn byte_idx_at_char(s: &str, char_idx: usize) -> usize {
        s.char_indices()
            .nth(char_idx)
            .map(|(b, _)| b)
            .unwrap_or(s.len())
    }

    #[inline]
    fn display_str(&self) -> &str {
        if self.masked {
            &self.masked_cache
        } else {
            &self.text
        }
    }

    pub fn handle_char(&mut self, ch: char) -> bool {
        if !self.focused || ch.is_control() {
            return false;
        }
        if self.digits_only && !ch.is_ascii_digit() {
            return false;
        }
        if self.text.chars().count() >= self.max_chars {
            return false;
        }
        let b_idx = Self::byte_idx_at_char(&self.text, self.cursor);
        self.text.insert(b_idx, ch);
        self.cursor += 1;
        self.refresh_label();
        true
    }

    pub fn handle_backspace(&mut self) -> bool {
        if !self.focused || self.cursor == 0 {
            return false;
        }
        self.cursor -= 1;
        let b_idx = Self::byte_idx_at_char(&self.text, self.cursor);
        if b_idx < self.text.len() {
            self.text.remove(b_idx);
            self.refresh_label();
            return true;
        }
        false
    }

    pub fn handle_key(&mut self, key: KeyCode, is_ctrl: bool) -> bool {
        if !self.focused {
            return false;
        }
        let char_len = self.text.chars().count();
        self.cursor = self.cursor.min(char_len);
        match key {
            KeyCode::ArrowLeft => {
                self.cursor = self.cursor.saturating_sub(1);
                true
            }
            KeyCode::ArrowRight => {
                self.cursor = (self.cursor + 1).min(char_len);
                true
            }
            KeyCode::Home => {
                self.cursor = 0;
                true
            }
            KeyCode::End => {
                self.cursor = char_len;
                true
            }
            KeyCode::Delete => {
                if self.cursor < char_len {
                    let b_idx = Self::byte_idx_at_char(&self.text, self.cursor);
                    self.text.remove(b_idx);
                    self.refresh_label();
                }
                true
            }
            KeyCode::KeyC if is_ctrl => {
                if !self.masked {
                    if let Ok(mut cb) = arboard::Clipboard::new() {
                        let _ = cb.set_text(self.text.clone());
                    }
                }
                true
            }
            KeyCode::KeyV if is_ctrl => {
                if let Ok(mut cb) = arboard::Clipboard::new() {
                    if let Ok(paste) = cb.get_text() {
                        let avail = self.max_chars.saturating_sub(char_len);
                        let clean: String = paste
                            .chars()
                            .filter(|c| !c.is_control() && (!self.digits_only || c.is_ascii_digit()))
                            .take(avail)
                            .collect();
                        if !clean.is_empty() {
                            let b_idx = Self::byte_idx_at_char(&self.text, self.cursor);
                            self.text.insert_str(b_idx, &clean);
                            self.cursor += clean.chars().count();
                            self.refresh_label();
                        }
                    }
                }
                true
            }
            _ => false,
        }
    }

    pub fn handle_mouse_down(&mut self, mx: f32, my: f32) -> bool {
        let hit = mx >= self.rect.0
            && mx <= self.rect.0 + self.rect.2
            && my >= self.rect.1
            && my <= self.rect.1 + self.rect.3;
        if !hit {
            self.focused = false;
            return false;
        }
        let was_focused = self.focused;
        self.focused = true;
        let disp = self.display_str();
        let scroll_x = if was_focused {
            let old_caret = if self.lbl_value.text == disp {
                self.lbl_value.caret_offset_x(self.cursor)
            } else {
                measure_caret_x(disp, self.lbl_value.font_size, self.lbl_value.outline, self.cursor)
            };
            (old_caret - (self.rect.2 - 18.0)).max(0.0)
        } else {
            0.0
        };
        let local_x = mx - (self.rect.0 + 8.0 - scroll_x);
        self.cursor = if self.lbl_value.text == disp {
            self.lbl_value.char_index_at_local_x(local_x)
        } else {
            find_char_index_at_x_ex(disp, self.lbl_value.font_size, self.lbl_value.outline, local_x)
        };
        true
    }

    pub fn draw_box_bg(&self, solid: &mut BatchRenderer, mouse_pos: (f32, f32)) {
        let (mx, my) = mouse_pos;
        let hovered = mx >= self.rect.0
            && mx <= self.rect.0 + self.rect.2
            && my >= self.rect.1
            && my <= self.rect.1 + self.rect.3;
        let border = if self.focused {
            Vec4::new(0.30, 0.85, 1.0, 1.0)
        } else if hovered {
            Vec4::new(0.50, 0.75, 0.95, 0.95)
        } else {
            Vec4::new(0.34, 0.38, 0.45, 0.9)
        };
        let bg = if self.focused {
            Vec4::new(0.11, 0.15, 0.22, 0.98)
        } else {
            Vec4::new(0.14, 0.16, 0.20, 0.96)
        };
        solid.add_quad_2d(self.rect.0, self.rect.1, self.rect.2, self.rect.3, border);
        solid.add_quad_2d(
            self.rect.0 + 2.0,
            self.rect.1 + 2.0,
            self.rect.2 - 4.0,
            self.rect.3 - 4.0,
            bg,
        );
    }

    pub fn draw_text_and_caret(
        &self,
        solid: &mut BatchRenderer,
        sprite: &mut SpriteRenderer,
        win_h: f32,
        proj: Mat4,
    ) {
        if !self.lbl_caption.glyphs.is_empty() {
            let cy = self.rect.1 - (self.lbl_caption.height as f32 + 4.0);
            self.lbl_caption.draw(
                sprite,
                self.rect.0,
                cy,
                self.lbl_caption.width as f32,
                self.lbl_caption.height as f32,
                proj,
                Vec4::ONE,
            );
        }

        let disp = self.display_str();
        let caret_x = if self.lbl_value.text == disp {
            self.lbl_value.caret_offset_x(self.cursor)
        } else {
            measure_caret_x(disp, self.lbl_value.font_size, self.lbl_value.outline, self.cursor)
        };
        let scroll_x = if self.focused {
            (caret_x - (self.rect.2 - 18.0)).max(0.0)
        } else {
            0.0
        };

        if !self.lbl_value.glyphs.is_empty() {
            let ty = self.rect.1 + (self.rect.3 - self.lbl_value.height as f32) * 0.5;
            unsafe {
                gl::Enable(gl::SCISSOR_TEST);
                gl::Scissor(
                    (self.rect.0 + 3.0).round() as i32,
                    (win_h - (self.rect.1 + self.rect.3)).max(0.0).round() as i32,
                    (self.rect.2 - 6.0).max(1.0).round() as i32,
                    self.rect.3.max(1.0).round() as i32,
                );
            }
            self.lbl_value.draw(
                sprite,
                self.rect.0 + 8.0 - scroll_x,
                ty,
                self.lbl_value.width as f32,
                self.lbl_value.height as f32,
                proj,
                Vec4::ONE,
            );
            unsafe {
                gl::Disable(gl::SCISSOR_TEST);
            }
        }

        if self.focused {
            let blink_on = (std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() / 500)
                .unwrap_or(0)
                % 2)
                == 0;
            if blink_on {
                let cx = (self.rect.0 + 8.0 + caret_x - scroll_x)
                    .clamp(self.rect.0 + 4.0, self.rect.0 + self.rect.2 - 4.0);
                solid.add_quad_2d(cx, self.rect.1 + 5.0, 2.0, self.rect.3 - 10.0, Vec4::ONE);
                solid.flush(Mat4::IDENTITY, proj, 1.0);
            }
        }
    }
}

#[derive(Debug, Clone)]
pub enum AuthModalAction {
    None,
    SubmitPasswordRotation {
        old_password: String,
        new_password: String,
        auth_nonce: [u8; 32],
    },
    SubmitNewNickname {
        new_nickname: String,
        auth_nonce: [u8; 32],
    },
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthModalState {
    Hidden,
    Connecting,
    PasswordMismatch,
    NicknameIssue,
    ErrorMessage,
}

pub struct AuthPromptModal {
    pub state: AuthModalState,
    pub language: Language,
    pub font_size: f32,
    pub scale: f32,
    pub auth_nonce: [u8; 32],
    pub show_passwords: bool,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,

    pub lbl_title: TextLabel,
    pub lbl_message: TextLabel,
    message_lines: Vec<TextLabel>,
    pub field_old_pass: TextInputBox,
    pub field_new_pass: TextInputBox,
    pub field_new_nick: TextInputBox,
    pub btn_show_pass: Button,
    pub btn_apply_pass: Button,
    pub btn_apply_nick: Button,
    pub btn_cancel: Button,
}

impl AuthPromptModal {
    pub fn new(win_w: f32, win_h: f32, font_size: f32) -> Self {
        let fs = font_size * 0.78;
        let mut m = Self {
            state: AuthModalState::Hidden,
            language: Language::Ru,
            font_size,
            scale: 1.0,
            auth_nonce: [0u8; 32],
            show_passwords: false,
            x: 0.0,
            y: 0.0,
            w: 540.0,
            h: 420.0,
            lbl_title: TextLabel::new(font_size * 1.15, Vec4::new(0.45, 0.90, 1.0, 1.0)),
            lbl_message: TextLabel::new(font_size * 0.78, Vec4::new(1.0, 0.80, 0.45, 1.0)),
            message_lines: Vec::new(),
            field_old_pass: TextInputBox::new("", font_size, true, 48),
            field_new_pass: TextInputBox::new("", font_size, true, 48),
            field_new_nick: TextInputBox::new("", font_size, false, 64),
            btn_show_pass: Button::new(0.0, 0.0, 110.0, 36.0, "", fs),
            btn_apply_pass: Button::new(0.0, 0.0, 220.0, 40.0, "", fs),
            btn_apply_nick: Button::new(0.0, 0.0, 220.0, 40.0, "", fs),
            btn_cancel: Button::new(0.0, 0.0, 160.0, 40.0, "", fs),
        };
        m.set_language(Language::Ru);
        m.update_layout(win_w, win_h);
        m
    }

    pub fn set_language(&mut self, lang: Language) {
        self.language = lang;
        self.field_old_pass.set_caption(tr(lang, "NET_OLD_PASS"));
        self.field_new_pass.set_caption(tr(lang, "NET_NEW_PASS"));
        self.field_new_nick.set_caption(tr(lang, "NET_NEW_NICK"));
        self.btn_show_pass.label.set_text(tr(
            lang,
            if self.show_passwords { "PM_HIDE_PASS" } else { "PM_SHOW_PASS" },
        ));
        self.btn_apply_pass
            .label
            .set_text(tr(lang, "NET_BTN_APPLY_PASS"));
        self.btn_apply_nick
            .label
            .set_text(tr(lang, "NET_BTN_APPLY_NICK"));
        self.btn_cancel.label.set_text(tr(lang, "CANCEL"));
    }

    pub fn is_active(&self) -> bool {
        self.state != AuthModalState::Hidden
    }

    pub fn has_text_focus(&self) -> bool {
        self.is_active()
            && (self.field_old_pass.focused
                || self.field_new_pass.focused
                || self.field_new_nick.focused)
    }

    fn set_message_text(&mut self, msg: &str) {
        self.lbl_message.set_text(msg);
    }

    fn rebuild_message_lines(&mut self) {
        let msg = self.lbl_message.text.clone();
        let sc = self.scale;
        let max_w = (self.w - 44.0 * sc).max(200.0);
        let fs = self.font_size * 0.74;
        let mut lines_str: Vec<String> = Vec::new();

        for raw_line in msg.lines() {
            let trimmed = raw_line.trim();
            if trimmed.is_empty() {
                lines_str.push(String::new());
                continue;
            }
            let mut cur = String::new();
            for word in trimmed.split_whitespace() {
                let cand = if cur.is_empty() {
                    word.to_string()
                } else {
                    format!("{} {}", cur, word)
                };
                let (cw, _) = measure_text(&cand, fs);
                if cw <= max_w || cur.is_empty() {
                    cur = cand;
                } else {
                    lines_str.push(std::mem::take(&mut cur));
                    cur = word.to_string();
                }
            }
            if !cur.is_empty() {
                lines_str.push(cur);
            }
        }
        if lines_str.is_empty() && !msg.is_empty() {
            lines_str.push(msg);
        }

        while self.message_lines.len() < lines_str.len() {
            self.message_lines
                .push(TextLabel::new(fs, Vec4::new(1.0, 0.80, 0.45, 1.0)));
        }
        self.message_lines.truncate(lines_str.len());
        for (i, line) in lines_str.iter().enumerate() {
            self.message_lines[i].set_text(line);
        }
    }

    pub fn open_connecting(&mut self, server_label: &str, win_w: f32, win_h: f32) {
        self.state = AuthModalState::Connecting;
        self.lbl_title.set_text(tr(self.language, "NET_CONNECTING"));
        self.set_message_text(server_label);
        self.field_old_pass.focused = false;
        self.field_new_pass.focused = false;
        self.field_new_nick.focused = false;
        self.update_layout(win_w, win_h);
    }

    pub fn open_auth_issue(
        &mut self,
        reason: &AuthFailureReason,
        auth_nonce: [u8; 32],
        cur_nick: &str,
        win_w: f32,
        win_h: f32,
    ) {
        self.auth_nonce = auth_nonce;
        self.field_old_pass.set_text("");
        self.field_new_pass.set_text("");
        self.field_new_nick.set_text(cur_nick);

        let lang = self.language;
        match reason {
            AuthFailureReason::WrongPlayerPassword | AuthFailureReason::OldPasswordDidNotMatch => {
                self.state = AuthModalState::PasswordMismatch;
                self.lbl_title.set_text(tr(lang, "NET_AUTH_CONFLICT_TITLE"));
                let key = if matches!(reason, AuthFailureReason::OldPasswordDidNotMatch) {
                    "NET_ERR_OLD_PASS_WRONG"
                } else {
                    "NET_AUTH_CONFLICT_MSG"
                };
                self.set_message_text(&tr(lang, key).replace("{nick}", cur_nick));
                self.field_old_pass.focused = true;
                self.field_new_pass.focused = false;
                self.field_new_nick.focused = false;
            }
            AuthFailureReason::NicknameAlreadyOnline | AuthFailureReason::InvalidNickname => {
                self.state = AuthModalState::NicknameIssue;
                self.lbl_title.set_text(tr(lang, "NET_AUTH_NICK_TITLE"));
                let key = if matches!(reason, AuthFailureReason::NicknameAlreadyOnline) {
                    "NET_ERR_NICK_ONLINE"
                } else {
                    "NET_ERR_NICK_INVALID"
                };
                self.set_message_text(&tr(lang, key).replace("{nick}", cur_nick));
                self.field_old_pass.focused = false;
                self.field_new_pass.focused = false;
                self.field_new_nick.focused = true;
            }
            _ => {
                self.state = AuthModalState::ErrorMessage;
                self.lbl_title.set_text(tr(lang, "NET_CONN_ERR_TITLE"));
                self.set_message_text(tr(lang, "NET_CONN_REJECTED"));
            }
        }
        self.update_layout(win_w, win_h);
    }

    pub fn open_error(&mut self, msg: &str, win_w: f32, win_h: f32) {
        self.state = AuthModalState::ErrorMessage;
        self.lbl_title.set_text(tr(self.language, "NET_CONN_ERR_TITLE"));
        self.set_message_text(msg);
        self.field_old_pass.focused = false;
        self.field_new_pass.focused = false;
        self.field_new_nick.focused = false;
        self.update_layout(win_w, win_h);
    }

    pub fn close(&mut self) {
        self.state = AuthModalState::Hidden;
        self.field_old_pass.focused = false;
        self.field_new_pass.focused = false;
        self.field_new_nick.focused = false;
    }

    pub fn update_layout(&mut self, win_w: f32, win_h: f32) {
        self.scale = (win_h / 820.0).clamp(0.80, 1.45);
        let sc = self.scale;
        self.w = if self.state == AuthModalState::ErrorMessage {
            (720.0 * sc).min(win_w - 40.0)
        } else {
            (580.0 * sc).min(win_w - 40.0)
        };
        self.rebuild_message_lines();
        let extra_msg_h = if self.state == AuthModalState::ErrorMessage {
            (self.message_lines.len().saturating_sub(1) as f32) * (24.0 * sc)
        } else {
            0.0
        };
        self.h = match self.state {
            AuthModalState::PasswordMismatch => 475.0 * sc,
            AuthModalState::NicknameIssue => 270.0 * sc,
            AuthModalState::ErrorMessage => (205.0 * sc + extra_msg_h).min(win_h - 40.0),
            AuthModalState::Connecting => 248.0 * sc,
            _ => 210.0 * sc,
        };
        self.x = (win_w - self.w) * 0.5;
        self.y = (win_h - self.h) * 0.5;

        let pad = 22.0 * sc;
        let iw = self.w - pad * 2.0;
        let fh = 38.0 * sc;
        let x0 = self.x + pad;

        if self.state == AuthModalState::PasswordMismatch {
            let show_w = 110.0 * sc;
            self.field_old_pass.rect = (x0, self.y + 126.0 * sc, iw - show_w - 8.0 * sc, fh);
            self.btn_show_pass.x = x0 + iw - show_w;
            self.btn_show_pass.y = self.y + 126.0 * sc;
            self.btn_show_pass.w = show_w;
            self.btn_show_pass.h = fh;

            self.field_new_pass.rect = (x0, self.y + 198.0 * sc, iw, fh);
            self.btn_apply_pass.x = x0;
            self.btn_apply_pass.y = self.y + 248.0 * sc;
            self.btn_apply_pass.w = iw;
            self.btn_apply_pass.h = 38.0 * sc;

            self.field_new_nick.rect = (x0, self.y + 324.0 * sc, iw, fh);
            let half_w = (iw - 10.0 * sc) * 0.5;
            self.btn_apply_nick.x = x0;
            self.btn_apply_nick.y = self.y + 374.0 * sc;
            self.btn_apply_nick.w = half_w;
            self.btn_apply_nick.h = 38.0 * sc;

            self.btn_cancel.x = x0 + half_w + 10.0 * sc;
            self.btn_cancel.y = self.y + 374.0 * sc;
            self.btn_cancel.w = half_w;
            self.btn_cancel.h = 38.0 * sc;
        } else if self.state == AuthModalState::NicknameIssue {
            self.field_new_nick.rect = (x0, self.y + 132.0 * sc, iw, fh);
            let half_w = (iw - 10.0 * sc) * 0.5;
            self.btn_apply_nick.x = x0;
            self.btn_apply_nick.y = self.y + 190.0 * sc;
            self.btn_apply_nick.w = half_w;
            self.btn_apply_nick.h = 40.0 * sc;

            self.btn_cancel.x = x0 + half_w + 10.0 * sc;
            self.btn_cancel.y = self.y + 190.0 * sc;
            self.btn_cancel.w = half_w;
            self.btn_cancel.h = 40.0 * sc;
        } else {
            let cw = 180.0 * sc;
            self.btn_cancel.x = self.x + (self.w - cw) * 0.5;
            self.btn_cancel.y = self.y + self.h - 60.0 * sc;
            self.btn_cancel.w = cw;
            self.btn_cancel.h = 40.0 * sc;
        }
    }

    pub fn handle_char(&mut self, ch: char) -> bool {
        if !self.is_active() {
            return false;
        }
        self.field_old_pass.handle_char(ch)
            || self.field_new_pass.handle_char(ch)
            || self.field_new_nick.handle_char(ch)
    }

    pub fn handle_backspace(&mut self) -> bool {
        if !self.is_active() {
            return false;
        }
        self.field_old_pass.handle_backspace()
            || self.field_new_pass.handle_backspace()
            || self.field_new_nick.handle_backspace()
    }

    pub fn handle_key(&mut self, key: KeyCode, is_ctrl: bool) -> AuthModalAction {
        if !self.is_active() {
            return AuthModalAction::None;
        }
        if key == KeyCode::Escape {
            return AuthModalAction::Cancel;
        }
        if key == KeyCode::Tab && self.state == AuthModalState::PasswordMismatch {
            if self.field_old_pass.focused {
                self.field_old_pass.focused = false;
                self.field_new_pass.focused = true;
                self.field_new_nick.focused = false;
            } else if self.field_new_pass.focused {
                self.field_old_pass.focused = false;
                self.field_new_pass.focused = false;
                self.field_new_nick.focused = true;
            } else {
                self.field_old_pass.focused = true;
                self.field_new_pass.focused = false;
                self.field_new_nick.focused = false;
            }
            return AuthModalAction::None;
        }
        if key == KeyCode::Enter {
            if self.field_new_nick.focused {
                let nick = self.field_new_nick.text.trim().to_string();
                if !nick.is_empty() {
                    return AuthModalAction::SubmitNewNickname {
                        new_nickname: nick,
                        auth_nonce: self.auth_nonce,
                    };
                }
            } else if self.state == AuthModalState::PasswordMismatch {
                return AuthModalAction::SubmitPasswordRotation {
                    old_password: self.field_old_pass.text.clone(),
                    new_password: self.field_new_pass.text.clone(),
                    auth_nonce: self.auth_nonce,
                };
            }
            return AuthModalAction::None;
        }
        self.field_old_pass.handle_key(key, is_ctrl);
        self.field_new_pass.handle_key(key, is_ctrl);
        self.field_new_nick.handle_key(key, is_ctrl);
        AuthModalAction::None
    }

    pub fn handle_mouse_motion(&mut self, mx: f32, my: f32) {
        if !self.is_active() {
            return;
        }
        self.btn_show_pass.check_hover(mx, my);
        self.btn_apply_pass.check_hover(mx, my);
        self.btn_apply_nick.check_hover(mx, my);
        self.btn_cancel.check_hover(mx, my);
    }

    pub fn handle_mouse_up(&mut self) {
        self.btn_show_pass.handle_mouse_up();
        self.btn_apply_pass.handle_mouse_up();
        self.btn_apply_nick.handle_mouse_up();
        self.btn_cancel.handle_mouse_up();
    }

    pub fn handle_mouse_down(&mut self, mx: f32, my: f32) -> AuthModalAction {
        if !self.is_active() {
            return AuthModalAction::None;
        }
        if self.state == AuthModalState::PasswordMismatch {
            let f1 = self.field_old_pass.handle_mouse_down(mx, my);
            let f2 = self.field_new_pass.handle_mouse_down(mx, my);
            let f3 = self.field_new_nick.handle_mouse_down(mx, my);
            if f1 || f2 || f3 {
                return AuthModalAction::None;
            }
            if self.btn_show_pass.handle_mouse_down(mx, my) {
                self.show_passwords = !self.show_passwords;
                self.field_old_pass.set_masked(!self.show_passwords);
                self.field_new_pass.set_masked(!self.show_passwords);
                self.btn_show_pass.label.set_text(tr(
                    self.language,
                    if self.show_passwords { "PM_HIDE_PASS" } else { "PM_SHOW_PASS" },
                ));
                return AuthModalAction::None;
            }
            if self.btn_apply_pass.handle_mouse_down(mx, my) {
                return AuthModalAction::SubmitPasswordRotation {
                    old_password: self.field_old_pass.text.clone(),
                    new_password: self.field_new_pass.text.clone(),
                    auth_nonce: self.auth_nonce,
                };
            }
            if self.btn_apply_nick.handle_mouse_down(mx, my) {
                let nick = self.field_new_nick.text.trim().to_string();
                if !nick.is_empty() {
                    return AuthModalAction::SubmitNewNickname {
                        new_nickname: nick,
                        auth_nonce: self.auth_nonce,
                    };
                }
            }
        } else if self.state == AuthModalState::NicknameIssue {
            if self.field_new_nick.handle_mouse_down(mx, my) {
                return AuthModalAction::None;
            }
            if self.btn_apply_nick.handle_mouse_down(mx, my) {
                let nick = self.field_new_nick.text.trim().to_string();
                if !nick.is_empty() {
                    return AuthModalAction::SubmitNewNickname {
                        new_nickname: nick,
                        auth_nonce: self.auth_nonce,
                    };
                }
            }
        }

        if self.btn_cancel.handle_mouse_down(mx, my) {
            return AuthModalAction::Cancel;
        }
        AuthModalAction::None
    }

    pub fn draw(
        &mut self,
        solid: &mut BatchRenderer,
        sprite: &mut SpriteRenderer,
        win_w: f32,
        win_h: f32,
        proj: Mat4,
        mouse_pos: (f32, f32),
    ) {
        if !self.is_active() {
            return;
        }
        let sc = self.scale;
        solid.add_quad_2d(0.0, 0.0, win_w, win_h, Vec4::new(0.0, 0.0, 0.0, 0.65));
        solid.add_quad_2d(self.x, self.y, self.w, self.h, Vec4::new(0.12, 0.14, 0.19, 0.98));
        solid.add_quad_2d(self.x, self.y, self.w, 3.0, Vec4::new(0.30, 0.85, 1.0, 1.0));

        if self.state == AuthModalState::PasswordMismatch {
            self.field_old_pass.draw_box_bg(solid, mouse_pos);
            self.field_new_pass.draw_box_bg(solid, mouse_pos);
            self.field_new_nick.draw_box_bg(solid, mouse_pos);
        } else if self.state == AuthModalState::NicknameIssue {
            self.field_new_nick.draw_box_bg(solid, mouse_pos);
        } else if self.state == AuthModalState::Connecting {
            draw_spinner_2d(
                solid,
                self.x + self.w * 0.5,
                self.y + 132.0 * sc,
                19.0 * sc,
                4.2 * sc,
                ui_anim_time_sec(),
                Vec4::new(0.30, 0.85, 1.0, 1.0),
            );
        }
        solid.flush(Mat4::IDENTITY, proj, 1.0);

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
        if !self.message_lines.is_empty()
            && matches!(
                self.state,
                AuthModalState::ErrorMessage | AuthModalState::Connecting
            )
        {
            let max_w = self.w - 40.0 * sc;
            let mut cur_y = self.y + 60.0 * sc;
            sprite.vertices.clear();
            for line_lbl in &self.message_lines {
                if !line_lbl.glyphs.is_empty() {
                    let lw = line_lbl.width as f32;
                    let lh = line_lbl.height as f32;
                    let ratio = (max_w / lw.max(1.0)).min(1.0);
                    let dw = lw * ratio;
                    let dh = lh * ratio;
                    line_lbl.queue_to_sprite_renderer(
                        sprite,
                        self.x + (self.w - dw) * 0.5,
                        cur_y,
                        dw,
                        dh,
                        Vec4::ONE,
                    );
                }
                cur_y += 24.0 * sc;
            }
            flush_text_batch(sprite, proj);
        } else if !self.lbl_message.glyphs.is_empty() {
            let max_w = self.w - 36.0 * sc;
            let lw = self.lbl_message.width as f32;
            let lh = self.lbl_message.height as f32;
            let ratio = (max_w / lw.max(1.0)).min(1.0);
            let dw = lw * ratio;
            let dh = lh * ratio;
            self.lbl_message.draw(
                sprite,
                self.x + (self.w - dw) * 0.5,
                self.y + 62.0 * sc,
                dw,
                dh,
                proj,
                Vec4::ONE,
            );
        }

        if self.state == AuthModalState::PasswordMismatch {
            self.field_old_pass.draw_text_and_caret(solid, sprite, win_h, proj);
            self.field_new_pass.draw_text_and_caret(solid, sprite, win_h, proj);
            self.field_new_nick.draw_text_and_caret(solid, sprite, win_h, proj);
            self.btn_show_pass.draw(solid, sprite, proj);
            self.btn_apply_pass.draw(solid, sprite, proj);
            self.btn_apply_nick.draw(solid, sprite, proj);
        } else if self.state == AuthModalState::NicknameIssue {
            self.field_new_nick.draw_text_and_caret(solid, sprite, win_h, proj);
            self.btn_apply_nick.draw(solid, sprite, proj);
        }
        self.btn_cancel.draw(solid, sprite, proj);
    }
}