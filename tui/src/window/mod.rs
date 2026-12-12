//! Fenêtre graphique native borderless pour `sidetty-tui` (`winit` + `softbuffer` + `cosmic-text`).
//!
//! Dessine directement la grille `ratatui` sans barre de titre système, tout en offrant :
//! - déplacement de fenêtre par glisser sur les zones vides de la barre d'onglets ou de la barre d'état ;
//! - double-clic sur la zone vide de la barre d'onglets pour maximiser / restaurer ;
//! - redimensionnement natif Wayland/X11 depuis les bords et coins (6 px) ;
//! - presse-papiers Wayland natif (`smithay-clipboard`) + X11 (`arboard`) ;
//! - plein écran (`F11`), zoom police (`Ctrl++`/`-`/`0`), IME/accents et HiDPI fractionnaire.

mod backend;
mod glyphs;
mod input;
mod render;

use std::io::Write;
use std::num::NonZeroU32;
use std::os::fd::FromRawFd;
use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Terminal;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, Ime, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::ModifiersState;
use winit::raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
use winit::window::{CursorIcon, Fullscreen, Icon, UserAttentionType, Window, WindowAttributes, WindowId};

#[cfg(target_os = "linux")]
use winit::platform::wayland::WindowAttributesExtWayland;
#[cfg(target_os = "linux")]
use winit::platform::x11::WindowAttributesExtX11;

use crate::app::{App, AppEvent, WindowRequest};
use crate::config::Settings;
use crate::util;

use self::backend::WindowBackend;
use self::input::{cursor_for_cell, cursor_for_resize, host_shortcut, resize_direction_at, to_modifiers, to_mouse_button, translate_key, HostAction};
use self::render::{is_blinking_cursor, Renderer};

const FRAME: Duration = Duration::from_millis(16);
const IDLE_TICK: Duration = Duration::from_millis(250);
const CURSOR_BLINK: Duration = Duration::from_millis(530);
const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(380);
const DEFAULT_WINDOW_W: u32 = 1360;
const DEFAULT_WINDOW_H: u32 = 860;
const MIN_WINDOW_W: f64 = 560.0;
const MIN_WINDOW_H: f64 = 360.0;
const ZOOM_STEPS: &[f32] = &[0.7, 0.8, 0.9, 1.0, 1.1, 1.2, 1.35, 1.5, 1.75, 2.0];

/// Lance `sidetty-tui` dans sa propre fenêtre graphique native borderless.
/// Si `ready_fd` est fourni (lancement détaché), y écrit `"OK\n"` dès que la fenêtre est prête.
pub fn run(
    dirs: Vec<PathBuf>,
    settings: Settings,
    config_warning: Option<String>,
    mut ready_fd: Option<i32>,
) -> std::io::Result<()> {
    // Empêche les shells PTY / commandes git lancés par `App::new` d'hériter du tube de démarrage.
    if let Some(fd) = ready_fd {
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags != -1 {
                libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC);
            }
        }
    }
    util::set_window_mode(true);

    let event_loop = match EventLoop::<AppEvent>::with_user_event().build() {
        Ok(el) => el,
        Err(e) => {
            notify_ready(&mut ready_fd, Err(&e.to_string()));
            util::set_window_mode(false);
            return Err(std::io::Error::other(e.to_string()));
        }
    };
    let proxy = event_loop.create_proxy();

    // Relais léger du canal `mpsc` utilisé par `App` et ses fils (PTY, git, agents…) vers la boucle `winit`.
    let (tx, rx) = mpsc::channel::<AppEvent>();
    let bridge_proxy = proxy.clone();
    thread::spawn(move || {
        while let Ok(ev) = rx.recv() {
            if bridge_proxy.send_event(ev).is_err() {
                break;
            }
        }
    });

    let configured_font = settings.font.clone();
    let mut app = App::new(tx, dirs, settings, config_warning);
    app.enhanced_keys = true;

    let mut handler = WindowApp::new(app, configured_font, ready_fd);
    let run_res = event_loop.run_app(&mut handler);

    // Nettoyage ordonné : on arrête l'app et libère le presse-papiers Wayland avant la fin du display.
    handler.cleanup();
    util::clear_wayland_clipboard();
    util::set_window_mode(false);

    run_res.map_err(|e| std::io::Error::other(e.to_string()))
}

struct WindowState {
    window: Arc<Window>,
    _context: softbuffer::Context<Arc<Window>>,
    surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
    renderer: Renderer,
    terminal: Terminal<WindowBackend>,
    last_title: String,
    last_cursor_icon: CursorIcon,
    last_logical_size: (u32, u32),
    maximized: bool,
    /// Session Wayland : le compositeur fournit le menu de la fenêtre (`show_window_menu`).
    wayland: bool,
}

struct WindowApp {
    app: App,
    configured_font: Option<String>,
    ready_fd: Option<i32>,
    state: Option<WindowState>,
    modifiers: ModifiersState,
    cursor_px: PhysicalPosition<f64>,
    last_cell: Option<(u16, u16)>,
    pressed_button: Option<MouseButton>,
    scroll_accum_y: f64,
    last_drag_bar_click: Option<Instant>,
    last_draw: Option<Instant>,
    cursor_blink_on: bool,
    last_blink: Instant,
    cleaned_up: bool,
}

impl WindowApp {
    fn new(app: App, configured_font: Option<String>, ready_fd: Option<i32>) -> Self {
        Self {
            app,
            configured_font,
            ready_fd,
            state: None,
            modifiers: ModifiersState::empty(),
            cursor_px: PhysicalPosition::new(0.0, 0.0),
            last_cell: None,
            pressed_button: None,
            scroll_accum_y: 0.0,
            last_drag_bar_click: None,
            last_draw: None,
            cursor_blink_on: true,
            last_blink: Instant::now(),
            cleaned_up: false,
        }
    }

    fn init_window(&mut self, event_loop: &ActiveEventLoop) -> Result<(), String> {
        let (saved_size, saved_max, saved_scale) = self.app.window_geometry();
        let (init_w, init_h) = saved_size
            .filter(|&(w, h)| w >= 400 && h >= 260 && w <= 16384 && h <= 16384)
            .unwrap_or((DEFAULT_WINDOW_W, DEFAULT_WINDOW_H));
        let init_max = saved_max.unwrap_or(false);
        let init_scale = saved_scale.unwrap_or(1.0).clamp(0.6, 2.5);
        let title = self.app.window_title();

        let mut attrs = WindowAttributes::default()
            .with_title(title.clone())
            .with_decorations(false)
            .with_inner_size(LogicalSize::new(init_w as f64, init_h as f64))
            .with_min_inner_size(LogicalSize::new(MIN_WINDOW_W, MIN_WINDOW_H))
            .with_maximized(init_max);

        if let Some(icon) = build_window_icon() {
            attrs = attrs.with_window_icon(Some(icon));
        }

        #[cfg(target_os = "linux")]
        {
            attrs = WindowAttributesExtWayland::with_name(attrs, "io.github.LambertMondo.Sidetty", "sidetty-tui");
            attrs = WindowAttributesExtX11::with_name(attrs, "sidetty-tui", "Sidetty");
        }

        let window = Arc::new(event_loop.create_window(attrs).map_err(|e| e.to_string())?);
        window.set_ime_allowed(true);

        // Active le presse-papiers Wayland natif (`wl_data_device`) si on est sur Wayland.
        let mut wayland = false;
        if let Ok(handle) = window.display_handle() {
            if let RawDisplayHandle::Wayland(wl) = handle.as_raw() {
                wayland = true;
                unsafe { util::init_wayland_clipboard(wl.display.as_ptr()) };
            }
        }

        let context = softbuffer::Context::new(window.clone()).map_err(|e| e.to_string())?;
        let mut surface = softbuffer::Surface::new(&context, window.clone()).map_err(|e| e.to_string())?;

        let scale_factor = window.scale_factor() as f32;
        let phys = window.inner_size();
        let w = phys.width.max(1);
        let h = phys.height.max(1);
        let _ = surface.resize(NonZeroU32::new(w).unwrap(), NonZeroU32::new(h).unwrap());

        let mut renderer = Renderer::new(self.configured_font.as_deref(), init_scale, scale_factor);
        let metrics = renderer.resize_surface(w as usize, h as usize);
        self.app.cell_px = (metrics.cell_w.min(u16::MAX as usize) as u16, metrics.cell_h.min(u16::MAX as usize) as u16);

        let backend = WindowBackend::new(
            metrics.cols,
            metrics.rows,
            w.min(u16::MAX as u32) as u16,
            h.min(u16::MAX as u32) as u16,
        );
        let terminal = Terminal::new(backend).map_err(|e| e.to_string())?;

        self.state = Some(WindowState {
            window: window.clone(),
            _context: context,
            surface,
            renderer,
            terminal,
            last_title: title,
            last_cursor_icon: CursorIcon::Default,
            last_logical_size: (init_w, init_h),
            maximized: init_max,
            wayland,
        });
        self.app.window_maximized = init_max;

        self.app.dirty = true;
        self.draw_frame();
        window.request_redraw();
        Ok(())
    }

    fn sync_grid_after_resize(&mut self, phys: PhysicalSize<u32>) {
        let Some(st) = self.state.as_mut() else { return };
        let w = phys.width.max(1);
        let h = phys.height.max(1);
        let _ = st.surface.resize(NonZeroU32::new(w).unwrap(), NonZeroU32::new(h).unwrap());

        let metrics = st.renderer.resize_surface(w as usize, h as usize);
        self.app.cell_px = (metrics.cell_w.min(u16::MAX as usize) as u16, metrics.cell_h.min(u16::MAX as usize) as u16);

        let old_cols = st.terminal.backend().cols();
        let old_rows = st.terminal.backend().rows();
        st.terminal.backend_mut().resize(
            metrics.cols,
            metrics.rows,
            w.min(u16::MAX as u32) as u16,
            h.min(u16::MAX as u32) as u16,
        );
        let _ = st.terminal.autoresize();

        let maximized = st.window.is_maximized();
        let fullscreen = st.window.fullscreen().is_some();
        st.maximized = maximized;
        self.app.window_maximized = maximized;
        if !maximized && !fullscreen {
            let logical = phys.to_logical::<u32>(st.window.scale_factor());
            if logical.width >= 400 && logical.height >= 260 {
                st.last_logical_size = (logical.width, logical.height);
            }
        }
        if old_cols != metrics.cols || old_rows != metrics.rows {
            self.app.handle(AppEvent::Input(Event::Resize(metrics.cols, metrics.rows)));
        }
        self.app.dirty = true;
    }

    fn apply_zoom(&mut self, delta: i32) {
        let Some(st) = self.state.as_mut() else { return };
        let current = st.renderer.font_scale();
        let next = if delta == 0 {
            1.0
        } else if delta > 0 {
            ZOOM_STEPS.iter().copied().find(|&s| s > current + 0.01).unwrap_or(*ZOOM_STEPS.last().unwrap())
        } else {
            ZOOM_STEPS.iter().rev().copied().find(|&s| s < current - 0.01).unwrap_or(ZOOM_STEPS[0])
        };
        if !st.renderer.set_font_scale(next) {
            return;
        }
        let metrics = st.renderer.metrics();
        self.app.cell_px = (metrics.cell_w.min(u16::MAX as usize) as u16, metrics.cell_h.min(u16::MAX as usize) as u16);
        st.terminal.backend_mut().resize(
            metrics.cols,
            metrics.rows,
            metrics.surface_w.min(u16::MAX as usize) as u16,
            metrics.surface_h.min(u16::MAX as usize) as u16,
        );
        let _ = st.terminal.autoresize();
        self.app.handle(AppEvent::Input(Event::Resize(metrics.cols, metrics.rows)));
        self.app.set_window_geometry(None, None, Some(next));
        self.app.dirty = true;
        st.window.request_redraw();
    }

    fn draw_frame(&mut self) {
        let Some(st) = self.state.as_mut() else { return };
        match self.app.take_window_request() {
            Some(WindowRequest::Minimize) => st.window.set_minimized(true),
            Some(WindowRequest::ToggleMaximize) => st.window.set_maximized(!st.window.is_maximized()),
            Some(WindowRequest::Focus) => st.window.focus_window(),
            Some(WindowRequest::ToggleFullscreen) => {
                let next = if st.window.fullscreen().is_some() { None } else { Some(Fullscreen::Borderless(None)) };
                st.window.set_fullscreen(next);
            }
            None => {}
        }
        let _ = st.terminal.draw(|f| self.app.render(f));

        let title = self.app.window_title();
        if title != st.last_title {
            st.window.set_title(&title);
            st.last_title = title;
        }
        if self.app.take_bell_triggered() && !self.app.focused_window {
            st.window.request_user_attention(Some(UserAttentionType::Informational));
        }

        let cursor_style = self.app.cursor_style();
        let border_frame = st.window.fullscreen().is_none() && !st.window.is_maximized();
        st.renderer.render(
            st.terminal.backend_mut(),
            self.app.theme.as_ref(),
            cursor_style,
            self.cursor_blink_on,
            self.app.focused_window,
            border_frame,
        );

        let metrics = st.renderer.metrics();
        if let (Some(w), Some(h)) = (NonZeroU32::new(metrics.surface_w as u32), NonZeroU32::new(metrics.surface_h as u32)) {
            let src = st.renderer.pixels();
            let mut presented = false;
            if let Ok(mut buffer) = st.surface.buffer_mut() {
                if buffer.len() == src.len() {
                    buffer.copy_from_slice(src);
                    let _ = buffer.present();
                    presented = true;
                }
            }
            if !presented && st.surface.resize(w, h).is_ok() {
                if let Ok(mut buffer) = st.surface.buffer_mut() {
                    if buffer.len() == src.len() {
                        buffer.copy_from_slice(src);
                        let _ = buffer.present();
                    }
                }
            }
        }
        self.app.dirty = false;
        self.last_draw = Some(Instant::now());
    }

    fn update_cursor_icon(&mut self) {
        let Some(st) = self.state.as_mut() else { return };
        let phys = st.window.inner_size();
        let max_or_fs = st.window.is_maximized() || st.window.fullscreen().is_some();
        let icon = if let Some(dir) = resize_direction_at(
            self.cursor_px.x,
            self.cursor_px.y,
            phys.width as f64,
            phys.height as f64,
            st.window.scale_factor(),
            max_or_fs,
        ) {
            cursor_for_resize(dir)
        } else {
            let (col, row) = st.renderer.pixel_to_cell(self.cursor_px.x, self.cursor_px.y);
            cursor_for_cell(&self.app, col, row, self.modifiers.control_key())
        };
        if icon != st.last_cursor_icon {
            st.window.set_cursor(icon);
            st.last_cursor_icon = icon;
        }
    }

    fn reset_blink(&mut self) {
        self.cursor_blink_on = true;
        self.last_blink = Instant::now();
    }

    fn cleanup(&mut self) {
        if self.cleaned_up {
            return;
        }
        self.cleaned_up = true;
        if let Some(st) = self.state.as_ref() {
            self.app.set_window_geometry(
                Some(st.last_logical_size),
                Some(st.maximized),
                Some(st.renderer.font_scale()),
            );
        }
        self.app.shutdown();
        self.state = None;
    }
}

impl ApplicationHandler<AppEvent> for WindowApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }
        match self.init_window(event_loop) {
            Ok(()) => notify_ready(&mut self.ready_fd, Ok(())),
            Err(err) => {
                notify_ready(&mut self.ready_fd, Err(&err));
                eprintln!("sidetty-tui : impossible d'ouvrir la fenêtre ({err})");
                event_loop.exit();
            }
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: AppEvent) {
        self.app.handle(event);
        if self.app.quit {
            self.cleanup();
            event_loop.exit();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _window_id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                self.app.quit = true;
                self.cleanup();
                event_loop.exit();
            }
            WindowEvent::Resized(new_size) => {
                if new_size.width > 0 && new_size.height > 0 {
                    self.sync_grid_after_resize(new_size);
                    if let Some(st) = self.state.as_ref() {
                        st.window.request_redraw();
                    }
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if let Some(st) = self.state.as_mut() {
                    if st.renderer.set_scale_factor(scale_factor as f32) {
                        let phys = st.window.inner_size();
                        self.sync_grid_after_resize(phys);
                        if let Some(st) = self.state.as_ref() {
                            st.window.request_redraw();
                        }
                    }
                }
            }
            WindowEvent::Focused(focused) => {
                self.reset_blink();
                let ev = if focused { Event::FocusGained } else { Event::FocusLost };
                self.app.handle(AppEvent::Input(ev));
                if let Some(st) = self.state.as_mut() {
                    st.terminal.backend_mut().mark_all_dirty();
                    st.window.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(new_mods) => {
                self.modifiers = new_mods.state();
                self.update_cursor_icon();
            }
            WindowEvent::KeyboardInput { event: key_ev, is_synthetic: false, .. } => {
                if key_ev.state == ElementState::Pressed {
                    self.reset_blink();
                }
                if let Some(action) = host_shortcut(&key_ev, self.modifiers) {
                    match action {
                        HostAction::ToggleFullscreen => {
                            if let Some(st) = self.state.as_ref() {
                                let next = if st.window.fullscreen().is_some() {
                                    None
                                } else {
                                    Some(Fullscreen::Borderless(None))
                                };
                                st.window.set_fullscreen(next);
                            }
                        }
                        HostAction::ZoomIn => self.apply_zoom(1),
                        HostAction::ZoomOut => self.apply_zoom(-1),
                        HostAction::ZoomReset => self.apply_zoom(0),
                        HostAction::Copy => {
                            self.app.copy_active_selection();
                        }
                        HostAction::Paste => {
                            if let Some(text) = self.app.read_clipboard_text() {
                                if !text.is_empty() {
                                    self.app.handle(AppEvent::Input(Event::Paste(text)));
                                }
                            }
                        }
                    }
                    return;
                }
                if let Some(ev) = translate_key(&key_ev, self.modifiers) {
                    self.app.handle(AppEvent::Input(ev));
                }
            }
            WindowEvent::Ime(Ime::Commit(text)) => {
                if text.is_empty() {
                    return;
                }
                self.reset_blink();
                let mut chars = text.chars();
                if let (Some(ch), None) = (chars.next(), chars.next()) {
                    self.app.handle(AppEvent::Input(Event::Key(KeyEvent::new(
                        KeyCode::Char(ch),
                        KeyModifiers::NONE,
                    ))));
                } else {
                    self.app.handle(AppEvent::Input(Event::Paste(text)));
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor_px = position;
                let Some(st) = self.state.as_ref() else { return };
                let (col, row) = st.renderer.pixel_to_cell(position.x, position.y);
                self.update_cursor_icon();

                if let Some(button) = self.pressed_button {
                    if self.last_cell != Some((col, row)) {
                        self.last_cell = Some((col, row));
                        self.app.handle(AppEvent::Input(Event::Mouse(MouseEvent {
                            kind: MouseEventKind::Drag(button),
                            column: col,
                            row,
                            modifiers: to_modifiers(self.modifiers),
                        })));
                    }
                } else if self.last_cell != Some((col, row)) {
                    self.last_cell = Some((col, row));
                    self.app.handle(AppEvent::Input(Event::Mouse(MouseEvent {
                        kind: MouseEventKind::Moved,
                        column: col,
                        row,
                        modifiers: to_modifiers(self.modifiers),
                    })));
                }
            }
            WindowEvent::CursorLeft { .. } => {
                self.last_cell = None;
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let Some(cbtn) = to_mouse_button(button) else { return };
                let Some(st) = self.state.as_ref() else { return };
                let phys = st.window.inner_size();
                let scale = st.window.scale_factor();
                let max_or_fs = st.window.is_maximized() || st.window.fullscreen().is_some();
                let (col, row) = st.renderer.pixel_to_cell(self.cursor_px.x, self.cursor_px.y);
                let total_rows = st.renderer.metrics().rows;

                if state == ElementState::Pressed && cbtn == MouseButton::Left {
                    // 1. Bordures / coins de la fenêtre borderless -> redimensionnement natif.
                    if let Some(dir) = resize_direction_at(
                        self.cursor_px.x,
                        self.cursor_px.y,
                        phys.width as f64,
                        phys.height as f64,
                        scale,
                        max_or_fs,
                    ) {
                        let _ = st.window.drag_resize_window(dir);
                        return;
                    }
                    // 2. Zone vide de la barre d'onglets ou barre d'état -> déplacement / double-clic maximiser.
                    if self.app.is_window_drag_cell(col, row, total_rows) {
                        let now = Instant::now();
                        if row == 0
                            && self
                                .last_drag_bar_click
                                .is_some_and(|t| now.duration_since(t) <= DOUBLE_CLICK_WINDOW)
                        {
                            self.last_drag_bar_click = None;
                            st.window.set_maximized(!st.window.is_maximized());
                            return;
                        }
                        self.last_drag_bar_click = if row == 0 { Some(now) } else { None };
                        let _ = st.window.drag_window();
                        return;
                    }
                }
                // Clic droit sur un espace vide : menu de la fenêtre du bureau (Wayland), sinon le
                // petit menu de sidetty (X11, où winit ne sait pas demander celui du bureau).
                if state == ElementState::Pressed
                    && cbtn == MouseButton::Right
                    && self.app.is_window_drag_cell(col, row, total_rows)
                {
                    if st.wayland {
                        st.window.show_window_menu(self.cursor_px);
                    } else {
                        self.app.open_window_menu(col, row);
                    }
                    return;
                }

                let kind = match state {
                    ElementState::Pressed => {
                        self.pressed_button = Some(cbtn);
                        self.last_cell = Some((col, row));
                        MouseEventKind::Down(cbtn)
                    }
                    ElementState::Released => {
                        if self.pressed_button == Some(cbtn) {
                            self.pressed_button = None;
                        }
                        MouseEventKind::Up(cbtn)
                    }
                };
                self.app.handle(AppEvent::Input(Event::Mouse(MouseEvent {
                    kind,
                    column: col,
                    row,
                    modifiers: to_modifiers(self.modifiers),
                })));
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let Some(st) = self.state.as_ref() else { return };
                let (col, row) = st.renderer.pixel_to_cell(self.cursor_px.x, self.cursor_px.y);
                let cell_h = st.renderer.metrics().cell_h.max(1) as f64;
                let steps = match delta {
                    MouseScrollDelta::LineDelta(_, y) => {
                        if y > 0.0 {
                            y.ceil() as i32
                        } else if y < 0.0 {
                            y.floor() as i32
                        } else {
                            0
                        }
                    }
                    MouseScrollDelta::PixelDelta(pos) => {
                        self.scroll_accum_y += pos.y / cell_h;
                        let whole = self.scroll_accum_y.trunc() as i32;
                        self.scroll_accum_y -= whole as f64;
                        whole
                    }
                };
                let count = steps.unsigned_abs().min(10);
                let kind = if steps > 0 { MouseEventKind::ScrollUp } else { MouseEventKind::ScrollDown };
                for _ in 0..count {
                    self.app.handle(AppEvent::Input(Event::Mouse(MouseEvent {
                        kind,
                        column: col,
                        row,
                        modifiers: to_modifiers(self.modifiers),
                    })));
                }
            }
            WindowEvent::RedrawRequested => {
                self.draw_frame();
            }
            _ => {}
        }

        if self.app.quit {
            self.cleanup();
            event_loop.exit();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.app.tick();
        if self.app.quit {
            self.cleanup();
            event_loop.exit();
            return;
        }

        let now = Instant::now();
        let blinking = self.app.focused_window && is_blinking_cursor(self.app.cursor_style());
        if blinking && now.duration_since(self.last_blink) >= CURSOR_BLINK {
            self.cursor_blink_on = !self.cursor_blink_on;
            self.last_blink = now;
            self.app.dirty = true;
        }

        if self.app.dirty {
            let ready = self.last_draw.is_none_or(|t| now.duration_since(t) >= FRAME);
            if ready {
                if let Some(st) = self.state.as_ref() {
                    st.window.request_redraw();
                }
                event_loop.set_control_flow(ControlFlow::WaitUntil(now + IDLE_TICK));
            } else if let Some(last) = self.last_draw {
                event_loop.set_control_flow(ControlFlow::WaitUntil(last + FRAME));
            }
        } else {
            let mut next = now + IDLE_TICK;
            if blinking {
                next = next.min(self.last_blink + CURSOR_BLINK);
            }
            event_loop.set_control_flow(ControlFlow::WaitUntil(next));
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.cleanup();
    }
}

fn notify_ready(ready_fd: &mut Option<i32>, status: Result<(), &str>) {
    let Some(fd) = ready_fd.take() else { return };
    // SAFETY: `fd` provient d'un pipe créé par le processus lanceur parent pour cette instance.
    let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
    let msg = match status {
        Ok(()) => "OK\n".to_string(),
        Err(e) => format!("ERR:{e}\n"),
    };
    let _ = file.write_all(msg.as_bytes());
    let _ = file.flush();
}

/// Petite icône RGBA 32×32 (style Sidetty : fond sombre, sidebar violette, terminal cyan/orange)
/// utilisée pour X11 et les compositeurs qui n'associent pas encore l'icône via `.desktop`.
fn build_window_icon() -> Option<Icon> {
    const N: usize = 32;
    let mut rgba = vec![0u8; N * N * 4];
    let set = |buf: &mut [u8], x: usize, y: usize, c: [u8; 4]| {
        let i = (y * N + x) * 4;
        buf[i..i + 4].copy_from_slice(&c);
    };
    for y in 0..N {
        for x in 0..N {
            // Coins légèrement arrondis (rayon 5 px).
            let dx = if x < 5 { 5 - x } else if x >= N - 5 { x - (N - 6) } else { 0 };
            let dy = if y < 5 { 5 - y } else if y >= N - 5 { y - (N - 6) } else { 0 };
            if dx * dx + dy * dy > 26 {
                continue;
            }
            let bg = if x == 0 || y == 0 || x == N - 1 || y == N - 1 {
                [0x48, 0x45, 0x56, 0xff]
            } else if x < 10 {
                [0x28, 0x24, 0x38, 0xff]
            } else {
                [0x1d, 0x1d, 0x20, 0xff]
            };
            set(&mut rgba, x, y, bg);
        }
    }
    // Séparateur sidebar | terminal
    for y in 2..(N - 2) {
        set(&mut rgba, 10, y, [0x4b, 0x46, 0x5c, 0xff]);
    }
    // Pastilles git dans la sidebar
    for &(y, c) in &[
        (8usize, [0x8b, 0x5c, 0xf6, 0xff]),
        (14, [0x2e, 0xc2, 0x7e, 0xff]),
        (20, [0xf5, 0xc2, 0x11, 0xff]),
    ] {
        for dy in 0..3 {
            for dx in 0..4 {
                set(&mut rgba, 3 + dx, y + dy, c);
            }
        }
    }
    // Invite « >_ » dans le terminal (cyan + orange)
    for i in 0..5 {
        set(&mut rgba, 14 + i, 10 + i, [0x33, 0xc7, 0xde, 0xff]);
        set(&mut rgba, 14 + i, 18 - i, [0x33, 0xc7, 0xde, 0xff]);
        set(&mut rgba, 15 + i, 10 + i, [0x33, 0xc7, 0xde, 0xff]);
        set(&mut rgba, 15 + i, 18 - i, [0x33, 0xc7, 0xde, 0xff]);
    }
    for x in 22..28 {
        set(&mut rgba, x, 18, [0xf9, 0x73, 0x16, 0xff]);
        set(&mut rgba, x, 19, [0xf9, 0x73, 0x16, 0xff]);
    }
    Icon::from_rgba(rgba, N as u32, N as u32).ok()
}

#[cfg(test)]
mod tests {
    use super::input::{resize_direction_at, to_modifiers};
    use super::render::parse_font_spec;
    use ratatui::crossterm::event::KeyModifiers;
    use winit::keyboard::ModifiersState;
    use winit::window::ResizeDirection;

    #[test]
    fn font_spec_parses_family_and_point_size() {
        assert_eq!(parse_font_spec("Ubuntu Sans Mono 11"), (Some("Ubuntu Sans Mono".into()), Some(11.0)));
        assert_eq!(parse_font_spec("'JetBrains Mono 10.5'"), (Some("JetBrains Mono".into()), Some(10.5)));
        assert_eq!(parse_font_spec("Fira Code"), (Some("Fira Code".into()), None));
        assert_eq!(parse_font_spec("  "), (None, None));
    }

    #[test]
    fn resize_edges_and_corners_detected_cleanly() {
        assert_eq!(resize_direction_at(2.0, 2.0, 1000.0, 800.0, 1.0, false), Some(ResizeDirection::NorthWest));
        assert_eq!(resize_direction_at(998.0, 798.0, 1000.0, 800.0, 1.0, false), Some(ResizeDirection::SouthEast));
        assert_eq!(resize_direction_at(2.0, 400.0, 1000.0, 800.0, 1.0, false), Some(ResizeDirection::West));
        assert_eq!(resize_direction_at(500.0, 2.0, 1000.0, 800.0, 1.0, false), Some(ResizeDirection::North));
        assert_eq!(resize_direction_at(500.0, 400.0, 1000.0, 800.0, 1.0, false), None);
        assert_eq!(resize_direction_at(2.0, 2.0, 1000.0, 800.0, 1.0, true), None);
    }

    #[test]
    fn modifiers_mapping_preserves_all_bits() {
        let m = ModifiersState::CONTROL | ModifiersState::ALT | ModifiersState::SHIFT;
        let out = to_modifiers(m);
        assert!(out.contains(KeyModifiers::CONTROL));
        assert!(out.contains(KeyModifiers::ALT));
        assert!(out.contains(KeyModifiers::SHIFT));
    }

    #[test]
    fn renderer_paints_app_frame_with_borders_text_and_cursor() {
        use super::backend::WindowBackend;
        use super::render::Renderer;
        use crate::app::tests::test_app_with_projects;
        use ratatui::crossterm::cursor::SetCursorStyle;
        use ratatui::Terminal;

        let mut renderer = Renderer::new(None, 1.0, 1.0);
        let metrics = renderer.resize_surface(1280, 760);
        assert!(metrics.cols >= 80 && metrics.rows >= 24);

        let backend = WindowBackend::new(metrics.cols, metrics.rows, 1280, 760);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut app = test_app_with_projects();
        terminal.draw(|f| app.render(f)).unwrap();
        renderer.render(terminal.backend_mut(), app.theme.as_ref(), SetCursorStyle::SteadyBlock, true, true, true);

        let pixels = renderer.pixels();
        assert_eq!(pixels.len(), 1280 * 760);
        let bg = pixels[2 * 1280 + 2];
        let non_bg = pixels.iter().filter(|&&p| p != bg).count();
        assert!(non_bg > 5000, "le rendu doit contenir le texte, les bordures et les badges (non_bg={non_bg})");
        // Bordure fine 1 px tout autour de la fenêtre borderless.
        assert_ne!(pixels[0], bg);
        assert_ne!(pixels[1280 * 760 - 1], bg);

        // Si SIDETTY_DUMP_PPM est défini (pour inspection visuelle), exporte l'image.
        if let Ok(path) = std::env::var("SIDETTY_DUMP_PPM") {
            let mut out = format!("P6\n{} {}\n255\n", metrics.surface_w, metrics.surface_h).into_bytes();
            out.reserve(pixels.len() * 3);
            for &px in pixels {
                out.push(((px >> 16) & 0xff) as u8);
                out.push(((px >> 8) & 0xff) as u8);
                out.push((px & 0xff) as u8);
            }
            let _ = std::fs::write(path, out);
        }
    }
}
