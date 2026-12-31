//! Drawing over the game and its touch screen, on Android.
//!
//! The interface has a transparent surface of its own above the game. It works no
//! matter how the game draws, and nothing of the game or of Hachimi Edge is touched:
//! no code is patched and no method is hooked. [`java`] sets the surface up,
//! [`screen`] draws on it, and [`touch`] decides who gets the touches.

mod egl;
mod java;
mod screen;
mod touch;

use std::time::Duration;

use furlong_core::record::Moment;

use crate::api::{self, Api};
use crate::{clock, recorder};

/// Whether methods of the game may be hooked. Some versions of the game check their
/// own code while running, so races are looked for instead.
pub const HOOKS: bool = false;

/// Called when the plugin is loaded.
pub fn start(_api: &Api) -> Result<(), &'static str> {
    let failed = "No thread could be started";
    let spawn = |name: &str, work: fn()| {
        std::thread::Builder::new().name(name.into()).spawn(work).map_err(|_| failed)
    };
    spawn("furlong-screen", screen::run)?;
    spawn("furlong-ticks", tick_loop)?;
    Ok(())
}

/// Opens or closes the window.
pub fn toggle() {
    touch::SHARED.press_button(false);
}

/// Nothing else is known to interfere.
pub fn rival() -> Option<&'static str> {
    None
}

/// Lets the game's own thread read the race and its clock now and then.
fn tick_loop() {
    unsafe extern "C" fn tick() {
        let _ = std::panic::catch_unwind(clock::tick);
    }
    // Asking for that makes a small object, for which Unity has to know the thread.
    while !recorder::attach_thread() {
        std::thread::sleep(Duration::from_millis(500));
    }
    loop {
        if let Some(api) = api::get() {
            clock::ask(|| unsafe { api.on_main_thread(tick) });
        }
        std::thread::sleep(Duration::from_millis(if clock::is_watching() { 33 } else { 250 }));
    }
}

pub fn now() -> Moment {
    let mut time: libc::tm = unsafe { std::mem::zeroed() };
    unsafe {
        let seconds = libc::time(std::ptr::null_mut());
        libc::localtime_r(&seconds, &mut time);
    }
    Moment {
        year: (time.tm_year + 1900) as u16,
        month: (time.tm_mon + 1) as u16,
        day: time.tm_mday as u16,
        hour: time.tm_hour as u16,
        minute: time.tm_min as u16,
        second: time.tm_sec as u16,
    }
}
