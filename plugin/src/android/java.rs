//! The connection to the Java part, `java/furlong/Layer.java`.

use std::ffi::{c_char, c_int, c_void, CStr};
use std::time::Duration;

use jni::objects::{GlobalRef, JByteBuffer, JClass, JObject, JValue};
use jni::sys::{jboolean, jfloat, jint, JNI_FALSE, JNI_TRUE};
use jni::{JNIEnv, JavaVM, NativeMethod};

use super::screen;
use super::touch::SHARED;

/// `Layer.java`, translated by `tools/dex.sh`.
static DEX: &[u8] = include_bytes!("layer.dex");

/// How long to wait for the game to show itself.
const PATIENCE: usize = 240;

type GetVms = unsafe extern "system" fn(*mut *mut jni::sys::JavaVM, jint, *mut jint) -> jint;

/// The class `Layer`.
pub struct Layer {
    vm: JavaVM,
    class: GlobalRef,
}

impl Layer {
    /// Waits for the game's activity and puts the layer on top of it.
    pub fn start() -> Result<Self, String> {
        let vm = java_vm().ok_or("Java was not found")?;
        let class = {
            // Stays attached, because this thread keeps talking to Java.
            let mut env = vm.attach_current_thread_permanently().map_err(|e| e.to_string())?;
            load(&mut env).map_err(|error| {
                let _ = env.exception_describe();
                let _ = env.exception_clear();
                error.to_string()
            })?
        };
        Ok(Self { vm, class })
    }

    /// Shows or hides the surface and the round button.
    pub fn show(&self, visible: bool, button: bool, size: f32) {
        let Ok(mut env) = self.vm.get_env() else { return };
        let (visible, button) = (JValue::Bool(visible.into()), JValue::Bool(button.into()));
        let arguments = [visible, button, JValue::Float(size)];
        let class = <&JClass>::from(self.class.as_obj());
        if env.call_static_method(class, "show", "(ZZF)V", &arguments).is_err() {
            let _ = env.exception_clear();
        }
    }
}

fn load(env: &mut JNIEnv) -> jni::errors::Result<GlobalRef> {
    let thread = env.find_class("android/app/ActivityThread")?;
    let mut waited = 0;
    let (application, activity) = loop {
        let application = env
            .call_static_method(
                &thread,
                "currentApplication",
                "()Landroid/app/Application;",
                &[],
            )?
            .l()?;
        if !application.is_null() {
            let activity = activity(env, &application, &thread);
            if let Some(activity) = activity {
                break (application, activity);
            }
        }
        waited += 1;
        if waited > PATIENCE {
            return Err(jni::errors::Error::NullPtr("the activity of the game"));
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    let parent = class_loader(env, &application)?;
    // The bytes are never changed or freed, as Java needs them.
    let code: JByteBuffer =
        unsafe { env.new_direct_byte_buffer(DEX.as_ptr().cast_mut(), DEX.len())? };
    let loader = env.new_object(
        "dalvik/system/InMemoryDexClassLoader",
        "(Ljava/nio/ByteBuffer;Ljava/lang/ClassLoader;)V",
        &[JValue::Object(&code), JValue::Object(&parent)],
    )?;
    let class = load_class(env, &loader, "furlong.Layer")?;
    let method = |name: &str, signature: &str, function: *mut c_void| NativeMethod {
        name: name.into(),
        sig: signature.into(),
        fn_ptr: function,
    };
    env.register_native_methods(
        &class,
        &[
            method("onSurface", "(Ljava/lang/Object;IIF)V", on_surface as *mut c_void),
            method("onTouch", "(IIFF)Z", on_touch as *mut c_void),
            method("onButton", "(Z)V", on_button as *mut c_void),
        ],
    )?;
    let arguments = [JValue::Object(&activity)];
    env.call_static_method(&class, "start", "(Landroid/app/Activity;)V", &arguments)?;
    env.new_global_ref(&class)
}

fn class_loader<'a>(env: &mut JNIEnv<'a>, of: &JObject) -> jni::errors::Result<JObject<'a>> {
    env.call_method(of, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])?.l()
}

fn load_class<'a>(
    env: &mut JNIEnv<'a>,
    loader: &JObject,
    name: &str,
) -> jni::errors::Result<JClass<'a>> {
    let name = env.new_string(name)?;
    let signature = "(Ljava/lang/String;)Ljava/lang/Class;";
    let class = env.call_method(loader, "loadClass", signature, &[JValue::Object(&name)])?;
    Ok(JClass::from(class.l()?))
}

/// What the player sees of the game. `None` until it is there.
fn activity<'a>(
    env: &mut JNIEnv<'a>,
    application: &JObject,
    thread: &JClass,
) -> Option<JObject<'a>> {
    let found = from_unity(env, application).or_else(|_| {
        let _ = env.exception_clear();
        from_android(env, thread)
    });
    if found.is_err() {
        let _ = env.exception_clear();
    }
    found.ok().filter(|activity| !activity.is_null())
}

fn from_unity<'a>(
    env: &mut JNIEnv<'a>,
    application: &JObject,
) -> jni::errors::Result<JObject<'a>> {
    let loader = class_loader(env, application)?;
    let player = load_class(env, &loader, "com.unity3d.player.UnityPlayer")?;
    env.get_static_field(player, "currentActivity", "Landroid/app/Activity;")?.l()
}

/// The first one that Android knows of.
fn from_android<'a>(env: &mut JNIEnv<'a>, thread: &JClass) -> jni::errors::Result<JObject<'a>> {
    let signature = "()Landroid/app/ActivityThread;";
    let thread = env.call_static_method(thread, "currentActivityThread", signature, &[])?.l()?;
    let all = env.get_field(&thread, "mActivities", "Landroid/util/ArrayMap;")?.l()?;
    if env.call_method(&all, "size", "()I", &[])?.i()? == 0 {
        return Ok(JObject::null());
    }
    let first = [JValue::Int(0)];
    let record = env.call_method(&all, "valueAt", "(I)Ljava/lang/Object;", &first)?.l()?;
    env.get_field(&record, "activity", "Landroid/app/Activity;")?.l()
}

/// Nothing that goes wrong may reach Java.
fn guarded<T>(work: impl FnOnce() -> T) -> Option<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).ok()
}

unsafe extern "system" fn on_surface(
    env: JNIEnv,
    _class: JClass,
    surface: JObject,
    width: jint,
    height: jint,
    density: jfloat,
) {
    guarded(|| {
        let window = if surface.is_null() {
            None
        } else {
            let window = ANativeWindow_fromSurface(env.get_raw(), surface.as_raw());
            (!window.is_null()).then(|| screen::Window {
                handle: window,
                size: [width.max(1) as u32, height.max(1) as u32],
                density,
            })
        };
        screen::set_window(window);
    });
}

unsafe extern "system" fn on_touch(
    _env: JNIEnv,
    _class: JClass,
    action: jint,
    finger: jint,
    x: jfloat,
    y: jfloat,
) -> jboolean {
    let ours = guarded(|| {
        let ours = SHARED.touch(action, finger, x, y);
        if ours {
            screen::wake();
        }
        ours
    });
    let ours = ours.unwrap_or(false);
    if ours { JNI_TRUE } else { JNI_FALSE }
}

unsafe extern "system" fn on_button(_env: JNIEnv, _class: JClass, held: jboolean) {
    guarded(|| {
        SHARED.press_button(held != JNI_FALSE);
        screen::wake();
    });
}

#[link(name = "android")]
extern "C" {
    fn ANativeWindow_fromSurface(env: *mut jni::sys::JNIEnv, surface: jni::sys::jobject)
        -> *mut c_void;
}

/// Android runs one Java machine per process.
fn java_vm() -> Option<JavaVM> {
    let name = c"JNI_GetCreatedJavaVMs";
    unsafe {
        let mut function = libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr());
        if function.is_null() {
            // For everybody since Android 12.
            let library = libc::dlopen(c"libnativehelper.so".as_ptr(), libc::RTLD_NOW);
            if !library.is_null() {
                function = libc::dlsym(library, name.as_ptr());
            }
        }
        if function.is_null() {
            function = exported("libart.so", name)?;
        }
        let get = std::mem::transmute::<*mut c_void, GetVms>(function);
        let (mut vm, mut count) = (std::ptr::null_mut(), 0);
        if get(&mut vm, 1, &mut count) != 0 || count < 1 {
            return None;
        }
        JavaVM::from_raw(vm).ok()
    }
}

/// Looks up a function that a loaded library offers to everybody, for libraries that
/// cannot be opened by name.
fn exported(library: &str, name: &CStr) -> Option<*mut c_void> {
    struct Search<'a> {
        library: &'a str,
        name: &'a CStr,
        found: Option<*mut c_void>,
    }
    unsafe extern "C" fn visit(
        info: *mut libc::dl_phdr_info,
        _size: libc::size_t,
        data: *mut c_void,
    ) -> c_int {
        let (info, search) = (&*info, &mut *data.cast::<Search>());
        if !info.dlpi_name.is_null() {
            let path = CStr::from_ptr(info.dlpi_name).to_string_lossy();
            if path.rsplit('/').next() == Some(search.library) {
                search.found = symbol(info, search.name);
            }
        }
        c_int::from(search.found.is_some())
    }
    let mut search = Search { library, name, found: None };
    unsafe { libc::dl_iterate_phdr(Some(visit), (&raw mut search).cast()) };
    search.found
}

/// `Elf64_Sym`
#[repr(C)]
struct Symbol {
    name: u32,
    kind: u8,
    visibility: u8,
    /// 0 for symbols of other libraries.
    section: u16,
    value: u64,
    size: u64,
}

/// Finds a symbol with the hash table that every library has for this purpose.
unsafe fn symbol(info: &libc::dl_phdr_info, name: &CStr) -> Option<*mut c_void> {
    const DYNAMIC: u32 = 2;
    let base = info.dlpi_addr as usize;
    let headers = std::slice::from_raw_parts(info.dlpi_phdr, usize::from(info.dlpi_phnum));
    let dynamic = headers.iter().find(|h| h.p_type == DYNAMIC)?;
    let mut entry = (base + dynamic.p_vaddr as usize) as *const [usize; 2];
    let (mut hashes, mut texts, mut symbols) = (0, 0, 0);
    while (*entry)[0] != 0 {
        let [tag, value] = *entry;
        // Some systems have added the base already.
        let address = if value < base { base + value } else { value };
        match tag {
            5 => texts = address,
            6 => symbols = address,
            0x6fff_fef5 => hashes = address,
            _ => {}
        }
        entry = entry.add(1);
    }
    if hashes == 0 || texts == 0 || symbols == 0 {
        return None;
    }
    let bytes = name.to_bytes();
    let hash = bytes.iter().fold(5381_u32, |h, b| h.wrapping_mul(33).wrapping_add((*b).into()));
    let table = hashes as *const u32;
    let [buckets, first, blooms] = [*table, *table.add(1), *table.add(2)];
    if buckets == 0 {
        return None;
    }
    let bucket = table.add(4 + blooms as usize * size_of::<usize>() / 4);
    let chain = bucket.add(buckets as usize);
    let mut index = *bucket.add((hash % buckets) as usize);
    if index < first {
        return None;
    }
    loop {
        let here = *chain.add((index - first) as usize);
        let symbol = &*(symbols as *const Symbol).add(index as usize);
        let text = (texts + symbol.name as usize) as *const c_char;
        if (here | 1) == (hash | 1) && symbol.section != 0 && CStr::from_ptr(text) == name {
            return Some((base + symbol.value as usize) as *mut c_void);
        }
        if here & 1 != 0 {
            return None;
        }
        index += 1;
    }
}
