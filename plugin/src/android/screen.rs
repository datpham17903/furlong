//! Runs the interface on its own thread and draws it on the layer.

use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use egui::{pos2, vec2, RawInput, Rect};
use furlong_ui::settings::Settings;
use furlong_ui::{App, Platform};

use super::egl::Egl;
use super::java::Layer;
use super::touch::{Fingers, Grab, SHARED};
use crate::{api, clock, recorder};

/// Time between frames while somebody uses the window.
const SMOOTH: Duration = Duration::from_millis(16);
/// Time between frames of the overlay. Saves power, and the numbers stay readable.
const OVERLAY: Duration = Duration::from_millis(33);
/// Time between looking for something to do.
const IDLE: Duration = Duration::from_millis(100);

/// Points across the shorter side of a phone.
const POINTS_ACROSS: f32 = 600.0;

/// Give up after this many frames in a row that could not be drawn.
const MAX_FAILURES: u32 = 10;

/// The surface that Android has made for us.
pub struct Window {
    /// An `ANativeWindow`.
    pub handle: *mut c_void,
    pub size: [u32; 2],
    /// Pixels per 1/160 inch.
    pub density: f32,
}
// It counts its users and may be handed to another thread.
unsafe impl Send for Window {}

impl Drop for Window {
    fn drop(&mut self) {
        unsafe { ANativeWindow_release(self.handle) };
    }
}

#[link(name = "android")]
extern "C" {
    fn ANativeWindow_release(window: *mut c_void);
}

struct Slot {
    /// Changes whenever the window does.
    number: u64,
    window: Option<Window>,
    /// The number of the window that is being drawn on; 0 for none.
    in_use: u64,
}

static SLOT: Mutex<Slot> = Mutex::new(Slot { number: 0, window: None, in_use: 0 });
static CHANGED: Condvar = Condvar::new();

fn slot() -> MutexGuard<'static, Slot> {
    SLOT.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Called by Android. The old window may not be used after this returns.
pub fn set_window(window: Option<Window>) {
    let mut slot = slot();
    slot.number += 1;
    slot.window = window;
    CHANGED.notify_all();
    let deadline = Instant::now() + Duration::from_millis(500);
    while slot.in_use != 0 && slot.in_use != slot.number {
        let Some(left) = deadline.checked_duration_since(Instant::now()) else { break };
        slot = CHANGED.wait_timeout(slot, left).unwrap_or_else(|p| p.into_inner()).0;
    }
}

/// Ends the current pause, after something has happened.
pub fn wake() {
    let _slot = slot();
    CHANGED.notify_all();
}

/// Pixels per point.
fn scale(size: [u32; 2], density: f32) -> f32 {
    let shorter = size[0].min(size[1]) as f32;
    // Tablets show more instead of everything larger.
    (shorter / POINTS_ACROSS).min(density * 0.95).max(0.75)
}

struct Screen {
    layer: Layer,
    app: App,
    /// The settings that the recorder knows.
    recorded_with: Option<Settings>,
    context: egui::Context,
    egl: Option<Egl>,
    painter: Option<egui_glow::Painter>,
    /// Number, size and density of the window that is drawn on.
    window: (u64, [u32; 2], f32),
    fingers: Fingers,
    start: Instant,
    /// Whether the surface and the button are shown, and how large the button is.
    shown: Option<(bool, bool, f32)>,
    /// When to draw again if nothing happens.
    due: Instant,
    failures: u32,
}

/// The thread of the interface.
pub fn run() {
    let result = catch_unwind(|| {
        let mut screen = Screen::new()?;
        loop {
            let begin = Instant::now();
            let pause = catch_unwind(AssertUnwindSafe(|| screen.step()))
                .unwrap_or_else(|_| Err("internal error".into()));
            match pause {
                Ok(pause) => wait(pause.saturating_sub(begin.elapsed()), screen.window.0),
                Err(reason) => {
                    screen.release();
                    screen.layer.show(false, false, 1.0);
                    SHARED.set_grab(Grab::Nothing);
                    return Err::<(), String>(reason);
                }
            }
        }
    });
    let reason = match result {
        Ok(Ok(())) => return,
        Ok(Err(reason)) => reason,
        Err(_) => "internal error".to_owned(),
    };
    if let Some(api) = api::get() {
        api.error(&format!("Furlong has stopped: {reason}"));
        api.notify("Furlong has stopped because of an error. The log has the details.");
    }
}

/// Sleeps, but not when there is a touch, or when Android takes the window away or
/// brings a new one.
fn wait(time: Duration, known: u64) {
    let slot = slot();
    let same = slot.number == known || slot.window.is_none() && slot.in_use == 0;
    if same && !SHARED.is_waiting() {
        drop(CHANGED.wait_timeout(slot, time.max(Duration::from_millis(1))));
    }
}

impl Screen {
    fn new() -> Result<Self, String> {
        // Set right after this thread is started.
        while api::get().is_none() {
            std::thread::sleep(Duration::from_millis(50));
        }
        let folder = api::get().and_then(|api| api.base_dir());
        let folder = folder.unwrap_or_else(|| PathBuf::from("/data/local/tmp"));
        let layer = Layer::start()?;
        if let Some(api) = api::get() {
            api.info("The layer above the game is ready");
        }
        Ok(Self {
            layer,
            app: App::new(folder, Platform::Phone),
            recorded_with: None,
            context: egui::Context::default(),
            egl: None,
            painter: None,
            window: (0, [1, 1], 1.0),
            fingers: Fingers::default(),
            start: Instant::now(),
            shown: None,
            due: Instant::now(),
            failures: 0,
        })
    }

    /// One frame. Returns how long after its start the next one is due.
    fn step(&mut self) -> Result<Duration, String> {
        let begin = Instant::now();
        let status = recorder::status();
        if self.app.poll() | SHARED.is_waiting() | (self.app.recorder != status) {
            self.due = begin;
        }
        self.app.recorder = status;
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
        self.app.set_clock(clock::current());
        if SHARED.take_tap() {
            self.app.toggle();
        }
        if crate::take_reset() {
            self.app.reset_layout();
            self.due = begin;
        }
        if SHARED.take_hold() {
            self.app.toggle_hud();
        }
        if let Some(api) = api::get() {
            for notice in self.app.take_notices() {
                api.notify(&notice);
            }
        }

        let visible = self.app.is_visible();
        // The window has a button of its own for closing it.
        let settings = self.app.settings();
        let button = settings.button && !self.app.takes_input();
        let wanted = (visible, button, settings.button_size);
        if self.shown != Some(wanted) {
            self.layer.show(wanted.0, wanted.1, wanted.2);
            self.shown = Some(wanted);
            self.due = begin;
        }
        let pace = if self.app.takes_input() { SMOOTH } else { OVERLAY };
        if self.has_window()? && visible && self.due <= begin {
            match self.draw() {
                Ok(next) => {
                    self.failures = 0;
                    // Nothing has to be drawn again as long as nothing moves.
                    self.due = begin + next.clamp(pace, Duration::from_secs(5));
                }
                Err(reason) => {
                    self.failures += 1;
                    if self.failures >= MAX_FAILURES {
                        return Err(reason);
                    }
                    // Start over, which also helps after the context was lost.
                    self.release();
                }
            }
        }
        if !visible {
            SHARED.set_grab(Grab::Nothing);
        }
        Ok(if visible {
            self.due.saturating_duration_since(begin).clamp(pace, IDLE)
        } else if clock::is_watching() {
            OVERLAY
        } else {
            IDLE
        })
    }

    /// Follows what Android does with the window. Returns whether there is one.
    fn has_window(&mut self) -> Result<bool, String> {
        let mut slot = slot();
        if slot.number == self.window.0 && self.egl.as_ref().is_some_and(Egl::has_window) {
            return Ok(slot.window.is_some());
        }
        if let Some(egl) = &mut self.egl {
            egl.drop_window();
        }
        slot.in_use = 0;
        self.window.0 = slot.number;
        let mut result = Ok(false);
        if let Some(window) = &slot.window {
            if self.egl.is_none() {
                self.egl = Some(Egl::new()?);
            }
            if let Some(egl) = &mut self.egl {
                result = egl.set_window(window.handle).map(|()| true);
            }
            self.window = (slot.number, window.size, window.density);
            self.due = Instant::now();
        }
        if result == Ok(true) {
            slot.in_use = slot.number;
        }
        CHANGED.notify_all();
        // Android takes a window away at any time. A new one will follow.
        Ok(result.unwrap_or(false))
    }

    /// Lets go of everything that has to do with drawing.
    fn release(&mut self) {
        if let Some(painter) = &mut self.painter {
            if self.egl.as_ref().is_some_and(Egl::has_window) {
                painter.destroy();
            }
        }
        self.painter = None;
        self.egl = None;
        self.context = egui::Context::default();
        self.app.reset_graphics();
        slot().in_use = 0;
        CHANGED.notify_all();
    }

    /// Returns when egui wants to be drawn again.
    fn draw(&mut self) -> Result<Duration, String> {
        let (_, size, density) = self.window;
        let Some(egl) = &self.egl else { return Ok(IDLE) };
        if self.painter.is_none() {
            let painter = egui_glow::Painter::new(egl.functions(), "", None, false);
            self.painter = Some(painter.map_err(|e| e.to_string())?);
        }
        let Some(painter) = &mut self.painter else { return Ok(IDLE) };

        let ppp = scale(size, density) * self.app.settings().ui_scale;
        let points = vec2(size[0] as f32, size[1] as f32) / ppp;
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), points)),
            max_texture_side: Some(painter.max_texture_side()),
            time: Some(self.start.elapsed().as_secs_f64()),
            events: self.fingers.take_events(&SHARED, 1.0 / ppp),
            ..RawInput::default()
        };
        if let Some(viewport) = input.viewports.get_mut(&input.viewport_id) {
            viewport.native_pixels_per_point = Some(ppp);
        }
        let app = &mut self.app;
        let output = self.context.run_ui(input, |ui| app.show(ui.ctx()));
        let next = output.viewport_output.get(&egui::ViewportId::ROOT);
        let next = next.map_or(IDLE, |viewport| viewport.repaint_delay);
        let primitives = self.context.tessellate(output.shapes, output.pixels_per_point);
        painter.clear(size, [0.0; 4]);
        painter.paint_and_update_textures(
            size,
            output.pixels_per_point,
            &primitives,
            &output.textures_delta,
        );
        let shown = egl.show();

        SHARED.set_grab(if self.app.is_arranging() || egui::Popup::is_any_open(&self.context) {
            Grab::Everything
        } else if let Some(area) = self.app.window_rect() {
            Grab::Area(Rect::from_min_max(
                (area.min.to_vec2() * ppp).to_pos2(),
                (area.max.to_vec2() * ppp).to_pos2(),
            ))
        } else {
            Grab::Nothing
        });
        shown.map(|()| next)
    }
}
