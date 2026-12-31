//! A stand-in for the game and Hachimi Edge, to test the plugin on Android without
//! either. `app/` has the Java part, `run.sh` builds and installs everything.
//!
//! The app is told what to do with `adb shell am start -n furlong.test/.MainActivity
//! --es do "<command>"`:
//!
//! - `race <file> <from> <seconds>` plays a part of a race
//! - `leave` ends it
//! - `menu <number>` chooses one of the plugin's items in the menu of Hachimi Edge
#![cfg(target_os = "android")]

#[path = "../../plugin/examples/host/unity.rs"]
#[allow(dead_code)]
mod unity;

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use jni::objects::{JObject, JString};
use jni::JNIEnv;
use serde_json::Value;

type Ready = unsafe extern "C" fn(*mut c_void);
type Work = unsafe extern "C" fn();
type Item = extern "C" fn(*mut c_void);

static BASE: OnceLock<CString> = OnceLock::new();
static FILES: OnceLock<PathBuf> = OnceLock::new();
/// What the plugin wants to have done on the game's thread.
static WORK: Mutex<Vec<Work>> = Mutex::new(Vec::new());
static MENU: Mutex<Vec<Item>> = Mutex::new(Vec::new());
static COMMANDS: Mutex<Vec<String>> = Mutex::new(Vec::new());

#[link(name = "log")]
extern "C" {
    fn __android_log_write(level: c_int, tag: *const c_char, text: *const c_char) -> c_int;
}

fn say(text: &str) {
    let text = CString::new(text).unwrap_or_default();
    unsafe { __android_log_write(4, c"FurlongTest".as_ptr(), text.as_ptr()) };
}

unsafe extern "C" fn log(level: i32, _target: *const c_char, message: *const c_char) {
    say(&format!("log {level}: {}", CStr::from_ptr(message).to_string_lossy()));
}
unsafe extern "C" fn notify(message: *const c_char) -> bool {
    say(&format!("notification: {}", CStr::from_ptr(message).to_string_lossy()));
    true
}
unsafe extern "C" fn base_dir() -> *const c_char {
    BASE.get().unwrap().as_ptr()
}
unsafe extern "C" fn menu_item(_: *const c_char, item: Option<Item>, _: *mut c_void) -> bool {
    MENU.lock().unwrap().extend(item);
    true
}
unsafe extern "C" fn on_ready(_: Option<Ready>, _: *mut c_void) -> bool {
    panic!("nobody waits for this on Android");
}
unsafe extern "C" fn hook(_: *mut c_void, _: *mut c_void, _: *mut c_void) -> *mut c_void {
    panic!("nothing may be hooked on Android");
}
unsafe extern "C" fn main_thread() -> *mut c_void {
    6 as *mut c_void
}
unsafe extern "C" fn schedule(thread: *mut c_void, work: Work) {
    assert_eq!(thread, 6 as *mut c_void);
    WORK.lock().unwrap().push(work);
}

extern "C" fn get_api(name: *const c_char) -> *mut c_void {
    match unsafe { CStr::from_ptr(name) }.to_str().unwrap() {
        "log" => log as *mut c_void,
        "gui_show_notification" => notify as *mut c_void,
        "hachimi_get_base_dir" => base_dir as *mut c_void,
        "gui_register_menu_item" => menu_item as *mut c_void,
        "hachimi_register_on_game_initialized" => on_ready as *mut c_void,
        "hachimi_instance" => unity::instance as *mut c_void,
        "hachimi_get_interceptor" => unity::interceptor as *mut c_void,
        "interceptor_hook" => hook as *mut c_void,
        "il2cpp_resolve_symbol" => unity::resolve_symbol as *mut c_void,
        "il2cpp_get_assembly_image" => unity::assembly as *mut c_void,
        "il2cpp_get_main_thread" => main_thread as *mut c_void,
        "il2cpp_schedule_on_thread" => schedule as *mut c_void,
        _ => std::ptr::null_mut(),
    }
}

fn load() {
    unsafe {
        let library = libc::dlopen(c"libhachimi_furlong.so".as_ptr(), libc::RTLD_NOW);
        if library.is_null() {
            say(&format!("dlopen: {}", CStr::from_ptr(libc::dlerror()).to_string_lossy()));
            return;
        }
        let init = libc::dlsym(library, c"hachimi_init_v3".as_ptr());
        assert!(!init.is_null(), "the entry point exists");
        type Init = extern "C" fn(extern "C" fn(*const c_char) -> *mut c_void, i32) -> i32;
        let init: Init = std::mem::transmute(init);
        say(&format!("the plugin starts: {}", init(get_api, 3)));
    }
}

fn race(name: &str) -> Value {
    let text = std::fs::read(FILES.get().unwrap().join(name)).expect("the race is there");
    serde_json::from_slice(&text).unwrap()
}

/// The thread that runs the game.
fn game() {
    std::panic::set_hook(Box::new(|info| say(&format!("FAILED {info}"))));
    unity::on_game_thread();
    unity::prepare(&race("act_19.json"));
    load();
    // Start, first moment and length of the race.
    let mut running: Option<(Instant, f32, f32)> = None;
    loop {
        for work in std::mem::take(&mut *WORK.lock().unwrap()) {
            unsafe { work() };
        }
        for command in std::mem::take(&mut *COMMANDS.lock().unwrap()) {
            say(&format!("command: {command}"));
            let parts: Vec<&str> = command.split_whitespace().collect();
            match parts[..] {
                ["race", file, from, seconds] => {
                    unity::play(&race(file), unity::Source::Race);
                    let number = |text: &str| text.parse().unwrap();
                    // The game needs a moment before the race starts.
                    let start = Instant::now() + Duration::from_secs(4);
                    running = Some((start, number(from), number(seconds)));
                }
                ["leave"] => {
                    running = None;
                    unity::leave_race();
                }
                ["menu", number] => {
                    let item = MENU.lock().unwrap()[number.parse::<usize>().unwrap()];
                    item(std::ptr::null_mut());
                }
                _ => say("FAILED unknown command"),
            }
        }
        if let Some((start, from, seconds)) = running {
            match Instant::now().checked_duration_since(start) {
                None => unity::set_clock(0.0, 2),
                Some(time) => {
                    let time = time.as_secs_f32().min(seconds);
                    unity::set_clock(from + time, 4);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(16));
    }
}

fn text(env: &mut JNIEnv, value: &JString) -> String {
    env.get_string(value).map(Into::into).unwrap_or_default()
}

#[no_mangle]
extern "system" fn Java_furlong_test_MainActivity_start(
    mut env: JNIEnv,
    _this: JObject,
    files: JString,
) {
    let files = PathBuf::from(text(&mut env, &files));
    let base = files.join("hachimi");
    let _ = std::fs::create_dir_all(&base);
    if BASE.set(CString::new(base.display().to_string()).unwrap()).is_ok() {
        let _ = FILES.set(files);
        std::thread::Builder::new().name("UnityMain".into()).spawn(game).unwrap();
    }
}

#[no_mangle]
extern "system" fn Java_furlong_test_MainActivity_command(
    mut env: JNIEnv,
    _this: JObject,
    command: JString,
) {
    let command = text(&mut env, &command);
    COMMANDS.lock().unwrap().push(command);
}
