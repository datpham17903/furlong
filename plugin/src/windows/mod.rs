//! Drawing into the game and its mouse and keyboard, on Windows.

mod clipboard;
mod input;
mod overlay;
mod render;

use std::ffi::c_void;

use furlong_core::record::Moment;
use windows::core::w;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::api::Api;

/// Whether methods of the game may be hooked.
pub const HOOKS: bool = true;

/// Called when the plugin is loaded.
pub fn start(api: &Api) -> Result<(), &'static str> {
    if api.register_present_callback(on_present) {
        Ok(())
    } else {
        Err("This version of Hachimi Edge does not let plugins draw. Please update it.")
    }
}

/// Called by Hachimi Edge before every frame is shown. No callback may be
/// registered in here, because Hachimi Edge holds the lock of its list.
unsafe extern "C" fn on_present(swap_chain: *mut c_void, _userdata: *mut c_void) {
    overlay::present(swap_chain);
}

/// Opens or closes the window.
pub fn toggle() {
    input::SHARED.request_toggle();
}

/// A reason why hooks may fail that the player can do something about.
pub fn rival() -> Option<&'static str> {
    let loaded = unsafe { GetModuleHandleW(w!("horseACT.dll")) }.is_ok();
    loaded.then_some("horseACT is loaded as well and watches the same methods")
}

pub fn now() -> Moment {
    let time = unsafe { GetLocalTime() };
    Moment {
        year: time.wYear,
        month: time.wMonth,
        day: time.wDay,
        hour: time.wHour,
        minute: time.wMinute,
        second: time.wSecond,
    }
}
