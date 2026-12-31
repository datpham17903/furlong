//! Runs the interface once per frame, on the picture the game is about to show.

use std::any::Any;
use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Event, OutputCommand, RawInput, Rect, Vec2};
use furlong_ui::settings::Settings;
use furlong_ui::{App, Platform};
use windows::core::{Interface, Result};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::IDXGISwapChain;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetClientRect, GetForegroundWindow, GetWindowThreadProcessId, IsIconic,
};

use super::input::{TextInput, Wants, SHARED};
use super::render::{self, Renderer};
use super::clipboard;
use crate::{api, clock, recorder};

/// The class every Unity game window has.
const WINDOW_CLASS: &str = "UnityWndClass";

/// Races are recorded from this moment on, even if Hachimi Edge has not reported
/// that the game is ready.
const GAME_START: Duration = Duration::from_secs(60);

/// Give up after this many frames in a row that could not be drawn.
const MAX_FAILURES: u32 = 5;

struct Overlay {
    window: HWND,
    app: App,
    /// The settings that the recorder knows.
    recorded_with: Option<Settings>,
    context: egui::Context,
    renderer: Option<Renderer>,
    start: Instant,
    focused: bool,
    text: TextInput,
    failures: u32,
}

enum State {
    Waiting,
    Running(Box<Overlay>),
    /// Something went wrong. The game goes on without the plugin.
    Stopped,
}

/// Only touched while a frame is presented. The Direct3D objects in it are not
/// tied to a thread; only the immediate context must not be used by two threads
/// at once, and the game is inside `Present` here.
struct Global(State);
unsafe impl Send for Global {}

static OVERLAY: Mutex<Global> = Mutex::new(Global(State::Waiting));

/// Called right before the game shows a frame, for each of its swap chains.
pub fn present(swap_chain: *mut c_void) {
    // Never wait here. Skipping a frame does no harm.
    let Ok(mut global) = OVERLAY.try_lock() else { return };
    let state = &mut global.0;
    if matches!(state, State::Stopped) {
        return;
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        let chain = unsafe { IDXGISwapChain::from_raw_borrowed(&swap_chain) };
        chain.map_or(Ok(()), |chain| frame(state, chain))
    }));
    let problem = match result {
        Ok(Ok(())) => return,
        Ok(Err(message)) => message,
        Err(panic) => format!("internal error: {}", panic_message(&*panic)),
    };
    *state = State::Stopped;
    // Gives mouse and keyboard back to the game.
    SHARED.update(&Wants { open: false, pointer: false, keyboard: false, toggle_key: 0, hud_key: 0, area: None });
    if let Some(api) = api::get() {
        api.error(&format!("Furlong has stopped: {problem}"));
        api.notify("Furlong has stopped because of an error. The log has the details.");
    }
}

fn panic_message(panic: &(dyn Any + Send)) -> String {
    let text = panic.downcast_ref::<String>().map(String::as_str);
    text.or(panic.downcast_ref::<&str>().copied()).unwrap_or("unknown").to_owned()
}

/// Whether this is the main window of the game.
fn is_game_window(window: HWND) -> bool {
    let mut process = 0;
    let mut name = [0; 64];
    unsafe {
        GetWindowThreadProcessId(window, Some(&mut process));
        let length = GetClassNameW(window, &mut name).max(0) as usize;
        process == GetCurrentProcessId() && String::from_utf16_lossy(&name[..length]) == WINDOW_CLASS
    }
}

fn frame(state: &mut State, chain: &IDXGISwapChain) -> std::result::Result<(), String> {
    let Ok(desc) = (unsafe { chain.GetDesc() }) else { return Ok(()) };
    let window = desc.OutputWindow;
    let overlay = match state {
        State::Running(overlay) if overlay.window == window => overlay,
        State::Running(_) | State::Stopped => return Ok(()),
        State::Waiting => {
            if !is_game_window(window) {
                return Ok(());
            }
            let overlay = Overlay::new(window)?;
            *state = State::Running(Box::new(overlay));
            return Ok(());
        }
    };
    overlay.frame(chain)
}

/// Pixels per point. Follows the display scale of Windows, but keeps enough
/// room for the results in small windows.
fn scale(dpi: u32, size: [u32; 2]) -> f32 {
    let room = size[0].min(size[1]) as f32 / 540.0;
    (dpi as f32 / 96.0).min(room).clamp(1.0, 4.0)
}

impl Overlay {
    fn new(window: HWND) -> std::result::Result<Self, String> {
        SHARED.attach(window).map_err(|e| format!("cannot read the mouse and keyboard ({e})"))?;
        let folder = api::get().and_then(|api| api.base_dir()).or_else(|| {
            let exe = std::env::current_exe().ok()?;
            Some(exe.parent()?.join("hachimi"))
        });
        Ok(Self {
            window,
            app: App::new(folder.unwrap_or_else(|| PathBuf::from("hachimi")), Platform::Desktop),
            recorded_with: None,
            context: egui::Context::default(),
            renderer: None,
            start: Instant::now(),
            focused: true,
            text: TextInput::default(),
            failures: 0,
        })
    }

    fn frame(&mut self, chain: &IDXGISwapChain) -> std::result::Result<(), String> {
        self.app.poll();
        if self.start.elapsed() > GAME_START {
            recorder::start();
        }
        self.app.recorder = recorder::status();
        if self.recorded_with.as_ref() != Some(self.app.settings()) {
            let settings = self.app.settings();
            recorder::configure(recorder::Config {
                folder: self.app.race_folder(),
                record: settings.record,
                career: settings.record_career,
            });
            self.recorded_with = Some(settings.clone());
        }
        if let Some(race) = recorder::take_next() {
            self.app.start_race(race);
        }
        clock::ask(|| SHARED.post_tick());
        self.app.set_clock(clock::current());
        if crate::take_reset() {
            self.app.reset_layout();
            SHARED.release_all();
        }
        if SHARED.take_hud_toggle() {
            self.app.toggle_hud();
            SHARED.release_all();
        }
        if let Some(api) = api::get() {
            for notice in self.app.take_notices() {
                api.notify(&notice);
            }
        }
        if SHARED.take_toggle() {
            self.app.toggle();
            SHARED.release_all();
        }
        if self.app.is_visible() && !unsafe { IsIconic(self.window) }.as_bool() {
            match self.draw(chain) {
                Ok(()) => self.failures = 0,
                Err(error) => {
                    self.failures += 1;
                    if self.failures >= MAX_FAILURES {
                        return Err(format!("cannot draw ({error})"));
                    }
                    // Start over with new textures, which also helps after the
                    // graphics device was lost.
                    self.reset();
                }
            }
        }
        if !self.app.takes_input() {
            self.update_wants(None);
        }
        Ok(())
    }

    fn reset(&mut self) {
        self.renderer = None;
        self.context = egui::Context::default();
        self.app.reset_graphics();
    }

    fn draw(&mut self, chain: &IDXGISwapChain) -> Result<()> {
        let device: ID3D11Device = unsafe { chain.GetDevice() }?;
        if self.renderer.as_ref().is_some_and(|r| !render::same(r.device(), &device)) {
            self.reset();
        }
        if self.renderer.is_none() {
            self.renderer = Some(Renderer::new(&device)?);
        }
        let picture: ID3D11Texture2D = unsafe { chain.GetBuffer(0) }?;
        let (target, size) = render::target(&device, &picture)?;
        let mut client = RECT::default();
        unsafe { GetClientRect(self.window, &mut client) }?;
        if client.right <= 0 || client.bottom <= 0 {
            return Ok(());
        }

        let ppp = scale(unsafe { GetDpiForWindow(self.window) }, size)
            * self.app.settings().ui_scale;
        let points = vec2(size[0] as f32, size[1] as f32) / ppp;
        // The picture can have another resolution than the window.
        let to_points = points / vec2(client.right as f32, client.bottom as f32);
        let input = self.input(points, ppp, to_points);

        let Self { app, context, renderer, .. } = self;
        let output = context.run_ui(input, |ui| app.show(ui.ctx()));
        for command in &output.platform_output.commands {
            if let OutputCommand::CopyText(text) = command {
                clipboard::write(self.window, text);
            }
        }
        if let Some(renderer) = renderer {
            renderer.set_textures(&output.textures_delta)?;
            let primitives = context.tessellate(output.shapes, output.pixels_per_point);
            renderer.draw(&target, size, output.pixels_per_point, &primitives)?;
            renderer.free_textures(&output.textures_delta);
        }
        self.update_wants(Some(to_points));
        Ok(())
    }

    fn input(&mut self, points: Vec2, ppp: f32, to_points: Vec2) -> RawInput {
        let focused = unsafe { GetForegroundWindow() } == self.window;
        let mut events = Vec::new();
        if focused != self.focused {
            self.focused = focused;
            events.push(Event::WindowFocused(focused));
            if !focused {
                SHARED.release_all();
            }
        }
        events.extend(SHARED.take_events(to_points, &mut self.text));
        // Asking for the position also works when the game gets no messages. The
        // overlay alone does not react to the pointer.
        let watched = focused && self.app.takes_input();
        let pointer = SHARED.pointer(to_points).filter(|_| watched);
        events.push(match pointer {
            Some(position) => Event::PointerMoved(position),
            None => Event::PointerGone,
        });
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), points)),
            max_texture_side: Some(8192),
            time: Some(self.start.elapsed().as_secs_f64()),
            focused,
            events,
            ..RawInput::default()
        };
        if let Some(viewport) = input.viewports.get_mut(&input.viewport_id) {
            viewport.native_pixels_per_point = Some(ppp);
        }
        input
    }

    /// `to_points` turns client pixels into points.
    fn update_wants(&self, to_points: Option<Vec2>) {
        let area = to_points.zip(self.app.window_rect()).map(|(scale, area)| {
            let min = area.min.to_vec2() / scale;
            Rect::from_min_size(min.to_pos2(), area.size() / scale)
        });
        SHARED.update(&Wants {
            open: self.app.takes_input(),
            pointer: self.context.is_pointer_over_egui(),
            keyboard: self.app.wants_keyboard(&self.context),
            toggle_key: self.app.settings().toggle_key,
            hud_key: self.app.settings().hud.key,
            area,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::scale;

    #[test]
    fn small_windows_are_not_scaled_up_too_far() {
        assert_eq!(scale(96, [1920, 1080]), 1.0);
        assert_eq!(scale(144, [2560, 1440]), 1.5);
        assert_eq!(scale(144, [540, 960]), 1.0);
        assert_eq!(scale(192, [3840, 2160]), 2.0);
        // Not aware of the display scale, or unknown.
        assert_eq!(scale(0, [1280, 720]), 1.0);
    }
}
