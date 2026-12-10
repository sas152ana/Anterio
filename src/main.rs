#![cfg_attr(not(test), windows_subsystem = "windows")]

mod app;
mod audio;
mod camera;
mod config;
mod controls;
mod i18n;
mod io;
mod math;
mod net;
mod physics;
mod render;
mod scene;
mod tools;
mod ui;
mod window;

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::event::{DeviceEvent, ElementState, Event, KeyEvent, MouseButton, WindowEvent};
use winit::event_loop::{ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};

use app::{App, StartupAssets};
use controls::ActionId;
use window::WindowContext;

struct StartupSplash {
    solid: render::BatchRenderer,
    win_w: f32,
    win_h: f32,
    progress_bits: Arc<AtomicU32>,
    rx: crossbeam_channel::Receiver<StartupAssets>,
}

impl StartupSplash {
    fn new(
        win_w: u32,
        win_h: u32,
        progress_bits: Arc<AtomicU32>,
        rx: crossbeam_channel::Receiver<StartupAssets>,
    ) -> Self {
        Self {
            solid: render::BatchRenderer::new(gl::TRIANGLES),
            win_w: win_w.max(2) as f32,
            win_h: win_h.max(2) as f32,
            progress_bits,
            rx,
        }
    }

    fn render(&mut self, override_pct: Option<f32>) {
        let raw_f = f32::from_bits(self.progress_bits.load(Ordering::Relaxed));
        let frac = override_pct
            .unwrap_or_else(|| if raw_f.is_finite() { raw_f } else { 0.0 })
            .clamp(0.0, 1.0);
        let pct_str = format!("{}%", (frac * 100.0).round() as u32);
        let t_now = ui::ui_anim_time_sec();
        let proj = math::ortho_2d(0.0, self.win_w, self.win_h, 0.0);
        let sc = (self.win_h / 820.0).clamp(0.70, 1.45);
        let cx = self.win_w * 0.5;
        let cy = self.win_h * 0.5;
        let bar_w = (440.0 * sc).min(self.win_w - 60.0);
        let bar_h = 18.0 * sc;

        unsafe {
            gl::BindFramebuffer(gl::FRAMEBUFFER, 0);
            gl::Viewport(0, 0, self.win_w.max(2.0) as i32, self.win_h.max(2.0) as i32);
            gl::Disable(gl::DEPTH_TEST);
            gl::DepthMask(gl::FALSE);
            gl::Enable(gl::BLEND);
            gl::BlendFunc(gl::SRC_ALPHA, gl::ONE_MINUS_SRC_ALPHA);
            gl::ClearColor(0.05, 0.06, 0.09, 1.0);
            gl::Clear(gl::COLOR_BUFFER_BIT | gl::DEPTH_BUFFER_BIT);
        }

        ui::draw_vector_text_2d(
            &mut self.solid,
            cx,
            cy - 86.0 * sc,
            42.0 * sc,
            "ANTERIO",
            glam::Vec4::new(0.88, 0.94, 1.0, 1.0),
        );
        ui::draw_spinner_2d(
            &mut self.solid,
            cx,
            cy - 18.0 * sc,
            22.0 * sc,
            4.5 * sc,
            t_now,
            glam::Vec4::new(0.28, 0.80, 1.0, 1.0),
        );
        ui::draw_progress_bar_2d(
            &mut self.solid,
            cx - bar_w * 0.5,
            cy + 30.0 * sc,
            bar_w,
            bar_h,
            Some(frac),
            t_now,
            glam::Vec4::new(0.28, 0.80, 1.0, 1.0),
        );
        ui::draw_vector_text_2d(
            &mut self.solid,
            cx,
            cy + 74.0 * sc,
            20.0 * sc,
            &pct_str,
            glam::Vec4::new(0.82, 0.90, 0.98, 1.0),
        );
        self.solid.flush(glam::Mat4::IDENTITY, proj, 1.0);

        unsafe {
            gl::Enable(gl::DEPTH_TEST);
            gl::DepthMask(gl::TRUE);
        }
    }
}

#[cfg(target_os = "windows")]
struct WinTimerResolutionGuard {
    active: bool,
}

#[cfg(target_os = "windows")]
impl WinTimerResolutionGuard {
    fn new() -> Self {
        Self { active: false }
    }

    fn set_enabled(&mut self, enabled: bool) {
        if self.active == enabled {
            return;
        }
        #[link(name = "winmm")]
        unsafe extern "system" {
            fn timeBeginPeriod(u_period: u32) -> u32;
            fn timeEndPeriod(u_period: u32) -> u32;
        }
        unsafe {
            if enabled {
                timeBeginPeriod(1);
            } else {
                timeEndPeriod(1);
            }
        }
        self.active = enabled;
    }
}

#[cfg(target_os = "windows")]
impl Drop for WinTimerResolutionGuard {
    fn drop(&mut self) {
        self.set_enabled(false);
    }
}

fn precise_sleep_until(deadline: Instant) {
    #[cfg(target_os = "windows")]
    let sleep_margin = Duration::from_micros(2000);
    #[cfg(not(target_os = "windows"))]
    let sleep_margin = Duration::from_micros(800);

    loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let rem = deadline - now;
        if rem > sleep_margin {
            std::thread::sleep(rem - sleep_margin);
        } else {
            while Instant::now() < deadline {
                std::hint::spin_loop();
            }
            break;
        }
    }
}

#[cfg(not(test))]
mod embedded_eos_sdk {
    include!(concat!(env!("OUT_DIR"), "/embedded_eos_sdk.rs"));
}

#[cfg(not(test))]
mod embedded_ffmpeg {
    include!(concat!(env!("OUT_DIR"), "/embedded_ffmpeg.rs"));
}

fn main() {
    #[cfg(not(test))]
    net::eos_ffi::register_embedded_eos_sdk(
        embedded_eos_sdk::EMBEDDED_EOS_SDK_BYTES,
        embedded_eos_sdk::EMBEDDED_EOS_SDK_TAG,
    );

    #[cfg(not(test))]
    render::register_embedded_ffmpeg(
        embedded_ffmpeg::EMBEDDED_FFMPEG_ZLIB_BYTES,
        embedded_ffmpeg::EMBEDDED_FFMPEG_TAG,
        embedded_ffmpeg::EMBEDDED_FFMPEG_FILENAME,
    );

    let args: Vec<String> = std::env::args().skip(1).collect();
    if args
        .iter()
        .any(|a| a == "serverhost" || a == "--serverhost")
    {
        #[cfg(target_os = "windows")]
        ensure_windows_console();
        net::run_headless_cli(&args);
        return;
    }

    let event_loop = EventLoop::new().expect("Не удалось создать EventLoop");
    let window_context = match WindowContext::new(&event_loop) {
        Ok(wc) => wc,
        Err(e) => {
            eprintln!("Ошибка инициализации графического окна и контекста OpenGL: {e}");
            return;
        }
    };

    unsafe {
        gl::Enable(gl::DEPTH_TEST);
        gl::DepthFunc(gl::LEQUAL);
        gl::Enable(gl::CULL_FACE);
        gl::CullFace(gl::BACK);
        gl::Enable(gl::BLEND);
        gl::BlendFunc(gl::SRC_ALPHA, gl::ONE_MINUS_SRC_ALPHA);
    }

    let inner_size = window_context.window.inner_size();
    let startup_progress = Arc::new(AtomicU32::new(0.05f32.to_bits()));
    let (startup_tx, startup_rx) = crossbeam_channel::bounded::<StartupAssets>(1);
    let sp_thread = Arc::clone(&startup_progress);
    std::thread::Builder::new()
        .name("anterio_startup".to_string())
        .spawn(move || {
            let set_p = |v: f32| {
                sp_thread.store(v.to_bits(), Ordering::Relaxed);
            };
            set_p(0.08);
            ui::seed_default_worlds(ui::RECENT_WORLDS_PATH, std::path::Path::new("worlds"));
            set_p(0.22);
            let _ = render::measure_text("ANTERIO 0123456789%", 28.0);
            set_p(0.45);
            let noise_rgba = render::generate_noise_texture_rgba();
            set_p(0.56);
            let sun_rgba = render::generate_circle_texture_rgba(
                glam::Vec4::new(1.0, 0.98, 0.78, 1.0),
                512,
                0.8,
                0.05,
            );
            set_p(0.70);
            let moon_rgba = render::generate_circle_texture_rgba(
                glam::Vec4::new(0.76, 0.83, 0.98, 1.0),
                1024,
                0.82,
                0.48,
            );
            set_p(0.84);
            let cloud_rgba = render::generate_procedural_cloud_texture_rgba();
            set_p(0.92);
            let _ = startup_tx.send(StartupAssets {
                noise_rgba,
                sun_rgba,
                moon_rgba,
                cloud_rgba,
            });
        })
        .ok();

    let mut splash_opt = Some(StartupSplash::new(
        inner_size.width,
        inner_size.height,
        startup_progress,
        startup_rx,
    ));
    let mut app_opt: Option<App> = None;

    if let Some(ref mut splash) = splash_opt {
        splash.render(None);
        window_context.swap_buffers();
    }

    event_loop.set_control_flow(ControlFlow::Poll);

    let mut last_frame_time = Instant::now();
    let mut last_render_time = Instant::now();
    let mut next_frame_deadline = Instant::now();
    let mut last_locked_state: Option<bool> = None;
    let mut last_ime_allowed: Option<bool> = None;
    let mut last_vsync_state: Option<bool> = None;
    let mut vsync_bypassed = false;
    let mut fast_vsync_streak: u32 = 0;
    let mut redraw_pending = false;
    let mut redraw_requested_at: Option<Instant> = None;
    let mut monitor_refresh_due: Option<Instant> = None;
    let mut last_periodic_mon_check = Instant::now();
    #[cfg(target_os = "windows")]
    let mut win_timer_guard = WinTimerResolutionGuard::new();

    let _ = event_loop.run(move |event, elwt| match event {
        Event::WindowEvent { event, .. } => {
            if let Some(ref mut app) = app_opt {
                match event {
                    WindowEvent::CloseRequested => {
                        if app.is_saving_world_task() {
                            return;
                        }
                        if app.state == app::AppState::ConfirmSave {
                            app.player_profile.clamp_valid();
                            let _ = app.graphics_settings.save_to_file(config::GRAPHICS_SETTINGS_PATH);
                            let _ = app.controls.save_to_file(controls::CONTROLS_SETTINGS_PATH);
                            let _ = app.player_profile.save_to_file(render::PLAYER_PROFILE_PATH);
                            app.disconnect_from_multiplayer(true);
                            elwt.exit();
                        } else {
                            app.attempt_action("QUIT");
                        }
                    }
                    WindowEvent::Focused(false) => {
                        app.keys_pressed.clear();
                        app.mod_ctrl = false;
                        app.mod_shift = false;
                        app.mod_alt = false;
                        app.is_lmb_down = false;
                        app.is_rmb_down = false;
                        app.rect_selecting = false;
                        app.cine_cam.rect_selecting = false;
                    }
                    WindowEvent::ModifiersChanged(modifiers) => {
                        let st = modifiers.state();
                        app.mod_ctrl = st.control_key();
                        app.mod_shift = st.shift_key();
                        app.mod_alt = st.alt_key();
                    }
                    WindowEvent::Resized(physical_size) => {
                        if physical_size.width == 0 || physical_size.height == 0 {
                            return;
                        }
                        window_context.resize(physical_size.width, physical_size.height);
                        app.handle_resize(physical_size.width as f32, physical_size.height as f32);
                        monitor_refresh_due = Some(Instant::now() + Duration::from_millis(120));
                    }
                    WindowEvent::Moved(_) | WindowEvent::ScaleFactorChanged { .. } => {
                        monitor_refresh_due = Some(Instant::now() + Duration::from_millis(120));
                    }
                    WindowEvent::CursorMoved { position, .. } => {
                        app.handle_mouse_motion(position.x as f32, position.y as f32);
                    }
                    WindowEvent::MouseWheel { delta, .. } => {
                        if app.has_blocking_world_task() {
                            return;
                        }
                        let (x_delta, y_delta) = match delta {
                            winit::event::MouseScrollDelta::LineDelta(x, y) => (x, y),
                            winit::event::MouseScrollDelta::PixelDelta(pos) => {
                                (pos.x as f32 / 20.0, pos.y as f32 / 20.0)
                            }
                        };
                        app.handle_scroll_ex(x_delta, y_delta);
                    }
                    WindowEvent::MouseInput { state, button, .. } => {
                        let is_pressed = state == ElementState::Pressed;
                        match button {
                            MouseButton::Left => {
                                app.is_lmb_down = is_pressed;
                                if is_pressed {
                                    app.handle_lmb_down();
                                } else {
                                    app.handle_lmb_up();
                                }
                            }
                            MouseButton::Right => {
                                if app.has_blocking_world_task() {
                                    return;
                                }
                                app.is_rmb_down = is_pressed;
                                if is_pressed {
                                    app.handle_rmb_down();
                                } else {
                                    app.handle_rmb_up();
                                }
                            }
                            _ => {}
                        }
                    }
                    WindowEvent::Ime(winit::event::Ime::Commit(txt)) => {
                        if app.is_rendering_video || app.has_blocking_world_task() {
                            return;
                        }
                        if app.media_compress_modal.active {
                            return;
                        } else if app.file_dialog.active {
                            for ch in txt.chars() {
                                app.file_dialog.handle_char(ch);
                            }
                        } else if app.state == app::AppState::Worlds && app.worlds_menu.has_text_focus() {
                            for ch in txt.chars() {
                                app.worlds_menu.handle_char(ch);
                            }
                        } else if app.auth_modal.is_active() {
                            for ch in txt.chars() {
                                app.auth_modal.handle_char(ch);
                            }
                        } else if app.color_picker.active && app.color_picker.typing_data {
                            for ch in txt.chars() {
                                if app.color_picker.handle_char(ch) {
                                    app.apply_color_picker_to_selection();
                                    app.record_local_tex_snapshot(Some("data_type"));
                                }
                            }
                        } else if app.state == app::AppState::PlayerSettings
                            && app.player_menu.focus != ui::PlayerMenuFocus::None
                        {
                            for ch in txt.chars() {
                                let act = app.player_menu.handle_char(ch, &mut app.player_profile);
                                app.apply_player_menu_action(act);
                            }
                        } else if app.state == app::AppState::Multiplayer && app.mp_menu.has_text_focus() {
                            for ch in txt.chars() {
                                app.mp_menu.handle_char(ch);
                            }
                        } else if app.state == app::AppState::NetworkServer
                            && app.multiplayer_session.is_none()
                        {
                            for ch in txt.chars() {
                                app.srv_menu.handle_char(ch, false);
                            }
                        }
                    }
                    WindowEvent::KeyboardInput {
                        event:
                            KeyEvent {
                                physical_key: PhysicalKey::Code(key),
                                state,
                                text,
                                repeat,
                                ..
                            },
                        ..
                    } => {
                        if state == ElementState::Pressed {
                            if app.is_rendering_video {
                                if !repeat && (key == KeyCode::Escape || app.matches_action_press(ActionId::PauseOrCancel, key)) {
                                    app.finish_video_render(true);
                                }
                                return;
                            }
                            if app.has_blocking_world_task() {
                                if !repeat {
                                    app.handle_key_press(key);
                                }
                                return;
                            }
                            app.keys_pressed.insert(key);

                            if app.state == app::AppState::ControlsSettings && app.controls_menu.is_capturing() {
                                if !repeat {
                                    app.handle_controls_capture_press(key);
                                }
                                return;
                            }

                            let is_fullscreen_key = !repeat && app.matches_action_press(ActionId::ToggleFullscreen, key);

                            // Text input forwarding for FileDialog, ColorPicker, and PlayerSettings
                            let mut consumed_by_dialog = false;
                            let is_ctrl = app.is_ctrl_down();
                            if app.media_compress_modal.active {
                                if !repeat {
                                    app.handle_media_modal_key(key);
                                }
                                consumed_by_dialog = true;
                            } else if app.file_dialog.active {
                                let font_size = app.font_size;
                                if key == KeyCode::Backspace {
                                    app.file_dialog.handle_backspace();
                                    consumed_by_dialog = true;
                                } else if app.file_dialog.handle_key(key, is_ctrl, font_size) {
                                    consumed_by_dialog = true;
                                } else if !is_ctrl || app.mod_alt {
                                    if let Some(txt) = text {
                                        for ch in txt.chars() {
                                            app.file_dialog.handle_char(ch);
                                        }
                                        if key != KeyCode::Enter && key != KeyCode::Escape {
                                            consumed_by_dialog = true;
                                        }
                                    }
                                }
                            } else if app.color_picker.active && app.color_picker.typing_data {
                                if key == KeyCode::Backspace {
                                    if app.color_picker.handle_backspace() {
                                        app.apply_color_picker_to_selection();
                                        app.record_local_tex_snapshot(Some("data_type"));
                                    }
                                    consumed_by_dialog = true;
                                } else if key != KeyCode::Escape && key != KeyCode::Enter {
                                    if let Some(txt) = text {
                                        for ch in txt.chars() {
                                            if app.color_picker.handle_char(ch) {
                                                app.apply_color_picker_to_selection();
                                                app.record_local_tex_snapshot(Some("data_type"));
                                            }
                                        }
                                    }
                                    consumed_by_dialog = true;
                                }
                            } else if app.state == app::AppState::Worlds
                                && !(is_fullscreen_key && !app.worlds_menu.has_text_focus())
                            {
                                if app.worlds_menu.has_text_focus() && key == KeyCode::Backspace {
                                    app.worlds_menu.handle_backspace();
                                } else {
                                    let is_nav_or_cmd = matches!(
                                        key,
                                        KeyCode::Escape
                                            | KeyCode::Enter
                                            | KeyCode::Tab
                                            | KeyCode::ArrowLeft
                                            | KeyCode::ArrowRight
                                            | KeyCode::Home
                                            | KeyCode::End
                                            | KeyCode::Delete
                                    ) || (is_ctrl && matches!(key, KeyCode::KeyC | KeyCode::KeyV));
                                    if !app.worlds_menu.has_text_focus() || is_nav_or_cmd {
                                        if !repeat || matches!(key, KeyCode::ArrowLeft | KeyCode::ArrowRight) {
                                            let act = app.worlds_menu.handle_key(key, is_ctrl);
                                            app.handle_worlds_menu_action(act);
                                        }
                                    } else if !is_ctrl || app.mod_alt {
                                        if let Some(txt) = text {
                                            for ch in txt.chars() {
                                                app.worlds_menu.handle_char(ch);
                                            }
                                        }
                                    }
                                }
                                consumed_by_dialog = true;
                            } else if app.auth_modal.is_active() && !(is_fullscreen_key && !app.auth_modal.has_text_focus()) {
                                if key == KeyCode::Backspace {
                                    app.auth_modal.handle_backspace();
                                } else {
                                    let is_nav_or_cmd = matches!(
                                        key,
                                        KeyCode::Escape
                                            | KeyCode::Enter
                                            | KeyCode::Tab
                                            | KeyCode::ArrowLeft
                                            | KeyCode::ArrowRight
                                            | KeyCode::Home
                                            | KeyCode::End
                                            | KeyCode::Delete
                                    ) || (is_ctrl && matches!(key, KeyCode::KeyC | KeyCode::KeyV));
                                    if is_nav_or_cmd {
                                        if !repeat || matches!(key, KeyCode::ArrowLeft | KeyCode::ArrowRight) {
                                            let act = app.auth_modal.handle_key(key, is_ctrl);
                                            app.handle_auth_modal_action(act);
                                        }
                                    } else if !is_ctrl || app.mod_alt {
                                        if let Some(txt) = text {
                                            for ch in txt.chars() {
                                                app.auth_modal.handle_char(ch);
                                            }
                                        }
                                    }
                                }
                                consumed_by_dialog = true;
                            } else if app.state == app::AppState::PlayerSettings
                                && key != KeyCode::Escape
                                && !(app.player_menu.focus == ui::PlayerMenuFocus::None
                                    && (app.matches_action_press(ActionId::PauseOrCancel, key) || is_fullscreen_key))
                            {
                                if app.player_menu.focus != ui::PlayerMenuFocus::None || key == KeyCode::Tab {
                                    if key == KeyCode::Backspace {
                                        let act = app.player_menu.handle_backspace(&mut app.player_profile);
                                        app.apply_player_menu_action(act);
                                        consumed_by_dialog = true;
                                    } else {
                                        let (handled_k, act) = app.player_menu.handle_key(
                                            key,
                                            is_ctrl,
                                            &mut app.player_profile,
                                        );
                                        app.apply_player_menu_action(act);
                                        if !handled_k && (!is_ctrl || app.mod_alt) {
                                            if let Some(txt) = text {
                                                for ch in txt.chars() {
                                                    let act_c = app.player_menu.handle_char(
                                                        ch,
                                                        &mut app.player_profile,
                                                    );
                                                    app.apply_player_menu_action(act_c);
                                                }
                                            }
                                        }
                                        consumed_by_dialog = true;
                                    }
                                }
                            } else if app.state == app::AppState::Multiplayer && !(is_fullscreen_key && !app.mp_menu.has_text_focus()) {
                                if app.mp_menu.has_text_focus() && key == KeyCode::Backspace {
                                    app.mp_menu.handle_backspace();
                                } else {
                                    let is_nav_or_cmd = matches!(
                                        key,
                                        KeyCode::Escape
                                            | KeyCode::Enter
                                            | KeyCode::Tab
                                            | KeyCode::ArrowLeft
                                            | KeyCode::ArrowRight
                                            | KeyCode::Home
                                            | KeyCode::End
                                            | KeyCode::Delete
                                    ) || (is_ctrl && matches!(key, KeyCode::KeyC | KeyCode::KeyV));
                                    if !app.mp_menu.has_text_focus() || is_nav_or_cmd {
                                        if !repeat || matches!(key, KeyCode::ArrowLeft | KeyCode::ArrowRight) {
                                            let act = app.mp_menu.handle_key(key, is_ctrl);
                                            app.handle_mp_menu_action(act);
                                        }
                                    } else if !is_ctrl || app.mod_alt {
                                        if let Some(txt) = text {
                                            for ch in txt.chars() {
                                                app.mp_menu.handle_char(ch);
                                            }
                                        }
                                    }
                                }
                                consumed_by_dialog = true;
                            } else if app.state == app::AppState::NetworkServer
                                && !(is_fullscreen_key && !app.srv_menu.has_text_focus(app.multiplayer_session.is_some()))
                            {
                                let in_mp = app.multiplayer_session.is_some();
                                if !in_mp && key == KeyCode::Backspace {
                                    app.srv_menu.handle_backspace(false);
                                } else {
                                    let is_nav_or_cmd = matches!(
                                        key,
                                        KeyCode::Escape
                                            | KeyCode::Enter
                                            | KeyCode::Tab
                                            | KeyCode::ArrowLeft
                                            | KeyCode::ArrowRight
                                            | KeyCode::Home
                                            | KeyCode::End
                                            | KeyCode::Delete
                                    ) || (is_ctrl && matches!(key, KeyCode::KeyC | KeyCode::KeyV));
                                    if in_mp || is_nav_or_cmd {
                                        if !repeat || matches!(key, KeyCode::ArrowLeft | KeyCode::ArrowRight) {
                                            let act = app.srv_menu.handle_key(key, is_ctrl, in_mp);
                                            app.handle_srv_menu_action(act);
                                        }
                                    } else if !is_ctrl || app.mod_alt {
                                        if let Some(txt) = text {
                                            for ch in txt.chars() {
                                                app.srv_menu.handle_char(ch, false);
                                            }
                                        }
                                    }
                                }
                                consumed_by_dialog = true;
                            }

                            if !repeat && !consumed_by_dialog {
                                app.handle_key_press(key);
                            }
                        } else {
                            app.keys_pressed.remove(&key);
                            if app.state == app::AppState::ControlsSettings && app.controls_menu.is_capturing() {
                                app.handle_controls_capture_release(key);
                            }
                        }
                    }
                    WindowEvent::RedrawRequested => {
                        redraw_pending = false;
                        let sz = window_context.window.inner_size();
                        if sz.width == 0 || sz.height == 0 {
                            return;
                        }
                        app.render();
                        let t_swap = Instant::now();
                        window_context.swap_buffers();
                        let swap_ms = t_swap.elapsed().as_secs_f32() * 1000.0;
                        crate::render::FrameProfiler::record_cpu(&mut app.profiler.cpu_swap_ms, swap_ms);

                        let frame_span = t_swap.elapsed() + t_swap.saturating_duration_since(last_render_time);
                        last_render_time = Instant::now();
                        let (want_vsync, mon_hz_opt) = app.desired_frame_pacing();
                        if want_vsync && !vsync_bypassed && app.monitor_info.refresh_rate_known {
                            let mon_hz = mon_hz_opt.unwrap_or(60).max(15) as f32;
                            let threshold_sec = 0.78 / mon_hz;
                            if frame_span.as_secs_f32() < threshold_sec {
                                fast_vsync_streak += 1;
                                if fast_vsync_streak >= 12 {
                                    vsync_bypassed = true;
                                    next_frame_deadline = Instant::now();
                                }
                            } else {
                                fast_vsync_streak = 0;
                            }
                        }
                    }
                    _ => {}
                }
            } else {
                match event {
                    WindowEvent::CloseRequested => {
                        elwt.exit();
                    }
                    WindowEvent::Resized(physical_size) => {
                        if physical_size.width > 0 && physical_size.height > 0 {
                            window_context.resize(physical_size.width, physical_size.height);
                            if let Some(ref mut splash) = splash_opt {
                                splash.win_w = physical_size.width as f32;
                                splash.win_h = physical_size.height as f32;
                            }
                        }
                    }
                    WindowEvent::RedrawRequested => {
                        redraw_pending = false;
                        let sz = window_context.window.inner_size();
                        if sz.width > 0 && sz.height > 0 {
                            if let Some(ref mut splash) = splash_opt {
                                splash.render(None);
                                window_context.swap_buffers();
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        Event::DeviceEvent {
            event: DeviceEvent::MouseMotion { delta },
            ..
        } => {
            if let Some(ref mut app) = app_opt {
                if app.mouse_locked
                    && !app.has_blocking_world_task()
                    && !app.media_compress_modal.active
                    && !app.file_dialog.active
                    && !app.auth_modal.is_active()
                    && !app.color_picker.active
                    && !app.portal_inspector.active
                    && !app.cine_menu.active
                {
                    app.camera.process_mouse(delta.0 as f32, delta.1 as f32);
                }
            }
        }
        Event::AboutToWait => {
            if app_opt.is_none() {
                let win_sz = window_context.window.inner_size();
                let is_minimized = win_sz.width == 0 || win_sz.height == 0;
                let assets_opt = if let Some(ref mut splash) = splash_opt {
                    match splash.rx.try_recv() {
                        Ok(assets) => {
                            if !is_minimized {
                                splash.render(Some(0.95));
                                window_context.swap_buffers();
                            }
                            Some(assets)
                        }
                        Err(crossbeam_channel::TryRecvError::Empty) => None,
                        Err(crossbeam_channel::TryRecvError::Disconnected) => {
                            let sz = window_context.window.inner_size();
                            let mut a = App::new(sz.width, sz.height);
                            a.update_monitor_info(window_context.query_monitor_info());
                            app_opt = Some(a);
                            splash_opt = None;
                            last_frame_time = Instant::now();
                            return;
                        }
                    }
                } else {
                    None
                };
                if let Some(assets) = assets_opt {
                    let sz = window_context.window.inner_size();
                    let mut a = App::new_with_startup_assets(sz.width, sz.height, Some(assets));
                    a.update_monitor_info(window_context.query_monitor_info());
                    app_opt = Some(a);
                    splash_opt = None;
                    last_frame_time = Instant::now();
                    if !is_minimized {
                        redraw_pending = true;
                        redraw_requested_at = Some(Instant::now());
                        window_context.window.request_redraw();
                    }
                    return;
                }
                std::thread::sleep(Duration::from_millis(12));
                if !is_minimized {
                    window_context.window.request_redraw();
                }
                return;
            }

            let app = app_opt.as_mut().unwrap();
            if app.should_exit {
                app.player_profile.clamp_valid();
                let _ = app.graphics_settings.save_to_file(config::GRAPHICS_SETTINGS_PATH);
                let _ = app.controls.save_to_file(controls::CONTROLS_SETTINGS_PATH);
                let _ = app.player_profile.save_to_file(render::PLAYER_PROFILE_PATH);
                app.disconnect_from_multiplayer(true);
                elwt.exit();
                return;
            }

            if app.is_rendering_video {
                if app.step_video_render() {
                    window_context.swap_buffers();
                }
                last_frame_time = Instant::now();
                return;
            }

            if app.request_fullscreen_toggle {
                window_context.toggle_fullscreen();
                app.request_fullscreen_toggle = false;
            }

            if app.request_monitor_query
                || monitor_refresh_due.map_or(false, |t| Instant::now() >= t)
                || (app.state == app::AppState::GraphicsSettings
                    && last_periodic_mon_check.elapsed() >= Duration::from_secs(1))
            {
                app.update_monitor_info(window_context.query_monitor_info());
                app.request_monitor_query = false;
                monitor_refresh_due = None;
                last_periodic_mon_check = Instant::now();
            }

            let (want_vsync, target_fps_opt) = app.desired_frame_pacing();
            if app.request_vsync_update || last_vsync_state != Some(want_vsync) {
                window_context.set_vsync(want_vsync);
                last_vsync_state = Some(want_vsync);
                app.request_vsync_update = false;
                vsync_bypassed = false;
                fast_vsync_streak = 0;
                next_frame_deadline = Instant::now();
            }

            if app.request_title_update {
                window_context.set_title("Anterio");
                app.request_title_update = false;
            }

            // Синхронизируем захват и видимость курсора только при изменении состояния
            let should_lock = app.mouse_locked
                && !app.has_blocking_world_task()
                && !app.media_compress_modal.active
                && !app.file_dialog.active
                && !app.auth_modal.is_active()
                && !app.color_picker.active
                && !app.portal_inspector.active
                && !app.cine_menu.active;
            if last_locked_state != Some(should_lock) {
                last_locked_state = Some(should_lock);
                window_context.window.set_cursor_visible(!should_lock);
                let _ = window_context.window.set_cursor_grab(if should_lock {
                    winit::window::CursorGrabMode::Confined
                } else {
                    winit::window::CursorGrabMode::None
                }).or_else(|_| {
                    window_context.window.set_cursor_grab(if should_lock {
                        winit::window::CursorGrabMode::Locked
                    } else {
                        winit::window::CursorGrabMode::None
                    })
                });
            }

            let want_ime = !app.has_blocking_world_task()
                && (app.file_dialog.active
                    || app.auth_modal.has_text_focus()
                    || (app.state == app::AppState::Worlds && app.worlds_menu.has_text_focus())
                    || (app.color_picker.active && app.color_picker.typing_data)
                    || (app.state == app::AppState::PlayerSettings
                        && app.player_menu.focus != ui::PlayerMenuFocus::None)
                    || (app.state == app::AppState::Multiplayer && app.mp_menu.has_text_focus())
                    || (app.state == app::AppState::NetworkServer
                        && app.srv_menu.has_text_focus(app.multiplayer_session.is_some())));
            if last_ime_allowed != Some(want_ime) {
                last_ime_allowed = Some(want_ime);
                window_context.window.set_ime_allowed(want_ime);
            }

            let win_sz = window_context.window.inner_size();
            let is_minimized = win_sz.width == 0 || win_sz.height == 0;
            if !is_minimized && redraw_pending {
                if redraw_requested_at.map_or(false, |t| t.elapsed() < Duration::from_millis(100)) {
                    return;
                }
                redraw_pending = false;
            }

            let sw_cap_fps = if is_minimized {
                Some(target_fps_opt.unwrap_or(60).min(60))
            } else if !want_vsync || vsync_bypassed {
                target_fps_opt
            } else {
                None
            };

            #[cfg(target_os = "windows")]
            win_timer_guard.set_enabled(sw_cap_fps.is_some() && !is_minimized);

            if let Some(cap_fps) = sw_cap_fps {
                let target_period = Duration::from_secs_f64(1.0 / cap_fps.max(1) as f64);
                let now_pre = Instant::now();
                if now_pre < next_frame_deadline {
                    precise_sleep_until(next_frame_deadline);
                }
                let after_sleep = Instant::now();
                if after_sleep.saturating_duration_since(next_frame_deadline) > target_period / 2 {
                    next_frame_deadline = after_sleep + target_period;
                } else {
                    next_frame_deadline += target_period;
                }
            } else {
                next_frame_deadline = Instant::now();
            }

            let now = Instant::now();
            let dt = (now - last_frame_time).as_secs_f32().min(0.1);
            last_frame_time = now;

            app.update(dt);
            if !is_minimized {
                redraw_pending = true;
                redraw_requested_at = Some(Instant::now());
                window_context.window.request_redraw();
            }
        }
        _ => {}
    });
}

#[cfg(target_os = "windows")]
fn ensure_windows_console() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AttachConsole(dw_process_id: u32) -> i32;
        fn AllocConsole() -> i32;
        fn SetStdHandle(n_std_handle: u32, h_handle: *mut std::ffi::c_void) -> i32;
        fn CreateFileW(
            lp_file_name: *const u16,
            dw_desired_access: u32,
            dw_share_mode: u32,
            lp_security_attributes: *const std::ffi::c_void,
            dw_creation_disposition: u32,
            dw_flags_and_attributes: u32,
            h_template_file: *mut std::ffi::c_void,
        ) -> *mut std::ffi::c_void;
    }

    const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;
    const STD_INPUT_HANDLE: u32 = 0xFFFF_FFF6;
    const STD_OUTPUT_HANDLE: u32 = 0xFFFF_FFF5;
    const STD_ERROR_HANDLE: u32 = 0xFFFF_FFF4;

    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_WRITE: u32 = 2;
    const OPEN_EXISTING: u32 = 3;

    unsafe {
        let attached = AttachConsole(ATTACH_PARENT_PROCESS) != 0;
        if !attached {
            let _ = AllocConsole();
        }

        let conin_w: Vec<u16> = "CONIN$\0".encode_utf16().collect();
        let h_in = CreateFileW(
            conin_w.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        );
        if !h_in.is_null() && h_in != (-1isize as *mut std::ffi::c_void) {
            SetStdHandle(STD_INPUT_HANDLE, h_in);
        }

        let conout_w: Vec<u16> = "CONOUT$\0".encode_utf16().collect();
        let h_out = CreateFileW(
            conout_w.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        );
        if !h_out.is_null() && h_out != (-1isize as *mut std::ffi::c_void) {
            SetStdHandle(STD_OUTPUT_HANDLE, h_out);
            SetStdHandle(STD_ERROR_HANDLE, h_out);
        }
    }
}