//! Follows the clock of the race that the game is showing.
//!
//! The game's objects may only be touched on its own thread. So the overlay asks
//! that thread before each frame to call [`tick`] when it has time. Without a race
//! it is left alone, unless new races have to be looked for.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering::SeqCst};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use furlong_ui::Clock;

use crate::il2cpp::{Functions, Method, Ptr, Reader};
use crate::recorder;

/// The game's number for a race that is being run.
const RACING: i32 = 4;

/// How often to look for a new race, where the game does not tell.
const LOOK: Duration = Duration::from_millis(500);

/// How long to wait for a race that was set up, for example while the player looks
/// at the paddock.
const PATIENCE: Duration = Duration::from_secs(20 * 60);
/// A race is over when its objects have been gone for this long.
const GONE: Duration = Duration::from_secs(3);

static WATCHING: AtomicBool = AtomicBool::new(false);
static ASKED: AtomicBool = AtomicBool::new(false);
/// Bits of the time in seconds; not a number without a race.
static TIME: AtomicU64 = AtomicU64::new(f64::NAN.to_bits());
/// Whether the umas are running: 0 = unknown, 1 = no, 2 = yes.
static STATE: AtomicU8 = AtomicU8::new(0);
/// When to stop watching.
static UNTIL: Mutex<Option<Instant>> = Mutex::new(None);
static MANAGER: OnceLock<Option<Instanced>> = OnceLock::new();

/// Where the game keeps the only instance of a class.
enum Instanced {
    Field(Ptr),
    Getter(Method),
}
// The pointers in it belong to classes, which are never unloaded.
unsafe impl Send for Instanced {}
unsafe impl Sync for Instanced {}

fn set_until(at: Option<Instant>) {
    *UNTIL.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = at;
}

fn until() -> Option<Instant> {
    *UNTIL.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A race has been set up and will start soon.
pub fn watch() {
    store(None);
    set_until(Some(Instant::now() + PATIENCE));
    WATCHING.store(true, SeqCst);
}

fn store(clock: Option<Clock>) {
    STATE.store(clock.and_then(|c| c.racing).map_or(0, |racing| 1 + u8::from(racing)), SeqCst);
    TIME.store(clock.map_or(f64::NAN, |c| c.time).to_bits(), SeqCst);
}

/// What was read last.
pub fn current() -> Option<Clock> {
    let time = f64::from_bits(TIME.load(SeqCst));
    let racing = match STATE.load(SeqCst) {
        0 => None,
        state => Some(state == 2),
    };
    time.is_finite().then_some(Clock { time, racing })
}

/// Whether a race is on or about to start.
pub fn is_watching() -> bool {
    WATCHING.load(SeqCst)
}

/// Asks the game's thread to call [`tick`], if there is a reason to. `post` passes
/// the request on and returns whether that worked. Call it regularly.
pub fn ask(post: impl FnOnce() -> bool) {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let waited = |time| last.is_none_or(|at: Instant| at.elapsed() >= time);
    if !is_watching() && !(recorder::looks() && waited(LOOK)) {
        return;
    }
    // A request can get lost. Do not wait for it forever.
    if ASKED.swap(true, SeqCst) && !waited(Duration::from_secs(2)) {
        return;
    }
    *last = Some(Instant::now());
    if !post() {
        ASKED.store(false, SeqCst);
    }
}

/// Called on the game's thread, in between frames.
pub fn tick() {
    static LOOKED: Mutex<Option<Instant>> = Mutex::new(None);
    ASKED.store(false, SeqCst);
    if recorder::looks() {
        let mut looked = LOOKED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if looked.is_none_or(|at| at.elapsed() >= LOOK) {
            *looked = Some(Instant::now());
            recorder::look();
        }
    }
    if !is_watching() {
        return;
    }
    let clock = recorder::on_game_thread(|functions, reader, manager| unsafe {
        read(functions, reader, manager)
    });
    let now = Instant::now();
    match clock.flatten() {
        Some(clock) => {
            set_until(Some(now + GONE));
            store(Some(clock));
        }
        None if until().is_none_or(|end| now > end) => {
            WATCHING.store(false, SeqCst);
            store(None);
        }
        None => {}
    }
}

unsafe fn read(functions: &Functions, reader: &mut Reader, class: Ptr) -> Option<Clock> {
    let found = MANAGER.get_or_init(|| {
        // Asking the getter could create an instance, reading the field cannot.
        let field = functions.static_field(class, class).map(Instanced::Field);
        field.or_else(|| functions.method(class, c"get_Instance", 0).map(Instanced::Getter))
    });
    let manager = match found.as_ref()? {
        Instanced::Field(field) => functions.static_object(*field),
        Instanced::Getter(method) => functions.call(*method, std::ptr::null_mut(), &mut [])?,
    };
    // Unity's part of an object is gone once its scene has been closed.
    if manager.is_null() || reader.pointer_field(manager, "m_CachedPtr") == Some(0) {
        return None;
    }
    let runners = reader.object_field(manager, "horseManager");
    let replay = reader.object_field(runners, "reader");
    let time = reader.float_field(replay, "curTime").filter(|t| t.is_finite() && *t >= 0.0)?;
    let state = functions.invoke(manager, c"get_State", &mut []);
    let racing = state.map(|boxed| functions.unboxed_i32(boxed) == RACING);
    Some(Clock { time, racing })
}
