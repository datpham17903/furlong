//! The functions Hachimi Edge offers to plugins.

use std::ffi::{c_char, c_void, CStr, CString};
use std::path::PathBuf;
use std::sync::OnceLock;

pub type GetApi = extern "C" fn(name: *const c_char) -> *mut c_void;
#[cfg(windows)]
pub type PresentCallback = unsafe extern "C" fn(swap_chain: *mut c_void, userdata: *mut c_void);
pub type InitializedCallback = unsafe extern "C" fn(userdata: *mut c_void);
pub type MenuCallback = extern "C" fn(userdata: *mut c_void);

type Log = unsafe extern "C" fn(i32, *const c_char, *const c_char);
type GetText = unsafe extern "C" fn() -> *const c_char;
type ShowNotification = unsafe extern "C" fn(*const c_char) -> bool;
type GetInstance = unsafe extern "C" fn() -> *mut c_void;
type GetInterceptor = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
type Hook = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> *mut c_void;
#[cfg(target_os = "android")]
type Schedule = unsafe extern "C" fn(*mut c_void, unsafe extern "C" fn());
type FindByName = unsafe extern "C" fn(*const c_char) -> *mut c_void;
type RegisterMenuItem =
    unsafe extern "C" fn(*const c_char, Option<MenuCallback>, *mut c_void) -> bool;
type RegisterInitialized = unsafe extern "C" fn(Option<InitializedCallback>, *mut c_void) -> bool;
#[cfg(windows)]
type RegisterPresentCallback = unsafe extern "C" fn(Option<PresentCallback>, *mut c_void) -> bool;

pub struct Api {
    log: Option<Log>,
    base_dir: Option<GetText>,
    show_notification: Option<ShowNotification>,
    register_menu_item: Option<RegisterMenuItem>,
    register_initialized: Option<RegisterInitialized>,
    #[cfg(windows)]
    register_present_callback: Option<RegisterPresentCallback>,
    instance: Option<GetInstance>,
    interceptor: Option<GetInterceptor>,
    hook: Option<Hook>,
    unity_function: Option<FindByName>,
    assembly: Option<FindByName>,
    #[cfg(target_os = "android")]
    main_thread: Option<GetInstance>,
    #[cfg(target_os = "android")]
    schedule: Option<Schedule>,
}

static API: OnceLock<Api> = OnceLock::new();

pub fn set(api: Api) {
    let _ = API.set(api);
}

pub fn get() -> Option<&'static Api> {
    API.get()
}

/// Text for a C function. Text with a zero in it is cut there.
fn c_text(text: &str) -> CString {
    let text = text.split('\0').next().unwrap_or_default();
    CString::new(text).unwrap_or_default()
}

impl Api {
    /// # Safety
    /// `get_api` must be the function that Hachimi Edge passes to plugins.
    pub unsafe fn load(get_api: GetApi) -> Self {
        /// A missing function is a null pointer, which `Option<fn>` reads as `None`.
        unsafe fn find<F>(get_api: GetApi, name: &CStr) -> Option<F> {
            const { assert!(size_of::<Option<F>>() == size_of::<*mut c_void>()) };
            let pointer = get_api(name.as_ptr());
            std::mem::transmute_copy::<*mut c_void, Option<F>>(&pointer)
        }
        Self {
            log: find(get_api, c"log"),
            base_dir: find(get_api, c"hachimi_get_base_dir"),
            show_notification: find(get_api, c"gui_show_notification"),
            register_menu_item: find(get_api, c"gui_register_menu_item"),
            register_initialized: find(get_api, c"hachimi_register_on_game_initialized"),
            #[cfg(windows)]
            register_present_callback: find(get_api, c"hachimi_register_present_callback"),
            instance: find(get_api, c"hachimi_instance"),
            interceptor: find(get_api, c"hachimi_get_interceptor"),
            hook: find(get_api, c"interceptor_hook"),
            unity_function: find(get_api, c"il2cpp_resolve_symbol"),
            assembly: find(get_api, c"il2cpp_get_assembly_image"),
            #[cfg(target_os = "android")]
            main_thread: find(get_api, c"il2cpp_get_main_thread"),
            #[cfg(target_os = "android")]
            schedule: find(get_api, c"il2cpp_schedule_on_thread"),
        }
    }

    fn log(&self, level: i32, message: &str) {
        if let Some(log) = self.log {
            unsafe { log(level, c"furlong".as_ptr(), c_text(message).as_ptr()) };
        }
    }

    pub fn error(&self, message: &str) {
        self.log(1, message);
    }

    pub fn info(&self, message: &str) {
        self.log(3, message);
    }

    /// The folder where Hachimi Edge and its plugins keep their settings.
    pub fn base_dir(&self) -> Option<PathBuf> {
        let text = unsafe { (self.base_dir?)() };
        if text.is_null() {
            return None;
        }
        let text = unsafe { CStr::from_ptr(text) }.to_string_lossy();
        (!text.is_empty()).then(|| PathBuf::from(text.as_ref()))
    }

    pub fn notify(&self, message: &str) {
        if let Some(show) = self.show_notification {
            unsafe { show(c_text(message).as_ptr()) };
        }
    }

    pub fn register_menu_item(&self, label: &CStr, callback: MenuCallback) {
        if let Some(register) = self.register_menu_item {
            unsafe { register(label.as_ptr(), Some(callback), std::ptr::null_mut()) };
        }
    }

    /// Asks to be called when the game has started. Returns whether that works.
    pub fn register_initialized(&self, callback: InitializedCallback) -> bool {
        self.register_initialized
            .is_some_and(|register| unsafe { register(Some(callback), std::ptr::null_mut()) })
    }

    /// One of Unity's functions, or null.
    pub fn unity_function(&self, name: &CStr) -> *mut c_void {
        self.unity_function.map_or(std::ptr::null_mut(), |find| unsafe { find(name.as_ptr()) })
    }

    /// The part of the game's code with this name.
    pub fn assembly(&self, name: &CStr) -> Option<*mut c_void> {
        let image = unsafe { (self.assembly?)(name.as_ptr()) };
        (!image.is_null()).then_some(image)
    }

    /// Replaces a function of the game. Returns the address to call the original.
    ///
    /// # Safety
    /// Both must be functions that take the same arguments.
    pub unsafe fn hook(&self, function: usize, replacement: usize) -> Option<usize> {
        let interceptor = (self.interceptor?)((self.instance?)());
        let original = (self.hook?)(interceptor, function as *mut _, replacement as *mut _);
        (!original.is_null()).then_some(original as usize)
    }

    /// Has a function called on the game's own thread, before its next frame.
    ///
    /// # Safety
    /// The current thread has to be known to Unity.
    #[cfg(target_os = "android")]
    pub unsafe fn on_main_thread(&self, work: unsafe extern "C" fn()) -> bool {
        let (Some(main_thread), Some(schedule)) = (self.main_thread, self.schedule) else {
            return false;
        };
        let thread = main_thread();
        if thread.is_null() {
            return false;
        }
        schedule(thread, work);
        true
    }

    #[cfg(windows)]
    pub fn register_present_callback(&self, callback: PresentCallback) -> bool {
        self.register_present_callback
            .is_some_and(|register| unsafe { register(Some(callback), std::ptr::null_mut()) })
    }
}
