use glutin::config::ConfigTemplateBuilder;
use glutin::context::{ContextApi, ContextAttributesBuilder, PossiblyCurrentContext, Version};
use glutin::display::GetGlDisplay;
use glutin::prelude::*;
use glutin::surface::{Surface, WindowSurface};
use glutin_winit::{DisplayBuilder, GlWindow};
use raw_window_handle::HasRawWindowHandle;
use std::num::NonZeroU32;
use winit::dpi::LogicalSize;
use winit::event_loop::EventLoop;
use winit::window::{Icon, Window, WindowBuilder};

use crate::config::{DEFAULT_WINDOW_HEIGHT, DEFAULT_WINDOW_WIDTH, MonitorDisplayInfo, WINDOW_TITLE};

fn load_app_icon() -> Option<Icon> {
    let bytes = std::fs::read("icon.ico")
        .ok()
        .unwrap_or_else(|| include_bytes!("../icon.ico").to_vec());
    let img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Ico).ok()?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Icon::from_rgba(rgba.into_raw(), w, h).ok()
}

pub struct WindowContext {
    pub window: Window,
    pub gl_context: PossiblyCurrentContext,
    pub gl_surface: Surface<WindowSurface>,
}

impl WindowContext {
    pub fn new(event_loop: &EventLoop<()>) -> Result<Self, String> {
        let icon = load_app_icon();
        let window_builder = WindowBuilder::new()
            .with_title(WINDOW_TITLE)
            .with_inner_size(LogicalSize::new(
                DEFAULT_WINDOW_WIDTH as f64,
                DEFAULT_WINDOW_HEIGHT as f64,
            ))
            .with_min_inner_size(LogicalSize::new(960.0, 720.0))
            .with_window_icon(icon.clone());

        #[cfg(target_os = "windows")]
        let window_builder = {
            use winit::platform::windows::WindowBuilderExtWindows;
            window_builder.with_taskbar_icon(icon)
        };

        let template = ConfigTemplateBuilder::new()
            .with_alpha_size(8)
            .with_depth_size(24)
            .with_stencil_size(8);

        let display_builder = DisplayBuilder::new().with_window_builder(Some(window_builder));

        let (window, gl_config) = display_builder
            .build(event_loop, template, |configs| {
                configs
                    .reduce(|accum, config| {
                        if config.num_samples() > accum.num_samples() {
                            config
                        } else {
                            accum
                        }
                    })
                    .unwrap()
            })
            .map_err(|e| format!("Failed to build display: {e}"))?;

        let window = window.ok_or_else(|| "Failed to create winit window".to_string())?;
        let raw_window_handle = window.raw_window_handle();
        let gl_display = gl_config.display();

        let context_attributes = ContextAttributesBuilder::new()
            .with_context_api(ContextApi::OpenGl(Some(Version::new(3, 3))))
            .build(Some(raw_window_handle));

        let not_current_gl_context = unsafe {
            gl_display
                .create_context(&gl_config, &context_attributes)
                .map_err(|e| format!("Failed to create OpenGL context: {e}"))?
        };

        let surface_attrs = window.build_surface_attributes(Default::default());

        let gl_surface = unsafe {
            gl_display
                .create_window_surface(&gl_config, &surface_attrs)
                .map_err(|e| format!("Failed to create window surface: {e}"))?
        };

        let gl_context = not_current_gl_context
            .make_current(&gl_surface)
            .map_err(|e| format!("Failed to make context current: {e}"))?;

        // Загрузка указателей функций OpenGL
        gl::load_with(|symbol| {
            let symbol = std::ffi::CString::new(symbol).unwrap();
            gl_display.get_proc_address(symbol.as_c_str()).cast()
        });

        // Настройка VSync по умолчанию
        let _ = gl_surface.set_swap_interval(
            &gl_context,
            glutin::surface::SwapInterval::Wait(NonZeroU32::new(1).unwrap()),
        );

        Ok(Self {
            window,
            gl_context,
            gl_surface,
        })
    }

    pub fn set_vsync(&self, enabled: bool) {
        let interval = if enabled {
            glutin::surface::SwapInterval::Wait(NonZeroU32::new(1).unwrap())
        } else {
            glutin::surface::SwapInterval::DontWait
        };
        let _ = self.gl_surface.set_swap_interval(&self.gl_context, interval);
    }

    pub fn toggle_fullscreen(&self) {
        if self.window.fullscreen().is_some() {
            self.window.set_fullscreen(None);
        } else {
            self.window.set_fullscreen(Some(winit::window::Fullscreen::Borderless(None)));
        }
    }

    pub fn set_title(&self, title: &str) {
        self.window.set_title(title);
    }

    pub fn resize(&self, width: u32, height: u32) {
        if let (Some(w), Some(h)) = (NonZeroU32::new(width.max(1)), NonZeroU32::new(height.max(1))) {
            self.gl_surface.resize(&self.gl_context, w, h);
            unsafe {
                gl::Viewport(0, 0, width as i32, height as i32);
            }
        }
    }
    pub fn query_monitor_info(&self) -> MonitorDisplayInfo {
        let monitor = self
            .window
            .current_monitor()
            .or_else(|| self.window.primary_monitor())
            .or_else(|| self.window.available_monitors().next());

        let mut current_width = DEFAULT_WINDOW_WIDTH;
        let mut current_height = DEFAULT_WINDOW_HEIGHT;
        let mut current_refresh_hz = 0u32;
        let mut refresh_rate_known = false;
        let mut refresh_set = std::collections::BTreeSet::new();
        let mut res_set = std::collections::BTreeSet::new();

        if let Some(mon) = monitor {
            let m_size = mon.size();
            if m_size.width > 0 && m_size.height > 0 {
                current_width = m_size.width;
                current_height = m_size.height;
                res_set.insert((m_size.width, m_size.height));
            }

            if let Some(mhz) = mon.refresh_rate_millihertz() {
                let hz = (mhz + 500) / 1000;
                if hz >= 15 && hz <= 1000 {
                    current_refresh_hz = hz;
                    refresh_rate_known = true;
                    refresh_set.insert(hz);
                }
            }

            let mut max_hz_for_cur_size = 0u32;
            let mut max_hz_any = 0u32;
            for vm in mon.video_modes() {
                let vsz = vm.size();
                let hz = (vm.refresh_rate_millihertz() + 500) / 1000;
                if vsz.width >= 320 && vsz.height >= 200 {
                    res_set.insert((vsz.width, vsz.height));
                }
                if hz >= 15 && hz <= 1000 {
                    refresh_set.insert(hz);
                    max_hz_any = max_hz_any.max(hz);
                    if vsz.width == current_width && vsz.height == current_height {
                        max_hz_for_cur_size = max_hz_for_cur_size.max(hz);
                    }
                }
            }

            if current_refresh_hz == 0 {
                if max_hz_for_cur_size > 0 {
                    current_refresh_hz = max_hz_for_cur_size;
                    refresh_rate_known = true;
                } else if max_hz_any > 0 {
                    current_refresh_hz = max_hz_any;
                    refresh_rate_known = true;
                } else {
                    current_refresh_hz = 60;
                }
            }
        } else {
            current_refresh_hz = 60;
        }

        if refresh_set.is_empty() {
            refresh_set.insert(current_refresh_hz);
        }

        MonitorDisplayInfo {
            current_width,
            current_height,
            current_refresh_hz,
            refresh_rate_known,
            supported_refresh_rates: refresh_set.into_iter().collect(),
            supported_resolutions: res_set.into_iter().collect(),
        }
    }

    pub fn swap_buffers(&self) {
        let _ = self.gl_surface.swap_buffers(&self.gl_context);
    }
}