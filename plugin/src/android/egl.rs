//! A drawing context of our own, next to the one of the game.

use std::ffi::{c_char, c_void, CStr};
use std::ptr::{null, null_mut};
use std::sync::Arc;

use egui_glow::glow;

type Handle = *mut c_void;
type Swap = unsafe extern "C" fn(Handle, Handle, *const i32, i32) -> u32;

#[link(name = "EGL")]
extern "C" {
    fn eglGetDisplay(native: Handle) -> Handle;
    fn eglInitialize(display: Handle, major: *mut i32, minor: *mut i32) -> u32;
    fn eglChooseConfig(d: Handle, wanted: *const i32, out: *mut Handle, size: i32, n: *mut i32)
        -> u32;
    fn eglCreateContext(d: Handle, config: Handle, share: Handle, wanted: *const i32) -> Handle;
    fn eglDestroyContext(display: Handle, context: Handle) -> u32;
    fn eglCreateWindowSurface(d: Handle, config: Handle, window: Handle, wanted: *const i32)
        -> Handle;
    fn eglDestroySurface(display: Handle, surface: Handle) -> u32;
    fn eglMakeCurrent(display: Handle, draw: Handle, read: Handle, context: Handle) -> u32;
    fn eglGetProcAddress(name: *const c_char) -> Handle;
    fn eglGetError() -> i32;
}

const NONE: i32 = 0x3038;
const CONFIG: [i32; 13] = [
    0x3033, 0x0004, // for windows
    0x3040, 0x0040, // OpenGL ES 3
    0x3024, 8, // red
    0x3023, 8, // green
    0x3022, 8, // blue
    0x3021, 8, // alpha
    NONE,
];
const CONTEXT: [i32; 3] = [0x3098, 3, NONE];

pub struct Egl {
    display: Handle,
    config: Handle,
    context: Handle,
    surface: Handle,
    swap: Swap,
}

fn problem(what: &str) -> String {
    format!("{what} failed (EGL {:#x})", unsafe { eglGetError() })
}

impl Egl {
    pub fn new() -> Result<Self, String> {
        unsafe {
            let display = eglGetDisplay(null_mut());
            if display.is_null() || eglInitialize(display, null_mut(), null_mut()) == 0 {
                return Err(problem("Opening the display"));
            }
            let (mut config, mut found) = (null_mut(), 0);
            let chosen = eglChooseConfig(display, CONFIG.as_ptr(), &mut config, 1, &mut found);
            if chosen == 0 || found == 0 {
                return Err(problem("Choosing a format"));
            }
            // The usual function for showing a frame is watched by Hachimi Edge, which
            // would take our frames for those of the game. This one does the same.
            let swap = [c"eglSwapBuffersWithDamageKHR", c"eglSwapBuffersWithDamageEXT"]
                .map(|name| eglGetProcAddress(name.as_ptr()))
                .into_iter()
                .find(|swap| !swap.is_null())
                .ok_or("This device cannot show a second layer")?;
            let context = eglCreateContext(display, config, null_mut(), CONTEXT.as_ptr());
            if context.is_null() {
                return Err(problem("Creating a context"));
            }
            let swap = std::mem::transmute::<Handle, Swap>(swap);
            Ok(Self { display, config, context, surface: null_mut(), swap })
        }
    }

    /// Draws on this `ANativeWindow` from now on.
    pub fn set_window(&mut self, window: Handle) -> Result<(), String> {
        self.drop_window();
        unsafe {
            let surface = eglCreateWindowSurface(self.display, self.config, window, null());
            if surface.is_null() {
                return Err(problem("Creating a surface"));
            }
            self.surface = surface;
            if eglMakeCurrent(self.display, surface, surface, self.context) == 0 {
                return Err(problem("Using the surface"));
            }
        }
        Ok(())
    }

    pub fn drop_window(&mut self) {
        if !self.surface.is_null() {
            unsafe {
                eglMakeCurrent(self.display, null_mut(), null_mut(), null_mut());
                eglDestroySurface(self.display, self.surface);
            }
            self.surface = null_mut();
        }
    }

    pub fn has_window(&self) -> bool {
        !self.surface.is_null()
    }

    /// The functions for drawing. Only while there is a window.
    pub fn functions(&self) -> Arc<glow::Context> {
        let find = |name: &CStr| unsafe { eglGetProcAddress(name.as_ptr()) }.cast_const();
        Arc::new(unsafe { glow::Context::from_loader_function_cstr(find) })
    }

    /// Shows what was drawn.
    pub fn show(&self) -> Result<(), String> {
        if unsafe { (self.swap)(self.display, self.surface, null(), 0) } == 0 {
            return Err(problem("Showing a frame"));
        }
        Ok(())
    }
}

impl Drop for Egl {
    fn drop(&mut self) {
        self.drop_window();
        // The display is shared with the game and stays.
        unsafe { eglDestroyContext(self.display, self.context) };
    }
}
