//! Hachimi Edge plugin that shows hakuraku's race analysis in the game.
//!
//! It reads every race the game is about to show, saves and analyses it, and draws
//! its own window and an overlay on top of the picture.
#![cfg(any(windows, target_os = "android"))]

mod api;
mod clock;
mod il2cpp;
#[cfg_attr(windows, path = "windows/mod.rs")]
#[cfg_attr(target_os = "android", path = "android/mod.rs")]
mod platform;
mod recorder;

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

use api::{Api, GetApi};

const ERROR: i32 = 0;
const OK: i32 = 1;

/// Entry point. Hachimi Edge versions without it are too old.
///
/// # Safety
/// Only to be called by Hachimi Edge, with its own lookup function.
#[no_mangle]
pub unsafe extern "C" fn hachimi_init_v3(get_api: GetApi, _version: i32) -> i32 {
    std::panic::catch_unwind(|| start(Api::load(get_api))).unwrap_or(ERROR)
}

fn start(api: Api) -> i32 {
    if let Err(reason) = platform::start(&api) {
        api.error(reason);
        return ERROR;
    }
    api.register_menu_item(c"Furlong race analysis", on_menu_item);
    api.register_menu_item(c"Furlong: reset layout", on_reset_item);
    api.info(concat!("Furlong ", env!("CARGO_PKG_VERSION"), " loaded"));
    let will_be_called = platform::HOOKS && api.register_initialized(on_game_initialized);
    api::set(api);
    if !will_be_called {
        recorder::start();
    }
    OK
}

unsafe extern "C" fn on_game_initialized(_userdata: *mut c_void) {
    recorder::start();
}

/// The player wants the usual sizes and positions back.
static RESET: AtomicBool = AtomicBool::new(false);

/// Whether that was asked for since the last call.
fn take_reset() -> bool {
    RESET.swap(false, SeqCst)
}

extern "C" fn on_reset_item(_userdata: *mut c_void) {
    RESET.store(true, SeqCst);
}

extern "C" fn on_menu_item(_userdata: *mut c_void) {
    platform::toggle();
}
