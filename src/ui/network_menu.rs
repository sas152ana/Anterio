use crossbeam_channel::{unbounded, Receiver, Sender};
use glam::{Mat4, Vec4};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use winit::keyboard::KeyCode;

use crate::i18n::{tr, Language};
use crate::net::address::{
    detect_local_lan_ip, fetch_public_ip_blocking, SavedServerEntry, ServerConnectionKind,
    ServerListStore, SERVERS_LIST_PATH,
};
use crate::net::crypto::derive_server_password_verifier;
use crate::net::eos_service::{
    format_room_code_display, normalize_room_code, EosAvailability, EosRoomInfo,
    EosRoomVisibility, EosService,
};
use crate::net::protocol::{PlayerRole, RemotePlayerInfo, ServerPingInfo, DEFAULT_SERVER_PORT};
use crate::net::transport::{
    ping_eos_room_blocking, ping_server_blocking, ServerTransportDiag,
};
use crate::render::{flush_text_batch, measure_text, BatchRenderer, SpriteRenderer, TextLabel};
use crate::ui::net_widgets::TextInputBox;
use crate::ui::widgets::{draw_spinner_2d, ui_anim_time_sec};
use crate::ui::Button;

#[derive(Debug, Clone)]
pub enum ServerPingState {
    Checking,
    Online { rtt_ms: u16, info: ServerPingInfo },
    Offline,
}

#[derive(Debug, Clone)]
pub enum MultiplayerMenuAction {
    None,
    Connect {
        address: String,
        password_verifier: [u8; 32],
        display_name: String,
    },
    ConnectEosRoom {
        room_code: String,
        host_puid: Option<String>,
        password_verifier: [u8; 32],
        display_name: String,
    },
    Back,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MpMenuTab {
    Saved,
    EpicRooms,
}

struct ServerRowView {
    lbl_name: TextLabel,
    lbl_addr: TextLabel,
    lbl_status: TextLabel,
}

pub struct MultiplayerMenu {
    pub language: Language,
    pub font_size: f32,
    pub win_w: f32,
    pub win_h: f32,
    pub scale: f32,
    pub active_tab: MpMenuTab,
    pub btn_tab_saved: Button,
    pub btn_tab_eos: Button,

    pub store: ServerListStore,
    pub selected_idx: Option<usize>,
    pub scroll_offset: usize,
    pub max_visible_rows: usize,
    pub ping_states: Vec<ServerPingState>,
    ping_tx: Sender<(usize, u64, Result<(ServerPingInfo, u16), String>)>,
    ping_rx: Receiver<(usize, u64, Result<(ServerPingInfo, u16), String>)>,
    ping_epoch: u64,

    pub eos_rooms: Vec<EosRoomInfo>,
    pub eos_selected_idx: Option<usize>,
    pub eos_scroll_offset: usize,
    pub eos_searching: bool,
    pub eos_status_err: String,
    eos_search_tx: Sender<(u64, Result<Vec<EosRoomInfo>, String>)>,
    eos_search_rx: Receiver<(u64, Result<Vec<EosRoomInfo>, String>)>,
    eos_search_epoch: u64,
    eos_row_views: Vec<ServerRowView>,
    pub field_quick_code: TextInputBox,
    pub field_quick_pass: TextInputBox,
    pub btn_quick_join: Button,
    pub lbl_eos_info: TextLabel,

    pub editing_form: bool,
    pub edit_index: Option<usize>,
    pub form_kind: ServerConnectionKind,
    pub show_pass: bool,
    pub field_name: TextInputBox,
    pub field_addr: TextInputBox,
    pub field_pass: TextInputBox,
    pub btn_form_kind: Button,
    pub btn_show_pass: Button,
    pub btn_form_save: Button,
    pub btn_form_cancel: Button,
    pub form_error: String,
    pub lbl_form_title: TextLabel,
    pub lbl_form_error: TextLabel,

    pub lbl_title: TextLabel,
    pub lbl_addr_hint: TextLabel,
    row_views: Vec<ServerRowView>,
    list_rect: (f32, f32, f32, f32),
    row_rects: Vec<(f32, f32, f32, f32)>,

    pub btn_connect: Button,
    pub btn_add: Button,
    pub btn_edit: Button,
    pub btn_delete: Button,
    pub btn_refresh: Button,
    pub btn_back: Button,

    last_click_time: Instant,
    last_click_idx: Option<usize>,
}

impl MultiplayerMenu {
    pub fn new(win_w: f32, win_h: f32, font_size: f32) -> Self {
        let store = ServerListStore::load_from_file(SERVERS_LIST_PATH);
        let (ping_tx, ping_rx) = unbounded();
        let (eos_search_tx, eos_search_rx) = unbounded();
        let fs = font_size * 0.78;
        let lang = Language::Ru;

        let mut menu = Self {
            language: lang,
            font_size,
            win_w,
            win_h,
            scale: 1.0,
            active_tab: MpMenuTab::Saved,
            btn_tab_saved: Button::new(0.0, 0.0, 200.0, 38.0, "", fs),
            btn_tab_eos: Button::new(0.0, 0.0, 200.0, 38.0, "", fs),
            ping_states: vec![ServerPingState::Checking; store.servers.len()],
            store,
            selected_idx: None,
            scroll_offset: 0,
            max_visible_rows: 6,
            ping_tx,
            ping_rx,
            ping_epoch: 1,
            eos_rooms: Vec::new(),
            eos_selected_idx: None,
            eos_scroll_offset: 0,
            eos_searching: false,
            eos_status_err: String::new(),
            eos_search_tx,
            eos_search_rx,
            eos_search_epoch: 1,
            eos_row_views: Vec::new(),
            field_quick_code: TextInputBox::new("", font_size, false, 16),
            field_quick_pass: TextInputBox::new("", font_size, true, 48),
            btn_quick_join: Button::new(0.0, 0.0, 160.0, 38.0, "", fs),
            lbl_eos_info: TextLabel::new(font_size * 0.74, Vec4::new(0.78, 0.85, 0.94, 1.0)),
            editing_form: false,
            edit_index: None,
            form_kind: ServerConnectionKind::DirectUdp,
            show_pass: false,
            field_name: TextInputBox::new("", font_size, false, 48),
            field_addr: TextInputBox::new("", font_size, false, 128),
            field_pass: TextInputBox::new("", font_size, true, 48),
            btn_form_kind: Button::new(0.0, 0.0, 240.0, 36.0, "", fs),
            btn_show_pass: Button::new(0.0, 0.0, 100.0, 38.0, "", fs),
            btn_form_save: Button::new(0.0, 0.0, 180.0, 42.0, "", fs),
            btn_form_cancel: Button::new(0.0, 0.0, 180.0, 42.0, "", fs),
            form_error: String::new(),
            lbl_form_title: TextLabel::new(font_size * 1.15, Vec4::new(0.45, 0.90, 1.0, 1.0)),
            lbl_form_error: TextLabel::new(font_size * 0.75, Vec4::new(1.0, 0.35, 0.35, 1.0)),
            lbl_title: TextLabel::new(font_size * 1.6, Vec4::ONE),
            lbl_addr_hint: TextLabel::new(font_size * 0.68, Vec4::new(0.70, 0.78, 0.86, 1.0)),
            row_views: Vec::new(),
            list_rect: (0.0, 0.0, 600.0, 360.0),
            row_rects: Vec::new(),
            btn_connect: Button::new(0.0, 0.0, 160.0, 42.0, "", fs),
            btn_add: Button::new(0.0, 0.0, 140.0, 42.0, "", fs),
            btn_edit: Button::new(0.0, 0.0, 140.0, 42.0, "", fs),
            btn_delete: Button::new(0.0, 0.0, 140.0, 42.0, "", fs),
            btn_refresh: Button::new(0.0, 0.0, 140.0, 42.0, "", fs),
            btn_back: Button::new(0.0, 0.0, 140.0, 42.0, "", fs),
            last_click_time: Instant::now(),
            last_click_idx: None,
        };
        menu.set_language(lang);
        menu.update_layout(win_w, win_h);
        menu.sync_rows();
        menu
    }

    pub fn set_language(&mut self, lang: Language) {
        self.language = lang;
        self.lbl_title.set_text(tr(lang, "NET_MENU_TITLE"));
        self.btn_tab_saved.label.set_text(tr(lang, "NET_TAB_SAVED"));
        self.btn_tab_eos.label.set_text(tr(lang, "NET_TAB_EOS"));
        self.field_quick_code.set_caption(tr(lang, "NET_FLD_ROOM_CODE"));
        self.field_quick_pass.set_caption(tr(lang, "NET_FLD_SRV_PASS"));
        self.btn_quick_join.label.set_text(tr(lang, "NET_BTN_JOIN_CODE"));
        self.field_name.set_caption(tr(lang, "NET_FLD_NAME"));
        self.sync_form_kind_labels();
        self.field_pass.set_caption(tr(lang, "NET_FLD_SRV_PASS"));
        self.btn_show_pass.label.set_text(tr(
            lang,
            if self.show_pass { "PM_HIDE_PASS" } else { "PM_SHOW_PASS" },
        ));
        self.btn_form_save.label.set_text(tr(lang, "NET_BTN_SAVE"));
        self.btn_form_cancel.label.set_text(tr(lang, "CANCEL"));
        self.btn_connect.label.set_text(tr(lang, "NET_BTN_CONNECT"));
        self.btn_add.label.set_text(tr(lang, "NET_BTN_ADD"));
        self.btn_edit.label.set_text(tr(lang, "NET_BTN_EDIT"));
        self.btn_delete.label.set_text(tr(lang, "NET_BTN_DELETE"));
        self.btn_refresh.label.set_text(tr(lang, "NET_BTN_REFRESH"));
        self.btn_back.label.set_text(tr(lang, "NET_BTN_BACK"));
        self.sync_rows();
        self.sync_eos_rows();
    }

    fn sync_form_kind_labels(&mut self) {
        let lang = self.language;
        match self.form_kind {
            ServerConnectionKind::DirectUdp => {
                self.btn_form_kind.label.set_text(tr(lang, "NET_KIND_UDP"));
                self.field_addr.set_caption(tr(lang, "NET_FLD_ADDR"));
                self.lbl_addr_hint.set_text(tr(lang, "NET_ADDR_HINT"));
            }
            ServerConnectionKind::EosRoom => {
                self.btn_form_kind.label.set_text(tr(lang, "NET_KIND_EOS"));
                self.field_addr.set_caption(tr(lang, "NET_FLD_ROOM_CODE"));
                self.lbl_addr_hint.set_text(tr(lang, "NET_CODE_HINT"));
            }
        }
    }

    pub fn open(&mut self, win_w: f32, win_h: f32) {
        self.editing_form = false;
        self.edit_index = None;
        self.form_error.clear();
        self.eos_status_err.clear();
        self.field_quick_code.focused = false;
        self.field_quick_pass.focused = false;
        self.update_layout(win_w, win_h);
        if self.selected_idx.is_none() && !self.store.servers.is_empty() {
            self.selected_idx = Some(0);
        }
        self.refresh_all_pings();
        if self.active_tab == MpMenuTab::EpicRooms {
            self.refresh_eos_rooms();
        }
    }

    pub fn refresh_all_pings(&mut self) {
        self.ping_epoch = self.ping_epoch.wrapping_add(1);
        let epoch = self.ping_epoch;
        self.ping_states = vec![ServerPingState::Checking; self.store.servers.len()];
        self.sync_rows();

        for (idx, srv) in self.store.servers.iter().enumerate() {
            let addr = srv.address.clone();
            let is_eos = srv.is_eos();
            let tx = self.ping_tx.clone();
            std::thread::spawn(move || {
                let res = if is_eos {
                    ping_eos_room_blocking(&addr, Duration::from_millis(2500)).map(|(room, rtt)| {
                        (
                            ServerPingInfo {
                                server_name: room.server_name,
                                protocol_version: room.protocol_version,
                                players_online: room.players_online,
                                max_players: room.max_players,
                                creative_mode: room.creative_mode,
                                has_password: room.has_password,
                                client_nonce: 0,
                            },
                            rtt,
                        )
                    })
                } else {
                    ping_server_blocking(&addr, Duration::from_millis(900))
                };
                let _ = tx.send((idx, epoch, res));
            });
        }
    }

    pub fn refresh_eos_rooms(&mut self) {
        self.eos_search_epoch = self.eos_search_epoch.wrapping_add(1);
        let epoch = self.eos_search_epoch;
        self.eos_searching = true;
        self.eos_status_err.clear();
        let _ = EosService::global().ensure_started();
        self.sync_eos_rows();

        let tx = self.eos_search_tx.clone();
        std::thread::spawn(move || {
            let res = EosService::global().search_public_rooms_blocking(Duration::from_secs(8));
            let _ = tx.send((epoch, res));
        });
    }

    pub fn poll_pings(&mut self) {
        let mut changed = false;
        while let Ok((idx, epoch, res)) = self.ping_rx.try_recv() {
            if epoch != self.ping_epoch || idx >= self.ping_states.len() {
                continue;
            }
            self.ping_states[idx] = match res {
                Ok((info, rtt_ms)) => ServerPingState::Online { rtt_ms, info },
                Err(_) => ServerPingState::Offline,
            };
            changed = true;
        }
        if changed {
            self.sync_rows();
        }

        let mut eos_changed = false;
        while let Ok((epoch, res)) = self.eos_search_rx.try_recv() {
            if epoch != self.eos_search_epoch {
                continue;
            }
            self.eos_searching = false;
            match res {
                Ok(rooms) => {
                    self.eos_rooms = rooms;
                    self.eos_status_err.clear();
                    self.eos_selected_idx = if self.eos_rooms.is_empty() {
                        None
                    } else {
                        Some(0)
                    };
                }
                Err(e) => {
                    self.eos_rooms.clear();
                    self.eos_selected_idx = None;
                    self.eos_status_err = e;
                }
            }
            eos_changed = true;
        }
        if eos_changed {
            self.sync_eos_rows();
        }
    }

    fn sync_rows(&mut self) {
        let n = self.store.servers.len();
        let fs = self.font_size;
        while self.row_views.len() < n {
            self.row_views.push(ServerRowView {
                lbl_name: TextLabel::new(fs * 0.84, Vec4::ONE),
                lbl_addr: TextLabel::new(fs * 0.72, Vec4::new(0.70, 0.76, 0.84, 1.0)),
                lbl_status: TextLabel::new(fs * 0.72, Vec4::ONE),
            });
        }
        self.row_views.truncate(n);
        for (i, srv) in self.store.servers.iter().enumerate() {
            let rv = &mut self.row_views[i];
            let tag = if srv.is_eos() { "[EPIC]" } else { "[UDP]" };
            rv.lbl_name.set_text(&format!("{}  {}", tag, srv.name));
            let addr_disp = if srv.is_eos() {
                format_room_code_display(&srv.address)
            } else {
                srv.address.clone()
            };
            rv.lbl_addr.set_text(&addr_disp);
            let (st_txt, st_col) = match self.ping_states.get(i) {
                Some(ServerPingState::Online { rtt_ms, info }) => {
                    let ping_part = if *rtt_ms > 0 {
                        format!("{} ms  |  ", rtt_ms)
                    } else {
                        "EOS  |  ".to_string()
                    };
                    (
                        format!("{}{}/{}", ping_part, info.players_online, info.max_players),
                        Vec4::new(0.35, 0.95, 0.45, 1.0),
                    )
                }
                Some(ServerPingState::Offline) => (
                    tr(self.language, "NET_OFFLINE").to_string(),
                    Vec4::new(0.95, 0.35, 0.35, 1.0),
                ),
                _ => (
                    tr(self.language, "NET_CHECKING").to_string(),
                    Vec4::new(0.95, 0.82, 0.30, 1.0),
                ),
            };
            rv.lbl_status.set_text_and_color(&st_txt, st_col);
        }
    }

    fn sync_eos_rows(&mut self) {
        let n = self.eos_rooms.len();
        let fs = self.font_size;
        while self.eos_row_views.len() < n {
            self.eos_row_views.push(ServerRowView {
                lbl_name: TextLabel::new(fs * 0.84, Vec4::ONE),
                lbl_addr: TextLabel::new(fs * 0.72, Vec4::new(0.70, 0.76, 0.84, 1.0)),
                lbl_status: TextLabel::new(fs * 0.72, Vec4::new(0.35, 0.95, 0.45, 1.0)),
            });
        }
        self.eos_row_views.truncate(n);

        for (i, room) in self.eos_rooms.iter().enumerate() {
            let rv = &mut self.eos_row_views[i];
            let lock_tag = if room.has_password { "[PASS] " } else { "" };
            rv.lbl_name
                .set_text(&format!("{}{}", lock_tag, room.server_name));
            let mode_lbl = tr(
                self.language,
                if room.creative_mode {
                    "MODE_NAME_CREATIVE"
                } else {
                    "MODE_NAME_ADVENTURE"
                },
            );
            rv.lbl_addr.set_text(&format!(
                "{}: {}   |   {}",
                tr(self.language, "NET_EOS_ROOM_CODE"),
                format_room_code_display(&room.room_code),
                mode_lbl
            ));
            rv.lbl_status.set_text_and_color(
                &format!("{}/{}", room.players_online, room.max_players),
                Vec4::new(0.35, 0.95, 0.45, 1.0),
            );
        }

        let info_txt = if !self.eos_status_err.is_empty() {
            tr(self.language, "NET_EOS_STATUS_ERR").replace("{err}", &self.eos_status_err)
        } else if self.eos_searching {
            tr(self.language, "NET_CHECKING").to_string()
        } else if self.eos_rooms.is_empty() {
            tr(self.language, "NET_EOS_EMPTY").to_string()
        } else {
            match EosService::global().availability() {
                EosAvailability::Ready { .. } => {
                    tr(self.language, "NET_EOS_STATUS_READY").to_string()
                }
                EosAvailability::Unavailable(e) => {
                    tr(self.language, "NET_EOS_STATUS_ERR").replace("{err}", &e)
                }
                _ => tr(self.language, "NET_EOS_STATUS_CONNECTING").to_string(),
            }
        };
        let col = if !self.eos_status_err.is_empty() {
            Vec4::new(1.0, 0.40, 0.35, 1.0)
        } else {
            Vec4::new(0.65, 0.88, 1.0, 1.0)
        };
        self.lbl_eos_info.set_text_and_color(&info_txt, col);
    }

    pub fn update_layout(&mut self, win_w: f32, win_h: f32) {
        self.win_w = win_w;
        self.win_h = win_h;
        self.scale = (win_h / 820.0).clamp(0.78, 1.45);
        let sc = self.scale;
        let list_w = (760.0 * sc).min(win_w - 60.0);
        let list_x = (win_w - list_w) * 0.5;

        let tab_gap = 12.0 * sc;
        let tab_w = (list_w - tab_gap) * 0.5;
        let tab_y = 84.0 * sc;
        let tab_h = 36.0 * sc;
        self.btn_tab_saved.x = list_x;
        self.btn_tab_saved.y = tab_y;
        self.btn_tab_saved.w = tab_w;
        self.btn_tab_saved.h = tab_h;

        self.btn_tab_eos.x = list_x + tab_w + tab_gap;
        self.btn_tab_eos.y = tab_y;
        self.btn_tab_eos.w = tab_w;
        self.btn_tab_eos.h = tab_h;

        let list_y = if self.active_tab == MpMenuTab::EpicRooms {
            210.0 * sc
        } else {
            136.0 * sc
        };

        let qy = 152.0 * sc;
        let qh = 38.0 * sc;
        let q_btn_w = 180.0 * sc;
        let q_gap = 10.0 * sc;
        let q_fld_w = (list_w - q_btn_w - q_gap * 2.0) * 0.5;
        self.field_quick_code.rect = (list_x, qy, q_fld_w, qh);
        self.field_quick_pass.rect = (list_x + q_fld_w + q_gap, qy, q_fld_w, qh);
        self.btn_quick_join.x = list_x + (q_fld_w + q_gap) * 2.0;
        self.btn_quick_join.y = qy;
        self.btn_quick_join.w = q_btn_w;
        self.btn_quick_join.h = qh;

        let row_h = 54.0 * sc;
        let row_gap = 8.0 * sc;
        let bottom_reserve = if self.active_tab == MpMenuTab::EpicRooms {
            152.0 * sc
        } else {
            136.0 * sc
        };
        self.max_visible_rows = ((win_h - list_y - bottom_reserve) / (row_h + row_gap))
            .floor()
            .clamp(3.0, 8.0) as usize;
        let list_h = self.max_visible_rows as f32 * (row_h + row_gap) - row_gap;
        self.list_rect = (list_x, list_y, list_w, list_h);

        self.row_rects.clear();
        let sb_pad = 14.0 * sc;
        for i in 0..self.max_visible_rows {
            let ry = list_y + i as f32 * (row_h + row_gap);
            self.row_rects.push((list_x, ry, list_w - sb_pad, row_h));
        }

        let bot_y1 = (list_y + list_h + 24.0 * sc).min(win_h - 116.0 * sc);
        let bot_y2 = bot_y1 + 50.0 * sc;
        let gap = 12.0 * sc;
        let bw3 = (list_w - gap * 2.0) / 3.0;
        let bh = 42.0 * sc;

        if self.active_tab == MpMenuTab::EpicRooms {
            let e_y = (list_y + list_h + 36.0 * sc).min(win_h - 68.0 * sc);
            self.btn_connect.x = list_x;
            self.btn_connect.y = e_y;
            self.btn_connect.w = bw3;
            self.btn_connect.h = bh;

            self.btn_refresh.x = list_x + bw3 + gap;
            self.btn_refresh.y = e_y;
            self.btn_refresh.w = bw3;
            self.btn_refresh.h = bh;

            self.btn_back.x = list_x + (bw3 + gap) * 2.0;
            self.btn_back.y = e_y;
            self.btn_back.w = bw3;
            self.btn_back.h = bh;
        } else {
            for (i, b) in [
                &mut self.btn_connect,
                &mut self.btn_add,
                &mut self.btn_edit,
            ]
            .into_iter()
            .enumerate()
            {
                b.x = list_x + i as f32 * (bw3 + gap);
                b.y = bot_y1;
                b.w = bw3;
                b.h = bh;
            }
            for (i, b) in [
                &mut self.btn_delete,
                &mut self.btn_refresh,
                &mut self.btn_back,
            ]
            .into_iter()
            .enumerate()
            {
                b.x = list_x + i as f32 * (bw3 + gap);
                b.y = bot_y2;
                b.w = bw3;
                b.h = bh;
            }
        }

        // Form modal layout
        let fw = (560.0 * sc).min(win_w - 40.0);
        let fh = 445.0 * sc;
        let fx = (win_w - fw) * 0.5;
        let fy = (win_h - fh) * 0.5;
        let pad = 22.0 * sc;
        let iw = fw - pad * 2.0;
        let ih = 38.0 * sc;
        let show_w = 110.0 * sc;

        self.btn_form_kind.x = fx + pad;
        self.btn_form_kind.y = fy + 58.0 * sc;
        self.btn_form_kind.w = iw;
        self.btn_form_kind.h = 36.0 * sc;

        self.field_name.rect = (fx + pad, fy + 128.0 * sc, iw, ih);
        self.field_addr.rect = (fx + pad, fy + 202.0 * sc, iw, ih);
        self.field_pass.rect = (fx + pad, fy + 298.0 * sc, iw - show_w - 8.0 * sc, ih);
        self.btn_show_pass.x = fx + pad + iw - show_w;
        self.btn_show_pass.y = fy + 298.0 * sc;
        self.btn_show_pass.w = show_w;
        self.btn_show_pass.h = ih;

        let half_w = (iw - 12.0 * sc) * 0.5;
        self.btn_form_save.x = fx + pad;
        self.btn_form_save.y = fy + fh - 56.0 * sc;
        self.btn_form_save.w = half_w;
        self.btn_form_save.h = 40.0 * sc;

        self.btn_form_cancel.x = fx + pad + half_w + 12.0 * sc;
        self.btn_form_cancel.y = fy + fh - 56.0 * sc;
        self.btn_form_cancel.w = half_w;
        self.btn_form_cancel.h = 40.0 * sc;
    }

    pub fn has_text_focus(&self) -> bool {
        if self.editing_form {
            return self.field_name.focused || self.field_addr.focused || self.field_pass.focused;
        }
        self.active_tab == MpMenuTab::EpicRooms
            && (self.field_quick_code.focused || self.field_quick_pass.focused)
    }

    fn open_form(&mut self, edit_idx: Option<usize>) {
        self.editing_form = true;
        self.edit_index = edit_idx;
        self.form_error.clear();
        if let Some(i) = edit_idx {
            self.lbl_form_title
                .set_text(tr(self.language, "NET_FORM_EDIT_TITLE"));
            if let Some(srv) = self.store.servers.get(i) {
                self.form_kind = srv.kind;
                self.field_name.set_text(&srv.name);
                self.field_addr.set_text(&srv.address);
                self.field_pass.set_text("");
            }
        } else {
            self.lbl_form_title
                .set_text(tr(self.language, "NET_FORM_ADD_TITLE"));
            self.form_kind = ServerConnectionKind::DirectUdp;
            self.field_name.set_text("");
            self.field_addr.set_text("");
            self.field_pass.set_text("");
        }
        self.sync_form_kind_labels();
        self.field_name.focused = true;
        self.field_addr.focused = false;
        self.field_pass.focused = false;
    }

    fn save_form(&mut self) -> bool {
        let name = self.field_name.text.trim().to_string();
        let raw_addr = self.field_addr.text.trim().to_string();
        let pass = self.field_pass.text.clone();
        let addr = if self.form_kind == ServerConnectionKind::EosRoom {
            normalize_room_code(&raw_addr)
        } else {
            raw_addr
        };
        if addr.is_empty() {
            let err_key = if self.form_kind == ServerConnectionKind::EosRoom {
                "NET_ERR_NEED_ROOM_CODE"
            } else {
                "NET_ERR_NEED_ADDR"
            };
            self.form_error = tr(self.language, err_key).to_string();
            self.lbl_form_error.set_text(&self.form_error);
            return false;
        }
        let disp_name = if name.is_empty() {
            if self.form_kind == ServerConnectionKind::EosRoom {
                format_room_code_display(&addr)
            } else {
                addr.clone()
            }
        } else {
            name
        };

        if let Some(idx) = self.edit_index {
            if let Some(srv) = self.store.servers.get_mut(idx) {
                srv.name = disp_name;
                srv.address = addr;
                srv.kind = self.form_kind;
                if !pass.is_empty() {
                    srv.set_password(&pass);
                } else if srv.password_verifier().is_none() {
                    self.form_error = tr(self.language, "NET_ERR_NEED_PASS").to_string();
                    self.lbl_form_error.set_text(&self.form_error);
                    return false;
                }
            }
            self.selected_idx = Some(idx);
        } else {
            if pass.is_empty() {
                self.form_error = tr(self.language, "NET_ERR_NEED_PASS").to_string();
                self.lbl_form_error.set_text(&self.form_error);
                return false;
            }
            let entry = if self.form_kind == ServerConnectionKind::EosRoom {
                SavedServerEntry::new_eos(disp_name, addr, &pass)
            } else {
                SavedServerEntry::new(disp_name, addr, &pass)
            };
            self.store.servers.push(entry);
            self.selected_idx = Some(self.store.servers.len() - 1);
        }
        let _ = self.store.save_to_file(SERVERS_LIST_PATH);
        self.editing_form = false;
        self.refresh_all_pings();
        true
    }

    pub fn handle_char(&mut self, ch: char) -> bool {
        if self.editing_form {
            return self.field_name.handle_char(ch)
                || self.field_addr.handle_char(ch)
                || self.field_pass.handle_char(ch);
        }
        if self.active_tab == MpMenuTab::EpicRooms {
            return self.field_quick_code.handle_char(ch) || self.field_quick_pass.handle_char(ch);
        }
        false
    }

    pub fn handle_backspace(&mut self) -> bool {
        if self.editing_form {
            return self.field_name.handle_backspace()
                || self.field_addr.handle_backspace()
                || self.field_pass.handle_backspace();
        }
        if self.active_tab == MpMenuTab::EpicRooms {
            return self.field_quick_code.handle_backspace()
                || self.field_quick_pass.handle_backspace();
        }
        false
    }

    pub fn handle_key(&mut self, key: KeyCode, is_ctrl: bool) -> MultiplayerMenuAction {
        if self.editing_form {
            if key == KeyCode::Escape {
                self.editing_form = false;
                return MultiplayerMenuAction::None;
            }
            if key == KeyCode::Tab {
                if self.field_name.focused {
                    self.field_name.focused = false;
                    self.field_addr.focused = true;
                    self.field_pass.focused = false;
                } else if self.field_addr.focused {
                    self.field_name.focused = false;
                    self.field_addr.focused = false;
                    self.field_pass.focused = true;
                } else {
                    self.field_name.focused = true;
                    self.field_addr.focused = false;
                    self.field_pass.focused = false;
                }
                return MultiplayerMenuAction::None;
            }
            if key == KeyCode::Enter {
                self.save_form();
                return MultiplayerMenuAction::None;
            }
            self.field_name.handle_key(key, is_ctrl);
            self.field_addr.handle_key(key, is_ctrl);
            self.field_pass.handle_key(key, is_ctrl);
            return MultiplayerMenuAction::None;
        }

        if self.active_tab == MpMenuTab::EpicRooms {
            if key == KeyCode::Tab
                && (self.field_quick_code.focused || self.field_quick_pass.focused)
            {
                let c_foc = self.field_quick_code.focused;
                self.field_quick_code.focused = !c_foc;
                self.field_quick_pass.focused = c_foc;
                return MultiplayerMenuAction::None;
            }
            self.field_quick_code.handle_key(key, is_ctrl);
            self.field_quick_pass.handle_key(key, is_ctrl);
        }

        if key == KeyCode::Escape {
            return MultiplayerMenuAction::Back;
        }
        if key == KeyCode::Enter {
            if self.active_tab == MpMenuTab::EpicRooms {
                return self.try_connect_eos_tab();
            }
            return self.try_connect_selected();
        }
        MultiplayerMenuAction::None
    }

    fn try_connect_selected(&self) -> MultiplayerMenuAction {
        if let Some(idx) = self.selected_idx {
            if let Some(srv) = self.store.servers.get(idx) {
                if let Some(ver) = srv.password_verifier() {
                    if srv.is_eos() {
                        return MultiplayerMenuAction::ConnectEosRoom {
                            room_code: srv.address.clone(),
                            host_puid: None,
                            password_verifier: ver,
                            display_name: srv.name.clone(),
                        };
                    }
                    return MultiplayerMenuAction::Connect {
                        address: srv.address.clone(),
                        password_verifier: ver,
                        display_name: srv.name.clone(),
                    };
                }
            }
        }
        MultiplayerMenuAction::None
    }

    fn try_connect_eos_tab(&mut self) -> MultiplayerMenuAction {
        let code = normalize_room_code(&self.field_quick_code.text);
        let pass = self.field_quick_pass.text.clone();
        if !code.is_empty() {
            if pass.is_empty() {
                self.eos_status_err = tr(self.language, "NET_ERR_NEED_PASS").to_string();
                self.field_quick_code.focused = false;
                self.field_quick_pass.focused = true;
                self.sync_eos_rows();
                return MultiplayerMenuAction::None;
            }
            let matched = self.eos_rooms.iter().find(|r| r.room_code == code);
            let disp = matched
                .map(|r| r.server_name.clone())
                .unwrap_or_else(|| format_room_code_display(&code));
            let host_puid = matched.map(|r| r.host_puid.clone());
            return MultiplayerMenuAction::ConnectEosRoom {
                room_code: code,
                host_puid,
                password_verifier: derive_server_password_verifier(&pass),
                display_name: disp,
            };
        }
        if let Some(idx) = self.eos_selected_idx {
            if let Some(room) = self.eos_rooms.get(idx).cloned() {
                if room.has_password && pass.is_empty() {
                    self.eos_status_err = tr(self.language, "NET_ERR_NEED_PASS").to_string();
                    self.field_quick_code.focused = false;
                    self.field_quick_pass.focused = true;
                    self.sync_eos_rows();
                    return MultiplayerMenuAction::None;
                }
                return MultiplayerMenuAction::ConnectEosRoom {
                    room_code: room.room_code,
                    host_puid: Some(room.host_puid),
                    password_verifier: derive_server_password_verifier(&pass),
                    display_name: room.server_name,
                };
            }
        }
        self.eos_status_err = tr(self.language, "NET_ERR_NEED_ROOM_CODE").to_string();
        self.sync_eos_rows();
        MultiplayerMenuAction::None
    }

    pub fn handle_scroll(&mut self, y_delta: f32) {
        if self.editing_form {
            return;
        }
        if self.active_tab == MpMenuTab::EpicRooms {
            let max_s = self.eos_rooms.len().saturating_sub(self.max_visible_rows);
            if y_delta > 0.0 {
                self.eos_scroll_offset = self.eos_scroll_offset.saturating_sub(1);
            } else if y_delta < 0.0 {
                self.eos_scroll_offset = (self.eos_scroll_offset + 1).min(max_s);
            }
            return;
        }
        let max_s = self.store.servers.len().saturating_sub(self.max_visible_rows);
        if y_delta > 0.0 {
            self.scroll_offset = self.scroll_offset.saturating_sub(1);
        } else if y_delta < 0.0 {
            self.scroll_offset = (self.scroll_offset + 1).min(max_s);
        }
    }

    pub fn handle_mouse_motion(&mut self, mx: f32, my: f32) {
        if self.editing_form {
            self.btn_form_kind.check_hover(mx, my);
            self.btn_show_pass.check_hover(mx, my);
            self.btn_form_save.check_hover(mx, my);
            self.btn_form_cancel.check_hover(mx, my);
        } else {
            self.btn_tab_saved.check_hover(mx, my);
            self.btn_tab_eos.check_hover(mx, my);
            if self.active_tab == MpMenuTab::EpicRooms {
                self.btn_quick_join.check_hover(mx, my);
            }
            self.btn_connect.check_hover(mx, my);
            self.btn_add.check_hover(mx, my);
            self.btn_edit.check_hover(mx, my);
            self.btn_delete.check_hover(mx, my);
            self.btn_refresh.check_hover(mx, my);
            self.btn_back.check_hover(mx, my);
        }
    }

    pub fn handle_mouse_up(&mut self) {
        self.btn_tab_saved.handle_mouse_up();
        self.btn_tab_eos.handle_mouse_up();
        self.btn_quick_join.handle_mouse_up();
        self.btn_form_kind.handle_mouse_up();
        self.btn_show_pass.handle_mouse_up();
        self.btn_form_save.handle_mouse_up();
        self.btn_form_cancel.handle_mouse_up();
        self.btn_connect.handle_mouse_up();
        self.btn_add.handle_mouse_up();
        self.btn_edit.handle_mouse_up();
        self.btn_delete.handle_mouse_up();
        self.btn_refresh.handle_mouse_up();
        self.btn_back.handle_mouse_up();
    }

    pub fn handle_mouse_down(&mut self, mx: f32, my: f32) -> MultiplayerMenuAction {
        if self.editing_form {
            let f1 = self.field_name.handle_mouse_down(mx, my);
            let f2 = self.field_addr.handle_mouse_down(mx, my);
            let f3 = self.field_pass.handle_mouse_down(mx, my);
            if f1 || f2 || f3 {
                return MultiplayerMenuAction::None;
            }
            if self.btn_form_kind.handle_mouse_down(mx, my) {
                self.form_kind = match self.form_kind {
                    ServerConnectionKind::DirectUdp => ServerConnectionKind::EosRoom,
                    ServerConnectionKind::EosRoom => ServerConnectionKind::DirectUdp,
                };
                self.sync_form_kind_labels();
                return MultiplayerMenuAction::None;
            }
            if self.btn_show_pass.handle_mouse_down(mx, my) {
                self.show_pass = !self.show_pass;
                self.field_pass.set_masked(!self.show_pass);
                self.btn_show_pass.label.set_text(tr(
                    self.language,
                    if self.show_pass { "PM_HIDE_PASS" } else { "PM_SHOW_PASS" },
                ));
                return MultiplayerMenuAction::None;
            }
            if self.btn_form_save.handle_mouse_down(mx, my) {
                self.save_form();
                return MultiplayerMenuAction::None;
            }
            if self.btn_form_cancel.handle_mouse_down(mx, my) {
                self.editing_form = false;
                return MultiplayerMenuAction::None;
            }
            return MultiplayerMenuAction::None;
        }

        if self.btn_tab_saved.handle_mouse_down(mx, my) {
            if self.active_tab != MpMenuTab::Saved {
                self.active_tab = MpMenuTab::Saved;
                self.field_quick_code.focused = false;
                self.field_quick_pass.focused = false;
                self.update_layout(self.win_w, self.win_h);
            }
            return MultiplayerMenuAction::None;
        }
        if self.btn_tab_eos.handle_mouse_down(mx, my) {
            if self.active_tab != MpMenuTab::EpicRooms {
                self.active_tab = MpMenuTab::EpicRooms;
                self.update_layout(self.win_w, self.win_h);
                self.refresh_eos_rooms();
            }
            return MultiplayerMenuAction::None;
        }

        if self.active_tab == MpMenuTab::EpicRooms {
            let f_code = self.field_quick_code.handle_mouse_down(mx, my);
            let f_pass = self.field_quick_pass.handle_mouse_down(mx, my);
            if f_code || f_pass {
                return MultiplayerMenuAction::None;
            }
            if self.btn_quick_join.handle_mouse_down(mx, my) {
                return self.try_connect_eos_tab();
            }

            for (vis_i, &(rx, ry, rw, rh)) in self.row_rects.iter().enumerate() {
                let item_idx = self.eos_scroll_offset + vis_i;
                if item_idx >= self.eos_rooms.len() {
                    break;
                }
                if mx >= rx && mx <= rx + rw && my >= ry && my <= ry + rh {
                    self.eos_selected_idx = Some(item_idx);
                    self.field_quick_code
                        .set_text(&format_room_code_display(&self.eos_rooms[item_idx].room_code));
                    let now = Instant::now();
                    let is_double = self.last_click_idx == Some(10000 + item_idx)
                        && now.duration_since(self.last_click_time).as_millis() < 380;
                    self.last_click_time = now;
                    self.last_click_idx = Some(10000 + item_idx);
                    if is_double {
                        return self.try_connect_eos_tab();
                    }
                    return MultiplayerMenuAction::None;
                }
            }

            if self.btn_connect.handle_mouse_down(mx, my) {
                return self.try_connect_eos_tab();
            }
            if self.btn_refresh.handle_mouse_down(mx, my) {
                self.refresh_eos_rooms();
                return MultiplayerMenuAction::None;
            }
            if self.btn_back.handle_mouse_down(mx, my) {
                return MultiplayerMenuAction::Back;
            }
            return MultiplayerMenuAction::None;
        }

        for (vis_i, &(rx, ry, rw, rh)) in self.row_rects.iter().enumerate() {
            let item_idx = self.scroll_offset + vis_i;
            if item_idx >= self.store.servers.len() {
                break;
            }
            if mx >= rx && mx <= rx + rw && my >= ry && my <= ry + rh {
                self.selected_idx = Some(item_idx);
                let now = Instant::now();
                let is_double = self.last_click_idx == Some(item_idx)
                    && now.duration_since(self.last_click_time).as_millis() < 380;
                self.last_click_time = now;
                self.last_click_idx = Some(item_idx);
                if is_double {
                    return self.try_connect_selected();
                }
                return MultiplayerMenuAction::None;
            }
        }

        if self.btn_connect.handle_mouse_down(mx, my) {
            return self.try_connect_selected();
        }
        if self.btn_add.handle_mouse_down(mx, my) {
            self.open_form(None);
            return MultiplayerMenuAction::None;
        }
        if self.btn_edit.handle_mouse_down(mx, my) {
            if let Some(idx) = self.selected_idx {
                if idx < self.store.servers.len() {
                    self.open_form(Some(idx));
                }
            }
            return MultiplayerMenuAction::None;
        }
        if self.btn_delete.handle_mouse_down(mx, my) {
            if let Some(idx) = self.selected_idx {
                if idx < self.store.servers.len() {
                    self.store.servers.remove(idx);
                    let _ = self.store.save_to_file(SERVERS_LIST_PATH);
                    self.selected_idx = if self.store.servers.is_empty() {
                        None
                    } else {
                        Some(idx.min(self.store.servers.len() - 1))
                    };
                    self.refresh_all_pings();
                }
            }
            return MultiplayerMenuAction::None;
        }
        if self.btn_refresh.handle_mouse_down(mx, my) {
            self.refresh_all_pings();
            return MultiplayerMenuAction::None;
        }
        if self.btn_back.handle_mouse_down(mx, my) {
            return MultiplayerMenuAction::Back;
        }
        MultiplayerMenuAction::None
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
        self.poll_pings();
        let sc = self.scale;
        let (mx, my) = mouse_pos;

        solid.add_quad_2d(0.0, 0.0, win_w, win_h, Vec4::new(0.0, 0.0, 0.0, 0.78));
        solid.add_quad_2d(
            self.list_rect.0 - 8.0 * sc,
            self.list_rect.1 - 8.0 * sc,
            self.list_rect.2 + 16.0 * sc,
            self.list_rect.3 + 16.0 * sc,
            Vec4::new(0.10, 0.11, 0.14, 0.88),
        );

        let t_now = ui_anim_time_sec();
        let vis_cnt = self.row_rects.len();
        if self.active_tab == MpMenuTab::EpicRooms {
            self.field_quick_code.draw_box_bg(solid, mouse_pos);
            self.field_quick_pass.draw_box_bg(solid, mouse_pos);
            if self.eos_rooms.is_empty() && self.eos_searching {
                draw_spinner_2d(
                    solid,
                    self.list_rect.0 + self.list_rect.2 * 0.5,
                    self.list_rect.1 + self.list_rect.3 * 0.32,
                    16.0 * sc,
                    3.5 * sc,
                    t_now,
                    Vec4::new(0.35, 0.88, 1.0, 1.0),
                );
            }

            for vis_i in 0..vis_cnt {
                let item_idx = self.eos_scroll_offset + vis_i;
                if item_idx >= self.eos_rooms.len() {
                    break;
                }
                let (rx, ry, rw, rh) = self.row_rects[vis_i];
                let selected = self.eos_selected_idx == Some(item_idx);
                let hovered = mx >= rx && mx <= rx + rw && my >= ry && my <= ry + rh;
                let border = if selected {
                    Vec4::new(0.30, 0.88, 1.0, 1.0)
                } else if hovered {
                    Vec4::new(0.55, 0.78, 0.95, 0.95)
                } else {
                    Vec4::new(0.28, 0.31, 0.37, 0.85)
                };
                let bg = if selected {
                    Vec4::new(0.15, 0.30, 0.45, 0.96)
                } else if hovered {
                    Vec4::new(0.20, 0.24, 0.30, 0.94)
                } else {
                    Vec4::new(0.15, 0.16, 0.20, 0.92)
                };
                solid.add_quad_2d(rx, ry, rw, rh, border);
                solid.add_quad_2d(rx + 2.0, ry + 2.0, rw - 4.0, rh - 4.0, bg);
                let dot_sz = 14.0 * sc;
                solid.add_quad_2d(
                    rx + 14.0 * sc,
                    ry + (rh - dot_sz) * 0.5,
                    dot_sz,
                    dot_sz,
                    Vec4::new(0.22, 0.95, 0.45, 1.0),
                );
            }
            if self.eos_rooms.len() > vis_cnt && vis_cnt > 0 {
                let sb_x = self.list_rect.0 + self.list_rect.2 - 6.0 * sc;
                let sb_y = self.list_rect.1;
                let sb_h = self.list_rect.3;
                solid.add_quad_2d(sb_x, sb_y, 5.0 * sc, sb_h, Vec4::new(0.2, 0.22, 0.26, 0.8));
                let ratio = (vis_cnt as f32 / self.eos_rooms.len() as f32).clamp(0.15, 1.0);
                let th = sb_h * ratio;
                let max_s = (self.eos_rooms.len() - vis_cnt).max(1) as f32;
                let ty = sb_y + (sb_h - th) * (self.eos_scroll_offset as f32 / max_s);
                solid.add_quad_2d(sb_x, ty, 5.0 * sc, th, Vec4::new(0.4, 0.8, 1.0, 0.9));
            }
        } else {
            for vis_i in 0..vis_cnt {
                let item_idx = self.scroll_offset + vis_i;
                if item_idx >= self.store.servers.len() {
                    break;
                }
                let (rx, ry, rw, rh) = self.row_rects[vis_i];
                let selected = self.selected_idx == Some(item_idx);
                let hovered = mx >= rx && mx <= rx + rw && my >= ry && my <= ry + rh;
                let border = if selected {
                    Vec4::new(0.30, 0.88, 1.0, 1.0)
                } else if hovered {
                    Vec4::new(0.55, 0.78, 0.95, 0.95)
                } else {
                    Vec4::new(0.28, 0.31, 0.37, 0.85)
                };
                let bg = if selected {
                    Vec4::new(0.15, 0.30, 0.45, 0.96)
                } else if hovered {
                    Vec4::new(0.20, 0.24, 0.30, 0.94)
                } else {
                    Vec4::new(0.15, 0.16, 0.20, 0.92)
                };
                solid.add_quad_2d(rx, ry, rw, rh, border);
                solid.add_quad_2d(rx + 2.0, ry + 2.0, rw - 4.0, rh - 4.0, bg);

                let dot_sz = 14.0 * sc;
                let dot_x = rx + 14.0 * sc;
                let dot_y = ry + (rh - dot_sz) * 0.5;
                match self.ping_states.get(item_idx) {
                    Some(ServerPingState::Online { .. }) => {
                        solid.add_quad_2d(dot_x, dot_y, dot_sz, dot_sz, Vec4::new(0.22, 0.95, 0.38, 1.0));
                    }
                    Some(ServerPingState::Offline) => {
                        solid.add_quad_2d(dot_x, dot_y, dot_sz, dot_sz, Vec4::new(0.95, 0.24, 0.24, 1.0));
                    }
                    _ => {
                        draw_spinner_2d(
                            solid,
                            dot_x + dot_sz * 0.5,
                            dot_y + dot_sz * 0.5,
                            dot_sz * 0.55,
                            2.5 * sc,
                            t_now,
                            Vec4::new(0.95, 0.82, 0.28, 1.0),
                        );
                    }
                }
            }

            if self.store.servers.len() > vis_cnt && vis_cnt > 0 {
                let sb_x = self.list_rect.0 + self.list_rect.2 - 6.0 * sc;
                let sb_y = self.list_rect.1;
                let sb_h = self.list_rect.3;
                solid.add_quad_2d(sb_x, sb_y, 5.0 * sc, sb_h, Vec4::new(0.2, 0.22, 0.26, 0.8));
                let ratio = (vis_cnt as f32 / self.store.servers.len() as f32).clamp(0.15, 1.0);
                let th = sb_h * ratio;
                let max_s = (self.store.servers.len() - vis_cnt).max(1) as f32;
                let ty = sb_y + (sb_h - th) * (self.scroll_offset as f32 / max_s);
                solid.add_quad_2d(sb_x, ty, 5.0 * sc, th, Vec4::new(0.4, 0.8, 1.0, 0.9));
            }
        }

        solid.flush(Mat4::IDENTITY, proj, 1.0);

        if !self.lbl_title.glyphs.is_empty() {
            let tw = self.lbl_title.width as f32;
            self.lbl_title.draw(
                sprite,
                (win_w - tw) * 0.5,
                22.0 * sc,
                tw,
                self.lbl_title.height as f32,
                proj,
                Vec4::ONE,
            );
        }

        self.btn_tab_saved.draw(solid, sprite, proj);
        self.btn_tab_eos.draw(solid, sprite, proj);

        if self.active_tab == MpMenuTab::EpicRooms {
            self.field_quick_code.draw_text_and_caret(solid, sprite, win_h, proj);
            self.field_quick_pass.draw_text_and_caret(solid, sprite, win_h, proj);
            self.btn_quick_join.draw(solid, sprite, proj);

            if self.eos_rooms.is_empty() && !self.lbl_eos_info.glyphs.is_empty() {
                let iw = self.lbl_eos_info.width as f32;
                let max_w = self.list_rect.2 - 24.0 * sc;
                let r = (max_w / iw.max(1.0)).min(1.0);
                self.lbl_eos_info.draw(
                    sprite,
                    self.list_rect.0 + (self.list_rect.2 - iw * r) * 0.5,
                    self.list_rect.1 + self.list_rect.3 * 0.45,
                    iw * r,
                    self.lbl_eos_info.height as f32 * r,
                    proj,
                    Vec4::ONE,
                );
            } else if !self.eos_status_err.is_empty() && !self.lbl_eos_info.glyphs.is_empty() {
                let iw = self.lbl_eos_info.width as f32;
                let max_w = self.list_rect.2 - 24.0 * sc;
                let r = (max_w / iw.max(1.0)).min(1.0);
                self.lbl_eos_info.draw(
                    sprite,
                    self.list_rect.0 + (self.list_rect.2 - iw * r) * 0.5,
                    self.list_rect.1 + self.list_rect.3 + 4.0 * sc,
                    iw * r,
                    self.lbl_eos_info.height as f32 * r,
                    proj,
                    Vec4::ONE,
                );
            }

            sprite.vertices.clear();
            for vis_i in 0..vis_cnt {
                let item_idx = self.eos_scroll_offset + vis_i;
                if item_idx >= self.eos_row_views.len() {
                    break;
                }
                let (rx, ry, rw, rh) = self.row_rects[vis_i];
                let rv = &self.eos_row_views[item_idx];
                let text_x = rx + 40.0 * sc;
                let sw = rv.lbl_status.width as f32;
                let status_reserve = if rv.lbl_status.glyphs.is_empty() {
                    14.0 * sc
                } else {
                    sw + 28.0 * sc
                };
                let max_left_w = (rx + rw - status_reserve - text_x).max(60.0 * sc);
                if !rv.lbl_name.glyphs.is_empty() {
                    let nw = rv.lbl_name.width as f32;
                    let nh = rv.lbl_name.height as f32;
                    let nr = (max_left_w / nw.max(1.0)).min(1.0);
                    rv.lbl_name.queue_to_sprite_renderer(
                        sprite,
                        text_x,
                        ry + 6.0 * sc,
                        nw * nr,
                        nh * nr,
                        Vec4::ONE,
                    );
                }
                if !rv.lbl_addr.glyphs.is_empty() {
                    let aw = rv.lbl_addr.width as f32;
                    let ah = rv.lbl_addr.height as f32;
                    let ar = (max_left_w / aw.max(1.0)).min(1.0);
                    rv.lbl_addr.queue_to_sprite_renderer(
                        sprite,
                        text_x,
                        ry + rh - ah * ar - 6.0 * sc,
                        aw * ar,
                        ah * ar,
                        Vec4::ONE,
                    );
                }
                if !rv.lbl_status.glyphs.is_empty() {
                    let sh = rv.lbl_status.height as f32;
                    rv.lbl_status.queue_to_sprite_renderer(
                        sprite,
                        rx + rw - sw - 14.0 * sc,
                        ry + (rh - sh) * 0.5,
                        sw,
                        sh,
                        Vec4::ONE,
                    );
                }
            }
            flush_text_batch(sprite, proj);

            self.btn_connect.draw(solid, sprite, proj);
            self.btn_refresh.draw(solid, sprite, proj);
            self.btn_back.draw(solid, sprite, proj);
        } else {
            sprite.vertices.clear();
            for vis_i in 0..vis_cnt {
                let item_idx = self.scroll_offset + vis_i;
                if item_idx >= self.row_views.len() {
                    break;
                }
                let (rx, ry, rw, rh) = self.row_rects[vis_i];
                let rv = &self.row_views[item_idx];
                let text_x = rx + 40.0 * sc;
                let sw = rv.lbl_status.width as f32;
                let status_reserve = if rv.lbl_status.glyphs.is_empty() {
                    14.0 * sc
                } else {
                    sw + 28.0 * sc
                };
                let max_left_w = (rx + rw - status_reserve - text_x).max(60.0 * sc);
                if !rv.lbl_name.glyphs.is_empty() {
                    let nw = rv.lbl_name.width as f32;
                    let nh = rv.lbl_name.height as f32;
                    let nr = (max_left_w / nw.max(1.0)).min(1.0);
                    rv.lbl_name.queue_to_sprite_renderer(
                        sprite,
                        text_x,
                        ry + 6.0 * sc,
                        nw * nr,
                        nh * nr,
                        Vec4::ONE,
                    );
                }
                if !rv.lbl_addr.glyphs.is_empty() {
                    let aw = rv.lbl_addr.width as f32;
                    let ah = rv.lbl_addr.height as f32;
                    let ar = (max_left_w / aw.max(1.0)).min(1.0);
                    rv.lbl_addr.queue_to_sprite_renderer(
                        sprite,
                        text_x,
                        ry + rh - ah * ar - 6.0 * sc,
                        aw * ar,
                        ah * ar,
                        Vec4::ONE,
                    );
                }
                if !rv.lbl_status.glyphs.is_empty() {
                    let sh = rv.lbl_status.height as f32;
                    rv.lbl_status.queue_to_sprite_renderer(
                        sprite,
                        rx + rw - sw - 14.0 * sc,
                        ry + (rh - sh) * 0.5,
                        sw,
                        sh,
                        Vec4::ONE,
                    );
                }
            }
            flush_text_batch(sprite, proj);

            self.btn_connect.draw(solid, sprite, proj);
            self.btn_add.draw(solid, sprite, proj);
            self.btn_edit.draw(solid, sprite, proj);
            self.btn_delete.draw(solid, sprite, proj);
            self.btn_refresh.draw(solid, sprite, proj);
            self.btn_back.draw(solid, sprite, proj);
        }

        if self.editing_form {
            let fw = (560.0 * sc).min(win_w - 40.0);
            let fh = 445.0 * sc;
            let fx = (win_w - fw) * 0.5;
            let fy = (win_h - fh) * 0.5;
            solid.add_quad_2d(0.0, 0.0, win_w, win_h, Vec4::new(0.0, 0.0, 0.0, 0.65));
            solid.add_quad_2d(fx, fy, fw, fh, Vec4::new(0.12, 0.14, 0.19, 0.98));
            solid.add_quad_2d(fx, fy, fw, 3.0, Vec4::new(0.30, 0.85, 1.0, 1.0));

            self.field_name.draw_box_bg(solid, mouse_pos);
            self.field_addr.draw_box_bg(solid, mouse_pos);
            self.field_pass.draw_box_bg(solid, mouse_pos);
            solid.flush(Mat4::IDENTITY, proj, 1.0);

            if !self.lbl_form_title.glyphs.is_empty() {
                let tw = self.lbl_form_title.width as f32;
                self.lbl_form_title.draw(
                    sprite,
                    fx + (fw - tw) * 0.5,
                    fy + 16.0 * sc,
                    tw,
                    self.lbl_form_title.height as f32,
                    proj,
                    Vec4::ONE,
                );
            }
            if !self.lbl_addr_hint.glyphs.is_empty() {
                let hw = self.lbl_addr_hint.width as f32;
                let hh = self.lbl_addr_hint.height as f32;
                let max_w = fw - 44.0 * sc;
                let r = (max_w / hw.max(1.0)).min(1.0);
                self.lbl_addr_hint.draw(
                    sprite,
                    self.field_addr.rect.0,
                    self.field_addr.rect.1 + self.field_addr.rect.3 + 4.0 * sc,
                    hw * r,
                    hh * r,
                    proj,
                    Vec4::ONE,
                );
            }
            if !self.form_error.is_empty() && !self.lbl_form_error.glyphs.is_empty() {
                let ew = self.lbl_form_error.width as f32;
                self.lbl_form_error.draw(
                    sprite,
                    fx + (fw - ew) * 0.5,
                    fy + fh - 90.0 * sc,
                    ew,
                    self.lbl_form_error.height as f32,
                    proj,
                    Vec4::ONE,
                );
            }

            self.btn_form_kind.draw(solid, sprite, proj);
            self.field_name.draw_text_and_caret(solid, sprite, win_h, proj);
            self.field_addr.draw_text_and_caret(solid, sprite, win_h, proj);
            self.field_pass.draw_text_and_caret(solid, sprite, win_h, proj);
            self.btn_show_pass.draw(solid, sprite, proj);
            self.btn_form_save.draw(solid, sprite, proj);
            self.btn_form_cancel.draw(solid, sprite, proj);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostTransportMode {
    Lan,
    Wan,
    EosRelay,
}

#[derive(Debug, Clone)]
pub enum NetworkServerAction {
    None,
    StartServer {
        mode: HostTransportMode,
        lan_ip: String,
        port: u16,
        server_name: String,
        password: String,
        eos_visibility: EosRoomVisibility,
        eos_force_relays: bool,
    },
    StopOrDisconnect,
    ToggleCreativeMode,
    SetAdmin {
        target_client_id: u64,
        make_admin: bool,
    },
    KickPlayer {
        target_client_id: u64,
    },
    DownloadWorld,
    Back,
}

struct PlayerRowView {
    client_id: u64,
    role: PlayerRole,
    raw_nickname: String,
    subspace: u8,
    lbl_name: TextLabel,
    lbl_role: TextLabel,
    lbl_ping: TextLabel,
    lbl_admin_btn: TextLabel,
    lbl_kick_btn: TextLabel,
}

pub struct NetworkServerMenu {
    pub language: Language,
    pub font_size: f32,
    pub win_w: f32,
    pub win_h: f32,
    pub scale: f32,
    pub in_multiplayer_layout: bool,
    pub active_is_host: bool,
    pub last_show_admin_btns: bool,

    pub host_mode: HostTransportMode,
    pub eos_visibility: EosRoomVisibility,
    pub eos_force_relays: bool,
    pub active_eos_room_code: Option<String>,
    pub active_server_port: Option<u16>,
    pub active_host_mode: Option<HostTransportMode>,
    pub active_remote_addr: Option<String>,
    pub lan_ip: String,
    pub wan_ip: Option<String>,
    wan_ip_tx: Sender<Option<String>>,
    wan_ip_rx: Receiver<Option<String>>,
    wan_fetch_started: bool,

    pub show_pass: bool,
    pub field_name: TextInputBox,
    pub field_pass: TextInputBox,
    pub field_port: TextInputBox,
    pub btn_show_pass: Button,
    pub btn_net_mode: Button,
    pub btn_eos_visibility: Button,
    pub btn_eos_relay: Button,
    pub btn_copy_code: Button,
    pub btn_start_server: Button,

    pub btn_mode_toggle: Button,
    pub btn_download_world: Button,
    pub btn_stop_or_disconnect: Button,
    pub btn_back: Button,

    pub lbl_title: TextLabel,
    pub lbl_ips: TextLabel,
    pub lbl_net_diag: TextLabel,
    pub lbl_port_hint: TextLabel,
    pub lbl_eos_status: TextLabel,
    pub lbl_mode_readonly: TextLabel,
    pub lbl_error: TextLabel,
    pub lbl_players_hdr: TextLabel,
    pub error_text: String,
    pub code_copied_until: Option<Instant>,

    pub scroll_offset: usize,
    pub max_visible_rows: usize,
    player_rows: Vec<PlayerRowView>,
    pub list_rect: (f32, f32, f32, f32),
    row_rects: Vec<(f32, f32, f32, f32)>,
    admin_btn_rects: Vec<(f32, f32, f32, f32)>,
    kick_btn_rects: Vec<(f32, f32, f32, f32)>,
}

impl NetworkServerMenu {
    pub fn new(win_w: f32, win_h: f32, font_size: f32) -> Self {
        let (wan_ip_tx, wan_ip_rx) = unbounded();
        let fs = font_size * 0.78;
        let lang = Language::Ru;
        let mut field_port = TextInputBox::new("", font_size, false, 5);
        field_port.digits_only = true;
        field_port.set_text(&DEFAULT_SERVER_PORT.to_string());

        let mut menu = Self {
            language: lang,
            font_size,
            win_w,
            win_h,
            scale: 1.0,
            in_multiplayer_layout: false,
            active_is_host: false,
            last_show_admin_btns: true,
            host_mode: HostTransportMode::Lan,
            eos_visibility: EosRoomVisibility::Public,
            eos_force_relays: false,
            active_eos_room_code: None,
            active_server_port: None,
            active_host_mode: None,
            active_remote_addr: None,
            lan_ip: detect_local_lan_ip(),
            wan_ip: None,
            wan_ip_tx,
            wan_ip_rx,
            wan_fetch_started: false,
            show_pass: false,
            field_name: TextInputBox::new("", font_size, false, 48),
            field_pass: TextInputBox::new("", font_size, true, 48),
            field_port,
            btn_show_pass: Button::new(0.0, 0.0, 100.0, 38.0, "", fs),
            btn_net_mode: Button::new(0.0, 0.0, 360.0, 40.0, "", fs),
            btn_eos_visibility: Button::new(0.0, 0.0, 360.0, 38.0, "", fs),
            btn_eos_relay: Button::new(0.0, 0.0, 360.0, 38.0, "", fs),
            btn_copy_code: Button::new(0.0, 0.0, 190.0, 34.0, "", fs * 0.90),
            btn_start_server: Button::new(0.0, 0.0, 240.0, 44.0, "", fs),
            btn_mode_toggle: Button::new(0.0, 0.0, 420.0, 40.0, "", fs),
            btn_download_world: Button::new(0.0, 0.0, 220.0, 42.0, "", fs),
            btn_stop_or_disconnect: Button::new(0.0, 0.0, 220.0, 42.0, "", fs),
            btn_back: Button::new(0.0, 0.0, 180.0, 42.0, "", fs),
            lbl_title: TextLabel::new(font_size * 1.45, Vec4::ONE),
            lbl_ips: TextLabel::new(font_size * 0.80, Vec4::new(0.60, 0.90, 1.0, 1.0)),
            lbl_net_diag: TextLabel::new(font_size * 0.68, Vec4::new(0.75, 0.85, 0.92, 1.0)),
            lbl_port_hint: TextLabel::new(font_size * 0.68, Vec4::new(0.75, 0.80, 0.86, 1.0)),
            lbl_eos_status: TextLabel::new(font_size * 0.72, Vec4::new(0.55, 0.92, 1.0, 1.0)),
            lbl_mode_readonly: TextLabel::new(font_size * 0.85, Vec4::new(0.55, 0.92, 1.0, 1.0)),
            lbl_error: TextLabel::new(font_size * 0.78, Vec4::new(1.0, 0.35, 0.35, 1.0)),
            lbl_players_hdr: TextLabel::new(font_size * 0.85, Vec4::new(0.85, 0.92, 1.0, 1.0)),
            error_text: String::new(),
            code_copied_until: None,
            scroll_offset: 0,
            max_visible_rows: 7,
            player_rows: Vec::new(),
            list_rect: (0.0, 0.0, 600.0, 320.0),
            row_rects: Vec::new(),
            admin_btn_rects: Vec::new(),
            kick_btn_rects: Vec::new(),
        };
        menu.set_language(lang);
        menu.update_layout(win_w, win_h);
        menu
    }

    pub fn set_language(&mut self, lang: Language) {
        self.language = lang;
        self.field_name.set_caption(tr(lang, "NET_FLD_SRV_NAME"));
        self.field_pass.set_caption(tr(lang, "NET_FLD_SRV_PASS"));
        self.field_port.set_caption(tr(lang, "NET_PORT"));
        self.btn_show_pass.label.set_text(tr(
            lang,
            if self.show_pass { "PM_HIDE_PASS" } else { "PM_SHOW_PASS" },
        ));
        self.sync_mode_buttons();
        self.btn_copy_code
            .label
            .set_text(tr(lang, "NET_EOS_COPY_CODE"));
        self.btn_start_server.label.set_text(tr(lang, "NET_HOST_START"));
        self.btn_download_world
            .label
            .set_text(tr(lang, "NET_DOWNLOAD_WORLD"));
        self.btn_back.label.set_text(tr(lang, "NET_BTN_BACK"));
        self.refresh_ip_label();
    }

    fn sync_mode_buttons(&mut self) {
        let lang = self.language;
        let mode_key = match self.host_mode {
            HostTransportMode::Lan => "NET_MODE_LAN",
            HostTransportMode::Wan => "NET_MODE_WAN",
            HostTransportMode::EosRelay => "NET_MODE_EOS",
        };
        self.btn_net_mode.label.set_text(tr(lang, mode_key));
        self.btn_eos_visibility.label.set_text(tr(
            lang,
            match self.eos_visibility {
                EosRoomVisibility::Public => "NET_EOS_VIS_PUBLIC",
                EosRoomVisibility::CodeOnly => "NET_EOS_VIS_CODE",
            },
        ));
        self.btn_eos_relay.label.set_text(tr(
            lang,
            if self.eos_force_relays {
                "NET_EOS_RELAY_FORCE"
            } else {
                "NET_EOS_RELAY_ALLOW"
            },
        ));
        self.lbl_port_hint.set_text(tr(
            lang,
            if self.host_mode == HostTransportMode::EosRelay {
                "NET_EOS_HINT"
            } else {
                "NET_PORT_HINT"
            },
        ));
    }

    pub fn open(
        &mut self,
        win_w: f32,
        win_h: f32,
        in_multiplayer: bool,
        is_host: bool,
        creative_mode: bool,
        default_name: &str,
        active_eos_room_code: Option<String>,
    ) {
        self.error_text.clear();
        self.active_eos_room_code = active_eos_room_code;
        if !in_multiplayer {
            self.active_server_port = None;
            self.active_host_mode = None;
            self.active_remote_addr = None;
        }
        self.lan_ip = detect_local_lan_ip();
        if !self.wan_fetch_started {
            self.wan_fetch_started = true;
            let tx = self.wan_ip_tx.clone();
            std::thread::spawn(move || {
                let ip = fetch_public_ip_blocking();
                let _ = tx.send(ip);
            });
        }
        if !in_multiplayer {
            let rnd_port = if self.field_port.text.trim().is_empty() {
                DEFAULT_SERVER_PORT
            } else {
                self.field_port.text.trim().parse::<u16>().unwrap_or(DEFAULT_SERVER_PORT)
            };
            self.field_port.set_text(&rnd_port.to_string());
            if self.field_name.text.trim().is_empty() {
                let clean = if default_name.trim().is_empty() {
                    "Anterio World"
                } else {
                    default_name.trim()
                };
                self.field_name.set_text(clean);
            }
            self.field_name.focused = false;
            self.field_pass.focused = true;
            self.field_port.focused = false;
        } else {
            self.field_name.focused = false;
            self.field_pass.focused = false;
            self.field_port.focused = false;
        }
        self.sync_mode_buttons();
        self.sync_runtime_labels(in_multiplayer, is_host, creative_mode);
        self.update_layout(win_w, win_h);
    }

    pub fn set_active_network_info(
        &mut self,
        is_host: bool,
        eos_room_code: Option<String>,
        server_port: Option<u16>,
        host_mode: Option<HostTransportMode>,
        remote_addr: Option<String>,
    ) {
        self.active_is_host = is_host;
        self.active_eos_room_code = eos_room_code;
        self.active_server_port = server_port;
        self.active_host_mode = host_mode;
        self.active_remote_addr = remote_addr;
        if !is_host {
            self.lbl_net_diag.set_text("");
        }
        self.refresh_ip_label();
    }

    pub fn update_diag(&mut self, diag: Option<&ServerTransportDiag>) {
        let Some(d) = diag else {
            self.lbl_net_diag.set_text("");
            return;
        };
        if !self.in_multiplayer_layout || !self.active_is_host || d.is_eos {
            self.lbl_net_diag.set_text("");
            return;
        }
        let is_lan_only = self.active_host_mode == Some(HostTransportMode::Lan);
        let peer_info = match (&d.last_remote_peer, d.last_rx_at) {
            (Some(peer), Some(at)) => {
                let secs = at.elapsed().as_secs();
                tr(self.language, "NET_DIAG_LAST_PEER")
                    .replace("{peer}", peer)
                    .replace("{secs}", &secs.to_string())
            }
            _ => tr(self.language, "NET_DIAG_NO_UDP").to_string(),
        };
        let mode_warn = if is_lan_only {
            tr(self.language, "NET_DIAG_LAN_ONLY")
        } else {
            "WAN"
        };
        let txt = tr(self.language, "NET_DIAG_SOCKET_FMT")
            .replace("{bind}", &d.bind_addr.to_string())
            .replace("{mode}", mode_warn)
            .replace("{rx}", &d.udp_rx_packets.to_string())
            .replace("{hello}", &d.hello_packets.to_string())
            .replace("{ping}", &d.ping_packets.to_string())
            .replace("{peer}", &peer_info);
        let col = if is_lan_only {
            Vec4::new(1.0, 0.78, 0.28, 1.0)
        } else if d.udp_rx_packets > 0 {
            Vec4::new(0.45, 0.95, 0.55, 1.0)
        } else {
            Vec4::new(0.75, 0.84, 0.92, 1.0)
        };
        self.lbl_net_diag.set_text_and_color(&txt, col);
    }

    pub fn sync_runtime_labels(&mut self, in_multiplayer: bool, is_host: bool, creative_mode: bool) {
        let layout_changed = self.in_multiplayer_layout != in_multiplayer;
        self.in_multiplayer_layout = in_multiplayer;
        self.active_is_host = is_host;
        let lang = self.language;
        self.lbl_title.set_text(tr(
            lang,
            if in_multiplayer {
                "NET_ACTIVE_SRV_TITLE"
            } else {
                "NET_SRV_SETUP_TITLE"
            },
        ));
        self.btn_mode_toggle.label.set_text(tr(
            lang,
            if creative_mode {
                "NET_MODE_TOGGLE_CREATIVE"
            } else {
                "NET_MODE_TOGGLE_ADVENTURE"
            },
        ));
        self.lbl_mode_readonly.set_text(tr(
            lang,
            if creative_mode {
                "NET_WORLD_MODE_CREATIVE"
            } else {
                "NET_WORLD_MODE_ADVENTURE"
            },
        ));
        self.btn_stop_or_disconnect.label.set_text(tr(
            lang,
            if is_host {
                "NET_HOST_STOP"
            } else {
                "NET_DISCONNECT"
            },
        ));
        if layout_changed {
            self.update_layout(self.win_w, self.win_h);
        }
        self.refresh_ip_label();
    }

    pub fn poll_background_ip(&mut self) {
        while let Ok(ip_opt) = self.wan_ip_rx.try_recv() {
            if ip_opt.is_some() {
                self.wan_ip = ip_opt;
                self.refresh_ip_label();
            }
        }
        if !self.in_multiplayer_layout && self.host_mode == HostTransportMode::EosRelay {
            let (txt, col) = match EosService::global().availability() {
                EosAvailability::Ready { sdk_version, .. } => (
                    format!("{} (v{})", tr(self.language, "NET_EOS_STATUS_READY"), sdk_version),
                    Vec4::new(0.35, 0.95, 0.45, 1.0),
                ),
                EosAvailability::Unavailable(e) => (
                    tr(self.language, "NET_EOS_STATUS_ERR").replace("{err}", &e),
                    Vec4::new(1.0, 0.40, 0.35, 1.0),
                ),
                _ => (
                    tr(self.language, "NET_EOS_STATUS_CONNECTING").to_string(),
                    Vec4::new(0.95, 0.85, 0.35, 1.0),
                ),
            };
            self.lbl_eos_status.set_text_and_color(&txt, col);
        }
    }

    fn refresh_ip_label(&mut self) {
        if let Some(ref code) = self.active_eos_room_code {
            let txt = format!(
                "{}: {}",
                tr(self.language, "NET_EOS_ROOM_CODE"),
                format_room_code_display(code)
            );
            self.lbl_ips
                .set_text_and_color(&txt, Vec4::new(0.45, 0.95, 0.55, 1.0));
            return;
        }
        if self.in_multiplayer_layout && !self.active_is_host {
            if let Some(ref remote) = self.active_remote_addr {
                let txt = format!("{}: {}", tr(self.language, "NET_CONNECTED_TO"), remote);
                self.lbl_ips
                    .set_text_and_color(&txt, Vec4::new(0.60, 0.90, 1.0, 1.0));
                return;
            }
        }
        let wan_str = self
            .wan_ip
            .as_deref()
            .unwrap_or_else(|| tr(self.language, "NET_DETECTING"));
        let txt = if self.in_multiplayer_layout {
            if let Some(port) = self.active_server_port {
                let mode_tag = match self.active_host_mode {
                    Some(HostTransportMode::Lan) => " (LAN)",
                    Some(HostTransportMode::Wan) => " (WAN)",
                    _ => "",
                };
                format!(
                    "{}: {}   |   {}: {}   |   {}: {}{}",
                    tr(self.language, "NET_LAN_IP"),
                    self.lan_ip,
                    tr(self.language, "NET_WAN_IP"),
                    wan_str,
                    tr(self.language, "NET_SRV_PORT"),
                    port,
                    mode_tag
                )
            } else {
                format!(
                    "{}: {}   |   {}: {}",
                    tr(self.language, "NET_LAN_IP"),
                    self.lan_ip,
                    tr(self.language, "NET_WAN_IP"),
                    wan_str
                )
            }
        } else {
            format!(
                "{}: {}   |   {}: {}",
                tr(self.language, "NET_LAN_IP"),
                self.lan_ip,
                tr(self.language, "NET_WAN_IP"),
                wan_str
            )
        };
        self.lbl_ips
            .set_text_and_color(&txt, Vec4::new(0.60, 0.90, 1.0, 1.0));
    }

    pub fn row_column_layout(&self, rw: f32, show_admin_btns: bool) -> (f32, f32, f32, f32, f32, f32) {
        let sc = self.scale;
        let name_x_rel = 14.0 * sc;
        let kick_w = 80.0 * sc;
        let admin_w = 108.0 * sc;
        let right_after_ping = if show_admin_btns {
            rw - kick_w - admin_w - 28.0 * sc
        } else {
            rw - 14.0 * sc
        };
        let ping_w = 74.0 * sc;
        let ping_x_rel = (right_after_ping - ping_w).max(name_x_rel + 160.0 * sc);
        let role_w = 112.0 * sc;
        let role_x_rel = (ping_x_rel - role_w - 12.0 * sc).max(name_x_rel + 80.0 * sc);
        let name_max_w = (role_x_rel - name_x_rel - 14.0 * sc).max(64.0 * sc);
        (name_x_rel, name_max_w, role_x_rel, role_w, ping_x_rel, ping_w)
    }

    pub fn format_fitting_player_name(
        nick: &str,
        sub: u8,
        font_size: f32,
        max_w: f32,
    ) -> String {
        let full = format!("{}  (#{})", nick, sub);
        let (full_w, _) = measure_text(&full, font_size);
        let pad_w = full_w + 6.0;
        // Помещается целиком без сжатия или с лёгким сжатием до 0.86 (ник не обрезается!)
        if pad_w * 0.86 <= max_w {
            return full;
        }
        let chars: Vec<char> = nick.chars().collect();
        let mut lo = 1usize;
        let mut hi = chars.len();
        let mut best = 0usize;
        while lo <= hi {
            let mid = (lo + hi) / 2;
            let prefix: String = chars[..mid].iter().collect();
            let cand = format!("{}...  (#{})", prefix.trim_end(), sub);
            let (cw, _) = measure_text(&cand, font_size);
            if (cw + 6.0) * 0.90 <= max_w {
                best = mid;
                lo = mid + 1;
            } else if mid == 0 {
                break;
            } else {
                hi = mid - 1;
            }
        }
        if best > 0 {
            let prefix: String = chars[..best].iter().collect();
            format!("{}...  (#{})", prefix.trim_end(), sub)
        } else {
            format!("...  (#{})", sub)
        }
    }

    fn refit_player_names(&mut self) {
        let rw = self
            .row_rects
            .first()
            .map(|r| r.2)
            .unwrap_or((self.list_rect.2 - 12.0 * self.scale).max(200.0));
        let (_, name_max_w, _, _, _, _) = self.row_column_layout(rw, self.last_show_admin_btns);
        let name_fs = self.font_size * 0.80;
        for row in &mut self.player_rows {
            let disp = Self::format_fitting_player_name(
                &row.raw_nickname,
                row.subspace,
                name_fs,
                name_max_w,
            );
            row.lbl_name.set_text(&disp);
        }
    }

    pub fn sync_players(
        &mut self,
        players: &[RemotePlayerInfo],
        active_subspaces: &HashMap<u64, u8>,
        server_name: &str,
    ) {
        let lang = self.language;
        let hdr = format!(
            "{}  |  {}: {}",
            server_name,
            tr(lang, "NET_PLAYERS_ONLINE"),
            players.len()
        );
        self.lbl_players_hdr.set_text(&hdr);

        let fs = self.font_size;
        while self.player_rows.len() < players.len() {
            self.player_rows.push(PlayerRowView {
                client_id: 0,
                role: PlayerRole::Player,
                raw_nickname: String::new(),
                subspace: 0,
                lbl_name: TextLabel::new(fs * 0.80, Vec4::ONE),
                lbl_role: TextLabel::new(fs * 0.72, Vec4::ONE),
                lbl_ping: TextLabel::new(fs * 0.72, Vec4::new(0.75, 0.85, 0.92, 1.0)),
                lbl_admin_btn: TextLabel::new(fs * 0.72, Vec4::ONE),
                lbl_kick_btn: TextLabel::new(fs * 0.72, Vec4::ONE),
            });
        }
        self.player_rows.truncate(players.len());

        for (i, p) in players.iter().enumerate() {
            let row = &mut self.player_rows[i];
            row.client_id = p.client_id;
            row.role = p.role;
            row.raw_nickname = p.nickname.clone();
            let sub = active_subspaces.get(&p.client_id).copied().unwrap_or(0);
            row.subspace = sub;
            let (role_key, role_col) = match p.role {
                PlayerRole::Owner => ("NET_ROLE_OWNER", Vec4::new(1.0, 0.80, 0.25, 1.0)),
                PlayerRole::Admin => ("NET_ROLE_ADMIN", Vec4::new(0.35, 0.90, 1.0, 1.0)),
                PlayerRole::Player => ("NET_ROLE_PLAYER", Vec4::new(0.80, 0.84, 0.90, 1.0)),
            };
            row.lbl_role
                .set_text_and_color(tr(lang, role_key), role_col);
            row.lbl_ping.set_text(&format!("{} ms", p.ping_ms));
            row.lbl_admin_btn.set_text(tr(
                lang,
                if p.role == PlayerRole::Admin {
                    "NET_BTN_DEL_ADMIN"
                } else {
                    "NET_BTN_MAKE_ADMIN"
                },
            ));
            row.lbl_kick_btn.set_text(tr(lang, "NET_BTN_KICK"));
        }
        self.refit_player_names();

        let max_scroll = self.player_rows.len().saturating_sub(self.max_visible_rows);
        if self.scroll_offset > max_scroll {
            self.scroll_offset = max_scroll;
        }
    }

    pub fn update_layout(&mut self, win_w: f32, win_h: f32) {
        self.win_w = win_w;
        self.win_h = win_h;
        self.scale = (win_h / 820.0).clamp(0.78, 1.45);
        let sc = self.scale;
        let pw = if self.in_multiplayer_layout {
            (1180.0 * sc).min(win_w - 48.0)
        } else {
            (820.0 * sc).min(win_w - 60.0)
        };
        let x0 = (win_w - pw) * 0.5;

        let fh = 40.0 * sc;
        self.field_name.rect = (x0, 160.0 * sc, pw, fh);
        let show_w = 110.0 * sc;
        self.field_pass.rect = (x0, 232.0 * sc, pw - show_w - 10.0 * sc, fh);
        self.btn_show_pass.x = x0 + pw - show_w;
        self.btn_show_pass.y = 232.0 * sc;
        self.btn_show_pass.w = show_w;
        self.btn_show_pass.h = fh;

        if self.host_mode == HostTransportMode::EosRelay {
            self.btn_net_mode.x = x0;
            self.btn_net_mode.y = 304.0 * sc;
            self.btn_net_mode.w = pw;
            self.btn_net_mode.h = fh;

            let half_w = (pw - 12.0 * sc) * 0.5;
            self.btn_eos_visibility.x = x0;
            self.btn_eos_visibility.y = 356.0 * sc;
            self.btn_eos_visibility.w = half_w;
            self.btn_eos_visibility.h = 38.0 * sc;

            self.btn_eos_relay.x = x0 + half_w + 12.0 * sc;
            self.btn_eos_relay.y = 356.0 * sc;
            self.btn_eos_relay.w = half_w;
            self.btn_eos_relay.h = 38.0 * sc;
        } else {
            let port_w = 180.0 * sc;
            self.field_port.rect = (x0, 304.0 * sc, port_w, fh);
            self.btn_net_mode.x = x0 + port_w + 14.0 * sc;
            self.btn_net_mode.y = 304.0 * sc;
            self.btn_net_mode.w = pw - port_w - 14.0 * sc;
            self.btn_net_mode.h = fh;
        }

        let bw = (pw - 18.0 * sc) * 0.5;
        let setup_bot_y = 486.0 * sc;
        self.btn_start_server.x = x0;
        self.btn_start_server.y = setup_bot_y;
        self.btn_start_server.w = bw;
        self.btn_start_server.h = 46.0 * sc;

        self.btn_copy_code.x = x0 + pw - 195.0 * sc;
        self.btn_copy_code.y = 80.0 * sc;
        self.btn_copy_code.w = 195.0 * sc;
        self.btn_copy_code.h = 34.0 * sc;

        self.btn_mode_toggle.x = x0;
        self.btn_mode_toggle.y = 148.0 * sc;
        self.btn_mode_toggle.w = pw;
        self.btn_mode_toggle.h = 40.0 * sc;

        let list_top = 230.0 * sc;
        let row_h = 46.0 * sc;
        let row_gap = 6.0 * sc;
        self.max_visible_rows =
            ((win_h - list_top - 120.0 * sc) / (row_h + row_gap)).floor().clamp(3.0, 8.0) as usize;
        let list_h = self.max_visible_rows as f32 * (row_h + row_gap) - row_gap;
        self.list_rect = (x0, list_top, pw, list_h);

        self.row_rects.clear();
        self.admin_btn_rects.clear();
        self.kick_btn_rects.clear();
        let sb_pad = 12.0 * sc;
        let admin_w = 108.0 * sc;
        let kick_w = 80.0 * sc;
        for i in 0..self.max_visible_rows {
            let ry = list_top + i as f32 * (row_h + row_gap);
            let rw = pw - sb_pad;
            self.row_rects.push((x0, ry, rw, row_h));
            let kick_x = x0 + rw - kick_w - 8.0 * sc;
            let adm_x = kick_x - admin_w - 8.0 * sc;
            self.admin_btn_rects
                .push((adm_x, ry + 5.0 * sc, admin_w, row_h - 10.0 * sc));
            self.kick_btn_rects
                .push((kick_x, ry + 5.0 * sc, kick_w, row_h - 10.0 * sc));
        }
        self.refit_player_names();

        let bot_y = (win_h - 74.0 * sc).max(list_top + list_h + 18.0 * sc);
        let gap = 12.0 * sc;
        let abw = (pw - gap * 2.0) / 3.0;
        self.btn_download_world.x = x0;
        self.btn_download_world.y = bot_y;
        self.btn_download_world.w = abw;
        self.btn_download_world.h = 44.0 * sc;

        self.btn_stop_or_disconnect.x = x0 + abw + gap;
        self.btn_stop_or_disconnect.y = bot_y;
        self.btn_stop_or_disconnect.w = abw;
        self.btn_stop_or_disconnect.h = 44.0 * sc;

        if !self.in_multiplayer_layout {
            self.btn_back.x = self.btn_start_server.x + self.btn_start_server.w + 18.0 * sc;
            self.btn_back.y = self.btn_start_server.y;
            self.btn_back.w = self.btn_start_server.w;
            self.btn_back.h = self.btn_start_server.h;
        } else {
            self.btn_back.x = x0 + (abw + gap) * 2.0;
            self.btn_back.y = bot_y;
            self.btn_back.w = abw;
            self.btn_back.h = 44.0 * sc;
        }
    }

    pub fn has_text_focus(&self, in_multiplayer: bool) -> bool {
        !in_multiplayer
            && (self.field_name.focused
                || self.field_pass.focused
                || (self.host_mode != HostTransportMode::EosRelay && self.field_port.focused))
    }

    pub fn handle_char(&mut self, ch: char, in_multiplayer: bool) -> bool {
        if in_multiplayer {
            return false;
        }
        self.field_name.handle_char(ch)
            || self.field_pass.handle_char(ch)
            || (self.host_mode != HostTransportMode::EosRelay && self.field_port.handle_char(ch))
    }

    pub fn handle_backspace(&mut self, in_multiplayer: bool) -> bool {
        if in_multiplayer {
            return false;
        }
        self.field_name.handle_backspace()
            || self.field_pass.handle_backspace()
            || (self.host_mode != HostTransportMode::EosRelay
                && self.field_port.handle_backspace())
    }

    pub fn handle_key(
        &mut self,
        key: KeyCode,
        is_ctrl: bool,
        in_multiplayer: bool,
    ) -> NetworkServerAction {
        if key == KeyCode::Escape {
            return NetworkServerAction::Back;
        }
        if in_multiplayer {
            return NetworkServerAction::None;
        }
        if key == KeyCode::Tab {
            if self.field_name.focused {
                self.field_name.focused = false;
                self.field_pass.focused = true;
                self.field_port.focused = false;
            } else if self.field_pass.focused {
                self.field_name.focused = false;
                self.field_pass.focused = false;
                self.field_port.focused = self.host_mode != HostTransportMode::EosRelay;
                if !self.field_port.focused {
                    self.field_name.focused = true;
                }
            } else {
                self.field_name.focused = true;
                self.field_pass.focused = false;
                self.field_port.focused = false;
            }
            return NetworkServerAction::None;
        }
        if key == KeyCode::Enter {
            return self.try_build_start_action();
        }
        self.field_name.handle_key(key, is_ctrl);
        self.field_pass.handle_key(key, is_ctrl);
        if self.host_mode != HostTransportMode::EosRelay {
            self.field_port.handle_key(key, is_ctrl);
        }
        NetworkServerAction::None
    }

    pub fn handle_scroll(&mut self, y_delta: f32) {
        let max_s = self.player_rows.len().saturating_sub(self.max_visible_rows);
        if y_delta > 0.0 {
            self.scroll_offset = self.scroll_offset.saturating_sub(1);
        } else if y_delta < 0.0 {
            self.scroll_offset = (self.scroll_offset + 1).min(max_s);
        }
    }

    pub fn handle_mouse_motion(&mut self, mx: f32, my: f32, in_multiplayer: bool) {
        if in_multiplayer {
            if self.active_eos_room_code.is_some() {
                self.btn_copy_code.check_hover(mx, my);
            }
            self.btn_mode_toggle.check_hover(mx, my);
            self.btn_download_world.check_hover(mx, my);
            self.btn_stop_or_disconnect.check_hover(mx, my);
            self.btn_back.check_hover(mx, my);
        } else {
            self.btn_show_pass.check_hover(mx, my);
            self.btn_net_mode.check_hover(mx, my);
            if self.host_mode == HostTransportMode::EosRelay {
                self.btn_eos_visibility.check_hover(mx, my);
                self.btn_eos_relay.check_hover(mx, my);
            }
            self.btn_start_server.check_hover(mx, my);
            self.btn_back.check_hover(mx, my);
        }
    }

    pub fn handle_mouse_up(&mut self) {
        self.btn_show_pass.handle_mouse_up();
        self.btn_net_mode.handle_mouse_up();
        self.btn_eos_visibility.handle_mouse_up();
        self.btn_eos_relay.handle_mouse_up();
        self.btn_copy_code.handle_mouse_up();
        self.btn_start_server.handle_mouse_up();
        self.btn_mode_toggle.handle_mouse_up();
        self.btn_download_world.handle_mouse_up();
        self.btn_stop_or_disconnect.handle_mouse_up();
        self.btn_back.handle_mouse_up();
    }

    fn try_build_start_action(&mut self) -> NetworkServerAction {
        let name = self.field_name.text.trim().to_string();
        let pass = self.field_pass.text.clone();
        if name.is_empty() || pass.is_empty() {
            self.error_text = tr(self.language, "NET_ERR_NEED_NAME_PASS").to_string();
            self.lbl_error.set_text(&self.error_text);
            return NetworkServerAction::None;
        }
        let port: u16 = if self.host_mode == HostTransportMode::EosRelay {
            DEFAULT_SERVER_PORT
        } else {
            match self.field_port.text.trim().parse::<u16>() {
                Ok(p) if p >= 1024 => p,
                _ => {
                    self.error_text = tr(self.language, "NET_ERR_BAD_PORT").to_string();
                    self.lbl_error.set_text(&self.error_text);
                    return NetworkServerAction::None;
                }
            }
        };
        self.error_text.clear();
        NetworkServerAction::StartServer {
            mode: self.host_mode,
            lan_ip: self.lan_ip.clone(),
            port,
            server_name: name,
            password: pass,
            eos_visibility: self.eos_visibility,
            eos_force_relays: self.eos_force_relays,
        }
    }

    pub fn handle_mouse_down(
        &mut self,
        mx: f32,
        my: f32,
        in_multiplayer: bool,
        is_host: bool,
        my_role: PlayerRole,
        my_client_id: u64,
    ) -> NetworkServerAction {
        if !in_multiplayer {
            let f1 = self.field_name.handle_mouse_down(mx, my);
            let f2 = self.field_pass.handle_mouse_down(mx, my);
            let f3 = if self.host_mode != HostTransportMode::EosRelay {
                self.field_port.handle_mouse_down(mx, my)
            } else {
                false
            };
            if f1 || f2 || f3 {
                return NetworkServerAction::None;
            }
            if self.btn_show_pass.handle_mouse_down(mx, my) {
                self.show_pass = !self.show_pass;
                self.field_pass.set_masked(!self.show_pass);
                self.btn_show_pass.label.set_text(tr(
                    self.language,
                    if self.show_pass { "PM_HIDE_PASS" } else { "PM_SHOW_PASS" },
                ));
                return NetworkServerAction::None;
            }
            if self.btn_net_mode.handle_mouse_down(mx, my) {
                self.host_mode = match self.host_mode {
                    HostTransportMode::Lan => HostTransportMode::Wan,
                    HostTransportMode::Wan => {
                        let _ = EosService::global().ensure_started();
                        HostTransportMode::EosRelay
                    }
                    HostTransportMode::EosRelay => HostTransportMode::Lan,
                };
                self.error_text.clear();
                self.sync_mode_buttons();
                self.update_layout(self.win_w, self.win_h);
                return NetworkServerAction::None;
            }
            if self.host_mode == HostTransportMode::EosRelay {
                if self.btn_eos_visibility.handle_mouse_down(mx, my) {
                    self.eos_visibility = match self.eos_visibility {
                        EosRoomVisibility::Public => EosRoomVisibility::CodeOnly,
                        EosRoomVisibility::CodeOnly => EosRoomVisibility::Public,
                    };
                    self.sync_mode_buttons();
                    return NetworkServerAction::None;
                }
                if self.btn_eos_relay.handle_mouse_down(mx, my) {
                    self.eos_force_relays = !self.eos_force_relays;
                    self.sync_mode_buttons();
                    return NetworkServerAction::None;
                }
            }
            if self.btn_start_server.handle_mouse_down(mx, my) {
                return self.try_build_start_action();
            }
            if self.btn_back.handle_mouse_down(mx, my) {
                return NetworkServerAction::Back;
            }
            return NetworkServerAction::None;
        }

        if let Some(ref code) = self.active_eos_room_code {
            if self.btn_copy_code.handle_mouse_down(mx, my) {
                let disp = format_room_code_display(code);
                if let Ok(mut cb) = arboard::Clipboard::new() {
                    let _ = cb.set_text(disp);
                    self.code_copied_until = Some(Instant::now() + Duration::from_secs(2));
                }
                return NetworkServerAction::None;
            }
        }
        if my_role.is_admin() && self.btn_mode_toggle.handle_mouse_down(mx, my) {
            return NetworkServerAction::ToggleCreativeMode;
        }
        if !is_host && self.btn_download_world.handle_mouse_down(mx, my) {
            return NetworkServerAction::DownloadWorld;
        }
        if self.btn_stop_or_disconnect.handle_mouse_down(mx, my) {
            return NetworkServerAction::StopOrDisconnect;
        }
        if self.btn_back.handle_mouse_down(mx, my) {
            return NetworkServerAction::Back;
        }

        if my_role.is_admin() {
            for (vis_i, &(ax, ay, aw, ah)) in self.admin_btn_rects.iter().enumerate() {
                let item_idx = self.scroll_offset + vis_i;
                if item_idx >= self.player_rows.len() {
                    break;
                }
                let row = &self.player_rows[item_idx];
                if row.role == PlayerRole::Owner || row.client_id == my_client_id {
                    continue;
                }
                if mx >= ax && mx <= ax + aw && my >= ay && my <= ay + ah {
                    return NetworkServerAction::SetAdmin {
                        target_client_id: row.client_id,
                        make_admin: row.role != PlayerRole::Admin,
                    };
                }
                let (kx, ky, kw, kh) = self.kick_btn_rects[vis_i];
                if mx >= kx && mx <= kx + kw && my >= ky && my <= ky + kh {
                    return NetworkServerAction::KickPlayer {
                        target_client_id: row.client_id,
                    };
                }
            }
        }

        NetworkServerAction::None
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        solid: &mut BatchRenderer,
        sprite: &mut SpriteRenderer,
        win_w: f32,
        win_h: f32,
        proj: Mat4,
        mouse_pos: (f32, f32),
        in_multiplayer: bool,
        is_host: bool,
        my_role: PlayerRole,
        my_client_id: u64,
    ) {
        self.poll_background_ip();
        let sc = self.scale;
        let (mx, my) = mouse_pos;

        solid.add_quad_2d(0.0, 0.0, win_w, win_h, Vec4::new(0.0, 0.0, 0.0, 0.78));

        if !in_multiplayer {
            self.btn_back.x = self.btn_start_server.x + self.btn_start_server.w + 18.0 * sc;
            self.btn_back.y = self.btn_start_server.y;
            self.btn_back.w = self.btn_start_server.w;
            self.btn_back.h = self.btn_start_server.h;

            self.field_name.draw_box_bg(solid, mouse_pos);
            self.field_pass.draw_box_bg(solid, mouse_pos);
            if self.host_mode != HostTransportMode::EosRelay {
                self.field_port.draw_box_bg(solid, mouse_pos);
            } else if !matches!(
                EosService::global().availability(),
                EosAvailability::Ready { .. } | EosAvailability::Unavailable(_)
            ) && !self.lbl_eos_status.glyphs.is_empty()
            {
                let sw = self.lbl_eos_status.width as f32;
                let max_w = self.list_rect.2;
                let r = (max_w / sw.max(1.0)).min(1.0);
                let sx = (win_w - sw * r) * 0.5 - 14.0 * sc;
                let sy = 406.0 * sc + self.lbl_eos_status.height as f32 * r * 0.5;
                draw_spinner_2d(
                    solid,
                    sx,
                    sy,
                    7.5 * sc,
                    2.2 * sc,
                    ui_anim_time_sec(),
                    Vec4::new(0.95, 0.85, 0.35, 1.0),
                );
            }
            solid.flush(Mat4::IDENTITY, proj, 1.0);

            if !self.lbl_title.glyphs.is_empty() {
                let tw = self.lbl_title.width as f32;
                self.lbl_title.draw(
                    sprite,
                    (win_w - tw) * 0.5,
                    28.0 * sc,
                    tw,
                    self.lbl_title.height as f32,
                    proj,
                    Vec4::ONE,
                );
            }
            if !self.lbl_ips.glyphs.is_empty() {
                let iw = self.lbl_ips.width as f32;
                self.lbl_ips.draw(
                    sprite,
                    (win_w - iw) * 0.5,
                    88.0 * sc,
                    iw,
                    self.lbl_ips.height as f32,
                    proj,
                    Vec4::ONE,
                );
            }
            if self.host_mode == HostTransportMode::EosRelay && !self.lbl_eos_status.glyphs.is_empty() {
                let sw = self.lbl_eos_status.width as f32;
                let max_w = self.list_rect.2;
                let r = (max_w / sw.max(1.0)).min(1.0);
                self.lbl_eos_status.draw(
                    sprite,
                    (win_w - sw * r) * 0.5,
                    406.0 * sc,
                    sw * r,
                    self.lbl_eos_status.height as f32 * r,
                    proj,
                    Vec4::ONE,
                );
            }
            if !self.lbl_port_hint.glyphs.is_empty() {
                let hw = self.lbl_port_hint.width as f32;
                let max_w = self.list_rect.2;
                let r = (max_w / hw.max(1.0)).min(1.0);
                let hy = if self.host_mode == HostTransportMode::EosRelay {
                    432.0 * sc
                } else {
                    366.0 * sc
                };
                self.lbl_port_hint.draw(
                    sprite,
                    (win_w - hw * r) * 0.5,
                    hy,
                    hw * r,
                    self.lbl_port_hint.height as f32 * r,
                    proj,
                    Vec4::ONE,
                );
            }
            if !self.error_text.is_empty() && !self.lbl_error.glyphs.is_empty() {
                let ew = self.lbl_error.width as f32;
                let max_w = self.list_rect.2;
                let r = (max_w / ew.max(1.0)).min(1.0);
                self.lbl_error.draw(
                    sprite,
                    (win_w - ew * r) * 0.5,
                    458.0 * sc,
                    ew * r,
                    self.lbl_error.height as f32 * r,
                    proj,
                    Vec4::ONE,
                );
            }

            self.field_name.draw_text_and_caret(solid, sprite, win_h, proj);
            self.field_pass.draw_text_and_caret(solid, sprite, win_h, proj);
            if self.host_mode != HostTransportMode::EosRelay {
                self.field_port.draw_text_and_caret(solid, sprite, win_h, proj);
            } else {
                self.btn_eos_visibility.draw(solid, sprite, proj);
                self.btn_eos_relay.draw(solid, sprite, proj);
            }
            self.btn_show_pass.draw(solid, sprite, proj);
            self.btn_net_mode.draw(solid, sprite, proj);
            self.btn_start_server.draw(solid, sprite, proj);
            self.btn_back.draw(solid, sprite, proj);
            return;
        }

        let pw = self.list_rect.2;
        let x0 = self.list_rect.0;
        let bot_y = self.btn_download_world.y;
        if is_host {
            let gap = 14.0 * sc;
            let half_w = (pw - gap) * 0.5;
            self.btn_stop_or_disconnect.x = x0;
            self.btn_stop_or_disconnect.y = bot_y;
            self.btn_stop_or_disconnect.w = half_w;
            self.btn_back.x = x0 + half_w + gap;
            self.btn_back.y = bot_y;
            self.btn_back.w = half_w;
        } else {
            let gap = 12.0 * sc;
            let abw = (pw - gap * 2.0) / 3.0;
            self.btn_download_world.x = x0;
            self.btn_download_world.w = abw;
            self.btn_stop_or_disconnect.x = x0 + abw + gap;
            self.btn_stop_or_disconnect.w = abw;
            self.btn_back.x = x0 + (abw + gap) * 2.0;
            self.btn_back.w = abw;
        }

        solid.add_quad_2d(
            self.list_rect.0 - 8.0 * sc,
            self.list_rect.1 - 8.0 * sc,
            self.list_rect.2 + 16.0 * sc,
            self.list_rect.3 + 16.0 * sc,
            Vec4::new(0.10, 0.11, 0.15, 0.88),
        );

        let vis_cnt = self.row_rects.len();
        for vis_i in 0..vis_cnt {
            let item_idx = self.scroll_offset + vis_i;
            if item_idx >= self.player_rows.len() {
                break;
            }
            let (rx, ry, rw, rh) = self.row_rects[vis_i];
            solid.add_quad_2d(rx, ry, rw, rh, Vec4::new(0.24, 0.27, 0.34, 0.88));
            solid.add_quad_2d(
                rx + 1.5,
                ry + 1.5,
                rw - 3.0,
                rh - 3.0,
                Vec4::new(0.15, 0.17, 0.21, 0.94),
            );

            let row = &self.player_rows[item_idx];
            if my_role.is_admin() && row.role != PlayerRole::Owner && row.client_id != my_client_id
            {
                let (ax, ay, aw, ah) = self.admin_btn_rects[vis_i];
                let a_hov = mx >= ax && mx <= ax + aw && my >= ay && my <= ay + ah;
                let a_bg = if a_hov {
                    Vec4::new(0.26, 0.45, 0.65, 0.98)
                } else {
                    Vec4::new(0.18, 0.32, 0.48, 0.94)
                };
                solid.add_quad_2d(ax, ay, aw, ah, a_bg);

                let (kx, ky, kw, kh) = self.kick_btn_rects[vis_i];
                let k_hov = mx >= kx && mx <= kx + kw && my >= ky && my <= ky + kh;
                let k_bg = if k_hov {
                    Vec4::new(0.65, 0.22, 0.24, 0.98)
                } else {
                    Vec4::new(0.45, 0.18, 0.20, 0.94)
                };
                solid.add_quad_2d(kx, ky, kw, kh, k_bg);
            }
        }

        if self.player_rows.len() > vis_cnt && vis_cnt > 0 {
            let sb_x = self.list_rect.0 + self.list_rect.2 - 6.0 * sc;
            let sb_y = self.list_rect.1;
            let sb_h = self.list_rect.3;
            solid.add_quad_2d(sb_x, sb_y, 5.0 * sc, sb_h, Vec4::new(0.2, 0.22, 0.26, 0.8));
            let ratio = (vis_cnt as f32 / self.player_rows.len() as f32).clamp(0.15, 1.0);
            let th = sb_h * ratio;
            let max_s = (self.player_rows.len() - vis_cnt).max(1) as f32;
            let ty = sb_y + (sb_h - th) * (self.scroll_offset as f32 / max_s);
            solid.add_quad_2d(sb_x, ty, 5.0 * sc, th, Vec4::new(0.4, 0.8, 1.0, 0.9));
        }
        solid.flush(Mat4::IDENTITY, proj, 1.0);

        if !self.lbl_title.glyphs.is_empty() {
            let tw = self.lbl_title.width as f32;
            let th = self.lbl_title.height as f32;
            let tr = ((win_w - 40.0).max(120.0) / tw.max(1.0)).min(1.0);
            self.lbl_title.draw(
                sprite,
                (win_w - tw * tr) * 0.5,
                26.0 * sc,
                tw * tr,
                th * tr,
                proj,
                Vec4::ONE,
            );
        }
        if (is_host || self.active_eos_room_code.is_some() || self.active_remote_addr.is_some())
            && !self.lbl_ips.glyphs.is_empty()
        {
            let iw = self.lbl_ips.width as f32;
            let ih = self.lbl_ips.height as f32;
            if self.active_eos_room_code.is_some() {
                let max_w = (pw - self.btn_copy_code.w - 16.0 * sc).max(120.0);
                let ir = (max_w / iw.max(1.0)).min(1.0);
                self.lbl_ips.draw(
                    sprite,
                    x0,
                    84.0 * sc,
                    iw * ir,
                    ih * ir,
                    proj,
                    Vec4::ONE,
                );
                let copied = self
                    .code_copied_until
                    .map_or(false, |t| Instant::now() < t);
                self.btn_copy_code.label.set_text(tr(
                    self.language,
                    if copied {
                        "NET_EOS_CODE_COPIED"
                    } else {
                        "NET_EOS_COPY_CODE"
                    },
                ));
                self.btn_copy_code.draw(solid, sprite, proj);
            } else {
                let ir = (pw.max(120.0) / iw.max(1.0)).min(1.0);
                self.lbl_ips.draw(
                    sprite,
                    (win_w - iw * ir) * 0.5,
                    82.0 * sc,
                    iw * ir,
                    ih * ir,
                    proj,
                    Vec4::ONE,
                );
            }
        }
        if is_host && self.active_eos_room_code.is_none() && !self.lbl_net_diag.glyphs.is_empty() {
            let dw = self.lbl_net_diag.width as f32;
            let dh = self.lbl_net_diag.height as f32;
            let dr = (pw.max(120.0) / dw.max(1.0)).min(1.0);
            self.lbl_net_diag.draw(
                sprite,
                (win_w - dw * dr) * 0.5,
                114.0 * sc,
                dw * dr,
                dh * dr,
                proj,
                Vec4::ONE,
            );
        }
        if !self.lbl_players_hdr.glyphs.is_empty() {
            let hw = self.lbl_players_hdr.width as f32;
            let hh = self.lbl_players_hdr.height as f32;
            let hr = (pw.max(120.0) / hw.max(1.0)).min(1.0);
            self.lbl_players_hdr.draw(
                sprite,
                x0,
                self.list_rect.1 - 32.0 * sc,
                hw * hr,
                hh * hr,
                proj,
                Vec4::ONE,
            );
        }

        let show_admin_btns = my_role.is_admin();
        if self.last_show_admin_btns != show_admin_btns {
            self.last_show_admin_btns = show_admin_btns;
            self.refit_player_names();
        }

        sprite.vertices.clear();
        for vis_i in 0..vis_cnt {
            let item_idx = self.scroll_offset + vis_i;
            if item_idx >= self.player_rows.len() {
                break;
            }
            let (rx, ry, rw, rh) = self.row_rects[vis_i];
            let (name_x_rel, name_max_w, role_x_rel, role_w, ping_x_rel, ping_w) =
                self.row_column_layout(rw, show_admin_btns);
            let row = &self.player_rows[item_idx];
            if !row.lbl_name.glyphs.is_empty() {
                let nw = row.lbl_name.width as f32;
                let nh = row.lbl_name.height as f32;
                let nr = (name_max_w / nw.max(1.0)).min(1.0);
                let draw_nh = nh * nr;
                row.lbl_name.queue_to_sprite_renderer(
                    sprite,
                    rx + name_x_rel,
                    ry + (rh - draw_nh) * 0.5,
                    nw * nr,
                    draw_nh,
                    Vec4::ONE,
                );
            }
            if !row.lbl_role.glyphs.is_empty() {
                let rlw = row.lbl_role.width as f32;
                let rlh = row.lbl_role.height as f32;
                let rlr = (role_w / rlw.max(1.0)).min(1.0);
                let draw_rlh = rlh * rlr;
                row.lbl_role.queue_to_sprite_renderer(
                    sprite,
                    rx + role_x_rel,
                    ry + (rh - draw_rlh) * 0.5,
                    rlw * rlr,
                    draw_rlh,
                    Vec4::ONE,
                );
            }
            if !row.lbl_ping.glyphs.is_empty() {
                let p_w = row.lbl_ping.width as f32;
                let p_h = row.lbl_ping.height as f32;
                let pr = (ping_w / p_w.max(1.0)).min(1.0);
                let draw_ph = p_h * pr;
                row.lbl_ping.queue_to_sprite_renderer(
                    sprite,
                    rx + ping_x_rel,
                    ry + (rh - draw_ph) * 0.5,
                    p_w * pr,
                    draw_ph,
                    Vec4::ONE,
                );
            }
            if show_admin_btns && row.role != PlayerRole::Owner && row.client_id != my_client_id
            {
                let (ax, ay, aw, ah) = self.admin_btn_rects[vis_i];
                let lw = row.lbl_admin_btn.width as f32;
                let lh = row.lbl_admin_btn.height as f32;
                let lr = ((aw - 8.0).max(10.0) / lw.max(1.0))
                    .min((ah - 4.0).max(10.0) / lh.max(1.0))
                    .min(1.0);
                row.lbl_admin_btn.queue_to_sprite_renderer(
                    sprite,
                    ax + (aw - lw * lr) * 0.5,
                    ay + (ah - lh * lr) * 0.5,
                    lw * lr,
                    lh * lr,
                    Vec4::ONE,
                );

                let (kx, ky, kw, kh) = self.kick_btn_rects[vis_i];
                let klw = row.lbl_kick_btn.width as f32;
                let klh = row.lbl_kick_btn.height as f32;
                let klr = ((kw - 8.0).max(10.0) / klw.max(1.0))
                    .min((kh - 4.0).max(10.0) / klh.max(1.0))
                    .min(1.0);
                row.lbl_kick_btn.queue_to_sprite_renderer(
                    sprite,
                    kx + (kw - klw * klr) * 0.5,
                    ky + (kh - klh * klr) * 0.5,
                    klw * klr,
                    klh * klr,
                    Vec4::ONE,
                );
            }
        }
        flush_text_batch(sprite, proj);

        if my_role.is_admin() {
            self.btn_mode_toggle.draw(solid, sprite, proj);
        }
        if !my_role.is_admin() && !self.lbl_mode_readonly.glyphs.is_empty() {
            let mw = self.lbl_mode_readonly.width as f32;
            let mh = self.lbl_mode_readonly.height as f32;
            self.lbl_mode_readonly.draw(
                sprite,
                self.btn_mode_toggle.x + (self.btn_mode_toggle.w - mw) * 0.5,
                self.btn_mode_toggle.y + (self.btn_mode_toggle.h - mh) * 0.5,
                mw,
                mh,
                proj,
                Vec4::ONE,
            );
        }
        if !is_host {
            self.btn_download_world.draw(solid, sprite, proj);
        }
        self.btn_stop_or_disconnect.draw(solid, sprite, proj);
        self.btn_back.draw(solid, sprite, proj);
    }
}